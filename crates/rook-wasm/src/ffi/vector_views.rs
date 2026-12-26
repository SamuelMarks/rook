// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Typed-array vector views, diagnostics, VFS, and clock C-ABI exports (`rook-wasm::ffi::vector_views`).

use super::{
    BRIDGE, MAX_WASM_SINGLE_BUF_BYTES, WasmStatusCode, WasmValueTag, classify_error_status,
};
use rook_core::{RDouble, RInteger};
use rook_eval::format::format_rval_for_print;
use rook_eval::value::{AtomicStorage, RAttrs, RVal, VecBox};
use rook_eval::vm::Vm;
use rook_rt::default_simd128_kernels;
use std::rc::Rc;

/// Allocates an R `double` vector of `len` elements directly in `sess_id`'s `.GlobalEnv` under
/// `name_buf_id` and returns its contiguous `*mut f64` linear-memory pointer for zero-copy JS filling.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `name_buf_id` - Raw `WasmBufferId` holding the UTF-8 R variable name.
/// * `len` - Element count (`<= 33_554_432` doubles = `256 MiB`).
/// * `no_na_hint` - Initial `no_na` invariant hint.
/// * `out_write_ptr` - Non-null pointer receiving the contiguous `*mut f64` data address.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success.
///
/// # Safety
/// When non-null, `out_write_ptr` must point to a valid, aligned, writable `*mut f64` slot.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_bind_f64_vec(
    sess_id: u32,
    name_buf_id: u32,
    len: u32,
    no_na_hint: bool,
    out_write_ptr: *mut *mut f64,
) -> WasmStatusCode {
    if out_write_ptr.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    if len > MAX_WASM_SINGLE_BUF_BYTES.wrapping_shr(3) {
        return WasmStatusCode::MemoryLimitExceeded;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let name = match st.read_utf8_buf(name_buf_id) {
            Ok(s) if !s.trim().is_empty() => s,
            Ok(_) => return WasmStatusCode::SyntaxOrSemaError,
            Err(code) => return code,
        };
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let n = usize::try_from(len).unwrap_or(0);
        let mut vec = vec![RDouble::ZERO; n];
        let ptr = if vec.is_empty() {
            core::ptr::NonNull::<f64>::dangling().as_ptr()
        } else {
            vec.as_mut_ptr().cast::<f64>()
        };
        let rval = RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(vec),
            RAttrs::default(),
            no_na_hint,
        )));
        slot.session.vm.set_var(Vm::GLOBAL_ENV, name, rval);
        // SAFETY: Caller upholds non-null writable `out_write_ptr`.
        unsafe { *out_write_ptr = ptr };
        WasmStatusCode::Ok
    })
}

/// Scans a bound `.GlobalEnv` `double` vector via `SIMD128` `has_na_or_nan_f64` to update its `no_na` flag.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `name_buf_id` - Raw `WasmBufferId` holding the UTF-8 R variable name.
///
/// # Returns
/// [`WasmStatusCode::Ok`] when found and verified, or [`WasmStatusCode::RuntimeError`] / [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_finalize_f64_vec(sess_id: u32, name_buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let name = match st.read_utf8_buf(name_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let Some(rook_eval::vm::VarSlot::Eager(RVal::Atomic(rc_box))) = slot
            .session
            .vm
            .envs
            .get_mut(2)
            .and_then(|env| env.bindings.get_mut(&name))
        else {
            return WasmStatusCode::RuntimeError;
        };
        let Some(vbox) = Rc::get_mut(rc_box) else {
            return WasmStatusCode::Ok;
        };
        let AtomicStorage::Double(ref dbls) = vbox.storage else {
            return WasmStatusCode::RuntimeError;
        };
        // SAFETY: `RDouble` is `#[repr(transparent)]` over `u64` (exact IEEE-754 `f64` layout).
        let raw_f64 =
            unsafe { core::slice::from_raw_parts(dbls.as_ptr().cast::<f64>(), dbls.len()) };
        vbox.all_finite_or_no_na = default_simd128_kernels().prescan_f64_is_no_na(raw_f64);
        WasmStatusCode::Ok
    })
}

/// Allocates an R `integer` vector of `len` elements directly in `sess_id`'s `.GlobalEnv` under
/// `name_buf_id` and returns its contiguous `*mut i32` linear-memory pointer for zero-copy JS filling.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `name_buf_id` - Raw `WasmBufferId` holding the UTF-8 R variable name.
/// * `len` - Element count (`<= 67_108_864` ints = `256 MiB`).
/// * `no_na_hint` - Initial `no_na` invariant hint.
/// * `out_write_ptr` - Non-null pointer receiving the contiguous `*mut i32` data address.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success.
///
/// # Safety
/// When non-null, `out_write_ptr` must point to a valid, aligned, writable `*mut i32` slot.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_bind_i32_vec(
    sess_id: u32,
    name_buf_id: u32,
    len: u32,
    no_na_hint: bool,
    out_write_ptr: *mut *mut i32,
) -> WasmStatusCode {
    if out_write_ptr.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    if len > MAX_WASM_SINGLE_BUF_BYTES.wrapping_shr(2) {
        return WasmStatusCode::MemoryLimitExceeded;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let name = match st.read_utf8_buf(name_buf_id) {
            Ok(s) if !s.trim().is_empty() => s,
            Ok(_) => return WasmStatusCode::SyntaxOrSemaError,
            Err(code) => return code,
        };
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let n = usize::try_from(len).unwrap_or(0);
        let mut vec = vec![RInteger::ZERO; n];
        let ptr = if vec.is_empty() {
            core::ptr::NonNull::<i32>::dangling().as_ptr()
        } else {
            vec.as_mut_ptr().cast::<i32>()
        };
        let rval = RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Integer(vec),
            RAttrs::default(),
            no_na_hint,
        )));
        slot.session.vm.set_var(Vm::GLOBAL_ENV, name, rval);
        // SAFETY: Caller upholds non-null writable `out_write_ptr`.
        unsafe { *out_write_ptr = ptr };
        WasmStatusCode::Ok
    })
}

/// Returns the [`WasmValueTag`] (`0..=8`) of `val_id` inside `sess_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// `WasmValueTag` `u32` (`0` if either handle is invalid).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_type_tag(sess_id: u32, val_id: u32) -> u32 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        let Ok(slot) = st.sessions.get(sess_id) else {
            return WasmValueTag::Invalid.code();
        };
        let Ok(val) = slot.values.get(val_id) else {
            return WasmValueTag::Invalid.code();
        };
        let tag = match val {
            RVal::Null => WasmValueTag::Null,
            RVal::Atomic(vb) => match vb.storage {
                AtomicStorage::Logical(_) => WasmValueTag::Logical,
                AtomicStorage::Integer(_) => WasmValueTag::Integer,
                AtomicStorage::Double(_) => WasmValueTag::Double,
                AtomicStorage::Character(_) => WasmValueTag::Character,
                AtomicStorage::Raw(_) => WasmValueTag::Raw,
                AtomicStorage::Complex(_) => WasmValueTag::Complex,
            },
            RVal::MissingArg
            | RVal::CompactSeq(_, _, _)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Symbol(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => WasmValueTag::Composite,
        };
        tag.code()
    })
}

/// Returns the logical element length of `val_id` inside `sess_id` (`0` on invalid handle or `NULL`).
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// Element count as `u64`.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_len(sess_id: u32, val_id: u32) -> u64 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        st.sessions
            .get(sess_id)
            .and_then(|s| s.values.get(val_id))
            .map_or(0, RVal::r_len_u64)
    })
}

/// Returns a zero-copy read-only `*const f64` linear-memory pointer into an R `double` vector `val_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// Contiguous `*const f64` pointer, or `null` if `val_id` is invalid, empty, or not `double`.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_f64_ptr(sess_id: u32, val_id: u32) -> *const f64 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        let Ok(val) = st.sessions.get(sess_id).and_then(|s| s.values.get(val_id)) else {
            return core::ptr::null();
        };
        if let RVal::Atomic(vb) = val
            && let AtomicStorage::Double(ref v) = vb.storage
            && !v.is_empty()
        {
            v.as_ptr().cast::<f64>()
        } else {
            core::ptr::null()
        }
    })
}

/// Returns a zero-copy read-only `*const i32` linear-memory pointer into an R `integer` vector `val_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// Contiguous `*const i32` pointer, or `null` if `val_id` is invalid, empty, or not `integer`.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_i32_ptr(sess_id: u32, val_id: u32) -> *const i32 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        let Ok(val) = st.sessions.get(sess_id).and_then(|s| s.values.get(val_id)) else {
            return core::ptr::null();
        };
        if let RVal::Atomic(vb) = val
            && let AtomicStorage::Integer(ref v) = vb.storage
            && !v.is_empty()
        {
            v.as_ptr().cast::<i32>()
        } else {
            core::ptr::null()
        }
    })
}

/// Formats `val_id` using R 4.x `print()` formatting into a newly allocated UTF-8 `WasmBufferId`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
/// * `out_buf_id` - Non-null pointer receiving the formatted UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_val_format_utf8(
    sess_id: u32,
    val_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let formatted = {
            let Ok(val) = st.sessions.get(sess_id).and_then(|s| s.values.get(val_id)) else {
                return WasmStatusCode::InvalidHandle;
            };
            format_rval_for_print(val)
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(formatted.into_bytes(), out_buf_id) }
    })
}

/// Releases `val_id` inside `sess_id` and bumps its value-arena generation.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_free(sess_id: u32, val_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        if slot.values.remove(val_id).is_ok() {
            WasmStatusCode::Ok
        } else {
            WasmStatusCode::InvalidHandle
        }
    })
}

/// Drains captured UTF-8 `stdout` from `sess_id` into a newly allocated `WasmBufferId`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `out_buf_id` - Non-null pointer receiving the UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_take_stdout(
    sess_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let stdout = {
            let Ok(slot) = st.sessions.get_mut(sess_id) else {
                return WasmStatusCode::InvalidHandle;
            };
            slot.session.take_stdout()
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(stdout.into_bytes(), out_buf_id) }
    })
}

/// Drains the latest `RKCV\x01` `wasmCanvasDevice()` binary scene frame of `sess_id` into `*out_buf_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `out_buf_id` - Non-null pointer receiving the newly allocated binary `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_take_canvas_stream(
    sess_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let stream = {
            let Ok(slot) = st.sessions.get_mut(sess_id) else {
                return WasmStatusCode::InvalidHandle;
            };
            slot.session.take_wasm_canvas_stream()
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(stream, out_buf_id) }
    })
}

/// Copies the last recorded `DiagnosticCode` (`"E0001"`..`"E0910"`) of `sess_id` into `*out_buf_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `out_buf_id` - Non-null pointer receiving the UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_last_error_code(
    sess_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let code = {
            let Ok(slot) = st.sessions.get(sess_id) else {
                return WasmStatusCode::InvalidHandle;
            };
            slot.last_error_code.clone()
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(code.into_bytes(), out_buf_id) }
    })
}

/// Copies the last rendered multi-span diagnostic message of `sess_id` into `*out_buf_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `out_buf_id` - Non-null pointer receiving the UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_last_error_rendered(
    sess_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let rendered = {
            let Ok(slot) = st.sessions.get(sess_id) else {
                return WasmStatusCode::InvalidHandle;
            };
            slot.last_error_rendered.clone()
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(rendered.into_bytes(), out_buf_id) }
    })
}

/// Writes `data_buf_id` into `MemoryVfs` at `path_buf_id`.
///
/// # Arguments
/// * `path_buf_id` - Raw `WasmBufferId` holding UTF-8 virtual path.
/// * `data_buf_id` - Raw `WasmBufferId` holding file contents.
///
/// # Returns
/// [`WasmStatusCode::Ok`], [`WasmStatusCode::InvalidHandle`], [`WasmStatusCode::InvalidUtf8`], or [`WasmStatusCode::RuntimeError`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_vfs_write(path_buf_id: u32, data_buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let path = match st.read_utf8_buf(path_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let Ok(data_buf) = st.buffers.get(data_buf_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let payload = data_buf.as_slice().to_vec();
        match st.vfs.write_file(&path, payload) {
            Ok(()) => WasmStatusCode::Ok,
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Reads the virtual file at `path_buf_id` from `MemoryVfs` into `*out_buf_id`.
///
/// # Arguments
/// * `path_buf_id` - Raw `WasmBufferId` holding UTF-8 virtual path.
/// * `out_buf_id` - Non-null pointer receiving the file's `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or error code if missing/invalid.
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_vfs_read(
    path_buf_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let path = match st.read_utf8_buf(path_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let bytes = match st.vfs.read_file(&path) {
            Ok(b) => b.to_vec(),
            Err(err) => return classify_error_status(&err),
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(bytes, out_buf_id) }
    })
}

/// Removes the virtual file at `path_buf_id` from `MemoryVfs`.
///
/// # Arguments
/// * `path_buf_id` - Raw `WasmBufferId` holding UTF-8 virtual path.
///
/// # Returns
/// [`WasmStatusCode::Ok`] if removed, [`WasmStatusCode::RuntimeError`] if absent or empty path.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_vfs_remove(path_buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let path = match st.read_utf8_buf(path_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        match st.vfs.remove_file(&path) {
            Ok(true) => WasmStatusCode::Ok,
            Ok(false) | Err(_) => WasmStatusCode::RuntimeError,
        }
    })
}

/// Lists all virtual file paths in `MemoryVfs` (newline-delimited UTF-8) into `*out_buf_id`.
///
/// # Arguments
/// * `out_buf_id` - Non-null pointer receiving the UTF-8 listing `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_vfs_list(out_buf_id: *mut u32) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let listing = st.vfs.list_files_newline();
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(listing.into_bytes(), out_buf_id) }
    })
}

/// Updates the injectable monotonic host clock in microseconds.
///
/// # Arguments
/// * `micros` - Monotonic timestamp in microseconds.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_set_clock_micros(micros: u64) {
    BRIDGE.with(|cell| {
        cell.borrow_mut().clock.set_micros(micros);
    });
}

/// Reads and ticks the injectable monotonic host clock in microseconds.
///
/// # Returns
/// Monotonic microsecond reading.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_clock_micros() -> u64 {
    BRIDGE.with(|cell| cell.borrow_mut().clock.read_and_tick())
}
