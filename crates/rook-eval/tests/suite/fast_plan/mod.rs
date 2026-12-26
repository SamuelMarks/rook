// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated `rook-eval::fast_plan`, `rook-eval::fast_scalar`, in-place vector arithmetic,
//! S3/S4 polymorphic inline cache (PIC), SROA, Mandelbrot SIMD, and native-kernel test suite.

/// Zero-promise eager actual binding, `SelfCall` / `TailSelfCall`, and `UnboxedI32SelfProgram` tests.
mod eager_self_call;
/// `BaseGuardEpoch` deoptimization, in-place vector/FMA/ternary arithmetic, and scalar/gather subset tests.
mod epoch_inplace_arith;
/// Targeted 100% branch and region coverage tests for `rook-eval-fast` (`bundle`, `fast_plan`, `fast_scalar`).
mod interp_edge_coverage;
/// Mandelbrot SIMD recurrence, `CountLeF64`, and native-kernel (`CallNativeKernel`) dispatch tests.
mod mandelbrot_native;
/// `FastRegOp` domain newtypes, opcode tables, purity scanner, and fast-plan loop/S3 execution tests.
mod opcodes_eligibility;
/// `S3DispatchEpoch`, `S4DispatchEpoch`, `ClassSignatureId`, and 4-way `S3CallSitePic` cache tests.
mod s3_pic_cache;
/// Phase 5 unboxed `f64`/`i32` registers, `SmallF64Slot` SROA, slot classification, and frame sync tests.
mod unboxed_sroa;
/// Lexical upvalues, lazy epoch recompilation, `CallGeneric` PIC loops, and `Map`/`Reduce`/`Filter` tests.
mod upvalues_generic;

use rook_core::FileId;
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::{FormalSpec, RVal};
use rook_rt::{NativeKernelEntry, NativeKernelSig};

/// Extracts `(params, body)` from a parsed single-statement function literal `function(...) <body>`.
///
/// # Arguments
/// * `src` - R function expression text.
///
/// # Returns
/// `(params, body)` extracted from the evaluated closure literal.
///
/// # Errors
/// Propagates parse/evaluation errors or non-closure values.
pub(super) fn lower_fn_parts(src: &str) -> RookResult<(Vec<FormalSpec>, RVal)> {
    let mut s = RSession::default();
    let out = s.eval_source(FileId::MIN, src)?;
    let RVal::Closure(cl) = out.value else {
        return Err(rook_eval::value::rt_err("expected closure"));
    };
    Ok((cl.params.clone(), cl.body.clone()))
}

/// Clones `val` twice so `Rc::strong_count >= 2` for shared-ownership COW tests.
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Pair of cloned [`RVal`] handles sharing ownership.
pub(super) fn shared_rval_pair(val: &RVal) -> (RVal, RVal) {
    (val.clone(), val.clone())
}

/// Evaluates every snippet in `cases` in its own fresh [`RSession`] and asserts `Err(_)`.
///
/// # Arguments
/// * `cases` - Slice of R expressions expected to fail.
///
/// # Returns
/// `Ok(())` when every snippet fails cleanly.
///
/// # Errors
/// Returns an error naming the first snippet that unexpectedly succeeded.
pub(super) fn assert_fresh_eval_errs(cases: &[&str]) -> RookResult<()> {
    for &code in cases {
        let mut es = RSession::default();
        ensure(es.eval_source(FileId::MIN, code).is_err(), code)?;
    }
    Ok(())
}

/// Evaluates every snippet in `cases` inside `s` and asserts `Err(_)`.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `cases` - Slice of R expressions expected to fail.
///
/// # Returns
/// `Ok(())` when every snippet fails cleanly.
///
/// # Errors
/// Returns an error naming the first snippet that unexpectedly succeeded.
pub(super) fn assert_in_session_errs(s: &mut RSession, cases: &[&str]) -> RookResult<()> {
    for &code in cases {
        ensure(s.eval_source(FileId::MIN, code).is_err(), code)?;
    }
    Ok(())
}

/// Builds a [`NativeKernelEntry`] with `required_base_epoch = 0` for native dispatch tests.
///
/// # Arguments
/// * `name` - R symbol name in `.GlobalEnv`.
/// * `fptr` - Raw C entrypoint function pointer.
/// * `arity` - Positional parameter count.
/// * `sig` - Strongly-typed [`NativeKernelSig`].
///
/// # Returns
/// Configured [`NativeKernelEntry`].
pub(super) fn mk_native_kernel_entry(
    name: &str,
    fptr: *const (),
    arity: u16,
    sig: &NativeKernelSig,
) -> NativeKernelEntry {
    NativeKernelEntry {
        symbol_name: name.to_owned(),
        fn_ptr: fptr,
        arity,
        sig_hash: sig.sig_hash(),
        required_base_epoch: 0,
    }
}

/// Native `(i32) -> i32` test kernel (`x + 10`).
///
/// # Arguments
/// * `x` - Input `i32`.
///
/// # Returns
/// `x + 10`.
pub(super) const extern "C" fn nk_i32_1(x: i32) -> i32 {
    x.saturating_add(10)
}

/// Native `(i32, i32) -> i32` test kernel (`x + y`).
///
/// # Arguments
/// * `x` - First `i32`.
/// * `y` - Second `i32`.
///
/// # Returns
/// `x + y`.
pub(super) const extern "C" fn nk_i32_2(x: i32, y: i32) -> i32 {
    x.saturating_add(y)
}

/// Native `(f64) -> f64` test kernel (`x * 2.0`).
///
/// # Arguments
/// * `x` - Input `f64`.
///
/// # Returns
/// `x * 2.0`.
pub(super) const extern "C" fn nk_f64_1(x: f64) -> f64 {
    x * 2.0
}

/// Native `(f64, f64) -> f64` test kernel (`x - y`).
///
/// # Arguments
/// * `x` - First `f64`.
/// * `y` - Second `f64`.
///
/// # Returns
/// `x - y`.
pub(super) const extern "C" fn nk_f64_2(x: f64, y: f64) -> f64 {
    x - y
}

/// Native 1-slice `(ptr) -> ptr` test kernel returning `p0` directly (`p == ret_ptr` branch).
///
/// # Arguments
/// * `p0` - Input tracked buffer pointer.
///
/// # Returns
/// `p0`.
pub(super) const extern "C" fn nk_slice_1(p0: *mut u8) -> *mut u8 {
    p0
}

/// Native 2-slice `(ptr, ptr) -> ptr` test kernel allocating a fresh output buffer.
///
/// # Arguments
/// * `p0` - First buffer pointer.
/// * `_p1` - Second buffer pointer.
///
/// # Returns
/// Newly allocated buffer pointer.
pub(super) extern "C" fn nk_slice_2(p0: *mut u8, _p1: *mut u8) -> *mut u8 {
    let n = rook_rt::abi::rook_rt_buf_len(p0);
    rook_rt::abi::rook_rt_alloc_vec(n, 5, true)
}

/// Native 3-slice `(ptr, ptr, ptr) -> ptr` test kernel allocating a fresh output buffer.
///
/// # Arguments
/// * `p0` - First buffer pointer.
/// * `_p1` - Second buffer pointer.
/// * `_p2` - Third buffer pointer.
///
/// # Returns
/// Newly allocated buffer pointer.
pub(super) extern "C" fn nk_slice_3(p0: *mut u8, _p1: *mut u8, _p2: *mut u8) -> *mut u8 {
    let n = rook_rt::abi::rook_rt_buf_len(p0);
    rook_rt::abi::rook_rt_alloc_vec(n, 5, true)
}

/// Native 1-slice `(ptr) -> ptr` test kernel returning null to exercise `None` deopt cleanup.
///
/// # Arguments
/// * `_p0` - Input buffer pointer.
///
/// # Returns
/// Null pointer.
pub(super) const extern "C" fn nk_slice_null(_p0: *mut u8) -> *mut u8 {
    core::ptr::null_mut()
}
