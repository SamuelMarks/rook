// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `S3DispatchEpoch`, `S4DispatchEpoch`, `ClassSignatureId`, 4-way `S3CallSitePic` / `PicTable`,
//! `extract_simple_s3_generic_name`, `extract_s4_generic_name`, and runtime cache invalidation tests.

use super::assert_in_session_errs;
use rook_core::{FileId, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::fast_plan::BaseGuardEpoch;
use rook_eval::oop::{
    ClassSignatureId, MAX_S3_CACHE_SLOTS, PicGenericKind, PicTable, S3CallSitePic, S3DispatchEpoch,
    S3PicEntry, S4DispatchEpoch, S4MethodDef, extract_s4_generic_name,
    extract_simple_s3_generic_name, implicit_unclassed_s3_class, is_s3_dotted_binding,
    single_explicit_s3_class,
};
use rook_eval::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, ListBox, RAttrs, RVal, S4Box, VecBox,
};
use rook_eval::vm::Vm;
use rook_rt::{CompactSeqDesc, RefCountWord};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Verifies `implicit_unclassed_s3_class` and `single_explicit_s3_class` across all `RVal` shapes.
///
/// # Returns
/// `Ok(())` when all implicit and single-explicit S3 class classifications pass.
///
/// # Errors
/// Propagates [`CompactSeqDesc`] or assertion failures.
fn verify_implicit_and_single_explicit_s3_classifiers() -> RookResult<()> {
    let seq_desc = CompactSeqDesc::colon(1, 3)?;
    let s4_val = RVal::S4(Rc::new(S4Box {
        class_name: "S4Pt".to_owned(),
        slots: BTreeMap::new(),
    }));
    let classed_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(vec!["scaled_vec".to_owned()]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    let multi_cls_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(vec!["child_c".to_owned(), "parent_c".to_owned()]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    let empty_cls_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(Vec::new()),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    let dim_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE; 4]),
        attrs: RAttrs {
            dim: Some(vec![2, 2]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));

    ensure(
        implicit_unclassed_s3_class(&s4_val).is_none()
            && implicit_unclassed_s3_class(&classed_dbl).is_none()
            && implicit_unclassed_s3_class(&dim_dbl).is_none()
            && implicit_unclassed_s3_class(&empty_cls_dbl) == Some("numeric")
            && single_explicit_s3_class(&s4_val).is_none()
            && single_explicit_s3_class(&RVal::Null).is_none()
            && single_explicit_s3_class(&RVal::scalar_dbl(RDouble::ONE)).is_none()
            && single_explicit_s3_class(&empty_cls_dbl).is_none()
            && single_explicit_s3_class(&multi_cls_dbl).is_none()
            && single_explicit_s3_class(&classed_dbl) == Some("scaled_vec"),
        "implicit_unclassed_s3_class and single_explicit_s3_class branches",
    )?;
    verify_implicit_unclassed_s3_table(seq_desc)
}

/// Verifies every unclassed [`RVal`] variant against `implicit_unclassed_s3_class`.
///
/// # Arguments
/// * `seq_desc` - Sample [`CompactSeqDesc`] for `CompactSeq` checks.
///
/// # Returns
/// `Ok(())` when all 17 unclassed `RVal` types classify to their expected S3 class name.
///
/// # Errors
/// Propagates assertion failures.
fn verify_implicit_unclassed_s3_table(seq_desc: CompactSeqDesc) -> RookResult<()> {
    for (v, expected_cls) in [
        (RVal::Null, "NULL"),
        (RVal::scalar_dbl(RDouble::ONE), "numeric"),
        (RVal::raw_vec(vec![1]), "raw"),
        (RVal::scalar_bool(true), "logical"),
        (RVal::scalar_int(RInteger::ONE), "integer"),
        (
            RVal::scalar_cplx(RComplex::new(RDouble::ONE, RDouble::ZERO)),
            "complex",
        ),
        (RVal::scalar_str("hi"), "character"),
        (
            RVal::CompactSeq(
                seq_desc,
                CompactSeqMode::Integer,
                Rc::new(RAttrs::default()),
            ),
            "integer",
        ),
        (
            RVal::CompactSeq(seq_desc, CompactSeqMode::Double, Rc::new(RAttrs::default())),
            "numeric",
        ),
        (
            RVal::List(Rc::new(ListBox {
                elems: Vec::new(),
                is_pairlist: false,
                is_expr_vec: true,
                attrs: RAttrs::default(),
            })),
            "expression",
        ),
        (
            RVal::List(Rc::new(ListBox {
                elems: Vec::new(),
                is_pairlist: true,
                is_expr_vec: false,
                attrs: RAttrs::default(),
            })),
            "pairlist",
        ),
        (RVal::list_with_names(Vec::new(), None), "list"),
        (
            RVal::make_call(RVal::Symbol("f".to_owned()), Vec::new()),
            "call",
        ),
        (RVal::Symbol("x".to_owned()), "name"),
        (RVal::MissingArg, "name"),
        (RVal::Builtin("sum".to_owned()), "function"),
        (RVal::Env(Vm::GLOBAL_ENV), "environment"),
    ] {
        ensure(
            implicit_unclassed_s3_class(&v) == Some(expected_cls),
            expected_cls,
        )?;
    }
    Ok(())
}

/// Verifies `S3DispatchEpoch`, `is_s3_dotted_binding`, and `extract_simple_s3_generic_name` arms.
///
/// # Returns
/// `Ok(())` when all S3 epoch and generic classifier arms pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn s3_dispatch_cache_epoch_and_classifiers_cover_all_branches() -> RookResult<()> {
    let mut epoch = S3DispatchEpoch::default();
    ensure(
        epoch == S3DispatchEpoch::INITIAL && epoch.raw() == 0,
        "initial S3 epoch",
    )?;
    epoch.bump();
    ensure(
        epoch == S3DispatchEpoch::from_raw(1) && epoch.raw() == 1,
        "bumped S3 epoch",
    )?;
    ensure(
        is_s3_dotted_binding("norm_l2.default") && !is_s3_dotted_binding("plain_fn"),
        "dotted vs non-dotted S3 binding",
    )?;
    for internal in [".Generic", ".Method", ".Class", ".Environment", "..."] {
        ensure(!is_s3_dotted_binding(internal), "internal dotted slot")?;
    }

    verify_implicit_and_single_explicit_s3_classifiers()?;

    let ok_cl = ClosureVal::new(
        1,
        vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        }],
        RVal::make_call(
            RVal::Symbol("UseMethod".to_owned()),
            vec![(None, RVal::scalar_str("norm_l2"))],
        ),
        Vm::GLOBAL_ENV,
        BaseGuardEpoch::INITIAL,
    );
    ensure(
        implicit_unclassed_s3_class(&RVal::Closure(Rc::new(ok_cl.clone()))) == Some("function")
            && extract_simple_s3_generic_name(&ok_cl) == Some("norm_l2"),
        "closure implicit class and valid 1-arg S3 generic",
    )?;
    verify_bad_simple_s3_generics(ok_cl)
}

/// Verifies that `extract_simple_s3_generic_name` rejects all 9 non-simple S3 generic shapes.
///
/// # Arguments
/// * `ok_cl` - Baseline valid 1-arg S3 generic [`ClosureVal`].
///
/// # Returns
/// `Ok(())` when all non-conforming S3 generic closures return `None`.
///
/// # Errors
/// Propagates assertion failures.
fn verify_bad_simple_s3_generics(ok_cl: ClosureVal) -> RookResult<()> {
    let mk = |id, params, body, env_id| {
        ClosureVal::new(id, params, body, env_id, BaseGuardEpoch::INITIAL)
    };
    let bad_generics = [
        mk(2, ok_cl.params.clone(), ok_cl.body.clone(), 99),
        mk(3, Vec::new(), ok_cl.body.clone(), Vm::GLOBAL_ENV),
        mk(
            4,
            vec![FormalSpec {
                name: "...".to_owned(),
                default_expr: None,
                is_dots: true,
            }],
            ok_cl.body.clone(),
            Vm::GLOBAL_ENV,
        ),
        mk(
            5,
            vec![FormalSpec {
                name: "x".to_owned(),
                default_expr: Some(RVal::Null),
                is_dots: false,
            }],
            ok_cl.body,
            Vm::GLOBAL_ENV,
        ),
        mk(6, ok_cl.params.clone(), RVal::Null, Vm::GLOBAL_ENV),
        mk(
            7,
            ok_cl.params.clone(),
            RVal::make_call(RVal::Symbol("abs".to_owned()), vec![(None, RVal::Null)]),
            Vm::GLOBAL_ENV,
        ),
        mk(
            8,
            ok_cl.params.clone(),
            RVal::make_call(RVal::Symbol("UseMethod".to_owned()), Vec::new()),
            Vm::GLOBAL_ENV,
        ),
        mk(
            9,
            ok_cl.params.clone(),
            RVal::make_call(
                RVal::Symbol("UseMethod".to_owned()),
                vec![(None, RVal::scalar_int(RInteger::ONE))],
            ),
            Vm::GLOBAL_ENV,
        ),
        mk(
            10,
            ok_cl.params,
            RVal::make_call(
                RVal::Symbol("UseMethod".to_owned()),
                vec![(None, RVal::chr_vec(vec![None]))],
            ),
            Vm::GLOBAL_ENV,
        ),
    ];
    for bad in &bad_generics {
        ensure(
            extract_simple_s3_generic_name(bad).is_none(),
            "rejected non-simple S3 generic",
        )?;
    }
    Ok(())
}

/// Evaluates FIFO ring wraparound, lexical shadowing, and `registerS3method` / `rm` invalidation.
///
/// # Arguments
/// * `sess` - Target [`RSession`].
///
/// # Returns
/// `Ok(())` when all 4 cache-invalidation check groups print `TRUE`.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_s3_cache_ring_eviction_and_invalidation_script(sess: &mut RSession) -> RookResult<()> {
    let ring_n = MAX_S3_CACHE_SLOTS.saturating_add(4);
    let _ = sess.eval_source(
        FileId::MIN,
        &format!(
            r#"
            g <- function(x) UseMethod("g"); g.default <- function(x) 10L; g.alpha <- function(x) 20L
            a_obj <- structure(1.0, class = "alpha")
            mc_obj <- structure(1.0, class = c("sub_miss", "alpha"))
            mc_def <- structure(1.0, class = c("un1", "un2"))
            `+.mc_op` <- function(e1, e2) 77L; Ops.mc_grp <- function(e1, e2) 88L
            mc_op_obj <- structure(1.0, class = c("sub_op", "mc_op"))
            mc_grp_obj <- structure(1.0, class = c("sub_grp", "mc_grp"))
            invisible(print(mc_def))
            mc_arith_ok <- ((mc_op_obj + 1.0) == 77L) && ((mc_grp_obj + 1.0) == 88L) && ((mc_def + 1.0)[1L] == 2.0)
            r1 <- c(g(1.0), g(2.0), g(a_obj), g(a_obj), g(mc_obj), g(mc_def))

            for (idx in 1L:{ring_n}L) {{
                obj_i <- structure(as.numeric(idx), class = paste0("cls_", idx))
                invisible(g(obj_i)); invisible(obj_i + 1.0); capture_tmp <- format(obj_i)
            }}

            a_plus_glob <- a_obj + 1.0
            local_res <- local({{
                g.alpha <- function(x) 40L; Ops.alpha <- function(e1, e2) 41L
                g_loc <- function(x) UseMethod("g")
                c(g_loc(a_obj), g_loc(a_obj), a_obj + 1.0)
            }})
            a_plus_after <- a_obj + 1.0
            registerS3method("g", "alpha", function(x) 30L); r2 <- g(a_obj)

            g.beta <- function(x) 50L; b_obj <- structure(1.0, class = "beta")
            b1 <- g(b_obj); g.beta <- 999L; g.beta <- 888L; b2 <- g(b_obj)
            g.gamma <- function(x) 60L
            mut_super <- function() {{ g.gamma <<- function(x) 61L; g.gamma <<- 0L; g.gamma <<- 1L }}
            mut_super()
            delayedAssign("g.delta", function(x) 70L)
            local_prom_probe <- local({{
                delayedAssign("g.eps", function(x) 71L)
                g_ep <- function(x) UseMethod("g"); g_ep(1.0)
            }})
            g.delta <- function(x) 70L; d_obj <- structure(1.0, class = "delta")
            d1 <- g(d_obj); rm("g.delta", "nonexistent_var", "nonexistent.dotted"); d2 <- g(d_obj)

            h <- function(x) UseMethod("h"); registerS3method("h", "numeric", abs); hb <- h(-5.0)
            p2 <- function(x) UseMethod("p2"); p2.numeric <- function(x, extra = 1.0) x + extra; hp2 <- p2(4.0)
            q2 <- function(x) UseMethod("q2"); q2.numeric <- function(x, extra) x
            tryCatch(q2(4.0), error = function(e) 0.0)
            h_warn <- withCallingHandlers(g(a_obj), warning = function(w) NULL)
            call_in_fast <- function(v) c(h(v), p2(v)); cf <- call_in_fast(-3.0)

            print(all(r1 == c(10L, 10L, 20L, 20L, 20L, 10L)) && mc_arith_ok && a_plus_glob[1L] == 2.0 && a_plus_after[1L] == 2.0)
            print(r2 == 30L && all(local_res == c(40L, 40L, 41L)))
            print(b1 == 50L && b2 == 10L && d1 == 70L && d2 == 10L && local_prom_probe == 10L)
            print(hb == 5.0 && hp2 == 5.0 && h_warn == 30L && all(cf == c(3.0, -2.0)))
        "#
        ),
    )?;
    let out = sess.take_stdout();
    ensure(
        out.lines().filter(|l| l.contains("TRUE")).count() == 4,
        &format!("S3 cache tests failed: {out}"),
    )
}

/// Exercises S3 `UseMethod` & `Ops`/`Math` cache hits, misses, ring wraparound, invalidation,
/// and `try_fast_s3_generic_call` fallbacks.
///
/// # Returns
/// `Ok(())` when all S3 runtime cache and miss-error propagation checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn s3_cache_runtime_invalidation_shadowing_and_ring_eviction_cover_all_branches() -> RookResult<()>
{
    let mut sess = RSession::default();
    verify_s3_cache_ring_eviction_and_invalidation_script(&mut sess)?;

    let mut err_sess = RSession::default();
    let _ = err_sess.eval_source(FileId::MIN, "no_def <- function(x) UseMethod('no_def')")?;
    assert_in_session_errs(
        &mut err_sess,
        &[
            "no_def(1.0)",
            "no_def(structure(1.0, class = 'unreg_cls'))",
            "no_def(structure(1.0, class = c('unreg_1', 'unreg_2')))",
            "call_no_def <- function(v) no_def(v); call_no_def(1.0)",
        ],
    )?;

    let mut vm = Vm::default();
    let rootless = vm.alloc_env(None);
    ensure(
        vm.effective_s3_search_env(rootless) == rootless
            && vm.effective_s3_search_env(u32::MAX) == u32::MAX
            && vm.s3_dispatch_epoch() == S3DispatchEpoch::INITIAL,
        "effective_s3_search_env rootless & OOB env edges",
    )
}

/// Verifies `ClassSignatureId` clamping, explicit S3/S4 hashing, and 19-variant classification.
///
/// # Arguments
/// * `dummy_cl` - Shared dummy [`ClosureVal`] fixture.
///
/// # Returns
/// `Ok(())` when all `ClassSignatureId` classification arms pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_class_signature_id_classification(dummy_cl: &Rc<ClosureVal>) -> RookResult<()> {
    ensure(
        ClassSignatureId::from_raw_clamped(0).raw() == 1
            && ClassSignatureId::from_raw_clamped(7).raw() == 7,
        "ClassSignatureId::from_raw_clamped",
    )?;
    let old_cls_sig = ClassSignatureId::for_explicit_class("widget", false);
    let formal_cls_sig = ClassSignatureId::for_explicit_class("widget", true);
    ensure(
        old_cls_sig.raw() >= 17 && formal_cls_sig.raw() >= 17 && old_cls_sig != formal_cls_sig,
        "S3 and S4 explicit class hashes are >= 17 and domain-separated",
    )?;

    let seq_desc = CompactSeqDesc {
        start: 1,
        step: 1,
        len: 3,
        refcount: RefCountWord::UNIQUE,
    };
    for (v, expected_code) in [
        (RVal::Null, 1_u32),
        (RVal::lgl_vec(vec![RLogical::True]), 2),
        (RVal::int_vec(vec![RInteger::ONE]), 3),
        (
            RVal::CompactSeq(
                seq_desc,
                CompactSeqMode::Integer,
                Rc::new(RAttrs::default()),
            ),
            3,
        ),
        (RVal::dbl_vec(vec![RDouble::ONE]), 4),
        (
            RVal::CompactSeq(seq_desc, CompactSeqMode::Double, Rc::new(RAttrs::default())),
            4,
        ),
        (RVal::cplx_vec(vec![RComplex::from_f64_pair(1.0, 2.0)]), 5),
        (RVal::chr_vec(vec![Some("a".to_owned())]), 6),
        (
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Raw(vec![1]),
                RAttrs::default(),
            ))),
            7,
        ),
        (RVal::list_with_names(vec![RVal::Null], None), 8),
        (
            RVal::List(Rc::new(ListBox {
                elems: vec![RVal::Null],
                is_pairlist: true,
                is_expr_vec: false,
                attrs: RAttrs::default(),
            })),
            9,
        ),
        (
            RVal::List(Rc::new(ListBox {
                elems: vec![RVal::Null],
                is_pairlist: false,
                is_expr_vec: true,
                attrs: RAttrs::default(),
            })),
            10,
        ),
        (RVal::make_call(RVal::Symbol("f".to_owned()), vec![]), 11),
        (RVal::Symbol("x".to_owned()), 12),
        (RVal::MissingArg, 12),
        (RVal::Closure(dummy_cl.clone()), 13),
        (RVal::Builtin("sum".to_owned()), 13),
        (RVal::Env(2), 14),
    ] {
        ensure(
            ClassSignatureId::classify(&v)
                == Some((ClassSignatureId::from_raw_clamped(expected_code), None)),
            "implicit ClassSignatureId matches expected code",
        )?;
    }
    verify_explicit_and_dim_class_signatures(old_cls_sig, formal_cls_sig)
}

/// Verifies `ClassSignatureId::classify` on 2D matrix, 3D array, single/multi S3, and S4 values.
///
/// # Arguments
/// * `old_cls_sig` - Expected single-S3 `widget` [`ClassSignatureId`].
/// * `formal_cls_sig` - Expected formal-S4 `widget` [`ClassSignatureId`].
///
/// # Returns
/// `Ok(())` when all dimensional, S3, and S4 class signature classifications match.
///
/// # Errors
/// Propagates assertion failures.
fn verify_explicit_and_dim_class_signatures(
    old_cls_sig: ClassSignatureId,
    formal_cls_sig: ClassSignatureId,
) -> RookResult<()> {
    let empty_cls_mat = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE; 4]),
        RAttrs {
            class: Some(Vec::new()),
            dim: Some(vec![2, 2]),
            ..RAttrs::default()
        },
    )));
    let arr3d = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE; 8]),
        RAttrs {
            dim: Some(vec![2, 2, 2]),
            ..RAttrs::default()
        },
    )));
    let single_s3 = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE]),
        RAttrs {
            class: Some(vec!["widget".to_owned()]),
            ..RAttrs::default()
        },
    )));
    let multi_s3 = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE]),
        RAttrs {
            class: Some(vec!["sub".to_owned(), "base".to_owned()]),
            ..RAttrs::default()
        },
    )));
    let s4_val = RVal::S4(Rc::new(S4Box {
        class_name: "widget".to_owned(),
        slots: BTreeMap::new(),
    }));
    ensure(
        ClassSignatureId::classify(&empty_cls_mat)
            == Some((ClassSignatureId::from_raw_clamped(15), None))
            && ClassSignatureId::classify(&arr3d)
                == Some((ClassSignatureId::from_raw_clamped(16), None))
            && ClassSignatureId::classify(&single_s3) == Some((old_cls_sig, Some("widget")))
            && ClassSignatureId::classify(&multi_s3).is_none()
            && ClassSignatureId::classify(&s4_val) == Some((formal_cls_sig, Some("widget"))),
        "matrix, 3D array, single-S3, multi-S3, and S4 ClassSignatureId classification",
    )
}

/// Verifies `PicTable`, 4-way `S3CallSitePic` probe/wraparound, and `extract_s4_generic_name` rejections.
///
/// # Arguments
/// * `dummy_cl` - Shared dummy [`ClosureVal`] fixture.
///
/// # Returns
/// `Ok(())` when all `PicTable`, `S3CallSitePic`, and S4 generic-name checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_pic_table_and_s4_generic_classifier(dummy_cl: &Rc<ClosureVal>) -> RookResult<()> {
    let empty_pics = PicTable::default();
    let pics2 = PicTable::with_count(2);
    ensure(
        empty_pics.is_empty()
            && !pics2.is_empty()
            && pics2.len() == 2
            && pics2.clone() == pics2
            && pics2 != empty_pics
            && pics2.borrow().len() == 2,
        "PicTable len/clone/eq/borrow",
    )?;

    let mut pic = S3CallSitePic::new();
    ensure(
        pic.classify_callee(dummy_cl) == PicGenericKind::NotGeneric
            && pic.classify_callee(dummy_cl) == PicGenericKind::NotGeneric,
        "S3CallSitePic caches NotGeneric classification",
    )?;
    let um_gen_cl = ClosureVal::new(
        2,
        dummy_cl.params.clone(),
        RVal::make_call(
            RVal::Symbol("UseMethod".to_owned()),
            vec![(None, RVal::scalar_chr(Some("g_s3".to_owned())))],
        ),
        99,
        BaseGuardEpoch::INITIAL,
    );
    let std_gen_cl = ClosureVal::new(
        3,
        dummy_cl.params.clone(),
        RVal::make_call(
            RVal::Symbol("{".to_owned()),
            vec![(
                None,
                RVal::make_call(
                    RVal::Symbol("standardGeneric".to_owned()),
                    vec![(None, RVal::scalar_chr(Some("g_s4".to_owned())))],
                ),
            )],
        ),
        2,
        BaseGuardEpoch::INITIAL,
    );
    ensure(
        pic.classify_callee(&um_gen_cl) == PicGenericKind::S3UseMethod(Rc::from("g_s3"))
            && pic.classify_callee(&std_gen_cl)
                == PicGenericKind::S4StandardGeneric(Rc::from("g_s4")),
        "classify_callee transitions across S3 and braced S4 generics",
    )?;
    verify_pic_probe_wraparound(&mut pic, dummy_cl)?;
    verify_s4_generic_name_rejections()
}

/// Verifies 4-way `S3CallSitePic` insertion wraparound, hit counting, and epoch/class probe misses.
///
/// # Arguments
/// * `pic` - Active [`S3CallSitePic`].
/// * `dummy_cl` - Target method [`ClosureVal`] fixture.
///
/// # Returns
/// `Ok(())` when 4-way ring eviction, hit counter, and epoch/class probes pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_pic_probe_wraparound(
    pic: &mut S3CallSitePic,
    dummy_cl: &Rc<ClosureVal>,
) -> RookResult<()> {
    for code in 1_u32..=5 {
        pic.insert(S3PicEntry {
            s3_epoch: S3DispatchEpoch::INITIAL,
            s4_epoch: S4DispatchEpoch::INITIAL,
            sig_id: ClassSignatureId::from_raw_clamped(code),
            explicit_class: Some(Rc::from("c")),
            target_method: dummy_cl.clone(),
        });
    }
    let sig1 = ClassSignatureId::from_raw_clamped(1);
    let sig5 = ClassSignatureId::from_raw_clamped(5);
    let e0 = (S3DispatchEpoch::INITIAL, S4DispatchEpoch::INITIAL);
    ensure(
        pic.misses == 5
            && pic.probe(e0.0, e0.1, sig1, Some("c")).is_none()
            && pic.probe(e0.0, e0.1, sig5, Some("c")).is_some()
            && pic.hits == 1
            && pic
                .probe(S3DispatchEpoch::from_raw(1), e0.1, sig5, Some("c"))
                .is_none()
            && pic
                .probe(e0.0, S4DispatchEpoch::from_raw(1), sig5, Some("c"))
                .is_none()
            && pic.probe(e0.0, e0.1, sig5, Some("other")).is_none(),
        "S3CallSitePic 4-way wraparound, hit count, and epoch/class mismatches",
    )
}

/// Verifies that `extract_s4_generic_name` rejects all 10 non-standard `standardGeneric` closures.
///
/// # Returns
/// `Ok(())` when all 10 invalid `standardGeneric` closure forms return `None`.
///
/// # Errors
/// Propagates assertion failures.
fn verify_s4_generic_name_rejections() -> RookResult<()> {
    let p_norm = FormalSpec {
        name: "x".to_owned(),
        default_expr: None,
        is_dots: false,
    };
    let p_dots = FormalSpec {
        name: "...".to_owned(),
        default_expr: None,
        is_dots: true,
    };
    let p_def = FormalSpec {
        name: "x".to_owned(),
        default_expr: Some(RVal::Null),
        is_dots: false,
    };
    let sg_ok = RVal::make_call(
        RVal::Symbol("standardGeneric".to_owned()),
        vec![(None, RVal::scalar_chr(Some("g".to_owned())))],
    );
    let mk = |id, params, body| ClosureVal::new(id, params, body, 2, BaseGuardEpoch::INITIAL);
    for bad_cl in [
        mk(10, vec![], sg_ok.clone()),
        mk(11, vec![p_dots], sg_ok.clone()),
        mk(12, vec![p_def], sg_ok.clone()),
        mk(
            13,
            vec![p_norm.clone()],
            RVal::make_call(
                RVal::Symbol("{".to_owned()),
                vec![(None, RVal::Null), (None, sg_ok)],
            ),
        ),
        mk(14, vec![p_norm.clone()], RVal::Null),
        mk(
            15,
            vec![p_norm.clone()],
            RVal::make_call(RVal::Null, vec![]),
        ),
        mk(
            16,
            vec![p_norm.clone()],
            RVal::make_call(RVal::Symbol("otherFn".to_owned()), vec![]),
        ),
        mk(
            17,
            vec![p_norm.clone()],
            RVal::make_call(
                RVal::Symbol("standardGeneric".to_owned()),
                vec![(Some("f".to_owned()), RVal::scalar_chr(Some("g".to_owned())))],
            ),
        ),
        mk(
            18,
            vec![p_norm.clone()],
            RVal::make_call(
                RVal::Symbol("standardGeneric".to_owned()),
                vec![(None, RVal::scalar_int(RInteger::ONE))],
            ),
        ),
        mk(
            19,
            vec![p_norm],
            RVal::make_call(
                RVal::Symbol("standardGeneric".to_owned()),
                vec![(None, RVal::chr_vec(vec![None]))],
            ),
        ),
    ] {
        ensure(
            extract_s4_generic_name(&bad_cl).is_none(),
            "non-standard S4 generic rejected",
        )?;
    }
    Ok(())
}

/// Verifies `S4DispatchEpoch`, `ClassSignatureId`, `PicTable`, `S3CallSitePic`,
/// `extract_s4_generic_name`, and `Vm::resolve_single_arg_s4_method`.
///
/// # Returns
/// `Ok(())` when all OOP PIC and S4 single-argument resolution checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase2_oop_pic_and_class_signature_cover_all_branches() -> RookResult<()> {
    let mut s4_ep = S4DispatchEpoch::from_raw(0);
    ensure(
        s4_ep == S4DispatchEpoch::INITIAL && s4_ep.raw() == 0,
        "S4DispatchEpoch initial 0",
    )?;
    s4_ep.bump();
    ensure(s4_ep.raw() == 1, "S4DispatchEpoch bumped to 1")?;

    let dummy_cl = Rc::new(ClosureVal::new(
        0,
        vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        }],
        RVal::Symbol("x".to_owned()),
        2,
        BaseGuardEpoch::INITIAL,
    ));
    verify_class_signature_id_classification(&dummy_cl)?;
    verify_pic_table_and_s4_generic_classifier(&dummy_cl)?;

    let mut s = RSession::default();
    ensure(
        s.vm.s4_dispatch_epoch() == S4DispatchEpoch::INITIAL,
        "initial Vm s4_dispatch_epoch == 0",
    )?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        setClass("BaseA", slots = c(v = "numeric"))
        setClass("SubA", contains = "BaseA")
        setGeneric("s4_one", function(x) standardGeneric("s4_one"))
        setGeneric("s4_two", function(x, y) standardGeneric("s4_two"))
        setMethod("s4_one", "BaseA", function(x) 1L)
        setMethod("s4_one", "SubA", function(x) 2L)
        obj_sub <- new("SubA", v = 5.0)
        "#,
    )?;
    ensure(
        s.vm.s4_dispatch_epoch().raw() >= 5
            && s.vm
                .resolve_single_arg_s4_method("missing_gen", &RVal::Null)
                .is_none()
            && s.vm
                .resolve_single_arg_s4_method("s4_two", &RVal::Null)
                .is_none()
            && s.vm
                .resolve_single_arg_s4_method("s4_one", &RVal::Null)
                .is_none(),
        "s4_dispatch_epoch bumped and resolve_single_arg_s4_method rejects missing/2-arg/unmatched",
    )?;
    if let Some(gdef) = s.vm.s4_generics.get_mut("s4_one") {
        gdef.methods.push(S4MethodDef {
            signature: vec!["BaseA".to_owned(), "BaseA".to_owned()],
            method_fn: RVal::Closure(dummy_cl.clone()),
        });
        gdef.methods.push(S4MethodDef {
            signature: vec!["BaseA".to_owned()],
            method_fn: RVal::Closure(dummy_cl),
        });
    }
    let sub_s4 = RVal::S4(Rc::new(S4Box {
        class_name: "SubA".to_owned(),
        slots: BTreeMap::new(),
    }));
    ensure(
        s.vm.resolve_single_arg_s4_method("s4_one", &sub_s4)
            .is_some(),
        "resolve_single_arg_s4_method selects closest SubA method",
    )
}
