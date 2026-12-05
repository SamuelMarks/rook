// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly typed command-line parser for `rook-bench` (`run-all` and `compare`) (`rook-bench::cli`).
//!
//! Parses raw `argv` slices into validated [`BenchSubcommand`] values without panics,
//! `unwrap`, or primitive boolean flags.

use crate::types::{
    BenchSubcommand, BenchmarkCliArgs, MeasuredRuns, PgoMergeArgs, PgoTrainArgs, WarmupRuns,
};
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

/// Value-bearing CLI flags accepted by `rook-bench pgo-train`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PgoTrainValueFlag {
    /// `--rook-bin <path>`
    RookBin,
    /// `--rook-fc1-bin <path>`
    RookFc1Bin,
    /// `--suite-dir <dir>`
    SuiteDir,
    /// `--conformance-dir <dir>`
    ConformanceDir,
    /// `--profraw-dir <dir>`
    ProfrawDir,
    /// `--merged-out <file>`
    MergedOut,
    /// `--llvm-profdata-bin <path>`
    LlvmProfdataBin,
}

/// Classifies a value-bearing CLI token into [`PgoTrainValueFlag`].
///
/// # Arguments
/// * `token` - Raw flag string from `argv`.
///
/// # Returns
/// Matching [`PgoTrainValueFlag`].
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] when `token` is unknown.
fn parse_pgo_train_flag(token: &str) -> RookResult<PgoTrainValueFlag> {
    match token {
        "--rook-bin" => Ok(PgoTrainValueFlag::RookBin),
        "--rook-fc1-bin" => Ok(PgoTrainValueFlag::RookFc1Bin),
        "--suite-dir" => Ok(PgoTrainValueFlag::SuiteDir),
        "--conformance-dir" => Ok(PgoTrainValueFlag::ConformanceDir),
        "--profraw-dir" => Ok(PgoTrainValueFlag::ProfrawDir),
        "--merged-out" => Ok(PgoTrainValueFlag::MergedOut),
        "--llvm-profdata-bin" => Ok(PgoTrainValueFlag::LlvmProfdataBin),
        other => Err(RookError::BenchmarkCliUsage {
            message: format!("unknown 'rook-bench pgo-train' flag '{other}'"),
        }),
    }
}

/// Parses trailing tokens of `rook-bench pgo-train` into [`PgoTrainArgs`].
///
/// # Arguments
/// * `rest` - Arguments following `pgo-train`.
/// * `default_root` - Fallback workspace root used for `benches/` and `tests/conformance/`.
///
/// # Returns
/// Validated [`PgoTrainArgs`].
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] on unknown flags, missing flag values, or missing
/// required `--rook-bin` / `--profraw-dir` arguments.
fn parse_pgo_train_args(rest: &[String], default_root: &Path) -> RookResult<PgoTrainArgs> {
    let mut rook_bin: Option<PathBuf> = None;
    let mut rook_fc1_bin: Option<PathBuf> = None;
    let mut suite_dir = default_root.join("benches");
    let mut conformance_dir: Option<PathBuf> = Some(default_root.join("tests").join("conformance"));
    let mut profraw_dir: Option<PathBuf> = None;
    let mut merged_out: Option<PathBuf> = None;
    let mut llvm_profdata_bin: Option<PathBuf> = None;

    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        if arg == "--no-conformance" {
            conformance_dir = None;
            continue;
        }
        let kind = parse_pgo_train_flag(arg)?;
        let val = PathBuf::from(take_flag_value(arg, &mut iter)?);
        match kind {
            PgoTrainValueFlag::RookBin => rook_bin = Some(val),
            PgoTrainValueFlag::RookFc1Bin => rook_fc1_bin = Some(val),
            PgoTrainValueFlag::SuiteDir => suite_dir = val,
            PgoTrainValueFlag::ConformanceDir => conformance_dir = Some(val),
            PgoTrainValueFlag::ProfrawDir => profraw_dir = Some(val),
            PgoTrainValueFlag::MergedOut => merged_out = Some(val),
            PgoTrainValueFlag::LlvmProfdataBin => llvm_profdata_bin = Some(val),
        }
    }

    let rook_bin = rook_bin.ok_or_else(|| RookError::BenchmarkCliUsage {
        message: "missing required '--rook-bin <path>' for 'rook-bench pgo-train'".to_owned(),
    })?;
    let profraw_dir = profraw_dir.ok_or_else(|| RookError::BenchmarkCliUsage {
        message: "missing required '--profraw-dir <dir>' for 'rook-bench pgo-train'".to_owned(),
    })?;

    Ok(PgoTrainArgs {
        rook_bin,
        rook_fc1_bin,
        suite_dir,
        conformance_dir,
        profraw_dir,
        merged_out,
        llvm_profdata_bin,
    })
}

/// Parses trailing tokens of `rook-bench pgo-merge` into [`PgoMergeArgs`].
///
/// # Arguments
/// * `rest` - Arguments following `pgo-merge`.
///
/// # Returns
/// Validated [`PgoMergeArgs`].
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] on unknown flags, missing flag values, or missing
/// required `--profraw-dir` / `--merged-out` arguments.
fn parse_pgo_merge_args(rest: &[String]) -> RookResult<PgoMergeArgs> {
    let mut profraw_dir: Option<PathBuf> = None;
    let mut merged_out: Option<PathBuf> = None;
    let mut llvm_profdata_bin: Option<PathBuf> = None;

    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        let key = match arg.as_str() {
            "--profraw-dir" | "--merged-out" | "--llvm-profdata-bin" => arg.as_str(),
            other => {
                return Err(RookError::BenchmarkCliUsage {
                    message: format!("unknown 'rook-bench pgo-merge' flag '{other}'"),
                });
            }
        };
        let val = PathBuf::from(take_flag_value(key, &mut iter)?);
        match key {
            "--profraw-dir" => profraw_dir = Some(val),
            "--merged-out" => merged_out = Some(val),
            _ => llvm_profdata_bin = Some(val),
        }
    }

    let profraw_dir = profraw_dir.ok_or_else(|| RookError::BenchmarkCliUsage {
        message: "missing required '--profraw-dir <dir>' for 'rook-bench pgo-merge'".to_owned(),
    })?;
    let merged_out = merged_out.ok_or_else(|| RookError::BenchmarkCliUsage {
        message: "missing required '--merged-out <file>' for 'rook-bench pgo-merge'".to_owned(),
    })?;

    Ok(PgoMergeArgs {
        profraw_dir,
        merged_out,
        llvm_profdata_bin,
    })
}

/// Parses `rook-bench` CLI arguments (including `argv[0]`) into a [`BenchSubcommand`].
///
/// Supports:
/// - `rook-bench run-all [workspace_root]`
/// - `rook-bench compare [options]` (aliased as `rook-bench benchmark [options]`)
/// - `rook-bench pgo-train [options]`
/// - `rook-bench pgo-merge [options]`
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
        Some("pgo-train") => {
            let rest = args.get(2..).unwrap_or_default();
            parse_pgo_train_args(rest, default_root).map(BenchSubcommand::PgoTrain)
        }
        Some("pgo-merge") => {
            let rest = args.get(2..).unwrap_or_default();
            parse_pgo_merge_args(rest).map(BenchSubcommand::PgoMerge)
        }
        Some(other) => Err(RookError::BenchmarkCliUsage {
            message: format!(
                "unknown rook-bench subcommand '{other}' (expected 'run-all', 'compare', 'pgo-train', or 'pgo-merge')"
            ),
        }),
        None => Err(RookError::BenchmarkCliUsage {
            message: "usage: rook-bench <run-all|compare|pgo-train|pgo-merge> [options]".to_owned(),
        }),
    }
}
