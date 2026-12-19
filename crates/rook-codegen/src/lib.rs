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
/// 1-based source provenance (`MlirSourceLoc`) and IR/assembly `LineCorrelationMap` spans.
pub mod line_corr;
/// Translation from optimized MLIR to target-configured LLVM IR (`.ll`).
pub mod llvm_ir;
/// Upstream MLIR dialect IR, `RIR` lowering, optimization passes, and printer.
pub mod mlir;
/// Zero-`#[cfg]` Windows `MSVC` / `vswhere` / Windows SDK / `clang-cl` / `cl.exe` toolchain resolver.
pub mod msvc;
/// Pure-Rust freestanding `x86_64` (AVX2/FMA) and `AArch64` (NEON) assembly preview printers.
pub mod native_asm_preview;
/// Strongly-typed target container formats, C-ABI calling conventions, CRT linkage, and SIMD tiers.
pub mod target_spec;
/// Pure-Rust `.wasm` / `.wat` `SIMD128` encoder and validator.
pub mod wasm_emit;
/// `MlirModule` to `WasmModule` structured lowering.
pub mod wasm_lower;
/// Hexagonal `wasi-sdk` / `wasm-ld` / `wasm-opt` AOT driver.
pub mod wasm_toolchain;

pub use aot::{
    AotCompiler, ClangToolDriver, LinkerStripPolicy, LlvmToolDriver, build_pe_inproc_driver_ll,
    build_self_contained_driver_ll, build_wasi_standalone_driver_ll, escape_win32_cmdline_arg,
    extract_link_dir_from_ir, extract_triple_from_ir, locate_driver_shared_lib_dir,
    resolve_clang_toolchain,
};
pub use context::{
    CodegenContext, HostArch, HostOs, MlirDialect, OptLevel, TargetConfig, codegen_err,
};
pub use jit::{
    CompiledJitKernel, JitCompiledModule, JitEngine, JitExecOutcome, JitExecutionPort,
    JitKernelBridge, JitKernelKind, JitReduceOp, PureRustWasmJitBackend, RuntimeSymbol,
};
pub use line_corr::{
    LineCorrelationMap, MlirSourceLoc, OutputLineCursor, OutputLineRange, last_written_line_1based,
    next_output_line_1based, record_line_correlation, shift_line_correlations,
};
pub use llvm_ir::{
    format_extern_sexp_abi_call, translate_mlir_to_llvm_ir, translate_mlir_to_llvm_ir_correlated,
};
pub use mlir::{
    ElementalKernelOp, MlirBlock, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType,
    MlirVal, lower_rir_to_mlir, lower_rir_to_mlir_with_sources, print_mlir, print_mlir_correlated,
    run_mlir_passes, sanitize_ident, verify_balanced_refcounts,
};
pub use msvc::{
    MsvcProbePort, MsvcSdkLayout, OsMsvcProbe, PeLinkerKind, ResolvedWindowsToolchain, SdkVersion,
    WindowsCompilerKind, detect_companion_linker, discover_sdk_layout, discover_vs_install_roots,
    parse_vswhere_json, pe_raw_link_flags, resolve_windows_toolchain,
};
pub use native_asm_preview::{
    NativeAsmArch, emit_aarch64_asm_preview, emit_native_asm_preview, emit_x86_64_asm_preview,
};
pub use target_spec::{
    BinaryObjectFormat, CallingConvAbi, CrtLinkage, HostCpuCapabilities, MsvcArch, SimdIsaTier,
    TargetArchFamily,
};
pub use wasm_emit::{
    SharedMemoryWasmJitPort, TypedWasmModule, Unvalidated, Validated, WASM_MAGIC, WASM_VERSION,
    WasmDataSegment, WasmDefinedFunc, WasmExport, WasmExportKind, WasmFuncType, WasmGlobal,
    WasmImport, WasmImportKind, WasmInstr, WasmMemoryLimits, WasmModule, WasmValType,
    decode_sleb128_i32, decode_sleb128_i64, decode_uleb128_u32, decode_uleb128_u64,
    emit_shared_memory_simd_kernel_wasm, encode_instr, encode_sleb128_i32, encode_sleb128_i64,
    encode_uleb128_u32, encode_uleb128_u64, encode_wasm_module, format_instr_wat, print_wat_module,
    print_wat_module_correlated, validate_wasm_binary_header, validate_wasm_module,
};
pub use wasm_lower::{lower_mlir_to_wasm, lower_mlir_to_wasm_with_bundle, mlir_type_to_wasm};
pub use wasm_toolchain::{
    OsWasmProbe, ResolvedWasmToolchain, WasmExecModel, WasmOptConfig, WasmOptProfile,
    WasmProbePort, build_wasm_clang_link_args, build_wasm_opt_args, find_exe_in_dirs,
    resolve_wasm_toolchain, run_wasm_opt_pass, wasm_linker_failed_err,
};
