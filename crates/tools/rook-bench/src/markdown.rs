// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `GitHub`-Flavored Markdown comparison table renderer and surgical `BENCHMARKS.md` splicer (`rook-bench::markdown`).
//!
//! Formats fixed-point millisecond durations, relative speed ratios, `MiB` Peak `RSS` footprints,
//! and `KiB` artifact sizes, and updates only the `<!-- BENCHMARK_TABLE_START -->` ..
//! `<!-- BENCHMARK_TABLE_END -->` region of `BENCHMARKS.md`.

use crate::types::{BenchmarkWorkloadRow, ByteCount, DurationMicros, RCompilerVersion};
use core::fmt::Write as _;
use rook_error::{RookError, RookResult};

/// Standalone opening HTML comment marker delimiting the live table inside `BENCHMARKS.md`.
pub const BENCHMARK_TABLE_START: &str = "<!-- BENCHMARK_TABLE_START -->";

/// Standalone closing HTML comment marker delimiting the live table inside `BENCHMARKS.md`.
pub const BENCHMARK_TABLE_END: &str = "<!-- BENCHMARK_TABLE_END -->";

/// Formats [`DurationMicros`] as milliseconds with two decimal places (e.g. `"12.34 ms"`).
///
/// # Arguments
/// * `duration` - Duration in microseconds.
///
/// # Returns
/// Formatted `"<whole>.<frac:02> ms"` string.
#[must_use]
pub fn format_duration_ms(duration: DurationMicros) -> String {
    let hundredths = duration
        .micros()
        .saturating_add(5)
        .checked_div(10)
        .unwrap_or(0);
    let whole = hundredths.checked_div(100).unwrap_or(0);
    let frac = hundredths.checked_rem(100).unwrap_or(0);
    format!("{whole}.{frac:02} ms")
}

/// Formats the relative latency ratio `candidate / baseline` with two decimal places (e.g. `"0.84x"`).
///
/// Values `< 1.00x` indicate `rook` executed faster than official GNU R; values `> 1.00x` indicate slower.
///
/// # Arguments
/// * `candidate` - Candidate (`rook`) duration in microseconds.
/// * `baseline` - Baseline (official GNU R) duration in microseconds.
///
/// # Returns
/// Formatted `"<whole>.<frac:02>x"` ratio string.
#[must_use]
pub fn format_speed_ratio(candidate: DurationMicros, baseline: DurationMicros) -> String {
    let denom = baseline.micros().max(1);
    let half_denom = denom.checked_div(2).unwrap_or(0);
    let hundredths = candidate
        .micros()
        .saturating_mul(100)
        .saturating_add(half_denom)
        .checked_div(denom)
        .unwrap_or(0);
    let whole = hundredths.checked_div(100).unwrap_or(0);
    let frac = hundredths.checked_rem(100).unwrap_or(0);
    format!("{whole}.{frac:02}x")
}

/// Formats [`ByteCount`] in mebibytes (`MiB`) with one decimal place (e.g. `"14.2 MiB"`).
///
/// # Arguments
/// * `size` - Memory footprint in bytes.
///
/// # Returns
/// Formatted `"<whole>.<tenths> MiB"` string.
#[must_use]
pub fn format_mib(size: ByteCount) -> String {
    let tenths = size
        .bytes()
        .saturating_mul(10)
        .saturating_add(524_288)
        .checked_div(1_048_576)
        .unwrap_or(0);
    let whole = tenths.checked_div(10).unwrap_or(0);
    let frac = tenths.checked_rem(10).unwrap_or(0);
    format!("{whole}.{frac} MiB")
}

/// Formats [`ByteCount`] in kibibytes (`KiB`) rounded to the nearest integer (e.g. `"42 KiB"`).
///
/// # Arguments
/// * `size` - Artifact size in bytes.
///
/// # Returns
/// Formatted `"<kib> KiB"` string.
#[must_use]
pub fn format_kib(size: ByteCount) -> String {
    let kib = size
        .bytes()
        .saturating_add(512)
        .checked_div(1024)
        .unwrap_or(0);
    format!("{kib} KiB")
}

/// Appends one formatted [`BenchmarkWorkloadRow`] Markdown row onto `out`.
///
/// # Arguments
/// * `out` - Destination Markdown string buffer.
/// * `row` - Completed [`BenchmarkWorkloadRow`] metrics.
fn append_workload_row(out: &mut String, row: &BenchmarkWorkloadRow) {
    let label = row.stem.display_label();
    let ref_run = format!(
        "{} ± {}",
        format_duration_ms(row.official_r.execution.median),
        format_duration_ms(row.official_r.execution.stddev),
    );
    let two_ratio = format_speed_ratio(
        row.rook_o2.execution.median,
        row.official_r.execution.median,
    );
    let three_ratio = format_speed_ratio(
        row.rook_o3.execution.median,
        row.official_r.execution.median,
    );
    let two_run = format!(
        "{} ± {} (**{two_ratio}**)",
        format_duration_ms(row.rook_o2.execution.median),
        format_duration_ms(row.rook_o2.execution.stddev),
    );
    let three_run = format!(
        "{} ± {} (**{three_ratio}**)",
        format_duration_ms(row.rook_o3.execution.median),
        format_duration_ms(row.rook_o3.execution.stddev),
    );
    let cmp_cell = format!(
        "{} / {} / {}",
        format_duration_ms(row.official_r.compile.median),
        format_duration_ms(row.rook_o2.compile.median),
        format_duration_ms(row.rook_o3.compile.median),
    );
    let rss_cell = format!(
        "{} / {} / {}",
        format_mib(row.official_r.execution.peak_rss),
        format_mib(row.rook_o2.execution.peak_rss),
        format_mib(row.rook_o3.execution.peak_rss),
    );
    let size_cell = format!(
        "{} / {} / {}",
        format_kib(row.official_r.artifact_size),
        format_kib(row.rook_o2.artifact_size),
        format_kib(row.rook_o3.artifact_size),
    );
    let _ = writeln!(
        out,
        "| `{label}` | {ref_run} | {two_run} | {three_run} | {cmp_cell} | {rss_cell} | {size_cell} |"
    );
}

/// Renders a complete `GitHub`-Flavored Markdown comparison table across `rows`.
///
/// # Arguments
/// * `rows` - Ordered slice of measured [`BenchmarkWorkloadRow`] entries.
/// * `r_version` - Verified official GNU R `4.x` version.
///
/// # Returns
/// Rendered Markdown table (excluding outer `BENCHMARK_TABLE_START`/`END` comment lines).
#[must_use]
pub fn render_benchmark_table(
    rows: &[BenchmarkWorkloadRow],
    r_version: &RCompilerVersion,
) -> String {
    let ver = r_version.as_str();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "| Benchmark | `R {ver}` (`cmpfile -O3`) Run | `rook -O2` Run (vs `R`) | `rook -O3` Run (vs `R`) | Compile Warm (`R` / `-O2` / `-O3`) | Peak RSS (`R` / `-O2` / `-O3`) | Artifact Size (`.Rc` / `-O2` / `-O3`) |"
    );
    let _ = writeln!(out, "| :--- | ---: | ---: | ---: | ---: | ---: | ---: |");

    let mut sum_ref_run = DurationMicros::from_micros(0);
    let mut sum_two_run = DurationMicros::from_micros(0);
    let mut sum_three_run = DurationMicros::from_micros(0);
    let mut sum_ref_cmp = DurationMicros::from_micros(0);
    let mut sum_two_cmp = DurationMicros::from_micros(0);
    let mut sum_three_cmp = DurationMicros::from_micros(0);
    let mut max_ref_rss = ByteCount::from_bytes(0);
    let mut max_two_rss = ByteCount::from_bytes(0);
    let mut max_three_rss = ByteCount::from_bytes(0);
    let mut sum_ref_size = ByteCount::from_bytes(0);
    let mut sum_two_size = ByteCount::from_bytes(0);
    let mut sum_three_size = ByteCount::from_bytes(0);

    for row in rows {
        append_workload_row(&mut out, row);
        sum_ref_run = sum_ref_run.saturating_add(row.official_r.execution.median);
        sum_two_run = sum_two_run.saturating_add(row.rook_o2.execution.median);
        sum_three_run = sum_three_run.saturating_add(row.rook_o3.execution.median);
        sum_ref_cmp = sum_ref_cmp.saturating_add(row.official_r.compile.median);
        sum_two_cmp = sum_two_cmp.saturating_add(row.rook_o2.compile.median);
        sum_three_cmp = sum_three_cmp.saturating_add(row.rook_o3.compile.median);
        max_ref_rss = max_ref_rss.max_bytes(row.official_r.execution.peak_rss);
        max_two_rss = max_two_rss.max_bytes(row.rook_o2.execution.peak_rss);
        max_three_rss = max_three_rss.max_bytes(row.rook_o3.execution.peak_rss);
        sum_ref_size = sum_ref_size.saturating_add(row.official_r.artifact_size);
        sum_two_size = sum_two_size.saturating_add(row.rook_o2.artifact_size);
        sum_three_size = sum_three_size.saturating_add(row.rook_o3.artifact_size);
    }

    let count = u64::try_from(rows.len()).unwrap_or(1).max(1);
    let avg_ref_size = ByteCount::from_bytes(sum_ref_size.bytes().checked_div(count).unwrap_or(0));
    let avg_two_size = ByteCount::from_bytes(sum_two_size.bytes().checked_div(count).unwrap_or(0));
    let avg_three_size =
        ByteCount::from_bytes(sum_three_size.bytes().checked_div(count).unwrap_or(0));
    let tot_two_ratio = format_speed_ratio(sum_two_run, sum_ref_run);
    let tot_three_ratio = format_speed_ratio(sum_three_run, sum_ref_run);

    let _ = writeln!(
        out,
        "| **TOTAL / MAX-RSS / AVG-SIZE** | **{}** | **{} ({tot_two_ratio})** | **{} ({tot_three_ratio})** | **{} / {} / {}** | **{} / {} / {}** | **{} / {} / {}** |",
        format_duration_ms(sum_ref_run),
        format_duration_ms(sum_two_run),
        format_duration_ms(sum_three_run),
        format_duration_ms(sum_ref_cmp),
        format_duration_ms(sum_two_cmp),
        format_duration_ms(sum_three_cmp),
        format_mib(max_ref_rss),
        format_mib(max_two_rss),
        format_mib(max_three_rss),
        format_kib(avg_ref_size),
        format_kib(avg_two_size),
        format_kib(avg_three_size),
    );
    out
}

/// Line-scanner state used by [`split_benchmark_table_markers`].
enum MarkerScanState {
    /// Collecting lines preceding the standalone [`BENCHMARK_TABLE_START`] marker.
    BeforeStart,
    /// Skipping prior table lines until the standalone [`BENCHMARK_TABLE_END`] marker.
    InsideTable,
    /// Collecting trailing lines after [`BENCHMARK_TABLE_END`].
    AfterEnd,
}

/// Splits `markdown` around standalone [`BENCHMARK_TABLE_START`] and [`BENCHMARK_TABLE_END`] lines.
///
/// # Arguments
/// * `markdown` - Existing UTF-8 contents of `BENCHMARKS.md`.
///
/// # Returns
/// Pair `(lines_before_start_marker, lines_after_end_marker)`.
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] if either standalone marker is missing or out of order.
pub fn split_benchmark_table_markers(markdown: &str) -> RookResult<(Vec<&str>, Vec<&str>)> {
    let mut state = MarkerScanState::BeforeStart;
    let mut before_lines: Vec<&str> = Vec::new();
    let mut after_lines: Vec<&str> = Vec::new();

    for line in markdown.split('\n') {
        match state {
            MarkerScanState::BeforeStart => {
                if line.trim() == BENCHMARK_TABLE_START {
                    state = MarkerScanState::InsideTable;
                } else {
                    before_lines.push(line);
                }
            }
            MarkerScanState::InsideTable => {
                if line.trim() == BENCHMARK_TABLE_END {
                    state = MarkerScanState::AfterEnd;
                }
            }
            MarkerScanState::AfterEnd => {
                after_lines.push(line);
            }
        }
    }

    match state {
        MarkerScanState::BeforeStart => Err(RookError::BenchmarkCliUsage {
            message: format!("missing '{BENCHMARK_TABLE_START}' marker in target Markdown file"),
        }),
        MarkerScanState::InsideTable => Err(RookError::BenchmarkCliUsage {
            message: format!(
                "missing '{BENCHMARK_TABLE_END}' marker after '{BENCHMARK_TABLE_START}'"
            ),
        }),
        MarkerScanState::AfterEnd => Ok((before_lines, after_lines)),
    }
}

/// Reassembles `before_lines`, `rendered_table`, and `after_lines` inside canonical table markers.
///
/// # Arguments
/// * `before_lines` - Lines preceding [`BENCHMARK_TABLE_START`].
/// * `rendered_table` - Freshly rendered Markdown table text.
/// * `after_lines` - Lines following [`BENCHMARK_TABLE_END`].
///
/// # Returns
/// Complete reassembled Markdown document.
#[must_use]
pub fn splice_benchmark_table(
    before_lines: &[&str],
    rendered_table: &str,
    after_lines: &[&str],
) -> String {
    let trimmed = rendered_table.trim();
    let mut out_lines: Vec<&str> = Vec::with_capacity(
        before_lines
            .len()
            .saturating_add(after_lines.len())
            .saturating_add(5),
    );
    out_lines.extend_from_slice(before_lines);
    out_lines.push(BENCHMARK_TABLE_START);
    out_lines.push("");
    out_lines.push(trimmed);
    out_lines.push("");
    out_lines.push(BENCHMARK_TABLE_END);
    out_lines.extend_from_slice(after_lines);
    out_lines.join("\n")
}

/// Surgically replaces only the marker-delimited table inside `markdown`.
///
/// Line-anchored matching guarantees that surrounding headings, inline backticked marker
/// mentions in prose, root-cause analyses, and roadmap sections remain byte-for-byte intact.
///
/// # Arguments
/// * `markdown` - Existing UTF-8 contents of `BENCHMARKS.md`.
/// * `rendered_table` - Rendered Markdown table produced by [`render_benchmark_table`].
///
/// # Returns
/// Updated `BENCHMARKS.md` document string.
///
/// # Errors
/// Returns [`RookError::BenchmarkCliUsage`] if standalone [`BENCHMARK_TABLE_START`] or
/// [`BENCHMARK_TABLE_END`] lines are missing or out of order.
pub fn upsert_benchmark_table_in_markdown(
    markdown: &str,
    rendered_table: &str,
) -> RookResult<String> {
    let (before_lines, after_lines) = split_benchmark_table_markers(markdown)?;
    Ok(splice_benchmark_table(
        &before_lines,
        rendered_table,
        &after_lines,
    ))
}
