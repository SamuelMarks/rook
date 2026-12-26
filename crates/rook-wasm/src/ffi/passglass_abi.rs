// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `passglass_*` linear-memory JSON showcase C-ABI entrypoints (`rook-wasm::ffi::passglass_abi`).

use super::{BRIDGE, MAX_WASM_SINGLE_BUF_BYTES, WasmBridgeState, WasmHostBuffer, WasmStatusCode};

/// Validates and decodes a raw `(req_ptr, req_len)` linear-memory slice into UTF-8.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 request pointer.
/// * `req_len` - Request byte length.
///
/// # Returns
/// Owned UTF-8 string on success.
///
/// # Errors
/// Returns `(WasmStatusCode, error_json)` on null pointer, oversized length, or invalid UTF-8 bytes.
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
unsafe fn read_passglass_request_utf8(
    req_ptr: *const u8,
    req_len: u32,
) -> Result<String, (WasmStatusCode, String)> {
    if req_len > MAX_WASM_SINGLE_BUF_BYTES || (req_len > 0 && req_ptr.is_null()) {
        return Err((
            WasmStatusCode::InvalidHandle,
            r#"{"ok":false,"statusCode":1,"diagnosticCode":"E0907","message":"null or oversized passglass request pointer"}"#.to_owned(),
        ));
    }
    if req_len == 0 {
        return Ok(String::new());
    }
    let n = usize::try_from(req_len).unwrap_or(0);
    // SAFETY: Caller upholds readable `[req_ptr..req_ptr + n]` slice when `req_len > 0 && !req_ptr.is_null()`.
    let slice = unsafe { core::slice::from_raw_parts(req_ptr, n) };
    core::str::from_utf8(slice).map(str::to_owned).map_err(|_| {
        (
            WasmStatusCode::InvalidUtf8,
            r#"{"ok":false,"statusCode":6,"diagnosticCode":"E0908","message":"invalid UTF-8 in passglass JSON request"}"#.to_owned(),
        )
    })
}

/// Dispatches a `passglass_*_json` C-ABI request, storing the JSON response in `passglass_result_buf`.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 JSON request pointer.
/// * `req_len` - Request byte length.
/// * `handler` - Handler closure receiving `&mut WasmBridgeState` and `&str`.
///
/// # Returns
/// `u32` [`WasmStatusCode`] discriminant (`0` = `Ok`).
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
unsafe fn dispatch_passglass_json(
    req_ptr: *const u8,
    req_len: u32,
    handler: impl FnOnce(&mut WasmBridgeState, &str) -> (WasmStatusCode, String),
) -> u32 {
    // SAFETY: Forwarded from `extern "C"` entrypoint contract.
    let decoded = unsafe { read_passglass_request_utf8(req_ptr, req_len) };
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let (status, payload) = match decoded {
            Ok(decoded_json) => handler(&mut st, &decoded_json),
            Err(err_pair) => err_pair,
        };
        if st.replace_passglass_result(payload.into_bytes()) {
            status.code()
        } else {
            WasmStatusCode::MemoryLimitExceeded.code()
        }
    })
}

/// Returns the Passglass showcase C-ABI protocol version (`1`).
///
/// # Returns
/// Non-zero protocol version integer (`1`).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const extern "C" fn passglass_abi_version() -> u32 {
    crate::ROOK_WASM_ABI_VERSION
}

/// Allocates an 8-byte-aligned linear-memory request buffer of `byte_len` bytes managed by `WasmBridgeState::buffers`.
///
/// # Arguments
/// * `byte_len` - Requested byte capacity (`<= 256 MiB`).
///
/// # Returns
/// Non-null writable `*mut u8` pointer on success, or `null` if limits are exceeded.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn passglass_alloc(byte_len: u32) -> *mut u8 {
    let Some(mut slab) = WasmHostBuffer::alloc_aligned(byte_len, 8) else {
        return core::ptr::null_mut();
    };
    let ptr = slab.as_mut_ptr();
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        match st.buffers.insert(slab) {
            Ok(nz) => {
                let _ = st.passglass_ptr_map.insert(ptr.addr(), nz.get());
                ptr
            }
            Err(_) => core::ptr::null_mut(),
        }
    })
}

/// Frees a linear-memory buffer previously returned by [`passglass_alloc`].
///
/// # Arguments
/// * `ptr` - Base pointer returned by [`passglass_alloc`] (`null` is a safe no-op).
/// * `_byte_len` - Optional byte length passed by callers (ignored; exact handle is tracked by `ptr`).
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn passglass_free(ptr: *mut u8, _byte_len: u32) {
    if ptr.is_null() {
        return;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        if let Some(buf_id) = st.passglass_ptr_map.remove(&ptr.addr()) {
            let _ = st.buffers.remove(buf_id);
        }
    });
}

/// Returns the linear-memory pointer to the most recent `passglass_*_json` UTF-8 response buffer.
///
/// # Returns
/// Read-only `*const u8` pointer (`null` when no result buffer is active).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn passglass_result_ptr() -> *const u8 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        st.passglass_result_buf
            .and_then(|id| st.buffers.get(id).ok())
            .map_or(core::ptr::null(), |b| b.as_slice().as_ptr())
    })
}

/// Returns the byte length of the most recent `passglass_*_json` UTF-8 response buffer.
///
/// # Returns
/// Byte length (`0` when no result buffer is active).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn passglass_result_len() -> u32 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        st.passglass_result_buf
            .and_then(|id| st.buffers.get(id).ok())
            .map_or(0, |b| b.byte_len)
    })
}

/// Compiles UTF-8 R source JSON request `[req_ptr..req_ptr + req_len]` through all `rook` IR and assembly stages.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 JSON request pointer.
/// * `req_len` - Request byte length.
///
/// # Returns
/// `u32` [`WasmStatusCode`] (`0` on success; inspect JSON response via [`passglass_result_ptr`] / [`passglass_result_len`]).
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn passglass_compile_json(req_ptr: *const u8, req_len: u32) -> u32 {
    // SAFETY: Caller upholds readable `[req_ptr..req_ptr + req_len]` slice.
    unsafe {
        dispatch_passglass_json(req_ptr, req_len, |_st, req| {
            crate::showcase::showcase_compile_json(req)
        })
    }
}

/// Executes UTF-8 R source JSON request `[req_ptr..req_ptr + req_len]` in a fuel-bounded `RSession`.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 JSON request pointer.
/// * `req_len` - Request byte length.
///
/// # Returns
/// `u32` [`WasmStatusCode`] (`0` on success; inspect JSON response via [`passglass_result_ptr`] / [`passglass_result_len`]).
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn passglass_run_json(req_ptr: *const u8, req_len: u32) -> u32 {
    // SAFETY: Caller upholds readable `[req_ptr..req_ptr + req_len]` slice.
    unsafe {
        dispatch_passglass_json(req_ptr, req_len, |_st, req| {
            crate::showcase::showcase_run_json(req)
        })
    }
}

/// Executes a non-blocking step-debugger command JSON request `[req_ptr..req_ptr + req_len]`.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 JSON request pointer.
/// * `req_len` - Request byte length.
///
/// # Returns
/// `u32` [`WasmStatusCode`] (`0` on success; inspect JSON response via [`passglass_result_ptr`] / [`passglass_result_len`]).
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn passglass_debug_json(req_ptr: *const u8, req_len: u32) -> u32 {
    // SAFETY: Caller upholds readable `[req_ptr..req_ptr + req_len]` slice.
    unsafe {
        dispatch_passglass_json(req_ptr, req_len, |st, req| {
            crate::showcase::showcase_debug_json(&mut st.debug_sessions, req)
        })
    }
}
