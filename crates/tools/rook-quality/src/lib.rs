// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unified workspace quality orchestrator (`rook-quality`).
//!
//! Coordinates `rustfmt`, `cargo-deny`, `clippy`, `rustdoc`, `rook-doc-check`, and
//! branch-level `cargo +nightly llvm-cov` (`rook-cov-check`) behind a strongly-typed,
//! dependency-injected command execution interface.

use rook_cov_check::{CoverageSummary, verify_json_str, verify_v8_coverage_dir};
use rook_doc_check::check_directory;
use rook_error::{RookError, RookResult};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Strongly-typed external command specification executed during quality verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityCommand {
    /// Human-readable gate name for error reporting.
    pub gate_name: &'static str,
    /// Executable program name.
    pub program: String,
    /// Ordered command-line arguments.
    pub args: Vec<String>,
    /// Extra environment variable `(key, value)` pairs injected for the child process.
    pub env: Vec<(String, String)>,
    /// Working directory for the command.
    pub cwd: PathBuf,
}

/// Output captured from a completed [`QualityCommand`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// Captured UTF-8 stdout stream.
    pub stdout: String,
    /// Captured UTF-8 stderr stream.
    pub stderr: String,
}

/// Abstraction over subprocess execution enabling fast, deterministic 100%-covered tests.
pub trait StepExecutor {
    /// Executes `cmd` and returns captured stdout/stderr when exit status is `0`.
    ///
    /// # Arguments
    /// * `cmd` - External command specification to execute.
    ///
    /// # Returns
    /// [`CommandOutput`] on zero exit code.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if process spawning fails, or
    /// [`RookError::ToolQualityGate`] if the process exits with a non-zero status.
    fn execute(&self, cmd: &QualityCommand) -> RookResult<CommandOutput>;
}

/// Production [`StepExecutor`] spawning real OS child processes via [`std::process::Command`].
#[derive(Debug, Clone, Copy, Default)]
pub struct OsStepExecutor;

impl StepExecutor for OsStepExecutor {
    /// Spawns `cmd` on the host OS and validates a zero exit code.
    ///
    /// # Arguments
    /// * `cmd` - External command specification to execute.
    ///
    /// # Returns
    /// Captured [`CommandOutput`] when the child process succeeds.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on spawn failure or [`RookError::ToolQualityGate`] on non-zero exit.
    fn execute(&self, cmd: &QualityCommand) -> RookResult<CommandOutput> {
        let mut process = Command::new(&cmd.program);
        process.args(&cmd.args).current_dir(&cmd.cwd);
        for (k, v) in &cmd.env {
            process.env(k, v);
        }
        let output = process
            .output()
            .map_err(|err| RookError::io_with_path(&cmd.program, err))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if output.status.success() {
            Ok(CommandOutput { stdout, stderr })
        } else {
            Err(RookError::ToolQualityGate {
                tool: cmd.gate_name,
                message: format!("command `{}` failed: {stderr}", cmd.program),
            })
        }
    }
}

/// Summary report returned after all six workspace quality gates succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualityReport {
    /// Number of files verified by `rook-doc-check`.
    pub checked_files: usize,
    /// Verified 100.00% coverage counts from `rook-cov-check`.
    pub coverage: CoverageSummary,
}

/// Builds the ordered list of external tool commands (`fmt`, `deny`, `clippy`, `rustdoc`, `llvm-cov`).
///
/// # Arguments
/// * `workspace_root` - Root directory of the `rook` Cargo workspace.
///
/// # Returns
/// Tuple of `(pre_commands, llvm_cov_json_command)`.
#[must_use]
pub fn build_gate_commands(workspace_root: &Path) -> (Vec<QualityCommand>, QualityCommand) {
    let cwd = workspace_root.to_path_buf();
    let target_dir = cwd.join("target").to_string_lossy().into_owned();
    let pre = vec![
        QualityCommand {
            gate_name: "rustfmt",
            program: "cargo".to_owned(),
            args: vec![
                "fmt".to_owned(),
                "--all".to_owned(),
                "--".to_owned(),
                "--check".to_owned(),
            ],
            env: Vec::new(),
            cwd: cwd.clone(),
        },
        QualityCommand {
            gate_name: "cargo-deny",
            program: "cargo".to_owned(),
            args: vec![
                "deny".to_owned(),
                "check".to_owned(),
                "licenses".to_owned(),
                "bans".to_owned(),
                "sources".to_owned(),
            ],
            env: Vec::new(),
            cwd: cwd.clone(),
        },
        QualityCommand {
            gate_name: "clippy",
            program: "cargo".to_owned(),
            args: vec![
                "clippy".to_owned(),
                "--workspace".to_owned(),
                "--all-targets".to_owned(),
                "--all-features".to_owned(),
                "--".to_owned(),
                "-D".to_owned(),
                "warnings".to_owned(),
            ],
            env: vec![("CARGO_TARGET_DIR".to_owned(), target_dir.clone())],
            cwd: cwd.clone(),
        },
        QualityCommand {
            gate_name: "rustdoc",
            program: "cargo".to_owned(),
            args: vec![
                "doc".to_owned(),
                "--workspace".to_owned(),
                "--no-deps".to_owned(),
                "--quiet".to_owned(),
            ],
            env: vec![
                ("RUSTDOCFLAGS".to_owned(), "-D warnings".to_owned()),
                ("CARGO_TARGET_DIR".to_owned(), target_dir.clone()),
            ],
            cwd: cwd.clone(),
        },
        QualityCommand {
            gate_name: "llvm-cov-clean",
            program: "cargo".to_owned(),
            args: vec![
                "+nightly".to_owned(),
                "llvm-cov".to_owned(),
                "clean".to_owned(),
                "--workspace".to_owned(),
            ],
            env: vec![("CARGO_TARGET_DIR".to_owned(), target_dir.clone())],
            cwd: cwd.clone(),
        },
    ];

    let cov_cmd = QualityCommand {
        gate_name: "llvm-cov",
        program: "cargo".to_owned(),
        args: vec![
            "+nightly".to_owned(),
            "llvm-cov".to_owned(),
            "--workspace".to_owned(),
            "--all-features".to_owned(),
            "--doctests".to_owned(),
            "--branch".to_owned(),
            "--json".to_owned(),
        ],
        env: vec![("CARGO_TARGET_DIR".to_owned(), target_dir)],
        cwd,
    };

    (pre, cov_cmd)
}

/// Runs all workspace quality gates (`rook-doc-check`, `fmt`, `deny`, `clippy`, `rustdoc`,
/// and `llvm-cov` + `rook-cov-check`) against `workspace_root`.
///
/// # Arguments
/// * `workspace_root` - Root directory of the Cargo workspace to validate.
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// [`QualityReport`] containing checked file count and verified 100% coverage metrics.
///
/// # Errors
/// Returns [`RookError`] immediately if any documentation, lint, license, doc, or
/// coverage check fails.
pub fn run_check_all(
    workspace_root: &Path,
    executor: &dyn StepExecutor,
) -> RookResult<QualityReport> {
    let checked_files = check_directory(workspace_root)?;
    let (pre_commands, cov_command) = build_gate_commands(workspace_root);
    for cmd in &pre_commands {
        let _ = executor.execute(cmd)?;
    }
    let cov_out = executor.execute(&cov_command)?;
    let coverage = verify_json_str(&cov_out.stdout)?;
    Ok(QualityReport {
        checked_files,
        coverage,
    })
}

/// Parses CLI arguments (`check-all [root_dir]`) and runs the full quality gate suite.
///
/// # Arguments
/// * `args` - Raw command-line arguments including `argv[0]`.
/// * `default_root` - Default workspace root directory used when `[root_dir]` is omitted.
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// Human-readable success summary line on passing all gates.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if arguments are invalid or any gate fails.
pub fn run_cli_with_executor(
    args: &[String],
    default_root: &Path,
    executor: &dyn StepExecutor,
) -> RookResult<String> {
    let subcommand = args.get(1).map(String::as_str);
    if subcommand == Some("check-v8-cov") {
        let Some(cov_dir) = args.get(2) else {
            return Err(RookError::ToolQualityGate {
                tool: "rook-quality",
                message: "usage: rook-quality check-v8-cov <v8_cov_dir>".to_owned(),
            });
        };
        let v8 = verify_v8_coverage_dir(
            Path::new(cov_dir),
            &["share/wasm/rook.mjs", "share/wasm/rook_worker.mjs"],
        )?;
        return Ok(format!(
            "rook-quality v8-cov ok: {} scripts; functions {}/{}, ranges {}/{}",
            v8.scripts_checked,
            v8.functions.covered,
            v8.functions.count,
            v8.ranges.covered,
            v8.ranges.count,
        ));
    }
    if subcommand != Some("check-all") {
        return Err(RookError::ToolQualityGate {
            tool: "rook-quality",
            message: "usage: rook-quality <check-all [workspace_root] | check-v8-cov <dir>>"
                .to_owned(),
        });
    }
    let root = args
        .get(2)
        .map_or_else(|| default_root.to_path_buf(), PathBuf::from);
    let report = run_check_all(&root, executor)?;
    Ok(format!(
        "rook-quality ok: {} files doc-checked; functions {}/{}, lines {}/{}, regions {}/{}, branches {}/{}",
        report.checked_files,
        report.coverage.functions.covered,
        report.coverage.functions.count,
        report.coverage.lines.covered,
        report.coverage.lines.count,
        report.coverage.regions.covered,
        report.coverage.regions.count,
        report.coverage.branches.covered,
        report.coverage.branches.count,
    ))
}

/// Top-level CLI entrypoint converting [`run_cli_with_executor`] outcome into [`std::process::ExitCode`].
///
/// # Arguments
/// * `args` - Command-line arguments including `argv[0]`.
/// * `default_root` - Fallback workspace root directory.
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// [`std::process::ExitCode::SUCCESS`] on `Ok`, or [`std::process::ExitCode::FAILURE`] on `Err`.
pub fn cli_exit_code(
    args: &[String],
    default_root: &Path,
    executor: &dyn StepExecutor,
) -> std::process::ExitCode {
    match run_cli_with_executor(args, default_root, executor) {
        Ok(summary) => {
            println!("{summary}");
            std::process::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            std::process::ExitCode::FAILURE
        }
    }
}
