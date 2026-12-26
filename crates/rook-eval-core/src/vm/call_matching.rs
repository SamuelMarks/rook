// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 3-pass formal argument matching, frame binding population, and native `@rook_fn_*` kernels.

use super::{CallFrame, RegisteredNativeKernel, S3ActiveContext, VarSlot, Vm};
use crate::core_types::S4ActiveContext;
use crate::fast_ir::{is_guarded_base_primitive, literal_finite_i32, literal_scalar_f64};
use crate::oop::{S3DispatchEpoch, is_s3_dotted_binding};
use crate::value::{
    AtomicStorage, ClosureVal, FlowResult, FormalSpec, RAttrs, RVal, VecBox, rt_err,
};
use rook_core::{RDouble, RInteger};
use rook_rt_core::{
    KernelId, NativeKernelEntry, NativeKernelSig, NativeParamAbi, NativeRetAbi,
    abi::{alloc_f64_kernel_buf_from_rdouble, rook_rt_release, take_f64_kernel_buf_to_rdouble},
};
use std::rc::Rc;

/// Call-site actual argument representation passed into closure argument matching.
#[derive(Debug, Clone)]
pub(super) enum SuppliedActual {
    /// Explicitly empty argument slot (`f(, 2L)`).
    ExplicitMissing,
    /// Pre-evaluated pure actual bound directly to [`VarSlot::Eager`] with zero promise allocation.
    Eager(
        /// Already-evaluated [`RVal`].
        RVal,
    ),
    /// Lazy promise thunk index in `Vm::promises`.
    Promise(
        /// Promise table index.
        u32,
    ),
}

/// Performs R's 3-pass argument matching (exact -> partial before `...` -> positional + `...`).
///
/// # Arguments
/// Result pair `(matched_formals, collected_dots_promises)` produced by [`match_closure_actuals`].
pub(super) type MatchedClosureActuals = (Vec<Option<SuppliedActual>>, Vec<(Option<String>, u32)>);

/// Performs R's 3-pass argument matching (exact -> partial before `...` -> positional + `...`).
///
/// # Arguments
/// * `params` - Closure formal parameter specifications.
/// * `supplied` - Call-site `(optional_tag, SuppliedActual)` pairs.
///
/// # Returns
/// `(matched_formals, collected_dots_promises)`.
///
/// # Errors
/// Returns [`crate::value::EvalFlow::Error`] on duplicate matches, ambiguous prefixes, or unused actuals.
pub(super) fn match_closure_actuals(
    params: &[FormalSpec],
    supplied: Vec<(Option<String>, SuppliedActual)>,
) -> FlowResult<MatchedClosureActuals> {
    let dots_pos = params.iter().position(|p| p.is_dots);
    let n_params = params.len();
    let mut matched_param: Vec<Option<SuppliedActual>> = vec![None; n_params];
    let mut used_supplied = vec![false; supplied.len()];

    for (si, (stag, sactual)) in supplied.iter().enumerate() {
        if let Some(t) = stag
            && !t.is_empty()
            && let Some(pi) = params.iter().position(|p| !p.is_dots && p.name == *t)
        {
            if matched_param.get(pi).and_then(Option::as_ref).is_some() {
                return Err(rt_err(format!(
                    "formal argument \"{t}\" matched by multiple actual arguments"
                ))
                .into());
            }
            let _ = matched_param
                .get_mut(pi)
                .map(|slot| *slot = Some(sactual.clone()));
            let _ = used_supplied.get_mut(si).map(|u| *u = true);
        }
    }

    let partial_limit = dots_pos.unwrap_or(n_params);
    for (si, (stag, sactual)) in supplied.iter().enumerate() {
        if used_supplied.get(si).copied().unwrap_or(false) {
            continue;
        }
        if let Some(t) = stag
            && !t.is_empty()
        {
            let mut candidates = Vec::new();
            for (pi, p) in params.iter().take(partial_limit).enumerate() {
                if matched_param.get(pi).and_then(Option::as_ref).is_none() && p.name.starts_with(t)
                {
                    candidates.push(pi);
                }
            }
            if candidates.len() > 1 {
                return Err(rt_err(format!(
                    "actual argument \"{t}\" matches multiple formal arguments"
                ))
                .into());
            }
            if let [pi] = candidates.as_slice() {
                let _ = matched_param
                    .get_mut(*pi)
                    .map(|slot| *slot = Some(sactual.clone()));
                let _ = used_supplied.get_mut(si).map(|u| *u = true);
            }
        }
    }

    let mut next_formal: usize = 0;
    let mut dots_collected: Vec<(Option<String>, u32)> = Vec::new();
    for (si, (stag, sactual)) in supplied.into_iter().enumerate() {
        if used_supplied.get(si).copied().unwrap_or(false) {
            continue;
        }
        if stag.as_ref().is_none_or(String::is_empty) {
            while next_formal < partial_limit
                && matched_param
                    .get(next_formal)
                    .and_then(Option::as_ref)
                    .is_some()
            {
                next_formal = next_formal.saturating_add(1);
            }
            if next_formal < partial_limit {
                let _ = matched_param
                    .get_mut(next_formal)
                    .map(|slot| *slot = Some(sactual));
                next_formal = next_formal.saturating_add(1);
                continue;
            }
        }
        if dots_pos.is_some() {
            if let SuppliedActual::Promise(pid) = sactual {
                dots_collected.push((stag, pid));
            }
        } else {
            return Err(rt_err("unused argument(s) in function call").into());
        }
    }
    Ok((matched_param, dots_collected))
}

impl Vm {
    /// Binds matched formal parameters and `...` into `frame_env`.
    ///
    /// # Arguments
    /// * `frame_env` - Newly allocated closure frame environment id.
    /// * `params` - Closure formal parameter specifications.
    /// * `matched_param` - Matched actual slots aligned with `params`.
    /// * `dots_collected` - Collected variadic `(tag, promise_id)` entries.
    pub(super) fn populate_closure_frame_bindings(
        &mut self,
        frame_env: u32,
        params: &[FormalSpec],
        mut matched_param: Vec<Option<SuppliedActual>>,
        dots_collected: &[(Option<String>, u32)],
    ) {
        let frame_idx = usize::try_from(frame_env).unwrap_or(usize::MAX);
        for (pi, p) in params.iter().enumerate() {
            if p.is_dots {
                let _ = self.envs.get_mut(frame_idx).map(|env| {
                    env.bindings
                        .insert("...".to_owned(), VarSlot::Dots(dots_collected.to_vec()));
                });
                continue;
            }
            let bound = match matched_param.get_mut(pi).and_then(Option::take) {
                Some(SuppliedActual::Eager(val)) => VarSlot::Eager(val),
                Some(SuppliedActual::Promise(pid)) => VarSlot::Promise {
                    pid,
                    is_default: false,
                },
                Some(SuppliedActual::ExplicitMissing) | None => {
                    p.default_expr.as_ref().map_or(VarSlot::Missing, |def_e| {
                        let dpid = self.alloc_promise(def_e.clone(), frame_env);
                        VarSlot::Promise {
                            pid: dpid,
                            is_default: true,
                        }
                    })
                }
            };
            if is_guarded_base_primitive(&p.name) {
                self.base_guard_epoch.bump();
            }
            if is_s3_dotted_binding(&p.name) {
                self.s3_dispatch_epoch.bump();
            }
            let _ = self.envs.get_mut(frame_idx).map(|env| {
                env.bindings.insert(p.name.clone(), bound);
            });
        }
    }

    /// Populates `.Generic`, `.Method`, and `.Class` inside `frame_env` when entering an S3 method.
    ///
    /// # Arguments
    /// * `frame_env` - Closure frame environment id.
    /// * `s3_ctx` - Optional active S3 dispatch context.
    pub(super) fn populate_s3_frame_bindings(
        &mut self,
        frame_env: u32,
        s3_ctx: Option<&S3ActiveContext>,
    ) {
        if let Some(ctx) = s3_ctx {
            self.set_var(
                frame_env,
                ".Generic".to_owned(),
                RVal::scalar_str(ctx.generic.clone()),
            );
            self.set_var(
                frame_env,
                ".Method".to_owned(),
                RVal::scalar_str(ctx.method_name.clone()),
            );
            self.set_var(
                frame_env,
                ".Class".to_owned(),
                RVal::chr_vec(ctx.remaining_classes.iter().cloned().map(Some).collect()),
            );
        }
    }

    /// Populates `.Generic`, `.defined`, `.target`, `.Method`, and `.nextMethod` inside an S4 method frame.
    ///
    /// # Arguments
    /// * `frame_env` - Closure frame environment id.
    /// * `cl` - Invoked S4 method [`ClosureVal`].
    /// * `s4c` - Active [`S4ActiveContext`].
    pub(super) fn populate_s4_frame_bindings(
        &mut self,
        frame_env: u32,
        cl: &Rc<ClosureVal>,
        s4c: &S4ActiveContext,
    ) {
        let pnames: Vec<Option<String>> = s4c.param_names.iter().cloned().map(Some).collect();
        let sig_names = (!pnames.is_empty()).then_some(pnames);
        let def_v = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(s4c.defined_sig.iter().cloned().map(Some).collect()),
            RAttrs {
                names: sig_names.clone(),
                ..RAttrs::default()
            },
        )));
        let tgt_v = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(s4c.target_sig.iter().cloned().map(Some).collect()),
            RAttrs {
                names: sig_names,
                ..RAttrs::default()
            },
        )));
        self.set_var(
            frame_env,
            ".Generic".to_owned(),
            RVal::scalar_str(s4c.generic.clone()),
        );
        self.set_var(frame_env, ".defined".to_owned(), def_v);
        self.set_var(frame_env, ".target".to_owned(), tgt_v);
        self.set_var(frame_env, ".Method".to_owned(), RVal::Closure(cl.clone()));
        if let Some((_, next_fn)) = s4c.remaining_chain.first() {
            self.set_var(frame_env, ".nextMethod".to_owned(), next_fn.clone());
        }
    }

    /// Captures an unhandled error traceback frame on the cold error path of `exec_fast_plan`.
    ///
    /// # Arguments
    /// * `cl` - Faulting [`ClosureVal`].
    /// * `full_call` - Call expression.
    /// * `caller_env` - Caller environment id.
    pub(super) fn record_fast_plan_error_frame(
        &mut self,
        cl: &Rc<ClosureVal>,
        full_call: &RVal,
        caller_env: u32,
    ) {
        if self.debugger.error_snapshot_captured || self.has_active_exiting_error_handler() {
            return;
        }
        let caller_frame_num = self
            .call_stack
            .iter()
            .rposition(|f| f.env_id == caller_env)
            .map_or(0, |pos| pos.saturating_add(1));
        let frame_srcref = full_call
            .attrs()
            .and_then(|a| a.custom.get("srcref").cloned())
            .or_else(|| cl.attrs.custom.get("srcref").cloned());
        self.call_stack.push(CallFrame {
            env_id: caller_env,
            caller_frame_num,
            func: RVal::Closure(cl.clone()),
            call_expr: full_call.clone(),
            on_exit: Vec::new(),
            s3_ctx: None,
            s4_ctx: None,
            srcref: frame_srcref,
        });
        let _ = self.on_unhandled_error(caller_env);
        let _ = self.call_stack.pop();
    }

    /// Registers a validated AOT [`NativeKernelEntry`] in `self.native_kernels`.
    ///
    /// # Arguments
    /// * `entry` - Validated native kernel descriptor.
    ///
    /// # Returns
    /// Assigned [`KernelId`].
    pub fn register_native_kernel(&mut self, entry: NativeKernelEntry) -> KernelId {
        let kid = KernelId::from_raw(u32::try_from(self.native_kernels.len()).unwrap_or(0));
        let arity = entry.arity;
        let name = entry.symbol_name.clone();
        let bound_closure_id = self
            .envs
            .get(usize::try_from(Self::GLOBAL_ENV).unwrap_or(2))
            .and_then(|env| {
                if let Some(VarSlot::Eager(RVal::Closure(cl))) = env.bindings.get(&name) {
                    Some(cl.id)
                } else {
                    None
                }
            });
        self.native_kernels.push(RegisteredNativeKernel {
            entry,
            bound_closure_id,
            shadowed: false,
        });
        self.native_kernel_by_name.insert(name, (kid, arity));
        kid
    }

    /// Attempts to execute a registered `@rook_fn_*` native machine-code kernel when all epoch,
    /// closure-identity, `!is_object()`, and [`NativeKernelSig`] guards hold.
    ///
    /// # Arguments
    /// * `kernel_id` - Registered [`KernelId`].
    /// * `args` - Evaluated positional actuals.
    ///
    /// # Returns
    /// `Some(RVal)` when executed natively, or `None` to deoptimize cleanly to bytecode/AST fallback.
    #[must_use]
    pub fn try_invoke_native_kernel(&self, kernel_id: KernelId, args: &[RVal]) -> Option<RVal> {
        let rec = self.native_kernels.get(kernel_id.index())?;
        if rec.shadowed
            || self.base_guard_epoch.raw() != rec.entry.required_base_epoch
            || self.s3_dispatch_epoch != S3DispatchEpoch::INITIAL
            || usize::from(rec.entry.arity) != args.len()
            || args.iter().any(RVal::is_object)
        {
            return None;
        }
        let _ = rec.bound_closure_id?;
        let cur_ok = self
            .envs
            .get(usize::try_from(Self::GLOBAL_ENV).unwrap_or(2))
            .and_then(|env| env.bindings.get(&rec.entry.symbol_name))
            .is_some_and(|slot| matches!(slot, VarSlot::Eager(RVal::Closure(_))));
        if !cur_ok {
            return None;
        }

        let fn_ptr = rec.entry.fn_ptr;
        let h = rec.entry.sig_hash;
        try_invoke_scalar_native_kernel(fn_ptr, h, args)
            .or_else(|| try_invoke_simd_slice_native_kernel(fn_ptr, h, args))
            .or_else(|| try_invoke_square_dgemm_native_kernel(fn_ptr, h, args))
    }
}

/// Dispatches scalar `(i32)->i32`, `(i32,i32)->i32`, `(f64)->f64`, and `(f64,f64)->f64` native kernels.
///
/// # Arguments
/// * `fn_ptr` - Validated native function pointer.
/// * `sig_hash` - [`NativeKernelSig`] signature hash.
/// * `args` - Evaluated positional arguments.
///
/// # Returns
/// `Some(RVal)` on signature and argument match, else `None`.
fn try_invoke_scalar_native_kernel(
    fn_ptr: *const (),
    sig_hash: u64,
    args: &[RVal],
) -> Option<RVal> {
    use NativeParamAbi as P;
    use NativeRetAbi as R;

    if sig_hash == NativeKernelSig::new(vec![P::I32], R::I32).sig_hash() {
        let a0 = args.first().and_then(literal_finite_i32)?;
        // SAFETY: `fn_ptr` was validated against `(i32) -> i32` `extern "C"` signature.
        let f =
            unsafe { core::mem::transmute::<*const (), unsafe extern "C" fn(i32) -> i32>(fn_ptr) };
        // SAFETY: Pure `i32` value argument satisfies C-ABI preconditions.
        let out = unsafe { f(a0) };
        return Some(RVal::scalar_int(RInteger::from_raw_abi(out)));
    }
    if sig_hash == NativeKernelSig::new(vec![P::I32, P::I32], R::I32).sig_hash() {
        let a0 = args.first().and_then(literal_finite_i32)?;
        let a1 = args.get(1).and_then(literal_finite_i32)?;
        // SAFETY: `fn_ptr` was validated against `(i32, i32) -> i32` `extern "C"` signature.
        let f = unsafe {
            core::mem::transmute::<*const (), unsafe extern "C" fn(i32, i32) -> i32>(fn_ptr)
        };
        // SAFETY: Pure `i32` value arguments satisfy C-ABI preconditions.
        let out = unsafe { f(a0, a1) };
        return Some(RVal::scalar_int(RInteger::from_raw_abi(out)));
    }
    if sig_hash == NativeKernelSig::new(vec![P::F64], R::F64).sig_hash() {
        let a0 = args.first().and_then(literal_scalar_f64)?.to_f64();
        // SAFETY: `fn_ptr` was validated against `(f64) -> f64` `extern "C"` signature.
        let f =
            unsafe { core::mem::transmute::<*const (), unsafe extern "C" fn(f64) -> f64>(fn_ptr) };
        // SAFETY: Pure `f64` value argument satisfies C-ABI preconditions.
        let out = unsafe { f(a0) };
        return Some(RVal::scalar_dbl(RDouble::from_f64(out)));
    }
    if sig_hash == NativeKernelSig::new(vec![P::F64, P::F64], R::F64).sig_hash() {
        let a0 = args.first().and_then(literal_scalar_f64)?.to_f64();
        let a1 = args.get(1).and_then(literal_scalar_f64)?.to_f64();
        // SAFETY: `fn_ptr` was validated against `(f64, f64) -> f64` `extern "C"` signature.
        let f = unsafe {
            core::mem::transmute::<*const (), unsafe extern "C" fn(f64, f64) -> f64>(fn_ptr)
        };
        // SAFETY: Pure `f64` value arguments satisfy C-ABI preconditions.
        let out = unsafe { f(a0, a1) };
        return Some(RVal::scalar_dbl(RDouble::from_f64(out)));
    }
    None
}

/// Dispatches 1-, 2-, and 3-input contiguous `f64` SIMD slice native kernels.
///
/// # Arguments
/// * `fn_ptr` - Validated native function pointer.
/// * `sig_hash` - [`NativeKernelSig`] signature hash.
/// * `args` - Evaluated positional arguments.
///
/// # Returns
/// `Some(RVal)` on signature and argument match, else `None`.
fn try_invoke_simd_slice_native_kernel(
    fn_ptr: *const (),
    sig_hash: u64,
    args: &[RVal],
) -> Option<RVal> {
    use NativeParamAbi as P;
    use NativeRetAbi as R;

    let is_slice_1 =
        sig_hash == NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut).sig_hash();
    let is_slice_2 = sig_hash
        == NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut).sig_hash();
    let is_slice_3 = sig_hash
        == NativeKernelSig::new(
            vec![P::F64SliceRef, P::F64SliceRef, P::F64SliceRef],
            R::F64SliceMut,
        )
        .sig_hash();
    if !(is_slice_1 || is_slice_2 || is_slice_3) {
        return None;
    }

    let mut slices = Vec::with_capacity(args.len());
    for arg in args {
        let RVal::Atomic(vb) = arg else { return None };
        let AtomicStorage::Double(ds) = &vb.storage else {
            return None;
        };
        if !vb.attrs.is_completely_empty() || !vb.all_finite_or_no_na || ds.is_empty() {
            return None;
        }
        slices.push(ds.as_slice());
    }
    let n = slices.first().map_or(0, |s| s.len());
    if slices.iter().any(|s| s.len() != n) {
        return None;
    }
    let ptrs: Vec<*mut u8> = slices
        .iter()
        .map(|s| alloc_f64_kernel_buf_from_rdouble(s, true))
        .collect();
    let p0 = ptrs.first().copied().unwrap_or(core::ptr::null_mut());
    let p1 = ptrs.get(1).copied().unwrap_or(core::ptr::null_mut());
    let p2 = ptrs.get(2).copied().unwrap_or(core::ptr::null_mut());
    let ret_ptr = if is_slice_1 {
        // SAFETY: `fn_ptr` matched `(ptr) -> ptr` SIMD kernel signature.
        let f = unsafe {
            core::mem::transmute::<*const (), unsafe extern "C" fn(*mut u8) -> *mut u8>(fn_ptr)
        };
        // SAFETY: `p0` is a tracked 8-byte-aligned buffer of length `n`.
        unsafe { f(p0) }
    } else if is_slice_2 {
        // SAFETY: `fn_ptr` matched `(ptr, ptr) -> ptr` SIMD kernel signature.
        let f = unsafe {
            core::mem::transmute::<*const (), unsafe extern "C" fn(*mut u8, *mut u8) -> *mut u8>(
                fn_ptr,
            )
        };
        // SAFETY: `p0`, `p1` are tracked 8-byte-aligned buffers of length `n`.
        unsafe { f(p0, p1) }
    } else {
        // SAFETY: `fn_ptr` matched `(ptr, ptr, ptr) -> ptr` SIMD kernel signature.
        let f = unsafe {
            core::mem::transmute::<
                *const (),
                unsafe extern "C" fn(*mut u8, *mut u8, *mut u8) -> *mut u8,
            >(fn_ptr)
        };
        // SAFETY: `p0`, `p1`, `p2` are tracked 8-byte-aligned buffers of length `n`.
        unsafe { f(p0, p1, p2) }
    };
    let out_opt = take_f64_kernel_buf_to_rdouble(ret_ptr);
    for p in ptrs {
        if p != ret_ptr {
            rook_rt_release(p);
        }
    }
    let (out_vec, out_no_na) = out_opt?;
    Some(RVal::dbl_vec_with_no_na(out_vec, out_no_na))
}

/// Dispatches square `f64` matrix multiplication `(SexpVal, SexpVal) -> F64SliceMut` native kernels.
///
/// # Arguments
/// * `fn_ptr` - Validated native function pointer.
/// * `sig_hash` - [`NativeKernelSig`] signature hash.
/// * `args` - Evaluated positional arguments.
///
/// # Returns
/// `Some(RVal)` on signature and square-matrix match, else `None`.
fn try_invoke_square_dgemm_native_kernel(
    fn_ptr: *const (),
    sig_hash: u64,
    args: &[RVal],
) -> Option<RVal> {
    use NativeParamAbi as P;
    use NativeRetAbi as R;

    if sig_hash != NativeKernelSig::new(vec![P::SexpVal, P::SexpVal], R::F64SliceMut).sig_hash() {
        return None;
    }
    let [RVal::Atomic(la), RVal::Atomic(ra)] = args else {
        return None;
    };
    let (AtomicStorage::Double(lds), AtomicStorage::Double(rds)) = (&la.storage, &ra.storage)
    else {
        return None;
    };
    let (Some([nr0, nc0]), Some([nr1, nc1])) = (la.attrs.dim.as_deref(), ra.attrs.dim.as_deref())
    else {
        return None;
    };
    if !la.all_finite_or_no_na
        || !ra.all_finite_or_no_na
        || *nr0 == 0
        || nr0 != nc0
        || nr1 != nc1
        || nr0 != nr1
        || la.attrs.dimnames.is_some()
        || ra.attrs.dimnames.is_some()
        || !la.attrs.custom.is_empty()
        || !ra.attrs.custom.is_empty()
    {
        return None;
    }
    let p0 = alloc_f64_kernel_buf_from_rdouble(lds, true);
    let p1 = alloc_f64_kernel_buf_from_rdouble(rds, true);
    // SAFETY: `fn_ptr` matched `(ptr, ptr) -> ptr` square DGEMM kernel signature.
    let f = unsafe {
        core::mem::transmute::<*const (), unsafe extern "C" fn(*mut u8, *mut u8) -> *mut u8>(fn_ptr)
    };
    // SAFETY: `p0`, `p1` are tracked 8-byte-aligned square `f64` matrix buffers.
    let ret_ptr = unsafe { f(p0, p1) };
    let out_opt = take_f64_kernel_buf_to_rdouble(ret_ptr);
    if p0 != ret_ptr {
        rook_rt_release(p0);
    }
    if p1 != ret_ptr {
        rook_rt_release(p1);
    }
    let (out_vec, out_no_na) = out_opt?;
    let attrs = RAttrs {
        dim: Some(vec![*nr0, *nc0]),
        ..RAttrs::default()
    };
    Some(RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(out_vec),
        attrs,
        out_no_na,
    ))))
}
