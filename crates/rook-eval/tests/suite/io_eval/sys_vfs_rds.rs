// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 6.3–6.4 integration tests for VFS, `Sys.*`, subprocesses, `RDS` v3 / `RData`, and positive edge branches.

use super::{assert_session_checks, build_phase6_edge_session, run_mem_r};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::RVal;
use rook_rt::{HostIoBundle, InMemoryHostAdapter, ProcessSpawnResult, VfsPort};

/// Builds an in-memory `RSession` with `/usr/bin/rtool` and `fail_cmd` process fixtures.
///
/// # Returns
/// Configured `RSession`.
///
/// # Errors
/// Propagates VFS setup errors.
fn build_phase6_3_session() -> RookResult<RSession> {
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
    Ok(RSession::with_host_io(Vec::new(), bundle))
}

/// Verifies Phase 6.3 VFS paths, `file.*`, `dir.*`, `octmode`, `Sys.*`, and `system`/`system2`.
///
/// # Arguments
/// * `session` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all Phase 6.3 VFS, environment, and subprocess checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_phase6_3_vfs_sys_and_subprocesses(session: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        session,
        r#"
        fp_ok <- identical(file.path("a", c("b", "c"), fsep = "/"), c("a/b", "a/c")) && length(file.path("a", character(0L))) == 0L
        pe_ok <- path.expand("~/proj") == "/home/rook/proj" && is.na(path.expand(NA_character_))
        bd_ok <- basename("/a/b/c.R") == "c.R" && dirname("/a/b/c.R") == "/a/b" &&
            basename("/") == "" && dirname("/") == "/" && dirname("bare.R") == "." && basename("") == "" && dirname("") == ""

        dir.create("sub/deep", recursive = TRUE, mode = "0755")
        dup_dir_warn <- tryCatch({ dir.create("sub/deep", showWarnings = TRUE); FALSE }, warning = function(w) TRUE)
        old_wd <- setwd("sub"); in_sub <- getwd() == "/workspace/sub"; setwd(old_wd)

        fc_ok <- all(file.create("sub/f1.txt", "sub/f2.log", "sub/.hidden"))
        fc_warn <- tryCatch({ file.create("/no_such_dir/x.txt", showWarnings = TRUE); FALSE }, warning = function(w) TRUE)
        np_ok <- normalizePath("sub/f1.txt", mustWork = TRUE) == "/workspace/sub/f1.txt" &&
            tryCatch({ normalizePath("missing.xyz", mustWork = TRUE); FALSE }, error = function(e) TRUE) &&
            tryCatch({ normalizePath("missing.xyz", mustWork = NA); FALSE }, warning = function(w) TRUE)

        writeLines("part1", "sub/f1.txt"); writeLines("part2", "sub/f2.log")
        fa_ok <- file.append("sub/f1.txt", "sub/f2.log"); appended_lines <- readLines("sub/f1.txt")
        fcopy_ok <- file.copy("sub/f1.txt", "sub/f1_copy.txt") &&
            !file.copy("sub/f1.txt", "sub/f1_copy.txt", overwrite = FALSE) &&
            file.copy("sub/f1.txt", "sub/deep") && file.copy("sub", "sub_tree_copy", recursive = TRUE)
        fren_ok <- file.rename("sub/f1_copy.txt", "sub/f1_moved.txt") &&
            tryCatch({ file.rename(c("a", "b"), "only_one"); FALSE }, error = function(e) TRUE)

        finfo <- file.info("sub/f1.txt", "sub", "does_not_exist")
        finfo_no_extra <- file.info("sub/f1.txt", extra_cols = FALSE)
        fsize <- file.size("sub/f1.txt", "does_not_exist"); fmtime <- file.mtime("sub/f1.txt"); fmode <- file.mode("sub/f1.txt")
        oct_chr <- as.character(fmode); oct_fmt <- format(fmode); oct_prt <- capture.output(print(fmode))
        facc <- file.access(c("sub/f1.txt", "does_not_exist"), mode = 4L)
        facc_err <- tryCatch({ file.access("sub/f1.txt", mode = 99L); FALSE }, error = function(e) TRUE)

        Sys.chmod("sub/f1_moved.txt", "0444", use_umask = FALSE)
        ro_access <- file.access("sub/f1_moved.txt", mode = 2L)[1L] == -1L
        unlink_ro <- unlink("sub/f1_moved.txt", force = TRUE) == 0L && !file.exists("sub/f1_moved.txt")

        lf_plain <- list.files("sub"); lf_all <- list.files("sub", all.files = TRUE, no.. = TRUE)
        lf_rec <- list.files("sub", pattern = "\\.txt$", recursive = TRUE, full.names = TRUE)
        ld_all <- list.dirs("sub", full.names = FALSE, recursive = TRUE)
        glob_hits <- Sys.glob("sub/*.[tl]*", dirmark = FALSE); glob_dirs <- Sys.glob("sub/*", dirmark = TRUE)
        unlink("sub_tree_copy", recursive = TRUE); frem_ok <- file.remove("sub/f2.log")
        td <- tempdir(check = TRUE); tf <- tempfile(c("a", "b"), tmpdir = td, fileext = c(".csv", ".rds")); tf_empty <- tempfile(character(0L))

        Sys.setenv(ROOK_A = "alpha", ROOK_B = 42L)
        setenv_err <- tryCatch({ Sys.setenv("unnamed"); FALSE }, error = function(e) TRUE)
        ge_one <- Sys.getenv("ROOK_A"); ge_multi <- Sys.getenv(c("ROOK_A", "ROOK_MISSING"), unset = "def"); ge_all <- Sys.getenv()
        Sys.unsetenv("ROOK_B"); ge_after_unset <- Sys.getenv("ROOK_B", unset = NA_character_)
        pid_ok <- Sys.getpid() > 0L; sinfo <- Sys.info(); sw <- Sys.which(c("rtool", "nope_bin"))
        Sys.sleep(0.1); sleep_err <- tryCatch({ Sys.sleep(-1); FALSE }, error = function(e) TRUE)
        u_cur <- Sys.umask(NA); u_prev <- Sys.umask("0027"); let_u_restore <- Sys.umask(u_cur)

        s2_cap <- system2("echo", c("hello", "system2"), stdout = TRUE)
        writeLines("stdin_payload", "s2_in.txt"); s2_cat <- system2("cat", stdin = "s2_in.txt", stdout = TRUE)
        s2_inp <- system2("cat", input = c("l1", "l2"), stdout = "s2_out.txt"); s2_file_back <- readLines("s2_out.txt")
        s2_fail_warn <- FALSE
        s2_fail <- withCallingHandlers(system2("fail_cmd", stdout = TRUE, stderr = TRUE, env = "K=V"),
            warning = function(w) { s2_fail_warn <<- TRUE; invokeRestart("muffleWarning") })
        sys_cap <- system("echo shell_ok", intern = TRUE)
        sys_code <- system("echo quiet", intern = FALSE, ignore.stdout = TRUE, ignore.stderr = TRUE)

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
                attr(s2_fail, "status") == 3L && identical(sys_cap, "shell_ok") && sys_code == 0L
        )
        "#,
    )?;
    Ok(())
}

/// Verifies Phase 6.4 `serialize`, `unserialize`, `saveRDS`/`readRDS`, `save`/`load`, `refhook`, and cyclic envs.
///
/// # Arguments
/// * `session` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all `RDS` v3 / v2 and `RData` roundtrips pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_phase6_4_rds_and_rdata(session: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        session,
        r#"
        setClass("PointS4", slots = c(x = "numeric", y = "numeric"))
        pt_s4 <- new("PointS4", x = 3.5, y = NA_real_)

        e_cyc1 <- new.env(parent = globalenv()); e_cyc2 <- new.env(parent = e_cyc1)
        e_cyc1$name <- "env_one"; e_cyc1$self <- e_cyc1; e_cyc1$peer <- e_cyc2; e_cyc2$back <- e_cyc1
        counter_fn <- local({ n <- 10L; function(d = 1L, ...) { n <<- n + d; n } })

        enc_vec <- c("café", "plain", NA_character_)
        Encoding(enc_vec) <- c("latin1", "UTF-8", "UTF-8")

        complex_payload <- list(
            nil = NULL, raw_v = as.raw(c(0L, 127L, 255L)), lgl_v = c(TRUE, FALSE, NA),
            int_v = c(-10L, 0L, NA_integer_), dbl_v = c(3.14, NA_real_, NaN, Inf, -Inf),
            cplx_v = complex(real = c(1.0, NA_real_), imaginary = c(2.0, -1.0)),
            chr_v = enc_vec, seq_v = 1L:1000000L, pl = pairlist(a = 1L, b = "two"),
            ex = expression(x + 1L, y * 2L), cl = quote(f(1L, tag = "v")),
            s4 = pt_s4, cyc = e_cyc1, fn_cl = counter_fn
        )

        raw_xdr <- serialize(complex_payload, NULL, ascii = FALSE, xdr = TRUE, version = 3L)
        raw_bin <- serialize(complex_payload, NULL, ascii = FALSE, xdr = FALSE, version = 3L)
        raw_asc <- serialize(complex_payload, NULL, ascii = TRUE, version = 3L)
        raw_v2 <- serialize(complex_payload, NULL, ascii = FALSE, version = 2L)
        e1305_err <- tryCatch({ serialize(1L, NULL, version = 99L); FALSE }, error = function(e) TRUE)

        u_xdr <- unserialize(raw_xdr); u_bin <- unserialize(raw_bin)
        u_asc <- unserialize(raw_asc); u_v2 <- unserialize(raw_v2)

        ext_env <- new.env(parent = emptyenv()); ext_env$secret <- 777L
        raw_hook <- serialize(list(e1 = ext_env, e2 = ext_env), NULL,
            refhook = function(e) if (identical(e, ext_env)) "EXT_KEY_1" else NULL)
        no_hook_err <- tryCatch({ unserialize(raw_hook); FALSE }, error = function(e) TRUE)
        restored_target <- new.env(parent = emptyenv()); restored_target$secret <- 999L
        u_hook <- unserialize(raw_hook, refhook = function(k) if (k == "EXT_KEY_1") restored_target else stop("bad key"))

        saveRDS(complex_payload, "model_gz.rds", compress = TRUE)
        saveRDS(complex_payload, "model_bz.rds", compress = "bzip2")
        saveRDS(complex_payload, "model_xz.rds", compress = "xz")
        saveRDS(complex_payload, "model_raw.rds", compress = FALSE, ascii = TRUE)
        rds_back <- readRDS("model_bz.rds")
        rds_empty_err <- tryCatch({ saveRDS(1L, ""); FALSE }, error = function(e) TRUE)

        shared_e <- new.env(parent = emptyenv()); shared_e$val <- 123L
        saved_a <- list(ref = shared_e, nums = c(1.0, NA_real_, NaN))
        saved_b <- list(ref = shared_e, seq = 10L:20L)
        save(saved_a, saved_b, file = "workspace.RData")
        missing_save_err <- tryCatch({ save(no_such_symbol_xyz, file = "bad.RData"); FALSE }, error = function(e) TRUE)

        load_dest <- new.env(parent = globalenv())
        load_out <- capture.output(loaded_syms <- load("workspace.RData", envir = load_dest, verbose = TRUE))
        load_dest$saved_a$ref$val <- 456L
        shared_preserved <- load_dest$saved_b$ref$val == 456L

        list(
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
    Ok(())
}

/// Verifies Phase 6.3 (`file.*`, `dir.*`, `Sys.*`, `system*`) and Phase 6.4 (`RDS` v3 & `RData`).
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn phase6_3_and_6_4_filesystem_sys_env_processes_and_rds_v3_serialization() -> RookResult<()> {
    let mut session = build_phase6_3_session()?;
    verify_phase6_3_vfs_sys_and_subprocesses(&mut session)?;
    verify_phase6_4_rds_and_rdata(&mut session)?;
    let (out, _) = run_mem_r("file.path('x', 'y')")?;
    ensure(
        out.value == RVal::scalar_str("x/y"),
        "run_mem_r smoke check",
    )
}

/// Exercises positive edge branches for shadowed specials, `cat`/`dput`/`octmode`, and connection edge cases.
///
/// # Arguments
/// * `sess` - Seeded Phase 6 edge `RSession`.
///
/// # Returns
/// `Ok(())` when all connection edge assertions pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_edge_vm_and_connections(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        shadow_sum <- local({
            capture.output <- function(x) x; save <- function(x) x; textConnection <- function(x) x
            capture.output(10L) + save(20L) + textConnection(12L)
        })
        tc_obj_app <- textConnection(object = nse_app_v, "a"); writeLines("app1", tc_obj_app); close(tc_obj_app)
        tc_open_tag <- textConnection(open = "r", "tagged_in"); tagged_in_res <- readLines(tc_open_tag); close(tc_open_tag)
        sym_in_res <- local({ sym_src <- c("sym1", "sym2"); c_in <- textConnection(sym_src, "r"); out <- readLines(c_in); close(c_in); out })

        writeLines("seed", "f_ok.txt")
        oct_pasted <- paste0(file.mode("f_ok.txt", "no_such_oct"))
        cat_out <- capture.output({
            cat("c_empty", NA_character_, file = ""); cat("\nc_stdout\n", file = stdout())
            cat("c_stderr_no_sink\n", file = stderr()); dput(123L); dput(456L, file = ""); dput(789L, file = stdout())
        })
        cat("first\n", file = "cat_app.txt", append = FALSE); cat("second\n", file = "cat_app.txt", append = TRUE)
        cat_app_lines <- readLines("cat_app.txt")

        s_man <- file("man_sink.txt", "w"); sink(s_man); close(s_man); cat("into_closed_output_sink\n"); sink()
        m_man <- file("man_msg.txt", "w"); sink(m_man, type = "message"); close(m_man); message("into_closed_msg_sink")
        discarded_err <- capture.output(cat("stderr_fallback\n", file = stderr())); sink(type = "message")

        int_open_ok <- isOpen(1L); empty_in_lines <- readLines("")
        empty_out_cap <- capture.output(writeChar("wc_std", "", eos = NULL))
        c_bz <- bzfile("auto_test.bz2", "wb"); writeLines("bz_ok", c_bz); close(c_bz)
        c_xz <- xzfile("auto_test.xz", "wb"); writeLines("xz_ok", c_xz); close(c_xz)
        auto_bz <- readLines("auto_test.bz2"); auto_xz <- readLines("auto_test.xz")
        writeLines("noext_ok", "noext_plain_file"); noext_back <- readLines("noext_plain_file")
        scoped_closed_lines <- readLines(file("f_ok.txt"))
        dc_cap <- do.call(capture.output, list(quote(1L + 1L)))
        close(file("", open = "w+"))
        z_open <- unz("archive.zip", "inner/hello.txt", open = "r"); z_open_l <- readLines(z_open); close(z_open)
        p_closed <- pipe("echo lazy_pipe"); open(p_closed); p_lazy_l <- readLines(p_closed); close(p_closed)
        tc_emp_mode <- textConnection(character(0L), open = ""); tc_emp_l <- readLines(tc_emp_mode); close(tc_emp_mode)
        tc_na_in <- textConnection(c("x", NA_character_)); tc_na_l <- readLines(tc_na_in); close(tc_na_in)
        prev_na_var <- c("p1", NA_character_); tc_app_na <- textConnection("prev_na_var", "a"); writeLines("p3", tc_app_na); close(tc_app_na)
        close(rawConnection(as.raw(1L:2L), open = ""))
        f_gz_unop <- file("auto_test.bz2"); gzc_unop <- gzcon(f_gz_unop); close(gzc_unop); close(f_gz_unop)
        f_sel_r <- file("f_ok.txt", "r"); f_sel_w <- file("sel_w.txt", "w")
        sel_def <- socketSelect(list(f_sel_r, f_sel_w)); sel_wr <- socketSelect(list(f_sel_r, f_sel_w), write = c(FALSE, TRUE))
        is_open_blank <- isOpen(f_sel_r, ""); sk_def <- seek(f_sel_r); sk_emp <- seek(f_sel_r, numeric(0L))
        close(f_sel_r); close(f_sel_w)

        tc_sink_open <- textConnection("tc_sink_v", "w"); sink(tc_sink_open); cat("via_open_tc\n"); sink(); close(tc_sink_open)
        sink("sink_app.txt", append = FALSE); cat("s1\n"); sink()
        sink("sink_app.txt", append = TRUE); cat("s2\n"); sink(); sink_app_l <- readLines("sink_app.txt")
        cap_vis <- capture.output(10L + 5L, type = character(0L), split = TRUE)
        cap_tail <- capture.output(cat("unterminated_tail"))
        cap_prt_err <- local({ print.boom_cls <- function(x, ...) stop("prt_boom"); tryCatch({ capture.output(structure(1L, class = "boom_cls")); FALSE }, error = function(e) TRUE) })

        list(
            vm_and_ext = shadow_sum == 42L && identical(nse_app_v, "app1") && identical(tagged_in_res, "tagged_in") &&
                identical(sym_in_res, c("sym1", "sym2")) && length(oct_pasted) == 2L && oct_pasted[2L] == "NA" &&
                length(cat_out) >= 4L && identical(cat_app_lines, c("first", "second")),
            conns_a = int_open_ok && length(empty_in_lines) == 0L && length(empty_out_cap) == 0L &&
                identical(auto_bz, "bz_ok") && identical(auto_xz, "xz_ok") && identical(scoped_closed_lines, "seed") && noext_back == "noext_ok",
            conns_b = length(dc_cap) == 1L && identical(z_open_l, "zip-open") && identical(p_lazy_l, "lazy_pipe") &&
                length(tc_emp_l) == 0L && identical(tc_na_l, c("x", "NA")) && identical(prev_na_var, c("p1", "NA", "p3")),
            conns_c = identical(sel_def, c(TRUE, FALSE)) && identical(sel_wr, c(TRUE, TRUE)) && is_open_blank &&
                sk_def == 0 && sk_emp == 0 && identical(tc_sink_v, "via_open_tc") && identical(sink_app_l, c("s1", "s2")) &&
                length(cap_vis) == 1L && identical(cap_tail, "unterminated_tail") && cap_prt_err
        )
        "#,
    )?;
    Ok(())
}

/// Exercises positive edge branches for `io_builtins.rs` (`readChar`, `scan`, `read.table`, `write.table`, `readBin`, `source`, `dump`).
///
/// # Arguments
/// * `sess` - Seeded Phase 6 edge `RSession`.
///
/// # Returns
/// `Ok(())` when all I/O builtin edge checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_edge_io_builtins(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        rl_exact <- readLines("cat_app.txt", n = 2L, ok = FALSE, warn = FALSE)
        cat("no_nl_quiet", file = "quiet_inc.txt")
        rl_quiet_inc <- readLines("quiet_inc.txt", warn = FALSE)
        wl_std <- capture.output({ writeLines(c("wl1", NA_character_)); writeLines("wl2", stdout()) })

        writeBin(as.raw(c(65L, 66L, 0L, 67L, 68L)), "rc_bytes.bin")
        rc_conn_ub <- readChar("rc_bytes.bin", c(2L, NA_integer_, 0L, 10L, 5L), useBytes = TRUE)
        rc_raw_ub <- readChar(as.raw(c(65L, 0L, 66L, 67L)), c(0L, NA_integer_, 2L, 5L, 5L), useBytes = TRUE)
        rc_raw_ch <- readChar(as.raw(c(65L, 0L, 66L, 67L)), c(0L, NA_integer_, 2L, 5L, 5L), useBytes = FALSE)
        writeChar(c("hi", NA_character_), "wc_def.bin")
        wc_empty_lim <- writeChar("abc", raw(0L), nchars = integer(0L))
        wc_na_lim <- writeChar("abc", raw(0L), nchars = NA_integer_)

        sc_nl <- scan(text = c("line\\tone", NA_character_), what = "", sep = "\n", nmax = 2L, nlines = 2L, na.strings = c("NA", ""), allowEscapes = TRUE)
        sc_empty_cells <- scan(text = ",,\n1,TRUE,2.5", sep = ",", what = list(i = 0L, l = TRUE, d = 0.0), nmax = 2L, na.strings = "NA")
        sc_q_na <- scan(text = "\"NA\" \"\"", what = "", na.strings = c("", "NA"))
        rt_esc <- read.table(text = "a\\tb 1\nc 2", header = FALSE, nrows = 1L, allowEscapes = TRUE, check.names = FALSE, col.names = c("1a", NA_character_), row.names = "row_one", na.strings = "NA", stringsAsFactors = TRUE)

        df_small <- data.frame(a = 1L:2L, b = c("x", "y"))
        df_int_rn <- structure(list(x = 1L:2L), class = "data.frame", row.names = c(10L, NA_integer_))
        wt_caps <- capture.output({
            write.table(data.frame(), file = ""); write.table(df_small)
            write.table(df_small, stdout(), row.names = 1L, col.names = TRUE)
            write.csv(df_small, "", row.names = c("r1", NA_character_), col.names = TRUE)
            write.table(df_small, "", col.names = c("C1", "C2")); write.table(df_int_rn, "")
        })
        write.table(df_small, "wt_app.txt", append = FALSE); write.table(df_small, "wt_app.txt", append = TRUE, col.names = FALSE)

        b_i2_le <- writeBin(c(10L, NA_integer_), raw(0L), size = 2L, endian = "little")
        r_i2_le_s <- readBin(b_i2_le, "integer", n = 2L, size = 2L, signed = TRUE, endian = "little")
        r_i2_le_u <- readBin(b_i2_le, "integer", n = 2L, size = 2L, signed = FALSE, endian = "little")
        b_i4_be <- writeBin(c(10L, NA_integer_), raw(0L), size = 4L, endian = "big")
        r_i4_be <- readBin(b_i4_be, "integer", n = 2L, size = 4L, endian = "big")
        b_f4_be <- writeBin(c(1.5, NA_real_, NaN), raw(0L), size = 4L, endian = "big")
        r_f4_be <- readBin(b_f4_be, "double", n = 3L, size = 4L, endian = "big")
        r_protos <- list(readBin(raw(4L), logical()), readBin(raw(2L), raw()), readBin(raw(16L), complex()), readBin(as.raw(c(90L, 0L)), character()), readBin(as.raw(c(90L, 0L)), character(0L)))
        writeBin("one", "one_chr.bin"); r_chr_eof <- readBin("one_chr.bin", "character", n = 4L)

        bsrv <- serverSocket(0L); bcli <- socketConnection("localhost", port = attr(bsrv, "port"), open = "a+b"); bacc <- socketAccept(bsrv, open = "a+b")
        writeBin(12345L, bcli); sock_bin_int <- readBin(bacc, "integer", n = 1L); close(bcli); close(bacc); close(bsrv)

        writeLines("root_x <- 55L", "/root_script.R"); source("/root_script.R", local = FALSE, chdir = TRUE)
        src_env_custom <- new.env(parent = globalenv()); source("/root_script.R", local = src_env_custom)
        tc_script <- textConnection("1L + 2L"); source(tc_script, chdir = TRUE); close(tc_script)
        source("", chdir = TRUE); sys.source("/root_script.R"); parsed_all <- parse(text = c("1 + 1", "2 + 2"))
        dmp_env <- new.env(parent = emptyenv()); dmp_env$dv <- 88L
        dump(c("dv", "missing_dv"), "dmp_a.R", append = FALSE, envir = dmp_env); dump("dv", "dmp_a.R", append = TRUE, envir = dmp_env)

        list(
            io_a = length(rl_exact) == 2L && identical(rl_quiet_inc, "no_nl_quiet") && length(wl_std) >= 3L &&
                length(rc_conn_ub) == 4L && is.na(rc_conn_ub[2L]) && length(rc_raw_ub) == 4L && length(rc_raw_ch) == 4L &&
                length(wc_empty_lim) == 4L && length(wc_na_lim) == 4L,
            io_b = length(sc_nl) == 2L && is.na(sc_empty_cells$i[1L]) && is.na(sc_empty_cells$l[1L]) && is.na(sc_empty_cells$d[1L]) &&
                identical(sc_q_na, c(NA_character_, "")) && nrow(rt_esc) == 1L && is.factor(rt_esc[[1L]]) && length(wt_caps) >= 8L,
            io_c = identical(r_i2_le_s[1L], 10L) && identical(r_i2_le_u[1L], 10L) &&
                identical(r_i4_be[1L], 10L) && r_f4_be[1L] == 1.5 && is.na(r_f4_be[2L]) && is.nan(r_f4_be[3L]) &&
                length(r_protos) == 5L && identical(r_chr_eof, "one") && sock_bin_int == 12345L &&
                root_x == 55L && src_env_custom$root_x == 55L && length(parsed_all) == 2L
        )
        "#,
    )?;
    Ok(())
}

/// Exercises positive edge branches for `sys_rds_builtins.rs` (paths, `unlink`, `file.copy`, `Sys.glob`, `Sys.getenv`, `system2`).
///
/// # Arguments
/// * `sess` - Seeded Phase 6 edge `RSession`.
///
/// # Returns
/// `Ok(())` when all VFS/system edge checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_edge_sys_and_glob(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        fp_emp <- file.path(); fp_fsep <- file.path("a", "b", fsep = character(0L)); pe_tilde <- path.expand("~")
        win_bd <- basename("C:/") == "" && dirname("C:/") == "C:/" && dirname("C:/d/f.R") == "C:/d" &&
            basename("/top.R") == "top.R" && dirname("/top.R") == "/"

        np_warn <- FALSE
        np_res <- withCallingHandlers(normalizePath(c("f_ok.txt", NA_character_, "absent_np.txt")),
            warning = function(w) { np_warn <<- TRUE; invokeRestart("muffleWarning") })
        np_false <- normalizePath("absent_np.txt", mustWork = FALSE)

        fc_edge <- file.create("", NA_character_, showWarnings = FALSE)
        dir.create("u_dir/sub_u", recursive = TRUE); writeLines("g", "u_dir/a.tmp")
        ul_null <- unlink(NULL); ul_skip <- unlink(c("", NA_character_))
        ul_glob_and_fail <- unlink(c("u_dir/*.tmp", "u_dir/no_hit_*", "u_dir"), recursive = FALSE)

        fr_edge <- file.rename(c("", "f_ok.txt"), c("dst.txt", ""))
        fc_emp1 <- file.copy(character(0L), "u_dir"); fc_emp2 <- file.copy("f_ok.txt", character(0L))
        fc_blanks <- file.copy(c("", "f_ok.txt"), c("x", "")); fc_nosrc <- file.copy("no_such_src.txt", "no_such_dst.txt")
        fc_root <- file.copy("/", "u_dir"); fc_nonrec <- file.copy("u_dir", "u_dir_nonrec", recursive = FALSE)
        fc_blocked <- file.copy("u_dir", "f_ok.txt/blocked", recursive = TRUE)
        writeLines("c_in_u", "u_dir/keep.txt"); dir.create("u_dir_ow"); file.copy("u_dir", "u_dir_ow", recursive = TRUE)
        fc_ow_fail <- file.copy("u_dir", "u_dir_ow", overwrite = FALSE, recursive = TRUE)
        fa_emp1 <- file.append(character(0L), "f_ok.txt"); fa_emp2 <- file.append("f_ok.txt", character(0L)); fa_na <- file.append(NA_character_, "f_ok.txt")

        Sys.chmod("f_ok.txt", "0755", use_umask = FALSE); fi_exec <- file.info("f_ok.txt", NA_character_)
        Sys.chmod("f_ok.txt", "0000", use_umask = FALSE)
        fa_0 <- file.access("f_ok.txt", mode = 0L); fa_1 <- file.access("f_ok.txt", mode = 1L)
        fa_2 <- file.access("f_ok.txt", mode = 2L); fa_4 <- file.access("f_ok.txt", mode = 4L)
        Sys.chmod("f_ok.txt", "0644", use_umask = FALSE)
        dir.create("u_dir", showWarnings = FALSE); dir.create("u_dir/int_mode", mode = 493L)

        lf_dots <- list.files(c("no_such_dir", "/"), all.files = TRUE, full.names = TRUE, no.. = FALSE, pattern = "^\\.")
        lf_nomatch_dots <- list.files("u_dir", all.files = TRUE, no.. = FALSE, pattern = "^keep")
        lf_inc_dirs <- list.files("u_dir", recursive = TRUE, include.dirs = TRUE)
        ld_full <- list.dirs(c("no_such_dir", "u_dir"), full.names = TRUE, recursive = TRUE)
        ld_shallow <- list.dirs("u_dir", full.names = FALSE, recursive = FALSE)
        tf_e1 <- tempfile("a", tmpdir = character(0L)); tf_e2 <- tempfile("a", fileext = character(0L))

        writeLines("br", "u_dir/[open")
        glob_all <- Sys.glob(c("", NA_character_, "/", "/workspace/*", "/*/*", "?_dir/[a-z]*", "u_dir/[!z]*", "u_dir/[open*", "u_dir/[nope*", "u_dir/keep.txt?", "u_dir/keep.txt[a]", "no_such_glob_root/*"))
        ge_nonames <- Sys.getenv(names = FALSE); ge_1_named <- Sys.getenv("PATH", names = TRUE)
        ge_2_unnamed <- Sys.getenv(c("PATH", "PATH"), names = FALSE); ge_with_na <- Sys.getenv(c("PATH", NA_character_))
        Sys.setenv(EMPTY_CHR_VAR = character(0L)); um_0 <- Sys.umask(); um_prev <- Sys.umask(0L); Sys.umask(um_0)

        s2_con_cap <- capture.output({
            system2("echo", "to_console"); system2("fail_cmd")
            system2("fail_cmd", stdout = FALSE, stderr = NULL, env = c("A=1", "NO_EQ"))
            system2("fail_cmd", stdout = NULL, stderr = "s2_err_file.txt")
            system("cat", intern = FALSE, ignore.stdout = FALSE, input = c("from_sys_input", NA_character_))
        })
        tc_s2_msg <- textConnection("s2_msg_lines", "w"); sink(tc_s2_msg, type = "message"); system2("fail_cmd", stdout = FALSE); sink(type = "message"); close(tc_s2_msg)
        s2_empty <- system2("empty_cmd", stdout = TRUE)

        list(
            sys_a = length(fp_emp) == 0L && fp_fsep == "a/b" && pe_tilde == "/home/rook" && win_bd &&
                np_warn && is.na(np_res[2L]) && !is.na(np_false) && identical(fc_edge, c(FALSE, FALSE)) &&
                ul_null == 0L && ul_skip == 0L && ul_glob_and_fail == 1L,
            sys_b = identical(fr_edge, c(FALSE, FALSE)) && length(fc_emp1) == 0L && length(fc_emp2) == 0L &&
                identical(fc_blanks, c(FALSE, FALSE)) && !fc_nosrc && !fc_root && !fc_nonrec && !fc_blocked && !fc_ow_fail &&
                length(fa_emp1) == 0L && length(fa_emp2) == 0L && !fa_na,
            sys_c = fi_exec$exe[1L] == "yes" && fa_0 == 0L && fa_1 == -1L && fa_2 == -1L && fa_4 == -1L &&
                length(lf_dots) >= 2L && length(lf_nomatch_dots) == 1L && ("sub_u" %in% lf_inc_dirs) &&
                length(ld_full) >= 2L && length(ld_shallow) >= 2L && length(tf_e1) == 0L && length(tf_e2) == 0L && inherits(um_prev, "octmode"),
            sys_d = ("/" %in% glob_all) && any(grepl("\\[open", glob_all)) &&
                is.null(names(ge_nonames)) && names(ge_1_named) == "PATH" && is.null(names(ge_2_unnamed)) && is.na(ge_with_na[2L]) &&
                length(s2_con_cap) >= 3L && length(s2_msg_lines) >= 1L && length(s2_empty) == 0L
        )
        "#,
    )?;
    Ok(())
}

/// Exercises positive edge branches for `RDS`/`RData` connection targets, frame promises, and micro-branches.
///
/// # Arguments
/// * `sess` - Seeded Phase 6 edge `RSession`.
///
/// # Returns
/// `Ok(())` when all `RDS`/`RData` and micro-branch checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_edge_rds_and_micro_branches(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        serialize(list(k = 7L), "ser_file.rds"); u_from_file <- unserialize("ser_file.rds")
        rc_sw <- rawConnection(raw(0L), "wb"); saveRDS(99L, rc_sw); rds_raw_b <- rawConnectionValue(rc_sw); close(rc_sw)
        rc_sr <- rawConnection(rds_raw_b, "rb"); u_from_rc <- readRDS(rc_sr); close(rc_sr)

        frame_ser_fn <- function(miss_x, prom_y = 3L * 4L, ...) serialize(environment(), NULL)
        u_frame <- unserialize(frame_ser_fn(, prom_y = 6L * 7L, extra_dot = 1L))

        special_rds <- unserialize(serialize(list(b = sum, be = baseenv(), dseq = astro_dbl, attributed = structure(10L, custom_tag = "ok")), NULL, ascii = NA))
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
        rm(save_obj_1); loaded_quiet <- load("str_save.RData")

        vm_extra_ok <- local({
            sym_v <- 5L; capture.output <- sum; save <- sum; textConnection <- sum
            s1 <- capture.output(1L) + save(2L) + textConnection(sym_v)
            textConnection <- function(foo = 0L) foo
            s2 <- textConnection(foo = sym_v) + textConnection(sym_v)
            s1 == 8L && s2 == 10L
        })
        f_pb_na <- file("f_ok.txt", "r"); pushBack(c("a", NA_character_), f_pb_na); pb_na_back <- readLines(f_pb_na, n = 2L); close(f_pb_na)
        close(textConnection(NULL, "a"))

        rc_eof_zero_ub <- readChar(as.raw(c(65L, 66L)), c(2L, 0L, 1L), useBytes = TRUE)
        rc_eof_zero_ch <- readChar(as.raw(c(65L, 66L)), c(2L, 0L, 1L), useBytes = FALSE)
        sc_na_int <- scan(text = "NA 7", what = 0L)
        rb_chr_lim <- readBin(as.raw(c(65L, 0L, 66L, 0L)), "character", n = 1L)
        wt_chr_rn <- capture.output(write.table(data.frame(a = 1L:2L, row.names = c("ra", "rb")), ""))

        ul_plain_miss <- unlink("no_such_plain_file_xyz.txt")
        fa_ro_w <- file.access("ro.txt", mode = 2L); fa_ok_w <- file.access("f_ok.txt", mode = 2L); fa_dir_x <- file.access("u_dir", mode = 1L)
        lf_nodot <- list.files("u_dir", all.files = TRUE, recursive = FALSE, no.. = TRUE)
        lf_all_rec <- list.files("u_dir", all.files = TRUE, recursive = TRUE)
        system2("empty_cmd", stdout = "")
        fp_miss_arg <- file.path("a", , "b"); dn_extra <- dirname(c("ab", "C:/f.R", "ab/f.R")); fi_tag_miss <- file.info(tag1 = "f_ok.txt", )
        dir.create("u_dir/sub_u/leaf_u", recursive = TRUE); ld_deep2 <- list.dirs("u_dir", recursive = TRUE)
        writeLines("dot", "u_dir/.dotfile")
        glob_extra <- Sys.glob(c("u_dir/.*", "/workspace/*/keep.txt", "u_dir/[k-]*", "u_dir/[m-z]*", "u_dir/[a-c]*"))
        glob_root_dm <- Sys.glob("/", dirmark = TRUE)

        u8_str <- "café"; Encoding(u8_str) <- "UTF-8"
        rds_extra_ok <- local({
            r1 <- unserialize(serialize(structure("abc", my_attr = 1L), NULL))
            r2 <- unserialize(serialize(u8_str, NULL))
            r3 <- unserialize(serialize(new.env(parent = baseenv()), NULL))
            r_special_envs <- unserialize(serialize(list(emptyenv(), globalenv()), NULL))
            eh <- new.env(); saveRDS(eh, "rh_ok.rds", refhook = function(e) "K"); r4 <- readRDS("rh_ok.rds", refhook = function(k) new.env())
            fn_ok <- eval(quote(function() 42L), eh)
            raw_fe <- serialize(fn_ok, NULL, refhook = function(e) if (identical(e, eh)) "K" else NULL)
            fn_back <- unserialize(raw_fe, refhook = function(k) new.env(parent = baseenv()))
            attr(r1, "my_attr") == 1L && r2 == "café" && is.environment(r3) && is.environment(r4) &&
                identical(r_special_envs[[1L]], emptyenv()) && identical(r_special_envs[[2L]], globalenv()) &&
                length(lf_all_rec) >= 1L && fn_back() == 42L
        })

        list(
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
                any(grepl("leaf_u", ld_deep2)) && length(glob_extra) >= 2L && identical(glob_root_dm, "/") && rds_extra_ok
        )
        "#,
    )?;
    Ok(())
}

/// Exhaustively exercises remaining Phase 6 positive edge and fallback branches.
///
/// # Returns
/// `Ok(())` when every positive edge branch passes.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn exhaust_phase6_positive_edge_branches() -> RookResult<()> {
    let mut sess = build_phase6_edge_session()?;
    verify_edge_vm_and_connections(&mut sess)?;
    verify_edge_io_builtins(&mut sess)?;
    verify_edge_sys_and_glob(&mut sess)?;
    verify_edge_rds_and_micro_branches(&mut sess)
}
