// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit tests for `ROOKAOT\x02` portable bytecode bundles (`bundle_plan.rs`)
//! and `.RookCall` foreign C-ABI evaluation (`ffi_eval.rs`).
#![allow(clippy::too_many_lines, clippy::needless_raw_string_hashes)]

use rook_core::{EnvId, FileId, InternedStr, RComplex, RDouble, RInteger, RLogical, RRaw};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::bundle::{
    AotBundle, BUNDLE_MAGIC, OptLevelTag, fnv1a64, precompile_bundle_closures,
};
use rook_eval::bundle_plan::{push_uleb128, push_zigzag_i64};
use rook_eval::fast_plan::{
    BaseGuardEpoch, BoolRegIdx, ClosurePurityTier, CompiledClosurePlan, ElementalKernelOp,
    F64RegIdx, FastArithKind, FastCmpKind, FastMath1Op, FastRegOp, FastUnaryKind, I32ArithKind,
    I32RegIdx, I32SelfOp, LocalSlotIdx, MandelbrotLoopPayload, NativeCallPayload, RegIdx,
    SelfCallPayload, SmallVecSlotIdx, UnboxedI32SelfProgram, UnboxedSlotSync,
};
use rook_eval::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, LangCall, ListBox, RAttrs, RVal, S4Box,
    VecBox,
};
use rook_rt::{
    CompactSeqDesc, ForeignCallable, KernelId, RefCountWord, RookFfiContext, SeqId, Sexp, SexpTag,
    VecData, VecFlags, VecId, rook_ffi_alloc_dbl, rook_ffi_dbl_ptr, rook_ffi_int_ptr, rook_ffi_len,
    rook_ffi_set_error,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Frames a raw `ROOKAOT\x02` payload with `BUNDLE_MAGIC` and valid FNV-1a64 checksum.
///
/// # Arguments
/// * `opt` - Optimization level tag.
/// * `payload` - Unframed v2 payload bytes.
///
/// # Returns
/// Framed `ROOKAOT\x02` byte vector.
fn frame_v2(opt: OptLevelTag, payload: &[u8]) -> Vec<u8> {
    let csum = fnv1a64(payload);
    let mut out = Vec::with_capacity(17_usize.saturating_add(payload.len()));
    out.extend_from_slice(BUNDLE_MAGIC);
    out.push(opt.to_byte());
    out.extend_from_slice(&csum.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Builds a synthetic [`CompiledClosurePlan`] exercising all 55 [`FastRegOp`] variants, all 8
/// [`I32SelfOp`] variants, and every nested opcode/sync enum variant.
///
/// # Returns
/// Exhaustive [`CompiledClosurePlan`].
fn build_exhaustive_compiled_plan() -> CompiledClosurePlan {
    let r0 = RegIdx::from_raw(0);
    let s0 = LocalSlotIdx::from_raw(0);
    let f0 = F64RegIdx::from_raw(0);
    let i0 = I32RegIdx::from_raw(0);
    let b0 = BoolRegIdx::from_raw(0);
    let sv0 = SmallVecSlotIdx::from_raw(0);

    let mut ops = vec![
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
        FastRegOp::BoxSmallF64Vec {
            dst: r0,
            slot: s0,
            sv: sv0,
        },
        FastRegOp::UnboxF64Guard {
            dst: f0,
            src: r0,
            deopt_pc: 0,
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
    ];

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
        upval: rook_eval::fast_plan::UpvalueIdx::from_raw(0),
    });
    ops.push(FastRegOp::StoreUpvalue {
        upval: rook_eval::fast_plan::UpvalueIdx::from_raw(0),
        src: r0,
        dst: Some(r0),
    });
    ops.push(FastRegOp::CallGeneric {
        dst: r0,
        pic: rook_eval::fast_plan::PicSlotIdx::from_raw(0),
        sym_idx: 0,
        raw_args: Box::from([(None, RVal::Symbol("x".to_owned()))]),
    });

    let i32_ops = vec![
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
    ];

    CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: rook_eval::vm::EnvGenId::new(rook_eval::vm::Vm::GLOBAL_ENV, 0),
        self_name: Some("self_fn".to_owned()),
        slot_names: vec!["x".to_owned()],
        upvalues: vec![rook_eval::fast_plan::UpvalueSlot {
            env_gen: rook_eval::vm::EnvGenId::new(3, 1),
            sym_idx: 0,
        }],
        guarded_syms: vec!["+".to_owned()],
        pics: rook_eval::oop::PicTable::with_count(1),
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
            ops: i32_ops,
        }),
        consts: vec![RVal::Null],
        symbols: vec!["x".to_owned()],
        ops,
    }
}

/// Builds a comprehensive v2 [`AotBundle`] covering every [`RVal`], [`RAttrs`], and [`CompiledClosurePlan`] shape.
///
/// # Returns
/// [`AotBundle`] ready for round-trip and byte-by-byte truncation testing.
fn build_v2_comprehensive_bundle() -> AotBundle {
    let mut custom = BTreeMap::new();
    custom.insert("meta".to_owned(), RVal::scalar_int(RInteger::ONE));
    let full_attrs = RAttrs {
        names: Some(vec![Some("a".to_owned()), None]),
        dim: Some(vec![1, 2]),
        dimnames: Some(vec![Some(vec![Some("c1".to_owned()), None]), None]),
        class: Some(vec!["cls".to_owned()]),
        custom,
    };
    let custom_only_attrs = RAttrs {
        names: None,
        dim: None,
        dimnames: None,
        class: None,
        custom: {
            let mut m = BTreeMap::new();
            m.insert("k".to_owned(), RVal::Null);
            m
        },
    };
    let names_only_attrs = RAttrs {
        names: Some(vec![Some("a".to_owned())]),
        dim: None,
        dimnames: None,
        class: None,
        custom: BTreeMap::new(),
    };
    let mut s4_slots = BTreeMap::new();
    s4_slots.insert("x".to_owned(), RVal::scalar_dbl(RDouble::ONE));

    let cl_fast = ClosureVal {
        id: 101,
        params: vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        }],
        body: RVal::Symbol("x".to_owned()),
        env_id: 2,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(Rc::new(build_exhaustive_compiled_plan())),
        attrs: RAttrs::default(),
    };
    let cl_dyn = ClosureVal {
        id: 102,
        params: vec![FormalSpec {
            name: "...".to_owned(),
            default_expr: Some(RVal::Null),
            is_dots: true,
        }],
        body: RVal::Null,
        env_id: 2,
        purity_tier: ClosurePurityTier::DynamicFallbackOnly,
        fast_plan: None,
        attrs: RAttrs::default(),
    };

    let stmts = vec![
        RVal::Null,
        RVal::MissingArg,
        RVal::Symbol("dup_sym".to_owned()),
        RVal::Symbol("dup_sym".to_owned()),
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Raw(vec![1, 2]),
            full_attrs,
            true,
        ))),
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Logical(vec![RLogical::False, RLogical::True, RLogical::Na]),
            custom_only_attrs,
            false,
        ))),
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Integer(vec![RInteger::ONE, RInteger::NA]),
            names_only_attrs,
            false,
        ))),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA, RDouble::NAN]),
        RVal::cplx_vec(vec![RComplex::from_f64_pair(1.0, -1.0)]),
        RVal::chr_vec(vec![Some("dup_sym".to_owned()), None]),
        RVal::CompactSeq(
            CompactSeqDesc {
                start: i64::MIN,
                step: 1,
                len: u64::MAX,
                refcount: RefCountWord::UNIQUE,
            },
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
        RVal::CompactSeq(
            CompactSeqDesc {
                start: 10,
                step: -2,
                len: 4,
                refcount: RefCountWord::UNIQUE,
            },
            CompactSeqMode::Double,
            Rc::new(RAttrs::default()),
        ),
        RVal::List(Rc::new(ListBox {
            elems: vec![RVal::Null],
            is_pairlist: true,
            is_expr_vec: false,
            attrs: RAttrs::default(),
        })),
        RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol("+".to_owned()),
            args: vec![(Some("lhs".to_owned()), RVal::Null), (None, RVal::Null)],
            attrs: RAttrs::default(),
        })),
        RVal::Closure(Rc::new(cl_fast)),
        RVal::Closure(Rc::new(cl_dyn)),
        RVal::Builtin("sum".to_owned()),
        RVal::Env(2),
        RVal::S4(Rc::new(S4Box {
            class_name: "Pt".to_owned(),
            slots: s4_slots,
        })),
    ];
    AotBundle::new(OptLevelTag::O3, stmts)
}

/// Verifies `ROOKAOT\x02` round-trip equality, byte-by-byte truncation rejection, and every
/// malformed varint/tag/string-index corruption branch in `bundle_plan.rs`.
#[test]
fn rookaot_v2_roundtrip_truncation_and_corruption_cover_all_branches() -> RookResult<()> {
    let bundle = build_v2_comprehensive_bundle();
    let encoded = bundle.encode();
    ensure(
        encoded.starts_with(BUNDLE_MAGIC),
        "encode emits ROOKAOT\\x02",
    )?;
    let decoded = AotBundle::decode(&encoded)?;
    ensure(decoded == bundle, "full v2 bundle round-trip equality")?;

    let payload = encoded.get(17..).unwrap_or_default();
    for cut in 0..payload.len() {
        let trunc = frame_v2(OptLevelTag::O2, payload.get(..cut).unwrap_or_default());
        ensure(
            AotBundle::decode(&trunc).is_err(),
            "truncated v2 payload rejected",
        )?;
    }

    let mut trailing = payload.to_vec();
    trailing.push(0);
    ensure(
        AotBundle::decode(&frame_v2(OptLevelTag::O2, &trailing)).is_err(),
        "trailing byte rejected",
    )?;

    // Crafted invalid v2 payloads
    let mut uleb_ovf = vec![0xFF; 10];
    let mut i32_ovf = vec![0, 1, 3, 2, 1, 0];
    push_zigzag_i64(&mut i32_ovf, i64::from(i32::MAX) + 10);
    let mut u32_ovf = vec![0, 1, 9];
    push_uleb128(&mut u32_ovf, u64::from(u32::MAX) + 10);

    // Helper building minimal closure+plan prefix up to specific inner tags
    let plan_prefix = |extra: &[u8]| -> Vec<u8> {
        // str_count=0, stmt_count=1, Closure(7), id=1, params=0, body=Null(0), env=2, purity=0, has_plan=1,
        // epoch=0, enc_slot=0, enc_gen=0, self_name=0, slots=0, upvals=0, guarded=0, pics=0,
        // p=0, r=0, f64=0, i32=0, b=0, sv=0
        let mut p = vec![
            0, 1, 7, 1, 0, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        p.extend_from_slice(extra);
        p
    };

    let mut u16_ovf = plan_prefix(&[1]);
    push_uleb128(&mut u16_ovf, 70_000);

    // ops prefix: entry=0, sync=0, self_prog=0, consts=0, syms=0, ops=1
    let op_prefix = |op_bytes: &[u8]| -> Vec<u8> {
        let mut s = vec![0, 0, 0, 0, 0, 1];
        s.extend_from_slice(op_bytes);
        plan_prefix(&s)
    };

    let mut opt_reg_ovf = op_prefix(&[5, 0, 0]);
    push_uleb128(&mut opt_reg_ovf, 80_000);

    let mut lc_ovf = op_prefix(&[24, 0]);
    push_uleb128(&mut lc_ovf, 80_000);

    let bad_payloads: Vec<Vec<u8>> = vec![
        core::mem::take(&mut uleb_ovf),
        vec![0x7F],
        vec![1, 2, 0xFF, 0xFE, 0],
        vec![0, 1, 2, 5],
        vec![0, 1, 3, 5, 1, 5, 0],
        vec![0, 1, 5, 0, 99],
        i32_ovf,
        u32_ovf,
        u16_ovf,
        opt_reg_ovf,
        lc_ovf,
        vec![0, 1, 3, 0, 0, 0x80],
        vec![0, 1, 3, 1, 1, 99, 0],
        vec![0, 1, 3, 99],
        vec![0, 1, 4, 0, 2, 1, 99],
        vec![0, 1, 7, 1, 0, 0, 2, 99],
        vec![0, 1, 99],
        plan_prefix(&[0, 1, 0, 99]),
        plan_prefix(&[0, 0, 1, 1, 1, 1, 99]),
        plan_prefix(&[0, 0, 1, 1, 1, 1, 2, 0, 99]),
        plan_prefix(&[0, 0, 1, 1, 1, 1, 3, 99]),
        op_prefix(&[99]),
        op_prefix(&[6, 0, 99]),
        op_prefix(&[7, 0, 99]),
        op_prefix(&[8, 0, 99]),
        op_prefix(&[9, 0, 99]),
        op_prefix(&[17, 99]),
        op_prefix(&[36, 0, 99]),
        op_prefix(&[38, 0, 99]),
    ];

    for bad in bad_payloads {
        ensure(
            AotBundle::decode(&frame_v2(OptLevelTag::O1, &bad)).is_err(),
            "malformed v2 payload must return AotBundleCorrupt",
        )?;
    }
    Ok(())
}

/// Verifies `precompile_bundle_closures` across recursive, non-recursive, shadowed, super-assigned,
/// and synthetic malformed top-level statement shapes.
#[test]
fn precompile_bundle_closures_covers_all_top_level_shapes() -> RookResult<()> {
    let script = r#"
        42L
        x <- c(1L, 2L)
        x[1L] <- 9L
        print(x[1L])
        h <<- function(z) z
        fib <- function(n) if (n <= 1L) n else fib(n - 1L) + fib(n - 2L)
        helper <- function(a, b = 10L, ...) a + b
        print(fib(10L) == 55L)
        `+` <- function(a, b) a - b
        after_shadow <- function(v) v + 1L
        print(after_shadow(5L) == 4L)
    "#;
    let bundle = AotBundle::compile_source(FileId::MIN, script, OptLevelTag::O3)?;
    let bytes = bundle.encode();
    let mut s = RSession::default();
    let _ = s.eval_prelowered_bundle(&bytes)?;
    let out = s.take_stdout();
    ensure(!out.contains("FALSE"), "precompiled & shadowed semantics")?;

    // Synthetic non-symbol call head & bare/unnamed `function` calls
    let mut syn = vec![
        RVal::make_call(RVal::Null, vec![]),
        RVal::make_call(
            RVal::Symbol("<-".to_owned()),
            vec![
                (None, RVal::Symbol("f_empty".to_owned())),
                (
                    None,
                    RVal::make_call(RVal::Symbol("function".to_owned()), vec![]),
                ),
            ],
        ),
        RVal::make_call(
            RVal::Symbol("<-".to_owned()),
            vec![
                (None, RVal::Symbol("f_noname".to_owned())),
                (
                    None,
                    RVal::make_call(
                        RVal::Symbol("function".to_owned()),
                        vec![
                            (
                                None,
                                RVal::List(Rc::new(ListBox {
                                    elems: vec![RVal::MissingArg],
                                    is_pairlist: true,
                                    is_expr_vec: false,
                                    attrs: RAttrs::default(),
                                })),
                            ),
                            (None, RVal::Null),
                        ],
                    ),
                ),
            ],
        ),
    ];
    precompile_bundle_closures(&mut syn);
    ensure(syn.len() == 3, "synthetic precompile_bundle_closures ok")
}

/// Foreign C-ABI test kernel returning a selector-chosen `Sexp` across every runtime domain.
///
/// # Arguments
/// * `ctx` - Mutable [`RookFfiContext`].
/// * `arg_count` - Argument count.
/// * `arg_ptr` - Argument slice pointer.
///
/// # Returns
/// Selected [`Sexp`].
///
/// # Safety
/// Test harness supplies valid `ctx` and `arg_ptr`.
unsafe extern "C" fn c_poly_kernel(
    ctx: *mut RookFfiContext,
    arg_count: usize,
    arg_ptr: *const Sexp,
) -> Sexp {
    if arg_count == 0 || arg_ptr.is_null() {
        return Sexp::NULL;
    }
    // SAFETY: `ctx` and `arg_ptr` are valid.
    let first = unsafe { *arg_ptr };
    // SAFETY: `ctx` is valid.
    let mode_ptr = unsafe { rook_ffi_int_ptr(ctx, first) };
    let mode = if mode_ptr.is_null() {
        0
    } else {
        // SAFETY: `mode_ptr` points to at least 1 `i32`.
        unsafe { *mode_ptr }
    };
    // SAFETY: `ctx` is valid.
    let ctx_ref = unsafe { &mut *ctx };
    match mode {
        0 => Sexp::NULL,
        1 => Sexp::logical(RLogical::True),
        2 => Sexp::int(RInteger::from_raw_abi(42)),
        3 => Sexp::double(RDouble::from_f64(2.5)),
        4 => Sexp::raw_byte(RRaw::new(7)),
        5 => Sexp::str_scalar(InternedStr::Na),
        6 => ctx_ref.interner.intern("ok").map_or_else(
            |_| Sexp::NULL,
            |sym| Sexp::str_scalar(InternedStr::Present(sym)),
        ),
        7 => {
            ctx_ref
                .heap
                .alloc_seq(CompactSeqDesc {
                    start: 1,
                    step: 1,
                    len: 3,
                    refcount: RefCountWord::UNIQUE,
                })
                .1
        }
        8 => Sexp::compact_seq(SeqId::from_raw(999).unwrap_or(SeqId::MIN)),
        9 => Sexp::vector(
            VecId::from_raw(999).unwrap_or(VecId::MIN),
            VecFlags::new(true, false),
        ),
        10 => Sexp::environment(EnvId::MIN),
        11 => Sexp {
            tag: SexpTag::Vector,
            flags: VecFlags::new(false, false),
            aux: 0,
            hi: 0,
            lo: 0,
        },
        12 => {
            // Echo second argument directly (covering all VecData return arms!)
            if arg_count >= 2 {
                // SAFETY: `arg_count >= 2`.
                unsafe { *arg_ptr.add(1) }
            } else {
                Sexp::NULL
            }
        }
        13 => {
            let mut dst: *mut f64 = core::ptr::null_mut();
            // SAFETY: `arg_count >= 2`.
            let vec_in = unsafe { *arg_ptr.add(1) };
            // SAFETY: `ctx` is valid.
            let n = unsafe { rook_ffi_len(core::ptr::from_ref(ctx_ref), vec_in) };
            // SAFETY: `ctx` is valid.
            let src = unsafe { rook_ffi_dbl_ptr(core::ptr::from_mut(ctx_ref), vec_in) };
            // SAFETY: `ctx` is valid.
            let out = unsafe { rook_ffi_alloc_dbl(core::ptr::from_mut(ctx_ref), n, &raw mut dst) };
            let nu = usize::try_from(n).unwrap_or(0);
            for k in 0..nu {
                // SAFETY: `src` and `dst` have `nu` elements.
                unsafe { *dst.add(k) = *src.add(k) + 1.0 };
            }
            out
        }
        14 => {
            ctx_ref
                .heap
                .alloc_vec(VecData::List(vec![Sexp::environment(EnvId::MIN)]))
                .1
        }
        _ => {
            // SAFETY: `ctx` is valid.
            unsafe { rook_ffi_set_error(core::ptr::from_mut(ctx_ref), b"c boom".as_ptr(), 6) };
            Sexp::NULL
        }
    }
}

/// Exercises `RSession::register_foreign_callable` and `.RookCall` across every input/output
/// marshaling branch and error condition in `ffi_eval.rs`.
#[test]
fn rook_call_foreign_bridge_covers_all_marshaling_and_error_branches() -> RookResult<()> {
    let mut s = RSession::default();
    s.register_foreign_callable(ForeignCallable::new("poly", None, c_poly_kernel));
    s.register_foreign_callable(ForeignCallable::new("fixed1", Some(1), c_poly_kernel));

    let ok_script = r#"
        print(is.null(.RookCall("poly")))
        print(is.null(.RookCall("poly", 0L)))
        print(.RookCall("poly", 1L) == TRUE)
        print(.RookCall("poly", 2L) == 42L)
        print(.RookCall("poly", 3L) == 2.5)
        print(typeof(.RookCall("poly", 4L)) == "raw")
        print(is.na(.RookCall("poly", 5L)))
        print(.RookCall("poly", 6L) == "ok")
        print(sum(.RookCall("poly", 7L)) == 6L)
        print(.RookCall("poly", 12L, c(TRUE, FALSE))[1L])
        print(.RookCall("poly", 12L, c(1L, 2L))[2L] == 2L)
        print(.RookCall("poly", 12L, as.numeric(1L:3L))[3L] == 3.0)
        print(Mod(.RookCall("poly", 12L, complex(real = 3.0, imaginary = 4.0))) == 5.0)
        print(typeof(.RookCall("poly", 12L, raw(2L))) == "raw")
        ch <- .RookCall("poly", 12L, c("hi", NA_character_))
        print(ch[1L] == "hi" && is.na(ch[2L]))
        lst <- .RookCall("poly", 12L, list(1L:3L, NULL))
        print(length(lst) == 2L)
        f_wrap <- function(v) .RookCall("poly", 13L, v)
        print(sum(f_wrap(c(10.0, 20.0))) == 32.0)
        print(is.null(.RookCall("fixed1", 0L)))
    "#;
    let _ = s.eval_source(FileId::MIN, ok_script)?;
    let out = s.take_stdout();
    ensure(!out.contains("FALSE"), "all .RookCall checks TRUE")?;

    for bad_call in [
        ".RookCall()\n",
        ".RookCall(function(x) x)\n",
        ".RookCall(c('a', 'b'))\n",
        ".RookCall(NA_character_)\n",
        ".RookCall('missing_fn')\n",
        ".RookCall('fixed1', 1L, 2L)\n",
        ".RookCall('poly', 12L, function(x) x)\n",
        ".RookCall('poly', 12L, list(function(x) x))\n",
        ".RookCall('poly', 12L, as.numeric(1L:100000000L))\n",
        ".RookCall('poly', 8L)\n",
        ".RookCall('poly', 9L)\n",
        ".RookCall('poly', 10L)\n",
        ".RookCall('poly', 11L)\n",
        ".RookCall('poly', 12L, list(.RookCall))\n",
        ".RookCall('poly', 14L)\n",
        ".RookCall('poly', 99L)\n",
    ] {
        ensure(
            s.eval_source(FileId::MIN, bad_call).is_err(),
            "expected .RookCall error branch",
        )?;
    }
    Ok(())
}

/// Mock `(SexpVal, SexpVal) -> F64SliceMut` native kernel returning `p0`.
///
/// # Arguments
/// * `p0` - First matrix buffer pointer.
/// * `_p1` - Second matrix buffer pointer.
///
/// # Returns
/// `p0` unchanged.
const extern "C" fn mock_dgemm_ret_p0(p0: *mut u8, _p1: *mut u8) -> *mut u8 {
    p0
}

/// Mock `(SexpVal, SexpVal) -> F64SliceMut` native kernel returning `p1`.
///
/// # Arguments
/// * `_p0` - First matrix buffer pointer.
/// * `p1` - Second matrix buffer pointer.
///
/// # Returns
/// `p1` unchanged.
const extern "C" fn mock_dgemm_ret_p1(_p0: *mut u8, p1: *mut u8) -> *mut u8 {
    p1
}

/// Mock `(SexpVal, SexpVal) -> F64SliceMut` native kernel returning `null_mut()` to force dynamic fallback.
///
/// # Arguments
/// * `_p0` - First matrix buffer pointer.
/// * `_p1` - Second matrix buffer pointer.
///
/// # Returns
/// `null_mut()`.
const extern "C" fn mock_dgemm_ret_null(_p0: *mut u8, _p1: *mut u8) -> *mut u8 {
    core::ptr::null_mut()
}

/// Verifies `Vm::try_invoke_native_kernel` square 2-D `DGEMM` `(SexpVal, SexpVal) -> F64SliceMut`
/// fast path and every guard/fallback branch in `vm.rs`.
#[test]
fn dgemm_sexp_native_kernel_fast_path_and_all_guards_are_covered() -> RookResult<()> {
    use rook_rt::abi::{
        NativeKernelEntry, NativeKernelFn, NativeKernelSig, NativeParamAbi, NativeRetAbi,
        rook_rt_matmul_blas,
    };

    let sig = NativeKernelSig::new(
        vec![NativeParamAbi::SexpVal, NativeParamAbi::SexpVal],
        NativeRetAbi::F64SliceMut,
    );
    let sig_hash = sig.sig_hash();

    let mut s = RSession::default();
    let k_blas = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_blas".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(rook_rt_matmul_blas).raw_ptr(),
        arity: 2,
        sig_hash,
        required_base_epoch: 0,
    });
    let k_p0 = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_p0".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(mock_dgemm_ret_p0).raw_ptr(),
        arity: 2,
        sig_hash,
        required_base_epoch: 0,
    });
    let k_p1 = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_p1".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(mock_dgemm_ret_p1).raw_ptr(),
        arity: 2,
        sig_hash,
        required_base_epoch: 0,
    });
    let k_null = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_null".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(mock_dgemm_ret_null).raw_ptr(),
        arity: 2,
        sig_hash,
        required_base_epoch: 0,
    });
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        mm_blas <- function(a, b) a %*% b
        mm_p0 <- function(a, b) a %*% b
        mm_p1 <- function(a, b) a %*% b
        mm_null <- function(a, b) a %*% b
        "#,
    )?;

    let mk_mat = |vals: Vec<RDouble>, dim: Option<Vec<usize>>, no_na: bool, attrs_extra: u8| {
        let mut custom = BTreeMap::new();
        if attrs_extra == 2 {
            custom.insert("tag".to_owned(), RVal::Null);
        }
        let dimnames = if attrs_extra == 1 {
            Some(vec![None, None])
        } else {
            None
        };
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(vals),
            RAttrs {
                names: None,
                dim,
                dimnames,
                class: None,
                custom,
            },
            no_na,
        )))
    };

    let d4 = vec![
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
        RDouble::from_f64(4.0),
    ];
    let sq2 = mk_mat(d4.clone(), Some(vec![2, 2]), true, 0);

    // Valid BLAS, p0-alias, p1-alias, and null deopt returns
    ensure(
        s.vm.try_invoke_native_kernel(k_blas, &[sq2.clone(), sq2.clone()])
            .is_some(),
        "square 2x2 DGEMM succeeds",
    )?;
    ensure(
        s.vm.try_invoke_native_kernel(k_p0, &[sq2.clone(), sq2.clone()])
            .is_some(),
        "p0 alias return succeeds without double-free",
    )?;
    ensure(
        s.vm.try_invoke_native_kernel(k_p1, &[sq2.clone(), sq2.clone()])
            .is_some(),
        "p1 alias return succeeds without double-free",
    )?;
    ensure(
        s.vm.try_invoke_native_kernel(k_null, &[sq2.clone(), sq2.clone()])
            .is_none(),
        "null return triggers dynamic fallback",
    )?;

    // Exhaustive rejection guards
    let int_v = RVal::int_vec(vec![RInteger::ONE; 4]);
    let no_dim = mk_mat(d4.clone(), None, true, 0);
    let na_mat = mk_mat(d4.clone(), Some(vec![2, 2]), false, 0);
    let zero_mat = mk_mat(Vec::new(), Some(vec![0, 0]), true, 0);
    let rect_mat = mk_mat(vec![RDouble::ONE; 6], Some(vec![2, 3]), true, 0);
    let sq3 = mk_mat(vec![RDouble::ONE; 9], Some(vec![3, 3]), true, 0);
    let dn_mat = mk_mat(d4.clone(), Some(vec![2, 2]), true, 1);
    let cust_mat = mk_mat(d4, Some(vec![2, 2]), true, 2);

    for pair in [
        [RVal::Null, sq2.clone()],
        [sq2.clone(), RVal::Null],
        [int_v.clone(), sq2.clone()],
        [sq2.clone(), int_v],
        [no_dim.clone(), sq2.clone()],
        [sq2.clone(), no_dim],
        [na_mat.clone(), sq2.clone()],
        [sq2.clone(), na_mat],
        [zero_mat, sq2.clone()],
        [rect_mat.clone(), sq2.clone()],
        [sq2.clone(), rect_mat],
        [sq2.clone(), sq3],
        [dn_mat.clone(), sq2.clone()],
        [sq2.clone(), dn_mat],
        [cust_mat.clone(), sq2.clone()],
        [sq2, cust_mat],
    ] {
        ensure(
            s.vm.try_invoke_native_kernel(k_blas, &pair).is_none(),
            "non-qualifying DGEMM argument pair falls back to None",
        )?;
    }

    // Also test unknown signature hash fallthrough at end of try_invoke_native_kernel
    let bad_sig = NativeKernelSig::new(
        vec![NativeParamAbi::I32, NativeParamAbi::I32],
        NativeRetAbi::F64,
    );
    let k_unknown = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_bad_sig".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(mock_dgemm_ret_null).raw_ptr(),
        arity: 2,
        sig_hash: bad_sig.sig_hash(),
        required_base_epoch: 0,
    });
    let _ = s.eval_source(FileId::MIN, "mm_bad_sig <- function(a, b) a + b\n")?;
    ensure(
        s.vm.try_invoke_native_kernel(k_unknown, &[RVal::Null, RVal::Null])
            .is_none(),
        "unrecognized 2-arg signature returns None",
    )
}
