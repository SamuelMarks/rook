// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed `rook lsp` `JSON-RPC` 2.0 protocol, framing, diagnostics, hover, definition, and completion tests.

use rook_codegen::ClangToolDriver;
use rook_core::{BytePos, FileId, Span};
use rook_driver::{
    LspContentChange, LspId, LspInitOptions, LspOutboundFrame, LspParams, LspPartialPosition,
    LspPosition, LspRange, LspRequest, LspResultPayload, LspServer, LspTextDocumentParam,
    RookCommand, byte_offset_to_lsp_pos, compute_line_starts, lsp_pos_to_byte_offset,
    parse_rook_args, read_lsp_frame, read_lsp_frame_as, rook_error_to_lsp_diagnostic,
    run_lsp_server, run_rook_cli, span_to_lsp_range, write_lsp_frame,
};
use rook_error::{DiagnosticCode, RookError, RookResult, ensure};
use std::io::{self, BufRead, Cursor, Read, Write};

/// Constructs an incoming [`LspRequest`] with a numeric request ID.
///
/// # Arguments
/// * `id` - Numeric correlation ID.
/// * `method` - `LSP` method string.
/// * `params` - Typed [`LspParams`].
///
/// # Returns
/// Populated [`LspRequest`].
fn req_int(id: i64, method: &str, params: LspParams) -> LspRequest {
    LspRequest {
        jsonrpc: "2.0".to_owned(),
        id: Some(LspId::Int(id)),
        method: method.to_owned(),
        params,
    }
}

/// Constructs an incoming [`LspRequest`] with a string request ID.
///
/// # Arguments
/// * `id` - String correlation ID.
/// * `method` - `LSP` method string.
/// * `params` - Typed [`LspParams`].
///
/// # Returns
/// Populated [`LspRequest`].
fn req_str(id: &str, method: &str, params: LspParams) -> LspRequest {
    LspRequest {
        jsonrpc: "2.0".to_owned(),
        id: Some(LspId::Str(id.to_owned())),
        method: method.to_owned(),
        params,
    }
}

/// Constructs a notification [`LspRequest`] (`id: None`).
///
/// # Arguments
/// * `method` - `LSP` notification method string.
/// * `params` - Typed [`LspParams`].
///
/// # Returns
/// Populated notification [`LspRequest`].
fn notif(method: &str, params: LspParams) -> LspRequest {
    LspRequest {
        jsonrpc: "2.0".to_owned(),
        id: None,
        method: method.to_owned(),
        params,
    }
}

/// Builds [`LspParams`] carrying `textDocument.uri` and `(line, character)` coordinates.
///
/// # Arguments
/// * `uri` - Document `URI`.
/// * `line` - Zero-based line index.
/// * `character` - Zero-based UTF-16 character column.
///
/// # Returns
/// Populated [`LspParams`].
fn pos_params(uri: &str, line: u32, character: u32) -> LspParams {
    LspParams {
        text_document: Some(LspTextDocumentParam {
            uri: Some(uri.to_owned()),
            text: None,
        }),
        position: Some(LspPartialPosition {
            line: Some(line),
            character: Some(character),
        }),
        ..LspParams::default()
    }
}

/// Builds a `textDocument/didOpen` notification [`LspRequest`].
///
/// # Arguments
/// * `uri` - Document `URI`.
/// * `text` - Full initial UTF-8 document text.
///
/// # Returns
/// Populated `didOpen` [`LspRequest`].
fn doc_open_req(uri: &str, text: &str) -> LspRequest {
    notif(
        "textDocument/didOpen",
        LspParams {
            text_document: Some(LspTextDocumentParam {
                uri: Some(uri.to_owned()),
                text: Some(text.to_owned()),
            }),
            ..LspParams::default()
        },
    )
}

/// Builds a `textDocument/didChange` notification [`LspRequest`].
///
/// # Arguments
/// * `uri` - Document `URI`.
/// * `text` - Updated full UTF-8 document text.
///
/// # Returns
/// Populated `didChange` [`LspRequest`].
fn doc_change_req(uri: &str, text: &str) -> LspRequest {
    notif(
        "textDocument/didChange",
        LspParams {
            text_document: Some(LspTextDocumentParam {
                uri: Some(uri.to_owned()),
                text: None,
            }),
            content_changes: Some(vec![LspContentChange {
                text: Some(text.to_owned()),
            }]),
            ..LspParams::default()
        },
    )
}

/// Encodes a slice of typed [`LspRequest`] frames into concatenated `Content-Length` HTTP frames.
///
/// # Arguments
/// * `messages` - Slice of typed [`LspRequest`] frames.
///
/// # Returns
/// Framed byte vector ready for [`run_lsp_server`].
///
/// # Errors
/// Propagates [`RookError`] if frame encoding fails.
fn encode_frames(messages: &[LspRequest]) -> RookResult<Vec<u8>> {
    let mut buf = Vec::new();
    for msg in messages {
        write_lsp_frame(&mut buf, msg)?;
    }
    Ok(buf)
}

/// Decodes all `Content-Length` HTTP frames emitted into `raw_out` as typed [`LspOutboundFrame`] values.
///
/// # Arguments
/// * `raw_out` - Raw output bytes written by the `LSP` server.
///
/// # Returns
/// Ordered vector of decoded [`LspOutboundFrame`] payloads.
///
/// # Errors
/// Propagates [`RookError`] if frame decoding fails.
fn decode_all_frames(raw_out: &[u8]) -> RookResult<Vec<LspOutboundFrame>> {
    let mut cursor = Cursor::new(raw_out);
    let mut frames = Vec::new();
    while let Some(frame) = read_lsp_frame_as::<LspOutboundFrame>(&mut cursor)? {
        frames.push(frame);
    }
    Ok(frames)
}

/// Deterministic failing [`BufRead`] implementation for `I/O` error branch verification.
struct FailingBufReader;

impl Read for FailingBufReader {
    /// Always returns `BrokenPipe`.
    ///
    /// # Arguments
    /// * `_buf` - Unused read buffer.
    ///
    /// # Returns
    /// `Err(BrokenPipe)`.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "lsp read failed"))
    }
}

impl BufRead for FailingBufReader {
    /// Always returns `BrokenPipe`.
    ///
    /// # Returns
    /// `Err(BrokenPipe)`.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "lsp fill_buf failed",
        ))
    }

    /// No-op buffer consumption.
    ///
    /// # Arguments
    /// * `_amt` - Byte count.
    fn consume(&mut self, _amt: usize) {}
}

/// Deterministic failing [`Write`] implementation for `write` and `flush` error branch verification.
struct FailingLspWriter {
    /// When `true`, `write` fails immediately; when `false`, `write` succeeds and `flush` fails.
    fail_on_write: bool,
}

impl Write for FailingLspWriter {
    /// Succeeds or fails based on `self.fail_on_write`.
    ///
    /// # Arguments
    /// * `buf` - Input byte slice.
    ///
    /// # Returns
    /// `Ok(buf.len())` or `Err(BrokenPipe)`.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::BrokenPipe`] when `self.fail_on_write` is `true`.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.fail_on_write {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "lsp write failed",
            ))
        } else {
            Ok(buf.len())
        }
    }

    /// Always returns `BrokenPipe` when reached.
    ///
    /// # Returns
    /// `Err(BrokenPipe)`.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "lsp flush failed",
        ))
    }
}

/// Verifies `rook lsp` CLI parsing, UTF-16 <-> UTF-8 offset conversion, and `LspDiagnostic` ranges.
#[test]
fn lsp_cli_utf16_positions_and_diagnostic_ranges_cover_all_branches() -> RookResult<()> {
    ensure(
        parse_rook_args(&["rook".to_owned(), "lsp".to_owned()])?
            == RookCommand::Lsp { strict_r46: false }
            && parse_rook_args(&[
                "rook".to_owned(),
                "lsp".to_owned(),
                "--strict-r46".to_owned(),
                "--stdio".to_owned(),
            ])? == RookCommand::Lsp { strict_r46: true }
            && parse_rook_args(&["rook".to_owned(), "lsp".to_owned(), "--bad".to_owned()]).is_err(),
        "rook lsp CLI parsing",
    )?;

    let sample = "x <- \"α😀\"\r\ny <- 2L\n";
    let starts = compute_line_starts(sample);
    ensure(starts.len() == 3, "expected 3 line starts")?;
    let emoji_end_off = sample.find("\"\r\n").unwrap_or(0);
    let pos_after_emoji = byte_offset_to_lsp_pos(sample, &starts, emoji_end_off);
    ensure(
        pos_after_emoji
            == LspPosition {
                line: 0,
                character: 9,
            }
            && lsp_pos_to_byte_offset(sample, &starts, pos_after_emoji) == emoji_end_off
            && lsp_pos_to_byte_offset(
                sample,
                &starts,
                LspPosition {
                    line: 0,
                    character: 999,
                },
            ) == sample.find("\r\n").unwrap_or(0)
            && lsp_pos_to_byte_offset(
                sample,
                &starts,
                LspPosition {
                    line: 99,
                    character: 0,
                },
            ) == sample.len(),
        "UTF-16 column conversion and clamping",
    )?;

    let sp = Span::try_new(FileId::MIN, BytePos::new(0), BytePos::new(1))?;
    let rng = span_to_lsp_range(sample, &starts, sp);
    ensure(rng.start == LspPosition::ZERO, "span start at 0,0")?;

    let proto_err = RookError::LspProtocolError {
        message: "bad frame".to_owned(),
    };
    let diag = rook_error_to_lsp_diagnostic(&proto_err, sample, &starts, 1);
    ensure(
        diag.code == "E1604" && diag.range == LspRange::ZERO && diag.source == "rook",
        "non-spanned E1604 uses LspRange::ZERO",
    )
}

/// Verifies `Content-Length` HTTP framing, all `E1604` `LspProtocolError` branches, and stream `I/O` failures.
#[test]
fn lsp_http_framing_protocol_errors_and_io_failures_cover_all_branches() -> RookResult<()> {
    let raw_with_ct =
        b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: 36\r\n\r\n{\"jsonrpc\":\"2.0\",\"method\":\"unknown\"}";
    let mut cur = Cursor::new(&raw_with_ct[..]);
    let parsed = read_lsp_frame(&mut cur)?;
    ensure(
        parsed.is_some() && read_lsp_frame(&mut cur)?.is_none(),
        "frame with Content-Type parsed then clean EOF",
    )?;

    let mut eof_out = Vec::new();
    run_lsp_server(false, &mut Cursor::new(&raw_with_ct[..]), &mut eof_out)?;
    ensure(eof_out.is_empty(), "unknown notification emits no response")?;

    let bad_frames: &[&[u8]] = &[
        b"Content-Length: 10\r\n",
        b"MalformedHeaderWithoutColon\r\n\r\n",
        b"Content-Length: not_an_int\r\n\r\n",
        b"Content-Type: application/json\r\n\r\n",
        b"Content-Length: 50\r\n\r\n{\"short\":true}",
        b"Content-Length: 7\r\n\r\n{bad!!}",
    ];
    for &bad in bad_frames {
        let err = read_lsp_frame(&mut Cursor::new(bad));
        ensure(
            matches!(err, Err(ref e) if e.code() == DiagnosticCode::LspProtocolError),
            "expected E1604 LspProtocolError",
        )?;
    }

    ensure(
        read_lsp_frame(&mut FailingBufReader).is_err(),
        "reader I/O error",
    )?;

    let init_bytes = encode_frames(&[req_int(1, "initialize", LspParams::default())])?;
    ensure(
        run_lsp_server(
            false,
            &mut Cursor::new(&init_bytes),
            &mut FailingLspWriter {
                fail_on_write: true,
            },
        )
        .is_err()
            && run_lsp_server(
                false,
                &mut Cursor::new(&init_bytes),
                &mut FailingLspWriter {
                    fail_on_write: false,
                },
            )
            .is_err()
            && run_lsp_server(
                false,
                &mut Cursor::new(&b"MalformedHeader\r\n\r\n"[..]),
                &mut Vec::new(),
            )
            .is_err(),
        "writer write_all/flush and malformed frame errors",
    )
}

/// Issues paired `textDocument/hover` and `textDocument/definition` queries and extracts both payloads.
///
/// # Arguments
/// * `srv` - Mutable [`LspServer`].
/// * `uri` - Document `URI`.
/// * `line` - Zero-based line index.
/// * `ch` - Zero-based UTF-16 column.
///
/// # Returns
/// Pair `(hover_payload, definition_payload)`.
fn query_hover_and_def(
    srv: &mut LspServer,
    uri: &str,
    line: u32,
    ch: u32,
) -> (LspResultPayload, LspResultPayload) {
    let mut q_out = Vec::new();
    let p = pos_params(uri, line, ch);
    let _ = srv.handle_message(&req_int(10, "textDocument/hover", p.clone()), &mut q_out);
    let _ = srv.handle_message(&req_str("def-id", "textDocument/definition", p), &mut q_out);
    let hov = match q_out.first() {
        Some(LspOutboundFrame::Response { result, .. }) => result.clone(),
        _ => LspResultPayload::Null,
    };
    let def = match q_out.get(1) {
        Some(LspOutboundFrame::Response { result, .. }) => result.clone(),
        _ => LspResultPayload::Null,
    };
    (hov, def)
}

/// Asserts that `payload` is a [`LspResultPayload::Hover`] containing `needle`.
///
/// # Arguments
/// * `payload` - Hover result payload.
/// * `needle` - Required Markdown substring.
///
/// # Returns
/// `true` when `payload` is `Hover` and contains `needle`.
fn hover_contains(payload: &LspResultPayload, needle: &str) -> bool {
    matches!(payload, LspResultPayload::Hover(h) if h.contents.value.contains(needle))
}

/// Extracts the definition start line from `payload` when it is [`LspResultPayload::Definition`].
///
/// # Arguments
/// * `payload` - Definition result payload.
///
/// # Returns
/// `Some(start_line)` when `payload` is `Definition`, else `None`.
const fn def_start_line(payload: &LspResultPayload) -> Option<u32> {
    if let LspResultPayload::Definition(loc) = payload {
        Some(loc.range.start.line)
    } else {
        None
    }
}

/// Sample R document exercising every `BindingOrigin` and `BindingCategory` for hover and definition.
const LSP_MAIN_SAMPLE_R: &str = concat!(
    "# header comment\n",
    "g_val <- 10L\n",
    "99L -> r_val\n",
    "my_fn <- function(p_dyn, ..., ..1) {\n",
    "  loc_v <- p_dyn + g_val + r_val\n",
    "  for (jv in 1L:2L) { loc_v <- loc_v + jv }\n",
    "  for (iv in 1L:3L) {\n",
    "    loc_v <- loc_v + iv\n",
    "  }\n",
    "  loc_v\n",
    "}\n",
    "res <- sum(my_fn(5L)) + length(rnorm(4L))\n",
    "bad_seq <- 1:length(res)\n",
    "nm_vec <- c(a = 1L)\n",
    "names(nm_vec) <- \"b\"\n",
);

/// Verifies `initialize`, standard notifications, and malformed `didOpen`/`didChange`/`didClose` guards.
#[test]
fn lsp_initialize_and_malformed_document_notifications_succeed() -> RookResult<()> {
    let uri_main = "file:///workspace/analysis.R";
    let mut srv = LspServer::new(false);
    let mut out = Vec::new();
    ensure(
        srv.handle_message(&req_int(1, "initialize", LspParams::default()), &mut out),
        "init 1",
    )?;
    let init2 = LspParams {
        initialization_options: Some(LspInitOptions {
            strict_r46: Some(false),
        }),
        ..LspParams::default()
    };
    ensure(
        srv.handle_message(&req_str("init-2", "initialize", init2), &mut out),
        "init 2",
    )?;
    for n_method in ["initialized", "$/cancelRequest", "$/setTrace"] {
        let _ = srv.handle_message(&notif(n_method, LspParams::default()), &mut out);
    }
    let only_uri = LspTextDocumentParam {
        uri: Some(uri_main.to_owned()),
        text: None,
    };
    for malformed in [
        notif("textDocument/didOpen", LspParams::default()),
        notif(
            "textDocument/didOpen",
            LspParams {
                text_document: Some(LspTextDocumentParam::default()),
                ..LspParams::default()
            },
        ),
        notif(
            "textDocument/didOpen",
            LspParams {
                text_document: Some(only_uri.clone()),
                ..LspParams::default()
            },
        ),
        notif(
            "textDocument/didChange",
            LspParams {
                text_document: Some(only_uri),
                content_changes: Some(Vec::new()),
                ..LspParams::default()
            },
        ),
        notif("textDocument/didClose", LspParams::default()),
    ] {
        let _ = srv.handle_message(&malformed, &mut out);
    }
    Ok(())
}

/// Verifies `didOpen` diagnostics across valid/error/recovery buffers and partial `position` guards.
#[test]
fn lsp_diagnostics_and_partial_position_guards_succeed() -> RookResult<()> {
    let (uri_main, uri_lex, uri_sema, uri_rec) = (
        "file:///workspace/analysis.R",
        "file:///workspace/lex_err.R",
        "file:///workspace/sema_err.R",
        "file:///workspace/recover.R",
    );
    let mut srv = LspServer::new(false);
    let mut out = Vec::new();
    let _ = srv.handle_message(&doc_open_req(uri_main, LSP_MAIN_SAMPLE_R), &mut out);
    ensure(
        matches!(out.first(), Some(LspOutboundFrame::Notification(n)) if n.params.diagnostics.first().is_some_and(|d| d.severity == 2)),
        "non-strict R46 lint emits Warning severity 2",
    )?;
    let _ = srv.handle_message(
        &doc_open_req(uri_lex, "x <- \"unterminated\nrnorm(10L, "),
        &mut out,
    );
    let _ = srv.handle_message(&doc_open_req(uri_sema, "1(x) <- 2L"), &mut out);
    let _ = srv.handle_message(&doc_open_req(uri_rec, "a <- (1L +\nb <- 2L\n"), &mut out);
    let only_uri = LspTextDocumentParam {
        uri: Some(uri_main.to_owned()),
        text: None,
    };
    let _ = srv.handle_message(
        &req_int(12, "textDocument/hover", LspParams::default()),
        &mut out,
    );
    let _ = srv.handle_message(
        &req_int(
            12,
            "textDocument/hover",
            LspParams {
                text_document: Some(LspTextDocumentParam::default()),
                ..LspParams::default()
            },
        ),
        &mut out,
    );
    let _ = srv.handle_message(
        &req_int(
            12,
            "textDocument/hover",
            LspParams {
                text_document: Some(only_uri.clone()),
                ..LspParams::default()
            },
        ),
        &mut out,
    );
    let _ = srv.handle_message(
        &req_int(
            12,
            "textDocument/hover",
            LspParams {
                text_document: Some(only_uri.clone()),
                position: Some(LspPartialPosition::default()),
                ..LspParams::default()
            },
        ),
        &mut out,
    );
    let _ = srv.handle_message(
        &req_int(
            13,
            "textDocument/definition",
            LspParams {
                text_document: Some(only_uri),
                position: Some(LspPartialPosition {
                    line: Some(0),
                    character: None,
                }),
                ..LspParams::default()
            },
        ),
        &mut out,
    );
    ensure(
        read_lsp_frame_as::<LspOutboundFrame>(&mut FailingBufReader).is_err()
            && read_lsp_frame_as::<LspOutboundFrame>(&mut Cursor::new(
                &b"Content-Length: 5\r\n\r\n{bad}"[..],
            ))
            .is_err()
            && query_hover_and_def(&mut srv, uri_main, 0, 2)
                == (LspResultPayload::Null, LspResultPayload::Null)
            && query_hover_and_def(&mut srv, "file:///unknown.R", 0, 0)
                == (LspResultPayload::Null, LspResultPayload::Null)
            && query_hover_and_def(&mut srv, uri_lex, 0, 0)
                == (LspResultPayload::Null, LspResultPayload::Null),
        "comment, unknown URI, and lex-error hover/def return Null",
    )
}

/// Verifies `textDocument/hover` and `textDocument/definition` across every `BindingOrigin`.
#[test]
fn lsp_hover_and_definition_cover_all_binding_origins() -> RookResult<()> {
    let uri_main = "file:///workspace/analysis.R";
    let mut srv = LspServer::new(false);
    let mut out = Vec::new();
    let _ = srv.handle_message(&doc_open_req(uri_main, LSP_MAIN_SAMPLE_R), &mut out);

    let (lit_h, lit_d) = query_hover_and_def(&mut srv, uri_main, 1, 10);
    let (op_h, op_d) = query_hover_and_def(&mut srv, uri_main, 1, 6);
    let (lhs_h, lhs_d) = query_hover_and_def(&mut srv, uri_main, 1, 1);
    let (right_h, right_d) = query_hover_and_def(&mut srv, uri_main, 4, 29);
    let (par_h, par_d) = query_hover_and_def(&mut srv, uri_main, 4, 12);
    let (loc_h, loc_d) = query_hover_and_def(&mut srv, uri_main, 9, 3);
    let (lp_h, lp_d) = query_hover_and_def(&mut srv, uri_main, 7, 22);
    let (bs_h, bs_d) = query_hover_and_def(&mut srv, uri_main, 11, 8);
    let (fn_h, fn_d) = query_hover_and_def(&mut srv, uri_main, 11, 12);
    let (im_h, im_d) = query_hover_and_def(&mut srv, uri_main, 11, 32);
    let (repl_h, repl_d) = query_hover_and_def(&mut srv, uri_main, 14, 15);
    ensure(
        hover_contains(&lit_h, "Expression Lattice")
            && lit_d == LspResultPayload::Null
            && hover_contains(&op_h, ".GlobalEnv variable")
            && def_start_line(&op_d) == Some(1)
            && hover_contains(&lhs_h, "g_val")
            && def_start_line(&lhs_d) == Some(1)
            && hover_contains(&right_h, "r_val")
            && def_start_line(&right_d) == Some(2)
            && hover_contains(&par_h, "formal parameter")
            && hover_contains(&par_h, "dynamic")
            && def_start_line(&par_d) == Some(3)
            && hover_contains(&loc_h, "local variable")
            && def_start_line(&loc_d) == Some(4)
            && hover_contains(&lp_h, "for-loop induction variable")
            && def_start_line(&lp_d) == Some(6)
            && hover_contains(&bs_h, "base builtin")
            && bs_d == LspResultPayload::Null
            && hover_contains(&fn_h, "callable")
            && def_start_line(&fn_d) == Some(3)
            && hover_contains(&im_h, "imported from package:stats")
            && im_d == LspResultPayload::Null
            && hover_contains(&repl_h, "Expression Lattice")
            && def_start_line(&repl_d).is_some(),
        "all hover and definition origins verified",
    )
}

/// Issues a `textDocument/signatureHelp` request and returns its [`LspResultPayload`].
///
/// # Arguments
/// * `srv` - Mutable [`LspServer`].
/// * `uri` - Document `URI`.
/// * `line` - Zero-based line index.
/// * `ch` - Zero-based UTF-16 column.
///
/// # Returns
/// Returned [`LspResultPayload`].
fn query_sig(srv: &mut LspServer, uri: &str, line: u32, ch: u32) -> LspResultPayload {
    let mut s_out = Vec::new();
    let _ = srv.handle_message(
        &req_int(30, "textDocument/signatureHelp", pos_params(uri, line, ch)),
        &mut s_out,
    );
    match s_out.first() {
        Some(LspOutboundFrame::Response { result, .. }) => result.clone(),
        _ => LspResultPayload::Null,
    }
}

/// Verifies `textDocument/completion` across all 7 `CompletionKind`s and document-local `ScopeGraph` bindings.
#[test]
fn lsp_completion_covers_all_seven_kinds_and_scope_bindings() -> RookResult<()> {
    let mut srv = LspServer::new(false);
    ensure(
        srv.seed_completion_session("1L + \"bad\"").is_err(),
        "seed error propagation",
    )?;
    srv.seed_completion_session(
        r#"
        lst_obj <- list(alpha_col = 1L, beta_col = 2L)
        setClass("LspPt", slots = c(slot_x = "numeric"))
        pt_obj <- new("LspPt", slot_x = 3.5)
        writeLines("a,b", "demo_lsp.csv")
        "#,
    )?;
    let (uri_comp, uri_lex) = ("file:///workspace/comp.R", "file:///workspace/lex_err.R");
    let comp_src = concat!(
        "user.fun_1 <- function(u_arg) u_arg\nuser_num <- 1L\nmean <- function(x) x\n",
        "user\nstats::rn\nstats:::rn\nlst_obj$al\npt_obj@sl\nseq(fr\nmea\n",
    );
    let mut out = Vec::new();
    let _ = srv.handle_message(&doc_open_req(uri_comp, comp_src), &mut out);
    let _ = srv.handle_message(
        &doc_open_req(uri_lex, "x <- \"unterminated\nrnorm(10L, "),
        &mut out,
    );
    for (line_no, expected_label) in [
        (3_u32, "user.fun_1"),
        (3_u32, "user_num"),
        (4_u32, "rnorm"),
        (5_u32, "rnorm"),
        (6_u32, "alpha_col"),
        (7_u32, "slot_x"),
        (8_u32, "from = "),
        (9_u32, "mean"),
    ] {
        out.clear();
        let _ = srv.handle_message(
            &req_int(
                20,
                "textDocument/completion",
                pos_params(uri_comp, line_no, 20),
            ),
            &mut out,
        );
        ensure(
            matches!(out.first(), Some(LspOutboundFrame::Response { result: LspResultPayload::Completion(items), .. }) if items.iter().any(|i| i.label == expected_label)),
            expected_label,
        )?;
    }
    let _ = srv.handle_message(
        &doc_change_req(uri_comp, "user.fun_1 <- 1L\nuser.f"),
        &mut out,
    );
    let _ = srv.handle_message(
        &req_int(20, "textDocument/completion", pos_params(uri_comp, 1, 6)),
        &mut out,
    );
    let _ = srv.handle_message(&doc_change_req(uri_comp, "\"demo_"), &mut out);
    out.clear();
    let _ = srv.handle_message(
        &req_int(20, "textDocument/completion", pos_params(uri_comp, 0, 6)),
        &mut out,
    );
    let has_csv = matches!(out.first(), Some(LspOutboundFrame::Response { result: LspResultPayload::Completion(items), .. }) if items.iter().any(|i| i.label == "demo_lsp.csv"));
    let _ = srv.handle_message(
        &req_int(21, "textDocument/completion", LspParams::default()),
        &mut out,
    );
    let _ = srv.handle_message(
        &req_int(
            22,
            "textDocument/completion",
            pos_params("file:///missing.R", 0, 0),
        ),
        &mut out,
    );
    let _ = srv.handle_message(
        &req_int(23, "textDocument/completion", pos_params(uri_lex, 1, 5)),
        &mut out,
    );
    ensure(has_csv, "FilePath completion demo_lsp.csv")
}

/// Verifies `textDocument/signatureHelp` across user lambdas, builtins, lex-error buffers, and negative contexts.
#[test]
fn lsp_signature_help_covers_lambdas_builtins_and_negative_contexts() -> RookResult<()> {
    let mut srv = LspServer::new(false);
    let (uri_sig, uri_lex) = ("file:///workspace/sig.R", "file:///workspace/lex_err.R");
    let mut out = Vec::new();
    let _ = srv.handle_message(
        &doc_open_req(uri_lex, "x <- \"unterminated\nrnorm(10L, "),
        &mut out,
    );
    let sig_src = "my.sig_fn <- function(first_p, ..., ..1) first_p\nmy.sig_fn(\"a,b\", f(1, 2), c[1, 2], {2}, \n";
    let _ = srv.handle_message(&doc_open_req(uri_sig, sig_src), &mut out);
    ensure(
        matches!(query_sig(&mut srv, uri_sig, 1, 45), LspResultPayload::SignatureHelp(sh) if sh.active_parameter == 2 && sh.signatures.first().is_some_and(|s| s.label == "my.sig_fn(first_p, ..., ..1)")),
        "user lambda signatureHelp",
    )?;
    let _ = srv.handle_message(&doc_change_req(uri_sig, "rnorm(10L, "), &mut out);
    ensure(
        matches!(query_sig(&mut srv, uri_sig, 0, 11), LspResultPayload::SignatureHelp(sh) if sh.active_parameter == 1 && sh.signatures.first().is_some_and(|s| s.label == "rnorm(n, mean, sd)"))
            && matches!(query_sig(&mut srv, uri_lex, 1, 11), LspResultPayload::SignatureHelp(sh) if sh.signatures.first().is_some_and(|s| s.label == "rnorm(n, mean, sd)")),
        "builtin rnorm signatureHelp with and without sema",
    )?;
    for neg in [
        "x <- 1L",
        "unknown_callee(1L, ",
        "arr[1L",
        "{ 1L",
        "(1L + ",
        "arr[(1L",
        "{ (1L",
    ] {
        let _ = srv.handle_message(&doc_change_req(uri_sig, neg), &mut out);
        ensure(
            query_sig(&mut srv, uri_sig, 0, 30) == LspResultPayload::Null,
            neg,
        )?;
    }
    let _ = srv.handle_message(
        &req_int(31, "textDocument/signatureHelp", LspParams::default()),
        &mut out,
    );
    ensure(
        query_sig(&mut srv, "file:///missing.R", 0, 0) == LspResultPayload::Null,
        "missing URI sig",
    )
}

/// Verifies `textDocument/formatting`, `--strict-r46`, `didClose`, `-32601` error frames, `shutdown`, and `exit`.
#[test]
fn lsp_formatting_strict_r46_unknown_methods_and_cli_loop_succeed() -> RookResult<()> {
    let uri_fmt = "file:///workspace/fmt.R";
    let fmt_doc_param = LspParams {
        text_document: Some(LspTextDocumentParam {
            uri: Some(uri_fmt.to_owned()),
            text: None,
        }),
        ..LspParams::default()
    };
    let cli_frames = encode_frames(&[
        req_int(
            1,
            "initialize",
            LspParams {
                initialization_options: Some(LspInitOptions {
                    strict_r46: Some(true),
                }),
                ..LspParams::default()
            },
        ),
        doc_open_req(uri_fmt, "x<-1:length(y)"),
        req_int(2, "textDocument/formatting", fmt_doc_param.clone()),
        doc_change_req(uri_fmt, "x <- 1L + 2L\n"),
        req_int(3, "textDocument/formatting", fmt_doc_param.clone()),
        doc_change_req(uri_fmt, "x <- ("),
        req_int(4, "textDocument/formatting", fmt_doc_param.clone()),
        req_int(5, "textDocument/formatting", LspParams::default()),
        req_int(
            6,
            "textDocument/formatting",
            LspParams {
                text_document: Some(LspTextDocumentParam {
                    uri: Some("file:///unknown.R".to_owned()),
                    text: None,
                }),
                ..LspParams::default()
            },
        ),
        notif("textDocument/didClose", fmt_doc_param),
        req_str(
            "bad-method-7",
            "workspace/nonExistentMethod",
            LspParams::default(),
        ),
        req_int(8, "shutdown", LspParams::default()),
        notif("exit", LspParams::default()),
    ])?;

    let clang = ClangToolDriver::default();
    let mut cli_in = Cursor::new(cli_frames);
    let mut cli_out = Vec::new();
    run_rook_cli(
        &[
            "rook".to_owned(),
            "lsp".to_owned(),
            "--strict-r46".to_owned(),
        ],
        &clang,
        None,
        &mut cli_in,
        &mut cli_out,
    )?;

    let responses = decode_all_frames(&cli_out)?;
    let saw_strict_e1003 = responses.iter().any(|f| {
        matches!(f, LspOutboundFrame::Notification(n)
            if n.params.diagnostics.iter().any(|d| d.severity == 1 && d.code == "E1003"))
    });
    let saw_fmt_edit = responses.iter().any(|f| {
        matches!(f, LspOutboundFrame::Response { result: LspResultPayload::Formatting(edits), .. }
            if edits.first().is_some_and(|e| e.new_text == "x <- 1:length(y)\n"))
    });
    let saw_method_not_found = responses.iter().any(|f| {
        matches!(f, LspOutboundFrame::ErrorResponse { id: LspId::Str(s), error, .. }
            if s == "bad-method-7" && error.code == -32601 && error.message.contains("Method not found"))
    });
    ensure(
        saw_strict_e1003 && saw_fmt_edit && saw_method_not_found,
        "strict E1003, TextEdit formatting, and -32601 string-ID error verified",
    )?;

    let mut srv = LspServer::new(false);
    let mut out = Vec::new();
    ensure(!srv.is_shutdown_requested(), "not yet shut down")?;
    let _ = srv.handle_message(&req_int(99, "shutdown", LspParams::default()), &mut out);
    ensure(
        srv.is_shutdown_requested()
            && !srv.handle_message(&notif("exit", LspParams::default()), &mut out),
        "shutdown state and exit return value",
    )
}
