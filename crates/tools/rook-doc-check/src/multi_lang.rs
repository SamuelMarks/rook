// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust 100% documentation & SPDX verifiers for `.wit`, `.wat`, `.mjs`, and `.d.ts` files.

/// UTF-8 byte-order mark (`U+FEFF`) forbidden before line-1 SPDX headers.
const UTF8_BOM: char = '\u{feff}';

/// Expected line-1 SPDX header for `.wit`, `.mjs`, and `.d.ts` files.
pub const SLASH_SPDX_HEADER: &str = "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

/// Expected line-1 SPDX header for WebAssembly Text Format (`.wat`) files.
pub const WAT_SPDX_HEADER: &str = ";; SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

/// Enclosing WIT lexical block category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// Enclosing JS/TS top-level declaration container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsContainer {
    /// Module top level.
    Module,
    /// Top-level `class` body.
    Class,
    /// Top-level `interface` body.
    Interface,
}

/// Strips an unexpected UTF-8 BOM (recording a violation) and verifies line-1 `expected_spdx`.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Raw file text.
/// * `expected_spdx` - Required line-1 SPDX prefix.
/// * `violations` - Mutable violation accumulator.
///
/// # Returns
/// BOM-stripped file text.
pub fn strip_bom_and_require_spdx<'a>(
    display_path: &str,
    content: &'a str,
    expected_spdx: &str,
    violations: &mut Vec<String>,
) -> &'a str {
    let clean = content.strip_prefix(UTF8_BOM).map_or(content, |stripped| {
        violations.push(format!(
            "{display_path}: unexpected UTF-8 BOM before line-1 SPDX header"
        ));
        stripped
    });
    if !clean.starts_with(expected_spdx) {
        violations.push(format!("{display_path}: missing line-1 `{expected_spdx}`"));
    }
    clean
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

/// Verifies line-1 `// SPDX-...`, `@file` JSDoc header, and 100% JSDoc/TSDoc coverage on `.mjs` and `.d.ts`.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `content` - Raw `.mjs` or `.d.ts` source text.
/// * `violations` - Mutable violation accumulator.
pub fn check_jsts_file(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let clean = strip_bom_and_require_spdx(display_path, content, SLASH_SPDX_HEADER, violations);
    if !clean.contains("@file ") {
        violations.push(format!(
            "{display_path}: missing file-level `/** @file ... */` JSDoc header"
        ));
    }
    let is_dts = std::path::Path::new(display_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"));
    let lines: Vec<&str> = clean.lines().collect();
    let mut idx: usize = 0;
    let mut pending_doc = String::new();
    let mut container = JsContainer::Module;

    while let Some(&raw_line) = lines.get(idx) {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || (trimmed.starts_with("//") && idx == 0) {
            idx = idx.saturating_add(1);
            continue;
        }
        if let Some(after_open) = trimmed.strip_prefix("/**") {
            let (doc_block, next_idx) = collect_jsdoc_block(&lines, idx, after_open);
            pending_doc = doc_block;
            idx = next_idx;
            continue;
        }
        if trimmed.starts_with("//") {
            idx = idx.saturating_add(1);
            continue;
        }
        if !raw_line.starts_with(' ') {
            idx = handle_top_level_jsts(
                display_path,
                &lines,
                idx,
                is_dts,
                &mut container,
                &pending_doc,
                violations,
            );
            pending_doc.clear();
            continue;
        }
        let leading_spaces = raw_line.bytes().take_while(|&b| b == b' ').count();
        if container != JsContainer::Module && leading_spaces == 2 {
            idx = handle_member_jsts(
                display_path,
                &lines,
                idx,
                is_dts,
                container,
                &pending_doc,
                violations,
            );
            pending_doc.clear();
            continue;
        }
        idx = idx.saturating_add(1);
    }
}

/// Collects a single-line or multi-line `/** ... */` JSDoc comment starting at `start_idx`.
///
/// # Arguments
/// * `lines` - File line slice.
/// * `start_idx` - Line index containing `/**`.
/// * `after_open` - Remainder of `start_idx` after `"/**"`.
///
/// # Returns
/// `(accumulated_doc_text, next_line_index)`.
fn collect_jsdoc_block(lines: &[&str], start_idx: usize, after_open: &str) -> (String, usize) {
    if let Some((single, _)) = after_open.split_once("*/") {
        return (single.trim().to_owned(), start_idx.saturating_add(1));
    }
    let mut buf = String::from(after_open.trim());
    buf.push('\n');
    let mut cur = start_idx.saturating_add(1);
    while let Some(&line) = lines.get(cur) {
        let t = line.trim();
        if let Some((before_close, _)) = t.split_once("*/") {
            buf.push_str(before_close.trim_start_matches('*').trim());
            return (buf, cur.saturating_add(1));
        }
        buf.push_str(t.trim_start_matches('*').trim());
        buf.push('\n');
        cur = cur.saturating_add(1);
    }
    (buf, cur)
}

/// Checks a column-0 top-level JS/TS statement and returns the next line index to scan.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `lines` - File line slice.
/// * `idx` - Current line index.
/// * `is_dts` - `true` for TypeScript `.d.ts`/`.ts` files.
/// * `container` - Mutable active [`JsContainer`].
/// * `pending_doc` - Preceding JSDoc text.
/// * `violations` - Mutable violation accumulator.
///
/// # Returns
/// Next line index to scan.
fn handle_top_level_jsts(
    display_path: &str,
    lines: &[&str],
    idx: usize,
    is_dts: bool,
    container: &mut JsContainer,
    pending_doc: &str,
    violations: &mut Vec<String>,
) -> usize {
    let line = lines.get(idx).copied().unwrap_or("").trim();
    if line.starts_with('}') {
        *container = JsContainer::Module;
        return idx.saturating_add(1);
    }
    if line.starts_with("import ") || line.starts_with("test(") {
        return skip_until_col0_end(lines, idx);
    }
    let stripped = line.strip_prefix("export ").unwrap_or(line);
    let stripped = stripped.strip_prefix("declare ").unwrap_or(stripped);

    for (kw, next_c) in [
        ("class ", Some(JsContainer::Class)),
        ("interface ", Some(JsContainer::Interface)),
        ("const ", None),
        ("type ", None),
        ("enum ", None),
    ] {
        if let Some(rest) = stripped.strip_prefix(kw) {
            let name = extract_js_ident(rest);
            if pending_doc.trim().is_empty() {
                violations.push(format!(
                    "{display_path}: {kw}`{name}` is missing `/** ... */` JSDoc"
                ));
            }
            if let Some(c) = next_c {
                *container = c;
                return idx.saturating_add(1);
            }
            return skip_until_col0_end(lines, idx);
        }
    }

    let fn_rest = stripped
        .strip_prefix("async function ")
        .or_else(|| stripped.strip_prefix("function "));
    if let Some(rest) = fn_rest {
        let name = extract_js_ident(rest);
        let (sig, after_sig_idx) = collect_signature_lines(lines, idx);
        let end_idx = if is_dts {
            after_sig_idx
        } else {
            skip_until_col0_close_brace(lines, idx)
        };
        let needs_ret = callable_needs_returns(&sig, lines, idx, end_idx, is_dts, false);
        verify_jsts_callable_doc(
            display_path,
            &name,
            &sig,
            pending_doc,
            needs_ret,
            violations,
        );
        return end_idx;
    }

    idx.saturating_add(1)
}

/// Checks a 2-space-indented `class` or `interface` member and returns the next line index.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `lines` - File line slice.
/// * `idx` - Current line index.
/// * `is_dts` - `true` for TypeScript `.d.ts`/`.ts` files.
/// * `container` - Enclosing [`JsContainer`].
/// * `pending_doc` - Preceding JSDoc text.
/// * `violations` - Mutable violation accumulator.
///
/// # Returns
/// Next line index to scan.
fn handle_member_jsts(
    display_path: &str,
    lines: &[&str],
    idx: usize,
    is_dts: bool,
    container: JsContainer,
    pending_doc: &str,
    violations: &mut Vec<String>,
) -> usize {
    let trimmed = lines.get(idx).copied().unwrap_or("").trim();
    if trimmed.starts_with('}') {
        return idx.saturating_add(1);
    }
    let is_prop = trimmed.starts_with("readonly ")
        || (container == JsContainer::Interface
            && trimmed
                .split_once(':')
                .is_some_and(|(lhs, _)| !lhs.contains('(')));
    if is_prop {
        let prop_name = extract_js_ident(trimmed.strip_prefix("readonly ").unwrap_or(trimmed));
        if pending_doc.trim().is_empty() {
            violations.push(format!(
                "{display_path}: property `{prop_name}` is missing `/** ... */` JSDoc"
            ));
        }
        return idx.saturating_add(1);
    }

    let clean_m = trimmed.strip_prefix("static ").unwrap_or(trimmed);
    let clean_m = clean_m.strip_prefix("async ").unwrap_or(clean_m);
    let name = if clean_m.starts_with('[') {
        clean_m
            .split('(')
            .next()
            .unwrap_or("[Symbol]")
            .trim()
            .to_owned()
    } else {
        extract_js_ident(clean_m)
    };
    let is_ctor = name == "constructor";
    let (sig, after_sig_idx) = collect_signature_lines(lines, idx);
    let end_idx = if is_dts || container == JsContainer::Interface {
        after_sig_idx
    } else {
        skip_until_indent2_close_brace(lines, idx)
    };
    let needs_ret = callable_needs_returns(&sig, lines, idx, end_idx, is_dts, is_ctor);
    verify_jsts_callable_doc(
        display_path,
        &name,
        &sig,
        pending_doc,
        needs_ret,
        violations,
    );
    end_idx
}

/// Validates summary, `@param`, and `@returns` tags on a JS/TS function or method.
///
/// # Arguments
/// * `display_path` - File path for diagnostics.
/// * `name` - Function or method name.
/// * `sig` - Concatenated header signature string containing `(...)`.
/// * `pending_doc` - Preceding JSDoc text.
/// * `needs_returns` - Whether `@returns` is mandatory.
/// * `violations` - Mutable violation accumulator.
fn verify_jsts_callable_doc(
    display_path: &str,
    name: &str,
    sig: &str,
    pending_doc: &str,
    needs_returns: bool,
    violations: &mut Vec<String>,
) {
    if pending_doc.trim().is_empty() {
        violations.push(format!(
            "{display_path}: callable `{name}` is missing `/** ... */` JSDoc"
        ));
        return;
    }
    for param in extract_jsts_params(sig) {
        if !jsdoc_mentions_param(pending_doc, &param) {
            violations.push(format!(
                "{display_path}: callable `{name}` does not document `@param` `{param}`"
            ));
        }
    }
    if needs_returns && !pending_doc.contains("@returns") {
        violations.push(format!(
            "{display_path}: non-void callable `{name}` is missing `@returns`"
        ));
    }
}

/// Checks whether `doc` contains an `@param` tag naming `param`.
///
/// # Arguments
/// * `doc` - JSDoc/TSDoc comment body.
/// * `param` - Parameter identifier.
///
/// # Returns
/// `true` if any `@param` line references `param` or `[param]`.
fn jsdoc_mentions_param(doc: &str, param: &str) -> bool {
    let bracketed = format!("[{param}]");
    doc.lines().any(|line| {
        if let Some((_, after)) = line.split_once("@param") {
            after
                .split_whitespace()
                .any(|tok| tok == param || tok == bracketed)
        } else {
            false
        }
    })
}

/// Extracts top-level parameter identifiers from the first balanced `(...)` list in `sig`.
///
/// # Arguments
/// * `sig` - Callable signature string.
///
/// # Returns
/// Ordered parameter identifier names.
fn extract_jsts_params(sig: &str) -> Vec<String> {
    let Some(open_pos) = sig.find('(') else {
        return Vec::new();
    };
    let tail = sig.get(open_pos.saturating_add(1)..).unwrap_or("");
    let mut depth_paren: u32 = 1;
    let mut depth_angle: u32 = 0;
    let mut depth_brace: u32 = 0;
    let mut current = String::new();
    let mut parts = Vec::new();

    for ch in tail.chars() {
        match ch {
            '(' => {
                depth_paren = depth_paren.saturating_add(1);
                current.push(ch);
            }
            ')' => {
                depth_paren = depth_paren.saturating_sub(1);
                if depth_paren == 0 {
                    parts.push(current);
                    break;
                }
                current.push(ch);
            }
            '<' => {
                depth_angle = depth_angle.saturating_add(1);
                current.push(ch);
            }
            '>' => {
                depth_angle = depth_angle.saturating_sub(1);
                current.push(ch);
            }
            '{' => {
                depth_brace = depth_brace.saturating_add(1);
                current.push(ch);
            }
            '}' => {
                depth_brace = depth_brace.saturating_sub(1);
                current.push(ch);
            }
            ',' if depth_paren == 1 && depth_angle == 0 && depth_brace == 0 => {
                parts.push(core::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }

    let mut names = Vec::new();
    for raw_part in parts {
        let t = raw_part.trim().trim_start_matches("...");
        if t.is_empty() {
            continue;
        }
        let ident = extract_js_ident(t);
        if !ident.is_empty() {
            names.push(ident);
        }
    }
    names
}

/// Collects signature lines starting at `start_idx` until parentheses balance and `;` or `{` is reached.
///
/// # Arguments
/// * `lines` - File line slice.
/// * `start_idx` - Starting line index.
///
/// # Returns
/// `(joined_signature, next_line_index)`.
fn collect_signature_lines(lines: &[&str], start_idx: usize) -> (String, usize) {
    let mut sig = String::new();
    let mut cur = start_idx;
    let mut paren_depth: i32 = 0;
    let mut saw_open = false;
    while let Some(&line) = lines.get(cur) {
        let t = line.trim();
        if !sig.is_empty() {
            sig.push(' ');
        }
        sig.push_str(t);
        for ch in t.chars() {
            if ch == '(' {
                paren_depth = paren_depth.saturating_add(1);
                saw_open = true;
            } else if ch == ')' {
                paren_depth = paren_depth.saturating_sub(1);
            }
        }
        cur = cur.saturating_add(1);
        if (!saw_open || paren_depth <= 0) && (t.ends_with('{') || t.ends_with(';')) {
            break;
        }
    }
    (sig, cur)
}

/// Determines whether a JS/TS callable requires an `@returns` JSDoc tag.
///
/// # Arguments
/// * `sig` - Joined callable signature.
/// * `lines` - File line slice.
/// * `start_idx` - Callable start line index.
/// * `end_idx` - Exclusive end line index of the callable.
/// * `is_dts` - `true` for `.d.ts` declarations.
/// * `is_ctor` - `true` when callable is `constructor`.
///
/// # Returns
/// `true` when `@returns` is required.
fn callable_needs_returns(
    sig: &str,
    lines: &[&str],
    start_idx: usize,
    end_idx: usize,
    is_dts: bool,
    is_ctor: bool,
) -> bool {
    if is_ctor {
        return false;
    }
    if is_dts {
        return sig
            .rsplit_once("):")
            .is_some_and(|(_, ret)| ret.trim().trim_end_matches(';') != "void");
    }
    let body = lines.get(start_idx..end_idx).unwrap_or(&[]);
    body.iter().any(|line| {
        let t = line.trim();
        t.strip_prefix("return ")
            .is_some_and(|rest| !rest.trim().starts_with(';'))
    })
}

/// Extracts the leading ASCII/JS identifier from `s`.
///
/// # Arguments
/// * `s` - Input string slice.
///
/// # Returns
/// Leading identifier string.
fn extract_js_ident(s: &str) -> String {
    s.chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '$')
        .collect()
}

/// Advances past a single-line or multi-line column-0 statement (`const`, `import`, `test(...)`).
///
/// # Arguments
/// * `lines` - File line slice.
/// * `start_idx` - Statement start line index.
///
/// # Returns
/// Exclusive end line index.
fn skip_until_col0_end(lines: &[&str], start_idx: usize) -> usize {
    let first = lines.get(start_idx).copied().unwrap_or("").trim();
    if first.ends_with(';') {
        return start_idx.saturating_add(1);
    }
    let mut cur = start_idx.saturating_add(1);
    while let Some(&line) = lines.get(cur) {
        if !line.starts_with(' ')
            && (line.starts_with('}') || line.starts_with(']') || line.starts_with(')'))
        {
            return cur.saturating_add(1);
        }
        cur = cur.saturating_add(1);
    }
    cur
}

/// Advances past a column-0 function body ending at a column-0 `}`.
///
/// # Arguments
/// * `lines` - File line slice.
/// * `start_idx` - Function start line index.
///
/// # Returns
/// Exclusive end line index.
fn skip_until_col0_close_brace(lines: &[&str], start_idx: usize) -> usize {
    let first = lines.get(start_idx).copied().unwrap_or("").trim();
    if first.ends_with("{}") {
        return start_idx.saturating_add(1);
    }
    let mut cur = start_idx.saturating_add(1);
    while let Some(&line) = lines.get(cur) {
        if line.starts_with('}') {
            return cur.saturating_add(1);
        }
        cur = cur.saturating_add(1);
    }
    cur
}

/// Advances past a 2-space-indented class method body ending at `"  }"`.
///
/// # Arguments
/// * `lines` - File line slice.
/// * `start_idx` - Method start line index.
///
/// # Returns
/// Exclusive end line index.
fn skip_until_indent2_close_brace(lines: &[&str], start_idx: usize) -> usize {
    let first = lines.get(start_idx).copied().unwrap_or("").trim();
    if first.ends_with("{}") {
        return start_idx.saturating_add(1);
    }
    let mut cur = start_idx.saturating_add(1);
    while let Some(&line) = lines.get(cur) {
        if line.starts_with("  }") {
            return cur.saturating_add(1);
        }
        cur = cur.saturating_add(1);
    }
    cur
}
