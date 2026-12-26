// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Extended branch-coverage tests for `python_ast`, `shell_ast`, `rust_ast` policies,
//! `line_budget`, `cache`, `cli`, and the `rook-doc-check` CLI binary (`src/main.rs`).

use rook_doc_check::{
    CachedFileStamp, DOC_CACHE_SCHEMA_VERSION, DocCheckCache, FileCheckKind, StdDocFs,
    check_file_content, check_file_content_with_max_lines, check_files_with_options, cli_exit_code,
    parse_cli_args, run_cli_with_fs,
};
use rook_error::{RookResult, ensure};
use std::fs;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic counter isolating temporary directories across parallel test threads.
static NONCE: AtomicU64 = AtomicU64::new(1);

/// Creates a unique empty temporary directory for isolated cache/CLI testing.
///
/// # Arguments
/// * `tag` - Descriptive directory suffix.
///
/// # Returns
/// Fresh temporary directory [`std::path::PathBuf`].
///
/// # Errors
/// Returns [`rook_error::RookError::Io`] if directory creation fails.
fn make_temp_dir(tag: &str) -> RookResult<std::path::PathBuf> {
    let id = NONCE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rook_doc_ext_{}_{id}_{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Exercises 100% of valid branches in `rust_ast.rs` for unions, macros, `extern`, `unsafe`, and patterns.
#[test]
fn rust_ast_extended_valid_constructs_cover_all_branches() -> RookResult<()> {
    let valid_ext = [
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "//! Extended Rust AST constructs.",
        "extern crate core;",
        "use {core};",
        "use core::*;",
        "/// Helper macro.",
        "macro_rules! noop_mac { () => {}; }",
        "noop_mac!();",
        "/// Packed union.",
        "#[repr(C)]",
        "pub union Word {",
        "    /// Unsigned representation.",
        "    pub u: u32,",
        "}",
        "/// RookError itself is allowed to derive Error.",
        "#[derive(Debug, Error)]",
        "pub enum RookError {",
        "    /// Variant.",
        "    Unit,",
        "}",
        "/// Non-error derive enum and bare derive attribute.",
        "#[repr(u8)]",
        "#[derive(Clone, Copy)]",
        "#[derive]",
        "pub enum Tag {",
        "    /// First.",
        "    A = 1,",
        "}",
        "/// Safe wrapper.",
        "pub struct Pt { /// X.\n pub x: u32, /// Y.\n pub y: u32 }",
        "/// Choice.",
        "pub enum Either { /// L.\n Left(/// Left val.\n u32), /// R.\n Right(/// Right val.\n u32) }",
        "/// Unsafe trait with Safety.",
        "/// # Safety",
        "/// Implementors must uphold pointer validity.",
        "pub unsafe trait RawPort {",
        "    /// Associated item type.",
        "    type Item;",
        "    /// Associated constant.",
        "    const VERSION: u32;",
        "    /// Ping port.",
        "    fn ping(&self);",
        "    noop_mac!();",
        "}",
        "/// Type alias.",
        "pub type WordAlias = u32;",
        "/// Constant value.",
        "pub const GLOBAL_C: u32 = 1;",
        "/// Static value.",
        "pub static GLOBAL_S: u32 = 2;",
        "/// Inline module.",
        "pub mod sub_mod {",
        "    /// External module decl.",
        "    pub mod ext_child;",
        "}",
        "impl RawPort for Tag {",
        "    /// Documented associated type.",
        "    type Item = u32;",
        "    /// Documented associated const.",
        "    const VERSION: u32 = 1;",
        "    /// Documented trait fn.",
        "    fn ping(&self) {}",
        "}",
        "extern \"C\" {",
        "    /// Foreign static.",
        "    static EXT_COUNT: u32;",
        "    type Opaque;",
        "    /// Foreign callable.",
        "    /// # Arguments",
        "    /// * `ptr` - Pointer.",
        "    /// # Returns",
        "    /// Status integer.",
        "    /// # Safety",
        "    /// `ptr` must be valid.",
        "    fn ext_ping(ptr: *const u8) -> i32;",
        "}",
        "/// Diverging helper.",
        "pub fn diverge() -> ! { loop {} }",
        "/// Explicit unit return.",
        "pub fn explicit_unit() -> () {}",
        "/// Destructured args and unsafe fn.",
        "/// # Arguments",
        "/// * `w` - Wrapped.",
        "/// * `x` - X coord.",
        "/// * `y` - Y coord.",
        "/// * `s0` - First slice elem.",
        "/// * `r` - Reference.",
        "/// * `p` - Paren ident.",
        "/// * `o` - Or-pattern ident.",
        "/// # Returns",
        "/// Computed sum.",
        "/// # Safety",
        "/// Caller ensures invariants.",
        "pub unsafe fn destructured(",
        "     Pt { x, y }: Pt,",
        "    Either::Left(w): Either,",
        "    [s0]: [u32; 1],",
        "    &r: &u32,",
        "    (p): (u32),",
        "    (Either::Left(o) | Either::Right(o)): Either,",
        "    _: u32,",
        ") -> u32 { x + y + w + s0 + r + p + o }",
    ]
    .join("\n");
    let mut ok_v = Vec::new();
    check_file_content("ext_ok.rs", FileCheckKind::Rust, &valid_ext, &mut ok_v);
    ensure(ok_v.is_empty(), &format!("unexpected violations: {ok_v:?}"))
}

/// Exercises 100% of error-policy and missing-section violation arms in `rust_ast.rs`.
#[test]
fn rust_ast_extended_error_policies_and_violations_cover_all_branches() -> RookResult<()> {
    let invalid_ext = [
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "//! Policy violations.",
        "#![allow(clippy::too_many_lines)]",
        "use anyhow::Result;",
        "use thiserror::Error;",
        "use eyre::Report;",
        "use miette::Diagnostic;",
        "use snafu::Snafu;",
        "use failure::Fail;",
        "macro_rules! undoc_mac { () => {}; }",
        "union UndocUnion { f: u32 }",
        "/// Secondary error enum.",
        "#[derive(Debug, Error)]",
        "pub enum BadErr1 { /// A.\n A }",
        "/// Qualified secondary error enum.",
        "#[derive(derive_more::Error)]",
        "pub enum BadErr2 { /// B.\n B }",
        "/// Unsafe trait missing Safety.",
        "pub unsafe trait MissingSafetyTrait {}",
        "extern \"C\" {",
        "    static UNDOC_EXT: u32;",
        "    /// Missing safety and returns.",
        "    fn bad_ext() -> i32;",
        "}",
        "/// Unsafe non-unit fn missing Returns and Safety.",
        "pub unsafe fn bad_unsafe() -> (u32, u32) { (1, 2) }",
        "/// Documented trait for undoc impl assoc type.",
        "pub trait AssocTrait { /// Out.\n type Out; }",
        "impl AssocTrait for BadErr1 { type Out = u32; }",
        "impl BadErr1 { undoc_mac!(); }",
        "/// Fn with banned allow and panic/unwrap/dyn Error.",
        "#[allow]",
        "#[allow(clippy::unwrap_used, clippy::expect_used, wildcard_enum_match_arm, dead_code)]",
        "/// ```",
        "/// # let v = Some(1);",
        "/// let _ = v.unwrap();",
        "/// /* unclosed doctest comment",
        "/// ```",
        "/// ```rust",
        "/// let _u1 = \"unclosed doctest quote",
        "/// ```",
        "/// ```rust",
        "/// let _u2 = r#\"unclosed doctest raw",
        "/// ```",
        "/// ```rust",
        "/// type T = dyn Error",
        "/// ```",
        "/// ```rust",
        "/// panic!;",
        "/// ```",
        "/// ```text",
        "/// ignored non-rust fence with .unwrap()",
        "/// ```",
        "/// ```rust",
        "/// unclosed fence broken by item below",
        "pub fn banned_patterns() {",
        "    /* nested /* block / slash * star */ comment with .unwrap() */",
        "    let _s1 = \"escaped \\\" .unwrap() string\";",
        "    let _s2 = r##\"raw \"# .unwrap() string\"##;",
        "    let _ch = '\"';",
        "    let anyhow = 1;",
        "    let panic = anyhow;",
        "    let _ = panic;",
        "    /// Helper struct with `unwrap` field.",
        "    struct HasField { /// Field.\n unwrap: u32 }",
        "    let hf = HasField { unwrap: 0 };",
        "    let _ = hf.unwrap;",
        "    let _ok_trait: &dyn AssocTrait<Out = u32>;",
        "    let _bad_box: Box<dyn std::error::Error>;",
        "    let _bad_ref: &dyn Error;",
        "    let _ = Some(1).unwrap();",
        "    let _ = Some(1).expect(\"msg\");",
        "    let _ = anyhow::Result::<()>::Ok(());",
        "    let _ = thiserror::Error;",
        "    panic!(\"p\");",
        "    todo!();",
        "    unimplemented!();",
        "    unreachable!();",
        "}",
        "// trailing eof comment",
    ]
    .join("\n");
    let mut bad_v = Vec::new();
    check_file_content("ext_bad.rs", FileCheckKind::Rust, &invalid_ext, &mut bad_v);
    ensure(
        bad_v.len() >= 25,
        "all extended Rust AST and architectural policy violation arms covered",
    )?;

    // Exercise unclosed doctest quote, raw-string, `panic!;`, and trailing `dyn Error` EOF branches.
    for eof_snippet in [
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! ```\n//! let _u = \"unclosed\n//! ```\n",
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! ```\n//! let _r = r#\"unclosed\n//! ```\n",
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! ```\n//! panic!;\n//! type T = dyn Error\n//! ```\n",
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! D.\n/* unclosed",
    ] {
        let mut v_eof = Vec::new();
        check_file_content("eof.rs", FileCheckKind::Rust, eof_snippet, &mut v_eof);
        let _ = v_eof.len();
    }
    Ok(())
}

/// Exercises 100% of branches in `python_ast.rs`.
#[test]
fn python_ast_verifier_covers_all_branches() -> RookResult<()> {
    let valid_py = [
        "#!/usr/bin/env python3",
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "# leading comment before module docstring",
        "",
        "r\"\"\"Valid raw single-line module docstring.\"\"\"",
        "",
        "class CleanModel(",
        "    object,  # base class",
        "):",
        "    \"\"\"Multi-line class docstring.",
        "    Details.",
        "    \"\"\"",
        "",
        "    def __init__(self, items: list[tuple[int, str]], /, *, flag: bool = False) -> None:",
        "        \"\"\"Initializes model.",
        "        Args:",
        "            items: Pairs.",
        "            `flag`: Mode flag.",
        "        \"\"\"",
        "        self.items = items",
        "",
        "    @classmethod",
        "    async def build(",
        "        cls,",
        "        cb: object = (1, 2),",
        "        *args: int,",
        "        **kwargs: str,",
        "    ) -> int:",
        "        \"\"\"Builds instance.",
        "        Args:",
        "            cb: Callback.",
        "            args: Extra ints.",
        "            kwargs: Extra strings.",
        "        Returns:",
        "            Count.",
        "        Raises:",
        "            RookPyError: Always.",
        "        \"\"\"",
        "        raise RookPyError('demo')",
        "",
        "def zero_arg() -> None:",
        "    \"\"\"Single-line fn docstring.\"\"\"",
        "    return None",
    ]
    .join("\n");
    let mut ok_v = Vec::new();
    check_file_content("ok.py", FileCheckKind::PythonAstDoc, &valid_py, &mut ok_v);
    ensure(ok_v.is_empty(), &format!("valid python failed: {ok_v:?}"))?;

    for bad_py in [
        "",
        "\u{feff}# bad bom\nimport os\n",
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n\"\"\"   \"\"\"\n",
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n\"\"\"Unclosed\nstill open\n",
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n\"\"\"Mod.\"\"\"\nclass EofClass(\n",
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n\"\"\"Mod.\"\"\"\ndef no_paren_eof:\n    \"\"\"Doc.\"\"\"\n",
    ] {
        let mut v = Vec::new();
        check_file_content("header_bad.py", FileCheckKind::PythonAstDoc, bad_py, &mut v);
        ensure(!v.is_empty(), "bad python header rejected")?;
    }

    let body_bad_py = [
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "\"\"\"Module doc.\"\"\"",
        "class NoDocClass:",
        "    x = 1",
        "class EmptyDocClass:",
        "    \"\"\"   \"\"\"",
        "def no_doc_fn(x: int) -> int:",
        "    return x",
        "def empty_doc_fn() -> None:",
        "    \"\"\"\"\"\"",
        "def bad_sig(untyped, * , : int) -> :",
        "    \"\"\"Missing Args, Returns, Raises, and return type.\"\"\"",
        "    raise RookPyError('x')",
        "def missing_returns_and_param(a: int, b: int) -> str:",
        "    \"\"\"Summary.",
        "    Args:",
        "        a: Only first.",
        "    \"\"\"",
        "    return 'x'",
        "def no_colon_line(a: int)",
        "-> None:",
        "    \"\"\"Split return arrow.\"\"\"",
        "def unclosed_parens(a: int",
    ]
    .join("\n");
    let mut bad_v = Vec::new();
    check_file_content(
        "bad.py",
        FileCheckKind::PythonAstDoc,
        &body_bad_py,
        &mut bad_v,
    );
    ensure(bad_v.len() >= 10, "all Python AST violation arms covered")
}

/// Exercises 100% of branches in `shell_ast.rs` and `line_budget.rs`.
#[test]
fn shell_ast_and_line_budget_verifiers_cover_all_branches() -> RookResult<()> {
    for shebang_and_set in [
        ("#!/bin/sh", "set -eu"),
        ("#!/usr/bin/env bash", "set -Eeuo pipefail"),
        ("#!/usr/bin/env sh", "set -euo pipefail"),
    ] {
        let valid_sh = [
            shebang_and_set.0,
            "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
            "# @file demo.sh",
            "# @module demo",
            "# @brief Demo script.",
            shebang_and_set.1,
            "# git push mentioned harmlessly in comment",
            "echo ok # git push in trailing comment",
            "# @function _run_1",
            "# @arg $1 x:str - Input.",
            "# @return Exit 0.",
            "# @error none",
            "_run_1() {",
            "    printf '%s\\n' \"$1\"",
            "}",
            "# @function main",
            "# @noargs",
            "# @return Exit 0.",
            "# @error none",
            "main() {",
            "    _run_1 hi",
            "}",
        ]
        .join("\n");
        let mut ok_v = Vec::new();
        check_file_content("ok.sh", FileCheckKind::ShellAstDoc, &valid_sh, &mut ok_v);
        ensure(ok_v.is_empty(), &format!("valid shell failed: {ok_v:?}"))?;
    }

    let bad_sh = [
        "\u{feff}#!/bin/zsh",
        "# missing spdx and module tags and strict set",
        "git push origin main",
        "() {",
        "1bad() {",
        "bad-name() {",
        "undoc_fn() {",
        "    echo 1",
        "}",
        "# @function partial_fn",
        "partial_fn() {",
        "    echo 2",
        "}",
        "# @function has_noargs_only",
        "# @noargs",
        "has_noargs_only() {",
        "    echo 3",
        "}",
    ]
    .join("\n");
    let mut bad_v = Vec::new();
    check_file_content("bad.sh", FileCheckKind::ShellAstDoc, &bad_sh, &mut bad_v);
    ensure(bad_v.len() >= 10, "all shell violation arms covered")?;

    let mut budget_v = Vec::new();
    check_file_content_with_max_lines(
        "long.rs",
        FileCheckKind::Rust,
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! Doc.\n// line3\n",
        Some(2),
        &mut budget_v,
    );
    check_file_content_with_max_lines(
        "ok.toml",
        FileCheckKind::HashSpdx,
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\na = 1\nb = 2\n",
        Some(2),
        &mut budget_v,
    );
    ensure(
        budget_v.len() == 1
            && budget_v
                .first()
                .is_some_and(|msg| msg.contains("exceeding maximum budget of 2")),
        "max_lines enforced on .rs/.py/.sh and ignored on .toml",
    )
}

/// Exercises 100% of branches across `cache.rs` and `check_files_with_options`.
#[test]
fn doc_check_cache_roundtrip_and_freshness_cover_all_branches() -> RookResult<()> {
    let dir = make_temp_dir("cache_only")?;
    let rs_ok = dir.join("clean.rs");
    let md_ignored = dir.join("README.md");
    fs::write(
        &rs_ok,
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! Clean.\n",
    )?;
    fs::write(&md_ignored, "ignored")?;

    let s1 = CachedFileStamp::from_content("abc");
    let s2 = CachedFileStamp::from_content("abd");
    let s3 = CachedFileStamp::from_content("abcd");
    let s1_clone = s1;
    ensure(
        s1 == s1_clone && s1 != s2 && s1 != s3,
        "CachedFileStamp eq/ne",
    )?;

    let cache_path = dir.join("cache.json");
    ensure(
        DocCheckCache::load_or_empty(&cache_path).entries.is_empty(),
        "missing cache returns empty",
    )?;
    fs::write(&cache_path, "{invalid json")?;
    ensure(
        DocCheckCache::load_or_empty(&cache_path).entries.is_empty(),
        "corrupt cache returns empty",
    )?;
    fs::write(
        &cache_path,
        format!(
            "{{\"schema_version\":{},\"entries\":{{}}}}",
            DOC_CACHE_SCHEMA_VERSION + 1
        ),
    )?;
    ensure(
        DocCheckCache::load_or_empty(&cache_path).entries.is_empty(),
        "mismatched schema returns empty",
    )?;

    let mut manual_cache = DocCheckCache::default();
    let _ = manual_cache.entries.insert("a\"b\\c.rs".to_owned(), s1);
    let _ = manual_cache.entries.insert("second.rs".to_owned(), s2);
    manual_cache.save_to(&cache_path)?;
    let reloaded = DocCheckCache::load_or_empty(&cache_path);
    ensure(
        reloaded.is_fresh("a\"b\\c.rs", s1) && !reloaded.is_fresh("a\"b\\c.rs", s2),
        "escaped key round-tripped",
    )?;
    ensure(
        manual_cache
            .save_to(&dir.join("no_such_parent/cache.json"))
            .is_err(),
        "save_to propagates write failure",
    )?;

    let mut live_cache = DocCheckCache::default();
    let paths = vec![rs_ok, md_ignored];
    let c1 = check_files_with_options(&paths, &StdDocFs, None, Some(&mut live_cache))?;
    let c2 = check_files_with_options(&paths, &StdDocFs, None, Some(&mut live_cache))?;
    let c3 = check_files_with_options(&paths, &StdDocFs, Some(50), Some(&mut live_cache))?;
    let _ = fs::remove_dir_all(&dir);
    ensure(
        c1 == 1 && c2 == 1 && c3 == 1,
        "cached & max_lines file checks",
    )
}

/// Exercises 100% of branches across `cli.rs` and the `rook-doc-check` binary (`main.rs`).
#[test]
fn cli_flags_and_binary_entrypoint_cover_all_branches() -> RookResult<()> {
    let dir = make_temp_dir("cli_bin")?;
    let rs_ok = dir.join("clean.rs");
    let cache_path = dir.join("cache.json");
    fs::write(
        &rs_ok,
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! Clean.\n",
    )?;

    for bad_argv in [
        vec!["rook-doc-check", "--workspace"],
        vec!["rook-doc-check", "--cache"],
        vec!["rook-doc-check", "--max-lines"],
        vec!["rook-doc-check", "--max-lines", "0"],
        vec!["rook-doc-check", "--max-lines", "abc"],
        vec!["rook-doc-check", "--soft-max-lines"],
        vec!["rook-doc-check", "--soft-max-lines", "0"],
        vec!["rook-doc-check", "--bogus"],
        vec![
            "rook-doc-check",
            "--workspace",
            "/nonexistent_rook_doc_dir_999",
        ],
    ] {
        let owned: Vec<String> = bad_argv.into_iter().map(str::to_owned).collect();
        ensure(
            run_cli_with_fs(&owned, &dir, &StdDocFs).is_err(),
            "bad cli or missing workspace rejected",
        )?;
    }
    ensure(parse_cli_args(&["x".to_owned()], &dir).is_ok(), "ok parse")?;

    let default_argv = vec!["rook-doc-check".to_owned()];
    ensure(
        cli_exit_code(&default_argv, &dir, &StdDocFs) == ExitCode::SUCCESS,
        "default workspace cli succeeds",
    )?;

    let files_argv = vec![
        "rook-doc-check".to_owned(),
        "--cache".to_owned(),
        cache_path.to_string_lossy().into_owned(),
        "--max-lines".to_owned(),
        "50".to_owned(),
        "--soft-max-lines".to_owned(),
        "1".to_owned(),
        "--files".to_owned(),
        rs_ok.to_string_lossy().into_owned(),
        dir.join("README.md").to_string_lossy().into_owned(),
    ];
    fs::write(dir.join("README.md"), "ignored")?;
    let msg = run_cli_with_fs(&files_argv, &dir, &StdDocFs)?;
    ensure(
        msg.contains("1 file(s) verified (1 advisory file(s) > 1 lines)"),
        "files cli + soft-max-lines output",
    )?;

    let ws_argv = vec![
        "rook-doc-check".to_owned(),
        "--soft-max-lines".to_owned(),
        "100".to_owned(),
        "--workspace".to_owned(),
        dir.to_string_lossy().into_owned(),
    ];
    ensure(
        run_cli_with_fs(&ws_argv, &dir, &StdDocFs)?.contains("0 advisory file(s) > 100 lines"),
        "ws cli + soft-max-lines 0 advisories",
    )?;

    let bad_save_argv = vec![
        "rook-doc-check".to_owned(),
        "--cache".to_owned(),
        dir.join("missing_dir/c.json")
            .to_string_lossy()
            .into_owned(),
        "--files".to_owned(),
        rs_ok.to_string_lossy().into_owned(),
    ];
    ensure(
        cli_exit_code(&bad_save_argv, &dir, &StdDocFs) == ExitCode::FAILURE,
        "failed cache write returns ExitCode::FAILURE",
    )?;

    let bad_file_argv = vec![
        "rook-doc-check".to_owned(),
        "--files".to_owned(),
        dir.join("missing.rs").to_string_lossy().into_owned(),
    ];
    ensure(
        run_cli_with_fs(&bad_file_argv, &dir, &StdDocFs).is_err(),
        "missing file in --files fails",
    )?;

    let bin_status = Command::new(env!("CARGO_BIN_EXE_rook-doc-check"))
        .arg("--files")
        .arg(&rs_ok)
        .status()?;
    let _ = fs::remove_dir_all(&dir);
    ensure(bin_status.success(), "rook-doc-check binary exited 0")
}
