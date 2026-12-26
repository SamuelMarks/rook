// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Sequence generation, repetition, list flattening, and `O(n)` deduplication builtins.

use crate::coerce::{combine_c, to_dbl_vec, to_int_vec, to_list_elems};
use crate::hooks_srcref::{ALTREP_AUTO_THRESHOLD, parse_nonneg_u64_len};
use crate::subset::eval_subset_single;
use crate::value::{
    AltRepBox, AtomicStorage, CompactSeqMode, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal,
    VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, Vm};
use rook_core::{RDouble, RInteger, RLogical};
use rook_rt_core::{CompactSeqDesc, seq};
use rook_rt_ffi::ConstantRepScalar;
use rook_rt_text::hash_index::{
    chr_any_duplicated, chr_duplicated, dbl_any_duplicated, dbl_duplicated, int_any_duplicated,
    int_duplicated,
};
use std::rc::Rc;

impl Vm {
    /// Evaluates `seq`, `seq.int`, `seq_len`, `seq_along`, `rep`, `rep.int`, `rep_len`, `rev`, `head`, `tail`, and `unlist`.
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
    /// Propagates invalid step/length errors.
    pub(super) fn eval_seq_rep_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "seq_len" | "seq_along" => self.eval_seq_len_or_along(name, args, env_id),
            "seq" | "seq.int" => self.eval_seq_general(args, env_id),
            "rep" | "rep.int" | "rep_len" => self.eval_rep_family(name, args, env_id),
            _ => self.eval_rev_head_tail_unlist(name, args, env_id),
        }
    }

    /// Evaluates `seq_len(length.out)` and `seq_along(along.with)`.
    ///
    /// # Arguments
    /// * `name` - `"seq_len"` or `"seq_along"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `CompactSeq` or empty integer vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates negative or non-integer `seq_len` argument errors.
    fn eval_seq_len_or_along(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        if name == "seq_along" {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            let n = x.r_len_u64();
            if n == 0 {
                return Ok(EvalOutput::vis(RVal::int_vec(Vec::new())));
            }
            let mode = if i32::try_from(n).is_ok() {
                CompactSeqMode::Integer
            } else {
                CompactSeqMode::Double
            };
            return CompactSeqDesc::colon(1, i64::try_from(n).unwrap_or(1))
                .map(|s| EvalOutput::vis(RVal::CompactSeq(s, mode, Rc::new(RAttrs::default()))))
                .map_err(EvalFlow::from);
        }
        if let Some(raw_v) = args.first().map(|(_, v)| v)
            && matches!(raw_v.typeof_str(), "integer" | "double")
            && raw_v.r_len_u64() == 1
            && let Ok(n_u64) = parse_nonneg_u64_len(raw_v)
            && n_u64 > CompactSeqDesc::MAX_MATERIALIZE_LEN
        {
            let elem_bytes = if i32::try_from(n_u64).is_ok() { 1 } else { 8 };
            self.check_long_vector_allowed(n_u64, elem_bytes)?;
            let mode = if i32::try_from(n_u64).is_ok() {
                CompactSeqMode::Integer
            } else {
                CompactSeqMode::Double
            };
            return CompactSeqDesc::colon(1, i64::try_from(n_u64).unwrap_or(1))
                .map(|s| EvalOutput::vis(RVal::CompactSeq(s, mode, Rc::new(RAttrs::default()))))
                .map_err(EvalFlow::from);
        }
        let n = self
            .opt_usize_arg(args.first().map(|(_, v)| v), env_id)?
            .ok_or_else(|| rt_err("argument must be coercible to non-negative integer"))?;
        if n == 0 {
            return Ok(EvalOutput::vis(RVal::int_vec(Vec::new())));
        }
        CompactSeqDesc::colon(1, i64::try_from(n).unwrap_or(1))
            .map(|s| {
                EvalOutput::vis(RVal::CompactSeq(
                    s,
                    CompactSeqMode::Integer,
                    Rc::new(RAttrs::default()),
                ))
            })
            .map_err(EvalFlow::from)
    }

    /// Evaluates `seq(from, to, by, length.out, along.with)` and `seq.int(...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `CompactSeq`, `integer`, or `double` sequence [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid step sign or oversized vector errors.
    fn eval_seq_general(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        if let Some(along) = Self::arg_by_tag_or_pos(args, "along.with", usize::MAX) {
            return self.eval_seq_len_or_along("seq_along", &[(None, along.clone())], env_id);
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
            return Ok(EvalOutput::vis(Self::build_seq_with_len_out(
                from_v, to_v_opt, by_v_opt, len_out,
            )));
        }

        let to_v = to_v_opt.unwrap_or(1.0);
        let step = by_v_opt.unwrap_or(if from_v <= to_v { 1.0 } else { -1.0 });
        if step == 0.0 && (to_v - from_v).abs() > 0.0 {
            return Err(rt_err("invalid '(to - from)/by'").into());
        }
        if (to_v > from_v && step < 0.0) || (to_v < from_v && step > 0.0) {
            return Err(rt_err("wrong sign in 'by' argument").into());
        }
        let all_int = from_opt.is_none_or(|v| v.typeof_str() == "integer")
            && to_opt.is_some_and(|v| v.typeof_str() == "integer")
            && by_opt.is_none_or(|v| v.typeof_str() == "integer");
        if all_int {
            let f64_i = format!("{from_v:.0}").parse::<i64>().unwrap_or(1);
            let t64_i = format!("{to_v:.0}").parse::<i64>().unwrap_or(1);
            let s64_i = format!("{step:.0}").parse::<i64>().unwrap_or(1);
            return CompactSeqDesc::seq_int(f64_i, t64_i, s64_i)
                .map(|s| {
                    EvalOutput::vis(RVal::CompactSeq(
                        s,
                        CompactSeqMode::Integer,
                        Rc::new(RAttrs::default()),
                    ))
                })
                .map_err(EvalFlow::from);
        }
        Self::build_materialized_seq(from_v, to_v, step, by_opt.is_none())
    }

    /// Materializes `seq(..., length.out = len_out)`.
    ///
    /// # Arguments
    /// * `from_v` - Starting `f64` value.
    /// * `to_v_opt` - Optional ending `f64` value.
    /// * `by_v_opt` - Optional explicit step `f64`.
    /// * `len_out` - Requested element count.
    ///
    /// # Returns
    /// Materialized sequence [`RVal`].
    #[must_use]
    fn build_seq_with_len_out(
        from_v: f64,
        to_v_opt: Option<f64>,
        by_v_opt: Option<f64>,
        len_out: usize,
    ) -> RVal {
        if len_out == 0 {
            return RVal::int_vec(Vec::new());
        }
        if len_out == 1 {
            return RVal::scalar_dbl(RDouble::from_f64(from_v));
        }
        let denom = seq::i64_to_f64_approx(i64::try_from(len_out.saturating_sub(1)).unwrap_or(1));
        let step = by_v_opt.unwrap_or_else(|| to_v_opt.map_or(1.0, |tv| (tv - from_v) / denom));
        let no_na = !from_v.is_nan() && !step.is_nan();
        let out = (0..len_out)
            .map(|k| {
                let kf = seq::i64_to_f64_approx(i64::try_from(k).unwrap_or(0));
                RDouble::from_f64(kf.mul_add(step, from_v))
            })
            .collect();
        RVal::dbl_vec_with_no_na(out, no_na)
    }

    /// Materializes an arithmetic progression from `from_v` to `to_v` with step `step`.
    ///
    /// # Arguments
    /// * `from_v` - Starting `f64`.
    /// * `to_v` - Ending `f64`.
    /// * `step` - Validated step `f64`.
    /// * `implicit_by` - `true` when `by` was omitted.
    ///
    /// # Returns
    /// `integer` or `double` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns error if element count exceeds `CompactSeqDesc::MAX_MATERIALIZE_LEN`.
    fn build_materialized_seq(from_v: f64, to_v: f64, step: f64, implicit_by: bool) -> FlowResult {
        let count = if step == 0.0 {
            1_usize
        } else {
            let cf = ((to_v - from_v) / step + 1e-12).floor() + 1.0;
            format!("{cf:.0}").parse::<usize>().unwrap_or(0)
        };
        if u64::try_from(count).unwrap_or(u64::MAX) > CompactSeqDesc::MAX_MATERIALIZE_LEN {
            return Err(rt_err("result would be too long a vector").into());
        }
        if from_v.fract() == 0.0 && implicit_by {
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
                let kf = seq::i64_to_f64_approx(i64::try_from(k).unwrap_or(0));
                RDouble::from_f64(kf.mul_add(step, from_v))
            })
            .collect();
        Ok(EvalOutput::vis(RVal::dbl_vec_with_no_na(out, no_na)))
    }

    /// Evaluates `rep`, `rep.int`, and `rep_len`.
    ///
    /// # Arguments
    /// * `name` - `"rep"`, `"rep.int"`, or `"rep_len"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Repeated vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `times`/`each`/`length.out` or long-vector limit errors.
    fn eval_rep_family(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        if matches!(x, RVal::Null) {
            return Ok(EvalOutput::vis(RVal::Null));
        }
        if let Some(alt_out) = self.try_rep_scalar_altrep(name, x, args)? {
            return Ok(alt_out);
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
        self.eval_rep_with_each_times(x, src_len, args, env_id)
    }

    /// Attempts `O(1)` `ConstantRepAltRep` construction for unattributed scalar repetitions `>= 1024`.
    ///
    /// # Arguments
    /// * `name` - `"rep"`, `"rep.int"`, or `"rep_len"`.
    /// * `x` - Candidate scalar [`RVal`].
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    ///
    /// # Returns
    /// `Ok(Some(out))` when eligible for `ConstantRepAltRep`, else `Ok(None)`.
    ///
    /// # Errors
    /// Propagates long-vector memory cap errors.
    fn try_rep_scalar_altrep(
        &mut self,
        name: &str,
        x: &RVal,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult<Option<EvalOutput>> {
        let RVal::Atomic(vb) = x else {
            return Ok(None);
        };
        if !vb.attrs.is_completely_empty() || vb.storage.len() != 1 {
            return Ok(None);
        }
        let scalar_opt = match &vb.storage {
            AtomicStorage::Logical(v) => Some((
                ConstantRepScalar::Logical(v.first().copied().unwrap_or(RLogical::Na)),
                4_u64,
            )),
            AtomicStorage::Integer(v) => Some((
                ConstantRepScalar::Int(v.first().copied().unwrap_or(RInteger::NA)),
                4_u64,
            )),
            AtomicStorage::Double(v) => Some((
                ConstantRepScalar::Double(v.first().copied().unwrap_or(RDouble::NA)),
                8_u64,
            )),
            AtomicStorage::Character(v) => Some((
                ConstantRepScalar::Character(v.first().cloned().flatten()),
                8_u64,
            )),
            AtomicStorage::Raw(_) | AtomicStorage::Complex(_) => None,
        };
        let Some((scalar, elem_bytes)) = scalar_opt else {
            return Ok(None);
        };
        let altrep_count_opt: Option<u64> = if name == "rep_len" {
            Self::arg_by_tag_or_pos(args, "length.out", 1)
                .and_then(|lv| parse_nonneg_u64_len(lv).ok())
        } else if Self::arg_by_tag_or_pos(args, "length.out", usize::MAX).is_none() {
            let each_u64 = Self::arg_by_tag_or_pos(args, "each", usize::MAX)
                .map_or(Some(1_u64), |ev| parse_nonneg_u64_len(ev).ok());
            let times_u64 = match Self::arg_by_tag_or_pos(args, "times", 1) {
                None => Some(1_u64),
                Some(tv) if tv.r_len_u64() == 1 => parse_nonneg_u64_len(tv).ok(),
                Some(_) => None,
            };
            each_u64.and_then(|e| times_u64.and_then(|t| e.checked_mul(t)))
        } else {
            None
        };
        let Some(rep_n) = altrep_count_opt.filter(|&n| n >= ALTREP_AUTO_THRESHOLD) else {
            return Ok(None);
        };
        self.check_long_vector_allowed(rep_n, elem_bytes)?;
        let vec = self.altrep_registry.make_constant_rep(scalar, rep_n);
        Ok(Some(EvalOutput::vis(RVal::AltRep(Rc::new(
            AltRepBox::new(vec),
        )))))
    }

    /// Evaluates materialized `rep(x, times, length.out, each)`.
    ///
    /// # Arguments
    /// * `x` - Input vector [`RVal`].
    /// * `src_len` - Length of `x`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Materialized repeated [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `times` or oversized vector errors.
    fn eval_rep_with_each_times(
        &mut self,
        x: &RVal,
        src_len: usize,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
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
            return self.eval_rep_fast_double(
                slice,
                vb.all_finite_or_no_na,
                each,
                times_arg,
                env_id,
            );
        }
        let mut idx_1based = Self::build_rep_indices_1based(src_len, each, times_arg, &mut warns)?;
        if let Some(lo) = len_out {
            if idx_1based.is_empty() {
                return self
                    .flush_warnings(warns, env_id)
                    .map(|()| EvalOutput::vis(RVal::lgl_vec(vec![RLogical::Na; lo])));
            }
            let base = idx_1based;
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
        let out = eval_subset_single(&flat_x, &[RVal::int_vec(idx_1based)], false, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(out))
    }

    /// Fast-path `rep` over unattributed `double` slices with scalar `times` and `each`.
    ///
    /// # Arguments
    /// * `slice` - Source `RDouble` slice.
    /// * `no_na` - Cached no-`NA` flag on source `VecBox`.
    /// * `each` - Per-element repetition count.
    /// * `times_arg` - Optional scalar `times` [`RVal`].
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Materialized `double` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates negative `times` or oversized vector errors.
    fn eval_rep_fast_double(
        &mut self,
        slice: &[RDouble],
        no_na: bool,
        each: usize,
        times_arg: Option<&RVal>,
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let t = if let Some(tv) = times_arg {
            let counts = to_int_vec(tv, &mut warns)?;
            usize::try_from(counts.first().and_then(|i| i.to_finite_i32()).unwrap_or(-1))
                .map_err(|_| rt_err("invalid 'times' argument"))?
        } else {
            1
        };
        let total = slice.len().saturating_mul(each).saturating_mul(t);
        if u64::try_from(total).unwrap_or(u64::MAX) > CompactSeqDesc::MAX_MATERIALIZE_LEN {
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
        Ok(EvalOutput::vis(RVal::dbl_vec_with_no_na(out, no_na)))
    }

    /// Builds 1-based repetition subscript indices for `rep(x, times, each)`.
    ///
    /// # Arguments
    /// * `src_len` - Input vector length.
    /// * `each` - Per-element repetition factor.
    /// * `times_arg` - Optional `times` [`RVal`].
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// 1-based index vector (`Vec<RInteger>`).
    ///
    /// # Errors
    /// Returns error on negative or length-mismatched `times`.
    fn build_rep_indices_1based(
        src_len: usize,
        each: usize,
        times_arg: Option<&RVal>,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<Vec<RInteger>> {
        let mut idx_1based: Vec<RInteger> = Vec::new();
        let Some(tv) = times_arg else {
            for i in 0..src_len {
                let p1 = RInteger::from_finite_i32(i32::try_from(i.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::NA);
                idx_1based.extend(core::iter::repeat_n(p1, each));
            }
            return Ok(idx_1based);
        };
        let counts = to_int_vec(tv, warns)?;
        if counts.len() == 1 {
            let t = usize::try_from(counts.first().and_then(|i| i.to_finite_i32()).unwrap_or(0))
                .map_err(|_| rt_err("invalid 'times' argument"))?;
            if u64::try_from(src_len.saturating_mul(each).saturating_mul(t)).unwrap_or(u64::MAX)
                > CompactSeqDesc::MAX_MATERIALIZE_LEN
            {
                return Err(rt_err("result would be too long a vector").into());
            }
            for _ in 0..t {
                for i in 0..src_len {
                    let p1 =
                        RInteger::from_finite_i32(i32::try_from(i.saturating_add(1)).unwrap_or(1))
                            .unwrap_or(RInteger::NA);
                    idx_1based.extend(core::iter::repeat_n(p1, each));
                }
            }
            return Ok(idx_1based);
        }
        if counts.len() != src_len.saturating_mul(each) {
            return Err(rt_err("invalid 'times' argument").into());
        }
        for (i, c_ri) in counts.iter().enumerate() {
            let c = usize::try_from(c_ri.to_finite_i32().unwrap_or(-1))
                .map_err(|_| rt_err("invalid 'times' argument"))?;
            let base_pos = i.checked_div(each.max(1)).unwrap_or(0).saturating_add(1);
            let p1 = RInteger::from_finite_i32(i32::try_from(base_pos).unwrap_or(1))
                .unwrap_or(RInteger::NA);
            idx_1based.extend(core::iter::repeat_n(p1, c));
        }
        Ok(idx_1based)
    }

    /// Evaluates `rev`, `head`, `tail`, and `unlist`.
    ///
    /// # Arguments
    /// * `name` - `"rev"`, `"head"`, `"tail"`, or `"unlist"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates S3 method, size, or flattening errors.
    fn eval_rev_head_tail_unlist(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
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
                Ok(EvalOutput::vis(eval_subset_single(
                    x,
                    &[RVal::int_vec(rev_idx)],
                    false,
                    &mut warns,
                )?))
            }
            "head" | "tail" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                if x.is_object()
                    && let Some((mname, mfn, rem)) = self.find_s3_op_or_group(name, None, x, env_id)
                {
                    let ctx = S3ActiveContext {
                        generic: name.to_owned(),
                        method_name: mname,
                        remaining_classes: rem,
                        forwarded_args: args.to_vec(),
                        search_env: env_id,
                    };
                    return self.invoke_s3_method_with_ctx(mfn, ctx);
                }
                let len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                let k = self
                    .opt_usize_arg(Self::arg_by_tag_or_pos(args, "n", 1), env_id)?
                    .unwrap_or(6)
                    .min(len);
                let range_iter = if name == "head" {
                    1..=k
                } else {
                    len.saturating_sub(k).saturating_add(1)..=len
                };
                let range: Vec<RInteger> = range_iter
                    .map(|i| {
                        RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1))
                            .unwrap_or(RInteger::NA)
                    })
                    .collect();
                let mut warns = Vec::new();
                Ok(EvalOutput::vis(eval_subset_single(
                    x,
                    &[RVal::int_vec(range)],
                    false,
                    &mut warns,
                )?))
            }
            _ => self.eval_unlist_builtin(args, env_id),
        }
    }

    /// Evaluates `unlist(x, recursive = TRUE, use.names = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Flattened atomic/list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates logical flag or `combine_c` coercion errors.
    fn eval_unlist_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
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
        let mut res = combine_c(&flat_items, &mut warns)?;
        if !use_names {
            let mut cow: u64 = 0;
            let _ = res.attrs_mut(&mut cow).map(|at| {
                at.names = None;
            });
        }
        self.flush_warnings(warns, env_id)
            .map(|()| EvalOutput::vis(res))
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

    /// Evaluates `unique(x)`, `duplicated(x)`, and `anyDuplicated(x)` using `O(1)` `CompactSeq`
    /// properties and `O(n)` open-addressed primitive hash sets.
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
    pub(super) fn eval_unique_dup_builtin(&self, name: &str, x: &RVal) -> FlowResult {
        if let RVal::CompactSeq(seq_desc, ..) = x
            && seq_desc.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
        {
            return match name {
                "anyDuplicated" => Ok(EvalOutput::vis(RVal::scalar_int(RInteger::ZERO))),
                "duplicated" => {
                    let n = usize::try_from(seq_desc.len).unwrap_or(0);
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

/// Attempts `O(n)` primitive deduplication on an atomic [`VecBox`] (`None` for `Complex`).
///
/// # Arguments
/// * `name` - `"anyDuplicated"`, `"duplicated"`, or `"unique"`.
/// * `x` - Original [`RVal`].
/// * `vb` - Underlying [`VecBox`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Some(RVal)` for `Integer`, `Double`, `Character`, `Logical`, and `Raw`, or `None` for `Complex`.
fn try_atomic_dup_op(
    name: &str,
    x: &RVal,
    vb: &VecBox,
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
/// * `vb` - Underlying [`VecBox`].
/// * `any_dup_fn` - Callback computing 1-based first duplicate index (`0` if none).
/// * `dup_mask_fn` - Callback computing `Vec<RLogical>` duplicate mask.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`].
fn finish_primitive_dup_op(
    name: &str,
    x: &RVal,
    vb: &VecBox,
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
