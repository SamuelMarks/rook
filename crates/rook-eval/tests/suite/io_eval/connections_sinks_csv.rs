// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 6.1–6.2 integration tests for virtualized connections, `sink`, codecs, sockets, and text/CSV/binary I/O.

use super::assert_session_checks;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::vm::default_clock_for_target;
use rook_rt::{HostIoBundle, InMemoryHostAdapter, VfsPort, zip_build_single_entry};
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

/// Verifies `default_clock_for_target` across freestanding WASM, WASI, and native targets.
///
/// # Returns
/// `Ok(())` when all target clocks return valid epoch timestamps.
///
/// # Errors
/// Fails if any target clock returns an unexpected epoch timestamp.
fn verify_default_clocks() -> RookResult<()> {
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
    )
}

/// Builds an in-memory `RSession` populated with `.zip` and HTTP URL fixtures for Phase 6.1.
///
/// # Returns
/// Configured `RSession`.
///
/// # Errors
/// Propagates VFS fixture write errors.
fn build_phase6_1_session() -> RookResult<RSession> {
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
    Ok(RSession::with_host_io(Vec::new(), bundle))
}

/// Verifies standard streams, generational connection lifecycle, compressed files, `unz`, `url`, and `pipe`.
///
/// # Arguments
/// * `session` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all file/archive/URL/pipe connection checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_streams_lifecycle_and_archives(session: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        session,
        r#"
        s_in <- stdin()
        s_out <- stdout()
        s_err <- stderr()
        sum_in <- summary(s_in)
        flush(s_out)
        close_std_err <- tryCatch({ close(s_in); FALSE }, error = function(e) TRUE)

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

        anon <- file("")
        stale_err <- tryCatch({ isOpen(f_unopened); FALSE }, error = function(e) TRUE)
        close(anon)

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

        z_con <- unz("archive.zip", "inner/hello.txt")
        open(z_con, "r"); z_lines <- readLines(z_con); close(z_con)
        u_file <- url("file:///workspace/local_url.txt", "r")
        u_file_lines <- readLines(u_file); close(u_file)
        u_http_lines <- readLines(url("https://rook.example/data.txt"))
        p_in <- pipe("echo piped_hello", "r"); p_lines <- readLines(p_in); close(p_in)
        p_out <- pipe("cat", "w"); writeLines("into_pipe", p_out); close(p_out)

        list(
            std_classes = inherits(s_in, "terminal") && inherits(s_in, "connection") && sum_in$description == "stdin" && inherits(s_err, "terminal"),
            close_std_err = close_std_err,
            lifecycle = was_closed && now_open_r && now_open_w && bad_rw_err && seek_ok && !inc_before,
            seek_trunc = pos_after_write > 6 && old_pos > 0 && identical(trunc_lines, "alpha"),
            pushback = pb_len == 2L && identical(pb_read, c("pb1", "pb2")),
            introspect = inherits(got_con, "file") && nrow(show_open) >= 1L && nrow(show_all) >= 4L && length(printed_con) >= 7L,
            stale_err = stale_err,
            compressed_files = identical(gz_back, c("c1", "c2")) && identical(bz_back, c("c1", "c2")) && identical(xz_back, c("c1", "c2")) && identical(auto_gz_back, c("c1", "c2")),
            unz_url_pipe = identical(z_lines, c("zip-line-1", "zip-line-2")) && identical(u_file_lines, "from-file-url") && identical(u_http_lines, c("remote-line-1", "remote-line-2")) && identical(p_lines, "piped_hello")
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `textConnection`, `rawConnection`, `gzcon`, `memCompress`/`memDecompress`, and virtual TCP sockets.
///
/// # Arguments
/// * `session` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all memory/codec/socket connection checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_text_raw_codecs_and_sockets(session: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        session,
        r#"
        tc_in <- textConnection(c("row1", "row2"))
        tc_in_read <- readLines(tc_in)
        wrong_tcv_err <- tryCatch({ textConnectionValue(tc_in); FALSE }, error = function(e) TRUE)
        close(tc_in)

        tc_out <- textConnection("captured_var", "w"); writeLines(c("v1", "v2"), tc_out); close(tc_out)
        tc_app <- textConnection("captured_var", "a"); cat("v3", file = tc_app); close(tc_app)
        tc_nse <- textConnection(nse_captured, "w"); writeLines("nse_ok", tc_nse); close(tc_nse)
        tc_null <- textConnection(NULL, "w"); cat("line_a\npartial_b", file = tc_null)
        tc_null_val <- textConnectionValue(tc_null); close(tc_null)

        loc_res <- (function() {
            tc_l <- textConnection("loc_v", "w", local = TRUE)
            writeLines("inside_fn", tc_l); close(tc_l); loc_v
        })()

        rc_w <- rawConnection(raw(0L), "wb")
        writeChar("raw_ok", rc_w, eos = NULL)
        raw_bytes <- rawConnectionValue(rc_w)
        wrong_rcv_err <- tryCatch({ rawConnectionValue(stdin()); FALSE }, error = function(e) TRUE)
        wrong_tcv_raw <- tryCatch({ textConnectionValue(rc_w); FALSE }, error = function(e) TRUE)
        close(rc_w)

        rc_r <- rawConnection(raw_bytes, "rb"); raw_str <- readChar(rc_r, 6L); close(rc_r)

        rc_gz_sink <- rawConnection(raw(0L), "wb")
        gzc_w <- gzcon(rc_gz_sink); writeLines(c("gzcon_1", "gzcon_2"), gzc_w); flush(gzc_w)
        gz_payload <- rawConnectionValue(rc_gz_sink); close(gzc_w); close(rc_gz_sink)
        rc_gz_src <- rawConnection(gz_payload, "rb")
        gzc_r <- gzcon(rc_gz_src); gzc_lines <- readLines(gzc_r); close(gzc_r); close(rc_gz_src)

        md_gz <- memDecompress(memCompress("compress_me", "gzip"), "gzip", asChar = TRUE)
        md_bz <- rawToChar(memDecompress(memCompress(charToRaw("bz_data"), "bzip2"), "unknown", asChar = FALSE))
        md_xz <- memDecompress(memCompress("xz_data", "xz"), "xz", asChar = TRUE)
        md_none <- memDecompress(memCompress("plain_data", "none"), "none", asChar = TRUE)

        srv <- serverSocket(0L)
        cli <- socketConnection("localhost", port = attr(srv, "port"), open = "a+")
        acc <- socketAccept(srv, open = "a+")
        sel_before <- socketSelect(list(cli, acc), write = c(TRUE, FALSE))
        writeLines("tcp_hello", cli)
        sel_after <- socketSelect(list(acc), write = FALSE)
        tcp_msg <- readLines(acc, n = 1L)
        bad_acc_err <- tryCatch({ socketAccept(cli); FALSE }, error = function(e) TRUE)
        close(cli); close(acc); close(srv)

        list(
            text_conns = identical(tc_in_read, c("row1", "row2")) && wrong_tcv_err && identical(captured_var, c("v1", "v2", "v3")) && identical(nse_captured, "nse_ok") && identical(tc_null_val, c("line_a", "partial_b")) && identical(loc_res, "inside_fn"),
            raw_and_gzcon = raw_str == "raw_ok" && wrong_rcv_err && wrong_tcv_raw && identical(gzc_lines, c("gzcon_1", "gzcon_2")),
            mem_codecs = md_gz == "compress_me" && md_bz == "bz_data" && md_xz == "xz_data" && md_none == "plain_data",
            sockets = identical(sel_before, c(TRUE, FALSE)) && identical(sel_after, TRUE) && identical(tcp_msg, "tcp_hello") && bad_acc_err
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `sink()` (output, split, message), `capture.output()` (including error unwind), and WASM `E0908` guards.
///
/// # Arguments
/// * `session` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when `sink`, `capture.output`, `closeAllConnections`, and WASM guards pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_sinks_capture_and_wasm_guards(session: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        session,
        r#"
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
        message("hello_msg"); warning("hello_warn"); cat("stderr_cat\n", file = stderr())
        sink(type = "message")
        sn_msg_reset <- sink.number("message")
        close(msg_tc)

        cap_vec <- capture.output({ print(1L:3L); cat("extra_cat\n") })
        capture.output(cat("to_cap_file\n"), file = "cap_f.txt")
        capture.output(cat("appended_cap\n"), file = "cap_f.txt", append = TRUE)
        cap_file_back <- readLines("cap_f.txt")
        cap_msg <- capture.output(message("m_in_cap"), type = "message")
        unwind_ok <- tryCatch({ capture.output(stop("boom")); FALSE }, error = function(e) sink.number() == 0L)

        tmp_c <- file("left_open.txt", "w")
        closeAllConnections()

        list(
            sinks = empty_sink_err && sn_1 == 1L && sn_0 == 0L && identical(sink_file_lines, "diverted_line") && split_msg_err && sn_msg_active >= 3L && sn_msg_reset == 2L && length(msg_captured) >= 3L,
            capture = length(cap_vec) == 2L && identical(cap_file_back, c("to_cap_file", "appended_cap")) && identical(cap_msg, "m_in_cap") && unwind_ok,
            closed_all = nrow(showConnections()) == 0L
        )
        "#,
    )?;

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

/// Verifies Phase 6.1 connection constructors, lifecycle, `sink`, `capture.output`, codecs, sockets, and WASM guards.
///
/// # Returns
/// `Ok(())` when all Phase 6.1 assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn phase6_1_connections_sinks_capture_output_codecs_sockets_and_wasm_guards() -> RookResult<()> {
    verify_default_clocks()?;
    let mut session = build_phase6_1_session()?;
    verify_streams_lifecycle_and_archives(&mut session)?;
    verify_text_raw_codecs_and_sockets(&mut session)?;
    verify_sinks_capture_and_wasm_guards(&mut session)
}

/// Verifies `readLines`, `readChar`/`writeChar`, `count.fields`, `scan`, and `read.table`/`write.table`/`read.csv*`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all text, `scan`, and delimited table checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_text_scan_and_csv_io(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        cat("only_one_no_nl", file = "inc.txt")
        warned_inc <- tryCatch({ readLines("inc.txt", warn = TRUE); FALSE }, warning = function(w) TRUE)
        short_err <- tryCatch({ readLines("inc.txt", n = 3L, ok = FALSE); FALSE }, error = function(e) TRUE)

        raw_wc <- writeChar(c("ab", "cd"), raw(0L), nchars = c(3L, 1L), eos = "")
        rc_back <- readChar(raw_wc, c(4L, 2L))
        writeChar("héllo", "utf8_char.bin", eos = NULL)
        uchars <- readChar("utf8_char.bin", 5L, useBytes = FALSE)
        ubytes <- readChar("utf8_char.bin", c(2L, NA_integer_), useBytes = TRUE)

        cf <- count.fields(text = c("1 2 3", '# comment', "", "4 5"))
        sc_dbl <- scan(text = "1,5;2,5;NA", sep = ";", dec = ",")
        sc_int <- scan(text = "10 20 30", what = integer(), n = 2L)
        sc_lgl <- scan(text = "TRUE FALSE NA", what = logical())
        sc_chr <- scan(text = "'hello' 'NA' NA", what = character())
        sc_raw <- scan(text = "0a ff 10", what = raw())
        sc_lst <- scan(text = "1 alice 9.5\n2 bob 8.0", what = list(id = 0L, user = "", score = 0.0), flush = TRUE)
        sc_err1 <- tryCatch({ scan(text = "bad", what = integer()); FALSE }, error = function(e) TRUE)
        sc_err2 <- tryCatch({ scan(text = "bad", what = logical()); FALSE }, error = function(e) TRUE)
        sc_err3 <- tryCatch({ scan(text = "bad", what = double()); FALSE }, error = function(e) TRUE)
        sc_err4 <- tryCatch({ scan(text = "zz", what = raw()); FALSE }, error = function(e) TRUE)

        df_orig <- data.frame(
            flag = c(TRUE, FALSE, NA),
            cnt = c(10L, NA_integer_, -5L),
            val = c(1.5, NA_real_, NaN),
            inf_v = c(Inf, -Inf, 0.25),
            txt = c("hello, \"R\"", "plain", NA_character_),
            grp = factor(c("low", "high", "low"))
        )
        write.csv(df_orig, "t1.csv", row.names = FALSE); df_csv <- read.csv("t1.csv")
        write.csv2(df_orig, "t2.csv", row.names = TRUE); df_csv2 <- read.csv2("t2.csv", row.names = 1L)
        write.table(df_orig, "t3.tsv", sep = "\t", row.names = c("r1", "r2", "r3"), col.names = NA)
        df_tsv <- read.delim("t3.tsv", row.names = 1L)
        df_d2 <- read.delim2(text = "a\tb\n1,5\t2,5")

        mat_csv_out <- capture.output(write.table(matrix(1:4, 2, 2), col.names = FALSE, row.names = FALSE))
        col_drop <- read.csv(text = "a,b,c\n1,x,TRUE\n2,y,FALSE", colClasses = c("integer", "NULL", "logical"))
        bad_rn_err <- tryCatch({ read.csv(text = "a,b\n1,2", row.names = 9L); FALSE }, error = function(e) TRUE)
        bad_cn_err <- tryCatch({ read.csv(text = "a,b\n1,2", col.names = "only_one"); FALSE }, error = function(e) TRUE)
        e1303_err <- tryCatch({ read.table(text = "a b\n1 2\n3"); FALSE }, error = function(e) TRUE)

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
                bad_rn_err && bad_cn_err && e1303_err
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `writeBin`/`readBin` (including `0x7ff0_0000_0000_07a2` `NA_real_`) and `source`/`parse`/`dump`/`dput`/`dget`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all binary and script I/O assertions pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_binary_and_script_io(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        b_dbl <- writeBin(c(1.25, NA_real_, NaN), raw(0L), endian = "big")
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
        b_chr <- writeBin(c("alpha", "beta"), raw(0L)); r_chr <- readBin(b_chr, "character", n = 2L)
        b_raw <- writeBin(as.raw(c(1L, 2L, 3L)), raw(0L)); r_raw <- readBin(b_raw, "raw", n = 2L)

        bin_errs <- tryCatch({ writeBin(1L, raw(0L), size = 3L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ writeBin(1.0, raw(0L), size = 2L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ writeBin(list(1), raw(0L)); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "unknown"); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "integer", size = 3L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "logical", size = 8L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "double", size = 2L); FALSE }, error = function(e) TRUE) &&
            tryCatch({ readBin(b_raw, "raw", endian = "middle"); FALSE }, error = function(e) TRUE)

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
        rm(dump_var); source("dumped.R", local = TRUE)
        dput(list(a = 1L:3L, b = "hi"), file = "single.dput"); dgot <- dget("single.dput")

        list(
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

/// Verifies Phase 6.2 text, delimited CSV/TSV, binary `readBin`/`writeBin`, and script I/O builtins.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn phase6_2_text_csv_binary_and_script_io_builtins() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    verify_text_scan_and_csv_io(&mut sess)?;
    verify_binary_and_script_io(&mut sess)
}

/// Exercises `socketConnection(..., server = TRUE)` over OS loopback TCP.
///
/// # Returns
/// `Ok(())` when the loopback server socket accepts and reads `"srv_hello"`.
///
/// # Errors
/// Propagates TCP bind or evaluation failures.
#[test]
fn phase6_loopback_server_socket_connection() -> RookResult<()> {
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
    Ok(())
}
