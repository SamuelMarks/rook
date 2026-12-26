// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Context-sensitive R 4.6 `Tab` completion engine and shared prefix helpers (`rook-driver::repl::completion_history`).

use rook_eval::{
    RSession, StdPackageKind,
    builtins::all_base_builtin_names,
    value::RVal,
    vm::{VarSlot, Vm},
};
use std::collections::BTreeSet;

/// R reserved language keywords and literal constants offered during symbol `Tab` completion.
const R_COMPLETION_KEYWORDS: &[&str] = &[
    "FALSE",
    "Inf",
    "NA",
    "NA_character_",
    "NA_complex_",
    "NA_integer_",
    "NA_real_",
    "NULL",
    "NaN",
    "TRUE",
    "break",
    "else",
    "for",
    "function",
    "if",
    "in",
    "next",
    "repeat",
    "return",
    "while",
];

/// Semantic category of a `Tab` completion candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CompletionKind {
    /// Virtual/OS filesystem path inside an open `"..."` or `'...'` string literal.
    FilePath,
    /// Exported symbol after `pkg::`.
    NamespaceExport,
    /// Internal or exported binding after `pkg:::`.
    NamespaceInternal,
    /// Named list, `data.frame` column, or environment member after `obj$`.
    DollarMember,
    /// S4 slot or S7/object property after `obj@`.
    AtSlot,
    /// Formal parameter tag (`arg = `) inside an active function call `fn(...)`.
    ArgumentTag,
    /// Lexical, `.GlobalEnv`, attached package, builtin, or keyword identifier.
    SymbolOrKeyword,
}

/// Single `Tab` completion suggestion produced by [`complete_r_line`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// Display text of the completed token (e.g. `"Sepal.Length"`, `"na.rm = "`, `"data/"`).
    pub display: String,
    /// Remaining suffix to insert at the cursor position after the already-typed prefix.
    pub insert_suffix: String,
    /// Completion context category.
    pub kind: CompletionKind,
}

/// Clamps `cursor_byte` down to the nearest valid UTF-8 character boundary within `line`.
///
/// # Arguments
/// * `line` - Input UTF-8 string.
/// * `cursor_byte` - Requested byte offset.
///
/// # Returns
/// Valid UTF-8 boundary offset in `0..=line.len()`.
#[must_use]
pub(super) fn clamp_char_boundary(line: &str, cursor_byte: usize) -> usize {
    let mut pos = cursor_byte.min(line.len());
    while pos > 0 && !line.is_char_boundary(pos) {
        pos = pos.saturating_sub(1);
    }
    pos
}

/// Returns `true` when `ch` may appear in a bare R syntactic identifier.
///
/// # Arguments
/// * `ch` - Candidate Unicode scalar value.
///
/// # Returns
/// `true` for ASCII alphanumerics, `'.'`, and `'_'`.
#[inline]
#[must_use]
const fn is_r_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '.' || ch == '_'
}

/// Detects whether `prefix` ends inside an unclosed `"..."` or `'...'` string literal.
///
/// # Arguments
/// * `prefix` - Slice of the input line up to the cursor.
///
/// # Returns
/// `Some(open_content)` when cursor is inside a string literal, otherwise `None`.
#[must_use]
fn scan_open_string_prefix(prefix: &str) -> Option<&str> {
    let mut open_quote: Option<(char, usize)> = None;
    let mut escaped = false;
    for (byte_idx, ch) in prefix.char_indices() {
        if let Some((q, _)) = open_quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                open_quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            open_quote = Some((ch, byte_idx.saturating_add(1)));
        }
    }
    open_quote.and_then(|(_, start)| prefix.get(start..))
}

/// Returns formal parameter names for common `RVal::Builtin` functions.
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// Static slice of formal argument names.
#[must_use]
pub fn known_builtin_formals(name: &str) -> &'static [&'static str] {
    match name {
        "seq" | "seq.int" => &["from", "to", "by", "length.out", "along.with"],
        "rep" => &["x", "times", "length.out", "each"],
        "matrix" => &["data", "nrow", "ncol", "byrow", "dimnames"],
        "data.frame" => &["row.names", "check.rows", "check.names", "stringsAsFactors"],
        "sum" | "prod" | "min" | "max" | "range" | "mean" | "median" | "sd" | "var" => {
            &["x", "na.rm"]
        }
        "plot" | "plot.default" => &[
            "x", "y", "type", "main", "sub", "xlab", "ylab", "col", "pch",
        ],
        "read.csv" | "read.table" => &[
            "file",
            "header",
            "sep",
            "quote",
            "na.strings",
            "nrows",
            "skip",
            "stringsAsFactors",
        ],
        "grep" | "grepl" | "grepv" => &[
            "pattern",
            "x",
            "ignore.case",
            "perl",
            "value",
            "fixed",
            "useBytes",
            "invert",
        ],
        "sub" | "gsub" => &[
            "pattern",
            "replacement",
            "x",
            "ignore.case",
            "perl",
            "fixed",
            "useBytes",
        ],
        "library" | "require" => &[
            "package",
            "lib.loc",
            "character.only",
            "logical.return",
            "quietly",
            "include.only",
            "exclude",
        ],
        "use" => &["package", "include.only"],
        "rnorm" => &["n", "mean", "sd"],
        "lm" => &["formula", "data", "subset", "weights"],
        "glm" => &["formula", "family", "data", "weights"],
        "optim" => &[
            "par", "fn", "gr", "method", "lower", "upper", "control", "hessian",
        ],
        "history" => &["max.show", "reverse", "pattern"],
        "savehistory" | "loadhistory" => &["file"],
        "Rprof" => &[
            "filename",
            "append",
            "interval",
            "memory.profiling",
            "gc.profiling",
            "line.profiling",
        ],
        _ => &[],
    }
}

/// Looks up an [`rook_eval::vm::EnvSlot`] in `vm.envs` without redundant fallible branches.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `eid` - Arena environment slot id.
///
/// # Returns
/// Borrowed [`rook_eval::vm::EnvSlot`] if `eid` is in bounds.
#[inline]
#[must_use]
fn env_slot_ref(vm: &Vm, eid: u32) -> Option<&rook_eval::vm::EnvSlot> {
    vm.envs.get(usize::try_from(eid).unwrap_or(usize::MAX))
}

/// Inserts all binding names from environment `eid` into `dst` if `eid` is valid.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `eid` - Environment slot id.
/// * `dst` - Destination symbol set.
fn collect_env_binding_names(vm: &Vm, eid: u32, dst: &mut BTreeSet<String>) {
    if let Some(slot) = env_slot_ref(vm, eid) {
        for k in slot.bindings.keys() {
            dst.insert(k.clone());
        }
    }
}

/// Resolves an eager variable binding from `.GlobalEnv`, attached search entries, or `baseenv()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Identifier to inspect.
///
/// # Returns
/// Borrowed [`RVal`] when bound eagerly, otherwise `None`.
#[must_use]
pub(super) fn peek_eager_binding<'a>(vm: &'a Vm, name: &str) -> Option<&'a RVal> {
    let mut env_ids = vec![Vm::GLOBAL_ENV];
    for entry in &vm.namespaces.search_entries {
        env_ids.push(entry.env_id);
    }
    env_ids.push(Vm::BASE_ENV);
    for eid in env_ids {
        if let Some(VarSlot::Eager(val)) =
            env_slot_ref(vm, eid).and_then(|slot| slot.bindings.get(name))
        {
            return Some(val);
        }
    }
    None
}

/// Detects whether `before_ident` is positioned at a formal argument slot inside `callee(...)`.
///
/// # Arguments
/// * `before_ident` - Line prefix immediately preceding the current identifier token.
///
/// # Returns
/// `Some(callee_name)` when directly at an argument name slot, otherwise `None`.
#[must_use]
fn enclosing_call_callee(before_ident: &str) -> Option<&str> {
    let mut paren_depth: i32 = 0;
    let mut bracket_depth: i32 = 0;
    let mut brace_depth: i32 = 0;
    let mut in_current_arg = true;
    let mut saw_equals_in_current_arg = false;
    let mut in_quote: Option<char> = None;

    for (idx, ch) in before_ident.char_indices().rev() {
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        let at_top = paren_depth == 0 && bracket_depth == 0 && brace_depth == 0;
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            ')' => paren_depth = paren_depth.saturating_add(1),
            ']' => bracket_depth = bracket_depth.saturating_add(1),
            '}' => brace_depth = brace_depth.saturating_add(1),
            '[' => {
                if bracket_depth == 0 {
                    return None;
                }
                bracket_depth = bracket_depth.saturating_sub(1);
            }
            '{' => {
                if brace_depth == 0 {
                    return None;
                }
                brace_depth = brace_depth.saturating_sub(1);
            }
            ',' if at_top => {
                if saw_equals_in_current_arg {
                    return None;
                }
                in_current_arg = false;
            }
            '=' if at_top && in_current_arg => {
                let prev = before_ident.get(..idx).and_then(|s| s.chars().next_back());
                let next = before_ident
                    .get(idx.saturating_add(1)..)
                    .and_then(|s| s.chars().next());
                if !matches!(prev, Some('=' | '!' | '<' | '>')) && next != Some('=') {
                    saw_equals_in_current_arg = true;
                }
            }
            '(' => {
                if paren_depth > 0 {
                    paren_depth = paren_depth.saturating_sub(1);
                    continue;
                }
                if !at_top || saw_equals_in_current_arg {
                    return None;
                }
                let head = before_ident.get(..idx).unwrap_or("").trim_end();
                let ident_start = head
                    .char_indices()
                    .rev()
                    .take_while(|&(_, c)| is_r_ident_char(c))
                    .last()
                    .map(|(i, _)| i)?;
                return head.get(ident_start..);
            }
            _ => {}
        }
    }
    None
}

/// Extracts the trailing R identifier token from `s`.
///
/// # Arguments
/// * `s` - Input prefix slice.
///
/// # Returns
/// Trailing `[A-Za-z0-9._]*` slice.
#[must_use]
fn trailing_r_ident(s: &str) -> &str {
    let start = s
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_r_ident_char(c))
        .last()
        .map_or(s.len(), |(i, _)| i);
    s.get(start..).unwrap_or("")
}

/// Completes filesystem paths inside an unclosed `"..."` or `'...'` string literal.
///
/// # Arguments
/// * `session` - Active [`RSession`].
/// * `raw_path` - Open string literal content.
///
/// # Returns
/// Sorted file/directory [`CompletionItem`]s.
fn complete_vfs_path_prefix(session: &RSession, raw_path: &str) -> Vec<CompletionItem> {
    let (dir_query, leaf_pre) = raw_path.rfind('/').map_or((".", raw_path), |slash_idx| {
        let dir_part = raw_path.get(..slash_idx).unwrap_or("");
        let dir_arg = if dir_part.is_empty() { "/" } else { dir_part };
        let leaf = raw_path.get(slash_idx.saturating_add(1)..).unwrap_or("");
        (dir_arg, leaf)
    });
    let mut out = Vec::new();
    for (entry_name, is_dir) in session.vm.io_host.vfs.list_dir(dir_query) {
        if let Some(rest) = entry_name.strip_prefix(leaf_pre) {
            let trail = if is_dir { "/" } else { "" };
            out.push(CompletionItem {
                display: format!("{entry_name}{trail}"),
                insert_suffix: format!("{rest}{trail}"),
                kind: CompletionKind::FilePath,
            });
        }
    }
    out.sort_by(|a, b| a.display.cmp(&b.display));
    out
}

/// Completes `pkg::member` or `pkg:::member` namespace symbols.
///
/// # Arguments
/// * `session` - Active [`RSession`].
/// * `pkg_name` - Package identifier preceding `::` or `:::`.
/// * `is_internal` - `true` for `:::`, `false` for `::`.
/// * `ident_pre` - Partial member prefix.
///
/// # Returns
/// Matching [`CompletionItem`]s.
fn complete_namespace_symbols(
    session: &RSession,
    pkg_name: &str,
    is_internal: bool,
    ident_pre: &str,
) -> Vec<CompletionItem> {
    let mut syms = BTreeSet::new();
    if let Some(ns_rec) = session
        .vm
        .namespaces
        .by_name
        .get(pkg_name)
        .and_then(|ns_id| session.vm.namespaces.records.get(ns_id.zero_index()))
        .and_then(Option::as_ref)
    {
        if is_internal {
            collect_env_binding_names(&session.vm, ns_rec.ns_env_id, &mut syms);
        } else {
            syms.extend(
                session
                    .vm
                    .namespaces
                    .export_tables
                    .get(ns_rec.lifecycle.exports_id().zero_index())
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        for ds in &ns_rec.lazy_data_names {
            syms.insert(ds.clone());
        }
    } else if let Some(std_pkg) = StdPackageKind::from_name(pkg_name) {
        for &s in std_pkg.intrinsic_exports() {
            syms.insert(s.to_owned());
        }
        for &s in std_pkg.bundled_extra_exports() {
            syms.insert(s.to_owned());
        }
    }
    let kind = if is_internal {
        CompletionKind::NamespaceInternal
    } else {
        CompletionKind::NamespaceExport
    };
    syms.into_iter()
        .filter_map(|s| {
            s.strip_prefix(ident_pre).map(|rest| CompletionItem {
                insert_suffix: rest.to_owned(),
                display: s.clone(),
                kind,
            })
        })
        .collect()
}

/// Completes `obj$col` list, `data.frame`, or environment members.
///
/// # Arguments
/// * `session` - Active [`RSession`].
/// * `before_dollar` - Prefix before `$`.
/// * `ident_pre` - Partial member prefix.
///
/// # Returns
/// Matching [`CompletionItem`]s.
fn complete_dollar_members(
    session: &RSession,
    before_dollar: &str,
    ident_pre: &str,
) -> Vec<CompletionItem> {
    let obj_name = trailing_r_ident(before_dollar);
    let mut fields = BTreeSet::new();
    if !obj_name.is_empty()
        && let Some(val) = peek_eager_binding(&session.vm, obj_name)
    {
        match val {
            RVal::List(lb) => {
                if let Some(ref names) = lb.attrs.names {
                    for nm in names.iter().flatten() {
                        fields.insert(nm.clone());
                    }
                }
            }
            RVal::Env(eid) => collect_env_binding_names(&session.vm, *eid, &mut fields),
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => {}
        }
    }
    fields
        .into_iter()
        .filter_map(|f| {
            f.strip_prefix(ident_pre).map(|rest| CompletionItem {
                insert_suffix: rest.to_owned(),
                display: f.clone(),
                kind: CompletionKind::DollarMember,
            })
        })
        .collect()
}

/// Completes `obj@slot` S4 slots and S7/custom object properties.
///
/// # Arguments
/// * `session` - Active [`RSession`].
/// * `before_at` - Prefix before `@`.
/// * `ident_pre` - Partial slot prefix.
///
/// # Returns
/// Matching [`CompletionItem`]s.
fn complete_at_slots(session: &RSession, before_at: &str, ident_pre: &str) -> Vec<CompletionItem> {
    let obj_name = trailing_r_ident(before_at);
    let mut slots = BTreeSet::new();
    if !obj_name.is_empty()
        && let Some(val) = peek_eager_binding(&session.vm, obj_name)
    {
        if let RVal::S4(s4b) = val {
            for k in s4b.slots.keys() {
                slots.insert(k.clone());
            }
        } else if let Some(attrs) = val.attrs() {
            for k in attrs.custom.keys() {
                if !k.starts_with('.') {
                    slots.insert(k.clone());
                }
            }
        }
    }
    slots
        .into_iter()
        .filter_map(|s| {
            s.strip_prefix(ident_pre).map(|rest| CompletionItem {
                insert_suffix: rest.to_owned(),
                display: s.clone(),
                kind: CompletionKind::AtSlot,
            })
        })
        .collect()
}

/// Computes sorted, context-sensitive R 4.6 `Tab` completion candidates at `cursor_byte` in `line`.
///
/// # Arguments
/// * `session` - Active [`RSession`] providing lexical, namespace, object, and `VfsPort` state.
/// * `line` - Current UTF-8 input line.
/// * `cursor_byte` - Byte offset of the cursor within `line`.
///
/// # Returns
/// Ordered list of [`CompletionItem`] candidates matching the token prefix under the cursor.
#[must_use]
pub fn complete_r_line(session: &RSession, line: &str, cursor_byte: usize) -> Vec<CompletionItem> {
    let end = clamp_char_boundary(line, cursor_byte);
    let prefix = line.get(..end).unwrap_or(line);

    if let Some(raw_path) = scan_open_string_prefix(prefix) {
        return complete_vfs_path_prefix(session, raw_path);
    }

    let ident_pre = trailing_r_ident(prefix);
    let ident_start = prefix.len().saturating_sub(ident_pre.len());
    let before_ident = prefix.get(..ident_start).unwrap_or("");

    let ns_split = before_ident
        .strip_suffix(":::")
        .map(|b| (b, true))
        .or_else(|| before_ident.strip_suffix("::").map(|b| (b, false)));
    if let Some((before_colons, is_internal)) = ns_split {
        let pkg_name = trailing_r_ident(before_colons);
        if !pkg_name.is_empty() {
            return complete_namespace_symbols(session, pkg_name, is_internal, ident_pre);
        }
    }
    if let Some(before_dollar) = before_ident.strip_suffix('$') {
        return complete_dollar_members(session, before_dollar, ident_pre);
    }
    if let Some(before_at) = before_ident.strip_suffix('@') {
        return complete_at_slots(session, before_at, ident_pre);
    }

    let mut items = Vec::new();
    if let Some(callee) = enclosing_call_callee(before_ident) {
        let mut param_names: Vec<String> = Vec::new();
        if let Some(RVal::Closure(cl)) = peek_eager_binding(&session.vm, callee) {
            for p in &cl.params {
                if p.name != "..." {
                    param_names.push(p.name.clone());
                }
            }
        } else if peek_eager_binding(&session.vm, callee)
            .is_none_or(|v| matches!(v, RVal::Builtin(_)))
        {
            for &p in known_builtin_formals(callee) {
                param_names.push(p.to_owned());
            }
        }
        for pname in param_names {
            if let Some(rest) = pname.strip_prefix(ident_pre) {
                items.push(CompletionItem {
                    display: format!("{pname} = "),
                    insert_suffix: format!("{rest} = "),
                    kind: CompletionKind::ArgumentTag,
                });
            }
        }
    }

    if !ident_pre.is_empty() {
        let mut sym_pool = BTreeSet::new();
        collect_env_binding_names(&session.vm, Vm::GLOBAL_ENV, &mut sym_pool);
        for entry in &session.vm.namespaces.search_entries {
            collect_env_binding_names(&session.vm, entry.env_id, &mut sym_pool);
        }
        for &b in all_base_builtin_names() {
            sym_pool.insert(b.to_owned());
        }
        for &kw in R_COMPLETION_KEYWORDS {
            sym_pool.insert(kw.to_owned());
        }
        for sym in sym_pool {
            if let Some(rest) = sym.strip_prefix(ident_pre) {
                items.push(CompletionItem {
                    insert_suffix: rest.to_owned(),
                    display: sym,
                    kind: CompletionKind::SymbolOrKeyword,
                });
            }
        }
    }
    items
}

/// Computes the longest shared UTF-8 prefix across all `insert_suffix` fields in `items`.
///
/// # Arguments
/// * `items` - Slice of [`CompletionItem`]s.
///
/// # Returns
/// Longest common suffix string that can be inserted unambiguously.
#[must_use]
pub fn shared_insert_prefix(items: &[CompletionItem]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut common = first.insert_suffix.clone();
    for item in items.iter().skip(1) {
        let matched_bytes = common
            .chars()
            .zip(item.insert_suffix.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        common.truncate(matched_bytes);
        if common.is_empty() {
            break;
        }
    }
    common
}
