// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! NSE, call-stack introspection, variadic `...`, `Recall`/`Tailcall`, and condition/restart builtins.

use crate::coerce::{to_chr_vec, to_int_vec};
use crate::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, FormalSpec, ListBox, RAttrs, RVal,
    TailCallTarget, ValidatedTailCall, rt_err,
};
use crate::vm::Vm;
use rook_core::RInteger;
use rook_error::RookError;
use std::rc::Rc;

impl Vm {
    /// Evaluates `Recall(...)` using a compact stack frame for deep recursive invocations.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when invoked outside an active closure frame or propagates callee errors.
    pub(super) fn eval_recall_builtin(
        &mut self,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let Some(top) = self.call_stack.last().cloned() else {
            return Err(rt_err("'Recall' called from outside a closure").into());
        };
        self.invoke_evaluated_callable(top.func, args, env_id)
    }

    /// Evaluates R 4.4-4.6 `Tailcall(FUN, ...)`, unwinding the active closure frame via [`EvalFlow::TailCall`].
    ///
    /// # Arguments
    /// * `args` - Evaluated `[FUN, forwarded_args...]`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Always unwinds with `Err(EvalFlow::TailCall(...))` or `Err(EvalFlow::Error(...))`.
    ///
    /// # Errors
    /// Returns [`RookError::TailcallNonCallable`] (`E1004`) if `FUN` is missing or non-callable.
    pub(super) fn eval_tailcall_builtin(
        &mut self,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut iter = args.into_iter();
        let raw_fun = iter.next().map_or(RVal::Null, |(_, v)| v);
        let resolved_fun = if let RVal::Atomic(vb) = &raw_fun
            && let AtomicStorage::Character(chrs) = &vb.storage
            && let [Some(fname)] = chrs.as_slice()
        {
            self.lookup_var(env_id, fname, true)?
        } else {
            raw_fun
        };
        let tail_args: Vec<(Option<String>, RVal)> = iter.collect();
        match resolved_fun {
            RVal::Closure(cl) => Err(EvalFlow::TailCall(ValidatedTailCall {
                callee_rval: RVal::Closure(cl.clone()),
                target: TailCallTarget::Closure(cl),
                args: tail_args,
            })),
            RVal::Builtin(bname) => Err(EvalFlow::TailCall(ValidatedTailCall {
                callee_rval: RVal::Builtin(bname.clone()),
                target: TailCallTarget::Builtin(bname),
                args: tail_args,
            })),
            other @ (RVal::Null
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
            | RVal::WeakRef(_)) => Err(RookError::TailcallNonCallable {
                actual_type: other.typeof_str().to_owned(),
                span: None,
            }
            .into()),
        }
    }

    /// Evaluates NSE, call-stack introspection, and variadic `...` builtins (`call`, `eval`, `do.call`, `match.call`, `sys.*`, `...*`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates frame bounds or call construction errors.
    pub(super) fn eval_nse_stack_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "call" | "eval" | "do.call" | "match.call" => {
                self.eval_call_eval_match_builtin(name, args, env_id)
            }
            "sys.nframe" | "sys.parent" | "parent.frame" | "sys.frame" | "sys.function"
            | "sys.call" => self.eval_sys_frame_family_builtin(name, &args, env_id),
            _ => self.eval_dots_introspect_builtin(name, &args, env_id),
        }
    }

    /// Evaluates `call`, `eval`, `do.call`, and `match.call`.
    ///
    /// # Arguments
    /// * `name` - `"call"`, `"eval"`, `"do.call"`, or `"match.call"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `what`/`args`/`definition`/`call` or evaluation errors.
    fn eval_call_eval_match_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "call" => {
                let fname = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("first argument must be a character string"))?;
                let call_args = args.into_iter().skip(1).collect();
                Ok(EvalOutput::vis(RVal::make_call(
                    RVal::Symbol(fname),
                    call_args,
                )))
            }
            "eval" => {
                let expr = Self::arg_by_tag_or_pos(&args, "expr", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let envir = Self::arg_by_tag_or_pos(&args, "envir", 1)
                    .cloned()
                    .unwrap_or(RVal::Env(env_id));
                let enclos = Self::arg_by_tag_or_pos(&args, "enclos", 2).cloned();
                self.eval_in_envir_or_mask(&expr, &envir, enclos.as_ref(), env_id)
            }
            "do.call" => self.eval_do_call_builtin(&args, env_id),
            _ => {
                let expand_dots = Self::arg_by_tag_or_pos(&args, "expand.dots", 2)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let def_val = if let Some(dv) = Self::arg_by_tag_or_pos(&args, "definition", 0)
                    && !matches!(dv, RVal::Null)
                {
                    dv.clone()
                } else {
                    self.call_stack
                        .last()
                        .map_or(RVal::Null, |f| f.func.clone())
                };
                let raw_call = if let Some(cv) = Self::arg_by_tag_or_pos(&args, "call", 1)
                    && !matches!(cv, RVal::Null)
                {
                    cv.clone()
                } else {
                    self.call_stack
                        .last()
                        .map_or(RVal::Null, |f| f.call_expr.clone())
                };
                Ok(EvalOutput::vis(Self::canonicalize_match_call(
                    &def_val,
                    &raw_call,
                    expand_dots,
                )?))
            }
        }
    }

    /// Evaluates `do.call(what, args, quote = FALSE, envir = parent.frame())`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invoked target [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `what`, non-list `args`, or callee errors.
    fn eval_do_call_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let what = Self::arg_by_tag_or_pos(args, "what", 0)
            .cloned()
            .ok_or_else(|| rt_err("missing 'what' in do.call"))?;
        let arg_list = Self::arg_by_tag_or_pos(args, "args", 1)
            .cloned()
            .ok_or_else(|| rt_err("'args' must be a list"))?;
        let call_env = if let Some(RVal::Env(eid)) = Self::arg_by_tag_or_pos(args, "envir", 3) {
            *eid
        } else {
            env_id
        };
        let RVal::List(lb) = arg_list else {
            return Err(rt_err("second argument must be a list").into());
        };
        let fn_val = self.resolve_fun_arg(what, call_env)?;
        let call_args: Vec<(Option<String>, RVal)> = lb
            .elems
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let tag = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .cloned()
                    .flatten()
                    .filter(|s| !s.is_empty());
                (tag, e.clone())
            })
            .collect();
        self.invoke_evaluated_callable(fn_val, call_args, call_env)
    }

    /// Evaluates `sys.nframe`, `sys.parent`, `parent.frame`, `sys.frame`, `sys.function`, and `sys.call`.
    ///
    /// # Arguments
    /// * `name` - Stack introspection builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates out-of-range stack frame index errors.
    fn eval_sys_frame_family_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "sys.nframe" => {
                let n = i32::try_from(self.call_stack.len()).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(n).unwrap_or(RInteger::ZERO),
                )))
            }
            "sys.parent" => {
                let mut warns = Vec::new();
                let steps = args
                    .first()
                    .and_then(|(_, v)| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(1)
                    .max(1);
                self.flush_warnings(warns, env_id)?;
                let mut cur_num = self.call_stack.len();
                for _ in 0..steps {
                    if cur_num == 0 {
                        break;
                    }
                    cur_num = self
                        .call_stack
                        .get(cur_num.saturating_sub(1))
                        .map_or(0, |f| f.caller_frame_num);
                }
                let p = i32::try_from(cur_num).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(p).unwrap_or(RInteger::ZERO),
                )))
            }
            "parent.frame" => {
                let p_num_out = self.eval_sys_frame_family_builtin("sys.parent", args, env_id)?;
                let mut warns = Vec::new();
                let p_num = to_int_vec(&p_num_out.value, &mut warns)
                    .ok()
                    .and_then(|v| v.first().copied())
                    .and_then(RInteger::to_finite_i32)
                    .unwrap_or(0);
                if p_num <= 0 {
                    Ok(EvalOutput::vis(RVal::Env(Self::GLOBAL_ENV)))
                } else {
                    let idx = usize::try_from(p_num.saturating_sub(1)).unwrap_or(0);
                    let eid = self
                        .call_stack
                        .get(idx)
                        .map_or(Self::GLOBAL_ENV, |f| f.env_id);
                    Ok(EvalOutput::vis(RVal::Env(eid)))
                }
            }
            _ => {
                let mut warns = Vec::new();
                let which = args
                    .first()
                    .and_then(|(_, v)| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(0);
                self.flush_warnings(warns, env_id)?;
                if name == "sys.frame" && which == 0 {
                    return Ok(EvalOutput::vis(RVal::Env(Self::GLOBAL_ENV)));
                }
                let idx = match which.cmp(&0) {
                    core::cmp::Ordering::Equal => self.call_stack.len().checked_sub(1),
                    core::cmp::Ordering::Greater => usize::try_from(which.saturating_sub(1)).ok(),
                    core::cmp::Ordering::Less => {
                        let back = usize::try_from(which.saturating_neg()).unwrap_or(1);
                        self.call_stack.len().checked_sub(back)
                    }
                };
                let Some(frame) = idx.and_then(|i| self.call_stack.get(i)) else {
                    return Err(rt_err("not that many frames on the stack").into());
                };
                let val = match name {
                    "sys.frame" => RVal::Env(frame.env_id),
                    "sys.function" => frame.func.clone(),
                    _ => frame.call_expr.clone(),
                };
                Ok(EvalOutput::vis(val))
            }
        }
    }

    /// Evaluates `...length()`, `...elt(n)`, and `...names()`.
    ///
    /// # Arguments
    /// * `name` - `"...length"`, `"...elt"`, or `"...names"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `...` binding or invalid `...elt` index errors.
    fn eval_dots_introspect_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "...length" => {
                let dots = self.find_dots(env_id)?;
                let len = i32::try_from(dots.len()).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(len).unwrap_or(RInteger::ZERO),
                )))
            }
            "...elt" => {
                let n = self
                    .opt_usize_arg(args.first().map(|(_, v)| v), env_id)?
                    .ok_or_else(|| rt_err("incorrect '...elt' index"))?;
                Ok(EvalOutput::vis(self.eval_dot_elt(env_id, n)?))
            }
            _ => {
                let dots = self.find_dots(env_id)?;
                let any_named = dots
                    .iter()
                    .any(|(t, _)| t.as_ref().is_some_and(|s| !s.is_empty()));
                if !any_named {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let nms = dots
                    .into_iter()
                    .map(|(t, _)| Some(t.unwrap_or_default()))
                    .collect();
                Ok(EvalOutput::vis(RVal::chr_vec(nms)))
            }
        }
    }

    /// Canonicalizes `raw_call` against `def_val`'s formals for `match.call(expand.dots)`.
    ///
    /// # Arguments
    /// * `def_val` - Target [`RVal::Closure`].
    /// * `raw_call` - Originating [`RVal::Call`].
    /// * `expand_dots` - Whether `...` expands inline (`true`) or wraps in `pairlist(...)` (`false`).
    ///
    /// # Returns
    /// Canonicalized [`RVal::Call`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `def_val` or `raw_call` is invalid.
    fn canonicalize_match_call(
        def_val: &RVal,
        raw_call: &RVal,
        expand_dots: bool,
    ) -> FlowResult<RVal> {
        let RVal::Closure(cl) = def_val else {
            return Err(rt_err("invalid 'definition' argument").into());
        };
        let RVal::Call(lc) = raw_call else {
            return Err(rt_err("invalid 'call' argument").into());
        };
        let dots_pos = cl.params.iter().position(|p| p.is_dots);
        let partial_limit = dots_pos.unwrap_or(cl.params.len());
        let mut matched: Vec<Option<RVal>> = vec![None; cl.params.len()];
        let mut used = vec![false; lc.args.len()];

        for (ai, (atag, aexpr)) in lc.args.iter().enumerate() {
            if let Some(t) = atag
                && !t.is_empty()
                && let Some(pi) = cl.params.iter().position(|p| !p.is_dots && p.name == *t)
            {
                let _ = matched.get_mut(pi).map(|slot| *slot = Some(aexpr.clone()));
                let _ = used.get_mut(ai).map(|u| *u = true);
            }
        }
        for (ai, (atag, aexpr)) in lc.args.iter().enumerate() {
            if used.get(ai).copied().unwrap_or(false) {
                continue;
            }
            if let Some(t) = atag
                && !t.is_empty()
                && let Some((pi, _)) =
                    cl.params
                        .iter()
                        .take(partial_limit)
                        .enumerate()
                        .find(|(pi, p)| {
                            matched.get(*pi).and_then(Option::as_ref).is_none()
                                && p.name.starts_with(t)
                        })
            {
                let _ = matched.get_mut(pi).map(|slot| *slot = Some(aexpr.clone()));
                let _ = used.get_mut(ai).map(|u| *u = true);
            }
        }

        let mut next_f: usize = 0;
        let mut dots_items: Vec<(Option<String>, RVal)> = Vec::new();
        for (ai, (atag, aexpr)) in lc.args.iter().enumerate() {
            if used.get(ai).copied().unwrap_or(false) {
                continue;
            }
            if atag.as_ref().is_none_or(String::is_empty) {
                while next_f < partial_limit
                    && matched.get(next_f).and_then(Option::as_ref).is_some()
                {
                    next_f = next_f.saturating_add(1);
                }
                if next_f < partial_limit {
                    let _ = matched
                        .get_mut(next_f)
                        .map(|slot| *slot = Some(aexpr.clone()));
                    next_f = next_f.saturating_add(1);
                    continue;
                }
            }
            dots_items.push((atag.clone(), aexpr.clone()));
        }

        let out_args = assemble_canonical_call_args(&cl.params, &matched, &dots_items, expand_dots);
        Ok(RVal::make_call(lc.head.clone(), out_args))
    }

    /// Evaluates condition & restart builtins (`stop`, `warning`, `message`, `simple*`, `conditionMessage`, `invokeRestart`, `globalCallingHandlers`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates signaled errors or restart jumps.
    pub(super) fn eval_condition_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "globalCallingHandlers" => Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None))),
            "simpleError" | "simpleWarning" | "simpleMessage" => {
                let msg = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let kind = match name {
                    "simpleError" => "error",
                    "simpleWarning" => "warning",
                    _ => "message",
                };
                Ok(EvalOutput::vis(Self::make_condition_obj(
                    msg,
                    vec![name.to_owned(), kind.to_owned(), "condition".to_owned()],
                )))
            }
            "conditionMessage" => {
                let c = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_str(
                    Self::extract_condition_message(c),
                )))
            }
            "stop" => {
                let fallback = Ok(EvalOutput::invis(RVal::Null));
                if let Some((_, first)) = args.first()
                    && self.eval_inherits(first, &[Some("condition".to_owned())], false)
                        == RVal::scalar_bool(true)
                {
                    return self
                        .signal_condition(first.clone(), true, env_id)
                        .and(fallback);
                }
                let msg = Self::concat_condition_args(&args)?;
                let cond = Self::make_condition_obj(
                    msg,
                    vec![
                        "simpleError".to_owned(),
                        "error".to_owned(),
                        "condition".to_owned(),
                    ],
                );
                self.signal_condition(cond, true, env_id).and(fallback)
            }
            "warning" => {
                let msg = Self::concat_condition_args(&args)?;
                self.signal_warning(&msg, env_id)?;
                Ok(EvalOutput::invis(RVal::scalar_str(msg)))
            }
            "message" => {
                let msg = Self::concat_condition_args(&args)?;
                self.signal_message(&msg, env_id)?;
                Ok(EvalOutput::invis(RVal::Null))
            }
            _ => {
                let rname = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("invalid restart name"))?;
                let r_args: Vec<RVal> = args.into_iter().skip(1).map(|(_, v)| v).collect();
                self.invoke_restart_by_name(&rname, r_args)
            }
        }
    }

    /// Concatenates character arguments passed to `stop(...)`, `warning(...)`, or `message(...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    ///
    /// # Returns
    /// Concatenated message string.
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn concat_condition_args(args: &[(Option<String>, RVal)]) -> FlowResult<String> {
        let mut out = String::new();
        for (t, v) in args {
            if matches!(
                t.as_deref(),
                Some("call." | "immediate." | "domain" | "appendLF")
            ) {
                continue;
            }
            for s in to_chr_vec(v)?.into_iter().flatten() {
                out.push_str(&s);
            }
        }
        Ok(out)
    }

    /// Transfers control to the innermost active restart named `rname`.
    ///
    /// # Arguments
    /// * `rname` - Restart name.
    /// * `r_args` - Evaluated arguments passed to restart handler.
    ///
    /// # Returns
    /// Never returns `Ok` (always unwinds with `EvalFlow::RestartJump` or `EvalFlow::Error`).
    ///
    /// # Errors
    /// Returns [`EvalFlow::RestartJump`] when found, or [`EvalFlow::Error`] when no restart matches.
    pub fn invoke_restart_by_name(&self, rname: &str, r_args: Vec<RVal>) -> FlowResult {
        if let Some(entry) = self.restart_stack.iter().rev().find(|r| r.name == rname) {
            return Err(EvalFlow::RestartJump {
                restart_id: entry.id,
                args: r_args,
            });
        }
        Err(rt_err(format!("no 'restart' '{rname}' found")).into())
    }
}

/// Assembles the ordered argument list for `match.call` from matched formals and `...` items.
///
/// # Arguments
/// * `params` - Closure formal parameter list.
/// * `matched` - Matched formal argument expressions.
/// * `dots_items` - Unmatched variadic `...` argument pairs.
/// * `expand_dots` - Whether `...` items expand inline or pack into a `pairlist`.
///
/// # Returns
/// Canonical `(Option<String>, RVal)` call arguments.
#[must_use]
fn assemble_canonical_call_args(
    params: &[FormalSpec],
    matched: &[Option<RVal>],
    dots_items: &[(Option<String>, RVal)],
    expand_dots: bool,
) -> Vec<(Option<String>, RVal)> {
    let mut out_args = Vec::new();
    for (pi, p) in params.iter().enumerate() {
        if p.is_dots {
            if !dots_items.is_empty() {
                if expand_dots {
                    out_args.extend(dots_items.iter().cloned());
                } else {
                    let any_n = dots_items
                        .iter()
                        .any(|(t, _)| t.as_ref().is_some_and(|s| !s.is_empty()));
                    let pl_names = any_n.then(|| {
                        dots_items
                            .iter()
                            .map(|(t, _)| Some(t.clone().unwrap_or_default()))
                            .collect()
                    });
                    let pl = RVal::List(Rc::new(ListBox {
                        elems: dots_items.iter().map(|(_, v)| v.clone()).collect(),
                        is_pairlist: true,
                        is_expr_vec: false,
                        attrs: RAttrs {
                            names: pl_names,
                            ..RAttrs::default()
                        },
                    }));
                    out_args.push((Some("...".to_owned()), pl));
                }
            }
        } else if let Some(Some(expr)) = matched.get(pi)
            && !matches!(expr, RVal::MissingArg)
        {
            out_args.push((Some(p.name.clone()), expr.clone()));
        }
    }
    out_args
}
