// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated core evaluator test suite (`rook-eval`) covering Domains 03–11 conformance,
//! AST lowering, arithmetic/coercion, formatting/deparsing, arrays/OOP/NSE, VM mark-sweep GC,
//! generational environment/promise handles, radix sort/hash match, and R 4.3–4.6 language features.

/// Synthetic dangling AST handle and oversized `CompactSeq` / warning-unwind tests.
mod ast_handles_unwinds;
/// Formatter, printer, deparser, extended array/linalg builtins, OOP, and direct Rust helper tests.
mod format_arrays_oop;
/// Phase 3 radix sort/order/hash match, generational ABA handles, and R 4.3–4.6 feature tests.
mod radix_r46_features;
/// Top-level session flows, arithmetic/math/reductions, coercions/attributes, and subset/VM edges.
mod session_arith_coerce;
/// Domain 03–11 `FileCheck` conformance suite smoke and full-pass verification.
mod smoke_eval_tests;
/// Environment/promise free-list pools, recursion stack limits, mark-sweep GC, and VM edge tests.
mod vm_gc_limits;

use rook_core::{FileId, RComplex, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::{AtomicStorage, CompactSeqMode, EvalOutput, ListBox, RAttrs, RVal, VecBox};
use rook_eval::vm::Vm;
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Evaluates `src` in a fresh [`RSession`] and returns `(EvalOutput, stdout)`.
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

/// Asserts that evaluating `src` in a fresh [`RSession`] returns `Err(_)`.
///
/// # Arguments
/// * `src` - Invalid or error-producing R snippet.
///
/// # Returns
/// `Ok(())` when `eval_source` fails as expected.
///
/// # Errors
/// Returns [`rook_error::RookError`] if `src` unexpectedly succeeded.
pub(super) fn assert_r_err(src: &str) -> RookResult<()> {
    let mut s = RSession::default();
    let res = s.eval_source(FileId::MIN, src);
    ensure(res.is_err(), &format!("expected R error for: {src}"))
}

/// Asserts that every snippet in `cases` fails in a fresh [`RSession`].
///
/// # Arguments
/// * `cases` - Slice of R expressions expected to produce errors.
///
/// # Returns
/// `Ok(())` when all expressions fail.
///
/// # Errors
/// Returns an error naming the first snippet that unexpectedly succeeded.
pub(super) fn assert_all_r_errs(cases: &[&str]) -> RookResult<()> {
    for &src in cases {
        assert_r_err(src)?;
    }
    Ok(())
}

/// Asserts that every snippet in `cases` fails when evaluated in `s`.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `cases` - Slice of R expressions expected to produce errors.
///
/// # Returns
/// `Ok(())` when all expressions fail.
///
/// # Errors
/// Returns an error listing any expressions that unexpectedly succeeded.
pub(super) fn assert_session_errs(s: &mut RSession, cases: &[&str]) -> RookResult<()> {
    let mut unexpected_ok = Vec::new();
    for &e_src in cases {
        if s.eval_source(FileId::MIN, e_src).is_ok() {
            unexpected_ok.push(e_src);
        }
    }
    ensure(
        unexpected_ok.is_empty(),
        &format!("unexpectedly succeeded: {unexpected_ok:?}"),
    )
}

/// Populates `s` with synthetic complex-edge and oversized `CompactSeq` globals.
///
/// # Arguments
/// * `s` - Target [`RSession`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates [`CompactSeqDesc`] construction errors.
fn bind_exhaust_seq_and_complex_globals(s: &mut RSession) -> RookResult<()> {
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "cplx_edge".to_owned(),
        RVal::cplx_vec(vec![
            RComplex {
                re: RDouble::ZERO,
                im: RDouble::NAN,
            },
            RComplex {
                re: RDouble::NAN,
                im: RDouble::NA,
            },
            RComplex {
                re: RDouble::NA,
                im: RDouble::NAN,
            },
            RComplex {
                re: RDouble::ZERO,
                im: RDouble::POS_INF,
            },
        ]),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "astro".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(1, 3_000_000_000)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i64_small".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i64_mat22".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(3_000_000_000, 3_000_000_003)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs {
                dim: Some(vec![2, 2]),
                ..RAttrs::default()
            }),
        ),
    );
    Ok(())
}

/// Builds an [`RSession`] pre-populated with synthetic edge globals for exhaustive VM tests.
///
/// # Returns
/// Configured [`RSession`] containing `bad_env`, `empty_cls`, `cplx_edge`, `astro`, `i64_*`, and list fixtures.
///
/// # Errors
/// Propagates [`CompactSeqDesc`] construction errors.
pub(super) fn build_exhaust_edge_session() -> RookResult<RSession> {
    let mut s = RSession::default();
    s.vm.set_var(999_999, "ignored".to_owned(), RVal::Null);
    s.vm.set_var(Vm::GLOBAL_ENV, "bad_env".to_owned(), RVal::Env(999_999));
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "empty_cls".to_owned(),
        RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Integer(vec![RInteger::ONE]),
            attrs: RAttrs {
                class: Some(Vec::new()),
                ..RAttrs::default()
            },
            all_finite_or_no_na: false,
        })),
    );
    bind_exhaust_seq_and_complex_globals(&mut s)?;
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "short_named_list".to_owned(),
        RVal::List(Rc::new(ListBox {
            elems: vec![
                RVal::scalar_int(RInteger::ONE),
                RVal::scalar_int(RInteger::ONE),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("only_first".to_owned())]),
                ..RAttrs::default()
            },
        })),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "msg_oob_list".to_owned(),
        RVal::List(Rc::new(ListBox {
            elems: Vec::new(),
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("message".to_owned())]),
                ..RAttrs::default()
            },
        })),
    );
    Ok(s)
}
