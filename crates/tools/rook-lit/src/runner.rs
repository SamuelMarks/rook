// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Parallel sandboxed `lit` test runner with `%rook`, `%rook_fc1`, `%s`, and `%t` substitutions.
//!
//! Provides a pure-Rust cross-platform `InternalCrossPlatform` `RUN:` command parser and executor
//! (handling `&&` chaining, quoted paths with spaces, Windows backslashes, built-ins, timeouts, and
//! `CRLF` -> `LF` output normalization) alongside optional `ExternalShell` execution.

use crate::directives::parse_lit_directives;
use crate::filecheck::verify_filecheck;
use rayon::prelude::*;
use rook_error::{RookError, RookResult};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Execution backend mode for `RUN:` directives in [`LitConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LitRunnerMode {
    /// Pure-Rust cross-platform command tokenizer, built-in evaluator, and direct process spawner.
    InternalCrossPlatform,
    /// External shell executable invoked as `<program> <flag> <expanded_cmd>`.
    ExternalShell {
        /// Shell binary path or name (e.g., `"sh"` or `"cmd"`).
        program: String,
        /// Command-string switch passed before the expanded command (e.g., `"-c"` or `"/C"`).
        flag: String,
    },
}

/// Parallelism strategy governing suite-wide `rook-lit` test execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecutionParallelism {
    /// Parallel multi-core execution backed by `rayon` thread pools (default on native hosts).
    #[default]
    RayonThreadPool,
    /// Single-threaded sequential execution (selected automatically on `wasm32` / `wasm64` or `--threads=1`).
    SequentialInProcess,
}

impl ExecutionParallelism {
    /// Selects the default [`ExecutionParallelism`] for a host architecture name (`std::env::consts::ARCH`).
    ///
    /// # Arguments
    /// * `arch` - Architecture identifier (e.g., `"wasm32"`, `"wasm64"`, `"aarch64"`, `"x86_64"`).
    ///
    /// # Returns
    /// [`Self::SequentialInProcess`] for `"wasm32"` / `"wasm64"`, [`Self::RayonThreadPool`] otherwise.
    #[must_use]
    pub const fn for_env_arch(arch: &str) -> Self {
        if arch.eq_ignore_ascii_case("wasm32") || arch.eq_ignore_ascii_case("wasm64") {
            Self::SequentialInProcess
        } else {
            Self::RayonThreadPool
        }
    }
}

/// Lexer quote state used by [`tokenize_lit_argv`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuoteState {
    /// Outside quotes.
    Unquoted,
    /// Inside `'...'` single quotes.
    Single,
    /// Inside `"..."` double quotes.
    Double,
}

/// Configuration governing binary substitutions, sandboxes, runner mode, and timeouts for `rook-lit`.
#[derive(Debug, Clone)]
pub struct LitConfig {
    /// Path substituted for `%rook`.
    pub rook_bin: PathBuf,
    /// Path substituted for `%rook_fc1`.
    pub rook_fc1_bin: PathBuf,
    /// Parent directory under which isolated `%t` sandboxes are created.
    pub sandbox_root: PathBuf,
    /// Execution backend mode (`InternalCrossPlatform` by default).
    pub runner_mode: LitRunnerMode,
    /// Suite parallelism strategy (`RayonThreadPool` on native hosts, `SequentialInProcess` on WASM).
    pub parallelism: ExecutionParallelism,
    /// Maximum wall-clock duration permitted for each `RUN:` command.
    pub timeout: Duration,
}

impl LitConfig {
    /// Constructs a [`LitConfig`] using [`LitRunnerMode::InternalCrossPlatform`].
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
    pub const fn new(
        rook_bin: PathBuf,
        rook_fc1_bin: PathBuf,
        sandbox_root: PathBuf,
        timeout: Duration,
    ) -> Self {
        Self {
            rook_bin,
            rook_fc1_bin,
            sandbox_root,
            runner_mode: LitRunnerMode::InternalCrossPlatform,
            parallelism: ExecutionParallelism::for_env_arch(std::env::consts::ARCH),
            timeout,
        }
    }

    /// Returns a copy of `self` configured with explicit suite [`ExecutionParallelism`].
    ///
    /// # Arguments
    /// * `parallelism` - Desired [`ExecutionParallelism`] strategy.
    ///
    /// # Returns
    /// Updated [`LitConfig`].
    #[must_use]
    pub const fn with_parallelism(mut self, parallelism: ExecutionParallelism) -> Self {
        self.parallelism = parallelism;
        self
    }

    /// Returns a copy of `self` configured to execute commands via `shell_bin -c`.
    ///
    /// # Arguments
    /// * `shell_bin` - External shell program path or name.
    ///
    /// # Returns
    /// Updated [`LitConfig`].
    #[must_use]
    pub fn with_external_shell(mut self, shell_bin: impl Into<String>) -> Self {
        self.runner_mode = LitRunnerMode::ExternalShell {
            program: shell_bin.into(),
            flag: "-c".to_owned(),
        };
        self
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

/// Normalizes Windows `\r\n` (`CRLF`) sequences to `\n` (`LF`) before `FileCheck` verification.
///
/// # Arguments
/// * `raw` - Raw captured child stdout/stderr text.
///
/// # Returns
/// `LF`-normalized `String`.
#[must_use]
pub fn normalize_lit_output(raw: &str) -> String {
    raw.replace("\r\n", "\n")
}

/// Expands `%rook_fc1`, `%rook`, `%s`, and `%t` substitutions in a string or single token.
///
/// Note: `%rook_fc1` is expanded before `%rook` so `%rook` never corrupts `%rook_fc1`.
///
/// # Arguments
/// * `raw_cmd` - Unexpanded `RUN:` command or token string.
/// * `config` - Suite [`LitConfig`] supplying `%rook` and `%rook_fc1` paths.
/// * `source_file` - Path of the test file (`%s`).
/// * `temp_prefix` - Isolated temporary path stem (`%t`).
///
/// # Returns
/// Expanded string.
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

/// Splits a `RUN:` command line on top-level `&&` operators outside single or double quotes.
///
/// # Arguments
/// * `raw_line` - Raw `RUN:` command line.
///
/// # Returns
/// Ordered non-empty subcommand segments.
#[must_use]
pub fn split_and_chained_commands(raw_line: &str) -> Vec<String> {
    let cleaned = raw_line.replace("| FileCheck %s", "");
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut state = QuoteState::Unquoted;
    let mut chars = cleaned.chars().peekable();

    while let Some(ch) = chars.next() {
        match state {
            QuoteState::Unquoted => {
                if ch == '\'' {
                    state = QuoteState::Single;
                    current.push(ch);
                } else if ch == '"' {
                    state = QuoteState::Double;
                    current.push(ch);
                } else if ch == '&' && chars.peek() == Some(&'&') {
                    let _ = chars.next();
                    let trimmed = current.trim();
                    if !trimmed.is_empty() {
                        segments.push(trimmed.to_owned());
                    }
                    current.clear();
                } else {
                    current.push(ch);
                }
            }
            QuoteState::Single => {
                if ch == '\'' {
                    state = QuoteState::Unquoted;
                }
                current.push(ch);
            }
            QuoteState::Double => {
                if ch == '\\' && chars.next_if_eq(&'"').is_some() {
                    current.push('\\');
                    current.push('"');
                } else {
                    if ch == '"' {
                        state = QuoteState::Unquoted;
                    }
                    current.push(ch);
                }
            }
        }
    }
    let tail = current.trim();
    if !tail.is_empty() {
        segments.push(tail.to_owned());
    }
    segments
}

/// Tokenizes a single command segment into `argv` words, preserving quoted spaces and Windows `\` paths.
///
/// # Arguments
/// * `test_path` - Originating test path for error diagnostics.
/// * `segment` - Unchained single command string.
///
/// # Returns
/// Non-empty vector of unquoted tokens.
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] if quotes are unterminated.
pub fn tokenize_lit_argv(test_path: &Path, segment: &str) -> RookResult<Vec<String>> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut state = QuoteState::Unquoted;
    let mut chars = segment.chars().peekable();

    while let Some(ch) = chars.next() {
        match state {
            QuoteState::Unquoted => {
                if ch.is_whitespace() {
                    if in_token {
                        tokens.push(core::mem::take(&mut cur));
                        in_token = false;
                    }
                } else if ch == '\'' {
                    state = QuoteState::Single;
                    in_token = true;
                } else if ch == '"' {
                    state = QuoteState::Double;
                    in_token = true;
                } else {
                    cur.push(ch);
                    in_token = true;
                }
            }
            QuoteState::Single => {
                if ch == '\'' {
                    state = QuoteState::Unquoted;
                } else {
                    cur.push(ch);
                }
            }
            QuoteState::Double => {
                if ch == '"' {
                    state = QuoteState::Unquoted;
                } else if ch == '\\' && chars.next_if_eq(&'"').is_some() {
                    cur.push('"');
                } else {
                    cur.push(ch);
                }
            }
        }
    }

    if state != QuoteState::Unquoted {
        return Err(RookError::LitCheckFailure {
            path: test_path.to_path_buf(),
            message: format!("unterminated quote in RUN command `{segment}`"),
        });
    }
    if in_token {
        tokens.push(cur);
    }
    Ok(tokens)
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

/// Runs all `RUN:` commands in `spec` and verifies `spec.checks` against `LF`-normalized output.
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
        match &config.runner_mode {
            LitRunnerMode::InternalCrossPlatform => {
                for seg in split_and_chained_commands(raw_cmd) {
                    let raw_tokens = tokenize_lit_argv(test_path, &seg)?;
                    let tokens: Vec<String> = raw_tokens
                        .iter()
                        .map(|tok| expand_substitutions(tok, config, test_path, temp_stem))
                        .collect();
                    let out =
                        run_internal_tokens(test_path, &seg, &tokens, sandbox_dir, config.timeout)?;
                    combined_output.push_str(&out);
                }
            }
            LitRunnerMode::ExternalShell { program, flag } => {
                let expanded = expand_substitutions(raw_cmd, config, test_path, temp_stem);
                let mut cmd = Command::new(program);
                cmd.arg(flag).arg(&expanded);
                let out = spawn_and_wait_with_timeout(
                    test_path,
                    &expanded,
                    &mut cmd,
                    sandbox_dir,
                    config.timeout,
                )?;
                combined_output.push_str(&out);
            }
        }
    }
    let normalized = normalize_lit_output(&combined_output);
    if !spec.checks.is_empty() {
        verify_filecheck(test_path, &spec.checks, &normalized)?;
    }
    Ok(())
}

/// Evaluates built-in `lit` commands (`true`, `false`, `echo`, `exit`, `sleep`) or spawns an OS binary.
///
/// # Arguments
/// * `test_path` - Test file path for diagnostics.
/// * `display_cmd` - Original command segment for diagnostics.
/// * `tokens` - Substituted `argv` tokens.
/// * `cwd` - Sandbox working directory.
/// * `timeout` - Maximum permitted execution time.
///
/// # Returns
/// Captured UTF-8 command output.
///
/// # Errors
/// Returns [`RookError::Io`] on spawn failure or [`RookError::LitCheckFailure`] on non-zero exit/timeout.
pub fn run_internal_tokens(
    test_path: &Path,
    display_cmd: &str,
    tokens: &[String],
    cwd: &Path,
    timeout: Duration,
) -> RookResult<String> {
    let Some((prog, rest)) = tokens.split_first() else {
        return Ok(String::new());
    };
    match prog.as_str() {
        "true" => Ok(String::new()),
        "false" => Err(RookError::LitCheckFailure {
            path: test_path.to_path_buf(),
            message: format!("RUN command `{display_cmd}` failed with status 1"),
        }),
        "not" => {
            let Some((sub_prog, sub_rest)) = rest.split_first() else {
                return Err(RookError::LitCheckFailure {
                    path: test_path.to_path_buf(),
                    message: format!(
                        "RUN command `{display_cmd}` requires a subcommand after 'not'"
                    ),
                });
            };
            let mut cmd = Command::new(sub_prog);
            cmd.args(sub_rest);
            spawn_and_wait_with_expectation(test_path, display_cmd, &mut cmd, cwd, timeout, true)
        }
        "echo" => Ok(format!("{}\n", rest.join(" "))),
        "exit" => {
            let code = rest
                .first()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            if code == 0 {
                Ok(String::new())
            } else {
                Err(RookError::LitCheckFailure {
                    path: test_path.to_path_buf(),
                    message: format!("RUN command `{display_cmd}` exited with status {code}"),
                })
            }
        }
        "sleep" => {
            let secs = rest
                .first()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let target_dur = Duration::from_secs(secs);
            let start = Instant::now();
            while start.elapsed() < target_dur {
                if start.elapsed() >= timeout {
                    return Err(RookError::LitCheckFailure {
                        path: test_path.to_path_buf(),
                        message: format!("RUN command `{display_cmd}` timed out after {timeout:?}"),
                    });
                }
                thread::sleep(Duration::from_millis(2));
            }
            Ok(String::new())
        }
        _ => {
            let mut cmd = Command::new(prog);
            cmd.args(rest);
            spawn_and_wait_with_timeout(test_path, display_cmd, &mut cmd, cwd, timeout)
        }
    }
}

/// Spawns `cmd` in `cwd`, draining pipes on background threads to prevent 64 `KiB` pipe deadlocks
/// and enforcing `timeout` via non-blocking polling.
///
/// # Arguments
/// * `test_path` - Test file path for diagnostics.
/// * `display_cmd` - Human-readable command label.
/// * `cmd` - Configured [`Command`] ready to spawn.
/// * `cwd` - Sandbox working directory.
/// * `timeout` - Per-command wall-clock timeout.
///
/// # Returns
/// Combined stdout + stderr UTF-8 text when the child exits with status `0`.
///
/// # Errors
/// Returns [`RookError::Io`] if spawning fails, or [`RookError::LitCheckFailure`] on timeout or non-zero exit.
fn spawn_and_wait_with_timeout(
    test_path: &Path,
    display_cmd: &str,
    cmd: &mut Command,
    cwd: &Path,
    timeout: Duration,
) -> RookResult<String> {
    spawn_and_wait_with_expectation(test_path, display_cmd, cmd, cwd, timeout, false)
}

/// Spawns `cmd` in `cwd`, draining pipes and checking exit status against `expect_nonzero`.
///
/// # Arguments
/// * `test_path` - Test file path for diagnostics.
/// * `display_cmd` - Human-readable command label.
/// * `cmd` - Configured [`Command`] ready to spawn.
/// * `cwd` - Sandbox working directory.
/// * `timeout` - Per-command wall-clock timeout.
/// * `expect_nonzero` - When `true` (`not <cmd>`), expects a non-zero exit code.
///
/// # Returns
/// Combined stdout + stderr UTF-8 text when exit status matches `expect_nonzero`.
///
/// # Errors
/// Returns [`RookError::Io`] if spawning fails, or [`RookError::LitCheckFailure`] on timeout or unexpected exit code.
fn spawn_and_wait_with_expectation(
    test_path: &Path,
    display_cmd: &str,
    cmd: &mut Command,
    cwd: &Path,
    timeout: Duration,
    expect_nonzero: bool,
) -> RookResult<String> {
    let mut child = cmd
        .current_dir(cwd)
        .stdin(Stdio::null())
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
            if status.success() != expect_nonzero {
                return Ok(text);
            }
            return Err(RookError::LitCheckFailure {
                path: test_path.to_path_buf(),
                message: format!("RUN command `{display_cmd}` failed: {text}"),
            });
        }

        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(RookError::LitCheckFailure {
                path: test_path.to_path_buf(),
                message: format!("RUN command `{display_cmd}` timed out after {timeout:?}"),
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

    let indexed_results: Vec<RookResult<(PathBuf, LitOutcome)>> = match config.parallelism {
        ExecutionParallelism::RayonThreadPool => sorted
            .par_iter()
            .enumerate()
            .map(|(idx, path)| {
                let sandbox = config.sandbox_root.join(format!("lit_case_{idx}"));
                let outcome = run_lit_file(path, &sandbox, config)?;
                Ok((path.clone(), outcome))
            })
            .collect(),
        ExecutionParallelism::SequentialInProcess => sorted
            .iter()
            .enumerate()
            .map(|(idx, path)| {
                let sandbox = config.sandbox_root.join(format!("lit_case_{idx}"));
                let outcome = run_lit_file(path, &sandbox, config)?;
                Ok((path.clone(), outcome))
            })
            .collect(),
    };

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
