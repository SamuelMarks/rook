// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Parallel and incremental multi-language documentation, SPDX, and line-budget verifier (`rook-doc-check`).
//!
//! Guarantees 100.00% documentation and SPDX compliance across `*.rs`, `*.py`, `*.sh`, `*.wit`,
//! `*.wat`, `*.mjs`, `*.d.ts`, `*.h`, `library/**/*.R`, `*.Rd`, `*.toml`, `*.hlrir`, `*.rir`, and `*.spec`.

/// Pure-Rust `.h`, bundled stdlib `.R`, and `.Rd` documentation verifiers.
pub mod c_r_rd_ast;
/// `FNV-1a` content-hash cache for sub-30ms incremental sweeps.
pub mod cache;
/// Command-line argument parser and execution driver (`--workspace`, `--files`, `--cache`, `--max-lines`).
pub mod cli;
/// Hexagonal filesystem port (`DocFs`) and SPDX/BOM constants.
pub mod fs_port;
/// Pure-Rust ESM `.mjs` and TypeScript `.d.ts` JSDoc/TSDoc verifier.
pub mod jsts_ast;
/// Physical line-budget checks enforcing `< 2,000` lines (`1,999` max).
pub mod line_budget;
/// Backwards-compatible multi-language verifier re-export facade.
pub mod multi_lang;
/// Pure-Rust Python (`*.py`) 100% docstring, type-annotation, and `< 2,000`-line verifier.
pub mod python_ast;
/// `syn`-powered Rust (`*.rs`) 100% AST documentation and single-`RookError` policy verifier.
pub mod rust_ast;
/// AST and token-level Rust architectural policy checks (zero `unwrap`/banned `allow`/`dyn Error`).
pub mod rust_policy;
/// Pure-Rust POSIX/Bash (`*.sh`) 100% documentation, strict-mode, and `< 2,000`-line verifier.
pub mod shell_ast;
/// Pure-Rust `.wit` and `.wat` documentation verifiers.
pub mod wit_wat_ast;

pub use cache::{CachedFileStamp, DOC_CACHE_SCHEMA_VERSION, DocCheckCache, fnv1a_64};
pub use cli::{DocCheckCliConfig, cli_exit_code, parse_cli_args, run_cli_with_fs};
pub use fs_port::{DocFs, StdDocFs};
pub use line_budget::{
    HARD_MAX_SOURCE_LINES, MAX_SOURCE_LINES, SOFT_MAX_SOURCE_LINES, check_line_budget,
};

use c_r_rd_ast::{check_c_header_file, check_r_stdlib_file, check_rd_file};
use fs_port::{HASH_SPDX_HEADER, SLASH_SPDX_HEADER, strip_bom_and_require_spdx};
use jsts_ast::check_jsts_file;
use python_ast::check_python_file;
use rayon::prelude::*;
use rook_error::{RookError, RookResult};
use rust_ast::check_rust_ast;
use shell_ast::check_shell_file;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use wit_wat_ast::{check_wat_file, check_wit_file};

/// File category determining which SPDX, line-budget, and AST documentation checks apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCheckKind {
    /// Rust source file requiring `// SPDX-...` header + 100% AST documentation coverage.
    Rust,
    /// Python source file requiring `# SPDX-...`, `< 2,000` lines, and 100% docstrings + type annotations.
    PythonAstDoc,
    /// POSIX/Bash shell script requiring shebang, `# SPDX-...`, `< 2,000` lines, and 100% `@function`/`@arg` docs.
    ShellAstDoc,
    /// Config, R test, or IR file requiring `# SPDX-...` header on line 1.
    HashSpdx,
    /// WASI Preview 2 `.wit` contract requiring `// SPDX-...` + 100% `///` WIT item/parameter docs.
    SlashSpdxWit,
    /// WebAssembly Text Format `.wat` requiring `;; SPDX-...` + module-level `;;!` summary.
    SemicolonSpdxWat,
    /// ESM `.mjs` or TypeScript `.d.ts`/`.ts` requiring `// SPDX-...` + `@file` + 100% JSDoc/TSDoc.
    JsTsAstDoc,
    /// Public `C23` extension header `.h` requiring `/* SPDX-... */` + `@file` + 100% Doxygen docs.
    CHeaderAstDoc,
    /// Bundled clean-room stdlib `.R` module under `library/` requiring `# SPDX-...` + `#' @module` + `#' @param`/`@returns`.
    RStdlibDoc,
    /// R documentation `.Rd` manual page requiring `% SPDX-...` + `\name`, `\title`, `\description`, and balanced braces.
    RdDoc,
    /// Markdown, license text, or asset file exempt from SPDX header checks.
    Ignored,
}

/// Classifies `path` by extension into a [`FileCheckKind`].
///
/// # Arguments
/// * `path` - Filesystem path to classify.
///
/// # Returns
/// [`FileCheckKind`] governing verification rules for `path`.
#[must_use]
pub fn classify_path(path: &Path) -> FileCheckKind {
    match path.extension().and_then(OsStr::to_str) {
        Some("rs") => FileCheckKind::Rust,
        Some("py") => FileCheckKind::PythonAstDoc,
        Some("sh") => FileCheckKind::ShellAstDoc,
        Some("h") => FileCheckKind::CHeaderAstDoc,
        Some("R") if path.components().any(|c| c.as_os_str() == "library") => {
            FileCheckKind::RStdlibDoc
        }
        Some("toml" | "R" | "hlrir" | "rir" | "spec") => FileCheckKind::HashSpdx,
        Some("wit") => FileCheckKind::SlashSpdxWit,
        Some("wat") => FileCheckKind::SemicolonSpdxWat,
        Some("mjs" | "ts") => FileCheckKind::JsTsAstDoc,
        Some("Rd") => FileCheckKind::RdDoc,
        _ => FileCheckKind::Ignored,
    }
}

/// Recursively verifies SPDX headers and 100% documentation coverage under `root` in parallel.
///
/// # Arguments
/// * `root` - Root workspace or crate directory to scan.
///
/// # Returns
/// `Ok(usize)` with the count of checked non-ignored files when zero violations are found.
///
/// # Errors
/// Returns [`RookError::Io`] on filesystem errors or [`RookError::ToolQualityGate`] on violations.
pub fn check_directory(root: &Path) -> RookResult<usize> {
    check_directory_with_fs(root, &StdDocFs)
}

/// Recursively verifies SPDX headers and 100% documentation coverage under `root` via `fs`.
///
/// # Arguments
/// * `root` - Root workspace or crate directory to scan.
/// * `fs` - [`DocFs`] filesystem implementation.
///
/// # Returns
/// `Ok(usize)` with the count of checked non-ignored files when zero violations are found.
///
/// # Errors
/// Returns [`RookError::Io`] on filesystem errors or [`RookError::ToolQualityGate`] on violations.
pub fn check_directory_with_fs(root: &Path, fs: &dyn DocFs) -> RookResult<usize> {
    check_directory_with_options(root, fs, None, None)
}

/// Recursively collects candidate files under `root` and verifies them in parallel with `rayon`.
///
/// # Arguments
/// * `root` - Root workspace or crate directory to scan.
/// * `fs` - [`DocFs`] filesystem implementation.
/// * `max_lines` - Optional explicit line-count ceiling applied to `.rs`/`.py`/`.sh` files.
/// * `cache` - Optional mutable [`DocCheckCache`] accelerating unchanged files.
///
/// # Returns
/// Count of checked non-ignored files when zero violations occur.
///
/// # Errors
/// Returns [`RookError::Io`] on filesystem errors or [`RookError::ToolQualityGate`] on violations.
pub fn check_directory_with_options(
    root: &Path,
    fs: &dyn DocFs,
    max_lines: Option<usize>,
    cache: Option<&mut DocCheckCache>,
) -> RookResult<usize> {
    let mut files = Vec::new();
    collect_candidate_files(root, fs, &mut files)?;
    check_files_with_options(&files, fs, max_lines, cache)
}

/// Verifies an explicit slice of file paths (e.g. staged `pre-commit` files) in parallel via `rayon`.
///
/// # Arguments
/// * `paths` - Candidate file paths (ignored extensions are skipped automatically).
/// * `fs` - [`DocFs`] filesystem implementation.
/// * `max_lines` - Optional explicit line-count ceiling applied to `.rs`/`.py`/`.sh` files.
/// * `cache` - Optional mutable [`DocCheckCache`] skipped when `max_lines` overrides defaults.
///
/// # Returns
/// Count of checked non-ignored files when zero violations occur.
///
/// # Errors
/// Returns [`RookError::Io`] on read failures or [`RookError::ToolQualityGate`] listing all violations.
pub fn check_files_with_options(
    paths: &[PathBuf],
    fs: &dyn DocFs,
    max_lines: Option<usize>,
    mut cache: Option<&mut DocCheckCache>,
) -> RookResult<usize> {
    let mut targets: Vec<(PathBuf, FileCheckKind)> = Vec::new();
    for path in paths {
        let kind = classify_path(path);
        if kind != FileCheckKind::Ignored {
            targets.push((path.clone(), kind));
        }
    }

    let mut loaded: Vec<(String, FileCheckKind, String, CachedFileStamp)> =
        Vec::with_capacity(targets.len());
    for (path, kind) in &targets {
        let content = fs.read_to_string(path)?;
        let display = path.to_string_lossy().into_owned();
        let stamp = CachedFileStamp::from_content(&content);
        if max_lines.is_none()
            && cache
                .as_deref()
                .is_some_and(|c| c.is_fresh(&display, stamp))
        {
            continue;
        }
        loaded.push((display, *kind, content, stamp));
    }

    let outcomes: Vec<(String, CachedFileStamp, Vec<String>)> = loaded
        .par_iter()
        .map(|(display, kind, content, stamp)| {
            let mut v = Vec::new();
            check_file_content_with_max_lines(display, *kind, content, max_lines, &mut v);
            (display.clone(), *stamp, v)
        })
        .collect();

    let mut violations = Vec::new();
    for (display, stamp, file_v) in outcomes {
        if file_v.is_empty() {
            if max_lines.is_none()
                && let Some(c) = cache.as_deref_mut()
            {
                let _ = c.entries.insert(display, stamp);
            }
        } else {
            violations.extend(file_v);
        }
    }

    if violations.is_empty() {
        Ok(targets.len())
    } else {
        let joined = violations.join("; ");
        Err(RookError::ToolQualityGate {
            tool: "rook-doc-check",
            message: format!("{} violation(s): {joined}", violations.len()),
        })
    }
}

/// Recursively traverses `dir`, skipping ignored build/cache directories, collecting all files.
///
/// # Arguments
/// * `dir` - Directory to scan.
/// * `fs` - [`DocFs`] filesystem implementation.
/// * `out` - Mutable list receiving discovered file paths.
///
/// # Returns
/// `Ok(())` once all non-skipped files under `dir` have been appended to `out`.
///
/// # Errors
/// Returns [`RookError::Io`] if directory listing fails.
pub(crate) fn collect_candidate_files(
    dir: &Path,
    fs: &dyn DocFs,
    out: &mut Vec<PathBuf>,
) -> RookResult<()> {
    for (path, is_dir) in fs.read_dir_sorted(dir)? {
        if is_dir {
            if !is_skipped_dir(&path) {
                collect_candidate_files(&path, fs, out)?;
            }
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Determines whether directory `path` is a VCS, build, or Python cache directory skipped on traversal.
///
/// # Arguments
/// * `path` - Directory path to inspect.
///
/// # Returns
/// `true` if the final component is `.git`, `target`, `__pycache__`, `.mypy_cache`, `.pytest_cache`, or `.ruff_cache`.
fn is_skipped_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(OsStr::to_str),
        Some(".git" | "target" | "__pycache__" | ".mypy_cache" | ".pytest_cache" | ".ruff_cache")
    )
}

/// Checks an in-memory file buffer according to its [`FileCheckKind`] using default line budgets.
///
/// # Arguments
/// * `display_path` - Human-readable path string for diagnostics.
/// * `kind` - Verification mode.
/// * `content` - Full UTF-8 text of the file.
/// * `violations` - Mutable accumulator receiving any discovered violations.
pub fn check_file_content(
    display_path: &str,
    kind: FileCheckKind,
    content: &str,
    violations: &mut Vec<String>,
) {
    check_file_content_with_max_lines(display_path, kind, content, None, violations);
}

/// Checks an in-memory file buffer with an optional explicit `max_lines` override on `.rs`/`.py`/`.sh`.
///
/// # Arguments
/// * `display_path` - Human-readable path string for diagnostics.
/// * `kind` - Verification mode.
/// * `content` - Full UTF-8 text of the file.
/// * `max_lines` - Optional explicit physical line ceiling (`Some(n)` enforces `<= n` on `.rs` too).
/// * `violations` - Mutable accumulator receiving any discovered violations.
pub fn check_file_content_with_max_lines(
    display_path: &str,
    kind: FileCheckKind,
    content: &str,
    max_lines: Option<usize>,
    violations: &mut Vec<String>,
) {
    if matches!(
        kind,
        FileCheckKind::Rust | FileCheckKind::PythonAstDoc | FileCheckKind::ShellAstDoc
    ) {
        let effective_limit = max_lines.unwrap_or(MAX_SOURCE_LINES);
        check_line_budget(display_path, content, effective_limit, violations);
    }

    match kind {
        FileCheckKind::Rust => {
            let clean =
                strip_bom_and_require_spdx(display_path, content, SLASH_SPDX_HEADER, violations);
            check_rust_ast(display_path, clean, violations);
        }
        FileCheckKind::PythonAstDoc => check_python_file(display_path, content, violations),
        FileCheckKind::ShellAstDoc => check_shell_file(display_path, content, violations),
        FileCheckKind::HashSpdx => {
            let _ = strip_bom_and_require_spdx(display_path, content, HASH_SPDX_HEADER, violations);
        }
        FileCheckKind::SlashSpdxWit => check_wit_file(display_path, content, violations),
        FileCheckKind::SemicolonSpdxWat => check_wat_file(display_path, content, violations),
        FileCheckKind::JsTsAstDoc => check_jsts_file(display_path, content, violations),
        FileCheckKind::CHeaderAstDoc => check_c_header_file(display_path, content, violations),
        FileCheckKind::RStdlibDoc => check_r_stdlib_file(display_path, content, violations),
        FileCheckKind::RdDoc => check_rd_file(display_path, content, violations),
        FileCheckKind::Ignored => {}
    }
}
