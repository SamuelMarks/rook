// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal filesystem, subprocess, and `PATH` discovery ports for `rook-bench` (`rook-bench::ports`).
//!
//! Decouples `rook-bench` from host I/O and external binaries (`Rscript`, `rook`, `hyperfine`)
//! so 100% of success and fault branches are deterministically verified across all platforms.

use crate::types::{DurationMicros, ProcessExitStatus};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Instant;

/// Resolves a relative `path` against `base`, normalizing `.` and lexical `..` segments
/// without adding Windows `\\?\` verbatim prefixes or requiring `path` to exist on disk.
///
/// # Arguments
/// * `base` - Anchor directory prepended when `path` lacks a root and `base` is non-empty.
/// * `path` - Candidate filesystem path to resolve.
///
/// # Returns
/// Anchor-independent [`PathBuf`] safe across child process `current_dir` changes.
#[must_use]
pub fn resolve_relative_path(base: &Path, path: &Path) -> PathBuf {
    if path.has_root() || base.as_os_str().is_empty() {
        return path.to_path_buf();
    }
    let mut resolved = base.to_path_buf();
    for component in path.components() {
        if component == Component::CurDir {
            continue;
        }
        if component == Component::ParentDir {
            let _ = resolved.pop();
        } else {
            resolved.push(component.as_os_str());
        }
    }
    resolved
}

/// Strongly typed subprocess invocation specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchCommandSpec {
    /// Executable path to invoke.
    pub binary: PathBuf,
    /// Ordered command-line arguments.
    pub args: Vec<OsString>,
    /// Working directory for the child process.
    pub working_dir: PathBuf,
    /// Explicit environment variable map applied after `env_clear()`.
    pub env: BTreeMap<String, String>,
}

/// Captured standard streams and exit status from a completed subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchCommandOutput {
    /// Exit status code (`0` denotes success).
    pub status: ProcessExitStatus,
    /// Captured UTF-8 (lossy-normalized) standard output.
    pub stdout: String,
    /// Captured UTF-8 (lossy-normalized) standard error.
    pub stderr: String,
}

/// Filesystem boundary port enabling deterministic in-memory fault injection in tests.
pub trait BenchFsPort {
    /// Reads an entire UTF-8 file from `path`.
    ///
    /// # Arguments
    /// * `path` - Target file path to read.
    ///
    /// # Returns
    /// File contents as a `String`.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading fails.
    fn read_to_string(&self, path: &Path) -> RookResult<String>;

    /// Reads raw bytes from `path`.
    ///
    /// # Arguments
    /// * `path` - Target file path to read.
    ///
    /// # Returns
    /// Owned byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading fails.
    fn read_bytes(&self, path: &Path) -> RookResult<Vec<u8>>;

    /// Writes `bytes` to `path`, replacing any existing file contents.
    ///
    /// # Arguments
    /// * `path` - Destination file path.
    /// * `bytes` - Raw bytes to write.
    ///
    /// # Returns
    /// `Ok(())` once `bytes` are written.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if writing fails.
    fn write_bytes(&self, path: &Path, bytes: &[u8]) -> RookResult<()>;

    /// Recursively creates `dir` and any missing parent directories.
    ///
    /// # Arguments
    /// * `dir` - Directory path to create.
    ///
    /// # Returns
    /// `Ok(())` when `dir` exists.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if directory creation fails.
    fn create_dir_all(&self, dir: &Path) -> RookResult<()>;

    /// Lists all files with extension `ext` directly inside `dir` in deterministic sorted order.
    ///
    /// # Arguments
    /// * `dir` - Directory to scan.
    /// * `ext` - File extension without leading dot (e.g., `"R"` or `"profraw"`).
    ///
    /// # Returns
    /// Sorted list of matching file paths (may be empty).
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading `dir` fails.
    fn list_files_with_ext(&self, dir: &Path, ext: &str) -> RookResult<Vec<PathBuf>>;

    /// Lists all immediate subdirectories inside `dir` in deterministic sorted order.
    ///
    /// # Arguments
    /// * `dir` - Parent directory to scan.
    ///
    /// # Returns
    /// Sorted list of immediate subdirectory paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading `dir` fails.
    fn list_subdirs(&self, dir: &Path) -> RookResult<Vec<PathBuf>>;

    /// Lists all `.R` files directly inside `dir` in deterministic sorted order.
    ///
    /// # Arguments
    /// * `dir` - Suite directory to scan.
    ///
    /// # Returns
    /// Sorted list of `.R` file paths (may be empty).
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading `dir` fails.
    fn list_r_files(&self, dir: &Path) -> RookResult<Vec<PathBuf>> {
        self.list_files_with_ext(dir, "R")
    }

    /// Checks whether `path` exists as a regular file.
    ///
    /// # Arguments
    /// * `path` - Candidate file path.
    ///
    /// # Returns
    /// `true` if `path` points to an existing regular file.
    fn is_file(&self, path: &Path) -> bool;

    /// Resolves `path` into an anchor-independent path safe across child `current_dir` changes.
    ///
    /// Virtual in-memory implementations default to returning `path` unchanged, while
    /// [`StdBenchFs`] anchors relative paths against [`std::env::current_dir`].
    ///
    /// # Arguments
    /// * `path` - Candidate filesystem path.
    ///
    /// # Returns
    /// Resolved [`PathBuf`].
    fn resolve_path(&self, path: &Path) -> PathBuf {
        path.to_path_buf()
    }
}

/// Production [`BenchFsPort`] backed by portable `std::fs` calls.
#[derive(Debug, Clone, Copy, Default)]
pub struct StdBenchFs;

impl BenchFsPort for StdBenchFs {
    /// Reads UTF-8 text from `path` via `std::fs::read_to_string`.
    ///
    /// # Arguments
    /// * `path` - File path to read.
    ///
    /// # Returns
    /// Owned UTF-8 string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `path` on failure.
    fn read_to_string(&self, path: &Path) -> RookResult<String> {
        fs::read_to_string(path).map_err(|err| RookError::io_with_path(path, err))
    }

    /// Reads raw bytes from `path` via `std::fs::read`.
    ///
    /// # Arguments
    /// * `path` - File path to read.
    ///
    /// # Returns
    /// Owned byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `path` on failure.
    fn read_bytes(&self, path: &Path) -> RookResult<Vec<u8>> {
        fs::read(path).map_err(|err| RookError::io_with_path(path, err))
    }

    /// Writes `bytes` to `path` via `std::fs::write`.
    ///
    /// # Arguments
    /// * `path` - Destination file path.
    /// * `bytes` - Byte slice to write.
    ///
    /// # Returns
    /// `Ok(())` on write completion.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `path` on failure.
    fn write_bytes(&self, path: &Path, bytes: &[u8]) -> RookResult<()> {
        fs::write(path, bytes).map_err(|err| RookError::io_with_path(path, err))
    }

    /// Creates `dir` and parents via `std::fs::create_dir_all`.
    ///
    /// # Arguments
    /// * `dir` - Directory path to create.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `dir` on failure.
    fn create_dir_all(&self, dir: &Path) -> RookResult<()> {
        fs::create_dir_all(dir).map_err(|err| RookError::io_with_path(dir, err))
    }

    /// Lists sorted files matching `ext` inside `dir`.
    ///
    /// # Arguments
    /// * `dir` - Directory path to scan.
    /// * `ext` - Extension without leading dot.
    ///
    /// # Returns
    /// Sorted vector of matching file paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `dir` if `read_dir` fails.
    fn list_files_with_ext(&self, dir: &Path, ext: &str) -> RookResult<Vec<PathBuf>> {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|err| RookError::io_with_path(dir, err))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        entries.sort();

        let mut matched = Vec::new();
        for path in entries {
            if path.extension().and_then(|item| item.to_str()) == Some(ext) {
                matched.push(path);
            }
        }
        Ok(matched)
    }

    /// Lists sorted immediate subdirectories inside `dir`.
    ///
    /// # Arguments
    /// * `dir` - Parent directory path.
    ///
    /// # Returns
    /// Sorted vector of immediate subdirectory paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `dir` if `read_dir` fails.
    fn list_subdirs(&self, dir: &Path) -> RookResult<Vec<PathBuf>> {
        let mut subdirs: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|err| RookError::io_with_path(dir, err))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        subdirs.sort();
        Ok(subdirs)
    }

    /// Checks `path.is_file()` on the host filesystem.
    ///
    /// # Arguments
    /// * `path` - Candidate file path.
    ///
    /// # Returns
    /// `true` when `path` is an existing regular file.
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    /// Resolves relative host paths against [`std::env::current_dir`] via [`resolve_relative_path`].
    ///
    /// # Arguments
    /// * `path` - Candidate host filesystem path.
    ///
    /// # Returns
    /// Absolute [`PathBuf`] anchored at the current working directory.
    fn resolve_path(&self, path: &Path) -> PathBuf {
        let cwd = std::env::current_dir().unwrap_or_default();
        resolve_relative_path(&cwd, path)
    }
}

/// Subprocess execution boundary port enabling deterministic scripted tests.
pub trait BenchProcessPort {
    /// Spawns `spec` and captures its exit status, `stdout`, and `stderr`.
    ///
    /// # Arguments
    /// * `spec` - [`BenchCommandSpec`] describing the child command.
    ///
    /// # Returns
    /// Captured [`BenchCommandOutput`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if process spawning fails.
    fn run_command(&self, spec: &BenchCommandSpec) -> RookResult<BenchCommandOutput>;
}

/// Production [`BenchProcessPort`] invoking `std::process::Command` with a sanitized environment.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsBenchProcessRunner;

impl BenchProcessPort for OsBenchProcessRunner {
    /// Executes `spec` as an OS child process with `env_clear()` + `spec.env`.
    ///
    /// # Arguments
    /// * `spec` - [`BenchCommandSpec`] to run.
    ///
    /// # Returns
    /// Completed [`BenchCommandOutput`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `spec.binary` if spawning fails.
    fn run_command(&self, spec: &BenchCommandSpec) -> RookResult<BenchCommandOutput> {
        let output = Command::new(&spec.binary)
            .args(&spec.args)
            .current_dir(&spec.working_dir)
            .env_clear()
            .envs(&spec.env)
            .output()
            .map_err(|err| RookError::io_with_path(&spec.binary, err))?;
        let status = ProcessExitStatus::from_raw(output.status.code().unwrap_or(-1));
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        Ok(BenchCommandOutput {
            status,
            stdout,
            stderr,
        })
    }
}

/// Ordered search-directory list used to locate external benchmark binaries (`Rscript`, `rook`, `hyperfine`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDiscoveryEnv {
    /// Candidate directories searched in order when no explicit `--*-bin` override is supplied.
    pub search_dirs: Vec<PathBuf>,
}

impl ToolDiscoveryEnv {
    /// Constructs a [`ToolDiscoveryEnv`] with explicit `search_dirs`.
    ///
    /// # Arguments
    /// * `search_dirs` - Ordered directory list to probe.
    ///
    /// # Returns
    /// Configured [`ToolDiscoveryEnv`].
    #[must_use]
    pub const fn new(search_dirs: Vec<PathBuf>) -> Self {
        Self { search_dirs }
    }

    /// Builds a [`ToolDiscoveryEnv`] from the current process `PATH` environment variable.
    ///
    /// # Returns
    /// [`ToolDiscoveryEnv`] populated from `PATH` (or empty if `PATH` is unset).
    #[must_use]
    pub fn from_host_path() -> Self {
        let raw = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::env::split_paths(&raw).collect();
        Self { search_dirs: dirs }
    }

    /// Resolves `program_name` either from an `explicit` CLI path or by scanning `self.search_dirs`.
    ///
    /// Probes both `<dir>/<program_name>` and `<dir>/<program_name>.exe` portably across Unix and Windows.
    ///
    /// # Arguments
    /// * `program_name` - Canonical executable name (e.g. `"Rscript"`, `"rook"`, `"hyperfine"`).
    /// * `explicit` - Optional user-supplied path override (`--*-bin`).
    /// * `fs` - [`BenchFsPort`] used to verify file existence.
    ///
    /// # Returns
    /// Verified [`PathBuf`] to the resolved executable.
    ///
    /// # Errors
    /// Returns [`RookError::BenchmarkCliUsage`] if `explicit` does not exist or `program_name`
    /// is not found in any `self.search_dirs` entry.
    pub fn resolve_binary(
        &self,
        program_name: &str,
        explicit: Option<&Path>,
        fs: &dyn BenchFsPort,
    ) -> RookResult<PathBuf> {
        if let Some(override_path) = explicit {
            let resolved = fs.resolve_path(override_path);
            if fs.is_file(&resolved) {
                return Ok(resolved);
            }
            return Err(RookError::BenchmarkCliUsage {
                message: format!(
                    "explicit '{program_name}' binary does not exist at '{}'",
                    override_path.display()
                ),
            });
        }

        let exe_variant = format!("{program_name}.exe");
        for dir in &self.search_dirs {
            let abs_dir = fs.resolve_path(dir);
            let candidates = [abs_dir.join(program_name), abs_dir.join(&exe_variant)];
            if let Some(found) = candidates.into_iter().find(|cand| fs.is_file(cand)) {
                return Ok(found);
            }
        }

        Err(RookError::BenchmarkCliUsage {
            message: format!(
                "required executable '{program_name}' was not found on PATH (pass --{program_name}-bin or install '{program_name}')"
            ),
        })
    }
}

/// Monotonic microsecond clock boundary port enabling deterministic timing in unit tests.
pub trait BenchClockPort {
    /// Returns monotonic elapsed microseconds since this clock's reference epoch.
    ///
    /// # Returns
    /// Elapsed [`DurationMicros`] since clock initialization.
    fn elapsed_micros(&self) -> DurationMicros;
}

/// Production [`BenchClockPort`] backed by [`std::time::Instant`].
#[derive(Debug, Clone, Copy)]
pub struct StdBenchClock {
    /// Monotonic reference instant captured when the clock was constructed.
    epoch: Instant,
}

impl StdBenchClock {
    /// Captures [`Instant::now`] as the reference epoch for a new [`StdBenchClock`].
    ///
    /// # Returns
    /// Newly initialized [`StdBenchClock`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
        }
    }
}

impl Default for StdBenchClock {
    /// Constructs a [`StdBenchClock`] anchored at [`Instant::now`].
    ///
    /// # Returns
    /// Default [`StdBenchClock`].
    fn default() -> Self {
        Self::new()
    }
}

impl BenchClockPort for StdBenchClock {
    /// Reads monotonic microseconds elapsed since `self.epoch`.
    ///
    /// # Returns
    /// Elapsed [`DurationMicros`].
    fn elapsed_micros(&self) -> DurationMicros {
        let raw = u64::try_from(self.epoch.elapsed().as_micros()).unwrap_or(u64::MAX);
        DurationMicros::from_micros(raw)
    }
}
