// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain-partitioned integration test submodules for `rook-wasm`.

/// Arena, `MemoryVfs`, clock, buffer, and session C-ABI tests.
///
mod arena_vfs_session_tests;
/// Strongly-typed `passglass_*` showcase C-ABI tests.
///
mod passglass_showcase_tests;
/// Evaluation, `.wasm` compilation, and `TypedArray` bridge tests.
///
mod typed_arrays_eval_tests;

use rook_wasm::{rook_wasm_buf_alloc, rook_wasm_buf_free, rook_wasm_buf_len, rook_wasm_buf_ptr};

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
