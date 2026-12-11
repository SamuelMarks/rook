// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.x runtime evaluator, homoiconic NSE engine, COW memory model, and formatter (`rook-eval`).
//!
//! Powers `rook run` and `rook repl` across all R 4.x language domains while maintaining
//! Copy-On-Modify (`COW`) zero-copy single-owner updates and `O(1)` compact ranges.

/// Vectorized arithmetic, relational, Kleene logic, math intrinsics, and reductions.
pub mod arith;
/// Column-major matrices, N-D arrays, and `BLAS`/`LAPACK` linear algebra wrappers.
pub mod arrays;
/// Core base primitives, operators, predicates, coercions, and attribute setters.
pub mod builtins;
/// Extended sequence, string, regex, NSE, environment, condition, and S4 builtins.
pub mod builtins_ext;
/// Deterministic binary codec (`ROOKAOT\x02` / `ROOKAOT\x01`) for standalone and portable `.rookb` bundles.
pub mod bundle;
/// Deduplicated string-pool, varint, and `CompiledClosurePlan` bytecode serializer for `ROOKAOT\x02`.
pub mod bundle_plan;
/// Coercion hierarchy, `as.*` conversions, `c()`, and binary attribute propagation.
pub mod coerce;
/// Epoch-guarded register bytecode closure plans and indexed frame slots.
pub mod fast_plan;
/// Unboxed scalar (`f64`/`i32`) register inference, small-vector SROA, and scalar self-recursion.
pub mod fast_scalar;
/// Clean-room `.RookCall` foreign C-ABI marshaling bridge.
pub mod ffi_eval;
/// Exact R 4.x `print()`, `formatReal`, matrix/list/S4 display, and `deparse()`.
pub mod format;
/// Homoiconic lowering from `rook-ast::AstModule` into `RVal`.
pub mod lower_ast;
/// S3 (`UseMethod`, `NextMethod`, Group & Internal Generics) and S4 multiple dispatch.
pub mod oop;
/// Subsetting (`[`, `[[`, `$`) and single-owner zero-copy subassignment (`[<-`, `[[<-`, `$<-`).
pub mod subset;
/// Runtime `RVal`, `VecBox`, `ListBox`, `LangCall`, `ClosureVal`, and `EvalFlow` types.
pub mod value;
/// Virtual machine, lexical environments, lazy promises, conditions, and special forms.
pub mod vm;

use bundle::AotBundle;
use lower_ast::parse_and_lower_r;
use rook_core::FileId;
use rook_error::RookResult;
use value::{EvalFlow, EvalOutput, RVal, rt_err};
use vm::Vm;

pub use bundle::{
    AotBundle as PreloweredBundle, BUNDLE_MAGIC, BUNDLE_MAGIC_V1, BUNDLE_MAGIC_V2, OptLevelTag,
    precompile_bundle_closures,
};

/// Persistent R 4.x evaluation session maintaining `.GlobalEnv`, S3/S4 tables, and captured stdout.
pub struct RSession {
    /// Underlying [`Vm`] state.
    pub vm: Vm,
}

impl Default for RSession {
    /// Constructs a default [`RSession`] with no trailing CLI arguments.
    ///
    /// # Returns
    /// Initialized [`RSession`].
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl RSession {
    /// Constructs a new [`RSession`] configured with `trailing_args` for `commandArgs()`.
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    ///
    /// # Returns
    /// Initialized [`RSession`].
    #[must_use]
    pub fn new(trailing_args: Vec<String>) -> Self {
        Self {
            vm: Vm::new(trailing_args),
        }
    }

    /// Evaluates an R script or REPL snippet in `.GlobalEnv`, auto-`print()`ing visible top-level results!
    ///
    /// # Arguments
    /// * `file` - Source [`FileId`].
    /// * `source` - UTF-8 R source text.
    ///
    /// # Returns
    /// Final top-level [`EvalOutput`] (`EvalOutput::invis(RVal::Null)` on empty script).
    ///
    /// # Errors
    /// Propagates lexical, syntax, or uncaught runtime [`rook_error::RookError`]s.
    pub fn eval_source(&mut self, file: FileId, source: &str) -> RookResult<EvalOutput> {
        let stmts = parse_and_lower_r(file, source)?;
        self.eval_statements(&stmts)
    }

    /// Registers a slice of validated AOT [`rook_rt::NativeKernelEntry`] descriptors before
    /// executing a pre-lowered bundle.
    ///
    /// # Arguments
    /// * `entries` - Validated native kernel descriptors.
    pub fn register_native_kernels(&mut self, entries: &[rook_rt::NativeKernelEntry]) {
        for entry in entries {
            let _ = self.vm.register_native_kernel(entry.clone());
        }
    }

    /// Registers a clean-room [`rook_rt::ForeignCallable`] entrypoint invokable via `.RookCall`.
    ///
    /// # Arguments
    /// * `callable` - Foreign C-ABI callable descriptor.
    pub fn register_foreign_callable(&mut self, callable: rook_rt::ForeignCallable) {
        self.vm.register_foreign_callable(callable);
    }

    /// Deserializes a pre-lowered `ROOKAOT\x01` binary bundle and executes its statements in
    /// `.GlobalEnv` with zero runtime lexing, parsing, or IR re-lowering.
    ///
    /// # Arguments
    /// * `bundle_bytes` - Serialized [`AotBundle`] payload.
    ///
    /// # Returns
    /// Final top-level [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::AotBundleCorrupt`] or uncaught runtime [`rook_error::RookError`]s.
    pub fn eval_prelowered_bundle(&mut self, bundle_bytes: &[u8]) -> RookResult<EvalOutput> {
        let bundle = AotBundle::decode(bundle_bytes)?;
        self.eval_statements(&bundle.statements)
    }

    /// Evaluates a slice of pre-lowered homoiconic [`RVal`] statements in `.GlobalEnv`.
    ///
    /// # Arguments
    /// * `stmts` - Ordered top-level [`RVal`] expressions.
    ///
    /// # Returns
    /// Final top-level [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates uncaught runtime [`rook_error::RookError`]s.
    fn eval_statements(&mut self, stmts: &[RVal]) -> RookResult<EvalOutput> {
        let mut last = EvalOutput::invis(RVal::Null);
        for stmt in stmts {
            let _ = core::mem::replace(&mut last.value, RVal::Null);
            let out = Self::unwrap_top_flow(self.vm.eval_expr(stmt, Vm::GLOBAL_ENV))?;
            if out.visible {
                let _ =
                    Self::unwrap_top_flow(self.vm.eval_print(out.value.clone(), Vm::GLOBAL_ENV))?;
            }
            last = out;
        }
        Ok(last)
    }

    /// Drains and returns all standard output accumulated since the previous call.
    ///
    /// # Returns
    /// Captured UTF-8 stdout string.
    pub fn take_stdout(&mut self) -> String {
        core::mem::take(&mut self.vm.stdout)
    }

    /// Releases reusable VM scratch stacks, free-lists, and excess `stdout` buffer capacity.
    pub fn trim_scratch_pools(&mut self) {
        self.vm.fast_stack_pool.clear();
        self.vm.fast_stack_pool.shrink_to_fit();
        self.vm.free_env_ids.shrink_to_fit();
        self.vm.free_promise_ids.shrink_to_fit();
        self.vm.gc_pinned_rvals.shrink_to_fit();
        self.vm.stdout.shrink_to_fit();
    }

    /// Estimates the live heap byte footprint of environments, promises, fast stacks, and `stdout`.
    ///
    /// # Returns
    /// Approximate live byte count (`>= 1`).
    #[must_use]
    pub fn estimated_heap_bytes(&self) -> u64 {
        let env_bytes = self
            .vm
            .envs
            .iter()
            .map(|e| e.bindings.len().saturating_mul(64).saturating_add(48))
            .fold(0_usize, usize::saturating_add);
        let prom_bytes = self.vm.promises.capacity().saturating_mul(64);
        let stack_bytes = self.vm.fast_stack_pool.capacity().saturating_mul(256);
        let out_bytes = self.vm.stdout.capacity();
        let total = env_bytes
            .saturating_add(prom_bytes)
            .saturating_add(stack_bytes)
            .saturating_add(out_bytes);
        u64::try_from(total).unwrap_or(u64::MAX)
    }

    /// Converts a top-level [`EvalFlow`] into a [`rook_error::RookError`].
    ///
    /// # Arguments
    /// * `res` - Top-level evaluation flow result.
    ///
    /// # Returns
    /// [`EvalOutput`] on normal completion.
    ///
    /// # Errors
    /// Converts top-level `break`/`next`/`return`/uncaught condition into [`rook_error::RookError`].
    fn unwrap_top_flow(res: Result<EvalOutput, EvalFlow>) -> RookResult<EvalOutput> {
        match res {
            Ok(out) => Ok(out),
            Err(EvalFlow::Error(err)) => Err(err),
            Err(EvalFlow::Break | EvalFlow::Next) => {
                Err(rt_err("no loop for break/next, jumping to top level"))
            }
            Err(
                EvalFlow::Return(_) | EvalFlow::ExitingCatch { .. } | EvalFlow::RestartJump { .. },
            ) => Err(rt_err("no function to return from, jumping to top level")),
        }
    }
}
