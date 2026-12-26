// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Tabular `data.frame` constructors, zero-copy COW subsetting/subassignment, `rbind`/`cbind`,
//! display/summary methods, and NSE forms (`with`, `within`, `subset`, `transform`).

/// `cbind.data.frame`, `rbind.data.frame`, `head`/`tail`, `row.names<-`, and NSE special forms.
///
pub mod combine_transform;
/// `data.frame()`, `as.data.frame*()`, `make.names()`, `make.unique()`, and column recycling.
///
pub mod construct;
/// Tabular formatting (`print`, `format`, `str`), `summary*`, and `duplicated.data.frame`.
///
mod display_summary;
/// 1-D/2-D `[.data.frame`, `[[.data.frame`, `$.data.frame`, and single-owner COW `[<-`/`[[<-`/`$<-`.
///
pub mod subset_assign;

pub use self::combine_transform::{
    cbind_data_frame, eval_dataframe_nse_special, head_tail_data_frame, rbind_data_frame,
};
pub use self::construct::{coerce_as_data_frame, construct_data_frame, recycle_column_to_rows};
pub use self::display_summary::{
    format_data_frame_rval, format_df_column_cells, render_data_frame_for_print,
    render_str_data_frame, summary_data_frame_rval, summary_default_rval,
};
pub use self::subset_assign::{
    assign_column_in_place, dollar_data_frame, resolve_df_col_indices,
    subassign_single_data_frame_in_place, subset_double_data_frame, subset_single_data_frame,
};
pub use rook_eval_core::core_types::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, column_obs_len,
    data_frame_dims, is_data_frame, make_single_r_name, make_unique_vec,
};

use self::combine_transform::eval_row_names_set;
use self::construct::{eval_make_names, eval_make_unique};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_eval_core::coerce::{materialize_altrep_to_atomic, to_chr_vec, to_int_vec};
use rook_eval_core::value::{AtomicStorage, CompactSeqMode, EvalOutput, FlowResult, RVal};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use std::collections::BTreeSet;

/// Returns `true` when `name` is a `data.frame` or tabular `base` builtin handled by [`eval_dataframe_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin symbol name.
///
/// # Returns
/// `true` when handled by `dataframe`.
#[must_use]
pub fn is_dataframe_builtin(name: &str) -> bool {
    matches!(
        name,
        "data.frame"
            | "is.data.frame"
            | "as.data.frame"
            | "as.data.frame.default"
            | "as.data.frame.data.frame"
            | "as.data.frame.list"
            | "as.data.frame.matrix"
            | "as.data.frame.vector"
            | "as.data.frame.character"
            | "as.data.frame.numeric"
            | "as.data.frame.integer"
            | "as.data.frame.logical"
            | "as.data.frame.factor"
            | "row.names"
            | "row.names<-"
            | ".row_names_info"
            | "dim.data.frame"
            | "NROW"
            | "NCOL"
            | "make.names"
            | "make.unique"
            | "[.data.frame"
            | "[[.data.frame"
            | "$.data.frame"
            | "[<-.data.frame"
            | "[[<-.data.frame"
            | "$<-.data.frame"
            | "cbind.data.frame"
            | "rbind.data.frame"
            | "head.data.frame"
            | "tail.data.frame"
            | "print.data.frame"
            | "format.data.frame"
            | "str.data.frame"
            | "summary"
            | "summary.default"
            | "summary.data.frame"
            | "duplicated.data.frame"
            | "unique.data.frame"
    )
}

/// Allocates a transient child environment of `parent_env` populated with named elements of `data_val`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `data_val` - `data.frame`, `list`, or [`RVal::Env`] mask source.
/// * `parent_env` - Enclosing lexical environment id.
///
/// # Returns
/// Populated mask environment id.
pub fn populate_data_mask_env(vm: &mut Vm, data_val: &RVal, parent_env: u32) -> u32 {
    if let RVal::Env(eid) = data_val {
        return *eid;
    }
    let mask_env = vm.alloc_env(Some(parent_env));
    if let RVal::List(lb) = data_val
        && let Some(nms) = &lb.attrs.names
    {
        for (opt_nm, val) in nms.iter().zip(&lb.elems) {
            if let Some(nm) = opt_nm
                && !nm.is_empty()
            {
                vm.set_var(mask_env, nm.clone(), val.clone());
            }
        }
    }
    mask_env
}

/// Dispatches all `data.frame` and tabular `base` builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin symbol name.
/// * `args` - Evaluated `(optional_tag, RVal)` argument list.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates validation, subsetting, or [`rook_error::RookError::DataFrameRowLengthMismatch`] (`E1101`) errors.
pub fn eval_dataframe_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    match name {
        "data.frame" => Ok(EvalOutput::vis(construct_data_frame(vm, &args)?)),
        "is.data.frame" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            Ok(EvalOutput::vis(RVal::scalar_bool(is_data_frame(x))))
        }
        "as.data.frame"
        | "as.data.frame.default"
        | "as.data.frame.data.frame"
        | "as.data.frame.list"
        | "as.data.frame.matrix"
        | "as.data.frame.vector"
        | "as.data.frame.character"
        | "as.data.frame.numeric"
        | "as.data.frame.integer"
        | "as.data.frame.logical"
        | "as.data.frame.factor" => Ok(EvalOutput::vis(coerce_as_data_frame(vm, &args)?)),
        "row.names" | "row.names<-" | ".row_names_info" | "dim.data.frame" | "NROW" | "NCOL" => {
            eval_df_shape_or_rownames_builtin(vm, name, args)
        }
        "make.names" => eval_make_names(vm, &args),
        "make.unique" => eval_make_unique(&args),
        "[.data.frame" | "[[.data.frame" | "$.data.frame" | "$<-.data.frame"
        | "[[<-.data.frame" | "[<-.data.frame" => eval_df_subset_dispatch(vm, name, &args),
        "cbind.data.frame" => Ok(EvalOutput::vis(cbind_data_frame(vm, &args)?)),
        "rbind.data.frame" => Ok(EvalOutput::vis(rbind_data_frame(vm, &args)?)),
        _ => eval_df_display_or_dup_builtin(vm, name, args, env_id),
    }
}

/// Dispatches `row.names`, `row.names<-`, `.row_names_info`, `dim.data.frame`, `NROW`, and `NCOL`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin symbol name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates `row.names<-` validation errors.
fn eval_df_shape_or_rownames_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
) -> FlowResult {
    match name {
        "row.names" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            if let Some(lb) = as_data_frame_list(x) {
                return Ok(EvalOutput::vis(
                    RowNamesStorage::from_list_box(lb).to_character_rval(),
                ));
            }
            if let Some(Some(nms)) = x.attrs().and_then(|a| a.dimnames.as_ref()?.first()) {
                return Ok(EvalOutput::vis(RVal::chr_vec(nms.clone())));
            }
            Ok(EvalOutput::vis(RVal::Null))
        }
        "row.names<-" => eval_row_names_set(vm, args),
        ".row_names_info" => Ok(EvalOutput::vis(eval_row_names_info(&args))),
        "dim.data.frame" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            if let Some((nr, nc)) = data_frame_dims(x) {
                let r_i = RInteger::from_finite_i32(i32::try_from(nr).unwrap_or(0))
                    .unwrap_or(RInteger::NA);
                let c_i = RInteger::from_finite_i32(i32::try_from(nc).unwrap_or(0))
                    .unwrap_or(RInteger::NA);
                return Ok(EvalOutput::vis(RVal::int_vec(vec![r_i, c_i])));
            }
            Ok(EvalOutput::vis(RVal::Null))
        }
        _ => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            Ok(EvalOutput::vis(eval_nrow_or_ncol(name == "NROW", x)))
        }
    }
}

/// Evaluates `.row_names_info(x, type = 1L)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Raw attribute (`type = 0`), signed row count (`type = 1`), or positive row count (`type >= 2`).
#[must_use]
fn eval_row_names_info(args: &[(Option<String>, RVal)]) -> RVal {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let mut warns = Vec::new();
    let info_ty = Vm::arg_by_tag_or_pos(args, "type", 1)
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .unwrap_or(1);
    let RVal::List(lb) = x else {
        return RVal::Null;
    };
    let rn = RowNamesStorage::from_list_box(lb);
    let n_i32 = i32::try_from(rn.row_count().get()).unwrap_or(i32::MAX);
    match info_ty {
        0 => rn.to_attr_rval(),
        1 => {
            let signed = match rn {
                RowNamesStorage::CompactAuto(_) => n_i32.saturating_neg(),
                RowNamesStorage::ExplicitInt(_) | RowNamesStorage::ExplicitChr(_) => n_i32,
            };
            RVal::scalar_int(RInteger::from_finite_i32(signed).unwrap_or(RInteger::ZERO))
        }
        _ => RVal::scalar_int(RInteger::from_finite_i32(n_i32).unwrap_or(RInteger::ZERO)),
    }
}

/// Evaluates `NROW(x)` (`is_nrow = true`) or `NCOL(x)` (`is_nrow = false`).
///
/// # Arguments
/// * `is_nrow` - `true` for `NROW`, `false` for `NCOL`.
/// * `x` - Inspected [`RVal`].
///
/// # Returns
/// Scalar integer [`RVal`].
#[must_use]
fn eval_nrow_or_ncol(is_nrow: bool, x: &RVal) -> RVal {
    let count = if let Some((nr, nc)) = data_frame_dims(x) {
        if is_nrow { nr } else { nc }
    } else if let Some(dims) = x.attrs().and_then(|a| a.dim.as_deref())
        && dims.len() >= 2
    {
        if is_nrow {
            dims.first().copied().unwrap_or(0)
        } else {
            dims.get(1).copied().unwrap_or(1)
        }
    } else if is_nrow {
        usize::try_from(x.r_len_u64()).unwrap_or(0)
    } else {
        1
    };
    let ri =
        RInteger::from_finite_i32(i32::try_from(count).unwrap_or(i32::MAX)).unwrap_or(RInteger::NA);
    RVal::scalar_int(ri)
}

/// Dispatches `[.data.frame`, `[[.data.frame`, `$.data.frame`, `$<-.data.frame`, `[[<-.data.frame`, and `[<-.data.frame`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Subsetting method name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates subscript bounds or replacement length mismatch errors.
fn eval_df_subset_dispatch(vm: &mut Vm, name: &str, args: &[(Option<String>, RVal)]) -> FlowResult {
    match name {
        "[.data.frame" => Ok(EvalOutput::vis(subset_single_data_frame(vm, args)?)),
        "[[.data.frame" => Ok(EvalOutput::vis(subset_double_data_frame(vm, args)?)),
        "$.data.frame" => {
            let df = args.first().map_or(&RVal::Null, |(_, v)| v);
            let key = args
                .get(1)
                .and_then(|(_, v)| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            Ok(EvalOutput::vis(dollar_data_frame(df, &key)))
        }
        "$<-.data.frame" | "[[<-.data.frame" => {
            let mut df = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            let sel = args.get(1).map_or(&RVal::Null, |(_, v)| v);
            let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
            assign_column_in_place(&mut df, sel, rhs, &mut vm.cow_copies)?;
            Ok(EvalOutput::invis(df))
        }
        _ => {
            let mut df = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
            let mid_len = args.len().saturating_sub(2);
            let subs: Vec<RVal> = args
                .iter()
                .skip(1)
                .take(mid_len)
                .map(|(_, v)| v.clone())
                .collect();
            subassign_single_data_frame_in_place(&mut df, &subs, rhs, &mut vm.cow_copies)?;
            Ok(EvalOutput::invis(df))
        }
    }
}

/// Dispatches `head.data.frame`, `tail.data.frame`, `print.data.frame`, `format.data.frame`,
/// `str.data.frame`, `summary*`, `duplicated.data.frame`, and `unique.data.frame`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin symbol name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates S3 method evaluation or condition coercion errors.
fn eval_df_display_or_dup_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    match name {
        "head.data.frame" | "tail.data.frame" => {
            let df = Vm::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
            let mut warns = Vec::new();
            let n = Vm::arg_by_tag_or_pos(&args, "n", 1)
                .map(|v| to_int_vec(v, &mut warns))
                .transpose()?
                .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                .unwrap_or(6);
            vm.flush_warnings(warns, env_id)?;
            Ok(EvalOutput::vis(head_tail_data_frame(
                vm,
                df,
                n,
                name == "head.data.frame",
            )?))
        }
        "print.data.frame" => {
            let df = Vm::arg_by_tag_or_pos(&args, "x", 0)
                .cloned()
                .unwrap_or(RVal::Null);
            let show_rn = Vm::arg_by_tag_or_pos(&args, "row.names", 3)
                .map(|v| vm.eval_scalar_cond(v))
                .transpose()?
                .unwrap_or(true);
            let rendered = render_data_frame_for_print(&df, show_rn);
            vm.emit_stdout_str(&format!("{rendered}\n"));
            Ok(EvalOutput::invis(df))
        }
        "format.data.frame" => {
            let df = Vm::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
            Ok(EvalOutput::vis(format_data_frame_rval(df)))
        }
        "str.data.frame" => {
            let df = Vm::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
            let rendered = render_str_data_frame(df);
            vm.emit_stdout_str(&format!("{rendered}\n"));
            Ok(EvalOutput::invis(RVal::Null))
        }
        "summary" | "summary.default" | "summary.data.frame" => {
            eval_summary_dispatch(vm, name, args, env_id)
        }
        _ => eval_duplicated_or_unique_df(vm, name == "unique.data.frame", &args),
    }
}

/// Dispatches `summary`, `summary.default`, and `summary.data.frame`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"summary"`, `"summary.default"`, or `"summary.data.frame"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates S3 method dispatch errors.
fn eval_summary_dispatch(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    match name {
        "summary" => {
            let obj = Vm::arg_by_tag_or_pos(&args, "object", 0)
                .cloned()
                .unwrap_or(RVal::Null);
            if obj.is_object()
                && let Some((mname, mfn, rem)) =
                    vm.find_s3_op_or_group("summary", None, &obj, env_id)
            {
                let ctx = S3ActiveContext {
                    generic: "summary".to_owned(),
                    method_name: mname,
                    remaining_classes: rem,
                    forwarded_args: args,
                    search_env: env_id,
                };
                return vm.invoke_s3_method_with_ctx(mfn, ctx);
            }
            Ok(EvalOutput::vis(summary_default_rval(&obj)))
        }
        "summary.default" => {
            let obj = Vm::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
            Ok(EvalOutput::vis(summary_default_rval(obj)))
        }
        _ => {
            let df = Vm::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
            Ok(EvalOutput::vis(summary_data_frame_rval(df)))
        }
    }
}

/// Evaluates `duplicated.data.frame` (`is_unique = false`) and `unique.data.frame` (`is_unique = true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_unique` - Return unique row slice instead of logical mask when `true`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates `fromLast` condition or subsetting errors.
fn eval_duplicated_or_unique_df(
    vm: &Vm,
    is_unique: bool,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let df = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let from_last = Vm::arg_by_tag_or_pos(args, "fromLast", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let flags = duplicated_data_frame_flags(df, from_last);
    if !is_unique {
        let lgls = flags
            .into_iter()
            .map(|b| if b { RLogical::True } else { RLogical::False })
            .collect();
        return Ok(EvalOutput::vis(RVal::lgl_vec(lgls)));
    }
    let keep_lgl: Vec<RLogical> = flags
        .into_iter()
        .map(|dup| if dup { RLogical::False } else { RLogical::True })
        .collect();
    Ok(EvalOutput::vis(subset_single_data_frame(
        vm,
        &[
            (None, df.clone()),
            (None, RVal::lgl_vec(keep_lgl)),
            (None, RVal::MissingArg),
            (Some("drop".to_owned()), RVal::scalar_bool(false)),
        ],
    )?))
}

/// Computes row-wise duplicate flags for `duplicated.data.frame(df, fromLast = FALSE)`.
///
/// # Arguments
/// * `df` - Input `data.frame` [`RVal`].
/// * `from_last` - When `true`, scans rows from bottom (`nrow - 1`) to top (`0`).
///
/// # Returns
/// `Vec<bool>` of length `nrow(df)` (`true` where a row duplicates an earlier seen row).
#[must_use]
pub fn duplicated_data_frame_flags(df: &RVal, from_last: bool) -> Vec<bool> {
    let RVal::List(lb) = df else {
        return Vec::new();
    };
    let nrows = RowNamesStorage::from_list_box(lb).row_count().get();
    if nrows == 0 {
        return Vec::new();
    }
    let ncols = lb.elems.len();
    if ncols == 0 {
        return vec![false; nrows];
    }

    let mut keys: Vec<Vec<u8>> = vec![Vec::new(); nrows];
    for col in &lb.elems {
        append_col_row_signatures(col, nrows, &mut keys);
    }

    let mut seen: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut flags = vec![false; nrows];
    if from_last {
        for (k, f) in keys.into_iter().zip(flags.iter_mut()).rev() {
            if !seen.insert(k) {
                *f = true;
            }
        }
    } else {
        for (k, f) in keys.into_iter().zip(flags.iter_mut()) {
            if !seen.insert(k) {
                *f = true;
            }
        }
    }
    flags
}

/// Appends canonical row-signature bytes for `col` onto each row's key buffer in `keys`.
///
/// # Arguments
/// * `col` - Column [`RVal`].
/// * `nrows` - Number of rows.
/// * `keys` - Mutable per-row byte buffers.
fn append_col_row_signatures(col: &RVal, nrows: usize, keys: &mut [Vec<u8>]) {
    match col {
        RVal::Atomic(vb) => append_atomic_col_signatures(&vb.storage, nrows, keys),
        RVal::CompactSeq(seq, mode, _) => {
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                let v = seq
                    .get_zero_based(u64::try_from(r).unwrap_or(0))
                    .unwrap_or(0);
                match mode {
                    CompactSeqMode::Integer => {
                        let i = i32::try_from(v).unwrap_or(0);
                        buf.push(1);
                        buf.extend_from_slice(&i.to_le_bytes());
                    }
                    CompactSeqMode::Double => {
                        let bits = rook_rt_core::seq::i64_to_f64_approx(v).to_bits();
                        buf.push(2);
                        buf.extend_from_slice(&bits.to_le_bytes());
                    }
                }
            }
        }
        RVal::AltRep(ab) => {
            if let Ok(mat) = materialize_altrep_to_atomic(ab) {
                append_col_row_signatures(&mat, nrows, keys);
            }
        }
        RVal::List(_)
        | RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {
            let (cells, _) = format_df_column_cells(col, nrows);
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                let s = cells.get(r).map_or("", String::as_str);
                buf.push(8);
                let len_u32 = u32::try_from(s.len()).unwrap_or(u32::MAX);
                buf.extend_from_slice(&len_u32.to_le_bytes());
                buf.extend_from_slice(s.as_bytes());
            }
        }
    }
}

/// Appends canonical row-signature bytes for an [`AtomicStorage`] column.
///
/// # Arguments
/// * `storage` - Column [`AtomicStorage`].
/// * `nrows` - Number of rows.
/// * `keys` - Mutable per-row byte buffers.
fn append_atomic_col_signatures(storage: &AtomicStorage, nrows: usize, keys: &mut [Vec<u8>]) {
    match storage {
        AtomicStorage::Integer(ints) => {
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                let raw = ints.get(r).map_or(i32::MIN, |i| i.raw_abi());
                buf.push(1);
                buf.extend_from_slice(&raw.to_le_bytes());
            }
        }
        AtomicStorage::Double(dbls) => {
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                let d = dbls.get(r).copied().unwrap_or(RDouble::NA);
                let norm_bits = if !d.is_na_or_nan() && d.to_f64() == 0.0 {
                    0_u64
                } else {
                    d.to_bits()
                };
                buf.push(2);
                buf.extend_from_slice(&norm_bits.to_le_bytes());
            }
        }
        AtomicStorage::Logical(lgls) => {
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                let code = match lgls.get(r).copied().unwrap_or(RLogical::Na) {
                    RLogical::False => 0,
                    RLogical::True => 1,
                    RLogical::Na => 2,
                };
                buf.extend_from_slice(&[3, code]);
            }
        }
        AtomicStorage::Character(chrs) => {
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                match chrs.get(r).and_then(Option::as_ref) {
                    Some(s) => {
                        buf.push(4);
                        let len_u32 = u32::try_from(s.len()).unwrap_or(u32::MAX);
                        buf.extend_from_slice(&len_u32.to_le_bytes());
                        buf.extend_from_slice(s.as_bytes());
                    }
                    None => buf.push(5),
                }
            }
        }
        AtomicStorage::Raw(raws) => {
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                buf.extend_from_slice(&[6, raws.get(r).copied().unwrap_or(0)]);
            }
        }
        AtomicStorage::Complex(cplx) => {
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                let c = cplx.get(r).copied().unwrap_or(RComplex::NA);
                buf.push(7);
                buf.extend_from_slice(&c.re.to_bits().to_le_bytes());
                buf.extend_from_slice(&c.im.to_bits().to_le_bytes());
            }
        }
    }
}
