// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Single-pass `ROOKAOT\x02` deduplicated string-pool and `RVal` binary serializer.

use super::{V2Encoder, encode_cmp_kind, encode_i32_arith};
use crate::fast_plan::{
    ClosurePurityTier, CompiledClosurePlan, I32SelfOp, RegIdx, SelfCallPayload, UnboxedSlotSync,
};
use rook_core::RLogical;
use rook_eval_core::coerce::materialize_altrep_to_atomic;
use rook_eval_core::value::{AtomicStorage, ClosureVal, CompactSeqMode, RAttrs, RVal};

impl V2Encoder {
    /// Writes an opcode `tag` followed by two `u16` varint operands.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `a` - First `u16` operand.
    /// * `b` - Second `u16` operand.
    pub(super) fn write_op_u16_2(&mut self, tag: u8, a: u16, b: u16) {
        self.write_u8(tag);
        self.write_u16_var(a);
        self.write_u16_var(b);
    }

    /// Writes an opcode `tag` followed by three `u16` varint operands.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `a` - First `u16` operand.
    /// * `b` - Second `u16` operand.
    /// * `c` - Third `u16` operand.
    pub(super) fn write_op_u16_3(&mut self, tag: u8, a: u16, b: u16, c: u16) {
        self.write_u8(tag);
        self.write_u16_var(a);
        self.write_u16_var(b);
        self.write_u16_var(c);
    }

    /// Writes `(tag, a_u16, b_u16, flag_bool)`.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `a` - First `u16` operand.
    /// * `b` - Second `u16` operand.
    /// * `flag` - Trailing boolean flag.
    pub(super) fn write_op_u16_2_bool(&mut self, tag: u8, a: u16, b: u16, flag: bool) {
        self.write_op_u16_2(tag, a, b);
        self.write_bool(flag);
    }

    /// Writes `(tag, a_u16, b_u16, opt_dst)`.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `a` - First `u16` operand.
    /// * `b` - Second `u16` operand.
    /// * `dst` - Optional destination [`RegIdx`].
    pub(super) fn write_op_u16_2_opt_reg(&mut self, tag: u8, a: u16, b: u16, dst: Option<RegIdx>) {
        self.write_op_u16_2(tag, a, b);
        self.write_opt_reg(dst);
    }

    /// Writes `(tag, dst_u16, kind_u8, src_u16)`.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `dst` - Destination register raw `u16`.
    /// * `kind` - Operator sub-tag byte.
    /// * `src` - Source register raw `u16`.
    pub(super) fn write_op_unary_kind(&mut self, tag: u8, dst: u16, kind: u8, src: u16) {
        self.write_u8(tag);
        self.write_u16_var(dst);
        self.write_u8(kind);
        self.write_u16_var(src);
    }

    /// Writes `(tag, dst_u16, kind_u8, lhs_u16, rhs_u16)` for binary arithmetic/comparison ops.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `dst` - Destination register raw `u16`.
    /// * `kind` - Operator sub-tag byte.
    /// * `operands` - `(lhs, rhs)` raw `u16` registers.
    pub(super) fn write_op_bin_kind(&mut self, tag: u8, dst: u16, kind: u8, operands: (u16, u16)) {
        self.write_u8(tag);
        self.write_u16_var(dst);
        self.write_u8(kind);
        self.write_u16_var(operands.0);
        self.write_u16_var(operands.1);
    }

    /// Writes `(tag, dst_u16, flag_bool, lhs_u16, rhs_u16)`.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `dst` - First `u16` operand.
    /// * `flag` - Boolean modifier flag.
    /// * `operands` - `(a, b)` trailing `u16` operands.
    pub(super) fn write_op_bool_pair(
        &mut self,
        tag: u8,
        dst: u16,
        flag: bool,
        operands: (u16, u16),
    ) {
        self.write_u8(tag);
        self.write_u16_var(dst);
        self.write_bool(flag);
        self.write_u16_var(operands.0);
        self.write_u16_var(operands.1);
    }

    /// Writes `(tag, a_u16, pc_u32)`.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `a` - Register raw `u16`.
    /// * `pc` - Branch target PC.
    pub(super) fn write_op_u16_u32(&mut self, tag: u8, a: u16, pc: u32) {
        self.write_u8(tag);
        self.write_u16_var(a);
        self.write_u32_var(pc);
    }

    /// Writes an [`RAttrs`] bundle using compact bitflags (`bit0..=bit4`).
    ///
    /// # Arguments
    /// * `attrs` - Object attributes to serialize.
    fn write_attrs(&mut self, attrs: &RAttrs) {
        if attrs.is_completely_empty() {
            self.write_u8(0);
            return;
        }
        let mut mask: u8 = 0;
        if attrs.names.is_some() {
            mask |= 1;
        }
        if attrs.dim.is_some() {
            mask |= 2;
        }
        if attrs.dimnames.is_some() {
            mask |= 4;
        }
        if attrs.class.is_some() {
            mask |= 8;
        }
        if !attrs.custom.is_empty() {
            mask |= 16;
        }
        self.write_u8(mask);
        if let Some(nms) = &attrs.names {
            self.write_usize(nms.len());
            for nm in nms {
                self.write_opt_str(nm.as_deref());
            }
        }
        if let Some(dims) = &attrs.dim {
            self.write_usize(dims.len());
            for &d in dims {
                self.write_usize(d);
            }
        }
        self.write_dimnames_class_custom(attrs);
    }

    /// Writes `dimnames`, `class`, and `custom` sections of a non-empty [`RAttrs`].
    ///
    /// # Arguments
    /// * `attrs` - Object attributes being serialized.
    fn write_dimnames_class_custom(&mut self, attrs: &RAttrs) {
        if let Some(dn_list) = &attrs.dimnames {
            self.write_usize(dn_list.len());
            for ax in dn_list {
                match ax {
                    None => self.write_bool(false),
                    Some(ax_nms) => {
                        self.write_bool(true);
                        self.write_usize(ax_nms.len());
                        for nm in ax_nms {
                            self.write_opt_str(nm.as_deref());
                        }
                    }
                }
            }
        }
        if let Some(cls) = &attrs.class {
            self.write_usize(cls.len());
            for c in cls {
                self.write_str(c);
            }
        }
        if !attrs.custom.is_empty() {
            self.write_usize(attrs.custom.len());
            for (k, v) in &attrs.custom {
                self.write_str(k);
                self.write_rval(v);
            }
        }
    }

    /// Writes an [`AtomicStorage`] vector payload.
    ///
    /// # Arguments
    /// * `storage` - Atomic vector buffer.
    fn write_atomic(&mut self, storage: &AtomicStorage) {
        match storage {
            AtomicStorage::Raw(v) => {
                self.write_u8(0);
                self.write_usize(v.len());
                self.body.extend_from_slice(v);
            }
            AtomicStorage::Logical(v) => {
                self.write_u8(1);
                self.write_usize(v.len());
                for l in v {
                    self.write_u8(match l {
                        RLogical::False => 0,
                        RLogical::True => 1,
                        RLogical::Na => 2,
                    });
                }
            }
            AtomicStorage::Integer(v) => {
                self.write_u8(2);
                self.write_usize(v.len());
                for i in v {
                    if i.is_na() {
                        self.write_bool(true);
                    } else {
                        self.write_bool(false);
                        self.write_i32_var(i.raw_abi());
                    }
                }
            }
            AtomicStorage::Double(v) => {
                self.write_u8(3);
                self.write_usize(v.len());
                for d in v {
                    self.write_f64_bits(d.to_bits());
                }
            }
            AtomicStorage::Complex(v) => {
                self.write_u8(4);
                self.write_usize(v.len());
                for z in v {
                    self.write_f64_bits(z.re.to_bits());
                    self.write_f64_bits(z.im.to_bits());
                }
            }
            AtomicStorage::Character(v) => {
                self.write_u8(5);
                self.write_usize(v.len());
                for s in v {
                    self.write_opt_str(s.as_deref());
                }
            }
        }
    }

    /// Writes any [`RVal`] (including pre-compiled [`CompiledClosurePlan`]s inside [`RVal::Closure`]).
    ///
    /// # Arguments
    /// * `val` - Runtime value or homoiconic AST expression.
    pub(super) fn write_rval(&mut self, val: &RVal) {
        match val {
            RVal::Null | RVal::ExternalPtr(_) | RVal::WeakRef(_) => self.write_u8(0),
            RVal::MissingArg => self.write_u8(1),
            RVal::Symbol(s) => {
                self.write_u8(2);
                self.write_str(s);
            }
            RVal::Atomic(vb) => {
                self.write_u8(3);
                self.write_atomic(&vb.storage);
                self.write_attrs(&vb.attrs);
            }
            RVal::CompactSeq(seq, mode, attrs) => {
                self.write_u8(4);
                self.write_i64_var(seq.start);
                self.write_i64_var(seq.step);
                self.write_u64_var(seq.len);
                self.write_u8(match mode {
                    CompactSeqMode::Integer => 0,
                    CompactSeqMode::Double => 1,
                });
                self.write_attrs(attrs);
            }
            RVal::List(lb) => {
                self.write_u8(5);
                self.write_usize(lb.elems.len());
                for elem in &lb.elems {
                    self.write_rval(elem);
                }
                self.write_bool(lb.is_pairlist);
                self.write_bool(lb.is_expr_vec);
                self.write_attrs(&lb.attrs);
            }
            RVal::Call(lc) => {
                self.write_u8(6);
                self.write_rval(&lc.head);
                self.write_raw_args(&lc.args);
                self.write_attrs(&lc.attrs);
            }
            RVal::Closure(cl) => self.write_closure_val(cl),
            RVal::Builtin(name) => {
                self.write_u8(8);
                self.write_str(name);
            }
            RVal::Env(eid) => {
                self.write_u8(9);
                self.write_u32_var(*eid);
            }
            RVal::S4(s4) => {
                self.write_u8(10);
                self.write_str(&s4.class_name);
                self.write_usize(s4.slots.len());
                for (k, v) in &s4.slots {
                    self.write_str(k);
                    self.write_rval(v);
                }
            }
            RVal::AltRep(ab) => {
                if let Ok(mat) = materialize_altrep_to_atomic(ab) {
                    self.write_rval(&mat);
                } else {
                    self.write_u8(0);
                }
            }
        }
    }

    /// Serializes a [`ClosureVal`] and its optional [`CompiledClosurePlan`].
    ///
    /// # Arguments
    /// * `cl` - Closure value to encode.
    fn write_closure_val(&mut self, cl: &ClosureVal) {
        self.write_u8(7);
        self.write_u32_var(cl.id);
        self.write_usize(cl.params.len());
        for p in &cl.params {
            self.write_str(&p.name);
            match &p.default_expr {
                None => self.write_bool(false),
                Some(def) => {
                    self.write_bool(true);
                    self.write_rval(def);
                }
            }
            self.write_bool(p.is_dots);
        }
        self.write_rval(&cl.body);
        self.write_u32_var(cl.env_id);
        self.write_u8(match cl.purity_tier {
            ClosurePurityTier::EligibleFastPlan => 0,
            ClosurePurityTier::DynamicFallbackOnly => 1,
        });
        match &cl.fast_plan {
            None => self.write_bool(false),
            Some(plan) => {
                self.write_bool(true);
                self.write_compiled_plan(plan);
            }
        }
    }

    /// Writes a `(Option<String>, RVal)` raw fallback argument list.
    ///
    /// # Arguments
    /// * `raw_args` - Slice of `(optional_tag, expr)` pairs.
    pub(super) fn write_raw_args(&mut self, raw_args: &[(Option<String>, RVal)]) {
        self.write_usize(raw_args.len());
        for (tag, expr) in raw_args {
            self.write_opt_str(tag.as_deref());
            self.write_rval(expr);
        }
    }

    /// Writes a [`SelfCallPayload`].
    ///
    /// # Arguments
    /// * `payload` - Self-call metadata.
    pub(super) fn write_self_call_payload(&mut self, payload: &SelfCallPayload) {
        self.write_u16_var(payload.sym_idx);
        self.write_usize(payload.arg_regs.len());
        for r in &payload.arg_regs {
            self.write_u16_var(r.raw());
        }
        self.write_raw_args(&payload.raw_args);
    }

    /// Serializes a complete [`CompiledClosurePlan`] into `self.body`.
    ///
    /// # Arguments
    /// * `plan` - Pre-compiled closure register plan.
    fn write_compiled_plan(&mut self, plan: &CompiledClosurePlan) {
        self.write_u64_var(plan.compiled_epoch.raw());
        self.write_u32_var(plan.enclosing_env.slot);
        self.write_u32_var(plan.enclosing_env.generation);
        self.write_opt_str(plan.self_name.as_deref());
        self.write_usize(plan.slot_names.len());
        for s in &plan.slot_names {
            self.write_str(s);
        }
        self.write_usize(plan.upvalues.len());
        for u in &plan.upvalues {
            self.write_u32_var(u.env_gen.slot);
            self.write_u32_var(u.env_gen.generation);
            self.write_u16_var(u.sym_idx);
        }
        self.write_usize(plan.guarded_syms.len());
        for g in &plan.guarded_syms {
            self.write_str(g);
        }
        self.write_usize(plan.pics.len());
        self.write_usize(plan.param_count);
        self.write_usize(plan.reg_count);
        self.write_usize(plan.f64_reg_count);
        self.write_usize(plan.i32_reg_count);
        self.write_usize(plan.bool_reg_count);
        self.write_usize(plan.small_vec_count);
        self.write_plan_unboxed_tables(plan);
        self.write_usize(plan.consts.len());
        for c in &plan.consts {
            self.write_rval(c);
        }
        self.write_usize(plan.symbols.len());
        for sym in &plan.symbols {
            self.write_str(sym);
        }
        self.write_usize(plan.ops.len());
        for op in &plan.ops {
            self.write_fast_op(op);
        }
    }

    /// Serializes `entry_f64_formals`, `slot_unboxed_sync`, and `unboxed_self_prog` for `plan`.
    ///
    /// # Arguments
    /// * `plan` - Pre-compiled closure register plan.
    fn write_plan_unboxed_tables(&mut self, plan: &CompiledClosurePlan) {
        self.write_usize(plan.entry_f64_formals.len());
        for &(slot, freg, breg) in &plan.entry_f64_formals {
            self.write_u16_var(slot.raw());
            self.write_u16_var(freg.raw());
            self.write_u16_var(breg.raw());
        }
        self.write_usize(plan.slot_unboxed_sync.len());
        for &(slot, sync) in &plan.slot_unboxed_sync {
            self.write_u16_var(slot.raw());
            match sync {
                UnboxedSlotSync::F64(r) => {
                    self.write_u8(0);
                    self.write_u16_var(r.raw());
                }
                UnboxedSlotSync::I32(r) => {
                    self.write_u8(1);
                    self.write_u16_var(r.raw());
                }
                UnboxedSlotSync::SmallVec(sv) => {
                    self.write_u8(2);
                    self.write_u16_var(sv.raw());
                }
            }
        }
        match &plan.unboxed_self_prog {
            None => self.write_bool(false),
            Some(prog) => {
                self.write_bool(true);
                self.write_u16_var(prog.param_count);
                self.write_u16_var(prog.frame_regs);
                self.write_usize(prog.ops.len());
                for op in &prog.ops {
                    self.write_i32_self_op(op);
                }
            }
        }
    }

    /// Serializes one [`I32SelfOp`] instruction.
    ///
    /// # Arguments
    /// * `op` - Unboxed `i32` self-recursion opcode.
    fn write_i32_self_op(&mut self, op: &I32SelfOp) {
        match op {
            I32SelfOp::Const { dst, val } => {
                self.write_u8(0);
                self.write_u16_var(dst.raw());
                self.write_i32_var(*val);
            }
            I32SelfOp::Move { dst, src } => self.write_op_u16_2(1, dst.raw(), src.raw()),
            I32SelfOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                self.write_op_bin_kind(
                    2,
                    dst.raw(),
                    encode_i32_arith(*kind),
                    (lhs.raw(), rhs.raw()),
                );
            }
            I32SelfOp::JumpIfNotCmp {
                kind,
                lhs,
                rhs,
                target_pc,
            } => {
                self.write_u8(3);
                self.write_u8(encode_cmp_kind(*kind));
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
                self.write_u32_var(*target_pc);
            }
            I32SelfOp::Jump { target_pc } => {
                self.write_u8(4);
                self.write_u32_var(*target_pc);
            }
            I32SelfOp::SelfCall { dst, args } => {
                self.write_u8(5);
                self.write_u16_var(dst.raw());
                self.write_usize(args.len());
                for a in args {
                    self.write_u16_var(a.raw());
                }
            }
            I32SelfOp::TailSelfCall { args } => {
                self.write_u8(6);
                self.write_usize(args.len());
                for a in args {
                    self.write_u16_var(a.raw());
                }
            }
            I32SelfOp::Return { src } => {
                self.write_u8(7);
                self.write_u16_var(src.raw());
            }
        }
    }
}
