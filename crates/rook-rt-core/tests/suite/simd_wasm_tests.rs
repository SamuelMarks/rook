// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage integration tests for `rook-rt-core::simd_wasm`.

use rook_core::NA_REAL_BITS;
use rook_error::{RookResult, ensure};
use rook_rt_core::{
    DEFAULT_PARALLEL_THRESHOLD, DEFAULT_TILE_ELEMS, PortableSimd128Kernels, SharedTileQueue,
    Simd128Kernels, SimdBinOp, SimdTernaryOp, SimdUnaryOp, default_simd128_kernels,
    partitioned_f64_sum_no_na,
};

/// Verifies `DGEMM` `4x4` microkernel and binary/ternary/unary elemental loops across chunks and remainders.
///
/// # Returns
/// `Ok(())` when all `SIMD128` elemental and `DGEMM` kernel outputs match expected values.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn simd128_dgemm_and_elemental_kernels_cover_all_opcodes_and_remainders() -> RookResult<()> {
    let k = default_simd128_kernels();
    let p = PortableSimd128Kernels;
    let a_panel = [[1.0, 2.0, 3.0, 4.0], [0.5, 1.5, 2.5, 3.5]];
    let b_panel = [[2.0, 0.0, 1.0, 3.0], [4.0, 2.0, 0.0, 1.0]];
    ensure(
        k.dgemm_microkernel_4x4(&a_panel, &b_panel) == p.dgemm_microkernel_4x4(&a_panel, &b_panel),
        "default and portable 4x4 DGEMM match",
    )?;

    let lhs = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 12.0];
    let rhs = [2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 3.0, 5.0, 4.0];
    let add_c = [0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 1.0, 2.0, 3.0];
    let mut out = [0.0_f64; 11];

    for op in [
        SimdBinOp::Add,
        SimdBinOp::Sub,
        SimdBinOp::Mul,
        SimdBinOp::Div,
    ] {
        k.eval_f64_binary_no_na(op, &lhs, &rhs, &mut out);
    }
    ensure(
        (out.first().copied().unwrap_or(0.0) - 0.5).abs() < 1e-12
            && (out.last().copied().unwrap_or(0.0) - 3.0).abs() < 1e-12,
        "SimdBinOp::Div chunk + remainder",
    )?;

    for top in [
        SimdTernaryOp::Fma,
        SimdTernaryOp::Fms,
        SimdTernaryOp::SumSq2,
    ] {
        k.eval_f64_ternary_no_na(top, &lhs, &rhs, &add_c, &mut out);
    }
    ensure(
        (out.first().copied().unwrap_or(0.0) - 5.0).abs() < 1e-12
            && (out.last().copied().unwrap_or(0.0) - 160.0).abs() < 1e-12,
        "SimdTernaryOp::SumSq2 chunk + remainder",
    )?;

    let u_in = [
        1.25, 4.75, 9.5, 16.25, 25.0, 36.1, 49.9, 64.0, 81.4, 100.6, 121.0,
    ];
    for uop in [
        SimdUnaryOp::Neg,
        SimdUnaryOp::Abs,
        SimdUnaryOp::Sqrt,
        SimdUnaryOp::Floor,
        SimdUnaryOp::Ceil,
        SimdUnaryOp::Trunc,
    ] {
        k.eval_f64_unary_no_na(uop, &u_in, &mut out);
    }
    ensure(
        (out.first().copied().unwrap_or(0.0) - 1.0).abs() < 1e-12
            && (out.get(9).copied().unwrap_or(0.0) - 100.0).abs() < 1e-12,
        "SimdUnaryOp::Trunc chunk + remainder",
    )
}

/// Verifies `NA` pre-scans, widening `i32` sums, reductions, dot products, Mandelbrot, and `SharedTileQueue`.
///
/// # Returns
/// `Ok(())` when all reduction, prescan, Mandelbrot, and tile queue branches pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn simd128_prescans_reductions_mandelbrot_and_shared_tiles_cover_all_branches() -> RookResult<()> {
    let k = default_simd128_kernels();
    let na_f = f64::from_bits(NA_REAL_BITS);

    let clean_f = [1.0, -2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
    let chunk_na_f = [1.0, 2.0, na_f, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0];
    let rem_na_f = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, f64::NAN];
    ensure(
        k.prescan_f64_is_no_na(&clean_f)
            && !k.prescan_f64_is_no_na(&chunk_na_f)
            && !k.prescan_f64_is_no_na(&rem_na_f),
        "prescan_f64_is_no_na clean, chunk NA, remainder NaN",
    )?;

    let clean_i = [10, 20, 30, 40, 50, 60, 70, 80, i32::MAX, i32::MAX];
    let chunk_na_i = [1, 2, 3, i32::MIN, 5, 6, 7, 8, 9];
    let rem_na_i = [1, 2, 3, 4, 5, 6, 7, 8, i32::MIN];
    ensure(
        k.prescan_i32_is_no_na(&clean_i)
            && !k.prescan_i32_is_no_na(&chunk_na_i)
            && !k.prescan_i32_is_no_na(&rem_na_i),
        "prescan_i32_is_no_na clean, chunk NA, remainder NA",
    )?;

    let wide_sum = k.widening_i32_sum_no_na(&clean_i);
    let expected_wide = 360_i64.saturating_add(i64::from(i32::MAX).saturating_mul(2));
    ensure(
        wide_sum == expected_wide,
        "widening_i32_sum_no_na avoids i32 overflow",
    )?;

    ensure(
        k.reduce_f64_no_na(&[]).is_none(),
        "empty reduction returns None",
    )?;
    let red = k
        .reduce_f64_no_na(&clean_f)
        .ok_or_else(|| rook_error::RookError::Codegen {
            message: "expected Some reduction".into(),
        })?;
    ensure(
        (red.sum - 51.0).abs() < 1e-12
            && (red.min - (-2.0)).abs() < 1e-12
            && (red.max - 10.0).abs() < 1e-12
            && (red.sum_sq - 385.0).abs() < 1e-12,
        "reduce_f64_no_na sum/min/max/sum_sq",
    )?;

    let dot = k.dot_f64_no_na(&[1.0, 2.0, 3.0, 4.0, 5.0], &[2.0, 3.0, 4.0, 5.0, 6.0]);
    ensure(
        (dot - 70.0).abs() < 1e-12 && k.dot_f64_no_na(&[], &[]) == 0.0,
        "dot_f64_no_na",
    )?;

    let mut zr = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let mut zi = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let cr = [0.0, 3.0, -0.1, 4.0, 0.1, 5.0];
    let ci = [0.0, 3.0, 0.1, 4.0, -0.1, 5.0];
    let inside = k.mandelbrot_step_and_count_no_na(&mut zr, &mut zi, &cr, &ci, 3);
    ensure(
        inside == 3,
        "mandelbrot_step_and_count_no_na chunk + remainder",
    )?;

    let empty_q = SharedTileQueue::new(0, 0);
    ensure(
        empty_q.tile_count() == 0
            && !empty_q.should_parallelize(DEFAULT_PARALLEL_THRESHOLD)
            && empty_q.claim_next_tile().is_none(),
        "empty SharedTileQueue",
    )?;
    let big_q = SharedTileQueue::new(DEFAULT_PARALLEL_THRESHOLD, DEFAULT_TILE_ELEMS);
    ensure(
        big_q.should_parallelize(DEFAULT_PARALLEL_THRESHOLD) && big_q.tile_count() == 16,
        "parallel threshold SharedTileQueue",
    )?;
    let part_sum = partitioned_f64_sum_no_na(&clean_f, 3, k);
    ensure(
        (part_sum - 51.0).abs() < 1e-12 && partitioned_f64_sum_no_na(&[], 4, k) == 0.0,
        "partitioned_f64_sum_no_na multi-tile + empty",
    )
}
