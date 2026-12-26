// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Uniform `PRNG` core engines (`MT19937`, `L'Ecuyer-CMRG`, `Xoshiro256++`, and `SplitMix64`).

use super::RngAlgorithm;
use rook_error::{RookError, RookResult};

/// `MT19937` state vector word count (`624`).
pub(super) const MT_N: usize = 624;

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

/// Internal `MT19937` 624-word state vector and read cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mt19937State {
    /// 624 32-bit state words.
    pub(super) mt: [u32; MT_N],
    /// Next unread state index (`0..=624`; `624` triggers a twist step).
    pub(super) index: usize,
}

impl Mt19937State {
    /// Initializes an `MT19937` state array from a 32-bit `seed`.
    ///
    /// Uses Matsumoto & Nishimura's multiplier `1_812_433_253`.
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

/// Active `PRNG` engine state matching [`RngAlgorithm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RngCoreState {
    /// `MT19937` state.
    MersenneTwister(
        /// Boxed 624-word `MT19937` state keeping `SessionRng` compact on stack.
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
