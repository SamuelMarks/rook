// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed `LSP` 3.17 and `JSON-RPC` 2.0 request, response, notification, and HTTP-framing codecs (`rook-driver::lsp::protocol`).

use rook_error::{RookError, RookResult};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};

/// Zero-based `UTF-16` `(line, character)` coordinate defined by the `LSP` 3.17 specification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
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
}

/// Half-open `[start, end)` `LSP` document range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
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
}

/// Strongly-typed `LSP` `Diagnostic` object published via `textDocument/publishDiagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspDiagnostic {
    /// Half-open `[start, end)` span of the diagnostic.
    pub range: LspRange,
    /// `LSP` `DiagnosticSeverity` (`1` = Error, `2` = Warning).
    pub severity: u32,
    /// Structured `rook` diagnostic code (e.g. `"E1003"`).
    pub code: String,
    /// Diagnostic producer name (`"rook"`).
    pub source: String,
    /// Human-readable diagnostic summary.
    pub message: String,
}

/// `JSON-RPC` 2.0 request correlation identifier (`i64` or `String`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LspId {
    /// Numeric request ID.
    Int(
        /// Signed 64-bit numeric correlation identifier.
        i64,
    ),
    /// String request ID.
    Str(
        /// UTF-8 string correlation identifier.
        String,
    ),
}

/// Initialization options carried inside `initialize` requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspInitOptions {
    /// Whether R 4.6 best-practice lints are elevated to `Error` (`1`) severity.
    #[serde(default, rename = "strictR46")]
    pub strict_r46: Option<bool>,
}

/// Document descriptor carried inside `textDocument/*` requests and notifications.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspTextDocumentParam {
    /// Target document `URI`.
    #[serde(default)]
    pub uri: Option<String>,
    /// Full UTF-8 buffer text (present on `didOpen`).
    #[serde(default)]
    pub text: Option<String>,
}

/// Full-document buffer replacement entry inside `textDocument/didChange`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspContentChange {
    /// Updated full-document UTF-8 text.
    #[serde(default)]
    pub text: Option<String>,
}

/// Partial cursor coordinate allowing graceful handling of incomplete `position` objects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspPartialPosition {
    /// Optional zero-based line index.
    #[serde(default)]
    pub line: Option<u32>,
    /// Optional zero-based UTF-16 character offset.
    #[serde(default)]
    pub character: Option<u32>,
}

/// Strongly-typed unified `params` object across all supported `rook lsp` methods.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspParams {
    /// Optional `initialize` options.
    #[serde(default)]
    pub initialization_options: Option<LspInitOptions>,
    /// Optional `textDocument` descriptor.
    #[serde(default)]
    pub text_document: Option<LspTextDocumentParam>,
    /// Optional `didChange` edit array.
    #[serde(default)]
    pub content_changes: Option<Vec<LspContentChange>>,
    /// Optional cursor coordinate.
    #[serde(default)]
    pub position: Option<LspPartialPosition>,
}

impl LspParams {
    /// Extracts `(uri, LspPosition)` when both `textDocument.uri` and `position.{line, character}` are present.
    ///
    /// # Returns
    /// `Some((uri_str, LspPosition))` on complete position requests.
    #[must_use]
    pub fn doc_position(&self) -> Option<(&str, LspPosition)> {
        let uri = self.text_document.as_ref()?.uri.as_deref()?;
        let pos = self.position?;
        Some((
            uri,
            LspPosition {
                line: pos.line?,
                character: pos.character?,
            },
        ))
    }
}

/// Incoming `JSON-RPC` 2.0 request or notification frame.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspRequest {
    /// `JSON-RPC` protocol version (`"2.0"`).
    #[serde(default)]
    pub jsonrpc: String,
    /// Optional request correlation ID (`None` for notifications).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<LspId>,
    /// `LSP` method name (e.g. `"initialize"`, `"textDocument/hover"`).
    #[serde(default)]
    pub method: String,
    /// Method parameters.
    #[serde(default)]
    pub params: LspParams,
}

/// Trigger-character configuration for `completionProvider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspCompletionOptions {
    /// Characters triggering automatic completion popups.
    pub trigger_characters: Vec<String>,
}

/// Trigger-character configuration for `signatureHelpProvider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspSignatureHelpOptions {
    /// Characters triggering automatic signature help popups.
    pub trigger_characters: Vec<String>,
}

/// Advertised `LSP` 3.17 server capabilities returned from `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspServerCapabilities {
    /// `TextDocumentSyncKind::Full` (`1`).
    pub text_document_sync: u32,
    /// Whether `textDocument/hover` is supported.
    pub hover_provider: bool,
    /// Whether `textDocument/definition` is supported.
    pub definition_provider: bool,
    /// Whether `textDocument/formatting` is supported.
    pub document_formatting_provider: bool,
    /// `textDocument/completion` provider options.
    pub completion_provider: LspCompletionOptions,
    /// `textDocument/signatureHelp` provider options.
    pub signature_help_provider: LspSignatureHelpOptions,
}

/// Server name and version metadata returned from `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspServerInfo {
    /// Canonical server identifier (`"rook-lsp"`).
    pub name: String,
    /// Crate version string.
    pub version: String,
}

/// Strongly-typed `InitializeResult` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspInitializeResult {
    /// Advertised server capabilities.
    pub capabilities: LspServerCapabilities,
    /// Server name and version info.
    pub server_info: LspServerInfo,
}

/// Full-document or incremental `LSP` `TextEdit` returned by `textDocument/formatting`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspTextEdit {
    /// Replaced document range.
    pub range: LspRange,
    /// Canonical formatted replacement text.
    pub new_text: String,
}

/// Markdown content block inside [`LspHoverResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspMarkupContent {
    /// Markup format (`"markdown"`).
    pub kind: String,
    /// Rendered Markdown body.
    pub value: String,
}

/// Strongly-typed `Hover` response returned by `textDocument/hover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspHoverResult {
    /// Markdown hover documentation.
    pub contents: LspMarkupContent,
    /// Highlighted expression range.
    pub range: LspRange,
}

/// Source `Location` returned by `textDocument/definition`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspLocation {
    /// Target document `URI`.
    pub uri: String,
    /// Target binding definition range.
    pub range: LspRange,
}

/// Completion candidate returned by `textDocument/completion`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspCompletionItem {
    /// Display label.
    pub label: String,
    /// `LSP` `CompletionItemKind` numeric discriminant.
    pub kind: u32,
}

/// Single formal parameter label inside [`LspSignatureInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspParameterInfo {
    /// Formal parameter name.
    pub label: String,
}

/// Callable signature descriptor inside [`LspSignatureHelp`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspSignatureInfo {
    /// Full signature label (`"rnorm(n, mean, sd)"`).
    pub label: String,
    /// Ordered formal parameters.
    pub parameters: Vec<LspParameterInfo>,
}

/// Strongly-typed `SignatureHelp` response returned by `textDocument/signatureHelp`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspSignatureHelp {
    /// Candidate signatures.
    pub signatures: Vec<LspSignatureInfo>,
    /// Active signature index (`0`).
    pub active_signature: u32,
    /// Clamped 0-based active parameter index.
    pub active_parameter: u32,
}

/// Parameters of an outbound `textDocument/publishDiagnostics` notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspPublishDiagnosticsParams {
    /// Document `URI`.
    pub uri: String,
    /// Diagnostics array for `uri`.
    pub diagnostics: Vec<LspDiagnostic>,
}

/// Outbound `JSON-RPC` 2.0 server notification frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspNotification {
    /// `"2.0"`.
    pub jsonrpc: String,
    /// Notification method (`"textDocument/publishDiagnostics"`).
    pub method: String,
    /// Notification payload.
    pub params: LspPublishDiagnosticsParams,
}

/// Typed union of all `result` payloads returned in `JSON-RPC` 2.0 responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LspResultPayload {
    /// `initialize` result.
    Initialize(
        /// Advertised server capabilities and version metadata.
        LspInitializeResult,
    ),
    /// `textDocument/hover` result.
    Hover(
        /// Markdown hover documentation and highlighted range.
        LspHoverResult,
    ),
    /// `textDocument/definition` result.
    Definition(
        /// Target binding source location.
        LspLocation,
    ),
    /// `textDocument/signatureHelp` result.
    SignatureHelp(
        /// Active call formal parameter signature hints.
        LspSignatureHelp,
    ),
    /// `textDocument/formatting` `TextEdit` array.
    Formatting(
        /// Full-document canonical formatting edits.
        Vec<LspTextEdit>,
    ),
    /// `textDocument/completion` `CompletionItem` array.
    Completion(
        /// Completion candidate items.
        Vec<LspCompletionItem>,
    ),
    /// `null` result (used by `shutdown` and empty `hover`/`definition`/`signatureHelp`).
    Null,
}

/// `JSON-RPC` 2.0 error object (`-32601 Method not found`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspRpcError {
    /// `JSON-RPC` numeric error code.
    pub code: i32,
    /// Human-readable error message.
    pub message: String,
}

/// Outbound `JSON-RPC` 2.0 frame emitted by [`crate::lsp::LspServer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LspOutboundFrame {
    /// Server-initiated `JSON-RPC` 2.0 notification frame.
    Notification(
        /// Outbound diagnostics notification payload.
        LspNotification,
    ),
    /// `JSON-RPC` 2.0 error response frame.
    ErrorResponse {
        /// `"2.0"`.
        jsonrpc: String,
        /// Request ID.
        id: LspId,
        /// Error details.
        error: LspRpcError,
    },
    /// Successful `JSON-RPC` 2.0 response frame.
    Response {
        /// `"2.0"`.
        jsonrpc: String,
        /// Request ID (`None` serializes as `null`).
        id: Option<LspId>,
        /// Method result payload.
        result: LspResultPayload,
    },
}

/// Reads a single `Content-Length` HTTP-framed `JSON-RPC` 2.0 raw message body from `reader`.
///
/// # Arguments
/// * `reader` - Buffered input stream (`stdin` or test cursor).
///
/// # Returns
/// `Ok(Some(Vec<u8>))` when a complete frame body was read, or `Ok(None)` on clean `EOF`.
///
/// # Errors
/// Returns [`RookError::Io`] on stream read errors, or [`RookError::LspProtocolError`] (`E1604`)
/// on malformed headers, missing/invalid `Content-Length`, or truncated bodies.
fn read_lsp_frame_bytes(reader: &mut dyn BufRead) -> RookResult<Option<Vec<u8>>> {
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
    Ok(Some(body))
}

/// Reads and deserializes a single `Content-Length` HTTP-framed `JSON-RPC` 2.0 message of type `T`.
///
/// # Arguments
/// * `reader` - Buffered input stream (`stdin` or test cursor).
///
/// # Returns
/// `Ok(Some(T))` when a complete frame was decoded, or `Ok(None)` on clean `EOF` before any headers.
///
/// # Errors
/// Returns [`RookError::Io`] on stream read errors, or [`RookError::LspProtocolError`] (`E1604`)
/// on malformed headers, missing/invalid `Content-Length`, truncated bodies, or invalid `JSON`.
pub fn read_lsp_frame_as<T: DeserializeOwned>(reader: &mut dyn BufRead) -> RookResult<Option<T>> {
    read_lsp_frame_bytes(reader)?.map_or(Ok(None), |body| {
        serde_json::from_slice::<T>(&body)
            .map(Some)
            .map_err(|err| RookError::LspProtocolError {
                message: format!("invalid LSP JSON-RPC payload: {err}"),
            })
    })
}

/// Reads a single `Content-Length` HTTP-framed incoming [`LspRequest`] from `reader`.
///
/// # Arguments
/// * `reader` - Buffered input stream.
///
/// # Returns
/// `Ok(Some(LspRequest))` when decoded, or `Ok(None)` on clean `EOF`.
///
/// # Errors
/// Propagates [`RookError::Io`] or [`RookError::LspProtocolError`] (`E1604`).
pub fn read_lsp_frame(reader: &mut dyn BufRead) -> RookResult<Option<LspRequest>> {
    read_lsp_frame_as::<LspRequest>(reader)
}

/// Encodes `payload` as a `Content-Length` HTTP-framed `JSON-RPC` 2.0 message and flushes `writer`.
///
/// # Arguments
/// * `writer` - Destination output stream.
/// * `payload` - Strongly-typed serializable `JSON-RPC` 2.0 frame.
///
/// # Returns
/// `Ok(())` when the frame has been written and flushed.
///
/// # Errors
/// Returns [`RookError::Io`] if writing or flushing `writer` fails.
pub fn write_lsp_frame<T: Serialize + ?Sized>(
    writer: &mut dyn Write,
    payload: &T,
) -> RookResult<()> {
    let body = serde_json::to_string(payload).unwrap_or_default();
    let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
    writer
        .write_all(framed.as_bytes())
        .and_then(|()| writer.flush())
        .map_err(RookError::from)
}
