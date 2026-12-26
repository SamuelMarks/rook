// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit tests for `.RookCall` foreign C-ABI evaluation (`ffi_eval.rs`) and
//! square 2-D `DGEMM` `(SexpVal, SexpVal) -> F64SliceMut` native-kernel fast paths (`vm.rs`).

use rook_core::{EnvId, FileId, InternedStr, RDouble, RInteger, RLogical, RRaw};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::{AtomicStorage, RAttrs, RVal, VecBox};
use rook_rt::abi::{
    NativeKernelEntry, NativeKernelFn, NativeKernelSig, NativeParamAbi, NativeRetAbi,
    rook_rt_matmul_blas,
};
use rook_rt::{
    CompactSeqDesc, ForeignCallable, KernelId, RefCountWord, RookFfiContext, SeqId, Sexp, SexpTag,
    VecData, VecFlags, VecId, rook_ffi_alloc_dbl, rook_ffi_dbl_ptr, rook_ffi_int_ptr, rook_ffi_len,
    rook_ffi_set_error,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Allocates a `double` output vector and writes `src[k] + 1.0` for `c_poly_kernel` mode `13`.
///
/// # Arguments
/// * `ctx_ref` - Mutable [`RookFfiContext`].
/// * `arg_ptr` - Argument array with at least two [`Sexp`] entries.
///
/// # Returns
/// Newly allocated `double` vector [`Sexp`].
///
/// # Safety
/// Caller guarantees `arg_ptr` has at least two readable [`Sexp`] slots.
unsafe fn exec_c_poly_vec_add_one(ctx_ref: &mut RookFfiContext, arg_ptr: *const Sexp) -> Sexp {
    let mut dst: *mut f64 = core::ptr::null_mut();
    // SAFETY: Caller verified `arg_count >= 2`.
    let vec_in = unsafe { *arg_ptr.add(1) };
    // SAFETY: `ctx_ref` is valid.
    let n = unsafe { rook_ffi_len(core::ptr::from_ref(ctx_ref), vec_in) };
    // SAFETY: `ctx_ref` is valid.
    let src = unsafe { rook_ffi_dbl_ptr(core::ptr::from_mut(ctx_ref), vec_in) };
    // SAFETY: `ctx_ref` is valid.
    let out = unsafe { rook_ffi_alloc_dbl(core::ptr::from_mut(ctx_ref), n, &raw mut dst) };
    let nu = usize::try_from(n).unwrap_or(0);
    for k in 0..nu {
        // SAFETY: `src` and `dst` each span `nu` elements.
        unsafe { *dst.add(k) = *src.add(k) + 1.0 };
    }
    out
}

/// Foreign C-ABI test kernel returning a selector-chosen [`Sexp`] across every runtime domain.
///
/// # Arguments
/// * `ctx` - Mutable [`RookFfiContext`].
/// * `arg_count` - Argument count.
/// * `arg_ptr` - Argument slice pointer.
///
/// # Returns
/// Selected [`Sexp`].
///
/// # Safety
/// Test harness supplies valid `ctx` and `arg_ptr`.
unsafe extern "C" fn c_poly_kernel(
    ctx: *mut RookFfiContext,
    arg_count: usize,
    arg_ptr: *const Sexp,
) -> Sexp {
    if arg_count == 0 || arg_ptr.is_null() {
        return Sexp::NULL;
    }
    // SAFETY: `ctx` and `arg_ptr` are valid.
    let first = unsafe { *arg_ptr };
    // SAFETY: `ctx` is valid.
    let mode_ptr = unsafe { rook_ffi_int_ptr(ctx, first) };
    // SAFETY: `mode_ptr` points to at least 1 `i32` when non-null.
    let mode = if mode_ptr.is_null() {
        0
    } else {
        unsafe { *mode_ptr }
    };
    // SAFETY: `ctx` is valid.
    let ctx_ref = unsafe { &mut *ctx };
    match mode {
        0 => Sexp::NULL,
        1 => Sexp::logical(RLogical::True),
        2 => Sexp::int(RInteger::from_raw_abi(42)),
        3 => Sexp::double(RDouble::from_f64(2.5)),
        4 => Sexp::raw_byte(RRaw::new(7)),
        5 => Sexp::str_scalar(InternedStr::Na),
        6 => ctx_ref.interner.intern("ok").map_or(Sexp::NULL, |sym| {
            Sexp::str_scalar(InternedStr::Present(sym))
        }),
        7 => {
            ctx_ref
                .heap
                .alloc_seq(CompactSeqDesc {
                    start: 1,
                    step: 1,
                    len: 3,
                    refcount: RefCountWord::UNIQUE,
                })
                .1
        }
        8 => Sexp::compact_seq(SeqId::from_raw(999).unwrap_or(SeqId::MIN)),
        9 => Sexp::vector(
            VecId::from_raw(999).unwrap_or(VecId::MIN),
            VecFlags::new(true, false),
        ),
        10 => Sexp::environment(EnvId::MIN),
        11 => Sexp {
            tag: SexpTag::Vector,
            flags: VecFlags::new(false, false),
            aux: 0,
            hi: 0,
            lo: 0,
        },
        12 => {
            if arg_count >= 2 {
                // SAFETY: `arg_count >= 2`.
                unsafe { *arg_ptr.add(1) }
            } else {
                Sexp::NULL
            }
        }
        // SAFETY: `arg_ptr` is valid when `arg_count >= 2`.
        13 if arg_count >= 2 => unsafe { exec_c_poly_vec_add_one(ctx_ref, arg_ptr) },
        14 => {
            ctx_ref
                .heap
                .alloc_vec(VecData::List(vec![Sexp::environment(EnvId::MIN)]))
                .1
        }
        _ => {
            // SAFETY: `ctx_ref` is valid.
            unsafe { rook_ffi_set_error(core::ptr::from_mut(ctx_ref), b"c boom".as_ptr(), 6) };
            Sexp::NULL
        }
    }
}

/// Exercises `RSession::register_foreign_callable` and `.RookCall` across every input/output
/// marshaling branch and error condition in `ffi_eval.rs`.
///
/// # Returns
/// `Ok(())` when all `.RookCall` marshaling and error checks pass.
///
/// # Errors
/// Propagates unexpected `.RookCall` evaluation errors.
#[test]
fn rook_call_foreign_bridge_covers_all_marshaling_and_error_branches() -> RookResult<()> {
    let mut s = RSession::default();
    s.register_foreign_callable(ForeignCallable::new("poly", None, c_poly_kernel));
    s.register_foreign_callable(ForeignCallable::new("fixed1", Some(1), c_poly_kernel));

    let ok_script = r#"
        print(is.null(.RookCall("poly")))
        print(is.null(.RookCall("poly", 0L)))
        print(.RookCall("poly", 1L) == TRUE)
        print(.RookCall("poly", 2L) == 42L)
        print(.RookCall("poly", 3L) == 2.5)
        print(typeof(.RookCall("poly", 4L)) == "raw")
        print(is.na(.RookCall("poly", 5L)))
        print(.RookCall("poly", 6L) == "ok")
        print(sum(.RookCall("poly", 7L)) == 6L)
        print(.RookCall("poly", 12L, c(TRUE, FALSE))[1L])
        print(.RookCall("poly", 12L, c(1L, 2L))[2L] == 2L)
        print(.RookCall("poly", 12L, as.numeric(1L:3L))[3L] == 3.0)
        print(Mod(.RookCall("poly", 12L, complex(real = 3.0, imaginary = 4.0))) == 5.0)
        print(typeof(.RookCall("poly", 12L, raw(2L))) == "raw")
        ch <- .RookCall("poly", 12L, c("hi", NA_character_))
        print(ch[1L] == "hi" && is.na(ch[2L]))
        lst <- .RookCall("poly", 12L, list(1L:3L, NULL))
        print(length(lst) == 2L)
        f_wrap <- function(v) .RookCall("poly", 13L, v)
        print(sum(f_wrap(c(10.0, 20.0))) == 32.0)
        print(is.null(.RookCall("fixed1", 0L)))
    "#;
    let _ = s.eval_source(FileId::MIN, ok_script)?;
    let out = s.take_stdout();
    ensure(!out.contains("FALSE"), "all .RookCall checks TRUE")?;

    for bad_call in [
        ".RookCall()\n",
        ".RookCall(function(x) x)\n",
        ".RookCall(c('a', 'b'))\n",
        ".RookCall(NA_character_)\n",
        ".RookCall('missing_fn')\n",
        ".RookCall('fixed1', 1L, 2L)\n",
        ".RookCall('poly', 12L, function(x) x)\n",
        ".RookCall('poly', 12L, list(function(x) x))\n",
        ".RookCall('poly', 12L, as.numeric(1L:100000000L))\n",
        ".RookCall('poly', 8L)\n",
        ".RookCall('poly', 9L)\n",
        ".RookCall('poly', 10L)\n",
        ".RookCall('poly', 11L)\n",
        ".RookCall('poly', 12L, list(.RookCall))\n",
        ".RookCall('poly', 14L)\n",
        ".RookCall('poly', 99L)\n",
    ] {
        ensure(
            s.eval_source(FileId::MIN, bad_call).is_err(),
            "expected .RookCall error branch",
        )?;
    }
    Ok(())
}

/// Mock `(SexpVal, SexpVal) -> F64SliceMut` native kernel returning `p0`.
///
/// # Arguments
/// * `p0` - First matrix buffer pointer.
/// * `_p1` - Second matrix buffer pointer.
///
/// # Returns
/// `p0` unchanged.
const extern "C" fn mock_dgemm_ret_p0(p0: *mut u8, _p1: *mut u8) -> *mut u8 {
    p0
}

/// Mock `(SexpVal, SexpVal) -> F64SliceMut` native kernel returning `p1`.
///
/// # Arguments
/// * `_p0` - First matrix buffer pointer.
/// * `p1` - Second matrix buffer pointer.
///
/// # Returns
/// `p1` unchanged.
const extern "C" fn mock_dgemm_ret_p1(_p0: *mut u8, p1: *mut u8) -> *mut u8 {
    p1
}

/// Mock `(SexpVal, SexpVal) -> F64SliceMut` native kernel returning `null_mut()` for fallback.
///
/// # Arguments
/// * `_p0` - First matrix buffer pointer.
/// * `_p1` - Second matrix buffer pointer.
///
/// # Returns
/// `null_mut()`.
const extern "C" fn mock_dgemm_ret_null(_p0: *mut u8, _p1: *mut u8) -> *mut u8 {
    core::ptr::null_mut()
}

/// Registers the four `DGEMM` test kernels (`mm_blas`, `mm_p0`, `mm_p1`, `mm_null`) on `s`.
///
/// # Arguments
/// * `s` - Target [`RSession`].
/// * `sig_hash` - Signature hash for `(SexpVal, SexpVal) -> F64SliceMut`.
///
/// # Returns
/// Tuple of `(k_blas, k_first, k_second, k_null)` kernel IDs.
///
/// # Errors
/// Propagates closure-binding evaluation errors.
fn register_mock_dgemm_kernels(
    s: &mut RSession,
    sig_hash: u64,
) -> RookResult<(KernelId, KernelId, KernelId, KernelId)> {
    let k_blas = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_blas".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(rook_rt_matmul_blas).raw_ptr(),
        arity: 2,
        sig_hash,
        required_base_epoch: 0,
    });
    let k_first = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_p0".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(mock_dgemm_ret_p0).raw_ptr(),
        arity: 2,
        sig_hash,
        required_base_epoch: 0,
    });
    let k_second = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_p1".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(mock_dgemm_ret_p1).raw_ptr(),
        arity: 2,
        sig_hash,
        required_base_epoch: 0,
    });
    let k_null = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_null".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(mock_dgemm_ret_null).raw_ptr(),
        arity: 2,
        sig_hash,
        required_base_epoch: 0,
    });
    let _ = s.eval_source(
        FileId::MIN,
        r"
        mm_blas <- function(a, b) a %*% b
        mm_p0 <- function(a, b) a %*% b
        mm_p1 <- function(a, b) a %*% b
        mm_null <- function(a, b) a %*% b
        ",
    )?;
    Ok((k_blas, k_first, k_second, k_null))
}

/// Builds a double matrix [`RVal`] fixture with configurable `dim`, `no_na`, and attributes.
///
/// # Arguments
/// * `vals` - Backing [`RDouble`] elements.
/// * `dim` - Optional dimension vector.
/// * `no_na` - Whether `all_finite_or_no_na` is set.
/// * `attrs_extra` - `1` for `dimnames`, `2` for custom `"tag"` attribute, `0` for plain.
///
/// # Returns
/// Constructed [`RVal::Atomic`] matrix/vector value.
fn make_dgemm_test_matrix(
    vals: Vec<RDouble>,
    dim: Option<Vec<usize>>,
    no_na: bool,
    attrs_extra: u8,
) -> RVal {
    let mut custom = BTreeMap::new();
    if attrs_extra == 2 {
        custom.insert("tag".to_owned(), RVal::Null);
    }
    let dimnames = if attrs_extra == 1 {
        Some(vec![None, None])
    } else {
        None
    };
    RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(vals),
        RAttrs {
            names: None,
            dim,
            dimnames,
            class: None,
            custom,
        },
        no_na,
    )))
}

/// Verifies that every non-qualifying `DGEMM` operand pair returns `None` for dynamic fallback.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `k_blas` - Registered `DGEMM` [`KernelId`].
/// * `sq2` - Valid 2x2 unattributed no-`NA` double matrix.
/// * `d4` - Backing 4-element [`RDouble`] vector.
///
/// # Returns
/// `Ok(())` when every rejected matrix/non-matrix pair returns `None`.
///
/// # Errors
/// Propagates assertion failures.
fn verify_dgemm_nonqualifying_pairs(
    s: &RSession,
    k_blas: KernelId,
    sq2: &RVal,
    d4: Vec<RDouble>,
) -> RookResult<()> {
    let int_v = RVal::int_vec(vec![RInteger::ONE; 4]);
    let no_dim = make_dgemm_test_matrix(d4.clone(), None, true, 0);
    let na_mat = make_dgemm_test_matrix(d4.clone(), Some(vec![2, 2]), false, 0);
    let zero_mat = make_dgemm_test_matrix(Vec::new(), Some(vec![0, 0]), true, 0);
    let rect_mat = make_dgemm_test_matrix(vec![RDouble::ONE; 6], Some(vec![2, 3]), true, 0);
    let sq3 = make_dgemm_test_matrix(vec![RDouble::ONE; 9], Some(vec![3, 3]), true, 0);
    let dn_mat = make_dgemm_test_matrix(d4.clone(), Some(vec![2, 2]), true, 1);
    let cust_mat = make_dgemm_test_matrix(d4, Some(vec![2, 2]), true, 2);

    for pair in [
        [RVal::Null, sq2.clone()],
        [sq2.clone(), RVal::Null],
        [int_v.clone(), sq2.clone()],
        [sq2.clone(), int_v],
        [no_dim.clone(), sq2.clone()],
        [sq2.clone(), no_dim],
        [na_mat.clone(), sq2.clone()],
        [sq2.clone(), na_mat],
        [zero_mat, sq2.clone()],
        [rect_mat.clone(), sq2.clone()],
        [sq2.clone(), rect_mat],
        [sq2.clone(), sq3],
        [dn_mat.clone(), sq2.clone()],
        [sq2.clone(), dn_mat],
        [cust_mat.clone(), sq2.clone()],
        [sq2.clone(), cust_mat],
    ] {
        ensure(
            s.vm.try_invoke_native_kernel(k_blas, &pair).is_none(),
            "non-qualifying DGEMM argument pair falls back to None",
        )?;
    }
    Ok(())
}

/// Verifies `Vm::try_invoke_native_kernel` square 2-D `DGEMM` `(SexpVal, SexpVal) -> F64SliceMut`
/// fast path and every guard/fallback branch in `vm.rs`.
///
/// # Returns
/// `Ok(())` when all `DGEMM` native-kernel fast paths and guards pass.
///
/// # Errors
/// Propagates kernel registration or assertion errors.
#[test]
fn dgemm_sexp_native_kernel_fast_path_and_all_guards_are_covered() -> RookResult<()> {
    let sig = NativeKernelSig::new(
        vec![NativeParamAbi::SexpVal, NativeParamAbi::SexpVal],
        NativeRetAbi::F64SliceMut,
    );
    let mut s = RSession::default();
    let (k_blas, k_first, k_second, k_null) = register_mock_dgemm_kernels(&mut s, sig.sig_hash())?;

    let d4 = vec![
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
        RDouble::from_f64(4.0),
    ];
    let sq2 = make_dgemm_test_matrix(d4.clone(), Some(vec![2, 2]), true, 0);

    ensure(
        s.vm.try_invoke_native_kernel(k_blas, &[sq2.clone(), sq2.clone()])
            .is_some()
            && s.vm
                .try_invoke_native_kernel(k_first, &[sq2.clone(), sq2.clone()])
                .is_some()
            && s.vm
                .try_invoke_native_kernel(k_second, &[sq2.clone(), sq2.clone()])
                .is_some()
            && s.vm
                .try_invoke_native_kernel(k_null, &[sq2.clone(), sq2.clone()])
                .is_none(),
        "DGEMM square 2x2, p0/p1 alias returns, and null fallback",
    )?;
    verify_dgemm_nonqualifying_pairs(&s, k_blas, &sq2, d4)?;

    let bad_sig = NativeKernelSig::new(
        vec![NativeParamAbi::I32, NativeParamAbi::I32],
        NativeRetAbi::F64,
    );
    let k_unknown = s.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "mm_bad_sig".to_owned(),
        fn_ptr: NativeKernelFn::Slice2(mock_dgemm_ret_null).raw_ptr(),
        arity: 2,
        sig_hash: bad_sig.sig_hash(),
        required_base_epoch: 0,
    });
    let _ = s.eval_source(FileId::MIN, "mm_bad_sig <- function(a, b) a + b\n")?;
    ensure(
        s.vm.try_invoke_native_kernel(k_unknown, &[RVal::Null, RVal::Null])
            .is_none(),
        "unrecognized 2-arg signature returns None",
    )
}
