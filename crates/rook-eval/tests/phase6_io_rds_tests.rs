// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 6 integration tests for virtualized connections, text/CSV/binary I/O,
//! `Sys.*`/`file.*`/`dir.*`/subprocesses, and clean-room `RDS` v3 & `RData` serialization.
#![allow(clippy::too_many_lines, clippy::needless_raw_string_hashes)]

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::fast_plan::BaseGuardEpoch;
use rook_eval::value::{ClosureVal, CompactSeqMode, EvalOutput, FormalSpec, RAttrs, RVal};
use rook_eval::vm::{EnvGenId, default_clock_for_target};
use rook_rt::{
    CompactSeqDesc, CompressionKind, ConnectionBackend, HostIoBundle, InMemoryHostAdapter,
    ProcessSpawnResult, RdsAttrs, RdsEnvDef, RdsEnvRef, RdsFormatVersion, RdsValue, RdsWireFormat,
    VfsPort, encode_rdata, zip_build_single_entry,
};
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::rc::Rc;
use std::thread;
use std::time::Duration;

/// Evaluates `src` in a deterministic in-memory [`RSession`] and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R source snippet.
///
/// # Returns
/// Pair `(EvalOutput, captured_stdout)`.
///
/// # Errors
/// Propagates lexical, parse, or runtime errors.
fn run_mem_r(src: &str) -> RookResult<(EvalOutput, String)> {
    let mut session = RSession::with_in_memory_io(Vec::new());
    let out = session.eval_source(FileId::MIN, src)?;
    let stdout = session.take_stdout();
    Ok((out, stdout))
}

/// Evaluates `src` in `session` expecting a named `list` of `TRUE` logical assertions.
///
/// # Arguments
/// * `session` - Mutable [`RSession`].
/// * `src` - UTF-8 R snippet returning a named `list` of boolean assertions.
///
/// # Returns
/// Captured stdout string.
///
/// # Errors
/// Names the first failing check if any list element is not `TRUE`.
fn assert_session_checks(session: &mut RSession, src: &str) -> RookResult<String> {
    let out = session.eval_source(FileId::MIN, src)?;
    let stdout = session.take_stdout();
    let RVal::List(lb) = &out.value else {
        return Err(RookError::ToolQualityGate {
            tool: "phase6_io_rds_tests",
            message: format!("expected RVal::List, got {:?}", out.value),
        });
    };
    let names = lb.attrs.names.clone().unwrap_or_default();
    for (idx, elem) in lb.elems.iter().enumerate() {
        if *elem != RVal::scalar_bool(true) {
            let nm = names
                .get(idx)
                .and_then(Option::as_deref)
                .unwrap_or("<unnamed>");
            return Err(RookError::ToolQualityGate {
                tool: "phase6_io_rds_tests",
                message: format!("check '{nm}' (#{idx}) failed: got {elem:?}"),
            });
        }
    }
    Ok(stdout)
}

/// Evaluates `src` in a fresh in-memory [`RSession`] expecting a named `list` of `TRUE` assertions.
///
/// # Arguments
/// * `src` - UTF-8 R snippet returning a named `list` of boolean assertions.
///
/// # Returns
/// Captured stdout string.
///
/// # Errors
/// Propagates the first failing check.
fn assert_checks(src: &str) -> RookResult<String> {
    let mut session = RSession::with_in_memory_io(Vec::new());
    assert_session_checks(&mut session, src)
}

/// Verifies Phase 6.1 connection constructors, typestate/generational lifecycle, `sink`,
/// `capture.output`, compressed streams, `.zip` `unz`, `url`, `pipe`, sockets, and `WASM` `E0908` guards.
///
/// # Returns
/// `Ok(())` when all assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn phase6_1_connections_sinks_capture_output_codecs_sockets_and_wasm_guards() -> RookResult<()> {
    // Verify default_clock_for_target across freestanding WASM, WASI, and native targets.
    let wasm_clk = default_clock_for_target("wasm32", "unknown");
    let posix_wasi_clock = default_clock_for_target("wasm32", "wasi");
    let wasm64_clk = default_clock_for_target("wasm64", "unknown");
    let native_clk = default_clock_for_target("x86_64", "linux");
    ensure(
        wasm_clk.now().wall_epoch_seconds >= 1_700_000_000.0
            && posix_wasi_clock.now().wall_epoch_seconds > 1_000_000_000.0
            && wasm64_clk.now().wall_epoch_seconds >= 1_700_000_000.0
            && native_clk.now().wall_epoch_seconds > 1_000_000_000.0,
        "default_clock_for_target mismatch",
    )?;

    // Build custom InMemoryHostAdapter with a `.zip` fixture and an HTTP URL fixture.
    let mut mem = InMemoryHostAdapter::new(false);
    let zip_bytes = zip_build_single_entry("inner/hello.txt", b"zip-line-1\nzip-line-2\n", true);
    mem.vfs
        .write_file("/workspace/archive.zip", &zip_bytes, false)?;
    mem.vfs
        .write_file("/workspace/local_url.txt", b"from-file-url\n", false)?;
    mem.sockets.insert_url_fixture(
        "https://rook.example/data.txt",
        b"remote-line-1\nremote-line-2\n".to_vec(),
    );
    let bundle = HostIoBundle {
        vfs: Box::new(mem.vfs),
        env: Box::new(mem.env),
        clock: Box::new(mem.clock),
        sockets: Box::new(mem.sockets),
        process: Box::new(mem.process),
    };
    let mut session = RSession::with_host_io(Vec::new(), bundle);

    let _ = assert_session_checks(
        &mut session,
        r#"
        # Standard streams & metadata
        s_in <- stdin()
        s_out <- stdout()
        s_err <- stderr()
        sum_in <- summary(s_in)
        flush(s_out)
        close_std_err <- tryCatch({ close(s_in); FALSE }, error = function(e) TRUE)

        # File, gzfile, bzfile, xzfile, fifo, anonymous scratch file("")
        f_unopened <- file("plain.txt")
        was_closed <- !isOpen(f_unopened)
        open(f_unopened, "w+")
        now_open_r <- isOpen(f_unopened, "r")
        now_open_w <- isOpen(f_unopened, "w")
        bad_rw_err <- tryCatch({ isOpen(f_unopened, "invalid"); FALSE }, error = function(e) TRUE)
        writeLines(c("alpha", "beta", "gamma"), f_unopened)
        pos_after_write <- seek(f_unopened, NA)
        old_pos <- seek(f_unopened, 6, "start")
        seek(f_unopened, 0, "current")
        truncate(f_unopened)
        seek(f_unopened, 0, "start")
        trunc_lines <- readLines(f_unopened)
        pushBack(c("pb1", "pb2"), f_unopened)
        pb_len <- pushBackLength(f_unopened)
        pb_read <- readLines(f_unopened, n = 2L)
        seek_ok <- isSeekable(f_unopened)
        inc_before <- isIncomplete(f_unopened)
        got_con <- getConnection(as.integer(f_unopened))
        show_open <- showConnections(all = FALSE)
        show_all <- showConnections(all = TRUE)
        printed_con <- capture.output(print(f_unopened))
        close(f_unopened)

        # Generational stale handle rejection (ABA protection!)
        anon <- file("")
        stale_err <- tryCatch({ isOpen(f_unopened); FALSE }, error = function(e) TRUE)
        close(anon)

        # Compressed file streams (gzfile, bzfile, xzfile, fifo)
        for (ctor_info in list(list(gzfile, "t.gz"), list(bzfile, "t.bz2"), list(xzfile, "t.xz"), list(fifo, "t.fifo"))) {
            fn_ctor <- ctor_info[[1L]]
            p <- ctor_info[[2L]]
            c_w <- fn_ctor(p, "wb")
            writeLines(c("c1", "c2"), c_w)
            close(c_w)
        }
        gz_back <- readLines(gzfile("t.gz", "rb"))
        bz_back <- readLines(bzfile("t.bz2", "rb"))
        xz_back <- readLines(xzfile("t.xz", "rb"))
        auto_gz_back <- readLines("t.gz")

        # unz(), url(), pipe()
        z_con <- unz("archive.zip", "inner/hello.txt")
        open(z_con, "r")
        z_lines <- readLines(z_con)
        close(z_con)

        u_file <- url("file:///workspace/local_url.txt", "r")
        u_file_lines <- readLines(u_file)
        close(u_file)

        u_http <- url("https://rook.example/data.txt")
        u_http_lines <- readLines(u_http)

        p_in <- pipe("echo piped_hello", "r")
        p_lines <- readLines(p_in)
        close(p_in)
        p_out <- pipe("cat", "w")
        writeLines("into_pipe", p_out)
        close(p_out)

        # textConnection (input, quoted output var, NSE unquoted output var, append, NULL + textConnectionValue, local)
        tc_in <- textConnection(c("row1", "row2"))
        tc_in_read <- readLines(tc_in)
        wrong_tcv_err <- tryCatch({ textConnectionValue(tc_in); FALSE }, error = function(e) TRUE)
        close(tc_in)

        tc_out <- textConnection("captured_var", "w")
        writeLines(c("v1", "v2"), tc_out)
        close(tc_out)
        tc_app <- textConnection("captured_var", "a")
        cat("v3", file = tc_app)
        close(tc_app)

        tc_nse <- textConnection(nse_captured, "w")
        writeLines("nse_ok", tc_nse)
        close(tc_nse)

        tc_null <- textConnection(NULL, "w")
        cat("line_a\npartial_b", file = tc_null)
        tc_null_val <- textConnectionValue(tc_null)
        close(tc_null)

        local_fn <- function() {
            tc_l <- textConnection("loc_v", "w", local = TRUE)
            writeLines("inside_fn", tc_l)
            close(tc_l)
            loc_v
        }
        loc_res <- local_fn()

        # rawConnection, rawConnectionValue, gzcon, memCompress, memDecompress
        rc_w <- rawConnection(raw(0L), "wb")
        writeChar("raw_ok", rc_w, eos = NULL)
        raw_bytes <- rawConnectionValue(rc_w)
        wrong_rcv_err <- tryCatch({ rawConnectionValue(s_in); FALSE }, error = function(e) TRUE)
        wrong_tcv_raw <- tryCatch({ textConnectionValue(rc_w); FALSE }, error = function(e) TRUE)
        close(rc_w)

        rc_r <- rawConnection(raw_bytes, "rb")
        raw_str <- readChar(rc_r, 6L)
        close(rc_r)

        rc_gz_sink <- rawConnection(raw(0L), "wb")
        gzc_w <- gzcon(rc_gz_sink)
        writeLines(c("gzcon_1", "gzcon_2"), gzc_w)
        flush(gzc_w)
        gz_payload <- rawConnectionValue(rc_gz_sink)
        close(gzc_w)
        close(rc_gz_sink)

        rc_gz_src <- rawConnection(gz_payload, "rb")
        gzc_r <- gzcon(rc_gz_src)
        gzc_lines <- readLines(gzc_r)
        close(gzc_r)
        close(rc_gz_src)

        mc_gz <- memCompress("compress_me", "gzip")
        md_gz <- memDecompress(mc_gz, "gzip", asChar = TRUE)
        mc_bz <- memCompress(charToRaw("bz_data"), "bzip2")
        md_bz <- rawToChar(memDecompress(mc_bz, "unknown", asChar = FALSE))
        mc_xz <- memCompress("xz_data", "xz")
        md_xz <- memDecompress(mc_xz, "xz", asChar = TRUE)
        mc_none <- memCompress("plain_data", "none")
        md_none <- memDecompress(mc_none, "none", asChar = TRUE)

        # Virtual TCP serverSocket, socketConnection, socketAccept, socketSelect
        srv <- serverSocket(0L)
        srv_port <- attr(srv, "port")
        cli <- socketConnection("localhost", port = srv_port, open = "a+")
        acc <- socketAccept(srv, open = "a+")
        sel_before <- socketSelect(list(cli, acc), write = c(TRUE, FALSE))
        writeLines("tcp_hello", cli)
        sel_after <- socketSelect(list(acc), write = FALSE)
        tcp_msg <- readLines(acc, n = 1L)
        bad_acc_err <- tryCatch({ socketAccept(cli); FALSE }, error = function(e) TRUE)
        close(cli)
        close(acc)
        close(srv)

        # sink() (output + split + message) & capture.output() (including error unwind!)
        empty_sink_err <- tryCatch({ sink(); FALSE }, error = function(e) TRUE)
        sink("sink_out.txt", split = TRUE)
        sn_1 <- sink.number()
        cat("diverted_line\n")
        sink()
        sn_0 <- sink.number()
        sink_file_lines <- readLines("sink_out.txt")

        msg_tc <- textConnection("msg_captured", "w")
        split_msg_err <- tryCatch({ sink(msg_tc, type = "message", split = TRUE); FALSE }, error = function(e) TRUE)
        sink(msg_tc, type = "message")
        sn_msg_active <- sink.number("message")
        message("hello_msg")
        warning("hello_warn")
        cat("stderr_cat\n", file = stderr())
        sink(type = "message")
        sn_msg_reset <- sink.number("message")
        close(msg_tc)

        cap_vec <- capture.output({
            print(1L:3L)
            cat("extra_cat\n")
        })
        capture.output(cat("to_cap_file\n"), file = "cap_f.txt")
        capture.output(cat("appended_cap\n"), file = "cap_f.txt", append = TRUE)
        cap_file_back <- readLines("cap_f.txt")
        cap_msg <- capture.output(message("m_in_cap"), type = "message")
        unwind_ok <- tryCatch({ capture.output(stop("boom")); FALSE }, error = function(e) sink.number() == 0L)

        # closeAllConnections()
        tmp_c <- file("left_open.txt", "w")
        closeAllConnections()

        list(
            std_classes = inherits(s_in, "terminal") && inherits(s_in, "connection") && sum_in$description == "stdin",
            close_std_err = close_std_err,
            lifecycle = was_closed && now_open_r && now_open_w && bad_rw_err && seek_ok && !inc_before,
            seek_trunc = pos_after_write > 6 && old_pos > 0 && identical(trunc_lines, "alpha"),
            pushback = pb_len == 2L && identical(pb_read, c("pb1", "pb2")),
            introspect = inherits(got_con, "file") && nrow(show_open) >= 1L && nrow(show_all) >= 4L && length(printed_con) >= 7L,
            stale_err = stale_err,
            compressed_files = identical(gz_back, c("c1", "c2")) && identical(bz_back, c("c1", "c2")) && identical(xz_back, c("c1", "c2")) && identical(auto_gz_back, c("c1", "c2")),
            unz_url_pipe = identical(z_lines, c("zip-line-1", "zip-line-2")) && identical(u_file_lines, "from-file-url") && identical(u_http_lines, c("remote-line-1", "remote-line-2")) && identical(p_lines, "piped_hello"),
            text_conns = identical(tc_in_read, c("row1", "row2")) && wrong_tcv_err && identical(captured_var, c("v1", "v2", "v3")) && identical(nse_captured, "nse_ok") && identical(tc_null_val, c("line_a", "partial_b")) && identical(loc_res, "inside_fn"),
            raw_and_gzcon = raw_str == "raw_ok" && wrong_rcv_err && wrong_tcv_raw && identical(gzc_lines, c("gzcon_1", "gzcon_2")),
            mem_codecs = md_gz == "compress_me" && md_bz == "bz_data" && md_xz == "xz_data" && md_none == "plain_data",
            sockets = identical(sel_before, c(TRUE, FALSE)) && identical(sel_after, TRUE) && identical(tcp_msg, "tcp_hello") && bad_acc_err,
            sinks = empty_sink_err && sn_1 == 1L && sn_0 == 0L && identical(sink_file_lines, "diverted_line") && split_msg_err && sn_msg_active >= 3L && sn_msg_reset == 2L && length(msg_captured) >= 3L,
            capture = length(cap_vec) == 2L && identical(cap_file_back, c("to_cap_file", "appended_cap")) && identical(cap_msg, "m_in_cap") && unwind_ok,
            closed_all = nrow(showConnections()) == 0L
        )
        "#,
    )?;

    // Freestanding WASM guest session must raise E0908 cleanly on network & process operations while VFS works!
    let mut wasm_sess = RSession::with_host_io(Vec::new(), HostIoBundle::in_memory_wasm_guest());
    let _ = assert_session_checks(
        &mut wasm_sess,
        r#"
        writeLines("wasm_vfs_ok", "w.txt")
        vfs_ok <- identical(readLines("w.txt"), "wasm_vfs_ok")
        u_file_w <- url("file:///workspace/w.txt", "r")
        u_file_ok <- identical(readLines(u_file_w), "wasm_vfs_ok")
        close(u_file_w)
        u_err <- tryCatch({ url("https://example.com"); FALSE }, error = function(e) TRUE)
        p_err <- tryCatch({ pipe("echo hi"); FALSE }, error = function(e) TRUE)
        s_err <- tryCatch({ serverSocket(0L); FALSE }, error = function(e) TRUE)
        c_err <- tryCatch({ socketConnection("localhost", 80L); FALSE }, error = function(e) TRUE)
        sys_err <- tryCatch({ system("echo hi"); FALSE }, error = function(e) TRUE)
        sys2_err <- tryCatch({ system2("echo", "hi"); FALSE }, error = function(e) TRUE)
        list(
            sysname = Sys.info()[["sysname"]] == "WASM",
            vfs_ok = vfs_ok && u_file_ok,
            e0908_guards = u_err && p_err && s_err && c_err && sys_err && sys2_err
        )
        "#,
    )?;

    Ok(())
}

/// Verifies Phase 6.2 text (`readLines`, `writeLines`, `readChar`, `writeChar`, `scan`, `count.fields`),
/// delimited (`read.table`/`read.csv*`/`read.delim*`, `write.table`/`write.csv*`), binary (`writeBin`/`readBin`
/// including `0x7ff0_0000_0000_07a2` `NA_real_` preservation), and script (`source`, `sys.source`, `parse`,
/// `str2lang`, `str2expression`, `dump`, `dput`, `dget`) builtins.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn phase6_2_text_csv_binary_and_script_io_builtins() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        # readLines (incomplete warning, ok = FALSE shortfall error) & readChar / writeChar
        cat("only_one_no_nl", file = "inc.txt")
        warned_inc <- tryCatch({ readLines("inc.txt", warn = TRUE); FALSE }, warning = function(w) TRUE)
        short_err <- tryCatch({ readLines("inc.txt", n = 3L, ok = FALSE); FALSE }, error = function(e) TRUE)

        raw_wc <- writeChar(c("ab", "cd"), raw(0L), nchars = c(3L, 1L), eos = "")
        rc_back <- readChar(raw_wc, c(4L, 2L))
        writeChar("héllo", "utf8_char.bin", eos = NULL)
        uchars <- readChar("utf8_char.bin", 5L, useBytes = FALSE)
        ubytes <- readChar("utf8_char.bin", c(2L, NA_integer_), useBytes = TRUE)

        # count.fields & scan (atomic + list `what`, hex raw, dec = ',', errors)
        cf <- count.fields(text = c("1 2 3", '# comment', "", "4 5"))
        sc_dbl <- scan(text = "1,5;2,5;NA", sep = ";", dec = ",")
        sc_int <- scan(text = "10 20 30", what = integer(), n = 2L)
        sc_lgl <- scan(text = "TRUE FALSE NA", what = logical())
        sc_chr <- scan(text = "'hello' 'NA' NA", what = character())
        sc_raw <- scan(text = "0a ff 10", what = raw())
        sc_lst <- scan(
            text = "1 alice 9.5\n2 bob 8.0",
            what = list(id = 0L, user = "", score = 0.0),
            flush = TRUE
        )
        sc_err1 <- tryCatch({ scan(text = "bad", what = integer()); FALSE }, error = function(e) TRUE)
        sc_err2 <- tryCatch({ scan(text = "bad", what = logical()); FALSE }, error = function(e) TRUE)
        sc_err3 <- tryCatch({ scan(text = "bad", what = double()); FALSE }, error = function(e) TRUE)
        sc_err4 <- tryCatch({ scan(text = "zz", what = raw()); FALSE }, error = function(e) TRUE)

        # read.table / read.csv / read.csv2 / read.delim / read.delim2 & write.table / write.csv / write.csv2
        df_orig <- data.frame(
            flag = c(TRUE, FALSE, NA),
            cnt = c(10L, NA_integer_, -5L),
            val = c(1.5, NA_real_, NaN),
            inf_v = c(Inf, -Inf, 0.25),
            txt = c("hello, \"R\"", "plain", NA_character_),
            grp = factor(c("low", "high", "low"))
        )
        write.csv(df_orig, "t1.csv", row.names = FALSE)
        df_csv <- read.csv("t1.csv")

        write.csv2(df_orig, "t2.csv", row.names = TRUE)
        df_csv2 <- read.csv2("t2.csv", row.names = 1L)

        write.table(df_orig, "t3.tsv", sep = "\t", row.names = c("r1", "r2", "r3"), col.names = NA)
        df_tsv <- read.delim("t3.tsv", row.names = 1L)
        df_d2 <- read.delim2(text = "a\tb\n1,5\t2,5")

        mat_csv_out <- capture.output(write.table(matrix(1:4, 2, 2), col.names = FALSE, row.names = FALSE))
        col_drop <- read.csv(text = "a,b,c\n1,x,TRUE\n2,y,FALSE", colClasses = c("integer", "NULL", "logical"))
        bad_rn_err <- tryCatch({ read.csv(text = "a,b\n1,2", row.names = 9L); FALSE }, error = function(e) TRUE)
        bad_cn_err <- tryCatch({ read.csv(text = "a,b\n1,2", col.names = "only_one"); FALSE }, error = function(e) TRUE)
        e1303_err <- tryCatch({ read.table(text = "a b\n1 2\n3"); FALSE }, error = function(e) TRUE)

        # writeBin & readBin across all atomic types, sizes (1, 2, 4, 8), signed/unsigned, endianness, and 1954 NA_real_!
        b_dbl <- writeBin(c(1.25, NA_real_, NaN), raw(0L), endian = "big")
        # In big-endian IEEE-754, element 2 (bytes 9..16) must be 0x7ff0_0000_0000_07a2!
        na_wire_ok <- identical(b_dbl[9:16], as.raw(c(0x7fL, 0xf0L, 0x00L, 0x00L, 0x00L, 0x00L, 0x07L, 0xa2L)))
        r_dbl <- readBin(b_dbl, "double", n = 3L, endian = "big")

        b_f32 <- writeBin(c(2.5, NA_real_, NaN), raw(0L), size = 4L, endian = "little")
        r_f32 <- readBin(b_f32, numeric(), n = 3L, size = 4L, endian = "little")

        b_i1 <- writeBin(c(-5L, 200L), raw(0L), size = 1L)
        r_i1_s <- readBin(b_i1, "integer", n = 2L, size = 1L, signed = TRUE)
        r_i1_u <- readBin(b_i1, "int", n = 2L, size = 1L, signed = FALSE)

        b_i2 <- writeBin(c(-300L, 1024L), raw(0L), size = 2L, endian = "swap")
        r_i2_s <- readBin(b_i2, integer(), n = 2L, size = 2L, signed = TRUE, endian = "big")
        r_i2_u <- readBin(b_i2, integer(), n = 2L, size = 2L, signed = FALSE, endian = "big")

        writeBin(c(TRUE, FALSE, NA), "lgl.bin", size = 4L)
        r_lgl <- readBin("lgl.bin", "logical", n = 3L, size = 4L)

        b_cplx <- writeBin(complex(real = c(1.0, NA_real_), imaginary = c(-2.0, 3.0)), raw(0L))
        r_cplx <- readBin(b_cplx, "complex", n = 2L)

        b_chr <- writeBin(c("alpha", "beta"), raw(0L))
        r_chr <- readBin(b_chr, "character", n = 2L)

        b_raw <- writeBin(as.raw(c(1L, 2L, 3L)), raw(0L))
        r_raw <- readBin(b_raw, "raw", n = 2L)

        bin_errs <- tryCatch({ writeBin(1L, raw(0L), size = 3L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ writeBin(1.0, raw(0L), size = 2L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ writeBin(list(1), raw(0L)); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "unknown"); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "integer", size = 3L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "logical", size = 8L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "double", size = 2L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "raw", endian = "middle"); FALSE }, error = function(e) TRUE)

        # source, sys.source, parse, str2lang, str2expression, dump, dput, dget
        dir.create("scripts", recursive = TRUE)
        writeLines(c("inner_wd <- getwd()", "src_val <- 21L * 2L", "src_val"), "scripts/run_me.R")
        wd_before <- getwd()
        src_out <- capture.output(src_res <- source("scripts/run_me.R", local = TRUE, echo = TRUE, print.eval = TRUE, chdir = TRUE))
        wd_after <- getwd()

        writeLines("stop('fail_in_source')", "scripts/fail.R")
        wd_err_restored <- tryCatch({ source("scripts/fail.R", chdir = TRUE); FALSE }, error = function(e) getwd() == wd_before)

        sys_env <- new.env(parent = baseenv())
        sys.source("scripts/run_me.R", envir = sys_env, chdir = TRUE)

        parsed_1 <- parse(text = c("1 + 1", "2 + 2"), n = 1L)
        lang_node <- str2lang("x + 10L")
        expr_vec <- str2expression(c("u <- 5L", "u * 3L"))
        s2l_err <- tryCatch({ str2lang(c("a", "b")); FALSE }, error = function(e) TRUE) &&
            tryCatch({ str2lang("1; 2"); FALSE }, error = function(e) TRUE) &&
            tryCatch({ str2expression(123L); FALSE }, error = function(e) TRUE)

        dump_var <- list(k = 99L, label = "dumped")
        dump("dump_var", file = "dumped.R")
        dump_stdout <- capture.output(dump("dump_var", file = ""))
        rm(dump_var)
        source("dumped.R", local = TRUE)

        dput(list(a = 1L:3L, b = "hi"), file = "single.dput")
        dgot <- dget("single.dput")

        list(
            readlines_edge = warned_inc && short_err,
            char_io = identical(rc_back, c("ab ", "c")) && uchars == "héllo" && length(ubytes) == 2L && is.na(ubytes[2L]),
            scan_checks = identical(cf, c(3L, 2L)) && identical(sc_dbl[1:2], c(1.5, 2.5)) && is.na(sc_dbl[3L]) &&
                identical(sc_int, c(10L, 20L)) && identical(sc_lgl, c(TRUE, FALSE, NA)) &&
                identical(sc_chr, c("hello", NA_character_, NA_character_)) && length(sc_raw) == 3L &&
                identical(sc_lst$id, c(1L, 2L)) && identical(sc_lst$user, c("alice", "bob")) &&
                sc_err1 && sc_err2 && sc_err3 && sc_err4,
            csv_checks = nrow(df_csv) == 3L && is.character(df_csv$txt) && df_csv$txt[1L] == "hello, \"R\"" &&
                is.na(df_csv$val[2L]) && !is.nan(df_csv$val[2L]) && is.nan(df_csv$val[3L]) &&
                nrow(df_csv2) == 3L && identical(row.names(df_tsv), c("r1", "r2", "r3")) &&
                df_d2$a[1L] == 1.5 && length(mat_csv_out) == 2L && ncol(col_drop) == 2L &&
                bad_rn_err && bad_cn_err && e1303_err,
            bin_checks = na_wire_ok && r_dbl[1L] == 1.25 && is.na(r_dbl[2L]) && !is.nan(r_dbl[2L]) && is.nan(r_dbl[3L]) &&
                r_f32[1L] == 2.5 && is.na(r_f32[2L]) && !is.nan(r_f32[2L]) && is.nan(r_f32[3L]) &&
                identical(r_i1_s, c(-5L, -56L)) && identical(r_i1_u, c(251L, 200L)) &&
                identical(r_i2_s, c(-300L, 1024L)) && r_i2_u[1L] == 65236L &&
                identical(r_lgl, c(TRUE, FALSE, NA)) && Re(r_cplx[1L]) == 1.0 && is.na(Re(r_cplx[2L])) &&
                identical(r_chr, c("alpha", "beta")) && identical(r_raw, as.raw(c(1L, 2L))) && bin_errs,
            script_checks = src_res$value == 42L && inner_wd == "/workspace/scripts" && wd_after == wd_before &&
                wd_err_restored && sys_env$src_val == 42L && length(src_out) >= 2L &&
                typeof(parsed_1) == "expression" && length(parsed_1) == 1L && is.call(lang_node) &&
                typeof(expr_vec) == "expression" && length(expr_vec) == 2L && s2l_err &&
                dump_var$k == 99L && length(dump_stdout) >= 2L && identical(dgot$b, "hi")
        )
        "#,
    )?;
    Ok(())
}

/// Verifies Phase 6.3 (`getwd`, `setwd`, `file.*`, `dir.*`, `unlink`, `temp*`, `Sys.*`, `system*`)
/// and Phase 6.4 (`serialize`, `unserialize`, `saveRDS`, `readRDS`, `save`, `load` with cyclic environments,
/// `CompactSeq` `ALTREP` preservation, `EncodingTag`, `NA_real_` vs `NaN`, and `refhook`).
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn phase6_3_and_6_4_filesystem_sys_env_processes_and_rds_v3_serialization() -> RookResult<()> {
    let mut mem = InMemoryHostAdapter::new(false);
    let _ = mem.vfs.create_dir("/usr/bin", true, 0o755);
    mem.vfs.write_file("/usr/bin/rtool", b"bin", false)?;
    mem.process.handlers.insert(
        "fail_cmd".to_owned(),
        ProcessSpawnResult {
            exit_code: 3,
            stdout: b"bad_out\n".to_vec(),
            stderr: b"bad_err\n".to_vec(),
        },
    );
    let bundle = HostIoBundle {
        vfs: Box::new(mem.vfs),
        env: Box::new(mem.env),
        clock: Box::new(mem.clock),
        sockets: Box::new(mem.sockets),
        process: Box::new(mem.process),
    };
    let mut session = RSession::with_host_io(Vec::new(), bundle);

    let _ = assert_session_checks(
        &mut session,
        r#"
        # Paths, working directory, file.*, dir.*, octmode, temp*, Sys.glob
        fp_ok <- identical(file.path("a", c("b", "c"), fsep = "/"), c("a/b", "a/c")) &&
            length(file.path("a", character(0L))) == 0L
        pe_ok <- path.expand("~/proj") == "/home/rook/proj" && is.na(path.expand(NA_character_))
        bd_ok <- basename("/a/b/c.R") == "c.R" && dirname("/a/b/c.R") == "/a/b" &&
            basename("/") == "" && dirname("/") == "/" && dirname("bare.R") == "." &&
            basename("") == "" && dirname("") == ""

        dir.create("sub/deep", recursive = TRUE, mode = "0755")
        dup_dir_warn <- tryCatch({ dir.create("sub/deep", showWarnings = TRUE); FALSE }, warning = function(w) TRUE)
        old_wd <- setwd("sub")
        in_sub <- getwd() == "/workspace/sub"
        setwd(old_wd)

        fc_ok <- all(file.create("sub/f1.txt", "sub/f2.log", "sub/.hidden"))
        fc_warn <- tryCatch({ file.create("/no_such_dir/x.txt", showWarnings = TRUE); FALSE }, warning = function(w) TRUE)
        np_ok <- normalizePath("sub/f1.txt", mustWork = TRUE) == "/workspace/sub/f1.txt" &&
            tryCatch({ normalizePath("missing.xyz", mustWork = TRUE); FALSE }, error = function(e) TRUE) &&
            tryCatch({ normalizePath("missing.xyz", mustWork = NA); FALSE }, warning = function(w) TRUE)

        writeLines("part1", "sub/f1.txt")
        writeLines("part2", "sub/f2.log")
        fa_ok <- file.append("sub/f1.txt", "sub/f2.log")
        appended_lines <- readLines("sub/f1.txt")

        fcopy_ok <- file.copy("sub/f1.txt", "sub/f1_copy.txt") &&
            !file.copy("sub/f1.txt", "sub/f1_copy.txt", overwrite = FALSE) &&
            file.copy("sub/f1.txt", "sub/deep") &&
            file.copy("sub", "sub_tree_copy", recursive = TRUE)
        fren_ok <- file.rename("sub/f1_copy.txt", "sub/f1_moved.txt") &&
            tryCatch({ file.rename(c("a", "b"), "only_one"); FALSE }, error = function(e) TRUE)

        finfo <- file.info("sub/f1.txt", "sub", "does_not_exist")
        finfo_no_extra <- file.info("sub/f1.txt", extra_cols = FALSE)
        fsize <- file.size("sub/f1.txt", "does_not_exist")
        fmtime <- file.mtime("sub/f1.txt")
        fmode <- file.mode("sub/f1.txt")
        oct_chr <- as.character(fmode)
        oct_fmt <- format(fmode)
        oct_prt <- capture.output(print(fmode))
        facc <- file.access(c("sub/f1.txt", "does_not_exist"), mode = 4L)
        facc_err <- tryCatch({ file.access("sub/f1.txt", mode = 99L); FALSE }, error = function(e) TRUE)

        Sys.chmod("sub/f1_moved.txt", "0444", use_umask = FALSE)
        ro_access <- file.access("sub/f1_moved.txt", mode = 2L)[1L] == -1L
        unlink_ro <- unlink("sub/f1_moved.txt", force = TRUE) == 0L && !file.exists("sub/f1_moved.txt")

        lf_plain <- list.files("sub")
        lf_all <- list.files("sub", all.files = TRUE, no.. = TRUE)
        lf_rec <- list.files("sub", pattern = "\\.txt$", recursive = TRUE, full.names = TRUE)
        ld_all <- list.dirs("sub", full.names = FALSE, recursive = TRUE)
        glob_hits <- Sys.glob("sub/*.[tl]*", dirmark = FALSE)
        glob_dirs <- Sys.glob("sub/*", dirmark = TRUE)

        unlink("sub_tree_copy", recursive = TRUE)
        frem_ok <- file.remove("sub/f2.log")

        td <- tempdir(check = TRUE)
        tf <- tempfile(c("a", "b"), tmpdir = td, fileext = c(".csv", ".rds"))
        tf_empty <- tempfile(character(0L))

        # Sys.getenv, Sys.setenv, Sys.unsetenv, Sys.getpid, Sys.info, Sys.which, Sys.sleep, Sys.umask, system2, system
        Sys.setenv(ROOK_A = "alpha", ROOK_B = 42L)
        setenv_err <- tryCatch({ Sys.setenv("unnamed"); FALSE }, error = function(e) TRUE)
        ge_one <- Sys.getenv("ROOK_A")
        ge_multi <- Sys.getenv(c("ROOK_A", "ROOK_MISSING"), unset = "def")
        ge_all <- Sys.getenv()
        Sys.unsetenv("ROOK_B")
        ge_after_unset <- Sys.getenv("ROOK_B", unset = NA_character_)
        pid_ok <- Sys.getpid() > 0L
        sinfo <- Sys.info()
        sw <- Sys.which(c("rtool", "nope_bin"))
        Sys.sleep(0.1)
        sleep_err <- tryCatch({ Sys.sleep(-1); FALSE }, error = function(e) TRUE)
        u_cur <- Sys.umask(NA)
        u_prev <- Sys.umask("0027")
        let_u_restore <- Sys.umask(u_cur)

        s2_cap <- system2("echo", c("hello", "system2"), stdout = TRUE)
        writeLines("stdin_payload", "s2_in.txt")
        s2_cat <- system2("cat", stdin = "s2_in.txt", stdout = TRUE)
        s2_inp <- system2("cat", input = c("l1", "l2"), stdout = "s2_out.txt")
        s2_file_back <- readLines("s2_out.txt")
        s2_fail_warn <- FALSE
        s2_fail <- withCallingHandlers(
            system2("fail_cmd", stdout = TRUE, stderr = TRUE, env = "K=V"),
            warning = function(w) {
                s2_fail_warn <<- TRUE
                invokeRestart("muffleWarning")
            }
        )
        sys_cap <- system("echo shell_ok", intern = TRUE)
        sys_code <- system("echo quiet", intern = FALSE, ignore.stdout = TRUE, ignore.stderr = TRUE)

        # Phase 6.4: RDS v3 / v2 (Xdr, NativeBinary, Ascii) + saveRDS/readRDS + save/load!
        # Construct cyclic environments + closure + S4 + formula + CompactSeq + Encoding + NA_real_/NaN!
        setClass("PointS4", slots = c(x = "numeric", y = "numeric"))
        pt_s4 <- new("PointS4", x = 3.5, y = NA_real_)

        e_cyc1 <- new.env(parent = globalenv())
        e_cyc2 <- new.env(parent = e_cyc1)
        e_cyc1$name <- "env_one"
        e_cyc1$self <- e_cyc1
        e_cyc1$peer <- e_cyc2
        e_cyc2$back <- e_cyc1
        counter_fn <- local({
            n <- 10L
            function(d = 1L, ...) {
                n <<- n + d
                n
            }
        })

        enc_vec <- c("café", "plain", NA_character_)
        Encoding(enc_vec) <- c("latin1", "UTF-8", "UTF-8")

        big_seq <- 1L:1000000L
        complex_payload <- list(
            nil = NULL,
            raw_v = as.raw(c(0L, 127L, 255L)),
            lgl_v = c(TRUE, FALSE, NA),
            int_v = c(-10L, 0L, NA_integer_),
            dbl_v = c(3.14, NA_real_, NaN, Inf, -Inf),
            cplx_v = complex(real = c(1.0, NA_real_), imaginary = c(2.0, -1.0)),
            chr_v = enc_vec,
            seq_v = big_seq,
            pl = pairlist(a = 1L, b = "two"),
            ex = expression(x + 1L, y * 2L),
            cl = quote(f(1L, tag = "v")),
             s4 = pt_s4,
            cyc = e_cyc1,
            fn_cl = counter_fn
        )

        # Round-trip across XDR, NativeBinary, ASCII, Version 2 & 3!
        raw_xdr <- serialize(complex_payload, NULL, ascii = FALSE, xdr = TRUE, version = 3L)
        raw_bin <- serialize(complex_payload, NULL, ascii = FALSE, xdr = FALSE, version = 3L)
        raw_asc <- serialize(complex_payload, NULL, ascii = TRUE, version = 3L)
        raw_v2 <- serialize(complex_payload, NULL, ascii = FALSE, version = 2L)
        e1305_err <- tryCatch({ serialize(1L, NULL, version = 99L); FALSE }, error = function(e) TRUE)

        u_xdr <- unserialize(raw_xdr)
        u_bin <- unserialize(raw_bin)
        u_asc <- unserialize(raw_asc)
        u_v2 <- unserialize(raw_v2)

        # Verify refhook externalization on serialize / unserialize!
        ext_env <- new.env(parent = emptyenv())
        ext_env$secret <- 777L
        raw_hook <- serialize(
            list(e1 = ext_env, e2 = ext_env),
            NULL,
            refhook = function(e) if (identical(e, ext_env)) "EXT_KEY_1" else NULL
        )
        no_hook_err <- tryCatch({ unserialize(raw_hook); FALSE }, error = function(e) TRUE)
        restored_target <- new.env(parent = emptyenv())
        restored_target$secret <- 999L
        u_hook <- unserialize(raw_hook, refhook = function(k) if (k == "EXT_KEY_1") restored_target else stop("bad key"))

        # saveRDS & readRDS across gzip, bzip2, xz, uncompressed
        saveRDS(complex_payload, "model_gz.rds", compress = TRUE)
        saveRDS(complex_payload, "model_bz.rds", compress = "bzip2")
        saveRDS(complex_payload, "model_xz.rds", compress = "xz")
        saveRDS(complex_payload, "model_raw.rds", compress = FALSE, ascii = TRUE)
        rds_back <- readRDS("model_bz.rds")
        rds_empty_err <- tryCatch({ saveRDS(1L, ""); FALSE }, error = function(e) TRUE)

        # save(..., file) & load(file, envir, verbose = TRUE) preserving cross-object shared environments!
        shared_e <- new.env(parent = emptyenv())
        shared_e$val <- 123L
        saved_a <- list(ref = shared_e, nums = c(1.0, NA_real_, NaN))
        saved_b <- list(ref = shared_e, seq = 10L:20L)
        save(saved_a, saved_b, file = "workspace.RData")
        missing_save_err <- tryCatch({ save(no_such_symbol_xyz, file = "bad.RData"); FALSE }, error = function(e) TRUE)

        load_dest <- new.env(parent = globalenv())
        load_out <- capture.output(loaded_syms <- load("workspace.RData", envir = load_dest, verbose = TRUE))
        load_dest$saved_a$ref$val <- 456L
        shared_preserved <- load_dest$saved_b$ref$val == 456L

        list(
            paths = fp_ok && pe_ok && bd_ok && dup_dir_warn && in_sub && np_ok,
            files = fc_ok && fc_warn && fa_ok && identical(appended_lines, c("part1", "part2")) && fcopy_ok && fren_ok && frem_ok,
            meta = nrow(finfo) == 3L && ncol(finfo) == 7L && ncol(finfo_no_extra) == 6L && finfo$isdir[2L] && is.na(finfo$size[3L]) &&
                fsize[1L] > 0 && is.na(fsize[2L]) && inherits(fmtime, "POSIXct") && inherits(fmode, "octmode") &&
                nchar(oct_chr) >= 3L && oct_chr == oct_fmt && length(oct_prt) >= 1L &&
                identical(unname(facc), c(0L, -1L)) && facc_err && ro_access && unlink_ro,
            listings = ("f1.txt" %in% lf_plain) && !(".hidden" %in% lf_plain) && (".hidden" %in% lf_all) &&
                length(lf_rec) >= 1L && ("deep" %in% ld_all) && length(glob_hits) >= 1L && any(endsWith(glob_dirs, "/")) &&
                dir.exists(td) && length(tf) == 2L && endsWith(tf[2L], ".rds") && length(tf_empty) == 0L,
            sys_env = setenv_err && ge_one == "alpha" && identical(unname(ge_multi), c("alpha", "def")) &&
                inherits(ge_all, "Dlist") && is.na(ge_after_unset) && pid_ok && length(sinfo) == 8L &&
                sw[["rtool"]] == "/usr/bin/rtool" && sw[["nope_bin"]] == "" && sleep_err && inherits(u_prev, "octmode"),
            subproc = identical(s2_cap, "hello system2") && identical(s2_cat, "stdin_payload") &&
                s2_inp == 0L && identical(s2_file_back, c("l1", "l2")) && s2_fail_warn &&
                attr(s2_fail, "status") == 3L && identical(sys_cap, "shell_ok") && sys_code == 0L,
            rds_roundtrip = e1305_err && .rook_is_compact_seq(u_xdr$seq_v) && .rook_is_compact_seq(u_asc$seq_v) &&
                length(u_v2$seq_v) == 1000000L &&
                is.na(u_xdr$dbl_v[2L]) && !is.nan(u_xdr$dbl_v[2L]) && is.nan(u_xdr$dbl_v[3L]) &&
                is.na(u_asc$dbl_v[2L]) && !is.nan(u_asc$dbl_v[2L]) && is.nan(u_asc$dbl_v[3L]) &&
                Encoding(u_xdr$chr_v)[1L] == "latin1" &&
                identical(u_xdr$cyc$self, u_xdr$cyc) && identical(u_xdr$cyc$peer$back, u_xdr$cyc) &&
                u_xdr$fn_cl(5L) == 15L && u_bin$fn_cl(2L) == 12L && isS4(u_xdr$s4) && is.na(slot(u_xdr$s4, "y")),
            refhook_and_rdata = no_hook_err && identical(u_hook$e1, u_hook$e2) && u_hook$e1$secret == 999L &&
                rds_empty_err && rds_back$fn_cl(1L) == 11L && missing_save_err &&
                identical(loaded_syms, c("saved_a", "saved_b")) && length(load_out) >= 3L && shared_preserved
        )
        "#,
    )?;

    // Also verify run_mem_r helper works cleanly.
    let (out, _) = run_mem_r("file.path('x', 'y')")?;
    ensure(
        out.value == RVal::scalar_str("x/y"),
        "run_mem_r smoke check",
    )?;

    Ok(())
}

/// Asserts that evaluating `src` (in a seeded in-memory [`RSession`] with `astro` / `astro_dbl`)
/// returns an error containing `expected_substr`.
///
/// # Arguments
/// * `session` - Seeded [`RSession`].
/// * `src` - R snippet expected to fail.
/// * `expected_substr` - Required error message substring (`""` accepts any error).
///
/// # Returns
/// `Ok(())` when the expected error is observed.
///
/// # Errors
/// Returns a quality-gate error if `src` succeeds or misses `expected_substr`.
fn expect_session_err(session: &mut RSession, src: &str, expected_substr: &str) -> RookResult<()> {
    match session.eval_source(FileId::MIN, src) {
        Ok(v) => Err(RookError::ToolQualityGate {
            tool: "phase6_io_rds_tests",
            message: format!(
                "expected error '{expected_substr}' for `{src}`, got {:?}",
                v.value
            ),
        }),
        Err(e) => {
            let msg = e.to_string();
            ensure(
                msg.contains(expected_substr),
                &format!("expected '{expected_substr}' in '{msg}' for `{src}`"),
            )
        }
    }
}

/// Exhaustively exercises remaining Phase 6 edge branches, fallback paths, loopback `socketConnection(server = TRUE)`,
/// and argument-validation / I/O `?` error propagation regions across `conn_builtins`, `io_builtins`, `sys_rds_builtins`,
/// `builtins_ext`, `coerce`, and `vm`.
///
/// # Returns
/// `Ok(())` when every branch and error path passes.
///
/// # Errors
/// Propagates unexpected assertion or quality-gate failures.
#[test]
fn exhaust_phase6_edge_and_error_branches() -> RookResult<()> {
    // 1. Exercise `socketConnection(..., server = TRUE)` over OS loopback TCP:
    let probe = TcpListener::bind("127.0.0.1:0").map_err(RookError::from)?;
    let free_port = probe.local_addr().map_err(RookError::from)?.port();
    drop(probe);
    let connector = thread::spawn(move || {
        for _ in 0..100 {
            if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", free_port)) {
                let _ = stream.write_all(b"srv_hello\n");
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
    });
    let mut os_sess = RSession::with_host_io(Vec::new(), HostIoBundle::os_default());
    let _ = assert_session_checks(
        &mut os_sess,
        &format!(
            r#"
            sc_srv <- socketConnection("127.0.0.1", port = {free_port}L, server = TRUE, open = "r+")
            got <- readLines(sc_srv, n = 1L)
            close(sc_srv)
            list(srv_mode_ok = identical(got, "srv_hello"))
            "#
        ),
    )?;
    let _ = connector.join();

    // 2. Exercise positive edge branches across `builtins_ext`, `coerce`, `vm`, `conn_builtins`, `io_builtins`, `sys_rds_builtins`:
    let mut mem = InMemoryHostAdapter::new(false);
    let zip_bytes = zip_build_single_entry("inner/hello.txt", b"zip-open\n", false);
    mem.vfs
        .write_file("/workspace/archive.zip", &zip_bytes, false)?;
    mem.vfs
        .write_file("/workspace/corrupt.gz", &[0x1f, 0x8b, 0x08, 0xFF], false)?;
    mem.vfs.write_file("/workspace/ro.txt", b"ro", false)?;
    let _ = mem.vfs.chmod("/workspace/ro.txt", 0o444, false);
    let hook_env_rdata = encode_rdata(
        &[("x".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(0)))],
        vec![RdsEnvDef {
            locked: false,
            parent: RdsEnvRef::PersistentHook {
                hook_id: 0,
                key: "K".to_owned(),
            },
            bindings: Vec::new(),
            attrs: RdsAttrs::default(),
        }],
        RdsWireFormat::Xdr,
        RdsFormatVersion::V3,
        CompressionKind::None,
    );
    let hook_root_rdata = encode_rdata(
        &[(
            "x".to_owned(),
            RdsValue::Env(RdsEnvRef::PersistentHook {
                hook_id: 0,
                key: "K".to_owned(),
            }),
        )],
        Vec::new(),
        RdsWireFormat::Xdr,
        RdsFormatVersion::V3,
        CompressionKind::None,
    );
    mem.vfs
        .write_file("/workspace/hook_env.RData", &hook_env_rdata, false)?;
    mem.vfs
        .write_file("/workspace/hook_root.RData", &hook_root_rdata, false)?;
    mem.process.handlers.insert(
        "fail_cmd".to_owned(),
        ProcessSpawnResult {
            exit_code: 2,
            stdout: b"f_out\n".to_vec(),
            stderr: b"f_err\n".to_vec(),
        },
    );
    mem.process.handlers.insert(
        "empty_cmd".to_owned(),
        ProcessSpawnResult {
            exit_code: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        },
    );
    let bundle = HostIoBundle {
        vfs: Box::new(mem.vfs),
        env: Box::new(mem.env),
        clock: Box::new(mem.clock),
        sockets: Box::new(mem.sockets),
        process: Box::new(mem.process),
    };
    let mut sess = RSession::with_host_io(Vec::new(), bundle);
    let astro = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let astro_dbl = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    sess.vm
        .set_var(rook_eval::vm::Vm::GLOBAL_ENV, "astro".to_owned(), astro);
    sess.vm.set_var(
        rook_eval::vm::Vm::GLOBAL_ENV,
        "astro_dbl".to_owned(),
        astro_dbl,
    );
    let hook_cl_eid = sess.vm.alloc_env(Some(rook_eval::vm::Vm::EMPTY_ENV));
    let fn_env_formal = RVal::Closure(Rc::new(ClosureVal::new_with_upvalues(
        900_001,
        vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: Some(RVal::Env(hook_cl_eid)),
            is_dots: false,
        }],
        RVal::Null,
        EnvGenId::new(rook_eval::vm::Vm::GLOBAL_ENV, 0),
        BaseGuardEpoch::INITIAL,
        &[],
    )));
    let fn_env_body = RVal::Closure(Rc::new(ClosureVal::new_with_upvalues(
        900_002,
        Vec::new(),
        RVal::Env(hook_cl_eid),
        EnvGenId::new(rook_eval::vm::Vm::GLOBAL_ENV, 0),
        BaseGuardEpoch::INITIAL,
        &[],
    )));
    sess.vm.set_var(
        rook_eval::vm::Vm::GLOBAL_ENV,
        "hook_env_for_cl".to_owned(),
        RVal::Env(hook_cl_eid),
    );
    sess.vm.set_var(
        rook_eval::vm::Vm::GLOBAL_ENV,
        "fn_env_formal".to_owned(),
        fn_env_formal,
    );
    sess.vm.set_var(
        rook_eval::vm::Vm::GLOBAL_ENV,
        "fn_env_body".to_owned(),
        fn_env_body,
    );
    let _ = sess
        .vm
        .signal_condition(RVal::Null, false, rook_eval::vm::Vm::GLOBAL_ENV);

    let _ = assert_session_checks(
        &mut sess,
        r#"
        # vm.rs: shadowed specials + textConnection NSE forms!
        shadow_sum <- local({
            capture.output <- function(x) x
            save <- function(x) x
            textConnection <- function(x) x
            capture.output(10L) + save(20L) + textConnection(12L)
        })
        tc_obj_app <- textConnection(object = nse_app_v, "a")
        writeLines("app1", tc_obj_app)
        close(tc_obj_app)
        tc_open_tag <- textConnection(open = "r", "tagged_in")
        tagged_in_res <- readLines(tc_open_tag)
        close(tc_open_tag)
        sym_in_res <- local({
            sym_src <- c("sym1", "sym2")
            c_in <- textConnection(sym_src, "r")
            out <- readLines(c_in)
            close(c_in)
            out
        })

        # builtins_ext.rs (cat & dput) & coerce.rs (paste0 on octmode with finite + NA!)
        writeLines("seed", "f_ok.txt")
        oct_pair <- file.mode("f_ok.txt", "no_such_oct")
        oct_pasted <- paste0(oct_pair)

        cat_out <- capture.output({
            cat("c_empty", NA_character_, file = "")
            cat("\nc_stdout\n", file = stdout())
            cat("c_stderr_no_sink\n", file = stderr())
            dput(123L)
            dput(456L, file = "")
            dput(789L, file = stdout())
        })
        cat("first\n", file = "cat_app.txt", append = FALSE)
        cat("second\n", file = "cat_app.txt", append = TRUE)
        cat_app_lines <- readLines("cat_app.txt")

        # conn_builtins.rs: closed active sinks, integer conn descriptors, "" paths, .bz2/.xz auto, unopened conns, etc.
        s_man <- file("man_sink.txt", "w")
        sink(s_man)
        close(s_man)
        cat("into_closed_output_sink\n")
        sink()

        m_man <- file("man_msg.txt", "w")
        sink(m_man, type = "message")
        close(m_man)
        message("into_closed_msg_sink")
        discarded_err <- capture.output(cat("stderr_fallback\n", file = stderr()))
        sink(type = "message")

        int_open_ok <- isOpen(1L)
        empty_in_lines <- readLines("")
        empty_out_cap <- capture.output(writeChar("wc_std", "", eos = NULL))

        c_bz <- bzfile("auto_test.bz2", "wb"); writeLines("bz_ok", c_bz); close(c_bz)
        c_xz <- xzfile("auto_test.xz", "wb"); writeLines("xz_ok", c_xz); close(c_xz)
        auto_bz <- readLines("auto_test.bz2")
        auto_xz <- readLines("auto_test.xz")
        writeLines("noext_ok", "noext_plain_file")
        noext_back <- readLines("noext_plain_file")

        f_closed_read <- file("f_ok.txt")
        scoped_closed_lines <- readLines(f_closed_read)
        dc_cap <- do.call(capture.output, list(quote(1L + 1L)))

        f_anon_mode <- file("", open = "w+")
        close(f_anon_mode)
        z_open <- unz("archive.zip", "inner/hello.txt", open = "r")
        z_open_l <- readLines(z_open)
        close(z_open)

        p_closed <- pipe("echo lazy_pipe")
        open(p_closed)
        p_lazy_l <- readLines(p_closed)
        close(p_closed)

        tc_emp_mode <- textConnection(character(0L), open = "")
        tc_emp_l <- readLines(tc_emp_mode)
        close(tc_emp_mode)
        tc_na_in <- textConnection(c("x", NA_character_))
        tc_na_l <- readLines(tc_na_in)
        close(tc_na_in)

        prev_na_var <- c("p1", NA_character_)
        tc_app_na <- textConnection("prev_na_var", "a")
        writeLines("p3", tc_app_na)
        close(tc_app_na)

        rc_emp_mode <- rawConnection(as.raw(1L:2L), open = "")
        close(rc_emp_mode)

        f_gz_unop <- file("auto_test.bz2")
        gzc_unop <- gzcon(f_gz_unop)
        close(gzc_unop)
        close(f_gz_unop)

        f_sel_r <- file("f_ok.txt", "r")
        f_sel_w <- file("sel_w.txt", "w")
        sel_def <- socketSelect(list(f_sel_r, f_sel_w))
        sel_wr <- socketSelect(list(f_sel_r, f_sel_w), write = c(FALSE, TRUE))
        is_open_blank <- isOpen(f_sel_r, "")
        sk_def <- seek(f_sel_r)
        sk_emp <- seek(f_sel_r, numeric(0L))
        close(f_sel_r)
        close(f_sel_w)

        tc_sink_open <- textConnection("tc_sink_v", "w")
        sink(tc_sink_open)
        cat("via_open_tc\n")
        sink()
        close(tc_sink_open)

        sink("sink_app.txt", append = FALSE); cat("s1\n"); sink()
        sink("sink_app.txt", append = TRUE); cat("s2\n"); sink()
        sink_app_l <- readLines("sink_app.txt")

        cap_vis <- capture.output(10L + 5L, type = character(0L), split = TRUE)
        cap_tail <- capture.output(cat("unterminated_tail"))
        cap_prt_err <- local({
            print.boom_cls <- function(x, ...) stop("prt_boom")
            tryCatch({ capture.output(structure(1L, class = "boom_cls")); FALSE }, error = function(e) TRUE)
        })

        # io_builtins.rs: readLines, writeLines, readChar/writeChar, scan, read.table, write.table, readBin/writeBin, source, parse, dump
        rl_exact <- readLines("cat_app.txt", n = 2L, ok = FALSE, warn = FALSE)
        cat("no_nl_quiet", file = "quiet_inc.txt")
        rl_quiet_inc <- readLines("quiet_inc.txt", warn = FALSE)
        wl_std <- capture.output({
            writeLines(c("wl1", NA_character_))
            writeLines("wl2", stdout())
        })

        writeBin(as.raw(c(65L, 66L, 0L, 67L, 68L)), "rc_bytes.bin")
        rc_conn_ub <- readChar("rc_bytes.bin", c(2L, NA_integer_, 0L, 10L, 5L), useBytes = TRUE)
        rc_raw_ub <- readChar(as.raw(c(65L, 0L, 66L, 67L)), c(0L, NA_integer_, 2L, 5L, 5L), useBytes = TRUE)
        rc_raw_ch <- readChar(as.raw(c(65L, 0L, 66L, 67L)), c(0L, NA_integer_, 2L, 5L, 5L), useBytes = FALSE)

        writeChar(c("hi", NA_character_), "wc_def.bin")
        wc_empty_lim <- writeChar("abc", raw(0L), nchars = integer(0L))
        wc_na_lim <- writeChar("abc", raw(0L), nchars = NA_integer_)

        sc_nl <- scan(
            text = c("line\\tone", NA_character_),
            what = "",
            sep = "\n",
            nmax = 2L,
            nlines = 2L,
            na.strings = c("NA", ""),
            allowEscapes = TRUE
        )
        sc_empty_cells <- scan(
            text = ",,\n1,TRUE,2.5",
            sep = ",",
            what = list(i = 0L, l = TRUE, d = 0.0),
            nmax = 2L,
            na.strings = "NA"
        )
        sc_q_na <- scan(text = "\"NA\" \"\"", what = "", na.strings = c("", "NA"))

        rt_esc <- read.table(
            text = "a\\tb 1\nc 2",
            header = FALSE,
            nrows = 1L,
            allowEscapes = TRUE,
            check.names = FALSE,
            col.names = c("1a", NA_character_),
            row.names = "row_one",
            na.strings = "NA",
            stringsAsFactors = TRUE
        )

        df_small <- data.frame(a = 1L:2L, b = c("x", "y"))
        df_int_rn <- structure(list(x = 1L:2L), class = "data.frame", row.names = c(10L, NA_integer_))
        wt_caps <- capture.output({
            write.table(data.frame(), file = "")
            write.table(df_small)
            write.table(df_small, stdout(), row.names = 1L, col.names = TRUE)
            write.csv(df_small, "", row.names = c("r1", NA_character_), col.names = TRUE)
            write.table(df_small, "", col.names = c("C1", "C2"))
            write.table(df_int_rn, "")
        })
        write.table(df_small, "wt_app.txt", append = FALSE)
        write.table(df_small, "wt_app.txt", append = TRUE, col.names = FALSE)

        b_i2_le <- writeBin(c(10L, NA_integer_), raw(0L), size = 2L, endian = "little")
        r_i2_le_s <- readBin(b_i2_le, "integer", n = 2L, size = 2L, signed = TRUE, endian = "little")
        r_i2_le_u <- readBin(b_i2_le, "integer", n = 2L, size = 2L, signed = FALSE, endian = "little")
        b_i4_be <- writeBin(c(10L, NA_integer_), raw(0L), size = 4L, endian = "big")
        r_i4_be <- readBin(b_i4_be, "integer", n = 2L, size = 4L, endian = "big")
        b_f4_be <- writeBin(c(1.5, NA_real_, NaN), raw(0L), size = 4L, endian = "big")
        r_f4_be <- readBin(b_f4_be, "double", n = 3L, size = 4L, endian = "big")
        r_protos <- list(
            readBin(raw(4L), logical()),
            readBin(raw(2L), raw()),
            readBin(raw(16L), complex()),
            readBin(as.raw(c(90L, 0L)), character()),
            readBin(as.raw(c(90L, 0L)), character(0L))
        )
        writeBin("one", "one_chr.bin")
        r_chr_eof <- readBin("one_chr.bin", "character", n = 4L)

        # readBin over virtual socketConnection (where `rec.buffer.is_empty()` is TRUE!):
        bsrv <- serverSocket(0L)
        bcli <- socketConnection("localhost", port = attr(bsrv, "port"), open = "a+b")
        bacc <- socketAccept(bsrv, open = "a+b")
        writeBin(12345L, bcli)
        sock_bin_int <- readBin(bacc, "integer", n = 1L)
        close(bcli); close(bacc); close(bsrv)

        writeLines("root_x <- 55L", "/root_script.R")
        source("/root_script.R", local = FALSE, chdir = TRUE)
        src_env_custom <- new.env(parent = globalenv())
        source("/root_script.R", local = src_env_custom)
        tc_script <- textConnection("1L + 2L")
        source(tc_script, chdir = TRUE)
        close(tc_script)
        source("", chdir = TRUE)
        sys.source("/root_script.R")
        parsed_all <- parse(text = c("1 + 1", "2 + 2"))
        dmp_env <- new.env(parent = emptyenv())
        dmp_env$dv <- 88L
        dump(c("dv", "missing_dv"), "dmp_a.R", append = FALSE, envir = dmp_env)
        dump("dv", "dmp_a.R", append = TRUE, envir = dmp_env)

        # sys_rds_builtins.rs: paths, unlink/copy/append/info/access/list/glob/getenv/umask/system/RDS/RData!
        fp_emp <- file.path()
        fp_fsep <- file.path("a", "b", fsep = character(0L))
        pe_tilde <- path.expand("~")
        win_bd <- basename("C:/") == "" && dirname("C:/") == "C:/" && dirname("C:/d/f.R") == "C:/d" &&
            basename("/top.R") == "top.R" && dirname("/top.R") == "/"

        np_warn <- FALSE
        np_res <- withCallingHandlers(
            normalizePath(c("f_ok.txt", NA_character_, "absent_np.txt")),
            warning = function(w) { np_warn <<- TRUE; invokeRestart("muffleWarning") }
        )
        np_false <- normalizePath("absent_np.txt", mustWork = FALSE)

        fc_edge <- file.create("", NA_character_, showWarnings = FALSE)
        dir.create("u_dir/sub_u", recursive = TRUE)
        writeLines("g", "u_dir/a.tmp")
        ul_null <- unlink(NULL)
        ul_skip <- unlink(c("", NA_character_))
        ul_glob_and_fail <- unlink(c("u_dir/*.tmp", "u_dir/no_hit_*", "u_dir"), recursive = FALSE)

        fr_edge <- file.rename(c("", "f_ok.txt"), c("dst.txt", ""))
        fc_emp1 <- file.copy(character(0L), "u_dir")
        fc_emp2 <- file.copy("f_ok.txt", character(0L))
        fc_blanks <- file.copy(c("", "f_ok.txt"), c("x", ""))
        fc_nosrc <- file.copy("no_such_src.txt", "no_such_dst.txt")
        fc_root <- file.copy("/", "u_dir")
        fc_nonrec <- file.copy("u_dir", "u_dir_nonrec", recursive = FALSE)
        fc_blocked <- file.copy("u_dir", "f_ok.txt/blocked", recursive = TRUE)
        writeLines("c_in_u", "u_dir/keep.txt")
        dir.create("u_dir_ow")
        file.copy("u_dir", "u_dir_ow", recursive = TRUE)
        fc_ow_fail <- file.copy("u_dir", "u_dir_ow", overwrite = FALSE, recursive = TRUE)

        fa_emp1 <- file.append(character(0L), "f_ok.txt")
        fa_emp2 <- file.append("f_ok.txt", character(0L))
        fa_na <- file.append(NA_character_, "f_ok.txt")

        Sys.chmod("f_ok.txt", "0755", use_umask = FALSE)
        fi_exec <- file.info("f_ok.txt", NA_character_)
        Sys.chmod("f_ok.txt", "0000", use_umask = FALSE)
        fa_0 <- file.access("f_ok.txt", mode = 0L)
        fa_1 <- file.access("f_ok.txt", mode = 1L)
        fa_2 <- file.access("f_ok.txt", mode = 2L)
        fa_4 <- file.access("f_ok.txt", mode = 4L)
        Sys.chmod("f_ok.txt", "0644", use_umask = FALSE)

        dir.create("u_dir", showWarnings = FALSE)
        dir.create("u_dir/int_mode", mode = 493L)

        lf_dots <- list.files(c("no_such_dir", "/"), all.files = TRUE, full.names = TRUE, no.. = FALSE, pattern = "^\\.")
        lf_nomatch_dots <- list.files("u_dir", all.files = TRUE, no.. = FALSE, pattern = "^keep")
        lf_inc_dirs <- list.files("u_dir", recursive = TRUE, include.dirs = TRUE)
        ld_full <- list.dirs(c("no_such_dir", "u_dir"), full.names = TRUE, recursive = TRUE)
        ld_shallow <- list.dirs("u_dir", full.names = FALSE, recursive = FALSE)

        tf_e1 <- tempfile("a", tmpdir = character(0L))
        tf_e2 <- tempfile("a", fileext = character(0L))

        writeLines("br", "u_dir/[open")
        glob_all <- Sys.glob(c(
            "",
            NA_character_,
            "/",
            "/workspace/*",
            "/*/*",
            "?_dir/[a-z]*",
            "u_dir/[!z]*",
            "u_dir/[open*",
            "u_dir/[nope*",
            "u_dir/keep.txt?",
            "u_dir/keep.txt[a]",
            "no_such_glob_root/*"
        ))

        ge_nonames <- Sys.getenv(names = FALSE)
        ge_1_named <- Sys.getenv("PATH", names = TRUE)
        ge_2_unnamed <- Sys.getenv(c("PATH", "PATH"), names = FALSE)
        ge_with_na <- Sys.getenv(c("PATH", NA_character_))
        Sys.setenv(EMPTY_CHR_VAR = character(0L))
        um_0 <- Sys.umask()
        um_prev <- Sys.umask(0L)
        Sys.umask(um_0)

        s2_con_cap <- capture.output({
            system2("echo", "to_console")
            system2("fail_cmd")
            system2("fail_cmd", stdout = FALSE, stderr = NULL, env = c("A=1", "NO_EQ"))
            system2("fail_cmd", stdout = NULL, stderr = "s2_err_file.txt")
            system("cat", intern = FALSE, ignore.stdout = FALSE, input = c("from_sys_input", NA_character_))
        })
        tc_s2_msg <- textConnection("s2_msg_lines", "w")
        sink(tc_s2_msg, type = "message")
        system2("fail_cmd", stdout = FALSE)
        sink(type = "message")
        close(tc_s2_msg)
        s2_empty <- system2("empty_cmd", stdout = TRUE)

        # RDS & RData connection targets + Builtin, BaseEnv, MissingArg, Promise, Dots, double CompactSeq, custom attrs, base_guard_epoch!
        serialize(list(k = 7L), "ser_file.rds")
        u_from_file <- unserialize("ser_file.rds")
        rc_sw <- rawConnection(raw(0L), "wb"); saveRDS(99L, rc_sw); rds_raw_b <- rawConnectionValue(rc_sw); close(rc_sw)
        rc_sr <- rawConnection(rds_raw_b, "rb"); u_from_rc <- readRDS(rc_sr); close(rc_sr)

        frame_ser_fn <- function(miss_x, prom_y = 3L * 4L, ...) {
            serialize(environment(), NULL)
        }
        raw_frame <- frame_ser_fn(, prom_y = 6L * 7L, extra_dot = 1L)
        u_frame <- unserialize(raw_frame)

        special_rds <- unserialize(serialize(
            list(
                b = sum,
                be = baseenv(),
                dseq = astro_dbl,
                attributed = structure(10L, custom_tag = "ok")
            ),
            NULL,
            ascii = NA
        ))
        epoch_fn_ok <- local({
            sum <- function(x) x
            fn_restored <- unserialize(serialize(function(v) v + 1L, NULL))
            fn_restored(41L) == 42L
        })

        save_obj_1 <- 111L
        save("save_obj_1", list = "root_x", file = "str_save.RData", ascii = TRUE, envir = globalenv())
        save(custom_tag = "root_x", file = "custom_tag_save.RData")
        do.call(save, list(list = "save_obj_1", file = "dc_save.RData"))
        do.call(save, list(NULL, "dc_pos_save.RData"))
        rm(save_obj_1)
        loaded_quiet <- load("str_save.RData")

        # Additional micro-branch closures across vm, conn_builtins, io_builtins, sys_rds_builtins:
        vm_extra_ok <- local({
            sym_v <- 5L
            capture.output <- sum
            save <- sum
            textConnection <- sum
            s1 <- capture.output(1L) + save(2L) + textConnection(sym_v)
            textConnection <- function(foo = 0L) foo
            s2 <- textConnection(foo = sym_v) + textConnection(sym_v)
            s1 == 8L && s2 == 10L
        })
        f_pb_na <- file("f_ok.txt", "r")
        pushBack(c("a", NA_character_), f_pb_na)
        pb_na_back <- readLines(f_pb_na, n = 2L)
        close(f_pb_na)
        tc_null_app <- textConnection(NULL, "a")
        close(tc_null_app)

        rc_eof_zero_ub <- readChar(as.raw(c(65L, 66L)), c(2L, 0L, 1L), useBytes = TRUE)
        rc_eof_zero_ch <- readChar(as.raw(c(65L, 66L)), c(2L, 0L, 1L), useBytes = FALSE)
        sc_na_int <- scan(text = "NA 7", what = 0L)
        rb_chr_lim <- readBin(as.raw(c(65L, 0L, 66L, 0L)), "character", n = 1L)
        wt_chr_rn <- capture.output(write.table(data.frame(a = 1L:2L, row.names = c("ra", "rb")), ""))

        ul_plain_miss <- unlink("no_such_plain_file_xyz.txt")
        fa_ro_w <- file.access("ro.txt", mode = 2L)
        fa_ok_w <- file.access("f_ok.txt", mode = 2L)
        fa_dir_x <- file.access("u_dir", mode = 1L)
        lf_nodot <- list.files("u_dir", all.files = TRUE, recursive = FALSE, no.. = TRUE)
        lf_all_rec <- list.files("u_dir", all.files = TRUE, recursive = TRUE)
        system2("empty_cmd", stdout = "")
        fp_miss_arg <- file.path("a", , "b")
        dn_extra <- dirname(c("ab", "C:/f.R", "ab/f.R"))
        fi_tag_miss <- file.info(tag1 = "f_ok.txt", )
        dir.create("u_dir/sub_u/leaf_u", recursive = TRUE)
        ld_deep2 <- list.dirs("u_dir", recursive = TRUE)
        writeLines("dot", "u_dir/.dotfile")
        glob_extra <- Sys.glob(c("u_dir/.*", "/workspace/*/keep.txt", "u_dir/[k-]*", "u_dir/[m-z]*", "u_dir/[a-c]*"))
        glob_root_dm <- Sys.glob("/", dirmark = TRUE)

        u8_str <- "café"
        Encoding(u8_str) <- "UTF-8"
        rds_extra_ok <- local({
            r1 <- unserialize(serialize(structure("abc", my_attr = 1L), NULL))
            r2 <- unserialize(serialize(u8_str, NULL))
            r3 <- unserialize(serialize(new.env(parent = baseenv()), NULL))
            r_special_envs <- unserialize(serialize(list(emptyenv(), globalenv()), NULL))
            eh <- new.env()
            saveRDS(eh, "rh_ok.rds", refhook = function(e) "K")
            r4 <- readRDS("rh_ok.rds", refhook = function(k) new.env())
            fn_ok <- eval(quote(function() 42L), eh)
            raw_fe <- serialize(fn_ok, NULL, refhook = function(e) if (identical(e, eh)) "K" else NULL)
            fn_back <- unserialize(raw_fe, refhook = function(k) new.env(parent = baseenv()))
            attr(r1, "my_attr") == 1L && r2 == "café" && is.environment(r3) && is.environment(r4) &&
                identical(r_special_envs[[1L]], emptyenv()) && identical(r_special_envs[[2L]], globalenv()) &&
                length(lf_all_rec) >= 1L && fn_back() == 42L
        })

        dead_srv <- serverSocket(0L)
        dead_sc <- socketConnection("localhost", port = attr(dead_srv, "port"), open = "a+b")
        close(dead_srv)

        list(
            vm_and_ext = shadow_sum == 42L && identical(nse_app_v, "app1") && identical(tagged_in_res, "tagged_in") &&
                identical(sym_in_res, c("sym1", "sym2")) && length(oct_pasted) == 2L && oct_pasted[2L] == "NA" &&
                length(cat_out) >= 4L && identical(cat_app_lines, c("first", "second")),
            conns_a = int_open_ok && length(empty_in_lines) == 0L && length(empty_out_cap) == 0L &&
                identical(auto_bz, "bz_ok") && identical(auto_xz, "xz_ok") && identical(scoped_closed_lines, "seed"),
            conns_b = length(dc_cap) == 1L && identical(z_open_l, "zip-open") && identical(p_lazy_l, "lazy_pipe") &&
                length(tc_emp_l) == 0L && identical(tc_na_l, c("x", "NA")) && identical(prev_na_var, c("p1", "NA", "p3")),
            conns_c = identical(sel_def, c(TRUE, FALSE)) && identical(sel_wr, c(TRUE, TRUE)) && is_open_blank &&
                sk_def == 0 && sk_emp == 0 && identical(tc_sink_v, "via_open_tc") && identical(sink_app_l, c("s1", "s2")) &&
                length(cap_vis) == 1L && identical(cap_tail, "unterminated_tail") && cap_prt_err,
            io_a = length(rl_exact) == 2L && identical(rl_quiet_inc, "no_nl_quiet") && length(wl_std) >= 3L &&
                length(rc_conn_ub) == 4L && is.na(rc_conn_ub[2L]) && length(rc_raw_ub) == 4L && length(rc_raw_ch) == 4L &&
                length(wc_empty_lim) == 4L && length(wc_na_lim) == 4L,
            io_b = length(sc_nl) == 2L && is.na(sc_empty_cells$i[1L]) && is.na(sc_empty_cells$l[1L]) && is.na(sc_empty_cells$d[1L]) &&
                identical(sc_q_na, c(NA_character_, "")) && nrow(rt_esc) == 1L && is.factor(rt_esc[[1L]]) &&
                length(wt_caps) >= 8L,
            io_c = identical(r_i2_le_s[1L], 10L) && identical(r_i2_le_u[1L], 10L) &&
                identical(r_i4_be[1L], 10L) && r_f4_be[1L] == 1.5 && is.na(r_f4_be[2L]) && is.nan(r_f4_be[3L]) &&
                length(r_protos) == 5L && identical(r_chr_eof, "one") && sock_bin_int == 12345L &&
                root_x == 55L && src_env_custom$root_x == 55L && length(parsed_all) == 2L,
            sys_a = length(fp_emp) == 0L && fp_fsep == "a/b" && pe_tilde == "/home/rook" && win_bd &&
                np_warn && is.na(np_res[2L]) && !is.na(np_false) && identical(fc_edge, c(FALSE, FALSE)) &&
                ul_null == 0L && ul_skip == 0L && ul_glob_and_fail == 1L,
            sys_b = identical(fr_edge, c(FALSE, FALSE)) && length(fc_emp1) == 0L && length(fc_emp2) == 0L &&
                identical(fc_blanks, c(FALSE, FALSE)) && !fc_nosrc && !fc_root && !fc_nonrec && !fc_blocked && !fc_ow_fail &&
                length(fa_emp1) == 0L && length(fa_emp2) == 0L && !fa_na,
            sys_c = fi_exec$exe[1L] == "yes" && fa_0 == 0L && fa_1 == -1L && fa_2 == -1L && fa_4 == -1L &&
                length(lf_dots) >= 2L && length(lf_nomatch_dots) == 1L && ("sub_u" %in% lf_inc_dirs) &&
                length(ld_full) >= 2L && length(ld_shallow) >= 2L && length(tf_e1) == 0L && length(tf_e2) == 0L,
            sys_d = ("/" %in% glob_all) && any(grepl("\\[open", glob_all)) &&
                is.null(names(ge_nonames)) && names(ge_1_named) == "PATH" && is.null(names(ge_2_unnamed)) && is.na(ge_with_na[2L]) &&
                length(s2_con_cap) >= 3L && length(s2_msg_lines) >= 1L && length(s2_empty) == 0L,
            rds_e = u_from_file$k == 7L && u_from_rc == 99L && eval(quote(prom_y), envir = u_frame) == 42L &&
                special_rds$b(10L, 20L) == 30L && identical(special_rds$be, baseenv()) &&
                .rook_is_compact_seq(special_rds$dseq) && attr(special_rds$attributed, "custom_tag") == "ok" &&
                epoch_fn_ok && ("save_obj_1" %in% loaded_quiet) && save_obj_1 == 111L,
            extra_f = vm_extra_ok && identical(pb_na_back, c("a", "NA")) &&
                length(rc_eof_zero_ub) == 2L && length(rc_eof_zero_ch) == 2L &&
                is.na(sc_na_int[1L]) && identical(rb_chr_lim, "A") && length(wt_chr_rn) == 3L &&
                ul_plain_miss == 0L && fa_ro_w == -1L && fa_ok_w == 0L && fa_dir_x == 0L &&
                !(". " %in% lf_nodot) && identical(fp_miss_arg, "a/b") &&
                identical(dn_extra, c(".", "C:/", "ab")) && nrow(fi_tag_miss) == 1L &&
                any(grepl("leaf_u", ld_deep2)) && length(glob_extra) >= 2L && identical(glob_root_dm, "/") &&
                rds_extra_ok
        )
        "#,
    )?;

    // Close the underlying HostSocketId of `dead_sc` while leaving `dead_sc` open in `connections`
    // so socket read/select error-propagation `?` regions are deterministically exercised!
    let dead_sc_val = sess
        .vm
        .lookup_var(rook_eval::vm::Vm::GLOBAL_ENV, "dead_sc", false)
        .map_err(|e| RookError::ToolQualityGate {
            tool: "phase6_io_rds_tests",
            message: format!("lookup dead_sc failed: {e:?}"),
        })?;
    let (_, dead_rec) = sess.vm.resolve_connection_rec(&dead_sc_val)?;
    if let ConnectionBackend::TcpClient {
        sock: Some(sock_id),
        ..
    } = dead_rec.backend
    {
        sess.vm.io_host.sockets.close_socket(sock_id);
    }

    // 3. Exhaust argument-validation, coercion, I/O, and callback `?` error-propagation paths:
    for (src, substr) in [
        // builtins_ext.rs (cat & dput) & vm.rs (textConnection NSE)
        ("cat('a', append = NA)", ""),
        ("cat(new.env())", ""),
        ("cat('a', file = '/no_dir_xyz/x.txt')", ""),
        ("cat('a', file = stdin())", ""),
        ("dput(1L, file = '/no_dir_xyz/x.txt')", ""),
        ("dput(1L, file = stdin())", ""),
        (
            "textConnection(nse_err_v, stop('tc_nse_arg_boom'))",
            "tc_nse_arg_boom",
        ),
        ("textConnection(nse_err_v, new.env())", ""),
        ("textConnection(no_such_nse_sym_xyz, 'r')", ""),
        // conn_builtins.rs
        ("file(new.env())", ""),
        ("file(character(0L))", "invalid 'description'"),
        ("file('a.txt', open = new.env())", ""),
        ("file('a.txt', open = 'bad_mode')", ""),
        ("file('a.txt', encoding = new.env())", ""),
        ("file('missing_open_now.txt', open = 'r')", ""),
        ("unz(new.env(), 'a')", ""),
        ("unz('a.zip', new.env())", ""),
        ("unz('a.zip', 'a', open = new.env())", ""),
        ("unz('a.zip', 'a', encoding = new.env())", ""),
        ("unz('a.zip', 'a', open = 'bad')", ""),
        ("unz('missing_z.zip', 'a', open = 'r')", ""),
        ("url(new.env())", ""),
        ("url('file:///x', open = new.env())", ""),
        ("url('file:///x', encoding = new.env())", ""),
        ("url('file:///x', open = 'bad')", ""),
        ("url('file:///missing_u.txt', open = 'r')", ""),
        ("pipe(new.env())", ""),
        ("pipe('echo a', open = new.env())", ""),
        ("pipe('echo a', encoding = new.env())", ""),
        ("pipe('echo a', open = 'bad')", ""),
        ("pipe('no_such_pipe_cmd_xyz', open = 'r')", ""),
        ("textConnection('v', open = new.env())", ""),
        ("textConnection('v', local = NA)", ""),
        ("textConnection('v', open = 'bad')", ""),
        ("textConnection(new.env(), open = 'w')", ""),
        (
            "local({ bad_ex <<- new.env(); textConnection('bad_ex', open = 'a') })",
            "",
        ),
        ("textConnection(new.env(), open = 'r')", ""),
        ("textConnectionValue(NULL)", ""),
        ("rawConnection(raw(0L), open = new.env())", ""),
        ("rawConnection(raw(0L), open = 'bad')", ""),
        ("rawConnection(new.env())", ""),
        ("rawConnectionValue(NULL)", ""),
        ("gzcon(stdin(), text = NA)", ""),
        ("gzcon(NULL)", ""),
        ("gzcon(file('corrupt.gz', 'rb'))", ""),
        ("memCompress('a', type = new.env())", ""),
        ("memCompress('a', type = 'lz4')", ""),
        ("memCompress(new.env())", ""),
        ("memDecompress(raw(0L), type = new.env())", ""),
        ("memDecompress(raw(0L), asChar = NA)", ""),
        ("memDecompress(new.env())", ""),
        (
            "memDecompress(as.raw(c(0x1fL, 0x8bL, 0x08L, 0xffL)), 'unknown')",
            "",
        ),
        ("memDecompress(raw(0L), 'lz4')", ""),
        ("memDecompress(as.raw(c(1L, 2L)), 'bzip2')", ""),
        ("socketConnection(new.env(), 80L)", ""),
        (
            "socketConnection('localhost', NA_integer_)",
            "invalid 'port'",
        ),
        ("socketConnection('localhost', -1L)", "out of range"),
        ("socketConnection('localhost', 80L, server = NA)", ""),
        ("socketConnection('localhost', 80L, open = new.env())", ""),
        ("socketConnection('localhost', 80L, open = 'bad')", ""),
        ("socketConnection('localhost', 0L, server = TRUE)", ""),
        (
            "local({ s <- serverSocket(0L); on.exit(close(s)); socketConnection('localhost', attr(s, 'port'), server = TRUE) })",
            "",
        ),
        ("socketConnection('localhost', 65432L)", ""),
        ("serverSocket(NA_integer_)", "invalid 'port'"),
        ("serverSocket(-5L)", "out of range"),
        (
            "local({ s <- serverSocket(0L); on.exit(close(s)); serverSocket(attr(s, 'port')) })",
            "",
        ),
        ("socketAccept(NULL, open = new.env())", ""),
        ("socketAccept(NULL, open = 'bad')", ""),
        ("socketAccept(NULL)", ""),
        (
            "local({ s <- serverSocket(0L); on.exit(close(s)); socketAccept(s) })",
            "",
        ),
        ("socketSelect(new.env())", ""),
        ("socketSelect(list(), write = new.env())", ""),
        ("socketSelect(list(NULL))", ""),
        ("open(NULL)", ""),
        ("open(stdin(), open = new.env())", ""),
        ("open(stdin(), open = 'bad')", ""),
        ("open(stdin())", ""),
        ("close(NULL)", ""),
        ("isOpen(stdin(), rw = new.env())", ""),
        ("isOpen(-5L)", ""),
        ("isOpen(NA_integer_)", ""),
        ("isOpen(new.env())", ""),
        ("isIncomplete(NULL)", ""),
        ("isSeekable(NULL)", ""),
        ("flush(NULL)", ""),
        (
            "local({ c <- file('ro_flush.txt', 'w'); writeLines('x', c); Sys.chmod('ro_flush.txt', '0444', FALSE); on.exit({ Sys.chmod('ro_flush.txt', '0644', FALSE); tryCatch(close(c), error = function(e) NULL) }); flush(c) })",
            "",
        ),
        ("truncate(NULL)", ""),
        ("truncate(stdin())", ""),
        ("seek(NULL)", ""),
        ("seek(stdin())", ""),
        (
            "local({ f <- file('f_ok.txt', 'r'); on.exit(close(f)); seek(f, new.env()) })",
            "",
        ),
        (
            "local({ f <- file('f_ok.txt', 'r'); on.exit(close(f)); seek(f, 0, origin = new.env()) })",
            "",
        ),
        (
            "local({ f <- file('f_ok.txt', 'r'); on.exit(close(f)); seek(f, 0, origin = 'bogus') })",
            "",
        ),
        ("pushBack('a', stdin(), newLine = NA)", ""),
        ("pushBack('a', NULL)", ""),
        ("pushBack('a', stdout())", ""),
        ("pushBack(new.env(), stdin())", ""),
        ("pushBackLength(NULL)", ""),
        ("summary.connection(NULL)", ""),
        ("print.connection(NULL)", ""),
        ("showConnections(all = NA)", ""),
        ("getConnection(new.env())", ""),
        ("getConnection(NA_integer_)", "invalid 'what'"),
        ("getConnection(99L)", ""),
        ("sink.number(type = new.env())", ""),
        ("sink(append = NA)", ""),
        ("sink(type = new.env())", ""),
        ("sink(split = NA)", ""),
        ("sink('/no_dir_xyz/s.txt')", ""),
        ("sink(stdin())", ""),
        ("capture.output(1L, file = stop('co_f'))", "co_f"),
        ("capture.output(1L, append = stop('co_a'))", "co_a"),
        ("capture.output(1L, append = NA)", ""),
        ("capture.output(1L, type = stop('co_t'))", "co_t"),
        ("capture.output(1L, type = new.env())", ""),
        ("capture.output(1L, split = stop('co_s'))", "co_s"),
        ("capture.output(1L, split = NA)", ""),
        ("capture.output(1L, file = '/no_dir_xyz/c.txt')", ""),
        // io_builtins.rs
        ("readLines(character(0L))", "invalid 'file'"),
        ("readLines('no_such_rl.txt')", ""),
        (
            "local({ f <- file('no_such_closed.txt'); on.exit(close(f)); readLines(f) })",
            "",
        ),
        ("readLines(stdout())", ""),
        ("readLines('f_ok.txt', ok = NA)", ""),
        ("readLines('f_ok.txt', warn = NA)", ""),
        ("readLines('f_ok.txt', skipNul = NA)", ""),
        (
            "withCallingHandlers(readLines('quiet_inc.txt', warn = TRUE), warning = function(w) stop('rl_warn_esc'))",
            "rl_warn_esc",
        ),
        ("writeLines('a', sep = new.env())", ""),
        ("writeLines(new.env())", ""),
        ("writeLines('a', '/no_dir_xyz/w.txt')", ""),
        ("writeLines('a', stdin())", ""),
        ("readChar('f_ok.txt', 1L, useBytes = NA)", ""),
        ("readChar('f_ok.txt', new.env())", ""),
        ("readChar('no_such_rc.txt', 1L)", ""),
        ("readChar(stdout(), 1L)", ""),
        ("writeChar('a', raw(0L), eos = new.env())", ""),
        ("writeChar(new.env(), raw(0L))", ""),
        ("writeChar('a', raw(0L), nchars = new.env())", ""),
        ("writeChar('a', '/no_dir_xyz/wc.bin')", ""),
        ("writeChar('a', stdin())", ""),
        ("count.fields(text = new.env())", ""),
        ("count.fields('no_such_cf.txt')", ""),
        ("count.fields(text = 'a', sep = new.env())", ""),
        ("count.fields(text = 'a', quote = new.env())", ""),
        ("count.fields(text = 'a', skip = -1L)", ""),
        ("count.fields(text = 'a', blank.lines.skip = NA)", ""),
        ("count.fields(text = 'a', comment.char = new.env())", ""),
        ("count.fields(text = 'a', sep = 'ab')", ""),
        ("count.fields(text = '\"unterm')", ""),
        ("scan(text = '1', sep = new.env())", ""),
        ("scan(text = '1', quote = new.env())", ""),
        ("scan(text = '1', dec = new.env())", ""),
        ("scan(text = '1', skip = -1L)", ""),
        ("scan(text = '1', na.strings = new.env())", ""),
        ("scan(text = '1', flush = NA)", ""),
        ("scan(text = '1', fill = NA)", ""),
        ("scan(text = '1', strip.white = NA)", ""),
        ("scan(text = '1', blank.lines.skip = NA)", ""),
        ("scan(text = '1', comment.char = new.env())", ""),
        ("scan(text = '1', allowEscapes = NA)", ""),
        ("scan('no_such_sc.txt')", ""),
        ("scan(text = '1', sep = 'ab')", ""),
        ("scan(text = '\"unterm')", ""),
        ("scan(text = '\"unterm', what = list(a = 1L))", ""),
        ("scan(text = 'bad_int', what = list(a = 1L))", ""),
        ("read.table(text = '1', header = NA)", ""),
        ("read.table(text = '1', sep = new.env())", ""),
        ("read.table(text = '1', quote = new.env())", ""),
        ("read.table(text = '1', dec = new.env())", ""),
        ("read.table(text = '1', na.strings = new.env())", ""),
        ("read.table(text = '1', colClasses = new.env())", ""),
        ("read.table(text = '1', colClasses = 'complex')", ""),
        ("read.table(text = '1', skip = -1L)", ""),
        ("read.table(text = '1', check.names = NA)", ""),
        ("read.table(text = '1', fill = NA)", ""),
        ("read.table(text = '1', strip.white = NA)", ""),
        ("read.table(text = '1', blank.lines.skip = NA)", ""),
        ("read.table(text = '1', comment.char = new.env())", ""),
        ("read.table(text = '1', allowEscapes = NA)", ""),
        ("read.table(text = '1', flush = NA)", ""),
        ("read.table(text = '1', stringsAsFactors = NA)", ""),
        ("read.table('no_such_rt.txt')", ""),
        ("read.table(text = '1', sep = 'ab')", ""),
        ("read.table(text = '1', col.names = new.env())", ""),
        ("read.table(text = '1 2\n1 3', row.names = new.env())", ""),
        ("read.table(text = '1 2\n1 3', row.names = 1L)", ""),
        (
            "read.table(text = '1 2\n3 4', row.names = c('dup', 'dup'))",
            "",
        ),
        ("write.table(new.env())", ""),
        (
            "local({ as.data.frame.not_df <- function(x, ...) 1L; write.table(structure(1L, class = 'not_df')) })",
            "cannot coerce 'x' to a data.frame",
        ),
        ("write.table(data.frame(a = 1L), append = NA)", ""),
        ("write.table(data.frame(a = 1L), quote = NA)", ""),
        ("write.table(data.frame(a = 1L), sep = new.env())", ""),
        ("write.table(data.frame(a = 1L), eol = new.env())", ""),
        ("write.table(data.frame(a = 1L), na = new.env())", ""),
        ("write.table(data.frame(a = 1L), dec = new.env())", ""),
        ("write.table(data.frame(a = 1L), qmethod = new.env())", ""),
        ("write.table(data.frame(a = 1L), row.names = NA)", ""),
        (
            "write.table(structure(list(a = astro), class = 'data.frame', row.names = c(NA_integer_, -1L)), '')",
            "",
        ),
        (
            "write.table(structure(list(a = astro_dbl), class = 'data.frame', row.names = c(NA_integer_, -1L)), '')",
            "",
        ),
        (
            "write.table(structure(list(a = new.env()), class = 'data.frame', row.names = 1L), '')",
            "",
        ),
        ("write.table(data.frame(a = 1L), '/no_dir_xyz/wt.txt')", ""),
        ("write.table(data.frame(a = 1L), stdin())", ""),
        ("writeBin(1L, raw(0L), endian = new.env())", ""),
        ("writeBin(1L, raw(0L), endian = 'bogus')", ""),
        ("writeBin(TRUE, raw(0L), size = 3L)", ""),
        ("writeBin(astro, raw(0L))", ""),
        ("writeBin(astro_dbl, raw(0L))", ""),
        (
            "withCallingHandlers(writeBin(1L, raw(0L), size = 'not_int'), warning = function(w) stop('wb_warn_esc'))",
            "wb_warn_esc",
        ),
        ("writeBin(1L, '/no_dir_xyz/wb.bin')", ""),
        ("writeBin(1L, stdin())", ""),
        ("readBin(raw(4L), list())", "cannot readBin"),
        ("readBin(raw(4L), 'integer', n = -1L)", ""),
        ("readBin(raw(4L), 'integer', signed = NA)", ""),
        ("readBin(raw(4L), 'integer', endian = new.env())", ""),
        ("readBin('no_such_rb.bin', 'integer')", ""),
        ("readBin(stdout(), 'integer')", ""),
        ("readBin('f_ok.txt', 'integer', size = 3L)", ""),
        ("source()", "argument \"file\" is missing"),
        ("source('f_ok.txt', local = NA)", ""),
        ("source('f_ok.txt', echo = NA)", ""),
        ("source('f_ok.txt', print.eval = NA)", ""),
        ("source('f_ok.txt', chdir = NA)", ""),
        ("source('no_such_src.R')", ""),
        (
            "local({ writeLines('1 +', 'bad_syn.R'); source('bad_syn.R') })",
            "",
        ),
        (
            "local({ print.src_p_err <- function(x, ...) stop('src_prt'); writeLines('structure(1L, class = \"src_p_err\")', 'sp.R'); source('sp.R', local = TRUE, print.eval = TRUE) })",
            "src_prt",
        ),
        ("sys.source()", "argument \"file\" is missing"),
        (
            "sys.source('f_ok.txt', envir = 123L)",
            "must be an environment",
        ),
        ("sys.source('f_ok.txt', chdir = NA)", ""),
        ("sys.source('no_such_sys.R')", ""),
        ("sys.source('bad_syn.R', envir = new.env())", ""),
        (
            "local({ writeLines('stop(\"sys_boom\")', 'sb.R'); sys.source('sb.R', envir = new.env(), chdir = TRUE) })",
            "sys_boom",
        ),
        ("parse(text = '1', n = -1L)", ""),
        ("parse('no_such_parse.R')", ""),
        ("parse(text = '1 +')", ""),
        ("str2lang(NA_character_)", "NA in str2lang"),
        ("str2lang('1 +')", ""),
        ("str2expression('1 +')", ""),
        ("dump(new.env())", ""),
        ("dump('root_x', append = NA)", ""),
        ("dump('root_x', '/no_dir_xyz/d.R')", ""),
        ("dump('root_x', stdin())", ""),
        ("dget()", "argument \"file\" is missing"),
        ("dget('no_such_dget.R')", ""),
        ("dget('bad_syn.R')", ""),
        ("dget('sb.R')", "sys_boom"),
        // sys_rds_builtins.rs
        ("setwd()", "argument \"dir\" is missing"),
        ("setwd(new.env())", ""),
        ("setwd(NA_character_)", "character argument expected"),
        ("setwd('/no_such_wd_xyz')", ""),
        ("tempdir(check = NA)", ""),
        ("Sys.sleep()", "argument \"time\" is missing"),
        ("Sys.sleep(new.env())", ""),
        ("Sys.sleep(NA_real_)", "invalid 'time'"),
        ("file.path(fsep = new.env())", ""),
        ("file.path(new.env())", ""),
        ("path.expand()", "argument \"path\" is missing"),
        ("path.expand(123L)", "invalid 'path'"),
        ("basename()", "argument \"path\" is missing"),
        ("basename(new.env())", ""),
        ("normalizePath()", "argument \"path\" is missing"),
        ("normalizePath('f_ok.txt', winslash = new.env())", ""),
        ("normalizePath('f_ok.txt', mustWork = new.env())", ""),
        ("normalizePath(new.env())", ""),
        (
            "withCallingHandlers(normalizePath('absent_np2.txt'), warning = function(w) stop('np_w_esc'))",
            "np_w_esc",
        ),
        ("file.exists(new.env())", ""),
        ("dir.exists()", "argument \"paths\" is missing"),
        ("dir.exists(new.env())", ""),
        ("file.create('a', showWarnings = NA)", ""),
        ("file.create(new.env())", ""),
        (
            "withCallingHandlers(file.create('/no_dir_xyz/f.txt'), warning = function(w) stop('fc_w_esc'))",
            "fc_w_esc",
        ),
        ("file.remove(new.env())", ""),
        ("unlink('a', recursive = NA)", ""),
        ("unlink('a', force = NA)", ""),
        ("unlink(new.env())", ""),
        ("file.rename()", "argument \"from\" is missing"),
        ("file.rename('a')", "argument \"to\" is missing"),
        ("file.rename(new.env(), 'b')", ""),
        ("file.rename('a', new.env())", ""),
        ("file.copy()", "argument \"from\" is missing"),
        ("file.copy('a')", "argument \"to\" is missing"),
        ("file.copy(new.env(), 'b')", ""),
        ("file.copy('a', new.env())", ""),
        ("file.copy('a', 'b', recursive = NA)", ""),
        ("file.copy('a', 'b', overwrite = NA)", ""),
        (
            "file.copy(c('a', 'b'), c('c', 'd', 'e'))",
            "more 'from' files",
        ),
        ("file.append()", "argument \"file1\" is missing"),
        ("file.append('a')", "argument \"file2\" is missing"),
        ("file.append(new.env(), 'b')", ""),
        ("file.append('a', new.env())", ""),
        ("file.info('a', extra_cols = NA)", ""),
        ("file.info(new.env())", ""),
        ("file.size(new.env())", ""),
        ("file.mtime(new.env())", ""),
        ("file.mode(new.env())", ""),
        ("file.access()", "argument \"names\" is missing"),
        ("file.access(new.env())", ""),
        ("as.character.octmode(new.env())", ""),
        ("print.octmode(new.env())", ""),
        ("dir.create()", "argument \"path\" is missing"),
        ("dir.create(new.env())", ""),
        ("dir.create('')", "invalid 'path'"),
        ("dir.create('d', showWarnings = NA)", ""),
        ("dir.create('d', recursive = NA)", ""),
        (
            "dir.create('d', mode = character(0L))",
            "invalid octal mode",
        ),
        ("dir.create('d', mode = '999')", "invalid octal mode"),
        ("dir.create('d', mode = new.env())", ""),
        (
            "dir.create('d', mode = integer(0L))",
            "invalid integer octal mode",
        ),
        ("dir.create('d', mode = -1L)", "negative octal mode"),
        (
            "withCallingHandlers(dir.create('u_dir'), warning = function(w) stop('dc_w_esc'))",
            "dc_w_esc",
        ),
        ("list.files(new.env())", ""),
        ("list.files('.', pattern = new.env())", ""),
        ("list.files('.', all.files = NA)", ""),
        ("list.files('.', full.names = NA)", ""),
        ("list.files('.', recursive = NA)", ""),
        ("list.files('.', ignore.case = NA)", ""),
        ("list.files('.', include.dirs = NA)", ""),
        ("list.files('.', no.. = NA)", ""),
        ("list.files('.', pattern = '[unclosed')", ""),
        ("list.dirs(new.env())", ""),
        ("list.dirs('.', full.names = NA)", ""),
        ("list.dirs('.', recursive = NA)", ""),
        ("tempfile(new.env())", ""),
        ("tempfile('a', tmpdir = new.env())", ""),
        ("tempfile('a', fileext = new.env())", ""),
        ("Sys.glob()", "argument \"paths\" is missing"),
        ("Sys.glob('a', dirmark = NA)", ""),
        ("Sys.glob(new.env())", ""),
        ("Sys.getenv('A', names = new.env())", ""),
        ("Sys.getenv('A', unset = new.env())", ""),
        ("Sys.getenv(new.env())", ""),
        ("Sys.setenv(BAD = new.env())", ""),
        ("Sys.unsetenv()", "argument \"x\" is missing"),
        ("Sys.unsetenv(new.env())", ""),
        ("Sys.which()", "argument \"names\" is missing"),
        ("Sys.which(123L)", "not a character vector"),
        ("Sys.chmod()", "argument \"paths\" is missing"),
        ("Sys.chmod(new.env())", ""),
        ("Sys.chmod('f_ok.txt', mode = '999')", ""),
        ("Sys.chmod('f_ok.txt', use_umask = NA)", ""),
        ("Sys.umask('999')", ""),
        ("system2(new.env())", ""),
        ("system2('')", "non-empty 'command'"),
        ("system2('echo', args = new.env())", ""),
        ("system2('echo', stdout = NA)", ""),
        ("system2('echo', stdout = new.env())", ""),
        ("system2('echo', stderr = NA)", ""),
        ("system2('echo', stdin = new.env())", ""),
        ("system2('echo', input = new.env())", ""),
        ("system2('echo', stdin = 'no_such_stdin.txt')", ""),
        ("system2('echo', env = new.env())", ""),
        ("system2('no_such_cmd_s2')", ""),
        ("system2('echo', 'hi', stdout = '/no_dir_xyz/o.txt')", ""),
        ("system2('fail_cmd', stderr = '/no_dir_xyz/e.txt')", ""),
        (
            "withCallingHandlers(system2('fail_cmd', stdout = TRUE), warning = function(w) stop('s2_w_esc'))",
            "s2_w_esc",
        ),
        ("system(new.env())", ""),
        ("system('echo a', intern = NA)", ""),
        ("system('echo a', ignore.stdout = NA)", ""),
        ("system('echo a', ignore.stderr = NA)", ""),
        ("system('echo a', input = new.env())", ""),
        ("system('no_such_cmd_sys')", ""),
        // RDS / RData error branches
        ("serialize(1L, NULL, ascii = new.env())", ""),
        ("serialize(1L, NULL, xdr = NA)", ""),
        ("serialize(1L, NULL, version = new.env())", ""),
        (
            "serialize(1L, NULL, version = NA_integer_)",
            "invalid 'version'",
        ),
        (
            "serialize(new.env(), NULL, refhook = function(e) stop('rh_boom'))",
            "rh_boom",
        ),
        (
            "serialize(new.env(), NULL, refhook = function(e) 123L)",
            "character(1)",
        ),
        (
            "serialize(new.env(), NULL, refhook = function(e) c('a', 'b'))",
            "character(1)",
        ),
        (
            "serialize(new.env(), NULL, refhook = function(e) NA_character_)",
            "NA_character_",
        ),
        (
            "serialize(structure(1L, bad_at = new.env()), NULL, refhook = function(e) 123L)",
            "",
        ),
        (
            "serialize(list(new.env()), NULL, refhook = function(e) 123L)",
            "",
        ),
        (
            "serialize(as.call(list(new.env())), NULL, refhook = function(e) 123L)",
            "",
        ),
        (
            "serialize(as.call(list(quote(f), new.env())), NULL, refhook = function(e) 123L)",
            "",
        ),
        (
            "serialize(fn_env_formal, NULL, refhook = function(e) 123L)",
            "character(1)",
        ),
        (
            "serialize(fn_env_body, NULL, refhook = function(e) 123L)",
            "character(1)",
        ),
        (
            "serialize(local({ function() 1L }), NULL, refhook = function(e) 123L)",
            "",
        ),
        (
            "local({ setClass('EnvS4', slots = c(e = 'ANY')); s4e <- new('EnvS4', e = new.env()); serialize(s4e, NULL, refhook = function(e) 123L) })",
            "character(1)",
        ),
        (
            "local({ p_outer <- new.env(parent = new.env()); serialize(p_outer, NULL, refhook = function(e) if (!identical(e, p_outer)) 123L else NULL) })",
            "",
        ),
        (
            "local({ e_in <- new.env(parent = emptyenv()); e_in$sub <- new.env(); serialize(e_in, NULL, refhook = function(e) if (!identical(e, e_in)) 123L else NULL) })",
            "",
        ),
        ("readLines(NULL)", ""),
        ("socketSelect(astro)", ""),
        ("socketSelect(list(dead_sc))", ""),
        ("scan(stdout())", ""),
        ("readChar(dead_sc, 2L, useBytes = TRUE)", ""),
        ("readChar(dead_sc, 2L, useBytes = FALSE)", ""),
        ("readBin(dead_sc, 'integer')", ""),
        (
            "local({ as.data.frame.err_df <- function(x, ...) stop('adf_boom'); write.table(structure(1L, class = 'err_df')) })",
            "adf_boom",
        ),
        ("str2lang(123L)", ""),
        ("str2lang(c('a', 'b'))", ""),
        (
            "local({ e_dp <- new.env(parent = emptyenv()); delayedAssign('p', stop('save_dp_boom'), assign.env = e_dp); save(e_dp, file = 'dp.RData') })",
            "save_dp_boom",
        ),
        ("load('hook_env.RData')", ""),
        ("load('hook_root.RData')", ""),
        ("readRDS(NULL)", ""),
        ("saveRDS(1L, 99L)", ""),
        (
            "local({ f_pr <- function(x = stop('prom_boom')) serialize(environment(), NULL); f_pr() })",
            "prom_boom",
        ),
        (
            "local({ f_pr2 <- function(x = new.env()) serialize(environment(), NULL, refhook = function(e) if (identical(e, x)) 123L else NULL); f_pr2() })",
            "",
        ),
        ("serialize(1L, '/no_dir_xyz/s.rds')", ""),
        ("serialize(1L, stdin())", ""),
        ("unserialize()", "argument \"connection\" is missing"),
        ("unserialize(character(0L))", "invalid 'file'"),
        ("unserialize('no_such_u.rds')", ""),
        ("unserialize(stdout())", ""),
        ("unserialize(as.raw(c(1L, 2L)))", ""),
        // Import error propagation across custom attrs, List, Call, Closure, S4, Env parent/binding, non-env refhook!
        (
            "local({ eh <- new.env(); raw_p <- serialize(local({ e2 <- new.env(parent = eh); e2 }), NULL, refhook = function(e) if (identical(e, eh)) 'K' else NULL); unserialize(raw_p, refhook = function(k) 123L) })",
            "did not return an environment",
        ),
        (
            "local({ eh <- new.env(); raw_b <- serialize(local({ e2 <- new.env(); e2$h <- eh; e2 }), NULL, refhook = function(e) if (identical(e, eh)) 'K' else NULL); unserialize(raw_b, refhook = function(k) stop('imp_bind')) })",
            "imp_bind",
        ),
        (
            "local({ eh <- new.env(); raw_at <- serialize(structure(1L, h = eh), NULL, refhook = function(e) 'K'); unserialize(raw_at, refhook = function(k) stop('imp_at')) })",
            "imp_at",
        ),
        (
            "local({ eh <- new.env(); raw_l <- serialize(list(eh), NULL, refhook = function(e) 'K'); unserialize(raw_l, refhook = function(k) stop('imp_l')) })",
            "imp_l",
        ),
        (
            "local({ eh <- new.env(); raw_ch <- serialize(as.call(list(eh)), NULL, refhook = function(e) 'K'); unserialize(raw_ch, refhook = function(k) stop('imp_ch')) })",
            "imp_ch",
        ),
        (
            "local({ eh <- new.env(); raw_ca <- serialize(as.call(list(quote(f), eh)), NULL, refhook = function(e) 'K'); unserialize(raw_ca, refhook = function(k) stop('imp_ca')) })",
            "imp_ca",
        ),
        (
            "local({ raw_fd <- serialize(fn_env_formal, NULL, refhook = function(e) if (identical(e, hook_env_for_cl)) 'K' else NULL); unserialize(raw_fd, refhook = function(k) stop('imp_fd')) })",
            "imp_fd",
        ),
        (
            "local({ raw_fb <- serialize(fn_env_body, NULL, refhook = function(e) if (identical(e, hook_env_for_cl)) 'K' else NULL); unserialize(raw_fb, refhook = function(k) stop('imp_fb')) })",
            "imp_fb",
        ),
        (
            "local({ eh <- new.env(); fn_e <- eval(quote(function() 1L), eh); raw_fe <- serialize(fn_e, NULL, refhook = function(e) if (identical(e, eh)) 'K' else NULL); unserialize(raw_fe, refhook = function(k) 123L) })",
            "did not return an environment",
        ),
        (
            "local({ setClass('EnvS4B', slots = c(e = 'ANY')); eh <- new.env(); raw_s4 <- serialize(new('EnvS4B', e = eh), NULL, refhook = function(e) 'K'); unserialize(raw_s4, refhook = function(k) stop('imp_s4')) })",
            "imp_s4",
        ),
        ("saveRDS(1L)", "'file' must be specified"),
        ("saveRDS(1L, 'x.rds', ascii = new.env())", ""),
        ("saveRDS(1L, 'x.rds', version = 99L)", ""),
        ("saveRDS(1L, 'x.rds', compress = 'lz4')", ""),
        ("saveRDS(1L, 'x.rds', compress = NA)", ""),
        (
            "saveRDS(new.env(), 'x.rds', refhook = function(e) 123L)",
            "",
        ),
        ("saveRDS(1L, '/no_dir_xyz/x.rds')", ""),
        ("saveRDS(1L, stdin())", ""),
        ("readRDS()", "argument \"file\" is missing"),
        ("readRDS('')", "non-empty"),
        ("readRDS('no_such_rr.rds')", ""),
        ("readRDS('f_ok.txt')", ""),
        (
            "local({ eh <- new.env(); saveRDS(local({ e2 <- new.env(parent = eh); e2 }), 'rh_p.rds', refhook = function(e) if (identical(e, eh)) 'K' else NULL); readRDS('rh_p.rds') })",
            "",
        ),
        (
            "local({ eh <- new.env(); saveRDS(eh, 'rh_root.rds', refhook = function(e) 'K'); readRDS('rh_root.rds') })",
            "",
        ),
        ("save(root_x, file = stop('sv_f_err'))", "sv_f_err"),
        ("save(stop('sv_arg_err'), file = 'x.RData')", "sv_arg_err"),
        ("save(new.env(), file = 'x.RData')", ""),
        (
            "do.call(save, list(list = new.env(), file = 'x.RData'))",
            "",
        ),
        ("save(root_x)", "'file' must be specified"),
        ("save(root_x, file = '')", "non-empty"),
        ("save(root_x, file = 'x.RData', ascii = new.env())", ""),
        ("save(root_x, file = 'x.RData', version = 99L)", ""),
        (
            "save(root_x, file = 'x.RData', envir = 123L)",
            "invalid 'envir'",
        ),
        ("save(root_x, file = 'x.RData', compress = NA)", ""),
        ("save(root_x, file = '/no_dir_xyz/x.RData')", ""),
        ("load()", "argument \"file\" is missing"),
        ("load('')", "non-empty"),
        ("load('str_save.RData', envir = 123L)", "invalid 'envir'"),
        ("load('str_save.RData', verbose = NA)", ""),
        ("load('no_such_ld.RData')", ""),
        ("load('f_ok.txt')", ""),
    ] {
        expect_session_err(&mut sess, src, substr)?;
    }

    Ok(())
}
