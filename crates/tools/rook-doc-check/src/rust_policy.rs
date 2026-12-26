// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! AST and token-level architectural policy checks for `*.rs` files (`rook-doc-check::rust_policy`).
//!
//! Mechanically enforces across production code, `#[test]` functions, and Rust doctest blocks:
//! 1. Zero banned lint suppressions (`too_many_lines`, `unwrap_used`, `expect_used`, `wildcard_enum_match_arm`).
//! 2. Zero `.unwrap()`, `.expect()`, `panic!()`, `todo!()`, `unimplemented!()`, or `unreachable!()` calls.
//! 3. Zero `Box<dyn Error>`, `&dyn Error`, `anyhow::`, or `thiserror::` error-handling shortcuts.

use syn::{Attribute, File, ForeignItem, ImplItem, Item, Meta, TraitItem};

/// Runs banned-`#[allow(...)]`, code-token, and doctest-block policy checks on a parsed `.rs` file.
///
/// # Arguments
/// * `display_path` - File path label for violation diagnostics.
/// * `raw_source` - BOM-stripped UTF-8 Rust source text.
/// * `parsed` - Parsed `syn::File` AST.
/// * `violations` - Mutable violation accumulator.
pub fn check_rust_architectural_policies(
    display_path: &str,
    raw_source: &str,
    parsed: &File,
    violations: &mut Vec<String>,
) {
    check_banned_allows_on_attrs(display_path, &parsed.attrs, violations);
    check_banned_allows_on_items(display_path, &parsed.items, violations);

    let stripped_code = strip_rust_comments_and_strings(raw_source);
    scan_clean_code_tokens(display_path, "code", &stripped_code, violations);

    let doctest_src = extract_rust_doctest_code(raw_source);
    if !doctest_src.is_empty() {
        let stripped_doc = strip_rust_comments_and_strings(&doctest_src);
        scan_clean_code_tokens(display_path, "doctest", &stripped_doc, violations);
    }
}

/// Recursively inspects `items` (and nested modules, traits, impls, fields, variants) for banned `#[allow(...)]`.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `items` - Slice of `syn::Item` nodes.
/// * `violations` - Mutable violation accumulator.
fn check_banned_allows_on_items(display_path: &str, items: &[Item], violations: &mut Vec<String>) {
    for item in items {
        if let Item::Mod(m) = item {
            check_banned_allows_on_attrs(display_path, &m.attrs, violations);
            if let Some((_, inner)) = &m.content {
                check_banned_allows_on_items(display_path, inner, violations);
            }
        } else if let Item::Struct(s) = item {
            check_banned_allows_on_attrs(display_path, &s.attrs, violations);
            for f in &s.fields {
                check_banned_allows_on_attrs(display_path, &f.attrs, violations);
            }
        } else if let Item::Enum(e) = item {
            check_banned_allows_on_attrs(display_path, &e.attrs, violations);
            for v in &e.variants {
                check_banned_allows_on_attrs(display_path, &v.attrs, violations);
                for f in &v.fields {
                    check_banned_allows_on_attrs(display_path, &f.attrs, violations);
                }
            }
        } else if let Item::Union(u) = item {
            check_banned_allows_on_attrs(display_path, &u.attrs, violations);
            for f in &u.fields.named {
                check_banned_allows_on_attrs(display_path, &f.attrs, violations);
            }
        } else {
            check_remaining_item_allows(display_path, item, violations);
        }
    }
}

/// Checks banned `#[allow(...)]` attributes on traits, impls, foreign blocks, functions, and leaf items.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `item` - Remaining `syn::Item` node.
/// * `violations` - Mutable violation accumulator.
fn check_remaining_item_allows(display_path: &str, item: &Item, violations: &mut Vec<String>) {
    if let Item::Trait(t) = item {
        check_trait_allows(display_path, t, violations);
    } else if let Item::Impl(imp) = item {
        check_impl_allows(display_path, imp, violations);
    } else if let Item::ForeignMod(fm) = item {
        check_foreign_allows(display_path, fm, violations);
    } else if let Item::Fn(f) = item {
        check_banned_allows_on_attrs(display_path, &f.attrs, violations);
    } else if let Item::Type(ty) = item {
        check_banned_allows_on_attrs(display_path, &ty.attrs, violations);
    } else if let Item::Const(c) = item {
        check_banned_allows_on_attrs(display_path, &c.attrs, violations);
    } else if let Item::Static(st) = item {
        check_banned_allows_on_attrs(display_path, &st.attrs, violations);
    } else if let Item::Macro(mac) = item {
        check_banned_allows_on_attrs(display_path, &mac.attrs, violations);
    } else if let Item::Use(u) = item {
        check_banned_allows_on_attrs(display_path, &u.attrs, violations);
    }
}

/// Checks banned `#[allow(...)]` attributes on a `trait` and its associated items.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `item_trait` - Parsed `syn::ItemTrait`.
/// * `violations` - Mutable violation accumulator.
fn check_trait_allows(
    display_path: &str,
    item_trait: &syn::ItemTrait,
    violations: &mut Vec<String>,
) {
    check_banned_allows_on_attrs(display_path, &item_trait.attrs, violations);
    for ti in &item_trait.items {
        if let TraitItem::Fn(m) = ti {
            check_banned_allows_on_attrs(display_path, &m.attrs, violations);
        } else if let TraitItem::Const(c) = ti {
            check_banned_allows_on_attrs(display_path, &c.attrs, violations);
        } else if let TraitItem::Type(ty) = ti {
            check_banned_allows_on_attrs(display_path, &ty.attrs, violations);
        }
    }
}

/// Checks banned `#[allow(...)]` attributes on an `impl` block and its associated items.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `item_impl` - Parsed `syn::ItemImpl`.
/// * `violations` - Mutable violation accumulator.
fn check_impl_allows(display_path: &str, item_impl: &syn::ItemImpl, violations: &mut Vec<String>) {
    check_banned_allows_on_attrs(display_path, &item_impl.attrs, violations);
    for ii in &item_impl.items {
        if let ImplItem::Fn(m) = ii {
            check_banned_allows_on_attrs(display_path, &m.attrs, violations);
        } else if let ImplItem::Const(c) = ii {
            check_banned_allows_on_attrs(display_path, &c.attrs, violations);
        } else if let ImplItem::Type(ty) = ii {
            check_banned_allows_on_attrs(display_path, &ty.attrs, violations);
        }
    }
}

/// Checks banned `#[allow(...)]` attributes on an `extern` block and its foreign items.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `fm` - Parsed `syn::ItemForeignMod`.
/// * `violations` - Mutable violation accumulator.
fn check_foreign_allows(
    display_path: &str,
    fm: &syn::ItemForeignMod,
    violations: &mut Vec<String>,
) {
    check_banned_allows_on_attrs(display_path, &fm.attrs, violations);
    for fi in &fm.items {
        if let ForeignItem::Fn(f) = fi {
            check_banned_allows_on_attrs(display_path, &f.attrs, violations);
        } else if let ForeignItem::Static(st) = fi {
            check_banned_allows_on_attrs(display_path, &st.attrs, violations);
        }
    }
}

/// Rejects banned `#[allow(...)]` / `#![allow(...)]` lints inside `attrs`.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `attrs` - Attribute slice to inspect.
/// * `violations` - Mutable violation accumulator.
fn check_banned_allows_on_attrs(
    display_path: &str,
    attrs: &[Attribute],
    violations: &mut Vec<String>,
) {
    for attr in attrs {
        if attr.path().is_ident("allow")
            && let Meta::List(meta_list) = &attr.meta
        {
            for part in meta_list.tokens.to_string().split(',') {
                let compact: String = part.chars().filter(|c| !c.is_whitespace()).collect();
                let tail = compact.strip_prefix("clippy::").unwrap_or(&compact);
                if matches!(
                    tail,
                    "too_many_lines" | "unwrap_used" | "expect_used" | "wildcard_enum_match_arm"
                ) {
                    violations.push(format!(
                        "{display_path}: forbidden lint suppression `#[allow({compact})]`"
                    ));
                }
            }
        }
    }
}

/// Extracts executable Rust doctest fenced code blocks (` ``` ` / ` ```rust ` / ` ```no_run ` / ` ```ignore `) from `///` and `//!` lines.
///
/// # Arguments
/// * `raw_source` - Full Rust file contents.
///
/// # Returns
/// Concatenated Rust doctest code snippets.
fn extract_rust_doctest_code(raw_source: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    let mut capture_rust = false;

    for line in raw_source.lines() {
        let trimmed = line.trim_start();
        let Some(doc_line) = trimmed
            .strip_prefix("///")
            .or_else(|| trimmed.strip_prefix("//!"))
        else {
            in_fence = false;
            capture_rust = false;
            continue;
        };
        let body = doc_line.trim_start();
        if let Some(after_ticks) = body.strip_prefix("```") {
            if in_fence {
                in_fence = false;
                capture_rust = false;
            } else {
                let tag = after_ticks.split([',', ' ']).next().unwrap_or("").trim();
                capture_rust = matches!(
                    tag,
                    "" | "rust" | "no_run" | "ignore" | "compile_fail" | "should_panic"
                );
                in_fence = true;
            }
        } else if in_fence && capture_rust {
            let unhidden = body.strip_prefix("# ").unwrap_or(body);
            out.push_str(unhidden);
            out.push('\n');
        }
    }
    out
}

/// Strips `//` line comments, `/* ... */` block comments, `"..."` strings, and `r#"..."#` raw strings.
///
/// # Arguments
/// * `src` - Raw UTF-8 Rust code.
///
/// # Returns
/// Sanitized code buffer with comments and string literals replaced by spaces.
fn strip_rust_comments_and_strings(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = Vec::with_capacity(len);
    let mut idx: usize = 0;

    while let Some(&b) = bytes.get(idx) {
        let next = bytes.get(idx.saturating_add(1)).copied();
        if b == b'/' && next == Some(b'/') {
            idx = skip_line_comment(bytes, idx.saturating_add(2));
            out.push(b' ');
        } else if b == b'/' && next == Some(b'*') {
            idx = skip_block_comment(bytes, idx.saturating_add(2));
            out.push(b' ');
        } else if b == b'r'
            && let Some(end_raw) = try_skip_raw_string(bytes, idx.saturating_add(1))
        {
            idx = end_raw;
            out.push(b' ');
        } else if b == b'"' && bytes.get(idx.wrapping_sub(1)).copied() != Some(b'\'') {
            idx = skip_quoted_string(bytes, idx.saturating_add(1));
            out.push(b' ');
        } else {
            out.push(b);
            idx = idx.saturating_add(1);
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}

/// Advances past a `//` comment up to (but not consuming) `\n`.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `start` - Byte offset immediately following `//`.
///
/// # Returns
/// Byte offset at `\n` or EOF.
fn skip_line_comment(bytes: &[u8], start: usize) -> usize {
    let mut cur = start;
    while let Some(&c) = bytes.get(cur) {
        if c == b'\n' {
            break;
        }
        cur = cur.saturating_add(1);
    }
    cur
}

/// Advances past a (possibly nested) `/* ... */` block comment.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `start` - Byte offset immediately following the opening `/*`.
///
/// # Returns
/// Byte offset immediately following the matching `*/` (or EOF).
fn skip_block_comment(bytes: &[u8], start: usize) -> usize {
    let mut cur = start;
    let mut depth: usize = 1;
    while depth > 0
        && let Some(&c) = bytes.get(cur)
    {
        let nxt = bytes.get(cur.saturating_add(1)).copied();
        if c == b'/' && nxt == Some(b'*') {
            depth = depth.saturating_add(1);
            cur = cur.saturating_add(2);
        } else if c == b'*' && nxt == Some(b'/') {
            depth = depth.saturating_sub(1);
            cur = cur.saturating_add(2);
        } else {
            cur = cur.saturating_add(1);
        }
    }
    cur
}

/// Advances past a `"..."` string literal, respecting `\` escapes.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `start` - Byte offset immediately following the opening `"`.
///
/// # Returns
/// Byte offset immediately following the closing `"` (or EOF).
fn skip_quoted_string(bytes: &[u8], start: usize) -> usize {
    let mut cur = start;
    while let Some(&c) = bytes.get(cur) {
        if c == b'\\' {
            cur = cur.saturating_add(2);
        } else if c == b'"' {
            return cur.saturating_add(1);
        } else {
            cur = cur.saturating_add(1);
        }
    }
    cur
}

/// Attempts to skip a raw string literal (`#*"..."#*`) starting right after `'r'`.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `after_r` - Byte offset immediately after `'r'`.
///
/// # Returns
/// `Some(end_offset)` if a raw string literal began at `after_r`, otherwise `None`.
fn try_skip_raw_string(bytes: &[u8], after_r: usize) -> Option<usize> {
    let mut cur = after_r;
    let mut hashes: usize = 0;
    while bytes.get(cur).copied() == Some(b'#') {
        hashes = hashes.saturating_add(1);
        cur = cur.saturating_add(1);
    }
    if bytes.get(cur).copied() != Some(b'"') {
        return None;
    }
    cur = cur.saturating_add(1);
    while let Some(&c) = bytes.get(cur) {
        if c == b'"' {
            let mut matched: usize = 0;
            while matched < hashes
                && bytes
                    .get(cur.saturating_add(1).saturating_add(matched))
                    .copied()
                    == Some(b'#')
            {
                matched = matched.saturating_add(1);
            }
            if matched == hashes {
                return Some(cur.saturating_add(1).saturating_add(hashes));
            }
        }
        cur = cur.saturating_add(1);
    }
    Some(cur)
}

/// Minimal lexical token used to detect banned calls, macros, and `dyn Error` trait objects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SimpleTok<'a> {
    /// Identifier or keyword (`[A-Za-z0-9_]+`).
    Ident(
        /// Matched identifier substring.
        &'a str,
    ),
    /// Member dot `.`.
    Dot,
    /// Macro bang `!`.
    Bang,
    /// Path separator `::`.
    Colon2,
    /// Opening delimiter `(`, `[`, or `{`.
    OpenGroup,
    /// Any other punctuation token.
    Other,
}

/// Tokenizes comment/string-stripped Rust code and reports forbidden panic/unwrap/error patterns.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `surface` - `"code"` or `"doctest"`.
/// * `clean_code` - Comment- and string-stripped Rust code.
/// * `violations` - Mutable violation accumulator.
fn scan_clean_code_tokens(
    display_path: &str,
    surface: &str,
    clean_code: &str,
    violations: &mut Vec<String>,
) {
    let toks = lex_simple_tokens(clean_code);
    let mut idx: usize = 0;
    while let Some(&tok) = toks.get(idx) {
        let t1 = toks.get(idx.saturating_add(1)).copied();
        let t2 = toks.get(idx.saturating_add(2)).copied();

        if tok == SimpleTok::Dot
            && let Some(SimpleTok::Ident(m @ ("unwrap" | "expect"))) = t1
            && t2 == Some(SimpleTok::OpenGroup)
        {
            violations.push(format!(
                "{display_path}: forbidden `.{m}()` in {surface}; propagate `rook_error::RookError` instead"
            ));
        } else if let SimpleTok::Ident(m @ ("panic" | "todo" | "unimplemented" | "unreachable")) =
            tok
            && t1 == Some(SimpleTok::Bang)
            && t2 == Some(SimpleTok::OpenGroup)
        {
            violations.push(format!(
                "{display_path}: forbidden `{m}!()` in {surface}; return `rook_error::RookError` instead"
            ));
        } else if let SimpleTok::Ident(k @ ("anyhow" | "thiserror")) = tok
            && t1 == Some(SimpleTok::Colon2)
        {
            violations.push(format!(
                "{display_path}: forbidden `{k}::` in {surface}; use `rook_error::RookError`"
            ));
        } else if tok == SimpleTok::Ident("dyn") && dyn_path_targets_error(&toks, idx) {
            violations.push(format!(
                "{display_path}: forbidden `dyn Error` trait object in {surface}; use `rook_error::RookError`"
            ));
        }
        idx = idx.saturating_add(1);
    }
}

/// Checks whether the trait path immediately following `dyn` at `dyn_idx` resolves to `...::Error` or `Error`.
///
/// # Arguments
/// * `toks` - Token slice.
/// * `dyn_idx` - Index of `SimpleTok::Ident("dyn")`.
///
/// # Returns
/// `true` if the trait identifier following `dyn` is `Error`.
fn dyn_path_targets_error(toks: &[SimpleTok<'_>], dyn_idx: usize) -> bool {
    let mut cur = dyn_idx.saturating_add(1);
    let mut last_ident: Option<&str> = None;
    while let Some(&t) = toks.get(cur) {
        if let SimpleTok::Ident(id) = t {
            last_ident = Some(id);
            cur = cur.saturating_add(1);
        } else if t == SimpleTok::Colon2 {
            cur = cur.saturating_add(1);
        } else {
            break;
        }
    }
    last_ident == Some("Error")
}

/// Splits comment/string-stripped Rust text into [`SimpleTok`] tokens.
///
/// # Arguments
/// * `clean` - Sanitized Rust source slice.
///
/// # Returns
/// Ordered [`SimpleTok`] vector.
fn lex_simple_tokens(clean: &str) -> Vec<SimpleTok<'_>> {
    let bytes = clean.as_bytes();
    let mut out = Vec::new();
    let mut idx: usize = 0;

    while let Some(&b) = bytes.get(idx) {
        if b.is_ascii_whitespace() {
            idx = idx.saturating_add(1);
        } else if b.is_ascii_alphanumeric() || b == b'_' {
            let start = idx;
            while bytes
                .get(idx)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            {
                idx = idx.saturating_add(1);
            }
            out.push(SimpleTok::Ident(clean.get(start..idx).unwrap_or("")));
        } else if b == b'.' {
            out.push(SimpleTok::Dot);
            idx = idx.saturating_add(1);
        } else if b == b'!' {
            out.push(SimpleTok::Bang);
            idx = idx.saturating_add(1);
        } else if b == b':' && bytes.get(idx.saturating_add(1)).copied() == Some(b':') {
            out.push(SimpleTok::Colon2);
            idx = idx.saturating_add(2);
        } else if matches!(b, b'(' | b'[' | b'{') {
            out.push(SimpleTok::OpenGroup);
            idx = idx.saturating_add(1);
        } else {
            out.push(SimpleTok::Other);
            idx = idx.saturating_add(1);
        }
    }
    out
}
