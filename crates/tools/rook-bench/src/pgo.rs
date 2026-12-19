// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust multi-stage `LLVM` `PGO` training and profile-merge orchestrator (`rook-bench::pgo`).
//!
//! Drives instrumented `rook` and `rook-fc1` binaries across `benches/*.R` and representative
//! Domain `01`–`11` conformance scripts, discovers `llvm-profdata` in the active Rust sysroot or
//! `PATH`, and merges `.profraw` shards into a validated `.profdata` artifact.

use crate::compare::benchmark_subprocess_env;
use crate::ports::{BenchCommandSpec, BenchFsPort, BenchProcessPort, ToolDiscoveryEnv};
use crate::release::ensure_parent_dir;
use crate::types::{ByteCount, PgoMergeArgs, PgoTrainArgs};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Summary statistics emitted by [`run_pgo_training_corpus`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PgoTrainReport {
    /// Count of `.R` benchmark workloads executed from `suite_dir`.
    pub bench_workloads: usize,
    /// Count of representative conformance `.R` scripts executed across Domains `01`–`11`.
    pub conformance_workloads: usize,
    /// Total instrumented subprocess invocations completed.
    pub commands_executed: usize,
    /// Count of `.profraw` files generated in `profraw_dir`.
    pub profraw_count: usize,
}

/// Discovers `llvm-profdata` (`llvm-profdata` or `llvm-profdata.exe`) via explicit override,
/// `rustc --print target-libdir` (`../bin/`), or `PATH` search directories.
///
/// # Arguments
/// * `explicit` - Optional user-supplied `--llvm-profdata-bin` path.
/// * `rustc_bin` - `rustc` binary path queried for the active target sysroot.
/// * `env` - [`ToolDiscoveryEnv`] fallback `PATH` search directories.
/// * `fs` - [`BenchFsPort`] filesystem verifier.
/// * `runner` - [`BenchProcessPort`] subprocess runner.
///
/// # Returns
/// Verified [`PathBuf`] to `llvm-profdata` / `llvm-profdata.exe`.
///
/// # Errors
/// Returns [`RookError::PgoWorkflowFailed`] (`E0805`) if no valid `llvm-profdata` binary is found.
pub fn discover_llvm_profdata(
    explicit: Option<&Path>,
    rustc_bin: &Path,
    env: &ToolDiscoveryEnv,
    fs: &dyn BenchFsPort,
    runner: &dyn BenchProcessPort,
) -> RookResult<PathBuf> {
    if let Some(override_path) = explicit {
        let resolved = fs.resolve_path(override_path);
        if fs.is_file(&resolved) {
            return Ok(resolved);
        }
        return Err(RookError::PgoWorkflowFailed {
            stage: "discover-profdata",
            detail: format!(
                "explicit llvm-profdata binary does not exist at '{}'",
                override_path.display()
            ),
        });
    }

    let spec = BenchCommandSpec {
        binary: rustc_bin.to_path_buf(),
        args: vec![OsString::from("--print"), OsString::from("target-libdir")],
        working_dir: PathBuf::from("."),
        env: benchmark_subprocess_env(Path::new(".")),
    };
    if let Ok(out) = runner.run_command(&spec)
        && out.status.is_success()
    {
        let libdir = PathBuf::from(out.stdout.trim());
        if let Some(target_dir) = libdir.parent() {
            let bin_dir = target_dir.join("bin");
            for cand in [
                bin_dir.join("llvm-profdata"),
                bin_dir.join("llvm-profdata.exe"),
            ] {
                if fs.is_file(&cand) {
                    return Ok(cand);
                }
            }
        }
    }

    env.resolve_binary("llvm-profdata", None, fs).map_err(|_| {
        RookError::PgoWorkflowFailed {
            stage: "discover-profdata",
            detail: "llvm-profdata not found in rustc sysroot (install 'rustup component add llvm-tools-preview') or PATH".to_owned(),
        }
    })
}

/// Collects up to one runnable `# RUN: %rook run %s` `.R` script per conformance domain directory.
///
/// # Arguments
/// * `conformance_dir` - Root `tests/conformance` directory.
/// * `fs` - [`BenchFsPort`] filesystem reader.
///
/// # Returns
/// Sorted list of representative conformance `.R` paths.
///
/// # Errors
/// Propagates [`RookError::Io`] on directory or file read failure.
pub fn collect_conformance_samples(
    conformance_dir: &Path,
    fs: &dyn BenchFsPort,
) -> RookResult<Vec<PathBuf>> {
    let subdirs = fs.list_subdirs(conformance_dir)?;
    let mut samples = Vec::new();
    for subdir in subdirs {
        let r_files = fs.list_files_with_ext(&subdir, "R")?;
        for r_path in r_files {
            let src = fs.read_to_string(&r_path)?;
            if src.contains("# RUN: %rook run %s") {
                samples.push(r_path);
                break;
            }
        }
    }
    Ok(samples)
}

/// Runs a single instrumented training command and converts non-zero exits into `E0805`.
///
/// # Arguments
/// * `binary` - Executable to spawn.
/// * `args` - Command-line arguments.
/// * `working_dir` - Working directory for the child process.
/// * `env` - Child environment map containing `LLVM_PROFILE_FILE`.
/// * `runner` - [`BenchProcessPort`] subprocess runner.
///
/// # Returns
/// `Ok(())` when the child exits with status `0`.
///
/// # Errors
/// Propagates [`RookError::Io`] on spawn failure or returns [`RookError::PgoWorkflowFailed`] on non-zero exit.
fn run_pgo_step(
    binary: &Path,
    args: Vec<OsString>,
    working_dir: &Path,
    env: &BTreeMap<String, String>,
    runner: &dyn BenchProcessPort,
) -> RookResult<()> {
    let spec = BenchCommandSpec {
        binary: binary.to_path_buf(),
        args,
        working_dir: working_dir.to_path_buf(),
        env: env.clone(),
    };
    let out = runner.run_command(&spec)?;
    if !out.status.is_success() {
        return Err(RookError::PgoWorkflowFailed {
            stage: "pgo-train",
            detail: format!(
                "training command '{}' exited with {}: {}",
                binary.display(),
                out.status.raw(),
                out.stderr.trim()
            ),
        });
    }
    Ok(())
}

/// Executes all training steps (`check`, `fmt`, `run -O2/-O3`, `build -O3` + AOT run, and optional `fc1`)
/// for a single `.R` benchmark workload.
///
/// # Arguments
/// * `args` - Validated [`PgoTrainArgs`].
/// * `r_file` - Benchmark `.R` script path.
/// * `aot_dir` - Scratch directory for compiled `AOT` training binaries.
/// * `child_env` - Child environment map containing `LLVM_PROFILE_FILE`.
/// * `runner` - [`BenchProcessPort`] subprocess runner.
///
/// # Returns
/// Number of subprocess invocations executed for `r_file`.
///
/// # Errors
/// Propagates [`RookError::Io`] or [`RookError::PgoWorkflowFailed`].
fn train_single_bench_workload(
    args: &PgoTrainArgs,
    r_file: &Path,
    aot_dir: &Path,
    child_env: &BTreeMap<String, String>,
    runner: &dyn BenchProcessPort,
) -> RookResult<usize> {
    let stem = r_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("bench");
    let is_win_exe = args
        .rook_bin
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let aot_name = if is_win_exe {
        format!("{stem}_pgo.exe")
    } else {
        format!("{stem}_pgo")
    };
    let aot_bin = aot_dir.join(aot_name);

    let mut plan: Vec<(PathBuf, Vec<OsString>)> = vec![
        (
            args.rook_bin.clone(),
            vec![OsString::from("check"), r_file.as_os_str().to_owned()],
        ),
        (
            args.rook_bin.clone(),
            vec![OsString::from("fmt"), r_file.as_os_str().to_owned()],
        ),
        (
            args.rook_bin.clone(),
            vec![
                OsString::from("run"),
                OsString::from("-O2"),
                r_file.as_os_str().to_owned(),
            ],
        ),
        (
            args.rook_bin.clone(),
            vec![
                OsString::from("run"),
                OsString::from("-O3"),
                r_file.as_os_str().to_owned(),
            ],
        ),
        (
            args.rook_bin.clone(),
            vec![
                OsString::from("build"),
                OsString::from("-O3"),
                r_file.as_os_str().to_owned(),
                OsString::from("-o"),
                aot_bin.as_os_str().to_owned(),
            ],
        ),
        (aot_bin, Vec::new()),
    ];
    if let Some(fc1_bin) = &args.rook_fc1_bin {
        for emit_flag in ["--emit-mlir", "--emit-llvm"] {
            plan.push((
                fc1_bin.clone(),
                vec![
                    OsString::from("-O3"),
                    OsString::from(emit_flag),
                    r_file.as_os_str().to_owned(),
                ],
            ));
        }
    }

    let step_count = plan.len();
    for (bin, step_args) in plan {
        run_pgo_step(&bin, step_args, aot_dir, child_env, runner)?;
    }
    Ok(step_count)
}

/// Resolves all relative path fields inside `args` via `fs.resolve_path`.
///
/// # Arguments
/// * `args` - Raw [`PgoTrainArgs`] from the caller or CLI.
/// * `fs` - [`BenchFsPort`] path resolver.
///
/// # Returns
/// Anchor-independent [`PgoTrainArgs`] safe across child `current_dir` changes.
fn resolve_train_args(args: &PgoTrainArgs, fs: &dyn BenchFsPort) -> PgoTrainArgs {
    PgoTrainArgs {
        rook_bin: fs.resolve_path(&args.rook_bin),
        rook_fc1_bin: args.rook_fc1_bin.as_deref().map(|p| fs.resolve_path(p)),
        suite_dir: fs.resolve_path(&args.suite_dir),
        conformance_dir: args.conformance_dir.as_deref().map(|p| fs.resolve_path(p)),
        profraw_dir: fs.resolve_path(&args.profraw_dir),
        merged_out: args.merged_out.as_deref().map(|p| fs.resolve_path(p)),
        llvm_profdata_bin: args
            .llvm_profdata_bin
            .as_deref()
            .map(|p| fs.resolve_path(p)),
    }
}

/// Runs the instrumented `rook` (and optional `rook-fc1`) training corpus across `benches/*.R`
/// and optional conformance suites, optionally merging `.profraw` -> `.profdata`.
///
/// # Arguments
/// * `args` - Validated [`PgoTrainArgs`].
/// * `rustc_bin` - `rustc` binary path used when `--merged-out` requires `llvm-profdata` discovery.
/// * `env` - [`ToolDiscoveryEnv`] fallback `PATH` search directories.
/// * `fs` - [`BenchFsPort`] filesystem abstraction.
/// * `runner` - [`BenchProcessPort`] subprocess runner.
///
/// # Returns
/// Completed [`PgoTrainReport`].
///
/// # Errors
/// Returns [`RookError::PgoWorkflowFailed`] (`E0805`) or [`RookError::Io`] on missing binaries,
/// empty benchmark suites, training failures, or zero generated `.profraw` shards.
pub fn run_pgo_training_corpus(
    args: &PgoTrainArgs,
    rustc_bin: &Path,
    env: &ToolDiscoveryEnv,
    fs: &dyn BenchFsPort,
    runner: &dyn BenchProcessPort,
) -> RookResult<PgoTrainReport> {
    let resolved_args = resolve_train_args(args, fs);

    if !fs.is_file(&resolved_args.rook_bin) {
        return Err(RookError::PgoWorkflowFailed {
            stage: "pgo-train",
            detail: format!(
                "instrumented rook binary does not exist at '{}'",
                args.rook_bin.display()
            ),
        });
    }
    if let Some(fc1_bin) = &resolved_args.rook_fc1_bin
        && !fs.is_file(fc1_bin)
    {
        return Err(RookError::PgoWorkflowFailed {
            stage: "pgo-train",
            detail: format!(
                "instrumented rook-fc1 binary does not exist at '{}'",
                fc1_bin.display()
            ),
        });
    }

    fs.create_dir_all(&resolved_args.profraw_dir)?;
    let aot_dir = resolved_args.profraw_dir.join("aot-scratch");
    fs.create_dir_all(&aot_dir)?;

    let bench_files = fs.list_r_files(&resolved_args.suite_dir)?;
    if bench_files.is_empty() {
        return Err(RookError::PgoWorkflowFailed {
            stage: "pgo-train",
            detail: format!(
                "no `.R` benchmark files found in '{}'",
                args.suite_dir.display()
            ),
        });
    }

    let mut child_env = benchmark_subprocess_env(&aot_dir);
    child_env.insert(
        "LLVM_PROFILE_FILE".to_owned(),
        resolved_args
            .profraw_dir
            .join("rook-%p-%m.profraw")
            .display()
            .to_string(),
    );

    let mut commands_executed: usize = 0;
    for r_file in &bench_files {
        let ran =
            train_single_bench_workload(&resolved_args, r_file, &aot_dir, &child_env, runner)?;
        commands_executed = commands_executed.saturating_add(ran);
    }

    let mut conformance_workloads: usize = 0;
    if let Some(conf_dir) = &resolved_args.conformance_dir {
        let samples = collect_conformance_samples(conf_dir, fs)?;
        for sample in &samples {
            run_pgo_step(
                &resolved_args.rook_bin,
                vec![
                    OsString::from("run"),
                    OsString::from("-O3"),
                    sample.as_os_str().to_owned(),
                ],
                &aot_dir,
                &child_env,
                runner,
            )?;
            commands_executed = commands_executed.saturating_add(1);
            conformance_workloads = conformance_workloads.saturating_add(1);
        }
    }

    let profraw_files = fs.list_files_with_ext(&resolved_args.profraw_dir, "profraw")?;
    if profraw_files.is_empty() {
        return Err(RookError::PgoWorkflowFailed {
            stage: "pgo-train",
            detail: format!(
                "training finished without emitting any .profraw files in '{}'",
                args.profraw_dir.display()
            ),
        });
    }

    if let Some(merged_out) = &resolved_args.merged_out {
        let merge_args = PgoMergeArgs {
            profraw_dir: resolved_args.profraw_dir.clone(),
            merged_out: merged_out.clone(),
            llvm_profdata_bin: resolved_args.llvm_profdata_bin.clone(),
        };
        let _ = merge_pgo_profiles(&merge_args, rustc_bin, env, fs, runner)?;
    }

    Ok(PgoTrainReport {
        bench_workloads: bench_files.len(),
        conformance_workloads,
        commands_executed,
        profraw_count: profraw_files.len(),
    })
}

/// Formats an actionable `pgo-merge` failure detail message when `llvm-profdata` exits non-zero.
///
/// Appends a targeted COFF ARM64 linker remediation hint when `stderr` contains
/// `"symbol name is empty"`, which occurs on `aarch64-pc-windows-msvc` when Microsoft `link.exe`
/// inserts three zero padding bytes between `.lprfn$A` and `.lprfn$M` (`llvm/llvm-project#243922`,
/// `rust-lang/rust#150123`).
///
/// # Arguments
/// * `profdata_bin` - Path to the `llvm-profdata` executable that failed.
/// * `exit_code` - Raw non-zero exit status returned by `llvm-profdata`.
/// * `stderr` - Captured `stderr` output from `llvm-profdata`.
///
/// # Returns
/// Formatted diagnostic detail string for [`RookError::PgoWorkflowFailed`].
#[must_use]
pub fn format_profdata_merge_failure(profdata_bin: &Path, exit_code: i32, stderr: &str) -> String {
    let trimmed = stderr.trim();
    if trimmed.contains("symbol name is empty") {
        format!(
            "'{}' exited with {exit_code}: {trimmed} (hint: on aarch64-pc-windows-msvc, Microsoft link.exe inserts 3 zero padding bytes after COFF .lprfn$A; link instrumented PGO binaries with '-Clinker=rust-lld')",
            profdata_bin.display(),
        )
    } else {
        format!(
            "'{}' exited with {exit_code}: {trimmed}",
            profdata_bin.display()
        )
    }
}

/// Merges all `.profraw` shards inside `args.profraw_dir` into `args.merged_out` via `llvm-profdata`.
///
/// # Arguments
/// * `args` - Validated [`PgoMergeArgs`].
/// * `rustc_bin` - `rustc` binary path queried for `llvm-profdata` sysroot discovery.
/// * `env` - [`ToolDiscoveryEnv`] fallback `PATH` search directories.
/// * `fs` - [`BenchFsPort`] filesystem abstraction.
/// * `runner` - [`BenchProcessPort`] subprocess runner.
///
/// # Returns
/// Non-zero [`ByteCount`] of the merged `.profdata` file.
///
/// # Errors
/// Returns [`RookError::PgoWorkflowFailed`] (`E0805`) or [`RookError::Io`] on missing `llvm-profdata`,
/// zero `.profraw` shards, non-zero `llvm-profdata` exit code, or empty `.profdata` output.
pub fn merge_pgo_profiles(
    args: &PgoMergeArgs,
    rustc_bin: &Path,
    env: &ToolDiscoveryEnv,
    fs: &dyn BenchFsPort,
    runner: &dyn BenchProcessPort,
) -> RookResult<ByteCount> {
    let profdata_bin = discover_llvm_profdata(
        args.llvm_profdata_bin.as_deref(),
        rustc_bin,
        env,
        fs,
        runner,
    )?;
    let profraw_dir = fs.resolve_path(&args.profraw_dir);
    let merged_out = fs.resolve_path(&args.merged_out);
    let profraw_files = fs.list_files_with_ext(&profraw_dir, "profraw")?;
    if profraw_files.is_empty() {
        return Err(RookError::PgoWorkflowFailed {
            stage: "pgo-merge",
            detail: format!(
                "no .profraw files found in '{}' to merge",
                args.profraw_dir.display()
            ),
        });
    }
    ensure_parent_dir(&merged_out, fs)?;

    let mut cmd_args = Vec::with_capacity(profraw_files.len().saturating_add(3));
    cmd_args.push(OsString::from("merge"));
    cmd_args.push(OsString::from("-o"));
    cmd_args.push(merged_out.as_os_str().to_owned());
    for shard in &profraw_files {
        cmd_args.push(shard.as_os_str().to_owned());
    }

    let spec = BenchCommandSpec {
        binary: profdata_bin.clone(),
        args: cmd_args,
        working_dir: profraw_dir.clone(),
        env: benchmark_subprocess_env(&profraw_dir),
    };
    let out = runner.run_command(&spec)?;
    if !out.status.is_success() {
        return Err(RookError::PgoWorkflowFailed {
            stage: "pgo-merge",
            detail: format_profdata_merge_failure(&profdata_bin, out.status.raw(), &out.stderr),
        });
    }

    let merged_bytes = fs.read_bytes(&merged_out)?;
    if merged_bytes.is_empty() {
        return Err(RookError::PgoWorkflowFailed {
            stage: "pgo-merge",
            detail: format!(
                "merged profile '{}' is empty (0 bytes)",
                args.merged_out.display()
            ),
        });
    }
    let byte_len = u64::try_from(merged_bytes.len()).unwrap_or(u64::MAX);
    Ok(ByteCount::from_bytes(byte_len))
}
