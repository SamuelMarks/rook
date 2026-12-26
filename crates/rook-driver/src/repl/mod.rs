// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-line parser-aware interactive REPL, ANSI line editor, history, and `Tab` completion (`rook-driver::repl`).
//!
//! Upgrades `rook repl` to an R 4.6 interactive shell with hexagonal [`TtyLinePort`] adapters,
//! delimiter-aware `+ ` continuation, `.Renviron` / `.Rprofile` / `.First()` / `.Last()` lifecycle,
//! persistent `.rook_history`, and context-sensitive `Tab` completion.

/// Context-sensitive R 4.6 `Tab` completion engine and shared prefix helpers.
///
mod completion_history;
/// Hexagonal [`TtyLinePort`] adapters and raw ANSI/VT100 terminal line editor.
///
mod line_editor;

pub(crate) use completion_history::known_builtin_formals;
pub use completion_history::{
    CompletionItem, CompletionKind, complete_r_line, shared_insert_prefix,
};
pub use line_editor::{
    BufReadTtyAdapter, InMemoryTtyAdapter, RawAnsiTtyEditor, ScriptedTtyEvent, TtyLinePort,
    TtyReadOutcome,
};

use crate::cli::ReplInitOptions;
use crate::pipeline::jit_prepare_r_module;
use completion_history::peek_eager_binding;
use rook_ast::AstArena;
use rook_codegen::{CodegenContext, JitEngine, OptLevel};
use rook_core::FileId;
use rook_error::{RookError, RookResult, render_diagnostic};
use rook_eval::{RSession, value::RVal};
use rook_lexer::lex_source;
use rook_parser::parse_tokens_with_arena;
use rook_rt::RtHeap;
use rook_source::{SourceMap, SymbolInterner};
use std::io::{BufRead, Write};

/// Default history filename persisted in `VfsPort` across interactive sessions.
pub const DEFAULT_HISTORY_FILE: &str = ".rook_history";

/// Classification of an interactive REPL buffer after lexing and error-recovering parsing.
#[derive(Debug)]
pub enum ReplCompleteness {
    /// Buffer contains only whitespace and/or `#` comments.
    Empty,
    /// Buffer forms one or more syntactically complete R statements ready to evaluate.
    Complete,
    /// Buffer ended mid-string, mid-delimiter, or after a trailing operator (`+ ` prompt).
    Incomplete,
    /// Buffer contains a definite non-EOF lexical or syntax error.
    DefiniteError(
        /// First definite lexical or syntax diagnostic.
        RookError,
    ),
}

/// Classifies whether `source` is empty, complete, incomplete (`+ `), or a definite syntax error.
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

/// Parses R `.Renviron` `KEY=VALUE` lines, ignoring blank lines and `#` comments.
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

/// Bundled session, JIT, runtime heap, and source-map state for REPL snippet evaluation.
struct ReplExecCtx<'a> {
    /// Session [`SourceMap`].
    smap: SourceMap,
    /// Session [`JitEngine`].
    jit: JitEngine,
    /// Companion [`RtHeap`].
    heap: RtHeap,
    /// Active [`RSession`].
    session: &'a mut RSession,
}

impl ReplExecCtx<'_> {
    /// Evaluates `func_name()` when `func_name` is bound to a callable in `.GlobalEnv`.
    ///
    /// # Arguments
    /// * `func_name` - Lifecycle hook symbol (`".First"` or `".Last"`).
    /// * `out_writer` - Output stream receiving printed results or diagnostics.
    ///
    /// # Returns
    /// `Ok(())` once any output has been written.
    ///
    /// # Errors
    /// Propagates output stream [`RookError::Io`] errors.
    fn invoke_global_hook(
        &mut self,
        func_name: &str,
        out_writer: &mut dyn Write,
    ) -> RookResult<()> {
        let is_callable = peek_eager_binding(&self.session.vm, func_name)
            .is_some_and(|v| matches!(v, RVal::Closure(_) | RVal::Builtin(_)));
        if !is_callable {
            return Ok(());
        }
        let call_src = format!("{func_name}()\n");
        let res = self
            .smap
            .add_virtual_file(format!("<hook:{func_name}>"), call_src.clone())
            .and_then(|fid| self.session.eval_source(fid, &call_src));
        match res {
            Ok(_) => {
                let stdout = self.session.take_stdout();
                out_writer
                    .write_all(stdout.as_bytes())
                    .map_err(RookError::from)
            }
            Err(err) => {
                let diag = render_diagnostic(&err, &self.smap);
                out_writer
                    .write_all(diag.as_bytes())
                    .map_err(RookError::from)
            }
        }
    }

    /// Evaluates a complete REPL snippet, updates `.Last.value`, and writes output or diagnostics.
    ///
    /// # Arguments
    /// * `vname` - Virtual file name (`"<repl:N>"`).
    /// * `snippet` - Complete R source snippet.
    /// * `out_writer` - Output stream.
    ///
    /// # Returns
    /// `Ok(())` on stream write completion.
    ///
    /// # Errors
    /// Propagates output stream [`RookError::Io`] or source-map capacity errors.
    fn eval_and_write(
        &mut self,
        vname: String,
        snippet: &str,
        out_writer: &mut dyn Write,
    ) -> RookResult<()> {
        let eval_res = self
            .smap
            .add_virtual_file(vname, snippet.to_owned())
            .and_then(|file_id| {
                jit_prepare_r_module(
                    file_id,
                    snippet,
                    &mut self.jit,
                    &mut self.heap,
                    self.session,
                )
                .and_then(|()| self.session.eval_source(file_id, snippet))
            });
        match eval_res {
            Ok(out) => {
                self.session.set_last_value(out.value);
                let stdout = self.session.take_stdout();
                out_writer
                    .write_all(stdout.as_bytes())
                    .map_err(RookError::from)
            }
            Err(err) => {
                let diag = render_diagnostic(&err, &self.smap);
                out_writer
                    .write_all(diag.as_bytes())
                    .map_err(RookError::from)
            }
        }
    }
}

/// Loads `.Renviron`, `.rook_history`, `.Rprofile`, and `.First()` into `ctx` and `tty`.
///
/// # Arguments
/// * `init_opts` - Startup flags (`--vanilla`, `--no-init-file`, `--no-environ`).
/// * `ctx` - Mutable [`ReplExecCtx`].
/// * `tty` - Terminal line port receiving restored history.
/// * `out_writer` - Output stream for `.Rprofile` and `.First()` stdout/diagnostics.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates output stream [`RookError::Io`] errors.
fn run_repl_startup(
    init_opts: ReplInitOptions,
    ctx: &mut ReplExecCtx<'_>,
    tty: &mut dyn TtyLinePort,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let home = ctx.session.vm.io_host.vfs.home_dir();
    if !init_opts.no_environ {
        for path in [format!("{home}/.Renviron"), ".Renviron".to_owned()] {
            if let Ok(bytes) = ctx.session.vm.io_host.vfs.read_file(&path) {
                let text = String::from_utf8_lossy(&bytes);
                for (k, v) in parse_renviron_text(&text) {
                    ctx.session.vm.io_host.env.set_env(&k, &v);
                }
            }
        }
    }
    if !init_opts.no_history
        && let Ok(bytes) = ctx.session.vm.io_host.vfs.read_file(DEFAULT_HISTORY_FILE)
    {
        let entries: Vec<String> = String::from_utf8_lossy(&bytes)
            .lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect();
        ctx.session.vm.command_history.clone_from(&entries);
        tty.set_history_entries(entries);
    }
    if !init_opts.no_init_file {
        for path in [".Rprofile".to_owned(), format!("{home}/.Rprofile")] {
            if let Ok(bytes) = ctx.session.vm.io_host.vfs.read_file(&path) {
                let src = String::from_utf8_lossy(&bytes).into_owned();
                ctx.eval_and_write(path, &src, out_writer)?;
                break;
            }
        }
    }
    ctx.invoke_global_hook(".First", out_writer)
}

/// Runs an interactive multi-line R 4.6 REPL session over a [`BufRead`] input stream.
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

/// Runs an interactive multi-line R 4.6 REPL session over a hexagonal [`TtyLinePort`].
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
pub fn run_repl_with_port(
    opt_level: OptLevel,
    init_opts: ReplInitOptions,
    session: &mut RSession,
    tty: &mut dyn TtyLinePort,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let mut ctx = ReplExecCtx {
        smap: SourceMap::new(),
        jit: JitEngine::new(CodegenContext::host(opt_level)),
        heap: RtHeap::default(),
        session,
    };
    run_repl_startup(init_opts, &mut ctx, tty, out_writer)?;

    let mut pending_buf = String::new();
    let mut stmt_no: u64 = 0;

    loop {
        let prompt = if pending_buf.is_empty() {
            "rook> "
        } else {
            "+ "
        };
        match tty.read_repl_line(prompt, ctx.session, out_writer)? {
            TtyReadOutcome::Interrupt => pending_buf.clear(),
            TtyReadOutcome::Eof => {
                writeln!(out_writer).map_err(RookError::from)?;
                if !pending_buf.trim().is_empty() {
                    stmt_no = stmt_no.saturating_add(1);
                    let unfinished = core::mem::take(&mut pending_buf);
                    ctx.eval_and_write(format!("<repl:{stmt_no}>"), &unfinished, out_writer)?;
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
                    ReplCompleteness::Empty => pending_buf.clear(),
                    ReplCompleteness::Incomplete => {}
                    ReplCompleteness::Complete | ReplCompleteness::DefiniteError(_) => {
                        let snippet = core::mem::take(&mut pending_buf);
                        let hist_entry = snippet.trim().to_owned();
                        tty.record_history(&hist_entry);
                        ctx.session.vm.command_history.push(hist_entry);
                        stmt_no = stmt_no.saturating_add(1);
                        ctx.eval_and_write(format!("<repl:{stmt_no}>"), &snippet, out_writer)?;
                    }
                }
            }
        }
    }

    ctx.invoke_global_hook(".Last", out_writer)?;
    if !init_opts.no_history && !ctx.session.vm.command_history.is_empty() {
        let mut body = ctx.session.vm.command_history.join("\n");
        body.push('\n');
        let _ = ctx
            .session
            .vm
            .io_host
            .vfs
            .write_file(DEFAULT_HISTORY_FILE, body.as_bytes(), false);
    }
    ctx.session.shutdown();
    Ok(())
}
