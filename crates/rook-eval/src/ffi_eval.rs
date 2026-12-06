// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Evaluator marshaling bridge for `.RookCall` and [`rook_rt::ForeignCallable`] (`rook-eval::ffi_eval`).
//!
//! Translates [`RVal`] arguments into [`rook_rt::Sexp`] values in a scoped [`rook_rt::RookFfiContext`],
//! invokes foreign `extern "C"` callables safely, and converts outputs back into [`RVal`]s.

use crate::coerce::to_chr_vec;
use crate::value::{
    AtomicStorage, CompactSeqMode, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err,
};
use crate::vm::Vm;
use rook_core::{InternedStr, RRaw};
use rook_rt::{DecodedSexp, ForeignCallable, RookFfiContext, Sexp, VecData};
use std::rc::Rc;

impl Vm {
    /// Registers a clean-room [`ForeignCallable`] entrypoint invokable via `.RookCall("name", ...)`.
    ///
    /// # Arguments
    /// * `callable` - Foreign C-ABI callable descriptor.
    pub fn register_foreign_callable(&mut self, callable: ForeignCallable) {
        self.foreign_callables
            .insert(callable.name.clone(), callable);
    }

    /// Evaluates `.RookCall(name, ...)` against `self.foreign_callables`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    ///
    /// # Returns
    /// Visible [`EvalOutput`] wrapping the marshaled foreign return value.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on missing/invalid kernel name, unregistered symbol, arity
    /// mismatch, unsupported argument domain, or structured `rook_ffi_set_error` failure.
    pub fn eval_rook_call(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some((_, name_val)) = args.first() else {
            return Err(rt_err("'.RookCall' requires a character kernel name").into());
        };
        let names = to_chr_vec(name_val)?;
        let [Some(kname)] = names.as_slice() else {
            return Err(rt_err("'.RookCall' first argument must be a single non-NA string").into());
        };
        let Some(callable) = self.foreign_callables.get(kname).cloned() else {
            return Err(rt_err(format!("foreign callable '{kname}' is not registered")).into());
        };
        let actual_args = args.get(1..).unwrap_or_default();
        if let Some(expected) = callable.arity
            && actual_args.len() != usize::from(expected)
        {
            return Err(rt_err(format!(
                "foreign callable '{kname}' expects {expected} arguments, got {}",
                actual_args.len()
            ))
            .into());
        }

        let mut ctx = RookFfiContext::new();
        let mut sexp_args = Vec::with_capacity(actual_args.len());
        for (_, aval) in actual_args {
            sexp_args.push(marshal_rval_to_sexp(aval, &mut ctx)?);
        }
        let ret_sexp = ctx
            .invoke(callable.func, &sexp_args)
            .map_err(EvalFlow::Error)?;
        let out_rval = marshal_sexp_to_rval(ret_sexp, &ctx)?;
        Ok(EvalOutput::vis(out_rval))
    }
}

/// Marshals an [`RVal`] into a [`Sexp`] within `ctx`.
///
/// # Arguments
/// * `val` - Input [`RVal`].
/// * `ctx` - Active [`RookFfiContext`].
///
/// # Returns
/// Marshaled [`Sexp`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] for non-data runtime objects (`closure`, `environment`, `S4`, etc.).
fn marshal_rval_to_sexp(val: &RVal, ctx: &mut RookFfiContext) -> FlowResult<Sexp> {
    match val {
        RVal::Null => Ok(Sexp::NULL),
        RVal::Atomic(vb) => {
            let data = match &vb.storage {
                AtomicStorage::Logical(v) => VecData::Logical(v.clone()),
                AtomicStorage::Integer(v) => VecData::Int(v.clone()),
                AtomicStorage::Double(v) => VecData::Double(v.clone()),
                AtomicStorage::Complex(v) => VecData::Complex(v.clone()),
                AtomicStorage::Raw(v) => VecData::Raw(v.iter().copied().map(RRaw::new).collect()),
                AtomicStorage::Character(v) => VecData::Character(
                    v.iter()
                        .map(|opt| match opt {
                            None => InternedStr::Na,
                            Some(s) => ctx
                                .interner
                                .intern(s)
                                .map_or(InternedStr::Na, InternedStr::Present),
                        })
                        .collect(),
                ),
            };
            Ok(ctx.heap.alloc_vec(data).1)
        }
        RVal::CompactSeq(seq, mode, _) => match mode {
            CompactSeqMode::Integer => Ok(ctx.heap.alloc_seq(*seq).1),
            CompactSeqMode::Double => {
                let dbls = seq.materialize_f64().map_err(EvalFlow::Error)?;
                Ok(ctx.heap.alloc_vec(VecData::Double(dbls)).1)
            }
        },
        RVal::List(lb) => {
            let mut elems = Vec::with_capacity(lb.elems.len());
            for elem in &lb.elems {
                elems.push(marshal_rval_to_sexp(elem, ctx)?);
            }
            Ok(ctx.heap.alloc_vec(VecData::List(elems)).1)
        }
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_) => Err(rt_err("unsupported argument type passed to '.RookCall'").into()),
    }
}

/// Marshals a returned [`Sexp`] from `ctx` back into an owned [`RVal`].
///
/// # Arguments
/// * `sexp` - Returned [`Sexp`].
/// * `ctx` - Completed [`RookFfiContext`].
///
/// # Returns
/// Converted [`RVal`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] if `sexp` references an invalid or unsupported handle.
fn marshal_sexp_to_rval(sexp: Sexp, ctx: &RookFfiContext) -> FlowResult<RVal> {
    match sexp.decode() {
        Some(DecodedSexp::Null) => Ok(RVal::Null),
        Some(DecodedSexp::Logical(l)) => Ok(RVal::scalar_lgl(l)),
        Some(DecodedSexp::Int(i)) => Ok(RVal::scalar_int(i)),
        Some(DecodedSexp::Double(d)) => Ok(RVal::scalar_dbl(d)),
        Some(DecodedSexp::Raw(r)) => Ok(RVal::raw_vec(vec![r.byte()])),
        Some(DecodedSexp::Str(s)) => {
            let text = s
                .symbol()
                .and_then(|sym| ctx.interner.resolve(sym).ok())
                .map(str::to_owned);
            Ok(RVal::chr_vec(vec![text]))
        }
        Some(DecodedSexp::CompactSeq(sid)) => {
            let desc = *ctx.heap.seq_slot(sid).map_err(EvalFlow::Error)?;
            Ok(RVal::CompactSeq(
                desc,
                CompactSeqMode::Integer,
                Rc::new(RAttrs::default()),
            ))
        }
        Some(DecodedSexp::Vector(vid)) => {
            let slot = ctx.heap.vec_slot(vid).map_err(EvalFlow::Error)?;
            match &slot.data {
                VecData::Logical(v) => Ok(RVal::lgl_vec(v.clone())),
                VecData::Int(v) => Ok(RVal::int_vec(v.clone())),
                VecData::Double(v) => Ok(RVal::dbl_vec(v.clone())),
                VecData::Complex(v) => Ok(RVal::cplx_vec(v.clone())),
                VecData::Raw(v) => Ok(RVal::raw_vec(v.iter().map(|b| b.byte()).collect())),
                VecData::Character(v) => Ok(RVal::chr_vec(
                    v.iter()
                        .map(|item| {
                            item.symbol()
                                .and_then(|sym| ctx.interner.resolve(sym).ok())
                                .map(str::to_owned)
                        })
                        .collect(),
                )),
                VecData::List(elems) => {
                    let mut out = Vec::with_capacity(elems.len());
                    for &e in elems {
                        out.push(marshal_sexp_to_rval(e, ctx)?);
                    }
                    Ok(RVal::List(Rc::new(ListBox {
                        elems: out,
                        is_pairlist: false,
                        is_expr_vec: false,
                        attrs: RAttrs::default(),
                    })))
                }
            }
        }
        Some(
            DecodedSexp::Environment(_)
            | DecodedSexp::Promise(_)
            | DecodedSexp::Closure(_)
            | DecodedSexp::S4Object(_),
        )
        | None => Err(rt_err("invalid or unsupported Sexp returned from '.RookCall'").into()),
    }
}
