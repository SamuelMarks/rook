// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end and 100%-branch-coverage tests for Phase 14.1 (`crates/rook-eval/src/help_rd.rs`):
//! `.Rd` recursive-descent parsing, `E1603` syntax errors, ASCII/ANSI/HTML5 rendering, `?`/`??`,
//! `help`, `help.search`, `apropos`, `find`, `args`, `example`, and `tools::Rd2txt`/`Rd2HTML`.

use super::{assert_session_errs, write_vfs_bytes};
use rook_core::FileId;
use rook_error::{DiagnosticCode, RookResult, ensure};
use rook_eval::{
    RSession,
    help_rd::{
        extract_rd_examples_r, flatten_nodes_plain, flatten_nodes_raw, html_escape,
        parse_rd_document, render_rd_to_html, render_rd_to_txt,
    },
    vm::Vm,
};

/// Sample rich `.Rd` manual page covering macros, escapes, `\arguments`, `\itemize`, `\value`, and `\dontrun`.
const RICH_RD_SOURCE: &str = r#"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
% Comment line with {unbalanced braces ignored!
\name{rich_topic}
\alias{   }
\title{Rich   \R{}   Topic & <HTML> "Escapes" 100\%}
\description{
   Evaluates \{braced\} expressions in \emph{clean-room} \strong{fast} \custom.macro_1{rook} mode
  with \dots and \\ backslashes. {Grouped prose.}
}
\usage{
rich_topic(x, fn = function(a) { a + 1L }, ...)
}
\arguments{
  \item{x}{Primary numeric vector.}
  \item{...}{Additional arguments.}
  TextIgnoredBetweenItems
}
\details{
  Bullet summary:
  \itemize{
    \item First bullet
    \item Second bullet
  }
}
\value{
  Named list containing:
  \item{score}{Computed numeric score.}
}
\seealso{\code{\link{sum}}, \code{\link[stats]{rnorm}}}
\keyword{programming}
\concept{clean-room}
\docType{function}
\encoding{UTF-8}
\examples{
res <- \code{2L} + 3L
# \link{sum} \emph{note}
blk <- { a <- 1L; a + res }
\dontrun{
stop("never_run_by_default")
}
}
"#;

/// Verifies `.Rd` recursive-descent parsing, ASCII/ANSI terminal rendering, and HTML5 rendering.
///
/// # Returns
/// `Ok(())` when all rich and minimal `.Rd` parse and render checks pass.
///
/// # Errors
/// Propagates parsing or assertion errors.
fn verify_rd_parse_and_renderers() -> RookResult<()> {
    let doc = parse_rd_document("rich_topic.Rd", RICH_RD_SOURCE)?;
    ensure(
        doc.name == "rich_topic" && doc.aliases == vec!["rich_topic".to_owned()],
        "default alias populated from \\name when \\alias omitted",
    )?;
    ensure(
        doc.title.contains("100%") && doc.arguments.len() == 2,
        "escaped percent and 2 \\arguments items parsed",
    )?;
    ensure(
        !flatten_nodes_plain(&doc.description).is_empty()
            && flatten_nodes_raw(&doc.value, true).contains("score: Computed"),
        "flatten_nodes_plain and flatten_nodes_raw on \\item",
    )?;

    let ex_default = extract_rd_examples_r(&doc, false);
    let ex_all = extract_rd_examples_r(&doc, true);
    ensure(
        ex_default.contains("res <- 2L + 3L")
            && !ex_default.contains("never_run_by_default")
            && ex_all.contains("never_run_by_default"),
        "extract_rd_examples_r respects run_dontrun flag",
    )?;

    let txt_ascii = render_rd_to_txt(&doc, None, false);
    let txt_ansi = render_rd_to_txt(&doc, Some("demoPkg"), true);
    ensure(
        txt_ascii.contains("R Documentation")
            && txt_ascii.contains("stats::rnorm")
            && txt_ascii.contains("## Not run:")
            && txt_ansi.contains("package:demoPkg")
            && txt_ansi.contains("\x1b[1;4mDescription\x1b[0m"),
        "ASCII and ANSI terminal renderers",
    )?;

    let html_default = render_rd_to_html(&doc, None);
    let html_pkg = render_rd_to_html(&doc, Some("demoPkg"));
    ensure(
        html_default.contains("<!DOCTYPE html>")
            && html_default.contains("&amp; &lt;HTML&gt; &quot;Escapes&quot;")
            && html_default.contains("<em>clean-room</em>")
            && html_default.contains("<strong>fast</strong>")
            && html_default.contains("<a href=\"#rnorm\"><code>stats::rnorm</code></a>")
            && html_pkg.contains("{demoPkg}")
            && html_escape("a&b<c>\"d") == "a&amp;b&lt;c&gt;&quot;d",
        "HTML5 renderer and entity escaping",
    )?;

    let min_doc = parse_rd_document("min.Rd", "\\name{m}\\alias{m_al}\\title{Min}")?;
    ensure(
        render_rd_to_txt(&min_doc, Some(""), false).contains("R Documentation")
            && render_rd_to_html(&min_doc, Some("")).contains("{R}"),
        "minimal .Rd rendering",
    )
}

/// Verifies `.Rd` recursive-descent parsing, `E1603` syntax errors, and ASCII/ANSI/HTML5 rendering.
///
/// # Returns
/// `Ok(())` when all parser, renderer, and `E1603` error checks pass.
///
/// # Errors
/// Propagates parsing or assertion errors.
#[test]
fn rd_parser_terminal_ansi_html_renderers_and_e1603_errors_cover_all_branches() -> RookResult<()> {
    verify_rd_parse_and_renderers()?;
    for bad in [
        "stray_top_level_text",
        "\\",
        "\\name",
        "\\9invalid{}",
        "\\name missing_brace",
        "\\name{unclosed_brace",
        "\\name{n}\\title{t}\\description{{unclosed",
        "\\name{n}\\title{t}\\description{\\\n}",
        "\\name{n}\\title{t}\\description{\\",
        "\\name{n}\\title{t}\\description{\\1}",
        "\\name{n}\\title{t}\\description{\\code bad}",
        "\\name{n}\\title{t}\\description{\\link[stats] bad}",
        "\\name{n}\\title{t}\\examples{\\dontrun bad}",
        "\\name{n}\\title{t}\\arguments{\\item{unclosed",
        "\\name{n}\\title{t}\\arguments{\\item{a} missing_body}",
        "\\name{n}\\title{t}\\description{\\emph{unclosed",
        "\\name{n}\\title{t}\\seealso{\\link[unclosed_pkg{sum}}",
        "\\name{n}\\title{t}\\unknownTopSection{x}",
        "\\title{Missing Name}",
        "\\name{   }\\title{Blank Name}",
        "\\name{only_name}",
        "\\name{n}\\title{   }",
    ] {
        let res = parse_rd_document("bad.Rd", bad);
        ensure(
            matches!(res, Err(ref e) if e.code() == DiagnosticCode::RdSyntaxInvalid),
            &format!("expected E1603 RdSyntaxInvalid for: {bad}"),
        )?;
    }
    Ok(())
}

/// Populates `/custom_lib/mypkg/man/` with valid, broken, and non-`.Rd` fixtures.
///
/// # Arguments
/// * `sess` - Virtualized [`RSession`].
///
/// # Returns
/// `Ok(())` on VFS fixture creation.
///
/// # Errors
/// Propagates VFS or evaluation errors.
fn populate_custom_lib_rd_fixtures(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        "dir.create('/custom_lib/mypkg/man/sub', recursive = TRUE)",
    )?;
    write_vfs_bytes(sess, "/custom_lib/stray.txt", b"ignore")?;
    write_vfs_bytes(sess, "/custom_lib/mypkg/man/notes.txt", b"ignore")?;
    write_vfs_bytes(sess, "/custom_lib/mypkg/man/sub/nested.txt", b"ignore")?;
    write_vfs_bytes(
        sess,
        "/custom_lib/mypkg/man/broken.Rd",
        b"\\name{unclosed_bad_rd",
    )?;
    write_vfs_bytes(
        sess,
        "/custom_lib/mypkg/man/badsyn.Rd",
        br"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{badsyn}
\title{Broken Example Syntax}
\description{Used to verify example() R syntax error propagation.}
\examples{
1 + * 2
}
",
    )?;
    write_vfs_bytes(
        sess,
        "/custom_lib/mypkg/man/widget.Rd",
        br"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{widget-class}
\alias{widget}
\title{Custom Widget S4 Class}
\description{Installed package .Rd manual page.}
\examples{
w_val <- 77L
}
",
    )
}

/// Verifies `?`, `??`, `type?topic`, `help`, `help.search`, `apropos`, `find`, `args`, `example`, and `Rd2txt`/`Rd2HTML`.
///
/// # Arguments
/// * `sess` - Virtualized [`RSession`] with `/custom_lib` populated.
///
/// # Returns
/// `Ok(())` when all help-operator and introspection assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_help_operators_apropos_example_and_rd2html(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        .libPaths("/custom_lib")

        h1 <- ?sum; h2 <- ?("mean"); h3 <- ?stats::rnorm; h3_synth <- ?stats::pchisq
        h3_extra <- ?utils::sessionInfo; h4 <- ?stats:::lm; h5 <- ??normal; h5_chr <- ??"normal"
        h5_num <- ??123L; h5_null <- ??NULL; h6 <- (package?stats); h7 <- (class?widget)
        h7_alias <- ?widget; h8 <- (methods?setClass); h9 <- ?paste0; h10 <- ?toTitleCase
        h_miss <- ?nonexistent_topic_xyz
        h_nonsym_call <- ?list(f = identity)[[1L]]("sum")
        h_call <- ?`?`(sum(1L)); h_null <- ?`?`()
        stopifnot(inherits(h1, "help_files_with_topic"), length(h1) == 1L, length(h_miss) == 0L, inherits(h5, "hsearch"), nrow(h5$matches) >= 1L)

        topic_var <- "Tailcall"
        hh1 <- help(seq)
        hh2 <- help(topic_var, package = "base", character.only = TRUE)
        hh3 <- help("rnorm", package = "stats", help_type = "html")
        hs1 <- help.search("distribution", package = "stats")
        stopifnot(length(hh1) == 1L, length(hh2) == 1L, length(hh3) == 1L, inherits(hs1, "hsearch"), nrow(hs1$matches) >= 1L)

        my_apropos_fn <- function(a, b = 1L) a + b
        my_apropos_data <- 123L
        makeActiveBinding("my_apropos_active", function() 9L, .GlobalEnv)
        ap_all <- apropos("^my_apropos_")
        ap_all_where <- apropos("^my_apropos_", where = TRUE)
        ap_fn_nowhere <- apropos("^my_apropos_", where = FALSE, mode = "function")
        ap_fn <- apropos("^my_apropos_", where = TRUE, ignore.case = FALSE, mode = "function")
        fd_chr <- find("rnorm")
        fd_num <- find("my_apropos_fn", mode = "function", numeric. = TRUE)
        fd_rx <- find("^my_apropos_", simple.words = FALSE)
        stopifnot(
            length(ap_all) == 3L, length(ap_all_where) == 3L, identical(ap_fn_nowhere, "my_apropos_fn"),
            length(ap_fn) == 1L, identical(names(ap_fn), "my_apropos_fn"),
            "package:stats" %in% fd_chr, identical(names(fd_num), ".GlobalEnv"), ".GlobalEnv" %in% fd_rx
        )

        stopifnot(
            is.function(args(my_apropos_fn)), is.function(args("my_apropos_fn")),
            is.function(args(sum)), is.function(args(mean)), is.function(args(seq)),
            is.function(args(rnorm)), is.function(args(help)), is.function(args(example)),
            is.function(args(paste0)), is.null(args("nonexistent_fn_xyz")),
            is.null(args(character(0L))), is.null(args(42L))
        )

        ex_lines <- example(sum, give.lines = TRUE)
        ex_val <- example(sum)
        ex_loc <- example(declare, package = "base", local = TRUE, echo = FALSE)
        ex_empty <- example("paste0")
        ex_warn <- suppressWarnings(example("nonexistent_topic_xyz"))
        stopifnot(is.character(ex_lines), length(ex_lines) >= 2L, x == 15L, is.null(ex_empty), is.null(ex_warn))

        writeLines(c(
            "% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
            "\\name{vfs_rd}", "\\title{VFS Rd Title}", "\\description{VFS Rd Description.}"
        ), "vfs_topic.Rd")
        txt_inline <- tools::Rd2txt("\\name{inl}\\title{Inline}\\description{Desc}")
        txt_inline_pct <- tools::Rd2txt("% SPDX\n\\name{inl2}\\title{Inline2}\\description{Desc}")
        txt_file <- tools::Rd2txt("vfs_topic.Rd", out = "rendered_out.txt", package = "vfsPkg")
        html_inline <- tools::Rd2HTML("\\name{inl}\\title{Inline}\\description{Desc}")
        html_file <- tools::Rd2HTML("vfs_topic.Rd", out = "rendered_out.html", package = "vfsPkg")
        stopifnot(grepl("Inline", txt_inline), nzchar(txt_inline_pct), nzchar(txt_file), nzchar(html_file), file.exists("rendered_out.txt"), grepl("<!DOCTYPE html>", html_inline), file.exists("rendered_out.html"))
        "#,
    )?;
    let out = sess.take_stdout();
    ensure(
        out.contains("Sum of Vector Elements")
            && out.contains("<!DOCTYPE html>")
            && out.contains("sum> x <- sum(1L:5L)"),
        "expected rendered .Rd help, HTML help, and echoed example lines on stdout",
    )
}

/// Verifies `?`, `??`, `type?topic`, `help()`, `help.search()`, `apropos()`, `find()`, `args()`,
/// `example()`, `tools::Rd2txt()`, `tools::Rd2HTML()`, and installed package `man/*.Rd` discovery.
///
/// # Returns
/// `Ok(())` when all help builtins, unlabeled-env search, and negative diagnostics pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn help_operators_search_apropos_find_args_example_and_rd2html_cover_all_branches() -> RookResult<()>
{
    let mut sess = RSession::with_in_memory_io(Vec::new());
    populate_custom_lib_rd_fixtures(&mut sess)?;
    verify_help_operators_apropos_example_and_rd2html(&mut sess)?;

    let anon_env = sess.vm.alloc_env(Some(Vm::BASE_ENV));
    let global_idx = usize::try_from(Vm::GLOBAL_ENV).unwrap_or(2);
    let prev_parent = sess.vm.envs.get(global_idx).and_then(|g| g.parent);
    if let Some(gslot) = sess.vm.envs.get_mut(global_idx) {
        gslot.parent = Some(anon_env);
    }
    let _ = sess.eval_source(FileId::MIN, "invisible(apropos('^sum$'))")?;
    if let Some(gslot) = sess.vm.envs.get_mut(global_idx) {
        gslot.parent = prev_parent;
    }

    assert_session_errs(
        &mut sess,
        &[
            "`?`()",
            "?new.env()",
            "?stop('q_eval_err')",
            "help()",
            "help(, package = 'base')",
            "help(new.env(), character.only = TRUE)",
            "help('sum', package = new.env())",
            "help('sum', help_type = new.env())",
            "help('sum', help_type = 'latex')",
            "help('sum', character.only = NA)",
            "help.search()",
            "help.search(new.env())",
            "help.search(NA_character_)",
            "help.search('a', package = new.env())",
            "help.search('[unclosed')",
            "apropos()",
            "apropos(new.env())",
            "apropos(NA_character_)",
            "apropos('a', where = new.env())",
            "apropos('a', ignore.case = new.env())",
            "apropos('a', mode = new.env())",
            "apropos('[unclosed')",
            "find()",
            "find(new.env())",
            "find(NA_character_)",
            "find('a', mode = new.env())",
            "find('a', numeric. = new.env())",
            "find('a', simple.words = new.env())",
            "find('[unclosed', simple.words = FALSE)",
            "args()",
            "example()",
            "example(new.env(), character.only = TRUE)",
            "example('sum', package = new.env())",
            "example('sum', give.lines = new.env())",
            "example('sum', local = new.env())",
            "example('sum', echo = new.env())",
            "example('sum', run.dontrun = new.env())",
            "example(sum, run.dontrun = TRUE)",
            "example('badsyn')",
            "withCallingHandlers(example('nonexistent_topic_xyz'), warning = function(w) stop('warn_promoted'))",
            "tools::Rd2txt()",
            "tools::Rd2txt(new.env())",
            "tools::Rd2txt('missing_file_xyz.Rd')",
            r"tools::Rd2txt('\\name{unclosed')",
            r"tools::Rd2txt('\\name{a}\\title{b}', out = new.env())",
            r"tools::Rd2txt('\\name{a}\\title{b}', package = new.env())",
            r"tools::Rd2txt('\\name{a}\\title{b}', out = '/custom_lib/mypkg')",
        ],
    )
}
