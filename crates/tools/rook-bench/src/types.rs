// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly typed domain primitives and measurement records for `rook-bench` (`rook-bench::types`).
//!
//! Eliminates primitive obsession across CLI configuration, `hyperfine` telemetry parsing,
//! differential parity verification, and `BENCHMARKS.md` table rendering.

use core::fmt;
use core::num::NonZeroU32;
use rook_error::{RookError, RookResult};
use std::path::{Path, PathBuf};

/// Validated `hyperfine --warmup <N>` iteration count (`>= 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarmupRuns(
    /// Underlying warmup iteration count.
    u32,
);

impl WarmupRuns {
    /// Constructs a [`WarmupRuns`] wrapper around `count`.
    ///
    /// # Arguments
    /// * `count` - Number of warmup executions before timed samples begin.
    ///
    /// # Returns
    /// Initialized [`WarmupRuns`].
    #[must_use]
    pub const fn new(count: u32) -> Self {
        Self(count)
    }

    /// Returns the raw warmup run count.
    ///
    /// # Returns
    /// Warmup iteration count as `u32`.
    #[must_use]
    pub const fn count(self) -> u32 {
        self.0
    }
}

impl fmt::Display for WarmupRuns {
    /// Formats [`WarmupRuns`] as its decimal integer count.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// [`fmt::Result`] indicating whether formatting succeeded.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to `f` fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Validated positive `hyperfine --runs <N>` sample count (`>= 1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeasuredRuns(
    /// Guaranteed non-zero timed sample count.
    NonZeroU32,
);

impl MeasuredRuns {
    /// Validates that `raw >= 1` and constructs [`MeasuredRuns`].
    ///
    /// # Arguments
    /// * `raw` - Requested number of timed runs per command.
    ///
    /// # Returns
    /// Validated [`MeasuredRuns`] when `raw >= 1`.
    ///
    /// # Errors
    /// Returns [`RookError::BenchmarkCliUsage`] when `raw == 0`.
    pub fn try_new(raw: u32) -> RookResult<Self> {
        NonZeroU32::new(raw)
            .map(Self)
            .ok_or_else(|| RookError::BenchmarkCliUsage {
                message: "--runs must be >= 1".to_owned(),
            })
    }

    /// Returns the raw positive sample count.
    ///
    /// # Returns
    /// Timed iteration count as `u32` (`>= 1`).
    #[must_use]
    pub const fn count(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for MeasuredRuns {
    /// Formats [`MeasuredRuns`] as its decimal integer count.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// [`fmt::Result`] indicating whether formatting succeeded.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to `f` fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.get())
    }
}

/// Wall-clock duration measured in integer microseconds (`10^-6` seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DurationMicros(
    /// Duration value in microseconds.
    u64,
);

impl DurationMicros {
    /// Constructs [`DurationMicros`] from raw `micros`.
    ///
    /// # Arguments
    /// * `micros` - Duration in microseconds.
    ///
    /// # Returns
    /// Wrapped [`DurationMicros`].
    #[must_use]
    pub const fn from_micros(micros: u64) -> Self {
        Self(micros)
    }

    /// Returns the underlying duration in microseconds.
    ///
    /// # Returns
    /// Microseconds as `u64`.
    #[must_use]
    pub const fn micros(self) -> u64 {
        self.0
    }

    /// Saturatingly adds `rhs` to `self`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand [`DurationMicros`] addend.
    ///
    /// # Returns
    /// Saturated sum [`DurationMicros`].
    #[must_use]
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }
}

/// Memory footprint or compiled artifact size in exact bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteCount(
    /// Count of bytes.
    u64,
);

impl ByteCount {
    /// Constructs [`ByteCount`] from raw `bytes`.
    ///
    /// # Arguments
    /// * `bytes` - Byte count.
    ///
    /// # Returns
    /// Wrapped [`ByteCount`].
    #[must_use]
    pub const fn from_bytes(bytes: u64) -> Self {
        Self(bytes)
    }

    /// Returns the underlying byte count.
    ///
    /// # Returns
    /// Bytes as `u64`.
    #[must_use]
    pub const fn bytes(self) -> u64 {
        self.0
    }

    /// Saturatingly adds `rhs` to `self`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand [`ByteCount`] addend.
    ///
    /// # Returns
    /// Saturated sum [`ByteCount`].
    #[must_use]
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    /// Returns the larger of `self` and `rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Candidate [`ByteCount`] to compare against.
    ///
    /// # Returns
    /// Maximum [`ByteCount`].
    #[must_use]
    pub fn max_bytes(self, rhs: Self) -> Self {
        Self(self.0.max(rhs.0))
    }
}

/// Subprocess exit status wrapper (`0` denotes success).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessExitStatus(
    /// Raw process status code (`-1` when terminated by a signal).
    i32,
);

impl ProcessExitStatus {
    /// Wraps a raw `i32` process exit status.
    ///
    /// # Arguments
    /// * `code` - OS exit code (`0` for success).
    ///
    /// # Returns
    /// Wrapped [`ProcessExitStatus`].
    #[must_use]
    pub const fn from_raw(code: i32) -> Self {
        Self(code)
    }

    /// Returns the raw integer exit status code.
    ///
    /// # Returns
    /// Signed 32-bit exit code.
    #[must_use]
    pub const fn raw(self) -> i32 {
        self.0
    }

    /// Returns `true` when the exit code equals `0`.
    ///
    /// # Returns
    /// `true` if `self.raw() == 0`, otherwise `false`.
    #[must_use]
    pub const fn is_success(self) -> bool {
        self.0 == 0
    }
}

/// Non-empty validated `.R` benchmark filename stem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkloadStem(
    /// Trimmed non-empty filename stem.
    String,
);

impl WorkloadStem {
    /// Validates that `raw` trims to a non-empty stem and wraps it in [`WorkloadStem`].
    ///
    /// # Arguments
    /// * `raw` - Candidate benchmark filename stem.
    ///
    /// # Returns
    /// Validated [`WorkloadStem`].
    ///
    /// # Errors
    /// Returns [`RookError::BenchmarkCliUsage`] when `raw` trims to empty.
    pub fn try_new(raw: &str) -> RookResult<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(RookError::BenchmarkCliUsage {
                message: "benchmark workload stem must not be empty".to_owned(),
            });
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// Extracts a [`WorkloadStem`] from a `.R` file `path` (defaulting to `"bench"` if nameless).
    ///
    /// # Arguments
    /// * `path` - Benchmark `.R` file path.
    ///
    /// # Returns
    /// Extracted [`WorkloadStem`].
    #[must_use]
    pub fn from_r_path(path: &Path) -> Self {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("bench");
        Self(stem.to_owned())
    }

    /// Returns the canonical stem slice.
    ///
    /// # Returns
    /// Borrowed UTF-8 stem slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns a compact display label stripping an optional `"bench_"` prefix.
    ///
    /// # Returns
    /// Display stem slice used in Markdown benchmark tables.
    #[must_use]
    pub fn display_label(&self) -> &str {
        self.0.strip_prefix("bench_").unwrap_or(&self.0)
    }
}

/// Verified official GNU R `4.x` version string (e.g. `"4.6.2"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RCompilerVersion(
    /// Verified `"4.x.y"` version text.
    String,
);

impl RCompilerVersion {
    /// Validates that `raw` denotes an official GNU R `4.x` release.
    ///
    /// # Arguments
    /// * `raw` - Raw version output captured from `Rscript`.
    /// * `binary` - `Rscript` executable path for diagnostic provenance.
    ///
    /// # Returns
    /// Verified [`RCompilerVersion`].
    ///
    /// # Errors
    /// Returns [`RookError::BenchmarkParityMismatch`] if `raw` does not start with `"4."`.
    pub fn parse_official_r4(raw: &str, binary: &Path) -> RookResult<Self> {
        let trimmed = raw.trim();
        if !trimmed.starts_with("4.") {
            return Err(RookError::BenchmarkParityMismatch {
                workload_path: binary.to_path_buf(),
                details: format!("expected official GNU R 4.x compiler, got '{trimmed}'"),
            });
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// Returns the verified R version string slice.
    ///
    /// # Returns
    /// Borrowed `"4.x.y"` string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Statistical wall-clock timing and peak resident memory summary parsed from `hyperfine` JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleStats {
    /// Median wall-clock duration in microseconds.
    pub median: DurationMicros,
    /// Standard deviation of wall-clock duration in microseconds.
    pub stddev: DurationMicros,
    /// Median peak resident set size (`RSS`) in bytes (`0` if unavailable).
    pub peak_rss: ByteCount,
}

/// Complete warm-compile, execution, Peak `RSS`, and artifact-size telemetry for one compiler mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompilerModeMetrics {
    /// Warm compilation timing and compiler Peak `RSS`.
    pub compile: SampleStats,
    /// Compiled workload execution timing and runtime Peak `RSS`.
    pub execution: SampleStats,
    /// Compiled `.Rc` bytecode or linked native executable size in bytes.
    pub artifact_size: ByteCount,
}

/// Head-to-head measurements for one `.R` benchmark workload across official GNU R and `rook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkWorkloadRow {
    /// Validated `.R` workload stem.
    pub stem: WorkloadStem,
    /// Official GNU R bytecode compiler (`compiler::cmpfile` `optimize = 3L` + `loadcmp`) baseline.
    pub official_r: CompilerModeMetrics,
    /// `rook build -O2` native compilation and execution metrics.
    pub rook_o2: CompilerModeMetrics,
    /// `rook build -O3` native compilation and execution metrics.
    pub rook_o3: CompilerModeMetrics,
}

/// Strongly typed CLI configuration for `rook-bench compare`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkCliArgs {
    /// Directory containing clean-room `.R` benchmark workloads.
    pub suite_dir: PathBuf,
    /// Path to `BENCHMARKS.md` whose marker-delimited table is updated in place.
    pub markdown_out: PathBuf,
    /// Isolated scratch directory for staged `.R` scripts, `.Rc` bytecode, binaries, and JSON files.
    pub work_dir: PathBuf,
    /// Number of warmup runs executed by `hyperfine` before timed samples.
    pub warmup_runs: WarmupRuns,
    /// Number of timed runs executed by `hyperfine` per command (`>= 1`).
    pub measured_runs: MeasuredRuns,
    /// Optional substring filter matched against `.R` filename stems.
    pub suite_filter: Option<String>,
    /// Optional explicit path override for the `rook` compiler binary.
    pub rook_bin: Option<PathBuf>,
    /// Optional explicit path override for the official `Rscript` binary.
    pub rscript_bin: Option<PathBuf>,
    /// Optional explicit path override for the `hyperfine` binary.
    pub hyperfine_bin: Option<PathBuf>,
}

/// Strongly typed CLI configuration for `rook-bench pgo-train`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgoTrainArgs {
    /// Instrumented `rook` driver binary to train.
    pub rook_bin: PathBuf,
    /// Optional instrumented `rook-fc1` frontend/backend binary to train.
    pub rook_fc1_bin: Option<PathBuf>,
    /// Benchmark `.R` suite directory (`benches/`).
    pub suite_dir: PathBuf,
    /// Optional conformance root directory (`tests/conformance/`) for Domain `01`–`11` samples.
    pub conformance_dir: Option<PathBuf>,
    /// Output directory receiving `.profraw` profile shards (`LLVM_PROFILE_FILE`).
    pub profraw_dir: PathBuf,
    /// Optional output `.profdata` path to automatically merge into after training.
    pub merged_out: Option<PathBuf>,
    /// Optional explicit `llvm-profdata` binary override.
    pub llvm_profdata_bin: Option<PathBuf>,
}

/// Strongly typed CLI configuration for `rook-bench pgo-merge`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgoMergeArgs {
    /// Directory containing generated `.profraw` profile shards.
    pub profraw_dir: PathBuf,
    /// Destination `.profdata` file path.
    pub merged_out: PathBuf,
    /// Optional explicit `llvm-profdata` binary override.
    pub llvm_profdata_bin: Option<PathBuf>,
}

/// Top-level parsed subcommand for the `rook-bench` binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BenchSubcommand {
    /// Offline `rook-bench run-all [workspace_root]` (`RSession` + `-O0` vs `-O3` IR/SIMD audit).
    RunAll {
        /// Workspace root containing `benches/`.
        workspace_root: PathBuf,
    },
    /// Differential `rook-bench compare` against official GNU R `4.x` via `hyperfine`.
    Compare(
        /// Validated comparative benchmark options.
        BenchmarkCliArgs,
    ),
    /// Multi-workload `LLVM` `PGO` training run (`rook-bench pgo-train`).
    PgoTrain(
        /// Validated `PGO` training options.
        PgoTrainArgs,
    ),
    /// `.profraw` -> `.profdata` profile merge (`rook-bench pgo-merge`).
    PgoMerge(
        /// Validated `PGO` profile merge options.
        PgoMergeArgs,
    ),
}
