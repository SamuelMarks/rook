// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed `JSON` wire codec for per-target release benchmark reports (`rook-bench::release_codec`).
//!
//! Replaces dynamic `serde_json::Value` trees with strongly-typed `serde::Deserialize` records and
//! deterministic lossless integer `JSON` serialization.

use crate::types::{
    ByteCount, DurationMicros, EvalSessionMetrics, MeasuredRuns, NativeModeMetrics,
    OptimizationAuditReport, RCompilerVersion, ReleasePlatform, ReleaseTargetBenchmarkReport,
    ReleaseWorkloadMetrics, TimingStats, WarmupRuns, WorkloadStem,
};
use rook_error::{RookError, RookResult};
use serde::Deserialize;
use std::path::Path;

/// Schema version integer embedded in `rook-bench release-run` `JSON` reports.
pub const RELEASE_BENCH_JSON_SCHEMA_VERSION: u64 = 1;

/// Strongly-typed wire representation of a `rook-bench release-run` `JSON` document.
#[derive(Deserialize)]
struct ReleaseReportWire {
    /// Wire schema version (`RELEASE_BENCH_JSON_SCHEMA_VERSION`).
    schema_version: u64,
    /// Target triple string (`"aarch64-apple-darwin"`, etc.).
    target_triple: String,
    /// Warmup iterations executed per workload.
    warmup_runs: u64,
    /// Timed iterations executed per workload (`>= 1`).
    measured_runs: u64,
    /// Optional official GNU R `4.x` version string.
    #[serde(default)]
    official_r_version: Option<String>,
    /// `-O3` optimization audit counters.
    opt_audit: OptAuditWire,
    /// Measured benchmark workload entries (`>= 1`).
    workloads: Vec<WorkloadWire>,
}

/// Strongly-typed wire representation of `"opt_audit"`.
#[derive(Deserialize)]
struct OptAuditWire {
    /// Unoptimized HLRIR elemental kernel count.
    unopt_elemental_kernels: u64,
    /// Fused `-O3` HLRIR elemental kernel count.
    fused_elemental_kernels: u64,
    /// Whether `1:N` `CompactSeqDesc` zero-allocation range lowering succeeded.
    compact_range_zero_alloc: bool,
    /// Whether single-owner COW in-place buffer reuse succeeded.
    cow_in_place_verified: bool,
    /// `-O0` MLIR kernel loop count.
    o0_kernel_loops: u64,
    /// `-O3` MLIR kernel loop count.
    o3_kernel_loops: u64,
    /// Whether `<4 x double>` / `v128` SIMD vectorization succeeded.
    o3_simd_verified: bool,
    /// JIT scalar fast-path execution latency in nanoseconds.
    jit_fast_path_nanos: u64,
}

/// Strongly-typed wire representation of one element in `"workloads"`.
#[derive(Deserialize)]
struct WorkloadWire {
    /// Canonical benchmark workload stem.
    stem: String,
    /// In-process `RSession` evaluation metrics.
    eval_session: EvalSessionWire,
    /// `rook build -O2` native/WASM metrics.
    rook_o2: NativeModeWire,
    /// `rook build -O3` native/WASM metrics.
    rook_o3: NativeModeWire,
    /// Optional official GNU R `4.x` `cmpfile`/`loadcmp` metrics.
    #[serde(default)]
    official_r: Option<NativeModeWire>,
}

/// Strongly-typed wire representation of `"eval_session"`.
#[derive(Deserialize)]
struct EvalSessionWire {
    /// Median execution microseconds.
    median_micros: u64,
    /// Sample standard deviation microseconds.
    stddev_micros: u64,
    /// Copy-on-write vector copies observed.
    cow_copies: u64,
}

/// Strongly-typed wire representation of `"rook_o2"`, `"rook_o3"`, or `"official_r"`.
#[derive(Deserialize)]
struct NativeModeWire {
    /// Median compile time in microseconds.
    compile_median_micros: u64,
    /// Compile time standard deviation in microseconds.
    compile_stddev_micros: u64,
    /// Median execution time in microseconds.
    run_median_micros: u64,
    /// Execution time standard deviation in microseconds.
    run_stddev_micros: u64,
    /// Compiled artifact size in bytes.
    artifact_bytes: u64,
}

impl NativeModeWire {
    /// Converts wire counters into domain [`NativeModeMetrics`].
    ///
    /// # Returns
    /// Validated [`NativeModeMetrics`].
    const fn into_domain(self) -> NativeModeMetrics {
        NativeModeMetrics {
            compile: TimingStats {
                median: DurationMicros::from_micros(self.compile_median_micros),
                stddev: DurationMicros::from_micros(self.compile_stddev_micros),
            },
            execution: TimingStats {
                median: DurationMicros::from_micros(self.run_median_micros),
                stddev: DurationMicros::from_micros(self.run_stddev_micros),
            },
            artifact_size: ByteCount::from_bytes(self.artifact_bytes),
        }
    }
}

/// Appends JSON-escaped characters of `s` into `out`.
///
/// # Arguments
/// * `out` - Destination JSON string buffer.
/// * `s` - Raw UTF-8 string slice (ASCII identifier/version/triple tokens in benchmark reports).
fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        if ch == '"' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
}

/// Appends an indented `"key": <u64>` JSON property line into `out`.
///
/// # Arguments
/// * `out` - Destination JSON string buffer.
/// * `indent` - Leading indentation spaces.
/// * `key` - JSON property name.
/// * `value` - Unsigned integer value.
/// * `trailing_comma` - Whether to append `,` before `\n`.
fn push_u64_prop(out: &mut String, indent: &str, key: &str, value: u64, trailing_comma: bool) {
    out.push_str(indent);
    out.push('"');
    out.push_str(key);
    out.push_str("\": ");
    out.push_str(&value.to_string());
    if trailing_comma {
        out.push(',');
    }
    out.push('\n');
}

/// Appends an indented `"key": <bool>,` JSON property line into `out`.
///
/// # Arguments
/// * `out` - Destination JSON string buffer.
/// * `indent` - Leading indentation spaces.
/// * `key` - JSON property name.
/// * `value` - Boolean value (`true` or `false`).
fn push_bool_prop(out: &mut String, indent: &str, key: &str, value: bool) {
    out.push_str(indent);
    out.push('"');
    out.push_str(key);
    out.push_str("\": ");
    out.push_str(if value { "true,\n" } else { "false,\n" });
}

/// Formats a [`NativeModeMetrics`] record as an indented JSON object into `out`.
///
/// # Arguments
/// * `out` - Destination JSON string buffer.
/// * `mode` - [`NativeModeMetrics`] to format.
fn push_native_mode_json(out: &mut String, mode: NativeModeMetrics) {
    out.push_str("{\n");
    push_u64_prop(
        out,
        "        ",
        "artifact_bytes",
        mode.artifact_size.bytes(),
        true,
    );
    push_u64_prop(
        out,
        "        ",
        "compile_median_micros",
        mode.compile.median.micros(),
        true,
    );
    push_u64_prop(
        out,
        "        ",
        "compile_stddev_micros",
        mode.compile.stddev.micros(),
        true,
    );
    push_u64_prop(
        out,
        "        ",
        "run_median_micros",
        mode.execution.median.micros(),
        true,
    );
    push_u64_prop(
        out,
        "        ",
        "run_stddev_micros",
        mode.execution.stddev.micros(),
        false,
    );
    out.push_str("      }");
}

/// Formats the `"opt_audit"` JSON object block of `report` into `out`.
///
/// # Arguments
/// * `out` - Destination JSON string buffer.
/// * `audit` - [`OptimizationAuditReport`] to format.
fn push_opt_audit_json(out: &mut String, audit: &OptimizationAuditReport) {
    let jit_nanos = u64::try_from(audit.jit_fast_path_nanos).unwrap_or(u64::MAX);
    let unopt_k = u64::try_from(audit.unopt_elemental_kernels).unwrap_or(u64::MAX);
    let fused_k = u64::try_from(audit.fused_elemental_kernels).unwrap_or(u64::MAX);
    let o0_loops = u64::try_from(audit.o0_kernel_loops).unwrap_or(u64::MAX);
    let o3_loops = u64::try_from(audit.o3_kernel_loops).unwrap_or(u64::MAX);

    out.push_str(",\n  \"opt_audit\": {\n");
    push_bool_prop(
        out,
        "    ",
        "compact_range_zero_alloc",
        audit.compact_range_zero_alloc,
    );
    push_bool_prop(
        out,
        "    ",
        "cow_in_place_verified",
        audit.cow_in_place_verified,
    );
    push_u64_prop(out, "    ", "fused_elemental_kernels", fused_k, true);
    push_u64_prop(out, "    ", "jit_fast_path_nanos", jit_nanos, true);
    push_u64_prop(out, "    ", "o0_kernel_loops", o0_loops, true);
    push_u64_prop(out, "    ", "o3_kernel_loops", o3_loops, true);
    push_bool_prop(out, "    ", "o3_simd_verified", audit.o3_simd_verified);
    push_u64_prop(out, "    ", "unopt_elemental_kernels", unopt_k, false);
    out.push_str("  },\n");
}

/// Formats one [`ReleaseWorkloadMetrics`] element of `"workloads"` into `out`.
///
/// # Arguments
/// * `out` - Destination JSON string buffer.
/// * `row` - [`ReleaseWorkloadMetrics`] record to format.
fn push_workload_json(out: &mut String, row: &ReleaseWorkloadMetrics) {
    out.push_str("    {\n      \"eval_session\": {\n");
    push_u64_prop(
        out,
        "        ",
        "cow_copies",
        row.eval_session.cow_copies,
        true,
    );
    push_u64_prop(
        out,
        "        ",
        "median_micros",
        row.eval_session.timing.median.micros(),
        true,
    );
    push_u64_prop(
        out,
        "        ",
        "stddev_micros",
        row.eval_session.timing.stddev.micros(),
        false,
    );
    out.push_str("      },\n      \"official_r\": ");
    match row.official_r {
        Some(r_mode) => push_native_mode_json(out, r_mode),
        None => out.push_str("null"),
    }
    out.push_str(",\n      \"rook_o2\": ");
    push_native_mode_json(out, row.rook_o2);
    out.push_str(",\n      \"rook_o3\": ");
    push_native_mode_json(out, row.rook_o3);
    out.push_str(",\n      \"stem\": ");
    push_json_str(out, row.stem.as_str());
    out.push_str("\n    }");
}

/// Serializes a [`ReleaseTargetBenchmarkReport`] into pretty-printed `JSON` text without `serde_json::Value`.
///
/// # Arguments
/// * `report` - Completed per-target benchmark report.
///
/// # Returns
/// Deterministic pretty-printed UTF-8 `JSON` document ending with `\n`.
#[must_use]
pub fn serialize_release_target_report(report: &ReleaseTargetBenchmarkReport) -> String {
    let mut out = String::with_capacity(1024);
    out.push_str("{\n");
    push_u64_prop(
        &mut out,
        "  ",
        "measured_runs",
        u64::from(report.measured_runs.count()),
        true,
    );
    out.push_str("  \"official_r_version\": ");
    match &report.official_r_version {
        Some(ver) => push_json_str(&mut out, ver.as_str()),
        None => out.push_str("null"),
    }
    push_opt_audit_json(&mut out, &report.opt_audit);
    out.push_str("  \"platform_name\": ");
    push_json_str(&mut out, report.platform.display_name());
    out.push_str(",\n");
    push_u64_prop(
        &mut out,
        "  ",
        "schema_version",
        RELEASE_BENCH_JSON_SCHEMA_VERSION,
        true,
    );
    out.push_str("  \"target_triple\": ");
    push_json_str(&mut out, report.platform.target_triple());
    out.push_str(",\n");
    push_u64_prop(
        &mut out,
        "  ",
        "warmup_runs",
        u64::from(report.warmup_runs.count()),
        true,
    );
    out.push_str("  \"workloads\": [\n");

    for (idx, row) in report.workloads.iter().enumerate() {
        if idx > 0 {
            out.push_str(",\n");
        }
        push_workload_json(&mut out, row);
    }
    out.push_str("\n  ]\n}\n");
    out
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
    let wire: ReleaseReportWire =
        serde_json::from_str(json_text).map_err(|err| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: err.to_string(),
        })?;

    if wire.schema_version != RELEASE_BENCH_JSON_SCHEMA_VERSION {
        return Err(RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!(
                "unsupported release benchmark schema_version {} (expected {RELEASE_BENCH_JSON_SCHEMA_VERSION})",
                wire.schema_version
            ),
        });
    }

    let platform = ReleasePlatform::from_target_triple(&wire.target_triple)?;
    let warmup_runs = WarmupRuns::new(u32::try_from(wire.warmup_runs).unwrap_or(u32::MAX));
    let measured_runs =
        MeasuredRuns::try_new(u32::try_from(wire.measured_runs).unwrap_or(u32::MAX))?;

    let official_r_version = match wire.official_r_version {
        Some(ver_str) => Some(RCompilerVersion::parse_official_r4(
            &ver_str,
            Path::new(context),
        )?),
        None => None,
    };

    if wire.workloads.is_empty() {
        return Err(RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: "'workloads' array must not be empty".to_owned(),
        });
    }

    let opt_audit = OptimizationAuditReport {
        unopt_elemental_kernels: usize::try_from(wire.opt_audit.unopt_elemental_kernels)
            .unwrap_or(usize::MAX),
        fused_elemental_kernels: usize::try_from(wire.opt_audit.fused_elemental_kernels)
            .unwrap_or(usize::MAX),
        compact_range_zero_alloc: wire.opt_audit.compact_range_zero_alloc,
        cow_in_place_verified: wire.opt_audit.cow_in_place_verified,
        o0_kernel_loops: usize::try_from(wire.opt_audit.o0_kernel_loops).unwrap_or(usize::MAX),
        o3_kernel_loops: usize::try_from(wire.opt_audit.o3_kernel_loops).unwrap_or(usize::MAX),
        o3_simd_verified: wire.opt_audit.o3_simd_verified,
        jit_fast_path_nanos: u128::from(wire.opt_audit.jit_fast_path_nanos),
    };

    let mut workloads = Vec::with_capacity(wire.workloads.len());
    for item in wire.workloads {
        let stem = WorkloadStem::try_new(&item.stem)?;
        let eval_session = EvalSessionMetrics {
            timing: TimingStats {
                median: DurationMicros::from_micros(item.eval_session.median_micros),
                stddev: DurationMicros::from_micros(item.eval_session.stddev_micros),
            },
            cow_copies: item.eval_session.cow_copies,
        };
        workloads.push(ReleaseWorkloadMetrics {
            stem,
            eval_session,
            rook_o2: item.rook_o2.into_domain(),
            rook_o3: item.rook_o3.into_domain(),
            official_r: item.official_r.map(NativeModeWire::into_domain),
        });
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
