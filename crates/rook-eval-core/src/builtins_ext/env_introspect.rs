// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Environment inspection, higher-order combinators (`Map`/`Reduce`/`Filter`), display/output, and core strings.

use crate::coerce::{to_chr_vec, to_int_vec, to_lgl_vec, to_list_elems};
use crate::fast_ir::is_guarded_base_primitive;
use crate::format::{deparse_val, format_rval_for_print};
use crate::oop::is_s3_dotted_binding;
use crate::ports::{FastPlanExecReq, S4DirectDispatchReq};
use crate::subset::eval_subset_single;
use crate::value::{EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err};
use crate::vm::{S3ActiveContext, Vm};
use rook_core::{RInteger, RLogical};
use rook_rt_io::ConnectionTable;
use std::rc::Rc;

impl Vm {
    /// Resolves a function argument (`Closure`, `Builtin`, `Symbol`, or character function name).
    ///
    /// # Arguments
    /// * `fun_arg` - Candidate [`RVal`].
    /// * `env_id` - Lookup environment id.
    ///
    /// # Returns
    /// Callable [`RVal`].
    ///
    /// # Errors
    /// Propagates unbound function errors.
    pub fn resolve_fun_arg(&mut self, fun_arg: RVal, env_id: u32) -> FlowResult<RVal> {
        match fun_arg {
            RVal::Closure(_) | RVal::Builtin(_) => Ok(fun_arg),
            RVal::Symbol(s) => self.lookup_var(env_id, &s, true),
            RVal::Null
            | RVal::MissingArg
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => {
                let fname = to_chr_vec(&fun_arg)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("invalid 'FUN' argument"))?;
                self.lookup_var(env_id, &fname, true)
            }
        }
    }

    /// Resolves `fun_arg` and pre-validates its [`crate::fast_ir::CompiledClosurePlan`] for higher-order loops.
    ///
    /// # Arguments
    /// * `fun_arg` - Candidate function [`RVal`].
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Prepared callable [`RVal`].
    ///
    /// # Errors
    /// Propagates unbound or invalid function errors.
    pub fn resolve_and_prepare_higher_order_fun(
        &mut self,
        fun_arg: RVal,
        env_id: u32,
    ) -> FlowResult<RVal> {
        let mut fun = self.resolve_fun_arg(fun_arg, env_id)?;
        if let RVal::Closure(ref mut cl) = fun {
            let fast = self.domain_ports.fast;
            let _ = fast.upgrade_closure_fast_plan_in_place(self, cl);
        }
        Ok(fun)
    }

    /// Invokes a pre-compiled higher-order callable `fun` with positional element arguments `pos_args`,
    /// entering `exec_fast_plan` directly when eligible.
    ///
    /// # Arguments
    /// * `fun` - Prepared callable returned by [`Self::resolve_and_prepare_higher_order_fun`].
    /// * `pos_args` - Evaluated positional element arguments.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Computed element [`RVal`].
    ///
    /// # Errors
    /// Propagates runtime evaluation errors.
    pub fn invoke_higher_order_positional(
        &mut self,
        fun: &RVal,
        pos_args: Vec<RVal>,
        env_id: u32,
    ) -> FlowResult<RVal> {
        let fast = self.domain_ports.fast;
        if let RVal::Closure(cl) = fun
            && pos_args.len() == cl.params.len()
            && let Some(ref plan) = cl.fast_plan
            && fast.can_enter_fast_plan(self, plan, cl.env_id)
        {
            return Ok(fast
                .exec_fast_plan(
                    self,
                    FastPlanExecReq {
                        cl,
                        plan,
                        matched_args: pos_args,
                        caller_env: env_id,
                        s3_ctx: None,
                    },
                )?
                .value);
        }
        let tagged = pos_args.into_iter().map(|v| (None, v)).collect();
        Ok(self
            .invoke_evaluated_callable(fun.clone(), tagged, env_id)?
            .value)
    }

    /// Evaluates R 4.6 functional combinators `Map`, `Reduce`, and `Filter`.
    ///
    /// # Arguments
    /// * `name` - `"Map"`, `"Reduce"`, or `"Filter"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing-function, coercion, or callback evaluation errors.
    pub(super) fn eval_higher_order_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "Map" => self.eval_map_builtin(args, env_id),
            "Reduce" => self.eval_reduce_builtin(&args, env_id),
            _ => self.eval_filter_builtin(&args, env_id),
        }
    }

    /// Evaluates `Map(f, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Named or unnamed `list` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `f` or callback evaluation errors.
    fn eval_map_builtin(&mut self, args: Vec<(Option<String>, RVal)>, env_id: u32) -> FlowResult {
        let mut fun_opt: Option<RVal> = None;
        let mut data_args: Vec<RVal> = Vec::new();
        for (t, v) in args {
            if fun_opt.is_none() && t.as_deref().is_none_or(|s| s == "f") {
                fun_opt = Some(v);
            } else {
                data_args.push(v);
            }
        }
        let fun_arg = fun_opt.ok_or_else(|| rt_err("argument \"f\" is missing"))?;
        let fun = self.resolve_and_prepare_higher_order_fun(fun_arg, env_id)?;
        if data_args.is_empty() {
            return Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None)));
        }
        let first_names = data_args
            .first()
            .and_then(RVal::attrs)
            .and_then(|a| a.names.clone());
        let mut cols: Vec<Vec<RVal>> = Vec::with_capacity(data_args.len());
        for d in &data_args {
            let elems = to_list_elems(d)?;
            if elems.is_empty() {
                return Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None)));
            }
            cols.push(elems);
        }
        let max_n = cols.iter().map(Vec::len).max().unwrap_or(0);
        let out_names = first_names.filter(|nms| nms.len() == max_n);
        let mut out = Vec::with_capacity(max_n);
        for idx in 0..max_n {
            let mut call_elems = Vec::with_capacity(cols.len());
            for col in &cols {
                let pos = idx.checked_rem(col.len()).unwrap_or(0);
                call_elems.push(col.get(pos).cloned().unwrap_or(RVal::Null));
            }
            out.push(self.invoke_higher_order_positional(&fun, call_elems, env_id)?);
        }
        Ok(EvalOutput::vis(RVal::list_with_names(out, out_names)))
    }

    /// Evaluates `Reduce(f, x, init, right = FALSE, accumulate = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Folded scalar/list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `f`, coercion, or callback evaluation errors.
    fn eval_reduce_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let fun_arg = Self::arg_by_tag_or_pos(args, "f", 0)
            .cloned()
            .ok_or_else(|| rt_err("argument \"f\" is missing"))?;
        let fun = self.resolve_and_prepare_higher_order_fun(fun_arg, env_id)?;
        let x = Self::arg_by_tag_or_pos(args, "x", 1).unwrap_or(&RVal::Null);
        let init_opt = Self::arg_by_tag_or_pos(args, "init", 2)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .cloned();
        let right = Self::arg_by_tag_or_pos(args, "right", 3)
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let accumulate = Self::arg_by_tag_or_pos(args, "accumulate", 4)
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let elems = to_list_elems(x)?;
        if elems.is_empty() {
            return Ok(EvalOutput::vis(init_opt.unwrap_or(RVal::Null)));
        }
        if elems.len() == 1 && init_opt.is_none() {
            return Ok(EvalOutput::vis(
                elems.into_iter().next().unwrap_or(RVal::Null),
            ));
        }
        if right {
            let mut rev_iter = elems.into_iter().rev();
            let mut acc = init_opt.unwrap_or_else(|| rev_iter.next().unwrap_or(RVal::Null));
            let mut rev_history = Vec::new();
            if accumulate {
                rev_history.push(acc.clone());
            }
            for el in rev_iter {
                acc = self.invoke_higher_order_positional(&fun, vec![el, acc], env_id)?;
                if accumulate {
                    rev_history.push(acc.clone());
                }
            }
            if accumulate {
                rev_history.reverse();
                return Ok(EvalOutput::vis(RVal::list_with_names(rev_history, None)));
            }
            return Ok(EvalOutput::vis(acc));
        }
        let mut iter = elems.into_iter();
        let mut acc = init_opt.unwrap_or_else(|| iter.next().unwrap_or(RVal::Null));
        let mut history = Vec::new();
        if accumulate {
            history.push(acc.clone());
        }
        for el in iter {
            acc = self.invoke_higher_order_positional(&fun, vec![acc, el], env_id)?;
            if accumulate {
                history.push(acc.clone());
            }
        }
        if accumulate {
            Ok(EvalOutput::vis(RVal::list_with_names(history, None)))
        } else {
            Ok(EvalOutput::vis(acc))
        }
    }

    /// Evaluates `Filter(f, x)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Filtered container [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `f`, coercion, or callback evaluation errors.
    fn eval_filter_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let fun_arg = Self::arg_by_tag_or_pos(args, "f", 0)
            .cloned()
            .ok_or_else(|| rt_err("argument \"f\" is missing"))?;
        let fun = self.resolve_and_prepare_higher_order_fun(fun_arg, env_id)?;
        let x = Self::arg_by_tag_or_pos(args, "x", 1)
            .cloned()
            .unwrap_or(RVal::Null);
        let elems = to_list_elems(&x)?;
        let mut keep_indices = Vec::with_capacity(elems.len());
        for (idx, el) in elems.into_iter().enumerate() {
            let pred = self.invoke_higher_order_positional(&fun, vec![el], env_id)?;
            let lgl = to_lgl_vec(&pred)?;
            if lgl.first().copied() == Some(RLogical::True) {
                let idx_1 = i32::try_from(idx.saturating_add(1)).unwrap_or(1);
                keep_indices.push(RInteger::from_finite_i32(idx_1).unwrap_or(RInteger::ONE));
            }
        }
        let mut warns = Vec::new();
        let res = eval_subset_single(&x, &[RVal::int_vec(keep_indices)], true, &mut warns)
            .unwrap_or(RVal::Null);
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates core string builtins (`paste`, `paste0`, `substr`, `substring`, `toupper`, `tolower`, `trimws`).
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
    /// Propagates character or integer coercion errors.
    pub(super) fn eval_string_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "paste" | "paste0" => Self::eval_paste_builtin(name == "paste", args),
            "substr" | "substring" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0)
                    .or_else(|| Self::arg_by_tag_or_pos(args, "text", 0))
                    .unwrap_or(&RVal::Null);
                let mut warns = Vec::new();
                let start_1 = Self::arg_by_tag_or_pos(args, "start", 1)
                    .or_else(|| Self::arg_by_tag_or_pos(args, "first", 1))
                    .and_then(|v| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(1)
                    .max(1);
                let stop_1 = Self::arg_by_tag_or_pos(args, "stop", 2)
                    .or_else(|| Self::arg_by_tag_or_pos(args, "last", 2))
                    .and_then(|v| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(1_000_000);
                self.flush_warnings(warns, env_id)?;
                let st_zb = usize::try_from(start_1.saturating_sub(1)).unwrap_or(0);
                let len_take =
                    usize::try_from(stop_1.saturating_sub(start_1).saturating_add(1)).unwrap_or(0);
                let out = to_chr_vec(x)?
                    .into_iter()
                    .map(|opt| {
                        opt.map(|s| s.chars().skip(st_zb).take(len_take).collect::<String>())
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::chr_vec(out)))
            }
            _ => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let out = to_chr_vec(x)?
                    .into_iter()
                    .map(|opt| {
                        opt.map(|s| match name {
                            "toupper" => s.to_uppercase(),
                            "tolower" => s.to_lowercase(),
                            _ => s.trim().to_owned(),
                        })
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::chr_vec(out)))
            }
        }
    }

    /// Evaluates `paste(..., sep = " ", collapse = NULL)` and `paste0(..., collapse = NULL)`.
    ///
    /// # Arguments
    /// * `has_sep` - `true` for `paste`, `false` for `paste0`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    ///
    /// # Returns
    /// Concatenated character [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_paste_builtin(has_sep: bool, args: &[(Option<String>, RVal)]) -> FlowResult {
        let mut sep = if has_sep {
            " ".to_owned()
        } else {
            String::new()
        };
        let mut collapse: Option<String> = None;
        let mut cols: Vec<Vec<Option<String>>> = Vec::new();
        for (t, v) in args {
            match t.as_deref() {
                Some("sep") if has_sep => {
                    sep = to_chr_vec(v)?
                        .first()
                        .cloned()
                        .flatten()
                        .unwrap_or_default();
                }
                Some("collapse") => {
                    if !matches!(v, RVal::Null) {
                        collapse = to_chr_vec(v)?.first().cloned().flatten();
                    }
                }
                _ => cols.push(to_chr_vec(v)?),
            }
        }
        if cols.is_empty() || cols.iter().any(Vec::is_empty) {
            return Ok(EvalOutput::vis(if collapse.is_some() {
                RVal::scalar_str("")
            } else {
                RVal::chr_vec(Vec::new())
            }));
        }
        let max_n = cols.iter().map(Vec::len).max().unwrap_or(0);
        let mut rows = Vec::with_capacity(max_n);
        for r in 0..max_n {
            let row_str = cols
                .iter()
                .map(|c| {
                    c.get(r.checked_rem(c.len()).unwrap_or(0))
                        .and_then(Option::as_deref)
                        .unwrap_or("NA")
                })
                .collect::<Vec<_>>()
                .join(&sep);
            rows.push(row_str);
        }
        if let Some(col_sep) = collapse {
            Ok(EvalOutput::vis(RVal::scalar_str(rows.join(&col_sep))))
        } else {
            Ok(EvalOutput::vis(RVal::chr_vec(
                rows.into_iter().map(Some).collect(),
            )))
        }
    }

    /// Evaluates display and serialization builtins (`print`, `print.default`, `show`, `cat`, `format`, `deparse`, `dput`, `str`).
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
    /// Propagates S3/S4 method or connection write errors.
    pub(super) fn eval_display_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "print" | "print.default" | "show" => self.eval_print_show_builtin(name, args, env_id),
            "cat" => self.eval_cat_builtin(&args),
            "format" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if x.is_object()
                    && let Some((mname, mfn, rem)) =
                        self.find_s3_op_or_group("format", None, &x, env_id)
                {
                    let ctx = S3ActiveContext {
                        generic: "format".to_owned(),
                        method_name: mname,
                        remaining_classes: rem,
                        forwarded_args: args,
                        search_env: env_id,
                    };
                    return self.invoke_s3_method_with_ctx(mfn, ctx);
                }
                Ok(EvalOutput::vis(self.eval_format_builtin(&x)))
            }
            _ => self.eval_deparse_dput_str_builtin(name, args, env_id),
        }
    }

    /// Evaluates `print`, `print.default`, and `show`.
    ///
    /// # Arguments
    /// * `name` - `"print"`, `"print.default"`, or `"show"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invisible receiver [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates S4 `show` or S3 `print` method errors.
    fn eval_print_show_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        if name == "show" {
            let pkg = self.domain_ports.pkg;
            if let Some(out) = pkg.try_dispatch_s4_direct(
                self,
                S4DirectDispatchReq {
                    generic_name: "show",
                    dispatch_args: core::slice::from_ref(&x),
                    forwarded_args: vec![(Some("object".to_owned()), x.clone())],
                    fallback_fn: Some(RVal::Builtin("show".to_owned())),
                    env_id,
                },
            )? {
                return Ok(out);
            }
            if let RVal::S4(ref s4) = x
                && self.ref_classes.contains_key(&s4.class_name)
            {
                return pkg
                    .eval_ref_class_dollar(self, &x, "show")
                    .and_then(|o| self.invoke_evaluated_callable(o.value, Vec::new(), env_id));
            }
            let s = format_rval_for_print(&x);
            self.emit_stdout_str(&format!("{s}\n"));
            return Ok(EvalOutput::invis(x));
        }
        if name == "print.default" {
            let s = format_rval_for_print(&x);
            self.emit_stdout_str(&format!("{s}\n"));
            Ok(EvalOutput::invis(x))
        } else {
            self.eval_print_with_args(x, args, env_id)
        }
    }

    /// Evaluates `cat(..., file = "", sep = " ", fill = FALSE, labels = NULL, append = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion or connection write errors.
    fn eval_cat_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sep = Self::arg_by_tag_or_pos(args, "sep", usize::MAX)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| " ".to_owned());
        let append = Self::arg_by_tag_or_pos(args, "append", usize::MAX)
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let file_opt = Self::arg_by_tag_or_pos(args, "file", usize::MAX)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
        let mut pieces = Vec::new();
        for (t, v) in args {
            if matches!(
                t.as_deref(),
                Some("sep" | "file" | "fill" | "labels" | "append")
            ) {
                continue;
            }
            for s_opt in to_chr_vec(v)? {
                pieces.push(s_opt.unwrap_or_else(|| "NA".to_owned()));
            }
        }
        let rendered = pieces.join(&sep);
        if let Some(fv) = file_opt {
            let is_empty_str = fv.typeof_str() == "character"
                && to_chr_vec(fv)
                    .unwrap_or_default()
                    .first()
                    .and_then(Option::as_deref)
                    .unwrap_or("")
                    .is_empty();
            if is_empty_str
                || self.resolve_connection_rval(fv).ok() == Some(ConnectionTable::stdout_id())
            {
                self.emit_stdout_str(&rendered);
            } else if self.resolve_connection_rval(fv).ok() == Some(ConnectionTable::stderr_id()) {
                if !self.emit_message_str(&rendered) {
                    self.emit_stdout_str(&rendered);
                }
            } else {
                let scoped = self.acquire_scoped_conn(fv, if append { "a" } else { "w" })?;
                let res = self.connections.require_writable(scoped.id).and_then(|wc| {
                    self.connections
                        .write_bytes(wc, rendered.as_bytes(), &mut self.io_host)
                });
                self.release_scoped_conn(scoped);
                res?;
            }
        } else {
            self.emit_stdout_str(&rendered);
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `deparse`, `dput`, and `str`.
    ///
    /// # Arguments
    /// * `name` - `"deparse"`, `"dput"`, or `"str"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Deparsed character vector or invisible `x` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates S3 `str` method or file connection errors.
    fn eval_deparse_dput_str_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        if name == "str"
            && x.is_object()
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("str", None, &x, env_id)
        {
            let ctx = S3ActiveContext {
                generic: "str".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }
        let s = deparse_val(&x);
        if name == "dput" {
            let line = format!("{s}\n");
            if let Some(fv) = Self::arg_by_tag_or_pos(&args, "file", 1)
                .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
            {
                let is_empty = fv.typeof_str() == "character"
                    && to_chr_vec(fv)
                        .unwrap_or_default()
                        .first()
                        .and_then(Option::as_deref)
                        .unwrap_or("")
                        .is_empty();
                if is_empty {
                    self.emit_stdout_str(&line);
                } else {
                    let scoped = self.acquire_scoped_conn(fv, "w")?;
                    let res = self.connections.require_writable(scoped.id).and_then(|wc| {
                        self.connections
                            .write_bytes(wc, line.as_bytes(), &mut self.io_host)
                    });
                    self.release_scoped_conn(scoped);
                    res?;
                }
            } else {
                self.emit_stdout_str(&line);
            }
            Ok(EvalOutput::invis(x))
        } else if name == "str" {
            self.emit_stdout_str(&format!("{s}\n"));
            Ok(EvalOutput::invis(x))
        } else {
            Ok(EvalOutput::vis(RVal::scalar_str(s)))
        }
    }

    /// Evaluates environment and closure inspection builtins (`new.env`, `emptyenv`, `baseenv`, `globalenv`, `environment`, `ls`, `get`, `exists`, `rm`, `formals`, `body`).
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
    /// Propagates invalid environment, locked environment, or missing binding errors.
    pub(super) fn eval_env_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "emptyenv" => Ok(EvalOutput::vis(RVal::Env(Self::EMPTY_ENV))),
            "baseenv" => Ok(EvalOutput::vis(RVal::Env(Self::BASE_ENV))),
            "globalenv" => Ok(EvalOutput::vis(RVal::Env(Self::GLOBAL_ENV))),
            "new.env" => {
                let parent_val = Self::arg_by_tag_or_pos(args, "parent", 1)
                    .cloned()
                    .unwrap_or(RVal::Env(env_id));
                let RVal::Env(pid) = parent_val else {
                    return Err(rt_err("must specify an environment as 'parent'").into());
                };
                Ok(EvalOutput::vis(RVal::Env(self.alloc_env(Some(pid)))))
            }
            "environment" => {
                let fun_opt = args.first().map(|(_, v)| v);
                match fun_opt {
                    None | Some(RVal::Null) => Ok(EvalOutput::vis(RVal::Env(env_id))),
                    Some(RVal::Closure(cl)) => Ok(EvalOutput::vis(RVal::Env(cl.env_id))),
                    Some(v) => Ok(EvalOutput::vis(
                        v.attrs()
                            .and_then(|a| a.custom.get(".Environment").cloned())
                            .unwrap_or(RVal::Null),
                    )),
                }
            }
            "ls" => self.eval_ls_builtin(args, env_id),
            "get" | "exists" => self.eval_get_or_exists_builtin(name == "exists", args, env_id),
            "rm" => self.eval_rm_builtin(args, env_id),
            "formals" => {
                let fn_v = args.first().map_or(&RVal::Null, |(_, v)| v);
                let RVal::Closure(cl) = fn_v else {
                    return Ok(EvalOutput::vis(RVal::Null));
                };
                if cl.params.is_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let names = Some(cl.params.iter().map(|p| Some(p.name.clone())).collect());
                let elems = cl
                    .params
                    .iter()
                    .map(|p| {
                        p.default_expr
                            .clone()
                            .unwrap_or(RVal::Symbol(String::new()))
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: true,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names,
                        ..RAttrs::default()
                    },
                }))))
            }
            _ => {
                let fn_v = args.first().map_or(&RVal::Null, |(_, v)| v);
                let out = if let RVal::Closure(cl) = fn_v {
                    cl.body.clone()
                } else {
                    RVal::Null
                };
                Ok(EvalOutput::vis(out))
            }
        }
    }

    /// Evaluates `ls(name, all.names = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Sorted character vector of binding names [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid environment specification errors.
    fn eval_ls_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        let target_eid = match Self::arg_by_tag_or_pos(args, "envir", 0)
            .or_else(|| Self::arg_by_tag_or_pos(args, "name", 0))
        {
            None => env_id,
            Some(spec) => pkg.resolve_env_or_search_arg(self, spec)?,
        };
        pkg.ensure_attached_std_hydrated(self, target_eid);
        let all_names = Self::arg_by_tag_or_pos(args, "all.names", 1)
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let mut keys: Vec<Option<String>> = usize::try_from(target_eid)
            .ok()
            .and_then(|i| self.envs.get(i))
            .map_or_default(|e| {
                e.bindings
                    .keys()
                    .filter(|k| all_names || !k.starts_with('.'))
                    .cloned()
                    .map(Some)
                    .collect()
            });
        keys.sort();
        Ok(EvalOutput::vis(RVal::chr_vec(keys)))
    }

    /// Evaluates `get(x, envir, inherits, mode)` (`is_exists = false`) and `exists(...)` (`is_exists = true`).
    ///
    /// # Arguments
    /// * `is_exists` - `true` for `exists`, `false` for `get`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Bound [`RVal`] or logical presence scalar [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid symbol/environment or unbound object errors (`get`).
    fn eval_get_or_exists_builtin(
        &mut self,
        is_exists: bool,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        let x_v = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let sym = to_chr_vec(x_v)?
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("invalid first argument"))?;
        let start_eid = match Self::arg_by_tag_or_pos(args, "envir", 1) {
            None => env_id,
            Some(spec) => pkg.resolve_env_or_search_arg(self, spec)?,
        };
        pkg.ensure_attached_std_hydrated(self, start_eid);
        let inherits = Self::arg_by_tag_or_pos(args, "inherits", 2)
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(true);
        let mode_str = Self::arg_by_tag_or_pos(args, "mode", 3)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "any".to_owned());
        let fn_only = mode_str == "function";

        let mut cur = Some(start_eid);
        while let Some(eid) = cur {
            let has_key = usize::try_from(eid)
                .ok()
                .and_then(|i| self.envs.get(i))
                .is_some_and(|e| e.bindings.contains_key(&sym));
            let parent_opt = usize::try_from(eid)
                .ok()
                .and_then(|i| self.envs.get(i))
                .and_then(|e| e.parent);
            if has_key {
                let val = self.lookup_var(eid, &sym, false)?;
                if !fn_only || matches!(val, RVal::Closure(_) | RVal::Builtin(_)) {
                    return if is_exists {
                        Ok(EvalOutput::vis(RVal::scalar_bool(true)))
                    } else {
                        Ok(EvalOutput::vis(val))
                    };
                }
            }
            cur = if inherits { parent_opt } else { None };
        }
        if is_exists {
            Ok(EvalOutput::vis(RVal::scalar_bool(false)))
        } else {
            Err(rt_err(format!("object '{sym}' not found")).into())
        }
    }

    /// Evaluates `rm(..., envir = ...)` bumping S3 and base-guard epochs when applicable.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates sealed/locked environment errors.
    fn eval_rm_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let pkg = self.domain_ports.pkg;
        let target_eid = match Self::arg_by_tag_or_pos(args, "envir", usize::MAX) {
            None => env_id,
            Some(spec) => pkg.resolve_env_or_search_arg(self, spec)?,
        };
        pkg.check_env_mutable(self, target_eid, "<rm>")?;
        let idx = usize::try_from(target_eid).unwrap_or(usize::MAX);
        if self.envs.get(idx).is_some_and(|e| e.is_locked) {
            return Err(rt_err("cannot remove bindings from a locked environment").into());
        }
        let mut to_remove = Vec::new();
        for (t, v) in args {
            if t.as_deref() == Some("envir") {
                continue;
            }
            for s in to_chr_vec(v)?.into_iter().flatten() {
                to_remove.push(s);
            }
        }
        let mut bump_s3 = false;
        let mut bump_base = false;
        if let Some(env) = self.envs.get_mut(idx) {
            for k in to_remove {
                let _ = env.locked_bindings.remove(&k);
                if env.bindings.remove(&k).is_some() {
                    if is_s3_dotted_binding(&k) {
                        bump_s3 = true;
                    }
                    if is_guarded_base_primitive(&k) {
                        bump_base = true;
                    }
                }
            }
        }
        if bump_s3 {
            self.s3_dispatch_epoch.bump();
        }
        if bump_base {
            self.base_guard_epoch.bump();
        }
        Ok(EvalOutput::invis(RVal::Null))
    }
}
