// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exact 100.00% function, line, region, and branch coverage verifier (`rook-cov-check`).
//!
//! Parses `llvm.coverage.json.export` payloads produced by
//! `cargo +nightly llvm-cov --workspace --branch --json` and enforces that every single
//! function, line, region, and branch in the workspace is covered (`covered == count`).

use core::fmt;
use rook_error::{RookError, RookResult};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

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

/// Verified 100.00% function and basic-block/branch range summary from `NODE_V8_COVERAGE` exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V8CoverageSummary {
    /// Number of required target `.mjs` scripts verified.
    pub scripts_checked: usize,
    /// Aggregated function hit statistics.
    pub functions: MetricCounts,
    /// Aggregated V8 block/branch range hit statistics.
    pub ranges: MetricCounts,
}

/// Composite key identifying a V8 function or block/branch byte range inside a target script.
type V8RangeKey = (String, String, u64, u64);

/// Scans all `.json` files in `cov_dir` (emitted by `NODE_V8_COVERAGE`) and enforces 100.00%
/// function and block/branch range coverage across every script in `required_suffixes`.
///
/// # Arguments
/// * `cov_dir` - Directory containing `coverage-*.json` files produced by Node/V8.
/// * `required_suffixes` - Required script URL suffixes (e.g. `["share/wasm/rook.mjs", "share/wasm/rook_worker.mjs"]`).
///
/// # Returns
/// Verified [`V8CoverageSummary`] when every function and branch range in every required script has `count > 0`.
///
/// # Errors
/// Returns [`RookError::Io`] if reading `cov_dir` fails, or [`RookError::ToolQualityGate`] if any
/// JSON file is malformed, any required script is missing, block coverage is disabled, or any range is uncovered.
pub fn verify_v8_coverage_dir(
    cov_dir: &Path,
    required_suffixes: &[&str],
) -> RookResult<V8CoverageSummary> {
    let mut paths: Vec<PathBuf> = fs::read_dir(cov_dir)
        .map_err(|e| RookError::io_with_path(cov_dir, e))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(OsStr::to_str) == Some("json"))
        .collect();
    paths.sort();
    let mut blobs = Vec::with_capacity(paths.len());
    for path in &paths {
        blobs.push(fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?);
    }
    verify_v8_coverage_json_strs(&blobs, required_suffixes)
}

/// Aggregates one or more `NODE_V8_COVERAGE` JSON payloads and enforces 100.00% function and
/// block/branch range coverage across all `required_suffixes`.
///
/// # Arguments
/// * `json_blobs` - Raw UTF-8 JSON payloads from `NODE_V8_COVERAGE`.
/// * `required_suffixes` - Non-empty list of required script URL suffixes.
///
/// # Returns
/// Verified [`V8CoverageSummary`] when all functions and block/branch ranges are 100.00% covered.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if `required_suffixes` is empty, JSON structure is invalid,
/// `isBlockCoverage` is `false`, a required script was not executed, or any range has `count == 0`.
pub fn verify_v8_coverage_json_strs(
    json_blobs: &[String],
    required_suffixes: &[&str],
) -> RookResult<V8CoverageSummary> {
    if required_suffixes.is_empty() {
        return Err(RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: "V8 coverage verification requires at least one target script".to_owned(),
        });
    }

    let mut fn_hits: BTreeMap<V8RangeKey, u64> = BTreeMap::new();
    let mut range_hits: BTreeMap<V8RangeKey, u64> = BTreeMap::new();

    for raw in json_blobs {
        let root: Value = serde_json::from_str(raw).map_err(|err| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("invalid V8 coverage JSON: {err}"),
        })?;
        let entries = root
            .get("result")
            .and_then(Value::as_array)
            .ok_or_else(|| RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: "missing `result` array in V8 coverage JSON".to_owned(),
            })?;
        for script in entries {
            accumulate_v8_script(script, required_suffixes, &mut fn_hits, &mut range_hits)?;
        }
    }

    for &req in required_suffixes {
        let present = fn_hits
            .keys()
            .any(|(script_key, _, _, _)| script_key == req);
        if !present {
            return Err(RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("required V8 script `{req}` missing from coverage export"),
            });
        }
    }

    let fn_total = u64::try_from(fn_hits.len()).unwrap_or(0);
    let fn_cov = u64::try_from(fn_hits.values().filter(|&&c| c > 0).count()).unwrap_or(0);
    let rng_total = u64::try_from(range_hits.len()).unwrap_or(0);
    let rng_cov = u64::try_from(range_hits.values().filter(|&&c| c > 0).count()).unwrap_or(0);

    let missed: Vec<String> = range_hits
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|((script, fname, start, end), _)| format!("{script}:{fname}[{start}..{end}]"))
        .collect();

    if !missed.is_empty() {
        return Err(RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("V8 coverage below 100%: missed {}", missed.join(", ")),
        });
    }

    Ok(V8CoverageSummary {
        scripts_checked: required_suffixes.len(),
        functions: MetricCounts {
            kind: CoverageMetricKind::Functions,
            count: fn_total,
            covered: fn_cov,
        },
        ranges: MetricCounts {
            kind: CoverageMetricKind::Branches,
            count: rng_total,
            covered: rng_cov,
        },
    })
}

/// Accumulates function and block-range hit counts for one matched V8 script record.
///
/// # Arguments
/// * `script` - Single object inside `result[]`.
/// * `required_suffixes` - Target script suffixes to match against `script["url"]`.
/// * `fn_hits` - Aggregated outer function hit map.
/// * `range_hits` - Aggregated block/branch range hit map.
///
/// # Returns
/// `Ok(())` when the script entry is skipped or accumulated cleanly.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if matched script fields are malformed or lack block coverage.
fn accumulate_v8_script(
    script: &Value,
    required_suffixes: &[&str],
    fn_hits: &mut BTreeMap<V8RangeKey, u64>,
    range_hits: &mut BTreeMap<V8RangeKey, u64>,
) -> RookResult<()> {
    let url = script.get("url").and_then(Value::as_str).unwrap_or("");
    let Some(&matched_suffix) = required_suffixes.iter().find(|&&suf| url.ends_with(suf)) else {
        return Ok(());
    };
    let funcs = script
        .get("functions")
        .and_then(Value::as_array)
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("missing `functions` array for `{matched_suffix}`"),
        })?;

    for fobj in funcs {
        if fobj.get("isBlockCoverage").and_then(Value::as_bool) == Some(false) {
            return Err(RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("non-block V8 coverage reported for `{matched_suffix}`"),
            });
        }
        let fname = fobj
            .get("functionName")
            .and_then(Value::as_str)
            .unwrap_or("<anon>")
            .to_owned();
        let ranges = fobj
            .get("ranges")
            .and_then(Value::as_array)
            .filter(|arr| !arr.is_empty())
            .ok_or_else(|| RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("missing non-empty `ranges` on `{matched_suffix}:{fname}`"),
            })?;

        for (idx, robj) in ranges.iter().enumerate() {
            let (start, end, count) = extract_v8_range_tuple(robj, matched_suffix)?;
            let key = (matched_suffix.to_owned(), fname.clone(), start, end);
            if idx == 0 {
                let entry = fn_hits.entry(key.clone()).or_insert(0);
                *entry = entry.saturating_add(count);
            }
            let r_entry = range_hits.entry(key).or_insert(0);
            *r_entry = r_entry.saturating_add(count);
        }
    }
    Ok(())
}

/// Extracts `(startOffset, endOffset, count)` `u64` integers from a V8 range JSON object.
///
/// # Arguments
/// * `robj` - Single V8 range JSON object.
/// * `script_label` - Script identifier for error messages.
///
/// # Returns
/// `(start_offset, end_offset, hit_count)`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if any integer field is missing.
fn extract_v8_range_tuple(robj: &Value, script_label: &str) -> RookResult<(u64, u64, u64)> {
    let start = robj
        .get("startOffset")
        .and_then(Value::as_u64)
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("missing `startOffset` in `{script_label}`"),
        })?;
    let end = robj
        .get("endOffset")
        .and_then(Value::as_u64)
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("missing `endOffset` in `{script_label}`"),
        })?;
    let count =
        robj.get("count")
            .and_then(Value::as_u64)
            .ok_or_else(|| RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("missing `count` in `{script_label}`"),
            })?;
    Ok((start, end, count))
}
