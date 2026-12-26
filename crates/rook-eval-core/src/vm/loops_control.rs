// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `for`/`while`/`repeat`/`switch`, `on.exit` LIFO/FIFO unwind, and NSE metaprogramming specials.

use super::{VarSlot, Vm};
use crate::coerce::{to_chr_vec, to_int_vec, to_list_elems};
use crate::debugger::FunctionTraceSpec;
use crate::fast_ir::is_guarded_base_primitive;
use crate::oop::is_s3_dotted_binding;
use crate::value::{CompactSeqMode, EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_core::{RDouble, RInteger};
use rook_rt_core::{CompactSeqDesc, seq::i64_to_f64_approx};

impl Vm {
    /// Evaluates `while (cond) body` loops.
    ///
    /// # Arguments
    /// * `args` - `[cond_expr, body_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates condition or body evaluation flows.
    #[inline(never)]
    pub(super) fn eval_while_loop_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let c_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let b_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        self.debugger.loop_depth = self.debugger.loop_depth.saturating_add(1);
        let loop_res: FlowResult = (|| {
            loop {
                let c_val = self.eval_expr(c_expr, env_id)?.value;
                if !self.eval_scalar_cond(&c_val)? {
                    break;
                }
                self.on_loop_body_step_probe(b_expr, env_id)?;
                match self.eval_expr(b_expr, env_id) {
                    Ok(_) | Err(EvalFlow::Next) => {}
                    Err(EvalFlow::Break) => break,
                    Err(other) => return Err(other),
                }
            }
            Ok(EvalOutput::invis(RVal::Null))
        })();
        self.debugger.loop_depth = self.debugger.loop_depth.saturating_sub(1);
        loop_res
    }

    /// Evaluates `repeat body` loops.
    ///
    /// # Arguments
    /// * `args` - `[body_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates body evaluation flows.
    #[inline(never)]
    pub(super) fn eval_repeat_loop_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let b_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        self.debugger.loop_depth = self.debugger.loop_depth.saturating_add(1);
        let loop_res: FlowResult = (|| {
            loop {
                self.on_loop_body_step_probe(b_expr, env_id)?;
                match self.eval_expr(b_expr, env_id) {
                    Ok(_) | Err(EvalFlow::Next) => {}
                    Err(EvalFlow::Break) => break,
                    Err(other) => return Err(other),
                }
            }
            Ok(EvalOutput::invis(RVal::Null))
        })();
        self.debugger.loop_depth = self.debugger.loop_depth.saturating_sub(1);
        loop_res
    }

    /// Evaluates `for (var in seq) body` with `O(1)` [`CompactSeqDesc`] iteration and empty-seq `NULL` binding.
    ///
    /// # Arguments
    /// * `args` - `[Symbol(var), seq_expr, body_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)`.
    ///
    /// # Errors
    /// Propagates non-loop control transfers.
    pub(super) fn eval_for_loop(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, RVal::Symbol(vname))) = args.first() else {
            return Err(rt_err("invalid 'for' loop variable").into());
        };
        let seq_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let body_expr = args.get(2).map_or(&RVal::Null, |(_, v)| v);
        let snap = self.eval_expr(seq_expr, env_id)?.value;

        if snap.r_len_u64() == 0 {
            self.set_var(env_id, vname.clone(), RVal::Null);
            return Ok(EvalOutput::invis(RVal::Null));
        }

        if let RVal::CompactSeq(seq, mode, _) = snap {
            return self.eval_compact_seq_for_loop(vname, seq, mode, body_expr, env_id);
        }

        let elems = to_list_elems(&snap).unwrap_or_default();
        for elem in elems {
            self.set_var(env_id, vname.clone(), elem);
            self.on_loop_body_step_probe(body_expr, env_id)?;
            match self.eval_expr(body_expr, env_id) {
                Ok(_) | Err(EvalFlow::Next) => {}
                Err(EvalFlow::Break) => break,
                Err(other) => return Err(other),
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Iterates a [`CompactSeqDesc`] in `O(1)` heap space without materializing a full vector.
    ///
    /// # Arguments
    /// * `vname` - Loop variable name.
    /// * `seq` - Arithmetic progression descriptor.
    /// * `mode` - Logical storage mode (`Integer` or `Double`).
    /// * `body_expr` - Loop body [`RVal`].
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)`.
    ///
    /// # Errors
    /// Propagates non-loop control transfers.
    fn eval_compact_seq_for_loop(
        &mut self,
        vname: &str,
        seq: CompactSeqDesc,
        mode: CompactSeqMode,
        body_expr: &RVal,
        env_id: u32,
    ) -> FlowResult {
        for k in 0..seq.len {
            let raw_v = seq.get_zero_based(k).unwrap_or(0);
            let elem = match mode {
                CompactSeqMode::Integer => {
                    if let Ok(v32) = i32::try_from(raw_v)
                        && let Some(ri) = RInteger::from_finite_i32(v32)
                    {
                        RVal::scalar_int(ri)
                    } else {
                        RVal::scalar_dbl(RDouble::from_f64(i64_to_f64_approx(raw_v)))
                    }
                }
                CompactSeqMode::Double => {
                    RVal::scalar_dbl(RDouble::from_f64(i64_to_f64_approx(raw_v)))
                }
            };
            self.set_var(env_id, vname.to_owned(), elem);
            self.on_loop_body_step_probe(body_expr, env_id)?;
            match self.eval_expr(body_expr, env_id) {
                Ok(_) | Err(EvalFlow::Next) => {}
                Err(EvalFlow::Break) => break,
                Err(other) => return Err(other),
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `on.exit(expr = NULL, add = FALSE, after = TRUE)` on the active closure frame.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)`.
    ///
    /// # Errors
    /// Propagates errors from evaluating `add` / `after`.
    pub(super) fn eval_on_exit_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut expr_opt: Option<RVal> = None;
        let mut add = false;
        let mut after = true;
        for (idx, (tag, val)) in args.iter().enumerate() {
            match tag.as_deref() {
                Some("expr") => expr_opt = Some(val.clone()),
                Some("add") => {
                    let v = self.eval_expr(val, env_id)?.value;
                    add = self.eval_scalar_cond(&v)?;
                }
                Some("after") => {
                    let v = self.eval_expr(val, env_id)?.value;
                    after = self.eval_scalar_cond(&v)?;
                }
                None if idx == 0 => expr_opt = Some(val.clone()),
                None if idx == 1 => {
                    let v = self.eval_expr(val, env_id)?.value;
                    add = self.eval_scalar_cond(&v)?;
                }
                None if idx == 2 => {
                    let v = self.eval_expr(val, env_id)?.value;
                    after = self.eval_scalar_cond(&v)?;
                }
                _ => {}
            }
        }
        if let Some(frame) = self.call_stack.last_mut() {
            if !add {
                frame.on_exit.clear();
            }
            if let Some(e) = expr_opt
                && !matches!(e, RVal::Null | RVal::MissingArg)
            {
                if after {
                    frame.on_exit.push(e);
                } else {
                    frame.on_exit.insert(0, e);
                }
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Runs registered `on.exit` handlers and exit `trace()` hooks for `frame_env` prior to popping `call_stack`.
    ///
    /// # Arguments
    /// * `raw_body_res` - Result computed by the closure body (including `TailCall` or `Error`).
    /// * `active_trace` - Optional [`FunctionTraceSpec`] active on frame entry.
    /// * `full_call` - Originating call expression.
    /// * `frame_env` - Active closure frame environment id.
    ///
    /// # Returns
    /// Final [`FlowResult`] after `on.exit` and unhandled-error hooks.
    ///
    /// # Errors
    /// Propagates body, `on.exit`, `TailCall`, or unhandled error transfers.
    pub(super) fn run_frame_unwind_and_exit_hooks(
        &mut self,
        raw_body_res: FlowResult,
        active_trace: Option<&FunctionTraceSpec>,
        full_call: &RVal,
        frame_env: u32,
    ) -> FlowResult {
        let exit_exprs = self
            .call_stack
            .last_mut()
            .map_or_default(|f| core::mem::take(&mut f.on_exit));
        let mut final_res = raw_body_res;
        if !self.debugger.step_probe_yielded() {
            for ex in exit_exprs {
                match self.eval_expr(&ex, frame_env) {
                    Ok(_) => {}
                    Err(EvalFlow::Return(override_out)) => final_res = Ok(override_out),
                    Err(abort_flow) => {
                        final_res = Err(abort_flow);
                        break;
                    }
                }
            }
            if let Some(tspec) = active_trace
                && let Err(exit_trace_err) = self.on_closure_exit_trace(tspec, full_call, frame_env)
            {
                final_res = Err(exit_trace_err);
            }
        }
        if matches!(final_res, Err(EvalFlow::Error(_)))
            && let Err(abort) = self.on_unhandled_error(frame_env)
        {
            final_res = Err(abort);
        }
        final_res
    }

    /// Evaluates `switch(EXPR, ...)` supporting numeric positional OOB->`NULL` and character fallthrough.
    ///
    /// # Arguments
    /// * `args` - `[EXPR, arm1, arm2, ...]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Selected branch [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `EXPR` is missing or length != 1.
    pub(super) fn eval_switch_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, expr0)) = args.first() else {
            return Err(rt_err("argument \"EXPR\" is missing").into());
        };
        let sel = self.eval_expr(expr0, env_id)?.value;
        if sel.r_len_u64() != 1 {
            return Err(rt_err("EXPR must be a length 1 vector").into());
        }
        let arms = args.get(1..).unwrap_or_default();

        if matches!(sel.typeof_str(), "character") {
            let chrs = to_chr_vec(&sel).unwrap_or_default();
            let key = chrs
                .first()
                .cloned()
                .flatten()
                .unwrap_or_else(|| "NA".to_owned());
            let matched_pos = arms
                .iter()
                .position(|(t, _)| t.as_deref() == Some(key.as_str()));
            if let Some(start_idx) = matched_pos {
                for (_, arm_expr) in arms.get(start_idx..).unwrap_or_default() {
                    if !matches!(arm_expr, RVal::MissingArg) {
                        return self.eval_expr(arm_expr, env_id);
                    }
                }
                return Ok(EvalOutput::vis(RVal::Null));
            }
            if let Some((_, def_expr)) = arms.iter().find(|(t, _)| t.is_none()) {
                return self.eval_expr(def_expr, env_id);
            }
            return Ok(EvalOutput::invis(RVal::Null));
        }

        let mut warns = Vec::new();
        let ints = to_int_vec(&sel, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        let Some(k) = ints.first().and_then(|i| i.to_finite_i32()) else {
            return Ok(EvalOutput::invis(RVal::Null));
        };
        if k < 1 {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
        let Some((_, chosen)) = arms.get(zb) else {
            return Ok(EvalOutput::invis(RVal::Null));
        };
        if matches!(chosen, RVal::MissingArg) {
            return Ok(EvalOutput::vis(RVal::Null));
        }
        self.eval_expr(chosen, env_id)
    }

    /// Evaluates `substitute(expr, env)` (no substitution when `env` is `.GlobalEnv`).
    ///
    /// # Arguments
    /// * `args` - `[expr, optional_env]`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Substituted homoiconic [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `env` argument errors.
    pub(super) fn eval_substitute_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let sub_target = if let Some((_, e_arg)) = args.get(1) {
            self.eval_expr(e_arg, env_id)?.value
        } else {
            RVal::Env(env_id)
        };
        if sub_target == RVal::Env(Self::GLOBAL_ENV) {
            return Ok(EvalOutput::vis(expr.clone()));
        }
        Ok(EvalOutput::vis(self.substitute_walk(expr, &sub_target)))
    }

    /// Walks `expr` performing `substitute` against `sub_target` (`Env` or named `List`) without forcing promises.
    ///
    /// # Arguments
    /// * `expr` - Expression node.
    /// * `sub_target` - Non-global [`RVal::Env`] or [`RVal::List`].
    ///
    /// # Returns
    /// Substituted [`RVal`].
    fn substitute_walk(&self, expr: &RVal, sub_target: &RVal) -> RVal {
        match expr {
            RVal::Symbol(s) => match sub_target {
                RVal::Env(eid) => {
                    let Some(env) = usize::try_from(*eid).ok().and_then(|i| self.envs.get(i))
                    else {
                        return expr.clone();
                    };
                    match env.bindings.get(s) {
                        Some(VarSlot::Eager(v)) => v.clone(),
                        Some(VarSlot::Promise { pid, .. }) => usize::try_from(*pid)
                            .ok()
                            .and_then(|i| self.promises.get(i))
                            .map_or(expr, |p| &p.expr)
                            .clone(),
                        Some(VarSlot::Missing) => RVal::Symbol(String::new()),
                        Some(VarSlot::Dots(_) | VarSlot::ActiveBinding { .. }) | None => {
                            expr.clone()
                        }
                    }
                }
                RVal::List(lb) => {
                    if let Some(val) = lb
                        .attrs
                        .names
                        .as_ref()
                        .and_then(|nms| nms.iter().position(|n| n.as_deref() == Some(s.as_str())))
                        .and_then(|pos| lb.elems.get(pos))
                    {
                        return val.clone();
                    }
                    expr.clone()
                }
                RVal::Null
                | RVal::MissingArg
                | RVal::Symbol(_)
                | RVal::Atomic(_)
                | RVal::CompactSeq(..)
                | RVal::AltRep(_)
                | RVal::Call(_)
                | RVal::Closure(_)
                | RVal::Builtin(_)
                | RVal::S4(_)
                | RVal::ExternalPtr(_)
                | RVal::WeakRef(_) => expr.clone(),
            },
            RVal::Call(lc) => {
                let new_head = self.substitute_walk(&lc.head, sub_target);
                let mut new_args = Vec::with_capacity(lc.args.len());
                for (tag, a) in &lc.args {
                    if matches!(a, RVal::Symbol(sym) if sym == "...")
                        && let RVal::Env(eid) = sub_target
                        && let Some(env) = usize::try_from(*eid).ok().and_then(|i| self.envs.get(i))
                        && let Some(VarSlot::Dots(dots)) = env.bindings.get("...")
                    {
                        new_args.extend(dots.iter().filter_map(|(dtag, dpid)| {
                            usize::try_from(*dpid)
                                .ok()
                                .and_then(|i| self.promises.get(i))
                                .map(|p| (dtag.clone(), p.expr.clone()))
                        }));
                        continue;
                    }
                    new_args.push((tag.clone(), self.substitute_walk(a, sub_target)));
                }
                RVal::make_call(new_head, new_args)
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => expr.clone(),
        }
    }

    /// Evaluates `bquote(expr, where = parent.frame(), splice = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Quasiquoted [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates errors inside `.()` / `..()` unquotes.
    pub(super) fn eval_bquote_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, expr)) = args.first() else {
            return Err(rt_err("argument 'expr' is missing").into());
        };
        let mut where_env = env_id;
        let mut splice = false;
        for (idx, (tag, val_expr)) in args.iter().enumerate().skip(1) {
            let v = self.eval_expr(val_expr, env_id)?.value;
            match tag.as_deref() {
                Some("where") => {
                    if let RVal::Env(eid) = v {
                        where_env = eid;
                    }
                }
                Some("splice") => {
                    splice = self.eval_scalar_cond(&v)?;
                }
                _ if idx == 1 => {
                    if let RVal::Env(eid) = v {
                        where_env = eid;
                    }
                }
                _ if idx == 2 => {
                    splice = self.eval_scalar_cond(&v)?;
                }
                _ => {}
            }
        }
        Ok(EvalOutput::vis(self.bquote_walk(expr, where_env, splice)?))
    }

    /// Recursive walker for `bquote` supporting `.(x)` and `..(x)` splicing.
    ///
    /// # Arguments
    /// * `expr` - Template [`RVal`].
    /// * `where_env` - Unquote evaluation environment id.
    /// * `splice` - Whether `..()` splices list elements.
    ///
    /// # Returns
    /// Instantiated [`RVal`].
    ///
    /// # Errors
    /// Propagates evaluation errors from unquoted sub-expressions.
    fn bquote_walk(&mut self, expr: &RVal, where_env: u32, splice: bool) -> FlowResult<RVal> {
        let RVal::Call(lc) = expr else {
            return Ok(expr.clone());
        };
        if let RVal::Symbol(ref h) = lc.head
            && h == "."
            && lc.args.len() == 1
        {
            let sub = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            return Ok(self.eval_expr(sub, where_env)?.value);
        }
        let new_head = self.bquote_walk(&lc.head, where_env, splice)?;
        let mut new_args = Vec::with_capacity(lc.args.len());
        for (tag, arg) in &lc.args {
            if splice
                && let RVal::Call(sub_lc) = arg
                && matches!(&sub_lc.head, RVal::Symbol(s) if s == "..")
                && sub_lc.args.len() == 1
            {
                let inner = sub_lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let spliced_val = self.eval_expr(inner, where_env)?.value;
                let elems = to_list_elems(&spliced_val)?;
                let nms = spliced_val.attrs().and_then(|a| a.names.clone());
                for (i, el) in elems.into_iter().enumerate() {
                    let etag = nms
                        .as_ref()
                        .and_then(|n| n.get(i))
                        .cloned()
                        .flatten()
                        .filter(|s| !s.is_empty());
                    new_args.push((etag, el));
                }
                continue;
            }
            new_args.push((tag.clone(), self.bquote_walk(arg, where_env, splice)?));
        }
        Ok(RVal::make_call(new_head, new_args))
    }

    /// Evaluates `missing(var)` validating that `var` is a single formal parameter symbol.
    ///
    /// # Arguments
    /// * `args` - `[Symbol(var)]`.
    /// * `env_id` - Active frame environment id.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when argument is not a formal parameter symbol.
    pub(super) fn eval_missing_special(
        &self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        if args.len() != 1 {
            return Err(rt_err("'missing' requires 1 argument").into());
        }
        let Some((_, RVal::Symbol(vname))) = args.first() else {
            return Err(rt_err("invalid use of 'missing'").into());
        };
        let Some(env) = usize::try_from(env_id).ok().and_then(|i| self.envs.get(i)) else {
            return Err(rt_err("invalid environment in 'missing'").into());
        };
        if !env.bindings.contains_key(vname) {
            return Err(rt_err("'missing' can only be used for arguments").into());
        }
        Ok(EvalOutput::vis(RVal::scalar_bool(
            self.is_var_missing(env_id, vname),
        )))
    }

    /// Evaluates `evalq(expr, envir = parent.frame(), enclos = ...)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Evaluated [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation errors.
    pub(super) fn eval_evalq_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, raw_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let envir_val = if let Some((_, e_arg)) = args
            .iter()
            .skip(1)
            .find(|(t, _)| t.as_deref() == Some("envir"))
            .or_else(|| args.get(1))
        {
            self.eval_expr(e_arg, env_id)?.value
        } else {
            RVal::Env(env_id)
        };
        let enclos_val = if let Some((_, enc_arg)) = args
            .iter()
            .skip(1)
            .find(|(t, _)| t.as_deref() == Some("enclos"))
            .or_else(|| args.get(2))
        {
            Some(self.eval_expr(enc_arg, env_id)?.value)
        } else {
            None
        };
        self.eval_in_envir_or_mask(raw_expr, &envir_val, enclos_val.as_ref(), env_id)
    }

    /// Evaluates `local(expr, envir = new.env(parent = parent.frame()))`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Evaluated [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation errors.
    pub(super) fn eval_local_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, raw_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let target_env = if let Some((_, e_arg)) = args.get(1) {
            let v = self.eval_expr(e_arg, env_id)?.value;
            let RVal::Env(eid) = v else {
                return Err(rt_err("invalid 'envir' argument").into());
            };
            eid
        } else {
            self.alloc_env(Some(env_id))
        };
        self.eval_expr(raw_expr, target_env)
    }

    /// Evaluates `delayedAssign(x, value, eval.env = ..., assign.env = ...)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)`.
    ///
    /// # Errors
    /// Propagates argument or lock errors.
    pub(super) fn eval_delayed_assign(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, x_expr)) = args.first() else {
            return Err(rt_err("missing 'x' in delayedAssign").into());
        };
        let x_val = self.eval_expr(x_expr, env_id)?.value;
        let name = to_chr_vec(&x_val)?
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("invalid first argument"))?;
        let val_expr = args.get(1).map_or(RVal::Null, |(_, v)| v.clone());
        let mut eval_env = env_id;
        let mut assign_env = env_id;
        for (idx, (tag, a_expr)) in args.iter().enumerate().skip(2) {
            let v = self.eval_expr(a_expr, env_id)?.value;
            if let RVal::Env(eid) = v {
                match tag.as_deref() {
                    Some("eval.env") => eval_env = eid,
                    Some("assign.env") => assign_env = eid,
                    None if idx == 2 => eval_env = eid,
                    None if idx == 3 => assign_env = eid,
                    _ => {}
                }
            }
        }
        self.check_binding_writable(assign_env, &name)?;
        if is_guarded_base_primitive(&name) {
            self.base_guard_epoch.bump();
        }
        if is_s3_dotted_binding(&name) {
            self.s3_dispatch_epoch.bump();
        }
        let pid = self.alloc_promise(val_expr, eval_env);
        let idx = usize::try_from(assign_env).unwrap_or(usize::MAX);
        if let Some(env) = self.envs.get_mut(idx) {
            env.bindings.insert(
                name,
                VarSlot::Promise {
                    pid,
                    is_default: false,
                },
            );
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `expr` inside either an [`RVal::Env`] or a `list` data mask backed by `enclos`.
    ///
    /// # Arguments
    /// * `expr` - Unevaluated R object.
    /// * `envir` - Target `Env` or `List` data mask.
    /// * `enclos` - Optional enclosure `Env` when `envir` is a `List`.
    /// * `fallback_env` - Default enclosure id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation errors.
    pub fn eval_in_envir_or_mask(
        &mut self,
        expr: &RVal,
        envir: &RVal,
        enclos: Option<&RVal>,
        fallback_env: u32,
    ) -> FlowResult {
        match envir {
            RVal::Env(eid) => {
                if let RVal::List(lb) = expr
                    && lb.is_expr_vec
                {
                    let mut last = EvalOutput::vis(RVal::Null);
                    for sub in &lb.elems {
                        last = self.eval_expr(sub, *eid)?;
                    }
                    return Ok(last);
                }
                self.eval_expr(expr, *eid)
            }
            RVal::List(lb) => {
                let enc_id = match enclos {
                    Some(RVal::Env(eid)) => *eid,
                    _ => fallback_env,
                };
                let mask_env = self.alloc_env(Some(enc_id));
                if let Some(nms) = &lb.attrs.names {
                    for (nm_opt, val) in nms.iter().zip(&lb.elems) {
                        if let Some(nm) = nm_opt
                            && !nm.is_empty()
                        {
                            self.set_var(mask_env, nm.clone(), val.clone());
                        }
                    }
                }
                self.eval_expr(expr, mask_env)
            }
            RVal::Null => {
                let enc_id = match enclos {
                    Some(RVal::Env(eid)) => *eid,
                    _ => Self::BASE_ENV,
                };
                self.eval_expr(expr, enc_id)
            }
            RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("invalid 'envir' argument").into()),
        }
    }
}
