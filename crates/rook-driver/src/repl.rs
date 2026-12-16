// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-line parser-aware interactive REPL, ANSI line editor, history, and `Tab` completion (`rook-driver::repl`).
//!
//! Upgrades `rook repl` to a full R 4.6 interactive shell featuring:
//! - Hexagonal [`TtyLinePort`] with [`InMemoryTtyAdapter`], [`BufReadTtyAdapter`], and pure-Rust
//!   [`RawAnsiTtyEditor`] (cursor movement, persistent `.rook_history`, `Ctrl-R` reverse search,
//!   `Ctrl-C` evaluation/input cancellation, and `Tab` completion).
//! - Delimiter- and EOF-aware multi-line continuation (`+ ` prompt) powered by `rook-lexer` and `rook-parser`.
//! - R 4.6 startup and shutdown lifecycle (`.Renviron`, `.Rprofile`, `--vanilla` / `--no-init-file` /
//!   `--no-environ`, `.First()`, `.Last()`, and `.Last.value` tracking in `.GlobalEnv`).
//! - Context-sensitive `Tab` completion across string literal paths (`VfsPort`), `pkg::` / `pkg:::`,
//!   `$` list/environment/`data.frame` columns, `@` S4/S7 slots, function formal arguments, and symbols.

use crate::cli::ReplInitOptions;
use crate::pipeline::jit_prepare_r_module;
use rook_ast::AstArena;
use rook_codegen::{CodegenContext, JitEngine, OptLevel};
use rook_core::FileId;
use rook_error::{RookError, RookResult, render_diagnostic};
use rook_eval::{
    RSession, StdPackageKind,
    builtins::all_base_builtin_names,
    value::RVal,
    vm::{VarSlot, Vm},
};
use rook_lexer::lex_source;
use rook_parser::parse_tokens_with_arena;
use rook_rt::RtHeap;
use rook_source::{SourceMap, SymbolInterner};
use std::collections::BTreeSet;
use std::io::{BufRead, Read, Write};

/// Default history filename persisted in `VfsPort` across interactive sessions.
pub const DEFAULT_HISTORY_FILE: &str = ".rook_history";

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

// =============================================================================
// 1. Multi-Line Parser-Aware Completeness Classification
// =============================================================================

/// Classification of an interactive REPL buffer after lexing and error-recovering parsing.
#[derive(Debug)]
pub enum ReplCompleteness {
    /// Buffer contains only whitespace and/or `#` comments.
    Empty,
    /// Buffer forms one or more syntactically complete R statements ready to evaluate.
    Complete,
    /// Buffer ended mid-string, mid-delimiter (`(`, `[`, `[[`, `{`), or after a trailing operator/header (`+ ` prompt).
    Incomplete,
    /// Buffer contains a definite non-EOF lexical or syntax error that cannot be fixed by appending lines.
    DefiniteError(
        /// First definite lexical or syntax diagnostic.
        RookError,
    ),
}

/// Checks whether `source` is empty, syntactically complete, requires multi-line `+ ` continuation,
/// or has already encountered an irrecoverable syntax error prior to end-of-input.
///
/// # Arguments
/// * `file` - Virtual [`FileId`] attached to any produced [`RookError`] spans.
/// * `source` - Accumulated multi-line UTF-8 R input buffer.
///
/// # Returns
/// [`ReplCompleteness`] driving `"rook> "` vs `"+ "` prompt selection.
#[must_use]
pub fn check_repl_completeness(file: FileId, source: &str) -> ReplCompleteness {
    if source.trim().is_empty() {
        return ReplCompleteness::Empty;
    }
    let mut interner = SymbolInterner::new();
    let tokens = match lex_source(file, source, &mut interner) {
        Ok(toks) => toks,
        Err(RookError::LexerUnterminatedLiteral { kind, span }) => {
            if kind == "special infix operator" {
                return ReplCompleteness::DefiniteError(RookError::LexerUnterminatedLiteral {
                    kind,
                    span,
                });
            }
            return ReplCompleteness::Incomplete;
        }
        Err(other_err) => return ReplCompleteness::DefiniteError(other_err),
    };

    let eof_pos = tokens.last().map_or(0_u32, |tok| tok.span.start().raw());
    let outcome = parse_tokens_with_arena(file, source, tokens, &interner, AstArena::new());
    let mut errs = outcome.errors.into_iter();
    let Some(first_err) = errs.next() else {
        return if outcome.module.top_stmts.is_empty() {
            ReplCompleteness::Empty
        } else {
            ReplCompleteness::Complete
        };
    };

    if let RookError::ParserMismatchedDelimiter { close_span, .. } = &first_err
        && close_span.start().raw() >= eof_pos
    {
        return ReplCompleteness::Incomplete;
    }
    if let RookError::ParserUnexpectedToken { span, .. } = &first_err
        && span.start().raw() >= eof_pos
    {
        return ReplCompleteness::Incomplete;
    }
    ReplCompleteness::DefiniteError(first_err)
}

// =============================================================================
// 2. Context-Sensitive R 4.6 `Tab` Completion Engine
// =============================================================================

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
fn clamp_char_boundary(line: &str, cursor_byte: usize) -> usize {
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
/// `true` for ASCII/Unicode alphanumerics, `'.'`, and `'_'`.
#[inline]
#[must_use]
const fn is_r_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '.' || ch == '_'
}

/// Detects whether `prefix` ends inside an unclosed `"..."` or `'...'` string literal and returns
/// the unescaped literal prefix typed after the opening quote.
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

/// Returns formal parameter names for common `RVal::Builtin` functions to power `foo(<Tab>` completion.
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// Static slice of formal argument names.
#[must_use]
pub(crate) fn known_builtin_formals(name: &str) -> &'static [&'static str] {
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

/// Resolves a variable or callable symbol without side effects from `.GlobalEnv`, attached search-path
/// entries, or `baseenv()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Identifier to inspect.
///
/// # Returns
/// Borrowed [`RVal`] when bound eagerly, otherwise `None`.
#[must_use]
fn peek_eager_binding<'a>(vm: &'a Vm, name: &str) -> Option<&'a RVal> {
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

/// Detects whether `before_ident` is positioned inside an unclosed call `callee(arg1 = 1, ` where
/// an argument name `tag = ` may be completed, returning `Some(callee_name)`.
///
/// # Arguments
/// * `before_ident` - Line prefix immediately preceding the current identifier token.
///
/// # Returns
/// `Some(callee_name)` when directly at an argument name slot of `callee(...)`, otherwise `None`.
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
#[allow(clippy::too_many_lines)]
pub fn complete_r_line(session: &RSession, line: &str, cursor_byte: usize) -> Vec<CompletionItem> {
    let end = clamp_char_boundary(line, cursor_byte);
    let prefix = line.get(..end).unwrap_or(line);

    // 1. String literal path completion via `VfsPort`
    if let Some(raw_path) = scan_open_string_prefix(prefix) {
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
        return out;
    }

    // Extract trailing identifier prefix `[A-Za-z0-9._]*`
    let ident_start = prefix
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_r_ident_char(c))
        .last()
        .map_or(prefix.len(), |(i, _)| i);
    let ident_pre = prefix.get(ident_start..).unwrap_or("");
    let before_ident = prefix.get(..ident_start).unwrap_or("");

    // 2. `pkg:::member` or `pkg::member` completion
    let ns_split = before_ident
        .strip_suffix(":::")
        .map(|b| (b, true))
        .or_else(|| before_ident.strip_suffix("::").map(|b| (b, false)));
    if let Some((before_colons, is_internal)) = ns_split {
        let pkg_start = before_colons
            .char_indices()
            .rev()
            .take_while(|&(_, c)| is_r_ident_char(c))
            .last()
            .map_or(before_colons.len(), |(i, _)| i);
        let pkg_name = before_colons.get(pkg_start..).unwrap_or("");
        if !pkg_name.is_empty() {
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
            return syms
                .into_iter()
                .filter_map(|s| {
                    s.strip_prefix(ident_pre).map(|rest| CompletionItem {
                        insert_suffix: rest.to_owned(),
                        display: s.clone(),
                        kind,
                    })
                })
                .collect();
        }
    }

    // 3. `obj$col` list / `data.frame` / environment member completion
    if let Some(before_dollar) = before_ident.strip_suffix('$') {
        let obj_start = before_dollar
            .char_indices()
            .rev()
            .take_while(|&(_, c)| is_r_ident_char(c))
            .last()
            .map_or(before_dollar.len(), |(i, _)| i);
        let obj_name = before_dollar.get(obj_start..).unwrap_or("");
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
                RVal::Env(eid) => {
                    collect_env_binding_names(&session.vm, *eid, &mut fields);
                }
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
        return fields
            .into_iter()
            .filter_map(|f| {
                f.strip_prefix(ident_pre).map(|rest| CompletionItem {
                    insert_suffix: rest.to_owned(),
                    display: f.clone(),
                    kind: CompletionKind::DollarMember,
                })
            })
            .collect();
    }

    // 4. `obj@slot` S4 slot & S7 property completion
    if let Some(before_at) = before_ident.strip_suffix('@') {
        let obj_start = before_at
            .char_indices()
            .rev()
            .take_while(|&(_, c)| is_r_ident_char(c))
            .last()
            .map_or(before_at.len(), |(i, _)| i);
        let obj_name = before_at.get(obj_start..).unwrap_or("");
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
        return slots
            .into_iter()
            .filter_map(|s| {
                s.strip_prefix(ident_pre).map(|rest| CompletionItem {
                    insert_suffix: rest.to_owned(),
                    display: s.clone(),
                    kind: CompletionKind::AtSlot,
                })
            })
            .collect();
    }

    let mut items = Vec::new();

    // 5. Enclosing call formal argument completion (`foo(<Tab>` -> `arg = `)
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

    // 6. General symbol/keyword completion (only when non-empty prefix)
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
/// * `items` - Non-empty slice of [`CompletionItem`]s.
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

// =============================================================================
// 3. Hexagonal `TtyLinePort` & Pure-Rust Raw ANSI Terminal Line Editor
// =============================================================================

/// Result of a single interactive prompt read from [`TtyLinePort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtyReadOutcome {
    /// User submitted a line of text (without trailing newline required).
    Line(
        /// Submitted UTF-8 line content.
        String,
    ),
    /// User pressed `Ctrl-C`, cancelling any active input/continuation without exiting the REPL.
    Interrupt,
    /// User pressed `Ctrl-D` on an empty prompt or the input stream reached `EOF`.
    Eof,
}

/// Hexagonal terminal line-editing port abstracting line readers, raw ANSI TTYs, and scripted tests.
pub trait TtyLinePort {
    /// Prompts with `prompt` and reads the next interactive [`TtyReadOutcome`].
    ///
    /// # Arguments
    /// * `prompt` - Prompt string (`"rook> "` or `"+ "`).
    /// * `session` - Active [`RSession`] for live `Tab` completion.
    /// * `out` - Output stream for prompt rendering and completion menus.
    ///
    /// # Returns
    /// [`TtyReadOutcome`] (`Line`, `Interrupt`, or `Eof`).
    ///
    /// # Errors
    /// Propagates stream read/write [`RookError::Io`] failures.
    fn read_repl_line(
        &mut self,
        prompt: &str,
        session: &RSession,
        out: &mut dyn Write,
    ) -> RookResult<TtyReadOutcome>;

    /// Appends a completed statement to the editor's command history ring.
    ///
    /// # Arguments
    /// * `entry` - Trimmed R expression string.
    fn record_history(&mut self, entry: &str);

    /// Replaces the editor's command history list (e.g. after restoring `.rook_history`).
    ///
    /// # Arguments
    /// * `entries` - Ordered history entries from oldest to newest.
    fn set_history_entries(&mut self, entries: Vec<String>);

    /// Returns the editor's current command history slice.
    ///
    /// # Returns
    /// Ordered history slice.
    fn history_entries(&self) -> &[String];
}

/// [`TtyLinePort`] adapter wrapping a standard [`BufRead`] stream (`stdin`, pipe, or `Cursor`).
pub struct BufReadTtyAdapter<'a> {
    /// Underlying line-buffered reader.
    reader: &'a mut dyn BufRead,
    /// Recorded command history entries.
    history: Vec<String>,
}

impl<'a> BufReadTtyAdapter<'a> {
    /// Wraps `reader` into a [`BufReadTtyAdapter`].
    ///
    /// # Arguments
    /// * `reader` - Line-buffered input stream.
    ///
    /// # Returns
    /// Initialized [`BufReadTtyAdapter`].
    pub fn new(reader: &'a mut dyn BufRead) -> Self {
        Self {
            reader,
            history: Vec::new(),
        }
    }
}

/// Writes `text` to `out` and flushes `out` as a single terminal output choke point.
///
/// # Arguments
/// * `out` - Destination output writer.
/// * `text` - UTF-8 terminal bytes to emit.
///
/// # Returns
/// `Ok(())` once written and flushed.
///
/// # Errors
/// Propagates [`RookError::Io`] stream write or flush errors.
fn write_and_flush(out: &mut dyn Write, text: &str) -> RookResult<()> {
    out.write_all(text.as_bytes()).map_err(RookError::from)?;
    out.flush().map_err(RookError::from)
}

impl TtyLinePort for BufReadTtyAdapter<'_> {
    /// Reads one newline-terminated line from `self.reader` after writing `prompt`.
    ///
    /// # Arguments
    /// * `prompt` - Prompt string written to `out`.
    /// * `_session` - Unused [`RSession`] reference.
    /// * `out` - Destination prompt writer.
    ///
    /// # Returns
    /// [`TtyReadOutcome::Line`] or [`TtyReadOutcome::Eof`].
    ///
    /// # Errors
    /// Propagates stream read/write [`RookError::Io`] errors.
    fn read_repl_line(
        &mut self,
        prompt: &str,
        _session: &RSession,
        out: &mut dyn Write,
    ) -> RookResult<TtyReadOutcome> {
        write_and_flush(out, prompt)?;
        let mut line = String::new();
        let n = self.reader.read_line(&mut line).map_err(RookError::from)?;
        if n == 0 {
            return Ok(TtyReadOutcome::Eof);
        }
        Ok(TtyReadOutcome::Line(
            line.trim_end_matches(['\r', '\n']).to_owned(),
        ))
    }

    /// Appends a non-empty command string to `self.history`.
    ///
    /// # Arguments
    /// * `entry` - Trimmed R expression string.
    fn record_history(&mut self, entry: &str) {
        if !entry.is_empty() {
            self.history.push(entry.to_owned());
        }
    }

    /// Replaces `self.history` with `entries`.
    ///
    /// # Arguments
    /// * `entries` - Ordered history entries.
    fn set_history_entries(&mut self, entries: Vec<String>) {
        self.history = entries;
    }

    /// Returns the recorded history entries slice.
    ///
    /// # Returns
    /// Ordered history entries.
    fn history_entries(&self) -> &[String] {
        &self.history
    }
}

/// Scripted interactive terminal event consumed by [`InMemoryTtyAdapter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptedTtyEvent {
    /// Submit `line` directly as if `Enter` was pressed.
    Line(
        /// Input line text.
        String,
    ),
    /// Trigger `Tab` completion at `cursor` on `partial`, then submit the resulting line!
    TabCompleteAndSubmit {
        /// Partial line text before `Tab`.
        partial: String,
        /// Byte offset of cursor when `Tab` is pressed.
        cursor: usize,
    },
    /// Perform `Ctrl-R` reverse history search for `query` and submit the matched line (or empty if none).
    ReverseSearchAndSubmit(
        /// Substring search query.
        String,
    ),
    /// Emit `Ctrl-C` (`TtyReadOutcome::Interrupt`).
    Interrupt,
    /// Emit `Ctrl-D` / end-of-input (`TtyReadOutcome::Eof`).
    Eof,
}

/// Deterministic in-memory [`TtyLinePort`] adapter driving scripted unit and integration tests.
#[derive(Debug, Default)]
pub struct InMemoryTtyAdapter {
    /// Ordered queue of scripted events (`0..cursor`).
    events: Vec<ScriptedTtyEvent>,
    /// Next event index to dequeue.
    cursor: usize,
    /// Recorded command history entries.
    history: Vec<String>,
}

impl InMemoryTtyAdapter {
    /// Constructs a new [`InMemoryTtyAdapter`] from an ordered vector of [`ScriptedTtyEvent`]s.
    ///
    /// # Arguments
    /// * `events` - Scripted terminal interactions.
    ///
    /// # Returns
    /// Initialized [`InMemoryTtyAdapter`].
    #[must_use]
    pub const fn new(events: Vec<ScriptedTtyEvent>) -> Self {
        Self {
            events,
            cursor: 0,
            history: Vec::new(),
        }
    }
}

impl TtyLinePort for InMemoryTtyAdapter {
    /// Dequeues and processes the next [`ScriptedTtyEvent`] after writing `prompt` to `out`.
    ///
    /// # Arguments
    /// * `prompt` - Prompt string written to `out`.
    /// * `session` - Active [`RSession`] queried for `Tab` completions.
    /// * `out` - Output stream receiving prompts and completion menus.
    ///
    /// # Returns
    /// Next [`TtyReadOutcome`] (`Eof` once the scripted event queue is exhausted).
    ///
    /// # Errors
    /// Propagates output stream [`RookError::Io`] errors.
    fn read_repl_line(
        &mut self,
        prompt: &str,
        session: &RSession,
        out: &mut dyn Write,
    ) -> RookResult<TtyReadOutcome> {
        let mut rendered = String::from(prompt);
        let outcome = if let Some(ev) = self.events.get(self.cursor).cloned() {
            self.cursor = self.cursor.saturating_add(1);
            match ev {
                ScriptedTtyEvent::Line(s) => TtyReadOutcome::Line(s),
                ScriptedTtyEvent::TabCompleteAndSubmit {
                    mut partial,
                    cursor,
                } => {
                    let cands = complete_r_line(session, &partial, cursor);
                    let ins_pos = clamp_char_boundary(&partial, cursor);
                    match cands.as_slice() {
                        [] => {}
                        [only] => partial.insert_str(ins_pos, &only.insert_suffix),
                        many => {
                            let shared = shared_insert_prefix(many);
                            if shared.is_empty() {
                                let listing: Vec<&str> =
                                    many.iter().map(|c| c.display.as_str()).collect();
                                rendered.push('\n');
                                rendered.push_str(&listing.join("  "));
                                rendered.push('\n');
                            } else {
                                partial.insert_str(ins_pos, &shared);
                            }
                        }
                    }
                    TtyReadOutcome::Line(partial)
                }
                ScriptedTtyEvent::ReverseSearchAndSubmit(query) => {
                    let found = self
                        .history
                        .iter()
                        .rev()
                        .find(|entry| entry.contains(&query))
                        .cloned()
                        .unwrap_or_default();
                    TtyReadOutcome::Line(found)
                }
                ScriptedTtyEvent::Interrupt => {
                    rendered.push_str("^C\n");
                    TtyReadOutcome::Interrupt
                }
                ScriptedTtyEvent::Eof => TtyReadOutcome::Eof,
            }
        } else {
            TtyReadOutcome::Eof
        };
        write_and_flush(out, &rendered)?;
        Ok(outcome)
    }

    /// Appends a non-empty command string to `self.history`.
    ///
    /// # Arguments
    /// * `entry` - Trimmed R expression string.
    fn record_history(&mut self, entry: &str) {
        if !entry.is_empty() {
            self.history.push(entry.to_owned());
        }
    }

    /// Replaces `self.history` with `entries`.
    ///
    /// # Arguments
    /// * `entries` - Ordered history entries.
    fn set_history_entries(&mut self, entries: Vec<String>) {
        self.history = entries;
    }

    /// Returns the recorded history entries slice.
    ///
    /// # Returns
    /// Ordered history entries.
    fn history_entries(&self) -> &[String] {
        &self.history
    }
}

/// Pure-Rust raw ANSI/VT100 terminal line editor implementing [`TtyLinePort`] over any [`Read`] byte stream.
///
/// Supports Left/Right/Home/End cursor navigation, Up/Down history recall, Backspace/Delete,
/// `Ctrl-A`/`Ctrl-E`/`Ctrl-K`/`Ctrl-U`, `Ctrl-R` reverse incremental search, `Ctrl-C` interrupt,
/// `Ctrl-D` EOF/delete, and live `Tab` completion.
pub struct RawAnsiTtyEditor<'a> {
    /// Raw byte input stream.
    input: &'a mut dyn Read,
    /// Persistent command history ring.
    history: Vec<String>,
}

/// Multi-byte ANSI/UTF-8 input decoder state inside [`RawAnsiTtyEditor`].
enum AnsiDecodeMode {
    /// Waiting for a top-level ASCII, control, `ESC`, or UTF-8 lead byte.
    Normal,
    /// Saw `0x1B` (`ESC`), awaiting `'['` to enter CSI mode.
    Esc,
    /// Saw `\x1b[`, awaiting a CSI command byte (`A`, `B`, `C`, `D`, `H`, `F`, `3`).
    Csi,
    /// Saw `\x1b[3`, awaiting `'~'` (`Delete` key).
    CsiDelete,
    /// Accumulating multi-byte UTF-8 continuation bytes.
    Utf8 {
        /// Collected UTF-8 bytes so far.
        bytes: Vec<u8>,
        /// Remaining continuation bytes needed.
        remaining: usize,
    },
}

/// Active per-line editing state for [`RawAnsiTtyEditor::read_repl_line`].
struct AnsiLineState {
    /// Current UTF-8 line buffer.
    buf: String,
    /// Current cursor byte offset in `buf`.
    cursor: usize,
    /// Current index into `history` (`history.len()` represents the live edit line).
    hist_idx: usize,
    /// Active `Ctrl-R` reverse search query string, if in search mode.
    reverse_query: Option<String>,
    /// Multi-byte escape/UTF-8 state machine.
    decode: AnsiDecodeMode,
}

impl<'a> RawAnsiTtyEditor<'a> {
    /// Constructs a new [`RawAnsiTtyEditor`] reading keystroke bytes from `input`.
    ///
    /// # Arguments
    /// * `input` - Raw byte reader.
    ///
    /// # Returns
    /// Initialized [`RawAnsiTtyEditor`].
    pub fn new(input: &'a mut dyn Read) -> Self {
        Self {
            input,
            history: Vec::new(),
        }
    }

    /// Reads one raw byte from `self.input`, returning `Ok(None)` on clean `EOF`.
    ///
    /// # Returns
    /// `Ok(Some(byte))` or `Ok(None)` at `EOF`.
    ///
    /// # Errors
    /// Propagates underlying stream [`RookError::Io`] errors.
    fn next_byte(&mut self) -> RookResult<Option<u8>> {
        let mut buf = [0_u8; 1];
        let n = self.input.read(&mut buf).map_err(RookError::from)?;
        if n == 0 { Ok(None) } else { Ok(Some(buf[0])) }
    }

    /// Appends an ANSI `\r`, prompt, buffer, `\x1b[K`, and cursor-back sequence onto `frame_out`.
    ///
    /// # Arguments
    /// * `frame_out` - Pending ANSI terminal output buffer.
    /// * `prompt` - Active prompt label.
    /// * `buf` - Current UTF-8 line buffer.
    /// * `cursor` - Current cursor byte offset in `buf`.
    fn append_redraw(frame_out: &mut String, prompt: &str, buf: &str, cursor: usize) {
        use core::fmt::Write as _;
        let _ = write!(frame_out, "\r{prompt}{buf}\x1b[K");
        let tail_chars = buf.get(cursor..).map_or(0, |tail| tail.chars().count());
        if tail_chars > 0 {
            let _ = write!(frame_out, "\x1b[{tail_chars}D");
        }
    }

    /// Processes a single incoming byte (or `None` at `EOF`), updating `st` and `frame_out`.
    ///
    /// # Arguments
    /// * `opt_byte` - Next input byte, or `None` on stream `EOF`.
    /// * `prompt` - Active prompt label.
    /// * `session` - Active [`RSession`] for `Tab` completion.
    /// * `st` - Mutable per-line editing state.
    /// * `frame_out` - Pending ANSI output buffer to flush.
    ///
    /// # Returns
    /// `Some(TtyReadOutcome)` when the line read finishes, or `None` to keep reading bytes.
    #[allow(clippy::too_many_lines)]
    fn step_ansi_byte(
        &self,
        opt_byte: Option<u8>,
        prompt: &str,
        session: &RSession,
        st: &mut AnsiLineState,
        frame_out: &mut String,
    ) -> Option<TtyReadOutcome> {
        let Some(b) = opt_byte else {
            return if st.buf.is_empty() {
                Some(TtyReadOutcome::Eof)
            } else {
                frame_out.push('\n');
                Some(TtyReadOutcome::Line(core::mem::take(&mut st.buf)))
            };
        };

        // 1. Complete in-flight multi-byte escape or UTF-8 sequence first
        match &mut st.decode {
            AnsiDecodeMode::Normal => {}
            AnsiDecodeMode::Esc => {
                st.decode = if b == b'[' {
                    AnsiDecodeMode::Csi
                } else {
                    AnsiDecodeMode::Normal
                };
                return None;
            }
            AnsiDecodeMode::Csi => {
                st.decode = AnsiDecodeMode::Normal;
                match b {
                    b'D' => {
                        if let Some((prev_idx, _)) = st
                            .buf
                            .get(..st.cursor)
                            .and_then(|s| s.char_indices().next_back())
                        {
                            st.cursor = prev_idx;
                            Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                        }
                    }
                    b'C' => {
                        if let Some(ch) = st.buf.get(st.cursor..).and_then(|s| s.chars().next()) {
                            st.cursor = st.cursor.saturating_add(ch.len_utf8());
                            Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                        }
                    }
                    b'H' => {
                        st.cursor = 0;
                        Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                    }
                    b'F' => {
                        st.cursor = st.buf.len();
                        Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                    }
                    b'A' => {
                        if st.hist_idx > 0 {
                            st.hist_idx = st.hist_idx.saturating_sub(1);
                            st.buf = self.history.get(st.hist_idx).cloned().unwrap_or_default();
                            st.cursor = st.buf.len();
                            Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                        }
                    }
                    b'B' => {
                        if st.hist_idx < self.history.len() {
                            st.hist_idx = st.hist_idx.saturating_add(1);
                            if let Some(h) = self.history.get(st.hist_idx) {
                                st.buf.clone_from(h);
                            } else {
                                st.buf.clear();
                            }
                            st.cursor = st.buf.len();
                            Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                        }
                    }
                    b'3' => {
                        st.decode = AnsiDecodeMode::CsiDelete;
                    }
                    _ => {}
                }
                return None;
            }
            AnsiDecodeMode::CsiDelete => {
                st.decode = AnsiDecodeMode::Normal;
                if b == b'~'
                    && let Some(ch) = st.buf.get(st.cursor..).and_then(|s| s.chars().next())
                {
                    st.buf
                        .drain(st.cursor..st.cursor.saturating_add(ch.len_utf8()));
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
                return None;
            }
            AnsiDecodeMode::Utf8 { bytes, remaining } => {
                bytes.push(b);
                *remaining = remaining.saturating_sub(1);
                if *remaining == 0 {
                    if let Ok(decoded) = core::str::from_utf8(bytes) {
                        st.buf.insert_str(st.cursor, decoded);
                        st.cursor = st.cursor.saturating_add(decoded.len());
                        Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                    }
                    st.decode = AnsiDecodeMode::Normal;
                }
                return None;
            }
        }

        // 2. Active `Ctrl-R` reverse incremental history search mode
        if let Some(ref mut q) = st.reverse_query {
            match b {
                b'\r' | b'\n' => {
                    frame_out.push('\n');
                    return Some(TtyReadOutcome::Line(core::mem::take(&mut st.buf)));
                }
                0x03 => {
                    frame_out.push_str("^C\n");
                    return Some(TtyReadOutcome::Interrupt);
                }
                0x7F | 0x08 => {
                    let _ = q.pop();
                }
                0x12 => {}
                ch_b if (0x20..0x7F).contains(&ch_b) => {
                    q.push(char::from(ch_b));
                }
                _ => {
                    st.reverse_query = None;
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                    return None;
                }
            }
            if let Some(matched) = self.history.iter().rev().find(|h| h.contains(q.as_str())) {
                st.buf.clone_from(matched);
                st.cursor = st.buf.len();
            }
            let search_prompt = format!("(reverse-i-search)`{q}': ");
            Self::append_redraw(frame_out, &search_prompt, &st.buf, st.cursor);
            return None;
        }

        // 3. Normal keystroke editing
        match b {
            b'\r' | b'\n' => {
                frame_out.push('\n');
                Some(TtyReadOutcome::Line(core::mem::take(&mut st.buf)))
            }
            0x03 => {
                frame_out.push_str("^C\n");
                Some(TtyReadOutcome::Interrupt)
            }
            0x04 => {
                if st.buf.is_empty() {
                    return Some(TtyReadOutcome::Eof);
                }
                if let Some(ch) = st.buf.get(st.cursor..).and_then(|s| s.chars().next()) {
                    st.buf
                        .drain(st.cursor..st.cursor.saturating_add(ch.len_utf8()));
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
                None
            }
            0x01 => {
                st.cursor = 0;
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                None
            }
            0x05 => {
                st.cursor = st.buf.len();
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                None
            }
            0x0B => {
                st.buf.truncate(st.cursor);
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                None
            }
            0x15 => {
                st.buf.clear();
                st.cursor = 0;
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                None
            }
            0x12 => {
                st.reverse_query = Some(String::new());
                Self::append_redraw(frame_out, "(reverse-i-search)`': ", &st.buf, st.cursor);
                None
            }
            0x7F | 0x08 => {
                if let Some((prev_idx, _)) = st
                    .buf
                    .get(..st.cursor)
                    .and_then(|s| s.char_indices().next_back())
                {
                    st.buf.drain(prev_idx..st.cursor);
                    st.cursor = prev_idx;
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
                None
            }
            b'\t' => {
                let cands = complete_r_line(session, &st.buf, st.cursor);
                match cands.as_slice() {
                    [] => {}
                    [only] => {
                        st.buf.insert_str(st.cursor, &only.insert_suffix);
                        st.cursor = st.cursor.saturating_add(only.insert_suffix.len());
                    }
                    many => {
                        let shared = shared_insert_prefix(many);
                        if shared.is_empty() {
                            let names: Vec<&str> =
                                many.iter().map(|c| c.display.as_str()).collect();
                            frame_out.push('\n');
                            frame_out.push_str(&names.join("  "));
                            frame_out.push('\n');
                        } else {
                            st.buf.insert_str(st.cursor, &shared);
                            st.cursor = st.cursor.saturating_add(shared.len());
                        }
                    }
                }
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                None
            }
            0x1B => {
                st.decode = AnsiDecodeMode::Esc;
                None
            }
            ascii_ch if (0x20..0x80).contains(&ascii_ch) => {
                let ch = char::from(ascii_ch);
                st.buf.insert(st.cursor, ch);
                st.cursor = st.cursor.saturating_add(1);
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                None
            }
            lead_utf8 if lead_utf8 >= 0x80 => {
                let extra = if lead_utf8 < 0xE0 {
                    1_usize
                } else if lead_utf8 < 0xF0 {
                    2_usize
                } else {
                    3_usize
                };
                st.decode = AnsiDecodeMode::Utf8 {
                    bytes: vec![lead_utf8],
                    remaining: extra,
                };
                None
            }
            _ => None,
        }
    }
}

impl TtyLinePort for RawAnsiTtyEditor<'_> {
    /// Processes raw ANSI/VT100 keystrokes from `self.input` until `Enter`, `Ctrl-C`, or `EOF`.
    ///
    /// # Arguments
    /// * `prompt` - Active prompt label (`"rook> "` or `"+ "`).
    /// * `session` - Active [`RSession`] queried for `Tab` completion.
    /// * `out` - Terminal output stream receiving ANSI cursor and line redraw sequences.
    ///
    /// # Returns
    /// [`TtyReadOutcome`] (`Line`, `Interrupt`, or `Eof`).
    ///
    /// # Errors
    /// Propagates input/output stream [`RookError::Io`] errors.
    fn read_repl_line(
        &mut self,
        prompt: &str,
        session: &RSession,
        out: &mut dyn Write,
    ) -> RookResult<TtyReadOutcome> {
        let mut st = AnsiLineState {
            buf: String::new(),
            cursor: 0,
            hist_idx: self.history.len(),
            reverse_query: None,
            decode: AnsiDecodeMode::Normal,
        };
        write_and_flush(out, prompt)?;
        let mut frame_out = String::new();
        loop {
            let opt_b = self.next_byte()?;
            let outcome = self.step_ansi_byte(opt_b, prompt, session, &mut st, &mut frame_out);
            if !frame_out.is_empty() {
                write_and_flush(out, &frame_out)?;
                frame_out.clear();
            }
            if let Some(done) = outcome {
                return Ok(done);
            }
        }
    }

    /// Appends a non-empty command string to `self.history`.
    ///
    /// # Arguments
    /// * `entry` - Trimmed R expression string.
    fn record_history(&mut self, entry: &str) {
        if !entry.is_empty() {
            self.history.push(entry.to_owned());
        }
    }

    /// Replaces `self.history` with `entries`.
    ///
    /// # Arguments
    /// * `entries` - Ordered history entries.
    fn set_history_entries(&mut self, entries: Vec<String>) {
        self.history = entries;
    }

    /// Returns the recorded history entries slice.
    ///
    /// # Returns
    /// Ordered history entries.
    fn history_entries(&self) -> &[String] {
        &self.history
    }
}

// =============================================================================
// 4. `.Renviron`, `.Rprofile`, `.First()`, `.Last()`, & Multi-Line REPL Driver
// =============================================================================

/// Parses R `.Renviron` `KEY=VALUE` lines, ignoring blank lines and `#` comments and unquoting values.
///
/// # Arguments
/// * `content` - UTF-8 `.Renviron` file contents.
///
/// # Returns
/// Ordered `(key, value)` environment variable pairs.
#[must_use]
pub fn parse_renviron_text(content: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(eq_idx) = trimmed.find('=') else {
            continue;
        };
        let key = trimmed.get(..eq_idx).unwrap_or("").trim();
        if key.is_empty() {
            continue;
        }
        let mut val = trimmed.get(eq_idx.saturating_add(1)..).unwrap_or("").trim();
        let is_double_quoted = val.len() >= 2 && val.starts_with('"') && val.ends_with('"');
        let is_single_quoted = val.len() >= 2 && val.starts_with('\'') && val.ends_with('\'');
        if is_double_quoted || is_single_quoted {
            val = val.get(1..val.len().saturating_sub(1)).unwrap_or(val);
        }
        pairs.push((key.to_owned(), val.to_owned()));
    }
    pairs
}

/// Evaluates `func_name()` when `func_name` is bound to an eager `Closure` or `Builtin` in `.GlobalEnv`.
///
/// # Arguments
/// * `func_name` - Lifecycle hook symbol (`".First"` or `".Last"`).
/// * `session` - Active [`RSession`].
/// * `smap` - Session [`SourceMap`] for diagnostic rendering.
/// * `out_writer` - Output stream receiving printed results or diagnostics.
///
/// # Returns
/// `Ok(())` once any output has been written.
///
/// # Errors
/// Propagates output stream [`RookError::Io`] errors.
fn invoke_global_hook_if_callable(
    func_name: &str,
    session: &mut RSession,
    smap: &mut SourceMap,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let is_callable = peek_eager_binding(&session.vm, func_name)
        .is_some_and(|v| matches!(v, RVal::Closure(_) | RVal::Builtin(_)));
    if !is_callable {
        return Ok(());
    }
    let call_src = format!("{func_name}()\n");
    let res = smap
        .add_virtual_file(format!("<hook:{func_name}>"), call_src.clone())
        .and_then(|fid| session.eval_source(fid, &call_src));
    match res {
        Ok(_) => {
            let stdout = session.take_stdout();
            out_writer
                .write_all(stdout.as_bytes())
                .map_err(RookError::from)
        }
        Err(err) => {
            let diag = render_diagnostic(&err, smap);
            out_writer
                .write_all(diag.as_bytes())
                .map_err(RookError::from)
        }
    }
}

/// Evaluates a complete REPL snippet (compiling JIT kernels first), updates `.Last.value`, and
/// writes captured stdout or rendered diagnostics to `out_writer`.
///
/// # Arguments
/// * `vname` - Virtual file name (`"<repl:N>"`).
/// * `snippet` - Complete R source snippet.
/// * `smap` - Session [`SourceMap`].
/// * `jit` - Session [`JitEngine`].
/// * `heap` - Session [`RtHeap`].
/// * `session` - Active [`RSession`].
/// * `out_writer` - Output stream.
///
/// # Returns
/// `Ok(())` on stream write completion.
///
/// # Errors
/// Propagates output stream [`RookError::Io`] or source map capacity errors.
fn eval_and_write_repl_snippet(
    vname: String,
    snippet: &str,
    smap: &mut SourceMap,
    jit: &mut JitEngine,
    heap: &mut RtHeap,
    session: &mut RSession,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let eval_res = smap
        .add_virtual_file(vname, snippet.to_owned())
        .and_then(|file_id| {
            jit_prepare_r_module(file_id, snippet, jit, heap, session)
                .and_then(|()| session.eval_source(file_id, snippet))
        });
    match eval_res {
        Ok(out) => {
            session.set_last_value(out.value);
            let stdout = session.take_stdout();
            out_writer
                .write_all(stdout.as_bytes())
                .map_err(RookError::from)
        }
        Err(err) => {
            let diag = render_diagnostic(&err, smap);
            out_writer
                .write_all(diag.as_bytes())
                .map_err(RookError::from)
        }
    }
}

/// Runs an interactive multi-line R 4.6 REPL session with an explicit [`ReplInitOptions`] over `repl_in`.
///
/// # Arguments
/// * `opt_level` - JIT optimization tier (`-O0`..`-O3`).
/// * `init_opts` - Startup/shutdown flags (`--vanilla`, `--no-init-file`, `--no-environ`).
/// * `repl_in` - Line-buffered input stream.
/// * `out_writer` - Output stream receiving prompts, printed R values, and rendered diagnostics.
///
/// # Returns
/// `Ok(())` on clean EOF or `q()` / `quit()` / `:q` exit.
///
/// # Errors
/// Propagates stream read/write [`RookError::Io`] errors.
pub fn run_repl_with_options(
    opt_level: OptLevel,
    init_opts: ReplInitOptions,
    repl_in: &mut dyn BufRead,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let mut session = RSession::default();
    let mut tty = BufReadTtyAdapter::new(repl_in);
    run_repl_with_port(opt_level, init_opts, &mut session, &mut tty, out_writer)
}

/// Runs an interactive multi-line R 4.6 REPL session over a hexagonal [`TtyLinePort`] and [`RSession`].
///
/// # Arguments
/// * `opt_level` - JIT optimization tier (`-O0`..`-O3`).
/// * `init_opts` - Startup/shutdown flags (`--vanilla`, `--no-init-file`, `--no-environ`).
/// * `session` - Mutable [`RSession`] (allowing virtualized `VfsPort` injection in tests).
/// * `tty` - Hexagonal [`TtyLinePort`] implementation.
/// * `out_writer` - Output stream receiving prompts, printed R values, and rendered diagnostics.
///
/// # Returns
/// `Ok(())` on clean EOF or `q()` / `quit()` / `:q` exit.
///
/// # Errors
/// Propagates stream read/write [`RookError::Io`] errors.
#[allow(clippy::too_many_lines)]
pub fn run_repl_with_port(
    opt_level: OptLevel,
    init_opts: ReplInitOptions,
    session: &mut RSession,
    tty: &mut dyn TtyLinePort,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let ctx = CodegenContext::host(opt_level);
    let mut jit = JitEngine::new(ctx);
    let mut heap = RtHeap::default();
    let mut smap = SourceMap::new();
    let home = session.vm.io_host.vfs.home_dir();

    // 1. `.Renviron` environment variable loading (`HOME/.Renviron` then `./.Renviron`)
    if !init_opts.no_environ {
        let candidates = [format!("{home}/.Renviron"), ".Renviron".to_owned()];
        for path in candidates {
            if let Ok(bytes) = session.vm.io_host.vfs.read_file(&path) {
                let text = String::from_utf8_lossy(&bytes);
                for (k, v) in parse_renviron_text(&text) {
                    session.vm.io_host.env.set_env(&k, &v);
                }
            }
        }
    }

    // 2. Persistent `.rook_history` restoration
    if !init_opts.no_history
        && let Ok(bytes) = session.vm.io_host.vfs.read_file(DEFAULT_HISTORY_FILE)
    {
        let entries: Vec<String> = String::from_utf8_lossy(&bytes)
            .lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect();
        session.vm.command_history.clone_from(&entries);
        tty.set_history_entries(entries);
    }

    // 3. `.Rprofile` initialization script (`./.Rprofile` else `HOME/.Rprofile`)
    if !init_opts.no_init_file {
        let profile_candidates = [".Rprofile".to_owned(), format!("{home}/.Rprofile")];
        for path in profile_candidates {
            if let Ok(bytes) = session.vm.io_host.vfs.read_file(&path) {
                let src = String::from_utf8_lossy(&bytes).into_owned();
                eval_and_write_repl_snippet(
                    path, &src, &mut smap, &mut jit, &mut heap, session, out_writer,
                )?;
                break;
            }
        }
    }

    // 4. `.First()` hook
    invoke_global_hook_if_callable(".First", session, &mut smap, out_writer)?;

    // 5. Multi-line parser-aware interactive read-eval-print loop
    let mut pending_buf = String::new();
    let mut stmt_no: u64 = 0;

    loop {
        let prompt = if pending_buf.is_empty() {
            "rook> "
        } else {
            "+ "
        };
        match tty.read_repl_line(prompt, session, out_writer)? {
            TtyReadOutcome::Interrupt => {
                pending_buf.clear();
            }
            TtyReadOutcome::Eof => {
                writeln!(out_writer).map_err(RookError::from)?;
                if !pending_buf.trim().is_empty() {
                    stmt_no = stmt_no.saturating_add(1);
                    let unfinished = core::mem::take(&mut pending_buf);
                    eval_and_write_repl_snippet(
                        format!("<repl:{stmt_no}>"),
                        &unfinished,
                        &mut smap,
                        &mut jit,
                        &mut heap,
                        session,
                        out_writer,
                    )?;
                }
                break;
            }
            TtyReadOutcome::Line(line) => {
                if pending_buf.is_empty() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if matches!(trimmed, "q()" | "quit()" | ":q") {
                        break;
                    }
                }
                pending_buf.push_str(&line);
                pending_buf.push('\n');

                match check_repl_completeness(FileId::MIN, &pending_buf) {
                    ReplCompleteness::Empty => {
                        pending_buf.clear();
                    }
                    ReplCompleteness::Incomplete => {}
                    ReplCompleteness::Complete | ReplCompleteness::DefiniteError(_) => {
                        let snippet = core::mem::take(&mut pending_buf);
                        let hist_entry = snippet.trim().to_owned();
                        tty.record_history(&hist_entry);
                        session.vm.command_history.push(hist_entry);
                        stmt_no = stmt_no.saturating_add(1);
                        eval_and_write_repl_snippet(
                            format!("<repl:{stmt_no}>"),
                            &snippet,
                            &mut smap,
                            &mut jit,
                            &mut heap,
                            session,
                            out_writer,
                        )?;
                    }
                }
            }
        }
    }

    // 6. `.Last()` hook, `.rook_history` persistence, & deterministic finalizer shutdown
    invoke_global_hook_if_callable(".Last", session, &mut smap, out_writer)?;
    if !init_opts.no_history && !session.vm.command_history.is_empty() {
        let mut body = session.vm.command_history.join("\n");
        body.push('\n');
        let _ = session
            .vm
            .io_host
            .vfs
            .write_file(DEFAULT_HISTORY_FILE, body.as_bytes(), false);
    }
    session.shutdown();
    Ok(())
}
