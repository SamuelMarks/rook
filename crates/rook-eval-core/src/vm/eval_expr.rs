// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core homoiconic expression evaluator, promise forcing, `if`/`{`/`function`, and `declare()`.

use super::{EnvGenId, PromiseStatus, Vm};
use crate::coerce::{to_int_vec, to_lgl_vec};
use crate::fast_ir::BaseGuardEpoch;
use crate::value::{
    AtomicStorage, ClosureVal, EvalFlow, EvalOutput, FlowResult, FormalSpec, LangCall, ListBox,
    RAttrs, RVal, rt_err,
};
use rook_core::{BytePos, FileId, RLanguageVersion, RLogical, Span};
use rook_error::RookError;
use std::rc::Rc;

impl Vm {
    /// Forces promise `pid`, detecting `UnderEvaluation` cycles and memoizing the result.
    ///
    /// # Arguments
    /// * `pid` - Promise table index.
    ///
    /// # Returns
    /// Forced [`RVal`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on recursive default promise cycles or inner evaluation errors.
    pub fn force_promise(&mut self, pid: u32) -> FlowResult<RVal> {
        let idx = usize::try_from(pid).unwrap_or(usize::MAX);
        let Some(entry) = self.promises.get(idx).cloned() else {
            return Err(rt_err("invalid promise handle").into());
        };
        match entry.state {
            PromiseStatus::Evaluated(v) => Ok(v),
            PromiseStatus::UnderEvaluation => Err(rt_err(
                "promise already under evaluation: recursive default argument reference or earlier problems?",
            )
            .into()),
            PromiseStatus::Unevaluated => {
                let _ = self
                    .promises
                    .get_mut(idx)
                    .map(|slot| slot.state = PromiseStatus::UnderEvaluation);
                let eval_res = self.eval_expr(&entry.expr, entry.env_id);
                match eval_res {
                    Ok(out) => {
                        let v = out.value;
                        let _ = self
                            .promises
                            .get_mut(idx)
                            .map(|slot| slot.state = PromiseStatus::Evaluated(v.clone()));
                        Ok(v)
                    }
                    Err(flow) => {
                        let _ = self
                            .promises
                            .get_mut(idx)
                            .map(|slot| slot.state = PromiseStatus::Unevaluated);
                        Err(flow)
                    }
                }
            }
        }
    }

    /// Coerces an `if`/`while` condition [`RVal`] to a strict scalar `bool` (R 4.2+ length-1 rule).
    ///
    /// # Arguments
    /// * `cond` - Evaluated condition [`RVal`].
    ///
    /// # Returns
    /// `true` or `false`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on length `0`, length `> 1`, `NA`, or unconvertible types.
    pub fn eval_scalar_cond(&self, cond: &RVal) -> FlowResult<bool> {
        let lgls = to_lgl_vec(cond)?;
        if lgls.is_empty() {
            return Err(rt_err("argument is of length zero").into());
        }
        if lgls.len() > 1 {
            return Err(rt_err("the condition has length > 1").into());
        }
        match lgls.first().copied().unwrap_or(RLogical::Na) {
            RLogical::True => Ok(true),
            RLogical::False => Ok(false),
            RLogical::Na => Err(rt_err("missing value where TRUE/FALSE needed").into()),
        }
    }

    /// Evaluates any homoiconic [`RVal`] in `env_id`.
    ///
    /// # Arguments
    /// * `expr` - Expression or self-evaluating literal [`RVal`].
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`] pairing result value and visibility.
    ///
    /// # Errors
    /// Propagates structured control transfers (`Return`, `Break`, `Next`, `ExitingCatch`, `RestartJump`, `Error`).
    pub fn eval_expr(&mut self, expr: &RVal, env_id: u32) -> FlowResult {
        match expr {
            RVal::Symbol(s) => {
                if s.is_empty() {
                    return Err(rt_err("attempt to use zero-length variable name").into());
                }
                Ok(EvalOutput::vis(self.lookup_var(env_id, s, false)?))
            }
            RVal::MissingArg => Err(rt_err("argument is missing, with no default").into()),
            RVal::Call(lc) => self.eval_call(expr, lc, env_id),
            RVal::Null
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Ok(EvalOutput::vis(expr.clone())),
        }
    }

    /// Evaluates a [`LangCall`] (`special forms` first, then general callable invocation).
    ///
    /// # Arguments
    /// * `full_call_val` - Full [`RVal::Call`] for `sys.call()`.
    /// * `lc` - [`LangCall`] payload.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation flows.
    fn eval_call(&mut self, full_call_val: &RVal, lc: &LangCall, env_id: u32) -> FlowResult {
        if let RVal::Symbol(op) = &lc.head {
            if let Some(res) = self.try_eval_special_form(op, full_call_val, lc, env_id) {
                return res;
            }
            if let Some(nse_res) = self.try_eval_nse_named_builtin_call(op, lc, env_id) {
                return nse_res;
            }
        }

        let callee = match &lc.head {
            RVal::Symbol(fname) => self.lookup_var(env_id, fname, true)?,
            RVal::Null
            | RVal::MissingArg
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
            | RVal::WeakRef(_) => self.eval_expr(&lc.head, env_id)?.value,
        };
        self.invoke_raw_call(&callee, &lc.args, full_call_val, env_id)
    }

    /// Dispatches core R special forms (`{`, `(`, `if`, loops, `function`, `<-`, `&&`, `~`, `$`, `@`, etc.).
    ///
    /// # Arguments
    /// * `op` - Callee symbol name.
    /// * `full_call_val` - Enclosing [`RVal::Call`].
    /// * `lc` - [`LangCall`] payload.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Some(FlowResult)` if `op` is a special form, else `None`.
    fn try_eval_special_form(
        &mut self,
        op: &str,
        full_call_val: &RVal,
        lc: &LangCall,
        env_id: u32,
    ) -> Option<FlowResult> {
        match op {
            "{" => Some(self.eval_brace_block_special(lc, env_id)),
            "(" => {
                let inner = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                Some(
                    self.eval_expr(inner, env_id)
                        .map(|o| EvalOutput::vis(o.value)),
                )
            }
            "if" => Some(self.eval_if_special(&lc.args, env_id)),
            "while" => Some(self.eval_while_loop_special(&lc.args, env_id)),
            "repeat" => Some(self.eval_repeat_loop_special(&lc.args, env_id)),
            "for" => {
                self.debugger.loop_depth = self.debugger.loop_depth.saturating_add(1);
                let loop_res = self.eval_for_loop(&lc.args, env_id);
                self.debugger.loop_depth = self.debugger.loop_depth.saturating_sub(1);
                Some(loop_res)
            }
            "break" => Some(Err(EvalFlow::Break)),
            "next" => Some(Err(EvalFlow::Next)),
            "return" => {
                let val = if let Some((_, a0)) = lc.args.first() {
                    self.eval_expr(a0, env_id)
                } else {
                    Ok(EvalOutput::vis(RVal::Null))
                };
                Some(val.and_then(|out| Err(EvalFlow::Return(out))))
            }
            "function" => Some(Ok(self.eval_function_def(&lc.args, env_id))),
            "<-" | ":=" | "=" => Some(self.eval_assignment(&lc.args, false, env_id)),
            "<<-" => Some(self.eval_assignment(&lc.args, true, env_id)),
            "&&" | "||" => Some(self.eval_short_circuit_logic(op, &lc.args, env_id)),
            "%|%" | "%||%"
                if self
                    .lookup_var(env_id, op, true)
                    .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == op)) =>
            {
                Some(self.eval_null_coalesce_special(&lc.args, env_id))
            }
            "~" => Some(Ok(EvalOutput::vis(Self::build_formula_call_val(
                full_call_val,
                env_id,
            )))),
            "::" | ":::" => Some(self.eval_namespace_access(op == ":::", &lc.args)),
            "$" => Some(self.eval_dollar_op(&lc.args, env_id)),
            "@" => Some(self.eval_slot_op(&lc.args, env_id)),
            _ => self.try_eval_meta_or_cond_special(op, lc, env_id),
        }
    }

    /// Dispatches metaprogramming, condition, and scoped evaluation special forms.
    ///
    /// # Arguments
    /// * `op` - Callee symbol name.
    /// * `lc` - [`LangCall`] payload.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Some(FlowResult)` when matched, else `None`.
    fn try_eval_meta_or_cond_special(
        &mut self,
        op: &str,
        lc: &LangCall,
        env_id: u32,
    ) -> Option<FlowResult> {
        match op {
            "quote" => {
                let q = lc.args.first().map_or(RVal::MissingArg, |(_, v)| v.clone());
                Some(Ok(EvalOutput::vis(q)))
            }
            "expression" => Some(Ok(EvalOutput::vis(Self::build_expression_vec_val(
                &lc.args,
            )))),
            "substitute" => Some(self.eval_substitute_special(&lc.args, env_id)),
            "bquote" => Some(self.eval_bquote_special(&lc.args, env_id)),
            "missing" => Some(self.eval_missing_special(&lc.args, env_id)),
            "on.exit" => Some(self.eval_on_exit_special(&lc.args, env_id)),
            "switch" => Some(self.eval_switch_special(&lc.args, env_id)),
            "tryCatch" => Some(self.eval_try_catch_special(&lc.args, env_id)),
            "withCallingHandlers" => Some(self.eval_with_calling_handlers(&lc.args, env_id)),
            "withRestarts" => Some(self.eval_with_restarts(&lc.args, env_id)),
            "suppressWarnings" => Some(self.eval_suppress(&lc.args, true, env_id)),
            "suppressMessages" => Some(self.eval_suppress(&lc.args, false, env_id)),
            "evalq" => Some(self.eval_evalq_special(&lc.args, env_id)),
            "local" => Some(self.eval_local_special(&lc.args, env_id)),
            "withVisible" => Some(self.eval_with_visible_special(&lc.args, env_id)),
            "delayedAssign" => Some(self.eval_delayed_assign(&lc.args, env_id)),
            "declare"
                if self
                    .lookup_var(env_id, "declare", true)
                    .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "declare")) =>
            {
                Some(self.eval_declare_special(&lc.args, env_id))
            }
            "?" if self
                .lookup_var(env_id, "?", true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "?")) =>
            {
                Some(self.eval_question_help_special(lc, env_id))
            }
            _ => None,
        }
    }

    /// Evaluates `if (cond) then_branch [else else_branch]`.
    ///
    /// # Arguments
    /// * `args` - `[cond, then_branch, optional_else_branch]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Selected branch [`EvalOutput`] (or invisible `NULL` when false with no `else`).
    ///
    /// # Errors
    /// Propagates condition or selected-branch evaluation flows.
    fn eval_if_special(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let c_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let t_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let c_val = self.eval_expr(c_expr, env_id)?.value;
        if self.eval_scalar_cond(&c_val)? {
            return self.eval_expr(t_expr, env_id);
        }
        if let Some((_, e_expr)) = args.get(2) {
            return self.eval_expr(e_expr, env_id);
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates R 4.4-4.6 short-circuit null-coalescing `%||%` (`%|%`).
    ///
    /// # Arguments
    /// * `args` - `[lhs_expr, rhs_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `lhs` if non-`NULL`, else evaluated `rhs`.
    ///
    /// # Errors
    /// Raises `E1005` when `self.lang_version < R 4.4`, or propagates operand errors.
    fn eval_null_coalesce_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        if !self.lang_version.supports(RLanguageVersion::R4_4) {
            return Err(EvalFlow::Error(RookError::FeatureRequiresNewerRVersion {
                feature: "null-coalescing operator '%||%'",
                required: RLanguageVersion::R4_4,
                selected: self.lang_version,
                span: Span::point(FileId::MIN, BytePos::ZERO),
            }));
        }
        let lhs_e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let lhs_val = self.eval_expr(lhs_e, env_id)?.value;
        if matches!(lhs_val, RVal::Null) {
            let rhs_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
            return self.eval_expr(rhs_e, env_id);
        }
        Ok(EvalOutput::vis(lhs_val))
    }

    /// Evaluates `{ ... }` statement blocks with `srcref` debugger stepping.
    ///
    /// # Arguments
    /// * `lc` - Block [`LangCall`] node.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`] of the final statement (or visible `NULL` when empty).
    ///
    /// # Errors
    /// Propagates statement evaluation or debugger flows.
    #[inline(never)]
    fn eval_brace_block_special(&mut self, lc: &LangCall, env_id: u32) -> FlowResult {
        let block_srs: Option<Vec<RVal>> = lc.attrs.custom.get("srcref").and_then(|v| {
            if let RVal::List(lb) = v {
                Some(lb.elems.clone())
            } else {
                None
            }
        });
        let mut last = EvalOutput::vis(RVal::Null);
        for (idx, (_, stmt)) in lc.args.iter().enumerate() {
            let stmt_sr = block_srs
                .as_ref()
                .and_then(|v| v.get(idx.saturating_add(1)))
                .or_else(|| stmt.attrs().and_then(|a| a.custom.get("srcref")));
            self.on_block_statement_step(idx.saturating_add(1), stmt, stmt_sr, env_id)?;
            let _ = core::mem::replace(&mut last.value, RVal::Null);
            last = self.eval_expr(stmt, env_id)?;
        }
        Ok(last)
    }

    /// Constructs a `"formula"`-classed language object capturing `.Environment = env_id`.
    ///
    /// # Arguments
    /// * `full_call_val` - Full `~` [`RVal::Call`].
    /// * `env_id` - Capturing lexical environment id.
    ///
    /// # Returns
    /// Formula [`RVal`].
    #[inline(never)]
    fn build_formula_call_val(full_call_val: &RVal, env_id: u32) -> RVal {
        let mut f_val = full_call_val.clone();
        let mut dummy: u64 = 0;
        let _ = f_val.attrs_mut(&mut dummy).map(|at| {
            at.class = Some(vec!["formula".to_owned()]);
            at.custom
                .insert(".Environment".to_owned(), RVal::Env(env_id));
        });
        f_val
    }

    /// Constructs an unevaluated `expression(...)` vector [`RVal::List`].
    ///
    /// # Arguments
    /// * `args` - Raw `(optional_tag, RVal)` expressions.
    ///
    /// # Returns
    /// Expression vector [`RVal`].
    #[inline(never)]
    fn build_expression_vec_val(args: &[(Option<String>, RVal)]) -> RVal {
        let elems = args.iter().map(|(_, v)| v.clone()).collect();
        RVal::List(Rc::new(ListBox {
            elems,
            is_pairlist: false,
            is_expr_vec: true,
            attrs: RAttrs::default(),
        }))
    }

    /// Evaluates `withVisible(expr)` returning `list(value = ..., visible = ...)`.
    ///
    /// # Arguments
    /// * `args` - `[expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Named list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates inner expression evaluation flows.
    #[inline(never)]
    fn eval_with_visible_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let out = self.eval_expr(e, env_id)?;
        Ok(EvalOutput::vis(RVal::list_with_names(
            vec![out.value, RVal::scalar_bool(out.visible)],
            Some(vec![Some("value".to_owned()), Some("visible".to_owned())]),
        )))
    }

    /// Evaluates `function(formals_pairlist, body)` into a [`RVal::Closure`].
    ///
    /// # Arguments
    /// * `args` - `[formals_pairlist, body_expr, optional_srcref]`.
    /// * `env_id` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// Visible [`RVal::Closure`].
    fn eval_function_def(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> EvalOutput {
        let mut params = Vec::new();
        if let Some((_, RVal::List(lb))) = args.first() {
            for (i, def_expr) in lb.elems.iter().enumerate() {
                let pname = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .and_then(Option::as_deref)
                    .unwrap_or("")
                    .to_owned();
                let is_dots = pname == "...";
                let default_expr = if matches!(def_expr, RVal::MissingArg) {
                    None
                } else {
                    Some(def_expr.clone())
                };
                params.push(FormalSpec {
                    name: pname,
                    default_expr,
                    is_dots,
                });
            }
        }
        let body = args.get(1).map_or(RVal::Null, |(_, b)| b.clone());
        let id = self.fresh_id();
        let fallback_gen = EnvGenId::new(env_id, 0);
        let env_gen = self.env_gen_id(env_id).unwrap_or(fallback_gen);
        let upvals = self.resolve_lexical_upvalues(env_id, &params, &body);
        let mut cl_val = ClosureVal::new_with_upvalues(
            id,
            params,
            body,
            env_gen,
            self.base_guard_epoch,
            &upvals,
        );
        if self.base_guard_epoch != BaseGuardEpoch::INITIAL
            && let Some(ref plan) = cl_val.fast_plan
            && self.is_any_guarded_sym_shadowed(env_id, &plan.guarded_syms)
        {
            cl_val.fast_plan = None;
        }
        if let Some((_, sr_arg)) = args.get(2)
            && !matches!(sr_arg, RVal::Null | RVal::MissingArg)
        {
            cl_val
                .attrs
                .custom
                .insert("srcref".to_owned(), sr_arg.clone());
        }
        EvalOutput::vis(RVal::Closure(Rc::new(cl_val)))
    }

    /// Evaluates scalar short-circuit `&&` and `||` (Kleene short-circuit: RHS skipped when determined).
    ///
    /// # Arguments
    /// * `op` - `"&&"` or `"||"`.
    /// * `args` - `[lhs_expr, rhs_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on non-scalar logical operands (`length != 1`).
    fn eval_short_circuit_logic(
        &mut self,
        op: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let l_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let r_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let lv = to_lgl_vec(&self.eval_expr(l_expr, env_id)?.value)?;
        if lv.len() != 1 {
            return Err(rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into());
        }
        let a = lv.first().copied().unwrap_or(RLogical::Na);
        if op == "&&" && a == RLogical::False {
            return Ok(EvalOutput::vis(RVal::scalar_lgl(RLogical::False)));
        }
        if op == "||" && a == RLogical::True {
            return Ok(EvalOutput::vis(RVal::scalar_lgl(RLogical::True)));
        }
        let rv = to_lgl_vec(&self.eval_expr(r_expr, env_id)?.value)?;
        if rv.len() != 1 {
            return Err(rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into());
        }
        let b = rv.first().copied().unwrap_or(RLogical::Na);
        let res = if op == "&&" {
            a.kleene_and(b)
        } else {
            a.kleene_or(b)
        };
        Ok(EvalOutput::vis(RVal::scalar_lgl(res)))
    }

    /// Evaluates R 4.4-4.6 `declare(...)` runtime contract assertions (`type(...)`, `no_na(...)`).
    ///
    /// # Arguments
    /// * `args` - Unevaluated declaration clause `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)` when all checked constraints hold.
    ///
    /// # Errors
    /// Returns [`RookError::DeclareConstraintMismatch`] (`E1002`) on contract violation.
    fn eval_declare_special(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        for (_, clause) in args {
            let RVal::Call(lc) = clause else {
                continue;
            };
            let RVal::Symbol(head) = &lc.head else {
                continue;
            };
            if head == "type" {
                self.check_declare_type_runtime(&lc.args, env_id)?;
            } else if head == "no_na" {
                self.check_declare_no_na_runtime(&lc.args, env_id)?;
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Validates `type(var = <ctor>(<opt_len>))` clauses against bound variables in `env_id`.
    ///
    /// # Arguments
    /// * `clause_args` - Named arguments inside `type(...)`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` when all bound variables match their declared types and optional lengths.
    ///
    /// # Errors
    /// Returns [`RookError::DeclareConstraintMismatch`] (`E1002`) on type or length mismatch.
    fn check_declare_type_runtime(
        &mut self,
        clause_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<()> {
        for (opt_name, spec) in clause_args {
            let Some(vname) = opt_name.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let RVal::Call(spec_call) = spec else {
                continue;
            };
            let RVal::Symbol(ctor) = &spec_call.head else {
                continue;
            };
            let expected_typeof = match ctor.as_str() {
                "double" | "numeric" => "double",
                "integer" => "integer",
                "logical" => "logical",
                "character" => "character",
                "complex" => "complex",
                "raw" => "raw",
                "list" => "list",
                _ => continue,
            };
            let Ok(bound_val) = self.lookup_var(env_id, vname, false) else {
                continue;
            };
            if bound_val.typeof_str() != expected_typeof {
                return Err(RookError::DeclareConstraintMismatch {
                    target: vname.to_owned(),
                    detail: format!(
                        "expected typeof '{expected_typeof}', got '{}'",
                        bound_val.typeof_str()
                    ),
                    span: None,
                }
                .into());
            }
            if let Some((_, len_expr)) = spec_call.args.first()
                && let Ok(len_out) = self.eval_expr(len_expr, env_id)
                && let Ok(ints) = to_int_vec(&len_out.value, &mut Vec::new())
                && let [only] = ints.as_slice()
                && let Some(expected_len) = only.to_finite_i32().and_then(|v| u64::try_from(v).ok())
                && bound_val.r_len_u64() != expected_len
            {
                return Err(RookError::DeclareConstraintMismatch {
                    target: vname.to_owned(),
                    detail: format!(
                        "expected length {expected_len}, got {}",
                        bound_val.r_len_u64()
                    ),
                    span: None,
                }
                .into());
            }
        }
        Ok(())
    }

    /// Validates `no_na(var, ...)` clauses against bound variables in `env_id`.
    ///
    /// # Arguments
    /// * `clause_args` - Positional symbol arguments inside `no_na(...)`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` when all listed variables are free of `NA` and `NaN`.
    ///
    /// # Errors
    /// Returns [`RookError::DeclareConstraintMismatch`] (`E1002`) if a variable contains `NA` or `NaN`.
    fn check_declare_no_na_runtime(
        &mut self,
        clause_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<()> {
        for (_, item) in clause_args {
            let RVal::Symbol(vname) = item else {
                continue;
            };
            let Ok(bound_val) = self.lookup_var(env_id, vname, false) else {
                continue;
            };
            if Self::rval_contains_any_na(&bound_val) {
                return Err(RookError::DeclareConstraintMismatch {
                    target: vname.clone(),
                    detail: "declared no_na() value contains NA or NaN".to_owned(),
                    span: None,
                }
                .into());
            }
        }
        Ok(())
    }

    /// Returns `true` if an atomic [`RVal`] contains any `NA` or `NaN` element.
    ///
    /// # Arguments
    /// * `val` - Value to inspect.
    ///
    /// # Returns
    /// `true` when any element is missing or `NaN`.
    #[must_use]
    fn rval_contains_any_na(val: &RVal) -> bool {
        let RVal::Atomic(vb) = val else {
            return false;
        };
        match &vb.storage {
            AtomicStorage::Logical(v) => v.iter().any(|x| x.is_na()),
            AtomicStorage::Integer(v) => v.iter().any(|x| x.is_na()),
            AtomicStorage::Double(v) => v.iter().any(|x| x.is_na_or_nan()),
            AtomicStorage::Complex(v) => v.iter().any(|x| x.is_na()),
            AtomicStorage::Character(v) => v.iter().any(Option::is_none),
            AtomicStorage::Raw(_) => false,
        }
    }
}
