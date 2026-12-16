// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end and unit tests for Phase 10 (`10.1`, `10.2`, `10.3`).
//!
//! - Complete `methods::` S4 Meta-Object Protocol (`setClass` virtual & sealed classes,
//!   `setClassUnion`, `isVirtualClass`, `prototype`, `setValidity`, `validObject`, `initialize`,
//!   `setAs`, `as`, `as<-`, `canCoerce`, `extends`, shortest-distance lexicographic multi-dispatch,
//!   `"missing"` signatures, `selectMethod`, `findMethod`, `getMethod`, `hasMethod`, `existsMethod`,
//!   `showMethods`, `isGeneric`, `getGenerics`, `getClass`, `getClassDef`, `getClasses`, `slotNames`,
//!   `.hasSlot`, `removeClass`, `removeGeneric`, `removeMethod`, `callNextMethod`, `callGeneric`,
//!   `setReplaceMethod`, all eight S4 group generics, and `setOldClass`).
//! - `ReferenceClasses` (`setRefClass` generator `$new`, `$methods`, `$fields`, `$lock`,
//!   `$accessors`, `$help`, instance `.self`, `callSuper`, `$field`, `$initFields`, `$copy`,
//!   `$getRefClass`, `$getClass`, `$show`, active-binding fields, and `R6`-style environment OOP).
//! - Complete `O(1)`-guarded S3 & S4 internal generic dispatch across all 29 `base::` structural
//!   primitives (`length`, `length<-`, `names`, `names<-`, `dim`, `dim<-`, `dimnames`, `dimnames<-`,
//!   `levels`, `levels<-`, `c`, `unlist`, `cbind`, `rbind`, `rep`, `seq`, `unique`, `duplicated`,
//!   `anyDuplicated`, `xtfrm`, `sort`, `is.na`, `is.na<-`, `as.character`, `as.numeric`,
//!   `as.integer`, `as.logical`, `as.list`, `as.matrix`, and `as.data.frame`).
#![allow(clippy::too_many_lines, clippy::similar_names)]

use rook_core::{FileId, RLogical};
use rook_error::{RookResult, ensure};
use rook_eval::{
    RSession,
    s4_mop::{S4GroupKind, default_old_class_prototype, infer_promoted_s4_params},
    value::{RVal, S4Box},
    vm::Vm,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Evaluates `src` in a fresh [`RSession`] and asserts `TRUE` as the final expression result.
///
/// # Arguments
/// * `src` - R source script ending in a scalar boolean assertion.
///
/// # Returns
/// `(RSession, captured_stdout)` on success.
///
/// # Errors
/// Propagates runtime errors or fails [`ensure`] when the result is not `TRUE`.
fn eval_true(src: &str) -> RookResult<(RSession, String)> {
    let mut sess = RSession::default();
    let val = sess.eval_source(FileId::MIN, src)?;
    let out = sess.take_stdout();
    ensure(
        val.value == RVal::scalar_bool(true),
        &format!("expected TRUE, got {val:?}; stdout:\n{out}"),
    )?;
    Ok((sess, out))
}

/// Asserts that every R snippet in `cases` fails with an error containing the expected substring.
///
/// # Arguments
/// * `cases` - `(r_source, expected_error_substring)` pairs.
///
/// # Returns
/// `Ok(())` when every snippet raises a matching error.
///
/// # Errors
/// Returns an error via [`ensure`] if any snippet unexpectedly succeeds or mismatches `needle`.
fn assert_r_errors(cases: &[(&str, &str)]) -> RookResult<()> {
    for &(code, needle) in cases {
        let mut sess = RSession::default();
        let res = sess.eval_source(FileId::MIN, code);
        let Err(err) = res else {
            return ensure(false, &format!("expected error `{needle}` for `{code}`"));
        };
        let msg = err.to_string();
        ensure(
            msg.contains(needle),
            &format!("expected `{needle}` in `{msg}` for `{code}`"),
        )?;
    }
    Ok(())
}

/// Verifies Phase `10.1` virtual classes, `setClassUnion`, `prototype`, `setValidity`,
/// `validObject` (`test` & `complete`), `sealed`, `.Data` containment, and custom `initialize`.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_1_virtual_unions_prototypes_validity_and_initialize() -> RookResult<()> {
    let (mut sess, _) = eval_true(
        r#"
        # 1. Virtual classes (`VIRTUAL` in contains, bare `setClass`, and `isVirtualClass`)
        setClass("Shape", contains = "VIRTUAL")
        setClass("AbstractBare")
        setClass("Circle", slots = c(r = "numeric"), contains = "Shape",
                 prototype = prototype(r = 1.0))
        c_def <- new("Circle")
        c_two <- new("Circle", r = 2.5)
        ok_virt <- isVirtualClass("Shape") &&
            isVirtualClass("AbstractBare") &&
            isVirtualClass("VIRTUAL") &&
            isVirtualClass("ANY") &&
            isVirtualClass(getClass("Shape")) &&
            !isVirtualClass("Circle") &&
            !isVirtualClass("numeric") &&
            c_def@r == 1.0 &&
            c_two@r == 2.5 &&
            is(c_two, "Shape")

        # 2. `setClassUnion` with base types, NULL, and pre/post-registered S4 classes
        setClassUnion("OptionalNumeric", c("numeric", "NULL"))
        setClass("NodeA", slots = c(k = "integer"), prototype = list(k = 7L))
        setClassUnion("NodeOrChar", c("NodeA", "character"))
        setClass("UnionHolder", slots = c(opt = "OptionalNumeric", item = "NodeOrChar", mat = "matrix",
                                           raw_s = "raw", cplx_s = "complex", lst_s = "list",
                                           df_s = "data.frame"))
        uh1 <- new("UnionHolder")
        uh2 <- new("UnionHolder", opt = 4.5, item = "hello")
        uh3 <- new("UnionHolder", opt = 9L, item = new("NodeA", k = 11L))
        ok_union <- isVirtualClass("OptionalNumeric") &&
            is.null(uh1@opt) &&
            isS4(uh1@item) && uh1@item@k == 7L &&
            is.matrix(uh1@mat) &&
            length(uh1@raw_s) == 0L &&
            length(uh1@cplx_s) == 0L &&
            is.list(uh1@lst_s) &&
            is.data.frame(uh1@df_s) &&
            uh2@opt == 4.5 && uh2@item == "hello" &&
            uh3@opt == 9L && uh3@item@k == 11L &&
            is(NULL, "OptionalNumeric") &&
            is(3L, "OptionalNumeric") &&
            extends("integer", "OptionalNumeric") &&
            extends("NodeA", "NodeOrChar")

        # 3. `representation = list(...)`, `.Data` base vector containment, and non-list prototype
        setClass("TaggedNum", representation = list(tag = "character", "numeric"),
                 prototype = prototype(c(10.0, 20.0), tag = "init"))
        tn0 <- new("TaggedNum")
        tn1 <- new("TaggedNum", c(3.0, 4.0), tag = "custom")
        setClass("ScalarProtoNum", contains = "numeric", prototype = 42.0)
        spn <- new("ScalarProtoNum")
        ok_data <- identical(tn0@.Data, c(10.0, 20.0)) && tn0@tag == "init" &&
            identical(tn1@.Data, c(3.0, 4.0)) && tn1@tag == "custom" &&
            identical(spn@.Data, 42.0)

        # 4. `setValidity` & `validObject(test = TRUE/FALSE, complete = TRUE/FALSE)` + ancestor validity
        setClass("PositiveBox", slots = c(x = "numeric"),
                 validity = function(object) {
                     if (length(object@x) > 0L && all(object@x > 0)) TRUE
                     else "x must be positive"
                 })
        setClass("BoundedBox", slots = c(hi = "numeric"), contains = "PositiveBox",
                 prototype = list(x = 1.0, hi = 10.0))
        setValidity("BoundedBox", function(object) {
            if (all(object@x <= object@hi)) TRUE else "x exceeds hi"
        })
        bb_ok <- new("BoundedBox", x = 5.0, hi = 8.0)
        ok_val1 <- validObject(bb_ok) && validObject(123L)

        # Clear validity with NULL
        setClass("TempValid", slots = c(v = "numeric"), validity = function(o) FALSE)
        setValidity("TempValid", NULL)
        tv_ok <- new("TempValid", v = -1.0)

        # 5. Custom `initialize(.Object, ...)` + `callNextMethod()` + superclass positional copy
        setClass("PersonS4", slots = c(full_name = "character", age = "integer"),
                 prototype = list(full_name = "", age = 0L))
        setMethod("initialize", "PersonS4", function(.Object, first = "Ada", last = "Lovelace", ...) {
            .Object <- callNextMethod(.Object, ...)
            .Object@full_name <- paste(first, last)
            .Object
        })
        p_s4 <- new("PersonS4", first = "Grace", last = "Hopper", age = 85L)

        setClass("EmployeeS4", slots = c(role = "character"), contains = "PersonS4")
        # Direct `methods::initialize` builtin call & positional superclass upgrading
        base_n <- new("NodeA", k = 42L)
        setClass("SubNodeA", slots = c(extra = "character"), contains = "NodeA",
                 prototype = list(extra = "e"))
        sub_n <- new("SubNodeA", base_n, extra = "upgraded")
        raw_init <- methods::initialize(new("SubNodeA"), k = 99L, extra = "direct")

        # 6. `sealed = TRUE`
        setClass("LockedS4", slots = c(v = "integer"), sealed = TRUE)
        lk <- new("LockedS4", v = 3L)

        ok_virt && ok_union && ok_data && ok_val1 && tv_ok@v == -1.0 &&
            p_s4@full_name == "Grace Hopper" && p_s4@age == 85L &&
            sub_n@k == 42L && sub_n@extra == "upgraded" &&
            raw_init@k == 99L && raw_init@extra == "direct" && lk@v == 3L
        "#,
    )?;

    // Exercise direct `run_valid_object` branches: missing slot, invalid slot type, invalid NULL on S4 slot,
    // nested `complete = TRUE` invalid child, empty character return, and `FALSE` return!
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        setClass("EmptyMsgVal", slots = c(v = "numeric"), validity = function(o) character(0))
        setClass("FalseVal", slots = c(v = "numeric"), validity = function(o) FALSE)
        setClass("ParentWithChild", slots = c(child = "PositiveBox"))
        "#,
    )?;
    let malformed_child = RVal::S4(Rc::new(S4Box {
        class_name: "PositiveBox".to_owned(),
        slots: BTreeMap::from([("x".to_owned(), RVal::scalar_str("wrong_type"))]),
    }));
    let missing_and_null_parent = RVal::S4(Rc::new(S4Box {
        class_name: "ParentWithChild".to_owned(),
        slots: BTreeMap::from([("child".to_owned(), RVal::Null)]),
    }));
    let nested_bad_parent = RVal::S4(Rc::new(S4Box {
        class_name: "ParentWithChild".to_owned(),
        slots: BTreeMap::from([("child".to_owned(), malformed_child)]),
    }));
    let missing_slot_obj = RVal::S4(Rc::new(S4Box {
        class_name: "PositiveBox".to_owned(),
        slots: BTreeMap::new(),
    }));
    let empty_msg_obj = RVal::S4(Rc::new(S4Box {
        class_name: "EmptyMsgVal".to_owned(),
        slots: BTreeMap::from([("v".to_owned(), RVal::dbl_vec(Vec::new()))]),
    }));
    let false_val_obj = RVal::S4(Rc::new(S4Box {
        class_name: "FalseVal".to_owned(),
        slots: BTreeMap::from([("v".to_owned(), RVal::dbl_vec(Vec::new()))]),
    }));

    for bad_obj in [
        &missing_and_null_parent,
        &nested_bad_parent,
        &missing_slot_obj,
        &empty_msg_obj,
        &false_val_obj,
    ] {
        let test_res = sess
            .vm
            .run_valid_object(bad_obj, true, true, Vm::GLOBAL_ENV)
            .map_err(|f| rook_error::RookError::Runtime {
                message: format!("{f:?}"),
                span: None,
            })?;
        ensure(
            test_res.typeof_str() == "character",
            "validObject(test=TRUE) returns character vector of problems",
        )?;
    }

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
    ])?;
    Ok(())
}

/// Verifies Phase `10.1` `setAs`, `as`, `as<-`, `canCoerce`, `extends`, multi-argument
/// shortest-distance + lexicographic tie-breaking, `"missing"` dispatch, introspection, and removal.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_1_coercion_dag_multidispatch_introspection_and_removal() -> RookResult<()> {
    let (_, out) = eval_true(
        r#"
        # 1. `setAs`, `as`, `as<-`, `canCoerce`, `extends`
        setClass("Celsius", slots = c(deg = "numeric"))
        setClass("SubCelsius", slots = c(note = "character"), contains = "Celsius",
                 prototype = list(deg = 0.0, note = "std"))
        setClass("Fahrenheit", slots = c(deg = "numeric"))
        setAs("Celsius", "Fahrenheit",
              function(from) new("Fahrenheit", deg = from@deg * 1.8 + 32.0),
              replace = function(from, value) {
                  from@deg <- (value@deg - 32.0) / 1.8
                  from
              })
        c0 <- new("Celsius", deg = 100.0)
        f0 <- as(c0, "Fahrenheit")
        as(c0, "Fahrenheit") <- new("Fahrenheit", deg = 32.0)

        sc <- new("SubCelsius", deg = 25.0, note = "warm")
        f_from_sub <- as(sc, "Fahrenheit")
        sc_strict <- as(sc, "Celsius", strict = TRUE)
        sc_loose <- as(sc, "Celsius", strict = FALSE)
        as(sc, "Celsius") <- new("Celsius", deg = 50.0)
        promoted_sub <- as(new("Celsius", deg = 15.0), "SubCelsius")

        setClass("VirtTemp", contains = "VIRTUAL")
        setClass("VirtChild", slots = c(v = "numeric"), contains = "VirtTemp")
        vc <- new("VirtChild", v = 3.0)
        vc_as_virt <- as(vc, "VirtTemp")

        setClass("NumVecS4", contains = "numeric")
        nvs4 <- new("NumVecS4", c(2.0, 4.0))
        back_num <- as(nvs4, "numeric")

        # Base non-S4 `as()` coercions & `canCoerce`
        ok_base_as <- identical(as(c(1L, 2L), "numeric"), c(1.0, 2.0)) &&
            identical(as(c(1.0, 2.0), "integer"), c(1L, 2L)) &&
            identical(as(c(1L, 0L), "logical"), c(TRUE, FALSE)) &&
            identical(as(12L, "character"), "12") &&
            typeof(as(1.0, "complex")) == "complex" &&
            typeof(as(1L, "raw")) == "raw" &&
            is.list(as(c(1L, 2L), "list")) &&
            is.matrix(as(c(1L, 2L), "matrix")) &&
            is.data.frame(as(list(a = 1L), "data.frame")) &&
            identical(as(5.0, "numeric"), 5.0)

        ok_can <- canCoerce(c0, "Fahrenheit") &&
            canCoerce(sc, "Fahrenheit") &&
            canCoerce(sc, "Celsius") &&
            canCoerce(new("Celsius", deg = 1.0), "SubCelsius") &&
            canCoerce(1:3, "character") &&
            !canCoerce(new("Fahrenheit", deg = 1.0), "Celsius")

        ext_chain <- extends("SubCelsius")
        is_chain <- is(sc)
        ok_ext <- extends("SubCelsius", "Celsius") &&
            !extends("Celsius", "SubCelsius") &&
            ("Celsius" %in% ext_chain) &&
            ("Celsius" %in% is_chain)

        # 2. Multi-argument distance + left-to-right lexicographic tie-breaking + `"missing"`
        setClass("A0", slots = c(v = "integer"))
        setClass("A1", contains = "A0")
        setGeneric("lex_gen", function(x, y) standardGeneric("lex_gen"))
        setMethod("lex_gen", c("A0", "A1"), function(x, y) "right_specific")
        setMethod("lex_gen", c("A1", "A0"), function(x, y) "left_specific")
        setMethod("lex_gen", c("A0", "missing"), function(x, y) "missing_second")
        a1 <- new("A1", v = 1L)
        ok_lex <- lex_gen(a1, a1) == "left_specific" &&
            lex_gen(a1) == "missing_second"

        # 3. Introspection & removal (`selectMethod`, `getMethod`, `findMethod`, `hasMethod`,
        #    `existsMethod`, `showMethods`, `isGeneric`, `getGenerics`, `getClass`, `getClassDef`,
        #    `getClasses`, `slotNames`, `.hasSlot`, `removeMethod`, `removeGeneric`, `removeClass`)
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

        ok_intro <- isGeneric("lex_gen") &&
            isGeneric("Arith") &&
            !isGeneric("not_a_gen") &&
            ("lex_gen" %in% getGenerics()) &&
            ("SubCelsius" %in% getClasses()) &&
            !is.null(getClassDef("SubCelsius")) &&
            is.null(getClassDef("NoSuchClassDef")) &&
            isS4(getClass("numeric", .Force = TRUE)) &&
            identical(slotNames(sc), c("deg", "note")) &&
            identical(slotNames("SubCelsius"), c("deg", "note")) &&
            length(slotNames(42L)) == 0L &&
            .hasSlot(sc, "note") && !.hasSlot(sc, "nope") && !.hasSlot(42L, "note") &&
            is.function(sm_inh) && is.null(sm_opt_null) &&
            is.function(gm_exact) && is.null(gm_opt_null) &&
            length(fm_hit) == 1L && length(fm_miss) == 0L && length(fm_nogen) == 0L &&
            hasMethod("lex_gen") && existsMethod("lex_gen") &&
            hasMethod("empty_s4_gen") && !existsMethod("empty_s4_gen") &&
            hasMethod("lex_gen", c("A1", "A0")) &&
            !existsMethod("lex_gen", c("A1", "A1")) &&
            !hasMethod("no_such_gen", "A0") &&
            is.null(getMethod("no_such_gen", "A0", optional = TRUE)) &&
            any(grepl("Function: lex_gen", sh_lines)) &&
            any(grepl("<No methods>", sh_empty))

        # Promote existing user closure via 1-arg `setGeneric("u_fn")`, inspect default via `selectMethod`,
        # then restore via `removeGeneric("u_fn")`!
        u_fn <- function(x) x + 100L
        setGeneric("u_fn")
        setMethod("u_fn", "A0", function(x) x@v + 1L)
        u_res_s4 <- u_fn(new("A0", v = 4L))
        u_res_def <- u_fn(5L)
        u_sel_def <- selectMethod("u_fn", "integer")
        rm_m_ok <- removeMethod("u_fn", "A0") && !removeMethod("u_fn", "A0") && !removeMethod("no_g", "A0")
        rm_g_ok <- removeGeneric("u_fn") && !removeGeneric("u_fn")
        u_restored <- u_fn(5L) == 105L
        rm_eg_ok <- removeGeneric("empty_s4_gen")
        rm_c_ok <- removeClass("Fahrenheit") && !removeClass("Fahrenheit")

        abs(f0@deg - 212.0) < 1e-9 && abs(c0@deg - 0.0) < 1e-9 &&
            abs(f_from_sub@deg - 77.0) < 1e-9 &&
            class(sc_strict) == "Celsius" && class(sc_loose) == "SubCelsius" &&
            sc@deg == 50.0 && sc@note == "warm" &&
            promoted_sub@deg == 15.0 && promoted_sub@note == "std" &&
            vc_as_virt@v == 3.0 && identical(back_num, c(2.0, 4.0)) &&
            ok_base_as && ok_can && ok_ext && ok_lex && ok_intro &&
            u_res_s4 == 5L && u_res_def == 105L && is.function(u_sel_def) &&
            rm_m_ok && rm_g_ok && u_restored && rm_eg_ok && rm_c_ok
        "#,
    )?;
    ensure(
        out.contains("Function: lex_gen"),
        "showMethods printed to stdout",
    )?;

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
    ])?;
    Ok(())
}

/// Verifies Phase `10.1` method chaining, replacement generics, S4 group generics, and `setOldClass`.
///
/// Covers `callNextMethod`, `callGeneric`, `setReplaceMethod`, `Arith`/`Compare`/`Logic`/`Ops`/
/// `Math`/`Math2`/`Summary`/`Complex`, S4 `show`/`$`/`cbind`, `setOldClass`, and `gc()` root safety.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_1_call_next_method_replace_groups_and_old_class() -> RookResult<()> {
    // Unit-check `S4GroupKind` & `default_old_class_prototype` & `infer_promoted_s4_params` helpers directly
    ensure(
        S4GroupKind::from_group_name("Math2") == Some(S4GroupKind::Math2)
            && S4GroupKind::from_group_name("Complex") == Some(S4GroupKind::Complex)
            && S4GroupKind::from_group_name("Unknown").is_none(),
        "S4GroupKind::from_group_name covers all variants",
    )?;
    let fac_proto = default_old_class_prototype(&["ordered".to_owned(), "factor".to_owned()]);
    let date_proto = default_old_class_prototype(&["Date".to_owned()]);
    ensure(
        fac_proto.typeof_str() == "integer" && date_proto.typeof_str() == "double",
        "default_old_class_prototype factor & Date storage",
    )?;
    ensure(
        infer_promoted_s4_params("custom<-", &RVal::Builtin("identity".to_owned()))
            == vec!["x".to_owned(), "value".to_owned()],
        "infer_promoted_s4_params fallback for non-closure setter",
    )?;

    let (_, out) = eval_true(
        r#"
        # 1. `callNextMethod` (0-arg with modified formal + explicit args + `.Generic`/`.defined`/`.target`/`.nextMethod`)
        setClass("L0", slots = c(v = "numeric"))
        setClass("L1", contains = "L0")
        setClass("L2", contains = "L1")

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

        # 2. `setReplaceMethod` (user replacement generic, 2-arg ANY replacement, and S4 `[<-`, `$<-`, `@<-`)
        setGeneric("score", function(x) standardGeneric("score"))
        setMethod("score", "L0", function(x) x@v)
        setGeneric("score<-", function(x, value) standardGeneric("score<-"))
        setReplaceMethod("score", "L0", function(x, value) {
            x@v <- value * 10.0
            x
        })
        # Auto-promoted `label<-` without pre-existing `setGeneric("label<-")` and 2-arg `setReplaceMethod`
        setReplaceMethod("tag_any", definition = function(x, value) {
            x@v <- value + 1.0
            x
        })
        obj_l <- new("L1", v = 2.0)
        score(obj_l) <- 4.5
        sc_after <- score(obj_l)
        tag_any(obj_l) <- 8.0
        sc_after2 <- score(obj_l)

        setClass("VecS4", slots = c(d = "numeric", meta = "character"),
                 prototype = list(d = numeric(0), meta = "m"))
        setMethod("[", "VecS4", function(x, i, j, ..., drop = TRUE) x@d[i])
        setReplaceMethod("[", "VecS4", function(x, i, j, ..., value) {
            x@d[i] <- value
            x
        })
        setMethod("$", "VecS4", function(x, name) {
            if (name == "meta") x@meta else x@d
        })
        setReplaceMethod("$", "VecS4", function(x, name, value) {
            if (name == "meta") x@meta <- value
            x
        })
        vs <- new("VecS4", d = c(10.0, 20.0, 30.0), meta = "init")
        vs[2L] <- 99.0
        vs$meta <- "updated"
        fast_dollar_s4 <- (function(o) o$meta)(vs)

        # 3. All 8 S4 group generics (`Arith`, `Compare`, `Logic`, `Ops`, `Math`, `Math2`, `Summary`, `Complex`) + `callGeneric`
        setClass("Quantity", slots = c(v = "numeric"))
        setMethod("Arith", c("Quantity", "Quantity"), function(e1, e2) {
            new("Quantity", v = callGeneric(e1@v, e2@v))
        })
        setMethod("Arith", c("Quantity", "missing"), function(e1, e2) {
            new("Quantity", v = callGeneric(e1@v))
        })
        setMethod("Compare", c("Quantity", "Quantity"), function(e1, e2) {
            callGeneric(e1@v, e2@v)
        })
        setMethod("Logic", c("Quantity", "Quantity"), function(e1, e2) {
            callGeneric(as.logical(e1@v), as.logical(e2@v))
        })
        setMethod("!", "Quantity", function(x) !as.logical(x@v))
        setMethod("Math", "Quantity", function(x) {
            new("Quantity", v = callGeneric(x@v))
        })
        setMethod("Math2", "Quantity", function(x, digits) {
            if (missing(digits)) digits <- 0L
            new("Quantity", v = callGeneric(x@v, digits))
        })
        setMethod("Summary", "Quantity", function(x, ..., na.rm = FALSE) {
            callGeneric(x@v, na.rm = na.rm)
        })
        setClass("CplxBox", slots = c(z = "complex"))
        setMethod("Complex", "CplxBox", function(z) callGeneric(z@z))

        # `Ops` umbrella group fallback on a distinct S4 class
        setClass("OpsOnly", slots = c(v = "integer"))
        setMethod("Ops", c("OpsOnly", "OpsOnly"), function(e1, e2) callGeneric(e1@v, e2@v))

        q1 <- new("Quantity", v = c(1.234, 3.766))
        q2 <- new("Quantity", v = c(2.0, 1.0))
        q_sum <- q1 + q2
        q_neg <- -q2
        # Exercise inside `FastPlan` compiled closure too!
        fp_arith <- function(a, b) (-a) + b
        q_fp <- fp_arith(q2, q1)
        q_cmp <- q1 < q2
        q_lgc <- q1 & new("Quantity", v = c(0.0, 1.0))
        q_not <- !new("Quantity", v = c(0.0, 2.0))
        q_sqrt <- sqrt(new("Quantity", v = 9.0))
        q_rnd0 <- round(q1)
        q_rnd2 <- round(q1, 2L)
        q_tot <- sum(q2)
        cb_re <- Re(new("CplxBox", z = 3+4i))
        oo_eq <- new("OpsOnly", v = 5L) == new("OpsOnly", v = 5L)

        # Custom `show` & `cbind` / `rbind` on S4
        setMethod("show", "Quantity", function(object) {
            cat("Quantity[", paste(object@v, collapse = ","), "]\n", sep = "")
        })
        show(q2)
        print(q2)
        setMethod("cbind", "Quantity", function(...) "s4_cbind_ok")
        cb_s4 <- cbind(q1, q2)

        # 4. `setOldClass` bridging S3 classes into S4 slots, generics, and operators
        setOldClass("lm")
        setOldClass(c("ordered", "factor"))
        setOldClass("s3_metric", prototype = structure(list(w = 5.0), class = "s3_metric"))
        setClass("S4ProtoCarrier", slots = c(tag = "character"))
        setOldClass("s3_with_slots", S4Class = "S4ProtoCarrier")

        setClass("ModelBundle", slots = c(fit = "lm", ord = "ordered", met = "s3_metric"))
        mb_default <- new("ModelBundle")
        df_fit <- data.frame(y = c(1.0, 3.0, 5.0), x = c(1.0, 2.0, 3.0))
        real_lm <- lm(y ~ x, data = df_fit)
        real_ord <- ordered(c("low", "high"), levels = c("low", "high"))
        mb_real <- new("ModelBundle", fit = real_lm, ord = real_ord)

        setGeneric("describe_obj", function(obj) standardGeneric("describe_obj"))
        setMethod("describe_obj", "lm", function(obj) "matched_s3_lm")
        setMethod("describe_obj", "factor", function(obj) "matched_s3_factor_super")
        setMethod("+", c("s3_metric", "s3_metric"), function(e1, e2) {
            structure(list(w = e1$w + e2$w), class = "s3_metric")
        })
        setMethod("-", c("s3_metric", "missing"), function(e1, e2) {
            structure(list(w = -e1$w), class = "s3_metric")
        })
        setMethod("sqrt", "s3_metric", function(x) sqrt(x$w))
        m_a <- structure(list(w = 9.0), class = "s3_metric")
        m_b <- structure(list(w = 7.0), class = "s3_metric")
        m_add <- m_a + m_b
        m_neg <- -m_a
        m_sq <- sqrt(m_a)

        # Trigger garbage collection while all S4 prototypes, validities, coercions, and methods are live
        invisible(gc())

        c_out == "L2(TRUE)->L1->L0:chain_fn:L0:L2:60" &&
            sc_after == 45.0 && sc_after2 == 9.0 &&
            identical(vs[1:2], c(10.0, 99.0)) && vs$meta == "updated" && fast_dollar_s4 == "updated" &&
            identical(q_sum@v, c(3.234, 4.766)) &&
            identical(q_neg@v, c(-2.0, -1.0)) &&
            identical(q_fp@v, c(-0.766, 2.766)) &&
            identical(q_cmp, c(TRUE, FALSE)) &&
            identical(q_lgc, c(FALSE, TRUE)) &&
            identical(q_not, c(TRUE, FALSE)) &&
            q_sqrt@v == 3.0 &&
            identical(q_rnd0@v, c(1.0, 4.0)) &&
            identical(q_rnd2@v, c(1.23, 3.77)) &&
            q_tot == 3.0 && cb_re == 3.0 && oo_eq && cb_s4 == "s4_cbind_ok" &&
            inherits(mb_default@fit, "lm") &&
            inherits(mb_default@met, "s3_metric") && mb_default@met$w == 5.0 &&
            describe_obj(mb_real@fit) == "matched_s3_lm" &&
            describe_obj(mb_real@ord) == "matched_s3_factor_super" &&
            m_add$w == 16.0 && m_neg$w == -9.0 && m_sq == 3.0
        "#,
    )?;
    ensure(
        out.contains("Quantity[2,1]"),
        "custom S4 show() method invoked by both show() and print()",
    )?;

    assert_r_errors(&[
        ("callNextMethod()", "outside an S4 method"),
        (
            "setClass('EndC', slots = c(v = 'integer')); setGeneric('end_g', function(x) standardGeneric('end_g')); setMethod('end_g', 'EndC', function(x) callNextMethod()); end_g(new('EndC', v = 1L))",
            "no next method",
        ),
        ("callGeneric()", "within an S4 method"),
        ("setOldClass()", "missing 'Classes'"),
        ("setOldClass(character(0))", "non-empty character"),
    ])?;
    Ok(())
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
    let (_, out) = eval_true(
        r#"
        # 1. `setRefClass` with typed fields, active-binding fields, `$lock`, `$accessors`, `$methods`,
        #    multi-level `contains`, `.self`, `callSuper(...)`, `$copy`, and pass-by-reference mutation!
        ChildNode <- setRefClass("ChildNode",
            fields = c("tag"),
            methods = list(
                set_tag = function(t) { tag <<- t }
            )
        )

        Account <- setRefClass("Account",
            fields = list(
                id = "integer",
                balance = "numeric",
                child = "ANY",
                cents = function(v) {
                    if (missing(v)) balance * 100.0
                    else balance <<- v / 100.0
                }
            ),
            methods = list(
                initialize = function(id = 1L, balance = 0.0, ...) {
                    callSuper(id = id, balance = balance, ...)
                },
                deposit = function(amount) {
                    balance <<- balance + amount
                    invisible(.self)
                },
                summary_str = function() {
                    paste0("Acct#", id, ":", balance)
                }
            )
        )
        Account$lock("id")
        Account$accessors("balance")

        SavingsAccount <- setRefClass("SavingsAccount",
            fields = c(rate = "numeric"),
            contains = "Account",
            methods = list(
                initialize = function(rate = 0.05, ...) {
                    callSuper(rate = rate, ...)
                },
                summary_str = function() {
                    paste0(callSuper(), "@", rate)
                }
            )
        )

        BonusSavings <- setRefClass("BonusSavings",
            contains = "SavingsAccount",
            methods = list(
                summary_str = function() {
                    paste0("BONUS[", callSuper(), "]")
                }
            )
        )

        # Generator introspection & dynamic `$methods(...)`
        f_info <- Account$fields()
        l_info <- Account$lock()
        m_before <- Account$methods()
        h1 <- Account$help()
        h2 <- Account$help("deposit")

        cn <- ChildNode$new(tag = "orig")
        acc <- BonusSavings$new(id = 42L, balance = 100.0, rate = 0.1, child = cn)

        # Dynamic method addition (named arg & list form) lazily visible on existing `acc`!
        Account$methods(withdraw = function(amount) { balance <<- balance - amount })
        BonusSavings$methods(list(apply_rate = function() { balance <<- balance * (1.0 + rate) }))

        # Pass-by-reference mutation across regular and FastPlan functions!
        mutate_acct <- function(a) {
            a$deposit(50.0)
            a$balance <- a$balance + 25.0
        }
        mutate_acct(acc)
        acc$withdraw(25.0)
        acc$apply_rate()
        # Active binding read & write
        c_read <- acc$cents
        acc$cents <- 20000.0
        # Accessor getBalance / setBalance & `$field` / `$initFields`
        b_via_get <- acc$getBalance()
        acc$setBalance(300.0)
        f_read <- acc$field("balance")
        acc$field("balance", 400.0)
        acc$initFields(rate = 0.25)

        # Deep vs shallow `$copy`
        deep_cp <- acc$copy(shallow = FALSE)
        shallow_cp <- acc$copy(shallow = TRUE)
        cn$set_tag("mutated_child")
        deep_cp$balance <- 999.0

        # `new("ChildNode", ...)` via `methods::new`, `$getRefClass`, `$getClass`, `$show` / `print`
        cn2 <- new("ChildNode", tag = "via_new")
        gen_back <- acc$getRefClass()
        cls_rep <- acc$getClass()
        print(cn2)
        cn2$show()
        invisible(gc())

        # 2. `R6`-style lexical environment OOP (public, private, active bindings, super, lockEnvironment)
        make_r6_counter <- function(start = 0L) {
            private <- new.env(parent = emptyenv())
            private$count <- start
            self <- new.env(parent = emptyenv())
            self$inc <- function(by = 1L) {
                private$count <- private$count + by
                invisible(self)
            }
            makeActiveBinding("value", function(v) {
                if (missing(v)) private$count
                else stop("value is read-only")
            }, self)
            class(self) <- c("R6Counter", "R6")
            lockEnvironment(self, bindings = FALSE)
            self
        }
        print.R6Counter <- function(x, ...) {
            cat("R6Counter(", x$value, ")\n", sep = "")
            invisible(x)
        }
        r6 <- make_r6_counter(10L)
        r6$inc(5L)
        print(r6)

        # Custom S3 `$` and `$<-` on a classed environment
        ce <- new.env(parent = emptyenv())
        ce$raw_store <- 7L
        class(ce) <- "ProxyEnv"
        `$.ProxyEnv` <- function(x, name) get("raw_store", envir = x) * 10L
        `$<-.ProxyEnv` <- function(x, name, value) {
            assign("raw_store", value + 1L, envir = x)
            x
        }
        ce$anything <- 4L
        ce_read <- ce$anything

        isS4(acc) && is(acc, "Account") && is(acc, "envRefClass") &&
            f_info[["id"]] == "integer" && f_info[["cents"]] == "activeBindingFunction" &&
            identical(l_info, "id") && ("deposit" %in% m_before) &&
            grepl("Account", h1) && grepl("deposit", h2) &&
            abs(c_read - 16500.0) < 1e-9 &&
            abs(b_via_get - 200.0) < 1e-9 &&
            abs(f_read - 300.0) < 1e-9 &&
            abs(acc$balance - 400.0) < 1e-9 &&
            acc$summary_str() == "BONUS[Acct#42:400@0.25]" &&
            deep_cp$child$tag == "orig" &&
            shallow_cp$child$tag == "mutated_child" &&
            abs(acc$balance - 400.0) < 1e-9 &&
            cn2$tag == "via_new" &&
            gen_back$className == "BonusSavings" &&
            isS4(cls_rep) &&
            r6$value == 15L &&
            ce_read == 50L
        "#,
    )?;
    ensure(
        out.contains("Reference class object of class \"ChildNode\"")
            && out.contains("R6Counter(15)"),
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
    ])?;
    Ok(())
}

/// Verifies Phase `10.3` S3 & S4 internal generic dispatch across all 29 `base::` structural
/// primitives, plus `length<-`, `is.na<-`, `xtfrm` / `xtfrm.default`, and `sort` via `xtfrm`.
///
/// # Returns
/// `Ok(())` on full conformance.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase10_3_s3_and_s4_internal_generics_across_all_base_primitives() -> RookResult<()> {
    let (mut sess, _) = eval_true(
        r#"
        # 1. `length<-`, `is.na<-`, and `xtfrm` / `xtfrm.default` built-in semantics on unclassed & AltRep/CompactSeq vectors
        v_int <- 1:4
        names(v_int) <- c("a", "b", "c", "d")
        v_shared <- v_int
        length(v_int) <- 6L
        length(v_shared) <- 2L

        v_raw <- as.raw(c(1L, 2L))
        length(v_raw) <- 4L
        v_lgl <- c(TRUE, FALSE)
        length(v_lgl) <- 3L
        v_dbl <- matrix(c(1.0, 2.0, 3.0, 4.0), 2L, 2L)
        length(v_dbl) <- 5L
        v_cplx <- c(1+2i)
        length(v_cplx) <- 2L
        v_chr <- c("x")
        length(v_chr) <- 3L
        v_lst <- list(a = 10L, b = 20L)
        v_lst_shared <- v_lst
        length(v_lst) <- 4L
        length(v_lst_shared) <- 1L
        v_null <- NULL
        length(v_null) <- 0L

        # `is.na<-` across logical mask, integer indices, character names, CompactSeq, list, and NULL
        na_seq <- 1:5
        is.na(na_seq) <- c(2L, 4L)
        na_dbl <- c(a = 1.5, b = 2.5, c = 3.5)
        na_dbl_copy <- na_dbl
        is.na(na_dbl) <- "b"
        na_lgl <- c(TRUE, FALSE, TRUE, TRUE)
        is.na(na_lgl) <- c(FALSE, TRUE)
        na_chr <- c("p", "q")
        is.na(na_chr) <- 1L
        na_cplx <- c(1+1i, 2+2i)
        is.na(na_cplx) <- 2L
        na_lst <- list(x = 1L, y = 2L)
        na_lst_copy <- na_lst
        is.na(na_lst) <- "x"
        na_null <- NULL
        is.na(na_null) <- 1L

        # `xtfrm` / `xtfrm.default` across NULL, integer, double, logical, character (with ties & NA), complex, raw
        xt_null <- xtfrm(NULL)
        xt_int <- xtfrm(c(30L, 10L, 20L))
        xt_dbl <- xtfrm(c(2.5, 1.5))
        xt_lgl <- xtfrm(c(TRUE, FALSE, NA))
        xt_chr <- xtfrm(c("pear", "apple", NA, "apple", "fig"))
        xt_raw <- xtfrm(as.raw(c(9L, 3L, 9L)))
        xt_cplx <- xtfrm(c(2+0i, complex(real = NA_real_, imaginary = NA_real_), 1+0i, 2+0i))

        ok_builtins <- length(v_int) == 6L && is.na(v_int[5L]) && identical(names(v_shared), c("a", "b")) &&
            length(v_raw) == 4L && length(v_lgl) == 3L && is.null(dim(v_dbl)) && length(v_dbl) == 5L &&
            length(v_cplx) == 2L && length(v_chr) == 3L &&
            length(v_lst) == 4L && is.null(v_lst[[3L]]) && length(v_lst_shared) == 1L && is.null(v_null) &&
            is.na(na_seq[2L]) && !is.na(na_seq[3L]) && is.na(na_dbl[["b"]]) && !is.na(na_dbl_copy[["b"]]) &&
            is.na(na_lgl[2L]) && is.na(na_lgl[4L]) && is.na(na_chr[1L]) && is.na(na_cplx[2L]) &&
            is.na(na_lst[["x"]]) && !is.na(na_lst_copy[["x"]]) && is.null(na_null) &&
            length(xt_null) == 0L &&
            identical(xt_int, c(30L, 10L, 20L)) &&
            identical(xt_dbl, c(2.5, 1.5)) &&
            identical(xt_lgl[1:2], c(1L, 0L)) && is.na(xt_lgl[3L]) &&
            identical(xt_chr[c(1L, 2L, 4L, 5L)], c(3L, 1L, 1L, 2L)) && is.na(xt_chr[3L]) &&
            identical(xt_raw, c(2L, 1L, 2L)) &&
            identical(xt_cplx[c(1L, 3L, 4L)], c(2L, 1L, 2L)) && is.na(xt_cplx[2L])

        # 2. S3 internal generic dispatch across ALL 29 `base::` structural primitives!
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

        length(w) <- 5L
        names(w) <- c("u", "v")
        dim(w) <- c(5L, 1L)
        dimnames(w) <- list("r", "c")
        levels(w) <- c("L1", "L2")
        is.na(w) <- 2L

        # Test `as.numeric.<cls>` fallback when `as.double.<cls>` is not defined
        w_num <- structure(1L, class = "num_only_s3")
        as.numeric.num_only_s3 <- function(x, ...) 3.25

        # Test `sort(x)` & `sort.default(x)` on a custom class defining only `xtfrm` and `[`!
        tok <- structure(c("low", "high", "mid"), weights = c(1L, 3L, 2L), class = "prio_tok")
        xtfrm.prio_tok <- function(x) attr(x, "weights")
        `[.prio_tok` <- function(x, i, ...) {
            raw <- unclass(x)
            wt <- attr(x, "weights")
            structure(raw[i], weights = wt[i], class = "prio_tok")
        }
        tok_asc <- sort(tok)
        tok_desc <- sort(tok, decreasing = TRUE)

        # Test incompatible `cbind` S3 methods warning + matrix fallback
        cbind.ic_a <- function(...) "a"
        cbind.ic_b <- function(...) "b"
        ic_warned <- FALSE
        ic_mat <- withCallingHandlers(
            cbind(structure(1:2, class = "ic_a"), structure(3:4, class = "ic_b")),
            warning = function(w) {
                ic_warned <<- grepl("Incompatible methods", conditionMessage(w))
                invokeRestart("muffleWarning")
            }
        )

        # 3. S4 internal generic dispatch on `length`, `length<-`, `names`, `is.na`, `is.na<-`, `xtfrm`, `sort`, `as.numeric`, `as.character`
        setClass("S4SeqBox", slots = c(vals = "numeric", nms = "character"),
                 prototype = list(vals = numeric(0), nms = character(0)))
        setMethod("length", "S4SeqBox", function(x) length(x@vals))
        setReplaceMethod("length", "S4SeqBox", function(x, value) {
            v <- x@vals
            length(v) <- value
            x@vals <- v
            x
        })
        setMethod("names", "S4SeqBox", function(x) x@nms)
        setReplaceMethod("names", "S4SeqBox", function(x, value) { x@nms <- value; x })
        setMethod("is.na", "S4SeqBox", function(x) is.na(x@vals))
        setReplaceMethod("is.na", "S4SeqBox", function(x, value) {
            v <- x@vals
            is.na(v) <- value
            x@vals <- v
            x
        })
        setMethod("xtfrm", "S4SeqBox", function(x) x@vals)
        setMethod("[", "S4SeqBox", function(x, i, j, ..., drop = TRUE) {
            new("S4SeqBox", vals = x@vals[i], nms = x@nms[i])
        })
        setMethod("as.double", "S4SeqBox", function(x) x@vals)
        setMethod("as.character", "S4SeqBox", function(x) as.character(x@vals))

        sb <- new("S4SeqBox", vals = c(30.0, 10.0, 20.0), nms = c("c", "a", "b"))
        sb_sorted <- sort(sb)
        length(sb) <- 4L
        is.na(sb) <- 1L
        names(sb) <- c("n1", "n2", "n3", "n4")

        ok_s3 <- length(w) == 77L && w$len_set == 5L &&
            identical(names(w), c("n1", "n2")) && identical(w$nm_set, c("u", "v")) &&
            identical(dim(w), c(3L, 1L)) && identical(w$dim_set, c(5L, 1L)) &&
            length(dimnames(w)) == 2L && length(w$dn_set) == 2L &&
            identical(w$lv_set, c("L1", "L2")) &&
            c(w, 1L) == "c_wrap29" &&
            identical(unlist(w), c(9L, 8L)) &&
            cbind(1L, w) == "cbind_wrap29" &&
            rbind(w, 2L) == "rbind_wrap29" &&
            rep(w, 2L) == "rep_wrap29" &&
            seq(w) == "seq_wrap29" &&
            unique(w) == "uniq_wrap29" &&
            identical(duplicated(w), c(FALSE, TRUE)) &&
            anyDuplicated(w) == 2L &&
            identical(is.na(w), c(FALSE, TRUE, FALSE)) && w$isna_set == 2L &&
            as.character(w) == "chr_wrap29" &&
            as.numeric(w) == 42.5 && as.double(w) == 42.5 &&
            as.integer(w) == 42L &&
            as.logical(w) &&
            identical(as.list(w), list(ok = 1L)) &&
            identical(as.matrix(w), matrix(99L, 1L, 1L)) &&
            identical(as.data.frame(w)$col, 7L) &&
            as.numeric(w_num) == 3.25 &&
            identical(unclass(tok_asc), structure(c("low", "mid", "high"), weights = c(1L, 2L, 3L))) &&
            identical(unclass(tok_desc), structure(c("high", "mid", "low"), weights = c(3L, 2L, 1L))) &&
            ic_warned && is.matrix(ic_mat)

        ok_s4 <- identical(sb_sorted@vals, c(10.0, 20.0, 30.0)) &&
            identical(sb_sorted@nms, c("a", "b", "c")) &&
            length(sb) == 4L &&
            identical(is.na(sb), c(TRUE, FALSE, FALSE, TRUE)) &&
            identical(names(sb), c("n1", "n2", "n3", "n4")) &&
            identical(as.numeric(sb_sorted), c(10.0, 20.0, 30.0)) &&
            identical(as.character(sb_sorted), c("10", "20", "30"))

        ok_builtins && ok_s3 && ok_s4
        "#,
    )?;

    // Exercise `AltRep` materialization paths in `length<-` and `is.na<-`
    let ok_ar = sess.eval_source(
        FileId::MIN,
        "ar_len <- .rook_constant_rep(5L, 3L); ar_na <- .rook_constant_rep(7L, 3L); length(ar_len) <- 4L; is.na(ar_na) <- 2L; length(ar_len) == 4L && is.na(ar_na[2L])",
    )?;
    ensure(
        ok_ar.value == RVal::scalar_bool(true),
        "AltRep resized and NA-assigned cleanly",
    )?;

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

/// Exhaustively covers remaining S4 MOP, ReferenceClass, group-generic `callNextMethod`,
/// `FastPlan` `$`, GC root marking, and internal-generic edge & error branches.
///
/// # Returns
/// `Ok(())` when every Phase 10 branch executes cleanly.
///
/// # Errors
/// Propagates unexpected evaluation or assertion failures.
#[test]
#[allow(clippy::too_many_lines)]
fn phase10_exhaustive_branch_and_edge_coverage() -> RookResult<()> {
    let (mut sess, _) = eval_true(
        r#"
        # 1. Primitive `callNextMethod()` re-entry across `+`, `sqrt`, `length`, `cbind`, `slot<-`, and `show`
        setClass("NumExt", contains = "numeric")
        setMethod("+", c("NumExt", "NumExt"), function(e1, e2) callNextMethod())
        setMethod("sqrt", "NumExt", function(x) callNextMethod())
        setMethod("length", "NumExt", function(x) callNextMethod())
        setMethod("cbind", "NumExt", function(...) callNextMethod())
        setMethod("show", "NumExt", function(object) {
            gc()
            callNextMethod()
        })
        setClass("SlotHook", slots = c(a = "numeric"))
        setReplaceMethod("slot", "SlotHook", function(object, name, value) callNextMethod())

        ne1 <- new("NumExt", c(4.0, 9.0))
        ne2 <- new("NumExt", c(1.0, 16.0))
        ne_plus <- as.numeric(ne1 + ne2)
        ne_sq <- as.numeric(sqrt(ne1))
        ne_len <- length(ne1)
        ne_cb <- cbind(ne1, ne2)
        show(ne1)
        show(123L)
        sh <- new("SlotHook", a = 1.0)
        slot(sh, "a") <- 7.5

        # 2. `is()` / `s4_inheritance_distance` on integer->numeric/vector, double->vector, and `oldClass`
        setOldClass("my_old_v")
        old_v <- structure(list(k = 1L), class = "my_old_v")
        ok_is <- is(1L, "numeric") && is(1L, "vector") && is(1.5, "vector") &&
            is(old_v, "oldClass") && length(is(1L)) >= 2L

        # 3. 0-arg S4 generic, generic without `...`, promoted `...`-only & `<2`-arg setter, `callGeneric()` 0-arg
        setGeneric("zero_gen", function() standardGeneric("zero_gen"))
        setMethod("zero_gen", character(0), function() 99L)
        z_out <- zero_gen()

        setGeneric("nodots_gen", function(x) standardGeneric("nodots_gen"))
        setMethod("nodots_gen", "numeric", function(x) x + 1.0)
        nd_out <- nodots_gen(5.0)

        dots_only_fn <- function(...) 1L
        setMethod("dots_only_fn", "numeric", function(...) 2L)
        `dots_set<-` <- function(...) NULL
        setMethod("dots_set<-", "SlotHook", function(x, value) x)
        ds_obj <- new("SlotHook", a = 3.0)
        dots_set(ds_obj) <- 9.0

        setClass("CgBox", slots = c(v = "numeric"))
        setMethod("Math", "CgBox", function(x) {
            if (x@v < 0) {
                x@v <- -x@v
                callGeneric()
            } else {
                x@v + 100.0
            }
        })
        cg_res <- sqrt(new("CgBox", v = -9.0))

        # 4. `default_s4_slot_value` across matrix, nested S4 with & without prototype, virtual slot, empty union, oldClass containment
        setClassUnion("EmptyUnion")
        setClassUnion("PairUnion", c("SlotHook", "numeric"))
        setClassUnion("PairUnion", c("SlotHook", "numeric"))
        setClass("VirtSlotCls", contains = "VIRTUAL")
        setClass("InnerProto", slots = c(p = "numeric", q = "integer"), prototype = prototype(10, p = 4.5, 20))
        setClass("SubOldS4", slots = c(extra = "numeric"), contains = "my_old_v")
        setClass("ExplicitDataNum", slots = c(.Data = "numeric"), contains = "numeric", prototype = 42.0)
        setClass("RepListCls",
                 representation = list("SlotHook", m = "matrix", ip = "InnerProto", vs = "VirtSlotCls", eu = "EmptyUnion"),
                 slots = structure(c("SlotHook", "character"), names = c("", "lbl")),
                 prototype = list(1L, lbl = "ok"))
        rl_inst <- new("RepListCls")
        edn_inst <- new("ExplicitDataNum")
        so_inst <- new("SubOldS4", extra = 2.0)

        # 5. `validObject` edge cases: non-S4, NULL slots (`ANY`, `NULL`, virtual, unregistered, concrete),
        #    `complete = TRUE` (valid & invalid inner), empty character / non-TRUE validity returns, removed class
        setClass("NullChecks", slots = c(
            any_s = "ANY",
            null_s = "NULL",
            virt_s = "VirtSlotCls",
            unreg_s = "UnregisteredSlotType",
            conc_s = "SlotHook"
        ))
        nc_ok <- new("NullChecks", conc_s = new("SlotHook", a = 1.0))
        vo_non_s4 <- validObject(42L)
        vo_complete_ok <- validObject(nc_ok, test = TRUE, complete = TRUE)

        setClass("EmptyChrValid", slots = c(v = "numeric"), validity = function(object) {
            if (object@v < 0) character(0) else if (object@v == 0) FALSE else TRUE
        })
        ecv1 <- new("EmptyChrValid", v = 1.0)
        ecv1@v <- -1.0
        vo_empty_chr <- validObject(ecv1, test = TRUE)
        ecv1@v <- 0.0
        vo_false_ret <- validObject(ecv1, test = TRUE)

        # Force GC while `EmptyChrValid` (with `validity = Some(...)`) is registered!
        invisible(gc())

        setClass("EphemeralS4", slots = c(v = "numeric"))
        eph <- new("EphemeralS4", v = 1.0)
        removed_eph <- removeClass("EphemeralS4")
        vo_removed <- validObject(eph)

        # 6. `initialize` with named `.Object`, unrelated S4 positional arg, non-matching `.Data` positional arg
        init_named <- initialize(.Object = new("SlotHook", a = 2.0), a = 8.0)
        init_unrelated <- new("SlotHook", new("CgBox", v = 1.0), a = 6.0)
        init_bad_pos_data <- new("ExplicitDataNum", "not_numeric")

        # 7. `setAs` without `replace`, `as()` strict/non-strict, base->base, S4->base `.Data`, `canCoerce`
        setClass("FromOnly", slots = c(v = "numeric"))
        setClass("ToOnly", slots = c(w = "numeric"))
        setAs("FromOnly", "ToOnly", function(from) new("ToOnly", w = from@v * 2.0))
        as_to <- as(new("FromOnly", v = 3.0), "ToOnly")
        as_same <- as(as_to, "ToOnly")
        as_nonstrict <- as(1L, "numeric", strict = FALSE)
        as_strict_base <- as(1L, "numeric", strict = TRUE)
        as_data_proj <- as(new("NumExt", c(2.5, 3.5)), "numeric")
        cc_virt <- canCoerce(new("FromOnly", v = 1.0), "VirtSlotCls")
        cc_base <- canCoerce("123", "integer")
        cc_false <- canCoerce(new("FromOnly", v = 1.0), "CgBox")

        # 8. Introspection & removal edge cases (`getClass`, `getClassDef`, `showMethods`, `selectMethod`, `findMethod`, `getMethod`, `hasMethod`, `existsMethod`, `removeGeneric`, `removeMethod`)
        gc_virt <- getClass("VIRTUAL")
        gc_num <- getClass("numeric")
        gcd_miss <- getClassDef("NoSuchClassXYZ")
        is_virt_rep <- isVirtualClass(gc_virt)

        setGeneric("empty_gen", function(x) standardGeneric("empty_gen"))
        hm_empty <- hasMethod("empty_gen")
        em_empty <- existsMethod("empty_gen")
        hm_nogen <- hasMethod("no_such_gen_xyz", "numeric")
        fm_nogen <- findMethod("no_such_gen_xyz", "numeric")
        gm_nogen_opt <- getMethod("no_such_gen_xyz", "numeric", optional = TRUE)
        fm_unmatched <- findMethod("nodots_gen", "character")
        gm_unmatched_opt <- getMethod("nodots_gen", "character", optional = TRUE)
        sm_unmatched_opt <- selectMethod("nodots_gen", "character", optional = TRUE)

        prom_fn <- function(x) x + 10L
        setGeneric("prom_fn")
        sm_default_fb <- selectMethod("prom_fn", "integer")
        sm_lines_all <- showMethods(printTo = FALSE)
        sm_lines_cls <- showMethods(classes = "NumExt", printTo = FALSE)
        sm_lines_empty <- showMethods("empty_gen", printTo = TRUE)

        rm_m_nogen <- removeMethod("no_such_gen_xyz", "numeric")
        rm_m_nosig <- removeMethod("nodots_gen", "character")
        rm_g_prom <- removeGeneric("prom_fn")
        rm_g_expl <- removeGeneric("empty_gen")
        rm_g_miss <- removeGeneric("no_such_gen_xyz")
        rm_c_miss <- removeClass("NoSuchClassXYZ")

        # 9. S3-in-S4 internal generic (`length` on `setOldClass`), `sort(..., na.last = TRUE)` via `xtfrm`,
        #    unhooked S3/S4 fallbacks (`cbind`, `sort`, `length<-` on unmaterialized CompactSeq, `is.na<-` edge cases)
        setMethod("length", "my_old_v", function(x) callNextMethod() + 54L)
        len_old_s4 <- length(old_v)

         plain_s3 <- structure(c(3L, 1L, 2L), class = "plain_unhooked_s3")
        sorted_plain_s3 <- sort(plain_s3)
        cb_plain_s3 <- cbind(plain_s3, 1:3)

        tok_na <- structure(c("b", "a", "c"), weights = c(2L, NA_integer_, 1L), class = "prio_tok")
        xtfrm.prio_tok <- function(x) attr(x, "weights")
        `[.prio_tok` <- function(x, i, ...) structure(unclass(x)[i], weights = attr(x, "weights")[i], class = "prio_tok")
        tok_na_sorted <- sort(tok_na, na.last = TRUE)

        raw_seq <- 1:5
        length(raw_seq) <- 3L
        ul_list <- list(1L, 2L)
        ul_list2 <- ul_list
        length(ul_list) <- 3L

        empty_iv <- integer(0)
        is.na(empty_iv) <- TRUE
        some_iv <- c(10L, 20L)
        is.na(some_iv) <- logical(0)
        is.na(some_iv) <- c("no_such_name", NA_character_)
        named_iv <- c(a = 10L, b = 20L)
        is.na(named_iv) <- c("missing_key", NA_character_, "b")
        is.na(some_iv) <- c(0L, 99L, NA_integer_)

        # 10. ReferenceClasses: FastPlan `$`, direct `` `$<-` ``, custom `$<-` S4 method on RefClass,
        #     `show(ref_inst)`, diamond inheritance (`visited` dedup), active-binding `$lock`, `$methods(list(...))`,
        #     empty-field RefClass `$fields()`, `slotNames(123L)`
        EmptyRef <- setRefClass("EmptyRef")
        er_fields <- EmptyRef$fields()
        er_help_topic <- EmptyRef$help("new")

        DiamTop <- setRefClass("DiamTop", fields = c("v"), methods = list(
            bump = function() { v <<- v + 1L; v }
        ))
        DiamL <- setRefClass("DiamL", contains = "DiamTop")
        DiamR <- setRefClass("DiamR", contains = "DiamTop", methods = list(
             step = function() callSuper()
        ))
        DiamBot <- setRefClass("DiamBot", contains = c("DiamL", "DiamR"), methods = list(
            bump = function() callSuper() + 10L
        ))
        DiamTop$methods(list(extra_top = function() 77L))
        db <- DiamBot$new(v = 5L)
        db_bump <- db$bump()
        db_extra <- db$extra_top()
        fp_ref_dollar <- (function(o) o$v)(db)
        `$<-`(db, "v", 42L)
        show(db)

        ActLockRef <- setRefClass("ActLockRef", fields = list(
            raw_v = "numeric",
            act_v = function(val) {
                if (missing(val)) raw_v else { raw_v <<- val; raw_v }
            }
        ))
        ActLockRef$lock("act_v")
        alr <- ActLockRef$new(raw_v = 3.0)

        CustomDollarRef <- setRefClass("CustomDollarRef", fields = list(x = "numeric"))
        setReplaceMethod("$", "CustomDollarRef", function(x, name, value) {
            x$field(name, value * 10.0)
            x
        })
        cdr <- CustomDollarRef$new(x = 1.0)
        cdr$x <- 4.0

        sn_non_chr <- slotNames(123L)

        identical(ne_plus, c(5.0, 25.0)) &&
            identical(ne_sq, c(2.0, 3.0)) &&
            ne_len == 2L && is.matrix(ne_cb) && sh@a == 7.5 &&
            ok_is && z_out == 99L && nd_out == 6.0 && cg_res == 109.0 &&
            is.matrix(rl_inst@m) && rl_inst@ip@p == 4.5 && edn_inst@.Data == 42.0 && so_inst@extra == 2.0 &&
            vo_non_s4 && isTRUE(vo_complete_ok) &&
            length(vo_empty_chr) == 1L && length(vo_false_ret) == 1L &&
            removed_eph && vo_removed &&
            init_named@a == 8.0 && init_unrelated@a == 6.0 &&
            as_to@w == 6.0 && as_same@w == 6.0 && as_nonstrict == 1L && as_strict_base == 1.0 &&
            identical(as_data_proj, c(2.5, 3.5)) && !cc_virt && cc_base && !cc_false &&
            is_virt_rep && is.null(gcd_miss) &&
            hm_empty && !em_empty && !hm_nogen && length(fm_nogen) == 0L && is.null(gm_nogen_opt) &&
            length(fm_unmatched) == 0L && is.null(gm_unmatched_opt) && is.null(sm_unmatched_opt) &&
            is.function(sm_default_fb) && length(sm_lines_all) > 0L && length(sm_lines_cls) > 0L &&
            length(sm_lines_empty) >= 1L &&
            !rm_m_nogen && !rm_m_nosig && rm_g_prom && rm_g_expl && !rm_g_miss && !rm_c_miss &&
            len_old_s4 == 55L && length(sorted_plain_s3) == 3L && is.matrix(cb_plain_s3) &&
            length(tok_na_sorted) == 3L && length(raw_seq) == 3L && length(ul_list) == 3L && length(ul_list2) == 2L &&
            is.na(named_iv[["b"]]) &&
            length(er_fields) == 0L && nchar(er_help_topic) > 0L &&
            db_bump == 16L && db_extra == 77L && fp_ref_dollar == 6L && db$v == 42L &&
            alr$act_v == 3.0 && cdr$field("x") == 40.0 && length(sn_non_chr) == 0L
        "#,
    )?;

    // Also test invalid `validObject(..., complete = TRUE)` with tampered inner S4 slot & removed-class `initialize`
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        bad_inner <- new("EmptyChrValid", v = 1.0)
        bad_inner@v <- -5.0
        setClass("OuterHolder", slots = c(inner = "EmptyChrValid"))
        oh <- new("OuterHolder", inner = new("EmptyChrValid", v = 1.0))
        oh@inner <- bad_inner
        stopifnot(is.character(validObject(oh, test = TRUE, complete = TRUE)))
        "#,
    )?;

    let sess_err_cases: &[(&str, &str)] = &[
        // Binary/unary/group/cbind unmatched S4 errors
        ("new('SlotHook', a = 1) + 1", ""),
        ("1 + new('SlotHook', a = 1)", ""),
        ("-new('SlotHook', a = 1)", ""),
        ("sqrt(new('SlotHook', a = 1))", ""),
        ("as.numeric(new('SlotHook', a = 1))", ""),
        ("cbind(new('SlotHook', a = 1), 1)", ""),
        // `length<-` additional error branches (`Inf`, non-zero `NULL`)
        ("x <- 1:3; length(x) <- Inf", "cannot be NA/NaN or negative"),
        ("x <- NULL; length(x) <- 2L", "invalid first argument"),
        // `initialize`, `callGeneric`, `as`, `as<-`, `getClass`, `getMethod`, `selectMethod`, `setOldClass` errors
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
        // ReferenceClasses internal bridge & validation errors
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
    ];
    for &(src, expected_sub) in sess_err_cases {
        match sess.eval_source(FileId::MIN, src) {
            Ok(out) => {
                return Err(rook_error::RookError::ToolQualityGate {
                    tool: "ensure",
                    message: format!("expected error for `{src}`, got {:?}", out.value),
                });
            }
            Err(e) => {
                let msg = e.to_string();
                ensure(
                    msg.contains(expected_sub),
                    &format!("expected `{expected_sub}` in `{msg}` for `{src}`"),
                )?;
            }
        }
    }
    Ok(())
}

/// Covers remaining error-propagation (`?`) regions, GC coercion roots, temporary-list
/// single-owner mutations, and diamond/builtin/active-binding ReferenceClass paths.
///
/// # Returns
/// `Ok(())` when every remaining Phase 10 line, branch, and region executes cleanly.
///
/// # Errors
/// Propagates unexpected evaluation or assertion failures.
#[test]
#[allow(clippy::too_many_lines)]
fn phase10_exhaustive_region_and_error_propagation_coverage() -> RookResult<()> {
    // Direct `Vm` method error guards on non-RefClass receivers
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

    let (mut sess, _) = eval_true(
        r#"
        # 1. Self-referential union fallback, 2-level primitive S4 chain, `"ANY"` primitive ignore,
        #    `"missing"` second arg `callNextMethod()`, and non-`.Data` S4 `callNextMethod()`
        setClassUnion("SelfUnion", "SelfUnion")
        setClass("HasSelfUnion", slots = c(u = "SelfUnion"))
        hsu <- new("HasSelfUnion")

        setClass("NumBase", contains = "numeric")
        setClass("NumMid", contains = "NumBase")
        setMethod("+", c("NumBase", "NumBase"), function(e1, e2) callNextMethod())
        setMethod("+", c("NumMid", "NumMid"), function(e1, e2) callNextMethod())
        nm_sum <- as.numeric(new("NumMid", 3.0) + new("NumMid", 4.0))

        # Group-depth tie-break: same total distance on `Arith` (depth 1) vs `Ops` (depth 2)
        setClass("TieGrp", slots = c(v = "numeric"))
        setMethod("Ops", c("TieGrp", "TieGrp"), function(e1, e2) 222L)
        setMethod("Arith", c("TieGrp", "TieGrp"), function(e1, e2) 111L)
        tg_win <- new("TieGrp", v = 1.0) + new("TieGrp", v = 2.0)
        sm_grp_plus <- selectMethod("+", c("TieGrp", "TieGrp"))

        setClass("PlainS4", slots = c(a = "numeric"))
        setMethod("is.nan", "ANY", function(x) TRUE)
        setMethod("xtfrm", "ANY", function(x) 1L)
        ps4 <- new("PlainS4", a = 2.0)

        setMethod("[", "NumBase", function(x, i, j, ..., drop = TRUE) callNextMethod())
        nb_all <- as.numeric(new("NumBase", c(10.0, 20.0))[])

        setGeneric("miss_chain", function(x, y) standardGeneric("miss_chain"))
        setMethod("miss_chain", c("numeric", "ANY"), function(x, y) 70L)
        setMethod("miss_chain", c("NumBase", "missing"), function(x, y) callNextMethod())
        mc_out <- miss_chain(new("NumBase", 1.0))

        # Non-`.Data` S4 calling `callNextMethod()` on `isS4` / `length`
        setMethod("length", "PlainS4", function(x) callNextMethod())
        len_ps4 <- length(ps4)

        # 2. Single-owner temporary `list(...)` in `length<-` & `is.na<-`, negative index in `is.na<-`,
        #    builtin `cbind` S3 method (`cbind.b_s3 <- c`)
        tmp_l1 <- `length<-`(list(1L, 2L), 4L)
        tmp_l2 <- `is.na<-`(list(1L, 2L), 1L)
        neg_iv <- c(10L, 20L)
        is.na(neg_iv) <- -2L
        cbind.b_s3 <- c
        cb_builtin_s3 <- cbind(structure(5L, class = "b_s3"))

        # 3. `initialize` with named non-`.Object` at idx 0, `prototype` unnamed/NULL, `setGeneric` re-def,
        #    `setReplaceMethod("foo<-", ...)`, empty-named `signature`, `selectMethod` `useInherited = FALSE` & 1-arg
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
        ra_obj <- new("PlainS4", a = 1.0)
        rep_alr(ra_obj) <- 12.0

        sm_no_inh <- selectMethod("redef_g", "numeric", useInherited = FALSE)
        sm_no_sig <- selectMethod("redef_g", optional = TRUE)
        sm_empty_print <- showMethods("no_such_generic_at_all", printTo = TRUE)

        # `callGeneric()` fallback to `Builtin` when generic is `"$"`
        setClass("DollarCg", slots = c(v = "list"))
        setMethod("$", "DollarCg", function(x, name) {
            if (name == "wrap") callGeneric(x@v, "inner") else "other"
        })
        dcg_out <- new("DollarCg", v = list(inner = 42L))$wrap

        # 4. `setAs` with & without `replace` followed by `gc()` (exercising `seed_gc_roots` coercion loop!)
        setClass("GcFrom", slots = c(v = "numeric"))
        setClass("GcTo", slots = c(w = "numeric"))
        setAs("GcFrom", "GcTo",
              function(from) new("GcTo", w = from@v),
              replace = function(from, value) { from@v <- value@w; from })
        setAs("PlainS4", "GcTo", function(from) new("GcTo", w = from@a))
        invisible(gc())

        # 5. ReferenceClasses: `contains = "envRefClass"`, empty/blank `fields`, builtin method + custom `show`,
        #    `$copy()` with regular S4 field, `print(ref_inst)`, string-literal `ref$"v" <- ...`
        EnvSupRef <- setRefClass("EnvSupRef", contains = "envRefClass", methods = list(
            try_sup = function() callSuper()
        ))
        es_ref <- EnvSupRef$new()

        EmptyNmRef1 <- setRefClass("EmptyNmRef1", fields = structure(c("numeric", NA_character_), names = c("", "b")))
        EmptyNmRef2 <- setRefClass("EmptyNmRef2", fields = structure("numeric", names = ""))
        BlankChrRef <- setRefClass("BlankChrRef", fields = c("a", ""))

        BuiltinShowRef <- setRefClass("BuiltinShowRef",
            fields = list(s4f = "PlainS4", v = "integer"),
            methods = list(
                id = identity,
                show = function() cat("BuiltinShowRef:", v, "\n")
            )
        )
        bsr <- BuiltinShowRef$new(s4f = new("PlainS4", a = 5.0), v = 10L)
        bsr$"v" <- 25L
        print(bsr)
        bsr_cp <- bsr$copy()

        StdPrintRef <- setRefClass("StdPrintRef", fields = list(k = "integer"))
        spr <- StdPrintRef$new(k = 7L)
        print(spr)

        is.null(hsu@u) && nm_sum == 7.0 && tg_win == 111L && is.function(sm_grp_plus) &&
            identical(nb_all, c(10.0, 20.0)) &&
            mc_out == 70L && len_ps4 == 1L &&
            length(tmp_l1) == 4L && is.na(tmp_l2[[1L]]) && identical(neg_iv, c(10L, 20L)) &&
            identical(cb_builtin_s3, 5L) &&
            init_idx0@a == 9.0 && ra_obj@a == 12.0 &&
            is.function(sm_no_inh) && is.null(sm_no_sig) && length(sm_empty_print) == 0L &&
            dcg_out == 42L &&
            bsr$id(99L) == 99L && bsr$v == 25L && bsr_cp$s4f@a == 5.0
        "#,
    )?;

    // Set up error-throwing S4 / S3 / ReferenceClass fixtures in `sess`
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
        cbind.ic1 <- function(...) "1"
        cbind.ic2 <- function(...) "2"
        xtfrm.err_xt_s3 <- function(x) stop("xt_s3_boom")
        xtfrm.bad_ord_s3 <- function(x) list(1L, 2L)

        setClass("ThrowValidInner", slots = c(v = "numeric"), validity = function(object) {
            if (object@v < 0) stop("valid_closure_boom") else TRUE
        })
        setClass("ThrowValidOuter", slots = c(inner = "ThrowValidInner"))
        tvi <- new("ThrowValidInner", v = 1.0)
        tvi@v <- -1.0
        tvo <- new("ThrowValidOuter", inner = new("ThrowValidInner", v = 1.0))
        tvo@inner <- tvi

        setClass("InitThrowS4", slots = c(a = "numeric"))
        setMethod("initialize", "InitThrowS4", function(.Object, ...) stop("init_s4_boom"))

        setGeneric("dots_boom_g", function(x, ...) standardGeneric("dots_boom_g"))
        setMethod("dots_boom_g", "numeric", function(x, ...) x)

        setClass("PosSup", slots = c(v = "numeric"))
        setClass("PosSub", contains = "PosSup", validity = function(object) {
            if (object@v > 0) TRUE else "must be positive"
        })
        setAs("GcFrom", "ErrS4",
              function(from) new("ErrS4", a = 1.0),
              replace = function(from, value) stop("replace_as_boom"))

        ErrActRef <- setRefClass("ErrActRef", fields = list(
            bad = function(v) stop("act_getter_boom")
        ))
        ear <- ErrActRef$new()

        InitReqRef <- setRefClass("InitReqRef", fields = c("req"), methods = list(
            initialize = function(req) {
                if (missing(req)) stop("need_req_boom")
                .self$req <- req
            }
        ))
        irr <- InitReqRef$new(req = 1L)
        OuterCopyRef <- setRefClass("OuterCopyRef", fields = c("child"))
        ocr <- OuterCopyRef$new(child = irr)

        SubCallSupInit <- setRefClass("SubCallSupInit", contains = "StdPrintRef", methods = list(
            initialize = function(...) callSuper(...)
        ))

        DTop2 <- setRefClass("DTop2", fields = c("v"))
        DL2 <- setRefClass("DL2", contains = "DTop2")
        DR2 <- setRefClass("DR2", contains = "DTop2")
        DBot2 <- setRefClass("DBot2", contains = c("DL2", "DR2"), methods = list(
            miss_sup = function() callSuper()
        ))
        db2 <- DBot2$new(v = 1L)

        setClass("FakeXDataS4", slots = c(.xData = "environment"))
        fxd <- new("FakeXDataS4", .xData = new.env())
        "#,
    )?;

    let err_cases: &[(&str, &str)] = &[
        // `builtins.rs`, `builtins_ext.rs`, `fast_plan.rs`, `oop.rs`, `vm.rs` `?` propagation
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
        (
            "eval(call('<-', call('$', quote(bsr), new.env()), 1L))",
            "cannot coerce",
        ),
        ("eval(call('<-', call('$', quote(bsr)), 1L))", "not a field"),
        // `s4_mop.rs` internal generics, `sort`, `length<-`, `is.na<-` errors
        ("`$<-`(bsr, 'no_field', 1L)", "not a field"),
        ("sort(structure(1:2, class = 'err_xt_s3'))", "xt_s3_boom"),
        (
            "sort(structure(1:2, class = 'err_xt_s3'), decreasing = NA)",
            "",
        ),
        ("sort(structure(1:2, class = 'bad_ord_s3'))", ""),
        ("x <- 1:3; length(x) <- new.env()", "cannot coerce"),
        (
            "withCallingHandlers({ x <- 1:3; length(x) <- 'abc' }, warning = function(w) stop(conditionMessage(w)))",
            "NAs introduced",
        ),
        ("x <- 1:3; length(x) <- 1e30", "too large"),
        ("x <- 1:3; is.na(x) <- new.env()", "cannot coerce"),
        (
            "withCallingHandlers({ x <- 1:3; is.na(x) <- 1+2i }, warning = function(w) stop(conditionMessage(w)))",
            "imaginary parts",
        ),
        // `validObject`, `new`, `dots`, `is`, `canCoerce`, `setClass`, `setClassUnion`, `setValidity`, `setMethod`
        ("validObject(tvi)", "valid_closure_boom"),
        ("validObject(tvo, complete = TRUE)", "valid_closure_boom"),
        ("validObject(ps4, test = NA)", ""),
        ("validObject(ps4, FALSE, complete = NA)", ""),
        ("new('InitThrowS4')", "init_s4_boom"),
        ("new()", "missing 'Class'"),
        ("dots_boom_g(1.0, stop('dots_arg_boom'))", "dots_arg_boom"),
        ("is(1L, new.env())", "cannot coerce"),
        ("canCoerce(1L, new.env())", "cannot coerce"),
        ("setClass()", "missing 'Class'"),
        (
            "setClass('BadRep1', representation = list(a = new.env()))",
            "cannot coerce",
        ),
        (
            "setClass('BadVal1', slots = c(a = 'numeric'), validity = 123L)",
            "",
        ),
        (
            "setClass('BadSeal1', slots = c(a = 'numeric'), sealed = NA)",
            "",
        ),
        ("setClassUnion()", "missing 'name'"),
        ("setClassUnion('BadU1', new.env())", "cannot coerce"),
        ("setValidity()", "missing 'Class'"),
        ("setValidity('PlainS4', 123L)", ""),
        (
            "setReplaceMethod('rep_alr', signature = 'PlainS4')",
            "missing 'definition'",
        ),
        ("setMethod('redef_g', 'numeric', 123L)", ""),
        (
            "setMethod('redef_g', new.env(), function(x) x)",
            "cannot coerce",
        ),
        // `setAs`, `as`, `as<-`, `extends`, introspection, `setOldClass`
        ("setAs()", "missing 'from'"),
        ("setAs('GcFrom')", "missing 'to'"),
        ("setAs('GcFrom', 'GcTo', 123L)", ""),
        (
            "setAs('GcFrom', 'GcTo', function(from) from, replace = 123L)",
            "",
        ),
        ("as(1L)", "missing 'Class'"),
        ("as(1L, 'numeric', strict = NA)", ""),
        ("as(new('PosSup', v = -2.0), 'PosSub')", "must be positive"),
        (
            "x <- new('PosSub', v = 2.0); as(x, new.env()) <- 1L",
            "cannot coerce",
        ),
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
        ("extends('numeric', new.env())", "cannot coerce"),
        ("getClass()", "missing 'Class'"),
        ("getClass('numeric', .Force = NA)", ""),
        ("getMethod()", "missing 'f'"),
        ("getMethod('redef_g', new.env())", "cannot coerce"),
        ("getMethod('redef_g', 'numeric', optional = NA)", ""),
        ("selectMethod('redef_g', 'numeric', useInherited = NA)", ""),
        ("showMethods(new.env())", "cannot coerce"),
        ("showMethods(classes = new.env())", "cannot coerce"),
        ("showMethods(printTo = NA)", ""),
        ("removeClass()", "missing 'Class'"),
        ("removeMethod('redef_g', new.env())", "cannot coerce"),
        ("setOldClass(new.env())", "cannot coerce"),
        (
            "setOldClass('bad_s4_old', S4Class = new.env())",
            "cannot coerce",
        ),
        // `setRefClass` & `ReferenceClasses` instance/superclass error paths
        ("setRefClass()", "missing 'Class'"),
        (
            "setRefClass('BadCont1', contains = new.env())",
            "cannot coerce",
        ),
        (
            "setRefClass('BadFld1', fields = list(a = new.env()))",
            "cannot coerce",
        ),
        (
            "setRefClass('BadFld2', fields = new.env())",
            "cannot coerce",
        ),
        ("StdPrintRef$lock(new.env())", "cannot coerce"),
        ("StdPrintRef$accessors(new.env())", "cannot coerce"),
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
        ("irr$copy(NA)", ""),
        ("ocr$copy()", "need_req_boom"),
        ("spr$field('no_f', 1L)", "not a field"),
        ("spr$initFields(123L)", "unnamed arguments"),
        ("spr$initFields(k = 'not_int')", "invalid replacement"),
        ("SubCallSupInit$new(123L)", "unnamed arguments"),
        ("es_ref$no_such_m", "not a valid field"),
        ("es_ref$try_sup()", "no superclass method"),
        ("db2$no_such_diamond_m", "not a valid field"),
        ("db2$miss_sup()", "no superclass method"),
    ];
    for &(src, expected_sub) in err_cases {
        match sess.eval_source(FileId::MIN, src) {
            Ok(out) => {
                return Err(rook_error::RookError::ToolQualityGate {
                    tool: "ensure",
                    message: format!("expected error for `{src}`, got {:?}", out.value),
                });
            }
            Err(e) => {
                let msg = e.to_string();
                ensure(
                    msg.contains(expected_sub),
                    &format!("expected `{expected_sub}` in `{msg}` for `{src}`"),
                )?;
            }
        }
    }
    Ok(())
}
