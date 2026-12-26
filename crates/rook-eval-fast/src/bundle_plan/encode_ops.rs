// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `ROOKAOT\x02` binary opcode serializer for all 58 [`FastRegOp`] variants.

use super::{V2Encoder, encode_arith_kind, encode_cmp_kind, encode_math1_op, encode_unary_kind};
use crate::fast_plan::{
    BoolRegIdx, ElementalKernelOp, F64RegIdx, FastCmpKind, FastRegOp, LocalSlotIdx,
    MandelbrotLoopPayload, NativeCallPayload, RegIdx, SmallVecSlotIdx,
};

impl V2Encoder {
    /// Serializes one [`FastRegOp`] instruction exhaustively across all 58 variants (`0..=57`).
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    pub(super) fn write_fast_op(&mut self, op: &FastRegOp) {
        self.write_fast_op_a(op);
        self.write_fast_op_b1(op);
        self.write_fast_op_b2(op);
        self.write_fast_op_c(op);
        self.write_fast_op_d(op);
        self.write_fast_op_e1(op);
        self.write_fast_op_e2(op);
    }

    /// Serializes [`FastRegOp`] variants `0..=11` (constants, locals, arithmetic, logic, colon).
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    fn write_fast_op_a(&mut self, op: &FastRegOp) {
        match op {
            FastRegOp::LoadConst {
                dst,
                const_idx,
                visible,
            } => {
                self.write_op_u16_2_bool(0, dst.raw(), *const_idx, *visible);
            }
            FastRegOp::MoveReg { dst, src, visible } => {
                self.write_op_u16_2_bool(1, dst.raw(), src.raw(), *visible);
            }
            FastRegOp::LoadLocal { dst, slot } => self.write_op_u16_2(2, dst.raw(), slot.raw()),
            FastRegOp::TakeLocal { dst, slot } => self.write_op_u16_2(3, dst.raw(), slot.raw()),
            FastRegOp::LoadFree { dst, sym_idx } => self.write_op_u16_2(4, dst.raw(), *sym_idx),
            FastRegOp::StoreLocal { slot, src, dst } => {
                self.write_op_u16_2_opt_reg(5, slot.raw(), src.raw(), *dst);
            }
            FastRegOp::Unary { dst, kind, src } => {
                self.write_op_unary_kind(6, dst.raw(), encode_unary_kind(*kind), src.raw());
            }
            FastRegOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                self.write_op_bin_kind(
                    7,
                    dst.raw(),
                    encode_arith_kind(*kind),
                    (lhs.raw(), rhs.raw()),
                );
            }
            FastRegOp::Elemental {
                dst,
                kernel,
                a,
                b,
                c,
            } => {
                self.write_elemental_op(*dst, *kernel, (*a, *b, *c));
            }
            FastRegOp::Cmp {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                self.write_op_bin_kind(
                    9,
                    dst.raw(),
                    encode_cmp_kind(*kind),
                    (lhs.raw(), rhs.raw()),
                );
            }
            FastRegOp::VecLogic {
                dst,
                is_or,
                lhs,
                rhs,
            } => {
                self.write_op_bool_pair(10, dst.raw(), *is_or, (lhs.raw(), rhs.raw()));
            }
            FastRegOp::Colon { dst, start, end } => {
                self.write_op_u16_3(11, dst.raw(), start.raw(), end.raw());
            }
            FastRegOp::Subset1D { .. }
            | FastRegOp::SubassignLocal1D { .. }
            | FastRegOp::Dollar { .. }
            | FastRegOp::Jump { .. }
            | FastRegOp::JumpIfFalse { .. }
            | FastRegOp::JumpIfNotCmp { .. }
            | FastRegOp::ShortCircuitJump { .. }
            | FastRegOp::ShortCircuitCombine { .. }
            | FastRegOp::ForRangeInit { .. }
            | FastRegOp::ForRangeStep { .. }
            | FastRegOp::ForRangePop { .. }
            | FastRegOp::CallBuiltin { .. }
            | FastRegOp::CallDynamic { .. }
            | FastRegOp::SelfCall { .. }
            | FastRegOp::TailSelfCall { .. }
            | FastRegOp::CallNativeKernel { .. }
            | FastRegOp::MandelbrotRecurrenceLoop { .. }
            | FastRegOp::CountLeF64 { .. }
            | FastRegOp::Return { .. }
            | FastRegOp::LoadConstF64 { .. }
            | FastRegOp::LoadConstI32 { .. }
            | FastRegOp::MoveF64 { .. }
            | FastRegOp::MoveI32 { .. }
            | FastRegOp::F64UnaryNeg { .. }
            | FastRegOp::F64Arith { .. }
            | FastRegOp::F64Fma { .. }
            | FastRegOp::F64Math1 { .. }
            | FastRegOp::F64SumSq3Eps { .. }
            | FastRegOp::F64InvR3 { .. }
            | FastRegOp::I32AddImm { .. }
            | FastRegOp::ForIntRangeInit { .. }
            | FastRegOp::ForIntRangeStep { .. }
            | FastRegOp::BoxF64 { .. }
            | FastRegOp::BoxI32 { .. }
            | FastRegOp::BoxSmallF64Vec { .. }
            | FastRegOp::UnboxF64Guard { .. }
            | FastRegOp::ResetZeroSmallF64Vec { .. }
            | FastRegOp::ConstructSmallF64Vec { .. }
            | FastRegOp::VecGetF64ByI32 { .. }
            | FastRegOp::VecSubPairF64 { .. }
            | FastRegOp::VecSetF64ByI32InPlace { .. }
            | FastRegOp::VecAddScaledProdInPlace { .. }
            | FastRegOp::SmallF64AxpyLocal { .. }
            | FastRegOp::LoadUpvalue { .. }
            | FastRegOp::StoreUpvalue { .. }
            | FastRegOp::CallGeneric { .. } => {}
        }
    }

    /// Serializes [`FastRegOp`] variants `12..=17` (subsetting, `$`, and branch jumps).
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    fn write_fast_op_b1(&mut self, op: &FastRegOp) {
        match op {
            FastRegOp::Subset1D {
                dst,
                is_double_bracket,
                base,
                index,
            } => {
                self.write_op_bool_pair(
                    12,
                    dst.raw(),
                    *is_double_bracket,
                    (base.raw(), index.raw()),
                );
            }
            FastRegOp::SubassignLocal1D {
                slot,
                is_double_bracket,
                index,
                value,
                dst,
            } => {
                self.write_subassign_1d_op(
                    slot.raw(),
                    *is_double_bracket,
                    (index.raw(), value.raw()),
                    *dst,
                );
            }
            FastRegOp::Dollar {
                dst,
                base,
                field_sym_idx,
            } => {
                self.write_op_u16_3(14, dst.raw(), base.raw(), *field_sym_idx);
            }
            FastRegOp::Jump { target_pc } => {
                self.write_u8(15);
                self.write_u32_var(*target_pc);
            }
            FastRegOp::JumpIfFalse { cond, target_pc } => {
                self.write_op_u16_u32(16, cond.raw(), *target_pc);
            }
            FastRegOp::JumpIfNotCmp {
                kind,
                lhs,
                rhs,
                target_pc,
            } => {
                self.write_jump_if_not_cmp_op(*kind, lhs.raw(), rhs.raw(), *target_pc);
            }
            FastRegOp::LoadConst { .. }
            | FastRegOp::MoveReg { .. }
            | FastRegOp::LoadLocal { .. }
            | FastRegOp::TakeLocal { .. }
            | FastRegOp::LoadFree { .. }
            | FastRegOp::StoreLocal { .. }
            | FastRegOp::Unary { .. }
            | FastRegOp::BinArith { .. }
            | FastRegOp::Elemental { .. }
            | FastRegOp::Cmp { .. }
            | FastRegOp::VecLogic { .. }
            | FastRegOp::Colon { .. }
            | FastRegOp::ShortCircuitJump { .. }
            | FastRegOp::ShortCircuitCombine { .. }
            | FastRegOp::ForRangeInit { .. }
            | FastRegOp::ForRangeStep { .. }
            | FastRegOp::ForRangePop { .. }
            | FastRegOp::CallBuiltin { .. }
            | FastRegOp::CallDynamic { .. }
            | FastRegOp::SelfCall { .. }
            | FastRegOp::TailSelfCall { .. }
            | FastRegOp::CallNativeKernel { .. }
            | FastRegOp::MandelbrotRecurrenceLoop { .. }
            | FastRegOp::CountLeF64 { .. }
            | FastRegOp::Return { .. }
            | FastRegOp::LoadConstF64 { .. }
            | FastRegOp::LoadConstI32 { .. }
            | FastRegOp::MoveF64 { .. }
            | FastRegOp::MoveI32 { .. }
            | FastRegOp::F64UnaryNeg { .. }
            | FastRegOp::F64Arith { .. }
            | FastRegOp::F64Fma { .. }
            | FastRegOp::F64Math1 { .. }
            | FastRegOp::F64SumSq3Eps { .. }
            | FastRegOp::F64InvR3 { .. }
            | FastRegOp::I32AddImm { .. }
            | FastRegOp::ForIntRangeInit { .. }
            | FastRegOp::ForIntRangeStep { .. }
            | FastRegOp::BoxF64 { .. }
            | FastRegOp::BoxI32 { .. }
            | FastRegOp::BoxSmallF64Vec { .. }
            | FastRegOp::UnboxF64Guard { .. }
            | FastRegOp::ResetZeroSmallF64Vec { .. }
            | FastRegOp::ConstructSmallF64Vec { .. }
            | FastRegOp::VecGetF64ByI32 { .. }
            | FastRegOp::VecSubPairF64 { .. }
            | FastRegOp::VecSetF64ByI32InPlace { .. }
            | FastRegOp::VecAddScaledProdInPlace { .. }
            | FastRegOp::SmallF64AxpyLocal { .. }
            | FastRegOp::LoadUpvalue { .. }
            | FastRegOp::StoreUpvalue { .. }
            | FastRegOp::CallGeneric { .. } => {}
        }
    }

    /// Serializes [`FastRegOp`] variants `18..=23` (short-circuit, `for`-range, builtin call).
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    fn write_fast_op_b2(&mut self, op: &FastRegOp) {
        match op {
            FastRegOp::ShortCircuitJump {
                lhs,
                is_or,
                dst,
                done_pc,
            } => {
                self.write_short_circuit_jump_op(lhs.raw(), *is_or, dst.raw(), *done_pc);
            }
            FastRegOp::ShortCircuitCombine {
                lhs,
                rhs,
                is_or,
                dst,
            } => {
                self.write_op_u16_2_bool(19, lhs.raw(), rhs.raw(), *is_or);
                self.write_u16_var(dst.raw());
            }
            FastRegOp::ForRangeInit {
                seq_src,
                var_slot,
                exit_pc,
            } => {
                self.write_op_u16_2(20, seq_src.raw(), var_slot.raw());
                self.write_u32_var(*exit_pc);
            }
            FastRegOp::ForRangeStep {
                var_slot,
                write_var,
                body_pc,
                exit_pc,
            } => {
                self.write_for_range_step_op(*var_slot, *write_var, *body_pc, *exit_pc);
            }
            FastRegOp::ForRangePop { target_depth } => {
                self.write_u8(22);
                self.write_u16_var(*target_depth);
            }
            FastRegOp::CallBuiltin { dst, sym_idx, args } => {
                self.write_call_builtin_op(*dst, *sym_idx, args);
            }
            FastRegOp::LoadConst { .. }
            | FastRegOp::MoveReg { .. }
            | FastRegOp::LoadLocal { .. }
            | FastRegOp::TakeLocal { .. }
            | FastRegOp::LoadFree { .. }
            | FastRegOp::StoreLocal { .. }
            | FastRegOp::Unary { .. }
            | FastRegOp::BinArith { .. }
            | FastRegOp::Elemental { .. }
            | FastRegOp::Cmp { .. }
            | FastRegOp::VecLogic { .. }
            | FastRegOp::Colon { .. }
            | FastRegOp::Subset1D { .. }
            | FastRegOp::SubassignLocal1D { .. }
            | FastRegOp::Dollar { .. }
            | FastRegOp::Jump { .. }
            | FastRegOp::JumpIfFalse { .. }
            | FastRegOp::JumpIfNotCmp { .. }
            | FastRegOp::CallDynamic { .. }
            | FastRegOp::SelfCall { .. }
            | FastRegOp::TailSelfCall { .. }
            | FastRegOp::CallNativeKernel { .. }
            | FastRegOp::MandelbrotRecurrenceLoop { .. }
            | FastRegOp::CountLeF64 { .. }
            | FastRegOp::Return { .. }
            | FastRegOp::LoadConstF64 { .. }
            | FastRegOp::LoadConstI32 { .. }
            | FastRegOp::MoveF64 { .. }
            | FastRegOp::MoveI32 { .. }
            | FastRegOp::F64UnaryNeg { .. }
            | FastRegOp::F64Arith { .. }
            | FastRegOp::F64Fma { .. }
            | FastRegOp::F64Math1 { .. }
            | FastRegOp::F64SumSq3Eps { .. }
            | FastRegOp::F64InvR3 { .. }
            | FastRegOp::I32AddImm { .. }
            | FastRegOp::ForIntRangeInit { .. }
            | FastRegOp::ForIntRangeStep { .. }
            | FastRegOp::BoxF64 { .. }
            | FastRegOp::BoxI32 { .. }
            | FastRegOp::BoxSmallF64Vec { .. }
            | FastRegOp::UnboxF64Guard { .. }
            | FastRegOp::ResetZeroSmallF64Vec { .. }
            | FastRegOp::ConstructSmallF64Vec { .. }
            | FastRegOp::VecGetF64ByI32 { .. }
            | FastRegOp::VecSubPairF64 { .. }
            | FastRegOp::VecSetF64ByI32InPlace { .. }
            | FastRegOp::VecAddScaledProdInPlace { .. }
            | FastRegOp::SmallF64AxpyLocal { .. }
            | FastRegOp::LoadUpvalue { .. }
            | FastRegOp::StoreUpvalue { .. }
            | FastRegOp::CallGeneric { .. } => {}
        }
    }

    /// Serializes [`FastRegOp`] variants `24..=36` (calls, kernels, return, unboxed moves/arith).
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    fn write_fast_op_c(&mut self, op: &FastRegOp) {
        match op {
            FastRegOp::CallDynamic {
                dst,
                local_callee,
                sym_idx,
                raw_args,
            } => {
                self.write_call_dynamic_op(*dst, *local_callee, *sym_idx, raw_args);
            }
            FastRegOp::SelfCall { dst, payload } => {
                self.write_u8(25);
                self.write_u16_var(dst.raw());
                self.write_self_call_payload(payload);
            }
            FastRegOp::TailSelfCall { payload } => {
                self.write_u8(26);
                self.write_self_call_payload(payload);
            }
            FastRegOp::CallNativeKernel { dst, payload } => {
                self.write_native_kernel_op(*dst, payload);
            }
            FastRegOp::MandelbrotRecurrenceLoop { payload } => self.write_mandelbrot_op(payload),
            FastRegOp::CountLeF64 {
                dst,
                vec_reg,
                lim_reg,
                masked_non_nan,
            } => {
                self.write_op_u16_3(29, dst.raw(), vec_reg.raw(), lim_reg.raw());
                self.write_bool(*masked_non_nan);
            }
            FastRegOp::Return { src } => {
                self.write_u8(30);
                self.write_u16_var(src.raw());
            }
            FastRegOp::LoadConstF64 { dst, bits } => {
                self.write_u8(31);
                self.write_u16_var(dst.raw());
                self.write_f64_bits(*bits);
            }
            FastRegOp::LoadConstI32 { dst, raw } => self.write_load_const_i32_op(dst.raw(), *raw),
            FastRegOp::MoveF64 { dst, src } => self.write_op_u16_2(33, dst.raw(), src.raw()),
            FastRegOp::MoveI32 { dst, src } => self.write_op_u16_2(34, dst.raw(), src.raw()),
            FastRegOp::F64UnaryNeg { dst, src } => self.write_op_u16_2(35, dst.raw(), src.raw()),
            FastRegOp::F64Arith {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                self.write_op_bin_kind(
                    36,
                    dst.raw(),
                    encode_arith_kind(*kind),
                    (lhs.raw(), rhs.raw()),
                );
            }
            FastRegOp::LoadConst { .. }
            | FastRegOp::MoveReg { .. }
            | FastRegOp::LoadLocal { .. }
            | FastRegOp::TakeLocal { .. }
            | FastRegOp::LoadFree { .. }
            | FastRegOp::StoreLocal { .. }
            | FastRegOp::Unary { .. }
            | FastRegOp::BinArith { .. }
            | FastRegOp::Elemental { .. }
            | FastRegOp::Cmp { .. }
            | FastRegOp::VecLogic { .. }
            | FastRegOp::Colon { .. }
            | FastRegOp::Subset1D { .. }
            | FastRegOp::SubassignLocal1D { .. }
            | FastRegOp::Dollar { .. }
            | FastRegOp::Jump { .. }
            | FastRegOp::JumpIfFalse { .. }
            | FastRegOp::JumpIfNotCmp { .. }
            | FastRegOp::ShortCircuitJump { .. }
            | FastRegOp::ShortCircuitCombine { .. }
            | FastRegOp::ForRangeInit { .. }
            | FastRegOp::ForRangeStep { .. }
            | FastRegOp::ForRangePop { .. }
            | FastRegOp::CallBuiltin { .. }
            | FastRegOp::F64Fma { .. }
            | FastRegOp::F64Math1 { .. }
            | FastRegOp::F64SumSq3Eps { .. }
            | FastRegOp::F64InvR3 { .. }
            | FastRegOp::I32AddImm { .. }
            | FastRegOp::ForIntRangeInit { .. }
            | FastRegOp::ForIntRangeStep { .. }
            | FastRegOp::BoxF64 { .. }
            | FastRegOp::BoxI32 { .. }
            | FastRegOp::BoxSmallF64Vec { .. }
            | FastRegOp::UnboxF64Guard { .. }
            | FastRegOp::ResetZeroSmallF64Vec { .. }
            | FastRegOp::ConstructSmallF64Vec { .. }
            | FastRegOp::VecGetF64ByI32 { .. }
            | FastRegOp::VecSubPairF64 { .. }
            | FastRegOp::VecSetF64ByI32InPlace { .. }
            | FastRegOp::VecAddScaledProdInPlace { .. }
            | FastRegOp::SmallF64AxpyLocal { .. }
            | FastRegOp::LoadUpvalue { .. }
            | FastRegOp::StoreUpvalue { .. }
            | FastRegOp::CallGeneric { .. } => {}
        }
    }

    /// Serializes [`FastRegOp`] variants `37..=49` (unboxed FMA/math, int-range, boxing, SROA init).
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    fn write_fast_op_d(&mut self, op: &FastRegOp) {
        match op {
            FastRegOp::F64Fma { dst, a, b, c } => {
                self.write_op_u16_4(37, dst.raw(), a.raw(), (b.raw(), c.raw()));
            }
            FastRegOp::F64Math1 { dst, op, src } => {
                self.write_op_unary_kind(38, dst.raw(), encode_math1_op(*op), src.raw());
            }
            FastRegOp::F64SumSq3Eps {
                dst,
                a,
                b,
                c,
                eps_bits,
            } => {
                self.write_op_u16_4(39, dst.raw(), a.raw(), (b.raw(), c.raw()));
                self.write_f64_bits(*eps_bits);
            }
            FastRegOp::F64InvR3 { dst, src } => self.write_op_u16_2(40, dst.raw(), src.raw()),
            FastRegOp::I32AddImm { dst, src, imm } => {
                self.write_op_u16_2(41, dst.raw(), src.raw());
                self.write_i32_var(*imm);
            }
            FastRegOp::ForIntRangeInit { iv, start, end } => {
                self.write_op_u16_3(42, iv.raw(), start.raw(), end.raw());
            }
            FastRegOp::ForIntRangeStep { body_pc, exit_pc } => {
                self.write_u8(43);
                self.write_u32_var(*body_pc);
                self.write_u32_var(*exit_pc);
            }
            FastRegOp::BoxF64 { dst, src } => self.write_op_u16_2(44, dst.raw(), src.raw()),
            FastRegOp::BoxI32 { dst, src } => self.write_op_u16_2(45, dst.raw(), src.raw()),
            FastRegOp::BoxSmallF64Vec { dst, slot, sv } => {
                self.write_op_u16_3(46, dst.raw(), slot.raw(), sv.raw());
            }
            FastRegOp::UnboxF64Guard { dst, src, deopt_pc } => {
                self.write_op_u16_2(47, dst.raw(), src.raw());
                self.write_u32_var(*deopt_pc);
            }
            FastRegOp::ResetZeroSmallF64Vec { sv, len } => {
                self.write_u8(48);
                self.write_u16_var(sv.raw());
                self.write_u8(*len);
            }
            FastRegOp::ConstructSmallF64Vec {
                slot,
                sv,
                elems,
                dst,
            } => {
                self.write_construct_small_vec_op(*slot, *sv, elems, *dst);
            }
            FastRegOp::LoadConst { .. }
            | FastRegOp::MoveReg { .. }
            | FastRegOp::LoadLocal { .. }
            | FastRegOp::TakeLocal { .. }
            | FastRegOp::LoadFree { .. }
            | FastRegOp::StoreLocal { .. }
            | FastRegOp::Unary { .. }
            | FastRegOp::BinArith { .. }
            | FastRegOp::Elemental { .. }
            | FastRegOp::Cmp { .. }
            | FastRegOp::VecLogic { .. }
            | FastRegOp::Colon { .. }
            | FastRegOp::Subset1D { .. }
            | FastRegOp::SubassignLocal1D { .. }
            | FastRegOp::Dollar { .. }
            | FastRegOp::Jump { .. }
            | FastRegOp::JumpIfFalse { .. }
            | FastRegOp::JumpIfNotCmp { .. }
            | FastRegOp::ShortCircuitJump { .. }
            | FastRegOp::ShortCircuitCombine { .. }
            | FastRegOp::ForRangeInit { .. }
            | FastRegOp::ForRangeStep { .. }
            | FastRegOp::ForRangePop { .. }
            | FastRegOp::CallBuiltin { .. }
            | FastRegOp::CallDynamic { .. }
            | FastRegOp::SelfCall { .. }
            | FastRegOp::TailSelfCall { .. }
            | FastRegOp::CallNativeKernel { .. }
            | FastRegOp::MandelbrotRecurrenceLoop { .. }
            | FastRegOp::CountLeF64 { .. }
            | FastRegOp::Return { .. }
            | FastRegOp::LoadConstF64 { .. }
            | FastRegOp::LoadConstI32 { .. }
            | FastRegOp::MoveF64 { .. }
            | FastRegOp::MoveI32 { .. }
            | FastRegOp::F64UnaryNeg { .. }
            | FastRegOp::F64Arith { .. }
            | FastRegOp::VecGetF64ByI32 { .. }
            | FastRegOp::VecSubPairF64 { .. }
            | FastRegOp::VecSetF64ByI32InPlace { .. }
            | FastRegOp::VecAddScaledProdInPlace { .. }
            | FastRegOp::SmallF64AxpyLocal { .. }
            | FastRegOp::LoadUpvalue { .. }
            | FastRegOp::StoreUpvalue { .. }
            | FastRegOp::CallGeneric { .. } => {}
        }
    }

    /// Serializes [`FastRegOp`] variants `50..=53` (small-vector element access & scaled prod).
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    fn write_fast_op_e1(&mut self, op: &FastRegOp) {
        match op {
            FastRegOp::VecGetF64ByI32 {
                dst,
                base_slot,
                sv,
                idx,
            } => {
                self.write_op_u16_4(50, dst.raw(), base_slot.raw(), (sv.raw(), idx.raw()));
            }
            FastRegOp::VecSubPairF64 {
                dst,
                base_slot,
                sv,
                idx_a,
                idx_b,
            } => {
                self.write_op_u16_4(51, dst.raw(), base_slot.raw(), (sv.raw(), idx_a.raw()));
                self.write_u16_var(idx_b.raw());
            }
            FastRegOp::VecSetF64ByI32InPlace {
                slot,
                sv,
                idx,
                val,
                dst,
            } => {
                self.write_op_u16_4(52, slot.raw(), sv.raw(), (idx.raw(), val.raw()));
                self.write_opt_reg(*dst);
            }
            FastRegOp::VecAddScaledProdInPlace {
                slot,
                sv,
                idx,
                m_slot,
                m_sv,
                m_idx,
                a,
                b,
                negate,
            } => {
                self.write_vec_add_scaled_prod_op(
                    (*slot, *sv, idx.raw()),
                    (*m_slot, *m_sv, m_idx.raw()),
                    (a.raw(), b.raw(), *negate),
                );
            }
            FastRegOp::LoadConst { .. }
            | FastRegOp::MoveReg { .. }
            | FastRegOp::LoadLocal { .. }
            | FastRegOp::TakeLocal { .. }
            | FastRegOp::LoadFree { .. }
            | FastRegOp::StoreLocal { .. }
            | FastRegOp::Unary { .. }
            | FastRegOp::BinArith { .. }
            | FastRegOp::Elemental { .. }
            | FastRegOp::Cmp { .. }
            | FastRegOp::VecLogic { .. }
            | FastRegOp::Colon { .. }
            | FastRegOp::Subset1D { .. }
            | FastRegOp::SubassignLocal1D { .. }
            | FastRegOp::Dollar { .. }
            | FastRegOp::Jump { .. }
            | FastRegOp::JumpIfFalse { .. }
            | FastRegOp::JumpIfNotCmp { .. }
            | FastRegOp::ShortCircuitJump { .. }
            | FastRegOp::ShortCircuitCombine { .. }
            | FastRegOp::ForRangeInit { .. }
            | FastRegOp::ForRangeStep { .. }
            | FastRegOp::ForRangePop { .. }
            | FastRegOp::CallBuiltin { .. }
            | FastRegOp::CallDynamic { .. }
            | FastRegOp::SelfCall { .. }
            | FastRegOp::TailSelfCall { .. }
            | FastRegOp::CallNativeKernel { .. }
            | FastRegOp::MandelbrotRecurrenceLoop { .. }
            | FastRegOp::CountLeF64 { .. }
            | FastRegOp::Return { .. }
            | FastRegOp::LoadConstF64 { .. }
            | FastRegOp::LoadConstI32 { .. }
            | FastRegOp::MoveF64 { .. }
            | FastRegOp::MoveI32 { .. }
            | FastRegOp::F64UnaryNeg { .. }
            | FastRegOp::F64Arith { .. }
            | FastRegOp::F64Fma { .. }
            | FastRegOp::F64Math1 { .. }
            | FastRegOp::F64SumSq3Eps { .. }
            | FastRegOp::F64InvR3 { .. }
            | FastRegOp::I32AddImm { .. }
            | FastRegOp::ForIntRangeInit { .. }
            | FastRegOp::ForIntRangeStep { .. }
            | FastRegOp::BoxF64 { .. }
            | FastRegOp::BoxI32 { .. }
            | FastRegOp::BoxSmallF64Vec { .. }
            | FastRegOp::UnboxF64Guard { .. }
            | FastRegOp::ResetZeroSmallF64Vec { .. }
            | FastRegOp::ConstructSmallF64Vec { .. }
            | FastRegOp::SmallF64AxpyLocal { .. }
            | FastRegOp::LoadUpvalue { .. }
            | FastRegOp::StoreUpvalue { .. }
            | FastRegOp::CallGeneric { .. } => {}
        }
    }

    /// Serializes [`FastRegOp`] variants `54..=57` (small-vector AXPY, upvalues, PIC generic call).
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    fn write_fast_op_e2(&mut self, op: &FastRegOp) {
        match op {
            FastRegOp::SmallF64AxpyLocal {
                dst_slot,
                dst_sv,
                x_slot,
                x_sv,
                alpha,
                y_slot,
                y_sv,
                negate_term,
                guard_bool,
                dst,
            } => {
                self.write_small_axpy_op(
                    (*dst_slot, *dst_sv),
                    (*x_slot, *x_sv, *y_slot, *y_sv),
                    (*alpha, *negate_term, *guard_bool, *dst),
                );
            }
            FastRegOp::LoadUpvalue { dst, upval } => {
                self.write_op_u16_2(55, dst.raw(), upval.raw());
            }
            FastRegOp::StoreUpvalue { upval, src, dst } => {
                self.write_op_u16_2_opt_reg(56, upval.raw(), src.raw(), *dst);
            }
            FastRegOp::CallGeneric {
                dst,
                pic,
                sym_idx,
                raw_args,
            } => {
                self.write_op_u16_3(57, dst.raw(), pic.raw(), *sym_idx);
                self.write_raw_args(raw_args);
            }
            FastRegOp::LoadConst { .. }
            | FastRegOp::MoveReg { .. }
            | FastRegOp::LoadLocal { .. }
            | FastRegOp::TakeLocal { .. }
            | FastRegOp::LoadFree { .. }
            | FastRegOp::StoreLocal { .. }
            | FastRegOp::Unary { .. }
            | FastRegOp::BinArith { .. }
            | FastRegOp::Elemental { .. }
            | FastRegOp::Cmp { .. }
            | FastRegOp::VecLogic { .. }
            | FastRegOp::Colon { .. }
            | FastRegOp::Subset1D { .. }
            | FastRegOp::SubassignLocal1D { .. }
            | FastRegOp::Dollar { .. }
            | FastRegOp::Jump { .. }
            | FastRegOp::JumpIfFalse { .. }
            | FastRegOp::JumpIfNotCmp { .. }
            | FastRegOp::ShortCircuitJump { .. }
            | FastRegOp::ShortCircuitCombine { .. }
            | FastRegOp::ForRangeInit { .. }
            | FastRegOp::ForRangeStep { .. }
            | FastRegOp::ForRangePop { .. }
            | FastRegOp::CallBuiltin { .. }
            | FastRegOp::CallDynamic { .. }
            | FastRegOp::SelfCall { .. }
            | FastRegOp::TailSelfCall { .. }
            | FastRegOp::CallNativeKernel { .. }
            | FastRegOp::MandelbrotRecurrenceLoop { .. }
            | FastRegOp::CountLeF64 { .. }
            | FastRegOp::Return { .. }
            | FastRegOp::LoadConstF64 { .. }
            | FastRegOp::LoadConstI32 { .. }
            | FastRegOp::MoveF64 { .. }
            | FastRegOp::MoveI32 { .. }
            | FastRegOp::F64UnaryNeg { .. }
            | FastRegOp::F64Arith { .. }
            | FastRegOp::F64Fma { .. }
            | FastRegOp::F64Math1 { .. }
            | FastRegOp::F64SumSq3Eps { .. }
            | FastRegOp::F64InvR3 { .. }
            | FastRegOp::I32AddImm { .. }
            | FastRegOp::ForIntRangeInit { .. }
            | FastRegOp::ForIntRangeStep { .. }
            | FastRegOp::BoxF64 { .. }
            | FastRegOp::BoxI32 { .. }
            | FastRegOp::BoxSmallF64Vec { .. }
            | FastRegOp::UnboxF64Guard { .. }
            | FastRegOp::ResetZeroSmallF64Vec { .. }
            | FastRegOp::ConstructSmallF64Vec { .. }
            | FastRegOp::VecGetF64ByI32 { .. }
            | FastRegOp::VecSubPairF64 { .. }
            | FastRegOp::VecSetF64ByI32InPlace { .. }
            | FastRegOp::VecAddScaledProdInPlace { .. } => {}
        }
    }

    /// Writes `(tag, a, b, cd.0, cd.1)` as a tag byte followed by four `u16` varints.
    ///
    /// # Arguments
    /// * `tag` - Opcode tag byte.
    /// * `a` - First `u16` field.
    /// * `b` - Second `u16` field.
    /// * `cd` - `(c, d)` third and fourth `u16` fields.
    fn write_op_u16_4(&mut self, tag: u8, a: u16, b: u16, cd: (u16, u16)) {
        self.write_op_u16_3(tag, a, b, cd.0);
        self.write_u16_var(cd.1);
    }

    /// Serializes `FastRegOp::SubassignLocal1D` (`13`).
    ///
    /// # Arguments
    /// * `slot` - Target slot raw `u16`.
    /// * `is_double_bracket` - `[[<-` vs `[<-` flag.
    /// * `iv` - `(index_raw, value_raw)` operand registers.
    /// * `dst` - Optional output register.
    fn write_subassign_1d_op(
        &mut self,
        slot: u16,
        is_double_bracket: bool,
        iv: (u16, u16),
        dst: Option<RegIdx>,
    ) {
        self.write_op_bool_pair(13, slot, is_double_bracket, iv);
        self.write_opt_reg(dst);
    }

    /// Serializes `FastRegOp::JumpIfNotCmp` (`17`).
    ///
    /// # Arguments
    /// * `kind` - Relational comparison kind.
    /// * `lhs` - LHS register raw `u16`.
    /// * `rhs` - RHS register raw `u16`.
    /// * `target_pc` - Branch target PC.
    fn write_jump_if_not_cmp_op(&mut self, kind: FastCmpKind, lhs: u16, rhs: u16, target_pc: u32) {
        self.write_u8(17);
        self.write_u8(encode_cmp_kind(kind));
        self.write_u16_var(lhs);
        self.write_u16_var(rhs);
        self.write_u32_var(target_pc);
    }

    /// Serializes `FastRegOp::ShortCircuitJump` (`18`).
    ///
    /// # Arguments
    /// * `lhs` - LHS register raw `u16`.
    /// * `is_or` - `||` vs `&&` flag.
    /// * `dst` - Destination register raw `u16`.
    /// * `done_pc` - Short-circuit target PC.
    fn write_short_circuit_jump_op(&mut self, lhs: u16, is_or: bool, dst: u16, done_pc: u32) {
        self.write_u8(18);
        self.write_u16_var(lhs);
        self.write_bool(is_or);
        self.write_u16_var(dst);
        self.write_u32_var(done_pc);
    }

    /// Serializes `FastRegOp::Elemental` (`8`).
    ///
    /// # Arguments
    /// * `dst` - Destination register.
    /// * `kernel` - Elemental kernel kind.
    /// * `abc` - `(a, b, c)` operand registers.
    fn write_elemental_op(
        &mut self,
        dst: RegIdx,
        kernel: ElementalKernelOp,
        abc: (RegIdx, RegIdx, RegIdx),
    ) {
        self.write_u8(8);
        self.write_u16_var(dst.raw());
        match kernel {
            ElementalKernelOp::Fma => self.write_u8(0),
            ElementalKernelOp::Fms => self.write_u8(1),
            ElementalKernelOp::SubAdd => self.write_u8(2),
            ElementalKernelOp::ScaledMulAdd { scale_bits } => {
                self.write_u8(3);
                self.write_f64_bits(scale_bits);
            }
            ElementalKernelOp::SumSq2 => self.write_u8(4),
        }
        self.write_u16_var(abc.0.raw());
        self.write_u16_var(abc.1.raw());
        self.write_u16_var(abc.2.raw());
    }

    /// Serializes `FastRegOp::ForRangeStep` (`21`).
    ///
    /// # Arguments
    /// * `var_slot` - Loop variable slot.
    /// * `write_var` - Write-variable flag.
    /// * `body_pc` - Body PC.
    /// * `exit_pc` - Exit PC.
    fn write_for_range_step_op(
        &mut self,
        var_slot: LocalSlotIdx,
        write_var: bool,
        body_pc: u32,
        exit_pc: u32,
    ) {
        self.write_u8(21);
        self.write_u16_var(var_slot.raw());
        self.write_bool(write_var);
        self.write_u32_var(body_pc);
        self.write_u32_var(exit_pc);
    }

    /// Serializes `FastRegOp::CallBuiltin` (`23`).
    ///
    /// # Arguments
    /// * `dst` - Destination register.
    /// * `sym_idx` - Builtin symbol index.
    /// * `args` - Tagged register arguments.
    fn write_call_builtin_op(
        &mut self,
        dst: RegIdx,
        sym_idx: u16,
        args: &[(Option<String>, RegIdx)],
    ) {
        self.write_op_u16_2(23, dst.raw(), sym_idx);
        self.write_usize(args.len());
        for (tag, r) in args {
            self.write_opt_str(tag.as_deref());
            self.write_u16_var(r.raw());
        }
    }

    /// Serializes `FastRegOp::CallDynamic` (`24`).
    ///
    /// # Arguments
    /// * `dst` - Destination register.
    /// * `local_callee` - Optional local callee slot.
    /// * `sym_idx` - Callee symbol index.
    /// * `raw_args` - Raw AST arguments.
    fn write_call_dynamic_op(
        &mut self,
        dst: RegIdx,
        local_callee: Option<LocalSlotIdx>,
        sym_idx: u16,
        raw_args: &[(Option<String>, rook_eval_core::value::RVal)],
    ) {
        self.write_u8(24);
        self.write_u16_var(dst.raw());
        match local_callee {
            None => self.write_u64_var(0),
            Some(s) => self.write_u64_var(u64::from(s.raw()).saturating_add(1)),
        }
        self.write_u16_var(sym_idx);
        self.write_raw_args(raw_args);
    }

    /// Serializes `FastRegOp::CallNativeKernel` (`27`).
    ///
    /// # Arguments
    /// * `dst` - Destination register.
    /// * `payload` - Native kernel call payload.
    fn write_native_kernel_op(&mut self, dst: RegIdx, payload: &NativeCallPayload) {
        self.write_u8(27);
        self.write_u16_var(dst.raw());
        self.write_u32_var(payload.kernel_id.raw());
        self.write_u16_var(payload.sym_idx);
        self.write_usize(payload.arg_regs.len());
        for r in &payload.arg_regs {
            self.write_u16_var(r.raw());
        }
        self.write_raw_args(&payload.raw_args);
    }

    /// Serializes `FastRegOp::MandelbrotRecurrenceLoop` (`28`).
    ///
    /// # Arguments
    /// * `payload` - Mandelbrot loop payload.
    fn write_mandelbrot_op(&mut self, payload: &MandelbrotLoopPayload) {
        self.write_op_u16_3(
            28,
            payload.max_iter_reg.raw(),
            payload.iv_slot.raw(),
            payload.zr_slot.raw(),
        );
        self.write_u16_var(payload.zi_slot.raw());
        self.write_u16_var(payload.cr_slot.raw());
        self.write_u16_var(payload.ci_slot.raw());
        self.write_f64_bits(payload.scale_bits);
        self.write_u32_var(payload.fallback_pc);
    }

    /// Serializes `FastRegOp::LoadConstI32` (`32`).
    ///
    /// # Arguments
    /// * `dst` - Destination register raw `u16`.
    /// * `raw` - Raw integer payload (`i32::MIN` == `NA_integer_`).
    fn write_load_const_i32_op(&mut self, dst: u16, raw: i32) {
        self.write_u8(32);
        self.write_u16_var(dst);
        if raw == i32::MIN {
            self.write_bool(true);
        } else {
            self.write_bool(false);
            self.write_i32_var(raw);
        }
    }

    /// Serializes `FastRegOp::ConstructSmallF64Vec` (`49`).
    ///
    /// # Arguments
    /// * `slot` - Backing local slot.
    /// * `sv` - Target small-vector slot.
    /// * `elems` - Lane `f64` registers.
    /// * `dst` - Optional boxed output register.
    fn write_construct_small_vec_op(
        &mut self,
        slot: LocalSlotIdx,
        sv: SmallVecSlotIdx,
        elems: &[F64RegIdx],
        dst: Option<RegIdx>,
    ) {
        self.write_op_u16_2(49, slot.raw(), sv.raw());
        self.write_usize(elems.len());
        for e in elems {
            self.write_u16_var(e.raw());
        }
        self.write_opt_reg(dst);
    }

    /// Serializes `FastRegOp::VecAddScaledProdInPlace` (`53`).
    ///
    /// # Arguments
    /// * `target` - `(slot, sv, idx_raw)` target coordinates.
    /// * `mult` - `(m_slot, m_sv, m_idx_raw)` multiplier coordinates.
    /// * `factors` - `(a_raw, b_raw, negate)` scalar factors.
    fn write_vec_add_scaled_prod_op(
        &mut self,
        target: (LocalSlotIdx, SmallVecSlotIdx, u16),
        mult: (LocalSlotIdx, SmallVecSlotIdx, u16),
        factors: (u16, u16, bool),
    ) {
        self.write_op_u16_3(53, target.0.raw(), target.1.raw(), target.2);
        self.write_u16_var(mult.0.raw());
        self.write_u16_var(mult.1.raw());
        self.write_u16_var(mult.2);
        self.write_u16_var(factors.0);
        self.write_u16_var(factors.1);
        self.write_bool(factors.2);
    }

    /// Serializes `FastRegOp::SmallF64AxpyLocal` (`54`).
    ///
    /// # Arguments
    /// * `dst_spec` - `(dst_slot, dst_sv)` destination slots.
    /// * `xy_spec` - `(x_slot, x_sv, y_slot, y_sv)` source vector slots.
    /// * `tail` - `(alpha, negate_term, guard_bool, dst)` scalar and guard fields.
    fn write_small_axpy_op(
        &mut self,
        dst_spec: (LocalSlotIdx, SmallVecSlotIdx),
        xy_spec: (LocalSlotIdx, SmallVecSlotIdx, LocalSlotIdx, SmallVecSlotIdx),
        tail: (F64RegIdx, bool, Option<(BoolRegIdx, u32)>, Option<RegIdx>),
    ) {
        self.write_op_u16_3(54, dst_spec.0.raw(), dst_spec.1.raw(), xy_spec.0.raw());
        self.write_u16_var(xy_spec.1.raw());
        self.write_u16_var(tail.0.raw());
        self.write_u16_var(xy_spec.2.raw());
        self.write_u16_var(xy_spec.3.raw());
        self.write_bool(tail.1);
        match tail.2 {
            None => self.write_bool(false),
            Some((breg, deopt_pc)) => {
                self.write_bool(true);
                self.write_u16_var(breg.raw());
                self.write_u32_var(deopt_pc);
            }
        }
        self.write_opt_reg(tail.3);
    }
}
