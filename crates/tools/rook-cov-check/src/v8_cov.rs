// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed `NODE_V8_COVERAGE` 100.00% function and block/branch verifier (`rook-cov-check::v8_cov`).

use crate::{CoverageMetricKind, MetricCounts};
use rook_error::{RookError, RookResult};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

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

/// Strongly-typed `NODE_V8_COVERAGE` process JSON envelope.
#[derive(Debug, Deserialize)]
struct V8CovExport {
    /// Per-script coverage records captured by V8.
    result: Vec<V8ScriptRecord>,
}

/// Single V8 script coverage record inside `result[]`.
#[derive(Debug, Deserialize)]
struct V8ScriptRecord {
    /// Script module URL (`file:///...` or `node:...`).
    #[serde(default)]
    url: String,
    /// Optional function coverage array (mandatory for matched target scripts).
    functions: Option<Vec<V8FunctionRecord>>,
}

/// Single V8 function coverage record inside `script.functions[]`.
#[derive(Debug, Deserialize)]
struct V8FunctionRecord {
    /// JavaScript function name (empty or absent for top-level/anonymous closures).
    #[serde(rename = "functionName")]
    function_name: Option<String>,
    /// Whether V8 collected block/branch granularity (`false` is rejected).
    #[serde(rename = "isBlockCoverage")]
    is_block_coverage: Option<bool>,
    /// Byte-offset execution count ranges (index `0` is the outer function span).
    ranges: Option<Vec<V8RangeRecord>>,
}

/// Strongly-typed V8 byte-offset execution count range.
#[derive(Debug, Clone, Copy, Deserialize)]
struct V8RangeRecord {
    /// Inclusive UTF-16/byte start offset.
    #[serde(rename = "startOffset")]
    start_offset: u64,
    /// Exclusive UTF-16/byte end offset.
    #[serde(rename = "endOffset")]
    end_offset: u64,
    /// Execution hit count (`>= 1` required for 100% coverage).
    count: u64,
}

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
        let export: V8CovExport =
            serde_json::from_str(raw).map_err(|err| RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("invalid V8 coverage JSON: {err}"),
            })?;
        for script in &export.result {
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
/// * `script` - Strongly-typed [`V8ScriptRecord`] entry.
/// * `required_suffixes` - Target script suffixes to match against `script.url`.
/// * `fn_hits` - Aggregated outer function hit map.
/// * `range_hits` - Aggregated block/branch range hit map.
///
/// # Returns
/// `Ok(())` when the script entry is skipped or accumulated cleanly.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if matched script fields are missing or lack block coverage.
fn accumulate_v8_script(
    script: &V8ScriptRecord,
    required_suffixes: &[&str],
    fn_hits: &mut BTreeMap<V8RangeKey, u64>,
    range_hits: &mut BTreeMap<V8RangeKey, u64>,
) -> RookResult<()> {
    let Some(&matched_suffix) = required_suffixes
        .iter()
        .find(|&&suf| script.url.ends_with(suf))
    else {
        return Ok(());
    };
    let funcs = script
        .functions
        .as_ref()
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "rook-cov-check",
            message: format!("missing `functions` array for `{matched_suffix}`"),
        })?;

    for fobj in funcs {
        if fobj.is_block_coverage == Some(false) {
            return Err(RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("non-block V8 coverage reported for `{matched_suffix}`"),
            });
        }
        let fname = fobj.function_name.as_deref().unwrap_or("<anon>").to_owned();
        let ranges = fobj
            .ranges
            .as_ref()
            .filter(|arr| !arr.is_empty())
            .ok_or_else(|| RookError::ToolQualityGate {
                tool: "rook-cov-check",
                message: format!("missing non-empty `ranges` on `{matched_suffix}:{fname}`"),
            })?;

        for (idx, robj) in ranges.iter().enumerate() {
            let key = (
                matched_suffix.to_owned(),
                fname.clone(),
                robj.start_offset,
                robj.end_offset,
            );
            if idx == 0 {
                let entry = fn_hits.entry(key.clone()).or_insert(0);
                *entry = entry.saturating_add(robj.count);
            }
            let r_entry = range_hits.entry(key).or_insert(0);
            *r_entry = r_entry.saturating_add(robj.count);
        }
    }
    Ok(())
}
