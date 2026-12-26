// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated AOT bundle (`ROOKAOT\x01` / `ROOKAOT\x02`), compact `double` sequence, and `.RookCall`
//! foreign C-ABI / `DGEMM` native kernel test suite (`rook-eval::bundle`, `bundle_plan`, `ffi_eval`).

/// `.RookCall` foreign C-ABI marshaling and square `DGEMM` native-kernel fast-path tests.
mod bundle_ffi_tests;
/// `ROOKAOT\x01` bundle round-trip/corruption guards and `CompactSeqMode::Double` `O(1)` reduction tests.
mod bundle_v1_seq_tests;
/// `ROOKAOT\x02` portable bytecode bundle and `precompile_bundle_closures` tests.
mod bundle_v2_tests;

use rook_eval::bundle::{BUNDLE_MAGIC, BUNDLE_MAGIC_V1, OptLevelTag, fnv1a64};
use rook_eval::fast_plan::{
    BaseGuardEpoch, BoolRegIdx, CompiledClosurePlan, ElementalKernelOp, F64RegIdx, FastArithKind,
    FastCmpKind, FastMath1Op, FastRegOp, FastUnaryKind, I32ArithKind, I32RegIdx, I32SelfOp,
    LocalSlotIdx, MandelbrotLoopPayload, NativeCallPayload, PicSlotIdx, RegIdx, SelfCallPayload,
    SmallVecSlotIdx, UnboxedI32SelfProgram, UnboxedSlotSync, UpvalueIdx, UpvalueSlot,
};
use rook_eval::oop::PicTable;
use rook_eval::value::RVal;
use rook_eval::vm::{EnvGenId, Vm};
use rook_rt::KernelId;

/// Wraps a raw `payload` with a `ROOKAOT\x01` header and matching FNV-1a64 checksum.
///
/// # Arguments
/// * `opt` - [`OptLevelTag`] header byte.
/// * `payload` - Raw v1 payload bytes following the 17-byte header.
///
/// # Returns
/// Framed `ROOKAOT\x01` bundle byte vector.
pub(super) fn frame_v1_payload(opt: OptLevelTag, payload: &[u8]) -> Vec<u8> {
    let csum = fnv1a64(payload);
    let mut out = Vec::with_capacity(17_usize.saturating_add(payload.len()));
    out.extend_from_slice(BUNDLE_MAGIC_V1);
    out.push(opt.to_byte());
    out.extend_from_slice(&csum.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Wraps a raw `payload` with a `ROOKAOT\x02` header and matching FNV-1a64 checksum.
///
/// # Arguments
/// * `opt` - [`OptLevelTag`] header byte.
/// * `payload` - Unframed v2 payload bytes.
///
/// # Returns
/// Framed `ROOKAOT\x02` bundle byte vector.
pub(super) fn frame_v2_payload(opt: OptLevelTag, payload: &[u8]) -> Vec<u8> {
    let csum = fnv1a64(payload);
    let mut out = Vec::with_capacity(17_usize.saturating_add(payload.len()));
    out.extend_from_slice(BUNDLE_MAGIC);
    out.push(opt.to_byte());
    out.extend_from_slice(&csum.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Builds boxed-register [`FastRegOp`] instructions from `LoadConst` through `JumpIfNotCmp`.
///
/// # Returns
/// Ordered list of boxed control-flow and slot/subset [`FastRegOp`] instructions.
fn build_boxed_control_and_slot_ops() -> Vec<FastRegOp> {
    let r0 = RegIdx::from_raw(0);
    let s0 = LocalSlotIdx::from_raw(0);
    vec![
        FastRegOp::LoadConst {
            dst: r0,
            const_idx: 0,
            visible: true,
        },
        FastRegOp::MoveReg {
            dst: r0,
            src: r0,
            visible: false,
        },
        FastRegOp::LoadLocal { dst: r0, slot: s0 },
        FastRegOp::TakeLocal { dst: r0, slot: s0 },
        FastRegOp::LoadFree {
            dst: r0,
            sym_idx: 0,
        },
        FastRegOp::StoreLocal {
            slot: s0,
            src: r0,
            dst: None,
        },
        FastRegOp::StoreLocal {
            slot: s0,
            src: r0,
            dst: Some(r0),
        },
        FastRegOp::VecLogic {
            dst: r0,
            is_or: true,
            lhs: r0,
            rhs: r0,
        },
        FastRegOp::Colon {
            dst: r0,
            start: r0,
            end: r0,
        },
        FastRegOp::Subset1D {
            dst: r0,
            is_double_bracket: false,
            base: r0,
            index: r0,
        },
        FastRegOp::SubassignLocal1D {
            slot: s0,
            is_double_bracket: true,
            index: r0,
            value: r0,
            dst: Some(r0),
        },
        FastRegOp::Dollar {
            dst: r0,
            base: r0,
            field_sym_idx: 0,
        },
        FastRegOp::Jump { target_pc: 0 },
        FastRegOp::JumpIfFalse {
            cond: r0,
            target_pc: 0,
        },
        FastRegOp::JumpIfNotCmp {
            kind: FastCmpKind::Le,
            lhs: r0,
            rhs: r0,
            target_pc: 0,
        },
    ]
}

/// Builds boxed short-circuit, `for`-range, `CallBuiltin`, and `CallDynamic` [`FastRegOp`] variants.
///
/// # Returns
/// Ordered list of boxed loop and call [`FastRegOp`] instructions.
fn build_boxed_loop_and_call_ops() -> Vec<FastRegOp> {
    let r0 = RegIdx::from_raw(0);
    let s0 = LocalSlotIdx::from_raw(0);
    let mut ops = vec![
        FastRegOp::ShortCircuitJump {
            lhs: r0,
            is_or: false,
            dst: r0,
            done_pc: 0,
        },
        FastRegOp::ShortCircuitCombine {
            lhs: r0,
            rhs: r0,
            is_or: true,
            dst: r0,
        },
        FastRegOp::ForRangeInit {
            seq_src: r0,
            var_slot: s0,
            exit_pc: 0,
        },
        FastRegOp::ForRangeStep {
            var_slot: s0,
            write_var: true,
            body_pc: 0,
            exit_pc: 0,
        },
        FastRegOp::ForRangePop { target_depth: 0 },
        FastRegOp::CallBuiltin {
            dst: r0,
            sym_idx: 0,
            args: vec![(Some("x".to_owned()), r0), (None, r0)].into_boxed_slice(),
        },
        FastRegOp::CallDynamic {
            dst: r0,
            local_callee: None,
            sym_idx: 0,
            raw_args: vec![(None, RVal::Null)].into_boxed_slice(),
        },
        FastRegOp::CallDynamic {
            dst: r0,
            local_callee: Some(s0),
            sym_idx: 0,
            raw_args: vec![(Some("k".to_owned()), RVal::Null)].into_boxed_slice(),
        },
    ];
    ops.extend(build_boxed_self_and_native_ops());
    ops
}

/// Builds `SelfCall`, `TailSelfCall`, `CallNativeKernel`, Mandelbrot, `CountLeF64`, and `Return` ops.
///
/// # Returns
/// Ordered list of specialized call/kernel [`FastRegOp`] instructions.
fn build_boxed_self_and_native_ops() -> Vec<FastRegOp> {
    let r0 = RegIdx::from_raw(0);
    let s0 = LocalSlotIdx::from_raw(0);
    vec![
        FastRegOp::SelfCall {
            dst: r0,
            payload: Box::new(SelfCallPayload {
                sym_idx: 0,
                arg_regs: vec![r0].into_boxed_slice(),
                raw_args: vec![(None, RVal::Null)].into_boxed_slice(),
            }),
        },
        FastRegOp::TailSelfCall {
            payload: Box::new(SelfCallPayload {
                sym_idx: 0,
                arg_regs: vec![r0].into_boxed_slice(),
                raw_args: vec![(None, RVal::Null)].into_boxed_slice(),
            }),
        },
        FastRegOp::CallNativeKernel {
            dst: r0,
            payload: Box::new(NativeCallPayload {
                kernel_id: KernelId::from_raw(1),
                sym_idx: 0,
                arg_regs: vec![r0].into_boxed_slice(),
                raw_args: vec![(None, RVal::Null)].into_boxed_slice(),
            }),
        },
        FastRegOp::MandelbrotRecurrenceLoop {
            payload: Box::new(MandelbrotLoopPayload {
                max_iter_reg: r0,
                iv_slot: s0,
                zr_slot: s0,
                zi_slot: s0,
                cr_slot: s0,
                ci_slot: s0,
                scale_bits: 2.0_f64.to_bits(),
                fallback_pc: 0,
            }),
        },
        FastRegOp::CountLeF64 {
            dst: r0,
            vec_reg: r0,
            lim_reg: r0,
            masked_non_nan: true,
        },
        FastRegOp::Return { src: r0 },
    ]
}

/// Builds unboxed `f64`/`i32` scalar [`FastRegOp`] variants and appends inline `SmallF64Vec` SROA ops.
///
/// # Returns
/// Ordered list of unboxed scalar and small-vector [`FastRegOp`] instructions.
fn build_unboxed_scalar_and_sroa_ops() -> Vec<FastRegOp> {
    let r0 = RegIdx::from_raw(0);
    let f0 = F64RegIdx::from_raw(0);
    let i0 = I32RegIdx::from_raw(0);
    let mut ops = vec![
        FastRegOp::LoadConstF64 {
            dst: f0,
            bits: 1.5_f64.to_bits(),
        },
        FastRegOp::LoadConstI32 {
            dst: i0,
            raw: i32::MIN,
        },
        FastRegOp::LoadConstI32 { dst: i0, raw: 7 },
        FastRegOp::MoveF64 { dst: f0, src: f0 },
        FastRegOp::MoveI32 { dst: i0, src: i0 },
        FastRegOp::F64UnaryNeg { dst: f0, src: f0 },
        FastRegOp::F64Arith {
            dst: f0,
            kind: FastArithKind::Add,
            lhs: f0,
            rhs: f0,
        },
        FastRegOp::F64Fma {
            dst: f0,
            a: f0,
            b: f0,
            c: f0,
        },
        FastRegOp::F64SumSq3Eps {
            dst: f0,
            a: f0,
            b: f0,
            c: f0,
            eps_bits: 1e-9_f64.to_bits(),
        },
        FastRegOp::F64InvR3 { dst: f0, src: f0 },
        FastRegOp::I32AddImm {
            dst: i0,
            src: i0,
            imm: -2,
        },
        FastRegOp::ForIntRangeInit {
            iv: i0,
            start: i0,
            end: i0,
        },
        FastRegOp::ForIntRangeStep {
            body_pc: 0,
            exit_pc: 1,
        },
        FastRegOp::BoxF64 { dst: r0, src: f0 },
        FastRegOp::BoxI32 { dst: r0, src: i0 },
        FastRegOp::UnboxF64Guard {
            dst: f0,
            src: r0,
            deopt_pc: 0,
        },
    ];
    ops.extend(build_small_vec_sroa_ops());
    ops
}

/// Builds inline `SmallF64Vec` SROA and `SmallF64AxpyLocal` [`FastRegOp`] variants.
///
/// # Returns
/// Ordered list of small-vector SROA [`FastRegOp`] instructions.
fn build_small_vec_sroa_ops() -> Vec<FastRegOp> {
    let r0 = RegIdx::from_raw(0);
    let s0 = LocalSlotIdx::from_raw(0);
    let f0 = F64RegIdx::from_raw(0);
    let i0 = I32RegIdx::from_raw(0);
    let b0 = BoolRegIdx::from_raw(0);
    let sv0 = SmallVecSlotIdx::from_raw(0);
    vec![
        FastRegOp::BoxSmallF64Vec {
            dst: r0,
            slot: s0,
            sv: sv0,
        },
        FastRegOp::ResetZeroSmallF64Vec { sv: sv0, len: 3 },
        FastRegOp::ConstructSmallF64Vec {
            slot: s0,
            sv: sv0,
            elems: vec![f0].into_boxed_slice(),
            dst: None,
        },
        FastRegOp::VecGetF64ByI32 {
            dst: f0,
            base_slot: s0,
            sv: sv0,
            idx: i0,
        },
        FastRegOp::VecSubPairF64 {
            dst: f0,
            base_slot: s0,
            sv: sv0,
            idx_a: i0,
            idx_b: i0,
        },
        FastRegOp::VecSetF64ByI32InPlace {
            slot: s0,
            sv: sv0,
            idx: i0,
            val: f0,
            dst: None,
        },
        FastRegOp::VecAddScaledProdInPlace {
            slot: s0,
            sv: sv0,
            idx: i0,
            m_slot: s0,
            m_sv: sv0,
            m_idx: i0,
            a: f0,
            b: f0,
            negate: true,
        },
        FastRegOp::SmallF64AxpyLocal {
            dst_slot: s0,
            dst_sv: sv0,
            x_slot: s0,
            x_sv: sv0,
            alpha: f0,
            y_slot: s0,
            y_sv: sv0,
            negate_term: false,
            guard_bool: None,
            dst: None,
        },
        FastRegOp::SmallF64AxpyLocal {
            dst_slot: s0,
            dst_sv: sv0,
            x_slot: s0,
            x_sv: sv0,
            alpha: f0,
            y_slot: s0,
            y_sv: sv0,
            negate_term: true,
            guard_bool: Some((b0, 4)),
            dst: Some(r0),
        },
    ]
}

/// Appends every unary, arithmetic, elemental, comparison, math1, upvalue, and generic [`FastRegOp`].
///
/// # Arguments
/// * `ops` - Destination [`FastRegOp`] buffer.
fn append_enumerated_fast_reg_ops(ops: &mut Vec<FastRegOp>) {
    let r0 = RegIdx::from_raw(0);
    for u in [FastUnaryKind::Plus, FastUnaryKind::Neg, FastUnaryKind::Not] {
        ops.push(FastRegOp::Unary {
            dst: r0,
            kind: u,
            src: r0,
        });
    }
    for ak in [
        FastArithKind::Add,
        FastArithKind::Sub,
        FastArithKind::Mul,
        FastArithKind::Div,
        FastArithKind::Pow,
        FastArithKind::Mod,
        FastArithKind::IntDiv,
    ] {
        ops.push(FastRegOp::BinArith {
            dst: r0,
            kind: ak,
            lhs: r0,
            rhs: r0,
        });
    }
    for ek in [
        ElementalKernelOp::Fma,
        ElementalKernelOp::Fms,
        ElementalKernelOp::SubAdd,
        ElementalKernelOp::ScaledMulAdd {
            scale_bits: 2.0_f64.to_bits(),
        },
        ElementalKernelOp::SumSq2,
    ] {
        ops.push(FastRegOp::Elemental {
            dst: r0,
            kernel: ek,
            a: r0,
            b: r0,
            c: r0,
        });
    }
    append_cmp_math1_and_upvalue_ops(ops);
}

/// Appends all `Cmp`, `F64Math1`, `LoadUpvalue`, `StoreUpvalue`, and `CallGeneric` [`FastRegOp`] variants.
///
/// # Arguments
/// * `ops` - Destination [`FastRegOp`] buffer.
fn append_cmp_math1_and_upvalue_ops(ops: &mut Vec<FastRegOp>) {
    let r0 = RegIdx::from_raw(0);
    let f0 = F64RegIdx::from_raw(0);
    for ck in [
        FastCmpKind::Eq,
        FastCmpKind::Ne,
        FastCmpKind::Lt,
        FastCmpKind::Le,
        FastCmpKind::Gt,
        FastCmpKind::Ge,
    ] {
        ops.push(FastRegOp::Cmp {
            dst: r0,
            kind: ck,
            lhs: r0,
            rhs: r0,
        });
    }
    for mop in [
        FastMath1Op::Sqrt,
        FastMath1Op::Abs,
        FastMath1Op::Sin,
        FastMath1Op::Cos,
        FastMath1Op::Exp,
        FastMath1Op::Log,
        FastMath1Op::Floor,
        FastMath1Op::Ceiling,
        FastMath1Op::Trunc,
    ] {
        ops.push(FastRegOp::F64Math1 {
            dst: f0,
            op: mop,
            src: f0,
        });
    }
    ops.push(FastRegOp::LoadUpvalue {
        dst: r0,
        upval: UpvalueIdx::from_raw(0),
    });
    ops.push(FastRegOp::StoreUpvalue {
        upval: UpvalueIdx::from_raw(0),
        src: r0,
        dst: Some(r0),
    });
    ops.push(FastRegOp::CallGeneric {
        dst: r0,
        pic: PicSlotIdx::from_raw(0),
        sym_idx: 0,
        raw_args: Box::from([(None, RVal::Symbol("x".to_owned()))]),
    });
}

/// Builds an exhaustive [`I32SelfOp`] sequence covering all 8 self-program opcode variants.
///
/// # Returns
/// Complete [`I32SelfOp`] vector.
fn build_exhaustive_i32_self_ops() -> Vec<I32SelfOp> {
    let i0 = I32RegIdx::from_raw(0);
    vec![
        I32SelfOp::Const { dst: i0, val: 1 },
        I32SelfOp::Move { dst: i0, src: i0 },
        I32SelfOp::BinArith {
            dst: i0,
            kind: I32ArithKind::Add,
            lhs: i0,
            rhs: i0,
        },
        I32SelfOp::BinArith {
            dst: i0,
            kind: I32ArithKind::Sub,
            lhs: i0,
            rhs: i0,
        },
        I32SelfOp::BinArith {
            dst: i0,
            kind: I32ArithKind::Mul,
            lhs: i0,
            rhs: i0,
        },
        I32SelfOp::JumpIfNotCmp {
            kind: FastCmpKind::Le,
            lhs: i0,
            rhs: i0,
            target_pc: 0,
        },
        I32SelfOp::Jump { target_pc: 0 },
        I32SelfOp::SelfCall {
            dst: i0,
            args: vec![i0],
        },
        I32SelfOp::TailSelfCall { args: vec![i0] },
        I32SelfOp::Return { src: i0 },
    ]
}

/// Builds a synthetic [`CompiledClosurePlan`] exercising all [`FastRegOp`] and [`I32SelfOp`] variants.
///
/// # Returns
/// Exhaustive [`CompiledClosurePlan`].
pub(super) fn build_exhaustive_compiled_plan() -> CompiledClosurePlan {
    let s0 = LocalSlotIdx::from_raw(0);
    let f0 = F64RegIdx::from_raw(0);
    let i0 = I32RegIdx::from_raw(0);
    let b0 = BoolRegIdx::from_raw(0);
    let sv0 = SmallVecSlotIdx::from_raw(0);

    let mut ops = build_boxed_control_and_slot_ops();
    ops.extend(build_boxed_loop_and_call_ops());
    ops.extend(build_unboxed_scalar_and_sroa_ops());
    append_enumerated_fast_reg_ops(&mut ops);

    CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: Some("self_fn".to_owned()),
        slot_names: vec!["x".to_owned()],
        upvalues: vec![UpvalueSlot {
            env_gen: EnvGenId::new(3, 1),
            sym_idx: 0,
        }],
        guarded_syms: vec!["+".to_owned()],
        pics: PicTable::with_count(1),
        param_count: 1,
        reg_count: 2,
        f64_reg_count: 1,
        i32_reg_count: 1,
        bool_reg_count: 1,
        small_vec_count: 1,
        entry_f64_formals: vec![(s0, f0, b0)],
        slot_unboxed_sync: vec![
            (s0, UnboxedSlotSync::F64(f0)),
            (s0, UnboxedSlotSync::I32(i0)),
            (s0, UnboxedSlotSync::SmallVec(sv0)),
        ],
        unboxed_self_prog: Some(UnboxedI32SelfProgram {
            param_count: 1,
            frame_regs: 2,
            ops: build_exhaustive_i32_self_ops(),
        }),
        consts: vec![RVal::Null],
        symbols: vec!["x".to_owned()],
        ops,
    }
}
