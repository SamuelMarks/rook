// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly typed command-line parser for `rook-bench` (`run-all` and `compare`) (`rook-bench::cli`).
//!
//! Parses raw `argv` slices into validated [`BenchSubcommand`] values without panics,
//! `unwrap`, or primitive boolean flags.

use crate::types::{BenchSubcommand, BenchmarkCliArgs, MeasuredRuns, WarmupRuns};
use rook_error::{RookError, RookResult};
use std::path::{Path, PathBuf};

/// Value-bearing CLI flags accepted by `rook-bench compare`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompareValueFlag {
    /// `--suite-dir <dir>`
    SuiteDir,
    /// `--markdown-out <file>`
    MarkdownOut,
    /// `--work-dir <dir>`
    WorkDir,
    /// `--warmup <N>`
    Warmup,
    /// `--runs <N>`
    Runs,
    /// `--filter <substr>`
    Filter,
    /// `--rook-bin <path>`
    RookBin,
    /// `--rscript-bin <path>`
    RscriptBin,
    /// `--hyperfine-bin <path>`
    HyperfineBin,
}

/// Classifies a CLI token into a known [`CompareValueFlag`].
///
/// # Arguments
/// * `token` - Raw flag string from `argv`.
///
/// # Returns
/// Matching [`CompareValueFlag`].
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] if `token` is not a recognized `compare` option.
fn parse_compare_flag(token: &str) -> RookResult<CompareValueFlag> {
    match token {
        "--suite-dir" => Ok(CompareValueFlag::SuiteDir),
        "--markdown-out" => Ok(CompareValueFlag::MarkdownOut),
        "--work-dir" => Ok(CompareValueFlag::WorkDir),
        "--warmup" => Ok(CompareValueFlag::Warmup),
        "--runs" => Ok(CompareValueFlag::Runs),
        "--filter" => Ok(CompareValueFlag::Filter),
        "--rook-bin" => Ok(CompareValueFlag::RookBin),
        "--rscript-bin" => Ok(CompareValueFlag::RscriptBin),
        "--hyperfine-bin" => Ok(CompareValueFlag::HyperfineBin),
        other => Err(RookError::BenchmarkCliUsage {
            message: format!("unknown 'rook-bench compare' flag '{other}'"),
        }),
    }
}

/// Consumes the next token from `iter` as the value of `flag`.
///
/// # Arguments
/// * `flag` - Option flag name for diagnostic reporting.
/// * `iter` - Mutable slice iterator over remaining CLI arguments.
///
/// # Returns
/// Borrowed value string slice.
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] when `iter` has no remaining token.
fn take_flag_value<'a>(
    flag: &str,
    iter: &mut core::slice::Iter<'a, String>,
) -> RookResult<&'a str> {
    iter.next()
        .map(String::as_str)
        .ok_or_else(|| RookError::BenchmarkCliUsage {
            message: format!("missing value after '{flag}'"),
        })
}

/// Parses an unsigned 32-bit integer value for a numeric CLI flag.
///
/// # Arguments
/// * `flag` - Option flag name (e.g. `"--warmup"` or `"--runs"`).
/// * `raw` - Raw string token following `flag`.
///
/// # Returns
/// Parsed `u32` integer.
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] if `raw` is not a valid `u32`.
fn parse_u32_flag(flag: &str, raw: &str) -> RookResult<u32> {
    raw.parse::<u32>()
        .map_err(|_| RookError::BenchmarkCliUsage {
            message: format!("invalid non-negative integer for '{flag}': '{raw}'"),
        })
}

/// Parses trailing tokens of `rook-bench compare` into [`BenchmarkCliArgs`].
///
/// # Arguments
/// * `rest` - Arguments following the `compare` / `benchmark` subcommand keyword.
/// * `default_root` - Fallback workspace root used to populate default paths.
///
/// # Returns
/// Validated [`BenchmarkCliArgs`].
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] on unknown flags, missing flag values,
/// invalid integer tokens, or `--runs 0`.
fn parse_compare_args(rest: &[String], default_root: &Path) -> RookResult<BenchmarkCliArgs> {
    let mut suite_dir = default_root.join("benches");
    let mut markdown_out = default_root.join("BENCHMARKS.md");
    let mut work_dir = default_root.join("target").join("benchmarks-work");
    let mut warmup_runs = WarmupRuns::new(2);
    let mut raw_runs: u32 = 5;
    let mut suite_filter: Option<String> = None;
    let mut rook_bin: Option<PathBuf> = None;
    let mut rscript_bin: Option<PathBuf> = None;
    let mut hyperfine_bin: Option<PathBuf> = None;

    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        let kind = parse_compare_flag(arg)?;
        let val = take_flag_value(arg, &mut iter)?;
        match kind {
            CompareValueFlag::SuiteDir => suite_dir = PathBuf::from(val),
            CompareValueFlag::MarkdownOut => markdown_out = PathBuf::from(val),
            CompareValueFlag::WorkDir => work_dir = PathBuf::from(val),
            CompareValueFlag::Warmup => {
                warmup_runs = WarmupRuns::new(parse_u32_flag(arg, val)?);
            }
            CompareValueFlag::Runs => {
                raw_runs = parse_u32_flag(arg, val)?;
            }
            CompareValueFlag::Filter => suite_filter = Some(val.to_owned()),
            CompareValueFlag::RookBin => rook_bin = Some(PathBuf::from(val)),
            CompareValueFlag::RscriptBin => rscript_bin = Some(PathBuf::from(val)),
            CompareValueFlag::HyperfineBin => hyperfine_bin = Some(PathBuf::from(val)),
        }
    }

    let measured_runs = MeasuredRuns::try_new(raw_runs)?;
    Ok(BenchmarkCliArgs {
        suite_dir,
        markdown_out,
        work_dir,
        warmup_runs,
        measured_runs,
        suite_filter,
        rook_bin,
        rscript_bin,
        hyperfine_bin,
    })
}

/// Parses `rook-bench` CLI arguments (including `argv[0]`) into a [`BenchSubcommand`].
///
/// Supports:
/// - `rook-bench run-all [workspace_root]`
/// - `rook-bench compare [options]` (aliased as `rook-bench benchmark [options]`)
///
/// # Arguments
/// * `args` - Raw command-line arguments starting with `argv[0]`.
/// * `default_root` - Default workspace root directory when omitted on the CLI.
///
/// # Returns
/// Validated [`BenchSubcommand`].
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] on missing/unknown subcommands or invalid flags.
pub fn parse_bench_cli(args: &[String], default_root: &Path) -> RookResult<BenchSubcommand> {
    match args.get(1).map(String::as_str) {
        Some("run-all") => {
            if args.len() > 3 {
                return Err(RookError::BenchmarkCliUsage {
                    message: "usage: rook-bench run-all [workspace_root]".to_owned(),
                });
            }
            let workspace_root = args
                .get(2)
                .map_or_else(|| default_root.to_path_buf(), PathBuf::from);
            Ok(BenchSubcommand::RunAll { workspace_root })
        }
        Some("compare" | "benchmark") => {
            let rest = args.get(2..).unwrap_or_default();
            parse_compare_args(rest, default_root).map(BenchSubcommand::Compare)
        }
        Some(other) => Err(RookError::BenchmarkCliUsage {
            message: format!(
                "unknown rook-bench subcommand '{other}' (expected 'run-all' or 'compare')"
            ),
        }),
        None => Err(RookError::BenchmarkCliUsage {
            message: "usage: rook-bench <run-all|compare> [options]".to_owned(),
        }),
    }
}
