// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 3.1 integration test suite for `rook-eval::dataframe`, COW mutations, and tabular NSE builtins.

/// `cbind`/`rbind`, `head`/`tail`, `sort_by`, deduplication, `print`/`format`/`str`/`summary`, NSE, and edge cases.
///
mod dataframe_combine_edges;
/// `RowNamesStorage`, million-row `O(1)` construction, `make.names`, `as.data.frame.*`, subsetting, and zero-copy COW.
///
mod dataframe_construct_subset;

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::EvalOutput;

/// Evaluates `src` in a fresh `RSession` and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet.
///
/// # Returns
/// `(EvalOutput, stdout)` tuple.
///
/// # Errors
/// Propagates evaluation errors.
pub(super) fn run_r(src: &str) -> RookResult<(EvalOutput, String)> {
    let mut s = RSession::default();
    let out = s.eval_source(FileId::MIN, src)?;
    let stdout = s.take_stdout();
    Ok((out, stdout))
}

/// Evaluates `src` and asserts that execution fails with an error message containing `needle`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet expected to fail.
/// * `needle` - Required error substring.
///
/// # Returns
/// Captured `RookError`.
///
/// # Errors
/// Returns an error if `src` unexpectedly succeeds or does not match `needle`.
pub(super) fn expect_err(src: &str, needle: &str) -> RookResult<RookError> {
    let mut s = RSession::default();
    match s.eval_source(FileId::MIN, src) {
        Ok(val) => Err(RookError::ToolQualityGate {
            tool: "dataframe_tests",
            message: format!(
                "expected error containing '{needle}', got Ok({:?})",
                val.value
            ),
        }),
        Err(err) => {
            let msg = err.to_string();
            ensure(
                msg.contains(needle),
                &format!("expected '{needle}' in '{msg}'"),
            )?;
            Ok(err)
        }
    }
}

/// Asserts that every `(src, needle)` pair fails in a fresh `RSession` with `needle`.
///
/// # Arguments
/// * `cases` - Slice of `(r_snippet, expected_error_substring)` pairs.
///
/// # Returns
/// `Ok(())` when every snippet fails as expected.
///
/// # Errors
/// Propagates the first mismatched case.
pub(super) fn expect_errs(cases: &[(&str, &str)]) -> RookResult<()> {
    for &(src, needle) in cases {
        let _ = expect_err(src, needle)?;
    }
    Ok(())
}

/// Asserts that every snippet in `snippets` fails when evaluated in `sess`.
///
/// # Arguments
/// * `sess` - Pre-populated `RSession`.
/// * `snippets` - Slice of R snippets expected to fail.
///
/// # Returns
/// `Ok(())` when every snippet raises an error.
///
/// # Errors
/// Fails via `ensure` if any snippet unexpectedly succeeds.
pub(super) fn expect_session_any_errs(sess: &mut RSession, snippets: &[&str]) -> RookResult<()> {
    for &bad_snippet in snippets {
        ensure(
            sess.eval_source(FileId::MIN, bad_snippet).is_err(),
            &format!("expected error for snippet: {bad_snippet}"),
        )?;
    }
    Ok(())
}
