// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 9.3 `srcref` / `srcfile` / `srcfilecopy` provenance, 64-bit long vectors (`> 2^31 - 1`),
//! `lengths()`, 32-bit `E0906` (`RookError::WasmMemoryLimitExceeded`) guards, and exhaustive
//! Phase 9 edge-branch tests.

use super::{
    altrep_eval_rds::{
        build_phase9_exhaustive_session, verify_phase9_exhaustive_altrep_arith_and_coerce,
        verify_phase9_exhaustive_altrep_subset_and_ffi,
    },
    assert_session_errs,
    bindings_weakref_finalizers::{
        verify_phase9_auto_gc_and_throwing_finalizers,
        verify_phase9_exhaustive_hooks_weakrefs_and_gc,
    },
};
use rook_core::{BytePos, FileId, PointerWidth, RDouble, RInteger, Span};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::{
    RSession,
    hooks_srcref::{
        compute_srcref_lloc, extract_binding_sym_arg, parse_nonneg_u64_len,
        split_source_lines_for_srcfile,
    },
    value::RVal,
};

/// Evaluates `keep.source = TRUE`, `source()`, `parse()`, `srcfile*`, `srcref`, and `getSrc*` checks.
///
/// # Arguments
/// * `s` - Session with `/pkg/demo_src.R` written in VFS.
///
/// # Returns
/// `Ok(())` when all `srcref`/`srcfile` assertions and stdout checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_srcref_keep_source_and_env_attrs_script(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        e_cls <- new.env(parent = emptyenv())
        attr(e_cls, "custom_tag") <- 42L; class(e_cls) <- c("my_env_cls")
        stopifnot(is.object(e_cls), inherits(e_cls, "my_env_cls"), attr(e_cls, "custom_tag") == 42L, !is.null(attributes(e_cls)))

        options(keep.source = TRUE)
        source("/pkg/demo_src.R", keep.source = TRUE)

        fn_sr <- getSrcref(add_utf8)
        stopifnot(
            inherits(fn_sr, "srcref"), length(fn_sr) == 8L,
            getSrcFilename(add_utf8, full.names = FALSE) == "demo_src.R",
            getSrcFilename(add_utf8, full.names = TRUE) == "/pkg/demo_src.R",
            getSrcLocation(add_utf8, "line", first = TRUE) == 1L,
            getSrcLocation(add_utf8, "line", first = FALSE) == 5L,
            getSrcLocation(add_utf8, "byte", first = TRUE) == 13L,
            getSrcLocation(add_utf8, "byte", first = FALSE) == 1L,
            getSrcLocation(add_utf8, "column", first = TRUE) == 13L,
            getSrcLocation(add_utf8, "column", first = FALSE) == 1L,
            getSrcLocation(add_utf8, "parse", first = TRUE) == 1L,
            getSrcLocation(add_utf8, "parse", first = FALSE) == 5L,
            identical(getSrcLocation(body(add_utf8), "line", first = TRUE), c(1L, 3L, 4L)),
            is.null(body(sum)),
            getSrcFilename(body(add_utf8)) == "demo_src.R"
        )

        exprs <- parse(text = "f1 <- function(a) {\n  if (a > 0) a else -a\n}\nwhile (FALSE) { break }\nfor (i in 1:2) { next }\nrepeat { break }\n1 -> r_assign", keep.source = TRUE)
        expr_srs <- getSrcref(exprs)
        stopifnot(is.list(expr_srs), length(expr_srs) == 5L, inherits(expr_srs[[1L]], "srcref"))

        sf_disk <- srcfile("/pkg/demo_src.R")
        sf_copy <- srcfilecopy("inline.R", c("line_one <- 1", "line_two <- 2\nline_three <- 3", NA_character_))
        sr6 <- srcref(sf_copy, c(1L, 1L, 2L, 8L, 1L, 8L))
        sr8 <- srcref(sf_disk, c(3L, 3L, 3L, 13L, 3L, 13L, 3L, 3L))
        stopifnot(
            identical(getSrcLines(sf_copy, 1L, 2L), c("line_one <- 1", "line_two <- 2")),
            length(getSrcLines(sf_copy, 5L, 2L)) == 0L,
            identical(as.character(sr8), "y <- x + 1L"),
            identical(as.character(sr6), c("line_one <- 1", "line_two")),
            is.null(getSrcref(42L)), length(getSrcFilename(42L)) == 0L, is.null(getSrcLocation(42L))
        )
        print(sr8); print(sf_disk)
        "#,
    )?;
    let out = s.take_stdout();
    ensure(
        out.contains("y <- x + 1L") && out.contains("/pkg/demo_src.R"),
        "print.srcref and print.srcfile emit expected source lines and filename",
    )
}

/// Exercises Phase 9.3 `srcref` / `srcfile` / `srcfilecopy` provenance, UTF-8 byte-vs-column
/// coordinates, `parse`, `source`, `getSrcref`, `getSrcLines`, and classed environment attributes.
///
/// # Returns
/// `Ok(())` when all Phase 9.3 `srcref` and environment attribute assertions pass.
///
/// # Errors
/// Propagates VFS, evaluation, or assertion failures.
#[test]
fn phase9_3_srcref_srcfile_keep_source_and_env_attributes() -> RookResult<()> {
    let utf8_src = "α <- 1\n  β <- 20";
    let line2_span = Span::try_new(FileId::MIN, BytePos::new(10), BytePos::new(18))?;
    let [l1, b1, l2, b2, c1, c2, _, _] = compute_srcref_lloc(utf8_src, line2_span);
    ensure(
        l1.to_finite_i32() == Some(2)
            && b1.to_finite_i32() == Some(3)
            && l2.to_finite_i32() == Some(2)
            && b2.to_finite_i32() == Some(10)
            && c1.to_finite_i32() == Some(3)
            && c2.to_finite_i32() == Some(9),
        "compute_srcref_lloc distinguishes UTF-8 byte offsets from character columns",
    )?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    let _ = s.vm.io_host.vfs.create_dir("/pkg", true, 0o755);
    s.vm.io_host.vfs.write_file(
        "/pkg/demo_src.R",
        "add_utf8 <- function(x) {\n  # αβγ comment\n  y <- x + 1L\n  y\n}\n".as_bytes(),
        false,
    )?;

    verify_srcref_keep_source_and_env_attrs_script(&mut s)?;
    assert_session_errs(
        &mut s,
        &[
            "srcfile()",
            "srcfile(NA_character_)",
            "srcfilecopy()",
            "srcfilecopy('a.R')",
            "srcref(new.env(), 1:8)",
            "srcref(sf_copy, 1:4)",
            "srcref(sf_copy, c(1L, NA_integer_, 1L, 1L, 1L, 1L))",
            "getSrcLines(42L, 1L, 1L)",
            "getSrcLines(sf_copy, NA_integer_, 1L)",
            "getSrcLines(sf_copy, 1L, NA_integer_)",
            "getSrcLocation(fn_sr, 'bogus')",
        ],
    )
}

/// Exercises Phase 9.3 64-bit long vectors (`> 2^31 - 1`), `lengths(x, use.names)`,
/// `double`-typed `[` / `[[` indexing on `Bits64`, and `E0906` rejection on `Bits32`.
///
/// # Returns
/// `Ok(())` when all 64-bit long-vector and 32-bit `E0906` assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase9_3_long_vectors_64bit_indexing_lengths_and_32bit_e0906_guard() -> RookResult<()> {
    let mut s = RSession::with_in_memory_io(Vec::new());
    s.set_pointer_width(PointerWidth::Bits64);

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        lv_colon <- 1:3000000000
        lv_seq <- seq_len(3000000000)
        lv_along <- seq_along(lv_colon)
        lv_dbl <- double(3000000000)
        lv_int <- integer(3000000000)
        lv_lgl <- logical(3000000000)
        lv_chr <- character(3000000000)
        lv_rep <- rep(42.0, 3000000000)

        stopifnot(
            typeof(length(lv_colon)) == "double",
            length(lv_colon) == 3000000000, length(lv_seq) == 3000000000,
            length(lv_along) == 3000000000, length(lv_dbl) == 3000000000,
            length(lv_int) == 3000000000, length(lv_lgl) == 3000000000,
            length(lv_chr) == 3000000000, length(lv_rep) == 3000000000
        )

        sub_vec <- lv_colon[c(1, 2500000000, 3000000000, 3000000005)]
        stopifnot(
            identical(sub_vec[1:3], c(1, 2500000000, 3000000000)),
            is.na(sub_vec[4L]),
            lv_colon[[2500000000]] == 2500000000,
            lv_rep[2999999999] == 42.0, lv_rep[[3000000000]] == 42.0,
            lv_chr[[2500000000]] == "", sum(lv_dbl) == 0.0
        )

        pair2 <- 10:11
        short_lst <- list(a = 1:3, b = c("x", "y"))
        long_lst <- list(short = 1:4, huge = lv_colon)
        stopifnot(
            pair2[[-1]] == 11L, pair2[[-2]] == 10L,
            identical(lengths(NULL), integer(0L)),
            typeof(lengths(short_lst)) == "integer",
            identical(lengths(short_lst), c(a = 3L, b = 2L)),
            identical(lengths(short_lst, use.names = FALSE), c(3L, 2L)),
            typeof(lengths(long_lst)) == "double",
            identical(lengths(long_lst, use.names = FALSE), c(4.0, 3000000000.0)),
            identical(lengths(c(10, 20, 30)), c(1L, 1L, 1L)),
            length(lengths(lv_colon)) == 3000000000
        )
        "#,
    )?;
    ensure(
        s.eval_source(FileId::MIN, "lengths(new.env())").is_err()
            && s.vm
                .check_long_vector_allowed(10_000_000_000_000_000, 8)
                .is_err(),
        "lengths(env) and > 2^53 - 1 element counts rejected",
    )?;

    s.set_pointer_width(PointerWidth::Bits32);
    for wasm32_long_expr in [
        "1:3000000000",
        "seq_len(3000000000)",
        "double(3000000000)",
        "rep(1.0, 3000000000)",
    ] {
        ensure(
            matches!(
                s.eval_source(FileId::MIN, wasm32_long_expr),
                Err(RookError::WasmMemoryLimitExceeded { .. })
            ),
            "32-bit PointerWidth::Bits32 raises E0906 WasmMemoryLimitExceeded cleanly",
        )?;
    }
    Ok(())
}

/// Runs `srcref` / `parse` / `source` / VFS fallback and UTF-8 mid-byte clamping edge checks.
///
/// # Arguments
/// * `s` - Active Phase 9 exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when all `srcref` and VFS fallback checks pass.
///
/// # Errors
/// Propagates VFS or evaluation failures.
fn verify_exhaustive_srcref_and_vfs_fallback_edges(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        p_sub <- parse(text = "(a_par <- 1L)\nm_tmp <- matrix(1:4, 2L, 2L)\nm_tmp[1L, ]\nfn_3 <- function(x = 1L) x", n = 4L, keep.source = TRUE)
        p_trunc <- parse(text = "1L\n2L\n3L", n = 2L, keep.source = TRUE, srcfile = srcfilecopy("ov.R", "1L\n2L\n3L"))
        p_nonenv_sf <- parse(text = "1L", keep.source = TRUE, srcfile = 42L)
        con_src <- textConnection("src_con_v <- 55L")
        source(con_src, keep.source = TRUE); close(con_src)
        stopifnot(
            grepl("function", do.call(deparse, list(p_sub[[4L]]))),
            length(p_trunc) == 2L, length(p_nonenv_sf) == 1L, src_con_v == 55L
        )

        fn_body_only_sr <- eval(parse(text = "function(z) {\n  z + 1L\n}", keep.source = TRUE)[[1L]])
        attr(fn_body_only_sr, "srcref") <- NULL
        fn_call_body_sr <- eval(parse(text = "function(z) z + 1L", keep.source = TRUE)[[1L]])
        attr(fn_call_body_sr, "srcref") <- NULL
        stopifnot(
            !is.null(getSrcref(fn_body_only_sr)), !is.null(getSrcref(fn_call_body_sr)),
            is.null(getSrcref(parse(text = "1L", keep.source = FALSE))),
            is.null(getSrcref(list(1L)))
        )

        sf_na <- srcfilecopy("na.R", c("ok", NA_character_), NULL, FALSE)
        stopifnot(length(getSrcLines(sf_na, -1L, 0L)) == 0L)
        sr_na <- srcref(sf_na, c(1L, 1L, 2L, 2L, 1L, 2L))
        print(sr_na); print.srcfile(42L)

        sf_utf <- srcfilecopy("utf.R", "αβγ")
        sr_mid <- srcref(sf_utf, c(1L, 2L, 1L, 3L, 1L, 2L))
        sr_no_sf <- structure(1:8, class = "srcref")
        sr_bad_ord <- structure(c(5L, 1L, 2L, 1L, 1L, 1L, 5L, 2L), srcfile = sf_utf, class = "srcref")
        sr_zero_ln <- structure(c(0L, 1L, 1L, 1L, 1L, 1L, 0L, 1L), srcfile = sf_utf, class = "srcref")
        stopifnot(
            length(as.character(sr_mid)) == 1L, length(as.character.srcref(new.env())) == 0L,
            length(as.character(sr_no_sf)) == 0L, length(getSrcFilename(sr_no_sf)) == 0L,
            length(as.character(sr_bad_ord)) == 0L, length(as.character(sr_zero_ln)) == 0L
        )
        "#,
    )?;
    s.vm.io_host
        .vfs
        .write_file("/vfs_fallback.R", b"v1 <- 1\nv2 <- 2\n", false)?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        sf_vfs_ok <- srcfilecopy("/vfs_fallback.R", character(0L), NULL, TRUE)
        sf_vfs_miss <- srcfilecopy("/no_such_vfs.R", character(0L), NULL, TRUE)
        stopifnot(
            identical(getSrcLines(sf_vfs_ok, 1L, 2L), c("v1 <- 1", "v2 <- 2")),
            length(getSrcLines(sf_vfs_miss, 1L, 1L)) == 0L
        )
        "#,
    )?;
    Ok(())
}

/// Runs the first half (`AltRep`, coercion, subsetting, and serialization) of Phase 9 error edges.
///
/// # Arguments
/// * `s` - Active Phase 9 exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when every invalid `AltRep`/subset/serialize expression errors cleanly.
///
/// # Errors
/// Propagates VFS or assertion failures.
fn verify_exhaustive_altrep_and_subset_error_matrix(s: &mut RSession) -> RookResult<()> {
    s.vm.io_host.vfs.write_file("/bad_src.R", b"1 +", false)?;
    assert_session_errs(
        s,
        &[
            "1 +",
            "1L + cr_chr",
            "1L + alt_list",
            "sum(alt_extract_err)",
            "rle(alt_fail_dbl)",
            "table(alt_fail_dbl)",
            "as.table(alt_fail_dbl)",
            "e_sub[[1L]]",
            "e_sub[[c('a', 'b')]]",
            "e_sub[['']]",
            "env_ffi[['act_boom']]",
            "e_sub[[1L]] <- 1L",
            "e_sub[[c('a', 'b')]] <- 1L",
            "e_sub[['']] <- 1L",
            "e_sub[[stop('k_err')]] <- 1L",
            "e_sub$act_set_err <- 5L",
            "(function() { makeActiveBinding('ab_throw', function() stop('lk_err'), environment()); ab_throw() })()",
            "is.na(alt_fail_dbl)",
            "is.finite(alt_fail_dbl)",
            "as.raw(alt_fail_dbl)",
            "as.logical(alt_fail_dbl)",
            "as.integer(alt_fail_dbl)",
            "as.double(alt_fail_dbl)",
            "as.character(alt_fail_dbl)",
            "as.list(alt_fail_dbl)",
            "integer(-1.0)",
            "raw(5000000.0)",
            "seq_len(-1.0)",
            "rep(1L, times = c(1L, 2L))",
            "`class<-`(emptyenv(), 'x')",
            "`attr<-`(emptyenv(), 'k', 1L)",
            ".C(ep_p, legacy_ep)",
            "base3[.rook_constant_rep(1.0, 5000000)]",
            "base3[alt_fail_dbl]",
            "cr_int[new.env()]",
            "{ mf <- alt_fail_dbl; dim(mf) <- c(1L, 3L); mf[1L, 1L] }",
            "{ mf2 <- alt_fail_dbl; dim(mf2) <- c(1L, 3L); mf2[cbind(1L, 1L)] }",
            "{ af <- alt_fail_dbl; dim(af) <- c(1L, 1L, 3L); af[1L, 1L, 1L] }",
            "alt_fail_dbl[-1L]",
            "alt_int_get_err[1L]",
            "alt_extract_err[1L]",
            "alt_lgl_get_err[1L]",
            "alt_chr_get_err[1L]",
            "alt_int_get_err[[1L]]",
            "alt_extract_err[[1L]]",
            "alt_chr_get_err[[1L]]",
            "alt_lgl_get_err[[1L]]",
            "alt_fail_raw[[1L]]",
            "c(10L, 20L)[[-5L]]",
            "c(10L, 20L, 30L)[[-1L]]",
        ],
    )
}

/// Runs the second half (`serialize`, locks, `gc`, `srcref`, `parse`, and `Bits32` `E0906`) of error edges.
///
/// # Arguments
/// * `s` - Active Phase 9 exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when every remaining error and 32-bit `E0906` check passes.
///
/// # Errors
/// Propagates assertion failures.
fn verify_exhaustive_hooks_srcref_and_bits32_error_matrix(s: &mut RSession) -> RookResult<()> {
    assert_session_errs(
        s,
        &[
            "serialize(alt_ser_err, NULL)",
            "serialize(alt_fail_dbl, NULL)",
            "{ eb <- new.env(); attr(eb, 'bad') <- alt_fail_dbl; serialize(eb, NULL) }",
            "{ eb2 <- new.env(); makeActiveBinding('b', function() stop('s_err'), eb2); serialize(eb2, NULL) }",
            "{ eb3 <- new.env(); makeActiveBinding('b', function() alt_fail_dbl, eb3); serialize(eb3, NULL) }",
            "unserialize(rds_env_hook_attr)",
            "unserialize(corrupt_altrep_rds)",
            "makeActiveBinding(123L, function() 1L)",
            "makeActiveBinding('x', function() 1L, 123L)",
            "makeActiveBinding('pi', function() 1L, asNamespace('stats'))",
            "makeActiveBinding('x', function() 1L, bad_env)",
            "{ e_la <- new.env(); makeActiveBinding('a', function() 1L, e_la); lockBinding('a', e_la); makeActiveBinding('a', function() 2L, e_la) }",
            "bindingIsActive(123L, e_sub)",
            "bindingIsActive('x', 123L)",
            "bindingIsActive('x', bad_env)",
            "lockEnvironment(123L)",
            "lockEnvironment(e_sub, bindings = 'bad')",
            "lockEnvironment(bad_env)",
            "environmentIsLocked(123L)",
            "environmentIsLocked(bad_env)",
            "lockBinding(123L, e_sub)",
            "lockBinding('x', 123L)",
            "lockBinding('x', bad_env)",
            "unlockBinding('rnorm', asNamespace('stats'))",
            "bindingIsLocked(123L, e_sub)",
            "bindingIsLocked('x', 123L)",
            "bindingIsLocked('x', bad_env)",
            "reg.finalizer(e_sub, function(e) NULL, onexit = 'bad')",
            "reg.finalizer(bad_env, function(e) NULL)",
            "gc(verbose = 'bad')",
            "gc(FALSE, 'bad')",
            "gc(FALSE, FALSE, 'bad')",
            ".rook_make_weakref(e_sub, NULL, NULL, 'bad')",
            ".rook_weakref_key(bad_wr)",
            ".rook_constant_rep(1.0, -1L)",
            "srcfile(new.env())",
            "srcfilecopy(new.env(), 'a')",
            "srcfilecopy(NA_character_, 'a')",
            "srcfilecopy('f.R', new.env())",
            "srcfilecopy('f.R', 'a', NULL, 'bad')",
            "srcref(42L, 1:6)",
            "srcref(sf_na, new.env())",
            "getSrcFilename(fn_body_only_sr, full.names = 'bad')",
            "getSrcLocation(fn_body_only_sr, 'line', first = 'bad')",
            "{ bad_sr_obj <- 1L; attr(bad_sr_obj, 'srcref') <- new.env(); getSrcLocation(bad_sr_obj) }",
            "lengths(list(1L), use.names = 'bad')",
            "source('/pkg/no_file.R', keep.source = 'bad')",
            "source(NA_character_)",
            "source('/bad_src.R', keep.source = TRUE)",
            "parse(text = '1', keep.source = 'bad')",
            "parse(text = '1 +', keep.source = TRUE)",
        ],
    )?;

    s.set_pointer_width(PointerWidth::Bits32);
    for bits32_expr in [
        "(-2000000000L):(2000000000L)",
        "(-2000000000.0):(2000000000.0)",
        "(3000000000.0):(6000000000.0)",
        "as.character(1L:500000000L)",
        ".rook_constant_rep(1.0, 3000000000)",
        ".rook_deferred_coerce(1L:500000000L, 'double')",
    ] {
        ensure(
            matches!(
                s.eval_source(FileId::MIN, bits32_expr),
                Err(RookError::WasmMemoryLimitExceeded { .. })
            ),
            &format!("expected E0906 WasmMemoryLimitExceeded on Bits32 for: {bits32_expr}"),
        )?;
    }
    Ok(())
}

/// Exhaustively exercises all remaining Phase 9 branches and edge paths across `rook-eval`.
///
/// # Returns
/// `Ok(())` when every Phase 9 edge branch and 32-bit `E0906` check passes.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase9_exhaustive_branch_and_edge_coverage() -> RookResult<()> {
    ensure(
        extract_binding_sym_arg(Some(&RVal::chr_vec(vec![
            Some("a".to_owned()),
            Some("b".to_owned()),
        ])))
        .is_err()
            && parse_nonneg_u64_len(&RVal::list_with_names(vec![RVal::Null], None)).is_err()
            && parse_nonneg_u64_len(&RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE])).is_err()
            && parse_nonneg_u64_len(&RVal::scalar_dbl(RDouble::from_f64(f64::INFINITY))).is_err()
            && parse_nonneg_u64_len(&RVal::scalar_dbl(RDouble::from_f64(1e20))).is_err()
            && split_source_lines_for_srcfile("").is_empty(),
        "hooks_srcref direct helper error and empty-source branches",
    )?;
    let empty_sp = Span::point(FileId::MIN, BytePos::ZERO);
    let [el1, eb1, _, eb2, _, _, _, _] = compute_srcref_lloc("abc", empty_sp);
    let mid_utf8_sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(2))?;
    let [ul1, _, _, _, _, uc2, _, _] = compute_srcref_lloc("€x", mid_utf8_sp);
    ensure(
        el1 == RInteger::ONE
            && eb1 == RInteger::ONE
            && eb2 == RInteger::ONE
            && ul1 == RInteger::ONE
            && uc2 == RInteger::ONE,
        "compute_srcref_lloc empty span and multi-byte interior boundary clamp",
    )?;

    let mut s = build_phase9_exhaustive_session()?;
    verify_phase9_exhaustive_altrep_arith_and_coerce(&mut s)?;
    verify_phase9_exhaustive_altrep_subset_and_ffi(&mut s)?;
    verify_phase9_exhaustive_hooks_weakrefs_and_gc(&mut s)?;
    verify_exhaustive_srcref_and_vfs_fallback_edges(&mut s)?;
    verify_phase9_auto_gc_and_throwing_finalizers(&mut s)?;
    verify_exhaustive_altrep_and_subset_error_matrix(&mut s)?;
    verify_exhaustive_hooks_srcref_and_bits32_error_matrix(&mut s)
}
