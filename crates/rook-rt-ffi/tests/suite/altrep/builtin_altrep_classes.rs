// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage tests for `Sortedness` and the four built-in `AltRep` classes.

use rook_core::{RDouble, RInteger, RLogical};
use rook_error::{RookResult, ensure};
use rook_rt_core::abi::{RefCountWord, VecElemKind};
use rook_rt_core::heap::VecData;
use rook_rt_core::seq::CompactSeqDesc;
use rook_rt_ffi::{
    AltRepBacking, ArithSeqElemMode, CompactArithSeqAltRep, ConstantRepAltRep, ConstantRepScalar,
    DeferredCoerceAltRep, DeferredCoerceTarget, ReadOnlySliceViewAltRep, Sortedness,
    rdouble_to_rinteger_lossy, u64_to_f64_lossless_hi_lo,
};
use rook_rt_io::rds::RDS_WIRE_NA_REAL_BITS;
use std::rc::Rc;

/// Exercises `Sortedness`, `u64_to_f64_lossless_hi_lo`, and `rdouble_to_rinteger_lossy`.
#[test]
fn sortedness_and_numeric_conversion_helpers_cover_all_branches() -> RookResult<()> {
    for code in 0_u8..=6 {
        let s = Sortedness::from_u8(code);
        let expected_code = if code <= 5 { code } else { 0 };
        ensure(s.to_u8() == expected_code, "Sortedness round-trip")?;
        ensure(
            s.is_known_sorted() == matches!(code, 1..=4),
            "Sortedness::is_known_sorted",
        )?;
    }
    ensure(
        Sortedness::default() == Sortedness::Unknown
            && (u64_to_f64_lossless_hi_lo(3_000_000_000) - 3_000_000_000.0).abs() == 0.0,
        "Sortedness::default and u64_to_f64_lossless_hi_lo > 2^31",
    )?;
    ensure(
        rdouble_to_rinteger_lossy(RDouble::NA).is_na()
            && rdouble_to_rinteger_lossy(RDouble::NAN).is_na()
            && rdouble_to_rinteger_lossy(RDouble::POS_INF).is_na()
            && rdouble_to_rinteger_lossy(RDouble::NEG_INF).is_na()
            && rdouble_to_rinteger_lossy(RDouble::from_f64(3_000_000_000.0)).is_na()
            && rdouble_to_rinteger_lossy(RDouble::from_f64(-3_000_000_000.0)).is_na()
            && rdouble_to_rinteger_lossy(RDouble::ZERO) == RInteger::ZERO
            && rdouble_to_rinteger_lossy(RDouble::from_f64(0.4)) == RInteger::ZERO
            && rdouble_to_rinteger_lossy(RDouble::from_f64(42.9)).to_finite_i32() == Some(42)
            && rdouble_to_rinteger_lossy(RDouble::from_f64(-42.9)).to_finite_i32() == Some(-42),
        "rdouble_to_rinteger_lossy covers finite, special, and overflow branches",
    )
}

/// Exercises `CompactArithSeqAltRep` (including `AltRepBacking::is_empty`) across all branches.
#[test]
fn compact_arith_seq_altrep_covers_all_branches() -> RookResult<()> {
    let seq_inc = CompactSeqDesc::colon(10, 13)?;
    let arith_int = CompactArithSeqAltRep::new(seq_inc, ArithSeqElemMode::Int32);
    ensure(
        arith_int.len() == 4
            && !arith_int.is_empty()
            && arith_int.elem_kind() == VecElemKind::Int
            && arith_int.is_known_no_na()
            && arith_int.is_sorted() == Sortedness::Increasing
            && arith_int.get_f64(1)? == RDouble::from_f64(11.0)
            && arith_int.get_f64(9).is_err()
            && arith_int.get_i32(2)?.to_finite_i32() == Some(12)
            && arith_int.get_i32(9).is_err()
            && arith_int.get_str(0)? == Some("10".to_owned())
            && arith_int.get_str(9).is_err()
            && arith_int.fast_sum_f64(false).map(RDouble::to_f64) == Some(46.0)
            && arith_int.fast_min_max_f64().is_some(),
        "CompactArithSeqAltRep Int32 methods",
    )?;
    let mut rbuf = [RDouble::ZERO; 2];
    ensure(
        arith_int.extract_region_f64(99, &mut rbuf)? == 0
            && arith_int.extract_region_f64(0, &mut [])? == 0
            && arith_int.extract_region_f64(1, &mut rbuf)? == 2
            && rbuf == [RDouble::from_f64(11.0), RDouble::from_f64(12.0)]
            && matches!(arith_int.materialize()?, VecData::Int(v) if v.len() == 4),
        "CompactArithSeqAltRep extract_region_f64 & materialize",
    )?;
    let state_int = arith_int.serialize_state()?.unwrap_or_default();
    ensure(
        CompactArithSeqAltRep::deserialize_state(&state_int)? == arith_int,
        "CompactArithSeqAltRep Int32 round-trip",
    )
}

/// Exercises `CompactArithSeqAltRep` `Float64`, empty, `> i32` fallback, oversized, and corrupt states.
#[test]
fn compact_arith_seq_float64_empty_and_error_branches_cover_all() -> RookResult<()> {
    let arith_dbl =
        CompactArithSeqAltRep::new(CompactSeqDesc::colon(5, 1)?, ArithSeqElemMode::Float64);
    let arith_empty = CompactArithSeqAltRep::new(
        CompactSeqDesc {
            start: 1,
            step: -1,
            len: 0,
            refcount: RefCountWord::UNIQUE,
        },
        ArithSeqElemMode::Float64,
    );
    let arith_huge_start = CompactArithSeqAltRep::new(
        CompactSeqDesc {
            start: 3_000_000_000,
            step: 1,
            len: 2,
            refcount: RefCountWord::UNIQUE,
        },
        ArithSeqElemMode::Int32,
    );
    let arith_unmat = CompactArithSeqAltRep::new(
        CompactSeqDesc {
            start: 1,
            step: 1,
            len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
            refcount: RefCountWord::UNIQUE,
        },
        ArithSeqElemMode::Float64,
    );
    ensure(
        arith_dbl.elem_kind() == VecElemKind::Double
            && arith_dbl.is_sorted() == Sortedness::Decreasing
            && matches!(arith_dbl.materialize()?, VecData::Double(v) if v.len() == 5)
            && arith_empty.is_empty()
            && arith_empty.is_sorted() == Sortedness::Increasing
            && arith_empty.fast_min_max_f64().is_none()
            && arith_huge_start.get_i32(0)?.is_na()
            && matches!(arith_huge_start.materialize()?, VecData::Double(v) if v.len() == 2)
            && arith_unmat.materialize().is_err(),
        "CompactArithSeqAltRep Float64, empty, >i32 fallback, and oversized error",
    )?;
    let mut state_dbl = arith_dbl.serialize_state()?.unwrap_or_default();
    ensure(
        CompactArithSeqAltRep::deserialize_state(&state_dbl)? == arith_dbl,
        "CompactArithSeqAltRep Float64 round-trip",
    )?;
    if let Some(first) = state_dbl.first_mut() {
        *first = 9;
    }
    ensure(
        CompactArithSeqAltRep::deserialize_state(&[0; 5]).is_err()
            && CompactArithSeqAltRep::deserialize_state(&state_dbl).is_err(),
        "CompactArithSeqAltRep corrupt state errors",
    )
}

/// Exercises `ConstantRepAltRep` across all scalar types, `NA`/`NaN`/`Inf`, and serialization.
#[test]
fn constant_rep_altrep_covers_all_branches() -> RookResult<()> {
    let mut rbuf = [RDouble::ZERO; 2];
    let scalars = [
        ConstantRepScalar::Logical(RLogical::False),
        ConstantRepScalar::Logical(RLogical::True),
        ConstantRepScalar::Logical(RLogical::Na),
        ConstantRepScalar::Int(RInteger::ONE),
        ConstantRepScalar::Int(RInteger::NA),
        ConstantRepScalar::Double(RDouble::from_f64(2.5)),
        ConstantRepScalar::Double(RDouble::NA),
        ConstantRepScalar::Double(RDouble::NAN),
        ConstantRepScalar::Double(RDouble::POS_INF),
        ConstantRepScalar::Double(RDouble::NEG_INF),
        ConstantRepScalar::Character(None),
        ConstantRepScalar::Character(Some("hello".to_owned())),
    ];
    for sc in &scalars {
        let rep = ConstantRepAltRep::new(sc.clone(), 3);
        ensure(
            rep.len() == 3
                && !rep.is_empty()
                && rep.elem_kind() == sc.elem_kind()
                && rep.is_known_no_na() != sc.is_na_or_nan()
                && rep.is_sorted() == Sortedness::Increasing,
            "ConstantRepAltRep metadata",
        )?;
        let _ = rep.get_str(0)?;
        ensure(
            rep.get_str(9).is_err() && rep.get_f64(9).is_err() && rep.get_i32(9).is_err(),
            "ConstantRepAltRep OOB errors",
        )?;
        if matches!(sc, ConstantRepScalar::Character(_)) {
            ensure(
                rep.get_f64(0).is_err()
                    && rep.get_i32(0).is_err()
                    && rep.fast_sum_f64(false).is_none()
                    && rep.fast_min_max_f64().is_none()
                    && rep.extract_region_f64(0, &mut rbuf).is_err(),
                "character ConstantRepAltRep rejects numeric projections",
            )?;
        } else {
            let _ = rep.get_f64(0)?;
            let _ = rep.get_i32(0)?;
            let _ = rep.fast_sum_f64(false);
            let _ = rep.fast_sum_f64(true);
            let _ = rep.fast_min_max_f64();
            ensure(
                rep.extract_region_f64(9, &mut rbuf)? == 0
                    && rep.extract_region_f64(0, &mut [])? == 0
                    && rep.extract_region_f64(1, &mut rbuf)? == 2,
                "numeric ConstantRepAltRep extract_region_f64",
            )?;
        }
        let _ = rep.materialize()?;
        let _ = rep.materialize_strings()?;
        let enc = rep.serialize_state()?.unwrap_or_default();
        ensure(
            ConstantRepAltRep::deserialize_state(&enc)? == rep,
            "ConstantRepAltRep serialize/deserialize round-trip",
        )?;
    }
    Ok(())
}

/// Exercises `ConstantRepAltRep` zero-length, oversized materialization, and corrupt state errors.
#[test]
fn constant_rep_empty_oversized_and_corrupt_states_cover_all() -> RookResult<()> {
    let rep_zero_na = ConstantRepAltRep::new(ConstantRepScalar::Double(RDouble::NA), 0);
    let rep_huge = ConstantRepAltRep::new(
        ConstantRepScalar::Int(RInteger::ONE),
        CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
    );
    ensure(
        rep_zero_na.is_empty()
            && rep_zero_na.is_known_no_na()
            && rep_zero_na.fast_sum_f64(false) == Some(RDouble::ZERO)
            && rep_zero_na.fast_min_max_f64().is_none()
            && rep_huge.materialize().is_err()
            && rep_huge.materialize_strings().is_err(),
        "ConstantRepAltRep zero-count and oversized materialization branches",
    )?;
    ensure(
        ConstantRepAltRep::deserialize_state(&[0; 3]).is_err()
            && ConstantRepAltRep::deserialize_state(&[0; 9]).is_err()
            && ConstantRepAltRep::deserialize_state(&[1, 0, 0, 0, 0, 0, 0, 0, 0, 7]).is_err()
            && ConstantRepAltRep::deserialize_state(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 7, 8]).is_err()
            && ConstantRepAltRep::deserialize_state(&[4, 1, 0, 0, 0, 0, 0, 0, 0, 0xff]).is_err()
            && ConstantRepAltRep::deserialize_state(&[99, 0, 0, 0, 0, 0, 0, 0, 0]).is_err(),
        "ConstantRepAltRep corrupt state errors",
    )
}

/// Exercises `DeferredCoerceAltRep` over `ArithSeq` sources (`ToDouble` and `ToCharacter`).
#[test]
fn deferred_coerce_arith_seq_covers_all_branches() -> RookResult<()> {
    let mut rbuf = [RDouble::ZERO; 2];
    let seq_asc = CompactSeqDesc::colon(1, 3)?;
    let seq_desc = CompactSeqDesc::colon(3, 1)?;
    let seq_zero = CompactSeqDesc {
        start: 1,
        step: -1,
        len: 0,
        refcount: RefCountWord::UNIQUE,
    };
    let seq_big_start = CompactSeqDesc {
        start: 3_000_000_000,
        step: 1,
        len: 2,
        refcount: RefCountWord::UNIQUE,
    };
    let seq_unmat = CompactSeqDesc {
        start: 1,
        step: 1,
        len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
        refcount: RefCountWord::UNIQUE,
    };

    let coerce_seq_dbl = DeferredCoerceAltRep::from_seq(seq_asc, DeferredCoerceTarget::ToDouble);
    let coerce_seq_desc = DeferredCoerceAltRep::from_seq(seq_desc, DeferredCoerceTarget::ToDouble);
    let coerce_seq_empty = DeferredCoerceAltRep::from_seq(seq_zero, DeferredCoerceTarget::ToDouble);
    let coerce_seq_chr =
        DeferredCoerceAltRep::from_seq(seq_big_start, DeferredCoerceTarget::ToCharacter);
    let coerce_unmat = DeferredCoerceAltRep::from_seq(seq_unmat, DeferredCoerceTarget::ToCharacter);

    ensure(
        coerce_seq_dbl.len() == 3
            && coerce_seq_dbl.elem_kind() == VecElemKind::Double
            && coerce_seq_dbl.is_known_no_na()
            && coerce_seq_dbl.is_sorted() == Sortedness::Increasing
            && coerce_seq_desc.is_sorted() == Sortedness::Decreasing
            && coerce_seq_empty.is_sorted() == Sortedness::Increasing
            && coerce_seq_empty.fast_min_max_f64().is_none()
            && coerce_seq_dbl.get_f64(1)? == RDouble::from_f64(2.0)
            && coerce_seq_dbl.get_f64(9).is_err()
            && coerce_seq_dbl.get_i32(0)?.to_finite_i32() == Some(1)
            && coerce_seq_dbl.get_i32(9).is_err()
            && coerce_seq_dbl.get_str(2)? == Some("3".to_owned())
            && coerce_seq_dbl.get_str(9).is_err()
            && coerce_seq_dbl.fast_sum_f64(false).map(RDouble::to_f64) == Some(6.0)
            && coerce_seq_dbl.fast_min_max_f64().is_some()
            && coerce_seq_dbl.extract_region_f64(9, &mut rbuf)? == 0
            && coerce_seq_dbl.extract_region_f64(0, &mut [])? == 0
            && coerce_seq_dbl.extract_region_f64(1, &mut rbuf)? == 2
            && matches!(coerce_seq_dbl.materialize()?, VecData::Double(v) if v.len() == 3),
        "DeferredCoerceAltRep ArithSeq ToDouble",
    )?;
    ensure(
        coerce_seq_chr.elem_kind() == VecElemKind::Character
            && coerce_seq_chr.is_sorted() == Sortedness::Unknown
            && coerce_seq_chr.get_f64(0).is_err()
            && coerce_seq_chr.get_i32(0)?.is_na()
            && coerce_seq_chr.fast_sum_f64(false).is_none()
            && coerce_seq_chr.fast_min_max_f64().is_none()
            && coerce_seq_chr.extract_region_f64(0, &mut rbuf).is_err()
            && coerce_seq_chr.materialize_strings()?.len() == 2
            && coerce_unmat.materialize().is_err()
            && coerce_unmat.materialize_strings().is_err(),
        "DeferredCoerceAltRep ArithSeq ToCharacter & oversized errors",
    )?;

    for item in [&coerce_seq_dbl, &coerce_seq_chr] {
        let enc = item.serialize_state()?.unwrap_or_default();
        ensure(
            &DeferredCoerceAltRep::deserialize_state(&enc)? == item,
            "DeferredCoerceAltRep seq round-trip",
        )?;
    }
    Ok(())
}

/// Exercises `DeferredCoerceAltRep` over `IntBuffer` sources and corrupt serialization states.
#[test]
fn deferred_coerce_int_buffer_and_serde_cover_all_branches() -> RookResult<()> {
    let ib_clean: Rc<[RInteger]> = Rc::from(vec![
        RInteger::from_finite_i32(4).unwrap_or(RInteger::ZERO),
        RInteger::from_finite_i32(2).unwrap_or(RInteger::ZERO),
    ]);
    let ib_na: Rc<[RInteger]> = Rc::from(vec![RInteger::ONE, RInteger::NA]);
    let ib_empty: Rc<[RInteger]> = Rc::from(Vec::new());

    let coerce_buf_dbl =
        DeferredCoerceAltRep::from_int_buffer(ib_clean, DeferredCoerceTarget::ToDouble);
    let coerce_buf_na_dbl =
        DeferredCoerceAltRep::from_int_buffer(ib_na.clone(), DeferredCoerceTarget::ToDouble);
    let coerce_buf_na_chr =
        DeferredCoerceAltRep::from_int_buffer(ib_na, DeferredCoerceTarget::ToCharacter);
    let coerce_buf_empty =
        DeferredCoerceAltRep::from_int_buffer(ib_empty, DeferredCoerceTarget::ToDouble);

    ensure(
        coerce_buf_dbl.len() == 2
            && coerce_buf_dbl.is_known_no_na()
            && coerce_buf_dbl.is_sorted() == Sortedness::Unknown
            && coerce_buf_dbl.get_f64(0)? == RDouble::from_f64(4.0)
            && coerce_buf_dbl.get_i32(1)?.to_finite_i32() == Some(2)
            && coerce_buf_dbl.fast_sum_f64(false).map(RDouble::to_f64) == Some(6.0)
            && coerce_buf_dbl.fast_min_max_f64()
                == Some((RDouble::from_i32_exact(2), RDouble::from_i32_exact(4)))
            && !coerce_buf_na_dbl.is_known_no_na()
            && coerce_buf_na_dbl
                .fast_sum_f64(false)
                .is_some_and(RDouble::is_na_real)
            && coerce_buf_na_dbl.fast_sum_f64(true).map(RDouble::to_f64) == Some(1.0)
            && coerce_buf_na_dbl.fast_min_max_f64().is_none()
            && coerce_buf_empty.fast_min_max_f64().is_none()
            && coerce_buf_na_chr.get_str(0)? == Some("1".to_owned())
            && coerce_buf_na_chr.get_str(1)?.is_none()
            && matches!(coerce_buf_na_chr.materialize()?, VecData::Character(v) if v.len() == 2)
            && coerce_buf_na_chr.materialize_strings()? == vec![Some("1".to_owned()), None],
        "DeferredCoerceAltRep IntBuffer with/without NA",
    )?;

    for item in [&coerce_buf_dbl, &coerce_buf_na_chr] {
        let enc = item.serialize_state()?.unwrap_or_default();
        ensure(
            &DeferredCoerceAltRep::deserialize_state(&enc)? == item,
            "DeferredCoerceAltRep int buffer round-trip",
        )?;
    }
    ensure(
        DeferredCoerceAltRep::deserialize_state(&[0]).is_err()
            && DeferredCoerceAltRep::deserialize_state(&[9, 0]).is_err()
            && DeferredCoerceAltRep::deserialize_state(&[0, 0, 1, 2]).is_err()
            && DeferredCoerceAltRep::deserialize_state(&[0, 1, 1, 2, 3]).is_err()
            && DeferredCoerceAltRep::deserialize_state(&[0, 9]).is_err(),
        "DeferredCoerceAltRep corrupt state errors",
    )
}

/// Exercises `ReadOnlySliceViewAltRep` `F64Slice` methods and `NA`/`NaN`/empty reductions.
#[test]
fn readonly_slice_view_f64_and_reductions_cover_all_branches() -> RookResult<()> {
    let mut rbuf = [RDouble::ZERO; 2];
    let view_f64_clean = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
        RDouble::from_f64(3.0),
        RDouble::from_f64(1.5),
    ]));
    let view_f64_missing = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
        RDouble::from_f64(2.0),
        RDouble::NA,
    ]));
    let view_f64_quiet_nan = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
        RDouble::from_f64(2.0),
        RDouble::NAN,
    ]));
    let view_f64_empty = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(Vec::new()));

    ensure(
        view_f64_clean
            .as_direct_f64_slice()
            .is_some_and(|s| s.len() == 2)
            && view_f64_clean.as_direct_i32_slice().is_none()
            && view_f64_clean.len() == 2
            && view_f64_clean.elem_kind() == VecElemKind::Double
            && view_f64_clean.is_known_no_na()
            && view_f64_clean.is_sorted() == Sortedness::Unknown
            && view_f64_clean.get_f64(0)? == RDouble::from_f64(3.0)
            && view_f64_clean.get_f64(9).is_err()
            && view_f64_clean.get_i32(0)?.to_finite_i32() == Some(3)
            && view_f64_clean.get_i32(9).is_err()
            && view_f64_clean.get_str(0)? == Some("3".to_owned())
            && view_f64_clean.get_str(9).is_err()
            && view_f64_clean.fast_sum_f64(false).map(RDouble::to_f64) == Some(4.5)
            && view_f64_clean.fast_min_max_f64()
                == Some((RDouble::from_f64(1.5), RDouble::from_f64(3.0)))
            && view_f64_clean.extract_region_f64(9, &mut rbuf)? == 0
            && view_f64_clean.extract_region_f64(0, &mut [])? == 0
            && view_f64_clean.extract_region_f64(0, &mut rbuf)? == 2
            && matches!(view_f64_clean.materialize()?, VecData::Double(v) if v.len() == 2),
        "ReadOnlySliceViewAltRep F64Slice NO_NA methods",
    )?;
    ensure(
        !view_f64_missing.is_known_no_na()
            && view_f64_missing.get_str(1)?.is_none()
            && view_f64_missing
                .fast_sum_f64(false)
                .is_some_and(RDouble::is_na_real)
            && view_f64_missing.fast_sum_f64(true).map(RDouble::to_f64) == Some(2.0)
            && view_f64_missing.fast_min_max_f64().is_none()
            && view_f64_quiet_nan
                .fast_sum_f64(false)
                .is_some_and(RDouble::is_nan_not_na)
            && view_f64_quiet_nan.fast_sum_f64(true).map(RDouble::to_f64) == Some(2.0)
            && view_f64_empty.fast_min_max_f64().is_none(),
        "ReadOnlySliceViewAltRep NA/NaN/empty reductions",
    )
}

/// Exercises `ReadOnlySliceViewAltRep` `I32Slice`, `MmapLeF64Bytes`, and state serialization.
#[test]
fn readonly_slice_view_i32_mmap_and_serde_cover_all_branches() -> RookResult<()> {
    ensure(
        ReadOnlySliceViewAltRep::from_le_f64_bytes(Rc::from(vec![1_u8, 2, 3])).is_err(),
        "non-multiple-of-8 MmapLeF64Bytes rejected",
    )?;
    let view_f64_clean = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
        RDouble::from_f64(3.0),
        RDouble::from_f64(1.5),
    ]));
    let view_i32_pair = ReadOnlySliceViewAltRep::from_i32_slice(Rc::from(vec![
        RInteger::from_finite_i32(7).unwrap_or(RInteger::ZERO),
        RInteger::NA,
    ]));
    let mut mmap_raw = Vec::with_capacity(16);
    mmap_raw.extend_from_slice(&4.25_f64.to_bits().to_le_bytes());
    mmap_raw.extend_from_slice(&RDS_WIRE_NA_REAL_BITS.to_le_bytes());
    let view_mmap_bytes = ReadOnlySliceViewAltRep::from_le_f64_bytes(Rc::from(mmap_raw))?;

    ensure(
        view_i32_pair
            .as_direct_i32_slice()
            .is_some_and(|s| s.len() == 2)
            && view_i32_pair.as_direct_f64_slice().is_none()
            && view_mmap_bytes.as_direct_f64_slice().is_none()
            && view_mmap_bytes.as_direct_i32_slice().is_none(),
        "ReadOnlySliceViewAltRep direct zero-copy slice extractors",
    )?;
    ensure(
        view_i32_pair.len() == 2
            && view_i32_pair.elem_kind() == VecElemKind::Int
            && !view_i32_pair.is_known_no_na()
            && view_i32_pair.get_f64(0)? == RDouble::from_f64(7.0)
            && view_i32_pair.get_i32(0)?.to_finite_i32() == Some(7)
            && view_i32_pair.get_str(0)? == Some("7".to_owned())
            && view_i32_pair.get_str(1)?.is_none()
            && matches!(view_i32_pair.materialize()?, VecData::Int(v) if v.len() == 2),
        "ReadOnlySliceViewAltRep I32Slice methods",
    )?;
    ensure(
        view_mmap_bytes.len() == 2
            && view_mmap_bytes.elem_kind() == VecElemKind::Double
            && !view_mmap_bytes.is_known_no_na()
            && view_mmap_bytes.get_f64(0)? == RDouble::from_f64(4.25)
            && view_mmap_bytes.get_f64(1)?.is_na_real()
            && view_mmap_bytes.get_i32(0)?.to_finite_i32() == Some(4)
            && view_mmap_bytes.get_i32(1)?.is_na()
            && matches!(view_mmap_bytes.materialize()?, VecData::Double(v) if v.len() == 2),
        "ReadOnlySliceViewAltRep MmapLeF64Bytes methods",
    )?;

    for sv in [&view_f64_clean, &view_i32_pair, &view_mmap_bytes] {
        let enc = sv.serialize_state()?.unwrap_or_default();
        ensure(
            &ReadOnlySliceViewAltRep::deserialize_state(&enc)? == sv,
            "ReadOnlySliceViewAltRep round-trip",
        )?;
    }
    ensure(
        ReadOnlySliceViewAltRep::deserialize_state(&[]).is_err()
            && ReadOnlySliceViewAltRep::deserialize_state(&[0, 1, 2, 3]).is_err()
            && ReadOnlySliceViewAltRep::deserialize_state(&[1, 1, 2]).is_err()
            && ReadOnlySliceViewAltRep::deserialize_state(&[2, 1, 2, 3]).is_err()
            && ReadOnlySliceViewAltRep::deserialize_state(&[9]).is_err(),
        "ReadOnlySliceViewAltRep corrupt state errors",
    )
}
