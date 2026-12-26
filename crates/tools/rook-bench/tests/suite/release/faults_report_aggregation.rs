// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Fault injection, strongly-typed JSON codec validation, 7-platform Markdown matrix, and WASM tests.

use super::fixtures_mocks::{
    ReleaseFakeFs, ReleaseMockLlvmDriver, ReleaseRunnerFault, ReleaseScriptedRunner, SteppingClock,
    argv, make_release_run_fixture, sample_target_report,
};
use rook_bench::{
    MeasuredRuns, RBaselinePolicy, ReleasePlatform, ReleaseReportArgs, ReleaseRunArgs,
    ReleaseTargetCompleteness, ReleaseWorkloadMetrics, ToolDiscoveryEnv, WarmupRuns, WorkloadStem,
    aggregate_release_benchmark_reports, parse_release_target_report,
    render_cross_platform_matrix_table, render_github_release_body,
    render_multi_platform_release_markdown, render_single_target_release_markdown,
    run_bench_cli_with_all_ports, run_release_benchmarks, serialize_release_target_report,
};
use rook_error::{RookError, RookResult, ensure};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
                (&fs0, &r0, &clock),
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

    for bad_dir in [
        "/ws/work/aarch64-apple-darwin",
        "/ws/work/aarch64-apple-darwin/01_lit",
        "/ws/dist",
        "/ws/md_dir",
    ] {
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

/// Verifies `serialize_release_target_report` and `parse_release_target_report` without `serde_json::Value`.
#[test]
fn release_json_codec_validates_roundtrip_escaping_and_schema_errors() -> RookResult<()> {
    let mut self_rep = sample_target_report(ReleasePlatform::WindowsArm64, None, true)?;
    if let Some(first) = self_rep.workloads.first().cloned() {
        self_rep.workloads.push(ReleaseWorkloadMetrics {
            stem: WorkloadStem::try_new("02_\"q\"\\s")?,
            ..first
        });
    }
    let self_json = serialize_release_target_report(&self_rep);
    ensure(
        parse_release_target_report("arm64.json", &self_json)? == self_rep,
        "round-trip with null official_r, multi-workload comma, and quote/backslash escaping",
    )?;

    let r_rep = sample_target_report(ReleasePlatform::LinuxX86_64, Some("4.6.2"), true)?;
    let r_json = serialize_release_target_report(&r_rep);
    ensure(
        parse_release_target_report("linux.json", &r_json)? == r_rep,
        "round-trip with official_r",
    )?;

    // Absent optional fields (`official_r_version` and `official_r` omitted from JSON).
    let absent_opt = self_json
        .replacen("  \"official_r_version\": null,\n", "", 1)
        .replacen("      \"official_r\": null,\n", "", 1);
    ensure(
        parse_release_target_report("absent.json", &absent_opt)?
            .official_r_version
            .is_none(),
        "absent optional fields default to None",
    )?;

    ensure(
        parse_release_target_report("bad", "{not json").is_err(),
        "syntax error rejected",
    )?;

    for (from, to) in [
        ("\"schema_version\": 1", "\"schema_version\": 99"),
        (
            "\"target_triple\": \"x86_64-unknown-linux-gnu\"",
            "\"target_triple\": \"mips64-unknown-none\"",
        ),
        ("\"measured_runs\": 3", "\"measured_runs\": 0"),
        (
            "\"official_r_version\": \"4.6.2\"",
            "\"official_r_version\": 462",
        ),
        (
            "\"official_r_version\": \"4.6.2\"",
            "\"official_r_version\": \"3.6.3\"",
        ),
        ("\"stem\": \"01_mandelbrot\"", "\"stem\": \"   \""),
        ("\"schema_version\": 1,", ""),
    ] {
        let mutated = r_json.replacen(from, to, 1);
        ensure(
            parse_release_target_report("mut.json", &mutated).is_err(),
            from,
        )?;
    }

    let empty_wls = r#"{"schema_version":1,"target_triple":"aarch64-apple-darwin","warmup_runs":1,"measured_runs":1,"opt_audit":{"unopt_elemental_kernels":1,"fused_elemental_kernels":1,"compact_range_zero_alloc":true,"cow_in_place_verified":true,"o0_kernel_loops":1,"o3_kernel_loops":1,"o3_simd_verified":true,"jit_fast_path_nanos":1},"workloads":[]}"#;
    ensure(
        parse_release_target_report("empty_wl.json", empty_wls).is_err(),
        "empty workloads array rejected",
    )
}

/// Verifies 7-platform Markdown matrix rendering and `release-report` happy-path aggregation.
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
            "/assets/rook-v0.0.2-{}-benchmarks.json",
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

    let full_sec = render_multi_platform_release_markdown("v0.0.2", &five_map);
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
        render_github_release_body("v0.0.2", &five_map)
            .contains("Prebuilt PGO + Fat-LTO Release Archives (`v0.0.2`)"),
        "GitHub release body rendered",
    )?;

    let cli_out = run_bench_cli_with_all_ports(
        &argv(&[
            "rook-bench",
            "release-report",
            "--tag",
            "v0.0.2",
            "--json-dir",
            "/assets",
            "--require-all-targets",
            "--markdown-out",
            "/out/BENCHMARKS-v0.0.2.md",
            "--release-body-out",
            "/out_body/release-body.md",
        ]),
        Path::new("/"),
        &ok_llvm,
        &env,
        (&fs, &runner, &clock),
    )?;
    ensure(
        cli_out.contains("aggregated 7 target(s) for 'v0.0.2'"),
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
    let mac_path = PathBuf::from("/assets/rook-v0.0.2-aarch64-apple-darwin-benchmarks.json");
    fs.put(&mac_path, &mac_json);

    let partial_args = ReleaseReportArgs {
        release_tag: "v0.0.2".to_owned(),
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
                    "v0.0.2",
                    "--require-all-targets",
                    "--markdown-out",
                    "/m.md",
                ]),
                Path::new("/"),
                &ok_llvm,
                &env,
                (&fs, &runner, &clock),
            )
            .is_err(),
        "RequireAllTargets rejects partial set & empty JSON list",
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
    let mac_path = PathBuf::from("/assets/rook-v0.0.2-aarch64-apple-darwin-benchmarks.json");
    let partial_args = ReleaseReportArgs {
        release_tag: "v0.0.2".to_owned(),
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

/// Covers `Wasm32WasiP1` (`wasmtime`) and `Wasm32UnknownV8` (`node`) execution & error paths.
#[test]
fn wasm_release_run_covers_wasmtime_and_node_v8_modes() -> RookResult<()> {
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
        run_release_benchmarks(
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
    let wasi_rep = run_release_benchmarks(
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
        run_release_benchmarks(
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
    let v8_rep = run_release_benchmarks(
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
        run_release_benchmarks(
            &v8_args,
            &ok_llvm,
            &tools_env,
            &fs_v8_err,
            &runner_x64,
            &clock,
        )
        .is_err(),
        "V8 harness write_bytes error propagates",
    )
}
