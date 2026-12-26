// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal `EvalFastPort`, `EvalDataPort`, and `EvalIoPort` trait definitions (`rook-eval-core::ports`).

use super::{OwnedTaggedArgs, TaggedArgs};
use crate::fast_ir::{BaseGuardEpoch, ClosurePurityTier, CompiledClosurePlan};
use crate::value::{ClosureVal, FlowResult, FormalSpec, RVal, rt_err};
use crate::vm::{EnvGenId, S3ActiveContext, Vm};
use rook_error::RookResult;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Call invocation bundle passed to [`EvalFastPort::exec_fast_plan`].
pub struct FastPlanExecReq<'a> {
    /// Target R closure handle.
    pub cl: &'a Rc<ClosureVal>,
    /// Validated bytecode plan to execute.
    pub plan: &'a CompiledClosurePlan,
    /// Matched positional actual argument values (`len == plan.param_count`).
    pub matched_args: Vec<RVal>,
    /// Dynamic caller environment id.
    pub caller_env: u32,
    /// Optional active S3 `NextMethod` dispatch context.
    pub s3_ctx: Option<&'a S3ActiveContext>,
}

/// Closure plan compilation request passed to [`EvalFastPort::compile_closure_plan_for_env`].
pub struct ClosureCompileReq<'a> {
    /// Ordered formal parameter specifications.
    pub params: &'a [FormalSpec],
    /// Lowered homoiconic body expression.
    pub body: &'a RVal,
    /// Current [`BaseGuardEpoch`].
    pub epoch: BaseGuardEpoch,
    /// Generational handle of the defining lexical scope.
    pub enclosing_env: EnvGenId,
    /// Pre-resolved `(symbol_name, owning_env_gen)` pairs for captured upvalues.
    pub upvalue_envs: &'a [(String, EnvGenId)],
}

/// Hexagonal port implemented by `rook-eval-fast` for closure bytecode compilation and execution.
pub trait EvalFastPort: Send + Sync {
    /// Classifies whether `(params, body)` is eligible for register-bytecode execution.
    ///
    /// # Arguments
    /// * `params` - Formal parameter specifications.
    /// * `body` - Lowered homoiconic body expression.
    ///
    /// # Returns
    /// Inferred [`ClosurePurityTier`].
    fn classify_closure_purity(&self, params: &[FormalSpec], body: &RVal) -> ClosurePurityTier {
        let _ = (params, body);
        ClosurePurityTier::DynamicFallbackOnly
    }

    /// Compiles a closure definition into a [`CompiledClosurePlan`].
    ///
    /// # Arguments
    /// * `req` - [`ClosureCompileReq`] carrying formals, body, epoch, and upvalues.
    ///
    /// # Returns
    /// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
    fn compile_closure_plan_for_env(
        &self,
        req: ClosureCompileReq<'_>,
    ) -> Option<Rc<CompiledClosurePlan>> {
        let _ = req;
        None
    }

    /// Upgrades `cl.fast_plan` with `SelfCall` / `TailSelfCall` and native `@rook_fn_*` kernels.
    ///
    /// # Arguments
    /// * `cl` - Mutable closure reference bound in `.GlobalEnv`.
    /// * `bound_name` - Assigned `.GlobalEnv` binding symbol.
    /// * `epoch` - Current [`BaseGuardEpoch`].
    /// * `known_kernels` - Registered native kernel table `(KernelId, arity)`.
    fn try_upgrade_self_plan_with_kernels(
        &self,
        cl: &mut Rc<ClosureVal>,
        bound_name: &str,
        epoch: BaseGuardEpoch,
        known_kernels: &BTreeMap<String, (rook_rt_core::KernelId, u16)>,
    ) {
        let _ = (cl, bound_name, epoch, known_kernels);
    }

    /// Matches positional and named arguments strictly for an eligible fast-plan closure.
    ///
    /// # Arguments
    /// * `params` - Formal parameter specifications.
    /// * `supplied` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Ordered argument vector on exact match, or `None` when fallback matching is needed.
    fn match_strict_args(
        &self,
        params: &[FormalSpec],
        supplied: OwnedTaggedArgs,
    ) -> Option<Vec<RVal>> {
        let _ = (params, supplied);
        None
    }

    /// Returns `true` when `expr` can be evaluated eagerly without allocating a lazy `PromiseEntry`.
    ///
    /// # Arguments
    /// * `expr` - Raw unevaluated call argument expression.
    /// * `vm` - Active [`Vm`].
    /// * `caller_env` - Dynamic caller environment id.
    ///
    /// # Returns
    /// `true` when eager evaluation preserves observable R semantics.
    fn is_eager_safe_raw_arg(&self, expr: &RVal, vm: &Vm, caller_env: u32) -> bool {
        let _ = (expr, vm, caller_env);
        false
    }

    /// Evaluates a verified eager argument expression without environment allocation.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `expr` - Verified eager argument expression.
    /// * `caller_env` - Dynamic caller environment id.
    ///
    /// # Returns
    /// Evaluated [`RVal`].
    fn eval_verified_eager_arg(&self, vm: &Vm, expr: &RVal, caller_env: u32) -> RVal {
        let _ = (vm, caller_env);
        expr.clone()
    }

    /// Attempts pure call-argument pre-evaluation when `expr` is a side-effect-free primitive call.
    ///
    /// # Arguments
    /// * `expr` - Raw unevaluated call argument expression.
    /// * `vm` - Active [`Vm`].
    /// * `caller_env` - Dynamic caller environment id.
    ///
    /// # Returns
    /// `Some(RVal)` when pure pre-evaluation succeeds, else `None`.
    fn try_eval_pure_call_arg(&self, expr: &RVal, vm: &Vm, caller_env: u32) -> Option<RVal> {
        let _ = (expr, vm, caller_env);
        None
    }

    /// Returns `true` when `vm` can enter `plan` without slow-frame debugger/profiler hooks.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `plan` - Candidate [`CompiledClosurePlan`].
    /// * `enclosing_env` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// `true` when fast-plan execution is valid.
    fn can_enter_fast_plan(&self, vm: &Vm, plan: &CompiledClosurePlan, enclosing_env: u32) -> bool {
        let _ = (vm, plan, enclosing_env);
        false
    }

    /// Executes a [`CompiledClosurePlan`] on `vm`'s pooled [`crate::fast_ir::FastExecStack`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `req` - [`FastPlanExecReq`] activation descriptor.
    ///
    /// # Returns
    /// Closure [`FlowResult`].
    ///
    /// # Errors
    /// Propagates runtime evaluation or control-flow errors.
    fn exec_fast_plan(&self, vm: &mut Vm, req: FastPlanExecReq<'_>) -> FlowResult {
        let _ = (vm, req);
        Err(rt_err("rook-eval-fast port not installed").into())
    }

    /// Re-validates or recompiles `cl`'s [`CompiledClosurePlan`] at `vm.base_guard_epoch`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `cl` - Target closure handle.
    ///
    /// # Returns
    /// Validated `Some(Rc<CompiledClosurePlan>)` or `None`.
    fn resolve_or_recompile_fast_plan(
        &self,
        vm: &Vm,
        cl: &Rc<ClosureVal>,
    ) -> Option<Rc<CompiledClosurePlan>> {
        let _ = (vm, cl);
        None
    }

    /// Upgrades `cl.fast_plan` in place at `vm.base_guard_epoch`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `cl` - Mutable shared closure handle.
    ///
    /// # Returns
    /// Validated `Some(Rc<CompiledClosurePlan>)` or `None`.
    fn upgrade_closure_fast_plan_in_place(
        &self,
        vm: &Vm,
        cl: &mut Rc<ClosureVal>,
    ) -> Option<Rc<CompiledClosurePlan>> {
        let _ = (vm, cl);
        None
    }

    /// Pre-resolves captured free variables in `body` to generational [`EnvGenId`] handles.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `enclosing_env` - Defining lexical environment id.
    /// * `params` - Closure formal parameters.
    /// * `body` - Closure body expression.
    ///
    /// # Returns
    /// Ordered `(symbol_name, owning_env_gen)` pairs.
    fn resolve_lexical_upvalues(
        &self,
        vm: &Vm,
        enclosing_env: u32,
        params: &[FormalSpec],
        body: &RVal,
    ) -> Vec<(String, EnvGenId)> {
        let _ = (vm, enclosing_env, params, body);
        Vec::new()
    }

    /// Returns `true` if any symbol in `guarded_syms` is shadowed between `start_env` and `baseenv()`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `start_env` - Starting lexical environment id.
    /// * `guarded_syms` - Guarded primitive names referenced by a plan.
    ///
    /// # Returns
    /// `true` when at least one guarded symbol is shadowed.
    fn is_any_guarded_sym_shadowed(
        &self,
        vm: &Vm,
        start_env: u32,
        guarded_syms: &[String],
    ) -> bool {
        let _ = (vm, start_env, guarded_syms);
        false
    }

    /// Evaluates `base$field_name` along the fast-plan `$` path.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `base` - Receiver object.
    /// * `field_name` - Extracted field or method symbol.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Extracted [`FlowResult`].
    ///
    /// # Errors
    /// Propagates runtime `$` extraction or S3/RefClass dispatch errors.
    fn eval_fast_dollar(
        &self,
        vm: &mut Vm,
        base: RVal,
        field_name: &str,
        env_id: u32,
    ) -> FlowResult {
        let _ = (vm, base, field_name, env_id);
        Err(rt_err("rook-eval-fast port not installed").into())
    }
}

/// Hexagonal port implemented by `rook-eval-data` (`dataframe`, `relational`, `temporal`, `string`, `regex`).
pub trait EvalDataPort: Send + Sync {
    /// Returns `true` if `name` is a builtin owned by `rook-eval-data`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin name.
    ///
    /// # Returns
    /// `true` when handled by `rook-eval-data`.
    fn is_data_builtin(&self, name: &str) -> bool {
        let _ = name;
        false
    }

    /// Evaluates a `rook-eval-data` builtin.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Builtin [`FlowResult`].
    ///
    /// # Errors
    /// Propagates runtime errors.
    fn eval_data_builtin(
        &self,
        vm: &mut Vm,
        name: &str,
        args: OwnedTaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        let _ = (vm, args, env_id);
        Err(rt_err(format!("data builtin '{name}' unavailable")).into())
    }

    /// Evaluates NSE `with`, `within`, `subset`, or `transform`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - NSE helper name.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `caller_env` - Caller environment id.
    ///
    /// # Returns
    /// NSE evaluation [`FlowResult`].
    ///
    /// # Errors
    /// Propagates runtime errors.
    fn eval_dataframe_nse_special(
        &self,
        vm: &mut Vm,
        name: &str,
        raw_args: &TaggedArgs,
        caller_env: u32,
    ) -> FlowResult {
        let _ = (vm, raw_args, caller_env);
        Err(rt_err(format!("data NSE '{name}' unavailable")).into())
    }

    /// Evaluates NSE `system.time(expr, gcFirst = TRUE)`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `"proc_time"` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates runtime errors.
    fn eval_system_time_special(
        &self,
        vm: &mut Vm,
        raw_args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        let _ = (vm, raw_args, env_id);
        Err(rt_err("system.time unavailable").into())
    }

    /// Populates a transient child environment masking `data_val` columns/list bindings.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `data_val` - Data frame or list mask source.
    /// * `parent_env` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// Newly allocated child environment id.
    fn populate_data_mask_env(&self, vm: &mut Vm, data_val: &RVal, parent_env: u32) -> u32 {
        let _ = (vm, data_val);
        parent_env
    }

    /// Evaluates `cbind.data.frame`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Combined `data.frame` [`RVal`].
    ///
    /// # Errors
    /// Propagates row-length mismatch errors.
    fn cbind_data_frame(&self, vm: &Vm, args: &TaggedArgs) -> FlowResult<RVal> {
        let _ = (vm, args);
        Err(rt_err("cbind.data.frame unavailable").into())
    }

    /// Evaluates `rbind.data.frame`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Combined `data.frame` [`RVal`].
    ///
    /// # Errors
    /// Propagates column mismatch errors.
    fn rbind_data_frame(&self, vm: &Vm, args: &TaggedArgs) -> FlowResult<RVal> {
        let _ = (vm, args);
        Err(rt_err("rbind.data.frame unavailable").into())
    }

    /// Computes row-wise duplicate flags across a `data.frame`.
    ///
    /// # Arguments
    /// * `df` - Target `data.frame` [`RVal`].
    /// * `from_last` - Scan from last row to first when `true`.
    ///
    /// # Returns
    /// Per-row duplicate indicator booleans.
    fn duplicated_data_frame_flags(&self, df: &RVal, from_last: bool) -> Vec<bool> {
        let _ = (df, from_last);
        Vec::new()
    }

    /// Evaluates `[.data.frame`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Sliced `data.frame` or column [`RVal`].
    ///
    /// # Errors
    /// Propagates subscript bounds errors.
    fn subset_single_data_frame(&self, vm: &Vm, args: &TaggedArgs) -> FlowResult<RVal> {
        let _ = (vm, args);
        Err(rt_err("[.data.frame unavailable").into())
    }

    /// Performs zero-copy single-owner COW `$<-.data.frame` / `[[<-.data.frame` column replacement.
    ///
    /// # Arguments
    /// * `df` - Mutable `data.frame` [`RVal`].
    /// * `col_selector` - Column name or index [`RVal`].
    /// * `rhs` - Replacement column [`RVal`] (`NULL` deletes the column).
    /// * `cow_copies` - Session COW copy counter.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates row-length mismatch errors.
    fn assign_column_in_place(
        &self,
        df: &mut RVal,
        col_selector: &RVal,
        rhs: &RVal,
        cow_copies: &mut u64,
    ) -> RookResult<()> {
        let _ = (df, col_selector, rhs, cow_copies);
        Err(rt_err("$<-.data.frame unavailable"))
    }

    /// Performs zero-copy single-owner COW `[<-.data.frame` subassignment in place.
    ///
    /// # Arguments
    /// * `df` - Mutable `data.frame` [`RVal`].
    /// * `subs` - Evaluated subscript slice.
    /// * `rhs` - Replacement [`RVal`].
    /// * `cow_copies` - Session COW copy counter.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates subscript or replacement mismatch errors.
    fn subassign_single_data_frame_in_place(
        &self,
        df: &mut RVal,
        subs: &[RVal],
        rhs: &RVal,
        cow_copies: &mut u64,
    ) -> RookResult<()> {
        let _ = (df, subs, rhs, cow_copies);
        Err(rt_err("[<-.data.frame unavailable"))
    }

    /// Evaluates `as.POSIXct` (`want_lt = false`) or `as.POSIXlt` (`want_lt = true`).
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `want_lt` - `true` for `POSIXlt`, `false` for `POSIXct`.
    ///
    /// # Returns
    /// Converted `POSIXct` or `POSIXlt` [`RVal`].
    ///
    /// # Errors
    /// Propagates date/time parsing errors.
    fn eval_as_posix(&self, vm: &Vm, args: &TaggedArgs, want_lt: bool) -> FlowResult<RVal> {
        let _ = (vm, args, want_lt);
        Err(rt_err("as.POSIX* unavailable").into())
    }

    /// Formats a `"Date"` vector using ISO-8601 `%Y-%m-%d` for `as.character()`.
    ///
    /// # Arguments
    /// * `val` - Candidate `"Date"` [`RVal`].
    ///
    /// # Returns
    /// `Some(formatted_strings)` when `val` inherits `"Date"`, else `None`.
    fn format_date_vec_default(&self, val: &RVal) -> Option<Vec<Option<String>>> {
        let _ = val;
        None
    }

    /// Formats a `"POSIXct"` / `"POSIXlt"` vector using ISO-8601 for `as.character()`.
    ///
    /// # Arguments
    /// * `val` - Candidate `"POSIXt"` [`RVal`].
    ///
    /// # Returns
    /// `Some(formatted_strings)` when `val` inherits `"POSIXct"` or `"POSIXlt"`, else `None`.
    fn format_posixt_vec_default(&self, val: &RVal) -> Option<Vec<Option<String>>> {
        let _ = val;
        None
    }
}

/// Hexagonal port implemented by `rook-eval-io` (`conn_builtins`, `io_builtins`, `sys_rds_builtins`, `parallel`).
pub trait EvalIoPort: Send + Sync {
    /// Returns `true` if `name` is a builtin owned by `rook-eval-io`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin name.
    ///
    /// # Returns
    /// `true` when handled by `rook-eval-io`.
    fn is_io_builtin(&self, name: &str) -> bool {
        let _ = name;
        false
    }

    /// Evaluates a `rook-eval-io` builtin.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Builtin [`FlowResult`].
    ///
    /// # Errors
    /// Propagates connection, VFS, RDS, or parallel worker errors.
    fn eval_io_builtin(
        &self,
        vm: &mut Vm,
        name: &str,
        args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        let _ = (vm, args, env_id);
        Err(rt_err(format!("io builtin '{name}' unavailable")).into())
    }

    /// Evaluates NSE `capture.output(..., file = NULL, append = FALSE, type = "output", split = FALSE)`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Captured lines or `NULL` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates sink or evaluation errors.
    fn eval_capture_output_special(
        &self,
        vm: &mut Vm,
        raw_args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        let _ = (vm, raw_args, env_id);
        Err(rt_err("capture.output unavailable").into())
    }

    /// Evaluates NSE `save(..., list = character(), file = ...)`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Invisible `NULL` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates missing symbol or RDS write errors.
    fn eval_save_special(&self, vm: &mut Vm, raw_args: &TaggedArgs, env_id: u32) -> FlowResult {
        let _ = (vm, raw_args, env_id);
        Err(rt_err("save unavailable").into())
    }
}
