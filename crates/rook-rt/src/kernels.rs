// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cross-platform `NA_real_` and checked `NA_integer_` kernels (`rook-rt::kernels`).
//!
//! Enforces deterministic `NA_real_` (`1954`) vs `NaN` propagation across `aarch64` and `x86_64`.

use rook_core::{CANONICAL_NAN_BITS, IntegerOverflow, NA_REAL_BITS, RDouble, RInteger};

/// R warning message emitted when checked 32-bit integer arithmetic overflows into `NA_integer_`.
pub const INT_OVERFLOW_WARNING: &str = "NAs produced by integer overflow";

/// R warning message emitted when math domain operations (`sqrt(-1)`, `log(-1)`) produce `NaN`.
pub const NAN_PRODUCED_WARNING: &str = "NaNs produced";

/// R warning message emitted when recycled binary vector lengths are not an exact integer multiple.
pub const RECYCLE_LENGTH_WARNING: &str =
    "longer object length is not a multiple of shorter object length";

/// `#[repr(C)]` result returned by checked 32-bit `extern "C"` integer kernels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CheckedI32Result {
    /// Resulting raw 32-bit R integer (`i32::MIN` == `NA_integer_`).
    pub value: i32,
    /// `true` iff finite operands overflowed `[-2147483647, 2147483647]` into `NA_integer_`.
    pub overflowed: bool,
}

/// `#[repr(C)]` result returned by IEEE-754 `f64` math kernels that may produce domain `NaN`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct F64KernelResult {
    /// Resulting raw 64-bit IEEE-754 bit pattern.
    pub bits: u64,
    /// `true` iff a finite input produced a fresh domain `NaN` (`"NaNs produced"` warning).
    pub nan_produced: bool,
}

/// Supported scalar math opcodes for [`eval_f64_math`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RtMathOp {
    /// Principal square root (`sqrt`).
    Sqrt,
    /// Natural logarithm (`log`).
    Log,
    /// Exponential (`exp`).
    Exp,
    /// Sine (`sin`).
    Sin,
    /// Cosine (`cos`).
    Cos,
    /// Absolute value (`abs`).
    Abs,
    /// Floor (`floor`).
    Floor,
    /// Ceiling (`ceiling`).
    Ceiling,
    /// Truncation toward zero (`trunc`).
    Trunc,
}

/// Warning metadata returned alongside recycled vector arithmetic kernels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VectorKernelWarnings {
    /// `true` when the longer input length was not a multiple of the shorter non-zero length.
    pub non_multiple_recycle: bool,
    /// `true` when integer overflow or math domain `NaN` occurred on at least one lane.
    pub domain_or_overflow: bool,
}

/// Returns the exact 64-bit IEEE-754 `NA_real_` bit pattern (`0x7ff8_0000_0000_07a2`).
///
/// # Returns
/// [`NA_REAL_BITS`].
#[must_use]
pub const extern "C" fn rook_rt_na_real_bits() -> u64 {
    NA_REAL_BITS
}

/// Returns the canonical 64-bit IEEE-754 quiet `NaN` bit pattern (`0x7ff8_0000_0000_0000`).
///
/// # Returns
/// [`CANONICAL_NAN_BITS`].
#[must_use]
pub const extern "C" fn rook_rt_nan_bits() -> u64 {
    CANONICAL_NAN_BITS
}

/// `extern "C"` predicate returning `true` iff `bits` carries R's `NA_real_` payload (`1954`).
///
/// # Arguments
/// * `bits` - Raw 64-bit IEEE-754 `double` bits.
///
/// # Returns
/// `true` for `NA_real_`, `false` for `NaN` and non-NaN numbers.
#[must_use]
pub const extern "C" fn rook_rt_is_na_real(bits: u64) -> bool {
    RDouble::from_raw_bits(bits).is_na_real()
}

/// `extern "C"` predicate returning `true` iff `bits` is an IEEE `NaN` other than `NA_real_` (`is.nan`).
///
/// # Arguments
/// * `bits` - Raw 64-bit IEEE-754 `double` bits.
///
/// # Returns
/// `true` for non-`NA_real_` `NaN`, `false` for `NA_real_` and non-NaN numbers.
#[must_use]
pub const extern "C" fn rook_rt_is_nan_not_na(bits: u64) -> bool {
    RDouble::from_raw_bits(bits).is_nan_not_na()
}

/// `extern "C"` predicate returning `true` iff `bits` is either `NA_real_` or `NaN` (`is.na`).
///
/// # Arguments
/// * `bits` - Raw 64-bit IEEE-754 `double` bits.
///
/// # Returns
/// `true` for `NA_real_` and `NaN`, `false` otherwise.
#[must_use]
pub const extern "C" fn rook_rt_is_na_or_nan(bits: u64) -> bool {
    RDouble::from_raw_bits(bits).is_na_or_nan()
}

/// Deterministic cross-platform `f64` addition (`lhs + rhs`) with `NA_real_` > `NaN` priority.
///
/// # Arguments
/// * `lhs_bits` - Left-hand raw IEEE-754 `u64` bits.
/// * `rhs_bits` - Right-hand raw IEEE-754 `u64` bits.
///
/// # Returns
/// Resulting raw IEEE-754 `u64` bits.
#[must_use]
pub extern "C" fn rook_rt_f64_add(lhs_bits: u64, rhs_bits: u64) -> u64 {
    RDouble::from_raw_bits(lhs_bits)
        .r_add(RDouble::from_raw_bits(rhs_bits))
        .to_bits()
}

/// Deterministic cross-platform `f64` subtraction (`lhs - rhs`) with `NA_real_` > `NaN` priority.
///
/// # Arguments
/// * `lhs_bits` - Left-hand raw IEEE-754 `u64` bits.
/// * `rhs_bits` - Right-hand raw IEEE-754 `u64` bits.
///
/// # Returns
/// Resulting raw IEEE-754 `u64` bits.
#[must_use]
pub extern "C" fn rook_rt_f64_sub(lhs_bits: u64, rhs_bits: u64) -> u64 {
    RDouble::from_raw_bits(lhs_bits)
        .r_sub(RDouble::from_raw_bits(rhs_bits))
        .to_bits()
}

/// Deterministic cross-platform `f64` multiplication (`lhs * rhs`) with `NA_real_` > `NaN` priority.
///
/// # Arguments
/// * `lhs_bits` - Left-hand raw IEEE-754 `u64` bits.
/// * `rhs_bits` - Right-hand raw IEEE-754 `u64` bits.
///
/// # Returns
/// Resulting raw IEEE-754 `u64` bits.
#[must_use]
pub extern "C" fn rook_rt_f64_mul(lhs_bits: u64, rhs_bits: u64) -> u64 {
    RDouble::from_raw_bits(lhs_bits)
        .r_mul(RDouble::from_raw_bits(rhs_bits))
        .to_bits()
}

/// Deterministic cross-platform `f64` division (`lhs / rhs`) with `NA_real_` > `NaN` priority.
///
/// # Arguments
/// * `lhs_bits` - Numerator raw IEEE-754 `u64` bits.
/// * `rhs_bits` - Denominator raw IEEE-754 `u64` bits.
///
/// # Returns
/// Resulting raw IEEE-754 `u64` bits.
#[must_use]
pub extern "C" fn rook_rt_f64_div(lhs_bits: u64, rhs_bits: u64) -> u64 {
    RDouble::from_raw_bits(lhs_bits)
        .r_div(RDouble::from_raw_bits(rhs_bits))
        .to_bits()
}

/// Deterministic cross-platform `f64` exponentiation (`lhs ^ rhs`), honoring R's IEEE-754
/// `x ^ 0 == 1.0` and `1.0 ^ y == 1.0` rules (even when the other operand is `NA_real_` or `NaN`).
///
/// # Arguments
/// * `lhs_bits` - Base raw IEEE-754 `u64` bits.
/// * `rhs_bits` - Exponent raw IEEE-754 `u64` bits.
///
/// # Returns
/// Resulting raw IEEE-754 `u64` bits.
#[must_use]
pub extern "C" fn rook_rt_f64_pow(lhs_bits: u64, rhs_bits: u64) -> u64 {
    let lhs = RDouble::from_raw_bits(lhs_bits);
    let rhs = RDouble::from_raw_bits(rhs_bits);
    if !rhs.is_na_or_nan() && rhs.to_f64() == 0.0 {
        return RDouble::ONE.to_bits();
    }
    if lhs.to_bits() == RDouble::ONE.to_bits() {
        return RDouble::ONE.to_bits();
    }
    if lhs.is_na_real() || rhs.is_na_real() {
        return NA_REAL_BITS;
    }
    if lhs.is_nan_not_na() || rhs.is_nan_not_na() {
        return CANONICAL_NAN_BITS;
    }
    RDouble::from_f64(lhs.to_f64().powf(rhs.to_f64())).to_bits()
}

/// Deterministic cross-platform `f64` floor quotient (`lhs %/% rhs`).
///
/// # Arguments
/// * `lhs_bits` - Dividend raw IEEE-754 `u64` bits.
/// * `rhs_bits` - Divisor raw IEEE-754 `u64` bits.
///
/// # Returns
/// Floor quotient raw IEEE-754 `u64` bits.
#[must_use]
pub extern "C" fn rook_rt_f64_idiv(lhs_bits: u64, rhs_bits: u64) -> u64 {
    let q = RDouble::from_raw_bits(rook_rt_f64_div(lhs_bits, rhs_bits));
    if q.is_na_or_nan() || q.is_infinite() {
        q.to_bits()
    } else {
        RDouble::from_f64(q.to_f64().floor()).to_bits()
    }
}

/// Deterministic cross-platform `f64` R floor modulo (`lhs %% rhs`).
///
/// # Arguments
/// * `lhs_bits` - Dividend raw IEEE-754 `u64` bits.
/// * `rhs_bits` - Modulus raw IEEE-754 `u64` bits.
///
/// # Returns
/// Remainder raw IEEE-754 `u64` bits matching the sign of `rhs`.
#[must_use]
pub extern "C" fn rook_rt_f64_mod(lhs_bits: u64, rhs_bits: u64) -> u64 {
    let lhs = RDouble::from_raw_bits(lhs_bits);
    let rhs = RDouble::from_raw_bits(rhs_bits);
    if lhs.is_na_real() || rhs.is_na_real() {
        return NA_REAL_BITS;
    }
    if lhs.is_nan_not_na() || rhs.is_nan_not_na() {
        return CANONICAL_NAN_BITS;
    }
    if rhs.to_f64() == 0.0 || lhs.is_infinite() {
        return CANONICAL_NAN_BITS;
    }
    if rhs.is_infinite() {
        return lhs.to_bits();
    }
    let a = lhs.to_f64();
    let b = rhs.to_f64();
    let r = (a / b).floor().mul_add(-b, a);
    RDouble::from_f64(r).to_bits()
}

/// Deterministic cross-platform `f64` unary negation (`-x`), preserving `NA_real_` vs `NaN`.
///
/// # Arguments
/// * `bits` - Operand raw IEEE-754 `u64` bits.
///
/// # Returns
/// Negated raw IEEE-754 `u64` bits.
#[must_use]
pub extern "C" fn rook_rt_f64_neg(bits: u64) -> u64 {
    RDouble::from_raw_bits(bits).r_neg().to_bits()
}

/// Evaluates unary math operation `op` on `bits`, preserving `NA_real_` vs `NaN` and reporting
/// fresh domain `NaN`s (such as `sqrt(-1.0)` or `log(-1.0)`).
///
/// # Arguments
/// * `op` - [`RtMathOp`] opcode.
/// * `bits` - Input raw IEEE-754 `u64` bits.
///
/// # Returns
/// [`F64KernelResult`] carrying the normalized output bits and `nan_produced` warning flag.
#[must_use]
pub fn eval_f64_math(op: RtMathOp, bits: u64) -> F64KernelResult {
    let x = RDouble::from_raw_bits(bits);
    if x.is_na_real() {
        return F64KernelResult {
            bits: NA_REAL_BITS,
            nan_produced: false,
        };
    }
    if x.is_nan_not_na() {
        return F64KernelResult {
            bits: CANONICAL_NAN_BITS,
            nan_produced: false,
        };
    }
    let fv = x.to_f64();
    let raw_out = match op {
        RtMathOp::Sqrt => fv.sqrt(),
        RtMathOp::Log => fv.ln(),
        RtMathOp::Exp => fv.exp(),
        RtMathOp::Sin => fv.sin(),
        RtMathOp::Cos => fv.cos(),
        RtMathOp::Abs => fv.abs(),
        RtMathOp::Floor => fv.floor(),
        RtMathOp::Ceiling => fv.ceil(),
        RtMathOp::Trunc => fv.trunc(),
    };
    let out = RDouble::from_f64(raw_out);
    F64KernelResult {
        bits: out.to_bits(),
        nan_produced: out.is_nan_not_na(),
    }
}

/// `extern "C"` square-root fallback kernel (`sqrt`).
///
/// # Arguments
/// * `bits` - Input raw IEEE-754 `u64` bits.
///
/// # Returns
/// [`F64KernelResult`].
#[must_use]
pub extern "C" fn rook_rt_f64_sqrt(bits: u64) -> F64KernelResult {
    eval_f64_math(RtMathOp::Sqrt, bits)
}

/// `extern "C"` natural-logarithm fallback kernel (`log`).
///
/// # Arguments
/// * `bits` - Input raw IEEE-754 `u64` bits.
///
/// # Returns
/// [`F64KernelResult`].
#[must_use]
pub extern "C" fn rook_rt_f64_log(bits: u64) -> F64KernelResult {
    eval_f64_math(RtMathOp::Log, bits)
}

/// `extern "C"` checked 32-bit R integer addition (`lhs + rhs`, `i32::MIN` == `NA_integer_`).
///
/// # Arguments
/// * `lhs` - Left-hand raw 32-bit R integer.
/// * `rhs` - Right-hand raw 32-bit R integer.
///
/// # Returns
/// [`CheckedI32Result`] with `overflowed = true` iff finite operands overflowed into `NA_integer_`.
#[must_use]
pub extern "C" fn rook_rt_i32_add(lhs: i32, rhs: i32) -> CheckedI32Result {
    let (res, ov) = RInteger::from_raw_abi(lhs).checked_r_add(RInteger::from_raw_abi(rhs));
    CheckedI32Result {
        value: res.raw_abi(),
        overflowed: ov == IntegerOverflow::OverflowToNa,
    }
}

/// `extern "C"` checked 32-bit R integer subtraction (`lhs - rhs`, `i32::MIN` == `NA_integer_`).
///
/// # Arguments
/// * `lhs` - Left-hand raw 32-bit R integer.
/// * `rhs` - Right-hand raw 32-bit R integer.
///
/// # Returns
/// [`CheckedI32Result`] with `overflowed = true` iff finite operands overflowed into `NA_integer_`.
#[must_use]
pub extern "C" fn rook_rt_i32_sub(lhs: i32, rhs: i32) -> CheckedI32Result {
    let (res, ov) = RInteger::from_raw_abi(lhs).checked_r_sub(RInteger::from_raw_abi(rhs));
    CheckedI32Result {
        value: res.raw_abi(),
        overflowed: ov == IntegerOverflow::OverflowToNa,
    }
}

/// `extern "C"` checked 32-bit R integer multiplication (`lhs * rhs`, `i32::MIN` == `NA_integer_`).
///
/// # Arguments
/// * `lhs` - Left-hand raw 32-bit R integer.
/// * `rhs` - Right-hand raw 32-bit R integer.
///
/// # Returns
/// [`CheckedI32Result`] with `overflowed = true` iff finite operands overflowed into `NA_integer_`.
#[must_use]
pub extern "C" fn rook_rt_i32_mul(lhs: i32, rhs: i32) -> CheckedI32Result {
    let (res, ov) = RInteger::from_raw_abi(lhs).checked_r_mul(RInteger::from_raw_abi(rhs));
    CheckedI32Result {
        value: res.raw_abi(),
        overflowed: ov == IntegerOverflow::OverflowToNa,
    }
}

/// `extern "C"` 32-bit R floor integer division (`lhs %/% rhs`, `0` divisor -> `NA_integer_`).
///
/// # Arguments
/// * `lhs` - Dividend raw 32-bit R integer.
/// * `rhs` - Divisor raw 32-bit R integer.
///
/// # Returns
/// Floor quotient raw `i32` (`i32::MIN` when either operand is `NA` or `rhs == 0`).
#[must_use]
pub extern "C" fn rook_rt_i32_idiv(lhs: i32, rhs: i32) -> i32 {
    RInteger::from_raw_abi(lhs)
        .r_div_floor(RInteger::from_raw_abi(rhs))
        .raw_abi()
}

/// `extern "C"` 32-bit R floor modulo (`lhs %% rhs`, `0` modulus -> `NA_integer_`).
///
/// # Arguments
/// * `lhs` - Dividend raw 32-bit R integer.
/// * `rhs` - Modulus raw 32-bit R integer.
///
/// # Returns
/// Remainder raw `i32` (`i32::MIN` when either operand is `NA` or `rhs == 0`).
#[must_use]
pub extern "C" fn rook_rt_i32_mod(lhs: i32, rhs: i32) -> i32 {
    RInteger::from_raw_abi(lhs)
        .r_mod_floor(RInteger::from_raw_abi(rhs))
        .raw_abi()
}

/// `extern "C"` 32-bit R unary integer negation (`-x`, preserving `NA_integer_`).
///
/// # Arguments
/// * `val` - Raw 32-bit R integer.
///
/// # Returns
/// Negated raw `i32`.
#[must_use]
pub const extern "C" fn rook_rt_i32_neg(val: i32) -> i32 {
    RInteger::from_raw_abi(val).r_neg().raw_abi()
}

/// Evaluates recycled vector `RDouble` addition (`lhs + rhs`), honoring R's zero-length rule
/// (`numeric(0) + x == numeric(0)` without recycling warning) and non-multiple warning flag.
///
/// # Arguments
/// * `lhs` - Left-hand [`RDouble`] slice.
/// * `rhs` - Right-hand [`RDouble`] slice.
///
/// # Returns
/// `(output_vec, VectorKernelWarnings)`.
#[must_use]
pub fn vec_f64_add_recycled(
    lhs: &[RDouble],
    rhs: &[RDouble],
) -> (Vec<RDouble>, VectorKernelWarnings) {
    if lhs.is_empty() || rhs.is_empty() {
        return (
            Vec::new(),
            VectorKernelWarnings {
                non_multiple_recycle: false,
                domain_or_overflow: false,
            },
        );
    }
    let out_len = lhs.len().max(rhs.len());
    let short_len = lhs.len().min(rhs.len());
    let non_multiple = out_len.checked_rem(short_len).unwrap_or(0) != 0;
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let li = idx.checked_rem(lhs.len()).unwrap_or(0);
        let ri = idx.checked_rem(rhs.len()).unwrap_or(0);
        let lv = lhs.get(li).copied().unwrap_or(RDouble::NA);
        let rv = rhs.get(ri).copied().unwrap_or(RDouble::NA);
        out.push(lv.r_add(rv));
    }
    (
        out,
        VectorKernelWarnings {
            non_multiple_recycle: non_multiple,
            domain_or_overflow: false,
        },
    )
}

/// Evaluates recycled checked `RInteger` addition (`lhs + rhs`), tracking both non-multiple
/// recycling and signed 32-bit integer overflow warnings.
///
/// # Arguments
/// * `lhs` - Left-hand [`RInteger`] slice.
/// * `rhs` - Right-hand [`RInteger`] slice.
///
/// # Returns
/// `(output_vec, VectorKernelWarnings)`.
#[must_use]
pub fn vec_i32_add_recycled(
    lhs: &[RInteger],
    rhs: &[RInteger],
) -> (Vec<RInteger>, VectorKernelWarnings) {
    if lhs.is_empty() || rhs.is_empty() {
        return (
            Vec::new(),
            VectorKernelWarnings {
                non_multiple_recycle: false,
                domain_or_overflow: false,
            },
        );
    }
    let out_len = lhs.len().max(rhs.len());
    let short_len = lhs.len().min(rhs.len());
    let non_multiple = out_len.checked_rem(short_len).unwrap_or(0) != 0;
    let mut overflowed = false;
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let li = idx.checked_rem(lhs.len()).unwrap_or(0);
        let ri = idx.checked_rem(rhs.len()).unwrap_or(0);
        let lv = lhs.get(li).copied().unwrap_or(RInteger::NA);
        let rv = rhs.get(ri).copied().unwrap_or(RInteger::NA);
        let (sum, ov) = lv.checked_r_add(rv);
        if ov == IntegerOverflow::OverflowToNa {
            overflowed = true;
        }
        out.push(sum);
    }
    (
        out,
        VectorKernelWarnings {
            non_multiple_recycle: non_multiple,
            domain_or_overflow: overflowed,
        },
    )
}

/// Compile-time C-ABI size and alignment verification for kernel return aggregates (`SysV`, `Win64`, `AAPCS64`).
const _: () = {
    assert!(core::mem::size_of::<CheckedI32Result>() == 8);
    assert!(core::mem::align_of::<CheckedI32Result>() == 4);
    assert!(core::mem::size_of::<F64KernelResult>() == 16);
    assert!(core::mem::align_of::<F64KernelResult>() == 8);
};
