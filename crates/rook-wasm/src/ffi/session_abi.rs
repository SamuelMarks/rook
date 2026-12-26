// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Session, buffer, evaluation, and `.wasm` compilation C-ABI exports (`rook-wasm::ffi::session_abi`).

use super::{
    BRIDGE, WasmHostBuffer, WasmSessionSlot, WasmStatusCode, classify_error_status, decode_opt_u8,
};
use rook_codegen::{
    CodegenContext, CrtLinkage, OptLevel, TargetConfig, lower_mlir_to_wasm, lower_rir_to_mlir,
    run_mlir_passes,
};
use rook_core::Unresolved;
use rook_error::RookResult;
use rook_eval::PreloweredBundle;
use rook_eval::value::{RVal, VecBox, materialize_compact_storage};
use rook_hlrir::{lower_sema_module, optimize_hlrir, scalarize_small_vectors};
use rook_parser::parse_source;
use rook_rir::{bufferize_hlrir, optimize_rir};
use rook_sema::analyze_module;
use rook_source::{SourceMap, SymbolInterner};
use rook_unparser::{unparse_canonical, unparse_lossless};
use std::rc::Rc;

/// Materializes lazy `RVal::CompactSeq` values into eager `RVal::Atomic` storage for zero-copy WASM views.
///
/// # Arguments
/// * `val` - Evaluated [`RVal`].
///
/// # Returns
/// Materialized [`RVal`].
///
/// # Errors
/// Propagates any [`materialize_compact_storage`] error.
fn materialize_eval_rval(val: RVal) -> RookResult<RVal> {
    if let RVal::CompactSeq(ref desc, mode, ref attrs) = val {
        materialize_compact_storage(desc, mode).map(|storage| {
            RVal::Atomic(Rc::new(VecBox::with_no_na(
                storage,
                (**attrs).clone(),
                true,
            )))
        })
    } else {
        Ok(val)
    }
}

/// Allocates a zero-initialized linear-memory buffer of `byte_len` bytes aligned to `align_pow2` (`1`, `2`, `4`, `8`).
///
/// # Arguments
/// * `byte_len` - Requested byte capacity (`<= 256 MiB`).
/// * `align_pow2` - Power-of-two byte alignment (`1`, `2`, `4`, or `8`).
///
/// # Returns
/// Non-zero `WasmBufferId` raw handle on success, or `0` on invalid alignment / memory limit (`E0906`).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_buf_alloc(byte_len: u32, align_pow2: u32) -> u32 {
    let Some(slab) = WasmHostBuffer::alloc_aligned(byte_len, align_pow2) else {
        return 0;
    };
    BRIDGE.with(|cell| {
        cell.borrow_mut()
            .buffers
            .insert(slab)
            .map_or(0, core::num::NonZeroU32::get)
    })
}

/// Returns the mutable linear-memory pointer for `buf_id` (`null` on invalid handle).
///
/// # Arguments
/// * `buf_id` - Raw `WasmBufferId` handle.
///
/// # Returns
/// Linear-memory `*mut u8` pointer, or `null` if `buf_id` is invalid.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_buf_ptr(buf_id: u32) -> *mut u8 {
    BRIDGE.with(|cell| {
        cell.borrow_mut()
            .buffers
            .get_mut(buf_id)
            .map_or(core::ptr::null_mut(), WasmHostBuffer::as_mut_ptr)
    })
}

/// Returns the logical byte length of `buf_id` (`0` on invalid handle).
///
/// # Arguments
/// * `buf_id` - Raw `WasmBufferId` handle.
///
/// # Returns
/// Byte length of `buf_id`.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_buf_len(buf_id: u32) -> u32 {
    BRIDGE.with(|cell| cell.borrow().buffers.get(buf_id).map_or(0, |b| b.byte_len))
}

/// Frees a linear-memory buffer handle (`buf_id`) and advances its slot generation.
///
/// # Arguments
/// * `buf_id` - Raw `WasmBufferId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_buf_free(buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        if cell.borrow_mut().buffers.remove(buf_id).is_ok() {
            WasmStatusCode::Ok
        } else {
            WasmStatusCode::InvalidHandle
        }
    })
}

/// Creates a fresh, isolated R 4.x evaluation session and returns its non-zero `WasmSessionId`.
///
/// # Returns
/// Non-zero `WasmSessionId` raw handle (`0` only if `> 1_048_576` sessions are simultaneously live).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_new() -> u32 {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let mut slot = WasmSessionSlot::new();
        slot.values.set_max_slots(st.max_arena_slots);
        st.sessions
            .insert(slot)
            .map_or(0, core::num::NonZeroU32::get)
    })
}

/// Resets `sess_id` back to a clean `.GlobalEnv`, clearing stored values and diagnostics.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_reset(sess_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        *slot = WasmSessionSlot::new();
        WasmStatusCode::Ok
    })
}

/// Frees `sess_id` and bumps its arena slot generation.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_free(sess_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        if cell.borrow_mut().sessions.remove(sess_id).is_ok() {
            WasmStatusCode::Ok
        } else {
            WasmStatusCode::InvalidHandle
        }
    })
}

/// Returns the estimated live heap footprint in bytes for `sess_id` (`0` on invalid handle).
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
///
/// # Returns
/// Estimated heap byte usage.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_heap_bytes(sess_id: u32) -> u64 {
    BRIDGE.with(|cell| {
        cell.borrow()
            .sessions
            .get(sess_id)
            .map_or(0, |s| s.session.estimated_heap_bytes())
    })
}

/// Releases reusable scratch slabs and excess buffer capacity inside `sess_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_trim_memory(sess_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        slot.session.trim_scratch_pools();
        slot.rt_heap.trim_scratch_pools();
        WasmStatusCode::Ok
    })
}

/// Evaluates UTF-8 R source in `src_buf_id` inside `sess_id`, writing the resulting `WasmValueId` to `*out_val_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source code.
/// * `out_val_id` - Non-null pointer receiving the new `WasmValueId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success, or categorized error code (recording diagnostics on `sess_id`).
///
/// # Safety
/// When non-null, `out_val_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_eval_utf8(
    sess_id: u32,
    src_buf_id: u32,
    out_val_id: *mut u32,
) -> WasmStatusCode {
    if out_val_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let raw_src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let expanded_res = st.vfs.expand_virtual_source_directives(&raw_src);
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let expanded = match expanded_res {
            Ok(s) => s,
            Err(err) => return slot.record_error(&err),
        };
        slot.eval_seq = slot.eval_seq.saturating_add(1);
        let vname = format!("<wasm:{}>", slot.eval_seq);
        let eval_res = slot
            .smap
            .add_virtual_file(vname, expanded.clone())
            .and_then(|file_id| slot.session.eval_source(file_id, &expanded))
            .and_then(|out| materialize_eval_rval(out.value));
        match eval_res {
            Ok(val) => {
                let Ok(vid) = slot.values.insert(val) else {
                    return WasmStatusCode::MemoryLimitExceeded;
                };
                // SAFETY: Caller upholds non-null writable `out_val_id`.
                unsafe { *out_val_id = vid.get() };
                WasmStatusCode::Ok
            }
            Err(err) => slot.record_error(&err),
        }
    })
}

/// Evaluates a serialized `.rookb` (`ROOKAOT\x02`) bundle in `bundle_buf_id` inside `sess_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `bundle_buf_id` - Raw `WasmBufferId` holding `.rookb` bytes.
/// * `out_val_id` - Non-null pointer receiving the new `WasmValueId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success, or [`WasmStatusCode::BundleCorrupt`] / [`WasmStatusCode::RuntimeError`].
///
/// # Safety
/// When non-null, `out_val_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_eval_rookb(
    sess_id: u32,
    bundle_buf_id: u32,
    out_val_id: *mut u32,
) -> WasmStatusCode {
    if out_val_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let Ok(bundle_buf) = st.buffers.get(bundle_buf_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let bytes = bundle_buf.as_slice().to_vec();
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        match slot.session.eval_prelowered_bundle(&bytes) {
            Ok(out) => {
                let Ok(vid) = slot.values.insert(out.value) else {
                    return WasmStatusCode::MemoryLimitExceeded;
                };
                // SAFETY: Caller upholds non-null writable `out_val_id`.
                unsafe { *out_val_id = vid.get() };
                WasmStatusCode::Ok
            }
            Err(err) => slot.record_error(&err),
        }
    })
}

/// Compiles UTF-8 R source in `src_buf_id` into a portable `.rookb` (`ROOKAOT\x02`) byte buffer.
///
/// # Arguments
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source.
/// * `opt_level` - Optimization tier (`0..=3`).
/// * `out_buf_id` - Non-null pointer receiving the newly allocated `.rookb` `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success, or categorized syntax/memory error.
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_compile_rookb(
    src_buf_id: u32,
    opt_level: u8,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let mut smap = SourceMap::new();
        let (_, tag) = decode_opt_u8(opt_level);
        let bundle_res = smap
            .add_virtual_file("<rookb>", src.clone())
            .and_then(|fid| PreloweredBundle::compile_source(fid, &src, tag));
        match bundle_res {
            Ok(bundle) => {
                // SAFETY: `out_buf_id` was checked non-null above.
                unsafe { st.store_output_buf(bundle.encode(), out_buf_id) }
            }
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Compiles UTF-8 R source into a validated WebAssembly `SIMD128` / `Relaxed-SIMD` binary module (`.wasm`).
///
/// # Arguments
/// * `src` - UTF-8 R source text.
/// * `opt` - [`OptLevel`] (`O0`..`O3`).
/// * `relaxed_simd` - `true` to enable `+relaxed-simd,+tail-call`.
///
/// # Returns
/// Encoded `.wasm` module bytes.
///
/// # Errors
/// Propagates frontend, IR, or WebAssembly lowering/validation errors.
pub fn compile_r_source_to_wasm_bytes(
    src: &str,
    opt: OptLevel,
    relaxed_simd: bool,
) -> RookResult<Vec<u8>> {
    let mut smap = SourceMap::new();
    let mut interner = SymbolInterner::new();
    let cpu = if relaxed_simd {
        "relaxed-simd"
    } else {
        "simd128"
    };
    smap.add_virtual_file("<wasm-jit>", src.to_owned())
        .and_then(|fid| {
            TargetConfig::from_cli_overrides(
                Some("wasm32-unknown-unknown"),
                Some(cpu),
                CrtLinkage::DynamicMd,
            )
            .map(|target| (fid, CodegenContext::from_validated_target(target, opt)))
        })
        .and_then(|(fid, ctx)| {
            parse_source(fid, src, &mut interner)
                .and_then(|ast| analyze_module(Unresolved::new(ast), &mut interner))
                .and_then(|sema| lower_sema_module(&sema, &mut interner))
                .and_then(optimize_hlrir)
                .and_then(|hl| {
                    if opt >= OptLevel::O2 {
                        scalarize_small_vectors(hl)
                    } else {
                        Ok(hl)
                    }
                })
                .and_then(|hl_sc| bufferize_hlrir(&hl_sc, &mut interner))
                .and_then(optimize_rir)
                .and_then(|rir| lower_rir_to_mlir(&ctx, &rir, &interner))
                .and_then(|mlir| run_mlir_passes(&ctx, &mlir))
                .and_then(|mlir| lower_mlir_to_wasm(&ctx, &mlir))
                .map(|wasm| wasm.encode_binary())
        })
}

/// Compiles UTF-8 R source in `src_buf_id` into a standalone `.wasm` binary module buffer.
///
/// # Arguments
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source.
/// * `opt_level` - Optimization tier (`0..=3`).
/// * `relaxed_simd` - `true` to emit `+relaxed-simd,+tail-call` instructions.
/// * `out_buf_id` - Non-null pointer receiving the `.wasm` `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success, or categorized syntax/codegen error.
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_compile_kernel_wasm(
    src_buf_id: u32,
    opt_level: u8,
    relaxed_simd: bool,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let (opt, _) = decode_opt_u8(opt_level);
        match compile_r_source_to_wasm_bytes(&src, opt, relaxed_simd) {
            Ok(bytes) => {
                // SAFETY: `out_buf_id` was checked non-null above.
                unsafe { st.store_output_buf(bytes, out_buf_id) }
            }
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Canonically formats (or losslessly unparses) UTF-8 R source in `src_buf_id`.
///
/// # Arguments
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source.
/// * `lossless` - `true` for trivia-preserving unparse, `false` for canonical formatting.
/// * `out_buf_id` - Non-null pointer receiving the formatted UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or syntax/handle error.
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_format_utf8(
    src_buf_id: u32,
    lossless: bool,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let mut smap = SourceMap::new();
        let mut interner = SymbolInterner::new();
        let formatted_res = smap
            .add_virtual_file("<fmt>", src.clone())
            .and_then(|fid| parse_source(fid, &src, &mut interner))
            .and_then(|ast| {
                if lossless {
                    Ok(unparse_lossless(&src, &ast))
                } else {
                    unparse_canonical(&ast, &interner)
                }
            });
        match formatted_res {
            Ok(txt) => {
                // SAFETY: `out_buf_id` was checked non-null above.
                unsafe { st.store_output_buf(txt.into_bytes(), out_buf_id) }
            }
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Runs static syntax, lexical scope, purity, and lattice analysis on `src_buf_id`.
///
/// # Arguments
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source.
///
/// # Returns
/// [`WasmStatusCode::Ok`] when valid, or [`WasmStatusCode::SyntaxOrSemaError`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_check_utf8(src_buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        let src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let mut smap = SourceMap::new();
        let mut interner = SymbolInterner::new();
        match smap
            .add_virtual_file("<check>", src.clone())
            .and_then(|fid| parse_source(fid, &src, &mut interner))
            .and_then(|ast| analyze_module(Unresolved::new(ast), &mut interner))
        {
            Ok(_) => WasmStatusCode::Ok,
            Err(err) => classify_error_status(&err),
        }
    })
}
