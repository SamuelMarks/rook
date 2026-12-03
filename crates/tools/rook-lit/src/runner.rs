// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Parallel sandboxed `lit` test runner with `%rook`, `%rook_fc1`, `%s`, and `%t` substitutions.
//!
//! Mirrors `llvm-project/flang/test/lit.cfg.py`, running `RUN:` shell lines inside
//! isolated per-test temporary sandboxes with deterministic `rayon` parallelism.

use crate::directives::parse_lit_directives;
use crate::filecheck::verify_filecheck;
use rayon::prelude::*;
use rook_error::{RookError, RookResult};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Configuration governing binary substitutions, sandboxes, shell, and timeouts for `rook-lit`.
#[derive(Debug, Clone)]
pub struct LitConfig {
    /// Path substituted for `%rook`.
    pub rook_bin: PathBuf,
    /// Path substituted for `%rook_fc1`.
    pub rook_fc1_bin: PathBuf,
    /// Parent directory under which isolated `%t` sandboxes are created.
    pub sandbox_root: PathBuf,
    /// Shell executable invoked with `-c` for `RUN:` commands (typically `"sh"`).
    pub shell_bin: String,
    /// Maximum wall-clock duration permitted for each `RUN:` command.
    pub timeout: Duration,
}

impl LitConfig {
    /// Constructs a [`LitConfig`] using POSIX `"sh"` as the command runner.
    ///
    /// # Arguments
    /// * `rook_bin` - Path substituted for `%rook`.
    /// * `rook_fc1_bin` - Path substituted for `%rook_fc1`.
    /// * `sandbox_root` - Parent directory for per-test sandboxes.
    /// * `timeout` - Per-command execution timeout.
    ///
    /// # Returns
    /// Configured [`LitConfig`].
    #[must_use]
    pub fn new(
        rook_bin: PathBuf,
        rook_fc1_bin: PathBuf,
        sandbox_root: PathBuf,
        timeout: Duration,
    ) -> Self {
        Self {
            rook_bin,
            rook_fc1_bin,
            sandbox_root,
            shell_bin: "sh".to_owned(),
            timeout,
        }
    }
}

/// Strongly-typed outcome of executing a single `rook-lit` test file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LitOutcome {
    /// All `RUN:` commands and `CHECK` assertions succeeded (`XFAIL` was `false`).
    Passed,
    /// Test was marked `XFAIL` and failed as expected.
    XFailed,
    /// Test was marked `XFAIL` yet unexpectedly succeeded (`XPASS`).
    UnexpectedPass,
    /// Test failed unexpectedly (`XFAIL` was `false`).
    Failed(
        /// Human-readable failure diagnostic.
        String,
    ),
}

/// Aggregated deterministic summary of a parallel `rook-lit` suite execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LitSuiteReport {
    /// Count of [`LitOutcome::Passed`] tests.
    pub passed: usize,
    /// Count of [`LitOutcome::XFailed`] tests.
    pub xfailed: usize,
    /// Ordered list of `(test_path, failure_reason)` for failed or `UnexpectedPass` tests.
    pub failures: Vec<(PathBuf, String)>,
}

/// Expands `%rook_fc1`, `%rook`, `%s`, and `%t` substitutions in a `RUN:` command string.
///
/// Note: `%rook_fc1` is expanded before `%rook` so `%rook` never corrupts `%rook_fc1`.
///
/// # Arguments
/// * `raw_cmd` - Unexpanded `RUN:` command string.
/// * `config` - Suite [`LitConfig`] supplying `%rook` and `%rook_fc1` paths.
/// * `source_file` - Path of the test file (`%s`).
/// * `temp_prefix` - Isolated temporary path stem (`%t`).
///
/// # Returns
/// Expanded shell command string.
#[must_use]
pub fn expand_substitutions(
    raw_cmd: &str,
    config: &LitConfig,
    source_file: &Path,
    temp_prefix: &Path,
) -> String {
    raw_cmd
        .replace("| FileCheck %s", "")
        .replace("%rook_fc1", &config.rook_fc1_bin.to_string_lossy())
        .replace("%rook", &config.rook_bin.to_string_lossy())
        .replace("%s", &source_file.to_string_lossy())
        .replace("%t", &temp_prefix.to_string_lossy())
        .trim()
        .to_owned()
}

/// Parses and executes a single `rook-lit` test file inside its isolated sandbox `sandbox_dir`.
///
/// # Arguments
/// * `test_path` - Path to the `.R`, `.hlrir`, `.rir`, or `.mlir` test file.
/// * `sandbox_dir` - Isolated directory dedicated to this test execution.
/// * `config` - Suite [`LitConfig`].
///
/// # Returns
/// [`LitOutcome`] classifying pass, expected failure, unexpected pass, or failure.
///
/// # Errors
/// Returns [`RookError::Io`] if reading `test_path` or creating `sandbox_dir` fails, or
/// [`RookError::LitDirective`] if directives in `test_path` are malformed.
pub fn run_lit_file(
    test_path: &Path,
    sandbox_dir: &Path,
    config: &LitConfig,
) -> RookResult<LitOutcome> {
    let source =
        fs::read_to_string(test_path).map_err(|e| RookError::io_with_path(test_path, e))?;
    let spec = parse_lit_directives(test_path, &source)?;

    fs::create_dir_all(sandbox_dir).map_err(|e| RookError::io_with_path(sandbox_dir, e))?;
    let temp_stem = sandbox_dir.join("tmp");

    let exec_result = execute_spec(test_path, &spec, sandbox_dir, &temp_stem, config);
    let _ = fs::remove_dir_all(sandbox_dir);

    Ok(match (spec.xfail, exec_result) {
        (false, Ok(())) => LitOutcome::Passed,
        (true, Err(_)) => LitOutcome::XFailed,
        (true, Ok(())) => LitOutcome::UnexpectedPass,
        (false, Err(err)) => LitOutcome::Failed(err.to_string()),
    })
}

/// Runs all `RUN:` commands in `spec` and verifies `spec.checks` against combined output.
///
/// # Arguments
/// * `test_path` - Originating test file path.
/// * `spec` - Parsed [`crate::directives::LitTestSpec`].
/// * `sandbox_dir` - Working directory for child commands.
/// * `temp_stem` - `%t` temporary file prefix inside `sandbox_dir`.
/// * `config` - Suite [`LitConfig`].
///
/// # Returns
/// `Ok(())` when all commands succeed and all `FileCheck` assertions match.
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] or [`RookError::Io`] on command failure, timeout,
/// or `FileCheck` mismatch.
fn execute_spec(
    test_path: &Path,
    spec: &crate::directives::LitTestSpec,
    sandbox_dir: &Path,
    temp_stem: &Path,
    config: &LitConfig,
) -> RookResult<()> {
    let mut combined_output = String::new();
    for raw_cmd in &spec.run_commands {
        let expanded = expand_substitutions(raw_cmd, config, test_path, temp_stem);
        let out = run_shell_with_timeout(test_path, &expanded, sandbox_dir, config)?;
        combined_output.push_str(&out);
    }
    if !spec.checks.is_empty() {
        verify_filecheck(test_path, &spec.checks, &combined_output)?;
    }
    Ok(())
}

/// Spawns `<shell_bin> -c <cmd_str>` in `cwd`, draining pipes on background threads to prevent
/// 64 `KiB` pipe deadlocks and enforcing `config.timeout` via non-blocking polling.
///
/// # Arguments
/// * `test_path` - Test file path for diagnostics.
/// * `cmd_str` - Expanded shell command line.
/// * `cwd` - Sandbox working directory.
/// * `config` - Suite configuration providing `shell_bin` and `timeout`.
///
/// # Returns
/// Combined stdout + stderr UTF-8 text when the command exits with status `0`.
///
/// # Errors
/// Returns [`RookError::Io`] if spawning `shell_bin` fails, or [`RookError::LitCheckFailure`]
/// if the command times out or exits with a non-zero status.
fn run_shell_with_timeout(
    test_path: &Path,
    cmd_str: &str,
    cwd: &Path,
    config: &LitConfig,
) -> RookResult<String> {
    let mut child = Command::new(&config.shell_bin)
        .arg("-c")
        .arg(cmd_str)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| RookError::io_with_path(test_path, e))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = thread::spawn(move || drain_pipe(stdout_pipe));
    let err_handle = thread::spawn(move || drain_pipe(stderr_pipe));

    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().ok().flatten() {
            let mut text = out_handle.join().unwrap_or_default();
            text.push_str(&err_handle.join().unwrap_or_default());
            if status.success() {
                return Ok(text);
            }
            return Err(RookError::LitCheckFailure {
                path: test_path.to_path_buf(),
                message: format!("RUN command `{cmd_str}` failed: {text}"),
            });
        }

        if start.elapsed() >= config.timeout {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(RookError::LitCheckFailure {
                path: test_path.to_path_buf(),
                message: format!(
                    "RUN command `{cmd_str}` timed out after {:?}",
                    config.timeout
                ),
            });
        }

        thread::sleep(Duration::from_millis(2));
    }
}

/// Reads an optional pipe stream to EOF and converts its bytes to a UTF-8 `String`.
///
/// # Arguments
/// * `pipe` - Optional piped child output stream.
///
/// # Returns
/// Captured UTF-8 text (empty if `pipe` is `None`).
fn drain_pipe<R: std::io::Read>(pipe: Option<R>) -> String {
    let mut buf = Vec::new();
    let _ = pipe.map(|mut r| r.read_to_end(&mut buf));
    String::from_utf8_lossy(&buf).into_owned()
}

/// Executes `test_files` in parallel using `rayon` and returns a deterministic [`LitSuiteReport`].
///
/// # Arguments
/// * `test_files` - Slice of test file paths to execute.
/// * `config` - Suite [`LitConfig`].
///
/// # Returns
/// [`LitSuiteReport`] when zero unexpected failures or `UnexpectedPass` outcomes occur.
///
/// # Errors
/// Returns any fatal [`RookError::Io`] / [`RookError::LitDirective`] error, or
/// [`RookError::LitCheckFailure`] summarizing all failing test files.
pub fn run_lit_suite(test_files: &[PathBuf], config: &LitConfig) -> RookResult<LitSuiteReport> {
    let mut sorted = test_files.to_vec();
    sorted.sort();

    let indexed_results: Vec<RookResult<(PathBuf, LitOutcome)>> = sorted
        .par_iter()
        .enumerate()
        .map(|(idx, path)| {
            let sandbox = config.sandbox_root.join(format!("lit_case_{idx}"));
            let outcome = run_lit_file(path, &sandbox, config)?;
            Ok((path.clone(), outcome))
        })
        .collect();

    let mut passed: usize = 0;
    let mut xfailed: usize = 0;
    let mut failures = Vec::new();

    for res in indexed_results {
        let (path, outcome) = res?;
        match outcome {
            LitOutcome::Passed => passed = passed.saturating_add(1),
            LitOutcome::XFailed => xfailed = xfailed.saturating_add(1),
            LitOutcome::UnexpectedPass => {
                failures.push((path, "XFAIL test unexpectedly passed (XPASS)".to_owned()));
            }
            LitOutcome::Failed(reason) => {
                failures.push((path, reason));
            }
        }
    }

    if failures.is_empty() {
        Ok(LitSuiteReport {
            passed,
            xfailed,
            failures,
        })
    } else {
        let summary = failures
            .iter()
            .map(|(p, msg)| format!("{}: {msg}", p.display()))
            .collect::<Vec<_>>()
            .join("; ");
        let first_path = failures.first().map_or_default(|(p, _)| p.clone());
        Err(RookError::LitCheckFailure {
            path: first_path,
            message: format!("{} lit test(s) failed: {summary}", failures.len()),
        })
    }
}
