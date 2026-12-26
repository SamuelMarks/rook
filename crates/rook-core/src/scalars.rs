// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room strongly-typed R scalar domain primitives (`rook-core::scalars`).
//!
//! Models R's exact scalar value semantics in safe, strongly-typed Rust:
//! - [`RLogical`]: Kleene three-valued logic (`FALSE`, `TRUE`, `NA`).
//! - [`RInteger`]: 32-bit signed integer reserving `i32::MIN` as `NA_integer_` with checked overflow.
//! - [`RDouble`]: IEEE-754 binary64 bit representation distinguishing `NA_real_` (payload `1954`,
//!   `0x7ff8_0000_0000_07a2`) from quiet `NaN` with deterministic cross-platform propagation.
//! - [`RComplex`]: Complex pair of [`RDouble`] components propagating `NA_complex_`.
//! - [`RRaw`]: Unsigned 8-bit raw byte scalar (`0x00..=0xff`).
//! - [`InternedStr`]: Character scalar distinguishing `NA_character_` from interned `"NA"`.

use core::fmt;
use rook_source::SymbolId;

/// Exact IEEE-754 binary64 bit pattern for R's `NA_real_` (quiet `NaN` with low word `1954` = `0x7a2`).
pub const NA_REAL_BITS: u64 = 0x7ff8_0000_0000_07a2;

/// Canonical IEEE-754 binary64 positive quiet `NaN` bit pattern (`0x7ff8_0000_0000_0000`).
pub const CANONICAL_NAN_BITS: u64 = 0x7ff8_0000_0000_0000;

/// Multiply-add lowering policy distinguishing single-rounded hardware `FMA` from IEEE-contracted
/// `(a * b) + c` on targets (such as WebAssembly MVP / `SIMD128`) that lack hardware scalar `fma`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FmaLoweringPolicy {
    /// Hardware single-rounded `f64::mul_add(a, b, c)` (`aarch64` or `x86_64` with `+fma`).
    HardwareSingleRounded,
    /// Contracted `(a * b) + c` avoiding software `libm::fma` emulation on `wasm32` / `wasm64`.
    ContractedMulAdd,
}

impl FmaLoweringPolicy {
    /// Selects the optimal [`FmaLoweringPolicy`] for `(is_wasm, has_hardware_fma)`.
    ///
    /// # Arguments
    /// * `is_wasm` - `true` when targeting `wasm32` or `wasm64` without single-rounded scalar `fma`.
    /// * `has_hardware_fma` - `true` when the target ISA provides single-instruction hardware `fma`.
    ///
    /// # Returns
    /// [`FmaLoweringPolicy::HardwareSingleRounded`] when `!is_wasm && has_hardware_fma`, else [`FmaLoweringPolicy::ContractedMulAdd`].
    #[must_use]
    pub const fn for_target_capabilities(is_wasm: bool, has_hardware_fma: bool) -> Self {
        if !is_wasm && has_hardware_fma {
            Self::HardwareSingleRounded
        } else {
            Self::ContractedMulAdd
        }
    }

    /// Detects the active host compile-time [`FmaLoweringPolicy`].
    ///
    /// # Returns
    /// Compile-time [`FmaLoweringPolicy`].
    #[must_use]
    pub const fn host() -> Self {
        Self::for_target_capabilities(
            cfg!(any(target_arch = "wasm32", target_arch = "wasm64")),
            cfg!(any(target_arch = "aarch64", target_feature = "fma")),
        )
    }

    /// Evaluates `a * b + c` according to this [`FmaLoweringPolicy`].
    ///
    /// # Arguments
    /// * `a` - First multiplicative `f64` factor.
    /// * `b` - Second multiplicative `f64` factor.
    /// * `c` - Additive `f64` term.
    ///
    /// # Returns
    /// Computed `a * b + c` result.
    #[inline]
    #[must_use]
    #[allow(
        clippy::suboptimal_flops,
        reason = "ContractedMulAdd intentionally lowers to vectorizable f64.mul + f64.add without software libm::fma on WASM"
    )]
    pub fn eval_f64(self, a: f64, b: f64, c: f64) -> f64 {
        match self {
            Self::HardwareSingleRounded => a.mul_add(b, c),
            Self::ContractedMulAdd => (a * b) + c,
        }
    }
}

/// Evaluates throughput-critical `a * b + c` using [`FmaLoweringPolicy::host`] (hardware `fmadd` on
/// `aarch64` / `x86_64+fma`, vectorizable `f64.mul` + `f64.add` without software `libm::fma` on WASM).
///
/// # Arguments
/// * `a` - First multiplicative `f64` factor.
/// * `b` - Second multiplicative `f64` factor.
/// * `c` - Additive `f64` term.
///
/// # Returns
/// Computed `a * b + c` value.
#[inline]
#[must_use]
pub fn fast_contract_fma_f64(a: f64, b: f64, c: f64) -> f64 {
    FmaLoweringPolicy::host().eval_f64(a, b, c)
}

/// Low 32-bit payload marker (`1954`) identifying `NA_real_` among IEEE-754 `NaN` bit patterns.
const NA_REAL_LOW_WORD: u64 = 1954;

/// Low 32-bit mask (`0xffff_ffff`).
const LOW_WORD_MASK: u64 = 0xffff_ffff;

/// Kleene three-valued R logical scalar (`FALSE`, `TRUE`, `NA`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RLogical {
    /// Logical `FALSE` (`0`).
    False = 0,
    /// Logical `TRUE` (`1`).
    True = 1,
    /// Missing logical value `NA` (`2` in 1-byte `rook` ABI).
    Na = 2,
}

impl RLogical {
    /// Encodes this [`RLogical`] into its 1-byte `rook_ext.h` C23 ABI code (`0 = FALSE`, `1 = TRUE`, `2 = NA`).
    ///
    /// # Returns
    /// Raw 1-byte C23 ABI code.
    #[must_use]
    pub const fn to_ffi_u8(self) -> u8 {
        match self {
            Self::False => 0,
            Self::True => 1,
            Self::Na => 2,
        }
    }

    /// Decodes a 1-byte `rook_ext.h` C23 ABI code into [`RLogical`] (`0 -> FALSE`, `1 -> TRUE`, `>= 2 -> NA`).
    ///
    /// # Arguments
    /// * `code` - Raw 1-byte logical code from C23 FFI.
    ///
    /// # Returns
    /// Decoded [`RLogical`].
    #[must_use]
    pub const fn from_ffi_u8(code: u8) -> Self {
        match code {
            0 => Self::False,
            1 => Self::True,
            _ => Self::Na,
        }
    }

    /// Encodes this [`RLogical`] into the 32-bit compatibility integer convention (`0`, `1`, `i32::MIN`).
    ///
    /// # Returns
    /// Signed 32-bit logical integer (`0 = FALSE`, `1 = TRUE`, `i32::MIN = NA_LOGICAL`).
    #[must_use]
    pub const fn to_compat_i32(self) -> i32 {
        match self {
            Self::False => 0,
            Self::True => 1,
            Self::Na => i32::MIN,
        }
    }

    /// Decodes a 32-bit compatibility integer (`0 -> FALSE`, `i32::MIN -> NA`, non-zero -> `TRUE`) into [`RLogical`].
    ///
    /// # Arguments
    /// * `raw` - Signed 32-bit logical word.
    ///
    /// # Returns
    /// Decoded [`RLogical`].
    #[must_use]
    pub const fn from_compat_i32(raw: i32) -> Self {
        if raw == i32::MIN {
            Self::Na
        } else if raw == 0 {
            Self::False
        } else {
            Self::True
        }
    }
    /// Converts a Rust `bool` into [`RLogical::True`] or [`RLogical::False`].
    ///
    /// # Arguments
    /// * `value` - Non-missing boolean value.
    ///
    /// # Returns
    /// [`RLogical::True`] when `value` is `true`, otherwise [`RLogical::False`].
    #[must_use]
    pub const fn from_bool(value: bool) -> Self {
        if value { Self::True } else { Self::False }
    }

    /// Converts this [`RLogical`] into `Option<bool>` (`None` for [`RLogical::Na`]).
    ///
    /// # Returns
    /// `Some(true)`, `Some(false)`, or `None` when missing (`NA`).
    #[must_use]
    pub const fn to_opt_bool(self) -> Option<bool> {
        match self {
            Self::False => Some(false),
            Self::True => Some(true),
            Self::Na => None,
        }
    }

    /// Returns `true` iff `self == RLogical::True` (`isTRUE` scalar semantics).
    ///
    /// # Returns
    /// `true` only for [`RLogical::True`].
    #[must_use]
    pub const fn is_true(self) -> bool {
        matches!(self, Self::True)
    }

    /// Returns `true` iff `self == RLogical::False` (`isFALSE` scalar semantics).
    ///
    /// # Returns
    /// `true` only for [`RLogical::False`].
    #[must_use]
    pub const fn is_false(self) -> bool {
        matches!(self, Self::False)
    }

    /// Returns `true` iff `self == RLogical::Na`.
    ///
    /// # Returns
    /// `true` when missing (`NA`), otherwise `false`.
    #[must_use]
    pub const fn is_na(self) -> bool {
        matches!(self, Self::Na)
    }

    /// Evaluates three-valued Kleene negation (`!self`).
    ///
    /// # Returns
    /// `True` for `False`, `False` for `True`, and `Na` for `Na`.
    #[must_use]
    pub const fn kleene_not(self) -> Self {
        match self {
            Self::False => Self::True,
            Self::True => Self::False,
            Self::Na => Self::Na,
        }
    }

    /// Evaluates three-valued Kleene conjunction (`self & rhs`), where `FALSE & NA == FALSE`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand logical operand.
    ///
    /// # Returns
    /// Kleene `AND` result.
    #[must_use]
    pub const fn kleene_and(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            (Self::True | Self::Na, Self::Na) | (Self::Na, Self::True) => Self::Na,
        }
    }

    /// Evaluates three-valued Kleene disjunction (`self | rhs`), where `TRUE | NA == TRUE`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand logical operand.
    ///
    /// # Returns
    /// Kleene `OR` result.
    #[must_use]
    pub const fn kleene_or(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            (Self::False | Self::Na, Self::Na) | (Self::Na, Self::False) => Self::Na,
        }
    }

    /// Evaluates three-valued exclusive-OR (`xor(self, rhs)`), propagating `NA` if either is `NA`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand logical operand.
    ///
    /// # Returns
    /// `Na` if either operand is `Na`, otherwise `True` when operands differ and `False` when equal.
    #[must_use]
    pub const fn kleene_xor(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::Na, _) | (_, Self::Na) => Self::Na,
            (Self::True, Self::False) | (Self::False, Self::True) => Self::True,
            (Self::True, Self::True) | (Self::False, Self::False) => Self::False,
        }
    }

    /// Widens this [`RLogical`] scalar to [`RInteger`] (`FALSE -> 0L`, `TRUE -> 1L`, `NA -> NA_integer_`).
    ///
    /// # Returns
    /// Widened [`RInteger`].
    #[must_use]
    pub const fn to_r_integer(self) -> RInteger {
        match self {
            Self::False => RInteger::ZERO,
            Self::True => RInteger::ONE,
            Self::Na => RInteger::NA,
        }
    }

    /// Widens this [`RLogical`] scalar to [`RDouble`] (`FALSE -> 0.0`, `TRUE -> 1.0`, `NA -> NA_real_`).
    ///
    /// # Returns
    /// Widened [`RDouble`].
    #[must_use]
    pub const fn to_r_double(self) -> RDouble {
        match self {
            Self::False => RDouble::ZERO,
            Self::True => RDouble::ONE,
            Self::Na => RDouble::NA,
        }
    }
}

impl fmt::Display for RLogical {
    /// Formats [`RLogical`] as `"FALSE"`, `"TRUE"`, or `"NA"`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::False => "FALSE",
            Self::True => "TRUE",
            Self::Na => "NA",
        };
        f.write_str(s)
    }
}

/// Indicates whether a checked [`RInteger`] operation stayed within `[-2147483647, 2147483647]`
/// or overflowed into `NA_integer_` (which triggers `"NAs produced by integer overflow"` in R).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntegerOverflow {
    /// Operation stayed in bounds (or propagated an existing `NA_integer_` input without new overflow).
    Exact,
    /// Finite integer operation exceeded `[-2147483647, 2147483647]` and produced `NA_integer_`.
    OverflowToNa,
}

/// Strongly-typed 32-bit R integer scalar guarding `i32::MIN` exclusively as `NA_integer_`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RInteger(
    /// Raw 32-bit integer representation (`i32::MIN` == `NA_integer_`).
    i32,
);

impl RInteger {
    /// Missing integer sentinel `NA_integer_` (`i32::MIN` = `-2_147_483_648`).
    pub const NA: Self = Self(i32::MIN);
    /// Finite integer constant `0L`.
    pub const ZERO: Self = Self(0);
    /// Finite integer constant `1L`.
    pub const ONE: Self = Self(1);
    /// Minimum finite R integer `-2_147_483_647L` (`-i32::MAX`).
    pub const MIN_FINITE: Self = Self(i32::MIN.saturating_add(1));
    /// Maximum finite R integer `2_147_483_647L` (`i32::MAX`).
    pub const MAX_FINITE: Self = Self(i32::MAX);

    /// Constructs a finite [`RInteger`] from `value`, rejecting `i32::MIN` (`NA_integer_`).
    ///
    /// # Arguments
    /// * `value` - Signed 32-bit integer candidate.
    ///
    /// # Returns
    /// `Some(RInteger)` if `value != i32::MIN`, or `None` if `value == i32::MIN`.
    #[must_use]
    pub const fn from_finite_i32(value: i32) -> Option<Self> {
        if value == i32::MIN {
            None
        } else {
            Some(Self(value))
        }
    }

    /// Reconstructs an [`RInteger`] directly from its raw ABI `i32` word (`i32::MIN` -> `NA_integer_`).
    ///
    /// # Arguments
    /// * `raw` - Raw `i32` representation.
    ///
    /// # Returns
    /// Wrapped [`RInteger`].
    #[must_use]
    pub const fn from_raw_abi(raw: i32) -> Self {
        Self(raw)
    }

    /// Returns the raw ABI `i32` word (`i32::MIN` when `self.is_na()`).
    ///
    /// # Returns
    /// Raw `i32` bits.
    #[must_use]
    pub const fn raw_abi(self) -> i32 {
        self.0
    }

    /// Returns `true` if `self` is `NA_integer_` (`i32::MIN`).
    ///
    /// # Returns
    /// `true` when missing, otherwise `false`.
    #[must_use]
    pub const fn is_na(self) -> bool {
        self.0 == i32::MIN
    }

    /// Extracts the finite `i32` value, or `None` when `self` is `NA_integer_`.
    ///
    /// # Returns
    /// `Some(i32)` in `-2_147_483_647..=2_147_483_647`, or `None` for `NA_integer_`.
    #[must_use]
    pub const fn to_finite_i32(self) -> Option<i32> {
        if self.is_na() { None } else { Some(self.0) }
    }

    /// Narrows a wide `i64` arithmetic result into [`RInteger`], flagging `i32::MIN` and out-of-range
    /// values as `(RInteger::NA, IntegerOverflow::OverflowToNa)`.
    ///
    /// # Arguments
    /// * `wide` - Exact `i64` intermediate result.
    ///
    /// # Returns
    /// Pair of narrowed [`RInteger`] and [`IntegerOverflow`] indicator.
    fn from_wide_i64(wide: i64) -> (Self, IntegerOverflow) {
        match i32::try_from(wide) {
            Ok(narrow) if narrow != i32::MIN => (Self(narrow), IntegerOverflow::Exact),
            _ => (Self::NA, IntegerOverflow::OverflowToNa),
        }
    }

    /// Computes checked R integer negation (`-self`).
    ///
    /// Since finite [`RInteger`] values lie in `[-2147483647, 2147483647]`, negation never overflows!
    ///
    /// # Returns
    /// `NA_integer_` if `self.is_na()`, otherwise exact negated [`RInteger`].
    #[must_use]
    pub const fn r_neg(self) -> Self {
        if self.is_na() {
            Self::NA
        } else {
            Self(self.0.wrapping_neg())
        }
    }

    /// Computes checked R integer addition (`self + rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand integer operand.
    ///
    /// # Returns
    /// `(result, IntegerOverflow)` where out-of-range finite sums yield `(NA, OverflowToNa)`.
    #[must_use]
    pub fn checked_r_add(self, rhs: Self) -> (Self, IntegerOverflow) {
        let (Some(a), Some(b)) = (self.to_finite_i32(), rhs.to_finite_i32()) else {
            return (Self::NA, IntegerOverflow::Exact);
        };
        Self::from_wide_i64(i64::from(a).saturating_add(i64::from(b)))
    }

    /// Computes checked R integer subtraction (`self - rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand integer operand.
    ///
    /// # Returns
    /// `(result, IntegerOverflow)` where `-2147483647L - 1L` yields `(NA, OverflowToNa)`.
    #[must_use]
    pub fn checked_r_sub(self, rhs: Self) -> (Self, IntegerOverflow) {
        let (Some(a), Some(b)) = (self.to_finite_i32(), rhs.to_finite_i32()) else {
            return (Self::NA, IntegerOverflow::Exact);
        };
        Self::from_wide_i64(i64::from(a).saturating_sub(i64::from(b)))
    }

    /// Computes checked R integer multiplication (`self * rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand integer operand.
    ///
    /// # Returns
    /// `(result, IntegerOverflow)` where products outside `[-2147483647, 2147483647]` yield `(NA, OverflowToNa)`.
    #[must_use]
    pub fn checked_r_mul(self, rhs: Self) -> (Self, IntegerOverflow) {
        let (Some(a), Some(b)) = (self.to_finite_i32(), rhs.to_finite_i32()) else {
            return (Self::NA, IntegerOverflow::Exact);
        };
        Self::from_wide_i64(i64::from(a).saturating_mul(i64::from(b)))
    }

    /// Computes R's floor integer division (`self %/% rhs`), returning `NA_integer_` on `rhs == 0` or `NA`.
    ///
    /// # Arguments
    /// * `rhs` - Divisor integer operand.
    ///
    /// # Returns
    /// Floor quotient `floor(self / rhs)` or `NA_integer_` when either operand is `NA` or `rhs == 0`.
    #[must_use]
    pub fn r_div_floor(self, rhs: Self) -> Self {
        let (Some(a), Some(b)) = (self.to_finite_i32(), rhs.to_finite_i32()) else {
            return Self::NA;
        };
        if b == 0 {
            return Self::NA;
        }
        let aw = i64::from(a);
        let bw = i64::from(b);
        let q_trunc = aw.checked_div(bw).unwrap_or(0);
        let r_trunc = aw.checked_rem(bw).unwrap_or(0);
        let adjust = r_trunc != 0 && (aw < 0) != (bw < 0);
        let q_floor = if adjust {
            q_trunc.saturating_sub(1)
        } else {
            q_trunc
        };
        Self(i32::try_from(q_floor).unwrap_or(0))
    }

    /// Computes R's floor modulo (`self %% rhs`), matching the sign of `rhs` (`a - (a %/% b) * b`).
    ///
    /// # Arguments
    /// * `rhs` - Modulus integer operand.
    ///
    /// # Returns
    /// Remainder in `[0, rhs)` (when `rhs > 0`) or `(rhs, 0]` (when `rhs < 0`), or `NA_integer_` when `rhs == 0` or `NA`.
    #[must_use]
    pub fn r_mod_floor(self, rhs: Self) -> Self {
        let (Some(a), Some(b)) = (self.to_finite_i32(), rhs.to_finite_i32()) else {
            return Self::NA;
        };
        if b == 0 {
            return Self::NA;
        }
        let aw = i64::from(a);
        let bw = i64::from(b);
        let r_trunc = aw.checked_rem(bw).unwrap_or(0);
        let adjust = r_trunc != 0 && (aw < 0) != (bw < 0);
        let r_floor = if adjust {
            r_trunc.saturating_add(bw)
        } else {
            r_trunc
        };
        Self(i32::try_from(r_floor).unwrap_or(0))
    }

    /// Coerces this [`RInteger`] to [`RLogical`] (`NA -> NA`, `0 -> FALSE`, nonzero -> `TRUE`).
    ///
    /// # Returns
    /// Coerced [`RLogical`].
    #[must_use]
    pub const fn to_r_logical(self) -> RLogical {
        if self.is_na() {
            RLogical::Na
        } else if self.0 == 0 {
            RLogical::False
        } else {
            RLogical::True
        }
    }

    /// Widens this [`RInteger`] losslessly to [`RDouble`] (`NA_integer_ -> NA_real_`).
    ///
    /// # Returns
    /// Exact [`RDouble`] representation.
    #[must_use]
    pub fn to_r_double(self) -> RDouble {
        self.to_finite_i32()
            .map_or(RDouble::NA, RDouble::from_i32_exact)
    }
}

impl fmt::Display for RInteger {
    /// Formats [`RInteger`] as `"NA_integer_"` or `<n>L`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.to_finite_i32() {
            Some(v) => write!(f, "{v}L"),
            None => f.write_str("NA_integer_"),
        }
    }
}

/// Strongly-typed IEEE-754 binary64 R `double` (`numeric`) scalar distinguishing `NA_real_` from `NaN`.
///
/// Stores the raw 64-bit IEEE-754 pattern so `NA_real_` (`0x7ff8_0000_0000_07a2`, payload `1954`)
/// is preserved bit-exactly across platforms, hash tables, and constant folding passes.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RDouble(
    /// Raw IEEE-754 binary64 bit pattern.
    u64,
);

impl RDouble {
    /// Bit-exact `NA_real_` constant (`0x7ff8_0000_0000_07a2`).
    pub const NA: Self = Self(NA_REAL_BITS);
    /// Canonical quiet `NaN` constant (`0x7ff8_0000_0000_0000`, `is.na == TRUE` & `is.nan == TRUE`).
    pub const NAN: Self = Self(CANONICAL_NAN_BITS);
    /// Positive `+0.0` constant.
    pub const ZERO: Self = Self(0.0_f64.to_bits());
    /// Unit `+1.0` constant.
    pub const ONE: Self = Self(1.0_f64.to_bits());
    /// Positive `Inf` constant.
    pub const POS_INF: Self = Self(f64::INFINITY.to_bits());
    /// Negative `-Inf` constant.
    pub const NEG_INF: Self = Self(f64::NEG_INFINITY.to_bits());

    /// Constructs an [`RDouble`] from a host `f64`, normalizing any non-`NA_real_` `NaN` to
    /// [`Self::NAN`] while preserving exact `NA_real_` payload `1954` and `-0.0`.
    ///
    /// # Arguments
    /// * `value` - IEEE-754 `f64` value.
    ///
    /// # Returns
    /// Normalized [`RDouble`].
    #[must_use]
    pub const fn from_f64(value: f64) -> Self {
        Self::from_raw_bits_normalized(value.to_bits())
    }

    /// Constructs an [`RDouble`] from raw IEEE-754 `u64` bits without altering custom `NaN` payloads.
    ///
    /// # Arguments
    /// * `bits` - Raw 64-bit IEEE-754 word.
    ///
    /// # Returns
    /// Exact bit-preserving [`RDouble`].
    #[must_use]
    pub const fn from_raw_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// Normalizes raw IEEE-754 `bits` so `NA_real_` (any `NaN` with low word `1954`) becomes
    /// [`NA_REAL_BITS`] and every other `NaN` becomes [`CANONICAL_NAN_BITS`].
    ///
    /// # Arguments
    /// * `bits` - Raw 64-bit IEEE-754 word.
    ///
    /// # Returns
    /// Canonicalized [`RDouble`].
    #[must_use]
    pub const fn from_raw_bits_normalized(bits: u64) -> Self {
        if f64::from_bits(bits).is_nan() {
            if (bits & LOW_WORD_MASK) == NA_REAL_LOW_WORD {
                Self::NA
            } else {
                Self::NAN
            }
        } else {
            Self(bits)
        }
    }

    /// Converts a signed 32-bit integer losslessly into a finite [`RDouble`].
    ///
    /// # Arguments
    /// * `value` - Signed 32-bit integer (`f64` has 53 bits of significand, so conversion is exact).
    ///
    /// # Returns
    /// Exact finite [`RDouble`].
    #[must_use]
    pub fn from_i32_exact(value: i32) -> Self {
        Self::from_f64(f64::from(value))
    }

    /// Returns the underlying IEEE-754 `u64` bit pattern.
    ///
    /// # Returns
    /// Raw `u64` bits.
    #[must_use]
    pub const fn to_bits(self) -> u64 {
        self.0
    }

    /// Converts this [`RDouble`] into a Rust `f64` preserving its exact IEEE-754 bit pattern.
    ///
    /// # Returns
    /// `f64` with identical `to_bits()`.
    #[must_use]
    pub const fn to_f64(self) -> f64 {
        f64::from_bits(self.0)
    }

    /// Returns `true` iff `self` carries the `NA_real_` payload (`1954`), i.e., `is.na(x) && !is.nan(x)`.
    ///
    /// # Returns
    /// `true` for `NA_real_`, `false` for `NaN` and non-NaN numbers.
    #[must_use]
    pub const fn is_na_real(self) -> bool {
        self.to_f64().is_nan() && (self.0 & LOW_WORD_MASK) == NA_REAL_LOW_WORD
    }

    /// Returns `true` iff `self` is an IEEE `NaN` that is **not** `NA_real_` (R's `is.nan(x)`).
    ///
    /// # Returns
    /// `true` for `NaN`, `false` for `NA_real_` and non-NaN numbers.
    #[must_use]
    pub const fn is_nan_not_na(self) -> bool {
        self.to_f64().is_nan() && (self.0 & LOW_WORD_MASK) != NA_REAL_LOW_WORD
    }

    /// Returns `true` iff `self` is either `NA_real_` or `NaN` (R's `is.na(x)` on `double`).
    ///
    /// # Returns
    /// `true` for both `NA_real_` and `NaN`, `false` for finite and `+/-Inf`.
    #[must_use]
    pub const fn is_na_or_nan(self) -> bool {
        self.to_f64().is_nan()
    }

    /// Returns `true` iff `self` is finite (neither `NA_real_`, `NaN`, nor `+/-Inf`).
    ///
    /// # Returns
    /// `true` for finite numbers (`is.finite(x)`).
    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.to_f64().is_finite()
    }

    /// Returns `true` iff `self` is `+Inf` or `-Inf` (`is.infinite(x)`).
    ///
    /// # Returns
    /// `true` for `+Inf` and `-Inf`, `false` for `NA_real_`, `NaN`, and finite numbers.
    #[must_use]
    pub const fn is_infinite(self) -> bool {
        self.to_f64().is_infinite()
    }

    /// Resolves non-finite `NA_real_` vs `NaN` precedence deterministically across `aarch64` and `x86_64`:
    /// if either operand is `NA_real_`, `NA_real_` wins; else if either is `NaN`, canonical `NaN` wins.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand [`RDouble`] operand.
    ///
    /// # Returns
    /// `Some(RDouble::NA)` or `Some(RDouble::NAN)` when at least one operand is `NA`/`NaN`, else `None`.
    #[must_use]
    const fn propagate_na_or_nan(self, rhs: Self) -> Option<Self> {
        if self.is_na_real() || rhs.is_na_real() {
            Some(Self::NA)
        } else if self.is_nan_not_na() || rhs.is_nan_not_na() {
            Some(Self::NAN)
        } else {
            None
        }
    }

    /// Evaluates unary negation (`-self`), preserving `NA_real_` and `NaN` payloads cleanly.
    ///
    /// # Returns
    /// Negated [`RDouble`] (`NA_real_` -> `NA_real_`, `NaN` -> `NaN`).
    #[must_use]
    pub fn r_neg(self) -> Self {
        if self.is_na_real() {
            Self::NA
        } else if self.is_nan_not_na() {
            Self::NAN
        } else {
            Self::from_f64(-self.to_f64())
        }
    }

    /// Evaluates deterministic cross-platform R `double` addition (`self + rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand [`RDouble`] operand.
    ///
    /// # Returns
    /// Sum with guaranteed `NA_real_` > `NaN` precedence across `aarch64` and `x86_64`.
    #[must_use]
    pub fn r_add(self, rhs: Self) -> Self {
        self.propagate_na_or_nan(rhs)
            .unwrap_or_else(|| Self::from_f64(self.to_f64() + rhs.to_f64()))
    }

    /// Evaluates deterministic cross-platform R `double` subtraction (`self - rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand [`RDouble`] operand.
    ///
    /// # Returns
    /// Difference with guaranteed `NA_real_` > `NaN` precedence (`Inf - Inf` -> `NaN`).
    #[must_use]
    pub fn r_sub(self, rhs: Self) -> Self {
        self.propagate_na_or_nan(rhs)
            .unwrap_or_else(|| Self::from_f64(self.to_f64() - rhs.to_f64()))
    }

    /// Evaluates deterministic cross-platform R `double` multiplication (`self * rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand [`RDouble`] operand.
    ///
    /// # Returns
    /// Product with guaranteed `NA_real_` > `NaN` precedence (`0.0 * Inf` -> `NaN`).
    #[must_use]
    pub fn r_mul(self, rhs: Self) -> Self {
        self.propagate_na_or_nan(rhs)
            .unwrap_or_else(|| Self::from_f64(self.to_f64() * rhs.to_f64()))
    }

    /// Evaluates deterministic cross-platform R `double` division (`self / rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Divisor [`RDouble`] operand.
    ///
    /// # Returns
    /// Quotient (`0.0 / 0.0` -> `NaN`, `1.0 / 0.0` -> `Inf`, `NA_real_ / 0.0` -> `NA_real_`).
    #[must_use]
    pub fn r_div(self, rhs: Self) -> Self {
        self.propagate_na_or_nan(rhs)
            .unwrap_or_else(|| Self::from_f64(self.to_f64() / rhs.to_f64()))
    }
}

impl fmt::Display for RDouble {
    /// Formats [`RDouble`] as `"NA_real_"`, `"NaN"`, `"Inf"`, `"-Inf"`, or decimal text.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_na_real() {
            f.write_str("NA_real_")
        } else if self.is_nan_not_na() {
            f.write_str("NaN")
        } else if self.to_f64() == f64::INFINITY {
            f.write_str("Inf")
        } else if self.to_f64() == f64::NEG_INFINITY {
            f.write_str("-Inf")
        } else {
            write!(f, "{}", self.to_f64())
        }
    }
}

/// Strongly-typed R `complex` scalar (`re + im*i`), where `is.na` holds if either part is `NA`/`NaN`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RComplex {
    /// Real part (`double`).
    pub re: RDouble,
    /// Imaginary part (`double`).
    pub im: RDouble,
}

impl RComplex {
    /// Missing complex sentinel `NA_complex_` (`NA_real_ + NA_real_i`).
    pub const NA: Self = Self {
        re: RDouble::NA,
        im: RDouble::NA,
    };

    /// Constructs an [`RComplex`] from validated [`RDouble`] components.
    ///
    /// # Arguments
    /// * `re` - Real component.
    /// * `im` - Imaginary component.
    ///
    /// # Returns
    /// Constructed [`RComplex`].
    #[must_use]
    pub const fn new(re: RDouble, im: RDouble) -> Self {
        Self { re, im }
    }

    /// Constructs an [`RComplex`] from two `f64` values.
    ///
    /// # Arguments
    /// * `re` - Real `f64` component.
    /// * `im` - Imaginary `f64` component.
    ///
    /// # Returns
    /// Normalized [`RComplex`].
    #[must_use]
    pub const fn from_f64_pair(re: f64, im: f64) -> Self {
        Self {
            re: RDouble::from_f64(re),
            im: RDouble::from_f64(im),
        }
    }

    /// Returns `true` iff either `re` or `im` is `NA_real_` or `NaN` (R's `is.na(z)`).
    ///
    /// # Returns
    /// `true` if either component is `NA` or `NaN`.
    #[must_use]
    pub const fn is_na(self) -> bool {
        self.re.is_na_or_nan() || self.im.is_na_or_nan()
    }

    /// Returns `true` iff either component carries the exact `NA_real_` `1954` payload.
    ///
    /// # Returns
    /// `true` if `re.is_na_real()` or `im.is_na_real()`.
    #[must_use]
    pub const fn has_na_real_component(self) -> bool {
        self.re.is_na_real() || self.im.is_na_real()
    }

    /// Evaluates complex addition (`self + rhs`), propagating `NA_complex_` when either has `NA_real_`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex operand.
    ///
    /// # Returns
    /// Sum [`RComplex`].
    #[must_use]
    pub fn r_add(self, rhs: Self) -> Self {
        if self.has_na_real_component() || rhs.has_na_real_component() {
            Self::NA
        } else {
            Self {
                re: self.re.r_add(rhs.re),
                im: self.im.r_add(rhs.im),
            }
        }
    }

    /// Evaluates complex subtraction (`self - rhs`), propagating `NA_complex_` when either has `NA_real_`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex operand.
    ///
    /// # Returns
    /// Difference [`RComplex`].
    #[must_use]
    pub fn r_sub(self, rhs: Self) -> Self {
        if self.has_na_real_component() || rhs.has_na_real_component() {
            Self::NA
        } else {
            Self {
                re: self.re.r_sub(rhs.re),
                im: self.im.r_sub(rhs.im),
            }
        }
    }

    /// Evaluates complex multiplication (`(a+bi)(c+di) = (ac-bd) + (ad+bc)i`).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex operand.
    ///
    /// # Returns
    /// Product [`RComplex`].
    #[must_use]
    pub fn r_mul(self, rhs: Self) -> Self {
        if self.has_na_real_component() || rhs.has_na_real_component() {
            Self::NA
        } else {
            let ac = self.re.r_mul(rhs.re);
            let bd = self.im.r_mul(rhs.im);
            let ad = self.re.r_mul(rhs.im);
            let bc = self.im.r_mul(rhs.re);
            Self {
                re: ac.r_sub(bd),
                im: ad.r_add(bc),
            }
        }
    }
}

impl fmt::Display for RComplex {
    /// Formats [`RComplex`] as `"NA_complex_"` when both parts are `NA_real_`, else `<re>+<im>i`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.re.is_na_real() && self.im.is_na_real() {
            f.write_str("NA_complex_")
        } else {
            write!(f, "{}+{}i", self.re, self.im)
        }
    }
}

/// Strongly-typed R `raw` byte scalar (`0x00..=0xff`; R `raw` has no `NA` sentinel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct RRaw(
    /// Underlying unsigned byte value.
    u8,
);

impl RRaw {
    /// Zero byte (`0x00`).
    pub const ZERO: Self = Self(0);

    /// Wraps a `u8` byte into an [`RRaw`] scalar.
    ///
    /// # Arguments
    /// * `byte` - Unsigned 8-bit value.
    ///
    /// # Returns
    /// Wrapped [`RRaw`].
    #[must_use]
    pub const fn new(byte: u8) -> Self {
        Self(byte)
    }

    /// Returns the underlying `u8` byte value.
    ///
    /// # Returns
    /// Raw `u8` byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        self.0
    }

    /// Evaluates bitwise complement (`!x` on R `raw` vectors, as opposed to logical negation).
    ///
    /// # Returns
    /// Bitwise-inverted [`RRaw`].
    #[must_use]
    pub const fn bit_not(self) -> Self {
        Self(!self.0)
    }

    /// Evaluates bitwise `AND` (`x & y` on R `raw` vectors).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand `raw` byte.
    ///
    /// # Returns
    /// Bitwise `AND` [`RRaw`].
    #[must_use]
    pub const fn bit_and(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }

    /// Evaluates bitwise `OR` (`x | y` on R `raw` vectors).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand `raw` byte.
    ///
    /// # Returns
    /// Bitwise `OR` [`RRaw`].
    #[must_use]
    pub const fn bit_or(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }

    /// Evaluates bitwise `XOR` (`xor(x, y)` on R `raw` vectors).
    ///
    /// # Arguments
    /// * `rhs` - Right-hand `raw` byte.
    ///
    /// # Returns
    /// Bitwise `XOR` [`RRaw`].
    #[must_use]
    pub const fn bit_xor(self, rhs: Self) -> Self {
        Self(self.0 ^ rhs.0)
    }
}

impl fmt::Display for RRaw {
    /// Formats [`RRaw`] as a two-digit lowercase hexadecimal byte (`00`..`ff`), matching R `print`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02x}", self.0)
    }
}

/// Strongly-typed R `character` scalar element distinguishing `NA_character_` from `"NA"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InternedStr {
    /// Missing character scalar `NA_character_`.
    Na,
    /// Non-missing interned UTF-8 string handle (may legitimately contain the two-letter text `"NA"`).
    Present(
        /// Interned symbol handle in a [`rook_source::SymbolInterner`].
        SymbolId,
    ),
}

impl InternedStr {
    /// Returns `true` iff this element is `NA_character_`.
    ///
    /// # Returns
    /// `true` for [`InternedStr::Na`], `false` for [`InternedStr::Present`].
    #[must_use]
    pub const fn is_na(self) -> bool {
        matches!(self, Self::Na)
    }

    /// Extracts the interned [`SymbolId`] if non-missing.
    ///
    /// # Returns
    /// `Some(SymbolId)` for [`InternedStr::Present`], or `None` for [`InternedStr::Na`].
    #[must_use]
    pub const fn symbol(self) -> Option<SymbolId> {
        match self {
            Self::Na => None,
            Self::Present(sym) => Some(sym),
        }
    }
}

impl fmt::Display for InternedStr {
    /// Formats [`InternedStr`] as `"NA_character_"` or its underlying [`SymbolId`].
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Na => f.write_str("NA_character_"),
            Self::Present(sym) => write!(f, "{sym}"),
        }
    }
}
