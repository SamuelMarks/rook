// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! In-process JIT compilation & execution engine with speculative guard invalidation (`rook-codegen::jit`).
//!
//! Registers `rook-rt` `extern "C"` runtime symbols in an explicit symbol table, compiles `RIR`
//! modules through `MLIR` and `LLVM IR`, caches compiled units keyed by `(FuncId, OptLevel, base_guard_epoch)`,
//! executes SIMD-eligible fast-path vector kernels, and performs automatic speculative invalidation +
//! on-stack fallback when `base` primitives (`+`, `-`, `*`, `/`) are shadowed at runtime.

use crate::context::{CodegenContext, OptLevel, codegen_err};
use crate::llvm_ir::translate_mlir_nonempty;
use crate::mlir::{
    ElementalKernelOp, MlirBlock, MlirFunc, MlirModule, MlirOp, lower_rir_to_mlir, print_mlir,
    run_mlir_passes,
};
use crate::wasm_emit::WasmExportKind;
use crate::wasm_lower::lower_mlir_to_wasm;
use rook_core::{FuncId, RDouble, RInteger, Verified, fast_contract_fma_f64};
use rook_error::RookResult;
use rook_rir::RirModule;
use rook_rt_core::abi::{
    AbiReleaseResult, NativeKernelEntry, NativeKernelFn, NativeKernelSig, NativeParamAbi,
    NativeRetAbi, alloc_f64_kernel_buf_from_f64, read_f64_kernel_buf, rook_rt_matmul_blas,
    rook_rt_refcount_is_unique, rook_rt_refcount_release, rook_rt_refcount_retain,
    rook_rt_sexp_from_double_bits, rook_rt_sexp_from_int, rook_rt_sexp_null,
    rook_rt_vec_header_release, rook_rt_vec_header_retain,
};
use rook_rt_core::kernels::{
    CheckedI32Result, F64KernelResult, rook_rt_f64_add, rook_rt_f64_div, rook_rt_f64_idiv,
    rook_rt_f64_log, rook_rt_f64_mod, rook_rt_f64_mul, rook_rt_f64_neg, rook_rt_f64_pow,
    rook_rt_f64_sqrt, rook_rt_f64_sub, rook_rt_i32_add, rook_rt_i32_idiv, rook_rt_i32_mod,
    rook_rt_i32_mul, rook_rt_i32_neg, rook_rt_i32_sub, rook_rt_is_na_or_nan, rook_rt_is_na_real,
    rook_rt_is_nan_not_na, rook_rt_na_real_bits, rook_rt_nan_bits,
};
use rook_rt_core::{
    DecodedSexp, RefCountWord, RtHeap, Sexp, SimdBinOp, SimdTernaryOp, SimdUnaryOp, VecData,
    VecHeader, default_simd128_kernels,
};
use rook_rt_linalg::{DenseMatrix, clean_room_tiled_dgemm_finite};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Strongly-typed `extern "C"` runtime entrypoint registered in [`JitEngine`].
#[derive(Debug, Clone, Copy)]
pub enum RuntimeSymbol {
    /// `extern "C" fn() -> Sexp`.
    NullarySexp(
        /// Function pointer.
        extern "C" fn() -> Sexp,
    ),
    /// `extern "C" fn(i32) -> Sexp`.
    IntToSexp(
        /// Function pointer.
        extern "C" fn(i32) -> Sexp,
    ),
    /// `extern "C" fn(u64) -> Sexp`.
    BitsToSexp(
        /// Function pointer.
        extern "C" fn(u64) -> Sexp,
    ),
    /// `extern "C" fn(RefCountWord) -> bool`.
    RefIsUnique(
        /// Function pointer.
        extern "C" fn(RefCountWord) -> bool,
    ),
    /// `extern "C" fn(RefCountWord) -> RefCountWord`.
    RefRetain(
        /// Function pointer.
        extern "C" fn(RefCountWord) -> RefCountWord,
    ),
    /// `extern "C" fn(RefCountWord) -> AbiReleaseResult`.
    RefRelease(
        /// Function pointer.
        extern "C" fn(RefCountWord) -> AbiReleaseResult,
    ),
    /// `extern "C" fn(&mut VecHeader)`.
    VecHdrRetain(
        /// Function pointer.
        extern "C" fn(&mut VecHeader),
    ),
    /// `extern "C" fn(&mut VecHeader) -> bool`.
    VecHdrRelease(
        /// Function pointer.
        extern "C" fn(&mut VecHeader) -> bool,
    ),
    /// `extern "C" fn() -> u64`.
    NullaryBits(
        /// Function pointer.
        extern "C" fn() -> u64,
    ),
    /// `extern "C" fn(u64) -> bool`.
    BitsPred(
        /// Function pointer.
        extern "C" fn(u64) -> bool,
    ),
    /// `extern "C" fn(u64, u64) -> u64`.
    F64Bin(
        /// Function pointer.
        extern "C" fn(u64, u64) -> u64,
    ),
    /// `extern "C" fn(u64) -> u64`.
    F64Unary(
        /// Function pointer.
        extern "C" fn(u64) -> u64,
    ),
    /// `extern "C" fn(u64) -> F64KernelResult`.
    F64Math(
        /// Function pointer.
        extern "C" fn(u64) -> F64KernelResult,
    ),
    /// `extern "C" fn(i32, i32) -> CheckedI32Result`.
    I32CheckedBin(
        /// Function pointer.
        extern "C" fn(i32, i32) -> CheckedI32Result,
    ),
    /// `extern "C" fn(i32, i32) -> i32`.
    I32Bin(
        /// Function pointer.
        extern "C" fn(i32, i32) -> i32,
    ),
    /// `extern "C" fn(i32) -> i32`.
    I32Unary(
        /// Function pointer.
        extern "C" fn(i32) -> i32,
    ),
}

/// Cached JIT compilation artifact for an [`RirModule`].
#[derive(Debug, Clone)]
pub struct JitCompiledModule {
    /// Optimized [`MlirModule`].
    pub mlir: MlirModule,
    /// Printed `.mlir` assembly text.
    pub mlir_text: String,
    /// Translated `.ll` LLVM IR text.
    pub llvm_ir: String,
    /// `EnvArena::base_guard_epoch` captured when speculative fast-path guards were compiled.
    pub compiled_guard_epoch: u64,
    /// Optimization tier used for compilation.
    pub opt_level: OptLevel,
}

/// Outcome of executing a JIT-compiled numerical kernel or module against an [`RtHeap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JitExecOutcome {
    /// Speculative guard held (`epoch` matched + unclassed `no_na` vectors) and fast SIMD path ran.
    FastPath(
        /// Computed [`Sexp`] result.
        Sexp,
    ),
    /// Speculative base-binding guard was invalidated or inputs required dynamic R fallback.
    DeoptimizedToDynamic {
        /// Reason why speculative execution transferred to dynamic fallback.
        reason: &'static str,
    },
}

/// Horizontal SIMD vector reduction kind recognized by [`JitKernelBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JitReduceOp {
    /// Horizontal `sum(x)` reduction.
    Sum,
    /// Horizontal `prod(x)` reduction.
    Prod,
    /// Horizontal `min(x)` reduction.
    Min,
    /// Horizontal `max(x)` reduction.
    Max,
}

/// Numerical kernel family extracted from an [`MlirFunc`] for live JIT registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JitKernelKind {
    /// Vectorized unary/binary/ternary SIMD elemental loop (`Add`, `Sub`, `Mul`, `Div`, `Fma`, `Sqrt`, ...).
    SimdElemental(
        /// Elemental operation kind.
        ElementalKernelOp,
    ),
    /// Horizontal SIMD scalar reduction (`Sum`, `Prod`, `Min`, `Max`).
    SimdReduction(
        /// Reduction operation kind.
        JitReduceOp,
    ),
    /// Coupled `x <- x * x + c` vector recurrence loop.
    VectorRecurrence,
    /// Cache-blocked / `BLAS`-accelerated square `DGEMM` matrix product (`a %*% b`).
    TiledDgemm,
}

/// Validated JIT kernel metadata pairing an [`MlirFunc`] with its speculative guard epochs and C-ABI signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledJitKernel {
    /// R `.GlobalEnv` function name (without `rook_fn_` prefix).
    pub symbol_name: String,
    /// Formal parameter count (`1..=3`).
    pub arity: u16,
    /// Numerical kernel category.
    pub kind: JitKernelKind,
    /// Deterministic C-ABI [`NativeKernelSig`].
    pub sig: NativeKernelSig,
    /// `base_guard_epoch` captured at JIT compilation time.
    pub compiled_guard_epoch: u64,
    /// `s3_dispatch_epoch` captured at JIT compilation time.
    pub compiled_s3_epoch: u64,
}

/// Hexagonal execution port for running [`CompiledJitKernel`]s in-process without external `clang`.
pub trait JitExecutionPort {
    /// Executes `kernel` against `heap`, verifying `compiled_guard_epoch`, `compiled_s3_epoch`,
    /// `!is_object()`, and `no_na` invariants before dispatching SIMD microkernels.
    ///
    /// # Arguments
    /// * `kernel` - Compiled JIT kernel descriptor.
    /// * `s3_dispatch_epoch` - Current runtime S3 dispatch epoch.
    /// * `args` - Runtime [`Sexp`] vector operands.
    /// * `heap` - Mutable [`RtHeap`].
    ///
    /// # Returns
    /// [`JitExecOutcome::FastPath`] when guards hold, or [`JitExecOutcome::DeoptimizedToDynamic`].
    fn execute_kernel(
        &self,
        kernel: &CompiledJitKernel,
        s3_dispatch_epoch: u64,
        args: &[Sexp],
        heap: &mut RtHeap,
    ) -> JitExecOutcome;
}

/// In-process pure-Rust SIMD128 / WebAssembly `Instance` JIT backend requiring zero external `clang`.
#[derive(Debug, Clone)]
pub struct PureRustWasmJitBackend {
    /// Validated in-memory `.wasm` `SIMD128` binary image compiled from [`MlirModule`].
    pub wasm_bytes: Vec<u8>,
    /// Exported WebAssembly function table (`"rook_fn_<name>" -> func_idx`).
    pub exported_functions: BTreeMap<String, u32>,
}

impl PureRustWasmJitBackend {
    /// Compiles `mlir` into a header-validated in-memory WebAssembly `SIMD128` module image.
    ///
    /// # Arguments
    /// * `ctx` - Active [`CodegenContext`].
    /// * `mlir` - Optimized [`MlirModule`].
    ///
    /// # Returns
    /// Ready [`PureRustWasmJitBackend`].
    ///
    /// # Errors
    /// Propagates WebAssembly lowering or binary header validation errors.
    pub fn from_mlir(ctx: &CodegenContext, mlir: &MlirModule) -> RookResult<Self> {
        let wasm_mod = lower_mlir_to_wasm(ctx, mlir)?;
        let mut exported_functions = BTreeMap::new();
        for exp in &wasm_mod.module().exports {
            if exp.kind == WasmExportKind::Func {
                exported_functions.insert(exp.name.clone(), exp.index);
            }
        }
        let wasm_bytes = wasm_mod.encode_binary();
        Ok(Self {
            wasm_bytes,
            exported_functions,
        })
    }
}

impl JitExecutionPort for PureRustWasmJitBackend {
    /// Executes `kernel` against `heap` after verifying epoch, WebAssembly export, arity, and `no_na` guards.
    ///
    /// # Arguments
    /// * `kernel` - Compiled JIT kernel descriptor.
    /// * `s3_dispatch_epoch` - Current runtime S3 dispatch epoch.
    /// * `args` - Runtime [`Sexp`] vector operands.
    /// * `heap` - Mutable [`RtHeap`].
    ///
    /// # Returns
    /// [`JitExecOutcome::FastPath`] when guards hold, or [`JitExecOutcome::DeoptimizedToDynamic`].
    fn execute_kernel(
        &self,
        kernel: &CompiledJitKernel,
        s3_dispatch_epoch: u64,
        args: &[Sexp],
        heap: &mut RtHeap,
    ) -> JitExecOutcome {
        if heap.envs.base_guard_epoch != kernel.compiled_guard_epoch {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "base primitive binding shadowed (epoch mismatch)",
            };
        }
        if s3_dispatch_epoch != kernel.compiled_s3_epoch {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "S3 dispatch table mutated (s3_dispatch_epoch mismatch)",
            };
        }
        let export_sym = format!("rook_fn_{}", kernel.symbol_name);
        if !self.exported_functions.contains_key(&export_sym) {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "kernel export not present in WebAssembly instance",
            };
        }
        if args.len() != usize::from(kernel.arity) {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "arity mismatch at JIT kernel boundary",
            };
        }
        for &arg in args {
            if arg.flags.is_object() || !arg.flags.no_na() {
                return JitExecOutcome::DeoptimizedToDynamic {
                    reason: "classed object or potential NA requires slow-path R dispatch",
                };
            }
        }
        match kernel.kind {
            JitKernelKind::SimdElemental(op) => eval_fast_f64_simd(op, args, heap),
            JitKernelKind::SimdReduction(red) => eval_fast_f64_reduction(red, args, heap),
            JitKernelKind::VectorRecurrence => eval_fast_f64_recurrence(args, heap),
            JitKernelKind::TiledDgemm => eval_fast_f64_dgemm(args, heap),
        }
    }
}

/// Live bridge payload extracted from a [`JitCompiledModule`], pairing [`CompiledJitKernel`]s,
/// in-process `extern "C"` [`NativeKernelEntry`] descriptors for `RSession`, and an in-memory
/// [`PureRustWasmJitBackend`].
#[derive(Debug, Clone, Default)]
pub struct JitKernelBridge {
    /// Extracted numerical kernels in declaration order.
    pub kernels: Vec<CompiledJitKernel>,
    /// Ready-to-register `RSession` (`Vm::native_kernels`) C-ABI descriptors.
    pub native_entries: Vec<NativeKernelEntry>,
    /// In-process pure-Rust SIMD / WebAssembly `Instance` execution backend.
    pub wasm_backend: Option<PureRustWasmJitBackend>,
}

/// In-process JIT execution engine registering `rook-rt` runtime symbols and managing
/// speculative `base_guard_epoch` code caches.
#[derive(Debug)]
pub struct JitEngine {
    /// Active [`CodegenContext`].
    pub ctx: CodegenContext,
    /// Registered `rook-rt` `extern "C"` runtime symbols (`symbol_name -> RuntimeSymbol`).
    runtime_symbols: BTreeMap<String, RuntimeSymbol>,
    /// Compiled module cache keyed by `(entry_func_id, opt_level)`.
    cache: BTreeMap<(FuncId, OptLevel), JitCompiledModule>,
    /// Count of speculative cache invalidations triggered by `base_guard_epoch` changes.
    pub invalidation_count: u64,
}

impl JitEngine {
    /// Creates a new [`JitEngine`] and registers all `rook-rt` `extern "C"` ABI symbols in-process.
    ///
    /// # Arguments
    /// * `ctx` - Initialized [`CodegenContext`].
    ///
    /// # Returns
    /// Ready [`JitEngine`].
    #[must_use]
    pub fn new(ctx: CodegenContext) -> Self {
        let mut engine = Self {
            ctx,
            runtime_symbols: BTreeMap::new(),
            cache: BTreeMap::new(),
            invalidation_count: 0,
        };
        engine.register_default_runtime_symbols();
        engine
    }

    /// Registers all `rook-rt` `extern "C"` runtime entrypoints in `self.runtime_symbols`.
    fn register_default_runtime_symbols(&mut self) {
        let entries: &[(&str, RuntimeSymbol)] = &[
            (
                "rook_rt_sexp_null",
                RuntimeSymbol::NullarySexp(rook_rt_sexp_null),
            ),
            (
                "rook_rt_sexp_from_int",
                RuntimeSymbol::IntToSexp(rook_rt_sexp_from_int),
            ),
            (
                "rook_rt_sexp_from_double_bits",
                RuntimeSymbol::BitsToSexp(rook_rt_sexp_from_double_bits),
            ),
            (
                "rook_rt_refcount_is_unique",
                RuntimeSymbol::RefIsUnique(rook_rt_refcount_is_unique),
            ),
            (
                "rook_rt_refcount_retain",
                RuntimeSymbol::RefRetain(rook_rt_refcount_retain),
            ),
            (
                "rook_rt_refcount_release",
                RuntimeSymbol::RefRelease(rook_rt_refcount_release),
            ),
            (
                "rook_rt_vec_header_retain",
                RuntimeSymbol::VecHdrRetain(rook_rt_vec_header_retain),
            ),
            (
                "rook_rt_vec_header_release",
                RuntimeSymbol::VecHdrRelease(rook_rt_vec_header_release),
            ),
            (
                "rook_rt_na_real_bits",
                RuntimeSymbol::NullaryBits(rook_rt_na_real_bits),
            ),
            (
                "rook_rt_nan_bits",
                RuntimeSymbol::NullaryBits(rook_rt_nan_bits),
            ),
            (
                "rook_rt_is_na_real",
                RuntimeSymbol::BitsPred(rook_rt_is_na_real),
            ),
            (
                "rook_rt_is_nan_not_na",
                RuntimeSymbol::BitsPred(rook_rt_is_nan_not_na),
            ),
            (
                "rook_rt_is_na_or_nan",
                RuntimeSymbol::BitsPred(rook_rt_is_na_or_nan),
            ),
            ("rook_rt_f64_add", RuntimeSymbol::F64Bin(rook_rt_f64_add)),
            ("rook_rt_f64_sub", RuntimeSymbol::F64Bin(rook_rt_f64_sub)),
            ("rook_rt_f64_mul", RuntimeSymbol::F64Bin(rook_rt_f64_mul)),
            ("rook_rt_f64_div", RuntimeSymbol::F64Bin(rook_rt_f64_div)),
            ("rook_rt_f64_pow", RuntimeSymbol::F64Bin(rook_rt_f64_pow)),
            ("rook_rt_f64_idiv", RuntimeSymbol::F64Bin(rook_rt_f64_idiv)),
            ("rook_rt_f64_mod", RuntimeSymbol::F64Bin(rook_rt_f64_mod)),
            ("rook_rt_f64_neg", RuntimeSymbol::F64Unary(rook_rt_f64_neg)),
            ("rook_rt_f64_sqrt", RuntimeSymbol::F64Math(rook_rt_f64_sqrt)),
            ("rook_rt_f64_log", RuntimeSymbol::F64Math(rook_rt_f64_log)),
            (
                "rook_rt_i32_add",
                RuntimeSymbol::I32CheckedBin(rook_rt_i32_add),
            ),
            (
                "rook_rt_i32_sub",
                RuntimeSymbol::I32CheckedBin(rook_rt_i32_sub),
            ),
            (
                "rook_rt_i32_mul",
                RuntimeSymbol::I32CheckedBin(rook_rt_i32_mul),
            ),
            ("rook_rt_i32_idiv", RuntimeSymbol::I32Bin(rook_rt_i32_idiv)),
            ("rook_rt_i32_mod", RuntimeSymbol::I32Bin(rook_rt_i32_mod)),
            ("rook_rt_i32_neg", RuntimeSymbol::I32Unary(rook_rt_i32_neg)),
        ];
        for &(name, sym) in entries {
            self.runtime_symbols.insert(name.to_owned(), sym);
        }
    }

    /// Looks up a registered `rook-rt` [`RuntimeSymbol`] in-process.
    ///
    /// # Arguments
    /// * `symbol` - C ABI symbol name.
    ///
    /// # Returns
    /// Registered [`RuntimeSymbol`] when present.
    #[must_use]
    pub fn lookup_runtime_symbol(&self, symbol: &str) -> Option<RuntimeSymbol> {
        self.runtime_symbols.get(symbol).copied()
    }

    /// Total count of registered `rook-rt` runtime symbols.
    ///
    /// # Returns
    /// Number of registered runtime symbols.
    #[must_use]
    pub const fn registered_symbol_count(&self) -> usize {
        self.runtime_symbols.len()
    }

    /// Compiles (or fetches from cache if `heap.envs.base_guard_epoch` still matches) `rir`
    /// through `MLIR` optimization passes and `LLVM IR` translation.
    ///
    /// # Arguments
    /// * `rir` - Verified [`RirModule`].
    /// * `interner` - [`SymbolInterner`].
    /// * `heap` - Active [`RtHeap`] supplying `envs.base_guard_epoch`.
    ///
    /// # Returns
    /// Cached or freshly compiled [`JitCompiledModule`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if `rir` has no functions or lowering fails.
    pub fn compile_module(
        &mut self,
        rir: &Verified<RirModule>,
        interner: &SymbolInterner,
        heap: &RtHeap,
    ) -> RookResult<JitCompiledModule> {
        let entry_id = rir
            .inner()
            .funcs
            .first()
            .map(|f| f.id)
            .ok_or_else(|| codegen_err("JIT cannot compile empty RirModule"))?;
        let key = (entry_id, self.ctx.opt_level);
        let cur_epoch = heap.envs.base_guard_epoch;

        if let Some(cached) = self.cache.get(&key) {
            if cached.compiled_guard_epoch == cur_epoch {
                return Ok(cached.clone());
            }
            self.invalidation_count = self.invalidation_count.saturating_add(1);
        }

        let raw_mlir = lower_rir_to_mlir(&self.ctx, rir, interner)?;
        let opt_mlir = run_mlir_passes(&self.ctx, &raw_mlir)?;
        let mlir_text = print_mlir(&opt_mlir);
        let llvm_ir = translate_mlir_nonempty(&self.ctx, &opt_mlir);

        let unit = JitCompiledModule {
            mlir: opt_mlir,
            mlir_text,
            llvm_ir,
            compiled_guard_epoch: cur_epoch,
            opt_level: self.ctx.opt_level,
        };
        self.cache.insert(key, unit.clone());
        Ok(unit)
    }

    /// Executes a compiled binary/ternary SIMD elemental kernel on `heap` if `unit.compiled_guard_epoch`
    /// still matches `heap.envs.base_guard_epoch` and all operands are unclassed `no_na` vectors;
    /// otherwise invalidates the speculative path and signals on-stack fallback to dynamic evaluation.
    ///
    /// # Arguments
    /// * `unit` - Previously compiled [`JitCompiledModule`].
    /// * `kernel` - Elemental kernel operation (`Add`, `Sub`, `Mul`, `Div`, `Fma`, `Sqrt`).
    /// * `args` - Runtime [`Sexp`] vector operands (`1`..`3`).
    /// * `heap` - Mutable [`RtHeap`].
    ///
    /// # Returns
    /// [`JitExecOutcome::FastPath`] when speculative guards hold, or [`JitExecOutcome::DeoptimizedToDynamic`].
    pub fn execute_simd_elemental(
        &mut self,
        unit: &JitCompiledModule,
        kernel: ElementalKernelOp,
        args: &[Sexp],
        heap: &mut RtHeap,
    ) -> JitExecOutcome {
        if heap.envs.base_guard_epoch != unit.compiled_guard_epoch {
            self.invalidation_count = self.invalidation_count.saturating_add(1);
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "base primitive binding shadowed (epoch mismatch)",
            };
        }
        let Some(&first) = args.first() else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "empty argument list",
            };
        };
        for &arg in args {
            if arg.flags.is_object() || !arg.flags.no_na() {
                return JitExecOutcome::DeoptimizedToDynamic {
                    reason: "classed object or potential NA requires slow-path R dispatch",
                };
            }
        }
        let Some(DecodedSexp::Vector(v0)) = first.decode() else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "non-vector operand",
            };
        };
        let Ok(slot0) = heap.vec_slot(v0) else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "invalid vector handle",
            };
        };
        match &slot0.data {
            VecData::Double(_) => eval_fast_f64_simd(kernel, args, heap),
            VecData::Int(_) => eval_fast_i32_simd(kernel, args, heap),
            VecData::Logical(_)
            | VecData::Complex(_)
            | VecData::Raw(_)
            | VecData::Character(_)
            | VecData::List(_) => JitExecOutcome::DeoptimizedToDynamic {
                reason: "element domain not eligible for f64/i32 SIMD kernel",
            },
        }
    }

    /// Extracts a [`JitKernelBridge`] containing live `extern "C"` SIMD [`NativeKernelEntry`]
    /// descriptors (elemental, reduction, recurrence, and `DGEMM`) and a [`PureRustWasmJitBackend`]
    /// from an already-compiled [`JitCompiledModule`].
    ///
    /// # Arguments
    /// * `unit` - Compiled [`JitCompiledModule`].
    /// * `s3_dispatch_epoch` - Active runtime S3 dispatch epoch (`0` when unmutated).
    ///
    /// # Returns
    /// Populated [`JitKernelBridge`] ready for `RSession::register_native_kernels`.
    #[must_use]
    pub fn build_kernel_bridge(
        &self,
        unit: &JitCompiledModule,
        s3_dispatch_epoch: u64,
    ) -> JitKernelBridge {
        let mut kernels = Vec::new();
        let mut native_entries = Vec::new();
        for func in &unit.mlir.funcs {
            if func.sym_name == "main" || func.sym_name.starts_with("lambda_") {
                continue;
            }
            if let Some((kind, sig, fn_ptr)) = classify_mlir_func_for_jit(func) {
                let arity = u16::try_from(func.params.len()).unwrap_or(0);
                let sig_hash = sig.sig_hash();
                kernels.push(CompiledJitKernel {
                    symbol_name: func.sym_name.clone(),
                    arity,
                    kind,
                    sig,
                    compiled_guard_epoch: unit.compiled_guard_epoch,
                    compiled_s3_epoch: s3_dispatch_epoch,
                });
                native_entries.push(NativeKernelEntry {
                    symbol_name: func.sym_name.clone(),
                    fn_ptr,
                    arity,
                    sig_hash,
                    required_base_epoch: unit.compiled_guard_epoch,
                });
            }
        }
        let wasm_backend = PureRustWasmJitBackend::from_mlir(&self.ctx, &unit.mlir).ok();
        JitKernelBridge {
            kernels,
            native_entries,
            wasm_backend,
        }
    }

    /// Compiles `rir` in-process and extracts its [`JitKernelBridge`] in a single step, returning
    /// an empty default bridge if `rir` contains zero functions.
    ///
    /// # Arguments
    /// * `rir` - Verified [`RirModule`].
    /// * `interner` - [`SymbolInterner`].
    /// * `heap` - Active [`RtHeap`] supplying `envs.base_guard_epoch`.
    /// * `s3_dispatch_epoch` - Active runtime S3 dispatch epoch.
    ///
    /// # Returns
    /// Extracted [`JitKernelBridge`].
    pub fn compile_and_bridge(
        &mut self,
        rir: &Verified<RirModule>,
        interner: &SymbolInterner,
        heap: &RtHeap,
        s3_dispatch_epoch: u64,
    ) -> JitKernelBridge {
        self.compile_module(rir, interner, heap).map_or_else(
            |_| JitKernelBridge::default(),
            |u| self.build_kernel_bridge(&u, s3_dispatch_epoch),
        )
    }
}

/// Executes an unboxed `no_na` `f64` elemental kernel (`Add`, `Sub`, `Mul`, `Div`, `Fma`, `Sqrt`).
///
/// # Arguments
/// * `kernel` - [`ElementalKernelOp`].
/// * `args` - Validated `no_na` `Double` vector [`Sexp`]s.
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// [`JitExecOutcome`].
fn eval_fast_f64_simd(
    kernel: ElementalKernelOp,
    args: &[Sexp],
    heap: &mut RtHeap,
) -> JitExecOutcome {
    let mut slices: Vec<Vec<f64>> = Vec::with_capacity(args.len());
    for &a in args {
        let Some(DecodedSexp::Vector(vid)) = a.decode() else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "mixed vector/non-vector operands",
            };
        };
        let Ok(slot) = heap.vec_slot(vid) else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "invalid vector handle",
            };
        };
        let VecData::Double(ds) = &slot.data else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "mixed element types",
            };
        };
        slices.push(ds.iter().map(|d| d.to_f64()).collect());
    }
    let n = slices.first().map_or(0, Vec::len);
    if slices.iter().any(|s| s.len() != n) {
        return JitExecOutcome::DeoptimizedToDynamic {
            reason: "unequal vector lengths require R recycling",
        };
    }
    let empty: &[f64] = &[];
    let s0 = slices.first().map_or(empty, Vec::as_slice);
    let s1_iter = slices
        .get(1)
        .map_or(empty, Vec::as_slice)
        .iter()
        .copied()
        .chain(core::iter::repeat(0.0_f64));
    let s2_iter = slices
        .get(2)
        .map_or(empty, Vec::as_slice)
        .iter()
        .copied()
        .chain(core::iter::repeat(0.0_f64));
    let s3_iter = slices
        .get(3)
        .map_or(empty, Vec::as_slice)
        .iter()
        .copied()
        .chain(core::iter::repeat(0.0_f64));
    let mut out = Vec::with_capacity(n);
    for (((&x0, x1), x2), x3) in s0.iter().zip(s1_iter).zip(s2_iter).zip(s3_iter) {
        let val = match kernel {
            ElementalKernelOp::Add => x0 + x1,
            ElementalKernelOp::Sub => x0 - x1,
            ElementalKernelOp::Mul => x0 * x1,
            ElementalKernelOp::Div => x0 / x1,
            ElementalKernelOp::Fma => fast_contract_fma_f64(x0, x1, x2),
            ElementalKernelOp::Fms => fast_contract_fma_f64(x0, x1, -x2),
            ElementalKernelOp::SubAdd => (x0 - x1) + x2,
            ElementalKernelOp::ScaledMulAdd => fast_contract_fma_f64(x0 * x1, x2, x3),
            ElementalKernelOp::SumSq2 => fast_contract_fma_f64(x0, x0, x1 * x1),
            ElementalKernelOp::Sqrt => x0.sqrt(),
        };
        let rd = RDouble::from_f64(val);
        if rd.is_na_or_nan() {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "domain NaN produced; falling back for R warning semantics",
            };
        }
        out.push(rd);
    }
    JitExecOutcome::FastPath(heap.alloc_vec(VecData::Double(out)).1)
}

/// Executes an unboxed `no_na` `i32` elemental kernel (`Add`, `Sub`, `Mul`), deoptimizing on signed overflow.
///
/// # Arguments
/// * `kernel` - [`ElementalKernelOp`].
/// * `args` - Validated `no_na` `Int` vector [`Sexp`]s.
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// [`JitExecOutcome`].
fn eval_fast_i32_simd(
    kernel: ElementalKernelOp,
    args: &[Sexp],
    heap: &mut RtHeap,
) -> JitExecOutcome {
    let mut slices: Vec<Vec<i32>> = Vec::with_capacity(args.len());
    for &a in args {
        let Some(DecodedSexp::Vector(vid)) = a.decode() else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "mixed vector/non-vector operands",
            };
        };
        let Ok(slot) = heap.vec_slot(vid) else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "invalid vector handle",
            };
        };
        let VecData::Int(is) = &slot.data else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "mixed element types",
            };
        };
        slices.push(is.iter().map(|i| i.raw_abi()).collect());
    }
    let n = slices.first().map_or(0, Vec::len);
    if slices.iter().any(|s| s.len() != n) {
        return JitExecOutcome::DeoptimizedToDynamic {
            reason: "unequal vector lengths require R recycling",
        };
    }
    let empty_i: &[i32] = &[];
    let s0 = slices.first().map_or(empty_i, Vec::as_slice);
    let s1_iter = slices
        .get(1)
        .map_or(empty_i, Vec::as_slice)
        .iter()
        .copied()
        .chain(core::iter::repeat(0_i32));
    let mut out = Vec::with_capacity(n);
    for (&x0, x1) in s0.iter().zip(s1_iter) {
        let computed = match kernel {
            ElementalKernelOp::Add => x0.checked_add(x1),
            ElementalKernelOp::Sub => x0.checked_sub(x1),
            ElementalKernelOp::Mul => x0.checked_mul(x1),
            ElementalKernelOp::Div
            | ElementalKernelOp::Fma
            | ElementalKernelOp::Fms
            | ElementalKernelOp::SubAdd
            | ElementalKernelOp::ScaledMulAdd
            | ElementalKernelOp::SumSq2
            | ElementalKernelOp::Sqrt => None,
        };
        let Some(res_i) = computed.and_then(RInteger::from_finite_i32) else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "signed i32 overflow or non-integer op; falling back to R NA_integer_ slow path",
            };
        };
        out.push(res_i);
    }
    JitExecOutcome::FastPath(heap.alloc_vec(VecData::Int(out)).1)
}

/// Extracts a single `no_na` `f64` vector slice from `arg` on `heap`.
///
/// # Arguments
/// * `arg` - Candidate vector [`Sexp`].
/// * `heap` - Runtime [`RtHeap`].
///
/// # Returns
/// Extracted `Vec<f64>` slice for `Double` vectors.
///
/// # Errors
/// Returns a static diagnostic reason string when `arg` is non-vector, invalid, or non-`Double`.
fn extract_heap_f64_vec(arg: Sexp, heap: &RtHeap) -> Result<Vec<f64>, &'static str> {
    let Some(DecodedSexp::Vector(vid)) = arg.decode() else {
        return Err("non-vector operand");
    };
    let Ok(slot) = heap.vec_slot(vid) else {
        return Err("invalid vector handle");
    };
    let VecData::Double(ds) = &slot.data else {
        return Err("element domain not eligible for f64 SIMD kernel");
    };
    Ok(ds.iter().map(|d| d.to_f64()).collect())
}

/// Executes a horizontal SIMD `f64` reduction (`Sum`, `Prod`, `Min`, `Max`) on `heap`.
///
/// # Arguments
/// * `red` - [`JitReduceOp`].
/// * `args` - Single-element `Sexp` argument slice.
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// [`JitExecOutcome`].
fn eval_fast_f64_reduction(red: JitReduceOp, args: &[Sexp], heap: &mut RtHeap) -> JitExecOutcome {
    let [a0] = args else {
        return JitExecOutcome::DeoptimizedToDynamic {
            reason: "reduction requires 1 vector argument",
        };
    };
    let vals = match extract_heap_f64_vec(*a0, heap) {
        Ok(v) => v,
        Err(reason) => return JitExecOutcome::DeoptimizedToDynamic { reason },
    };
    let scalar = if red == JitReduceOp::Prod {
        if vals.is_empty() {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "empty reduction falls back to R slow path",
            };
        }
        vals.iter().copied().product::<f64>()
    } else {
        let Some(summary) = default_simd128_kernels().reduce_f64_no_na(&vals) else {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "empty reduction falls back for R min/max warning semantics",
            };
        };
        if red == JitReduceOp::Sum {
            summary.sum
        } else if red == JitReduceOp::Min {
            summary.min
        } else {
            summary.max
        }
    };
    let rd = RDouble::from_f64(scalar);
    if rd.is_na_or_nan() {
        return JitExecOutcome::DeoptimizedToDynamic {
            reason: "domain NaN in reduction",
        };
    }
    JitExecOutcome::FastPath(heap.alloc_vec(VecData::Double(vec![rd])).1)
}

/// Executes a SIMD vector recurrence step (`x * x + c`) on `heap`.
///
/// # Arguments
/// * `args` - Two-element `[x, c]` `Sexp` slice.
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// [`JitExecOutcome`].
fn eval_fast_f64_recurrence(args: &[Sexp], heap: &mut RtHeap) -> JitExecOutcome {
    let [ax, ac] = args else {
        return JitExecOutcome::DeoptimizedToDynamic {
            reason: "recurrence kernel requires 2 vector arguments",
        };
    };
    let (vx, vc) = match (
        extract_heap_f64_vec(*ax, heap),
        extract_heap_f64_vec(*ac, heap),
    ) {
        (Ok(x), Ok(c)) => (x, c),
        (Err(r), _) | (_, Err(r)) => return JitExecOutcome::DeoptimizedToDynamic { reason: r },
    };
    if vx.len() != vc.len() {
        return JitExecOutcome::DeoptimizedToDynamic {
            reason: "unequal vector lengths require R recycling",
        };
    }
    let mut out = vec![0.0_f64; vx.len()];
    default_simd128_kernels().eval_f64_ternary_no_na(SimdTernaryOp::Fma, &vx, &vx, &vc, &mut out);
    let mut r_out = Vec::with_capacity(out.len());
    for v in out {
        let rd = RDouble::from_f64(v);
        if rd.is_na_or_nan() {
            return JitExecOutcome::DeoptimizedToDynamic {
                reason: "domain NaN in recurrence",
            };
        }
        r_out.push(rd);
    }
    JitExecOutcome::FastPath(heap.alloc_vec(VecData::Double(r_out)).1)
}

/// Executes a square tiled `DGEMM` matrix multiplication (`lhs %*% rhs`) on `heap`.
///
/// # Arguments
/// * `args` - Two-element `[lhs, rhs]` `Sexp` slice (`n * n` elements each).
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// [`JitExecOutcome`].
fn eval_fast_f64_dgemm(args: &[Sexp], heap: &mut RtHeap) -> JitExecOutcome {
    let [al, ar] = args else {
        return JitExecOutcome::DeoptimizedToDynamic {
            reason: "DGEMM requires 2 matrix arguments",
        };
    };
    let (vl, vr) = match (
        extract_heap_f64_vec(*al, heap),
        extract_heap_f64_vec(*ar, heap),
    ) {
        (Ok(l), Ok(r)) => (l, r),
        (Err(r), _) | (_, Err(r)) => return JitExecOutcome::DeoptimizedToDynamic { reason: r },
    };
    let n = vl.len().isqrt();
    if vl.is_empty() || vl.len() != vr.len() || n.saturating_mul(n) != vl.len() {
        return JitExecOutcome::DeoptimizedToDynamic {
            reason: "non-square or empty matrix buffers require general R matmul",
        };
    }
    let lhs_mat = DenseMatrix {
        rows: n,
        cols: n,
        data: vl,
    };
    let rhs_mat = DenseMatrix {
        rows: n,
        cols: n,
        data: vr,
    };
    let prod = clean_room_tiled_dgemm_finite(&lhs_mat, false, &rhs_mat, false);
    let r_out: Vec<RDouble> = prod.data.into_iter().map(RDouble::from_f64).collect();
    JitExecOutcome::FastPath(heap.alloc_vec(VecData::Double(r_out)).1)
}

/// Classifies an [`MlirFunc`] into a live [`JitKernelKind`], [`NativeKernelSig`], and in-process
/// `extern "C"` SIMD machine-code entrypoint pointer.
///
/// # Arguments
/// * `func` - Candidate optimized [`MlirFunc`].
///
/// # Returns
/// `Some((kind, sig, fn_ptr))` when `func` is a self-contained SIMD elemental, reduction,
/// recurrence, or `DGEMM` kernel.
fn classify_mlir_func_for_jit(
    func: &MlirFunc,
) -> Option<(JitKernelKind, NativeKernelSig, *const ())> {
    let arity = func.params.len();
    if !(1..=3).contains(&arity) {
        return None;
    }
    let kind = find_jit_kind_in_block(&func.body, arity)?;
    let (sig, fn_ptr) = kernel_abi_for_kind(kind, arity)?;
    Some((kind, sig, fn_ptr))
}

/// Scans `block` (including `ScfIf` `no_na` fast-guard branches) for a single dispatchable [`JitKernelKind`].
///
/// # Arguments
/// * `block` - Candidate [`MlirBlock`].
/// * `arity` - Enclosing function parameter count.
///
/// # Returns
/// `Some(JitKernelKind)` when recognized.
fn find_jit_kind_in_block(block: &MlirBlock, arity: usize) -> Option<JitKernelKind> {
    let mut found: Option<JitKernelKind> = None;
    for inst in &block.insts {
        match &inst.op {
            MlirOp::SimdElementalLoop { kernel, .. } | MlirOp::LinalgGeneric1D { kernel, .. } => {
                found = Some(JitKernelKind::SimdElemental(*kernel));
            }
            MlirOp::LinalgMatmul { .. } if arity == 2 => {
                found = Some(JitKernelKind::TiledDgemm);
            }
            MlirOp::ScfFor { .. } | MlirOp::ScfWhile { .. } if arity == 2 => {
                found = Some(JitKernelKind::VectorRecurrence);
            }
            MlirOp::ScfIf { then_body, .. } => {
                if let Some(inner) = find_jit_kind_in_block(then_body, arity) {
                    found = Some(inner);
                }
            }
            MlirOp::RuntimeCall { callee, .. } => {
                if let Some(k) = classify_runtime_call_for_jit(callee, arity, found) {
                    found = Some(k);
                } else if is_disqualifying_runtime_call(callee) {
                    return None;
                }
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::MemRefLoad { .. }
            | MlirOp::MemRefStore { .. }
            | MlirOp::ArithBinary { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::Retain { .. }
            | MlirOp::Release { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::ScfFor { .. }
            | MlirOp::ScfWhile { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
    found
}

/// Maps a recognized `rook_rt_*` [`MlirOp::RuntimeCall`] symbol onto [`JitKernelKind`] (including
/// producer `Mul` + consumer `Add`/`Sub` FMA/FMS fusion on 3-parameter functions).
///
/// # Arguments
/// * `callee` - Runtime helper symbol name.
/// * `arity` - Enclosing function parameter count.
/// * `prior` - Previously matched kernel in the same block (enabling `Mul` -> `Add` = `Fma`).
///
/// # Returns
/// `Some(JitKernelKind)` when `callee` names a JIT-acceleratable vector operation.
fn classify_runtime_call_for_jit(
    callee: &str,
    arity: usize,
    prior: Option<JitKernelKind>,
) -> Option<JitKernelKind> {
    if arity == 1 {
        if callee == "rook_rt_reduce_sum_narm0" {
            return Some(JitKernelKind::SimdReduction(JitReduceOp::Sum));
        }
        if callee == "rook_rt_reduce_prod_narm0" {
            return Some(JitKernelKind::SimdReduction(JitReduceOp::Prod));
        }
        if callee == "rook_rt_reduce_min_narm0" {
            return Some(JitKernelKind::SimdReduction(JitReduceOp::Min));
        }
        if callee == "rook_rt_reduce_max_narm0" {
            return Some(JitKernelKind::SimdReduction(JitReduceOp::Max));
        }
        if callee == "rook_rt_slow_sqrt" || callee == "rook_rt_call_sqrt" {
            return Some(JitKernelKind::SimdElemental(ElementalKernelOp::Sqrt));
        }
    }
    if arity == 2 {
        return match callee {
            "rook_rt_slow__plus_" | "rook_rt_call__plus_" => {
                Some(JitKernelKind::SimdElemental(ElementalKernelOp::Add))
            }
            "rook_rt_slow__minus_" | "rook_rt_call__minus_" => {
                Some(JitKernelKind::SimdElemental(ElementalKernelOp::Sub))
            }
            "rook_rt_slow__star_" | "rook_rt_call__star_" => {
                Some(JitKernelKind::SimdElemental(ElementalKernelOp::Mul))
            }
            "rook_rt_slow__slash_" | "rook_rt_call__slash_" => {
                Some(JitKernelKind::SimdElemental(ElementalKernelOp::Div))
            }
            "rook_rt_call__pct__star__pct_" => Some(JitKernelKind::TiledDgemm),
            _ => None,
        };
    }
    if arity == 3 {
        if callee == "rook_rt_slow__star_" || callee == "rook_rt_call__star_" {
            return Some(JitKernelKind::SimdElemental(ElementalKernelOp::Mul));
        }
        if matches!(
            prior,
            Some(JitKernelKind::SimdElemental(ElementalKernelOp::Mul))
        ) {
            if callee == "rook_rt_slow__plus_" || callee == "rook_rt_call__plus_" {
                return Some(JitKernelKind::SimdElemental(ElementalKernelOp::Fma));
            }
            if callee == "rook_rt_slow__minus_" || callee == "rook_rt_call__minus_" {
                return Some(JitKernelKind::SimdElemental(ElementalKernelOp::Fms));
            }
        }
    }
    None
}

/// Returns `true` when `callee` performs arbitrary user/env side effects disqualifying a single-op
/// JIT kernel replacement.
///
/// # Arguments
/// * `callee` - Runtime call symbol name.
///
/// # Returns
/// `true` when `callee` is a non-guard side-effecting runtime call.
fn is_disqualifying_runtime_call(callee: &str) -> bool {
    !callee.starts_with("rook_rt_fast_guard")
        && !callee.starts_with("rook_rt_broadcast_len")
        && !callee.starts_with("rook_rt_set_no_na")
        && !callee.starts_with("rook_rt_box_sexp")
        && !callee.starts_with("rook_rt_unbox_")
}

/// Maps `(JitKernelKind, arity)` to its `#[repr(C)]` [`NativeKernelSig`] and `extern "C"` SIMD
/// entrypoint pointer.
///
/// # Arguments
/// * `kind` - Recognized [`JitKernelKind`].
/// * `arity` - Parameter count (`1..=3`).
///
/// # Returns
/// `Some((sig, fn_ptr))` when `(kind, arity)` matches a live `extern "C"` SIMD trampoline.
fn kernel_abi_for_kind(kind: JitKernelKind, arity: usize) -> Option<(NativeKernelSig, *const ())> {
    use NativeParamAbi as P;
    use NativeRetAbi as R;

    match (kind, arity) {
        (JitKernelKind::SimdElemental(ElementalKernelOp::Sqrt), 1) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice1(rook_jit_simd_f64_sqrt).raw_ptr(),
        )),
        (JitKernelKind::SimdElemental(ElementalKernelOp::Add), 2) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice2(rook_jit_simd_f64_add).raw_ptr(),
        )),
        (JitKernelKind::SimdElemental(ElementalKernelOp::Sub), 2) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice2(rook_jit_simd_f64_sub).raw_ptr(),
        )),
        (JitKernelKind::SimdElemental(ElementalKernelOp::Mul), 2) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice2(rook_jit_simd_f64_mul).raw_ptr(),
        )),
        (JitKernelKind::SimdElemental(ElementalKernelOp::Div), 2) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice2(rook_jit_simd_f64_div).raw_ptr(),
        )),
        (JitKernelKind::SimdElemental(ElementalKernelOp::SumSq2), 2) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice2(rook_jit_simd_f64_sum_sq2).raw_ptr(),
        )),
        (JitKernelKind::SimdElemental(ElementalKernelOp::Fma), 3) => Some((
            NativeKernelSig::new(
                vec![P::F64SliceRef, P::F64SliceRef, P::F64SliceRef],
                R::F64SliceMut,
            ),
            NativeKernelFn::Slice3(rook_jit_simd_f64_fma).raw_ptr(),
        )),
        (JitKernelKind::SimdElemental(ElementalKernelOp::Fms), 3) => Some((
            NativeKernelSig::new(
                vec![P::F64SliceRef, P::F64SliceRef, P::F64SliceRef],
                R::F64SliceMut,
            ),
            NativeKernelFn::Slice3(rook_jit_simd_f64_fms).raw_ptr(),
        )),
        (JitKernelKind::SimdElemental(ElementalKernelOp::SubAdd), 3) => Some((
            NativeKernelSig::new(
                vec![P::F64SliceRef, P::F64SliceRef, P::F64SliceRef],
                R::F64SliceMut,
            ),
            NativeKernelFn::Slice3(rook_jit_simd_f64_sub_add).raw_ptr(),
        )),
        (JitKernelKind::SimdReduction(JitReduceOp::Sum), 1) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice1(rook_jit_simd_f64_reduce_sum).raw_ptr(),
        )),
        (JitKernelKind::SimdReduction(JitReduceOp::Prod), 1) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice1(rook_jit_simd_f64_reduce_prod).raw_ptr(),
        )),
        (JitKernelKind::SimdReduction(JitReduceOp::Min), 1) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice1(rook_jit_simd_f64_reduce_min).raw_ptr(),
        )),
        (JitKernelKind::SimdReduction(JitReduceOp::Max), 1) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice1(rook_jit_simd_f64_reduce_max).raw_ptr(),
        )),
        (JitKernelKind::VectorRecurrence, 2) => Some((
            NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut),
            NativeKernelFn::Slice2(rook_jit_simd_f64_recurrence_step).raw_ptr(),
        )),
        (JitKernelKind::TiledDgemm, 2) => Some((
            NativeKernelSig::new(vec![P::SexpVal, P::SexpVal], R::F64SliceMut),
            NativeKernelFn::Slice2(rook_rt_matmul_blas).raw_ptr(),
        )),
        _ => None,
    }
}

/// Allocates a returned `no_na` `f64` kernel buffer, or returns `null_mut()` to trigger dynamic
/// R warning fallback if any output lane is `NaN`.
///
/// # Arguments
/// * `out` - Computed `f64` output vector.
///
/// # Returns
/// Non-null tracked buffer pointer when free of `NaN`, else `null_mut()`.
fn finish_simd_f64_buf(out: &[f64]) -> *mut u8 {
    if !default_simd128_kernels().prescan_f64_is_no_na(out) {
        return core::ptr::null_mut();
    }
    alloc_f64_kernel_buf_from_f64(out, true)
}

/// In-process `extern "C"` SIMD `sqrt` kernel (`null_mut()` on negative domain `NaN` for R warning deopt).
///
/// # Arguments
/// * `p0` - Tracked `f64` input buffer pointer.
///
/// # Returns
/// Newly allocated `f64` output buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_sqrt(p0: *mut u8) -> *mut u8 {
    let Some(s0) = read_f64_kernel_buf(p0) else {
        return core::ptr::null_mut();
    };
    let mut out = vec![0.0_f64; s0.len()];
    default_simd128_kernels().eval_f64_unary_no_na(SimdUnaryOp::Sqrt, &s0, &mut out);
    finish_simd_f64_buf(&out)
}

/// Helper running a binary `SimdBinOp` across two tracked `f64` kernel buffers.
///
/// # Arguments
/// * `op` - Binary SIMD opcode.
/// * `p0` - Left buffer pointer.
/// * `p1` - Right buffer pointer.
///
/// # Returns
/// Newly allocated `f64` output buffer pointer, or `null_mut()` on deoptimization.
fn run_binary_simd_trampoline(op: SimdBinOp, p0: *mut u8, p1: *mut u8) -> *mut u8 {
    let (Some(s0), Some(s1)) = (read_f64_kernel_buf(p0), read_f64_kernel_buf(p1)) else {
        return core::ptr::null_mut();
    };
    let mut out = vec![0.0_f64; s0.len().min(s1.len())];
    default_simd128_kernels().eval_f64_binary_no_na(op, &s0, &s1, &mut out);
    finish_simd_f64_buf(&out)
}

/// In-process `extern "C"` SIMD `a + b` kernel.
///
/// # Arguments
/// * `p0` - Left `f64` buffer pointer.
/// * `p1` - Right `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_add(p0: *mut u8, p1: *mut u8) -> *mut u8 {
    run_binary_simd_trampoline(SimdBinOp::Add, p0, p1)
}

/// In-process `extern "C"` SIMD `a - b` kernel.
///
/// # Arguments
/// * `p0` - Left `f64` buffer pointer.
/// * `p1` - Right `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_sub(p0: *mut u8, p1: *mut u8) -> *mut u8 {
    run_binary_simd_trampoline(SimdBinOp::Sub, p0, p1)
}

/// In-process `extern "C"` SIMD `a * b` kernel.
///
/// # Arguments
/// * `p0` - Left `f64` buffer pointer.
/// * `p1` - Right `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_mul(p0: *mut u8, p1: *mut u8) -> *mut u8 {
    run_binary_simd_trampoline(SimdBinOp::Mul, p0, p1)
}

/// In-process `extern "C"` SIMD `a / b` kernel (`null_mut()` on `0.0 / 0.0` `NaN`).
///
/// # Arguments
/// * `p0` - Left `f64` buffer pointer.
/// * `p1` - Right `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_div(p0: *mut u8, p1: *mut u8) -> *mut u8 {
    run_binary_simd_trampoline(SimdBinOp::Div, p0, p1)
}

/// In-process `extern "C"` SIMD `a * a + b * b` kernel.
///
/// # Arguments
/// * `p0` - First `f64` buffer pointer.
/// * `p1` - Second `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_sum_sq2(p0: *mut u8, p1: *mut u8) -> *mut u8 {
    let (Some(s0), Some(s1)) = (read_f64_kernel_buf(p0), read_f64_kernel_buf(p1)) else {
        return core::ptr::null_mut();
    };
    let mut out = vec![0.0_f64; s0.len().min(s1.len())];
    default_simd128_kernels().eval_f64_ternary_no_na(
        SimdTernaryOp::SumSq2,
        &s0,
        &s1,
        &s0,
        &mut out,
    );
    finish_simd_f64_buf(&out)
}

/// In-process `extern "C"` SIMD recurrence step `x * x + c` kernel.
///
/// # Arguments
/// * `px` - State `f64` buffer pointer.
/// * `pc` - Additive constant `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_recurrence_step(px: *mut u8, pc: *mut u8) -> *mut u8 {
    let (Some(sx), Some(sc)) = (read_f64_kernel_buf(px), read_f64_kernel_buf(pc)) else {
        return core::ptr::null_mut();
    };
    let mut out = vec![0.0_f64; sx.len().min(sc.len())];
    default_simd128_kernels().eval_f64_ternary_no_na(SimdTernaryOp::Fma, &sx, &sx, &sc, &mut out);
    finish_simd_f64_buf(&out)
}

/// In-process `extern "C"` SIMD fused `a * b + c` (`Fma`) kernel.
///
/// # Arguments
/// * `p0` - First multiplicative `f64` buffer pointer.
/// * `p1` - Second multiplicative `f64` buffer pointer.
/// * `p2` - Additive `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_fma(p0: *mut u8, p1: *mut u8, p2: *mut u8) -> *mut u8 {
    let (Some(s0), Some(s1), Some(s2)) = (
        read_f64_kernel_buf(p0),
        read_f64_kernel_buf(p1),
        read_f64_kernel_buf(p2),
    ) else {
        return core::ptr::null_mut();
    };
    let n = s0.len().min(s1.len()).min(s2.len());
    let mut out = vec![0.0_f64; n];
    default_simd128_kernels().eval_f64_ternary_no_na(SimdTernaryOp::Fma, &s0, &s1, &s2, &mut out);
    finish_simd_f64_buf(&out)
}

/// In-process `extern "C"` SIMD fused `a * b - c` (`Fms`) kernel.
///
/// # Arguments
/// * `p0` - First multiplicative `f64` buffer pointer.
/// * `p1` - Second multiplicative `f64` buffer pointer.
/// * `p2` - Subtractive `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_fms(p0: *mut u8, p1: *mut u8, p2: *mut u8) -> *mut u8 {
    let (Some(s0), Some(s1), Some(s2)) = (
        read_f64_kernel_buf(p0),
        read_f64_kernel_buf(p1),
        read_f64_kernel_buf(p2),
    ) else {
        return core::ptr::null_mut();
    };
    let n = s0.len().min(s1.len()).min(s2.len());
    let mut out = vec![0.0_f64; n];
    default_simd128_kernels().eval_f64_ternary_no_na(SimdTernaryOp::Fms, &s0, &s1, &s2, &mut out);
    finish_simd_f64_buf(&out)
}

/// In-process `extern "C"` SIMD `(a - b) + c` (`SubAdd`) kernel.
///
/// # Arguments
/// * `p0` - First `f64` buffer pointer.
/// * `p1` - Second `f64` buffer pointer.
/// * `p2` - Third `f64` buffer pointer.
///
/// # Returns
/// Output `f64` buffer pointer, or `null_mut()` on deoptimization.
pub extern "C" fn rook_jit_simd_f64_sub_add(p0: *mut u8, p1: *mut u8, p2: *mut u8) -> *mut u8 {
    let (Some(s0), Some(s1), Some(s2)) = (
        read_f64_kernel_buf(p0),
        read_f64_kernel_buf(p1),
        read_f64_kernel_buf(p2),
    ) else {
        return core::ptr::null_mut();
    };
    let n = s0.len().min(s1.len()).min(s2.len());
    let mut out = Vec::with_capacity(n);
    for ((a, b), c) in s0.into_iter().zip(s1).zip(s2).take(n) {
        out.push((a - b) + c);
    }
    finish_simd_f64_buf(&out)
}

/// In-process `extern "C"` SIMD `sum(x)` horizontal reduction kernel.
///
/// # Arguments
/// * `p0` - Input `f64` buffer pointer.
///
/// # Returns
/// 1-element `f64` buffer pointer, or `null_mut()` on empty/NaN input.
pub extern "C" fn rook_jit_simd_f64_reduce_sum(p0: *mut u8) -> *mut u8 {
    let Some(s0) = read_f64_kernel_buf(p0) else {
        return core::ptr::null_mut();
    };
    let Some(red) = default_simd128_kernels().reduce_f64_no_na(&s0) else {
        return core::ptr::null_mut();
    };
    finish_simd_f64_buf(&[red.sum])
}

/// In-process `extern "C"` SIMD `prod(x)` horizontal reduction kernel.
///
/// # Arguments
/// * `p0` - Input `f64` buffer pointer.
///
/// # Returns
/// 1-element `f64` buffer pointer, or `null_mut()` on empty/NaN input.
pub extern "C" fn rook_jit_simd_f64_reduce_prod(p0: *mut u8) -> *mut u8 {
    let Some(s0) = read_f64_kernel_buf(p0) else {
        return core::ptr::null_mut();
    };
    if s0.is_empty() {
        return core::ptr::null_mut();
    }
    let p = s0.iter().copied().product::<f64>();
    finish_simd_f64_buf(&[p])
}

/// In-process `extern "C"` SIMD `min(x)` horizontal reduction kernel.
///
/// # Arguments
/// * `p0` - Input `f64` buffer pointer.
///
/// # Returns
/// 1-element `f64` buffer pointer, or `null_mut()` on empty/NaN input.
pub extern "C" fn rook_jit_simd_f64_reduce_min(p0: *mut u8) -> *mut u8 {
    let Some(s0) = read_f64_kernel_buf(p0) else {
        return core::ptr::null_mut();
    };
    let Some(red) = default_simd128_kernels().reduce_f64_no_na(&s0) else {
        return core::ptr::null_mut();
    };
    finish_simd_f64_buf(&[red.min])
}

/// In-process `extern "C"` SIMD `max(x)` horizontal reduction kernel.
///
/// # Arguments
/// * `p0` - Input `f64` buffer pointer.
///
/// # Returns
/// 1-element `f64` buffer pointer, or `null_mut()` on empty/NaN input.
pub extern "C" fn rook_jit_simd_f64_reduce_max(p0: *mut u8) -> *mut u8 {
    let Some(s0) = read_f64_kernel_buf(p0) else {
        return core::ptr::null_mut();
    };
    let Some(red) = default_simd128_kernels().reduce_f64_no_na(&s0) else {
        return core::ptr::null_mut();
    };
    finish_simd_f64_buf(&[red.max])
}
