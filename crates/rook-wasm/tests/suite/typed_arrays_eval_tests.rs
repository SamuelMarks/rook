// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! UTF-8 / `.rookb` evaluation, `.wasm` compilation, formatting, and zero-copy `TypedArray` bridge tests.

use super::{alloc_filled_buf, read_and_free_utf8};
use rook_error::{RookResult, ensure};
use rook_wasm::{
    WasmStatusCode, WasmValueTag, next_generation, pack_handle, rook_wasm_bind_f64_vec,
    rook_wasm_bind_i32_vec, rook_wasm_buf_free, rook_wasm_buf_len, rook_wasm_check_utf8,
    rook_wasm_compile_kernel_wasm, rook_wasm_compile_rookb, rook_wasm_eval_rookb,
    rook_wasm_eval_utf8, rook_wasm_finalize_f64_vec, rook_wasm_format_utf8,
    rook_wasm_last_error_code, rook_wasm_last_error_rendered, rook_wasm_session_free,
    rook_wasm_session_heap_bytes, rook_wasm_session_new, rook_wasm_session_reset,
    rook_wasm_set_max_arena_slots, rook_wasm_take_canvas_stream, rook_wasm_take_stdout,
    rook_wasm_val_f64_ptr, rook_wasm_val_format_utf8, rook_wasm_val_free, rook_wasm_val_i32_ptr,
    rook_wasm_val_len, rook_wasm_val_type_tag, rook_wasm_vfs_remove, rook_wasm_vfs_write,
    unpack_handle,
};

/// Verifies `eval_utf8`, `last_error_code`, `last_error_rendered`, value tags `1..=8`, and `take_stdout`.
#[test]
fn ffi_eval_utf8_diagnostics_and_value_tags_cover_all_branches() -> RookResult<()> {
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
                && rook_wasm_last_error_code(sess, &raw mut out_buf) == WasmStatusCode::Ok
                && read_and_free_utf8(out_buf) == "E0908",
            "last_error_code E0908",
        )?;
        ensure(
            rook_wasm_last_error_rendered(sess, core::ptr::null_mut())
                == WasmStatusCode::InvalidHandle
                && rook_wasm_last_error_rendered(0, &raw mut out_buf)
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_last_error_rendered(sess, &raw mut out_buf) == WasmStatusCode::Ok
                && read_and_free_utf8(out_buf).contains("E0908"),
            "last_error_rendered E0908",
        )?;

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
            rook_wasm_val_type_tag(0, val_id) == 0
                && rook_wasm_val_type_tag(sess, 0) == 0
                && rook_wasm_take_stdout(sess, core::ptr::null_mut())
                    == WasmStatusCode::InvalidHandle
                && rook_wasm_take_stdout(0, &raw mut out_buf) == WasmStatusCode::InvalidHandle
                && rook_wasm_take_stdout(sess, &raw mut out_buf) == WasmStatusCode::Ok
                && read_and_free_utf8(out_buf).contains("[1] TRUE"),
            "invalid value tag & take_stdout",
        )?;
    }

    for b in [bad_utf8, bad_syn, rt_boom, vfs_miss] {
        let _ = rook_wasm_buf_free(b);
    }
    let _ = rook_wasm_session_free(sess);
    Ok(())
}

/// Verifies `compile_rookb`, `eval_rookb`, `compile_kernel_wasm`, `format_utf8`, and `check_utf8`.
#[test]
fn ffi_compile_rookb_kernel_wasm_format_and_check_cover_all_branches() -> RookResult<()> {
    let sess = rook_wasm_session_new();
    let bad_syn = alloc_filled_buf(b"x <- (1 +", 1);
    let good_src = alloc_filled_buf(b"sq <- function(x) x * x\nsq(9.0)", 1);
    let mut val_id: u32 = 0;
    let mut out_buf: u32 = 0;

    // SAFETY: Stack `&raw mut` pointers are valid and aligned.
    unsafe {
        for opt in [0_u8, 1, 2, 3] {
            ensure(
                rook_wasm_compile_rookb(good_src, opt, &raw mut out_buf) == WasmStatusCode::Ok,
                "compile_rookb",
            )?;
            if opt == 3 {
                ensure(
                    rook_wasm_eval_rookb(sess, out_buf, &raw mut val_id) == WasmStatusCode::Ok
                        && rook_wasm_val_len(sess, val_id) == 1
                        && rook_wasm_val_format_utf8(sess, val_id, core::ptr::null_mut())
                            == WasmStatusCode::InvalidHandle
                        && rook_wasm_val_format_utf8(sess, 0, &raw mut out_buf)
                            == WasmStatusCode::InvalidHandle,
                    "eval_rookb & val_format_utf8 invalid",
                )?;
                let mut fmt_val_b: u32 = 0;
                ensure(
                    rook_wasm_val_format_utf8(sess, val_id, &raw mut fmt_val_b)
                        == WasmStatusCode::Ok
                        && read_and_free_utf8(fmt_val_b).contains("81"),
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

        for (opt, relaxed) in [(0_u8, false), (3_u8, true)] {
            ensure(
                rook_wasm_compile_kernel_wasm(good_src, opt, relaxed, &raw mut out_buf)
                    == WasmStatusCode::Ok
                    && rook_wasm_buf_len(out_buf) > 8,
                "compile_kernel_wasm ok",
            )?;
            let _ = rook_wasm_buf_free(out_buf);
        }
        for lossless in [false, true] {
            ensure(
                rook_wasm_format_utf8(good_src, lossless, &raw mut out_buf) == WasmStatusCode::Ok
                    && read_and_free_utf8(out_buf).contains("sq"),
                "format_utf8 ok",
            )?;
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
    }

    let _ = rook_wasm_buf_free(good_src);
    let _ = rook_wasm_buf_free(bad_syn);
    let _ = rook_wasm_session_free(sess);
    Ok(())
}

/// Verifies zero-copy `Float64Array` / `Int32Array` binding, `SIMD128` `NA` finalization, and value views.
#[test]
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
        core::slice::from_raw_parts_mut(f64_write_ptr, 4)
            .copy_from_slice(&[10.0, 20.0, 30.0, 40.0]);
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
        core::slice::from_raw_parts_mut(i32_write_ptr, 4).copy_from_slice(&[1, 2, 3, 4]);
        ensure(
            rook_wasm_finalize_f64_vec(sess, name_y) == WasmStatusCode::RuntimeError,
            "finalize_f64_vec rejects integer binding",
        )?;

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
                && rook_wasm_val_len(0, vd) == 0
                && core::slice::from_raw_parts(d_ptr, 4) == [20.0, 40.0, 60.0, 80.0]
                && core::slice::from_raw_parts(i_ptr, 4) == [11, 12, 13, 14]
                && rook_wasm_val_free(0, vd) == WasmStatusCode::InvalidHandle
                && rook_wasm_val_free(sess, vd) == WasmStatusCode::Ok
                && rook_wasm_val_free(sess, vd) == WasmStatusCode::InvalidHandle
                && rook_wasm_val_free(sess, vi) == WasmStatusCode::Ok,
            "type-checked zero-copy view pointers & val_free",
        )?;
        let _ = rook_wasm_buf_free(expr_d);
        let _ = rook_wasm_buf_free(expr_i);
    }

    verify_arena_caps_aba_and_canvas_stream(sess, name_x)?;
    for b in [name_x, name_y, name_empty_str, name_z] {
        let _ = rook_wasm_buf_free(b);
    }
    Ok(())
}

/// Exercises COW-aliased `finalize_f64_vec`, arena caps, ABA session errors, and `rook_wasm_take_canvas_stream`.
///
/// # Arguments
/// * `sess` - Active session handle (freed before returning).
/// * `name_x` - Bound `"x_vec"` name buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_arena_caps_aba_and_canvas_stream(sess: u32, name_x: u32) -> RookResult<()> {
    let alias_expr = alloc_filled_buf(b"alias_x <- x_vec", 1);
    let zero_dbl_expr = alloc_filled_buf(b"double(0)", 1);
    let zero_int_expr = alloc_filled_buf(b"integer(0)", 1);
    let null_expr = alloc_filled_buf(b"NULL", 1);
    let rookb_src = alloc_filled_buf(b"1L + 2L", 1);
    let (mut v_alias, mut val_zero_dbl, mut val_zero_int, mut v_null, mut rookb_buf) =
        (0_u32, 0_u32, 0_u32, 0_u32, 0_u32);

    // SAFETY: Stack pointers are valid and aligned.
    unsafe {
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
        for v in [v_alias, val_zero_dbl, val_zero_int, v_null] {
            let _ = rook_wasm_val_free(sess, v);
        }

        rook_wasm_set_max_arena_slots(1);
        let mut capped_out: u32 = 0;
        let mut held_val: u32 = 0;
        ensure(
            rook_wasm_format_utf8(rookb_src, false, &raw mut capped_out)
                == WasmStatusCode::MemoryLimitExceeded
                && rook_wasm_eval_utf8(sess, rookb_src, &raw mut held_val) == WasmStatusCode::Ok
                && rook_wasm_eval_utf8(sess, rookb_src, &raw mut capped_out)
                    == WasmStatusCode::MemoryLimitExceeded
                && rook_wasm_eval_rookb(sess, rookb_buf, &raw mut capped_out)
                    == WasmStatusCode::MemoryLimitExceeded,
            "buffer & value arena caps trigger MemoryLimitExceeded",
        )?;
        let _ = rook_wasm_val_free(sess, held_val);
        rook_wasm_set_max_arena_slots(u32::MAX);
        rook_wasm_set_max_arena_slots(0);
    }
    for b in [
        alias_expr,
        zero_dbl_expr,
        zero_int_expr,
        null_expr,
        rookb_src,
        rookb_buf,
    ] {
        let _ = rook_wasm_buf_free(b);
    }
    let _ = rook_wasm_session_free(sess);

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
    let (mut canvas_val, mut canvas_buf) = (0_u32, 0_u32);
    // SAFETY: Stack pointers are valid and aligned.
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
    )
}
