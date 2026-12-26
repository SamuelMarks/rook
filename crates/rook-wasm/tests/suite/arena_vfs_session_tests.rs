// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Generational arena, `MemoryVfs`, `HostClockState`, buffer, and session C-ABI lifecycle tests.

use super::{alloc_filled_buf, read_and_free_utf8};
use rook_error::{RookError, RookResult, ensure};
use rook_wasm::{
    DEFAULT_MAX_ARENA_SLOTS, GenerationalArena, HostClockState, MAX_WASM_SINGLE_BUF_BYTES,
    MemoryVfs, ROOK_WASM_ABI_VERSION, WasmBufferId, WasmSessionId, WasmStatusCode, WasmValueId,
    classify_error_status, next_generation, normalize_vfs_path, pack_handle, rook_wasm_abi_version,
    rook_wasm_buf_alloc, rook_wasm_buf_free, rook_wasm_buf_len, rook_wasm_buf_ptr,
    rook_wasm_clock_micros, rook_wasm_session_free, rook_wasm_session_heap_bytes,
    rook_wasm_session_new, rook_wasm_session_reset, rook_wasm_session_trim_memory,
    rook_wasm_set_clock_micros, rook_wasm_vfs_list, rook_wasm_vfs_read, rook_wasm_vfs_remove,
    rook_wasm_vfs_write, unpack_handle,
};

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
    let h2 = arena.insert(30)?;
    ensure(h2 != h1 && *arena.get(h2.get())? == 30, "free-list reuse")?;

    verify_memory_vfs_and_clock()
}

/// Exercises `MemoryVfs` path normalization, `source()` directive expansion, and `HostClockState`.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_memory_vfs_and_clock() -> RookResult<()> {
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

/// Verifies error classification, buffer lifecycle, and session lifecycle C-ABI exports.
#[test]
fn ffi_error_classification_buffers_and_sessions_cover_all_branches() -> RookResult<()> {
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
    )
}

/// Verifies `rook_wasm_vfs_*` and `rook_wasm_*_clock_micros` C-ABI exports.
#[test]
fn ffi_vfs_and_clock_c_abi_cover_all_branches() -> RookResult<()> {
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
