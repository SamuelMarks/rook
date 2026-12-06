// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic 100% function, line, region, and branch coverage tests for `rook-bench`
//! comparative benchmarking (`types`, `ports`, `json`, `markdown`, `cli`, and `compare`).

use core::num::NonZeroU32;
use rook_bench::{
    BENCHMARK_TABLE_END, BENCHMARK_TABLE_START, BenchCommandOutput, BenchCommandSpec, BenchFsPort,
    BenchProcessPort, BenchSubcommand, BenchmarkCliArgs, BenchmarkWorkloadRow, ByteCount,
    CompilerModeMetrics, DurationMicros, GnuRRegressionPolicy, MeasuredRuns, O3MonotonicityPolicy,
    OsBenchProcessRunner, ProcessExitStatus, RCompilerVersion, SampleStats, SpeedupVerdict,
    StdBenchFs, ToolDiscoveryEnv, WarmupRuns, WorkloadStem, collect_filtered_workloads,
    format_duration_ms, format_kib, format_mib, format_speed_ratio, format_speedup_verdict,
    parse_bench_cli, parse_hyperfine_json, parse_scaled_u64, probe_official_r_version,
    render_benchmark_table, run_bench_cli_with_ports, run_comparative_benchmarks,
    upsert_benchmark_table_in_markdown, verify_row_thresholds,
};
use rook_codegen::{LlvmToolDriver, OptLevel};
use rook_error::{RookError, RookResult, ensure};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Stub [`LlvmToolDriver`] used when exercising `run_bench_cli_with_ports`.
struct NoopLlvmDriver;

impl LlvmToolDriver for NoopLlvmDriver {
    /// Returns minimal valid assembly text.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `opt` - Unused optimization level.
    ///
    /// # Returns
    /// Non-empty `.s` string.
    ///
    /// # Errors
    /// Never fails.
    fn ir_to_assembly(&self, llvm_ir: &str, opt: OptLevel) -> RookResult<String> {
        let _ = (llvm_ir, opt);
        Ok("\t.text\n\tret\n".to_owned())
    }

    /// No-op object emitter.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `opt` - Unused optimization level.
    /// * `out_obj` - Unused `.o` output path.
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

    /// No-op executable linker.
    ///
    /// # Arguments
    /// * `obj_path` - Unused `.o` path.
    /// * `c_stub` - Unused C launcher source.
    /// * `opt` - Unused optimization level.
    /// * `out_bin` - Unused binary output path.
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

    /// No-op single-step IR + C stub executable linker.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `c_stub` - Unused C launcher source.
    /// * `opt` - Unused optimization level.
    /// * `out_bin` - Unused binary output path.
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

/// Fault-injectable in-memory [`BenchFsPort`] for fast, deterministic comparative harness tests.
#[derive(Default)]
struct FakeBenchFs {
    /// Stored virtual file contents indexed by path.
    files: RefCell<BTreeMap<PathBuf, Vec<u8>>>,
    /// Paths where `read_to_string` returns an `Io` error.
    fail_read_str: BTreeSet<PathBuf>,
    /// Paths where `read_bytes` returns an `Io` error.
    fail_read_bytes: BTreeSet<PathBuf>,
    /// Paths where `write_bytes` returns an `Io` error.
    fail_write_bytes: BTreeSet<PathBuf>,
    /// Paths where `create_dir_all` returns an `Io` error.
    fail_create_dir: BTreeSet<PathBuf>,
    /// When `true`, `list_r_files` fails with `RookError::Io`.
    fail_list_dir: bool,
}

impl FakeBenchFs {
    /// Inserts a UTF-8 file into `self.files`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    /// * `text` - UTF-8 text payload.
    fn put_str(&self, path: impl Into<PathBuf>, text: &str) {
        self.files
            .borrow_mut()
            .insert(path.into(), text.as_bytes().to_vec());
    }
}

impl BenchFsPort for FakeBenchFs {
    /// Reads UTF-8 text from `self.files` unless fault-injected.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// Stored UTF-8 file string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `path` is missing or listed in `self.fail_read_str`.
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

    /// Reads raw bytes from `self.files` unless fault-injected.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// Cloned byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `path` is missing or listed in `self.fail_read_bytes`.
    fn read_bytes(&self, path: &Path) -> RookResult<Vec<u8>> {
        if self.fail_read_bytes.contains(path) {
            return Err(RookError::io_with_path(
                path,
                io::Error::other("simulated read_bytes failure"),
            ));
        }
        self.files.borrow().get(path).cloned().ok_or_else(|| {
            RookError::io_with_path(path, io::Error::new(io::ErrorKind::NotFound, "missing"))
        })
    }

    /// Stores `bytes` at `path` unless fault-injected.
    ///
    /// # Arguments
    /// * `path` - Virtual destination path.
    /// * `bytes` - Raw bytes to store.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `path` is listed in `self.fail_write_bytes`.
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
    /// Returns [`RookError::Io`] if `dir` is listed in `self.fail_create_dir`.
    fn create_dir_all(&self, dir: &Path) -> RookResult<()> {
        if self.fail_create_dir.contains(dir) {
            return Err(RookError::io_with_path(
                dir,
                io::Error::other("simulated create_dir_all failure"),
            ));
        }
        Ok(())
    }

    /// Lists sorted files matching `ext` whose parent matches `dir`.
    ///
    /// # Arguments
    /// * `dir` - Virtual suite directory.
    /// * `ext` - File extension without leading dot.
    ///
    /// # Returns
    /// Sorted vector of matching file paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `self.fail_list_dir` is `true`.
    fn list_files_with_ext(&self, dir: &Path, ext: &str) -> RookResult<Vec<PathBuf>> {
        if self.fail_list_dir {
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
    /// * `dir` - Parent directory path.
    ///
    /// # Returns
    /// Sorted vector of immediate subdirectory paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `self.fail_list_dir` is `true`.
    fn list_subdirs(&self, dir: &Path) -> RookResult<Vec<PathBuf>> {
        if self.fail_list_dir {
            return Err(RookError::io_with_path(
                dir,
                io::Error::other("simulated list_subdirs failure"),
            ));
        }
        let mut set = BTreeSet::new();
        for key in self.files.borrow().keys() {
            if let Some(parent) = key.parent()
                && parent.parent() == Some(dir)
            {
                set.insert(parent.to_path_buf());
            }
        }
        Ok(set.into_iter().collect())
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

/// Fault-injection mode for [`ScriptedProcessRunner`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum RunnerFault {
    /// Succeed on all commands, materializing `.Rc`, native binaries, and `hyperfine` `JSON`.
    None,
    /// Fail to spawn on the first command (`RookError::Io`).
    SpawnIoError,
    /// Return non-zero exit on `getRversion()`.
    RVersionExitError,
    /// Return `"3.6.3"` on `getRversion()`.
    RVersionTooOld,
    /// Fail `compiler::cmpfile` with exit status `1`.
    CmpfileExitError,
    /// Succeed `cmpfile` without writing `.Rc` bytes.
    SkipWritingRc,
    /// Fail `compiler::loadcmp` with exit status `1`.
    LoadcmpExitError,
    /// Fail `rook build` with exit status `1`.
    RookBuildExitError,
    /// Succeed `rook build` without writing executable bytes.
    SkipWritingBin,
    /// Fail executing `rook_o2_bin` with exit status `2`.
    RookRunExitError,
    /// Emit mismatched `stdout` from `rook_o2_bin`.
    MismatchRookO2Stdout,
    /// Emit mismatched `stdout` from `rook_o3_bin` while `rook_o2_bin` matches GNU R.
    MismatchRookO3Stdout,
    /// Fail `hyperfine` with exit status `1`.
    HyperfineExitError,
    /// Succeed `hyperfine` without writing `--export-json`.
    SkipWritingHyperfineJson,
    /// Write malformed `hyperfine` `JSON`.
    WriteBadHyperfineJson,
}

/// Scripted [`BenchProcessPort`] driving deterministic multi-compiler `compare` scenarios.
struct ScriptedProcessRunner<'a> {
    /// Shared virtual filesystem mutated when `cmpfile`, `rook build`, or `hyperfine` run.
    fs: &'a FakeBenchFs,
    /// Selected fault mode.
    fault: RunnerFault,
}

impl BenchProcessPort for ScriptedProcessRunner<'_> {
    /// Simulates `Rscript`, `rook`, `rook_o2_bin`, `rook_o3_bin`, and `hyperfine` invocations.
    ///
    /// # Arguments
    /// * `spec` - Incoming [`BenchCommandSpec`].
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `self.fault == RunnerFault::SpawnIoError`.
    fn run_command(&self, spec: &BenchCommandSpec) -> RookResult<BenchCommandOutput> {
        if self.fault == RunnerFault::SpawnIoError {
            return Err(RookError::io_with_path(
                &spec.binary,
                io::Error::other("simulated spawn error"),
            ));
        }
        let bin_name = spec
            .binary
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let joined_args: String = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");

        if bin_name.starts_with("Rscript") {
            return Ok(self.handle_rscript(&spec.working_dir, &joined_args));
        }
        if bin_name == "rook" {
            return Ok(self.handle_rook_build(&spec.working_dir, &spec.args));
        }
        if bin_name.starts_with("rook_o2_bin") || bin_name.starts_with("rook_o3_bin") {
            return Ok(self.handle_rook_exe(bin_name));
        }
        Ok(self.handle_hyperfine(&spec.args))
    }
}

impl ScriptedProcessRunner<'_> {
    /// Simulates `Rscript --vanilla` version, `cmpfile`, and `loadcmp` invocations.
    ///
    /// # Arguments
    /// * `cwd` - Sandbox working directory.
    /// * `joined_args` - Space-joined CLI argument text.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    fn handle_rscript(&self, cwd: &Path, joined_args: &str) -> BenchCommandOutput {
        if joined_args.contains("getRversion") {
            if self.fault == RunnerFault::RVersionExitError {
                return BenchCommandOutput {
                    status: ProcessExitStatus::from_raw(1),
                    stdout: String::new(),
                    stderr: "Rscript failed".to_owned(),
                };
            }
            let ver = if self.fault == RunnerFault::RVersionTooOld {
                "3.6.3\n"
            } else {
                "4.6.2\r\n"
            };
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(0),
                stdout: ver.to_owned(),
                stderr: String::new(),
            };
        }
        if joined_args.contains("cmpfile") {
            if self.fault == RunnerFault::CmpfileExitError {
                return BenchCommandOutput {
                    status: ProcessExitStatus::from_raw(1),
                    stdout: String::new(),
                    stderr: "cmpfile failed".to_owned(),
                };
            }
            if self.fault != RunnerFault::SkipWritingRc {
                let stem = cwd
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("workload");
                self.fs
                    .put_str(cwd.join(format!("{stem}.Rc")), "RC_BYTECODE_PAYLOAD");
            }
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(0),
                stdout: String::new(),
                stderr: String::new(),
            };
        }
        if self.fault == RunnerFault::LoadcmpExitError {
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(1),
                stdout: String::new(),
                stderr: "loadcmp failed".to_owned(),
            };
        }
        BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: "[1] TRUE\r\n".to_owned(),
            stderr: String::new(),
        }
    }

    /// Simulates `rook build -O2|-O3 <file.R> -o <exe>`.
    ///
    /// # Arguments
    /// * `cwd` - Sandbox working directory.
    /// * `args` - Raw `OsString` arguments passed to `rook`.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    fn handle_rook_build(&self, cwd: &Path, args: &[OsString]) -> BenchCommandOutput {
        if self.fault == RunnerFault::RookBuildExitError {
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(1),
                stdout: String::new(),
                stderr: "rook build failed".to_owned(),
            };
        }
        if self.fault != RunnerFault::SkipWritingBin
            && let Some(exe_os) = args.get(4)
        {
            self.fs.put_str(cwd.join(exe_os), "NATIVE_MACHO_ELF_BIN");
        }
        BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    /// Simulates running a compiled `rook_o2_bin` or `rook_o3_bin` binary.
    ///
    /// # Arguments
    /// * `bin_name` - Executable filename.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    fn handle_rook_exe(&self, bin_name: &str) -> BenchCommandOutput {
        if self.fault == RunnerFault::RookRunExitError {
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(2),
                stdout: String::new(),
                stderr: "rook binary crashed".to_owned(),
            };
        }
        let stdout = if bin_name.starts_with("rook_o2_bin")
            && self.fault == RunnerFault::MismatchRookO2Stdout
        {
            "[1] O2_DIFF\n"
        } else if bin_name.starts_with("rook_o3_bin")
            && self.fault == RunnerFault::MismatchRookO3Stdout
        {
            "[1] O3_DIFF\n"
        } else {
            "[1] TRUE\n"
        };
        BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: stdout.to_owned(),
            stderr: String::new(),
        }
    }

    /// Simulates `hyperfine --warmup W --runs R --export-json <path> <cmd>`.
    ///
    /// # Arguments
    /// * `args` - Raw `OsString` arguments passed to `hyperfine`.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    fn handle_hyperfine(&self, args: &[OsString]) -> BenchCommandOutput {
        if self.fault == RunnerFault::HyperfineExitError {
            return BenchCommandOutput {
                status: ProcessExitStatus::from_raw(1),
                stdout: String::new(),
                stderr: "hyperfine failed".to_owned(),
            };
        }
        if self.fault != RunnerFault::SkipWritingHyperfineJson
            && let Some(json_os) = args.get(5)
        {
            let payload = if self.fault == RunnerFault::WriteBadHyperfineJson {
                "not valid json"
            } else {
                r#"{"results":[{"summary":{"time_wall_clock":{"median":0.012,"stddev":0.001},"memory_peak_resident":{"median":4194304}}}]}"#
            };
            self.fs.put_str(PathBuf::from(json_os), payload);
        }
        BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

/// Builds a pre-populated [`FakeBenchFs`] and baseline [`BenchmarkCliArgs`] for tests.
///
/// # Returns
/// Tuple `(FakeBenchFs, ToolDiscoveryEnv, BenchmarkCliArgs)`.
///
/// # Errors
/// Propagates [`MeasuredRuns::try_new`] errors (infallible for `5`).
fn make_standard_fixture() -> RookResult<(FakeBenchFs, ToolDiscoveryEnv, BenchmarkCliArgs)> {
    let fs = FakeBenchFs::default();
    fs.put_str("/tools/Rscript", "bin");
    fs.put_str("/tools/rook", "bin");
    fs.put_str("/tools/hyperfine", "bin");
    fs.put_str(
        "/ws/BENCHMARKS.md",
        format!(
            "# Title\nInline `{BENCHMARK_TABLE_START}` stays intact.\n\n{BENCHMARK_TABLE_START}\nold\n{BENCHMARK_TABLE_END}\n\n## Footer\n"
        )
        .as_str(),
    );
    fs.put_str(
        "/ws/benches/01_mandelbrot.R",
        "# RUN: %rook run %s\nprint(TRUE)\n# CHECK: [1] TRUE\n",
    );
    fs.put_str("/ws/benches/02_plain_no_check.R", "print(TRUE)\n");
    fs.put_str("/ws/benches/03_skipped.R", "print(TRUE)\n");

    let env = ToolDiscoveryEnv::new(vec![PathBuf::from("/tools")]);
    let args = BenchmarkCliArgs {
        suite_dir: PathBuf::from("/ws/benches"),
        markdown_out: PathBuf::from("/ws/BENCHMARKS.md"),
        work_dir: PathBuf::from("/ws/work"),
        warmup_runs: WarmupRuns::new(1),
        measured_runs: MeasuredRuns::try_new(3)?,
        suite_filter: None,
        rook_bin: None,
        rscript_bin: None,
        hyperfine_bin: None,
        o3_monotonicity: O3MonotonicityPolicy::Disabled,
        max_rss_mib: None,
        r_speedup_gate: GnuRRegressionPolicy::Disabled,
    };
    Ok((fs, env, args))
}

/// Verifies all strongly typed domain wrappers in `rook_bench::types`.
#[test]
fn domain_types_validate_invariants_and_formatting() -> RookResult<()> {
    let warm = WarmupRuns::new(4);
    ensure(warm.count() == 4 && warm.to_string() == "4", "warmup")?;

    ensure(MeasuredRuns::try_new(0).is_err(), "zero runs rejected")?;
    let runs = MeasuredRuns::try_new(7)?;
    ensure(runs.count() == 7 && runs.to_string() == "7", "measured")?;

    let d1 = DurationMicros::from_micros(100);
    let d2 = DurationMicros::from_micros(250);
    ensure(d1.saturating_add(d2).micros() == 350, "duration add")?;

    let b1 = ByteCount::from_bytes(1024);
    let b2 = ByteCount::from_bytes(2048);
    ensure(b1.saturating_add(b2).bytes() == 3072, "byte add")?;
    ensure(b1.max_bytes(b2) == b2 && b2.max_bytes(b1) == b2, "byte max")?;

    let ok_st = ProcessExitStatus::from_raw(0);
    let err_st = ProcessExitStatus::from_raw(9);
    ensure(ok_st.is_success() && ok_st.raw() == 0, "exit 0")?;
    ensure(!err_st.is_success() && err_st.raw() == 9, "exit 9")?;

    ensure(WorkloadStem::try_new("   ").is_err(), "empty stem rejected")?;
    let prefixed = WorkloadStem::try_new("bench_01_demo")?;
    let bare = WorkloadStem::from_r_path(Path::new("/benches/02_nbody.R"));
    let fallback = WorkloadStem::from_r_path(Path::new("/benches/   .R"));
    ensure(
        prefixed.as_str() == "bench_01_demo" && prefixed.display_label() == "01_demo",
        "strip bench_ prefix",
    )?;
    ensure(
        bare.display_label() == "02_nbody" && fallback.as_str() == "bench",
        "from_r_path",
    )?;

    ensure(
        RCompilerVersion::parse_official_r4("3.6.3", Path::new("Rscript")).is_err(),
        "reject R 3.x",
    )?;
    let r4 = RCompilerVersion::parse_official_r4(" 4.6.2 \n", Path::new("Rscript"))?;
    ensure(r4.as_str() == "4.6.2", "accept R 4.6.2")
}

/// Verifies `StdBenchFs`, `OsBenchProcessRunner`, and `ToolDiscoveryEnv` across success and error paths.
#[test]
fn host_fs_process_and_discovery_ports_cover_all_branches() -> RookResult<()> {
    let std_fs = StdBenchFs;
    let tmp = std::env::temp_dir().join(format!("rook_bench_ports_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    std_fs.create_dir_all(&tmp)?;

    let r_file = tmp.join("01_ok.R");
    let txt_file = tmp.join("readme.txt");
    std_fs.write_bytes(&r_file, b"print(1L)\n")?;
    std_fs.write_bytes(&txt_file, b"ignored\n")?;
    ensure(std_fs.is_file(&r_file) && !std_fs.is_file(&tmp), "is_file")?;
    ensure(
        std_fs.read_to_string(&r_file)? == "print(1L)\n",
        "read_to_string ok",
    )?;
    ensure(std_fs.read_bytes(&r_file)?.len() == 10, "read_bytes ok")?;
    let listed = std_fs.list_r_files(&tmp)?;
    ensure(listed == vec![r_file.clone()], "list_r_files filters .R")?;

    let missing = tmp.join("does_not_exist.R");
    ensure(std_fs.read_to_string(&missing).is_err(), "read_str err")?;
    ensure(std_fs.read_bytes(&missing).is_err(), "read_bytes err")?;
    ensure(std_fs.write_bytes(&tmp, b"x").is_err(), "write dir err")?;
    ensure(
        std_fs.create_dir_all(&r_file.join("sub")).is_err(),
        "create_dir under file err",
    )?;
    ensure(
        std_fs.list_r_files(&missing).is_err(),
        "list missing dir err",
    )?;

    // Test ToolDiscoveryEnv explicit hit/miss and PATH bare + `.exe` + miss.
    let fake_fs = FakeBenchFs::default();
    fake_fs.put_str("/bin_a/rook", "x");
    fake_fs.put_str("/bin_b/win_tool.exe", "x");
    let disc = ToolDiscoveryEnv::new(vec![PathBuf::from("/bin_a"), PathBuf::from("/bin_b")]);
    ensure(
        disc.resolve_binary("rook", Some(Path::new("/bin_a/rook")), &fake_fs)?
            == Path::new("/bin_a/rook"),
        "explicit hit",
    )?;
    ensure(
        disc.resolve_binary("rook", Some(Path::new("/missing/rook")), &fake_fs)
            .is_err(),
        "explicit miss",
    )?;
    ensure(
        disc.resolve_binary("rook", None, &fake_fs)? == Path::new("/bin_a/rook"),
        "PATH bare hit",
    )?;
    ensure(
        disc.resolve_binary("win_tool", None, &fake_fs)? == Path::new("/bin_b/win_tool.exe"),
        "PATH .exe hit",
    )?;
    ensure(
        disc.resolve_binary("absent_tool", None, &fake_fs).is_err(),
        "PATH miss",
    )?;
    let _ = ToolDiscoveryEnv::from_host_path();

    // Test OsBenchProcessRunner zero exit, non-zero exit, and spawn failure.
    let runner = OsBenchProcessRunner;
    let env = rook_bench::benchmark_subprocess_env(&tmp);
    let rustc_bin = std::env::var_os("RUSTC").map_or_else(|| PathBuf::from("rustc"), PathBuf::from);
    let ok_out = runner.run_command(&BenchCommandSpec {
        binary: rustc_bin,
        args: vec![OsString::from("--version")],
        working_dir: tmp.clone(),
        env: env.clone(),
    })?;
    ensure(
        ok_out.status.is_success() && ok_out.stdout.contains("rustc"),
        "rustc --version succeeded",
    )?;

    let fail_out = runner.run_command(&BenchCommandSpec {
        binary: PathBuf::from(env!("CARGO_BIN_EXE_rook-bench")),
        args: Vec::new(),
        working_dir: tmp.clone(),
        env: env.clone(),
    })?;
    ensure(!fail_out.status.is_success(), "no-arg binary non-zero")?;

    ensure(
        runner
            .run_command(&BenchCommandSpec {
                binary: PathBuf::from("/nonexistent_rook_bench_exe_99999"),
                args: Vec::new(),
                working_dir: tmp.clone(),
                env,
            })
            .is_err(),
        "missing binary Io error",
    )?;

    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

/// Verifies `parse_scaled_u64` and `parse_hyperfine_json` across v1/v2 schemas and all error branches.
#[test]
fn hyperfine_json_and_fixed_point_parsers_cover_all_branches() -> RookResult<()> {
    ensure(
        parse_scaled_u64("1.25", 6, "ctx")? == 1_250_000,
        "positive shift",
    )?;
    ensure(
        parse_scaled_u64("+0.0123456", 6, "ctx")? == 12_346,
        "plus prefix & 1-digit half-up rounding",
    )?;
    ensure(
        parse_scaled_u64("0.01234567", 6, "ctx")? == 12_346,
        "multi-digit downshift",
    )?;
    ensure(parse_scaled_u64(".5", 6, "ctx")? == 500_000, "leading dot")?;
    ensure(
        parse_scaled_u64("5.", 6, "ctx")? == 5_000_000,
        "trailing dot",
    )?;
    ensure(
        parse_scaled_u64("4.8e-5", 6, "ctx")? == 48,
        "negative scientific exponent",
    )?;
    ensure(
        parse_scaled_u64("2E2", 0, "ctx")? == 200,
        "uppercase positive scientific exponent",
    )?;

    for bad in ["", "-1.0", "1.5eXYZ", ".", "+.", "12a3"] {
        ensure(
            parse_scaled_u64(bad, 6, "ctx").is_err(),
            "malformed number rejected",
        )?;
    }

    let v2_full = r#"{"results":[{"summary":{"time_wall_clock":{"median":0.025,"stddev":0.002},"memory_peak_resident":{"median":2097152}}}]}"#;
    let s_v2 = parse_hyperfine_json("v2", v2_full)?;
    ensure(
        s_v2.median.micros() == 25_000
            && s_v2.stddev.micros() == 2_000
            && s_v2.peak_rss.bytes() == 2_097_152,
        "v2 full stats",
    )?;

    let v2_min = r#"{"results":[{"summary":{"time_wall_clock":{"median":0.01}}}]}"#;
    let s_v2_min = parse_hyperfine_json("v2m", v2_min)?;
    ensure(
        s_v2_min.median.micros() == 10_000
            && s_v2_min.stddev.micros() == 0
            && s_v2_min.peak_rss.bytes() == 0,
        "v2 optional fields default to 0",
    )?;

    let v1_full = r#"{"results":[{"median":0.015,"stddev":0.001,"memory_bytes":1048576}]}"#;
    let s_v1 = parse_hyperfine_json("v1", v1_full)?;
    ensure(
        s_v1.median.micros() == 15_000
            && s_v1.stddev.micros() == 1_000
            && s_v1.peak_rss.bytes() == 1_048_576,
        "v1 full stats",
    )?;

    let bad_payloads = [
        "not json",
        "{}",
        r#"{"results":[]}"#,
        r#"{"results":[{"summary":{}}]}"#,
        r#"{"results":[{"summary":{"time_wall_clock":{}}}]}"#,
        r#"{"results":[{"summary":{"time_wall_clock":{"median":0.01,"stddev":-1.0}}}]}"#,
        r#"{"results":[{"summary":{"time_wall_clock":{"median":0.01},"memory_peak_resident":{"median":-5}}}]}"#,
        r#"{"results":[{}]}"#,
        r#"{"results":[{"median":0.01,"stddev":-0.5}]}"#,
        r#"{"results":[{"median":0.01,"memory_bytes":-1}]}"#,
    ];
    for payload in bad_payloads {
        ensure(
            parse_hyperfine_json("bad", payload).is_err(),
            "bad hyperfine payload rejected",
        )?;
    }
    Ok(())
}

/// Verifies Markdown formatters, table rendering, and marker state-machine splicing.
#[test]
fn markdown_table_rendering_and_marker_splicing_cover_all_branches() -> RookResult<()> {
    ensure(
        format_duration_ms(DurationMicros::from_micros(12_346)) == "12.35 ms",
        "ms formatting",
    )?;
    ensure(
        format_speed_ratio(
            DurationMicros::from_micros(500),
            DurationMicros::from_micros(1_000),
        ) == "0.50x",
        "ratio 0.50x",
    )?;
    ensure(
        format_speed_ratio(
            DurationMicros::from_micros(100),
            DurationMicros::from_micros(0),
        ) == "100.00x",
        "zero baseline clamped",
    )?;
    ensure(
        SpeedupVerdict::between(
            DurationMicros::from_micros(500),
            DurationMicros::from_micros(1_250),
        ) == SpeedupVerdict::RookFaster { hundredths: 250 }
            && format_speedup_verdict(
                DurationMicros::from_micros(500),
                DurationMicros::from_micros(1_250),
            ) == "rook 2.50x faster"
            && format_speedup_verdict(
                DurationMicros::from_micros(999),
                DurationMicros::from_micros(1_000),
            ) == "1.00x (tie)"
            && format_speedup_verdict(
                DurationMicros::from_micros(3_120),
                DurationMicros::from_micros(1_000),
            ) == "R 3.12x faster"
            && format_speedup_verdict(
                DurationMicros::from_micros(1_000),
                DurationMicros::from_micros(1_000),
            ) == "1.00x (tie)",
        "SpeedupVerdict & format_speedup_verdict cover rook-faster, R-faster, and both tie branches",
    )?;
    ensure(
        format_mib(ByteCount::from_bytes(2_621_440)) == "2.5 MiB",
        "MiB formatting",
    )?;
    ensure(
        format_kib(ByteCount::from_bytes(43_008)) == "42 KiB",
        "KiB formatting",
    )?;

    let r_ver = RCompilerVersion::parse_official_r4("4.6.2", Path::new("Rscript"))?;
    let empty_tbl = render_benchmark_table(&[], &r_ver);
    ensure(
        empty_tbl.contains("TOTAL / MAX-RSS / AVG-SIZE"),
        "empty table renders footer",
    )?;

    let sample_stats = SampleStats {
        median: DurationMicros::from_micros(10_000),
        stddev: DurationMicros::from_micros(500),
        peak_rss: ByteCount::from_bytes(1_048_576),
    };
    let mode = CompilerModeMetrics {
        compile: sample_stats,
        execution: sample_stats,
        artifact_size: ByteCount::from_bytes(2048),
    };
    let row = BenchmarkWorkloadRow {
        stem: WorkloadStem::try_new("01_mandelbrot")?,
        official_r: mode,
        rook_o2: mode,
        rook_o3: mode,
    };
    let tbl = render_benchmark_table(&[row], &r_ver);
    ensure(
        tbl.contains("`01_mandelbrot`") && tbl.contains("(**1.00x (tie)**)"),
        "row rendered",
    )?;

    ensure(
        upsert_benchmark_table_in_markdown("# No markers\n", &tbl).is_err(),
        "missing start marker",
    )?;
    ensure(
        upsert_benchmark_table_in_markdown(
            &format!("# Header\n{BENCHMARK_TABLE_START}\nunclosed\n"),
            &tbl,
        )
        .is_err(),
        "missing end marker",
    )?;

    let doc = format!(
        "# Heading\nInline `{BENCHMARK_TABLE_START}` prose.\n{BENCHMARK_TABLE_START}\nold\n{BENCHMARK_TABLE_END}\nFooter line."
    );
    let updated = upsert_benchmark_table_in_markdown(&doc, &tbl)?;
    ensure(
        updated.contains("Inline `<!-- BENCHMARK_TABLE_START -->` prose.")
            && updated.contains("`01_mandelbrot`")
            && updated.contains("Footer line.")
            && !updated.contains("\nold\n"),
        "surgical table replacement",
    )
}

/// Verifies `parse_bench_cli` across `run-all`, `compare`, `benchmark`, and all flag error paths.
#[test]
fn cli_parser_covers_all_subcommands_flags_and_errors() -> RookResult<()> {
    let root = Path::new("/repo");
    let to_vec = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

    ensure(
        parse_bench_cli(&to_vec(&["rook-bench"]), root).is_err(),
        "missing subcommand",
    )?;
    ensure(
        parse_bench_cli(&to_vec(&["rook-bench", "bad"]), root).is_err(),
        "unknown subcommand",
    )?;
    ensure(
        parse_bench_cli(&to_vec(&["rook-bench", "run-all", "a", "b"]), root).is_err(),
        "too many run-all args",
    )?;
    ensure(
        parse_bench_cli(&to_vec(&["rook-bench", "run-all"]), root)?
            == BenchSubcommand::RunAll {
                workspace_root: PathBuf::from("/repo"),
            },
        "run-all default root",
    )?;
    ensure(
        parse_bench_cli(&to_vec(&["rook-bench", "run-all", "/other"]), root)?
            == BenchSubcommand::RunAll {
                workspace_root: PathBuf::from("/other"),
            },
        "run-all explicit root",
    )?;

    let alias_cmd = parse_bench_cli(&to_vec(&["rook-bench", "benchmark"]), root)?;
    ensure(
        matches!(alias_cmd, BenchSubcommand::Compare(_)),
        "benchmark alias",
    )?;

    let full_args = to_vec(&[
        "rook-bench",
        "compare",
        "--suite-dir",
        "/s",
        "--markdown-out",
        "/m.md",
        "--work-dir",
        "/w",
        "--warmup",
        "4",
        "--runs",
        "9",
        "--filter",
        "01_",
        "--rook-bin",
        "/bin/rook",
        "--rscript-bin",
        "/bin/Rscript",
        "--hyperfine-bin",
        "/bin/hyperfine",
        "--enforce-o3-monotonicity",
        "--max-rss-mib",
        "32",
        "--require-faster-than-r",
    ]);
    let parsed = parse_bench_cli(&full_args, root)?;
    ensure(
        parsed
            == BenchSubcommand::Compare(BenchmarkCliArgs {
                suite_dir: PathBuf::from("/s"),
                markdown_out: PathBuf::from("/m.md"),
                work_dir: PathBuf::from("/w"),
                warmup_runs: WarmupRuns::new(4),
                measured_runs: MeasuredRuns::try_new(9)?,
                suite_filter: Some("01_".to_owned()),
                rook_bin: Some(PathBuf::from("/bin/rook")),
                rscript_bin: Some(PathBuf::from("/bin/Rscript")),
                hyperfine_bin: Some(PathBuf::from("/bin/hyperfine")),
                o3_monotonicity: O3MonotonicityPolicy::Enforce { tolerance_pct: 15 },
                max_rss_mib: NonZeroU32::new(32),
                r_speedup_gate: GnuRRegressionPolicy::RequireFasterThanGnuR,
            }),
        "all compare flags parsed",
    )?;

    let bad_cli_cases: &[&[&str]] = &[
        &["rook-bench", "compare", "--unknown", "1"],
        &["rook-bench", "compare", "--warmup"],
        &["rook-bench", "compare", "--warmup", "abc"],
        &["rook-bench", "compare", "--runs", "xyz"],
        &["rook-bench", "compare", "--runs", "0"],
        &["rook-bench", "compare", "--max-rss-mib", "0"],
        &["rook-bench", "compare", "--max-rss-mib", "bad"],
    ];
    for case in bad_cli_cases {
        ensure(
            parse_bench_cli(&to_vec(case), root).is_err(),
            "invalid compare CLI rejected",
        )?;
    }
    Ok(())
}

/// Verifies end-to-end `compare` orchestration, filtering, and CLI dispatch via hexagonal fakes.
#[test]
fn comparative_engine_executes_suite_and_updates_markdown() -> RookResult<()> {
    let (fs, env, mut args) = make_standard_fixture()?;
    let runner = ScriptedProcessRunner {
        fs: &fs,
        fault: RunnerFault::None,
    };

    // Unfiltered run covering both `# CHECK:` and check-free `.R` workloads!
    let summary = run_comparative_benchmarks(&args, &env, &fs, &runner)?;
    ensure(
        summary.contains("3 workloads vs GNU R 4.6.2"),
        "all 3 workloads measured",
    )?;
    let md_after = fs.read_to_string(&args.markdown_out)?;
    ensure(
        md_after.contains("`01_mandelbrot`") && md_after.contains("`02_plain_no_check`"),
        "BENCHMARKS.md updated",
    )?;

    // Filtered run via `run_bench_cli_with_ports` matching 1 workload and skipping 2!
    let cli_args = vec![
        "rook-bench".to_owned(),
        "compare".to_owned(),
        "--suite-dir".to_owned(),
        "/ws/benches".to_owned(),
        "--markdown-out".to_owned(),
        "/ws/BENCHMARKS.md".to_owned(),
        "--work-dir".to_owned(),
        "/ws/work".to_owned(),
        "--filter".to_owned(),
        "01_mandelbrot".to_owned(),
    ];
    let cli_out = run_bench_cli_with_ports(
        &cli_args,
        Path::new("/ws"),
        &NoopLlvmDriver,
        &env,
        &fs,
        &runner,
    )?;
    ensure(
        cli_out.contains("1 workloads vs GNU R 4.6.2"),
        "filtered CLI compare ok",
    )?;

    // Filter matching zero files returns BenchmarkCliUsage.
    args.suite_filter = Some("nonexistent_filter_xyz".to_owned());
    ensure(
        run_comparative_benchmarks(&args, &env, &fs, &runner).is_err(),
        "zero matching workloads fails",
    )?;
    ensure(
        run_bench_cli_with_ports(
            &["rook-bench".to_owned()],
            Path::new("/ws"),
            &NoopLlvmDriver,
            &env,
            &fs,
            &runner,
        )
        .is_err(),
        "invalid CLI fails in run_bench_cli_with_ports",
    )
}

/// Verifies `verify_row_thresholds` across `--max-rss-mib`, `--enforce-o3-monotonicity`, and `--require-faster-than-r`.
#[test]
fn verify_row_thresholds_enforces_rss_monotonicity_and_r_speedup() -> RookResult<()> {
    let (fs, env, args) = make_standard_fixture()?;
    let runner = ScriptedProcessRunner {
        fs: &fs,
        fault: RunnerFault::None,
    };
    let sample_row = BenchmarkWorkloadRow {
        stem: WorkloadStem::try_new("14_recursive_closures_fib28")?,
        official_r: CompilerModeMetrics {
            compile: SampleStats {
                median: DurationMicros::from_micros(200_000),
                stddev: DurationMicros::from_micros(1_000),
                peak_rss: ByteCount::from_bytes(80 * 1_048_576),
            },
            execution: SampleStats {
                median: DurationMicros::from_micros(350_000),
                stddev: DurationMicros::from_micros(2_000),
                peak_rss: ByteCount::from_bytes(80 * 1_048_576),
            },
            artifact_size: ByteCount::from_bytes(10_000),
        },
        rook_o2: CompilerModeMetrics {
            compile: SampleStats {
                median: DurationMicros::from_micros(70_000),
                stddev: DurationMicros::from_micros(1_000),
                peak_rss: ByteCount::from_bytes(10 * 1_048_576),
            },
            execution: SampleStats {
                median: DurationMicros::from_micros(20_000),
                stddev: DurationMicros::from_micros(500),
                peak_rss: ByteCount::from_bytes(10 * 1_048_576),
            },
            artifact_size: ByteCount::from_bytes(30_000),
        },
        rook_o3: CompilerModeMetrics {
            compile: SampleStats {
                median: DurationMicros::from_micros(70_000),
                stddev: DurationMicros::from_micros(1_000),
                peak_rss: ByteCount::from_bytes(10 * 1_048_576),
            },
            execution: SampleStats {
                median: DurationMicros::from_micros(19_000),
                stddev: DurationMicros::from_micros(500),
                peak_rss: ByteCount::from_bytes(10 * 1_048_576),
            },
            artifact_size: ByteCount::from_bytes(30_000),
        },
    };
    let mut strict_args = args;
    strict_args.o3_monotonicity = O3MonotonicityPolicy::Enforce { tolerance_pct: 15 };
    strict_args.max_rss_mib = NonZeroU32::new(32);
    strict_args.r_speedup_gate = GnuRRegressionPolicy::RequireFasterThanGnuR;
    verify_row_thresholds(&sample_row, &strict_args)?;
    let _ = run_comparative_benchmarks(
        &BenchmarkCliArgs {
            suite_filter: Some("01_".to_owned()),
            ..strict_args.clone()
        },
        &env,
        &fs,
        &runner,
    )?;
    ensure(
        run_comparative_benchmarks(
            &BenchmarkCliArgs {
                suite_filter: Some("01_".to_owned()),
                max_rss_mib: NonZeroU32::new(1),
                ..strict_args.clone()
            },
            &env,
            &fs,
            &runner,
        )
        .is_err(),
        "run_comparative_benchmarks propagates verify_row_thresholds failure",
    )?;

    let mut rss_fail_row = sample_row.clone();
    rss_fail_row.rook_o3.execution.peak_rss = ByteCount::from_bytes(64 * 1_048_576);
    ensure(
        verify_row_thresholds(&rss_fail_row, &strict_args).is_err(),
        "RSS > 32 MiB fails",
    )?;
    let mut mono_fail_row = sample_row.clone();
    mono_fail_row.rook_o3.execution.median = DurationMicros::from_micros(50_000);
    ensure(
        verify_row_thresholds(&mono_fail_row, &strict_args).is_err(),
        "O3 >> O2 fails monotonicity",
    )?;
    let mut r_reg_row = sample_row;
    r_reg_row.rook_o2.execution.median = DurationMicros::from_micros(400_000);
    r_reg_row.rook_o3.execution.median = DurationMicros::from_micros(400_000);
    ensure(
        verify_row_thresholds(&r_reg_row, &strict_args).is_err(),
        "rook slower than R fails speedup gate",
    )
}

/// Covers subprocess, parity-mismatch, upfront Markdown, and binary-discovery error branches.
#[test]
fn comparative_engine_propagates_runner_and_discovery_faults() -> RookResult<()> {
    let faults = [
        RunnerFault::SpawnIoError,
        RunnerFault::RVersionExitError,
        RunnerFault::RVersionTooOld,
        RunnerFault::CmpfileExitError,
        RunnerFault::SkipWritingRc,
        RunnerFault::LoadcmpExitError,
        RunnerFault::RookBuildExitError,
        RunnerFault::SkipWritingBin,
        RunnerFault::RookRunExitError,
        RunnerFault::MismatchRookO2Stdout,
        RunnerFault::MismatchRookO3Stdout,
        RunnerFault::HyperfineExitError,
        RunnerFault::SkipWritingHyperfineJson,
        RunnerFault::WriteBadHyperfineJson,
    ];
    for fault in faults {
        let (fs, env, args) = make_standard_fixture()?;
        let runner = ScriptedProcessRunner { fs: &fs, fault };
        ensure(
            run_comparative_benchmarks(&args, &env, &fs, &runner).is_err(),
            "runner fault must propagate Err",
        )?;
    }

    let (mut fs_md_err, env, args) = make_standard_fixture()?;
    fs_md_err
        .fail_read_str
        .insert(PathBuf::from("/ws/BENCHMARKS.md"));
    let ok_runner = ScriptedProcessRunner {
        fs: &fs_md_err,
        fault: RunnerFault::None,
    };
    ensure(
        run_comparative_benchmarks(&args, &env, &fs_md_err, &ok_runner).is_err(),
        "markdown read err",
    )?;

    let (fs_bad_marker, env, args) = make_standard_fixture()?;
    fs_bad_marker.put_str("/ws/BENCHMARKS.md", "# missing markers\n");
    let runner_marker = ScriptedProcessRunner {
        fs: &fs_bad_marker,
        fault: RunnerFault::None,
    };
    ensure(
        run_comparative_benchmarks(&args, &env, &fs_bad_marker, &runner_marker).is_err(),
        "bad marker err",
    )?;

    let (mut fs_wk_err, env, args) = make_standard_fixture()?;
    fs_wk_err.fail_create_dir.insert(PathBuf::from("/ws/work"));
    let runner_workdir = ScriptedProcessRunner {
        fs: &fs_wk_err,
        fault: RunnerFault::None,
    };
    ensure(
        run_comparative_benchmarks(&args, &env, &fs_wk_err, &runner_workdir).is_err(),
        "work_dir create err",
    )?;

    for missing_tool in ["/tools/Rscript", "/tools/rook", "/tools/hyperfine"] {
        let (fs_tool, env, args) = make_standard_fixture()?;
        fs_tool.files.borrow_mut().remove(Path::new(missing_tool));
        let runner_tool = ScriptedProcessRunner {
            fs: &fs_tool,
            fault: RunnerFault::None,
        };
        ensure(
            run_comparative_benchmarks(&args, &env, &fs_tool, &runner_tool).is_err(),
            "missing tool err",
        )?;
    }
    Ok(())
}

/// Covers suite directory, sandbox staging, `rook-lit` `FileCheck`, and final Markdown write errors.
#[test]
fn comparative_engine_propagates_fs_and_filecheck_faults() -> RookResult<()> {
    let (mut fs_directory_err, env, args) = make_standard_fixture()?;
    fs_directory_err.fail_list_dir = true;
    let runner_dir = ScriptedProcessRunner {
        fs: &fs_directory_err,
        fault: RunnerFault::None,
    };
    ensure(
        collect_filtered_workloads(&args.suite_dir, None, &fs_directory_err).is_err()
            && run_comparative_benchmarks(&args, &env, &fs_directory_err, &runner_dir).is_err(),
        "list_r_files err",
    )?;

    let (mut fs_sandbox_err, env, args) = make_standard_fixture()?;
    fs_sandbox_err
        .fail_create_dir
        .insert(PathBuf::from("/ws/work/01_mandelbrot"));
    let runner_sandbox = ScriptedProcessRunner {
        fs: &fs_sandbox_err,
        fault: RunnerFault::None,
    };
    ensure(
        run_comparative_benchmarks(&args, &env, &fs_sandbox_err, &runner_sandbox).is_err(),
        "sandbox create_dir_all err",
    )?;

    let (mut fs_source_err, env, args) = make_standard_fixture()?;
    fs_source_err
        .fail_read_str
        .insert(PathBuf::from("/ws/benches/01_mandelbrot.R"));
    let runner_source = ScriptedProcessRunner {
        fs: &fs_source_err,
        fault: RunnerFault::None,
    };
    ensure(
        run_comparative_benchmarks(&args, &env, &fs_source_err, &runner_source).is_err(),
        "workload read_to_string err",
    )?;

    let (mut fs_stage_err, env, args) = make_standard_fixture()?;
    fs_stage_err
        .fail_write_bytes
        .insert(PathBuf::from("/ws/work/01_mandelbrot/01_mandelbrot.R"));
    let runner_stage = ScriptedProcessRunner {
        fs: &fs_stage_err,
        fault: RunnerFault::None,
    };
    ensure(
        run_comparative_benchmarks(&args, &env, &fs_stage_err, &runner_stage).is_err(),
        "staged .R write_bytes err",
    )?;

    for bad_r_src in [
        "# RUN:   \n",
        "# RUN: %rook run %s\nprint(TRUE)\n# CHECK: [1] 999\n",
    ] {
        let (fs_filecheck, env, args) = make_standard_fixture()?;
        fs_filecheck.put_str("/ws/benches/01_mandelbrot.R", bad_r_src);
        let runner_fc = ScriptedProcessRunner {
            fs: &fs_filecheck,
            fault: RunnerFault::None,
        };
        ensure(
            run_comparative_benchmarks(&args, &env, &fs_filecheck, &runner_fc).is_err(),
            "lit / FileCheck error in workload",
        )?;
    }

    let (mut fs_final_err, env, args) = make_standard_fixture()?;
    fs_final_err
        .fail_write_bytes
        .insert(PathBuf::from("/ws/BENCHMARKS.md"));
    let runner_final = ScriptedProcessRunner {
        fs: &fs_final_err,
        fault: RunnerFault::None,
    };
    ensure(
        probe_official_r_version(
            Path::new("/tools/Rscript"),
            Path::new("/ws/work"),
            &runner_final,
        )
        .is_ok()
            && run_comparative_benchmarks(&args, &env, &fs_final_err, &runner_final).is_err(),
        "final markdown write_bytes err",
    )
}
