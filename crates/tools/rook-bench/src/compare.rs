// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Differential `rook` vs. official GNU R `4.x` parity and `hyperfine` runner (`rook-bench::compare`).
//!
//! Stages each clean-room `.R` workload in an isolated scratch directory, verifies exact
//! `stdout` parity and `rook-lit` `FileCheck` expectations across official GNU R (`optimize = 3L`),
//! `rook build -O2`, and `rook build -O3`, measures warm compile & run latencies + Peak `RSS` via
//! `hyperfine`, and surgically updates the comparison table inside `BENCHMARKS.md`.

use crate::json::parse_hyperfine_json;
use crate::markdown::{
    render_benchmark_table, splice_benchmark_table, split_benchmark_table_markers,
};
use crate::ports::{BenchCommandSpec, BenchFsPort, BenchProcessPort, ToolDiscoveryEnv};
use crate::types::{
    BenchmarkCliArgs, BenchmarkWorkloadRow, ByteCount, CompilerModeMetrics, GnuRRegressionPolicy,
    O3MonotonicityPolicy, RCompilerVersion, SampleStats, WorkloadStem,
};
use rook_error::{RookError, RookResult};
use rook_lit::{parse_lit_directives, verify_filecheck};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Resolved host paths for the three external binaries invoked during comparative benchmarking.
struct ResolvedBenchTools {
    /// Verified path to official GNU `Rscript` (`4.x`).
    rscript: PathBuf,
    /// Verified path to the `rook` compiler CLI.
    rook: PathBuf,
    /// Verified path to `hyperfine`.
    hyperfine: PathBuf,
}

/// Normalizes CRLF line endings to LF for portable cross-platform `stdout` comparison.
///
/// # Arguments
/// * `raw` - Raw captured `stdout` text.
///
/// # Returns
/// LF-normalized `String`.
#[must_use]
fn normalize_newlines(raw: &str) -> String {
    raw.replace("\r\n", "\n")
}

/// Quotes `path` in double quotes when its display representation contains whitespace,
/// enabling `hyperfine --shell=none` to invoke paths under `C:\Program Files\...`.
///
/// # Arguments
/// * `path` - Executable or artifact path to format.
///
/// # Returns
/// Quoted or unquoted path string suitable for `hyperfine --shell=none`.
#[must_use]
pub fn quote_hyperfine_path(path: &Path) -> String {
    let raw = path.display().to_string();
    if raw.chars().any(char::is_whitespace) {
        format!("\"{raw}\"")
    } else {
        raw
    }
}

/// Builds a deterministic subprocess environment forwarding toolchain paths and `R_ENABLE_JIT=3`.
///
/// Points `TMPDIR`, `TEMP`, and `TMP` at `sandbox_dir` so both GNU R session temporaries and
/// `rook` standalone launcher staging files stay confined to the benchmark scratch directory,
/// while preserving `MSVC`, Windows 10/11 SDK, `UCRT`, and `Win32` system paths.
///
/// # Arguments
/// * `sandbox_dir` - Isolated per-workload or scratch working directory.
///
/// # Returns
/// Sanitized environment variable map.
#[must_use]
pub fn benchmark_subprocess_env(sandbox_dir: &Path) -> BTreeMap<String, String> {
    const ALLOWED_HOST_VARS: [&str; 28] = [
        "PATH",
        "PATHEXT",
        "COMSPEC",
        "SYSTEMROOT",
        "SystemDrive",
        "WINDIR",
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "SDKROOT",
        "DEVELOPER_DIR",
        "INCLUDE",
        "LIB",
        "LIBPATH",
        "VCINSTALLDIR",
        "VCToolsInstallDir",
        "VSINSTALLDIR",
        "WindowsSdkDir",
        "WindowsSDKVersion",
        "WindowsSdkBinPath",
        "UniversalCRTSdkDir",
        "UCRTVersion",
    ];
    let mut env = BTreeMap::new();
    let sb_str = sandbox_dir.to_string_lossy().into_owned();
    env.insert("R_ENABLE_JIT".to_owned(), "3".to_owned());
    env.insert("R_COMPILE_PKGS".to_owned(), "1".to_owned());
    env.insert("TMPDIR".to_owned(), sb_str.clone());
    env.insert("TEMP".to_owned(), sb_str.clone());
    env.insert("TMP".to_owned(), sb_str);
    env.extend(
        ALLOWED_HOST_VARS
            .into_iter()
            .filter_map(|key| std::env::var(key).ok().map(|val| (key.to_owned(), val))),
    );
    env
}

/// Runs `spec` through `runner` and returns LF-normalized `stdout` on exit status `0`.
///
/// # Arguments
/// * `spec` - [`BenchCommandSpec`] to execute.
/// * `runner` - [`BenchProcessPort`] implementation.
///
/// # Returns
/// LF-normalized `stdout` string.
///
/// # Errors
/// Returns [`RookError::Io`] on spawn failure or [`RookError::BenchmarkProcessFailed`]
/// if the child process exits with a non-zero status code.
fn run_checked_stdout(
    spec: &BenchCommandSpec,
    runner: &dyn BenchProcessPort,
) -> RookResult<String> {
    let out = runner.run_command(spec)?;
    if !out.status.is_success() {
        return Err(RookError::BenchmarkProcessFailed {
            binary: spec.binary.clone(),
            exit_code: out.status.raw(),
            stderr: out.stderr.trim().to_owned(),
        });
    }
    Ok(normalize_newlines(&out.stdout))
}

/// Queries `Rscript --vanilla` for `getRversion()` and verifies an official GNU R `4.x` installation.
///
/// # Arguments
/// * `rscript_bin` - Resolved path to `Rscript`.
/// * `work_dir` - Working directory for the version probe process.
/// * `runner` - [`BenchProcessPort`] implementation.
///
/// # Returns
/// Verified [`RCompilerVersion`].
///
/// # Errors
/// Returns [`RookError`] if `Rscript` fails or reports a non-`4.x` version string.
pub fn probe_official_r_version(
    rscript_bin: &Path,
    work_dir: &Path,
    runner: &dyn BenchProcessPort,
) -> RookResult<RCompilerVersion> {
    let spec = BenchCommandSpec {
        binary: rscript_bin.to_path_buf(),
        args: vec![
            OsString::from("--vanilla"),
            OsString::from("-e"),
            OsString::from("cat(as.character(getRversion()))"),
        ],
        working_dir: work_dir.to_path_buf(),
        env: benchmark_subprocess_env(work_dir),
    };
    let raw = run_checked_stdout(&spec, runner)?;
    RCompilerVersion::parse_official_r4(&raw, rscript_bin)
}

/// Compiles `script_filename` to `bytecode_filename` with GNU R `compiler::cmpfile`
/// and runs `compiler::loadcmp` once to capture `stdout` and `.Rc` size.
///
/// # Arguments
/// * `rscript_bin` - Verified `Rscript` executable path.
/// * `script_filename` - Staged `.R` filename inside `sandbox`.
/// * `bytecode_filename` - Output `.Rc` bytecode filename inside `sandbox`.
/// * `sandbox` - Isolated workload scratch directory.
/// * `ports` - `(fs, runner)` hexagonal ports.
///
/// # Returns
/// Pair `(normalized_stdout, bytecode_artifact_size)`.
///
/// # Errors
/// Returns [`RookError`] if `cmpfile`, `.Rc` file read, or `loadcmp` fails.
fn compile_and_probe_official_r(
    rscript_bin: &Path,
    script_filename: &str,
    bytecode_filename: &str,
    sandbox: &Path,
    ports: (&dyn BenchFsPort, &dyn BenchProcessPort),
) -> RookResult<(String, ByteCount)> {
    let (fs, runner) = ports;
    let env = benchmark_subprocess_env(sandbox);
    let cmp_expr = format!(
        "invisible(compiler::cmpfile('{script_filename}', '{bytecode_filename}', options = list(optimize = 3L)))"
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
    let _ = run_checked_stdout(&cmp_spec, runner)?;

    let rc_bytes = fs.read_bytes(&sandbox.join(bytecode_filename))?;
    let rc_size = ByteCount::from_bytes(u64::try_from(rc_bytes.len()).unwrap_or(u64::MAX));

    let load_expr = format!("invisible(compiler::loadcmp('{bytecode_filename}'))");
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
    let stdout = run_checked_stdout(&run_spec, runner)?;
    Ok((stdout, rc_size))
}

/// Compiles `<staged_r_name>` with `rook build <opt_flag>` and executes the resulting binary once.
///
/// # Arguments
/// * `rook_bin` - Verified `rook` compiler binary path.
/// * `opt_flag` - Optimization flag (`"-O2"` or `"-O3"`).
/// * `staged_r_name` - Staged `.R` filename inside `sandbox`.
/// * `exe_name` - Output standalone executable filename inside `sandbox`.
/// * `sandbox` - Isolated workload scratch directory.
/// * `ports` - `(fs, runner)` hexagonal ports.
///
/// # Returns
/// Pair `(normalized_stdout, binary_size)`.
///
/// # Errors
/// Returns [`RookError`] if `rook build`, binary size inspection, or binary execution fails.
fn compile_and_probe_rook(
    rook_bin: &Path,
    opt_flag: &str,
    staged_r_name: &str,
    exe_name: &str,
    sandbox: &Path,
    ports: (&dyn BenchFsPort, &dyn BenchProcessPort),
) -> RookResult<(String, ByteCount)> {
    let (fs, runner) = ports;
    let env = benchmark_subprocess_env(sandbox);
    let build_spec = BenchCommandSpec {
        binary: rook_bin.to_path_buf(),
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
    let _ = run_checked_stdout(&build_spec, runner)?;

    let exe_path = sandbox.join(exe_name);
    let bin_bytes = fs.read_bytes(&exe_path)?;
    let bin_size = ByteCount::from_bytes(u64::try_from(bin_bytes.len()).unwrap_or(u64::MAX));

    let run_spec = BenchCommandSpec {
        binary: exe_path,
        args: Vec::new(),
        working_dir: sandbox.to_path_buf(),
        env,
    };
    let stdout = run_checked_stdout(&run_spec, runner)?;
    Ok((stdout, bin_size))
}

/// Verifies `rook-lit` `# CHECK:` assertions (when present) and exact `stdout` parity across all compilers.
///
/// # Arguments
/// * `r_path` - Originating `.R` benchmark file path.
/// * `r_src` - UTF-8 contents of `r_path`.
/// * `ref_out` - Normalized `stdout` from official GNU R (`cmpfile` + `loadcmp`).
/// * `o2_out` - Normalized `stdout` from `rook -O2`.
/// * `o3_out` - Normalized `stdout` from `rook -O3`.
///
/// # Returns
/// `Ok(())` when `FileCheck` directives and byte-exact `stdout` parity hold.
///
/// # Errors
/// Returns [`RookError::LitDirective`], [`RookError::LitCheckFailure`], or
/// [`RookError::BenchmarkParityMismatch`] on any discrepancy.
fn verify_workload_outputs(
    r_path: &Path,
    r_src: &str,
    ref_out: &str,
    o2_out: &str,
    o3_out: &str,
) -> RookResult<()> {
    if r_src.contains("# RUN:") {
        let lit_spec = parse_lit_directives(r_path, r_src)?;
        verify_filecheck(r_path, &lit_spec.checks, ref_out)?;
    }
    if ref_out != o2_out || ref_out != o3_out {
        return Err(RookError::BenchmarkParityMismatch {
            workload_path: r_path.to_path_buf(),
            details: format!(
                "stdout mismatch: R='{}', rook -O2='{}', rook -O3='{}'",
                ref_out.trim(),
                o2_out.trim(),
                o3_out.trim(),
            ),
        });
    }
    Ok(())
}

/// Invokes `hyperfine --export-json` on `command_str` inside `sandbox` and parses [`SampleStats`].
///
/// # Arguments
/// * `hyperfine_bin` - Verified `hyperfine` executable path.
/// * `args` - [`BenchmarkCliArgs`] providing `--warmup` and `--runs`.
/// * `json_name` - Output `JSON` filename inside `sandbox`.
/// * `command_str` - Command string measured by `hyperfine`.
/// * `sandbox` - Isolated workload scratch directory.
/// * `ports` - `(fs, runner)` hexagonal ports.
///
/// # Returns
/// Parsed [`SampleStats`].
///
/// # Errors
/// Returns [`RookError`] if `hyperfine` fails, the `JSON` export cannot be read, or `JSON` is malformed.
fn measure_with_hyperfine(
    hyperfine_bin: &Path,
    args: &BenchmarkCliArgs,
    json_name: &str,
    command_str: &str,
    sandbox: &Path,
    ports: (&dyn BenchFsPort, &dyn BenchProcessPort),
) -> RookResult<SampleStats> {
    let (fs, runner) = ports;
    let json_path = sandbox.join(json_name);
    let spec = BenchCommandSpec {
        binary: hyperfine_bin.to_path_buf(),
        args: vec![
            OsString::from("--warmup"),
            OsString::from(args.warmup_runs.to_string()),
            OsString::from("--runs"),
            OsString::from(args.measured_runs.to_string()),
            OsString::from("--export-json"),
            json_path.as_os_str().to_owned(),
            OsString::from("--shell=none"),
            OsString::from(command_str),
        ],
        working_dir: sandbox.to_path_buf(),
        env: benchmark_subprocess_env(sandbox),
    };
    let _ = run_checked_stdout(&spec, runner)?;
    let raw_json = fs.read_to_string(&json_path)?;
    parse_hyperfine_json(&json_path.display().to_string(), &raw_json)
}

/// Measures all six warm compile and execution `hyperfine` series inside `sandbox`.
///
/// # Arguments
/// * `script_filename` - Staged `.R` source filename.
/// * `bytecode_filename` - Pre-compiled `.Rc` bytecode filename.
/// * `filenames` - `(script_filename, bytecode_filename, [rook_o2_exe, rook_o3_exe])` inside `sandbox`.
/// * `sandbox` - Isolated workload scratch directory.
/// * `args` - [`BenchmarkCliArgs`] supplying warmup and sample counts.
/// * `tools` - Resolved [`ResolvedBenchTools`].
/// * `ports` - `(fs, runner)` hexagonal ports.
///
/// # Returns
/// Six-element array `[ref_cmp, o2_cmp, o3_cmp, ref_run, o2_run, o3_run]`.
///
/// # Errors
/// Propagates any `hyperfine` execution, `JSON` read, or `JSON` parse error.
fn measure_workload_series(
    filenames: (&str, &str, [&str; 2]),
    sandbox: &Path,
    args: &BenchmarkCliArgs,
    tools: &ResolvedBenchTools,
    ports: (&dyn BenchFsPort, &dyn BenchProcessPort),
) -> RookResult<[SampleStats; 6]> {
    let (script_filename, bytecode_filename, [o2_exe, o3_exe]) = filenames;
    let rscript_q = quote_hyperfine_path(&tools.rscript);
    let rook_q = quote_hyperfine_path(&tools.rook);
    let o2_bin_q = quote_hyperfine_path(&sandbox.join(o2_exe));
    let o3_bin_q = quote_hyperfine_path(&sandbox.join(o3_exe));
    let series = [
        (
            "compile_gnu_r.json",
            format!(
                "{rscript_q} --vanilla -e \"invisible(compiler::cmpfile('{script_filename}', '{bytecode_filename}', options = list(optimize = 3L)))\""
            ),
        ),
        (
            "run_gnu_r.json",
            format!(
                "{rscript_q} --vanilla -e \"invisible(compiler::loadcmp('{bytecode_filename}'))\""
            ),
        ),
        (
            "compile_rook_o2.json",
            format!("{rook_q} build -O2 {script_filename} -o {o2_exe}"),
        ),
        (
            "compile_rook_o3.json",
            format!("{rook_q} build -O3 {script_filename} -o {o3_exe}"),
        ),
        ("run_rook_o2.json", o2_bin_q),
        ("run_rook_o3.json", o3_bin_q),
    ];

    let zero_stats = SampleStats {
        median: crate::types::DurationMicros::from_micros(0),
        stddev: crate::types::DurationMicros::from_micros(0),
        peak_rss: ByteCount::from_bytes(0),
    };
    let mut out = [zero_stats; 6];
    for (slot, (json_name, cmd_str)) in out.iter_mut().zip(series.iter()) {
        *slot = measure_with_hyperfine(&tools.hyperfine, args, json_name, cmd_str, sandbox, ports)?;
    }
    let [ref_cmp, ref_run, o2_cmp, o3_cmp, o2_run, o3_run] = out;
    Ok([ref_cmp, o2_cmp, o3_cmp, ref_run, o2_run, o3_run])
}

/// Stages, parity-checks, and benchmarks a single `.R` workload across GNU R, `rook -O2`, and `rook -O3`.
///
/// # Arguments
/// * `r_path` - Path to the `.R` benchmark workload.
/// * `stem` - Validated [`WorkloadStem`].
/// * `args` - [`BenchmarkCliArgs`] configuration.
/// * `tools` - Resolved [`ResolvedBenchTools`].
/// * `ports` - `(fs, runner)` hexagonal ports.
///
/// # Returns
/// Completed [`BenchmarkWorkloadRow`].
///
/// # Errors
/// Returns [`RookError`] on I/O, compile/run failure, parity mismatch, or `hyperfine` failure.
fn benchmark_single_workload(
    r_path: &Path,
    stem: &WorkloadStem,
    args: &BenchmarkCliArgs,
    tools: &ResolvedBenchTools,
    ports: (&dyn BenchFsPort, &dyn BenchProcessPort),
) -> RookResult<BenchmarkWorkloadRow> {
    let (fs, _) = ports;
    let stem_str = stem.as_str();
    let sandbox = args.work_dir.join(stem_str);
    fs.create_dir_all(&sandbox)?;

    let script_filename = format!("{stem_str}.R");
    let bytecode_filename = format!("{stem_str}.Rc");
    let src_text = fs.read_to_string(r_path)?;
    fs.write_bytes(&sandbox.join(&script_filename), src_text.as_bytes())?;

    let (ref_out, ref_size) = compile_and_probe_official_r(
        &tools.rscript,
        &script_filename,
        &bytecode_filename,
        &sandbox,
        ports,
    )?;

    let o2_exe = format!("rook_o2_bin{}", std::env::consts::EXE_SUFFIX);
    let o3_exe = format!("rook_o3_bin{}", std::env::consts::EXE_SUFFIX);
    let mut rook_probes = Vec::with_capacity(2);
    for (opt_flag, exe_name) in [("-O2", o2_exe.as_str()), ("-O3", o3_exe.as_str())] {
        rook_probes.push(compile_and_probe_rook(
            &tools.rook,
            opt_flag,
            &script_filename,
            exe_name,
            &sandbox,
            ports,
        )?);
    }
    let (o2_out, o2_size) = rook_probes
        .first()
        .cloned()
        .unwrap_or((String::new(), ByteCount::from_bytes(0)));
    let (o3_out, o3_size) = rook_probes
        .get(1)
        .cloned()
        .unwrap_or((String::new(), ByteCount::from_bytes(0)));

    verify_workload_outputs(r_path, &src_text, &ref_out, &o2_out, &o3_out)?;

    let [ref_cmp, o2_cmp, o3_cmp, ref_run, o2_run, o3_run] = measure_workload_series(
        (
            &script_filename,
            &bytecode_filename,
            [o2_exe.as_str(), o3_exe.as_str()],
        ),
        &sandbox,
        args,
        tools,
        ports,
    )?;

    let row = BenchmarkWorkloadRow {
        stem: stem.clone(),
        official_r: CompilerModeMetrics {
            compile: ref_cmp,
            execution: ref_run,
            artifact_size: ref_size,
        },
        rook_o2: CompilerModeMetrics {
            compile: o2_cmp,
            execution: o2_run,
            artifact_size: o2_size,
        },
        rook_o3: CompilerModeMetrics {
            compile: o3_cmp,
            execution: o3_run,
            artifact_size: o3_size,
        },
    };
    verify_row_thresholds(&row, args)?;
    Ok(row)
}

/// Validates optional Peak `RSS` (`--max-rss-mib`), `-O3` vs `-O2` monotonicity
/// (`--enforce-o3-monotonicity`), and GNU R speedup (`--require-faster-than-r`) thresholds on `row`.
///
/// # Arguments
/// * `row` - Measured [`BenchmarkWorkloadRow`].
/// * `args` - [`BenchmarkCliArgs`] containing configured regression policies.
///
/// # Returns
/// `Ok(())` when all enabled regression thresholds hold.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] when Peak `RSS`, `-O3` monotonicity, or GNU R speedup regresses.
pub fn verify_row_thresholds(
    row: &BenchmarkWorkloadRow,
    args: &BenchmarkCliArgs,
) -> RookResult<()> {
    if let Some(limit_mib) = args.max_rss_mib {
        let limit_bytes = u64::from(limit_mib.get()).saturating_mul(1_048_576);
        let peak_bytes = row
            .rook_o2
            .execution
            .peak_rss
            .max_bytes(row.rook_o3.execution.peak_rss)
            .bytes();
        if peak_bytes > limit_bytes {
            return Err(RookError::ToolQualityGate {
                tool: "rook-bench",
                message: format!(
                    "workload '{}' Peak RSS ({} bytes) exceeded --max-rss-mib {} ({} bytes)",
                    row.stem.as_str(),
                    peak_bytes,
                    limit_mib.get(),
                    limit_bytes,
                ),
            });
        }
    }
    if let O3MonotonicityPolicy::Enforce { tolerance_pct } = args.o3_monotonicity {
        let o2_us = u128::from(row.rook_o2.execution.median.micros());
        let o3_us = u128::from(row.rook_o3.execution.median.micros());
        let noise_us = u128::from(
            row.rook_o2
                .execution
                .stddev
                .micros()
                .saturating_add(row.rook_o3.execution.stddev.micros()),
        );
        let mult = 100_u128.saturating_add(u128::from(tolerance_pct));
        // Include a 5 ms (`5_000 us`) OS `fork`/`exec`/`dyld` spawn-jitter floor for sub-15 ms CLI runs.
        let allowed_us = (o2_us.saturating_mul(mult) / 100)
            .saturating_add(noise_us)
            .saturating_add(5_000);
        if o3_us > allowed_us {
            return Err(RookError::ToolQualityGate {
                tool: "rook-bench",
                message: format!(
                    "workload '{}' violated -O3 monotonicity: -O3={} us > allowed {} us (-O2={} us)",
                    row.stem.as_str(),
                    o3_us,
                    allowed_us,
                    o2_us,
                ),
            });
        }
    }
    if args.r_speedup_gate == GnuRRegressionPolicy::RequireFasterThanGnuR
        && row.rook_o3.execution.median.micros() > row.official_r.execution.median.micros()
    {
        return Err(RookError::ToolQualityGate {
            tool: "rook-bench",
            message: format!(
                "workload '{}' regressed behind official GNU R: rook -O3={} us > R={} us",
                row.stem.as_str(),
                row.rook_o3.execution.median.micros(),
                row.official_r.execution.median.micros(),
            ),
        });
    }
    Ok(())
}

/// Discovers sorted `.R` benchmark files in `suite_dir` matching optional `filter`.
///
/// # Arguments
/// * `suite_dir` - Directory containing `.R` benchmark scripts.
/// * `filter` - Optional substring filter matched against filename stems.
/// * `fs` - [`BenchFsPort`] implementation.
///
/// # Returns
/// Non-empty vector of `(path, stem)` pairs.
///
/// # Errors
/// Returns [`RookError::Io`] if directory listing fails or [`RookError::BenchmarkCliUsage`]
/// when zero `.R` workloads match.
pub fn collect_filtered_workloads(
    suite_dir: &Path,
    filter: Option<&str>,
    fs: &dyn BenchFsPort,
) -> RookResult<Vec<(PathBuf, WorkloadStem)>> {
    let r_files = fs.list_r_files(suite_dir)?;
    let mut selected = Vec::new();
    for path in r_files {
        let stem = WorkloadStem::from_r_path(&path);
        if let Some(needle) = filter
            && !stem.as_str().contains(needle)
        {
            continue;
        }
        selected.push((path, stem));
    }
    if selected.is_empty() {
        return Err(RookError::BenchmarkCliUsage {
            message: format!(
                "no matching .R benchmark workloads found in '{}'",
                suite_dir.display()
            ),
        });
    }
    Ok(selected)
}

/// Runs the differential `rook` vs. official GNU R `4.x` benchmark suite and updates `args.markdown_out`.
///
/// # Arguments
/// * `args` - Validated [`BenchmarkCliArgs`].
/// * `env` - [`ToolDiscoveryEnv`] supplying `PATH` search directories.
/// * `fs` - [`BenchFsPort`] implementation.
/// * `runner` - [`BenchProcessPort`] implementation.
///
/// # Returns
/// Human-readable status summary including the rendered Markdown comparison table.
///
/// # Errors
/// Returns [`RookError`] if `BENCHMARKS.md` markers are missing, binary discovery fails,
/// `Rscript` is not `4.x`, `stdout` parity diverges, `hyperfine` fails, or writing fails.
pub fn run_comparative_benchmarks(
    args: &BenchmarkCliArgs,
    env: &ToolDiscoveryEnv,
    fs: &dyn BenchFsPort,
    runner: &dyn BenchProcessPort,
) -> RookResult<String> {
    let resolved_args = BenchmarkCliArgs {
        suite_dir: fs.resolve_path(&args.suite_dir),
        markdown_out: fs.resolve_path(&args.markdown_out),
        work_dir: fs.resolve_path(&args.work_dir),
        warmup_runs: args.warmup_runs,
        measured_runs: args.measured_runs,
        suite_filter: args.suite_filter.clone(),
        rook_bin: args.rook_bin.clone(),
        rscript_bin: args.rscript_bin.clone(),
        hyperfine_bin: args.hyperfine_bin.clone(),
        o3_monotonicity: args.o3_monotonicity,
        max_rss_mib: args.max_rss_mib,
        r_speedup_gate: args.r_speedup_gate,
    };
    let existing_md = fs.read_to_string(&resolved_args.markdown_out)?;
    let (md_before, md_after) = split_benchmark_table_markers(&existing_md)?;
    fs.create_dir_all(&resolved_args.work_dir)?;

    let tools = ResolvedBenchTools {
        rscript: env.resolve_binary("Rscript", resolved_args.rscript_bin.as_deref(), fs)?,
        rook: env.resolve_binary("rook", resolved_args.rook_bin.as_deref(), fs)?,
        hyperfine: env.resolve_binary("hyperfine", resolved_args.hyperfine_bin.as_deref(), fs)?,
    };

    let r_version = probe_official_r_version(&tools.rscript, &resolved_args.work_dir, runner)?;
    let workloads = collect_filtered_workloads(
        &resolved_args.suite_dir,
        resolved_args.suite_filter.as_deref(),
        fs,
    )?;

    let mut rows = Vec::with_capacity(workloads.len());
    for (r_path, stem) in &workloads {
        rows.push(benchmark_single_workload(
            r_path,
            stem,
            &resolved_args,
            &tools,
            (fs, runner),
        )?);
    }

    let table = render_benchmark_table(&rows, &r_version);
    let updated_md = splice_benchmark_table(&md_before, &table, &md_after);
    fs.write_bytes(&resolved_args.markdown_out, updated_md.as_bytes())?;

    Ok(format!(
        "rook-bench compare ok: updated {} ({} workloads vs GNU R {})\n\n{table}",
        args.markdown_out.display(),
        rows.len(),
        r_version.as_str(),
    ))
}
