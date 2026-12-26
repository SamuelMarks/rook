// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! S3 `UseMethod`, `NextMethod`, method lookup, and class helpers (`rook-eval-core::oop::s3_dispatch`).

use super::S3UseMethodSlot;
use crate::fast_ir::BaseGuardEpoch;
use crate::ports::FastPlanExecReq;
use crate::value::{AtomicStorage, ClosureVal, CompactSeqMode, FlowResult, RVal, rt_err};
use crate::vm::{S3ActiveContext, VarSlot, Vm};
use rook_rt_core::VecElemKind;
use std::rc::Rc;

/// Returns `true` when `name` is a dotted identifier (`<generic>.<class>`) that can affect S3 dispatch.
///
/// # Arguments
/// * `name` - Binding symbol name.
///
/// # Returns
/// `true` when `name` may name an S3 method.
#[must_use]
pub fn is_s3_dotted_binding(name: &str) -> bool {
    name.contains('.')
        && !matches!(
            name,
            ".Generic" | ".Method" | ".Class" | ".Environment" | "..."
        )
}

/// Returns the static implicit S3 class name for an unclassed non-`matrix`/`array`/S4 [`RVal`].
///
/// # Arguments
/// * `val` - Candidate dispatch receiver [`RVal`].
///
/// # Returns
/// `Some(implicit_class)` when `val` has no explicit `class`, no `dim`, and is not [`RVal::S4`].
#[must_use]
pub fn implicit_unclassed_s3_class(val: &RVal) -> Option<&'static str> {
    if let Some(attrs) = val.attrs()
        && (attrs.class.as_ref().is_some_and(|c| !c.is_empty()) || attrs.dim.is_some())
    {
        return None;
    }
    match val {
        RVal::Null => Some("NULL"),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Double(_) => Some("numeric"),
            AtomicStorage::Raw(_)
            | AtomicStorage::Logical(_)
            | AtomicStorage::Integer(_)
            | AtomicStorage::Complex(_)
            | AtomicStorage::Character(_) => Some(vb.storage.typeof_str()),
        },
        RVal::CompactSeq(_, CompactSeqMode::Integer, _) => Some("integer"),
        RVal::CompactSeq(_, CompactSeqMode::Double, _) => Some("numeric"),
        RVal::AltRep(ab) => Some(match ab.vec.elem_kind() {
            VecElemKind::Double => "numeric",
            VecElemKind::Raw => "raw",
            VecElemKind::Logical => "logical",
            VecElemKind::Int => "integer",
            VecElemKind::Complex => "complex",
            VecElemKind::Character => "character",
            VecElemKind::List => "list",
        }),
        RVal::List(lb) => {
            if lb.is_expr_vec {
                Some("expression")
            } else if lb.is_pairlist {
                Some("pairlist")
            } else {
                Some("list")
            }
        }
        RVal::Call(_) => Some("call"),
        RVal::Symbol(_) | RVal::MissingArg => Some("name"),
        RVal::Closure(_) | RVal::Builtin(_) => Some("function"),
        RVal::Env(_) => Some("environment"),
        RVal::ExternalPtr(_) => Some("externalptr"),
        RVal::WeakRef(_) => Some("weakref"),
        RVal::S4(_) => None,
    }
}

/// Returns `&str` when `val` is a non-`S4` S3 object carrying **exactly one** explicit class (`class = "foo"`).
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `Some(class_name)` for single-class S3 objects, else `None`.
#[must_use]
pub fn single_explicit_s3_class(val: &RVal) -> Option<&str> {
    if matches!(val, RVal::S4(_)) {
        return None;
    }
    let [only] = val.attrs()?.class.as_deref()? else {
        return None;
    };
    Some(only.as_str())
}

/// Extracts the generic name when `cl` is a 1-arg `function(x) UseMethod("<generic>")` in any scope.
///
/// # Arguments
/// * `cl` - Candidate [`ClosureVal`].
///
/// # Returns
/// `Some(generic_name)` when `cl` is a 1-parameter `UseMethod` generic, else `None`.
#[must_use]
pub fn extract_any_s3_generic_name(cl: &ClosureVal) -> Option<&str> {
    let [p0] = cl.params.as_slice() else {
        return None;
    };
    if p0.is_dots || p0.default_expr.is_some() {
        return None;
    }
    let body = if let RVal::Call(outer) = &cl.body
        && matches!(&outer.head, RVal::Symbol(s) if s == "{")
    {
        let [(_, only)] = outer.args.as_slice() else {
            return None;
        };
        only
    } else {
        &cl.body
    };
    let RVal::Call(lc) = body else {
        return None;
    };
    if !matches!(&lc.head, RVal::Symbol(s) if s == "UseMethod") {
        return None;
    }
    let [(None, RVal::Atomic(vb))] = lc.args.as_slice() else {
        return None;
    };
    let AtomicStorage::Character(chrs) = &vb.storage else {
        return None;
    };
    let [Some(gen_name)] = chrs.as_slice() else {
        return None;
    };
    Some(gen_name.as_str())
}

/// Extracts the generic name when `cl` is a 1-arg `.GlobalEnv` `function(x) UseMethod("<generic>")`.
///
/// # Arguments
/// * `cl` - Candidate [`ClosureVal`].
///
/// # Returns
/// `Some(generic_name)` when `cl` is a standard `.GlobalEnv` 1-parameter `UseMethod` generic, else `None`.
#[must_use]
pub fn extract_simple_s3_generic_name(cl: &ClosureVal) -> Option<&str> {
    if cl.env_id != Vm::GLOBAL_ENV {
        return None;
    }
    extract_any_s3_generic_name(cl)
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
        if let Some(cls) = self.val_attrs(val).and_then(|a| a.class.as_ref())
            && !cls.is_empty()
        {
            return cls.clone();
        }
        if let Some(dims) = self.val_attrs(val).and_then(|a| a.dim.as_ref()) {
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
            RVal::CompactSeq(_, CompactSeqMode::Integer, _) => vec!["integer".to_owned()],
            RVal::CompactSeq(_, CompactSeqMode::Double, _) => vec!["numeric".to_owned()],
            RVal::AltRep(ab) => vec![match ab.vec.elem_kind() {
                VecElemKind::Double => "numeric".to_owned(),
                VecElemKind::Raw
                | VecElemKind::Logical
                | VecElemKind::Int
                | VecElemKind::Complex
                | VecElemKind::Character
                | VecElemKind::List => ab.vec.typeof_str().to_owned(),
            }],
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
            RVal::ExternalPtr(_) => vec!["externalptr".to_owned()],
            RVal::WeakRef(_) => vec!["weakref".to_owned()],
            RVal::S4(s4) => vec![s4.class_name.clone()],
        }
    }

    /// Skips transient activation frames with zero local dotted S3 method bindings along `start_env`.
    ///
    /// # Arguments
    /// * `start_env` - Originating search environment id.
    ///
    /// # Returns
    /// Normalized lexical search environment id.
    #[must_use]
    pub fn effective_s3_search_env(&self, start_env: u32) -> u32 {
        let mut cur = start_env;
        while cur > Self::GLOBAL_ENV {
            if Some(cur) == self.namespaces.base_ns_env_id
                || self.namespaces.is_attached_search_env(cur)
            {
                break;
            }
            let Some(env) = usize::try_from(cur).ok().and_then(|i| self.envs.get(i)) else {
                break;
            };
            let has_local_dotted_callable = env.bindings.iter().any(|(k, vs)| {
                is_s3_dotted_binding(k)
                    && matches!(
                        vs,
                        VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_))
                            | VarSlot::Promise { .. }
                    )
            });
            if has_local_dotted_callable {
                return cur;
            }
            let Some(parent_id) = env.parent else {
                break;
            };
            cur = parent_id;
        }
        cur
    }

    /// Resolves and caches `<generic>.<cls>` (or `<generic>.default`) for an unclassed or single-class receiver.
    ///
    /// # Arguments
    /// * `generic` - Generic function name.
    /// * `cls` - Receiver implicit or single explicit class name.
    /// * `search_env` - Caller/generic search environment id.
    ///
    /// # Returns
    /// `Some((method_name, method_fn, remaining_classes))` when resolved, `None` when neither exists.
    #[must_use]
    pub fn resolve_single_class_use_method(
        &mut self,
        generic: &str,
        cls: &str,
        search_env: u32,
    ) -> Option<(String, RVal, Vec<String>)> {
        let eff_env = self.effective_s3_search_env(search_env);
        let cur_epoch = self.s3_dispatch_epoch;
        if let Some(hit) = self
            .s3_cache
            .probe_use_method(cur_epoch, generic, cls, eff_env)
        {
            return Some(hit);
        }
        let resolved = if let Some((mname, mfn)) = self.find_s3_method(generic, cls, eff_env) {
            Some((mname, mfn, vec![cls.to_owned()]))
        } else {
            self.find_s3_method(generic, "default", eff_env)
                .map(|(mname, dfn)| (mname, dfn, Vec::new()))
        };
        if let Some((ref mname, ref mfn, ref rem)) = resolved {
            self.s3_cache.insert_use_method(S3UseMethodSlot {
                epoch: cur_epoch,
                search_env: eff_env,
                generic: generic.to_owned(),
                class_name: cls.to_owned(),
                method_name: mname.clone(),
                method_fn: mfn.clone(),
                remaining_classes: rem.clone(),
            });
        }
        resolved
    }

    /// Fast-dispatches a 1-arg S3 generic directly into the target method's compiled closure plan.
    ///
    /// # Arguments
    /// * `cl` - Candidate generic [`ClosureVal`].
    /// * `recv` - Already-evaluated receiver [`RVal`].
    /// * `caller_env` - Dynamic caller environment id.
    ///
    /// # Returns
    /// `Some(FlowResult)` if dispatched via fast plan, `None` when full `UseMethod` frame setup is required.
    pub fn try_fast_s3_generic_call(
        &mut self,
        cl: &Rc<ClosureVal>,
        recv: &RVal,
        caller_env: u32,
    ) -> Option<FlowResult> {
        if self.base_guard_epoch != BaseGuardEpoch::INITIAL {
            return None;
        }
        let generic = extract_simple_s3_generic_name(cl)?;
        let cls = implicit_unclassed_s3_class(recv).or_else(|| single_explicit_s3_class(recv))?;
        let (_, method_fn, _) =
            self.resolve_single_class_use_method(generic, cls, Self::GLOBAL_ENV)?;
        let RVal::Closure(mcl) = method_fn else {
            return None;
        };
        let mplan = mcl.fast_plan.as_ref()?;
        let fast_port = self.domain_ports.fast;
        if !fast_port.can_enter_fast_plan(self, mplan, mcl.env_id) || mcl.params.len() != 1 {
            return None;
        }
        Some(fast_port.exec_fast_plan(
            self,
            FastPlanExecReq {
                cl: &mcl,
                plan: mplan,
                matched_args: vec![recv.clone()],
                caller_env,
                s3_ctx: None,
            },
        ))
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

    /// Evaluates the `UseMethod` receiver and collects forwarded arguments from `generic_env` once.
    ///
    /// # Arguments
    /// Collects the receiver value and forwarded argument list from the active `UseMethod` frame.
    ///
    /// # Arguments
    /// * `explicit_obj` - Optional explicit second argument passed to `UseMethod`.
    /// * `generic_env` - Active generic activation frame id.
    ///
    /// # Returns
    /// `(receiver, forwarded_args)` pair.
    ///
    /// # Errors
    /// Propagates outside-function or promise evaluation errors.
    fn collect_use_method_frame_args(
        &mut self,
        explicit_obj: Option<&RVal>,
        generic_env: u32,
    ) -> FlowResult<(RVal, crate::ports::OwnedTaggedArgs)> {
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
        Ok((receiver, forwarded_args))
    }

    /// Executes S3 `UseMethod(generic, object)` evaluating receiver **at most once**.
    ///
    /// # Arguments
    /// * `generic` - Generic function name.
    /// * `explicit_obj` - Optional explicit second argument passed to `UseMethod`.
    /// * `generic_env` - Active generic activation frame id.
    ///
    /// # Returns
    /// Dispatched S3 method [`crate::value::EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] when neither a class method nor `<generic>.default` exists.
    pub fn dispatch_use_method(
        &mut self,
        generic: &str,
        explicit_obj: Option<&RVal>,
        generic_env: u32,
    ) -> FlowResult {
        let (receiver, forwarded_args) =
            self.collect_use_method_frame_args(explicit_obj, generic_env)?;

        if let Some(imp_cls) = implicit_unclassed_s3_class(&receiver) {
            if let Some((method_name, method_fn, remaining_classes)) =
                self.resolve_single_class_use_method(generic, imp_cls, generic_env)
            {
                let ctx = S3ActiveContext {
                    generic: generic.to_owned(),
                    method_name,
                    remaining_classes,
                    forwarded_args,
                    search_env: generic_env,
                };
                return self.invoke_s3_method_with_ctx(method_fn, ctx);
            }
            return Err(rt_err(format!(
                "no applicable method for '{generic}' applied to an object of class \"{imp_cls}\""
            ))
            .into());
        }

        if let Some(single_cls) = single_explicit_s3_class(&receiver) {
            if let Some((method_name, method_fn, remaining_classes)) =
                self.resolve_single_class_use_method(generic, single_cls, generic_env)
            {
                let ctx = S3ActiveContext {
                    generic: generic.to_owned(),
                    method_name,
                    remaining_classes,
                    forwarded_args,
                    search_env: generic_env,
                };
                return self.invoke_s3_method_with_ctx(method_fn, ctx);
            }
            return Err(rt_err(format!(
                "no applicable method for '{generic}' applied to an object of class \"{single_cls}\""
            ))
            .into());
        }

        let classes = self.class_of(&receiver);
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

    /// Executes S3 `NextMethod(generic = NULL, ...)` advancing `.Class` and propagating overrides.
    ///
    /// # Arguments
    /// * `generic_opt` - Optional explicit generic name.
    /// * `overrides` - Extra/overridden `(tag, value)` arguments passed to `NextMethod`.
    /// * `method_env` - Current S3 method frame id.
    ///
    /// # Returns
    /// Next method [`crate::value::EvalOutput`].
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
    /// Method [`crate::value::EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation flows from `method_fn`.
    pub fn invoke_s3_method_with_ctx(
        &mut self,
        method_fn: RVal,
        ctx: S3ActiveContext,
    ) -> FlowResult {
        if let RVal::Builtin(bname) = method_fn {
            self.builtin_s3_generic_stack.push(ctx.generic);
            let res = self.call_builtin(&bname, ctx.forwarded_args, ctx.search_env);
            let _ = self.builtin_s3_generic_stack.pop();
            return res;
        }
        let args = ctx.forwarded_args.clone();
        let caller_env = ctx.search_env;
        self.invoke_callable_with_s3(method_fn, args, caller_env, Some(ctx))
    }
}
