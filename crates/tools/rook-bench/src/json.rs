// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lossless 128-bit fixed-point `hyperfine` v1 & v2 `JSON` telemetry parser (`rook-bench::json`).
//!
//! Converts decimal and scientific-notation timing/memory numbers from `hyperfine --export-json`
//! into [`SampleStats`] using strongly-typed `serde::Deserialize` records (zero `serde_json::Value`),
//! without IEEE-754 float casts or unchecked arithmetic.

use crate::types::{ByteCount, DurationMicros, SampleStats};
use rook_error::{RookError, RookResult};
use serde::Deserialize;
use serde_json::Number;

/// Root `hyperfine --export-json` payload (v1 and v2 compatible).
#[derive(Deserialize)]
struct HyperfineDocument {
    /// Benchmark result entries exported by `hyperfine`.
    #[serde(default)]
    results: Vec<HyperfineResultEntry>,
}

/// Single command measurement entry inside [`HyperfineDocument::results`].
#[derive(Deserialize)]
struct HyperfineResultEntry {
    /// `hyperfine` 2.x nested summary block (absent in `hyperfine` 1.x).
    summary: Option<HyperfineV2Summary>,
    /// `hyperfine` 1.x median wall-clock seconds.
    median: Option<Number>,
    /// `hyperfine` 1.x sample standard deviation seconds.
    stddev: Option<Number>,
    /// `hyperfine` 1.x peak resident memory bytes.
    memory_bytes: Option<Number>,
}

/// `hyperfine` 2.x `"summary"` sub-object.
#[derive(Deserialize)]
struct HyperfineV2Summary {
    /// Required wall-clock summary block.
    time_wall_clock: Option<HyperfineStatsBlock>,
    /// Optional peak resident set memory block.
    memory_peak_resident: Option<HyperfineStatsBlock>,
}

/// Generic `{ "median": ..., "stddev": ... }` numeric block in `hyperfine` 2.x.
#[derive(Deserialize)]
struct HyperfineStatsBlock {
    /// Median measurement token.
    median: Option<Number>,
    /// Sample standard deviation token.
    stddev: Option<Number>,
}

/// Parses a non-negative `JSON` decimal or scientific-notation token into a scaled `u64` (`raw * 10^frac_digits`).
///
/// Uses exact 128-bit unsigned arithmetic with half-up rounding—avoiding floating-point precision
/// loss and upholding `as_conversions = "deny"` and `arithmetic_side_effects = "deny"`.
///
/// # Arguments
/// * `raw` - Raw `JSON` number token string (e.g. `"0.0123456"`, `"1048576.0"`, or `"4.8e-5"`).
/// * `frac_digits` - Base-10 exponent shift (`6` for seconds-to-microseconds, `0` for bytes).
/// * `context` - Diagnostic label identifying the `JSON` file or field.
///
/// # Returns
/// Scaled unsigned 64-bit integer value.
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if `raw` is empty, negative, or syntactically invalid.
pub fn parse_scaled_u64(raw: &str, frac_digits: u32, context: &str) -> RookResult<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return Err(RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!("expected non-negative decimal number, got '{raw}'"),
        });
    }

    let (mantissa_raw, exp_val) = match trimmed.split_once(['e', 'E']) {
        Some((mant, exp_str)) => {
            let parsed_exp = exp_str
                .parse::<i32>()
                .map_err(|_| RookError::BenchmarkJsonParse {
                    context: context.to_owned(),
                    message: format!("invalid exponent in number '{raw}'"),
                })?;
            (mant, parsed_exp)
        }
        None => (trimmed, 0_i32),
    };

    let mantissa = mantissa_raw.strip_prefix('+').unwrap_or(mantissa_raw);
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: format!("missing digits in number '{raw}'"),
        });
    }

    let mut acc: u128 = 0;
    for byte in int_part.bytes().chain(frac_part.bytes()) {
        if !byte.is_ascii_digit() {
            return Err(RookError::BenchmarkJsonParse {
                context: context.to_owned(),
                message: format!("non-digit character in number '{raw}'"),
            });
        }
        acc = acc
            .saturating_mul(10)
            .saturating_add(u128::from(byte.saturating_sub(b'0')));
    }

    let frac_len = i32::try_from(frac_part.len()).unwrap_or(i32::MAX);
    let target_shift = i32::try_from(frac_digits).unwrap_or(0);
    let net_exp = target_shift
        .saturating_add(exp_val)
        .saturating_sub(frac_len);

    if net_exp >= 0 {
        for _ in 0..net_exp {
            acc = acc.saturating_mul(10);
        }
    } else {
        let down = net_exp.unsigned_abs();
        for _ in 1..down {
            acc = acc.checked_div(10).unwrap_or(0);
        }
        acc = acc.saturating_add(5).checked_div(10).unwrap_or(0);
    }

    Ok(u64::try_from(acc).unwrap_or(u64::MAX))
}

/// Scales a required `serde_json::Number` token by `10^frac_digits`.
///
/// # Arguments
/// * `num_opt` - Optional parsed JSON [`Number`].
/// * `key` - Field name for diagnostics.
/// * `frac_digits` - Base-10 exponent shift.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Scaled `u64` value.
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if `num_opt` is `None` or negative.
fn require_scaled_num(
    num_opt: Option<&Number>,
    key: &str,
    frac_digits: u32,
    context: &str,
) -> RookResult<u64> {
    let num = num_opt.ok_or_else(|| RookError::BenchmarkJsonParse {
        context: context.to_owned(),
        message: format!("missing numeric field '{key}'"),
    })?;
    parse_scaled_u64(&num.to_string(), frac_digits, context)
}

/// Scales an optional `serde_json::Number` token by `10^frac_digits` (defaulting to `0`).
///
/// # Arguments
/// * `num_opt` - Optional parsed JSON [`Number`].
/// * `frac_digits` - Base-10 exponent shift.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Scaled `u64` value, or `0` when absent.
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if present and negative.
fn optional_scaled_num(
    num_opt: Option<&Number>,
    frac_digits: u32,
    context: &str,
) -> RookResult<u64> {
    num_opt.map_or(Ok(0), |num| {
        parse_scaled_u64(&num.to_string(), frac_digits, context)
    })
}

/// Parses a `hyperfine --export-json` payload (supporting both `hyperfine` 2.x and 1.x schemas).
///
/// # Arguments
/// * `context` - `JSON` file path or diagnostic label.
/// * `json_text` - Raw UTF-8 `JSON` payload exported by `hyperfine`.
///
/// # Returns
/// Parsed [`SampleStats`] containing median/stddev microseconds and median Peak `RSS` bytes.
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if `json_text` is invalid `JSON` or lacks timing fields.
pub fn parse_hyperfine_json(context: &str, json_text: &str) -> RookResult<SampleStats> {
    let doc: HyperfineDocument =
        serde_json::from_str(json_text).map_err(|err| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: err.to_string(),
        })?;

    let first = doc
        .results
        .first()
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: "hyperfine JSON missing non-empty 'results' array".to_owned(),
        })?;

    if let Some(summary) = &first.summary {
        let wall =
            summary
                .time_wall_clock
                .as_ref()
                .ok_or_else(|| RookError::BenchmarkJsonParse {
                    context: context.to_owned(),
                    message: "hyperfine v2 JSON missing 'summary.time_wall_clock'".to_owned(),
                })?;
        let median_us = require_scaled_num(wall.median.as_ref(), "median", 6, context)?;
        let stddev_us = optional_scaled_num(wall.stddev.as_ref(), 6, context)?;
        let peak_rss_bytes = summary.memory_peak_resident.as_ref().map_or(Ok(0), |mem| {
            optional_scaled_num(mem.median.as_ref(), 0, context)
        })?;
        return Ok(SampleStats {
            median: DurationMicros::from_micros(median_us),
            stddev: DurationMicros::from_micros(stddev_us),
            peak_rss: ByteCount::from_bytes(peak_rss_bytes),
        });
    }

    let median_us = require_scaled_num(first.median.as_ref(), "median", 6, context)?;
    let stddev_us = optional_scaled_num(first.stddev.as_ref(), 6, context)?;
    let peak_rss_bytes = optional_scaled_num(first.memory_bytes.as_ref(), 0, context)?;
    Ok(SampleStats {
        median: DurationMicros::from_micros(median_us),
        stddev: DurationMicros::from_micros(stddev_us),
        peak_rss: ByteCount::from_bytes(peak_rss_bytes),
    })
}
