// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 13.1 integration and branch-coverage tests for `rook-driver::repl`,
//! `ReplInitOptions` CLI flags, and `history` / `savehistory` / `loadhistory` / `timestamp`.

use rook_codegen::OptLevel;
use rook_core::FileId;
use rook_driver::{
    BufReadTtyAdapter, CompletionKind, InMemoryTtyAdapter, RawAnsiTtyEditor, ReplCompleteness,
    ReplInitOptions, RookCommand, ScriptedTtyEvent, TtyLinePort, TtyReadOutcome,
    check_repl_completeness, complete_r_line, parse_renviron_text, parse_rook_args,
    repl::shared_insert_prefix, run_repl_with_options, run_repl_with_port,
};
use rook_error::{RookError, RookResult};
use rook_eval::RSession;
use std::io::{self, BufRead, Cursor, Read, Write};

/// Deterministic [`Read`] + [`BufRead`] stub that always fails with `BrokenPipe`.
struct FailingReader;

impl Read for FailingReader {
    /// Fails immediately with `BrokenPipe`.
    ///
    /// # Arguments
    /// * `_buf` - Destination byte slice.
    ///
    /// # Returns
    /// Never succeeds.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "simulated read fail",
        ))
    }
}

impl BufRead for FailingReader {
    /// Fails with `BrokenPipe` on `fill_buf`.
    ///
    /// # Returns
    /// Never succeeds.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "simulated fill_buf fail",
        ))
    }

    /// No-op `consume` implementation for [`BufRead`].
    ///
    /// # Arguments
    /// * `_amt` - Consumed byte count.
    fn consume(&mut self, _amt: usize) {}
}

/// Deterministic [`Write`] stub failing after `writes_left` writes or `flushes_left` flushes.
struct FailingWriter {
    /// Successful `write` calls allowed before returning `BrokenPipe`.
    writes_left: usize,
    /// Successful `flush` calls allowed before returning `BrokenPipe`.
    flushes_left: usize,
}

impl Write for FailingWriter {
    /// Fails with `BrokenPipe` when `self.writes_left == 0`, else consumes `buf`.
    ///
    /// # Arguments
    /// * `buf` - Source byte slice.
    ///
    /// # Returns
    /// `Ok(buf.len())` while writes remain.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::BrokenPipe`] when `writes_left == 0`.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.writes_left == 0 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "simulated write fail",
            ));
        }
        self.writes_left = self.writes_left.saturating_sub(1);
        Ok(buf.len())
    }

    /// Fails with `BrokenPipe` when `self.flushes_left == 0`.
    ///
    /// # Returns
    /// `Ok(())` while flushes remain.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::BrokenPipe`] when `flushes_left == 0`.
    fn flush(&mut self) -> io::Result<()> {
        if self.flushes_left == 0 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "simulated flush fail",
            ));
        }
        self.flushes_left = self.flushes_left.saturating_sub(1);
        Ok(())
    }
}

/// Asserts `cond`, returning a structured [`RookError::ToolQualityGate`] on failure.
///
/// # Arguments
/// * `cond` - Boolean invariant expected to hold.
/// * `msg` - Failure description.
///
/// # Returns
/// `Ok(())` when `cond` is `true`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] when `cond` is `false`.
fn ensure(cond: bool, msg: &str) -> RookResult<()> {
    if cond {
        Ok(())
    } else {
        Err(RookError::ToolQualityGate {
            tool: "phase13_repl_tests",
            message: msg.to_owned(),
        })
    }
}

/// Verifies [`check_repl_completeness`] across empty, complete, incomplete EOF/delimiter, and definite syntax errors.
#[test]
fn repl_completeness_classifier_covers_all_eof_and_error_branches() -> RookResult<()> {
    let fid = FileId::MIN;
    ensure(
        matches!(
            check_repl_completeness(fid, "   \n\t "),
            ReplCompleteness::Empty
        ),
        "whitespace is Empty",
    )?;
    ensure(
        matches!(
            check_repl_completeness(fid, "# comment only\n"),
            ReplCompleteness::Empty
        ),
        "comment-only buffer is Empty",
    )?;
    ensure(
        matches!(
            check_repl_completeness(fid, "x <- 40L + 2L\n"),
            ReplCompleteness::Complete
        ),
        "valid assignment is Complete",
    )?;

    for incomplete in [
        "\"unterminated string\n",
        "'unterminated single\n",
        "r\"---(raw multi-line\n",
        "`unclosed_backtick\n",
        "(1 + 2\n",
        "x[1,\n",
        "x[[1\n",
        "function(a, b) {\n  a + b\n",
        "1 +\n",
        "1:10 |>\n",
        "val <-\n",
        "a %|%\n",
        "df$\n",
        "stats::\n",
        "if (TRUE)\n",
    ] {
        ensure(
            matches!(
                check_repl_completeness(fid, incomplete),
                ReplCompleteness::Incomplete
            ),
            incomplete,
        )?;
    }

    for definite_err in [
        "1 %unclosed_infix\n",
        "0x\n",
        "(1 + 2]\n",
        "1 + * 2\n",
        "1:5 |> _\n",
    ] {
        ensure(
            matches!(
                check_repl_completeness(fid, definite_err),
                ReplCompleteness::DefiniteError(_)
            ),
            definite_err,
        )?;
    }
    Ok(())
}

/// Verifies [`complete_r_line`] across VFS string paths, `pkg::`/`pkg:::`, `$`, `@`, call argument tags, and symbols.
#[test]
#[allow(clippy::too_many_lines)]
fn tab_completion_covers_paths_namespaces_members_slots_args_and_symbols() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    let _ = sess.vm.io_host.vfs.create_dir("/work/subdir", true, 0o755);
    sess.vm
        .io_host
        .vfs
        .write_file("/work/data_alpha.csv", b"a,b\n1,2\n", false)?;
    sess.vm
        .io_host
        .vfs
        .write_file("/work/subdir/nested.R", b"1+1\n", false)?;
    let _ = sess.vm.io_host.vfs.setwd("/work")?;

    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        loadNamespace("stats")
        loadNamespace("datasets")
        df_tab <- data.frame(Sepal.Length = 1:2, Sepal.Width = 3:4, Species = c("a", "b"))
        unnamed_lst <- list(1L, 2L)
        plain_num <- c(10, 20)
        env_tab <- new.env(parent = emptyenv())
        env_tab$alpha_key <- 1L
        env_tab$beta_key <- 2L
        setClass("TabPerson", slots = c(full_name = "character", age_years = "numeric"))
        p_s4 <- new("TabPerson", full_name = "Ada", age_years = 36)
        s7_like <- structure(list(), prop_x = 10, .internal_hidden = 99)
        my_closure <- function(alpha_arg = 1, beta_arg = 2, ...) alpha_arg + beta_arg
        "#,
    )?;

    // 1. Mid-UTF-8 codepoint clamping + empty prefix
    let utf8_line = "α <- 1";
    let clamped = complete_r_line(&sess, utf8_line, 1);
    ensure(clamped.is_empty(), "clamped mid-codepoint completion")?;
    ensure(
        shared_insert_prefix(&[]).is_empty(),
        "empty shared_insert_prefix",
    )?;

    // 2. String literal VFS path completions (relative, subdir, root, escaped quote)
    let p_cur = complete_r_line(&sess, "read.csv(\"da", 12);
    ensure(
        p_cur.first().is_some_and(|c| {
            c.kind == CompletionKind::FilePath && c.insert_suffix == "ta_alpha.csv"
        }),
        "VFS file completion",
    )?;
    let p_dir = complete_r_line(&sess, "list.files('sub", 15);
    ensure(
        p_dir
            .first()
            .is_some_and(|c| c.display == "subdir/" && c.insert_suffix == "dir/"),
        "VFS directory trailing slash completion",
    )?;
    let p_sub = complete_r_line(&sess, "source(\"/work/subdir/ne", 23);
    ensure(
        p_sub.first().is_some_and(|c| c.display == "nested.R"),
        "VFS absolute subdirectory completion",
    )?;
    let p_root = complete_r_line(&sess, "list.files(\"/wo", 15);
    ensure(
        p_root.iter().any(|c| c.display == "work/"),
        "VFS root slash completion",
    )?;
    let p_esc = complete_r_line(&sess, "x <- \"a\\\"b\"; read.csv(\"da", 25);
    ensure(
        p_esc.first().is_some_and(|c| c.display == "data_alpha.csv"),
        "escaped quote followed by open quote",
    )?;

    // 3. `pkg::` and `pkg:::` completions (loaded, lazy dataset, unloaded stdlib, unknown)
    let ns_exp = complete_r_line(&sess, "stats::rno", 10);
    ensure(
        ns_exp
            .iter()
            .any(|c| c.display == "rnorm" && c.kind == CompletionKind::NamespaceExport),
        "loaded stats::rnorm export completion",
    )?;
    let ns_ds = complete_r_line(&sess, "datasets::peng", 14);
    ensure(
        ns_ds.iter().any(|c| c.display == "penguins"),
        "datasets::penguins lazy_data completion",
    )?;
    let ns_int = complete_r_line(&sess, "stats:::rno", 11);
    ensure(
        ns_int
            .iter()
            .any(|c| c.display == "rnorm" && c.kind == CompletionKind::NamespaceInternal),
        "stats::: internal completion",
    )?;
    let ns_unloaded = complete_r_line(&sess, "tools::toTitle", 14);
    ensure(
        ns_unloaded.iter().any(|c| c.display == "toTitleCase"),
        "unloaded tools::toTitleCase completion",
    )?;
    let ns_par = complete_r_line(&sess, "parallel::detect", 16);
    ensure(
        ns_par.iter().any(|c| c.display == "detectCores"),
        "unloaded parallel::detectCores completion",
    )?;
    ensure(
        complete_r_line(&sess, "no_such_pkg::foo", 16).is_empty(),
        "unknown package completion is empty",
    )?;
    ensure(
        complete_r_line(&sess, "::foo", 5).is_empty(),
        "bare :: without package name",
    )?;

    // 4. `obj$` completions (`data.frame`, unnamed list, `environment`, non-list)
    let d_cols = complete_r_line(&sess, "df_tab$Sep", 10);
    ensure(
        d_cols.len() == 2 && shared_insert_prefix(&d_cols) == "al.",
        "df_tab$Sep shared prefix 'al.'",
    )?;
    ensure(
        complete_r_line(&sess, "unnamed_lst$a", 13).is_empty(),
        "unnamed list $ completion",
    )?;
    let e_keys = complete_r_line(&sess, "env_tab$alp", 11);
    ensure(
        e_keys.first().is_some_and(|c| c.display == "alpha_key"),
        "environment $ completion",
    )?;
    ensure(
        complete_r_line(&sess, "plain_num$a", 11).is_empty(),
        "atomic vector $ completion is empty",
    )?;
    ensure(
        complete_r_line(&sess, "unknown_obj_zzz$a", 17).is_empty(),
        "unknown symbol $ completion is empty",
    )?;
    let stale_env_sess = {
        let mut s_tmp = RSession::with_in_memory_io(Vec::new());
        s_tmp.vm.set_var(
            rook_eval::vm::Vm::GLOBAL_ENV,
            "stale_e".to_owned(),
            rook_eval::value::RVal::Env(99_999),
        );
        s_tmp
    };
    ensure(
        complete_r_line(&stale_env_sess, "stale_e$a", 9).is_empty(),
        "out-of-bounds Env id $ completion is empty",
    )?;
    ensure(
        complete_r_line(&sess, "$a", 2).is_empty(),
        "bare $ completion is empty",
    )?;

    // 5. `obj@` completions (S4 slots & S7/custom attributes)
    let s4_slots = complete_r_line(&sess, "p_s4@full", 9);
    ensure(
        s4_slots
            .first()
            .is_some_and(|c| c.display == "full_name" && c.kind == CompletionKind::AtSlot),
        "S4 @ slot completion",
    )?;
    let s7_props = complete_r_line(&sess, "s7_like@", 8);
    ensure(
        s7_props.first().is_some_and(|c| c.display == "prop_x"),
        "S7 custom attr @ completion skips hidden dot attrs",
    )?;
    let null_bind = sess.eval_source(FileId::MIN, "null_v <- NULL")?;
    let _ = null_bind;
    ensure(
        complete_r_line(&sess, "null_v@x", 8).is_empty(),
        "NULL @ completion is empty",
    )?;
    ensure(
        complete_r_line(&sess, "unknown_obj_zzz@x", 17).is_empty(),
        "unknown symbol @ completion is empty",
    )?;
    ensure(
        complete_r_line(&sess, "@x", 2).is_empty(),
        "bare @ completion is empty",
    )?;

    // 6. Function call formal argument completions (`my_closure(` + all `known_builtin_formals` arms)
    let cl_args = complete_r_line(&sess, "my_closure(", 11);
    ensure(
        cl_args.len() == 2
            && cl_args.first().is_some_and(|c| c.display == "alpha_arg = ")
            && shared_insert_prefix(&cl_args).is_empty(),
        "closure formal parameter completion excludes ...",
    )?;
    let second_arg_after_named = complete_r_line(&sess, "my_closure(alpha_arg = 1, be", 28);
    ensure(
        second_arg_after_named
            .iter()
            .any(|c| c.display == "beta_arg = " && c.kind == CompletionKind::ArgumentTag),
        "second formal parameter after named `alpha_arg = 1, ` completes tag",
    )?;
    let val_after_comma_eq = complete_r_line(&sess, "my_closure(1, beta_arg = my_cl", 30);
    ensure(
        val_after_comma_eq
            .iter()
            .all(|c| c.kind == CompletionKind::SymbolOrKeyword),
        "value position after second arg `=` completes symbols only",
    )?;
    let rel_ops_in_call = complete_r_line(&sess, "my_closure(1 != 2, 1 <= 2, 1 >= 2, be", 37);
    ensure(
        rel_ops_in_call.iter().any(|c| c.display == "beta_arg = "),
        "relational !=, <=, >= are not misclassified as named argument `=`",
    )?;
    let neq_current_arg = complete_r_line(&sess, "my_closure(1 != be", 18);
    ensure(
        neq_current_arg.iter().any(|c| c.display == "beta_arg = "),
        "current-arg `!=` keeps formal argument tags active",
    )?;
    let eq_current_arg = complete_r_line(&sess, "my_closure(1 == be", 18);
    ensure(
        eq_current_arg.iter().any(|c| c.display == "beta_arg = "),
        "current-arg `==` keeps formal argument tags active",
    )?;
    ensure(
        complete_r_line(&sess, "my_closure(x]", 13).is_empty(),
        "unmatched `]` inside call rejects argument completion",
    )?;
    let nested_bracket_paren = complete_r_line(&sess, "my_closure(x[1, (2)], {a <- 1}, be", 34);
    ensure(
        nested_bracket_paren
            .iter()
            .any(|c| c.display == "beta_arg = "),
        "balanced nested brackets, parens, and braces inside call",
    )?;
    ensure(
        complete_r_line(&sess, "my_closure([1 + (", 17).is_empty(),
        "unclosed `[` between `callee(` and inner `(`",
    )?;
    ensure(
        complete_r_line(&sess, "my_closure({1 + (", 17).is_empty(),
        "unclosed `{` between `callee(` and inner `(`",
    )?;
    let nested_arg = complete_r_line(
        &sess,
        "my_closure(\"a(b\", c(1, 2), plain_num[1], {1 == 1}, be",
        53,
    );
    ensure(
        nested_arg
            .iter()
            .any(|c| c.display == "beta_arg = " && c.kind == CompletionKind::ArgumentTag),
        "nested delimiters/quotes argument completion",
    )?;
    // Value position after `alpha_arg = ` must NOT offer argument tags for `my_closure`
    let val_pos = complete_r_line(&sess, "my_closure(alpha_arg = my_cl", 28);
    ensure(
        val_pos
            .iter()
            .all(|c| c.kind == CompletionKind::SymbolOrKeyword),
        "value position after `=` completes symbols, not argument tags",
    )?;
    ensure(
        complete_r_line(&sess, "my_closure([", 12).is_empty(),
        "unclosed `[` inside call disables arg tag completion",
    )?;
    ensure(
        complete_r_line(&sess, "my_closure({", 12).is_empty(),
        "unclosed `{` inside call disables arg tag completion",
    )?;
    ensure(
        complete_r_line(&sess, "(1 + ", 5).is_empty(),
        "grouping paren without callee identifier",
    )?;
    ensure(
        complete_r_line(&sess, "plain_num(", 10).is_empty(),
        "non-callable variable before `(`",
    )?;

    for call_prefix in [
        "seq(",
        "rep(",
        "matrix(",
        "data.frame(",
        "sum(",
        "plot(",
        "read.csv(",
        "grep(",
        "sub(",
        "library(",
        "use(",
        "rnorm(",
        "lm(",
        "glm(",
        "optim(",
        "history(",
        "savehistory(",
        "Rprof(",
    ] {
        let res = complete_r_line(&sess, call_prefix, call_prefix.len());
        ensure(!res.is_empty(), call_prefix)?;
    }
    ensure(
        complete_r_line(&sess, "abs(", 4).is_empty(),
        "unknown builtin formals fallback",
    )?;

    // 7. General symbol & keyword completion
    let kw_cands = complete_r_line(&sess, "func", 4);
    ensure(
        kw_cands.iter().any(|c| c.display == "function"),
        "keyword `function` completion",
    )?;
    Ok(())
}

/// Verifies [`RawAnsiTtyEditor`], [`BufReadTtyAdapter`], and [`InMemoryTtyAdapter`] across all keystroke sequences.
#[test]
#[allow(clippy::too_many_lines)]
fn raw_ansi_editor_and_in_memory_tty_cover_all_keystrokes() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    let _ = sess.eval_source(
        FileId::MIN,
        "xy_one <- 10L; xy_two <- 20L; unique_sym_xyz <- 99L",
    )?;

    // 1. RawAnsiTtyEditor: UTF-8 1/2/3/4-byte chars, cursor Left/Right/Home/End, Ctrl-A/E/K/U,
    //    Backspace, Delete (`\x1b[3~` & Ctrl-D mid-line), history Up/Down, Tab (0, 1, shared, menu),
    //    Ctrl-R reverse search (type, backspace, cycle, esc, enter, Ctrl-C), Ctrl-C, Ctrl-D EOF, EOF non-empty!
    let mut ansi_stream: Vec<u8> = Vec::new();
    // Line 1: boundary no-ops at empty start (`\x7f`, `\x1b[D`, `\x1b[C`, `\x1b[B`, `\x1b[3~`),
    //         then UTF-8 multi-byte + invalid UTF-8 `[0xC0, 0xAF]` + end-of-line `\x04`/`\x1b[C`/`\x1b[3~`
    //         + Left + Backspace + Right + Home + Ctrl-D delete + End + Ctrl-A + Ctrl-E + Enter
    ansi_stream.extend_from_slice(b"\x7f\x1b[D\x1b[C\x1b[B\x1b[3~");
    ansi_stream.extend_from_slice(&[0xC0, 0xAF]);
    ansi_stream.extend_from_slice("xα∑🦀".as_bytes());
    ansi_stream
        .extend_from_slice(b"\x04\x1b[C\x1b[3~\x1b[D\x7f\x1b[C\x1b[H\x04\x1b[F\x01\x05\x07\r");
    // Line 2: History Up past top (`3` Ups on 2-entry history), History Down past bottom, type `xy_o` + Tab + Enter
    ansi_stream.extend_from_slice(b"\x1b[A\x1b[A\x1b[A\x1b[B\x1b[B\x1b[B");
    ansi_stream.extend_from_slice(b"xy_o\t\n");
    // Line 3: Type `xy` + Tab (shared `xy_` inserted) + Tab (menu printed!) + Ctrl-U + `unique_s` + Tab + Ctrl-K + `\x1b[3~` + `\x1b[3X` + `\x1b[Z` + `\x1bX` + Enter
    ansi_stream.extend_from_slice(b"xy\t\t\x15unique_s\t\x01\x1b[3~\x1b[3X\x1b[Z\x1bX\x05\x0b\n");
    // Line 4: Ctrl-R reverse search: type `xy_xz`, backspace twice -> `xy_`, Ctrl-R cycle, Enter
    ansi_stream.extend_from_slice(b"\x12xy_xz\x7f\x08\x12\n");
    // Line 5: Ctrl-R reverse search -> Escape exits search -> Ctrl-C interrupts line!
    ansi_stream.extend_from_slice(b"\x12uni\x1b\x03");
    // Line 6: Ctrl-R reverse search -> Ctrl-C interrupts directly inside search!
    ansi_stream.extend_from_slice(b"\x12xy\x03");
    // Line 7: History Up twice + Down once + Tab on `zzz_nomatch` + Enter
    ansi_stream.extend_from_slice(b"\x1b[A\x1b[A\x1b[B\x15zzz_nomatch\t\n");
    // Line 8: Ctrl-D on empty buffer -> Eof!
    ansi_stream.push(0x04);
    // Line 9: Non-empty buffer reaching raw stream EOF without newline, then true empty EOF!
    ansi_stream.extend_from_slice(b"trailing_eof_line");

    let mut ansi_cursor = Cursor::new(ansi_stream);
    let mut editor = RawAnsiTtyEditor::new(&mut ansi_cursor);
    editor.set_history_entries(vec!["seed_first <- 1L".to_owned()]);
    editor.record_history("");
    editor.record_history("xy_one + 5L");
    ensure(editor.history_entries().len() == 2, "initial ANSI history")?;

    let mut tty_out = Vec::new();
    let r1 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(matches!(r1, TtyReadOutcome::Line(_)), "ANSI line 1")?;
    let r2 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(
        r2 == TtyReadOutcome::Line("xy_one".to_owned()),
        "ANSI single-match Tab completion",
    )?;
    let r3 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(
        r3 == TtyReadOutcome::Line("nique_sym_xyz".to_owned()),
        "ANSI shared-prefix + menu + Delete + Ctrl-K",
    )?;
    let r4 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(
        r4 == TtyReadOutcome::Line("xy_one + 5L".to_owned()),
        "ANSI Ctrl-R reverse search match",
    )?;
    let r5 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(
        r5 == TtyReadOutcome::Interrupt,
        "ANSI Ctrl-C after search esc",
    )?;
    let r6 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(r6 == TtyReadOutcome::Interrupt, "ANSI Ctrl-C inside search")?;
    let r7 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(
        r7 == TtyReadOutcome::Line("zzz_nomatch".to_owned()),
        "ANSI 0-match Tab",
    )?;
    let r8 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(r8 == TtyReadOutcome::Eof, "ANSI Ctrl-D on empty line")?;
    let r9 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(
        r9 == TtyReadOutcome::Line("trailing_eof_line".to_owned()),
        "ANSI non-empty EOF submits final line",
    )?;
    let r10 = editor.read_repl_line("rook> ", &sess, &mut tty_out)?;
    ensure(r10 == TtyReadOutcome::Eof, "ANSI empty stream EOF")?;

    // Truncated UTF-8 and truncated ESC sequences at EOF inside RawAnsiTtyEditor
    for partial_bytes in [
        vec![0xC3],
        vec![0x1B],
        vec![0x1B, b'['],
        vec![0x1B, b'[', b'3'],
    ] {
        let mut trunc_cur = Cursor::new(partial_bytes);
        let mut trunc_ed = RawAnsiTtyEditor::new(&mut trunc_cur);
        let r_trunc = trunc_ed.read_repl_line("rook> ", &sess, &mut tty_out)?;
        ensure(
            r_trunc == TtyReadOutcome::Eof,
            "truncated escape/UTF-8 at EOF",
        )?;
    }

    // 2. BufReadTtyAdapter history methods
    let mut cur_buf = Cursor::new(&b"1 + 1\n"[..]);
    let mut buf_tty = BufReadTtyAdapter::new(&mut cur_buf);
    buf_tty.set_history_entries(vec!["old".to_owned()]);
    buf_tty.record_history("");
    buf_tty.record_history("new");
    ensure(
        buf_tty.history_entries().len() == 2,
        "BufReadTtyAdapter history",
    )?;

    // 3. InMemoryTtyAdapter all ScriptedTtyEvent variants
    let mut mem_tty = InMemoryTtyAdapter::new(vec![
        ScriptedTtyEvent::TabCompleteAndSubmit {
            partial: "unique_s".to_owned(),
            cursor: 8,
        },
        ScriptedTtyEvent::TabCompleteAndSubmit {
            partial: "xy".to_owned(),
            cursor: 2,
        },
        ScriptedTtyEvent::TabCompleteAndSubmit {
            partial: "xy_".to_owned(),
            cursor: 3,
        },
        ScriptedTtyEvent::TabCompleteAndSubmit {
            partial: "no_match_zzz".to_owned(),
            cursor: 12,
        },
        ScriptedTtyEvent::ReverseSearchAndSubmit("seed".to_owned()),
        ScriptedTtyEvent::ReverseSearchAndSubmit("missing".to_owned()),
    ]);
    mem_tty.set_history_entries(vec!["seed_cmd <- 7L".to_owned()]);
    mem_tty.record_history("");
    ensure(
        mem_tty.history_entries().len() == 1,
        "InMemoryTtyAdapter history",
    )?;
    ensure(
        mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
            == TtyReadOutcome::Line("unique_sym_xyz".to_owned()),
        "scripted single-match Tab",
    )?;
    ensure(
        mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
            == TtyReadOutcome::Line("xy_".to_owned()),
        "scripted shared-prefix Tab",
    )?;
    ensure(
        mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
            == TtyReadOutcome::Line("xy_".to_owned()),
        "scripted menu Tab",
    )?;
    ensure(
        mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
            == TtyReadOutcome::Line("no_match_zzz".to_owned()),
        "scripted 0-match Tab",
    )?;
    ensure(
        mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
            == TtyReadOutcome::Line("seed_cmd <- 7L".to_owned()),
        "scripted reverse search hit",
    )?;
    ensure(
        mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
            == TtyReadOutcome::Line(String::new()),
        "scripted reverse search miss",
    )?;
    ensure(
        mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)? == TtyReadOutcome::Eof,
        "scripted queue exhaustion Eof",
    )?;
    Ok(())
}

/// Verifies `.Renviron`, `.Rprofile`, `.First`/`.Last`, `.Last.value`, multi-line `+ `, history, and CLI flags.
#[test]
#[allow(clippy::too_many_lines)]
fn repl_session_lifecycle_multiline_history_and_cli_flags_cover_all_branches() -> RookResult<()> {
    // 1. CLI parsing for `--vanilla`, `--no-init-file`, `--no-environ`, and unknown flag
    let c_van = parse_rook_args(&[
        "rook".to_owned(),
        "repl".to_owned(),
        "--vanilla".to_owned(),
        "-O1".to_owned(),
    ])?;
    ensure(
        c_van
            == RookCommand::Repl {
                opt_level: OptLevel::O1,
                init_opts: ReplInitOptions::vanilla(),
            },
        "--vanilla CLI flag",
    )?;
    let c_part = parse_rook_args(&[
        "rook".to_owned(),
        "repl".to_owned(),
        "--no-init-file".to_owned(),
        "--no-environ".to_owned(),
    ])?;
    ensure(
        c_part
            == RookCommand::Repl {
                opt_level: OptLevel::O2,
                init_opts: ReplInitOptions {
                    no_environ: true,
                    no_init_file: true,
                    no_history: false,
                },
            },
        "--no-init-file and --no-environ CLI flags",
    )?;
    ensure(
        parse_rook_args(&["rook".to_owned(), "repl".to_owned(), "--bad".to_owned()]).is_err(),
        "unknown rook repl flag rejected",
    )?;

    // 2. `.Renviron` parser edge cases
    let env_pairs = parse_renviron_text(
        "\n# comment\nINVALID_NO_EQUALS\n=EMPTY_KEY\nA_VAR = \"hello world\"\nB_VAR='single'\nC_VAR=1\nD_VAR=\"mismatch'\nE_VAR='mismatch\"\n",
    );
    ensure(
        env_pairs
            == vec![
                ("A_VAR".to_owned(), "hello world".to_owned()),
                ("B_VAR".to_owned(), "single".to_owned()),
                ("C_VAR".to_owned(), "1".to_owned()),
                ("D_VAR".to_owned(), "\"mismatch'".to_owned()),
                ("E_VAR".to_owned(), "'mismatch\"".to_owned()),
            ],
        "parse_renviron_text handles comments, invalid lines, short values, and mismatched quotes",
    )?;

    // 3. Full startup/multiline/Ctrl-C/history/.Last.value/.First/.Last lifecycle
    let mut sess = RSession::with_in_memory_io(Vec::new());
    let home = sess.vm.io_host.vfs.home_dir();
    let _ = sess.vm.io_host.vfs.create_dir(&home, true, 0o755);
    sess.vm.io_host.vfs.write_file(
        &format!("{home}/.Renviron"),
        b"ROOK_TEST_ENV=\"from_home\"\nSHARED_ENV=home\n",
        false,
    )?;
    sess.vm
        .io_host
        .vfs
        .write_file(".Renviron", b"SHARED_ENV='cwd_override'\n", false)?;
    sess.vm
        .io_host
        .vfs
        .write_file(".rook_history", b"prior_cmd <- 100L\n\n", false)?;
    sess.vm.io_host.vfs.write_file(
        ".Rprofile",
        b"profile_loaded <- TRUE\n.First <- function() cat('FIRST_HOOK\\n')\n.Last <- function() cat('LAST_HOOK\\n')\n",
        false,
    )?;

    let mut tty = InMemoryTtyAdapter::new(vec![
        ScriptedTtyEvent::Line("   ".to_owned()),
        ScriptedTtyEvent::Line("# comment line".to_owned()),
        // Start multi-line expression, then cancel with Ctrl-C!
        ScriptedTtyEvent::Line("bad_partial <- (1 +".to_owned()),
        ScriptedTtyEvent::Interrupt,
        // Multi-line function + pipe chain across 4 lines
        ScriptedTtyEvent::Line("add_fn <- function(a,".to_owned()),
        ScriptedTtyEvent::Line("                   b) {".to_owned()),
        ScriptedTtyEvent::Line("  a + b".to_owned()),
        ScriptedTtyEvent::Line("}".to_owned()),
        ScriptedTtyEvent::Line("10L |>".to_owned()),
        ScriptedTtyEvent::Line("  add_fn(32L)".to_owned()),
        // Read `.Last.value`, `.Renviron` vars, `history()`, `timestamp()`, `savehistory()`, `loadhistory()`
        ScriptedTtyEvent::Line(".Last.value + 8L".to_owned()),
        ScriptedTtyEvent::Line(
            "cat(Sys.getenv('ROOK_TEST_ENV'), Sys.getenv('SHARED_ENV'), profile_loaded, '\\n')"
                .to_owned(),
        ),
        ScriptedTtyEvent::Line("timestamp(stamp = 'MARK', quiet = FALSE)".to_owned()),
        ScriptedTtyEvent::Line(
            "q_out <- capture.output(timestamp(stamp = 'QUIET', quiet = TRUE)); length(q_out)"
                .to_owned(),
        ),
        ScriptedTtyEvent::Line(
            "history(max.show = 3, reverse = TRUE, pattern = 'add_fn|MARK')".to_owned(),
        ),
        ScriptedTtyEvent::Line("history(max.show = Inf)".to_owned()),
        ScriptedTtyEvent::Line("history(max.show = 0)".to_owned()),
        ScriptedTtyEvent::Line("savehistory('custom.hist'); loadhistory('custom.hist')".to_owned()),
        ScriptedTtyEvent::Line("q()".to_owned()),
    ]);
    let mut out = Vec::new();
    run_repl_with_port(
        OptLevel::O2,
        ReplInitOptions::default(),
        &mut sess,
        &mut tty,
        &mut out,
    )?;
    let rendered = String::from_utf8_lossy(&out);
    ensure(
        rendered.contains("FIRST_HOOK")
            && rendered.contains("+ ")
            && rendered.contains("[1] 42")
            && rendered.contains("[1] 50")
            && rendered.contains("from_home cwd_override TRUE")
            && rendered.contains("##------ MARK ------##")
            && rendered.contains("[1] 0")
            && rendered.contains("LAST_HOOK"),
        "full REPL lifecycle, continuation, .Last.value, history, and hooks",
    )?;
    let saved_hist = sess.vm.io_host.vfs.read_file(".rook_history")?;
    ensure(
        String::from_utf8_lossy(&saved_hist).contains("add_fn"),
        "auto-saved .rook_history on clean exit",
    )?;

    // 4. Error branches on `savehistory("")`, `loadhistory("")`, hooks throwing runtime errors,
    //    `HOME/.Rprofile` fallback, and unfinished multi-line buffer at EOF!
    let mut sess2 = RSession::with_in_memory_io(Vec::new());
    let home2 = sess2.vm.io_host.vfs.home_dir();
    let _ = sess2.vm.io_host.vfs.create_dir(&home2, true, 0o755);
    sess2.vm.io_host.vfs.write_file(
        &format!("{home2}/.Rprofile"),
        b".First <- function() stop('first_err')\n.Last <- function() stop('last_err')\n",
        false,
    )?;
    let mut tty2 = InMemoryTtyAdapter::new(vec![
        ScriptedTtyEvent::Line("savehistory('')".to_owned()),
        ScriptedTtyEvent::Line("loadhistory('')".to_owned()),
        ScriptedTtyEvent::Line("1 +".to_owned()),
        ScriptedTtyEvent::Eof,
    ]);
    let mut out2 = Vec::new();
    run_repl_with_port(
        OptLevel::O0,
        ReplInitOptions::default(),
        &mut sess2,
        &mut tty2,
        &mut out2,
    )?;
    let txt2 = String::from_utf8_lossy(&out2);
    ensure(
        txt2.contains("first_err")
            && txt2.contains("savehistory")
            && txt2.contains("loadhistory")
            && txt2.contains("last_err"),
        "hook error diagnostics, empty history path errors, and unfinished EOF diagnostic",
    )?;

    // 5. `--vanilla` mode via `run_repl_with_options` + empty in-memory default history exit (`:q`)
    let mut empty_in_mem_sess = RSession::with_in_memory_io(Vec::new());
    let mut colon_q_tty = InMemoryTtyAdapter::new(vec![ScriptedTtyEvent::Line(":q".to_owned())]);
    run_repl_with_port(
        OptLevel::O0,
        ReplInitOptions::default(),
        &mut empty_in_mem_sess,
        &mut colon_q_tty,
        &mut Vec::new(),
    )?;
    let mut van_eof = Cursor::new(&b""[..]);
    run_repl_with_options(
        OptLevel::O0,
        ReplInitOptions::vanilla(),
        &mut van_eof,
        &mut Vec::new(),
    )?;
    let mut van_empty = Cursor::new(&b"quit()\n"[..]);
    run_repl_with_options(
        OptLevel::O0,
        ReplInitOptions::vanilla(),
        &mut van_empty,
        &mut Vec::new(),
    )?;
    let mut van_nonempty = Cursor::new(&b"1L + 1L\nq()\n"[..]);
    run_repl_with_options(
        OptLevel::O0,
        ReplInitOptions::vanilla(),
        &mut van_nonempty,
        &mut Vec::new(),
    )?;

    // 6. Comprehensive I/O failure propagation across all TtyLinePort adapters & REPL lifecycle hooks
    let mut fail_rd_buf = FailingReader;
    let mut buf_adapter_err = BufReadTtyAdapter::new(&mut fail_rd_buf);
    ensure(
        buf_adapter_err
            .read_repl_line("rook> ", &empty_in_mem_sess, &mut Vec::new())
            .is_err(),
        "BufReadTtyAdapter read_line failure propagates",
    )?;
    let mut cur_ok = Cursor::new(&b"1\n"[..]);
    let mut buf_adapter_wr_err = BufReadTtyAdapter::new(&mut cur_ok);
    ensure(
        buf_adapter_wr_err
            .read_repl_line(
                "rook> ",
                &empty_in_mem_sess,
                &mut FailingWriter {
                    writes_left: 0,
                    flushes_left: 99,
                },
            )
            .is_err(),
        "BufReadTtyAdapter prompt write failure propagates",
    )?;
    ensure(
        InMemoryTtyAdapter::new(vec![])
            .read_repl_line(
                "rook> ",
                &empty_in_mem_sess,
                &mut FailingWriter {
                    writes_left: 99,
                    flushes_left: 0,
                },
            )
            .is_err(),
        "write_and_flush flush failure propagates",
    )?;
    let mut fail_rd_raw = FailingReader;
    let mut ansi_rd_err = RawAnsiTtyEditor::new(&mut fail_rd_raw);
    ensure(
        ansi_rd_err
            .read_repl_line("rook> ", &empty_in_mem_sess, &mut Vec::new())
            .is_err(),
        "RawAnsiTtyEditor next_byte failure propagates",
    )?;
    let mut cur_nl0 = Cursor::new(b"\n".to_vec());
    let mut ansi_wr0 = RawAnsiTtyEditor::new(&mut cur_nl0);
    ensure(
        ansi_wr0
            .read_repl_line(
                "rook> ",
                &empty_in_mem_sess,
                &mut FailingWriter {
                    writes_left: 0,
                    flushes_left: 99,
                },
            )
            .is_err(),
        "RawAnsiTtyEditor initial prompt write failure propagates",
    )?;
    let mut cur_nl1 = Cursor::new(b"\n".to_vec());
    let mut ansi_wr1 = RawAnsiTtyEditor::new(&mut cur_nl1);
    ensure(
        ansi_wr1
            .read_repl_line(
                "rook> ",
                &empty_in_mem_sess,
                &mut FailingWriter {
                    writes_left: 1,
                    flushes_left: 99,
                },
            )
            .is_err(),
        "RawAnsiTtyEditor completion newline write failure propagates",
    )?;

    for writes_budget in 0_usize..10_usize {
        let mut s_io = RSession::with_in_memory_io(Vec::new());
        s_io.vm.io_host.vfs.write_file(
            ".Rprofile",
            b"cat('prof\\n')\n.First <- function() cat('f\\n')\n.Last <- function() cat('l\\n')\n",
            false,
        )?;
        let mut t_io = InMemoryTtyAdapter::new(vec![
            ScriptedTtyEvent::Line("1L + 1L".to_owned()),
            ScriptedTtyEvent::Line("stop('boom')".to_owned()),
            ScriptedTtyEvent::Line("1 +".to_owned()),
            ScriptedTtyEvent::Eof,
        ]);
        let mut w_io = FailingWriter {
            writes_left: writes_budget,
            flushes_left: 99,
        };
        let _ = run_repl_with_port(
            OptLevel::O0,
            ReplInitOptions::default(),
            &mut s_io,
            &mut t_io,
            &mut w_io,
        );
    }
    // Also exercise error-branch write failure inside `invoke_global_hook_if_callable` & `.Last` write failure
    for (profile_src, writes_budget) in [
        (&b".First <- function() stop('fe')\n"[..], 0_usize),
        (&b".Last <- function() cat('lok\\n')\n"[..], 1_usize),
        (&b".Last <- function() stop('le')\n"[..], 1_usize),
    ] {
        let mut s_hk = RSession::with_in_memory_io(Vec::new());
        s_hk.vm
            .io_host
            .vfs
            .write_file(".Rprofile", profile_src, false)?;
        let mut t_hk = InMemoryTtyAdapter::new(vec![ScriptedTtyEvent::Line("q()".to_owned())]);
        let mut w_hk = FailingWriter {
            writes_left: writes_budget,
            flushes_left: 99,
        };
        ensure(
            run_repl_with_port(
                OptLevel::O0,
                ReplInitOptions::default(),
                &mut s_hk,
                &mut t_hk,
                &mut w_hk,
            )
            .is_err(),
            "hook output/diagnostic write failure propagates",
        )?;
    }

    // 7. Exhaustive branch coverage of `history`, `savehistory`, `loadhistory`, and `timestamp`
    let mut h_sess = RSession::with_in_memory_io(Vec::new());
    let _ = h_sess
        .vm
        .io_host
        .vfs
        .create_dir("/ occupied_dir", true, 0o755);
    // Empty history save + load CRLF
    let _ = h_sess.eval_source(FileId::MIN, "savehistory('empty.hist')")?;
    h_sess
        .vm
        .io_host
        .vfs
        .write_file("crlf.hist", b"a <- 1\r\n\r\nb <- 2\r\n", false)?;
    let _ = h_sess.eval_source(
        FileId::MIN,
        r#"
        loadhistory("crlf.hist")
        timestamp()
        history()
        history(max.show = NULL)
        history(max.show = numeric(0))
        history(max.show = -Inf)
        history(max.show = NA_real_)
        history(max.show = -5)
        "#,
    )?;
    for bad_call in [
        "history(max.show = new.env())",
        "history(reverse = NA)",
        "history(pattern = new.env())",
        "history(pattern = '[unclosed')",
        "savehistory(new.env())",
        "savehistory('/ occupied_dir')",
        "loadhistory(new.env())",
        "loadhistory('missing_no_such.hist')",
        "timestamp(stamp = new.env())",
        "timestamp(prefix = new.env())",
        "timestamp(suffix = new.env())",
        "timestamp(quiet = NA)",
    ] {
        ensure(h_sess.eval_source(FileId::MIN, bad_call).is_err(), bad_call)?;
    }
    Ok(())
}
