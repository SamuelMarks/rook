// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Wilkinson-Rogers [`TermsSpec`] parser, algebraic expansion, `formula`, and `terms`.

use super::{extract_data_col_names, lookup_named_list_elem};
use crate::stats_builtins::{arg_opt, as_chr_slice, req_arg};
use rook_core::{FileId, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::format::deparse_val;
use rook_eval_core::lower_ast::parse_and_lower_r;
use rook_eval_core::value::{
    AtomicStorage, EvalOutput, FlowResult, LangCall, RAttrs, RVal, VecBox, rt_err,
};
use std::collections::BTreeSet;
use std::rc::Rc;

/// Strongly-typed Wilkinson-Rogers model formula specification (`terms.formula`).
#[derive(Debug, Clone, PartialEq)]
pub struct TermsSpec {
    /// Optional response expression (`Some(y)` for two-sided `y ~ ...`, `None` for `~ ...`).
    pub response_expr: Option<RVal>,
    /// Deparsed response label (`Some("y")` when `response_expr` is present).
    pub response_label: Option<String>,
    /// Unique predictor/offset expressions referenced on the RHS (in first-seen order).
    pub rhs_var_exprs: Vec<RVal>,
    /// Deparsed variable labels matching `rhs_var_exprs`.
    pub rhs_var_labels: Vec<String>,
    /// Expanded interaction terms (sorted unique indices into `rhs_var_exprs`).
    pub terms: Vec<Vec<usize>>,
    /// Indices into `rhs_var_exprs` representing `offset(...)` terms.
    pub offset_vars: Vec<usize>,
    /// Whether the model includes an `(Intercept)` column (`1` by default, `0` after `- 1` / `+ 0`).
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
        let (alg, rhs_var_exprs, rhs_var_labels, offset_vars) = {
            let mut builder = FormulaTermBuilder {
                data_cols,
                resp_label: resp_label.as_deref(),
                var_exprs: Vec::new(),
                var_labels: Vec::new(),
                offset_vars: Vec::new(),
            };
            let parsed = builder.eval_rhs(rhs_expr)?;
            (
                parsed,
                builder.var_exprs,
                builder.var_labels,
                builder.offset_vars,
            )
        };
        let mut sorted_terms: Vec<Vec<usize>> = alg.terms.into_iter().collect();
        sorted_terms.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        Ok(Self {
            response_expr: resp_opt,
            response_label: resp_label,
            rhs_var_exprs,
            rhs_var_labels,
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

    /// Attaches R `"terms"` attributes onto a `~` formula [`RVal`].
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
    /// Interns an atomic predictor expression (`x`, `I(x^2)`, `log(x)`), returning its index.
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

    /// Evaluates binary Wilkinson-Rogers operators `+`, `-`, `:`, `*`, and `^`.
    ///
    /// # Arguments
    /// * `op` - Operator name.
    /// * `lhs` - Left operand [`RVal`].
    /// * `rhs` - Right operand [`RVal`].
    ///
    /// # Returns
    /// `Some(FormulaAlgebra)` when `op` is a binary formula operator, `None` otherwise.
    ///
    /// # Errors
    /// Propagates invalid power `^k` or `.` expansion errors.
    fn try_eval_binary_rhs(
        &mut self,
        op: &str,
        lhs: &RVal,
        rhs: &RVal,
    ) -> RookResult<Option<FormulaAlgebra>> {
        let res = match op {
            "+" => {
                let mut a = self.eval_rhs(lhs)?;
                let b = self.eval_rhs(rhs)?;
                a.terms.extend(b.terms);
                if b.intercept.is_some() {
                    a.intercept = b.intercept;
                }
                a
            }
            "-" => {
                let mut a = self.eval_rhs(lhs)?;
                if let Some(num) = literal_zero_or_one(rhs) {
                    a.intercept = Some(num == 0);
                    return Ok(Some(a));
                }
                let b = self.eval_rhs(rhs)?;
                for t in &b.terms {
                    let _ = a.terms.remove(t);
                }
                a
            }
            ":" => {
                let a = self.eval_rhs(lhs)?;
                let b = self.eval_rhs(rhs)?;
                FormulaAlgebra {
                    terms: cross_term_sets(&a.terms, &b.terms),
                    intercept: None,
                }
            }
            "*" => {
                let a = self.eval_rhs(lhs)?;
                let b = self.eval_rhs(rhs)?;
                let mut terms = cross_term_sets(&a.terms, &b.terms);
                terms.extend(a.terms);
                terms.extend(b.terms);
                FormulaAlgebra {
                    terms,
                    intercept: b.intercept.or(a.intercept),
                }
            }
            "^" => {
                let base_alg = self.eval_rhs(base_or(lhs))?;
                let mut warns = Vec::new();
                let deg_i = to_int_vec(rhs, &mut warns)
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
                FormulaAlgebra {
                    terms: acc,
                    intercept: base_alg.intercept,
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(res))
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
                (_, [(_, lhs), (_, rhs)]) => {
                    if let Some(alg) = self.try_eval_binary_rhs(op, lhs, rhs)? {
                        return Ok(alg);
                    }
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

/// Identity helper returning `val` to keep match arm bindings explicit.
///
/// # Arguments
/// * `val` - Borrowed [`RVal`].
///
/// # Returns
/// `val`.
#[inline]
#[must_use]
const fn base_or(val: &RVal) -> &RVal {
    val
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

/// Coerces a formula call, character string, or `"terms"` carrier into an S3 `"formula"` [`LangCall`].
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
pub fn coerce_to_formula_call(obj: &RVal, env_id: u32) -> RookResult<Rc<LangCall>> {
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

/// Coerces a formula call, character string, or `"terms"` carrier into an S3 `"formula"` [`RVal`].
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
pub fn coerce_to_formula(obj: &RVal, env_id: u32) -> RookResult<RVal> {
    Ok(RVal::Call(coerce_to_formula_call(obj, env_id)?))
}

/// Coerces `obj` into a formula and strips any LHS response, returning a one-sided `~ rhs` [`RVal`].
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
pub(super) fn coerce_to_one_sided_formula(obj: &RVal, env_id: u32) -> RookResult<RVal> {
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

/// Evaluates `as.formula`, `formula`, `terms`, `terms.formula`, and `delete.response`.
///
/// # Arguments
/// * `name` - Formula/terms builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates formula coercion or expansion errors.
pub fn eval_formula_terms_builtin(
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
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
        _ => {
            let t_obj = req_arg(args, "termobj", 0)?;
            let one_sided = coerce_to_one_sided_formula(t_obj, env_id)?;
            let spec = TermsSpec::parse_formula(&one_sided, &[], env_id)?;
            Ok(EvalOutput::vis(spec.to_terms_rval(&one_sided)))
        }
    }
}
