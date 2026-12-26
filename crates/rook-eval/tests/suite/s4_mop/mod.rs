// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 10 integration test suite for the `methods::` S4 MOP, `ReferenceClasses`, and 29 internal generics.

/// `ReferenceClasses` (`setRefClass`), `R6` lexical OOP, 29 internal generics, and `?` region coverage.
///
mod refclasses_internal_generics;
/// S4 classes, virtual unions, validity, coercion DAG, multiple dispatch, group generics, and `setOldClass`.
///
mod s4_classes_dispatch;

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::RVal;

/// Evaluates `src` in `sess` and asserts `TRUE` as the final expression result.
///
/// # Arguments
/// * `sess` - Active `RSession`.
/// * `src` - R source script ending in a scalar boolean assertion.
///
/// # Returns
/// Captured stdout emitted during `src`.
///
/// # Errors
/// Propagates runtime errors or fails `ensure` when the result is not `TRUE`.
pub(super) fn eval_session_true(sess: &mut RSession, src: &str) -> RookResult<String> {
    let val = sess.eval_source(FileId::MIN, src)?;
    let out = sess.take_stdout();
    ensure(
        val.value == RVal::scalar_bool(true),
        &format!("expected TRUE, got {val:?}; stdout:\n{out}"),
    )?;
    Ok(out)
}

/// Asserts that every R snippet in `cases` fails in a fresh `RSession` with an error containing `needle`.
///
/// # Arguments
/// * `cases` - `(r_source, expected_error_substring)` pairs.
///
/// # Returns
/// `Ok(())` when every snippet raises a matching error.
///
/// # Errors
/// Returns an error via `ensure` if any snippet unexpectedly succeeds or mismatches `needle`.
pub(super) fn assert_r_errors(cases: &[(&str, &str)]) -> RookResult<()> {
    for &(code, needle) in cases {
        let mut sess = RSession::default();
        let Err(err) = sess.eval_source(FileId::MIN, code) else {
            return ensure(false, &format!("expected error `{needle}` for `{code}`"));
        };
        let msg = err.to_string();
        ensure(
            msg.contains(needle),
            &format!("expected `{needle}` in `{msg}` for `{code}`"),
        )?;
    }
    Ok(())
}

/// Asserts that every `(src, expected_sub)` pair fails when evaluated in `sess`.
///
/// # Arguments
/// * `sess` - Pre-populated `RSession`.
/// * `cases` - `(r_source, expected_error_substring)` pairs.
///
/// # Returns
/// `Ok(())` when every snippet raises a matching error in `sess`.
///
/// # Errors
/// Returns an error if any snippet succeeds or misses `expected_sub`.
pub(super) fn assert_session_errors(sess: &mut RSession, cases: &[(&str, &str)]) -> RookResult<()> {
    for &(src, expected_sub) in cases {
        match sess.eval_source(FileId::MIN, src) {
            Ok(out) => {
                return Err(RookError::ToolQualityGate {
                    tool: "s4_mop_tests",
                    message: format!("expected error for `{src}`, got {:?}", out.value),
                });
            }
            Err(err) => {
                let msg = err.to_string();
                ensure(
                    msg.contains(expected_sub),
                    &format!("expected `{expected_sub}` in `{msg}` for `{src}`"),
                )?;
            }
        }
    }
    Ok(())
}

/// Asserts that every snippet in `snippets` fails in `sess` with an error containing `expected_sub`.
///
/// # Arguments
/// * `sess` - Pre-populated `RSession`.
/// * `snippets` - Slice of R snippets expected to fail.
/// * `expected_sub` - Required diagnostic substring.
///
/// # Returns
/// `Ok(())` when every snippet fails with `expected_sub`.
///
/// # Errors
/// Returns an error if any snippet succeeds or misses `expected_sub`.
pub(super) fn assert_session_substr_errors(
    sess: &mut RSession,
    snippets: &[&str],
    expected_sub: &str,
) -> RookResult<()> {
    for &src in snippets {
        assert_session_errors(sess, &[(src, expected_sub)])?;
    }
    Ok(())
}
