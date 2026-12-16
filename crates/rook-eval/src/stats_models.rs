// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Wilkinson-Rogers formula engine, `model.matrix` contrasts, `lm`, and `IRLS` `glm` (`rook-eval::stats_models`).

use crate::arrays::{dense_to_rval, rval_to_dense};
use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use crate::dataframe::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, column_obs_len,
    data_frame_dims, is_data_frame,
};
use crate::format::{deparse_val, format_rval_for_print};
use crate::lower_ast::parse_and_lower_r;
use crate::relational::{
    FactorParts, coerce_to_factor_parts, extract_factor_parts, is_factor_rval,
};
use crate::stats_builtins::{
    arg_opt, as_chr_slice, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg, req_dbl_arg,
};
use crate::stats_numerics::{dense_with_data, extract_numeric_table};
use crate::subset::eval_subset_single;
use crate::value::{
    AtomicStorage, EvalOutput, FlowResult, LangCall, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, Vm};
use core::fmt::Write as _;
use rook_core::{FileId, ProbScale, RDouble, RInteger, RLogical, TailSide};
use rook_error::RookResult;
use rook_rt::{
    DenseMatrix, lgamma_fn, pf_dist, pnorm, pt_dist, qnorm, qt_dist, u64_to_f64_exact_53,
};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Converts a `usize` count into `f64` without lossy `as` casts.
///
/// # Arguments
/// * `val` - Non-negative integer count.
///
/// # Returns
/// Exact 53-bit `f64` representation.
#[inline]
#[must_use]
pub(crate) fn usize_f64(val: usize) -> f64 {
    u64_to_f64_exact_53(u64::try_from(val).unwrap_or(0))
}

// ============================================================================
// Section 1: Wilkinson-Rogers Formula Engine (`TermsSpec`), `model.frame`,
//            Factor Contrasts, and `model.matrix`
// ============================================================================

/// Strongly-typed Wilkinson-Rogers model formula specification (`terms.formula`).
#[derive(Debug, Clone, PartialEq)]
pub struct TermsSpec {
    /// Optional response expression (`Some(y)` for two-sided `y ~ ...`, `None` for one-sided `~ ...`).
    pub response_expr: Option<RVal>,
    /// Deparsed response label (`Some("y")` when `response_expr` is present).
    pub response_label: Option<String>,
    /// Unique predictor/offset expressions referenced on the RHS (in first-seen order).
    pub rhs_var_exprs: Vec<RVal>,
    /// Deparsed variable labels matching `rhs_var_exprs`.
    pub rhs_var_labels: Vec<String>,
    /// Expanded interaction terms (each inner `Vec<usize>` is sorted unique indices into `rhs_var_exprs`).
    pub terms: Vec<Vec<usize>>,
    /// Indices into `rhs_var_exprs` representing `offset(...)` terms.
    pub offset_vars: Vec<usize>,
    /// Whether the model includes an `(Intercept)` column (`1` by default, `0` after `- 1` or `+ 0`).
    pub has_intercept: bool,
    /// Captured lexical `.Environment` id of the formula.
    pub formula_env: u32,
}

impl TermsSpec {
    /// Parses a homoiconic R `"formula"` call (`y ~ rhs` or `~ rhs`) into a [`TermsSpec`].
    ///
    /// # Arguments
    /// * `formula` - Lowered `~` [`RVal::Call`].
    /// * `data_cols` - Available column names from `data` for expanding `.`.
    /// * `fallback_env` - Caller environment id used when `.Environment` is absent.
    ///
    /// # Returns
    /// Parsed and algebraically simplified [`TermsSpec`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `formula` is not a `~` call or uses `.` without `data`.
    pub fn parse_formula(
        formula: &RVal,
        data_cols: &[String],
        fallback_env: u32,
    ) -> RookResult<Self> {
        let RVal::Call(lc) = formula else {
            return Err(rt_err("invalid formula: expected '~' language call"));
        };
        if !matches!(&lc.head, RVal::Symbol(s) if s == "~") {
            return Err(rt_err("invalid formula: expected '~' operator"));
        }
        let formula_env = match lc.attrs.custom.get(".Environment") {
            Some(RVal::Env(eid)) => *eid,
            _ => fallback_env,
        };
        let (resp_opt, rhs_expr) = match lc.args.as_slice() {
            [(_, only_rhs)] => (None, only_rhs),
            [(_, lhs), (_, rhs)] => (Some(lhs.clone()), rhs),
            _ => return Err(rt_err("invalid formula arity")),
        };
        let resp_label = resp_opt.as_ref().map(deparse_val);
        let mut builder = FormulaTermBuilder {
            data_cols,
            resp_label: resp_label.as_deref(),
            var_exprs: Vec::new(),
            var_labels: Vec::new(),
            offset_vars: Vec::new(),
        };
        let alg = builder.eval_rhs(rhs_expr)?;
        let (var_exprs, var_labels, offset_vars) =
            (builder.var_exprs, builder.var_labels, builder.offset_vars);
        let mut sorted_terms: Vec<Vec<usize>> = alg.terms.into_iter().collect();
        sorted_terms.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        Ok(Self {
            response_expr: resp_opt,
            response_label: resp_label,
            rhs_var_exprs: var_exprs,
            rhs_var_labels: var_labels,
            terms: sorted_terms,
            offset_vars,
            has_intercept: alg.intercept.unwrap_or(true),
            formula_env,
        })
    }

    /// Formats canonical R `term.labels` (`"x1"`, `"x1:x2"`, `"I(x^2)"`).
    ///
    /// # Returns
    /// Ordered term label strings.
    #[must_use]
    pub fn term_labels(&self) -> Vec<String> {
        self.terms
            .iter()
            .map(|indices| {
                indices
                    .iter()
                    .filter_map(|&vi| self.rhs_var_labels.get(vi).cloned())
                    .collect::<Vec<String>>()
                    .join(":")
            })
            .collect()
    }

    /// Attaches R `"terms"` attributes (`term.labels`, `order`, `intercept`, `response`, `factors`,
    /// `.Environment`) onto a `~` formula [`RVal`].
    ///
    /// # Arguments
    /// * `base_formula` - Formula [`RVal`] to decorate.
    ///
    /// # Returns
    /// S3 `c("terms", "formula")` object.
    #[must_use]
    pub fn to_terms_rval(&self, base_formula: &RVal) -> RVal {
        let mut out = base_formula.clone();
        let labels = self.term_labels();
        let orders: Vec<RInteger> = self
            .terms
            .iter()
            .map(|t| RInteger::from_raw_abi(i32::try_from(t.len()).unwrap_or(1)))
            .collect();
        let mut all_vars: Vec<String> = Vec::new();
        if let Some(ref rl) = self.response_label {
            all_vars.push(rl.clone());
        }
        all_vars.extend(self.rhs_var_labels.iter().cloned());
        let resp_offset = usize::from(self.response_expr.is_some());
        let n_rows = all_vars.len();
        let n_cols = self.terms.len();
        let mut fac_mat = vec![RInteger::ZERO; n_rows.saturating_mul(n_cols)];
        for (col_j, term) in self.terms.iter().enumerate() {
            for &vi in term {
                let row_i = vi.saturating_add(resp_offset);
                let idx = col_j.saturating_mul(n_rows).saturating_add(row_i);
                let _ = fac_mat.get_mut(idx).map(|s| *s = RInteger::ONE);
            }
        }
        let factors_rval = if n_cols == 0 {
            RVal::int_vec(Vec::new())
        } else {
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(fac_mat),
                RAttrs {
                    dim: Some(vec![n_rows, n_cols]),
                    dimnames: Some(vec![
                        Some(all_vars.into_iter().map(Some).collect()),
                        Some(labels.iter().cloned().map(Some).collect()),
                    ]),
                    ..RAttrs::default()
                },
            )))
        };
        let mut dummy = 0_u64;
        let _ = out.attrs_mut(&mut dummy).map(|at| {
            at.class = Some(vec!["terms".to_owned(), "formula".to_owned()]);
            at.custom.insert(
                "term.labels".to_owned(),
                RVal::chr_vec(labels.into_iter().map(Some).collect()),
            );
            at.custom.insert("order".to_owned(), RVal::int_vec(orders));
            at.custom.insert(
                "intercept".to_owned(),
                RVal::scalar_int(if self.has_intercept {
                    RInteger::ONE
                } else {
                    RInteger::ZERO
                }),
            );
            at.custom.insert(
                "response".to_owned(),
                RVal::scalar_int(if self.response_expr.is_some() {
                    RInteger::ONE
                } else {
                    RInteger::ZERO
                }),
            );
            at.custom.insert("factors".to_owned(), factors_rval);
            at.custom
                .insert(".Environment".to_owned(), RVal::Env(self.formula_env));
        });
        out
    }
}

/// Intermediate Wilkinson-Rogers algebraic term set during recursive RHS expansion.
#[derive(Default, Clone)]
struct FormulaAlgebra {
    /// Set of sorted variable-index tuples.
    terms: BTreeSet<Vec<usize>>,
    /// Explicit intercept override (`Some(true)` for `+ 1`, `Some(false)` for `- 1` / `+ 0`).
    intercept: Option<bool>,
}

/// Recursive Wilkinson-Rogers RHS expression visitor.
struct FormulaTermBuilder<'a> {
    /// Column names of `data` (used to expand `.`).
    data_cols: &'a [String],
    /// Optional response column label excluded from `.` expansion.
    resp_label: Option<&'a str>,
    /// Interned RHS variable expressions.
    var_exprs: Vec<RVal>,
    /// Deparsed variable labels.
    var_labels: Vec<String>,
    /// Indices of `offset(...)` terms in `var_exprs`.
    offset_vars: Vec<usize>,
}

impl FormulaTermBuilder<'_> {
    /// Interns an atomic predictor expression (`x`, `I(x^2)`, `log(x)`, `factor(g)`), returning its index.
    ///
    /// # Arguments
    /// * `expr` - Predictor [`RVal`].
    ///
    /// # Returns
    /// Index in `self.var_exprs`.
    fn intern_var(&mut self, expr: &RVal) -> usize {
        let label = deparse_val(expr);
        if let Some(pos) = self.var_labels.iter().position(|s| s == &label) {
            return pos;
        }
        let idx = self.var_exprs.len();
        self.var_exprs.push(expr.clone());
        self.var_labels.push(label);
        idx
    }

    /// Evaluates a Wilkinson-Rogers RHS sub-expression into [`FormulaAlgebra`].
    ///
    /// # Arguments
    /// * `expr` - Formula RHS [`RVal`].
    ///
    /// # Returns
    /// Expanded [`FormulaAlgebra`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `.` is used without `data` or power `^k` is invalid.
    #[allow(clippy::too_many_lines)]
    fn eval_rhs(&mut self, expr: &RVal) -> RookResult<FormulaAlgebra> {
        if let Some(num) = literal_zero_or_one(expr) {
            return Ok(FormulaAlgebra {
                terms: BTreeSet::new(),
                intercept: Some(num == 1),
            });
        }
        if matches!(expr, RVal::Symbol(s) if s == ".") {
            if self.data_cols.is_empty() {
                return Err(rt_err("'.' in formula and no 'data' argument"));
            }
            let mut terms = BTreeSet::new();
            for col in self.data_cols {
                if self.resp_label != Some(col.as_str()) {
                    let vi = self.intern_var(&RVal::Symbol(col.clone()));
                    let _ = terms.insert(vec![vi]);
                }
            }
            return Ok(FormulaAlgebra {
                terms,
                intercept: None,
            });
        }
        if let RVal::Call(lc) = expr
            && let RVal::Symbol(op) = &lc.head
        {
            match (op.as_str(), lc.args.as_slice()) {
                ("(" | "+", [(_, inner)]) => return self.eval_rhs(inner),
                ("offset", [(_, inner)]) => {
                    let vi = self.intern_var(inner);
                    if !self.offset_vars.contains(&vi) {
                        self.offset_vars.push(vi);
                    }
                    return Ok(FormulaAlgebra::default());
                }
                ("I", _) => {
                    let vi = self.intern_var(expr);
                    let mut terms = BTreeSet::new();
                    let _ = terms.insert(vec![vi]);
                    return Ok(FormulaAlgebra {
                        terms,
                        intercept: None,
                    });
                }
                ("-", [(_, inner)]) => {
                    if let Some(num) = literal_zero_or_one(inner) {
                        return Ok(FormulaAlgebra {
                            terms: BTreeSet::new(),
                            intercept: Some(num == 0),
                        });
                    }
                    let _ = self.eval_rhs(inner)?;
                    return Ok(FormulaAlgebra::default());
                }
                ("+", [(_, lhs), (_, rhs)]) => {
                    let mut a = self.eval_rhs(lhs)?;
                    let b = self.eval_rhs(rhs)?;
                    a.terms.extend(b.terms);
                    if b.intercept.is_some() {
                        a.intercept = b.intercept;
                    }
                    return Ok(a);
                }
                ("-", [(_, lhs), (_, rhs)]) => {
                    let mut a = self.eval_rhs(lhs)?;
                    if let Some(num) = literal_zero_or_one(rhs) {
                        a.intercept = Some(num == 0);
                        return Ok(a);
                    }
                    let b = self.eval_rhs(rhs)?;
                    for t in &b.terms {
                        let _ = a.terms.remove(t);
                    }
                    return Ok(a);
                }
                (":", [(_, lhs), (_, rhs)]) => {
                    let a = self.eval_rhs(lhs)?;
                    let b = self.eval_rhs(rhs)?;
                    return Ok(FormulaAlgebra {
                        terms: cross_term_sets(&a.terms, &b.terms),
                        intercept: None,
                    });
                }
                ("*", [(_, lhs), (_, rhs)]) => {
                    let a = self.eval_rhs(lhs)?;
                    let b = self.eval_rhs(rhs)?;
                    let mut terms = cross_term_sets(&a.terms, &b.terms);
                    terms.extend(a.terms);
                    terms.extend(b.terms);
                    return Ok(FormulaAlgebra {
                        terms,
                        intercept: b.intercept.or(a.intercept),
                    });
                }
                ("^", [(_, base), (_, exp_val)]) => {
                    let base_alg = self.eval_rhs(base)?;
                    let mut warns = Vec::new();
                    let deg_i = to_int_vec(exp_val, &mut warns)
                        .ok()
                        .and_then(|v| v.first().copied())
                        .and_then(RInteger::to_finite_i32)
                        .unwrap_or(0);
                    if deg_i < 1 {
                        return Err(rt_err("invalid power in formula"));
                    }
                    let deg = usize::try_from(deg_i).unwrap_or(1);
                    let mut acc = base_alg.terms.clone();
                    for _ in 1..deg {
                        let crossed = cross_term_sets(&acc, &base_alg.terms);
                        acc.extend(crossed);
                    }
                    return Ok(FormulaAlgebra {
                        terms: acc,
                        intercept: base_alg.intercept,
                    });
                }
                _ => {}
            }
        }
        let vi = self.intern_var(expr);
        let mut terms = BTreeSet::new();
        let _ = terms.insert(vec![vi]);
        Ok(FormulaAlgebra {
            terms,
            intercept: None,
        })
    }
}

/// Returns `Some(0)` or `Some(1)` when `expr` is literal integer/double `0` or `1` in a formula.
///
/// # Arguments
/// * `expr` - Candidate formula literal [`RVal`].
///
/// # Returns
/// `Some(0)` or `Some(1)` if literal `0`/`1`, else `None`.
#[must_use]
fn literal_zero_or_one(expr: &RVal) -> Option<i32> {
    let RVal::Atomic(vb) = expr else {
        return None;
    };
    match &vb.storage {
        AtomicStorage::Integer(ints) => match ints.as_slice() {
            [ri] => ri.to_finite_i32().filter(|&v| v == 0 || v == 1),
            _ => None,
        },
        AtomicStorage::Double(dbls) => match dbls.as_slice() {
            [d] if !d.is_na_or_nan() => {
                let f = d.to_f64();
                if (f - 0.0).abs() == 0.0 {
                    Some(0)
                } else if (f - 1.0).abs() == 0.0 {
                    Some(1)
                } else {
                    None
                }
            }
            _ => None,
        },
        AtomicStorage::Raw(_)
        | AtomicStorage::Logical(_)
        | AtomicStorage::Complex(_)
        | AtomicStorage::Character(_) => None,
    }
}

/// Computes the interaction cross-product `A : B` merging sorted variable-index vectors.
///
/// # Arguments
/// * `left` - Left term set.
/// * `right` - Right term set.
///
/// # Returns
/// Crossed interaction term set.
#[must_use]
fn cross_term_sets(
    left: &BTreeSet<Vec<usize>>,
    right: &BTreeSet<Vec<usize>>,
) -> BTreeSet<Vec<usize>> {
    let mut out = BTreeSet::new();
    for a in left {
        for b in right {
            let mut merged = a.clone();
            for &vi in b {
                if !merged.contains(&vi) {
                    merged.push(vi);
                }
            }
            merged.sort_unstable();
            let _ = out.insert(merged);
        }
    }
    out
}

/// Coerces a formula call, character string, or model/model.frame carrying `"terms"` into an S3 `"formula"` [`LangCall`].
///
/// # Arguments
/// * `obj` - Formula, character string, or fitted model [`RVal`].
/// * `env_id` - Default `.Environment` id.
///
/// # Returns
/// Reference-counted S3 `"formula"` [`LangCall`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `obj` cannot be parsed as a formula.
pub(crate) fn coerce_to_formula_call(obj: &RVal, env_id: u32) -> RookResult<Rc<LangCall>> {
    if let RVal::Call(lc) = obj
        && matches!(&lc.head, RVal::Symbol(s) if s == "~")
    {
        let mut out = (**lc).clone();
        if out.attrs.class.is_none() {
            out.attrs.class = Some(vec!["formula".to_owned()]);
        }
        out.attrs
            .custom
            .entry(".Environment".to_owned())
            .or_insert(RVal::Env(env_id));
        return Ok(Rc::new(out));
    }
    if let Some(terms_attr) = obj.attrs().and_then(|a| a.custom.get("terms")) {
        return coerce_to_formula_call(terms_attr, env_id);
    }
    if let Some(t_el) = lookup_named_list_elem(Some(obj), "terms") {
        return coerce_to_formula_call(t_el, env_id);
    }
    let Some(chrs) = as_chr_slice(obj) else {
        return Err(rt_err("cannot coerce object to 'formula'"));
    };
    let src = chrs
        .first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err("cannot coerce object to 'formula'"))?;
    let lowered = parse_and_lower_r(FileId::from_non_zero(core::num::NonZeroU32::MIN), &src)?;
    let first = lowered
        .into_iter()
        .next()
        .ok_or_else(|| rt_err("empty formula string"))?;
    if let RVal::Call(lc) = &first
        && matches!(&lc.head, RVal::Symbol(s) if s == "~")
    {
        return coerce_to_formula_call(&first, env_id);
    }
    Err(rt_err("parsed string is not a '~' formula"))
}

/// Coerces a formula call, character string, or model/model.frame carrying `"terms"` into a `"formula"` [`RVal`].
///
/// # Arguments
/// * `obj` - Formula, character string, or fitted model [`RVal`].
/// * `env_id` - Default `.Environment` id.
///
/// # Returns
/// S3 `"formula"` [`RVal::Call`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `obj` cannot be parsed as a formula.
pub(crate) fn coerce_to_formula(obj: &RVal, env_id: u32) -> RookResult<RVal> {
    Ok(RVal::Call(coerce_to_formula_call(obj, env_id)?))
}

/// Coerces `obj` into a formula and strips any LHS response, returning a one-sided `~ rhs` `"formula"` [`RVal`].
///
/// # Arguments
/// * `obj` - Formula, character string, or fitted model [`RVal`].
/// * `env_id` - Fallback `.Environment` id.
///
/// # Returns
/// One-sided S3 `"formula"` [`RVal::Call`].
///
/// # Errors
/// Propagates [`coerce_to_formula_call`] errors.
fn coerce_to_one_sided_formula(obj: &RVal, env_id: u32) -> RookResult<RVal> {
    let lc = coerce_to_formula_call(obj, env_id)?;
    let rhs = lc.args.last().map_or(RVal::Null, |(_, v)| v.clone());
    let f_env = match lc.attrs.custom.get(".Environment") {
        Some(RVal::Env(eid)) => *eid,
        _ => env_id,
    };
    coerce_to_formula(
        &RVal::make_call(RVal::Symbol("~".to_owned()), vec![(None, rhs)]),
        f_env,
    )
}

/// Evaluates `contr.treatment(n, base = 1, contrasts = TRUE)` contrast matrix.
///
/// # Arguments
/// * `levels` - Level labels (`len >= 1`).
/// * `base_1` - 1-based reference level (`default: 1`).
/// * `contrasts` - When `false`, returns the full `K x K` identity matrix.
///
/// # Returns
/// `(K, ncols, col_major_f64, col_labels)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `levels` is empty or `base_1` is out of range.
fn build_contr_treatment(
    levels: &[String],
    base_1: usize,
    contrasts: bool,
) -> RookResult<(usize, usize, Vec<f64>, Vec<String>)> {
    let k = levels.len();
    if [k == 0, base_1 == 0, base_1 > k].into_iter().any(|b| b) {
        return Err(rt_err(
            "invalid number of levels or 'base' in contr.treatment",
        ));
    }
    if !contrasts || k == 1 {
        let mut mat = vec![0.0_f64; k.saturating_mul(k)];
        for i in 0..k {
            let idx = i.saturating_mul(k).saturating_add(i);
            let _ = mat.get_mut(idx).map(|s| *s = 1.0);
        }
        return Ok((k, k, mat, levels.to_vec()));
    }
    let base0 = base_1.saturating_sub(1);
    let ncols = k.saturating_sub(1);
    let mut mat = vec![0.0_f64; k.saturating_mul(ncols)];
    let mut col_labels = Vec::with_capacity(ncols);
    let mut out_c = 0_usize;
    for lvl_i in 0..k {
        if lvl_i == base0 {
            continue;
        }
        let idx = out_c.saturating_mul(k).saturating_add(lvl_i);
        let _ = mat.get_mut(idx).map(|s| *s = 1.0);
        col_labels.push(levels.get(lvl_i).cloned().unwrap_or_default());
        out_c = out_c.saturating_add(1);
    }
    Ok((k, ncols, mat, col_labels))
}

/// Evaluates `contr.sum(n, contrasts = TRUE)` sum-to-zero contrast matrix.
///
/// # Arguments
/// * `levels` - Level labels (`len >= 2` when `contrasts == true`).
/// * `contrasts` - When `false`, delegates to identity matrix.
///
/// # Returns
/// `(K, ncols, col_major_f64, col_labels)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `levels.len() < 2` with `contrasts == true`.
fn build_contr_sum(
    levels: &[String],
    contrasts: bool,
) -> RookResult<(usize, usize, Vec<f64>, Vec<String>)> {
    let k = levels.len();
    if !contrasts {
        return build_contr_treatment(levels, 1, false);
    }
    if k < 2 {
        return Err(rt_err("not enough degrees of freedom to define contrasts"));
    }
    let ncols = k.saturating_sub(1);
    let mut mat = vec![0.0_f64; k.saturating_mul(ncols)];
    let mut col_labels = Vec::with_capacity(ncols);
    for c in 0..ncols {
        let diag = c.saturating_mul(k).saturating_add(c);
        let last = c.saturating_mul(k).saturating_add(ncols);
        let _ = mat.get_mut(diag).map(|s| *s = 1.0);
        let _ = mat.get_mut(last).map(|s| *s = -1.0);
        col_labels.push(c.saturating_add(1).to_string());
    }
    Ok((k, ncols, mat, col_labels))
}

/// Evaluates `contr.helmert(n, contrasts = TRUE)` Helmert contrast matrix.
///
/// # Arguments
/// * `levels` - Level labels (`len >= 2` when `contrasts == true`).
/// * `contrasts` - When `false`, delegates to identity matrix.
///
/// # Returns
/// `(K, ncols, col_major_f64, col_labels)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `levels.len() < 2` with `contrasts == true`.
fn build_contr_helmert(
    levels: &[String],
    contrasts: bool,
) -> RookResult<(usize, usize, Vec<f64>, Vec<String>)> {
    let k = levels.len();
    if !contrasts {
        return build_contr_treatment(levels, 1, false);
    }
    if k < 2 {
        return Err(rt_err("not enough degrees of freedom to define contrasts"));
    }
    let ncols = k.saturating_sub(1);
    let mut mat = vec![0.0_f64; k.saturating_mul(ncols)];
    let mut col_labels = Vec::with_capacity(ncols);
    for c in 0..ncols {
        for r in 0..=c {
            let idx = c.saturating_mul(k).saturating_add(r);
            let _ = mat.get_mut(idx).map(|s| *s = -1.0);
        }
        let pos_idx = c.saturating_mul(k).saturating_add(c.saturating_add(1));
        let _ = mat
            .get_mut(pos_idx)
            .map(|s| *s = usize_f64(c.saturating_add(1)));
        col_labels.push(c.saturating_add(1).to_string());
    }
    Ok((k, ncols, mat, col_labels))
}

/// Evaluates `contr.poly(n, scores = 1:n, contrasts = TRUE)` orthogonal polynomial contrasts via Gram-Schmidt.
///
/// # Arguments
/// * `levels` - Level labels (`len >= 2` when `contrasts == true`).
/// * `scores` - Distinct finite numeric scores of length `levels.len()`.
/// * `contrasts` - When `false`, returns identity matrix.
///
/// # Returns
/// `(K, ncols, col_major_f64, col_labels)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on `< 2` levels or mismatched/degenerate `scores`.
fn build_contr_poly(
    levels: &[String],
    scores: &[f64],
    contrasts: bool,
) -> RookResult<(usize, usize, Vec<f64>, Vec<String>)> {
    let k = levels.len();
    if !contrasts {
        return build_contr_treatment(levels, 1, false);
    }
    if [k < 2, scores.len() != k].into_iter().any(|b| b) {
        return Err(rt_err("invalid levels or scores in contr.poly"));
    }
    let mean_s = scores.iter().copied().sum::<f64>() / usize_f64(k);
    let centered: Vec<f64> = scores.iter().map(|&s| s - mean_s).collect();
    let mut basis: Vec<Vec<f64>> = Vec::with_capacity(k);
    basis.push(vec![1.0 / usize_f64(k).sqrt(); k]);
    for deg in 1..k {
        let deg_i = i32::try_from(deg).unwrap_or(1);
        let mut col: Vec<f64> = centered.iter().map(|&x| x.powi(deg_i)).collect();
        for prev in &basis {
            let dot: f64 = col.iter().zip(prev.iter()).map(|(&a, &b)| a * b).sum();
            for (slot, &pv) in col.iter_mut().zip(prev.iter()) {
                *slot = dot.mul_add(-pv, *slot);
            }
        }
        let norm = col.iter().map(|&v| v * v).sum::<f64>().sqrt();
        if norm <= 1e-12 {
            return Err(rt_err("'scores' are not all distinct in contr.poly"));
        }
        for slot in &mut col {
            *slot /= norm;
        }
        basis.push(col);
    }
    let ncols = k.saturating_sub(1);
    let mut mat = vec![0.0_f64; k.saturating_mul(ncols)];
    let std_names = [".L", ".Q", ".C"];
    let mut labels = Vec::with_capacity(ncols);
    for (c, col_vec) in basis.into_iter().skip(1).enumerate() {
        for (r, val) in col_vec.into_iter().enumerate() {
            let idx = c.saturating_mul(k).saturating_add(r);
            let _ = mat.get_mut(idx).map(|s| *s = val);
        }
        let lbl = std_names
            .get(c)
            .map_or_else(|| format!("^{}", c.saturating_add(1)), |&s| s.to_owned());
        labels.push(lbl);
    }
    Ok((k, ncols, mat, labels))
}

/// Parses the levels list `n` passed to `contr.treatment`, `contr.sum`, `contr.helmert`, or `contr.poly`.
///
/// # Arguments
/// * `n_val` - Scalar level count (`>= 1`) or level name vector.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Vector of level label strings.
///
/// # Errors
/// Propagates invalid level count or coercion errors.
fn parse_contrast_levels(n_val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<String>> {
    if let Some(chrs) = as_chr_slice(n_val) {
        if chrs.is_empty() {
            return Err(rt_err("empty levels in contrast function"));
        }
        return Ok(chrs
            .iter()
            .map(|o| o.clone().unwrap_or_else(|| "NA".to_owned()))
            .collect());
    }
    let k_i = to_int_vec(n_val, warns)?
        .first()
        .copied()
        .and_then(RInteger::to_finite_i32)
        .filter(|_| n_val.r_len_u64() == 1)
        .ok_or_else(|| rt_err("invalid 'n' in contrast function"))?;
    let k = usize::try_from(k_i).map_err(|_| rt_err("invalid 'n' in contrast function"))?;
    if k == 0 {
        return Err(rt_err("contrasts require at least 1 level"));
    }
    Ok((1..=k).map(|i| i.to_string()).collect())
}

/// Packages a `(nrows, ncols, col_major_f64, row_labels, col_labels)` contrast matrix into an [`RVal`].
///
/// # Arguments
/// * `k` - Number of factor levels (`nrow`).
/// * `ncols` - Number of contrast columns (`ncol`).
/// * `data` - Column-major contrast entries.
/// * `row_labels` - Factor level names.
/// * `col_labels` - Contrast column labels.
///
/// # Returns
/// 2-D `double` matrix [`RVal`].
#[must_use]
fn contrast_matrix_rval(
    k: usize,
    ncols: usize,
    data: Vec<f64>,
    row_labels: &[String],
    col_labels: Vec<String>,
) -> RVal {
    RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(data.into_iter().map(RDouble::from_f64).collect()),
        RAttrs {
            dim: Some(vec![k, ncols]),
            dimnames: Some(vec![
                Some(row_labels.iter().cloned().map(Some).collect()),
                Some(col_labels.into_iter().map(Some).collect()),
            ]),
            ..RAttrs::default()
        },
        true,
    )))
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
        let nr = dims.first().copied().unwrap_or(0);
        let nc = dims.get(1).copied().unwrap_or(0);
        return (0..nc).any(|c| {
            is_flat_elem_missing(&vb.storage, c.saturating_mul(nr).saturating_add(row_i))
        });
    }
    is_flat_elem_missing(&vb.storage, row_i)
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
        AtomicStorage::Complex(v) => v.get(idx).copied().is_none_or(rook_core::RComplex::is_na),
        AtomicStorage::Character(v) => v.get(idx).and_then(Option::as_ref).is_none(),
    }
}

/// Filters `df` according to `na_action_name` (`"na.omit"`, `"na.fail"`, or `"na.pass"`).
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
/// Returns [`rook_error::RookError::Runtime`] when `mode == "na.fail"` and missing values exist.
fn apply_na_action(vm: &Vm, df: &RVal, mode: &str) -> FlowResult<RVal> {
    if mode == "na.pass" {
        return Ok(df.clone());
    }
    if let Some(lb) = as_data_frame_list(df) {
        let nrows = RowNamesStorage::from_list_box(lb).row_count().get();
        let mut keep_1based = Vec::with_capacity(nrows);
        let mut omitted_1based = Vec::new();
        for r in 0..nrows {
            let has_na = lb.elems.iter().any(|col| is_obs_missing(col, r));
            let r1 = RInteger::from_raw_abi(i32::try_from(r.saturating_add(1)).unwrap_or(1));
            if has_na {
                if mode == "na.fail" {
                    return Err(rt_err("missing values in object").into());
                }
                omitted_1based.push(r1);
            } else {
                keep_1based.push(r1);
            }
        }
        if omitted_1based.is_empty() {
            return Ok(df.clone());
        }
        let keep_val = RVal::int_vec(keep_1based);
        let mut sliced = crate::dataframe::subset_single_data_frame(
            vm,
            &[
                (None, df.clone()),
                (None, keep_val),
                (None, RVal::MissingArg),
                (Some("drop".to_owned()), RVal::scalar_bool(false)),
            ],
        )?;
        let mut omit_attr = RVal::int_vec(omitted_1based);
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
    let mut keep_1based = Vec::with_capacity(n);
    let mut omitted_1based = Vec::new();
    for i in 0..n {
        let r1 = RInteger::from_raw_abi(i32::try_from(i.saturating_add(1)).unwrap_or(1));
        if is_obs_missing(df, i) {
            if mode == "na.fail" {
                return Err(rt_err("missing values in object").into());
            }
            omitted_1based.push(r1);
        } else {
            keep_1based.push(r1);
        }
    }
    if omitted_1based.is_empty() {
        return Ok(df.clone());
    }
    let mut warns = Vec::new();
    let mut sliced = eval_subset_single(df, &[RVal::int_vec(keep_1based)], true, &mut warns)
        .unwrap_or(RVal::Null);
    let mut omit_attr = RVal::int_vec(omitted_1based);
    let mut dummy = 0_u64;
    let _ = omit_attr
        .attrs_mut(&mut dummy)
        .map(|a| a.class = Some(vec!["omit".to_owned()]));
    let _ = sliced
        .attrs_mut(&mut dummy)
        .map(|a| a.custom.insert("na.action".to_owned(), omit_attr));
    Ok(sliced)
}

/// Expanded design columns `(col_names, col_vectors)` for a single RHS variable under full-level vs contrast coding.
struct VarDesignBlock {
    /// Column labels (prefixed with variable label for factors).
    names: Vec<String>,
    /// Column data vectors (each of length `n_obs`).
    cols: Vec<Vec<f64>>,
    /// `true` when this variable is a categorical factor / character column.
    is_factor: bool,
}

/// Encodes a single variable `col_val` of length `n_obs` into a [`VarDesignBlock`].
///
/// # Arguments
/// * `var_label` - Variable label (`"x"`, `"grp"`).
/// * `col_val` - Evaluated column [`RVal`] from `model.frame`.
/// * `n_obs` - Row count.
/// * `use_contrasts` - `true` for `K - 1` contrasts, `false` for full `K` indicator columns.
/// * `contr_override` - Optional custom contrast matrix or function name from `contrasts.arg`.
///
/// # Returns
/// Encoded [`VarDesignBlock`].
///
/// # Errors
/// Propagates contrast dimension or coercion errors.
fn encode_variable_block(
    var_label: &str,
    col_val: &RVal,
    n_obs: usize,
    use_contrasts: bool,
    contr_override: Option<&RVal>,
) -> RookResult<VarDesignBlock> {
    let is_cat = is_factor_rval(col_val) || col_val.typeof_str() == "character";
    if is_cat {
        let fp = coerce_to_factor_parts(col_val).unwrap_or(FactorParts {
            codes: Vec::new(),
            levels: Vec::new(),
            is_ordered: false,
        });
        let k = fp.levels.len().max(1);
        let custom_contr =
            contr_override.or_else(|| col_val.attrs().and_then(|a| a.custom.get("contrasts")));
        let (_, nc, cmat, clbls) = if !use_contrasts {
            build_contr_treatment(&fp.levels, 1, false)?
        } else if let Some(cv) = custom_contr {
            resolve_factor_contrast_spec(&fp.levels, cv)?
        } else if fp.is_ordered && k >= 2 {
            build_default_contr_poly(&fp.levels)
        } else {
            build_contr_treatment(&fp.levels, 1, true)?
        };
        let mut cols = vec![vec![0.0_f64; n_obs]; nc];
        for (row_i, &code) in fp.codes.iter().take(n_obs).enumerate() {
            let lvl0 = code
                .to_finite_i32()
                .and_then(|c| usize::try_from(c.saturating_sub(1)).ok())
                .unwrap_or(usize::MAX);
            for (col_j, col_buf) in cols.iter_mut().enumerate() {
                let val = if lvl0 < k {
                    cmat.get(col_j.saturating_mul(k).saturating_add(lvl0))
                        .copied()
                        .unwrap_or(0.0)
                } else {
                    f64::NAN
                };
                let _ = col_buf.get_mut(row_i).map(|s| *s = val);
            }
        }
        let names = clbls
            .into_iter()
            .map(|l| format!("{var_label}{l}"))
            .collect();
        return Ok(VarDesignBlock {
            names,
            cols,
            is_factor: true,
        });
    }

    let mut warns = Vec::new();
    let dbls = to_dbl_vec(col_val, &mut warns)?;
    if let Some(dims) = col_val.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
    {
        let nr = dims.first().copied().unwrap_or(0);
        let nc = dims.get(1).copied().unwrap_or(0);
        let sub_cn = col_val
            .attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(1))
            .cloned()
            .flatten();
        let mut cols = Vec::with_capacity(nc);
        let mut names = Vec::with_capacity(nc);
        for c in 0..nc {
            let slice = dbls
                .get(c.saturating_mul(nr)..c.saturating_add(1).saturating_mul(nr))
                .unwrap_or_default();
            cols.push(
                slice
                    .iter()
                    .take(n_obs)
                    .copied()
                    .map(RDouble::to_f64)
                    .collect(),
            );
            let suffix = sub_cn
                .as_ref()
                .and_then(|v| v.get(c))
                .and_then(Option::as_deref)
                .map_or_else(|| c.saturating_add(1).to_string(), ToOwned::to_owned);
            names.push(format!("{var_label}{suffix}"));
        }
        return Ok(VarDesignBlock {
            names,
            cols,
            is_factor: false,
        });
    }
    let col: Vec<f64> = dbls.into_iter().take(n_obs).map(RDouble::to_f64).collect();
    Ok(VarDesignBlock {
        names: vec![var_label.to_owned()],
        cols: vec![col],
        is_factor: false,
    })
}

/// Resolves an explicit contrast matrix or contrast-function name (`"contr.sum"`, `"contr.helmert"`,
/// `"contr.poly"`, `"contr.treatment"`) for `levels`.
///
/// # Arguments
/// * `levels` - Factor level names.
/// * `spec` - Contrast matrix or character name [`RVal`].
///
/// # Returns
/// `(K, ncols, col_major_f64, col_labels)`.
///
/// # Errors
/// Propagates unknown contrast name or non-conformable contrast matrix errors.
fn resolve_factor_contrast_spec(
    levels: &[String],
    spec: &RVal,
) -> RookResult<(usize, usize, Vec<f64>, Vec<String>)> {
    if let Some(chrs) = as_chr_slice(spec) {
        let name = chrs.first().cloned().flatten().unwrap_or_default();
        return match name.as_str() {
            "contr.treatment" => build_contr_treatment(levels, 1, true),
            "contr.sum" => build_contr_sum(levels, true),
            "contr.helmert" => build_contr_helmert(levels, true),
            "contr.poly" => {
                let scores: Vec<f64> = (1..=levels.len()).map(usize_f64).collect();
                build_contr_poly(levels, &scores, true)
            }
            other => Err(rt_err(format!("unknown contrast function '{other}'"))),
        };
    }
    let mut warns = Vec::new();
    let mat = rval_to_dense(spec, &mut warns)?;
    if mat.rows != levels.len() {
        return Err(rt_err(
            "contrast matrix row count does not match factor levels",
        ));
    }
    let cn = spec
        .attrs()
        .and_then(|a| a.dimnames.as_ref())
        .and_then(|dn| dn.get(1))
        .cloned()
        .flatten();
    let labels = (0..mat.cols)
        .map(|c| {
            cn.as_ref()
                .and_then(|v| v.get(c))
                .and_then(Option::as_deref)
                .map_or_else(|| c.saturating_add(1).to_string(), ToOwned::to_owned)
        })
        .collect();
    Ok((mat.rows, mat.cols, mat.data, labels))
}

/// Builds `(DenseMatrix, colnames, assign_vec)` design matrix from a [`TermsSpec`] and evaluated `model.frame`.
///
/// # Arguments
/// * `spec` - Parsed [`TermsSpec`].
/// * `mf` - Evaluated `model.frame` `data.frame` [`RVal`].
/// * `contrasts_arg` - Optional named `list` overriding factor contrasts.
///
/// # Returns
/// `(design_matrix, col_names, assign_codes)`.
///
/// # Errors
/// Propagates missing column or contrast errors.
pub fn build_design_matrix_from_frame(
    spec: &TermsSpec,
    mf: &RVal,
    contrasts_arg: Option<&RVal>,
) -> RookResult<(DenseMatrix, Vec<String>, Vec<i32>)> {
    let lb = as_data_frame_list(mf)
        .ok_or_else(|| rt_err("'data' must be a model.frame / data.frame"))?;
    let n_obs = RowNamesStorage::from_list_box(lb).row_count().get();
    let df_names: Vec<String> = lb
        .attrs
        .names
        .as_ref()
        .map_or_default(|v| v.iter().map(|o| o.clone().unwrap_or_default()).collect());

    let mut out_cols: Vec<Vec<f64>> = Vec::new();
    let mut out_names: Vec<String> = Vec::new();
    let mut assign: Vec<i32> = Vec::new();

    if spec.has_intercept {
        out_cols.push(vec![1.0_f64; n_obs]);
        out_names.push("(Intercept)".to_owned());
        assign.push(0);
    }

    let mut used_no_intercept_full_factor = spec.has_intercept;
    for (term_idx, term_vars) in spec.terms.iter().enumerate() {
        let term_code = i32::try_from(term_idx.saturating_add(1)).unwrap_or(1);
        let mut blocks: Vec<VarDesignBlock> = Vec::with_capacity(term_vars.len());
        for &vi in term_vars {
            let vlabel = spec.rhs_var_labels.get(vi).cloned().unwrap_or_default();
            let col_pos = df_names
                .iter()
                .position(|n| n == &vlabel)
                .ok_or_else(|| rt_err(format!("variable '{vlabel}' not found in model.frame")))?;
            let col_val = lb.elems.get(col_pos).unwrap_or(&RVal::Null);
            let is_cat = is_factor_rval(col_val) || col_val.typeof_str() == "character";
            let use_contr = if !used_no_intercept_full_factor && is_cat && term_vars.len() == 1 {
                used_no_intercept_full_factor = true;
                false
            } else {
                // In R, if an interaction term has a factor whose lower-order subset was omitted,
                // full levels are used; when main effects are present, contrasts are used.
                term_vars.len() == 1 || {
                    let without: Vec<usize> =
                        term_vars.iter().copied().filter(|&x| x != vi).collect();
                    spec.terms.iter().any(|prev| prev == &without)
                }
            };
            let override_c = lookup_named_list_elem(contrasts_arg, &vlabel);
            blocks.push(encode_variable_block(
                &vlabel, col_val, n_obs, use_contr, override_c,
            )?);
        }

        let mut acc_names = vec![String::new()];
        let mut acc_cols = vec![vec![1.0_f64; n_obs]];
        for blk in blocks {
            let mut next_names =
                Vec::with_capacity(acc_names.len().saturating_mul(blk.names.len()));
            let mut next_cols = Vec::with_capacity(acc_cols.len().saturating_mul(blk.cols.len()));
            let _ = blk.is_factor;
            for (bn, bc) in blk.names.iter().zip(blk.cols.iter()) {
                for (an, ac) in acc_names.iter().zip(acc_cols.iter()) {
                    let combined_name = if an.is_empty() {
                        bn.clone()
                    } else {
                        format!("{an}:{bn}")
                    };
                    let prod: Vec<f64> = ac.iter().zip(bc.iter()).map(|(&a, &b)| a * b).collect();
                    next_names.push(combined_name);
                    next_cols.push(prod);
                }
            }
            acc_names = next_names;
            acc_cols = next_cols;
        }
        for (nm, col_data) in acc_names.into_iter().zip(acc_cols) {
            out_names.push(nm);
            out_cols.push(col_data);
            assign.push(term_code);
        }
    }

    let ncols = out_cols.len();
    let mut flat = Vec::with_capacity(n_obs.saturating_mul(ncols));
    for col in out_cols {
        flat.extend(col);
    }
    let mat = dense_with_data(n_obs, ncols, flat);
    Ok((mat, out_names, assign))
}

/// Evaluates default orthogonal polynomial contrasts `1..=K` for ordered factors with `K >= 2`.
///
/// # Arguments
/// * `levels` - Ordered factor level names (`len >= 2`).
///
/// # Returns
/// `(K, K - 1, col_major_f64, col_labels)`.
#[must_use]
fn build_default_contr_poly(levels: &[String]) -> (usize, usize, Vec<f64>, Vec<String>) {
    let scores: Vec<f64> = (1..=levels.len()).map(usize_f64).collect();
    build_contr_poly(levels, &scores, true).unwrap_or_default()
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
fn lookup_named_list_elem<'a>(list_opt: Option<&'a RVal>, key: &str) -> Option<&'a RVal> {
    let RVal::List(lb) = list_opt? else {
        return None;
    };
    let nms = lb.attrs.names.as_ref()?;
    nms.iter()
        .zip(lb.elems.iter())
        .find_map(|(n, el)| (n.as_deref() == Some(key)).then_some(el))
}

// ============================================================================
// Section 2: Column-Pivoted Weighted Householder QR & Linear Models (`lm`)
// ============================================================================

/// Complete least-squares decomposition from column-pivoted Householder QR of $\sqrt{w} X$.
#[derive(Debug, Clone)]
pub(crate) struct PivotedQrLsResult {
    /// Numerical rank $r \in 0..=\min(n, p)$.
    pub rank: usize,
    /// 1-based column permutation (`len == p`).
    pub pivot_1based: Vec<usize>,
    /// Parameter estimates in original column order (`NA` for aliased columns `pivot[r..p]`).
    pub coefficients: Vec<RDouble>,
    /// Fitted values `offset[i] + X[i, :] * beta`.
    pub fitted: Vec<f64>,
    /// Response residuals `y[i] - fitted[i]`.
    pub residuals: Vec<f64>,
    /// Orthonormal effects `Q^T (sqrt(w) * (y - offset))` (`len == n`).
    pub effects: Vec<f64>,
    /// Packed upper-triangular `R` + Householder vectors (`n x p` in pivoted column order).
    pub qr_packed: DenseMatrix,
    /// Householder scalar factors (`len == p`).
    pub qraux: Vec<f64>,
    /// Inverse of active upper-triangular $R_{11}$ (`r x r`).
    pub r11_inv: DenseMatrix,
    /// Unscaled parameter covariance `R11^{-1} * R11^{-T}` (`r x r`).
    pub cov_unscaled: DenseMatrix,
    /// Diagonal leverage values `h[i]` (`len == n`).
    pub hat: Vec<f64>,
    /// Residual degrees of freedom (`n_pos_weights - rank`).
    pub df_residual: usize,
}

/// Solves weighted linear least squares $\min_\beta \|\sqrt{w} (y - \text{offset} - X \beta)\|_2^2$
/// via column-pivoted Householder QR with tolerance `tol` (`default: 1e-7`, matching R's `dqrdc2`).
///
/// Preserves original column order among well-conditioned columns (pivoting out only rank-deficient
/// columns whose residual norm drops below `tol * orig_col_norm`, exactly like R's `dqrdc2` so Type-I
/// sequential `anova.lm` sums of squares respect formula term order!).
///
/// # Arguments
/// * `x_mat` - `n x p` design [`DenseMatrix`].
/// * `y_vec` - Length-`n` response vector.
/// * `weights_opt` - Optional length-`n` non-negative case weights.
/// * `offset_opt` - Optional length-`n` known offset vector.
/// * `tol` - Relative rank-deficiency tolerance (`1e-7`).
///
/// # Returns
/// [`PivotedQrLsResult`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on dimension mismatch, negative weights, or non-finite inputs.
#[allow(clippy::too_many_lines)]
pub(crate) fn solve_pivoted_weighted_qr(
    x_mat: &DenseMatrix,
    y_vec: &[f64],
    weights_opt: Option<&[f64]>,
    offset_opt: Option<&[f64]>,
    tol: f64,
) -> RookResult<PivotedQrLsResult> {
    let n = x_mat.rows;
    let p = x_mat.cols;
    if [
        n == 0,
        y_vec.len() != n,
        y_vec.iter().any(|v| !v.is_finite()),
        x_mat.data.iter().any(|v| !v.is_finite()),
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(rt_err(
            "incompatible or non-finite x/y in least-squares QR fit",
        ));
    }
    if let Some(ws) = weights_opt
        && [ws.len() != n, ws.iter().any(|&w| !w.is_finite() || w < 0.0)]
            .into_iter()
            .any(|b| b)
    {
        return Err(rt_err("weights must be finite and non-negative"));
    }
    if let Some(offs) = offset_opt
        && [offs.len() != n, offs.iter().any(|v| !v.is_finite())]
            .into_iter()
            .any(|b| b)
    {
        return Err(rt_err("offset must be finite and match length(y)"));
    }

    let sqrt_w: Vec<f64> = (0..n)
        .map(|i| {
            weights_opt
                .and_then(|w| w.get(i))
                .copied()
                .unwrap_or(1.0)
                .sqrt()
        })
        .collect();
    let n_eff = weights_opt.map_or(n, |ws| ws.iter().filter(|&&w| w > 0.0).count());

    let mut work = DenseMatrix::zeros(n, p);
    for c in 0..p {
        for r in 0..n {
            let sw = sqrt_w.get(r).copied().unwrap_or(1.0);
            work.set(r, c, sw * x_mat.get(r, c));
        }
    }
    let mut wy: Vec<f64> = (0..n)
        .map(|i| {
            let yi = y_vec.get(i).copied().unwrap_or(0.0);
            let oi = offset_opt.and_then(|o| o.get(i)).copied().unwrap_or(0.0);
            let sw = sqrt_w.get(i).copied().unwrap_or(1.0);
            sw * (yi - oi)
        })
        .collect();

    let orig_norms: Vec<f64> = (0..p)
        .map(|c| {
            (0..n)
                .map(|r| {
                    let v = work.get(r, c);
                    v * v
                })
                .sum::<f64>()
                .sqrt()
        })
        .collect();

    // `dqrdc2` order-preserving cyclic column shift for rank-deficient columns!
    let mut piv0: Vec<usize> = (0..p).collect();
    let mut qraux = vec![0.0_f64; p];
    let mut active_end = p;
    let mut k = 0_usize;
    let mut q_full = DenseMatrix::identity(n);

    while k < active_end && k < n {
        let mut col_norm_sq = 0.0_f64;
        for r in k..n {
            let v = work.get(r, k);
            col_norm_sq = v.mul_add(v, col_norm_sq);
        }
        let col_norm = col_norm_sq.sqrt();
        let orig_idx = piv0.get(k).copied().unwrap_or(k);
        let orig_n = orig_norms.get(orig_idx).copied().unwrap_or(0.0);
        if orig_n == 0.0 || col_norm <= tol * orig_n {
            // Cyclically shift column `k` to `active_end - 1` preserving formula order!
            for shift in k..active_end.saturating_sub(1) {
                piv0.swap(shift, shift.saturating_add(1));
                for r in 0..n {
                    let tmp = work.get(r, shift);
                    work.set(r, shift, work.get(r, shift.saturating_add(1)));
                    work.set(r, shift.saturating_add(1), tmp);
                }
            }
            active_end = active_end.saturating_sub(1);
            continue;
        }
        let xkk = work.get(k, k);
        let alpha = if xkk >= 0.0 { -col_norm } else { col_norm };
        let v0 = xkk - alpha;
        let mut v_vec = vec![0.0_f64; n.saturating_sub(k)];
        let _ = v_vec.first_mut().map(|s| *s = v0);
        for r in k.saturating_add(1)..n {
            let _ = v_vec
                .get_mut(r.saturating_sub(k))
                .map(|s| *s = work.get(r, k));
        }
        let v_sq: f64 = v_vec.iter().map(|&v| v * v).sum();
        let tau = 2.0 / v_sq;
        work.set(k, k, alpha);
        for r in k.saturating_add(1)..n {
            let scaled =
                v_vec.get(r.saturating_sub(k)).copied().unwrap_or(0.0) / col_norm.max(1e-300);
            work.set(r, k, scaled);
        }
        let _ = qraux
            .get_mut(k)
            .map(|s| *s = 1.0 + xkk.abs() / col_norm.max(1e-300));

        // Apply reflector `I - tau v v^T` to remaining columns `k+1..p`, `wy`, and `q_full`!
        apply_householder_cols(&mut work, &mut wy, &mut q_full, k, &v_vec, tau);
        k = k.saturating_add(1);
    }

    let rank = k;
    let r11_inv = invert_upper_tri(&work, rank);
    let mut beta_piv = vec![0.0_f64; rank];
    for i in 0..rank {
        let mut acc = 0.0_f64;
        for j in i..rank {
            acc = r11_inv
                .get(i, j)
                .mul_add(wy.get(j).copied().unwrap_or(0.0), acc);
        }
        let _ = beta_piv.get_mut(i).map(|s| *s = acc);
    }

    let mut coefficients = vec![RDouble::NA; p];
    for (pos, &orig_col) in piv0.iter().take(rank).enumerate() {
        let b = beta_piv.get(pos).copied().unwrap_or(0.0);
        let _ = coefficients
            .get_mut(orig_col)
            .map(|s| *s = RDouble::from_f64(b));
    }

    let mut fitted = Vec::with_capacity(n);
    let mut residuals = Vec::with_capacity(n);
    for r in 0..n {
        let mut eta = offset_opt.and_then(|o| o.get(r)).copied().unwrap_or(0.0);
        for (pos, &orig_col) in piv0.iter().take(rank).enumerate() {
            let b = beta_piv.get(pos).copied().unwrap_or(0.0);
            eta = x_mat.get(r, orig_col).mul_add(b, eta);
        }
        let yi = y_vec.get(r).copied().unwrap_or(0.0);
        let res = yi - eta;
        fitted.push(eta);
        residuals.push(res);
    }

    let mut cov_unscaled = DenseMatrix::zeros(rank, rank);
    for i in 0..rank {
        for j in i..rank {
            let mut acc = 0.0_f64;
            for m in i.max(j)..rank {
                acc = r11_inv.get(i, m).mul_add(r11_inv.get(j, m), acc);
            }
            cov_unscaled.set(i, j, acc);
            cov_unscaled.set(j, i, acc);
        }
    }

    let mut hat = vec![0.0_f64; n];
    for r in 0..n {
        let wi = weights_opt.and_then(|w| w.get(r)).copied().unwrap_or(1.0);
        if wi > 0.0 {
            let h_i: f64 = (0..rank)
                .map(|c| {
                    let qrc = q_full.get(r, c);
                    qrc * qrc
                })
                .sum();
            let _ = hat.get_mut(r).map(|s| *s = h_i.clamp(0.0, 1.0));
        }
    }

    let pivot_1based = piv0.into_iter().map(|c| c.saturating_add(1)).collect();
    Ok(PivotedQrLsResult {
        rank,
        pivot_1based,
        coefficients,
        fitted,
        residuals,
        effects: wy,
        qr_packed: work,
        qraux,
        r11_inv,
        cov_unscaled,
        hat,
        df_residual: n_eff.saturating_sub(rank),
    })
}

/// Applies Householder reflector $H = I - \tau v v^T$ starting at row `k` to trailing columns of
/// `work`, right-hand side `wy`, and accumulated orthogonal factor `q_full`.
///
/// # Arguments
/// * `work` - Working `n x p` QR matrix.
/// * `wy` - Working `Q^T y` vector.
/// * `q_full` - Accumulated `n x n` orthogonal matrix `Q`.
/// * `k` - Active pivot step index.
/// * `v_vec` - Householder vector of length `n - k`.
/// * `tau` - Scalar reflector weight `2 / ||v||^2`.
fn apply_householder_cols(
    work: &mut DenseMatrix,
    wy: &mut [f64],
    q_full: &mut DenseMatrix,
    k: usize,
    v_vec: &[f64],
    tau: f64,
) {
    let n = work.rows;
    let p = work.cols;
    for col in k.saturating_add(1)..p {
        let mut dot = 0.0_f64;
        for (off, &vi) in v_vec.iter().enumerate() {
            dot = vi.mul_add(work.get(k.saturating_add(off), col), dot);
        }
        let scale = tau * dot;
        for (off, &vi) in v_vec.iter().enumerate() {
            let r = k.saturating_add(off);
            work.set(r, col, (-scale).mul_add(vi, work.get(r, col)));
        }
    }
    let mut dot_y = 0.0_f64;
    for (off, &vi) in v_vec.iter().enumerate() {
        let y_r = wy.get(k.saturating_add(off)).copied().unwrap_or(0.0);
        dot_y = vi.mul_add(y_r, dot_y);
    }
    let scale_y = tau * dot_y;
    for (off, &vi) in v_vec.iter().enumerate() {
        let r = k.saturating_add(off);
        let cur = wy.get(r).copied().unwrap_or(0.0);
        let _ = wy.get_mut(r).map(|s| *s = (-scale_y).mul_add(vi, cur));
    }
    // Right-multiply `q_full[:, k..n] <- q_full[:, k..n] * (I - tau v v^T)`.
    for row in 0..n {
        let mut dot_q = 0.0_f64;
        for (off, &vi) in v_vec.iter().enumerate() {
            dot_q = q_full.get(row, k.saturating_add(off)).mul_add(vi, dot_q);
        }
        let scale_q = tau * dot_q;
        for (off, &vi) in v_vec.iter().enumerate() {
            let col = k.saturating_add(off);
            q_full.set(row, col, (-scale_q).mul_add(vi, q_full.get(row, col)));
        }
    }
}

/// Computes the exact `rank x rank` upper-triangular inverse $R_{11}^{-1}$ of the leading block of `r_mat`.
///
/// # Arguments
/// * `r_mat` - Packed QR matrix containing upper-triangular $R_{11}$ in `0..rank, 0..rank`.
/// * `rank` - Active numerical rank.
///
/// # Returns
/// Upper-triangular `rank x rank` [`DenseMatrix`] $R_{11}^{-1}$.
#[must_use]
fn invert_upper_tri(r_mat: &DenseMatrix, rank: usize) -> DenseMatrix {
    let mut inv = DenseMatrix::zeros(rank, rank);
    for col in 0..rank {
        inv.set(col, col, 1.0 / r_mat.get(col, col));
        for rev in 1..=col {
            let row = col.saturating_sub(rev);
            let mut sum = 0.0_f64;
            for m in row.saturating_add(1)..=col {
                sum = r_mat.get(row, m).mul_add(inv.get(m, col), sum);
            }
            inv.set(row, col, -sum / r_mat.get(row, row));
        }
    }
    inv
}

/// Assembles the S3 `"qr"` component list attached to `"lm"` and `"glm"` objects.
///
/// # Arguments
/// * `qr_res` - [`PivotedQrLsResult`].
/// * `tol` - QR tolerance.
///
/// # Returns
/// S3 `"qr"` named `list` [`RVal`].
#[must_use]
fn build_qr_list_rval(qr_res: &PivotedQrLsResult, tol: f64) -> RVal {
    let piv_ints = qr_res
        .pivot_1based
        .iter()
        .map(|&p| RInteger::from_raw_abi(i32::try_from(p).unwrap_or(1)))
        .collect();
    RVal::List(Rc::new(ListBox {
        elems: vec![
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
        ],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![
                Some("qr".to_owned()),
                Some("rank".to_owned()),
                Some("qraux".to_owned()),
                Some("pivot".to_owned()),
                Some("tol".to_owned()),
                Some("cov.unscaled".to_owned()),
                Some("r11.inv".to_owned()),
                Some("hat".to_owned()),
            ]),
            class: Some(vec!["qr".to_owned()]),
            ..RAttrs::default()
        },
    }))
}

// ============================================================================
// Section 3: Generalized Linear Models (`glm`, `glm.fit`, & 7 Family Specs)
// ============================================================================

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
            Self::Cloglog => {
                let m = mu.clamp(1e-15, 1.0 - 1e-15);
                (-(-m).ln_1p()).ln()
            }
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
            Self::Logit => {
                let e = eta.clamp(-35.0, 35.0);
                1.0 / (1.0 + (-e).exp())
            }
            Self::Probit => pnorm(eta, 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
                .clamp(f64::EPSILON, 1.0 - f64::EPSILON),
            Self::Cloglog => {
                let e = eta.clamp(-35.0, 10.0);
                (-(-e.exp()).exp_m1()).clamp(f64::EPSILON, 1.0 - f64::EPSILON)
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
                let phi = (-0.5 * eta * eta).exp() / (2.0 * core::f64::consts::PI).sqrt();
                phi.max(f64::EPSILON)
            }
            Self::Cloglog => {
                let e = eta.clamp(-35.0, 10.0);
                let ex = e.exp();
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
    /// Quasi-likelihood with custom variance power (`constant`, `mu`, `mu(1-mu)`, `mu^2`).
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

    /// Initializes starting mean `mu_0` from `(yi, wi)` before IRLS iteration 1.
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
                let y_term = if yi > 0.0 { yi * (yi / m).ln() } else { 0.0 };
                2.0 * (y_term - (yi - m))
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
                let y_pos = yi.max(1e-15);
                2.0 * (-(y_pos / m).ln() + (yi - m) / m)
            }
        };
        (wi * unit).max(0.0)
    }

    /// Computes R's `family$aic(y, n, mu, wt, dev)` (`NA` for `quasi*` families).
    ///
    /// # Arguments
    /// * `y` - Response slice.
    /// * `mu` - Fitted mean slice.
    /// * `wt` - Prior weights slice (`binomial` total trials per row!).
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
                    let k_succ = (ni * yi).round();
                    let lcomb = lgamma_fn(ni + 1.0)
                        - lgamma_fn(k_succ + 1.0)
                        - lgamma_fn((ni - k_succ).max(0.0) + 1.0);
                    ll += lcomb + k_succ.mul_add(m.ln(), (ni - k_succ) * (1.0 - m).ln());
                }
                RDouble::from_f64(2.0_f64.mul_add(p_f, -2.0 * ll))
            }
            Self::Gamma => {
                let n_sum: f64 = wt.iter().copied().sum();
                let disp = (dev / n_sum.max(1.0)).max(1e-12);
                let inv_d = 1.0 / disp;
                let mut ll = 0.0_f64;
                for ((&yi, &mi), &wi) in y.iter().zip(mu.iter()).zip(wt.iter()) {
                    if wi > 0.0 {
                        let a = wi * inv_d;
                        let y_pos = yi.max(1e-15);
                        let m_pos = mi.max(1e-15);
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

/// Constructs an S3 `"family"` object [`RVal`] from `(GlmFamilyKind, GlmLinkKind)`.
///
/// # Arguments
/// * `fam` - [`GlmFamilyKind`].
/// * `link` - [`GlmLinkKind`].
/// * `var_name` - Variance label stored for `"quasi"`.
///
/// # Returns
/// S3 `"family"` `list` [`RVal`].
#[must_use]
fn build_family_rval(fam: GlmFamilyKind, link: GlmLinkKind, var_name: &str) -> RVal {
    let q_code = match fam {
        GlmFamilyKind::Quasi(c) => i32::from(c),
        GlmFamilyKind::Gaussian
        | GlmFamilyKind::Binomial
        | GlmFamilyKind::Poisson
        | GlmFamilyKind::Gamma
        | GlmFamilyKind::QuasiBinomial
        | GlmFamilyKind::QuasiPoisson => -1,
    };
    RVal::List(Rc::new(ListBox {
        elems: vec![
            RVal::scalar_str(fam.as_r_str()),
            RVal::scalar_str(link.as_r_str()),
            RVal::scalar_str(var_name),
            RVal::scalar_int(RInteger::from_raw_abi(q_code)),
        ],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![
                Some("family".to_owned()),
                Some("link".to_owned()),
                Some("variance".to_owned()),
                Some(".quasi_code".to_owned()),
            ]),
            class: Some(vec!["family".to_owned()]),
            ..RAttrs::default()
        },
    }))
}

/// Resolves a `family` argument (function, character name, or `"family"` list) into `(GlmFamilyKind, GlmLinkKind, RVal)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `fam_arg` - Optional `family` [`RVal`] (`gaussian()` by default).
/// * `env_id` - Caller environment id.
///
/// # Returns
/// `(GlmFamilyKind, GlmLinkKind, family_rval)`.
///
/// # Errors
/// Propagates unrecognized family or link errors.
fn resolve_glm_family(
    vm: &mut Vm,
    fam_arg: Option<&RVal>,
    env_id: u32,
) -> FlowResult<(GlmFamilyKind, GlmLinkKind, RVal)> {
    let fam_val = match fam_arg {
        None | Some(RVal::Null | RVal::MissingArg) => {
            build_family_rval(GlmFamilyKind::Gaussian, GlmLinkKind::Identity, "constant")
        }
        Some(RVal::Closure(_) | RVal::Builtin(_)) => {
            vm.invoke_evaluated_callable(
                fam_arg.cloned().unwrap_or(RVal::Null),
                Vec::new(),
                env_id,
            )?
            .value
        }
        Some(v) if as_chr_slice(v).is_some() => {
            let fname = as_chr_slice(v)
                .and_then(|s| s.first())
                .cloned()
                .flatten()
                .unwrap_or_else(|| "gaussian".to_owned());
            let callee = vm.lookup_var(env_id, &fname, true)?;
            vm.invoke_evaluated_callable(callee, Vec::new(), env_id)?
                .value
        }
        Some(v) => v.clone(),
    };
    let f_str = lookup_named_list_elem(Some(&fam_val), "family")
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .ok_or_else(|| rt_err("'family' argument is not a valid GLM family object"))?;
    let l_str = lookup_named_list_elem(Some(&fam_val), "link")
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_else(|| "identity".to_owned());
    let mut warns = Vec::new();
    let q_code = lookup_named_list_elem(Some(&fam_val), ".quasi_code")
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().copied())
        .and_then(RInteger::to_finite_i32)
        .unwrap_or(0);
    let fam_kind = match f_str.as_str() {
        "gaussian" => GlmFamilyKind::Gaussian,
        "binomial" => GlmFamilyKind::Binomial,
        "poisson" => GlmFamilyKind::Poisson,
        "Gamma" => GlmFamilyKind::Gamma,
        "quasi" => GlmFamilyKind::Quasi(u8::try_from(q_code.max(0)).unwrap_or(0)),
        "quasibinomial" => GlmFamilyKind::QuasiBinomial,
        "quasipoisson" => GlmFamilyKind::QuasiPoisson,
        other => return Err(rt_err(format!("unknown GLM family '{other}'")).into()),
    };
    let link_kind = GlmLinkKind::from_r_str(&l_str)?;
    Ok((fam_kind, link_kind, fam_val))
}

// ============================================================================
// Section 4: `Vm` Entry Points for Formula, `lm`, `glm`, & Model S3 Methods
// ============================================================================

impl Vm {
    /// Dispatches Phase 5.5 formula, linear-model (`lm`), GLM (`glm`), and model-diagnostic builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates formula, rank, IRLS convergence, or coercion errors.
    pub fn eval_stats_model_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let out = match name {
            "as.formula" | "formula" | "terms" | "terms.formula" | "delete.response"
            | "na.omit" | "na.fail" | "na.pass" | "model.frame" | "model.response"
            | "model.offset" | "model.weights" | "model.matrix" | "contr.treatment"
            | "contr.sum" | "contr.helmert" | "contr.poly" | "contrasts" | "contrasts<-" => {
                self.eval_formula_design_builtin(name, &args, env_id, &mut warns)?
            }
            "lm" | "lm.fit" | "lm.wfit" | "summary.lm" | "print.lm" | "print.summary.lm"
            | "predict.lm" => self.eval_lm_builtin(name, &args, env_id, &mut warns)?,
            "gaussian" | "binomial" | "poisson" | "Gamma" | "quasi" | "quasibinomial"
            | "quasipoisson" | "glm.control" | "glm" | "glm.fit" | "summary.glm" | "print.glm"
            | "print.summary.glm" | "predict.glm" | "residuals.glm" | "vcov.glm" => {
                self.eval_glm_builtin(name, &args, env_id, &mut warns)?
            }
            _ => self.eval_model_s3_generic_builtin(name, args, env_id, &mut warns)?,
        };
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }

    /// Evaluates formula, `na.*`, `model.frame`, `model.matrix`, and factor `contr.*` builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates formula parsing, `na.fail`, or contrast validation errors.
    #[allow(clippy::too_many_lines)]
    fn eval_formula_design_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        match name {
            "as.formula" | "formula" => {
                let obj = req_arg(args, if name == "as.formula" { "object" } else { "x" }, 0)?;
                let target_env = match arg_opt(args, "env", 1) {
                    Some(RVal::Env(eid)) => *eid,
                    _ => env_id,
                };
                Ok(EvalOutput::vis(coerce_to_formula(obj, target_env)?))
            }
            "terms" | "terms.formula" => {
                let x = req_arg(args, "x", 0)?;
                if name == "terms"
                    && let Some(t_attr) = x.attrs().and_then(|a| a.custom.get("terms"))
                {
                    return Ok(EvalOutput::vis(t_attr.clone()));
                }
                let f_val = coerce_to_formula(x, env_id)?;
                let data_cols = extract_data_col_names(arg_opt(args, "data", 1));
                let spec = TermsSpec::parse_formula(&f_val, &data_cols, env_id)?;
                Ok(EvalOutput::vis(spec.to_terms_rval(&f_val)))
            }
            "delete.response" => {
                let t_obj = req_arg(args, "termobj", 0)?;
                let one_sided = coerce_to_one_sided_formula(t_obj, env_id)?;
                let spec = TermsSpec::parse_formula(&one_sided, &[], env_id)?;
                Ok(EvalOutput::vis(spec.to_terms_rval(&one_sided)))
            }
            "na.omit" | "na.fail" | "na.pass" => {
                let obj = req_arg(args, "object", 0)?;
                Ok(EvalOutput::vis(apply_na_action(self, obj, name)?))
            }
            "model.frame" => Ok(EvalOutput::vis(self.build_model_frame_rval(args, env_id)?)),
            "model.response" => {
                let data = req_arg(args, "data", 0)?;
                let lb = as_data_frame_list(data)
                    .ok_or_else(|| rt_err("'data' must be a model.frame"))?;
                let has_resp = data
                    .attrs()
                    .and_then(|a| a.custom.get("terms"))
                    .and_then(RVal::attrs)
                    .and_then(|a| a.custom.get("response"))
                    .and_then(|v| to_int_vec(v, &mut Vec::new()).ok())
                    .and_then(|v| v.first().copied())
                    .and_then(RInteger::to_finite_i32)
                    .unwrap_or(1)
                    > 0;
                if !has_resp || lb.elems.is_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                Ok(EvalOutput::vis(
                    lb.elems.first().cloned().unwrap_or(RVal::Null),
                ))
            }
            "model.weights" => {
                let x = arg_opt(args, "x", 0).unwrap_or(&RVal::Null);
                let out = lookup_named_list_elem(Some(x), "(weights)")
                    .cloned()
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(out))
            }
            "model.offset" => {
                let x = arg_opt(args, "x", 0).unwrap_or(&RVal::Null);
                let out = lookup_named_list_elem(Some(x), "(offset)")
                    .cloned()
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(out))
            }
            "contr.treatment" => {
                let n_val = req_arg(args, "n", 0)?;
                let levels = parse_contrast_levels(n_val, warns)?;
                let base_f = opt_dbl_arg(args, "base", 1, 1.0, warns)?
                    .first()
                    .copied()
                    .map_or(1.0, RDouble::to_f64);
                let base_1 = format!("{base_f:.0}").parse::<usize>().unwrap_or(0);
                let contr = opt_bool_arg(self, args, "contrasts", 2, true)?;
                let (k, nc, mat, clbls) = build_contr_treatment(&levels, base_1, contr)?;
                Ok(EvalOutput::vis(contrast_matrix_rval(
                    k, nc, mat, &levels, clbls,
                )))
            }
            "contr.sum" | "contr.helmert" => {
                let n_val = req_arg(args, "n", 0)?;
                let levels = parse_contrast_levels(n_val, warns)?;
                let contr = opt_bool_arg(self, args, "contrasts", 1, true)?;
                let (k, nc, mat, clbls) = if name == "contr.sum" {
                    build_contr_sum(&levels, contr)?
                } else {
                    build_contr_helmert(&levels, contr)?
                };
                Ok(EvalOutput::vis(contrast_matrix_rval(
                    k, nc, mat, &levels, clbls,
                )))
            }
            "contr.poly" => {
                let n_val = req_arg(args, "n", 0)?;
                let levels = parse_contrast_levels(n_val, warns)?;
                let scores: Vec<f64> = if let Some(sv) = arg_opt(args, "scores", 1)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                {
                    to_dbl_vec(sv, warns)?
                        .into_iter()
                        .map(RDouble::to_f64)
                        .collect()
                } else {
                    (1..=levels.len()).map(usize_f64).collect()
                };
                let contr = opt_bool_arg(self, args, "contrasts", 2, true)?;
                let (k, nc, mat, clbls) = build_contr_poly(&levels, &scores, contr)?;
                Ok(EvalOutput::vis(contrast_matrix_rval(
                    k, nc, mat, &levels, clbls,
                )))
            }
            "contrasts" => {
                let x = req_arg(args, "x", 0)?;
                let contr = opt_bool_arg(self, args, "contrasts", 1, true)?;
                if let Some(existing) = x.attrs().and_then(|a| a.custom.get("contrasts"))
                    && contr
                {
                    return Ok(EvalOutput::vis(existing.clone()));
                }
                let fp = extract_factor_parts(x)
                    .ok_or_else(|| rt_err("contrasts apply only to factors"))?;
                let (k, nc, mat, clbls) = if fp.is_ordered && contr && fp.levels.len() >= 2 {
                    build_default_contr_poly(&fp.levels)
                } else {
                    build_contr_treatment(&fp.levels, 1, contr)?
                };
                Ok(EvalOutput::vis(contrast_matrix_rval(
                    k, nc, mat, &fp.levels, clbls,
                )))
            }
            "contrasts<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                let fp = extract_factor_parts(&target)
                    .ok_or_else(|| rt_err("contrasts apply only to factors"))?;
                let (k, nc, mat, clbls) = resolve_factor_contrast_spec(&fp.levels, &rhs)?;
                let cval = contrast_matrix_rval(k, nc, mat, &fp.levels, clbls);
                let mut dummy = 0_u64;
                let _ = target
                    .attrs_mut(&mut dummy)
                    .map(|a| a.custom.insert("contrasts".to_owned(), cval));
                Ok(EvalOutput::invis(target))
            }
            _ => {
                // "model.matrix"
                let obj = req_arg(args, "object", 0)?;
                if let RVal::List(lb) = obj
                    && lb
                        .attrs
                        .class
                        .as_ref()
                        .is_some_and(|c| c.iter().any(|s| s == "lm" || s == "glm"))
                {
                    if let Some(xm) = lookup_named_list_elem(Some(obj), "x") {
                        return Ok(EvalOutput::vis(xm.clone()));
                    }
                    if let Some(mf) = lookup_named_list_elem(Some(obj), "model") {
                        let one_sided = coerce_to_one_sided_formula(mf, env_id)?;
                        let data_cols = extract_data_col_names(Some(mf));
                        let spec = TermsSpec::parse_formula(&one_sided, &data_cols, env_id)?;
                        return Ok(EvalOutput::vis(Self::package_design_matrix_rval(
                            &spec, mf, None,
                        )?));
                    }
                }
                let one_sided = coerce_to_one_sided_formula(obj, env_id)?;
                let data_opt = arg_opt(args, "data", 1);
                let contr_arg = arg_opt(args, "contrasts.arg", 2)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
                let mut mf_args = vec![(Some("formula".to_owned()), one_sided)];
                if let Some(dv) = data_opt {
                    mf_args.push((Some("data".to_owned()), dv.clone()));
                }
                let (mf, spec) = self.build_model_frame_and_spec(&mf_args, env_id)?;
                Ok(EvalOutput::vis(Self::package_design_matrix_rval(
                    &spec, &mf, contr_arg,
                )?))
            }
        }
    }

    /// Evaluates `model.frame(formula, data = NULL, subset = NULL, na.action = na.omit, weights = NULL, offset = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Constructed `model.frame` `data.frame` [`RVal`] with `"terms"` attribute.
    ///
    /// # Errors
    /// Propagates formula evaluation, length mismatch, or `na.fail` errors.
    pub(crate) fn build_model_frame_rval(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<RVal> {
        Ok(self.build_model_frame_and_spec(args, env_id)?.0)
    }

    /// Evaluates `model.frame` and returns both `(clean_df, parsed_terms_spec)` without re-parsing.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// `(model_frame_rval, terms_spec)`.
    ///
    /// # Errors
    /// Propagates formula evaluation, length mismatch, or `na.fail` errors.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn build_model_frame_and_spec(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<(RVal, TermsSpec)> {
        let f_arg = req_arg(args, "formula", 0)?;
        if is_data_frame(f_arg)
            && f_arg
                .attrs()
                .is_some_and(|a| a.custom.contains_key("terms"))
        {
            let f_val = coerce_to_formula(f_arg, env_id)?;
            let data_cols = extract_data_col_names(Some(f_arg));
            let spec = TermsSpec::parse_formula(&f_val, &data_cols, env_id)?;
            return Ok((f_arg.clone(), spec));
        }
        let f_val = coerce_to_formula(f_arg, env_id)?;
        let data_opt =
            arg_opt(args, "data", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let data_cols = extract_data_col_names(data_opt);
        let spec = TermsSpec::parse_formula(&f_val, &data_cols, env_id)?;
        let eval_env = data_opt.map_or(spec.formula_env, |dv| {
            self.populate_data_mask_env(dv, spec.formula_env)
        });

        let mut cols: Vec<RVal> = Vec::new();
        let mut col_names: Vec<String> = Vec::new();
        if let (Some(re), Some(rl)) = (&spec.response_expr, &spec.response_label) {
            cols.push(self.eval_expr(re, eval_env)?.value);
            col_names.push(rl.clone());
        }
        for (ve, vl) in spec.rhs_var_exprs.iter().zip(spec.rhs_var_labels.iter()) {
            if !col_names.contains(vl) {
                cols.push(self.eval_expr(ve, eval_env)?.value);
                col_names.push(vl.clone());
            }
        }
        let n_obs = cols.first().map_or_else(
            || data_opt.and_then(data_frame_dims).map_or(0, |(r, _)| r),
            column_obs_len,
        );
        for c in &cols {
            if column_obs_len(c) != n_obs {
                return Err(rt_err("variable lengths differ in model.frame").into());
            }
        }

        // Accumulate formula `offset(...)` terms + explicit `offset = ...` argument!
        let mut total_offset = vec![0.0_f64; n_obs];
        let mut has_offset = false;
        let mut warns = Vec::new();
        let null_placeholder = RVal::Null;
        for &ovi in &spec.offset_vars {
            has_offset = true;
            let olbl = spec.rhs_var_labels.get(ovi).map_or("", String::as_str);
            let pos = col_names.iter().position(|n| n == olbl).unwrap_or(0);
            let ov = cols.get(pos).unwrap_or(&null_placeholder);
            let od = to_dbl_vec(ov, &mut warns)?;
            for (slot, d) in total_offset.iter_mut().zip(od) {
                *slot += d.to_f64();
            }
        }
        if let Some(off_arg) = arg_opt(args, "offset", usize::MAX)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            has_offset = true;
            let od = to_dbl_vec(off_arg, &mut warns)?;
            if od.len() != n_obs {
                return Err(rt_err("number of offsets must equal number of observations").into());
            }
            for (slot, d) in total_offset.iter_mut().zip(od) {
                *slot += d.to_f64();
            }
        }
        if has_offset {
            cols.push(RVal::dbl_vec(
                total_offset.into_iter().map(RDouble::from_f64).collect(),
            ));
            col_names.push("(offset)".to_owned());
        }
        if let Some(w_arg) = arg_opt(args, "weights", usize::MAX)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            let wd = to_dbl_vec(w_arg, &mut warns)?;
            if wd.len() != n_obs {
                return Err(rt_err("number of weights must equal number of observations").into());
            }
            cols.push(RVal::dbl_vec(wd));
            col_names.push("(weights)".to_owned());
        }
        self.flush_warnings(warns, env_id)?;

        let rn = RowNamesStorage::CompactAuto(RowCount::new(n_obs));
        let mut df = build_data_frame_rval(cols, col_names, &rn, None);
        if let Some(sub_arg) =
            arg_opt(args, "subset", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            df = crate::dataframe::subset_single_data_frame(
                self,
                &[
                    (None, df),
                    (None, sub_arg.clone()),
                    (None, RVal::MissingArg),
                    (Some("drop".to_owned()), RVal::scalar_bool(false)),
                ],
            )?;
        }

        let na_mode = match arg_opt(args, "na.action", 3) {
            Some(RVal::Builtin(b)) if matches!(b.as_str(), "na.omit" | "na.fail" | "na.pass") => {
                b.as_str()
            }
            Some(v) if as_chr_slice(v).is_some() => {
                let s = as_chr_slice(v)
                    .and_then(|c| c.first())
                    .cloned()
                    .flatten()
                    .unwrap_or_default();
                match s.as_str() {
                    "na.fail" => "na.fail",
                    "na.pass" => "na.pass",
                    _ => "na.omit",
                }
            }
            _ => "na.omit",
        };
        let mut clean_df = apply_na_action(self, &df, na_mode)?;
        let terms_rval = spec.to_terms_rval(&f_val);
        let mut dummy = 0_u64;
        let _ = clean_df
            .attrs_mut(&mut dummy)
            .map(|a| a.custom.insert("terms".to_owned(), terms_rval));
        Ok((clean_df, spec))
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
    fn wrap_design_matrix_rval(mat: &DenseMatrix, col_names: &[String], assign: &[i32]) -> RVal {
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
    fn package_design_matrix_rval(
        spec: &TermsSpec,
        mf: &RVal,
        contr_arg: Option<&RVal>,
    ) -> RookResult<RVal> {
        let (mat, col_names, assign) = build_design_matrix_from_frame(spec, mf, contr_arg)?;
        Ok(Self::wrap_design_matrix_rval(&mat, &col_names, &assign))
    }
}

/// Extracts column names from an optional `data.frame` or named `list`.
///
/// # Arguments
/// * `data_opt` - Optional `data` [`RVal`].
///
/// # Returns
/// Vector of non-empty column names.
#[must_use]
fn extract_data_col_names(data_opt: Option<&RVal>) -> Vec<String> {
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

// ============================================================================
// Section 5: `lm`, `glm`, Diagnostics, & S3 Model Methods on `Vm`
// ============================================================================

/// Extracts a double slice from a named field of a model `list` [`RVal`].
///
/// # Arguments
/// * `model` - Fitted `"lm"` or `"glm"` list [`RVal`].
/// * `key` - Component name (`"residuals"`, `"fitted.values"`, `"weights"`, etc.).
///
/// # Returns
/// `Vec<f64>` (`empty` if missing).
#[must_use]
fn model_f64_field(model: &RVal, key: &str) -> Vec<f64> {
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
fn model_usize_field(model: &RVal, key: &str) -> usize {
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
fn known_summary_dense(sum: &RVal, key: &str) -> DenseMatrix {
    lookup_named_list_elem(Some(sum), key)
        .and_then(|v| rval_to_dense(v, &mut Vec::new()).ok())
        .unwrap_or(DenseMatrix {
            rows: 0,
            cols: 0,
            data: Vec::new(),
        })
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
fn inherits_s3(val: &RVal, cls: &str) -> bool {
    val.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|v| v.iter().any(|c| c == cls))
}

/// Extracts `(y_prop, effective_weights)` for `binomial` / `quasibinomial` responses (supporting
/// 2-column `cbind(succ, fail)` matrix, logical/factor `0/1`, and numeric proportions).
///
/// # Arguments
/// * `y_val` - Raw response [`RVal`].
/// * `prior_w` - Optional user-supplied prior weights of length `n`.
/// * `n` - Row count.
///
/// # Returns
/// `(y_proportions, effective_weights)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if response values lie outside `[0, 1]` or counts `< 0`.
fn prepare_binomial_response(
    y_val: &RVal,
    prior_w: Option<&[f64]>,
    n: usize,
) -> RookResult<(Vec<f64>, Vec<f64>)> {
    let mut warns = Vec::new();
    if let Some(dims) = y_val.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
        && dims.get(1).copied().unwrap_or(0) == 2
    {
        let dbls = to_dbl_vec(y_val, &mut warns)?;
        let mut yp = Vec::with_capacity(n);
        let mut wt = Vec::with_capacity(n);
        for i in 0..n {
            let succ = dbls.get(i).copied().map_or(0.0, RDouble::to_f64);
            let fail = dbls
                .get(n.saturating_add(i))
                .copied()
                .map_or(0.0, RDouble::to_f64);
            if [succ < 0.0, fail < 0.0].into_iter().any(|b| b) {
                return Err(rt_err("negative counts not allowed for binomial family"));
            }
            let tot = succ + fail;
            let pw = prior_w.and_then(|w| w.get(i)).copied().unwrap_or(1.0);
            yp.push(if tot > 0.0 { succ / tot } else { 0.0 });
            wt.push(pw * tot);
        }
        return Ok((yp, wt));
    }
    let yp: Vec<f64> = if let Some(fp) = extract_factor_parts(y_val) {
        fp.codes
            .into_iter()
            .take(n)
            .map(|c| {
                if c.to_finite_i32().unwrap_or(1) > 1 {
                    1.0
                } else {
                    0.0
                }
            })
            .collect()
    } else if y_val.typeof_str() == "logical" {
        to_lgl_vec(y_val)
            .unwrap_or_default()
            .into_iter()
            .take(n)
            .map(|l| if l == RLogical::True { 1.0 } else { 0.0 })
            .collect()
    } else {
        let ys: Vec<f64> = to_dbl_vec(y_val, &mut warns)?
            .into_iter()
            .take(n)
            .map(RDouble::to_f64)
            .collect();
        if ys.iter().any(|&v| !(0.0..=1.0).contains(&v)) {
            return Err(rt_err("y values must be 0 <= y <= 1 for binomial family"));
        }
        ys
    };
    let wt: Vec<f64> = (0..n)
        .map(|i| prior_w.and_then(|w| w.get(i)).copied().unwrap_or(1.0))
        .collect();
    Ok((yp, wt))
}

/// Converged Iteratively Reweighted Least Squares (`IRLS`) state produced by [`run_glm_irls`].
struct GlmIrlsFit {
    /// Final working-response pivoted weighted QR decomposition.
    qr: PivotedQrLsResult,
    /// Converged linear predictor $\eta = X \hat{\beta} + \text{offset}$.
    eta: Vec<f64>,
    /// Converged fitted mean $\mu = g^{-1}(\eta)$.
    mu: Vec<f64>,
    /// Final working IRLS weights.
    irls_w: Vec<f64>,
    /// Residual deviance.
    dev: f64,
    /// Null model deviance.
    null_dev: f64,
    /// Null model degrees of freedom.
    df_null: usize,
    /// Executed IRLS iteration count.
    iters: usize,
    /// Whether relative deviance change satisfied `epsilon`.
    converged: bool,
}

/// Runs Iteratively Reweighted Least Squares (`IRLS`) for `glm.fit`.
///
/// # Arguments
/// * `x_mat` - `n x p` design [`DenseMatrix`].
/// * `y` - Length-`n` response vector.
/// * `prior_wt` - Length-`n` prior weights.
/// * `offset` - Length-`n` offset vector.
/// * `fam` - [`GlmFamilyKind`].
/// * `link` - [`GlmLinkKind`].
/// * `ctrl` - `(epsilon, maxit)` convergence settings.
///
/// # Returns
/// [`GlmIrlsFit`].
///
/// # Errors
/// Propagates weighted QR domain errors.
fn run_glm_irls(
    x_mat: &DenseMatrix,
    y: &[f64],
    prior_wt: &[f64],
    offset: &[f64],
    fam: GlmFamilyKind,
    link: GlmLinkKind,
    ctrl: (f64, usize),
) -> RookResult<GlmIrlsFit> {
    let n = x_mat.rows;
    let (eps, maxit) = ctrl;
    let mut mu: Vec<f64> = y
        .iter()
        .zip(prior_wt.iter())
        .map(|(&yi, &wi)| fam.init_mu(yi, wi))
        .collect();
    let mut eta: Vec<f64> = mu.iter().map(|&m| link.linkfun(m)).collect();
    let mut dev_old = f64::INFINITY;
    let mut dev: f64;
    let mut irls_w = vec![1.0_f64; n];
    let mut work_z = vec![0.0_f64; n];
    let mut converged = false;
    let mut iters: usize;
    let total_iters = maxit.max(1);
    let mut iter = 1_usize;

    let qr_final = loop {
        iters = iter;
        for i in 0..n {
            let yi = y.get(i).copied().unwrap_or(0.0);
            let mi = mu.get(i).copied().unwrap_or(0.5);
            let ei = eta.get(i).copied().unwrap_or(0.0);
            let oi = offset.get(i).copied().unwrap_or(0.0);
            let pwi = prior_wt.get(i).copied().unwrap_or(1.0);
            let dmu = link.mu_eta(ei);
            let var_m = fam.variance(mi);
            let wi = if pwi <= 0.0 {
                0.0
            } else {
                (pwi * (dmu * dmu) / var_m).max(1e-15)
            };
            let zi = (ei - oi) + (yi - mi) / dmu;
            let _ = irls_w.get_mut(i).map(|s| *s = wi);
            let _ = work_z.get_mut(i).map(|s| *s = zi);
        }
        let qr = solve_pivoted_weighted_qr(x_mat, &work_z, Some(&irls_w), None, 1e-7)?;
        for i in 0..n {
            let fit_i = qr.fitted.get(i).copied().unwrap_or(0.0);
            let oi = offset.get(i).copied().unwrap_or(0.0);
            let ei = fit_i + oi;
            let mi = link.linkinv(ei);
            let _ = eta.get_mut(i).map(|s| *s = ei);
            let _ = mu.get_mut(i).map(|s| *s = mi);
        }
        dev = (0..n)
            .map(|i| {
                fam.dev_resids_sq(
                    y.get(i).copied().unwrap_or(0.0),
                    mu.get(i).copied().unwrap_or(0.0),
                    prior_wt.get(i).copied().unwrap_or(1.0),
                )
            })
            .sum();
        if (dev - dev_old).abs() / (0.1 + dev.abs()) < eps {
            converged = true;
            break qr;
        }
        if iter >= total_iters {
            break qr;
        }
        dev_old = dev;
        iter = iter.saturating_add(1);
    };

    let n_pos = prior_wt.iter().filter(|&&w| w > 0.0).count();
    let has_int_col = x_mat.cols > 0 && (0..n).all(|r| (x_mat.get(r, 0) - 1.0).abs() <= 1e-12);
    let w_sum: f64 = prior_wt.iter().copied().sum();
    let null_mu = if has_int_col && w_sum > 0.0 {
        let y_bar: f64 = y
            .iter()
            .zip(prior_wt.iter())
            .map(|(&yi, &wi)| wi * yi)
            .sum::<f64>()
            / w_sum;
        vec![y_bar; n]
    } else {
        offset.iter().map(|&oi| link.linkinv(oi)).collect()
    };
    let null_dev: f64 = (0..n)
        .map(|i| {
            fam.dev_resids_sq(
                y.get(i).copied().unwrap_or(0.0),
                null_mu.get(i).copied().unwrap_or(0.0),
                prior_wt.get(i).copied().unwrap_or(1.0),
            )
        })
        .sum();
    let df_null = n_pos.saturating_sub(usize::from(has_int_col));
    Ok(GlmIrlsFit {
        qr: qr_final,
        eta,
        mu,
        irls_w,
        dev,
        null_dev,
        df_null,
        iters,
        converged,
    })
}

impl Vm {
    /// Evaluates `lm`, `lm.fit`, `lm.wfit`, `summary.lm`, `print.lm`, `print.summary.lm`, and `predict.lm`.
    ///
    /// # Arguments
    /// * `name` - Linear model builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates rank, conformability, or formula errors.
    #[allow(clippy::too_many_lines)]
    fn eval_lm_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        match name {
            "lm.fit" | "lm.wfit" => {
                let x_raw = req_arg(args, "x", 0)?;
                let mut xt = extract_numeric_table(x_raw, warns)?;
                let raw_cnames = xt.colnames.take();
                let x_mat = xt.into_dense_matrix();
                let y_vec: Vec<f64> = req_dbl_arg(args, "y", 1, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let (w_opt, off_pos) = if name == "lm.wfit" {
                    let ws: Vec<f64> = req_dbl_arg(args, "w", 2, warns)?
                        .into_iter()
                        .map(RDouble::to_f64)
                        .collect();
                    (Some(ws), 3)
                } else {
                    (None, 2)
                };
                let off_opt: Option<Vec<f64>> = if let Some(ov) = arg_opt(args, "offset", off_pos)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                {
                    Some(
                        to_dbl_vec(ov, warns)?
                            .into_iter()
                            .map(RDouble::to_f64)
                            .collect(),
                    )
                } else {
                    None
                };
                let tol = opt_dbl_arg(args, "tol", usize::MAX, 1e-7, warns)?
                    .first()
                    .copied()
                    .map_or(1e-7, RDouble::to_f64);
                let qr = solve_pivoted_weighted_qr(
                    &x_mat,
                    &y_vec,
                    w_opt.as_deref(),
                    off_opt.as_deref(),
                    tol,
                )?;
                let col_names = raw_cnames
                    .unwrap_or_else(|| (1..=x_mat.cols).map(|i| Some(format!("x{i}"))).collect());
                Ok(EvalOutput::vis(Self::assemble_lm_rval(
                    &qr,
                    col_names,
                    &y_vec,
                    w_opt.as_deref(),
                    off_opt.as_deref(),
                    None,
                    None,
                    None,
                    None,
                )))
            }
            "lm" => {
                let f_arg = req_arg(args, "formula", 0)?;
                let f_val = coerce_to_formula(f_arg, env_id)?;
                let mut mf_args = vec![(Some("formula".to_owned()), f_val.clone())];
                if let Some(dv) = arg_opt(args, "data", 1) {
                    mf_args.push((Some("data".to_owned()), dv.clone()));
                }
                if let Some(sv) = arg_opt(args, "subset", 2) {
                    mf_args.push((Some("subset".to_owned()), sv.clone()));
                }
                if let Some(wv) = arg_opt(args, "weights", 3) {
                    mf_args.push((Some("weights".to_owned()), wv.clone()));
                }
                if let Some(nv) = arg_opt(args, "na.action", 4) {
                    mf_args.push((Some("na.action".to_owned()), nv.clone()));
                }
                if let Some(ov) = arg_opt(args, "offset", usize::MAX) {
                    mf_args.push((Some("offset".to_owned()), ov.clone()));
                }
                let (mf, spec) = self.build_model_frame_and_spec(&mf_args, env_id)?;
                if spec.response_expr.is_none() {
                    return Err(rt_err("'lm' requires a two-sided formula with a response").into());
                }
                let contr_arg = arg_opt(args, "contrasts", usize::MAX)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
                let (x_mat, col_names, assign) =
                    build_design_matrix_from_frame(&spec, &mf, contr_arg)?;
                let y_raw = as_data_frame_list(&mf)
                    .and_then(|lb| lb.elems.first())
                    .unwrap_or(&RVal::Null);
                let y_vec: Vec<f64> = to_dbl_vec(y_raw, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let w_opt = lookup_named_list_elem(Some(&mf), "(weights)")
                    .map(|_| model_f64_field(&mf, "(weights)"));
                let off_opt = lookup_named_list_elem(Some(&mf), "(offset)")
                    .map(|_| model_f64_field(&mf, "(offset)"));
                let keep_x = opt_bool_arg(self, args, "x", usize::MAX, false)?;
                let keep_model = opt_bool_arg(self, args, "model", usize::MAX, true)?;
                let qr = solve_pivoted_weighted_qr(
                    &x_mat,
                    &y_vec,
                    w_opt.as_deref(),
                    off_opt.as_deref(),
                    1e-7,
                )?;
                let x_stored =
                    keep_x.then(|| Self::wrap_design_matrix_rval(&x_mat, &col_names, &assign));
                let cn_opt: Vec<Option<String>> = col_names.into_iter().map(Some).collect();
                let terms_rval = spec.to_terms_rval(&f_val);
                Ok(EvalOutput::vis(Self::assemble_lm_rval(
                    &qr,
                    cn_opt,
                    &y_vec,
                    w_opt.as_deref(),
                    off_opt.as_deref(),
                    Some(assign),
                    Some(terms_rval),
                    keep_model.then_some(mf),
                    x_stored,
                )))
            }
            "summary.lm" => {
                let obj = req_arg(args, "object", 0)?;
                Ok(EvalOutput::vis(Self::compute_summary_lm(obj)?))
            }
            "print.lm" => {
                let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let Some(coefs) = lookup_named_list_elem(Some(&obj), "coefficients") {
                    let _ = writeln!(
                        self.stdout,
                        "Coefficients:\n{}",
                        format_rval_for_print(coefs)
                    );
                }
                Ok(EvalOutput::invis(obj))
            }
            "print.summary.lm" => {
                let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let Some(ct) = lookup_named_list_elem(Some(&obj), "coefficients") {
                    let _ = writeln!(self.stdout, "Coefficients:\n{}", format_rval_for_print(ct));
                }
                let r2 = model_f64_field(&obj, "r.squared")
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                let ar2 = model_f64_field(&obj, "adj.r.squared")
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                let sig = model_f64_field(&obj, "sigma")
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                let _ = writeln!(
                    self.stdout,
                    "Residual standard error: {sig:.4}, Multiple R-squared: {r2:.4}, Adjusted R-squared: {ar2:.4}"
                );
                Ok(EvalOutput::invis(obj))
            }
            _ => {
                // "predict.lm"
                self.eval_predict_lm_call(args, env_id, warns)
            }
        }
    }

    /// Packages a [`PivotedQrLsResult`] into a canonical S3 `"lm"` named `list` [`RVal`].
    ///
    /// # Arguments
    /// * `qr` - Least-squares [`PivotedQrLsResult`].
    /// * `col_names` - Design matrix column names.
    /// * `y_vec` - Response slice.
    /// * `w_opt` - Optional prior weights slice.
    /// * `off_opt` - Optional offset slice.
    /// * `assign_opt` - Optional term assignment codes.
    /// * `terms_opt` - Optional S3 `"terms"` object.
    /// * `mf_opt` - Optional stored `model.frame`.
    /// * `x_opt` - Optional stored design matrix.
    ///
    /// # Returns
    /// S3 `"lm"` named `list` [`RVal`].
    #[expect(
        clippy::too_many_arguments,
        reason = "packages all canonical R lm list components in a single constructor"
    )]
    #[must_use]
    fn assemble_lm_rval(
        qr: &PivotedQrLsResult,
        col_names: Vec<Option<String>>,
        y_vec: &[f64],
        w_opt: Option<&[f64]>,
        off_opt: Option<&[f64]>,
        assign_opt: Option<Vec<i32>>,
        terms_opt: Option<RVal>,
        mf_opt: Option<RVal>,
        x_opt: Option<RVal>,
    ) -> RVal {
        let coef_val = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(qr.coefficients.clone()),
            RAttrs {
                names: Some(col_names),
                ..RAttrs::default()
            },
        )));
        let mut elems = vec![
            coef_val,
            RVal::dbl_vec(
                qr.residuals
                    .iter()
                    .copied()
                    .map(RDouble::from_f64)
                    .collect(),
            ),
            RVal::dbl_vec(qr.effects.iter().copied().map(RDouble::from_f64).collect()),
            RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(qr.rank).unwrap_or(0))),
            RVal::dbl_vec(qr.fitted.iter().copied().map(RDouble::from_f64).collect()),
            RVal::scalar_int(RInteger::from_raw_abi(
                i32::try_from(qr.df_residual).unwrap_or(0),
            )),
            build_qr_list_rval(qr, 1e-7),
            RVal::dbl_vec(y_vec.iter().copied().map(RDouble::from_f64).collect()),
        ];
        let mut names = vec![
            Some("coefficients".to_owned()),
            Some("residuals".to_owned()),
            Some("effects".to_owned()),
            Some("rank".to_owned()),
            Some("fitted.values".to_owned()),
            Some("df.residual".to_owned()),
            Some("qr".to_owned()),
            Some("y".to_owned()),
        ];
        if let Some(ws) = w_opt {
            elems.push(RVal::dbl_vec(
                ws.iter().copied().map(RDouble::from_f64).collect(),
            ));
            names.push(Some("weights".to_owned()));
        }
        if let Some(offs) = off_opt {
            elems.push(RVal::dbl_vec(
                offs.iter().copied().map(RDouble::from_f64).collect(),
            ));
            names.push(Some("offset".to_owned()));
        }
        if let Some(asgn) = assign_opt {
            elems.push(RVal::int_vec(
                asgn.into_iter().map(RInteger::from_raw_abi).collect(),
            ));
            names.push(Some("assign".to_owned()));
        }
        if let Some(trm) = terms_opt {
            elems.push(trm);
            names.push(Some("terms".to_owned()));
        }
        if let Some(mf) = mf_opt {
            elems.push(mf);
            names.push(Some("model".to_owned()));
        }
        if let Some(xm) = x_opt {
            elems.push(xm);
            names.push(Some("x".to_owned()));
        }
        RVal::List(Rc::new(ListBox {
            elems,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(names),
                class: Some(vec!["lm".to_owned()]),
                ..RAttrs::default()
            },
        }))
    }

    /// Computes S3 `"summary.lm"` (`$coefficients` 4-col matrix, `$sigma`, `$df`, `$r.squared`,
    /// `$adj.r.squared`, `$fstatistic`, `$cov.unscaled`, `$residuals`).
    ///
    /// # Arguments
    /// * `obj` - Fitted S3 `"lm"` object [`RVal`].
    ///
    /// # Returns
    /// S3 `"summary.lm"` named `list` [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `obj` is missing required `"lm"` fields.
    #[allow(clippy::too_many_lines)]
    fn compute_summary_lm(obj: &RVal) -> RookResult<RVal> {
        let coefs_rval = lookup_named_list_elem(Some(obj), "coefficients")
            .ok_or_else(|| rt_err("invalid 'lm' object: missing 'coefficients'"))?;
        let mut warns = Vec::new();
        let coefs = to_dbl_vec(coefs_rval, &mut warns)?;
        let coef_names = coefs_rval
            .attrs()
            .and_then(|a| a.names.clone())
            .unwrap_or_else(|| (1..=coefs.len()).map(|i| Some(format!("x{i}"))).collect());
        let resids = model_f64_field(obj, "residuals");
        let fitted = model_f64_field(obj, "fitted.values");
        let weights = model_f64_field(obj, "weights");
        let offsets = model_f64_field(obj, "offset");
        let rank = model_usize_field(obj, "rank");
        let df_res = model_usize_field(obj, "df.residual");
        let qr_obj = lookup_named_list_elem(Some(obj), "qr")
            .ok_or_else(|| rt_err("invalid 'lm' object: missing 'qr'"))?;
        let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .map_or_default(|v| {
                v.into_iter()
                    .filter_map(RInteger::to_finite_i32)
                    .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                    .collect()
            });
        let cov_u_rval = lookup_named_list_elem(Some(qr_obj), "cov.unscaled")
            .ok_or_else(|| rt_err("missing cov.unscaled in qr"))?;
        let cov_u = rval_to_dense(cov_u_rval, &mut warns)?;

        let n = resids.len();
        let rss: f64 = (0..n)
            .map(|i| {
                let e = resids.get(i).copied().unwrap_or(0.0);
                let w = weights.get(i).copied().unwrap_or(1.0);
                w * e * e
            })
            .sum();
        let sigma = if df_res > 0 {
            (rss / usize_f64(df_res)).sqrt()
        } else {
            f64::NAN
        };
        let has_int = coef_names
            .iter()
            .any(|n| n.as_deref() == Some("(Intercept)"));
        let df_int = usize::from(has_int);
        let n_eff = if weights.is_empty() {
            n
        } else {
            weights.iter().filter(|&&w| w > 0.0).count()
        };
        let y_adj: Vec<f64> = (0..n)
            .map(|i| {
                fitted.get(i).copied().unwrap_or(0.0) + resids.get(i).copied().unwrap_or(0.0)
                    - offsets.get(i).copied().unwrap_or(0.0)
            })
            .collect();
        let tss: f64 = if has_int {
            let w_sum: f64 = if weights.is_empty() {
                usize_f64(n)
            } else {
                weights.iter().copied().sum()
            };
            let y_bar: f64 = (0..n)
                .map(|i| {
                    weights.get(i).copied().unwrap_or(1.0) * y_adj.get(i).copied().unwrap_or(0.0)
                })
                .sum::<f64>()
                / w_sum.max(1e-30);
            (0..n)
                .map(|i| {
                    let w = weights.get(i).copied().unwrap_or(1.0);
                    let d = y_adj.get(i).copied().unwrap_or(0.0) - y_bar;
                    w * d * d
                })
                .sum()
        } else {
            (0..n)
                .map(|i| {
                    let w = weights.get(i).copied().unwrap_or(1.0);
                    let yv = y_adj.get(i).copied().unwrap_or(0.0);
                    w * yv * yv
                })
                .sum()
        };
        let r_sq: f64 = if rank <= df_int || tss <= 0.0 {
            0.0
        } else {
            (1.0_f64 - rss / tss).clamp(0.0, 1.0)
        };
        let adj_r_sq = if df_res > 0 {
            1.0 - (1.0 - r_sq) * usize_f64(n_eff.saturating_sub(df_int)) / usize_f64(df_res)
        } else {
            f64::NAN
        };

        let mut est_col = Vec::with_capacity(rank);
        let mut se_col = Vec::with_capacity(rank);
        let mut t_col = Vec::with_capacity(rank);
        let mut p_col = Vec::with_capacity(rank);
        let mut row_nms = Vec::with_capacity(rank);
        for j in 0..rank {
            let orig = piv.get(j).copied().unwrap_or(j);
            let est = coefs.get(orig).copied().map_or(0.0, RDouble::to_f64);
            let se = sigma * cov_u.get(j, j).max(0.0).sqrt();
            let tv = est / se;
            let pv = if df_res > 0 && tv.is_finite() {
                2.0 * pt_dist(
                    -tv.abs(),
                    usize_f64(df_res),
                    None,
                    TailSide::Lower,
                    ProbScale::Linear,
                )
            } else {
                f64::NAN
            };
            est_col.push(est);
            se_col.push(se);
            t_col.push(tv);
            p_col.push(pv);
            row_nms.push(coef_names.get(orig).cloned().flatten());
        }
        let mut ctab_flat = Vec::with_capacity(rank.saturating_mul(4));
        ctab_flat.extend(est_col);
        ctab_flat.extend(se_col);
        ctab_flat.extend(t_col);
        ctab_flat.extend(p_col);
        let ctab_mat = dense_with_data(rank, 4, ctab_flat);
        let ctab_rval = dense_to_rval(
            &ctab_mat,
            Some(vec![
                Some(row_nms.clone()),
                Some(vec![
                    Some("Estimate".to_owned()),
                    Some("Std. Error".to_owned()),
                    Some("t value".to_owned()),
                    Some("Pr(>|t|)".to_owned()),
                ]),
            ]),
        );

        let fstat_rval = if rank > df_int && df_res > 0 {
            let numdf = usize_f64(rank.saturating_sub(df_int));
            let dendf = usize_f64(df_res);
            let f_val = ((tss - rss).max(0.0) / numdf) / (rss / dendf).max(1e-300);
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(vec![
                    RDouble::from_f64(f_val),
                    RDouble::from_f64(numdf),
                    RDouble::from_f64(dendf),
                ]),
                RAttrs {
                    names: Some(vec![
                        Some("value".to_owned()),
                        Some("numdf".to_owned()),
                        Some("dendf".to_owned()),
                    ]),
                    ..RAttrs::default()
                },
            )))
        } else {
            RVal::Null
        };

        let df_vec = RVal::int_vec(vec![
            RInteger::from_raw_abi(i32::try_from(rank).unwrap_or(0)),
            RInteger::from_raw_abi(i32::try_from(df_res).unwrap_or(0)),
            RInteger::from_raw_abi(i32::try_from(coefs.len()).unwrap_or(0)),
        ]);
        let cov_u_named = dense_to_rval(&cov_u, Some(vec![Some(row_nms.clone()), Some(row_nms)]));
        Ok(RVal::List(Rc::new(ListBox {
            elems: vec![
                RVal::dbl_vec(resids.into_iter().map(RDouble::from_f64).collect()),
                ctab_rval,
                RVal::scalar_dbl(RDouble::from_f64(sigma)),
                df_vec,
                RVal::scalar_dbl(RDouble::from_f64(r_sq)),
                RVal::scalar_dbl(RDouble::from_f64(adj_r_sq)),
                fstat_rval,
                cov_u_named,
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![
                    Some("residuals".to_owned()),
                    Some("coefficients".to_owned()),
                    Some("sigma".to_owned()),
                    Some("df".to_owned()),
                    Some("r.squared".to_owned()),
                    Some("adj.r.squared".to_owned()),
                    Some("fstatistic".to_owned()),
                    Some("cov.unscaled".to_owned()),
                ]),
                class: Some(vec!["summary.lm".to_owned()]),
                ..RAttrs::default()
            },
        })))
    }

    /// Evaluates `predict.lm(object, newdata, se.fit = FALSE, interval = c("none", "confidence", "prediction"), level = 0.95)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`] containing predicted values, interval matrix, or `se.fit` list.
    ///
    /// # Errors
    /// Propagates formula reconstruction or invalid `interval` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_predict_lm_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let obj = req_arg(args, "object", 0)?;
        let newdata_opt =
            arg_opt(args, "newdata", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let se_fit = opt_bool_arg(self, args, "se.fit", usize::MAX, false)?;
        let interval = opt_str_arg_or(args, "interval", usize::MAX, "none")?;
        let level = opt_dbl_arg(args, "level", usize::MAX, 0.95, warns)?
            .first()
            .copied()
            .map_or(0.95, RDouble::to_f64);

        if newdata_opt.is_none() && !se_fit && interval == "none" {
            let fv = lookup_named_list_elem(Some(obj), "fitted.values")
                .cloned()
                .unwrap_or(RVal::Null);
            return Ok(EvalOutput::vis(fv));
        }

        let x_new = self.extract_prediction_design_matrix(obj, newdata_opt, env_id)?;
        let coefs_rval = lookup_named_list_elem(Some(obj), "coefficients")
            .ok_or_else(|| rt_err("missing coefficients in lm object"))?;
        let coefs = to_dbl_vec(coefs_rval, warns)?;
        let qr_obj = lookup_named_list_elem(Some(obj), "qr")
            .ok_or_else(|| rt_err("missing qr in lm object"))?;
        let rank = model_usize_field(obj, "rank");
        let df_res = model_usize_field(obj, "df.residual");
        let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
            .and_then(|v| to_int_vec(v, warns).ok())
            .map_or_default(|v| {
                v.into_iter()
                    .filter_map(RInteger::to_finite_i32)
                    .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                    .collect()
            });
        let r11_inv = rval_to_dense(
            lookup_named_list_elem(Some(qr_obj), "r11.inv")
                .ok_or_else(|| rt_err("missing r11.inv in qr"))?,
            warns,
        )?;
        let resids = model_f64_field(obj, "residuals");
        let weights = model_f64_field(obj, "weights");
        let rss: f64 = (0..resids.len())
            .map(|i| {
                let e = resids.get(i).copied().unwrap_or(0.0);
                let w = weights.get(i).copied().unwrap_or(1.0);
                w * e * e
            })
            .sum();
        let sigma = if df_res > 0 {
            (rss / usize_f64(df_res)).sqrt()
        } else {
            f64::NAN
        };

        let n_pred = x_new.rows;
        let mut yhat = Vec::with_capacity(n_pred);
        let mut se_vec = Vec::with_capacity(n_pred);
        for i in 0..n_pred {
            let mut fit_i = 0.0_f64;
            let mut x_piv = Vec::with_capacity(rank);
            for j in 0..rank {
                let orig = piv.get(j).copied().unwrap_or(j);
                let xij = x_new.get(i, orig);
                let bj = coefs.get(orig).copied().map_or(0.0, RDouble::to_f64);
                fit_i = xij.mul_add(bj, fit_i);
                x_piv.push(xij);
            }
            // `u = R11^{-T} x_piv` -> `||u||^2 = x_piv^T (X^T W X)^-1 x_piv`.
            let mut u_sq = 0.0_f64;
            for m in 0..rank {
                let mut um = 0.0_f64;
                for j in 0..=m {
                    um = r11_inv
                        .get(j, m)
                        .mul_add(x_piv.get(j).copied().unwrap_or(0.0), um);
                }
                u_sq = um.mul_add(um, u_sq);
            }
            yhat.push(fit_i);
            se_vec.push(sigma * u_sq.sqrt());
        }

        let fit_rval = match interval.as_str() {
            "none" => RVal::dbl_vec(yhat.into_iter().map(RDouble::from_f64).collect()),
            "confidence" | "prediction" => {
                let t_crit = qt_dist(
                    f64::midpoint(1.0, level),
                    usize_f64(df_res),
                    None,
                    TailSide::Lower,
                    ProbScale::Linear,
                );
                let is_pred = interval == "prediction";
                let mut lwr = Vec::with_capacity(n_pred);
                let mut upr = Vec::with_capacity(n_pred);
                for (&yh, &sef) in yhat.iter().zip(se_vec.iter()) {
                    let half = t_crit * if is_pred { sigma.hypot(sef) } else { sef };
                    lwr.push(yh - half);
                    upr.push(yh + half);
                }
                let mut flat = Vec::with_capacity(n_pred.saturating_mul(3));
                flat.extend(yhat);
                flat.extend(lwr);
                flat.extend(upr);
                let mat = dense_with_data(n_pred, 3, flat);
                dense_to_rval(
                    &mat,
                    Some(vec![
                        None,
                        Some(vec![
                            Some("fit".to_owned()),
                            Some("lwr".to_owned()),
                            Some("upr".to_owned()),
                        ]),
                    ]),
                )
            }
            other => return Err(rt_err(format!("invalid 'interval' argument '{other}'")).into()),
        };

        if se_fit {
            Ok(EvalOutput::vis(RVal::list_with_names(
                vec![
                    fit_rval,
                    RVal::dbl_vec(se_vec.into_iter().map(RDouble::from_f64).collect()),
                    RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(df_res).unwrap_or(0))),
                    RVal::scalar_dbl(RDouble::from_f64(sigma)),
                ],
                Some(vec![
                    Some("fit".to_owned()),
                    Some("se.fit".to_owned()),
                    Some("df".to_owned()),
                    Some("residual.scale".to_owned()),
                ]),
            )))
        } else {
            Ok(EvalOutput::vis(fit_rval))
        }
    }

    /// Reconstructs the `n x p` design [`DenseMatrix`] for `object` on training data or `newdata`.
    ///
    /// # Arguments
    /// * `obj` - Fitted `"lm"` or `"glm"` model [`RVal`].
    /// * `newdata_opt` - Optional `newdata` `data.frame` [`RVal`].
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Reconstructed design [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates missing formula/model frame or design encoding errors.
    fn extract_prediction_design_matrix(
        &mut self,
        obj: &RVal,
        newdata_opt: Option<&RVal>,
        env_id: u32,
    ) -> FlowResult<DenseMatrix> {
        let mut warns = Vec::new();
        if let Some(nd) = newdata_opt {
            let one_sided = coerce_to_one_sided_formula(obj, env_id)?;
            let (mf, spec) = self.build_model_frame_and_spec(
                &[
                    (Some("formula".to_owned()), one_sided),
                    (Some("data".to_owned()), nd.clone()),
                    (Some("na.action".to_owned()), RVal::scalar_str("na.pass")),
                ],
                env_id,
            )?;
            let (mat, _, _) = build_design_matrix_from_frame(&spec, &mf, None)?;
            return Ok(mat);
        }
        if let Some(xm) = lookup_named_list_elem(Some(obj), "x") {
            return Ok(rval_to_dense(xm, &mut warns)?);
        }
        let mf = lookup_named_list_elem(Some(obj), "model")
            .ok_or_else(|| rt_err("model object lacks 'model' or 'x' component"))?;
        let one_sided = coerce_to_one_sided_formula(obj, env_id)?;
        let data_cols = extract_data_col_names(Some(mf));
        let spec = TermsSpec::parse_formula(&one_sided, &data_cols, env_id)?;
        let (mat, _, _) = build_design_matrix_from_frame(&spec, mf, None)?;
        Ok(mat)
    }

    /// Evaluates GLM family constructors, `glm.control`, `glm.fit`, `glm`, `summary.glm`,
    /// `predict.glm`, `residuals.glm`, and `vcov.glm`.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid family/link, control, or IRLS fitting errors.
    #[allow(clippy::too_many_lines)]
    fn eval_glm_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        match name {
            "gaussian" | "binomial" | "poisson" | "Gamma" | "quasibinomial" | "quasipoisson" => {
                let (fam, def_link, var_lbl) = match name {
                    "gaussian" => (GlmFamilyKind::Gaussian, "identity", "constant"),
                    "binomial" => (GlmFamilyKind::Binomial, "logit", "mu(1-mu)"),
                    "poisson" => (GlmFamilyKind::Poisson, "log", "mu"),
                    "Gamma" => (GlmFamilyKind::Gamma, "inverse", "mu^2"),
                    "quasibinomial" => (GlmFamilyKind::QuasiBinomial, "logit", "mu(1-mu)"),
                    _ => (GlmFamilyKind::QuasiPoisson, "log", "mu"),
                };
                let l_str = match arg_opt(args, "link", 0) {
                    Some(RVal::Symbol(s) | RVal::Builtin(s)) => s.clone(),
                    Some(_) | None => opt_str_arg_or(args, "link", 0, def_link)?,
                };
                let link = GlmLinkKind::from_r_str(&l_str)?;
                Ok(EvalOutput::vis(build_family_rval(fam, link, var_lbl)))
            }
            "quasi" => {
                let l_str = opt_str_arg_or(args, "link", 0, "identity")?;
                let v_str = opt_str_arg_or(args, "variance", 1, "constant")?;
                let q_code = match v_str.as_str() {
                    "constant" => 0,
                    "mu" => 1,
                    "mu^2" => 2,
                    "mu(1-mu)" => 3,
                    other => return Err(rt_err(format!("unknown quasi variance '{other}'")).into()),
                };
                let link = GlmLinkKind::from_r_str(&l_str)?;
                Ok(EvalOutput::vis(build_family_rval(
                    GlmFamilyKind::Quasi(q_code),
                    link,
                    &v_str,
                )))
            }
            "glm.control" => {
                let eps = opt_dbl_arg(args, "epsilon", 0, 1e-8, warns)?
                    .first()
                    .copied()
                    .map_or(1e-8, RDouble::to_f64);
                let maxit_f = opt_dbl_arg(args, "maxit", 1, 25.0, warns)?
                    .first()
                    .copied()
                    .map_or(25.0, RDouble::to_f64);
                let trace = opt_bool_arg(self, args, "trace", 2, false)?;
                if [eps <= 0.0, maxit_f < 1.0].into_iter().any(|b| b) {
                    return Err(rt_err("invalid 'epsilon' or 'maxit' in glm.control").into());
                }
                Ok(EvalOutput::vis(RVal::list_with_names(
                    vec![
                        RVal::scalar_dbl(RDouble::from_f64(eps)),
                        RVal::scalar_dbl(RDouble::from_f64(maxit_f)),
                        RVal::scalar_bool(trace),
                    ],
                    Some(vec![
                        Some("epsilon".to_owned()),
                        Some("maxit".to_owned()),
                        Some("trace".to_owned()),
                    ]),
                )))
            }
            "glm.fit" => self.eval_glm_fit_call(args, env_id, warns),
            "glm" => self.eval_glm_formula_call(args, env_id, warns),
            "summary.glm" => {
                let obj = req_arg(args, "object", 0)?;
                let disp_override = arg_opt(args, "dispersion", usize::MAX)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                    .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
                    .and_then(|v| v.first().copied())
                    .filter(|d| !d.is_na_or_nan())
                    .map(RDouble::to_f64);
                Ok(EvalOutput::vis(Self::compute_summary_glm(
                    obj,
                    disp_override,
                )?))
            }
            "print.glm" => {
                let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let Some(coefs) = lookup_named_list_elem(Some(&obj), "coefficients") {
                    let _ = writeln!(
                        self.stdout,
                        "Coefficients:\n{}",
                        format_rval_for_print(coefs)
                    );
                }
                let dev = model_f64_field(&obj, "deviance")
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                let ndev = model_f64_field(&obj, "null.deviance")
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                let _ = writeln!(
                    self.stdout,
                    "Null Deviance: {ndev:.4}, Residual Deviance: {dev:.4}"
                );
                Ok(EvalOutput::invis(obj))
            }
            "print.summary.glm" => {
                let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let Some(ct) = lookup_named_list_elem(Some(&obj), "coefficients") {
                    let _ = writeln!(self.stdout, "Coefficients:\n{}", format_rval_for_print(ct));
                }
                let dev = model_f64_field(&obj, "deviance")
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                let _ = writeln!(self.stdout, "Residual deviance: {dev:.4}");
                Ok(EvalOutput::invis(obj))
            }
            "predict.glm" => self.eval_predict_glm_call(args, env_id, warns),
            "residuals.glm" => {
                let obj = req_arg(args, "object", 0)?;
                let rtype = opt_str_arg_or(args, "type", 1, "deviance")?;
                Ok(EvalOutput::vis(
                    self.compute_glm_residuals(obj, &rtype, env_id)?,
                ))
            }
            _ => {
                // "vcov.glm"
                let obj = req_arg(args, "object", 0)?;
                let sum = Self::compute_summary_glm(obj, None)?;
                let cu = known_summary_dense(&sum, "cov.unscaled");
                let disp = model_f64_field(&sum, "dispersion")
                    .first()
                    .copied()
                    .unwrap_or(1.0);
                let scaled = dense_with_data(
                    cu.rows,
                    cu.cols,
                    cu.data.into_iter().map(|v| v * disp).collect(),
                );
                let dn = lookup_named_list_elem(Some(&sum), "cov.unscaled")
                    .and_then(RVal::attrs)
                    .and_then(|a| a.dimnames.clone());
                Ok(EvalOutput::vis(dense_to_rval(&scaled, dn)))
            }
        }
    }

    /// Evaluates `glm.fit(x, y, weights = rep(1, nobs), ..., offset = rep(0, nobs), family = gaussian(), control = list())`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`] wrapping S3 `c("glm", "lm")` list.
    ///
    /// # Errors
    /// Propagates conformability, binomial domain, or IRLS QR errors.
    fn eval_glm_fit_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let x_raw = req_arg(args, "x", 0)?;
        let mut xt = extract_numeric_table(x_raw, warns)?;
        let raw_cnames = xt.colnames.take();
        let x_mat = xt.into_dense_matrix();
        let y_raw = req_arg(args, "y", 1)?;
        let prior_opt: Option<Vec<f64>> = if let Some(wv) =
            arg_opt(args, "weights", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            Some(
                to_dbl_vec(wv, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect(),
            )
        } else {
            None
        };
        let offset: Vec<f64> = if let Some(ov) =
            arg_opt(args, "offset", 6).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            to_dbl_vec(ov, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect()
        } else {
            vec![0.0; x_mat.rows]
        };
        let (fam, link, fam_rval) = resolve_glm_family(self, arg_opt(args, "family", 7), env_id)?;
        let ctrl_val = arg_opt(args, "control", 8);
        let eps = lookup_named_list_elem(ctrl_val, "epsilon")
            .and_then(|v| to_dbl_vec(v, warns).ok())
            .and_then(|v| v.first().copied())
            .map_or(1e-8, RDouble::to_f64);
        let maxit_f = lookup_named_list_elem(ctrl_val, "maxit")
            .and_then(|v| to_dbl_vec(v, warns).ok())
            .and_then(|v| v.first().copied())
            .map_or(25.0, RDouble::to_f64);
        let maxit = format!("{maxit_f:.0}").parse::<usize>().unwrap_or(25);
        let (y_vec, prior_wt) = if matches!(
            fam,
            GlmFamilyKind::Binomial | GlmFamilyKind::QuasiBinomial | GlmFamilyKind::Quasi(3)
        ) {
            prepare_binomial_response(y_raw, prior_opt.as_deref(), x_mat.rows)?
        } else {
            let ys: Vec<f64> = to_dbl_vec(y_raw, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let ws = prior_opt.unwrap_or_else(|| vec![1.0; x_mat.rows]);
            (ys, ws)
        };

        let fit = run_glm_irls(&x_mat, &y_vec, &prior_wt, &offset, fam, link, (eps, maxit))?;
        let aic = fam.compute_aic(&y_vec, &fit.mu, &prior_wt, fit.dev, fit.qr.rank);
        let col_names =
            raw_cnames.unwrap_or_else(|| (1..=x_mat.cols).map(|i| Some(format!("x{i}"))).collect());
        Ok(EvalOutput::vis(Self::assemble_glm_rval(
            &fit,
            (col_names, fam_rval, aic),
            (&y_vec, &prior_wt, &offset),
            (None, None, None),
        )))
    }

    /// Evaluates `glm(formula, family = gaussian, data, weights, subset, na.action, ..., control, model = TRUE, x = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`] wrapping S3 `c("glm", "lm")` list.
    ///
    /// # Errors
    /// Propagates formula, family, binomial domain, or IRLS QR errors.
    #[allow(clippy::too_many_lines)]
    fn eval_glm_formula_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let f_arg = req_arg(args, "formula", 0)?;
        let f_val = coerce_to_formula(f_arg, env_id)?;
        let (fam, link, fam_rval) = resolve_glm_family(self, arg_opt(args, "family", 1), env_id)?;

        let mut mf_args = vec![(Some("formula".to_owned()), f_val.clone())];
        if let Some(dv) = arg_opt(args, "data", 2) {
            mf_args.push((Some("data".to_owned()), dv.clone()));
        }
        if let Some(wv) = arg_opt(args, "weights", 3) {
            mf_args.push((Some("weights".to_owned()), wv.clone()));
        }
        if let Some(sv) = arg_opt(args, "subset", 4) {
            mf_args.push((Some("subset".to_owned()), sv.clone()));
        }
        if let Some(nv) = arg_opt(args, "na.action", 5) {
            mf_args.push((Some("na.action".to_owned()), nv.clone()));
        }
        if let Some(ov) = arg_opt(args, "offset", usize::MAX) {
            mf_args.push((Some("offset".to_owned()), ov.clone()));
        }
        let (mf, spec) = self.build_model_frame_and_spec(&mf_args, env_id)?;
        if spec.response_expr.is_none() {
            return Err(rt_err("'glm' requires a two-sided formula with a response").into());
        }
        let contr_arg = arg_opt(args, "contrasts", usize::MAX)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let (x_mat, col_names, assign) = build_design_matrix_from_frame(&spec, &mf, contr_arg)?;
        let y_raw = as_data_frame_list(&mf)
            .and_then(|lb| lb.elems.first())
            .unwrap_or(&RVal::Null);
        let prior_opt = lookup_named_list_elem(Some(&mf), "(weights)")
            .map(|_| model_f64_field(&mf, "(weights)"));
        let offset = lookup_named_list_elem(Some(&mf), "(offset)").map_or_else(
            || vec![0.0; x_mat.rows],
            |_| model_f64_field(&mf, "(offset)"),
        );
        let (y_vec, prior_wt) = if matches!(
            fam,
            GlmFamilyKind::Binomial | GlmFamilyKind::QuasiBinomial | GlmFamilyKind::Quasi(3)
        ) {
            prepare_binomial_response(y_raw, prior_opt.as_deref(), x_mat.rows)?
        } else {
            let ys: Vec<f64> = to_dbl_vec(y_raw, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let ws = prior_opt.unwrap_or_else(|| vec![1.0; x_mat.rows]);
            (ys, ws)
        };
        let ctrl_val = arg_opt(args, "control", usize::MAX);
        let eps = lookup_named_list_elem(ctrl_val, "epsilon")
            .and_then(|v| to_dbl_vec(v, warns).ok())
            .and_then(|v| v.first().copied())
            .map_or(1e-8, RDouble::to_f64);
        let maxit_f = lookup_named_list_elem(ctrl_val, "maxit")
            .and_then(|v| to_dbl_vec(v, warns).ok())
            .and_then(|v| v.first().copied())
            .map_or(25.0, RDouble::to_f64);
        let maxit = format!("{maxit_f:.0}").parse::<usize>().unwrap_or(25);
        let keep_x = opt_bool_arg(self, args, "x", usize::MAX, false)?;
        let keep_model = opt_bool_arg(self, args, "model", usize::MAX, true)?;

        let fit = run_glm_irls(&x_mat, &y_vec, &prior_wt, &offset, fam, link, (eps, maxit))?;
        let aic = fam.compute_aic(&y_vec, &fit.mu, &prior_wt, fit.dev, fit.qr.rank);
        let x_stored = keep_x.then(|| Self::wrap_design_matrix_rval(&x_mat, &col_names, &assign));
        let cn_opt: Vec<Option<String>> = col_names.into_iter().map(Some).collect();
        let terms_rval = spec.to_terms_rval(&f_val);
        Ok(EvalOutput::vis(Self::assemble_glm_rval(
            &fit,
            (cn_opt, fam_rval, aic),
            (&y_vec, &prior_wt, &offset),
            (Some(terms_rval), keep_model.then_some(mf), x_stored),
        )))
    }

    /// Packages converged IRLS outputs into an S3 `c("glm", "lm")` list [`RVal`].
    ///
    /// # Arguments
    /// * `fit` - Converged [`GlmIrlsFit`].
    /// * `meta` - `(col_names, family_rval, aic_val)`.
    /// * `inputs` - `(y_vec, prior_wt, offset)`.
    /// * `extras` - `(terms_opt, model_frame_opt, design_x_opt)`.
    ///
    /// # Returns
    /// S3 `c("glm", "lm")` named `list` [`RVal`].
    #[must_use]
    fn assemble_glm_rval(
        fit: &GlmIrlsFit,
        meta: (Vec<Option<String>>, RVal, RDouble),
        inputs: (&[f64], &[f64], &[f64]),
        extras: (Option<RVal>, Option<RVal>, Option<RVal>),
    ) -> RVal {
        let (col_names, fam_rval, aic) = meta;
        let (y_vec, prior_wt, offset) = inputs;
        let qr = &fit.qr;
        let eta = &fit.eta;
        let mu = &fit.mu;
        let irls_w = &fit.irls_w;
        let dev = fit.dev;
        let null_dev = fit.null_dev;
        let df_null = fit.df_null;
        let iters = fit.iters;
        let conv = fit.converged;
        let (terms_opt, mf_opt, x_opt) = extras;

        let coef_val = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(qr.coefficients.clone()),
            RAttrs {
                names: Some(col_names),
                ..RAttrs::default()
            },
        )));
        let mut elems = vec![
            coef_val,
            RVal::dbl_vec(
                qr.residuals
                    .iter()
                    .copied()
                    .map(RDouble::from_f64)
                    .collect(),
            ),
            RVal::dbl_vec(mu.iter().copied().map(RDouble::from_f64).collect()),
            RVal::dbl_vec(qr.effects.iter().copied().map(RDouble::from_f64).collect()),
            RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(qr.rank).unwrap_or(0))),
            build_qr_list_rval(qr, 1e-7),
            fam_rval,
            RVal::dbl_vec(eta.iter().copied().map(RDouble::from_f64).collect()),
            RVal::scalar_dbl(RDouble::from_f64(dev)),
            RVal::scalar_dbl(aic),
            RVal::scalar_dbl(RDouble::from_f64(null_dev)),
            RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(iters).unwrap_or(1))),
            RVal::dbl_vec(irls_w.iter().copied().map(RDouble::from_f64).collect()),
            RVal::dbl_vec(prior_wt.iter().copied().map(RDouble::from_f64).collect()),
            RVal::scalar_int(RInteger::from_raw_abi(
                i32::try_from(qr.df_residual).unwrap_or(0),
            )),
            RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(df_null).unwrap_or(0))),
            RVal::dbl_vec(y_vec.iter().copied().map(RDouble::from_f64).collect()),
            RVal::scalar_bool(conv),
            RVal::dbl_vec(offset.iter().copied().map(RDouble::from_f64).collect()),
        ];
        let mut names = vec![
            Some("coefficients".to_owned()),
            Some("residuals".to_owned()),
            Some("fitted.values".to_owned()),
            Some("effects".to_owned()),
            Some("rank".to_owned()),
            Some("qr".to_owned()),
            Some("family".to_owned()),
            Some("linear.predictors".to_owned()),
            Some("deviance".to_owned()),
            Some("aic".to_owned()),
            Some("null.deviance".to_owned()),
            Some("iter".to_owned()),
            Some("weights".to_owned()),
            Some("prior.weights".to_owned()),
            Some("df.residual".to_owned()),
            Some("df.null".to_owned()),
            Some("y".to_owned()),
            Some("converged".to_owned()),
            Some("offset".to_owned()),
        ];
        if let Some(trm) = terms_opt {
            elems.push(trm);
            names.push(Some("terms".to_owned()));
        }
        if let Some(mf) = mf_opt {
            elems.push(mf);
            names.push(Some("model".to_owned()));
        }
        if let Some(xm) = x_opt {
            elems.push(xm);
            names.push(Some("x".to_owned()));
        }
        RVal::List(Rc::new(ListBox {
            elems,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(names),
                class: Some(vec!["glm".to_owned(), "lm".to_owned()]),
                ..RAttrs::default()
            },
        }))
    }

    /// Computes GLM dispersion (`1.0` for `binomial`/`poisson`, Pearson WRSS / `df.residual` otherwise).
    ///
    /// # Arguments
    /// * `obj` - Fitted `"glm"` list [`RVal`].
    /// * `fixed_unit` - `true` for fixed unit dispersion (`binomial`, `poisson`).
    /// * `disp_override` - Optional user-supplied dispersion parameter.
    ///
    /// # Returns
    /// Estimated or fixed dispersion scalar.
    #[must_use]
    fn compute_glm_dispersion(obj: &RVal, fixed_unit: bool, disp_override: Option<f64>) -> f64 {
        disp_override.unwrap_or_else(|| {
            if fixed_unit {
                1.0
            } else {
                let df_res = model_usize_field(obj, "df.residual");
                if df_res > 0 {
                    let irls_w = model_f64_field(obj, "weights");
                    let work_r = model_f64_field(obj, "residuals");
                    let wrss: f64 = irls_w
                        .iter()
                        .zip(work_r.iter())
                        .map(|(&w, &r)| w * r * r)
                        .sum();
                    wrss / usize_f64(df_res)
                } else {
                    f64::NAN
                }
            }
        })
    }

    /// Computes S3 `"summary.glm"` (`$coefficients` `z`/`t` table, `$dispersion`, `$deviance`,
    /// `$null.deviance`, `$aic`, `$df.residual`, `$df.null`, `$cov.unscaled`, `$cov.scaled`).
    ///
    /// # Arguments
    /// * `obj` - Fitted S3 `"glm"` object [`RVal`].
    /// * `disp_override` - Optional user-specified dispersion parameter.
    ///
    /// # Returns
    /// S3 `"summary.glm"` named `list` [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `obj` lacks required `"glm"` fields.
    #[allow(clippy::too_many_lines)]
    fn compute_summary_glm(obj: &RVal, disp_override: Option<f64>) -> RookResult<RVal> {
        let mut warns = Vec::new();
        let coefs_rval = lookup_named_list_elem(Some(obj), "coefficients")
            .ok_or_else(|| rt_err("missing coefficients in glm object"))?;
        let coefs = to_dbl_vec(coefs_rval, &mut warns)?;
        let coef_names = coefs_rval
            .attrs()
            .and_then(|a| a.names.clone())
            .unwrap_or_else(|| (1..=coefs.len()).map(|i| Some(format!("x{i}"))).collect());
        let fam_rval = lookup_named_list_elem(Some(obj), "family")
            .ok_or_else(|| rt_err("missing family in glm object"))?;
        let fam_name = lookup_named_list_elem(Some(fam_rval), "family")
            .and_then(as_chr_slice)
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "gaussian".to_owned());
        let fixed_unit = matches!(fam_name.as_str(), "binomial" | "poisson");
        let rank = model_usize_field(obj, "rank");
        let df_res = model_usize_field(obj, "df.residual");
        let df_null = model_usize_field(obj, "df.null");
        let dispersion = Self::compute_glm_dispersion(obj, fixed_unit, disp_override);

        let qr_obj = lookup_named_list_elem(Some(obj), "qr")
            .ok_or_else(|| rt_err("missing qr in glm object"))?;
        let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .map_or_default(|v| {
                v.into_iter()
                    .filter_map(RInteger::to_finite_i32)
                    .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                    .collect()
            });
        let cov_u = rval_to_dense(
            lookup_named_list_elem(Some(qr_obj), "cov.unscaled")
                .ok_or_else(|| rt_err("missing cov.unscaled"))?,
            &mut warns,
        )?;

        let mut est_col = Vec::with_capacity(rank);
        let mut se_col = Vec::with_capacity(rank);
        let mut stat_col = Vec::with_capacity(rank);
        let mut p_col = Vec::with_capacity(rank);
        let mut row_nms = Vec::with_capacity(rank);
        for j in 0..rank {
            let orig = piv.get(j).copied().unwrap_or(j);
            let est = coefs.get(orig).copied().map_or(0.0, RDouble::to_f64);
            let se = (dispersion * cov_u.get(j, j)).max(0.0).sqrt();
            let st = est / se;
            let pv = if fixed_unit {
                2.0 * pnorm(-st.abs(), 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
            } else if df_res > 0 {
                2.0 * pt_dist(
                    -st.abs(),
                    usize_f64(df_res),
                    None,
                    TailSide::Lower,
                    ProbScale::Linear,
                )
            } else {
                f64::NAN
            };
            est_col.push(est);
            se_col.push(se);
            stat_col.push(st);
            p_col.push(pv);
            row_nms.push(coef_names.get(orig).cloned().flatten());
        }
        let mut flat = Vec::with_capacity(rank.saturating_mul(4));
        flat.extend(est_col);
        flat.extend(se_col);
        flat.extend(stat_col);
        flat.extend(p_col);
        let ctab_mat = dense_with_data(rank, 4, flat);
        let (stat_lbl, p_lbl) = if fixed_unit {
            ("z value", "Pr(>|z|)")
        } else {
            ("t value", "Pr(>|t|)")
        };
        let ctab_rval = dense_to_rval(
            &ctab_mat,
            Some(vec![
                Some(row_nms.clone()),
                Some(vec![
                    Some("Estimate".to_owned()),
                    Some("Std. Error".to_owned()),
                    Some(stat_lbl.to_owned()),
                    Some(p_lbl.to_owned()),
                ]),
            ]),
        );
        let cov_s = dense_with_data(
            cov_u.rows,
            cov_u.cols,
            cov_u.data.iter().map(|&v| v * dispersion).collect(),
        );
        let dn = Some(vec![Some(row_nms.clone()), Some(row_nms)]);
        let dev = lookup_named_list_elem(Some(obj), "deviance")
            .cloned()
            .unwrap_or_else(|| RVal::scalar_dbl(RDouble::NA));
        let null_dev = lookup_named_list_elem(Some(obj), "null.deviance")
            .cloned()
            .unwrap_or_else(|| RVal::scalar_dbl(RDouble::NA));
        let aic = lookup_named_list_elem(Some(obj), "aic")
            .cloned()
            .unwrap_or_else(|| RVal::scalar_dbl(RDouble::NA));

        Ok(RVal::List(Rc::new(ListBox {
            elems: vec![
                ctab_rval,
                RVal::scalar_dbl(RDouble::from_f64(dispersion)),
                dev,
                null_dev,
                aic,
                RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(df_res).unwrap_or(0))),
                RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(df_null).unwrap_or(0))),
                dense_to_rval(&cov_u, dn.clone()),
                dense_to_rval(&cov_s, dn),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![
                    Some("coefficients".to_owned()),
                    Some("dispersion".to_owned()),
                    Some("deviance".to_owned()),
                    Some("null.deviance".to_owned()),
                    Some("aic".to_owned()),
                    Some("df.residual".to_owned()),
                    Some("df.null".to_owned()),
                    Some("cov.unscaled".to_owned()),
                    Some("cov.scaled".to_owned()),
                ]),
                class: Some(vec!["summary.glm".to_owned()]),
                ..RAttrs::default()
            },
        })))
    }

    /// Evaluates `predict.glm(object, newdata = NULL, type = c("link", "response"), se.fit = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`] containing predicted link/response values or `se.fit` list.
    ///
    /// # Errors
    /// Propagates invalid `type` or design matrix reconstruction errors.
    fn eval_predict_glm_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let obj = req_arg(args, "object", 0)?;
        let newdata_opt =
            arg_opt(args, "newdata", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let ptype = opt_str_arg_or(args, "type", 2, "link")?;
        let se_fit = opt_bool_arg(self, args, "se.fit", 3, false)?;
        let (fam, link, _) =
            resolve_glm_family(self, lookup_named_list_elem(Some(obj), "family"), env_id)?;

        let x_new = self.extract_prediction_design_matrix(obj, newdata_opt, env_id)?;
        let coefs = to_dbl_vec(
            lookup_named_list_elem(Some(obj), "coefficients")
                .ok_or_else(|| rt_err("missing coefficients"))?,
            warns,
        )?;
        let qr_obj = lookup_named_list_elem(Some(obj), "qr").ok_or_else(|| rt_err("missing qr"))?;
        let rank = model_usize_field(obj, "rank");
        let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
            .and_then(|v| to_int_vec(v, warns).ok())
            .map_or_default(|v| {
                v.into_iter()
                    .filter_map(RInteger::to_finite_i32)
                    .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                    .collect()
            });
        let r11_inv = rval_to_dense(
            lookup_named_list_elem(Some(qr_obj), "r11.inv")
                .ok_or_else(|| rt_err("missing r11.inv"))?,
            warns,
        )?;
        let fixed_unit = matches!(fam, GlmFamilyKind::Binomial | GlmFamilyKind::Poisson);
        let disp = Self::compute_glm_dispersion(obj, fixed_unit, None);
        let disp_sqrt = disp.max(0.0).sqrt();
        let train_off = model_f64_field(obj, "offset");

        let n_pred = x_new.rows;
        let mut pred_vec = Vec::with_capacity(n_pred);
        let mut se_vec = Vec::with_capacity(n_pred);
        for i in 0..n_pred {
            let mut eta_i = if newdata_opt.is_none() {
                train_off.get(i).copied().unwrap_or(0.0)
            } else {
                0.0
            };
            let mut x_piv = Vec::with_capacity(rank);
            for j in 0..rank {
                let orig = piv.get(j).copied().unwrap_or(j);
                let xij = x_new.get(i, orig);
                let bj = coefs.get(orig).copied().map_or(0.0, RDouble::to_f64);
                eta_i = xij.mul_add(bj, eta_i);
                x_piv.push(xij);
            }
            let mut u_sq = 0.0_f64;
            for m in 0..rank {
                let mut um = 0.0_f64;
                for j in 0..=m {
                    um = r11_inv
                        .get(j, m)
                        .mul_add(x_piv.get(j).copied().unwrap_or(0.0), um);
                }
                u_sq = um.mul_add(um, u_sq);
            }
            let se_eta = disp_sqrt * u_sq.sqrt();
            match ptype.as_str() {
                "link" => {
                    pred_vec.push(eta_i);
                    se_vec.push(se_eta);
                }
                "response" => {
                    pred_vec.push(link.linkinv(eta_i));
                    se_vec.push(se_eta * link.mu_eta(eta_i).abs());
                }
                other => return Err(rt_err(format!("invalid predict.glm type '{other}'")).into()),
            }
        }
        let fit_rval = RVal::dbl_vec(pred_vec.into_iter().map(RDouble::from_f64).collect());
        if se_fit {
            Ok(EvalOutput::vis(RVal::list_with_names(
                vec![
                    fit_rval,
                    RVal::dbl_vec(se_vec.into_iter().map(RDouble::from_f64).collect()),
                    RVal::scalar_dbl(RDouble::from_f64(disp_sqrt)),
                ],
                Some(vec![
                    Some("fit".to_owned()),
                    Some("se.fit".to_owned()),
                    Some("residual.scale".to_owned()),
                ]),
            )))
        } else {
            Ok(EvalOutput::vis(fit_rval))
        }
    }

    /// Computes `"deviance"`, `"pearson"`, `"working"`, or `"response"` residuals for a `"glm"` object.
    ///
    /// # Arguments
    /// * `obj` - Fitted S3 `"glm"` object [`RVal`].
    /// * `rtype` - Residual type (`"deviance"`, `"pearson"`, `"working"`, `"response"`).
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Residual `double` vector [`RVal`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] on unrecognized `rtype` or invalid family.
    fn compute_glm_residuals(&mut self, obj: &RVal, rtype: &str, env_id: u32) -> FlowResult<RVal> {
        let y = model_f64_field(obj, "y");
        let mu = model_f64_field(obj, "fitted.values");
        let pw = model_f64_field(obj, "prior.weights");
        let (fam, _, _) =
            resolve_glm_family(self, lookup_named_list_elem(Some(obj), "family"), env_id)?;
        let out: Vec<RDouble> = match rtype {
            "working" => model_f64_field(obj, "residuals")
                .into_iter()
                .map(RDouble::from_f64)
                .collect(),
            "response" => y
                .iter()
                .zip(mu.iter())
                .map(|(&yi, &mi)| RDouble::from_f64(yi - mi))
                .collect(),
            "pearson" => (0..y.len())
                .map(|i| {
                    let yi = y.get(i).copied().unwrap_or(0.0);
                    let mi = mu.get(i).copied().unwrap_or(0.0);
                    let wi = pw.get(i).copied().unwrap_or(1.0);
                    RDouble::from_f64((yi - mi) * wi.sqrt() / fam.variance(mi).sqrt())
                })
                .collect(),
            "deviance" => (0..y.len())
                .map(|i| {
                    let yi = y.get(i).copied().unwrap_or(0.0);
                    let mi = mu.get(i).copied().unwrap_or(0.0);
                    let wi = pw.get(i).copied().unwrap_or(1.0);
                    let sign = if yi >= mi { 1.0 } else { -1.0 };
                    RDouble::from_f64(sign * fam.dev_resids_sq(yi, mi, wi).sqrt())
                })
                .collect(),
            other => return Err(rt_err(format!("invalid residuals.glm type '{other}'")).into()),
        };
        Ok(RVal::dbl_vec(out))
    }

    /// Evaluates shared S3 model generics & diagnostics (`coef`, `residuals`, `fitted`, `vcov`,
    /// `confint`, `predict`, `anova`, `deviance`, `df.residual`, `nobs`, `logLik`, `AIC`, `BIC`,
    /// `hatvalues`, `cooks.distance`, `rstandard`, `rstudent`).
    ///
    /// # Arguments
    /// * `name` - Model generic or diagnostic builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates S3 method dispatch or model extraction errors.
    #[allow(clippy::too_many_lines)]
    fn eval_model_s3_generic_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        // Allow user-defined S3 methods on custom classes first!
        let s3_gen = match name {
            "coefficients" => Some("coef"),
            "resid" => Some("residuals"),
            "fitted.values" => Some("fitted"),
            "coef" | "residuals" | "fitted" | "vcov" | "confint" | "predict" | "anova"
            | "deviance" | "df.residual" | "nobs" | "logLik" | "AIC" | "BIC" | "hatvalues"
            | "cooks.distance" | "rstandard" | "rstudent" => Some(name),
            _ => None,
        };
        if let Some(gen_nm) = s3_gen
            && let Some((_, x0)) = args.first()
            && x0.is_object()
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group(gen_nm, None, x0, env_id)
        {
            let ctx = S3ActiveContext {
                generic: gen_nm.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }

        let obj = args.first().map_or(&RVal::Null, |(_, v)| v);
        match name {
            "coef" | "coefficients" => {
                let c = lookup_named_list_elem(Some(obj), "coefficients")
                    .cloned()
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(c))
            }
            "residuals" | "resid" => {
                let r = lookup_named_list_elem(Some(obj), "residuals")
                    .cloned()
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(r))
            }
            "fitted" | "fitted.values" => {
                let f = lookup_named_list_elem(Some(obj), "fitted.values")
                    .cloned()
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(f))
            }
            "deviance" => {
                if let Some(dev) = lookup_named_list_elem(Some(obj), "deviance") {
                    return Ok(EvalOutput::vis(dev.clone()));
                }
                let resids = model_f64_field(obj, "residuals");
                let weights = model_f64_field(obj, "weights");
                let rss: f64 = (0..resids.len())
                    .map(|i| {
                        let e = resids.get(i).copied().unwrap_or(0.0);
                        let w = weights.get(i).copied().unwrap_or(1.0);
                        w * e * e
                    })
                    .sum();
                Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(rss))))
            }
            "df.residual" => {
                let df = lookup_named_list_elem(Some(obj), "df.residual")
                    .cloned()
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(df))
            }
            "nobs" => {
                let n = if inherits_s3(obj, "glm") {
                    model_f64_field(obj, "prior.weights")
                        .into_iter()
                        .filter(|&w| w > 0.0)
                        .count()
                } else {
                    let ws = model_f64_field(obj, "weights");
                    if ws.is_empty() {
                        model_f64_field(obj, "residuals").len()
                    } else {
                        ws.into_iter().filter(|&w| w > 0.0).count()
                    }
                };
                Ok(EvalOutput::vis(RVal::scalar_int(RInteger::from_raw_abi(
                    i32::try_from(n).unwrap_or(0),
                ))))
            }
            "vcov" => {
                let sum = Self::compute_summary_lm(obj)?;
                let sig = model_f64_field(&sum, "sigma")
                    .first()
                    .copied()
                    .unwrap_or(f64::NAN);
                let cu = known_summary_dense(&sum, "cov.unscaled");
                let s2 = sig * sig;
                let mat = dense_with_data(
                    cu.rows,
                    cu.cols,
                    cu.data.into_iter().map(|v| v * s2).collect(),
                );
                let dn = lookup_named_list_elem(Some(&sum), "cov.unscaled")
                    .and_then(RVal::attrs)
                    .and_then(|a| a.dimnames.clone());
                Ok(EvalOutput::vis(dense_to_rval(&mat, dn)))
            }
            "confint" => {
                let level = opt_dbl_arg(&args, "level", 2, 0.95, warns)?
                    .first()
                    .copied()
                    .map_or(0.95, RDouble::to_f64);
                let is_glm = inherits_s3(obj, "glm");
                let sum = if is_glm {
                    Self::compute_summary_glm(obj, None)?
                } else {
                    Self::compute_summary_lm(obj)?
                };
                let ctab = known_summary_dense(&sum, "coefficients");
                let df_res = model_usize_field(obj, "df.residual");
                let fam_name = lookup_named_list_elem(Some(obj), "family")
                    .and_then(|f| lookup_named_list_elem(Some(f), "family"))
                    .and_then(as_chr_slice)
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let use_z = is_glm && matches!(fam_name.as_str(), "binomial" | "poisson");
                let alpha_hi = f64::midpoint(1.0, level);
                let crit = if use_z {
                    qnorm(alpha_hi, 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
                } else {
                    qt_dist(
                        alpha_hi,
                        usize_f64(df_res),
                        None,
                        TailSide::Lower,
                        ProbScale::Linear,
                    )
                };
                let nr = ctab.rows;
                let mut lwr = Vec::with_capacity(nr);
                let mut upr = Vec::with_capacity(nr);
                for r in 0..nr {
                    let est = ctab.get(r, 0);
                    let se = ctab.get(r, 1);
                    lwr.push(crit.mul_add(-se, est));
                    upr.push(crit.mul_add(se, est));
                }
                let mut flat = Vec::with_capacity(nr.saturating_mul(2));
                flat.extend(lwr);
                flat.extend(upr);
                let ci_mat = dense_with_data(nr, 2, flat);
                let rn = lookup_named_list_elem(Some(&sum), "coefficients")
                    .and_then(RVal::attrs)
                    .and_then(|a| a.dimnames.as_ref())
                    .and_then(|dn| dn.first())
                    .cloned()
                    .flatten();
                let lo_pct = format!("{:.1} %", (1.0 - alpha_hi) * 100.0);
                let hi_pct = format!("{:.1} %", alpha_hi * 100.0);
                Ok(EvalOutput::vis(dense_to_rval(
                    &ci_mat,
                    Some(vec![rn, Some(vec![Some(lo_pct), Some(hi_pct)])]),
                )))
            }
            "predict" => self.eval_predict_lm_call(&args, env_id, warns),
            "logLik" => Ok(EvalOutput::vis(Self::compute_log_lik(obj)?)),
            "print.logLik" => {
                let ll = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = to_dbl_vec(&ll, warns)
                    .ok()
                    .and_then(|v| v.first().copied())
                    .map_or(f64::NAN, RDouble::to_f64);
                let df = ll
                    .attrs()
                    .and_then(|a| a.custom.get("df"))
                    .and_then(|v| to_dbl_vec(v, warns).ok())
                    .and_then(|v| v.first().copied())
                    .map_or(0.0, RDouble::to_f64);
                let _ = writeln!(self.stdout, "'log Lik.' {val:.4} (df={df:.0})");
                Ok(EvalOutput::invis(ll))
            }
            "AIC" | "BIC" => {
                let is_bic = name == "BIC";
                let k_pen = opt_dbl_arg(&args, "k", usize::MAX, 2.0, warns)?
                    .first()
                    .copied()
                    .map_or(2.0, RDouble::to_f64);
                let models: Vec<&RVal> = args
                    .iter()
                    .filter(|(t, _)| t.as_deref() != Some("k"))
                    .map(|(_, v)| v)
                    .collect();
                if models.len() == 1 {
                    let m = models.first().copied().unwrap_or(&RVal::Null);
                    let (ic, _) = Self::compute_ic_one(m, is_bic, k_pen)?;
                    return Ok(EvalOutput::vis(RVal::scalar_dbl(ic)));
                }
                let mut dfs = Vec::with_capacity(models.len());
                let mut ics = Vec::with_capacity(models.len());
                for m in &models {
                    let (ic, df) = Self::compute_ic_one(m, is_bic, k_pen)?;
                    dfs.push(RDouble::from_f64(df));
                    ics.push(ic);
                }
                let rn = RowNamesStorage::CompactAuto(RowCount::new(models.len()));
                Ok(EvalOutput::vis(build_data_frame_rval(
                    vec![RVal::dbl_vec(dfs), RVal::dbl_vec(ics)],
                    vec!["df".to_owned(), name.to_owned()],
                    &rn,
                    None,
                )))
            }
            "hatvalues" => {
                let qr_obj = lookup_named_list_elem(Some(obj), "qr")
                    .ok_or_else(|| rt_err("missing qr in model"))?;
                let hat = lookup_named_list_elem(Some(qr_obj), "hat")
                    .cloned()
                    .unwrap_or_else(|| RVal::dbl_vec(Vec::new()));
                Ok(EvalOutput::vis(hat))
            }
            "rstandard" | "rstudent" | "cooks.distance" => {
                Ok(EvalOutput::vis(Self::compute_lm_influence_stat(obj, name)?))
            }
            "anova" | "anova.lm" | "anova.glm" => Ok(EvalOutput::vis(Self::compute_anova(&args)?)),
            _ => {
                // "print.anova"
                let tbl = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let mut as_df = tbl.clone();
                let mut dummy = 0_u64;
                let _ = as_df
                    .attrs_mut(&mut dummy)
                    .map(|a| a.class = Some(vec!["data.frame".to_owned()]));
                let _ = self.eval_print(as_df, env_id)?;
                Ok(EvalOutput::invis(tbl))
            }
        }
    }

    /// Computes S3 `"logLik"` with `"df"` and `"nobs"` attributes for `"lm"` and `"glm"` objects.
    ///
    /// # Arguments
    /// * `obj` - Fitted `"lm"` or `"glm"` object [`RVal`].
    ///
    /// # Returns
    /// S3 `"logLik"` scalar [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `obj` is not a fitted `"lm"`/`"glm"` model.
    fn compute_log_lik(obj: &RVal) -> RookResult<RVal> {
        let rank = model_usize_field(obj, "rank");
        if inherits_s3(obj, "glm") {
            let fam_name = lookup_named_list_elem(Some(obj), "family")
                .and_then(|f| lookup_named_list_elem(Some(f), "family"))
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            let extra_scale = usize::from(matches!(fam_name.as_str(), "gaussian" | "Gamma"));
            let df_ll = usize_f64(rank.saturating_add(extra_scale));
            let aic_d = lookup_named_list_elem(Some(obj), "aic")
                .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
                .and_then(|v| v.first().copied())
                .unwrap_or(RDouble::NA);
            let ll = if aic_d.is_na_or_nan() {
                RDouble::NA
            } else {
                RDouble::from_f64(0.5_f64.mul_add(-aic_d.to_f64(), df_ll))
            };
            let nobs = model_f64_field(obj, "prior.weights")
                .into_iter()
                .filter(|&w| w > 0.0)
                .count();
            return Ok(Self::wrap_log_lik_rval(ll, df_ll, nobs));
        }
        let resids = model_f64_field(obj, "residuals");
        let weights = model_f64_field(obj, "weights");
        if resids.is_empty() {
            return Err(rt_err("object is not a fitted 'lm' or 'glm' model"));
        }
        let n_eff = if weights.is_empty() {
            resids.len()
        } else {
            weights.iter().filter(|&&w| w > 0.0).count()
        };
        let rss: f64 = (0..resids.len())
            .map(|i| {
                let e = resids.get(i).copied().unwrap_or(0.0);
                let w = weights.get(i).copied().unwrap_or(1.0);
                w * e * e
            })
            .sum();
        let log_w: f64 = weights.iter().filter(|&&w| w > 0.0).map(|w| w.ln()).sum();
        let nf = usize_f64(n_eff);
        let log_term = (2.0 * core::f64::consts::PI).ln() + 1.0 - nf.ln() + rss.max(1e-300).ln();
        let ll_val = 0.5 * nf.mul_add(-log_term, log_w);
        let df_ll = usize_f64(rank.saturating_add(1));
        Ok(Self::wrap_log_lik_rval(
            RDouble::from_f64(ll_val),
            df_ll,
            n_eff,
        ))
    }

    /// Attaches `"df"`, `"nobs"`, and `class = "logLik"` onto a scalar log-likelihood [`RDouble`].
    ///
    /// # Arguments
    /// * `ll` - Log-likelihood scalar [`RDouble`].
    /// * `df` - Effective parameter count (`rank + scale_params`).
    /// * `nobs` - Positive-weight observation count.
    ///
    /// # Returns
    /// S3 `"logLik"` scalar [`RVal`].
    #[must_use]
    fn wrap_log_lik_rval(ll: RDouble, df: f64, nobs: usize) -> RVal {
        let mut custom = BTreeMap::new();
        custom.insert("df".to_owned(), RVal::scalar_dbl(RDouble::from_f64(df)));
        custom.insert(
            "nobs".to_owned(),
            RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(nobs).unwrap_or(0))),
        );
        RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(vec![ll]),
            RAttrs {
                class: Some(vec!["logLik".to_owned()]),
                custom,
                ..RAttrs::default()
            },
        )))
    }

    /// Computes `(IC_value, df)` for `AIC` (`is_bic = false`) or `BIC` (`is_bic = true`).
    ///
    /// # Arguments
    /// * `obj` - Fitted model or `"logLik"` [`RVal`].
    /// * `is_bic` - `true` for `BIC` ($\ln(n)$ penalty), `false` for `AIC` (`k_pen` penalty).
    /// * `k_pen` - Penalty per parameter for `AIC` (`default: 2.0`).
    ///
    /// # Returns
    /// `(information_criterion, df)`.
    ///
    /// # Errors
    /// Propagates [`Self::compute_log_lik`] errors.
    fn compute_ic_one(obj: &RVal, is_bic: bool, k_pen: f64) -> RookResult<(RDouble, f64)> {
        let ll_rval = if inherits_s3(obj, "logLik") {
            obj.clone()
        } else {
            Self::compute_log_lik(obj)?
        };
        let ll = to_dbl_vec(&ll_rval, &mut Vec::new())?
            .first()
            .copied()
            .unwrap_or(RDouble::NA);
        let df = ll_rval
            .attrs()
            .and_then(|a| a.custom.get("df"))
            .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
            .and_then(|v| v.first().copied())
            .map_or(0.0, RDouble::to_f64);
        let nobs = ll_rval
            .attrs()
            .and_then(|a| a.custom.get("nobs"))
            .and_then(|v| to_int_vec(v, &mut Vec::new()).ok())
            .and_then(|v| v.first().copied())
            .and_then(RInteger::to_finite_i32)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(1);
        if ll.is_na_or_nan() {
            return Ok((RDouble::NA, df));
        }
        let mult = if is_bic { usize_f64(nobs).ln() } else { k_pen };
        Ok((RDouble::from_f64(mult.mul_add(df, -2.0 * ll.to_f64())), df))
    }

    /// Computes `rstandard`, `rstudent`, or `cooks.distance` from a fitted `"lm"` / `"glm"` object.
    ///
    /// # Arguments
    /// * `obj` - Fitted model [`RVal`].
    /// * `kind` - `"rstandard"`, `"rstudent"`, or `"cooks.distance"`.
    ///
    /// # Returns
    /// Diagnostic `double` vector [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `obj` lacks `"qr"`.
    fn compute_lm_influence_stat(obj: &RVal, kind: &str) -> RookResult<RVal> {
        let resids = model_f64_field(obj, "residuals");
        let weights = model_f64_field(obj, "weights");
        let rank = model_usize_field(obj, "rank");
        let df_res = model_usize_field(obj, "df.residual");
        let qr_obj =
            lookup_named_list_elem(Some(obj), "qr").ok_or_else(|| rt_err("missing qr in model"))?;
        let hat = model_f64_field(qr_obj, "hat");
        let n = resids.len();
        let rss: f64 = (0..n)
            .map(|i| {
                let e = resids.get(i).copied().unwrap_or(0.0);
                let w = weights.get(i).copied().unwrap_or(1.0);
                w * e * e
            })
            .sum();
        let s2 = if df_res > 0 {
            rss / usize_f64(df_res)
        } else {
            f64::NAN
        };
        let sigma = s2.sqrt();
        let p_f = usize_f64(rank.max(1));

        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let ei = resids.get(i).copied().unwrap_or(0.0);
            let wi = weights.get(i).copied().unwrap_or(1.0);
            let hi = hat.get(i).copied().unwrap_or(0.0);
            let one_m_h = (1.0 - hi).max(0.0);
            let e_tilde = wi.sqrt() * ei;
            let val = if one_m_h <= 1e-14 {
                f64::NAN
            } else {
                match kind {
                    "rstandard" => e_tilde / (sigma * one_m_h.sqrt()),
                    "rstudent" => {
                        if df_res <= 1 {
                            f64::NAN
                        } else {
                            let s2_i = ((rss - (e_tilde * e_tilde) / one_m_h).max(0.0))
                                / usize_f64(df_res.saturating_sub(1));
                            e_tilde / (s2_i.sqrt() * one_m_h.sqrt())
                        }
                    }
                    _ => {
                        // "cooks.distance"
                        let e_sq = e_tilde * e_tilde;
                        let h_den = one_m_h * one_m_h;
                        (e_sq / (p_f * s2)) * (hi / h_den)
                    }
                }
            };
            out.push(if val.is_nan() {
                RDouble::NAN
            } else {
                RDouble::from_f64(val)
            });
        }
        Ok(RVal::dbl_vec(out))
    }

    /// Computes Type-I sequential `anova(fit)` or nested multi-model `anova(fit1, fit2, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` model arguments.
    ///
    /// # Returns
    /// S3 `c("anova", "data.frame")` table [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if no model is supplied or `"qr"` is missing.
    #[allow(clippy::too_many_lines)]
    fn compute_anova(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
        let models: Vec<&RVal> = args.iter().map(|(_, v)| v).collect();
        let Some(&first) = models.first() else {
            return Err(rt_err("argument \"object\" is missing, with no default"));
        };
        if models.len() > 1 {
            let mut res_dfs = Vec::with_capacity(models.len());
            let mut rss_vec = Vec::with_capacity(models.len());
            let mut df_diffs = Vec::with_capacity(models.len());
            let mut ss_diffs = Vec::with_capacity(models.len());
            let mut f_vals = Vec::with_capacity(models.len());
            let mut p_vals = Vec::with_capacity(models.len());

            // Use the finest (minimum residual df) model's MSE as denominator in nested F-tests!
            let mut min_df = usize::MAX;
            let mut fine_mse = f64::NAN;
            for &m in &models {
                let dfr = model_usize_field(m, "df.residual");
                let rss = Self::extract_rss_or_dev(m);
                if dfr > 0 && dfr < min_df {
                    min_df = dfr;
                    fine_mse = rss / usize_f64(dfr);
                }
            }

            let mut prev_df: Option<usize> = None;
            let mut prev_rss: Option<f64> = None;
            for &m in &models {
                let dfr = model_usize_field(m, "df.residual");
                let rss = Self::extract_rss_or_dev(m);
                res_dfs.push(RDouble::from_f64(usize_f64(dfr)));
                rss_vec.push(RDouble::from_f64(rss));
                if let (Some(pd), Some(pr)) = (prev_df, prev_rss) {
                    let dd = usize_f64(pd) - usize_f64(dfr);
                    let ds = pr - rss;
                    df_diffs.push(RDouble::from_f64(dd));
                    ss_diffs.push(RDouble::from_f64(ds));
                    if dd > 0.0 && fine_mse > 0.0 {
                        let fv = (ds.max(0.0) / dd) / fine_mse;
                        let pv = pf_dist(
                            fv,
                            dd,
                            usize_f64(min_df),
                            None,
                            TailSide::Upper,
                            ProbScale::Linear,
                        );
                        f_vals.push(RDouble::from_f64(fv));
                        p_vals.push(RDouble::from_f64(pv));
                    } else {
                        f_vals.push(RDouble::NA);
                        p_vals.push(RDouble::NA);
                    }
                } else {
                    df_diffs.push(RDouble::NA);
                    ss_diffs.push(RDouble::NA);
                    f_vals.push(RDouble::NA);
                    p_vals.push(RDouble::NA);
                }
                prev_df = Some(dfr);
                prev_rss = Some(rss);
            }
            let rn = RowNamesStorage::CompactAuto(RowCount::new(models.len()));
            return Ok(build_data_frame_rval(
                vec![
                    RVal::dbl_vec(res_dfs),
                    RVal::dbl_vec(rss_vec),
                    RVal::dbl_vec(df_diffs),
                    RVal::dbl_vec(ss_diffs),
                    RVal::dbl_vec(f_vals),
                    RVal::dbl_vec(p_vals),
                ],
                vec![
                    "Res.Df".to_owned(),
                    "RSS".to_owned(),
                    "Df".to_owned(),
                    "Sum of Sq".to_owned(),
                    "F".to_owned(),
                    "Pr(>F)".to_owned(),
                ],
                &rn,
                Some(vec!["anova".to_owned(), "data.frame".to_owned()]),
            ));
        }

        // Single-model sequential Type-I ANOVA table via orthonormal QR effects!
        let mut warns = Vec::new();
        let effects = model_f64_field(first, "effects");
        let rank = model_usize_field(first, "rank");
        let df_res = model_usize_field(first, "df.residual");
        let rss = Self::extract_rss_or_dev(first);
        let qr_obj = lookup_named_list_elem(Some(first), "qr")
            .ok_or_else(|| rt_err("missing qr in model for anova()"))?;
        let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .map_or_default(|v| {
                v.into_iter()
                    .filter_map(RInteger::to_finite_i32)
                    .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                    .collect()
            });
        let assign: Vec<i32> = lookup_named_list_elem(Some(first), "assign")
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .map_or_default(|v| v.into_iter().filter_map(RInteger::to_finite_i32).collect());
        let term_labels: Vec<String> = lookup_named_list_elem(Some(first), "terms")
            .and_then(RVal::attrs)
            .and_then(|a| a.custom.get("term.labels"))
            .and_then(|v| to_chr_vec(v).ok())
            .map_or_default(|v| v.into_iter().flatten().collect());

        let n_terms = term_labels.len();
        let mut term_df = vec![0_usize; n_terms];
        let mut term_ss = vec![0.0_f64; n_terms];
        for j in 0..rank {
            let orig_col = piv.get(j).copied().unwrap_or(j);
            let asgn_code = assign.get(orig_col).copied().unwrap_or(0);
            if asgn_code >= 1 {
                let tidx = usize::try_from(asgn_code.saturating_sub(1)).unwrap_or(0);
                let eff = effects.get(j).copied().unwrap_or(0.0);
                let _ = term_df.get_mut(tidx).map(|d| *d = d.saturating_add(1));
                let _ = term_ss.get_mut(tidx).map(|s| *s = eff.mul_add(eff, *s));
            }
        }
        let mse = if df_res > 0 {
            rss / usize_f64(df_res)
        } else {
            f64::NAN
        };
        let mut dfs = Vec::with_capacity(n_terms.saturating_add(1));
        let mut ssqs = Vec::with_capacity(n_terms.saturating_add(1));
        let mut msqs = Vec::with_capacity(n_terms.saturating_add(1));
        let mut fvals = Vec::with_capacity(n_terms.saturating_add(1));
        let mut pvals = Vec::with_capacity(n_terms.saturating_add(1));
        let mut row_names = Vec::with_capacity(n_terms.saturating_add(1));

        for ((lbl, d), ss) in term_labels.into_iter().zip(term_df).zip(term_ss) {
            let df_f = usize_f64(d);
            let ms = if d > 0 { ss / df_f } else { 0.0 };
            dfs.push(RInteger::from_raw_abi(i32::try_from(d).unwrap_or(0)));
            ssqs.push(RDouble::from_f64(ss));
            msqs.push(RDouble::from_f64(ms));
            if d > 0 && df_res > 0 && mse > 0.0 {
                let fv = ms / mse;
                let pv = pf_dist(
                    fv,
                    df_f,
                    usize_f64(df_res),
                    None,
                    TailSide::Upper,
                    ProbScale::Linear,
                );
                fvals.push(RDouble::from_f64(fv));
                pvals.push(RDouble::from_f64(pv));
            } else {
                fvals.push(RDouble::NA);
                pvals.push(RDouble::NA);
            }
            row_names.push(lbl);
        }
        dfs.push(RInteger::from_raw_abi(i32::try_from(df_res).unwrap_or(0)));
        ssqs.push(RDouble::from_f64(rss));
        msqs.push(RDouble::from_f64(if df_res > 0 { mse } else { f64::NAN }));
        fvals.push(RDouble::NA);
        pvals.push(RDouble::NA);
        row_names.push("Residuals".to_owned());

        let rn = RowNamesStorage::ExplicitChr(row_names);
        Ok(build_data_frame_rval(
            vec![
                RVal::int_vec(dfs),
                RVal::dbl_vec(ssqs),
                RVal::dbl_vec(msqs),
                RVal::dbl_vec(fvals),
                RVal::dbl_vec(pvals),
            ],
            vec![
                "Df".to_owned(),
                "Sum Sq".to_owned(),
                "Mean Sq".to_owned(),
                "F value".to_owned(),
                "Pr(>F)".to_owned(),
            ],
            &rn,
            Some(vec!["anova".to_owned(), "data.frame".to_owned()]),
        ))
    }

    /// Extracts residual deviance (for `"glm"`) or weighted RSS (for `"lm"`).
    ///
    /// # Arguments
    /// * `model` - Fitted `"lm"` or `"glm"` list [`RVal`].
    ///
    /// # Returns
    /// Non-negative residual deviance or weighted RSS.
    #[must_use]
    fn extract_rss_or_dev(model: &RVal) -> f64 {
        if let Some(d) = model_f64_field(model, "deviance").first().copied() {
            return d;
        }
        let resids = model_f64_field(model, "residuals");
        let weights = model_f64_field(model, "weights");
        (0..resids.len())
            .map(|i| {
                let e = resids.get(i).copied().unwrap_or(0.0);
                let w = weights.get(i).copied().unwrap_or(1.0);
                w * e * e
            })
            .sum()
    }
}
