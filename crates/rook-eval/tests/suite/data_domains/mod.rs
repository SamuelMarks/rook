// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated data-domain evaluation test suite covering relational operations, temporal types,
//! string manipulation, character encodings, UCA collation, and regular-expression builtins.

/// Regular-expression builtin and LRU cache evaluation tests.
///
mod regex_builtins_tests;
/// Factor, `interaction`, `split`/`unsplit`, `tapply`, `by`, `ave`, and `aggregate` tests.
///
mod relational_factors_split;
/// Contingency table (`table`, `xtabs`, `ftable`), `merge`, `cut`, and `findInterval` tests.
///
mod relational_merge_tables;
/// String manipulation, `sprintf`, encoding tags, `iconv`, and UCA collation tests.
///
mod string_encoding_tests;
/// Calendar arithmetic, `ClockPort`, `Date`, `POSIXct`/`POSIXlt`, `strptime`, and IANA DST tests.
///
mod temporal_date_posix;
/// `difftime`, `units`, temporal `Ops`/`Math`/`Summary`/`c`/`mean`, and temporal error-branch tests.
///
mod temporal_format_ops;

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::{CompactSeqMode, EvalOutput, RAttrs, RVal};
use rook_eval::vm::Vm;
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Builds a 5-billion-element integer [`RVal::CompactSeq`] fixture for overflow/unwind tests.
///
/// # Returns
/// Compact integer sequence `1:5_000_000_000`.
///
/// # Errors
/// Propagates sequence-descriptor construction errors.
pub(super) fn make_astro_int_seq() -> RookResult<RVal> {
    Ok(RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    ))
}

/// Evaluates `src` in a fresh [`RSession`] and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R source code.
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

/// Evaluates `src` (returning a named `list` of `logical(1)` checks) and returns `(stdout, RSession)`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet returning a named `list` of scalar `TRUE` assertions.
///
/// # Returns
/// `(stdout, RSession)` after verifying all list elements equal `TRUE`.
///
/// # Errors
/// Returns an error naming the first check that did not evaluate to `TRUE`.
pub(super) fn assert_checks_session(src: &str) -> RookResult<(String, RSession)> {
    let mut session = RSession::default();
    let out = session.eval_source(FileId::MIN, src)?;
    let stdout = session.take_stdout();
    let RVal::List(lb) = &out.value else {
        return Err(RookError::ToolQualityGate {
            tool: "data_domains",
            message: format!("expected named list of checks, got {:?}", out.value),
        });
    };
    for (idx, item) in lb.elems.iter().enumerate() {
        let label = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(idx))
            .and_then(Option::as_deref)
            .unwrap_or("unnamed_check");
        ensure(
            *item == RVal::scalar_bool(true),
            &format!("check '{label}' (#{idx}) failed: got {item:?}"),
        )?;
    }
    Ok((stdout, session))
}

/// Evaluates `src` (returning a named `list` of `logical(1)` checks) and returns captured `stdout`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet returning a named `list` of scalar `TRUE` assertions.
///
/// # Returns
/// Captured `stdout` text.
///
/// # Errors
/// Returns an error naming the first check that did not evaluate to `TRUE`.
pub(super) fn assert_checks(src: &str) -> RookResult<String> {
    let (stdout, _) = assert_checks_session(src)?;
    Ok(stdout)
}

/// Evaluates `src` in a fresh [`RSession`] (with `astro` pre-bound) and asserts error substring `needle`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet expected to fail.
/// * `needle` - Required error message substring.
///
/// # Returns
/// `Ok(())` when the expected diagnostic is observed.
///
/// # Errors
/// Returns an error if `src` succeeds or its diagnostic misses `needle`.
pub(super) fn expect_err(src: &str, needle: &str) -> RookResult<()> {
    let mut s = RSession::default();
    let astro = make_astro_int_seq()?;
    s.vm.set_var(Vm::GLOBAL_ENV, "astro".to_owned(), astro);
    match s.eval_source(FileId::MIN, src) {
        Ok(val) => Err(RookError::ToolQualityGate {
            tool: "data_domains",
            message: format!(
                "expected error containing '{needle}' for `{src}`, got Ok({:?})",
                val.value
            ),
        }),
        Err(err) => {
            let msg = err.to_string();
            ensure(
                msg.contains(needle),
                &format!("expected '{needle}' in '{msg}' for `{src}`"),
            )
        }
    }
}

/// Evaluates every `(src, needle)` pair via [`expect_err`].
///
/// # Arguments
/// * `cases` - Slice of `(R snippet, expected error substring)` pairs.
///
/// # Returns
/// `Ok(())` when all cases fail with their expected diagnostics.
///
/// # Errors
/// Returns an error on the first case that succeeds or misses `needle`.
pub(super) fn expect_errs(cases: &[(&str, &str)]) -> RookResult<()> {
    for &(src, needle) in cases {
        expect_err(src, needle)?;
    }
    Ok(())
}

/// Evaluates every snippet in `snippets` via [`expect_err`] against a shared `needle`.
///
/// # Arguments
/// * `snippets` - Slice of R snippets expected to fail with `needle`.
/// * `needle` - Shared required error substring.
///
/// # Returns
/// `Ok(())` when every snippet fails with `needle`.
///
/// # Errors
/// Returns an error if any snippet succeeds or misses `needle`.
pub(super) fn expect_all_err_substr(snippets: &[&str], needle: &str) -> RookResult<()> {
    for &src in snippets {
        expect_err(src, needle)?;
    }
    Ok(())
}

/// Evaluates every snippet in `snippets` inside an existing [`RSession`] and asserts each errors.
///
/// # Arguments
/// * `sess` - Mutable [`RSession`] providing pre-populated fixtures.
/// * `snippets` - Slice of R snippets expected to return `Err(_)`.
///
/// # Returns
/// `Ok(())` when every snippet produces an evaluation error.
///
/// # Errors
/// Returns an error naming the first snippet that unexpectedly succeeds.
pub(super) fn expect_session_any_errs(sess: &mut RSession, snippets: &[&str]) -> RookResult<()> {
    for &bad_snippet in snippets {
        ensure(
            sess.eval_source(FileId::MIN, bad_snippet).is_err(),
            &format!("expected error for snippet: {bad_snippet}"),
        )?;
    }
    Ok(())
}
