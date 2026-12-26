// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Document semantic analysis, UTF-16 position conversion, hover/definition lookup, and signature scanning (`rook-driver::lsp::analysis`).

use super::protocol::{LspDiagnostic, LspPosition, LspRange};
use crate::repl::CompletionKind;
use rook_ast::{ExprKind, ParamName};
use rook_core::{BindingId, ExprId, FileId, ScopeId, Span};
use rook_error::RookError;
use rook_eval::StdPackageKind;
use rook_parser::parse_source_recovering;
use rook_sema::{
    BindingCategory, BindingOrigin, ScopeKind, SemaModule, SymbolResolution,
    check_r46_best_practices, resolve_ast_with_imports,
};
use rook_source::SymbolInterner;

/// Cached incremental parse, `ScopeGraph`, 5-axis `RTypeLattice`, and diagnostic state for an open buffer.
#[derive(Debug)]
pub(super) struct AnalyzedDocument {
    /// Full current `UTF-8` source text of the open document.
    pub(super) text: String,
    /// Precomputed 0-based byte offsets of every line start in `text`.
    pub(super) line_starts: Vec<usize>,
    /// Populated [`SymbolInterner`] matching `sema`.
    pub(super) interner: SymbolInterner,
    /// Resolved semantic module (`None` only when tokenization or semantic lowering failed outright).
    pub(super) sema: Option<SemaModule>,
    /// Strongly-typed `LSP` `Diagnostic` objects ready for `textDocument/publishDiagnostics`.
    pub(super) diagnostics: Vec<LspDiagnostic>,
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

/// Converts a [`RookError`] into a strongly-typed [`LspDiagnostic`].
///
/// # Arguments
/// * `err` - Structured compiler diagnostic.
/// * `text` - Document `UTF-8` source text.
/// * `line_starts` - Precomputed line-start table.
/// * `severity` - `LSP` `DiagnosticSeverity` (`1` = Error, `2` = Warning).
///
/// # Returns
/// Populated [`LspDiagnostic`].
#[must_use]
pub fn rook_error_to_lsp_diagnostic(
    err: &RookError,
    text: &str,
    line_starts: &[usize],
    severity: u32,
) -> LspDiagnostic {
    let primary_span = err
        .labels()
        .into_iter()
        .find(|lbl| lbl.is_primary)
        .map(|lbl| lbl.span);
    let range = primary_span.map_or(LspRange::ZERO, |sp| {
        span_to_lsp_range(text, line_starts, sp)
    });
    LspDiagnostic {
        range,
        severity,
        code: err.code().as_str().to_owned(),
        source: "rook".to_owned(),
        message: err.to_string(),
    }
}

/// Collects standard R 4.6 package export lists passed to [`resolve_ast_with_imports`].
///
/// # Returns
/// Vector of `(package_name, exported_symbols)` pairs for standard R 4.6 packages.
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
pub(super) fn analyze_document_text(text: &str, strict_r46: bool) -> AnalyzedDocument {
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

/// Locates the innermost (smallest-span) `(ExprId, Span)` in `sema` covering `byte_offset`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `byte_offset` - `UTF-8` cursor byte offset.
///
/// # Returns
/// Tightest `(ExprId, Span)` containing `byte_offset`, or `None` if outside all AST expressions.
#[must_use]
pub(super) fn find_tightest_expr_at(
    sema: &SemaModule,
    byte_offset: usize,
) -> Option<(ExprId, Span)> {
    let mut best: Option<(ExprId, Span, usize)> = None;
    for (idx, node) in sema.ast.arena.expr_slice().iter().enumerate() {
        let start = node.span.start().as_usize();
        let end = node.span.end().as_usize();
        if byte_offset >= start && byte_offset < end {
            let span_len = end.saturating_sub(start);
            let eid = ExprId::from_zero_index(idx).unwrap_or(ExprId::MIN);
            let replace = best.is_none_or(|(_, _, best_len)| span_len <= best_len);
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
pub(super) fn resolve_expr_binding(sema: &SemaModule, target_eid: ExprId) -> Option<BindingId> {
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
pub(super) fn describe_binding_origin(origin: BindingOrigin, interner: &SymbolInterner) -> String {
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
pub(super) const fn describe_binding_category(category: BindingCategory) -> &'static str {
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
/// `Some(Span)` for in-file definitions, or `None` for builtins and imported symbols.
#[must_use]
pub(super) fn find_binding_definition_span(sema: &SemaModule, bid: BindingId) -> Option<Span> {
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
pub(super) fn lambda_scope_param_names(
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

/// Scans backwards from `cursor_byte` in `text` to locate an enclosing open function call.
///
/// # Arguments
/// * `text` - Document `UTF-8` full text.
/// * `cursor_byte` - Clamped `UTF-8` byte position of the cursor.
///
/// # Returns
/// `Some((callee_name, active_param_index))` when inside an unclosed call parenthesis.
#[must_use]
pub(super) fn scan_active_call_signature(text: &str, cursor_byte: usize) -> Option<(String, u32)> {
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
            ',' if nested_depth == 0 => commas_at_top = commas_at_top.saturating_add(1),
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
pub(super) const fn completion_kind_to_lsp(kind: CompletionKind) -> u32 {
    match kind {
        CompletionKind::FilePath => 17,
        CompletionKind::NamespaceExport | CompletionKind::NamespaceInternal => 3,
        CompletionKind::DollarMember | CompletionKind::AtSlot => 5,
        CompletionKind::ArgumentTag => 10,
        CompletionKind::SymbolOrKeyword => 6,
    }
}
