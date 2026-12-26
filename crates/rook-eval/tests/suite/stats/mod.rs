// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 5 statistical domain integration test suite (`PRNG`, distributions, numerics, `lm`/`glm`, `"htest"`).

/// Classical `"htest"` hypothesis tests, `kmeans` clustering, and model-diagnostic error edges.
///
mod htest_kmeans_edges;
/// Wilkinson-Rogers formulas, contrasts, `model.frame`/`model.matrix`, `lm`, and `IRLS` `glm` suites.
///
mod lm_glm_formulas;
/// Descriptive statistics, `dist`, `fft`/signal processing, quadrature, splines, and `optim`/`nlm`.
///
mod numerics_optim;
/// Deterministic `PRNG` engines, `sample`, special math functions, and all 20 `d/p/q/r` distributions.
///
mod prng_distributions;

use rook_core::FileId;
use rook_error::{RookError, RookResult};
use rook_eval::RSession;
use rook_eval::value::{EvalOutput, RVal};

/// Evaluates `src` in a fresh `RSession` and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R source snippet.
///
/// # Returns
/// `(EvalOutput, captured_stdout)`.
///
/// # Errors
/// Propagates lexical, parse, or runtime errors.
pub(super) fn run_r(src: &str) -> RookResult<(EvalOutput, String)> {
    let mut session = RSession::default();
    let out = session.eval_source(FileId::MIN, src)?;
    let stdout = session.take_stdout();
    Ok((out, stdout))
}

/// Evaluates `src` in `session` expecting a named `list` of `logical(1)` `TRUE` assertions.
///
/// # Arguments
/// * `session` - Mutable `RSession` preserving `.GlobalEnv` across multi-stage checks.
/// * `src` - UTF-8 R snippet returning a named `list` of boolean assertions.
///
/// # Returns
/// Captured stdout string emitted during `src`.
///
/// # Errors
/// Names the first failing check if any list element is not `TRUE`.
pub(super) fn assert_session_checks(session: &mut RSession, src: &str) -> RookResult<String> {
    let out = session.eval_source(FileId::MIN, src)?;
    let stdout = session.take_stdout();
    let RVal::List(lb) = &out.value else {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("expected RVal::List, got {:?}", out.value),
        });
    };
    let names = lb.attrs.names.clone().unwrap_or_default();
    for (idx, elem) in lb.elems.iter().enumerate() {
        if *elem != RVal::scalar_bool(true) {
            let nm = names
                .get(idx)
                .and_then(Option::as_deref)
                .unwrap_or("<unnamed>");
            return Err(RookError::ToolQualityGate {
                tool: "phase5_stats_tests",
                message: format!("check '{nm}' (#{idx}) failed: got {elem:?}"),
            });
        }
    }
    Ok(stdout)
}

/// Evaluates `src` in a fresh `RSession` expecting a named `list` of `logical(1)` `TRUE` assertions.
///
/// # Arguments
/// * `src` - UTF-8 R snippet returning a named `list` of boolean assertions.
///
/// # Returns
/// Captured stdout string.
///
/// # Errors
/// Names the first failing check if any element is not `TRUE`.
pub(super) fn assert_checks(src: &str) -> RookResult<String> {
    let mut session = RSession::default();
    assert_session_checks(&mut session, src)
}

/// Verifies that evaluating `src` fails with an error message containing `expected_substr`.
///
/// # Arguments
/// * `src` - R snippet expected to raise a runtime error.
/// * `expected_substr` - Substring expected in the error diagnostic.
///
/// # Returns
/// `Ok(())` when the expected error occurs.
///
/// # Errors
/// Fails if `src` succeeds or raises an unrelated error.
fn assert_err(src: &str, expected_substr: &str) -> RookResult<()> {
    let mut session = RSession::default();
    match session.eval_source(FileId::MIN, src) {
        Ok(val) => Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("expected error '{expected_substr}' for `{src}`, got {val:?}"),
        }),
        Err(err) => {
            let msg = err.to_string();
            if msg.contains(expected_substr) {
                Ok(())
            } else {
                Err(RookError::ToolQualityGate {
                    tool: "phase5_stats_tests",
                    message: format!("expected '{expected_substr}' in `{msg}` for `{src}`"),
                })
            }
        }
    }
}

/// Verifies that every `(code, expected_substr)` pair raises a matching runtime error.
///
/// # Arguments
/// * `cases` - Slice of `(r_snippet, expected_error_substring)` pairs.
///
/// # Returns
/// `Ok(())` when all cases fail with their expected substrings.
///
/// # Errors
/// Returns the first failing error assertion.
pub(super) fn assert_err_cases(cases: &[(&str, &str)]) -> RookResult<()> {
    for &(code, needle) in cases {
        assert_err(code, needle)?;
    }
    Ok(())
}

/// Verifies that every snippet in `snippets` fails with an error containing `expected_substr`.
///
/// # Arguments
/// * `snippets` - Slice of R snippets expected to fail with `expected_substr`.
/// * `expected_substr` - Required diagnostic substring.
///
/// # Returns
/// `Ok(())` when all snippets fail with `expected_substr`.
///
/// # Errors
/// Returns the first failing error assertion.
pub(super) fn assert_all_err_substr(snippets: &[&str], expected_substr: &str) -> RookResult<()> {
    for &code in snippets {
        assert_err(code, expected_substr)?;
    }
    Ok(())
}
