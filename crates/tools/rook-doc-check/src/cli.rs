// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Command-line interface for incremental (`--files`) and parallel (`--workspace`) `rook-doc-check`.

use crate::cache::DocCheckCache;
use crate::fs_port::DocFs;
use crate::{
    FileCheckKind, check_directory_with_options, check_files_with_options, classify_path,
    collect_candidate_files,
};
use rook_error::{RookError, RookResult};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Parsed CLI invocation configuration for `rook-doc-check`.
pub struct DocCheckCliConfig {
    /// Optional workspace root directory (`--workspace <dir>`; defaults to `default_root` when `files` is empty).
    pub workspace_root: Option<PathBuf>,
    /// Explicit staged file paths supplied after `--files`.
    pub files: Vec<PathBuf>,
    /// Optional persistent cache file path (`--cache <path>`).
    pub cache_path: Option<PathBuf>,
    /// Optional explicit hard line-count ceiling applied across all checked `.rs`/`.py`/`.sh` files.
    pub max_lines: Option<usize>,
    /// Optional advisory line-count budget (`--soft-max-lines <N>`, e.g. `1200`) reported without failing.
    pub soft_max_lines: Option<usize>,
}

/// Parses a positive (`>= 1`) integer CLI flag value.
///
/// # Arguments
/// * `flag` - CLI flag name (`"--max-lines"` or `"--soft-max-lines"`).
/// * `raw_opt` - Optional following CLI argument string.
///
/// # Returns
/// Validated `usize >= 1`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if missing, non-numeric, or zero.
fn parse_positive_usize_flag(flag: &str, raw_opt: Option<&String>) -> RookResult<usize> {
    let Some(raw_num) = raw_opt else {
        return Err(cli_err(&format!("missing integer after `{flag}`")));
    };
    raw_num
        .parse::<usize>()
        .ok()
        .filter(|&n| n >= 1)
        .ok_or_else(|| cli_err(&format!("`{flag}` requires a positive integer")))
}

/// Parses `args` (including `argv[0]`) into a [`DocCheckCliConfig`].
///
/// # Arguments
/// * `args` - Raw command-line tokens including executable name at index `0`.
/// * `default_root` - Fallback workspace directory when neither `--workspace` nor `--files` is given.
///
/// # Returns
/// Validated [`DocCheckCliConfig`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if flags or integer arguments are invalid.
pub fn parse_cli_args(args: &[String], default_root: &Path) -> RookResult<DocCheckCliConfig> {
    let mut workspace_root: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut cache_path: Option<PathBuf> = None;
    let mut max_lines: Option<usize> = None;
    let mut soft_max_lines: Option<usize> = None;

    let mut idx: usize = 1;
    while let Some(tok) = args.get(idx).map(String::as_str) {
        if tok == "--workspace" {
            let Some(dir) = args.get(idx.saturating_add(1)) else {
                return Err(cli_err("missing directory after `--workspace`"));
            };
            workspace_root = Some(PathBuf::from(dir));
            idx = idx.saturating_add(2);
        } else if tok == "--cache" {
            let Some(path) = args.get(idx.saturating_add(1)) else {
                return Err(cli_err("missing file path after `--cache`"));
            };
            cache_path = Some(PathBuf::from(path));
            idx = idx.saturating_add(2);
        } else if tok == "--max-lines" {
            max_lines = Some(parse_positive_usize_flag(
                "--max-lines",
                args.get(idx.saturating_add(1)),
            )?);
            idx = idx.saturating_add(2);
        } else if tok == "--soft-max-lines" {
            soft_max_lines = Some(parse_positive_usize_flag(
                "--soft-max-lines",
                args.get(idx.saturating_add(1)),
            )?);
            idx = idx.saturating_add(2);
        } else if tok == "--files" {
            idx = idx.saturating_add(1);
            while let Some(f) = args.get(idx) {
                files.push(PathBuf::from(f));
                idx = idx.saturating_add(1);
            }
        } else {
            return Err(cli_err(&format!(
                "unrecognized flag `{tok}` (expected --workspace, --files, --cache, --max-lines, or --soft-max-lines)"
            )));
        }
    }

    if files.is_empty() && workspace_root.is_none() {
        workspace_root = Some(default_root.to_path_buf());
    }

    Ok(DocCheckCliConfig {
        workspace_root,
        files,
        cache_path,
        max_lines,
        soft_max_lines,
    })
}

/// Counts `.rs`, `.py`, and `.sh` files exceeding `soft_limit` lines for `--soft-max-lines` reporting.
///
/// # Arguments
/// * `cfg` - Validated [`DocCheckCliConfig`].
/// * `soft_limit` - Advisory maximum line count.
/// * `fs` - [`DocFs`] filesystem implementation.
///
/// # Returns
/// Count of `.rs`/`.py`/`.sh` files exceeding `soft_limit` lines.
fn count_soft_budget_advisories(
    cfg: &DocCheckCliConfig,
    soft_limit: usize,
    fs: &dyn DocFs,
) -> usize {
    let candidates = cfg.workspace_root.as_ref().map_or_else(
        || cfg.files.clone(),
        |root| {
            let mut collected = Vec::new();
            let _ = collect_candidate_files(root, fs, &mut collected);
            collected
        },
    );
    candidates
        .iter()
        .filter(|path| {
            matches!(
                classify_path(path),
                FileCheckKind::Rust | FileCheckKind::PythonAstDoc | FileCheckKind::ShellAstDoc
            ) && fs
                .read_to_string(path)
                .is_ok_and(|s| s.lines().count() > soft_limit)
        })
        .count()
}

/// Executes `rook-doc-check` from `args` against `fs`, updating optional cache on success.
///
/// # Arguments
/// * `args` - Raw command-line arguments including `argv[0]`.
/// * `default_root` - Default workspace root when `--workspace` and `--files` are omitted.
/// * `fs` - [`DocFs`] filesystem implementation.
///
/// # Returns
/// Human-readable summary line reporting checked file count (plus optional soft-budget advisory).
///
/// # Errors
/// Returns [`RookError`] on CLI usage errors, I/O errors, or documentation/line-budget violations.
pub fn run_cli_with_fs(args: &[String], default_root: &Path, fs: &dyn DocFs) -> RookResult<String> {
    let cfg = parse_cli_args(args, default_root)?;
    let mut cache_opt = cfg.cache_path.as_deref().map(DocCheckCache::load_or_empty);

    let checked = if let Some(root) = &cfg.workspace_root {
        check_directory_with_options(root, fs, cfg.max_lines, cache_opt.as_mut())?
    } else {
        check_files_with_options(&cfg.files, fs, cfg.max_lines, cache_opt.as_mut())?
    };

    if let (Some(c_path), Some(cache)) = (&cfg.cache_path, &cache_opt) {
        cache.save_to(c_path)?;
    }

    Ok(cfg.soft_max_lines.map_or_else(
        || format!("rook-doc-check ok: {checked} file(s) verified"),
        |soft_limit| {
            let advisories = count_soft_budget_advisories(&cfg, soft_limit, fs);
            format!(
                "rook-doc-check ok: {checked} file(s) verified ({advisories} advisory file(s) > {soft_limit} lines)"
            )
        },
    ))
}

/// Converts [`run_cli_with_fs`] outcome into [`ExitCode`], printing summary or error.
///
/// # Arguments
/// * `args` - Raw command-line arguments including `argv[0]`.
/// * `default_root` - Default workspace root directory.
/// * `fs` - [`DocFs`] filesystem implementation.
///
/// # Returns
/// [`ExitCode::SUCCESS`] on `Ok`, or [`ExitCode::FAILURE`] on `Err`.
pub fn cli_exit_code(args: &[String], default_root: &Path, fs: &dyn DocFs) -> ExitCode {
    match run_cli_with_fs(args, default_root, fs) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

/// Builds a [`RookError::ToolQualityGate`] tagged with `"rook-doc-check"`.
///
/// # Arguments
/// * `message` - Diagnostic message.
///
/// # Returns
/// [`RookError::ToolQualityGate`] instance.
fn cli_err(message: &str) -> RookError {
    RookError::ToolQualityGate {
        tool: "rook-doc-check",
        message: message.to_owned(),
    }
}
