// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-line REPL completeness, `Tab` completion, raw ANSI line editor, `.Renviron`/`.Rprofile`, and history tests.

use rook_codegen::OptLevel;
use rook_core::FileId;
use rook_driver::{
    BufReadTtyAdapter, CompletionKind, InMemoryTtyAdapter, RawAnsiTtyEditor, ReplCompleteness,
    ReplInitOptions, RookCommand, ScriptedTtyEvent, TtyLinePort, TtyReadOutcome,
    check_repl_completeness, complete_r_line, parse_renviron_text, parse_rook_args,
    repl::shared_insert_prefix, run_repl_with_options, run_repl_with_port,
};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use std::io::{self, BufRead, Cursor, Read, Write};

/// Deterministic [`Read`] + [`BufRead`] stub that always fails with `BrokenPipe`.
struct FailingReplReader;

impl Read for FailingReplReader {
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

impl BufRead for FailingReplReader {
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
struct FailingReplWriter {
    /// Successful `write` calls allowed before returning `BrokenPipe`.
    writes_left: usize,
    /// Successful `flush` calls allowed before returning `BrokenPipe`.
    flushes_left: usize,
}

impl Write for FailingReplWriter {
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

/// Seeds an in-memory [`RSession`] with VFS files, loaded namespaces, S4 classes, environments, and closures.
///
/// # Returns
/// Configured [`RSession`] for `Tab`-completion testing.
///
/// # Errors
/// Propagates VFS or R evaluation [`RookError`]s.
fn make_tab_completion_session() -> RookResult<RSession> {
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
        null_v <- NULL
        my_closure <- function(alpha_arg = 1, beta_arg = 2, ...) alpha_arg + beta_arg
        "#,
    )?;
    Ok(sess)
}

/// Verifies [`check_repl_completeness`] across empty, complete, incomplete EOF/delimiter, and definite errors.
#[test]
fn repl_completeness_classifier_covers_all_eof_and_error_branches() -> RookResult<()> {
    let fid = FileId::MIN;
    ensure(
        matches!(
            check_repl_completeness(fid, "   \n\t "),
            ReplCompleteness::Empty
        ) && matches!(
            check_repl_completeness(fid, "# comment only\n"),
            ReplCompleteness::Empty
        ) && matches!(
            check_repl_completeness(fid, "x <- 40L + 2L\n"),
            ReplCompleteness::Complete
        ),
        "Empty and Complete buffers",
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

/// Verifies [`complete_r_line`] across UTF-8 clamping, VFS string paths, `pkg::`/`pkg:::`, `$`, and `@`.
#[test]
fn tab_completion_covers_vfs_paths_namespaces_members_and_slots() -> RookResult<()> {
    let sess = make_tab_completion_session()?;
    ensure(
        complete_r_line(&sess, "α <- 1", 1).is_empty() && shared_insert_prefix(&[]).is_empty(),
        "mid-codepoint clamping and empty shared_insert_prefix",
    )?;

    let p_cur = complete_r_line(&sess, "read.csv(\"da", 12);
    let p_dir = complete_r_line(&sess, "list.files('sub", 15);
    let p_sub = complete_r_line(&sess, "source(\"/work/subdir/ne", 23);
    let p_root = complete_r_line(&sess, "list.files(\"/wo", 15);
    let p_esc = complete_r_line(&sess, "x <- \"a\\\"b\"; read.csv(\"da", 25);
    ensure(
        p_cur.first().is_some_and(|c| {
            c.kind == CompletionKind::FilePath && c.insert_suffix == "ta_alpha.csv"
        }) && p_dir
            .first()
            .is_some_and(|c| c.display == "subdir/" && c.insert_suffix == "dir/")
            && p_sub.first().is_some_and(|c| c.display == "nested.R")
            && p_root.iter().any(|c| c.display == "work/")
            && p_esc.first().is_some_and(|c| c.display == "data_alpha.csv"),
        "VFS file, subdir, root, and escaped-quote completions",
    )?;

    ensure(
        complete_r_line(&sess, "stats::rno", 10)
            .iter()
            .any(|c| c.display == "rnorm" && c.kind == CompletionKind::NamespaceExport)
            && complete_r_line(&sess, "datasets::peng", 14)
                .iter()
                .any(|c| c.display == "penguins")
            && complete_r_line(&sess, "stats:::rno", 11)
                .iter()
                .any(|c| c.display == "rnorm" && c.kind == CompletionKind::NamespaceInternal)
            && complete_r_line(&sess, "tools::toTitle", 14)
                .iter()
                .any(|c| c.display == "toTitleCase")
            && complete_r_line(&sess, "parallel::detect", 16)
                .iter()
                .any(|c| c.display == "detectCores")
            && complete_r_line(&sess, "no_such_pkg::foo", 16).is_empty()
            && complete_r_line(&sess, "::foo", 5).is_empty(),
        "pkg:: and pkg::: completions",
    )?;

    let d_cols = complete_r_line(&sess, "df_tab$Sep", 10);
    let mut stale_env_sess = RSession::with_in_memory_io(Vec::new());
    stale_env_sess.vm.set_var(
        rook_eval::vm::Vm::GLOBAL_ENV,
        "stale_e".to_owned(),
        rook_eval::value::RVal::Env(99_999),
    );
    ensure(
        d_cols.len() == 2
            && shared_insert_prefix(&d_cols) == "al."
            && complete_r_line(&sess, "unnamed_lst$a", 13).is_empty()
            && complete_r_line(&sess, "env_tab$alp", 11)
                .first()
                .is_some_and(|c| c.display == "alpha_key")
            && complete_r_line(&sess, "plain_num$a", 11).is_empty()
            && complete_r_line(&sess, "unknown_obj_zzz$a", 17).is_empty()
            && complete_r_line(&stale_env_sess, "stale_e$a", 9).is_empty()
            && complete_r_line(&sess, "$a", 2).is_empty(),
        "obj$ member completions",
    )?;

    ensure(
        complete_r_line(&sess, "p_s4@full", 9)
            .first()
            .is_some_and(|c| c.display == "full_name" && c.kind == CompletionKind::AtSlot)
            && complete_r_line(&sess, "s7_like@", 8)
                .first()
                .is_some_and(|c| c.display == "prop_x")
            && complete_r_line(&sess, "null_v@x", 8).is_empty()
            && complete_r_line(&sess, "unknown_obj_zzz@x", 17).is_empty()
            && complete_r_line(&sess, "@x", 2).is_empty(),
        "obj@ S4/S7 slot completions",
    )
}

/// Verifies [`complete_r_line`] across closure/builtin formal parameter tags, nested delimiters, and keywords.
#[test]
fn tab_completion_covers_call_formals_nested_delimiters_and_keywords() -> RookResult<()> {
    let sess = make_tab_completion_session()?;
    let cl_args = complete_r_line(&sess, "my_closure(", 11);
    ensure(
        cl_args.len() == 2
            && cl_args.first().is_some_and(|c| c.display == "alpha_arg = ")
            && shared_insert_prefix(&cl_args).is_empty(),
        "closure formal parameter completion excludes ...",
    )?;
    ensure(
        complete_r_line(&sess, "my_closure(alpha_arg = 1, be", 28)
            .iter()
            .any(|c| c.display == "beta_arg = " && c.kind == CompletionKind::ArgumentTag)
            && complete_r_line(&sess, "my_closure(1, beta_arg = my_cl", 30)
                .iter()
                .all(|c| c.kind == CompletionKind::SymbolOrKeyword)
            && complete_r_line(&sess, "my_closure(alpha_arg = my_cl", 28)
                .iter()
                .all(|c| c.kind == CompletionKind::SymbolOrKeyword),
        "named argument tag vs value position",
    )?;
    for tag_line in [
        ("my_closure(1 != 2, 1 <= 2, 1 >= 2, be", 37_usize),
        ("my_closure(1 != be", 18),
        ("my_closure(1 == be", 18),
        ("my_closure(x[1, (2)], {a <- 1}, be", 34),
        (
            "my_closure(\"a(b\", c(1, 2), plain_num[1], {1 == 1}, be",
            53,
        ),
    ] {
        ensure(
            complete_r_line(&sess, tag_line.0, tag_line.1)
                .iter()
                .any(|c| c.display == "beta_arg = "),
            tag_line.0,
        )?;
    }
    for empty_line in [
        ("my_closure(x]", 13_usize),
        ("my_closure([1 + (", 17),
        ("my_closure({1 + (", 17),
        ("my_closure([", 12),
        ("my_closure({", 12),
        ("(1 + ", 5),
        ("plain_num(", 10),
        ("abs(", 4),
    ] {
        ensure(
            complete_r_line(&sess, empty_line.0, empty_line.1).is_empty(),
            empty_line.0,
        )?;
    }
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
        ensure(
            !complete_r_line(&sess, call_prefix, call_prefix.len()).is_empty(),
            call_prefix,
        )?;
    }
    ensure(
        complete_r_line(&sess, "func", 4)
            .iter()
            .any(|c| c.display == "function"),
        "keyword function completion",
    )
}

/// Verifies [`RawAnsiTtyEditor`] across UTF-8 editing, cursor moves, history, `Tab`, `Ctrl-R`, `Ctrl-C`, and `EOF`.
#[test]
fn raw_ansi_editor_covers_utf8_editing_history_search_and_eof() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    let _ = sess.eval_source(
        FileId::MIN,
        "xy_one <- 10L; xy_two <- 20L; unique_sym_xyz <- 99L",
    )?;

    let mut ansi_stream: Vec<u8> = Vec::new();
    ansi_stream.extend_from_slice(b"\x7f\x1b[D\x1b[C\x1b[B\x1b[3~");
    ansi_stream.extend_from_slice(&[0xC0, 0xAF]);
    ansi_stream.extend_from_slice("xα∑🦀".as_bytes());
    ansi_stream
        .extend_from_slice(b"\x04\x1b[C\x1b[3~\x1b[D\x7f\x1b[C\x1b[H\x04\x1b[F\x01\x05\x07\r");
    ansi_stream.extend_from_slice(b"\x1b[A\x1b[A\x1b[A\x1b[B\x1b[B\x1b[Bxy_o\t\n");
    ansi_stream.extend_from_slice(b"xy\t\t\x15unique_s\t\x01\x1b[3~\x1b[3X\x1b[Z\x1bX\x05\x0b\n");
    ansi_stream.extend_from_slice(b"\x12xy_xz\x7f\x08\x12\n");
    ansi_stream.extend_from_slice(b"\x12uni\x1b\x03");
    ansi_stream.extend_from_slice(b"\x12xy\x03");
    ansi_stream.extend_from_slice(b"\x1b[A\x1b[A\x1b[B\x15zzz_nomatch\t\n");
    ansi_stream.push(0x04);
    ansi_stream.extend_from_slice(b"trailing_eof_line");

    let mut ansi_cursor = Cursor::new(ansi_stream);
    let mut editor = RawAnsiTtyEditor::new(&mut ansi_cursor);
    editor.set_history_entries(vec!["seed_first <- 1L".to_owned()]);
    editor.record_history("");
    editor.record_history("xy_one + 5L");
    ensure(editor.history_entries().len() == 2, "initial ANSI history")?;

    let mut tty_out = Vec::new();
    ensure(
        matches!(
            editor.read_repl_line("rook> ", &sess, &mut tty_out)?,
            TtyReadOutcome::Line(_)
        ) && editor.read_repl_line("rook> ", &sess, &mut tty_out)?
            == TtyReadOutcome::Line("xy_one".to_owned())
            && editor.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line("nique_sym_xyz".to_owned())
            && editor.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line("xy_one + 5L".to_owned())
            && editor.read_repl_line("rook> ", &sess, &mut tty_out)? == TtyReadOutcome::Interrupt
            && editor.read_repl_line("rook> ", &sess, &mut tty_out)? == TtyReadOutcome::Interrupt
            && editor.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line("zzz_nomatch".to_owned())
            && editor.read_repl_line("rook> ", &sess, &mut tty_out)? == TtyReadOutcome::Eof
            && editor.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line("trailing_eof_line".to_owned())
            && editor.read_repl_line("rook> ", &sess, &mut tty_out)? == TtyReadOutcome::Eof,
        "all RawAnsiTtyEditor keystroke lines matched",
    )?;

    for partial_bytes in [
        vec![0xC3],
        vec![0x1B],
        vec![0x1B, b'['],
        vec![0x1B, b'[', b'3'],
    ] {
        let mut trunc_cur = Cursor::new(partial_bytes);
        let mut trunc_ed = RawAnsiTtyEditor::new(&mut trunc_cur);
        ensure(
            trunc_ed.read_repl_line("rook> ", &sess, &mut tty_out)? == TtyReadOutcome::Eof,
            "truncated escape/UTF-8 at EOF",
        )?;
    }
    Ok(())
}

/// Verifies [`BufReadTtyAdapter`] and [`InMemoryTtyAdapter`] across all [`ScriptedTtyEvent`] variants.
#[test]
fn bufread_and_in_memory_tty_adapters_cover_all_scripted_events() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    let _ = sess.eval_source(
        FileId::MIN,
        "xy_one <- 10L; xy_two <- 20L; unique_sym_xyz <- 99L",
    )?;
    let mut tty_out = Vec::new();

    let mut cur_buf = Cursor::new(&b"1 + 1\n"[..]);
    let mut buf_tty = BufReadTtyAdapter::new(&mut cur_buf);
    buf_tty.set_history_entries(vec!["old".to_owned()]);
    buf_tty.record_history("");
    buf_tty.record_history("new");
    ensure(
        buf_tty.history_entries().len() == 2,
        "BufReadTtyAdapter history",
    )?;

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
            == TtyReadOutcome::Line("unique_sym_xyz".to_owned())
            && mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line("xy_".to_owned())
            && mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line("xy_".to_owned())
            && mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line("no_match_zzz".to_owned())
            && mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line("seed_cmd <- 7L".to_owned())
            && mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)?
                == TtyReadOutcome::Line(String::new())
            && mem_tty.read_repl_line("rook> ", &sess, &mut tty_out)? == TtyReadOutcome::Eof,
        "scripted Tab and Ctrl-R events",
    )
}

/// Verifies `rook repl` CLI flags (`--vanilla`, `--no-init-file`, `--no-environ`) and `.Renviron` parsing.
#[test]
fn repl_cli_flags_and_renviron_parser_cover_all_branches() -> RookResult<()> {
    ensure(
        parse_rook_args(&[
            "rook".to_owned(),
            "repl".to_owned(),
            "--vanilla".to_owned(),
            "-O1".to_owned(),
        ])? == RookCommand::Repl {
            opt_level: OptLevel::O1,
            init_opts: ReplInitOptions::vanilla(),
        } && parse_rook_args(&[
            "rook".to_owned(),
            "repl".to_owned(),
            "--no-init-file".to_owned(),
            "--no-environ".to_owned(),
        ])? == RookCommand::Repl {
            opt_level: OptLevel::O2,
            init_opts: ReplInitOptions {
                no_environ: true,
                no_init_file: true,
                no_history: false,
            },
        } && parse_rook_args(&["rook".to_owned(), "repl".to_owned(), "--bad".to_owned()]).is_err(),
        "rook repl CLI flags",
    )?;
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
        "parse_renviron_text edge cases",
    )
}

/// Verifies `.Renviron`/`.Rprofile`/`.First`/`.Last`, multi-line `+ `, `.Last.value`, and history auto-save.
#[test]
fn repl_full_interactive_lifecycle_and_history_autosave_succeed() -> RookResult<()> {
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
        ScriptedTtyEvent::Line("bad_partial <- (1 +".to_owned()),
        ScriptedTtyEvent::Interrupt,
        ScriptedTtyEvent::Line("add_fn <- function(a,".to_owned()),
        ScriptedTtyEvent::Line("                   b) {".to_owned()),
        ScriptedTtyEvent::Line("  a + b".to_owned()),
        ScriptedTtyEvent::Line("}".to_owned()),
        ScriptedTtyEvent::Line("10L |>".to_owned()),
        ScriptedTtyEvent::Line("  add_fn(32L)".to_owned()),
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
    let saved_hist = sess.vm.io_host.vfs.read_file(".rook_history")?;
    ensure(
        rendered.contains("FIRST_HOOK")
            && rendered.contains("+ ")
            && rendered.contains("[1] 42")
            && rendered.contains("[1] 50")
            && rendered.contains("from_home cwd_override TRUE")
            && rendered.contains("##------ MARK ------##")
            && rendered.contains("[1] 0")
            && rendered.contains("LAST_HOOK")
            && String::from_utf8_lossy(&saved_hist).contains("add_fn"),
        "full REPL lifecycle and auto-saved history",
    )
}

/// Verifies `.First`/`.Last` error diagnostics, `--vanilla` mode, and `history`/`timestamp` builtins.
#[test]
fn repl_error_hooks_vanilla_mode_and_history_builtins_succeed() -> RookResult<()> {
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
    let mut empty_sess = RSession::with_in_memory_io(Vec::new());
    run_repl_with_port(
        OptLevel::O0,
        ReplInitOptions::default(),
        &mut empty_sess,
        &mut InMemoryTtyAdapter::new(vec![ScriptedTtyEvent::Line(":q".to_owned())]),
        &mut Vec::new(),
    )?;
    for raw_in in [&b""[..], &b"quit()\n"[..], &b"1L + 1L\nq()\n"[..]] {
        run_repl_with_options(
            OptLevel::O0,
            ReplInitOptions::vanilla(),
            &mut Cursor::new(raw_in),
            &mut Vec::new(),
        )?;
    }
    verify_history_builtins_branches()
}

/// Verifies `I/O` failure propagation across all [`TtyLinePort`] adapters.
#[test]
fn repl_tty_adapters_propagate_read_write_and_flush_faults() -> RookResult<()> {
    let empty_sess = RSession::with_in_memory_io(Vec::new());
    let mut fail_rd_buf = FailingReplReader;
    let mut cur_ok = Cursor::new(&b"1\n"[..]);
    let mut fail_rd_raw = FailingReplReader;
    let mut cur_nl0 = Cursor::new(b"\n".to_vec());
    let mut cur_nl1 = Cursor::new(b"\n".to_vec());
    ensure(
        BufReadTtyAdapter::new(&mut fail_rd_buf)
            .read_repl_line("rook> ", &empty_sess, &mut Vec::new())
            .is_err()
            && BufReadTtyAdapter::new(&mut cur_ok)
                .read_repl_line(
                    "rook> ",
                    &empty_sess,
                    &mut FailingReplWriter {
                        writes_left: 0,
                        flushes_left: 99,
                    },
                )
                .is_err()
            && InMemoryTtyAdapter::new(vec![])
                .read_repl_line(
                    "rook> ",
                    &empty_sess,
                    &mut FailingReplWriter {
                        writes_left: 99,
                        flushes_left: 0,
                    },
                )
                .is_err()
            && RawAnsiTtyEditor::new(&mut fail_rd_raw)
                .read_repl_line("rook> ", &empty_sess, &mut Vec::new())
                .is_err()
            && RawAnsiTtyEditor::new(&mut cur_nl0)
                .read_repl_line(
                    "rook> ",
                    &empty_sess,
                    &mut FailingReplWriter {
                        writes_left: 0,
                        flushes_left: 99,
                    },
                )
                .is_err()
            && RawAnsiTtyEditor::new(&mut cur_nl1)
                .read_repl_line(
                    "rook> ",
                    &empty_sess,
                    &mut FailingReplWriter {
                        writes_left: 1,
                        flushes_left: 99,
                    },
                )
                .is_err(),
        "adapter read/write/flush failures propagate",
    )
}

/// Verifies `run_repl_with_port` output and `.First`/`.Last` hook writer error propagation.
#[test]
fn repl_lifecycle_and_hook_writers_propagate_io_faults() -> RookResult<()> {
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
        let _ = run_repl_with_port(
            OptLevel::O0,
            ReplInitOptions::default(),
            &mut s_io,
            &mut t_io,
            &mut FailingReplWriter {
                writes_left: writes_budget,
                flushes_left: 99,
            },
        );
    }
    for (profile_src, budget) in [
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
        ensure(
            run_repl_with_port(
                OptLevel::O0,
                ReplInitOptions::default(),
                &mut s_hk,
                &mut t_hk,
                &mut FailingReplWriter {
                    writes_left: budget,
                    flushes_left: 99,
                },
            )
            .is_err(),
            "hook output/diagnostic write failure",
        )?;
    }
    Ok(())
}

/// Exercises every success and error branch of `history`, `savehistory`, `loadhistory`, and `timestamp`.
///
/// # Returns
/// `Ok(())` when all builtin branches pass.
///
/// # Errors
/// Returns [`RookError`] on unexpected evaluation failure.
fn verify_history_builtins_branches() -> RookResult<()> {
    let mut h_sess = RSession::with_in_memory_io(Vec::new());
    let _ = h_sess
        .vm
        .io_host
        .vfs
        .create_dir("/ occupied_dir", true, 0o755);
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
