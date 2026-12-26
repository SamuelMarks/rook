// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Environment hooks, weakrefs, finalizers, `AltRep`, and `srcref` (`rook-eval-core::hooks_srcref`).
//!
//! Implements active/locked bindings, ephemeron weak references, `reg.finalizer`, `srcref`/`srcfile`
//! source provenance, and 64-bit `lengths()`.

/// `SrcrefLineTable`, `srcfile()`, `srcfilecopy()`, `srcref()`, and source-annotated AST lowering.
///
pub mod srcref;
/// Ephemeron weak references, `reg.finalizer`, deterministic `gc()`, and `AltRep` vector builtins.
///
pub mod weakref_altrep;

pub use srcref::{
    compute_srcref_lloc, make_srcref_rval, parse_and_lower_r_with_srcref,
    split_source_lines_for_srcfile,
};
pub use weakref_altrep::{
    ALTREP_AUTO_THRESHOLD, FinalizerTarget, MAX_LONG_VEC_LEN_U64, PendingFinalizerCall,
    RegisteredFinalizer, WeakRefSlot,
};

use crate::coerce::{to_chr_vec, to_dbl_vec};
use crate::value::{
    AltRepBox, AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::{VarSlot, Vm};
use rook_core::{ActiveBindingId, RDouble, RInteger};
use rook_error::RookResult;
use rook_rt_core::CompactSeqDesc;
use rook_rt_ffi::{ConstantRepScalar, u64_to_f64_lossless_hi_lo};
use std::rc::Rc;

/// Returns `true` when `name` is handled by [`Vm::eval_hooks_or_srcref_builtin`].
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// `true` if `name` belongs to Phase 9 hooks, weakrefs/finalizers, `AltRep` helpers, `srcref`, or `lengths`.
#[must_use]
pub fn is_hooks_or_srcref_builtin(name: &str) -> bool {
    matches!(
        name,
        "makeActiveBinding"
            | "bindingIsActive"
            | "lockEnvironment"
            | "environmentIsLocked"
            | "lockBinding"
            | "unlockBinding"
            | "bindingIsLocked"
            | "reg.finalizer"
            | "gc"
            | ".rook_make_weakref"
            | ".rook_weakref_key"
            | ".rook_weakref_value"
            | ".rook_is_altrep"
            | ".rook_altrep_class"
            | ".rook_constant_rep"
            | ".rook_deferred_coerce"
            | ".rook_slice_view"
            | "srcfile"
            | "srcfilecopy"
            | "srcref"
            | "getSrcLines"
            | "getSrcref"
            | "getSrcFilename"
            | "getSrcLocation"
            | "as.character.srcref"
            | "print.srcref"
            | "print.srcfile"
            | "lengths"
    )
}

/// Extracts a non-empty symbol or 1-element character string argument (`sym` in binding primitives).
///
/// # Arguments
/// * `arg` - Optional argument [`RVal`].
///
/// # Returns
/// Symbol name string.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when missing, `NA`, empty, or not a symbol/character scalar.
pub fn extract_binding_sym_arg(arg: Option<&RVal>) -> RookResult<String> {
    let Some(val) = arg else {
        return Err(rt_err("argument \"sym\" is missing, with no default"));
    };
    if let RVal::Symbol(s) = val {
        if s.is_empty() {
            return Err(rt_err("zero-length variable name"));
        }
        return Ok(s.clone());
    }
    if val.typeof_str() != "character" || val.r_len_u64() != 1 {
        return Err(rt_err("only symbol or character(1) 'sym' expected"));
    }
    let chrs = to_chr_vec(val).unwrap_or_default();
    let name = chrs
        .first()
        .cloned()
        .flatten()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| rt_err("zero-length or NA variable name"))?;
    Ok(name)
}

/// Extracts a required [`RVal::Env`] argument (`env` in binding/lock primitives).
///
/// # Arguments
/// * `arg` - Optional argument [`RVal`].
/// * `default_env` - Optional default environment id when `arg` is `None`.
///
/// # Returns
/// Resolved environment id in `Vm::envs`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `arg` is not an environment.
pub fn extract_env_arg(arg: Option<&RVal>, default_env: Option<u32>) -> RookResult<u32> {
    match arg {
        None | Some(RVal::MissingArg) => {
            default_env.ok_or_else(|| rt_err("use of NULL environment is defunct"))
        }
        Some(RVal::Env(eid)) => Ok(*eid),
        Some(_) => Err(rt_err("not an environment")),
    }
}

/// Parses a non-negative 64-bit vector length or count from an integer or exact-integer `double` scalar.
///
/// # Arguments
/// * `val` - Scalar numeric [`RVal`].
///
/// # Returns
/// Non-negative `u64` length (`<= MAX_LONG_VEC_LEN_U64`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on empty, negative, `NA`/`NaN`, or out-of-range length arguments.
pub fn parse_nonneg_u64_len(val: &RVal) -> RookResult<u64> {
    let mut warns = Vec::new();
    let dbls = to_dbl_vec(val, &mut warns)?;
    let Some(&first) = dbls.first() else {
        return Err(rt_err("invalid 'length' argument"));
    };
    if dbls.len() != 1 || first.is_na_or_nan() || first.is_infinite() {
        return Err(rt_err("invalid 'length' argument"));
    }
    let f = first.to_f64().trunc();
    if f < 0.0 || f > u64_to_f64_lossless_hi_lo(MAX_LONG_VEC_LEN_U64) {
        return Err(rt_err("invalid 'length' argument"));
    }
    Ok(format!("{f:.0}").parse::<u64>().unwrap_or(0))
}

impl Vm {
    /// Dispatches Phase 9 active/locked binding, weakref, finalizer, `AltRep`, `srcref`, and `lengths` builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates lock violations, invalid argument errors, or 32-bit `E0906` limits.
    pub fn eval_hooks_or_srcref_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "makeActiveBinding" => self.eval_make_active_binding(args),
            "bindingIsActive" => self.eval_binding_is_active(args),
            "lockEnvironment" => self.eval_lock_environment(args),
            "environmentIsLocked" => self.eval_environment_is_locked(args),
            "lockBinding" => self.eval_set_binding_lock(args, true),
            "unlockBinding" => self.eval_set_binding_lock(args, false),
            "bindingIsLocked" => self.eval_binding_is_locked(args),
            "reg.finalizer" => self.eval_reg_finalizer(args),
            "gc" => self.eval_gc_builtin(args),
            ".rook_make_weakref" => self.eval_make_weakref(args),
            ".rook_weakref_key" => self.eval_weakref_accessor(args, true),
            ".rook_weakref_value" => self.eval_weakref_accessor(args, false),
            ".rook_is_altrep" => Ok(Self::eval_rook_is_altrep(args)),
            ".rook_altrep_class" => Ok(Self::eval_rook_altrep_class(args)),
            ".rook_constant_rep" => self.eval_rook_constant_rep(args),
            ".rook_deferred_coerce" => self.eval_rook_deferred_coerce(args),
            ".rook_slice_view" => self.eval_rook_slice_view(args),
            "srcfile" => self.eval_srcfile_builtin(args),
            "srcfilecopy" => self.eval_srcfilecopy_builtin(args),
            "srcref" => self.eval_srcref_builtin(args),
            "getSrcLines" => self.eval_get_src_lines(args),
            "getSrcref" => Ok(self.eval_get_srcref(args)),
            "getSrcFilename" => self.eval_get_src_filename(args),
            "getSrcLocation" => self.eval_get_src_location(args),
            "as.character.srcref" => Ok(self.eval_as_character_srcref(args)),
            "print.srcref" => Ok(self.eval_print_srcref(args)),
            "print.srcfile" => Ok(self.eval_print_srcfile(args)),
            _ => self.eval_lengths_builtin(args, env_id),
        }
    }

    /// Evaluates `makeActiveBinding(sym, fun, env = .GlobalEnv)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid symbol/function/environment or locked-binding errors.
    fn eval_make_active_binding(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sym = extract_binding_sym_arg(Self::arg_by_tag_or_pos(args, "sym", 0))?;
        let fun = Self::arg_by_tag_or_pos(args, "fun", 1)
            .cloned()
            .unwrap_or(RVal::Null);
        if !matches!(fun, RVal::Closure(_) | RVal::Builtin(_)) {
            return Err(rt_err("second argument must be a function").into());
        }
        let eid = extract_env_arg(
            Self::arg_by_tag_or_pos(args, "env", 2),
            Some(Self::GLOBAL_ENV),
        )?;
        self.check_env_mutable(eid, &sym)?;
        let idx = usize::try_from(eid).unwrap_or(usize::MAX);
        let raw_ab = self.next_active_binding_raw;
        self.next_active_binding_raw = self.next_active_binding_raw.saturating_add(1);
        let ab_id = ActiveBindingId::from_raw(raw_ab).unwrap_or(ActiveBindingId::MIN);

        let Some(env) = self.envs.get_mut(idx) else {
            return Err(rt_err("invalid environment").into());
        };
        if env.locked_bindings.contains(&sym) {
            return Err(
                rt_err(format!("cannot change value of locked binding for '{sym}'")).into(),
            );
        }
        match env.bindings.get(&sym) {
            Some(VarSlot::ActiveBinding { .. }) => {}
            Some(
                VarSlot::Eager(_) | VarSlot::Promise { .. } | VarSlot::Missing | VarSlot::Dots(_),
            ) => {
                return Err(rt_err("symbol already has a regular binding").into());
            }
            None => {
                if env.is_locked {
                    return Err(rt_err("cannot add bindings to a locked environment").into());
                }
            }
        }
        env.bindings.insert(
            sym,
            VarSlot::ActiveBinding {
                id: ab_id,
                func: fun,
                locked: false,
            },
        );
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `bindingIsActive(sym, env)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing binding or invalid environment errors.
    fn eval_binding_is_active(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sym = extract_binding_sym_arg(Self::arg_by_tag_or_pos(args, "sym", 0))?;
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 1), None)?;
        let env = self
            .envs
            .get(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        let Some(slot) = env.bindings.get(&sym) else {
            return Err(rt_err(format!("no binding for \"{sym}\"")).into());
        };
        Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
            slot,
            VarSlot::ActiveBinding { .. }
        ))))
    }

    /// Evaluates `lockEnvironment(env, bindings = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid environment or `bindings` condition errors.
    fn eval_lock_environment(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 0), None)?;
        let lock_bindings = match Self::arg_by_tag_or_pos(args, "bindings", 1) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let env = self
            .envs
            .get_mut(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        env.is_locked = true;
        if lock_bindings {
            let keys: Vec<String> = env.bindings.keys().cloned().collect();
            for k in keys {
                env.locked_bindings.insert(k.clone());
                if let Some(VarSlot::ActiveBinding { locked, .. }) = env.bindings.get_mut(&k) {
                    *locked = true;
                }
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `environmentIsLocked(env)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid environment errors.
    fn eval_environment_is_locked(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 0), None)?;
        let env = self
            .envs
            .get(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        Ok(EvalOutput::vis(RVal::scalar_bool(
            env.is_locked || env.is_sealed,
        )))
    }

    /// Evaluates `lockBinding(sym, env)` (`lock = true`) and `unlockBinding(sym, env)` (`lock = false`).
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    /// * `lock` - `true` to lock the binding, `false` to unlock it.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing binding, sealed environment, or invalid argument errors.
    fn eval_set_binding_lock(&mut self, args: &[(Option<String>, RVal)], lock: bool) -> FlowResult {
        let sym = extract_binding_sym_arg(Self::arg_by_tag_or_pos(args, "sym", 0))?;
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 1), None)?;
        if !lock {
            self.check_env_mutable(eid, &sym)?;
        }
        let env = self
            .envs
            .get_mut(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        let Some(slot) = env.bindings.get_mut(&sym) else {
            return Err(rt_err(format!("no binding for \"{sym}\"")).into());
        };
        if lock {
            env.locked_bindings.insert(sym);
            if let VarSlot::ActiveBinding { locked, .. } = slot {
                *locked = true;
            }
        } else {
            env.locked_bindings.remove(&sym);
            if let VarSlot::ActiveBinding { locked, .. } = slot {
                *locked = false;
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `bindingIsLocked(sym, env)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing binding or invalid environment errors.
    fn eval_binding_is_locked(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sym = extract_binding_sym_arg(Self::arg_by_tag_or_pos(args, "sym", 0))?;
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 1), None)?;
        let env = self
            .envs
            .get(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        let Some(slot) = env.bindings.get(&sym) else {
            return Err(rt_err(format!("no binding for \"{sym}\"")).into());
        };
        let is_locked = env.is_sealed
            || env.locked_bindings.contains(&sym)
            || matches!(slot, VarSlot::ActiveBinding { locked: true, .. });
        Ok(EvalOutput::vis(RVal::scalar_bool(is_locked)))
    }

    /// Evaluates `lengths(x, use.names = TRUE)` returning `integer` when all element lengths fit `i32`
    /// and upgrading seamlessly to `double` when any element's 64-bit length exceeds `i32::MAX`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    /// * `_env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `integer` or `double` element-length vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-vector `x` or invalid `use.names` errors.
    fn eval_lengths_builtin(&self, args: &[(Option<String>, RVal)], _env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let use_names = match Self::arg_by_tag_or_pos(args, "use.names", 1) {
            None | Some(RVal::MissingArg) => true,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let out_names = if use_names {
            x.attrs().and_then(|a| a.names.clone())
        } else {
            None
        };
        let attrs = RAttrs {
            names: out_names,
            ..RAttrs::default()
        };
        match x {
            RVal::Null => Ok(EvalOutput::vis(RVal::int_vec(Vec::new()))),
            RVal::List(lb) => {
                let raw_lens: Vec<u64> = lb.elems.iter().map(RVal::r_len_u64).collect();
                let any_long = raw_lens.iter().any(|&n| i32::try_from(n).is_err());
                if any_long {
                    let dbls: Vec<RDouble> = raw_lens
                        .into_iter()
                        .map(|n| RDouble::from_f64(u64_to_f64_lossless_hi_lo(n)))
                        .collect();
                    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                        AtomicStorage::Double(dbls),
                        attrs,
                        true,
                    )))))
                } else {
                    let ints: Vec<RInteger> = raw_lens
                        .into_iter()
                        .map(|n| {
                            RInteger::from_finite_i32(i32::try_from(n).unwrap_or(0))
                                .unwrap_or(RInteger::ZERO)
                        })
                        .collect();
                    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                        AtomicStorage::Integer(ints),
                        attrs,
                        true,
                    )))))
                }
            }
            RVal::Atomic(_) | RVal::CompactSeq(..) | RVal::AltRep(_) => {
                let total = x.r_len_u64();
                if total > CompactSeqDesc::MAX_MATERIALIZE_LEN {
                    let vec = self
                        .altrep_registry
                        .clone()
                        .make_constant_rep(ConstantRepScalar::Int(RInteger::ONE), total);
                    return Ok(EvalOutput::vis(RVal::AltRep(Rc::new(AltRepBox::new(vec)))));
                }
                let n = usize::try_from(total).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Integer(vec![RInteger::ONE; n]),
                    attrs,
                    true,
                )))))
            }
            RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("invalid 'x' argument to 'lengths'").into()),
        }
    }
}
