// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core R runtime ABI, Copy-On-Modify heap, cycle collector, and `S3`/`S4` OOP (`rook-rt-core`).
//!
//! Provides the leaf runtime foundation shared across all `rook-rt-*` domain subcrates,
//! `rook-codegen`, and `rook-ext-sdk`:
//! - [`abi`]: Stable `#[repr(C)]` [`Sexp`], [`VecHeader`], and [`RefCountWord`] layout + `extern "C"` ABI.
//! - [`heap`]: Copy-On-Modify (`COW`) reference-counted heap and deterministic cycle collector.
//! - [`kernels`]: Cross-platform IEEE-754 `NA_real_` (`0x7ff8_0000_0000_07a2`) and checked `i32` kernels.
//! - [`seq`]: `O(1)` compact arithmetic sequence descriptors (`1:n`, `seq.int`).
//! - [`mod@env`]: Hybrid inline/indexed lexical environment frames + base-primitive epoch guards.
//! - [`promise`]: Lazy evaluation thunks with `UnderEvaluation` cycle detection.
//! - [`conditions`]: Unwind-safe `tryCatch`, `withCallingHandlers`, `withRestarts`, and `on.exit` stack.
//! - [`oop`]: `S3` (`UseMethod`, `NextMethod`, group generics) and `S4` (`setClass`, `new`, `slot`, multiple dispatch).
//! - [`native_kernel`]: `#[repr(C)]` native AOT kernel descriptor table and C-ABI vector buffer runtime.
//! - [`simd_wasm`]: WebAssembly `SIMD128` numerical microkernels and shared-memory tile partitioning.

#![debugger_visualizer(natvis_file = "../../../share/natvis/rook.natvis")]

/// Stable `#[repr(C)]` `Sexp` / `VecHeader` / `RefCountWord` layout and `extern "C"` ABI helpers.
///
pub mod abi;
/// Unwind-safe structured condition, restart, and `on.exit` control-transfer stack.
///
pub mod conditions;
/// Lexical environment frames, hybrid small-frame storage, and base-primitive invalidation epochs.
///
pub mod env;
/// Copy-On-Modify (`COW`) reference-counted heap and deterministic cycle collector.
///
pub mod heap;
/// Cross-platform IEEE-754 `NA_real_` and checked `NA_integer_` `extern "C"` kernels.
///
pub mod kernels;
/// `#[repr(C)]` native AOT kernel descriptor table and safe C-ABI vector buffer runtime.
///
pub mod native_kernel;
/// `S3` and `S4` object-system registries and method dispatchers.
///
pub mod oop;
/// Lazy evaluation `Promise` thunks with `UnderEvaluation` cycle detection.
///
pub mod promise;
/// `O(1)` compact arithmetic sequence descriptors (`from:to`, `seq.int`).
///
pub mod seq;
/// WebAssembly `SIMD128` / `Relaxed-SIMD` numerical microkernels and shared-memory tile partitioning.
///
pub mod simd_wasm;

pub use abi::{
    AbiReleaseResult, ClosureId, DecodedSexp, KernelId, NativeKernelDescriptor, NativeKernelEntry,
    NativeKernelFn, NativeKernelSig, NativeParamAbi, NativeRetAbi, RefCountWord, S4ObjId, SeqId,
    Sexp, SexpTag, VecElemKind, VecFlags, VecHeader, VecId, native_kernel_descriptor_size,
    try_words_for_kernel_buf,
};
pub use conditions::{
    ConditionFrame, ConditionStack, HandlerSpec, OnExitQueue, RCondition, RConditionKind,
    RestartTarget, SignalResolution,
};
pub use env::{EnvArena, EnvBindings, EnvFrame, INLINE_ENV_CAP};
pub use heap::{AttrTable, ClosureSlot, HeapVecSlot, RtHeap, S4ObjSlot, VecData};
pub use kernels::{CheckedI32Result, F64KernelResult, RtMathOp, VectorKernelWarnings};
pub use oop::{OpsDoubleDispatch, S3CallContext, S3Group, S3Registry, S4Registry};
pub use promise::{PromiseArena, PromiseForceStep, PromiseSlot, PromiseState};
pub use seq::CompactSeqDesc;
pub use simd_wasm::{
    DEFAULT_PARALLEL_THRESHOLD, DEFAULT_TILE_ELEMS, PortableSimd128Kernels, SharedTileQueue,
    Simd128Kernels, SimdBinOp, SimdF64Reduction, SimdTernaryOp, SimdUnaryOp,
    default_simd128_kernels, partitioned_f64_sum_no_na,
};
