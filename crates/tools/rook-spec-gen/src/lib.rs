// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room Room-1 / Room-2 Behavioral Specification Card validator and test synthesizer (`rook-spec-gen`).
//!
//! Parses declarative `.spec` cards stored under `specs/domain_XX/` (containing behavioral
//! contracts and clean-room input/output rows with zero copyleft code) and synthesizes
//! deterministic `rook-lit` `.R` conformance test files.

use core::fmt::Write as _;
use rook_error::{RookError, RookResult};
use std::fs;
use std::path::Path;

/// Single clean-room input/expected-output assertion inside a [`SpecCard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecCase {
    /// Short identifier for the case within the specification card.
    pub case_name: String,
    /// Clean-room R expression whose `print(...)` output is checked.
    pub r_expr: String,
    /// Expected `FileCheck` line output emitted by `print(r_expr)`.
    pub expected_output: String,
}

/// Validated Room-1 Behavioral Specification Card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecCard {
    /// Unique specification card identifier (e.g., `"DOM03-SCALAR-001"`).
    pub id: String,
    /// Conformance domain number (`1..=12`).
    pub domain: u8,
    /// Concise title of the language rule.
    pub title: String,
    /// Declarative Room-1 behavioral specification prose.
    pub contract: String,
    /// Non-empty list of concrete conformance cases synthesized from the contract.
    pub cases: Vec<SpecCase>,
}

/// Parses and validates a `.spec` behavioral specification card from `spec_text`.
///
/// Format:
/// - Line 1: `# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception`
/// - Header keys: `id = ...`, `domain = 1..12`, `title = ...`, `contract = ...`
/// - Case rows: `case = <name> | <r_expr> => <expected_output>`
///
/// # Arguments
/// * `spec_text` - Raw UTF-8 `.spec` file content.
///
/// # Returns
/// Validated [`SpecCard`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if the SPDX header is missing, `domain` is outside
/// `1..=12`, required metadata keys are missing, any `case` row is malformed, or zero cases exist.
pub fn parse_spec_card(spec_text: &str) -> RookResult<SpecCard> {
    if !spec_text.starts_with("# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception") {
        return Err(RookError::ToolQualityGate {
            tool: "rook-spec-gen",
            message: "spec card missing line-1 Apache-2.0 WITH LLVM-exception SPDX header"
                .to_owned(),
        });
    }

    let mut id = String::new();
    let mut domain: Option<u8> = None;
    let mut title = String::new();
    let mut contract = String::new();
    let mut cases = Vec::new();

    for raw_line in spec_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_k, raw_v)) = trimmed.split_once('=') else {
            return Err(RookError::ToolQualityGate {
                tool: "rook-spec-gen",
                message: format!("malformed spec line `{trimmed}`"),
            });
        };
        let key = raw_k.trim();
        let val = raw_v.trim();
        match key {
            "id" => val.clone_into(&mut id),
            "domain" => {
                let parsed = val.parse::<u8>().ok().filter(|&d| (1..=12).contains(&d));
                domain = Some(parsed.ok_or_else(|| RookError::ToolQualityGate {
                    tool: "rook-spec-gen",
                    message: format!("invalid domain `{val}` (expected 1..=12)"),
                })?);
            }
            "title" => val.clone_into(&mut title),
            "contract" => val.clone_into(&mut contract),
            "case" => cases.push(parse_case_row(val)?),
            _ => {
                return Err(RookError::ToolQualityGate {
                    tool: "rook-spec-gen",
                    message: format!("unknown spec key `{key}`"),
                });
            }
        }
    }

    let resolved_domain = domain.ok_or_else(|| RookError::ToolQualityGate {
        tool: "rook-spec-gen",
        message: "spec card missing `domain`".to_owned(),
    })?;

    let any_missing = [
        id.is_empty(),
        title.is_empty(),
        contract.is_empty(),
        cases.is_empty(),
    ]
    .into_iter()
    .any(core::convert::identity);

    if any_missing {
        return Err(RookError::ToolQualityGate {
            tool: "rook-spec-gen",
            message:
                "spec card requires non-empty `id`, `title`, `contract`, and at least one `case`"
                    .to_owned(),
        });
    }

    Ok(SpecCard {
        id,
        domain: resolved_domain,
        title,
        contract,
        cases,
    })
}

/// Parses a single `<name> | <r_expr> => <expected_output>` case specification row.
///
/// # Arguments
/// * `val` - Right-hand side string following `case =`.
///
/// # Returns
/// Validated [`SpecCase`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if `|` or `=>` delimiters are missing or parts are empty.
fn parse_case_row(val: &str) -> RookResult<SpecCase> {
    let Some((name_part, rest)) = val.split_once('|') else {
        return Err(RookError::ToolQualityGate {
            tool: "rook-spec-gen",
            message: format!("case row `{val}` missing `|` delimiter"),
        });
    };
    let Some((expr_part, out_part)) = rest.split_once("=>") else {
        return Err(RookError::ToolQualityGate {
            tool: "rook-spec-gen",
            message: format!("case row `{val}` missing `=>` delimiter"),
        });
    };
    let case_name = name_part.trim().to_owned();
    let r_expr = expr_part.trim().to_owned();
    let expected_output = out_part.trim().to_owned();
    let any_part_empty = [
        case_name.is_empty(),
        r_expr.is_empty(),
        expected_output.is_empty(),
    ]
    .into_iter()
    .any(core::convert::identity);
    if any_part_empty {
        return Err(RookError::ToolQualityGate {
            tool: "rook-spec-gen",
            message: format!("case row `{val}` contains empty field"),
        });
    }
    Ok(SpecCase {
        case_name,
        r_expr,
        expected_output,
    })
}

/// Synthesizes a deterministic `rook-lit` `.R` conformance test file from `card`.
///
/// # Arguments
/// * `card` - Validated [`SpecCard`].
///
/// # Returns
/// Complete `.R` test file text with SPDX header, `# Spec-Card:` metadata, `# RUN:`, and
/// ordered `print(...)` + `# CHECK:` lines.
#[must_use]
pub fn synthesize_lit_from_card(card: &SpecCard) -> String {
    let lf = char::from(0x0A);
    let mut out = format!(
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception{lf}# Spec-Card: {} (Domain {:02}: {}){lf}# Contract: {}{lf}# RUN: %rook run %s{lf}",
        card.id, card.domain, card.title, card.contract
    );

    for (idx, c) in card.cases.iter().enumerate() {
        let directive = if idx == 0 { "CHECK" } else { "CHECK-NEXT" };
        let _ = write!(
            out,
            "# Case: {}{lf}print({}){lf}# {directive}: {}{lf}",
            c.case_name, c.r_expr, c.expected_output
        );
    }

    out
}

/// Loads a `.spec` file from `spec_path`, validates it, and writes its `.R` `rook-lit` file
/// to `output_r_path`.
///
/// # Arguments
/// * `spec_path` - Input `.spec` file path.
/// * `output_r_path` - Destination `.R` conformance test file path.
///
/// # Returns
/// Parsed [`SpecCard`] after writing `output_r_path`.
///
/// # Errors
/// Returns [`RookError::Io`] on filesystem failure or [`RookError::ToolQualityGate`] on
/// specification validation failure.
pub fn compile_spec_file(spec_path: &Path, output_r_path: &Path) -> RookResult<SpecCard> {
    let raw = fs::read_to_string(spec_path).map_err(|e| RookError::io_with_path(spec_path, e))?;
    let card = parse_spec_card(&raw)?;
    let lit_r = synthesize_lit_from_card(&card);
    fs::write(output_r_path, lit_r).map_err(|e| RookError::io_with_path(output_r_path, e))?;
    Ok(card)
}
