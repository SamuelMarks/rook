// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic clean-room Pseudo-Random Number Generator (`PRNG`) and discrete sampling engine.
//!
//! Implements R 4.6 `set.seed`, `RNGkind`, `RNGversion`, `.Random.seed` round-trip state vectors,
//! `MersenneTwister` (`MT19937`), `LEcuyer` `CMRG` (`MRG32k3a` including `2^76` substream and
//! `2^127` stream jump-ahead matrices), `Xoshiro256` (`xoshiro256++`), `SplitMix64`, high-precision
//! normal generators (`Inversion` via Wichura AS 241 and `Box-Muller`), and unbiased discrete
//! samplers (`sample` / `sample.int`).

/// Uniform `PRNG` core engines (`MT19937`, `L'Ecuyer-CMRG`, `Xoshiro256++`, and `SplitMix64`).
///
mod engines;
/// Exact 53-bit integer-to-double conversions and Wichura `AS 241` normal quantile inversion.
///
mod normal_inversion;
/// Vose `AliasTable`, Fisher-Yates, and segment-tree discrete samplers (`sample.int`).
///
mod sampling;

pub use engines::{
    LEcuyerCmrgState, Mt19937State, RngCoreState, SplitMix64State, Xoshiro256PlusPlusState,
};
pub use normal_inversion::{inv_std_normal_wichura, u64_to_f64_exact_53, u64_to_unit_open_f64};
pub use sampling::AliasTable;

use rook_error::{RookError, RookResult};

/// Default deterministic startup seed used before any explicit `set.seed` call.
pub const DEFAULT_INITIAL_SEED: u32 = 0x524f_4f4b;

/// Uniform base `PRNG` algorithm selectable via `RNGkind(kind = ...)` or `set.seed(..., kind = ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RngAlgorithm {
    /// Matsumoto & Nishimura (1998) 32-bit `Mersenne-Twister` (`MT19937`, period $2^{19937} - 1$).
    #[default]
    MersenneTwister19937,
    /// L'Ecuyer (1999) Combined Multiple Recursive Generator (`L'Ecuyer-CMRG` / `MRG32k3a`).
    LEcuyerCmrg,
    /// Blackman & Vigna (2019) 64-bit `xoshiro256++` all-purpose generator.
    Xoshiro256PlusPlus,
    /// Steele, Lea, & Flood (2014) 64-bit `SplitMix64` splittable generator.
    SplitMix64,
}

impl RngAlgorithm {
    /// Parses an R `kind` string into an [`RngAlgorithm`].
    ///
    /// # Arguments
    /// * `label` - R generator label (`"default"`, `"Mersenne-Twister"`, `"L'Ecuyer-CMRG"`, `"Xoshiro256++"`, `"SplitMix64"`).
    ///
    /// # Returns
    /// Parsed [`RngAlgorithm`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] (`E1201`) on unrecognized `kind` strings.
    pub fn from_r_str(label: &str) -> RookResult<Self> {
        match label {
            "default" | "Mersenne-Twister" | "MT19937" => Ok(Self::MersenneTwister19937),
            "L'Ecuyer-CMRG" | "LEcuyer-CMRG" => Ok(Self::LEcuyerCmrg),
            "Xoshiro256++" | "Xoshiro256PlusPlus" => Ok(Self::Xoshiro256PlusPlus),
            "SplitMix64" => Ok(Self::SplitMix64),
            other => Err(RookError::InvalidRngSeedState {
                reason: format!("unrecognized RNG kind '{other}'"),
            }),
        }
    }

    /// Returns the canonical R `RNGkind()[1]` string name.
    ///
    /// # Returns
    /// Static R generator name.
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::MersenneTwister19937 => "Mersenne-Twister",
            Self::LEcuyerCmrg => "L'Ecuyer-CMRG",
            Self::Xoshiro256PlusPlus => "Xoshiro256++",
            Self::SplitMix64 => "SplitMix64",
        }
    }

    /// Encodes `self` into its 1-based `.Random.seed[1]` algorithm nibble (`1..=4`).
    ///
    /// # Returns
    /// Small integer tag in `1..=4`.
    #[must_use]
    pub(super) const fn header_code(self) -> i32 {
        match self {
            Self::MersenneTwister19937 => 1,
            Self::LEcuyerCmrg => 2,
            Self::Xoshiro256PlusPlus => 3,
            Self::SplitMix64 => 4,
        }
    }

    /// Decodes a 1-based `.Random.seed[1]` algorithm nibble (`1..=4`).
    ///
    /// # Arguments
    /// * `code` - Encoded algorithm tag.
    ///
    /// # Returns
    /// Decoded [`RngAlgorithm`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] if `code` is outside `1..=4`.
    pub(super) fn from_header_code(code: i32) -> RookResult<Self> {
        match code {
            1 => Ok(Self::MersenneTwister19937),
            2 => Ok(Self::LEcuyerCmrg),
            3 => Ok(Self::Xoshiro256PlusPlus),
            4 => Ok(Self::SplitMix64),
            other => Err(RookError::InvalidRngSeedState {
                reason: format!("invalid .Random.seed algorithm code {other}"),
            }),
        }
    }
}

/// Standard normal (`N(0, 1)`) transformation method selectable via `RNGkind(normal.kind = ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NormalKind {
    /// Inverse standard normal CDF $\Phi^{-1}(U)$ (Wichura `AS 241`, R 4.x default).
    #[default]
    Inversion,
    /// Polar `Box-Muller` sine/cosine pair transform with one-element spare cache.
    BoxMuller,
}

impl NormalKind {
    /// Parses an R `normal.kind` string into a [`NormalKind`].
    ///
    /// # Arguments
    /// * `label` - R normal generator label (`"default"`, `"Inversion"`, `"Box-Muller"`).
    ///
    /// # Returns
    /// Parsed [`NormalKind`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] (`E1201`) on unrecognized `normal.kind` strings.
    pub fn from_r_str(label: &str) -> RookResult<Self> {
        match label {
            "default" | "Inversion" => Ok(Self::Inversion),
            "Box-Muller" | "BoxMuller" => Ok(Self::BoxMuller),
            other => Err(RookError::InvalidRngSeedState {
                reason: format!("unrecognized normal.kind '{other}'"),
            }),
        }
    }

    /// Returns the canonical R `RNGkind()[2]` string name.
    ///
    /// # Returns
    /// Static normal generator name (`"Inversion"` or `"Box-Muller"`).
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::Inversion => "Inversion",
            Self::BoxMuller => "Box-Muller",
        }
    }

    /// Encodes `self` into its 1-based `.Random.seed[1]` hundreds digit (`1..=2`).
    ///
    /// # Returns
    /// Small integer tag in `1..=2`.
    #[must_use]
    pub(super) const fn header_code(self) -> i32 {
        match self {
            Self::Inversion => 1,
            Self::BoxMuller => 2,
        }
    }

    /// Decodes a 1-based `.Random.seed[1]` hundreds digit (`1..=2`).
    ///
    /// # Arguments
    /// * `code` - Encoded normal kind tag.
    ///
    /// # Returns
    /// Decoded [`NormalKind`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] if `code` is outside `1..=2`.
    pub(super) fn from_header_code(code: i32) -> RookResult<Self> {
        match code {
            1 => Ok(Self::Inversion),
            2 => Ok(Self::BoxMuller),
            other => Err(RookError::InvalidRngSeedState {
                reason: format!("invalid .Random.seed normal.kind code {other}"),
            }),
        }
    }
}

/// Discrete uniform integer sampling method selectable via `RNGkind(sample.kind = ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SampleKind {
    /// Unbiased bitmask rejection sampling on `0..n` (R `>= 3.6.0` and R `4.6` default).
    #[default]
    Rejection,
    /// Legacy `floor(n * U)` multiplication rounding mode (`R < 3.6.0`).
    Rounding,
}

impl SampleKind {
    /// Parses an R `sample.kind` string into a [`SampleKind`].
    ///
    /// # Arguments
    /// * `label` - R discrete sampler label (`"default"`, `"Rejection"`, `"Rounding"`).
    ///
    /// # Returns
    /// Parsed [`SampleKind`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] (`E1201`) on unrecognized `sample.kind` strings.
    pub fn from_r_str(label: &str) -> RookResult<Self> {
        match label {
            "default" | "Rejection" => Ok(Self::Rejection),
            "Rounding" => Ok(Self::Rounding),
            other => Err(RookError::InvalidRngSeedState {
                reason: format!("unrecognized sample.kind '{other}'"),
            }),
        }
    }

    /// Returns the canonical R `RNGkind()[3]` string name.
    ///
    /// # Returns
    /// Static discrete sampler name (`"Rejection"` or `"Rounding"`).
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::Rejection => "Rejection",
            Self::Rounding => "Rounding",
        }
    }

    /// Encodes `self` into its 1-based `.Random.seed[1]` ten-thousands digit (`1..=2`).
    ///
    /// # Returns
    /// Small integer tag in `1..=2`.
    #[must_use]
    pub(super) const fn header_code(self) -> i32 {
        match self {
            Self::Rejection => 1,
            Self::Rounding => 2,
        }
    }

    /// Decodes a 1-based `.Random.seed[1]` ten-thousands digit (`1..=2`).
    ///
    /// # Arguments
    /// * `code` - Encoded sample kind tag.
    ///
    /// # Returns
    /// Decoded [`SampleKind`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] if `code` is outside `1..=2`.
    pub(super) fn from_header_code(code: i32) -> RookResult<Self> {
        match code {
            1 => Ok(Self::Rejection),
            2 => Ok(Self::Rounding),
            other => Err(RookError::InvalidRngSeedState {
                reason: format!("invalid .Random.seed sample.kind code {other}"),
            }),
        }
    }
}

/// Per-session R 4.6 `PRNG` controller synchronized with `.GlobalEnv$.Random.seed`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRng {
    /// Active uniform generator core.
    pub core: RngCoreState,
    /// Active standard-normal generator method (`RNGkind()[2]`).
    pub normal_kind: NormalKind,
    /// Active discrete uniform sampler method (`RNGkind()[3]`).
    pub sample_kind: SampleKind,
    /// Cached second normal variate produced by `NormalKind::BoxMuller`.
    pub(super) box_muller_spare: Option<f64>,
    /// Last 32-bit seed applied, preserved so `RNGkind()` re-initializes deterministically.
    pub(super) last_seed: u32,
}

impl Default for SessionRng {
    /// Constructs the default R 4.6 [`SessionRng`] (`Mersenne-Twister`, `Inversion`, `Rejection`).
    ///
    /// # Returns
    /// Deterministically initialized [`SessionRng`].
    fn default() -> Self {
        Self::new_with_seed(DEFAULT_INITIAL_SEED)
    }
}

impl SessionRng {
    /// Constructs an R 4.6 default [`SessionRng`] seeded with `seed`.
    ///
    /// # Arguments
    /// * `seed` - 32-bit unsigned seed word.
    ///
    /// # Returns
    /// Seeded [`SessionRng`].
    #[must_use]
    pub fn new_with_seed(seed: u32) -> Self {
        Self {
            core: RngCoreState::seeded(RngAlgorithm::MersenneTwister19937, seed),
            normal_kind: NormalKind::Inversion,
            sample_kind: SampleKind::Rejection,
            box_muller_spare: None,
            last_seed: seed,
        }
    }

    /// Returns the active `(kind, normal.kind, sample.kind)` configuration triple (`RNGkind()`).
    ///
    /// # Returns
    /// Three-element array `[kind, normal_kind, sample_kind]`.
    #[must_use]
    pub const fn kinds(&self) -> [&'static str; 3] {
        [
            self.core.algorithm().as_r_str(),
            self.normal_kind.as_r_str(),
            self.sample_kind.as_r_str(),
        ]
    }

    /// Updates `(kind, normal.kind, sample.kind)` (`RNGkind(...)`), returning the previous triple.
    ///
    /// # Arguments
    /// * `kind` - Optional new [`RngAlgorithm`].
    /// * `normal_kind` - Optional new [`NormalKind`].
    /// * `sample_kind` - Optional new [`SampleKind`].
    ///
    /// # Returns
    /// Previous `[kind, normal_kind, sample_kind]` triple.
    pub fn set_kinds(
        &mut self,
        kind: Option<RngAlgorithm>,
        normal_kind: Option<NormalKind>,
        sample_kind: Option<SampleKind>,
    ) -> [&'static str; 3] {
        let prev = self.kinds();
        if let Some(alg) = kind
            && alg != self.core.algorithm()
        {
            self.core = RngCoreState::seeded(alg, self.last_seed);
            self.box_muller_spare = None;
        }
        if let Some(nk) = normal_kind
            && nk != self.normal_kind
        {
            self.normal_kind = nk;
            self.box_muller_spare = None;
        }
        if let Some(sk) = sample_kind {
            self.sample_kind = sk;
        }
        prev
    }

    /// Seeds the generator (`set.seed(seed, kind, normal.kind, sample.kind)`).
    ///
    /// Clears any cached `Box-Muller` spare normal draw.
    ///
    /// # Arguments
    /// * `raw_seed` - Signed 32-bit R integer seed (`None` resets to [`DEFAULT_INITIAL_SEED`]).
    /// * `kind` - Optional override [`RngAlgorithm`].
    /// * `normal_kind` - Optional override [`NormalKind`].
    /// * `sample_kind` - Optional override [`SampleKind`].
    pub fn set_seed(
        &mut self,
        raw_seed: Option<i32>,
        kind: Option<RngAlgorithm>,
        normal_kind: Option<NormalKind>,
        sample_kind: Option<SampleKind>,
    ) {
        let word_seed = raw_seed.map_or(DEFAULT_INITIAL_SEED, |s| {
            u32::from_ne_bytes(s.to_ne_bytes())
        });
        let alg = kind.unwrap_or_else(|| self.core.algorithm());
        if let Some(nk) = normal_kind {
            self.normal_kind = nk;
        }
        if let Some(sk) = sample_kind {
            self.sample_kind = sk;
        }
        self.last_seed = word_seed;
        self.core = RngCoreState::seeded(alg, word_seed);
        self.box_muller_spare = None;
    }

    /// Applies R version compatibility presets (`RNGversion("4.6.0")` vs `"3.5.0"`).
    ///
    /// Returns the previous `[kind, normal_kind, sample_kind]` triple.
    ///
    /// # Arguments
    /// * `version` - Dot-separated version string (`"MAJOR.MINOR"` or `"MAJOR.MINOR.PATCH"`).
    ///
    /// # Returns
    /// Previous `[kind, normal_kind, sample_kind]` configuration.
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] (`E1201`) on malformed version strings.
    pub fn apply_rng_version(&mut self, version: &str) -> RookResult<[&'static str; 3]> {
        let mut parts = version.trim().split('.');
        let major_str = parts.next().unwrap_or("");
        let minor_str = parts.next().unwrap_or("");
        let (Ok(major), Ok(minor)) = (major_str.parse::<u32>(), minor_str.parse::<u32>()) else {
            return Err(RookError::InvalidRngSeedState {
                reason: format!("invalid RNGversion specification '{version}'"),
            });
        };
        if let Some(patch_str) = parts.next()
            && patch_str.parse::<u32>().is_err()
        {
            return Err(RookError::InvalidRngSeedState {
                reason: format!("invalid patch segment in RNGversion '{version}'"),
            });
        }
        let sample_kind = if (major, minor) >= (3, 6) {
            SampleKind::Rejection
        } else {
            SampleKind::Rounding
        };
        Ok(self.set_kinds(
            Some(RngAlgorithm::MersenneTwister19937),
            Some(NormalKind::Inversion),
            Some(sample_kind),
        ))
    }

    /// Draws a raw 64-bit unsigned word from the active `PRNG` core.
    ///
    /// # Returns
    /// 64-bit pseudorandom word.
    pub fn next_u64(&mut self) -> u64 {
        match &mut self.core {
            RngCoreState::MersenneTwister(mt) => mt.next_u64(),
            RngCoreState::LEcuyerCmrg(cmrg) => cmrg.next_u64(),
            RngCoreState::Xoshiro256PlusPlus(xo) => xo.next_u64(),
            RngCoreState::SplitMix64(sm) => sm.next_u64(),
        }
    }

    /// Draws an open-interval `(0.0, 1.0)` 53-bit uniform `f64` variate.
    ///
    /// # Returns
    /// Strictly positive, strictly `< 1.0` uniform double.
    pub fn next_unit_open_f64(&mut self) -> f64 {
        match &mut self.core {
            RngCoreState::LEcuyerCmrg(cmrg) => cmrg.next_unit_f64(),
            RngCoreState::MersenneTwister(mt) => u64_to_unit_open_f64(mt.next_u64()),
            RngCoreState::Xoshiro256PlusPlus(xo) => u64_to_unit_open_f64(xo.next_u64()),
            RngCoreState::SplitMix64(sm) => u64_to_unit_open_f64(sm.next_u64()),
        }
    }

    /// Draws a standard normal $N(0, 1)$ variate respecting [`Self::normal_kind`].
    ///
    /// # Returns
    /// Finite `N(0, 1)` floating-point draw.
    pub fn next_standard_normal(&mut self) -> f64 {
        match self.normal_kind {
            NormalKind::Inversion => inv_std_normal_wichura(self.next_unit_open_f64()),
            NormalKind::BoxMuller => {
                if let Some(spare) = self.box_muller_spare.take() {
                    return spare;
                }
                let u1 = self.next_unit_open_f64();
                let u2 = self.next_unit_open_f64();
                let r = (-2.0 * u1.ln()).sqrt();
                let theta = core::f64::consts::TAU * u2;
                let (sin_t, cos_t) = theta.sin_cos();
                self.box_muller_spare = Some(r * sin_t);
                r * cos_t
            }
        }
    }

    /// Draws a standard exponential $\text{Exp}(1)$ variate ($-\ln(U)$).
    ///
    /// # Returns
    /// Positive `Exp(1)` floating-point draw.
    pub fn next_standard_exp(&mut self) -> f64 {
        -self.next_unit_open_f64().ln()
    }

    /// Draws an integer index uniformly from `0..bound` respecting [`Self::sample_kind`].
    ///
    /// # Arguments
    /// * `bound` - Exclusive upper bound (`>= 1`).
    ///
    /// # Returns
    /// 0-based index in `0..bound`.
    pub fn next_index(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        let bound_u64 = u64::try_from(bound).unwrap_or(1);
        match self.sample_kind {
            SampleKind::Rejection => {
                let full_mask = u64::MAX >> bound_u64.saturating_sub(1).leading_zeros();
                loop {
                    let candidate = self.next_u64() & full_mask;
                    if candidate < bound_u64 {
                        return usize::try_from(candidate).unwrap_or(0);
                    }
                }
            }
            SampleKind::Rounding => {
                let u = self.next_unit_open_f64();
                let scaled = (u64_to_f64_exact_53(bound_u64) * u).floor();
                let idx = format!("{scaled:.0}").parse::<usize>().unwrap_or(0);
                idx.min(bound.saturating_sub(1))
            }
        }
    }
}
