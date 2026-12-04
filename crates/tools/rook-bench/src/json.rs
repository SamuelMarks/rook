// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lossless 128-bit fixed-point `hyperfine` v1 & v2 `JSON` telemetry parser (`rook-bench::json`).
//!
//! Converts decimal and scientific-notation timing/memory numbers from `hyperfine --export-json`
//! into [`SampleStats`] without IEEE-754 float casts or unchecked arithmetic.

use crate::types::{ByteCount, DurationMicros, SampleStats};
use rook_error::{RookError, RookResult};
use serde_json::Value;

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

/// Extracts a required numeric field `key` from `obj` and scales it by `10^frac_digits`.
///
/// # Arguments
/// * `obj` - Parent `JSON` object [`Value`].
/// * `key` - Required property name.
/// * `frac_digits` - Base-10 exponent shift.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Scaled `u64` value.
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if `key` is missing, non-numeric, or negative.
fn extract_required_scaled(
    obj: &Value,
    key: &str,
    frac_digits: u32,
    context: &str,
) -> RookResult<u64> {
    let num =
        obj.get(key)
            .and_then(Value::as_number)
            .ok_or_else(|| RookError::BenchmarkJsonParse {
                context: context.to_owned(),
                message: format!("missing numeric field '{key}'"),
            })?;
    parse_scaled_u64(&num.to_string(), frac_digits, context)
}

/// Extracts an optional numeric field `key` from `obj` (defaulting to `0` when absent or `null`).
///
/// # Arguments
/// * `obj` - Parent `JSON` object [`Value`].
/// * `key` - Optional property name.
/// * `frac_digits` - Base-10 exponent shift.
/// * `context` - Diagnostic context label.
///
/// # Returns
/// Scaled `u64` value, or `0` when absent/`null`.
///
/// # Errors
/// Returns [`RookError::BenchmarkJsonParse`] if `key` is a negative or malformed number.
fn extract_optional_scaled(
    obj: &Value,
    key: &str,
    frac_digits: u32,
    context: &str,
) -> RookResult<u64> {
    obj.get(key)
        .and_then(Value::as_number)
        .map_or(Ok(0), |num| {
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
    let doc: Value =
        serde_json::from_str(json_text).map_err(|err| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: err.to_string(),
        })?;

    let first = doc
        .get("results")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| RookError::BenchmarkJsonParse {
            context: context.to_owned(),
            message: "hyperfine JSON missing non-empty 'results' array".to_owned(),
        })?;

    if let Some(summary) = first.get("summary") {
        let wall = summary
            .get("time_wall_clock")
            .ok_or_else(|| RookError::BenchmarkJsonParse {
                context: context.to_owned(),
                message: "hyperfine v2 JSON missing 'summary.time_wall_clock'".to_owned(),
            })?;
        let median_us = extract_required_scaled(wall, "median", 6, context)?;
        let stddev_us = extract_optional_scaled(wall, "stddev", 6, context)?;
        let peak_rss_bytes = summary.get("memory_peak_resident").map_or(Ok(0), |mem| {
            extract_optional_scaled(mem, "median", 0, context)
        })?;
        return Ok(SampleStats {
            median: DurationMicros::from_micros(median_us),
            stddev: DurationMicros::from_micros(stddev_us),
            peak_rss: ByteCount::from_bytes(peak_rss_bytes),
        });
    }

    let median_us = extract_required_scaled(first, "median", 6, context)?;
    let stddev_us = extract_optional_scaled(first, "stddev", 6, context)?;
    let peak_rss_bytes = extract_optional_scaled(first, "memory_bytes", 0, context)?;
    Ok(SampleStats {
        median: DurationMicros::from_micros(median_us),
        stddev: DurationMicros::from_micros(stddev_us),
        peak_rss: ByteCount::from_bytes(peak_rss_bytes),
    })
}
