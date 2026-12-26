// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room descriptive statistics, `FFT`, quadrature, splines, and numerical optimization.
//!
//! Designed from published mathematical and numerical-analysis literature (`Hyndman & Fan 1996`,
//! `Cooley & Tukey 1965`, `Bluestein 1970`, `Brent 1973`, `Aberth 1973`, `Piessens et al. 1983`,
//! `Fritsch & Carlson 1980`, `Nelder & Mead 1965`, `Broyden-Fletcher-Goldfarb-Shanno 1970`,
//! `Byrd et al. 1995`, `Belisle 1992`) under `Apache-2.0 WITH LLVM-exception`.

/// Sample quantiles (`Type1`..`Type9`), robust summaries, covariance/correlation, and `dist`.
///
mod descriptive;
/// `FFT` (`Cooley-Tukey` & `Bluestein`), convolution, `filter`, `acf`/`ccf`, and `GK15` quadrature.
///
mod fft_signal;
/// Multivariate optimization (`Nelder-Mead`, `BFGS`, `CG`, `L-BFGS-B`, `SANN`), `nlminb`, and `nlm`.
///
mod optim;
/// 1-D root-finding (`uniroot`), `polyroot`, cubic splines (`CubicSplineModel`), and `optimize`.
///
mod splines_roots;

pub use descriptive::{
    average_ranks_finite, cov_or_cor_matrix, dist_lower_triangle, fivenum_r, iqr_r, mad_r,
    mahalanobis_sq, median_r, quantile_r, sd_1d, var_1d, weighted_mean_r,
};
pub use fft_signal::{
    acf_1d, ccf_1d, convolve_1d, fft_1d, integrate_gk15, mvfft_cols, nlminb_box, numerical_hessian,
    time_series_filter,
};
pub use optim::{nlm_unconstrained, optim_multivariate};
pub use splines_roots::{CubicSplineModel, optimize_1d_brent, polyroot_aberth, uniroot_brent};

use crate::rng::u64_to_f64_exact_53;
use rook_core::RDouble;
use rook_error::{RookError, RookResult};
use rook_rt_linalg::linalg::DenseMatrix;

/// Converts a `usize` count into `f64` without lossy `as` casts.
///
/// # Arguments
/// * `val` - Non-negative integer value.
///
/// # Returns
/// IEEE-754 `f64` representation.
#[inline]
#[must_use]
pub(super) fn usize_to_f64(val: usize) -> f64 {
    u64_to_f64_exact_53(u64::try_from(val).unwrap_or(0))
}

/// Converts a non-negative integer-valued `f64` in `0..=usize::MAX` into `usize`.
///
/// # Arguments
/// * `val` - Non-negative finite `f64`.
///
/// # Returns
/// Rounded `usize` index.
#[inline]
#[must_use]
pub(super) fn non_neg_f64_to_usize(val: f64) -> usize {
    format!("{:.0}", val.max(0.0)).parse::<usize>().unwrap_or(0)
}

/// Reads `slice[idx]` without panicking or branching (`0.0` fallback).
///
/// # Arguments
/// * `slice` - Source `f64` slice.
/// * `idx` - Element index.
///
/// # Returns
/// Element at `idx` (or `0.0` if out of bounds).
#[inline]
#[must_use]
pub(super) fn f64_at(slice: &[f64], idx: usize) -> f64 {
    slice.get(idx).copied().unwrap_or(0.0)
}

/// Writes `val` into `slice[idx]` without panicking or introducing an `if let` branch.
///
/// # Arguments
/// * `slice` - Destination mutable slice.
/// * `idx` - Target element index.
/// * `val` - Replacement value.
#[inline]
pub(super) fn set_at<T>(slice: &mut [T], idx: usize, val: T) {
    let _ = slice.get_mut(idx).map(|slot| core::mem::replace(slot, val));
}

/// Internal finite double-precision complex pair `(re, im)` for `FFT` and `polyroot`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Cpx {
    /// Real part.
    pub(super) re: f64,
    /// Imaginary part.
    pub(super) im: f64,
}

impl Cpx {
    /// Additive identity `0 + 0i`.
    pub(super) const ZERO: Self = Self { re: 0.0, im: 0.0 };
    /// Multiplicative identity `1 + 0i`.
    pub(super) const ONE: Self = Self { re: 1.0, im: 0.0 };

    /// Constructs a [`Cpx`] from `(re, im)`.
    ///
    /// # Arguments
    /// * `re` - Real part.
    /// * `im` - Imaginary part.
    ///
    /// # Returns
    /// Constructed [`Cpx`].
    #[inline]
    #[must_use]
    pub(super) const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    /// Complex sum `self + rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex summand.
    ///
    /// # Returns
    /// Complex sum.
    #[inline]
    #[must_use]
    pub(super) fn add(self, rhs: Self) -> Self {
        Self::new(self.re + rhs.re, self.im + rhs.im)
    }

    /// Complex difference `self - rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex subtrahend.
    ///
    /// # Returns
    /// Complex difference.
    #[inline]
    #[must_use]
    pub(super) fn sub(self, rhs: Self) -> Self {
        Self::new(self.re - rhs.re, self.im - rhs.im)
    }

    /// Complex product `self * rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex multiplier.
    ///
    /// # Returns
    /// Complex product.
    #[inline]
    #[must_use]
    pub(super) fn mul(self, rhs: Self) -> Self {
        Self::new(
            self.re.mul_add(rhs.re, -(self.im * rhs.im)),
            self.re.mul_add(rhs.im, self.im * rhs.re),
        )
    }

    /// Complex conjugate `re - im*i`.
    ///
    /// # Returns
    /// Conjugated [`Cpx`].
    #[inline]
    #[must_use]
    pub(super) const fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }

    /// Scalar multiplication `factor * self`.
    ///
    /// # Arguments
    /// * `factor` - Real scalar multiplier.
    ///
    /// # Returns
    /// Scaled [`Cpx`].
    #[inline]
    #[must_use]
    pub(super) fn scale(self, factor: f64) -> Self {
        Self::new(self.re * factor, self.im * factor)
    }

    /// Euclidean modulus `hypot(re, im)`.
    ///
    /// # Returns
    /// Complex modulus.
    #[inline]
    #[must_use]
    pub(super) fn norm(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// Overflow-safe Smith's complex quotient `self / rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Complex divisor.
    ///
    /// # Returns
    /// Complex quotient.
    #[inline]
    #[must_use]
    pub(super) fn div(self, rhs: Self) -> Self {
        if rhs.re.abs() >= rhs.im.abs() {
            let ratio = rhs.im / rhs.re;
            let denom = rhs.im.mul_add(ratio, rhs.re);
            Self::new(
                self.im.mul_add(ratio, self.re) / denom,
                self.re.mul_add(-ratio, self.im) / denom,
            )
        } else {
            let ratio = rhs.re / rhs.im;
            let denom = rhs.re.mul_add(ratio, rhs.im);
            Self::new(
                self.re.mul_add(ratio, self.im) / denom,
                self.im.mul_add(ratio, -self.re) / denom,
            )
        }
    }
}

/// Hyndman & Fan (1996) sample quantile definition (`type = 1..9` in R's `quantile()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuantileType {
    /// Type 1: inverse of empirical distribution function (discontinuous).
    Type1,
    /// Type 2: inverse empirical CDF with averaging at discontinuities.
    Type2,
    /// Type 3: nearest even order statistic (`SAS` definition).
    Type3,
    /// Type 4: linear interpolation of empirical CDF (`m = 0`).
    Type4,
    /// Type 5: piecewise linear midpoint (`Hazen`, `m = 0.5`).
    Type5,
    /// Type 6: `Weibull` / `SPSS` expectation (`m = p`).
    Type6,
    /// Type 7: R default (`S` mode-based, `m = 1 - p`).
    Type7,
    /// Type 8: median-unbiased (`m = (p + 1) / 3`).
    Type8,
    /// Type 9: normal-quantile approximately unbiased (`m = p / 4 + 3 / 8`).
    Type9,
}

impl QuantileType {
    /// Parses an integer `1..=9` into [`QuantileType`].
    ///
    /// # Arguments
    /// * `code` - Hyndman-Fan type number (`1..=9`).
    ///
    /// # Returns
    /// Corresponding [`QuantileType`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] (`E1202`) if `code` is outside `1..=9`.
    pub fn from_i32(code: i32) -> RookResult<Self> {
        match code {
            1 => Ok(Self::Type1),
            2 => Ok(Self::Type2),
            3 => Ok(Self::Type3),
            4 => Ok(Self::Type4),
            5 => Ok(Self::Type5),
            6 => Ok(Self::Type6),
            7 => Ok(Self::Type7),
            8 => Ok(Self::Type8),
            9 => Ok(Self::Type9),
            other => Err(RookError::DistributionDomainError {
                distribution: "quantile",
                detail: format!("'type' must be an integer between 1 and 9, got {other}"),
            }),
        }
    }
}

/// Correlation / covariance estimator method (`method = c("pearson", "kendall", "spearman")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CorMethod {
    /// Linear product-moment covariance/correlation.
    Pearson,
    /// Kendall's tie-adjusted rank correlation `tau-b`.
    Kendall,
    /// Spearman's average-tie rank covariance/correlation.
    Spearman,
}

impl CorMethod {
    /// Parses an R `method` string into [`CorMethod`].
    ///
    /// # Arguments
    /// * `s` - `"pearson"`, `"kendall"`, or `"spearman"`.
    ///
    /// # Returns
    /// Parsed [`CorMethod`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "pearson" => Ok(Self::Pearson),
            "kendall" => Ok(Self::Kendall),
            "spearman" => Ok(Self::Spearman),
            other => Err(RookError::DistributionDomainError {
                distribution: "cor",
                detail: format!("invalid 'method' argument: '{other}'"),
            }),
        }
    }
}

/// Missing-value handling policy in `cov` and `cor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NaUsePolicy {
    /// `"everything"`: propagate `NA` per column pair containing any `NA`.
    Everything,
    /// `"all.obs"`: error immediately if any `NA` is present.
    AllObs,
    /// `"complete.obs"`: filter to rows with zero `NA`s across all columns (error if none remain).
    CompleteObs,
    /// `"na.or.complete"`: filter to complete rows, returning `NA` matrix if fewer than 2 remain.
    NaOrComplete,
    /// `"pairwise.complete.obs"`: drop `NA` rows independently for each `(col_i, col_j)` pair.
    PairwiseCompleteObs,
}

impl NaUsePolicy {
    /// Parses an R `use` string into [`NaUsePolicy`].
    ///
    /// # Arguments
    /// * `s` - Policy name.
    ///
    /// # Returns
    /// Parsed [`NaUsePolicy`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown policy names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "everything" => Ok(Self::Everything),
            "all.obs" => Ok(Self::AllObs),
            "complete.obs" => Ok(Self::CompleteObs),
            "na.or.complete" => Ok(Self::NaOrComplete),
            "pairwise.complete.obs" | "pairwise" => Ok(Self::PairwiseCompleteObs),
            other => Err(RookError::DistributionDomainError {
                distribution: "cor",
                detail: format!("invalid 'use' argument: '{other}'"),
            }),
        }
    }
}

/// Pairwise distance metric for R's `dist(x, method, p)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DistMetric {
    /// `sqrt(sum_k (x_k - y_k)^2)`.
    Euclidean,
    /// `max_k |x_k - y_k|`.
    Maximum,
    /// `sum_k |x_k - y_k|`.
    Manhattan,
    /// `sum_k |x_k - y_k| / (|x_k| + |y_k|)`.
    Canberra,
    /// Jaccard asymmetric binary distance.
    Binary,
    /// `(sum_k |x_k - y_k|^p)^(1/p)` for `p > 0`.
    Minkowski(
        /// Minkowski exponent `p`.
        f64,
    ),
}

impl DistMetric {
    /// Parses an R `dist` method name and Minkowski power `p` into [`DistMetric`].
    ///
    /// # Arguments
    /// * `name` - `"euclidean"`, `"maximum"`, `"manhattan"`, `"canberra"`, `"binary"`, or `"minkowski"`.
    /// * `p` - Minkowski power (`> 0`).
    ///
    /// # Returns
    /// Parsed [`DistMetric`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown metric names or `p <= 0`.
    pub fn from_r_str(name: &str, p: f64) -> RookResult<Self> {
        match name {
            "euclidean" => Ok(Self::Euclidean),
            "maximum" => Ok(Self::Maximum),
            "manhattan" => Ok(Self::Manhattan),
            "canberra" => Ok(Self::Canberra),
            "binary" => Ok(Self::Binary),
            "minkowski" => {
                if [!p.is_finite(), p <= 0.0].into_iter().any(|b| b) {
                    return Err(RookError::DistributionDomainError {
                        distribution: "dist",
                        detail: "minkowski power 'p' must be positive and finite".to_owned(),
                    });
                }
                Ok(Self::Minkowski(p))
            }
            other => Err(RookError::DistributionDomainError {
                distribution: "dist",
                detail: format!("invalid distance method '{other}'"),
            }),
        }
    }
}

/// Convolution mode for R's `convolve(x, y, conj, type)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConvolveType {
    /// `"circular"`: circular convolution of equal-length sequences.
    Circular,
    /// `"open"`: full linear convolution of length `nx + ny - 1`.
    Open,
    /// `"filter"`: valid interior linear filter slice of length `nx - ny + 1` (`nx >= ny`).
    Filter,
}

impl ConvolveType {
    /// Parses an R `convolve` `type` string.
    ///
    /// # Arguments
    /// * `s` - `"circular"`, `"open"`, or `"filter"`.
    ///
    /// # Returns
    /// Parsed [`ConvolveType`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "circular" => Ok(Self::Circular),
            "open" => Ok(Self::Open),
            "filter" => Ok(Self::Filter),
            other => Err(RookError::DistributionDomainError {
                distribution: "convolve",
                detail: format!("invalid convolve type '{other}'"),
            }),
        }
    }
}

/// Linear time-series filter method (`stats::filter`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterMethod {
    /// Moving-average (`MA`) convolution (`y_t = sum_k f_k x_{t - k}`).
    Convolution,
    /// Autoregressive (`AR`) recursive filter (`y_t = x_t + sum_{k=1}^p f_k y_{t - k}`).
    Recursive,
}

/// Output mode for `acf` / `pacf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AcfType {
    /// Normalized autocorrelation `gamma(k) / gamma(0)` for lags `0..=lag_max`.
    Correlation,
    /// Autocovariance `gamma(k)` for lags `0..=lag_max`.
    Covariance,
    /// Partial autocorrelation `pacf` via Levinson-Durbin recursion for lags `1..=lag_max`.
    Partial,
}

/// Interval expansion mode for R's `uniroot(..., extendInt = ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtendInt {
    /// `"no"`: require opposite signs at `[lower, upper]` immediately.
    No,
    /// `"yes"`: expand `[lower, upper]` in both directions until a sign change is bracketed.
    Yes,
    /// `"downX"`: expand assuming `f` is decreasing.
    DownX,
    /// `"upX"`: expand assuming `f` is increasing.
    UpX,
}

impl ExtendInt {
    /// Parses an R `extendInt` string into [`ExtendInt`].
    ///
    /// # Arguments
    /// * `s` - `"no"`, `"yes"`, `"downX"`, or `"upX"`.
    ///
    /// # Returns
    /// Parsed [`ExtendInt`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown mode strings.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "no" => Ok(Self::No),
            "yes" => Ok(Self::Yes),
            "downX" => Ok(Self::DownX),
            "upX" => Ok(Self::UpX),
            other => Err(RookError::DistributionDomainError {
                distribution: "uniroot",
                detail: format!("invalid 'extendInt' value '{other}'"),
            }),
        }
    }
}

/// Result of 1-D Brent-Dekker root finding (`uniroot`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnirootResult {
    /// Approximate root `x*`.
    pub root: f64,
    /// Function value `f(x*)`.
    pub f_root: f64,
    /// Number of Brent iterations executed.
    pub iter: u32,
    /// Estimated final bracket half-width precision.
    pub estim_prec: f64,
}

/// Scalar real callback `f(x) -> RookResult<f64>` for root finders, quadrature, and 1-D optimizers.
pub type ScalarCallback<'a> = &'a mut dyn FnMut(f64) -> RookResult<f64>;

/// Multivariate objective callback `f(par) -> RookResult<f64>` used by `optim`, `nlminb`, and `nlm`.
pub type MultivariateObj<'a> = &'a mut dyn FnMut(&[f64]) -> RookResult<f64>;

/// Multivariate gradient callback `gr(par) -> RookResult<Vec<f64>>` used by `optim` and `nlminb`.
pub type MultivariateGrad<'a> = &'a mut dyn FnMut(&[f64]) -> RookResult<Vec<f64>>;

/// Adaptive 1-D Gauss-Kronrod quadrature result (`integrate`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntegrateResult {
    /// Estimated integral value.
    pub value: f64,
    /// Estimated absolute error bound.
    pub abs_error: f64,
    /// Number of subintervals evaluated.
    pub subdivisions: usize,
}

/// Interpolation mode for `approx` / `approxfun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApproxMethod {
    /// Piecewise linear interpolation (`method = "linear"`).
    Linear,
    /// Step-function interpolation (`method = "constant"` weighted by `f in [0, 1]`).
    Constant,
}

/// Extrapolation rule outside `[min(x), max(x)]` in `approx` / `approxfun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApproxRule {
    /// `rule = 1`: return `NA_real_` outside the knot domain.
    NaOutside,
    /// `rule = 2`: clamp to nearest boundary value (`y[1]` or `y[n]`).
    ClampOutside,
}

/// Cubic spline boundary / monotonicity method (`spline` & `splinefun`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SplineMethod {
    /// `"fmm"`: Forsythe, Malcolm & Moler exact cubic polynomial end conditions.
    Fmm,
    /// `"natural"`: Natural cubic spline (`S''(x_1) = S''(x_n) = 0`).
    Natural,
    /// `"periodic"`: Periodic cubic spline (`y_1 == y_n`, matching `S'` and `S''` at endpoints).
    Periodic,
    /// `"monoH.FC"`: Fritsch & Carlson (1980) monotone piecewise cubic Hermite interpolant.
    MonoHFC,
}

impl SplineMethod {
    /// Parses an R `spline` / `splinefun` method name into [`SplineMethod`].
    ///
    /// # Arguments
    /// * `s` - `"fmm"`, `"natural"`, `"periodic"`, or `"monoH.FC"`.
    ///
    /// # Returns
    /// Parsed [`SplineMethod`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "fmm" => Ok(Self::Fmm),
            "natural" => Ok(Self::Natural),
            "periodic" => Ok(Self::Periodic),
            "monoH.FC" => Ok(Self::MonoHFC),
            other => Err(RookError::DistributionDomainError {
                distribution: "spline",
                detail: format!("invalid spline method '{other}'"),
            }),
        }
    }
}

/// Result of 1-D Brent optimization (`optimize` / `optimise`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Optimize1dResult {
    /// Optimizer location (`$minimum` or `$maximum`).
    pub location: f64,
    /// Objective value at `location` (`$objective`).
    pub objective: f64,
}

/// Multivariate optimization algorithm for R's `optim(par, fn, gr, method, ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptimMethod {
    /// `"Nelder-Mead"`: derivative-free downhill simplex.
    NelderMead,
    /// `"BFGS"`: quasi-Newton inverse-Hessian update with Armijo line search.
    Bfgs,
    /// `"CG"`: Polak-Ribiere+ nonlinear conjugate gradient.
    Cg,
    /// `"L-BFGS-B"`: box-constrained limited-memory quasi-Newton (`lower <= x <= upper`).
    LBfgsB,
    /// `"SANN"`: Belisle (1992) simulated annealing with `SessionRng` Gaussian proposals.
    Sann,
}

impl OptimMethod {
    /// Parses an R `optim` `method` name into [`OptimMethod`].
    ///
    /// # Arguments
    /// * `s` - `"Nelder-Mead"`, `"BFGS"`, `"CG"`, `"L-BFGS-B"`, or `"SANN"`.
    ///
    /// # Returns
    /// Parsed [`OptimMethod`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown method names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "Nelder-Mead" => Ok(Self::NelderMead),
            "BFGS" => Ok(Self::Bfgs),
            "CG" => Ok(Self::Cg),
            "L-BFGS-B" => Ok(Self::LBfgsB),
            "SANN" => Ok(Self::Sann),
            other => Err(RookError::DistributionDomainError {
                distribution: "optim",
                detail: format!("unknown 'optim' method '{other}'"),
            }),
        }
    }
}

/// Control configuration for [`optim_multivariate`].
#[derive(Debug, Clone, PartialEq)]
pub struct OptimConfig {
    /// Selected optimization algorithm.
    pub method: OptimMethod,
    /// Maximum iterations (`default: 500` for `NelderMead`, `1000` for `SANN`, `100` for gradient methods).
    pub maxit: usize,
    /// Relative convergence tolerance (`default: 1e-8`).
    pub reltol: f64,
    /// Absolute function convergence tolerance (`default: -inf`).
    pub abstol: f64,
    /// Objective scaling factor (`< 0` maximizes!).
    pub fnscale: f64,
    /// Finite-difference step size (`default: 1e-3`).
    pub ndeps: f64,
    /// Optional component-wise lower bounds (`L-BFGS-B`).
    pub lower: Vec<f64>,
    /// Optional component-wise upper bounds (`L-BFGS-B`).
    pub upper: Vec<f64>,
    /// Initial `SANN` temperature (`default: 10.0`).
    pub temp: f64,
    /// Evaluations per temperature plateau in `SANN` (`default: 10`).
    pub tmax: usize,
    /// Whether to compute the `n x n` central finite-difference Hessian at the solution.
    pub compute_hessian: bool,
}

impl Default for OptimConfig {
    /// Returns R's default [`OptimConfig`] (`NelderMead`, `maxit = 500`, `reltol = 1e-8`).
    ///
    /// # Returns
    /// Default [`OptimConfig`].
    fn default() -> Self {
        Self {
            method: OptimMethod::NelderMead,
            maxit: 500,
            reltol: 1e-8,
            abstol: f64::NEG_INFINITY,
            fnscale: 1.0,
            ndeps: 1e-3,
            lower: Vec::new(),
            upper: Vec::new(),
            temp: 10.0,
            tmax: 10,
            compute_hessian: false,
        }
    }
}

/// Result returned by [`optim_multivariate`] matching R's `optim()` named list.
#[derive(Debug, Clone, PartialEq)]
pub struct OptimResult {
    /// Optimal parameter vector (`$par`).
    pub par: Vec<f64>,
    /// Unscaled objective value at `par` (`$value`).
    pub value: f64,
    /// Function evaluation count (`$counts["function"]`).
    pub fn_counts: usize,
    /// Gradient evaluation count (`$counts["gradient"]`, `None` for `NelderMead` / `Sann`).
    pub gr_counts: Option<usize>,
    /// Convergence code (`0` = converged, `1` = `maxit` reached).
    pub convergence: i32,
    /// Diagnostic message string (`$message`).
    pub message: String,
    /// Optional numerical Hessian matrix (`$hessian`, unscaled).
    pub hessian: Option<DenseMatrix>,
}

/// Result returned by [`nlminb_box`] (`stats::nlminb`).
#[derive(Debug, Clone, PartialEq)]
pub struct NlminbResult {
    /// Optimal parameter vector (`$par`).
    pub par: Vec<f64>,
    /// Minimum objective value (`$objective`).
    pub objective: f64,
    /// Convergence code (`0` = converged, `1` = iteration limit).
    pub convergence: i32,
    /// Iteration count (`$iterations`).
    pub iterations: usize,
    /// `(function_evals, gradient_evals)` (`$evaluations`).
    pub evaluations: (usize, usize),
    /// Status message (`$message`).
    pub message: String,
}

/// Result returned by [`nlm_unconstrained`] (`stats::nlm`).
#[derive(Debug, Clone, PartialEq)]
pub struct NlmResult {
    /// Minimum objective value (`$minimum`).
    pub minimum: f64,
    /// Minimizer vector (`$estimate`).
    pub estimate: Vec<f64>,
    /// Final gradient vector (`$gradient`).
    pub gradient: Vec<f64>,
    /// Optional numerical Hessian at `$estimate` (`$hessian`).
    pub hessian: Option<DenseMatrix>,
    /// R `nlm` termination code (`1` = small grad, `2` = within `steptol`, `4` = `iterlim` reached).
    pub code: i32,
    /// Number of iterations executed (`$iterations`).
    pub iterations: usize,
}

/// Deduplicates and sorts finite `(x, y)` knots (averaging `y` on tied `x`, dropping `NA` pairs).
///
/// # Arguments
/// * `xs` - Knot abscissae slice.
/// * `ys` - Knot ordinates slice.
///
/// # Returns
/// `(sorted_unique_x, averaged_y)` vector pair.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `xs.len() != ys.len()`.
pub(super) fn prepare_sorted_knots(
    xs: &[RDouble],
    ys: &[RDouble],
) -> RookResult<(Vec<f64>, Vec<f64>)> {
    if xs.len() != ys.len() {
        return Err(RookError::DistributionDomainError {
            distribution: "approx",
            detail: "'x' and 'y' lengths differ".to_owned(),
        });
    }
    let mut pairs = Vec::with_capacity(xs.len());
    for (&xv, &yv) in xs.iter().zip(ys.iter()) {
        if [!xv.is_na_or_nan(), !yv.is_na_or_nan()]
            .into_iter()
            .all(|b| b)
        {
            pairs.push((xv.to_f64(), yv.to_f64()));
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut kx = Vec::with_capacity(pairs.len());
    let mut ky = Vec::with_capacity(pairs.len());
    let mut idx = 0_usize;
    while idx < pairs.len() {
        let (x0, mut y_sum) = pairs.get(idx).copied().unwrap_or((0.0, 0.0));
        let mut count = 1_usize;
        let mut next = idx.saturating_add(1);
        while next < pairs.len() {
            let (xn, yn) = pairs.get(next).copied().unwrap_or((0.0, 0.0));
            if (xn - x0).abs() != 0.0 {
                break;
            }
            y_sum += yn;
            count = count.saturating_add(1);
            next = next.saturating_add(1);
        }
        kx.push(x0);
        ky.push(y_sum / usize_to_f64(count));
        idx = next;
    }
    Ok((kx, ky))
}

/// Validated 1-D piecewise linear / step interpolant (`approx` and `approxfun`).
#[derive(Debug, Clone, PartialEq)]
pub struct ApproxInterpolant {
    /// Strictly increasing knot abscissae `x_0 < x_1 < ... < x_{m-1}`.
    pub knots_x: Vec<f64>,
    /// Aggregated knot ordinates `y_0, ..., y_{m-1}`.
    pub knots_y: Vec<f64>,
    /// Linear vs step-constant interpolation method.
    pub method: ApproxMethod,
    /// Left extrapolation rule (`x < x_0`).
    pub rule_left: ApproxRule,
    /// Right extrapolation rule (`x > x_{m-1}`).
    pub rule_right: ApproxRule,
    /// Step weight `f in [0, 1]` used when `method == ApproxMethod::Constant`.
    pub f_weight: f64,
}

impl ApproxInterpolant {
    /// Fits an [`ApproxInterpolant`] from `(xs, ys)` knots.
    ///
    /// # Arguments
    /// * `xs` - Knot abscissae.
    /// * `ys` - Knot ordinates.
    /// * `method` - [`ApproxMethod`].
    /// * `rule_left` - Left boundary [`ApproxRule`].
    /// * `rule_right` - Right boundary [`ApproxRule`].
    /// * `f_weight` - Constant-step weight in `[0, 1]`.
    ///
    /// # Returns
    /// Constructed [`ApproxInterpolant`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on length mismatch, invalid `f_weight`, or
    /// insufficient unique non-`NA` points (`< 2` for `Linear`, `< 1` for `Constant`).
    pub fn fit(
        xs: &[RDouble],
        ys: &[RDouble],
        method: ApproxMethod,
        rule_left: ApproxRule,
        rule_right: ApproxRule,
        f_weight: f64,
    ) -> RookResult<Self> {
        if [!f_weight.is_finite(), !(0.0..=1.0).contains(&f_weight)]
            .into_iter()
            .any(|b| b)
        {
            return Err(RookError::DistributionDomainError {
                distribution: "approx",
                detail: "approx(): invalid f value".to_owned(),
            });
        }
        let (knots_x, knots_y) = prepare_sorted_knots(xs, ys)?;
        let min_pts = match method {
            ApproxMethod::Linear => 2,
            ApproxMethod::Constant => 1,
        };
        if knots_x.len() < min_pts {
            return Err(RookError::DistributionDomainError {
                distribution: "approx",
                detail: format!("need at least {min_pts} non-NA values to interpolate"),
            });
        }
        Ok(Self {
            knots_x,
            knots_y,
            method,
            rule_left,
            rule_right,
            f_weight,
        })
    }

    /// Evaluates the interpolant at a single point `x` (`NA_real_` propagates to `NA_real_`).
    ///
    /// # Arguments
    /// * `x_val` - Query abscissa.
    ///
    /// # Returns
    /// Interpolated [`RDouble`].
    #[must_use]
    pub fn eval_one(&self, x_val: RDouble) -> RDouble {
        if x_val.is_na_or_nan() {
            return RDouble::NA;
        }
        let x = x_val.to_f64();
        let first_x = self.knots_x.first().copied().unwrap_or(0.0);
        let last_x = self.knots_x.last().copied().unwrap_or(0.0);
        let first_y = self.knots_y.first().copied().unwrap_or(0.0);
        let last_y = self.knots_y.last().copied().unwrap_or(0.0);
        if x < first_x {
            return match self.rule_left {
                ApproxRule::NaOutside => RDouble::NA,
                ApproxRule::ClampOutside => RDouble::from_f64(first_y),
            };
        }
        if x > last_x {
            return match self.rule_right {
                ApproxRule::NaOutside => RDouble::NA,
                ApproxRule::ClampOutside => RDouble::from_f64(last_y),
            };
        }
        if (x - last_x).abs() == 0.0 {
            return RDouble::from_f64(last_y);
        }
        let pos = self.knots_x.partition_point(|&kx| kx <= x);
        let idx = pos.saturating_sub(1);
        let x0 = self.knots_x.get(idx).copied().unwrap_or(first_x);
        let x1 = self
            .knots_x
            .get(idx.saturating_add(1))
            .copied()
            .unwrap_or(last_x);
        let y0 = self.knots_y.get(idx).copied().unwrap_or(first_y);
        let y1 = self
            .knots_y
            .get(idx.saturating_add(1))
            .copied()
            .unwrap_or(last_y);
        if (x - x0).abs() == 0.0 {
            return RDouble::from_f64(y0);
        }
        let val = match self.method {
            ApproxMethod::Linear => {
                let t = (x - x0) / (x1 - x0);
                t.mul_add(y1 - y0, y0)
            }
            ApproxMethod::Constant => (1.0 - self.f_weight).mul_add(y0, self.f_weight * y1),
        };
        RDouble::from_f64(val)
    }

    /// Evaluates the interpolant over a slice of query points `xout`.
    ///
    /// # Arguments
    /// * `xout` - Query slice.
    ///
    /// # Returns
    /// Vector of interpolated [`RDouble`] values.
    #[must_use]
    pub fn eval_slice(&self, xout: &[RDouble]) -> Vec<RDouble> {
        xout.iter().map(|&x| self.eval_one(x)).collect()
    }
}

/// Scales a square covariance matrix into a correlation matrix `cov2cor(V)` with unit diagonal.
///
/// # Arguments
/// * `cov` - Square covariance [`DenseMatrix`].
///
/// # Returns
/// Scaled correlation [`DenseMatrix`] (setting non-positive diagonal variance entries to `NaN`).
///
/// # Errors
/// Returns [`RookError::Runtime`] if `cov` is not a non-empty square matrix.
pub fn cov2cor_matrix(cov: &DenseMatrix) -> RookResult<DenseMatrix> {
    let n = cov.ensure_nonempty_square("cov2cor")?;
    let mut inv_sd = Vec::with_capacity(n);
    for i in 0..n {
        let diag = cov.get(i, i);
        if [!diag.is_finite(), diag <= 0.0].into_iter().any(|b| b) {
            inv_sd.push(f64::NAN);
        } else {
            inv_sd.push(1.0 / diag.sqrt());
        }
    }
    let mut out = DenseMatrix::zeros(n, n);
    for c in 0..n {
        let sc = inv_sd.get(c).copied().unwrap_or(f64::NAN);
        for r in 0..n {
            let sr = inv_sd.get(r).copied().unwrap_or(f64::NAN);
            let val = if r == c && sc.is_finite() {
                1.0
            } else {
                cov.get(r, c) * sr * sc
            };
            out.set(r, c, val);
        }
    }
    Ok(out)
}
