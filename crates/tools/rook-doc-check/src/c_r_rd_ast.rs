// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust 100% documentation & SPDX verifiers for `.h`, bundled stdlib `.R`, and `.Rd` files.

use crate::fs_port::{
    C_HEADER_SPDX_HEADER, HASH_SPDX_HEADER, RD_SPDX_HEADER, strip_bom_and_require_spdx,
};
use crate::jsts_ast::collect_jsdoc_block;

/// Verifies line-1 `/* SPDX-... */`, `@file` Doxygen header, and 100% Doxygen coverage across
/// `typedef`, `struct`, `enum`, fields/enumerators, and C function prototypes in `.h` files.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Raw `.h` header text.
/// * `violations` - Mutable violation accumulator.
pub fn check_c_header_file(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let clean = strip_bom_and_require_spdx(display_path, content, C_HEADER_SPDX_HEADER, violations);
    if !clean.contains("@file ") {
        violations.push(format!(
            "{display_path}: missing file-level `/** @file ... */` Doxygen header"
        ));
    }
    let lines: Vec<&str> = clean.lines().collect();
    let mut idx: usize = 0;
    let mut pending_doc = String::new();
    let mut in_aggregate = false;

    while let Some(&raw_line) = lines.get(idx) {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || idx == 0 || trimmed.starts_with('#') || trimmed == "extern \"C\" {"
        {
            idx = idx.saturating_add(1);
            continue;
        }
        if let Some(after_open) = trimmed.strip_prefix("/**") {
            let (doc_block, next_idx) = collect_jsdoc_block(&lines, idx, after_open);
            pending_doc = doc_block;
            idx = next_idx;
            continue;
        }
        if let Some(triple) = trimmed.strip_prefix("///") {
            pending_doc.push_str(triple.trim());
            pending_doc.push('\n');
            idx = idx.saturating_add(1);
            continue;
        }
        if trimmed.starts_with('}') {
            in_aggregate = false;
            pending_doc.clear();
            idx = idx.saturating_add(1);
            continue;
        }
        if in_aggregate {
            if pending_doc.trim().is_empty() {
                violations.push(format!(
                    "{display_path}: C member `{trimmed}` is missing Doxygen docs"
                ));
            }
            pending_doc.clear();
            idx = idx.saturating_add(1);
            continue;
        }
        check_c_top_decl(
            display_path,
            trimmed,
            &mut in_aggregate,
            &pending_doc,
            violations,
        );
        pending_doc.clear();
        idx = idx.saturating_add(1);
    }
}

/// Validates a top-level C `typedef`, `struct`, `enum`, or function prototype against `pending_doc`.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `trimmed` - Trimmed C declaration line.
/// * `in_aggregate` - Set to `true` when `trimmed` opens a multi-line `{` aggregate body.
/// * `pending_doc` - Preceding Doxygen comment block.
/// * `violations` - Mutable violation accumulator.
fn check_c_top_decl(
    display_path: &str,
    trimmed: &str,
    in_aggregate: &mut bool,
    pending_doc: &str,
    violations: &mut Vec<String>,
) {
    let has_doc = !pending_doc.trim().is_empty();
    if trimmed.starts_with("typedef ")
        || trimmed.starts_with("struct ")
        || trimmed.starts_with("enum ")
    {
        if !has_doc {
            violations.push(format!(
                "{display_path}: C type `{trimmed}` is missing Doxygen docs"
            ));
        }
        if trimmed.ends_with('{') {
            *in_aggregate = true;
        }
        return;
    }
    if let Some((before_open, after_open)) = trimmed.split_once('(')
        && let Some((params_raw, _)) = after_open.split_once(')')
    {
        let fn_name = before_open
            .split_whitespace()
            .last()
            .unwrap_or(before_open)
            .trim_start_matches('*');
        if !has_doc {
            violations.push(format!(
                "{display_path}: C function `{fn_name}` is missing Doxygen docs"
            ));
            return;
        }
        let p_clean = params_raw.trim();
        if !p_clean.is_empty() && p_clean != "void" {
            for part in p_clean.split(',') {
                let pname = part
                    .split_whitespace()
                    .last()
                    .unwrap_or("")
                    .trim_start_matches('*')
                    .trim();
                let tag = format!("@param {pname}");
                if !pending_doc.contains(&tag) {
                    violations.push(format!(
                        "{display_path}: C function `{fn_name}` missing `{tag}`"
                    ));
                }
            }
        }
        let is_void_ret = before_open
            .strip_suffix(fn_name)
            .unwrap_or(before_open)
            .trim()
            .ends_with("void");
        if !is_void_ret && !pending_doc.contains("@return") {
            violations.push(format!(
                "{display_path}: C function `{fn_name}` missing `@return`"
            ));
        }
    }
}

/// Verifies SPDX, `@module`, and `#'` roxygen doc coverage across bundled `library/**/*.R` files.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Raw `.R` stdlib module text.
/// * `violations` - Mutable violation accumulator.
pub fn check_r_stdlib_file(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let clean = strip_bom_and_require_spdx(display_path, content, HASH_SPDX_HEADER, violations);
    if !clean.contains("@module ") {
        violations.push(format!(
            "{display_path}: missing file-level `#' @module ...` header"
        ));
    }
    let mut pending_doc = String::new();
    for raw_line in clean.lines() {
        if raw_line.starts_with(' ') || raw_line.trim().is_empty() {
            continue;
        }
        let trimmed = raw_line.trim();
        if let Some(rox) = trimmed.strip_prefix("#'") {
            pending_doc.push_str(rox.trim());
            pending_doc.push('\n');
            continue;
        }
        if trimmed.starts_with('#') || trimmed.starts_with('}') {
            continue;
        }
        check_r_top_item(display_path, trimmed, &pending_doc, violations);
        pending_doc.clear();
    }
}

/// Validates a column-0 R stdlib function or class declaration against `pending_doc`.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `trimmed` - Column-0 R declaration line.
/// * `pending_doc` - Accumulated `#'` roxygen text.
/// * `violations` - Mutable violation accumulator.
fn check_r_top_item(
    display_path: &str,
    trimmed: &str,
    pending_doc: &str,
    violations: &mut Vec<String>,
) {
    let has_doc = !pending_doc.trim().is_empty();
    if let Some((lhs, rhs)) = trimmed.split_once("<-") {
        let name = lhs.trim();
        let rhs_trim = rhs.trim();
        if let Some(after_fn) = rhs_trim.strip_prefix("function(")
            && let Some((params_raw, _)) = after_fn.split_once(')')
        {
            if !has_doc {
                violations.push(format!(
                    "{display_path}: R function `{name}` is missing `#'` docs"
                ));
                return;
            }
            for part in params_raw.split(',') {
                let pname = part.split('=').next().unwrap_or("").trim();
                if !pname.is_empty() {
                    let tag = format!("@param {pname}");
                    if !pending_doc.contains(&tag) {
                        violations.push(format!(
                            "{display_path}: R function `{name}` missing `{tag}`"
                        ));
                    }
                }
            }
            if !pending_doc.contains("@returns") {
                violations.push(format!(
                    "{display_path}: R function `{name}` missing `@returns`"
                ));
            }
            return;
        }
    }
    if (trimmed.starts_with("setClass(")
        || trimmed.starts_with("setGeneric(")
        || trimmed.starts_with("setMethod("))
        && !has_doc
    {
        violations.push(format!(
            "{display_path}: R S4 declaration `{trimmed}` is missing `#'` docs"
        ));
    }
}

/// Verifies line-1 `% SPDX-...`, mandatory `\name{`, `\title{`, `\description{` sections, and
/// balanced `{` / `}` braces on `.Rd` manual files.
///
/// # Arguments
/// * `display_path` - Human-readable `.Rd` file path for diagnostics.
/// * `content` - Raw `.Rd` UTF-8 file text.
/// * `violations` - Mutable violation accumulator.
pub fn check_rd_file(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let clean = strip_bom_and_require_spdx(display_path, content, RD_SPDX_HEADER, violations);
    for required_tag in ["\\name{", "\\title{", "\\description{"] {
        if !clean.contains(required_tag) {
            violations.push(format!(
                "{display_path}: .Rd file is missing mandatory `{required_tag}...}}` section"
            ));
        }
    }

    let mut depth: i32 = 0;
    let mut saw_underflow = false;
    for line in clean.lines() {
        let mut chars = line.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => {
                    let _ = chars.next();
                }
                '%' => break,
                '{' => depth = depth.saturating_add(1),
                '}' => {
                    if depth == 0 {
                        saw_underflow = true;
                    } else {
                        depth = depth.saturating_sub(1);
                    }
                }
                _ => {}
            }
        }
    }
    if saw_underflow || depth != 0 {
        violations.push(format!(
            "{display_path}: .Rd file has unbalanced `{{` / `}}` braces"
        ));
    }
}
