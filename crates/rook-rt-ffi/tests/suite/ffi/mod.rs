// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage test suite for `rook-rt-ffi::ffi_handle` and `rook-rt-ffi::dynlib`.

/// Cross-platform `DynLibPort` loaders (`PosixDlLoader`, `Win32DllLoader`, `Wasm`, `InMemory`) and `.C`.
///
mod dynlib_loaders_dot_c;
/// `FfiHandleArena` RAII scopes, `verify_dbl_slice_no_na`, `C23` `rook_ffi_*` / `rook_compat_*`, and registrar.
///
mod handle_arena_c23_api;
/// Deterministic mock `FfiSessionPort` exercising all `C23` `rook_ffi_*` and `rook_compat_*` branches.
///
pub(super) mod mock_ffi_session;
