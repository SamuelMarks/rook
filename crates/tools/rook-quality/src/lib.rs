// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unified multi-language (`*.rs`, `*.py`, `*.sh`, `.mjs`) workspace quality orchestrator (`rook-quality`).
//!
//! Coordinates incremental affected-crate `pre-commit` verification as well as full-workspace
//! `check-all` verification (`rook-doc-check`, `ruff`/`mypy`/`pytest` 100% branch coverage,
//! `shellcheck` + 100% shell branch coverage, `rustfmt`, `cargo-deny`, `clippy`, `rustdoc`,
//! and `cargo +nightly llvm-cov --branch`).

/// Strongly-typed Cargo workspace reverse-dependency DAG and staged-path classifier.
pub mod affected;
/// Strongly-typed CI workflow provisioning and script-manifest auditor.
pub mod ci_audit;
/// Incremental `pre-commit` orchestrator and Python/Shell quality gate runners.
pub mod precommit;

pub use affected::{
    AffectedScope, CrateManifestMeta, ReverseDepGraph, StagedGateTriggers, WorkspaceCrateId,
    classify_staged_triggers, staged_has_workflow_yaml, staged_rust_docs_or_pub_changed,
};
pub use ci_audit::{
    CiJobBlock, CiWorkflowAuditReport, audit_ci_workflow_file, audit_ci_workflow_str, parse_ci_jobs,
};
pub use precommit::{
    ExecutedPreCommitStage, PreCommitOptions, PreCommitReport, REPO_SHELL_TARGETS,
    REPO_SHELL_TESTS, run_precommit_gates, run_python_quality_gates, run_shell_quality_gates,
};

use rook_cov_check::{
    CoverageSummary, trace_and_verify_shell_suite, verify_json_str, verify_v8_coverage_dir,
};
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
#[derive(Debug, Clone, Copy)]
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

/// Summary report returned after all workspace quality gates succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualityReport {
    /// Number of files verified by `rook-doc-check`.
    pub checked_files: usize,
    /// Verified 100.00% Rust coverage counts from `rook-cov-check`.
    pub coverage: CoverageSummary,
}

/// Builds the ordered list of Rust workspace tool commands (`fmt`, `deny`, `clippy`, `rustdoc`, `llvm-cov`).
///
/// Omits ad-hoc `RUSTDOCFLAGS` environment overrides so Cargo target fingerprints never thrash
/// (`[workspace.lints.rustdoc] all = "deny"` enforces `-D warnings` natively in `Cargo.toml`).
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
            env: vec![("CARGO_TARGET_DIR".to_owned(), target_dir.clone())],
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

/// Runs all workspace quality gates (`rook-doc-check`, Python 100% gates, Shell 100% gates,
/// `fmt`, `deny`, `clippy`, `rustdoc`, and `llvm-cov` + `rook-cov-check`) against `workspace_root`.
///
/// # Arguments
/// * `workspace_root` - Root directory of the Cargo workspace to validate.
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// [`QualityReport`] containing checked file count and verified 100% coverage metrics.
///
/// # Errors
/// Returns [`RookError`] immediately if any documentation, Python, Shell, lint, license, doc,
/// or coverage check fails.
pub fn run_check_all(
    workspace_root: &Path,
    executor: &dyn StepExecutor,
) -> RookResult<QualityReport> {
    let checked_files = check_directory(workspace_root)?;
    let ci_yml = workspace_root.join(".github/workflows/ci.yml");
    if ci_yml.is_file() {
        let _ = audit_ci_workflow_file(&ci_yml)?;
    }
    if workspace_root.join("pyproject.toml").is_file() {
        let _ = run_python_quality_gates(workspace_root, executor)?;
    }
    if workspace_root
        .join("scripts/sh/lib/rook_error.sh")
        .is_file()
    {
        let _ = run_shell_quality_gates(workspace_root, executor)?;
    }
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

/// Parses `pre-commit` subcommand flags (`[--use-nextest] [--workspace <dir>] [--files ...]`).
///
/// # Arguments
/// * `tail` - CLI tokens following `"pre-commit"`.
/// * `default_root` - Fallback workspace root directory.
///
/// # Returns
/// `(workspace_root, PreCommitOptions)`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on unrecognized flags or missing `--workspace` directory.
fn parse_precommit_cli(
    tail: &[String],
    default_root: &Path,
) -> RookResult<(PathBuf, PreCommitOptions)> {
    let mut root = default_root.to_path_buf();
    let mut use_nextest = false;
    let mut staged_files = Vec::new();
    let mut idx: usize = 0;

    while let Some(tok) = tail.get(idx).map(String::as_str) {
        if tok == "--use-nextest" {
            use_nextest = true;
            idx = idx.saturating_add(1);
        } else if tok == "--workspace" {
            let Some(dir) = tail.get(idx.saturating_add(1)) else {
                return Err(RookError::ToolQualityGate {
                    tool: "rook-quality",
                    message: "missing directory after `--workspace`".to_owned(),
                });
            };
            root = PathBuf::from(dir);
            idx = idx.saturating_add(2);
        } else if tok == "--files" {
            idx = idx.saturating_add(1);
            while let Some(path) = tail.get(idx) {
                staged_files.push(path.clone());
                idx = idx.saturating_add(1);
            }
        } else {
            return Err(RookError::ToolQualityGate {
                tool: "rook-quality",
                message: format!("unrecognized pre-commit flag `{tok}`"),
            });
        }
    }

    Ok((
        root,
        PreCommitOptions {
            use_nextest,
            staged_files,
        },
    ))
}

/// Parses CLI arguments (`check-all`, `pre-commit`, `shell-cov`, `check-v8-cov`) and executes gates.
///
/// # Arguments
/// * `args` - Raw command-line arguments including `argv[0]`.
/// * `default_root` - Default workspace root directory used when `[root_dir]` is omitted.
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// Human-readable success summary line on passing all requested gates.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if arguments are invalid or any gate fails.
pub fn run_cli_with_executor(
    args: &[String],
    default_root: &Path,
    executor: &dyn StepExecutor,
) -> RookResult<String> {
    match args.get(1).map(String::as_str) {
        Some("check-v8-cov") => {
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
            Ok(format!(
                "rook-quality v8-cov ok: {} scripts; functions {}/{}, ranges {}/{}",
                v8.scripts_checked,
                v8.functions.covered,
                v8.functions.count,
                v8.ranges.covered,
                v8.ranges.count,
            ))
        }
        Some("shell-cov") => {
            let root = args
                .get(2)
                .map_or_else(|| default_root.to_path_buf(), PathBuf::from);
            let sh = trace_and_verify_shell_suite(
                &root,
                &REPO_SHELL_TARGETS,
                &REPO_SHELL_TESTS,
                "sh",
                None,
            )?;
            Ok(format!(
                "rook-quality shell-cov ok: functions {}/{}, lines {}/{}, branches {}/{}",
                sh.functions.covered,
                sh.functions.count,
                sh.lines.covered,
                sh.lines.count,
                sh.branches.covered,
                sh.branches.count,
            ))
        }
        Some("pre-commit") => {
            let tail = args.get(2..).unwrap_or(&[]);
            let (root, opts) = parse_precommit_cli(tail, default_root)?;
            let rep = run_precommit_gates(&root, &opts, executor)?;
            Ok(format!(
                "rook-quality pre-commit ok: {} file(s) doc-checked; scope={:?}",
                rep.doc_checked_files, rep.affected_scope
            ))
        }
        Some("check-all") => {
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
        _ => Err(RookError::ToolQualityGate {
            tool: "rook-quality",
            message: "usage: rook-quality <check-all [root] | pre-commit [--files ...] | shell-cov [root] | check-v8-cov <dir>>"
                .to_owned(),
        }),
    }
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
