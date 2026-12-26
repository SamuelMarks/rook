// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 regular-expression builtin integration tests covering `grep`, `grepl`, `grepv`,
//! `sub`, `gsub`, `regexpr`, `gregexpr`, `regexec`, `gregexec`, `regmatches`, `regmatches<-`,
//! multi-engine `strsplit`, and `Vm::regex_cache`.

use super::{assert_checks, assert_checks_session, expect_all_err_substr, expect_errs};
use rook_error::{RookResult, ensure};

/// Verifies `grep`, `grepl`, `grepv`, and `Vm::regex_cache` across literal, POSIX ERE, and PCRE modes.
///
/// # Returns
/// `Ok(())` when all grep/grepl/grepv and regex-cache hit assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_grep_grepl_grepv_and_cache() -> RookResult<()> {
    let (_, session) = assert_checks_session(
        r#"
        vec <- c(a = "Alpha-1", b = "beta-22", c = "GAMMA-333", d = NA_character_, e = "abba")

        g_idx <- grep("[0-9]{2,}", vec)
        g_val <- grep("[0-9]{2,}", vec, value = TRUE)
        gv_unnamed <- grepv("a", c("ab", "cd"))
        gv_def <- grepv("[0-9]{2,}", vec)
        gv_inv <- grepv("[0-9]", vec, invert = TRUE)
        gv_idx_override <- grepv("[0-9]{2,}", vec, value = FALSE)
        g_ic <- grep("^alpha", vec, ignore.case = TRUE)
        g_fixed <- grep("a-1", vec, fixed = TRUE)
        g_perl_look <- grepv("[a-z]+(?=-22)", vec, perl = TRUE)
        g_backref <- grepv("(a)(b)\\2\\1", vec)
        gl_res <- grepl("^[A-Z]", vec)

        g_na_idx <- grep(NA_character_, c("a", "b"))
        g_na_val <- grepv(NA_character_, c("a", "b"))
        gl_na <- grepl(NA_character_, c("a", "b"))
        g_warn_pf <- suppressWarnings(grep("A", c("a", "A"), perl = TRUE, fixed = TRUE, ignore.case = TRUE))
        g_warn_multi <- suppressWarnings(grep(c("a", "b"), c("a", "b")))

        loop_cnt <- 0L
        for (i in 1:10) {
            if (grepl("^([a-z]+)-([0-9]+)$", "item-42", perl = TRUE)) {
                loop_cnt <- loop_cnt + 1L
            }
        }

        list(
            grep_ok = identical(g_idx, c(2L, 3L)) &&
                identical(g_val, c(b = "beta-22", c = "GAMMA-333")) &&
                identical(gv_unnamed, "ab") && identical(gv_def, g_val) &&
                identical(gv_inv, c(d = NA_character_, e = "abba")) &&
                identical(gv_idx_override, c(2L, 3L)) &&
                identical(g_ic, 1L) && identical(g_fixed, 1L) &&
                identical(g_perl_look, c(b = "beta-22")) &&
                identical(g_backref, c(e = "abba")) &&
                identical(gl_res, c(TRUE, FALSE, TRUE, FALSE, FALSE)) &&
                identical(g_na_idx, c(NA_integer_, NA_integer_)) &&
                identical(g_na_val, c(NA_character_, NA_character_)) &&
                identical(gl_na, c(NA, NA)) &&
                identical(g_warn_pf, 2L) && identical(g_warn_multi, 1L) &&
                loop_cnt == 10L
        )
        "#,
    )?;
    ensure(
        session.vm.regex_cache.hits() >= 9,
        "Vm::regex_cache must serve repeated loop regexes without recompilation",
    )
}

/// Verifies `sub`, `gsub`, and `strsplit` across POSIX ERE, fixed literals, PCRE case modifiers, and `NA`.
///
/// # Returns
/// `Ok(())` when all `sub`, `gsub`, and `strsplit` assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_sub_gsub_and_strsplit() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        s_one <- sub("([0-9])", "[\\1]", "a1b2c3")
        s_all <- gsub("([0-9])", "[\\1]", "a1b2c3")
        s_perl_case <- gsub("([a-z]+)-([A-Z]+)", "\\U\\1\\E_\\L\\2\\E", c("foo-BAR", "baz-QUX", NA_character_), perl = TRUE)
        s_fixed <- gsub("\\1", "$", "a\\1b\\1", fixed = TRUE)
        s_mat <- gsub("x", "Y", matrix(c("x1", "2x"), 1L, 2L, dimnames = list("r1", c("c1", "c2"))))
        s_num_x <- sub("2", "9", 123L)
        s_na_pat <- sub(NA_character_, "r", c("a", "b"))
        s_na_rep <- sub("a", NA_character_, c("ab", "cd", NA_character_))
        s_warn_rep <- suppressWarnings(sub("a", c("X", "Y"), "abc"))

        sp_ere <- strsplit(c(u = "a,b,,c,", v = "", w = NA_character_), ",+")
        sp_fix <- strsplit("a.b.c", ".", fixed = TRUE)
        sp_perl <- strsplit("camelCaseWord", "(?<=[a-z])(?=[A-Z])", perl = TRUE)
        sp_empty_pat <- strsplit("αβ", "")
        sp_chr0_pat <- strsplit("xy", character(0))
        sp_na_pat <- strsplit(c("abc", ""), NA_character_)
        sp_warn_pf <- suppressWarnings(strsplit("a.b", ".", fixed = TRUE, perl = TRUE))

        list(
            sub_ok = identical(s_one, "a[1]b2c3") && identical(s_all, "a[1]b[2]c[3]") &&
                identical(s_perl_case, c("FOO_bar", "BAZ_qux", NA_character_)) &&
                identical(s_fixed, "a$b$") &&
                identical(dim(s_mat), c(1L, 2L)) && identical(colnames(s_mat), c("c1", "c2")) &&
                identical(as.character(s_mat), c("Y1", "2Y")) &&
                identical(s_num_x, "193") &&
                identical(s_na_pat, c(NA_character_, NA_character_)) &&
                identical(s_na_rep, c(NA_character_, "cd", NA_character_)) &&
                identical(s_warn_rep, "Xbc"),
            strsplit_ok = identical(names(sp_ere), c("u", "v", "w")) &&
                identical(sp_ere$u, c("a", "b", "c")) && identical(sp_ere$v, character(0)) &&
                identical(sp_ere$w, NA_character_) && identical(sp_fix[[1L]], c("a", "b", "c")) &&
                identical(sp_perl[[1L]], c("camel", "Case", "Word")) &&
                identical(sp_empty_pat[[1L]], c("α", "β")) &&
                identical(sp_chr0_pat[[1L]], c("x", "y")) &&
                identical(sp_na_pat[[1L]], "abc") && identical(sp_na_pat[[2L]], character(0)) &&
                identical(sp_warn_pf[[1L]], c("a", "b"))
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `grep`, `grepl`, `grepv`, `sub`, `gsub`, `strsplit`, and `Vm::regex_cache`.
///
/// # Returns
/// `Ok(())` when all grep/sub/strsplit assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn grep_grepl_grepv_sub_gsub_and_strsplit_cover_all_engines_and_lru_cache() -> RookResult<()> {
    verify_grep_grepl_grepv_and_cache()?;
    verify_sub_gsub_and_strsplit()
}

/// Verifies `regexpr`, `gregexpr`, `regexec`, `gregexec`, and `regmatches` extraction modes.
///
/// # Returns
/// `Ok(())` when all match-descriptor attributes and `regmatches` extractions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_regexpr_gregexec_and_regmatches_extract() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        u_txt <- c("α=10", "none", NA_character_)
        rx_chars <- regexpr("(?<k>α)=(?<v>[0-9]+)", u_txt, perl = TRUE)
        rx_bytes <- regexpr("=", "α=10", fixed = TRUE, useBytes = TRUE)
        rx_na_pat <- regexpr(NA_character_, c("a", "b"))
        cs <- attr(rx_chars, "capture.start")
        cl <- attr(rx_chars, "capture.length")
        cn <- attr(rx_chars, "capture.names")

        grx <- gregexpr("(?<w>[a-z]+)([0-9])", c("a1 b22", "zzz", NA_character_), perl = TRUE)
        grx_na_pat <- gregexpr(NA_character_, "a1")

        rex <- regexec("(?<k>[a-z]+)(?:-(?<opt>[0-9]+))?", c("foo-42", "bar", "123", NA_character_), perl = TRUE)
        grex <- gregexec("(?<k>[a-z]+)=([0-9]+)", c("x=1 y=22", "none", NA_character_), perl = TRUE)

        rm_rx <- regmatches(u_txt, rx_chars)
        rm_rx_inv <- regmatches(u_txt, rx_chars, invert = TRUE)
        rm_bytes <- regmatches("α=10", rx_bytes)
        rm_grx <- regmatches(c("a1 b22", "zzz", NA_character_), grx)
        rm_grx_inv <- regmatches(c("a1 b22", "zzz", NA_character_), grx, invert = TRUE)
        rm_rex <- regmatches(c("foo-42", "bar", "123", NA_character_), rex)
        rm_grex <- regmatches(c("x=1 y=22", "none", NA_character_), grex)

        list(
            rx_ok = identical(as.integer(rx_chars), c(1L, -1L, NA_integer_)) &&
                identical(as.integer(attr(rx_chars, "match.length")), c(4L, -1L, NA_integer_)) &&
                identical(attr(rx_chars, "index.type"), "chars") &&
                identical(attr(rx_chars, "useBytes"), FALSE) &&
                identical(cn, c("k", "v")) && identical(dim(cs), c(3L, 2L)) &&
                identical(colnames(cs), c("k", "v")) &&
                identical(as.integer(cs[1L, ]), c(1L, 3L)) && identical(as.integer(cl[1L, ]), c(1L, 2L)) &&
                identical(as.integer(cs[2L, ]), c(-1L, -1L)) && all(is.na(cs[3L, ])) &&
                identical(as.integer(rx_bytes), 3L) && identical(attr(rx_bytes, "index.type"), "bytes") &&
                identical(attr(rx_bytes, "useBytes"), TRUE) && all(is.na(rx_na_pat)),
            grx_ok = identical(as.integer(grx[[1L]]), c(1L, 4L)) &&
                identical(as.integer(attr(grx[[1L]], "match.length")), c(2L, 2L)) &&
                identical(dim(attr(grx[[1L]], "capture.start")), c(2L, 2L)) &&
                identical(as.integer(grx[[2L]]), -1L) && is.na(grx[[3L]]) && is.na(grx_na_pat[[1L]]),
            exec_ok = identical(as.integer(rex[[1L]]), c(1L, 1L, 5L)) &&
                identical(names(rex[[1L]]), c("", "k", "opt")) &&
                identical(as.integer(rex[[2L]]), c(1L, 1L, 0L)) &&
                identical(as.integer(rex[[3L]]), -1L) && is.na(rex[[4L]]) &&
                identical(dim(grex[[1L]]), c(3L, 2L)) && identical(rownames(grex[[1L]]), c("", "k", "")) &&
                identical(dim(attr(grex[[1L]], "match.length")), c(3L, 2L)) &&
                identical(as.integer(grex[[2L]]), -1L) && is.na(grex[[3L]]),
            rm_extract_ok = identical(rm_rx, "α=10") &&
                identical(rm_rx_inv[[1L]], c("", "")) && identical(rm_rx_inv[[2L]], "none") &&
                is.na(rm_rx_inv[[3L]]) && identical(rm_bytes, "=") &&
                identical(rm_grx[[1L]], c("a1", "b2")) && identical(rm_grx[[2L]], character(0)) &&
                is.na(rm_grx[[3L]]) && identical(rm_grx_inv[[1L]], c("", " ", "2")) &&
                identical(rm_grx_inv[[2L]], "zzz") && is.na(rm_grx_inv[[3L]]) &&
                identical(as.character(rm_rex[[1L]]), c("foo-42", "foo", "42")) &&
                identical(names(rm_rex[[1L]]), c("", "k", "opt")) &&
                identical(as.character(rm_rex[[2L]]), c("bar", "bar", "")) &&
                identical(dim(rm_grex[[1L]]), c(3L, 2L)) &&
                identical(as.character(rm_grex[[1L]][, 2L]), c("y=22", "y", "22"))
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `regmatches<-` replacement across `regexpr` and `gregexpr` (`invert = FALSE` and `TRUE`, `NA` handling).
///
/// # Returns
/// `Ok(())` when all `regmatches<-` replacement checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_regmatches_replacement_modes() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        rx_na_pat <- regexpr(NA_character_, c("a", "b"))
        grx_na_pat <- gregexpr(NA_character_, "a1")

        x1 <- c(n1 = "a1", n2 = "bb", n3 = "c2", n4 = NA_character_)
        m1 <- regexpr("[0-9]", x1)
        regmatches(x1, m1) <- c('!', '$')

        x1_inv <- c("a1b", "zzz", NA_character_)
        m1_inv <- regexpr("[0-9]", x1_inv)
        regmatches(x1_inv, m1_inv, invert = TRUE) <- list(c("<", ">"), "ALL", "IGNORED")

        x2 <- c("a1-b2", "plain", "c3", NA_character_)
        m2 <- gregexpr("[0-9]", x2)
        regmatches(x2, m2) <- list(c("X", "Y"), character(0), NA_character_, "IGNORED")

        x2_inv <- c("a1b2c", "plain")
        m2_inv <- gregexpr("[0-9]", x2_inv)
        regmatches(x2_inv, m2_inv, invert = TRUE) <- list(c("A", "B", "C"), "WHOLE")

        x_dir1 <- `regmatches<-`(x = "a1", m = regexpr("1", "a1"), value = "9")
        x_dir2 <- `regmatches<-`("a1b", regexpr("1", "a1b"), TRUE, list(c("L", "R")))
        x_dir3 <- `regmatches<-`("a1", regexpr("1", "a1"), invert = FALSE, "8")
        x_na_m_list <- "a1"
        regmatches(x_na_m_list, grx_na_pat) <- list("X")
        x_na_m_atom_inv <- c("a1", "b2")
        regmatches(x_na_m_atom_inv, rx_na_pat, invert = TRUE) <- list("X", "Y")
        x_na_gap_rep <- "a1b"
        regmatches(x_na_gap_rep, gregexpr("1", "a1b"), invert = TRUE) <- list(c("L", NA_character_))
        x_na_last_gap <- "a1b"
        regmatches(x_na_last_gap, gregexpr("1", "a1b"), invert = TRUE) <- list(c(NA_character_, "R"))
        x_empty_assign <- `regmatches<-`(character(0), list(), list())
        x_na_slot_list <- NA_character_
        regmatches(x_na_slot_list, list(structure(1L, match.length = 1L))) <- list("X")
        x_na_ml_inv <- "a1"
        regmatches(x_na_ml_inv, structure(1L, match.length = NA_integer_), invert = TRUE) <- list("X")
        x_na_slot_inv <- NA_character_
        regmatches(x_na_slot_inv, structure(1L, match.length = 1L), invert = TRUE) <- list(c("L", "R"))

        list(
            rm_assign_ok = identical(x1, c(n1 = "a!", n2 = "bb", n3 = "c$", n4 = NA_character_)) &&
                identical(x1_inv, c("<1>", "ALL", NA_character_)) &&
                identical(x2, c("aX-bY", "plain", NA_character_, NA_character_)) &&
                identical(x2_inv, c("A1B2C", "WHOLE")) &&
                identical(x_dir1, "a9") && identical(x_dir2, "L1R") && identical(x_dir3, "a8") &&
                is.na(x_na_m_list) && all(is.na(x_na_m_atom_inv)) &&
                is.na(x_na_gap_rep) && is.na(x_na_last_gap) &&
                length(x_empty_assign) == 0L && is.na(x_na_slot_list) &&
                is.na(x_na_ml_inv) && is.na(x_na_slot_inv)
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `regexpr`, `gregexpr`, `regexec`, `gregexec`, `regmatches`, and `regmatches<-`.
///
/// # Returns
/// `Ok(())` when all match-descriptor and `regmatches` assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn regexpr_gregexpr_regexec_gregexec_and_regmatches_cover_all_attributes_and_modes()
-> RookResult<()> {
    verify_regexpr_gregexec_and_regmatches_extract()?;
    verify_regmatches_replacement_modes()
}

/// Verifies missing-flag, coercion, and malformed-pattern error branches on `grep`/`sub`/`regexpr`/`strsplit`.
///
/// # Returns
/// `Ok(())` when all regex flag/argument error branches produce expected diagnostics.
///
/// # Errors
/// Propagates assertion failures.
fn verify_regex_flag_and_pattern_errors() -> RookResult<()> {
    expect_all_err_substr(
        &[
            "grep('a', 'a', ignore.case = NA)",
            "grep('a', 'a', perl = NA)",
            "grep('a', 'a', value = NA)",
            "grep('a', 'a', fixed = NA)",
            "grep('a', 'a', useBytes = NA)",
            "grep('a', 'a', invert = NA)",
            "grepl('a', 'a', fixed = NA)",
            "grepl('a', 'a', useBytes = NA)",
            "sub('a', 'b', 'a', ignore.case = NA)",
            "sub('a', 'b', 'a', perl = NA)",
            "sub('a', 'b', 'a', fixed = NA)",
            "sub('a', 'b', 'a', useBytes = NA)",
            "regexpr('a', 'a', ignore.case = NA)",
            "regexpr('a', 'a', perl = NA)",
            "regexpr('a', 'a', fixed = NA)",
            "regexpr('a', 'a', useBytes = NA)",
            "regmatches('a', 1L, invert = NA)",
            "`regmatches<-`('a', regexpr('a', 'a'), invert = NA, value = 'b')",
            "strsplit('a,b', ',', fixed = NA)",
            "strsplit('a,b', ',', perl = NA)",
            "strsplit('a,b', ',', useBytes = NA)",
        ],
        "missing value",
    )?;
    expect_errs(&[
        ("grep()", "argument \"pattern\" is missing"),
        ("grep(sum, 'a')", "cannot coerce"),
        ("grep('a')", "argument \"x\" is missing"),
        ("grep(character(0), 'a')", "invalid 'pattern'"),
        ("sub('a')", "argument \"replacement\" is missing"),
        ("sub('a', character(0), 'a')", "invalid 'replacement'"),
        ("sub('a', 'b')", "argument \"x\" is missing"),
        ("regexpr()", "argument \"pattern\" is missing"),
        ("regexpr('a')", "argument \"text\" is missing"),
        ("regexpr('a', sum)", "cannot coerce"),
        (
            "regexpr('[unclosed', 'a')",
            "invalid POSIX-ERE regular expression",
        ),
        ("strsplit()", "argument \"x\" is missing"),
        ("strsplit(123L, ',')", "non-character"),
        ("strsplit('a,b')", "argument \"split\" is missing"),
        ("strsplit('a,b', 123L)", "non-character"),
        (
            "strsplit('a,b', '[unclosed')",
            "invalid POSIX-ERE regular expression",
        ),
        (
            "withCallingHandlers(grep(c('a', 'b'), 'a'), warning = function(w) stop('w_regex_abort'))",
            "w_regex_abort",
        ),
    ])
}

/// Error cases for `regmatches` and `regmatches<-` bounds, length, and overlap validation.
const REGMATCHES_ERR_CASES: &[(&str, &str)] = &[
    ("regmatches()", "argument \"x\" is missing"),
    ("regmatches('a')", "argument \"m\" is missing"),
    ("regmatches(c('a', 'b'), regexpr('a', 'a'))", "same length"),
    ("regmatches(character(0), NULL)", "missing 'match.length'"),
    ("regmatches('a', 1L)", "missing 'match.length'"),
    (
        "regmatches('a', structure(1L, match.length = 1:2))",
        "same length",
    ),
    (
        "regmatches('a', structure(5L, match.length = 1L))",
        "out of bounds",
    ),
    (
        "regmatches('a', structure(5L, match.length = 1L), invert = TRUE)",
        "out of bounds",
    ),
    (
        "regmatches('a', list(structure(5L, match.length = 1L)))",
        "out of bounds",
    ),
    (
        "regmatches('a', structure(0L, match.length = 1L), invert = TRUE)",
        "non-overlapping positive",
    ),
    (
        "regmatches('a', structure(1L, match.length = -2L), invert = TRUE)",
        "negative 'match.length'",
    ),
    (
        "regmatches('abc', list(structure(c(1L, 2L), match.length = c(2L, 2L))), invert = TRUE)",
        "non-overlapping",
    ),
    (
        "regmatches('x=1', gregexec('(x)=(1)', 'x=1'), invert = TRUE)",
        "non-overlapping",
    ),
    ("`regmatches<-`()", "argument \"x\" is missing"),
    ("`regmatches<-`('a')", "argument \"m\" is missing"),
    ("`regmatches<-`('a', 1L)", "argument \"value\" is missing"),
    (
        "`regmatches<-`(c('a', 'b'), regexpr('a', 'a'), 'x')",
        "same length",
    ),
    (
        "`regmatches<-`('a', regexpr('a', 'a'), character(0))",
        "positive length",
    ),
    (
        "`regmatches<-`('a', gregexpr('a', 'a'), list())",
        "positive length",
    ),
    (
        "`regmatches<-`('a1b2', gregexpr('[0-9]', 'a1b2'), list('only_one'))",
        "same length",
    ),
    (
        "`regmatches<-`('a1b', gregexpr('[0-9]', 'a1b'), invert = TRUE, value = list('only_one'))",
        "same length",
    ),
    ("`regmatches<-`('a', 1L, 'b')", "missing 'match.length'"),
    (
        "`regmatches<-`('a', structure(5L, match.length = 1L), 'b')",
        "out of bounds",
    ),
    (
        "`regmatches<-`('a', gregexpr('a', 'a'), astro)",
        "sequence too",
    ),
    (
        "`regmatches<-`('a', list(1L), list('b'))",
        "missing 'match.length'",
    ),
    (
        "`regmatches<-`('a', list(structure(5L, match.length = 1L)), list('b'))",
        "out of bounds",
    ),
    (
        "`regmatches<-`('a', 1L, invert = TRUE, value = list('b'))",
        "missing 'match.length'",
    ),
    (
        "`regmatches<-`('a', structure(5L, match.length = 1L), invert = TRUE, value = list(c('x', 'y')))",
        "out of bounds",
    ),
    (
        "`regmatches<-`('a', regexpr('a', 'a'), invert = TRUE, value = list('only_one'))",
        "same length",
    ),
];

/// Verifies `regmatches` and `regmatches<-` validation, bounds, and overlap error branches.
///
/// # Returns
/// `Ok(())` when all `regmatches` and `regmatches<-` error branches produce expected diagnostics.
///
/// # Errors
/// Propagates assertion failures.
fn verify_regmatches_error_branches() -> RookResult<()> {
    expect_all_err_substr(
        &[
            "regmatches(sum, 1L)",
            "regmatches('a', list(new.env()))",
            "regmatches('a', structure(1L, match.length = sum))",
            "`regmatches<-`(sum, 1L, 'b')",
            "`regmatches<-`('a', regexpr('a', 'a'), sum)",
            "`regmatches<-`('a', gregexpr('a', 'a'), list(sum))",
            "`regmatches<-`('a', regexpr('a', 'a'), invert = TRUE, value = list(sum))",
        ],
        "cannot coerce",
    )?;
    expect_errs(REGMATCHES_ERR_CASES)
}

/// Exhausts all validation, missing-argument, out-of-bounds/overlapping span, and warning-escalation error paths.
///
/// # Returns
/// `Ok(())` when every invalid invocation produces its expected diagnostic.
///
/// # Errors
/// Propagates any unexpected success or mismatched diagnostic.
#[test]
fn exhaust_phase41_regex_builtin_error_and_edge_branches() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        m_mid_byte <- structure(2L, match.length = 1L, useBytes = TRUE)
        inv_lossy <- regmatches("α", m_mid_byte, invert = TRUE)
        list(lossy_ok = length(inv_lossy[[1L]]) == 2L)
        "#,
    )?;
    verify_regex_flag_and_pattern_errors()?;
    verify_regmatches_error_branches()
}
