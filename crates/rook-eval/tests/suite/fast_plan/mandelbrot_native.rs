// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 2 Mandelbrot SIMD recurrence (`eval_mandelbrot_recurrence_in_place`), `CountLeF64`,
//! `ElementalKernelOp`, and native-kernel (`Vm::try_invoke_native_kernel` / `CallNativeKernel`) tests.

use super::{
    mk_native_kernel_entry, nk_f64_1, nk_f64_2, nk_i32_1, nk_i32_2, nk_slice_1, nk_slice_2,
    nk_slice_3, nk_slice_null,
};
use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::arith::{
    count_u64_to_rval, eval_count_le_f64_fast, eval_mandelbrot_recurrence_in_place,
};
use rook_eval::value::{AtomicStorage, RAttrs, RVal, VecBox};
use rook_rt::{
    KernelId, NativeKernelEntry, NativeKernelFn, NativeKernelSig, NativeParamAbi as P,
    NativeRetAbi as R,
};
use std::rc::Rc;

/// Verifies `eval_mandelbrot_recurrence_in_place` in-place 5-lane SIMD, COW, `NA`, and rejection arms.
///
/// # Arguments
/// * `attr_d` - Classed double vector fixture used for attribute-rejection checks.
///
/// # Returns
/// `Ok(())` when all Mandelbrot SIMD, COW, `NA`, and rejection arms pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_mandelbrot_recurrence_unit_branches(attr_d: &mut RVal) -> RookResult<()> {
    let cr5 = RVal::dbl_vec_no_na(vec![
        RDouble::from_f64(-0.5),
        RDouble::from_f64(0.0),
        RDouble::from_f64(0.25),
        RDouble::from_f64(-1.0),
        RDouble::from_f64(0.1),
    ]);
    let ci5 = RVal::dbl_vec_no_na(vec![
        RDouble::ZERO,
        RDouble::from_f64(0.5),
        RDouble::from_f64(-0.25),
        RDouble::ZERO,
        RDouble::from_f64(0.2),
    ]);
    let mut zr5 = RVal::dbl_vec_no_na(vec![RDouble::ZERO; 5]);
    let mut zi5 = RVal::dbl_vec_no_na(vec![RDouble::ZERO; 5]);
    let mut cow = 0_u64;
    ensure(
        eval_mandelbrot_recurrence_in_place(
            3,
            (&mut zr5, &mut zi5),
            (&cr5, &ci5),
            2.0_f64.to_bits(),
            &mut cow,
        ) && cow == 0,
        "5-lane no_na Mandelbrot recurrence runs in place with 0 COW copies",
    )?;
    let real5_alias = zr5.clone();
    let imag5_alias = zi5.clone();
    let mut real_na5 = RVal::dbl_vec(vec![RDouble::NA; 5]);
    let mut imag_na5 = RVal::dbl_vec(vec![RDouble::ZERO; 5]);
    ensure(
        eval_mandelbrot_recurrence_in_place(
            2,
            (&mut zr5, &mut zi5),
            (&cr5, &ci5),
            2.0_f64.to_bits(),
            &mut cow,
        ) && cow == 2
            && eval_mandelbrot_recurrence_in_place(
                2,
                (&mut real_na5, &mut imag_na5),
                (&cr5, &ci5),
                2.0_f64.to_bits(),
                &mut cow,
            ),
        "shared COW and NA Mandelbrot paths succeed",
    )?;
    drop((real5_alias, imag5_alias));
    verify_mandelbrot_rejections_and_partial_na(&mut zr5, &mut zi5, &cr5, &ci5, attr_d)
}

/// Verifies `eval_mandelbrot_recurrence_in_place` non-conforming rejections and `zi`/`ci` `!no_na` arms.
///
/// # Arguments
/// * `zr5` - Valid 5-lane real state vector.
/// * `zi5` - Valid 5-lane imaginary state vector.
/// * `cr5` - Valid 5-lane real constant vector.
/// * `ci5` - Valid 5-lane imaginary constant vector.
/// * `attr_d` - Attributed double vector rejected by in-place guards.
///
/// # Returns
/// `Ok(())` when all rejection and partial-`NA` branches pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_mandelbrot_rejections_and_partial_na(
    zr5: &mut RVal,
    zi5: &mut RVal,
    cr5: &RVal,
    ci5: &RVal,
    attr_d: &mut RVal,
) -> RookResult<()> {
    let mut cow = 0_u64;
    let mut null_v = RVal::Null;
    let mut int_v = RVal::scalar_int(RInteger::ONE);
    let mut short_v = RVal::dbl_vec_no_na(vec![RDouble::ZERO; 2]);
    let bad = [
        eval_mandelbrot_recurrence_in_place(1, (zr5, zi5), (&RVal::Null, ci5), 0, &mut cow),
        eval_mandelbrot_recurrence_in_place(1, (&mut null_v, zi5), (cr5, ci5), 0, &mut cow),
        eval_mandelbrot_recurrence_in_place(0, (zr5, zi5), (cr5, ci5), 0, &mut cow),
        eval_mandelbrot_recurrence_in_place(1, (zr5, zi5), (cr5, &short_v), 0, &mut cow),
        eval_mandelbrot_recurrence_in_place(1, (attr_d, zi5), (cr5, ci5), 0, &mut cow),
        eval_mandelbrot_recurrence_in_place(1, (zr5, attr_d), (cr5, ci5), 0, &mut cow),
        eval_mandelbrot_recurrence_in_place(1, (&mut int_v, zi5), (cr5, ci5), 0, &mut cow),
        eval_mandelbrot_recurrence_in_place(1, (&mut short_v, zi5), (cr5, ci5), 0, &mut cow),
        eval_mandelbrot_recurrence_in_place(1, (zr5, &mut short_v), (cr5, ci5), 0, &mut cow),
    ];
    ensure(
        bad.into_iter().all(|ok| !ok),
        "eval_mandelbrot_recurrence_in_place rejects non-conforming inputs cleanly",
    )?;

    let dbl2_no_na = RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]);
    let dbl2_with_na = RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA]);
    let mut real_no_na = dbl2_no_na.clone();
    let mut imag_with_na = dbl2_with_na.clone();
    let mut real_fin2 = dbl2_no_na.clone();
    let mut imag_fin2 = dbl2_no_na.clone();
    ensure(
        eval_mandelbrot_recurrence_in_place(
            1,
            (&mut real_no_na, &mut imag_with_na),
            (&dbl2_no_na, &dbl2_no_na),
            2.0_f64.to_bits(),
            &mut cow,
        ) && eval_mandelbrot_recurrence_in_place(
            1,
            (&mut real_fin2, &mut imag_fin2),
            (&dbl2_no_na, &dbl2_with_na),
            2.0_f64.to_bits(),
            &mut cow,
        ),
        "mandelbrot zi !no_na and ci !no_na branches",
    )
}

/// Verifies `eval_mandelbrot_recurrence_in_place`, `eval_count_le_f64_fast`, and `count_u64_to_rval`.
///
/// # Returns
/// `Ok(())` when all Mandelbrot SIMD, COW/NA, and `CountLeF64` unit branches pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn mandelbrot_recurrence_and_count_le_f64_unit_helpers_cover_all_branches() -> RookResult<()> {
    let mut attr_d = RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(vec![RDouble::ONE; 5]),
        RAttrs {
            class: Some(vec!["m".to_owned()]),
            ..RAttrs::default()
        },
        true,
    )));
    verify_mandelbrot_recurrence_unit_branches(&mut attr_d)?;
    let int_v = RVal::scalar_int(RInteger::ONE);
    let v2 = RVal::dbl_vec_no_na(vec![RDouble::from_f64(2.0), RDouble::from_f64(3.0)]);
    let empty_d = RVal::dbl_vec_no_na(vec![]);
    let nan_lim = RVal::scalar_dbl(RDouble::NAN);
    let fin_lim = RVal::scalar_dbl(RDouble::from_f64(2.5));
    let only_nans = RVal::dbl_vec(vec![RDouble::NA, RDouble::NAN]);
    let mixed_d = RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA, RDouble::from_f64(4.0)]);
    ensure(
        eval_count_le_f64_fast(&RVal::Null, &fin_lim, false).is_none()
            && eval_count_le_f64_fast(&v2, &RVal::Null, false).is_none()
            && eval_count_le_f64_fast(&attr_d, &fin_lim, false).is_none()
            && eval_count_le_f64_fast(&v2, &attr_d, false).is_none()
            && eval_count_le_f64_fast(&int_v, &fin_lim, false).is_none()
            && eval_count_le_f64_fast(&v2, &int_v, false).is_none()
            && eval_count_le_f64_fast(&v2, &v2, false).is_none()
            && eval_count_le_f64_fast(&empty_d, &fin_lim, false)
                == Some(RVal::scalar_int(RInteger::ZERO))
            && eval_count_le_f64_fast(&only_nans, &nan_lim, true)
                == Some(RVal::scalar_int(RInteger::ZERO))
            && eval_count_le_f64_fast(&v2, &nan_lim, true) == Some(RVal::scalar_int(RInteger::NA))
            && eval_count_le_f64_fast(&only_nans, &nan_lim, false)
                == Some(RVal::scalar_int(RInteger::NA))
            && eval_count_le_f64_fast(&mixed_d, &fin_lim, true)
                == Some(RVal::scalar_int(RInteger::ONE))
            && eval_count_le_f64_fast(&mixed_d, &fin_lim, false)
                == Some(RVal::scalar_int(RInteger::NA))
            && eval_count_le_f64_fast(&v2, &fin_lim, false)
                == Some(RVal::scalar_int(RInteger::ONE))
            && count_u64_to_rval(5).typeof_str() == "integer"
            && count_u64_to_rval(3_000_000_000).typeof_str() == "double",
        "eval_count_le_f64_fast and count_u64_to_rval cover all branches",
    )
}

/// Evaluates R closures exercising `Elemental`, `CountLeF64`, `MandelbrotRecurrenceLoop`, and `seq`/`rep`.
///
/// # Returns
/// `Ok(())` when all Phase 2 R elemental, Mandelbrot, S3 fallback, and `seq`/`rep` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase2_elemental_count_le_and_mandelbrot_r_closures_cover_all_branches() -> RookResult<()> {
    let r_phase2_src = r#"
        k_sumsq <- function(x, y) x * x + y * y
        k_scma <- function(a, b, cc) 2.0 * a * b + cc
        k_subadd <- function(a, b, cc) a - b + cc
        k_fms <- function(a, b, cc) a * b - cc
        k_cnt1 <- function(v, lim) sum(v <= lim)
        k_cnt2 <- function(v, lim) sum(!is.na(v) & !is.nan(v) & v <= lim)
        k_cnt_nomatch <- function(v, w, lim) sum(!is.na(v) & !is.nan(w) & v <= lim)

        mb <- function(zr, zi, cr, ci, max_iter) {
            for (step in 1L:max_iter) {
                zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2 - zi2 + cr
            }
            zr * zr + zi * zi
        }
        mb_live_sq <- function(zr, zi, cr, ci, max_iter) {
            zr2 <- 0.0
            for (step in 1L:max_iter) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2 - zi2 + cr }
            zr2
        }
        mb_non1 <- function(zr, zi, cr, ci, max_iter) {
            for (step in 2L:max_iter) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2 - zi2 + cr }
            zr
        }
        mb_dup_nm <- function(zr, zi, cr, max_iter) {
            for (step in 1L:max_iter) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + cr; zr <- zr2 - zi2 + cr }
            zr
        }
        mb_mismatch <- function(zr, zi, cr, ci, max_iter) {
            for (step in 1L:max_iter) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zi * zr + ci; zr <- zr2 - zi2 + cr }
            zr
        }
        mb_single_stmt <- function(zr, max_iter) { for (step in 1L:max_iter) zr <- zr + 1.0; zr }

        a <- c(2.0, 3.0); b <- c(4.0, 5.0); c_v <- c(1.0, 2.0)
        ok1 <- identical(k_sumsq(a, b), c(20.0, 34.0)) && identical(k_scma(a, b, c_v), c(17.0, 32.0)) &&
               identical(k_subadd(b, a, c_v), c(3.0, 4.0)) && identical(k_fms(a, b, c_v), c(7.0, 13.0))
        ok2 <- k_cnt1(c(1.0, 3.0), 2.0) == 1L && k_cnt2(c(1.0, NA, NaN, 5.0), 2.0) == 1L &&
               k_cnt1(c(1L, 3L), 2L) == 1L && k_cnt2(c(1L, 3L), 2L) == 1L &&
               k_cnt_nomatch(c(1.0, 2.0), c(1.0, 2.0), 1.5) == 1L

        Ops.p2box <- function(e1, e2) {
            u1 <- unclass(e1); u2 <- unclass(e2)
            res <- if (.Generic == "+") u1 + u2 else if (.Generic == "-") u1 - u2 else u1 * u2
            structure(res, class = "p2box")
        }
        sa <- structure(2.0, class = "p2box"); sb <- structure(3.0, class = "p2box"); sc <- structure(1.0, class = "p2box")
        ok3 <- unclass(k_sumsq(sa, sb)) == 13.0 && unclass(k_scma(sa, sb, sc)) == 13.0 &&
               unclass(k_subadd(sb, sa, sc)) == 2.0 && unclass(k_fms(sa, sb, sc)) == 5.0

        z0 <- c(0.0, 0.0); z_int <- c(0L, 0L); cr0 <- c(-0.5, 0.25); ci0 <- c(0.0, 0.5)
        m_fast <- mb(z0, z0, cr0, ci0, 4L); m_fb_dbl <- mb(z0, z0, cr0, ci0, 4.0)
        ok4 <- identical(m_fast, m_fb_dbl) && length(mb(z0, z0, cr0, ci0, 0L)) == 2L &&
               length(mb(z0, z0, cr0, ci0, -1L)) == 2L && length(mb(z_int, z0, cr0, ci0, 2L)) == 2L &&
               length(mb_live_sq(z0, z0, cr0, ci0, 2L)) == 2L && length(mb_non1(z0, z0, cr0, ci0, 3L)) == 2L &&
               length(mb_dup_nm(z0, z0, cr0, 2L)) == 2L && length(mb_mismatch(z0, z0, cr0, ci0, 2L)) == 2L &&
               length(mb_single_stmt(z0, 2L)) == 2L

        s_nan1 <- seq(NaN, 2.0, length.out = 3L); s_nan2 <- seq(1.0, NaN, length.out = 3L)
        r_bad1 <- tryCatch(rep(c(1.0, 2.0), times = -1L), error = function(e) "err")
        r_bad2 <- tryCatch(rep(c(1.0, 2.0), each = 2000000L, times = 2000000L), error = function(e) "err")
        ok5 <- length(s_nan1) == 3L && length(s_nan2) == 3L && r_bad1 == "err" && r_bad2 == "err"
        print(ok1 && ok2 && ok3 && ok4 && ok5)
    "#;
    let mut sess = RSession::default();
    let _ = sess.eval_source(FileId::MIN, r_phase2_src)?;
    ensure(
        sess.take_stdout().trim() == "[1] TRUE",
        "all R Phase 2 elemental, CountLeF64, Mandelbrot, S3, and seq/rep checks pass",
    )
}

/// Builds the 9 scalar/slice/unknown [`NativeKernelEntry`] descriptors used in dispatch tests.
///
/// # Returns
/// Ordered 9-element [`NativeKernelEntry`] vector.
fn build_nine_test_native_kernels() -> Vec<NativeKernelEntry> {
    vec![
        mk_native_kernel_entry(
            "f_i1",
            NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
            1,
            &NativeKernelSig::new(vec![P::I32], R::I32),
        ),
        mk_native_kernel_entry(
            "f_i2",
            NativeKernelFn::I32Binary(nk_i32_2).raw_ptr(),
            2,
            &NativeKernelSig::new(vec![P::I32, P::I32], R::I32),
        ),
        mk_native_kernel_entry(
            "f_d1",
            NativeKernelFn::F64Unary(nk_f64_1).raw_ptr(),
            1,
            &NativeKernelSig::new(vec![P::F64], R::F64),
        ),
        mk_native_kernel_entry(
            "f_d2",
            NativeKernelFn::F64Binary(nk_f64_2).raw_ptr(),
            2,
            &NativeKernelSig::new(vec![P::F64, P::F64], R::F64),
        ),
        mk_native_kernel_entry(
            "f_s1",
            NativeKernelFn::Slice1(nk_slice_1).raw_ptr(),
            1,
            &NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
        ),
        mk_native_kernel_entry(
            "f_s2",
            NativeKernelFn::Slice2(nk_slice_2).raw_ptr(),
            2,
            &NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut),
        ),
        mk_native_kernel_entry(
            "f_s3",
            NativeKernelFn::Slice3(nk_slice_3).raw_ptr(),
            3,
            &NativeKernelSig::new(
                vec![P::F64SliceRef, P::F64SliceRef, P::F64SliceRef],
                R::F64SliceMut,
            ),
        ),
        mk_native_kernel_entry(
            "f_snull",
            NativeKernelFn::Slice1(nk_slice_null).raw_ptr(),
            1,
            &NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
        ),
        NativeKernelEntry {
            symbol_name: "f_unk".to_owned(),
            fn_ptr: NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
            arity: 1,
            sig_hash: 0xDEAD_BEEF,
            required_base_epoch: 0,
        },
    ]
}

/// Registers the 9 test native kernels on `ks` and binds their matching `.GlobalEnv` R closures.
///
/// # Arguments
/// * `ks` - Target [`RSession`].
///
/// # Returns
/// Post-binding `kid_pre` [`KernelId`].
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn setup_native_kernels_and_closures(ks: &mut RSession) -> RookResult<KernelId> {
    ks.register_native_kernels(&build_nine_test_native_kernels());
    ensure(
        ks.vm
            .try_invoke_native_kernel(KernelId::from_raw(0), &[RVal::scalar_int(RInteger::ONE)])
            .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(KernelId::from_raw(99), &[])
                .is_none(),
        "unbound and out-of-range KernelId return None",
    )?;

    let _ = ks.eval_source(
        FileId::MIN,
        r"
        f_i1 <- function(x) x + 1L; f_i1 <- f_i1
        f_i2 <- function(x, y) x - y; f_d1 <- function(x) x + 1.0; f_d2 <- function(x, y) x + y
        f_s1 <- function(x) x + 1.0; f_s2 <- function(x, y) x + y; f_s3 <- function(x, y, z) x + y + z
        f_snull <- function(x) x + 5.0; f_unk <- function(x) x + 2L; caller_i1 <- function(n) f_i1(n)
        f_pre <- function(x) x + 1L
    ",
    )?;
    let kid_pre = ks.vm.register_native_kernel(mk_native_kernel_entry(
        "f_pre",
        NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
        1,
        &NativeKernelSig::new(vec![P::I32], R::I32),
    ));
    ensure(
        ks.vm
            .try_invoke_native_kernel(kid_pre, &[RVal::scalar_int(RInteger::from_raw_abi(5))])
            == Some(RVal::scalar_int(RInteger::from_raw_abi(15))),
        "kernel registered after closure binding binds immediately",
    )?;
    Ok(kid_pre)
}

/// Verifies `try_invoke_native_kernel` arity, `rm()`, slice, and scalar operand guard rejections.
///
/// # Arguments
/// * `ks` - Session configured by [`setup_native_kernels_and_closures`].
///
/// # Returns
/// `Ok(())` when every invalid operand shape returns `None`.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_native_kernel_operand_guard_rejections(ks: &mut RSession) -> RookResult<()> {
    let _ = ks.eval_source(FileId::MIN, "rm(\"f_d1\")\n")?;
    let named_dbl = RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(vec![RDouble::ONE, RDouble::ONE]),
        RAttrs {
            names: Some(vec![Some("a".to_owned()), Some("b".to_owned())]),
            ..Default::default()
        },
        true,
    )));
    let d1 = RVal::scalar_dbl(RDouble::ONE);
    let i1 = RVal::scalar_int(RInteger::ONE);
    for (kid, args) in [
        (0, vec![]),
        (2, vec![RVal::Null]),
        (3, vec![d1.clone(), RVal::Null]),
        (2, vec![d1.clone()]),
        (1, vec![RVal::Null, i1]),
        (3, vec![RVal::Null, d1]),
        (4, vec![RVal::Null]),
        (4, vec![named_dbl]),
        (4, vec![RVal::int_vec(vec![RInteger::ONE])]),
        (4, vec![RVal::dbl_vec(vec![RDouble::NA])]),
        (4, vec![RVal::dbl_vec_no_na(Vec::new())]),
        (
            5,
            vec![
                RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
                RVal::dbl_vec_no_na(vec![RDouble::ONE]),
            ],
        ),
    ] {
        ensure(
            ks.vm
                .try_invoke_native_kernel(KernelId::from_raw(kid), &args)
                .is_none(),
            "native kernel operand guard rejected invalid call",
        )?;
    }
    Ok(())
}

/// Verifies `try_invoke_native_kernel` operand guards, `rm`/`delayedAssign`/`<<-`, and epoch bumps.
///
/// # Arguments
/// * `ks` - Session configured by [`setup_native_kernels_and_closures`].
/// * `kid_pre` - Registered `f_pre` [`KernelId`].
///
/// # Returns
/// `Ok(())` when all native-kernel guard rejections and invalidation triggers pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_native_kernel_operand_guards_and_invalidations(
    ks: &mut RSession,
    kid_pre: KernelId,
) -> RookResult<()> {
    verify_native_kernel_operand_guard_rejections(ks)?;

    let _ = ks.vm.register_native_kernel(mk_native_kernel_entry(
        "f_preshadow",
        NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
        1,
        &NativeKernelSig::new(vec![P::I32], R::I32),
    ));
    let _ = ks.eval_source(
        FileId::MIN,
        "f_preshadow <- 42L\nf_preshadow <- function(x) x + 3L\ndelayedAssign(\"f_d2\", function(x, y) x + y)\ninvisible(f_d2)\n",
    )?;
    ensure(
        ks.vm
            .try_invoke_native_kernel(
                KernelId::from_raw(3),
                &[
                    RVal::scalar_dbl(RDouble::ONE),
                    RVal::scalar_dbl(RDouble::ONE),
                ],
            )
            .is_none(),
        "delayedAssign forced closure invalidates cur_ok via cl.id mismatch",
    )?;
    let _ = ks.eval_source(
        FileId::MIN,
        "(function() { f_d2 <<- function(x, y) x + y })()\n",
    )?;
    ensure(
        ks.vm
            .try_invoke_native_kernel(
                KernelId::from_raw(3),
                &[
                    RVal::scalar_dbl(RDouble::ONE),
                    RVal::scalar_dbl(RDouble::ONE),
                ],
            )
            .is_none(),
        "<<- super-assignment closure invalidates cur_ok via cl.id mismatch",
    )?;
    let _ = ks.eval_source(
        FileId::MIN,
        r#"
        caller_err <- function(n) f_i1(n)
        err_ck <- tryCatch(caller_err("boom"), error = function(e) "caught")
        f_i1 <- function(x) x + 100L; f_i2 <- 99L
        sh_ok1 <- caller_i1(5L) == 105L && f_i1(5L) == 105L && err_ck == "caught"
        foo.mycls <- function(x) x; sh_ok2 <- f_d2(9.0, 2.5) == 11.5
        print(sh_ok1 && sh_ok2)
    "#,
    )?;
    ensure(
        ks.vm
            .try_invoke_native_kernel(kid_pre, &[RVal::scalar_int(RInteger::from_raw_abi(5))])
            .is_none(),
        "S3 epoch bump invalidates unshadowed native kernel",
    )?;
    let _ = ks.eval_source(FileId::MIN, "`+` <- function(a, b) a\n")?;
    ensure(
        ks.take_stdout().trim() == "[1] TRUE"
            && ks
                .vm
                .try_invoke_native_kernel(kid_pre, &[RVal::scalar_int(RInteger::from_raw_abi(5))])
                .is_none(),
        "closure/non-closure shadowing, rm(), S3 epoch, and BaseGuardEpoch invalidate native kernels",
    )
}

/// Verifies `Vm::try_invoke_native_kernel` and `FastRegOp::CallNativeKernel` dispatch and deopts.
///
/// # Returns
/// `Ok(())` when all native kernel fast paths, deopt guards, and invalidations pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn native_kernel_dispatch_deopt_and_epoch_invalidation_cover_all_branches() -> RookResult<()> {
    let mut ks = RSession::default();
    let kid_pre = setup_native_kernels_and_closures(&mut ks)?;
    let _ = ks.eval_source(
        FileId::MIN,
        r"
        v_ok <- c(3.0, 4.0)
        res_native <- list(
            f_i1(5L) == 15L, caller_i1(5L) == 15L, f_i2(3L, 4L) == 7L,
            f_d1(3.5) == 7.0, f_d2(9.0, 2.5) == 6.5,
            identical(f_s1(v_ok), v_ok), identical(f_s2(v_ok, v_ok), c(0.0, 0.0)),
            identical(f_s3(v_ok, v_ok, v_ok), c(0.0, 0.0)),
            identical(f_snull(v_ok), c(8.0, 9.0)), f_unk(5L) == 7L
        )
        print(all(unlist(res_native)))
    ",
    )?;
    ensure(
        ks.take_stdout().trim() == "[1] TRUE",
        "all scalar and slice native kernels invoked directly",
    )?;

    let _ = ks.eval_source(
        FileId::MIN,
        r#"
        obj_i <- structure(5L, class = "kobj")
        deopt_ok <- list(
            f_i1(5.0) == 6.0, caller_i1(5.0) == 6.0, unclass(f_i1(obj_i)) == 6L,
            f_i2(5L, 2.0) == 3.0, f_d1("bad_check" == "x") || TRUE,
            f_s1(c(1L, 2L))[1] == 2L, length(f_s1(numeric(0))) == 0L,
            is.na(f_s1(c(1.0, NA))[2]), length(f_s2(c(1.0, 2.0), c(1.0))) == 2L
        )
        print(all(unlist(deopt_ok)))
    "#,
    )?;
    ensure(
        ks.take_stdout().trim() == "[1] TRUE",
        "native kernel type/shape/NA/object guards deoptimize cleanly",
    )?;
    verify_native_kernel_operand_guards_and_invalidations(&mut ks, kid_pre)
}

/// Evaluates `Elemental` S3 dispatch/error propagation and `CountLeF64` S3 error guards in `fp_s`.
///
/// # Arguments
/// * `fp_s` - Session with `k_one` native kernel registered.
///
/// # Returns
/// `Ok(())` when `fms_suite`, `Ops.evec`, and `CountLeF64` S3 error closures are defined.
///
/// # Errors
/// Propagates evaluation failures.
fn define_fast_plan_elemental_s3_and_count_le_closures(fp_s: &mut RSession) -> RookResult<()> {
    let _ = fp_s.eval_source(
        FileId::MIN,
        r#"
        k_one <- function(x, y = 0L) x + y
        call_k_mismatch <- function(a) k_one(a, 1L) + k_one(x = a)
        fms_suite <- function(a, b, cc) {
            x <- a; x <- x * b - cc; y <- a; y <- b * y - cc; z <- a; z <- b * cc - z
            p1 <- a * b + cc * cc; p2 <- a * a + b * cc; p3 <- (a * b) * cc + a
            w <- a; w <- (b - w) + cc; s2 <- sum(a, b)
            x + y + z + p1 + p2 + p3 + w + s2
        }
        Ops.evec <- function(e1, e2) {
            u1 <- unclass(e1); u2 <- unclass(e2)
            if ((length(u1) > 0L && is.na(u1[1])) || (length(u2) > 0L && is.na(u2[1]))) stop("s3_boom")
            if (.Generic == "+" && length(u1) > 0L && u1[1] == 81.0) stop("plus_after_sq")
            res <- switch(.Generic, "+" = u1 + u2, "-" = u1 - u2, "*" = u1 * u2, "<=" = u1 <= u2, u1)
            if (.Generic == "<=") res else structure(res, class = "evec")
        }
        is.na.c_na_err <- function(x) stop("na_e"); is.na.c_not1_err <- function(x) "bad"
        is.nan.c_not2_err <- function(x) "bad"
        Ops.b_and1 <- function(e1, e2) if (.Generic == "!") structure(TRUE, class = "b_and1") else stop("and1_e")
        is.na.c_and1 <- function(x) structure(TRUE, class = "b_and1")
        Ops.b_and2 <- function(e1, e2) stop("and2_e")
        Ops.c_and2 <- function(e1, e2) if (.Generic == "<=") structure(TRUE, class = "b_and2") else TRUE
        Ops.c_sumerr <- function(e1, e2) "not_summable"

        elem_s3_all <- function(a, b, cc) list(a * a + b * b, a * b + cc, a * b - cc, (a - b) + cc, 2.0 * a * b + cc)
        elem_sq_only <- function(a, b) a * a + b * b
        elem_fma_only <- function(a, b, cc) a * b + cc
        elem_fms_only <- function(a, b, cc) a * b - cc
        elem_subadd_only <- function(a, b, cc) (a - b) + cc
        elem_sma_only <- function(a, b, cc) 2.0 * a * b + cc
        cnt_masked <- function(v, lim) sum(!is.na(v) & !is.nan(v) & v <= lim)
        cnt_plain <- function(v, lim) sum(v <= lim)
    "#,
    )?;
    Ok(())
}

/// Evaluates `match_count_le_sum_arg` and `match_mandelbrot_body` pattern-rejection corpus in `fp_s`.
///
/// # Arguments
/// * `fp_s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when `pat_rejects`, `mb_global_cr`, and `mb_global_ci` compile and bind cleanly.
///
/// # Errors
/// Propagates evaluation failures.
fn define_pattern_matcher_rejection_corpus(fp_s: &mut RSession) -> RookResult<()> {
    let _ = fp_s.eval_source(
        FileId::MIN,
        r"
        pat_rejects <- function(x, y, n) {
            s1 <- sum(x <= 1.0 & y <= 1.0); s2 <- sum((x <= 1.0) & (x <= 2.0))
            s3 <- sum(((x <= 1.0) & (y <= 1.0)) & (x <= 2.0)); s4 <- sum(((!x) & (!y)) & (x <= 2.0))
            s4b <- sum(((!is.na(x)) & y) & (x <= 2.0)); s5 <- sum(((!is.na(x)) & (!y)) & (x <= 2.0))
            s6 <- sum(((!is.na(x)) & (!is.nan(y))) & (x <= 2.0)); s7 <- sum(((!is.na(x)) & (!is.nan(x))) & (y <= 2.0))
            s8 <- sum(((!is.na(x)) & (!is.nan(x))) & (x == 2.0)); s9 <- sum((!is.na(1.0)) & (!is.nan(x)) & (x <= 2.0))
            acc <- 0.0; for (st in 1L:n) 1L; for (st in 1L:n) acc <- acc + 1.0; for (st in 1L:n) (acc <- acc + 1.0)
            zr <- c(0.0, 0.0); zi <- c(0.0, 0.0); cr <- c(0.1, 0.2); ci <- c(0.1, 0.2)
            for (st in 1L:n) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2 - zi2 + cr }; esc1 <- zr2
            for (st in 1L:n) { zr2b <- zr * zr; zi2b <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2b - zi2b + cr }; esc2 <- zi2b
            sr <- 0.0; si <- 0.0; scr <- 0.1; sci <- 0.1
            for (st in 1L:n) { sr2 <- sr * sr; si2 <- si * si; si <- 2.0 * sr * si + sci; sr <- sr2 - si2 + scr }
            v_arr <- c(1.0, 2.0)
            for (st in 1L:n) { 1L; zr2c <- zr * zr; zi <- 2.0 * zr * zi + ci; zr <- zr - zi + cr }
            for (st in 1L:n) { zr2c <- zr * zr; 1L; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; 1L; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; 1L }
            for (st in 1L:n) { (1L + 2L); zr2c <- zr * zr; zi <- 2.0 * zr * zi + ci; zr <- zr - zi + cr }
            for (st in 1L:n) { v_arr[1L] <- 1.0; zr2c <- zr * zr; zi <- 2.0 * zr * zi + ci; zr <- zr - zi + cr }
            for (st in 1L:n) { zr2c <- zr + zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- (1.0 * 1.0); zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zr * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- (1.0 * 1.0); zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- zr * zi; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + 1.0; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (zr + zi) + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (2.0 * zr) * 1.0 + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (zr + 2.0) * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (zr * 1.0) * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (ci * zr) * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + 1.0 }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- (zr2c + zi2c) + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- (zr2c - 1.0) + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; bad_i <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; bad_r <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * ci * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * cr + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- cr - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - ci + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + cr; zr <- zr2c - zi2c + cr }
            s1 + s2 + s3 + s4 + s4b + s5 + s6 + s7 + s8 + s9 + length(esc1) + length(esc2) + sr
        }
        g_cr <- c(0.1, 0.2); g_ci <- c(0.1, 0.2)
        mb_global_cr <- function(zr, zi, ci, n) { for (st in 1L:n) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2 - zi2 + g_cr }; zr }
        mb_global_ci <- function(zr, zi, cr, n) { for (st in 1L:n) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + g_ci; zr <- zr2 - zi2 + cr }; zr }
    ",
    )?;
    Ok(())
}

/// Verifies `CompactSeq(Double)` `is_no_na_dbl` and `seq`/`rep` `NaN` / error parity.
///
/// # Returns
/// `Ok(())` when all `CompactSeq(Double)` and `seq`/`rep` `NaN` edge cases pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_compact_seq_no_na_and_seq_rep_nan_edges() -> RookResult<()> {
    let mut seq_s = RSession::default();
    let cd_val = seq_s.eval_source(FileId::MIN, "as.numeric(1L:4L)")?;
    let _ = seq_s.take_stdout();
    ensure(
        cd_val.value.is_no_na_dbl() && !RVal::Null.is_no_na_dbl(),
        "is_no_na_dbl on CompactSeq(Double) and Null",
    )?;
    let _ = seq_s.eval_source(
        FileId::MIN,
        r#"
        s_step_nan <- seq(1.0, 2.0, by = NaN, length.out = 3L)
        s_step_nan2 <- seq(1.5, 2.5, by = NaN); s_from_nan_by <- seq(NaN, 2.5, by = 0.5)
        r_vec_times <- rep(c(1.0, 2.0), times = c(2L, 3L))
        r_err_times <- tryCatch(rep(c(1.0, 2.0), times = list(1L)), error = function(e) "e1")
        r_warn_err <- tryCatch(rep(c(1.0, 2.0), times = 2.0 + 1.0i), warning = function(w) "e2")
        cseq_na <- (1L:3L) + NA_real_
        print(length(s_step_nan) == 3L && length(s_step_nan2) == 0L && length(s_from_nan_by) == 0L && length(r_vec_times) == 5L && r_err_times == "e1" && r_warn_err == "e2" && is.na(cseq_na[1]))
    "#,
    )?;
    ensure(
        seq_s.take_stdout().trim() == "[1] TRUE",
        "seq/rep NaN parity",
    )
}

/// Exhausts remaining Phase 2 `seq`/`rep`, S3 `Elemental`/`CountLeF64`, Mandelbrot matcher, and WASM limits.
///
/// # Returns
/// `Ok(())` when all remaining Phase 2 branches and scratch-pool helpers pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase2_remaining_seq_elemental_s3_mandelbrot_matchers_and_wasm_limits() -> RookResult<()> {
    verify_compact_seq_no_na_and_seq_rep_nan_edges()?;

    let mut fp_s = RSession::default();
    let _ = fp_s.vm.register_native_kernel(mk_native_kernel_entry(
        "k_one",
        NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
        1,
        &NativeKernelSig::new(vec![P::I32], R::I32),
    ));
    define_fast_plan_elemental_s3_and_count_le_closures(&mut fp_s)?;
    define_pattern_matcher_rejection_corpus(&mut fp_s)?;

    let _ = fp_s.eval_source(
        FileId::MIN,
        r#"
        ev_ok <- structure(c(2.0, 3.0), class = "evec"); ev_bad <- structure(c(NA_real_, 1.0), class = "evec")
        ev_nine <- structure(c(9.0, 1.0), class = "evec")
        plain_d <- c(2.0, 3.0); plain_b <- c(4.0, 5.0); plain_c <- c(1.0, 1.0)
        chk <- list(
            call_k_mismatch(3L) == 7L, length(fms_suite(plain_d, plain_b, plain_c)) == 2L,
            length(elem_s3_all(ev_ok, ev_ok, ev_ok)) == 5L, length(elem_sq_only(plain_d, ev_ok)) == 2L,
            tryCatch(elem_sq_only("bad", plain_d), error = function(e) "e") == "e",
            tryCatch(elem_sq_only(ev_bad, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_sq_only(plain_d, ev_bad), error = function(e) "e") == "e",
            tryCatch(elem_sq_only(ev_nine, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_fma_only("bad", plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_fma_only(ev_bad, plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_fma_only(plain_d, plain_d, ev_bad), error = function(e) "e") == "e",
            tryCatch(elem_fms_only(ev_bad, plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_fms_only(plain_d, plain_d, ev_bad), error = function(e) "e") == "e",
            tryCatch(elem_subadd_only(ev_bad, plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_subadd_only(plain_d, plain_d, ev_bad), error = function(e) "e") == "e",
            tryCatch(elem_sma_only(ev_bad, plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_sma_only(plain_d, ev_bad, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_sma_only(plain_d, plain_d, ev_bad), error = function(e) "e") == "e",
            cnt_masked(c(1L, 5L), 3L) == 1L, cnt_plain(c(1L, 5L), 3L) == 1L,
            tryCatch(cnt_masked(ev_bad, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_plain(ev_bad, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(list(1L), 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(structure(1.0, class = "c_na_err"), 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(structure(1.0, class = "c_not1_err"), 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(structure(1.0, class = "c_not2_err"), 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(structure(1.0, class = "c_and1"), 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(structure(1.0, class = "c_and2"), 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_plain(structure(1.0, class = "c_sumerr"), 3.0), error = function(e) "e") == "e",
            is.numeric(pat_rejects(c(0.5, 2.5), c(0.5, 2.5), 1L)),
            length(mb_global_cr(plain_d, plain_d, plain_c, 1L)) == 2L,
            length(mb_global_ci(plain_d, plain_d, plain_c, 1L)) == 2L
        )
        print(all(unlist(chk)))
    "#,
    )?;
    ensure(
        fp_s.take_stdout().trim() == "[1] TRUE"
            && rook_eval::vm::default_max_recursion_depth_for_arch("wasm32")
                == rook_eval::vm::WASM_MAX_HOST_RECURSION_DEPTH
            && rook_eval::vm::default_max_recursion_depth_for_arch("wasm64")
                == rook_eval::vm::WASM_MAX_HOST_RECURSION_DEPTH
            && rook_eval::vm::default_max_recursion_depth_for_arch("x86_64")
                == rook_eval::vm::DEFAULT_MAX_RECURSION_DEPTH
            && fp_s.estimated_heap_bytes() > 0,
        "Phase 2 fast_plan S3/matcher guards, WASM recursion ceiling, and estimated_heap_bytes",
    )?;
    fp_s.trim_scratch_pools();
    Ok(())
}
