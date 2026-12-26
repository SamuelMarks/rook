// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Factor contrasts (`contr.*`), `na.*`, `model.frame`, and `model.matrix`.

use super::formula::{TermsSpec, coerce_to_formula, coerce_to_one_sided_formula};
use super::{
    apply_na_action, extract_data_col_names, lookup_named_list_elem, package_design_matrix_rval,
    usize_f64,
};
use crate::stats_builtins::{arg_opt, as_chr_slice, opt_bool_arg, opt_dbl_arg, req_arg};
use crate::stats_numerics::dense_with_data;
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::arrays::rval_to_dense;
use rook_eval_core::coerce::{to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, column_obs_len,
    data_frame_dims, is_data_frame,
};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_eval_data::dataframe::subset_single_data_frame;
use rook_eval_data::relational::{
    FactorParts, coerce_to_factor_parts, extract_factor_parts, is_factor_rval,
};
use rook_rt_linalg::DenseMatrix;
use std::rc::Rc;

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
    if k == 0 || base_1 == 0 || base_1 > k {
        return Err(rt_err(
            "invalid number of levels or 'base' in contr.treatment",
        ));
    }
    if !contrasts || k == 1 {
        let mut mat = vec![0.0_f64; k.saturating_mul(k)];
        for i in 0..k {
            let _ = mat
                .get_mut(i.saturating_mul(k).saturating_add(i))
                .map(|s| *s = 1.0);
        }
        return Ok((k, k, mat, levels.to_vec()));
    }
    let (base0, ncols) = (base_1.saturating_sub(1), k.saturating_sub(1));
    let (mut mat, mut col_labels, mut out_c) = (
        vec![0.0_f64; k.saturating_mul(ncols)],
        Vec::with_capacity(ncols),
        0_usize,
    );
    for lvl_i in 0..k {
        if lvl_i != base0 {
            let _ = mat
                .get_mut(out_c.saturating_mul(k).saturating_add(lvl_i))
                .map(|s| *s = 1.0);
            col_labels.push(levels.get(lvl_i).cloned().unwrap_or_default());
            out_c = out_c.saturating_add(1);
        }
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
    let (mut mat, mut col_labels) = (
        vec![0.0_f64; k.saturating_mul(ncols)],
        Vec::with_capacity(ncols),
    );
    for c in 0..ncols {
        let _ = mat
            .get_mut(c.saturating_mul(k).saturating_add(c))
            .map(|s| *s = 1.0);
        let _ = mat
            .get_mut(c.saturating_mul(k).saturating_add(ncols))
            .map(|s| *s = -1.0);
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
    let (mut mat, mut col_labels) = (
        vec![0.0_f64; k.saturating_mul(ncols)],
        Vec::with_capacity(ncols),
    );
    for c in 0..ncols {
        for r in 0..=c {
            let _ = mat
                .get_mut(c.saturating_mul(k).saturating_add(r))
                .map(|s| *s = -1.0);
        }
        let pos_idx = c.saturating_mul(k).saturating_add(c.saturating_add(1));
        let _ = mat
            .get_mut(pos_idx)
            .map(|s| *s = usize_f64(c.saturating_add(1)));
        col_labels.push(c.saturating_add(1).to_string());
    }
    Ok((k, ncols, mat, col_labels))
}

/// Evaluates `contr.poly(n, scores = 1:n, contrasts = TRUE)` orthogonal polynomial contrasts.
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
    if k < 2 || scores.len() != k {
        return Err(rt_err("invalid levels or scores in contr.poly"));
    }
    let mean_s = scores.iter().copied().sum::<f64>() / usize_f64(k);
    let centered: Vec<f64> = scores.iter().map(|&s| s - mean_s).collect();
    let mut basis: Vec<Vec<f64>> = vec![vec![1.0 / usize_f64(k).sqrt(); k]];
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
    let (mut mat, mut labels) = (
        vec![0.0_f64; k.saturating_mul(ncols)],
        Vec::with_capacity(ncols),
    );
    let std_names = [".L", ".Q", ".C"];
    for (c, col_vec) in basis.into_iter().skip(1).enumerate() {
        for (r, val) in col_vec.into_iter().enumerate() {
            let _ = mat
                .get_mut(c.saturating_mul(k).saturating_add(r))
                .map(|s| *s = val);
        }
        labels.push(
            std_names
                .get(c)
                .map_or_else(|| format!("^{}", c.saturating_add(1)), |&s| s.to_owned()),
        );
    }
    Ok((k, ncols, mat, labels))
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
    let dn = vec![
        Some(row_labels.iter().cloned().map(Some).collect()),
        Some(col_labels.into_iter().map(Some).collect()),
    ];
    let attrs = RAttrs {
        dim: Some(vec![k, ncols]),
        dimnames: Some(dn),
        ..RAttrs::default()
    };
    let storage = AtomicStorage::Double(data.into_iter().map(RDouble::from_f64).collect());
    RVal::Atomic(Rc::new(VecBox::with_no_na(storage, attrs, true)))
}

/// Expanded design columns `(names, cols)` for a single RHS variable.
struct VarDesignBlock {
    /// Column labels (prefixed with variable label for factors).
    names: Vec<String>,
    /// Column data vectors (each of length `n_obs`).
    cols: Vec<Vec<f64>>,
}

/// Resolves an explicit contrast matrix or contrast-function name for `levels`.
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
            "contr.poly" => build_contr_poly(
                levels,
                &(1..=levels.len()).map(usize_f64).collect::<Vec<_>>(),
                true,
            ),
            other => Err(rt_err(format!("unknown contrast function '{other}'"))),
        };
    }
    let mat = rval_to_dense(spec, &mut Vec::new())?;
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
    if is_factor_rval(col_val) || col_val.typeof_str() == "character" {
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
        return Ok(VarDesignBlock {
            names: clbls
                .into_iter()
                .map(|l| format!("{var_label}{l}"))
                .collect(),
            cols,
        });
    }

    let dbls = to_dbl_vec(col_val, &mut Vec::new())?;
    if let Some(dims) = col_val.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
    {
        let (nr, nc) = (
            dims.first().copied().unwrap_or(0),
            dims.get(1).copied().unwrap_or(0),
        );
        let sub_cn = col_val
            .attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(1))
            .cloned()
            .flatten();
        let (mut cols, mut names) = (Vec::with_capacity(nc), Vec::with_capacity(nc));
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
        return Ok(VarDesignBlock { names, cols });
    }
    Ok(VarDesignBlock {
        names: vec![var_label.to_owned()],
        cols: vec![dbls.into_iter().take(n_obs).map(RDouble::to_f64).collect()],
    })
}

/// Builds `(DenseMatrix, colnames, assign_vec)` design matrix from a [`TermsSpec`] and `model.frame`.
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
    let (mut out_cols, mut out_names, mut assign) = (Vec::new(), Vec::new(), Vec::new());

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

        let (mut acc_names, mut acc_cols) = (vec![String::new()], vec![vec![1.0_f64; n_obs]]);
        for blk in blocks {
            let mut next_names =
                Vec::with_capacity(acc_names.len().saturating_mul(blk.names.len()));
            let mut next_cols = Vec::with_capacity(acc_cols.len().saturating_mul(blk.cols.len()));
            for (bn, bc) in blk.names.iter().zip(blk.cols.iter()) {
                for (an, ac) in acc_names.iter().zip(acc_cols.iter()) {
                    next_names.push(if an.is_empty() {
                        bn.clone()
                    } else {
                        format!("{an}:{bn}")
                    });
                    next_cols.push(ac.iter().zip(bc.iter()).map(|(&a, &b)| a * b).collect());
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
    Ok((dense_with_data(n_obs, ncols, flat), out_names, assign))
}

/// Evaluates `model.frame(formula, data = NULL, subset = NULL, na.action = na.omit, weights, offset)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Constructed `model.frame` `data.frame` [`RVal`] with `"terms"` attribute.
///
/// # Errors
/// Propagates formula evaluation, length mismatch, or `na.fail` errors.
pub fn build_model_frame_rval(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    Ok(build_model_frame_and_spec(vm, args, env_id)?.0)
}

/// Appends `(offset)` and `(weights)` columns onto evaluated `model.frame` columns.
///
/// # Arguments
/// * `spec` - Parsed [`TermsSpec`].
/// * `args` - Evaluated `model.frame` arguments.
/// * `n_obs` - Observation count.
/// * `cols` - Mutable evaluated column list.
/// * `col_names` - Mutable column name list.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates offset/weight coercion or length mismatch errors.
fn append_offset_and_weights(
    spec: &TermsSpec,
    args: &[(Option<String>, RVal)],
    n_obs: usize,
    cols: &mut Vec<RVal>,
    col_names: &mut Vec<String>,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    let (mut total_offset, mut has_offset) = (vec![0.0_f64; n_obs], false);
    for &ovi in &spec.offset_vars {
        has_offset = true;
        let olbl = spec.rhs_var_labels.get(ovi).map_or("", String::as_str);
        let pos = col_names.iter().position(|n| n == olbl).unwrap_or(0);
        for (slot, d) in total_offset
            .iter_mut()
            .zip(to_dbl_vec(cols.get(pos).unwrap_or(&RVal::Null), warns)?)
        {
            *slot += d.to_f64();
        }
    }
    if let Some(off_arg) =
        arg_opt(args, "offset", usize::MAX).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        has_offset = true;
        let od = to_dbl_vec(off_arg, warns)?;
        if od.len() != n_obs {
            return Err(rt_err(
                "number of offsets must equal number of observations",
            ));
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
    if let Some(w_arg) =
        arg_opt(args, "weights", usize::MAX).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let wd = to_dbl_vec(w_arg, warns)?;
        if wd.len() != n_obs {
            return Err(rt_err(
                "number of weights must equal number of observations",
            ));
        }
        cols.push(RVal::dbl_vec(wd));
        col_names.push("(weights)".to_owned());
    }
    Ok(())
}

/// Evaluates `model.frame` and returns both `(clean_df, parsed_terms_spec)` without re-parsing.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// `(model_frame_rval, terms_spec)`.
///
/// # Errors
/// Propagates formula evaluation, length mismatch, or `na.fail` errors.
pub fn build_model_frame_and_spec(
    vm: &mut Vm,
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
        let spec = TermsSpec::parse_formula(&f_val, &extract_data_col_names(Some(f_arg)), env_id)?;
        return Ok((f_arg.clone(), spec));
    }
    let f_val = coerce_to_formula(f_arg, env_id)?;
    let data_opt = arg_opt(args, "data", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let spec = TermsSpec::parse_formula(&f_val, &extract_data_col_names(data_opt), env_id)?;
    let eval_env = data_opt.map_or(spec.formula_env, |dv| {
        vm.populate_data_mask_env(dv, spec.formula_env)
    });

    let (mut cols, mut col_names) = (Vec::new(), Vec::new());
    if let (Some(re), Some(rl)) = (&spec.response_expr, &spec.response_label) {
        cols.push(vm.eval_expr(re, eval_env)?.value);
        col_names.push(rl.clone());
    }
    for (ve, vl) in spec.rhs_var_exprs.iter().zip(spec.rhs_var_labels.iter()) {
        if !col_names.contains(vl) {
            cols.push(vm.eval_expr(ve, eval_env)?.value);
            col_names.push(vl.clone());
        }
    }
    let n_obs = cols.first().map_or_else(
        || data_opt.and_then(data_frame_dims).map_or(0, |(r, _)| r),
        column_obs_len,
    );
    if cols.iter().any(|c| column_obs_len(c) != n_obs) {
        return Err(rt_err("variable lengths differ in model.frame").into());
    }

    let mut warns = Vec::new();
    append_offset_and_weights(&spec, args, n_obs, &mut cols, &mut col_names, &mut warns)?;
    vm.flush_warnings(warns, env_id)?;

    let mut df = build_data_frame_rval(
        cols,
        col_names,
        &RowNamesStorage::CompactAuto(RowCount::new(n_obs)),
        None,
    );
    if let Some(sub_arg) =
        arg_opt(args, "subset", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let sub_args = [
            (None, df),
            (None, sub_arg.clone()),
            (None, RVal::MissingArg),
            (Some("drop".to_owned()), RVal::scalar_bool(false)),
        ];
        df = subset_single_data_frame(vm, &sub_args)?;
    }

    let na_mode = match arg_opt(args, "na.action", 3) {
        Some(RVal::Builtin(b)) if matches!(b.as_str(), "na.omit" | "na.fail" | "na.pass") => {
            b.as_str()
        }
        Some(v) if as_chr_slice(v).is_some() => {
            match as_chr_slice(v)
                .and_then(|c| c.first())
                .cloned()
                .flatten()
                .unwrap_or_default()
                .as_str()
            {
                "na.fail" => "na.fail",
                "na.pass" => "na.pass",
                _ => "na.omit",
            }
        }
        _ => "na.omit",
    };
    let mut clean_df = apply_na_action(vm, &df, na_mode)?;
    let terms_rval = spec.to_terms_rval(&f_val);
    let mut dummy = 0_u64;
    let _ = clean_df
        .attrs_mut(&mut dummy)
        .map(|a| a.custom.insert("terms".to_owned(), terms_rval));
    Ok((clean_df, spec))
}

/// Evaluates `contr.treatment`, `contr.sum`, `contr.helmert`, `contr.poly`, `contrasts`, and `contrasts<-`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Contrast builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates level or contrast validation errors.
fn eval_contrast_builtin(
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "contr.treatment" => {
            let levels = parse_contrast_levels(req_arg(args, "n", 0)?, warns)?;
            let base_f = opt_dbl_arg(args, "base", 1, 1.0, warns)?
                .first()
                .copied()
                .map_or(1.0, RDouble::to_f64);
            let base_1 = format!("{base_f:.0}").parse::<usize>().unwrap_or(0);
            let contr = opt_bool_arg(vm, args, "contrasts", 2, true)?;
            let (k, nc, mat, clbls) = build_contr_treatment(&levels, base_1, contr)?;
            Ok(EvalOutput::vis(contrast_matrix_rval(
                k, nc, mat, &levels, clbls,
            )))
        }
        "contr.sum" | "contr.helmert" => {
            let levels = parse_contrast_levels(req_arg(args, "n", 0)?, warns)?;
            let contr = opt_bool_arg(vm, args, "contrasts", 1, true)?;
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
            let levels = parse_contrast_levels(req_arg(args, "n", 0)?, warns)?;
            let scores: Vec<f64> = match arg_opt(args, "scores", 1)
                .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            {
                Some(sv) => to_dbl_vec(sv, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect(),
                None => (1..=levels.len()).map(usize_f64).collect(),
            };
            let contr = opt_bool_arg(vm, args, "contrasts", 2, true)?;
            let (k, nc, mat, clbls) = build_contr_poly(&levels, &scores, contr)?;
            Ok(EvalOutput::vis(contrast_matrix_rval(
                k, nc, mat, &levels, clbls,
            )))
        }
        "contrasts" => {
            let x = req_arg(args, "x", 0)?;
            let contr = opt_bool_arg(vm, args, "contrasts", 1, true)?;
            if let Some(existing) = x.attrs().and_then(|a| a.custom.get("contrasts"))
                && contr
            {
                return Ok(EvalOutput::vis(existing.clone()));
            }
            let fp =
                extract_factor_parts(x).ok_or_else(|| rt_err("contrasts apply only to factors"))?;
            let (k, nc, mat, clbls) = if fp.is_ordered && contr && fp.levels.len() >= 2 {
                build_default_contr_poly(&fp.levels)
            } else {
                build_contr_treatment(&fp.levels, 1, contr)?
            };
            Ok(EvalOutput::vis(contrast_matrix_rval(
                k, nc, mat, &fp.levels, clbls,
            )))
        }
        _ => {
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
    }
}

/// Evaluates `na.*`, `model.frame`, `model.response/weights/offset`, `model.matrix`, and `contr.*`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates formula, `na.fail`, or contrast validation errors.
pub fn eval_contrasts_or_frame_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "na.omit" | "na.fail" | "na.pass" => Ok(EvalOutput::vis(apply_na_action(
            vm,
            req_arg(args, "object", 0)?,
            name,
        )?)),
        "model.frame" => Ok(EvalOutput::vis(build_model_frame_rval(vm, args, env_id)?)),
        "model.response" => {
            let data = req_arg(args, "data", 0)?;
            let lb =
                as_data_frame_list(data).ok_or_else(|| rt_err("'data' must be a model.frame"))?;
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
        "model.weights" => Ok(EvalOutput::vis(
            lookup_named_list_elem(
                Some(arg_opt(args, "x", 0).unwrap_or(&RVal::Null)),
                "(weights)",
            )
            .cloned()
            .unwrap_or(RVal::Null),
        )),
        "model.offset" => Ok(EvalOutput::vis(
            lookup_named_list_elem(
                Some(arg_opt(args, "x", 0).unwrap_or(&RVal::Null)),
                "(offset)",
            )
            .cloned()
            .unwrap_or(RVal::Null),
        )),
        "contr.treatment" | "contr.sum" | "contr.helmert" | "contr.poly" | "contrasts"
        | "contrasts<-" => eval_contrast_builtin(vm, name, args, warns),
        _ => {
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
                    let spec = TermsSpec::parse_formula(
                        &one_sided,
                        &extract_data_col_names(Some(mf)),
                        env_id,
                    )?;
                    return Ok(EvalOutput::vis(package_design_matrix_rval(
                        &spec, mf, None,
                    )?));
                }
            }
            let one_sided = coerce_to_one_sided_formula(obj, env_id)?;
            let contr_arg = arg_opt(args, "contrasts.arg", 2)
                .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
            let mut mf_args = vec![(Some("formula".to_owned()), one_sided)];
            if let Some(dv) = arg_opt(args, "data", 1) {
                mf_args.push((Some("data".to_owned()), dv.clone()));
            }
            let (mf, spec) = build_model_frame_and_spec(vm, &mf_args, env_id)?;
            Ok(EvalOutput::vis(package_design_matrix_rval(
                &spec, &mf, contr_arg,
            )?))
        }
    }
}
