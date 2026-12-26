// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Language Server Protocol (`rook lsp`) `JSON-RPC` 2.0 server (`rook-driver::lsp`).
//!
//! Exposes `rook`'s error-recovering parser, lexical [`rook_sema::ScopeGraph`], 5-axis
//! [`rook_sema::RTypeLattice`], `--strict-r46` static analyzer, canonical formatter, hover
//! inspection, go-to-definition, signature help, and completion over strongly-typed `JSON-RPC` 2.0.

/// Document semantic analysis, hover/definition lookup, and signature scanning.
///
mod analysis;
/// Strongly-typed `LSP` 3.17 and `JSON-RPC` 2.0 codecs and HTTP framing.
///
mod protocol;
/// Stateful [`LspServer`] dispatcher and `stdio` event loop.
///
mod server;

pub use analysis::{
    byte_offset_to_lsp_pos, compute_line_starts, lsp_pos_to_byte_offset,
    rook_error_to_lsp_diagnostic, span_to_lsp_range,
};
pub use protocol::{
    LspCompletionItem, LspCompletionOptions, LspContentChange, LspDiagnostic, LspHoverResult,
    LspId, LspInitOptions, LspInitializeResult, LspLocation, LspMarkupContent, LspNotification,
    LspOutboundFrame, LspParameterInfo, LspParams, LspPartialPosition, LspPosition,
    LspPublishDiagnosticsParams, LspRange, LspRequest, LspResultPayload, LspRpcError,
    LspServerCapabilities, LspServerInfo, LspSignatureHelp, LspSignatureHelpOptions,
    LspSignatureInfo, LspTextDocumentParam, LspTextEdit, read_lsp_frame, read_lsp_frame_as,
    write_lsp_frame,
};
pub use server::{LspServer, run_lsp_server};
