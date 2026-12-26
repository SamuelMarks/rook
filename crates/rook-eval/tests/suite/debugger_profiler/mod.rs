// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated Phase 13.2 (`rook-eval::debugger`, `rook-eval::step_checkpoint`) and Phase 13.3
//! (`rook-eval::profiler`) integration and 100% branch-coverage test suite.

/// Interactive `browser()`, `debug`/`debugonce`, and non-blocking `step_checkpoint` probe tests.
mod debugger_step_tests;
/// `trace`/`untrace`/`traceback`/`recover`, `Rprof`/`summaryRprof`, `Rprofmem`, and `tracemem` tests.
mod profiler_tracemem_tests;

use rook_core::FileId;
use rook_error::{RookError, RookResult};
use rook_eval::{
    NonBlockingStepProbe, RSession, StepYieldReason, StepYieldRule,
    hooks_srcref::parse_and_lower_r_with_srcref,
    temporal::{ClockSnapshot, FixedClockAdapter},
};
use std::collections::BTreeSet;

/// Asserts `cond`, returning [`RookError::ToolQualityGate`] when `false`.
///
/// # Arguments
/// * `cond` - Boolean invariant expected to hold.
/// * `msg` - Failure explanation.
///
/// # Returns
/// `Ok(())` when `cond` is `true`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] when `cond` is `false`.
pub(super) fn ensure(cond: bool, msg: &str) -> RookResult<()> {
    if cond {
        Ok(())
    } else {
        Err(RookError::ToolQualityGate {
            tool: "debugger_profiler_tests",
            message: msg.to_owned(),
        })
    }
}

/// Verifies that every R snippet in `cases` fails when evaluated in `sess`.
///
/// # Arguments
/// * `sess` - Active [`RSession`] in which to evaluate each snippet.
/// * `cases` - Slice of R expressions expected to produce an error.
///
/// # Returns
/// `Ok(())` when every snippet returns `Err(_)`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if any snippet unexpectedly succeeds.
pub(super) fn assert_session_errs(sess: &mut RSession, cases: &[&str]) -> RookResult<()> {
    for &snippet in cases {
        ensure(sess.eval_source(FileId::MIN, snippet).is_err(), snippet)?;
    }
    Ok(())
}

/// Creates an in-memory [`RSession`] configured with a deterministic 5ms [`FixedClockAdapter`].
///
/// # Returns
/// Deterministically clocked [`RSession`] for profiler sampling tests.
pub(super) fn make_fixed_clock_session() -> RSession {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    sess.vm.clock = Box::new(FixedClockAdapter::new(
        ClockSnapshot {
            wall_epoch_seconds: 1_700_000_000.0,
            user_cpu_secs: 0.1,
            sys_cpu_secs: 0.01,
            elapsed_secs: 1.0,
        },
        0.005,
    ));
    sess
}

/// Runs `snippet` under a [`StepYieldRule::Continue`] probe with `fuel` and checks `FuelExhausted`.
///
/// # Arguments
/// * `snippet` - R loop snippet to lower with `srcref` and execute.
/// * `fuel` - Step fuel budget assigned to [`NonBlockingStepProbe`].
/// * `expect_yield` - Whether execution is expected to pause with [`StepYieldReason::FuelExhausted`].
///
/// # Returns
/// `Ok(())` when yield behavior and capture reason match `expect_yield`.
///
/// # Errors
/// Propagates lowering, evaluation, or invariant failures.
pub(super) fn run_loop_fuel_probe_case(
    snippet: &str,
    fuel: u64,
    expect_yield: bool,
) -> RookResult<()> {
    let mut loop_sess = RSession::with_in_memory_io(Vec::new());
    let (lstmts, lpin, lsrs) =
        parse_and_lower_r_with_srcref(&mut loop_sess.vm, FileId::MIN, "loop.R", snippet)?;
    loop_sess.vm.gc_pinned_rvals.push(lpin);
    loop_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::Continue,
        0,
        0,
        fuel,
    ));
    let mut yielded = false;
    for (st, sr) in lstmts.iter().zip(lsrs.iter()) {
        if loop_sess.eval_single_top_statement(st, Some(sr))?.is_none() {
            yielded = true;
            break;
        }
    }
    ensure(yielded == expect_yield, snippet)?;
    if expect_yield {
        let reason = loop_sess
            .vm
            .debugger
            .step_probe
            .as_ref()
            .and_then(|p| p.captured.as_ref())
            .map(|c| c.reason);
        ensure(
            reason == Some(StepYieldReason::FuelExhausted),
            "runaway loop halted with FuelExhausted",
        )?;
    }
    Ok(())
}
