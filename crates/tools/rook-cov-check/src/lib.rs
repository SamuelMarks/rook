// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exact 100.00% function, line, region, and branch coverage verifier (`rook-cov-check`).
//!
//! Parses `llvm.coverage.json.export` payloads produced by
//! `cargo +nightly llvm-cov --workspace --branch --json` and enforces that every single
//! function, line, region, and branch in the workspace is covered (`covered == count`).

use core::fmt;
use rook_error::{RookError, RookResult};
use serde_json::Value;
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
    let root: Value =
        serde_json::from_str(json_text).map_err(|err| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("invalid llvm-cov JSON: {err}"),
        })?;

    let totals = root
        .get("data")
        .and_then(|d| d.get(0))
        .and_then(|entry| entry.get("totals"))
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: "missing `data[0].totals` object in llvm-cov JSON".to_owned(),
        })?;

    let summary = CoverageSummary {
        functions: extract_metric(totals, CoverageMetricKind::Functions)?,
        lines: extract_metric(totals, CoverageMetricKind::Lines)?,
        regions: extract_metric(totals, CoverageMetricKind::Regions)?,
        branches: extract_metric(totals, CoverageMetricKind::Branches)?,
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

/// Extracts `(count, covered)` integers for `kind` from the `totals` JSON object.
///
/// # Arguments
/// * `totals` - `data[0].totals` JSON value.
/// * `kind` - Target [`CoverageMetricKind`] to read.
///
/// # Returns
/// Populated [`MetricCounts`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if `count` or `covered` fields are absent or non-u64.
fn extract_metric(totals: &Value, kind: CoverageMetricKind) -> RookResult<MetricCounts> {
    let key = kind.json_key();
    let obj = totals.get(key).ok_or_else(|| RookError::ToolQualityGate {
        tool: "rook-cov-check",
        message: format!("missing `{key}` object in totals"),
    })?;
    let count =
        obj.get("count")
            .and_then(Value::as_u64)
            .ok_or_else(|| RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("missing integer `{key}.count`"),
            })?;
    let covered =
        obj.get("covered")
            .and_then(Value::as_u64)
            .ok_or_else(|| RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("missing integer `{key}.covered`"),
            })?;

    Ok(MetricCounts {
        kind,
        count,
        covered,
    })
}
