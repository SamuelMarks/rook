// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Member/slot extraction (`$`, `@`) and zero-copy single-owner COW assignment (`<-`, `<<-`).

use super::{S3ActiveContext, Vm};
use crate::coerce::to_chr_vec;
use crate::subset::{apply_subassign_double, apply_subassign_single, match_name_index};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, LangCall, RVal, S4Box, rt_err};
use std::rc::Rc;

impl Vm {
    /// Evaluates `base$field` (S4/RefClass, S3 `$.<cls>`, exact on `Env`, partial prefix on `List`).
    ///
    /// # Arguments
    /// * `args` - `[base_expr, field_sym_or_str]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Extracted [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] when `$` is applied to an unclassed atomic vector.
    pub(super) fn eval_dollar_op(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let base_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let field_name = match args.get(1).map(|(_, v)| v) {
            Some(RVal::Symbol(s)) => s.clone(),
            Some(v) => to_chr_vec(v)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default(),
            None => String::new(),
        };
        let base = self.eval_expr(base_expr, env_id)?.value;

        if let RVal::S4(ref s4) = base {
            if let Some(out) = self.try_dispatch_s4_direct(
                "$",
                &[base.clone(), RVal::scalar_str(field_name.clone())],
                vec![
                    (None, base.clone()),
                    (None, RVal::scalar_str(field_name.clone())),
                ],
                None,
                env_id,
            )? {
                return Ok(out);
            }
            if self.ref_classes.contains_key(&s4.class_name) {
                return self.eval_ref_class_dollar(&base, &field_name);
            }
        }

        if self.val_is_object(&base)
            && !matches!(base, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("$", None, &base, env_id)
        {
            let ctx = S3ActiveContext {
                generic: "$".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: vec![(None, base), (None, RVal::scalar_str(field_name))],
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }

        match base {
            RVal::Null => Ok(EvalOutput::vis(RVal::Null)),
            RVal::Env(eid) => {
                let has_exact = usize::try_from(eid)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .is_some_and(|e| e.bindings.contains_key(&field_name));
                if has_exact {
                    Ok(EvalOutput::vis(self.lookup_var(eid, &field_name, false)?))
                } else {
                    Ok(EvalOutput::vis(RVal::Null))
                }
            }
            RVal::List(lb) => {
                if let Some(elem) = lb
                    .attrs
                    .names
                    .as_deref()
                    .and_then(|nms| match_name_index(nms, &field_name, false))
                    .and_then(|pos| lb.elems.get(pos))
                {
                    return Ok(EvalOutput::vis(elem.clone()));
                }
                Ok(EvalOutput::vis(RVal::Null))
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
            | RVal::WeakRef(_) => Err(rt_err("$ operator is invalid for atomic vectors").into()),
        }
    }

    /// Evaluates `obj@slot` S4 / S7 slot extraction.
    ///
    /// # Arguments
    /// * `args` - `[obj_expr, slot_sym]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Slot value [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] if `obj` is not S4/S7 or `slot` does not exist.
    pub(super) fn eval_slot_op(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let obj_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let sname = match args.get(1).map(|(_, v)| v) {
            Some(RVal::Symbol(s)) => s.clone(),
            Some(v) => to_chr_vec(v)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default(),
            None => String::new(),
        };
        let obj = self.eval_expr(obj_expr, env_id)?.value;
        if let RVal::S4(s4) = obj {
            let Some(val) = s4.slots.get(&sname) else {
                return Err(rt_err(format!("no slot of name \"{sname}\" for this object")).into());
            };
            return Ok(EvalOutput::vis(val.clone()));
        }
        if obj.is_object() {
            if let Some((mname, mfn, rem)) = self.find_s3_op_or_group("@", None, &obj, env_id) {
                let ctx = S3ActiveContext {
                    generic: "@".to_owned(),
                    method_name: mname,
                    remaining_classes: rem,
                    forwarded_args: vec![(None, obj), (None, RVal::scalar_str(sname))],
                    search_env: env_id,
                };
                return self.invoke_s3_method_with_ctx(mfn, ctx);
            }
            if self.class_of(&obj).iter().any(|c| c == "S7_object") {
                let Some(val) = obj.attrs().and_then(|a| a.custom.get(&sname)).cloned() else {
                    return Err(rt_err(format!(
                        "no property of name \"{sname}\" for this S7 object"
                    ))
                    .into());
                };
                return Ok(EvalOutput::vis(val));
            }
        }
        Err(rt_err("trying to get slot from an object of a basic class").into())
    }

    /// Evaluates `<-` / `<<-` including single-owner zero-copy mutations and GNU R's nested replacement.
    ///
    /// # Arguments
    /// * `args` - `[lhs_target, rhs_expr]`.
    /// * `is_super` - `true` for `<<-`, `false` for `<-`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invisible `rhs` value (`EvalOutput::invis(rhs)`).
    ///
    /// # Errors
    /// Propagates evaluation or invalid-target errors.
    pub(super) fn eval_assignment(
        &mut self,
        args: &[(Option<String>, RVal)],
        is_super: bool,
        env_id: u32,
    ) -> FlowResult {
        let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let rhs_val = self.eval_expr(rhs_expr, env_id)?.value;
        self.assign_to_target(lhs, rhs_val.clone(), is_super, env_id)?;
        Ok(EvalOutput::invis(rhs_val))
    }

    /// Recursively assigns `rhs_val` into `lhs` (`Symbol`, string name, or complex replacement `Call`).
    ///
    /// # Arguments
    /// * `lhs` - Target expression.
    /// * `rhs_val` - Already-evaluated RHS value.
    /// * `is_super` - `true` for `<<-` at the base variable binding.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `Ok(())` once the base binding or environment is mutated.
    ///
    /// # Errors
    /// Propagates setter or invalid-LHS errors.
    fn assign_to_target(
        &mut self,
        lhs: &RVal,
        rhs_val: RVal,
        is_super: bool,
        env_id: u32,
    ) -> FlowResult<()> {
        match lhs {
            RVal::Symbol(name) => {
                if is_super {
                    self.super_set_var_checked(env_id, name.clone(), rhs_val)
                } else {
                    self.write_var_checked(env_id, name.clone(), rhs_val)
                }
            }
            RVal::Atomic(vb) => {
                if let AtomicStorage::Character(chrs) = &vb.storage
                    && let [Some(name)] = chrs.as_slice()
                {
                    return if is_super {
                        self.super_set_var_checked(env_id, name.clone(), rhs_val)
                    } else {
                        self.write_var_checked(env_id, name.clone(), rhs_val)
                    };
                }
                Err(rt_err("invalid (do_set) left-hand side to assignment").into())
            }
            RVal::Call(lc) => {
                let RVal::Symbol(ref fn_name) = lc.head else {
                    return Err(rt_err("invalid function in complex assignment").into());
                };
                let Some((_, inner_target)) = lc.args.first() else {
                    return Err(rt_err("invalid complex assignment target").into());
                };
                if self.try_assign_env_or_refclass_member(
                    lc,
                    fn_name,
                    inner_target,
                    &rhs_val,
                    env_id,
                )? {
                    return Ok(());
                }
                if self.try_assign_single_owner_in_place(
                    lhs,
                    lc,
                    fn_name,
                    &rhs_val,
                    (is_super, env_id),
                )? {
                    return Ok(());
                }
                self.assign_via_setter_call(
                    lhs,
                    (lc, fn_name, inner_target),
                    rhs_val,
                    is_super,
                    env_id,
                )
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => {
                Err(rt_err("invalid (do_set) left-hand side to assignment").into())
            }
        }
    }

    /// Directly mutates `env$key <- rhs`, `env[[key]] <- rhs`, or `ref_inst$field <- rhs` when unoverridden.
    ///
    /// # Arguments
    /// * `lc` - Complex assignment LHS [`LangCall`].
    /// * `fn_name` - Validated LHS head symbol name.
    /// * `inner_target` - First LHS argument expression.
    /// * `rhs_val` - Replacement [`RVal`].
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `Ok(true)` if handled directly on the environment/reference instance, `Ok(false)` otherwise.
    ///
    /// # Errors
    /// Propagates invalid environment subscript or locked-field errors.
    fn try_assign_env_or_refclass_member(
        &mut self,
        lc: &LangCall,
        fn_name: &str,
        inner_target: &RVal,
        rhs_val: &RVal,
        env_id: u32,
    ) -> FlowResult<bool> {
        if fn_name != "$" && fn_name != "[[" {
            return Ok(false);
        }
        let extra_raw = lc.args.get(1..).unwrap_or_default();
        let recv = self.eval_expr(inner_target, env_id)?.value;

        if fn_name == "$"
            && let RVal::S4(ref s4) = recv
            && self.ref_classes.contains_key(&s4.class_name)
            && !self.has_s4_method_for_receiver("$<-", &recv)
        {
            let key = match extra_raw.first().map(|(_, v)| v) {
                Some(RVal::Symbol(s)) => s.clone(),
                Some(v) => to_chr_vec(v)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default(),
                None => String::new(),
            };
            self.assign_ref_class_field(&recv, &key, rhs_val.clone())?;
            return Ok(true);
        }

        let RVal::Env(eid) = recv else {
            return Ok(false);
        };
        let has_env_s3_setter = self.val_is_object(&recv)
            && self
                .find_s3_op_or_group(&format!("{fn_name}<-"), None, &recv, env_id)
                .is_some();
        if has_env_s3_setter {
            return Ok(false);
        }
        let key = if fn_name == "$" {
            match extra_raw.first().map(|(_, v)| v) {
                Some(RVal::Symbol(s)) => s.clone(),
                Some(v) => to_chr_vec(v)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default(),
                None => String::new(),
            }
        } else {
            let kv = extra_raw
                .first()
                .map(|(_, expr)| self.eval_expr(expr, env_id).map(|o| o.value))
                .transpose()?
                .unwrap_or(RVal::Null);
            if kv.typeof_str() != "character" || kv.r_len_u64() != 1 {
                return Err(rt_err("wrong args for environment subassignment").into());
            }
            to_chr_vec(&kv)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("wrong args for environment subassignment"))?
        };
        self.write_var_checked(eid, key, rhs_val.clone())?;
        Ok(true)
    }

    /// Executes zero-copy single-owner in-place `[<-`, `[[<-`, `$<-`, and `@<-` when `inner_target` is a `Symbol`.
    ///
    /// # Arguments
    /// * `lhs` - Full LHS call [`RVal`] (for `tracemem` `srcref` reporting).
    /// * `lc` - Parsed LHS [`LangCall`].
    /// * `fn_name` - Validated LHS head symbol name.
    /// * `rhs_val` - Evaluated replacement [`RVal`].
    /// * `scope` - `(is_super, env_id)` super-assignment flag and caller environment id.
    ///
    /// # Returns
    /// `Ok(true)` if mutated in place, `Ok(false)` when custom S3/S4/active-binding dispatch is required.
    ///
    /// # Errors
    /// Propagates subscript, lock, or slot-type errors.
    fn try_assign_single_owner_in_place(
        &mut self,
        lhs: &RVal,
        lc: &LangCall,
        fn_name: &str,
        rhs_val: &RVal,
        scope: (bool, u32),
    ) -> FlowResult<bool> {
        let (is_super, env_id) = scope;
        let Some((_, RVal::Symbol(var_name))) = lc.args.first() else {
            return Ok(false);
        };
        if !matches!(fn_name, "[" | "[[" | "$" | "@") {
            return Ok(false);
        }
        let target_env = self.find_binding_env(env_id, var_name, is_super);
        self.check_binding_writable(target_env, var_name)?;
        if self.is_active_binding_in_env(target_env, var_name) {
            return Ok(false);
        }

        let current_peek = self.lookup_var(target_env, var_name, false)?;
        let setter_name = format!("{fn_name}<-");
        let has_custom_s4_setter = matches!(current_peek, RVal::S4(_))
            && self.has_s4_method_for_receiver(&setter_name, &current_peek);
        let s3_setter = if self.val_is_object(&current_peek) && !matches!(current_peek, RVal::S4(_))
        {
            self.find_s3_op_or_group(&setter_name, None, &current_peek, env_id)
        } else {
            None
        };
        let is_builtin_df_setter = s3_setter.as_ref().is_some_and(|(_, mfn, _)| {
            matches!(
                mfn,
                RVal::Builtin(b)
                    if matches!(b.as_str(), "$<-.data.frame" | "[[<-.data.frame" | "[<-.data.frame")
            )
        });
        if (s3_setter.is_some() && !is_builtin_df_setter) || has_custom_s4_setter {
            return Ok(false);
        }
        drop(current_peek);

        let extra_raw = lc.args.get(1..).unwrap_or_default();
        let eval_extras = self.eval_subassign_extras(fn_name, extra_raw, env_id)?;
        let mut owned_val = self
            .take_eager_var(target_env, var_name)
            .unwrap_or(RVal::Null);
        let old_addr = owned_val.tracemem_addr();
        let prev_cow = self.cow_copies;
        let op_res = self.apply_in_place_subassign_op(
            fn_name,
            is_builtin_df_setter,
            &mut owned_val,
            &eval_extras,
            rhs_val,
        );
        if self.cow_copies > prev_cow {
            self.on_cow_copy_observed(old_addr, &owned_val, lhs);
        }
        self.set_var(target_env, var_name.clone(), owned_val);
        let warns = op_res?;
        self.flush_warnings(warns, env_id)?;
        Ok(true)
    }

    /// Evaluates subscript/member selector arguments prior to detaching the target binding.
    ///
    /// # Arguments
    /// * `fn_name` - `"["`, `"[["`, `"$"`, or `"@"`.
    /// * `extra_raw` - Raw selector `(optional_tag, RVal)` slice.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Evaluated selector [`RVal`]s.
    ///
    /// # Errors
    /// Propagates selector evaluation errors.
    fn eval_subassign_extras(
        &mut self,
        fn_name: &str,
        extra_raw: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<Vec<RVal>> {
        if fn_name == "$" || fn_name == "@" {
            let key = match extra_raw.first().map(|(_, v)| v) {
                Some(RVal::Symbol(s)) => s.clone(),
                Some(v) => to_chr_vec(&self.eval_expr(v, env_id)?.value)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default(),
                None => String::new(),
            };
            return Ok(vec![RVal::scalar_str(key)]);
        }
        let mut ex = Vec::with_capacity(extra_raw.len());
        for (_, ea) in extra_raw {
            if matches!(ea, RVal::MissingArg) {
                ex.push(RVal::MissingArg);
            } else {
                ex.push(self.eval_expr(ea, env_id)?.value);
            }
        }
        Ok(ex)
    }

    /// Applies the single-owner in-place subassignment kernel to `owned_val`.
    ///
    /// # Arguments
    /// * `fn_name` - `"["`, `"[["`, `"$"`, or `"@"`.
    /// * `is_builtin_df_setter` - Whether `owned_val` uses built-in `data.frame` subassignment.
    /// * `owned_val` - Detached target [`RVal`] (`Rc::strong_count == 1` when unaliased).
    /// * `eval_extras` - Evaluated subscript/field selectors.
    /// * `rhs_val` - Replacement [`RVal`].
    ///
    /// # Returns
    /// Collected static warnings emitted during subassignment.
    ///
    /// # Errors
    /// Propagates bounds, recycling, or S4 slot validation errors.
    fn apply_in_place_subassign_op(
        &mut self,
        fn_name: &str,
        is_builtin_df_setter: bool,
        owned_val: &mut RVal,
        eval_extras: &[RVal],
        rhs_val: &RVal,
    ) -> FlowResult<Vec<&'static str>> {
        let mut warns = Vec::new();
        if is_builtin_df_setter {
            let data = self.domain_ports.data;
            if fn_name == "[" {
                data.subassign_single_data_frame_in_place(
                    owned_val,
                    eval_extras,
                    rhs_val,
                    &mut self.cow_copies,
                )?;
            } else {
                let idx0 = eval_extras.first().unwrap_or(&RVal::Null);
                data.assign_column_in_place(owned_val, idx0, rhs_val, &mut self.cow_copies)?;
            }
            return Ok(warns);
        }
        match fn_name {
            "[" => {
                apply_subassign_single(
                    owned_val,
                    eval_extras,
                    rhs_val,
                    &mut self.cow_copies,
                    &mut warns,
                )?;
            }
            "[[" | "$" => {
                let idx0 = eval_extras.first().unwrap_or(&RVal::Null);
                apply_subassign_double(owned_val, idx0, rhs_val, &mut self.cow_copies, &mut warns)?;
            }
            _ => {
                let sname = eval_extras
                    .first()
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                self.apply_s4_slot_assign(owned_val, &sname, rhs_val.clone())?;
            }
        }
        Ok(warns)
    }

    /// Evaluates GNU R's general nested replacement `<fn_name><-(inner_target, ..., value = rhs_val)`.
    ///
    /// # Arguments
    /// * `lhs` - Originating LHS call [`RVal`].
    /// * `target_parts` - `(lc, fn_name, inner_target)` validated LHS call components.
    /// * `rhs_val` - Replacement [`RVal`].
    /// * `is_super` - `true` for `<<-` at the base variable binding.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `Ok(())` on recursive completion.
    ///
    /// # Errors
    /// Propagates setter lookup, setter execution, or recursive target assignment errors.
    fn assign_via_setter_call(
        &mut self,
        lhs: &RVal,
        target_parts: (&LangCall, &str, &RVal),
        rhs_val: RVal,
        is_super: bool,
        env_id: u32,
    ) -> FlowResult<()> {
        let (lc, fn_name, inner_target) = target_parts;
        let extra_raw = lc.args.get(1..).unwrap_or_default();
        let cur_inner = self.eval_expr(inner_target, env_id)?.value;
        let old_addr = cur_inner.tracemem_addr();
        let prev_cow = self.cow_copies;
        let setter_sym = format!("{fn_name}<-");
        let setter_fn = self.lookup_var(env_id, &setter_sym, true)?;
        let mut setter_args = Vec::with_capacity(extra_raw.len().saturating_add(2));
        setter_args.push((None, cur_inner));
        if fn_name == "$" || fn_name == "@" {
            let key = match extra_raw.first().map(|(_, v)| v) {
                Some(RVal::Symbol(s)) => RVal::scalar_str(s.clone()),
                Some(other) => other.clone(),
                None => RVal::scalar_str(""),
            };
            setter_args.push((None, key));
        } else {
            for (t, ea) in extra_raw {
                if matches!(ea, RVal::MissingArg) {
                    setter_args.push((t.clone(), RVal::MissingArg));
                } else {
                    setter_args.push((t.clone(), self.eval_expr(ea, env_id)?.value));
                }
            }
        }
        setter_args.push((Some("value".to_owned()), rhs_val));
        let updated = self
            .invoke_evaluated_callable(setter_fn, setter_args, env_id)?
            .value;
        if self.cow_copies > prev_cow {
            self.on_cow_copy_observed(old_addr, &updated, lhs);
        }
        self.assign_to_target(inner_target, updated, is_super, env_id)
    }

    /// Mutates S4 slot `sname` on `target` after validating declared slot class.
    ///
    /// # Arguments
    /// * `target` - Mutable [`RVal::S4`] (or `"S7_object"`).
    /// * `sname` - Slot name.
    /// * `val` - New slot value.
    ///
    /// # Returns
    /// `Ok(())` on valid assignment.
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] on non-S4 objects, unknown slots, or invalid slot types.
    pub fn apply_s4_slot_assign(
        &mut self,
        target: &mut RVal,
        sname: &str,
        val: RVal,
    ) -> FlowResult<()> {
        if !matches!(target, RVal::S4(_)) && self.class_of(target).iter().any(|c| c == "S7_object")
        {
            let _ = target.attrs_mut(&mut self.cow_copies).map(|attrs| {
                attrs.custom.insert(sname.to_owned(), val);
            });
            return Ok(());
        }
        let RVal::S4(rc) = target else {
            return Err(rt_err("object is not an S4 instance").into());
        };
        let class_name = rc.class_name.clone();
        let Some(schema) = self.s4_all_slots(&class_name) else {
            return Err(rt_err("unknown S4 class").into());
        };
        let Some(expected_cls) = schema.get(sname) else {
            return Err(rt_err(format!("'{sname}' is not a slot in class '{class_name}'")).into());
        };
        if !self.s4_value_matches_class(&val, expected_cls) {
            return Err(rt_err(format!(
                "assignment of an object of class '{}' is not valid for slot '{sname}'",
                self.class_of(&val)
                    .first()
                    .map_or("unknown", String::as_str)
            ))
            .into());
        }
        if Rc::strong_count(rc) > 1 {
            self.cow_copies = self.cow_copies.saturating_add(1);
        }
        let s4: &mut S4Box = Rc::make_mut(rc);
        s4.slots.insert(sname.to_owned(), val);
        Ok(())
    }
}
