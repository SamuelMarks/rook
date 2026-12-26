// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vector/list constructors, `as.*` coercions, `typeof`/`mode`/`length`, and `is.*` predicates.

use crate::coerce::{
    materialize_altrep_to_atomic, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec,
    to_list_elems, to_raw_vec,
};
use crate::hooks_srcref::{ALTREP_AUTO_THRESHOLD, parse_nonneg_u64_len};
use crate::value::{
    AltRepBox, AtomicStorage, CompactSeqMode, EvalOutput, FlowResult, ListBox, RAttrs, RVal,
    VecBox, rt_err,
};
use crate::vm::Vm;
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_core::CompactSeqDesc;
use rook_rt_ffi::{
    ConstantRepScalar, DeferredCoerceAltRep, DeferredCoerceTarget, u64_to_f64_lossless_hi_lo,
};
use std::rc::Rc;

/// Computes `is.na(x)` preserving `names`, `dim`, and `dimnames`.
///
/// # Arguments
/// * `x` - Inspected [`RVal`].
///
/// # Returns
/// Logical `is.na` mask [`RVal`].
///
/// # Errors
/// Propagates `AltRep` materialization errors.
fn eval_is_na_rval(x: &RVal) -> RookResult<RVal> {
    let keep_attrs = RAttrs {
        names: x.attrs().and_then(|a| a.names.clone()),
        dim: x.attrs().and_then(|a| a.dim.clone()),
        dimnames: x.attrs().and_then(|a| a.dimnames.clone()),
        ..RAttrs::default()
    };
    let out: Vec<RLogical> = match x {
        RVal::Null => Vec::new(),
        RVal::CompactSeq(seq, ..) => vec![RLogical::False; usize::try_from(seq.len).unwrap_or(0)],
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Raw(v) => vec![RLogical::False; v.len()],
            AtomicStorage::Logical(v) => v.iter().map(|l| RLogical::from_bool(l.is_na())).collect(),
            AtomicStorage::Integer(v) => v.iter().map(|i| RLogical::from_bool(i.is_na())).collect(),
            AtomicStorage::Double(v) => v
                .iter()
                .map(|d| RLogical::from_bool(d.is_na_or_nan()))
                .collect(),
            AtomicStorage::Complex(v) => v.iter().map(|z| RLogical::from_bool(z.is_na())).collect(),
            AtomicStorage::Character(v) => {
                v.iter().map(|s| RLogical::from_bool(s.is_none())).collect()
            }
        },
        RVal::List(lb) => lb
            .elems
            .iter()
            .map(|e| {
                let is_elem_na = e.r_len_u64() == 1
                    && eval_is_na_rval(e)
                        .ok()
                        .and_then(|rv| to_lgl_vec(&rv).ok())
                        .and_then(|lv| lv.first().copied())
                        == Some(RLogical::True);
                RLogical::from_bool(is_elem_na)
            })
            .collect(),
        RVal::AltRep(ab) => {
            if ab.vec.backing.is_known_no_na() {
                vec![RLogical::False; usize::try_from(ab.vec.len()).unwrap_or(0)]
            } else {
                let mat = materialize_altrep_to_atomic(ab)?;
                return eval_is_na_rval(&mat);
            }
        }
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => vec![RLogical::False],
    };
    Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Logical(out),
        keep_attrs,
        true,
    ))))
}

/// Computes `is.nan(x)`, `is.infinite(x)`, or `is.finite(x)` on atomic vectors and `NULL`.
///
/// # Arguments
/// * `name` - `"is.nan"`, `"is.infinite"`, or `"is.finite"`.
/// * `x` - Inspected [`RVal`].
///
/// # Returns
/// Logical mask [`RVal`].
///
/// # Errors
/// Returns runtime error when `x` is a non-atomic type (`list`, `closure`, `environment`, `S4`, etc.).
fn eval_nan_inf_finite_rval(name: &str, x: &RVal) -> RookResult<RVal> {
    let keep_attrs = RAttrs {
        names: x.attrs().and_then(|a| a.names.clone()),
        dim: x.attrs().and_then(|a| a.dim.clone()),
        dimnames: x.attrs().and_then(|a| a.dimnames.clone()),
        ..RAttrs::default()
    };
    let out: Vec<RLogical> = match x {
        RVal::Null => Vec::new(),
        RVal::CompactSeq(seq, ..) => {
            vec![RLogical::from_bool(name == "is.finite"); usize::try_from(seq.len).unwrap_or(0)]
        }
        RVal::Atomic(vb) => eval_atomic_nan_inf_finite(name, &vb.storage),
        RVal::AltRep(ab) => {
            let mat = materialize_altrep_to_atomic(ab)?;
            return eval_nan_inf_finite_rval(name, &mat);
        }
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {
            return Err(rt_err(format!(
                "default method not implemented for type '{}'",
                x.typeof_str()
            )));
        }
    };
    Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Logical(out),
        keep_attrs,
        true,
    ))))
}

/// Evaluates `is.nan`, `is.infinite`, or `is.finite` over an [`AtomicStorage`] buffer.
///
/// # Arguments
/// * `name` - `"is.nan"`, `"is.infinite"`, or `"is.finite"`.
/// * `storage` - Backing [`AtomicStorage`].
///
/// # Returns
/// Element-wise [`RLogical`] vector.
#[must_use]
fn eval_atomic_nan_inf_finite(name: &str, storage: &AtomicStorage) -> Vec<RLogical> {
    match storage {
        AtomicStorage::Raw(v) => vec![RLogical::from_bool(name == "is.finite"); v.len()],
        AtomicStorage::Character(v) => vec![RLogical::False; v.len()],
        AtomicStorage::Logical(v) => v
            .iter()
            .map(|l| RLogical::from_bool(name == "is.finite" && !l.is_na()))
            .collect(),
        AtomicStorage::Integer(v) => v
            .iter()
            .map(|i| RLogical::from_bool(name == "is.finite" && !i.is_na()))
            .collect(),
        AtomicStorage::Double(v) => v
            .iter()
            .map(|d| {
                let b = match name {
                    "is.nan" => d.is_nan_not_na(),
                    "is.infinite" => d.is_infinite(),
                    _ => !d.is_na_or_nan() && !d.is_infinite(),
                };
                RLogical::from_bool(b)
            })
            .collect(),
        AtomicStorage::Complex(v) => v
            .iter()
            .map(|z| {
                let b = match name {
                    "is.nan" => {
                        (z.re.is_nan_not_na() || z.im.is_nan_not_na())
                            && !z.re.is_na_real()
                            && !z.im.is_na_real()
                    }
                    "is.infinite" => z.re.is_infinite() || z.im.is_infinite(),
                    _ => !z.is_na() && !z.re.is_infinite() && !z.im.is_infinite(),
                };
                RLogical::from_bool(b)
            })
            .collect(),
    }
}

impl Vm {
    /// Evaluates `list`, `pairlist`, `expression`, `length`, `length<-`, `is.na<-`, `xtfrm*`, `typeof`, and `mode`/`storage.mode`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates length/NA assignment or `xtfrm` errors.
    pub(super) fn eval_list_type_len_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "list" | "pairlist" => {
                let is_pl = name == "pairlist";
                if is_pl && args.is_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let any_named = args
                    .iter()
                    .any(|(t, _)| t.as_ref().is_some_and(|s| !s.is_empty()));
                let names = any_named.then(|| {
                    args.iter()
                        .map(|(t, _)| Some(t.clone().unwrap_or_default()))
                        .collect()
                });
                let elems = args.into_iter().map(|(_, v)| v).collect();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: is_pl,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names,
                        ..RAttrs::default()
                    },
                }))))
            }
            "expression" => {
                let elems = args.into_iter().map(|(_, v)| v).collect();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: false,
                    is_expr_vec: true,
                    attrs: RAttrs::default(),
                }))))
            }
            "length" => {
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                let len = v.r_len_u64();
                if let Ok(i32_len) = i32::try_from(len) {
                    return Ok(EvalOutput::vis(RVal::scalar_int(RInteger::from_raw_abi(
                        i32_len,
                    ))));
                }
                Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(
                    u64_to_f64_lossless_hi_lo(len),
                ))))
            }
            "length<-" => {
                let pkg = self.domain_ports.pkg;
                pkg.eval_length_assign(self, args, env_id)
            }
            "is.na<-" => {
                let pkg = self.domain_ports.pkg;
                pkg.eval_is_na_assign(self, args, env_id)
            }
            "xtfrm" | "xtfrm.default" => {
                let pkg = self.domain_ports.pkg;
                pkg.eval_xtfrm_default(self, &args, env_id)
            }
            "typeof" => {
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                Ok(EvalOutput::vis(RVal::scalar_str(v.typeof_str())))
            }
            _ => {
                // `mode` or `storage.mode`
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                let m = match v.typeof_str() {
                    "integer" | "double" if name == "mode" => "numeric",
                    "closure" | "builtin" => "function",
                    "symbol" => "name",
                    "language" => "call",
                    other => other,
                };
                Ok(EvalOutput::vis(RVal::scalar_str(m)))
            }
        }
    }

    /// Evaluates type and value predicates (`is.na`, `is.nan`, `is.finite`, `is.infinite`, `isTRUE`, `isFALSE`, `is.*`).
    ///
    /// # Arguments
    /// * `name` - Predicate name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    ///
    /// # Returns
    /// Logical [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] when `is.finite`/`is.infinite`/`is.nan` is called on non-atomic types.
    pub(super) fn eval_predicate_builtin(
        &self,
        name: &str,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let x = args.first().map_or(&RVal::Null, |(_, v)| v);
        if name == "is.na" {
            return Ok(EvalOutput::vis(eval_is_na_rval(x)?));
        }
        if matches!(name, "is.nan" | "is.infinite" | "is.finite") {
            return Ok(EvalOutput::vis(eval_nan_inf_finite_rval(name, x)?));
        }
        let flag = match name {
            "is.null" => matches!(x, RVal::Null),
            "is.object" => self.val_is_object(x),
            "is.logical" => x.typeof_str() == "logical",
            "is.integer" => {
                x.typeof_str() == "integer"
                    && !x
                        .attrs()
                        .and_then(|a| a.class.as_ref())
                        .is_some_and(|c| c.iter().any(|s| s == "factor"))
            }
            "is.double" => x.typeof_str() == "double",
            "is.numeric" => {
                matches!(x.typeof_str(), "integer" | "double")
                    && !x
                        .attrs()
                        .and_then(|a| a.class.as_ref())
                        .is_some_and(|c| c.iter().any(|s| s == "factor"))
            }
            "is.complex" => x.typeof_str() == "complex",
            "is.character" => x.typeof_str() == "character",
            "is.raw" => x.typeof_str() == "raw",
            "is.list" => matches!(x.typeof_str(), "list" | "pairlist"),
            "is.atomic" => matches!(x, RVal::Atomic(_) | RVal::CompactSeq(..) | RVal::AltRep(_)),
            "is.matrix" => x
                .attrs()
                .and_then(|a| a.dim.as_ref())
                .is_some_and(|d| d.len() == 2),
            "is.array" => x
                .attrs()
                .and_then(|a| a.dim.as_ref())
                .is_some_and(|d| !d.is_empty()),
            "is.function" => matches!(x, RVal::Closure(_) | RVal::Builtin(_)),
            "is.symbol" => matches!(x, RVal::Symbol(_) | RVal::MissingArg),
            "is.call" => matches!(x, RVal::Call(_)),
            "is.language" => {
                matches!(x, RVal::Symbol(_) | RVal::Call(_))
                    || matches!(x, RVal::List(lb) if lb.is_expr_vec)
            }
            "is.environment" => matches!(x, RVal::Env(_)),
            _ => {
                // `isTRUE` or `isFALSE`: reject `is.object(x)`, length != 1, or non-logical.
                if x.is_object() {
                    false
                } else if let RVal::Atomic(vb) = x
                    && let AtomicStorage::Logical(v) = &vb.storage
                    && let [only] = v.as_slice()
                {
                    if name == "isTRUE" {
                        only.is_true()
                    } else {
                        only.is_false()
                    }
                } else {
                    false
                }
            }
        };
        Ok(EvalOutput::vis(RVal::scalar_bool(flag)))
    }

    /// Evaluates explicit `as.*` coercions and zero-filled vector constructors (`integer(n)`, `numeric(n)`, `complex(...)`).
    ///
    /// # Arguments
    /// * `name` - Function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Coerced or allocated [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid size or coercion errors.
    pub(super) fn eval_coerce_alloc_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let res = match name {
            "as.logical" | "as.integer" | "as.double" | "as.numeric" | "as.complex"
            | "as.character" | "as.raw" => self.eval_as_atomic_coerce(name, args, &mut warns)?,
            "as.list" | "as.pairlist" | "as.symbol" | "as.name" | "as.call" | "as.environment" => {
                self.eval_as_structural_coerce(name, args)?
            }
            "complex" => self.eval_complex_constructor(args, env_id, &mut warns)?,
            _ => self.eval_zero_filled_constructor(name, args, env_id)?,
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates atomic `as.logical`, `as.integer`, `as.double`/`as.numeric`, `as.complex`, `as.character`, and `as.raw`.
    ///
    /// # Arguments
    /// * `name` - Coercion builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// Coerced atomic or `AltRep`/`CompactSeq` [`RVal`].
    ///
    /// # Errors
    /// Propagates long-vector limit or element coercion errors.
    fn eval_as_atomic_coerce(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let x = args.first().map_or(&RVal::Null, |(_, v)| v);
        let out =
            match name {
                "as.logical" => RVal::lgl_vec(to_lgl_vec(x)?),
                "as.integer" => {
                    if let RVal::CompactSeq(seq, ..) = x
                        && seq.fits_in_i32()
                    {
                        RVal::CompactSeq(*seq, CompactSeqMode::Integer, Rc::new(RAttrs::default()))
                    } else {
                        RVal::int_vec(to_int_vec(x, warns)?)
                    }
                }
                "as.double" | "as.numeric" => {
                    if let RVal::CompactSeq(seq, ..) = x {
                        RVal::CompactSeq(*seq, CompactSeqMode::Double, Rc::new(RAttrs::default()))
                    } else if let RVal::Atomic(vb) = x
                        && let AtomicStorage::Integer(iv) = &vb.storage
                        && vb.attrs.is_completely_empty()
                        && u64::try_from(iv.len()).unwrap_or(0) >= ALTREP_AUTO_THRESHOLD
                    {
                        let vec = self.altrep_registry.make_deferred_coerce(
                            DeferredCoerceAltRep::from_int_buffer(
                                Rc::from(iv.as_slice()),
                                DeferredCoerceTarget::ToDouble,
                            ),
                        );
                        RVal::AltRep(Rc::new(AltRepBox::new(vec)))
                    } else {
                        RVal::dbl_vec(to_dbl_vec(x, warns)?)
                    }
                }
                "as.complex" => RVal::cplx_vec(to_cplx_vec(x, warns)?),
                "as.character" => {
                    if let RVal::CompactSeq(seq, CompactSeqMode::Integer, attrs) = x
                        && attrs.is_completely_empty()
                        && seq.len >= ALTREP_AUTO_THRESHOLD
                    {
                        self.check_long_vector_allowed(seq.len, 8)?;
                        let vec = self.altrep_registry.make_deferred_coerce(
                            DeferredCoerceAltRep::from_seq(*seq, DeferredCoerceTarget::ToCharacter),
                        );
                        RVal::AltRep(Rc::new(AltRepBox::new(vec)))
                    } else {
                        RVal::chr_vec(to_chr_vec(x)?)
                    }
                }
                _ => RVal::raw_vec(to_raw_vec(x, warns)?),
            };
        Ok(out)
    }

    /// Evaluates structural coercions `as.list`, `as.pairlist`, `as.symbol`/`as.name`, `as.call`, and `as.environment`.
    ///
    /// # Arguments
    /// * `name` - Structural coercion builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    ///
    /// # Returns
    /// Coerced [`RVal`].
    ///
    /// # Errors
    /// Propagates empty symbol, empty call, or invalid environment errors.
    fn eval_as_structural_coerce(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult<RVal> {
        let x = args.first().map_or(&RVal::Null, |(_, v)| v);
        match name {
            "as.list" | "as.pairlist" => {
                if name == "as.pairlist" && x.r_len_u64() == 0 {
                    Ok(RVal::Null)
                } else {
                    let elems = to_list_elems(x)?;
                    let names = x.attrs().and_then(|a| a.names.clone());
                    Ok(RVal::List(Rc::new(ListBox {
                        elems,
                        is_pairlist: name == "as.pairlist",
                        is_expr_vec: false,
                        attrs: RAttrs {
                            names,
                            ..RAttrs::default()
                        },
                    })))
                }
            }
            "as.symbol" | "as.name" => {
                let s = to_chr_vec(x)?
                    .first()
                    .cloned()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| rt_err("attempt to use zero-length variable name"))?;
                Ok(RVal::Symbol(s))
            }
            "as.call" => {
                let elems = to_list_elems(x)?;
                let Some(head) = elems.first().cloned() else {
                    return Err(rt_err("invalid length 0 argument to 'as.call'").into());
                };
                let nms = x.attrs().and_then(|a| a.names.clone());
                let call_args = elems
                    .into_iter()
                    .enumerate()
                    .skip(1)
                    .map(|(i, e)| {
                        let tag = nms
                            .as_ref()
                            .and_then(|n| n.get(i))
                            .cloned()
                            .flatten()
                            .filter(|s| !s.is_empty());
                        (tag, e)
                    })
                    .collect();
                Ok(RVal::make_call(head, call_args))
            }
            _ => self.eval_as_environment_coerce(x),
        }
    }

    /// Evaluates `as.environment(x)` for environments, named lists, and search-path specifications.
    ///
    /// # Arguments
    /// * `x` - Input [`RVal`].
    ///
    /// # Returns
    /// Resolved [`RVal::Env`].
    ///
    /// # Errors
    /// Propagates invalid `as.environment` target or search-path lookup errors.
    fn eval_as_environment_coerce(&mut self, x: &RVal) -> FlowResult<RVal> {
        match x {
            RVal::Env(eid) => Ok(RVal::Env(*eid)),
            RVal::List(lb) => {
                let eid = self.alloc_env(Some(Self::EMPTY_ENV));
                if let Some(nms) = &lb.attrs.names {
                    for (nm_opt, val) in nms.iter().zip(&lb.elems) {
                        if let Some(nm) = nm_opt
                            && !nm.is_empty()
                        {
                            self.set_var(eid, nm.clone(), val.clone());
                        }
                    }
                }
                Ok(RVal::Env(eid))
            }
            RVal::Atomic(_) if matches!(x.typeof_str(), "character" | "integer" | "double") => {
                let pkg = self.domain_ports.pkg;
                let eid = pkg.resolve_env_or_search_arg(self, x)?;
                pkg.ensure_attached_std_hydrated(self, eid);
                Ok(RVal::Env(eid))
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("invalid object for 'as.environment'").into()),
        }
    }

    /// Evaluates `complex(length.out = 0L, real = numeric(), imaginary = numeric())`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// Allocated `complex` [`RVal`].
    ///
    /// # Errors
    /// Propagates negative length or numeric coercion errors.
    fn eval_complex_constructor(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let len_opt = self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "length.out", 0), env_id)?;
        let re_opt = Self::arg_by_tag_or_pos(args, "real", 1);
        let im_opt = Self::arg_by_tag_or_pos(args, "imaginary", 2);
        if re_opt.is_none() && im_opt.is_none() {
            let n = len_opt.unwrap_or(0);
            return Ok(RVal::cplx_vec(vec![
                RComplex::new(
                    RDouble::ZERO,
                    RDouble::ZERO
                );
                n
            ]));
        }
        let rv = re_opt.map_or_else(|| Ok(vec![RDouble::ZERO]), |v| to_dbl_vec(v, warns))?;
        let iv = im_opt.map_or_else(|| Ok(vec![RDouble::ZERO]), |v| to_dbl_vec(v, warns))?;
        let n = len_opt.unwrap_or_else(|| rv.len().max(iv.len()));
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let r = rv
                .get(i.checked_rem(rv.len().max(1)).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::ZERO);
            let im = iv
                .get(i.checked_rem(iv.len().max(1)).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::ZERO);
            if r.is_na_real() || im.is_na_real() {
                out.push(RComplex::NA);
            } else {
                out.push(RComplex::new(r, im));
            }
        }
        Ok(RVal::cplx_vec(out))
    }

    /// Evaluates zero-filled `logical(n)`, `integer(n)`, `numeric(n)`/`double(n)`, `character(n)`, and `raw(n)`.
    ///
    /// # Arguments
    /// * `name` - Constructor name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Allocated atomic or `ConstantRep` `AltRep` [`RVal`].
    ///
    /// # Errors
    /// Propagates negative or oversized length errors.
    fn eval_zero_filled_constructor(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<RVal> {
        let elem_bytes: u64 = match name {
            "logical" | "integer" => 4,
            "numeric" | "double" | "character" => 8,
            _ => 1,
        };
        if let Some((_, raw_len_arg)) = args.first()
            && raw_len_arg.typeof_str() == "double"
            && raw_len_arg.r_len_u64() == 1
            && let Ok(n_u64) = parse_nonneg_u64_len(raw_len_arg)
            && n_u64 > CompactSeqDesc::MAX_MATERIALIZE_LEN
        {
            self.check_long_vector_allowed(n_u64, elem_bytes)?;
            if name == "raw" {
                return Err(rt_err("negative or oversized length/extent is not allowed").into());
            }
            let scalar = match name {
                "logical" => ConstantRepScalar::Logical(RLogical::False),
                "integer" => ConstantRepScalar::Int(RInteger::ZERO),
                "numeric" | "double" => ConstantRepScalar::Double(RDouble::ZERO),
                _ => ConstantRepScalar::Character(Some(String::new())),
            };
            let vec = self.altrep_registry.make_constant_rep(scalar, n_u64);
            return Ok(RVal::AltRep(Rc::new(AltRepBox::new(vec))));
        }
        let n = self
            .opt_usize_arg(args.first().map(|(_, v)| v), env_id)?
            .unwrap_or(0);
        Ok(match name {
            "logical" => RVal::lgl_vec(vec![RLogical::False; n]),
            "integer" => RVal::int_vec(vec![RInteger::ZERO; n]),
            "numeric" | "double" => RVal::dbl_vec_no_na(vec![RDouble::ZERO; n]),
            "character" => RVal::chr_vec(vec![Some(String::new()); n]),
            _ => RVal::raw_vec(vec![0_u8; n]),
        })
    }
}
