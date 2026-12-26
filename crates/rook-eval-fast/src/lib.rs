// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Epoch-guarded register-bytecode compiler, unboxed scalar SROA engine, and `.rookb` bundle codec.

/// Deterministic binary codec (`ROOKAOT\x02` / `ROOKAOT\x01`) for standalone `.rookb` bundles.
///
pub mod bundle;

/// Deduplicated string-pool, varint, and `CompiledClosurePlan` bytecode serializer for `ROOKAOT\x02`.
///
pub mod bundle_plan;

/// Epoch-guarded register bytecode closure plans, PIC dispatch, and indexed frame execution.
///
pub mod fast_plan;

/// Unboxed scalar (`f64`/`i32`) register inference, small-vector SROA, and scalar self-recursion.
///
pub mod fast_scalar;

pub use bundle::{
    AotBundle, BUNDLE_MAGIC, BUNDLE_MAGIC_V1, BUNDLE_MAGIC_V2, OptLevelTag,
    precompile_bundle_closures,
};

use rook_eval_core::fast_ir::{BaseGuardEpoch, ClosurePurityTier, CompiledClosurePlan};
use rook_eval_core::ports::{ClosureCompileReq, EvalFastPort, FastPlanExecReq, OwnedTaggedArgs};
use rook_eval_core::value::{ClosureVal, FlowResult, FormalSpec, RVal};
use rook_eval_core::vm::{EnvGenId, Vm};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Hexagonal domain adapter wiring `rook-eval-fast` into [`rook_eval_core::ports::VmDomainPorts`].
#[derive(Debug, Clone, Copy, Default)]
pub struct FastDomainAdapter;

impl EvalFastPort for FastDomainAdapter {
    /// Classifies whether `(params, body)` is eligible for register-bytecode execution.
    ///
    /// # Arguments
    /// * `params` - Formal parameter specifications.
    /// * `body` - Lowered homoiconic body expression.
    ///
    /// # Returns
    /// Inferred [`ClosurePurityTier`].
    fn classify_closure_purity(&self, params: &[FormalSpec], body: &RVal) -> ClosurePurityTier {
        fast_plan::classify_closure_purity(params, body)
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
        fast_plan::compile_closure_plan_for_env(
            req.params,
            req.body,
            req.epoch,
            req.enclosing_env,
            req.upvalue_envs,
        )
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
        fast_plan::try_upgrade_self_plan_with_kernels(cl, bound_name, epoch, known_kernels);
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
        fast_plan::match_strict_args(params, supplied)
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
        fast_plan::is_eager_safe_raw_arg(expr, vm, caller_env)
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
        fast_plan::eval_verified_eager_arg(vm, expr, caller_env)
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
        fast_plan::try_eval_pure_call_arg(expr, vm, caller_env)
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
        fast_plan::can_enter_fast_plan(vm, plan, enclosing_env)
    }

    /// Executes a [`CompiledClosurePlan`] on `vm`'s pooled `FastExecStack`.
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
        fast_plan::exec_fast_plan(vm, req)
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
        fast_plan::resolve_or_recompile_fast_plan(vm, cl)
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
        fast_plan::upgrade_closure_fast_plan_in_place(vm, cl)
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
        fast_plan::resolve_lexical_upvalues(vm, enclosing_env, params, body)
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
        fast_plan::is_any_guarded_sym_shadowed(vm, start_env, guarded_syms)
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
        fast_plan::eval_fast_dollar(vm, base, field_name, env_id)
    }
}
