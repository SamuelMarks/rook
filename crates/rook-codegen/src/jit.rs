// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! In-process JIT compilation & execution engine with speculative guard invalidation (`rook-codegen::jit`).
//!
//! Registers `rook-rt` `extern "C"` runtime symbols in an explicit symbol table, compiles `RIR`
//! modules through `MLIR` and `LLVM IR`, caches compiled units keyed by `(FuncId, OptLevel, base_guard_epoch)`,
//! executes SIMD-eligible fast-path vector kernels, and performs automatic speculative invalidation +
//! on-stack fallback when `base` primitives (`+`, `-`, `*`, `/`) are shadowed at runtime.

use crate::context::{CodegenContext, OptLevel, codegen_err};
use crate::llvm_ir::translate_mlir_nonempty;
use crate::mlir::{ElementalKernelOp, MlirModule, lower_rir_to_mlir, print_mlir, run_mlir_passes};
use rook_core::{FuncId, RDouble, RInteger, Verified, fast_contract_fma_f64};
use rook_error::RookResult;
use rook_rir::RirModule;
use rook_rt::abi::{
    AbiReleaseResult, rook_rt_refcount_is_unique, rook_rt_refcount_release,
    rook_rt_refcount_retain, rook_rt_sexp_from_double_bits, rook_rt_sexp_from_int,
    rook_rt_sexp_null, rook_rt_vec_header_release, rook_rt_vec_header_retain,
};
use rook_rt::kernels::{
    CheckedI32Result, F64KernelResult, rook_rt_f64_add, rook_rt_f64_div, rook_rt_f64_idiv,
    rook_rt_f64_log, rook_rt_f64_mod, rook_rt_f64_mul, rook_rt_f64_neg, rook_rt_f64_pow,
    rook_rt_f64_sqrt, rook_rt_f64_sub, rook_rt_i32_add, rook_rt_i32_idiv, rook_rt_i32_mod,
    rook_rt_i32_mul, rook_rt_i32_neg, rook_rt_i32_sub, rook_rt_is_na_or_nan, rook_rt_is_na_real,
    rook_rt_is_nan_not_na, rook_rt_na_real_bits, rook_rt_nan_bits,
};
use rook_rt::{DecodedSexp, RefCountWord, RtHeap, Sexp, VecData, VecHeader};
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
    pub fn registered_symbol_count(&self) -> usize {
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
