// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Sorting, multi-key ordering, radix/hash `match` / `%in%`, `tabulate`, `which*`, and `ifelse`.

use super::order_multi::{multi_key_order_indices, single_key_order_indices};
use crate::coerce::{
    CoerceRank, combine_c, rank_of, to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_list_elems,
};
use crate::core_types::is_data_frame;
use crate::ports::default_domain_ports;
use crate::subset::eval_subset_single;
use crate::value::{AtomicStorage, CompactSeqMode, EvalOutput, FlowResult, RAttrs, RVal, rt_err};
use crate::vm::{S3ActiveContext, Vm};
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_core::{CompactSeqDesc, RefCountWord};
use rook_rt_text::hash_index::{
    DoubleFirstPosTable, StringFirstPosTable, in_int_compact_seq, in_int_slice,
    match_int_in_compact_seq, match_int_slice, tabulate_int,
};
use rook_rt_text::{
    CollationMode, NaSortPolicy, SortDirection, SortMethod, radix_sort_f64, radix_sort_i32,
};
use std::rc::Rc;

impl Vm {
    /// Evaluates `sort*`, `order`, `unique`/`duplicated`/`anyDuplicated`, `match`, `%in%`, `tabulate`, `which*`, and `ifelse`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates coercion or non-vector errors.
    pub(super) fn eval_sort_match_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let res = match name {
            "sort" | "sort.default" | "sort.int" => self.eval_sort_builtin(args, &mut warns)?,
            "order" => self.eval_order_builtin(args, &mut warns)?,
            "unique" | "duplicated" | "anyDuplicated" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                if name == "anyDuplicated" && is_data_frame(x) {
                    let from_last = Self::arg_by_tag_or_pos(args, "fromLast", 2)
                        .map(|v| self.eval_scalar_cond(v))
                        .transpose()?
                        .unwrap_or(false);
                    let flags = default_domain_ports()
                        .data
                        .duplicated_data_frame_flags(x, from_last);
                    let hit = if from_last {
                        flags.iter().rposition(|&b| b)
                    } else {
                        flags.iter().position(|&b| b)
                    };
                    let idx_i32 =
                        hit.map_or(0, |p| i32::try_from(p.saturating_add(1)).unwrap_or(0));
                    return Ok(EvalOutput::vis(RVal::scalar_int(
                        RInteger::from_finite_i32(idx_i32).unwrap_or(RInteger::ZERO),
                    )));
                }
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
            "which" | "which.min" | "which.max" => {
                Self::eval_which_family_builtin(name, args, &mut warns)?
            }
            _ => Self::eval_ifelse_builtin(args, &mut warns)?,
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates `which`, `which.min`, and `which.max`.
    ///
    /// # Arguments
    /// * `name` - `"which"`, `"which.min"`, or `"which.max"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// 1-based integer index vector [`RVal`].
    ///
    /// # Errors
    /// Propagates logical or double coercion errors.
    fn eval_which_family_builtin(
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let x = args.first().map_or(&RVal::Null, |(_, v)| v);
        if name == "which" {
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
            return Ok(RVal::int_vec(hits));
        }
        let dbls = to_dbl_vec(x, warns)?;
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
        Ok(if let Some((pos, _)) = best {
            let p1 = RInteger::from_finite_i32(i32::try_from(pos.saturating_add(1)).unwrap_or(1))
                .unwrap_or(RInteger::NA);
            RVal::scalar_int(p1)
        } else {
            RVal::int_vec(Vec::new())
        })
    }

    /// Evaluates `ifelse(test, yes, no)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// Combined element-wise branch result [`RVal`].
    ///
    /// # Errors
    /// Propagates logical or list-element coercion errors.
    fn eval_ifelse_builtin(
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let test = Self::arg_by_tag_or_pos(args, "test", 0).unwrap_or(&RVal::Null);
        let yes = Self::arg_by_tag_or_pos(args, "yes", 1).unwrap_or(&RVal::Null);
        let no = Self::arg_by_tag_or_pos(args, "no", 2).unwrap_or(&RVal::Null);
        let tv = to_lgl_vec(test)?;
        if tv.is_empty() {
            return Ok(RVal::lgl_vec(Vec::new()));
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
        Ok(combine_c(&picked, warns)?)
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
    /// Returns error if `na.last` cannot be coerced to a length-1 logical value.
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

    /// Parses an optional `method = c("auto", "shell", "quick", "radix")` argument.
    ///
    /// # Arguments
    /// * `arg_opt` - Optional `method` [`RVal`].
    ///
    /// # Returns
    /// Validated [`SortMethod`].
    ///
    /// # Errors
    /// Propagates character coercion or unrecognized method errors.
    fn parse_sort_method_arg(arg_opt: Option<&RVal>) -> FlowResult<SortMethod> {
        let Some(mv) = arg_opt.filter(|v| !matches!(v, RVal::MissingArg)) else {
            return Ok(SortMethod::Auto);
        };
        let chrs = to_chr_vec(mv)?;
        let label = chrs
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("invalid 'method' argument"))?;
        Ok(SortMethod::from_r_str(&label)?)
    }

    /// Evaluates `sort` / `sort.int(x, decreasing = FALSE, na.last = NA, method = "auto", index.return = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Sorted [`RVal`] (or `list(x = ..., ix = ...)` when `index.return = TRUE`).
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
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let na_policy = Self::parse_na_sort_policy(
            Self::arg_by_tag_or_pos(args, "na.last", 2).filter(|v| !matches!(v, RVal::MissingArg)),
            NaSortPolicy::Omit,
        )?;
        let method = Self::parse_sort_method_arg(Self::arg_by_tag_or_pos(args, "method", 3))?;
        let index_return = Self::arg_by_tag_or_pos(args, "index.return", 4)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let dir = SortDirection::from_decreasing(decreasing);

        if matches!(x, RVal::Null) {
            return Ok(RVal::Null);
        }
        if !index_return
            && let Some(fast) = Self::try_fast_unattributed_sort(x, decreasing, dir, na_policy)
        {
            return Ok(fast);
        }
        let idx_1 =
            single_key_order_indices(x, dir, na_policy, method, self.locale.collation_mode, warns)?;
        let ix_val = RVal::int_vec(idx_1);
        let sorted = eval_subset_single(x, core::slice::from_ref(&ix_val), false, warns)
            .unwrap_or(RVal::Null);
        if index_return {
            Ok(RVal::list_with_names(
                vec![sorted, ix_val],
                Some(vec![Some("x".to_owned()), Some("ix".to_owned())]),
            ))
        } else {
            Ok(sorted)
        }
    }

    /// Attempts `O(1)` `CompactSeq` reversal or direct radix sort on unattributed numeric vectors.
    ///
    /// # Arguments
    /// * `x` - Candidate [`RVal`].
    /// * `decreasing` - Whether descending order was requested.
    /// * `dir` - [`SortDirection`].
    /// * `na_policy` - [`NaSortPolicy`].
    ///
    /// # Returns
    /// `Some(sorted_rval)` on fast path hit, else `None`.
    #[must_use]
    fn try_fast_unattributed_sort(
        x: &RVal,
        decreasing: bool,
        dir: SortDirection,
        na_policy: NaSortPolicy,
    ) -> Option<RVal> {
        if let RVal::CompactSeq(seq_desc, mode, attrs) = x
            && attrs.is_completely_empty()
            && seq_desc.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
        {
            let already_ordered =
                (seq_desc.step > 0 && !decreasing) || (seq_desc.step < 0 && decreasing);
            if already_ordered {
                return Some(x.clone());
            }
            let rev_start = seq_desc
                .get_one_based(seq_desc.len)
                .unwrap_or(seq_desc.start);
            let rev = CompactSeqDesc {
                start: rev_start,
                step: seq_desc.step.wrapping_neg(),
                len: seq_desc.len,
                refcount: RefCountWord::UNIQUE,
            };
            return Some(RVal::CompactSeq(rev, *mode, Rc::new(RAttrs::default())));
        }
        if let RVal::Atomic(vb) = x
            && vb.attrs.is_completely_empty()
        {
            match &vb.storage {
                AtomicStorage::Integer(ints) => {
                    return Some(RVal::int_vec(radix_sort_i32(ints, dir, na_policy)));
                }
                AtomicStorage::Double(dbls) => {
                    return Some(RVal::dbl_vec(radix_sort_f64(dbls, dir, na_policy)));
                }
                AtomicStorage::Raw(_)
                | AtomicStorage::Logical(_)
                | AtomicStorage::Complex(_)
                | AtomicStorage::Character(_) => {}
            }
        }
        None
    }

    /// Evaluates `order(..., na.last = TRUE, decreasing = FALSE, method = "auto")` supporting `O(1)`
    /// `CompactSeq` permutations, single-key radix/UCA `order`, and multi-key tie-breaking.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// 1-based permutation [`RVal`] (`NULL` when zero keys supplied).
    ///
    /// # Errors
    /// Propagates mismatched key lengths, non-vector types, or invalid flag errors.
    pub fn eval_order_builtin(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let mut decreasing_arg = None;
        let mut na_last_arg = None;
        let mut method_arg = None;
        let mut key_vecs: Vec<&RVal> = Vec::new();
        for (tag, val) in args {
            match tag.as_deref() {
                Some("decreasing") => decreasing_arg = Some(val),
                Some("na.last") => na_last_arg = Some(val),
                Some("method") => method_arg = Some(val),
                _ => key_vecs.push(val),
            }
        }
        let decreasing = decreasing_arg
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let na_policy = Self::parse_na_sort_policy(
            na_last_arg.filter(|v| !matches!(v, RVal::MissingArg)),
            NaSortPolicy::Last,
        )?;
        let method = Self::parse_sort_method_arg(method_arg)?;
        let dir = SortDirection::from_decreasing(decreasing);

        let Some(&first_x) = key_vecs.first() else {
            return Ok(RVal::Null);
        };
        if key_vecs.len() == 1 {
            if matches!(first_x, RVal::Null) {
                return Ok(RVal::Null);
            }
            if let RVal::CompactSeq(seq_desc, ..) = first_x
                && seq_desc.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
            {
                let n_i64 = i64::try_from(seq_desc.len).unwrap_or(1);
                let forward =
                    (seq_desc.step > 0 && !decreasing) || (seq_desc.step < 0 && decreasing);
                let ord_seq = CompactSeqDesc {
                    start: if forward { 1 } else { n_i64 },
                    step: if forward { 1 } else { -1 },
                    len: seq_desc.len,
                    refcount: RefCountWord::UNIQUE,
                };
                return Ok(RVal::CompactSeq(
                    ord_seq,
                    CompactSeqMode::Integer,
                    Rc::new(RAttrs::default()),
                ));
            }
            let idx_1 = single_key_order_indices(
                first_x,
                dir,
                na_policy,
                method,
                self.locale.collation_mode,
                warns,
            )?;
            return Ok(RVal::int_vec(idx_1));
        }
        let eff_collation = if method == SortMethod::Radix {
            CollationMode::CodepointFast
        } else {
            self.locale.collation_mode
        };
        Ok(RVal::int_vec(multi_key_order_indices(
            &key_vecs,
            dir,
            na_policy,
            eff_collation,
            warns,
        )?))
    }

    /// Evaluates R 4.4-4.6 `sort_by(x, y, ...)` supporting S3 `sort_by.<cls>` dispatch, atomic
    /// key vectors, multi-key lists, and one-sided formulas (`~ k1 + k2 - k3`).
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments (`x`, `y`, and optional `order` flags).
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Reordered `x` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates key evaluation, length-mismatch, or subsetting errors.
    pub(super) fn eval_sort_by_builtin(
        &mut self,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(&args, "x", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        if x.is_object()
            && !matches!(x, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("sort_by", None, &x, env_id)
        {
            let ctx = S3ActiveContext {
                generic: "sort_by".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }
        let y = Self::arg_by_tag_or_pos(&args, "y", 1)
            .cloned()
            .ok_or_else(|| rt_err("argument \"y\" is missing, with no default"))?;
        let mut order_args: Vec<(Option<String>, RVal)> = if let RVal::List(lb) = &y
            && !lb.is_expr_vec
        {
            lb.elems.iter().cloned().map(|k| (None, k)).collect()
        } else if let RVal::Call(lc) = &y
            && matches!(&lc.head, RVal::Symbol(s) if s == "~")
        {
            let rhs = lc.args.last().map_or(&RVal::Null, |(_, v)| v);
            let form_env = if let Some(RVal::Env(eid)) = lc.attrs.custom.get(".Environment") {
                *eid
            } else {
                env_id
            };
            self.extract_sort_by_formula_keys(&x, rhs, form_env)?
        } else {
            vec![(None, y)]
        };
        for (tag, val) in &args {
            if matches!(tag.as_deref(), Some("decreasing" | "na.last")) {
                order_args.push((tag.clone(), val.clone()));
            }
        }
        let mut warns = Vec::new();
        let ord = self.eval_order_builtin(&order_args, &mut warns)?;
        let sorted = if is_data_frame(&x) {
            let data = self.domain_ports.data;
            data.subset_single_data_frame(
                self,
                &[
                    (None, x),
                    (None, ord),
                    (None, RVal::MissingArg),
                    (Some("drop".to_owned()), RVal::scalar_bool(false)),
                ],
            )?
        } else {
            let is_2d = x
                .attrs()
                .and_then(|a| a.dim.as_ref())
                .is_some_and(|d| d.len() == 2);
            let subs: &[RVal] = if is_2d {
                &[ord, RVal::MissingArg]
            } else {
                core::slice::from_ref(&ord)
            };
            eval_subset_single(&x, subs, false, &mut warns)?
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(sorted))
    }

    /// Evaluates one-sided formula keys (`~ a + b - c`) against named `List` columns of `x`.
    ///
    /// # Arguments
    /// * `x` - Target container (`list`, `data.frame`, or vector).
    /// * `expr` - Formula RHS [`RVal`].
    /// * `formula_env` - Captured `.Environment` of the formula.
    ///
    /// # Returns
    /// Ordered `(None, key_vector)` pairs ready for [`Self::eval_order_builtin`].
    ///
    /// # Errors
    /// Propagates unknown symbol or key arithmetic errors.
    fn extract_sort_by_formula_keys(
        &mut self,
        x: &RVal,
        expr: &RVal,
        formula_env: u32,
    ) -> FlowResult<Vec<(Option<String>, RVal)>> {
        let eval_env = self.alloc_env(Some(formula_env));
        if let RVal::List(lb) = x
            && let Some(names) = &lb.attrs.names
        {
            for (opt_name, col_val) in names.iter().zip(&lb.elems) {
                if let Some(cname) = opt_name
                    && !cname.is_empty()
                {
                    self.set_var(eval_env, cname.clone(), col_val.clone());
                }
            }
        }
        let mut terms: Vec<(bool, RVal)> = Vec::new();
        Self::flatten_formula_sort_terms(expr, false, &mut terms);
        let mut keys = Vec::with_capacity(terms.len());
        for (negate, term_expr) in terms {
            let val = self.eval_expr(&term_expr, eval_env)?.value;
            let key = if negate {
                self.call_builtin("-", vec![(None, val)], eval_env)?.value
            } else {
                val
            };
            keys.push((None, key));
        }
        Ok(keys)
    }

    /// Recursively decomposes `a + b` and `a - b` / `-b` formula terms into `(negate, expr)` pairs.
    ///
    /// # Arguments
    /// * `expr` - Candidate formula term [`RVal`].
    /// * `negate` - Inherited sign flip (`true` for descending numeric key).
    /// * `out` - Destination `(negate, term_expr)` accumulator.
    fn flatten_formula_sort_terms(expr: &RVal, negate: bool, out: &mut Vec<(bool, RVal)>) {
        if let RVal::Call(lc) = expr
            && let RVal::Symbol(op) = &lc.head
        {
            match (op.as_str(), lc.args.as_slice()) {
                ("+", [(_, lhs), (_, rhs)]) => {
                    Self::flatten_formula_sort_terms(lhs, negate, out);
                    Self::flatten_formula_sort_terms(rhs, negate, out);
                    return;
                }
                ("-", [(_, inner)]) => {
                    Self::flatten_formula_sort_terms(inner, !negate, out);
                    return;
                }
                ("-", [(_, lhs), (_, rhs)]) => {
                    Self::flatten_formula_sort_terms(lhs, negate, out);
                    Self::flatten_formula_sort_terms(rhs, !negate, out);
                    return;
                }
                _ => {}
            }
        }
        out.push((negate, expr.clone()));
    }
}

/// Evaluates `match(x, table, nomatch)` and `x %in% table` using `O(1)` `CompactSeq` formulas,
/// dense integer LUTs, and open-addressed Fibonacci hash tables.
///
/// # Arguments
/// * `is_in_op` - `true` for `%in%` (returns `Logical`), `false` for `match` (returns `Integer`).
/// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
/// * `warns` - Mutable warning accumulator.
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
) -> RookResult<RVal> {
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
        if let RVal::CompactSeq(seq_desc, CompactSeqMode::Integer, _) = table
            && seq_desc.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
        {
            return Ok(if is_in_op {
                RVal::lgl_vec(in_int_compact_seq(xv, *seq_desc))
            } else {
                RVal::int_vec(match_int_in_compact_seq(xv, *seq_desc, nomatch))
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
) -> RookResult<RVal> {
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
) -> RookResult<RVal> {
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
