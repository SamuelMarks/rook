// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Arithmetic, relational, logical, subsetting, colon, math/rounding, and summary reduction helpers.

use crate::arith::{
    eval_binary_arith, eval_binary_arith_owned, eval_cumulative, eval_math_unary,
    eval_math_unary_owned, eval_min_max, eval_pmin_pmax, eval_relational, eval_sum, eval_unary_op,
    eval_vec_logic, round_half_even, signif_half_even,
};
use crate::arrays::{eval_kronecker, eval_matmul_r};
use crate::coerce::{combine_c, to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use crate::ports::S4DirectDispatchReq;
use crate::subset::{
    apply_subassign_double, apply_subassign_single, eval_subset_double, eval_subset_single,
};
use crate::value::{
    AtomicStorage, CompactSeqMode, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, Vm};
use rook_core::{RDouble, RLogical};
use rook_rt_core::{CompactSeqDesc, RefCountWord, seq};
use std::rc::Rc;

impl Vm {
    /// Evaluates core arithmetic, relational, Kleene logic, `%*%`, `%x%`/`kronecker`, and `c`.
    ///
    /// # Arguments
    /// * `name` - Operator or builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-numeric, non-conformable, or coercion errors.
    pub(super) fn eval_arith_rel_logic_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "+" | "-" if args.len() == 1 => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                Ok(EvalOutput::vis(eval_unary_op(name, a0, &mut warns)?))
            }
            "!" => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                Ok(EvalOutput::vis(eval_unary_op("!", a0, &mut warns)?))
            }
            "+" | "-" | "*" | "/" | "^" | "%%" | "%/%" => {
                let mut iter = args.into_iter();
                let lhs = iter.next().map_or(RVal::Null, |(_, v)| v);
                let rhs = iter.next().map_or(RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_binary_arith_owned(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "<" | "<=" | ">" | ">=" | "==" | "!=" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_relational(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "&" | "|" | "xor" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_vec_logic(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "%*%" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_matmul_r(lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "%x%" | "kronecker" => {
                let lhs = Self::arg_by_tag_or_pos(&args, "X", 0).unwrap_or(&RVal::Null);
                let rhs = Self::arg_by_tag_or_pos(&args, "Y", 1).unwrap_or(&RVal::Null);
                let mut warns = Vec::new();
                let res = eval_kronecker(lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            _ => {
                // `c(...)`
                let mut warns = Vec::new();
                let res = combine_c(&args, &mut warns)?;
                self.flush_warnings(warns, env_id)
                    .map(|()| EvalOutput::vis(res))
            }
        }
    }

    /// Evaluates `[`, `[[`, `[<-`, `[[<-`, `$<-`, `@<-`, and `slot<-`.
    ///
    /// # Arguments
    /// * `name` - Subsetting or subassignment operator name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates subscript bounds, environment key, or S4 slot errors.
    pub(super) fn eval_subset_slot_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "[" => {
                let base = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut drop = true;
                let mut subs = Vec::new();
                for (t, v) in args.iter().skip(1) {
                    if t.as_deref() == Some("drop") {
                        drop = self.eval_scalar_cond(v)?;
                    } else {
                        subs.push(v.clone());
                    }
                }
                let mut warns = Vec::new();
                Ok(EvalOutput::vis(eval_subset_single(
                    base, &subs, drop, &mut warns,
                )?))
            }
            "[[" => self.eval_double_bracket_builtin(&args, env_id),
            "[<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                let mid_end = args.len().saturating_sub(1);
                let subs: Vec<RVal> = args
                    .get(1..mid_end)
                    .unwrap_or_default()
                    .iter()
                    .map(|(_, v)| v.clone())
                    .collect();
                let mut warns = Vec::new();
                apply_subassign_single(&mut target, &subs, rhs, &mut self.cow_copies, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::invis(target))
            }
            "[[<-" | "$<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let idx = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                apply_subassign_double(&mut target, idx, rhs, &mut self.cow_copies, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::invis(target))
            }
            _ => self.eval_slot_assign_builtin(name, args, env_id),
        }
    }

    /// Evaluates `[[` extraction across vectors, lists, and environments.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Extracted element [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid environment key or out-of-bounds subscript errors.
    fn eval_double_bracket_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let base = args.first().map_or(&RVal::Null, |(_, v)| v);
        if let RVal::Env(eid) = base {
            let key_arg = args.get(1).map_or(&RVal::Null, |(_, v)| v);
            if key_arg.typeof_str() != "character" || key_arg.r_len_u64() != 1 {
                return Err(rt_err("wrong args for environment subsetting").into());
            }
            let key = to_chr_vec(key_arg)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("wrong args for environment subsetting"))?;
            let has_exact = usize::try_from(*eid)
                .ok()
                .and_then(|i| self.envs.get(i))
                .is_some_and(|e| e.bindings.contains_key(&key));
            return if has_exact {
                Ok(EvalOutput::vis(self.lookup_var(*eid, &key, false)?))
            } else {
                Ok(EvalOutput::vis(RVal::Null))
            };
        }
        let mut exact = true;
        let mut subs = Vec::new();
        for (t, v) in args.iter().skip(1) {
            if t.as_deref() == Some("exact") {
                exact = self.eval_scalar_cond(v)?;
            } else {
                subs.push(v.clone());
            }
        }
        let mut warns = Vec::new();
        let res = eval_subset_double(base, &subs, exact, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates `@<-` and `slot<-` with S4 direct and S3 `@<-` method dispatch.
    ///
    /// # Arguments
    /// * `name` - `"@<-"` or `"slot<-"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Updated S4 object [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid slot or S4 validity errors.
    fn eval_slot_assign_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        let sname = args
            .get(1)
            .and_then(|(_, v)| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
        if matches!(target, RVal::S4(_))
            && self.builtin_s3_generic_stack.last().map(String::as_str) != Some(name)
        {
            let pkg = self.domain_ports.pkg;
            let dispatch_args = [target.clone(), RVal::scalar_str(sname.clone()), rhs.clone()];
            if let Some(out) = pkg.try_dispatch_s4_direct(
                self,
                S4DirectDispatchReq {
                    generic_name: name,
                    dispatch_args: &dispatch_args,
                    forwarded_args: args,
                    fallback_fn: Some(RVal::Builtin(name.to_owned())),
                    env_id,
                },
            )? {
                return Ok(out);
            }
        }
        if name == "@<-"
            && self.val_is_object(&target)
            && !matches!(target, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("@<-", None, &target, env_id)
        {
            let ctx = S3ActiveContext {
                generic: "@<-".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: vec![
                    (None, target),
                    (None, RVal::scalar_str(sname)),
                    (Some("value".to_owned()), rhs),
                ],
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }
        self.apply_s4_slot_assign(&mut target, &sname, rhs)?;
        Ok(EvalOutput::invis(target))
    }

    /// Evaluates unary math/complex functions, `round`/`signif`, `cum*`, and `pmin`/`pmax`.
    ///
    /// # Arguments
    /// * `name` - Math or cumulative builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-numeric or coercion errors.
    pub(super) fn eval_math_round_cum_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "round" | "signif" => {
                let a0 = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let default_dig = if name == "signif" { 6 } else { 0 };
                let mut warns = Vec::new();
                let digits = if let Some(dv) = Self::arg_by_tag_or_pos(&args, "digits", 1) {
                    to_int_vec(dv, &mut warns)?
                        .first()
                        .and_then(|i| i.to_finite_i32())
                        .unwrap_or(default_dig)
                } else {
                    default_dig
                };
                let dbls = to_dbl_vec(a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                let attrs = a0.attrs().cloned().unwrap_or_default();
                let out = dbls
                    .into_iter()
                    .map(|d| {
                        if d.is_na_or_nan() || d.is_infinite() {
                            d
                        } else if name == "round" {
                            RDouble::from_f64(round_half_even(d.to_f64(), digits))
                        } else {
                            RDouble::from_f64(signif_half_even(d.to_f64(), digits))
                        }
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Double(out),
                    attrs,
                    a0.is_no_na_dbl(),
                )))))
            }
            "cumsum" | "cumprod" | "cummin" | "cummax" => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_cumulative(name, a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "pmin" | "pmax" => {
                let mut na_rm = false;
                let mut vecs = Vec::new();
                for (t, v) in args {
                    if t.as_deref() == Some("na.rm") {
                        na_rm = self.eval_scalar_cond(&v)?;
                    } else {
                        vecs.push(v);
                    }
                }
                let mut warns = Vec::new();
                let res = eval_pmin_pmax(&vecs, name == "pmax", na_rm, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            _ => {
                if name == "log"
                    && let Some(base_v) = Self::arg_by_tag_or_pos(&args, "base", 1)
                {
                    let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                    let mut warns = Vec::new();
                    let ln_x = eval_math_unary("log", a0, &mut warns)?;
                    let ln_b = eval_math_unary("log", base_v, &mut warns)?;
                    let ratio = eval_binary_arith("/", &ln_x, &ln_b, &mut warns)?;
                    self.flush_warnings(warns, env_id)?;
                    return Ok(EvalOutput::vis(ratio));
                }
                let owned_a0 = args.into_iter().next().map_or(RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_math_unary_owned(name, owned_a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
        }
    }

    /// Evaluates R's colon sequence `a:b` (producing `CompactSeq` on exact integer bounds).
    ///
    /// # Arguments
    /// * `args` - `[from, to]` `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `CompactSeq` or `double` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] on `NA`/`NaN`/`Inf`, empty endpoints, or oversized double vectors.
    pub fn eval_colon_op(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let a = args.first().map_or(&RVal::Null, |(_, v)| v);
        let b = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let (RVal::Atomic(avb), RVal::Atomic(bvb)) = (a, b)
            && let (AtomicStorage::Integer(av), AtomicStorage::Integer(bv)) =
                (&avb.storage, &bvb.storage)
            && let ([ai], [bi]) = (av.as_slice(), bv.as_slice())
            && let (Some(fa), Some(fb)) = (ai.to_finite_i32(), bi.to_finite_i32())
        {
            let empty_seq = CompactSeqDesc {
                start: 0,
                step: 1,
                len: 0,
                refcount: RefCountWord::UNIQUE,
            };
            let seq = CompactSeqDesc::colon(i64::from(fa), i64::from(fb)).unwrap_or(empty_seq);
            let elem_bytes = if i32::try_from(seq.len).is_ok() { 1 } else { 8 };
            self.check_long_vector_allowed(seq.len, elem_bytes)?;
            let mode = if i32::try_from(seq.len).is_ok() {
                CompactSeqMode::Integer
            } else {
                CompactSeqMode::Double
            };
            return Ok(EvalOutput::vis(RVal::CompactSeq(
                seq,
                mode,
                Rc::new(RAttrs::default()),
            )));
        }
        let mut warns = Vec::new();
        let da = to_dbl_vec(a, &mut warns)?;
        let db = to_dbl_vec(b, &mut warns)?;
        if da.len() > 1 || db.len() > 1 {
            warns.push("numerical expression has > 1 elements: only the first used");
        }
        self.flush_warnings(warns, env_id)?;
        let (Some(&fa), Some(&fb)) = (da.first(), db.first()) else {
            return Err(rt_err("argument of length 0").into());
        };
        if fa.is_na_or_nan() || fb.is_na_or_nan() || fa.is_infinite() || fb.is_infinite() {
            return Err(rt_err("NA/NaN argument").into());
        }
        self.eval_float_colon_endpoints(fa.to_f64(), fb.to_f64())
    }

    /// Evaluates `va:vb` for validated finite `f64` endpoints, using `CompactSeqDesc` when integral.
    ///
    /// # Arguments
    /// * `va` - Finite starting `f64`.
    /// * `vb` - Finite ending `f64`.
    ///
    /// # Returns
    /// `CompactSeq` or materialized `double` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates long-vector memory cap errors.
    fn eval_float_colon_endpoints(&self, va: f64, vb: f64) -> FlowResult {
        if va.fract() == 0.0
            && (-9_007_199_254_740_991.0..=9_007_199_254_740_991.0).contains(&va)
            && (-9_007_199_254_740_991.0..=9_007_199_254_740_991.0).contains(&vb)
        {
            let step_f = if va <= vb { 1.0 } else { -1.0 };
            let n_steps = ((vb - va) * step_f).floor().max(0.0);
            let end_f = n_steps.mul_add(step_f, va);
            let from64 = format!("{va:.0}").parse::<i64>().unwrap_or(0);
            let to64 = format!("{end_f:.0}").parse::<i64>().unwrap_or(0);
            let empty_seq = CompactSeqDesc {
                start: 0,
                step: 1,
                len: 0,
                refcount: RefCountWord::UNIQUE,
            };
            if (-2_147_483_647.0..=2_147_483_647.0).contains(&va)
                && (-2_147_483_647.0..=2_147_483_647.0).contains(&end_f)
            {
                let seq = CompactSeqDesc::colon(from64, to64).unwrap_or(empty_seq);
                let elem_bytes = if i32::try_from(seq.len).is_ok() { 1 } else { 8 };
                self.check_long_vector_allowed(seq.len, elem_bytes)?;
                let mode = if i32::try_from(seq.len).is_ok() {
                    CompactSeqMode::Integer
                } else {
                    CompactSeqMode::Double
                };
                return Ok(EvalOutput::vis(RVal::CompactSeq(
                    seq,
                    mode,
                    Rc::new(RAttrs::default()),
                )));
            }
            if n_steps + 1.0 > 4_194_304.0 {
                let seq = CompactSeqDesc::colon(from64, to64).unwrap_or(empty_seq);
                self.check_long_vector_allowed(seq.len, 8)?;
                return Ok(EvalOutput::vis(RVal::CompactSeq(
                    seq,
                    CompactSeqMode::Double,
                    Rc::new(RAttrs::default()),
                )));
            }
        }
        let step = if va <= vb { 1.0 } else { -1.0 };
        let count_f = ((vb - va) * step).floor() + 1.0;
        if count_f > 4_194_304.0 {
            return Err(rt_err("result would be too long a vector").into());
        }
        let count = format!("{count_f:.0}").parse::<usize>().unwrap_or(0);
        let mut out = Vec::with_capacity(count);
        for k in 0..count {
            let kf = k.to_string().parse::<f64>().unwrap_or(0.0);
            out.push(RDouble::from_f64(kf.mul_add(step, va)));
        }
        Ok(EvalOutput::vis(RVal::dbl_vec(out)))
    }

    /// Evaluates `sum`, `prod`, `min`, `max`, `range`, `mean`, `any`, and `all`.
    ///
    /// # Arguments
    /// * `name` - Reduction function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Reduced [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates type or coercion errors.
    pub(super) fn eval_summary_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut na_rm = false;
        let mut vals = Vec::new();
        for (t, v) in args {
            if t.as_deref() == Some("na.rm") {
                na_rm = self.eval_scalar_cond(v)?;
            } else {
                vals.push(v.clone());
            }
        }
        if matches!(name, "any" | "all") {
            return Ok(EvalOutput::vis(Self::eval_any_or_all(
                name == "any",
                &vals,
                na_rm,
            )?));
        }
        let mut warns = Vec::new();
        let res = match name {
            "sum" => eval_sum(&vals, na_rm, &mut warns)?,
            "min" => eval_min_max(&vals, false, na_rm, &mut warns)?,
            "max" => eval_min_max(&vals, true, na_rm, &mut warns)?,
            "range" => eval_min_max(&vals, false, na_rm, &mut warns).and_then(|lo| {
                eval_min_max(&vals, true, na_rm, &mut warns)
                    .and_then(|hi| combine_c(&[(None, lo), (None, hi)], &mut warns))
            })?,
            "prod" => Self::eval_prod_reduction(&vals, na_rm, &mut warns)?,
            _ => Self::eval_mean_reduction(&vals, na_rm, &mut warns)?,
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates `prod(..., na.rm)` across numeric/logical operands.
    ///
    /// # Arguments
    /// * `vals` - Operand values.
    /// * `na_rm` - Whether `NA`/`NaN` entries are skipped.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// Scalar `double` product [`RVal`].
    ///
    /// # Errors
    /// Propagates numeric coercion errors.
    fn eval_prod_reduction(
        vals: &[RVal],
        na_rm: bool,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let mut acc = RDouble::ONE;
        for v in vals {
            for d in to_dbl_vec(v, warns)? {
                if d.is_na_or_nan() {
                    if !na_rm {
                        return Ok(RVal::scalar_dbl(d));
                    }
                } else {
                    acc = RDouble::from_f64(acc.to_f64() * d.to_f64());
                }
            }
        }
        Ok(RVal::scalar_dbl(acc))
    }

    /// Evaluates `mean(x, na.rm)` with `O(1)` `CompactSeq` summation fast path.
    ///
    /// # Arguments
    /// * `vals` - Positional operand slice (`vals[0]` is `x`).
    /// * `na_rm` - Whether `NA`/`NaN` entries are skipped.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// Scalar `double` arithmetic mean [`RVal`].
    ///
    /// # Errors
    /// Propagates missing `x` or numeric coercion errors.
    fn eval_mean_reduction(
        vals: &[RVal],
        na_rm: bool,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let Some(first) = vals.first() else {
            return Err(rt_err("argument \"x\" is missing").into());
        };
        if let RVal::CompactSeq(seq_desc, ..) = first {
            let nf = seq::i64_to_f64_approx(i64::try_from(seq_desc.len).unwrap_or(i64::MAX));
            let m = seq_desc.sum_f64().to_f64() / nf;
            return Ok(RVal::scalar_dbl(RDouble::from_f64(m)));
        }
        let mut sum = 0.0_f64;
        let mut cnt: usize = 0;
        for d in to_dbl_vec(first, warns)? {
            if d.is_na_or_nan() {
                if !na_rm {
                    return Ok(RVal::scalar_dbl(d));
                }
            } else {
                sum += d.to_f64();
                cnt = cnt.saturating_add(1);
            }
        }
        if cnt == 0 {
            Ok(RVal::scalar_dbl(RDouble::NAN))
        } else {
            let cf = cnt.to_string().parse::<f64>().unwrap_or(1.0);
            Ok(RVal::scalar_dbl(RDouble::from_f64(sum / cf)))
        }
    }

    /// Evaluates Kleene three-valued `any(..., na.rm)` (`is_any = true`) or `all(..., na.rm)` (`is_any = false`).
    ///
    /// # Arguments
    /// * `is_any` - `true` for `any`, `false` for `all`.
    /// * `vals` - Operand values.
    /// * `na_rm` - Whether `NA` entries are ignored.
    ///
    /// # Returns
    /// Scalar `logical` [`RVal`].
    ///
    /// # Errors
    /// Propagates logical coercion errors.
    fn eval_any_or_all(is_any: bool, vals: &[RVal], na_rm: bool) -> FlowResult<RVal> {
        let mut seen_na = false;
        for v in vals {
            for l in to_lgl_vec(v)? {
                match l {
                    RLogical::True if is_any => return Ok(RVal::scalar_bool(true)),
                    RLogical::False if !is_any => return Ok(RVal::scalar_bool(false)),
                    RLogical::Na if !na_rm => seen_na = true,
                    RLogical::True | RLogical::False | RLogical::Na => {}
                }
            }
        }
        let fallback = if is_any {
            RLogical::False
        } else {
            RLogical::True
        };
        Ok(RVal::scalar_lgl(if seen_na {
            RLogical::Na
        } else {
            fallback
        }))
    }
}
