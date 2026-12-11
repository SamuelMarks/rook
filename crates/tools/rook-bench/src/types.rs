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

/// Policy governing `-O3` vs `-O2` execution-time monotonicity enforcement in `rook-bench compare`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum O3MonotonicityPolicy {
    /// Do not fail `compare` on `-O3` vs `-O2` jitter.
    #[default]
    Disabled,
    /// Fail if `rook -O3` median exceeds `rook -O2` median by more than `tolerance_pct`% + combined stddev.
    Enforce {
        /// Allowed percentage slack (`15` for `--enforce-o3-monotonicity`).
        tolerance_pct: u32,
    },
}

/// Policy governing whether `rook -O3` must outpace official GNU R `4.x` on every workload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GnuRRegressionPolicy {
    /// Record relative speedups/slowdowns without failing `compare`.
    #[default]
    Disabled,
    /// Fail `compare` if `rook -O3` median execution time exceeds official GNU R `4.x`.
    RequireFasterThanGnuR,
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
    /// `-O3` vs `-O2` monotonicity enforcement mode (`--enforce-o3-monotonicity`).
    pub o3_monotonicity: O3MonotonicityPolicy,
    /// Optional maximum Peak `RSS` ceiling in `MiB` (`--max-rss-mib <N>`).
    pub max_rss_mib: Option<NonZeroU32>,
    /// Official GNU R regression guardrail (`--require-faster-than-r`).
    pub r_speedup_gate: GnuRRegressionPolicy,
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

/// Verified `-O0` vs `-O3` optimization, allocation-elision, and SIMD codegen audit metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptimizationAuditReport {
    /// Count of `hlrir.elemental` regions before loop fusion.
    pub unopt_elemental_kernels: usize,
    /// Count of `hlrir.elemental` regions after loop fusion (`< unopt_elemental_kernels`).
    pub fused_elemental_kernels: usize,
    /// `true` when `1:100_000_000` allocates `0` heap vectors on `RtHeap` and computes `O(1)` sum.
    pub compact_range_zero_alloc: bool,
    /// `true` when loop-carried single-owner `hlrir.subassign` is rewritten to `in_place=true`.
    pub cow_in_place_verified: bool,
    /// Count of vector kernel loop passes (`linalg.generic` + `scf.for.simd`) under `-O0`.
    pub o0_kernel_loops: usize,
    /// Count of vector kernel loop passes (`linalg.generic` + `scf.for.simd`) under `-O3` (`< o0_kernel_loops`).
    pub o3_kernel_loops: usize,
    /// `true` when `-O0` MLIR omits SIMD `vector<4xf64>` ops and `-O3` emits SIMD `vector<4xf64>` + `<4 x double>`.
    pub o3_simd_verified: bool,
    /// Wall-clock nanoseconds spent running 16 iterations of the unboxed `-O3` `JitEngine` `Fma` fast path.
    pub jit_fast_path_nanos: u128,
}

/// Canonical native or WebAssembly target platform benchmarked on `GitHub` Releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReleasePlatform {
    /// Windows `x86_64` (`x86_64-pc-windows-msvc`).
    WindowsX86_64,
    /// Windows ARM64 (`aarch64-pc-windows-msvc`).
    WindowsArm64,
    /// Apple Silicon macOS (`aarch64-apple-darwin`).
    MacosAarch64,
    /// Linux `x86_64` (`x86_64-unknown-linux-gnu`).
    LinuxX86_64,
    /// Linux aarch64 (`aarch64-unknown-linux-gnu`).
    LinuxAarch64,
    /// WebAssembly `WASI` Preview 1 `SIMD128` executed under `Wasmtime` (`wasm32-wasip1`).
    Wasm32WasiP1,
    /// Freestanding WebAssembly Browser/ESM `SIMD128` SDK executed under `V8` (`wasm32-unknown-unknown`).
    Wasm32UnknownV8,
}

impl ReleasePlatform {
    /// Canonical ordered list of all seven `GitHub` Releases benchmark platforms (`5` native + `2` WASM).
    pub const ALL: [Self; 7] = [
        Self::WindowsX86_64,
        Self::WindowsArm64,
        Self::MacosAarch64,
        Self::LinuxX86_64,
        Self::LinuxAarch64,
        Self::Wasm32WasiP1,
        Self::Wasm32UnknownV8,
    ];

    /// Comma-separated list of supported canonical release benchmark target triples.
    pub const SUPPORTED_TRIPLES: &'static str = "x86_64-pc-windows-msvc, aarch64-pc-windows-msvc, aarch64-apple-darwin, x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, wasm32-wasip1, wasm32-unknown-unknown";

    /// Parses a canonical LLVM target `triple` into its [`ReleasePlatform`].
    ///
    /// # Arguments
    /// * `triple` - Candidate LLVM target triple string.
    ///
    /// # Returns
    /// Matching [`ReleasePlatform`].
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] when `triple` is not one of the seven
    /// supported release benchmark targets.
    pub fn from_target_triple(triple: &str) -> RookResult<Self> {
        match triple.trim() {
            "x86_64-pc-windows-msvc" => Ok(Self::WindowsX86_64),
            "aarch64-pc-windows-msvc" => Ok(Self::WindowsArm64),
            "aarch64-apple-darwin" => Ok(Self::MacosAarch64),
            "x86_64-unknown-linux-gnu" => Ok(Self::LinuxX86_64),
            "aarch64-unknown-linux-gnu" => Ok(Self::LinuxAarch64),
            "wasm32-wasip1" | "wasm32-wasi" => Ok(Self::Wasm32WasiP1),
            "wasm32-unknown-unknown" | "wasm32-v8" => Ok(Self::Wasm32UnknownV8),
            _ => Err(RookError::UnsupportedTargetSpec {
                flag: "--target",
                value: triple.to_owned(),
                supported: Self::SUPPORTED_TRIPLES,
            }),
        }
    }

    /// Returns the canonical LLVM target triple for this [`ReleasePlatform`].
    ///
    /// # Returns
    /// Static target triple string.
    #[must_use]
    pub const fn target_triple(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "x86_64-pc-windows-msvc",
            Self::WindowsArm64 => "aarch64-pc-windows-msvc",
            Self::MacosAarch64 => "aarch64-apple-darwin",
            Self::LinuxX86_64 => "x86_64-unknown-linux-gnu",
            Self::LinuxAarch64 => "aarch64-unknown-linux-gnu",
            Self::Wasm32WasiP1 => "wasm32-wasip1",
            Self::Wasm32UnknownV8 => "wasm32-unknown-unknown",
        }
    }

    /// Returns the human-readable column header and display name for this [`ReleasePlatform`].
    ///
    /// # Returns
    /// Static display label (e.g., `"Windows x86_64"`, `"WASM32 WASI SIMD128 (Wasmtime)"`).
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "Windows x86_64",
            Self::WindowsArm64 => "Windows ARM64",
            Self::MacosAarch64 => "macOS aarch64",
            Self::LinuxX86_64 => "Linux x86_64",
            Self::LinuxAarch64 => "Linux aarch64",
            Self::Wasm32WasiP1 => "WASM32 WASI SIMD128 (Wasmtime)",
            Self::Wasm32UnknownV8 => "WASM32 Browser/ESM SIMD128 (V8)",
        }
    }

    /// Returns the expected GNU R `R.version$arch` identifier guaranteeing native (non-emulated) R execution.
    ///
    /// # Returns
    /// `"x86_64"` or `"aarch64"`.
    #[must_use]
    pub const fn expected_r_arch(self) -> &'static str {
        match self {
            Self::WindowsX86_64
            | Self::LinuxX86_64
            | Self::Wasm32WasiP1
            | Self::Wasm32UnknownV8 => "x86_64",
            Self::WindowsArm64 | Self::MacosAarch64 | Self::LinuxAarch64 => "aarch64",
        }
    }

    /// Returns `true` when `self` is a WebAssembly target (`Wasm32WasiP1` or `Wasm32UnknownV8`).
    ///
    /// # Returns
    /// `true` for WebAssembly benchmark targets, `false` for native OS+silicon targets.
    #[must_use]
    pub const fn is_wasm(self) -> bool {
        matches!(self, Self::Wasm32WasiP1 | Self::Wasm32UnknownV8)
    }

    /// Returns the compiled artifact suffix (`".exe"` on Windows, `".wasm"` on WASM, `""` on Unix).
    ///
    /// # Returns
    /// Static executable or module filename suffix.
    #[must_use]
    pub const fn exe_suffix(self) -> &'static str {
        match self {
            Self::WindowsX86_64 | Self::WindowsArm64 => ".exe",
            Self::MacosAarch64 | Self::LinuxX86_64 | Self::LinuxAarch64 => "",
            Self::Wasm32WasiP1 | Self::Wasm32UnknownV8 => ".wasm",
        }
    }
}

/// Discovery policy for optional head-to-head official GNU R `4.x` (`Rscript`) benchmarking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RBaselinePolicy {
    /// Probe `PATH` for `Rscript`; include GNU R `4.x` only when native architecture matches.
    AutoDetect,
    /// Require an explicit `Rscript` binary at the given path with native `4.x` parity.
    ExplicitBinary(
        /// Explicit filesystem path to `Rscript` / `Rscript.exe`.
        PathBuf,
    ),
    /// Skip GNU R `4.x` probing (`--no-rscript`), running pure self-contained `rook` benchmarks.
    Disabled,
}

/// Completeness policy when aggregating per-target `JSON` benchmark reports into release notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseTargetCompleteness {
    /// Require all seven [`ReleasePlatform::ALL`] targets (`5` native + `2` WASM) to be present (`--require-all-targets`).
    RequireAllTargets,
    /// Allow rendering a partial subset of [`ReleasePlatform::ALL`] (`--allow-partial`).
    AllowPartial,
}

/// Internal wall-clock timing summary computed by `rook-bench` across measured samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingStats {
    /// Median wall-clock duration in microseconds.
    pub median: DurationMicros,
    /// Sample standard deviation in microseconds.
    pub stddev: DurationMicros,
}

/// In-process `RSession` execution timing and `COW` copy count for one workload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvalSessionMetrics {
    /// Wall-clock evaluation timing across measured `RSession` runs.
    pub timing: TimingStats,
    /// Total `COW` vector/list/object copies recorded during `RSession` evaluation.
    pub cow_copies: u64,
}

/// Warm-compile, native execution, and artifact-size telemetry for one compiler mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeModeMetrics {
    /// Warm compilation timing (`rook build` or `compiler::cmpfile`).
    pub compile: TimingStats,
    /// Compiled execution timing (`AOT` executable or `compiler::loadcmp`).
    pub execution: TimingStats,
    /// Compiled executable or `.Rc` bytecode size in bytes.
    pub artifact_size: ByteCount,
}

/// Complete native and optional GNU R `4.x` telemetry for one `.R` workload on a release target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseWorkloadMetrics {
    /// Validated `.R` workload filename stem (e.g. `"01_mandelbrot"`).
    pub stem: WorkloadStem,
    /// In-process `RSession` evaluation timing and `COW` copy count.
    pub eval_session: EvalSessionMetrics,
    /// `rook build -O2` compilation, `AOT` execution, and binary size metrics.
    pub rook_o2: NativeModeMetrics,
    /// `rook build -O3` compilation, `AOT` execution, and binary size metrics.
    pub rook_o3: NativeModeMetrics,
    /// Optional official GNU R `4.x` (`compiler::cmpfile` + `loadcmp`) baseline when native R `4.x` is available.
    pub official_r: Option<NativeModeMetrics>,
}

/// Complete serialized benchmark report produced by `rook-bench release-run` for one OS+arch target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseTargetBenchmarkReport {
    /// Target OS + CPU architecture combination.
    pub platform: ReleasePlatform,
    /// Warmup iterations executed per timed step.
    pub warmup_runs: WarmupRuns,
    /// Measured iterations executed per timed step.
    pub measured_runs: MeasuredRuns,
    /// Verified official GNU R `4.x` version when native R `4.x` baseline ran.
    pub official_r_version: Option<RCompilerVersion>,
    /// Verified `-O0` vs `-O3` fusion, compact-sequence, `COW`, and `SIMD` audit metrics.
    pub opt_audit: OptimizationAuditReport,
    /// Ordered per-workload benchmark measurements.
    pub workloads: Vec<ReleaseWorkloadMetrics>,
}

/// Strongly typed CLI configuration for `rook-bench release-run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseRunArgs {
    /// Target OS + architecture being benchmarked (`--target <triple>`).
    pub platform: ReleasePlatform,
    /// Packaged `rook` compiler executable path (`--rook-bin <path>`).
    pub rook_bin: PathBuf,
    /// Ordered directories containing `.R` benchmark suites (`--suite-dir <dir>`).
    pub suite_dirs: Vec<PathBuf>,
    /// Scratch working directory for staged scripts and `AOT` binaries (`--work-dir <dir>`).
    pub work_dir: PathBuf,
    /// Destination `JSON` report path (`--json-out <file>`).
    pub json_out: PathBuf,
    /// Optional standalone per-target Markdown output path (`--markdown-out <file>`).
    pub markdown_out: Option<PathBuf>,
    /// Warmup iteration count per timed step (`--warmup <N>`).
    pub warmup_runs: WarmupRuns,
    /// Measured sample count per timed step (`--runs <N>`).
    pub measured_runs: MeasuredRuns,
    /// Optional substring filter matched against `.R` filename stems (`--filter <substr>`).
    pub suite_filter: Option<String>,
    /// Discovery policy for optional official GNU R `4.x` baseline.
    pub rscript_policy: RBaselinePolicy,
}

/// Strongly typed CLI configuration for `rook-bench release-report`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseReportArgs {
    /// Release git tag label (e.g. `"v0.0.1"`, `--tag <tag>`).
    pub release_tag: String,
    /// Explicit `JSON` report file paths (`--json <file>`).
    pub json_files: Vec<PathBuf>,
    /// Optional directory scanned for `*-benchmarks.json` files (`--json-dir <dir>`).
    pub json_dir: Option<PathBuf>,
    /// Completeness policy (`--require-all-targets` vs `--allow-partial`).
    pub completeness: ReleaseTargetCompleteness,
    /// Destination standalone consolidated benchmark Markdown path (`--markdown-out <file>`).
    pub markdown_out: PathBuf,
    /// Optional `GitHub` Release notes body output path (`--release-body-out <file>`).
    pub release_body_out: Option<PathBuf>,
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
    /// Hybrid self-contained + optional GNU R `4.x` release benchmark runner (`rook-bench release-run`).
    ReleaseRun(
        /// Validated per-target release benchmark options.
        ReleaseRunArgs,
    ),
    /// Cross-platform release benchmark Markdown matrix & `GitHub` Release notes aggregator (`rook-bench release-report`).
    ReleaseReport(
        /// Validated multi-target report aggregation options.
        ReleaseReportArgs,
    ),
}
