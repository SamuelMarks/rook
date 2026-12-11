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
/// Cache-blocked (`NB = 64`) `DGEMM`-accelerated pure-Rust `LU`, `Cholesky`, `QR`, and `SVD` panels.
pub mod blocked_linalg;
/// Unwind-safe structured condition, restart, and `on.exit` control-transfer stack.
pub mod conditions;
/// Lexical environment frames, hybrid small-frame storage, and base-primitive invalidation epochs.
pub mod env;
/// Clean-room `#[repr(C)]` foreign C-ABI extension interface (`rook_ffi_*` and `ForeignCallable`).
pub mod ffi_bridge;
/// Dense integer LUTs and open-addressed primitive hash tables (`match`, `%in%`, `duplicated`, `tabulate`).
pub mod hash_index;
///Copy-On-Modify (`COW`) reference-counted heap and deterministic cycle collector.
pub mod heap;
/// Cross-platform IEEE-754 `NA_real_` and checked `NA_integer_` `extern "C"` kernels.
pub mod kernels;
/// Hexagonal `LapackBackend` port, `LapackInfo` / `MatrixTranspose` / `TriangularPart` types, and vendor `CLAPACK` bindings.
pub mod lapack;
/// Dense column-major linear algebra and platform `BLAS`/`LAPACK` (`Accelerate`) wrappers.
pub mod linalg;
/// `#[repr(C)]` native AOT kernel descriptor table and safe C-ABI vector buffer runtime.
pub mod native_kernel;
/// `S3` and `S4` object-system registries and method dispatchers.
pub mod oop;
/// Clean-room base R primitives (`c`, `list`, `unlist`, `match`, `sort`, `paste`, `sprintf`, `gsub`, `print`, `dput`).
pub mod primitives;
/// Lazy evaluation `Promise` thunks with `UnderEvaluation` cycle detection.
pub mod promise;
/// `NA`/`NaN`-partitioned IEEE-754 LSD radix `sort` and `order` kernels.
pub mod radix;
/// `O(1)` compact arithmetic sequence descriptors (`from:to`, `seq.int`).
pub mod seq;
/// WebAssembly `SIMD128` / `Relaxed-SIMD` numerical microkernels and shared-memory tile partitioning.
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
pub use ffi_bridge::{
    ForeignCFn, ForeignCallable, MAX_FFI_ALLOC_ELEMS, RookFfiContext, RookFfiTypeTag,
    check_ffi_alloc_len, rook_ffi_alloc_dbl, rook_ffi_alloc_int, rook_ffi_dbl_ptr,
    rook_ffi_has_error, rook_ffi_int_ptr, rook_ffi_len, rook_ffi_set_error, rook_ffi_type_tag,
};
pub use heap::{AttrTable, ClosureSlot, HeapVecSlot, RtHeap, S4ObjSlot, VecData};
pub use kernels::{CheckedI32Result, F64KernelResult, RtMathOp, VectorKernelWarnings};
pub use linalg::{
    BLOCK_PANEL_NB, CblasDgemmFn, CleanRoomBlockedLapack, CompactQr, DenseMatrix, EigenSymmetric,
    ExternalCblasProvider, ExternalLapackProvider, LapackBackend, LapackInfo, MatrixTranspose,
    QrDecomposition, SvdDecomposition, TriangularPart, clean_room_blocked_chol,
    clean_room_blocked_lu, clean_room_blocked_qr, clean_room_blocked_svd, clean_room_orgqr_blocked,
    clean_room_tiled_dgemm_finite, default_lapack_backend,
};
pub use oop::{OpsDoubleDispatch, S3CallContext, S3Group, S3Registry, S4Registry};
pub use promise::{PromiseArena, PromiseForceStep, PromiseSlot, PromiseState};
pub use radix::{
    NaPlacement, NaSortPolicy, SortDirection, SortOrder, encode_f64_radix_key,
    encode_i32_radix_key, radix_order_f64, radix_order_i32, radix_sort_f64, radix_sort_i32,
};
pub use seq::CompactSeqDesc;
pub use simd_wasm::{
    DEFAULT_PARALLEL_THRESHOLD, DEFAULT_TILE_ELEMS, PortableSimd128Kernels, SharedTileQueue,
    Simd128Kernels, SimdBinOp, SimdF64Reduction, SimdTernaryOp, SimdUnaryOp,
    default_simd128_kernels, partitioned_f64_sum_no_na,
};
