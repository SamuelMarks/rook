// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! S3 (`UseMethod`, `NextMethod`, Group & Internal Generics) and S4 (`setClass`, `setMethod`, `@`) OOP (`rook-eval::oop`).
//!
//! Implements single-evaluation `UseMethod`, `registerS3method`, `NextMethod` `.Class`/argument
//! forwarding, `Ops` double-dispatch conflict warnings, and S4 multiple-inheritance dispatch.

use crate::format::format_rval_for_print;
use crate::value::{
    AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, S4Box, VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, Vm};
use rook_core::RInteger;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

/// Registered S4 formal class schema (`setClass`).
#[derive(Debug, Clone)]
pub struct S4ClassDef {
    /// Class name.
    pub name: String,
    /// Declared direct slot `(slot_name, expected_class)` map.
    pub slots: BTreeMap<String, String>,
    /// Ordered direct superclasses (`contains`).
    pub contains: Vec<String>,
}

/// Registered S4 method entry (`setMethod`).
#[derive(Debug, Clone)]
pub struct S4MethodDef {
    /// Parameter class constraints in generic formal order.
    pub signature: Vec<String>,
    /// Method closure [`RVal`].
    pub method_fn: RVal,
}

/// Registered S4 generic metadata (`setGeneric`).
#[derive(Debug, Clone)]
pub struct S4GenericDef {
    /// Ordered formal parameter names used for multiple dispatch.
    pub param_names: Vec<String>,
    /// Registered methods for this generic.
    pub methods: Vec<S4MethodDef>,
}

impl Vm {
    /// Computes R's `class(val)` vector (`oldClass` when set, otherwise implicit matrix/array/type class).
    ///
    /// # Arguments
    /// * `val` - Inspected [`RVal`].
    ///
    /// # Returns
    /// Non-empty class hierarchy vector.
    #[must_use]
    pub fn class_of(&self, val: &RVal) -> Vec<String> {
        if let Some(cls) = val.attrs().and_then(|a| a.class.as_ref())
            && !cls.is_empty()
        {
            return cls.clone();
        }
        if let Some(dims) = val.attrs().and_then(|a| a.dim.as_ref()) {
            if dims.len() == 2 {
                return vec!["matrix".to_owned(), "array".to_owned()];
            }
            return vec!["array".to_owned()];
        }
        match val {
            RVal::Null => vec!["NULL".to_owned()],
            RVal::Atomic(vb) => match &vb.storage {
                AtomicStorage::Double(_) => vec!["numeric".to_owned()],
                AtomicStorage::Raw(_)
                | AtomicStorage::Logical(_)
                | AtomicStorage::Integer(_)
                | AtomicStorage::Complex(_)
                | AtomicStorage::Character(_) => vec![vb.storage.typeof_str().to_owned()],
            },
            RVal::CompactSeq(_, _) => vec!["integer".to_owned()],
            RVal::List(lb) => {
                if lb.is_expr_vec {
                    vec!["expression".to_owned()]
                } else if lb.is_pairlist {
                    vec!["pairlist".to_owned()]
                } else {
                    vec!["list".to_owned()]
                }
            }
            RVal::Call(_) => vec!["call".to_owned()],
            RVal::Symbol(_) | RVal::MissingArg => vec!["name".to_owned()],
            RVal::Closure(_) | RVal::Builtin(_) => vec!["function".to_owned()],
            RVal::Env(_) => vec!["environment".to_owned()],
            RVal::S4(s4) => vec![s4.class_name.clone()],
        }
    }

    /// Evaluates `inherits(x, what, which = FALSE)` across S3 class vectors and S4 `contains` hierarchies.
    ///
    /// # Arguments
    /// * `val` - Object [`RVal`].
    /// * `what` - Target class names.
    /// * `which` - When `true`, returns 1-based match positions (`0L` for unmatched).
    ///
    /// # Returns
    /// Scalar `logical` (`which == false`) or `integer` vector (`which == true`).
    #[must_use]
    pub fn eval_inherits(&self, val: &RVal, what: &[Option<String>], which: bool) -> RVal {
        let classes = self.class_of(val);
        if which {
            let positions: Vec<RInteger> = what
                .iter()
                .map(|w_opt| {
                    let pos = w_opt.as_deref().and_then(|w| {
                        classes
                            .iter()
                            .position(|c| c == w)
                            .map(|p| p.saturating_add(1))
                            .or_else(|| {
                                if let RVal::S4(s4) = val {
                                    self.s4_inheritance_distance(&s4.class_name, w)
                                        .map(|d| d.saturating_add(1))
                                } else {
                                    None
                                }
                            })
                    });
                    RInteger::from_finite_i32(i32::try_from(pos.unwrap_or(0)).unwrap_or(0))
                        .unwrap_or(RInteger::ZERO)
                })
                .collect();
            return RVal::int_vec(positions);
        }
        let matched = what.iter().flatten().any(|w| {
            classes.iter().any(|c| c == w)
                || matches!(val, RVal::S4(s4) if self.s4_inheritance_distance(&s4.class_name, w).is_some())
        });
        RVal::scalar_bool(matched)
    }

    /// Computes S4 inheritance distance (`0` for exact class or compatible built-in `"ANY"`,
    /// `1+` along `contains` breadth-first search, `None` when incompatible).
    ///
    /// # Arguments
    /// * `actual_cls` - Concrete or implicit class name of argument.
    /// * `formal_cls` - Required formal parameter class name.
    ///
    /// # Returns
    /// `Some(distance)` when `actual_cls` is-a `formal_cls`, otherwise `None`.
    #[must_use]
    pub fn s4_inheritance_distance(&self, actual_cls: &str, formal_cls: &str) -> Option<usize> {
        if actual_cls == formal_cls {
            return Some(0);
        }
        if formal_cls == "ANY" {
            return Some(100);
        }
        if formal_cls == "numeric" && actual_cls == "integer" {
            return Some(1);
        }
        let mut queue = VecDeque::new();
        queue.push_back((actual_cls.to_owned(), 0_usize));
        while let Some((cur, dist)) = queue.pop_front() {
            if let Some(def) = self.s4_classes.get(&cur) {
                for sup in &def.contains {
                    let next_d = dist.saturating_add(1);
                    if sup == formal_cls {
                        return Some(next_d);
                    }
                    queue.push_back((sup.clone(), next_d));
                }
            }
        }
        None
    }

    /// Collects all inherited S4 slot declarations `(slot_name -> expected_class)` for `class_name`.
    ///
    /// # Arguments
    /// * `class_name` - Registered S4 class name.
    ///
    /// # Returns
    /// Combined slot map (`None` if `class_name` is unregistered).
    #[must_use]
    pub fn s4_all_slots(&self, class_name: &str) -> Option<BTreeMap<String, String>> {
        let def = self.s4_classes.get(class_name)?;
        let mut combined = BTreeMap::new();
        for sup in &def.contains {
            if let Some(parent_slots) = self.s4_all_slots(sup) {
                combined.extend(parent_slots);
            }
        }
        for (k, v) in &def.slots {
            combined.insert(k.clone(), v.clone());
        }
        Some(combined)
    }

    /// Validates that `val` conforms to expected S4 slot class `expected_cls`.
    ///
    /// # Arguments
    /// * `val` - Candidate slot value.
    /// * `expected_cls` - Declared slot class name.
    ///
    /// # Returns
    /// `true` iff `val` satisfies `is(val, expected_cls)`.
    #[must_use]
    pub fn s4_value_matches_class(&self, val: &RVal, expected_cls: &str) -> bool {
        let classes = self.class_of(val);
        classes
            .iter()
            .any(|c| self.s4_inheritance_distance(c, expected_cls).is_some())
    }

    /// Instantiates `new(Class, ...)` for a registered S4 class.
    ///
    /// # Arguments
    /// * `class_name` - S4 class name.
    /// * `named_slots` - Supplied `(slot_name, value)` pairs.
    ///
    /// # Returns
    /// Initialized [`RVal::S4`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] if `class_name` is unknown, a slot is undeclared, or a slot type mismatches.
    pub fn instantiate_s4(
        &self,
        class_name: &str,
        named_slots: Vec<(String, RVal)>,
    ) -> FlowResult<RVal> {
        let Some(schema) = self.s4_all_slots(class_name) else {
            return Err(rt_err(format!("'{class_name}' is not a defined class")).into());
        };
        let mut slots = BTreeMap::new();
        for (sname, expected_cls) in &schema {
            let default_v = match expected_cls.as_str() {
                "numeric" | "double" => RVal::dbl_vec(Vec::new()),
                "integer" => RVal::int_vec(Vec::new()),
                "logical" => RVal::lgl_vec(Vec::new()),
                "character" => RVal::chr_vec(Vec::new()),
                _ => RVal::Null,
            };
            slots.insert(sname.clone(), default_v);
        }
        for (k, v) in named_slots {
            let Some(expected) = schema.get(&k) else {
                return Err(rt_err(format!("invalid slot '{k}' for class '{class_name}'")).into());
            };
            if !self.s4_value_matches_class(&v, expected) {
                return Err(rt_err(format!(
                    "assignment of an object of class '{}' is not valid for slot '{k}'",
                    self.class_of(&v).first().map_or("unknown", String::as_str)
                ))
                .into());
            }
            slots.insert(k, v);
        }
        Ok(RVal::S4(Rc::new(S4Box {
            class_name: class_name.to_owned(),
            slots,
        })))
    }

    /// Dispatches an S4 generic `standardGeneric(name)` using multi-argument inheritance distance.
    ///
    /// # Arguments
    /// * `generic_name` - S4 generic name.
    /// * `call_env` - Active generic activation environment containing formal arguments.
    ///
    /// # Returns
    /// Dispatched method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] if no matching S4 method exists.
    pub fn dispatch_s4_standard_generic(
        &mut self,
        generic_name: &str,
        call_env: u32,
    ) -> FlowResult {
        let Some(gen_def) = self.s4_generics.get(generic_name).cloned() else {
            return Err(rt_err(format!("'{generic_name}' is not a registered S4 generic")).into());
        };
        let mut arg_vals = Vec::with_capacity(gen_def.param_names.len());
        for pname in &gen_def.param_names {
            let val = self.lookup_var(call_env, pname, false)?;
            arg_vals.push((Some(pname.clone()), val));
        }

        let mut best_score: Option<usize> = None;
        let mut best_fn: Option<RVal> = None;
        for m in &gen_def.methods {
            let mut total_dist: usize = 0;
            let mut ok = true;
            for (idx, req_cls) in m.signature.iter().enumerate() {
                let actual_v = arg_vals.get(idx).map_or(&RVal::Null, |(_, v)| v);
                let actual_classes = self.class_of(actual_v);
                if let Some(d) = actual_classes
                    .iter()
                    .filter_map(|ac| self.s4_inheritance_distance(ac, req_cls))
                    .min()
                {
                    total_dist = total_dist.saturating_add(d);
                } else {
                    ok = false;
                    break;
                }
            }
            if ok && best_score.is_none_or(|cur| total_dist < cur) {
                best_score = Some(total_dist);
                best_fn = Some(m.method_fn.clone());
            }
        }
        let Some(method_fn) = best_fn else {
            return Err(rt_err(format!(
                "unable to find an inherited method for function '{generic_name}'"
            ))
            .into());
        };
        self.invoke_evaluated_callable(method_fn, arg_vals, call_env)
    }

    /// Searches S3 `registerS3method` table and lexical scopes for `<generic>.<cls>`.
    ///
    /// # Arguments
    /// * `generic` - Generic name (e.g. `"greet"`, `"+"`, `"Math"`).
    /// * `cls` - Candidate class name (e.g. `"alpha"`, `"default"`).
    /// * `search_env` - Caller environment id.
    ///
    /// # Returns
    /// `Some((method_name, method_fn))` when found.
    #[must_use]
    pub fn find_s3_method(
        &self,
        generic: &str,
        cls: &str,
        search_env: u32,
    ) -> Option<(String, RVal)> {
        let full_name = format!("{generic}.{cls}");
        if let Some(reg_fn) = self.s3_registry.get(&(generic.to_owned(), cls.to_owned())) {
            return Some((full_name, reg_fn.clone()));
        }
        if let Some(found) = self.lookup_callable_opt(search_env, &full_name) {
            return Some((full_name, found));
        }
        if let Some(found) = self.lookup_callable_opt(Self::GLOBAL_ENV, &full_name) {
            return Some((full_name, found));
        }
        None
    }

    /// Executes S3 `UseMethod(generic, object)` evaluating receiver **at most once**!
    ///
    /// # Arguments
    /// * `generic` - Generic function name.
    /// * `explicit_obj` - Optional explicit second argument passed to `UseMethod`.
    /// * `generic_env` - Active generic activation frame id.
    ///
    /// # Returns
    /// Dispatched S3 method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] when neither a class method nor `<generic>.default` exists.
    pub fn dispatch_use_method(
        &mut self,
        generic: &str,
        explicit_obj: Option<&RVal>,
        generic_env: u32,
    ) -> FlowResult {
        let Some(top_frame) = self.call_stack.last().cloned() else {
            return Err(rt_err("'UseMethod' used outside a function").into());
        };
        let receiver = if let Some(obj) = explicit_obj {
            obj.clone()
        } else if let RVal::Closure(cl) = &top_frame.func
            && let Some(first_p) = cl.params.first()
            && !first_p.is_dots
        {
            self.lookup_var(generic_env, &first_p.name, false)?
        } else {
            RVal::Null
        };

        let classes = if let Some(explicit_cls) = receiver.attrs().and_then(|a| a.class.clone())
            && !explicit_cls.is_empty()
        {
            explicit_cls
        } else {
            self.class_of(&receiver)
        };

        // Collect evaluated/forwarded call arguments from the generic frame ONCE
        let mut forwarded_args: Vec<(Option<String>, RVal)> = Vec::new();
        if let RVal::Closure(cl) = &top_frame.func {
            for (idx, p) in cl.params.iter().enumerate() {
                if p.is_dots {
                    let dots = self.expand_dots_values(generic_env)?;
                    forwarded_args.extend(dots);
                } else if idx == 0 && explicit_obj.is_none() {
                    forwarded_args.push((Some(p.name.clone()), receiver.clone()));
                } else if !self.is_var_missing(generic_env, &p.name) {
                    let v = self.lookup_var(generic_env, &p.name, false)?;
                    forwarded_args.push((Some(p.name.clone()), v));
                }
            }
        }

        for (i, cls) in classes.iter().enumerate() {
            if let Some((method_name, method_fn)) = self.find_s3_method(generic, cls, generic_env) {
                let rem_classes = classes.get(i..).unwrap_or_default().to_vec();
                let ctx = S3ActiveContext {
                    generic: generic.to_owned(),
                    method_name,
                    remaining_classes: rem_classes,
                    forwarded_args,
                    search_env: generic_env,
                };
                return self.invoke_s3_method_with_ctx(method_fn, ctx);
            }
        }
        if let Some((method_name, default_fn)) =
            self.find_s3_method(generic, "default", generic_env)
        {
            let ctx = S3ActiveContext {
                generic: generic.to_owned(),
                method_name,
                remaining_classes: Vec::new(),
                forwarded_args,
                search_env: generic_env,
            };
            return self.invoke_s3_method_with_ctx(default_fn, ctx);
        }
        Err(rt_err(format!(
            "no applicable method for '{generic}' applied to an object of class \"{}\"",
            classes.join("\", \"")
        ))
        .into())
    }

    /// Executes S3 `NextMethod(generic = NULL, ...)` advancing `.Class` and propagating overrides!
    ///
    /// # Arguments
    /// * `generic_opt` - Optional explicit generic name.
    /// * `overrides` - Extra/overridden `(tag, value)` arguments passed to `NextMethod`.
    /// * `method_env` - Current S3 method frame id.
    ///
    /// # Returns
    /// Next method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] when no active S3 context or next method exists.
    pub fn dispatch_next_method(
        &mut self,
        generic_opt: Option<String>,
        overrides: Vec<(Option<String>, RVal)>,
        method_env: u32,
    ) -> FlowResult {
        let Some(cur_ctx) = self.call_stack.iter().rev().find_map(|f| f.s3_ctx.clone()) else {
            return Err(rt_err("'NextMethod' called from outside an S3 method").into());
        };
        let generic = generic_opt.unwrap_or_else(|| cur_ctx.generic.clone());
        let mut merged_args = cur_ctx.forwarded_args;
        for (otag, oval) in overrides {
            if let Some(ref t) = otag
                && let Some(slot) = merged_args
                    .iter_mut()
                    .find(|(et, _)| et.as_deref() == Some(t.as_str()))
            {
                slot.1 = oval;
            } else {
                merged_args.push((otag, oval));
            }
        }

        let tail = cur_ctx.remaining_classes.get(1..).unwrap_or_default();
        for (i, cls) in tail.iter().enumerate() {
            if let Some((method_name, method_fn)) =
                self.find_s3_method(&generic, cls, cur_ctx.search_env)
            {
                let next_ctx = S3ActiveContext {
                    generic,
                    method_name,
                    remaining_classes: tail.get(i..).unwrap_or_default().to_vec(),
                    forwarded_args: merged_args,
                    search_env: cur_ctx.search_env,
                };
                return self.invoke_s3_method_with_ctx(method_fn, next_ctx);
            }
        }
        if cur_ctx.method_name != format!("{generic}.default")
            && let Some((method_name, default_fn)) =
                self.find_s3_method(&generic, "default", cur_ctx.search_env)
        {
            let next_ctx = S3ActiveContext {
                generic,
                method_name,
                remaining_classes: Vec::new(),
                forwarded_args: merged_args,
                search_env: cur_ctx.search_env,
            };
            return self.invoke_s3_method_with_ctx(default_fn, next_ctx);
        }
        let _ = method_env;
        Err(rt_err("no 'NextMethod' found").into())
    }

    /// Invokes a resolved S3 `method_fn`, injecting `.Generic`, `.Method`, and `.Class` into its frame.
    ///
    /// # Arguments
    /// * `method_fn` - Resolved S3 method callable.
    /// * `ctx` - [`S3ActiveContext`] metadata and forwarded arguments.
    ///
    /// # Returns
    /// Method [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation flows from `method_fn`.
    pub fn invoke_s3_method_with_ctx(
        &mut self,
        method_fn: RVal,
        ctx: S3ActiveContext,
    ) -> FlowResult {
        let args = ctx.forwarded_args.clone();
        let caller_env = ctx.search_env;
        self.invoke_callable_with_s3(method_fn, args, caller_env, Some(ctx))
    }

    /// Resolves a specific `<op>.<cls>` or group `<group>.<cls>` S3 method for `obj`.
    ///
    /// # Arguments
    /// * `op` - Specific primitive name (e.g. `"sqrt"`, `"+"`, `"sum"`, `"Re"`).
    /// * `group` - Optional S3 group name (`"Math"`, `"Ops"`, `"Summary"`, `"Complex"`).
    /// * `obj` - Candidate S3 object (`obj.is_object() == true`).
    /// * `env` - Caller environment id.
    ///
    /// # Returns
    /// `Some((method_name, method_fn, remaining_classes))` when found.
    #[must_use]
    pub fn find_s3_op_or_group(
        &self,
        op: &str,
        group: Option<&str>,
        obj: &RVal,
        env: u32,
    ) -> Option<(String, RVal, Vec<String>)> {
        if !obj.is_object() || matches!(obj, RVal::S4(_)) {
            return None;
        }
        let classes = obj
            .attrs()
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

    /// Attempts S3 `Ops` double-dispatch on `(lhs, rhs)`, emitting an `"Incompatible methods"`
    /// warning and returning `Ok(None)` when `lhs` and `rhs` resolve to distinct methods!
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
        let l_hit = self.find_s3_op_or_group(op, Some("Ops"), lhs, env);
        let r_hit = self.find_s3_op_or_group(op, Some("Ops"), rhs, env);
        let chosen = match (l_hit, r_hit) {
            (None, None) => return Ok(None),
            (Some(l), None) => l,
            (None, Some(r)) => r,
            (Some(l), Some(r)) => {
                if l.0 == r.0 {
                    l
                } else {
                    self.signal_warning(
                        &format!(
                            "Incompatible methods (\"{}\", \"{}\") for \"{op}\"",
                            l.0, r.0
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
        if val.is_object()
            && !matches!(val, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("print", None, &val, env)
        {
            let ctx = S3ActiveContext {
                generic: "print".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: vec![(None, val.clone())],
                search_env: env,
            };
            let _ = self.invoke_s3_method_with_ctx(mfn, ctx)?;
            return Ok(EvalOutput::invis(val));
        }
        let text = format_rval_for_print(&val);
        self.stdout.push_str(&text);
        self.stdout.push('\n');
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
            | RVal::Call(_)
            | RVal::Env(_)
            | RVal::S4(_) => {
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

/// Ensures `VecBox` construction is imported cleanly for helper modules.
const _: Option<VecBox> = None;
