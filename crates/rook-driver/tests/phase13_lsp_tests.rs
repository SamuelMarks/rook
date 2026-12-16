// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive end-to-end and 100%-branch-coverage tests for Phase 13.4 (`rook lsp`).

use rook_codegen::ClangToolDriver;
use rook_core::{BytePos, FileId, Span};
use rook_driver::{
    LspPosition, LspRange, LspServer, RookCommand, byte_offset_to_lsp_pos, compute_line_starts,
    lsp_pos_to_byte_offset, parse_rook_args, read_lsp_frame, rook_error_to_lsp_diagnostic,
    run_lsp_server, run_rook_cli, span_to_lsp_range, write_lsp_frame,
};
use rook_error::{DiagnosticCode, RookError, RookResult, ensure};
use serde_json::{Value, json};
use std::io::{self, BufRead, Cursor, Read, Write};

/// Encodes a slice of `JSON-RPC` messages into concatenated `Content-Length` HTTP frames.
///
/// # Arguments
/// * `messages` - Slice of `JSON-RPC` request/notification objects.
///
/// # Returns
/// Framed byte buffer ready to feed into [`run_lsp_server`].
///
/// # Errors
/// Propagates [`RookError`] if frame encoding fails.
fn encode_frames(messages: &[Value]) -> RookResult<Vec<u8>> {
    let mut buf = Vec::new();
    for msg in messages {
        write_lsp_frame(&mut buf, msg)?;
    }
    Ok(buf)
}

/// Decodes all `Content-Length` HTTP frames emitted into `raw_out`.
///
/// # Arguments
/// * `raw_out` - Raw output bytes written by the `LSP` server.
///
/// # Returns
/// Ordered vector of decoded `JSON-RPC` objects.
///
/// # Errors
/// Propagates [`RookError`] if frame decoding fails.
fn decode_all_frames(raw_out: &[u8]) -> RookResult<Vec<Value>> {
    let mut cursor = Cursor::new(raw_out);
    let mut frames = Vec::new();
    while let Some(val) = read_lsp_frame(&mut cursor)? {
        frames.push(val);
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

/// Verifies `CLI` parsing, `Content-Length` HTTP framing, `E1604` protocol errors, and UTF-16 position helpers.
#[test]
#[allow(clippy::too_many_lines)]
fn cli_framing_errors_and_utf16_positions_cover_all_branches() -> RookResult<()> {
    // 1. CLI subcommand parsing (`rook lsp`, `--strict-r46`, `--stdio`, and invalid flag rejection)
    let cmd_default = parse_rook_args(&["rook".to_owned(), "lsp".to_owned()])?;
    ensure(
        cmd_default == RookCommand::Lsp { strict_r46: false },
        "default rook lsp",
    )?;
    let cmd_strict = parse_rook_args(&[
        "rook".to_owned(),
        "lsp".to_owned(),
        "--strict-r46".to_owned(),
        "--stdio".to_owned(),
    ])?;
    ensure(
        cmd_strict == RookCommand::Lsp { strict_r46: true },
        "strict rook lsp",
    )?;
    ensure(
        parse_rook_args(&["rook".to_owned(), "lsp".to_owned(), "--bad".to_owned()]).is_err(),
        "invalid rook lsp flag must fail",
    )?;

    // 2. UTF-16 <-> UTF-8 offset helpers (multi-byte UTF-8, surrogate pair emoji, CRLF, out-of-bounds line)
    let sample = "x <- \"α😀\"\r\ny <- 2L\n";
    let starts = compute_line_starts(sample);
    ensure(starts.len() == 3, "expected 3 line starts")?;
    let emoji_end_off = sample.find("\"\r\n").unwrap_or(0);
    let pos_after_emoji = byte_offset_to_lsp_pos(sample, &starts, emoji_end_off);
    // `x <- "` (6) + `α` (1 UTF-16) + `😀` (2 UTF-16) = 9 UTF-16 units
    ensure(
        pos_after_emoji
            == LspPosition {
                line: 0,
                character: 9,
            },
        "UTF-16 column after surrogate-pair emoji",
    )?;
    ensure(
        lsp_pos_to_byte_offset(sample, &starts, pos_after_emoji) == emoji_end_off,
        "round-trip byte offset after emoji",
    )?;
    ensure(
        lsp_pos_to_byte_offset(
            sample,
            &starts,
            LspPosition {
                line: 0,
                character: 999,
            },
        ) == sample.find("\r\n").unwrap_or(0),
        "clamped column at CRLF line end",
    )?;
    ensure(
        lsp_pos_to_byte_offset(
            sample,
            &starts,
            LspPosition {
                line: 99,
                character: 0,
            },
        ) == sample.len(),
        "out-of-bounds line clamps to text.len()",
    )?;
    let sp = Span::try_new(FileId::MIN, BytePos::new(0), BytePos::new(1))?;
    let rng = span_to_lsp_range(sample, &starts, sp);
    ensure(rng.start == LspPosition::ZERO, "span start at 0,0")?;

    // Non-spanned RookError diagnostic fallback (`LspRange::ZERO`)
    let proto_err = RookError::LspProtocolError {
        message: "bad frame".to_owned(),
    };
    let diag_val = rook_error_to_lsp_diagnostic(&proto_err, sample, &starts, 1);
    ensure(
        diag_val.get("code").and_then(Value::as_str) == Some("E1604"),
        "E1604 diagnostic code",
    )?;
    ensure(
        LspRange::ZERO.to_json() == diag_val.get("range").cloned().unwrap_or(Value::Null),
        "non-spanned error uses LspRange::ZERO",
    )?;

    // 3. Framing happy path with extra `Content-Type` header + clean EOF
    let raw_with_ct =
        b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: 36\r\n\r\n{\"jsonrpc\":\"2.0\",\"method\":\"unknown\"}";
    let mut cur = Cursor::new(&raw_with_ct[..]);
    let parsed = read_lsp_frame(&mut cur)?;
    ensure(parsed.is_some(), "frame with Content-Type parsed")?;
    ensure(
        read_lsp_frame(&mut cur)?.is_none(),
        "clean EOF returns None",
    )?;

    // Clean EOF in `run_lsp_server` (without `exit` notification)
    let mut eof_out = Vec::new();
    run_lsp_server(false, &mut Cursor::new(&raw_with_ct[..]), &mut eof_out)?;
    ensure(eof_out.is_empty(), "unknown notification emits no response")?;

    // 4. All `E1604` `LspProtocolError` framing error branches + I/O stream failures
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

    let mut fail_reader = FailingBufReader;
    ensure(
        read_lsp_frame(&mut fail_reader).is_err(),
        "reader I/O error",
    )?;

    let init_bytes = encode_frames(&[json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    })])?;
    let mut fail_write = FailingLspWriter {
        fail_on_write: true,
    };
    ensure(
        run_lsp_server(false, &mut Cursor::new(&init_bytes), &mut fail_write).is_err(),
        "writer write_all I/O error",
    )?;
    let mut fail_flush = FailingLspWriter {
        fail_on_write: false,
    };
    ensure(
        run_lsp_server(false, &mut Cursor::new(&init_bytes), &mut fail_flush).is_err(),
        "writer flush I/O error",
    )?;
    ensure(
        run_lsp_server(
            false,
            &mut Cursor::new(&b"MalformedHeader\r\n\r\n"[..]),
            &mut Vec::new(),
        )
        .is_err(),
        "run_lsp_server propagates read_lsp_frame E1604 error",
    )?;

    Ok(())
}

/// Verifies full `rook lsp` end-to-end `JSON-RPC` session across diagnostics, formatting, hover,
/// go-to-definition, completion, signature help, and `run_rook_cli` dispatch.
#[test]
#[allow(clippy::too_many_lines)]
fn full_lsp_capabilities_diagnostics_hover_definition_completion_and_signature_help()
-> RookResult<()> {
    let uri_main = "file:///workspace/analysis.R";
    let uri_lex_err = "file:///workspace/lex_err.R";
    let uri_sema_err = "file:///workspace/sema_err.R";
    let uri_recover = "file:///workspace/recover.R";

    let main_src = concat!(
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

    let mut server = LspServer::new(false);
    ensure(
        server.seed_completion_session("1L + \"bad\"").is_err(),
        "seed_completion_session propagates R runtime errors",
    )?;
    server.seed_completion_session(
        r#"
        lst_obj <- list(alpha_col = 1L, beta_col = 2L)
        setClass("LspPt", slots = c(slot_x = "numeric"))
        pt_obj <- new("LspPt", slot_x = 3.5)
        writeLines("a,b", "demo_lsp.csv")
        "#,
    )?;

    let mut out = Vec::new();

    // 1. `initialize` without `initializationOptions`, then with `strictR46: false`, notifications
    ensure(
        server.handle_message(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            &mut out,
        ),
        "initialize 1",
    )?;
    ensure(
        server.handle_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "initialize",
                "params": { "initializationOptions": { "strictR46": false } }
            }),
            &mut out,
        ),
        "initialize 2",
    )?;
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "method": "initialized"}),
        &mut out,
    );
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": 99}}),
        &mut out,
    );
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "method": "$/setTrace", "params": {"value": "off"}}),
        &mut out,
    );

    // Malformed notification payloads (missing required fields) are safely ignored
    for malformed in [
        json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {}}}),
        json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": uri_main}}}),
        json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": uri_main}, "contentChanges": []}}),
        json!({"jsonrpc": "2.0", "method": "textDocument/didClose", "params": {}}),
    ] {
        let _ = server.handle_message(&malformed, &mut out);
    }

    // 2. Open `main_src` (Warning severity = 2 for `1:length(res)`), `lex_err`, `sema_err`, and `recover`
    out.clear();
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri_main, "languageId": "r", "version": 1, "text": main_src }
            }
        }),
        &mut out,
    );
    ensure(
        out.first()
            .and_then(|f| f.get("params"))
            .and_then(|p| p.get("diagnostics"))
            .and_then(Value::as_array)
            .and_then(|d| d.first())
            .and_then(|d0| d0.get("severity"))
            .and_then(Value::as_u64)
            == Some(2),
        "non-strict R46 lint must emit Warning severity 2",
    )?;

    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri_lex_err, "text": "x <- \"unterminated\nrnorm(10L, " }
            }
        }),
        &mut out,
    );
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri_sema_err, "text": "1(x) <- 2L" }
            }
        }),
        &mut out,
    );
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri_recover, "text": "a <- (1L +\nb <- 2L\n" }
            }
        }),
        &mut out,
    );

    // 3. `textDocument/hover` & `textDocument/definition` across every `BindingOrigin`, `BindingCategory`, literal, comment, and missing doc!
    let query_pair = |srv: &mut LspServer, uri: &str, line: u32, ch: u32| -> (Value, Value) {
        let mut q_out = Vec::new();
        let pos_params = json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": ch }
        });
        let _ = srv.handle_message(
            &json!({"jsonrpc": "2.0", "id": 10, "method": "textDocument/hover", "params": pos_params}),
            &mut q_out,
        );
        let _ = srv.handle_message(
            &json!({"jsonrpc": "2.0", "id": 11, "method": "textDocument/definition", "params": pos_params}),
            &mut q_out,
        );
        let hov = q_out
            .first()
            .and_then(|v| v.get("result"))
            .cloned()
            .unwrap_or(Value::Null);
        let def = q_out
            .get(1)
            .and_then(|v| v.get("result"))
            .cloned()
            .unwrap_or(Value::Null);
        (hov, def)
    };

    // Comment line (line 0), unknown URI, `sema == None` URI, and malformed params
    ensure(
        query_pair(&mut server, uri_main, 0, 2) == (Value::Null, Value::Null),
        "comment line hover/def is null",
    )?;
    ensure(
        query_pair(&mut server, "file:///unknown.R", 0, 0) == (Value::Null, Value::Null),
        "unknown URI hover/def is null",
    )?;
    ensure(
        query_pair(&mut server, uri_lex_err, 0, 0) == (Value::Null, Value::Null),
        "sema==None hover/def is null",
    )?;
    out.clear();
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "id": 12, "method": "textDocument/hover", "params": {}}),
        &mut out,
    );
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "id": 12, "method": "textDocument/hover", "params": {"textDocument": {"uri": uri_main}, "position": {}}}),
        &mut out,
    );
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "id": 13, "method": "textDocument/definition", "params": {"textDocument": {"uri": uri_main}, "position": {"line": 0}}}),
        &mut out,
    );

    // Pure literal `10L` on line 1 (`g_val <- 10L`, col 10) -> hover has Expression Lattice only, def is Null
    let (lit_hov, lit_def) = query_pair(&mut server, uri_main, 1, 10);
    ensure(
        lit_hov.to_string().contains("Expression Lattice") && lit_def.is_null(),
        "literal hover/def",
    )?;

    // Assignment operator `<-` itself on line 1 (`g_val <- 10L`, col 6) + LHS `g_val` (col 1) + rightward `r_val` use on line 4 (col 29)
    let (op_hov, op_def) = query_pair(&mut server, uri_main, 1, 6);
    ensure(
        op_hov.to_string().contains(".GlobalEnv variable") && !op_def.is_null(),
        "assign operator hover/def",
    )?;
    let (lhs_hov, lhs_def) = query_pair(&mut server, uri_main, 1, 1);
    ensure(
        lhs_hov.to_string().contains("g_val") && !lhs_def.is_null(),
        "LHS target hover/def",
    )?;
    let (rval_hov, rval_def) = query_pair(&mut server, uri_main, 4, 29);
    ensure(
        rval_hov.to_string().contains("r_val")
            && rval_def
                .get("range")
                .and_then(|r| r.get("start"))
                .and_then(|s| s.get("line"))
                .and_then(Value::as_u64)
                == Some(2),
        "rightward assignment `99L -> r_val` definition jumps to line 2",
    )?;

    // Parameter `p_dyn` on line 4 (`loc_v <- p_dyn + ...`, col 12) -> formal parameter (`dynamic`), jumps to line 3
    let (param_hov, param_def) = query_pair(&mut server, uri_main, 4, 12);
    ensure(
        param_hov.to_string().contains("formal parameter")
            && param_hov.to_string().contains("dynamic")
            && param_def
                .get("range")
                .and_then(|r| r.get("start"))
                .and_then(|s| s.get("line"))
                .and_then(Value::as_u64)
                == Some(3),
        "parameter hover/def",
    )?;

    // LocalVar `loc_v` on line 9 (`  loc_v`, col 3) -> local variable, jumps to line 4
    let (loc_hov, loc_def) = query_pair(&mut server, uri_main, 9, 3);
    ensure(
        loc_hov.to_string().contains("local variable") && !loc_def.is_null(),
        "local variable hover/def",
    )?;

    // LoopVar `iv` on line 7 (`    loc_v <- loc_v + iv`, col 22) -> for-loop induction variable, jumps to line 6
    let (loop_hov, loop_def) = query_pair(&mut server, uri_main, 7, 22);
    ensure(
        loop_hov.to_string().contains("for-loop induction variable")
            && loop_def
                .get("range")
                .and_then(|r| r.get("start"))
                .and_then(|s| s.get("line"))
                .and_then(Value::as_u64)
                == Some(6),
        "loop variable hover/def",
    )?;

    // BaseBuiltin `sum` on line 11 (`res <- sum(my_fn(5L)) + length(rnorm(4L))`, col 8) + callable `my_fn` (col 12) + ImportedSymbol `rnorm` (col 32)
    let (base_hov, base_def) = query_pair(&mut server, uri_main, 11, 8);
    ensure(
        base_hov.to_string().contains("base builtin") && base_def.is_null(),
        "base builtin hover/def",
    )?;
    let (fn_hov, fn_def) = query_pair(&mut server, uri_main, 11, 12);
    ensure(
        fn_hov.to_string().contains("callable") && !fn_def.is_null(),
        "user closure hover/def",
    )?;
    let (imp_hov, imp_def) = query_pair(&mut server, uri_main, 11, 32);
    ensure(
        imp_hov.to_string().contains("imported from package:stats") && imp_def.is_null(),
        "imported stats::rnorm hover/def",
    )?;
    // Complex replacement `names(nm_vec) <- "b"` on line 14 (`<-` at col 15) resolves `nm_vec`
    let (rep_hov, rep_def) = query_pair(&mut server, uri_main, 14, 15);
    ensure(
        rep_hov.to_string().contains("Expression Lattice") && !rep_def.is_null(),
        "complex replacement assign hover/def",
    )?;

    // 4. `textDocument/completion` across all 7 `CompletionKind`s + document-local `ScopeGraph` bindings (including dot & duplicate deduplication)
    let uri_comp = "file:///workspace/comp.R";
    let comp_src = concat!(
        "user.fun_1 <- function(u_arg) u_arg\n",
        "user_num <- 1L\n",
        "mean <- function(x) x\n",
        "user\n",
        "stats::rn\n",
        "stats:::rn\n",
        "lst_obj$al\n",
        "pt_obj@sl\n",
        "seq(fr\n",
        "mea\n",
    );
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri_comp, "text": comp_src } }
        }),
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
        let _ = server.handle_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": uri_comp },
                    "position": { "line": line_no, "character": 20 }
                }
            }),
            &mut out,
        );
        let txt = out.first().map_or_default(ToString::to_string);
        ensure(
            txt.contains(expected_label),
            &format!("missing completion '{expected_label}' on line {line_no}: {txt}"),
        )?;
    }
    // Also complete dotted prefix `"user."` so `.take_while(...)` sees `'.'`!
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri_comp, "version": 2 },
                "contentChanges": [{ "text": "user.fun_1 <- 1L\nuser.f" }]
            }
        }),
        &mut out,
    );
    out.clear();
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "textDocument/completion",
            "params": {
                "textDocument": { "uri": uri_comp },
                "position": { "line": 1, "character": 6 }
            }
        }),
        &mut out,
    );
    // Also test open string literal `FilePath` completion (`"demo_`) via `didChange`!
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri_comp, "version": 2 },
                "contentChanges": [{ "text": "\"demo_" }]
            }
        }),
        &mut out,
    );
    out.clear();
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "textDocument/completion",
            "params": {
                "textDocument": { "uri": uri_comp },
                "position": { "line": 0, "character": 6 }
            }
        }),
        &mut out,
    );
    ensure(
        out.first()
            .map_or_default(ToString::to_string)
            .contains("demo_lsp.csv"),
        "missing FilePath completion demo_lsp.csv",
    )?;
    // Completion on malformed params, unknown URI, and `sema == None` URI
    out.clear();
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "id": 21, "method": "textDocument/completion", "params": {}}),
        &mut out,
    );
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "id": 22, "method": "textDocument/completion", "params": {"textDocument": {"uri": "file:///missing.R"}, "position": {"line": 0, "character": 0}}}),
        &mut out,
    );
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "id": 23, "method": "textDocument/completion", "params": {"textDocument": {"uri": uri_lex_err}, "position": {"line": 1, "character": 5}}}),
        &mut out,
    );

    // 5. `textDocument/signatureHelp` across user lambdas (`Named`, `...`, `..1`), builtins, `sema == None`, nested parens/quotes, and negative contexts
    let uri_sig = "file:///workspace/sig.R";
    let sig_src = concat!(
        "my.sig_fn <- function(first_p, ..., ..1) first_p\n",
        "my.sig_fn(\"a,b\", f(1, 2), c[1, 2], {2}, \n",
    );
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri_sig, "text": sig_src } }
        }),
        &mut out,
    );

    let query_sig = |srv: &mut LspServer, uri: &str, line: u32, ch: u32| -> Value {
        let mut s_out = Vec::new();
        let _ = srv.handle_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 30,
                "method": "textDocument/signatureHelp",
                "params": {
                    "textDocument": { "uri": uri },
                    "position": { "line": line, "character": ch }
                }
            }),
            &mut s_out,
        );
        s_out
            .first()
            .and_then(|v| v.get("result"))
            .cloned()
            .unwrap_or(Value::Null)
    };

    let user_sig = query_sig(&mut server, uri_sig, 1, 45);
    ensure(
        user_sig
            .to_string()
            .contains("my.sig_fn(first_p, ..., ..1)")
            && user_sig.get("activeParameter").and_then(Value::as_u64) == Some(2),
        "user lambda signatureHelp clamps activeParameter to 2",
    )?;
    let _ = server.handle_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri_sig, "version": 2 },
                "contentChanges": [{ "text": "rnorm(10L, " }]
            }
        }),
        &mut out,
    );
    let builtin_sig = query_sig(&mut server, uri_sig, 0, 11);
    ensure(
        builtin_sig.to_string().contains("rnorm(n, mean, sd)")
            && builtin_sig.get("activeParameter").and_then(Value::as_u64) == Some(1),
        "builtin rnorm signatureHelp",
    )?;
    let lex_err_sig = query_sig(&mut server, uri_lex_err, 1, 11);
    ensure(
        lex_err_sig.to_string().contains("rnorm(n, mean, sd)"),
        "signatureHelp works even when sema is None",
    )?;
    for neg_snippet in [
        "x <- 1L",
        "unknown_callee(1L, ",
        "arr[1L",
        "{ 1L",
        "(1L + ",
        "arr[(1L",
        "{ (1L",
    ] {
        let _ = server.handle_message(
            &json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": uri_sig, "version": 3 },
                    "contentChanges": [{ "text": neg_snippet }]
                }
            }),
            &mut out,
        );
        ensure(
            query_sig(&mut server, uri_sig, 0, 30).is_null(),
            &format!("expected null signatureHelp for '{neg_snippet}'"),
        )?;
    }
    ensure(
        query_sig(&mut server, "file:///missing.R", 0, 0).is_null(),
        "unknown URI signatureHelp is null",
    )?;
    out.clear();
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "id": 31, "method": "textDocument/signatureHelp", "params": {}}),
        &mut out,
    );

    // 6. `textDocument/formatting`, `didChange`, `didClose`, unknown request `-32601`, `shutdown`, and `exit` via `run_rook_cli`!
    let uri_fmt = "file:///workspace/fmt.R";
    let cli_frames = encode_frames(&[
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "initializationOptions": { "strictR46": true } }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri_fmt, "text": "x<-1:length(y)" } }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/formatting",
            "params": { "textDocument": { "uri": uri_fmt } }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri_fmt, "version": 2 },
                "contentChanges": [{ "text": "x <- 1L + 2L\n" }]
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/formatting",
            "params": { "textDocument": { "uri": uri_fmt } }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri_fmt, "version": 3 },
                "contentChanges": [{ "text": "x <- (" }]
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "textDocument/formatting",
            "params": { "textDocument": { "uri": uri_fmt } }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "textDocument/formatting",
            "params": {}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "textDocument/formatting",
            "params": { "textDocument": { "uri": "file:///unknown.R" } }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": { "textDocument": { "uri": uri_fmt } }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "workspace/nonExistentMethod",
            "params": {}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "shutdown"
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "exit"
        }),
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
    let dump = Value::Array(responses).to_string();
    ensure(
        dump.contains("\"severity\":1") && dump.contains("E1003"),
        "strictR46 elevates E1003 to Error severity 1",
    )?;
    ensure(
        dump.contains("\"newText\":\"x <- 1:length(y)\\n\""),
        "textDocument/formatting emits canonical TextEdit",
    )?;
    ensure(
        dump.contains("-32601") && dump.contains("Method not found"),
        "unknown request returns -32601",
    )?;

    // Also verify `is_shutdown_requested()` getter directly on `server`
    ensure(!server.is_shutdown_requested(), "not yet shut down")?;
    let _ = server.handle_message(
        &json!({"jsonrpc": "2.0", "id": 99, "method": "shutdown"}),
        &mut out,
    );
    ensure(server.is_shutdown_requested(), "shutdown recorded")?;
    ensure(
        !server.handle_message(&json!({"jsonrpc": "2.0", "method": "exit"}), &mut out),
        "exit returns false",
    )?;

    Ok(())
}
