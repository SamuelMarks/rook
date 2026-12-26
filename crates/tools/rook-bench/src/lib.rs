// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R benchmark runner, `-O3` audit, and differential GNU R harness (`rook-bench`).
//!
//! Provides two complementary benchmark modes:
//! 1. **`rook-bench run-all`**: Offline evaluation of `benches/*.R` in `RSession` plus mechanical
//!    verification of `rook -O3` loop fusion, `O(1)` `CompactSeqDesc` ranges, single-owner `COW`
//!    in-place updates, and `<4 x double>` `no_na` `SIMD` vectorization.
//! 2. **`rook-bench compare`**: Head-to-head differential parity and `hyperfine` telemetry comparing
//!    `rook build -O2` and `rook build -O3` against the official GNU R `4.x` bytecode compiler
//!    (`compiler::cmpfile(..., options = list(optimize = 3L))` + `compiler::loadcmp(...)`),
//!    surgically updating the live Markdown table inside `BENCHMARKS.md`.

/// Command-line argument parser for `rook-bench` (`run-all` and `compare`).
pub mod cli;
/// Differential GNU R `4.x` vs. `rook` (`-O2` / `-O3`) parity and `hyperfine` runner.
pub mod compare;
/// Lossless 128-bit fixed-point `hyperfine` v1/v2 `JSON` telemetry parser.
pub mod json;
/// `GitHub`-Flavored Markdown comparison table formatter and surgical `BENCHMARKS.md` splicer.
pub mod markdown;
/// Pure-Rust `LLVM` `PGO` training and `.profraw` -> `.profdata` merge orchestrator.
pub mod pgo;
/// Hexagonal filesystem, subprocess, monotonic clock, and `PATH` discovery ports.
pub mod ports;
/// Hybrid self-contained + optional GNU R `4.x` per-target release benchmark runner.
pub mod release;
/// Strongly-typed `JSON` wire codec for per-target release benchmark reports.
pub mod release_codec;
/// Cross-platform 5-target release Markdown matrix & `GitHub` Release body generator.
pub mod release_markdown;
/// Strongly typed benchmark domain primitives and measurement records.
pub mod types;

pub use cli::parse_bench_cli;
pub use compare::{
    benchmark_subprocess_env, collect_filtered_workloads, probe_official_r_version,
    quote_hyperfine_path, run_comparative_benchmarks, verify_row_thresholds,
};
pub use json::{parse_hyperfine_json, parse_scaled_u64};
pub use markdown::{
    BENCHMARK_TABLE_END, BENCHMARK_TABLE_START, SpeedupVerdict, format_duration_ms, format_kib,
    format_mib, format_speed_ratio, format_speedup_verdict, render_benchmark_table,
    splice_benchmark_table, split_benchmark_table_markers, upsert_benchmark_table_in_markdown,
};
pub use pgo::{
    PgoTrainReport, collect_conformance_samples, discover_llvm_profdata,
    format_profdata_merge_failure, merge_pgo_profiles, run_pgo_training_corpus,
};
pub use ports::{
    BenchClockPort, BenchCommandOutput, BenchCommandSpec, BenchFsPort, BenchProcessPort,
    OsBenchProcessRunner, StdBenchClock, StdBenchFs, ToolDiscoveryEnv, resolve_relative_path,
};
pub use release::{
    RELEASE_BENCH_JSON_SCHEMA_VERSION, collect_multi_suite_workloads, compute_timing_stats,
    parse_release_target_report, probe_native_r4_arch, resolve_native_r_baseline,
    run_release_benchmarks, serialize_release_target_report,
};
pub use release_markdown::{
    aggregate_release_benchmark_reports, render_cross_platform_matrix_table,
    render_github_release_body, render_multi_platform_release_markdown,
    render_single_target_release_markdown,
};
pub use types::{
    BenchSubcommand, BenchmarkCliArgs, BenchmarkWorkloadRow, ByteCount, CompilerModeMetrics,
    DurationMicros, EvalSessionMetrics, GnuRRegressionPolicy, MeasuredRuns, NativeModeMetrics,
    O3MonotonicityPolicy, OptimizationAuditReport, PgoMergeArgs, PgoTrainArgs, ProcessExitStatus,
    RBaselinePolicy, RCompilerVersion, ReleasePlatform, ReleaseReportArgs, ReleaseRunArgs,
    ReleaseTargetBenchmarkReport, ReleaseTargetCompleteness, ReleaseWorkloadMetrics, SampleStats,
    TimingStats, WarmupRuns, WorkloadStem,
};

use rook_codegen::{
    AotCompiler, CodegenContext, ElementalKernelOp, JitEngine, JitExecOutcome, LlvmToolDriver,
    OptLevel, TargetConfig, lower_rir_to_mlir, print_mlir, run_mlir_passes,
};
use rook_core::{FileId, RDouble};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_hlrir::{optimize_hlrir, parse_hlrir, print_hlrir, verify_hlrir};
use rook_lit::{parse_lit_directives, verify_filecheck};
use rook_rir::{optimize_rir, parse_rir, verify_rir};
use rook_rt::{CompactSeqDesc, RefCountWord, RtHeap, VecData};
use rook_source::SymbolInterner;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// Clean-room two-stage `a + b * c` `HLRIR` module exercising elemental loop fusion.
pub const DEFAULT_FUSION_HLRIR: &str = r#"hlrir.module {
  hlrir.func #fn1 "fma_vec" -> !hlrir.tensor<double, len(8), no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1(%v1 : !hlrir.tensor<double, len(8), no_na, unclassed, borrowed>, %v2 : !hlrir.tensor<double, len(8), no_na, unclassed, borrowed>, %v3 : !hlrir.tensor<double, len(8), no_na, unclassed, borrowed>):
    %v4 : !hlrir.tensor<double, len(8), no_na, unclassed, unique> = hlrir.elemental (%v2, %v3) {
    ^bb2(%v5 : !hlrir.index):
      %v6 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v2[%v5]
      %v7 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v3[%v5]
      %v8 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith mul %v6, %v7
      hlrir.yield (%v8)
    }
    %v9 : !hlrir.tensor<double, len(8), no_na, unclassed, unique> = hlrir.elemental (%v1, %v4) {
    ^bb3(%v10 : !hlrir.index):
      %v11 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v1[%v10]
      %v12 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v4[%v10]
      %v13 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v11, %v12
      hlrir.yield (%v13)
    }
    hlrir.return %v9
  }
}"#;

/// Clean-room loop-carried `hlrir.subassign` module exercising single-owner `COW` elision.
pub const DEFAULT_COW_HLRIR: &str = r#"hlrir.module {
  hlrir.func #fn1 "fill_loop" -> !hlrir.tensor<int, len(4), no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1():
    %v1 : !hlrir.tensor<int, len(4), no_na, unclassed, unique> = hlrir.const_vec int [int 0L, int 0L, int 0L, int 0L]
    %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    %v3 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 4L
    %v4 : !hlrir.tensor<int, len(4), no_na, unclassed, shared> = hlrir.scf.for %v2 to %v3 iter_args(%v1) {
    ^bb2(%v5 : !hlrir.index, %v6 : !hlrir.tensor<int, len(4), no_na, unclassed, shared>):
      %v7 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 9L
      %v8 : !hlrir.tensor<int, len(4), no_na, unclassed, unique> = hlrir.subassign single %v6[%v7] <- %v7 in_place=false
      hlrir.yield (%v8)
    }
    hlrir.return %v4
  }
}"#;

/// Clean-room `no_na` `RIR` two-loop module exercising `-O0` vs `-O3` buffer fusion & SIMD vectorization.
pub const DEFAULT_SIMD_RIR: &str = r#"rir.module {
  rir.func #fn1 "simd_f64_fma" -> !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
  ^bb1(%v1 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v2 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v3 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>):
    %v4 : !rir.index = rir.vec_len %v1
    %v5 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec f64 len=%v4 no_na=true
    %v6 : !rir.index = rir.const_index 1
    %v12 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v6 to %v4 iter_args(%v5) {
    ^bb2(%v7 : !rir.index, %v8 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
      %v9 : !rir.f64 = rir.vec_load_unboxed %v1[%v7]
      %v10 : !rir.f64 = rir.vec_load_unboxed %v2[%v7]
      %v11 : !rir.f64 = rir.unboxed_arith mul %v9, %v10 checked_i32=false
      rir.vec_store_unboxed %v8[%v7] <- %v11
      rir.yield (%v8)
    }
    %v13 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec f64 len=%v4 no_na=true
    %v19 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v6 to %v4 iter_args(%v13) {
    ^bb3(%v14 : !rir.index, %v15 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
      %v16 : !rir.f64 = rir.vec_load_unboxed %v12[%v14]
      %v17 : !rir.f64 = rir.vec_load_unboxed %v3[%v14]
      %v18 : !rir.f64 = rir.unboxed_arith add %v16, %v17 checked_i32=false
      rir.vec_store_unboxed %v15[%v14] <- %v18
      rir.yield (%v15)
    }
    rir.return %v19
  }
}"#;

/// Execution timing and memory-copy metrics for a single `.R` benchmark script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchCaseReport {
    /// File stem of the `.R` benchmark script (e.g., `"01_mandelbrot"`).
    pub name: String,
    /// Wall-clock evaluation duration in microseconds.
    pub elapsed_micros: u128,
    /// Total `COW` vector/list/object copies recorded during benchmark execution.
    pub cow_copies: u64,
}

/// Complete report returned by [`run_benchmark_suite`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchSuiteSummary {
    /// Individual `.R` benchmark execution reports in deterministic sorted order.
    pub cases: Vec<BenchCaseReport>,
    /// Verified `-O0` vs `-O3` optimization and memory allocation reduction report.
    pub opt_audit: OptimizationAuditReport,
}

/// Collects all `.R` benchmark scripts inside `benches_dir` in deterministic sorted order.
///
/// # Arguments
/// * `benches_dir` - Directory containing `.R` benchmark files.
///
/// # Returns
/// Non-empty sorted vector of `.R` benchmark file paths.
///
/// # Errors
/// Returns [`RookError::Io`] if reading `benches_dir` fails, or [`RookError::ToolQualityGate`]
/// if `benches_dir` contains zero `.R` files.
pub fn collect_bench_files(benches_dir: &Path) -> RookResult<Vec<PathBuf>> {
    let mut entries: Vec<PathBuf> = fs::read_dir(benches_dir)
        .map_err(|e| RookError::io_with_path(benches_dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    let mut r_files = Vec::new();
    for path in entries {
        if path.extension().and_then(|s| s.to_str()) == Some("R") {
            r_files.push(path);
        }
    }
    ensure(
        !r_files.is_empty(),
        "no `.R` benchmark scripts found in benches directory",
    )?;
    Ok(r_files)
}

/// Executes a single `.R` benchmark file in a fresh [`RSession`] and verifies its `FileCheck` expectations.
///
/// # Arguments
/// * `path` - Path to the `.R` benchmark script.
///
/// # Returns
/// Populated [`BenchCaseReport`] with wall-clock timing and `COW` copy count.
///
/// # Errors
/// Propagates file I/O, `lit` directive, R evaluation, or `FileCheck` verification errors.
pub fn run_single_r_bench(path: &Path) -> RookResult<BenchCaseReport> {
    let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
    let spec = parse_lit_directives(path, &src)?;
    let mut session = RSession::default();
    let start = Instant::now();
    let _ = session.eval_source(FileId::MIN, &src)?;
    let elapsed_micros = start.elapsed().as_micros();
    let stdout = session.take_stdout();
    verify_filecheck(path, &spec.checks, &stdout)?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("bench")
        .to_owned();
    Ok(BenchCaseReport {
        name,
        elapsed_micros,
        cow_copies: session.vm.cow_copies,
    })
}

/// Parses, verifies, prints, optimizes, and reprints an `.hlrir` source module.
///
/// # Arguments
/// * `hlrir_src` - Textual `.hlrir` module source.
///
/// # Returns
/// `(raw_printed_hlrir, optimized_printed_hlrir)` pair.
///
/// # Errors
/// Propagates `HLRIR` parse, verification, optimization, or print errors.
pub fn parse_and_opt_hlrir_pair(hlrir_src: &str) -> RookResult<(String, String)> {
    let mut interner = SymbolInterner::new();
    parse_hlrir(hlrir_src, &mut interner)
        .and_then(verify_hlrir)
        .and_then(|raw| {
            print_hlrir(raw.inner(), &interner).and_then(|raw_txt| {
                optimize_hlrir(raw).and_then(|opt| {
                    print_hlrir(opt.inner(), &interner).map(|opt_txt| (raw_txt, opt_txt))
                })
            })
        })
}

/// Verifies `-O0` vs `-O3` MLIR loop fusion, SIMD vectorization, AOT `.s`, and `JitEngine` fast-path.
///
/// # Arguments
/// * `simd_rir` - Multi-loop `no_na` `.rir` module text.
/// * `heap` - Mutable [`RtHeap`] used by [`JitEngine`].
/// * `llvm_driver` - Toolchain backend for native `-O3` assembly emission.
///
/// # Returns
/// `(o0_kernel_loops, o3_kernel_loops, o3_simd_verified, jit_fast_path_nanos)`.
///
/// # Errors
/// Propagates `RIR` parse/verify, codegen, `AOT` assembly, or SIMD invariant errors.
fn audit_o3_codegen_and_jit(
    simd_rir: &str,
    heap: &mut RtHeap,
    llvm_driver: &dyn LlvmToolDriver,
) -> RookResult<(usize, usize, bool, u128)> {
    let mut interner = SymbolInterner::new();
    let opt_rir = parse_rir(simd_rir, &mut interner)
        .and_then(verify_rir)
        .and_then(optimize_rir)?;

    let (o0_mlir_txt, (o3_mlir_txt, o3_llvm_ir, o3_asm, jit_fast_path_ok, jit_fast_path_nanos)) =
        CodegenContext::new(TargetConfig::host(), OptLevel::O0)
            .and_then(|ctx_o0| {
                lower_rir_to_mlir(&ctx_o0, &opt_rir, &interner)
                    .and_then(|m| run_mlir_passes(&ctx_o0, &m))
                    .map(|opt_m| print_mlir(&opt_m))
            })
            .and_then(|o0_txt| {
                CodegenContext::new(TargetConfig::host(), OptLevel::O3).and_then(|ctx_o3| {
                    lower_rir_to_mlir(&ctx_o3, &opt_rir, &interner)
                        .and_then(|m| run_mlir_passes(&ctx_o3, &m))
                        .and_then(|opt_m3| {
                            let o3_txt = print_mlir(&opt_m3);
                            let ll_and_asm = {
                                let aot = AotCompiler::new(&ctx_o3, llvm_driver);
                                aot.emit_llvm_ir(&opt_m3)
                                    .and_then(|ll| aot.emit_assembly(&opt_m3).map(|asm| (ll, asm)))
                            };
                            ll_and_asm.and_then(|(ll, asm)| {
                                let mut jit = JitEngine::new(ctx_o3);
                                jit.compile_module(&opt_rir, &interner, heap).map(|unit| {
                                    let data: Vec<RDouble> = (0_u16..256_u16)
                                        .map(|i| RDouble::from_f64(f64::from(i) * 0.5))
                                        .collect();
                                    let (_, va) = heap.alloc_vec(VecData::Double(data.clone()));
                                    let (_, vb) = heap.alloc_vec(VecData::Double(data.clone()));
                                    let (_, vc) = heap.alloc_vec(VecData::Double(data));
                                    let t0 = Instant::now();
                                    let mut fast_ok = true;
                                    for _ in 0_u8..16_u8 {
                                        let out = jit.execute_simd_elemental(
                                            &unit,
                                            ElementalKernelOp::Fma,
                                            &[va, vb, vc],
                                            heap,
                                        );
                                        fast_ok &= matches!(out, JitExecOutcome::FastPath(_));
                                    }
                                    let nanos = t0.elapsed().as_nanos().max(1);
                                    (o0_txt, (o3_txt, ll, asm, fast_ok, nanos))
                                })
                            })
                        })
                })
            })?;

    let o0_kernel_loops = o0_mlir_txt
        .matches("linalg.generic")
        .count()
        .saturating_add(o0_mlir_txt.matches("scf.for.simd").count());
    let o3_kernel_loops = o3_mlir_txt
        .matches("linalg.generic")
        .count()
        .saturating_add(o3_mlir_txt.matches("scf.for.simd").count());
    let o3_simd_verified = [
        !o0_mlir_txt.contains("vector<4xf64>"),
        o3_mlir_txt.contains("vector<4xf64>"),
        o3_llvm_ir.contains("<4 x double>"),
        !o3_asm.trim().is_empty(),
        o3_kernel_loops < o0_kernel_loops,
        jit_fast_path_ok,
    ]
    .into_iter()
    .all(core::convert::identity);
    ensure(
        o3_simd_verified,
        "expected -O3 to fuse elementwise loops, emit <4 x double> SIMD, and execute JIT fast path",
    )?;
    Ok((
        o0_kernel_loops,
        o3_kernel_loops,
        o3_simd_verified,
        jit_fast_path_nanos,
    ))
}

/// Verifies `-O0` vs `-O3` elemental fusion, `O(1)` compact ranges, `COW` in-place elision,
/// MLIR/LLVM SIMD vectorization, AOT assembly emission, and `JitEngine` `no_na` fast-path execution
/// on explicit IR inputs.
///
/// # Arguments
/// * `fusion_hlrir` - Multi-elemental `.hlrir` module text to test loop fusion.
/// * `cow_hlrir` - Loop-carried `subassign` `.hlrir` module text to test `COW` elision.
/// * `simd_rir` - Multi-loop `no_na` `.rir` module text to test `-O0` vs `-O3` fusion & SIMD.
/// * `llvm_driver` - Toolchain backend for native `-O3` assembly emission.
///
/// # Returns
/// Verified [`OptimizationAuditReport`].
///
/// # Errors
/// Propagates IR parse/verify, codegen, `AOT` assembly, or invariant check errors.
pub fn verify_o3_optimizations_with_inputs(
    fusion_hlrir: &str,
    cow_hlrir: &str,
    simd_rir: &str,
    llvm_driver: &dyn LlvmToolDriver,
) -> RookResult<OptimizationAuditReport> {
    // 1. Elemental loop fusion (`hlrir.elemental` count reduced & intermediate vector eliminated).
    let (raw_fusion_txt, opt_fusion_txt) = parse_and_opt_hlrir_pair(fusion_hlrir)?;
    let unopt_elemental_kernels = raw_fusion_txt.matches("= hlrir.elemental").count();
    let fused_elemental_kernels = opt_fusion_txt.matches("= hlrir.elemental").count();
    let fusion_ok = [
        fused_elemental_kernels > 0,
        fused_elemental_kernels < unopt_elemental_kernels,
    ]
    .into_iter()
    .all(core::convert::identity);
    ensure(
        fusion_ok,
        "expected HLRIR elemental fusion to reduce elemental kernel count",
    )?;

    // 2. COW in-place subassignment across loop-carried SSA `iter_args`.
    let (raw_cow_txt, opt_cow_txt) = parse_and_opt_hlrir_pair(cow_hlrir)?;
    let cow_in_place_verified = [
        raw_cow_txt.contains("in_place=false"),
        opt_cow_txt.contains("in_place=true"),
    ]
    .into_iter()
    .all(core::convert::identity);
    ensure(
        cow_in_place_verified,
        "expected HLRIR COW elision pass to rewrite loop subassign to in_place=true",
    )?;

    // 3. Zero-allocation O(1) compact ranges on `RtHeap`.
    let mut heap = RtHeap::new();
    let seq_desc = CompactSeqDesc {
        start: 1,
        step: 1,
        len: 100_000_000,
        refcount: RefCountWord::UNIQUE,
    };
    let closed_sum = seq_desc.sum_f64();
    let (_, seq_sexp) = heap.alloc_seq(seq_desc);
    let compact_range_zero_alloc = [
        heap.vecs.is_empty(),
        RtHeap::is_compact_seq(seq_sexp),
        closed_sum == RDouble::from_f64(5_000_000_050_000_000.0),
    ]
    .into_iter()
    .all(core::convert::identity);

    // 4. `-O0` vs `-O3` MLIR kernel loop reduction, SIMD vectorization, AOT `.s`, and JIT fast-path.
    let (o0_kernel_loops, o3_kernel_loops, o3_simd_verified, jit_fast_path_nanos) =
        audit_o3_codegen_and_jit(simd_rir, &mut heap, llvm_driver)?;

    Ok(OptimizationAuditReport {
        unopt_elemental_kernels,
        fused_elemental_kernels,
        compact_range_zero_alloc,
        cow_in_place_verified,
        o0_kernel_loops,
        o3_kernel_loops,
        o3_simd_verified,
        jit_fast_path_nanos,
    })
}

/// Runs [`verify_o3_optimizations_with_inputs`] on the canonical built-in `HLRIR` / `RIR` kernels.
///
/// # Arguments
/// * `llvm_driver` - Toolchain backend for native `-O3` assembly emission.
///
/// # Returns
/// Verified [`OptimizationAuditReport`].
///
/// # Errors
/// Propagates any IR, codegen, or optimization audit failure.
pub fn verify_o3_optimizations(
    llvm_driver: &dyn LlvmToolDriver,
) -> RookResult<OptimizationAuditReport> {
    verify_o3_optimizations_with_inputs(
        DEFAULT_FUSION_HLRIR,
        DEFAULT_COW_HLRIR,
        DEFAULT_SIMD_RIR,
        llvm_driver,
    )
}

/// Executes all `.R` benchmarks under `workspace_root/benches` plus the `-O0` vs `-O3` audit.
///
/// # Arguments
/// * `workspace_root` - Root directory of the `rook` workspace containing `benches/`.
/// * `llvm_driver` - Toolchain backend for native `-O3` assembly emission.
///
/// # Returns
/// Complete [`BenchSuiteSummary`].
///
/// # Errors
/// Propagates file discovery, R benchmark evaluation, `FileCheck`, or `-O3` audit errors.
pub fn run_benchmark_suite(
    workspace_root: &Path,
    llvm_driver: &dyn LlvmToolDriver,
) -> RookResult<BenchSuiteSummary> {
    let files = collect_bench_files(&workspace_root.join("benches"))?;
    let mut cases = Vec::with_capacity(files.len());
    for path in &files {
        cases.push(run_single_r_bench(path)?);
    }
    let opt_audit = verify_o3_optimizations(llvm_driver)?;
    Ok(BenchSuiteSummary { cases, opt_audit })
}

/// Parses CLI arguments and executes against all injected hexagonal ports (including `clock`).
///
/// # Arguments
/// * `args` - Raw CLI arguments including `argv[0]`.
/// * `default_root` - Default workspace root when omitted on the CLI.
/// * `llvm_driver` - Toolchain backend used by `run-all` and `release-run` `-O3` audits.
/// * `env` - [`ToolDiscoveryEnv`] used for binary lookup.
/// * `ports` - `(fs, runner, clock)` filesystem, subprocess, and monotonic clock implementations.
///
/// # Returns
/// Formatted summary text for the completed subcommand.
///
/// # Errors
/// Propagates CLI validation, suite execution, parity mismatch, I/O, `PGO`, or `hyperfine` errors.
pub fn run_bench_cli_with_all_ports(
    args: &[String],
    default_root: &Path,
    llvm_driver: &dyn LlvmToolDriver,
    env: &ToolDiscoveryEnv,
    ports: (&dyn BenchFsPort, &dyn BenchProcessPort, &dyn BenchClockPort),
) -> RookResult<String> {
    let (fs, runner, clock) = ports;
    match parse_bench_cli(args, default_root)? {
        BenchSubcommand::RunAll { workspace_root } => {
            let summary = run_benchmark_suite(&workspace_root, llvm_driver)?;
            Ok(format!(
                "rook-bench ok: {} R benchmarks passed; elemental fusion {}->{}, loops {}->{}, compact_o1={}, cow_inplace={}, o3_simd={}",
                summary.cases.len(),
                summary.opt_audit.unopt_elemental_kernels,
                summary.opt_audit.fused_elemental_kernels,
                summary.opt_audit.o0_kernel_loops,
                summary.opt_audit.o3_kernel_loops,
                summary.opt_audit.compact_range_zero_alloc,
                summary.opt_audit.cow_in_place_verified,
                summary.opt_audit.o3_simd_verified,
            ))
        }
        BenchSubcommand::Compare(cmp_args) => {
            run_comparative_benchmarks(&cmp_args, env, fs, runner)
        }
        BenchSubcommand::PgoTrain(train_args) => {
            let report = run_pgo_training_corpus(&train_args, Path::new("rustc"), env, fs, runner)?;
            Ok(format!(
                "rook-bench pgo-train ok: {} bench workloads, {} conformance samples, {} commands, {} .profraw shards",
                report.bench_workloads,
                report.conformance_workloads,
                report.commands_executed,
                report.profraw_count,
            ))
        }
        BenchSubcommand::PgoMerge(merge_args) => {
            let size = merge_pgo_profiles(&merge_args, Path::new("rustc"), env, fs, runner)?;
            Ok(format!(
                "rook-bench pgo-merge ok: wrote {} bytes to '{}'",
                size.bytes(),
                merge_args.merged_out.display(),
            ))
        }
        BenchSubcommand::ReleaseRun(rel_args) => {
            let report = run_release_benchmarks(&rel_args, llvm_driver, env, fs, runner, clock)?;
            let r_label = report
                .official_r_version
                .as_ref()
                .map_or("self-contained", RCompilerVersion::as_str);
            Ok(format!(
                "rook-bench release-run ok: {} ({}) — {} workloads (GNU R: {}), wrote '{}'",
                report.platform.display_name(),
                report.platform.target_triple(),
                report.workloads.len(),
                r_label,
                rel_args.json_out.display(),
            ))
        }
        BenchSubcommand::ReleaseReport(rep_args) => {
            let reports = aggregate_release_benchmark_reports(&rep_args, fs)?;
            let matrix = render_cross_platform_matrix_table(&reports);
            Ok(format!(
                "rook-bench release-report ok: aggregated {} target(s) for '{}' -> '{}'\n\n{matrix}",
                reports.len(),
                rep_args.release_tag,
                rep_args.markdown_out.display(),
            ))
        }
    }
}

/// Parses CLI arguments (`run-all`, `compare`, `pgo-*`, or `release-*`) and executes against
/// injected filesystem/process ports and the host monotonic clock.
///
/// # Arguments
/// * `args` - Raw CLI arguments including `argv[0]`.
/// * `default_root` - Default workspace root when omitted on the CLI.
/// * `llvm_driver` - Toolchain backend used by `run-all` and `release-run` `-O3` assembly verification.
/// * `env` - [`ToolDiscoveryEnv`] used for binary lookup.
/// * `fs` - [`BenchFsPort`] filesystem implementation.
/// * `runner` - [`BenchProcessPort`] subprocess implementation.
///
/// # Returns
/// Formatted summary text for the completed subcommand.
///
/// # Errors
/// Propagates CLI validation, suite execution, parity mismatch, I/O, or `hyperfine` errors.
pub fn run_bench_cli_with_ports(
    args: &[String],
    default_root: &Path,
    llvm_driver: &dyn LlvmToolDriver,
    env: &ToolDiscoveryEnv,
    fs: &dyn BenchFsPort,
    runner: &dyn BenchProcessPort,
) -> RookResult<String> {
    let clock = StdBenchClock::default();
    run_bench_cli_with_all_ports(args, default_root, llvm_driver, env, (fs, runner, &clock))
}

/// Parses CLI arguments (`run-all` or `compare`) and executes against host OS ports.
///
/// # Arguments
/// * `args` - Raw CLI arguments including `argv[0]`.
/// * `default_root` - Default workspace root when `[workspace_root]` is omitted.
/// * `llvm_driver` - Toolchain backend implementation.
///
/// # Returns
/// Formatted summary line describing passed benchmarks or comparative table updates.
///
/// # Errors
/// Returns [`RookError`] on invalid CLI usage or propagates suite failures.
pub fn run_bench_cli(
    args: &[String],
    default_root: &Path,
    llvm_driver: &dyn LlvmToolDriver,
) -> RookResult<String> {
    let env = ToolDiscoveryEnv::from_host_path();
    run_bench_cli_with_ports(
        args,
        default_root,
        llvm_driver,
        &env,
        &StdBenchFs,
        &OsBenchProcessRunner,
    )
}

/// Top-level CLI entrypoint converting [`run_bench_cli`] into [`ExitCode`].
///
/// # Arguments
/// * `args` - Raw CLI arguments including `argv[0]`.
/// * `default_root` - Fallback workspace root directory.
/// * `llvm_driver` - Toolchain backend implementation.
///
/// # Returns
/// [`ExitCode::SUCCESS`] on `Ok`, or [`ExitCode::FAILURE`] on `Err`.
pub fn bench_exit_code(
    args: &[String],
    default_root: &Path,
    llvm_driver: &dyn LlvmToolDriver,
) -> ExitCode {
    match run_bench_cli(args, default_root, llvm_driver) {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
