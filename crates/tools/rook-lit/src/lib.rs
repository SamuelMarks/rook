// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust LLVM `lit` and `FileCheck` conformance harness (`rook-lit`).
//!
//! Provides directive parsing (`# RUN:`, `# XFAIL:`, `# CHECK*:`), `[[VAR:regex]]`
//! capture and `[[VAR]]` backreference matching, `%rook`/`%rook_fc1`/`%s`/`%t`
//! substitutions, and deterministic parallel execution via `rayon`.

/// `RUN:`, `XFAIL:`, and `CHECK*:` directive parser.
pub mod directives;
/// `FileCheck` assertion evaluator.
pub mod filecheck;
/// `[[VAR:regex]]` and `[[VAR]]` pattern compiler.
pub mod pattern;
/// Sandboxed parallel `lit` test runner.
pub mod runner;

pub use directives::{CheckDirective, CheckKind, LitTestSpec, parse_lit_directives};
pub use filecheck::verify_filecheck;
pub use pattern::{CompiledPattern, compile_pattern};
pub use runner::{
    ExecutionParallelism, LitConfig, LitOutcome, LitRunnerMode, LitSuiteReport,
    expand_substitutions, normalize_lit_output, run_internal_tokens, run_lit_file, run_lit_suite,
    split_and_chained_commands, tokenize_lit_argv,
};
