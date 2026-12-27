// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and 100% branch-coverage tests for `rook-quality`.

/// Reverse-DAG affected-crate and multi-language `pre-commit` tests.
mod affected_precommit_tests;
/// CI workflow job-provisioning and shell-manifest auditor tests.
mod ci_audit_tests;

use rook_error::{RookError, RookResult, ensure};
use rook_quality::{
    CommandOutput, OsStepExecutor, QualityCommand, QualityReport, REPO_SHELL_TARGETS,
    REPO_SHELL_TESTS, StepExecutor, cli_exit_code, run_cli_with_executor,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic counter isolating temporary workspaces across parallel test threads.
static WS_NONCE: AtomicU64 = AtomicU64::new(1);

/// Creates a unique temporary directory path for `rook-quality` tests.
///
/// # Arguments
/// * `label` - Descriptive directory suffix.
///
/// # Returns
/// Fresh empty directory path.
///
/// # Errors
/// Returns [`RookError::Io`] if directory creation fails.
pub fn make_ws_dir(label: &str) -> RookResult<PathBuf> {
    let n = WS_NONCE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rook_qual_ws_{}_{n}_{label}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Configurable mock [`StepExecutor`] returning canned stdout or failing at a chosen gate.
pub struct StubExecutor {
    /// Optional gate name that should fail.
    pub fail_gate: Option<&'static str>,
    /// Canned stdout payload returned for `llvm-cov`.
    pub cov_json: &'static str,
    /// Canned stdout payload returned for `cargo-metadata`.
    pub metadata_json: String,
    /// Canned stdout payload returned for `git-diff-cached`.
    pub git_diff_stdout: String,
    /// Optional 100% Python coverage JSON written when `pytest-cov` runs.
    pub py_cov_json: Option<(PathBuf, &'static str)>,
}

impl StepExecutor for StubExecutor {
    /// Simulates running `cmd` without spawning recursive Cargo builds.
    ///
    /// # Arguments
    /// * `cmd` - Command specification under test.
    ///
    /// # Returns
    /// Canned [`CommandOutput`] unless `self.fail_gate == Some(cmd.gate_name)`.
    ///
    /// # Errors
    /// Returns [`RookError::ToolQualityGate`] when configured to fail on `cmd.gate_name`.
    fn execute(&self, cmd: &QualityCommand) -> RookResult<CommandOutput> {
        if self.fail_gate == Some(cmd.gate_name) {
            return Err(RookError::ToolQualityGate {
                tool: cmd.gate_name,
                message: "simulated failure".to_owned(),
            });
        }
        if cmd.gate_name == "pytest-cov"
            && let Some((ws_root, payload)) = &self.py_cov_json
        {
            let target_dir = ws_root.join("target");
            let _ = fs::create_dir_all(&target_dir);
            let _ = fs::write(target_dir.join("py_coverage.json"), payload);
        }
        let stdout = match cmd.gate_name {
            "llvm-cov" => self.cov_json.to_owned(),
            "cargo-metadata" => self.metadata_json.clone(),
            "git-diff-cached" => self.git_diff_stdout.clone(),
            _ => String::new(),
        };
        Ok(CommandOutput {
            stdout,
            stderr: String::new(),
        })
    }
}

/// Passing `llvm-cov --json` fixture string.
pub const PASSING_LLVM_COV_JSON: &str = r#"{"data":[{"totals":{"functions":{"count":1,"covered":1},"lines":{"count":1,"covered":1},"regions":{"count":1,"covered":1},"branches":{"count":1,"covered":1}}}]}"#;

/// Passing `coverage.py` JSON fixture string.
pub const PASSING_PY_COV_JSON: &str = r#"{"files":{"a.py":{"summary":{"num_statements":2,"covered_lines":2,"missing_lines":0,"excluded_lines":0,"num_branches":2,"missing_branches":0}}},"totals":{"num_statements":2,"covered_lines":2,"missing_lines":0,"excluded_lines":0,"num_branches":2,"missing_branches":0}}"#;

/// Creates a minimal Rust-only workspace directory with 100% valid SPDX & Rust doc headers.
///
/// # Arguments
/// * `dir` - Target temporary directory path.
///
/// # Returns
/// `Ok(())` once fixture files are written.
///
/// # Errors
/// Returns [`RookError::Io`] if writing fixture files fails.
pub fn write_valid_mini_workspace(dir: &Path) -> RookResult<()> {
    fs::create_dir_all(dir)?;
    fs::write(
        dir.join("Cargo.toml"),
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n[package]\n",
    )?;
    fs::write(
        dir.join("lib.rs"),
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! Docs.\n",
    )?;
    Ok(())
}

/// Populates valid 100%-documented and 100%-covered stub `.py` and `.sh` files inside `ws`.
///
/// # Arguments
/// * `ws` - Target temporary workspace root.
///
/// # Returns
/// `Ok(())` after writing `pyproject.toml` and all [`REPO_SHELL_TARGETS`] / [`REPO_SHELL_TESTS`].
///
/// # Errors
/// Returns [`RookError::Io`] on write failure.
pub fn populate_py_and_sh_fixtures(ws: &Path) -> RookResult<()> {
    fs::write(
        ws.join("pyproject.toml"),
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n[tool.pytest]\n",
    )?;
    let mut call_lines = String::new();
    for (idx, rel) in REPO_SHELL_TARGETS.iter().enumerate() {
        let fn_name = format!("stub_fn_{idx}");
        let script = format!(
            "#!/bin/sh\n# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n# @file {rel}\n# @module m_{idx}\n# @brief Stub.\nset -eu\n# @function {fn_name}\n# @noargs\n# @return Exit 0.\n# @error none\n{fn_name}() {{\n    x=1\n}}\n"
        );
        let full = ws.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&full, script)?;
        call_lines.push_str(". \"./");
        call_lines.push_str(rel);
        call_lines.push_str("\"\n");
        call_lines.push_str(&fn_name);
        call_lines.push('\n');
    }
    for (t_idx, test_rel) in REPO_SHELL_TESTS.iter().enumerate() {
        let body = if t_idx == 0 {
            call_lines.as_str()
        } else {
            "y=1\n"
        };
        let script = format!(
            "#!/bin/sh\n# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n# @file {test_rel}\n# @module t_{t_idx}\n# @brief Test.\nset -eu\n# @function run_t_{t_idx}\n# @noargs\n# @return Exit 0.\n# @error none\nrun_t_{t_idx}() {{\n{body}}}\nrun_t_{t_idx}\n"
        );
        let full = ws.join(test_rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&full, script)?;
    }
    Ok(())
}

/// Verifies `OsStepExecutor` and derived struct traits on succeeding, failing, and missing commands.
#[test]
fn os_step_executor_handles_success_failure_and_spawn_io_error() -> RookResult<()> {
    let exec = OsStepExecutor;
    let exec_copy = exec;
    let cwd = std::env::temp_dir();

    let ok_cmd = QualityCommand {
        gate_name: "rustc-version-test",
        program: "rustc".to_owned(),
        args: vec!["--version".to_owned()],
        env: vec![("ROOK_TEST_VAR".to_owned(), "hello".to_owned())],
        cwd: cwd.clone(),
    };
    let ok_clone = ok_cmd.clone();
    ensure(
        ok_cmd == ok_clone && !format!("{exec_copy:?}{ok_clone:?}").is_empty(),
        "cmd eq/debug",
    )?;
    let out = exec.execute(&ok_cmd)?;
    let out_clone = out.clone();
    ensure(
        out == out_clone && !format!("{out_clone:?}").is_empty() && out.stdout.contains("rustc"),
        "env + stdout captured",
    )?;

    let fail_cmd = QualityCommand {
        gate_name: "fail-test",
        program: env!("CARGO_BIN_EXE_rook-quality").to_owned(),
        args: vec!["invalid-subcommand".to_owned()],
        env: Vec::new(),
        cwd: cwd.clone(),
    };
    ensure(
        matches!(
            exec.execute(&fail_cmd),
            Err(RookError::ToolQualityGate { .. })
        ),
        "non-zero exit fails",
    )?;

    let missing_bin = QualityCommand {
        gate_name: "missing-bin",
        program: "/nonexistent_rook_binary_99999".to_owned(),
        args: Vec::new(),
        env: Vec::new(),
        cwd,
    };
    ensure(
        matches!(exec.execute(&missing_bin), Err(RookError::Io(_))),
        "missing binary Io error",
    )
}

/// Verifies `check-all` (Rust-only + multi-language Python/Shell) and `shell-cov` CLI subcommands.
#[test]
fn check_all_and_shell_cov_cover_rust_python_and_shell_branches() -> RookResult<()> {
    let tmp = make_ws_dir("check_all")?;
    write_valid_mini_workspace(&tmp)?;

    let ok_stub = StubExecutor {
        fail_gate: None,
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: String::new(),
        git_diff_stdout: String::new(),
        py_cov_json: Some((tmp.clone(), PASSING_PY_COV_JSON)),
    };

    let args_default = vec!["rook-quality".to_owned(), "check-all".to_owned()];
    ensure(
        cli_exit_code(&args_default, &tmp, &ok_stub) == ExitCode::SUCCESS,
        "default Rust-only check-all succeeds",
    )?;

    // Upgrade `tmp` into a full multi-language workspace (`pyproject.toml` + `scripts/sh`).
    populate_py_and_sh_fixtures(&tmp)?;
    let args_explicit = vec![
        "rook-quality".to_owned(),
        "check-all".to_owned(),
        tmp.to_string_lossy().into_owned(),
    ];
    let summary = run_cli_with_executor(&args_explicit, Path::new("/unused"), &ok_stub)?;
    ensure(
        summary.contains("rook-quality ok"),
        "multi-lang check-all summary",
    )?;

    let rep = rook_quality::run_check_all(&tmp, &ok_stub)?;
    let rep_copy: QualityReport = rep;
    ensure(
        rep == rep_copy && !format!("{rep_copy:?}").is_empty(),
        "QualityReport eq/debug",
    )?;

    // Exercise `.github/workflows/ci.yml` branch inside `run_check_all` (valid + broken).
    let wf_dir = tmp.join(".github/workflows");
    fs::create_dir_all(&wf_dir)?;
    fs::copy(
        ci_audit_tests::repo_ci_workflow_path(),
        wf_dir.join("ci.yml"),
    )?;
    let _ = rook_quality::run_check_all(&tmp, &ok_stub)?;
    fs::write(wf_dir.join("ci.yml"), "name: Broken\n")?;
    ensure(
        rook_quality::run_check_all(&tmp, &ok_stub).is_err(),
        "broken ci.yml fails run_check_all",
    )?;
    let _ = fs::remove_dir_all(tmp.join(".github"));

    // Exercise `shell-cov` default root, explicit root, and failure.
    let sh_msg1 = run_cli_with_executor(
        &["rook-quality".to_owned(), "shell-cov".to_owned()],
        &tmp,
        &ok_stub,
    )?;
    let sh_msg2 = run_cli_with_executor(
        &[
            "rook-quality".to_owned(),
            "shell-cov".to_owned(),
            tmp.to_string_lossy().into_owned(),
        ],
        Path::new("/unused"),
        &ok_stub,
    )?;
    ensure(
        sh_msg1.contains("shell-cov ok") && sh_msg2 == sh_msg1,
        "shell-cov default and explicit root",
    )?;
    ensure(
        run_cli_with_executor(
            &["rook-quality".to_owned(), "shell-cov".to_owned()],
            Path::new("/nonexistent_ws_999"),
            &ok_stub,
        )
        .is_err(),
        "shell-cov propagates error",
    )?;

    // Failing Python gate & failing Shell gate inside `check-all`.
    let fail_mypy = StubExecutor {
        fail_gate: Some("mypy"),
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: String::new(),
        git_diff_stdout: String::new(),
        py_cov_json: None,
    };
    let fail_shellcheck = StubExecutor {
        fail_gate: Some("shellcheck"),
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: String::new(),
        git_diff_stdout: String::new(),
        py_cov_json: Some((tmp.clone(), PASSING_PY_COV_JSON)),
    };
    ensure(
        run_cli_with_executor(&args_default, &tmp, &fail_mypy).is_err()
            && run_cli_with_executor(&args_default, &tmp, &fail_shellcheck).is_err(),
        "python and shell failures in check-all propagate",
    )?;
    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

/// Verifies `check-all` Rust failures, `check-v8-cov`, unknown subcommands, and `main.rs` binary.
#[test]
fn v8_cov_error_paths_and_binary_entrypoint_cover_all_branches() -> RookResult<()> {
    let tmp = make_ws_dir("errors_v8")?;
    write_valid_mini_workspace(&tmp)?;
    let args_default = vec!["rook-quality".to_owned(), "check-all".to_owned()];
    let ok_stub = StubExecutor {
        fail_gate: None,
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: String::new(),
        git_diff_stdout: String::new(),
        py_cov_json: None,
    };

    ensure(
        cli_exit_code(
            &["rook-quality".to_owned(), "unknown".to_owned()],
            &tmp,
            &ok_stub,
        ) == ExitCode::FAILURE,
        "unknown subcommand fails",
    )?;

    for bad_stub in [
        StubExecutor {
            fail_gate: Some("clippy"),
            cov_json: PASSING_LLVM_COV_JSON,
            metadata_json: String::new(),
            git_diff_stdout: String::new(),
            py_cov_json: None,
        },
        StubExecutor {
            fail_gate: Some("llvm-cov"),
            cov_json: PASSING_LLVM_COV_JSON,
            metadata_json: String::new(),
            git_diff_stdout: String::new(),
            py_cov_json: None,
        },
        StubExecutor {
            fail_gate: None,
            cov_json: "{}",
            metadata_json: String::new(),
            git_diff_stdout: String::new(),
            py_cov_json: None,
        },
    ] {
        ensure(
            run_cli_with_executor(&args_default, &tmp, &bad_stub).is_err(),
            "Rust gate or cov JSON failure",
        )?;
    }
    ensure(
        run_cli_with_executor(&args_default, Path::new("/nonexistent_ws_12345"), &ok_stub).is_err(),
        "doc-check failure",
    )?;
    let _ = fs::remove_dir_all(&tmp);

    ensure(
        run_cli_with_executor(
            &["rook-quality".to_owned(), "check-v8-cov".to_owned()],
            Path::new("/unused"),
            &ok_stub,
        )
        .is_err(),
        "check-v8-cov requires <v8_cov_dir>",
    )?;

    let v8_dir = make_ws_dir("v8")?;
    fs::write(
        v8_dir.join("coverage-0.json"),
        r#"{"result":[
            {"url":"file:///share/wasm/rook.mjs","functions":[{"functionName":"f","isBlockCoverage":true,"ranges":[{"startOffset":0,"endOffset":10,"count":1}]}]},
            {"url":"file:///share/wasm/rook_worker.mjs","functions":[{"functionName":"w","isBlockCoverage":true,"ranges":[{"startOffset":0,"endOffset":10,"count":1}]}]}
        ]}"#,
    )?;
    let v8_msg = run_cli_with_executor(
        &[
            "rook-quality".to_owned(),
            "check-v8-cov".to_owned(),
            v8_dir.to_string_lossy().into_owned(),
        ],
        Path::new("/unused"),
        &ok_stub,
    )?;
    let _ = fs::remove_dir_all(&v8_dir);
    ensure(v8_msg.contains("v8-cov ok"), "check-v8-cov passing summary")?;
    ensure(
        run_cli_with_executor(
            &[
                "rook-quality".to_owned(),
                "check-v8-cov".to_owned(),
                "/nonexistent_v8_cov_dir_99999".to_owned(),
            ],
            Path::new("/unused"),
            &ok_stub,
        )
        .is_err(),
        "check-v8-cov propagates verification error",
    )?;

    let bin_out = Command::new(env!("CARGO_BIN_EXE_rook-quality")).output()?;
    ensure(
        !bin_out.status.success(),
        "no-arg binary exits with failure",
    )
}
