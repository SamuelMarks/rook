// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Wilkinson-Rogers formula engine, `model.matrix` contrasts, `lm`, `IRLS` `glm`, and diagnostics.

/// Factor contrasts (`contr.*`), `na.*`, `model.frame`, and `model.matrix`.
///
pub mod contrasts_frame;
/// `anova`, `AIC`/`BIC`, `logLik`, `vcov`, `confint`, and studentized/Cook influence diagnostics.
///
pub mod diagnostics;
/// Wilkinson-Rogers [`TermsSpec`] parser, algebraic expansion, `formula`, and `terms`.
///
pub mod formula;
/// Generalized linear model families/links, `glm.control`, `IRLS` `glm.fit`/`glm`, and S3 methods.
///
pub mod glm;
/// Column-pivoted weighted `QR` least squares, `lm`/`lm.fit`/`lm.wfit`, `summary.lm`, and `predict.lm`.
///
pub mod lm;

pub use contrasts_frame::{
    build_design_matrix_from_frame, build_model_frame_and_spec, build_model_frame_rval,
    eval_contrasts_or_frame_builtin,
};
pub use diagnostics::eval_model_s3_generic_builtin;
pub use formula::{
    TermsSpec, coerce_to_formula, coerce_to_formula_call, eval_formula_terms_builtin,
};
pub use glm::eval_glm_builtin;
pub use lm::{PivotedQrLsResult, eval_lm_builtin, solve_pivoted_weighted_qr};

use crate::stats_numerics::dense_with_data;
use formula::coerce_to_one_sided_formula;
use rook_core::{ProbScale, RComplex, RDouble, RInteger, RLogical, TailSide};
use rook_error::RookResult;
use rook_eval_core::arrays::{dense_to_rval, rval_to_dense};
use rook_eval_core::coerce::{to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::{RowNamesStorage, as_data_frame_list};
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{AtomicStorage, FlowResult, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_eval_data::dataframe::subset_single_data_frame;
use rook_rt_linalg::DenseMatrix;
use rook_rt_stats::{lgamma_fn, pnorm, qnorm, u64_to_f64_exact_53};
use std::rc::Rc;

/// Canonical GLM link function family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlmLinkKind {
    /// $\eta = \mu$.
    Identity,
    /// $\eta = \ln(\mu)$.
    Log,
    /// $\eta = 1 / \mu$.
    Inverse,
    /// $\eta = \ln(\mu / (1 - \mu))$.
    Logit,
    /// $\eta = \Phi^{-1}(\mu)$.
    Probit,
    /// $\eta = \ln(-\ln(1 - \mu))$.
    Cloglog,
    /// $\eta = \sqrt{\mu}$.
    Sqrt,
}

impl GlmLinkKind {
    /// Parses a link function name string.
    ///
    /// # Arguments
    /// * `s` - Link label (`"identity"`, `"log"`, `"inverse"`, `"logit"`, `"probit"`, `"cloglog"`, `"sqrt"`).
    ///
    /// # Returns
    /// Parsed [`GlmLinkKind`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] on unrecognized link names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "identity" => Ok(Self::Identity),
            "log" => Ok(Self::Log),
            "inverse" => Ok(Self::Inverse),
            "logit" => Ok(Self::Logit),
            "probit" => Ok(Self::Probit),
            "cloglog" => Ok(Self::Cloglog),
            "sqrt" => Ok(Self::Sqrt),
            other => Err(rt_err(format!("unrecognized GLM link '{other}'"))),
        }
    }

    /// Canonical R link name string.
    ///
    /// # Returns
    /// Static link name.
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Log => "log",
            Self::Inverse => "inverse",
            Self::Logit => "logit",
            Self::Probit => "probit",
            Self::Cloglog => "cloglog",
            Self::Sqrt => "sqrt",
        }
    }

    /// Evaluates `linkfun(mu)` ($\eta = g(\mu)$).
    ///
    /// # Arguments
    /// * `mu` - Mean parameter $\mu$.
    ///
    /// # Returns
    /// Linear predictor $\eta$.
    #[must_use]
    pub fn linkfun(self, mu: f64) -> f64 {
        match self {
            Self::Identity => mu,
            Self::Log => mu.max(1e-15).ln(),
            Self::Inverse => 1.0 / mu,
            Self::Logit => {
                let m = mu.clamp(1e-15, 1.0 - 1e-15);
                (m / (1.0 - m)).ln()
            }
            Self::Probit => qnorm(
                mu.clamp(1e-15, 1.0 - 1e-15),
                0.0,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            ),
            Self::Cloglog => (-(-mu.clamp(1e-15, 1.0 - 1e-15)).ln_1p()).ln(),
            Self::Sqrt => mu.max(0.0).sqrt(),
        }
    }

    /// Evaluates `linkinv(eta)` ($\mu = g^{-1}(\eta)$).
    ///
    /// # Arguments
    /// * `eta` - Linear predictor $\eta$.
    ///
    /// # Returns
    /// Mean $\mu$.
    #[must_use]
    pub fn linkinv(self, eta: f64) -> f64 {
        match self {
            Self::Identity => eta,
            Self::Log => eta.clamp(-700.0, 700.0).exp().max(f64::EPSILON),
            Self::Inverse => 1.0 / eta,
            Self::Logit => 1.0 / (1.0 + (-eta.clamp(-35.0, 35.0)).exp()),
            Self::Probit => pnorm(eta, 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
                .clamp(f64::EPSILON, 1.0 - f64::EPSILON),
            Self::Cloglog => {
                (-(-eta.clamp(-35.0, 10.0).exp()).exp_m1()).clamp(f64::EPSILON, 1.0 - f64::EPSILON)
            }
            Self::Sqrt => eta.max(0.0) * eta.max(0.0),
        }
    }

    /// Evaluates `mu.eta(eta)` ($d\mu / d\eta$).
    ///
    /// # Arguments
    /// * `eta` - Linear predictor $\eta$.
    ///
    /// # Returns
    /// Derivative $d\mu / d\eta$.
    #[must_use]
    pub fn mu_eta(self, eta: f64) -> f64 {
        match self {
            Self::Identity => 1.0,
            Self::Log => eta.clamp(-700.0, 700.0).exp().max(f64::EPSILON),
            Self::Inverse => -1.0 / (eta * eta).max(1e-30),
            Self::Logit => {
                let p = self.linkinv(eta);
                (p * (1.0 - p)).max(f64::EPSILON)
            }
            Self::Probit => {
                ((-0.5 * eta * eta).exp() / (2.0 * core::f64::consts::PI).sqrt()).max(f64::EPSILON)
            }
            Self::Cloglog => {
                let ex = eta.clamp(-35.0, 10.0).exp();
                (ex * (-ex).exp()).max(f64::EPSILON)
            }
            Self::Sqrt => (2.0 * eta.max(1e-15)).max(f64::EPSILON),
        }
    }
}

/// Canonical GLM distribution family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlmFamilyKind {
    /// Normal / Gaussian (`V(mu) = 1`).
    Gaussian,
    /// Binomial / Bernoulli (`V(mu) = mu * (1 - mu)`, dispersion `= 1`).
    Binomial,
    /// Poisson count (`V(mu) = mu`, dispersion `= 1`).
    Poisson,
    /// Gamma positive continuous (`V(mu) = mu^2`).
    Gamma,
    /// Quasi-likelihood with custom variance power.
    Quasi(
        /// Selected quasi-variance code (`0` = `1`, `1` = `mu`, `2` = `mu^2`, `3` = `mu(1-mu)`).
        u8,
    ),
    /// Overdispersed quasi-binomial (`V(mu) = mu * (1 - mu)`, estimated dispersion).
    QuasiBinomial,
    /// Overdispersed quasi-poisson (`V(mu) = mu`, estimated dispersion).
    QuasiPoisson,
}

impl GlmFamilyKind {
    /// Canonical R family name.
    ///
    /// # Returns
    /// Static R family name.
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::Gaussian => "gaussian",
            Self::Binomial => "binomial",
            Self::Poisson => "poisson",
            Self::Gamma => "Gamma",
            Self::Quasi(_) => "quasi",
            Self::QuasiBinomial => "quasibinomial",
            Self::QuasiPoisson => "quasipoisson",
        }
    }

    /// Evaluates the GLM variance function $V(\mu)$.
    ///
    /// # Arguments
    /// * `mu` - Mean $\mu$.
    ///
    /// # Returns
    /// Positive variance $V(\mu)$.
    #[must_use]
    pub fn variance(self, mu: f64) -> f64 {
        match self {
            Self::Gaussian | Self::Quasi(0) => 1.0,
            Self::Poisson | Self::QuasiPoisson | Self::Quasi(1) => mu.max(1e-15),
            Self::Gamma | Self::Quasi(2) => (mu * mu).max(1e-30),
            Self::Binomial | Self::QuasiBinomial | Self::Quasi(_) => {
                let m = mu.clamp(1e-15, 1.0 - 1e-15);
                (m * (1.0 - m)).max(1e-30)
            }
        }
    }

    /// Initializes starting mean `mu_0` from `(yi, wi)` before `IRLS` iteration 1.
    ///
    /// # Arguments
    /// * `yi` - Response value.
    /// * `wi` - Case weight.
    ///
    /// # Returns
    /// Valid interior starting mean `mu_0`.
    #[must_use]
    pub fn init_mu(self, yi: f64, wi: f64) -> f64 {
        match self {
            Self::Binomial | Self::QuasiBinomial | Self::Quasi(3) => {
                (wi.mul_add(yi, 0.5) / (wi + 1.0)).clamp(1e-6, 1.0 - 1e-6)
            }
            Self::Poisson | Self::QuasiPoisson | Self::Gamma | Self::Quasi(1 | 2) => {
                if yi <= 0.0 {
                    0.1
                } else {
                    yi
                }
            }
            Self::Gaussian | Self::Quasi(_) => yi,
        }
    }

    /// Computes unit deviance contribution `wi * 2 * (ll(yi; yi) - ll(mui; yi))`.
    ///
    /// # Arguments
    /// * `yi` - Observed response.
    /// * `mui` - Fitted mean.
    /// * `wi` - Prior weight.
    ///
    /// # Returns
    /// Non-negative observation deviance residual squared.
    #[must_use]
    pub fn dev_resids_sq(self, yi: f64, mui: f64, wi: f64) -> f64 {
        if wi == 0.0 {
            return 0.0;
        }
        let unit = match self {
            Self::Gaussian | Self::Quasi(0) => (yi - mui) * (yi - mui),
            Self::Poisson | Self::QuasiPoisson | Self::Quasi(1) => {
                let m = mui.max(1e-15);
                2.0 * (if yi > 0.0 { yi * (yi / m).ln() } else { 0.0 } - (yi - m))
            }
            Self::Binomial | Self::QuasiBinomial | Self::Quasi(3) => {
                let m = mui.clamp(1e-15, 1.0 - 1e-15);
                let t1 = if yi > 0.0 { yi * (yi / m).ln() } else { 0.0 };
                let t2 = if yi < 1.0 {
                    (1.0 - yi) * ((1.0 - yi) / (1.0 - m)).ln()
                } else {
                    0.0
                };
                2.0 * (t1 + t2)
            }
            Self::Gamma | Self::Quasi(_) => {
                let m = mui.max(1e-15);
                2.0 * (-(yi.max(1e-15) / m).ln() + (yi - m) / m)
            }
        };
        (wi * unit).max(0.0)
    }

    /// Computes R's `family$aic(y, n, mu, wt, dev)` (`NA` for `quasi*` families).
    ///
    /// # Arguments
    /// * `y` - Response slice.
    /// * `mu` - Fitted mean slice.
    /// * `wt` - Prior weights slice.
    /// * `dev` - Converged residual deviance.
    /// * `rank` - Model rank $p$.
    ///
    /// # Returns
    /// `AIC` [`RDouble`] (`RDouble::NA` for quasi-likelihood families).
    #[must_use]
    pub fn compute_aic(self, y: &[f64], mu: &[f64], wt: &[f64], dev: f64, rank: usize) -> RDouble {
        let p_f = usize_f64(rank);
        match self {
            Self::Quasi(_) | Self::QuasiBinomial | Self::QuasiPoisson => RDouble::NA,
            Self::Gaussian => {
                let n_f = usize_f64(y.len());
                let log_w: f64 = wt.iter().filter(|&&w| w > 0.0).map(|w| w.ln()).sum();
                let aic = n_f.mul_add(
                    (dev / n_f * 2.0 * core::f64::consts::PI).max(1e-300).ln() + 1.0,
                    2.0_f64.mul_add(p_f + 1.0, -log_w),
                );
                RDouble::from_f64(aic)
            }
            Self::Poisson => {
                let mut ll = 0.0_f64;
                for ((&yi, &mi), &wi) in y.iter().zip(mu.iter()).zip(wt.iter()) {
                    let m = mi.max(1e-15);
                    ll = wi.mul_add(yi.mul_add(m.ln(), -m) - lgamma_fn(yi + 1.0), ll);
                }
                RDouble::from_f64(2.0_f64.mul_add(p_f, -2.0 * ll))
            }
            Self::Binomial => {
                let mut ll = 0.0_f64;
                for ((&yi, &mi), &ni) in y.iter().zip(mu.iter()).zip(wt.iter()) {
                    let m = mi.clamp(1e-15, 1.0 - 1e-15);
                    let k_s = (ni * yi).round();
                    let lcomb = lgamma_fn(ni + 1.0)
                        - lgamma_fn(k_s + 1.0)
                        - lgamma_fn((ni - k_s).max(0.0) + 1.0);
                    ll += lcomb + k_s.mul_add(m.ln(), (ni - k_s) * (1.0 - m).ln());
                }
                RDouble::from_f64(2.0_f64.mul_add(p_f, -2.0 * ll))
            }
            Self::Gamma => {
                let inv_d = 1.0 / (dev / wt.iter().copied().sum::<f64>().max(1.0)).max(1e-12);
                let mut ll = 0.0_f64;
                for ((&yi, &mi), &wi) in y.iter().zip(mu.iter()).zip(wt.iter()) {
                    if wi > 0.0 {
                        let a = wi * inv_d;
                        let (y_pos, m_pos) = (yi.max(1e-15), mi.max(1e-15));
                        ll += a.mul_add((a * y_pos / m_pos).ln(), -y_pos.ln())
                            - a * y_pos / m_pos
                            - lgamma_fn(a);
                    }
                }
                RDouble::from_f64(2.0_f64.mul_add(p_f + 1.0, -2.0 * ll))
            }
        }
    }
}

/// Converts a `usize` count into `f64` without lossy `as` casts.
///
/// # Arguments
/// * `val` - Non-negative integer count.
///
/// # Returns
/// Exact 53-bit `f64` representation.
#[inline]
#[must_use]
pub fn usize_f64(val: usize) -> f64 {
    u64_to_f64_exact_53(u64::try_from(val).unwrap_or(0))
}

/// Looks up `key` inside an optional named `list` [`RVal`].
///
/// # Arguments
/// * `list_opt` - Optional `list` [`RVal`].
/// * `key` - Field name.
///
/// # Returns
/// `Some(&RVal)` if found.
#[must_use]
pub(super) fn lookup_named_list_elem<'a>(
    list_opt: Option<&'a RVal>,
    key: &str,
) -> Option<&'a RVal> {
    let RVal::List(lb) = list_opt? else {
        return None;
    };
    lb.attrs
        .names
        .as_ref()?
        .iter()
        .zip(lb.elems.iter())
        .find_map(|(n, el)| (n.as_deref() == Some(key)).then_some(el))
}

/// Extracts column names from an optional `data.frame` or named `list`.
///
/// # Arguments
/// * `data_opt` - Optional `data` [`RVal`].
///
/// # Returns
/// Vector of non-empty column names.
#[must_use]
pub(super) fn extract_data_col_names(data_opt: Option<&RVal>) -> Vec<String> {
    let Some(RVal::List(lb)) = data_opt else {
        return Vec::new();
    };
    lb.attrs.names.as_ref().map_or_default(|v| {
        v.iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect()
    })
}

/// Extracts a `f64` vector from a named field of a model `list` [`RVal`].
///
/// # Arguments
/// * `model` - Fitted `"lm"` or `"glm"` list [`RVal`].
/// * `key` - Component name (`"residuals"`, `"fitted.values"`, `"weights"`, etc.).
///
/// # Returns
/// `Vec<f64>` (`empty` if missing).
#[must_use]
pub(super) fn model_f64_field(model: &RVal, key: &str) -> Vec<f64> {
    lookup_named_list_elem(Some(model), key)
        .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
        .map_or_default(|v| v.into_iter().map(RDouble::to_f64).collect())
}

/// Extracts an integer scalar from a named field of a model `list` [`RVal`].
///
/// # Arguments
/// * `model` - Fitted `"lm"` or `"glm"` list [`RVal`].
/// * `key` - Component name (`"rank"`, `"df.residual"`, etc.).
///
/// # Returns
/// `usize` value (`0` if missing).
#[must_use]
pub(super) fn model_usize_field(model: &RVal, key: &str) -> usize {
    lookup_named_list_elem(Some(model), key)
        .and_then(|v| to_int_vec(v, &mut Vec::new()).ok())
        .and_then(|v| v.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|i| usize::try_from(i).ok())
        .unwrap_or(0)
}

/// Extracts a known 2-D [`DenseMatrix`] field from a freshly constructed summary `list`.
///
/// # Arguments
/// * `sum` - Summary `list` [`RVal`].
/// * `key` - Matrix field name (`"cov.unscaled"`, `"coefficients"`).
///
/// # Returns
/// Extracted [`DenseMatrix`].
#[must_use]
pub(super) fn known_summary_dense(sum: &RVal, key: &str) -> DenseMatrix {
    let empty_dense = dense_with_data(0, 0, Vec::new());
    lookup_named_list_elem(Some(sum), key)
        .and_then(|v| rval_to_dense(v, &mut Vec::new()).ok())
        .unwrap_or(empty_dense)
}

/// Returns `true` when `val` inherits from S3 class `cls`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
/// * `cls` - Target class name.
///
/// # Returns
/// `true` iff `cls` appears in `val`'s explicit `class` vector.
#[must_use]
pub(super) fn inherits_s3(val: &RVal, cls: &str) -> bool {
    val.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|v| v.iter().any(|c| c == cls))
}

/// Assembles the S3 `"qr"` component list attached to `"lm"` and `"glm"` objects.
///
/// # Arguments
/// * `qr_res` - [`PivotedQrLsResult`].
/// * `tol` - `QR` tolerance.
///
/// # Returns
/// S3 `"qr"` named `list` [`RVal`].
#[must_use]
pub(super) fn build_qr_list_rval(qr_res: &PivotedQrLsResult, tol: f64) -> RVal {
    let piv_ints = qr_res
        .pivot_1based
        .iter()
        .map(|&p| RInteger::from_raw_abi(i32::try_from(p).unwrap_or(1)))
        .collect();
    let names = [
        "qr",
        "rank",
        "qraux",
        "pivot",
        "tol",
        "cov.unscaled",
        "r11.inv",
        "hat",
    ]
    .into_iter()
    .map(|s| Some(s.to_owned()))
    .collect();
    let elems = vec![
        dense_to_rval(&qr_res.qr_packed, None),
        RVal::scalar_int(RInteger::from_raw_abi(
            i32::try_from(qr_res.rank).unwrap_or(0),
        )),
        RVal::dbl_vec(
            qr_res
                .qraux
                .iter()
                .copied()
                .map(RDouble::from_f64)
                .collect(),
        ),
        RVal::int_vec(piv_ints),
        RVal::scalar_dbl(RDouble::from_f64(tol)),
        dense_to_rval(&qr_res.cov_unscaled, None),
        dense_to_rval(&qr_res.r11_inv, None),
        RVal::dbl_vec(qr_res.hat.iter().copied().map(RDouble::from_f64).collect()),
    ];
    let attrs = RAttrs {
        names: Some(names),
        class: Some(vec!["qr".to_owned()]),
        ..RAttrs::default()
    };
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    }))
}

/// Checks if element `idx` of `storage` is `NA` or `NaN`.
///
/// # Arguments
/// * `storage` - [`AtomicStorage`].
/// * `idx` - Zero-based flat index.
///
/// # Returns
/// `true` when missing.
#[must_use]
fn is_flat_elem_missing(storage: &AtomicStorage, idx: usize) -> bool {
    match storage {
        AtomicStorage::Raw(_) => false,
        AtomicStorage::Logical(v) => v.get(idx).copied().unwrap_or(RLogical::Na) == RLogical::Na,
        AtomicStorage::Integer(v) => v.get(idx).copied().unwrap_or(RInteger::NA).is_na(),
        AtomicStorage::Double(v) => v.get(idx).copied().unwrap_or(RDouble::NA).is_na_or_nan(),
        AtomicStorage::Complex(v) => v.get(idx).copied().is_none_or(RComplex::is_na),
        AtomicStorage::Character(v) => v.get(idx).and_then(Option::as_ref).is_none(),
    }
}

/// Returns `true` when observation `row_i` of `col` is `NA` or `NaN`.
///
/// # Arguments
/// * `col` - Column [`RVal`].
/// * `row_i` - Zero-based row index.
///
/// # Returns
/// `true` if missing (`NA` or `NaN`).
#[must_use]
fn is_obs_missing(col: &RVal, row_i: usize) -> bool {
    let RVal::Atomic(vb) = col else {
        return false;
    };
    if let Some(dims) = vb.attrs.dim.as_ref()
        && dims.len() == 2
    {
        let (nr, nc) = (
            dims.first().copied().unwrap_or(0),
            dims.get(1).copied().unwrap_or(0),
        );
        return (0..nc).any(|c| {
            is_flat_elem_missing(&vb.storage, c.saturating_mul(nr).saturating_add(row_i))
        });
    }
    is_flat_elem_missing(&vb.storage, row_i)
}

/// Filters `df` according to `mode` (`"na.omit"`, `"na.fail"`, or `"na.pass"`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `df` - Input `data.frame` (or atomic vector/matrix).
/// * `mode` - `"na.omit"`, `"na.fail"`, or `"na.pass"`.
///
/// # Returns
/// Filtered [`RVal`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `mode == "na.fail"` and missing values exist.
pub(super) fn apply_na_action(vm: &Vm, df: &RVal, mode: &str) -> FlowResult<RVal> {
    if mode == "na.pass" {
        return Ok(df.clone());
    }
    if let Some(lb) = as_data_frame_list(df) {
        let nrows = RowNamesStorage::from_list_box(lb).row_count().get();
        let (mut keep_1b, mut omit_1b) = (Vec::with_capacity(nrows), Vec::new());
        for r in 0..nrows {
            let r1 = RInteger::from_raw_abi(i32::try_from(r.saturating_add(1)).unwrap_or(1));
            if lb.elems.iter().any(|col| is_obs_missing(col, r)) {
                if mode == "na.fail" {
                    return Err(rt_err("missing values in object").into());
                }
                omit_1b.push(r1);
            } else {
                keep_1b.push(r1);
            }
        }
        if omit_1b.is_empty() {
            return Ok(df.clone());
        }
        let sub_args = [
            (None, df.clone()),
            (None, RVal::int_vec(keep_1b)),
            (None, RVal::MissingArg),
            (Some("drop".to_owned()), RVal::scalar_bool(false)),
        ];
        let mut sliced = subset_single_data_frame(vm, &sub_args)?;
        let mut omit_attr = RVal::int_vec(omit_1b);
        let mut dummy = 0_u64;
        let _ = omit_attr
            .attrs_mut(&mut dummy)
            .map(|a| a.class = Some(vec!["omit".to_owned()]));
        let _ = sliced
            .attrs_mut(&mut dummy)
            .map(|a| a.custom.insert("na.action".to_owned(), omit_attr));
        return Ok(sliced);
    }
    let n = usize::try_from(df.r_len_u64()).unwrap_or(0);
    let (mut keep_1b, mut omit_1b) = (Vec::with_capacity(n), Vec::new());
    for i in 0..n {
        let r1 = RInteger::from_raw_abi(i32::try_from(i.saturating_add(1)).unwrap_or(1));
        if is_obs_missing(df, i) {
            if mode == "na.fail" {
                return Err(rt_err("missing values in object").into());
            }
            omit_1b.push(r1);
        } else {
            keep_1b.push(r1);
        }
    }
    if omit_1b.is_empty() {
        return Ok(df.clone());
    }
    let mut sliced = eval_subset_single(df, &[RVal::int_vec(keep_1b)], true, &mut Vec::new())
        .unwrap_or(RVal::Null);
    let mut omit_attr = RVal::int_vec(omit_1b);
    let mut dummy = 0_u64;
    let _ = omit_attr
        .attrs_mut(&mut dummy)
        .map(|a| a.class = Some(vec!["omit".to_owned()]));
    let _ = sliced
        .attrs_mut(&mut dummy)
        .map(|a| a.custom.insert("na.action".to_owned(), omit_attr));
    Ok(sliced)
}

/// Packages an already-computed `(DenseMatrix, colnames, assign)` triple into a 2-D R matrix.
///
/// # Arguments
/// * `mat` - Design [`DenseMatrix`].
/// * `col_names` - Column name strings.
/// * `assign` - Term assignment integer codes.
///
/// # Returns
/// 2-D design matrix [`RVal`] with `"assign"` attribute.
#[must_use]
pub(super) fn wrap_design_matrix_rval(
    mat: &DenseMatrix,
    col_names: &[String],
    assign: &[i32],
) -> RVal {
    let row_names: Vec<Option<String>> = (1..=mat.rows).map(|i| Some(i.to_string())).collect();
    let col_names_opt: Vec<Option<String>> = col_names.iter().cloned().map(Some).collect();
    let mut out = dense_to_rval(mat, Some(vec![Some(row_names), Some(col_names_opt)]));
    let assign_ints = assign.iter().copied().map(RInteger::from_raw_abi).collect();
    let mut dummy = 0_u64;
    let _ = out.attrs_mut(&mut dummy).map(|a| {
        a.custom
            .insert("assign".to_owned(), RVal::int_vec(assign_ints))
    });
    out
}

/// Packages [`build_design_matrix_from_frame`] into an R 2-D matrix with `"assign"` and `dimnames`.
///
/// # Arguments
/// * `spec` - [`TermsSpec`].
/// * `mf` - `model.frame` [`RVal`].
/// * `contr_arg` - Optional `contrasts.arg` list.
///
/// # Returns
/// 2-D design matrix [`RVal`].
///
/// # Errors
/// Propagates design matrix encoding errors.
pub(super) fn package_design_matrix_rval(
    spec: &TermsSpec,
    mf: &RVal,
    contr_arg: Option<&RVal>,
) -> RookResult<RVal> {
    let (mat, col_names, assign) = build_design_matrix_from_frame(spec, mf, contr_arg)?;
    Ok(wrap_design_matrix_rval(&mat, &col_names, &assign))
}

/// Reconstructs the `n x p` design [`DenseMatrix`] for `obj` on training data or `newdata`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `obj` - Fitted `"lm"` or `"glm"` model [`RVal`].
/// * `newdata_opt` - Optional `newdata` `data.frame` [`RVal`].
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Reconstructed design [`DenseMatrix`].
///
/// # Errors
/// Propagates missing formula/model frame or design encoding errors.
pub(super) fn extract_prediction_design_matrix(
    vm: &mut Vm,
    obj: &RVal,
    newdata_opt: Option<&RVal>,
    env_id: u32,
) -> FlowResult<DenseMatrix> {
    let mut warns = Vec::new();
    if let Some(nd) = newdata_opt {
        let one_sided = coerce_to_one_sided_formula(obj, env_id)?;
        let mf_args = [
            (Some("formula".to_owned()), one_sided),
            (Some("data".to_owned()), nd.clone()),
            (Some("na.action".to_owned()), RVal::scalar_str("na.pass")),
        ];
        let (mf, spec) = build_model_frame_and_spec(vm, &mf_args, env_id)?;
        return Ok(build_design_matrix_from_frame(&spec, &mf, None)?.0);
    }
    if let Some(xm) = lookup_named_list_elem(Some(obj), "x") {
        return Ok(rval_to_dense(xm, &mut warns)?);
    }
    let mf = lookup_named_list_elem(Some(obj), "model")
        .ok_or_else(|| rt_err("model object lacks 'model' or 'x' component"))?;
    let one_sided = coerce_to_one_sided_formula(obj, env_id)?;
    let spec = TermsSpec::parse_formula(&one_sided, &extract_data_col_names(Some(mf)), env_id)?;
    Ok(build_design_matrix_from_frame(&spec, mf, None)?.0)
}

/// Returns `true` if `name` is a formula, contrast, `lm`, `glm`, or model-diagnostic builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when handled by [`eval_stats_model_builtin`].
#[must_use]
pub fn is_stats_model_builtin(name: &str) -> bool {
    matches!(
        name,
        "as.formula"
            | "formula"
            | "terms"
            | "terms.formula"
            | "delete.response"
            | "na.omit"
            | "na.fail"
            | "na.pass"
            | "model.frame"
            | "model.response"
            | "model.offset"
            | "model.weights"
            | "model.matrix"
            | "contr.treatment"
            | "contr.sum"
            | "contr.helmert"
            | "contr.poly"
            | "contrasts"
            | "contrasts<-"
            | "lm"
            | "lm.fit"
            | "lm.wfit"
            | "summary.lm"
            | "print.lm"
            | "print.summary.lm"
            | "predict.lm"
            | "gaussian"
            | "binomial"
            | "poisson"
            | "Gamma"
            | "quasi"
            | "quasibinomial"
            | "quasipoisson"
            | "glm.control"
            | "glm"
            | "glm.fit"
            | "summary.glm"
            | "print.glm"
            | "print.summary.glm"
            | "predict.glm"
            | "residuals.glm"
            | "vcov.glm"
            | "coef"
            | "coefficients"
            | "residuals"
            | "resid"
            | "fitted"
            | "fitted.values"
            | "vcov"
            | "confint"
            | "predict"
            | "anova"
            | "anova.lm"
            | "anova.glm"
            | "print.anova"
            | "deviance"
            | "df.residual"
            | "nobs"
            | "logLik"
            | "print.logLik"
            | "AIC"
            | "BIC"
            | "hatvalues"
            | "cooks.distance"
            | "rstandard"
            | "rstudent"
    )
}

/// Dispatches formula, linear-model (`lm`), GLM (`glm`), and model-diagnostic builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`rook_eval_core::value::EvalOutput`].
///
/// # Errors
/// Propagates formula, rank, `IRLS` convergence, or coercion errors.
pub fn eval_stats_model_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let mut warns = Vec::new();
    let out = match name {
        "as.formula" | "formula" | "terms" | "terms.formula" | "delete.response" => {
            eval_formula_terms_builtin(name, &args, env_id)?
        }
        "na.omit" | "na.fail" | "na.pass" | "model.frame" | "model.response" | "model.offset"
        | "model.weights" | "model.matrix" | "contr.treatment" | "contr.sum" | "contr.helmert"
        | "contr.poly" | "contrasts" | "contrasts<-" => {
            eval_contrasts_or_frame_builtin(vm, name, &args, env_id, &mut warns)?
        }
        "lm" | "lm.fit" | "lm.wfit" | "summary.lm" | "print.lm" | "print.summary.lm"
        | "predict.lm" => eval_lm_builtin(vm, name, &args, env_id, &mut warns)?,
        "gaussian" | "binomial" | "poisson" | "Gamma" | "quasi" | "quasibinomial"
        | "quasipoisson" | "glm.control" | "glm" | "glm.fit" | "summary.glm" | "print.glm"
        | "print.summary.glm" | "predict.glm" | "residuals.glm" | "vcov.glm" => {
            eval_glm_builtin(vm, name, &args, env_id, &mut warns)?
        }
        _ => eval_model_s3_generic_builtin(vm, name, args, env_id, &mut warns)?,
    };
    vm.flush_warnings(warns, env_id)?;
    Ok(out)
}
