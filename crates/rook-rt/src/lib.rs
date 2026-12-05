// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R runtime library (`rook-rt`, `flang-rt` equivalent).
//!
//! Provides:
//! - [`abi`]: Stable `#[repr(C)]` [`Sexp`], [`VecHeader`], and [`RefCountWord`] layout + `extern "C"` ABI.
//! - [`heap`]: Copy-On-Modify (`COW`) reference-counted heap and deterministic cycle collector.
//! - [`kernels`]: Cross-platform IEEE-754 `NA_real_` (`0x7ff8_0000_0000_07a2`) and checked `i32` kernels.
//! - [`seq`]: `O(1)` compact arithmetic sequence descriptors (`1:n`, `seq.int`).
//! - [`mod@env`]: Hybrid inline/indexed lexical environment frames + base-primitive epoch guards.
//! - [`promise`]: Lazy evaluation thunks with `UnderEvaluation` cycle detection.
//! - [`conditions`]: Unwind-safe `tryCatch`, `withCallingHandlers`, `withRestarts`, and `on.exit` stack.
//! - [`oop`]: `S3` (`UseMethod`, `NextMethod`, group generics) and `S4` (`setClass`, `new`, `slot`, multiple dispatch).
//! - [`primitives`]: Clean-room base primitives (`c`, `list`, `unlist`, `match`, `sort`, `paste`, `sprintf`, `gsub`, `print`, `str`, `dput`, etc.).
//! - [`linalg`]: Audited platform `BLAS`/`LAPACK` (`Accelerate`) and numerical matrix decompositions.

#![debugger_visualizer(natvis_file = "../../../share/natvis/rook.natvis")]

/// Stable `#[repr(C)]` `Sexp` / `VecHeader` / `RefCountWord` layout and `extern "C"` ABI helpers.
pub mod abi;
/// Unwind-safe structured condition, restart, and `on.exit` control-transfer stack.
pub mod conditions;
/// Lexical environment frames, hybrid small-frame storage, and base-primitive invalidation epochs.
pub mod env;
/// Copy-On-Modify (`COW`) reference-counted heap and deterministic cycle collector.
pub mod heap;
/// Cross-platform IEEE-754 `NA_real_` and checked `NA_integer_` `extern "C"` kernels.
pub mod kernels;
/// Dense column-major linear algebra and platform `BLAS`/`LAPACK` (`Accelerate`) wrappers.
pub mod linalg;
/// `S3` and `S4` object-system registries and method dispatchers.
pub mod oop;
/// Clean-room base R primitives (`c`, `list`, `unlist`, `match`, `sort`, `paste`, `sprintf`, `gsub`, `print`, `dput`).
pub mod primitives;
/// Lazy evaluation `Promise` thunks with `UnderEvaluation` cycle detection.
pub mod promise;
/// `O(1)` compact arithmetic sequence descriptors (`from:to`, `seq.int`).
pub mod seq;

pub use abi::{
    AbiReleaseResult, ClosureId, DecodedSexp, RefCountWord, S4ObjId, SeqId, Sexp, SexpTag,
    VecElemKind, VecFlags, VecHeader, VecId,
};
pub use conditions::{
    ConditionFrame, ConditionStack, HandlerSpec, OnExitQueue, RCondition, RConditionKind,
    RestartTarget, SignalResolution,
};
pub use env::{EnvArena, EnvBindings, EnvFrame, INLINE_ENV_CAP};
pub use heap::{AttrTable, ClosureSlot, HeapVecSlot, RtHeap, S4ObjSlot, VecData};
pub use kernels::{CheckedI32Result, F64KernelResult, RtMathOp, VectorKernelWarnings};
pub use linalg::{
    CblasDgemmFn, DenseMatrix, EigenSymmetric, ExternalCblasProvider, QrDecomposition,
    SvdDecomposition, clean_room_tiled_dgemm_finite,
};
pub use oop::{OpsDoubleDispatch, S3CallContext, S3Group, S3Registry, S4Registry};
pub use promise::{PromiseArena, PromiseForceStep, PromiseSlot, PromiseState};
pub use seq::CompactSeqDesc;
