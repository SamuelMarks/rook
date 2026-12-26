// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exact 53-bit integer-to-double conversions, `.Random.seed` codec, and Wichura `AS 241` inversion.

use super::engines::MT_N;
use super::{
    LEcuyerCmrgState, Mt19937State, NormalKind, RngAlgorithm, RngCoreState, SampleKind, SessionRng,
    SplitMix64State, Xoshiro256PlusPlusState,
};
use rook_core::RInteger;
use rook_error::{RookError, RookResult};

/// Exact multiplier `2^-52` mapping 52-bit midpoints `(k + 0.5)` strictly into `(0.0, 1.0)`.
const INV_TWO_POW_52: f64 = 1.0 / 4_503_599_627_370_496.0;

/// Exact multiplier $2^{32}$ used when combining two 32-bit halves into an `f64` without `as` casts.
const TWO_POW_32_F64: f64 = 4_294_967_296.0;

/// Converts a 64-bit pseudorandom word into an open-interval `(0.0, 1.0)` `f64`.
///
/// Uses `((bits >> 12) + 0.5) * 2^-52`, bounded in `[2^-53, 1 - 2^-53]` without rounding `u64::MAX` to `1.0`.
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

/// Evaluates `Phi^-1(u)` for `u` in `(0, 1)` to full 53-bit IEEE-754 precision.
///
/// Uses M. J. Wichura's (1988) `Algorithm AS 241` piecewise minimax rational approximations.
///
/// # Arguments
/// * `u` - Open-interval uniform probability in `(0.0, 1.0)`.
///
/// # Returns
/// Standard normal quantile `Phi^-1(u)`.
#[must_use]
pub fn inv_std_normal_wichura(u: f64) -> f64 {
    let q = u - 0.5;
    if q.abs() <= 0.425 {
        return wichura_central(q);
    }
    let tail_p = if q < 0.0 { u } else { 1.0 - u };
    let r = (-tail_p.ln()).sqrt();
    let val = if r <= 5.0 {
        wichura_near_tail(r)
    } else {
        wichura_far_tail(r)
    };
    if q < 0.0 { -val } else { val }
}

/// Evaluates Wichura `AS 241` central rational approximation (`|u - 0.5| <= 0.425`).
///
/// # Arguments
/// * `q` - Centered probability `u - 0.5`.
///
/// # Returns
/// Standard normal quantile in the central interval.
#[must_use]
#[allow(
    clippy::excessive_precision,
    reason = "Wichura AS 241 published minimax rational table constants"
)]
const fn wichura_central(q: f64) -> f64 {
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
    q * num / den
}

/// Evaluates Wichura `AS 241` intermediate tail rational approximation (`r <= 5.0`).
///
/// # Arguments
/// * `r` - Transformed tail scale `sqrt(-ln(tail_p))`.
///
/// # Returns
/// Unsigned normal quantile magnitude.
#[must_use]
#[allow(
    clippy::excessive_precision,
    reason = "Wichura AS 241 published minimax rational table constants"
)]
const fn wichura_near_tail(r: f64) -> f64 {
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
}

/// Evaluates Wichura `AS 241` extreme tail rational approximation (`r > 5.0`).
///
/// # Arguments
/// * `r` - Transformed tail scale `sqrt(-ln(tail_p))`.
///
/// # Returns
/// Unsigned normal quantile magnitude.
#[must_use]
#[allow(
    clippy::excessive_precision,
    reason = "Wichura AS 241 published minimax rational table constants"
)]
const fn wichura_far_tail(r: f64) -> f64 {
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
const fn eval_poly8(x: f64, coeffs: [f64; 8]) -> f64 {
    let [c0, c1, c2, c3, c4, c5, c6, c7] = coeffs;
    c7.mul_add(x, c6)
        .mul_add(x, c5)
        .mul_add(x, c4)
        .mul_add(x, c3)
        .mul_add(x, c2)
        .mul_add(x, c1)
        .mul_add(x, c0)
}

impl SessionRng {
    /// Serializes the active `PRNG` configuration and state into `.GlobalEnv$.Random.seed` integers.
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
        let (words, has_spare) = decode_random_seed_half_words(rest, alg)?;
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
}

/// Validates 16-bit half-word payload elements and exact expected word count for `.Random.seed`.
///
/// # Arguments
/// * `rest` - Non-header `.Random.seed` elements.
/// * `alg` - Decoded [`RngAlgorithm`].
///
/// # Returns
/// `(half_words, has_spare_flag)` pair.
///
/// # Errors
/// Returns [`RookError::InvalidRngSeedState`] on out-of-range half-words, bad spare flag, or wrong length.
fn decode_random_seed_half_words(
    rest: &[RInteger],
    alg: RngAlgorithm,
) -> RookResult<(Vec<u32>, u32)> {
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
    Ok((words, has_spare))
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

/// Decodes the algorithm-specific [`RngCoreState`] body from a pre-validated `WordCursor`.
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
