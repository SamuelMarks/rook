// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Incremental affected-crate pre-commit runner and Python/Shell multi-language quality gates.

use crate::affected::{
    AffectedScope, ReverseDepGraph, WorkspaceCrateId, classify_staged_triggers,
    staged_has_workflow_yaml, staged_rust_docs_or_pub_changed,
};
use crate::ci_audit::audit_ci_workflow_file;
use crate::{QualityCommand, StepExecutor};
use rook_cov_check::{
    CoverageSummary, PythonCoverageSummary, trace_and_verify_shell_suite,
    verify_python_coverage_file,
};
use rook_doc_check::{DocCheckCache, StdDocFs, check_files_with_options};
use rook_error::RookResult;
use std::fs;
use std::path::{Path, PathBuf};

/// Canonical list of all 11 production `*.sh` scripts verified for 100.00% coverage and `shellcheck`.
pub const REPO_SHELL_TARGETS: [&str; 11] = [
    "benches/run_benchmarks.sh",
    "scripts/sh/lib/rook_error.sh",
    "scripts/sh/lib/rook_types.sh",
    "scripts/sh/run_cached_quality_tool.sh",
    "scripts/sh/ci_wasm_build.sh",
    "scripts/sh/ci_wasm_conformance.sh",
    "scripts/sh/ci_wasm_v8_coverage.sh",
    "scripts/sh/ci_package_unix_release.sh",
    "scripts/sh/ci_package_wasm_release.sh",
    "scripts/sh/ci_smoke_wasm_release.sh",
    "scripts/sh/ci_aggregate_release.sh",
];

/// Canonical list of all 4 `*.sh` test suites exercising [`REPO_SHELL_TARGETS`] at 100.00% coverage.
pub const REPO_SHELL_TESTS: [&str; 4] = [
    "scripts/sh/tests/test_rook_error_and_types.sh",
    "scripts/sh/tests/test_run_benchmarks.sh",
    "scripts/sh/tests/test_ci_wasm_scripts.sh",
    "scripts/sh/tests/test_ci_release_scripts.sh",
];

/// Configuration for `rook-quality pre-commit`.
pub struct PreCommitOptions {
    /// Whether to run `cargo nextest run` instead of `cargo test --lib --bins --tests`.
    pub use_nextest: bool,
    /// Explicit workspace-relative or absolute staged file paths (queried via `git diff --cached` if empty).
    pub staged_files: Vec<String>,
}

/// Optional language or policy stage executed during an incremental `pre-commit` run.
#[derive(Debug, PartialEq, Eq)]
pub enum ExecutedPreCommitStage {
    /// `cargo deny check licenses bans sources` executed.
    CargoDeny,
    /// `cargo test --doc` and `cargo doc --no-deps` executed.
    RustDocs,
    /// Python (`ruff`, `mypy`, `pytest` 100% branch cov) executed.
    PythonGates,
    /// Shell (`shellcheck` + 100% branch cov) executed.
    ShellGates,
    /// `.github/workflows/ci.yml` job provisioning & shell-manifest audit executed.
    CiWorkflowAudit,
}

/// Summary of gates executed during an incremental `rook-quality pre-commit` invocation.
#[derive(Debug, PartialEq, Eq)]
pub struct PreCommitReport {
    /// Number of staged files verified by `rook-doc-check`.
    pub doc_checked_files: usize,
    /// Resolved Rust crate verification scope.
    pub affected_scope: AffectedScope,
    /// Ordered list of optional language/policy stages executed during this run.
    pub executed_stages: Vec<ExecutedPreCommitStage>,
}

/// Runs `ruff format --check`, `ruff check`, `mypy`, `pytest --cov-branch`, and `verify_python_coverage_file`.
///
/// # Arguments
/// * `workspace_root` - Workspace root containing `pyproject.toml` and `scripts/py`.
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// Verified 100.00% [`PythonCoverageSummary`].
///
/// # Errors
/// Returns [`rook_error::RookError`] if `ruff`, `mypy`, `pytest`, or 100% Python branch coverage fails.
pub fn run_python_quality_gates(
    workspace_root: &Path,
    executor: &dyn StepExecutor,
) -> RookResult<PythonCoverageSummary> {
    let cwd = workspace_root.to_path_buf();
    let target_dir = cwd.join("target");
    let _ = fs::create_dir_all(&target_dir);
    let cov_json_path = target_dir.join("py_coverage.json");
    let cov_report_arg = format!("--cov-report=json:{}", cov_json_path.to_string_lossy());

    let commands = [
        QualityCommand {
            gate_name: "ruff-format",
            program: "ruff".to_owned(),
            args: vec![
                "format".to_owned(),
                "--check".to_owned(),
                "scripts/py".to_owned(),
            ],
            env: Vec::new(),
            cwd: cwd.clone(),
        },
        QualityCommand {
            gate_name: "ruff-check",
            program: "ruff".to_owned(),
            args: vec!["check".to_owned(), "scripts/py".to_owned()],
            env: Vec::new(),
            cwd: cwd.clone(),
        },
        QualityCommand {
            gate_name: "mypy",
            program: "mypy".to_owned(),
            args: vec!["scripts/py".to_owned()],
            env: Vec::new(),
            cwd: cwd.clone(),
        },
        QualityCommand {
            gate_name: "pytest-cov",
            program: "pytest".to_owned(),
            args: vec![
                "--cov=scripts/py/rook_scripts".to_owned(),
                "--cov-branch".to_owned(),
                cov_report_arg,
            ],
            env: Vec::new(),
            cwd,
        },
    ];
    for cmd in &commands {
        let _ = executor.execute(cmd)?;
    }
    verify_python_coverage_file(&cov_json_path)
}

/// Runs `shfmt -i 4 -bn -ci -sr -d`, `shellcheck --external-sources --enable=all --severity=style`,
/// and 100% shell function/line/branch coverage verification.
///
/// # Arguments
/// * `workspace_root` - Workspace root containing [`REPO_SHELL_TARGETS`] and [`REPO_SHELL_TESTS`].
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// Verified 100.00% [`CoverageSummary`] across all repository shell scripts.
///
/// # Errors
/// Returns [`rook_error::RookError`] if `shfmt`, `shellcheck`, or 100% shell coverage fails.
pub fn run_shell_quality_gates(
    workspace_root: &Path,
    executor: &dyn StepExecutor,
) -> RookResult<CoverageSummary> {
    let mut shfmt_args = vec![
        "-i".to_owned(),
        "4".to_owned(),
        "-bn".to_owned(),
        "-ci".to_owned(),
        "-sr".to_owned(),
        "-d".to_owned(),
    ];
    for rel in REPO_SHELL_TARGETS.iter().chain(REPO_SHELL_TESTS.iter()) {
        shfmt_args.push((*rel).to_owned());
    }
    let shfmt_cmd = QualityCommand {
        gate_name: "shfmt",
        program: "shfmt".to_owned(),
        args: shfmt_args,
        env: Vec::new(),
        cwd: workspace_root.to_path_buf(),
    };
    let _ = executor.execute(&shfmt_cmd)?;

    let mut args = vec![
        "--external-sources".to_owned(),
        "--enable=all".to_owned(),
        "--severity=style".to_owned(),
    ];
    for rel in REPO_SHELL_TARGETS.iter().chain(REPO_SHELL_TESTS.iter()) {
        args.push((*rel).to_owned());
    }
    let shellcheck_cmd = QualityCommand {
        gate_name: "shellcheck",
        program: "shellcheck".to_owned(),
        args,
        env: Vec::new(),
        cwd: workspace_root.to_path_buf(),
    };
    let _ = executor.execute(&shellcheck_cmd)?;
    trace_and_verify_shell_suite(
        workspace_root,
        &REPO_SHELL_TARGETS,
        &REPO_SHELL_TESTS,
        "sh",
        None,
    )
}

/// Executes incremental staged-file pre-commit quality gates with reverse-DAG crate scoping.
///
/// # Arguments
/// * `workspace_root` - Root directory of the Cargo workspace.
/// * `opts` - Parsed [`PreCommitOptions`].
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// [`PreCommitReport`] summarizing executed gates and affected crate scope.
///
/// # Errors
/// Returns [`rook_error::RookError`] if any triggered doc, license, Python, Shell, Clippy, or test gate fails.
pub fn run_precommit_gates(
    workspace_root: &Path,
    opts: &PreCommitOptions,
    executor: &dyn StepExecutor,
) -> RookResult<PreCommitReport> {
    let staged = resolve_staged_list(workspace_root, &opts.staged_files, executor)?;
    if staged.is_empty() {
        return Ok(PreCommitReport {
            doc_checked_files: 0,
            affected_scope: AffectedScope::ZeroRustCrates,
            executed_stages: Vec::new(),
        });
    }

    let doc_checked_files = run_staged_doc_check(workspace_root, &staged)?;
    let triggers = classify_staged_triggers(&staged);
    let mut executed_stages = Vec::new();

    let ci_yml = workspace_root.join(".github/workflows/ci.yml");
    let run_ci_audit =
        triggers.run_python_gates || triggers.run_shell_gates || staged_has_workflow_yaml(&staged);
    if run_ci_audit && ci_yml.is_file() {
        let _ = audit_ci_workflow_file(&ci_yml)?;
        executed_stages.push(ExecutedPreCommitStage::CiWorkflowAudit);
    }

    if triggers.run_cargo_deny {
        let deny_cmd = QualityCommand {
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
            cwd: workspace_root.to_path_buf(),
        };
        let _ = executor.execute(&deny_cmd)?;
        executed_stages.push(ExecutedPreCommitStage::CargoDeny);
    }

    if triggers.run_python_gates {
        let _ = run_python_quality_gates(workspace_root, executor)?;
        executed_stages.push(ExecutedPreCommitStage::PythonGates);
    }
    if triggers.run_shell_gates {
        let _ = run_shell_quality_gates(workspace_root, executor)?;
        executed_stages.push(ExecutedPreCommitStage::ShellGates);
    }

    let meta_cmd = QualityCommand {
        gate_name: "cargo-metadata",
        program: "cargo".to_owned(),
        args: vec![
            "metadata".to_owned(),
            "--no-deps".to_owned(),
            "--format-version".to_owned(),
            "1".to_owned(),
        ],
        env: Vec::new(),
        cwd: workspace_root.to_path_buf(),
    };
    let meta_out = executor.execute(&meta_cmd)?;
    let graph = ReverseDepGraph::from_cargo_metadata_json(&meta_out.stdout)?;
    let affected_scope = graph.resolve_scope(&staged);
    let ran_rust_docs = run_scoped_rust_gates(
        workspace_root,
        &affected_scope,
        &triggers.rust_files,
        opts.use_nextest,
        executor,
    )?;
    if ran_rust_docs {
        executed_stages.push(ExecutedPreCommitStage::RustDocs);
    }

    Ok(PreCommitReport {
        doc_checked_files,
        affected_scope,
        executed_stages,
    })
}

/// Resolves workspace-relative staged paths from `explicit` or `git diff --cached`.
///
/// # Arguments
/// * `workspace_root` - Workspace root directory for stripping absolute path prefixes.
/// * `explicit` - Explicit `--files` paths passed on the CLI.
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// Non-empty normalized workspace-relative file paths.
///
/// # Errors
/// Propagates `git diff` execution errors when `explicit` is empty.
fn resolve_staged_list(
    workspace_root: &Path,
    explicit: &[String],
    executor: &dyn StepExecutor,
) -> RookResult<Vec<String>> {
    let raw_items: Vec<String> = if explicit.is_empty() {
        let git_cmd = QualityCommand {
            gate_name: "git-diff-cached",
            program: "git".to_owned(),
            args: vec![
                "diff".to_owned(),
                "--cached".to_owned(),
                "--name-only".to_owned(),
                "--diff-filter=ACMR".to_owned(),
            ],
            env: Vec::new(),
            cwd: workspace_root.to_path_buf(),
        };
        let out = executor.execute(&git_cmd)?;
        out.stdout
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        explicit.to_vec()
    };

    let ws_prefix = format!("{}/", workspace_root.to_string_lossy().replace('\\', "/"));
    Ok(raw_items
        .into_iter()
        .map(|p| {
            let norm = p.replace('\\', "/");
            norm.strip_prefix(&ws_prefix).unwrap_or(&norm).to_owned()
        })
        .filter(|s| !s.trim().is_empty())
        .collect())
}

/// Runs `rook-doc-check` with `target/rook-doc-check-cache.json` across existing `staged` files.
///
/// # Arguments
/// * `workspace_root` - Workspace root directory.
/// * `staged` - Workspace-relative staged file paths.
///
/// # Returns
/// Number of non-ignored staged files verified.
///
/// # Errors
/// Returns [`rook_error::RookError`] on any documentation, SPDX, or `< 2,000`-line violation.
fn run_staged_doc_check(workspace_root: &Path, staged: &[String]) -> RookResult<usize> {
    let existing: Vec<PathBuf> = staged
        .iter()
        .map(|rel| workspace_root.join(rel))
        .filter(|p| p.is_file())
        .collect();
    let target_dir = workspace_root.join("target");
    let _ = fs::create_dir_all(&target_dir);
    let cache_path = target_dir.join("rook-doc-check-cache.json");
    let mut cache = DocCheckCache::load_or_empty(&cache_path);
    let checked = check_files_with_options(&existing, &StdDocFs, None, Some(&mut cache))?;
    let _ = cache.save_to(&cache_path);
    Ok(checked)
}

/// Runs `clippy`, `nextest`/`cargo test`, and conditional `rustdoc`/doctests for `scope`.
///
/// # Arguments
/// * `workspace_root` - Workspace root directory.
/// * `scope` - Resolved [`AffectedScope`].
/// * `rust_files` - Staged `.rs` relative paths.
/// * `use_nextest` - Whether to invoke `cargo nextest run`.
/// * `executor` - Subprocess executor implementation.
///
/// # Returns
/// `Ok(true)` if `cargo test --doc` and `cargo doc` were executed, `Ok(false)` otherwise.
///
/// # Errors
/// Propagates any `clippy`, test, doctest, or `rustdoc` failure.
fn run_scoped_rust_gates(
    workspace_root: &Path,
    scope: &AffectedScope,
    rust_files: &[String],
    use_nextest: bool,
    executor: &dyn StepExecutor,
) -> RookResult<bool> {
    let scope_flags = match scope {
        AffectedScope::ZeroRustCrates => return Ok(false),
        AffectedScope::SelectedCrates(crates) => package_flag_vec(crates),
        AffectedScope::FullWorkspace => vec!["--workspace".to_owned()],
    };

    let cwd = workspace_root.to_path_buf();
    let mut clippy_args = vec!["clippy".to_owned()];
    clippy_args.extend(scope_flags.clone());
    clippy_args.extend([
        "--all-targets".to_owned(),
        "--all-features".to_owned(),
        "--".to_owned(),
        "-D".to_owned(),
        "warnings".to_owned(),
    ]);
    let _ = executor.execute(&QualityCommand {
        gate_name: "clippy-affected",
        program: "cargo".to_owned(),
        args: clippy_args,
        env: Vec::new(),
        cwd: cwd.clone(),
    })?;

    let mut test_args = if use_nextest {
        vec!["nextest".to_owned(), "run".to_owned()]
    } else {
        vec!["test".to_owned()]
    };
    test_args.extend(scope_flags.clone());
    if !use_nextest {
        test_args.extend([
            "--lib".to_owned(),
            "--bins".to_owned(),
            "--tests".to_owned(),
        ]);
    }
    test_args.push("--all-features".to_owned());
    let _ = executor.execute(&QualityCommand {
        gate_name: "test-affected",
        program: "cargo".to_owned(),
        args: test_args,
        env: Vec::new(),
        cwd: cwd.clone(),
    })?;

    let need_docs = *scope == AffectedScope::FullWorkspace
        || staged_rust_docs_or_pub_changed(workspace_root, rust_files);
    if need_docs {
        let mut doctest_args = vec!["test".to_owned()];
        doctest_args.extend(scope_flags.clone());
        doctest_args.extend(["--doc".to_owned(), "--all-features".to_owned()]);
        let _ = executor.execute(&QualityCommand {
            gate_name: "doctest-affected",
            program: "cargo".to_owned(),
            args: doctest_args,
            env: Vec::new(),
            cwd: cwd.clone(),
        })?;

        let mut rustdoc_args = vec!["doc".to_owned()];
        rustdoc_args.extend(scope_flags);
        rustdoc_args.extend(["--no-deps".to_owned(), "--quiet".to_owned()]);
        let _ = executor.execute(&QualityCommand {
            gate_name: "rustdoc-affected",
            program: "cargo".to_owned(),
            args: rustdoc_args,
            env: Vec::new(),
            cwd,
        })?;
    }

    Ok(need_docs)
}

/// Formats `-p <crate_1> -p <crate_2> ...` Cargo package selection arguments.
///
/// # Arguments
/// * `crates` - Non-empty slice of [`WorkspaceCrateId`]s.
///
/// # Returns
/// Alternating `["-p", "<name>", ...]` vector.
fn package_flag_vec(crates: &[WorkspaceCrateId]) -> Vec<String> {
    let mut out = Vec::with_capacity(crates.len().saturating_mul(2));
    for c in crates {
        out.push("-p".to_owned());
        out.push(c.as_str().to_owned());
    }
    out
}
