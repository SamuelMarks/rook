// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Physical line-budget checks enforcing `< 2,000` lines per file (`rook-doc-check::line_budget`).

/// Hard ceiling (`1,999` physical lines) guaranteeing `< 2,000` lines per source file.
pub const MAX_SOURCE_LINES: usize = 1_999;

/// Alias for [`MAX_SOURCE_LINES`] (`1,999` physical lines).
pub const HARD_MAX_SOURCE_LINES: usize = MAX_SOURCE_LINES;

/// Advisory modular target budget (`1,200` physical lines) leaving ample room for docs and tests.
pub const SOFT_MAX_SOURCE_LINES: usize = 1_200;

/// Checks `content` physical line count against `max_lines`, appending a violation when exceeded.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Full UTF-8 source text.
/// * `max_lines` - Maximum permitted line count (`> 0`).
/// * `violations` - Mutable violation accumulator.
pub fn check_line_budget(
    display_path: &str,
    content: &str,
    max_lines: usize,
    violations: &mut Vec<String>,
) {
    let observed = content.lines().count();
    if observed > max_lines {
        violations.push(format!(
            "{display_path}: file has {observed} lines, exceeding maximum budget of {max_lines} lines"
        ));
    }
}
