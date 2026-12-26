// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit tests for `rook_rt_text::radix` and `rook_rt_text::hash_index`.

use rook_core::{RDouble, RInteger, RLogical};
use rook_error::{RookResult, ensure};
use rook_rt_core::abi::RefCountWord;
use rook_rt_core::seq::CompactSeqDesc;
use rook_rt_text::hash_index::{
    ByteKeyGroupTable, DenseIntMatchLut, DoubleFirstPosTable, IntFirstPosTable,
    IntervalSearchFlags, StringFirstPosTable, chr_any_duplicated, chr_duplicated,
    dbl_any_duplicated, dbl_duplicated, find_interval_f64, in_int_compact_seq, in_int_slice,
    int_any_duplicated, int_duplicated, match_int_in_compact_seq, match_int_slice, tabulate_int,
    validate_non_decreasing_no_na,
};
use rook_rt_text::{
    NaPlacement, NaSortPolicy, SortDirection, SortOrder, encode_f64_radix_key,
    encode_i32_radix_key, radix_order_f64, radix_order_i32, radix_sort_f64, radix_sort_i32,
};

/// Helper constructing a finite [`RInteger`] from `v`.
///
/// # Arguments
/// * `v` - Finite `i32` (`!= i32::MIN`).
///
/// # Returns
/// [`RInteger`].
fn ri(v: i32) -> RInteger {
    RInteger::from_finite_i32(v).unwrap_or(RInteger::NA)
}

/// Verifies `SortDirection`/`SortOrder`, `NaSortPolicy`/`NaPlacement`, key encoders, and `i32` radix sort.
///
/// # Returns
/// `Ok(())` when all integer sorting and ordering invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn radix_sort_and_order_i32_cover_all_tiers_directions_and_na_policies() -> RookResult<()> {
    ensure(
        SortDirection::from_decreasing(false) == SortDirection::Ascending
            && SortDirection::from_decreasing(true) == SortDirection::Descending
            && SortOrder::from_decreasing(false) == SortOrder::Ascending
            && SortOrder::from_decreasing(true) == SortOrder::Descending
            && NaPlacement::from_na_last(None) == NaPlacement::Omit,
        "SortDirection / SortOrder / NaPlacement mapping",
    )?;
    ensure(
        NaSortPolicy::from_na_last(None) == NaSortPolicy::Omit
            && NaSortPolicy::from_na_last(Some(true)) == NaSortPolicy::Last
            && NaSortPolicy::from_na_last(Some(false)) == NaSortPolicy::First,
        "NaSortPolicy mapping",
    )?;
    ensure(
        encode_i32_radix_key(-2_147_483_647) < encode_i32_radix_key(-1)
            && encode_i32_radix_key(-1) < encode_i32_radix_key(0)
            && encode_i32_radix_key(0) < encode_i32_radix_key(2_147_483_647),
        "encode_i32_radix_key monotonic",
    )?;
    ensure(
        encode_f64_radix_key(f64::NEG_INFINITY) < encode_f64_radix_key(-1.5)
            && encode_f64_radix_key(-1.5) < encode_f64_radix_key(-0.0)
            && encode_f64_radix_key(-0.0) == encode_f64_radix_key(0.0)
            && encode_f64_radix_key(0.0) < encode_f64_radix_key(1.5)
            && encode_f64_radix_key(1.5) < encode_f64_radix_key(f64::INFINITY),
        "encode_f64_radix_key monotonic with signed-zero canonicalization",
    )?;

    verify_radix_i32_small_and_large_tiers()
}

/// Exercises `radix_sort_i32` and `radix_order_i32` across empty, pre-sorted, small, and `> 64` slices.
///
/// # Returns
/// `Ok(())` when all `i32` LSD radix tiers pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_radix_i32_small_and_large_tiers() -> RookResult<()> {
    ensure(
        radix_sort_i32(&[], SortDirection::Ascending, NaSortPolicy::Omit).is_empty()
            && radix_order_i32(&[ri(7)], SortDirection::Ascending, NaSortPolicy::Last)
                == vec![ri(1)]
            && radix_sort_i32(
                &[ri(1), ri(2), ri(2), ri(5)],
                SortDirection::Ascending,
                NaSortPolicy::Omit,
            ) == vec![ri(1), ri(2), ri(2), ri(5)]
            && radix_sort_i32(
                &[ri(9), ri(5), ri(2), ri(-3)],
                SortDirection::Ascending,
                NaSortPolicy::Omit,
            ) == vec![ri(-3), ri(2), ri(5), ri(9)],
        "empty / len-1 / monotonic i32 pre-scans",
    )?;
    let small_i = [ri(4), RInteger::NA, ri(1), ri(4), RInteger::NA, ri(-2)];
    ensure(
        radix_sort_i32(&small_i, SortDirection::Ascending, NaSortPolicy::Omit)
            == vec![ri(-2), ri(1), ri(4), ri(4)]
            && radix_sort_i32(&small_i, SortDirection::Descending, NaSortPolicy::First)
                == vec![RInteger::NA, RInteger::NA, ri(4), ri(4), ri(1), ri(-2)]
            && radix_sort_i32(&small_i, SortDirection::Ascending, NaSortPolicy::Last)
                == vec![ri(-2), ri(1), ri(4), ri(4), RInteger::NA, RInteger::NA],
        "small i32 sort Omit / First / Last",
    )?;
    ensure(
        radix_order_i32(&small_i, SortDirection::Ascending, NaSortPolicy::Omit)
            == vec![ri(6), ri(3), ri(1), ri(4)]
            && radix_order_i32(&small_i, SortDirection::Descending, NaSortPolicy::First)
                == vec![ri(2), ri(5), ri(1), ri(4), ri(3), ri(6)]
            && radix_order_i32(&small_i, SortDirection::Ascending, NaSortPolicy::Last)
                == vec![ri(6), ri(3), ri(1), ri(4), ri(2), ri(5)],
        "small i32 order stability",
    )?;

    let mut narrow_i = Vec::with_capacity(150);
    let mut wide_i = Vec::with_capacity(150);
    for k in 0_i32..150_i32 {
        narrow_i.push(ri(k.wrapping_mul(37).rem_euclid(100)));
        let signed = if k % 2 == 0 {
            k.wrapping_mul(10_000_003)
        } else {
            k.wrapping_mul(10_000_003).wrapping_neg()
        };
        wide_i.push(ri(signed));
    }
    let sorted_narrow = radix_sort_i32(&narrow_i, SortDirection::Ascending, NaSortPolicy::Omit);
    let sorted_wide = radix_sort_i32(&wide_i, SortDirection::Ascending, NaSortPolicy::Omit);
    ensure(
        sorted_narrow
            .iter()
            .zip(sorted_narrow.iter().skip(1))
            .all(|(a, b)| a.raw_abi() <= b.raw_abi())
            && sorted_wide
                .iter()
                .zip(sorted_wide.iter().skip(1))
                .all(|(a, b)| a.raw_abi() <= b.raw_abi()),
        "large LSD radix_sort_i32 sorted both narrow and full-width slices",
    )
}

/// Verifies `radix_sort_f64` and `radix_order_f64` across signed zeros, `NA_real_`/`NaN`, and 8-pass LSD.
///
/// # Returns
/// `Ok(())` when all IEEE-754 `f64` radix sorting and ordering invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn radix_sort_and_order_f64_cover_signed_zero_nan_payloads_and_lsd_passes() -> RookResult<()> {
    ensure(
        radix_sort_f64(&[], SortDirection::Ascending, NaSortPolicy::Omit).is_empty()
            && radix_sort_f64(
                &[RDouble::from_f64(1.0), RDouble::from_f64(2.0)],
                SortDirection::Ascending,
                NaSortPolicy::Omit,
            )
            .len()
                == 2
            && radix_sort_f64(
                &[
                    RDouble::from_f64(9.0),
                    RDouble::from_f64(3.0),
                    RDouble::from_f64(-1.0),
                ],
                SortDirection::Ascending,
                NaSortPolicy::Omit,
            ) == vec![
                RDouble::from_f64(-1.0),
                RDouble::from_f64(3.0),
                RDouble::from_f64(9.0),
            ],
        "empty / sorted / reversed f64 pre-scans",
    )?;

    let small_f = [
        RDouble::from_f64(-0.0),
        RDouble::NA,
        RDouble::from_f64(0.0),
        RDouble::NAN,
        RDouble::from_f64(-2.5),
    ];
    ensure(
        radix_order_f64(&small_f, SortDirection::Ascending, NaSortPolicy::Omit)
            == vec![ri(5), ri(1), ri(3)]
            && radix_order_f64(&small_f, SortDirection::Descending, NaSortPolicy::First)
                == vec![ri(2), ri(4), ri(1), ri(3), ri(5)]
            && radix_order_f64(&small_f, SortDirection::Ascending, NaSortPolicy::Last)
                == vec![ri(5), ri(1), ri(3), ri(2), ri(4)],
        "f64 order Omit / First / Last preserves -0.0 before +0.0",
    )?;
    let sf_first = radix_sort_f64(&small_f, SortDirection::Descending, NaSortPolicy::First);
    let sf_last = radix_sort_f64(&small_f, SortDirection::Ascending, NaSortPolicy::Last);
    ensure(
        sf_first.first().is_some_and(|d| d.is_na_real())
            && sf_first.get(1).is_some_and(|d| d.is_nan_not_na())
            && sf_last.get(3).is_some_and(|d| d.is_na_real())
            && sf_last.get(4).is_some_and(|d| d.is_nan_not_na()),
        "radix_sort_f64 preserves NA_real_ vs NaN payload order",
    )?;

    let mut large_f = Vec::with_capacity(160);
    let mut large_f_pos = Vec::with_capacity(80);
    for k in 0_i32..160_i32 {
        let base = f64::from((k.wrapping_mul(73)).rem_euclid(157)) * 0.125;
        large_f.push(RDouble::from_f64(if k % 3 == 0 { -base } else { base }));
        if k < 80 {
            large_f_pos.push(RDouble::from_f64(f64::mul_add(
                f64::from((k.wrapping_mul(19)).rem_euclid(64)),
                0.015_625,
                1.0,
            )));
        }
    }
    let sorted_f = radix_sort_f64(&large_f, SortDirection::Ascending, NaSortPolicy::Omit);
    let sorted_f_pos = radix_sort_f64(&large_f_pos, SortDirection::Ascending, NaSortPolicy::Omit);
    ensure(
        sorted_f
            .iter()
            .zip(sorted_f.iter().skip(1))
            .all(|(a, b)| a.to_f64() <= b.to_f64())
            && sorted_f_pos
                .iter()
                .zip(sorted_f_pos.iter().skip(1))
                .all(|(a, b)| a.to_f64() <= b.to_f64()),
        "large 8-pass LSD radix_sort_f64 ascending",
    )
}

/// Verifies `CompactSeq` `O(1)` match, `DenseIntMatchLut`, and `IntFirstPosTable` operations.
///
/// # Returns
/// `Ok(())` when all integer LUT and hash-table invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn compact_seq_dense_int_luts_and_int_hash_tables_cover_all_branches() -> RookResult<()> {
    let empty_seq = CompactSeqDesc {
        start: 1,
        step: 1,
        len: 0,
        refcount: RefCountWord::UNIQUE,
    };
    let probes_q = [ri(0), ri(3), ri(10), ri(-5), RInteger::NA];
    ensure(
        match_int_in_compact_seq(&probes_q, empty_seq, ri(-1)) == vec![ri(-1); 5]
            && in_int_compact_seq(&probes_q, empty_seq) == vec![RLogical::False; 5],
        "empty CompactSeq match/%in%",
    )?;

    let unit_seq = CompactSeqDesc::colon(0, 5)?;
    ensure(
        match_int_in_compact_seq(&probes_q, unit_seq, RInteger::NA)
            == vec![ri(1), ri(4), RInteger::NA, RInteger::NA, RInteger::NA]
            && in_int_compact_seq(&probes_q, unit_seq)
                == vec![
                    RLogical::True,
                    RLogical::True,
                    RLogical::False,
                    RLogical::False,
                    RLogical::False,
                ],
        "step=1 CompactSeq match/%in%",
    )?;

    let desc_step_seq = CompactSeqDesc::seq_int(10, 2, -4)?;
    let step_q = [ri(10), ri(6), ri(5), ri(14), ri(-2), RInteger::NA];
    ensure(
        match_int_in_compact_seq(&step_q, desc_step_seq, RInteger::ZERO)
            == vec![ri(1), ri(2), ri(0), ri(0), ri(0), ri(0)]
            && in_int_compact_seq(&step_q, desc_step_seq)
                == vec![
                    RLogical::True,
                    RLogical::True,
                    RLogical::False,
                    RLogical::False,
                    RLogical::False,
                    RLogical::False,
                ],
        "strided negative-step CompactSeq match/%in%",
    )?;

    let extreme_seq = CompactSeqDesc {
        start: i64::MAX,
        step: 2,
        len: 1,
        refcount: RefCountWord::UNIQUE,
    };
    let zero_step_seq = CompactSeqDesc {
        start: 0,
        step: 0,
        len: 1,
        refcount: RefCountWord::UNIQUE,
    };
    ensure(
        in_int_compact_seq(&[ri(-5)], extreme_seq) == vec![RLogical::False]
            && in_int_compact_seq(&[ri(5)], zero_step_seq) == vec![RLogical::False],
        "CompactSeq arithmetic overflow & zero-step guards",
    )?;

    verify_dense_lut_and_int_first_pos_table()
}

/// Exercises `DenseIntMatchLut` and `IntFirstPosTable` across empty, all-`NA`, dense, and sparse inputs.
///
/// # Returns
/// `Ok(())` when all dense LUT and sparse integer hash-table checks pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_dense_lut_and_int_first_pos_table() -> RookResult<()> {
    let lut_empty =
        DenseIntMatchLut::try_build(&[]).ok_or_else(|| rook_error::RookError::Runtime {
            message: "empty lut".to_owned(),
            span: None,
        })?;
    ensure(
        lut_empty.lookup(ri(1), ri(-1)) == ri(-1)
            && lut_empty.lookup(RInteger::NA, ri(-1)) == ri(-1)
            && !lut_empty.contains(ri(1))
            && !lut_empty.contains(RInteger::NA),
        "empty DenseIntMatchLut",
    )?;
    let lut_na = DenseIntMatchLut::try_build(&[RInteger::NA, RInteger::NA]).ok_or_else(|| {
        rook_error::RookError::Runtime {
            message: "na lut".to_owned(),
            span: None,
        }
    })?;
    ensure(
        lut_na.lookup(RInteger::NA, ri(-1)) == ri(1) && lut_na.contains(RInteger::NA),
        "all-NA DenseIntMatchLut",
    )?;
    let lut_dense =
        DenseIntMatchLut::try_build(&[ri(10), RInteger::NA, ri(15), ri(10), RInteger::NA])
            .ok_or_else(|| rook_error::RookError::Runtime {
                message: "dense lut".to_owned(),
                span: None,
            })?;
    ensure(
        lut_dense.lookup(ri(10), ri(0)) == ri(1)
            && lut_dense.lookup(ri(12), ri(0)) == ri(0)
            && lut_dense.lookup(ri(5), ri(0)) == ri(0)
            && lut_dense.lookup(ri(99), ri(0)) == ri(0)
            && lut_dense.lookup(RInteger::NA, ri(0)) == ri(2)
            && lut_dense.contains(ri(15))
            && !lut_dense.contains(ri(12))
            && !lut_dense.contains(ri(5))
            && DenseIntMatchLut::try_build(&[ri(0), ri(2_000_000)]).is_none(),
        "DenseIntMatchLut hits, gaps, OOB, NA, and sparse rejection",
    )?;

    let it_empty = IntFirstPosTable::build(&[]);
    ensure(
        it_empty.lookup(ri(1), ri(0)) == ri(0)
            && it_empty.lookup(RInteger::NA, ri(0)) == ri(0)
            && !it_empty.contains(ri(1))
            && !it_empty.contains(RInteger::NA),
        "empty IntFirstPosTable",
    )?;

    let mut sparse_tbl = vec![ri(0), ri(2_000_000), RInteger::NA, ri(0), RInteger::NA];
    for k in 1_i32..48_i32 {
        sparse_tbl.push(ri(k.wrapping_mul(65_537)));
    }
    let q_int = [ri(2_000_000), ri(0), ri(999_999), RInteger::NA];
    ensure(
        match_int_slice(&q_int, &sparse_tbl, ri(-1)) == vec![ri(2), ri(1), ri(-1), ri(3)]
            && in_int_slice(&q_int, &sparse_tbl)
                == vec![
                    RLogical::True,
                    RLogical::True,
                    RLogical::False,
                    RLogical::True,
                ]
            && match_int_slice(&[ri(10), ri(11)], &[ri(10), ri(12)], ri(0)) == vec![ri(1), ri(0)]
            && in_int_slice(&[ri(10), ri(11)], &[ri(10), ri(12)])
                == vec![RLogical::True, RLogical::False],
        "match_int_slice & in_int_slice sparse and dense paths",
    )?;
    ensure(
        int_duplicated(&[]).is_empty()
            && int_any_duplicated(&[ri(1)]) == 0
            && int_any_duplicated(&[ri(1), ri(2), ri(3)]) == 0
            && int_any_duplicated(&sparse_tbl) == 4
            && int_duplicated(&[ri(5), RInteger::NA, ri(5), RInteger::NA])
                == vec![
                    RLogical::False,
                    RLogical::False,
                    RLogical::True,
                    RLogical::True,
                ],
        "int_duplicated and int_any_duplicated",
    )
}

/// Verifies `DoubleFirstPosTable`, `StringFirstPosTable`, `*_duplicated`, and `tabulate_int`.
///
/// # Returns
/// `Ok(())` when all double, string, and tabulation hash-table invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn double_and_string_hash_tables_and_tabulate_cover_all_branches() -> RookResult<()> {
    let dt_empty = DoubleFirstPosTable::build(&[]);
    ensure(
        dt_empty.lookup(RDouble::ONE, ri(0)) == ri(0)
            && dt_empty.lookup(RDouble::NA, ri(0)) == ri(0)
            && dt_empty.lookup(RDouble::NAN, ri(0)) == ri(0)
            && !dt_empty.contains(RDouble::ONE)
            && !dt_empty.contains(RDouble::NA)
            && !dt_empty.contains(RDouble::NAN),
        "empty DoubleFirstPosTable",
    )?;

    let mut dbl_tbl = vec![
        RDouble::NAN,
        RDouble::NA,
        RDouble::from_f64(-0.0),
        RDouble::from_f64(0.0),
        RDouble::NAN,
        RDouble::NA,
    ];
    for k in 1_i32..48_i32 {
        dbl_tbl.push(RDouble::from_f64(f64::from(k) * 1.125));
    }
    let dt = DoubleFirstPosTable::build(&dbl_tbl);
    ensure(
        dt.lookup(RDouble::NA, ri(0)) == ri(2)
            && dt.lookup(RDouble::NAN, ri(0)) == ri(1)
            && dt.lookup(RDouble::from_f64(0.0), ri(0)) == ri(3)
            && dt.lookup(RDouble::from_f64(1.125), ri(0)) == ri(7)
            && dt.lookup(RDouble::from_f64(-999.0), ri(0)) == ri(0)
            && dt.contains(RDouble::NA)
            && dt.contains(RDouble::NAN)
            && dt.contains(RDouble::from_f64(0.0))
            && (1_i32..48_i32).all(|k| {
                let probe = RDouble::from_f64(f64::from(k) * 1.125);
                dt.contains(probe) && dt.lookup(probe, ri(0)) != ri(0)
            })
            && !dt.contains(RDouble::from_f64(-999.0)),
        "DoubleFirstPosTable NA_real_ vs NaN, signed zero, and collision probing",
    )?;
    ensure(
        dbl_duplicated(&[]).is_empty()
            && dbl_any_duplicated(&[RDouble::ONE]) == 0
            && dbl_any_duplicated(&[RDouble::ONE, RDouble::ZERO]) == 0
            && dbl_any_duplicated(&dbl_tbl) == 4
            && dbl_duplicated(&[
                RDouble::from_f64(0.0),
                RDouble::from_f64(-0.0),
                RDouble::NA,
                RDouble::NAN,
            ]) == vec![
                RLogical::False,
                RLogical::True,
                RLogical::False,
                RLogical::False,
            ],
        "dbl_duplicated and dbl_any_duplicated",
    )?;

    verify_string_first_pos_and_tabulate()
}

/// Exercises `StringFirstPosTable`, `chr_duplicated`, `chr_any_duplicated`, and `tabulate_int`.
///
/// # Returns
/// `Ok(())` when all character hash-table and `tabulate` assertions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_string_first_pos_and_tabulate() -> RookResult<()> {
    let empty_chrs: [Option<String>; 0] = [];
    let st_empty = StringFirstPosTable::build(&empty_chrs);
    ensure(
        st_empty.lookup(Some("a"), ri(0)) == ri(0)
            && st_empty.lookup(None, ri(0)) == ri(0)
            && !st_empty.contains(Some("a"))
            && !st_empty.contains(None),
        "empty StringFirstPosTable",
    )?;

    let mut chr_tbl = vec![
        Some("alpha".to_owned()),
        None,
        Some("beta".to_owned()),
        Some("alpha".to_owned()),
        None,
    ];
    for k in 0_i32..48_i32 {
        chr_tbl.push(Some(format!("key_{k}")));
    }
    let st = StringFirstPosTable::build(&chr_tbl);
    ensure(
        st.lookup(Some("alpha"), ri(0)) == ri(1)
            && st.lookup(None, ri(0)) == ri(2)
            && (0_i32..48_i32).all(|k| st.lookup(Some(&format!("key_{k}")), ri(0)) != ri(0))
            && st.lookup(Some("missing_key"), ri(0)) == ri(0)
            && st.contains(Some("beta"))
            && (0_i32..48_i32).all(|k| st.contains(Some(&format!("key_{k}"))))
            && st.contains(None)
            && !st.contains(Some("missing_key")),
        "StringFirstPosTable hits, NA_character_, and collision probing",
    )?;
    ensure(
        chr_duplicated(&empty_chrs).is_empty()
            && chr_any_duplicated(&[Some("only".to_owned())]) == 0
            && chr_any_duplicated(&[Some("a".to_owned()), Some("b".to_owned())]) == 0
            && chr_any_duplicated(&chr_tbl) == 4
            && chr_duplicated(&chr_tbl).get(3) == Some(&RLogical::True),
        "chr_duplicated and chr_any_duplicated",
    )?;
    ensure(
        tabulate_int(&[ri(0), ri(-3), RInteger::NA], None).is_empty()
            && tabulate_int(&[ri(2), ri(4), ri(2), RInteger::NA, ri(0)], None)
                == vec![ri(0), ri(2), ri(0), ri(1)]
            && tabulate_int(&[ri(1), ri(5), ri(2)], Some(3)) == vec![ri(1), ri(1), ri(0)],
        "tabulate_int auto and explicit nbins",
    )
}

/// Verifies `ByteKeyGroupTable`, `validate_non_decreasing_no_na`, and `find_interval_f64`.
///
/// # Returns
/// `Ok(())` when all grouping and interval-search boundary assertions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn byte_key_group_table_and_find_interval_cover_all_branches() -> RookResult<()> {
    let empty_keys: [Vec<u8>; 0] = [];
    let g_empty = ByteKeyGroupTable::partition(&empty_keys);
    ensure(
        g_empty.group_count() == 0 && g_empty.lookup_group(b"any").is_none(),
        "empty ByteKeyGroupTable",
    )?;

    let mut keys: Vec<Vec<u8>> = Vec::new();
    for i in 0_u32..64_u32 {
        keys.push(format!("grp_{i}").into_bytes());
    }
    for i in (0_u32..16_u32).rev() {
        keys.push(format!("grp_{i}").into_bytes());
    }
    let gt = ByteKeyGroupTable::partition(&keys);
    ensure(
        gt.group_count() == 64
            && gt.group_of_row.len() == 80
            && (0_u32..64_u32).all(|i| {
                gt.lookup_group(format!("grp_{i}").as_bytes())
                    == Some(usize::try_from(i).unwrap_or(0))
            })
            && (0_u32..64_u32).all(|i| gt.lookup_group(format!("miss_{i}").as_bytes()).is_none())
            && gt.buckets.first().is_some_and(|b| b.len() == 2),
        "ByteKeyGroupTable partition and collision probing",
    )?;

    verify_find_interval_boundaries()
}

/// Exercises `validate_non_decreasing_no_na` and `find_interval_f64` across all flag combinations.
///
/// # Returns
/// `Ok(())` when all interval search boundary and clamping branches pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_find_interval_boundaries() -> RookResult<()> {
    ensure(
        validate_non_decreasing_no_na(&[])
            && validate_non_decreasing_no_na(&[
                RDouble::from_f64(1.0),
                RDouble::from_f64(1.0),
                RDouble::from_f64(3.0),
            ])
            && !validate_non_decreasing_no_na(&[RDouble::ONE, RDouble::NA])
            && !validate_non_decreasing_no_na(&[RDouble::from_f64(3.0), RDouble::ONE]),
        "validate_non_decreasing_no_na branches",
    )?;

    let q_empty_bp = [RDouble::NA, RDouble::ONE];
    ensure(
        find_interval_f64(&q_empty_bp, &[], IntervalSearchFlags::default())
            == vec![RInteger::NA, ri(0)],
        "find_interval_f64 empty breakpoints",
    )?;

    let bp1 = [RDouble::from_f64(5.0)];
    ensure(
        find_interval_f64(
            &[RDouble::from_f64(1.0), RDouble::from_f64(9.0)],
            &bp1,
            IntervalSearchFlags {
                rightmost_closed: false,
                all_inside: true,
                left_open: false,
            },
        ) == vec![ri(1), ri(1)],
        "find_interval_f64 m=1 all_inside",
    )?;

    let bp3 = [
        RDouble::from_f64(10.0),
        RDouble::from_f64(20.0),
        RDouble::from_f64(30.0),
    ];
    let q = [
        RDouble::NA,
        RDouble::from_f64(5.0),
        RDouble::from_f64(10.0),
        RDouble::from_f64(20.0),
        RDouble::from_f64(30.0),
        RDouble::from_f64(40.0),
    ];
    ensure(
        find_interval_f64(&q, &bp3, IntervalSearchFlags::default())
            == vec![RInteger::NA, ri(0), ri(1), ri(2), ri(3), ri(3)]
            && find_interval_f64(
                &q,
                &bp3,
                IntervalSearchFlags {
                    rightmost_closed: true,
                    all_inside: false,
                    left_open: false,
                },
            ) == vec![RInteger::NA, ri(0), ri(1), ri(2), ri(2), ri(3)]
            && find_interval_f64(
                &q,
                &bp3,
                IntervalSearchFlags {
                    rightmost_closed: true,
                    all_inside: false,
                    left_open: true,
                },
            ) == vec![RInteger::NA, ri(0), ri(1), ri(1), ri(2), ri(3)]
            && find_interval_f64(
                &q,
                &bp3,
                IntervalSearchFlags {
                    rightmost_closed: false,
                    all_inside: true,
                    left_open: false,
                },
            ) == vec![RInteger::NA, ri(1), ri(1), ri(2), ri(2), ri(2)],
        "find_interval_f64 boundary closure and all_inside m=3",
    )
}
