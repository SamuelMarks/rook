// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Shared hexagonal mocks and report builders for `rook-bench` release tests.

use rook_bench::{
    BenchClockPort, BenchCommandOutput, BenchCommandSpec, BenchFsPort, BenchProcessPort, ByteCount,
    DurationMicros, EvalSessionMetrics, MeasuredRuns, NativeModeMetrics, OptimizationAuditReport,
    ProcessExitStatus, RBaselinePolicy, RCompilerVersion, ReleasePlatform, ReleaseRunArgs,
    ReleaseTargetBenchmarkReport, ReleaseWorkloadMetrics, TimingStats, WarmupRuns, WorkloadStem,
};
use rook_codegen::{LlvmToolDriver, OptLevel, codegen_err};
use rook_error::{RookError, RookResult};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// Configurable mock [`LlvmToolDriver`] for `release-run` `-O3` optimization audit tests.
pub struct ReleaseMockLlvmDriver {
    /// Whether `ir_to_assembly` should fail with a simulated `Codegen` error.
    pub fail: bool,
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
pub struct SteppingClock {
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
    pub const fn new(step_micros: u64) -> Self {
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
pub struct ReleaseFakeFs {
    /// Stored virtual files indexed by path.
    pub files: RefCell<BTreeMap<PathBuf, Vec<u8>>>,
    /// Paths where `read_to_string` fails.
    pub fail_read_str: BTreeSet<PathBuf>,
    /// Paths where `read_bytes` fails.
    pub fail_read_bytes: BTreeSet<PathBuf>,
    /// Paths where `write_bytes` fails.
    pub fail_write_bytes: BTreeSet<PathBuf>,
    /// Directories where `create_dir_all` fails.
    pub fail_create_dir: BTreeSet<PathBuf>,
    /// Directories where `list_files_with_ext` / `list_subdirs` fails.
    pub fail_list_dir: BTreeSet<PathBuf>,
}

impl ReleaseFakeFs {
    /// Stores UTF-8 `content` at `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    /// * `content` - UTF-8 text to store.
    pub fn put(&self, path: impl Into<PathBuf>, content: &str) {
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
pub enum ReleaseRunnerFault {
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
pub struct ReleaseScriptedRunner<'a> {
    /// Shared virtual filesystem updated when `cmpfile` or `rook build` runs.
    pub fs: &'a ReleaseFakeFs,
    /// Active fault mode.
    pub fault: ReleaseRunnerFault,
    /// Reported `Rscript` version|arch probe string on normal runs.
    pub r_probe_output: &'static str,
    /// Invocation counter (`1`-based on increment).
    pub calls: Cell<u32>,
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
    pub const fn new(fs: &'a ReleaseFakeFs, r_probe_output: &'static str) -> Self {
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
pub fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// Builds a baseline [`ReleaseFakeFs`] and [`ReleaseRunArgs`] fixture for `run_release_benchmarks`.
///
/// # Returns
/// Pair `(ReleaseFakeFs, ReleaseRunArgs)`.
///
/// # Errors
/// Propagates [`MeasuredRuns::try_new`] errors.
pub fn make_release_run_fixture() -> RookResult<(ReleaseFakeFs, ReleaseRunArgs)> {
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
pub fn sample_target_report(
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
