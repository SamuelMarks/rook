// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Freestanding WebAssembly C-ABI handle bridge, zero-copy `TypedArrays`, and VFS (`rook-wasm`).
//!
//! Exposes a panic-free, generational-handle `#[repr(C)]` linear-memory ABI for evaluating R 4.x
//! source code and pre-lowered `ROOKAOT\x02` (`.rookb`) bundles, exchanging zero-copy
//! `Float64Array` / `Int32Array` slices, mounting in-memory virtual files, and compiling hot R
//! kernels into self-hosting shared-memory WebAssembly `SIMD128` modules.

/// Generational `NonZeroU32` handle arena.
///
pub mod arena;
/// Panic-free `#[repr(C)]` `extern "C"` WebAssembly linear-memory ABI exports.
///
pub mod ffi;
/// Strongly-typed JSON showcase compiler, runner, and step debugger (`passglass_*`).
///
pub mod showcase;
/// Virtual filesystem (`MemoryVfs`) and monotonic host clock (`HostClockState`).
///
pub mod vfs;

pub use arena::{
    DEFAULT_MAX_ARENA_SLOTS, GenerationalArena, WasmBufferId, WasmDebugSessionId, WasmSessionId,
    WasmValueId, next_generation, pack_handle, unpack_handle,
};
pub use ffi::{
    MAX_WASM_SINGLE_BUF_BYTES, WasmStatusCode, WasmValueTag, classify_error_status,
    compile_r_source_to_wasm_bytes, passglass_abi_version, passglass_alloc, passglass_compile_json,
    passglass_debug_json, passglass_free, passglass_result_len, passglass_result_ptr,
    passglass_run_json, rook_wasm_bind_f64_vec, rook_wasm_bind_i32_vec, rook_wasm_buf_alloc,
    rook_wasm_buf_free, rook_wasm_buf_len, rook_wasm_buf_ptr, rook_wasm_check_utf8,
    rook_wasm_clock_micros, rook_wasm_compile_kernel_wasm, rook_wasm_compile_rookb,
    rook_wasm_eval_rookb, rook_wasm_eval_utf8, rook_wasm_finalize_f64_vec, rook_wasm_format_utf8,
    rook_wasm_last_error_code, rook_wasm_last_error_rendered, rook_wasm_session_free,
    rook_wasm_session_heap_bytes, rook_wasm_session_new, rook_wasm_session_reset,
    rook_wasm_session_trim_memory, rook_wasm_set_clock_micros, rook_wasm_set_max_arena_slots,
    rook_wasm_take_canvas_stream, rook_wasm_take_stdout, rook_wasm_val_f64_ptr,
    rook_wasm_val_format_utf8, rook_wasm_val_free, rook_wasm_val_i32_ptr, rook_wasm_val_len,
    rook_wasm_val_type_tag, rook_wasm_vfs_list, rook_wasm_vfs_read, rook_wasm_vfs_remove,
    rook_wasm_vfs_write,
};
pub use showcase::{
    PassglassBindingView, PassglassBreakpointEntry, PassglassCompileRequest,
    PassglassCompileResponse, PassglassCorrelationView, PassglassDebugDisposeResponse,
    PassglassDebugRequest, PassglassDebugStateResponse, PassglassDebugStepFlags,
    PassglassErrorResponse, PassglassLineRange, PassglassLintView, PassglassOptLevelInput,
    PassglassRunRequest, PassglassRunResponse, PassglassTracebackFrame, ShowcaseCompiledArtifacts,
    ShowcaseDebugCommand, ShowcaseLineCorrelation, ShowcaseLintItem, WasmDebugSession,
    compile_showcase_pipeline, format_error_response_json, merge_line_correlations,
    showcase_compile_json, showcase_debug_json, showcase_run_json, traceback_frame_to_json,
};
pub use vfs::{HostClockState, MemoryVfs, normalize_vfs_path};

/// Canonical `rook-wasm` linear-memory C-ABI protocol version (`1`).
pub const ROOK_WASM_ABI_VERSION: u32 = 1;

/// Returns the active [`ROOK_WASM_ABI_VERSION`] supported by this `rook-wasm` build.
///
/// # Returns
/// Non-zero protocol version integer (`1`).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const extern "C" fn rook_wasm_abi_version() -> u32 {
    ROOK_WASM_ABI_VERSION
}
