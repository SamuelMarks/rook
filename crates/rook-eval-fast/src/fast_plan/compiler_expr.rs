// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Expression, arithmetic, subsetting, assignment, and `CompiledClosurePlan` compiler entrypoints.

use super::eligibility::{
    collect_eligible_slots, collect_guarded_syms, dollar_field_name, extract_subassign_lhs,
    is_valid_local_slot_name, sym_str,
};
use super::indices::{BaseGuardEpoch, LocalSlotIdx, PicSlotIdx, RegIdx, UpvalueIdx, UpvalueSlot};
use super::opcodes::{FastCmpKind, FastRegOp, FastUnaryKind};
use super::{CompiledClosurePlan, PlanBuilder};
use crate::fast_scalar::{
    BoolRegIdx, F64RegIdx, I32RegIdx, SlotStaticRep, classify_closure_slots,
    compile_unboxed_i32_self_program,
};
use rook_eval_core::oop::PicTable;
use rook_eval_core::value::{FormalSpec, LangCall, RVal};
use rook_eval_core::vm::{EnvGenId, Vm};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Complete compilation request passed to [`compile_closure_plan_full`].
#[derive(Debug, Clone, Copy)]
pub struct FullPlanCompileReq<'a> {
    /// Closure formal parameters.
    pub params: &'a [FormalSpec],
    /// Closure body expression.
    pub body: &'a RVal,
    /// Current [`BaseGuardEpoch`].
    pub compiled_epoch: BaseGuardEpoch,
    /// Generational [`EnvGenId`] of the enclosing lexical scope.
    pub enclosing_env: EnvGenId,
    /// Optional `.GlobalEnv` self-binding symbol.
    pub self_name: Option<&'a str>,
    /// Registered `.GlobalEnv` native kernel `(KernelId, arity)` map.
    pub known_kernels: &'a BTreeMap<String, (rook_rt_core::KernelId, u16)>,
    /// Pre-resolved `(symbol_name, target_env_gen)` pairs for captured upvalues.
    pub upvalue_envs: &'a [(String, EnvGenId)],
}

/// Compiles `(params, body)` into a [`CompiledClosurePlan`] in `.GlobalEnv` when eligible.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
) -> Option<Rc<CompiledClosurePlan>> {
    compile_closure_plan_with_name(params, body, compiled_epoch, None)
}

/// Compiles `(params, body)` for a lexical `enclosing_env` and pre-resolved `upvalue_envs`.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
/// * `enclosing_env` - Generational [`EnvGenId`] of the enclosing lexical environment.
/// * `upvalue_envs` - Pre-resolved `(symbol_name, target_env_gen)` pairs for captured upvalues.
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan_for_env(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
    enclosing_env: EnvGenId,
    upvalue_envs: &[(String, EnvGenId)],
) -> Option<Rc<CompiledClosurePlan>> {
    let empty_kernels = BTreeMap::new();
    compile_closure_plan_full(FullPlanCompileReq {
        params,
        body,
        compiled_epoch,
        enclosing_env,
        self_name: None,
        known_kernels: &empty_kernels,
        upvalue_envs,
    })
}

/// Compiles `(params, body)` with an optional `.GlobalEnv` `self_name` for direct self-recursion.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
/// * `self_name` - Optional bound `.GlobalEnv` variable name for direct self-recursion.
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan_with_name(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
    self_name: Option<&str>,
) -> Option<Rc<CompiledClosurePlan>> {
    compile_closure_plan_with_kernels(params, body, compiled_epoch, self_name, &BTreeMap::new())
}

/// Compiles `(params, body)` with optional `self_name` and registered native `@rook_fn_*` kernels.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
/// * `self_name` - Optional bound `.GlobalEnv` variable name for self-recursion or native entry.
/// * `known_kernels` - Registered `.GlobalEnv` native kernel `(KernelId, arity)` map.
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan_with_kernels(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
    self_name: Option<&str>,
    known_kernels: &BTreeMap<String, (rook_rt_core::KernelId, u16)>,
) -> Option<Rc<CompiledClosurePlan>> {
    compile_closure_plan_full(FullPlanCompileReq {
        params,
        body,
        compiled_epoch,
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name,
        known_kernels,
        upvalue_envs: &[],
    })
}

/// Compiles a closure with full generational `enclosing_env`, upvalues, `self_name`, and kernels.
///
/// # Arguments
/// * `req` - [`FullPlanCompileReq`] compilation bundle.
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan_full(req: FullPlanCompileReq<'_>) -> Option<Rc<CompiledClosurePlan>> {
    let mut slot_names = Vec::new();
    if !collect_eligible_slots(req.params, req.body, &mut slot_names) {
        return None;
    }
    let mut guarded_syms = Vec::new();
    collect_guarded_syms(req.body, &mut guarded_syms);
    let valid_self = (req.enclosing_env.slot == Vm::GLOBAL_ENV)
        .then_some(req.self_name)
        .flatten()
        .filter(|nm| is_valid_local_slot_name(nm) && !slot_names.iter().any(|s| s == *nm))
        .map(str::to_owned);
    let unboxed_self_prog = compile_unboxed_i32_self_program(
        valid_self.as_deref(),
        req.params.len(),
        &slot_names,
        req.body,
    );
    let slot_plan = classify_closure_slots(req.body, req.params.len(), &slot_names);
    let mut builder = PlanBuilder {
        closure_body: req.body.clone(),
        enclosing_env: req.enclosing_env,
        upvalue_env_hints: req
            .upvalue_envs
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect(),
        upvalues: Vec::new(),
        self_name: valid_self.clone(),
        known_kernels: if req.enclosing_env.slot == Vm::GLOBAL_ENV {
            req.known_kernels.clone()
        } else {
            BTreeMap::new()
        },
        param_count: req.params.len(),
        slot_names,
        slot_reps: slot_plan.reps,
        unmutated_formals: slot_plan.unmutated_formals,
        entry_f64_formals: Vec::new(),
        const_i32_bindings: BTreeMap::new(),
        reserved_f64_regs: slot_plan.reserved_f64_regs,
        next_reg: 1,
        next_f64_reg: slot_plan.reserved_f64_regs,
        next_i32_reg: slot_plan.reserved_i32_regs,
        next_bool_reg: 0,
        next_pic_slot: 0,
        consts: Vec::new(),
        symbols: Vec::new(),
        ops: Vec::new(),
        deferred_axpy_stubs: Vec::new(),
        loop_stack: Vec::new(),
        active_for_depth: 0,
    };
    let ret_reg = builder.lower_expr(req.body, true, true);
    builder.ops.push(FastRegOp::Return { src: ret_reg });
    builder.emit_deferred_axpy_stubs();
    Some(Rc::new(CompiledClosurePlan {
        compiled_epoch: req.compiled_epoch,
        enclosing_env: req.enclosing_env,
        self_name: valid_self,
        slot_names: builder.slot_names,
        upvalues: builder.upvalues,
        guarded_syms,
        pics: PicTable::with_count(usize::from(builder.next_pic_slot)),
        param_count: builder.param_count,
        reg_count: usize::from(builder.next_reg),
        f64_reg_count: usize::from(builder.next_f64_reg),
        i32_reg_count: usize::from(builder.next_i32_reg),
        bool_reg_count: usize::from(builder.next_bool_reg),
        small_vec_count: usize::from(slot_plan.small_vec_count),
        entry_f64_formals: builder.entry_f64_formals,
        slot_unboxed_sync: slot_plan.sync_entries,
        unboxed_self_prog,
        consts: builder.consts,
        symbols: builder.symbols,
        ops: builder.ops,
    }))
}

impl PlanBuilder {
    /// Allocates a fresh virtual register [`RegIdx`].
    ///
    /// # Returns
    /// Fresh [`RegIdx`].
    pub(super) const fn alloc_reg(&mut self) -> RegIdx {
        let id = self.next_reg;
        self.next_reg = self.next_reg.saturating_add(1);
        RegIdx::from_raw(id)
    }

    /// Allocates a fresh unboxed `f64` register [`F64RegIdx`].
    ///
    /// # Returns
    /// Fresh [`F64RegIdx`].
    pub(super) const fn alloc_f64_reg(&mut self) -> F64RegIdx {
        let id = self.next_f64_reg;
        self.next_f64_reg = self.next_f64_reg.saturating_add(1);
        F64RegIdx::from_raw(id)
    }

    /// Allocates a fresh unboxed `i32` register [`I32RegIdx`].
    ///
    /// # Returns
    /// Fresh [`I32RegIdx`].
    pub(super) const fn alloc_i32_reg(&mut self) -> I32RegIdx {
        let id = self.next_i32_reg;
        self.next_i32_reg = self.next_i32_reg.saturating_add(1);
        I32RegIdx::from_raw(id)
    }

    /// Allocates a fresh 4-way [`PicSlotIdx`] for a 1-argument generic/user call site.
    ///
    /// # Returns
    /// Fresh [`PicSlotIdx`].
    pub(super) const fn alloc_pic(&mut self) -> PicSlotIdx {
        let id = self.next_pic_slot;
        self.next_pic_slot = self.next_pic_slot.saturating_add(1);
        PicSlotIdx::from_raw(id)
    }

    /// Interns a captured lexical upvalue symbol `sym` with its generational [`EnvGenId`].
    ///
    /// # Arguments
    /// * `sym` - Captured lexical variable name.
    ///
    /// # Returns
    /// Interned [`UpvalueIdx`].
    fn intern_upvalue(&mut self, sym: &str) -> UpvalueIdx {
        let sym_idx = self.add_symbol(sym);
        let env_gen = self
            .upvalue_env_hints
            .get(sym)
            .copied()
            .unwrap_or(self.enclosing_env);
        if let Some(pos) = self
            .upvalues
            .iter()
            .position(|u| u.sym_idx == sym_idx && u.env_gen == env_gen)
        {
            return UpvalueIdx::from_raw(u16::try_from(pos).unwrap_or(0));
        }
        let idx = u16::try_from(self.upvalues.len()).unwrap_or(0);
        self.upvalues.push(UpvalueSlot { env_gen, sym_idx });
        UpvalueIdx::from_raw(idx)
    }

    /// Allocates or reuses an entry-cached `(F64RegIdx, BoolRegIdx)` pair for an unmutated formal.
    ///
    /// # Arguments
    /// * `expr` - Candidate formal symbol expression.
    ///
    /// # Returns
    /// `Some((f64_reg, bool_reg))` when `expr` names an unmutated formal parameter.
    pub(super) fn get_or_alloc_entry_formal_f64(
        &mut self,
        expr: &RVal,
    ) -> Option<(F64RegIdx, BoolRegIdx)> {
        let RVal::Symbol(s) = expr else {
            return None;
        };
        let slot = self.find_slot(s)?;
        if !self.unmutated_formals.contains(&slot) {
            return None;
        }
        if let Some(&(_, freg, breg)) = self.entry_f64_formals.iter().find(|&&(fs, ..)| fs == slot)
        {
            return Some((freg, breg));
        }
        let freg = self.alloc_f64_reg();
        let bid = self.next_bool_reg;
        self.next_bool_reg = self.next_bool_reg.saturating_add(1);
        let breg = BoolRegIdx::from_raw(bid);
        self.entry_f64_formals.push((slot, freg, breg));
        Some((freg, breg))
    }

    /// Looks up the inferred [`SlotStaticRep`] of `slot`.
    ///
    /// # Arguments
    /// * `slot` - Target [`LocalSlotIdx`].
    ///
    /// # Returns
    /// [`SlotStaticRep`] (`Dynamic` when out of range).
    pub(super) fn slot_rep(&self, slot: LocalSlotIdx) -> SlotStaticRep {
        self.slot_reps
            .get(slot.index())
            .copied()
            .unwrap_or(SlotStaticRep::Dynamic)
    }

    /// Interns `val` in `self.consts`.
    ///
    /// # Arguments
    /// * `val` - Constant literal [`RVal`].
    ///
    /// # Returns
    /// Constant pool index.
    pub(super) fn add_const(&mut self, val: RVal) -> u16 {
        if let Some(pos) = self.consts.iter().position(|c| c == &val) {
            return u16::try_from(pos).unwrap_or(0);
        }
        let idx = u16::try_from(self.consts.len()).unwrap_or(0);
        self.consts.push(val);
        idx
    }

    /// Interns `sym` in `self.symbols`.
    ///
    /// # Arguments
    /// * `sym` - Symbol or builtin string.
    ///
    /// # Returns
    /// Symbol pool index.
    pub(super) fn add_symbol(&mut self, sym: &str) -> u16 {
        if let Some(pos) = self.symbols.iter().position(|s| s == sym) {
            return u16::try_from(pos).unwrap_or(0);
        }
        let idx = u16::try_from(self.symbols.len()).unwrap_or(0);
        self.symbols.push(sym.to_owned());
        idx
    }

    /// Looks up `name` in `self.slot_names`.
    ///
    /// # Arguments
    /// * `name` - Variable name.
    ///
    /// # Returns
    /// `Some(LocalSlotIdx)` if `name` is a formal or local variable.
    pub(super) fn find_slot(&self, name: &str) -> Option<LocalSlotIdx> {
        self.slot_names
            .iter()
            .position(|s| s == name)
            .map(|i| LocalSlotIdx::from_raw(u16::try_from(i).unwrap_or(0)))
    }

    /// Current instruction offset as `u32`.
    ///
    /// # Returns
    /// Next instruction PC (`u32`).
    pub(super) fn current_pc(&self) -> u32 {
        u32::try_from(self.ops.len()).unwrap_or(0)
    }

    /// Patches the target PC of a previously emitted jump instruction at `inst_idx`.
    ///
    /// # Arguments
    /// * `inst_idx` - Index in `self.ops`.
    /// * `new_target` - Resolved target PC.
    pub(super) fn patch_jump(&mut self, inst_idx: usize, new_target: u32) {
        let _ = self
            .ops
            .get_mut(inst_idx)
            .map(|op| op.patch_target(new_target));
    }

    /// Lowers `expr` into `self.ops`, returning the result [`RegIdx`].
    ///
    /// # Arguments
    /// * `expr` - Pre-validated homoiconic R expression.
    /// * `need_val` - Whether the caller reads the resulting [`RegIdx`].
    /// * `in_tail` - Whether `expr` sits in tail return position of the closure.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    pub(super) fn lower_expr(&mut self, expr: &RVal, need_val: bool, in_tail: bool) -> RegIdx {
        match expr {
            RVal::Symbol(s) => {
                let dst = self.alloc_reg();
                if let Some(slot) = self.find_slot(s) {
                    match self.slot_rep(slot) {
                        SlotStaticRep::UnboxedF64(freg) => {
                            self.ops.push(FastRegOp::BoxF64 { dst, src: freg });
                        }
                        SlotStaticRep::UnboxedI32 { reg, .. } => {
                            self.ops.push(FastRegOp::BoxI32 { dst, src: reg });
                        }
                        SlotStaticRep::FixedF64Vec { sv, .. } => {
                            self.ops.push(FastRegOp::BoxSmallF64Vec { dst, slot, sv });
                        }
                        SlotStaticRep::Dynamic => {
                            self.ops.push(FastRegOp::LoadLocal { dst, slot });
                        }
                    }
                } else if self.enclosing_env.slot == Vm::GLOBAL_ENV {
                    let sym_idx = self.add_symbol(s);
                    self.ops.push(FastRegOp::LoadFree { dst, sym_idx });
                } else {
                    let upval = self.intern_upvalue(s);
                    self.ops.push(FastRegOp::LoadUpvalue { dst, upval });
                }
                dst
            }
            RVal::Call(lc) => self.lower_call(lc, need_val, in_tail),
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
            | RVal::WeakRef(_) => {
                let dst = self.alloc_reg();
                let const_idx = self.add_const(expr.clone());
                self.ops.push(FastRegOp::LoadConst {
                    dst,
                    const_idx,
                    visible: true,
                });
                dst
            }
        }
    }

    /// Lowers a pre-validated [`LangCall`] into `self.ops`.
    ///
    /// # Arguments
    /// * `lc` - Pre-validated call node.
    /// * `need_val` - Whether the expression value is consumed.
    /// * `in_tail` - Whether `lc` sits in tail return position of the closure.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    fn lower_call(&mut self, lc: &LangCall, need_val: bool, in_tail: bool) -> RegIdx {
        let head = sym_str(&lc.head);
        match head {
            "{" => {
                if lc.args.is_empty() {
                    let dst = self.alloc_reg();
                    let const_idx = self.add_const(RVal::Null);
                    self.ops.push(FastRegOp::LoadConst {
                        dst,
                        const_idx,
                        visible: true,
                    });
                    return dst;
                }
                let last_idx = lc.args.len().saturating_sub(1);
                let mut last_reg = RegIdx::from_raw(0);
                for (i, (_, stmt)) in lc.args.iter().enumerate() {
                    let is_last = i == last_idx;
                    last_reg = self.lower_expr(stmt, is_last && need_val, is_last && in_tail);
                }
                last_reg
            }
            "(" => {
                let inner = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let src = self.lower_expr(inner, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::MoveReg {
                    dst,
                    src,
                    visible: true,
                });
                dst
            }
            "if" => self.lower_if(&lc.args, need_val, in_tail),
            "while" => self.lower_while(&lc.args, need_val),
            "repeat" => self.lower_repeat(&lc.args, need_val),
            "for" => self.lower_for(&lc.args, need_val),
            "break" | "next" | "return" => self.lower_transfer_call(head, lc),
            "<<-" => {
                let var_name = lc.args.first().map_or("", |(_, v)| sym_str(v));
                let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let src = self.lower_expr(rhs, true, false);
                let upval = self.intern_upvalue(var_name);
                let dst = need_val.then(|| self.alloc_reg());
                self.ops.push(FastRegOp::StoreUpvalue { upval, src, dst });
                dst.unwrap_or(RegIdx::from_raw(0))
            }
            "<-" | ":=" | "=" => self.lower_assign_call(lc, need_val),
            "&&" | "||" | "!" | "+" | "-" | "*" | "/" | "^" | "%%" | "%/%" => {
                self.lower_arith_or_sc_call(head, lc)
            }
            "==" | "!=" | "<" | "<=" | ">" | ">=" | "&" | "|" | ":" | "[" | "[[" | "$" => {
                self.lower_rel_or_access_call(head, lc)
            }
            _ => self.lower_user_or_builtin_call(lc, head, in_tail),
        }
    }

    /// Lowers `break`, `next`, or `return(...)` control-transfer calls.
    ///
    /// # Arguments
    /// * `head` - Transfer keyword (`"break"`, `"next"`, `"return"`).
    /// * `lc` - Call node.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    fn lower_transfer_call(&mut self, head: &str, lc: &LangCall) -> RegIdx {
        match head {
            "break" => {
                let target_depth = self.loop_stack.last().map_or(0, |l| l.for_depth_on_entry);
                if self.active_for_depth > target_depth {
                    self.ops.push(FastRegOp::ForRangePop { target_depth });
                }
                let j_idx = self.ops.len();
                self.ops.push(FastRegOp::Jump { target_pc: 0 });
                let _ = self
                    .loop_stack
                    .last_mut()
                    .map(|l| l.break_jumps.push(j_idx));
                self.alloc_reg()
            }
            "next" => {
                let cont_opt = self.loop_stack.last().and_then(|l| l.continue_target);
                if let Some(target_pc) = cont_opt {
                    self.ops.push(FastRegOp::Jump { target_pc });
                } else {
                    let j_idx = self.ops.len();
                    self.ops.push(FastRegOp::Jump { target_pc: 0 });
                    let _ = self.loop_stack.last_mut().map(|l| l.next_jumps.push(j_idx));
                }
                self.alloc_reg()
            }
            _ => {
                let ret_reg = if let Some((_, a0)) = lc.args.first() {
                    self.lower_expr(a0, true, self.active_for_depth == 0)
                } else {
                    let dst = self.alloc_reg();
                    let const_idx = self.add_const(RVal::Null);
                    self.ops.push(FastRegOp::LoadConst {
                        dst,
                        const_idx,
                        visible: true,
                    });
                    dst
                };
                if self.active_for_depth > 0 {
                    self.ops.push(FastRegOp::ForRangePop { target_depth: 0 });
                }
                self.ops.push(FastRegOp::Return { src: ret_reg });
                ret_reg
            }
        }
    }

    /// Lowers short-circuit `&&`/`||`, unary `!`/`+`/`-`, and binary arithmetic calls.
    ///
    /// # Arguments
    /// * `head` - Operator symbol.
    /// * `lc` - Call node.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    fn lower_arith_or_sc_call(&mut self, head: &str, lc: &LangCall) -> RegIdx {
        let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let a1 = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        match head {
            "&&" | "||" => {
                let is_or = head == "||";
                let lhs = self.lower_expr(a0, true, false);
                let dst = self.alloc_reg();
                let sc_idx = self.ops.len();
                self.ops.push(FastRegOp::ShortCircuitJump {
                    lhs,
                    is_or,
                    dst,
                    done_pc: 0,
                });
                let rhs = self.lower_expr(a1, true, false);
                self.ops.push(FastRegOp::ShortCircuitCombine {
                    lhs,
                    rhs,
                    is_or,
                    dst,
                });
                let done_pc = self.current_pc();
                self.patch_jump(sc_idx, done_pc);
                dst
            }
            "!" => {
                let src = self.lower_expr(a0, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Unary {
                    dst,
                    kind: FastUnaryKind::Not,
                    src,
                });
                dst
            }
            "+" | "-" if lc.args.len() == 1 => {
                let kind = FastUnaryKind::from_op_str(head).unwrap_or(FastUnaryKind::Plus);
                let src = self.lower_expr(a0, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Unary { dst, kind, src });
                dst
            }
            _ => self.lower_rhs_with_self_update(&RVal::Call(Rc::new(lc.clone())), None),
        }
    }

    /// Lowers relational, vectorized `&`/`|`, colon `:`, `[`/`[[`, and `$` operator calls.
    ///
    /// # Arguments
    /// * `head` - Operator symbol.
    /// * `lc` - Call node.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    fn lower_rel_or_access_call(&mut self, head: &str, lc: &LangCall) -> RegIdx {
        let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let a1 = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        match head {
            "==" | "!=" | "<" | "<=" | ">" | ">=" => {
                let kind = FastCmpKind::from_op_str(head).unwrap_or(FastCmpKind::Eq);
                let lhs = self.lower_expr(a0, true, false);
                let rhs = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Cmp {
                    dst,
                    kind,
                    lhs,
                    rhs,
                });
                dst
            }
            "&" | "|" => {
                let lhs = self.lower_expr(a0, true, false);
                let rhs = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::VecLogic {
                    dst,
                    is_or: head == "|",
                    lhs,
                    rhs,
                });
                dst
            }
            ":" => {
                let start = self.lower_expr(a0, true, false);
                let end = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Colon { dst, start, end });
                dst
            }
            "[" | "[[" => {
                let base = self.lower_expr(a0, true, false);
                let index = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Subset1D {
                    dst,
                    is_double_bracket: head == "[[",
                    base,
                    index,
                });
                dst
            }
            _ => {
                let fname = dollar_field_name(lc).unwrap_or("");
                let base = self.lower_expr(a0, true, false);
                let field_sym_idx = self.add_symbol(fname);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Dollar {
                    dst,
                    base,
                    field_sym_idx,
                });
                dst
            }
        }
    }

    /// Emits a conditional false-branch jump (`JumpIfNotCmp` or `JumpIfFalse`).
    ///
    /// # Arguments
    /// * `cond_expr` - Condition expression.
    ///
    /// # Returns
    /// Emitted branch instruction index in `self.ops`.
    pub(super) fn lower_cond_jump_false(&mut self, cond_expr: &RVal) -> usize {
        if let RVal::Call(lc) = cond_expr
            && let Some(kind) = FastCmpKind::from_op_str(sym_str(&lc.head))
            && let [(None, a0), (None, a1)] = lc.args.as_slice()
        {
            let lhs = self.lower_expr(a0, true, false);
            let rhs = self.lower_expr(a1, true, false);
            let j_idx = self.ops.len();
            self.ops.push(FastRegOp::JumpIfNotCmp {
                kind,
                lhs,
                rhs,
                target_pc: 0,
            });
            return j_idx;
        }
        let cond = self.lower_expr(cond_expr, true, false);
        let j_idx = self.ops.len();
        self.ops.push(FastRegOp::JumpIfFalse { cond, target_pc: 0 });
        j_idx
    }

    /// Lowers `if (cond) then_expr [else else_expr]`.
    ///
    /// # Arguments
    /// * `args` - `[cond, then_expr, optional_else_expr]`.
    /// * `need_val` - Whether the result register is read.
    /// * `in_tail` - Whether this `if` sits in tail return position of the closure.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn lower_if(
        &mut self,
        args: &[(Option<String>, RVal)],
        need_val: bool,
        in_tail: bool,
    ) -> RegIdx {
        let cond_e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let then_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let j_false = self.lower_cond_jump_false(cond_e);
        let out_reg = self.alloc_reg();
        let then_reg = self.lower_expr(then_e, need_val, in_tail);
        if need_val {
            self.ops.push(FastRegOp::MoveReg {
                dst: out_reg,
                src: then_reg,
                visible: true,
            });
        }
        let j_end = self.ops.len();
        self.ops.push(FastRegOp::Jump { target_pc: 0 });
        let false_pc = self.current_pc();
        self.patch_jump(j_false, false_pc);

        if let Some((_, else_e)) = args.get(2) {
            let else_reg = self.lower_expr(else_e, need_val, in_tail);
            if need_val {
                self.ops.push(FastRegOp::MoveReg {
                    dst: out_reg,
                    src: else_reg,
                    visible: true,
                });
            }
        } else {
            let const_idx = self.add_const(RVal::Null);
            self.ops.push(FastRegOp::LoadConst {
                dst: out_reg,
                const_idx,
                visible: false,
            });
        }
        let end_pc = self.current_pc();
        self.patch_jump(j_end, end_pc);
        out_reg
    }

    /// Emits all deferred cold fallback stubs queued for guarded `SmallF64AxpyLocal` instructions.
    pub(super) fn emit_deferred_axpy_stubs(&mut self) {
        let stubs = core::mem::take(&mut self.deferred_axpy_stubs);
        for stub in stubs {
            let deopt_pc = self.current_pc();
            self.patch_jump(stub.axpy_inst_idx, deopt_pc);
            let fb_src =
                self.lower_rhs_with_self_update(&stub.rhs, Some((&stub.var_name, stub.slot)));
            self.ops.push(FastRegOp::StoreLocal {
                slot: stub.slot,
                src: fb_src,
                dst: stub.dst,
            });
            self.ops.push(FastRegOp::Jump {
                target_pc: stub.resume_pc,
            });
        }
    }

    /// Lowers a `lhs <- rhs` or `var[idx] <- rhs` assignment call.
    ///
    /// # Arguments
    /// * `lc` - Assignment [`LangCall`].
    /// * `need_val` - Whether the assignment's invisible value is consumed.
    ///
    /// # Returns
    /// Output [`RegIdx`] (`RegIdx(0)` when `!need_val`).
    fn lower_assign_call(&mut self, lc: &LangCall, need_val: bool) -> RegIdx {
        let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let RVal::Symbol(var_name) = lhs {
            let slot = self
                .find_slot(var_name)
                .unwrap_or(LocalSlotIdx::from_raw(0));
            match self.slot_rep(slot) {
                SlotStaticRep::UnboxedF64(freg) => {
                    self.lower_f64_into(rhs, freg);
                    if let Some(dst) = need_val.then(|| self.alloc_reg()) {
                        self.ops.push(FastRegOp::BoxF64 { dst, src: freg });
                        return dst;
                    }
                    return RegIdx::from_raw(0);
                }
                SlotStaticRep::UnboxedI32 { reg, .. } => {
                    self.lower_i32_into(rhs, reg);
                    if let Some(dst) = need_val.then(|| self.alloc_reg()) {
                        self.ops.push(FastRegOp::BoxI32 { dst, src: reg });
                        return dst;
                    }
                    return RegIdx::from_raw(0);
                }
                SlotStaticRep::FixedF64Vec { len, sv } => {
                    return self.lower_fixed_vec_assign(var_name, slot, (len, sv), rhs, need_val);
                }
                SlotStaticRep::Dynamic => {}
            }
            let src = self.lower_rhs_with_self_update(rhs, Some((var_name, slot)));
            let dst = need_val.then(|| self.alloc_reg());
            self.ops.push(FastRegOp::StoreLocal { slot, src, dst });
            return dst.unwrap_or(RegIdx::from_raw(0));
        }

        let (sub_head, var_name, idx_e) =
            extract_subassign_lhs(lhs).unwrap_or(("[", "", &RVal::Null));
        let slot = self
            .find_slot(var_name)
            .unwrap_or(LocalSlotIdx::from_raw(0));
        if sub_head == "["
            && let SlotStaticRep::FixedF64Vec { sv, .. } = self.slot_rep(slot)
        {
            if !need_val && self.try_emit_vec_add_scaled_prod(slot, sv, idx_e, rhs) {
                return RegIdx::from_raw(0);
            }
            let idx = self.lower_i32_temp(idx_e);
            let val = self.lower_f64_temp(rhs);
            let dst = need_val.then(|| self.alloc_reg());
            self.ops.push(FastRegOp::VecSetF64ByI32InPlace {
                slot,
                sv,
                idx,
                val,
                dst,
            });
            return dst.unwrap_or(RegIdx::from_raw(0));
        }
        let index = self.lower_expr(idx_e, true, false);
        let value = self.lower_expr(rhs, true, false);
        let dst = need_val.then(|| self.alloc_reg());
        self.ops.push(FastRegOp::SubassignLocal1D {
            slot,
            is_double_bracket: sub_head == "[[",
            index,
            value,
            dst,
        });
        dst.unwrap_or(RegIdx::from_raw(0))
    }
}
