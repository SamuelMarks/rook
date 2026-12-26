// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Platform primitives, CLI parser, GNU R `4.x` probing, and `release-run` happy-path tests.

use super::fixtures_mocks::{
    ReleaseFakeFs, ReleaseMockLlvmDriver, ReleaseRunnerFault, ReleaseScriptedRunner, SteppingClock,
    argv, make_release_run_fixture,
};
use rook_bench::{
    BenchClockPort, BenchFsPort, BenchSubcommand, DurationMicros, MeasuredRuns, RBaselinePolicy,
    ReleasePlatform, ReleaseReportArgs, ReleaseRunArgs, ReleaseTargetCompleteness, StdBenchClock,
    ToolDiscoveryEnv, WarmupRuns, collect_multi_suite_workloads, compute_timing_stats,
    parse_bench_cli, parse_release_target_report, probe_native_r4_arch, resolve_native_r_baseline,
    run_bench_cli_with_all_ports, run_bench_cli_with_ports, run_release_benchmarks,
};
use rook_error::{RookResult, ensure};
use std::path::{Path, PathBuf};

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

    let host_clock = StdBenchClock::new();
    let default_clock = StdBenchClock::default();
    let _ = (host_clock.elapsed_micros(), default_clock.elapsed_micros());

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
        &["rook-bench", "release-report", "--tag", "v0.0.2"],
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
            "v0.0.2",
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
                release_tag: "v0.0.2".to_owned(),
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

/// Verifies end-to-end `run_release_benchmarks` hybrid + self-contained runs and CLI dispatch.
#[test]
fn release_run_executes_hybrid_and_self_contained_suites() -> RookResult<()> {
    let (fs, mut args) = make_release_run_fixture()?;
    let env = ToolDiscoveryEnv::new(vec![PathBuf::from("/tools")]);
    let runner = ReleaseScriptedRunner::new(&fs, "4.6.2|aarch64");
    let clock = SteppingClock::new(250);
    let ok_llvm = ReleaseMockLlvmDriver { fail: false };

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
        (&fs, &runner, &clock),
    )?;
    ensure(
        cli_self.contains("Windows ARM64") && cli_self.contains("GNU R: self-contained"),
        "self-contained CLI summary",
    )?;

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

    args.markdown_out = None;
    args.warmup_runs = WarmupRuns::new(0);
    args.measured_runs = MeasuredRuns::try_new(1)?;
    let _ = run_release_benchmarks(&args, &ok_llvm, &env, &fs, &runner, &clock)?;
    Ok(())
}
