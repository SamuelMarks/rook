// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Raw/evaluated call invocation, fast-plan entry vs lazy promises, and NSE builtin routing.

use super::{
    CallFrame, PromiseStatus, S3ActiveContext, Vm,
    call_matching::{SuppliedActual, match_closure_actuals},
};
use crate::coerce::to_chr_vec;
use crate::core_types::opt_str_arg;
use crate::fast_ir::ClosurePurityTier;
use crate::value::{
    ClosureVal, EvalFlow, FlowResult, LangCall, RVal, TailCallTarget, ValidatedTailCall, rt_err,
};
use rook_error::RookError;
use std::rc::Rc;

impl Vm {
    /// Dispatches non-standard evaluation (NSE) stdlib builtins outside `eval_call`'s hot stack frame.
    ///
    /// # Arguments
    /// * `op` - Callee symbol name.
    /// * `lc` - Full [`LangCall`] payload.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Some(FlowResult)` when `op` matched an unshadowed NSE builtin, otherwise `None`.
    #[inline(never)]
    pub(super) fn try_eval_nse_named_builtin_call(
        &mut self,
        op: &str,
        lc: &LangCall,
        env_id: u32,
    ) -> Option<FlowResult> {
        if matches!(op, "help" | "example" | "trace" | "untrace")
            && self.is_unshadowed_builtin(env_id, op)
        {
            return Some(self.eval_nse_help_or_trace(op, &lc.args, env_id));
        }
        if matches!(op, "library" | "require" | "detach") && self.is_unshadowed_builtin(env_id, op)
        {
            return Some(self.eval_nse_package_call(op, &lc.args, env_id));
        }
        if matches!(op, "with" | "within" | "subset" | "transform")
            && self.is_unshadowed_builtin(env_id, op)
        {
            return Some(self.eval_dataframe_nse_special(op, &lc.args, env_id));
        }
        if op == "curve" && self.is_unshadowed_builtin(env_id, "curve") {
            return Some(self.eval_curve_nse_special(&lc.args, env_id));
        }
        if matches!(
            op,
            "xtabs"
                | "aggregate"
                | "lm"
                | "glm"
                | "model.frame"
                | "t.test"
                | "wilcox.test"
                | "var.test"
        ) && lc
            .args
            .iter()
            .any(|(t, _)| matches!(t.as_deref(), Some("subset" | "weights" | "offset")))
            && self.is_unshadowed_builtin(env_id, op)
        {
            return Some(self.eval_nse_data_masked_model_call(op, &lc.args, env_id));
        }
        if matches!(
            op,
            "gaussian"
                | "binomial"
                | "poisson"
                | "Gamma"
                | "quasi"
                | "quasibinomial"
                | "quasipoisson"
        ) && lc
            .args
            .iter()
            .any(|(_, a)| matches!(a, RVal::Symbol(s) if is_glm_link_symbol(s)))
            && self.is_unshadowed_builtin(env_id, op)
        {
            return Some(self.eval_nse_glm_family_call(op, &lc.args, env_id));
        }
        if op == "system.time" && self.is_unshadowed_builtin(env_id, "system.time") {
            return Some(self.eval_system_time_special(&lc.args, env_id));
        }
        if op == "capture.output" && self.is_unshadowed_builtin(env_id, "capture.output") {
            return Some(self.eval_capture_output_special(&lc.args, env_id));
        }
        if op == "save" && self.is_unshadowed_builtin(env_id, "save") {
            return Some(self.eval_save_special(&lc.args, env_id));
        }
        if op == "textConnection"
            && let Some((first_tag, RVal::Symbol(sym_name))) = lc.args.first()
            && first_tag.as_deref().is_none_or(|t| t == "object")
            && self.is_unshadowed_builtin(env_id, "textConnection")
        {
            return Some(self.eval_nse_text_connection_call(sym_name, &lc.args, env_id));
        }
        None
    }

    /// Returns `true` when `op` currently resolves to `RVal::Builtin(op)` in `env_id`.
    ///
    /// # Arguments
    /// * `env_id` - Active lexical environment id.
    /// * `op` - Builtin symbol name.
    ///
    /// # Returns
    /// `true` iff `op` is not shadowed by a user closure.
    fn is_unshadowed_builtin(&mut self, env_id: u32, op: &str) -> bool {
        self.lookup_var(env_id, op, true)
            .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == op))
    }

    /// Evaluates NSE `help`, `example`, `trace`, or `untrace` preserving bare topic/function symbols.
    ///
    /// # Arguments
    /// * `op` - `"help"`, `"example"`, `"trace"`, or `"untrace"`.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Builtin [`FlowResult`].
    ///
    /// # Errors
    /// Propagates argument evaluation or builtin errors.
    fn eval_nse_help_or_trace(
        &mut self,
        op: &str,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut eval_args = Vec::with_capacity(raw_args.len());
        if matches!(op, "help" | "example") {
            let mut char_only = false;
            for (tag, expr) in raw_args {
                if tag.as_deref() == Some("character.only") {
                    let cv = self.eval_expr(expr, env_id)?.value;
                    char_only = self.eval_scalar_cond(&cv)?;
                }
            }
            for (idx, (tag, expr)) in raw_args.iter().enumerate() {
                let is_topic_slot = idx == 0 && tag.as_deref().is_none_or(|t| t == "topic");
                if is_topic_slot
                    && !char_only
                    && let RVal::Symbol(sym) = expr
                {
                    eval_args.push((tag.clone(), RVal::scalar_str(sym.clone())));
                } else if matches!(expr, RVal::MissingArg) {
                    eval_args.push((tag.clone(), RVal::MissingArg));
                } else {
                    eval_args.push((tag.clone(), self.eval_expr(expr, env_id)?.value));
                }
            }
            let pkg = self.domain_ports.pkg;
            return pkg.eval_pkg_builtin(self, op, eval_args, env_id);
        }

        for (idx, (tag, expr)) in raw_args.iter().enumerate() {
            let is_what_slot = idx == 0 && tag.as_deref().is_none_or(|t| t == "what");
            if is_what_slot && let RVal::Symbol(sym) = expr {
                let resolved = match self.lookup_var(env_id, sym, false) {
                    Ok(v) if v.typeof_str() == "character" => v,
                    _ => RVal::scalar_str(sym.clone()),
                };
                eval_args.push((tag.clone(), resolved));
            } else if matches!(expr, RVal::MissingArg) {
                eval_args.push((tag.clone(), RVal::MissingArg));
            } else {
                eval_args.push((tag.clone(), self.eval_expr(expr, env_id)?.value));
            }
        }
        self.eval_debugger_builtin(op, &eval_args, env_id)
    }

    /// Evaluates model-fitting builtins with `subset`/`weights`/`offset` masked against `data`.
    ///
    /// # Arguments
    /// * `op` - Model builtin name (`"lm"`, `"glm"`, `"xtabs"`, etc.).
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Model builtin [`FlowResult`].
    ///
    /// # Errors
    /// Propagates data-masked expression or model errors.
    fn eval_nse_data_masked_model_call(
        &mut self,
        op: &str,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut eval_args = Vec::with_capacity(raw_args.len());
        for (t, a_expr) in raw_args {
            if !matches!(t.as_deref(), Some("subset" | "weights" | "offset")) {
                eval_args.push((t.clone(), self.eval_expr(a_expr, env_id)?.value));
            }
        }
        let data_pos = if op == "glm" { 2 } else { 1 };
        let data_val = Self::arg_by_tag_or_pos(&eval_args, "data", data_pos);
        let mask_env = data_val.map_or(env_id, |dv| self.populate_data_mask_env(dv, env_id));
        for (t, a_expr) in raw_args {
            if matches!(t.as_deref(), Some("subset" | "weights" | "offset")) {
                let masked_v = self.eval_expr(a_expr, mask_env)?.value;
                eval_args.push((t.clone(), masked_v));
            }
        }
        self.call_builtin_ext(op, eval_args, env_id)
    }

    /// Evaluates GLM family constructors accepting bare link symbols (`binomial(logit)`).
    ///
    /// # Arguments
    /// * `op` - GLM family constructor name.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Family object [`FlowResult`].
    ///
    /// # Errors
    /// Propagates argument or family validation errors.
    fn eval_nse_glm_family_call(
        &mut self,
        op: &str,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut eval_args = Vec::with_capacity(raw_args.len());
        for (t, a_expr) in raw_args {
            let val = match a_expr {
                RVal::Symbol(s) if is_glm_link_symbol(s) => RVal::scalar_str(s.clone()),
                RVal::Null
                | RVal::MissingArg
                | RVal::Symbol(_)
                | RVal::Atomic(_)
                | RVal::CompactSeq(..)
                | RVal::AltRep(_)
                | RVal::List(_)
                | RVal::Call(_)
                | RVal::Closure(_)
                | RVal::Builtin(_)
                | RVal::Env(_)
                | RVal::S4(_)
                | RVal::ExternalPtr(_)
                | RVal::WeakRef(_) => self.eval_expr(a_expr, env_id)?.value,
            };
            eval_args.push((t.clone(), val));
        }
        self.call_builtin_ext(op, eval_args, env_id)
    }

    /// Evaluates `textConnection(sym, open = "w")` quoting output variable symbols in write/append mode.
    ///
    /// # Arguments
    /// * `sym_name` - First argument symbol name.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Connection [`FlowResult`].
    ///
    /// # Errors
    /// Propagates mode or connection errors.
    fn eval_nse_text_connection_call(
        &mut self,
        sym_name: &str,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut rest_eval = Vec::with_capacity(raw_args.len());
        for (idx, (tag, expr)) in raw_args.iter().enumerate() {
            if idx == 0 {
                rest_eval.push((None, RVal::Null));
            } else {
                rest_eval.push((tag.clone(), self.eval_expr(expr, env_id)?.value));
            }
        }
        let open_mode = opt_str_arg(&rest_eval, "open", 1, "r")?;
        let first_val = if open_mode.starts_with('w') || open_mode.starts_with('a') {
            RVal::scalar_str(sym_name.to_owned())
        } else {
            self.eval_expr(&RVal::Symbol(sym_name.to_owned()), env_id)?
                .value
        };
        let _ = rest_eval.first_mut().map(|slot0| slot0.1 = first_val);
        let io = self.domain_ports.io;
        io.eval_io_builtin(self, "textConnection", &rest_eval, env_id)
    }

    /// Expands `...` in raw unevaluated call arguments, invoking either a [`ClosureVal`] or [`RVal::Builtin`].
    ///
    /// # Arguments
    /// * `callee` - Resolved callable (`Closure` or `Builtin`).
    /// * `raw_args` - Unevaluated `(optional_tag, arg_expr)` pairs at the call site.
    /// * `full_call` - Original call [`RVal`] for `sys.call()`.
    /// * `caller_env` - Caller lexical environment id.
    ///
    /// # Returns
    /// [`FlowResult`].
    ///
    /// # Errors
    /// Propagates non-function, argument-matching, or body evaluation errors.
    pub fn invoke_raw_call(
        &mut self,
        callee: &RVal,
        raw_args: &[(Option<String>, RVal)],
        full_call: &RVal,
        caller_env: u32,
    ) -> FlowResult {
        if let RVal::Closure(cl) = callee {
            return self.invoke_closure_raw(cl, raw_args, full_call, caller_env, None);
        }
        if let RVal::Builtin(bname) = callee {
            if bname == "UseMethod" {
                let g_val = raw_args
                    .first()
                    .ok_or_else(|| rt_err("there must be a 'generic' argument"))?;
                let gen_s = to_chr_vec(&self.eval_expr(&g_val.1, caller_env)?.value)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default();
                let explicit_obj = if let Some((_, o_expr)) = raw_args.get(1) {
                    Some(self.eval_expr(o_expr, caller_env)?.value)
                } else {
                    None
                };
                return self.dispatch_use_method(&gen_s, explicit_obj.as_ref(), caller_env);
            }
            if bname == "NextMethod" {
                let (gen_opt, skip) = match raw_args.first() {
                    Some((t, first_e)) if t.as_deref().is_none_or(|s| s == "generic") => {
                        let v = self.eval_expr(first_e, caller_env)?.value;
                        let g = if matches!(v, RVal::Null) {
                            None
                        } else {
                            to_chr_vec(&v)?.first().cloned().flatten()
                        };
                        (g, 1)
                    }
                    _ => (None, 0),
                };
                let mut overrides = Vec::new();
                for (t, e) in raw_args.iter().skip(skip) {
                    overrides.push((t.clone(), self.eval_expr(e, caller_env)?.value));
                }
                return self.dispatch_next_method(gen_opt, overrides, caller_env);
            }

            let mut eval_args: Vec<(Option<String>, RVal)> = Vec::with_capacity(raw_args.len());
            for (tag, expr) in raw_args {
                if tag.is_none() && matches!(expr, RVal::Symbol(s) if s == "...") {
                    eval_args.extend(self.expand_dots_values(caller_env)?);
                } else if matches!(expr, RVal::MissingArg) {
                    eval_args.push((tag.clone(), RVal::MissingArg));
                } else {
                    eval_args.push((tag.clone(), self.eval_expr(expr, caller_env)?.value));
                }
            }
            return self.call_builtin(bname, eval_args, caller_env);
        }
        Err(rt_err("attempt to apply non-function").into())
    }

    /// Invokes an already-evaluated callable (`do.call`, `lapply`, S3/S4 methods, condition handlers).
    ///
    /// # Arguments
    /// * `callee` - `Closure` or `Builtin`.
    /// * `eval_args` - Already-evaluated `(optional_tag, RVal)` pairs.
    /// * `caller_env` - Caller environment id.
    ///
    /// # Returns
    /// [`FlowResult`].
    ///
    /// # Errors
    /// Propagates invocation errors.
    pub fn invoke_evaluated_callable(
        &mut self,
        callee: RVal,
        eval_args: Vec<(Option<String>, RVal)>,
        caller_env: u32,
    ) -> FlowResult {
        self.invoke_callable_with_s3(callee, eval_args, caller_env, None)
    }

    /// Invokes a callable with already-evaluated arguments and optional [`S3ActiveContext`].
    ///
    /// # Arguments
    /// * `callee` - `Closure` or `Builtin`.
    /// * `eval_args` - Already-evaluated `(tag, RVal)` pairs.
    /// * `caller_env` - Caller environment id.
    /// * `s3_ctx` - Optional S3 metadata.
    ///
    /// # Returns
    /// [`FlowResult`].
    ///
    /// # Errors
    /// Propagates invocation errors.
    pub fn invoke_callable_with_s3(
        &mut self,
        callee: RVal,
        eval_args: Vec<(Option<String>, RVal)>,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        match callee {
            RVal::Builtin(bname) => self.call_builtin(&bname, eval_args, caller_env),
            RVal::Closure(cl) => {
                self.invoke_closure_pre_evaluated(&cl, eval_args, caller_env, s3_ctx)
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("attempt to apply non-function").into()),
        }
    }

    /// Evaluates a closure call from raw AST arguments, entering `exec_fast_plan` when eligible
    /// or wrapping arguments into lazy promises for 3-pass R argument matching.
    ///
    /// # Arguments
    /// * `cl` - Target [`ClosureVal`].
    /// * `raw_args` - Raw `(tag, expr)` call arguments.
    /// * `full_call` - Original call expression.
    /// * `caller_env` - Caller environment id.
    /// * `s3_ctx` - Optional S3 metadata.
    ///
    /// # Returns
    /// [`FlowResult`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on unused arguments, duplicate formal matches, or body errors.
    fn invoke_closure_raw(
        &mut self,
        cl: &Rc<ClosureVal>,
        raw_args: &[(Option<String>, RVal)],
        full_call: &RVal,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        let fast = self.domain_ports.fast;
        if raw_args.len() == cl.params.len()
            && let Some(plan) = self.resolve_or_recompile_fast_plan(cl)
            && raw_args
                .iter()
                .all(|(_, e)| fast.is_eager_safe_raw_arg(e, self, caller_env))
        {
            let eval_args: Vec<(Option<String>, RVal)> = raw_args
                .iter()
                .map(|(tag, expr)| (tag.clone(), self.eval_verified_eager_arg(expr, caller_env)))
                .collect();
            if let Some(matched) = fast.match_strict_args(&cl.params, eval_args) {
                let fp_res = self.exec_fast_plan(cl, &plan, matched, caller_env, s3_ctx.as_ref());
                if matches!(fp_res, Err(EvalFlow::Error(_))) {
                    self.record_fast_plan_error_frame(cl, full_call, caller_env);
                }
                return fp_res;
            }
        }

        if let [(None, recv_expr)] = raw_args
            && let Some(recv) = fast.try_eval_pure_call_arg(recv_expr, self, caller_env)
            && let Some(s3_res) = self.try_fast_s3_generic_call(cl, &recv, caller_env)
        {
            return s3_res;
        }

        let can_bind_eager = cl.purity_tier == ClosurePurityTier::EligibleFastPlan;
        let mut supplied: Vec<(Option<String>, SuppliedActual)> =
            Vec::with_capacity(raw_args.len());
        for (tag, expr) in raw_args {
            if tag.is_none() && matches!(expr, RVal::Symbol(s) if s == "...") {
                for (dtag, dpid) in self.find_dots(caller_env)? {
                    supplied.push((dtag, SuppliedActual::Promise(dpid)));
                }
            } else if matches!(expr, RVal::MissingArg) {
                supplied.push((tag.clone(), SuppliedActual::ExplicitMissing));
            } else if can_bind_eager
                && let Some(val) = fast.try_eval_pure_call_arg(expr, self, caller_env)
            {
                supplied.push((tag.clone(), SuppliedActual::Eager(val)));
            } else {
                let pid = self.alloc_promise(expr.clone(), caller_env);
                supplied.push((tag.clone(), SuppliedActual::Promise(pid)));
            }
        }
        self.bind_and_exec_closure(cl, supplied, full_call, caller_env, s3_ctx)
    }

    /// Invokes a closure when arguments are already evaluated values.
    ///
    /// # Arguments
    /// * `cl` - Target [`ClosureVal`].
    /// * `eval_args` - Evaluated `(tag, RVal)` arguments.
    /// * `caller_env` - Caller environment id.
    /// * `s3_ctx` - Optional S3 context.
    ///
    /// # Returns
    /// [`FlowResult`].
    ///
    /// # Errors
    /// Propagates argument-matching or body errors.
    fn invoke_closure_pre_evaluated(
        &mut self,
        cl: &Rc<ClosureVal>,
        eval_args: Vec<(Option<String>, RVal)>,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        if eval_args.len() == cl.params.len()
            && !eval_args.iter().any(|(_, v)| matches!(v, RVal::MissingArg))
            && let Some(plan) = self.resolve_or_recompile_fast_plan(cl)
            && let Some(matched) = self
                .domain_ports
                .fast
                .match_strict_args(&cl.params, eval_args.clone())
        {
            let fp_res = self.exec_fast_plan(cl, &plan, matched, caller_env, s3_ctx.as_ref());
            if matches!(fp_res, Err(EvalFlow::Error(_))) {
                let synth = RVal::make_call(RVal::Closure(cl.clone()), eval_args);
                self.record_fast_plan_error_frame(cl, &synth, caller_env);
            }
            return fp_res;
        }

        let synth_call = RVal::make_call(RVal::Closure(cl.clone()), eval_args.clone());
        let can_bind_eager = cl.purity_tier == ClosurePurityTier::EligibleFastPlan;
        let mut supplied = Vec::with_capacity(eval_args.len());
        for (tag, val) in eval_args {
            if matches!(val, RVal::MissingArg) {
                supplied.push((tag, SuppliedActual::ExplicitMissing));
            } else if can_bind_eager {
                supplied.push((tag, SuppliedActual::Eager(val)));
            } else {
                let expr_clone = val.clone();
                let pid = self.alloc_promise_with_state(
                    expr_clone,
                    caller_env,
                    PromiseStatus::Evaluated(val),
                );
                supplied.push((tag, SuppliedActual::Promise(pid)));
            }
        }
        self.bind_and_exec_closure(cl, supplied, &synth_call, caller_env, s3_ctx)
    }

    /// Executes `cl` with bounce-free R 4.4-4.6 `Tailcall(FUN, ...)` trampoline continuation.
    ///
    /// # Arguments
    /// * `cl` - [`ClosureVal`].
    /// * `supplied` - `(optional_tag, SuppliedActual)` pairs.
    /// * `full_call` - Call expression for `sys.call()`.
    /// * `caller_env` - Caller environment id.
    /// * `s3_ctx` - Optional S3 metadata.
    ///
    /// # Returns
    /// [`FlowResult`].
    ///
    /// # Errors
    /// Propagates unused-argument or body/exit errors.
    fn bind_and_exec_closure(
        &mut self,
        cl: &Rc<ClosureVal>,
        supplied: Vec<(Option<String>, SuppliedActual)>,
        full_call: &RVal,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        let mut cur_cl = cl.clone();
        let mut cur_supplied = supplied;
        let mut cur_s3_ctx = s3_ctx;
        loop {
            match self.bind_and_exec_closure_once(
                &cur_cl,
                cur_supplied,
                full_call,
                caller_env,
                cur_s3_ctx,
            ) {
                Err(EvalFlow::TailCall(ValidatedTailCall { target, args, .. })) => match target {
                    TailCallTarget::Closure(next_cl) => {
                        cur_cl = next_cl;
                        cur_supplied = args
                            .into_iter()
                            .map(|(tag, val)| (tag, SuppliedActual::Eager(val)))
                            .collect();
                        cur_s3_ctx = None;
                    }
                    TailCallTarget::Builtin(bname) => {
                        return self.call_builtin(&bname, args, caller_env);
                    }
                },
                other => return other,
            }
        }
    }

    /// Executes a single closure activation frame, running `on.exit` handlers and popping `self.call_stack`.
    ///
    /// # Arguments
    /// * `cl` - Active [`ClosureVal`].
    /// * `supplied` - Call-site actual arguments.
    /// * `full_call` - Originating call expression (`sys.call`).
    /// * `caller_env` - Dynamic caller environment id.
    /// * `s3_ctx` - Optional S3 dispatch context.
    ///
    /// # Returns
    /// Completed [`FlowResult`] (or [`EvalFlow::TailCall`] for bounce-free continuation).
    ///
    /// # Errors
    /// Propagates argument matching, recursion depth, body, or `on.exit` errors.
    fn bind_and_exec_closure_once(
        &mut self,
        cl: &Rc<ClosureVal>,
        supplied: Vec<(Option<String>, SuppliedActual)>,
        full_call: &RVal,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        if self.call_stack.len().saturating_add(self.active_fast_plans) >= self.max_recursion_depth
        {
            return Err(RookError::RecursionDepthExceeded {
                limit: u32::try_from(self.max_recursion_depth).unwrap_or(u32::MAX),
                span: None,
            }
            .into());
        }
        let (matched_param, dots_collected) = match_closure_actuals(&cl.params, supplied)?;
        let frame_env = self.alloc_env(Some(cl.env_id));
        self.populate_closure_frame_bindings(frame_env, &cl.params, matched_param, &dots_collected);
        self.populate_s3_frame_bindings(frame_env, s3_ctx.as_ref());
        let s4_ctx = self.pending_s4_ctx.take();
        if let Some(ref s4c) = s4_ctx {
            self.populate_s4_frame_bindings(frame_env, cl, s4c);
        }

        let caller_frame_num = self
            .call_stack
            .iter()
            .rposition(|f| f.env_id == caller_env)
            .map_or(0, |pos| pos.saturating_add(1));
        let frame_srcref = full_call
            .attrs()
            .and_then(|a| a.custom.get("srcref").cloned())
            .or_else(|| cl.attrs.custom.get("srcref").cloned());
        self.call_stack.push(CallFrame {
            env_id: frame_env,
            caller_frame_num,
            func: RVal::Closure(cl.clone()),
            call_expr: full_call.clone(),
            on_exit: Vec::new(),
            s3_ctx,
            s4_ctx,
            srcref: frame_srcref,
        });

        let entry_trace_res =
            self.on_closure_entry_debug_and_trace(cl.id, &cl.body, full_call, frame_env);
        let (active_trace, raw_body_res) = match entry_trace_res {
            Ok(tspec) => {
                let res = match self.eval_expr(&cl.body, frame_env) {
                    Ok(out) | Err(EvalFlow::Return(out)) => Ok(out),
                    Err(other) => Err(other),
                };
                (tspec, res)
            }
            Err(abort_or_err) => (None, Err(abort_or_err)),
        };

        let final_res = self.run_frame_unwind_and_exit_hooks(
            raw_body_res,
            active_trace.as_ref(),
            full_call,
            frame_env,
        );
        let _ = self.call_stack.pop();
        if cl.purity_tier == ClosurePurityTier::EligibleFastPlan
            && !Self::flow_may_retain_env(&final_res)
        {
            self.recycle_ephemeral_env(frame_env);
        }
        self.maybe_collect_garbage_with_flow(&final_res);
        final_res
    }
}

/// Returns `true` if `s` is a standard GLM family link name accepted unquoted in R.
///
/// # Arguments
/// * `s` - Candidate link symbol name.
///
/// # Returns
/// `true` for standard GLM link identifiers.
fn is_glm_link_symbol(s: &str) -> bool {
    matches!(
        s,
        "identity"
            | "log"
            | "inverse"
            | "logit"
            | "probit"
            | "cloglog"
            | "sqrt"
            | "constant"
            | "mu"
    )
}
