// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Polymorphic inline cache (`PIC`), `BaseGuardEpoch` revalidation, and S3/S4 fast dispatch.

use super::compiler_expr::{FullPlanCompileReq, compile_closure_plan_full};
use super::eligibility::{is_any_guarded_sym_shadowed, resolve_lexical_upvalues, sym_str};
use super::indices::{BaseGuardEpoch, ClosurePurityTier, PicSlotIdx, UpvalueIdx};
use super::interp_exec::{
    DynamicCallSpec, FastCallActivation, exec_fast_plan, finish_op_with_warns, frame_slots,
};
use super::interp_kernels::{exec_fast_dynamic_call, sync_unboxed_frame_slots};
use super::opcodes::FastCmpKind;
use super::{CompiledClosurePlan, FastExecStack};
use crate::fast_scalar::unwrap_parens;
use rook_core::{RDouble, RInteger};
use rook_eval_core::arith::{eval_binary_arith_owned, eval_relational, eval_unary_op};
use rook_eval_core::oop::{
    ClassSignatureId, PicGenericKind, S3PicEntry, implicit_unclassed_s3_class,
};
use rook_eval_core::ports::{FastPlanExecReq, S4DirectDispatchReq};
use rook_eval_core::subset::{eval_subset_double, eval_subset_single, match_name_index};
use rook_eval_core::value::{AtomicStorage, ClosureVal, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{HandlerEntry, S3ActiveContext, VarSlot, Vm};
use std::rc::Rc;

/// Returns `true` when `plan` is valid under the current [`BaseGuardEpoch`] and environment state.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `plan` - Candidate [`CompiledClosurePlan`].
/// * `enclosing_env` - Closure lexical `env_id`.
///
/// # Returns
/// `true` when speculative `base` guards and generational environment handles hold.
#[must_use]
pub fn can_enter_fast_plan(vm: &Vm, plan: &CompiledClosurePlan, enclosing_env: u32) -> bool {
    plan.enclosing_env.slot == enclosing_env
        && !vm.requires_slow_closure_frames()
        && vm.resolve_env_gen(plan.enclosing_env).is_some()
        && vm.base_guard_epoch == plan.compiled_epoch
        && !vm
            .handler_stack
            .iter()
            .any(|h| matches!(h, HandlerEntry::Calling { .. }))
        && (vm.base_guard_epoch == BaseGuardEpoch::INITIAL
            || !is_any_guarded_sym_shadowed(vm, enclosing_env, &plan.guarded_syms))
}

/// Returns a validated [`CompiledClosurePlan`] for `cl`, lazily re-validating or recompiling.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cl` - Target [`ClosureVal`].
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible and unshadowed at the current epoch.
#[must_use]
pub fn resolve_or_recompile_fast_plan(
    vm: &Vm,
    cl: &Rc<ClosureVal>,
) -> Option<Rc<CompiledClosurePlan>> {
    if let Some(ref plan) = cl.fast_plan
        && can_enter_fast_plan(vm, plan, cl.env_id)
    {
        return Some(plan.clone());
    }
    if cl.purity_tier != ClosurePurityTier::EligibleFastPlan
        || vm.requires_slow_closure_frames()
        || vm
            .handler_stack
            .iter()
            .any(|h| matches!(h, HandlerEntry::Calling { .. }))
    {
        return None;
    }
    let env_gen = vm.env_gen_id(cl.env_id)?;
    let prev_self = cl.fast_plan.as_ref().and_then(|p| p.self_name.as_deref());
    let upvals = resolve_lexical_upvalues(vm, cl.env_id, &cl.params, &cl.body);
    let recompiled = compile_closure_plan_full(FullPlanCompileReq {
        params: &cl.params,
        body: &cl.body,
        compiled_epoch: vm.base_guard_epoch,
        enclosing_env: env_gen,
        self_name: prev_self,
        known_kernels: &vm.native_kernel_by_name,
        upvalue_envs: &upvals,
    })?;
    if vm.base_guard_epoch != BaseGuardEpoch::INITIAL
        && is_any_guarded_sym_shadowed(vm, cl.env_id, &recompiled.guarded_syms)
    {
        return None;
    }
    Some(recompiled)
}

/// Ensures `cl.fast_plan` is compiled and up to date with `vm.base_guard_epoch`, caching in place.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cl` - Mutable reference-counted [`ClosureVal`].
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when fast-plan execution is active for `cl`.
pub fn upgrade_closure_fast_plan_in_place(
    vm: &Vm,
    cl: &mut Rc<ClosureVal>,
) -> Option<Rc<CompiledClosurePlan>> {
    if let Some(ref plan) = cl.fast_plan
        && can_enter_fast_plan(vm, plan, cl.env_id)
    {
        return Some(plan.clone());
    }
    let fresh = resolve_or_recompile_fast_plan(vm, cl)?;
    Rc::make_mut(cl).fast_plan = Some(fresh.clone());
    Some(fresh)
}

/// Checks whether `plan.self_name` still resolves in `.GlobalEnv` to the exact same `cl` allocation.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cl` - Active [`ClosureVal`] allocation.
/// * `plan` - Active [`CompiledClosurePlan`].
///
/// # Returns
/// `true` iff direct `SelfCall` / `TailSelfCall` dispatch is sound.
#[must_use]
pub(super) fn is_self_binding_unchanged(
    vm: &Vm,
    cl: &Rc<ClosureVal>,
    plan: &CompiledClosurePlan,
) -> bool {
    let Some(ref self_nm) = plan.self_name else {
        return false;
    };
    if !can_enter_fast_plan(vm, plan, cl.env_id) {
        return false;
    }
    usize::try_from(Vm::GLOBAL_ENV)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .and_then(|env| env.bindings.get(self_nm))
        .is_some_and(
            |slot| matches!(slot, VarSlot::Eager(RVal::Closure(bound)) if Rc::ptr_eq(bound, cl)),
        )
}

/// Evaluates `left_val <kind> right_val` as a scalar `bool` for `FastRegOp::JumpIfNotCmp`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `kind` - Relational comparison operator.
/// * `left_val` - Left operand [`RVal`].
/// * `right_val` - Right operand [`RVal`].
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Scalar boolean condition result.
///
/// # Errors
/// Returns `EvalFlow::Error` on `NA`/`NaN` condition values, length `!= 1`, or S3 errors.
pub(super) fn eval_fast_cmp_cond(
    vm: &mut Vm,
    kind: FastCmpKind,
    left_val: &RVal,
    right_val: &RVal,
    env_id: u32,
) -> FlowResult<bool> {
    if !left_val.is_object()
        && !right_val.is_object()
        && let (RVal::Atomic(la), RVal::Atomic(ra)) = (left_val, right_val)
    {
        match (&la.storage, &ra.storage) {
            (AtomicStorage::Integer(li), AtomicStorage::Integer(ri))
                if li.len() == 1 && ri.len() == 1 =>
            {
                let a = li.first().copied().unwrap_or(RInteger::NA);
                let b = ri.first().copied().unwrap_or(RInteger::NA);
                if a.is_na() || b.is_na() {
                    return Err(rt_err("missing value where TRUE/FALSE needed").into());
                }
                let av = a.raw_abi();
                let bv = b.raw_abi();
                return Ok(match kind {
                    FastCmpKind::Eq => av == bv,
                    FastCmpKind::Ne => av != bv,
                    FastCmpKind::Lt => av < bv,
                    FastCmpKind::Le => av <= bv,
                    FastCmpKind::Gt => av > bv,
                    FastCmpKind::Ge => av >= bv,
                });
            }
            (AtomicStorage::Double(ld), AtomicStorage::Double(rd))
                if ld.len() == 1 && rd.len() == 1 =>
            {
                let a = ld.first().copied().unwrap_or(RDouble::NA);
                let b = rd.first().copied().unwrap_or(RDouble::NA);
                if a.is_na_or_nan() || b.is_na_or_nan() {
                    return Err(rt_err("missing value where TRUE/FALSE needed").into());
                }
                let av = a.to_f64();
                let bv = b.to_f64();
                return Ok(match kind {
                    FastCmpKind::Eq => (av - bv).abs() == 0.0,
                    FastCmpKind::Ne => (av - bv).abs() != 0.0,
                    FastCmpKind::Lt => av < bv,
                    FastCmpKind::Le => av <= bv,
                    FastCmpKind::Gt => av > bv,
                    FastCmpKind::Ge => av >= bv,
                });
            }
            _ => {}
        }
    }
    let op_s = kind.as_op_str();
    let cmp_val = if (left_val.is_object() || right_val.is_object())
        && let Some(out) = vm.try_s3_binary_ops(op_s, left_val, right_val, env_id)?
    {
        out.value
    } else {
        let mut warns = Vec::new();
        let raw_res = eval_relational(op_s, left_val, right_val, &mut warns);
        finish_op_with_warns(vm, raw_res, warns, env_id)?
    };
    vm.eval_scalar_cond(&cmp_val)
}

/// Evaluates `base$field_name` inside a fast-plan execution frame.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `base` - Evaluated base object.
/// * `field_name` - Member field name.
/// * `env_id` - Enclosing lexical environment id.
///
/// # Returns
/// Extracted [`FlowResult`].
///
/// # Errors
/// Propagates S3/S4/RefClass `$` dispatch or invalid atomic `$` errors.
pub fn eval_fast_dollar(vm: &mut Vm, base: RVal, field_name: &str, env_id: u32) -> FlowResult {
    if let RVal::S4(ref s4) = base {
        let field_val = RVal::scalar_str(field_name.to_owned());
        let dispatch_args = [base.clone(), field_val.clone()];
        if let Some(out) = vm.domain_ports.pkg.try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: "$",
                dispatch_args: &dispatch_args,
                forwarded_args: vec![(None, base.clone()), (None, field_val)],
                fallback_fn: None,
                env_id,
            },
        )? {
            return Ok(out);
        }
        if vm.ref_classes.contains_key(&s4.class_name) {
            return vm
                .domain_ports
                .pkg
                .eval_ref_class_dollar(vm, &base, field_name);
        }
    }
    if vm.val_is_object(&base)
        && !matches!(base, RVal::S4(_))
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("$", None, &base, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "$".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: vec![(None, base), (None, RVal::scalar_str(field_name))],
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }
    match base {
        RVal::Null => Ok(EvalOutput::vis(RVal::Null)),
        RVal::Env(eid) => {
            let has_exact = usize::try_from(eid)
                .ok()
                .and_then(|i| vm.envs.get(i))
                .is_some_and(|e| e.bindings.contains_key(field_name));
            if has_exact {
                Ok(EvalOutput::vis(vm.lookup_var(eid, field_name, false)?))
            } else {
                Ok(EvalOutput::vis(RVal::Null))
            }
        }
        RVal::List(lb) => {
            let val = lb
                .attrs
                .names
                .as_deref()
                .and_then(|nms| match_name_index(nms, field_name, false))
                .and_then(|pos| lb.elems.get(pos))
                .cloned()
                .unwrap_or(RVal::Null);
            Ok(EvalOutput::vis(val))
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

/// Evaluates a single pure expression against `slots` without promise or `EnvSlot` allocation.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `expr` - Candidate call-site argument expression.
/// * `slots` - Active caller local slots.
/// * `plan` - Active caller [`CompiledClosurePlan`].
/// * `enclosing_env` - Caller closure lexical `env_id`.
///
/// # Returns
/// `Some(RVal)` when `expr` reduces purely and warning-free, else `None`.
fn try_eval_pure_fast_expr(
    vm: &Vm,
    expr: &RVal,
    slots: &[Option<RVal>],
    plan: &CompiledClosurePlan,
    enclosing_env: u32,
) -> Option<RVal> {
    match expr {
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
        | RVal::WeakRef(_) => Some(expr.clone()),
        RVal::Symbol(s) => plan
            .slot_names
            .iter()
            .position(|n| n == s)
            .and_then(|i| slots.get(i))
            .and_then(Option::as_ref)
            .cloned()
            .or_else(|| {
                vm.has_eager_var(enclosing_env, s)
                    .then(|| vm.read_eager_var(enclosing_env, s))
            }),
        RVal::MissingArg => None,
        RVal::Call(lc) => {
            if vm.base_guard_epoch != BaseGuardEpoch::INITIAL {
                return None;
            }
            let op = sym_str(&lc.head);
            match (op, lc.args.as_slice()) {
                ("+" | "-", [(None, a0)]) => {
                    let v0 = try_eval_pure_fast_expr(vm, a0, slots, plan, enclosing_env)?;
                    if v0.is_object() {
                        return None;
                    }
                    let mut warns = Vec::new();
                    eval_unary_op(op, &v0, &mut warns).ok()
                }
                ("+" | "-" | "*" | "/", [(None, a0), (None, a1)]) => {
                    let left_v = try_eval_pure_fast_expr(vm, a0, slots, plan, enclosing_env)?;
                    let right_v = try_eval_pure_fast_expr(vm, a1, slots, plan, enclosing_env)?;
                    if left_v.is_object() || right_v.is_object() {
                        return None;
                    }
                    let mut warns = Vec::new();
                    let res = eval_binary_arith_owned(op, left_v, right_v, &mut warns).ok()?;
                    warns.is_empty().then_some(res)
                }
                _ => None,
            }
        }
    }
}

/// Evaluates `raw_args` without allocating promises when every argument is pure/eager.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `raw_args` - Raw `(tag, expr)` pairs.
/// * `slots` - Active caller local slots.
/// * `plan` - Active caller [`CompiledClosurePlan`].
/// * `enclosing_env` - Caller closure lexical `env_id`.
///
/// # Returns
/// `Some(eval_args)` when all args are pure/eager, `None` when any arg requires lazy promises.
pub(super) fn try_eval_pure_fast_args(
    vm: &Vm,
    raw_args: &[(Option<String>, RVal)],
    slots: &[Option<RVal>],
    plan: &CompiledClosurePlan,
    enclosing_env: u32,
) -> Option<Vec<(Option<String>, RVal)>> {
    let mut out = Vec::with_capacity(raw_args.len());
    for (tag, expr) in raw_args {
        let val = try_eval_pure_fast_expr(vm, expr, slots, plan, enclosing_env)?;
        out.push((tag.clone(), val));
    }
    Some(out)
}

/// Reads a captured lexical upvalue via generational `UpvalueSlot` lookup.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `upval` - Upvalue descriptor index.
/// * `enclosing_env` - Closure lexical `env_id`.
///
/// # Returns
/// Resolved [`RVal`].
///
/// # Errors
/// Propagates unbound-symbol or promise forcing errors.
pub(super) fn exec_load_upvalue(
    vm: &mut Vm,
    plan: &CompiledClosurePlan,
    upval: UpvalueIdx,
    enclosing_env: u32,
) -> FlowResult<RVal> {
    let Some(spec) = plan.upvalues.get(upval.index()).copied() else {
        return Err(rt_err("invalid upvalue descriptor").into());
    };
    let name = plan
        .symbols
        .get(usize::from(spec.sym_idx))
        .map_or("", String::as_str);
    if let Some(env) = vm.resolve_env_gen(spec.env_gen)
        && let Some(VarSlot::Eager(val)) = env.bindings.get(name)
    {
        return Ok(val.clone());
    }
    vm.lookup_var(enclosing_env, name, false)
}

/// Mutates a captured lexical upvalue (`var <<- val`) via its generational `EnvSlot`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `upval` - Upvalue descriptor index.
/// * `enclosing_env` - Closure lexical `env_id`.
/// * `val` - Assigned [`RVal`].
///
/// # Returns
/// `Ok(())` when mutation succeeds.
///
/// # Errors
/// Propagates sealed-namespace (`E1404`) or locked-binding errors.
pub(super) fn exec_store_upvalue(
    vm: &mut Vm,
    plan: &CompiledClosurePlan,
    upval: UpvalueIdx,
    enclosing_env: u32,
    val: RVal,
) -> FlowResult<()> {
    let Some(spec) = plan.upvalues.get(upval.index()).copied() else {
        return Ok(());
    };
    let name = plan
        .symbols
        .get(usize::from(spec.sym_idx))
        .cloned()
        .unwrap_or_default();
    if spec.env_gen.slot != Vm::BASE_ENV
        && spec.env_gen.slot != Vm::EMPTY_ENV
        && vm
            .resolve_env_gen(spec.env_gen)
            .is_some_and(|e| e.bindings.contains_key(&name))
    {
        return vm.write_var_checked(spec.env_gen.slot, name, val);
    }
    vm.super_set_from_parent_checked(Some(enclosing_env), name, val)
}

/// Evaluates a 1-argument generic receiver expression without allocating a shadow frame.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `expr` - Receiver expression at a confirmed 1-arg S3/S4 generic call site.
/// * `slots` - Synced active local slots.
/// * `plan` - Active caller [`CompiledClosurePlan`].
/// * `enclosing_env` - Caller closure lexical `env_id`.
///
/// # Returns
/// `Some(RVal)` when evaluated cleanly without warnings or errors, else `None`.
fn try_eval_generic_receiver_expr(
    vm: &Vm,
    expr: &RVal,
    slots: &[Option<RVal>],
    plan: &CompiledClosurePlan,
    enclosing_env: u32,
) -> Option<RVal> {
    if let Some(v) = try_eval_pure_fast_expr(vm, expr, slots, plan, enclosing_env) {
        return Some(v);
    }
    let RVal::Call(lc) = unwrap_parens(expr) else {
        return None;
    };
    let op = sym_str(&lc.head);
    if !matches!(op, "[" | "[[") || vm.base_guard_epoch != BaseGuardEpoch::INITIAL {
        return None;
    }
    let [(None, base_e), (None, idx_e)] = lc.args.as_slice() else {
        return None;
    };
    let base_v = try_eval_pure_fast_expr(vm, base_e, slots, plan, enclosing_env)?;
    if base_v.is_object() {
        return None;
    }
    let idx_v = try_eval_pure_fast_expr(vm, idx_e, slots, plan, enclosing_env)?;
    let mut warns = Vec::new();
    let res = if op == "[[" {
        eval_subset_double(&base_v, &[idx_v], true, &mut warns).ok()?
    } else {
        eval_subset_single(&base_v, &[idx_v], true, &mut warns).ok()?
    };
    warns.is_empty().then_some(res)
}

/// Executes `FastRegOp::CallGeneric` via the call site's 4-way S3/S4 PIC or dynamic fallback.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `act` - Active caller [`FastCallActivation`].
/// * `stack` - Active [`FastExecStack`].
/// * `pic_idx` - Call-site [`PicSlotIdx`] in `plan.pics`.
/// * `sym_idx` - Callee symbol index in `plan.symbols`.
/// * `raw_args` - Single-element raw call argument slice.
///
/// # Returns
/// Dispatched callee [`FlowResult`].
///
/// # Errors
/// Propagates lookup, dispatch, or callee evaluation errors.
pub(super) fn exec_fast_call_generic(
    vm: &mut Vm,
    act: FastCallActivation<'_>,
    stack: &mut FastExecStack,
    pic_idx: PicSlotIdx,
    sym_idx: u16,
    raw_args: &[(Option<String>, RVal)],
) -> FlowResult {
    let fname = act
        .plan
        .symbols
        .get(usize::from(sym_idx))
        .map_or("", String::as_str);
    if let Some(RVal::Closure(callee_cl)) = vm.lookup_callable_opt(act.cl.env_id, fname)
        && let Some(dispatched) =
            try_probe_or_populate_pic(vm, act, stack, pic_idx, &callee_cl, raw_args)
    {
        return dispatched;
    }
    exec_fast_dynamic_call(
        vm,
        act,
        stack,
        DynamicCallSpec {
            local_callee: None,
            sym_idx,
            raw_args,
        },
    )
}

/// Probes or populates the 4-way PIC for a 1-argument S3/S4 generic call site.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `act` - Active caller [`FastCallActivation`].
/// * `stack` - Active [`FastExecStack`].
/// * `pic_idx` - Call-site [`PicSlotIdx`].
/// * `callee_cl` - Resolved generic candidate closure.
/// * `raw_args` - Single-element raw call argument slice.
///
/// # Returns
/// `Some(FlowResult)` when PIC dispatch succeeded, `None` when dynamic fallback is required.
fn try_probe_or_populate_pic(
    vm: &mut Vm,
    act: FastCallActivation<'_>,
    stack: &mut FastExecStack,
    pic_idx: PicSlotIdx,
    callee_cl: &Rc<ClosureVal>,
    raw_args: &[(Option<String>, RVal)],
) -> Option<FlowResult> {
    let gen_kind = act
        .plan
        .pics
        .borrow_mut()
        .get_mut(pic_idx.index())
        .map_or(PicGenericKind::NotGeneric, |p| p.classify_callee(callee_cl));
    let (gname, is_s4) = match &gen_kind {
        PicGenericKind::S3UseMethod(g) => (g.as_ref(), false),
        PicGenericKind::S4StandardGeneric(g) => (g.as_ref(), true),
        PicGenericKind::Unknown | PicGenericKind::NotGeneric => return None,
    };
    sync_unboxed_frame_slots(act.plan, stack, act.bases);
    let slot_len = act.plan.slot_names.len();
    let cur_slots = frame_slots(&stack.local_slots, act.bases.slot, slot_len);
    let (_, expr) = raw_args.first()?;
    let recv = try_eval_generic_receiver_expr(vm, expr, cur_slots, act.plan, act.cl.env_id)?;
    let (sig_id, explicit_cls) = ClassSignatureId::classify(&recv)?;
    let s3_ep = vm.s3_dispatch_epoch;
    let s4_ep = vm.s4_dispatch_epoch;
    let pic_hit = act
        .plan
        .pics
        .borrow_mut()
        .get_mut(pic_idx.index())
        .and_then(|p| p.probe(s3_ep, s4_ep, sig_id, explicit_cls));
    if let Some(hit_cl) = pic_hit
        && let Some(hit_plan) = resolve_or_recompile_fast_plan(vm, &hit_cl)
    {
        return Some(exec_fast_plan(
            vm,
            FastPlanExecReq {
                cl: &hit_cl,
                plan: &hit_plan,
                matched_args: vec![recv],
                caller_env: act.caller_env,
                s3_ctx: None,
            },
        ));
    }
    let explicit_owned = explicit_cls.map(Rc::<str>::from);
    let resolved_method = if is_s4 {
        vm.resolve_single_arg_s4_method(gname, &recv)
    } else {
        let cls_name = explicit_cls
            .or_else(|| implicit_unclassed_s3_class(&recv))
            .unwrap_or_else(|| {
                if recv
                    .attrs()
                    .and_then(|a| a.dim.as_deref())
                    .is_some_and(|d| d.len() == 2)
                {
                    "matrix"
                } else {
                    "array"
                }
            });
        vm.resolve_single_class_use_method(gname, cls_name, act.cl.env_id)
            .map(|(_, mfn, _)| mfn)
    };
    let Some(RVal::Closure(mut mcl)) = resolved_method else {
        return None;
    };
    if mcl.params.len() != 1 {
        return None;
    }
    let mplan = upgrade_closure_fast_plan_in_place(vm, &mut mcl)?;
    let _ = act
        .plan
        .pics
        .borrow_mut()
        .get_mut(pic_idx.index())
        .map(|p| {
            p.insert(S3PicEntry {
                s3_epoch: s3_ep,
                s4_epoch: s4_ep,
                sig_id,
                explicit_class: explicit_owned,
                target_method: mcl.clone(),
            });
        });
    Some(exec_fast_plan(
        vm,
        FastPlanExecReq {
            cl: &mcl,
            plan: &mplan,
            matched_args: vec![recv],
            caller_env: act.caller_env,
            s3_ctx: None,
        },
    ))
}
