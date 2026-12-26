// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Markdown table splicing, `compare` CLI parsing, threshold gates, and fault-injection tests.

use super::fixtures_types::{
    NoopLlvmDriver, RunnerFault, ScriptedProcessRunner, make_standard_fixture,
};
use core::num::NonZeroU32;
use rook_bench::{
    BENCHMARK_TABLE_END, BENCHMARK_TABLE_START, BenchFsPort, BenchSubcommand, BenchmarkCliArgs,
    BenchmarkWorkloadRow, ByteCount, CompilerModeMetrics, DurationMicros, GnuRRegressionPolicy,
    MeasuredRuns, O3MonotonicityPolicy, RCompilerVersion, SampleStats, SpeedupVerdict, WarmupRuns,
    WorkloadStem, collect_filtered_workloads, format_duration_ms, format_kib, format_mib,
    format_speed_ratio, format_speedup_verdict, parse_bench_cli, probe_official_r_version,
    render_benchmark_table, run_bench_cli_with_ports, run_comparative_benchmarks,
    upsert_benchmark_table_in_markdown, verify_row_thresholds,
};
use rook_error::{RookResult, ensure};
use std::path::{Path, PathBuf};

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
