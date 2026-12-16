// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration tests for `rook-rt` core ABI, kernels, sequences, environments, promises, COW heap, and conditions.
#![allow(clippy::too_many_lines)]

use core::num::NonZeroU32;
use rook_core::{
    EnvId, IntegerOverflow, InternedStr, NA_REAL_BITS, PointerWidth, PromiseId, RComplex, RDouble,
    RInteger, RLogical, RRaw, RefState, ReleaseOutcome,
};
use rook_error::{RookResult, ensure};
use rook_rt::abi::{
    rook_rt_refcount_is_unique, rook_rt_refcount_release, rook_rt_refcount_retain,
    rook_rt_sexp_from_double_bits, rook_rt_sexp_from_int, rook_rt_sexp_null,
    rook_rt_sexp_write_double_bits_out, rook_rt_sexp_write_int_out, rook_rt_sexp_write_null_out,
    rook_rt_vec_header_release, rook_rt_vec_header_retain,
};
use rook_rt::kernels::{
    eval_f64_math, rook_rt_f64_add, rook_rt_f64_div, rook_rt_f64_idiv, rook_rt_f64_log,
    rook_rt_f64_mod, rook_rt_f64_mul, rook_rt_f64_neg, rook_rt_f64_pow, rook_rt_f64_sqrt,
    rook_rt_f64_sub, rook_rt_i32_add, rook_rt_i32_idiv, rook_rt_i32_mod, rook_rt_i32_mul,
    rook_rt_i32_neg, rook_rt_i32_sub, rook_rt_is_na_or_nan, rook_rt_is_na_real,
    rook_rt_is_nan_not_na, rook_rt_na_real_bits, rook_rt_nan_bits, vec_f64_add_recycled,
    vec_i32_add_recycled,
};
use rook_rt::{
    ClosureId, CompactSeqDesc, ConditionFrame, ConditionStack, DecodedSexp, EnvArena, HandlerSpec,
    INLINE_ENV_CAP, OnExitQueue, PromiseArena, PromiseForceStep, RCondition, RefCountWord, RtHeap,
    RtMathOp, S4ObjId, SeqId, Sexp, SexpTag, SignalResolution, VecData, VecElemKind, VecFlags,
    VecHeader, VecId,
};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Verifies `#[repr(C)]` `Sexp`, `VecHeader`, `RefCountWord`, `VecFlags`, handle types, and C ABI fns.
///
/// # Returns
/// `Ok(())` when all ABI layout and refcount invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn abi_layout_refcount_and_sexp_roundtrips() -> RookResult<()> {
    ensure(size_of::<Sexp>() == 16, "Sexp is 16 bytes")?;
    ensure(size_of::<VecHeader>() == 32, "VecHeader is 32 bytes")?;
    let hdr_low = VecHeader::new_unique(VecElemKind::Double, 2, true, 0x1000);
    let hdr_high = VecHeader::new_unique(VecElemKind::Double, 2, true, 0x1_0000_0010);
    ensure(
        hdr_low.data_addr_for_width(PointerWidth::Bits32) == Some(0x1000)
            && hdr_high.data_addr_for_width(PointerWidth::Bits32).is_none()
            && hdr_high.data_addr_for_width(PointerWidth::Bits64) == Some(0x1_0000_0010),
        "VecHeader::data_addr_for_width 32/64-bit checks",
    )?;
    let mut out_sexp = Sexp::int(RInteger::ONE);
    rook_rt_sexp_write_null_out(&mut out_sexp);
    ensure(out_sexp.is_null(), "write_null_out")?;
    rook_rt_sexp_write_int_out(&mut out_sexp, 99);
    ensure(out_sexp == rook_rt_sexp_from_int(99), "write_int_out")?;
    rook_rt_sexp_write_double_bits_out(&mut out_sexp, NA_REAL_BITS);
    ensure(
        out_sexp == rook_rt_sexp_from_double_bits(NA_REAL_BITS),
        "write_double_bits_out",
    )?;

    ensure(VecId::from_raw(0).is_none(), "VecId 0 rejected")?;
    ensure(
        VecId::from_zero_index(usize::MAX).is_none(),
        "VecId max rejected",
    )?;
    let vid = VecId::from_zero_index(0).unwrap_or(VecId::MIN);
    ensure(vid.zero_index() == 0 && vid.raw() == 1, "VecId index/raw")?;
    ensure(vid.to_string() == "vec#1", "VecId display")?;
    ensure(SeqId::MIN.to_string() == "seq#1", "SeqId display")?;
    ensure(ClosureId::MIN.to_string() == "clos#1", "ClosureId display")?;
    ensure(S4ObjId::MIN.to_string() == "s4#1", "S4ObjId display")?;
    ensure(SeqId::from_raw(0).is_none(), "SeqId 0")?;
    ensure(ClosureId::from_raw(0).is_none(), "ClosureId 0")?;
    ensure(S4ObjId::from_raw(0).is_none(), "S4ObjId 0")?;
    ensure(SeqId::from_zero_index(0).is_some(), "SeqId z0")?;
    ensure(ClosureId::from_zero_index(0).is_some(), "ClosureId z0")?;
    ensure(S4ObjId::from_zero_index(0).is_some(), "S4ObjId z0")?;
    ensure(
        SeqId::MIN.zero_index() == 0
            && ClosureId::MIN.zero_index() == 0
            && S4ObjId::MIN.zero_index() == 0,
        "zero_index",
    )?;

    ensure(RefCountWord::from_raw(0).is_none(), "rc 0 rejected")?;
    let rc1 = RefCountWord::default();
    ensure(
        rc1.raw() == 1 && rook_rt_refcount_is_unique(rc1),
        "rc1 unique",
    )?;
    ensure(
        RefCountWord::from_ref_state(RefState::Unique) == RefCountWord::UNIQUE,
        "from Unique",
    )?;
    ensure(
        RefCountWord::from_ref_state(RefState::Shared(NonZeroU32::MIN)).raw() == 2,
        "Shared(1) clamped to 2",
    )?;
    let nz3 = NonZeroU32::new(3).unwrap_or(NonZeroU32::MIN);
    let rc3 = RefCountWord::from_ref_state(RefState::Shared(nz3));
    ensure(rc3.to_ref_state() == RefState::Shared(nz3), "to Shared(3)")?;
    ensure(
        RefCountWord::from_ref_state(RefState::Immutable).is_immortal(),
        "from Immutable",
    )?;
    ensure(
        RefCountWord::IMMORTAL.to_ref_state() == RefState::Immutable,
        "to Immutable",
    )?;
    ensure(rc1.to_ref_state() == RefState::Unique, "to Unique")?;

    let rc2 = rook_rt_refcount_retain(rc1);
    ensure(rc2.raw() == 2 && !rc2.is_unique(), "rc2 shared")?;
    let rel2 = rook_rt_refcount_release(rc2);
    ensure(
        !rel2.should_deallocate && rel2.next.is_unique(),
        "rc2 -> rc1",
    )?;
    let rel1 = rook_rt_refcount_release(rel2.next);
    ensure(rel1.should_deallocate, "rc1 -> deallocate")?;
    let rel_imm = rook_rt_refcount_release(RefCountWord::IMMORTAL);
    ensure(
        !rel_imm.should_deallocate && rel_imm.next.is_immortal(),
        "immortal release",
    )?;
    ensure(
        RefCountWord::from_raw(2).unwrap_or_default().release().1
            == ReleaseOutcome::Retained(RefState::Unique),
        "rc2 release outcome",
    )?;

    let mut flags = VecFlags::new(false, false);
    ensure(
        !flags.no_na() && !flags.is_object() && flags.raw() == 0,
        "flags 0",
    )?;
    flags.set_no_na(true);
    flags.set_is_object(true);
    ensure(flags.no_na() && flags.is_object(), "flags set true")?;
    flags.set_no_na(false);
    flags.set_is_object(false);
    ensure(flags == VecFlags::new(false, false), "flags set false")?;
    let both = VecFlags::new(true, true);
    ensure(both.no_na() && both.is_object(), "flags new(true, true)")?;

    let mut hdr = VecHeader::new_unique(VecElemKind::Double, 4, true, 0);
    rook_rt_vec_header_retain(&mut hdr);
    ensure(!rook_rt_vec_header_release(&mut hdr), "hdr 2 -> 1")?;
    ensure(rook_rt_vec_header_release(&mut hdr), "hdr 1 -> dealloc")?;

    verify_sexp_constructors()?;
    verify_sexp_malformed_decodes()
}

/// Exercises every `Sexp` constructor and `extern "C"` builder round-trip.
///
/// # Returns
/// `Ok(())` when all valid `Sexp` variants decode losslessly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_sexp_constructors() -> RookResult<()> {
    ensure(
        Sexp::default().is_null() && rook_rt_sexp_null().is_null(),
        "NULL",
    )?;
    ensure(
        Sexp::logical(RLogical::False).decode() == Some(DecodedSexp::Logical(RLogical::False)),
        "FALSE",
    )?;
    ensure(
        Sexp::logical(RLogical::True).decode() == Some(DecodedSexp::Logical(RLogical::True)),
        "TRUE",
    )?;
    ensure(
        Sexp::logical(RLogical::Na).decode() == Some(DecodedSexp::Logical(RLogical::Na)),
        "NA logical",
    )?;
    ensure(
        rook_rt_sexp_from_int(42).decode() == Some(DecodedSexp::Int(RInteger::from_raw_abi(42))),
        "int 42",
    )?;
    ensure(
        Sexp::int(RInteger::NA).decode() == Some(DecodedSexp::Int(RInteger::NA)),
        "NA_integer_",
    )?;
    ensure(
        rook_rt_sexp_from_double_bits(NA_REAL_BITS).decode()
            == Some(DecodedSexp::Double(RDouble::NA)),
        "NA_real_ sexp",
    )?;
    ensure(
        Sexp::double(RDouble::ONE).decode() == Some(DecodedSexp::Double(RDouble::ONE)),
        "double 1.0",
    )?;
    ensure(
        Sexp::raw_byte(RRaw::new(0xab)).decode() == Some(DecodedSexp::Raw(RRaw::new(0xab))),
        "raw 0xab",
    )?;
    ensure(
        Sexp::str_scalar(InternedStr::Na).decode() == Some(DecodedSexp::Str(InternedStr::Na)),
        "NA_character_",
    )?;
    let mut interner = SymbolInterner::new();
    let sym = interner.intern("abc")?;
    ensure(
        Sexp::str_scalar(InternedStr::Present(sym)).decode()
            == Some(DecodedSexp::Str(InternedStr::Present(sym))),
        "present str",
    )?;
    ensure(
        Sexp::vector(VecId::MIN, VecFlags::default()).decode()
            == Some(DecodedSexp::Vector(VecId::MIN)),
        "vec sexp",
    )?;
    ensure(
        Sexp::compact_seq(SeqId::MIN).decode() == Some(DecodedSexp::CompactSeq(SeqId::MIN)),
        "seq sexp",
    )?;
    ensure(
        Sexp::environment(EnvId::MIN).decode() == Some(DecodedSexp::Environment(EnvId::MIN)),
        "env sexp",
    )?;
    ensure(
        Sexp::promise(PromiseId::MIN).decode() == Some(DecodedSexp::Promise(PromiseId::MIN)),
        "prom sexp",
    )?;
    ensure(
        Sexp::closure(ClosureId::MIN).decode() == Some(DecodedSexp::Closure(ClosureId::MIN)),
        "clos sexp",
    )?;
    ensure(
        Sexp::s4_object(S4ObjId::MIN).decode() == Some(DecodedSexp::S4Object(S4ObjId::MIN)),
        "s4 sexp",
    )
}

/// Verifies malformed raw `Sexp` payloads decode safely to `None`.
///
/// # Returns
/// `Ok(())` when all malformed tags/payloads are rejected.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_sexp_malformed_decodes() -> RookResult<()> {
    for bad_tag in [
        SexpTag::Vector,
        SexpTag::CompactSeq,
        SexpTag::Environment,
        SexpTag::Promise,
        SexpTag::Closure,
        SexpTag::S4Object,
    ] {
        let bad = Sexp {
            tag: bad_tag,
            flags: VecFlags::default(),
            aux: 1,
            hi: 0,
            lo: 0,
        };
        ensure(bad.decode().is_none(), "0 handle rejected")?;
    }
    let bad_str = Sexp {
        tag: SexpTag::StrScalar,
        flags: VecFlags::default(),
        aux: 1,
        hi: 0,
        lo: 0,
    };
    ensure(bad_str.decode().is_none(), "StrScalar aux=1 lo=0 rejected")?;
    let bad_int = Sexp {
        tag: SexpTag::IntScalar,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: u64::MAX,
    };
    ensure(bad_int.decode().is_none(), "IntScalar lo=u64::MAX rejected")?;
    let bad_raw = Sexp {
        tag: SexpTag::RawScalar,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 999,
    };
    ensure(bad_raw.decode().is_none(), "RawScalar lo=999 rejected")
}

/// Verifies cross-platform `NA_real_` vs `NaN` propagation and checked `i32` overflow kernels.
///
/// # Returns
/// `Ok(())` when all scalar and recycled arithmetic kernels pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn kernels_preserve_na_real_payload_and_checked_i32_overflow() -> RookResult<()> {
    let na = rook_rt_na_real_bits();
    let nan = rook_rt_nan_bits();
    let two = 2.0_f64.to_bits();
    let zero = 0.0_f64.to_bits();
    let one = 1.0_f64.to_bits();
    let inf = f64::INFINITY.to_bits();

    ensure(
        rook_rt_is_na_real(na) && !rook_rt_is_nan_not_na(na),
        "NA pred",
    )?;
    ensure(
        !rook_rt_is_na_real(nan) && rook_rt_is_nan_not_na(nan),
        "NaN pred",
    )?;
    ensure(
        rook_rt_is_na_or_nan(na) && rook_rt_is_na_or_nan(nan),
        "is.na",
    )?;
    ensure(!rook_rt_is_na_or_nan(two), "finite not na")?;

    // Order-independent NA_real_ > NaN propagation!
    ensure(
        rook_rt_f64_add(na, nan) == na && rook_rt_f64_add(nan, na) == na,
        "add NA>NaN",
    )?;
    ensure(
        rook_rt_f64_sub(na, nan) == na && rook_rt_f64_mul(nan, na) == na,
        "sub/mul NA>NaN",
    )?;
    ensure(rook_rt_f64_div(zero, zero) == nan, "0/0 == NaN")?;
    ensure(rook_rt_f64_pow(na, zero) == one, "NA^0 == 1")?;
    ensure(rook_rt_f64_pow(one, na) == one, "1^NA == 1")?;
    ensure(
        rook_rt_f64_pow(na, two) == na && rook_rt_f64_pow(two, na) == na,
        "pow NA",
    )?;
    ensure(
        rook_rt_f64_pow(nan, two) == nan && rook_rt_f64_pow(two, nan) == nan,
        "pow NaN",
    )?;
    ensure(
        rook_rt_f64_pow(two, 3.0_f64.to_bits()) == 8.0_f64.to_bits(),
        "2^3 == 8",
    )?;

    ensure(
        rook_rt_f64_idiv(na, two) == na && rook_rt_f64_idiv(inf, two) == inf,
        "idiv NA/Inf",
    )?;
    ensure(
        rook_rt_f64_idiv((-7.0_f64).to_bits(), two) == (-4.0_f64).to_bits(),
        "-7 %/% 2 == -4",
    )?;
    ensure(
        rook_rt_f64_mod(na, two) == na && rook_rt_f64_mod(two, na) == na,
        "mod NA",
    )?;
    ensure(
        rook_rt_f64_mod(nan, two) == nan && rook_rt_f64_mod(two, nan) == nan,
        "mod NaN",
    )?;
    ensure(
        rook_rt_f64_mod(two, zero) == nan && rook_rt_f64_mod(inf, two) == nan,
        "mod 0/Inf",
    )?;
    ensure(rook_rt_f64_mod(two, inf) == two, "2 %% Inf == 2")?;
    ensure(
        rook_rt_f64_mod((-7.0_f64).to_bits(), 3.0_f64.to_bits()) == two,
        "-7 %% 3 == 2",
    )?;
    ensure(
        rook_rt_f64_neg(na) == na && rook_rt_f64_neg(nan) == nan,
        "neg NA/NaN",
    )?;

    ensure(
        !rook_rt_f64_sqrt(na).nan_produced && rook_rt_f64_sqrt(na).bits == na,
        "sqrt NA",
    )?;
    ensure(
        !rook_rt_f64_log(nan).nan_produced && rook_rt_f64_log(nan).bits == nan,
        "log NaN",
    )?;
    ensure(
        rook_rt_f64_sqrt((-1.0_f64).to_bits()).nan_produced,
        "sqrt(-1) warns",
    )?;
    ensure(
        rook_rt_f64_log((-1.0_f64).to_bits()).nan_produced,
        "log(-1) warns",
    )?;
    for op in [
        RtMathOp::Sqrt,
        RtMathOp::Log,
        RtMathOp::Exp,
        RtMathOp::Sin,
        RtMathOp::Cos,
        RtMathOp::Abs,
        RtMathOp::Floor,
        RtMathOp::Ceiling,
        RtMathOp::Trunc,
    ] {
        ensure(
            !eval_f64_math(op, 4.0_f64.to_bits()).nan_produced,
            "math finite",
        )?;
    }

    let add_ov = rook_rt_i32_add(i32::MAX, 1);
    ensure(
        add_ov.value == i32::MIN && add_ov.overflowed,
        "i32::MAX + 1 ov",
    )?;
    let add_na = rook_rt_i32_add(i32::MIN, 5);
    ensure(
        add_na.value == i32::MIN && !add_na.overflowed,
        "NA + 5 no new ov",
    )?;
    ensure(rook_rt_i32_sub(-i32::MAX, 1).overflowed, "-MAX - 1 ov")?;
    ensure(rook_rt_i32_mul(100_000, 100_000).overflowed, "mul ov")?;
    ensure(
        rook_rt_i32_idiv(-7, 2) == -4 && rook_rt_i32_idiv(5, 0) == i32::MIN,
        "i32 idiv",
    )?;
    ensure(
        rook_rt_i32_mod(-7, 3) == 2 && rook_rt_i32_mod(5, 0) == i32::MIN,
        "i32 mod",
    )?;
    ensure(
        rook_rt_i32_neg(5) == -5 && rook_rt_i32_neg(i32::MIN) == i32::MIN,
        "i32 neg",
    )?;

    let (empty_f, wf0) = vec_f64_add_recycled(&[], &[RDouble::ONE]);
    ensure(
        empty_f.is_empty() && !wf0.non_multiple_recycle,
        "empty f64 recycle",
    )?;
    let (empty_f2, _) = vec_f64_add_recycled(&[RDouble::ONE], &[]);
    ensure(empty_f2.is_empty(), "empty rhs f64 recycle")?;
    let (rec_f, wf1) = vec_f64_add_recycled(
        &[RDouble::ONE, RDouble::ONE],
        &[RDouble::ONE, RDouble::ONE, RDouble::ONE],
    );
    ensure(
        rec_f.len() == 3 && wf1.non_multiple_recycle,
        "non-multiple f64 warn",
    )?;

    let (empty_i, wi0) = vec_i32_add_recycled(&[RInteger::ONE], &[]);
    ensure(
        empty_i.is_empty() && !wi0.domain_or_overflow,
        "empty i32 recycle",
    )?;
    let (empty_int_lhs, _) = vec_i32_add_recycled(&[], &[RInteger::ONE]);
    ensure(empty_int_lhs.is_empty(), "empty lhs i32 recycle")?;
    let (rec_i, wi1) = vec_i32_add_recycled(
        &[RInteger::MAX_FINITE, RInteger::ONE],
        &[RInteger::ONE, RInteger::ONE, RInteger::ONE],
    );
    ensure(
        rec_i.len() == 3 && wi1.non_multiple_recycle && wi1.domain_or_overflow,
        "i32 recycle + overflow",
    )?;
    let (_, wi2) = vec_i32_add_recycled(&[RInteger::ONE], &[RInteger::ONE, RInteger::ONE]);
    ensure(
        !wi2.non_multiple_recycle && !wi2.domain_or_overflow,
        "exact i32",
    )
}

/// Verifies `CompactSeqDesc` `O(1)` indexing, slicing, closed-form reductions, and boundary checks.
///
/// # Returns
/// `Ok(())` when all compact arithmetic sequence invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn compact_sequences_support_o1_operations_and_overflow_guards() -> RookResult<()> {
    let asc = CompactSeqDesc::colon(1, 1_000_000_000)?;
    ensure(asc.len() == 1_000_000_000 && !asc.is_empty(), "1e9 len")?;
    ensure(
        asc.get_one_based(0).is_none() && asc.get_one_based(500_000_000) == Some(500_000_000),
        "1-based",
    )?;
    ensure(asc.get_zero_based(1_000_000_000).is_none(), "oob 0-based")?;
    ensure(
        asc.min_val() == Some(1) && asc.max_val() == Some(1_000_000_000),
        "min/max",
    )?;
    ensure(
        (asc.sum_f64().to_f64() - 500_000_000_500_000_000.0).abs() <= 128.0,
        "closed-form sum_f64",
    )?;
    ensure(
        asc.sum_checked_i32() == (RInteger::NA, IntegerOverflow::OverflowToNa),
        "1:1e9 i32 sum overflows cleanly",
    )?;

    let desc = CompactSeqDesc::colon(5, 1)?;
    ensure(desc.step == -1 && desc.len() == 5, "5:1 descending")?;
    ensure(
        desc.sum_checked_i32() == (RInteger::from_raw_abi(15), IntegerOverflow::Exact),
        "sum 5:1",
    )?;
    let sub_fwd = desc
        .slice_contiguous(2, 4)
        .ok_or_else(|| rook_error::RookError::Runtime {
            message: "slice".to_owned(),
            span: None,
        })?;
    ensure(sub_fwd.start == 4 && sub_fwd.len() == 3, "forward slice")?;
    let sub_rev = desc
        .slice_contiguous(4, 2)
        .ok_or_else(|| rook_error::RookError::Runtime {
            message: "rev slice".to_owned(),
            span: None,
        })?;
    ensure(
        sub_rev.start == 2 && sub_rev.step == 1 && sub_rev.len() == 3,
        "reverse slice",
    )?;
    ensure(desc.slice_contiguous(1, 99).is_none(), "oob slice")?;
    ensure(desc.slice_contiguous(0, 2).is_none(), "zero first slice")?;
    let min_step_seq = CompactSeqDesc {
        start: 0,
        step: i64::MIN,
        len: 2,
        refcount: RefCountWord::UNIQUE,
    };
    ensure(
        min_step_seq.slice_contiguous(2, 1).is_none(),
        "i64::MIN neg step",
    )?;

    ensure(
        CompactSeqDesc::colon(i64::MIN, i64::MAX).is_err(),
        "u64 len overflow",
    )?;
    ensure(
        CompactSeqDesc::seq_int(3, 3, 0)?.len() == 1,
        "seq.int(3,3,0)",
    )?;
    ensure(
        CompactSeqDesc::seq_int(3, 3, 2)?.step == 2,
        "seq.int(3,3,2)",
    )?;
    ensure(CompactSeqDesc::seq_int(1, 5, 0).is_err(), "by == 0 err")?;
    ensure(CompactSeqDesc::seq_int(1, 5, -1).is_err(), "wrong sign < 0")?;
    ensure(CompactSeqDesc::seq_int(5, 1, 1).is_err(), "wrong sign > 0")?;
    ensure(
        CompactSeqDesc::seq_int(i64::MIN, i64::MAX, 1).is_err(),
        "seq_int len overflow",
    )?;
    ensure(CompactSeqDesc::seq_int(10, 2, -3)?.len() == 3, "10, 7, 4")?;

    let empty = CompactSeqDesc {
        start: 1,
        step: 1,
        len: 0,
        refcount: RefCountWord::UNIQUE,
    };
    ensure(
        empty.is_empty()
            && empty.min_val().is_none()
            && empty.max_val().is_none()
            && empty.sum_f64() == RDouble::ZERO
            && empty.sum_checked_i32() == (RInteger::ZERO, IntegerOverflow::Exact)
            && empty.fits_in_i32(),
        "empty seq invariants",
    )?;

    // Huge > 2^53 sum_f64 & i128 overflow branches
    let huge = CompactSeqDesc {
        start: 1_000_000_000_000,
        step: 1_000_000,
        len: 100_000_000,
        refcount: RefCountWord::UNIQUE,
    };
    ensure(
        huge.sum_f64().is_finite() && !huge.fits_in_i32() && huge.materialize_i32().is_none(),
        "huge",
    )?;
    let astro = CompactSeqDesc {
        start: i64::MAX / 2,
        step: 1,
        len: u64::MAX,
        refcount: RefCountWord::UNIQUE,
    };
    ensure(astro.sum_f64().is_finite(), "astro f64 fallback")?;
    ensure(
        astro.min_val().is_none() && astro.max_val().is_none(),
        "astro i64 end overflow",
    )?;
    ensure(
        astro.materialize_f64().is_err(),
        "astro materialize_f64 rejected",
    )?;
    ensure(
        astro.sum_checked_i32() == (RInteger::NA, IntegerOverflow::OverflowToNa),
        "astro i128 mul overflow",
    )?;

    let small = CompactSeqDesc::colon(1, 4)?;
    ensure(
        (small.sum_f64().to_f64() - 10.0).abs() < 1e-12,
        "small exact sum_f64",
    )?;
    ensure(
        small
            .materialize_i32()
            .as_ref()
            .is_some_and(|v| v.len() == 4),
        "mat i32",
    )?;
    ensure(small.materialize_f64()?.len() == 4, "mat f64")
}

/// Verifies `EnvArena` inline-to-indexed promotion, locking, `super_assign`, callable lookup,
/// `PromiseArena` cycle detection, `RtHeap` COW zero-copy/duplication, cycle collection, and `ConditionStack`.
///
/// # Returns
/// `Ok(())` when all environment, promise, heap, GC, and condition invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn env_promise_heap_cycle_collector_and_conditions_work_end_to_end() -> RookResult<()> {
    verify_env_and_promise_arenas()?;
    verify_heap_cow_and_releases()?;
    verify_conditions_and_on_exit()
}

/// Tests `EnvArena` and `PromiseArena` edge cases.
///
/// # Returns
/// `Ok(())` when all environment and promise transitions succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_env_and_promise_arenas() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let mut envs = EnvArena::default();
    let plus_sym = interner.intern("+")?;
    let c_sym = interner.intern("c")?;
    envs.watch_base_primitive(plus_sym);

    // Defining in base_env does not bump guard epoch; shadowing in global_env does!
    let dummy_clos = Sexp::closure(ClosureId::MIN);
    envs.define(envs.base_env, c_sym, dummy_clos)?;
    envs.define(envs.base_env, plus_sym, dummy_clos)?;
    ensure(envs.base_guard_epoch == 0, "base_env define keeps epoch 0")?;
    envs.define(envs.global_env, plus_sym, Sexp::int(RInteger::ONE))?;
    ensure(envs.base_guard_epoch == 1, "shadowing '+' bumps epoch")?;

    // Callable lookup skips non-closure `c <- 42` in child env and resolves `base::c`!
    let child = envs.alloc_env(Some(envs.global_env));
    envs.define(child, c_sym, Sexp::int(RInteger::from_raw_abi(42)))?;
    ensure(
        envs.lookup(child, c_sym)?.tag == SexpTag::IntScalar,
        "var lookup gets 42",
    )?;
    ensure(
        envs.lookup_callable(child, c_sym)? == dummy_clos,
        "callable skips 42",
    )?;
    let missing_sym = interner.intern("nope")?;
    ensure(envs.lookup(child, missing_sym).is_err(), "unbound var err")?;
    ensure(
        envs.lookup_callable(child, missing_sym).is_err(),
        "unbound fn err",
    )?;

    // Inline overwrite (unlocked), all_values on non-empty Inline, locking, and promotion
    ensure(
        envs.define(child, c_sym, Sexp::int(RInteger::ONE))?
            .is_some(),
        "inline overwrite",
    )?;
    ensure(
        !envs.frame(child)?.bindings.all_values().is_empty(),
        "inline all_values",
    )?;
    ensure(
        envs.frame_mut(child)?.bindings.lock(missing_sym).is_err(),
        "lock missing inline",
    )?;
    envs.frame_mut(child)?.bindings.lock(c_sym)?;
    ensure(
        envs.define(child, c_sym, Sexp::NULL).is_err(),
        "locked inline err",
    )?;

    for idx in 0..=INLINE_ENV_CAP {
        let s = interner.intern(&format!("v_{idx}"))?;
        envs.define(child, s, Sexp::int(RInteger::ONE))?;
    }
    ensure(
        envs.frame(child)?.bindings.is_indexed(),
        "promoted to Indexed",
    )?;
    let v0 = interner.intern("v_0")?;
    ensure(
        envs.define(child, v0, Sexp::NULL)?.is_some(),
        "indexed overwrite",
    )?;
    ensure(
        envs.frame_mut(child)?.bindings.lock(missing_sym).is_err(),
        "lock missing indexed",
    )?;
    envs.frame_mut(child)?.bindings.lock(v0)?;
    ensure(
        envs.define(child, v0, Sexp::int(RInteger::ZERO)).is_err(),
        "locked indexed err",
    )?;
    ensure(
        envs.frame(child)?.bindings.all_values().len() > INLINE_ENV_CAP,
        "indexed all_values",
    )?;

    // Super-assignment `<<-` updating enclosing `child` vs falling through to `global_env`
    let grandchild = envs.alloc_env(Some(child));
    let v1 = interner.intern("v_1")?;
    envs.super_assign(grandchild, v1, Sexp::double(RDouble::ONE))?;
    ensure(
        envs.lookup(child, v1)? == Sexp::double(RDouble::ONE),
        "<<- hit parent",
    )?;
    let fresh_global = interner.intern("g_new")?;
    envs.super_assign(grandchild, fresh_global, Sexp::logical(RLogical::True))?;
    ensure(
        envs.lookup(envs.global_env, fresh_global)? == Sexp::logical(RLogical::True),
        "<<- global",
    )?;

    let oob_env = EnvId::from_zero_index(999).unwrap_or(EnvId::MIN);
    ensure(
        envs.frame(oob_env).is_err() && envs.frame_mut(oob_env).is_err(),
        "oob env",
    )?;
    ensure(
        envs.define(oob_env, c_sym, Sexp::NULL).is_err(),
        "define oob env",
    )?;
    ensure(
        envs.super_assign(oob_env, c_sym, Sexp::NULL).is_err(),
        "super_assign oob",
    )?;
    let orphan = envs.alloc_env(Some(oob_env));
    ensure(
        envs.super_assign(orphan, c_sym, Sexp::NULL).is_err(),
        "super_assign oob parent",
    )?;
    ensure(envs.lookup(oob_env, c_sym).is_err(), "lookup oob")?;
    ensure(
        envs.lookup_callable(oob_env, c_sym).is_err(),
        "lookup_callable oob",
    )?;

    // PromiseArena cycle guard + abort + memoization
    let mut proms = PromiseArena::new();
    let pid = proms.alloc(77, envs.global_env);
    ensure(
        proms.begin_force(pid)?
            == PromiseForceStep::Evaluate {
                expr_tag: 77,
                env: envs.global_env,
            },
        "first force evaluates",
    )?;
    ensure(
        proms.begin_force(pid).is_err(),
        "recursive force cycle rejected",
    )?;
    proms.abort_force(pid)?;
    ensure(
        matches!(proms.begin_force(pid)?, PromiseForceStep::Evaluate { .. }),
        "abort restores",
    )?;
    proms.complete_force(pid, Sexp::int(RInteger::ONE))?;
    proms.abort_force(pid)?;
    ensure(
        proms.begin_force(pid)? == PromiseForceStep::Memoized(Sexp::int(RInteger::ONE)),
        "memoized force",
    )?;
    ensure(proms.slot(pid).is_ok(), "live prom slot")?;
    proms.slot_mut(pid)?.alive = false;
    ensure(proms.slot(pid).is_err(), "dead prom slot")?;
    let oob_p = PromiseId::from_zero_index(99).unwrap_or(PromiseId::MIN);
    ensure(
        proms.slot(oob_p).is_err()
            && proms.slot_mut(oob_p).is_err()
            && proms.begin_force(oob_p).is_err()
            && proms.complete_force(oob_p, Sexp::NULL).is_err()
            && proms.abort_force(oob_p).is_err(),
        "oob prom methods",
    )
}

/// Tests `RtHeap` COW zero-copy vs shared copy, lazy seq materialization, and refcount cascades.
///
/// # Returns
/// `Ok(())` when all COW and release invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_heap_cow_and_releases() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let mut heap = RtHeap::new();

    // Single-owner mutation performs 0 copies; shared mutation performs 1 copy!
    let (vid, vsexp) = heap.alloc_vec(VecData::Int(vec![RInteger::ONE, RInteger::ZERO]));
    let u1 = heap.ensure_unique_vec(vid)?;
    ensure(
        u1 == vid && heap.cow_copies() == 0,
        "unique ensure_unique 0 copies",
    )?;
    heap.retain_sexp(vsexp);
    let u_int_copy = heap.ensure_unique_vec(vid)?;
    ensure(
        u_int_copy != vid && heap.cow_copies() == 1,
        "shared atomic COW copy",
    )?;
    heap.release_sexp(Sexp::vector(u_int_copy, VecFlags::default()));
    heap.release_sexp(Sexp::vector(u_int_copy, VecFlags::default()));

    // AttrTable::is_empty short-circuit arms
    let mut at = rook_rt::AttrTable::default();
    ensure(at.is_empty(), "empty AttrTable")?;
    at.extra.insert(interner.intern("e")?, Sexp::NULL);
    ensure(!at.is_empty(), "extra non-empty")?;
    at.extra.clear();
    at.class = Some(vec![]);
    ensure(!at.is_empty(), "class non-empty")?;
    at.class = None;
    at.dimnames = Some(vec![]);
    ensure(!at.is_empty(), "dimnames non-empty")?;
    at.dimnames = None;
    at.dim = Some(vec![1]);
    ensure(!at.is_empty(), "dim non-empty")?;
    at.dim = None;
    at.names = Some(vec![]);
    ensure(!at.is_empty(), "names non-empty")?;

    // Attach extra attribute & list items, retain to Shared(2), then ensure_unique
    let attr_sym = interner.intern("meta")?;
    let (_, inner_vec) = heap.alloc_vec(VecData::Raw(vec![RRaw::new(1)]));
    let (list_id, list_sexp) = heap.alloc_vec(VecData::List(vec![inner_vec]));
    heap.retain_sexp(inner_vec);
    heap.vec_slot_mut(list_id)?
        .attrs
        .extra
        .insert(attr_sym, vsexp);
    heap.retain_sexp(vsexp);
    heap.retain_sexp(list_sexp);
    let copied_list = heap.ensure_unique_vec(list_id)?;
    ensure(
        copied_list != list_id && heap.cow_copies() == 2,
        "shared list COW copy",
    )?;
    heap.release_sexp(list_sexp);
    heap.release_sexp(Sexp::vector(copied_list, VecFlags::default()));

    // Allocate all remaining VecData kinds (empty & non-empty)
    let _ = heap.alloc_vec(VecData::Logical(vec![]));
    let _ = heap.alloc_vec(VecData::Double(vec![RDouble::NA]));
    let _ = heap.alloc_vec(VecData::Complex(vec![RComplex::NA]));
    let _ = heap.alloc_vec(VecData::Character(vec![InternedStr::Na]));

    // Compact sequence lazy materialization (i32 and >i32)
    let (sid_small, seq_sexp) = heap.alloc_seq(CompactSeqDesc::colon(1, 3)?);
    ensure(
        RtHeap::is_compact_seq(seq_sexp) && !RtHeap::is_compact_seq(Sexp::NULL),
        "is_compact_seq",
    )?;
    heap.retain_sexp(seq_sexp);
    let mat_small = heap.materialize_seq_for_mutation(sid_small)?;
    ensure(
        matches!(heap.vec_slot(mat_small)?.data, VecData::Int(_)),
        "small seq -> Int",
    )?;
    heap.release_sexp(seq_sexp);

    let (sid_big, _) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?);
    let mat_big = heap.materialize_seq_for_mutation(sid_big)?;
    ensure(
        matches!(heap.vec_slot(mat_big)?.data, VecData::Double(_)),
        "64-bit seq -> Double",
    )?;
    heap.release_sexp(Sexp::compact_seq(sid_big));
    let oob_seq_id = SeqId::from_zero_index(999).unwrap_or(SeqId::MIN);
    ensure(
        heap.materialize_seq_for_mutation(oob_seq_id).is_err(),
        "oob seq mat",
    )?;
    let (sid_huge, _) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 4_000_000_000)?);
    ensure(
        heap.materialize_seq_for_mutation(sid_huge).is_err(),
        "oversized seq mat",
    )?;

    // Unique EnvFrame deallocation + release cascades + cycle GC on the same heap!
    let tmp_env = heap.envs.alloc_env(None);
    heap.envs.define(tmp_env, attr_sym, Sexp::NULL)?;
    heap.release_sexp(Sexp::environment(tmp_env));
    verify_release_cascades(&mut heap, &mut interner)?;
    verify_heap_cycle_collector(&mut heap, &mut interner)
}

/// Exercises reference-count release cascades across promises, closures, S4 objects, and invalid handles.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all release cascades succeed cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_release_cascades(heap: &mut RtHeap, interner: &mut SymbolInterner) -> RookResult<()> {
    let p_un = heap.promises.alloc(1, heap.envs.global_env);
    heap.retain_sexp(Sexp::promise(p_un));
    heap.release_sexp(Sexp::promise(p_un));
    heap.release_sexp(Sexp::promise(p_un));

    let p_ev = heap.promises.alloc(2, heap.envs.global_env);
    let _ = heap.promises.begin_force(p_ev)?;
    heap.promises
        .complete_force(p_ev, Sexp::int(RInteger::ONE))?;
    heap.release_sexp(Sexp::promise(p_ev));

    let cls_sym = interner.intern("C")?;
    let mut s4_map = BTreeMap::new();
    s4_map.insert(cls_sym, Sexp::int(RInteger::ONE));
    let (_, s4_sexp) = heap.alloc_s4(cls_sym, s4_map);
    heap.retain_sexp(s4_sexp);
    heap.release_sexp(s4_sexp);
    heap.release_sexp(s4_sexp);

    let (_, c_sexp) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![Sexp::NULL]);
    heap.retain_sexp(c_sexp);
    heap.release_sexp(c_sexp);
    heap.release_sexp(c_sexp);
    heap.release_sexp(c_sexp);
    heap.release_sexp(s4_sexp);
    heap.release_sexp(Sexp::promise(p_ev));
    heap.release_sexp(Sexp::environment(
        EnvId::from_zero_index(999).unwrap_or(EnvId::MIN),
    ));
    let bad = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };
    heap.release_sexp(bad);
    heap.retain_sexp(bad);
    heap.retain_sexp(Sexp::NULL);
    Ok(())
}

/// Tests `RtHeap::collect_cycles` reclamation of closure-environment cycles and preservation of live roots.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`] containing prior dead slots and new cyclic/live objects.
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when cyclic garbage is swept and live/immortal objects remain intact.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_heap_cycle_collector(heap: &mut RtHeap, interner: &mut SymbolInterner) -> RookResult<()> {
    let attr_sym = interner.intern("meta")?;
    let cls_sym = interner.intern("C")?;
    let (imm_id, imm_sexp) = heap.alloc_vec(VecData::Double(vec![RDouble::ONE]));
    heap.vec_slot_mut(imm_id)?.header.refcount = RefCountWord::IMMORTAL;

    // Construct a recursive closure <-> environment reference cycle!
    let cyc_env = heap.envs.alloc_env(Some(heap.envs.global_env));
    let (_, cyc_clos) = heap.alloc_closure(vec![], 99, cyc_env, vec![]);
    let fn_sym = interner.intern("rec_fn")?;
    heap.retain_sexp(cyc_clos);
    heap.envs.define(cyc_env, fn_sym, cyc_clos)?;
    heap.release_sexp(Sexp::environment(cyc_env));
    heap.release_sexp(cyc_clos);
    ensure(
        heap.envs.frame(cyc_env).is_ok(),
        "cycle keeps env alive before GC",
    )?;

    // Unreachable Seq, Promise, and S4Object so sweep_unmarked sweeps every arena!
    let _ = heap.alloc_seq(CompactSeqDesc::colon(1, 2)?);
    let _ = heap.promises.alloc(9, heap.envs.global_env);
    let _ = heap.alloc_s4(cls_sym, BTreeMap::new());

    // Live roots (duplicated to exercise mark.insert(id) == false!)
    let root_env = heap.envs.alloc_env(Some(heap.envs.global_env));
    heap.envs
        .define(root_env, attr_sym, Sexp::int(RInteger::ONE))?;
    let (_, root_seq) = heap.alloc_seq(CompactSeqDesc::colon(1, 2)?);
    let root_prom_un = heap.promises.alloc(3, heap.envs.global_env);
    let root_prom_ev = heap.promises.alloc(4, heap.envs.global_env);
    let _ = heap.promises.begin_force(root_prom_ev)?;
    heap.promises.complete_force(root_prom_ev, Sexp::NULL)?;
    let (_, root_clos) = heap.alloc_closure(vec![], 5, heap.envs.global_env, vec![]);
    let (_, live_s4_obj) = heap.alloc_s4(cls_sym, BTreeMap::new());
    let (_, root_list) = heap.alloc_vec(VecData::List(vec![Sexp::NULL]));
    let bad_sexp = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };

    let swept = heap.collect_cycles(&[
        Sexp::NULL,
        Sexp::int(RInteger::ONE),
        Sexp::environment(root_env),
        imm_sexp,
        root_seq,
        Sexp::promise(root_prom_un),
        Sexp::promise(root_prom_un),
        Sexp::promise(root_prom_ev),
        root_clos,
        root_clos,
        live_s4_obj,
        live_s4_obj,
        root_list,
        root_list,
        bad_sexp,
    ]);
    ensure(
        swept >= 5 && heap.envs.frame(cyc_env).is_err(),
        "cycle reclaimed by GC",
    )?;
    ensure(heap.vec_slot(imm_id).is_ok(), "immortal vector preserved")?;
    let oob_vid = VecId::from_zero_index(999).unwrap_or(VecId::MIN);
    ensure(
        heap.vec_slot(oob_vid).is_err()
            && heap.vec_slot_mut(oob_vid).is_err()
            && heap.ensure_unique_vec(oob_vid).is_err(),
        "oob vec methods",
    )?;
    ensure(
        heap.seq_slot(SeqId::from_zero_index(999).unwrap_or(SeqId::MIN))
            .is_err(),
        "oob seq",
    )
}

/// Tests `OnExitQueue` LIFO/FIFO/replace semantics and `ConditionStack` handlers & restarts.
///
/// # Returns
/// `Ok(())` when all condition signaling, muffling, restart, and `finally` unwinds succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_conditions_and_on_exit() -> RookResult<()> {
    let mut q = OnExitQueue::new();
    q.register(Some(10), false, true);
    q.register(Some(20), true, true); // FIFO -> [10, 20]
    q.register(Some(5), true, false); // LIFO -> [5, 10, 20]
    ensure(q.drain_for_exit() == vec![5, 10, 20], "LIFO + FIFO order")?;
    q.register(Some(99), false, true);
    q.register(None, false, true); // clear
    ensure(q.drain_for_exit().is_empty(), "on.exit() clear")?;

    let mut stack = ConditionStack::new();
    let r_tok = stack.push_restarts(vec![("use_val".to_owned(), 700)]);
    let _r_inner = stack.push_restarts(vec![("other_r".to_owned(), 701)]);
    let tc_outer = stack.push_try_catch(
        vec![HandlerSpec {
            class_name: "error".to_owned(),
            handler_tag: 100,
        }],
        Some(901),
    );
    let _tc_mid_no_finally = stack.push_try_catch(vec![], None);
    let _tc_inner = stack.push_try_catch(vec![], Some(902));
    stack.push_calling_handlers(vec![
        HandlerSpec {
            class_name: "condition".to_owned(),
            handler_tag: 200,
        },
        HandlerSpec {
            class_name: "unmatched_cls".to_owned(),
            handler_tag: 299,
        },
    ]);

    // Suppressors (including non-matching message past SuppressWarnings)
    stack.push_frame(ConditionFrame::SuppressWarnings);
    let _ = stack.resolve_signal(&RCondition::simple_message("pass_through_warn_sup"));
    stack.push_frame(ConditionFrame::SuppressMessages);
    let w_muf = stack.resolve_signal(&RCondition::simple_warning("w1"));
    ensure(
        matches!(w_muf, SignalResolution::Muffled { .. }),
        "warning muffled",
    )?;
    let m_muf = stack.resolve_signal(&RCondition::simple_message("m1"));
    ensure(
        matches!(m_muf, SignalResolution::Muffled { .. }),
        "message muffled",
    )?;
    let _ = stack.pop_frame();
    let _ = stack.pop_frame();

    // Non-fatal warning & message delivery
    let w_del = stack.resolve_signal(&RCondition::simple_warning("w2"));
    ensure(
        matches!(w_del, SignalResolution::DeliveredNonFatal { ref calling_handlers } if calling_handlers == &[200]),
        "warning delivered + calling handler",
    )?;
    let m_del = stack.resolve_signal(&RCondition::simple_message("m2"));
    ensure(
        matches!(m_del, SignalResolution::DeliveredNonFatal { .. }),
        "msg delivered",
    )?;
    ensure(
        stack.emitted_warnings.len() == 1 && stack.emitted_messages.len() == 2,
        "logged",
    )?;

    // Restart resolution across non-Restarts & non-matching Restarts frames
    let rt0 = stack.resolve_restart("use_val", Sexp::int(RInteger::ONE))?;
    ensure(
        rt0.frame_token == r_tok && rt0.handler_tag == 700,
        "restart resolved",
    )?;

    // Error matched by outer TryCatch; unwinding runs both inner & outer finally blocks!
    let err_res = stack.resolve_signal(&RCondition::simple_error("boom"));
    ensure(
        matches!(
            err_res,
            SignalResolution::UnwindToTryCatch {
                frame_token,
                handler_tag: 100,
                ..
            } if frame_token == tc_outer
        ),
        "matched outer tryCatch",
    )?;
    let finallies = stack.unwind_to_token(tc_outer);
    ensure(
        finallies == vec![902, 901],
        "both finally tags collected in order",
    )?;

    // Unwinding past inner Restarts to outer r_tok, then unwinding empty stack
    ensure(
        stack.resolve_restart("missing_r", Sexp::NULL).is_err(),
        "missing restart err",
    )?;
    let _ = stack.unwind_to_token(r_tok);
    let _ = stack.unwind_to_token(9999);

    // Uncaught error at empty stack
    let uncaught = stack.resolve_signal(&RCondition::simple_error("fatal"));
    ensure(
        matches!(uncaught, SignalResolution::UncaughtError { .. }),
        "uncaught error",
    )
}

/// Verifies `RtHeap` scratch `f64`/`u64` slab pooling and `trim_scratch_pools`.
#[test]
fn heap_scratch_slab_pooling_and_trim_cover_all_branches() -> RookResult<()> {
    let mut heap = RtHeap::new();
    let f_a = heap.checkout_scratch_f64(16);
    ensure(f_a.capacity() >= 16, "initial f64 checkout")?;
    heap.checkin_scratch_f64(f_a);
    let f_b = heap.checkout_scratch_f64(8);
    let f_c = heap.checkout_scratch_f64(64);
    heap.checkin_scratch_f64(f_b);
    let f_grown = heap.checkout_scratch_f64(128);
    ensure(
        f_grown.capacity() >= 128 && f_c.capacity() >= 64,
        "f64 reserve on reuse",
    )?;
    for _ in 0..10 {
        heap.checkin_scratch_f64(Vec::with_capacity(4));
    }
    ensure(heap.scratch_f64_pool.len() == 8, "f64 pool capped at 8")?;

    let u_a = heap.checkout_scratch_u64(16);
    heap.checkin_scratch_u64(u_a);
    let u_b = heap.checkout_scratch_u64(8);
    heap.checkin_scratch_u64(u_b);
    let u_grown = heap.checkout_scratch_u64(128);
    ensure(u_grown.capacity() >= 128, "u64 reserve on reuse")?;
    for _ in 0..10 {
        heap.checkin_scratch_u64(Vec::with_capacity(4));
    }
    ensure(heap.scratch_u64_pool.len() == 8, "u64 pool capped at 8")?;

    let (_, dead_s) = heap.alloc_vec(VecData::Double(vec![RDouble::ONE; 32]));
    let _ = heap.alloc_vec(VecData::Double(vec![RDouble::ONE; 4]));
    heap.release_sexp(dead_s);
    heap.trim_scratch_pools();
    ensure(
        heap.scratch_f64_pool.is_empty() && heap.scratch_u64_pool.is_empty(),
        "trim_scratch_pools cleared pools",
    )
}

/// Verifies `alloc_f64_kernel_buf_from_f64` (empty and populated) and `read_f64_kernel_buf`
/// (null pointer, untracked address, and tracked buffer).
///
/// # Returns
/// `Ok(())` when all kernel buffer allocation, read, and release checks succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn f64_kernel_buf_alloc_from_f64_and_read_cover_all_branches() -> RookResult<()> {
    use rook_rt::abi::{
        alloc_f64_kernel_buf_from_f64, read_f64_kernel_buf, rook_rt_release,
        take_f64_kernel_buf_to_rdouble,
    };

    ensure(
        read_f64_kernel_buf(core::ptr::null_mut()).is_none(),
        "null pointer rejected",
    )?;
    let bogus = core::ptr::without_provenance_mut::<u8>(0xDEAD_BEE0);
    ensure(
        read_f64_kernel_buf(bogus).is_none(),
        "untracked non-null pointer rejected",
    )?;

    let empty_ptr = alloc_f64_kernel_buf_from_f64(&[], true);
    ensure(
        read_f64_kernel_buf(empty_ptr) == Some(Vec::new()),
        "empty kernel buf reads back as empty Vec",
    )?;
    rook_rt_release(empty_ptr);
    ensure(
        read_f64_kernel_buf(empty_ptr).is_none(),
        "released buffer removed from table",
    )?;

    let vals = [1.5_f64, -2.25_f64, 8.0_f64];
    let pop_ptr = alloc_f64_kernel_buf_from_f64(&vals, true);
    ensure(
        read_f64_kernel_buf(pop_ptr) == Some(vals.to_vec()),
        "populated kernel buf reads exact f64 elements",
    )?;
    let taken = take_f64_kernel_buf_to_rdouble(pop_ptr);
    ensure(
        taken.is_some_and(|(v, no_na)| v.len() == 3 && no_na),
        "take_f64_kernel_buf_to_rdouble extracts elements",
    )
}
