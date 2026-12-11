// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic 100% function, line, region, and branch coverage tests for `rook-bench`
//! cross-platform release benchmarking (`release-run`, `release-report`, `JSON` codec, and
//! 5-platform Markdown matrix rendering).

use rook_bench::{
    BenchClockPort, BenchCommandOutput, BenchCommandSpec, BenchFsPort, BenchProcessPort,
    BenchSubcommand, ByteCount, DurationMicros, EvalSessionMetrics, MeasuredRuns,
    NativeModeMetrics, OptimizationAuditReport, ProcessExitStatus, RBaselinePolicy,
    RCompilerVersion, ReleasePlatform, ReleaseReportArgs, ReleaseRunArgs,
    ReleaseTargetBenchmarkReport, ReleaseTargetCompleteness, ReleaseWorkloadMetrics, StdBenchClock,
    TimingStats, ToolDiscoveryEnv, WarmupRuns, WorkloadStem, aggregate_release_benchmark_reports,
    collect_multi_suite_workloads, compute_timing_stats, parse_bench_cli,
    parse_release_target_report, probe_native_r4_arch, render_cross_platform_matrix_table,
    render_github_release_body, render_multi_platform_release_markdown,
    render_single_target_release_markdown, resolve_native_r_baseline, run_bench_cli_with_all_ports,
    run_bench_cli_with_ports, run_release_benchmarks, serialize_release_target_report,
};
use rook_codegen::{LlvmToolDriver, OptLevel, codegen_err};
use rook_error::{RookError, RookResult, ensure};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// Configurable mock [`LlvmToolDriver`] for `release-run` `-O3` optimization audit tests.
struct ReleaseMockLlvmDriver {
    /// Whether `ir_to_assembly` should fail with a simulated `Codegen` error.
    fail: bool,
}

impl LlvmToolDriver for ReleaseMockLlvmDriver {
    /// Returns minimal assembly text or a simulated backend failure.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `opt` - Unused optimization level.
    ///
    /// # Returns
    /// Non-empty `.s` string when `self.fail` is `false`.
    ///
    /// # Errors
    /// Returns [`RookError::Codegen`] when `self.fail` is `true`.
    fn ir_to_assembly(&self, llvm_ir: &str, opt: OptLevel) -> RookResult<String> {
        let _ = (llvm_ir, opt);
        if self.fail {
            return Err(codegen_err("simulated llvm asm error"));
        }
        Ok("\t.text\n\tret\n".to_owned())
    }

    /// Unused object emission stub.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `opt` - Unused optimization level.
    /// * `out_obj` - Unused `.o` path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn ir_to_object(&self, llvm_ir: &str, opt: OptLevel, out_obj: &Path) -> RookResult<()> {
        let _ = (llvm_ir, opt, out_obj);
        Ok(())
    }

    /// Unused executable linker stub.
    ///
    /// # Arguments
    /// * `obj_path` - Unused `.o` path.
    /// * `c_stub` - Unused C launcher stub.
    /// * `opt` - Unused optimization level.
    /// * `out_bin` - Unused binary path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn link_executable(
        &self,
        obj_path: &Path,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let _ = (obj_path, c_stub, opt, out_bin);
        Ok(())
    }

    /// Unused single-step IR + C stub linker.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `c_stub` - Unused C launcher stub.
    /// * `opt` - Unused optimization level.
    /// * `out_bin` - Unused binary path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn compile_ir_and_link_executable(
        &self,
        llvm_ir: &str,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let _ = (llvm_ir, c_stub, opt, out_bin);
        Ok(())
    }
}

/// Deterministic stepping [`BenchClockPort`] advancing by `step_micros` on every query.
struct SteppingClock {
    /// Current accumulated microsecond tick counter.
    current: Cell<u64>,
    /// Microseconds added on each [`BenchClockPort::elapsed_micros`] call.
    step_micros: u64,
}

impl SteppingClock {
    /// Constructs a [`SteppingClock`] starting at `0` with `step_micros` increments.
    ///
    /// # Arguments
    /// * `step_micros` - Microsecond delta per clock read.
    ///
    /// # Returns
    /// Initialized [`SteppingClock`].
    const fn new(step_micros: u64) -> Self {
        Self {
            current: Cell::new(0),
            step_micros,
        }
    }
}

impl BenchClockPort for SteppingClock {
    /// Advances the internal counter by `self.step_micros` and returns the new timestamp.
    ///
    /// # Returns
    /// Monotonic [`DurationMicros`].
    fn elapsed_micros(&self) -> DurationMicros {
        let next = self.current.get().saturating_add(self.step_micros);
        self.current.set(next);
        DurationMicros::from_micros(next)
    }
}

/// Fault-injectable in-memory [`BenchFsPort`] for release benchmark tests.
#[derive(Default)]
struct ReleaseFakeFs {
    /// Stored virtual files indexed by path.
    files: RefCell<BTreeMap<PathBuf, Vec<u8>>>,
    /// Paths where `read_to_string` fails.
    fail_read_str: BTreeSet<PathBuf>,
    /// Paths where `read_bytes` fails.
    fail_read_bytes: BTreeSet<PathBuf>,
    /// Paths where `write_bytes` fails.
    fail_write_bytes: BTreeSet<PathBuf>,
    /// Directories where `create_dir_all` fails.
    fail_create_dir: BTreeSet<PathBuf>,
    /// Directories where `list_files_with_ext` / `list_subdirs` fails.
    fail_list_dir: BTreeSet<PathBuf>,
}

impl ReleaseFakeFs {
    /// Stores UTF-8 `content` at `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    /// * `content` - UTF-8 text to store.
    fn put(&self, path: impl Into<PathBuf>, content: &str) {
        self.files
            .borrow_mut()
            .insert(path.into(), content.as_bytes().to_vec());
    }
}

impl BenchFsPort for ReleaseFakeFs {
    /// Reads UTF-8 text from `self.files`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// Owned UTF-8 string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on missing or fault-injected paths.
    fn read_to_string(&self, path: &Path) -> RookResult<String> {
        if self.fail_read_str.contains(path) {
            return Err(RookError::io_with_path(
                path,
                io::Error::other("simulated read_to_string failure"),
            ));
        }
        let raw = self.read_bytes(path)?;
        Ok(String::from_utf8_lossy(&raw).into_owned())
    }

    /// Reads raw bytes from `self.files`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// Cloned byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on missing or fault-injected paths.
    fn read_bytes(&self, path: &Path) -> RookResult<Vec<u8>> {
        if self.fail_read_bytes.contains(path) {
            return Err(RookError::io_with_path(
                path,
                io::Error::other("simulated read_bytes failure"),
            ));
        }
        self.files
            .borrow()
            .get(path)
            .cloned()
            .ok_or_else(|| RookError::io_with_path(path, io::Error::other("missing file")))
    }

    /// Writes `bytes` to `path` unless fault-injected.
    ///
    /// # Arguments
    /// * `path` - Virtual destination path.
    /// * `bytes` - Raw bytes to store.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `path` is in `self.fail_write_bytes`.
    fn write_bytes(&self, path: &Path, bytes: &[u8]) -> RookResult<()> {
        if self.fail_write_bytes.contains(path) {
            return Err(RookError::io_with_path(
                path,
                io::Error::other("simulated write_bytes failure"),
            ));
        }
        self.files
            .borrow_mut()
            .insert(path.to_path_buf(), bytes.to_vec());
        Ok(())
    }

    /// Simulates directory creation unless fault-injected.
    ///
    /// # Arguments
    /// * `dir` - Virtual directory path.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `dir` is in `self.fail_create_dir`.
    fn create_dir_all(&self, dir: &Path) -> RookResult<()> {
        if self.fail_create_dir.contains(dir) {
            return Err(RookError::io_with_path(
                dir,
                io::Error::other("simulated create_dir_all failure"),
            ));
        }
        Ok(())
    }

    /// Lists sorted virtual files in `dir` matching `ext`.
    ///
    /// # Arguments
    /// * `dir` - Virtual parent directory.
    /// * `ext` - File extension without leading dot.
    ///
    /// # Returns
    /// Sorted matching paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `dir` is in `self.fail_list_dir`.
    fn list_files_with_ext(&self, dir: &Path, ext: &str) -> RookResult<Vec<PathBuf>> {
        if self.fail_list_dir.contains(dir) {
            return Err(RookError::io_with_path(
                dir,
                io::Error::other("simulated list_files_with_ext failure"),
            ));
        }
        let mut out: Vec<PathBuf> = self
            .files
            .borrow()
            .keys()
            .filter(|p| {
                p.parent() == Some(dir) && p.extension().and_then(|e| e.to_str()) == Some(ext)
            })
            .cloned()
            .collect();
        out.sort();
        Ok(out)
    }

    /// Lists sorted virtual immediate subdirectories of `dir`.
    ///
    /// # Arguments
    /// * `dir` - Virtual parent directory.
    ///
    /// # Returns
    /// Sorted subdirectory paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `dir` is in `self.fail_list_dir`.
    fn list_subdirs(&self, dir: &Path) -> RookResult<Vec<PathBuf>> {
        if self.fail_list_dir.contains(dir) {
            return Err(RookError::io_with_path(
                dir,
                io::Error::other("simulated list_subdirs failure"),
            ));
        }
        Ok(Vec::new())
    }

    /// Checks whether `path` is registered in `self.files`.
    ///
    /// # Arguments
    /// * `path` - Candidate virtual file path.
    ///
    /// # Returns
    /// `true` if `path` exists in `self.files`.
    fn is_file(&self, path: &Path) -> bool {
        self.files.borrow().contains_key(path)
    }
}

/// Fault-injection mode for [`ReleaseScriptedRunner`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReleaseRunnerFault {
    /// Succeed on all subprocess calls and write expected `.Rc` and binary artifacts.
    None,
    /// Fail to spawn on the `N`-th `run_command` call (`1`-based).
    SpawnIoOnCall(
        /// One-based `run_command` invocation index where spawning fails.
        u32,
    ),
    /// Return non-zero exit code on the `N`-th `run_command` call (`1`-based).
    NonZeroExitOnCall(
        /// One-based `run_command` invocation index returning exit status `3`.
        u32,
    ),
    /// Emit malformed `Rscript` version probe output lacking `|`.
    RProbeMissingPipe,
    /// Emit R `3.6.3|x86_64` version probe output.
    RProbeVersion3,
    /// Emit mismatched architecture `4.6.2|x86_64` on an `aarch64` target.
    RProbeWrongArch,
    /// Skip writing `.Rc` bytecode during `cmpfile`.
    SkipWritingRc,
    /// Skip writing native `AOT` executable during `rook build`.
    SkipWritingRookBin,
    /// Fail `rook build -O3` while allowing `rook build -O2` to succeed.
    FailRookO3Build,
    /// Emit mismatched `stdout` from `rook_o2_bin`.
    MismatchO2Stdout,
    /// Emit mismatched `stdout` from `rook_o3_bin`.
    MismatchO3Stdout,
    /// Emit mismatched `stdout` from GNU R `loadcmp`.
    MismatchRStdout,
}

/// Scripted [`BenchProcessPort`] for deterministic `release-run` tests.
struct ReleaseScriptedRunner<'a> {
    /// Shared virtual filesystem updated when `cmpfile` or `rook build` runs.
    fs: &'a ReleaseFakeFs,
    /// Active fault mode.
    fault: ReleaseRunnerFault,
    /// Reported `Rscript` version|arch probe string on normal runs.
    r_probe_output: &'static str,
    /// Invocation counter (`1`-based on increment).
    calls: Cell<u32>,
}

impl<'a> ReleaseScriptedRunner<'a> {
    /// Creates a healthy [`ReleaseScriptedRunner`] reporting `r_probe_output` for `Rscript`.
    ///
    /// # Arguments
    /// * `fs` - Shared [`ReleaseFakeFs`].
    /// * `r_probe_output` - Probe stdout (e.g., `"4.6.2|aarch64"`).
    ///
    /// # Returns
    /// Configured [`ReleaseScriptedRunner`].
    const fn new(fs: &'a ReleaseFakeFs, r_probe_output: &'static str) -> Self {
        Self {
            fs,
            fault: ReleaseRunnerFault::None,
            r_probe_output,
            calls: Cell::new(0),
        }
    }
}

impl BenchProcessPort for ReleaseScriptedRunner<'_> {
    /// Simulates `Rscript`, `rook build`, and compiled `rook_o2_bin`/`rook_o3_bin` execution.
    ///
    /// # Arguments
    /// * `spec` - Subprocess invocation specification.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `self.fault` triggers a spawn failure on the current call.
    fn run_command(&self, spec: &BenchCommandSpec) -> RookResult<BenchCommandOutput> {
        let call_no = self.calls.get().saturating_add(1);
        self.calls.set(call_no);

        if self.fault == ReleaseRunnerFault::SpawnIoOnCall(call_no) {
            return Err(RookError::io_with_path(
                &spec.binary,
                io::Error::other("simulated spawn error"),
            ));
        }
        if self.fault == ReleaseRunnerFault::NonZeroExitOnCall(call_no) {
            return Ok(BenchCommandOutput {
                status: ProcessExitStatus::from_raw(3),
                stdout: String::new(),
                stderr: "simulated non-zero exit".to_owned(),
            });
        }

        let bin_name = spec
            .binary
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let joined: String = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");

        if bin_name.starts_with("Rscript") {
            return Ok(self.handle_rscript(&spec.working_dir, &joined));
        }
        if bin_name.starts_with("wasmtime") || bin_name.starts_with("node") {
            let last_tok = spec
                .args
                .last()
                .and_then(|a| a.to_str())
                .unwrap_or("rook_o3_bin.wasm");
            if joined.contains(" build ") || joined.contains(" compile ") {
                if self.fault != ReleaseRunnerFault::SkipWritingRookBin {
                    self.fs
                        .put(spec.working_dir.join(last_tok), "WASM_BUNDLE_BYTES");
                }
                return Ok(BenchCommandOutput {
                    status: ProcessExitStatus::from_raw(0),
                    stdout: String::new(),
                    stderr: String::new(),
                });
            }
            return Ok(self.handle_aot_exe(last_tok));
        }
        if bin_name.starts_with("rook_o2_bin") || bin_name.starts_with("rook_o3_bin") {
            return Ok(self.handle_aot_exe(bin_name));
        }
        Ok(self.handle_rook_cli(&spec.working_dir, &spec.args))
    }
}

impl ReleaseScriptedRunner<'_> {
    /// Simulates `Rscript` version|arch probe, `cmpfile`, and `loadcmp`.
    ///
    /// # Arguments
    /// * `cwd` - Sandbox working directory.
    /// * `joined` - Space-joined CLI argument string.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    fn handle_rscript(&self, cwd: &Path, joined: &str) -> BenchCommandOutput {
        if joined.contains("getRversion") {
            let text = match self.fault {
                ReleaseRunnerFault::RProbeMissingPipe => "4.6.2",
                ReleaseRunnerFault::RProbeVersion3 => "3.6.3|aarch64",
                ReleaseRunnerFault::RProbeWrongArch => "4.6.2|x86_64",
                ReleaseRunnerFault::None
                | ReleaseRunnerFault::SpawnIoOnCall(_)
                | ReleaseRunnerFault::NonZeroExitOnCall(_)
                | ReleaseRunnerFault::SkipWritingRc
                | ReleaseRunnerFault::SkipWritingRookBin
                | ReleaseRunnerFault::FailRookO3Build
                | ReleaseRunnerFault::MismatchO2Stdout
                | ReleaseRunnerFault::MismatchO3Stdout
                | ReleaseRunnerFault::MismatchRStdout => self.r_probe_output,
            };
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(0),
                stdout: format!("{text}\r\n"),
                stderr: String::new(),
            };
        }
        if joined.contains("cmpfile") {
            if self.fault != ReleaseRunnerFault::SkipWritingRc {
                let stem = cwd.file_name().and_then(|s| s.to_str()).unwrap_or("bench");
                self.fs.put(cwd.join(format!("{stem}.Rc")), "RC_BYTES_1234");
            }
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(0),
                stdout: String::new(),
                stderr: String::new(),
            };
        }
        let stdout = if self.fault == ReleaseRunnerFault::MismatchRStdout {
            "[1] FALSE\n"
        } else {
            "[1] TRUE\r\n"
        };
        BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: stdout.to_owned(),
            stderr: String::new(),
        }
    }

    /// Simulates `rook build -O2|-O3 <script> -o <exe>`.
    ///
    /// # Arguments
    /// * `cwd` - Sandbox working directory.
    /// * `args` - Raw `OsString` arguments passed to `rook`.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    fn handle_rook_cli(&self, cwd: &Path, args: &[OsString]) -> BenchCommandOutput {
        let is_o3 = args.get(1).and_then(|a| a.to_str()) == Some("-O3");
        if is_o3 && self.fault == ReleaseRunnerFault::FailRookO3Build {
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(1),
                stdout: String::new(),
                stderr: "rook -O3 build failed".to_owned(),
            };
        }
        if self.fault != ReleaseRunnerFault::SkipWritingRookBin
            && let Some(exe_os) = args.get(4)
        {
            self.fs.put(cwd.join(exe_os), "NATIVE_AOT_PAYLOAD_BYTES");
        }
        BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    /// Simulates executing `rook_o2_bin` or `rook_o3_bin`.
    ///
    /// # Arguments
    /// * `bin_name` - Executable filename.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    fn handle_aot_exe(&self, bin_name: &str) -> BenchCommandOutput {
        let stdout = if bin_name.starts_with("rook_o2_bin")
            && self.fault == ReleaseRunnerFault::MismatchO2Stdout
        {
            "[1] O2_BAD\n"
        } else if bin_name.starts_with("rook_o3_bin")
            && self.fault == ReleaseRunnerFault::MismatchO3Stdout
        {
            "[1] O3_BAD\n"
        } else {
            "[1] TRUE\n"
        };
        BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: stdout.to_owned(),
            stderr: String::new(),
        }
    }
}

/// Converts a slice of `&str` items into an owned `Vec<String>`.
///
/// # Arguments
/// * `items` - Slice of string tokens.
///
/// # Returns
/// Owned `Vec<String>`.
fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// Builds a synthetic [`ReleaseTargetBenchmarkReport`] for `platform`.
///
/// # Arguments
/// * `platform` - Target [`ReleasePlatform`].
/// * `r_ver` - Optional official GNU R version string (`"4.6.2"`).
/// * `audit_ok` - Whether `o3_simd_verified` is `true`.
///
/// # Returns
/// Populated [`ReleaseTargetBenchmarkReport`].
///
/// # Errors
/// Propagates validation errors from [`MeasuredRuns::try_new`] or [`WorkloadStem::try_new`].
fn sample_target_report(
    platform: ReleasePlatform,
    r_ver: Option<&str>,
    audit_ok: bool,
) -> RookResult<ReleaseTargetBenchmarkReport> {
    let official_r_version = match r_ver {
        Some(v) => Some(RCompilerVersion::parse_official_r4(
            v,
            Path::new("Rscript"),
        )?),
        None => None,
    };
    let mode_o2 = NativeModeMetrics {
        compile: TimingStats {
            median: DurationMicros::from_micros(68_000),
            stddev: DurationMicros::from_micros(1_200),
        },
        execution: TimingStats {
            median: DurationMicros::from_micros(9_000),
            stddev: DurationMicros::from_micros(300),
        },
        artifact_size: ByteCount::from_bytes(33_792),
    };
    let mode_o3 = NativeModeMetrics {
        compile: TimingStats {
            median: DurationMicros::from_micros(67_000),
            stddev: DurationMicros::from_micros(1_000),
        },
        execution: TimingStats {
            median: DurationMicros::from_micros(8_500),
            stddev: DurationMicros::from_micros(200),
        },
        artifact_size: ByteCount::from_bytes(33_792),
    };
    let official_r = official_r_version.as_ref().map(|_| NativeModeMetrics {
        compile: TimingStats {
            median: DurationMicros::from_micros(200_000),
            stddev: DurationMicros::from_micros(4_000),
        },
        execution: TimingStats {
            median: DurationMicros::from_micros(190_000),
            stddev: DurationMicros::from_micros(5_000),
        },
        artifact_size: ByteCount::from_bytes(9_216),
    });

    Ok(ReleaseTargetBenchmarkReport {
        platform,
        warmup_runs: WarmupRuns::new(1),
        measured_runs: MeasuredRuns::try_new(3)?,
        official_r_version,
        opt_audit: OptimizationAuditReport {
            unopt_elemental_kernels: 2,
            fused_elemental_kernels: 1,
            compact_range_zero_alloc: true,
            cow_in_place_verified: true,
            o0_kernel_loops: 2,
            o3_kernel_loops: 1,
            o3_simd_verified: audit_ok,
            jit_fast_path_nanos: 1_500,
        },
        workloads: vec![ReleaseWorkloadMetrics {
            stem: WorkloadStem::try_new("01_mandelbrot")?,
            eval_session: EvalSessionMetrics {
                timing: TimingStats {
                    median: DurationMicros::from_micros(1_400),
                    stddev: DurationMicros::from_micros(50),
                },
                cow_copies: 0,
            },
            rook_o2: mode_o2,
            rook_o3: mode_o3,
            official_r,
        }],
    })
}

/// Verifies [`ReleasePlatform`], [`StdBenchClock`], and [`compute_timing_stats`] across all cases.
#[test]
fn platform_types_clock_and_timing_stats_cover_all_branches() -> RookResult<()> {
    for plat in ReleasePlatform::ALL {
        let parsed = ReleasePlatform::from_target_triple(plat.target_triple())?;
        ensure(parsed == plat, "round-trip target triple")?;
        ensure(!plat.display_name().is_empty(), "display_name non-empty")?;
        ensure(
            matches!(plat.expected_r_arch(), "x86_64" | "aarch64"),
            "expected_r_arch",
        )?;
        ensure(
            matches!(plat.exe_suffix(), ".exe" | ".wasm" | ""),
            "exe_suffix valid",
        )?;
        ensure(
            plat.is_wasm()
                == matches!(
                    plat,
                    ReleasePlatform::Wasm32WasiP1 | ReleasePlatform::Wasm32UnknownV8
                ),
            "is_wasm matches WASM variants",
        )?;
    }
    ensure(
        ReleasePlatform::from_target_triple("wasm32-wasi")? == ReleasePlatform::Wasm32WasiP1
            && ReleasePlatform::from_target_triple("wasm32-v8")?
                == ReleasePlatform::Wasm32UnknownV8,
        "wasm32-wasi and wasm32-v8 aliases resolve",
    )?;
    ensure(
        ReleasePlatform::from_target_triple("riscv64gc-unknown-linux-gnu").is_err(),
        "unsupported triple rejected",
    )?;

    let host_clock = StdBenchClock::default();
    let _ = host_clock.elapsed_micros();

    let empty_stats = compute_timing_stats(&[]);
    ensure(
        empty_stats.median.micros() == 0 && empty_stats.stddev.micros() == 0,
        "empty samples",
    )?;

    let single = compute_timing_stats(&[DurationMicros::from_micros(420)]);
    ensure(
        single.median.micros() == 420 && single.stddev.micros() == 0,
        "single sample",
    )?;

    let odd = compute_timing_stats(&[
        DurationMicros::from_micros(300),
        DurationMicros::from_micros(100),
        DurationMicros::from_micros(200),
    ]);
    ensure(
        odd.median.micros() == 200 && odd.stddev.micros() == 100,
        "odd 3-sample median & exact stddev",
    )?;

    let even = compute_timing_stats(&[
        DurationMicros::from_micros(10),
        DurationMicros::from_micros(20),
        DurationMicros::from_micros(30),
        DurationMicros::from_micros(40),
    ]);
    ensure(
        even.median.micros() == 25 && even.stddev.micros() == 13,
        "even 4-sample median & rounded stddev",
    )
}

/// Verifies `release-run` CLI flag parsing across defaults and explicit overrides.
#[test]
fn release_run_cli_parser_covers_valid_options() -> RookResult<()> {
    let root = Path::new("/ws");

    let run_default = parse_bench_cli(
        &argv(&[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-apple-darwin",
            "--rook-bin",
            "/bin/rook",
            "--json-out",
            "/out/bench.json",
        ]),
        root,
    )?;
    ensure(
        run_default
            == BenchSubcommand::ReleaseRun(ReleaseRunArgs {
                platform: ReleasePlatform::MacosAarch64,
                rook_bin: PathBuf::from("/bin/rook"),
                suite_dirs: vec![
                    PathBuf::from("/ws/benches"),
                    PathBuf::from("/ws/benches/sustained"),
                ],
                work_dir: PathBuf::from("/ws/target/release-bench-work"),
                json_out: PathBuf::from("/out/bench.json"),
                markdown_out: None,
                warmup_runs: WarmupRuns::new(1),
                measured_runs: MeasuredRuns::try_new(3)?,
                suite_filter: None,
                rscript_policy: RBaselinePolicy::AutoDetect,
            }),
        "release-run defaults",
    )?;

    let run_explicit = parse_bench_cli(
        &argv(&[
            "rook-bench",
            "release-run",
            "--target",
            "x86_64-pc-windows-msvc",
            "--rook-bin",
            "/bin/rook.exe",
            "--suite-dir",
            "/custom/benches",
            "--work-dir",
            "/custom/work",
            "--json-out",
            "/out/win.json",
            "--markdown-out",
            "/out/win.md",
            "--warmup",
            "2",
            "--runs",
            "4",
            "--filter",
            "01_",
            "--rscript-bin",
            "/bin/Rscript.exe",
        ]),
        root,
    )?;
    ensure(
        matches!(
            run_explicit,
            BenchSubcommand::ReleaseRun(ReleaseRunArgs {
                platform: ReleasePlatform::WindowsX86_64,
                rscript_policy: RBaselinePolicy::ExplicitBinary(_),
                ..
            })
        ),
        "release-run explicit flags",
    )?;

    let run_no_r = parse_bench_cli(
        &argv(&[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-pc-windows-msvc",
            "--rook-bin",
            "/bin/rook.exe",
            "--json-out",
            "/out/arm.json",
            "--no-rscript",
        ]),
        root,
    )?;
    ensure(
        matches!(
            run_no_r,
            BenchSubcommand::ReleaseRun(ReleaseRunArgs {
                rscript_policy: RBaselinePolicy::Disabled,
                ..
            })
        ),
        "release-run --no-rscript",
    )
}

/// Verifies `release-run` CLI error validation across invalid flags and missing arguments.
#[test]
fn release_run_cli_parser_rejects_invalid_inputs() -> RookResult<()> {
    let root = Path::new("/ws");
    let bad_cases: &[&[&str]] = &[
        &["rook-bench", "release-run", "--bogus"],
        &["rook-bench", "release-run", "--target"],
        &["rook-bench", "release-run", "--target", "bad-triple"],
        &[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-apple-darwin",
            "--warmup",
            "abc",
        ],
        &[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-apple-darwin",
            "--runs",
            "abc",
        ],
        &[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-apple-darwin",
            "--rook-bin",
            "/bin/rook",
            "--json-out",
            "/o.json",
            "--runs",
            "0",
        ],
        &[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-apple-darwin",
            "--rook-bin",
            "/bin/rook",
            "--json-out",
            "/o.json",
            "--no-rscript",
            "--rscript-bin",
            "/bin/Rscript",
        ],
        &[
            "rook-bench",
            "release-run",
            "--rook-bin",
            "/bin/rook",
            "--json-out",
            "/o.json",
        ],
        &[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-apple-darwin",
            "--json-out",
            "/o.json",
        ],
        &[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-apple-darwin",
            "--rook-bin",
            "/bin/rook",
        ],
    ];
    for case in bad_cases {
        ensure(
            parse_bench_cli(&argv(case), root).is_err(),
            "invalid release-run CLI case rejected",
        )?;
    }
    Ok(())
}

/// Verifies `release-report` CLI flag parsing and error validation.
#[test]
fn release_report_cli_parser_covers_flags_and_errors() -> RookResult<()> {
    let root = Path::new("/ws");
    for case in [
        &["rook-bench", "release-report", "--bogus"][..],
        &["rook-bench", "release-report", "--tag"],
        &["rook-bench", "release-report", "--markdown-out", "/m.md"],
        &[
            "rook-bench",
            "release-report",
            "--tag",
            "   ",
            "--markdown-out",
            "/m.md",
        ],
        &["rook-bench", "release-report", "--tag", "v0.0.1"],
    ] {
        ensure(
            parse_bench_cli(&argv(case), root).is_err(),
            "invalid release-report CLI case rejected",
        )?;
    }

    let rep_ok = parse_bench_cli(
        &argv(&[
            "rook-bench",
            "release-report",
            "--tag",
            "v0.0.1",
            "--json",
            "/a.json",
            "--json-dir",
            "/dir",
            "--require-all-targets",
            "--allow-partial",
            "--require-all-targets",
            "--markdown-out",
            "/out/summary.md",
            "--release-body-out",
            "/out/body.md",
        ]),
        root,
    )?;
    ensure(
        rep_ok
            == BenchSubcommand::ReleaseReport(ReleaseReportArgs {
                release_tag: "v0.0.1".to_owned(),
                json_files: vec![PathBuf::from("/a.json")],
                json_dir: Some(PathBuf::from("/dir")),
                completeness: ReleaseTargetCompleteness::RequireAllTargets,
                markdown_out: PathBuf::from("/out/summary.md"),
                release_body_out: Some(PathBuf::from("/out/body.md")),
            }),
        "release-report flags",
    )
}

/// Verifies `probe_native_r4_arch` version and architecture validation branches.
#[test]
fn probe_native_r4_arch_enforces_version_and_silicon_match() -> RookResult<()> {
    let fs = ReleaseFakeFs::default();
    fs.put("/tools/Rscript", "bin");
    let work = Path::new("/work");

    let mut runner = ReleaseScriptedRunner::new(&fs, "4.6.2|aarch64");
    let ver = probe_native_r4_arch(
        Path::new("/tools/Rscript"),
        ReleasePlatform::MacosAarch64,
        work,
        &runner,
    )?;
    ensure(ver.as_str() == "4.6.2", "native aarch64 R 4.6.2 accepted")?;

    for fault in [
        ReleaseRunnerFault::SpawnIoOnCall(1),
        ReleaseRunnerFault::NonZeroExitOnCall(1),
        ReleaseRunnerFault::RProbeMissingPipe,
        ReleaseRunnerFault::RProbeVersion3,
        ReleaseRunnerFault::RProbeWrongArch,
    ] {
        runner.calls.set(0);
        runner.fault = fault;
        ensure(
            probe_native_r4_arch(
                Path::new("/tools/Rscript"),
                ReleasePlatform::WindowsArm64,
                work,
                &runner,
            )
            .is_err(),
            "Rscript probe fault rejected",
        )?;
    }
    Ok(())
}

/// Verifies `resolve_native_r_baseline` across `Disabled`, `ExplicitBinary`, and `AutoDetect`.
#[test]
fn resolve_native_r_baseline_covers_all_policies() -> RookResult<()> {
    let fs = ReleaseFakeFs::default();
    fs.put("/tools/Rscript", "bin");
    let env = ToolDiscoveryEnv::new(vec![PathBuf::from("/tools")]);
    let empty_env = ToolDiscoveryEnv::new(Vec::new());
    let work = Path::new("/work");
    let mut runner = ReleaseScriptedRunner::new(&fs, "4.6.2|aarch64");

    ensure(
        resolve_native_r_baseline(
            ReleasePlatform::WindowsArm64,
            &RBaselinePolicy::Disabled,
            work,
            &env,
            &fs,
            &runner,
        )?
        .is_none(),
        "Disabled policy skips Rscript",
    )?;
    ensure(
        resolve_native_r_baseline(
            ReleasePlatform::MacosAarch64,
            &RBaselinePolicy::ExplicitBinary(PathBuf::from("/tools/Rscript")),
            work,
            &env,
            &fs,
            &runner,
        )?
        .is_some(),
        "ExplicitBinary ok",
    )?;
    ensure(
        resolve_native_r_baseline(
            ReleasePlatform::MacosAarch64,
            &RBaselinePolicy::ExplicitBinary(PathBuf::from("/missing/Rscript")),
            work,
            &env,
            &fs,
            &runner,
        )
        .is_err(),
        "ExplicitBinary missing fails",
    )?;

    runner.fault = ReleaseRunnerFault::RProbeWrongArch;
    ensure(
        resolve_native_r_baseline(
            ReleasePlatform::WindowsArm64,
            &RBaselinePolicy::ExplicitBinary(PathBuf::from("/tools/Rscript")),
            work,
            &env,
            &fs,
            &runner,
        )
        .is_err(),
        "ExplicitBinary emulated arch fails",
    )?;
    ensure(
        resolve_native_r_baseline(
            ReleasePlatform::WindowsArm64,
            &RBaselinePolicy::AutoDetect,
            work,
            &empty_env,
            &fs,
            &runner,
        )?
        .is_none()
            && resolve_native_r_baseline(
                ReleasePlatform::WindowsArm64,
                &RBaselinePolicy::AutoDetect,
                work,
                &env,
                &fs,
                &runner,
            )?
            .is_none(),
        "AutoDetect absent or emulated -> None",
    )?;
    runner.fault = ReleaseRunnerFault::None;
    ensure(
        resolve_native_r_baseline(
            ReleasePlatform::LinuxAarch64,
            &RBaselinePolicy::AutoDetect,
            work,
            &env,
            &fs,
            &runner,
        )?
        .is_some(),
        "AutoDetect native -> Some",
    )
}

/// Verifies `collect_multi_suite_workloads` ordering, filtering, and I/O errors.
#[test]
fn multi_suite_workload_collection_covers_all_branches() -> RookResult<()> {
    let fs = ReleaseFakeFs::default();
    fs.put("/s2/08_sustained.R", "print(TRUE)\n");
    fs.put("/s1/01_short.R", "print(TRUE)\n");
    let dirs = vec![PathBuf::from("/s2"), PathBuf::from("/s1")];
    let all = collect_multi_suite_workloads(&dirs, None, &fs)?;
    ensure(
        all.len() == 2 && all.first().is_some_and(|(_, s)| s.as_str() == "01_short"),
        "sorted across suite_dirs",
    )?;
    ensure(
        collect_multi_suite_workloads(&dirs, Some("08_"), &fs)?.len() == 1,
        "filtered to 1 workload",
    )?;
    ensure(
        collect_multi_suite_workloads(&dirs, Some("nope"), &fs).is_err(),
        "empty filter fails",
    )?;
    let mut bad_fs = ReleaseFakeFs::default();
    bad_fs.fail_list_dir.insert(PathBuf::from("/s2"));
    ensure(
        collect_multi_suite_workloads(&dirs, None, &bad_fs).is_err(),
        "list_r_files Io error propagates",
    )
}

/// Builds a baseline [`ReleaseFakeFs`] and [`ReleaseRunArgs`] fixture for `run_release_benchmarks`.
///
/// # Returns
/// Pair `(ReleaseFakeFs, ReleaseRunArgs)`.
///
/// # Errors
/// Propagates [`MeasuredRuns::try_new`] errors.
fn make_release_run_fixture() -> RookResult<(ReleaseFakeFs, ReleaseRunArgs)> {
    let fs = ReleaseFakeFs::default();
    fs.put("/bin/rook", "ROOK_BIN");
    fs.put("/tools/Rscript", "RSCRIPT_BIN");
    fs.put(
        "/ws/benches/01_lit.R",
        "# RUN: %rook run -O3 %s\nprint(TRUE)\n# CHECK: [1] TRUE\n",
    );
    fs.put("/ws/sustained/08_plain.R", "print(TRUE)\n");

    let args = ReleaseRunArgs {
        platform: ReleasePlatform::MacosAarch64,
        rook_bin: PathBuf::from("/bin/rook"),
        suite_dirs: vec![PathBuf::from("/ws/benches"), PathBuf::from("/ws/sustained")],
        work_dir: PathBuf::from("/ws/work"),
        json_out: PathBuf::from("/ws/dist/bench.json"),
        markdown_out: Some(PathBuf::from("/ws/dist/bench.md")),
        warmup_runs: WarmupRuns::new(1),
        measured_runs: MeasuredRuns::try_new(2)?,
        suite_filter: None,
        rscript_policy: RBaselinePolicy::AutoDetect,
    };
    Ok((fs, args))
}

/// Verifies end-to-end `run_release_benchmarks` hybrid + self-contained runs and CLI dispatch.
#[test]
fn release_run_executes_hybrid_and_self_contained_suites() -> RookResult<()> {
    let (fs, mut args) = make_release_run_fixture()?;
    let env = ToolDiscoveryEnv::new(vec![PathBuf::from("/tools")]);
    let runner = ReleaseScriptedRunner::new(&fs, "4.6.2|aarch64");
    let clock = SteppingClock::new(250);
    let ok_llvm = ReleaseMockLlvmDriver { fail: false };

    // 1. Hybrid run with native GNU R 4.6.2 + markdown_out Some(...)
    let report = run_release_benchmarks(&args, &ok_llvm, &env, &fs, &runner, &clock)?;
    ensure(
        report.workloads.len() == 2 && report.official_r_version.is_some(),
        "hybrid run recorded 2 workloads with GNU R",
    )?;
    let raw_json = fs.read_to_string(&args.json_out)?;
    let decoded = parse_release_target_report("bench.json", &raw_json)?;
    ensure(decoded == report, "JSON lossless round-trip")?;
    let raw_md = fs.read_to_string(Path::new("/ws/dist/bench.md"))?;
    ensure(
        raw_md.contains("Rook Release Benchmarks — macOS aarch64")
            && raw_md.contains("`01_lit`")
            && raw_md.contains("`08_plain`"),
        "per-target markdown generated",
    )?;

    // 2. Self-contained Windows ARM64 run via CLI (`--no-rscript`, bare `json_out` with no parent dir)
    fs.put("/bin/rook.exe", "ROOK_WIN_ARM64");
    let cli_self = run_bench_cli_with_all_ports(
        &argv(&[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-pc-windows-msvc",
            "--rook-bin",
            "/bin/rook.exe",
            "--suite-dir",
            "/ws/benches",
            "--work-dir",
            "/ws/work",
            "--json-out",
            "bare_arm64.json",
            "--warmup",
            "0",
            "--runs",
            "1",
            "--no-rscript",
        ]),
        Path::new("/ws"),
        &ok_llvm,
        &env,
        &fs,
        &runner,
        &clock,
    )?;
    ensure(
        cli_self.contains("Windows ARM64") && cli_self.contains("GNU R: self-contained"),
        "self-contained CLI summary",
    )?;

    // 3. Hybrid CLI run via `run_bench_cli_with_ports` (exercising StdBenchClock)
    let cli_hybrid = run_bench_cli_with_ports(
        &argv(&[
            "rook-bench",
            "release-run",
            "--target",
            "aarch64-apple-darwin",
            "--rook-bin",
            "/bin/rook",
            "--suite-dir",
            "/ws/benches",
            "--work-dir",
            "/ws/work",
            "--json-out",
            "/ws/dist/macos.json",
            "--warmup",
            "0",
            "--runs",
            "1",
        ]),
        Path::new("/ws"),
        &ok_llvm,
        &env,
        &fs,
        &runner,
    )?;
    ensure(
        cli_hybrid.contains("GNU R: 4.6.2"),
        "hybrid CLI summary reports R version",
    )?;

    // Also cover `markdown_out: None` directly on `run_release_benchmarks`
    args.markdown_out = None;
    args.warmup_runs = WarmupRuns::new(0);
    args.measured_runs = MeasuredRuns::try_new(1)?;
    let _ = run_release_benchmarks(&args, &ok_llvm, &env, &fs, &runner, &clock)?;
    Ok(())
}

/// Covers `run_release_benchmarks` subprocess, `RSession`, and parity fault paths.
#[test]
fn release_run_propagates_subprocess_eval_and_parity_faults() -> RookResult<()> {
    let env = ToolDiscoveryEnv::new(vec![PathBuf::from("/tools")]);
    let clock = SteppingClock::new(100);
    let ok_llvm = ReleaseMockLlvmDriver { fail: false };
    let fail_llvm = ReleaseMockLlvmDriver { fail: true };

    let (fs0, mut args0) = make_release_run_fixture()?;
    args0.rook_bin = PathBuf::from("/missing/rook");
    let r0 = ReleaseScriptedRunner::new(&fs0, "4.6.2|aarch64");
    ensure(
        run_release_benchmarks(&args0, &ok_llvm, &env, &fs0, &r0, &clock).is_err()
            && run_bench_cli_with_all_ports(
                &argv(&[
                    "rook-bench",
                    "release-run",
                    "--target",
                    "aarch64-apple-darwin",
                    "--rook-bin",
                    "/missing/rook",
                    "--json-out",
                    "/out.json",
                ]),
                Path::new("/ws"),
                &ok_llvm,
                &env,
                &fs0,
                &r0,
                &clock,
            )
            .is_err(),
        "missing rook_bin fails",
    )?;

    let (fs_llvm, args_llvm) = make_release_run_fixture()?;
    let r_llvm = ReleaseScriptedRunner::new(&fs_llvm, "4.6.2|aarch64");
    ensure(
        run_release_benchmarks(&args_llvm, &fail_llvm, &env, &fs_llvm, &r_llvm, &clock).is_err(),
        "failing LLVM audit propagates",
    )?;

    for (warmup, bad_r) in [
        (1_u32, "stop('warmup eval error')\n"),
        (0_u32, "stop('measured eval error')\n"),
        (0_u32, "# RUN:   \nprint(TRUE)\n"),
        (0_u32, "# RUN: %rook run %s\nprint(TRUE)\n# CHECK: [1] 99\n"),
    ] {
        let (fs_bad_r, mut args_bad_r) = make_release_run_fixture()?;
        fs_bad_r.put("/ws/benches/01_lit.R", bad_r);
        args_bad_r.warmup_runs = WarmupRuns::new(warmup);
        let r_bad = ReleaseScriptedRunner::new(&fs_bad_r, "4.6.2|aarch64");
        ensure(
            run_release_benchmarks(&args_bad_r, &ok_llvm, &env, &fs_bad_r, &r_bad, &clock).is_err(),
            "RSession / FileCheck error propagates",
        )?;
    }

    for call_idx in 1_u32..=13_u32 {
        for fault in [
            ReleaseRunnerFault::SpawnIoOnCall(call_idx),
            ReleaseRunnerFault::NonZeroExitOnCall(call_idx),
        ] {
            let (fs_c, mut args_c) = make_release_run_fixture()?;
            args_c.warmup_runs = WarmupRuns::new(1);
            args_c.measured_runs = MeasuredRuns::try_new(1)?;
            args_c.rscript_policy =
                RBaselinePolicy::ExplicitBinary(PathBuf::from("/tools/Rscript"));
            let mut runner_c = ReleaseScriptedRunner::new(&fs_c, "4.6.2|aarch64");
            runner_c.fault = fault;
            ensure(
                run_release_benchmarks(&args_c, &ok_llvm, &env, &fs_c, &runner_c, &clock).is_err(),
                "subprocess spawn/exit fault propagates",
            )?;
        }
    }

    for fault in [
        ReleaseRunnerFault::SkipWritingRookBin,
        ReleaseRunnerFault::FailRookO3Build,
        ReleaseRunnerFault::MismatchO2Stdout,
        ReleaseRunnerFault::MismatchO3Stdout,
        ReleaseRunnerFault::SkipWritingRc,
        ReleaseRunnerFault::MismatchRStdout,
    ] {
        let (fs_p, mut args_p) = make_release_run_fixture()?;
        args_p.rscript_policy = RBaselinePolicy::ExplicitBinary(PathBuf::from("/tools/Rscript"));
        let mut runner_p = ReleaseScriptedRunner::new(&fs_p, "4.6.2|aarch64");
        runner_p.fault = fault;
        ensure(
            run_release_benchmarks(&args_p, &ok_llvm, &env, &fs_p, &runner_p, &clock).is_err(),
            "parity or missing artifact fault propagates",
        )?;
    }
    Ok(())
}

/// Covers `run_release_benchmarks` directory creation, file read, list, and write fault paths.
#[test]
fn release_run_propagates_filesystem_faults() -> RookResult<()> {
    let env = ToolDiscoveryEnv::new(vec![PathBuf::from("/tools")]);
    let clock = SteppingClock::new(100);
    let ok_llvm = ReleaseMockLlvmDriver { fail: false };

    let dir_faults = [
        "/ws/work/aarch64-apple-darwin",
        "/ws/work/aarch64-apple-darwin/01_lit",
        "/ws/dist",
        "/ws/md_dir",
    ];
    for bad_dir in dir_faults {
        let (mut fs_d, mut args_d) = make_release_run_fixture()?;
        args_d.markdown_out = Some(PathBuf::from("/ws/md_dir/bench.md"));
        fs_d.fail_create_dir.insert(PathBuf::from(bad_dir));
        let runner_d = ReleaseScriptedRunner::new(&fs_d, "4.6.2|aarch64");
        ensure(
            run_release_benchmarks(&args_d, &ok_llvm, &env, &fs_d, &runner_d, &clock).is_err(),
            "create_dir_all fault propagates",
        )?;
    }

    let (mut fs_read_script, args_read_script) = make_release_run_fixture()?;
    fs_read_script
        .fail_read_str
        .insert(PathBuf::from("/ws/benches/01_lit.R"));
    let runner_read = ReleaseScriptedRunner::new(&fs_read_script, "4.6.2|aarch64");
    ensure(
        run_release_benchmarks(
            &args_read_script,
            &ok_llvm,
            &env,
            &fs_read_script,
            &runner_read,
            &clock,
        )
        .is_err(),
        "workload read_to_string fault propagates",
    )?;

    let (mut fs_list_suite, args_list_suite) = make_release_run_fixture()?;
    fs_list_suite
        .fail_list_dir
        .insert(PathBuf::from("/ws/benches"));
    let runner_list = ReleaseScriptedRunner::new(&fs_list_suite, "4.6.2|aarch64");
    ensure(
        run_release_benchmarks(
            &args_list_suite,
            &ok_llvm,
            &env,
            &fs_list_suite,
            &runner_list,
            &clock,
        )
        .is_err(),
        "suite list_r_files fault propagates",
    )?;

    for bad_write in [
        "/ws/work/aarch64-apple-darwin/01_lit/01_lit.R",
        "/ws/dist/bench.json",
        "/ws/dist/bench.md",
    ] {
        let (mut fs_w, args_w) = make_release_run_fixture()?;
        fs_w.fail_write_bytes.insert(PathBuf::from(bad_write));
        let runner_w = ReleaseScriptedRunner::new(&fs_w, "4.6.2|aarch64");
        ensure(
            run_release_benchmarks(&args_w, &ok_llvm, &env, &fs_w, &runner_w, &clock).is_err(),
            "write_bytes fault propagates",
        )?;
    }
    Ok(())
}

/// Verifies top-level and `opt_audit` schema validation in `parse_release_target_report`.
#[test]
fn release_json_decoder_validates_top_level_and_audit_fields() -> RookResult<()> {
    let self_rep = sample_target_report(ReleasePlatform::WindowsArm64, None, true)?;
    let self_json = serialize_release_target_report(&self_rep);
    ensure(
        parse_release_target_report("arm64.json", &self_json)? == self_rep,
        "round-trip with null official_r",
    )?;

    let r_rep = sample_target_report(ReleasePlatform::LinuxX86_64, Some("4.6.2"), true)?;
    let base: Value =
        serde_json::from_str(&serialize_release_target_report(&r_rep)).map_err(|e| {
            RookError::BenchmarkJsonParse {
                context: "base".to_owned(),
                message: e.to_string(),
            }
        })?;

    ensure(
        parse_release_target_report("bad", "{not json").is_err(),
        "syntax error rejected",
    )?;

    for key in [
        "schema_version",
        "target_triple",
        "warmup_runs",
        "measured_runs",
        "opt_audit",
        "workloads",
    ] {
        let mut doc = base.clone();
        if let Some(map) = doc.as_object_mut() {
            map.remove(key);
        }
        ensure(
            parse_release_target_report("missing-top", &doc.to_string()).is_err(),
            "missing top-level key rejected",
        )?;
    }

    let mut absent_optionals = base.clone();
    if let Some(map) = absent_optionals.as_object_mut() {
        map.remove("official_r_version");
        if let Some(arr) = map.get_mut("workloads").and_then(Value::as_array_mut)
            && let Some(first) = arr.first_mut().and_then(Value::as_object_mut)
        {
            first.remove("official_r");
        }
    }
    ensure(
        parse_release_target_report("absent-opt", &absent_optionals.to_string())?
            .official_r_version
            .is_none(),
        "absent optional fields default to None",
    )?;

    for (key, val) in [
        ("schema_version", json!(99)),
        ("target_triple", json!("mips64-unknown-none")),
        ("measured_runs", json!(0)),
        ("official_r_version", json!(462)),
        ("official_r_version", json!("3.6.3")),
        ("workloads", json!([])),
    ] {
        let mut doc = base.clone();
        if let Some(map) = doc.as_object_mut() {
            map.insert(key.to_owned(), val);
        }
        ensure(
            parse_release_target_report("mut-top", &doc.to_string()).is_err(),
            "invalid top-level value rejected",
        )?;
    }

    for audit_key in [
        "unopt_elemental_kernels",
        "fused_elemental_kernels",
        "compact_range_zero_alloc",
        "cow_in_place_verified",
        "o0_kernel_loops",
        "o3_kernel_loops",
        "o3_simd_verified",
        "jit_fast_path_nanos",
    ] {
        let mut doc = base.clone();
        if let Some(audit) = doc.get_mut("opt_audit").and_then(Value::as_object_mut) {
            audit.remove(audit_key);
        }
        ensure(
            parse_release_target_report("mut-audit", &doc.to_string()).is_err(),
            "missing opt_audit field rejected",
        )?;
    }
    Ok(())
}

/// Verifies per-workload, `eval_session`, and compiler-mode validation in `parse_release_target_report`.
#[test]
fn release_json_decoder_validates_workload_and_mode_fields() -> RookResult<()> {
    let r_rep = sample_target_report(ReleasePlatform::LinuxX86_64, Some("4.6.2"), true)?;
    let base: Value =
        serde_json::from_str(&serialize_release_target_report(&r_rep)).map_err(|e| {
            RookError::BenchmarkJsonParse {
                context: "base".to_owned(),
                message: e.to_string(),
            }
        })?;

    for wl_key in ["stem", "eval_session", "rook_o2", "rook_o3"] {
        let mut doc = base.clone();
        if let Some(wl) = doc
            .get_mut("workloads")
            .and_then(Value::as_array_mut)
            .and_then(|a| a.first_mut())
            .and_then(Value::as_object_mut)
        {
            wl.remove(wl_key);
        }
        ensure(
            parse_release_target_report("mut-wl", &doc.to_string()).is_err(),
            "missing workload field rejected",
        )?;
    }

    let mut bad_stem_doc = base.clone();
    if let Some(wl) = bad_stem_doc
        .get_mut("workloads")
        .and_then(Value::as_array_mut)
        .and_then(|a| a.first_mut())
        .and_then(Value::as_object_mut)
    {
        wl.insert("stem".to_owned(), json!("   "));
    }
    ensure(
        parse_release_target_report("empty-stem", &bad_stem_doc.to_string()).is_err(),
        "empty stem rejected",
    )?;

    for eval_key in ["median_micros", "stddev_micros", "cow_copies"] {
        let mut doc = base.clone();
        if let Some(ev) = doc
            .get_mut("workloads")
            .and_then(Value::as_array_mut)
            .and_then(|a| a.first_mut())
            .and_then(|w| w.get_mut("eval_session"))
            .and_then(Value::as_object_mut)
        {
            ev.remove(eval_key);
        }
        ensure(
            parse_release_target_report("mut-eval", &doc.to_string()).is_err(),
            "missing eval_session field rejected",
        )?;
    }

    for mode_section in ["rook_o2", "rook_o3", "official_r"] {
        for mode_key in [
            "compile_median_micros",
            "compile_stddev_micros",
            "run_median_micros",
            "run_stddev_micros",
            "artifact_bytes",
        ] {
            let mut doc = base.clone();
            if let Some(m) = doc
                .get_mut("workloads")
                .and_then(Value::as_array_mut)
                .and_then(|a| a.first_mut())
                .and_then(|w| w.get_mut(mode_section))
                .and_then(Value::as_object_mut)
            {
                m.remove(mode_key);
            }
            ensure(
                parse_release_target_report("mut-mode", &doc.to_string()).is_err(),
                "missing mode field rejected",
            )?;
        }
    }
    Ok(())
}

/// Verifies 5-platform Markdown matrix rendering and `release-report` happy-path aggregation.
#[test]
fn multi_platform_markdown_matrix_and_release_report_render_all_targets() -> RookResult<()> {
    let fs = ReleaseFakeFs::default();
    let ok_llvm = ReleaseMockLlvmDriver { fail: false };
    let env = ToolDiscoveryEnv::new(Vec::new());
    let runner = ReleaseScriptedRunner::new(&fs, "4.6.2|aarch64");
    let clock = SteppingClock::new(100);

    let mut five_map = BTreeMap::new();
    for plat in ReleasePlatform::ALL {
        let r_ver = if plat == ReleasePlatform::WindowsArm64 {
            None
        } else {
            Some("4.6.2")
        };
        let audit_ok = plat != ReleasePlatform::LinuxAarch64;
        let mut rep = sample_target_report(plat, r_ver, audit_ok)?;
        if plat == ReleasePlatform::WindowsX86_64 {
            let extra_wl =
                ReleaseWorkloadMetrics {
                    stem: WorkloadStem::try_new("02_nbody")?,
                    ..rep.workloads.first().cloned().ok_or_else(|| {
                        RookError::BenchmarkCliUsage {
                            message: "missing first".to_owned(),
                        }
                    })?
                };
            rep.workloads.push(extra_wl);
        }
        let fname = format!(
            "/assets/rook-v0.0.1-{}-benchmarks.json",
            plat.target_triple()
        );
        fs.put(&fname, &serialize_release_target_report(&rep));
        five_map.insert(plat, rep);
    }
    fs.put("/assets/unrelated_metadata.json", "{}");

    let mut partial_map = BTreeMap::new();
    let mut empty_wl_rep = sample_target_report(ReleasePlatform::MacosAarch64, None, true)?;
    empty_wl_rep.workloads.clear();
    partial_map.insert(ReleasePlatform::MacosAarch64, empty_wl_rep);
    ensure(
        render_cross_platform_matrix_table(&partial_map).contains("| — |"),
        "missing platforms render em-dash",
    )?;
    let _ = render_single_target_release_markdown(
        five_map
            .get(&ReleasePlatform::WindowsArm64)
            .ok_or_else(|| RookError::BenchmarkCliUsage {
                message: "missing win arm64".to_owned(),
            })?,
    );

    let full_sec = render_multi_platform_release_markdown("v0.0.1", &five_map);
    ensure(
        full_sec.contains("Windows x86_64")
            && full_sec.contains("Windows ARM64")
            && full_sec.contains("macOS aarch64")
            && full_sec.contains("Linux x86_64")
            && full_sec.contains("Linux aarch64")
            && full_sec.contains("WASM32 WASI SIMD128 (Wasmtime)")
            && full_sec.contains("WASM32 Browser/ESM SIMD128 (V8)")
            && full_sec.contains("FAIL")
            && full_sec.contains("PASS"),
        "all 7 platforms and audit badges rendered",
    )?;
    ensure(
        render_github_release_body("v0.0.1", &five_map)
            .contains("Prebuilt PGO + Fat-LTO Release Archives (`v0.0.1`)"),
        "GitHub release body rendered",
    )?;

    let cli_out = run_bench_cli_with_all_ports(
        &argv(&[
            "rook-bench",
            "release-report",
            "--tag",
            "v0.0.1",
            "--json-dir",
            "/assets",
            "--require-all-targets",
            "--markdown-out",
            "/out/BENCHMARKS-v0.0.1.md",
            "--release-body-out",
            "/out_body/release-body.md",
        ]),
        Path::new("/"),
        &ok_llvm,
        &env,
        &fs,
        &runner,
        &clock,
    )?;
    ensure(
        cli_out.contains("aggregated 7 target(s) for 'v0.0.1'"),
        "all 7 targets aggregated via CLI",
    )
}

/// Covers `aggregate_release_benchmark_reports` completeness, duplicate, and bad-JSON validation.
#[test]
fn release_report_rejects_incomplete_duplicate_and_malformed_reports() -> RookResult<()> {
    let fs = ReleaseFakeFs::default();
    let ok_llvm = ReleaseMockLlvmDriver { fail: false };
    let env = ToolDiscoveryEnv::new(Vec::new());
    let runner = ReleaseScriptedRunner::new(&fs, "4.6.2|aarch64");
    let clock = SteppingClock::new(100);

    let mac_rep = sample_target_report(ReleasePlatform::MacosAarch64, Some("4.6.2"), true)?;
    let mac_json = serialize_release_target_report(&mac_rep);
    let mac_path = PathBuf::from("/assets/rook-v0.0.1-aarch64-apple-darwin-benchmarks.json");
    fs.put(&mac_path, &mac_json);

    let partial_args = ReleaseReportArgs {
        release_tag: "v0.0.1".to_owned(),
        json_files: vec![mac_path.clone()],
        json_dir: None,
        completeness: ReleaseTargetCompleteness::AllowPartial,
        markdown_out: PathBuf::from("bare_summary.md"),
        release_body_out: None,
    };
    ensure(
        aggregate_release_benchmark_reports(&partial_args, &fs)?.len() == 1,
        "AllowPartial 1 target",
    )?;

    ensure(
        aggregate_release_benchmark_reports(
            &ReleaseReportArgs {
                completeness: ReleaseTargetCompleteness::RequireAllTargets,
                ..partial_args.clone()
            },
            &fs,
        )
        .is_err()
            && run_bench_cli_with_all_ports(
                &argv(&[
                    "rook-bench",
                    "release-report",
                    "--tag",
                    "v0.0.1",
                    "--require-all-targets",
                    "--markdown-out",
                    "/m.md",
                ]),
                Path::new("/"),
                &ok_llvm,
                &env,
                &fs,
                &runner,
                &clock,
            )
            .is_err(),
        "RequireAllFive rejects partial set & empty JSON list",
    )?;

    fs.put("/dup/copy-benchmarks.json", &mac_json);
    ensure(
        aggregate_release_benchmark_reports(
            &ReleaseReportArgs {
                json_files: vec![mac_path, PathBuf::from("/dup/copy-benchmarks.json")],
                ..partial_args.clone()
            },
            &fs,
        )
        .is_err(),
        "duplicate platform JSON rejected",
    )?;

    fs.put("/bad/broken-benchmarks.json", "{bad");
    ensure(
        aggregate_release_benchmark_reports(
            &ReleaseReportArgs {
                json_files: vec![PathBuf::from("/bad/broken-benchmarks.json")],
                ..partial_args
            },
            &fs,
        )
        .is_err(),
        "malformed JSON in aggregate fails",
    )
}

/// Covers `aggregate_release_benchmark_reports` directory listing, file read, mkdir, and write faults.
#[test]
fn release_report_propagates_filesystem_faults() -> RookResult<()> {
    let mac_rep = sample_target_report(ReleasePlatform::MacosAarch64, Some("4.6.2"), true)?;
    let mac_json = serialize_release_target_report(&mac_rep);
    let mac_path = PathBuf::from("/assets/rook-v0.0.1-aarch64-apple-darwin-benchmarks.json");
    let partial_args = ReleaseReportArgs {
        release_tag: "v0.0.1".to_owned(),
        json_files: vec![mac_path.clone()],
        json_dir: None,
        completeness: ReleaseTargetCompleteness::AllowPartial,
        markdown_out: PathBuf::from("bare_summary.md"),
        release_body_out: None,
    };

    let mut fs_list_err = ReleaseFakeFs::default();
    fs_list_err.fail_list_dir.insert(PathBuf::from("/assets"));
    ensure(
        aggregate_release_benchmark_reports(
            &ReleaseReportArgs {
                json_files: Vec::new(),
                json_dir: Some(PathBuf::from("/assets")),
                ..partial_args.clone()
            },
            &fs_list_err,
        )
        .is_err(),
        "json_dir list error propagates",
    )?;

    let mut fs_read_err = ReleaseFakeFs::default();
    fs_read_err.put(&mac_path, &mac_json);
    fs_read_err.fail_read_str.insert(mac_path.clone());
    ensure(
        aggregate_release_benchmark_reports(&partial_args, &fs_read_err).is_err(),
        "read_to_string error propagates",
    )?;

    for bad_dir in ["/md_err", "/body_err"] {
        let mut fs_dir = ReleaseFakeFs::default();
        fs_dir.put(&mac_path, &mac_json);
        fs_dir.fail_create_dir.insert(PathBuf::from(bad_dir));
        ensure(
            aggregate_release_benchmark_reports(
                &ReleaseReportArgs {
                    markdown_out: PathBuf::from("/md_err/out.md"),
                    release_body_out: Some(PathBuf::from("/body_err/body.md")),
                    ..partial_args.clone()
                },
                &fs_dir,
            )
            .is_err(),
            "output parent create_dir error propagates",
        )?;
    }

    for bad_write in ["/md_ok/out.md", "/body_ok/body.md"] {
        let mut fs_wr = ReleaseFakeFs::default();
        fs_wr.put(&mac_path, &mac_json);
        fs_wr.fail_write_bytes.insert(PathBuf::from(bad_write));
        ensure(
            aggregate_release_benchmark_reports(
                &ReleaseReportArgs {
                    markdown_out: PathBuf::from("/md_ok/out.md"),
                    release_body_out: Some(PathBuf::from("/body_ok/body.md")),
                    ..partial_args.clone()
                },
                &fs_wr,
            )
            .is_err(),
            "output write_bytes error propagates",
        )?;
    }
    Ok(())
}

/// Covers `Wasm32WasiP1` (`wasmtime`) and `Wasm32UnknownV8` (`node`) execution & error paths in `run_release_benchmarks`.
#[test]
fn wasm_release_run_covers_wasmtime_and_node_v8_modes() -> RookResult<()> {
    // Exercise `Wasm32WasiP1` (`wasmtime`) and `Wasm32UnknownV8` (`node`) in `run_release_benchmarks`
    // across happy paths, missing runtime binaries, and V8 harness write failure!
    let fs_wasm = ReleaseFakeFs::default();
    fs_wasm.put("/sdk/rook.wasm", "WASI_CLI_WASM");
    fs_wasm.put("/sdk/rook_wasm_simd128.wasm", "V8_SDK_WASM");
    fs_wasm.put("/tools/wasmtime", "WASMTIME_BIN");
    fs_wasm.put("/tools/node", "NODE_BIN");
    fs_wasm.put("/tools/Rscript", "RSCRIPT_BIN");
    fs_wasm.put("/suites/01_mandelbrot.R", "print(TRUE)\n");

    let ok_llvm = ReleaseMockLlvmDriver { fail: false };
    let empty_env = ToolDiscoveryEnv::new(Vec::new());
    let tools_env = ToolDiscoveryEnv::new(vec![PathBuf::from("/tools")]);
    let runner_x64 = ReleaseScriptedRunner::new(&fs_wasm, "4.6.2|x86_64");
    let clock = SteppingClock::new(50);

    let wasi_args = ReleaseRunArgs {
        platform: ReleasePlatform::Wasm32WasiP1,
        rook_bin: PathBuf::from("/sdk/rook.wasm"),
        suite_dirs: vec![PathBuf::from("/suites")],
        work_dir: PathBuf::from("/work"),
        json_out: PathBuf::from("/out/wasi-benchmarks.json"),
        markdown_out: Some(PathBuf::from("/out/wasi-benchmarks.md")),
        warmup_runs: WarmupRuns::new(1),
        measured_runs: MeasuredRuns::try_new(2)?,
        suite_filter: None,
        rscript_policy: RBaselinePolicy::AutoDetect,
    };
    ensure(
        rook_bench::run_release_benchmarks(
            &wasi_args,
            &ok_llvm,
            &empty_env,
            &fs_wasm,
            &runner_x64,
            &clock,
        )
        .is_err(),
        "Wasm32WasiP1 fails cleanly when wasmtime is missing on PATH",
    )?;
    let wasi_rep = rook_bench::run_release_benchmarks(
        &wasi_args,
        &ok_llvm,
        &tools_env,
        &fs_wasm,
        &runner_x64,
        &clock,
    )?;
    ensure(
        wasi_rep.platform == ReleasePlatform::Wasm32WasiP1 && wasi_rep.official_r_version.is_some(),
        "Wasm32WasiP1 release-run succeeded with native x86_64 Rscript comparison",
    )?;

    let v8_args = ReleaseRunArgs {
        platform: ReleasePlatform::Wasm32UnknownV8,
        rook_bin: PathBuf::from("/sdk/rook_wasm_simd128.wasm"),
        json_out: PathBuf::from("/out/v8-benchmarks.json"),
        markdown_out: None,
        rscript_policy: RBaselinePolicy::Disabled,
        ..wasi_args
    };
    ensure(
        rook_bench::run_release_benchmarks(
            &v8_args,
            &ok_llvm,
            &empty_env,
            &fs_wasm,
            &runner_x64,
            &clock,
        )
        .is_err(),
        "Wasm32UnknownV8 fails cleanly when node is missing on PATH",
    )?;
    let v8_rep = rook_bench::run_release_benchmarks(
        &v8_args,
        &ok_llvm,
        &tools_env,
        &fs_wasm,
        &runner_x64,
        &clock,
    )?;
    ensure(
        v8_rep.platform == ReleasePlatform::Wasm32UnknownV8,
        "Wasm32UnknownV8 release-run succeeded across O2 and O3",
    )?;

    let mut fs_v8_err = ReleaseFakeFs::default();
    fs_v8_err.put("/sdk/rook_wasm_simd128.wasm", "V8_SDK_WASM");
    fs_v8_err.put("/tools/node", "NODE_BIN");
    fs_v8_err.put("/suites/01_mandelbrot.R", "print(TRUE)\n");
    fs_v8_err.fail_write_bytes.insert(PathBuf::from(
        "/work/wasm32-unknown-unknown/01_mandelbrot/_rook_v8_bench.mjs",
    ));
    ensure(
        rook_bench::run_release_benchmarks(
            &v8_args,
            &ok_llvm,
            &tools_env,
            &fs_v8_err,
            &runner_x64,
            &clock,
        )
        .is_err(),
        "V8 harness write_bytes error propagates",
    )?;
    Ok(())
}
