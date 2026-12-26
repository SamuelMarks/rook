// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 10.2–10.3 tests for `ReferenceClasses`, `R6` OOP, all 29 internal generics, and `?` region coverage.

use super::{
    assert_r_errors, assert_session_errors, assert_session_substr_errors, eval_session_true,
};
use rook_core::{FileId, RLogical};
use rook_error::{RookResult, ensure};
use rook_eval::{
    RSession,
    value::{RVal, S4Box},
    vm::Vm,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Verifies `setRefClass` typed/active fields, `$lock`, `$accessors`, `$methods`, `callSuper`, and `$copy`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// Captured stdout emitted by `print(cn2)` and `cn2$show()`.
///
/// # Errors
/// Propagates assertion failures.
fn verify_refclass_hierarchy_and_mutations(sess: &mut RSession) -> RookResult<String> {
    eval_session_true(
        sess,
        r#"
        ChildNode <- setRefClass("ChildNode", fields = c("tag"), methods = list(set_tag = function(t) { tag <<- t }))
        Account <- setRefClass("Account",
            fields = list(
                id = "integer", balance = "numeric", child = "ANY",
                cents = function(v) if (missing(v)) balance * 100.0 else balance <<- v / 100.0
            ),
            methods = list(
                initialize = function(id = 1L, balance = 0.0, ...) callSuper(id = id, balance = balance, ...),
                deposit = function(amount) { balance <<- balance + amount; invisible(.self) },
                summary_str = function() paste0("Acct#", id, ":", balance)
            )
        )
        Account$lock("id"); Account$accessors("balance")

        SavingsAccount <- setRefClass("SavingsAccount",
            fields = c(rate = "numeric"), contains = "Account",
            methods = list(
                initialize = function(rate = 0.05, ...) callSuper(rate = rate, ...),
                summary_str = function() paste0(callSuper(), "@", rate)
            )
        )
        BonusSavings <- setRefClass("BonusSavings", contains = "SavingsAccount",
            methods = list(summary_str = function() paste0("BONUS[", callSuper(), "]")))

        f_info <- Account$fields(); l_info <- Account$lock(); m_before <- Account$methods()
        h1 <- Account$help(); h2 <- Account$help("deposit")

        cn <- ChildNode$new(tag = "orig")
        acc <- BonusSavings$new(id = 42L, balance = 100.0, rate = 0.1, child = cn)
        Account$methods(withdraw = function(amount) { balance <<- balance - amount })
        BonusSavings$methods(list(apply_rate = function() { balance <<- balance * (1.0 + rate) }))

        mutate_acct <- function(a) { a$deposit(50.0); a$balance <- a$balance + 25.0 }
        mutate_acct(acc); acc$withdraw(25.0); acc$apply_rate()
        c_read <- acc$cents; acc$cents <- 20000.0
        b_via_get <- acc$getBalance(); acc$setBalance(300.0)
        f_read <- acc$field("balance"); acc$field("balance", 400.0); acc$initFields(rate = 0.25)

        deep_cp <- acc$copy(shallow = FALSE); shallow_cp <- acc$copy(shallow = TRUE)
        cn$set_tag("mutated_child"); deep_cp$balance <- 999.0

        cn2 <- new("ChildNode", tag = "via_new")
        gen_back <- acc$getRefClass(); cls_rep <- acc$getClass()
        print(cn2); cn2$show(); invisible(gc())

        isS4(acc) && is(acc, "Account") && is(acc, "envRefClass") &&
            f_info[["id"]] == "integer" && f_info[["cents"]] == "activeBindingFunction" &&
            identical(l_info, "id") && ("deposit" %in% m_before) &&
            grepl("Account", h1) && grepl("deposit", h2) &&
            abs(c_read - 16500.0) < 1e-9 && abs(b_via_get - 200.0) < 1e-9 &&
            abs(f_read - 300.0) < 1e-9 && abs(acc$balance - 400.0) < 1e-9 &&
            acc$summary_str() == "BONUS[Acct#42:400@0.25]" &&
            deep_cp$child$tag == "orig" && shallow_cp$child$tag == "mutated_child" &&
            cn2$tag == "via_new" && gen_back$className == "BonusSavings" && isS4(cls_rep)
        "#,
    )
}

/// Verifies `R6`-style lexical environment OOP and custom S3 `$` / `$<-` on classed environments.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// Captured stdout emitted by `print.R6Counter`.
///
/// # Errors
/// Propagates assertion failures.
fn verify_r6_lexical_oop_and_classed_env(sess: &mut RSession) -> RookResult<String> {
    eval_session_true(
        sess,
        r#"
        make_r6_counter <- function(start = 0L) {
            private <- new.env(parent = emptyenv())
            private$count <- start
            self <- new.env(parent = emptyenv())
            self$inc <- function(by = 1L) { private$count <- private$count + by; invisible(self) }
            makeActiveBinding("value", function(v) if (missing(v)) private$count else stop("value is read-only"), self)
            class(self) <- c("R6Counter", "R6")
            lockEnvironment(self, bindings = FALSE)
            self
        }
        print.R6Counter <- function(x, ...) { cat("R6Counter(", x$value, ")\n", sep = ""); invisible(x) }
        r6 <- make_r6_counter(10L); r6$inc(5L); print(r6)

        ce <- new.env(parent = emptyenv()); ce$raw_store <- 7L; class(ce) <- "ProxyEnv"
        `$.ProxyEnv` <- function(x, name) get("raw_store", envir = x) * 10L
        `$<-.ProxyEnv` <- function(x, name, value) { assign("raw_store", value + 1L, envir = x); x }
        ce$anything <- 4L
        r6$value == 15L && ce$anything == 50L
        "#,
    )
}

/// Verifies Phase `10.2` `ReferenceClasses` (`setRefClass`) and `R6`-style lexical environment OOP.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_2_reference_classes_and_r6_lexical_oop() -> RookResult<()> {
    let mut sess = RSession::default();
    let out1 = verify_refclass_hierarchy_and_mutations(&mut sess)?;
    let out2 = verify_r6_lexical_oop_and_classed_env(&mut sess)?;
    ensure(
        out1.contains("Reference class object of class \"ChildNode\"")
            && out2.contains("R6Counter(15)"),
        "RefClass show() and R6 print.R6Counter emitted expected output",
    )?;

    assert_r_errors(&[
        ("callSuper()", "ReferenceClass method"),
        (
            "RC1 <- setRefClass('RC1', fields = c(id = 'integer')); RC1$lock('id'); o <- RC1$new(id = 1L); o$id <- 2L",
            "locked",
        ),
        (
            "RC2 <- setRefClass('RC2', fields = c(x = 'numeric')); o <- RC2$new(x = 1.0); o$x <- 'bad'",
            "expected 'numeric'",
        ),
        (
            "RC3 <- setRefClass('RC3', fields = c('x')); o <- RC3$new(x = 1L); o$no_such",
            "not a valid field or method",
        ),
        (
            "RC4 <- setRefClass('RC4', fields = c('x')); o <- RC4$new(x = 1L); o$no_such <- 2L",
            "not a field",
        ),
        (
            "RC5 <- setRefClass('RC5', fields = c('x'), methods = list(f = function() callSuper())); RC5$new()$f()",
            "no superclass method",
        ),
        (
            "RC6 <- setRefClass('RC6', fields = c('x')); RC6$lock('nope')",
            "not a field",
        ),
        (
            "RC7 <- setRefClass('RC7', fields = c('x')); RC7$accessors('nope')",
            "not a field",
        ),
        (
            "RC8 <- setRefClass('RC8', fields = c('x')); RC8$new(123L)",
            "unnamed arguments",
        ),
        (
            "setRefClass('BadFields', fields = list(123L))",
            "must be named",
        ),
        (
            "setRefClass('BadMeth1', methods = 123L)",
            "must be a named list",
        ),
        (
            "setRefClass('BadMeth2', methods = list(function() 1L))",
            "must be named",
        ),
        (
            "setRefClass('BadMeth3', methods = list(m = 123L))",
            "must be a function",
        ),
        (
            "RC9 <- setRefClass('RC9', fields = c('x')); RC9$methods(function() 1L)",
            "must be named",
        ),
        (
            "RC10 <- setRefClass('RC10', fields = c('x')); RC10$methods(m = 123L)",
            "must be a function",
        ),
    ])
}

/// Verifies `length<-`, `is.na<-`, and `xtfrm` / `xtfrm.default` built-in semantics on vectors and `CompactSeq`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all built-in resize, `is.na<-`, and `xtfrm` checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_builtin_length_isna_and_xtfrm(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        v_int <- 1:4; names(v_int) <- c("a", "b", "c", "d"); v_shared <- v_int
        length(v_int) <- 6L; length(v_shared) <- 2L
        v_raw <- as.raw(c(1L, 2L)); length(v_raw) <- 4L
        v_lgl <- c(TRUE, FALSE); length(v_lgl) <- 3L
        v_dbl <- matrix(c(1.0, 2.0, 3.0, 4.0), 2L, 2L); length(v_dbl) <- 5L
        v_cplx <- c(1+2i); length(v_cplx) <- 2L
        v_chr <- c("x"); length(v_chr) <- 3L
        v_lst <- list(a = 10L, b = 20L); v_lst_shared <- v_lst
        length(v_lst) <- 4L; length(v_lst_shared) <- 1L
        v_null <- NULL; length(v_null) <- 0L

        na_seq <- 1:5; is.na(na_seq) <- c(2L, 4L)
        na_dbl <- c(a = 1.5, b = 2.5, c = 3.5); na_dbl_copy <- na_dbl; is.na(na_dbl) <- "b"
        na_lgl <- c(TRUE, FALSE, TRUE, TRUE); is.na(na_lgl) <- c(FALSE, TRUE)
        na_chr <- c("p", "q"); is.na(na_chr) <- 1L
        na_cplx <- c(1+1i, 2+2i); is.na(na_cplx) <- 2L
        na_lst <- list(x = 1L, y = 2L); na_lst_copy <- na_lst; is.na(na_lst) <- "x"
        na_null <- NULL; is.na(na_null) <- 1L

        xt_null <- xtfrm(NULL); xt_int <- xtfrm(c(30L, 10L, 20L)); xt_dbl <- xtfrm(c(2.5, 1.5))
        xt_lgl <- xtfrm(c(TRUE, FALSE, NA))
        xt_chr <- xtfrm(c("pear", "apple", NA, "apple", "fig"))
        xt_raw <- xtfrm(as.raw(c(9L, 3L, 9L)))
        xt_cplx <- xtfrm(c(2+0i, complex(real = NA_real_, imaginary = NA_real_), 1+0i, 2+0i))

        length(v_int) == 6L && is.na(v_int[5L]) && identical(names(v_shared), c("a", "b")) &&
            length(v_raw) == 4L && length(v_lgl) == 3L && is.null(dim(v_dbl)) && length(v_dbl) == 5L &&
            length(v_cplx) == 2L && length(v_chr) == 3L &&
            length(v_lst) == 4L && is.null(v_lst[[3L]]) && length(v_lst_shared) == 1L && is.null(v_null) &&
            is.na(na_seq[2L]) && !is.na(na_seq[3L]) && is.na(na_dbl[["b"]]) && !is.na(na_dbl_copy[["b"]]) &&
            is.na(na_lgl[2L]) && is.na(na_lgl[4L]) && is.na(na_chr[1L]) && is.na(na_cplx[2L]) &&
            is.na(na_lst[["x"]]) && !is.na(na_lst_copy[["x"]]) && is.null(na_null) &&
            length(xt_null) == 0L && identical(xt_int, c(30L, 10L, 20L)) && identical(xt_dbl, c(2.5, 1.5)) &&
            identical(xt_lgl[1:2], c(1L, 0L)) && is.na(xt_lgl[3L]) &&
            identical(xt_chr[c(1L, 2L, 4L, 5L)], c(3L, 1L, 1L, 2L)) && is.na(xt_chr[3L]) &&
            identical(xt_raw, c(2L, 1L, 2L)) && identical(xt_cplx[c(1L, 3L, 4L)], c(2L, 1L, 2L)) && is.na(xt_cplx[2L])
        "#,
    )?;
    Ok(())
}

/// Verifies S3 internal generic dispatch across all 29 `base::` structural primitives and `xtfrm` `sort`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all 29 S3 internal generics dispatch cleanly.
///
/// # Errors
/// Propagates assertion failures.
fn verify_s3_internal_generics_29_primitives(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        w <- structure(list(payload = c(30L, 10L, 20L)), class = "wrap29")
        length.wrap29 <- function(x) 77L
        `length<-.wrap29` <- function(x, value) { x$len_set <- value; x }
        names.wrap29 <- function(x) c("n1", "n2")
        `names<-.wrap29` <- function(x, value) { x$nm_set <- value; x }
        dim.wrap29 <- function(x) c(3L, 1L)
        `dim<-.wrap29` <- function(x, value) { x$dim_set <- value; x }
        dimnames.wrap29 <- function(x) list(c("r1", "r2", "r3"), "c1")
        `dimnames<-.wrap29` <- function(x, value) { x$dn_set <- value; x }
        `levels<-.wrap29` <- function(x, value) { x$lv_set <- value; x }
        c.wrap29 <- function(...) "c_wrap29"
        unlist.wrap29 <- function(x, recursive = TRUE, use.names = TRUE) c(9L, 8L)
        cbind.wrap29 <- function(..., deparse.level = 1) "cbind_wrap29"
        rbind.wrap29 <- function(..., deparse.level = 1) "rbind_wrap29"
        rep.wrap29 <- function(x, ...) "rep_wrap29"
        seq.wrap29 <- function(from, ...) "seq_wrap29"
        unique.wrap29 <- function(x, incomparables = FALSE, ...) "uniq_wrap29"
        duplicated.wrap29 <- function(x, incomparables = FALSE, ...) c(FALSE, TRUE)
        anyDuplicated.wrap29 <- function(x, incomparables = FALSE, ...) 2L
        is.na.wrap29 <- function(x) c(FALSE, TRUE, FALSE)
        `is.na<-.wrap29` <- function(x, value) { x$isna_set <- value; x }
        as.character.wrap29 <- function(x, ...) "chr_wrap29"
        as.double.wrap29 <- function(x, ...) 42.5
        as.integer.wrap29 <- function(x, ...) 42L
        as.logical.wrap29 <- function(x, ...) TRUE
        as.list.wrap29 <- function(x, ...) list(ok = 1L)
        as.matrix.wrap29 <- function(x, ...) matrix(99L, 1L, 1L)
        as.data.frame.wrap29 <- function(x, ...) data.frame(col = 7L)

        length(w) <- 5L; names(w) <- c("u", "v"); dim(w) <- c(5L, 1L)
        dimnames(w) <- list("r", "c"); levels(w) <- c("L1", "L2"); is.na(w) <- 2L

        w_num <- structure(1L, class = "num_only_s3"); as.numeric.num_only_s3 <- function(x, ...) 3.25
        tok <- structure(c("low", "high", "mid"), weights = c(1L, 3L, 2L), class = "prio_tok")
        xtfrm.prio_tok <- function(x) attr(x, "weights")
        `[.prio_tok` <- function(x, i, ...) structure(unclass(x)[i], weights = attr(x, "weights")[i], class = "prio_tok")
        tok_asc <- sort(tok); tok_desc <- sort(tok, decreasing = TRUE)

        cbind.ic_a <- function(...) "a"; cbind.ic_b <- function(...) "b"
        ic_warned <- FALSE
        ic_mat <- withCallingHandlers(
            cbind(structure(1:2, class = "ic_a"), structure(3:4, class = "ic_b")),
            warning = function(w) { ic_warned <<- grepl("Incompatible methods", conditionMessage(w)); invokeRestart("muffleWarning") }
        )

        length(w) == 77L && w$len_set == 5L && identical(names(w), c("n1", "n2")) && identical(w$nm_set, c("u", "v")) &&
            identical(dim(w), c(3L, 1L)) && identical(w$dim_set, c(5L, 1L)) && length(dimnames(w)) == 2L && length(w$dn_set) == 2L &&
            identical(w$lv_set, c("L1", "L2")) && c(w, 1L) == "c_wrap29" && identical(unlist(w), c(9L, 8L)) &&
            cbind(1L, w) == "cbind_wrap29" && rbind(w, 2L) == "rbind_wrap29" && rep(w, 2L) == "rep_wrap29" &&
            seq(w) == "seq_wrap29" && unique(w) == "uniq_wrap29" && identical(duplicated(w), c(FALSE, TRUE)) &&
            anyDuplicated(w) == 2L && identical(is.na(w), c(FALSE, TRUE, FALSE)) && w$isna_set == 2L &&
            as.character(w) == "chr_wrap29" && as.numeric(w) == 42.5 && as.double(w) == 42.5 &&
            as.integer(w) == 42L && as.logical(w) && identical(as.list(w), list(ok = 1L)) &&
            identical(as.matrix(w), matrix(99L, 1L, 1L)) && identical(as.data.frame(w)$col, 7L) &&
            as.numeric(w_num) == 3.25 &&
            identical(unclass(tok_asc), structure(c("low", "mid", "high"), weights = c(1L, 2L, 3L))) &&
            identical(unclass(tok_desc), structure(c("high", "mid", "low"), weights = c(3L, 2L, 1L))) &&
            ic_warned && is.matrix(ic_mat)
        "#,
    )?;
    Ok(())
}

/// Verifies S4 internal generic dispatch and `AltRep` materialization in `length<-` / `is.na<-`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when S4 internal generics and `AltRep` resizing pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_s4_internal_generics_and_altrep(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        setClass("S4SeqBox", slots = c(vals = "numeric", nms = "character"),
                 prototype = list(vals = numeric(0), nms = character(0)))
        setMethod("length", "S4SeqBox", function(x) length(x@vals))
        setReplaceMethod("length", "S4SeqBox", function(x, value) { v <- x@vals; length(v) <- value; x@vals <- v; x })
        setMethod("names", "S4SeqBox", function(x) x@nms)
        setReplaceMethod("names", "S4SeqBox", function(x, value) { x@nms <- value; x })
        setMethod("is.na", "S4SeqBox", function(x) is.na(x@vals))
        setReplaceMethod("is.na", "S4SeqBox", function(x, value) { v <- x@vals; is.na(v) <- value; x@vals <- v; x })
        setMethod("xtfrm", "S4SeqBox", function(x) x@vals)
        setMethod("[", "S4SeqBox", function(x, i, j, ..., drop = TRUE) new("S4SeqBox", vals = x@vals[i], nms = x@nms[i]))
        setMethod("as.double", "S4SeqBox", function(x) x@vals)
        setMethod("as.character", "S4SeqBox", function(x) as.character(x@vals))

        sb <- new("S4SeqBox", vals = c(30.0, 10.0, 20.0), nms = c("c", "a", "b"))
        sb_sorted <- sort(sb)
        length(sb) <- 4L; is.na(sb) <- 1L; names(sb) <- c("n1", "n2", "n3", "n4")

        ar_len <- .rook_constant_rep(5L, 3L); ar_na <- .rook_constant_rep(7L, 3L)
        length(ar_len) <- 4L; is.na(ar_na) <- 2L

        identical(sb_sorted@vals, c(10.0, 20.0, 30.0)) && identical(sb_sorted@nms, c("a", "b", "c")) &&
            length(sb) == 4L && identical(is.na(sb), c(TRUE, FALSE, FALSE, TRUE)) &&
            identical(names(sb), c("n1", "n2", "n3", "n4")) &&
            identical(as.numeric(sb_sorted), c(10.0, 20.0, 30.0)) &&
            identical(as.character(sb_sorted), c("10", "20", "30")) &&
            length(ar_len) == 4L && is.na(ar_na[2L])
        "#,
    )?;
    Ok(())
}

/// Verifies Phase `10.3` S3 & S4 internal generic dispatch across all 29 `base::` structural primitives.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_3_s3_and_s4_internal_generics_across_all_base_primitives() -> RookResult<()> {
    let mut sess = RSession::default();
    verify_builtin_length_isna_and_xtfrm(&mut sess)?;
    verify_s3_internal_generics_29_primitives(&mut sess)?;
    verify_s4_internal_generics_and_altrep(&mut sess)?;

    assert_r_errors(&[
        ("x <- 1:3; length(x) <- c(1L, 2L)", "invalid 'value'"),
        ("x <- 1:3; length(x) <- -1L", "cannot be NA/NaN or negative"),
        (
            "x <- 1:3; length(x) <- NA_integer_",
            "cannot be NA/NaN or negative",
        ),
        ("x <- new.env(); length(x) <- 2L", "invalid first argument"),
        ("x <- as.raw(1:3); is.na(x) <- 1L", "raw vectors"),
        ("x <- new.env(); is.na(x) <- 1L", "non-(list or vector)"),
        ("xtfrm(data.frame(a = 1L))", "cannot xtfrm data frames"),
        ("xtfrm(new.env())", "cannot xtfrm"),
    ])?;
    let _ = RLogical::True;
    Ok(())
}

/// Exercises self-referential unions, group-depth tie-breaking, GC coercion roots, and `RefClass` positive regions.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all positive region checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_region_positive_chains_and_refclasses(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        setClassUnion("SelfUnion", "SelfUnion")
        setClass("HasSelfUnion", slots = c(u = "SelfUnion")); hsu <- new("HasSelfUnion")

        setClass("NumBase", contains = "numeric"); setClass("NumMid", contains = "NumBase")
        setMethod("+", c("NumBase", "NumBase"), function(e1, e2) callNextMethod())
        setMethod("+", c("NumMid", "NumMid"), function(e1, e2) callNextMethod())
        nm_sum <- as.numeric(new("NumMid", 3.0) + new("NumMid", 4.0))

        setClass("TieGrp", slots = c(v = "numeric"))
        setMethod("Ops", c("TieGrp", "TieGrp"), function(e1, e2) 222L)
        setMethod("Arith", c("TieGrp", "TieGrp"), function(e1, e2) 111L)
        tg_win <- new("TieGrp", v = 1.0) + new("TieGrp", v = 2.0)
        sm_grp_plus <- selectMethod("+", c("TieGrp", "TieGrp"))

        setClass("PlainS4", slots = c(a = "numeric"))
        setMethod("is.nan", "ANY", function(x) TRUE); setMethod("xtfrm", "ANY", function(x) 1L)
        ps4 <- new("PlainS4", a = 2.0)

        setMethod("[", "NumBase", function(x, i, j, ..., drop = TRUE) callNextMethod())
        nb_all <- as.numeric(new("NumBase", c(10.0, 20.0))[])

        setGeneric("miss_chain", function(x, y) standardGeneric("miss_chain"))
        setMethod("miss_chain", c("numeric", "ANY"), function(x, y) 70L)
        setMethod("miss_chain", c("NumBase", "missing"), function(x, y) callNextMethod())
        mc_out <- miss_chain(new("NumBase", 1.0))

        setMethod("length", "PlainS4", function(x) callNextMethod()); len_ps4 <- length(ps4)

        tmp_l1 <- `length<-`(list(1L, 2L), 4L); tmp_l2 <- `is.na<-`(list(1L, 2L), 1L)
        neg_iv <- c(10L, 20L); is.na(neg_iv) <- -2L
        cbind.b_s3 <- c; cb_builtin_s3 <- cbind(structure(5L, class = "b_s3"))

        init_idx0 <- initialize(a = 9.0, .Object = new("PlainS4", a = 1.0))
        setClass("UnnamedProtoS4", slots = c(a = "numeric"), prototype = list(1.0))
        setClass("NullProtoS4", slots = c(a = "numeric"), prototype = NULL)
        setClass("NaSlotNameS4", slots = structure(c("numeric", NA_character_), names = c("a", NA_character_)))

        setGeneric("redef_g", function(x) standardGeneric("redef_g"))
        setMethod("redef_g", "numeric", function(x) x * 2.0)
        setGeneric("redef_g", function(x) standardGeneric("redef_g"))
        setMethod("redef_g", structure("integer", names = ""), function(x) x * 3L)

        setGeneric("rep_alr<-", function(x, value) standardGeneric("rep_alr<-"))
        setReplaceMethod("rep_alr<-", "PlainS4", function(x, value) { x@a <- value; x })
        ra_obj <- new("PlainS4", a = 1.0); rep_alr(ra_obj) <- 12.0

        sm_no_inh <- selectMethod("redef_g", "numeric", useInherited = FALSE)
        sm_no_sig <- selectMethod("redef_g", optional = TRUE)
        sm_empty_print <- showMethods("no_such_generic_at_all", printTo = TRUE)

        setClass("DollarCg", slots = c(v = "list"))
        setMethod("$", "DollarCg", function(x, name) if (name == "wrap") callGeneric(x@v, "inner") else "other")
        dcg_out <- new("DollarCg", v = list(inner = 42L))$wrap

        setClass("GcFrom", slots = c(v = "numeric")); setClass("GcTo", slots = c(w = "numeric"))
        setAs("GcFrom", "GcTo", function(from) new("GcTo", w = from@v), replace = function(from, value) { from@v <- value@w; from })
        setAs("PlainS4", "GcTo", function(from) new("GcTo", w = from@a))
        invisible(gc())

        EnvSupRef <- setRefClass("EnvSupRef", contains = "envRefClass", methods = list(try_sup = function() callSuper()))
        es_ref <- EnvSupRef$new()
        EmptyNmRef1 <- setRefClass("EmptyNmRef1", fields = structure(c("numeric", NA_character_), names = c("", "b")))
        EmptyNmRef2 <- setRefClass("EmptyNmRef2", fields = structure("numeric", names = ""))
        BlankChrRef <- setRefClass("BlankChrRef", fields = c("a", ""))

        BuiltinShowRef <- setRefClass("BuiltinShowRef", fields = list(s4f = "PlainS4", v = "integer"),
            methods = list(id = identity, show = function() cat("BuiltinShowRef:", v, "\n")))
        bsr <- BuiltinShowRef$new(s4f = new("PlainS4", a = 5.0), v = 10L); bsr$"v" <- 25L; print(bsr); bsr_cp <- bsr$copy()
        StdPrintRef <- setRefClass("StdPrintRef", fields = list(k = "integer")); spr <- StdPrintRef$new(k = 7L); print(spr)

        is.null(hsu@u) && nm_sum == 7.0 && tg_win == 111L && is.function(sm_grp_plus) &&
            identical(nb_all, c(10.0, 20.0)) && mc_out == 70L && len_ps4 == 1L &&
            length(tmp_l1) == 4L && is.na(tmp_l2[[1L]]) && identical(neg_iv, c(10L, 20L)) &&
            identical(cb_builtin_s3, 5L) && init_idx0@a == 9.0 && ra_obj@a == 12.0 &&
            is.function(sm_no_inh) && is.null(sm_no_sig) && length(sm_empty_print) == 0L &&
            dcg_out == 42L && bsr$id(99L) == 99L && bsr$v == 25L && bsr_cp$s4f@a == 5.0 &&
            isS4(EmptyNmRef1$new()) && isS4(EmptyNmRef2$new()) && isS4(BlankChrRef$new())
        "#,
    )?;
    Ok(())
}

/// Seeds error-throwing S4, S3, and `ReferenceClass` fixtures into `sess`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all error fixtures are registered.
///
/// # Errors
/// Propagates evaluation failures.
fn seed_region_error_fixtures(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        setClass("ErrS4", slots = c(a = "numeric"))
        setReplaceMethod("slot", "ErrS4", function(object, name, value) stop("slot_s4_boom"))
        setMethod("show", "ErrS4", function(object) stop("show_s4_boom"))
        setMethod("$", "ErrS4", function(x, name) stop("dollar_s4_boom"))
        setMethod("+", c("ErrS4", "ErrS4"), function(e1, e2) stop("plus_s4_boom"))
        setMethod("-", c("ErrS4", "missing"), function(e1, e2) stop("uminus_s4_boom"))
        setMethod("Math", "ErrS4", function(x) stop("math_s4_boom"))
        setMethod("length", "ErrS4", function(x) stop("len_s4_boom"))
        setMethod("as.double", "ErrS4", function(x) stop("asdbl_s4_boom"))
        setMethod("cbind", "ErrS4", function(...) stop("cbind_s4_boom"))
        es <- new("ErrS4", a = 1.0)

        setOldClass("err_old_s3")
        setMethod("+", c("err_old_s3", "err_old_s3"), function(e1, e2) stop("plus_old_boom"))
        setMethod("-", c("err_old_s3", "missing"), function(e1, e2) stop("uminus_old_boom"))
        setMethod("Math", "err_old_s3", function(x) stop("math_old_boom"))
        setMethod("length", "err_old_s3", function(x) stop("len_old_boom"))
        eo <- structure(1L, class = "err_old_s3")

        cbind.err_cb_s3 <- function(...) stop("cbind_s3_boom")
        cbind.ic1 <- function(...) "1"; cbind.ic2 <- function(...) "2"
        xtfrm.err_xt_s3 <- function(x) stop("xt_s3_boom")
        xtfrm.bad_ord_s3 <- function(x) list(1L, 2L)

        setClass("ThrowValidInner", slots = c(v = "numeric"), validity = function(object) if (object@v < 0) stop("valid_closure_boom") else TRUE)
        setClass("ThrowValidOuter", slots = c(inner = "ThrowValidInner"))
        tvi <- new("ThrowValidInner", v = 1.0); tvi@v <- -1.0
        tvo <- new("ThrowValidOuter", inner = new("ThrowValidInner", v = 1.0)); tvo@inner <- tvi

        setClass("InitThrowS4", slots = c(a = "numeric"))
        setMethod("initialize", "InitThrowS4", function(.Object, ...) stop("init_s4_boom"))
        setGeneric("dots_boom_g", function(x, ...) standardGeneric("dots_boom_g"))
        setMethod("dots_boom_g", "numeric", function(x, ...) x)

        setClass("PosSup", slots = c(v = "numeric"))
        setClass("PosSub", contains = "PosSup", validity = function(object) if (object@v > 0) TRUE else "must be positive")
        setAs("GcFrom", "ErrS4", function(from) new("ErrS4", a = 1.0), replace = function(from, value) stop("replace_as_boom"))

        ErrActRef <- setRefClass("ErrActRef", fields = list(bad = function(v) stop("act_getter_boom")))
        ear <- ErrActRef$new()
        InitReqRef <- setRefClass("InitReqRef", fields = c("req"), methods = list(
            initialize = function(req) { if (missing(req)) stop("need_req_boom"); .self$req <- req }
        ))
        irr <- InitReqRef$new(req = 1L)
        OuterCopyRef <- setRefClass("OuterCopyRef", fields = c("child")); ocr <- OuterCopyRef$new(child = irr)
        SubCallSupInit <- setRefClass("SubCallSupInit", contains = "StdPrintRef", methods = list(initialize = function(...) callSuper(...)))

        DTop2 <- setRefClass("DTop2", fields = c("v"))
        DL2 <- setRefClass("DL2", contains = "DTop2"); DR2 <- setRefClass("DR2", contains = "DTop2")
        DBot2 <- setRefClass("DBot2", contains = c("DL2", "DR2"), methods = list(miss_sup = function() callSuper()))
        db2 <- DBot2$new(v = 1L)
        setClass("FakeXDataS4", slots = c(.xData = "environment")); fxd <- new("FakeXDataS4", .xData = new.env())
        "#,
    )?;
    Ok(())
}

/// Verifies `?` error propagation across operators, internal generics, `validObject`, and `setClass`/`setMethod`.
///
/// # Arguments
/// * `sess` - Fixture-seeded `RSession`.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates mismatched error cases.
fn verify_region_operator_and_definition_errors(sess: &mut RSession) -> RookResult<()> {
    assert_session_substr_errors(
        sess,
        &[
            "eval(call('<-', call('$', quote(bsr), new.env()), 1L))",
            "x <- 1:3; length(x) <- new.env()",
            "x <- 1:3; is.na(x) <- new.env()",
            "is(1L, new.env())",
            "canCoerce(1L, new.env())",
            "setClass('BadRep1', representation = list(a = new.env()))",
            "setClassUnion('BadU1', new.env())",
            "setMethod('redef_g', new.env(), function(x) x)",
            "x <- new('PosSub', v = 2.0); as(x, new.env()) <- 1L",
            "extends('numeric', new.env())",
            "getMethod('redef_g', new.env())",
            "showMethods(new.env())",
            "showMethods(classes = new.env())",
            "removeMethod('redef_g', new.env())",
            "setOldClass(new.env())",
            "setOldClass('bad_s4_old', S4Class = new.env())",
            "setRefClass('BadCont1', contains = new.env())",
            "setRefClass('BadFld1', fields = list(a = new.env()))",
            "setRefClass('BadFld2', fields = new.env())",
            "StdPrintRef$lock(new.env())",
            "StdPrintRef$accessors(new.env())",
        ],
        "cannot coerce",
    )?;
    assert_session_errors(
        sess,
        &[
            ("is.nan(ps4)", ""),
            ("`length<-`(list(1L))", "invalid"),
            ("slot(es, 'a') <- 2.0", "slot_s4_boom"),
            ("show(es)", "show_s4_boom"),
            ("print(es)", "show_s4_boom"),
            ("show(ear)", "act_getter_boom"),
            ("print(ear)", "act_getter_boom"),
            ("ear$show()", "act_getter_boom"),
            ("ear$bad", "act_getter_boom"),
            ("es$a", "dollar_s4_boom"),
            ("(function(o) o$a)(es)", "dollar_s4_boom"),
            ("es + es", "plus_s4_boom"),
            ("eo + eo", "plus_old_boom"),
            ("-es", "uminus_s4_boom"),
            ("-eo", "uminus_old_boom"),
            ("sqrt(es)", "math_s4_boom"),
            ("sqrt(eo)", "math_old_boom"),
            ("length(es)", "len_s4_boom"),
            ("as.numeric(es)", "asdbl_s4_boom"),
            ("length(eo)", "len_old_boom"),
            ("cbind(es, es)", "cbind_s4_boom"),
            ("cbind(structure(1L, class = 'err_cb_s3'))", "cbind_s3_boom"),
            (
                "withCallingHandlers(cbind(structure(1:2, class = 'ic1'), structure(3:4, class = 'ic2')), warning = function(w) stop(conditionMessage(w)))",
                "Incompatible methods",
            ),
            ("eval(call('<-', call('$', quote(bsr)), 1L))", "not a field"),
            ("`$<-`(bsr, 'no_field', 1L)", "not a field"),
            ("sort(structure(1:2, class = 'err_xt_s3'))", "xt_s3_boom"),
            (
                "sort(structure(1:2, class = 'err_xt_s3'), decreasing = NA)",
                "",
            ),
            ("sort(structure(1:2, class = 'bad_ord_s3'))", ""),
            (
                "withCallingHandlers({ x <- 1:3; length(x) <- 'abc' }, warning = function(w) stop(conditionMessage(w)))",
                "NAs introduced",
            ),
            ("x <- 1:3; length(x) <- 1e30", "too large"),
            (
                "withCallingHandlers({ x <- 1:3; is.na(x) <- 1+2i }, warning = function(w) stop(conditionMessage(w)))",
                "imaginary parts",
            ),
        ],
    )
}

/// Verifies `?` error propagation across `validObject`, `setAs`/`as`, introspection, and `ReferenceClass` methods.
///
/// # Arguments
/// * `sess` - Fixture-seeded `RSession`.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates mismatched error cases.
fn verify_region_coercion_and_refclass_errors(sess: &mut RSession) -> RookResult<()> {
    assert_session_substr_errors(
        sess,
        &[
            "validObject(ps4, test = NA)",
            "validObject(ps4, FALSE, complete = NA)",
            "setClass('BadVal1', slots = c(a = 'numeric'), validity = 123L)",
            "setClass('BadSeal1', slots = c(a = 'numeric'), sealed = NA)",
            "setValidity('PlainS4', 123L)",
            "setMethod('redef_g', 'numeric', 123L)",
            "setAs('GcFrom', 'GcTo', 123L)",
            "setAs('GcFrom', 'GcTo', function(from) from, replace = 123L)",
            "as(1L, 'numeric', strict = NA)",
            "getClass('numeric', .Force = NA)",
            "getMethod('redef_g', 'numeric', optional = NA)",
            "selectMethod('redef_g', 'numeric', useInherited = NA)",
            "showMethods(printTo = NA)",
            "irr$copy(NA)",
        ],
        "",
    )?;
    assert_session_errors(
        sess,
        &[
            ("validObject(tvi)", "valid_closure_boom"),
            ("validObject(tvo, complete = TRUE)", "valid_closure_boom"),
            ("new('InitThrowS4')", "init_s4_boom"),
            ("new()", "missing 'Class'"),
            ("dots_boom_g(1.0, stop('dots_arg_boom'))", "dots_arg_boom"),
            ("setClass()", "missing 'Class'"),
            ("setClassUnion()", "missing 'name'"),
            ("setValidity()", "missing 'Class'"),
            (
                "setReplaceMethod('rep_alr', signature = 'PlainS4')",
                "missing 'definition'",
            ),
            ("setAs()", "missing 'from'"),
            ("setAs('GcFrom')", "missing 'to'"),
            ("as(1L)", "missing 'Class'"),
            ("as(new('PosSup', v = -2.0), 'PosSub')", "must be positive"),
            (
                "x <- new('GcFrom', v = 1.0); as(x, 'ErrS4') <- es",
                "replace_as_boom",
            ),
            (
                "x <- new('PosSub', v = 2.0); as(x, 'PosSup') <- new('PlainS4', a = 1.0)",
                "no 'replace' method",
            ),
            (
                "x <- new('PosSub', v = 2.0); as(x, 'PosSup') <- new('PosSup', v = -3.0)",
                "must be positive",
            ),
            ("extends()", "missing 'class1'"),
            ("getClass()", "missing 'Class'"),
            ("getMethod()", "missing 'f'"),
            ("removeClass()", "missing 'Class'"),
            ("setRefClass()", "missing 'Class'"),
            (
                ".rook_refinst_op(ps4, 'show', list())",
                "invalid ReferenceClass",
            ),
            (
                ".rook_refinst_op(fxd, 'show', list())",
                "unknown reference class",
            ),
            (
                ".rook_ref_call_super(123L, 'A', 'm', list())",
                "invalid ReferenceClass",
            ),
            ("InitReqRef$new()", "need_req_boom"),
            ("irr$copy()", "need_req_boom"),
            ("ocr$copy()", "need_req_boom"),
            ("spr$field('no_f', 1L)", "not a field"),
            ("spr$initFields(123L)", "unnamed arguments"),
            ("spr$initFields(k = 'not_int')", "invalid replacement"),
            ("SubCallSupInit$new(123L)", "unnamed arguments"),
            ("es_ref$no_such_m", "not a valid field"),
            ("es_ref$try_sup()", "no superclass method"),
            ("db2$no_such_diamond_m", "not a valid field"),
            ("db2$miss_sup()", "no superclass method"),
        ],
    )
}

/// Covers remaining error-propagation (`?`) regions, GC coercion roots, and diamond/active `ReferenceClass` paths.
///
/// # Returns
/// `Ok(())` when every remaining Phase 10 line, branch, and region executes cleanly.
///
/// # Errors
/// Propagates unexpected evaluation or assertion failures.
#[test]
fn phase10_exhaustive_region_and_error_propagation_coverage() -> RookResult<()> {
    rook_eval::ensure_eval_ports_installed();
    let mut raw_vm = Vm::new(Vec::new());
    ensure(
        raw_vm
            .instantiate_ref_class("NoSuchRef", Vec::new(), Vm::GLOBAL_ENV)
            .is_err()
            && raw_vm.eval_ref_class_dollar(&RVal::Null, "x").is_err()
            && raw_vm
                .assign_ref_class_field(&RVal::Null, "x", RVal::Null)
                .is_err(),
        "direct Vm RefClass helpers reject unregistered / non-S4 receivers",
    )?;
    let _ = S4Box {
        class_name: "Dummy".to_owned(),
        slots: BTreeMap::new(),
    };
    let _ = Rc::new(1_i32);

    let mut sess = RSession::default();
    verify_region_positive_chains_and_refclasses(&mut sess)?;
    seed_region_error_fixtures(&mut sess)?;
    verify_region_operator_and_definition_errors(&mut sess)?;
    verify_region_coercion_and_refclass_errors(&mut sess)
}
