// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Safe Rust extension SDK and embedded C23 headers for `rook` R 4.6 native packages (`rook-ext-sdk`).
//!
//! Wraps [`rook_rt_ffi::RookContext`], [`rook_rt_ffi::RookHandle`], and [`rook_rt_ffi::RookPinScope`] in safe,
//! strongly-typed Rust slices, RAII pin scopes, typed Rust `Box<T>` external-pointer finalizers,
//! and unwind-free `extern "C"` entrypoint runners, alongside the canonical embedded
//! `share/include/rook_ext.h` and `share/include/rook_compat_api.h` header sources.

/// Core [`ExtContext`] handle wrapper, RAII pin scopes, scalars, lists, attributes, environments, and S4 slots.
mod ctx_handles;
/// Boxed `ExternalPtr` / `AltRep` wrappers, [`AltRepClassSpec`], [`run_ext_kernel`], and [`DllRoutineBuilder`].
mod macros_altrep;
/// Zero-copy read-only (`ro_*_slice`) and COW mutable (`rw_*_slice`) vector views and slice allocators.
mod slices_views;

pub use ctx_handles::{ExtContext, check_ffi_status};
pub use macros_altrep::{AltRepClassSpec, DllRoutineBuilder, run_ext_kernel};

/// Embedded canonical UTF-8 source text of `share/include/rook_ext.h`.
pub const ROOK_EXT_H_SOURCE: &str = include_str!("../../../share/include/rook_ext.h");

/// Embedded canonical UTF-8 source text of `share/include/rook_compat_api.h`.
pub const ROOK_COMPAT_API_H_SOURCE: &str = include_str!("../../../share/include/rook_compat_api.h");
