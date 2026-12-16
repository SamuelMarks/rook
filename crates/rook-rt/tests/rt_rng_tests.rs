// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit tests for `rook-rt::rng`.
//!
//! Covers all four `RngAlgorithm` engines, `NormalKind` (`Inversion` Wichura AS 241 and
//! `Box-Muller` spare caching), `SampleKind` (`Rejection` and `Rounding`), `.Random.seed`
//! serialization/validation across every valid and invalid branch, `RNGversion`, `L'Ecuyer-CMRG`
//! `2^76` / `2^127` stream jumping, and discrete sampling (`AliasTable`, dense Fisher-Yates,
//! sparse hash Fisher-Yates, and segment-tree sequential weighted without-replacement sampling).
#![allow(clippy::too_many_lines)]

use rook_core::RInteger;
use rook_error::{RookResult, ensure};
use rook_rt::{
    AliasTable, DEFAULT_INITIAL_SEED, LEcuyerCmrgState, Mt19937State, NormalKind, RngAlgorithm,
    RngCoreState, SampleKind, SessionRng, SplitMix64State, Xoshiro256PlusPlusState,
    inv_std_normal_wichura, u64_to_f64_exact_53, u64_to_unit_open_f64,
};
use std::collections::BTreeSet;

/// Verifies `RngAlgorithm`, `NormalKind`, `SampleKind` string parsing, canonical formatting,
/// `RNGversion`, and deterministic seeding across all four PRNG cores.
///
/// # Returns
/// `Ok(())` when all assertions succeed.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn rng_enums_parsing_rngversion_and_all_four_engines_cover_all_branches() -> RookResult<()> {
    ensure(
        RngAlgorithm::from_r_str("default")? == RngAlgorithm::MersenneTwister19937
            && RngAlgorithm::from_r_str("Mersenne-Twister")? == RngAlgorithm::MersenneTwister19937
            && RngAlgorithm::from_r_str("MT19937")? == RngAlgorithm::MersenneTwister19937
            && RngAlgorithm::from_r_str("L'Ecuyer-CMRG")? == RngAlgorithm::LEcuyerCmrg
            && RngAlgorithm::from_r_str("LEcuyer-CMRG")? == RngAlgorithm::LEcuyerCmrg
            && RngAlgorithm::from_r_str("Xoshiro256++")? == RngAlgorithm::Xoshiro256PlusPlus
            && RngAlgorithm::from_r_str("Xoshiro256PlusPlus")? == RngAlgorithm::Xoshiro256PlusPlus
            && RngAlgorithm::from_r_str("SplitMix64")? == RngAlgorithm::SplitMix64
            && RngAlgorithm::from_r_str("unknown").is_err(),
        "RngAlgorithm::from_r_str mismatch",
    )?;
    ensure(
        RngAlgorithm::MersenneTwister19937.as_r_str() == "Mersenne-Twister"
            && RngAlgorithm::LEcuyerCmrg.as_r_str() == "L'Ecuyer-CMRG"
            && RngAlgorithm::Xoshiro256PlusPlus.as_r_str() == "Xoshiro256++"
            && RngAlgorithm::SplitMix64.as_r_str() == "SplitMix64",
        "RngAlgorithm::as_r_str mismatch",
    )?;

    ensure(
        NormalKind::from_r_str("default")? == NormalKind::Inversion
            && NormalKind::from_r_str("Inversion")? == NormalKind::Inversion
            && NormalKind::from_r_str("Box-Muller")? == NormalKind::BoxMuller
            && NormalKind::from_r_str("BoxMuller")? == NormalKind::BoxMuller
            && NormalKind::from_r_str("bad").is_err()
            && NormalKind::Inversion.as_r_str() == "Inversion"
            && NormalKind::BoxMuller.as_r_str() == "Box-Muller",
        "NormalKind mismatch",
    )?;

    ensure(
        SampleKind::from_r_str("default")? == SampleKind::Rejection
            && SampleKind::from_r_str("Rejection")? == SampleKind::Rejection
            && SampleKind::from_r_str("Rounding")? == SampleKind::Rounding
            && SampleKind::from_r_str("bad").is_err()
            && SampleKind::Rejection.as_r_str() == "Rejection"
            && SampleKind::Rounding.as_r_str() == "Rounding",
        "SampleKind mismatch",
    )?;

    let mut rng = SessionRng::default();
    ensure(
        rng.kinds() == ["Mersenne-Twister", "Inversion", "Rejection"],
        "default SessionRng kinds mismatch",
    )?;

    // Exercise MT19937 beyond 624 draws (> 2 full twists!).
    let mut sum_u = 0.0_f64;
    for _ in 0..700 {
        let u = rng.next_unit_open_f64();
        ensure(u > 0.0 && u < 1.0, "MT19937 unit open range")?;
        sum_u += u;
    }
    ensure(sum_u > 250.0 && sum_u < 450.0, "MT19937 empirical mean")?;
    ensure(
        rng.next_standard_exp() > 0.0,
        "standard exponential positive",
    )?;
    ensure(
        rng.next_standard_normal().is_finite(),
        "Inversion normal draw finite",
    )?;

    // set_kinds when unchanged vs changed.
    let prev0 = rng.set_kinds(
        Some(RngAlgorithm::MersenneTwister19937),
        Some(NormalKind::Inversion),
        None,
    );
    ensure(prev0[0] == "Mersenne-Twister", "unchanged set_kinds")?;

    let prev1 = rng.set_kinds(
        Some(RngAlgorithm::LEcuyerCmrg),
        Some(NormalKind::BoxMuller),
        Some(SampleKind::Rounding),
    );
    ensure(
        prev1 == ["Mersenne-Twister", "Inversion", "Rejection"]
            && rng.kinds() == ["L'Ecuyer-CMRG", "Box-Muller", "Rounding"],
        "updated set_kinds mismatch",
    )?;

    // Box-Muller draws in pairs (first computes & caches spare, second consumes spare).
    let bm1 = rng.next_standard_normal();
    let bm2 = rng.next_standard_normal();
    ensure(
        bm1.is_finite() && bm2.is_finite() && (bm1 - bm2).abs() > 1e-12,
        "Box-Muller pair",
    )?;
    let cmrg_word = rng.next_u64();
    ensure(cmrg_word != rng.next_u64(), "LEcuyerCmrg next_u64 advances")?;

    // Switch to Xoshiro256++ and SplitMix64 via set_seed (with Some and None seed/kinds).
    rng.set_seed(
        Some(-42),
        Some(RngAlgorithm::Xoshiro256PlusPlus),
        Some(NormalKind::Inversion),
        Some(SampleKind::Rejection),
    );
    let xo_u = rng.next_unit_open_f64();
    let xo_w = rng.next_u64();
    ensure(xo_u > 0.0 && xo_u < 1.0 && xo_w != 0, "Xoshiro256++ draw")?;

    rng.set_seed(None, Some(RngAlgorithm::SplitMix64), None, None);
    let split_u = rng.next_unit_open_f64();
    let split_w = rng.next_u64();
    ensure(
        split_u > 0.0 && split_u < 1.0 && split_w != 0,
        "SplitMix64 draw",
    )?;

    // set_seed with None algorithm preserves current SplitMix64 algorithm.
    rng.set_seed(Some(123), None, None, None);
    ensure(
        rng.core.algorithm() == RngAlgorithm::SplitMix64,
        "preserved alg on set_seed",
    )?;

    // RNGversion < 3.6 vs >= 3.6 and error branches.
    let old_k = rng.apply_rng_version("3.5.3")?;
    ensure(
        old_k[0] == "SplitMix64" && rng.kinds() == ["Mersenne-Twister", "Inversion", "Rounding"],
        "RNGversion 3.5.3 -> Rounding",
    )?;
    let _ = rng.apply_rng_version("4.6")?;
    ensure(
        rng.kinds() == ["Mersenne-Twister", "Inversion", "Rejection"],
        "RNGversion 4.6 -> Rejection",
    )?;
    ensure(
        rng.apply_rng_version("bad").is_err(),
        "malformed major/minor",
    )?;
    ensure(rng.apply_rng_version("4.x").is_err(), "malformed minor")?;
    ensure(rng.apply_rng_version("4.6.rc1").is_err(), "malformed patch")?;

    // Direct helper and state checks.
    let mut mt = Mt19937State::from_seed(DEFAULT_INITIAL_SEED);
    ensure(
        mt.next_u32() == Mt19937State::from_seed(DEFAULT_INITIAL_SEED).next_u32(),
        "mt det",
    )?;
    let mut sm = SplitMix64State::from_seed(1);
    ensure(sm.next_u64() != 0, "sm non-zero")?;
    let mut xo = Xoshiro256PlusPlusState::from_seed(7);
    ensure(xo.next_u64() != 0, "xo non-zero")?;
    ensure(
        Xoshiro256PlusPlusState::try_new([0, 0, 0, 0]).is_err(),
        "xo all-zero rejected",
    )?;
    ensure(
        Xoshiro256PlusPlusState::try_new([1, 0, 0, 0]).is_ok(),
        "xo valid",
    )?;
    ensure(
        u64_to_f64_exact_53(9_007_199_254_740_992).to_bits()
            == 9_007_199_254_740_992.0_f64.to_bits(),
        "2^53 exact",
    )?;
    ensure(
        u64_to_unit_open_f64(0) > 0.0 && u64_to_unit_open_f64(u64::MAX) < 1.0,
        "open bounds",
    )?;

    // Wichura AS 241 all 3 rational intervals (central |q|<=0.425, intermediate r<=5, extreme r>5) and both signs.
    let z_mid = inv_std_normal_wichura(0.5);
    let z_c = inv_std_normal_wichura(0.841_344_746_068_542_9);
    let z_tail_lo = inv_std_normal_wichura(1e-4);
    let z_tail_hi = inv_std_normal_wichura(1.0 - 1e-4);
    let dyadic_tail = 2.0_f64.powi(-40);
    let z_ext_lo = inv_std_normal_wichura(dyadic_tail);
    let z_ext_hi = inv_std_normal_wichura(1.0 - dyadic_tail);
    ensure(
        z_mid.abs() < 1e-15
            && (z_c - 1.0).abs() < 1e-14
            && (z_tail_lo + z_tail_hi).abs() < 1e-10
            && z_ext_lo < -7.0
            && (z_ext_lo + z_ext_hi).abs() < 1e-14,
        "Wichura AS 241 accuracy across all regions",
    )?;
    Ok(())
}

/// Verifies `.Random.seed` round-trip serialization across all four engines, Box-Muller spare state,
/// `L'Ecuyer-CMRG` jump matrices, and every corrupt `.Random.seed` validation branch.
///
/// # Returns
/// `Ok(())` when all round-trip and validation checks succeed.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn random_seed_serialization_cmrg_jumps_and_corrupt_seed_errors() -> RookResult<()> {
    for alg in [
        RngAlgorithm::MersenneTwister19937,
        RngAlgorithm::LEcuyerCmrg,
        RngAlgorithm::Xoshiro256PlusPlus,
        RngAlgorithm::SplitMix64,
    ] {
        let mut a = SessionRng::new_with_seed(2026);
        a.set_seed(
            Some(2026),
            Some(alg),
            Some(NormalKind::BoxMuller),
            Some(if alg == RngAlgorithm::SplitMix64 {
                SampleKind::Rounding
            } else {
                SampleKind::Rejection
            }),
        );
        // Draw 1 normal so Box-Muller spare is populated (`Some(spare)` branch)!
        let _ = a.next_standard_normal();
        let seed_vec = a.to_random_seed_ints();
        ensure(
            seed_vec.iter().all(|x| !x.is_na()),
            ".Random.seed free of NA",
        )?;
        let mut b = SessionRng::from_random_seed_ints(&seed_vec)?;
        for _ in 0..16 {
            let na = a.next_standard_normal();
            let nb = b.next_standard_normal();
            ensure(
                na.to_bits() == nb.to_bits(),
                "exact bit-for-bit continuation after restore",
            )?;
        }
        // Also test when spare is None (`0` flag branch).
        let seed_no_spare = a.to_random_seed_ints();
        let mut c = SessionRng::from_random_seed_ints(&seed_no_spare)?;
        ensure(
            a.next_u64() == c.next_u64(),
            "exact continuation without spare",
        )?;
    }

    // L'Ecuyer-CMRG stream/substream jump matrices and domain checks.
    let mut cmrg = LEcuyerCmrgState::from_seed(99);
    let stream2 = cmrg.next_stream();
    let substream2 = cmrg.next_substream();
    ensure(
        stream2 != cmrg && substream2 != cmrg && stream2 != substream2,
        "CMRG stream/substream jumps distinct",
    )?;
    // Run enough CMRG steps to exercise positive and negative modular residues (p1_raw < 0, p2_raw < 0, diff <= 0).
    for _ in 0..200 {
        let r = cmrg.step_residue();
        ensure((1..=4_294_967_087).contains(&r), "CMRG residue in [1, m1]")?;
    }
    ensure(
        LEcuyerCmrgState::try_new([0, 0, 0], [1, 1, 1]).is_err(),
        "s1 all zero",
    )?;
    ensure(
        LEcuyerCmrgState::try_new([-1, 1, 1], [1, 1, 1]).is_err(),
        "s1 negative",
    )?;
    ensure(
        LEcuyerCmrgState::try_new([1, 1, 1], [0, 0, 0]).is_err(),
        "s2 all zero",
    )?;
    ensure(
        LEcuyerCmrgState::try_new([1, 1, 1], [4_294_944_443, 1, 1]).is_err(),
        "s2 >= m2",
    )?;

    // Corrupt `.Random.seed` rejection branches.
    ensure(
        SessionRng::from_random_seed_ints(&[]).is_err(),
        "empty seed",
    )?;
    ensure(
        SessionRng::from_random_seed_ints(&[RInteger::NA]).is_err(),
        "NA seed element",
    )?;
    ensure(
        SessionRng::from_random_seed_ints(&[RInteger::from_raw_abi(-1)]).is_err(),
        "negative header",
    )?;
    ensure(
        SessionRng::from_random_seed_ints(&[RInteger::from_raw_abi(10109)]).is_err(),
        "bad alg code 9",
    )?;
    ensure(
        SessionRng::from_random_seed_ints(&[RInteger::from_raw_abi(10901)]).is_err(),
        "bad norm code 9",
    )?;
    ensure(
        SessionRng::from_random_seed_ints(&[RInteger::from_raw_abi(90101)]).is_err(),
        "bad sample code 9",
    )?;
    ensure(
        SessionRng::from_random_seed_ints(&[RInteger::from_raw_abi(10101)]).is_err(),
        "truncated after header",
    )?;
    ensure(
        SessionRng::from_random_seed_ints(&[
            RInteger::from_raw_abi(10101),
            RInteger::from_raw_abi(70_000),
        ])
        .is_err(),
        "half-word > 65535",
    )?;
    ensure(
        SessionRng::from_random_seed_ints(&[
            RInteger::from_raw_abi(10101),
            RInteger::ZERO,
            RInteger::ZERO,
            RInteger::from_raw_abi(2),
        ])
        .is_err(),
        "invalid spare flag 2",
    )?;
    // Non-finite Box-Muller spare (`f64::NAN` bits = 0x7ff8_0000_0000_0000) with SplitMix64 (4 payload half-words).
    ensure(
        SessionRng::from_random_seed_ints(&[
            RInteger::from_raw_abi(10204),
            RInteger::ZERO,
            RInteger::ZERO,
            RInteger::ONE,
            RInteger::from_raw_abi(0x7ff8),
            RInteger::ZERO,
            RInteger::ZERO,
            RInteger::ZERO,
            RInteger::ZERO,
            RInteger::ZERO,
            RInteger::ZERO,
            RInteger::ONE,
        ])
        .is_err(),
        "non-finite spare rejected",
    )?;

    // Valid SplitMix64 seed mutated with trailing extra element.
    let mut sm_rng = SessionRng::new_with_seed(1);
    let _ = sm_rng.set_kinds(Some(RngAlgorithm::SplitMix64), None, None);
    let mut sm_seed = sm_rng.to_random_seed_ints();
    sm_seed.push(RInteger::ZERO);
    ensure(
        SessionRng::from_random_seed_ints(&sm_seed).is_err(),
        "trailing elements rejected",
    )?;

    // MT19937 invalid index > 624 and all-zero state array.
    let mt_rng = SessionRng::new_with_seed(1);
    let mut bad_idx_seed = mt_rng.to_random_seed_ints();
    // Elements: [0]=header, [1..=2]=last_seed, [3]=spare_flag(0), [4..=5]=mt.index (hi, lo).
    if let Some(slot) = bad_idx_seed.get_mut(5) {
        *slot = RInteger::from_raw_abi(625);
    }
    ensure(
        SessionRng::from_random_seed_ints(&bad_idx_seed).is_err(),
        "MT19937 index > 624 rejected",
    )?;
    let mut zero_mt_seed = mt_rng.to_random_seed_ints();
    for slot in zero_mt_seed.iter_mut().skip(6) {
        *slot = RInteger::ZERO;
    }
    ensure(
        SessionRng::from_random_seed_ints(&zero_mt_seed).is_err(),
        "MT19937 all-zero state rejected",
    )?;

    // Xoshiro256++ all-zero decoded state and CMRG all-zero decoded state.
    let mut xo_rng = SessionRng::new_with_seed(5);
    let _ = xo_rng.set_kinds(Some(RngAlgorithm::Xoshiro256PlusPlus), None, None);
    let mut zero_xo_seed = xo_rng.to_random_seed_ints();
    for slot in zero_xo_seed.iter_mut().skip(4) {
        *slot = RInteger::ZERO;
    }
    ensure(
        SessionRng::from_random_seed_ints(&zero_xo_seed).is_err(),
        "Xoshiro256++ all-zero seed rejected",
    )?;

    let mut cm_rng = SessionRng::new_with_seed(5);
    let _ = cm_rng.set_kinds(Some(RngAlgorithm::LEcuyerCmrg), None, None);
    let mut zero_cm_seed = cm_rng.to_random_seed_ints();
    for slot in zero_cm_seed.iter_mut().skip(4) {
        *slot = RInteger::ZERO;
    }
    ensure(
        SessionRng::from_random_seed_ints(&zero_cm_seed).is_err(),
        "CMRG all-zero seed rejected",
    )?;

    ensure(
        matches!(mt_rng.core, RngCoreState::MersenneTwister(_)),
        "RngCoreState variant check",
    )?;
    Ok(())
}

/// Verifies discrete `sample_int_1based`, `next_index` (`Rejection` & `Rounding`, `bound <= 1`),
/// `AliasTable` weighted `replace = TRUE`, segment-tree weighted `replace = FALSE`, dense & sparse
/// hash unweighted `replace = FALSE`, and all validation errors.
///
/// # Returns
/// `Ok(())` when all sampling assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn discrete_sampling_alias_table_and_without_replacement_cover_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(12345);
    ensure(
        rng.next_index(0) == 0 && rng.next_index(1) == 0,
        "bound <= 1 returns 0",
    )?;

    // Rejection with non-power-of-two bound (3) to trigger rejection loop retries!
    for _ in 0..64 {
        let idx = rng.next_index(3);
        ensure(idx < 3, "rejection bound 3")?;
    }

    // Rounding sample_kind.
    let _ = rng.set_kinds(None, None, Some(SampleKind::Rounding));
    for _ in 0..32 {
        let idx = rng.next_index(7);
        ensure(idx < 7, "rounding bound 7")?;
    }
    let _ = rng.set_kinds(None, None, Some(SampleKind::Rejection));

    // size == 0 with and without prob.
    ensure(
        rng.sample_int_1based(5, 0, false, None, None)?.is_empty(),
        "size 0 empty",
    )?;
    ensure(
        rng.sample_int_1based(3, 0, false, Some(&[0.2, 0.3, 0.5]), None)?
            .is_empty(),
        "size 0 with valid prob",
    )?;
    ensure(
        rng.sample_int_1based(3, 0, false, Some(&[0.2, -0.1, 0.5]), None)
            .is_err(),
        "size 0 still validates negative prob",
    )?;

    // Unweighted replace = TRUE and replace = FALSE (dense, explicit hash, and automatic hash n > 65536).
    let rep_draws = rng.sample_int_1based(4, 20, true, None, None)?;
    ensure(
        rep_draws.len() == 20 && rep_draws.iter().all(|&x| (1..=4).contains(&x)),
        "unweighted replace = TRUE",
    )?;

    let perm = rng.sample_int_1based(10, 10, false, None, Some(false))?;
    let uniq_perm: BTreeSet<usize> = perm.iter().copied().collect();
    ensure(uniq_perm.len() == 10, "dense permutation unique")?;
    let auto_dense_small = rng.sample_int_1based(10, 5, false, None, None)?;
    ensure(auto_dense_small.len() == 5, "auto dense when n <= 65536")?;

    let sparse_small = rng.sample_int_1based(12, 8, false, None, Some(true))?;
    let uniq_sparse: BTreeSet<usize> = sparse_small.iter().copied().collect();
    ensure(uniq_sparse.len() == 8, "explicit useHash = TRUE unique")?;

    let auto_sparse = rng.sample_int_1based(100_000, 25, false, None, None)?;
    let uniq_auto: BTreeSet<usize> = auto_sparse.iter().copied().collect();
    ensure(
        uniq_auto.len() == 25 && auto_sparse.iter().all(|&x| (1..=100_000).contains(&x)),
        "auto sparse hash sampling",
    )?;

    let auto_dense_large = rng.sample_int_1based(70_000, 20_000, false, None, None)?;
    ensure(
        auto_dense_large.len() == 20_000,
        "large n but size*4 >= n uses dense pool",
    )?;

    // Weighted replace = TRUE (AliasTable with skewed weights hitting small/large redistribution).
    let weights = [0.05, 0.10, 0.0, 0.70, 0.15];
    let alias_draws = rng.sample_int_1based(5, 200, true, Some(&weights), None)?;
    ensure(
        alias_draws.len() == 200 && alias_draws.iter().all(|&x| x != 3 && (1..=5).contains(&x)),
        "AliasTable never draws zero-weight item 3",
    )?;
    // Uniform weights in AliasTable (all p >= 1.0 directly) and `updated_pl < 1.0` (`[0.1, 0.45, 0.45]`).
    let alias_unif = AliasTable::build(&[1.0, 1.0, 1.0], 3.0);
    ensure(
        alias_unif.sample_0based(&mut rng) < 3,
        "uniform alias table",
    )?;
    let alias_split = AliasTable::build(&[0.1, 0.45, 0.45], 1.0);
    ensure(alias_split.sample_0based(&mut rng) < 3, "split alias table")?;

    // Weighted replace = FALSE (segment tree with zero weights and full draw of all positive items).
    for _ in 0..30 {
        let w_no_rep = rng.sample_int_1based(5, 4, false, Some(&weights), None)?;
        let set: BTreeSet<usize> = w_no_rep.iter().copied().collect();
        ensure(
            w_no_rep.len() == 4 && set.len() == 4 && !set.contains(&3),
            "weighted without replacement picks exact 4 positive items uniquely",
        )?;
    }

    // Error cases in sample_int_1based / validate_weights.
    ensure(
        rng.sample_int_1based(0, 1, true, None, None).is_err(),
        "n=0, size=1 errors",
    )?;
    ensure(
        rng.sample_int_1based(3, 4, false, None, None).is_err(),
        "size > n without replacement errors",
    )?;
    ensure(
        rng.sample_int_1based(3, 1, true, Some(&[0.5, 0.5]), None)
            .is_err(),
        "mismatched prob length errors",
    )?;
    ensure(
        rng.sample_int_1based(3, 1, true, Some(&[0.5, f64::NAN, 0.5]), None)
            .is_err(),
        "NaN prob errors",
    )?;
    ensure(
        rng.sample_int_1based(3, 1, true, Some(&[0.0, 0.0, 0.0]), None)
            .is_err(),
        "all-zero prob with size > 0 errors",
    )?;
    ensure(
        rng.sample_int_1based(3, 2, false, Some(&[1.0, 0.0, 0.0]), None)
            .is_err(),
        "fewer positive probs than size without replacement errors",
    )?;
    Ok(())
}
