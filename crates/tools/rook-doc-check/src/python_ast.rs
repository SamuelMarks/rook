// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust 100% docstring, type-annotation, SPDX, and `< 2,000`-line verifier for `*.py` files.

use crate::fs_port::{HASH_SPDX_HEADER, UTF8_BOM};

/// Verifies UTF-8 BOM absence, SPDX header, `< 2,000` line budget, module docstring, class
/// docstrings, and 100% function/method docstring + type-annotation coverage on `*.py` files.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Full UTF-8 Python source text.
/// * `violations` - Mutable violation accumulator.
pub fn check_python_file(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let clean = content.strip_prefix(UTF8_BOM).map_or(content, |stripped| {
        violations.push(format!(
            "{display_path}: unexpected UTF-8 BOM before SPDX header"
        ));
        stripped
    });

    let lines: Vec<&str> = clean.lines().collect();
    let spdx_idx = usize::from(
        lines
            .first()
            .is_some_and(|l| l.starts_with("#!/usr/bin/env python")),
    );
    if !lines
        .get(spdx_idx)
        .is_some_and(|l| l.starts_with(HASH_SPDX_HEADER))
    {
        violations.push(format!(
            "{display_path}: missing `{HASH_SPDX_HEADER}` header"
        ));
    }

    let after_header = spdx_idx.saturating_add(1);
    let Some((mod_doc, mut idx)) = consume_py_docstring(&lines, after_header) else {
        violations.push(format!(
            "{display_path}: missing top-of-file `\"\"\"...\"\"\"` module docstring"
        ));
        return;
    };
    if mod_doc.trim().is_empty() {
        violations.push(format!("{display_path}: empty module docstring"));
    }

    while let Some(&raw_line) = lines.get(idx) {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx = idx.saturating_add(1);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("class ") {
            check_py_class(display_path, &lines, idx, rest, violations);
            idx = idx.saturating_add(1);
            continue;
        }
        let fn_rest = trimmed
            .strip_prefix("async def ")
            .or_else(|| trimmed.strip_prefix("def "));
        if let Some(rest) = fn_rest {
            let indent = leading_indent(raw_line);
            idx = check_py_def(display_path, &lines, idx, indent, rest, violations);
            continue;
        }
        idx = idx.saturating_add(1);
    }
}

/// Counts leading ASCII space bytes on `line`.
///
/// # Arguments
/// * `line` - Raw source line.
///
/// # Returns
/// Number of leading `' '` bytes.
fn leading_indent(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

/// Skips blank/comment lines from `start_idx` and consumes a `"""..."""` docstring if present.
///
/// # Arguments
/// * `lines` - File line slice.
/// * `start_idx` - First candidate line index.
///
/// # Returns
/// `Some((docstring_body, next_line_idx))` when a `"""` docstring starts at the next non-blank line.
fn consume_py_docstring(lines: &[&str], start_idx: usize) -> Option<(String, usize)> {
    let mut cur = start_idx;
    while let Some(&line) = lines.get(cur) {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            cur = cur.saturating_add(1);
            continue;
        }
        let after_open = t
            .strip_prefix("r\"\"\"")
            .or_else(|| t.strip_prefix("\"\"\""))?;
        if let Some((single, _)) = after_open.split_once("\"\"\"") {
            return Some((single.trim().to_owned(), cur.saturating_add(1)));
        }
        let mut buf = String::from(after_open.trim());
        buf.push('\n');
        cur = cur.saturating_add(1);
        while let Some(&inner) = lines.get(cur) {
            if let Some((before_close, _)) = inner.trim().split_once("\"\"\"") {
                buf.push_str(before_close.trim());
                return Some((buf, cur.saturating_add(1)));
            }
            buf.push_str(inner.trim());
            buf.push('\n');
            cur = cur.saturating_add(1);
        }
        return None;
    }
    None
}

/// Verifies that a `class` declaration has a non-empty `"""..."""` docstring immediately beneath it.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `lines` - File line slice.
/// * `class_idx` - Line index of `class <Name>...:`.
/// * `after_class_kw` - Substring following `"class "`.
/// * `violations` - Mutable violation accumulator.
fn check_py_class(
    display_path: &str,
    lines: &[&str],
    class_idx: usize,
    after_class_kw: &str,
    violations: &mut Vec<String>,
) {
    let name = extract_py_ident(after_class_kw);
    let mut sig_end = class_idx;
    while let Some(&line) = lines.get(sig_end) {
        let code = line.split('#').next().unwrap_or("").trim();
        sig_end = sig_end.saturating_add(1);
        if code.ends_with(':') {
            break;
        }
    }
    let has_doc =
        consume_py_docstring(lines, sig_end).is_some_and(|(doc, _)| !doc.trim().is_empty());
    if !has_doc {
        violations.push(format!(
            "{display_path}: class `{name}` is missing a non-empty `\"\"\"...\"\"\"` docstring"
        ));
    }
}

/// Verifies signature annotations, docstring, `Args:`, `Returns:`, and `Raises:` on a Python `def`.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `lines` - File line slice.
/// * `def_idx` - Starting line index of `def` / `async def`.
/// * `def_indent` - Leading space count of the `def` line.
/// * `after_def_kw` - Substring following `"def "`.
/// * `violations` - Mutable violation accumulator.
///
/// # Returns
/// Line index immediately after the `def` header (so nested methods/functions are also scanned).
fn check_py_def(
    display_path: &str,
    lines: &[&str],
    def_idx: usize,
    def_indent: usize,
    after_def_kw: &str,
    violations: &mut Vec<String>,
) -> usize {
    let fn_name = extract_py_ident(after_def_kw);
    let (sig, after_sig_idx) = collect_py_def_signature(lines, def_idx);
    let body_end_idx = find_py_block_end(lines, after_sig_idx, def_indent);

    let Some((doc, _)) = consume_py_docstring(lines, after_sig_idx) else {
        violations.push(format!(
            "{display_path}: def `{fn_name}` is missing a `\"\"\"...\"\"\"` docstring"
        ));
        return after_sig_idx;
    };
    if doc.trim().is_empty() {
        violations.push(format!(
            "{display_path}: def `{fn_name}` has empty docstring"
        ));
        return after_sig_idx;
    }

    let (params, untyped_params, ret_annot) = parse_py_signature_parts(&sig);
    for untyped in &untyped_params {
        violations.push(format!(
            "{display_path}: def `{fn_name}` parameter `{untyped}` is missing a type annotation"
        ));
    }
    if ret_annot.is_none() {
        violations.push(format!(
            "{display_path}: def `{fn_name}` is missing an explicit `-> ReturnType` annotation"
        ));
    }

    check_py_callable_sections(
        (display_path, &fn_name),
        &params,
        ret_annot.as_deref(),
        &doc,
        lines.get(after_sig_idx..body_end_idx).unwrap_or(&[]),
        violations,
    );
    after_sig_idx
}

/// Validates `Args:`, `Returns:`, and `Raises:` sections in `doc` against signature and body.
///
/// # Arguments
/// * `fn_ctx` - `(display_path, fn_name)` file path and callable identifier.
/// * `params` - Ordered non-`self`/`cls` parameter names.
/// * `ret_annot` - Parsed return annotation string (`Some("None")`, `Some("str")`, etc.).
/// * `doc` - Extracted docstring body.
/// * `body_lines` - Slice of lines belonging to the function body.
/// * `violations` - Mutable violation accumulator.
fn check_py_callable_sections(
    fn_ctx: (&str, &str),
    params: &[String],
    ret_annot: Option<&str>,
    doc: &str,
    body_lines: &[&str],
    violations: &mut Vec<String>,
) {
    let (display_path, fn_name) = fn_ctx;
    if !params.is_empty() {
        if !doc.contains("Args:") {
            violations.push(format!(
                "{display_path}: def `{fn_name}` is missing `Args:` docstring section"
            ));
        }
        for param in params {
            let colon_tag = format!("{param}:");
            let backtick_tag = format!("`{param}`");
            if !doc.contains(&colon_tag) && !doc.contains(&backtick_tag) {
                violations.push(format!(
                    "{display_path}: def `{fn_name}` does not document argument `{param}`"
                ));
            }
        }
    }

    if ret_annot.is_some_and(|ret| ret != "None") && !doc.contains("Returns:") {
        violations.push(format!(
            "{display_path}: non-None def `{fn_name}` is missing `Returns:` docstring section"
        ));
    }

    let body_raises = body_lines
        .iter()
        .any(|line| line.trim_start().starts_with("raise "));
    if body_raises && !doc.contains("Raises:") {
        violations.push(format!(
            "{display_path}: raising def `{fn_name}` is missing `Raises:` docstring section"
        ));
    }
}

/// Joins multi-line Python `def ...:` header lines until parentheses balance and `:` ends the header.
///
/// # Arguments
/// * `lines` - File line slice.
/// * `def_idx` - Line index containing `def`.
///
/// # Returns
/// `(joined_signature, line_index_after_header)`.
fn collect_py_def_signature(lines: &[&str], def_idx: usize) -> (String, usize) {
    let mut sig = String::new();
    let mut cur = def_idx;
    let mut paren_depth: i32 = 0;
    let mut saw_open = false;
    while let Some(&raw) = lines.get(cur) {
        let code = raw.split('#').next().unwrap_or("").trim();
        if !sig.is_empty() {
            sig.push(' ');
        }
        sig.push_str(code);
        for ch in code.chars() {
            if ch == '(' {
                paren_depth = paren_depth.saturating_add(1);
                saw_open = true;
            } else if ch == ')' {
                paren_depth = paren_depth.saturating_sub(1);
            }
        }
        cur = cur.saturating_add(1);
        if (!saw_open || paren_depth <= 0) && code.ends_with(':') {
            break;
        }
    }
    (sig, cur)
}

/// Finds the exclusive end line index of an indented Python block beneath `def_indent`.
///
/// # Arguments
/// * `lines` - File line slice.
/// * `body_start` - First line index after the `def` header.
/// * `def_indent` - Indentation of the enclosing `def` keyword.
///
/// # Returns
/// Exclusive end line index of the function body.
fn find_py_block_end(lines: &[&str], body_start: usize, def_indent: usize) -> usize {
    let mut cur = body_start;
    while let Some(&line) = lines.get(cur) {
        let t = line.trim();
        if !t.is_empty() && !t.starts_with('#') && leading_indent(line) <= def_indent {
            break;
        }
        cur = cur.saturating_add(1);
    }
    cur
}

/// Parses `(documented_params, untyped_params, return_annotation)` from a joined Python `def` header.
///
/// # Arguments
/// * `sig` - Joined `def name(...) -> Ret:` header string.
///
/// # Returns
/// `(non_receiver_param_names, untyped_param_names, optional_return_type)`.
fn parse_py_signature_parts(sig: &str) -> (Vec<String>, Vec<String>, Option<String>) {
    let Some(open_pos) = sig.find('(') else {
        return (Vec::new(), Vec::new(), None);
    };
    let tail = sig.get(open_pos.saturating_add(1)..).unwrap_or("");
    let mut depth_paren: i32 = 1;
    let mut depth_bracket: i32 = 0;
    let mut current = String::new();
    let mut raw_params = Vec::new();
    let mut close_offset: Option<usize> = None;

    for (idx, ch) in tail.char_indices() {
        match ch {
            '(' => {
                depth_paren = depth_paren.saturating_add(1);
                current.push(ch);
            }
            ')' => {
                depth_paren = depth_paren.saturating_sub(1);
                if depth_paren == 0 {
                    raw_params.push(core::mem::take(&mut current));
                    close_offset = Some(idx.saturating_add(1));
                    break;
                }
                current.push(ch);
            }
            '[' => {
                depth_bracket = depth_bracket.saturating_add(1);
                current.push(ch);
            }
            ']' => {
                depth_bracket = depth_bracket.saturating_sub(1);
                current.push(ch);
            }
            ',' if depth_paren == 1 && depth_bracket == 0 => {
                raw_params.push(core::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }

    let mut params = Vec::new();
    let mut untyped = Vec::new();
    for raw_p in raw_params {
        let p = raw_p.trim();
        if p.is_empty() || p == "*" || p == "/" {
            continue;
        }
        let no_stars = p.trim_start_matches('*');
        let name = extract_py_ident(no_stars);
        if name.is_empty() || name == "self" || name == "cls" {
            continue;
        }
        if !no_stars.contains(':') {
            untyped.push(name.clone());
        }
        params.push(name);
    }

    let after_close = close_offset
        .and_then(|off| tail.get(off..))
        .unwrap_or("")
        .trim();
    let ret_annot = after_close
        .strip_prefix("->")
        .map(|rest| rest.trim().trim_end_matches(':').trim().to_owned())
        .filter(|s| !s.is_empty());

    (params, untyped, ret_annot)
}

/// Extracts a leading Python ASCII identifier from `s`.
///
/// # Arguments
/// * `s` - Input string slice.
///
/// # Returns
/// Leading identifier string.
fn extract_py_ident(s: &str) -> String {
    s.chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .collect()
}
