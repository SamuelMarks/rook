// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cross-platform release Markdown matrix and `GitHub` Release body renderer (`rook-bench::release_markdown`).
//!
//! Aggregates `JSON` reports from `Windows x86_64`, `Windows ARM64`, `macOS aarch64`,
//! `Linux x86_64`, `Linux aarch64`, `WASM32 WASI SIMD128 (Wasmtime)`, and
//! `WASM32 Browser/ESM SIMD128 (V8)` into unified `GitHub`-Flavored Markdown tables.

use crate::markdown::{format_duration_ms, format_kib, format_speedup_verdict};
use crate::ports::BenchFsPort;
use crate::release::{ensure_parent_dir, parse_release_target_report};
use crate::types::{
    ByteCount, DurationMicros, OptimizationAuditReport, ReleasePlatform, ReleaseReportArgs,
    ReleaseTargetBenchmarkReport, ReleaseTargetCompleteness, ReleaseWorkloadMetrics,
};
use core::fmt::Write as _;
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Aggregated column totals for one [`ReleasePlatform`] across its measured workloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TargetTotals {
    /// Sum of `RSession` median evaluation durations.
    eval_sum: DurationMicros,
    /// Sum of `RSession` `COW` copy counts across all workloads.
    cow_sum: u64,
    /// Sum of `rook -O2` execution medians.
    o2_run_sum: DurationMicros,
    /// Sum of `rook -O3` execution medians.
    o3_run_sum: DurationMicros,
    /// Sum of official GNU R execution medians when every workload has an R baseline.
    r_run_sum: Option<DurationMicros>,
    /// Sum of `rook -O2` warm compile medians.
    o2_cmp_sum: DurationMicros,
    /// Sum of `rook -O3` warm compile medians.
    o3_cmp_sum: DurationMicros,
    /// Sum of official GNU R warm compile medians when every workload has an R baseline.
    r_cmp_sum: Option<DurationMicros>,
    /// Average `rook -O2` executable size.
    avg_o2_size: ByteCount,
    /// Average `rook -O3` executable size.
    avg_o3_size: ByteCount,
    /// Average `.Rc` bytecode size when every workload has an R baseline.
    avg_r_size: Option<ByteCount>,
}

/// Computes aggregated duration sums and average artifact sizes across `workloads`.
///
/// # Arguments
/// * `workloads` - Per-workload telemetry slice from a [`ReleaseTargetBenchmarkReport`].
///
/// # Returns
/// Computed [`TargetTotals`].
#[must_use]
fn compute_target_totals(workloads: &[ReleaseWorkloadMetrics]) -> TargetTotals {
    let mut eval_sum = DurationMicros::from_micros(0);
    let mut cow_sum: u64 = 0;
    let mut o2_run_sum = DurationMicros::from_micros(0);
    let mut o3_run_sum = DurationMicros::from_micros(0);
    let mut o2_cmp_sum = DurationMicros::from_micros(0);
    let mut o3_cmp_sum = DurationMicros::from_micros(0);
    let mut o2_size_sum = ByteCount::from_bytes(0);
    let mut o3_size_sum = ByteCount::from_bytes(0);

    let mut all_have_r = !workloads.is_empty();
    let mut r_run_acc = DurationMicros::from_micros(0);
    let mut r_cmp_acc = DurationMicros::from_micros(0);
    let mut r_size_acc = ByteCount::from_bytes(0);

    for row in workloads {
        eval_sum = eval_sum.saturating_add(row.eval_session.timing.median);
        cow_sum = cow_sum.saturating_add(row.eval_session.cow_copies);
        o2_run_sum = o2_run_sum.saturating_add(row.rook_o2.execution.median);
        o3_run_sum = o3_run_sum.saturating_add(row.rook_o3.execution.median);
        o2_cmp_sum = o2_cmp_sum.saturating_add(row.rook_o2.compile.median);
        o3_cmp_sum = o3_cmp_sum.saturating_add(row.rook_o3.compile.median);
        o2_size_sum = o2_size_sum.saturating_add(row.rook_o2.artifact_size);
        o3_size_sum = o3_size_sum.saturating_add(row.rook_o3.artifact_size);

        if let Some(r_mode) = row.official_r {
            r_run_acc = r_run_acc.saturating_add(r_mode.execution.median);
            r_cmp_acc = r_cmp_acc.saturating_add(r_mode.compile.median);
            r_size_acc = r_size_acc.saturating_add(r_mode.artifact_size);
        } else {
            all_have_r = false;
        }
    }

    let count = u64::try_from(workloads.len()).unwrap_or(1).max(1);
    let avg_o2_size = ByteCount::from_bytes(o2_size_sum.bytes().checked_div(count).unwrap_or(0));
    let avg_o3_size = ByteCount::from_bytes(o3_size_sum.bytes().checked_div(count).unwrap_or(0));
    let (r_run_sum, r_cmp_sum, avg_r_size) = if all_have_r {
        let avg_r = ByteCount::from_bytes(r_size_acc.bytes().checked_div(count).unwrap_or(0));
        (Some(r_run_acc), Some(r_cmp_acc), Some(avg_r))
    } else {
        (None, None, None)
    };

    TargetTotals {
        eval_sum,
        cow_sum,
        o2_run_sum,
        o3_run_sum,
        r_run_sum,
        o2_cmp_sum,
        o3_cmp_sum,
        r_cmp_sum,
        avg_o2_size,
        avg_o3_size,
        avg_r_size,
    }
}

/// Returns `"PASS"` when all `-O3` optimization audit invariants hold, otherwise `"FAIL"`.
///
/// # Arguments
/// * `audit` - [`OptimizationAuditReport`] to inspect.
///
/// # Returns
/// Static badge label (`"PASS"` or `"FAIL"`).
#[must_use]
fn audit_status_badge(audit: OptimizationAuditReport) -> &'static str {
    let ok = [
        audit.fused_elemental_kernels > 0,
        audit.fused_elemental_kernels < audit.unopt_elemental_kernels,
        audit.compact_range_zero_alloc,
        audit.cow_in_place_verified,
        audit.o3_kernel_loops < audit.o0_kernel_loops,
        audit.o3_simd_verified,
    ]
    .into_iter()
    .all(core::convert::identity);
    if ok { "PASS" } else { "FAIL" }
}

/// Appends one detailed per-target workload row onto `out`.
///
/// # Arguments
/// * `out` - Destination Markdown buffer.
/// * `row` - [`ReleaseWorkloadMetrics`] for a single `.R` benchmark.
fn append_target_detail_row(out: &mut String, row: &ReleaseWorkloadMetrics) {
    let label = row.stem.display_label();
    let eval_cell = format!(
        "{} ± {} (`{}`)",
        format_duration_ms(row.eval_session.timing.median),
        format_duration_ms(row.eval_session.timing.stddev),
        row.eval_session.cow_copies,
    );
    let o2_cell = format!(
        "{} ± {}",
        format_duration_ms(row.rook_o2.execution.median),
        format_duration_ms(row.rook_o2.execution.stddev),
    );
    let o3_cell = format!(
        "{} ± {}",
        format_duration_ms(row.rook_o3.execution.median),
        format_duration_ms(row.rook_o3.execution.stddev),
    );
    let (r_cell, verdict_cell, cmp_r_part, size_r_part) = row.official_r.map_or_else(
        || {
            (
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
            )
        },
        |r_mode| {
            let r_txt = format!(
                "{} ± {}",
                format_duration_ms(r_mode.execution.median),
                format_duration_ms(r_mode.execution.stddev),
            );
            let verd = format!(
                "**{}**",
                format_speedup_verdict(row.rook_o3.execution.median, r_mode.execution.median)
            );
            (
                r_txt,
                verd,
                format_duration_ms(r_mode.compile.median),
                format_kib(r_mode.artifact_size),
            )
        },
    );
    let cmp_cell = format!(
        "{} / {} / {cmp_r_part}",
        format_duration_ms(row.rook_o2.compile.median),
        format_duration_ms(row.rook_o3.compile.median),
    );
    let size_cell = format!(
        "{} / {} / {size_r_part}",
        format_kib(row.rook_o2.artifact_size),
        format_kib(row.rook_o3.artifact_size),
    );
    let _ = writeln!(
        out,
        "| `{label}` | {eval_cell} | {o2_cell} | {o3_cell} | {r_cell} | {verdict_cell} | {cmp_cell} | {size_cell} |"
    );
}

/// Appends the detailed per-workload Markdown table and `-O3` audit line for `report` onto `out`.
///
/// # Arguments
/// * `report` - Per-target [`ReleaseTargetBenchmarkReport`].
/// * `out` - Destination Markdown string buffer.
fn append_target_detail_table_and_audit(report: &ReleaseTargetBenchmarkReport, out: &mut String) {
    let r_col_header = report.official_r_version.as_ref().map_or_else(
        || "GNU R `4.x` Run".to_owned(),
        |ver| format!("`R {}` (`cmpfile -O3`) Run", ver.as_str()),
    );
    let _ = writeln!(
        out,
        "| Workload | `RSession` Eval (`COW`) | `rook -O2` Run | `rook -O3` Run | {r_col_header} | Verdict (`-O3` vs `R`) | Warm Compile (`-O2` / `-O3` / `R`) | Artifact (`-O2` / `-O3` / `.Rc`) |"
    );
    let _ = writeln!(
        out,
        "| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );

    for row in &report.workloads {
        append_target_detail_row(out, row);
    }

    let totals = compute_target_totals(&report.workloads);
    let (tot_r_run, tot_verdict) = totals.r_run_sum.map_or_else(
        || ("—".to_owned(), "—".to_owned()),
        |r_sum| {
            (
                format!("**{}**", format_duration_ms(r_sum)),
                format!("**{}**", format_speedup_verdict(totals.o3_run_sum, r_sum)),
            )
        },
    );
    let tot_r_cmp = totals
        .r_cmp_sum
        .map_or_else(|| "—".to_owned(), format_duration_ms);
    let tot_r_size = totals.avg_r_size.map_or_else(|| "—".to_owned(), format_kib);

    let _ = writeln!(
        out,
        "| **TOTAL / AVG-SIZE** | **{} (`{}` COW)** | **{}** | **{}** | {tot_r_run} | {tot_verdict} | **{} / {} / {tot_r_cmp}** | **{} / {} / {tot_r_size}** |",
        format_duration_ms(totals.eval_sum),
        totals.cow_sum,
        format_duration_ms(totals.o2_run_sum),
        format_duration_ms(totals.o3_run_sum),
        format_duration_ms(totals.o2_cmp_sum),
        format_duration_ms(totals.o3_cmp_sum),
        format_kib(totals.avg_o2_size),
        format_kib(totals.avg_o3_size),
    );
    let _ = writeln!(out);

    let audit = report.opt_audit;
    let _ = writeln!(
        out,
        "`-O3` Optimization Audit (**{}**): elemental fusion `{} -> {}`, kernel loops `{} -> {}`, compact range `O(1)={}`, `COW` in-place=`{}`, `SIMD` verified=`{}` (`JIT` fast-path `{} ns`).",
        audit_status_badge(audit),
        audit.unopt_elemental_kernels,
        audit.fused_elemental_kernels,
        audit.o0_kernel_loops,
        audit.o3_kernel_loops,
        audit.compact_range_zero_alloc,
        audit.cow_in_place_verified,
        audit.o3_simd_verified,
        audit.jit_fast_path_nanos,
    );
}

/// Renders a standalone per-target `GitHub`-Flavored Markdown benchmark report.
///
/// # Arguments
/// * `report` - Completed [`ReleaseTargetBenchmarkReport`].
///
/// # Returns
/// Standalone Markdown document beginning with an SPDX comment header.
#[must_use]
pub fn render_single_target_release_markdown(report: &ReleaseTargetBenchmarkReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->"
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "# Rook Release Benchmarks — {} (`{}`)",
        report.platform.display_name(),
        report.platform.target_triple(),
    );
    let _ = writeln!(out);
    let mode_desc = report.official_r_version.as_ref().map_or_else(
        || "Self-contained `rook-bench` native telemetry (`RSession`, `rook build -O2`, `rook build -O3`).".to_owned(),
        |ver| format!(
            "Hybrid `rook-bench` native telemetry + official GNU R `{}` (`compiler::cmpfile` `optimize = 3L` + `loadcmp`) baseline.",
            ver.as_str()
        ),
    );
    let _ = writeln!(
        out,
        "{mode_desc} Warmup runs: `{}`, measured runs: `{}`.",
        report.warmup_runs, report.measured_runs,
    );
    let _ = writeln!(out);
    append_target_detail_table_and_audit(report, &mut out);
    out
}

/// Formats one workload cell inside the five-column cross-platform summary matrix.
///
/// # Arguments
/// * `report_opt` - Optional [`ReleaseTargetBenchmarkReport`] for the column's platform.
/// * `stem_str` - Canonical workload stem to look up.
///
/// # Returns
/// Formatted cell text (`"<ms> (**<verdict>**)"`, `"<ms> ± <sd>"`, or `"—"`).
#[must_use]
fn format_matrix_workload_cell(
    report_opt: Option<&ReleaseTargetBenchmarkReport>,
    stem_str: &str,
) -> String {
    let Some(report) = report_opt else {
        return "—".to_owned();
    };
    let Some(row) = report
        .workloads
        .iter()
        .find(|cand| cand.stem.as_str() == stem_str)
    else {
        return "—".to_owned();
    };
    let o3_med = format_duration_ms(row.rook_o3.execution.median);
    row.official_r.map_or_else(
        || {
            let o3_sd = format_duration_ms(row.rook_o3.execution.stddev);
            format!("{o3_med} ± {o3_sd}")
        },
        |r_mode| {
            let verdict =
                format_speedup_verdict(row.rook_o3.execution.median, r_mode.execution.median);
            format!("{o3_med} (**{verdict}**)")
        },
    )
}

/// Formats a summary total cell (`-O3` or `-O2`) inside the five-column cross-platform matrix.
///
/// # Arguments
/// * `totals_opt` - Optional `(TargetTotals, OptimizationAuditReport)` for the column's platform.
/// * `pick_o3` - Selects `o3_run_sum` when `true` or `o2_run_sum` when `false`.
///
/// # Returns
/// Bold summary cell text or `"—"`.
#[must_use]
fn format_matrix_run_total_cell(
    totals_opt: Option<(TargetTotals, OptimizationAuditReport)>,
    pick_o3: bool,
) -> String {
    let Some((totals, _)) = totals_opt else {
        return "—".to_owned();
    };
    let rook_sum = if pick_o3 {
        totals.o3_run_sum
    } else {
        totals.o2_run_sum
    };
    let dur_txt = format_duration_ms(rook_sum);
    totals.r_run_sum.map_or_else(
        || format!("**{dur_txt}**"),
        |r_sum| {
            let verdict = format_speedup_verdict(rook_sum, r_sum);
            format!("**{dur_txt} ({verdict})**")
        },
    )
}

/// Renders the unified five-column cross-platform Markdown comparison matrix.
///
/// # Arguments
/// * `reports` - Map of per-platform [`ReleaseTargetBenchmarkReport`] records.
///
/// # Returns
/// Rendered `GitHub`-Flavored Markdown matrix table.
#[must_use]
pub fn render_cross_platform_matrix_table(
    reports: &BTreeMap<ReleasePlatform, ReleaseTargetBenchmarkReport>,
) -> String {
    let mut stems = BTreeSet::new();
    let mut display_labels = BTreeMap::new();
    for report in reports.values() {
        for row in &report.workloads {
            let key = row.stem.as_str().to_owned();
            display_labels.insert(key.clone(), row.stem.display_label().to_owned());
            stems.insert(key);
        }
    }

    let mut out = String::new();
    let headers: Vec<&str> = ReleasePlatform::ALL
        .iter()
        .map(|plat| plat.display_name())
        .collect();
    let aligns: Vec<&str> = ReleasePlatform::ALL.iter().map(|_| "---:").collect();
    let _ = writeln!(out, "| Workload | {} |", headers.join(" | "));
    let _ = writeln!(out, "| :--- | {} |", aligns.join(" | "));

    for stem_key in &stems {
        let label = display_labels
            .get(stem_key)
            .map_or(stem_key.as_str(), String::as_str);
        let cells: Vec<String> = ReleasePlatform::ALL
            .iter()
            .map(|plat| format_matrix_workload_cell(reports.get(plat), stem_key))
            .collect();
        let _ = writeln!(out, "| `{label}` | {} |", cells.join(" | "));
    }

    let per_plat_totals: [Option<(TargetTotals, OptimizationAuditReport)>; 7] =
        ReleasePlatform::ALL.map(|plat| {
            reports
                .get(&plat)
                .map(|rep| (compute_target_totals(&rep.workloads), rep.opt_audit))
        });

    let o3_tot_cells: Vec<String> = per_plat_totals
        .iter()
        .map(|&tot| format_matrix_run_total_cell(tot, true))
        .collect();
    let _ = writeln!(
        out,
        "| **TOTAL (`rook -O3` Run)** | {} |",
        o3_tot_cells.join(" | ")
    );

    let o2_tot_cells: Vec<String> = per_plat_totals
        .iter()
        .map(|&tot| format_matrix_run_total_cell(tot, false))
        .collect();
    let _ = writeln!(
        out,
        "| **TOTAL (`rook -O2` Run)** | {} |",
        o2_tot_cells.join(" | ")
    );

    let meta_cells: Vec<String> = per_plat_totals
        .iter()
        .map(|tot_opt| {
            tot_opt.map_or_else(
                || "—".to_owned(),
                |(totals, audit)| {
                    format!(
                        "**{} / {} / {}**",
                        format_duration_ms(totals.o3_cmp_sum),
                        format_kib(totals.avg_o3_size),
                        audit_status_badge(audit),
                    )
                },
            )
        })
        .collect();
    let _ = writeln!(
        out,
        "| **Warm `-O3` Compile / Avg Size / Audit** | {} |",
        meta_cells.join(" | ")
    );
    out
}

/// Renders the multi-platform benchmark matrix and collapsible per-target detail tables.
///
/// # Arguments
/// * `release_tag` - Release version/tag label (e.g. `"v0.0.1"`).
/// * `reports` - Map of per-platform [`ReleaseTargetBenchmarkReport`] records.
///
/// # Returns
/// Rendered `GitHub`-Flavored Markdown benchmark section.
#[must_use]
pub fn render_multi_platform_release_markdown(
    release_tag: &str,
    reports: &BTreeMap<ReleasePlatform, ReleaseTargetBenchmarkReport>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "### Cross-Platform Release Benchmarks (`{release_tag}`)"
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Measured natively on the packaged PGO + Fat-LTO release binaries via `rook-bench` across all clean-room workloads (`RSession` eval, `rook build -O2`, and `rook build -O3`, plus head-to-head official GNU R `4.x` `compiler::cmpfile` `-O3` + `loadcmp` where native silicon builds are available). Cells report `rook -O3` median execution latency and speedup vs. GNU R (or `median ± stddev` on self-contained native runs):"
    );
    let _ = writeln!(out);
    out.push_str(&render_cross_platform_matrix_table(reports));
    let _ = writeln!(out);

    for (platform, report) in reports {
        let r_tag = report.official_r_version.as_ref().map_or_else(
            || "Self-Contained Native `rook-bench`".to_owned(),
            |ver| format!("vs. Official GNU R {}", ver.as_str()),
        );
        let _ = writeln!(out, "<details>");
        let _ = writeln!(
            out,
            "<summary><strong>{} (<code>{}</code>) — Detailed Telemetry ({r_tag})</strong></summary>",
            platform.display_name(),
            platform.target_triple(),
        );
        let _ = writeln!(out);
        append_target_detail_table_and_audit(report, &mut out);
        let _ = writeln!(out, "</details>");
        let _ = writeln!(out);
    }
    out
}

/// Renders the complete `GitHub` Release Markdown body with archive and benchmark tables.
///
/// # Arguments
/// * `release_tag` - Git release tag (e.g. `"v0.0.1"`).
/// * `reports` - Map of per-platform [`ReleaseTargetBenchmarkReport`] records.
///
/// # Returns
/// Complete `GitHub` Release Markdown body suitable for `softprops/action-gh-release`.
#[must_use]
pub fn render_github_release_body(
    release_tag: &str,
    reports: &BTreeMap<ReleasePlatform, ReleaseTargetBenchmarkReport>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "### Prebuilt PGO + Fat-LTO Release Archives (`{release_tag}`)"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "| Target | Archive / Artifact | Contents |");
    let _ = writeln!(out, "| :--- | :--- | :--- |");
    let _ = writeln!(
        out,
        "| **Windows x86_64 (`MSVC`)** | `rook-{release_tag}-x86_64-pc-windows-msvc.zip` | `rook.exe`, `rook-fc1.exe`, `rook-bench.exe`, `rook-quality.exe`, `rook_driver.dll`, `rook_driver.dll.lib`, `rook.natvis` |"
    );
    let _ = writeln!(
        out,
        "| **Windows x86_64 Symbols** | `rook-{release_tag}-x86_64-pc-windows-msvc-pdb.zip` | Packed `.pdb` debug symbols + `rook.natvis` for Visual Studio / WinDbg |"
    );
    let _ = writeln!(
        out,
        "| **Windows ARM64 (`MSVC`)** | `rook-{release_tag}-aarch64-pc-windows-msvc.zip` | Native ARM64 Windows binaries + `rook_driver.dll` + `rook.natvis` |"
    );
    let _ = writeln!(
        out,
        "| **Windows ARM64 Symbols** | `rook-{release_tag}-aarch64-pc-windows-msvc-pdb.zip` | Packed ARM64 `.pdb` debug symbols + `rook.natvis` |"
    );
    let _ = writeln!(
        out,
        "| **macOS aarch64** | `rook-{release_tag}-aarch64-apple-darwin.tar.gz` | PGO + Fat-LTO binaries + `librook_driver.dylib` |"
    );
    let _ = writeln!(
        out,
        "| **macOS Intel** | `rook-{release_tag}-x86_64-apple-darwin.tar.gz` | Fat-LTO binaries + `librook_driver.dylib` |"
    );
    let _ = writeln!(
        out,
        "| **Linux x86_64** | `rook-{release_tag}-x86_64-unknown-linux-gnu.tar.gz` | PGO + Fat-LTO binaries + `librook_driver.so` |"
    );
    let _ = writeln!(
        out,
        "| **Linux aarch64** | `rook-{release_tag}-aarch64-unknown-linux-gnu.tar.gz` | PGO + Fat-LTO binaries + `librook_driver.so` |"
    );
    let _ = writeln!(
        out,
        "| **WASM32 WASI CLI (`Wasmtime`)** | `rook-{release_tag}-wasm32-wasip1.tar.gz` | `rook.wasm`, `rook-fc1.wasm`, `rook-relaxed-simd.wasm` (`SIMD128` + `Relaxed-SIMD` + `Tail-Call`) |"
    );
    let _ = writeln!(
        out,
        "| **WASM32 WASI Component (`WIT`)** | `rook-{release_tag}-wasm32-wasip2.tar.gz` | `rook_component.wasm` (`WASI Preview 2`) + `share/wit/rook.wit` |"
    );
    let _ = writeln!(
        out,
        "| **WASM32 Browser / ESM SDK (`V8`)** | `rook-{release_tag}-wasm32-unknown-unknown.tar.gz`, `.zip` | `rook_wasm_simd128.wasm`, `rook_wasm_relaxed_simd.wasm`, `rook_wasm_size.wasm`, `rook.mjs`, `rook_worker.mjs`, `rook.d.ts`, `package.json` |"
    );
    let _ = writeln!(
        out,
        "| **Benchmark Telemetry** | `rook-{release_tag}-benchmarks.md`, `rook-{release_tag}-*-benchmarks.json` | Consolidated 7-platform Markdown matrix + raw lossless microsecond/byte `JSON` & per-target `.md` reports |"
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "#### Browser & Node.js Zero-Copy WebAssembly Quick-Start"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "```js");
    let _ = writeln!(
        out,
        "import {{ RookWasm, detectWasmCapabilities, selectOptimalWasmVariant }} from \"./rook.mjs\";"
    );
    let _ = writeln!(
        out,
        "const rook = await RookWasm.instantiate(fetch(selectOptimalWasmVariant(detectWasmCapabilities())));"
    );
    let _ = writeln!(out, "using session = rook.createSession();");
    let _ = writeln!(
        out,
        "session.bindFloat64Vector(\"x\", new Float64Array([1.0, 2.0, 3.0, 4.0]));"
    );
    let _ = writeln!(out, "const res = session.eval(\"x * 2.0 + 1.0\");");
    let _ = writeln!(
        out,
        "console.log(session.getFloat64View(res.valueId)); // Float64Array(4) [3, 5, 7, 9] (zero-copy!)"
    );
    let _ = writeln!(out, "```");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Verify artifact integrity with `sha256sum -c SHA256SUMS.txt` (or PowerShell `Get-FileHash -Algorithm SHA256`) and SLSA build provenance via `gh attestation verify <archive>`. "
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "---");
    let _ = writeln!(out);
    out.push_str(&render_multi_platform_release_markdown(
        release_tag,
        reports,
    ));
    out
}

/// Collects candidate `JSON` report paths from `args.json_files` and optional `args.json_dir`.
///
/// # Arguments
/// * `args` - Validated [`ReleaseReportArgs`].
/// * `fs` - [`BenchFsPort`] filesystem reader.
///
/// # Returns
/// Non-empty deduplicated vector of `JSON` report paths.
///
/// # Errors
/// Returns [`RookError::Io`] on directory scan failure or [`RookError::BenchmarkCliUsage`]
/// when zero `JSON` report files are specified or discovered.
fn collect_report_json_paths(
    args: &ReleaseReportArgs,
    fs: &dyn BenchFsPort,
) -> RookResult<Vec<PathBuf>> {
    let mut ordered = BTreeSet::new();
    for explicit in &args.json_files {
        ordered.insert(explicit.clone());
    }
    if let Some(dir) = &args.json_dir {
        let json_candidates = fs.list_files_with_ext(dir, "json")?;
        for cand in json_candidates {
            let matches_suffix = cand
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.ends_with("benchmarks.json"));
            if matches_suffix {
                ordered.insert(cand);
            }
        }
    }
    if ordered.is_empty() {
        return Err(RookError::BenchmarkCliUsage {
            message:
                "no release benchmark JSON files found (pass --json <file> or --json-dir <dir>)"
                    .to_owned(),
        });
    }
    Ok(ordered.into_iter().collect())
}

/// Loads, validates, and aggregates per-target `JSON` benchmark reports into Markdown files.
///
/// # Arguments
/// * `args` - Validated [`ReleaseReportArgs`].
/// * `fs` - [`BenchFsPort`] filesystem implementation.
///
/// # Returns
/// Ordered map of [`ReleasePlatform`] -> [`ReleaseTargetBenchmarkReport`].
///
/// # Errors
/// Returns [`RookError`] on missing/duplicate target reports, malformed `JSON`, missing required
/// targets under [`ReleaseTargetCompleteness::RequireAllTargets`], or output write failure.
pub fn aggregate_release_benchmark_reports(
    args: &ReleaseReportArgs,
    fs: &dyn BenchFsPort,
) -> RookResult<BTreeMap<ReleasePlatform, ReleaseTargetBenchmarkReport>> {
    let json_paths = collect_report_json_paths(args, fs)?;
    let mut reports = BTreeMap::new();

    for path in &json_paths {
        let raw_json = fs.read_to_string(path)?;
        let report = parse_release_target_report(&path.display().to_string(), &raw_json)?;
        let platform = report.platform;
        if reports.insert(platform, report).is_some() {
            return Err(RookError::BenchmarkCliUsage {
                message: format!(
                    "duplicate release benchmark report for target '{}' ({})",
                    platform.display_name(),
                    platform.target_triple(),
                ),
            });
        }
    }

    if args.completeness == ReleaseTargetCompleteness::RequireAllTargets {
        let missing: Vec<String> = ReleasePlatform::ALL
            .iter()
            .filter(|plat| !reports.contains_key(plat))
            .map(|plat| format!("{} ({})", plat.display_name(), plat.target_triple()))
            .collect();
        if !missing.is_empty() {
            return Err(RookError::BenchmarkCliUsage {
                message: format!(
                    "missing required release benchmark target report(s): {}",
                    missing.join(", ")
                ),
            });
        }
    }

    let standalone_md = format!(
        "<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->\n\n# Rook `{}` — Cross-Platform Release Benchmarks\n\n{}",
        args.release_tag,
        render_multi_platform_release_markdown(&args.release_tag, &reports),
    );
    ensure_parent_dir(&args.markdown_out, fs)?;
    fs.write_bytes(&args.markdown_out, standalone_md.as_bytes())?;

    if let Some(body_out) = &args.release_body_out {
        let body_md = render_github_release_body(&args.release_tag, &reports);
        ensure_parent_dir(body_out, fs)?;
        fs.write_bytes(body_out, body_md.as_bytes())?;
    }

    Ok(reports)
}
