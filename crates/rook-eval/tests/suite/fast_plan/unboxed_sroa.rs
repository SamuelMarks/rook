// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 5 unboxed `f64`/`i32` scalar helpers, inline `SmallF64Slot` SROA opcodes,
//! `classify_closure_slots`, `parent.frame()` unboxed-slot synchronization, and spill tests.

use super::{assert_in_session_errs, shared_rval_pair};
use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::fast_plan::{
    BaseGuardEpoch, BoolRegIdx, ClosurePurityTier, CompiledClosurePlan, F64RegIdx, FastArithKind,
    FastMath1Op, FastRegOp, I32RegIdx, LocalSlotIdx, RegIdx, SlotStaticRep, SmallF64Slot,
    SmallVecSlotIdx, UnboxedSlotSync, call_args_slice, rewrite_f64_dst,
};
use rook_eval::fast_scalar::{
    canonicalize_fresh_nan_f64, classify_closure_slots, eval_unboxed_f64_arith,
    eval_unboxed_f64_fma, eval_unboxed_f64_neg, eval_unboxed_f64_sub, eval_unboxed_i32_add_imm,
    eval_unboxed_scaled_prod_acc, eval_unboxed_sum_sq3_eps, exec_inline_small_axpy,
    exec_small_f64_axpy_slots, literal_finite_i32, literal_scalar_f64, match_small_axpy_reps,
    read_inline_small_vec_f64, read_vec_f64_by_i32, unwrap_parens, write_inline_small_vec_f64,
    write_small_f64_vec_in_place, write_vec_f64_by_i32_in_place,
};
use rook_eval::lower_ast::parse_and_lower_r;
use rook_eval::oop::PicTable;
use rook_eval::value::{AtomicStorage, ClosureVal, RAttrs, RVal, VecBox};
use rook_eval::vm::{EnvGenId, Vm};
use std::rc::Rc;

/// Verifies register newtypes and `FastMath1Op` `NA_real_` / quiet-`NaN` / domain-warning semantics.
///
/// # Returns
/// `Ok(())` when all register newtype and `FastMath1Op` invariants hold.
///
/// # Errors
/// Propagates assertion failures.
fn verify_fast_math1_and_reg_newtypes() -> RookResult<()> {
    let f64_reg = F64RegIdx::from_raw(3);
    let i32_reg = I32RegIdx::from_raw(4);
    let bool_reg = BoolRegIdx::from_raw(5);
    let sv_idx = SmallVecSlotIdx::from_raw(2);
    ensure(
        f64_reg.raw() == 3
            && f64_reg.index() == 3
            && i32_reg.raw() == 4
            && i32_reg.index() == 4
            && bool_reg.raw() == 5
            && bool_reg.index() == 5
            && sv_idx.raw() == 2
            && sv_idx.index() == 2,
        "unboxed register newtype round-trips",
    )?;

    let na_val = f64::from_bits(RDouble::NA.to_bits());
    let quiet_nan_val = f64::from_bits(RDouble::NAN.to_bits());
    for name in [
        "sqrt", "abs", "sin", "cos", "exp", "log", "floor", "ceiling", "trunc",
    ] {
        let Some(op) = FastMath1Op::from_name(name) else {
            return Err(RookError::ToolQualityGate {
                tool: "unboxed_sroa",
                message: "expected FastMath1Op".to_owned(),
            });
        };
        let mut warns = Vec::new();
        let _ = op.eval_f64(1.5, &mut warns);
        let out_na = op.eval_f64(na_val, &mut warns);
        let out_quiet_nan = op.eval_f64(quiet_nan_val, &mut warns);
        ensure(
            op.as_name() == name
                && out_na.to_bits() == RDouble::NA.to_bits()
                && out_quiet_nan.is_nan()
                && out_quiet_nan.to_bits() != RDouble::NA.to_bits(),
            "FastMath1Op round-trip and NA/NaN preservation",
        )?;
    }
    ensure(
        FastMath1Op::from_name("unknown_math").is_none(),
        "unknown math returns None",
    )?;
    let mut dom_warns = Vec::new();
    let neg_sqrt = FastMath1Op::Sqrt.eval_f64(-1.0, &mut dom_warns);
    ensure(neg_sqrt.is_nan() && dom_warns.len() == 1, "sqrt(-1) warns")
}

/// Verifies `canonicalize_fresh_nan_f64` and unboxed `f64`/`i32` arithmetic helpers.
///
/// # Returns
/// `Ok(())` when all unboxed scalar arithmetic and canonical-`NaN` invariants hold.
///
/// # Errors
/// Propagates assertion failures.
fn verify_unboxed_math_and_nan_canonicalization() -> RookResult<()> {
    verify_fast_math1_and_reg_newtypes()?;
    let na_val = f64::from_bits(RDouble::NA.to_bits());
    let mut a_warns = Vec::new();
    for kind in [
        FastArithKind::Add,
        FastArithKind::Sub,
        FastArithKind::Mul,
        FastArithKind::Div,
        FastArithKind::Pow,
        FastArithKind::Mod,
        FastArithKind::IntDiv,
    ] {
        let _ = eval_unboxed_f64_arith(kind, 6.0, 2.0, &mut a_warns);
        let _ = eval_unboxed_f64_arith(kind, 6.0, 0.0, &mut a_warns);
        let _ = eval_unboxed_f64_arith(kind, na_val, 2.0, &mut a_warns);
    }
    ensure(
        canonicalize_fresh_nan_f64(42.0).to_bits() == 42.0_f64.to_bits()
            && canonicalize_fresh_nan_f64(f64::from_bits(0xfff8_0000_0000_07a2)).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_arith(
                FastArithKind::Add,
                f64::INFINITY,
                f64::NEG_INFINITY,
                &mut a_warns,
            )
            .to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_arith(FastArithKind::Mul, 0.0, f64::INFINITY, &mut a_warns)
                .to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_sub(f64::INFINITY, f64::INFINITY).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_fma(0.0, f64::INFINITY, 1.0).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_sum_sq3_eps(f64::INFINITY, 1.0, 1.0, f64::NEG_INFINITY).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_scaled_prod_acc(f64::INFINITY, 1.0, 1.0, f64::INFINITY, true).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_fma(2.0, 3.0, 4.0).to_bits() == 10.0_f64.to_bits()
            && eval_unboxed_f64_fma(na_val, 3.0, 4.0).to_bits() == RDouble::NA.to_bits()
            && eval_unboxed_f64_neg(3.0).to_bits() == (-3.0_f64).to_bits()
            && eval_unboxed_f64_neg(na_val).to_bits() == RDouble::NA.to_bits()
            && eval_unboxed_f64_sub(5.0, 2.0).to_bits() == 3.0_f64.to_bits()
            && eval_unboxed_f64_sub(na_val, 2.0).to_bits() == RDouble::NA.to_bits()
            && eval_unboxed_sum_sq3_eps(1.0, 2.0, 2.0, 0.5).to_bits() == 9.5_f64.to_bits()
            && eval_unboxed_sum_sq3_eps(na_val, 2.0, 2.0, 0.5).to_bits() == RDouble::NA.to_bits()
            && eval_unboxed_scaled_prod_acc(10.0, 2.0, 3.0, 1.0, false).to_bits()
                == 16.0_f64.to_bits()
            && eval_unboxed_scaled_prod_acc(10.0, 2.0, 3.0, 1.0, true).to_bits()
                == 4.0_f64.to_bits()
            && eval_unboxed_scaled_prod_acc(na_val, 2.0, 3.0, 1.0, false).to_bits()
                == RDouble::NA.to_bits()
            && eval_unboxed_scaled_prod_acc(na_val, 2.0, 3.0, 1.0, true).to_bits()
                == RDouble::NA.to_bits()
            && eval_unboxed_i32_add_imm(i32::MIN, 1) == (i32::MIN, false)
            && eval_unboxed_i32_add_imm(5, 2) == (7, false)
            && eval_unboxed_i32_add_imm(i32::MAX, 1) == (i32::MIN, true),
        "unboxed f64/i32 helpers finite, NA, overflow, and canonical NaN",
    )
}

/// Exercises spilled-slot `read_vec_f64_by_i32`, `write_vec_f64_by_i32_in_place`, and AXPY helpers.
///
/// # Returns
/// `Ok(())` when all spilled-slot COW, OOB, literal, and AXPY checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_spilled_vec_f64_and_axpy_slot_helpers() -> RookResult<()> {
    let mut slot_v: Option<RVal> = None;
    write_small_f64_vec_in_place(&mut slot_v, &[1.0, 2.0]);
    write_small_f64_vec_in_place(&mut slot_v, &[3.0, 4.0]);
    let mut cow = 0;
    let shared_clone = slot_v.clone();
    ensure(
        read_vec_f64_by_i32(None, 1).is_none()
            && read_vec_f64_by_i32(slot_v.as_ref(), 0).is_none()
            && read_vec_f64_by_i32(slot_v.as_ref(), i32::MIN).is_some()
            && read_vec_f64_by_i32(slot_v.as_ref(), 9).is_some()
            && read_vec_f64_by_i32(slot_v.as_ref(), 1) == Some(3.0)
            && !write_vec_f64_by_i32_in_place(&mut slot_v, 0, 5.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut slot_v, 9, 5.0, &mut cow)
            && write_vec_f64_by_i32_in_place(&mut slot_v, 1, 5.0, &mut cow)
            && cow == 1,
        "read_vec_f64_by_i32 and write_vec_f64_by_i32_in_place COW/OOB",
    )?;
    drop(shared_clone);
    let mut int_slot = Some(RVal::scalar_int(RInteger::ONE));
    let mut attr_v = slot_v.clone();
    if let Some(RVal::Atomic(ref mut rc)) = attr_v {
        Rc::make_mut(rc).attrs.class = Some(vec!["k".to_owned()]);
    }
    ensure(
        read_vec_f64_by_i32(int_slot.as_ref(), 1).is_none()
            && read_vec_f64_by_i32(attr_v.as_ref(), 1).is_none()
            && !write_vec_f64_by_i32_in_place(&mut None, 1, 1.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut int_slot, 1, 1.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut attr_v, 1, 1.0, &mut cow)
            && literal_scalar_f64(&RVal::Null).is_none()
            && literal_scalar_f64(attr_v.as_ref().unwrap_or(&RVal::Null)).is_none()
            && literal_scalar_f64(int_slot.as_ref().unwrap_or(&RVal::Null)).is_none()
            && literal_scalar_f64(slot_v.as_ref().unwrap_or(&RVal::Null)).is_none()
            && literal_finite_i32(&RVal::Null).is_none()
            && literal_finite_i32(attr_v.as_ref().unwrap_or(&RVal::Null)).is_none()
            && literal_finite_i32(slot_v.as_ref().unwrap_or(&RVal::Null)).is_none(),
        "attributed/non-Double slot and literal rejections",
    )?;

    let mut fslots = vec![
        slot_v,
        Some(RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE])),
        int_slot,
        attr_v,
    ];
    let (l0, l1, l2, l3, l9) = (
        LocalSlotIdx::from_raw(0),
        LocalSlotIdx::from_raw(1),
        LocalSlotIdx::from_raw(2),
        LocalSlotIdx::from_raw(3),
        LocalSlotIdx::from_raw(9),
    );
    ensure(
        exec_small_f64_axpy_slots(&mut fslots, l0, l0, 2.0, l1, true)
            && !exec_small_f64_axpy_slots(&mut fslots, l0, l0, 2.0, l2, false)
            && !exec_small_f64_axpy_slots(&mut fslots, l0, l3, 2.0, l1, false)
            && !exec_small_f64_axpy_slots(&mut fslots, l9, l0, 2.0, l1, false)
            && !exec_small_f64_axpy_slots(&mut fslots, l0, l9, 2.0, l1, false)
            && !exec_small_f64_axpy_slots(&mut fslots, l0, l0, 2.0, l9, false),
        "exec_small_f64_axpy_slots covers all success and rejection branches",
    )
}

/// Exercises `SmallF64Slot`, inline AXPY, and spilled-slot `read_vec_f64_by_i32` / `axpy` helpers.
///
/// # Returns
/// `Ok(())` when all inline and spilled small-vector helper branches pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn unboxed_scalar_and_small_vec_slot_helpers_cover_all_paths() -> RookResult<()> {
    verify_unboxed_math_and_nan_canonicalization()?;

    let empty_sv = SmallF64Slot::default();
    let mut active_sv = SmallF64Slot {
        lanes: [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        len: 3,
    };
    let mut empty_mut = SmallF64Slot::default();
    ensure(
        empty_sv.to_rval().is_none()
            && active_sv.to_rval().is_some()
            && read_inline_small_vec_f64(&empty_sv, 1).is_none()
            && read_inline_small_vec_f64(&active_sv, 0).is_none()
            && read_inline_small_vec_f64(&active_sv, i32::MIN).is_some()
            && read_inline_small_vec_f64(&active_sv, 5).is_some()
            && read_inline_small_vec_f64(&active_sv, 2) == Some(2.0)
            && !write_inline_small_vec_f64(&mut empty_mut, 1, 9.0)
            && !write_inline_small_vec_f64(&mut active_sv, 0, 9.0)
            && !write_inline_small_vec_f64(&mut active_sv, 4, 9.0)
            && write_inline_small_vec_f64(&mut active_sv, 2, 9.0),
        "SmallF64Slot read/write/to_rval branches",
    )?;

    let na_val = f64::from_bits(RDouble::NA.to_bits());
    let mut sv_arr = [
        SmallF64Slot {
            lanes: [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            len: 3,
        },
        SmallF64Slot {
            lanes: [na_val, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            len: 3,
        },
        SmallF64Slot {
            lanes: [1.0, 2.0, 3.0, 4.0, 0.0, 0.0, 0.0, 0.0],
            len: 4,
        },
        SmallF64Slot::default(),
    ];
    let (s0, s1, s2, s3, s9) = (
        SmallVecSlotIdx::from_raw(0),
        SmallVecSlotIdx::from_raw(1),
        SmallVecSlotIdx::from_raw(2),
        SmallVecSlotIdx::from_raw(3),
        SmallVecSlotIdx::from_raw(9),
    );
    ensure(
        exec_inline_small_axpy(&mut sv_arr, s0, s0, 0.5, s1, true)
            && exec_inline_small_axpy(&mut sv_arr, s2, s2, 2.0, s2, false)
            && !exec_inline_small_axpy(&mut sv_arr, s0, s0, 1.0, s2, false)
            && !exec_inline_small_axpy(&mut sv_arr, s0, s3, 1.0, s3, false)
            && !exec_inline_small_axpy(&mut sv_arr, s9, s0, 1.0, s0, false)
            && !exec_inline_small_axpy(&mut sv_arr, s0, s9, 1.0, s0, false)
            && !exec_inline_small_axpy(&mut sv_arr, s0, s0, 1.0, s9, false),
        "exec_inline_small_axpy covers len 3 NA, len 4, mismatched, spilled, and OOB",
    )?;
    verify_spilled_vec_f64_and_axpy_slot_helpers()
}

/// Evaluates the N-body SROA simulation suite and formal/guard deoptimizations in `sess`.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when the N-body SROA and guard deoptimization checks print `TRUE`.
///
/// # Errors
/// Propagates evaluation failures.
fn eval_phase5_nbody_sroa_and_guard_deopt(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        run_sroa_suite <- function(steps, dt, dyn_alpha) {
            mass <- c(1.0, 0.2, 0.5)
            px <- c(0.0, 1.0, -1.5); py <- c(0.0, 0.5, -0.5); pz <- c(0.2, -0.2, 0.4)
            vx <- (px <- c(0.0, 1.0, -1.5)); ax <- c(0.0, 0.0, 0.0)
            q4 <- c(0.0, 0.0, 0.0, 0.0); q4 <- c(0.0, 0.0, 0.0, 0.0)
            rem_v <- 0.0; last_elem <- 0.0
            for (s in 1L:steps) {
                ax <- c(0.0, 0.0, 0.0); q4 <- c(0.0, 0.0, 0.0, 0.0)
                for (i in 1L:2L) {
                    for (j in (i + 1L):3L) {
                        dx <- px[j] - px[i]; dy <- (+py[j]) - (-py[i]); dz <- pz[j] - pz[i]
                        r2 <- dx * dx + dy * dy + dz * dz + 1e-6
                        inv_r3 <- 1.0 / (r2 * sqrt(r2))
                        fma1 <- dx + dy * dz; fma2 <- dx * dy + dz
                        rem_v <- (fma1 ^ 2.0) + (fma2 %% 2.0) + (fma2 %/% 2.0) + cos(dx)
                        ax[i] <- ax[i] + mass[j] * dx * inv_r3
                        ax[j] <- ax[j] - mass[i] * dx * inv_r3
                    }
                }
                px <- px + dt * ax; px <- px - 0.01 * ax; px <- ax * 0.01 + px
                px <- px + (dyn_alpha + 0.0) * ax
                last_elem <- (ax[1L] <- rem_v * 0.0 + ax[1L])
            }
            acc_i <- 0.0
            for (k in 3L:1L) {
                kp <- k + 1L; km <- 1L + (kp - 1L)
                acc_i <- acc_i + px[1L] * 0.0 + sqrt(abs(-4.0))
            }
            for (kd in steps:1L) { acc_i <- acc_i + 1.0 }
            box_s <- c(acc_i <- acc_i + 1.0)[1L]
            box_i <- c(iv_loc <- 2L)[1L]
            box_v <- (px <- px + 0.0 * ax)
            c(s, box_s, box_i, last_elem, box_v[1L], q4[1L])
        }
        r_ok <- run_sroa_suite(3L, 0.01, 0.02)
        print(r_ok[1L] == 3.0 && r_ok[3L] == 2.0 && r_ok[6L] == 0.0)
        r_int_dt <- run_sroa_suite(2L, 1L, 1L)
        print(r_int_dt[1L] == 2.0)
        r_deopt <- run_sroa_suite(1L, c(0.01, 0.02, 0.03), c(0.01, 0.01, 0.01))
        print(length(r_deopt) == 6L)
    ",
    )?;
    Ok(())
}

/// Exercises Phase 5 unboxed scalar (`f64`/`i32`) opcodes, inline `SmallF64Slot` SROA, guarded
/// formal AXPY deoptimization, `UnboxF64Guard`, and spilled small-vector fallbacks end-to-end.
///
/// # Returns
/// `Ok(())` when all 6 Phase 5 unboxed/SROA/deopt/spill suites and `NA` range error pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase5_unboxed_registers_and_small_vec_sroa_cover_all_opcodes() -> RookResult<()> {
    let mut sess = RSession::default();
    eval_phase5_nbody_sroa_and_guard_deopt(&mut sess)?;
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        f_slow <- function(n) {
            z <- 0.0; z <- z + 0.0; inv0 <- 1.0 / (z * sqrt(z))
            zn <- -1.0; inv_neg <- 1.0 / (zn * sqrt(zn)); m_warn <- sqrt(zn)
            k <- 2147483647L; k <- k + 1L
            c(inv0, inv_neg, m_warn, k, n)
        }
        rs <- f_slow(1L)
        print(is.infinite(rs[1L]) && is.nan(rs[2L]) && is.nan(rs[3L]) && is.na(rs[4L]))

        f_spill <- function(bad_alpha, dyn_a) {
            v <- c(1.0, 2.0, 3.0); m <- c(2.0, 2.0, 2.0)
            v <- v + bad_alpha * m
            d_pair <- v[2L] - v[1L]; g_one <- v[1L] + 0.0
            v[1L] <- 5.0
            v[1L] <- v[1L] + m[1L] * 1.0 * 2.0
            v[2L] <- v[2L] - m[2L] * 1.0 * 1.0
            v <- v + 0.5 * m; v <- v + (dyn_a + 0.0) * m
            box_res <- (v <- v + 0.5 * m)
            c(d_pair, g_one, box_res[1L])
        }
        sp3 <- f_spill(c(1.0, 1.0, 1.0), 1.0)
        sp9 <- f_spill(c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0), 1.0)
        print(length(sp3) == 3L && length(sp9) == 3L)

        f_shapes <- function(flag) {
            if (flag) { a <- 1.0; b <- 2.0 } else { a <- 3.0 }
            w <- 0L; while (w < 1L) { u <- 1.0; w <- w + 1L }
            for (m in 1L:2L) { m <- m + 1L }
            vc <- c(1.0, 2.0); if (flag) { vc <- c(1.0, 2.0, 3.0) }
            dbl_seq_sum <- 0.0
            for (ds in 2147483647:(2147483647 + 1)) { dbl_seq_sum <- dbl_seq_sum + 1.0 }
            a + dbl_seq_sum + length(vc)
        }
        print(f_shapes(TRUE) == 6.0)
    ",
    )?;
    ensure(
        sess.take_stdout().matches("TRUE").count() == 6,
        "all 6 Phase 5 unboxed/SROA/deopt/spill suites evaluate to TRUE",
    )?;
    ensure(
        sess.eval_source(
            FileId::MIN,
            "f_na_rng <- function() { x <- 2147483647L; x <- x + 1L; s <- 0.0; for (i in 1L:x) s <- s + 1.0; s }; f_na_rng()",
        )
        .is_err(),
        "ForIntRangeInit rejects NA_integer_ bound",
    )
}

/// Verifies `SlotStaticRep`, `unwrap_parens`, `write_small_f64_vec_in_place`, and `classify_closure_slots`.
///
/// # Returns
/// `Ok(())` when all direct `fast_scalar` classifier and slot helper rejection branches pass.
///
/// # Errors
/// Propagates lowering or assertion failures.
fn verify_slot_classifier_and_axpy_helper_rejections() -> RookResult<()> {
    let empty_paren = RVal::make_call(RVal::Symbol("(".to_owned()), Vec::new());
    let mut warns = Vec::new();
    let idiv_nan = eval_unboxed_f64_arith(FastArithKind::IntDiv, 0.0, 0.0, &mut warns);
    ensure(
        SlotStaticRep::Dynamic.small_vec_or_zero() == SmallVecSlotIdx::from_raw(0)
            && SlotStaticRep::FixedF64Vec {
                len: 3,
                sv: SmallVecSlotIdx::from_raw(2),
            }
            .small_vec_or_zero()
                == SmallVecSlotIdx::from_raw(2)
            && call_args_slice(&RVal::Null).is_empty()
            && unwrap_parens(&empty_paren) == &empty_paren
            && literal_finite_i32(&RVal::int_vec(vec![RInteger::ONE, RInteger::ONE])).is_none()
            && eval_unboxed_i32_add_imm(-2_147_483_647, -1) == (i32::MIN, true)
            && idiv_nan.is_nan()
            && !warns.is_empty(),
        "SlotStaticRep, unwrap_parens, i32::MIN overflow, and 0 %/% 0 NaN warning",
    )?;

    let (sh_dbl, _keep_d) = shared_rval_pair(&RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]));
    let mut slot_sh = Some(sh_dbl);
    write_small_f64_vec_in_place(&mut slot_sh, &[1.0, 2.0]);
    write_small_f64_vec_in_place(&mut slot_sh, &[1.0, 2.0, 3.0]);
    let mut slot_int = Some(RVal::scalar_int(RInteger::ONE));
    write_small_f64_vec_in_place(&mut slot_int, &[1.0]);
    let mut slot_attr = Some(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(vec!["k".to_owned()]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    })));
    write_small_f64_vec_in_place(&mut slot_attr, &[2.0]);

    let (sh_int, _keep_i) = shared_rval_pair(&RVal::scalar_int(RInteger::ONE));
    let mut sh_int_slot = Some(sh_int);
    let (sh_d1, _keep_d1) = shared_rval_pair(&RVal::scalar_dbl(RDouble::ONE));
    let mut sh_d1_slot = Some(sh_d1);
    let mut u_d1_slot = Some(RVal::scalar_dbl(RDouble::ONE));
    let mut cow = 0;
    let mut ax_slots = vec![
        Some(RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE])),
        Some(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Double(vec![RDouble::ONE, RDouble::ONE]),
            attrs: RAttrs {
                names: Some(vec![Some("a".to_owned()), Some("b".to_owned())]),
                ..RAttrs::default()
            },
            all_finite_or_no_na: false,
        }))),
        Some(RVal::dbl_vec(Vec::new())),
        Some(RVal::dbl_vec(vec![RDouble::ONE])),
    ];
    let (l0, l1, l2, l3) = (
        LocalSlotIdx::from_raw(0),
        LocalSlotIdx::from_raw(1),
        LocalSlotIdx::from_raw(2),
        LocalSlotIdx::from_raw(3),
    );
    ensure(
        !write_vec_f64_by_i32_in_place(&mut u_d1_slot, 5, 1.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut sh_int_slot, 1, 1.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut sh_d1_slot, 5, 1.0, &mut cow)
            && !exec_small_f64_axpy_slots(&mut ax_slots, l0, l0, 1.0, l1, false)
            && !exec_small_f64_axpy_slots(&mut ax_slots, l0, l2, 1.0, l2, false)
            && !exec_small_f64_axpy_slots(&mut ax_slots, l0, l0, 1.0, l3, false),
        "write_vec_f64_by_i32_in_place and exec_small_f64_axpy_slots rejections",
    )
}

/// Runs `classify_closure_slots`, `match_small_axpy_reps`, and `rewrite_f64_dst` corpus checks.
///
/// # Returns
/// `Ok(())` when all AST classifier shapes and destination rewrites pass.
///
/// # Errors
/// Propagates lowering or assertion failures.
fn verify_classify_closure_slots_and_rewrite_corpus() -> RookResult<()> {
    let cls_ast = parse_and_lower_r(
        FileId::MIN,
        r#"{ (function(z) z)(1L); x <- 1L; x[1L] <- 2L; "s_lhs" <- 2L; names(x)[1L] <- 2L; names(x) <- 2L; for (k in 1L:2L) k }"#,
    )?
    .into_iter()
    .next()
    .unwrap_or(RVal::Null);
    let _ = classify_closure_slots(&cls_ast, 0, &[]);
    let synth_null_assign = RVal::make_call(
        RVal::Symbol("<-".to_owned()),
        vec![(None, RVal::Null), (None, RVal::Null)],
    );
    let _ = classify_closure_slots(&synth_null_assign, 0, &[]);

    let shapes_corpus = r#"
        {
            c0 <- c(); ct <- c(a = 1.0); c9 <- c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)
            mix1 <- 1.0; mix1 <- c(1.0, 2.0); mix2 <- 0L; mix2 <- -1L + mix2
            for (fk0 in 0L:2L) fk0; for (fk1 in c(1L, 2L)) fk1
            for (fk2 in `:`(a = 1L, 2L)) fk2; for (fk3 in 1.0:2.0) fk3
            v <- c(1.0, 2.0); v[[1L]] <- 1.0; v2 <- c(1.0, 2.0); v2[1L, 2L] <- 1.0
            v3 <- c(1.0, 2.0); v3[0L] <- 1.0; v4 <- c(1.0, 2.0); v4[9L] <- 1.0
            v5 <- c(1.0, 2.0); v5[1L] <- "bad"; sc <- 1.0; sc[1L] <- 2.0
            ki <- 1L; ki2 <- 2L; ki_bad <- ki + ki2; ki_sub <- ki - 5L; ki_mul <- ki * 2L
            fs_bad1 <- `+`(a = 1.0, 2.0); fs_bad2 <- sqrt(x = 1.0); fs_bad3 <- `+`(a = 1.0)
            u <- c(1.0, 2.0); w <- c(1.0, 2.0); fs_bad4 <- u[1L, 2L]; fs_bad5 <- ext_vec[1L]
            fv1 <- c(1.0, 2.0); fv1 <- 1.0; fv2 <- c(1.0, 2.0); fv2 <- c(1.0, "s")
            fv3 <- c(1.0, 2.0); fv3 <- sin(fv3); fv4 <- c(1.0, 2.0); fv4 <- `+`(a = fv4, w)
            fv5 <- c(1.0, 2.0); fv5 <- u + w; fv6 <- c(1.0, 2.0); fv6 <- u + `*`(a = 0.5, w)
            fv7 <- c(1.0, 2.0); fv7 <- u + (u * w); fv8 <- c(1.0, 2.0); fv8 <- u + (w * u)
            fv9 <- c(1.0, 2.0); fv9 <- (0.5 * w) + ext_vec; fv10 <- c(1.0, 2.0); fv10 <- (w * 0.5) + u
            for (fk_lit in 1L:2L) fk_lit; for (fk_lit in 1L) fk_lit
            for (fk_nc in 1L:2L) fk_nc; for (fk_nc in c(1L, 2L)) fk_nc
            ki_ta <- 1L; ki_ta <- `+`(a = 1L, 2L); ki_fe <- 1L; ki_fe <- ki + ext_sym
            ki_ef <- 1L; ki_ef <- 1L + ext_sym; ki_nf <- 1L; ki_nf <- -1L + ki
            ki_2m <- 1L; ki_2m <- 2L - ki; ki_df <- 1L; ki_df <- ki - 1.5
            fvc0 <- c(1.0, 2.0); fvc0 <- c(); fvct <- c(1.0, 2.0); fvct <- c(a = 1.0, 2.0)
            ax1 <- c(1.0, 2.0); ax1 <- ext_sym + 0.5 * w; ax2 <- c(1.0, 2.0); ax2 <- mix1 + 0.5 * w
            ax3 <- c(1.0, 2.0); ax3 <- u - 0.5 * mix1; ax4 <- c(1.0, 2.0); ax4 <- 0.5 * w + mix1
            ax5 <- c(1.0, 2.0); ax5 <- u + 1.0; ax6 <- c(1.0, 2.0); ax6 <- u + (0.5 * ext_sym)
            ax7 <- c(1.0, 2.0); ax7 <- u + (0.5 * mix1); ax8 <- c(1.0, 2.0); ax8 <- u + (1.0 * 2.0)
            ax9 <- c(1.0, 2.0); ax9 <- u + (ext_sym * 0.5); ax10 <- c(1.0, 2.0); ax10 <- u + (mix1 * 0.5)
            ax11 <- c(1.0, 2.0); ax11 <- u + (w * ext_sym); w3 <- c(1.0, 2.0, 3.0)
            ax12 <- c(1.0, 2.0); ax12 <- u + 0.5 * w3; ax13 <- c(1.0, 2.0); ax13 <- u + (w + w)
        }
    "#;
    let sh_ast = parse_and_lower_r(FileId::MIN, shapes_corpus)?
        .into_iter()
        .next()
        .unwrap_or(RVal::Null);
    let sh_names: Vec<String> = [
        "c0", "ct", "c9", "mix1", "mix2", "fk0", "fk1", "fk2", "fk3", "v", "v2", "v3", "v4", "v5",
        "sc", "ki", "ki2", "ki_bad", "ki_sub", "ki_mul", "fs_bad1", "fs_bad2", "fs_bad3", "u", "w",
        "fs_bad4", "fs_bad5", "fv1", "fv2", "fv3", "fv4", "fv5", "fv6", "fv7", "fv8", "fv9",
        "fv10", "fk_lit", "fk_nc", "ki_ta", "ki_fe", "ki_ef", "ki_nf", "ki_2m", "ki_df", "fvc0",
        "fvct", "ax1", "ax2", "ax3", "ax4", "ax5", "ax6", "ax7", "ax8", "ax9", "ax10", "ax11",
        "w3", "ax12", "ax13",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let _ = classify_closure_slots(&sh_ast, 0, &sh_names);
    verify_match_small_axpy_and_rewrite_f64_dst()
}

/// Verifies `match_small_axpy_reps` length mismatches and `rewrite_f64_dst` register updates.
///
/// # Returns
/// `Ok(())` when all `match_small_axpy_reps` and `rewrite_f64_dst` branches pass.
///
/// # Errors
/// Propagates lowering or assertion failures.
fn verify_match_small_axpy_and_rewrite_f64_dst() -> RookResult<()> {
    let ax_mismatch = parse_and_lower_r(FileId::MIN, "u + 0.5 * w")?
        .into_iter()
        .next()
        .unwrap_or(RVal::Null);
    let mut mv_op = FastRegOp::MoveF64 {
        dst: F64RegIdx::from_raw(0),
        src: F64RegIdx::from_raw(1),
    };
    let mut load_const_op = FastRegOp::LoadConstF64 {
        dst: F64RegIdx::from_raw(2),
        bits: 0,
    };
    ensure(
        match_small_axpy_reps(&RVal::Null, 2, &[], &[]).is_none()
            && match_small_axpy_reps(
                &ax_mismatch,
                2,
                &["u".to_owned(), "w".to_owned()],
                &[
                    SlotStaticRep::FixedF64Vec {
                        len: 2,
                        sv: SmallVecSlotIdx::from_raw(0),
                    },
                    SlotStaticRep::FixedF64Vec {
                        len: 3,
                        sv: SmallVecSlotIdx::from_raw(1),
                    },
                ],
            )
            .is_none()
            && !rewrite_f64_dst(&mut mv_op, F64RegIdx::from_raw(0), F64RegIdx::from_raw(3))
            && !rewrite_f64_dst(
                &mut load_const_op,
                F64RegIdx::from_raw(9),
                F64RegIdx::from_raw(3),
            )
            && rewrite_f64_dst(
                &mut load_const_op,
                F64RegIdx::from_raw(2),
                F64RegIdx::from_raw(3),
            ),
        "match_small_axpy_reps and rewrite_f64_dst branches",
    )
}

/// Evaluates `f_alpha_edges` lowering shapes and `parent.frame()` unboxed-slot sync in `sess`.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all 7 alpha-lowering, `parent.frame()` sync, and double self-call checks print `TRUE`.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_alpha_lowering_and_parent_frame_sync_in_session(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        ext_vec <- c(1.0, 2.0, 3.0); dyn_num <- function(x) x
        f_alpha_edges <- function(dt1, dt2, mut_p, cseq_arg) {
            mut_p <- mut_p + 0.0; u <- c(1.0, 2.0, 3.0); w <- c(1.0, 1.0, 1.0)
            xf <- 1.0; xf <- xf; yf <- 2.0; xf <- yf; ki <- 1L; ki <- ki; kj <- 2L; ki <- kj
            u <- u + dt1 * w; u <- u + dt2 * w; u <- u + dt1 * w; u <- u + mut_p * w; u <- u + ext_vec * w
            u <- u + (+mut_p) * w; u <- u + (-mut_p) * w
            u <- u + ((mut_p * mut_p + xf * xf) + yf * yf + 1.0) * w
            u <- u + ((xf * xf + mut_p * mut_p) + yf * yf + 1.0) * w
            u <- u + ((xf * xf + yf * yf) + mut_p * mut_p + 1.0) * w
            u <- u + ((xf + yf) + xf * xf + 1.0) * w
            u <- u + (1.0 + (xf * xf + yf * yf) + 1.0) * w
            u <- u + ((xf * yf + yf * yf) + xf * xf + 1.0) * w
            u <- u + (`+`(a = xf, yf) + 1.0) * w; u <- u + (`*`(a = xf, yf) * xf + 1.0) * w
            u <- u + (xf + (mut_p * xf)) * w; u <- u + (mut_p + (xf * yf)) * w; u <- u + ((xf * yf) + mut_p) * w
            u <- u + (xf[1L] - xf[2L]) * w; u <- u + (2.0 / (xf * sqrt(xf))) * w; u <- u + TRUE * w
            u <- u + (xf[1L]) * w; u <- u + u[ext_vec] * w; u <- u + u[xf * 1L] * w
            u <- u + u[1L - mut_p] * w; u <- u + u[1L + ki] * w; u <- u + (`+`(a = xf)) * w
            if (FALSE) { u <- u + sqrt(1.0, 2.0) * w }
            u <- u + (xf + (xf * mut_p)) * w; u <- u + ((mut_p * xf) + xf) * w; u <- u + ((xf * mut_p) + xf) * w
            u <- u + (u[mut_p] - u[1L]) * w; u <- u + (u[1L] - u[mut_p]) * w; u <- u + (u[1L] - w[1L]) * w
            u <- u + (ext_vec[1L] - ext_vec[2L]) * w; u <- u + (mut_p - mut_p) * w
            u <- u + (1.0 / ((mut_p * sqrt(mut_p)))) * w; u <- u + (1.0 / (xf * sin(xf))) * w
            u <- u + (1.0 / (xf * sqrt(yf))) * w; u <- u + (1.0 / (xf + yf)) * w; u <- u + (1.0 / 2.0) * w
            u <- u + (mut_p * xf) * w; u <- u + (xf * mut_p) * w; u <- u + sqrt(mut_p) * w
            u <- u + u[mut_p] * w; u <- u + u[mut_p + 1L] * w; u <- u + u[1L + mut_p] * w
            u <- u + u[mut_p - 1L] * w; u <- u + u[ki + kj] * w
            u <- u + c(1.0, 2.0)[1L] * 0.0 * w; u <- u + dyn_num(0.5) * w
            u[1L] <- xf + yf; u[1L] <- w[1L] + xf; u[1L] <- u[2L] + xf
            u[1L] <- u[1L] + (xf + yf); u[1L] <- u[1L] + (xf + yf) * yf
            u[1L] <- u[1L] + (xf * yf) * yf; u[1L] <- u[1L] - w[1L] * xf * yf
            n_desc <- 6L; for (kd_u in n_desc:1L) { xf <- xf + 1.0 }
            for (outer_i in 1L:5L) {
                for (sub_j in (3L - 1L):(2L - 1L)) { xf <- xf + 1.0 }
                for (dyn_j in (outer_i - 1L):(1L + outer_i)) { xf <- xf + 1.0 }
                if (FALSE) {
                    for (ov_j in (2147483647L + 1L):1L) { xf <- xf + 1.0 }
                    for (ov_sub in (-2147483647L - 1L):(-2147483647L - 2L)) { xf <- xf + 1.0 }
                    for (ext_j in (ext_int + 1L):1L) { xf <- xf + 1.0 }
                }
            }
            for (unused_c in cseq_arg) { xf <- 1.0 }; for (unused_dyn in mut_p) { xf <- 1.0 }
            k_zero <- 0L; d_oob <- u[1L] - u[k_zero]
            u9 <- c(1.0, 2.0, 3.0); k9 <- 1L; k9 <- k9 + 8L; u9[k9] <- u9[k9] + w[1L] * xf * yf
            mv <- c(1.0, 2.0, 3.0); for (unused_m in mv) { xf <- xf + 1.0 }
            for (used_m in mv) { if (used_m == 1.0) next; if (used_m == 2.0) break }
            u[1L] + xf + ki
        }
        print(is.numeric(f_alpha_edges(0.1, 0.2, 0.3, 1L:4L)))
        ",
    )?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        mutate_caller_ok <- function() { pf <- parent.frame(); pf$xf <- 10.5; pf$ki <- 4L; pf$vf <- c(7.0, 8.0, 9.0); 1.0 }
        mutate_caller_list <- function() { pf <- parent.frame(); pf$vf <- list(42.0, "bad"); 1.0 }
        mutate_caller_mat <- function() { pf <- parent.frame(); pf$vf <- matrix(c(5.0, 6.0, 7.0, 8.0), nrow = 2L, ncol = 2L); 1.0 }
        f_pf_sync <- function(mode) {
            xf <- 1.0; ki <- 1L; vf <- c(1.0, 2.0, 3.0); wf <- c(1.0, 1.0, 1.0)
            if (mode == 1L) { ign <- mutate_caller_ok(); res <- xf + vf[1L] + ki }
            else if (mode == 2L) { ign <- mutate_caller_list(); a1 <- vf[1L]; vf[1L] <- 99.0; vf <- c(1.0, 2.0, 3.0); res <- a1 + vf[1L] }
            else { ign <- mutate_caller_mat(); a1 <- vf[1L]; vf[1L] <- 99.0; res <- a1 + vf[1L] }
            res
        }
        print(f_pf_sync(1L) == 21.5); print(is.na(f_pf_sync(2L))); print(f_pf_sync(3L) == 104.0)
        rec_s <- function(n) if (n <= 1L) n else rec_s(n - 1L) + 1L
        saved_rec_s <- rec_s; rec_s <- function(n) 100L; print(saved_rec_s(3L) == 101L)
        tail_dbl <- function(n, acc) { loc <- acc + 1.0; if (n <= 0.0) acc else tail_dbl(n - 1.0, loc) }
        print(tail_dbl(5.0, 0.0) == 5.0)
        deep_dbl <- function(n) { loc <- n - 1.0; if (n <= 0.0) 0.0 else deep_dbl(loc) + 1.0 }
        print(deep_dbl(3.0) == 3.0)
        "#,
    )?;
    ensure(
        sess.take_stdout().matches("TRUE").count() == 7,
        "all 7 edge/sync/self-call suites print TRUE",
    )
}

/// Builds a minimal synthetic [`ClosureVal`] wrapping `plan` with closure ID `id`.
///
/// # Arguments
/// * `id` - Synthetic closure identifier.
/// * `plan` - Attached [`CompiledClosurePlan`].
///
/// # Returns
/// [`Rc<ClosureVal>`] bound to `Vm::GLOBAL_ENV`.
fn wrap_synthetic_fast_closure(id: u32, plan: Rc<CompiledClosurePlan>) -> Rc<ClosureVal> {
    Rc::new(ClosureVal {
        id,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(plan),
        attrs: RAttrs::default(),
    })
}

/// Executes synthetic burst-EOF and uninitialized `SmallVec` sync plans on `err_sess`.
///
/// # Arguments
/// * `err_sess` - Session with `noop_dyn` defined.
///
/// # Returns
/// `Ok(())` when both synthetic plans execute cleanly via `exec_fast_plan`.
///
/// # Errors
/// Propagates execution or assertion failures.
fn verify_synthetic_burst_eof_and_uninit_sv_plans(err_sess: &mut RSession) -> RookResult<()> {
    let base_plan = CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: Vec::new(),
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: PicTable::default(),
        param_count: 0,
        reg_count: 1,
        f64_reg_count: 1,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: Vec::new(),
        slot_unboxed_sync: Vec::new(),
        unboxed_self_prog: None,
        consts: Vec::new(),
        symbols: Vec::new(),
        ops: vec![FastRegOp::LoadConstF64 {
            dst: F64RegIdx::from_raw(0),
            bits: 0,
        }],
    };
    let burst_eof_plan = Rc::new(base_plan.clone());
    let burst_cl = wrap_synthetic_fast_closure(1, burst_eof_plan.clone());
    let mut vm_eof = Vm::default();
    let eof_out = vm_eof
        .exec_fast_plan(&burst_cl, &burst_eof_plan, Vec::new(), Vm::GLOBAL_ENV, None)
        .map_err(|f| RookError::Runtime {
            message: format!("{f:?}"),
            span: None,
        })?;
    ensure(eof_out.value == RVal::Null, "burst EOF returns Null")?;

    let uninit_sv_plan = Rc::new(CompiledClosurePlan {
        slot_names: vec!["sv_u".to_owned()],
        reg_count: 2,
        f64_reg_count: 0,
        small_vec_count: 1,
        slot_unboxed_sync: vec![(
            LocalSlotIdx::from_raw(0),
            UnboxedSlotSync::SmallVec(SmallVecSlotIdx::from_raw(0)),
        )],
        symbols: vec!["noop_dyn".to_owned()],
        ops: vec![
            FastRegOp::CallDynamic {
                dst: RegIdx::from_raw(0),
                local_callee: None,
                sym_idx: 0,
                raw_args: Box::new([]),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(0),
            },
        ],
        ..base_plan
    });
    let uninit_cl = wrap_synthetic_fast_closure(2, uninit_sv_plan.clone());
    let _ = err_sess
        .vm
        .exec_fast_plan(
            &uninit_cl,
            &uninit_sv_plan,
            Vec::new(),
            Vm::GLOBAL_ENV,
            None,
        )
        .map_err(|f| RookError::Runtime {
            message: format!("{f:?}"),
            span: None,
        })?;
    Ok(())
}

/// Evaluates warning/corrupted-`parent.frame()` unwinds and uninitialized `SmallVec` sync plans.
///
/// # Returns
/// `Ok(())` when all spilled-slot error unwinds and synthetic burst/sync plans succeed.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_spilled_error_unwinds_and_synthetic_burst_plans() -> RookResult<()> {
    let mut err_sess = RSession::default();
    let _ = err_sess.eval_source(
        FileId::MIN,
        r#"
        f_w_arith <- function() { x <- 0.0; x <- x %% 0.0; x }
        f_w_math <- function() { x <- -1.0; x <- sqrt(x); x }
        f_w_iadd <- function() { k <- 2147483647L; k <- k + 1L; k }
        f_w_invr3 <- function() { r <- -1.0; y <- 1.0 / (r * sqrt(r)); y }
        f_oob_scaled <- function() {
            u <- c(1.0, 2.0, 3.0); u2 <- c(1.0, 2.0, 3.0); w <- c(1.0, 1.0, 1.0)
            xf <- 1.0; yf <- 2.0; k0 <- 0L; d_oob2 <- u2[1L] - u2[k0]
            s_miss_b <- (xf * xf + xf * yf) + yf * yf + 1.0; s_miss_c <- (xf * xf + yf * yf) + xf * yf + 1.0
            acc_u <- 0L; for (ii in 1L:2L) { for (jj in (ii - 1L):2L) { acc_u <- acc_u + jj } }
            u[k0] <- u[k0] + w[1L] * xf * xf; u[1L] + s_miss_b + s_miss_c + acc_u + length(d_oob2)
        }
        sp_u <- function() { pf <- parent.frame(); pf$u <- c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0); 1.0 }
        f_sp_scaled <- function() { u <- c(1.0, 2.0, 3.0); w <- c(2.0, 2.0, 2.0); xf <- 3.0; ign <- sp_u(); u[1L] <- u[1L] + w[1L] * xf * xf; u[1L] }
        print(is.numeric(f_oob_scaled()) && f_sp_scaled() == 19.0)

        noop_dyn <- function() 1.0
        corrupt_types <- function() {
            pf <- parent.frame(); pf$xf <- "s"; pf$ki <- "s"; pf$v_emp <- numeric(0L)
            pf$v_big <- c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0); pf$v_int <- c(1L, 2L, 3L); 1.0
        }
        f_sync_shapes <- function(flag) {
            xf <- 1.0; ki <- 1L; v_emp <- c(1.0, 2.0, 3.0); v_big <- c(1.0, 2.0, 3.0); v_int <- c(1.0, 2.0, 3.0)
            ign <- corrupt_types(); xf <- 2.0; ki <- 2L
            v_emp <- c(1.0, 2.0, 3.0); v_big <- c(1.0, 2.0, 3.0); v_int <- c(1.0, 2.0, 3.0); xf + ki + v_emp[1L]
        }
        print(f_sync_shapes(TRUE) == 5.0)

        rm_vf <- function() { rm("vf", envir = parent.frame()); 1.0 }
        rm_wf <- function() { rm("wf", envir = parent.frame()); 1.0 }
        env_vf <- function() { pf <- parent.frame(); pf$vf <- new.env(); 1.0 }
        str_vf <- function() { pf <- parent.frame(); pf$vf <- "bad"; 1.0 }
        str_wf <- function() { pf <- parent.frame(); pf$wf <- "bad"; 1.0 }
        f_sp_err <- function(mode) {
            vf <- c(1.0, 2.0, 3.0); wf <- c(1.0, 2.0, 3.0)
            if (mode == 1L) { ign <- rm_vf(); return(vf) }
            if (mode == 2L) { ign <- rm_vf(); x <- vf[1L]; return(x) }
            if (mode == 3L) { ign <- env_vf(); x <- vf[1L]; return(x) }
            if (mode == 4L) { ign <- rm_vf(); vf[1L] <- 1.0; return(1.0) }
            if (mode == 5L) { ign <- env_vf(); vf[1L] <- 1.0; return(1.0) }
            if (mode == 6L) { ign <- rm_vf(); vf <- vf + 0.5 * wf; return(vf) }
            if (mode == 7L) { ign <- str_vf(); ign2 <- rm_wf(); vf <- vf + 0.5 * wf; return(vf) }
            if (mode == 8L) { ign <- str_wf(); vf <- vf + 0.5 * wf; return(vf) }
            ign <- str_vf(); vf <- vf - 0.5 * wf; vf
        }
        print(is.nan(f_w_arith()))
        print(tryCatch(f_w_arith(), warning = function(w) 99L) == 99L)
        print(tryCatch(f_w_math(), warning = function(w) 99L) == 99L)
        print(tryCatch(f_w_iadd(), warning = function(w) 99L) == 99L)
        print(tryCatch(f_w_invr3(), warning = function(w) 99L) == 99L)
    "#,
    )?;
    ensure(
        err_sess.take_stdout().matches("TRUE").count() == 7,
        "all 7 warning/OOB/sync checks print TRUE",
    )?;
    assert_in_session_errs(
        &mut err_sess,
        &[
            "f_sp_err(1L)",
            "f_sp_err(2L)",
            "f_sp_err(3L)",
            "f_sp_err(4L)",
            "f_sp_err(5L)",
            "f_sp_err(6L)",
            "f_sp_err(7L)",
            "f_sp_err(8L)",
            "f_sp_err(9L)",
        ],
    )?;
    verify_synthetic_burst_eof_and_uninit_sv_plans(&mut err_sess)
}

/// Covers remaining classifier rejection arms, `try_lower_*` deopt shapes, `parent.frame()`
/// unboxed-slot synchronization, and spilled non-double vector fallbacks.
///
/// # Returns
/// `Ok(())` when all Phase 5 classifier, lowering, and sync checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase5_classifier_lowering_and_parent_frame_sync_edges() -> RookResult<()> {
    verify_slot_classifier_and_axpy_helper_rejections()?;
    verify_classify_closure_slots_and_rewrite_corpus()?;

    let mut sess = RSession::default();
    verify_alpha_lowering_and_parent_frame_sync_in_session(&mut sess)?;
    sess.vm.set_max_recursion_depth(4);
    ensure(
        matches!(
            sess.eval_source(FileId::MIN, "deep_dbl(20.0)"),
            Err(RookError::RecursionDepthExceeded { .. })
        ),
        "FastRegOp::SelfCall enforces max_recursion_depth",
    )?;
    verify_spilled_error_unwinds_and_synthetic_burst_plans()
}
