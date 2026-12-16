// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive end-to-end and 100%-branch-coverage tests for Phase 14.1 (`rook doc` CLI in `crates/rook-driver/src/doc_cmd.rs`).

use rook_codegen::ClangToolDriver;
use rook_driver::{
    RookCommand, execute_doc_command, extract_verified_file_docs, generate_docs_for_target,
    parse_rook_args, run_rook_cli,
};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::help_rd::parse_rd_document;
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::PathBuf;

/// Failing [`Write`] implementation for testing `execute_doc_command` output stream errors.
struct FailingDocWriter;

impl Write for FailingDocWriter {
    /// Always fails with `BrokenPipe`.
    ///
    /// # Arguments
    /// * `_buf` - Unused byte slice.
    ///
    /// # Returns
    /// `Err(BrokenPipe)`.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "doc write failed",
        ))
    }

    /// Always fails with `BrokenPipe`.
    ///
    /// # Returns
    /// `Err(BrokenPipe)`.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "doc flush failed",
        ))
    }
}

/// Verifies `rook doc` CLI parsing, `.Rd` and Markdown generation across single `.R` files and R
/// packages, `rook-doc-check` compliance of generated `.Rd` files, and 100% `@param`/`@returns` enforcement.
#[test]
#[allow(clippy::too_many_lines)]
fn rook_doc_cli_rd_and_markdown_generation_and_coverage_enforcement() -> RookResult<()> {
    // 1. CLI argument parsing (`rook doc <target> [-o <dir>]` and all error branches)
    let cmd_file = parse_rook_args(&["rook".to_owned(), "doc".to_owned(), "script.R".to_owned()])?;
    ensure(
        cmd_file
            == RookCommand::Doc {
                target: PathBuf::from("script.R"),
                output: None,
            },
        "rook doc script.R",
    )?;
    let cmd_out = parse_rook_args(&[
        "rook".to_owned(),
        "doc".to_owned(),
        "-o".to_owned(),
        "out_docs".to_owned(),
        "pkg_dir".to_owned(),
    ])?;
    ensure(
        cmd_out
            == RookCommand::Doc {
                target: PathBuf::from("pkg_dir"),
                output: Some(PathBuf::from("out_docs")),
            },
        "rook doc -o out_docs pkg_dir",
    )?;
    for bad_cli in [
        &["rook", "doc"][..],
        &["rook", "doc", "-o"],
        &["rook", "doc", "--unknown"],
        &["rook", "doc", "a.R", "b.R"],
    ] {
        let vec_args: Vec<String> = bad_cli.iter().map(|&s| s.to_owned()).collect();
        ensure(
            parse_rook_args(&vec_args).is_err(),
            &format!("expected CLI error for {bad_cli:?}"),
        )?;
    }

    let tmp = std::env::temp_dir().join(format!("rook_phase14_doc_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(RookError::from)?;

    // 2. Single `.R` script with full Roxygen features (`@title`, `@description`, multi-line intro,
    //    `Named`, default `= 1L`, `...`, `..1`, `@returns`, `@return`, `@examples`, rightward `->`,
    //    special `{}`/`%` prose characters, non-function statements/assignments)
    let script_path = tmp.join("analytics.R");
    let script_src = r#"# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception

CONST_SCALE <- 100L
names_vec <- c(a = 1L)
names(names_vec) <- "b"
1L + 2L

#' Compute scaled {100%} weighted mean.
#'
#' Multiplies inputs by a configurable weight factor.
#' @param x Numeric input vector.
#' @param weight Positive scaling factor (100% default).
#' @param ... Forwarded optional parameters.
#' @returns Scaled numeric vector.
#' @export
#' @examples
#' scale_metric(c(1, 2, 3), weight = 2)
scale_metric <- function(x, weight = 1.0, ...) {
  x * weight
}

#' @title Explicit Title Helper
#' @description Explicit description paragraph.
#' @param ..1 First variadic positional slot.
#' @return Extracted first variadic value.
(function(..1) {
  ..1
}) -> extract_first_dot

#' Single-line summary only.
#' @param
#' @param orphan_only
#' @returns
#' @returns Constant integer 42L.
const_answer <- function() 42L
"#;
    fs::write(&script_path, script_src).map_err(RookError::from)?;

    // Run `rook doc analytics.R` to stdout (no `-o`) via `run_rook_cli`
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    let mut md_stdout = Vec::new();
    run_rook_cli(
        &[
            "rook".to_owned(),
            "doc".to_owned(),
            script_path.to_string_lossy().into_owned(),
        ],
        &clang,
        None,
        &mut empty_in,
        &mut md_stdout,
    )?;
    let md_str = String::from_utf8_lossy(&md_stdout);
    ensure(
        md_str.contains("# `analytics` API Reference")
            && md_str.contains("## `scale_metric`")
            && md_str.contains("## `extract_first_dot`")
            && md_str.contains("## `const_answer`"),
        "stdout Markdown output contains all 3 documented functions",
    )?;

    // Run `rook doc analytics.R -o <file_out_dir>` writing `.Rd` + `API.md`
    let file_out_dir = tmp.join("file_docs_out");
    let mut summary_out = Vec::new();
    run_rook_cli(
        &[
            "rook".to_owned(),
            "doc".to_owned(),
            script_path.to_string_lossy().into_owned(),
            "-o".to_owned(),
            file_out_dir.to_string_lossy().into_owned(),
        ],
        &clang,
        None,
        &mut empty_in,
        &mut summary_out,
    )?;
    ensure(
        file_out_dir.join("scale_metric.Rd").is_file() && file_out_dir.join("API.md").is_file(),
        "single-file -o wrote .Rd and API.md",
    )?;
    // Verify EVERY generated `.Rd` file carries the SPDX header and parses cleanly into `RdDocument`!
    for topic_stem in ["scale_metric", "extract_first_dot", "const_answer"] {
        let rd_p = file_out_dir.join(format!("{topic_stem}.Rd"));
        let rd_raw = fs::read_to_string(&rd_p).map_err(RookError::from)?;
        ensure(
            rd_raw.starts_with("% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception"),
            "generated .Rd has line-1 SPDX header",
        )?;
        let parsed = parse_rd_document(topic_stem, &rd_raw)?;
        ensure(parsed.name == topic_stem, "generated .Rd parses cleanly")?;
    }

    // Test writer failure branches (both with and without `-o`)
    let mut fail_w = FailingDocWriter;
    ensure(
        execute_doc_command(&script_path, None, &mut fail_w).is_err(),
        "stdout writer error",
    )?;
    ensure(
        execute_doc_command(&script_path, Some(&file_out_dir), &mut fail_w).is_err(),
        "summary writer error",
    )?;

    // 3. Package directory mode (both WITH `DESCRIPTION` and WITHOUT `DESCRIPTION`)
    let pkg_dir = tmp.join("cleanpkg_dir");
    fs::create_dir_all(pkg_dir.join("R")).map_err(RookError::from)?;
    fs::write(
        pkg_dir.join("DESCRIPTION"),
        "Package: cleanpkg\nVersion: 0.1.0\n",
    )
    .map_err(RookError::from)?;
    fs::write(
        pkg_dir.join("R/core.R"),
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n#' Add two values.\n#' @param a Left.\n#' @param b Right.\n#' @returns Sum.\nadd_two <- function(a, b) a + b\n",
    )
    .map_err(RookError::from)?;
    let mut pkg_out = Vec::new();
    execute_doc_command(&pkg_dir, None, &mut pkg_out)?;
    ensure(
        pkg_dir.join("man/add_two.Rd").is_file() && pkg_dir.join("API.md").is_file(),
        "package rook doc wrote man/add_two.Rd and API.md",
    )?;
    let pkg_rd = fs::read_to_string(pkg_dir.join("man/add_two.Rd")).map_err(RookError::from)?;
    let _ = parse_rd_document("add_two.Rd", &pkg_rd)?;

    // Package directory WITHOUT `DESCRIPTION` falls back to directory name
    let bare_pkg = tmp.join("barepkg");
    fs::create_dir_all(bare_pkg.join("R")).map_err(RookError::from)?;
    fs::write(
        bare_pkg.join("R/fn.R"),
        "#' Identity.\n#' @param x Input.\n#' @returns Input.\nid_fn <- function(x) x\n",
    )
    .map_err(RookError::from)?;
    let bare_rep = generate_docs_for_target(&bare_pkg)?;
    ensure(bare_rep.module_title == "barepkg", "fallback package title")?;

    // 4. All 100% doc-coverage enforcement failure branches + I/O error branches!
    for (label, bad_r) in [
        ("syntax_err", "f <- function(x {"),
        ("missing_docblock", "f <- function(x) x"),
        (
            "missing_title",
            "#' @param x Val.\n#' @returns Val.\nf <- function(x) x",
        ),
        (
            "missing_param",
            "#' Summary.\n#' @returns Val.\nf <- function(x) x",
        ),
        (
            "missing_returns",
            "#' Summary.\n#' @param x Val.\nf <- function(x) x",
        ),
    ] {
        let mut specs = Vec::new();
        ensure(
            extract_verified_file_docs(label, bad_r, &mut specs).is_err(),
            label,
        )?;
    }

    let empty_r = tmp.join("no_fns.R");
    fs::write(&empty_r, "x <- 42L\n").map_err(RookError::from)?;
    ensure(
        generate_docs_for_target(&empty_r).is_err(),
        "file with zero functions fails",
    )?;
    let undoc_r = tmp.join("undoc_fn.R");
    fs::write(&undoc_r, "f <- function(x) x\n").map_err(RookError::from)?;
    ensure(
        execute_doc_command(&undoc_r, None, &mut Vec::new()).is_err(),
        "execute_doc_command propagates single-file doc verification error",
    )?;
    ensure(
        generate_docs_for_target(&tmp.join("nonexistent.R")).is_err(),
        "nonexistent file fails",
    )?;

    let bad_r_pkg = tmp.join("badrpkg");
    fs::create_dir_all(bad_r_pkg.join("R")).map_err(RookError::from)?;
    fs::write(bad_r_pkg.join("R/bad.R"), "f <- function(x) x\n").map_err(RookError::from)?;
    ensure(
        generate_docs_for_target(&bad_r_pkg).is_err(),
        "package with undocumented function fails",
    )?;
    let unread_r_pkg = tmp.join("unreadpkg");
    fs::create_dir_all(unread_r_pkg.join("R/dir_as_file.R")).map_err(RookError::from)?;
    ensure(
        generate_docs_for_target(&unread_r_pkg).is_err(),
        "package with unreadable directory ending in .R fails",
    )?;

    let empty_pkg = tmp.join("emptypkg");
    fs::create_dir_all(empty_pkg.join("R")).map_err(RookError::from)?;
    ensure(
        generate_docs_for_target(&empty_pkg).is_err(),
        "package with empty R/ dir fails",
    )?;
    let no_r_pkg = tmp.join("norpkg");
    fs::create_dir_all(&no_r_pkg).map_err(RookError::from)?;
    ensure(
        generate_docs_for_target(&no_r_pkg).is_err(),
        "package without R/ dir fails",
    )?;

    // Destination path occupied by a regular file triggers `create_dir_all` error;
    // pre-creating directories at `<out>/scale_metric.Rd` and `<out2>/API.md` triggers `write_text_file` errors!
    ensure(
        execute_doc_command(&script_path, Some(&empty_r), &mut Vec::new()).is_err(),
        "output dir occupied by regular file fails",
    )?;
    let blocked_topic_out = tmp.join("blocked_topic_out");
    fs::create_dir_all(blocked_topic_out.join("scale_metric.Rd")).map_err(RookError::from)?;
    ensure(
        execute_doc_command(&script_path, Some(&blocked_topic_out), &mut Vec::new()).is_err(),
        "writing .Rd over directory fails",
    )?;
    let blocked_markdown_out = tmp.join("blocked_markdown_out");
    fs::create_dir_all(blocked_markdown_out.join("API.md")).map_err(RookError::from)?;
    ensure(
        execute_doc_command(&script_path, Some(&blocked_markdown_out), &mut Vec::new()).is_err(),
        "writing API.md over directory fails",
    )?;

    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}
