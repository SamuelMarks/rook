// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Extended R 4.x builtins (`rook-eval::builtins_ext`).
//!
//! Completes the base R standard library surface for conformance Domains 03–11 and benchmarks.

use crate::arrays::{
    eval_aperm, eval_array, eval_backsolve_r, eval_cbind_rbind, eval_chol_r, eval_crossprod_r,
    eval_det_r, eval_diag, eval_drop, eval_eigen_r, eval_matrix_owned, eval_qr_q_r, eval_qr_r,
    eval_qr_r_r, eval_row_col_stat, eval_solve_r, eval_svd_r, eval_transpose, eval_tri_mask,
};
use crate::coerce::{
    CoerceRank, combine_c, rank_of, to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_list_elems,
};
use crate::format::{deparse_val, format_rval_for_print};
use crate::oop::{S4ClassDef, S4GenericDef, S4MethodDef, is_s3_dotted_binding};
use crate::subset::{apply_subassign_single, eval_subset_single};
use crate::value::{
    AtomicStorage, CompactSeqMode, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err,
};
use crate::vm::Vm;
use core::fmt::Write as _;
use regex::Regex;
use rook_core::{RDouble, RInteger, RLogical};
use rook_rt::hash_index::{
    DoubleFirstPosTable, StringFirstPosTable, chr_any_duplicated, chr_duplicated,
    dbl_any_duplicated, dbl_duplicated, in_int_compact_seq, in_int_slice, int_any_duplicated,
    int_duplicated, match_int_in_compact_seq, match_int_slice, tabulate_int,
};
use rook_rt::{
    CompactSeqDesc, NaSortPolicy, SortDirection, radix_order_f64, radix_order_i32, radix_sort_f64,
    radix_sort_i32,
};
use std::collections::BTreeMap;
use std::rc::Rc;

impl Vm {
    /// Dispatches extended base builtins not handled directly in `builtins.rs`.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates runtime or control-flow errors.
    #[allow(clippy::too_many_lines)]
    pub fn call_builtin_ext(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "seq" | "seq.int" | "seq_len" | "seq_along" | "rep" | "rep.int" | "rep_len" | "rev"
            | "head" | "tail" | "unlist" => self.eval_seq_rep_builtin(name, &args, env_id),
            "sort" | "order" | "unique" | "duplicated" | "anyDuplicated" | "match" | "%in%"
            | "tabulate" | "which" | "which.min" | "which.max" | "ifelse" => {
                self.eval_sort_match_builtin(name, &args, env_id)
            }
            "matrix" | "array" | "cbind" | "rbind" | "t" | "aperm" | "drop" | "crossprod"
            | "tcrossprod" | "outer" | "%o%" | "rowSums" | "colSums" | "rowMeans" | "colMeans"
            | "diag" | "diag<-" | "upper.tri" | "lower.tri" | "sweep" | "apply" | "lapply"
            | "sapply" | "vapply" | "solve" | "det" | "backsolve" | "chol" | "qr" | "qr.Q"
            | "qr.R" | "eigen" | "svd" => self.eval_array_linalg_builtin(name, args, env_id),
            "paste" | "paste0" | "sprintf" | "nchar" | "substr" | "substring" | "toupper"
            | "tolower" | "trimws" | "grep" | "grepl" | "sub" | "gsub" | "strsplit" => {
                self.eval_string_builtin(name, &args, env_id)
            }
            "print" | "print.default" | "show" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if name == "print.default" || name == "show" {
                    let s = format_rval_for_print(&x);
                    self.stdout.push_str(&s);
                    self.stdout.push('\n');
                    Ok(EvalOutput::invis(x))
                } else {
                    self.eval_print(x, env_id)
                }
            }
            "cat" => {
                let sep = Self::arg_by_tag_or_pos(&args, "sep", usize::MAX)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_else(|| " ".to_owned());
                let mut pieces = Vec::new();
                for (t, v) in &args {
                    if t.as_deref() == Some("sep") {
                        continue;
                    }
                    for s_opt in to_chr_vec(v)? {
                        pieces.push(s_opt.unwrap_or_else(|| "NA".to_owned()));
                    }
                }
                self.stdout.push_str(&pieces.join(&sep));
                Ok(EvalOutput::invis(RVal::Null))
            }
            "format" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(self.eval_format_builtin(x)))
            }
            "deparse" | "dput" | "str" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let s = deparse_val(x);
                if name == "dput" || name == "str" {
                    self.stdout.push_str(&s);
                    self.stdout.push('\n');
                    Ok(EvalOutput::invis(x.clone()))
                } else {
                    Ok(EvalOutput::vis(RVal::scalar_str(s)))
                }
            }
            "invisible" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                Ok(EvalOutput::invis(x))
            }
            "call" | "eval" | "do.call" | "match.call" | "Recall" | "sys.nframe" | "sys.parent"
            | "sys.function" | "sys.call" | "sys.frame" | "parent.frame" | "...length"
            | "...elt" | "...names" => self.eval_nse_stack_builtin(name, args, env_id),
            "new.env" | "emptyenv" | "baseenv" | "globalenv" | "environment" | "ls" | "get"
            | "exists" | "rm" | "formals" | "trace" => self.eval_env_builtin(name, &args, env_id),
            "stop"
            | "warning"
            | "message"
            | "simpleError"
            | "simpleWarning"
            | "simpleMessage"
            | "conditionMessage"
            | "invokeRestart"
            | "globalCallingHandlers" => self.eval_condition_builtin(name, args, env_id),
            "registerS3method" | "setClass" | "setGeneric" | "standardGeneric" | "signature"
            | "setMethod" | "new" | "slot" | "isS4" | "is" => {
                self.eval_s3_s4_reg_builtin(name, args, env_id)
            }
            "identical" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let y = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(self.r_identical(x, y))))
            }
            "all.equal" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let y = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(self.r_all_equal(x, y)))
            }
            "writeBin" => self.eval_write_bin(&args, env_id),
            "commandArgs" => Ok(EvalOutput::vis(RVal::chr_vec(
                self.trailing_args.iter().cloned().map(Some).collect(),
            ))),
            ".rook_cow_copies" => {
                let c = i32::try_from(self.cow_copies).unwrap_or(i32::MAX);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(c).unwrap_or(RInteger::ZERO),
                )))
            }
            ".rook_is_compact_seq" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                    x,
                    RVal::CompactSeq(..)
                ))))
            }
            ".RookCall" => self.eval_rook_call(&args),
            _ => Err(rt_err(format!("could not find builtin '{name}'")).into()),
        }
    }

    /// Evaluates `seq`, `seq.int`, `seq_len`, `seq_along`, `rep`, `rep.int`, `rep_len`, `rev`, `head`, `tail`, and `unlist`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid step/length errors.
    #[allow(clippy::too_many_lines)]
    fn eval_seq_rep_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "seq_len" => {
                let n = self
                    .opt_usize_arg(args.first().map(|(_, v)| v), env_id)?
                    .ok_or_else(|| rt_err("argument must be coercible to non-negative integer"))?;
                if n == 0 {
                    return Ok(EvalOutput::vis(RVal::int_vec(Vec::new())));
                }
                CompactSeqDesc::colon(1, i64::try_from(n).unwrap_or(1))
                    .map(|seq| {
                        EvalOutput::vis(RVal::CompactSeq(
                            seq,
                            CompactSeqMode::Integer,
                            Rc::new(RAttrs::default()),
                        ))
                    })
                    .map_err(EvalFlow::from)
            }
            "seq_along" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let n = x.r_len_u64();
                if n == 0 {
                    return Ok(EvalOutput::vis(RVal::int_vec(Vec::new())));
                }
                CompactSeqDesc::colon(1, i64::try_from(n).unwrap_or(1))
                    .map(|seq| {
                        EvalOutput::vis(RVal::CompactSeq(
                            seq,
                            CompactSeqMode::Integer,
                            Rc::new(RAttrs::default()),
                        ))
                    })
                    .map_err(EvalFlow::from)
            }
            "seq" | "seq.int" => {
                if let Some(along) = Self::arg_by_tag_or_pos(args, "along.with", usize::MAX) {
                    return self.eval_seq_rep_builtin(
                        "seq_along",
                        &[(None, along.clone())],
                        env_id,
                    );
                }
                let mut warns = Vec::new();
                let from_opt = Self::arg_by_tag_or_pos(args, "from", 0);
                let to_opt = Self::arg_by_tag_or_pos(args, "to", 1);
                let by_opt = Self::arg_by_tag_or_pos(args, "by", 2);
                let len_opt = self.opt_usize_arg(
                    Self::arg_by_tag_or_pos(args, "length.out", usize::MAX),
                    env_id,
                )?;

                let from_v = from_opt
                    .map(|v| to_dbl_vec(v, &mut warns))
                    .transpose()?
                    .and_then(|v| v.first().copied())
                    .map_or(1.0, RDouble::to_f64);
                let to_v_opt = to_opt
                    .map(|v| to_dbl_vec(v, &mut warns))
                    .transpose()?
                    .and_then(|v| v.first().copied())
                    .map(RDouble::to_f64);
                let by_v_opt = by_opt
                    .map(|v| to_dbl_vec(v, &mut warns))
                    .transpose()?
                    .and_then(|v| v.first().copied())
                    .map(RDouble::to_f64);
                self.flush_warnings(warns, env_id)?;

                if let Some(len_out) = len_opt {
                    if len_out == 0 {
                        return Ok(EvalOutput::vis(RVal::int_vec(Vec::new())));
                    }
                    if len_out == 1 {
                        return Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(from_v))));
                    }
                    let denom = rook_rt::seq::i64_to_f64_approx(
                        i64::try_from(len_out.saturating_sub(1)).unwrap_or(1),
                    );
                    let step = by_v_opt
                        .unwrap_or_else(|| to_v_opt.map_or(1.0, |tv| (tv - from_v) / denom));
                    let no_na = !from_v.is_nan() && !step.is_nan();
                    let out = (0..len_out)
                        .map(|k| {
                            let kf = rook_rt::seq::i64_to_f64_approx(i64::try_from(k).unwrap_or(0));
                            RDouble::from_f64(kf.mul_add(step, from_v))
                        })
                        .collect();
                    return Ok(EvalOutput::vis(RVal::dbl_vec_with_no_na(out, no_na)));
                }

                let to_v = to_v_opt.unwrap_or(1.0);
                let step = by_v_opt.unwrap_or_else(|| if from_v <= to_v { 1.0 } else { -1.0 });
                if step == 0.0 && (to_v - from_v).abs() > 0.0 {
                    return Err(rt_err("invalid '(to - from)/by'").into());
                }
                if (to_v > from_v && step < 0.0) || (to_v < from_v && step > 0.0) {
                    return Err(rt_err("wrong sign in 'by' argument").into());
                }
                // Check if all arguments were integer-typed (`CompactSeqDesc::seq_int`!)
                let all_int = from_opt.is_none_or(|v| v.typeof_str() == "integer")
                    && to_opt.is_some_and(|v| v.typeof_str() == "integer")
                    && by_opt.is_none_or(|v| v.typeof_str() == "integer");
                if all_int {
                    let f64_i = format!("{from_v:.0}").parse::<i64>().unwrap_or(1);
                    let t64_i = format!("{to_v:.0}").parse::<i64>().unwrap_or(1);
                    let s64_i = format!("{step:.0}").parse::<i64>().unwrap_or(1);
                    return CompactSeqDesc::seq_int(f64_i, t64_i, s64_i)
                        .map(|seq| {
                            EvalOutput::vis(RVal::CompactSeq(
                                seq,
                                CompactSeqMode::Integer,
                                Rc::new(RAttrs::default()),
                            ))
                        })
                        .map_err(EvalFlow::from);
                }
                let count = if step == 0.0 {
                    1_usize
                } else {
                    let cf = ((to_v - from_v) / step + 1e-12).floor() + 1.0;
                    format!("{cf:.0}").parse::<usize>().unwrap_or(0)
                };
                if u64::try_from(count).unwrap_or(u64::MAX) > CompactSeqDesc::MAX_MATERIALIZE_LEN {
                    return Err(rt_err("result would be too long a vector").into());
                }
                if from_v.fract() == 0.0 && by_opt.is_none() {
                    let ints: Vec<RInteger> = (0..count)
                        .map(|k| {
                            let kf = k.to_string().parse::<f64>().unwrap_or(0.0);
                            let v = kf.mul_add(step, from_v);
                            format!("{v:.0}")
                                .parse::<i32>()
                                .ok()
                                .and_then(RInteger::from_finite_i32)
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                    return Ok(EvalOutput::vis(RVal::int_vec(ints)));
                }
                let no_na = !from_v.is_nan() && !step.is_nan();
                let out = (0..count)
                    .map(|k| {
                        let kf = rook_rt::seq::i64_to_f64_approx(i64::try_from(k).unwrap_or(0));
                        RDouble::from_f64(kf.mul_add(step, from_v))
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::dbl_vec_with_no_na(out, no_na)))
            }
            "rep" | "rep.int" | "rep_len" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                if matches!(x, RVal::Null) {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let src_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                if name == "rep_len" {
                    let n = self
                        .opt_usize_arg(Self::arg_by_tag_or_pos(args, "length.out", 1), env_id)?
                        .unwrap_or(0);
                    let indices: Vec<RInteger> = (0..n)
                        .map(|i| {
                            let p1 = i.checked_rem(src_len.max(1)).unwrap_or(0).saturating_add(1);
                            RInteger::from_finite_i32(i32::try_from(p1).unwrap_or(1))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                    let mut warns = Vec::new();
                    let out = if src_len == 0 && n > 0 {
                        RVal::lgl_vec(vec![RLogical::Na; n])
                    } else {
                        eval_subset_single(x, &[RVal::int_vec(indices)], false, &mut warns)?
                    };
                    return Ok(EvalOutput::vis(out));
                }

                let each = self
                    .opt_usize_arg(Self::arg_by_tag_or_pos(args, "each", usize::MAX), env_id)?
                    .unwrap_or(1);
                let len_out = self.opt_usize_arg(
                    Self::arg_by_tag_or_pos(args, "length.out", usize::MAX),
                    env_id,
                )?;
                let times_arg = Self::arg_by_tag_or_pos(args, "times", 1);
                let mut warns = Vec::new();
                if len_out.is_none()
                    && let RVal::Atomic(vb) = x
                    && vb.attrs.is_completely_empty()
                    && let AtomicStorage::Double(slice) = &vb.storage
                    && times_arg.is_none_or(|tv| tv.r_len_u64() == 1)
                {
                    let t = if let Some(tv) = times_arg {
                        let counts = to_int_vec(tv, &mut warns)?;
                        usize::try_from(
                            counts.first().and_then(|i| i.to_finite_i32()).unwrap_or(-1),
                        )
                        .map_err(|_| rt_err("invalid 'times' argument"))?
                    } else {
                        1
                    };
                    let total = src_len.saturating_mul(each).saturating_mul(t);
                    if u64::try_from(total).unwrap_or(u64::MAX)
                        > CompactSeqDesc::MAX_MATERIALIZE_LEN
                    {
                        return Err(rt_err("result would be too long a vector").into());
                    }
                    let mut out = Vec::with_capacity(total);
                    if each == 1 {
                        for _ in 0..t {
                            out.extend_from_slice(slice);
                        }
                    } else {
                        for _ in 0..t {
                            for &v in slice {
                                out.extend(core::iter::repeat_n(v, each));
                            }
                        }
                    }
                    self.flush_warnings(warns, env_id)?;
                    return Ok(EvalOutput::vis(RVal::dbl_vec_with_no_na(
                        out,
                        vb.all_finite_or_no_na,
                    )));
                }
                let mut idx_1based: Vec<RInteger> = Vec::new();

                if let Some(tv) = times_arg {
                    let counts = to_int_vec(tv, &mut warns)?;
                    if counts.len() == 1 {
                        let t = usize::try_from(
                            counts.first().and_then(|i| i.to_finite_i32()).unwrap_or(0),
                        )
                        .map_err(|_| rt_err("invalid 'times' argument"))?;
                        if u64::try_from(src_len.saturating_mul(each).saturating_mul(t))
                            .unwrap_or(u64::MAX)
                            > CompactSeqDesc::MAX_MATERIALIZE_LEN
                        {
                            return Err(rt_err("result would be too long a vector").into());
                        }
                        for _ in 0..t {
                            for i in 0..src_len {
                                let p1 = RInteger::from_finite_i32(
                                    i32::try_from(i.saturating_add(1)).unwrap_or(1),
                                )
                                .unwrap_or(RInteger::NA);
                                for _ in 0..each {
                                    idx_1based.push(p1);
                                }
                            }
                        }
                    } else {
                        if counts.len() != src_len.saturating_mul(each) {
                            return Err(rt_err("invalid 'times' argument").into());
                        }
                        for (i, c_ri) in counts.iter().enumerate() {
                            let c = usize::try_from(c_ri.to_finite_i32().unwrap_or(-1))
                                .map_err(|_| rt_err("invalid 'times' argument"))?;
                            let base_pos =
                                i.checked_div(each.max(1)).unwrap_or(0).saturating_add(1);
                            let p1 =
                                RInteger::from_finite_i32(i32::try_from(base_pos).unwrap_or(1))
                                    .unwrap_or(RInteger::NA);
                            for _ in 0..c {
                                idx_1based.push(p1);
                            }
                        }
                    }
                } else {
                    for i in 0..src_len {
                        let p1 = RInteger::from_finite_i32(
                            i32::try_from(i.saturating_add(1)).unwrap_or(1),
                        )
                        .unwrap_or(RInteger::NA);
                        for _ in 0..each {
                            idx_1based.push(p1);
                        }
                    }
                }
                if let Some(lo) = len_out {
                    if idx_1based.is_empty() {
                        return self
                            .flush_warnings(warns, env_id)
                            .map(|()| EvalOutput::vis(RVal::lgl_vec(vec![RLogical::Na; lo])));
                    }
                    let base = idx_1based.clone();
                    idx_1based = (0..lo)
                        .map(|k| {
                            base.get(k.checked_rem(base.len()).unwrap_or(0))
                                .copied()
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                }
                let mut flat_x = x.clone();
                let mut cow: u64 = 0;
                let _ = flat_x.attrs_mut(&mut cow).map(|at| {
                    at.dim = None;
                    at.dimnames = None;
                });
                let out =
                    eval_subset_single(&flat_x, &[RVal::int_vec(idx_1based)], false, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(out))
            }
            "rev" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let n = usize::try_from(x.r_len_u64()).unwrap_or(0);
                if n == 0 {
                    return Ok(EvalOutput::vis(x.clone()));
                }
                let rev_idx: Vec<RInteger> = (1..=n)
                    .rev()
                    .map(|k| {
                        RInteger::from_finite_i32(i32::try_from(k).unwrap_or(1))
                            .unwrap_or(RInteger::NA)
                    })
                    .collect();
                let mut warns = Vec::new();
                let out = eval_subset_single(x, &[RVal::int_vec(rev_idx)], false, &mut warns)?;
                Ok(EvalOutput::vis(out))
            }
            "head" | "tail" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                let k = self
                    .opt_usize_arg(Self::arg_by_tag_or_pos(args, "n", 1), env_id)?
                    .unwrap_or(6)
                    .min(len);
                let range: Vec<RInteger> = if name == "head" {
                    (1..=k)
                        .map(|i| {
                            RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect()
                } else {
                    (len.saturating_sub(k).saturating_add(1)..=len)
                        .map(|i| {
                            RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect()
                };
                let mut warns = Vec::new();
                let out = eval_subset_single(x, &[RVal::int_vec(range)], false, &mut warns)?;
                Ok(EvalOutput::vis(out))
            }
            _ => {
                // `unlist(x, recursive = TRUE, use.names = TRUE)`
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let recursive = Self::arg_by_tag_or_pos(args, "recursive", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let use_names = Self::arg_by_tag_or_pos(args, "use.names", 2)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let mut flat_items: Vec<(Option<String>, RVal)> = Vec::new();
                Self::collect_unlist_items(x, None, recursive, use_names, &mut flat_items);
                let mut warns = Vec::new();
                combine_c(&flat_items, &mut warns)
                    .map_err(EvalFlow::from)
                    .and_then(|mut res| {
                        if !use_names {
                            let mut cow: u64 = 0;
                            let _ = res.attrs_mut(&mut cow).map(|at| {
                                at.names = None;
                            });
                        }
                        self.flush_warnings(warns, env_id)
                            .map(|()| EvalOutput::vis(res))
                    })
            }
        }
    }

    /// Recursively collects flattened items for `unlist`.
    ///
    /// # Arguments
    /// * `val` - Current [`RVal`].
    /// * `prefix` - Accumulated dot-joined name prefix.
    /// * `recursive` - Whether to descend into nested `List`s.
    /// * `use_names` - Whether to preserve names.
    /// * `out` - Destination `(tag, atomic_or_scalar)` vector.
    fn collect_unlist_items(
        val: &RVal,
        prefix: Option<String>,
        recursive: bool,
        use_names: bool,
        out: &mut Vec<(Option<String>, RVal)>,
    ) {
        if let RVal::List(lb) = val
            && !lb.is_expr_vec
        {
            for (i, child) in lb.elems.iter().enumerate() {
                let child_nm = if use_names {
                    let cur = lb
                        .attrs
                        .names
                        .as_ref()
                        .and_then(|n| n.get(i))
                        .and_then(Option::as_deref)
                        .unwrap_or("");
                    match (&prefix, !cur.is_empty()) {
                        (None, false) => None,
                        (None, true) => Some(cur.to_owned()),
                        (Some(p), false) => Some(p.clone()),
                        (Some(p), true) => Some(format!("{p}.{cur}")),
                    }
                } else {
                    None
                };
                if recursive && matches!(child, RVal::List(_)) {
                    Self::collect_unlist_items(child, child_nm, true, use_names, out);
                } else {
                    out.push((child_nm, child.clone()));
                }
            }
        } else {
            out.push((prefix, val.clone()));
        }
    }

    /// Evaluates `sort`, `order`, `unique`, `duplicated`, `anyDuplicated`, `match`, `%in%`, `which*`, and `ifelse`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_sort_match_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let res = match name {
            "sort" => self.eval_sort_builtin(args, &mut warns)?,
            "order" => self.eval_order_builtin(args, &mut warns)?,
            "unique" | "duplicated" | "anyDuplicated" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                return self.eval_unique_dup_builtin(name, x);
            }
            "match" | "%in%" => eval_match_in_fast(name == "%in%", args, &mut warns)?,
            "tabulate" => {
                let bin_v = Self::arg_by_tag_or_pos(args, "bin", 0).unwrap_or(&RVal::Null);
                let nbins =
                    self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "nbins", 1), env_id)?;
                let bins = to_int_vec(bin_v, &mut warns)?;
                RVal::int_vec(tabulate_int(&bins, nbins))
            }
            "which" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let lv = to_lgl_vec(x)?;
                let hits: Vec<RInteger> = lv
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, l)| {
                        (l == RLogical::True)
                            .then(|| {
                                RInteger::from_finite_i32(
                                    i32::try_from(i.saturating_add(1)).unwrap_or(1),
                                )
                            })
                            .flatten()
                    })
                    .collect();
                RVal::int_vec(hits)
            }
            "which.min" | "which.max" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let dbls = to_dbl_vec(x, &mut warns)?;
                let mut best: Option<(usize, f64)> = None;
                for (i, d) in dbls.into_iter().enumerate() {
                    if !d.is_na_or_nan() {
                        let v = d.to_f64();
                        if best.is_none_or(|(_, cur)| {
                            if name == "which.max" {
                                v > cur
                            } else {
                                v < cur
                            }
                        }) {
                            best = Some((i, v));
                        }
                    }
                }
                if let Some((pos, _)) = best {
                    let p1 = RInteger::from_finite_i32(
                        i32::try_from(pos.saturating_add(1)).unwrap_or(1),
                    )
                    .unwrap_or(RInteger::NA);
                    RVal::scalar_int(p1)
                } else {
                    RVal::int_vec(Vec::new())
                }
            }
            _ => {
                // `ifelse(test, yes, no)`
                let test = Self::arg_by_tag_or_pos(args, "test", 0).unwrap_or(&RVal::Null);
                let yes = Self::arg_by_tag_or_pos(args, "yes", 1).unwrap_or(&RVal::Null);
                let no = Self::arg_by_tag_or_pos(args, "no", 2).unwrap_or(&RVal::Null);
                let tv = to_lgl_vec(test)?;
                if tv.is_empty() {
                    return Ok(EvalOutput::vis(RVal::lgl_vec(Vec::new())));
                }
                let y_list = to_list_elems(yes)?;
                let n_list = to_list_elems(no)?;
                let mut picked: Vec<(Option<String>, RVal)> = Vec::with_capacity(tv.len());
                for (i, t) in tv.into_iter().enumerate() {
                    let item = match t {
                        RLogical::True => y_list
                            .get(i.checked_rem(y_list.len().max(1)).unwrap_or(0))
                            .cloned()
                            .unwrap_or_else(|| RVal::scalar_lgl(RLogical::Na)),
                        RLogical::False => n_list
                            .get(i.checked_rem(n_list.len().max(1)).unwrap_or(0))
                            .cloned()
                            .unwrap_or_else(|| RVal::scalar_lgl(RLogical::Na)),
                        RLogical::Na => RVal::scalar_lgl(RLogical::Na),
                    };
                    picked.push((None, item));
                }
                combine_c(&picked, &mut warns)?
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates array/matrix, margin, higher-order (`apply`, `lapply`, `outer`, `sweep`), and linear algebra builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing-argument, dimension, or singularity errors.
    #[allow(clippy::too_many_lines)]
    fn eval_array_linalg_builtin(
        &mut self,
        name: &str,
        mut args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let res = if name == "matrix" {
            let nr = self.opt_usize_arg(Self::arg_by_tag_or_pos(&args, "nrow", 1), env_id)?;
            let nc = self.opt_usize_arg(Self::arg_by_tag_or_pos(&args, "ncol", 2), env_id)?;
            let byrow = Self::arg_by_tag_or_pos(&args, "byrow", 3)
                .map(|v| self.eval_scalar_cond(v))
                .transpose()?
                .unwrap_or(false);
            let dn = Self::arg_by_tag_or_pos(&args, "dimnames", 4)
                .cloned()
                .unwrap_or(RVal::Null);
            let data = if let Some((_, slot)) =
                args.iter_mut().find(|(t, _)| t.as_deref() == Some("data"))
            {
                core::mem::replace(slot, RVal::Null)
            } else if let Some((_, slot)) = args
                .iter_mut()
                .find(|(t, _)| t.as_deref().is_none_or(str::is_empty))
            {
                core::mem::replace(slot, RVal::Null)
            } else {
                RVal::scalar_lgl(RLogical::Na)
            };
            eval_matrix_owned(data, nr, nc, byrow, &dn, &mut warns)?
        } else {
            let args = args.as_slice();
            match name {
                "array" => {
                    let data = Self::arg_by_tag_or_pos(args, "data", 0)
                        .cloned()
                        .unwrap_or_else(|| RVal::scalar_lgl(RLogical::Na));
                    let dim_v = Self::arg_by_tag_or_pos(args, "dim", 1);
                    let dims: Vec<usize> = if let Some(dv) = dim_v {
                        to_int_vec(dv, &mut warns)?
                            .into_iter()
                            .map(|i| {
                                i.to_finite_i32()
                                    .and_then(|n| usize::try_from(n).ok())
                                    .ok_or_else(|| rt_err("invalid 'dim' argument"))
                            })
                            .collect::<Result<_, _>>()?
                    } else {
                        vec![usize::try_from(data.r_len_u64()).unwrap_or(1).max(1)]
                    };
                    let dn = Self::arg_by_tag_or_pos(args, "dimnames", 2).unwrap_or(&RVal::Null);
                    eval_array(&data, dims, dn, &mut warns)?
                }
                "cbind" | "rbind" => eval_cbind_rbind(args, name == "cbind", &mut warns)?,
                "t" => eval_transpose(args.first().map_or(&RVal::Null, |(_, v)| v), &mut warns)?,
                "aperm" => {
                    let a = Self::arg_by_tag_or_pos(args, "a", 0).unwrap_or(&RVal::Null);
                    let perm = if let Some(pv) = Self::arg_by_tag_or_pos(args, "perm", 1) {
                        if matches!(pv, RVal::Null) {
                            Vec::new()
                        } else {
                            to_int_vec(pv, &mut warns)?
                                .into_iter()
                                .map(|i| {
                                    i.to_finite_i32()
                                        .and_then(|n| usize::try_from(n).ok())
                                        .ok_or_else(|| rt_err("invalid 'perm' argument"))
                                })
                                .collect::<Result<_, _>>()?
                        }
                    } else {
                        Vec::new()
                    };
                    eval_aperm(a, &perm, &mut warns)?
                }
                "drop" => eval_drop(args.first().map_or(&RVal::Null, |(_, v)| v)),
                "crossprod" | "tcrossprod" => {
                    let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                    let y =
                        Self::arg_by_tag_or_pos(args, "y", 1).filter(|v| !matches!(v, RVal::Null));
                    eval_crossprod_r(x, y, name == "tcrossprod", &mut warns)?
                }
                "outer" | "%o%" => {
                    let Some(x) = Self::arg_by_tag_or_pos(args, "X", 0) else {
                        return Err(rt_err("argument \"X\" is missing, with no default").into());
                    };
                    let Some(y) = Self::arg_by_tag_or_pos(args, "Y", 1) else {
                        return Err(rt_err("argument \"Y\" is missing, with no default").into());
                    };
                    let fun_arg = Self::arg_by_tag_or_pos(args, "FUN", 2)
                        .cloned()
                        .unwrap_or_else(|| RVal::scalar_str("*"));
                    let fun = self.resolve_fun_arg(fun_arg, env_id)?;
                    let nx = usize::try_from(x.r_len_u64()).unwrap_or(0);
                    let ny = usize::try_from(y.r_len_u64()).unwrap_or(0);
                    let x_rep = self
                        .eval_seq_rep_builtin(
                            "rep",
                            &[
                                (Some("x".to_owned()), x.clone()),
                                (
                                    Some("times".to_owned()),
                                    RVal::scalar_int(
                                        RInteger::from_finite_i32(i32::try_from(ny).unwrap_or(0))
                                            .unwrap_or(RInteger::ZERO),
                                    ),
                                ),
                            ],
                            env_id,
                        )?
                        .value;
                    let y_rep = self
                        .eval_seq_rep_builtin(
                            "rep",
                            &[
                                (Some("x".to_owned()), y.clone()),
                                (
                                    Some("each".to_owned()),
                                    RVal::scalar_int(
                                        RInteger::from_finite_i32(i32::try_from(nx).unwrap_or(0))
                                            .unwrap_or(RInteger::ZERO),
                                    ),
                                ),
                            ],
                            env_id,
                        )?
                        .value;
                    let mut prod = self
                        .invoke_evaluated_callable(fun, vec![(None, x_rep), (None, y_rep)], env_id)?
                        .value;
                    let mut out_dims = x
                        .attrs()
                        .and_then(|a| a.dim.clone())
                        .unwrap_or_else(|| vec![nx]);
                    out_dims.extend(
                        y.attrs()
                            .and_then(|a| a.dim.clone())
                            .unwrap_or_else(|| vec![ny]),
                    );
                    let mut out_dn: Vec<Option<Vec<Option<String>>>> = Vec::new();
                    if let Some(xdn) = x.attrs().and_then(|a| a.dimnames.clone()) {
                        out_dn.extend(xdn);
                    } else {
                        out_dn.push(x.attrs().and_then(|a| a.names.clone()));
                    }
                    if let Some(ydn) = y.attrs().and_then(|a| a.dimnames.clone()) {
                        out_dn.extend(ydn);
                    } else {
                        out_dn.push(y.attrs().and_then(|a| a.names.clone()));
                    }
                    let at = prod.attrs_mut(&mut self.cow_copies)?;
                    at.names = None;
                    at.dim = Some(out_dims);
                    at.dimnames = out_dn.iter().any(Option::is_some).then_some(out_dn);
                    prod
                }
                "rowSums" | "colSums" | "rowMeans" | "colMeans" => {
                    let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                    let na_rm = Self::arg_by_tag_or_pos(args, "na.rm", 1)
                        .map(|v| self.eval_scalar_cond(v))
                        .transpose()?
                        .unwrap_or(false);
                    eval_row_col_stat(
                        x,
                        name.starts_with("row"),
                        name.ends_with("Means"),
                        na_rm,
                        &mut warns,
                    )?
                }
                "diag" => {
                    let x = Self::arg_by_tag_or_pos(args, "x", 0)
                        .cloned()
                        .unwrap_or_else(|| RVal::scalar_int(RInteger::ONE));
                    let nr =
                        self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "nrow", 1), env_id)?;
                    let nc =
                        self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "ncol", 2), env_id)?;
                    eval_diag(&x, nr, nc, &mut warns)?
                }
                "diag<-" => {
                    let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                    let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                    let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
                        return Err(rt_err("only matrix diagonals can be replaced").into());
                    };
                    if dims.len() != 2 {
                        return Err(rt_err("only matrix diagonals can be replaced").into());
                    }
                    let nr = dims.first().copied().unwrap_or(0);
                    let nc = dims.get(1).copied().unwrap_or(0);
                    let k = nr.min(nc);
                    let diag_idx: Vec<RInteger> = (0..k)
                        .map(|i| {
                            let p1 = i.saturating_mul(nr).saturating_add(i).saturating_add(1);
                            RInteger::from_finite_i32(i32::try_from(p1).unwrap_or(1))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                    apply_subassign_single(
                        &mut x,
                        &[RVal::int_vec(diag_idx)],
                        rhs,
                        &mut self.cow_copies,
                        &mut warns,
                    )?;
                    self.flush_warnings(warns, env_id)?;
                    return Ok(EvalOutput::invis(x));
                }
                "upper.tri" | "lower.tri" => {
                    let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                    let diag = Self::arg_by_tag_or_pos(args, "diag", 1)
                        .map(|v| self.eval_scalar_cond(v))
                        .transpose()?
                        .unwrap_or(false);
                    eval_tri_mask(x, name == "upper.tri", diag)?
                }
                "sweep" => {
                    let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                    let margin = self
                        .opt_usize_arg(Self::arg_by_tag_or_pos(args, "MARGIN", 1), env_id)?
                        .unwrap_or(1);
                    let stats = Self::arg_by_tag_or_pos(args, "STATS", 2).unwrap_or(&RVal::Null);
                    let fun_arg = Self::arg_by_tag_or_pos(args, "FUN", 3)
                        .cloned()
                        .unwrap_or_else(|| RVal::scalar_str("-"));
                    let fun = self.resolve_fun_arg(fun_arg, env_id)?;
                    let Some(dims) = x.attrs().and_then(|a| a.dim.as_ref()) else {
                        return Err(rt_err("'x' must be an array").into());
                    };
                    let nr = dims.first().copied().unwrap_or(0);
                    let nc = dims.get(1).copied().unwrap_or(0);
                    let expanded_stats = if margin == 1 {
                        self.eval_seq_rep_builtin(
                            "rep",
                            &[
                                (Some("x".to_owned()), stats.clone()),
                                (
                                    Some("times".to_owned()),
                                    RVal::scalar_int(
                                        RInteger::from_finite_i32(i32::try_from(nc).unwrap_or(0))
                                            .unwrap_or(RInteger::ZERO),
                                    ),
                                ),
                            ],
                            env_id,
                        )?
                        .value
                    } else {
                        self.eval_seq_rep_builtin(
                            "rep",
                            &[
                                (Some("x".to_owned()), stats.clone()),
                                (
                                    Some("each".to_owned()),
                                    RVal::scalar_int(
                                        RInteger::from_finite_i32(i32::try_from(nr).unwrap_or(0))
                                            .unwrap_or(RInteger::ZERO),
                                    ),
                                ),
                            ],
                            env_id,
                        )?
                        .value
                    };
                    self.invoke_evaluated_callable(
                        fun,
                        vec![(None, x.clone()), (None, expanded_stats)],
                        env_id,
                    )?
                    .value
                }
                "apply" => {
                    let x = Self::arg_by_tag_or_pos(args, "X", 0).unwrap_or(&RVal::Null);
                    let margin = self
                        .opt_usize_arg(Self::arg_by_tag_or_pos(args, "MARGIN", 1), env_id)?
                        .unwrap_or(1);
                    let fun_arg = Self::arg_by_tag_or_pos(args, "FUN", 2)
                        .cloned()
                        .ok_or_else(|| rt_err("argument \"FUN\" is missing"))?;
                    let fun = self.resolve_fun_arg(fun_arg, env_id)?;
                    let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
                        return Err(rt_err("dim(X) must have a positive length").into());
                    };
                    let nr = dims.first().copied().unwrap_or(0);
                    let nc = dims.get(1).copied().unwrap_or(0);
                    let count = if margin == 1 { nr } else { nc };
                    let mut results: Vec<(Option<String>, RVal)> = Vec::with_capacity(count);
                    for k in 1..=count {
                        let k_ri = RVal::scalar_int(
                            RInteger::from_finite_i32(i32::try_from(k).unwrap_or(1))
                                .unwrap_or(RInteger::ONE),
                        );
                        let subs = if margin == 1 {
                            vec![k_ri, RVal::MissingArg]
                        } else {
                            vec![RVal::MissingArg, k_ri]
                        };
                        let slice = eval_subset_single(x, &subs, true, &mut warns)?;
                        let r = self
                            .invoke_evaluated_callable(fun.clone(), vec![(None, slice)], env_id)?
                            .value;
                        results.push((None, r));
                    }
                    combine_c(&results, &mut warns)?
                }
                "lapply" | "sapply" | "vapply" => {
                    let x = Self::arg_by_tag_or_pos(args, "X", 0).unwrap_or(&RVal::Null);
                    let fun_arg = Self::arg_by_tag_or_pos(args, "FUN", 1)
                        .cloned()
                        .ok_or_else(|| rt_err("argument \"FUN\" is missing"))?;
                    let fun = self.resolve_fun_arg(fun_arg, env_id)?;
                    let elems = to_list_elems(x)?;
                    let nms = x.attrs().and_then(|a| a.names.clone());
                    let mut out_elems = Vec::with_capacity(elems.len());
                    for el in elems {
                        let r = self
                            .invoke_evaluated_callable(fun.clone(), vec![(None, el)], env_id)?
                            .value;
                        out_elems.push(r);
                    }
                    if name == "lapply" {
                        RVal::list_with_names(out_elems, nms)
                    } else {
                        let pairs: Vec<(Option<String>, RVal)> = out_elems
                            .into_iter()
                            .enumerate()
                            .map(|(i, v)| {
                                let tag = nms.as_ref().and_then(|n| n.get(i)).cloned().flatten();
                                (tag, v)
                            })
                            .collect();
                        combine_c(&pairs, &mut warns)?
                    }
                }
                "solve" => {
                    let a = Self::arg_by_tag_or_pos(args, "a", 0).unwrap_or(&RVal::Null);
                    let b = Self::arg_by_tag_or_pos(args, "b", 1);
                    eval_solve_r(a, b, &mut warns)?
                }
                "det" => eval_det_r(args.first().map_or(&RVal::Null, |(_, v)| v), &mut warns)?,
                "backsolve" => {
                    let r = Self::arg_by_tag_or_pos(args, "r", 0).unwrap_or(&RVal::Null);
                    let x = Self::arg_by_tag_or_pos(args, "x", 1).unwrap_or(&RVal::Null);
                    eval_backsolve_r(r, x, &mut warns)?
                }
                "chol" => eval_chol_r(args.first().map_or(&RVal::Null, |(_, v)| v), &mut warns)?,
                "qr" => eval_qr_r(args.first().map_or(&RVal::Null, |(_, v)| v), &mut warns)?,
                "qr.Q" => eval_qr_q_r(args.first().map_or(&RVal::Null, |(_, v)| v), &mut warns)?,
                "qr.R" => eval_qr_r_r(args.first().map_or(&RVal::Null, |(_, v)| v), &mut warns)?,
                "eigen" => eval_eigen_r(args.first().map_or(&RVal::Null, |(_, v)| v), &mut warns)?,
                _ => eval_svd_r(args.first().map_or(&RVal::Null, |(_, v)| v), &mut warns)?,
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Resolves a function argument (`Closure`, `Builtin`, `Symbol`, or character function name).
    ///
    /// # Arguments
    /// * `fun_arg` - Candidate [`RVal`].
    /// * `env_id` - Lookup environment id.
    ///
    /// # Returns
    /// Callable [`RVal`].
    ///
    /// # Errors
    /// Propagates unbound function errors.
    pub fn resolve_fun_arg(&mut self, fun_arg: RVal, env_id: u32) -> FlowResult<RVal> {
        match fun_arg {
            RVal::Closure(_) | RVal::Builtin(_) => Ok(fun_arg),
            RVal::Symbol(s) => self.lookup_var(env_id, &s, true),
            RVal::Null
            | RVal::MissingArg
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Env(_)
            | RVal::S4(_) => {
                let fname = to_chr_vec(&fun_arg)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("invalid 'FUN' argument"))?;
                self.lookup_var(env_id, &fname, true)
            }
        }
    }

    /// Evaluates string & regex builtins (`paste`, `paste0`, `sprintf`, `nchar`, `substr`, `toupper`, `tolower`, `trimws`, `grep*`, `*sub`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates regex compilation or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_string_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "paste" | "paste0" => {
                let default_sep = if name == "paste0" { "" } else { " " };
                let mut sep = default_sep.to_owned();
                let mut collapse: Option<String> = None;
                let mut cols: Vec<Vec<Option<String>>> = Vec::new();
                for (t, v) in args {
                    match t.as_deref() {
                        Some("sep") if name == "paste" => {
                            sep = to_chr_vec(v)?
                                .first()
                                .cloned()
                                .flatten()
                                .unwrap_or_default();
                        }
                        Some("collapse") => {
                            if !matches!(v, RVal::Null) {
                                collapse = to_chr_vec(v)?.first().cloned().flatten();
                            }
                        }
                        _ => cols.push(to_chr_vec(v)?),
                    }
                }
                if cols.is_empty() || cols.iter().any(Vec::is_empty) {
                    return Ok(EvalOutput::vis(if collapse.is_some() {
                        RVal::scalar_str("")
                    } else {
                        RVal::chr_vec(Vec::new())
                    }));
                }
                let max_n = cols.iter().map(Vec::len).max().unwrap_or(0);
                let mut rows = Vec::with_capacity(max_n);
                for r in 0..max_n {
                    let row_str = cols
                        .iter()
                        .map(|c| {
                            c.get(r.checked_rem(c.len()).unwrap_or(0))
                                .and_then(Option::as_deref)
                                .unwrap_or("NA")
                        })
                        .collect::<Vec<_>>()
                        .join(&sep);
                    rows.push(row_str);
                }
                if let Some(col_sep) = collapse {
                    Ok(EvalOutput::vis(RVal::scalar_str(rows.join(&col_sep))))
                } else {
                    Ok(EvalOutput::vis(RVal::chr_vec(
                        rows.into_iter().map(Some).collect(),
                    )))
                }
            }
            "sprintf" => {
                let fmt_s = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let mut out = String::new();
                let mut arg_idx: usize = 1;
                let mut chars = fmt_s.chars().peekable();
                let mut warns = Vec::new();
                while let Some(ch) = chars.next() {
                    if ch != '%' {
                        out.push(ch);
                        continue;
                    }
                    if chars.peek() == Some(&'%') {
                        let _ = chars.next();
                        out.push('%');
                        continue;
                    }
                    let mut spec = String::new();
                    while let Some(&c) = chars.peek() {
                        let _ = chars.next();
                        if matches!(c, 'd' | 'i' | 'f' | 'e' | 'g' | 's' | 'x' | 'X') {
                            let av = args.get(arg_idx).map_or(&RVal::Null, |(_, v)| v);
                            arg_idx = arg_idx.saturating_add(1);
                            match c {
                                'd' | 'i' => {
                                    let iv = to_int_vec(av, &mut warns)?
                                        .first()
                                        .and_then(|x| x.to_finite_i32())
                                        .unwrap_or(0);
                                    out.push_str(&iv.to_string());
                                }
                                'f' | 'e' | 'g' => {
                                    let dv = to_dbl_vec(av, &mut warns)?
                                        .first()
                                        .copied()
                                        .map_or(0.0, RDouble::to_f64);
                                    let prec = spec
                                        .split_once('.')
                                        .and_then(|(_, p)| p.parse::<usize>().ok())
                                        .unwrap_or(6);
                                    let _ = write!(out, "{dv:.prec$}");
                                }
                                _ => {
                                    let sv = to_chr_vec(av)?
                                        .first()
                                        .cloned()
                                        .flatten()
                                        .unwrap_or_else(|| "NA".to_owned());
                                    out.push_str(&sv);
                                }
                            }
                            break;
                        }
                        spec.push(c);
                    }
                }
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(RVal::scalar_str(out)))
            }
            "nchar" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let chrs = to_chr_vec(x)?;
                let lens = chrs
                    .into_iter()
                    .map(|opt| {
                        opt.and_then(|s| i32::try_from(s.chars().count()).ok())
                            .and_then(RInteger::from_finite_i32)
                            .unwrap_or(RInteger::NA)
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::int_vec(lens)))
            }
            "substr" | "substring" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0)
                    .or_else(|| Self::arg_by_tag_or_pos(args, "text", 0))
                    .unwrap_or(&RVal::Null);
                let mut warns = Vec::new();
                let start_1 = Self::arg_by_tag_or_pos(args, "start", 1)
                    .or_else(|| Self::arg_by_tag_or_pos(args, "first", 1))
                    .and_then(|v| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(1)
                    .max(1);
                let stop_1 = Self::arg_by_tag_or_pos(args, "stop", 2)
                    .or_else(|| Self::arg_by_tag_or_pos(args, "last", 2))
                    .and_then(|v| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(1_000_000);
                self.flush_warnings(warns, env_id)?;
                let st_zb = usize::try_from(start_1.saturating_sub(1)).unwrap_or(0);
                let len_take =
                    usize::try_from(stop_1.saturating_sub(start_1).saturating_add(1)).unwrap_or(0);
                let out = to_chr_vec(x)?
                    .into_iter()
                    .map(|opt| {
                        opt.map(|s| s.chars().skip(st_zb).take(len_take).collect::<String>())
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::chr_vec(out)))
            }
            "toupper" | "tolower" | "trimws" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let out = to_chr_vec(x)?
                    .into_iter()
                    .map(|opt| {
                        opt.map(|s| match name {
                            "toupper" => s.to_uppercase(),
                            "tolower" => s.to_lowercase(),
                            _ => s.trim().to_owned(),
                        })
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::chr_vec(out)))
            }
            "grep" | "grepl" => {
                let pat = Self::arg_by_tag_or_pos(args, "pattern", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("invalid 'pattern' argument"))?;
                let x = Self::arg_by_tag_or_pos(args, "x", 1).unwrap_or(&RVal::Null);
                let re = Regex::new(&pat).map_err(|e| rt_err(format!("invalid regex: {e}")))?;
                let chrs = to_chr_vec(x)?;
                if name == "grepl" {
                    let out = chrs
                        .into_iter()
                        .map(|opt| RLogical::from_bool(opt.is_some_and(|s| re.is_match(&s))))
                        .collect();
                    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
                } else {
                    let hits = chrs
                        .into_iter()
                        .enumerate()
                        .filter_map(|(i, opt)| {
                            opt.is_some_and(|s| re.is_match(&s))
                                .then(|| {
                                    RInteger::from_finite_i32(
                                        i32::try_from(i.saturating_add(1)).unwrap_or(1),
                                    )
                                })
                                .flatten()
                        })
                        .collect();
                    Ok(EvalOutput::vis(RVal::int_vec(hits)))
                }
            }
            "sub" | "gsub" => {
                let pat = Self::arg_by_tag_or_pos(args, "pattern", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("invalid 'pattern' argument"))?;
                let rep = Self::arg_by_tag_or_pos(args, "replacement", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let x = Self::arg_by_tag_or_pos(args, "x", 2).unwrap_or(&RVal::Null);
                let re = Regex::new(&pat).map_err(|e| rt_err(format!("invalid regex: {e}")))?;
                let out = to_chr_vec(x)?
                    .into_iter()
                    .map(|opt| {
                        opt.map(|s| {
                            if name == "gsub" {
                                re.replace_all(&s, rep.as_str()).into_owned()
                            } else {
                                re.replace(&s, rep.as_str()).into_owned()
                            }
                        })
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::chr_vec(out)))
            }
            _ => {
                // `strsplit(x, split)`
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let sp = Self::arg_by_tag_or_pos(args, "split", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let lists = to_chr_vec(x)?
                    .into_iter()
                    .map(|opt| {
                        opt.map_or_else(
                            || RVal::scalar_chr(None),
                            |s| {
                                let parts: Vec<Option<String>> = if sp.is_empty() {
                                    s.chars().map(|c| Some(c.to_string())).collect()
                                } else {
                                    s.split(&sp).map(|p| Some(p.to_owned())).collect()
                                };
                                RVal::chr_vec(parts)
                            },
                        )
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::list_with_names(lists, None)))
            }
        }
    }

    /// Evaluates NSE, call-stack introspection, and variadic `...` builtins (`call`, `eval`, `do.call`, `match.call`, `Recall`, `sys.*`, `parent.frame`, `...*`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates frame bounds or call construction errors.
    #[allow(clippy::too_many_lines)]
    fn eval_nse_stack_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "call" => {
                let fname = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("first argument must be a character string"))?;
                let call_args = args.into_iter().skip(1).collect();
                Ok(EvalOutput::vis(RVal::make_call(
                    RVal::Symbol(fname),
                    call_args,
                )))
            }
            "eval" => {
                let expr = Self::arg_by_tag_or_pos(&args, "expr", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let envir = Self::arg_by_tag_or_pos(&args, "envir", 1)
                    .cloned()
                    .unwrap_or(RVal::Env(env_id));
                let enclos = Self::arg_by_tag_or_pos(&args, "enclos", 2).cloned();
                self.eval_in_envir_or_mask(&expr, &envir, enclos.as_ref(), env_id)
            }
            "do.call" => {
                let what = Self::arg_by_tag_or_pos(&args, "what", 0)
                    .cloned()
                    .ok_or_else(|| rt_err("missing 'what' in do.call"))?;
                let arg_list = Self::arg_by_tag_or_pos(&args, "args", 1)
                    .cloned()
                    .ok_or_else(|| rt_err("'args' must be a list"))?;
                let call_env = match Self::arg_by_tag_or_pos(&args, "envir", 3) {
                    Some(RVal::Env(eid)) => *eid,
                    _ => env_id,
                };
                let RVal::List(lb) = arg_list else {
                    return Err(rt_err("second argument must be a list").into());
                };
                let fn_val = self.resolve_fun_arg(what, call_env)?;
                let call_args: Vec<(Option<String>, RVal)> = lb
                    .elems
                    .iter()
                    .enumerate()
                    .map(|(i, e)| {
                        let tag = lb
                            .attrs
                            .names
                            .as_ref()
                            .and_then(|n| n.get(i))
                            .cloned()
                            .flatten()
                            .filter(|s| !s.is_empty());
                        (tag, e.clone())
                    })
                    .collect();
                self.invoke_evaluated_callable(fn_val, call_args, call_env)
            }
            "match.call" => {
                let expand_dots = Self::arg_by_tag_or_pos(&args, "expand.dots", 2)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let def_val = if let Some(dv) = Self::arg_by_tag_or_pos(&args, "definition", 0)
                    && !matches!(dv, RVal::Null)
                {
                    dv.clone()
                } else {
                    self.call_stack
                        .last()
                        .map_or(RVal::Null, |f| f.func.clone())
                };
                let raw_call = if let Some(cv) = Self::arg_by_tag_or_pos(&args, "call", 1)
                    && !matches!(cv, RVal::Null)
                {
                    cv.clone()
                } else {
                    self.call_stack
                        .last()
                        .map_or(RVal::Null, |f| f.call_expr.clone())
                };
                Ok(EvalOutput::vis(Self::canonicalize_match_call(
                    &def_val,
                    &raw_call,
                    expand_dots,
                )?))
            }
            "Recall" => {
                let Some(top) = self.call_stack.last().cloned() else {
                    return Err(rt_err("'Recall' called from outside a closure").into());
                };
                self.invoke_evaluated_callable(top.func, args, env_id)
            }
            "sys.nframe" => {
                let n = i32::try_from(self.call_stack.len()).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(n).unwrap_or(RInteger::ZERO),
                )))
            }
            "sys.parent" => {
                let mut warns = Vec::new();
                let steps = args
                    .first()
                    .and_then(|(_, v)| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(1)
                    .max(1);
                self.flush_warnings(warns, env_id)?;
                let mut cur_num = self.call_stack.len();
                for _ in 0..steps {
                    if cur_num == 0 {
                        break;
                    }
                    cur_num = self
                        .call_stack
                        .get(cur_num.saturating_sub(1))
                        .map_or(0, |f| f.caller_frame_num);
                }
                let p = i32::try_from(cur_num).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(p).unwrap_or(RInteger::ZERO),
                )))
            }
            "parent.frame" => {
                let p_num_out = self.eval_nse_stack_builtin("sys.parent", args, env_id)?;
                let mut warns = Vec::new();
                let p_num = to_int_vec(&p_num_out.value, &mut warns)
                    .ok()
                    .and_then(|v| v.first().copied())
                    .and_then(rook_core::RInteger::to_finite_i32)
                    .unwrap_or(0);
                if p_num <= 0 {
                    Ok(EvalOutput::vis(RVal::Env(Self::GLOBAL_ENV)))
                } else {
                    let idx = usize::try_from(p_num.saturating_sub(1)).unwrap_or(0);
                    let eid = self
                        .call_stack
                        .get(idx)
                        .map_or(Self::GLOBAL_ENV, |f| f.env_id);
                    Ok(EvalOutput::vis(RVal::Env(eid)))
                }
            }
            "sys.frame" | "sys.function" | "sys.call" => {
                let mut warns = Vec::new();
                let which = args
                    .first()
                    .and_then(|(_, v)| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(0);
                self.flush_warnings(warns, env_id)?;
                if name == "sys.frame" && which == 0 {
                    return Ok(EvalOutput::vis(RVal::Env(Self::GLOBAL_ENV)));
                }
                let idx = match which.cmp(&0) {
                    core::cmp::Ordering::Equal => self.call_stack.len().checked_sub(1),
                    core::cmp::Ordering::Greater => usize::try_from(which.saturating_sub(1)).ok(),
                    core::cmp::Ordering::Less => {
                        let back = usize::try_from(which.saturating_neg()).unwrap_or(1);
                        self.call_stack.len().checked_sub(back)
                    }
                };
                let Some(frame) = idx.and_then(|i| self.call_stack.get(i)) else {
                    return Err(rt_err("not that many frames on the stack").into());
                };
                let val = match name {
                    "sys.frame" => RVal::Env(frame.env_id),
                    "sys.function" => frame.func.clone(),
                    _ => frame.call_expr.clone(),
                };
                Ok(EvalOutput::vis(val))
            }
            "...length" => {
                let dots = self.find_dots(env_id)?;
                let len = i32::try_from(dots.len()).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(len).unwrap_or(RInteger::ZERO),
                )))
            }
            "...elt" => {
                let n = self
                    .opt_usize_arg(args.first().map(|(_, v)| v), env_id)?
                    .ok_or_else(|| rt_err("incorrect '...elt' index"))?;
                Ok(EvalOutput::vis(self.eval_dot_elt(env_id, n)?))
            }
            _ => {
                // `...names()`
                let dots = self.find_dots(env_id)?;
                let any_named = dots
                    .iter()
                    .any(|(t, _)| t.as_ref().is_some_and(|s| !s.is_empty()));
                if !any_named {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let nms = dots
                    .into_iter()
                    .map(|(t, _)| Some(t.unwrap_or_default()))
                    .collect();
                Ok(EvalOutput::vis(RVal::chr_vec(nms)))
            }
        }
    }

    /// Canonicalizes `raw_call` against `def_val`'s formals for `match.call(expand.dots)`.
    ///
    /// # Arguments
    /// * `def_val` - Target [`RVal::Closure`].
    /// * `raw_call` - Originating [`RVal::Call`].
    /// * `expand_dots` - Whether `...` expands inline (`true`) or wraps in `pairlist(...)` (`false`).
    ///
    /// # Returns
    /// Canonicalized [`RVal::Call`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `def_val` or `raw_call` is invalid.
    fn canonicalize_match_call(
        def_val: &RVal,
        raw_call: &RVal,
        expand_dots: bool,
    ) -> FlowResult<RVal> {
        let RVal::Closure(cl) = def_val else {
            return Err(rt_err("invalid 'definition' argument").into());
        };
        let RVal::Call(lc) = raw_call else {
            return Err(rt_err("invalid 'call' argument").into());
        };
        let dots_pos = cl.params.iter().position(|p| p.is_dots);
        let partial_limit = dots_pos.unwrap_or(cl.params.len());
        let mut matched: Vec<Option<RVal>> = vec![None; cl.params.len()];
        let mut used = vec![false; lc.args.len()];

        for (ai, (atag, aexpr)) in lc.args.iter().enumerate() {
            if let Some(t) = atag
                && !t.is_empty()
                && let Some(pi) = cl.params.iter().position(|p| !p.is_dots && p.name == *t)
            {
                let _ = matched.get_mut(pi).map(|slot| *slot = Some(aexpr.clone()));
                let _ = used.get_mut(ai).map(|u| *u = true);
            }
        }
        for (ai, (atag, aexpr)) in lc.args.iter().enumerate() {
            if used.get(ai).copied().unwrap_or(false) {
                continue;
            }
            if let Some(t) = atag
                && !t.is_empty()
                && let Some((pi, _)) =
                    cl.params
                        .iter()
                        .take(partial_limit)
                        .enumerate()
                        .find(|(pi, p)| {
                            matched.get(*pi).and_then(Option::as_ref).is_none()
                                && p.name.starts_with(t)
                        })
            {
                let _ = matched.get_mut(pi).map(|slot| *slot = Some(aexpr.clone()));
                let _ = used.get_mut(ai).map(|u| *u = true);
            }
        }

        let mut next_f: usize = 0;
        let mut dots_items: Vec<(Option<String>, RVal)> = Vec::new();
        for (ai, (atag, aexpr)) in lc.args.iter().enumerate() {
            if used.get(ai).copied().unwrap_or(false) {
                continue;
            }
            if atag.as_ref().is_none_or(String::is_empty) {
                while next_f < partial_limit
                    && matched.get(next_f).and_then(Option::as_ref).is_some()
                {
                    next_f = next_f.saturating_add(1);
                }
                if next_f < partial_limit {
                    let _ = matched
                        .get_mut(next_f)
                        .map(|slot| *slot = Some(aexpr.clone()));
                    next_f = next_f.saturating_add(1);
                    continue;
                }
            }
            dots_items.push((atag.clone(), aexpr.clone()));
        }

        let mut out_args = Vec::new();
        for (pi, p) in cl.params.iter().enumerate() {
            if p.is_dots {
                if !dots_items.is_empty() {
                    if expand_dots {
                        out_args.extend(dots_items.clone());
                    } else {
                        let any_n = dots_items
                            .iter()
                            .any(|(t, _)| t.as_ref().is_some_and(|s| !s.is_empty()));
                        let pl_names = any_n.then(|| {
                            dots_items
                                .iter()
                                .map(|(t, _)| Some(t.clone().unwrap_or_default()))
                                .collect()
                        });
                        let pl = RVal::List(Rc::new(ListBox {
                            elems: dots_items.iter().map(|(_, v)| v.clone()).collect(),
                            is_pairlist: true,
                            is_expr_vec: false,
                            attrs: RAttrs {
                                names: pl_names,
                                ..RAttrs::default()
                            },
                        }));
                        out_args.push((Some("...".to_owned()), pl));
                    }
                }
            } else if let Some(Some(expr)) = matched.get(pi)
                && !matches!(expr, RVal::MissingArg)
            {
                out_args.push((Some(p.name.clone()), expr.clone()));
            }
        }
        Ok(RVal::make_call(lc.head.clone(), out_args))
    }

    /// Evaluates environment & closure inspection builtins (`new.env`, `emptyenv`, `baseenv`, `globalenv`, `environment`, `ls`, `get`, `exists`, `rm`, `formals`, `trace`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid environment or missing binding errors.
    #[allow(clippy::too_many_lines)]
    fn eval_env_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "emptyenv" => Ok(EvalOutput::vis(RVal::Env(Self::EMPTY_ENV))),
            "baseenv" => Ok(EvalOutput::vis(RVal::Env(Self::BASE_ENV))),
            "globalenv" => Ok(EvalOutput::vis(RVal::Env(Self::GLOBAL_ENV))),
            "new.env" => {
                let parent_val = Self::arg_by_tag_or_pos(args, "parent", 1)
                    .cloned()
                    .unwrap_or(RVal::Env(env_id));
                let RVal::Env(pid) = parent_val else {
                    return Err(rt_err("must specify an environment as 'parent'").into());
                };
                Ok(EvalOutput::vis(RVal::Env(self.alloc_env(Some(pid)))))
            }
            "environment" => {
                let fun_opt = args.first().map(|(_, v)| v);
                match fun_opt {
                    None | Some(RVal::Null) => Ok(EvalOutput::vis(RVal::Env(env_id))),
                    Some(RVal::Closure(cl)) => Ok(EvalOutput::vis(RVal::Env(cl.env_id))),
                    Some(v) => Ok(EvalOutput::vis(
                        v.attrs()
                            .and_then(|a| a.custom.get(".Environment").cloned())
                            .unwrap_or(RVal::Null),
                    )),
                }
            }
            "ls" => {
                let target_eid = match Self::arg_by_tag_or_pos(args, "envir", 0)
                    .or_else(|| Self::arg_by_tag_or_pos(args, "name", 0))
                {
                    Some(RVal::Env(eid)) => *eid,
                    None => env_id,
                    _ => return Err(rt_err("invalid 'envir' argument").into()),
                };
                let all_names = Self::arg_by_tag_or_pos(args, "all.names", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                let mut keys: Vec<Option<String>> = usize::try_from(target_eid)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .map_or_default(|e| {
                        e.bindings
                            .keys()
                            .filter(|k| all_names || !k.starts_with('.'))
                            .cloned()
                            .map(Some)
                            .collect()
                    });
                keys.sort();
                Ok(EvalOutput::vis(RVal::chr_vec(keys)))
            }
            "get" | "exists" => {
                let x_v = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let sym = to_chr_vec(x_v)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("invalid first argument"))?;
                let start_eid = match Self::arg_by_tag_or_pos(args, "envir", 1) {
                    Some(RVal::Env(eid)) => *eid,
                    None => env_id,
                    _ => return Err(rt_err("invalid 'envir' argument").into()),
                };
                let inherits = Self::arg_by_tag_or_pos(args, "inherits", 2)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let mode_str = Self::arg_by_tag_or_pos(args, "mode", 3)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_else(|| "any".to_owned());
                let fn_only = mode_str == "function";

                let mut cur = Some(start_eid);
                while let Some(eid) = cur {
                    let has_key = usize::try_from(eid)
                        .ok()
                        .and_then(|i| self.envs.get(i))
                        .is_some_and(|e| e.bindings.contains_key(&sym));
                    let parent_opt = usize::try_from(eid)
                        .ok()
                        .and_then(|i| self.envs.get(i))
                        .and_then(|e| e.parent);
                    if has_key {
                        let val = self.lookup_var(eid, &sym, false)?;
                        if !fn_only || matches!(val, RVal::Closure(_) | RVal::Builtin(_)) {
                            return if name == "exists" {
                                Ok(EvalOutput::vis(RVal::scalar_bool(true)))
                            } else {
                                Ok(EvalOutput::vis(val))
                            };
                        }
                    }
                    cur = if inherits { parent_opt } else { None };
                }
                if name == "exists" {
                    Ok(EvalOutput::vis(RVal::scalar_bool(false)))
                } else {
                    Err(rt_err(format!("object '{sym}' not found")).into())
                }
            }
            "rm" => {
                let target_eid = match Self::arg_by_tag_or_pos(args, "envir", usize::MAX) {
                    Some(RVal::Env(eid)) => *eid,
                    _ => env_id,
                };
                let mut to_remove = Vec::new();
                for (t, v) in args {
                    if t.as_deref() == Some("envir") {
                        continue;
                    }
                    for s in to_chr_vec(v)?.into_iter().flatten() {
                        to_remove.push(s);
                    }
                }
                let idx = usize::try_from(target_eid).unwrap_or(usize::MAX);
                let mut bump_s3 = false;
                if let Some(env) = self.envs.get_mut(idx) {
                    for k in to_remove {
                        if env.bindings.remove(&k).is_some() && is_s3_dotted_binding(&k) {
                            bump_s3 = true;
                        }
                    }
                }
                if bump_s3 {
                    self.s3_dispatch_epoch.bump();
                }
                Ok(EvalOutput::invis(RVal::Null))
            }
            "formals" => {
                let fn_v = args.first().map_or(&RVal::Null, |(_, v)| v);
                let RVal::Closure(cl) = fn_v else {
                    return Ok(EvalOutput::vis(RVal::Null));
                };
                if cl.params.is_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let names = Some(cl.params.iter().map(|p| Some(p.name.clone())).collect());
                let elems = cl
                    .params
                    .iter()
                    .map(|p| {
                        p.default_expr
                            .clone()
                            .unwrap_or(RVal::Symbol(String::new()))
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: true,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names,
                        ..RAttrs::default()
                    },
                }))))
            }
            _ => Ok(EvalOutput::invis(RVal::Null)),
        }
    }

    /// Evaluates condition & restart builtins (`stop`, `warning`, `message`, `simple*`, `conditionMessage`, `invokeRestart`, `globalCallingHandlers`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates signaled errors or restart jumps.
    fn eval_condition_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "globalCallingHandlers" => Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None))),
            "simpleError" | "simpleWarning" | "simpleMessage" => {
                let msg = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let kind = match name {
                    "simpleError" => "error",
                    "simpleWarning" => "warning",
                    _ => "message",
                };
                Ok(EvalOutput::vis(Self::make_condition_obj(
                    msg,
                    vec![name.to_owned(), kind.to_owned(), "condition".to_owned()],
                )))
            }
            "conditionMessage" => {
                let c = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_str(
                    Self::extract_condition_message(c),
                )))
            }
            "stop" => {
                let fallback = Ok(EvalOutput::invis(RVal::Null));
                if let Some((_, first)) = args.first()
                    && self.eval_inherits(first, &[Some("condition".to_owned())], false)
                        == RVal::scalar_bool(true)
                {
                    return self
                        .signal_condition(first.clone(), true, env_id)
                        .and(fallback);
                }
                let msg = Self::concat_condition_args(&args)?;
                let cond = Self::make_condition_obj(
                    msg,
                    vec![
                        "simpleError".to_owned(),
                        "error".to_owned(),
                        "condition".to_owned(),
                    ],
                );
                self.signal_condition(cond, true, env_id).and(fallback)
            }
            "warning" => {
                let msg = Self::concat_condition_args(&args)?;
                self.signal_warning(&msg, env_id)?;
                Ok(EvalOutput::invis(RVal::scalar_str(msg)))
            }
            "message" => {
                let msg = Self::concat_condition_args(&args)?;
                self.signal_message(&msg, env_id)?;
                Ok(EvalOutput::invis(RVal::Null))
            }
            _ => {
                // `invokeRestart(r, ...)`
                let rname = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("invalid restart name"))?;
                let r_args: Vec<RVal> = args.into_iter().skip(1).map(|(_, v)| v).collect();
                self.invoke_restart_by_name(&rname, r_args)
            }
        }
    }

    /// Concatenates character arguments passed to `stop(...)`, `warning(...)`, or `message(...)`.
    ///
    /// # Arguments
    /// * `args` - `(tag, RVal)` slice.
    ///
    /// # Returns
    /// Concatenated message string.
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn concat_condition_args(args: &[(Option<String>, RVal)]) -> FlowResult<String> {
        let mut out = String::new();
        for (t, v) in args {
            if matches!(
                t.as_deref(),
                Some("call." | "immediate." | "domain" | "appendLF")
            ) {
                continue;
            }
            for s in to_chr_vec(v)?.into_iter().flatten() {
                out.push_str(&s);
            }
        }
        Ok(out)
    }

    /// Transfers control to the innermost active restart named `rname`.
    ///
    /// # Arguments
    /// * `rname` - Restart name.
    /// * `r_args` - Evaluated arguments passed to restart handler.
    ///
    /// # Returns
    /// Never returns `Ok` (always unwinds with `EvalFlow::RestartJump` or `EvalFlow::Error`).
    ///
    /// # Errors
    /// Returns [`EvalFlow::RestartJump`] when found, or [`EvalFlow::Error`] when no restart matches.
    pub fn invoke_restart_by_name(&self, rname: &str, r_args: Vec<RVal>) -> FlowResult {
        if let Some(entry) = self.restart_stack.iter().rev().find(|r| r.name == rname) {
            return Err(EvalFlow::RestartJump {
                restart_id: entry.id,
                args: r_args,
            });
        }
        Err(rt_err(format!("no 'restart' '{rname}' found")).into())
    }

    /// Evaluates S3 `registerS3method` and core S4 class, generic, method, and slot builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid class/slot/dispatch errors.
    #[allow(clippy::too_many_lines)]
    fn eval_s3_s4_reg_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "registerS3method" => {
                let gen_name = Self::arg_by_tag_or_pos(&args, "genname", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("invalid 'genname'"))?;
                let cls = Self::arg_by_tag_or_pos(&args, "class", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("invalid 'class'"))?;
                let method = Self::arg_by_tag_or_pos(&args, "method", 2)
                    .cloned()
                    .ok_or_else(|| rt_err("missing 'method'"))?;
                let fn_v = self.resolve_fun_arg(method, env_id)?;
                self.s3_registry.insert((gen_name, cls), fn_v);
                self.s3_dispatch_epoch.bump();
                Ok(EvalOutput::invis(RVal::Null))
            }
            "setClass" => {
                let cname = Self::arg_by_tag_or_pos(&args, "Class", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing 'Class'"))?;
                let mut slots = BTreeMap::new();
                if let Some(sv) = Self::arg_by_tag_or_pos(&args, "slots", 1) {
                    let stypes = to_chr_vec(sv)?;
                    if let Some(snms) = sv.attrs().and_then(|a| a.names.as_ref()) {
                        for (nm_opt, ty_opt) in snms.iter().zip(stypes) {
                            if let (Some(nm), Some(ty)) = (nm_opt, ty_opt) {
                                slots.insert(nm.clone(), ty);
                            }
                        }
                    }
                }
                let contains = if let Some(cv) = Self::arg_by_tag_or_pos(&args, "contains", 2) {
                    to_chr_vec(cv)?.into_iter().flatten().collect()
                } else {
                    Vec::new()
                };
                self.s4_classes.insert(
                    cname.clone(),
                    S4ClassDef {
                        name: cname.clone(),
                        slots,
                        contains,
                    },
                );
                Ok(EvalOutput::invis(RVal::scalar_str(cname)))
            }
            "setGeneric" => {
                let gname = Self::arg_by_tag_or_pos(&args, "name", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing 'name' in setGeneric"))?;
                let def_fn = Self::arg_by_tag_or_pos(&args, "def", 1)
                    .cloned()
                    .ok_or_else(|| rt_err("missing 'def' in setGeneric"))?;
                let param_names = if let RVal::Closure(ref cl) = def_fn {
                    cl.params
                        .iter()
                        .filter(|p| !p.is_dots)
                        .map(|p| p.name.clone())
                        .collect()
                } else {
                    Vec::new()
                };
                self.s4_generics.insert(
                    gname.clone(),
                    S4GenericDef {
                        param_names,
                        methods: Vec::new(),
                    },
                );
                self.set_var(Self::GLOBAL_ENV, gname.clone(), def_fn);
                // CRITICAL: `setGeneric` returns `name` VISIBLY (`10_oop/06:27`)!
                Ok(EvalOutput::vis(RVal::scalar_str(gname)))
            }
            "standardGeneric" => {
                let gname = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing generic name"))?;
                self.dispatch_s4_standard_generic(&gname, env_id)
            }
            "signature" => {
                let mut warns = Vec::new();
                combine_c(&args, &mut warns)
                    .map_err(EvalFlow::from)
                    .and_then(|res| {
                        self.flush_warnings(warns, env_id)
                            .map(|()| EvalOutput::vis(res))
                    })
            }
            "setMethod" => {
                let fname = Self::arg_by_tag_or_pos(&args, "f", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing 'f' in setMethod"))?;
                let sig_val = Self::arg_by_tag_or_pos(&args, "signature", 1)
                    .ok_or_else(|| rt_err("missing 'signature'"))?;
                let def_fn = Self::arg_by_tag_or_pos(&args, "definition", 2)
                    .cloned()
                    .ok_or_else(|| rt_err("missing 'definition'"))?;
                let sig_vec: Vec<String> = to_chr_vec(sig_val)?.into_iter().flatten().collect();
                let Some(gen_def) = self.s4_generics.get_mut(&fname) else {
                    return Err(rt_err(format!("no generic function '{fname}' found")).into());
                };
                let ordered_sig =
                    if let Some(sig_nms) = sig_val.attrs().and_then(|a| a.names.as_ref()) {
                        gen_def
                            .param_names
                            .iter()
                            .map(|pname| {
                                sig_nms
                                    .iter()
                                    .position(|n| n.as_deref() == Some(pname.as_str()))
                                    .and_then(|pos| sig_vec.get(pos).cloned())
                                    .unwrap_or_else(|| "ANY".to_owned())
                            })
                            .collect()
                    } else {
                        sig_vec
                    };
                gen_def.methods.push(S4MethodDef {
                    signature: ordered_sig,
                    method_fn: def_fn,
                });
                Ok(EvalOutput::invis(RVal::scalar_str(fname)))
            }
            "new" => {
                let cname = Self::arg_by_tag_or_pos(&args, "Class", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing 'Class' in new()"))?;
                let mut named_slots = Vec::new();
                for (idx, (t, v)) in args.into_iter().enumerate() {
                    if t.as_deref() == Some("Class") || (idx == 0 && t.is_none()) {
                        continue;
                    }
                    if let Some(k) = t {
                        named_slots.push((k, v));
                    }
                }
                Ok(EvalOutput::vis(self.instantiate_s4(&cname, named_slots)?))
            }
            "slot" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                let sname = Self::arg_by_tag_or_pos(&args, "name", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let RVal::S4(s4) = obj else {
                    return Err(rt_err("object is not S4").into());
                };
                let val = s4
                    .slots
                    .get(&sname)
                    .cloned()
                    .ok_or_else(|| rt_err(format!("no slot of name \"{sname}\"")))?;
                Ok(EvalOutput::vis(val))
            }
            "isS4" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(matches!(x, RVal::S4(_)))))
            }
            _ => {
                // `is(object, class2)`
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                let cls2 = Self::arg_by_tag_or_pos(&args, "class2", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                Ok(EvalOutput::vis(RVal::scalar_bool(
                    self.s4_value_matches_class(obj, &cls2),
                )))
            }
        }
    }

    /// Evaluates R's `identical(x, y)` (comparing storage kind, `CompactSeq` == `Integer`, `NA_real_` vs `NaN`, and all attributes).
    ///
    /// # Arguments
    /// * `x` - Left [`RVal`].
    /// * `y` - Right [`RVal`].
    ///
    /// # Returns
    /// `true` iff `x` and `y` are strictly identical in R semantics.
    #[must_use]
    pub fn r_identical(&self, x: &RVal, y: &RVal) -> bool {
        let xa = x.attrs();
        let ya = y.attrs();
        if !self.attrs_identical(xa, ya) {
            return false;
        }
        match (x, y) {
            (RVal::Null, RVal::Null) | (RVal::MissingArg, RVal::MissingArg) => true,
            (RVal::Symbol(a), RVal::Symbol(b)) | (RVal::Builtin(a), RVal::Builtin(b)) => a == b,
            (RVal::Env(a), RVal::Env(b)) => a == b,
            (RVal::Closure(a), RVal::Closure(b)) => a.id == b.id,
            (RVal::CompactSeq(sa, ma, _), RVal::CompactSeq(sb, mb, _)) => {
                ma == mb && sa.start == sb.start && sa.step == sb.step && sa.len == sb.len
            }
            (RVal::CompactSeq(seq, mode, _), RVal::Atomic(vb))
            | (RVal::Atomic(vb), RVal::CompactSeq(seq, mode, _)) => match (mode, &vb.storage) {
                (CompactSeqMode::Integer, AtomicStorage::Integer(iv)) => {
                    u64::try_from(iv.len()).unwrap_or(u64::MAX) == seq.len
                        && iv.iter().enumerate().all(|(i, ri)| {
                            let exp = seq.get_zero_based(u64::try_from(i).unwrap_or(0));
                            ri.to_finite_i32().map(i64::from) == exp
                        })
                }
                (CompactSeqMode::Double, AtomicStorage::Double(dv)) => {
                    u64::try_from(dv.len()).unwrap_or(u64::MAX) == seq.len
                        && dv.iter().enumerate().all(|(i, rd)| {
                            let exp = seq
                                .get_zero_based(u64::try_from(i).unwrap_or(0))
                                .unwrap_or(0);
                            !rd.is_na_or_nan()
                                && (rd.to_f64() - rook_rt::seq::i64_to_f64_approx(exp)).abs() == 0.0
                        })
                }
                _ => false,
            },
            (RVal::Atomic(va), RVal::Atomic(vb)) => match (&va.storage, &vb.storage) {
                (AtomicStorage::Double(da), AtomicStorage::Double(db)) => {
                    da.len() == db.len()
                        && da.iter().zip(db).all(|(a, b)| {
                            (a.is_na_real() && b.is_na_real())
                                || (a.is_nan_not_na() && b.is_nan_not_na())
                                || (!a.is_na_or_nan()
                                    && !b.is_na_or_nan()
                                    && (a.to_f64() - b.to_f64()).abs() == 0.0)
                        })
                }
                (sa, sb) => sa == sb,
            },
            (RVal::List(la), RVal::List(lb)) => {
                la.is_pairlist == lb.is_pairlist
                    && la.is_expr_vec == lb.is_expr_vec
                    && la.elems.len() == lb.elems.len()
                    && la
                        .elems
                        .iter()
                        .zip(&lb.elems)
                        .all(|(ea, eb)| self.r_identical(ea, eb))
            }
            (RVal::Call(ca), RVal::Call(cb)) => {
                self.r_identical(&ca.head, &cb.head)
                    && ca.args.len() == cb.args.len()
                    && ca
                        .args
                        .iter()
                        .zip(&cb.args)
                        .all(|((ta, va), (tb, vb))| ta == tb && self.r_identical(va, vb))
            }
            (RVal::S4(sa), RVal::S4(sb)) => {
                sa.class_name == sb.class_name
                    && sa.slots.len() == sb.slots.len()
                    && sa
                        .slots
                        .iter()
                        .all(|(k, v)| sb.slots.get(k).is_some_and(|ov| self.r_identical(v, ov)))
            }
            _ => false,
        }
    }

    /// Compares optional [`RAttrs`] for `identical`.
    ///
    /// # Arguments
    /// * `a` - Left optional attributes.
    /// * `b` - Right optional attributes.
    ///
    /// # Returns
    /// `true` iff attributes match identically.
    fn attrs_identical(&self, a: Option<&RAttrs>, b: Option<&RAttrs>) -> bool {
        let empty = RAttrs::default();
        let ra = a.unwrap_or(&empty);
        let rb = b.unwrap_or(&empty);
        ra.names == rb.names
            && ra.dim == rb.dim
            && ra.dimnames == rb.dimnames
            && ra.class == rb.class
            && ra.custom.len() == rb.custom.len()
            && ra
                .custom
                .iter()
                .all(|(k, v)| rb.custom.get(k).is_some_and(|ov| self.r_identical(v, ov)))
    }

    /// Evaluates `all.equal(target, current)` (`TRUE` when equal within `1.5e-8`, character diff otherwise).
    ///
    /// # Arguments
    /// * `x` - Target [`RVal`].
    /// * `y` - Current [`RVal`].
    ///
    /// # Returns
    /// `TRUE` or descriptive character scalar.
    #[must_use]
    pub fn r_all_equal(&self, x: &RVal, y: &RVal) -> RVal {
        if self.r_identical(x, y) {
            return RVal::scalar_bool(true);
        }
        let mut warns = Vec::new();
        if let (Ok(dx), Ok(dy)) = (to_dbl_vec(x, &mut warns), to_dbl_vec(y, &mut warns))
            && dx.len() == dy.len()
            && dx.iter().zip(&dy).all(|(a, b)| {
                (a.is_na_real() && b.is_na_real())
                    || (a.is_nan_not_na() && b.is_nan_not_na())
                    || (!a.is_na_or_nan()
                        && !b.is_na_or_nan()
                        && (a.to_f64() - b.to_f64()).abs() <= 1.5e-8)
            })
        {
            return RVal::scalar_bool(true);
        }
        RVal::scalar_str("Objects differ")
    }

    /// Evaluates `writeBin(object, raw(), size = ..., endian = ...)` (emitting `0x7ff0_0000_0000_07a2` for `NA_real_`!).
    ///
    /// # Arguments
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Raw byte vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates unsupported connection or coercion errors.
    fn eval_write_bin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        const GNU_R_VALUE_OF_NA_BITS: u64 = 0x7ff0_0000_0000_07a2;
        let obj = Self::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
        let endian = Self::arg_by_tag_or_pos(args, "endian", 3)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "little".to_owned());
        let big = endian == "big";
        let mut warns = Vec::new();
        let mut bytes = Vec::new();

        if obj.typeof_str() == "integer" {
            for ri in to_int_vec(obj, &mut warns)? {
                let raw_i = ri.to_finite_i32().unwrap_or(i32::MIN);
                let b = if big {
                    raw_i.to_be_bytes()
                } else {
                    raw_i.to_le_bytes()
                };
                bytes.extend_from_slice(&b);
            }
        } else {
            for rd in to_dbl_vec(obj, &mut warns)? {
                let bits = if rd.is_na_real() {
                    GNU_R_VALUE_OF_NA_BITS
                } else {
                    rd.to_bits()
                };
                let b = if big {
                    bits.to_be_bytes()
                } else {
                    bits.to_le_bytes()
                };
                bytes.extend_from_slice(&b);
            }
        }
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(RVal::raw_vec(bytes)))
    }

    /// Parses R's three-valued `na.last` argument (`NA` -> `Omit`, `TRUE` -> `Last`, `FALSE` -> `First`).
    ///
    /// # Arguments
    /// * `arg_opt` - Optional `na.last` [`RVal`].
    /// * `default_policy` - Default [`NaSortPolicy`] when `arg_opt` is `None`.
    ///
    /// # Returns
    /// Resolved [`NaSortPolicy`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `na.last` cannot be coerced to a length-1 logical value.
    fn parse_na_sort_policy(
        arg_opt: Option<&RVal>,
        default_policy: NaSortPolicy,
    ) -> FlowResult<NaSortPolicy> {
        let Some(v) = arg_opt else {
            return Ok(default_policy);
        };
        let lv = to_lgl_vec(v)?;
        let [only] = lv.as_slice() else {
            return Err(rt_err("invalid 'na.last' argument").into());
        };
        Ok(match only {
            RLogical::Na => NaSortPolicy::Omit,
            RLogical::True => NaSortPolicy::Last,
            RLogical::False => NaSortPolicy::First,
        })
    }

    /// Evaluates `sort(x, decreasing = FALSE, na.last = NA)` using `O(1)` `CompactSeq` reversal,
    /// direct `radix_sort_i32` / `radix_sort_f64` for unattributed vectors, or index subsetting when attributed.
    ///
    /// # Arguments
    /// * `args` - `(optional_tag, RVal)` call arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Sorted [`RVal`].
    ///
    /// # Errors
    /// Propagates non-vector or invalid flag errors.
    fn eval_sort_builtin(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let decreasing = Self::arg_by_tag_or_pos(args, "decreasing", 1)
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let na_policy = Self::parse_na_sort_policy(
            Self::arg_by_tag_or_pos(args, "na.last", 2),
            NaSortPolicy::Omit,
        )?;
        let dir = SortDirection::from_decreasing(decreasing);

        if matches!(x, RVal::Null) {
            return Ok(RVal::Null);
        }
        if let RVal::CompactSeq(seq, mode, attrs) = x
            && attrs.is_completely_empty()
            && seq.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
        {
            let already_ordered = (seq.step > 0 && !decreasing) || (seq.step < 0 && decreasing);
            if already_ordered {
                return Ok(x.clone());
            }
            let rev_start = seq.get_one_based(seq.len).unwrap_or(seq.start);
            let rev = CompactSeqDesc {
                start: rev_start,
                step: seq.step.wrapping_neg(),
                len: seq.len,
                refcount: rook_rt::RefCountWord::UNIQUE,
            };
            return Ok(RVal::CompactSeq(rev, *mode, Rc::new(RAttrs::default())));
        }
        if let RVal::Atomic(vb) = x
            && vb.attrs.is_completely_empty()
        {
            match &vb.storage {
                AtomicStorage::Integer(ints) => {
                    return Ok(RVal::int_vec(radix_sort_i32(ints, dir, na_policy)));
                }
                AtomicStorage::Double(dbls) => {
                    return Ok(RVal::dbl_vec(radix_sort_f64(dbls, dir, na_policy)));
                }
                AtomicStorage::Raw(_)
                | AtomicStorage::Logical(_)
                | AtomicStorage::Complex(_)
                | AtomicStorage::Character(_) => {}
            }
        }
        let idx_1 = single_key_order_indices(x, dir, na_policy, warns)?;
        Ok(eval_subset_single(x, &[RVal::int_vec(idx_1)], false, warns).unwrap_or(RVal::Null))
    }

    /// Evaluates `order(..., na.last = TRUE, decreasing = FALSE)` supporting `O(1)` `CompactSeq`
    /// permutations, single-key LSD radix `order`, and multi-key lexicographic tie-breaking.
    ///
    /// # Arguments
    /// * `args` - `(optional_tag, RVal)` call arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// 1-based permutation [`RVal`] (`NULL` when zero keys supplied).
    ///
    /// # Errors
    /// Propagates mismatched key lengths, non-vector types, or invalid flag errors.
    fn eval_order_builtin(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let mut decreasing_arg = None;
        let mut na_last_arg = None;
        let mut key_vecs: Vec<&RVal> = Vec::new();
        for (tag, val) in args {
            match tag.as_deref() {
                Some("decreasing") => decreasing_arg = Some(val),
                Some("na.last") => na_last_arg = Some(val),
                Some("method") => {}
                _ => key_vecs.push(val),
            }
        }
        let decreasing = decreasing_arg
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let na_policy = Self::parse_na_sort_policy(na_last_arg, NaSortPolicy::Last)?;
        let dir = SortDirection::from_decreasing(decreasing);

        let Some(&first_x) = key_vecs.first() else {
            return Ok(RVal::Null);
        };
        if key_vecs.len() == 1 {
            if matches!(first_x, RVal::Null) {
                return Ok(RVal::Null);
            }
            if let RVal::CompactSeq(seq, ..) = first_x
                && seq.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
            {
                let n_i64 = i64::try_from(seq.len).unwrap_or(1);
                let forward = (seq.step > 0 && !decreasing) || (seq.step < 0 && decreasing);
                let ord_seq = CompactSeqDesc {
                    start: if forward { 1 } else { n_i64 },
                    step: if forward { 1 } else { -1 },
                    len: seq.len,
                    refcount: rook_rt::RefCountWord::UNIQUE,
                };
                return Ok(RVal::CompactSeq(
                    ord_seq,
                    CompactSeqMode::Integer,
                    Rc::new(RAttrs::default()),
                ));
            }
            let idx_1 = single_key_order_indices(first_x, dir, na_policy, warns)?;
            return Ok(RVal::int_vec(idx_1));
        }
        Ok(RVal::int_vec(multi_key_order_indices(
            &key_vecs, dir, na_policy, warns,
        )?))
    }

    /// Evaluates `unique(x)`, `duplicated(x)`, and `anyDuplicated(x)` using `O(1)` `CompactSeq`
    /// properties and `O(n)` open-addressed primitive hash sets (falling back to `r_identical` for lists/complex).
    ///
    /// # Arguments
    /// * `name` - `"unique"`, `"duplicated"`, or `"anyDuplicated"`.
    /// * `x` - Input [`RVal`].
    ///
    /// # Returns
    /// Deduplicated vector, logical duplicate mask, or 1-based duplicate index [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-vector coercion errors.
    fn eval_unique_dup_builtin(&self, name: &str, x: &RVal) -> FlowResult {
        if let RVal::CompactSeq(seq, ..) = x
            && seq.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
        {
            return match name {
                "anyDuplicated" => Ok(EvalOutput::vis(RVal::scalar_int(RInteger::ZERO))),
                "duplicated" => {
                    let n = usize::try_from(seq.len).unwrap_or(0);
                    Ok(EvalOutput::vis(RVal::lgl_vec(vec![RLogical::False; n])))
                }
                _ => Ok(EvalOutput::vis(x.clone())),
            };
        }

        let mut warns = Vec::new();
        if let RVal::Atomic(vb) = x
            && let Some(res) = try_atomic_dup_op(name, x, vb, &mut warns)
        {
            return Ok(EvalOutput::vis(res));
        }

        let items = to_list_elems(x)?;
        let mut seen: Vec<RVal> = Vec::new();
        let mut is_dup = Vec::with_capacity(items.len());
        for (idx, item) in items.into_iter().enumerate() {
            if seen.iter().any(|prev| self.r_identical(prev, &item)) {
                if name == "anyDuplicated" {
                    let p1 = i32::try_from(idx.saturating_add(1)).unwrap_or(0);
                    return Ok(EvalOutput::vis(RVal::scalar_int(
                        RInteger::from_finite_i32(p1).unwrap_or(RInteger::ZERO),
                    )));
                }
                is_dup.push(RLogical::True);
            } else {
                seen.push(item);
                is_dup.push(RLogical::False);
            }
        }
        let res = match name {
            "anyDuplicated" => RVal::scalar_int(RInteger::ZERO),
            "duplicated" => RVal::lgl_vec(is_dup),
            _ => {
                let keep: Vec<RLogical> = is_dup.into_iter().map(RLogical::kleene_not).collect();
                eval_subset_single(x, &[RVal::lgl_vec(keep)], false, &mut warns)?
            }
        };
        Ok(EvalOutput::vis(res))
    }
}

/// Attempts `O(n)` primitive deduplication on an atomic [`crate::value::VecBox`] (`None` for `Complex`).
///
/// # Arguments
/// * `name` - `"anyDuplicated"`, `"duplicated"`, or `"unique"`.
/// * `x` - Original [`RVal`].
/// * `vb` - Underlying [`crate::value::VecBox`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Some(RVal)` for `Integer`, `Double`, `Character`, `Logical`, and `Raw`, or `None` for `Complex`.
fn try_atomic_dup_op(
    name: &str,
    x: &RVal,
    vb: &crate::value::VecBox,
    warns: &mut Vec<&'static str>,
) -> Option<RVal> {
    match &vb.storage {
        AtomicStorage::Integer(ints) => Some(finish_primitive_dup_op(
            name,
            x,
            vb,
            &|| int_any_duplicated(ints),
            &|| int_duplicated(ints),
            warns,
        )),
        AtomicStorage::Double(dbls) => Some(finish_primitive_dup_op(
            name,
            x,
            vb,
            &|| dbl_any_duplicated(dbls),
            &|| dbl_duplicated(dbls),
            warns,
        )),
        AtomicStorage::Character(chrs) => Some(finish_primitive_dup_op(
            name,
            x,
            vb,
            &|| chr_any_duplicated(chrs),
            &|| chr_duplicated(chrs),
            warns,
        )),
        AtomicStorage::Logical(lgls) => {
            let ints: Vec<RInteger> = lgls
                .iter()
                .map(|&l| match l {
                    RLogical::False => RInteger::ZERO,
                    RLogical::True => RInteger::ONE,
                    RLogical::Na => RInteger::NA,
                })
                .collect();
            Some(finish_primitive_dup_op(
                name,
                x,
                vb,
                &|| int_any_duplicated(&ints),
                &|| int_duplicated(&ints),
                warns,
            ))
        }
        AtomicStorage::Raw(raws) => {
            let ints: Vec<RInteger> = raws
                .iter()
                .map(|&b| RInteger::from_finite_i32(i32::from(b)).unwrap_or(RInteger::ZERO))
                .collect();
            Some(finish_primitive_dup_op(
                name,
                x,
                vb,
                &|| int_any_duplicated(&ints),
                &|| int_duplicated(&ints),
                warns,
            ))
        }
        AtomicStorage::Complex(_) => None,
    }
}

/// Completes a primitive `anyDuplicated` / `duplicated` / `unique` query using `O(n)` callbacks.
///
/// # Arguments
/// * `name` - `"anyDuplicated"`, `"duplicated"`, or `"unique"`.
/// * `x` - Original [`RVal`].
/// * `vb` - Underlying [`crate::value::VecBox`].
/// * `any_dup_fn` - Callback computing 1-based first duplicate index (`0` if none).
/// * `dup_mask_fn` - Callback computing `Vec<RLogical>` duplicate mask.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`].
fn finish_primitive_dup_op(
    name: &str,
    x: &RVal,
    vb: &crate::value::VecBox,
    any_dup_fn: &dyn Fn() -> i32,
    dup_mask_fn: &dyn Fn() -> Vec<RLogical>,
    warns: &mut Vec<&'static str>,
) -> RVal {
    if name == "anyDuplicated" {
        let p1 = any_dup_fn();
        return RVal::scalar_int(RInteger::from_finite_i32(p1).unwrap_or(RInteger::ZERO));
    }
    let mask = dup_mask_fn();
    if name == "duplicated" {
        return RVal::lgl_vec(mask);
    }
    if vb.attrs.is_completely_empty() {
        match &vb.storage {
            AtomicStorage::Integer(ints) => {
                let uniq = ints
                    .iter()
                    .zip(mask.iter())
                    .filter_map(|(&v, &d)| (d == RLogical::False).then_some(v))
                    .collect();
                return RVal::int_vec(uniq);
            }
            AtomicStorage::Double(dbls) => {
                let uniq = dbls
                    .iter()
                    .zip(mask.iter())
                    .filter_map(|(&v, &d)| (d == RLogical::False).then_some(v))
                    .collect();
                return RVal::dbl_vec(uniq);
            }
            AtomicStorage::Character(chrs) => {
                let uniq = chrs
                    .iter()
                    .zip(mask.iter())
                    .filter(|&(_, &d)| d == RLogical::False)
                    .map(|(v, _)| v.clone())
                    .collect();
                return RVal::chr_vec(uniq);
            }
            AtomicStorage::Raw(_) | AtomicStorage::Logical(_) | AtomicStorage::Complex(_) => {}
        }
    }
    let keep: Vec<RLogical> = mask.into_iter().map(RLogical::kleene_not).collect();
    eval_subset_single(x, &[RVal::lgl_vec(keep)], false, warns).unwrap_or(RVal::Null)
}

/// Computes 1-based `order` indices for a single vector `x` under `dir` and `na_policy`.
///
/// # Arguments
/// * `x` - Input vector [`RVal`].
/// * `dir` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
///
/// # Errors
/// Propagates non-vector or astronomical `CompactSeq` materialization errors.
fn single_key_order_indices(
    x: &RVal,
    dir: SortDirection,
    na_policy: NaSortPolicy,
    warns: &mut Vec<&'static str>,
) -> rook_error::RookResult<Vec<RInteger>> {
    let r = rank_of(x)?;
    if r == CoerceRank::Character {
        let chrs = to_chr_vec(x).unwrap_or_default();
        return Ok(chr_order_indices(&chrs, dir, na_policy));
    }
    if matches!(
        r,
        CoerceRank::Integer | CoerceRank::Logical | CoerceRank::Raw
    ) {
        if let RVal::Atomic(vb) = x
            && let AtomicStorage::Integer(ints) = &vb.storage
        {
            return Ok(radix_order_i32(ints, dir, na_policy));
        }
        let ints = to_int_vec(x, warns)?;
        return Ok(radix_order_i32(&ints, dir, na_policy));
    }
    if let RVal::Atomic(vb) = x
        && let AtomicStorage::Double(dbls) = &vb.storage
    {
        return Ok(radix_order_f64(dbls, dir, na_policy));
    }
    let dbls = to_dbl_vec(x, warns)?;
    Ok(radix_order_f64(&dbls, dir, na_policy))
}

/// Computes 1-based `order` indices for a `Character` slice under `dir` and `na_policy`.
///
/// # Arguments
/// * `chrs` - Input `Option<String>` slice.
/// * `dir` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
fn chr_order_indices(
    chrs: &[Option<String>],
    dir: SortDirection,
    na_policy: NaSortPolicy,
) -> Vec<RInteger> {
    let mut non_na: Vec<(usize, &str)> = Vec::with_capacity(chrs.len());
    let mut na_idx: Vec<usize> = Vec::new();
    for (i, opt) in chrs.iter().enumerate() {
        if let Some(s) = opt.as_deref() {
            non_na.push((i, s));
        } else if na_policy != NaSortPolicy::Omit {
            na_idx.push(i);
        }
    }
    non_na.sort_by(|&(ia, sa), &(ib, sb)| {
        let cmp = match dir {
            SortDirection::Ascending => sa.cmp(sb),
            SortDirection::Descending => sb.cmp(sa),
        };
        cmp.then_with(|| ia.cmp(&ib))
    });
    let mut out = Vec::with_capacity(non_na.len().saturating_add(na_idx.len()));
    let push_one = |dst: &mut Vec<RInteger>, z: usize| {
        let p = z
            .checked_add(1)
            .and_then(|o| i32::try_from(o).ok())
            .and_then(RInteger::from_finite_i32)
            .unwrap_or(RInteger::NA);
        dst.push(p);
    };
    if na_policy == NaSortPolicy::First {
        for &z in &na_idx {
            push_one(&mut out, z);
        }
    }
    for (z, _) in non_na {
        push_one(&mut out, z);
    }
    if na_policy == NaSortPolicy::Last {
        for z in na_idx {
            push_one(&mut out, z);
        }
    }
    out
}

/// Pre-extracted column representation for multi-key `order(x, y, ...)`.
enum OrderColumn {
    /// Character key column.
    Char(
        /// Coerced character elements.
        Vec<Option<String>>,
    ),
    /// Numeric key column.
    Double(
        /// Coerced double elements.
        Vec<RDouble>,
    ),
}

impl OrderColumn {
    /// Returns the column length.
    ///
    /// # Returns
    /// Element count.
    const fn len(&self) -> usize {
        match self {
            Self::Char(v) => v.len(),
            Self::Double(v) => v.len(),
        }
    }

    /// Returns `true` if row `idx` is `NA` / `NaN` in this column.
    ///
    /// # Arguments
    /// * `idx` - 0-based row index.
    ///
    /// # Returns
    /// `true` when missing.
    fn is_na_at(&self, idx: usize) -> bool {
        match self {
            Self::Char(v) => v.get(idx).and_then(Option::as_ref).is_none(),
            Self::Double(v) => v.get(idx).is_none_or(|d| d.is_na_or_nan()),
        }
    }

    /// Compares rows `a` and `b` in this column under `dir` and `na_policy`.
    ///
    /// # Arguments
    /// * `a` - Left 0-based row index.
    /// * `b` - Right 0-based row index.
    /// * `dir` - [`SortDirection`].
    /// * `na_policy` - [`NaSortPolicy`].
    ///
    /// # Returns
    /// [`core::cmp::Ordering`].
    fn cmp_rows(
        &self,
        a: usize,
        b: usize,
        dir: SortDirection,
        na_policy: NaSortPolicy,
    ) -> core::cmp::Ordering {
        let na_less = na_policy == NaSortPolicy::First;
        match self {
            Self::Char(v) => match (
                v.get(a).and_then(Option::as_deref),
                v.get(b).and_then(Option::as_deref),
            ) {
                (Some(sa), Some(sb)) => match dir {
                    SortDirection::Ascending => sa.cmp(sb),
                    SortDirection::Descending => sb.cmp(sa),
                },
                (None, None) => core::cmp::Ordering::Equal,
                (None, Some(_)) => {
                    if na_less {
                        core::cmp::Ordering::Less
                    } else {
                        core::cmp::Ordering::Greater
                    }
                }
                (Some(_), None) => {
                    if na_less {
                        core::cmp::Ordering::Greater
                    } else {
                        core::cmp::Ordering::Less
                    }
                }
            },
            Self::Double(v) => {
                let da = v.get(a).copied().unwrap_or(RDouble::NA);
                let db = v.get(b).copied().unwrap_or(RDouble::NA);
                match (da.is_na_or_nan(), db.is_na_or_nan()) {
                    (false, false) => {
                        let ka = rook_rt::encode_f64_radix_key(da.to_f64());
                        let kb = rook_rt::encode_f64_radix_key(db.to_f64());
                        match dir {
                            SortDirection::Ascending => ka.cmp(&kb),
                            SortDirection::Descending => kb.cmp(&ka),
                        }
                    }
                    (true, true) => core::cmp::Ordering::Equal,
                    (true, false) => {
                        if na_less {
                            core::cmp::Ordering::Less
                        } else {
                            core::cmp::Ordering::Greater
                        }
                    }
                    (false, true) => {
                        if na_less {
                            core::cmp::Ordering::Greater
                        } else {
                            core::cmp::Ordering::Less
                        }
                    }
                }
            }
        }
    }
}

/// Evaluates multi-key `order(k1, k2, ...)` with lexicographic tie-breaking.
///
/// # Arguments
/// * `key_vecs` - Slice of key [`RVal`] references (`len >= 2`).
/// * `dir` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if key vector lengths differ or coercion fails.
fn multi_key_order_indices(
    key_vecs: &[&RVal],
    dir: SortDirection,
    na_policy: NaSortPolicy,
    warns: &mut Vec<&'static str>,
) -> rook_error::RookResult<Vec<RInteger>> {
    let mut cols = Vec::with_capacity(key_vecs.len());
    for &kv in key_vecs {
        if rank_of(kv)? == CoerceRank::Character {
            cols.push(OrderColumn::Char(to_chr_vec(kv).unwrap_or_default()));
        } else {
            cols.push(OrderColumn::Double(to_dbl_vec(kv, warns)?));
        }
    }
    let n = cols.first().map_or(0, OrderColumn::len);
    if cols.iter().any(|c| c.len() != n) {
        return Err(rt_err("argument lengths differ"));
    }
    let mut rows: Vec<usize> = (0..n)
        .filter(|&i| na_policy != NaSortPolicy::Omit || !cols.iter().any(|c| c.is_na_at(i)))
        .collect();
    rows.sort_by(|&a, &b| {
        for col in &cols {
            let ord = col.cmp_rows(a, b, dir, na_policy);
            if ord != core::cmp::Ordering::Equal {
                return ord;
            }
        }
        a.cmp(&b)
    });
    Ok(rows
        .into_iter()
        .map(|z| {
            z.checked_add(1)
                .and_then(|o| i32::try_from(o).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect())
}

/// Evaluates `match(x, table, nomatch)` and `x %in% table` using `O(1)` `CompactSeq` formulas,
/// dense integer LUTs, and open-addressed Fibonacci hash tables.
///
/// # Arguments
/// * `is_in_op` - `true` for `%in%` (returns `Logical`), `false` for `match` (returns `Integer`).
/// * `args` - `(optional_tag, RVal)` call arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting `Logical` or `Integer` [`RVal`].
///
/// # Errors
/// Propagates non-vector or coercion errors.
fn eval_match_in_fast(
    is_in_op: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> rook_error::RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let table = Vm::arg_by_tag_or_pos(args, "table", 1).unwrap_or(&RVal::Null);
    let nomatch = Vm::arg_by_tag_or_pos(args, "nomatch", 2)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|v| v.first().copied())
        .unwrap_or(RInteger::NA);
    let max_r = rank_of(x)?.max(rank_of(table)?);

    if matches!(
        max_r,
        CoerceRank::Null | CoerceRank::Raw | CoerceRank::Logical | CoerceRank::Integer
    ) {
        let owned_x;
        let xv: &[RInteger] = if let RVal::Atomic(vb) = x
            && let AtomicStorage::Integer(s) = &vb.storage
        {
            s.as_slice()
        } else {
            owned_x = to_int_vec(x, warns)?;
            owned_x.as_slice()
        };
        if let RVal::CompactSeq(seq, CompactSeqMode::Integer, _) = table
            && seq.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
        {
            return Ok(if is_in_op {
                RVal::lgl_vec(in_int_compact_seq(xv, *seq))
            } else {
                RVal::int_vec(match_int_in_compact_seq(xv, *seq, nomatch))
            });
        }
        let owned_t;
        let tv: &[RInteger] = if let RVal::Atomic(vb) = table
            && let AtomicStorage::Integer(s) = &vb.storage
        {
            s.as_slice()
        } else {
            owned_t = to_int_vec(table, warns)?;
            owned_t.as_slice()
        };
        return Ok(if is_in_op {
            RVal::lgl_vec(in_int_slice(xv, tv))
        } else {
            RVal::int_vec(match_int_slice(xv, tv, nomatch))
        });
    }

    if max_r == CoerceRank::Character {
        return eval_match_in_chr(is_in_op, x, table, nomatch);
    }

    eval_match_in_dbl(is_in_op, x, table, nomatch, warns)
}

/// Evaluates `match` or `%in%` over character-coerced `x` and `table` via [`StringFirstPosTable`].
///
/// # Arguments
/// * `is_in_op` - `true` for `%in%`, `false` for `match`.
/// * `x` - Query vector [`RVal`].
/// * `table` - Lookup table [`RVal`].
/// * `nomatch` - Fallback 1-based position on miss.
///
/// # Returns
/// Resulting `Logical` or `Integer` [`RVal`].
///
/// # Errors
/// Propagates character coercion errors.
fn eval_match_in_chr(
    is_in_op: bool,
    x: &RVal,
    table: &RVal,
    nomatch: RInteger,
) -> rook_error::RookResult<RVal> {
    let owned_x;
    let xv: &[Option<String>] = if let RVal::Atomic(vb) = x
        && let AtomicStorage::Character(s) = &vb.storage
    {
        s.as_slice()
    } else {
        owned_x = to_chr_vec(x)?;
        owned_x.as_slice()
    };
    let owned_t;
    let tv: &[Option<String>] = if let RVal::Atomic(vb) = table
        && let AtomicStorage::Character(s) = &vb.storage
    {
        s.as_slice()
    } else {
        owned_t = to_chr_vec(table)?;
        owned_t.as_slice()
    };
    let tbl = StringFirstPosTable::build(tv);
    Ok(if is_in_op {
        RVal::lgl_vec(
            xv.iter()
                .map(|q| RLogical::from_bool(tbl.contains(q.as_deref())))
                .collect(),
        )
    } else {
        RVal::int_vec(
            xv.iter()
                .map(|q| tbl.lookup(q.as_deref(), nomatch))
                .collect(),
        )
    })
}

/// Evaluates `match` or `%in%` over double-coerced `x` and `table` via [`DoubleFirstPosTable`].
///
/// # Arguments
/// * `is_in_op` - `true` for `%in%`, `false` for `match`.
/// * `x` - Query vector [`RVal`].
/// * `table` - Lookup table [`RVal`].
/// * `nomatch` - Fallback 1-based position on miss.
/// * `warns` - Mutable warning accumulator.
///
/// # Returns
/// Resulting `Logical` or `Integer` [`RVal`].
///
/// # Errors
/// Propagates numeric coercion errors.
fn eval_match_in_dbl(
    is_in_op: bool,
    x: &RVal,
    table: &RVal,
    nomatch: RInteger,
    warns: &mut Vec<&'static str>,
) -> rook_error::RookResult<RVal> {
    let owned_x;
    let xv: &[RDouble] = if let RVal::Atomic(vb) = x
        && let AtomicStorage::Double(s) = &vb.storage
    {
        s.as_slice()
    } else {
        owned_x = to_dbl_vec(x, warns)?;
        owned_x.as_slice()
    };
    let owned_t;
    let tv: &[RDouble] = if let RVal::Atomic(vb) = table
        && let AtomicStorage::Double(s) = &vb.storage
    {
        s.as_slice()
    } else {
        owned_t = to_dbl_vec(table, warns)?;
        owned_t.as_slice()
    };
    let tbl = DoubleFirstPosTable::build(tv);
    Ok(if is_in_op {
        RVal::lgl_vec(
            xv.iter()
                .map(|&q| RLogical::from_bool(tbl.contains(q)))
                .collect(),
        )
    } else {
        RVal::int_vec(xv.iter().map(|&q| tbl.lookup(q, nomatch)).collect())
    })
}
