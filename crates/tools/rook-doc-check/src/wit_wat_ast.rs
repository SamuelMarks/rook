// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust 100% documentation & SPDX verifiers for `.wit` and `.wat` files (`rook-doc-check::wit_wat_ast`).

use crate::fs_port::{SLASH_SPDX_HEADER, WAT_SPDX_HEADER, strip_bom_and_require_spdx};

/// Enclosing WIT lexical block category.
#[derive(Clone, Copy)]
enum WitBlock {
    /// `interface <name> { ... }`.
    Interface,
    /// `world <name> { ... }`.
    World,
    /// `resource <name> { ... }`.
    Resource,
    /// `record <name> { ... }`, `variant <name> { ... }`, or `enum <name> { ... }`.
    TypeBody,
}

/// Verifies line-1 `;; SPDX-...` and non-empty `;;!` module summary on `.wat` files.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Raw `.wat` text.
/// * `violations` - Mutable violation accumulator.
pub fn check_wat_file(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let clean = strip_bom_and_require_spdx(display_path, content, WAT_SPDX_HEADER, violations);
    let has_module_doc = clean.lines().any(|line| {
        line.trim_start()
            .strip_prefix(";;!")
            .is_some_and(|rest| !rest.trim().is_empty())
    });
    if !has_module_doc {
        violations.push(format!(
            "{display_path}: missing module-level `;;!` summary comment"
        ));
    }
}

/// Verifies line-1 `// SPDX-...` and 100% `///` WIT documentation across `package`, `world`,
/// `interface`, `resource`, `record`, `variant`, `enum`, fields/cases, functions, and parameters.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Raw `.wit` text.
/// * `violations` - Mutable violation accumulator.
pub fn check_wit_file(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let clean = strip_bom_and_require_spdx(display_path, content, SLASH_SPDX_HEADER, violations);
    let mut stack: Vec<WitBlock> = Vec::new();
    let mut pending_doc = String::new();

    for raw_line in clean.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(doc_line) = trimmed.strip_prefix("///") {
            pending_doc.push_str(doc_line.trim());
            pending_doc.push('\n');
            continue;
        }
        if trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with('}') {
            let _ = stack.pop();
            pending_doc.clear();
            continue;
        }
        if trimmed.starts_with("use ") {
            pending_doc.clear();
            continue;
        }
        check_wit_statement(display_path, trimmed, &mut stack, &pending_doc, violations);
        pending_doc.clear();
    }
}

/// Validates a single non-comment WIT declaration or member statement against `pending_doc`.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `trimmed` - Trimmed WIT statement line.
/// * `stack` - Active [`WitBlock`] nesting stack.
/// * `pending_doc` - Preceding `///` documentation text.
/// * `violations` - Mutable violation accumulator.
fn check_wit_statement(
    display_path: &str,
    trimmed: &str,
    stack: &mut Vec<WitBlock>,
    pending_doc: &str,
    violations: &mut Vec<String>,
) {
    let has_doc = !pending_doc.trim().is_empty();
    for (kw, blk) in [
        ("interface ", Some(WitBlock::Interface)),
        ("world ", Some(WitBlock::World)),
        ("resource ", Some(WitBlock::Resource)),
        ("record ", Some(WitBlock::TypeBody)),
        ("variant ", Some(WitBlock::TypeBody)),
        ("enum ", Some(WitBlock::TypeBody)),
        ("package ", None),
    ] {
        if let Some(rest) = trimmed.strip_prefix(kw) {
            let name = rest
                .split([' ', '{', ';'])
                .next()
                .unwrap_or("unknown")
                .trim();
            if !has_doc {
                violations.push(format!(
                    "{display_path}: WIT {kw}{name} is missing `///` docs"
                ));
            }
            if let Some(b) = blk
                && trimmed.ends_with('{')
            {
                stack.push(b);
            }
            return;
        }
    }

    match stack.last().copied() {
        Some(WitBlock::TypeBody | WitBlock::World) => {
            if !has_doc {
                violations.push(format!(
                    "{display_path}: WIT member `{trimmed}` is missing `///` docs"
                ));
            }
        }
        Some(WitBlock::Interface | WitBlock::Resource) => {
            check_wit_callable(display_path, trimmed, pending_doc, violations);
        }
        None => {}
    }
}

/// Checks `///` docs and backtick-quoted parameter mentions on a WIT `func` or `constructor`.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `trimmed` - WIT callable line.
/// * `pending_doc` - Preceding `///` documentation text.
/// * `violations` - Mutable violation accumulator.
fn check_wit_callable(
    display_path: &str,
    trimmed: &str,
    pending_doc: &str,
    violations: &mut Vec<String>,
) {
    let fn_name = trimmed.split([':', '(']).next().unwrap_or(trimmed).trim();
    if pending_doc.trim().is_empty() {
        violations.push(format!(
            "{display_path}: WIT callable `{fn_name}` is missing `///` docs"
        ));
        return;
    }
    if let Some((_, after_open)) = trimmed.split_once('(')
        && let Some((params_raw, _)) = after_open.split_once(')')
    {
        for part in params_raw.split(',') {
            let p_trim = part.trim();
            if let Some((pname, _)) = p_trim.split_once(':') {
                let clean_p = pname.trim();
                let needle = format!("`{clean_p}`");
                if !pending_doc.contains(&needle) {
                    violations.push(format!(
                        "{display_path}: WIT callable `{fn_name}` does not document parameter `{clean_p}`"
                    ));
                }
            }
        }
    }
}
