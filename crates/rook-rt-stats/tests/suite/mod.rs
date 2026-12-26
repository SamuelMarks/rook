// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration test suite modules covering `rng`, `special_math`, `distributions`, and `numerics`.

/// Continuous probability distribution `d/p/q/r` tests.
///
mod distributions_continuous_tests;

/// Snedecor `F`, `beta`, `logis`, discrete/nonparametric `d/p/q/r`, Tukey, and `p.adjust` tests.
///
mod distributions_discrete_tests;

/// PRNG engine, `.Random.seed`, Wichura normal inversion, and discrete sampling tests.
///
mod rng_tests;

/// Quantile, summary, covariance, distance, `FFT`, filter, `acf`/`ccf`, `polyroot`, `integrate`, and `approx` tests.
///
mod rt_descriptive_fft;

/// `uniroot`, cubic spline, 1-D/multivariate optimization, and callback error-propagation tests.
///
mod rt_splines_optim;

/// Special mathematical function accuracy and domain tests.
///
mod special_math_tests;
