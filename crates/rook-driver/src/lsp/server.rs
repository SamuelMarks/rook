// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Stateful [`LspServer`] dispatcher and `stdio` event loop (`rook-driver::lsp::server`).

use super::analysis::{
    AnalyzedDocument, analyze_document_text, byte_offset_to_lsp_pos, completion_kind_to_lsp,
    describe_binding_category, describe_binding_origin, find_binding_definition_span,
    find_tightest_expr_at, lambda_scope_param_names, lsp_pos_to_byte_offset, resolve_expr_binding,
    scan_active_call_signature, span_to_lsp_range,
};
use super::protocol::{
    LspCompletionItem, LspCompletionOptions, LspHoverResult, LspId, LspInitializeResult,
    LspLocation, LspMarkupContent, LspNotification, LspOutboundFrame, LspParameterInfo, LspParams,
    LspPosition, LspPublishDiagnosticsParams, LspRange, LspRequest, LspResultPayload, LspRpcError,
    LspServerCapabilities, LspServerInfo, LspSignatureHelp, LspSignatureHelpOptions,
    LspSignatureInfo, LspTextEdit, read_lsp_frame, write_lsp_frame,
};
use crate::repl::{complete_r_line, known_builtin_formals};
use core::fmt::Write as _;
use rook_core::FileId;
use rook_error::RookResult;
use rook_eval::RSession;
use rook_parser::parse_source;
use rook_sema::{BindingCategory, BindingOrigin, EffectSummary, RTypeLattice};
use rook_source::SymbolInterner;
use rook_unparser::unparse_canonical;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};

/// Stateful `rook lsp` language server instance managing open documents and session completions.
pub struct LspServer {
    /// Whether R 4.6 best-practice lints (`E1003`) are reported at `Error` (`1`) severity.
    strict_r46: bool,
    /// Tracks whether `"shutdown"` has been requested by the client.
    shutdown_requested: bool,
    /// Open workspace documents keyed by document `URI`.
    documents: BTreeMap<String, AnalyzedDocument>,
    /// Embedded [`RSession`] supplying standard-package and builtin symbol metadata for completion.
    completion_session: RSession,
}

/// Builds a `JSON-RPC` 2.0 response frame pairing `id` and `result`.
///
/// # Arguments
/// * `id` - Optional request ID.
/// * `result` - Typed [`LspResultPayload`].
///
/// # Returns
/// [`LspOutboundFrame::Response`].
fn make_response(id: Option<LspId>, result: LspResultPayload) -> LspOutboundFrame {
    LspOutboundFrame::Response {
        jsonrpc: "2.0".to_owned(),
        id,
        result,
    }
}

/// Builds the static [`LspInitializeResult`] capabilities payload for `rook-lsp`.
///
/// # Returns
/// Populated [`LspInitializeResult`].
fn build_initialize_result() -> LspInitializeResult {
    LspInitializeResult {
        capabilities: LspServerCapabilities {
            text_document_sync: 1,
            hover_provider: true,
            definition_provider: true,
            document_formatting_provider: true,
            completion_provider: LspCompletionOptions {
                trigger_characters: vec![
                    ".".to_owned(),
                    "$".to_owned(),
                    "@".to_owned(),
                    ":".to_owned(),
                ],
            },
            signature_help_provider: LspSignatureHelpOptions {
                trigger_characters: vec!["(".to_owned(), ",".to_owned()],
            },
        },
        server_info: LspServerInfo {
            name: "rook-lsp".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
    }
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

    /// Evaluates `setup_r` inside the internal completion [`RSession`].
    ///
    /// # Arguments
    /// * `setup_r` - R initialization snippet.
    ///
    /// # Returns
    /// `Ok(())` when evaluation succeeds.
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError`] if `setup_r` fails evaluation.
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

    /// Processes a single incoming [`LspRequest`] and appends outbound frames to `out_frames`.
    ///
    /// # Arguments
    /// * `msg` - Parsed incoming `JSON-RPC` 2.0 request or notification.
    /// * `out_frames` - Destination vector receiving outbound [`LspOutboundFrame`] payloads.
    ///
    /// # Returns
    /// `true` to keep running the server loop, or `false` when `"exit"` was received.
    pub fn handle_message(
        &mut self,
        msg: &LspRequest,
        out_frames: &mut Vec<LspOutboundFrame>,
    ) -> bool {
        let req_id = msg.id.clone();
        let params = &msg.params;

        match msg.method.as_str() {
            "exit" => return false,
            "initialize" => {
                if let Some(strict_opt) = params.initialization_options.and_then(|o| o.strict_r46) {
                    self.strict_r46 = strict_opt;
                }
                out_frames.push(make_response(
                    req_id,
                    LspResultPayload::Initialize(build_initialize_result()),
                ));
            }
            "initialized" | "$/cancelRequest" | "$/setTrace" => {}
            "shutdown" => {
                self.shutdown_requested = true;
                out_frames.push(make_response(req_id, LspResultPayload::Null));
            }
            "textDocument/didOpen" => {
                if let Some(td) = params.text_document.as_ref()
                    && let Some((uri, text)) = td.uri.as_deref().zip(td.text.as_deref())
                {
                    self.update_document(uri, text, out_frames);
                }
            }
            "textDocument/didChange" => {
                let uri_opt = params
                    .text_document
                    .as_ref()
                    .and_then(|td| td.uri.as_deref());
                let txt_opt = params
                    .content_changes
                    .as_ref()
                    .and_then(|arr| arr.last())
                    .and_then(|chg| chg.text.as_deref());
                if let Some((uri, new_text)) = uri_opt.zip(txt_opt) {
                    self.update_document(uri, new_text, out_frames);
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .text_document
                    .as_ref()
                    .and_then(|td| td.uri.as_deref())
                {
                    let _ = self.documents.remove(uri);
                    out_frames.push(LspOutboundFrame::Notification(LspNotification {
                        jsonrpc: "2.0".to_owned(),
                        method: "textDocument/publishDiagnostics".to_owned(),
                        params: LspPublishDiagnosticsParams {
                            uri: uri.to_owned(),
                            diagnostics: Vec::new(),
                        },
                    }));
                }
            }
            "textDocument/formatting" => {
                out_frames.push(make_response(
                    req_id,
                    LspResultPayload::Formatting(self.compute_formatting(params)),
                ));
            }
            "textDocument/hover" => {
                out_frames.push(make_response(req_id, self.compute_hover(params)));
            }
            "textDocument/definition" => {
                out_frames.push(make_response(req_id, self.compute_definition(params)));
            }
            "textDocument/completion" => {
                out_frames.push(make_response(
                    req_id,
                    LspResultPayload::Completion(self.compute_completion(params)),
                ));
            }
            "textDocument/signatureHelp" => {
                out_frames.push(make_response(req_id, self.compute_signature_help(params)));
            }
            other => {
                if let Some(err_id) = req_id {
                    out_frames.push(LspOutboundFrame::ErrorResponse {
                        jsonrpc: "2.0".to_owned(),
                        id: err_id,
                        error: LspRpcError {
                            code: -32601,
                            message: format!("Method not found: '{other}'"),
                        },
                    });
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
    fn update_document(&mut self, uri: &str, text: &str, out_frames: &mut Vec<LspOutboundFrame>) {
        let doc = analyze_document_text(text, self.strict_r46);
        let diagnostics = doc.diagnostics.clone();
        self.documents.insert(uri.to_owned(), doc);
        out_frames.push(LspOutboundFrame::Notification(LspNotification {
            jsonrpc: "2.0".to_owned(),
            method: "textDocument/publishDiagnostics".to_owned(),
            params: LspPublishDiagnosticsParams {
                uri: uri.to_owned(),
                diagnostics,
            },
        }));
    }

    /// Computes canonical `rook-unparser` `TextEdit`s for `textDocument/formatting`.
    ///
    /// # Arguments
    /// * `params` - Typed [`LspParams`].
    ///
    /// # Returns
    /// Vector containing at most one full-document [`LspTextEdit`].
    #[must_use]
    fn compute_formatting(&self, params: &LspParams) -> Vec<LspTextEdit> {
        let Some(doc) = params
            .text_document
            .as_ref()
            .and_then(|td| td.uri.as_deref())
            .and_then(|uri| self.documents.get(uri))
        else {
            return Vec::new();
        };
        let mut interner = SymbolInterner::new();
        let Ok(ast) = parse_source(FileId::MIN, &doc.text, &mut interner) else {
            return Vec::new();
        };
        let formatted = unparse_canonical(&ast, &interner).unwrap_or_default();
        if formatted == doc.text {
            return Vec::new();
        }
        let end_pos = byte_offset_to_lsp_pos(&doc.text, &doc.line_starts, doc.text.len());
        vec![LspTextEdit {
            range: LspRange {
                start: LspPosition::ZERO,
                end: end_pos,
            },
            new_text: formatted,
        }]
    }

    /// Computes Markdown hover documentation for `textDocument/hover`.
    ///
    /// # Arguments
    /// * `params` - Typed [`LspParams`].
    ///
    /// # Returns
    /// [`LspResultPayload::Hover`] or [`LspResultPayload::Null`].
    #[must_use]
    fn compute_hover(&self, params: &LspParams) -> LspResultPayload {
        let Some((uri, pos)) = params.doc_position() else {
            return LspResultPayload::Null;
        };
        let Some(doc) = self.documents.get(uri) else {
            return LspResultPayload::Null;
        };
        let Some(ref sema) = doc.sema else {
            return LspResultPayload::Null;
        };
        let byte_off = lsp_pos_to_byte_offset(&doc.text, &doc.line_starts, pos);
        let Some((eid, expr_span)) = find_tightest_expr_at(sema, byte_off) else {
            return LspResultPayload::Null;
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
        LspResultPayload::Hover(LspHoverResult {
            contents: LspMarkupContent {
                kind: "markdown".to_owned(),
                value: md,
            },
            range,
        })
    }

    /// Computes a source `Location` for `textDocument/definition`.
    ///
    /// # Arguments
    /// * `params` - Typed [`LspParams`].
    ///
    /// # Returns
    /// [`LspResultPayload::Definition`] or [`LspResultPayload::Null`].
    #[must_use]
    fn compute_definition(&self, params: &LspParams) -> LspResultPayload {
        let Some((uri, pos)) = params.doc_position() else {
            return LspResultPayload::Null;
        };
        let Some(doc) = self.documents.get(uri) else {
            return LspResultPayload::Null;
        };
        let Some(ref sema) = doc.sema else {
            return LspResultPayload::Null;
        };
        let byte_off = lsp_pos_to_byte_offset(&doc.text, &doc.line_starts, pos);
        let Some((eid, _)) = find_tightest_expr_at(sema, byte_off) else {
            return LspResultPayload::Null;
        };
        let Some(def_span) =
            resolve_expr_binding(sema, eid).and_then(|bid| find_binding_definition_span(sema, bid))
        else {
            return LspResultPayload::Null;
        };
        LspResultPayload::Definition(LspLocation {
            uri: uri.to_owned(),
            range: span_to_lsp_range(&doc.text, &doc.line_starts, def_span),
        })
    }

    /// Computes `LSP` `CompletionItem` suggestions for `textDocument/completion`.
    ///
    /// # Arguments
    /// * `params` - Typed [`LspParams`].
    ///
    /// # Returns
    /// Vector of [`LspCompletionItem`] suggestions.
    #[must_use]
    fn compute_completion(&self, params: &LspParams) -> Vec<LspCompletionItem> {
        let Some((uri, pos)) = params.doc_position() else {
            return Vec::new();
        };
        let Some(doc) = self.documents.get(uri) else {
            return Vec::new();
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
            items.push(LspCompletionItem {
                label: item.display,
                kind: completion_kind_to_lsp(item.kind),
            });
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
                    let kind = if bnode.category == BindingCategory::CallableKnown {
                        3_u32
                    } else {
                        6_u32
                    };
                    items.push(LspCompletionItem {
                        label: sym_str.to_owned(),
                        kind,
                    });
                }
            }
        }
        items
    }

    /// Computes active call parameter hints for `textDocument/signatureHelp`.
    ///
    /// # Arguments
    /// * `params` - Typed [`LspParams`].
    ///
    /// # Returns
    /// [`LspResultPayload::SignatureHelp`] or [`LspResultPayload::Null`].
    #[must_use]
    fn compute_signature_help(&self, params: &LspParams) -> LspResultPayload {
        let Some((uri, pos)) = params.doc_position() else {
            return LspResultPayload::Null;
        };
        let Some(doc) = self.documents.get(uri) else {
            return LspResultPayload::Null;
        };
        let byte_off = lsp_pos_to_byte_offset(&doc.text, &doc.line_starts, pos);
        let Some((callee_name, active_idx)) = scan_active_call_signature(&doc.text, byte_off)
        else {
            return LspResultPayload::Null;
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
            return LspResultPayload::Null;
        }

        let clamped_active = u32::try_from(formals.len().saturating_sub(1))
            .unwrap_or(0)
            .min(active_idx);
        let sig_label = format!("{callee_name}({})", formals.join(", "));
        let parameters = formals
            .into_iter()
            .map(|label| LspParameterInfo { label })
            .collect();

        LspResultPayload::SignatureHelp(LspSignatureHelp {
            signatures: vec![LspSignatureInfo {
                label: sig_label,
                parameters,
            }],
            active_signature: 0,
            active_parameter: clamped_active,
        })
    }
}

/// Runs the `rook lsp` `JSON-RPC` 2.0 language server loop until `"exit"` or clean `EOF`.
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
/// Propagates [`rook_error::RookError::LspProtocolError`] (`E1604`) or [`rook_error::RookError::Io`] failures.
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
