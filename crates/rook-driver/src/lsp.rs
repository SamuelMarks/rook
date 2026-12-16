// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Language Server Protocol (`rook lsp`) `JSON-RPC` 2.0 server (`rook-driver::lsp`).
//!
//! Exposes `rook`'s error-recovering parser (`rook_parser::parse_source_recovering`), lexical
//! [`rook_sema::ScopeGraph`], 5-axis [`rook_sema::RTypeLattice`], `--strict-r46` static analyzer, canonical
//! [`rook_unparser::unparse_canonical`] formatter, hover inspection, go-to-definition, signature
//! help, and context-sensitive completion over `Content-Length`-framed `JSON-RPC` 2.0 `stdio`.

use crate::repl::{CompletionKind, complete_r_line, known_builtin_formals};
use core::fmt::Write as _;
use rook_ast::{ExprKind, ParamName};
use rook_core::{BindingId, ExprId, FileId, ScopeId, Span};
use rook_error::{RookError, RookResult};
use rook_eval::{RSession, StdPackageKind};
use rook_parser::{parse_source, parse_source_recovering};
use rook_sema::{
    BindingCategory, BindingOrigin, EffectSummary, RTypeLattice, ScopeKind, SemaModule,
    SymbolResolution, check_r46_best_practices, resolve_ast_with_imports,
};
use rook_source::SymbolInterner;
use rook_unparser::unparse_canonical;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};

/// Zero-based `UTF-16` `(line, character)` coordinate defined by the `LSP` 3.17 specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspPosition {
    /// Zero-based line index.
    pub line: u32,
    /// Zero-based `UTF-16` code-unit column offset within `line`.
    pub character: u32,
}

impl LspPosition {
    /// Origin coordinate `(0, 0)`.
    pub const ZERO: Self = Self {
        line: 0,
        character: 0,
    };

    /// Serializes this position as an `LSP` `Position` `JSON` object.
    ///
    /// # Returns
    /// `{"line": ..., "character": ...}` [`Value`].
    #[must_use]
    pub fn to_json(self) -> Value {
        json!({
            "line": self.line,
            "character": self.character,
        })
    }
}

/// Half-open `[start, end)` `LSP` document range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspRange {
    /// Inclusive start coordinate.
    pub start: LspPosition,
    /// Exclusive end coordinate.
    pub end: LspPosition,
}

impl LspRange {
    /// Degenerate empty range at `(0, 0)..(0, 0)`.
    pub const ZERO: Self = Self {
        start: LspPosition::ZERO,
        end: LspPosition::ZERO,
    };

    /// Serializes this range as an `LSP` `Range` `JSON` object.
    ///
    /// # Returns
    /// `{"start": ..., "end": ...}` [`Value`].
    #[must_use]
    pub fn to_json(self) -> Value {
        json!({
            "start": self.start.to_json(),
            "end": self.end.to_json(),
        })
    }
}

/// Cached incremental parse, `ScopeGraph`, 5-axis `RTypeLattice`, and diagnostic state for an open buffer.
#[derive(Debug)]
struct AnalyzedDocument {
    /// Full current `UTF-8` source text of the open document.
    text: String,
    /// Precomputed 0-based byte offsets of every line start in `text`.
    line_starts: Vec<usize>,
    /// Populated [`SymbolInterner`] matching `sema`.
    interner: SymbolInterner,
    /// Resolved semantic module (`None` only when tokenization or semantic lowering failed outright).
    sema: Option<SemaModule>,
    /// Pre-serialized `LSP` `Diagnostic` `JSON` objects ready for `textDocument/publishDiagnostics`.
    diagnostics: Vec<Value>,
}

/// Stateful `rook lsp` language server instance managing open documents and session completions.
pub struct LspServer {
    /// When `true`, R 4.6 best-practice lints (`E1003`) are reported at `Error` (`1`) severity instead of `Warning` (`2`).
    strict_r46: bool,
    /// Tracks whether `"shutdown"` has been requested by the client.
    shutdown_requested: bool,
    /// Open workspace documents keyed by document `URI`.
    documents: BTreeMap<String, AnalyzedDocument>,
    /// Embedded [`RSession`] supplying standard-package and builtin symbol metadata for completion.
    completion_session: RSession,
}

/// Computes 0-based byte offsets where each line starts in `text`.
///
/// # Arguments
/// * `text` - `UTF-8` document buffer.
///
/// # Returns
/// Sorted line-start offsets beginning with `0`.
#[must_use]
pub fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0_usize];
    for (idx, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(idx.saturating_add(1));
        }
    }
    starts
}

/// Converts a `UTF-8` byte offset inside `text` into a 0-based `UTF-16` [`LspPosition`].
///
/// # Arguments
/// * `text` - Full `UTF-8` document text.
/// * `line_starts` - Precomputed line-start table from [`compute_line_starts`].
/// * `byte_offset` - Target byte offset (`clamped` to `text.len()`).
///
/// # Returns
/// Corresponding [`LspPosition`].
#[must_use]
pub fn byte_offset_to_lsp_pos(
    text: &str,
    line_starts: &[usize],
    byte_offset: usize,
) -> LspPosition {
    let clamped = byte_offset.min(text.len());
    let line_idx = line_starts
        .partition_point(|&start| start <= clamped)
        .saturating_sub(1);
    let line_start = line_starts.get(line_idx).copied().unwrap_or(0);
    let prefix = text.get(line_start..clamped).unwrap_or("");
    let utf16_col: usize = prefix.chars().map(char::len_utf16).sum();
    LspPosition {
        line: u32::try_from(line_idx).unwrap_or(u32::MAX),
        character: u32::try_from(utf16_col).unwrap_or(u32::MAX),
    }
}

/// Converts a 0-based `UTF-16` [`LspPosition`] into a clamped `UTF-8` byte offset inside `text`.
///
/// # Arguments
/// * `text` - Full `UTF-8` document text.
/// * `line_starts` - Precomputed line-start table from [`compute_line_starts`].
/// * `pos` - Requested 0-based `LSP` cursor coordinate.
///
/// # Returns
/// Valid `UTF-8` character-boundary byte offset within `0..=text.len()`.
#[must_use]
pub fn lsp_pos_to_byte_offset(text: &str, line_starts: &[usize], pos: LspPosition) -> usize {
    let line_idx = usize::try_from(pos.line).unwrap_or(usize::MAX);
    let Some(&line_start) = line_starts.get(line_idx) else {
        return text.len();
    };
    let next_start = line_starts.get(line_idx.saturating_add(1)).copied();
    let raw_end = next_start.map_or(text.len(), |n| n.saturating_sub(1));
    let line_slice = text
        .get(line_start..raw_end)
        .unwrap_or("")
        .trim_end_matches('\r');
    let target_utf16 = usize::try_from(pos.character).unwrap_or(usize::MAX);
    let mut acc_utf16: usize = 0;
    for (rel_byte, ch) in line_slice.char_indices() {
        if acc_utf16 >= target_utf16 {
            return line_start.saturating_add(rel_byte);
        }
        acc_utf16 = acc_utf16.saturating_add(ch.len_utf16());
    }
    line_start.saturating_add(line_slice.len())
}

/// Converts a [`Span`] inside `text` to an [`LspRange`].
///
/// # Arguments
/// * `text` - Full `UTF-8` document text.
/// * `line_starts` - Precomputed line-start table.
/// * `span` - Half-open byte span.
///
/// # Returns
/// Corresponding [`LspRange`].
#[must_use]
pub fn span_to_lsp_range(text: &str, line_starts: &[usize], span: Span) -> LspRange {
    LspRange {
        start: byte_offset_to_lsp_pos(text, line_starts, span.start().as_usize()),
        end: byte_offset_to_lsp_pos(text, line_starts, span.end().as_usize()),
    }
}

/// Converts a [`RookError`] into an `LSP` `Diagnostic` `JSON` object.
///
/// # Arguments
/// * `err` - Structured compiler diagnostic.
/// * `text` - Document `UTF-8` source text.
/// * `line_starts` - Precomputed line-start table.
/// * `severity` - `LSP` `DiagnosticSeverity` (`1` = Error, `2` = Warning).
///
/// # Returns
/// Serialized `LSP` `Diagnostic` [`Value`].
#[must_use]
pub fn rook_error_to_lsp_diagnostic(
    err: &RookError,
    text: &str,
    line_starts: &[usize],
    severity: u32,
) -> Value {
    let primary_span = err
        .labels()
        .into_iter()
        .find(|lbl| lbl.is_primary)
        .map(|lbl| lbl.span);
    let range = primary_span.map_or(LspRange::ZERO, |sp| {
        span_to_lsp_range(text, line_starts, sp)
    });
    json!({
        "range": range.to_json(),
        "severity": severity,
        "code": err.code().as_str(),
        "source": "rook",
        "message": err.to_string(),
    })
}

/// Collects standard R 4.6 package export lists passed to [`resolve_ast_with_imports`].
///
/// # Returns
/// Vector of `(package_name, exported_symbols)` pairs for `stats`, `utils`, `graphics`,
/// `grDevices`, `methods`, `datasets`, `tools`, and `parallel`.
#[must_use]
fn default_std_package_imports() -> Vec<(&'static str, Vec<&'static str>)> {
    StdPackageKind::ALL
        .iter()
        .filter(|&&pkg| pkg != StdPackageKind::Base)
        .map(|&pkg| {
            let mut exports = Vec::new();
            exports.extend_from_slice(pkg.intrinsic_exports());
            exports.extend_from_slice(pkg.bundled_extra_exports());
            (pkg.as_str(), exports)
        })
        .collect()
}

/// Parses and semantically analyzes `text` into an [`AnalyzedDocument`].
///
/// # Arguments
/// * `text` - Full `UTF-8` R source text.
/// * `strict_r46` - Whether R 4.6 anti-patterns (`E1003`) are elevated to `Error` (`1`) severity.
///
/// # Returns
/// Populated [`AnalyzedDocument`].
#[must_use]
fn analyze_document_text(text: &str, strict_r46: bool) -> AnalyzedDocument {
    let line_starts = compute_line_starts(text);
    let mut interner = SymbolInterner::new();
    let mut diagnostics = Vec::new();

    let sema = match parse_source_recovering(FileId::MIN, text, &mut interner) {
        Err(lex_err) => {
            diagnostics.push(rook_error_to_lsp_diagnostic(
                &lex_err,
                text,
                &line_starts,
                1,
            ));
            None
        }
        Ok(outcome) => {
            for err in &outcome.errors {
                diagnostics.push(rook_error_to_lsp_diagnostic(err, text, &line_starts, 1));
            }
            let owned_imports = default_std_package_imports();
            let import_refs: Vec<(&str, &[&str])> = owned_imports
                .iter()
                .map(|(pkg, syms)| (*pkg, syms.as_slice()))
                .collect();
            resolve_ast_with_imports(outcome.module, &mut interner, &import_refs)
                .ok()
                .inspect(|sema_mod| {
                    let lint_severity = if strict_r46 { 1_u32 } else { 2_u32 };
                    for lint in check_r46_best_practices(sema_mod, &interner) {
                        let rook_err = lint.into_rook_error();
                        diagnostics.push(rook_error_to_lsp_diagnostic(
                            &rook_err,
                            text,
                            &line_starts,
                            lint_severity,
                        ));
                    }
                })
        }
    };

    AnalyzedDocument {
        text: text.to_owned(),
        line_starts,
        interner,
        sema,
        diagnostics,
    }
}

/// Locates the innermost (smallest-span) `([ExprId], [Span])` in `sema` covering `byte_offset`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `byte_offset` - `UTF-8` cursor byte offset.
///
/// # Returns
/// Tightest `(ExprId, Span)` containing `byte_offset`, or `None` if outside all AST expressions.
#[must_use]
fn find_tightest_expr_at(sema: &SemaModule, byte_offset: usize) -> Option<(ExprId, Span)> {
    let mut best: Option<(ExprId, Span, usize)> = None;
    for (idx, node) in sema.ast.arena.expr_slice().iter().enumerate() {
        let start = node.span.start().as_usize();
        let end = node.span.end().as_usize();
        if byte_offset >= start && byte_offset < end {
            let span_len = end.saturating_sub(start);
            let eid = ExprId::from_zero_index(idx).unwrap_or(ExprId::MIN);
            let replace = match best {
                None => true,
                Some((_, _, best_len)) => span_len <= best_len,
            };
            if replace {
                best = Some((eid, node.span, span_len));
            }
        }
    }
    best.map(|(eid, span, _)| (eid, span))
}

/// Resolves the [`BindingId`] referenced or defined by `target_eid` in `sema`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `target_eid` - Hovered or queried [`ExprId`].
///
/// # Returns
/// `Some(BindingId)` when `target_eid` is a resolved symbol read, call callee, or assignment target.
#[must_use]
fn resolve_expr_binding(sema: &SemaModule, target_eid: ExprId) -> Option<BindingId> {
    if let Some(bid) = sema
        .symbol_resolutions
        .get(&target_eid)
        .and_then(SymbolResolution::primary_binding)
    {
        return Some(bid);
    }
    for (idx, enode) in sema.ast.arena.expr_slice().iter().enumerate() {
        let assign_eid = ExprId::from_zero_index(idx).unwrap_or(ExprId::MIN);
        if let ExprKind::Assign { op, lhs, rhs } = enode.kind {
            let target_slot = if op.is_rightward() { rhs } else { lhs };
            if assign_eid == target_eid || target_slot == target_eid {
                return sema.assign_bindings.get(&assign_eid).copied();
            }
        }
    }
    None
}

/// Formats a human-readable provenance label for `origin`.
///
/// # Arguments
/// * `origin` - [`BindingOrigin`] from [`rook_sema::BindingNode`].
/// * `interner` - [`SymbolInterner`] resolving imported package symbols.
///
/// # Returns
/// Descriptive binding provenance string.
#[must_use]
fn describe_binding_origin(origin: BindingOrigin, interner: &SymbolInterner) -> String {
    match origin {
        BindingOrigin::BaseBuiltin => "base builtin".to_owned(),
        BindingOrigin::ImportedSymbol { package } => {
            let pkg_name = interner.resolve(package).unwrap_or("pkg");
            format!("imported from package:{pkg_name}")
        }
        BindingOrigin::GlobalVar => ".GlobalEnv variable".to_owned(),
        BindingOrigin::Parameter(_) => "formal parameter".to_owned(),
        BindingOrigin::LocalVar => "local variable".to_owned(),
        BindingOrigin::LoopVar => "for-loop induction variable".to_owned(),
    }
}

/// Formats a concise callability label for `category`.
///
/// # Arguments
/// * `category` - [`BindingCategory`] from [`rook_sema::BindingNode`].
///
/// # Returns
/// Static category description slice.
#[must_use]
const fn describe_binding_category(category: BindingCategory) -> &'static str {
    match category {
        BindingCategory::CallableKnown => "callable",
        BindingCategory::NonCallableKnown => "data",
        BindingCategory::UnknownDynamic => "dynamic",
    }
}

/// Finds the source definition [`Span`] of `bid` within `sema` for `textDocument/definition`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `bid` - Target [`BindingId`].
///
/// # Returns
/// `Some(Span)` for user-defined parameters, loop variables, and local/global assignments; `None`
/// for built-in `base` or imported package bindings without in-file source locations.
#[must_use]
fn find_binding_definition_span(sema: &SemaModule, bid: BindingId) -> Option<Span> {
    sema.scopes
        .bindings()
        .get(bid.zero_index())
        .and_then(|bnode| match bnode.origin {
            BindingOrigin::Parameter(pid) => sema.ast.arena.param(pid).ok().map(|p| p.span),
            BindingOrigin::LoopVar => sema.scopes.scopes().iter().find_map(|snode| {
                if let ScopeKind::ForLoop {
                    expr,
                    loop_var: Some(lbid),
                    ..
                } = snode.kind
                    && lbid == bid
                {
                    sema.ast.arena.expr(expr).ok().map(|e| e.span)
                } else {
                    None
                }
            }),
            BindingOrigin::GlobalVar | BindingOrigin::LocalVar => sema
                .ast
                .arena
                .expr_slice()
                .iter()
                .enumerate()
                .find_map(|(idx, enode)| {
                    let assign_eid = ExprId::from_zero_index(idx).unwrap_or(ExprId::MIN);
                    if let ExprKind::Assign { op, lhs, rhs } = enode.kind
                        && sema.assign_bindings.get(&assign_eid) == Some(&bid)
                    {
                        let target_slot = if op.is_rightward() { rhs } else { lhs };
                        sema.ast.arena.expr(target_slot).ok().map(|t| t.span)
                    } else {
                        None
                    }
                }),
            BindingOrigin::BaseBuiltin | BindingOrigin::ImportedSymbol { .. } => None,
        })
}

/// Formats formal parameter labels for a user-defined function `ScopeId` in `sema`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - Document [`SymbolInterner`].
/// * `fn_scope` - Function [`ScopeId`] from `known_lambda_scope`.
///
/// # Returns
/// Ordered list of parameter names (`"x"`, `"..."`, `"..1"`).
#[must_use]
fn lambda_scope_param_names(
    sema: &SemaModule,
    interner: &SymbolInterner,
    fn_scope: ScopeId,
) -> Vec<String> {
    sema.function_params
        .get(&fn_scope)
        .into_iter()
        .flatten()
        .filter_map(|&pid| sema.ast.arena.param(pid).ok())
        .map(|pnode| match pnode.name {
            ParamName::Named { sym, .. } => interner.resolve(sym).unwrap_or("arg").to_owned(),
            ParamName::Ellipsis => "...".to_owned(),
            ParamName::DotDotN(idx) => format!("..{idx}"),
        })
        .collect()
}

/// Scans backwards from `cursor_byte` in `text` to locate an enclosing open function call
/// `callee(arg0, arg1, |)` and active 0-based argument index for `textDocument/signatureHelp`.
///
/// # Arguments
/// * `text` - Document `UTF-8` full text.
/// * `cursor_byte` - Clamped `UTF-8` byte position of the cursor.
///
/// # Returns
/// `Some((callee_name, active_param_index))` when inside an unclosed call parenthesis.
#[must_use]
fn scan_active_call_signature(text: &str, cursor_byte: usize) -> Option<(String, u32)> {
    let prefix = text.get(..cursor_byte).unwrap_or(text);
    let mut nested_depth: u32 = 0;
    let mut commas_at_top: u32 = 0;
    let mut active_quote: Option<char> = None;

    for (idx, ch) in prefix.char_indices().rev() {
        if let Some(q) = active_quote {
            if ch == q {
                active_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => active_quote = Some(ch),
            ')' | ']' | '}' => nested_depth = nested_depth.saturating_add(1),
            '[' | '{' => {
                if nested_depth == 0 {
                    return None;
                }
                nested_depth = nested_depth.saturating_sub(1);
            }
            ',' if nested_depth == 0 => {
                commas_at_top = commas_at_top.saturating_add(1);
            }
            '(' => {
                if nested_depth > 0 {
                    nested_depth = nested_depth.saturating_sub(1);
                    continue;
                }
                let head = prefix.get(..idx).unwrap_or("").trim_end();
                let start = head
                    .char_indices()
                    .rev()
                    .take_while(|&(_, c)| c.is_ascii_alphanumeric() || c == '.' || c == '_')
                    .last()
                    .map(|(i, _)| i)?;
                return head
                    .get(start..)
                    .map(|callee| (callee.to_owned(), commas_at_top));
            }
            _ => {}
        }
    }
    None
}

/// Maps [`CompletionKind`] to its `LSP` `CompletionItemKind` integer code.
///
/// # Arguments
/// * `kind` - `rook` REPL [`CompletionKind`].
///
/// # Returns
/// `LSP` `CompletionItemKind` numeric constant.
#[must_use]
const fn completion_kind_to_lsp(kind: CompletionKind) -> u32 {
    match kind {
        CompletionKind::FilePath => 17,
        CompletionKind::NamespaceExport | CompletionKind::NamespaceInternal => 3,
        CompletionKind::DollarMember | CompletionKind::AtSlot => 5,
        CompletionKind::ArgumentTag => 10,
        CompletionKind::SymbolOrKeyword => 6,
    }
}

/// Extracts `(uri, LspPosition)` from an `LSP` `TextDocumentPositionParams` `JSON` object.
///
/// # Arguments
/// * `params` - Request `"params"` [`Value`].
///
/// # Returns
/// `Some((uri_str, LspPosition))` when `textDocument.uri` and `position.{line,character}` are valid.
#[must_use]
fn extract_doc_position(params: &Value) -> Option<(&str, LspPosition)> {
    let uri = params
        .get("textDocument")
        .and_then(|td| td.get("uri"))
        .and_then(Value::as_str)?;
    let pos_obj = params.get("position");
    let line_u64 = pos_obj
        .and_then(|p| p.get("line"))
        .and_then(Value::as_u64)?;
    let char_u64 = pos_obj
        .and_then(|p| p.get("character"))
        .and_then(Value::as_u64)?;
    Some((
        uri,
        LspPosition {
            line: u32::try_from(line_u64).unwrap_or(u32::MAX),
            character: u32::try_from(char_u64).unwrap_or(u32::MAX),
        },
    ))
}

impl LspServer {
    /// Creates a new `rook lsp` server instance.
    ///
    /// # Arguments
    /// * `strict_r46` - Initial `--strict-r46` diagnostic severity mode.
    ///
    /// # Returns
    /// Fresh [`LspServer`].
    #[must_use]
    pub fn new(strict_r46: bool) -> Self {
        Self {
            strict_r46,
            shutdown_requested: false,
            documents: BTreeMap::new(),
            completion_session: RSession::with_in_memory_io(Vec::new()),
        }
    }

    /// Evaluates `setup_r` inside the internal completion [`RSession`] (enabling live `$`, `@`, and
    /// `VfsPort` completion tests alongside static `ScopeGraph` completion).
    ///
    /// # Arguments
    /// * `setup_r` - R initialization snippet.
    ///
    /// # Returns
    /// `Ok(())` when evaluation succeeds.
    ///
    /// # Errors
    /// Propagates [`RookError`] if `setup_r` fails evaluation.
    pub fn seed_completion_session(&mut self, setup_r: &str) -> RookResult<()> {
        let _ = self.completion_session.eval_source(FileId::MIN, setup_r)?;
        Ok(())
    }

    /// Returns whether `"shutdown"` has been requested on this server.
    ///
    /// # Returns
    /// `true` after a `"shutdown"` request has been processed.
    #[must_use]
    pub const fn is_shutdown_requested(&self) -> bool {
        self.shutdown_requested
    }

    /// Processes a single incoming `JSON-RPC` 2.0 request or notification and appends any
    /// outbound response/notification frames to `out_frames`.
    ///
    /// # Arguments
    /// * `msg` - Parsed incoming `JSON-RPC` 2.0 message object.
    /// * `out_frames` - Destination vector receiving outbound `JSON-RPC` payloads.
    ///
    /// # Returns
    /// `true` to keep running the server loop, or `false` when `"exit"` was received.
    #[allow(clippy::too_many_lines)]
    pub fn handle_message(&mut self, msg: &Value, out_frames: &mut Vec<Value>) -> bool {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id");
        let req_id = id.cloned().unwrap_or(Value::Null);
        let params = msg.get("params").unwrap_or(&Value::Null);

        match method {
            "exit" => return false,
            "initialize" => {
                if let Some(strict_opt) = params
                    .get("initializationOptions")
                    .and_then(|opts| opts.get("strictR46"))
                    .and_then(Value::as_bool)
                {
                    self.strict_r46 = strict_opt;
                }
                out_frames.push(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "capabilities": {
                            "textDocumentSync": 1,
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "documentFormattingProvider": true,
                            "completionProvider": {
                                "triggerCharacters": [".", "$", "@", ":"]
                            },
                            "signatureHelpProvider": {
                                "triggerCharacters": ["(", ","]
                            }
                        },
                        "serverInfo": {
                            "name": "rook-lsp",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                }));
            }
            "initialized" | "$/cancelRequest" | "$/setTrace" => {}
            "shutdown" => {
                self.shutdown_requested = true;
                out_frames.push(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": Value::Null
                }));
            }
            "textDocument/didOpen" => {
                if let Some((uri, text)) = params.get("textDocument").and_then(|td| {
                    Some((
                        td.get("uri").and_then(Value::as_str)?,
                        td.get("text").and_then(Value::as_str)?,
                    ))
                }) {
                    self.update_document(uri, text, out_frames);
                }
            }
            "textDocument/didChange" => {
                if let Some((uri, new_text)) = params
                    .get("textDocument")
                    .and_then(|td| td.get("uri"))
                    .and_then(Value::as_str)
                    .zip(
                        params
                            .get("contentChanges")
                            .and_then(Value::as_array)
                            .and_then(|arr| arr.last())
                            .and_then(|chg| chg.get("text"))
                            .and_then(Value::as_str),
                    )
                {
                    self.update_document(uri, new_text, out_frames);
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .get("textDocument")
                    .and_then(|td| td.get("uri"))
                    .and_then(Value::as_str)
                {
                    let _ = self.documents.remove(uri);
                    out_frames.push(json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": {
                            "uri": uri,
                            "diagnostics": []
                        }
                    }));
                }
            }
            "textDocument/formatting" => {
                let result = self.compute_formatting(params);
                out_frames.push(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result
                }));
            }
            "textDocument/hover" => {
                let result = self.compute_hover(params);
                out_frames.push(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result
                }));
            }
            "textDocument/definition" => {
                let result = self.compute_definition(params);
                out_frames.push(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result
                }));
            }
            "textDocument/completion" => {
                let result = self.compute_completion(params);
                out_frames.push(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result
                }));
            }
            "textDocument/signatureHelp" => {
                let result = self.compute_signature_help(params);
                out_frames.push(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result
                }));
            }
            _ => {
                if let Some(err_id) = id {
                    out_frames.push(json!({
                        "jsonrpc": "2.0",
                        "id": err_id,
                        "error": {
                            "code": -32601,
                            "message": format!("Method not found: '{method}'")
                        }
                    }));
                }
            }
        }
        true
    }

    /// Analyzes `text`, updates `self.documents[uri]`, and emits `textDocument/publishDiagnostics`.
    ///
    /// # Arguments
    /// * `uri` - Document `URI`.
    /// * `text` - Updated full `UTF-8` buffer.
    /// * `out_frames` - Outbound `JSON-RPC` notification queue.
    fn update_document(&mut self, uri: &str, text: &str, out_frames: &mut Vec<Value>) {
        let doc = analyze_document_text(text, self.strict_r46);
        let diags = doc.diagnostics.clone();
        self.documents.insert(uri.to_owned(), doc);
        out_frames.push(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": uri,
                "diagnostics": diags
            }
        }));
    }

    /// Computes canonical `rook-unparser` `TextEdit`s for `textDocument/formatting`.
    ///
    /// # Arguments
    /// * `params` - `DocumentFormattingParams` `JSON` payload.
    ///
    /// # Returns
    /// `JSON` array containing a single full-document `TextEdit` when formatting succeeds and alters
    /// `text`, or `[]` when already canonical, syntax-invalid, or unknown.
    #[must_use]
    fn compute_formatting(&self, params: &Value) -> Value {
        let Some(doc) = params
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(Value::as_str)
            .and_then(|uri| self.documents.get(uri))
        else {
            return json!([]);
        };
        let mut interner = SymbolInterner::new();
        let Ok(ast) = parse_source(FileId::MIN, &doc.text, &mut interner) else {
            return json!([]);
        };
        let formatted = unparse_canonical(&ast, &interner).unwrap_or_default();
        if formatted == doc.text {
            return json!([]);
        }
        let end_pos = byte_offset_to_lsp_pos(&doc.text, &doc.line_starts, doc.text.len());
        let full_range = LspRange {
            start: LspPosition::ZERO,
            end: end_pos,
        };
        json!([
            {
                "range": full_range.to_json(),
                "newText": formatted
            }
        ])
    }

    /// Computes Markdown hover documentation (`5-axis RTypeLattice` + `ScopeGraph` provenance)
    /// for `textDocument/hover`.
    ///
    /// # Arguments
    /// * `params` - `HoverParams` `JSON` payload.
    ///
    /// # Returns
    /// `LSP` `Hover` object or `Value::Null`.
    #[must_use]
    fn compute_hover(&self, params: &Value) -> Value {
        let Some((uri, pos)) = extract_doc_position(params) else {
            return Value::Null;
        };
        let Some(doc) = self.documents.get(uri) else {
            return Value::Null;
        };
        let Some(ref sema) = doc.sema else {
            return Value::Null;
        };
        let byte_off = lsp_pos_to_byte_offset(&doc.text, &doc.line_starts, pos);
        let Some((eid, expr_span)) = find_tightest_expr_at(sema, byte_off) else {
            return Value::Null;
        };
        let fallback_lat = RTypeLattice::top_any();
        let lattice = sema.expr_type(eid).unwrap_or(&fallback_lat);
        let effect = sema
            .expr_effect(eid)
            .unwrap_or(EffectSummary::ArbitrarySideEffect);

        let mut md = String::new();
        if let Some(bnode) = resolve_expr_binding(sema, eid)
            .and_then(|bid| sema.scopes.bindings().get(bid.zero_index()))
        {
            let sym_name = doc.interner.resolve(bnode.name).unwrap_or("<sym>");
            let origin_desc = describe_binding_origin(bnode.origin, &doc.interner);
            let cat_desc = describe_binding_category(bnode.category);
            let purity = sema.scopes.purity_of(bnode.scope);
            let _ = writeln!(
                md,
                "**`{sym_name}`** — *{origin_desc}* (`{cat_desc}`, scope purity: `{purity}`)\n"
            );
            let _ = writeln!(md, "- **Binding Lattice**: `{}`", bnode.ty);
        }
        let _ = write!(
            md,
            "- **Expression Lattice**: `{lattice}`\n- **Effect Summary**: `{effect}`"
        );
        let range = span_to_lsp_range(&doc.text, &doc.line_starts, expr_span);
        json!({
            "contents": {
                "kind": "markdown",
                "value": md
            },
            "range": range.to_json()
        })
    }

    /// Computes a source `Location` for `textDocument/definition`.
    ///
    /// # Arguments
    /// * `params` - `DefinitionParams` `JSON` payload.
    ///
    /// # Returns
    /// `LSP` `Location` object or `Value::Null`.
    #[must_use]
    fn compute_definition(&self, params: &Value) -> Value {
        let Some((uri, pos)) = extract_doc_position(params) else {
            return Value::Null;
        };
        let Some(doc) = self.documents.get(uri) else {
            return Value::Null;
        };
        let Some(ref sema) = doc.sema else {
            return Value::Null;
        };
        let byte_off = lsp_pos_to_byte_offset(&doc.text, &doc.line_starts, pos);
        let Some((eid, _)) = find_tightest_expr_at(sema, byte_off) else {
            return Value::Null;
        };
        let Some(def_span) =
            resolve_expr_binding(sema, eid).and_then(|bid| find_binding_definition_span(sema, bid))
        else {
            return Value::Null;
        };
        let range = span_to_lsp_range(&doc.text, &doc.line_starts, def_span);
        json!({
            "uri": uri,
            "range": range.to_json()
        })
    }

    /// Computes `LSP` `CompletionItem` suggestions merging in-buffer `ScopeGraph` bindings with
    /// [`complete_r_line`].
    ///
    /// # Arguments
    /// * `params` - `CompletionParams` `JSON` payload.
    ///
    /// # Returns
    /// `JSON` array of `LSP` `CompletionItem` objects.
    #[must_use]
    fn compute_completion(&self, params: &Value) -> Value {
        let Some((uri, pos)) = extract_doc_position(params) else {
            return json!([]);
        };
        let Some(doc) = self.documents.get(uri) else {
            return json!([]);
        };
        let byte_off = lsp_pos_to_byte_offset(&doc.text, &doc.line_starts, pos);
        let line_idx = usize::try_from(pos.line).unwrap_or(0);
        let line_start = doc.line_starts.get(line_idx).copied().unwrap_or(0);
        let next_start = doc.line_starts.get(line_idx.saturating_add(1)).copied();
        let line_end = next_start.map_or(doc.text.len(), |n| n.saturating_sub(1));
        let line_text = doc.text.get(line_start..line_end).unwrap_or("");
        let col_byte = byte_off.saturating_sub(line_start).min(line_text.len());

        let mut seen = BTreeSet::new();
        let mut items = Vec::new();

        for item in complete_r_line(&self.completion_session, line_text, col_byte) {
            let _ = seen.insert(item.display.clone());
            items.push(json!({
                "label": item.display,
                "kind": completion_kind_to_lsp(item.kind),
            }));
        }

        if let Some(ref sema) = doc.sema {
            let line_prefix = line_text.get(..col_byte).unwrap_or("");
            let ident_start = line_prefix
                .char_indices()
                .rev()
                .take_while(|&(_, c)| c.is_ascii_alphanumeric() || c == '.' || c == '_')
                .last()
                .map_or(line_prefix.len(), |(i, _)| i);
            let ident_pre = line_prefix.get(ident_start..).unwrap_or("");
            for bnode in sema.scopes.bindings() {
                let sym_str = doc.interner.resolve(bnode.name).unwrap_or("");
                if matches!(
                    bnode.origin,
                    BindingOrigin::GlobalVar
                        | BindingOrigin::LocalVar
                        | BindingOrigin::Parameter(_)
                        | BindingOrigin::LoopVar
                ) && sym_str.starts_with(ident_pre)
                    && seen.insert(sym_str.to_owned())
                {
                    let kind_code = if bnode.category == BindingCategory::CallableKnown {
                        3_u32
                    } else {
                        6_u32
                    };
                    items.push(json!({
                        "label": sym_str,
                        "kind": kind_code,
                    }));
                }
            }
        }

        Value::Array(items)
    }

    /// Computes active call parameter hints for `textDocument/signatureHelp`.
    ///
    /// # Arguments
    /// * `params` - `SignatureHelpParams` `JSON` payload.
    ///
    /// # Returns
    /// `LSP` `SignatureHelp` object or `Value::Null`.
    #[must_use]
    fn compute_signature_help(&self, params: &Value) -> Value {
        let Some((uri, pos)) = extract_doc_position(params) else {
            return Value::Null;
        };
        let Some(doc) = self.documents.get(uri) else {
            return Value::Null;
        };
        let byte_off = lsp_pos_to_byte_offset(&doc.text, &doc.line_starts, pos);
        let Some((callee_name, active_idx)) = scan_active_call_signature(&doc.text, byte_off)
        else {
            return Value::Null;
        };

        let mut formals: Vec<String> = Vec::new();
        if let Some(ref sema) = doc.sema {
            for bnode in sema.scopes.bindings() {
                if doc.interner.resolve(bnode.name).ok() == Some(callee_name.as_str())
                    && let Some(fn_scope) = bnode.known_lambda_scope
                {
                    formals = lambda_scope_param_names(sema, &doc.interner, fn_scope);
                    break;
                }
            }
        }
        if formals.is_empty() {
            formals = known_builtin_formals(&callee_name)
                .iter()
                .map(|&s| s.to_owned())
                .collect();
        }
        if formals.is_empty() {
            return Value::Null;
        }

        let clamped_active = u32::try_from(formals.len().saturating_sub(1))
            .unwrap_or(0)
            .min(active_idx);
        let sig_label = format!("{callee_name}({})", formals.join(", "));
        let param_objs: Vec<Value> = formals.iter().map(|p| json!({ "label": p })).collect();

        json!({
            "signatures": [
                {
                    "label": sig_label,
                    "parameters": param_objs
                }
            ],
            "activeSignature": 0,
            "activeParameter": clamped_active
        })
    }
}

/// Reads a single `Content-Length` HTTP-framed `JSON-RPC` 2.0 message from `reader`.
///
/// # Arguments
/// * `reader` - Buffered input stream (`stdin` or test cursor).
///
/// # Returns
/// `Ok(Some(Value))` when a complete frame was decoded, or `Ok(None)` on clean `EOF` prior to any header bytes.
///
/// # Errors
/// Returns [`RookError::Io`] on underlying read errors, or [`RookError::LspProtocolError`] (`E1604`)
/// on malformed headers, missing/invalid `Content-Length`, truncated bodies, or invalid `JSON`.
pub fn read_lsp_frame(reader: &mut dyn BufRead) -> RookResult<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut saw_any_header = false;
    let mut line = String::new();

    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line).map_err(RookError::from)?;
        if bytes_read == 0 {
            if !saw_any_header {
                return Ok(None);
            }
            return Err(RookError::LspProtocolError {
                message: "unexpected EOF inside LSP headers".to_owned(),
            });
        }
        saw_any_header = true;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        let Some((header_name, header_val)) = trimmed.split_once(':') else {
            return Err(RookError::LspProtocolError {
                message: format!("malformed LSP header '{trimmed}' (expected 'Name: Value')"),
            });
        };
        if header_name.trim().eq_ignore_ascii_case("Content-Length") {
            let len_str = header_val.trim();
            let parsed_len = len_str
                .parse::<usize>()
                .map_err(|_| RookError::LspProtocolError {
                    message: format!("invalid Content-Length value '{len_str}'"),
                })?;
            content_length = Some(parsed_len);
        }
    }

    let Some(body_len) = content_length else {
        return Err(RookError::LspProtocolError {
            message: "missing Content-Length header in LSP frame".to_owned(),
        });
    };

    let mut body = vec![0_u8; body_len];
    reader
        .read_exact(&mut body)
        .map_err(|err| RookError::LspProtocolError {
            message: format!("truncated LSP message body (expected {body_len} bytes): {err}"),
        })?;

    serde_json::from_slice::<Value>(&body)
        .map(Some)
        .map_err(|err| RookError::LspProtocolError {
            message: format!("invalid LSP JSON-RPC payload: {err}"),
        })
}

/// Encodes `payload` as a `Content-Length` HTTP-framed `JSON-RPC` 2.0 message and flushes `writer`.
///
/// # Arguments
/// * `writer` - Destination output stream (`stdout` or test buffer).
/// * `payload` - `JSON-RPC` 2.0 response or notification object.
///
/// # Returns
/// `Ok(())` when the frame has been written and flushed.
///
/// # Errors
/// Returns [`RookError::Io`] if writing or flushing `writer` fails.
pub fn write_lsp_frame(writer: &mut dyn Write, payload: &Value) -> RookResult<()> {
    let body = payload.to_string();
    let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
    writer
        .write_all(framed.as_bytes())
        .and_then(|()| writer.flush())
        .map_err(RookError::from)
}

/// Runs the `rook lsp` `JSON-RPC` 2.0 language server loop over `reader` and `writer` until `"exit"` or clean `EOF`.
///
/// # Arguments
/// * `strict_r46` - Initial `--strict-r46` lint severity flag.
/// * `reader` - Buffered `JSON-RPC` input stream.
/// * `writer` - `JSON-RPC` output stream.
///
/// # Returns
/// `Ok(())` on clean `"exit"` notification or stream `EOF`.
///
/// # Errors
/// Propagates [`RookError::LspProtocolError`] (`E1604`) or [`RookError::Io`] stream failures.
pub fn run_lsp_server(
    strict_r46: bool,
    reader: &mut dyn BufRead,
    writer: &mut dyn Write,
) -> RookResult<()> {
    let mut server = LspServer::new(strict_r46);
    let mut out_frames = Vec::new();
    while let Some(msg) = read_lsp_frame(reader)? {
        out_frames.clear();
        let keep_running = server.handle_message(&msg, &mut out_frames);
        for frame in &out_frames {
            write_lsp_frame(writer, frame)?;
        }
        if !keep_running {
            break;
        }
    }
    Ok(())
}
