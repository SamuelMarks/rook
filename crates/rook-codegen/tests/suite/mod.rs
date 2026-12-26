// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain-partitioned integration test submodules for `rook-codegen`.

/// Ahead-of-Time `.s`, `.o`, and standalone native executable compiler tests.
mod aot_compiler_tests;
/// `JitKernelBridge` MLIR classification, `extern "C"` SIMD trampolines, and `PureRustWasmJitBackend` tests.
mod jit_bridge_wasm_tests;
/// `JitEngine` symbol registration, epoch caching, and shadowing invalidation tests.
mod jit_engine_tests;
/// `LineCorrelationMap` and pure-Rust `x86_64` / `AArch64` assembly preview tests.
mod line_corr_native_asm_tests;
/// `rook-lit` FileCheck and `CodegenContext` / `TargetConfig` tests.
mod lit_context_tests;
/// End-to-end `R -> Sema -> HLRIR -> RIR -> MLIR -> LLVM IR` all-ops lowering tests.
mod mlir_llvm_ops_tests;
/// MLIR optimization passes, elemental loop recognition, and dialect/refcount error tests.
mod mlir_passes_error_tests;
/// Windows PE64/PE-ARM64 fused launcher, `sret` ABI, Win64 AVX-512, and WASM LLVM IR tests.
mod msvc_pe_abi_wasm_tests;
/// Windows `MSVC`, `vswhere`, SDK layout discovery, `target_spec`, and compiler flag tests.
mod msvc_sdk_toolchain_tests;
/// LEB128 codecs, WebAssembly 2.0 scalar/SIMD128/Relaxed-SIMD opcodes, and `.wasm` validator tests.
mod wasm_leb128_validator_tests;
/// `MlirModule` -> `WasmModule` lowering and shared-memory SIMD128 JIT kernel tests.
mod wasm_mlir_lowering_tests;
/// `wasi-sdk`, `wasm-ld`, `wasm-opt`, and standalone WASI launcher IR tests.
mod wasm_toolchain_wasi_tests;
