// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain test suite registry for `rook-driver`.

/// End-to-end `rook run`, AOT `rook build`, `.rookb`, C-ABI, and WASM tests.
///
mod aot_build_run_tests;
/// CLI parsing, `rook-fc1` emission, `check`, `fmt`, and `rook-lit` tests.
///
mod cli_pipeline_tests;
/// Clean-room `rook doc` `.Rd` and Markdown API documentation tests.
///
mod doc_cmd_tests;
/// Strongly-typed `rook lsp` `JSON-RPC` 2.0 protocol and capability tests.
///
mod lsp_tests;
/// Clean-room `rook pkg build | install | check | lock` CLI tests.
///
mod pkg_cli_tests;
/// Multi-line REPL completeness, `Tab` completion, and line editor tests.
///
mod repl_tests;
/// Clean-room `rook build-shlib` shared-object planner and `dyn.load` tests.
///
mod shlib_cli_tests;
