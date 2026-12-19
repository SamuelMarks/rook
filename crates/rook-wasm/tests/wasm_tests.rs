// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100%-branch unit and integration tests for `rook-wasm` (`arena`, `vfs`, and `ffi`).

use rook_error::{RookError, RookResult, ensure};
use rook_wasm::{
    DEFAULT_MAX_ARENA_SLOTS, GenerationalArena, HostClockState, MAX_WASM_SINGLE_BUF_BYTES,
    MemoryVfs, ROOK_WASM_ABI_VERSION, ShowcaseDebugCommand, WasmBufferId, WasmDebugSession,
    WasmDebugSessionId, WasmSessionId, WasmStatusCode, WasmValueId, WasmValueTag,
    classify_error_status, next_generation, normalize_vfs_path, pack_handle, passglass_abi_version,
    passglass_alloc, passglass_compile_json, passglass_debug_json, passglass_free,
    passglass_result_len, passglass_result_ptr, passglass_run_json, rook_wasm_abi_version,
    rook_wasm_bind_f64_vec, rook_wasm_bind_i32_vec, rook_wasm_buf_alloc, rook_wasm_buf_free,
    rook_wasm_buf_len, rook_wasm_buf_ptr, rook_wasm_check_utf8, rook_wasm_clock_micros,
    rook_wasm_compile_kernel_wasm, rook_wasm_compile_rookb, rook_wasm_eval_rookb,
    rook_wasm_eval_utf8, rook_wasm_finalize_f64_vec, rook_wasm_format_utf8,
    rook_wasm_last_error_code, rook_wasm_last_error_rendered, rook_wasm_session_free,
    rook_wasm_session_heap_bytes, rook_wasm_session_new, rook_wasm_session_reset,
    rook_wasm_session_trim_memory, rook_wasm_set_clock_micros, rook_wasm_set_max_arena_slots,
    rook_wasm_take_canvas_stream, rook_wasm_take_stdout, rook_wasm_val_f64_ptr,
    rook_wasm_val_format_utf8, rook_wasm_val_free, rook_wasm_val_i32_ptr, rook_wasm_val_len,
    rook_wasm_val_type_tag, rook_wasm_vfs_list, rook_wasm_vfs_read, rook_wasm_vfs_remove,
    rook_wasm_vfs_write, traceback_frame_to_json, unpack_handle,
};

/// Allocates a WASM linear-memory buffer initialized with `bytes` and returns its `u32` handle.
///
/// # Arguments
/// * `bytes` - Payload bytes to copy into the allocated buffer.
/// * `align` - Power-of-two alignment (`1` or `8`).
///
/// # Returns
/// Allocated `WasmBufferId` raw `u32`.
fn alloc_filled_buf(bytes: &[u8], align: u32) -> u32 {
    let len = u32::try_from(bytes.len()).unwrap_or(0);
    let id = rook_wasm_buf_alloc(len, align);
    let ptr = rook_wasm_buf_ptr(id);
    if !ptr.is_null() && !bytes.is_empty() {
        // SAFETY: `rook_wasm_buf_alloc(len, align)` allocated at least `bytes.len()` writable bytes at `ptr`.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
    }
    id
}

/// Reads a UTF-8 string from `buf_id` and frees `buf_id`.
///
/// # Arguments
/// * `buf_id` - Raw buffer handle.
///
/// # Returns
/// Decoded UTF-8 string.
fn read_and_free_utf8(buf_id: u32) -> String {
    let len = usize::try_from(rook_wasm_buf_len(buf_id)).unwrap_or(0);
    let ptr = rook_wasm_buf_ptr(buf_id);
    let s = if ptr.is_null() || len == 0 {
        String::new()
    } else {
        // SAFETY: `ptr` references `len` initialized bytes owned by `buf_id`.
        let slice = unsafe { core::slice::from_raw_parts(ptr, len) };
        String::from_utf8_lossy(slice).into_owned()
    };
    let _ = rook_wasm_buf_free(buf_id);
    s
}

/// Verifies `GenerationalArena`, handle packing/unpacking, ABA detection, and `MemoryVfs`.
#[test]
fn generational_arena_and_memory_vfs_cover_all_branches() -> RookResult<()> {
    ensure(
        rook_wasm_abi_version() == ROOK_WASM_ABI_VERSION
            && pack_handle(1, 0x0020_0000).is_none()
            && unpack_handle(0).is_none()
            && unpack_handle(5).is_none()
            && next_generation(0) == 1
            && next_generation(1) == 2
            && next_generation(0x0FFF) == 1,
        "handle packing and generation wrap",
    )?;
    let h_nz = pack_handle(2, 7).ok_or_else(|| RookError::Codegen {
        message: "pack_handle".to_owned(),
    })?;
    let s_id = WasmSessionId(h_nz);
    let b_id = WasmBufferId(h_nz);
    let v_id = WasmValueId(h_nz);
    ensure(
        s_id.0 == b_id.0 && b_id.0 == v_id.0 && unpack_handle(h_nz.get()) == Some((2, 7)),
        "typed handle wrappers",
    )?;

    let mut arena: GenerationalArena<u32> =
        GenerationalArena::with_max_slots("value", DEFAULT_MAX_ARENA_SLOTS.saturating_add(10));
    arena.set_max_slots(DEFAULT_MAX_ARENA_SLOTS.saturating_add(10));
    arena.set_max_slots(1);
    let h1 = arena.insert(10)?;
    ensure(arena.insert(11).is_err(), "max_slots ceiling enforced")?;
    ensure(*arena.get(h1.get())? == 10, "arena get")?;
    *arena.get_mut(h1.get())? = 20;
    ensure(arena.remove(h1.get())? == 20, "arena remove")?;
    let forged_freed = pack_handle(2, 0).map_or(0, core::num::NonZeroU32::get);
    ensure(
        arena.get(0).is_err()
            && arena.get(h_nz.get()).is_err()
            && arena.get(h1.get()).is_err()
            && arena.get(forged_freed).is_err()
            && arena.get_mut(0).is_err()
            && arena.get_mut(h_nz.get()).is_err()
            && arena.get_mut(h1.get()).is_err()
            && arena.get_mut(forged_freed).is_err()
            && arena.remove(0).is_err()
            && arena.remove(h_nz.get()).is_err()
            && arena.remove(h1.get()).is_err()
            && arena.remove(forged_freed).is_err(),
        "ABA, forged-freed, and invalid handle errors",
    )?;
    // Free-list slot reuse with bumped generation
    let h2 = arena.insert(30)?;
    ensure(h2 != h1 && *arena.get(h2.get())? == 30, "free-list reuse")?;

    let mut vfs = MemoryVfs::new();
    ensure(
        normalize_vfs_path("  ").is_err()
            && normalize_vfs_path("././dir/u.R")? == "dir/u.R"
            && vfs.expand_virtual_source_directives("x <- 1")? == "x <- 1"
            && vfs.remove_file("  ").is_err(),
        "vfs path normalization",
    )?;
    vfs.write_file("./u.R", b"inc <- function(z) z + 10L".to_vec())?;
    vfs.write_file("bad.R", vec![0xFF, 0xFE])?;
    ensure(
        vfs.read_file("u.R")?.starts_with(b"inc")
            && vfs.read_file("missing.R").is_err()
            && vfs.list_files_newline() == "bad.R\nu.R"
            && vfs.expand_virtual_source_directives("1 + 1")? == "1 + 1",
        "vfs read/list and non-source fast return",
    )?;
    let expanded = vfs.expand_virtual_source_directives("source(\"u.R\")\ninc(5L)")?;
    ensure(
        expanded.contains("inc <- function")
            && vfs
                .expand_virtual_source_directives("source(\"missing.R\")")
                .is_err()
            && vfs
                .expand_virtual_source_directives("source(\"bad.R\")")
                .is_err()
            && vfs.remove_file("u.R")?
            && !vfs.remove_file("u.R")?,
        "vfs source expansion and remove",
    )?;

    let mut clk = HostClockState::default();
    clk.set_micros(500);
    ensure(
        clk.read_and_tick() == 500 && clk.read_and_tick() == 501,
        "HostClockState monotonic tick",
    )
}

/// Verifies buffer lifecycle, session lifecycle, error classification, VFS C-ABI, and host clock C-ABI.
#[test]
#[allow(clippy::too_many_lines)]
fn ffi_buffers_sessions_vfs_and_clock_cover_all_branches() -> RookResult<()> {
    ensure(
        classify_error_status(&RookError::WasmInvalidHandle {
            kind: "buffer",
            raw_handle: 0,
            reason: "zero",
        }) == WasmStatusCode::InvalidHandle
            && classify_error_status(&RookError::WasmMemoryLimitExceeded {
                requested_bytes: 10,
                max_bytes: 5,
            }) == WasmStatusCode::MemoryLimitExceeded
            && classify_error_status(&RookError::AotBundleCorrupt {
                reason: "bad".to_owned(),
            }) == WasmStatusCode::BundleCorrupt
            && classify_error_status(&RookError::Codegen {
                message: "cg".to_owned(),
            }) == WasmStatusCode::CodegenError
            && classify_error_status(&RookError::FeatureRequiresNewerRVersion {
                feature: "native pipe operator '|>'",
                required: rook_core::RLanguageVersion::R4_1,
                selected: rook_core::RLanguageVersion::R4_0,
                span: rook_core::Span::point(rook_core::FileId::MIN, rook_core::BytePos::ZERO),
            }) == WasmStatusCode::SyntaxOrSemaError
            && classify_error_status(&RookError::Runtime {
                message: "rt".to_owned(),
                span: None,
            }) == WasmStatusCode::RuntimeError,
        "classify_error_status categories",
    )?;

    ensure(
        rook_wasm_buf_alloc(MAX_WASM_SINGLE_BUF_BYTES.saturating_add(1), 1) == 0
            && rook_wasm_buf_alloc(8, 0) == 0
            && rook_wasm_buf_alloc(8, 3) == 0
            && rook_wasm_buf_alloc(8, 16) == 0
            && rook_wasm_buf_ptr(0).is_null()
            && rook_wasm_buf_len(0) == 0
            && rook_wasm_buf_free(0) == WasmStatusCode::InvalidHandle,
        "buffer invalid args",
    )?;

    let b1 = alloc_filled_buf(b"hello", 1);
    let b8 = alloc_filled_buf(b"aligned8", 8);
    ensure(
        rook_wasm_buf_len(b1) == 5
            && rook_wasm_buf_len(b8) == 8
            && rook_wasm_buf_free(b1) == WasmStatusCode::Ok
            && rook_wasm_buf_free(b1) == WasmStatusCode::InvalidHandle
            && rook_wasm_buf_free(b8) == WasmStatusCode::Ok,
        "1-byte and 8-byte aligned buffers",
    )?;

    let sess = rook_wasm_session_new();
    ensure(
        sess != 0
            && rook_wasm_session_heap_bytes(sess) > 0
            && rook_wasm_session_heap_bytes(0) == 0
            && rook_wasm_session_trim_memory(sess) == WasmStatusCode::Ok
            && rook_wasm_session_trim_memory(0) == WasmStatusCode::InvalidHandle
            && rook_wasm_session_reset(sess) == WasmStatusCode::Ok
            && rook_wasm_session_reset(0) == WasmStatusCode::InvalidHandle
            && rook_wasm_session_free(sess) == WasmStatusCode::Ok
            && rook_wasm_session_free(sess) == WasmStatusCode::InvalidHandle,
        "session lifecycle",
    )?;

    // VFS & Clock C-ABI exports
    let p_buf = alloc_filled_buf(b"lib/helper.R", 1);
    let d_buf = alloc_filled_buf(b"add2 <- function(x) x + 2.0", 8);
    let empty_p = alloc_filled_buf(b"   ", 1);
    let mut out_b: u32 = 0;
    ensure(
        rook_wasm_vfs_write(0, d_buf) == WasmStatusCode::InvalidHandle
            && rook_wasm_vfs_write(p_buf, 0) == WasmStatusCode::InvalidHandle
            && rook_wasm_vfs_write(empty_p, d_buf) == WasmStatusCode::RuntimeError
            && rook_wasm_vfs_write(p_buf, d_buf) == WasmStatusCode::Ok,
        "vfs write",
    )?;
    // SAFETY: `&mut out_b` is a valid stack `u32` pointer; null case also tested.
    unsafe {
        ensure(
            rook_wasm_vfs_read(p_buf, core::ptr::null_mut()) == WasmStatusCode::InvalidHandle
                && rook_wasm_vfs_read(0, &raw mut out_b) == WasmStatusCode::InvalidHandle
                && rook_wasm_vfs_read(empty_p, &raw mut out_b) == WasmStatusCode::RuntimeError
                && rook_wasm_vfs_read(p_buf, &raw mut out_b) == WasmStatusCode::Ok,
            "vfs read",
        )?;
        let content = read_and_free_utf8(out_b);
        ensure(content.contains("add2"), "vfs content matches")?;
        ensure(
            rook_wasm_vfs_list(core::ptr::null_mut()) == WasmStatusCode::InvalidHandle
                && rook_wasm_vfs_list(&raw mut out_b) == WasmStatusCode::Ok,
            "vfs list",
        )?;
        let list_txt = read_and_free_utf8(out_b);
        ensure(list_txt.contains("lib/helper.R"), "vfs list contains file")?;
    }
    ensure(
        rook_wasm_vfs_remove(0) == WasmStatusCode::InvalidHandle
            && rook_wasm_vfs_remove(p_buf) == WasmStatusCode::Ok
            && rook_wasm_vfs_remove(p_buf) == WasmStatusCode::RuntimeError,
        "vfs remove",
    )?;
    let _ = rook_wasm_buf_free(p_buf);
    let _ = rook_wasm_buf_free(d_buf);
    let _ = rook_wasm_buf_free(empty_p);

    rook_wasm_set_clock_micros(12_345);
    ensure(
        rook_wasm_clock_micros() == 12_345 && rook_wasm_clock_micros() == 12_346,
        "clock C-ABI",
    )
}

/// Verifies `eval_utf8`, `compile_rookb`, `eval_rookb`, `compile_kernel_wasm`, `format_utf8`, `check_utf8`, and diagnostics.
#[test]
#[allow(clippy::too_many_lines)]
fn ffi_eval_compile_format_check_and_diagnostics_cover_all_branches() -> RookResult<()> {
    let sess = rook_wasm_session_new();
    let bad_utf8 = alloc_filled_buf(&[0xFF, 0xFE], 1);
    let bad_syn = alloc_filled_buf(b"x <- (1 +", 1);
    let rt_boom = alloc_filled_buf(b"stop('boom')", 1);
    let vfs_miss = alloc_filled_buf(b"source(\"no_such_vfs.R\")", 1);
    let mut val_id: u32 = 0;
    let mut out_buf: u32 = 0;

    // SAFETY: Stack `&raw mut` pointers are valid and properly aligned; null guards are explicitly tested.
    unsafe {
        ensure(
            rook_wasm_eval_utf8(sess, bad_syn, core::ptr::null_mut())
                == WasmStatusCode::InvalidHandle
                && rook_wasm_eval_utf8(sess, 0, &raw mut val_id) == WasmStatusCode::InvalidHandle
                && rook_wasm_eval_utf8(sess, bad_utf8, &raw mut val_id)
                    == WasmStatusCode::InvalidUtf8
                && rook_wasm_eval_utf8(0, bad_syn, &raw mut val_id)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_eval_utf8(sess, bad_syn, &raw mut val_id)
                    == WasmStatusCode::SyntaxOrSemaError
                && rook_wasm_eval_utf8(sess, rt_boom, &raw mut val_id)
                    == WasmStatusCode::RuntimeError,
            "eval_utf8 error arms",
        )?;

        // Mount one dummy VFS file so `expand_virtual_source_directives` runs and catches missing `source(...)`
        let dummy_p = alloc_filled_buf(b"dummy.R", 1);
        let dummy_d = alloc_filled_buf(b"1L", 1);
        let _ = rook_wasm_vfs_write(dummy_p, dummy_d);
        ensure(
            rook_wasm_eval_utf8(sess, vfs_miss, &raw mut val_id) == WasmStatusCode::RuntimeError,
            "missing VFS source() recorded",
        )?;
        let _ = rook_wasm_vfs_remove(dummy_p);
        let _ = rook_wasm_buf_free(dummy_p);
        let _ = rook_wasm_buf_free(dummy_d);

        ensure(
            rook_wasm_last_error_code(sess, core::ptr::null_mut()) == WasmStatusCode::InvalidHandle
                && rook_wasm_last_error_code(0, &raw mut out_buf) == WasmStatusCode::InvalidHandle
                && rook_wasm_last_error_code(sess, &raw mut out_buf) == WasmStatusCode::Ok,
            "last_error_code",
        )?;
        let code_str = read_and_free_utf8(out_buf);
        ensure(code_str == "E0908", "recorded E0908 code")?;

        ensure(
            rook_wasm_last_error_rendered(sess, core::ptr::null_mut())
                == WasmStatusCode::InvalidHandle
                && rook_wasm_last_error_rendered(0, &raw mut out_buf)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_last_error_rendered(sess, &raw mut out_buf) == WasmStatusCode::Ok,
            "last_error_rendered",
        )?;
        let rendered = read_and_free_utf8(out_buf);
        ensure(rendered.contains("E0908"), "rendered diagnostic")?;

        // Evaluate all R value tags (1..=8) + compact sequence + stdout
        for (expr, expected_tag) in [
            (&b"NULL"[..], WasmValueTag::Null),
            (&b"TRUE"[..], WasmValueTag::Logical),
            (&b"1L:4L"[..], WasmValueTag::Integer),
            (&b"c(1.5, 2.5)"[..], WasmValueTag::Double),
            (&b"\"rook\""[..], WasmValueTag::Character),
            (&b"as.raw(7L)"[..], WasmValueTag::Raw),
            (&b"1+2i"[..], WasmValueTag::Complex),
            (&b"list(1L)"[..], WasmValueTag::Composite),
            (&b".rook_constant_rep(1.0, 2L)"[..], WasmValueTag::Composite),
            (
                &b".rook_make_weakref(new.env())"[..],
                WasmValueTag::Composite,
            ),
        ] {
            let eb = alloc_filled_buf(expr, 1);
            ensure(
                rook_wasm_eval_utf8(sess, eb, &raw mut val_id) == WasmStatusCode::Ok
                    && rook_wasm_val_type_tag(sess, val_id) == expected_tag.code(),
                "value tag match",
            )?;
            let _ = rook_wasm_val_free(sess, val_id);
            let _ = rook_wasm_buf_free(eb);
        }
        ensure(
            rook_wasm_val_type_tag(0, val_id) == 0 && rook_wasm_val_type_tag(sess, 0) == 0,
            "invalid value tag is 0",
        )?;

        ensure(
            rook_wasm_take_stdout(sess, core::ptr::null_mut()) == WasmStatusCode::InvalidHandle
                && rook_wasm_take_stdout(0, &raw mut out_buf) == WasmStatusCode::InvalidHandle
                && rook_wasm_take_stdout(sess, &raw mut out_buf) == WasmStatusCode::Ok,
            "take_stdout",
        )?;
        let stdout_txt = read_and_free_utf8(out_buf);
        ensure(stdout_txt.contains("[1] TRUE"), "captured stdout")?;

        // compile_rookb + eval_rookb across opt levels 0..=3
        let good_src = alloc_filled_buf(b"sq <- function(x) x * x\nsq(9.0)", 1);
        for opt in [0_u8, 1, 2, 3] {
            ensure(
                rook_wasm_compile_rookb(good_src, opt, &raw mut out_buf) == WasmStatusCode::Ok,
                "compile_rookb",
            )?;
            if opt == 3 {
                ensure(
                    rook_wasm_eval_rookb(sess, out_buf, &raw mut val_id) == WasmStatusCode::Ok
                        && rook_wasm_val_len(sess, val_id) == 1,
                    "eval_rookb",
                )?;
                ensure(
                    rook_wasm_val_format_utf8(sess, val_id, core::ptr::null_mut())
                        == WasmStatusCode::InvalidHandle
                        && rook_wasm_val_format_utf8(sess, 0, &raw mut out_buf)
                            == WasmStatusCode::InvalidHandle,
                    "val_format_utf8 invalid",
                )?;
                let mut fmt_val_b: u32 = 0;
                ensure(
                    rook_wasm_val_format_utf8(sess, val_id, &raw mut fmt_val_b)
                        == WasmStatusCode::Ok,
                    "val_format_utf8 ok",
                )?;
                ensure(
                    read_and_free_utf8(fmt_val_b).contains("81"),
                    "formatted value 81",
                )?;
                let _ = rook_wasm_val_free(sess, val_id);
            }
            let _ = rook_wasm_buf_free(out_buf);
        }
        ensure(
            rook_wasm_compile_rookb(good_src, 2, core::ptr::null_mut())
                == WasmStatusCode::InvalidHandle
                && rook_wasm_compile_rookb(0, 2, &raw mut out_buf) == WasmStatusCode::InvalidHandle
                && rook_wasm_compile_rookb(bad_syn, 2, &raw mut out_buf)
                    == WasmStatusCode::SyntaxOrSemaError
                && rook_wasm_eval_rookb(sess, good_src, core::ptr::null_mut())
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_eval_rookb(sess, 0, &raw mut val_id) == WasmStatusCode::InvalidHandle
                && rook_wasm_eval_rookb(0, good_src, &raw mut val_id)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_eval_rookb(sess, good_src, &raw mut val_id)
                    == WasmStatusCode::BundleCorrupt,
            "rookb error arms",
        )?;

        // compile_kernel_wasm (O0/O3, simd128/relaxed-simd), format_utf8, check_utf8
        for (opt, relaxed) in [(0_u8, false), (3_u8, true)] {
            ensure(
                rook_wasm_compile_kernel_wasm(good_src, opt, relaxed, &raw mut out_buf)
                    == WasmStatusCode::Ok,
                "compile_kernel_wasm ok",
            )?;
            ensure(rook_wasm_buf_len(out_buf) > 8, "emitted .wasm bytes")?;
            let _ = rook_wasm_buf_free(out_buf);
        }
        for lossless in [false, true] {
            ensure(
                rook_wasm_format_utf8(good_src, lossless, &raw mut out_buf) == WasmStatusCode::Ok,
                "format_utf8 ok",
            )?;
            ensure(read_and_free_utf8(out_buf).contains("sq"), "formatted text")?;
        }
        ensure(
            rook_wasm_compile_kernel_wasm(good_src, 3, false, core::ptr::null_mut())
                == WasmStatusCode::InvalidHandle
                && rook_wasm_compile_kernel_wasm(0, 3, false, &raw mut out_buf)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_compile_kernel_wasm(bad_syn, 3, false, &raw mut out_buf)
                    == WasmStatusCode::SyntaxOrSemaError
                && rook_wasm_format_utf8(good_src, false, core::ptr::null_mut())
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_format_utf8(0, false, &raw mut out_buf)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_format_utf8(bad_syn, false, &raw mut out_buf)
                    == WasmStatusCode::SyntaxOrSemaError
                && rook_wasm_check_utf8(good_src) == WasmStatusCode::Ok
                && rook_wasm_check_utf8(0) == WasmStatusCode::InvalidHandle
                && rook_wasm_check_utf8(bad_syn) == WasmStatusCode::SyntaxOrSemaError,
            "compile_kernel_wasm, format_utf8, and check_utf8 error arms",
        )?;
        let _ = rook_wasm_buf_free(good_src);
    }

    let _ = rook_wasm_buf_free(bad_utf8);
    let _ = rook_wasm_buf_free(bad_syn);
    let _ = rook_wasm_buf_free(rt_boom);
    let _ = rook_wasm_buf_free(vfs_miss);
    let _ = rook_wasm_session_free(sess);
    Ok(())
}

/// Verifies zero-copy `Float64Array` / `Int32Array` binding, `SIMD128` `NA` finalization, and value views.
#[test]
#[allow(clippy::too_many_lines)]
fn ffi_zero_copy_f64_and_i32_typed_array_bridge_covers_all_branches() -> RookResult<()> {
    let sess = rook_wasm_session_new();
    let name_x = alloc_filled_buf(b"x_vec", 1);
    let name_y = alloc_filled_buf(b"y_int", 1);
    let name_empty_str = alloc_filled_buf(b"   ", 1);
    let name_z = alloc_filled_buf(b"z_empty", 1);
    let mut f64_write_ptr: *mut f64 = core::ptr::null_mut();
    let mut i32_write_ptr: *mut i32 = core::ptr::null_mut();

    // SAFETY: Stack pointers are valid; returned `f64_write_ptr` / `i32_write_ptr` point to `4` elements.
    unsafe {
        ensure(
            rook_wasm_bind_f64_vec(sess, name_x, 4, true, core::ptr::null_mut())
                == WasmStatusCode::InvalidHandle
                && rook_wasm_bind_f64_vec(sess, name_x, u32::MAX, true, &raw mut f64_write_ptr)
                    == WasmStatusCode::MemoryLimitExceeded
                && rook_wasm_bind_f64_vec(sess, name_empty_str, 4, true, &raw mut f64_write_ptr)
                    == WasmStatusCode::SyntaxOrSemaError
                && rook_wasm_bind_f64_vec(sess, 0, 4, true, &raw mut f64_write_ptr)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_bind_f64_vec(0, name_x, 4, true, &raw mut f64_write_ptr)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_bind_f64_vec(sess, name_z, 0, true, &raw mut f64_write_ptr)
                    == WasmStatusCode::Ok
                && rook_wasm_bind_f64_vec(sess, name_x, 4, false, &raw mut f64_write_ptr)
                    == WasmStatusCode::Ok,
            "bind_f64_vec branches",
        )?;
        let f_slice = core::slice::from_raw_parts_mut(f64_write_ptr, 4);
        f_slice.copy_from_slice(&[10.0, 20.0, 30.0, 40.0]);
        ensure(
            rook_wasm_finalize_f64_vec(sess, name_x) == WasmStatusCode::Ok
                && rook_wasm_finalize_f64_vec(0, name_x) == WasmStatusCode::InvalidHandle
                && rook_wasm_finalize_f64_vec(sess, 0) == WasmStatusCode::InvalidHandle
                && rook_wasm_finalize_f64_vec(sess, name_empty_str) == WasmStatusCode::RuntimeError,
            "finalize_f64_vec branches",
        )?;

        ensure(
            rook_wasm_bind_i32_vec(sess, name_y, 4, true, core::ptr::null_mut())
                == WasmStatusCode::InvalidHandle
                && rook_wasm_bind_i32_vec(sess, name_y, u32::MAX, true, &raw mut i32_write_ptr)
                    == WasmStatusCode::MemoryLimitExceeded
                && rook_wasm_bind_i32_vec(sess, name_empty_str, 4, true, &raw mut i32_write_ptr)
                    == WasmStatusCode::SyntaxOrSemaError
                && rook_wasm_bind_i32_vec(sess, 0, 4, true, &raw mut i32_write_ptr)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_bind_i32_vec(0, name_y, 4, true, &raw mut i32_write_ptr)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_bind_i32_vec(sess, name_z, 0, true, &raw mut i32_write_ptr)
                    == WasmStatusCode::Ok
                && rook_wasm_bind_i32_vec(sess, name_y, 4, true, &raw mut i32_write_ptr)
                    == WasmStatusCode::Ok,
            "bind_i32_vec branches",
        )?;
        let i_slice = core::slice::from_raw_parts_mut(i32_write_ptr, 4);
        i_slice.copy_from_slice(&[1, 2, 3, 4]);
        ensure(
            rook_wasm_finalize_f64_vec(sess, name_y) == WasmStatusCode::RuntimeError,
            "finalize_f64_vec rejects integer binding",
        )?;

        // Evaluate `x_vec * 2.0` and `y_int + 10L` and inspect zero-copy read views!
        let expr_d = alloc_filled_buf(b"x_vec * 2.0", 1);
        let expr_i = alloc_filled_buf(b"y_int + 10L", 1);
        let mut vd: u32 = 0;
        let mut vi: u32 = 0;
        ensure(
            rook_wasm_eval_utf8(sess, expr_d, &raw mut vd) == WasmStatusCode::Ok
                && rook_wasm_eval_utf8(sess, expr_i, &raw mut vi) == WasmStatusCode::Ok,
            "evaluated zero-copy vector expressions",
        )?;
        let d_ptr = rook_wasm_val_f64_ptr(sess, vd);
        let i_ptr = rook_wasm_val_i32_ptr(sess, vi);
        ensure(
            !d_ptr.is_null()
                && !i_ptr.is_null()
                && rook_wasm_val_f64_ptr(sess, vi).is_null()
                && rook_wasm_val_f64_ptr(0, vd).is_null()
                && rook_wasm_val_i32_ptr(sess, vd).is_null()
                && rook_wasm_val_i32_ptr(0, vi).is_null()
                && rook_wasm_val_len(0, vd) == 0,
            "type-checked zero-copy view pointers",
        )?;
        let d_out = core::slice::from_raw_parts(d_ptr, 4);
        let i_out = core::slice::from_raw_parts(i_ptr, 4);
        ensure(
            d_out == [20.0, 40.0, 60.0, 80.0] && i_out == [11, 12, 13, 14],
            "zero-copy Float64Array and Int32Array results exact",
        )?;
        ensure(
            rook_wasm_val_free(0, vd) == WasmStatusCode::InvalidHandle
                && rook_wasm_val_free(sess, vd) == WasmStatusCode::Ok
                && rook_wasm_val_free(sess, vd) == WasmStatusCode::InvalidHandle
                && rook_wasm_val_free(sess, vi) == WasmStatusCode::Ok,
            "val_free branches",
        )?;
        // Exercise CoW-aliased `finalize_f64_vec`, empty double/int/null zero-copy views, and arena caps!
        let alias_expr = alloc_filled_buf(b"alias_x <- x_vec", 1);
        let zero_dbl_expr = alloc_filled_buf(b"double(0)", 1);
        let zero_int_expr = alloc_filled_buf(b"integer(0)", 1);
        let null_expr = alloc_filled_buf(b"NULL", 1);
        let rookb_src = alloc_filled_buf(b"1L + 2L", 1);
        let mut v_alias: u32 = 0;
        let mut val_zero_dbl: u32 = 0;
        let mut val_zero_int: u32 = 0;
        let mut v_null: u32 = 0;
        let mut rookb_buf: u32 = 0;
        ensure(
            rook_wasm_eval_utf8(sess, alias_expr, &raw mut v_alias) == WasmStatusCode::Ok
                && rook_wasm_finalize_f64_vec(sess, name_x) == WasmStatusCode::Ok
                && rook_wasm_eval_utf8(sess, zero_dbl_expr, &raw mut val_zero_dbl)
                    == WasmStatusCode::Ok
                && rook_wasm_eval_utf8(sess, zero_int_expr, &raw mut val_zero_int)
                    == WasmStatusCode::Ok
                && rook_wasm_eval_utf8(sess, null_expr, &raw mut v_null) == WasmStatusCode::Ok
                && rook_wasm_val_f64_ptr(sess, val_zero_dbl).is_null()
                && rook_wasm_val_f64_ptr(sess, v_null).is_null()
                && rook_wasm_val_i32_ptr(sess, val_zero_int).is_null()
                && rook_wasm_val_i32_ptr(sess, v_null).is_null()
                && rook_wasm_compile_rookb(rookb_src, 2, &raw mut rookb_buf) == WasmStatusCode::Ok,
            "aliased finalize_f64_vec and empty/null zero-copy views",
        )?;
        let _ = rook_wasm_val_free(sess, v_alias);
        let _ = rook_wasm_val_free(sess, val_zero_dbl);
        let _ = rook_wasm_val_free(sess, val_zero_int);
        let _ = rook_wasm_val_free(sess, v_null);

        // Exercise `MemoryLimitExceeded` across `store_output_buf`, `eval_utf8`, and `eval_rookb`,
        // plus out-of-range / stale / forged-freed handles inside `librook_wasm` arenas!
        rook_wasm_set_max_arena_slots(1);
        let mut capped_out: u32 = 0;
        ensure(
            rook_wasm_format_utf8(rookb_src, false, &raw mut capped_out)
                == WasmStatusCode::MemoryLimitExceeded,
            "buffer arena cap triggers MemoryLimitExceeded in store_output_buf",
        )?;
        // Hold 1 live value so a 2nd value triggers `MemoryLimitExceeded` in `eval_utf8` & `eval_rookb`.
        let mut held_val: u32 = 0;
        ensure(
            rook_wasm_eval_utf8(sess, rookb_src, &raw mut held_val) == WasmStatusCode::Ok
                && rook_wasm_eval_utf8(sess, rookb_src, &raw mut capped_out)
                    == WasmStatusCode::MemoryLimitExceeded
                && rook_wasm_eval_rookb(sess, rookb_buf, &raw mut capped_out)
                    == WasmStatusCode::MemoryLimitExceeded,
            "value arena cap triggers MemoryLimitExceeded in eval_utf8 and eval_rookb",
        )?;
        let _ = rook_wasm_val_free(sess, held_val);
        rook_wasm_set_max_arena_slots(u32::MAX);
        rook_wasm_set_max_arena_slots(0);
        let _ = rook_wasm_buf_free(alias_expr);
        let _ = rook_wasm_buf_free(zero_dbl_expr);
        let _ = rook_wasm_buf_free(zero_int_expr);
        let _ = rook_wasm_buf_free(null_expr);
        let _ = rook_wasm_buf_free(rookb_src);
        let _ = rook_wasm_buf_free(rookb_buf);

        let _ = rook_wasm_buf_free(expr_d);
        let _ = rook_wasm_buf_free(expr_i);
    }

    let _ = rook_wasm_buf_free(name_x);
    let _ = rook_wasm_buf_free(name_y);
    let _ = rook_wasm_buf_free(name_empty_str);
    let _ = rook_wasm_buf_free(name_z);
    let _ = rook_wasm_session_free(sess);

    // Exercise out-of-range, stale ABA, forged-freed, and free-list reuse on `librook_wasm`'s own session arena!
    let oor_sess = pack_handle(1, 999).map_or(0, core::num::NonZeroU32::get);
    let next_gen = unpack_handle(sess).map_or(0, |(g, idx)| {
        pack_handle(next_generation(g), idx).map_or(0, core::num::NonZeroU32::get)
    });
    ensure(
        rook_wasm_session_heap_bytes(oor_sess) == 0
            && rook_wasm_session_heap_bytes(sess) == 0
            && rook_wasm_session_heap_bytes(next_gen) == 0
            && rook_wasm_session_reset(oor_sess) == WasmStatusCode::InvalidHandle
            && rook_wasm_session_reset(sess) == WasmStatusCode::InvalidHandle
            && rook_wasm_session_reset(next_gen) == WasmStatusCode::InvalidHandle
            && rook_wasm_session_free(oor_sess) == WasmStatusCode::InvalidHandle
            && rook_wasm_session_free(sess) == WasmStatusCode::InvalidHandle
            && rook_wasm_session_free(next_gen) == WasmStatusCode::InvalidHandle,
        "session arena out-of-range, stale ABA, and forged-freed errors",
    )?;
    let reused_sess = rook_wasm_session_new();
    let canvas_src = alloc_filled_buf(
        b"wasmCanvasDevice(width = 4, height = 3)\nplot(1:3, c(2, 5, 4))\ndev.off()",
        1,
    );
    let mut canvas_val: u32 = 0;
    let mut canvas_buf: u32 = 0;
    // SAFETY: `canvas_val` and `canvas_buf` are valid aligned `u32` stack slots, and null/invalid cases are tested explicitly.
    unsafe {
        ensure(
            rook_wasm_take_canvas_stream(reused_sess, core::ptr::null_mut())
                == WasmStatusCode::InvalidHandle
                && rook_wasm_take_canvas_stream(oor_sess, &raw mut canvas_buf)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_eval_utf8(reused_sess, canvas_src, &raw mut canvas_val)
                    == WasmStatusCode::Ok
                && rook_wasm_take_canvas_stream(reused_sess, &raw mut canvas_buf)
                    == WasmStatusCode::Ok
                && rook_wasm_buf_len(canvas_buf) > 29,
            "rook_wasm_take_canvas_stream null, invalid handle, and RKCV stream drain",
        )?;
    }
    let _ = rook_wasm_val_free(reused_sess, canvas_val);
    let _ = rook_wasm_buf_free(canvas_buf);
    let _ = rook_wasm_buf_free(canvas_src);
    ensure(
        reused_sess != 0 && rook_wasm_session_free(reused_sess) == WasmStatusCode::Ok,
        "session arena free-list reuse",
    )?;
    Ok(())
}

/// Calls a `passglass_*_json` export using `passglass_alloc`/`passglass_free` and decodes the JSON result.
///
/// # Arguments
/// * `call_fn` - Unsafe `extern "C"` showcase entrypoint.
/// * `req` - UTF-8 JSON request text.
///
/// # Returns
/// Pair `(status_code, parsed_json_value)`.
///
/// # Errors
/// Returns [`RookError`] if `passglass_alloc` fails or response JSON fails to parse.
fn invoke_passglass_json(
    call_fn: unsafe extern "C" fn(*const u8, u32) -> u32,
    req: &str,
) -> RookResult<(u32, serde_json::Value)> {
    let bytes = req.as_bytes();
    let len = u32::try_from(bytes.len()).unwrap_or(0);
    let ptr = passglass_alloc(len);
    ensure(!ptr.is_null(), "passglass_alloc succeeded")?;
    if !bytes.is_empty() {
        // SAFETY: `passglass_alloc(len)` returned at least `bytes.len()` writable bytes at `ptr`.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
    }
    // SAFETY: `[ptr..ptr + len]` is initialized and readable.
    let status = unsafe { call_fn(ptr, len) };
    passglass_free(ptr, len);

    let out_ptr = passglass_result_ptr();
    let out_len = usize::try_from(passglass_result_len()).unwrap_or(0);
    ensure(
        !out_ptr.is_null() && out_len > 0,
        "passglass_result non-empty",
    )?;
    // SAFETY: `[out_ptr..out_ptr + out_len]` is owned by `passglass_result_buf`.
    let out_slice = unsafe { core::slice::from_raw_parts(out_ptr, out_len) };
    let val: serde_json::Value =
        serde_json::from_slice(out_slice).map_err(|e| RookError::Codegen {
            message: format!("invalid passglass JSON response: {e}"),
        })?;
    Ok((status, val))
}

/// Verifies 100% line and branch coverage across `rook-wasm::showcase` and all `passglass_*` C-ABI exports.
#[test]
#[allow(clippy::too_many_lines)]
fn passglass_showcase_compile_run_debug_and_c_abi_cover_all_branches() -> RookResult<()> {
    use rook_codegen::OptLevel;
    use rook_core::RLanguageVersion;
    use rook_eval::debugger::TracebackFrame;
    use std::collections::BTreeSet;

    // 1. `WasmStatusCode::code()`, `WasmDebugSessionId`, `ShowcaseDebugCommand::parse_token`, `traceback_frame_to_json`
    ensure(
        WasmStatusCode::Ok.code() == 0
            && WasmStatusCode::InvalidHandle.code() == 1
            && WasmStatusCode::SyntaxOrSemaError.code() == 2
            && WasmStatusCode::RuntimeError.code() == 3
            && WasmStatusCode::CodegenError.code() == 4
            && WasmStatusCode::MemoryLimitExceeded.code() == 5
            && WasmStatusCode::InvalidUtf8.code() == 6
            && WasmStatusCode::BundleCorrupt.code() == 7,
        "WasmStatusCode::code exhaustively maps 0..=7",
    )?;
    let dbg_handle = WasmDebugSessionId(core::num::NonZeroU32::MIN);
    ensure(
        dbg_handle.0.get() == 1,
        "WasmDebugSessionId transparent NonZeroU32",
    )?;

    for (tok, expected) in [
        ("Start", ShowcaseDebugCommand::Start),
        ("continue", ShowcaseDebugCommand::Continue),
        ("cont", ShowcaseDebugCommand::Continue),
        ("StepInto", ShowcaseDebugCommand::StepInto),
        ("step_into", ShowcaseDebugCommand::StepInto),
        ("StepOver", ShowcaseDebugCommand::StepOver),
        ("step_over", ShowcaseDebugCommand::StepOver),
        ("StepOut", ShowcaseDebugCommand::StepOut),
        ("step_out", ShowcaseDebugCommand::StepOut),
        ("StepBack", ShowcaseDebugCommand::StepBack),
        ("step_back", ShowcaseDebugCommand::StepBack),
        ("SyncBreakpoints", ShowcaseDebugCommand::SyncBreakpoints),
        ("sync_breakpoints", ShowcaseDebugCommand::SyncBreakpoints),
        ("Dispose", ShowcaseDebugCommand::Dispose),
        ("stop", ShowcaseDebugCommand::Dispose),
    ] {
        ensure(ShowcaseDebugCommand::parse_token(tok)? == expected, tok)?;
    }
    ensure(
        ShowcaseDebugCommand::parse_token("unknown_action").is_err(),
        "unknown ShowcaseDebugCommand rejected",
    )?;

    let tf_valid = traceback_frame_to_json(&TracebackFrame {
        call_lines: vec!["inc(1L)".to_owned()],
        srcref_loc: Some("demo.R#12".to_owned()),
    });
    let tf_nonnum = traceback_frame_to_json(&TracebackFrame {
        call_lines: vec!["inc(1L)".to_owned()],
        srcref_loc: Some("demo.R#nan".to_owned()),
    });
    let tf_nohash = traceback_frame_to_json(&TracebackFrame {
        call_lines: vec!["inc(1L)".to_owned()],
        srcref_loc: Some("raw_loc".to_owned()),
    });
    let tf_none = traceback_frame_to_json(&TracebackFrame {
        call_lines: vec!["inc(1L)".to_owned()],
        srcref_loc: None,
    });
    ensure(
        tf_valid.get("srcref").and_then(serde_json::Value::as_str) == Some("demo.R:12")
            && tf_valid.get("line").and_then(serde_json::Value::as_u64) == Some(12)
            && tf_nonnum
                .get("line")
                .is_some_and(serde_json::Value::is_null)
            && tf_nohash.get("srcref").and_then(serde_json::Value::as_str) == Some("raw_loc")
            && tf_none
                .get("srcref")
                .is_some_and(serde_json::Value::is_null),
        "traceback_frame_to_json covers all srcref shapes",
    )?;

    // 2. C-ABI pointer/length edge cases (`passglass_abi_version`, `passglass_alloc`, `passglass_free`, null/oversized/bad-utf8/arena-full)
    // Run on a dedicated OS thread first to test initial `None` `passglass_result_ptr` / `passglass_result_len` cleanly!
    let init_ok = std::thread::spawn(|| {
        passglass_abi_version() == ROOK_WASM_ABI_VERSION
            && passglass_result_ptr().is_null()
            && passglass_result_len() == 0
    })
    .join()
    .unwrap_or(false);
    ensure(
        init_ok,
        "fresh thread passglass_result_ptr is null and len is 0",
    )?;

    ensure(
        passglass_alloc(MAX_WASM_SINGLE_BUF_BYTES.saturating_add(1)).is_null(),
        "oversized passglass_alloc returns null",
    )?;
    passglass_free(core::ptr::null_mut(), 0);
    let p_tmp = passglass_alloc(16);
    ensure(!p_tmp.is_null(), "16-byte passglass_alloc")?;
    passglass_free(p_tmp, 16);
    passglass_free(p_tmp, 16); // freeing unknown/already-freed pointer is a safe no-op

    // Safety: null/oversized/empty/invalid-UTF-8 inputs to `passglass_compile_json`
    unsafe {
        ensure(
            passglass_compile_json(core::ptr::null(), 5) == WasmStatusCode::InvalidHandle.code()
                && passglass_compile_json(
                    b"{}".as_ptr(),
                    MAX_WASM_SINGLE_BUF_BYTES.saturating_add(1),
                ) == WasmStatusCode::InvalidHandle.code()
                && passglass_compile_json(core::ptr::null(), 0)
                    == WasmStatusCode::SyntaxOrSemaError.code(),
            "null, oversized, and zero-len passglass_compile_json inputs",
        )?;
        let bad_utf8 = [0xFF_u8, 0xFE_u8];
        ensure(
            passglass_compile_json(bad_utf8.as_ptr(), 2) == WasmStatusCode::InvalidUtf8.code(),
            "invalid UTF-8 rejected with InvalidUtf8",
        )?;
    }

    // Buffer arena exhaustion on `passglass_alloc` and `replace_passglass_result`
    let cap_thread_ok = std::thread::spawn(|| {
        rook_wasm_set_max_arena_slots(1);
        let held = rook_wasm_buf_alloc(8, 1);
        let alloc_null = passglass_alloc(8).is_null();
        // SAFETY: `b"{}"` is a valid 2-byte slice.
        let compile_oom = unsafe { passglass_compile_json(b"{}".as_ptr(), 2) }
            == WasmStatusCode::MemoryLimitExceeded.code();
        let _ = rook_wasm_buf_free(held);
        rook_wasm_set_max_arena_slots(0);
        alloc_null && compile_oom
    })
    .join()
    .unwrap_or(false);
    ensure(
        cap_thread_ok,
        "arena cap triggers null alloc and MemoryLimitExceeded",
    )?;

    // 3. `passglass_compile_json`: all option variants, R 4.0..4.6 gating, strictR46 lints, O0..O3, and correlated outputs
    for bad_compile_req in [
        "{malformed",
        "[1, 2, 3]",
        "{}",
        r#"{"source": 42}"#,
        r#"{"source": "1+1", "std": "r3.6"}"#,
        r#"{"source": "1+1", "std": true}"#,
        r#"{"source": "1+1", "optLevel": 9}"#,
        r#"{"source": "1+1", "optLevel": "O9"}"#,
        r#"{"source": "1+1", "optLevel": false}"#,
        r#"{"source": "1:length(x)", "std": "r4.6", "strictR46": true}"#,
        r#"{"source": "1 |> identity()", "langVersion": "r4.0"}"#,
    ] {
        let (st, body) = invoke_passglass_json(passglass_compile_json, bad_compile_req)?;
        ensure(
            st != WasmStatusCode::Ok.code()
                && body.get("ok") == Some(&serde_json::Value::Bool(false)),
            bad_compile_req,
        )?;
    }

    for opt_json in [
        "null", "0", "1", "2", "3", r#""O0""#, r#""O1""#, r#""O2""#, r#""O3""#,
    ] {
        let req = format!(
            r#"{{"source":"x <- c(1, 2, 3)\nfor (i in 1:length(x)) x[i] <- x[i] * 2\nx","filename":"kern.R","std":null,"optLevel":{opt_json},"strictR46":false}}"#
        );
        let (st, body) = invoke_passglass_json(passglass_compile_json, &req)?;
        ensure(st == WasmStatusCode::Ok.code(), &req)?;
        ensure(
            body.get("mlir")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| s.contains("loc(\"kern.R\":"))
                && body
                    .get("llvmIr")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| s.contains("!dbg"))
                && body
                    .get("wat")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| s.contains("(module"))
                && body
                    .get("wasmSizeBytes")
                    .and_then(serde_json::Value::as_u64)
                    .is_some_and(|n| n > 8)
                && body
                    .get("x86_64Asm")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                && body
                    .get("aarch64Asm")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                && body
                    .get("lints")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|a| !a.is_empty())
                && body
                    .get("lineCorrelations")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|a| !a.is_empty()),
            "compile response populates all IR, ASM, lints, and lineCorrelations",
        )?;
    }

    // 4. `passglass_run_json`: normal execution, fuel exhaustion, syntax errors, and runtime tracebacks
    for bad_run_req in [
        "{}",
        r#"{"source": "1+1", "std": "bad"}"#,
        r#"{"source": "x <- (1 +"}"#,
        r#"{"source": "boom <- function(z) stop('run_boom')\nboom(1L)", "filename": "boom.R"}"#,
    ] {
        let (st, body) = invoke_passglass_json(passglass_run_json, bad_run_req)?;
        ensure(
            st != WasmStatusCode::Ok.code()
                && body.get("ok") == Some(&serde_json::Value::Bool(false)),
            bad_run_req,
        )?;
    }
    let (run_st, run_ok) = invoke_passglass_json(
        passglass_run_json,
        r#"{"source":"vals <- c(2, 4, 6)\ncat('sum=', sum(vals), '\n', sep='')\ndata.frame(v = vals)","std":"r4.6"}"#,
    )?;
    ensure(
        run_st == WasmStatusCode::Ok.code()
            && run_ok.get("fuelExhausted") == Some(&serde_json::Value::Bool(false))
            && run_ok
                .get("stdout")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| s.contains("sum=12"))
            && run_ok
                .get("globalBindings")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|a| !a.is_empty()),
        "passglass_run_json executes RSession and summarizes .GlobalEnv",
    )?;
    let (fuel_st, fuel_body) = invoke_passglass_json(
        passglass_run_json,
        r#"{"source":"k <- 0L\nwhile (TRUE) k <- k + 1L","fuel":4}"#,
    )?;
    ensure(
        fuel_st == WasmStatusCode::Ok.code()
            && fuel_body.get("fuelExhausted") == Some(&serde_json::Value::Bool(true)),
        "passglass_run_json halts runaway loop on fuel exhaustion",
    )?;

    // 5. `passglass_debug_json` & `WasmDebugSession`: full step-through debugger lifecycle + edge cases
    let (mut direct_dbg, _) = WasmDebugSession::start_new(
        "direct.R".to_owned(),
        "x <- 1L",
        RLanguageVersion::R4_6,
        OptLevel::O1,
        BTreeSet::new(),
        100,
    )?;
    ensure(
        direct_dbg
            .apply_step_command(ShowcaseDebugCommand::Start, None, 100)?
            .is_empty(),
        "apply_step_command(Start) no-op arm",
    )?;

    for bad_dbg_req in [
        "{bad",
        "{}",
        r#"{"command": "bogus"}"#,
        r#"{"command": "Start"}"#,
        r#"{"command": "Start", "source": "1+1", "std": "bad"}"#,
        r#"{"command": "Start", "source": "1+1", "optLevel": 99}"#,
        r#"{"command": "Start", "source": "x <- ("}"#,
        r#"{"command": "Dispose"}"#,
        r#"{"command": "Dispose", "sessionId": 999999}"#,
        r#"{"command": "StepOver"}"#,
        r#"{"command": "StepOver", "sessionId": 999999}"#,
    ] {
        let (st, _) = invoke_passglass_json(passglass_debug_json, bad_dbg_req)?;
        ensure(st != WasmStatusCode::Ok.code(), bad_dbg_req)?;
    }

    // Empty script completes immediately on `Start` and handles `StepBack` / `Continue` when already completed
    let (emp_st, emp_body) =
        invoke_passglass_json(passglass_debug_json, r#"{"command":"Start","source":""}"#)?;
    let emp_sid = emp_body
        .get("sessionId")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    ensure(
        emp_st == WasmStatusCode::Ok.code()
            && emp_body.get("state").and_then(serde_json::Value::as_str) == Some("completed"),
        "empty script completes on Start",
    )?;
    let _ = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepBack","sessionId":{emp_sid}}}"#),
    )?;
    let _ = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{emp_sid}}}"#),
    )?;
    let (disp_st, _) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Dispose","sessionId":{emp_sid}}}"#),
    )?;
    ensure(
        disp_st == WasmStatusCode::Ok.code(),
        "Dispose empty session",
    )?;

    // Full multi-statement script with closures, S3 dispatch, loop, breakpoints, StepInto/Over/Out/Back, and incremental stdout
    let dbg_script = [
        "inc <- function(v) {",
        "  w <- v + 1L",
        "  w * 2L",
        "}",
        "fmt.box <- function(x) paste0('box:', unclass(x))",
        "fmt <- function(x) UseMethod('fmt')",
        "acc <- 0L",
        "for (k in 1:3) {",
        "  acc <- acc + inc(k)",
        "}",
        "msg <- fmt(structure(acc, class = 'box'))",
        "cat(msg, '\\n', sep = '')",
        "df <- data.frame(k = 1:2, v = c(acc, acc + 1L))",
    ]
    .join("\n");
    let start_req = serde_json::json!({
        "command": "Start",
        "filename": "step.R",
        "source": dbg_script,
        "breakpoints": [0, "ignore", 9],
    })
    .to_string();
    let (st0, b0) = invoke_passglass_json(passglass_debug_json, &start_req)?;
    let sid = b0
        .get("sessionId")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    ensure(
        st0 == WasmStatusCode::Ok.code()
            && b0.get("state").and_then(serde_json::Value::as_str) == Some("paused")
            && b0.get("stepOrdinal").and_then(serde_json::Value::as_u64) == Some(0)
            && b0.get("canStepBack") == Some(&serde_json::Value::Bool(false)),
        "Start paused at ordinal 0",
    )?;

    // StepBack at ordinal 0 stays at ordinal 0
    let (_, b_back0) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepBack","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_back0
            .get("stepOrdinal")
            .and_then(serde_json::Value::as_u64)
            == Some(0),
        "StepBack at ordinal 0 stays at 0",
    )?;

    // SyncBreakpoints
    let (_, b_sync) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"SyncBreakpoints","sessionId":{sid},"breakpoints":[9,12]}}"#),
    )?;
    ensure(
        b_sync
            .get("breakpoints")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|a| a.len() == 2),
        "SyncBreakpoints updated line breakpoints",
    )?;

    // Continue -> hits breakpoint at line 9 (`acc <- acc + inc(k)`)
    let (_, b_bp9) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_bp9.get("sourceLine").and_then(serde_json::Value::as_u64) == Some(9),
        "Continue hit breakpoint at line 9",
    )?;

    // StepInto -> enters closure `inc(k)` at line 2 (`w <- v + 1L`)
    let (_, b_in_inc) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepInto","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_in_inc
            .get("sourceLine")
            .and_then(serde_json::Value::as_u64)
            == Some(2)
            && b_in_inc
                .get("frameBindings")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|fb| !fb.is_empty())
            && b_in_inc
                .get("callStack")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|cs| !cs.is_empty()),
        "StepInto entered inc(k) with frameBindings and callStack",
    )?;

    // StepOut of `inc(k)`, then StepOut of `for` loop (`cur_loop_depth > 0`) -> lands on line 11 (`msg <- fmt(...)`)
    let _ = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepOut","sessionId":{sid},"breakpoints":[12]}}"#),
    )?;
    let (_, b_after_loop) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepOut","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_after_loop
            .get("sourceLine")
            .and_then(serde_json::Value::as_u64)
            == Some(11),
        "StepOut exited enclosing for loop to line 11",
    )?;

    // StepInto S3 generic `fmt` -> StepInto S3 method `fmt.box` -> StepOut
    let _ = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepInto","sessionId":{sid}}}"#),
    )?;
    let (_, b_s3) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepInto","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_s3.get("sourceLine").and_then(serde_json::Value::as_u64) == Some(5),
        "StepInto entered S3 method fmt.box on line 5",
    )?;

    // Continue to breakpoint 12 (`cat(...)`), StepOver `cat(...)` to verify incremental `stdoutDelta`, then StepOver `df <- ...` to completion
    let (_, b_bp12) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_bp12.get("sourceLine").and_then(serde_json::Value::as_u64) == Some(12),
        "Continue paused at breakpoint line 12",
    )?;
    let (_, b_after_cat) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepOver","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_after_cat
            .get("stdoutDelta")
            .and_then(serde_json::Value::as_str)
            == Some("box:18\n"),
        "StepOver streamed exact stdoutDelta",
    )?;
    let (_, b_done) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_done.get("state").and_then(serde_json::Value::as_str) == Some("completed")
            && b_done
                .get("stdoutDelta")
                .and_then(serde_json::Value::as_str)
                == Some("")
            && b_done
                .get("stdoutTotal")
                .and_then(serde_json::Value::as_str)
                == Some("box:18\n"),
        "session completed with preserved stdoutTotal and empty delta",
    )?;

    // StepBack from `completed`, StepBack across periodic snapshots, then Continue forward again
    let (_, b_rewind1) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"StepBack","sessionId":{sid},"breakpoints":[]}}"#),
    )?;
    ensure(
        b_rewind1.get("state").and_then(serde_json::Value::as_str) == Some("paused")
            && b_rewind1
                .get("sourceLine")
                .and_then(serde_json::Value::as_u64)
                == Some(13),
        "StepBack from completed rewound to final statement on line 13",
    )?;
    for _ in 0..5 {
        let _ = invoke_passglass_json(
            passglass_debug_json,
            &format!(r#"{{"command":"StepBack","sessionId":{sid}}}"#),
        )?;
    }
    let (_, b_recont) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_recont.get("state").and_then(serde_json::Value::as_str) == Some("completed"),
        "Continue after multi-checkpoint StepBack completed deterministically",
    )?;
    let _ = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Dispose","sessionId":{sid}}}"#),
    )?;

    // Fuel exhaustion and uncaught runtime error inside `passglass_debug_json`
    let (_, b_loop_start) = invoke_passglass_json(
        passglass_debug_json,
        r#"{"command":"Start","source":"while (TRUE) 1L"}"#,
    )?;
    let loop_sid = b_loop_start
        .get("sessionId")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let (_, b_loop_fuel) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{loop_sid},"fuel":3}}"#),
    )?;
    ensure(
        b_loop_fuel.get("state").and_then(serde_json::Value::as_str) == Some("fuel_exhausted"),
        "debug session reports fuel_exhausted on runaway loop",
    )?;
    let _ = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Dispose","sessionId":{loop_sid}}}"#),
    )?;

    let (_, b_err_start) = invoke_passglass_json(
        passglass_debug_json,
        r#"{"command":"Start","source":"fail_fn <- function() stop('dbg_boom')\nfail_fn()"}"#,
    )?;
    let err_sid = b_err_start
        .get("sessionId")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let (err_step_st, err_step_body) = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{err_sid}}}"#),
    )?;
    ensure(
        err_step_st == WasmStatusCode::RuntimeError.code()
            && err_step_body
                .get("traceback")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|tb| !tb.is_empty()),
        "debug session captures runtime error traceback",
    )?;
    let _ = invoke_passglass_json(
        passglass_debug_json,
        &format!(r#"{{"command":"Dispose","sessionId":{err_sid}}}"#),
    )?;

    Ok(())
}
