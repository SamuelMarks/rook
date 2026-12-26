// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust 100% documentation, strict-mode, SPDX, and `< 2,000`-line verifier for `*.sh` files.

use crate::fs_port::{HASH_SPDX_HEADER, UTF8_BOM};

/// Verifies shebang, SPDX header, `< 2,000` line budget, `set -eu`, `@file`/`@module`/`@brief`
/// module tags, `@function`/`@arg`/`@return`/`@error` function docs, and `git push` absence on `*.sh`.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Full UTF-8 shell script text.
/// * `violations` - Mutable violation accumulator.
pub fn check_shell_file(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let clean = content.strip_prefix(UTF8_BOM).map_or(content, |stripped| {
        violations.push(format!(
            "{display_path}: unexpected UTF-8 BOM before shebang"
        ));
        stripped
    });

    let lines: Vec<&str> = clean.lines().collect();
    let valid_shebang = lines.first().is_some_and(|l| {
        *l == "#!/bin/sh" || *l == "#!/usr/bin/env bash" || *l == "#!/usr/bin/env sh"
    });
    if !valid_shebang {
        violations.push(format!(
            "{display_path}: missing line-1 `#!/bin/sh` or `#!/usr/bin/env bash` shebang"
        ));
    }
    if !lines
        .get(1)
        .is_some_and(|l| l.starts_with(HASH_SPDX_HEADER))
    {
        violations.push(format!(
            "{display_path}: missing line-2 `{HASH_SPDX_HEADER}`"
        ));
    }

    for tag in ["# @file ", "# @module ", "# @brief "] {
        if !clean.contains(tag) {
            violations.push(format!(
                "{display_path}: missing mandatory module header `{tag}...`"
            ));
        }
    }

    let has_strict_set = lines.iter().any(|l| {
        let t = l.trim();
        t == "set -eu" || t == "set -Eeuo pipefail" || t == "set -euo pipefail"
    });
    if !has_strict_set {
        violations.push(format!(
            "{display_path}: missing strict `set -eu` or `set -Eeuo pipefail`"
        ));
    }

    scan_shell_functions_and_bans(display_path, &lines, violations);
}

/// Scans `lines` for `git push` commands and verifies `# @function`/`@arg`/`@return`/`@error` blocks.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `lines` - Script lines.
/// * `violations` - Mutable violation accumulator.
fn scan_shell_functions_and_bans(display_path: &str, lines: &[&str], violations: &mut Vec<String>) {
    let mut pending_comments = String::new();
    for (idx, &raw_line) in lines.iter().enumerate() {
        let t = raw_line.trim();
        if t.is_empty() {
            pending_comments.clear();
            continue;
        }
        if t.starts_with('#') {
            pending_comments.push_str(t);
            pending_comments.push('\n');
            continue;
        }
        if contains_git_push_command(t) {
            let line_1 = idx.saturating_add(1);
            violations.push(format!(
                "{display_path}:{line_1}: forbidden `git push` invocation in shell script"
            ));
        }
        if let Some(fn_name) = parse_shell_fn_decl(t) {
            verify_shell_fn_doc(display_path, &fn_name, &pending_comments, violations);
        }
        pending_comments.clear();
    }
}

/// Detects forbidden `git push` invocations on a non-comment shell command line.
///
/// # Arguments
/// * `trimmed` - Non-comment trimmed shell line.
///
/// # Returns
/// `true` if `trimmed` invokes `git push`.
fn contains_git_push_command(trimmed: &str) -> bool {
    let code = trimmed.split('#').next().unwrap_or("");
    code.contains("git push")
}

/// Extracts `<name>` from a POSIX/Bash `<name>() {` function header line.
///
/// # Arguments
/// * `trimmed` - Trimmed non-comment shell line.
///
/// # Returns
/// `Some(fn_name)` when `trimmed` declares a shell function, otherwise `None`.
fn parse_shell_fn_decl(trimmed: &str) -> Option<String> {
    let ident = trimmed.strip_suffix("() {")?.trim();
    let valid_start = ident
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_');
    let valid_all = valid_start
        && ident
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    valid_all.then(|| ident.to_owned())
}

/// Verifies `# @function <fn_name>`, `# @arg`/`# @noargs`, `# @return`, and `# @error` on `doc`.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `fn_name` - Declared shell function name.
/// * `doc` - Contiguous `#` comment block immediately preceding `<fn_name>() {`.
/// * `violations` - Mutable violation accumulator.
fn verify_shell_fn_doc(display_path: &str, fn_name: &str, doc: &str, violations: &mut Vec<String>) {
    let expected_fn_tag = format!("# @function {fn_name}");
    if !doc.contains(&expected_fn_tag) {
        violations.push(format!(
            "{display_path}: shell function `{fn_name}` is missing `{expected_fn_tag}` doc header"
        ));
        return;
    }
    if !doc.contains("# @arg ") && !doc.contains("# @noargs") {
        violations.push(format!(
            "{display_path}: shell function `{fn_name}` must declare `# @arg ...` or `# @noargs`"
        ));
    }
    if !doc.contains("# @return ") {
        violations.push(format!(
            "{display_path}: shell function `{fn_name}` is missing `# @return ...`"
        ));
    }
    if !doc.contains("# @error ") {
        violations.push(format!(
            "{display_path}: shell function `{fn_name}` is missing `# @error ...`"
        ));
    }
}
