// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `rook-eval::fast_plan` domain newtypes, opcode tables, `match_strict_args`,
//! `classify_closure_purity` eligibility scanner, and `exec_fast_plan` loop/S3/error tests.

use super::{assert_fresh_eval_errs, lower_fn_parts};
use rook_core::{FileId, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, ElementalKernelOp, FastArithKind, FastCmpKind, FastRegOp,
    FastUnaryKind, LocalSlotIdx, MAX_FAST_PLAN_SLOTS, RegIdx, classify_closure_purity,
    compile_closure_plan, is_guarded_base_primitive, match_strict_args,
};
use rook_eval::value::{CompactSeqMode, FormalSpec, RAttrs, RVal};
use rook_eval::vm::Vm;
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Verifies `match_strict_args` rejection arms (ambiguous prefix, unknown tag, and duplicate match).
///
/// # Arguments
/// * `params` - Three-formal (`alpha`, `alpine`, `beta`) specification slice.
///
/// # Returns
/// `Ok(())` when all invalid tagged calls return `None`.
///
/// # Errors
/// Propagates assertion failures.
fn verify_match_strict_args_rejections(params: &[FormalSpec]) -> RookResult<()> {
    let i1 = RVal::scalar_int(RInteger::ONE);
    let i2 = RVal::scalar_int(RInteger::from_finite_i32(2).unwrap_or(RInteger::ONE));
    let i3 = RVal::scalar_int(RInteger::from_finite_i32(3).unwrap_or(RInteger::ONE));
    for bad_args in [
        vec![(None, i1.clone()), (None, i2.clone())],
        vec![
            (Some("al".to_owned()), i1.clone()),
            (None, i2.clone()),
            (None, i3.clone()),
        ],
        vec![
            (Some("zzz".to_owned()), i1.clone()),
            (None, i2.clone()),
            (None, i3.clone()),
        ],
        vec![
            (Some("beta".to_owned()), i1.clone()),
            (Some("b".to_owned()), i2.clone()),
            (None, i3.clone()),
        ],
        vec![
            (Some("b".to_owned()), i1),
            (Some("beta".to_owned()), i2),
            (None, i3),
        ],
    ] {
        ensure(
            match_strict_args(params, bad_args).is_none(),
            "match_strict_args rejected invalid call",
        )?;
    }
    Ok(())
}

/// Verifies `match_strict_args` across exact, partial-prefix, positional, and ambiguous/duplicate calls.
///
/// # Returns
/// `Ok(())` when all `match_strict_args` branches pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_match_strict_args_branches() -> RookResult<()> {
    let i1 = RVal::scalar_int(RInteger::ONE);
    let i2 = RVal::scalar_int(RInteger::from_finite_i32(2).unwrap_or(RInteger::ONE));
    let i3 = RVal::scalar_int(RInteger::from_finite_i32(3).unwrap_or(RInteger::ONE));
    let params = vec![
        FormalSpec {
            name: "alpha".to_owned(),
            default_expr: None,
            is_dots: false,
        },
        FormalSpec {
            name: "alpine".to_owned(),
            default_expr: None,
            is_dots: false,
        },
        FormalSpec {
            name: "beta".to_owned(),
            default_expr: None,
            is_dots: false,
        },
    ];
    ensure(
        match_strict_args(
            &params,
            vec![(None, i1.clone()), (None, i2.clone()), (None, i3.clone())],
        ) == Some(vec![i1.clone(), i2.clone(), i3.clone()]),
        "all unnamed",
    )?;
    ensure(
        match_strict_args(
            &params,
            vec![
                (Some("b".to_owned()), i3.clone()),
                (None, i1.clone()),
                (Some("alpine".to_owned()), i2.clone()),
            ],
        ) == Some(vec![i1, i2, i3]),
        "exact + partial + positional",
    )?;
    verify_match_strict_args_rejections(&params)
}

/// Verifies strong newtypes, opcode conversions, `match_strict_args`, and `is_guarded_base_primitive`.
///
/// # Returns
/// `Ok(())` when all newtype, opcode-table, and argument-matching invariants hold.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn fast_plan_domain_types_and_opcode_tables_cover_all_arms() -> RookResult<()> {
    let mut epoch = BaseGuardEpoch::default();
    ensure(
        epoch == BaseGuardEpoch::INITIAL && epoch.raw() == 0,
        "initial epoch",
    )?;
    epoch.bump();
    ensure(
        epoch == BaseGuardEpoch::from_raw(1) && epoch.raw() == 1,
        "bumped epoch",
    )?;

    let slot = LocalSlotIdx::from_raw(3);
    let reg = RegIdx::from_raw(5);
    ensure(
        slot.raw() == 3
            && slot.index() == 3
            && reg.raw() == 5
            && reg.index() == 5
            && ElementalKernelOp::Fma == ElementalKernelOp::Fma,
        "LocalSlotIdx, RegIdx, and ElementalKernelOp",
    )?;

    for (s, expected) in [
        ("+", Some(FastArithKind::Add)),
        ("-", Some(FastArithKind::Sub)),
        ("*", Some(FastArithKind::Mul)),
        ("/", Some(FastArithKind::Div)),
        ("^", Some(FastArithKind::Pow)),
        ("%%", Some(FastArithKind::Mod)),
        ("%/%", Some(FastArithKind::IntDiv)),
        ("?", None),
    ] {
        let parsed = FastArithKind::from_op_str(s);
        ensure(parsed == expected, "FastArithKind parse")?;
        if let Some(k) = parsed {
            ensure(k.as_op_str() == s, "FastArithKind roundtrip")?;
        }
    }
    for (s, expected) in [
        ("==", Some(FastCmpKind::Eq)),
        ("!=", Some(FastCmpKind::Ne)),
        ("<", Some(FastCmpKind::Lt)),
        ("<=", Some(FastCmpKind::Le)),
        (">", Some(FastCmpKind::Gt)),
        (">=", Some(FastCmpKind::Ge)),
        ("?", None),
    ] {
        let parsed = FastCmpKind::from_op_str(s);
        ensure(parsed == expected, "FastCmpKind parse")?;
        if let Some(k) = parsed {
            ensure(k.as_op_str() == s, "FastCmpKind roundtrip")?;
        }
    }
    for (s, expected) in [
        ("+", Some(FastUnaryKind::Plus)),
        ("-", Some(FastUnaryKind::Neg)),
        ("!", Some(FastUnaryKind::Not)),
        ("?", None),
    ] {
        let parsed = FastUnaryKind::from_op_str(s);
        ensure(parsed == expected, "FastUnaryKind parse")?;
        if let Some(k) = parsed {
            ensure(k.as_op_str() == s, "FastUnaryKind roundtrip")?;
        }
    }

    ensure(
        is_guarded_base_primitive("+") && !is_guarded_base_primitive("user_fn"),
        "guarded primitive lookup",
    )?;
    let mut jmp = FastRegOp::Jump { target_pc: 0 };
    jmp.patch_target(12);
    let mut ret_op = FastRegOp::Return {
        src: RegIdx::from_raw(1),
    };
    ret_op.patch_target(99);
    ensure(
        jmp == FastRegOp::Jump { target_pc: 12 }
            && ret_op
                == FastRegOp::Return {
                    src: RegIdx::from_raw(1),
                },
        "patch_target jump vs non-jump",
    )?;
    verify_match_strict_args_branches()
}

/// Builds synthetic malformed lowered `RVal` bodies for `classify_closure_purity` rejection checks.
///
/// # Returns
/// Vector of synthetic malformed [`RVal`] closure bodies.
fn build_synthetic_bad_fast_plan_bodies() -> Vec<RVal> {
    vec![
        RVal::MissingArg,
        RVal::Symbol(String::new()),
        RVal::Symbol("...".to_owned()),
        RVal::make_call(RVal::Symbol("<-".to_owned()), vec![(None, RVal::Null)]),
        RVal::make_call(
            RVal::Symbol("<-".to_owned()),
            vec![(None, RVal::Null), (None, RVal::Null)],
        ),
        RVal::make_call(
            RVal::Symbol("<-".to_owned()),
            vec![
                (
                    None,
                    RVal::make_call(RVal::Null, vec![(None, RVal::Symbol("x".to_owned()))]),
                ),
                (None, RVal::Null),
            ],
        ),
        RVal::make_call(RVal::Symbol("if".to_owned()), vec![(None, RVal::Null)]),
        RVal::make_call(RVal::Symbol("while".to_owned()), vec![(None, RVal::Null)]),
        RVal::make_call(RVal::Symbol("repeat".to_owned()), Vec::new()),
        RVal::make_call(RVal::Symbol("for".to_owned()), vec![(None, RVal::Null)]),
        RVal::make_call(
            RVal::Symbol("for".to_owned()),
            vec![(None, RVal::Null), (None, RVal::Null), (None, RVal::Null)],
        ),
        RVal::make_call(
            RVal::Symbol("return".to_owned()),
            vec![(None, RVal::Null), (None, RVal::Null)],
        ),
        RVal::make_call(RVal::Symbol("(".to_owned()), Vec::new()),
        RVal::make_call(RVal::Symbol("&&".to_owned()), vec![(None, RVal::Null)]),
        RVal::make_call(RVal::Symbol("$".to_owned()), vec![(None, RVal::Null)]),
        RVal::make_call(
            RVal::Symbol("$".to_owned()),
            vec![(None, RVal::Symbol("x".to_owned())), (None, RVal::Null)],
        ),
        RVal::make_call(
            RVal::Symbol("$".to_owned()),
            vec![
                (None, RVal::Symbol("x".to_owned())),
                (None, RVal::scalar_int(RInteger::ONE)),
            ],
        ),
        RVal::make_call(
            RVal::Symbol("$".to_owned()),
            vec![
                (None, RVal::Symbol("x".to_owned())),
                (None, RVal::chr_vec(vec![None])),
            ],
        ),
        RVal::make_call(
            RVal::Symbol("$".to_owned()),
            vec![
                (None, RVal::Symbol("x".to_owned())),
                (None, RVal::scalar_str("")),
            ],
        ),
        RVal::make_call(
            RVal::Symbol("exists".to_owned()),
            vec![(
                None,
                RVal::chr_vec(vec![Some("a".to_owned()), Some("b".to_owned())]),
            )],
        ),
        RVal::make_call(RVal::Symbol("!".to_owned()), Vec::new()),
        RVal::make_call(
            RVal::Symbol("!".to_owned()),
            vec![(None, RVal::Symbol(" ..1".trim().to_owned()))],
        ),
        RVal::make_call(RVal::Symbol("+".to_owned()), Vec::new()),
        RVal::make_call(
            RVal::Symbol("+".to_owned()),
            vec![(None, RVal::Symbol("..1".to_owned()))],
        ),
        RVal::make_call(RVal::Symbol("*".to_owned()), Vec::new()),
        RVal::make_call(
            RVal::Symbol("*".to_owned()),
            vec![
                (None, RVal::Symbol("x".to_owned())),
                (None, RVal::Symbol("..1".to_owned())),
            ],
        ),
    ]
}

/// Verifies disqualifying R function literals in `classify_closure_purity` and `compile_closure_plan`.
///
/// # Returns
/// `Ok(())` when every disqualifying closure literal falls back to `DynamicFallbackOnly`.
///
/// # Errors
/// Propagates lowering or assertion failures.
fn verify_disqualifying_r_closure_literals() -> RookResult<()> {
    let disqualifying_fns = [
        "function(x = 1L) x",
        "function(...) 1L",
        "function(a.b) a.b",
        "function(sum) sum",
        "function(x) function(y) x + y",
        "function(x) substitute(x)",
        "function(x) sys.nframe()",
        "function(x) .Generic",
        "function(x) .Method",
        "function(x) .Class",
        "function(x) ..1",
        "function(x) x[[1L]](1L)",
        "function(x) { a.b <- x; a.b }",
        "function(x) { sum <- x; sum }",
        "function(x) { names(x) <- 'a'; x }",
        "function(x) { 1L -> a.b }",
        "function(x) { x[1L][2L] <- 3L }",
        "function(x) { x[1L, 2L] <- 3L }",
        "function(x) { x[i = 1L] <- 3L }",
        "function(x) { a.b[1L] <- 3L }",
        "function(x) { x[..1] <- 3L }",
        "function(x) { x[1L] <- ..1 }",
        "function(x) { while (..1) {} }",
        "function(x) { while (TRUE) ..1 }",
        "function(x) { for (a.b in 1L:2L) {} }",
        "function(x) { for (k in ..1) {} }",
        "function(x) { for (k in 1L:2L) ..1 }",
        "function(x) break",
        "function(x) next",
        "function(x) x[1L, 2L]",
        "function(x) x[i = 1L]",
        "function(x) `[`(x = x, 1L)",
        "function(x) x[..1]",
        "function(x) x[, 1L]",
        "function(x) exists(x)",
        "function(x) exists('k', envir = .GlobalEnv)",
        "function(x) exists('k', 'function', TRUE)",
        "function(x) exists('k', mode = ..1)",
        "function(x) exists(y = 'k')",
        "function(x) exists(1L)",
        "function(x) exists(c('a', 'b'))",
        "function(x) exists('x')",
    ];
    for src in disqualifying_fns {
        let (params, body) = lower_fn_parts(src)?;
        ensure(
            classify_closure_purity(&params, &body) == ClosurePurityTier::DynamicFallbackOnly
                && compile_closure_plan(&params, &body, BaseGuardEpoch::INITIAL).is_none(),
            src,
        )?;
    }
    Ok(())
}

/// Exercises every eligibility acceptance and rejection rule in `classify_closure_purity`.
///
/// # Returns
/// `Ok(())` when all purity scanner rejection and acceptance assertions pass.
///
/// # Errors
/// Propagates lowering or assertion failures.
#[test]
fn fast_plan_eligibility_scanner_covers_all_rejection_and_acceptance_branches() -> RookResult<()> {
    verify_disqualifying_r_closure_literals()?;

    let dup_params = vec![
        FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        },
        FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        },
    ];
    let blank_param = vec![FormalSpec {
        name: String::new(),
        default_expr: None,
        is_dots: false,
    }];
    let too_many_params: Vec<FormalSpec> = (0..=MAX_FAST_PLAN_SLOTS)
        .map(|i| FormalSpec {
            name: format!("p{i}"),
            default_expr: None,
            is_dots: false,
        })
        .collect();
    ensure(
        classify_closure_purity(&dup_params, &RVal::Null) == ClosurePurityTier::DynamicFallbackOnly
            && classify_closure_purity(&blank_param, &RVal::Null)
                == ClosurePurityTier::DynamicFallbackOnly
            && classify_closure_purity(&too_many_params, &RVal::Null)
                == ClosurePurityTier::DynamicFallbackOnly,
        "duplicate, empty, and > MAX_FAST_PLAN_SLOTS formals rejected",
    )?;

    let empty_p = vec![FormalSpec {
        name: "x".to_owned(),
        default_expr: None,
        is_dots: false,
    }];
    for bad_body in &build_synthetic_bad_fast_plan_bodies() {
        ensure(
            classify_closure_purity(&empty_p, bad_body) == ClosurePurityTier::DynamicFallbackOnly,
            "synthetic invalid body rejected",
        )?;
    }

    let synth_str_dollar = RVal::make_call(
        RVal::Symbol("$".to_owned()),
        vec![
            (None, RVal::Symbol("x".to_owned())),
            (None, RVal::scalar_str("beta")),
        ],
    );
    ensure(
        compile_closure_plan(&empty_p, &synth_str_dollar, BaseGuardEpoch::INITIAL).is_some(),
        "character literal dollar field accepted",
    )?;

    let (ok_params, ok_body) = lower_fn_parts(
        r#"function(lst) {
            ok <- exists(".rook_cow_copies", mode = "function")
            a <- lst$alpha
            b <- lst$"beta"
            list(ok = ok, a = a, b = b)
        }"#,
    )?;
    ensure(
        classify_closure_purity(&ok_params, &ok_body) == ClosurePurityTier::EligibleFastPlan,
        "valid closure accepted",
    )
}

/// Evaluates `TakeLocal`/FMA/shadowing and nested `while`/`repeat`/`for` loops in `s`.
///
/// # Arguments
/// * `s` - Active [`RSession`] (binds `free_bias <- 10.0` for subsequent checks).
///
/// # Returns
/// `Ok(())` when all FMA and loop execution checks print `TRUE`.
///
/// # Errors
/// Propagates evaluation failures.
fn eval_fast_plan_fma_and_loop_suite(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        free_bias <- 10.0
        empty_fn <- function(x) {}
        bare_ret <- function(flag) { if (flag) return(); return(42L) }
        cond_shadow <- function(set_local) {
          if (set_local) { free_bias <- 99.0 } else { free_bias <- free_bias + 2.0 }
          (y <- free_bias) + 1.0
        }
        fma_kern <- function(aa, bb, cc) {
          out1 <- aa * bb + cc; out1 <- out1 + aa * bb; out1 <- aa * bb + out1
          out1 <- out1 * bb + cc; out1 <- aa * out1 + cc; out1 <- cc + out1 * bb; out1 <- cc + aa * out1
          out1 <- -out1 + 1.0; out1 <- out1 + out1 + 1.0; out1 <- aa + bb + 1.0
          out1 <- (-out1) + 1.0; out1 <- (out1 * out1) + 1.0; out1 <- sqrt(abs(out1))
          out1 <- (out1 * 2.0) %% 100.0; out1
        }
        self_call_mention <- function(g) { f_save <- g; g <- 1L; g <- 1L + f_save(g); g }
        loop_ret_null <- function() { for (z in 1L:2L) {} }
        fma_res <- fma_kern(c(2.0, 3.0), c(4.0, 5.0), c(1.0, 2.0))
        sc_m <- self_call_mention(function(v) v + 10L)
        mention_head_only <- function(h) { h <- 1L + h(2L); h }
        print(is.null(empty_fn(1L)) && is.null(loop_ret_null()) && is.null(bare_ret(TRUE)) && bare_ret(FALSE) == 42L && cond_shadow(FALSE) == 13.0 && cond_shadow(TRUE) == 100.0 && length(fma_res) == 2L && sc_m == 12L)

        loop_driver <- function(n) {
          acc <- 0L; i <- 0L
          while (i < n) { i <- i + 1L; if (i == 2L) next; if (i == 5L) break; acc <- acc + i }
          rep_k <- 0L
          repeat { rep_k <- rep_k + 1L; if (rep_k == 1L) next; if (rep_k >= 3L) break }
          for (empty_v in integer(0L)) { acc <- 999L }
          dbl_acc <- 0.0; for (dv in as.numeric(1L:3L)) { dbl_acc <- dbl_acc + dv }
          lst_acc <- 0L; for (lv in list(2L, 3L)) { lst_acc <- lst_acc + lv }
          saved_i <- 0L
          for (mi in 1L:6L) {
            if (mi == 1L) saved_i <- mi else if (mi == 2L) mi <- c(1L, 2L) else if (mi == 3L) mi <- 1.5 + 0.5
            else if (mi == 4L) mi <- structure(1L, class = "tagged") else if (mi == 5L) mi <- NULL
          }
          saved_d <- 0.0
          for (md in as.numeric(1L:6L)) {
            if (md == 1.0) saved_d <- md else if (md == 2.0) md <- c(1.0, 2.0) else if (md == 3.0) md <- 1L + 1L
            else if (md == 4.0) md <- structure(1.0, class = "tagged") else if (md == 5.0) md <- NULL
          }
          nested <- 0L
          for (outer_i in 1L:4L) {
            for (inner_j in 1L:4L) {
              if (inner_j == 1L) next
              if (outer_i == 3L && inner_j == 2L) break
              nested <- nested + inner_j
            }
          }
          list(acc = acc, empty_v = is.null(empty_v), dbl = dbl_acc, lst = lst_acc, nested = nested, rk = rep_k)
        }
        early_for_ret <- function() { for (k in 1L:5L) { if (k == 2L) return(k * 10L) }; 0L }
        ld <- loop_driver(6L)
        print(ld$acc == 8L && ld$empty_v && ld$dbl == 6.0 && ld$lst == 5L && early_for_ret() == 20L)
        "#,
    )?;
    Ok(())
}

/// Evaluates `FastRegOp` operators, S3 operator fallbacks, and dynamic `parent.frame()` interop in `s`.
///
/// # Arguments
/// * `s` - Active [`RSession`] continuing from [`eval_fast_plan_fma_and_loop_suite`].
///
/// # Returns
/// `Ok(())` when all operator, S3 fallback, and `parent.frame()` checks print `TRUE`.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn eval_fast_plan_ops_s3_and_caller_interop_suite(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        ops_suite <- function(v, lst, env_obj) {
          u1 <- +v; u2 <- -v; u3 <- !(v > 1L)
          cmp_ok <- all((v == v) & (v != (v + 1L)) & (v < 10L) & (v <= 3L) & (v > 0L) & (v >= 1L))
          vl_ok <- any((v > 2L) | (v < 2L))
          sc1 <- (FALSE && stop("skip")) == FALSE; sc2 <- (TRUE || stop("skip")) == TRUE
          sc3 <- (TRUE && FALSE) == FALSE; sc4 <- (FALSE || TRUE) == TRUE
          rng <- 1L:3L; arr <- c(10L, 20L, 30L); v_sub1 <- (arr[2L] <- 25L)
          ll <- list(a = 1L, b = 2L); v_sub2 <- (ll[[1L]] <- 99L)
          d_null <- NULL$foo; d_env_hit <- env_obj$present; d_env_miss <- env_obj$absent
          d_lst_hit <- lst$"item"; d_lst_miss <- lst$missing_key
          cmp_ok && vl_ok && sc1 && sc2 && sc3 && sc4 && length(rng) == 3L &&
            arr[2L] == 25L && v_sub1 == 25L && ll[[1L]] == 99L && v_sub2 == 99L &&
            is.null(d_null) && d_env_hit == 7L && is.null(d_env_miss) && d_lst_hit == 8L && is.null(d_lst_miss)
        }
        e_box <- new.env(parent = emptyenv()); e_box$present <- 7L
        print(ops_suite(c(1L, 2L, 3L), list(item = 8L), e_box))

        Ops.boxv <- function(e1, e2) if (missing(e2)) return(-unclass(e1)) else unclass(e1) + unclass(e2)
        `[.boxv` <- function(x, i) unclass(x)[i] * 10.0
        `[[.boxv` <- function(x, i) unclass(x)[[i]] * 100.0
        `[<-.boxv` <- function(x, i, value) { raw <- unclass(x); raw[i] <- value + 1.0; structure(raw, class = "boxv") }
        `[[<-.boxv` <- function(x, i, value) { raw <- unclass(x); raw[[i]] <- value + 2.0; structure(raw, class = "boxv") }
        `$.boxv` <- function(x, name) 55L
        s3_in_fast <- function(b1, b2, plain_obj) {
          neg_b <- -b1; neg_plain <- -plain_obj; add_b <- b1 + b2; add_rhs <- 1.0 + b2; add_plain <- plain_obj + 1.0
          fma_b1 <- b1 * b2 + b1; fma_b2 <- 1.0 * b2 + 1.0; fma_b3 <- 1.0 * 2.0 + b2
          cmp_b <- b1 == b2; cmp_rhs <- 1.0 == b2; cmp_plain <- plain_obj == 1.0
          lgl_b <- b1 & b2; lgl_or_rhs <- TRUE | b2; lgl_plain <- plain_obj & 1.0
          s1 <- b1[1L]; s2 <- b1[[1L]]; d1 <- b1$any_field; b1[1L] <- 9.0; b2[[1L]] <- 9.0
          list(neg = neg_b, np = neg_plain, add = add_b + add_rhs + add_plain, fma = fma_b1 + fma_b2 + fma_b3, cmp = cmp_b && !cmp_rhs && !cmp_plain, lgl = lgl_b + lgl_or_rhs, lp = lgl_plain, s1 = s1, s2 = s2, d1 = d1, upd = unclass(b1)[1L], upd2 = unclass(b2)[1L])
        }
        s3r <- s3_in_fast(structure(2.0, class = "boxv"), structure(3.0, class = "boxv"), structure(2.0, class = "no_ops_cls"))
        read_plain_dollar <- function(x) x$a
        print(s3r$neg == -2.0 && s3r$s1 == 20.0 && s3r$s2 == 200.0 && s3r$d1 == 55L && s3r$upd == 10.0 && s3r$upd2 == 11.0 && read_plain_dollar(structure(list(a = 9L), class = "no_dollar_cls")) == 9L)

        fast_leaf <- function(p, q) p * 10L + q
        dyn_mutator <- function() { eval(quote(local_target <- 777L), envir = parent.frame()); delayedAssign("lazy_slot", 888L, assign.env = parent.frame()); 1L }
        fast_caller <- function(fn_param, val) {
          local_target <- 10L; lazy_slot <- 1L; fast_leaf_shadow_test <- 5L
          r1 <- fn_param(q = 2L, p = val); r2 <- fast_leaf(val, 3L); r3 <- fast_leaf(val + 1L, 3L)
          r4 <- fast_leaf(as.integer(free_bias), 1L); r5 <- fast_leaf(free_bias, 1.0); let_ign <- dyn_mutator()
          c(r1, r2, r3, local_target, r5)
        }
        fc_res <- fast_caller(fast_leaf, 4L)
        dyn_outer2 <- function(a = 1L) { dyn_outer1 <- function(b = 2L) fast_caller(fast_leaf, 4L); dyn_outer1() }
        fc_res2 <- dyn_outer2()
        dyn_bare <- function(x = 1L) { if (x == 1L) return(); 2L }
        print(fc_res[1L] == 42L && fc_res[2L] == 43L && fc_res[3L] == 53L && fc_res[4L] == 777L && fc_res2[4L] == 777L && is.null(dyn_bare()))
        "#,
    )?;
    ensure(
        !s.take_stdout().contains("FALSE"),
        "all fast_plan suite checks TRUE",
    )
}

/// Verifies runtime error and warning branches inside `FastRegOp` execution.
///
/// # Returns
/// `Ok(())` when every `FastRegOp` error and warning flush case passes.
///
/// # Errors
/// Propagates unexpected successes or warning evaluation failures.
fn verify_fast_reg_op_runtime_errors_and_warnings() -> RookResult<()> {
    assert_fresh_eval_errs(&[
        "f <- function(x) x$bad; f(1L)",
        "setClass('PtS4', slots = c(x = 'numeric')); p <- new('PtS4', x = 1.0); f <- function(o) o$x; f(p)",
        "e <- new.env(parent = emptyenv()); delayedAssign('boom', stop('err'), assign.env = e); f <- function(ev) ev$boom; f(e)",
        "f <- function(a, b) a && b; a0 <- c(TRUE, FALSE); f(a0, TRUE)",
        "f <- function(a, b) a && b; b0 <- c(TRUE, FALSE); f(TRUE, b0)",
        "f <- function(a, b) a && b; e0 <- new.env(); f(e0, TRUE)",
        "f <- function(a, b) a && b; e0 <- new.env(); f(TRUE, e0)",
        "f <- function(x) { x[[1L]] <- c(1L, 2L); x }; v0 <- c(1L, 2L); f(v0)",
        "f <- function(x) { x[c(1L, NA_integer_)] <- c(1L, 2L); x }; v0 <- c(1L, 2L); f(v0)",
        "f <- function(x) x[[99L]]; v0 <- c(1L, 2L); f(v0)",
        "f <- function(x, i) x[i]; v0 <- c(1L, 2L); i0 <- new.env(); f(v0, i0)",
        "f <- function(x) { if (FALSE) u <- 1L; u }; f(1L)",
        "f <- function(x) { if (FALSE) u <- 1L; u <- u + 1L; u }; f(1L)",
        "f <- function(x) missing_global_var + x; f(1L)",
        "f <- function(x) missing_fn(x); f(1L)",
        "g <- function(p) p; f <- function(x) g(wrong = x); f(1L)",
        "g <- function(p) p; f <- function(x) g(unbound_arg_sym); f(1L)",
        "f <- function(x) x + 1L; f(wrong = 1L)",
        "f <- function(x) x + 1L; do.call(f, list())",
        "f <- function(x) x + 1L; do.call(f, list(wrong = 1L))",
        "f <- function(x) x + 1L; do.call(f, as.list(formals(function(x) x)))",
        "Ops.badc <- function(e1, e2) stop('ops err'); b <- structure(1.0, class = 'badc'); f <- function(x) -x; f(b)",
        "Ops.badc <- function(e1, e2) stop('ops err'); b <- structure(1.0, class = 'badc'); f <- function(x) x + 1.0; f(b)",
        "Ops.badc <- function(e1, e2) stop('ops err'); b <- structure(1.0, class = 'badc'); f <- function(x) x * 1.0 + 1.0; f(b)",
        "Ops.badc <- function(e1, e2) stop('ops err'); b <- structure(1.0, class = 'badc'); f <- function(x) 1.0 * 1.0 + x; f(b)",
        "Ops.badc <- function(e1, e2) stop('ops err'); b <- structure(1.0, class = 'badc'); f <- function(x) x == 1.0; f(b)",
        "Ops.badc <- function(e1, e2) stop('ops err'); b <- structure(1.0, class = 'badc'); f <- function(x) x & TRUE; f(b)",
        "`[.badc` <- function(x, i) stop('sub err'); b <- structure(1.0, class = 'badc'); f <- function(x) x[1L]; f(b)",
        "`[<-.badc` <- function(x, i, value) stop('suba err'); b <- structure(1.0, class = 'badc'); f <- function(x) { x[1L] <- 2.0; x }; f(b)",
        "f <- function(x) -x; f('bad')",
        "f <- function(x) x + 'bad'; f(1L)",
        "f <- function(aa, bb, cc) aa * bb + cc; f('bad', 2.0, 1.0)",
        "f <- function(aa, bb, cc) aa * bb + cc; f(1.0, 2.0, 'bad')",
        "f <- function(x) x < 1L; z0 <- 1+2i; f(z0)",
        "f <- function(x) { if (FALSE) u <- c(1L, 2L); u[1L] <- 9L; u }; f(1L)",
        "f <- function(x) x & TRUE; e0 <- new.env(); f(e0)",
        "f <- function(x) 1L:x; f(NA_integer_)",
        "f <- function(x) sqrt(x); f('bad')",
        "f <- function(x) if (x) 1L else 2L; f(NA)",
    ])?;

    let mut ws = RSession::default();
    let _ = ws.eval_source(
        FileId::MIN,
        r"
        w_fn <- function() {
          a <- 2147483647L + 1L; b <- c(1.0, 2.0, 3.0) * c(1.0, 2.0) + c(1.0, 2.0, 3.0)
          c_cmp <- c(1L, 2L, 3L) == c(1L, 2L); d_lgl <- c(TRUE, FALSE, TRUE) & c(TRUE, FALSE)
          x <- c(10L, 20L); x[1L] <- c(99L, 88L); lst <- list(alpha = 42L); sub_warn <- c(1L, 2L)[[1.5]]
          is.na(a) && length(b) == 3L && length(c_cmp) == 3L && length(d_lgl) == 3L
        }
        f_only_warns <- function() {
          a <- 2147483647L + 1L
          b <- c(1.0, 2.0, 3.0) * c(1.0, 2.0) + c(1.0, 2.0, 3.0)
          c_cmp <- c(1L, 2L, 3L) == c(1L, 2L)
          d_lgl <- c(TRUE, FALSE, TRUE) & c(TRUE, FALSE)
          x <- c(10L, 20L); x[c(1L, 2L)] <- c(1L, 2L, 3L)
          y <- c(10L, 20L)[c(1.0, 2.0)]
          is.na(a) && length(b) == 3L && length(c_cmp) == 3L && length(d_lgl) == 3L && length(y) == 2L
        }
        caught_w <- tryCatch(f_only_warns(), warning = function(w) 99L)
        print(f_only_warns() && caught_w == 99L)
    ",
    )?;
    ensure(ws.take_stdout().contains("TRUE"), "warning paths succeeded")
}

/// Exercises every `FastRegOp` execution path, loop control transfer, S3 operator fallback,
/// dynamic/fast callee interop, and runtime warning/error branch inside `exec_fast_plan`.
///
/// # Returns
/// `Ok(())` when all `FastRegOp` execution, loop, S3, and warning/error checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn fast_plan_execution_loops_s3_fallbacks_and_errors_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    eval_fast_plan_fma_and_loop_suite(&mut s)?;
    eval_fast_plan_ops_s3_and_caller_interop_suite(&mut s)?;

    let mut vm = Vm::default();
    vm.set_var(
        Vm::GLOBAL_ENV,
        "huge_seq".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(2_147_483_646, 2_147_483_649)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    vm.set_var(
        Vm::GLOBAL_ENV,
        "min_seq".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(-2_147_483_648, -2_147_483_647)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    let mut sess = RSession { vm };
    let _ = sess.eval_source(
        FileId::MIN,
        "walk_huge <- function(sq) { last <- 0.0; for (v in sq) { last <- v }; last }\nprint(walk_huge(huge_seq) == 2147483649.0 && walk_huge(min_seq) == -2147483647.0)\n",
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "CompactSeq > i32::MAX in ForRangeStep promoted to f64",
    )?;
    verify_fast_reg_op_runtime_errors_and_warnings()
}
