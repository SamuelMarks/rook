// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 6 argument-validation, coercion, broken-socket, and callback `?` error-propagation tests.

use super::{build_phase6_edge_session, expect_session_any_errs, expect_session_errs};
use rook_core::FileId;
use rook_error::{RookError, RookResult};
use rook_eval::RSession;
use rook_eval::vm::Vm;
use rook_rt::ConnectionBackend;

/// Seeds `build_phase6_edge_session()` with VFS files and a severed `dead_sc` socket connection.
///
/// # Returns
/// Seeded `RSession` ready for all Phase 6 error-propagation checks.
///
/// # Errors
/// Propagates setup or socket-lookup errors.
fn build_seeded_phase6_error_session() -> RookResult<RSession> {
    let mut sess = build_phase6_edge_session()?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        writeLines("seed", "f_ok.txt")
        cat("no_nl_quiet", file = "quiet_inc.txt")
        dir.create("u_dir", showWarnings = FALSE)
        root_x <- 55L
        save("root_x", file = "str_save.RData", ascii = TRUE, envir = globalenv())
        dead_srv <- serverSocket(0L)
        dead_sc <- socketConnection("localhost", port = attr(dead_srv, "port"), open = "a+b")
        close(dead_srv)
        "#,
    )?;
    let dead_sc_val = sess
        .vm
        .lookup_var(Vm::GLOBAL_ENV, "dead_sc", false)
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
    Ok(sess)
}

/// Verifies `cat`, `dput`, `textConnection` NSE, and connection constructor/codec error branches.
///
/// # Arguments
/// * `sess` - Seeded `RSession`.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates mismatched error cases.
fn verify_conn_constructor_and_codec_errors(sess: &mut RSession) -> RookResult<()> {
    expect_session_errs(
        sess,
        &[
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
        ],
    )
}

/// Error cases for socket, stream lifecycle, `seek`, `pushBack`, `sink`, and `capture.output`.
const SOCKET_LIFECYCLE_SINK_ERRS: &[(&str, &str)] = &[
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
];

/// Verifies `readLines`, `writeLines`, `readChar`, `writeChar`, `count.fields`, `scan`, and `read.table` error branches.
///
/// # Arguments
/// * `sess` - Seeded [`RSession`].
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates mismatched error cases.
fn verify_text_scan_and_read_table_errors(sess: &mut RSession) -> RookResult<()> {
    expect_session_errs(
        sess,
        &[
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
        ],
    )
}

/// Error cases for `write.table`, `writeBin`/`readBin`, `source`/`sys.source`, `parse`/`str2lang`, and `dump`/`dget`.
const WRITE_TABLE_BIN_SCRIPT_ERRS: &[(&str, &str)] = &[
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
];

/// Error cases for `setwd`, `file.*`, `dir.*`, `list.files`, `Sys.*`, and `system`/`system2`.
const VFS_SYS_PROC_ERRS: &[(&str, &str)] = &[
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
];

/// Substring-matched `RDS`, `RData`, and `refhook` error cases.
const RDS_RDATA_MATCHED_ERRS: &[(&str, &str)] = &[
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
        "serialize(fn_env_formal, NULL, refhook = function(e) 123L)",
        "character(1)",
    ),
    (
        "serialize(fn_env_body, NULL, refhook = function(e) 123L)",
        "character(1)",
    ),
    (
        "local({ setClass('EnvS4', slots = c(e = 'ANY')); s4e <- new('EnvS4', e = new.env()); serialize(s4e, NULL, refhook = function(e) 123L) })",
        "character(1)",
    ),
    (
        "local({ as.data.frame.err_df <- function(x, ...) stop('adf_boom'); write.table(structure(1L, class = 'err_df')) })",
        "adf_boom",
    ),
    (
        "local({ e_dp <- new.env(parent = emptyenv()); delayedAssign('p', stop('save_dp_boom'), assign.env = e_dp); save(e_dp, file = 'dp.RData') })",
        "save_dp_boom",
    ),
    (
        "local({ f_pr <- function(x = stop('prom_boom')) serialize(environment(), NULL); f_pr() })",
        "prom_boom",
    ),
    ("unserialize()", "argument \"connection\" is missing"),
    ("unserialize(character(0L))", "invalid 'file'"),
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
    ("readRDS()", "argument \"file\" is missing"),
    ("readRDS('')", "non-empty"),
    ("save(root_x, file = stop('sv_f_err'))", "sv_f_err"),
    ("save(stop('sv_arg_err'), file = 'x.RData')", "sv_arg_err"),
    ("save(root_x)", "'file' must be specified"),
    ("save(root_x, file = '')", "non-empty"),
    (
        "save(root_x, file = 'x.RData', envir = 123L)",
        "invalid 'envir'",
    ),
    ("load()", "argument \"file\" is missing"),
    ("load('')", "non-empty"),
    ("load('str_save.RData', envir = 123L)", "invalid 'envir'"),
];

/// Verifies `serialize`/`unserialize`, `refhook` export/import, `dead_sc` socket errors, and `saveRDS`/`readRDS`/`save`/`load` error branches.
///
/// # Arguments
/// * `sess` - Seeded `RSession`.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates mismatched error cases.
fn verify_rds_rdata_and_dead_socket_errors(sess: &mut RSession) -> RookResult<()> {
    expect_session_any_errs(
        sess,
        &[
            "serialize(1L, NULL, ascii = new.env())",
            "serialize(1L, NULL, xdr = NA)",
            "serialize(1L, NULL, version = new.env())",
            "serialize(structure(1L, bad_at = new.env()), NULL, refhook = function(e) 123L)",
            "serialize(list(new.env()), NULL, refhook = function(e) 123L)",
            "serialize(as.call(list(new.env())), NULL, refhook = function(e) 123L)",
            "serialize(as.call(list(quote(f), new.env())), NULL, refhook = function(e) 123L)",
            "serialize(local({ function() 1L }), NULL, refhook = function(e) 123L)",
            "local({ p_outer <- new.env(parent = new.env()); serialize(p_outer, NULL, refhook = function(e) if (!identical(e, p_outer)) 123L else NULL) })",
            "local({ e_in <- new.env(parent = emptyenv()); e_in$sub <- new.env(); serialize(e_in, NULL, refhook = function(e) if (!identical(e, e_in)) 123L else NULL) })",
            "readLines(NULL)",
            "socketSelect(astro)",
            "socketSelect(list(dead_sc))",
            "scan(stdout())",
            "readChar(dead_sc, 2L, useBytes = TRUE)",
            "readChar(dead_sc, 2L, useBytes = FALSE)",
            "readBin(dead_sc, 'integer')",
            "str2lang(123L)",
            "str2lang(c('a', 'b'))",
            "load('hook_env.RData')",
            "load('hook_root.RData')",
            "readRDS(NULL)",
            "saveRDS(1L, 99L)",
            "local({ f_pr2 <- function(x = new.env()) serialize(environment(), NULL, refhook = function(e) if (identical(e, x)) 123L else NULL); f_pr2() })",
            "serialize(1L, '/no_dir_xyz/s.rds')",
            "serialize(1L, stdin())",
            "unserialize('no_such_u.rds')",
            "unserialize(stdout())",
            "unserialize(as.raw(c(1L, 2L)))",
            "saveRDS(1L, 'x.rds', ascii = new.env())",
            "saveRDS(1L, 'x.rds', version = 99L)",
            "saveRDS(1L, 'x.rds', compress = 'lz4')",
            "saveRDS(1L, 'x.rds', compress = NA)",
            "saveRDS(new.env(), 'x.rds', refhook = function(e) 123L)",
            "saveRDS(1L, '/no_dir_xyz/x.rds')",
            "saveRDS(1L, stdin())",
            "readRDS('no_such_rr.rds')",
            "readRDS('f_ok.txt')",
            "local({ eh <- new.env(); saveRDS(local({ e2 <- new.env(parent = eh); e2 }), 'rh_p.rds', refhook = function(e) if (identical(e, eh)) 'K' else NULL); readRDS('rh_p.rds') })",
            "local({ eh <- new.env(); saveRDS(eh, 'rh_root.rds', refhook = function(e) 'K'); readRDS('rh_root.rds') })",
            "save(new.env(), file = 'x.RData')",
            "do.call(save, list(list = new.env(), file = 'x.RData'))",
            "save(root_x, file = 'x.RData', ascii = new.env())",
            "save(root_x, file = 'x.RData', version = 99L)",
            "save(root_x, file = 'x.RData', compress = NA)",
            "save(root_x, file = '/no_dir_xyz/x.RData')",
            "load('str_save.RData', verbose = NA)",
            "load('no_such_ld.RData')",
            "load('f_ok.txt')",
        ],
    )?;
    expect_session_errs(sess, RDS_RDATA_MATCHED_ERRS)
}

/// Exhaustively exercises all Phase 6 argument-validation, broken-socket, and `?` error-propagation paths.
///
/// # Returns
/// `Ok(())` when every error path behaves as specified.
///
/// # Errors
/// Propagates unexpected successes or mismatched diagnostics.
#[test]
fn exhaust_phase6_error_and_unwind_branches() -> RookResult<()> {
    let mut sess = build_seeded_phase6_error_session()?;
    verify_conn_constructor_and_codec_errors(&mut sess)?;
    expect_session_errs(&mut sess, SOCKET_LIFECYCLE_SINK_ERRS)?;
    verify_text_scan_and_read_table_errors(&mut sess)?;
    expect_session_errs(&mut sess, WRITE_TABLE_BIN_SCRIPT_ERRS)?;
    expect_session_errs(&mut sess, VFS_SYS_PROC_ERRS)?;
    verify_rds_rdata_and_dead_socket_errors(&mut sess)
}
