// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hybrid per-target release benchmark runner and `JSON` codec (`rook-bench::release`).
//!
//! Benchmarks all clean-room `.R` suites across in-process `RSession`, `rook build -O2`,
//! `rook build -O3`, and (when native `4.x` `Rscript` matches the target architecture) official
//! GNU R `compiler::cmpfile` + `compiler::loadcmp`, emitting lossless microsecond/byte `JSON`.

use crate::compare::benchmark_subprocess_env;
use crate::ports::{
    BenchClockPort, BenchCommandSpec, BenchFsPort, BenchProcessPort, ToolDiscoveryEnv,
};
use crate::release_markdown::render_single_target_release_markdown;
use crate::types::{
    ByteCount, DurationMicros, EvalSessionMetrics, MeasuredRuns, NativeModeMetrics,
    OptimizationAuditReport, RBaselinePolicy, RCompilerVersion, ReleasePlatform, ReleaseRunArgs,
    ReleaseTargetBenchmarkReport, ReleaseWorkloadMetrics, TimingStats, WarmupRuns, WorkloadStem,
};
use crate::verify_o3_optimizations;
use rook_codegen::LlvmToolDriver;
use rook_core::FileId;
use rook_error::{RookError, RookResult};
use rook_eval::RSession;
use rook_lit::{parse_lit_directives, verify_filecheck};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Schema version integer embedded in `rook-bench release-run` `JSON` reports.
pub const RELEASE_BENCH_JSON_SCHEMA_VERSION: u64 = 1;

/// Bundles hexagonal I/O, subprocess, tool-discovery, and monotonic clock ports for per-workload benchmarking.
struct ReleasePorts<'a> {
    /// PATH tool discovery environment.
    disc_env: &'a ToolDiscoveryEnv,
    /// Filesystem abstraction.
    fs: &'a dyn BenchFsPort,
    /// Subprocess execution abstraction.
    runner: &'a dyn BenchProcessPort,
    /// Monotonic microsecond clock abstraction.
    clock: &'a dyn BenchClockPort,
}

/// Computes exact integer median and nearest-integer sample standard deviation over `samples`.
///
/// Uses 128-bit integer arithmetic and `u128::isqrt()` to uphold `as_conversions = "deny"` and
/// `arithmetic_side_effects = "deny"` with zero IEEE-754 precision drift.
///
/// # Arguments
/// * `samples` - Slice of measured [`DurationMicros`] observations.
///
/// # Returns
/// Computed [`TimingStats`] (`0` median/stddev when `samples` is empty; `0` stddev when `len == 1`).
#[must_use]
pub fn compute_timing_stats(samples: &[DurationMicros]) -> TimingStats {
    if samples.is_empty() {
        return TimingStats {
            median: DurationMicros::from_micros(0),
            stddev: DurationMicros::from_micros(0),
        };
    }

    let mut sorted: Vec<u64> = samples.iter().map(|item| item.micros()).collect();
    sorted.sort_unstable();

    let len = sorted.len();
    let mid = len.checked_div(2).unwrap_or(0);
    let median_us = if len.checked_rem(2) == Some(1) {
        sorted.get(mid).copied().unwrap_or(0)
    } else {
        let lo = sorted.get(mid.saturating_sub(1)).copied().unwrap_or(0);
        let hi = sorted.get(mid).copied().unwrap_or(0);
        let avg = u128::from(lo)
            .saturating_add(u128::from(hi))
            .saturating_add(1)
            .checked_div(2)
            .unwrap_or(0);
        u64::try_from(avg).unwrap_or(u64::MAX)
    };

    if len <= 1 {
        return TimingStats {
            median: DurationMicros::from_micros(median_us),
            stddev: DurationMicros::from_micros(0),
        };
    }

    let n_u128 = u128::try_from(len).unwrap_or(1);
    let sum: u128 = sorted
        .iter()
        .fold(0_u128, |acc, &val| acc.saturating_add(u128::from(val)));
    let sq_diff_sum: u128 = sorted.iter().fold(0_u128, |acc, &val| {
        let scaled_x = n_u128.saturating_mul(u128::from(val));
        let diff = scaled_x.abs_diff(sum);
        acc.saturating_add(diff.saturating_mul(diff))
    });
    let denom = n_u128
        .saturating_mul(n_u128)
        .saturating_mul(n_u128.saturating_sub(1));
    let scaled_var = sq_diff_sum
        .saturating_mul(100)
        .checked_div(denom)
        .unwrap_or(0);
    let root_tenths = scaled_var.isqrt();
    let stddev_u128 = root_tenths.saturating_add(5).checked_div(10).unwrap_or(0);
    let stddev_us = u64::try_from(stddev_u128).unwrap_or(u64::MAX);

    TimingStats {
        median: DurationMicros::from_micros(median_us),
        stddev: DurationMicros::from_micros(stddev_us),
    }
}

/// Probes `rscript_bin` for official GNU R `4.x` and native `platform` architecture parity.
///
/// Rejects emulated `x86_64` GNU R installations on `ARM64` hosts so native `ARM64` benchmark
/// reports are never contaminated by emulator overhead.
///
/// # Arguments
/// * `rscript_bin` - Candidate `Rscript` / `Rscript.exe` path.
/// * `platform` - Target [`ReleasePlatform`] whose native CPU architecture must match.
/// * `work_dir` - Working directory for the `Rscript` version/architecture probe.
/// * `runner` - [`BenchProcessPort`] subprocess runner.
///
/// # Returns
/// Verified [`RCompilerVersion`] when `Rscript` is official GNU R `4.x` on matching native silicon.
///
/// # Errors
/// Returns [`RookError::Io`], [`RookError::BenchmarkProcessFailed`], or
/// [`RookError::BenchmarkParityMismatch`] if `Rscript` fails, is not `4.x`, or targets another arch.
pub fn probe_native_r4_arch(
    rscript_bin: &Path,
    platform: ReleasePlatform,
    work_dir: &Path,
    runner: &dyn BenchProcessPort,
) -> RookResult<RCompilerVersion> {
    let spec = BenchCommandSpec {
        binary: rscript_bin.to_path_buf(),
        args: vec![
            OsString::from("--vanilla"),
            OsString::from("-e"),
            OsString::from("cat(as.character(getRversion()), R.version$arch, sep = '|')"),
        ],
        working_dir: work_dir.to_path_buf(),
        env: benchmark_subprocess_env(work_dir),
    };
    let out = runner.run_command(&spec)?;
    if !out.status.is_success() {
        return Err(RookError::BenchmarkProcessFailed {
            binary: spec.binary,
            exit_code: out.status.raw(),
            stderr: out.stderr.trim().to_owned(),
        });
    }
    let trimmed = out.stdout.trim();
    let (ver_raw, arch_raw) =
        trimmed
            .split_once('|')
            .ok_or_else(|| RookError::BenchmarkParityMismatch {
                workload_path: rscript_bin.to_path_buf(),
                details: format!("unexpected Rscript version|arch probe output '{trimmed}'"),
            })?;
    let ver = RCompilerVersion::parse_official_r4(ver_raw, rscript_bin)?;
    let actual_arch = arch_raw.trim();
    let expected_arch = platform.expected_r_arch();
    if actual_arch != expected_arch {
        return Err(RookError::BenchmarkParityMismatch {
            workload_path: rscript_bin.to_path_buf(),
            details: format!(
                "GNU R architecture '{actual_arch}' does not match native target architecture '{expected_arch}'"
            ),
        });
    }
    Ok(ver)
}

/// Resolves an optional native official GNU R `4.x` baseline according to `policy`.
///
/// # Arguments
/// * `platform` - Target [`ReleasePlatform`] being benchmarked.
/// * `policy` - [`RBaselinePolicy`] (`AutoDetect`, `ExplicitBinary`, or `Disabled`).
/// * `work_dir` - Working directory used during `Rscript` probing.
/// * `env` - [`ToolDiscoveryEnv`] supplying `PATH` search directories.
/// * `fs` - [`BenchFsPort`] filesystem verifier.
/// * `runner` - [`BenchProcessPort`] subprocess runner.
///
/// # Returns
/// `Ok(Some((rscript_path, r_version)))` when native GNU R `4.x` is active, or `Ok(None)` when
/// skipped via `Disabled` or unavailable under `AutoDetect`.
///
/// # Errors
/// Propagates errors when `policy` is [`RBaselinePolicy::ExplicitBinary`] and resolution or native
/// `4.x` verification fails.
pub fn resolve_native_r_baseline(
    platform: ReleasePlatform,
    policy: &RBaselinePolicy,
    work_dir: &Path,
    env: &ToolDiscoveryEnv,
    fs: &dyn BenchFsPort,
    runner: &dyn BenchProcessPort,
) -> RookResult<Option<(PathBuf, RCompilerVersion)>> {
    match policy {
        RBaselinePolicy::Disabled => Ok(None),
        RBaselinePolicy::ExplicitBinary(explicit_path) => {
            let resolved = env.resolve_binary("Rscript", Some(explicit_path), fs)?;
            let ver = probe_native_r4_arch(&resolved, platform, work_dir, runner)?;
            Ok(Some((resolved, ver)))
        }
        RBaselinePolicy::AutoDetect => {
            let Ok(resolved) = env.resolve_binary("Rscript", None, fs) else {
                return Ok(None);
            };
            let Ok(ver) = probe_native_r4_arch(&resolved, platform, work_dir, runner) else {
                return Ok(None);
            };
            Ok(Some((resolved, ver)))
        }
    }
}

/// Discovers and deterministically sorts `.R` benchmark scripts across multiple `suite_dirs`.
///
/// # Arguments
/// * `suite_dirs` - Ordered slice of benchmark directories (e.g. `benches/` and `benches/sustained/`).
/// * `filter` - Optional substring filter matched against filename stems.
/// * `fs` - [`BenchFsPort`] filesystem reader.
///
/// # Returns
/// Non-empty vector of `(path, stem)` pairs sorted by canonical stem.
///
/// # Errors
/// Returns [`RookError::Io`] on directory listing failure or [`RookError::BenchmarkCliUsage`]
/// when zero `.R` workloads match across `suite_dirs`.
pub fn collect_multi_suite_workloads(
    suite_dirs: &[PathBuf],
    filter: Option<&str>,
    fs: &dyn BenchFsPort,
) -> RookResult<Vec<(PathBuf, WorkloadStem)>> {
    let mut selected = Vec::new();
    for dir in suite_dirs {
        let r_files = fs.list_r_files(dir)?;
        for path in r_files {
            let stem = WorkloadStem::from_r_path(&path);
            if let Some(needle) = filter
                && !stem.as_str().contains(needle)
            {
                continue;
            }
            selected.push((path, stem));
        }
    }
    selected.sort_by(|left, right| left.1.as_str().cmp(right.1.as_str()));
    if selected.is_empty() {
        return Err(RookError::BenchmarkCliUsage {
            message: "no matching .R benchmark workloads found in configured suite directories"
                .to_owned(),
        });
    }
    Ok(selected)
}

/// Benchmarks in-process [`RSession`] evaluation of `r_src` and verifies `rook-lit` `# CHECK:` rules.
///
/// # Arguments
/// * `r_path` - Originating `.R` file path for diagnostic provenance.
/// * `r_src` - UTF-8 source contents of `r_path`.
/// * `warmup` - [`WarmupRuns`] executed prior to timing.
/// * `measured` - [`MeasuredRuns`] timed iterations (`>= 1`).
/// * `clock` - [`BenchClockPort`] monotonic microsecond timer.
///
/// # Returns
/// Pair `(lf_normalized_stdout, eval_session_metrics)`.
///
/// # Errors
/// Propagates `RSession` evaluation, `rook-lit` directive, or `FileCheck` errors.
fn measure_eval_session(
    r_path: &Path,
    r_src: &str,
    warmup: WarmupRuns,
    measured: MeasuredRuns,
    clock: &dyn BenchClockPort,
) -> RookResult<(String, EvalSessionMetrics)> {
    for _ in 0..warmup.count() {
        let mut warm_session = RSession::default();
        let _ = warm_session.eval_source(FileId::MIN, r_src)?;
    }

    let mut samples = Vec::with_capacity(usize::try_from(measured.count()).unwrap_or(1));
    let mut last_stdout = String::new();
    let mut cow_copies: u64 = 0;

    for _ in 0..measured.count() {
        let mut session = RSession::default();
        let t0 = clock.elapsed_micros();
        let _ = session.eval_source(FileId::MIN, r_src)?;
        let t1 = clock.elapsed_micros();
        samples.push(DurationMicros::from_micros(
            t1.micros().saturating_sub(t0.micros()),
        ));
        last_stdout = session.take_stdout().replace("\r\n", "\n");
        cow_copies = session.vm.cow_copies;
    }

    if r_src.contains("# RUN:") {
        let spec = parse_lit_directives(r_path, r_src)?;
        verify_filecheck(r_path, &spec.checks, &last_stdout)?;
    }

    Ok((
        last_stdout,
        EvalSessionMetrics {
            timing: compute_timing_stats(&samples),
            cow_copies,
        },
    ))
}

/// Executes `spec` across `warmup` and `measured` iterations, returning `stdout` and [`TimingStats`].
///
/// # Arguments
/// * `spec` - Subprocess invocation specification.
/// * `warmup` - [`WarmupRuns`] untimed warmup iterations.
/// * `measured` - [`MeasuredRuns`] timed sample iterations (`>= 1`).
/// * `runner` - [`BenchProcessPort`] subprocess runner.
/// * `clock` - [`BenchClockPort`] monotonic microsecond timer.
///
/// # Returns
/// Pair `(lf_normalized_stdout, timing_stats)`.
///
/// # Errors
/// Returns [`RookError::Io`] on spawn failure or [`RookError::BenchmarkProcessFailed`] on non-zero exit.
fn measure_command_series(
    spec: &BenchCommandSpec,
    warmup: WarmupRuns,
    measured: MeasuredRuns,
    runner: &dyn BenchProcessPort,
    clock: &dyn BenchClockPort,
) -> RookResult<(String, TimingStats)> {
    for _ in 0..warmup.count() {
        let warm_out = runner.run_command(spec)?;
        if !warm_out.status.is_success() {
            return Err(RookError::BenchmarkProcessFailed {
                binary: spec.binary.clone(),
                exit_code: warm_out.status.raw(),
                stderr: warm_out.stderr.trim().to_owned(),
            });
        }
    }

    let mut samples = Vec::with_capacity(usize::try_from(measured.count()).unwrap_or(1));
    let mut last_stdout = String::new();
    for _ in 0..measured.count() {
        let t0 = clock.elapsed_micros();
        let out = runner.run_command(spec)?;
        let t1 = clock.elapsed_micros();
        if !out.status.is_success() {
            return Err(RookError::BenchmarkProcessFailed {
                binary: spec.binary.clone(),
                exit_code: out.status.raw(),
                stderr: out.stderr.trim().to_owned(),
            });
        }
        samples.push(DurationMicros::from_micros(
            t1.micros().saturating_sub(t0.micros()),
        ));
        last_stdout = out.stdout.replace("\r\n", "\n");
    }

    Ok((last_stdout, compute_timing_stats(&samples)))
}

/// Embedded Node/V8 ESM harness script staged by `measure_rook_mode` on `wasm32-unknown-unknown`.
const V8_BENCH_HARNESS_MJS: &[u8] = br#"import fs from "node:fs";
import { pathToFileURL } from "node:url";
const [mode, sdkPath, wasmPath, a1, a2, a3] = process.argv.slice(2);
const { RookWasm } = await import(pathToFileURL(sdkPath).href);
const rw = await RookWasm.instantiate(new Uint8Array(fs.readFileSync(wasmPath)));
if (mode === "compile") {
  fs.writeFileSync(a3, rw.compileBundle(fs.readFileSync(a2, "utf8"), Number(a1)));
} else {
  const s = rw.createSession();
  const r = s.evalBundle(new Uint8Array(fs.readFileSync(a1)));
  process.stdout.write(r.stdout);
  s.dispose();
}
"#;

/// Builds `(compile_spec, run_spec)` for `args.platform` (native `AOT`, `Wasmtime`, or `Node`/`V8`).
///
/// # Arguments
/// * `opt_flag` - Optimization flag (`"-O2"` or `"-O3"`).
/// * `staged_r_name` - Staged `.R` filename inside `sandbox`.
/// * `exe_name` - Output executable or bundle filename inside `sandbox`.
/// * `sandbox` - Per-workload scratch directory.
/// * `args` - [`ReleaseRunArgs`].
/// * `ports` - Borrowed [`ReleasePorts`].
///
/// # Returns
/// Pair `(compile_command_spec, run_command_spec)`.
///
/// # Errors
/// Returns [`RookError`] if `wasmtime` or `node` cannot be resolved or harness staging fails.
fn build_platform_mode_specs(
    opt_flag: &str,
    staged_r_name: &str,
    exe_name: &str,
    sandbox: &Path,
    args: &ReleaseRunArgs,
    ports: &ReleasePorts<'_>,
) -> RookResult<(BenchCommandSpec, BenchCommandSpec)> {
    let env = benchmark_subprocess_env(sandbox);
    match args.platform {
        ReleasePlatform::Wasm32WasiP1 => {
            let wasmtime = ports.disc_env.resolve_binary("wasmtime", None, ports.fs)?;
            let wasm_flags = OsString::from("simd=y,relaxed-simd=y,tail-call=y");
            let build_spec = BenchCommandSpec {
                binary: wasmtime.clone(),
                args: vec![
                    OsString::from("run"),
                    OsString::from("-W"),
                    wasm_flags.clone(),
                    OsString::from("--dir=."),
                    args.rook_bin.as_os_str().to_owned(),
                    OsString::from("build"),
                    OsString::from("--portable"),
                    OsString::from(opt_flag),
                    OsString::from(staged_r_name),
                    OsString::from("-o"),
                    OsString::from(exe_name),
                ],
                working_dir: sandbox.to_path_buf(),
                env: env.clone(),
            };
            let run_spec = BenchCommandSpec {
                binary: wasmtime,
                args: vec![
                    OsString::from("run"),
                    OsString::from("-W"),
                    wasm_flags,
                    OsString::from("--dir=."),
                    args.rook_bin.as_os_str().to_owned(),
                    OsString::from("exec-bundle"),
                    OsString::from(exe_name),
                ],
                working_dir: sandbox.to_path_buf(),
                env,
            };
            Ok((build_spec, run_spec))
        }
        ReleasePlatform::Wasm32UnknownV8 => {
            let node = ports.disc_env.resolve_binary("node", None, ports.fs)?;
            ports
                .fs
                .write_bytes(&sandbox.join("_rook_v8_bench.mjs"), V8_BENCH_HARNESS_MJS)?;
            let sdk_mjs = args.rook_bin.with_file_name("rook.mjs");
            let opt_digit = if opt_flag == "-O2" { "2" } else { "3" };
            let build_spec = BenchCommandSpec {
                binary: node.clone(),
                args: vec![
                    OsString::from("_rook_v8_bench.mjs"),
                    OsString::from("compile"),
                    sdk_mjs.as_os_str().to_owned(),
                    args.rook_bin.as_os_str().to_owned(),
                    OsString::from(opt_digit),
                    OsString::from(staged_r_name),
                    OsString::from(exe_name),
                ],
                working_dir: sandbox.to_path_buf(),
                env: env.clone(),
            };
            let run_spec = BenchCommandSpec {
                binary: node,
                args: vec![
                    OsString::from("_rook_v8_bench.mjs"),
                    OsString::from("exec"),
                    sdk_mjs.as_os_str().to_owned(),
                    args.rook_bin.as_os_str().to_owned(),
                    OsString::from(exe_name),
                ],
                working_dir: sandbox.to_path_buf(),
                env,
            };
            Ok((build_spec, run_spec))
        }
        ReleasePlatform::WindowsX86_64
        | ReleasePlatform::WindowsArm64
        | ReleasePlatform::MacosAarch64
        | ReleasePlatform::LinuxX86_64
        | ReleasePlatform::LinuxAarch64 => {
            let build_spec = BenchCommandSpec {
                binary: args.rook_bin.clone(),
                args: vec![
                    OsString::from("build"),
                    OsString::from(opt_flag),
                    OsString::from(staged_r_name),
                    OsString::from("-o"),
                    OsString::from(exe_name),
                ],
                working_dir: sandbox.to_path_buf(),
                env: env.clone(),
            };
            let run_spec = BenchCommandSpec {
                binary: sandbox.join(exe_name),
                args: Vec::new(),
                working_dir: sandbox.to_path_buf(),
                env,
            };
            Ok((build_spec, run_spec))
        }
    }
}

/// Benchmarks `rook build <opt_flag>` compilation, executable/bundle size, and execution.
///
/// # Arguments
/// * `opt_flag` - Optimization flag (`"-O2"` or `"-O3"`).
/// * `staged_r_name` - Staged `.R` filename inside `sandbox`.
/// * `exe_name` - Compiled `AOT` executable or WASM bundle filename inside `sandbox`.
/// * `sandbox` - Per-workload scratch directory.
/// * `args` - [`ReleaseRunArgs`] supplying `rook_bin`, `warmup_runs`, and `measured_runs`.
/// * `ports` - Borrowed [`ReleasePorts`].
///
/// # Returns
/// Pair `(lf_normalized_stdout, native_mode_metrics)`.
///
/// # Errors
/// Propagates subprocess execution or compiled binary read errors.
fn measure_rook_mode(
    opt_flag: &str,
    staged_r_name: &str,
    exe_name: &str,
    sandbox: &Path,
    args: &ReleaseRunArgs,
    ports: &ReleasePorts<'_>,
) -> RookResult<(String, NativeModeMetrics)> {
    let (build_spec, run_spec) =
        build_platform_mode_specs(opt_flag, staged_r_name, exe_name, sandbox, args, ports)?;
    let (_, compile_stats) = measure_command_series(
        &build_spec,
        args.warmup_runs,
        args.measured_runs,
        ports.runner,
        ports.clock,
    )?;

    let exe_path = sandbox.join(exe_name);
    let exe_bytes = ports.fs.read_bytes(&exe_path)?;
    let artifact_size = ByteCount::from_bytes(u64::try_from(exe_bytes.len()).unwrap_or(u64::MAX));

    let (run_stdout, run_stats) = measure_command_series(
        &run_spec,
        args.warmup_runs,
        args.measured_runs,
        ports.runner,
        ports.clock,
    )?;

    Ok((
        run_stdout,
        NativeModeMetrics {
            compile: compile_stats,
            execution: run_stats,
            artifact_size,
        },
    ))
}

/// Benchmarks official GNU R `compiler::cmpfile` (`optimize = 3L`) and `compiler::loadcmp`.
///
/// # Arguments
/// * `rscript_bin` - Verified native GNU R `4.x` `Rscript` executable path.
/// * `staged_r_name` - Staged `.R` filename inside `sandbox`.
/// * `rc_name` - Output `.Rc` bytecode filename inside `sandbox`.
/// * `sandbox` - Per-workload scratch directory.
/// * `args` - [`ReleaseRunArgs`] supplying `warmup_runs` and `measured_runs`.
/// * `ports` - Borrowed [`ReleasePorts`].
///
/// # Returns
/// Pair `(lf_normalized_stdout, official_r_metrics)`.
///
/// # Errors
/// Propagates `Rscript` subprocess or `.Rc` bytecode read errors.
fn measure_official_r_mode(
    rscript_bin: &Path,
    staged_r_name: &str,
    rc_name: &str,
    sandbox: &Path,
    args: &ReleaseRunArgs,
    ports: &ReleasePorts<'_>,
) -> RookResult<(String, NativeModeMetrics)> {
    let env = benchmark_subprocess_env(sandbox);
    let cmp_expr = format!(
        "invisible(compiler::cmpfile('{staged_r_name}', '{rc_name}', options = list(optimize = 3L)))"
    );
    let cmp_spec = BenchCommandSpec {
        binary: rscript_bin.to_path_buf(),
        args: vec![
            OsString::from("--vanilla"),
            OsString::from("-e"),
            OsString::from(cmp_expr),
        ],
        working_dir: sandbox.to_path_buf(),
        env: env.clone(),
    };
    let (_, compile_stats) = measure_command_series(
        &cmp_spec,
        args.warmup_runs,
        args.measured_runs,
        ports.runner,
        ports.clock,
    )?;

    let rc_bytes = ports.fs.read_bytes(&sandbox.join(rc_name))?;
    let artifact_size = ByteCount::from_bytes(u64::try_from(rc_bytes.len()).unwrap_or(u64::MAX));

    let load_expr = format!("invisible(compiler::loadcmp('{rc_name}'))");
    let run_spec = BenchCommandSpec {
        binary: rscript_bin.to_path_buf(),
        args: vec![
            OsString::from("--vanilla"),
            OsString::from("-e"),
            OsString::from(load_expr),
        ],
        working_dir: sandbox.to_path_buf(),
        env,
    };
    let (run_stdout, run_stats) = measure_command_series(
        &run_spec,
        args.warmup_runs,
        args.measured_runs,
        ports.runner,
        ports.clock,
    )?;

    Ok((
        run_stdout,
        NativeModeMetrics {
            compile: compile_stats,
            execution: run_stats,
            artifact_size,
        },
    ))
}

/// Benchmarks one `.R` workload across `RSession`, `rook -O2`, `rook -O3`, and optional GNU R `4.x`.
///
/// # Arguments
/// * `r_path` - Path to the `.R` workload script.
/// * `stem` - Validated [`WorkloadStem`].
/// * `target_work_dir` - Per-target scratch directory.
/// * `rscript_bin` - Optional verified native GNU R `4.x` `Rscript` executable path.
/// * `args` - [`ReleaseRunArgs`] configuration.
/// * `ports` - Borrowed [`ReleasePorts`].
///
/// # Returns
/// Populated [`ReleaseWorkloadMetrics`].
///
/// # Errors
/// Returns [`RookError`] on file I/O, evaluation, compilation, execution, or `stdout` parity failure.
fn benchmark_release_workload(
    r_path: &Path,
    stem: &WorkloadStem,
    target_work_dir: &Path,
    rscript_bin: Option<&Path>,
    args: &ReleaseRunArgs,
    ports: &ReleasePorts<'_>,
) -> RookResult<ReleaseWorkloadMetrics> {
    let stem_str = stem.as_str();
    let sandbox = target_work_dir.join(stem_str);
    ports.fs.create_dir_all(&sandbox)?;

    let staged_r_name = format!("{stem_str}.R");
    let r_src = ports.fs.read_to_string(r_path)?;
    ports
        .fs
        .write_bytes(&sandbox.join(&staged_r_name), r_src.as_bytes())?;

    let (session_out, eval_session) = measure_eval_session(
        r_path,
        &r_src,
        args.warmup_runs,
        args.measured_runs,
        ports.clock,
    )?;

    let suffix = args.platform.exe_suffix();
    let o2_exe = format!("rook_o2_bin{suffix}");
    let o3_exe = format!("rook_o3_bin{suffix}");
    let (o2_out, rook_o2) =
        measure_rook_mode("-O2", &staged_r_name, &o2_exe, &sandbox, args, ports)?;
    let (o3_out, rook_o3) =
        measure_rook_mode("-O3", &staged_r_name, &o3_exe, &sandbox, args, ports)?;

    if o2_out != session_out || o3_out != session_out {
        return Err(RookError::BenchmarkParityMismatch {
            workload_path: r_path.to_path_buf(),
            details: format!(
                "stdout mismatch: RSession='{}', rook -O2='{}', rook -O3='{}'",
                session_out.trim(),
                o2_out.trim(),
                o3_out.trim(),
            ),
        });
    }

    let official_r = if let Some(r_bin) = rscript_bin {
        let rc_name = format!("{stem_str}.Rc");
        let (r_out, r_metrics) =
            measure_official_r_mode(r_bin, &staged_r_name, &rc_name, &sandbox, args, ports)?;
        if r_out != session_out {
            return Err(RookError::BenchmarkParityMismatch {
                workload_path: r_path.to_path_buf(),
                details: format!(
                    "GNU R stdout mismatch: R='{}', rook='{}'",
                    r_out.trim(),
                    session_out.trim(),
                ),
            });
        }
        Some(r_metrics)
    } else {
        None
    };

    Ok(ReleaseWorkloadMetrics {
        stem: stem.clone(),
        eval_session,
        rook_o2,
        rook_o3,
        official_r,
    })
}

/// Converts [`NativeModeMetrics`] into a `serde_json::Value` object.
///
/// # Arguments
/// * `mode` - [`NativeModeMetrics`] to encode.
///
/// # Returns
/// Lossless integer-encoded `JSON` object.
#[must_use]
fn encode_native_mode_json(mode: NativeModeMetrics) -> Value {
    json!({
        "compile_median_micros": mode.compile.median.micros(),
        "compile_stddev_micros": mode.compile.stddev.micros(),
        "run_median_micros": mode.execution.median.micros(),
        "run_stddev_micros": mode.execution.stddev.micros(),
        "artifact_bytes": mode.artifact_size.bytes(),
    })
}

/// Serializes a [`ReleaseTargetBenchmarkReport`] into pretty-printed `JSON` text.
///
/// # Arguments
/// * `report` - Completed per-target benchmark report.
///
/// # Returns
/// Deterministic pretty-printed UTF-8 `JSON` document ending with `\n`.
#[must_use]
pub fn serialize_release_target_report(report: &ReleaseTargetBenchmarkReport) -> String {
    let workloads_json: Vec<Value> = report
        .workloads
        .iter()
        .map(|row| {
            let r_val = row.official_r.map_or(Value::Null, encode_native_mode_json);
            json!({
                "stem": row.stem.as_str(),
                "eval_session": {
                    "median_micros": row.eval_session.timing.median.micros(),
                    "stddev_micros": row.eval_session.timing.stddev.micros(),
                    "cow_copies": row.eval_session.cow_copies,
                },
                "rook_o2": encode_native_mode_json(row.rook_o2),
                "rook_o3": encode_native_mode_json(row.rook_o3),
                "official_r": r_val,
            })
        })
        .collect();

    let jit_nanos = u64::try_from(report.opt_audit.jit_fast_path_nanos).unwrap_or(u64::MAX);
    let doc = json!({
        "schema_version": RELEASE_BENCH_JSON_SCHEMA_VERSION,
        "target_triple": report.platform.target_triple(),
        "platform_name": report.platform.display_name(),
        "warmup_runs": report.warmup_runs.count(),
        "measured_runs": report.measured_runs.count(),
        "official_r_version": report.official_r_version.as_ref().map(RCompilerVersion::as_str),
        "opt_audit": {
            "unopt_elemental_kernels": report.opt_audit.unopt_elemental_kernels,
            "fused_elemental_kernels": report.opt_audit.fused_elemental_kernels,
            "compact_range_zero_alloc": report.opt_audit.compact_range_zero_alloc,
            "cow_in_place_verified": report.opt_audit.cow_in_place_verified,
            "o0_kernel_loops": report.opt_audit.o0_kernel_loops,
            "o3_kernel_loops": report.opt_audit.o3_kernel_loops,
            "o3_simd_verified": report.opt_audit.o3_simd_verified,
            "jit_fast_path_nanos": jit_nanos,
        },
        "workloads": workloads_json,
    });

    let mut rendered = serde_json::to_string_pretty(&doc).unwrap_or_default();
    rendered.push('\n');
    rendered
}

/// Extracts a required unsigned 64-bit integer field `key` from `obj`.
///
/// # Arguments
/// * `obj` - Parent `JSON` object value.
/// * `key` - Property name to extract.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Extracted `u64` integer.
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if `key` is missing or not a `u64`.
fn req_u64(obj: &Value, key: &str, context: &str) -> RookResult<u64> {
    obj.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!("missing unsigned integer field '{key}'"),
        })
}

/// Extracts a required boolean field `key` from `obj`.
///
/// # Arguments
/// * `obj` - Parent `JSON` object value.
/// * `key` - Property name to extract.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Extracted `bool`.
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if `key` is missing or not a boolean.
fn req_bool(obj: &Value, key: &str, context: &str) -> RookResult<bool> {
    obj.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!("missing boolean field '{key}'"),
        })
}

/// Decodes a [`NativeModeMetrics`] `JSON` object from `obj`.
///
/// # Arguments
/// * `obj` - `JSON` object representing one compiler mode.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Decoded [`NativeModeMetrics`].
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if any required integer field is missing.
fn decode_native_mode_json(obj: &Value, context: &str) -> RookResult<NativeModeMetrics> {
    Ok(NativeModeMetrics {
        compile: TimingStats {
            median: DurationMicros::from_micros(req_u64(obj, "compile_median_micros", context)?),
            stddev: DurationMicros::from_micros(req_u64(obj, "compile_stddev_micros", context)?),
        },
        execution: TimingStats {
            median: DurationMicros::from_micros(req_u64(obj, "run_median_micros", context)?),
            stddev: DurationMicros::from_micros(req_u64(obj, "run_stddev_micros", context)?),
        },
        artifact_size: ByteCount::from_bytes(req_u64(obj, "artifact_bytes", context)?),
    })
}

/// Decodes the `"opt_audit"` `JSON` object into an [`OptimizationAuditReport`].
///
/// # Arguments
/// * `root` - Root `JSON` report object.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Decoded [`OptimizationAuditReport`].
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if `"opt_audit"` or any required field is missing.
fn decode_opt_audit_json(root: &Value, context: &str) -> RookResult<OptimizationAuditReport> {
    let audit = root
        .get("opt_audit")
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: "missing 'opt_audit' object".to_owned(),
        })?;
    Ok(OptimizationAuditReport {
        unopt_elemental_kernels: usize::try_from(req_u64(
            audit,
            "unopt_elemental_kernels",
            context,
        )?)
        .unwrap_or(usize::MAX),
        fused_elemental_kernels: usize::try_from(req_u64(
            audit,
            "fused_elemental_kernels",
            context,
        )?)
        .unwrap_or(usize::MAX),
        compact_range_zero_alloc: req_bool(audit, "compact_range_zero_alloc", context)?,
        cow_in_place_verified: req_bool(audit, "cow_in_place_verified", context)?,
        o0_kernel_loops: usize::try_from(req_u64(audit, "o0_kernel_loops", context)?)
            .unwrap_or(usize::MAX),
        o3_kernel_loops: usize::try_from(req_u64(audit, "o3_kernel_loops", context)?)
            .unwrap_or(usize::MAX),
        o3_simd_verified: req_bool(audit, "o3_simd_verified", context)?,
        jit_fast_path_nanos: u128::from(req_u64(audit, "jit_fast_path_nanos", context)?),
    })
}

/// Decodes one element of the `"workloads"` `JSON` array into [`ReleaseWorkloadMetrics`].
///
/// # Arguments
/// * `item` - `JSON` workload object.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Decoded [`ReleaseWorkloadMetrics`].
///
/// # Errors
/// Returns [`RookError`] if any required property is missing or malformed.
fn decode_workload_json(item: &Value, context: &str) -> RookResult<ReleaseWorkloadMetrics> {
    let raw_stem =
        item.get("stem")
            .and_then(Value::as_str)
            .ok_or_else(|| RookError::BenchmarkJsonParse {
                context: context.to_owned(),
                message: "workload missing string 'stem'".to_owned(),
            })?;
    let stem = WorkloadStem::try_new(raw_stem)?;

    let eval_obj = item
        .get("eval_session")
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!("workload '{raw_stem}' missing 'eval_session'"),
        })?;
    let eval_session = EvalSessionMetrics {
        timing: TimingStats {
            median: DurationMicros::from_micros(req_u64(eval_obj, "median_micros", context)?),
            stddev: DurationMicros::from_micros(req_u64(eval_obj, "stddev_micros", context)?),
        },
        cow_copies: req_u64(eval_obj, "cow_copies", context)?,
    };

    let o2_obj = item
        .get("rook_o2")
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!("workload '{raw_stem}' missing 'rook_o2'"),
        })?;
    let o3_obj = item
        .get("rook_o3")
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!("workload '{raw_stem}' missing 'rook_o3'"),
        })?;

    let official_r = match item.get("official_r") {
        None | Some(Value::Null) => None,
        Some(r_obj) => Some(decode_native_mode_json(r_obj, context)?),
    };

    Ok(ReleaseWorkloadMetrics {
        stem,
        eval_session,
        rook_o2: decode_native_mode_json(o2_obj, context)?,
        rook_o3: decode_native_mode_json(o3_obj, context)?,
        official_r,
    })
}

/// Parses a `rook-bench release-run` `JSON` payload back into a [`ReleaseTargetBenchmarkReport`].
///
/// # Arguments
/// * `context` - `JSON` file path or diagnostic context label.
/// * `json_text` - Raw UTF-8 `JSON` text.
///
/// # Returns
/// Validated [`ReleaseTargetBenchmarkReport`].
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`], [`RookError::UnsupportedTargetSpec`], or
/// [`RookError::BenchmarkCliUsage`] if `json_text` is malformed or fails schema validation.
pub fn parse_release_target_report(
    context: &str,
    json_text: &str,
) -> RookResult<ReleaseTargetBenchmarkReport> {
    let root: Value =
        serde_json::from_str(json_text).map_err(|err| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: err.to_string(),
        })?;

    let schema_ver = req_u64(&root, "schema_version", context)?;
    if schema_ver != RELEASE_BENCH_JSON_SCHEMA_VERSION {
        return Err(RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!(
                "unsupported release benchmark schema_version {schema_ver} (expected {RELEASE_BENCH_JSON_SCHEMA_VERSION})"
            ),
        });
    }

    let triple_raw = root
        .get("target_triple")
        .and_then(Value::as_str)
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: "missing string 'target_triple'".to_owned(),
        })?;
    let platform = ReleasePlatform::from_target_triple(triple_raw)?;

    let warmup_u32 = u32::try_from(req_u64(&root, "warmup_runs", context)?).unwrap_or(u32::MAX);
    let measured_u32 = u32::try_from(req_u64(&root, "measured_runs", context)?).unwrap_or(u32::MAX);
    let warmup_runs = WarmupRuns::new(warmup_u32);
    let measured_runs = MeasuredRuns::try_new(measured_u32)?;

    let official_r_version = match root.get("official_r_version") {
        None | Some(Value::Null) => None,
        Some(val) => {
            let ver_str = val.as_str().ok_or_else(|| RookError::BenchmarkJsonParse {
                context: context.to_owned(),
                message: "'official_r_version' must be a string or null".to_owned(),
            })?;
            Some(RCompilerVersion::parse_official_r4(
                ver_str,
                Path::new(context),
            )?)
        }
    };

    let opt_audit = decode_opt_audit_json(&root, context)?;
    let arr = root
        .get("workloads")
        .and_then(Value::as_array)
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: "missing 'workloads' array".to_owned(),
        })?;
    if arr.is_empty() {
        return Err(RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: "'workloads' array must not be empty".to_owned(),
        });
    }

    let mut workloads = Vec::with_capacity(arr.len());
    for item in arr {
        workloads.push(decode_workload_json(item, context)?);
    }

    Ok(ReleaseTargetBenchmarkReport {
        platform,
        warmup_runs,
        measured_runs,
        official_r_version,
        opt_audit,
        workloads,
    })
}

/// Ensures the parent directory of `file_path` exists when non-empty.
///
/// # Arguments
/// * `file_path` - Output file path whose parent directory should be created.
/// * `fs` - [`BenchFsPort`] filesystem abstraction.
///
/// # Returns
/// `Ok(())` when no parent exists or parent creation succeeds.
///
/// # Errors
/// Propagates [`RookError::Io`] if directory creation fails.
pub(crate) fn ensure_parent_dir(file_path: &Path, fs: &dyn BenchFsPort) -> RookResult<()> {
    if let Some(parent) = file_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs.create_dir_all(parent)?;
    }
    Ok(())
}

/// Runs the hybrid per-target release benchmark suite and writes `--json-out` / `--markdown-out`.
///
/// # Arguments
/// * `args` - Validated [`ReleaseRunArgs`].
/// * `llvm_driver` - [`LlvmToolDriver`] used for the `-O3` codegen/SIMD audit.
/// * `env` - [`ToolDiscoveryEnv`] supplying `PATH` search directories.
/// * `fs` - [`BenchFsPort`] filesystem abstraction.
/// * `runner` - [`BenchProcessPort`] subprocess runner.
/// * `clock` - [`BenchClockPort`] monotonic microsecond clock.
///
/// # Returns
/// Completed [`ReleaseTargetBenchmarkReport`].
///
/// # Errors
/// Returns [`RookError`] if `rook_bin` is missing, `-O3` audit fails, workload discovery fails,
/// parity mismatches occur, or output writing fails.
pub fn run_release_benchmarks(
    args: &ReleaseRunArgs,
    llvm_driver: &dyn LlvmToolDriver,
    env: &ToolDiscoveryEnv,
    fs: &dyn BenchFsPort,
    runner: &dyn BenchProcessPort,
    clock: &dyn BenchClockPort,
) -> RookResult<ReleaseTargetBenchmarkReport> {
    let resolved_args = ReleaseRunArgs {
        platform: args.platform,
        rook_bin: fs.resolve_path(&args.rook_bin),
        suite_dirs: args.suite_dirs.iter().map(|d| fs.resolve_path(d)).collect(),
        work_dir: fs.resolve_path(&args.work_dir),
        json_out: fs.resolve_path(&args.json_out),
        markdown_out: args.markdown_out.as_deref().map(|p| fs.resolve_path(p)),
        warmup_runs: args.warmup_runs,
        measured_runs: args.measured_runs,
        suite_filter: args.suite_filter.clone(),
        rscript_policy: args.rscript_policy.clone(),
    };

    if !fs.is_file(&resolved_args.rook_bin) {
        return Err(RookError::BenchmarkCliUsage {
            message: format!(
                "explicit 'rook' binary does not exist at '{}'",
                args.rook_bin.display()
            ),
        });
    }

    let opt_audit = verify_o3_optimizations(llvm_driver)?;
    let target_work_dir = resolved_args
        .work_dir
        .join(resolved_args.platform.target_triple());
    fs.create_dir_all(&target_work_dir)?;

    let r_baseline = resolve_native_r_baseline(
        resolved_args.platform,
        &resolved_args.rscript_policy,
        &target_work_dir,
        env,
        fs,
        runner,
    )?;
    let (rscript_buf, official_r_version) =
        r_baseline.map_or((None, None), |(path, ver)| (Some(path), Some(ver)));
    let rscript_path = rscript_buf.as_deref();

    let discovered = collect_multi_suite_workloads(
        &resolved_args.suite_dirs,
        resolved_args.suite_filter.as_deref(),
        fs,
    )?;
    let ports = ReleasePorts {
        disc_env: env,
        fs,
        runner,
        clock,
    };

    let mut workloads = Vec::with_capacity(discovered.len());
    for (r_path, stem) in &discovered {
        workloads.push(benchmark_release_workload(
            r_path,
            stem,
            &target_work_dir,
            rscript_path,
            &resolved_args,
            &ports,
        )?);
    }

    let report = ReleaseTargetBenchmarkReport {
        platform: resolved_args.platform,
        warmup_runs: resolved_args.warmup_runs,
        measured_runs: resolved_args.measured_runs,
        official_r_version,
        opt_audit,
        workloads,
    };

    ensure_parent_dir(&resolved_args.json_out, fs)?;
    let json_payload = serialize_release_target_report(&report);
    fs.write_bytes(&resolved_args.json_out, json_payload.as_bytes())?;

    if let Some(md_out) = &resolved_args.markdown_out {
        ensure_parent_dir(md_out, fs)?;
        let md_payload = render_single_target_release_markdown(&report);
        fs.write_bytes(md_out, md_payload.as_bytes())?;
    }

    Ok(report)
}
