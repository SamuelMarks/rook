// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Thin hexagonal [`crate::ports::VmDomainPorts`] delegator methods on [`super::Vm`].

use super::{EnvGenId, S3ActiveContext, Vm};
use crate::fast_ir::CompiledClosurePlan;
use crate::ports::{FastPlanExecReq, S4DirectDispatchReq};
use crate::value::{ClosureVal, EvalOutput, FlowResult, FormalSpec, LangCall, RVal};
use rook_error::RookResult;
use std::rc::Rc;

impl Vm {
    /// Returns `true` when `self` can enter `plan` without slow-frame debugger/profiler hooks.
    ///
    /// # Arguments
    /// * `plan` - Candidate [`CompiledClosurePlan`].
    /// * `enclosing_env` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// `true` when fast-plan execution is valid.
    #[must_use]
    pub fn can_enter_fast_plan(&self, plan: &CompiledClosurePlan, enclosing_env: u32) -> bool {
        self.domain_ports
            .fast
            .can_enter_fast_plan(self, plan, enclosing_env)
    }

    /// Executes a [`CompiledClosurePlan`] via `self.domain_ports.fast`.
    ///
    /// # Arguments
    /// * `cl` - Target closure handle.
    /// * `plan` - Validated bytecode plan.
    /// * `matched_args` - Matched positional argument values.
    /// * `caller_env` - Dynamic caller environment id.
    /// * `s3_ctx` - Optional S3 `NextMethod` dispatch context.
    ///
    /// # Returns
    /// Closure [`FlowResult`].
    ///
    /// # Errors
    /// Propagates evaluation or control-flow errors.
    pub fn exec_fast_plan(
        &mut self,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        matched_args: Vec<RVal>,
        caller_env: u32,
        s3_ctx: Option<&S3ActiveContext>,
    ) -> FlowResult {
        let fast = self.domain_ports.fast;
        fast.exec_fast_plan(
            self,
            FastPlanExecReq {
                cl,
                plan,
                matched_args,
                caller_env,
                s3_ctx,
            },
        )
    }

    /// Upgrades `cl.fast_plan` in place at `self.base_guard_epoch`.
    ///
    /// # Arguments
    /// * `cl` - Mutable shared closure handle.
    ///
    /// # Returns
    /// Validated `Some(Rc<CompiledClosurePlan>)` or `None`.
    #[must_use]
    pub fn upgrade_closure_fast_plan_in_place(
        &self,
        cl: &mut Rc<ClosureVal>,
    ) -> Option<Rc<CompiledClosurePlan>> {
        self.domain_ports
            .fast
            .upgrade_closure_fast_plan_in_place(self, cl)
    }

    /// Re-validates or recompiles `cl`'s [`CompiledClosurePlan`] at `self.base_guard_epoch`.
    ///
    /// # Arguments
    /// * `cl` - Target closure handle.
    ///
    /// # Returns
    /// Validated `Some(Rc<CompiledClosurePlan>)` or `None`.
    #[must_use]
    pub fn resolve_or_recompile_fast_plan(
        &self,
        cl: &Rc<ClosureVal>,
    ) -> Option<Rc<CompiledClosurePlan>> {
        self.domain_ports
            .fast
            .resolve_or_recompile_fast_plan(self, cl)
    }

    /// Pre-resolves captured free variables in `body` to generational [`EnvGenId`] handles.
    ///
    /// # Arguments
    /// * `enclosing_env` - Defining lexical environment id.
    /// * `params` - Closure formal parameters.
    /// * `body` - Closure body expression.
    ///
    /// # Returns
    /// Ordered `(symbol_name, owning_env_gen)` pairs.
    #[must_use]
    pub fn resolve_lexical_upvalues(
        &self,
        enclosing_env: u32,
        params: &[FormalSpec],
        body: &RVal,
    ) -> Vec<(String, EnvGenId)> {
        self.domain_ports
            .fast
            .resolve_lexical_upvalues(self, enclosing_env, params, body)
    }

    /// Returns `true` if any symbol in `guarded_syms` is shadowed between `start_env` and `baseenv()`.
    ///
    /// # Arguments
    /// * `start_env` - Starting lexical environment id.
    /// * `guarded_syms` - Guarded primitive names referenced by a plan.
    ///
    /// # Returns
    /// `true` when at least one guarded symbol is shadowed.
    #[must_use]
    pub fn is_any_guarded_sym_shadowed(&self, start_env: u32, guarded_syms: &[String]) -> bool {
        self.domain_ports
            .fast
            .is_any_guarded_sym_shadowed(self, start_env, guarded_syms)
    }

    /// Evaluates a verified eager argument expression without environment allocation.
    ///
    /// # Arguments
    /// * `expr` - Verified eager argument expression.
    /// * `caller_env` - Dynamic caller environment id.
    ///
    /// # Returns
    /// Evaluated [`RVal`].
    #[must_use]
    pub fn eval_verified_eager_arg(&self, expr: &RVal, caller_env: u32) -> RVal {
        self.domain_ports
            .fast
            .eval_verified_eager_arg(self, expr, caller_env)
    }

    /// Evaluates `base$field_name` along the fast-plan `$` path.
    ///
    /// # Arguments
    /// * `base` - Receiver object.
    /// * `field_name` - Extracted field or method symbol.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Extracted [`FlowResult`].
    ///
    /// # Errors
    /// Propagates `$` extraction or S3/RefClass dispatch errors.
    pub fn eval_fast_dollar(&mut self, base: RVal, field_name: &str, env_id: u32) -> FlowResult {
        let fast = self.domain_ports.fast;
        fast.eval_fast_dollar(self, base, field_name, env_id)
    }

    /// Evaluates NSE `with`, `within`, `subset`, or `transform`.
    ///
    /// # Arguments
    /// * `name` - NSE helper name.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `caller_env` - Caller environment id.
    ///
    /// # Returns
    /// NSE evaluation [`FlowResult`].
    ///
    /// # Errors
    /// Propagates evaluation errors.
    pub fn eval_dataframe_nse_special(
        &mut self,
        name: &str,
        raw_args: &[(Option<String>, RVal)],
        caller_env: u32,
    ) -> FlowResult {
        let data = self.domain_ports.data;
        data.eval_dataframe_nse_special(self, name, raw_args, caller_env)
    }

    /// Evaluates NSE `system.time(expr, gcFirst = TRUE)`.
    ///
    /// # Arguments
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `"proc_time"` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates evaluation errors.
    pub fn eval_system_time_special(
        &mut self,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let data = self.domain_ports.data;
        data.eval_system_time_special(self, raw_args, env_id)
    }

    /// Populates a transient child environment masking `data_val` columns/list bindings.
    ///
    /// # Arguments
    /// * `data_val` - Data frame or list mask source.
    /// * `parent_env` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// Newly allocated child environment id.
    pub fn populate_data_mask_env(&mut self, data_val: &RVal, parent_env: u32) -> u32 {
        let data = self.domain_ports.data;
        data.populate_data_mask_env(self, data_val, parent_env)
    }

    /// Evaluates NSE `capture.output(...)`.
    ///
    /// # Arguments
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Captured lines or `NULL` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates sink or evaluation errors.
    pub fn eval_capture_output_special(
        &mut self,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let io = self.domain_ports.io;
        io.eval_capture_output_special(self, raw_args, env_id)
    }

    /// Evaluates NSE `save(..., list = character(), file = ...)`.
    ///
    /// # Arguments
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Invisible `NULL` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates missing symbol or RDS write errors.
    pub fn eval_save_special(
        &mut self,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let io = self.domain_ports.io;
        io.eval_save_special(self, raw_args, env_id)
    }

    /// Initializes `.BaseNamespaceEnv` and attaches the default R 4.6 standard search path.
    pub fn init_default_namespaces(&mut self) {
        let pkg = self.domain_ports.pkg;
        pkg.init_default_namespaces(self);
    }

    /// Hydrates lazy bindings for an attached standard package environment when first inspected.
    ///
    /// # Arguments
    /// * `env_id` - Candidate environment id.
    pub fn ensure_attached_std_hydrated(&mut self, env_id: u32) {
        let pkg = self.domain_ports.pkg;
        pkg.ensure_attached_std_hydrated(self, env_id);
    }

    /// Resolves an environment, search-path position integer, or `"package:..."` name to an `env_id`.
    ///
    /// # Arguments
    /// * `spec` - Environment or search position [`RVal`].
    ///
    /// # Returns
    /// Resolved environment arena id.
    ///
    /// # Errors
    /// Propagates invalid `pos` / `envir` argument errors.
    pub fn resolve_env_or_search_arg(&self, spec: &RVal) -> FlowResult<u32> {
        self.domain_ports.pkg.resolve_env_or_search_arg(self, spec)
    }

    /// Verifies that `env_id` (and `sym_hint` within it) is not sealed or locked.
    ///
    /// # Arguments
    /// * `env_id` - Target environment id.
    /// * `sym_hint` - Binding symbol being modified.
    ///
    /// # Returns
    /// `Ok(())` when mutable.
    ///
    /// # Errors
    /// Returns `E1404` or locked-environment/binding errors.
    pub fn check_env_mutable(&self, env_id: u32, sym_hint: &str) -> RookResult<()> {
        self.domain_ports
            .pkg
            .check_env_mutable(self, env_id, sym_hint)
    }

    /// Evaluates `pkg::sym` (`is_triple = false`) or `pkg:::sym` (`is_triple = true`).
    ///
    /// # Arguments
    /// * `is_triple` - `true` for internal `:::`, `false` for exported `::`.
    /// * `args` - Raw `(optional_tag, RVal)` package and symbol operands.
    ///
    /// # Returns
    /// Resolved namespace binding [`FlowResult`].
    ///
    /// # Errors
    /// Propagates missing package or unexported symbol errors.
    pub fn eval_namespace_access(
        &mut self,
        is_triple: bool,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        pkg.eval_namespace_access(self, is_triple, args)
    }

    /// Evaluates NSE `library`, `require`, `use`, `data`, `detach`, or `stopifnot`.
    ///
    /// # Arguments
    /// * `op` - NSE package call name.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Call [`FlowResult`].
    ///
    /// # Errors
    /// Propagates package load or assertion errors.
    pub fn eval_nse_package_call(
        &mut self,
        op: &str,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        pkg.eval_nse_package_call(self, op, raw_args, env_id)
    }

    /// Resolves the target environment for `<<-` or `exists(..., inherits = TRUE)` respecting `search()`.
    ///
    /// # Arguments
    /// * `start_env` - Starting parent environment id.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// Owning mutable environment id (falling back to `.GlobalEnv`).
    #[must_use]
    pub fn find_binding_env_for_super_or_inherits(&self, start_env: u32, name: &str) -> u32 {
        self.domain_ports
            .pkg
            .find_binding_env_for_super_or_inherits(self, start_env, name)
    }

    /// Evaluates `?topic` or `??topic` special operator forms.
    ///
    /// # Arguments
    /// * `lc` - Lowered `?` or `??` [`LangCall`].
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Rendered help [`FlowResult`].
    ///
    /// # Errors
    /// Propagates help lookup errors.
    pub fn eval_question_help_special(&mut self, lc: &LangCall, env_id: u32) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        pkg.eval_question_help_special(self, lc, env_id)
    }

    /// Evaluates `is.na(x) <- value`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Updated object [`FlowResult`].
    ///
    /// # Errors
    /// Propagates S3/S4 or subassignment errors.
    pub fn eval_is_na_assign(
        &mut self,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        pkg.eval_is_na_assign(self, args, env_id)
    }

    /// Evaluates `length(x) <- value`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Resized vector [`FlowResult`].
    ///
    /// # Errors
    /// Propagates S3/S4 or negative-length errors.
    pub fn eval_length_assign(
        &mut self,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        pkg.eval_length_assign(self, args, env_id)
    }

    /// Evaluates `xtfrm` / `xtfrm.default`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Numeric rank-order proxy [`FlowResult`].
    ///
    /// # Errors
    /// Propagates S3/S4 or unorderable type errors.
    pub fn eval_xtfrm_default(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        pkg.eval_xtfrm_default(self, args, env_id)
    }

    /// Attempts S4 and S3 internal generic dispatch for primitive functions.
    ///
    /// # Arguments
    /// * `name` - Primitive generic name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched to an S4/S3 method, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates method execution errors.
    pub fn try_dispatch_internal_generic(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        let pkg = self.domain_ports.pkg;
        pkg.try_dispatch_internal_generic(self, name, args, env_id)
    }

    /// Attempts direct S4 method dispatch across evaluated receiver arguments.
    ///
    /// # Arguments
    /// * `generic_name` - S4 generic function name.
    /// * `dispatch_args` - Evaluated positional dispatch receiver values.
    /// * `forwarded_args` - Complete `(optional_tag, RVal)` argument list.
    /// * `fallback_fn` - Optional default/primitive fallback callable.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if an S4 method matched, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates S4 method execution errors.
    pub fn try_dispatch_s4_direct(
        &mut self,
        generic_name: &str,
        dispatch_args: &[RVal],
        forwarded_args: Vec<(Option<String>, RVal)>,
        fallback_fn: Option<RVal>,
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        let pkg = self.domain_ports.pkg;
        pkg.try_dispatch_s4_direct(
            self,
            S4DirectDispatchReq {
                generic_name,
                dispatch_args,
                forwarded_args,
                fallback_fn,
                env_id,
            },
        )
    }

    /// Attempts S4 and S3 group generic dispatch (`Ops`, `Math`, `Summary`, `Complex`).
    ///
    /// # Arguments
    /// * `name` - Specific operator or math function name.
    /// * `s3_group` - Enclosing S3 group name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates method execution errors.
    pub fn try_oop_group_dispatch(
        &mut self,
        name: &str,
        s3_group: &'static str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        let pkg = self.domain_ports.pkg;
        pkg.try_oop_group_dispatch(self, name, s3_group, args, env_id)
    }

    /// Attempts S4 and S3 dispatch for unary `+`, `-`, or `!`.
    ///
    /// # Arguments
    /// * `op_s` - Unary operator spelling (`"+"`, `"-"`, `"!"`).
    /// * `arg` - Evaluated operand [`RVal`].
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates method execution errors.
    pub fn try_oop_unary_op(
        &mut self,
        op_s: &str,
        arg: &RVal,
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        let pkg = self.domain_ports.pkg;
        pkg.try_oop_unary_op(self, op_s, arg, env_id)
    }

    /// Attempts S4 `cbind2`/`rbind2` and S3 `cbind.*`/`rbind.*` dispatch.
    ///
    /// # Arguments
    /// * `name` - `"cbind"` or `"rbind"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates method execution errors.
    pub fn try_dispatch_cbind_rbind(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        let pkg = self.domain_ports.pkg;
        pkg.try_dispatch_cbind_rbind(self, name, args, env_id)
    }

    /// Evaluates `inst$field_name` on a `ReferenceClass` S4 object.
    ///
    /// # Arguments
    /// * `inst` - Receiver S4 object.
    /// * `field_name` - Field or method identifier.
    ///
    /// # Returns
    /// Field value or bound method closure [`FlowResult`].
    ///
    /// # Errors
    /// Propagates unknown field/method errors.
    pub fn eval_ref_class_dollar(&mut self, inst: &RVal, field_name: &str) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        pkg.eval_ref_class_dollar(self, inst, field_name)
    }

    /// Evaluates `inst$field_name <- rhs_val` on a `ReferenceClass` S4 object.
    ///
    /// # Arguments
    /// * `inst` - Receiver S4 object.
    /// * `field_name` - Target field name.
    /// * `rhs_val` - Replacement [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates locked-field or type-mismatch errors.
    pub fn assign_ref_class_field(
        &mut self,
        inst: &RVal,
        field_name: &str,
        rhs_val: RVal,
    ) -> FlowResult<()> {
        let pkg = self.domain_ports.pkg;
        pkg.assign_ref_class_field(self, inst, field_name, rhs_val)
    }

    /// Returns `true` if an S4 method exists for `generic_name` matching `recv`.
    ///
    /// # Arguments
    /// * `generic_name` - S4 generic name.
    /// * `recv` - Primary receiver [`RVal`].
    ///
    /// # Returns
    /// `true` when an applicable S4 method is registered.
    #[must_use]
    pub fn has_s4_method_for_receiver(&self, generic_name: &str, recv: &RVal) -> bool {
        self.domain_ports
            .pkg
            .has_s4_method_for_receiver(self, generic_name, recv)
    }

    /// Instantiates a registered `ReferenceClass` (`$new(...)`).
    ///
    /// # Arguments
    /// * `cname` - Registered `ReferenceClass` name.
    /// * `init_args` - Evaluated initializer arguments.
    /// * `caller_env` - Caller environment id.
    ///
    /// # Returns
    /// Instantiated S4 reference object [`RVal`].
    ///
    /// # Errors
    /// Propagates unregistered class or field validation errors.
    pub fn instantiate_ref_class(
        &mut self,
        cname: &str,
        init_args: Vec<(Option<String>, RVal)>,
        caller_env: u32,
    ) -> FlowResult<RVal> {
        let pkg = self.domain_ports.pkg;
        pkg.instantiate_ref_class(self, cname, init_args, caller_env)
    }

    /// Runs `validObject(obj, test = test_only, complete = complete)` against S4 validity hooks.
    ///
    /// # Arguments
    /// * `obj` - Candidate S4 object.
    /// * `test_only` - Return diagnostic string instead of raising error when `true`.
    /// * `complete` - Check inherited superclasses and slots recursively when `true`.
    /// * `env_id` - Evaluation environment id.
    ///
    /// # Returns
    /// `TRUE` (or diagnostic string when `test_only`) [`RVal`].
    ///
    /// # Errors
    /// Propagates S4 validity failure errors when `!test_only`.
    pub fn run_valid_object(
        &mut self,
        obj: &RVal,
        test_only: bool,
        complete: bool,
        env_id: u32,
    ) -> FlowResult<RVal> {
        let pkg = self.domain_ports.pkg;
        pkg.run_valid_object(self, obj, test_only, complete, env_id)
    }

    /// Evaluates NSE `curve(expr, from, to, ...)`.
    ///
    /// # Arguments
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Invisible `list(x, y)` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates expression evaluation or plotting errors.
    pub fn eval_curve_nse_special(
        &mut self,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let graphics = self.domain_ports.graphics;
        graphics.eval_curve_nse_special(self, raw_args, env_id)
    }

    /// Drains the latest binary `RKCV\x01` `Canvas2D` stream produced by `wasmCanvasDevice()`.
    ///
    /// # Returns
    /// Encoded `RKCV\x01` binary scene bytes.
    pub fn take_wasm_canvas_stream(&mut self) -> Vec<u8> {
        let graphics = self.domain_ports.graphics;
        graphics.take_wasm_canvas_stream(self)
    }
}
