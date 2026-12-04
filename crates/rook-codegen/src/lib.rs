// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Safe MLIR dialect lowering, optimization passes, LLVM IR / AOT emitter, and JIT engine (`rook-codegen`).
//!
//! Implements Phase 9 of the `rook` compiler pipeline:
//! - [`context`]: Safe dialect/target/optimization context (`CodegenContext`, `TargetConfig`, `OptLevel`).
//! - [`mlir`]: `RIR` lowering to upstream MLIR dialects (`linalg`, `scf`, `arith`, `math`, `vector`,
//!   `memref`, `func`, `llvm`) plus canonicalization, CSE, `linalg` fusion, LICM, loop tiling,
//!   SIMD vectorization (`vector<4xf64>`, `vector<8xi32>`), and balanced COW refcount verification.
//! - [`llvm_ir`]: Translation to opaque-pointer LLVM IR (`.ll`) with SIMD `<4 x double>` / `<8 x i32>`
//!   and `@cblas_dgemm` / `rook-rt` runtime calls.
//! - [`aot`]: Native `.s` assembly, `.o` object file, and linked standalone executable emission.
//! - [`jit`]: In-process JIT engine registering `rook-rt` `extern "C"` symbols with speculative
//!   `base_guard_epoch` invalidation and dynamic fallback.

/// Ahead-of-Time `.s`, `.o`, and standalone executable compiler.
pub mod aot;
/// Safe MLIR/LLVM compilation context, target triples, and optimization levels.
pub mod context;
/// In-process JIT engine with `rook-rt` symbol registration and speculative invalidation.
pub mod jit;
/// Translation from optimized MLIR to target-configured LLVM IR (`.ll`).
pub mod llvm_ir;
/// Upstream MLIR dialect IR, `RIR` lowering, optimization passes, and printer.
pub mod mlir;

pub use aot::{
    AotCompiler, ClangToolDriver, LinkerStripPolicy, LlvmToolDriver,
    build_self_contained_driver_ll, extract_link_dir_from_ir, extract_triple_from_ir,
    locate_driver_shared_lib_dir, resolve_clang_toolchain,
};
pub use context::{
    CodegenContext, HostArch, HostOs, MlirDialect, OptLevel, TargetConfig, codegen_err,
};
pub use jit::{JitCompiledModule, JitEngine, JitExecOutcome, RuntimeSymbol};
pub use llvm_ir::translate_mlir_to_llvm_ir;
pub use mlir::{
    ElementalKernelOp, MlirBlock, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType,
    MlirVal, lower_rir_to_mlir, print_mlir, run_mlir_passes, sanitize_ident,
    verify_balanced_refcounts,
};
