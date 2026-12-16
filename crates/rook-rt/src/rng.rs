// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic clean-room Pseudo-Random Number Generator (`PRNG`) and discrete sampling engine.
//!
//! Implements R 4.6 `set.seed`, `RNGkind`, `RNGversion`, `.Random.seed` round-trip state vectors,
//! `MersenneTwister` (`MT19937`), `LEcuyer` `CMRG` (`MRG32k3a` including `2^76` substream and
//! `2^127` stream jump-ahead matrices), `Xoshiro256` (`xoshiro256++`), `SplitMix64`, high-precision
//! normal generators (`Inversion` via Wichura AS 241 and `Box-Muller`), and unbiased rejection,
//! Vose alias-table (`O(1)` weighted `replace = TRUE`), and Fenwick-tree sequential weighted
//! without-replacement discrete samplers (`sample` / `sample.int`).

use rook_core::RInteger;
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;

/// Default deterministic startup seed used before any explicit `set.seed` call.
pub const DEFAULT_INITIAL_SEED: u32 = 0x524f_4f4b;

/// Exact multiplier `2^-52` mapping 52-bit midpoints `(k + 0.5)` strictly into `(0.0, 1.0)`.
const INV_TWO_POW_52: f64 = 1.0 / 4_503_599_627_370_496.0;

/// Exact multiplier $2^{32}$ used when combining two 32-bit halves into an `f64` without `as` casts.
const TWO_POW_32_F64: f64 = 4_294_967_296.0;

/// `MT19937` state vector word count (`624`).
const MT_N: usize = 624;

/// `MT19937` middle feedback offset (`397`).
const MT_M: usize = 397;

/// `MT19937` feedback polynomial constant (`0x9908_b0df`).
const MT_MATRIX_A: u32 = 0x9908_b0df;

/// `MT19937` most-significant bit mask (`0x8000_0000`).
const MT_UPPER_MASK: u32 = 0x8000_0000;

/// `MT19937` lower 31-bit mask (`0x7fff_ffff`).
const MT_LOWER_MASK: u32 = 0x7fff_ffff;

/// First modulus `m1 = 2^32 - 209 = 4_294_967_087` of L'Ecuyer's `MRG32k3a`.
const CMRG_M1: i64 = 4_294_967_087;

/// Second modulus `m2 = 2^32 - 22_853 = 4_294_944_443` of L'Ecuyer's `MRG32k3a`.
const CMRG_M2: i64 = 4_294_944_443;

/// Jump matrix `A1^(2^76) mod m1` advancing `MRG32k3a` component 1 to the next substream.
const CMRG_A1P76: [[u64; 3]; 3] = [
    [82_758_667, 1_871_391_091, 4_127_413_238],
    [3_672_831_523, 69_195_019, 1_871_391_091],
    [3_672_091_415, 3_528_743_235, 69_195_019],
];

/// Jump matrix `A2^(2^76) mod m2` advancing `MRG32k3a` component 2 to the next substream.
const CMRG_A2P76: [[u64; 3]; 3] = [
    [1_511_326_704, 3_759_209_742, 1_610_795_712],
    [4_292_754_251, 1_511_326_704, 3_889_917_532],
    [3_859_662_829, 4_292_754_251, 3_708_466_080],
];

/// Jump matrix `A1^(2^127) mod m1` advancing `MRG32k3a` component 1 to the next stream.
const CMRG_A1P127: [[u64; 3]; 3] = [
    [2_427_906_178, 3_580_155_704, 949_770_784],
    [226_153_695, 1_230_515_664, 3_580_155_704],
    [1_988_835_001, 986_791_581, 1_230_515_664],
];

/// Jump matrix `A2^(2^127) mod m2` advancing `MRG32k3a` component 2 to the next stream.
const CMRG_A2P127: [[u64; 3]; 3] = [
    [1_464_411_153, 277_697_599, 1_610_723_613],
    [32_183_930, 1_464_411_153, 1_022_607_788],
    [2_824_425_944, 32_183_930, 2_093_834_863],
];

/// Uniform base PRNG algorithm selectable via `RNGkind(kind = ...)` or `set.seed(..., kind = ...)`.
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
    const fn header_code(self) -> i32 {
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
    fn from_header_code(code: i32) -> RookResult<Self> {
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
    /// Inverse standard normal CDF $\Phi^{-1}(U)$ (Wichura AS 241, R 4.x default).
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
    const fn header_code(self) -> i32 {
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
    fn from_header_code(code: i32) -> RookResult<Self> {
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
    const fn header_code(self) -> i32 {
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
    fn from_header_code(code: i32) -> RookResult<Self> {
        match code {
            1 => Ok(Self::Rejection),
            2 => Ok(Self::Rounding),
            other => Err(RookError::InvalidRngSeedState {
                reason: format!("invalid .Random.seed sample.kind code {other}"),
            }),
        }
    }
}

/// Internal `MT19937` 624-word state vector and read cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mt19937State {
    /// 624 32-bit state words.
    mt: [u32; MT_N],
    /// Next unread state index (`0..=624`; `624` triggers a twist step).
    index: usize,
}

impl Mt19937State {
    /// Initializes an `MT19937` state array from a 32-bit `seed` using Matsumoto & Nishimura's
    /// multiplier `1_812_433_253`.
    ///
    /// # Arguments
    /// * `seed` - 32-bit unsigned seed word.
    ///
    /// # Returns
    /// Seeded [`Mt19937State`].
    #[must_use]
    pub fn from_seed(seed: u32) -> Self {
        let mut mt = [0_u32; MT_N];
        let mut prev = seed;
        for (idx, slot) in mt.iter_mut().enumerate() {
            if idx == 0 {
                *slot = seed;
            } else {
                let idx_u32 = u32::try_from(idx).unwrap_or(0);
                prev = 1_812_433_253_u32
                    .wrapping_mul(prev ^ (prev >> 30))
                    .wrapping_add(idx_u32);
                *slot = prev;
            }
        }
        Self { mt, index: MT_N }
    }

    /// Advances all 624 state words by one full `MT19937` recurrence twist.
    fn twist(&mut self) {
        let copy = self.mt;
        for (i, slot) in self.mt.iter_mut().enumerate() {
            let cur = copy.get(i).copied().unwrap_or(0);
            let next_i = i.saturating_add(1).checked_rem(MT_N).unwrap_or(0);
            let next = copy.get(next_i).copied().unwrap_or(0);
            let mid_i = i.saturating_add(MT_M).checked_rem(MT_N).unwrap_or(0);
            let mid = copy.get(mid_i).copied().unwrap_or(0);
            let y = (cur & MT_UPPER_MASK) | (next & MT_LOWER_MASK);
            let mag = if (y & 1) == 0 { 0 } else { MT_MATRIX_A };
            *slot = mid ^ (y >> 1) ^ mag;
        }
        self.index = 0;
    }

    /// Draws the next tempered 32-bit unsigned word.
    ///
    /// # Returns
    /// Uniform `u32` word.
    pub fn next_u32(&mut self) -> u32 {
        if self.index >= MT_N {
            self.twist();
        }
        let mut y = self.mt.get(self.index).copied().unwrap_or(0);
        self.index = self.index.saturating_add(1);
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }

    /// Draws a 64-bit word constructed from two consecutive `MT19937` 32-bit words.
    ///
    /// # Returns
    /// Uniform `u64` word.
    pub fn next_u64(&mut self) -> u64 {
        let hi = u64::from(self.next_u32());
        let lo = u64::from(self.next_u32());
        (hi << 32) | lo
    }
}

/// Internal L'Ecuyer (1999) `MRG32k3a` 6-word state (`L'Ecuyer-CMRG`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LEcuyerCmrgState {
    /// First recursive component state `[s10, s11, s12]` in `[0, CMRG_M1)` (not all zero).
    pub s1: [i64; 3],
    /// Second recursive component state `[s20, s21, s22]` in `[0, CMRG_M2)` (not all zero).
    pub s2: [i64; 3],
}

impl LEcuyerCmrgState {
    /// Seeds a valid `MRG32k3a` 6-tuple from a 32-bit integer `seed`.
    ///
    /// # Arguments
    /// * `seed` - 32-bit unsigned seed word.
    ///
    /// # Returns
    /// Seeded [`LEcuyerCmrgState`] guaranteed to lie inside `(0, m1)` and `(0, m2)`.
    #[must_use]
    pub fn from_seed(seed: u32) -> Self {
        let mut sm = SplitMix64State::from_seed(u64::from(seed) ^ 0x4c45_4355_5945_5231);
        let m1_span = u64::try_from(CMRG_M1.saturating_sub(1)).unwrap_or(1);
        let m2_span = u64::try_from(CMRG_M2.saturating_sub(1)).unwrap_or(1);
        let s1 = [
            i64::try_from(sm.next_u64().checked_rem(m1_span).unwrap_or(0))
                .unwrap_or(0)
                .saturating_add(1),
            i64::try_from(sm.next_u64().checked_rem(m1_span).unwrap_or(0))
                .unwrap_or(0)
                .saturating_add(1),
            i64::try_from(sm.next_u64().checked_rem(m1_span).unwrap_or(0))
                .unwrap_or(0)
                .saturating_add(1),
        ];
        let s2 = [
            i64::try_from(sm.next_u64().checked_rem(m2_span).unwrap_or(0))
                .unwrap_or(0)
                .saturating_add(1),
            i64::try_from(sm.next_u64().checked_rem(m2_span).unwrap_or(0))
                .unwrap_or(0)
                .saturating_add(1),
            i64::try_from(sm.next_u64().checked_rem(m2_span).unwrap_or(0))
                .unwrap_or(0)
                .saturating_add(1),
        ];
        Self { s1, s2 }
    }

    /// Validates raw `s1` and `s2` component triples against `MRG32k3a` domain invariants.
    ///
    /// # Arguments
    /// * `s1` - Candidate component 1 state `[s10, s11, s12]`.
    /// * `s2` - Candidate component 2 state `[s20, s21, s22]`.
    ///
    /// # Returns
    /// Validated [`LEcuyerCmrgState`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] if any coordinate is negative, `>= modulus`,
    /// or if either triple is identically `[0, 0, 0]`.
    pub fn try_new(s1: [i64; 3], s2: [i64; 3]) -> RookResult<Self> {
        if s1.iter().any(|&v| !(0..CMRG_M1).contains(&v)) || s1 == [0, 0, 0] {
            return Err(RookError::InvalidRngSeedState {
                reason: "L'Ecuyer-CMRG s1 triple out of range [0, m1) or all zero".to_owned(),
            });
        }
        if s2.iter().any(|&v| !(0..CMRG_M2).contains(&v)) || s2 == [0, 0, 0] {
            return Err(RookError::InvalidRngSeedState {
                reason: "L'Ecuyer-CMRG s2 triple out of range [0, m2) or all zero".to_owned(),
            });
        }
        Ok(Self { s1, s2 })
    }

    /// Advances `MRG32k3a` by one step and returns the combined residue in `1..=CMRG_M1`.
    ///
    /// # Returns
    /// Combined positive residue `z` in `1..=CMRG_M1`.
    pub fn step_residue(&mut self) -> u64 {
        let [s10, s11, s12] = self.s1;
        let p1_raw = 1_403_580_i64
            .saturating_mul(s11)
            .saturating_sub(810_728_i64.saturating_mul(s10))
            .checked_rem(CMRG_M1)
            .unwrap_or(0);
        let p1 = if p1_raw < 0 {
            p1_raw.saturating_add(CMRG_M1)
        } else {
            p1_raw
        };
        self.s1 = [s11, s12, p1];

        let [s20, s21, s22] = self.s2;
        let p2_raw = 527_612_i64
            .saturating_mul(s22)
            .saturating_sub(1_370_589_i64.saturating_mul(s20))
            .checked_rem(CMRG_M2)
            .unwrap_or(0);
        let p2 = if p2_raw < 0 {
            p2_raw.saturating_add(CMRG_M2)
        } else {
            p2_raw
        };
        self.s2 = [s21, s22, p2];

        let diff = p1.saturating_sub(p2);
        let z = if diff <= 0 {
            diff.saturating_add(CMRG_M1)
        } else {
            diff
        };
        u64::try_from(z).unwrap_or(1)
    }

    /// Draws an open-interval `(0, 1)` uniform double directly from `MRG32k3a` (`z / (m1 + 1)`).
    ///
    /// # Returns
    /// Uniform `f64` in `(0.0, 1.0)`.
    pub fn next_unit_f64(&mut self) -> f64 {
        let z = u32::try_from(self.step_residue()).unwrap_or(1);
        f64::from(z) / 4_294_967_088.0
    }

    /// Draws a 64-bit unsigned integer from two `MRG32k3a` steps.
    ///
    /// # Returns
    /// 64-bit pseudorandom word.
    pub fn next_u64(&mut self) -> u64 {
        let hi = self.step_residue().saturating_sub(1) & 0xffff_ffff;
        let lo = self.step_residue().saturating_sub(1) & 0xffff_ffff;
        (hi << 32) | lo
    }

    /// Jumps forward by $2^{127}$ steps (`parallel::nextRNGStream`).
    ///
    /// # Returns
    /// Independent [`LEcuyerCmrgState`] separated by $2^{127}$ transitions.
    #[must_use]
    pub fn next_stream(&self) -> Self {
        Self {
            s1: mat_vec_mod3(&CMRG_A1P127, self.s1, u128::from(4_294_967_087_u64)),
            s2: mat_vec_mod3(&CMRG_A2P127, self.s2, u128::from(4_294_944_443_u64)),
        }
    }

    /// Jumps forward by $2^{76}$ steps (`parallel::nextRNGSubStream`).
    ///
    /// # Returns
    /// Independent [`LEcuyerCmrgState`] separated by $2^{76}$ transitions.
    #[must_use]
    pub fn next_substream(&self) -> Self {
        Self {
            s1: mat_vec_mod3(&CMRG_A1P76, self.s1, u128::from(4_294_967_087_u64)),
            s2: mat_vec_mod3(&CMRG_A2P76, self.s2, u128::from(4_294_944_443_u64)),
        }
    }
}

/// Multiplies a $3 \times 3$ jump matrix `mat` by a 3-element state vector `vec` modulo `modulus`.
///
/// # Arguments
/// * `mat` - $3 \times 3$ jump matrix entries.
/// * `vec` - Non-negative 3-element state vector.
/// * `modulus` - Prime modulus (`m1` or `m2`).
///
/// # Returns
/// Multiplied 3-element state vector modulo `modulus`.
fn mat_vec_mod3(mat: &[[u64; 3]; 3], vec: [i64; 3], modulus: u128) -> [i64; 3] {
    let v0 = u128::try_from(vec[0]).unwrap_or(0);
    let v1 = u128::try_from(vec[1]).unwrap_or(0);
    let v2 = u128::try_from(vec[2]).unwrap_or(0);
    let row = |r: [u64; 3]| -> i64 {
        let acc = u128::from(r[0])
            .saturating_mul(v0)
            .saturating_add(u128::from(r[1]).saturating_mul(v1))
            .saturating_add(u128::from(r[2]).saturating_mul(v2));
        let rem = acc.checked_rem(modulus).unwrap_or(0);
        i64::try_from(rem).unwrap_or(0)
    };
    [row(mat[0]), row(mat[1]), row(mat[2])]
}

/// Internal Blackman & Vigna (2019) `xoshiro256++` 256-bit state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Xoshiro256PlusPlusState {
    /// Four 64-bit state words (not all zero).
    pub s: [u64; 4],
}

impl Xoshiro256PlusPlusState {
    /// Expands a 64-bit `seed` via `SplitMix64` into four non-zero `xoshiro256++` words.
    ///
    /// # Arguments
    /// * `seed` - 64-bit seed word.
    ///
    /// # Returns
    /// Initialized [`Xoshiro256PlusPlusState`].
    #[must_use]
    pub const fn from_seed(seed: u64) -> Self {
        let mut sm = SplitMix64State::from_seed(seed);
        Self {
            s: [sm.next_u64(), sm.next_u64(), sm.next_u64(), sm.next_u64()],
        }
    }

    /// Validates that `s` is not the degenerate all-zero state.
    ///
    /// # Arguments
    /// * `s` - Candidate 4-word state.
    ///
    /// # Returns
    /// Validated [`Xoshiro256PlusPlusState`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] if `s == [0, 0, 0, 0]`.
    pub fn try_new(s: [u64; 4]) -> RookResult<Self> {
        if s == [0, 0, 0, 0] {
            return Err(RookError::InvalidRngSeedState {
                reason: "Xoshiro256++ state cannot be all zeros".to_owned(),
            });
        }
        Ok(Self { s })
    }

    /// Advances `xoshiro256++` by one step and returns a 64-bit word.
    ///
    /// # Returns
    /// Uniform `u64` word.
    pub const fn next_u64(&mut self) -> u64 {
        let [mut s0, mut s1, mut s2, mut s3] = self.s;
        let result = s0.wrapping_add(s3).rotate_left(23).wrapping_add(s0);
        let t = s1 << 17;
        s2 ^= s0;
        s3 ^= s1;
        s1 ^= s2;
        s0 ^= s3;
        s2 ^= t;
        s3 = s3.rotate_left(45);
        self.s = [s0, s1, s2, s3];
        result
    }
}

/// Internal Steele, Lea, & Flood (2014) `SplitMix64` 64-bit state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitMix64State {
    /// Current 64-bit state word.
    pub state: u64,
}

impl SplitMix64State {
    /// Initializes `SplitMix64` from `seed`.
    ///
    /// # Arguments
    /// * `seed` - 64-bit seed word.
    ///
    /// # Returns
    /// Initialized [`SplitMix64State`].
    #[must_use]
    pub const fn from_seed(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Advances `SplitMix64` by one step and returns a mixed 64-bit word.
    ///
    /// # Returns
    /// Uniform `u64` word.
    pub const fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// Active PRNG engine state matching [`RngAlgorithm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RngCoreState {
    /// `MT19937` state.
    MersenneTwister(
        /// Boxed 624-word `MT19937` state keeping [`SessionRng`] compact on stack.
        Box<Mt19937State>,
    ),
    /// `L'Ecuyer-CMRG` state.
    LEcuyerCmrg(
        /// 6-word `MRG32k3a` state.
        LEcuyerCmrgState,
    ),
    /// `Xoshiro256++` state.
    Xoshiro256PlusPlus(
        /// 4-word `xoshiro256++` state.
        Xoshiro256PlusPlusState,
    ),
    /// `SplitMix64` state.
    SplitMix64(
        /// Single-word `SplitMix64` state.
        SplitMix64State,
    ),
}

impl RngCoreState {
    /// Constructs a freshly seeded [`RngCoreState`] for `alg` from a 32-bit `seed`.
    ///
    /// # Arguments
    /// * `alg` - Selected [`RngAlgorithm`].
    /// * `seed` - 32-bit unsigned seed word.
    ///
    /// # Returns
    /// Seeded [`RngCoreState`].
    #[must_use]
    pub fn seeded(alg: RngAlgorithm, seed: u32) -> Self {
        match alg {
            RngAlgorithm::MersenneTwister19937 => {
                Self::MersenneTwister(Box::new(Mt19937State::from_seed(seed)))
            }
            RngAlgorithm::LEcuyerCmrg => Self::LEcuyerCmrg(LEcuyerCmrgState::from_seed(seed)),
            RngAlgorithm::Xoshiro256PlusPlus => {
                Self::Xoshiro256PlusPlus(Xoshiro256PlusPlusState::from_seed(u64::from(seed)))
            }
            RngAlgorithm::SplitMix64 => {
                Self::SplitMix64(SplitMix64State::from_seed(u64::from(seed)))
            }
        }
    }

    /// Returns the [`RngAlgorithm`] variant corresponding to `self`.
    ///
    /// # Returns
    /// Active [`RngAlgorithm`].
    #[must_use]
    pub const fn algorithm(&self) -> RngAlgorithm {
        match self {
            Self::MersenneTwister(_) => RngAlgorithm::MersenneTwister19937,
            Self::LEcuyerCmrg(_) => RngAlgorithm::LEcuyerCmrg,
            Self::Xoshiro256PlusPlus(_) => RngAlgorithm::Xoshiro256PlusPlus,
            Self::SplitMix64(_) => RngAlgorithm::SplitMix64,
        }
    }
}

/// Per-session R 4.6 PRNG controller synchronized with `.GlobalEnv$.Random.seed`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRng {
    /// Active uniform generator core.
    pub core: RngCoreState,
    /// Active standard-normal generator method (`RNGkind()[2]`).
    pub normal_kind: NormalKind,
    /// Active discrete uniform sampler method (`RNGkind()[3]`).
    pub sample_kind: SampleKind,
    /// Cached second normal variate produced by `NormalKind::BoxMuller`.
    box_muller_spare: Option<f64>,
    /// Last 32-bit seed applied, preserved so `RNGkind()` re-initializes deterministically when switching algorithms.
    last_seed: u32,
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

    /// Updates `(kind, normal.kind, sample.kind)` (`RNGkind(...)`), returning the previous configuration.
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

    /// Seeds the generator (`set.seed(seed, kind, normal.kind, sample.kind)`), clearing any
    /// cached `Box-Muller` spare normal draw.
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

    /// Applies R version compatibility presets (`RNGversion("4.6.0")` vs `"3.5.0"`), returning
    /// the previous `[kind, normal_kind, sample_kind]` triple.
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

    /// Serializes the complete PRNG configuration and internal state into a finite, non-`NA`
    /// R `integer` vector suitable for `.GlobalEnv$.Random.seed`.
    ///
    /// Each 32-bit state word is stored as two non-negative 16-bit `RInteger` elements (`0..=65535`)
    /// so `0x8000_0000` (`i32::MIN`) never collides with `NA_integer_`.
    ///
    /// # Returns
    /// Lossless `.Random.seed` [`RInteger`] vector.
    #[must_use]
    pub fn to_random_seed_ints(&self) -> Vec<RInteger> {
        let header = self
            .core
            .algorithm()
            .header_code()
            .saturating_add(self.normal_kind.header_code().saturating_mul(100))
            .saturating_add(self.sample_kind.header_code().saturating_mul(10_000));
        let mut out = Vec::new();
        out.push(RInteger::from_raw_abi(header));
        push_u32_halves(&mut out, self.last_seed);
        match self.box_muller_spare {
            Some(spare) => {
                out.push(RInteger::ONE);
                push_u64_quarters(&mut out, spare.to_bits());
            }
            None => {
                out.push(RInteger::ZERO);
            }
        }
        match &self.core {
            RngCoreState::MersenneTwister(mt) => {
                let idx_u32 = u32::try_from(mt.index).unwrap_or(624);
                push_u32_halves(&mut out, idx_u32);
                for &word in &mt.mt {
                    push_u32_halves(&mut out, word);
                }
            }
            RngCoreState::LEcuyerCmrg(cmrg) => {
                for &v in cmrg.s1.iter().chain(cmrg.s2.iter()) {
                    let word = u32::try_from(v).unwrap_or(0);
                    push_u32_halves(&mut out, word);
                }
            }
            RngCoreState::Xoshiro256PlusPlus(xo) => {
                for &word in &xo.s {
                    push_u64_quarters(&mut out, word);
                }
            }
            RngCoreState::SplitMix64(sm) => {
                push_u64_quarters(&mut out, sm.state);
            }
        }
        out
    }

    /// Reconstructs a [`SessionRng`] bit-for-bit from a `.GlobalEnv$.Random.seed` integer slice.
    ///
    /// # Arguments
    /// * `ints` - R `integer` slice read from `.Random.seed`.
    ///
    /// # Returns
    /// Restored [`SessionRng`] producing the exact continuation stream.
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] (`E1201`) if `ints` contains `NA_integer_`,
    /// has a malformed header or length, or violates generator state invariants.
    pub fn from_random_seed_ints(ints: &[RInteger]) -> RookResult<Self> {
        let Some((&first, rest)) = ints.split_first() else {
            return Err(RookError::InvalidRngSeedState {
                reason: ".Random.seed is empty".to_owned(),
            });
        };
        if ints.iter().any(|x| x.is_na()) {
            return Err(RookError::InvalidRngSeedState {
                reason: ".Random.seed contains NA_integer_".to_owned(),
            });
        }
        let header = first.raw_abi();
        if header < 0 {
            return Err(RookError::InvalidRngSeedState {
                reason: format!(".Random.seed header cannot be negative ({header})"),
            });
        }
        let alg = RngAlgorithm::from_header_code(header.checked_rem(100).unwrap_or(0))?;
        let normal_kind = NormalKind::from_header_code(
            header
                .checked_div(100)
                .unwrap_or(0)
                .checked_rem(100)
                .unwrap_or(0),
        )?;
        let sample_kind = SampleKind::from_header_code(header.checked_div(10_000).unwrap_or(0))?;
        let mut words = Vec::with_capacity(rest.len());
        for &ri in rest {
            let raw = ri.raw_abi();
            if !(0..=0xffff).contains(&raw) {
                return Err(RookError::InvalidRngSeedState {
                    reason: format!(".Random.seed half-word {raw} outside 0..=65535"),
                });
            }
            words.push(u32::try_from(raw).unwrap_or(0));
        }
        let Some(&has_spare) = words.get(2) else {
            return Err(RookError::InvalidRngSeedState {
                reason: ".Random.seed truncated before Box-Muller spare flag".to_owned(),
            });
        };
        let spare_words = match has_spare {
            0 => 0_usize,
            1 => 4_usize,
            other => {
                return Err(RookError::InvalidRngSeedState {
                    reason: format!("invalid Box-Muller spare flag {other} in .Random.seed"),
                });
            }
        };
        let expected_words = 3_usize
            .saturating_add(spare_words)
            .saturating_add(core_u16_word_len(alg));
        if words.len() != expected_words {
            return Err(RookError::InvalidRngSeedState {
                reason: format!(
                    ".Random.seed length mismatch for {}: expected {} half-words, got {}",
                    alg.as_r_str(),
                    expected_words,
                    words.len()
                ),
            });
        }
        let mut cursor = WordCursor {
            words: &words,
            pos: 0,
        };
        let last_seed = cursor.read_u32();
        let _ = cursor.read_u16();
        let box_muller_spare = if has_spare == 1 {
            let val = f64::from_bits(cursor.read_u64());
            if !val.is_finite() {
                return Err(RookError::InvalidRngSeedState {
                    reason: "non-finite Box-Muller spare value in .Random.seed".to_owned(),
                });
            }
            Some(val)
        } else {
            None
        };
        let core = decode_core_state(alg, &mut cursor)?;
        Ok(Self {
            core,
            normal_kind,
            sample_kind,
            box_muller_spare,
            last_seed,
        })
    }

    /// Draws a raw 64-bit unsigned word from the active PRNG core.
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

    /// Draws an integer index uniformly from `0..bound` (`bound >= 1`) respecting [`Self::sample_kind`].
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

    /// Executes `sample.int(n, size, replace, prob, useHash)` returning 1-based R indices in `1..=n`.
    ///
    /// # Arguments
    /// * `n` - Population size (`>= 0`).
    /// * `size` - Requested sample count (`>= 0`).
    /// * `replace` - `true` for sampling with replacement, `false` for without replacement.
    /// * `prob` - Optional unnormalized non-negative probability weight slice of length `n`.
    /// * `use_hash` - Optional override enabling sparse hash-swap mode for unweighted `replace = FALSE`.
    ///
    /// # Returns
    /// Vector of `size` 1-based indices in `1..=n`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid `n`/`size` combinations (`size > 0 && n == 0`,
    /// `size > n` without replacement, mismatched/negative/`NA` weights, or too few positive weights).
    pub fn sample_int_1based(
        &mut self,
        n: usize,
        size: usize,
        replace: bool,
        prob: Option<&[f64]>,
        use_hash: Option<bool>,
    ) -> RookResult<Vec<usize>> {
        if size == 0 {
            if let Some(weights) = prob {
                let _ = validate_weights(weights, n, 0, replace)?;
            }
            return Ok(Vec::new());
        }
        if n == 0 {
            return Err(RookError::Runtime {
                message: "cannot take a sample of size > 0 from an empty population".to_owned(),
                span: None,
            });
        }
        if !replace && size > n {
            return Err(RookError::Runtime {
                message: "cannot take a sample larger than the population when 'replace = FALSE'"
                    .to_owned(),
                span: None,
            });
        }
        if let Some(weights) = prob {
            let total_w = validate_weights(weights, n, size, replace)?;
            return if replace {
                let alias = AliasTable::build(weights, total_w);
                let mut out = Vec::with_capacity(size);
                for _ in 0..size {
                    out.push(alias.sample_0based(self).saturating_add(1));
                }
                Ok(out)
            } else {
                Ok(sample_weighted_without_replacement(self, weights, size))
            };
        }
        if replace {
            let mut out = Vec::with_capacity(size);
            for _ in 0..size {
                out.push(self.next_index(n).saturating_add(1));
            }
            return Ok(out);
        }
        let sparse = use_hash.unwrap_or_else(|| n > 65_536 && size.saturating_mul(4) < n);
        Ok(if sparse {
            sample_unweighted_sparse_hash(self, n, size)
        } else {
            sample_unweighted_dense_pool(self, n, size)
        })
    }
}

/// Returns the exact number of 16-bit half-words required to encode `alg`'s state payload.
///
/// # Arguments
/// * `alg` - Selected [`RngAlgorithm`].
///
/// # Returns
/// Exact 16-bit half-word count.
const fn core_u16_word_len(alg: RngAlgorithm) -> usize {
    match alg {
        RngAlgorithm::MersenneTwister19937 => 1250,
        RngAlgorithm::LEcuyerCmrg => 12,
        RngAlgorithm::Xoshiro256PlusPlus => 16,
        RngAlgorithm::SplitMix64 => 4,
    }
}

/// Decodes the algorithm-specific [`RngCoreState`] body from a pre-validated [`WordCursor`].
///
/// # Arguments
/// * `alg` - Decoded [`RngAlgorithm`].
/// * `cursor` - Pre-validated `.Random.seed` half-word reader.
///
/// # Returns
/// Validated [`RngCoreState`].
///
/// # Errors
/// Returns [`RookError::InvalidRngSeedState`] when state invariants (all-zero or out-of-range) fail.
fn decode_core_state(alg: RngAlgorithm, cursor: &mut WordCursor<'_>) -> RookResult<RngCoreState> {
    match alg {
        RngAlgorithm::MersenneTwister19937 => {
            let idx = usize::try_from(cursor.read_u32()).unwrap_or(0);
            if idx > MT_N {
                return Err(RookError::InvalidRngSeedState {
                    reason: format!("MT19937 index {idx} exceeds {MT_N}"),
                });
            }
            let mut mt = [0_u32; MT_N];
            for slot in &mut mt {
                *slot = cursor.read_u32();
            }
            if mt.iter().all(|&w| w == 0) {
                return Err(RookError::InvalidRngSeedState {
                    reason: "MT19937 state array cannot be all zeros".to_owned(),
                });
            }
            Ok(RngCoreState::MersenneTwister(Box::new(Mt19937State {
                mt,
                index: idx,
            })))
        }
        RngAlgorithm::LEcuyerCmrg => {
            let s1 = [
                i64::from(cursor.read_u32()),
                i64::from(cursor.read_u32()),
                i64::from(cursor.read_u32()),
            ];
            let s2 = [
                i64::from(cursor.read_u32()),
                i64::from(cursor.read_u32()),
                i64::from(cursor.read_u32()),
            ];
            Ok(RngCoreState::LEcuyerCmrg(LEcuyerCmrgState::try_new(
                s1, s2,
            )?))
        }
        RngAlgorithm::Xoshiro256PlusPlus => {
            let s = [
                cursor.read_u64(),
                cursor.read_u64(),
                cursor.read_u64(),
                cursor.read_u64(),
            ];
            Ok(RngCoreState::Xoshiro256PlusPlus(
                Xoshiro256PlusPlusState::try_new(s)?,
            ))
        }
        RngAlgorithm::SplitMix64 => Ok(RngCoreState::SplitMix64(SplitMix64State::from_seed(
            cursor.read_u64(),
        ))),
    }
}

/// Appends a 32-bit unsigned word as two 16-bit non-negative [`RInteger`] values (`0..=65535`).
///
/// # Arguments
/// * `out` - Destination `.Random.seed` vector.
/// * `word` - 32-bit unsigned word.
fn push_u32_halves(out: &mut Vec<RInteger>, word: u32) {
    let hi = i32::try_from(word >> 16).unwrap_or(0);
    let lo = i32::try_from(word & 0xffff).unwrap_or(0);
    out.push(RInteger::from_raw_abi(hi));
    out.push(RInteger::from_raw_abi(lo));
}

/// Appends a 64-bit unsigned word as four 16-bit non-negative [`RInteger`] values (`0..=65535`).
///
/// # Arguments
/// * `out` - Destination `.Random.seed` vector.
/// * `word` - 64-bit unsigned word.
fn push_u64_quarters(out: &mut Vec<RInteger>, word: u64) {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = word.to_le_bytes();
    let lo = u32::from_le_bytes([b0, b1, b2, b3]);
    let hi = u32::from_le_bytes([b4, b5, b6, b7]);
    push_u32_halves(out, hi);
    push_u32_halves(out, lo);
}

/// Pre-validated half-word cursor over `.Random.seed` 16-bit payload words.
struct WordCursor<'a> {
    /// Pre-validated 16-bit half-word slice.
    words: &'a [u32],
    /// Current half-word offset.
    pos: usize,
}

impl WordCursor<'_> {
    /// Reads one 16-bit word (`0..=65535`).
    ///
    /// # Returns
    /// 16-bit unsigned word.
    fn read_u16(&mut self) -> u32 {
        let w = self.words.get(self.pos).copied().unwrap_or(0);
        self.pos = self.pos.saturating_add(1);
        w
    }

    /// Reads one 32-bit unsigned word from two consecutive 16-bit halves.
    ///
    /// # Returns
    /// Reconstructed `u32`.
    fn read_u32(&mut self) -> u32 {
        let hi = self.read_u16();
        let lo = self.read_u16();
        (hi << 16) | lo
    }

    /// Reads one 64-bit unsigned word from four consecutive 16-bit quarters.
    ///
    /// # Returns
    /// Reconstructed `u64`.
    fn read_u64(&mut self) -> u64 {
        let hi = u64::from(self.read_u32());
        let lo = u64::from(self.read_u32());
        (hi << 32) | lo
    }
}

/// Converts a 64-bit pseudorandom word into an open-interval `(0.0, 1.0)` `f64` without rounding
/// `u64::MAX` up to `1.0` (`((bits >> 12) + 0.5) * 2^-52`, bounded in `[2^-53, 1 - 2^-53]`).
///
/// # Arguments
/// * `bits` - 64-bit unsigned word.
///
/// # Returns
/// Exact 53-bit midpoint in `(0.0, 1.0)`.
#[must_use]
pub fn u64_to_unit_open_f64(bits: u64) -> f64 {
    (u64_to_f64_exact_53(bits >> 12) + 0.5) * INV_TWO_POW_52
}

/// Converts an integer `val` (`<= 2^53`) to `f64` with zero `as` casts and zero branches.
///
/// # Arguments
/// * `val` - Unsigned 64-bit integer.
///
/// # Returns
/// Exact `f64` representation for `val <= 2^53`.
#[must_use]
pub fn u64_to_f64_exact_53(val: u64) -> f64 {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = val.to_le_bytes();
    let lo = u32::from_le_bytes([b0, b1, b2, b3]);
    let hi = u32::from_le_bytes([b4, b5, b6, b7]);
    f64::from(hi).mul_add(TWO_POW_32_F64, f64::from(lo))
}

/// Evaluates `Phi^-1(u)` for `u` in `(0, 1)` to full 53-bit IEEE-754 precision using
/// M. J. Wichura's (1988) `Algorithm AS 241` piecewise minimax rational approximations.
///
/// # Arguments
/// * `u` - Open-interval uniform probability in `(0.0, 1.0)`.
///
/// # Returns
/// Standard normal quantile `Phi^-1(u)`.
#[must_use]
#[allow(clippy::excessive_precision)]
pub fn inv_std_normal_wichura(u: f64) -> f64 {
    let q = u - 0.5;
    if q.abs() <= 0.425 {
        let r = q.mul_add(-q, 0.180_625);
        let num = eval_poly8(
            r,
            [
                3.387_132_872_796_366_608_e0,
                1.331_416_678_917_843_774_5e2,
                1.971_590_950_306_551_442_7e3,
                1.373_169_376_550_946_112_5e4,
                4.592_195_393_154_987_145_7e4,
                6.726_577_092_700_870_085_3e4,
                3.343_057_558_358_812_810_5e4,
                2.509_080_928_730_122_672_7e3,
            ],
        );
        let den = eval_poly8(
            r,
            [
                1.0,
                4.231_333_070_160_091_125_2e1,
                6.871_870_074_920_579_083_0e2,
                5.394_196_021_424_751_107_7e3,
                2.121_379_430_158_659_586_7e4,
                3.930_789_580_009_271_061_0e4,
                2.872_908_573_572_194_267_4e4,
                5.226_495_278_852_854_561_0e3,
            ],
        );
        return q * num / den;
    }
    let tail_p = if q < 0.0 { u } else { 1.0 - u };
    let r = (-tail_p.ln()).sqrt();
    let val = if r <= 5.0 {
        let s = r - 1.6;
        let num = eval_poly8(
            s,
            [
                1.423_437_110_749_683_577_34e0,
                4.630_337_846_156_545_295_90e0,
                5.769_497_221_460_691_405_50e0,
                3.647_848_324_763_204_605_04e0,
                1.270_458_252_452_368_382_58e0,
                2.417_807_251_774_506_117_70e-1,
                2.272_384_498_926_918_458_33e-2,
                7.745_450_142_783_414_076_40e-4,
            ],
        );
        let den = eval_poly8(
            s,
            [
                1.0,
                2.053_191_626_637_758_821_87e0,
                1.676_384_830_183_803_849_40e0,
                6.897_673_349_851_000_045_50e-1,
                1.481_039_764_274_800_745_90e-1,
                1.519_866_656_361_645_719_66e-2,
                5.475_938_084_995_344_946_00e-4,
                1.050_750_071_644_416_843_24e-9,
            ],
        );
        num / den
    } else {
        let s = r - 5.0;
        let num = eval_poly8(
            s,
            [
                6.657_904_643_501_103_777_20e0,
                5.463_784_911_164_114_369_90e0,
                1.784_826_539_917_291_335_80e0,
                2.965_605_718_285_048_912_30e-1,
                2.653_218_952_657_612_309_30e-2,
                1.242_660_947_388_078_438_60e-3,
                2.711_555_568_743_487_578_15e-5,
                2.010_334_399_292_288_132_65e-7,
            ],
        );
        let den = eval_poly8(
            s,
            [
                1.0,
                5.998_322_065_558_879_376_90e-1,
                1.369_298_809_227_358_053_10e-1,
                1.487_536_129_085_061_485_25e-2,
                7.868_691_311_456_132_591_00e-4,
                1.846_318_317_510_054_681_80e-5,
                1.421_511_758_316_445_888_70e-7,
                2.044_263_103_389_939_785_64e-15,
            ],
        );
        num / den
    };
    if q < 0.0 { -val } else { val }
}

/// Evaluates a degree-7 polynomial `sum_{k=0..7} c[k] * x^k` via Horner's scheme.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `coeffs` - Ascending polynomial coefficients `[c0, c1, ..., c7]`.
///
/// # Returns
/// Evaluated polynomial scalar.
#[must_use]
#[allow(clippy::missing_const_for_fn)]
fn eval_poly8(x: f64, coeffs: [f64; 8]) -> f64 {
    let [c0, c1, c2, c3, c4, c5, c6, c7] = coeffs;
    c7.mul_add(x, c6)
        .mul_add(x, c5)
        .mul_add(x, c4)
        .mul_add(x, c3)
        .mul_add(x, c2)
        .mul_add(x, c1)
        .mul_add(x, c0)
}

/// Validates probability weights passed to `sample` / `sample.int`.
///
/// # Arguments
/// * `weights` - Candidate weight vector.
/// * `n` - Population size (`weights.len()` must equal `n`).
/// * `size` - Requested sample size.
/// * `replace` - Whether sampling is with replacement.
///
/// # Returns
/// Positive sum of all weights (`> 0.0` when `size > 0`).
///
/// # Errors
/// Returns [`RookError::Runtime`] on length mismatch, `NA`/`NaN`/`Inf`, negative weights,
/// or fewer positive weights than required for `size`.
fn validate_weights(weights: &[f64], n: usize, size: usize, replace: bool) -> RookResult<f64> {
    if weights.len() != n {
        return Err(RookError::Runtime {
            message: "incorrect number of probabilities".to_owned(),
            span: None,
        });
    }
    let mut sum = 0.0_f64;
    let mut pos_count = 0_usize;
    for &w in weights {
        if !w.is_finite() {
            return Err(RookError::Runtime {
                message: "NA or non-finite values not allowed in 'prob'".to_owned(),
                span: None,
            });
        }
        if w < 0.0 {
            return Err(RookError::Runtime {
                message: "negative probability".to_owned(),
                span: None,
            });
        }
        if w > 0.0 {
            sum += w;
            pos_count = pos_count.saturating_add(1);
        }
    }
    if size > 0 && pos_count == 0 {
        return Err(RookError::Runtime {
            message: "too few positive probabilities".to_owned(),
            span: None,
        });
    }
    if !replace && size > pos_count {
        return Err(RookError::Runtime {
            message: "too few positive probabilities".to_owned(),
            span: None,
        });
    }
    Ok(sum)
}

/// Vose's (1991) `O(n)` build / `O(1)` draw discrete probability alias table.
#[derive(Debug, Clone)]
pub struct AliasTable {
    /// Scaled acceptance probabilities `q[i]` in `[0, 1]`.
    prob: Vec<f64>,
    /// Fallback alias bucket indices.
    alias: Vec<usize>,
}

impl AliasTable {
    /// Builds an [`AliasTable`] from validated non-negative `weights` with positive `total_weight`.
    ///
    /// # Arguments
    /// * `weights` - Non-negative finite weight slice (`!weights.is_empty()`).
    /// * `total_weight` - Positive sum of `weights`.
    ///
    /// # Returns
    /// Constructed [`AliasTable`].
    #[must_use]
    pub fn build(weights: &[f64], total_weight: f64) -> Self {
        let n = weights.len();
        let n_f64 = u64_to_f64_exact_53(u64::try_from(n).unwrap_or(1));
        let scale = n_f64 / total_weight;
        let mut prob: Vec<f64> = weights.iter().map(|&w| w * scale).collect();
        let mut alias = vec![0_usize; n];
        let mut small = Vec::with_capacity(n);
        let mut large = Vec::with_capacity(n);
        for (idx, &p) in prob.iter().enumerate() {
            if p < 1.0 {
                small.push(idx);
            } else {
                large.push(idx);
            }
        }
        while let (Some(s_idx), Some(l_idx)) = (small.pop(), large.pop()) {
            let _ = alias
                .get_mut(s_idx)
                .map(|a_slot| core::mem::replace(a_slot, l_idx));
            let ps = prob.get(s_idx).copied().unwrap_or(0.0);
            let pl = prob.get(l_idx).copied().unwrap_or(1.0);
            let updated_pl = (pl + ps) - 1.0;
            let _ = prob
                .get_mut(l_idx)
                .map(|l_slot| core::mem::replace(l_slot, updated_pl));
            if updated_pl < 1.0 {
                small.push(l_idx);
            } else {
                large.push(l_idx);
            }
        }
        for idx in large.into_iter().chain(small) {
            let _ = prob.get_mut(idx).map(|slot| core::mem::replace(slot, 1.0));
        }
        Self { prob, alias }
    }

    /// Draws one 0-based discrete outcome in `O(1)` time.
    ///
    /// # Arguments
    /// * `rng` - Active [`SessionRng`].
    ///
    /// # Returns
    /// 0-based outcome index in `0..self.prob.len()`.
    pub fn sample_0based(&self, rng: &mut SessionRng) -> usize {
        let col = rng.next_index(self.prob.len());
        let p = self.prob.get(col).copied().unwrap_or(1.0);
        if p >= 1.0 || rng.next_unit_open_f64() < p {
            col
        } else {
            self.alias.get(col).copied().unwrap_or(col)
        }
    }
}

/// Samples `size` unique 1-based indices without replacement from `1..=n` using partial
/// Fisher-Yates swaps on a dense `O(n)` pool.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `n` - Population size (`>= size`).
/// * `size` - Number of draws (`<= n`).
///
/// # Returns
/// Vector of `size` unique 1-based indices.
fn sample_unweighted_dense_pool(rng: &mut SessionRng, n: usize, size: usize) -> Vec<usize> {
    let mut pool: Vec<usize> = (1..=n).collect();
    let mut out = Vec::with_capacity(size);
    for step in 0..size {
        let remaining = n.saturating_sub(step);
        let offset = rng.next_index(remaining);
        let pick_pos = step.saturating_add(offset);
        let chosen = pool.get(pick_pos).copied().unwrap_or(1);
        pool.swap(step, pick_pos);
        out.push(chosen);
    }
    out
}

/// Samples `size` unique 1-based indices without replacement from `1..=n` in `O(size log size)`
/// memory and time using a sparse virtual Fisher-Yates map (`useHash = TRUE`).
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `n` - Population size (`>= size`).
/// * `size` - Number of draws (`<= n`).
///
/// # Returns
/// Vector of `size` unique 1-based indices.
fn sample_unweighted_sparse_hash(rng: &mut SessionRng, n: usize, size: usize) -> Vec<usize> {
    let mut table: BTreeMap<usize, usize> = BTreeMap::new();
    let mut out = Vec::with_capacity(size);
    for step in 0..size {
        let remaining = n.saturating_sub(step);
        let pick_pos = step.saturating_add(rng.next_index(remaining));
        let chosen = table
            .get(&pick_pos)
            .copied()
            .unwrap_or_else(|| pick_pos.saturating_add(1));
        let head = table
            .get(&step)
            .copied()
            .unwrap_or_else(|| step.saturating_add(1));
        let _ = table.insert(pick_pos, head);
        out.push(chosen);
    }
    out
}

/// Samples `size` unique 1-based indices without replacement according to sequential weight
/// renormalization using an exact bottom-up binary segment tree (`O((n + size) log n)`).
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `weights` - Validated non-negative weight slice with `>= size` positive entries.
/// * `size` - Number of draws.
///
/// # Returns
/// Vector of `size` unique 1-based indices.
fn sample_weighted_without_replacement(
    rng: &mut SessionRng,
    weights: &[f64],
    size: usize,
) -> Vec<usize> {
    let base = weights.len().next_power_of_two();
    let mut seg = vec![0.0_f64; base.saturating_mul(2)];
    for (idx_0, &w) in weights.iter().enumerate() {
        let leaf = base.saturating_add(idx_0);
        let _ = seg.get_mut(leaf).map(|slot| core::mem::replace(slot, w));
    }
    for internal in (1..base).rev() {
        let left_v = seg.get(internal.saturating_mul(2)).copied().unwrap_or(0.0);
        let right_v = seg
            .get(internal.saturating_mul(2).saturating_add(1))
            .copied()
            .unwrap_or(0.0);
        let _ = seg
            .get_mut(internal)
            .map(|slot| core::mem::replace(slot, left_v + right_v));
    }
    let mut out = Vec::with_capacity(size);
    for _ in 0..size {
        let root_sum = seg.get(1).copied().unwrap_or(0.0);
        let mut target = rng.next_unit_open_f64() * root_sum;
        let mut node = 1_usize;
        while node < base {
            let left = node.saturating_mul(2);
            let right = left.saturating_add(1);
            let left_w = seg.get(left).copied().unwrap_or(0.0);
            let right_w = seg.get(right).copied().unwrap_or(0.0);
            if left_w > 0.0 && (right_w <= 0.0 || target < left_w) {
                node = left;
            } else {
                target -= left_w;
                node = right;
            }
        }
        let chosen_0 = node.saturating_sub(base);
        out.push(chosen_0.saturating_add(1));
        let _ = seg.get_mut(node).map(|slot| core::mem::replace(slot, 0.0));
        let mut cur = node >> 1;
        while cur >= 1 {
            let lw = seg.get(cur.saturating_mul(2)).copied().unwrap_or(0.0);
            let rw = seg
                .get(cur.saturating_mul(2).saturating_add(1))
                .copied()
                .unwrap_or(0.0);
            let _ = seg
                .get_mut(cur)
                .map(|slot| core::mem::replace(slot, lw + rw));
            cur >>= 1;
        }
    }
    out
}
