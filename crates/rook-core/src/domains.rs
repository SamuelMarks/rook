// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.6 encoding, temporal, and probability domain wrappers.
//!
//! Eliminates raw `u8` encoding tags, untyped epoch floats, and boolean flag pairs (`lower.tail`,
//! `log.p`) across the standard library and statistical runtime.

use crate::ids::SymbolId;
use crate::scalars::RDouble;
use core::fmt;
pub use rook_error::RLanguageVersion;
use rook_error::{RookError, RookResult};

/// R 4.x character element encoding tag (`Encoding(x)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum EncodingTag {
    /// Default native UTF-8 encoding (`"unknown"` in R's `Encoding()` output on UTF-8 R 4.6 sessions).
    #[default]
    NativeUtf8,
    /// Explicitly marked `"UTF-8"` character payload.
    Utf8,
    /// Explicitly marked `"latin1"` (ISO-8859-1) character payload.
    Latin1,
    /// Uninterpreted raw `"bytes"` character payload (cannot mix with text encodings in regex/paste).
    Bytes,
}

impl EncodingTag {
    /// Parses an R `Encoding(x) <- value` label into an [`EncodingTag`].
    ///
    /// # Arguments
    /// * `label` - R encoding name (`"UTF-8"`, `"latin1"`, `"bytes"`, or `"unknown"`).
    ///
    /// # Returns
    /// Parsed [`EncodingTag`].
    ///
    /// # Errors
    /// Returns [`RookError::EncodingConversionFailed`] (`E1103`) on unrecognized encoding labels.
    pub fn from_r_label(label: &str) -> RookResult<Self> {
        match label {
            "unknown" => Ok(Self::NativeUtf8),
            "UTF-8" => Ok(Self::Utf8),
            "latin1" => Ok(Self::Latin1),
            "bytes" => Ok(Self::Bytes),
            other => Err(RookError::EncodingConversionFailed {
                from_enc: other.to_owned(),
                to_enc: "EncodingTag".to_owned(),
                detail: "expected 'unknown', 'UTF-8', 'latin1', or 'bytes'".to_owned(),
            }),
        }
    }

    /// Returns the canonical R `Encoding(x)` string representation.
    ///
    /// # Returns
    /// `"unknown"`, `"UTF-8"`, `"latin1"`, or `"bytes"`.
    #[must_use]
    pub const fn as_r_label(self) -> &'static str {
        match self {
            Self::NativeUtf8 => "unknown",
            Self::Utf8 => "UTF-8",
            Self::Latin1 => "latin1",
            Self::Bytes => "bytes",
        }
    }

    /// Returns `true` when this encoding stores valid UTF-8 code points (`NativeUtf8` or `Utf8`).
    ///
    /// # Returns
    /// `true` for `NativeUtf8` and `Utf8`, `false` for `Latin1` and `Bytes`.
    #[must_use]
    pub const fn is_utf8_compatible(self) -> bool {
        matches!(self, Self::NativeUtf8 | Self::Utf8)
    }

    /// Computes the common encoding tag when combining two strings (e.g. in `paste` or `c`),
    /// rejecting illegal mixing of `Bytes` with text encodings (`UTF-8` / `Latin1`).
    ///
    /// # Arguments
    /// * `other` - Second operand's [`EncodingTag`].
    ///
    /// # Returns
    /// Promoted [`EncodingTag`].
    ///
    /// # Errors
    /// Returns [`RookError::EncodingConversionFailed`] (`E1103`) when mixing `Bytes` with `Utf8` or `Latin1`.
    pub fn unify(self, other: Self) -> RookResult<Self> {
        match (self, other) {
            (Self::NativeUtf8, rhs) => Ok(rhs),
            (lhs, Self::NativeUtf8) => Ok(lhs),
            (Self::Bytes, Self::Bytes) => Ok(Self::Bytes),
            (Self::Bytes, rhs) => Err(RookError::EncodingConversionFailed {
                from_enc: "bytes".to_owned(),
                to_enc: rhs.as_r_label().to_owned(),
                detail: "mixing 'bytes' encoding with text encoding is not permitted".to_owned(),
            }),
            (lhs, Self::Bytes) => Err(RookError::EncodingConversionFailed {
                from_enc: lhs.as_r_label().to_owned(),
                to_enc: "bytes".to_owned(),
                detail: "mixing text encoding with 'bytes' encoding is not permitted".to_owned(),
            }),
            (Self::Utf8, _) | (_, Self::Utf8) => Ok(Self::Utf8),
            (Self::Latin1, Self::Latin1) => Ok(Self::Latin1),
        }
    }
}

impl fmt::Display for EncodingTag {
    /// Formats [`EncodingTag`] as its R `Encoding()` string.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_r_label())
    }
}

/// Canonical R `difftime` unit (`"secs"`, `"mins"`, `"hours"`, `"days"`, `"weeks"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum TimeUnit {
    /// Seconds (`1.0` second).
    #[default]
    Secs,
    /// Minutes (`60.0` seconds).
    Mins,
    /// Hours (`3,600.0` seconds).
    Hours,
    /// Civil days (`86,400.0` seconds).
    Days,
    /// Seven-day weeks (`604,800.0` seconds).
    Weeks,
}

impl TimeUnit {
    /// Exact number of seconds per civil day (`86,400.0`).
    pub const SECONDS_PER_DAY: f64 = 86_400.0;

    /// Parses an R `units` argument into a [`TimeUnit`].
    ///
    /// # Arguments
    /// * `name` - Unit label (`"secs"`, `"mins"`, `"hours"`, `"days"`, `"weeks"`).
    ///
    /// # Returns
    /// Validated [`TimeUnit`].
    ///
    /// # Errors
    /// Returns [`RookError::TemporalParseInvalid`] (`E1102`) on unknown unit names.
    pub fn from_r_str(name: &str) -> RookResult<Self> {
        match name {
            "secs" => Ok(Self::Secs),
            "mins" => Ok(Self::Mins),
            "hours" => Ok(Self::Hours),
            "days" => Ok(Self::Days),
            "weeks" => Ok(Self::Weeks),
            other => Err(RookError::TemporalParseInvalid {
                domain: "difftime units",
                input: other.to_owned(),
            }),
        }
    }

    /// Returns the canonical R `units(x)` label.
    ///
    /// # Returns
    /// Static unit string.
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::Secs => "secs",
            Self::Mins => "mins",
            Self::Hours => "hours",
            Self::Days => "days",
            Self::Weeks => "weeks",
        }
    }

    /// Returns the exact number of SI/civil seconds contained in one unit of `self`.
    ///
    /// # Returns
    /// Positive `f64` multiplier.
    #[must_use]
    pub const fn seconds_per_unit(self) -> f64 {
        match self {
            Self::Secs => 1.0,
            Self::Mins => 60.0,
            Self::Hours => 3_600.0,
            Self::Days => Self::SECONDS_PER_DAY,
            Self::Weeks => 604_800.0,
        }
    }
}

impl fmt::Display for TimeUnit {
    /// Formats [`TimeUnit`] as its R unit name.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_r_str())
    }
}

/// Strongly-typed interned IANA or POSIX timezone identifier (`"UTC"`, `"Pacific/Auckland"`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeZoneId(
    /// Interned timezone name symbol.
    SymbolId,
);

impl TimeZoneId {
    /// Wraps an interned [`SymbolId`] as a [`TimeZoneId`].
    ///
    /// # Arguments
    /// * `sym` - Interned timezone string symbol.
    ///
    /// # Returns
    /// Typed [`TimeZoneId`].
    #[must_use]
    pub const fn new(sym: SymbolId) -> Self {
        Self(sym)
    }

    /// Returns the underlying interned [`SymbolId`].
    ///
    /// # Returns
    /// [`SymbolId`] naming the timezone.
    #[must_use]
    pub const fn symbol(self) -> SymbolId {
        self.0
    }
}

/// Strongly-typed R `Date` scalar representing days since `1970-01-01` (preserving `NA_real_`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EpochDays(
    /// Days offset from `1970-01-01` stored in R `double` domain.
    RDouble,
);

impl EpochDays {
    /// Unix epoch origin (`1970-01-01`, `0.0` days).
    pub const UNIX_EPOCH: Self = Self(RDouble::ZERO);

    /// Missing `Date` scalar (`as.Date(NA)`).
    pub const NA: Self = Self(RDouble::NA);

    /// Wraps an [`RDouble`] day offset into [`EpochDays`].
    ///
    /// # Arguments
    /// * `days` - Day count relative to `1970-01-01`.
    ///
    /// # Returns
    /// Typed [`EpochDays`].
    #[must_use]
    pub const fn new(days: RDouble) -> Self {
        Self(days)
    }

    /// Returns the underlying [`RDouble`] day count.
    ///
    /// # Returns
    /// [`RDouble`] days value.
    #[must_use]
    pub const fn raw(self) -> RDouble {
        self.0
    }

    /// Shifts `self` forward by `delta_days` preserving R `NA_real_` > `NaN` propagation.
    ///
    /// # Arguments
    /// * `delta_days` - Offset in days to add.
    ///
    /// # Returns
    /// Shifted [`EpochDays`].
    #[must_use]
    pub fn add_days(self, delta_days: RDouble) -> Self {
        Self(self.0.r_add(delta_days))
    }

    /// Computes `self - earlier` in civil days (`difftime` in `"days"`).
    ///
    /// # Arguments
    /// * `earlier` - Right-hand [`EpochDays`] operand.
    ///
    /// # Returns
    /// Signed day difference as [`RDouble`].
    #[must_use]
    pub fn diff_days(self, earlier: Self) -> RDouble {
        self.0.r_sub(earlier.0)
    }

    /// Converts [`EpochDays`] to UTC [`EpochSeconds`] (`days * 86,400.0`).
    ///
    /// # Returns
    /// Corresponding [`EpochSeconds`].
    #[must_use]
    pub fn to_epoch_seconds(self) -> EpochSeconds {
        EpochSeconds(self.0.r_mul(RDouble::from_f64(TimeUnit::SECONDS_PER_DAY)))
    }
}

/// Strongly-typed R `POSIXct` scalar representing seconds since `1970-01-01T00:00:00Z` (preserving `NA_real_`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EpochSeconds(
    /// Seconds offset from `1970-01-01T00:00:00Z` in R `double` domain.
    RDouble,
);

impl EpochSeconds {
    /// Unix epoch origin (`1970-01-01T00:00:00Z`, `0.0` seconds).
    pub const UNIX_EPOCH: Self = Self(RDouble::ZERO);

    /// Missing `POSIXct` scalar (`as.POSIXct(NA)`).
    pub const NA: Self = Self(RDouble::NA);

    /// Wraps an [`RDouble`] second offset into [`EpochSeconds`].
    ///
    /// # Arguments
    /// * `seconds` - Seconds relative to `1970-01-01T00:00:00Z`.
    ///
    /// # Returns
    /// Typed [`EpochSeconds`].
    #[must_use]
    pub const fn new(seconds: RDouble) -> Self {
        Self(seconds)
    }

    /// Returns the underlying [`RDouble`] second count.
    ///
    /// # Returns
    /// [`RDouble`] seconds value.
    #[must_use]
    pub const fn raw(self) -> RDouble {
        self.0
    }

    /// Shifts `self` by `delta_seconds` preserving `NA_real_` > `NaN` semantics.
    ///
    /// # Arguments
    /// * `delta_seconds` - Seconds offset to add.
    ///
    /// # Returns
    /// Shifted [`EpochSeconds`].
    #[must_use]
    pub fn add_seconds(self, delta_seconds: RDouble) -> Self {
        Self(self.0.r_add(delta_seconds))
    }

    /// Computes `(self - earlier)` scaled into the requested [`TimeUnit`].
    ///
    /// # Arguments
    /// * `earlier` - Subtracted [`EpochSeconds`].
    /// * `unit` - Target [`TimeUnit`].
    ///
    /// # Returns
    /// Scaled `difftime` [`RDouble`].
    #[must_use]
    pub fn diff_in_unit(self, earlier: Self, unit: TimeUnit) -> RDouble {
        self.0
            .r_sub(earlier.0)
            .r_div(RDouble::from_f64(unit.seconds_per_unit()))
    }
}

/// Probability scale selector replacing raw `log` / `log.p` boolean flags in `d/p/q` distributions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProbScale {
    /// Standard linear probability or density scale (`log = FALSE` / `log.p = FALSE`).
    #[default]
    Linear,
    /// Natural-logarithm probability or log-density scale (`log = TRUE` / `log.p = TRUE`).
    Log,
}

impl ProbScale {
    /// Maps R's `log` / `log.p` flag into a [`ProbScale`].
    ///
    /// # Arguments
    /// * `is_log` - `true` for log-domain probabilities/densities.
    ///
    /// # Returns
    /// [`ProbScale::Log`] when `is_log` is `true`, else [`ProbScale::Linear`].
    #[must_use]
    pub const fn from_log_flag(is_log: bool) -> Self {
        if is_log { Self::Log } else { Self::Linear }
    }

    /// Converts a computed natural-log density `log_d` into the requested output scale.
    ///
    /// # Arguments
    /// * `log_d` - Log-density `ln(f(x))`.
    ///
    /// # Returns
    /// `log_d` under [`ProbScale::Log`] or `exp(log_d)` under [`ProbScale::Linear`].
    #[must_use]
    pub fn project_from_log_density(self, log_d: f64) -> f64 {
        match self {
            Self::Linear => log_d.exp(),
            Self::Log => log_d,
        }
    }
}

/// Cumulative distribution tail selector replacing raw `lower.tail` boolean flags in `p/q` distributions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TailSide {
    /// Lower tail $P(X \le x)$ (`lower.tail = TRUE`).
    #[default]
    Lower,
    /// Upper survival tail $P(X > x)$ (`lower.tail = FALSE`).
    Upper,
}

impl TailSide {
    /// Maps R's `lower.tail` flag into a [`TailSide`].
    ///
    /// # Arguments
    /// * `lower_tail` - `true` for $P(X \le x)$, `false` for $P(X > x)$.
    ///
    /// # Returns
    /// Corresponding [`TailSide`].
    #[must_use]
    pub const fn from_lower_tail_flag(lower_tail: bool) -> Self {
        if lower_tail { Self::Lower } else { Self::Upper }
    }

    /// Flips [`TailSide::Lower`] <-> [`TailSide::Upper`].
    ///
    /// # Returns
    /// Complementary [`TailSide`].
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Lower => Self::Upper,
            Self::Upper => Self::Lower,
        }
    }
}

/// Validated linear probability $p \in [0.0, 1.0]$ used across quantile and discrete distribution kernels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Probability(
    /// Finite floating-point value guaranteed to satisfy `0.0 <= p <= 1.0`.
    f64,
);

impl Probability {
    /// Exact zero probability (`0.0`).
    pub const ZERO: Self = Self(0.0);
    /// Exact median probability (`0.5`).
    pub const HALF: Self = Self(0.5);
    /// Exact unit probability (`1.0`).
    pub const ONE: Self = Self(1.0);

    /// Validates a linear probability `p` in `[0.0, 1.0]` or converts a log-probability `log_p <= 0.0`
    /// according to `scale`.
    ///
    /// # Arguments
    /// * `raw` - Input probability (`[0, 1]` when `Linear`, `(-inf, 0]` when `Log`).
    /// * `scale` - [`ProbScale`] describing `raw`.
    /// * `distribution` - Distribution family label for `E1202` diagnostics.
    ///
    /// # Returns
    /// Validated [`Probability`] in `[0.0, 1.0]`.
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] (`E1202`) if `raw` is `NaN` or outside domain bounds.
    pub fn try_from_scaled(
        raw: f64,
        scale: ProbScale,
        distribution: &'static str,
    ) -> RookResult<Self> {
        match scale {
            ProbScale::Linear => {
                if (0.0..=1.0).contains(&raw) {
                    Ok(Self(raw))
                } else {
                    Err(RookError::DistributionDomainError {
                        distribution,
                        detail: format!("linear probability {raw} must lie in [0, 1]"),
                    })
                }
            }
            ProbScale::Log => {
                if raw <= 0.0 {
                    Ok(Self(raw.exp()))
                } else {
                    Err(RookError::DistributionDomainError {
                        distribution,
                        detail: format!("log-probability {raw} must be <= 0"),
                    })
                }
            }
        }
    }

    /// Returns the underlying `f64` value in `[0.0, 1.0]`.
    ///
    /// # Returns
    /// Linear probability in `[0.0, 1.0]`.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }

    /// Returns the complementary probability $1 - p$ in `[0.0, 1.0]`.
    ///
    /// # Returns
    /// Validated `1.0 - self.get()`.
    #[must_use]
    pub fn complement(self) -> Self {
        Self((1.0 - self.0).clamp(0.0, 1.0))
    }
}
