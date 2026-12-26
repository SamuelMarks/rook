// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed Python `coverage.py` (`branch = true`) 100.00% verifier (`rook-cov-check::python_cov`).
//!
//! Enforces zero missed statements/lines, zero missed branches, zero `# pragma: no cover`
//! excluded lines, and 100.00% function coverage across all measured Python modules.

use crate::{CoverageMetricKind, MetricCounts};
use rook_error::{RookError, RookResult};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Verified 100.00% Python statement, function, and branch coverage summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PythonCoverageSummary {
    /// Number of Python source files verified.
    pub files_checked: usize,
    /// Aggregated Python function coverage counts.
    pub functions: MetricCounts,
    /// Aggregated Python executable statement/line coverage counts.
    pub lines: MetricCounts,
    /// Aggregated Python true/false branch coverage counts.
    pub branches: MetricCounts,
}

/// Top-level `coverage.py` JSON export (`coverage json` / `pytest --cov-report=json`).
#[derive(Debug, Deserialize)]
struct PyCovExport {
    /// Map of relative file path -> per-file statement, branch, and function report.
    files: BTreeMap<String, PyFileReport>,
    /// Global aggregated totals across all measured Python files.
    totals: PySummaryCounts,
}

/// Per-file coverage entry inside `coverage.py` JSON `files`.
#[derive(Debug, Deserialize)]
struct PyFileReport {
    /// Per-file statement and branch counts.
    summary: PySummaryCounts,
    /// Uncovered statement line numbers (must be empty).
    #[serde(default)]
    missing_lines: Vec<u64>,
    /// Lines excluded via `pragma: no cover` (forbidden; must be empty).
    #[serde(default)]
    excluded_lines: Vec<u64>,
    /// Optional per-function coverage map emitted by `coverage.py >= 7.x`.
    #[serde(default)]
    functions: BTreeMap<String, PyFunctionEntry>,
}

/// Per-function entry inside `coverage.py` 7.x `files[path].functions`.
#[derive(Debug, Deserialize)]
struct PyFunctionEntry {
    /// Statement/branch counts scoped to this function (key `""` is module top-level).
    summary: PyFunctionSummary,
}

/// Statement hit summary inside a `coverage.py` function record.
#[derive(Debug, Deserialize)]
struct PyFunctionSummary {
    /// Number of executable statements inside the function.
    num_statements: u64,
    /// Number of executed statements inside the function.
    covered_lines: u64,
}

/// Aggregated `summary` / `totals` block in `coverage.py` JSON (`branch = true` required).
#[derive(Debug, Deserialize)]
struct PySummaryCounts {
    /// Total executable statements.
    num_statements: u64,
    /// Executed statements.
    covered_lines: u64,
    /// Missed statements.
    missing_lines: u64,
    /// Excluded statements (`pragma: no cover`).
    excluded_lines: u64,
    /// Total control-flow branches (mandatory; `None` indicates `branch = true` was disabled!).
    num_branches: Option<u64>,
    /// Missed control-flow branches (mandatory when `branch = true`).
    missing_branches: Option<u64>,
}

/// Reads a `coverage.py` JSON file from `json_path` and enforces exact 100.00% coverage.
///
/// # Arguments
/// * `json_path` - Filesystem path to `coverage.json`.
///
/// # Returns
/// Verified [`PythonCoverageSummary`] when every function, line, and branch is covered.
///
/// # Errors
/// Returns [`RookError::Io`] on file read failure or [`RookError::PythonQualityGate`] on violation.
pub fn verify_python_coverage_file(json_path: &Path) -> RookResult<PythonCoverageSummary> {
    let raw = fs::read_to_string(json_path).map_err(|e| RookError::io_with_path(json_path, e))?;
    verify_python_coverage_json(&raw)
}

/// Parses a `coverage.py` JSON string and enforces 100.00% function, line, and branch coverage.
///
/// # Arguments
/// * `json_text` - Raw UTF-8 JSON produced by `coverage json` / `pytest --cov-branch --cov-report=json`.
///
/// # Returns
/// Verified [`PythonCoverageSummary`] when zero functions, statements, or branches are missed.
///
/// # Errors
/// Returns [`RookError::PythonQualityGate`] if JSON is malformed, zero files/statements were measured,
/// branch tracking was disabled, `excluded_lines > 0`, or any function/line/branch was missed.
pub fn verify_python_coverage_json(json_text: &str) -> RookResult<PythonCoverageSummary> {
    let export: PyCovExport =
        serde_json::from_str(json_text).map_err(|err| RookError::PythonQualityGate {
            stage: "coverage",
            detail: format!("invalid coverage.py JSON: {err}"),
        })?;

    if export.files.is_empty() {
        return Err(RookError::PythonQualityGate {
            stage: "coverage",
            detail: "Python coverage report contains 0 files".to_owned(),
        });
    }
    if export.totals.num_statements == 0 {
        return Err(RookError::PythonQualityGate {
            stage: "coverage",
            detail: "Python coverage report measured 0 statements".to_owned(),
        });
    }

    let Some(total_branches) = export.totals.num_branches else {
        return Err(RookError::PythonQualityGate {
            stage: "coverage",
            detail: "Python coverage JSON lacks `num_branches` (enable `branch = true`)".to_owned(),
        });
    };
    let Some(missed_branches) = export.totals.missing_branches else {
        return Err(RookError::PythonQualityGate {
            stage: "coverage",
            detail: "Python coverage JSON lacks `missing_branches`".to_owned(),
        });
    };

    if export.totals.excluded_lines > 0 {
        return Err(RookError::PythonQualityGate {
            stage: "coverage",
            detail: format!(
                "forbidden `pragma: no cover` exclusions detected ({} excluded lines)",
                export.totals.excluded_lines
            ),
        });
    }

    let (fn_total, fn_covered, mut violations) = inspect_python_files(&export.files);

    if export.totals.covered_lines < export.totals.num_statements {
        violations.push(format!(
            "lines {}/{} ({} missed)",
            export.totals.covered_lines, export.totals.num_statements, export.totals.missing_lines
        ));
    }
    if missed_branches > 0 {
        let cov_br = total_branches.saturating_sub(missed_branches);
        violations.push(format!(
            "branches {cov_br}/{total_branches} ({missed_branches} missed)"
        ));
    }

    if !violations.is_empty() {
        return Err(RookError::PythonQualityGate {
            stage: "coverage",
            detail: format!("Python coverage below 100%: {}", violations.join("; ")),
        });
    }

    Ok(PythonCoverageSummary {
        files_checked: export.files.len(),
        functions: MetricCounts {
            kind: CoverageMetricKind::Functions,
            count: fn_total,
            covered: fn_covered,
        },
        lines: MetricCounts {
            kind: CoverageMetricKind::Lines,
            count: export.totals.num_statements,
            covered: export.totals.covered_lines,
        },
        branches: MetricCounts {
            kind: CoverageMetricKind::Branches,
            count: total_branches,
            covered: total_branches,
        },
    })
}

/// Inspects per-file function, line, branch, and exclusion records in `files`.
///
/// # Arguments
/// * `files` - Deserialized per-file map from `coverage.py`.
///
/// # Returns
/// `(total_functions, covered_functions, violation_strings)`.
fn inspect_python_files(files: &BTreeMap<String, PyFileReport>) -> (u64, u64, Vec<String>) {
    let mut fn_total: u64 = 0;
    let mut fn_covered: u64 = 0;
    let mut violations = Vec::new();

    for (path, report) in files {
        if !report.excluded_lines.is_empty() {
            violations.push(format!(
                "{path}: excluded lines {:?} forbidden",
                report.excluded_lines
            ));
        }
        if !report.missing_lines.is_empty() {
            violations.push(format!("{path}: missing lines {:?}", report.missing_lines));
        }
        if report.summary.missing_branches.unwrap_or(0) > 0 {
            violations.push(format!(
                "{path}: {} missed branch(es)",
                report.summary.missing_branches.unwrap_or(0)
            ));
        }
        for (fname, fentry) in &report.functions {
            if !fname.is_empty() && fentry.summary.num_statements > 0 {
                fn_total = fn_total.saturating_add(1);
                if fentry.summary.covered_lines == fentry.summary.num_statements {
                    fn_covered = fn_covered.saturating_add(1);
                } else {
                    violations.push(format!("{path}: function `{fname}` not 100% covered"));
                }
            }
        }
    }

    // Fallback when older `coverage.py` omits `functions` map: count 1 module callable per file.
    if fn_total == 0 {
        let file_count = u64::try_from(files.len()).unwrap_or(1);
        let covered_files = u64::try_from(
            files
                .values()
                .filter(|r| r.summary.missing_lines == 0)
                .count(),
        )
        .unwrap_or(0);
        fn_total = file_count;
        fn_covered = covered_files;
    }

    (fn_total, fn_covered, violations)
}
