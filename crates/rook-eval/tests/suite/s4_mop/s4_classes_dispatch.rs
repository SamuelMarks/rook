// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 10.1 tests for S4 classes, virtual unions, validity, coercion DAG, dispatch, and group generics.

use super::{
    assert_r_errors, assert_session_errors, assert_session_substr_errors, eval_session_true,
};
use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::{
    RSession,
    s4_mop::{S4GroupKind, default_old_class_prototype, infer_promoted_s4_params},
    value::{RVal, S4Box},
    vm::Vm,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Verifies virtual classes, `setClassUnion`, `representation`, and `.Data` base vector containment.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when virtual class, union, and `.Data` checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_virtual_unions_and_data_slots(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        setClass("Shape", contains = "VIRTUAL")
        setClass("AbstractBare")
        setClass("Circle", slots = c(r = "numeric"), contains = "Shape", prototype = prototype(r = 1.0))
        c_def <- new("Circle"); c_two <- new("Circle", r = 2.5)
        ok_virt <- isVirtualClass("Shape") && isVirtualClass("AbstractBare") &&
            isVirtualClass("VIRTUAL") && isVirtualClass("ANY") && isVirtualClass(getClass("Shape")) &&
            !isVirtualClass("Circle") && !isVirtualClass("numeric") &&
            c_def@r == 1.0 && c_two@r == 2.5 && is(c_two, "Shape")

        setClassUnion("OptionalNumeric", c("numeric", "NULL"))
        setClass("NodeA", slots = c(k = "integer"), prototype = list(k = 7L))
        setClassUnion("NodeOrChar", c("NodeA", "character"))
        setClass("UnionHolder", slots = c(opt = "OptionalNumeric", item = "NodeOrChar", mat = "matrix",
                                           raw_s = "raw", cplx_s = "complex", lst_s = "list", df_s = "data.frame"))
        uh1 <- new("UnionHolder")
        uh2 <- new("UnionHolder", opt = 4.5, item = "hello")
        uh3 <- new("UnionHolder", opt = 9L, item = new("NodeA", k = 11L))
        ok_union <- isVirtualClass("OptionalNumeric") && is.null(uh1@opt) &&
            isS4(uh1@item) && uh1@item@k == 7L && is.matrix(uh1@mat) &&
            length(uh1@raw_s) == 0L && length(uh1@cplx_s) == 0L && is.list(uh1@lst_s) && is.data.frame(uh1@df_s) &&
            uh2@opt == 4.5 && uh2@item == "hello" && uh3@opt == 9L && uh3@item@k == 11L &&
            is(NULL, "OptionalNumeric") && is(3L, "OptionalNumeric") &&
            extends("integer", "OptionalNumeric") && extends("NodeA", "NodeOrChar")

        setClass("TaggedNum", representation = list(tag = "character", "numeric"),
                 prototype = prototype(c(10.0, 20.0), tag = "init"))
        tn0 <- new("TaggedNum"); tn1 <- new("TaggedNum", c(3.0, 4.0), tag = "custom")
        setClass("ScalarProtoNum", contains = "numeric", prototype = 42.0)
        spn <- new("ScalarProtoNum")
        ok_virt && ok_union && identical(tn0@.Data, c(10.0, 20.0)) && tn0@tag == "init" &&
            identical(tn1@.Data, c(3.0, 4.0)) && tn1@tag == "custom" && identical(spn@.Data, 42.0)
        "#,
    )?;
    Ok(())
}

/// Verifies `setValidity`, `validObject`, custom `initialize`, `sealed = TRUE`, and direct `run_valid_object` guards.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all validity and `initialize` checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_validity_initialize_and_malformed_s4(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        setClass("PositiveBox", slots = c(x = "numeric"),
                 validity = function(object) if (length(object@x) > 0L && all(object@x > 0)) TRUE else "x must be positive")
        setClass("BoundedBox", slots = c(hi = "numeric"), contains = "PositiveBox", prototype = list(x = 1.0, hi = 10.0))
        setValidity("BoundedBox", function(object) if (all(object@x <= object@hi)) TRUE else "x exceeds hi")
        bb_ok <- new("BoundedBox", x = 5.0, hi = 8.0)

        setClass("TempValid", slots = c(v = "numeric"), validity = function(o) FALSE)
        setValidity("TempValid", NULL)
        tv_ok <- new("TempValid", v = -1.0)

        setClass("PersonS4", slots = c(full_name = "character", age = "integer"), prototype = list(full_name = "", age = 0L))
        setMethod("initialize", "PersonS4", function(.Object, first = "Ada", last = "Lovelace", ...) {
            .Object <- callNextMethod(.Object, ...)
            .Object@full_name <- paste(first, last)
            .Object
        })
        p_s4 <- new("PersonS4", first = "Grace", last = "Hopper", age = 85L)
        setClass("EmployeeS4", slots = c(role = "character"), contains = "PersonS4")

        base_n <- new("NodeA", k = 42L)
        setClass("SubNodeA", slots = c(extra = "character"), contains = "NodeA", prototype = list(extra = "e"))
        sub_n <- new("SubNodeA", base_n, extra = "upgraded")
        raw_init <- methods::initialize(new("SubNodeA"), k = 99L, extra = "direct")
        setClass("LockedS4", slots = c(v = "integer"), sealed = TRUE)
        lk <- new("LockedS4", v = 3L)

        setClass("EmptyMsgVal", slots = c(v = "numeric"), validity = function(o) character(0))
        setClass("FalseVal", slots = c(v = "numeric"), validity = function(o) FALSE)
        setClass("ParentWithChild", slots = c(child = "PositiveBox"))

        validObject(bb_ok) && validObject(123L) && tv_ok@v == -1.0 &&
            p_s4@full_name == "Grace Hopper" && p_s4@age == 85L &&
            sub_n@k == 42L && sub_n@extra == "upgraded" &&
            raw_init@k == 99L && raw_init@extra == "direct" && lk@v == 3L
        "#,
    )?;

    let malformed_child = RVal::S4(Rc::new(S4Box {
        class_name: "PositiveBox".to_owned(),
        slots: BTreeMap::from([("x".to_owned(), RVal::scalar_str("wrong_type"))]),
    }));
    let bad_objects = [
        RVal::S4(Rc::new(S4Box {
            class_name: "ParentWithChild".to_owned(),
            slots: BTreeMap::from([("child".to_owned(), RVal::Null)]),
        })),
        RVal::S4(Rc::new(S4Box {
            class_name: "ParentWithChild".to_owned(),
            slots: BTreeMap::from([("child".to_owned(), malformed_child)]),
        })),
        RVal::S4(Rc::new(S4Box {
            class_name: "PositiveBox".to_owned(),
            slots: BTreeMap::new(),
        })),
        RVal::S4(Rc::new(S4Box {
            class_name: "EmptyMsgVal".to_owned(),
            slots: BTreeMap::from([("v".to_owned(), RVal::dbl_vec(Vec::new()))]),
        })),
        RVal::S4(Rc::new(S4Box {
            class_name: "FalseVal".to_owned(),
            slots: BTreeMap::from([("v".to_owned(), RVal::dbl_vec(Vec::new()))]),
        })),
    ];
    for bad_obj in &bad_objects {
        let test_res = sess
            .vm
            .run_valid_object(bad_obj, true, true, Vm::GLOBAL_ENV)
            .map_err(|f| RookError::Runtime {
                message: format!("{f:?}"),
                span: None,
            })?;
        ensure(
            test_res.typeof_str() == "character",
            "validObject(test=TRUE) returns character vector of problems",
        )?;
    }
    Ok(())
}

/// Verifies Phase `10.1` virtual classes, `setClassUnion`, `prototype`, `setValidity`, `validObject`, and `initialize`.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_1_virtual_unions_prototypes_validity_and_initialize() -> RookResult<()> {
    let mut sess = RSession::default();
    verify_virtual_unions_and_data_slots(&mut sess)?;
    verify_validity_initialize_and_malformed_s4(&mut sess)?;

    assert_r_errors(&[
        (
            "setClass('V1', contains = 'VIRTUAL'); new('V1')",
            "virtual class",
        ),
        ("setClass('V2'); new('V2')", "virtual class"),
        (
            "setClass('S1', slots = c(a = 'integer'), sealed = TRUE); setClass('S1', slots = c(a = 'numeric'))",
            "sealed",
        ),
        (
            "setClass('PosOnly', slots = c(x = 'numeric'), validity = function(o) if (all(o@x > 0)) TRUE else 'neg'); new('PosOnly', x = -5)",
            "invalid class",
        ),
        (
            "setValidity('NoSuchCls', function(o) TRUE)",
            "not a defined class",
        ),
        ("setClassUnion()", "missing 'name'"),
        ("setValidity()", "missing 'Class'"),
        ("setValidity('Shape')", "missing 'method'"),
        ("initialize()", "missing '.Object'"),
        ("initialize(123L)", "requires an S4 .Object"),
    ])
}

/// Verifies `setAs`, `as`, `as<-`, `canCoerce`, `extends`, and lexicographic multi-argument dispatch.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when coercion DAG and multi-dispatch assertions pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_coercion_dag_and_multidispatch(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        setClass("Celsius", slots = c(deg = "numeric"))
        setClass("SubCelsius", slots = c(note = "character"), contains = "Celsius", prototype = list(deg = 0.0, note = "std"))
        setClass("Fahrenheit", slots = c(deg = "numeric"))
        setAs("Celsius", "Fahrenheit",
              function(from) new("Fahrenheit", deg = from@deg * 1.8 + 32.0),
              replace = function(from, value) { from@deg <- (value@deg - 32.0) / 1.8; from })
        c0 <- new("Celsius", deg = 100.0); f0 <- as(c0, "Fahrenheit")
        as(c0, "Fahrenheit") <- new("Fahrenheit", deg = 32.0)

        sc <- new("SubCelsius", deg = 25.0, note = "warm")
        f_from_sub <- as(sc, "Fahrenheit")
        sc_strict <- as(sc, "Celsius", strict = TRUE); sc_loose <- as(sc, "Celsius", strict = FALSE)
        as(sc, "Celsius") <- new("Celsius", deg = 50.0)
        promoted_sub <- as(new("Celsius", deg = 15.0), "SubCelsius")

        setClass("VirtTemp", contains = "VIRTUAL")
        setClass("VirtChild", slots = c(v = "numeric"), contains = "VirtTemp")
        vc_as_virt <- as(new("VirtChild", v = 3.0), "VirtTemp")
        setClass("NumVecS4", contains = "numeric")
        back_num <- as(new("NumVecS4", c(2.0, 4.0)), "numeric")

        ok_base_as <- identical(as(c(1L, 2L), "numeric"), c(1.0, 2.0)) &&
            identical(as(c(1.0, 2.0), "integer"), c(1L, 2L)) &&
            identical(as(c(1L, 0L), "logical"), c(TRUE, FALSE)) &&
            identical(as(12L, "character"), "12") && typeof(as(1.0, "complex")) == "complex" &&
            typeof(as(1L, "raw")) == "raw" && is.list(as(c(1L, 2L), "list")) &&
            is.matrix(as(c(1L, 2L), "matrix")) && is.data.frame(as(list(a = 1L), "data.frame")) &&
            identical(as(5.0, "numeric"), 5.0)
        ok_can <- canCoerce(c0, "Fahrenheit") && canCoerce(sc, "Fahrenheit") && canCoerce(sc, "Celsius") &&
            canCoerce(new("Celsius", deg = 1.0), "SubCelsius") && canCoerce(1:3, "character") &&
            !canCoerce(new("Fahrenheit", deg = 1.0), "Celsius")
        ok_ext <- extends("SubCelsius", "Celsius") && !extends("Celsius", "SubCelsius") &&
            ("Celsius" %in% extends("SubCelsius")) && ("Celsius" %in% is(sc))

        setClass("A0", slots = c(v = "integer")); setClass("A1", contains = "A0")
        setGeneric("lex_gen", function(x, y) standardGeneric("lex_gen"))
        setMethod("lex_gen", c("A0", "A1"), function(x, y) "right_specific")
        setMethod("lex_gen", c("A1", "A0"), function(x, y) "left_specific")
        setMethod("lex_gen", c("A0", "missing"), function(x, y) "missing_second")
        a1 <- new("A1", v = 1L)

        abs(f0@deg - 212.0) < 1e-9 && abs(c0@deg - 0.0) < 1e-9 && abs(f_from_sub@deg - 77.0) < 1e-9 &&
            class(sc_strict) == "Celsius" && class(sc_loose) == "SubCelsius" &&
            sc@deg == 50.0 && sc@note == "warm" && promoted_sub@deg == 15.0 && promoted_sub@note == "std" &&
            vc_as_virt@v == 3.0 && identical(back_num, c(2.0, 4.0)) &&
            ok_base_as && ok_can && ok_ext &&
            lex_gen(a1, a1) == "left_specific" && lex_gen(a1) == "missing_second"
        "#,
    )?;
    Ok(())
}

/// Verifies S4 method/class introspection (`selectMethod`, `showMethods`, `getClass`, `slotNames`) and removal.
///
/// # Arguments
/// * `sess` - Active `RSession` containing `SubCelsius`, `sc`, and `lex_gen`.
///
/// # Returns
/// `Ok(())` when all introspection and removal checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_introspection_and_removal(sess: &mut RSession) -> RookResult<()> {
    let out = eval_session_true(
        sess,
        r#"
        sm_inh <- selectMethod("lex_gen", c("A1", "A1"))
        sm_opt_null <- selectMethod("lex_gen", c("character", "character"), optional = TRUE)
        gm_exact <- getMethod("lex_gen", c("A1", "A0"))
        gm_opt_null <- getMethod("lex_gen", c("A1", "A1"), optional = TRUE)
        fm_hit <- findMethod("lex_gen", c("A1", "A0"))
        fm_miss <- findMethod("lex_gen", c("A1", "A1"))
        fm_nogen <- findMethod("no_such_gen", "A0")

        setGeneric("empty_s4_gen", function(x) standardGeneric("empty_s4_gen"))
        sh_lines <- showMethods("lex_gen", classes = "A1", printTo = TRUE)
        sh_empty <- showMethods("empty_s4_gen", printTo = FALSE)

        ok_intro <- isGeneric("lex_gen") && isGeneric("Arith") && !isGeneric("not_a_gen") &&
            ("lex_gen" %in% getGenerics()) && ("SubCelsius" %in% getClasses()) &&
            !is.null(getClassDef("SubCelsius")) && is.null(getClassDef("NoSuchClassDef")) &&
            isS4(getClass("numeric", .Force = TRUE)) &&
            identical(slotNames(sc), c("deg", "note")) && identical(slotNames("SubCelsius"), c("deg", "note")) &&
            length(slotNames(42L)) == 0L && .hasSlot(sc, "note") && !.hasSlot(sc, "nope") && !.hasSlot(42L, "note") &&
            is.function(sm_inh) && is.null(sm_opt_null) && is.function(gm_exact) && is.null(gm_opt_null) &&
            length(fm_hit) == 1L && length(fm_miss) == 0L && length(fm_nogen) == 0L &&
            hasMethod("lex_gen") && existsMethod("lex_gen") &&
            hasMethod("empty_s4_gen") && !existsMethod("empty_s4_gen") &&
            hasMethod("lex_gen", c("A1", "A0")) && !existsMethod("lex_gen", c("A1", "A1")) &&
            !hasMethod("no_such_gen", "A0") && is.null(getMethod("no_such_gen", "A0", optional = TRUE)) &&
            any(grepl("Function: lex_gen", sh_lines)) && any(grepl("<No methods>", sh_empty))

        u_fn <- function(x) x + 100L
        setGeneric("u_fn"); setMethod("u_fn", "A0", function(x) x@v + 1L)
        u_res_s4 <- u_fn(new("A0", v = 4L)); u_res_def <- u_fn(5L)
        u_sel_def <- selectMethod("u_fn", "integer")
        rm_m_ok <- removeMethod("u_fn", "A0") && !removeMethod("u_fn", "A0") && !removeMethod("no_g", "A0")
        rm_g_ok <- removeGeneric("u_fn") && !removeGeneric("u_fn")
        u_restored <- u_fn(5L) == 105L
        rm_eg_ok <- removeGeneric("empty_s4_gen")
        rm_c_ok <- removeClass("Fahrenheit") && !removeClass("Fahrenheit")

        ok_intro && u_res_s4 == 5L && u_res_def == 105L && is.function(u_sel_def) &&
            rm_m_ok && rm_g_ok && u_restored && rm_eg_ok && rm_c_ok
        "#,
    )?;
    ensure(
        out.contains("Function: lex_gen"),
        "showMethods printed to stdout",
    )
}

/// Verifies Phase `10.1` `setAs`, `as`, `as<-`, `canCoerce`, `extends`, multi-dispatch, introspection, and removal.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_1_coercion_dag_multidispatch_introspection_and_removal() -> RookResult<()> {
    let mut sess = RSession::default();
    verify_coercion_dag_and_multidispatch(&mut sess)?;
    verify_introspection_and_removal(&mut sess)?;

    assert_r_errors(&[
        (
            "setClass('OnlyA', slots = c(a = 'integer')); as(new('OnlyA', a = 1L), 'character')",
            "no method or default for coercing",
        ),
        (
            "as(1:3, 'NonExistentTargetCls')",
            "no method or default for coercing",
        ),
        (
            "setClass('NoRepA', slots = c(a = 'integer')); x <- new('NoRepA', a = 1L); as(x, 'numeric') <- 2.0",
            "no 'replace' method",
        ),
        ("getClass('UndefinedClassXYZ')", "not a defined class"),
        ("getMethod('no_such_gen', 'numeric')", "no generic function"),
        (
            "setGeneric('g_only_num', function(x) standardGeneric('g_only_num')); setMethod('g_only_num', 'numeric', function(x) x); getMethod('g_only_num', 'character')",
            "no method defined",
        ),
        (
            "setGeneric('g_no_inh', function(x) standardGeneric('g_no_inh')); setMethod('g_no_inh', 'numeric', function(x) x); selectMethod('g_no_inh', 'character')",
            "no inherited method",
        ),
        ("setAs()", "missing 'from'"),
        ("setAs('integer')", "missing 'to'"),
        ("setAs('integer', 'character')", "missing 'def'"),
        ("as()", "missing 'object'"),
        ("as(1L)", "missing 'Class'"),
        ("extends()", "missing 'class1'"),
        ("removeClass()", "missing 'Class'"),
        ("removeGeneric()", "missing 'f'"),
        ("removeMethod()", "missing 'f'"),
        ("removeMethod('g')", "missing 'signature'"),
    ])
}

/// Verifies `callNextMethod`, `setReplaceMethod`, and S4 `[<-`/`$<-`/`@<-` dispatch.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when `callNextMethod` and replacement generic checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_call_next_method_and_replace(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        setClass("L0", slots = c(v = "numeric"))
        setClass("L1", contains = "L0"); setClass("L2", contains = "L1")

        setGeneric("chain_fn", function(x, scale = 1.0) standardGeneric("chain_fn"))
        setMethod("chain_fn", "L0", function(x, scale = 1.0) {
            paste0("L0:", .Generic, ":", .defined[["x"]], ":", .target[["x"]], ":", x@v * scale)
        })
        setMethod("chain_fn", "L1", function(x, scale = 1.0) {
            scale <- scale * 2.0
            paste0("L1->", callNextMethod())
        })
        setMethod("chain_fn", "L2", function(x, scale = 1.0) {
            has_nm <- is.function(.nextMethod)
            paste0("L2(", has_nm, ")->", callNextMethod(x, 10.0))
        })
        c_out <- chain_fn(new("L2", v = 3.0))

        setGeneric("score", function(x) standardGeneric("score"))
        setMethod("score", "L0", function(x) x@v)
        setGeneric("score<-", function(x, value) standardGeneric("score<-"))
        setReplaceMethod("score", "L0", function(x, value) { x@v <- value * 10.0; x })
        setReplaceMethod("tag_any", definition = function(x, value) { x@v <- value + 1.0; x })
        obj_l <- new("L1", v = 2.0)
        score(obj_l) <- 4.5; sc_after <- score(obj_l)
        tag_any(obj_l) <- 8.0; sc_after2 <- score(obj_l)

        setClass("VecS4", slots = c(d = "numeric", meta = "character"), prototype = list(d = numeric(0), meta = "m"))
        setMethod("[", "VecS4", function(x, i, j, ..., drop = TRUE) x@d[i])
        setReplaceMethod("[", "VecS4", function(x, i, j, ..., value) { x@d[i] <- value; x })
        setMethod("$", "VecS4", function(x, name) if (name == "meta") x@meta else x@d)
        setReplaceMethod("$", "VecS4", function(x, name, value) { if (name == "meta") x@meta <- value; x })
        vs <- new("VecS4", d = c(10.0, 20.0, 30.0), meta = "init")
        vs[2L] <- 99.0; vs$meta <- "updated"
        fast_dollar_s4 <- (function(o) o$meta)(vs)

        c_out == "L2(TRUE)->L1->L0:chain_fn:L0:L2:60" && sc_after == 45.0 && sc_after2 == 9.0 &&
            identical(vs[1:2], c(10.0, 99.0)) && vs$meta == "updated" && fast_dollar_s4 == "updated"
        "#,
    )?;
    Ok(())
}

/// Verifies all 8 S4 group generics, `callGeneric`, `show`, `cbind`, `setOldClass`, and `gc()` root safety.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all group generics and `setOldClass` checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_s4_group_generics_and_old_class(sess: &mut RSession) -> RookResult<()> {
    let out = eval_session_true(
        sess,
        r#"
        setClass("Quantity", slots = c(v = "numeric"))
        setMethod("Arith", c("Quantity", "Quantity"), function(e1, e2) new("Quantity", v = callGeneric(e1@v, e2@v)))
        setMethod("Arith", c("Quantity", "missing"), function(e1, e2) new("Quantity", v = callGeneric(e1@v)))
        setMethod("Compare", c("Quantity", "Quantity"), function(e1, e2) callGeneric(e1@v, e2@v))
        setMethod("Logic", c("Quantity", "Quantity"), function(e1, e2) callGeneric(as.logical(e1@v), as.logical(e2@v)))
        setMethod("!", "Quantity", function(x) !as.logical(x@v))
        setMethod("Math", "Quantity", function(x) new("Quantity", v = callGeneric(x@v)))
        setMethod("Math2", "Quantity", function(x, digits) { if (missing(digits)) digits <- 0L; new("Quantity", v = callGeneric(x@v, digits)) })
        setMethod("Summary", "Quantity", function(x, ..., na.rm = FALSE) callGeneric(x@v, na.rm = na.rm))
        setClass("CplxBox", slots = c(z = "complex"))
        setMethod("Complex", "CplxBox", function(z) callGeneric(z@z))
        setClass("OpsOnly", slots = c(v = "integer"))
        setMethod("Ops", c("OpsOnly", "OpsOnly"), function(e1, e2) callGeneric(e1@v, e2@v))

        q1 <- new("Quantity", v = c(1.234, 3.766)); q2 <- new("Quantity", v = c(2.0, 1.0))
        q_sum <- q1 + q2; q_neg <- -q2; q_fp <- (function(a, b) (-a) + b)(q2, q1)
        q_cmp <- q1 < q2; q_lgc <- q1 & new("Quantity", v = c(0.0, 1.0)); q_not <- !new("Quantity", v = c(0.0, 2.0))
        q_sqrt <- sqrt(new("Quantity", v = 9.0)); q_rnd0 <- round(q1); q_rnd2 <- round(q1, 2L); q_tot <- sum(q2)
        cb_re <- Re(new("CplxBox", z = 3+4i)); oo_eq <- new("OpsOnly", v = 5L) == new("OpsOnly", v = 5L)

        setMethod("show", "Quantity", function(object) cat("Quantity[", paste(object@v, collapse = ","), "]\n", sep = ""))
        show(q2); print(q2)
        setMethod("cbind", "Quantity", function(...) "s4_cbind_ok")
        cb_s4 <- cbind(q1, q2)

        setOldClass("lm"); setOldClass(c("ordered", "factor"))
        setOldClass("s3_metric", prototype = structure(list(w = 5.0), class = "s3_metric"))
        setClass("S4ProtoCarrier", slots = c(tag = "character"))
        setOldClass("s3_with_slots", S4Class = "S4ProtoCarrier")

        setClass("ModelBundle", slots = c(fit = "lm", ord = "ordered", met = "s3_metric"))
        mb_default <- new("ModelBundle")
        real_lm <- lm(y ~ x, data = data.frame(y = c(1.0, 3.0, 5.0), x = c(1.0, 2.0, 3.0)))
        real_ord <- ordered(c("low", "high"), levels = c("low", "high"))
        mb_real <- new("ModelBundle", fit = real_lm, ord = real_ord)

        setGeneric("describe_obj", function(obj) standardGeneric("describe_obj"))
        setMethod("describe_obj", "lm", function(obj) "matched_s3_lm")
        setMethod("describe_obj", "factor", function(obj) "matched_s3_factor_super")
        setMethod("+", c("s3_metric", "s3_metric"), function(e1, e2) structure(list(w = e1$w + e2$w), class = "s3_metric"))
        setMethod("-", c("s3_metric", "missing"), function(e1, e2) structure(list(w = -e1$w), class = "s3_metric"))
        setMethod("sqrt", "s3_metric", function(x) sqrt(x$w))
        m_a <- structure(list(w = 9.0), class = "s3_metric"); m_b <- structure(list(w = 7.0), class = "s3_metric")
        m_add <- m_a + m_b; m_neg <- -m_a; m_sq <- sqrt(m_a)
        invisible(gc())

        identical(q_sum@v, c(3.234, 4.766)) && identical(q_neg@v, c(-2.0, -1.0)) && identical(q_fp@v, c(-0.766, 2.766)) &&
            identical(q_cmp, c(TRUE, FALSE)) && identical(q_lgc, c(FALSE, TRUE)) && identical(q_not, c(TRUE, FALSE)) &&
            q_sqrt@v == 3.0 && identical(q_rnd0@v, c(1.0, 4.0)) && identical(q_rnd2@v, c(1.23, 3.77)) &&
            q_tot == 3.0 && cb_re == 3.0 && oo_eq && cb_s4 == "s4_cbind_ok" &&
            inherits(mb_default@fit, "lm") && inherits(mb_default@met, "s3_metric") && mb_default@met$w == 5.0 &&
            describe_obj(mb_real@fit) == "matched_s3_lm" && describe_obj(mb_real@ord) == "matched_s3_factor_super" &&
            m_add$w == 16.0 && m_neg$w == -9.0 && m_sq == 3.0
        "#,
    )?;
    ensure(
        out.contains("Quantity[2,1]"),
        "custom S4 show() method invoked by both show() and print()",
    )
}

/// Verifies Phase `10.1` method chaining, replacement generics, S4 group generics, and `setOldClass`.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_1_call_next_method_replace_groups_and_old_class() -> RookResult<()> {
    ensure(
        S4GroupKind::from_group_name("Math2") == Some(S4GroupKind::Math2)
            && S4GroupKind::from_group_name("Complex") == Some(S4GroupKind::Complex)
            && S4GroupKind::from_group_name("Unknown").is_none(),
        "S4GroupKind::from_group_name covers all variants",
    )?;
    let fac_proto = default_old_class_prototype(&["ordered".to_owned(), "factor".to_owned()]);
    let date_proto = default_old_class_prototype(&["Date".to_owned()]);
    ensure(
        fac_proto.typeof_str() == "integer"
            && date_proto.typeof_str() == "double"
            && infer_promoted_s4_params("custom<-", &RVal::Builtin("identity".to_owned()))
                == vec!["x".to_owned(), "value".to_owned()],
        "default_old_class_prototype & infer_promoted_s4_params helpers",
    )?;

    let mut sess = RSession::default();
    verify_call_next_method_and_replace(&mut sess)?;
    verify_s4_group_generics_and_old_class(&mut sess)?;

    assert_r_errors(&[
        ("callNextMethod()", "outside an S4 method"),
        (
            "setClass('EndC', slots = c(v = 'integer')); setGeneric('end_g', function(x) standardGeneric('end_g')); setMethod('end_g', 'EndC', function(x) callNextMethod()); end_g(new('EndC', v = 1L))",
            "no next method",
        ),
        ("callGeneric()", "within an S4 method"),
        ("setOldClass()", "missing 'Classes'"),
        ("setOldClass(character(0))", "non-empty character"),
    ])
}

/// Exercises primitive `callNextMethod()`, 0-arg generics, `default_s4_slot_value`, and `validObject` edges.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all primitive chain and slot/validity edges pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_exhaustive_primitives_slots_and_validity(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        setClass("NumExt", contains = "numeric")
        setMethod("+", c("NumExt", "NumExt"), function(e1, e2) callNextMethod())
        setMethod("sqrt", "NumExt", function(x) callNextMethod())
        setMethod("length", "NumExt", function(x) callNextMethod())
        setMethod("cbind", "NumExt", function(...) callNextMethod())
        setMethod("show", "NumExt", function(object) { gc(); callNextMethod() })
        setClass("SlotHook", slots = c(a = "numeric"))
        setReplaceMethod("slot", "SlotHook", function(object, name, value) callNextMethod())

        ne1 <- new("NumExt", c(4.0, 9.0)); ne2 <- new("NumExt", c(1.0, 16.0))
        ne_plus <- as.numeric(ne1 + ne2); ne_sq <- as.numeric(sqrt(ne1))
        ne_len <- length(ne1); ne_cb <- cbind(ne1, ne2)
        show(ne1); show(123L)
        sh <- new("SlotHook", a = 1.0); slot(sh, "a") <- 7.5

        setOldClass("my_old_v"); old_v <- structure(list(k = 1L), class = "my_old_v")
        ok_is <- is(1L, "numeric") && is(1L, "vector") && is(1.5, "vector") && is(old_v, "oldClass") && length(is(1L)) >= 2L

        setGeneric("zero_gen", function() standardGeneric("zero_gen"))
        setMethod("zero_gen", character(0), function() 99L)
        setGeneric("nodots_gen", function(x) standardGeneric("nodots_gen"))
        setMethod("nodots_gen", "numeric", function(x) x + 1.0)
        dots_only_fn <- function(...) 1L; setMethod("dots_only_fn", "numeric", function(...) 2L)
        `dots_set<-` <- function(...) NULL; setMethod("dots_set<-", "SlotHook", function(x, value) x)
        ds_obj <- new("SlotHook", a = 3.0); dots_set(ds_obj) <- 9.0

        setClass("CgBox", slots = c(v = "numeric"))
        setMethod("Math", "CgBox", function(x) if (x@v < 0) { x@v <- -x@v; callGeneric() } else x@v + 100.0)
        cg_res <- sqrt(new("CgBox", v = -9.0))

        setClassUnion("EmptyUnion")
        setClassUnion("PairUnion", c("SlotHook", "numeric")); setClassUnion("PairUnion", c("SlotHook", "numeric"))
        setClass("VirtSlotCls", contains = "VIRTUAL")
        setClass("InnerProto", slots = c(p = "numeric", q = "integer"), prototype = prototype(10, p = 4.5, 20))
        setClass("SubOldS4", slots = c(extra = "numeric"), contains = "my_old_v")
        setClass("ExplicitDataNum", slots = c(.Data = "numeric"), contains = "numeric", prototype = 42.0)
        setClass("RepListCls",
                 representation = list("SlotHook", m = "matrix", ip = "InnerProto", vs = "VirtSlotCls", eu = "EmptyUnion"),
                 slots = structure(c("SlotHook", "character"), names = c("", "lbl")),
                 prototype = list(1L, lbl = "ok"))
        rl_inst <- new("RepListCls"); edn_inst <- new("ExplicitDataNum"); so_inst <- new("SubOldS4", extra = 2.0)

        setClass("NullChecks", slots = c(any_s = "ANY", null_s = "NULL", virt_s = "VirtSlotCls", unreg_s = "UnregisteredSlotType", conc_s = "SlotHook"))
        nc_ok <- new("NullChecks", conc_s = new("SlotHook", a = 1.0))
        vo_non_s4 <- validObject(42L); vo_complete_ok <- validObject(nc_ok, test = TRUE, complete = TRUE)

        setClass("EmptyChrValid", slots = c(v = "numeric"), validity = function(object) {
            if (object@v < 0) character(0) else if (object@v == 0) FALSE else TRUE
        })
        ecv1 <- new("EmptyChrValid", v = 1.0); ecv1@v <- -1.0; vo_empty_chr <- validObject(ecv1, test = TRUE)
        ecv1@v <- 0.0; vo_false_ret <- validObject(ecv1, test = TRUE)
        invisible(gc())

        setClass("EphemeralS4", slots = c(v = "numeric")); eph <- new("EphemeralS4", v = 1.0)
        removed_eph <- removeClass("EphemeralS4"); vo_removed <- validObject(eph)

        identical(ne_plus, c(5.0, 25.0)) && identical(ne_sq, c(2.0, 3.0)) && ne_len == 2L && is.matrix(ne_cb) &&
            sh@a == 7.5 && ok_is && zero_gen() == 99L && nodots_gen(5.0) == 6.0 && cg_res == 109.0 &&
            is.matrix(rl_inst@m) && rl_inst@ip@p == 4.5 && edn_inst@.Data == 42.0 && so_inst@extra == 2.0 &&
            vo_non_s4 && isTRUE(vo_complete_ok) && length(vo_empty_chr) == 1L && length(vo_false_ret) == 1L &&
            removed_eph && vo_removed
        "#,
    )?;
    Ok(())
}

/// Exercises `initialize`, `setAs`, and S4 introspection/removal builtins.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when coercion and introspection edge cases pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_exhaustive_coercion_and_introspection(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        init_named <- initialize(.Object = new("SlotHook", a = 2.0), a = 8.0)
        init_unrelated <- new("SlotHook", new("CgBox", v = 1.0), a = 6.0)
        init_bad_pos_data <- new("ExplicitDataNum", "not_numeric")

        setClass("FromOnly", slots = c(v = "numeric")); setClass("ToOnly", slots = c(w = "numeric"))
        setAs("FromOnly", "ToOnly", function(from) new("ToOnly", w = from@v * 2.0))
        as_to <- as(new("FromOnly", v = 3.0), "ToOnly"); as_same <- as(as_to, "ToOnly")
        as_nonstrict <- as(1L, "numeric", strict = FALSE); as_strict_base <- as(1L, "numeric", strict = TRUE)
        as_data_proj <- as(new("NumExt", c(2.5, 3.5)), "numeric")
        cc_virt <- canCoerce(new("FromOnly", v = 1.0), "VirtSlotCls")
        cc_base <- canCoerce("123", "integer"); cc_false <- canCoerce(new("FromOnly", v = 1.0), "CgBox")

        gc_virt <- getClass("VIRTUAL"); gc_num <- getClass("numeric")
        gcd_miss <- getClassDef("NoSuchClassXYZ"); is_virt_rep <- isVirtualClass(gc_virt) && isS4(gc_num)

        setGeneric("empty_gen", function(x) standardGeneric("empty_gen"))
        hm_empty <- hasMethod("empty_gen"); em_empty <- existsMethod("empty_gen")
        hm_nogen <- hasMethod("no_such_gen_xyz", "numeric"); fm_nogen <- findMethod("no_such_gen_xyz", "numeric")
        gm_nogen_opt <- getMethod("no_such_gen_xyz", "numeric", optional = TRUE)
        fm_unmatched <- findMethod("nodots_gen", "character")
        gm_unmatched_opt <- getMethod("nodots_gen", "character", optional = TRUE)
        sm_unmatched_opt <- selectMethod("nodots_gen", "character", optional = TRUE)

        prom_fn <- function(x) x + 10L; setGeneric("prom_fn")
        sm_default_fb <- selectMethod("prom_fn", "integer")
        sm_lines_all <- showMethods(printTo = FALSE); sm_lines_cls <- showMethods(classes = "NumExt", printTo = FALSE)
        sm_lines_empty <- showMethods("empty_gen", printTo = TRUE)
        rm_m_nogen <- removeMethod("no_such_gen_xyz", "numeric"); rm_m_nosig <- removeMethod("nodots_gen", "character")
        rm_g_prom <- removeGeneric("prom_fn"); rm_g_expl <- removeGeneric("empty_gen")
        rm_g_miss <- removeGeneric("no_such_gen_xyz"); rm_c_miss <- removeClass("NoSuchClassXYZ")

        init_named@a == 8.0 && init_unrelated@a == 6.0 && is.numeric(init_bad_pos_data@.Data) &&
            as_to@w == 6.0 && as_same@w == 6.0 && as_nonstrict == 1L && as_strict_base == 1.0 &&
            identical(as_data_proj, c(2.5, 3.5)) && !cc_virt && cc_base && !cc_false &&
            is_virt_rep && is.null(gcd_miss) && hm_empty && !em_empty && !hm_nogen &&
            length(fm_nogen) == 0L && is.null(gm_nogen_opt) && length(fm_unmatched) == 0L &&
            is.null(gm_unmatched_opt) && is.null(sm_unmatched_opt) && is.function(sm_default_fb) &&
            length(sm_lines_all) > 0L && length(sm_lines_cls) > 0L && length(sm_lines_empty) >= 1L &&
            !rm_m_nogen && !rm_m_nosig && rm_g_prom && rm_g_expl && !rm_g_miss && !rm_c_miss
        "#,
    )?;
    Ok(())
}

/// Exercises internal-generic fallbacks, diamond `RefClasses`, locked active fields, and complete `validObject`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all internal-generic and `RefClass` edge cases pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_exhaustive_internal_generics_and_refclass(sess: &mut RSession) -> RookResult<()> {
    let _ = eval_session_true(
        sess,
        r#"
        setMethod("length", "my_old_v", function(x) callNextMethod() + 54L)
        len_old_s4 <- length(old_v)
        plain_s3 <- structure(c(3L, 1L, 2L), class = "plain_unhooked_s3")
        sorted_plain_s3 <- sort(plain_s3); cb_plain_s3 <- cbind(plain_s3, 1:3)
        tok_na <- structure(c("b", "a", "c"), weights = c(2L, NA_integer_, 1L), class = "prio_tok")
        xtfrm.prio_tok <- function(x) attr(x, "weights")
        `[.prio_tok` <- function(x, i, ...) structure(unclass(x)[i], weights = attr(x, "weights")[i], class = "prio_tok")
        tok_na_sorted <- sort(tok_na, na.last = TRUE)

        raw_seq <- 1:5; length(raw_seq) <- 3L
        ul_list <- list(1L, 2L); ul_list2 <- ul_list; length(ul_list) <- 3L
        empty_iv <- integer(0); is.na(empty_iv) <- TRUE
        some_iv <- c(10L, 20L); is.na(some_iv) <- logical(0); is.na(some_iv) <- c("no_such_name", NA_character_)
        named_iv <- c(a = 10L, b = 20L); is.na(named_iv) <- c("missing_key", NA_character_, "b")
        is.na(some_iv) <- c(0L, 99L, NA_integer_)

        EmptyRef <- setRefClass("EmptyRef"); er_fields <- EmptyRef$fields(); er_help_topic <- EmptyRef$help("new")
        DiamTop <- setRefClass("DiamTop", fields = c("v"), methods = list(bump = function() { v <<- v + 1L; v }))
        DiamL <- setRefClass("DiamL", contains = "DiamTop")
        DiamR <- setRefClass("DiamR", contains = "DiamTop", methods = list(step = function() callSuper()))
        DiamBot <- setRefClass("DiamBot", contains = c("DiamL", "DiamR"), methods = list(bump = function() callSuper() + 10L))
        DiamTop$methods(list(extra_top = function() 77L))
        db <- DiamBot$new(v = 5L); db_bump <- db$bump(); db_extra <- db$extra_top()
        fp_ref_dollar <- (function(o) o$v)(db); `$<-`(db, "v", 42L); show(db)

        ActLockRef <- setRefClass("ActLockRef", fields = list(raw_v = "numeric", act_v = function(val) if (missing(val)) raw_v else { raw_v <<- val; raw_v }))
        ActLockRef$lock("act_v"); alr <- ActLockRef$new(raw_v = 3.0)
        CustomDollarRef <- setRefClass("CustomDollarRef", fields = list(x = "numeric"))
        setReplaceMethod("$", "CustomDollarRef", function(x, name, value) { x$field(name, value * 10.0); x })
        cdr <- CustomDollarRef$new(x = 1.0); cdr$x <- 4.0

        len_old_s4 == 55L && length(sorted_plain_s3) == 3L && is.matrix(cb_plain_s3) &&
            length(tok_na_sorted) == 3L && length(raw_seq) == 3L && length(ul_list) == 3L && length(ul_list2) == 2L &&
            is.na(named_iv[["b"]]) && length(er_fields) == 0L && nchar(er_help_topic) > 0L &&
            db_bump == 16L && db_extra == 77L && fp_ref_dollar == 6L && db$v == 42L &&
            alr$act_v == 3.0 && cdr$field("x") == 40.0 && length(slotNames(123L)) == 0L
        "#,
    )?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        bad_inner <- new("EmptyChrValid", v = 1.0); bad_inner@v <- -5.0
        setClass("OuterHolder", slots = c(inner = "EmptyChrValid"))
        oh <- new("OuterHolder", inner = new("EmptyChrValid", v = 1.0)); oh@inner <- bad_inner
        stopifnot(is.character(validObject(oh, test = TRUE, complete = TRUE)))
        "#,
    )?;
    Ok(())
}

/// Exhaustively covers S4 MOP, diamond `RefClass`, group-generic `callNextMethod`, and edge error branches.
///
/// # Returns
/// `Ok(())` when every Phase 10 branch executes cleanly.
///
/// # Errors
/// Propagates unexpected evaluation or assertion failures.
#[test]
fn phase10_exhaustive_branch_and_edge_coverage() -> RookResult<()> {
    let mut sess = RSession::default();
    verify_exhaustive_primitives_slots_and_validity(&mut sess)?;
    verify_exhaustive_coercion_and_introspection(&mut sess)?;
    verify_exhaustive_internal_generics_and_refclass(&mut sess)?;

    assert_session_substr_errors(
        &mut sess,
        &[
            "new('SlotHook', a = 1) + 1",
            "1 + new('SlotHook', a = 1)",
            "-new('SlotHook', a = 1)",
            "sqrt(new('SlotHook', a = 1))",
            "as.numeric(new('SlotHook', a = 1))",
            "cbind(new('SlotHook', a = 1), 1)",
        ],
        "",
    )?;
    assert_session_errors(
        &mut sess,
        &[
            ("x <- 1:3; length(x) <- Inf", "cannot be NA/NaN or negative"),
            ("x <- NULL; length(x) <- 2L", "invalid first argument"),
            ("initialize(123L)", "S4 .Object"),
            ("initialize(eph)", "not a defined class"),
            ("callGeneric()", "within an S4 method"),
            (
                "as(new('FromOnly', v = 1), 'VirtSlotCls')",
                "no method or default",
            ),
            ("as(1L, 'NoSuchTargetCls')", "no method or default"),
            (
                "x <- new('FromOnly', v = 1); as(x, 'ToOnly') <- new('ToOnly', w = 2)",
                "no 'replace' method",
            ),
            ("getClass('NoSuchClassXYZ')", "not a defined class"),
            (
                "getMethod('no_such_gen_xyz', 'numeric')",
                "no generic function",
            ),
            ("getMethod('nodots_gen', 'character')", "no method defined"),
            (
                "selectMethod('nodots_gen', 'character')",
                "no inherited method",
            ),
            ("setOldClass(character(0))", "non-empty character vector"),
            (
                "isVirtualClass(character(0))",
                "missing or empty class name",
            ),
            ("isVirtualClass(new('SlotHook', a = 1))", "cannot coerce"),
            (
                ".rook_refgen_op('NoSuchRef', 'fields', 123L)",
                "unknown reference class",
            ),
            (
                ".rook_refinst_op(123L, 'show', list())",
                "invalid ReferenceClass",
            ),
            ("EmptyRef$methods(123L)", "must be named"),
            ("EmptyRef$methods(bad = 123L)", "must be a function"),
            ("EmptyRef$lock('no_field')", "not a field"),
            ("EmptyRef$accessors('no_field')", "not a field"),
            (
                "setRefClass('BadFields', fields = list(123L))",
                "must be named",
            ),
            ("setRefClass('BadMethods1', methods = 123L)", "named list"),
            (
                "setRefClass('BadMethods2', methods = list(123L))",
                "must be named",
            ),
            (
                "setRefClass('BadMethods3', methods = list(m = 123L))",
                "must be a function",
            ),
            ("db$step()", "no superclass method"),
            ("db$field()", "missing field"),
        ],
    )
}
