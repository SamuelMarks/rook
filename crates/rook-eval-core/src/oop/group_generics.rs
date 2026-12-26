// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! S3 `Ops` double-dispatch, group generics, `print`, and conditions (`rook-eval-core::oop::group_generics`).

use super::{S3OpCacheProbe, S3OpCacheSlot};
use crate::format::format_rval_for_print;
use crate::ports::S4DirectDispatchReq;
use crate::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal};
use crate::vm::{S3ActiveContext, Vm};
use std::collections::BTreeMap;
use std::rc::Rc;

impl Vm {
    /// Resolves `<op>.<cls>` or `<group>.<cls>` for `obj`, using [`super::S3MethodCache`] when single-class.
    ///
    /// # Arguments
    /// * `op` - Specific primitive name (e.g. `"sqrt"`, `"+"`, `"sum"`, `"Re"`).
    /// * `group` - Optional static S3 group name (`"Math"`, `"Ops"`, `"Summary"`, `"Complex"`).
    /// * `obj` - Candidate S3 object (`obj.is_object() == true`).
    /// * `env` - Caller environment id.
    ///
    /// # Returns
    /// `Some((method_name, method_fn, remaining_classes))` when found.
    #[must_use]
    pub fn find_s3_op_or_group(
        &mut self,
        op: &str,
        group: Option<&'static str>,
        obj: &RVal,
        env: u32,
    ) -> Option<(String, RVal, Vec<String>)> {
        if !self.val_is_object(obj) || matches!(obj, RVal::S4(_)) {
            return None;
        }
        let single_cls_opt = self
            .val_attrs(obj)
            .and_then(|a| a.class.as_deref())
            .and_then(|s| {
                if let [one] = s {
                    Some(one.clone())
                } else {
                    None
                }
            });
        if let Some(ref single_cls) = single_cls_opt {
            let eff_env = self.effective_s3_search_env(env);
            let cur_epoch = self.s3_dispatch_epoch;
            if let S3OpCacheProbe::Hit(cached) = self
                .s3_cache
                .probe_op(cur_epoch, op, group, single_cls, eff_env)
            {
                return cached;
            }
            let resolved = if let Some((mname, mfn)) = self.find_s3_method(op, single_cls, eff_env)
            {
                Some((mname, mfn, vec![single_cls.clone()]))
            } else if let Some(grp) = group
                && let Some((mname, mfn)) = self.find_s3_method(grp, single_cls, eff_env)
            {
                Some((mname, mfn, vec![single_cls.clone()]))
            } else {
                None
            };
            self.s3_cache.insert_op(S3OpCacheSlot {
                epoch: cur_epoch,
                search_env: eff_env,
                op: op.to_owned(),
                group,
                class_name: single_cls.clone(),
                resolved: resolved.clone(),
            });
            return resolved;
        }

        let classes = self
            .val_attrs(obj)
            .and_then(|a| a.class.clone())
            .unwrap_or_default();
        for (i, cls) in classes.iter().enumerate() {
            if let Some((mname, mfn)) = self.find_s3_method(op, cls, env) {
                return Some((mname, mfn, classes.get(i..).unwrap_or_default().to_vec()));
            }
            if let Some(grp) = group
                && let Some((mname, mfn)) = self.find_s3_method(grp, cls, env)
            {
                return Some((mname, mfn, classes.get(i..).unwrap_or_default().to_vec()));
            }
        }
        None
    }

    /// Attempts S3 `Ops` double-dispatch on `(lhs, rhs)`, warning and returning `None` on method conflict.
    ///
    /// # Arguments
    /// * `op` - Binary operator (`"+"`, `"-"`, `"=="`, etc.).
    /// * `lhs` - Left operand.
    /// * `rhs` - Right operand.
    /// * `env` - Caller environment id.
    ///
    /// # Returns
    /// `Ok(Some(EvalOutput))` if dispatched, `Ok(None)` if unclassed or incompatible fallback.
    ///
    /// # Errors
    /// Propagates evaluation flows from method execution or warning handlers.
    pub fn try_s3_binary_ops(
        &mut self,
        op: &str,
        lhs: &RVal,
        rhs: &RVal,
        env: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        let pkg_port = self.domain_ports.pkg;
        if (matches!(lhs, RVal::S4(_)) || matches!(rhs, RVal::S4(_)))
            && let Some(out) = pkg_port.try_dispatch_s4_direct(
                self,
                S4DirectDispatchReq {
                    generic_name: op,
                    dispatch_args: &[lhs.clone(), rhs.clone()],
                    forwarded_args: vec![(None, lhs.clone()), (None, rhs.clone())],
                    fallback_fn: Some(RVal::Builtin(op.to_owned())),
                    env_id: env,
                },
            )?
        {
            return Ok(Some(out));
        }
        let left_hit = self.find_s3_op_or_group(op, Some("Ops"), lhs, env);
        let right_hit = self.find_s3_op_or_group(op, Some("Ops"), rhs, env);
        let chosen = match (left_hit, right_hit) {
            (None, None) => {
                if !matches!(lhs, RVal::S4(_))
                    && !matches!(rhs, RVal::S4(_))
                    && let Some(out) = pkg_port.try_dispatch_s4_direct(
                        self,
                        S4DirectDispatchReq {
                            generic_name: op,
                            dispatch_args: &[lhs.clone(), rhs.clone()],
                            forwarded_args: vec![(None, lhs.clone()), (None, rhs.clone())],
                            fallback_fn: Some(RVal::Builtin(op.to_owned())),
                            env_id: env,
                        },
                    )?
                {
                    return Ok(Some(out));
                }
                return Ok(None);
            }
            (Some(left_m), None) => left_m,
            (None, Some(right_m)) => right_m,
            (Some(left_m), Some(right_m)) => {
                if left_m.0 == right_m.0
                    || (matches!(op, "+" | "-")
                        && matches!(left_m.0.as_str(), "Ops.Date" | "Ops.POSIXt")
                        && right_m.0 == "Ops.difftime")
                {
                    left_m
                } else if matches!(op, "+" | "-")
                    && left_m.0 == "Ops.difftime"
                    && matches!(right_m.0.as_str(), "Ops.Date" | "Ops.POSIXt")
                {
                    right_m
                } else {
                    self.signal_warning(
                        &format!(
                            "Incompatible methods (\"{}\", \"{}\") for \"{op}\"",
                            left_m.0, right_m.0
                        ),
                        env,
                    )?;
                    return Ok(None);
                }
            }
        };
        let args = vec![(None, lhs.clone()), (None, rhs.clone())];
        let ctx = S3ActiveContext {
            generic: op.to_owned(),
            method_name: chosen.0,
            remaining_classes: chosen.2,
            forwarded_args: args,
            search_env: env,
        };
        Ok(Some(self.invoke_s3_method_with_ctx(chosen.1, ctx)?))
    }

    /// Renders `print(val)` (dispatching `print.<cls>` for S3 objects when defined) to `self.stdout`.
    ///
    /// # Arguments
    /// * `val` - Value to print.
    /// * `env` - Active environment id.
    ///
    /// # Returns
    /// Invisible `val` (`EvalOutput::invis(val)`).
    ///
    /// # Errors
    /// Propagates errors from custom S3 `print.<cls>` methods.
    pub fn eval_print(&mut self, val: RVal, env: u32) -> FlowResult {
        let single_arg = vec![(None, val.clone())];
        self.eval_print_with_args(val, single_arg, env)
    }

    /// Renders `print(val, ...)` forwarding extra evaluated arguments to S3 `print.<cls>` methods.
    ///
    /// # Arguments
    /// * `val` - Primary value to print.
    /// * `forwarded_args` - Evaluated `(optional_tag, RVal)` call arguments.
    /// * `env` - Active environment id.
    ///
    /// # Returns
    /// Invisible `val` (`EvalOutput::invis(val)`).
    ///
    /// # Errors
    /// Propagates errors from custom S3 `print.<cls>` methods.
    pub fn eval_print_with_args(
        &mut self,
        val: RVal,
        forwarded_args: Vec<(Option<String>, RVal)>,
        env: u32,
    ) -> FlowResult {
        let pkg_port = self.domain_ports.pkg;
        if let RVal::S4(ref s4) = val {
            if let Some(out) = pkg_port.try_dispatch_s4_direct(
                self,
                S4DirectDispatchReq {
                    generic_name: "show",
                    dispatch_args: core::slice::from_ref(&val),
                    forwarded_args: vec![(Some("object".to_owned()), val.clone())],
                    fallback_fn: Some(RVal::Builtin("show".to_owned())),
                    env_id: env,
                },
            )? {
                let _ = out;
                return Ok(EvalOutput::invis(val));
            }
            if self.ref_classes.contains_key(&s4.class_name) {
                return pkg_port
                    .eval_ref_class_dollar(self, &val, "show")
                    .and_then(|o| self.invoke_evaluated_callable(o.value, Vec::new(), env))
                    .map(|_| EvalOutput::invis(val));
            }
        }
        if self.val_is_object(&val)
            && !matches!(val, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("print", None, &val, env)
        {
            let ctx = S3ActiveContext {
                generic: "print".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args,
                search_env: env,
            };
            let _ = self.invoke_s3_method_with_ctx(mfn, ctx)?;
            return Ok(EvalOutput::invis(val));
        }
        let text = format_rval_for_print(&val);
        self.emit_stdout_str(&format!("{text}\n"));
        Ok(EvalOutput::invis(val))
    }

    /// Formats `format(val)` into a `character` vector (splitting lines for closures).
    ///
    /// # Arguments
    /// * `val` - Input [`RVal`].
    ///
    /// # Returns
    /// Character [`RVal`].
    #[must_use]
    pub fn eval_format_builtin(&self, val: &RVal) -> RVal {
        match val {
            RVal::Closure(_) | RVal::Builtin(_) => {
                let s = format_rval_for_print(val);
                RVal::chr_vec(s.lines().map(|l| Some(l.to_owned())).collect())
            }
            RVal::List(lb) => RVal::chr_vec(
                lb.elems
                    .iter()
                    .map(|e| Some(format_rval_for_print(e)))
                    .collect(),
            ),
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::Call(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => {
                let s = format_rval_for_print(val);
                RVal::scalar_str(s)
            }
        }
    }

    /// Builds a structured S3 condition object (`list(message = msg, call = NULL)` with `class`).
    ///
    /// # Arguments
    /// * `msg` - Condition message.
    /// * `classes` - S3 class hierarchy (e.g. `["simpleError", "error", "condition"]`).
    ///
    /// # Returns
    /// Condition [`RVal::List`].
    #[must_use]
    pub fn make_condition_obj(msg: impl Into<String>, classes: Vec<String>) -> RVal {
        RVal::List(Rc::new(ListBox {
            elems: vec![RVal::scalar_str(msg), RVal::Null],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("message".to_owned()), Some("call".to_owned())]),
                class: Some(classes),
                dim: None,
                dimnames: None,
                custom: BTreeMap::new(),
            },
        }))
    }

    /// Extracts `conditionMessage(cond)` from a condition object.
    ///
    /// # Arguments
    /// * `cond` - Condition `list` [`RVal`].
    ///
    /// # Returns
    /// Message string (`""` if absent).
    #[must_use]
    pub fn extract_condition_message(cond: &RVal) -> String {
        if let RVal::List(lb) = cond
            && let Some(nms) = &lb.attrs.names
            && let Some(pos) = nms.iter().position(|n| n.as_deref() == Some("message"))
            && let Some(RVal::Atomic(vb)) = lb.elems.get(pos)
            && let AtomicStorage::Character(chrs) = &vb.storage
            && let Some(Some(s)) = chrs.first()
        {
            return s.clone();
        }
        String::new()
    }
}
