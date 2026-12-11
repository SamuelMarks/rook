// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-quality`.

use rook_error::{RookError, RookResult, ensure};
use rook_quality::{
    CommandOutput, OsStepExecutor, QualityCommand, StepExecutor, cli_exit_code,
    run_cli_with_executor,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Configurable mock [`StepExecutor`] returning canned stdout or failing at a chosen gate.
struct StubExecutor {
    /// Optional gate name that should fail.
    fail_gate: Option<&'static str>,
    /// Canned stdout payload returned for `llvm-cov`.
    cov_json: &'static str,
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
        let stdout = if cmd.gate_name == "llvm-cov" {
            self.cov_json.to_owned()
        } else {
            String::new()
        };
        Ok(CommandOutput {
            stdout,
            stderr: String::new(),
        })
    }
}

/// Creates a tiny temporary workspace directory with 100% valid SPDX & Rust doc headers.
///
/// # Arguments
/// * `dir` - Target temporary directory path.
///
/// # Returns
/// `Ok(())` once fixture files are written.
///
/// # Errors
/// Returns [`RookError::Io`] if writing fixture files fails.
fn write_valid_mini_workspace(dir: &Path) -> RookResult<()> {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir)?;
    let lf = char::from(0x0A);
    fs::write(
        dir.join("Cargo.toml"),
        format!("# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception{lf}[package]{lf}"),
    )?;
    fs::write(
        dir.join("lib.rs"),
        format!("// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception{lf}//! Docs.{lf}"),
    )?;
    Ok(())
}

/// Verifies `OsStepExecutor` on succeeding, non-zero exiting, and missing-binary commands.
#[test]
fn os_step_executor_handles_success_failure_and_spawn_io_error() -> RookResult<()> {
    let exec = OsStepExecutor;
    let cwd = std::env::temp_dir();

    let ok_cmd = QualityCommand {
        gate_name: "rustc-version-test",
        program: "rustc".to_owned(),
        args: vec!["--version".to_owned()],
        env: vec![("ROOK_TEST_VAR".to_owned(), "hello".to_owned())],
        cwd: cwd.clone(),
    };
    let out = exec.execute(&ok_cmd)?;
    ensure(out.stdout.contains("rustc"), "env + stdout captured")?;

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

/// Verifies `cli_exit_code`, `run_cli_with_executor`, and the compiled `rook-quality` binary.
#[test]
fn cli_and_orchestrator_cover_all_success_and_error_paths() -> RookResult<()> {
    let passing_cov = r#"{"data":[{"totals":{"functions":{"count":1,"covered":1},"lines":{"count":1,"covered":1},"regions":{"count":1,"covered":1},"branches":{"count":1,"covered":1}}}]}"#;
    let tmp = std::env::temp_dir().join("rook_quality_mini_ws");
    write_valid_mini_workspace(&tmp)?;

    let ok_stub = StubExecutor {
        fail_gate: None,
        cov_json: passing_cov,
    };

    // Default root (2 args: `rook-quality check-all`) and explicit root (3 args).
    let args_default = vec!["rook-quality".to_owned(), "check-all".to_owned()];
    let code_ok = cli_exit_code(&args_default, &tmp, &ok_stub);
    ensure(code_ok == ExitCode::SUCCESS, "default root success")?;

    let args_explicit = vec![
        "rook-quality".to_owned(),
        "check-all".to_owned(),
        tmp.to_string_lossy().into_owned(),
    ];
    let summary = run_cli_with_executor(&args_explicit, Path::new("/unused"), &ok_stub)?;
    ensure(summary.contains("rook-quality ok"), "explicit root summary")?;

    // Bad subcommand -> FAILURE exit code.
    let bad_args = vec!["rook-quality".to_owned(), "unknown".to_owned()];
    let code_bad = cli_exit_code(&bad_args, &tmp, &ok_stub);
    ensure(code_bad == ExitCode::FAILURE, "bad subcommand fails")?;

    // Failing pre-command (`clippy`), failing `llvm-cov` command, failing cov JSON, and failing doc-check.
    let fail_clippy = StubExecutor {
        fail_gate: Some("clippy"),
        cov_json: passing_cov,
    };
    ensure(
        run_cli_with_executor(&args_default, &tmp, &fail_clippy).is_err(),
        "clippy failure",
    )?;

    let fail_cov_cmd = StubExecutor {
        fail_gate: Some("llvm-cov"),
        cov_json: passing_cov,
    };
    ensure(
        run_cli_with_executor(&args_default, &tmp, &fail_cov_cmd).is_err(),
        "llvm-cov cmd failure",
    )?;

    let fail_cov_json = StubExecutor {
        fail_gate: None,
        cov_json: "{}",
    };
    ensure(
        run_cli_with_executor(&args_default, &tmp, &fail_cov_json).is_err(),
        "bad cov json failure",
    )?;

    let missing_ws = PathBuf::from("/nonexistent_rook_ws_12345");
    ensure(
        run_cli_with_executor(&args_default, &missing_ws, &ok_stub).is_err(),
        "doc-check failure",
    )?;

    let _ = fs::remove_dir_all(&tmp);

    // `check-v8-cov` missing arg, valid directory, and invalid directory
    ensure(
        run_cli_with_executor(
            &["rook-quality".to_owned(), "check-v8-cov".to_owned()],
            Path::new("/unused"),
            &ok_stub,
        )
        .is_err(),
        "check-v8-cov requires <v8_cov_dir>",
    )?;
    let v8_dir = std::env::temp_dir().join(format!("rook_qual_v8_{}", std::process::id()));
    let _ = fs::remove_dir_all(&v8_dir);
    fs::create_dir_all(&v8_dir)?;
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

    // Invoke the real `rook-quality` binary with no args so `src/main.rs` is 100% covered!
    let bin_out = Command::new(env!("CARGO_BIN_EXE_rook-quality")).output()?;
    ensure(
        !bin_out.status.success(),
        "no-arg binary exits with failure",
    )
}
