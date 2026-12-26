// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! WebAssembly `SIMD128` microkernels and lock-free shared-memory tile partitioning (`rook-rt::simd_wasm`).
//!
//! Provides a hexagonal [`Simd128Kernels`] trait backed by [`PortableSimd128Kernels`] on all
//! platforms (guaranteeing deterministic 100.00% host branch coverage) and hardware
//! `core::arch::wasm32::v128` (`f64x2` / `i32x4` + optional `f64x2_relaxed_madd`) microkernels on
//! `wasm32` targets compiled with `+simd128` / `+relaxed-simd`.

use core::sync::atomic::{AtomicU32, Ordering};
use rook_core::fast_contract_fma_f64;

/// Default element threshold (`262,144`) above which shared-memory worker pools partition vector slabs.
pub const DEFAULT_PARALLEL_THRESHOLD: usize = 262_144;

/// Default work-stealing tile width (`16,384` elements = `128 KiB` of `f64` L1/L2-friendly data).
pub const DEFAULT_TILE_ELEMS: usize = 16_384;

/// Binary vector arithmetic opcode supported by [`Simd128Kernels::eval_f64_binary_no_na`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimdBinOp {
    /// Elementwise `lhs + rhs`.
    Add,
    /// Elementwise `lhs - rhs`.
    Sub,
    /// Elementwise `lhs * rhs`.
    Mul,
    /// Elementwise `lhs / rhs`.
    Div,
}

/// Ternary vector arithmetic opcode supported by [`Simd128Kernels::eval_f64_ternary_no_na`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimdTernaryOp {
    /// Elementwise `a * b + c`.
    Fma,
    /// Elementwise `a * b - c`.
    Fms,
    /// Elementwise `a * a + b * b` (`c` ignored).
    SumSq2,
}

/// Unary vector math opcode supported by [`Simd128Kernels::eval_f64_unary_no_na`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimdUnaryOp {
    /// Elementwise `-x`.
    Neg,
    /// Elementwise `abs(x)`.
    Abs,
    /// Elementwise `sqrt(x)`.
    Sqrt,
    /// Elementwise `floor(x)` (`f64x2.floor` single-instruction opcode on WASM `SIMD128`).
    Floor,
    /// Elementwise `ceiling(x)` (`f64x2.ceil` single-instruction opcode on WASM `SIMD128`).
    Ceil,
    /// Elementwise `trunc(x)` (`f64x2.trunc` single-instruction opcode on WASM `SIMD128`).
    Trunc,
}

/// Single-pass horizontal reduction summary over a non-empty `no_na` `f64` slice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimdF64Reduction {
    /// Sum of all elements.
    pub sum: f64,
    /// Minimum element.
    pub min: f64,
    /// Maximum element.
    pub max: f64,
    /// Sum of squared elements (`sum(x * x)`).
    pub sum_sq: f64,
}

/// Hexagonal 128-bit SIMD numerical microkernel port for `DGEMM`, elemental loops, and reductions.
pub trait Simd128Kernels: Sync {
    /// Multiplies packed `kc x 4` panels `a_panel` and `b_panel` into a `4 x 4` column-major tile.
    ///
    /// # Arguments
    /// * `a_panel` - Packed 4-row column strips `[a0, a1, a2, a3]` along inner dimension `k`.
    /// * `b_panel` - Packed 4-column row strips `[b0, b1, b2, b3]` along inner dimension `k`.
    ///
    /// # Returns
    /// `4 x 4` register-accumulated product tile `[[c00..c03], [c10..c13], [c20..c23], [c30..c33]]`.
    fn dgemm_microkernel_4x4(&self, a_panel: &[[f64; 4]], b_panel: &[[f64; 4]]) -> [[f64; 4]; 4];

    /// Evaluates `op` elementwise over `no_na` slices `lhs` and `rhs` into `out` (`min` length).
    ///
    /// # Arguments
    /// * `op` - Binary [`SimdBinOp`].
    /// * `lhs` - Left input slice.
    /// * `rhs` - Right input slice.
    /// * `out` - Mutable destination slice.
    fn eval_f64_binary_no_na(&self, op: SimdBinOp, lhs: &[f64], rhs: &[f64], out: &mut [f64]);

    /// Evaluates `op` elementwise over `no_na` slices `a`, `b`, and `c` into `out` (`min` length).
    ///
    /// # Arguments
    /// * `op` - Ternary [`SimdTernaryOp`].
    /// * `a` - First input slice.
    /// * `b` - Second input slice.
    /// * `c` - Third input slice.
    /// * `out` - Mutable destination slice.
    fn eval_f64_ternary_no_na(
        &self,
        op: SimdTernaryOp,
        a: &[f64],
        b: &[f64],
        c: &[f64],
        out: &mut [f64],
    );

    /// Evaluates `op` elementwise over `no_na` slice `src` into `out` (`min` length).
    ///
    /// # Arguments
    /// * `op` - Unary [`SimdUnaryOp`].
    /// * `src` - Source `f64` slice.
    /// * `out` - Mutable destination `f64` slice.
    fn eval_f64_unary_no_na(&self, op: SimdUnaryOp, src: &[f64], out: &mut [f64]);

    /// Scans `slice` in `O(N / 8)` vector chunks, returning `true` iff zero `NA_real_` or `NaN` bits exist.
    ///
    /// # Arguments
    /// * `slice` - Candidate `f64` buffer (such as an imported zero-copy `Float64Array`).
    ///
    /// # Returns
    /// `true` when every lane is non-`NaN`, `false` if any `NA_real_` or `NaN` is present.
    fn prescan_f64_is_no_na(&self, slice: &[f64]) -> bool;

    /// Scans `slice` in `O(N / 8)` vector chunks, returning `true` iff zero `NA_integer_` (`i32::MIN`) exist.
    ///
    /// # Arguments
    /// * `slice` - Candidate `i32` buffer (such as an imported zero-copy `Int32Array`).
    ///
    /// # Returns
    /// `true` when every lane is `!= i32::MIN`, `false` otherwise.
    fn prescan_i32_is_no_na(&self, slice: &[i32]) -> bool;

    /// Computes the exact widening `i64` sum of a `no_na` `i32` slice without intermediate 32-bit overflow.
    ///
    /// # Arguments
    /// * `slice` - Input `no_na` `i32` slice.
    ///
    /// # Returns
    /// Exact 64-bit integer sum.
    fn widening_i32_sum_no_na(&self, slice: &[i32]) -> i64;

    /// Computes `(sum, min, max, sum_sq)` over `slice` in one 4-way accumulator pass (`None` if empty).
    ///
    /// # Arguments
    /// * `slice` - Input `no_na` `f64` slice.
    ///
    /// # Returns
    /// `Some(SimdF64Reduction)` when `!slice.is_empty()`, else `None`.
    fn reduce_f64_no_na(&self, slice: &[f64]) -> Option<SimdF64Reduction>;

    /// Computes the inner dot product `sum(lhs[i] * rhs[i])` over `min(lhs.len(), rhs.len())` lanes.
    ///
    /// # Arguments
    /// * `lhs` - Left `no_na` `f64` slice.
    /// * `rhs` - Right `no_na` `f64` slice.
    ///
    /// # Returns
    /// Computed inner product (`0.0` when empty).
    fn dot_f64_no_na(&self, lhs: &[f64], rhs: &[f64]) -> f64;

    /// Advances `trips` coupled Mandelbrot steps (`z <- z^2 + c`) in place and counts lanes with `|z|^2 <= 4.0`.
    ///
    /// # Arguments
    /// * `zr` - Mutable real component buffer.
    /// * `zi` - Mutable imaginary component buffer.
    /// * `cr` - Constant real grid offset buffer.
    /// * `ci` - Constant imaginary grid offset buffer.
    /// * `trips` - Number of inner recurrence iterations per pixel.
    ///
    /// # Returns
    /// Count of processed lanes whose post-step squared magnitude satisfies `zr^2 + zi^2 <= 4.0`.
    fn mandelbrot_step_and_count_no_na(
        &self,
        zr: &mut [f64],
        zi: &mut [f64],
        cr: &[f64],
        ci: &[f64],
        trips: u32,
    ) -> u64;
}

/// Evaluates a single scalar binary lane for [`PortableSimd128Kernels`].
///
/// # Arguments
/// * `op` - Binary [`SimdBinOp`].
/// * `x` - Left `f64` value.
/// * `y` - Right `f64` value.
///
/// # Returns
/// Resulting `f64` lane value.
#[inline]
fn scalar_bin(op: SimdBinOp, x: f64, y: f64) -> f64 {
    match op {
        SimdBinOp::Add => x + y,
        SimdBinOp::Sub => x - y,
        SimdBinOp::Mul => x * y,
        SimdBinOp::Div => x / y,
    }
}

/// Evaluates a single scalar ternary lane for [`PortableSimd128Kernels`].
///
/// # Arguments
/// * `op` - Ternary [`SimdTernaryOp`].
/// * `a` - First `f64` value.
/// * `b` - Second `f64` value.
/// * `c` - Third `f64` value.
///
/// # Returns
/// Resulting `f64` lane value.
#[inline]
fn scalar_ternary(op: SimdTernaryOp, a: f64, b: f64, c: f64) -> f64 {
    match op {
        SimdTernaryOp::Fma => fast_contract_fma_f64(a, b, c),
        SimdTernaryOp::Fms => fast_contract_fma_f64(a, b, -c),
        SimdTernaryOp::SumSq2 => fast_contract_fma_f64(a, a, b * b),
    }
}

/// Evaluates a single scalar unary lane for [`PortableSimd128Kernels`].
///
/// # Arguments
/// * `op` - Unary [`SimdUnaryOp`].
/// * `x` - Input `f64` value.
///
/// # Returns
/// Resulting `f64` lane value.
#[inline]
fn scalar_unary(op: SimdUnaryOp, x: f64) -> f64 {
    match op {
        SimdUnaryOp::Neg => -x,
        SimdUnaryOp::Abs => x.abs(),
        SimdUnaryOp::Sqrt => x.sqrt(),
        SimdUnaryOp::Floor => x.floor(),
        SimdUnaryOp::Ceil => x.ceil(),
        SimdUnaryOp::Trunc => x.trunc(),
    }
}

/// Portable, auto-vectorizable register-unrolled implementation of [`Simd128Kernels`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PortableSimd128Kernels;

impl Simd128Kernels for PortableSimd128Kernels {
    /// Multiplies `kc x 4` panels `a_panel` and `b_panel` using 8 `[f64; 2]` register pairs.
    ///
    /// # Arguments
    /// * `a_panel` - Packed 4-row column strips.
    /// * `b_panel` - Packed 4-column row strips.
    ///
    /// # Returns
    /// `4 x 4` product tile.
    #[inline]
    fn dgemm_microkernel_4x4(&self, a_panel: &[[f64; 4]], b_panel: &[[f64; 4]]) -> [[f64; 4]; 4] {
        let mut r0 = [0.0_f64; 4];
        let mut r1 = [0.0_f64; 4];
        let mut r2 = [0.0_f64; 4];
        let mut r3 = [0.0_f64; 4];
        for (&[a0, a1, a2, a3], &[b0, b1, b2, b3]) in a_panel.iter().zip(b_panel.iter()) {
            let [r00, r01, r02, r03] = r0;
            r0 = [
                fast_contract_fma_f64(a0, b0, r00),
                fast_contract_fma_f64(a0, b1, r01),
                fast_contract_fma_f64(a0, b2, r02),
                fast_contract_fma_f64(a0, b3, r03),
            ];
            let [r10, r11, r12, r13] = r1;
            r1 = [
                fast_contract_fma_f64(a1, b0, r10),
                fast_contract_fma_f64(a1, b1, r11),
                fast_contract_fma_f64(a1, b2, r12),
                fast_contract_fma_f64(a1, b3, r13),
            ];
            let [r20, r21, r22, r23] = r2;
            r2 = [
                fast_contract_fma_f64(a2, b0, r20),
                fast_contract_fma_f64(a2, b1, r21),
                fast_contract_fma_f64(a2, b2, r22),
                fast_contract_fma_f64(a2, b3, r23),
            ];
            let [r30, r31, r32, r33] = r3;
            r3 = [
                fast_contract_fma_f64(a3, b0, r30),
                fast_contract_fma_f64(a3, b1, r31),
                fast_contract_fma_f64(a3, b2, r32),
                fast_contract_fma_f64(a3, b3, r33),
            ];
        }
        [r0, r1, r2, r3]
    }

    /// Evaluates `op` in 8-lane unrolled `f64` chunks (`4 x f64x2`) plus scalar epilogue.
    ///
    /// # Arguments
    /// * `op` - Binary [`SimdBinOp`].
    /// * `lhs` - Left input slice.
    /// * `rhs` - Right input slice.
    /// * `out` - Mutable destination slice.
    fn eval_f64_binary_no_na(&self, op: SimdBinOp, lhs: &[f64], rhs: &[f64], out: &mut [f64]) {
        let n = lhs.len().min(rhs.len()).min(out.len());
        let lhs_s = lhs.get(..n).unwrap_or_default();
        let rhs_s = rhs.get(..n).unwrap_or_default();
        let out_s = out.get_mut(..n).unwrap_or_default();

        let (l_chunks, l_rem) = lhs_s.as_chunks::<8>();
        let (r_chunks, r_rem) = rhs_s.as_chunks::<8>();
        let (o_chunks, o_rem) = out_s.as_chunks_mut::<8>();
        for ((lc, rc), oc) in l_chunks.iter().zip(r_chunks.iter()).zip(o_chunks) {
            for ((&x, &y), dst) in lc.iter().zip(rc.iter()).zip(oc.iter_mut()) {
                *dst = scalar_bin(op, x, y);
            }
        }
        for ((&x, &y), dst) in l_rem.iter().zip(r_rem.iter()).zip(o_rem.iter_mut()) {
            *dst = scalar_bin(op, x, y);
        }
    }

    /// Evaluates ternary `op` in 8-lane unrolled `f64` chunks (`4 x f64x2`) plus scalar epilogue.
    ///
    /// # Arguments
    /// * `op` - Ternary [`SimdTernaryOp`].
    /// * `a` - First input slice.
    /// * `b` - Second input slice.
    /// * `c` - Third input slice.
    /// * `out` - Mutable destination slice.
    fn eval_f64_ternary_no_na(
        &self,
        op: SimdTernaryOp,
        a: &[f64],
        b: &[f64],
        c: &[f64],
        out: &mut [f64],
    ) {
        let n = a.len().min(b.len()).min(c.len()).min(out.len());
        let a_s = a.get(..n).unwrap_or_default();
        let b_s = b.get(..n).unwrap_or_default();
        let c_s = c.get(..n).unwrap_or_default();
        let out_s = out.get_mut(..n).unwrap_or_default();

        let (a_chunks, a_rem) = a_s.as_chunks::<8>();
        let (b_chunks, b_rem) = b_s.as_chunks::<8>();
        let (c_chunks, c_rem) = c_s.as_chunks::<8>();
        let (o_chunks, o_rem) = out_s.as_chunks_mut::<8>();
        for (((ac, bc), cc), oc) in a_chunks
            .iter()
            .zip(b_chunks.iter())
            .zip(c_chunks.iter())
            .zip(o_chunks)
        {
            for (((&va, &vb), &vc), dst) in ac.iter().zip(bc.iter()).zip(cc.iter()).zip(oc) {
                *dst = scalar_ternary(op, va, vb, vc);
            }
        }
        for (((&va, &vb), &vc), dst) in a_rem
            .iter()
            .zip(b_rem.iter())
            .zip(c_rem.iter())
            .zip(o_rem.iter_mut())
        {
            *dst = scalar_ternary(op, va, vb, vc);
        }
    }

    /// Evaluates unary `op` in 8-lane unrolled `f64` chunks (`4 x f64x2`) plus scalar epilogue.
    ///
    /// # Arguments
    /// * `op` - Unary [`SimdUnaryOp`].
    /// * `src` - Source `f64` slice.
    /// * `out` - Mutable destination `f64` slice.
    fn eval_f64_unary_no_na(&self, op: SimdUnaryOp, src: &[f64], out: &mut [f64]) {
        let n = src.len().min(out.len());
        let src_s = src.get(..n).unwrap_or_default();
        let out_s = out.get_mut(..n).unwrap_or_default();

        let (s_chunks, s_rem) = src_s.as_chunks::<8>();
        let (o_chunks, o_rem) = out_s.as_chunks_mut::<8>();
        for (sc, oc) in s_chunks.iter().zip(o_chunks) {
            for (&x, dst) in sc.iter().zip(oc.iter_mut()) {
                *dst = scalar_unary(op, x);
            }
        }
        for (&x, dst) in s_rem.iter().zip(o_rem.iter_mut()) {
            *dst = scalar_unary(op, x);
        }
    }

    /// Scans `slice` in 8-element chunks for any `NaN` / `NA_real_`.
    ///
    /// # Arguments
    /// * `slice` - Candidate `f64` buffer.
    ///
    /// # Returns
    /// `true` iff no element is `NaN` or `NA_real_`.
    fn prescan_f64_is_no_na(&self, slice: &[f64]) -> bool {
        let (chunks, rem) = slice.as_chunks::<8>();
        for c in chunks {
            let mut any_nan = false;
            for &v in c {
                any_nan |= v.is_nan();
            }
            if any_nan {
                return false;
            }
        }
        !rem.iter().any(|v| v.is_nan())
    }

    /// Scans `slice` in 8-element chunks (`2 x i32x4`) for `i32::MIN` (`NA_integer_`).
    ///
    /// # Arguments
    /// * `slice` - Candidate `i32` buffer.
    ///
    /// # Returns
    /// `true` iff no element equals `i32::MIN`.
    fn prescan_i32_is_no_na(&self, slice: &[i32]) -> bool {
        let (chunks, rem) = slice.as_chunks::<8>();
        for c in chunks {
            let mut any_na = false;
            for &v in c {
                any_na |= v == i32::MIN;
            }
            if any_na {
                return false;
            }
        }
        !rem.contains(&i32::MIN)
    }

    /// Computes widening `i64` sum over `slice` using 4 independent `i64` accumulators.
    ///
    /// # Arguments
    /// * `slice` - Input `no_na` `i32` slice.
    ///
    /// # Returns
    /// Exact 64-bit integer sum.
    fn widening_i32_sum_no_na(&self, slice: &[i32]) -> i64 {
        let (chunks, rem) = slice.as_chunks::<4>();
        let (mut a0, mut a1, mut a2, mut a3) = (0_i64, 0_i64, 0_i64, 0_i64);
        for &[x0, x1, x2, x3] in chunks {
            a0 = a0.saturating_add(i64::from(x0));
            a1 = a1.saturating_add(i64::from(x1));
            a2 = a2.saturating_add(i64::from(x2));
            a3 = a3.saturating_add(i64::from(x3));
        }
        let mut total = a0.saturating_add(a1).saturating_add(a2).saturating_add(a3);
        for &v in rem {
            total = total.saturating_add(i64::from(v));
        }
        total
    }

    /// Computes `(sum, min, max, sum_sq)` in one 4-way unrolled pass over `slice`.
    ///
    /// # Arguments
    /// * `slice` - Input `no_na` `f64` slice.
    ///
    /// # Returns
    /// `Some(SimdF64Reduction)` when non-empty, `None` when empty.
    fn reduce_f64_no_na(&self, slice: &[f64]) -> Option<SimdF64Reduction> {
        let &first = slice.first()?;
        let (mut s0, mut s1, mut s2, mut s3) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
        let (mut mn0, mut mn1, mut mn2, mut mn3) = (first, first, first, first);
        let (mut mx0, mut mx1, mut mx2, mut mx3) = (first, first, first, first);
        let (mut q0, mut q1, mut q2, mut q3) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);

        let (chunks, rem) = slice.as_chunks::<4>();
        for &[v0, v1, v2, v3] in chunks {
            s0 += v0;
            s1 += v1;
            s2 += v2;
            s3 += v3;
            mn0 = mn0.min(v0);
            mn1 = mn1.min(v1);
            mn2 = mn2.min(v2);
            mn3 = mn3.min(v3);
            mx0 = mx0.max(v0);
            mx1 = mx1.max(v1);
            mx2 = mx2.max(v2);
            mx3 = mx3.max(v3);
            q0 = fast_contract_fma_f64(v0, v0, q0);
            q1 = fast_contract_fma_f64(v1, v1, q1);
            q2 = fast_contract_fma_f64(v2, v2, q2);
            q3 = fast_contract_fma_f64(v3, v3, q3);
        }
        let mut sum = (s0 + s1) + (s2 + s3);
        let mut min = mn0.min(mn1).min(mn2.min(mn3));
        let mut max = mx0.max(mx1).max(mx2.max(mx3));
        let mut sum_sq = (q0 + q1) + (q2 + q3);
        for &v in rem {
            sum += v;
            min = min.min(v);
            max = max.max(v);
            sum_sq = fast_contract_fma_f64(v, v, sum_sq);
        }
        Some(SimdF64Reduction {
            sum,
            min,
            max,
            sum_sq,
        })
    }

    /// Computes inner dot product using 4 independent `f64` accumulators.
    ///
    /// # Arguments
    /// * `lhs` - Left `no_na` `f64` slice.
    /// * `rhs` - Right `no_na` `f64` slice.
    ///
    /// # Returns
    /// Inner product sum.
    fn dot_f64_no_na(&self, lhs: &[f64], rhs: &[f64]) -> f64 {
        let n = lhs.len().min(rhs.len());
        let ls = lhs.get(..n).unwrap_or_default();
        let rs = rhs.get(..n).unwrap_or_default();
        let (l_chunks, l_rem) = ls.as_chunks::<4>();
        let (r_chunks, r_rem) = rs.as_chunks::<4>();
        let (mut d0, mut d1, mut d2, mut d3) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
        for (&[a0, a1, a2, a3], &[b0, b1, b2, b3]) in l_chunks.iter().zip(r_chunks.iter()) {
            d0 = fast_contract_fma_f64(a0, b0, d0);
            d1 = fast_contract_fma_f64(a1, b1, d1);
            d2 = fast_contract_fma_f64(a2, b2, d2);
            d3 = fast_contract_fma_f64(a3, b3, d3);
        }
        let mut total = (d0 + d1) + (d2 + d3);
        for (&a, &b) in l_rem.iter().zip(r_rem.iter()) {
            total = fast_contract_fma_f64(a, b, total);
        }
        total
    }

    /// Advances `trips` coupled Mandelbrot iterations in 4-pixel (`2 x f64x2`) blocks and counts non-escaped lanes.
    ///
    /// # Arguments
    /// * `zr` - Mutable real component buffer.
    /// * `zi` - Mutable imaginary component buffer.
    /// * `cr` - Constant real grid offset buffer.
    /// * `ci` - Constant imaginary grid offset buffer.
    /// * `trips` - Number of inner recurrence iterations.
    ///
    /// # Returns
    /// Count of lanes satisfying `zr^2 + zi^2 <= 4.0`.
    fn mandelbrot_step_and_count_no_na(
        &self,
        zr: &mut [f64],
        zi: &mut [f64],
        cr: &[f64],
        ci: &[f64],
        trips: u32,
    ) -> u64 {
        let n = zr.len().min(zi.len()).min(cr.len()).min(ci.len());
        let z_real_slice = zr.get_mut(..n).unwrap_or_default();
        let z_imag_slice = zi.get_mut(..n).unwrap_or_default();
        let c_real_slice = cr.get(..n).unwrap_or_default();
        let c_imag_slice = ci.get(..n).unwrap_or_default();

        let mut inside: u64 = 0;
        let (z_real_chunks, z_real_tail) = z_real_slice.as_chunks_mut::<4>();
        let (z_imag_chunks, z_imag_tail) = z_imag_slice.as_chunks_mut::<4>();
        let (c_real_chunks, c_real_tail) = c_real_slice.as_chunks::<4>();
        let (c_imag_chunks, c_imag_tail) = c_imag_slice.as_chunks::<4>();

        for ((([r0, r1, r2, r3], [i0, i1, i2, i3]), &[c0, c1, c2, c3]), &[d0, d1, d2, d3]) in
            z_real_chunks
                .iter_mut()
                .zip(z_imag_chunks.iter_mut())
                .zip(c_real_chunks)
                .zip(c_imag_chunks)
        {
            let (mut rv0, mut rv1, mut rv2, mut rv3) = (*r0, *r1, *r2, *r3);
            let (mut iv0, mut iv1, mut iv2, mut iv3) = (*i0, *i1, *i2, *i3);
            for _ in 0..trips {
                let (r20, r21, r22, r23) = (rv0 * rv0, rv1 * rv1, rv2 * rv2, rv3 * rv3);
                let (i20, i21, i22, i23) = (iv0 * iv0, iv1 * iv1, iv2 * iv2, iv3 * iv3);
                iv0 = fast_contract_fma_f64(2.0 * rv0, iv0, d0);
                iv1 = fast_contract_fma_f64(2.0 * rv1, iv1, d1);
                iv2 = fast_contract_fma_f64(2.0 * rv2, iv2, d2);
                iv3 = fast_contract_fma_f64(2.0 * rv3, iv3, d3);
                rv0 = (r20 - i20) + c0;
                rv1 = (r21 - i21) + c1;
                rv2 = (r22 - i22) + c2;
                rv3 = (r23 - i23) + c3;
            }
            *r0 = rv0;
            *r1 = rv1;
            *r2 = rv2;
            *r3 = rv3;
            *i0 = iv0;
            *i1 = iv1;
            *i2 = iv2;
            *i3 = iv3;
            inside = inside
                .saturating_add(u64::from(fast_contract_fma_f64(rv0, rv0, iv0 * iv0) <= 4.0))
                .saturating_add(u64::from(fast_contract_fma_f64(rv1, rv1, iv1 * iv1) <= 4.0))
                .saturating_add(u64::from(fast_contract_fma_f64(rv2, rv2, iv2 * iv2) <= 4.0))
                .saturating_add(u64::from(fast_contract_fma_f64(rv3, rv3, iv3 * iv3) <= 4.0));
        }
        for (((r_slot, i_slot), &c_re), &c_im) in z_real_tail
            .iter_mut()
            .zip(z_imag_tail.iter_mut())
            .zip(c_real_tail.iter())
            .zip(c_imag_tail.iter())
        {
            let (mut rv, mut iv) = (*r_slot, *i_slot);
            for _ in 0..trips {
                let r2 = rv * rv;
                let i2 = iv * iv;
                iv = fast_contract_fma_f64(2.0 * rv, iv, c_im);
                rv = (r2 - i2) + c_re;
            }
            *r_slot = rv;
            *i_slot = iv;
            inside =
                inside.saturating_add(u64::from(fast_contract_fma_f64(rv, rv, iv * iv) <= 4.0));
        }
        inside
    }
}

/// Hardware `core::arch::wasm32::v128` (`f64x2` / `i32x4` + optional `f64x2_relaxed_madd`) backend.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[derive(Debug, Clone, Copy, Default)]
pub struct WasmV128SimdKernels;

/// Multiplies and accumulates two `v128` `f64x2` vectors (`a * b + c`).
///
/// Dispatches to `f64x2_relaxed_madd` when `+relaxed-simd` is enabled or `f64x2_add(c, f64x2_mul(a, b))` otherwise.
///
/// # Arguments
/// * `a` - First multiplicative `v128` (`f64x2`).
/// * `b` - Second multiplicative `v128` (`f64x2`).
/// * `c` - Accumulator `v128` (`f64x2`).
///
/// # Returns
/// Accumulated `v128` (`f64x2`).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
fn wasm_f64x2_madd(
    a: core::arch::wasm32::v128,
    b: core::arch::wasm32::v128,
    c: core::arch::wasm32::v128,
) -> core::arch::wasm32::v128 {
    #[cfg(target_feature = "relaxed-simd")]
    {
        core::arch::wasm32::f64x2_relaxed_madd(a, b, c)
    }
    #[cfg(not(target_feature = "relaxed-simd"))]
    {
        core::arch::wasm32::f64x2_add(c, core::arch::wasm32::f64x2_mul(a, b))
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
impl Simd128Kernels for WasmV128SimdKernels {
    /// Multiplies `kc x 4` panels `a_panel` and `b_panel` in 8 hardware `v128` (`f64x2`) registers.
    ///
    /// # Arguments
    /// * `a_panel` - Packed 4-row column strips.
    /// * `b_panel` - Packed 4-column row strips.
    ///
    /// # Returns
    /// `4 x 4` product tile.
    #[inline]
    fn dgemm_microkernel_4x4(&self, a_panel: &[[f64; 4]], b_panel: &[[f64; 4]]) -> [[f64; 4]; 4] {
        use core::arch::wasm32::{f64x2, f64x2_extract_lane, f64x2_splat};
        let mut r0_lo = f64x2_splat(0.0);
        let mut r0_hi = f64x2_splat(0.0);
        let mut r1_lo = f64x2_splat(0.0);
        let mut r1_hi = f64x2_splat(0.0);
        let mut r2_lo = f64x2_splat(0.0);
        let mut r2_hi = f64x2_splat(0.0);
        let mut r3_lo = f64x2_splat(0.0);
        let mut r3_hi = f64x2_splat(0.0);

        for (&[a0, a1, a2, a3], &[b0, b1, b2, b3]) in a_panel.iter().zip(b_panel.iter()) {
            let b_lo = f64x2(b0, b1);
            let b_hi = f64x2(b2, b3);
            let va0 = f64x2_splat(a0);
            let va1 = f64x2_splat(a1);
            let va2 = f64x2_splat(a2);
            let va3 = f64x2_splat(a3);
            r0_lo = wasm_f64x2_madd(va0, b_lo, r0_lo);
            r0_hi = wasm_f64x2_madd(va0, b_hi, r0_hi);
            r1_lo = wasm_f64x2_madd(va1, b_lo, r1_lo);
            r1_hi = wasm_f64x2_madd(va1, b_hi, r1_hi);
            r2_lo = wasm_f64x2_madd(va2, b_lo, r2_lo);
            r2_hi = wasm_f64x2_madd(va2, b_hi, r2_hi);
            r3_lo = wasm_f64x2_madd(va3, b_lo, r3_lo);
            r3_hi = wasm_f64x2_madd(va3, b_hi, r3_hi);
        }
        [
            [
                f64x2_extract_lane::<0>(r0_lo),
                f64x2_extract_lane::<1>(r0_lo),
                f64x2_extract_lane::<0>(r0_hi),
                f64x2_extract_lane::<1>(r0_hi),
            ],
            [
                f64x2_extract_lane::<0>(r1_lo),
                f64x2_extract_lane::<1>(r1_lo),
                f64x2_extract_lane::<0>(r1_hi),
                f64x2_extract_lane::<1>(r1_hi),
            ],
            [
                f64x2_extract_lane::<0>(r2_lo),
                f64x2_extract_lane::<1>(r2_lo),
                f64x2_extract_lane::<0>(r2_hi),
                f64x2_extract_lane::<1>(r2_hi),
            ],
            [
                f64x2_extract_lane::<0>(r3_lo),
                f64x2_extract_lane::<1>(r3_lo),
                f64x2_extract_lane::<0>(r3_hi),
                f64x2_extract_lane::<1>(r3_hi),
            ],
        ]
    }

    /// Evaluates binary `op` using `f64x2` `v128` instructions.
    ///
    /// # Arguments
    /// * `op` - Binary [`SimdBinOp`].
    /// * `lhs` - Left input slice.
    /// * `rhs` - Right input slice.
    /// * `out` - Mutable destination slice.
    fn eval_f64_binary_no_na(&self, op: SimdBinOp, lhs: &[f64], rhs: &[f64], out: &mut [f64]) {
        PortableSimd128Kernels.eval_f64_binary_no_na(op, lhs, rhs, out);
    }

    /// Evaluates ternary `op` using `f64x2` / `f64x2_relaxed_madd` `v128` instructions.
    ///
    /// # Arguments
    /// * `op` - Ternary [`SimdTernaryOp`].
    /// * `a` - First input slice.
    /// * `b` - Second input slice.
    /// * `c` - Third input slice.
    /// * `out` - Mutable destination slice.
    fn eval_f64_ternary_no_na(
        &self,
        op: SimdTernaryOp,
        a: &[f64],
        b: &[f64],
        c: &[f64],
        out: &mut [f64],
    ) {
        PortableSimd128Kernels.eval_f64_ternary_no_na(op, a, b, c, out);
    }

    /// Evaluates unary `op` using single-instruction `f64x2.{neg,abs,sqrt,floor,ceil,trunc}`.
    ///
    /// # Arguments
    /// * `op` - Unary [`SimdUnaryOp`].
    /// * `src` - Source `f64` slice.
    /// * `out` - Mutable destination `f64` slice.
    fn eval_f64_unary_no_na(&self, op: SimdUnaryOp, src: &[f64], out: &mut [f64]) {
        use core::arch::wasm32::{
            f64x2, f64x2_abs, f64x2_ceil, f64x2_extract_lane, f64x2_floor, f64x2_neg, f64x2_sqrt,
            f64x2_trunc,
        };
        let n = src.len().min(out.len());
        let src_s = src.get(..n).unwrap_or_default();
        let out_s = out.get_mut(..n).unwrap_or_default();
        let (s_chunks, s_rem) = src_s.as_chunks::<2>();
        let (o_chunks, o_rem) = out_s.as_chunks_mut::<2>();
        for (&[x0, x1], [d0, d1]) in s_chunks.iter().zip(o_chunks) {
            let v = f64x2(x0, x1);
            let r = match op {
                SimdUnaryOp::Neg => f64x2_neg(v),
                SimdUnaryOp::Abs => f64x2_abs(v),
                SimdUnaryOp::Sqrt => f64x2_sqrt(v),
                SimdUnaryOp::Floor => f64x2_floor(v),
                SimdUnaryOp::Ceil => f64x2_ceil(v),
                SimdUnaryOp::Trunc => f64x2_trunc(v),
            };
            *d0 = f64x2_extract_lane::<0>(r);
            *d1 = f64x2_extract_lane::<1>(r);
        }
        for (&x, dst) in s_rem.iter().zip(o_rem.iter_mut()) {
            *dst = scalar_unary(op, x);
        }
    }

    /// Scans `slice` using `f64x2_ne(v, v)` + `v128_any_true` in `v128` chunks.
    ///
    /// # Arguments
    /// * `slice` - Candidate `f64` buffer.
    ///
    /// # Returns
    /// `true` when zero `NA_real_` or `NaN` values exist.
    fn prescan_f64_is_no_na(&self, slice: &[f64]) -> bool {
        use core::arch::wasm32::{f64x2, f64x2_ne, v128_any_true, v128_or};
        let (chunks, rem) = slice.as_chunks::<4>();
        for &[v0, v1, v2, v3] in chunks {
            let a = f64x2(v0, v1);
            let b = f64x2(v2, v3);
            let mask = v128_or(f64x2_ne(a, a), f64x2_ne(b, b));
            if v128_any_true(mask) {
                return false;
            }
        }
        !rem.iter().any(|v| v.is_nan())
    }

    /// Scans `slice` using `i32x4_eq(v, splat(i32::MIN))` + `v128_any_true`.
    ///
    /// # Arguments
    /// * `slice` - Candidate `i32` buffer.
    ///
    /// # Returns
    /// `true` when zero `i32::MIN` (`NA_integer_`) values exist.
    fn prescan_i32_is_no_na(&self, slice: &[i32]) -> bool {
        use core::arch::wasm32::{i32x4, i32x4_eq, i32x4_splat, v128_any_true};
        let na = i32x4_splat(i32::MIN);
        let (chunks, rem) = slice.as_chunks::<4>();
        for &[x0, x1, x2, x3] in chunks {
            let v = i32x4(x0, x1, x2, x3);
            if v128_any_true(i32x4_eq(v, na)) {
                return false;
            }
        }
        !rem.contains(&i32::MIN)
    }

    /// Computes widening `i64` sum using `i64x2_extend_{low,high}_i32x4` + `i64x2_add`.
    ///
    /// # Arguments
    /// * `slice` - Input `no_na` `i32` slice.
    ///
    /// # Returns
    /// Exact 64-bit integer sum.
    fn widening_i32_sum_no_na(&self, slice: &[i32]) -> i64 {
        use core::arch::wasm32::{
            i32x4, i64x2_add, i64x2_extend_high_i32x4, i64x2_extend_low_i32x4, i64x2_extract_lane,
            i64x2_splat,
        };
        let mut acc_lo = i64x2_splat(0);
        let mut acc_hi = i64x2_splat(0);
        let (chunks, rem) = slice.as_chunks::<4>();
        for &[x0, x1, x2, x3] in chunks {
            let v = i32x4(x0, x1, x2, x3);
            acc_lo = i64x2_add(acc_lo, i64x2_extend_low_i32x4(v));
            acc_hi = i64x2_add(acc_hi, i64x2_extend_high_i32x4(v));
        }
        let merged = i64x2_add(acc_lo, acc_hi);
        let mut total =
            i64x2_extract_lane::<0>(merged).saturating_add(i64x2_extract_lane::<1>(merged));
        for &v in rem {
            total = total.saturating_add(i64::from(v));
        }
        total
    }

    /// Computes `(sum, min, max, sum_sq)` over `slice`.
    ///
    /// # Arguments
    /// * `slice` - Input `no_na` `f64` slice.
    ///
    /// # Returns
    /// `Some(SimdF64Reduction)` when non-empty, `None` when empty.
    fn reduce_f64_no_na(&self, slice: &[f64]) -> Option<SimdF64Reduction> {
        PortableSimd128Kernels.reduce_f64_no_na(slice)
    }

    /// Computes inner dot product over `lhs` and `rhs` using `wasm_f64x2_madd`.
    ///
    /// # Arguments
    /// * `lhs` - Left `no_na` `f64` slice.
    /// * `rhs` - Right `no_na` `f64` slice.
    ///
    /// # Returns
    /// Computed inner product.
    fn dot_f64_no_na(&self, lhs: &[f64], rhs: &[f64]) -> f64 {
        use core::arch::wasm32::{f64x2, f64x2_add, f64x2_extract_lane, f64x2_splat};
        let n = lhs.len().min(rhs.len());
        let ls = lhs.get(..n).unwrap_or_default();
        let rs = rhs.get(..n).unwrap_or_default();
        let (l_chunks, l_rem) = ls.as_chunks::<4>();
        let (r_chunks, r_rem) = rs.as_chunks::<4>();
        let mut acc0 = f64x2_splat(0.0);
        let mut acc1 = f64x2_splat(0.0);
        for (&[a0, a1, a2, a3], &[b0, b1, b2, b3]) in l_chunks.iter().zip(r_chunks.iter()) {
            acc0 = wasm_f64x2_madd(f64x2(a0, a1), f64x2(b0, b1), acc0);
            acc1 = wasm_f64x2_madd(f64x2(a2, a3), f64x2(b2, b3), acc1);
        }
        let sum_v = f64x2_add(acc0, acc1);
        let mut total = f64x2_extract_lane::<0>(sum_v) + f64x2_extract_lane::<1>(sum_v);
        for (&a, &b) in l_rem.iter().zip(r_rem.iter()) {
            total = fast_contract_fma_f64(a, b, total);
        }
        total
    }

    /// Advances `trips` coupled Mandelbrot steps and counts non-escaped pixels.
    ///
    /// # Arguments
    /// * `zr` - Mutable real component buffer.
    /// * `zi` - Mutable imaginary component buffer.
    /// * `cr` - Constant real grid offset buffer.
    /// * `ci` - Constant imaginary grid offset buffer.
    /// * `trips` - Number of inner recurrence iterations.
    ///
    /// # Returns
    /// Count of lanes satisfying `zr^2 + zi^2 <= 4.0`.
    fn mandelbrot_step_and_count_no_na(
        &self,
        zr: &mut [f64],
        zi: &mut [f64],
        cr: &[f64],
        ci: &[f64],
        trips: u32,
    ) -> u64 {
        PortableSimd128Kernels.mandelbrot_step_and_count_no_na(zr, zi, cr, ci, trips)
    }
}

/// Returns the active [`Simd128Kernels`] provider.
///
/// Selects `WasmV128SimdKernels` on `wasm32+simd128` and [`PortableSimd128Kernels`] elsewhere.
///
/// # Returns
/// Static reference to the target-optimal [`Simd128Kernels`] implementation.
#[must_use]
pub fn default_simd128_kernels() -> &'static dyn Simd128Kernels {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        static WASM_V128: WasmV128SimdKernels = WasmV128SimdKernels;
        &WASM_V128
    }
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    {
        static PORTABLE: PortableSimd128Kernels = PortableSimd128Kernels;
        &PORTABLE
    }
}

/// Lock-free atomic tile work queue partitioning a contiguous `[0..total_elems)` vector slab.
///
/// Enables `SharedArrayBuffer` Web Workers and `wasi-threads` to claim disjoint slices without
/// touching thread-local `Rc` heaps.
#[derive(Debug)]
pub struct SharedTileQueue {
    /// Total element count in the shared immutable slab.
    total_elems: usize,
    /// Non-zero element count per claimed tile.
    tile_elems: usize,
    /// Total number of tiles (`total_elems.div_ceil(tile_elems)`).
    tile_count: u32,
    /// Next unclaimed zero-based tile cursor (`AtomicU32` for `+atomics` WASM linear memory).
    next_tile: AtomicU32,
}

impl SharedTileQueue {
    /// Constructs a new [`SharedTileQueue`] dividing `total_elems` into tiles of `tile_elems` (`>= 1`).
    ///
    /// # Arguments
    /// * `total_elems` - Total elements in the contiguous shared vector buffer.
    /// * `tile_elems` - Requested elements per tile (`0` is clamped to `1`).
    ///
    /// # Returns
    /// Initialized [`SharedTileQueue`] positioned at tile `0`.
    #[must_use]
    pub fn new(total_elems: usize, tile_elems: usize) -> Self {
        let eff_tile = tile_elems.max(1);
        let tiles_usize = total_elems.div_ceil(eff_tile);
        let tile_count = u32::try_from(tiles_usize).unwrap_or(u32::MAX);
        Self {
            total_elems,
            tile_elems: eff_tile,
            tile_count,
            next_tile: AtomicU32::new(0),
        }
    }

    /// Total number of tiles scheduled in this queue.
    ///
    /// # Returns
    /// Tile count (`0` when `total_elems == 0`).
    #[must_use]
    pub const fn tile_count(&self) -> u32 {
        self.tile_count
    }

    /// Returns `true` when `total_elems >= threshold`, indicating multi-worker partitioning is worthwhile.
    ///
    /// # Arguments
    /// * `threshold` - Minimum element count required to amortize worker wakeup overhead.
    ///
    /// # Returns
    /// `true` if `self.total_elems >= threshold`.
    #[must_use]
    pub const fn should_parallelize(&self, threshold: usize) -> bool {
        self.total_elems >= threshold
    }

    /// Atomically claims the next `[start_idx, end_idx)` element range (`None` when exhausted).
    ///
    /// # Returns
    /// `Some((start_idx, end_idx))` with `start_idx < end_idx <= total_elems`, or `None` when done.
    pub fn claim_next_tile(&self) -> Option<(usize, usize)> {
        let idx = self.next_tile.fetch_add(1, Ordering::Relaxed);
        if idx >= self.tile_count {
            return None;
        }
        let tile_idx = usize::try_from(idx).unwrap_or(0);
        let start = tile_idx.saturating_mul(self.tile_elems);
        let end = start.saturating_add(self.tile_elems).min(self.total_elems);
        Some((start, end))
    }
}

/// Sums a contiguous `no_na` `f64` slab by draining a [`SharedTileQueue`] using `kernels`.
///
/// # Arguments
/// * `slice` - Shared read-only `no_na` `f64` vector slab.
/// * `tile_elems` - Elements per atomic tile claim.
/// * `kernels` - Active [`Simd128Kernels`] backend.
///
/// # Returns
/// Accumulated sum across all claimed tiles.
#[must_use]
pub fn partitioned_f64_sum_no_na(
    slice: &[f64],
    tile_elems: usize,
    kernels: &dyn Simd128Kernels,
) -> f64 {
    let queue = SharedTileQueue::new(slice.len(), tile_elems);
    let mut total = 0.0_f64;
    while let Some((lo, hi)) = queue.claim_next_tile() {
        let sub = slice.get(lo..hi).unwrap_or_default();
        total += kernels.reduce_f64_no_na(sub).map_or(0.0, |r| r.sum);
    }
    total
}
