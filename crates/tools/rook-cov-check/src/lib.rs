// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exact 100.00% function, line, region, and branch coverage verifier (`rook-cov-check`).
//!
//! Uses strongly-typed `serde` schemas (zero dynamic `serde_json::Value` trees) to verify:
//! - Rust `cargo +nightly llvm-cov --workspace --branch --json` exports ([`verify_json_str`]).
//! - Node.js `NODE_V8_COVERAGE` WebAssembly SDK block-coverage exports ([`v8_cov`]).
//! - Python `coverage.py` (`branch = true`) JSON exports ([`python_cov`]).
//! - POSIX/Bash `*.sh` function, line, and true/false decision branch coverage ([`shell_cov`]).

/// Strongly-typed Python `coverage.py --branch` 100.00% verifier.
pub mod python_cov;
/// Strongly-typed POSIX/Bash `*.sh` 100.00% function, line, and branch instrumenter & verifier.
pub mod shell_cov;
/// Strongly-typed `NODE_V8_COVERAGE` WebAssembly `.mjs` 100.00% block-coverage verifier.
pub mod v8_cov;

pub use python_cov::{
    PythonCoverageSummary, verify_python_coverage_file, verify_python_coverage_json,
};
pub use shell_cov::{
    InstrumentedScriptMeta, ShellCoverageReport, ShellFileCoverage, instrument_shell_source,
    trace_and_verify_shell_suite, trace_and_verify_shell_suite_in_dir, verify_shell_coverage_file,
    verify_shell_coverage_json,
};
pub use v8_cov::{V8CoverageSummary, verify_v8_coverage_dir, verify_v8_coverage_json_strs};

use core::fmt;
use rook_error::{RookError, RookResult};
use serde::Deserialize;
use std::fs;
use std::path::Path;

/// Strongly-typed coverage dimension name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverageMetricKind {
    /// Total vs executed functions.
    Functions,
    /// Total vs executed source lines.
    Lines,
    /// Total vs executed lexical sub-line regions.
    Regions,
    /// Total vs executed true/false control-flow branches.
    Branches,
}

impl CoverageMetricKind {
    /// JSON field key inside the `llvm-cov` `totals` object.
    ///
    /// # Returns
    /// Static JSON property key (`"functions"`, `"lines"`, `"regions"`, or `"branches"`).
    #[must_use]
    pub const fn json_key(self) -> &'static str {
        match self {
            Self::Functions => "functions",
            Self::Lines => "lines",
            Self::Regions => "regions",
            Self::Branches => "branches",
        }
    }
}

impl fmt::Display for CoverageMetricKind {
    /// Formats [`CoverageMetricKind`] as its lowercase identifier.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.json_key())
    }
}

/// Exact integer hit statistics for a single [`CoverageMetricKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetricCounts {
    /// Metric category.
    pub kind: CoverageMetricKind,
    /// Total instrumented items (`>= 0`).
    pub count: u64,
    /// Number of items executed at least once (`<= count`).
    pub covered: u64,
}

impl MetricCounts {
    /// Returns `true` when every instrumented item was covered (`covered == count`).
    ///
    /// # Returns
    /// `true` if `covered == count`, otherwise `false`.
    #[must_use]
    pub const fn is_complete(self) -> bool {
        self.covered == self.count
    }

    /// Returns the number of uncovered items (`count - covered`).
    ///
    /// # Returns
    /// Missed item count.
    #[must_use]
    pub const fn missed(self) -> u64 {
        self.count.saturating_sub(self.covered)
    }
}

/// Complete four-dimensional coverage summary extracted from an `llvm-cov` JSON export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverageSummary {
    /// Function coverage counts.
    pub functions: MetricCounts,
    /// Line coverage counts.
    pub lines: MetricCounts,
    /// Region coverage counts.
    pub regions: MetricCounts,
    /// Branch coverage counts.
    pub branches: MetricCounts,
}

impl CoverageSummary {
    /// Returns all four metric records in canonical verification order.
    ///
    /// # Returns
    /// Four-element array `[functions, lines, regions, branches]`.
    #[must_use]
    pub const fn metrics(self) -> [MetricCounts; 4] {
        [self.functions, self.lines, self.regions, self.branches]
    }
}

/// Strongly-typed top-level `llvm.coverage.json.export` envelope.
#[derive(Debug, Deserialize)]
struct LlvmCovExport {
    /// Exported dataset array (`data[0].totals` holds workspace totals).
    data: Vec<LlvmCovDataset>,
}

/// Single dataset entry inside `llvm.coverage.json.export`.
#[derive(Debug, Deserialize)]
struct LlvmCovDataset {
    /// Aggregated workspace coverage totals.
    totals: LlvmCovTotals,
}

/// Aggregated four-metric `totals` record in `llvm-cov` JSON.
#[derive(Debug, Deserialize)]
struct LlvmCovTotals {
    /// Function count and covered totals.
    functions: LlvmMetricPair,
    /// Line count and covered totals.
    lines: LlvmMetricPair,
    /// Region count and covered totals.
    regions: LlvmMetricPair,
    /// Branch count and covered totals.
    branches: LlvmMetricPair,
}

/// Strongly-typed `(count, covered)` integer pair inside an `llvm-cov` metric object.
#[derive(Debug, Clone, Copy, Deserialize)]
struct LlvmMetricPair {
    /// Total instrumented items.
    count: u64,
    /// Total covered items.
    covered: u64,
}

impl LlvmMetricPair {
    /// Converts this deserialized pair into a typed [`MetricCounts`] tagged with `kind`.
    ///
    /// # Arguments
    /// * `kind` - Target [`CoverageMetricKind`].
    ///
    /// # Returns
    /// Populated [`MetricCounts`].
    const fn into_counts(self, kind: CoverageMetricKind) -> MetricCounts {
        MetricCounts {
            kind,
            count: self.count,
            covered: self.covered,
        }
    }
}

/// Reads an `llvm-cov --json --branch` file from `json_path` and enforces 100.00% coverage.
///
/// # Arguments
/// * `json_path` - Path to the exported `llvm-cov` JSON file.
///
/// # Returns
/// Verified [`CoverageSummary`] when all four dimensions achieve 100.00% coverage.
///
/// # Errors
/// Returns [`RookError::Io`] if reading `json_path` fails, or
/// [`RookError::ToolQualityGate`] if JSON parsing fails or any metric has `covered < count`.
pub fn verify_json_file(json_path: &Path) -> RookResult<CoverageSummary> {
    let raw = fs::read_to_string(json_path).map_err(|e| RookError::io_with_path(json_path, e))?;
    verify_json_str(&raw)
}

/// Parses an `llvm-cov --json --branch` JSON string and enforces 100.00% coverage across
/// functions, lines, regions, and branches.
///
/// # Arguments
/// * `json_text` - Raw UTF-8 JSON export emitted by `cargo llvm-cov --json --branch`.
///
/// # Returns
/// Verified [`CoverageSummary`] when all four dimensions have zero missed items.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if `json_text` is malformed, lacks `data[0].totals`,
/// has zero instrumented functions, or misses any function, line, region, or branch.
pub fn verify_json_str(json_text: &str) -> RookResult<CoverageSummary> {
    let export: LlvmCovExport =
        serde_json::from_str(json_text).map_err(|err| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("invalid llvm-cov JSON: {err}"),
        })?;

    let dataset = export
        .data
        .first()
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: "missing `data[0]` dataset in llvm-cov JSON".to_owned(),
        })?;

    let summary = CoverageSummary {
        functions: dataset
            .totals
            .functions
            .into_counts(CoverageMetricKind::Functions),
        lines: dataset.totals.lines.into_counts(CoverageMetricKind::Lines),
        regions: dataset
            .totals
            .regions
            .into_counts(CoverageMetricKind::Regions),
        branches: dataset
            .totals
            .branches
            .into_counts(CoverageMetricKind::Branches),
    };

    if summary.functions.count == 0 {
        return Err(RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: "instrumented function count is 0".to_owned(),
        });
    }

    let mut failures = Vec::new();
    for metric in summary.metrics() {
        if !metric.is_complete() {
            failures.push(format!(
                "{}: {}/{} covered ({} missed)",
                metric.kind,
                metric.covered,
                metric.count,
                metric.missed()
            ));
        }
    }

    if failures.is_empty() {
        Ok(summary)
    } else {
        Err(RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("coverage below 100%: {}", failures.join(", ")),
        })
    }
}
