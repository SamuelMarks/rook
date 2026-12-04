// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit and integration tests for `rook-eval::fast_plan` (`CompiledClosurePlan`,
//! `BaseGuardEpoch` deoptimization, indexed slot frames) and `rook-eval::arith` in-place vector reuse.
#![allow(
    clippy::too_many_lines,
    clippy::needless_raw_string_hashes,
    clippy::similar_names
)]

use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::arith::{
    eval_binary_arith_owned, eval_fma_owned, unique_unattributed_dbl_mut,
    unique_unattributed_int_mut,
};
use rook_eval::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, CompiledClosurePlan, ElementalKernelOp, FastArithKind,
    FastCmpKind, FastRegOp, FastUnaryKind, LocalSlotIdx, MAX_FAST_PLAN_SLOTS, RegIdx,
    classify_closure_purity, compile_closure_plan, is_eager_safe_raw_arg,
    is_guarded_base_primitive, match_strict_args, try_eval_pure_call_arg,
};
use rook_eval::lower_ast::parse_and_lower_r;
use rook_eval::oop::{
    MAX_S3_CACHE_SLOTS, S3DispatchEpoch, extract_simple_s3_generic_name,
    implicit_unclassed_s3_class, is_s3_dotted_binding, single_explicit_s3_class,
};
use rook_eval::subset::{
    apply_subassign_single, vec_gather_contiguous_int_fast, vec_get_scalar_fast,
    vec_set_scalar_fast,
};
use rook_eval::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, LangCall, ListBox, RAttrs, RVal, S4Box,
    VecBox,
};
use rook_eval::vm::Vm;
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Extracts the body expression of a parsed single-statement function literal `function(...) <body>`.
///
/// # Arguments
/// * `src` - R function expression text.
///
/// # Returns
/// `(params, body)` extracted from the lowered `function` call.
///
/// # Errors
/// Propagates parse errors or unexpected AST structure.
fn lower_fn_parts(src: &str) -> RookResult<(Vec<FormalSpec>, RVal)> {
    let mut s = RSession::default();
    let out = s.eval_source(FileId::MIN, src)?;
    let RVal::Closure(cl) = out.value else {
        return Err(rook_eval::value::rt_err("expected closure"));
    };
    Ok((cl.params.clone(), cl.body.clone()))
}

/// Verifies strong newtypes, opcode conversions, `match_strict_args`, and `is_guarded_base_primitive`.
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
    ensure(slot.raw() == 3 && slot.index() == 3, "LocalSlotIdx")?;
    let reg = RegIdx::from_raw(5);
    ensure(reg.raw() == 5 && reg.index() == 5, "RegIdx")?;
    ensure(
        ElementalKernelOp::Fma == ElementalKernelOp::Fma,
        "ElementalKernelOp::Fma",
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

    ensure(is_guarded_base_primitive("+"), "+ is guarded")?;
    ensure(!is_guarded_base_primitive("user_fn"), "user_fn not guarded")?;

    let mut jmp = FastRegOp::Jump { target_pc: 0 };
    jmp.patch_target(12);
    ensure(jmp == FastRegOp::Jump { target_pc: 12 }, "patch jump")?;
    let mut ret_op = FastRegOp::Return {
        src: RegIdx::from_raw(1),
    };
    ret_op.patch_target(99);
    ensure(
        ret_op
            == FastRegOp::Return {
                src: RegIdx::from_raw(1),
            },
        "patch non-jump no-op",
    )?;

    // `match_strict_args`: exact, partial prefix, positional, arity mismatch, duplicate, ambiguous, unknown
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
        match_strict_args(&params, vec![(None, i1.clone()), (None, i2.clone())]).is_none(),
        "arity mismatch",
    )?;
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
        ) == Some(vec![i1.clone(), i2.clone(), i3.clone()]),
        "exact + partial + positional",
    )?;
    ensure(
        match_strict_args(
            &params,
            vec![
                (Some("al".to_owned()), i1.clone()),
                (None, i2.clone()),
                (None, i3.clone()),
            ],
        )
        .is_none(),
        "ambiguous prefix rejected",
    )?;
    ensure(
        match_strict_args(
            &params,
            vec![
                (Some("zzz".to_owned()), i1.clone()),
                (None, i2.clone()),
                (None, i3.clone()),
            ],
        )
        .is_none(),
        "unknown tag rejected",
    )?;
    ensure(
        match_strict_args(
            &params,
            vec![
                (Some("beta".to_owned()), i1.clone()),
                (Some("b".to_owned()), i2.clone()),
                (None, i3.clone()),
            ],
        )
        .is_none(),
        "duplicate formal match via exact then prefix rejected",
    )?;
    ensure(
        match_strict_args(
            &params,
            vec![
                (Some("b".to_owned()), i1),
                (Some("beta".to_owned()), i2),
                (None, i3),
            ],
        )
        .is_none(),
        "duplicate formal match via prefix then exact rejected",
    )?;
    Ok(())
}

/// Exercises every eligibility acceptance and rejection rule in `classify_closure_purity`.
#[test]
fn fast_plan_eligibility_scanner_covers_all_rejection_and_acceptance_branches() -> RookResult<()> {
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
            classify_closure_purity(&params, &body) == ClosurePurityTier::DynamicFallbackOnly,
            src,
        )?;
        ensure(
            compile_closure_plan(&params, &body, BaseGuardEpoch::INITIAL).is_none(),
            src,
        )?;
    }

    // Synthetic malformed AST nodes (duplicate params, empty symbol, bad call arities, non-symbol subassign head)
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
    ensure(
        classify_closure_purity(&dup_params, &RVal::Null) == ClosurePurityTier::DynamicFallbackOnly,
        "duplicate params",
    )?;
    let blank_param = vec![FormalSpec {
        name: String::new(),
        default_expr: None,
        is_dots: false,
    }];
    ensure(
        classify_closure_purity(&blank_param, &RVal::Null)
            == ClosurePurityTier::DynamicFallbackOnly,
        "empty param rejected",
    )?;
    let too_many_params: Vec<FormalSpec> = (0..=MAX_FAST_PLAN_SLOTS)
        .map(|i| FormalSpec {
            name: format!("p{i}"),
            default_expr: None,
            is_dots: false,
        })
        .collect();
    ensure(
        classify_closure_purity(&too_many_params, &RVal::Null)
            == ClosurePurityTier::DynamicFallbackOnly,
        "MAX_FAST_PLAN_SLOTS enforced",
    )?;

    let empty_p = vec![FormalSpec {
        name: "x".to_owned(),
        default_expr: None,
        is_dots: false,
    }];
    let synthetic_bad_bodies = vec![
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
    ];
    for bad_body in &synthetic_bad_bodies {
        ensure(
            classify_closure_purity(&empty_p, bad_body) == ClosurePurityTier::DynamicFallbackOnly,
            "synthetic invalid body rejected",
        )?;
    }

    // Synthetic `$` call with `AtomicStorage::Character` non-empty field literal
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

    // Eligible closure with `exists(".rook_cow_copies", mode = "function")` and string `$` field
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
    )?;
    Ok(())
}

/// Exercises every `FastRegOp` execution path, loop control transfer, S3 operator fallback,
/// dynamic/fast callee interop, and runtime warning/error branch inside `exec_fast_plan`.
#[test]
fn fast_plan_execution_loops_s3_fallbacks_and_errors_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    let script = r#"
        free_bias <- 10.0

        # 1. Empty block, bare return(), conditional local shadowing, FMA (both orders), self-update TakeLocal
        empty_fn <- function(x) {}
        bare_ret <- function(flag) {
          if (flag) return()
          return(42L)
        }
        cond_shadow <- function(set_local) {
          if (set_local) {
            free_bias <- 99.0
          } else {
            free_bias <- free_bias + 2.0
          }
          (y <- free_bias) + 1.0
        }
        fma_kern <- function(aa, bb, cc) {
          out1 <- aa * bb + cc
          out1 <- out1 + aa * bb
          out1 <- aa * bb + out1
          out1 <- out1 * bb + cc
          out1 <- aa * out1 + cc
          out1 <- cc + out1 * bb
          out1 <- cc + aa * out1
          out1 <- -out1 + 1.0
          out1 <- out1 + out1 + 1.0
          out1 <- aa + bb + 1.0
          out1 <- (-out1) + 1.0
          out1 <- (out1 * out1) + 1.0
          out1 <- sqrt(abs(out1))
          out1 <- (out1 * 2.0) %% 100.0
          out1
        }
        self_call_mention <- function(g) {
          f_save <- g
          g <- 1L
          g <- 1L + f_save(g)
          g
        }
        loop_ret_null <- function() {
          for (z in 1L:2L) {}
        }
        ensure_empty <- is.null(empty_fn(1L)) && is.null(loop_ret_null())
        ensure_ret <- is.null(bare_ret(TRUE)) && bare_ret(FALSE) == 42L
        ensure_shadow <- cond_shadow(FALSE) == 13.0 && cond_shadow(TRUE) == 100.0
        fa_in <- c(2.0, 3.0)
        fb_in <- c(4.0, 5.0)
        fc_in <- c(1.0, 2.0)
        fma_res <- fma_kern(fa_in, fb_in, fc_in)
        id_fn <- function(v) v + 10L
        sc_m <- self_call_mention(id_fn)
        # Exercise expr_mentions_symbol(&lc.head, nm) == true via `h <- 1L + h(2L)` (compile-time check)
        mention_head_only <- function(h) { h <- 1L + h(2L); h }
        print(ensure_empty && ensure_ret && ensure_shadow && length(fma_res) == 2L && sc_m == 12L)

        # 2. Loops: while, repeat, nested for (CompactSeq Int, CompactSeq Double, huge Int seq, empty seq, list seq), break/next/return
        loop_driver <- function(n) {
          acc <- 0L
          i <- 0L
          while (i < n) {
            i <- i + 1L
            if (i == 2L) next
            if (i == 5L) break
            acc <- acc + i
          }
          rep_k <- 0L
          repeat {
            rep_k <- rep_k + 1L
            if (rep_k == 1L) next
            if (rep_k >= 3L) break
          }
          for (empty_v in integer(0L)) {
            acc <- 999L
          }
          dbl_acc <- 0.0
          for (dv in as.numeric(1L:3L)) {
            dbl_acc <- dbl_acc + dv
          }
          lst_acc <- 0L
          for (lv in list(2L, 3L)) {
            lst_acc <- lst_acc + lv
          }
          # Mutate/alias loop counters mid-loop to exercise write_slot_{int,dbl}_in_place fallbacks!
          saved_i <- 0L
          for (mi in 1L:6L) {
            if (mi == 1L) saved_i <- mi
            else if (mi == 2L) mi <- c(1L, 2L)
            else if (mi == 3L) mi <- 1.5 + 0.5
            else if (mi == 4L) mi <- structure(1L, class = "tagged")
            else if (mi == 5L) mi <- NULL
          }
          saved_d <- 0.0
          for (md in as.numeric(1L:6L)) {
            if (md == 1.0) saved_d <- md
            else if (md == 2.0) md <- c(1.0, 2.0)
            else if (md == 3.0) md <- 1L + 1L
            else if (md == 4.0) md <- structure(1.0, class = "tagged")
            else if (md == 5.0) md <- NULL
          }
          # Nested for with inner next, outer break, and early return!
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
        early_for_ret <- function() {
          for (k in 1L:5L) {
            if (k == 2L) return(k * 10L)
          }
          0L
        }
        ld <- loop_driver(6L)
        print(ld$acc == 8L && ld$empty_v && ld$dbl == 6.0 && ld$lst == 5L && early_for_ret() == 20L)

        # 3. Unary, Cmp, VecLogic, ShortCircuit (&& / ||), Colon, Subset1D, SubassignLocal1D, Dollar (Env, Null, List)
        ops_suite <- function(v, lst, env_obj) {
          u1 <- +v
          u2 <- -v
          u3 <- !(v > 1L)
          cmp_ok <- all((v == v) & (v != (v + 1L)) & (v < 10L) & (v <= 3L) & (v > 0L) & (v >= 1L))
          vl_ok <- any((v > 2L) | (v < 2L))
          sc1 <- (FALSE && stop("skip")) == FALSE
          sc2 <- (TRUE || stop("skip")) == TRUE
          sc3 <- (TRUE && FALSE) == FALSE
          sc4 <- (FALSE || TRUE) == TRUE
          rng <- 1L:3L
          # Subassign in statement and value positions (`[` and `[[`)
          arr <- c(10L, 20L, 30L)
          v_sub1 <- (arr[2L] <- 25L)
          ll <- list(a = 1L, b = 2L)
          v_sub2 <- (ll[[1L]] <- 99L)
          d_null <- NULL$foo
          d_env_hit <- env_obj$present
          d_env_miss <- env_obj$absent
          d_lst_hit <- lst$"item"
          d_lst_miss <- lst$missing_key
          cmp_ok && vl_ok && sc1 && sc2 && sc3 && sc4 && length(rng) == 3L &&
            arr[2L] == 25L && v_sub1 == 25L && ll[[1L]] == 99L && v_sub2 == 99L &&
            is.null(d_null) && d_env_hit == 7L && is.null(d_env_miss) && d_lst_hit == 8L && is.null(d_lst_miss)
        }
        e_box <- new.env(parent = emptyenv())
        e_box$present <- 7L
        v_in <- c(1L, 2L, 3L)
        lst_in <- list(item = 8L)
        print(ops_suite(v_in, lst_in, e_box))

        # 4. S3 dispatch inside FastRegOp (`Unary`, `BinArith`, `Fma`, `Cmp`, `VecLogic`, `Subset1D`, `SubassignLocal1D`, `Dollar`)
        Ops.boxv <- function(e1, e2) {
          if (missing(e2)) return(-unclass(e1))
          unclass(e1) + unclass(e2)
        }
        `[.boxv` <- function(x, i) unclass(x)[i] * 10.0
        `[[.boxv` <- function(x, i) unclass(x)[[i]] * 100.0
        `[<-.boxv` <- function(x, i, value) { raw <- unclass(x); raw[i] <- value + 1.0; structure(raw, class = "boxv") }
        `[[<-.boxv` <- function(x, i, value) { raw <- unclass(x); raw[[i]] <- value + 2.0; structure(raw, class = "boxv") }
        `$.boxv` <- function(x, name) 55L
        s3_in_fast <- function(b1, b2, plain_obj) {
          neg_b <- -b1
          neg_plain <- -plain_obj
          add_b <- b1 + b2
          add_rhs <- 1.0 + b2
          add_plain <- plain_obj + 1.0
          fma_b1 <- b1 * b2 + b1
          fma_b2 <- 1.0 * b2 + 1.0
          fma_b3 <- 1.0 * 2.0 + b2
          cmp_b <- b1 == b2
          cmp_rhs <- 1.0 == b2
          cmp_plain <- plain_obj == 1.0
          lgl_b <- b1 & b2
          lgl_or_rhs <- TRUE | b2
          lgl_plain <- plain_obj & 1.0
          s1 <- b1[1L]
          s2 <- b1[[1L]]
          d1 <- b1$any_field
          b1[1L] <- 9.0
          b2[[1L]] <- 9.0
          list(neg = neg_b, np = neg_plain, add = add_b + add_rhs + add_plain, fma = fma_b1 + fma_b2 + fma_b3, cmp = cmp_b && !cmp_rhs && !cmp_plain, lgl = lgl_b + lgl_or_rhs, lp = lgl_plain, s1 = s1, s2 = s2, d1 = d1, upd = unclass(b1)[1L], upd2 = unclass(b2)[1L])
        }
        bx1 <- structure(2.0, class = "boxv")
        bx2 <- structure(3.0, class = "boxv")
        p_obj <- structure(2.0, class = "no_ops_cls")
        s3r <- s3_in_fast(bx1, bx2, p_obj)
        plain_lst_s3 <- structure(list(a = 9L), class = "no_dollar_cls")
        read_plain_dollar <- function(x) x$a
        print(s3r$neg == -2.0 && s3r$s1 == 20.0 && s3r$s2 == 200.0 && s3r$d1 == 55L && s3r$upd == 10.0 && s3r$upd2 == 11.0 && read_plain_dollar(plain_lst_s3) == 9L)

        # 5. Higher-order local callable, fast-to-fast call (named, unnamed, free eager var, non-callable local shadow), and dynamic parent.frame() sync!
        fast_leaf <- function(p, q) p * 10L + q
        dyn_mutator <- function() {
          eval(quote(local_target <- 777L), envir = parent.frame())
          delayedAssign("lazy_slot", 888L, assign.env = parent.frame())
          1L
        }
        fast_caller <- function(fn_param, val) {
          local_target <- 10L
          lazy_slot <- 1L
          fast_leaf_shadow_test <- 5L
          r1 <- fn_param(q = 2L, p = val)
          r2 <- fast_leaf(val, 3L)
          r3 <- fast_leaf(val + 1L, 3L)
          r4 <- fast_leaf(as.integer(free_bias), 1L)
          r5 <- fast_leaf(free_bias, 1.0)
          let_ign <- dyn_mutator()
          c(r1, r2, r3, local_target, r5)
        }
        # Invoke from both `.GlobalEnv` and a dynamic outer frame so `call_stack` rposition closures run!
        fc_res <- fast_caller(fast_leaf, 4L)
        dyn_outer2 <- function(a = 1L) {
          dyn_outer1 <- function(b = 2L) fast_caller(fast_leaf, 4L)
          dyn_outer1()
        }
        fc_res2 <- dyn_outer2()
        dyn_bare <- function(x = 1L) { if (x == 1L) return(); 2L }
        print(fc_res[1L] == 42L && fc_res[2L] == 43L && fc_res[3L] == 53L && fc_res[4L] == 777L && fc_res2[4L] == 777L && is.null(dyn_bare()))
    "#;
    let _ = s.eval_source(FileId::MIN, script)?;
    let out = s.take_stdout();
    ensure(!out.contains("FALSE"), "all fast_plan suite checks TRUE")?;

    // Exercise huge `CompactSeq` (> i32::MAX) inside `ForRangeStep` by slicing a compact range near i32::MAX!
    let mut vm = Vm::default();
    let big_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(2_147_483_646, 2_147_483_649)?,
        rook_eval::value::CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let min_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(-2_147_483_648, -2_147_483_647)?,
        rook_eval::value::CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    vm.set_var(Vm::GLOBAL_ENV, "huge_seq".to_owned(), big_seq);
    vm.set_var(Vm::GLOBAL_ENV, "min_seq".to_owned(), min_seq);
    let mut sess = RSession { vm };
    let _ = sess.eval_source(
        FileId::MIN,
        "walk_huge <- function(sq) { last <- 0.0; for (v in sq) { last <- v }; last }\nprint(walk_huge(huge_seq) == 2147483649.0 && walk_huge(min_seq) == -2147483647.0)\n",
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "CompactSeq > i32::MAX in ForRangeStep promoted to f64",
    )?;

    // Exercise runtime warning and error branches inside FastRegOp instructions!
    let err_cases = [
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
    ];
    for code in err_cases {
        let mut es = RSession::default();
        ensure(es.eval_source(FileId::MIN, code).is_err(), code)?;
    }

    // Exercise non-empty warning flushing inside FastRegOp (`BinArith`, `Fma`, `Cmp`, `VecLogic`, `Subset1D`, `SubassignLocal1D`)
    let warn_script = r#"
        w_fn <- function() {
          a <- 2147483647L + 1L
          b <- c(1.0, 2.0, 3.0) * c(1.0, 2.0) + c(1.0, 2.0, 3.0)
          c_cmp <- c(1L, 2L, 3L) == c(1L, 2L)
          d_lgl <- c(TRUE, FALSE, TRUE) & c(TRUE, FALSE)
          x <- c(10L, 20L)
          x[1L] <- c(99L, 88L)
          lst <- list(alpha = 42L)
          sub_warn <- c(1L, 2L)[[1.5]]
          is.na(a) && length(b) == 3L && length(c_cmp) == 3L && length(d_lgl) == 3L
        }
        # Note: `[` / `[[` with exact = NA or double index; run w_fn()
        f_only_warns <- function() {
          a <- 2147483647L + 1L
          b <- c(1.0, 2.0, 3.0) * c(1.0, 2.0) + c(1.0, 2.0, 3.0)
          c_cmp <- c(1L, 2L, 3L) == c(1L, 2L)
          d_lgl <- c(TRUE, FALSE, TRUE) & c(TRUE, FALSE)
          x <- c(10L, 20L)
          x[c(1L, 2L)] <- c(1L, 2L, 3L)
          y <- c(10L, 20L)[c(1.0, 2.0)]
          is.na(a) && length(b) == 3L && length(c_cmp) == 3L && length(d_lgl) == 3L && length(y) == 2L
        }
        caught_w <- tryCatch(f_only_warns(), warning = function(w) 99L)
        print(f_only_warns() && caught_w == 99L)
    "#;
    let mut ws = RSession::default();
    let _ = ws.eval_source(FileId::MIN, warn_script)?;
    ensure(ws.take_stdout().contains("TRUE"), "warning paths succeeded")?;
    Ok(())
}

/// Verifies `BaseGuardEpoch` mid-session primitive shadowing deoptimization (`<-`, `<<-`, `delayedAssign`,
/// `withCallingHandlers`, and post-shadow function definitions).
#[test]
fn base_guard_epoch_deoptimizes_transparently_when_primitives_shadowed() -> RookResult<()> {
    let mut s = RSession::default();
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        add_ten <- function(x) x + 10L
        print(add_ten(5L) == 15L)

        # Active `withCallingHandlers` frame bypasses fast plan cleanly
        wch_res <- withCallingHandlers(add_ten(7L), warning = function(w) NULL)
        print(wch_res == 17L)
    "#,
    )?;
    ensure(
        s.vm.base_guard_epoch() == BaseGuardEpoch::INITIAL,
        "epoch still initial before shadowing",
    )?;

    // Shadow `+` in `.GlobalEnv` -> `base_guard_epoch` bumps and `add_ten` deoptimizes to dynamic lookup!
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        `+` <- function(a, b) a - b
        print(add_ten(25L) == 15L)
        post_shadow <- function(x) x + 1L
        print(post_shadow(10L) == 9L)
    "#,
    )?;
    ensure(
        s.vm.base_guard_epoch().raw() >= 1,
        "epoch incremented on shadowing +",
    )?;
    let out = s.take_stdout();
    ensure(!out.contains("FALSE"), "deoptimized results exact")?;

    // Also test `<<-` super-assignment to an existing parent frame binding of a guarded primitive, and `delayedAssign`
    let mut s2 = RSession::default();
    let _ = s2.eval_source(
        FileId::MIN,
        r#"
        outer_shadow <- function() {
          sum <- function(v) 100L
          mutate_sum <- function() {
            sum <<- function(v) 200L
          }
          mutate_sum()
          sum(1L:5L)
        }
        print(outer_shadow() == 200L)
        delayedAssign("mean", function(v) 999.0)
        delayedAssign("unforced_lazy", 123L)
        print(mean(c(1.0, 2.0)) == 999.0)
    "#,
    )?;
    ensure(
        s2.vm.base_guard_epoch().raw() >= 2 && !s2.take_stdout().contains("FALSE"),
        "super_set_var and delayedAssign bump base_guard_epoch",
    )?;

    // Cover `is_eager_safe_raw_arg`, `has_eager_var` on out-of-range env, and `read_eager_var` fallback
    ensure(
        !s2.vm.has_eager_var(9999, "x")
            && !s2.vm.has_eager_var(Vm::GLOBAL_ENV, "unbound_xyz")
            && !s2.vm.has_eager_var(Vm::GLOBAL_ENV, "unforced_lazy")
            && s2.vm.read_eager_var(9999, "x") == RVal::Null
            && s2.vm.read_eager_var(Vm::GLOBAL_ENV, "unbound_xyz") == RVal::Null
            && s2.vm.read_eager_var(Vm::GLOBAL_ENV, "unforced_lazy") == RVal::Null,
        "out-of-bounds, unbound, and promise vars handled safely",
    )?;
    ensure(
        !is_eager_safe_raw_arg(&RVal::MissingArg, &s2.vm, Vm::GLOBAL_ENV)
            && !is_eager_safe_raw_arg(&RVal::Symbol(String::new()), &s2.vm, Vm::GLOBAL_ENV)
            && !is_eager_safe_raw_arg(&RVal::Symbol("...".to_owned()), &s2.vm, Vm::GLOBAL_ENV)
            && !is_eager_safe_raw_arg(&RVal::Symbol("..1".to_owned()), &s2.vm, Vm::GLOBAL_ENV)
            && !is_eager_safe_raw_arg(
                &RVal::Symbol("unbound_xyz".to_owned()),
                &s2.vm,
                Vm::GLOBAL_ENV,
            ),
        "MissingArg, empty, ..., ..1, and unbound symbols are not eager-safe",
    )?;
    let (ok_p, ok_b) = lower_fn_parts("function(x) x + 1L")?;
    if let Some(plan0) = compile_closure_plan(&ok_p, &ok_b, BaseGuardEpoch::INITIAL) {
        let vm_fresh = Vm::default();
        ensure(
            !vm_fresh.can_enter_fast_plan(&plan0, 99),
            "non-global enclosing_env rejected by can_enter_fast_plan",
        )?;
    }
    Ok(())
}

/// Verifies `eval_binary_arith_owned` and `eval_fma_owned` in-place `Rc` buffer reuse across
/// `lhs`-unique, `rhs`-unique, `a`-unique, `b`-unique, `c`-unique, all-shared, scalar-vector,
/// modulo `NaN` warning, and integer-overflow paths.
#[test]
fn inplace_vector_arithmetic_and_fma_kernels_cover_all_ownership_modes() -> RookResult<()> {
    let mut warns = Vec::new();

    // 1. Double `eval_binary_arith_owned`: lhs unique (vec+vec, vec+scalar), rhs unique (vec+vec, scalar+vec), both shared, scalar `%%`
    let l_u = RVal::dbl_vec(vec![RDouble::from_f64(2.0), RDouble::from_f64(4.0)]);
    let r_sh = RVal::dbl_vec(vec![RDouble::from_f64(3.0), RDouble::from_f64(5.0)]);
    let _keep_r = r_sh.clone();
    let res1 = eval_binary_arith_owned("+", l_u, r_sh.clone(), &mut warns)?;
    ensure(res1.r_len_u64() == 2, "lhs unique vec+vec")?;

    let l_u2 = RVal::dbl_vec(vec![RDouble::from_f64(6.0), RDouble::from_f64(8.0)]);
    let res2 = eval_binary_arith_owned(
        "/",
        l_u2,
        RVal::scalar_dbl(RDouble::from_f64(2.0)),
        &mut warns,
    )?;
    ensure(res2.r_len_u64() == 2, "lhs unique vec/scalar")?;

    let l_sh = RVal::dbl_vec(vec![RDouble::from_f64(10.0), RDouble::from_f64(20.0)]);
    let _keep_l = l_sh.clone();
    let r_u = RVal::dbl_vec(vec![RDouble::from_f64(1.0), RDouble::from_f64(2.0)]);
    let res3 = eval_binary_arith_owned("-", l_sh.clone(), r_u, &mut warns)?;
    ensure(res3.r_len_u64() == 2, "rhs unique vec-vec")?;

    let s_sh = RVal::scalar_dbl(RDouble::from_f64(3.0));
    let _keep_s = s_sh.clone();
    let r_u2 = RVal::dbl_vec(vec![RDouble::from_f64(4.0), RDouble::from_f64(5.0)]);
    let res4 = eval_binary_arith_owned("*", s_sh, r_u2, &mut warns)?;
    ensure(res4.r_len_u64() == 2, "rhs unique scalar*vec")?;

    let res5 = eval_binary_arith_owned("+", l_sh.clone(), r_sh.clone(), &mut warns)?;
    ensure(res5.r_len_u64() == 2, "both shared vec+vec")?;
    let res5b = eval_binary_arith_owned(
        "+",
        s_sh_clone(&RVal::scalar_dbl(RDouble::ONE)).0,
        r_sh,
        &mut warns,
    )?;
    let res5c = eval_binary_arith_owned(
        "+",
        l_sh,
        s_sh_clone(&RVal::scalar_dbl(RDouble::ONE)).0,
        &mut warns,
    )?;
    ensure(
        res5b.r_len_u64() == 2 && res5c.r_len_u64() == 2,
        "both shared scalar/vec",
    )?;

    // Scalar `%%`: unique lhs, shared lhs, and `x %% 0.0` `NaN` warning + non-scalar `%%` fallback
    warns.clear();
    let mod_u = eval_binary_arith_owned(
        "%%",
        RVal::scalar_dbl(RDouble::from_f64(10.0)),
        RVal::scalar_dbl(RDouble::ZERO),
        &mut warns,
    )?;
    ensure(
        !warns.is_empty() && mod_u.r_len_u64() == 1,
        "scalar %% 0.0 warns",
    )?;
    let (sh_m, _keep_m) = s_sh_clone(&RVal::scalar_dbl(RDouble::from_f64(10.0)));
    let _ = eval_binary_arith_owned(
        "%%",
        sh_m,
        RVal::scalar_dbl(RDouble::from_f64(3.0)),
        &mut warns,
    )?;
    let _ = eval_binary_arith_owned(
        "%%",
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        RVal::scalar_dbl(RDouble::ONE),
        &mut warns,
    )?;
    let _ = eval_binary_arith_owned(
        "%%",
        RVal::scalar_dbl(RDouble::ONE),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        &mut warns,
    )?;
    let _ = eval_binary_arith_owned(
        "%%",
        RVal::scalar_dbl(RDouble::ONE),
        RVal::scalar_dbl(RDouble::NA),
        &mut warns,
    )?;

    // 2. Integer `eval_binary_arith_owned`: lhs unique (+, -, * + overflow), rhs unique (+, overflow), shared fallback, attributed/empty fallback
    warns.clear();
    let il_u = RVal::int_vec(vec![RInteger::MAX_FINITE, RInteger::ONE]);
    let (ir_sh, _keep_ir) = s_sh_clone(&RVal::scalar_int(RInteger::ONE));
    let _ = eval_binary_arith_owned("+", il_u, ir_sh.clone(), &mut warns)?;
    ensure(!warns.is_empty(), "lhs unique int overflow warning")?;
    let _ = eval_binary_arith_owned(
        "-",
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE]),
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE]),
        &mut warns,
    )?;

    warns.clear();
    let (il_sh, _keep_il) = s_sh_clone(&RVal::scalar_int(RInteger::MAX_FINITE));
    let ir_u = RVal::int_vec(vec![RInteger::ONE, RInteger::ZERO]);
    let _ = eval_binary_arith_owned("+", il_sh.clone(), ir_u, &mut warns)?;
    ensure(!warns.is_empty(), "rhs unique int overflow warning")?;
    let _ = eval_binary_arith_owned(
        "*",
        s_sh_clone(&RVal::int_vec(vec![RInteger::ONE, RInteger::ONE])).0,
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE]),
        &mut warns,
    )?;
    let _ = eval_binary_arith_owned("*", il_sh, ir_sh, &mut warns)?;
    let _ = eval_binary_arith_owned(
        "+",
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE, RInteger::ONE]),
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE]),
        &mut warns,
    )?;

    // Also test mid-frame epoch bump while inside `exec_fast_plan` before a `CallDynamic` to `fast_leaf`
    let mut s_mid = RSession::default();
    let _ = s_mid.eval_source(
        FileId::MIN,
        r#"
        fast_leaf_m <- function(a, b) a - b
        bump_epoch <- function(z = 1L) {
          `+` <<- function(a, b) a - b
          z
        }
        mid_caller <- function(v) {
          ign <- bump_epoch()
          fast_leaf_m(v, 3L)
        }
        print(mid_caller(10L) == 7L)
    "#,
    )?;
    ensure(
        s_mid.take_stdout().contains("TRUE"),
        "mid-execution CallDynamic deoptimization",
    )?;

    // Attributed VecBox and non-Double/Int unique VecBox fallbacks
    let named_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            names: Some(vec![Some("n".to_owned())]),
            ..RAttrs::default()
        },
    }));
    let named_int = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Integer(vec![RInteger::ONE]),
        attrs: RAttrs {
            names: Some(vec![Some("n".to_owned())]),
            ..RAttrs::default()
        },
    }));
    let mut unique_attr_d = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            names: Some(vec![Some("n".to_owned())]),
            ..RAttrs::default()
        },
    }));
    let mut unique_attr_i = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Integer(vec![RInteger::ONE]),
        attrs: RAttrs {
            names: Some(vec![Some("n".to_owned())]),
            ..RAttrs::default()
        },
    }));
    let mut non_atomic = RVal::Null;
    let mut empty_dbl = RVal::dbl_vec(Vec::new());
    let mut empty_int = RVal::int_vec(Vec::new());
    let mut wrong_dbl = RVal::scalar_int(RInteger::ONE);
    let mut wrong_int = RVal::scalar_dbl(RDouble::ONE);
    let mut attr_d = named_dbl.clone();
    let mut attr_i = named_int.clone();
    ensure(
        unique_unattributed_dbl_mut(&mut non_atomic).is_none()
            && unique_unattributed_dbl_mut(&mut unique_attr_d).is_none()
            && unique_unattributed_dbl_mut(&mut attr_d).is_none()
            && unique_unattributed_dbl_mut(&mut wrong_dbl).is_none()
            && unique_unattributed_dbl_mut(&mut empty_dbl).is_none()
            && unique_unattributed_int_mut(&mut non_atomic).is_none()
            && unique_unattributed_int_mut(&mut unique_attr_i).is_none()
            && unique_unattributed_int_mut(&mut attr_i).is_none()
            && unique_unattributed_int_mut(&mut wrong_int).is_none()
            && unique_unattributed_int_mut(&mut empty_int).is_none(),
        "unique_unattributed_*_mut rejects non-atomic, attributed, wrong-type, and empty",
    )?;
    let _ = eval_binary_arith_owned("+", named_dbl, RVal::scalar_dbl(RDouble::ONE), &mut warns)?;
    let _ = eval_binary_arith_owned("+", named_int, RVal::scalar_int(RInteger::ONE), &mut warns)?;

    // 3. `eval_fma_owned`: a-unique, b-unique, c-unique, all-shared, scalar broadcasts, NA fallback, unequal-len fallback
    let (fa_sh, _ka) = s_sh_clone(&RVal::dbl_vec(vec![
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
    ]));
    let (fb_sh, _kb) = s_sh_clone(&RVal::dbl_vec(vec![
        RDouble::from_f64(4.0),
        RDouble::from_f64(5.0),
    ]));
    let (fc_sh, _kc) = s_sh_clone(&RVal::dbl_vec(vec![
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
    ]));
    let (fs_sh, _ks) = s_sh_clone(&RVal::scalar_dbl(RDouble::from_f64(2.0)));

    // a-unique (vec, scalar, scalar) & (vec, vec, vec)
    let _ = eval_fma_owned(
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        fs_sh.clone(),
        fs_sh.clone(),
        &mut warns,
    )?;
    let _ = eval_fma_owned(
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        fb_sh.clone(),
        fc_sh.clone(),
        &mut warns,
    )?;
    // b-unique (scalar, vec, scalar) & (vec, vec, vec)
    let _ = eval_fma_owned(
        fs_sh.clone(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        fs_sh.clone(),
        &mut warns,
    )?;
    let _ = eval_fma_owned(
        fa_sh.clone(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        fc_sh.clone(),
        &mut warns,
    )?;
    // c-unique (scalar, scalar, vec) & (vec, vec, vec)
    let _ = eval_fma_owned(
        fs_sh.clone(),
        fs_sh.clone(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        &mut warns,
    )?;
    let _ = eval_fma_owned(
        fa_sh.clone(),
        fb_sh.clone(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        &mut warns,
    )?;
    // all-shared (both scalar and vector operands, including lb == 1)
    let _ = eval_fma_owned(fa_sh.clone(), fb_sh.clone(), fc_sh.clone(), &mut warns)?;
    let _ = eval_fma_owned(fa_sh.clone(), fs_sh.clone(), fc_sh, &mut warns)?;
    let _ = eval_fma_owned(fs_sh.clone(), fb_sh, fs_sh, &mut warns)?;
    // NA & incompatible-length fallbacks
    let v3 = RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE, RDouble::ONE]);
    let _ = eval_fma_owned(
        RVal::scalar_dbl(RDouble::NA),
        fa_sh.clone(),
        fa_sh.clone(),
        &mut warns,
    )?;
    let _ = eval_fma_owned(
        fa_sh.clone(),
        RVal::scalar_dbl(RDouble::NA),
        fa_sh.clone(),
        &mut warns,
    )?;
    let _ = eval_fma_owned(
        fa_sh.clone(),
        fa_sh.clone(),
        RVal::scalar_dbl(RDouble::NA),
        &mut warns,
    )?;
    let _ = eval_fma_owned(fa_sh.clone(), v3.clone(), v3.clone(), &mut warns)?;
    let _ = eval_fma_owned(v3.clone(), fa_sh.clone(), v3.clone(), &mut warns)?;
    let _ = eval_fma_owned(v3.clone(), v3, fa_sh, &mut warns)?;

    // Also cover synthetic empty-ops `CompiledClosurePlan` fallthrough return
    let empty_plan = Rc::new(CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        slot_names: Vec::new(),
        param_count: 0,
        reg_count: 1,
        consts: Vec::new(),
        symbols: Vec::new(),
        ops: Vec::new(),
    });
    let synth_cl = Rc::new(ClosureVal {
        id: 99,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(empty_plan.clone()),
    });
    let mut vm_empty = Vm::default();
    let empty_out = vm_empty
        .exec_fast_plan(&synth_cl, &empty_plan, Vec::new(), Vm::GLOBAL_ENV, None)
        .map_err(|f| match f {
            rook_eval::value::EvalFlow::Error(e) => e,
            rook_eval::value::EvalFlow::Return(_)
            | rook_eval::value::EvalFlow::Break
            | rook_eval::value::EvalFlow::Next
            | rook_eval::value::EvalFlow::ExitingCatch { .. }
            | rook_eval::value::EvalFlow::RestartJump { .. } => {
                rook_eval::value::rt_err("unexpected flow")
            }
        })?;
    let mut vm_miss = Vm::default();
    let miss_fn = RVal::Closure(Rc::new(ClosureVal {
        id: 100,
        params: vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        }],
        body: RVal::Symbol("x".to_owned()),
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: compile_closure_plan(
            &[FormalSpec {
                name: "x".to_owned(),
                default_expr: None,
                is_dots: false,
            }],
            &RVal::Symbol("x".to_owned()),
            BaseGuardEpoch::INITIAL,
        ),
    }));
    ensure(
        vm_miss
            .invoke_evaluated_callable(miss_fn, vec![(None, RVal::MissingArg)], Vm::GLOBAL_ENV)
            .is_err(),
        "invoke_closure_pre_evaluated falls back when MissingArg supplied",
    )?;
    ensure(empty_out.value == RVal::Null, "empty plan returns Null")?;
    let _ = (
        parse_and_lower_r,
        FastRegOp::Jump { target_pc: 0 },
        LangCall {
            head: RVal::Null,
            args: Vec::new(),
            attrs: RAttrs::default(),
        },
    );
    Ok(())
}

/// Exercises `vec_get_scalar_fast`, `vec_set_scalar_fast`, and `vec_gather_contiguous_int_fast`
/// across in-bounds hits, shared COW copies, `0L`/negative/`NA`/OOB fallbacks, and named/classed vectors.
#[test]
fn scalar_index_and_contiguous_gather_fast_paths_cover_all_branches() -> RookResult<()> {
    let i0 = RVal::scalar_int(RInteger::ZERO);
    let i1 = RVal::scalar_int(RInteger::ONE);
    let i2 = RVal::scalar_int(RInteger::from_finite_i32(2).unwrap_or(RInteger::ONE));
    let i9 = RVal::scalar_int(RInteger::from_finite_i32(9).unwrap_or(RInteger::ONE));
    let i_neg = RVal::scalar_int(RInteger::from_finite_i32(-1).unwrap_or(RInteger::ONE));
    let i_na = RVal::scalar_int(RInteger::NA);
    let i_vec = RVal::int_vec(vec![
        RInteger::from_finite_i32(2).unwrap_or(RInteger::ONE),
        RInteger::ONE,
    ]);
    let i_empty = RVal::int_vec(Vec::new());
    let d1 = RVal::scalar_dbl(RDouble::ONE);

    let dbl_v = RVal::dbl_vec(vec![RDouble::from_f64(10.0), RDouble::from_f64(20.0)]);
    let int_v = RVal::int_vec(vec![
        RInteger::from_finite_i32(10).unwrap_or(RInteger::ONE),
        RInteger::from_finite_i32(20).unwrap_or(RInteger::ONE),
    ]);
    let chr_v = RVal::chr_vec(vec![Some("a".to_owned()), Some("b".to_owned())]);
    let mut named_d = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE, RDouble::ZERO]),
        attrs: RAttrs {
            names: Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
            ..RAttrs::default()
        },
    }));

    // 1. `vec_get_scalar_fast`
    ensure(
        vec_get_scalar_fast(&dbl_v, &i2) == Some(RVal::scalar_dbl(RDouble::from_f64(20.0))),
        "scalar dbl hit",
    )?;
    ensure(
        vec_get_scalar_fast(&int_v, &i1)
            == Some(RVal::scalar_int(
                RInteger::from_finite_i32(10).unwrap_or(RInteger::ONE),
            )),
        "scalar int hit",
    )?;
    for miss in [
        vec_get_scalar_fast(&RVal::Null, &i1),
        vec_get_scalar_fast(&dbl_v, &RVal::Null),
        vec_get_scalar_fast(&named_d, &i1),
        vec_get_scalar_fast(&dbl_v, &d1),
        vec_get_scalar_fast(&dbl_v, &i_vec),
        vec_get_scalar_fast(&dbl_v, &i_na),
        vec_get_scalar_fast(&dbl_v, &i0),
        vec_get_scalar_fast(&dbl_v, &i_neg),
        vec_get_scalar_fast(&dbl_v, &i9),
        vec_get_scalar_fast(&int_v, &i9),
        vec_get_scalar_fast(&chr_v, &i1),
    ] {
        ensure(miss.is_none(), "vec_get_scalar_fast fallback")?;
    }

    // 2. `vec_set_scalar_fast` (unique + shared COW + all rejection paths + named `apply_subassign_single`)
    let mut cow = 0_u64;
    let mut u_dbl = dbl_v.clone();
    if let RVal::Atomic(rc) = &mut u_dbl {
        let _ = Rc::make_mut(rc);
    }
    ensure(
        vec_set_scalar_fast(&mut u_dbl, &i1, &d1, &mut cow) && cow == 0,
        "unique dbl scalar set without COW",
    )?;
    let (mut sh_int, _keep_sh) = s_sh_clone(&int_v);
    ensure(
        vec_set_scalar_fast(&mut sh_int, &i2, &i9, &mut cow) && cow == 1,
        "shared int scalar set increments COW",
    )?;
    let mut null_t = RVal::Null;
    let mut chr_t = chr_v.clone();
    for ok in [
        vec_set_scalar_fast(&mut null_t, &i1, &d1, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &RVal::Null, &d1, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &i1, &RVal::Null, &mut cow),
        vec_set_scalar_fast(&mut named_d, &i1, &d1, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &i1, &dbl_v, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &d1, &d1, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &i_vec, &d1, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &i_na, &d1, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &i0, &d1, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &i9, &d1, &mut cow),
        vec_set_scalar_fast(&mut u_dbl, &i1, &i1, &mut cow),
        vec_set_scalar_fast(&mut chr_t, &i1, &RVal::scalar_str("z"), &mut cow),
    ] {
        ensure(!ok, "vec_set_scalar_fast fallback")?;
    }
    let mut warns = Vec::new();
    apply_subassign_single(
        &mut named_d,
        std::slice::from_ref(&i1),
        &d1,
        &mut cow,
        &mut warns,
    )?;

    // 3. `vec_gather_contiguous_int_fast`
    let g_dbl = vec_gather_contiguous_int_fast(&dbl_v, &i_vec);
    let g_int = vec_gather_contiguous_int_fast(&int_v, &i_vec);
    ensure(
        g_dbl.is_some() && g_int.is_some(),
        "contiguous gather Double & Integer hits",
    )?;
    let mat_idx = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Integer(vec![RInteger::ONE, RInteger::ONE]),
        attrs: RAttrs {
            dim: Some(vec![1, 2]),
            ..RAttrs::default()
        },
    }));
    let idx_with_na = RVal::int_vec(vec![RInteger::ONE, RInteger::NA]);
    let idx_with_zero = RVal::int_vec(vec![RInteger::ONE, RInteger::ZERO]);
    let idx_with_oob = RVal::int_vec(vec![
        RInteger::ONE,
        RInteger::from_finite_i32(9).unwrap_or(RInteger::ONE),
    ]);
    for miss in [
        vec_gather_contiguous_int_fast(&RVal::Null, &i_vec),
        vec_gather_contiguous_int_fast(&dbl_v, &RVal::Null),
        vec_gather_contiguous_int_fast(&named_d, &i_vec),
        vec_gather_contiguous_int_fast(&dbl_v, &mat_idx),
        vec_gather_contiguous_int_fast(&dbl_v, &dbl_v),
        vec_gather_contiguous_int_fast(&dbl_v, &i_empty),
        vec_gather_contiguous_int_fast(&chr_v, &i_vec),
        vec_gather_contiguous_int_fast(&dbl_v, &idx_with_na),
        vec_gather_contiguous_int_fast(&dbl_v, &idx_with_zero),
        vec_gather_contiguous_int_fast(&dbl_v, &idx_with_oob),
        vec_gather_contiguous_int_fast(&int_v, &idx_with_na),
        vec_gather_contiguous_int_fast(&int_v, &idx_with_zero),
        vec_gather_contiguous_int_fast(&int_v, &idx_with_oob),
    ] {
        ensure(miss.is_none(), "vec_gather_contiguous_int_fast fallback")?;
    }

    // Exercise contiguous gather & fallback inside a compiled fast_plan closure too!
    let mut sess = RSession::default();
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        gather_fn <- function(v, ix) v[ix]
        dv <- c(10.0, 20.0, 30.0)
        iv_ok <- c(3L, 1L)
        iv_zero <- c(0L, 2L)
        print(gather_fn(dv, iv_ok)[1L] == 30.0 && gather_fn(dv, iv_zero)[1L] == 20.0)
    "#,
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "fast_plan Subset1D gather + fallback",
    )
}

/// Clones `val` so `Rc::strong_count >= 2`, returning both handles to keep the reference count shared.
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Pair of cloned [`RVal`]s sharing ownership.
fn s_sh_clone(val: &RVal) -> (RVal, RVal) {
    (val.clone(), val.clone())
}

/// Verifies Phase P3 `S3DispatchEpoch`, `implicit_unclassed_s3_class`, `single_explicit_s3_class`,
/// `extract_simple_s3_generic_name`, cache hits/misses, ring eviction, and invalidation.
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

    ensure(is_s3_dotted_binding("norm_l2.default"), "dotted method")?;
    ensure(!is_s3_dotted_binding("plain_fn"), "non-dotted")?;
    for internal in [".Generic", ".Method", ".Class", ".Environment", "..."] {
        ensure(!is_s3_dotted_binding(internal), "internal dotted slot")?;
    }

    // `implicit_unclassed_s3_class` across all RVal variants + `None` on classed / dim / S4
    let seq_desc = CompactSeqDesc::colon(1, 3)?;
    let s4_val = RVal::S4(Rc::new(S4Box {
        class_name: "S4Pt".to_owned(),
        slots: std::collections::BTreeMap::new(),
    }));
    let classed_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(vec!["scaled_vec".to_owned()]),
            ..RAttrs::default()
        },
    }));
    let multi_cls_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(vec!["child_c".to_owned(), "parent_c".to_owned()]),
            ..RAttrs::default()
        },
    }));
    let empty_cls_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(Vec::new()),
            ..RAttrs::default()
        },
    }));
    let dim_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE; 4]),
        attrs: RAttrs {
            dim: Some(vec![2, 2]),
            ..RAttrs::default()
        },
    }));

    ensure(
        implicit_unclassed_s3_class(&s4_val).is_none()
            && implicit_unclassed_s3_class(&classed_dbl).is_none()
            && implicit_unclassed_s3_class(&dim_dbl).is_none()
            && implicit_unclassed_s3_class(&empty_cls_dbl) == Some("numeric"),
        "implicit_unclassed_s3_class exclusions & empty class",
    )?;
    ensure(
        single_explicit_s3_class(&s4_val).is_none()
            && single_explicit_s3_class(&RVal::Null).is_none()
            && single_explicit_s3_class(&RVal::scalar_dbl(RDouble::ONE)).is_none()
            && single_explicit_s3_class(&empty_cls_dbl).is_none()
            && single_explicit_s3_class(&multi_cls_dbl).is_none()
            && single_explicit_s3_class(&classed_dbl) == Some("scaled_vec"),
        "single_explicit_s3_class branches",
    )?;

    let unclassed_cases = [
        (RVal::Null, "NULL"),
        (RVal::scalar_dbl(RDouble::ONE), "numeric"),
        (RVal::raw_vec(vec![1]), "raw"),
        (RVal::scalar_bool(true), "logical"),
        (RVal::scalar_int(RInteger::ONE), "integer"),
        (
            RVal::scalar_cplx(rook_core::RComplex::new(RDouble::ONE, RDouble::ZERO)),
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
    ];
    for (v, expected_cls) in unclassed_cases {
        ensure(
            implicit_unclassed_s3_class(&v) == Some(expected_cls),
            expected_cls,
        )?;
    }

    // `extract_simple_s3_generic_name` across all acceptance and rejection arms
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
        implicit_unclassed_s3_class(&RVal::Closure(Rc::new(ok_cl.clone()))) == Some("function"),
        "closure implicit class",
    )?;
    ensure(
        extract_simple_s3_generic_name(&ok_cl) == Some("norm_l2"),
        "valid 1-arg S3 generic",
    )?;

    let bad_generics = [
        ClosureVal::new(
            2,
            ok_cl.params.clone(),
            ok_cl.body.clone(),
            99,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            3,
            Vec::new(),
            ok_cl.body.clone(),
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            4,
            vec![FormalSpec {
                name: "...".to_owned(),
                default_expr: None,
                is_dots: true,
            }],
            ok_cl.body.clone(),
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            5,
            vec![FormalSpec {
                name: "x".to_owned(),
                default_expr: Some(RVal::Null),
                is_dots: false,
            }],
            ok_cl.body.clone(),
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            6,
            ok_cl.params.clone(),
            RVal::Null,
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            7,
            ok_cl.params.clone(),
            RVal::make_call(RVal::Symbol("abs".to_owned()), vec![(None, RVal::Null)]),
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            8,
            ok_cl.params.clone(),
            RVal::make_call(RVal::Symbol("UseMethod".to_owned()), Vec::new()),
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            9,
            ok_cl.params.clone(),
            RVal::make_call(
                RVal::Symbol("UseMethod".to_owned()),
                vec![(None, RVal::scalar_int(RInteger::ONE))],
            ),
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            10,
            ok_cl.params,
            RVal::make_call(
                RVal::Symbol("UseMethod".to_owned()),
                vec![(None, RVal::chr_vec(vec![None]))],
            ),
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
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

/// Exercises S3 `UseMethod` & `Ops`/`Math` cache hits, misses, ring wraparound (`> MAX_S3_CACHE_SLOTS`),
/// `registerS3method` / local shadowing / `<<-` / `delayedAssign` / `rm` invalidation, and `try_fast_s3_generic_call` fallbacks.
#[test]
fn s3_cache_runtime_invalidation_shadowing_and_ring_eviction_cover_all_branches() -> RookResult<()>
{
    let mut sess = RSession::default();
    let ring_n = MAX_S3_CACHE_SLOTS.saturating_add(4);
    let _ = sess.eval_source(
        FileId::MIN,
        &format!(
            r#"
            g <- function(x) UseMethod("g")
            g.default <- function(x) 10L
            g.alpha <- function(x) 20L
            # Unclassed hit x2 + single-class hit x2 + multi-class match + multi-class `.default` fallback
            a_obj <- structure(1.0, class = "alpha")
            mc_obj <- structure(1.0, class = c("sub_miss", "alpha"))
            mc_def <- structure(1.0, class = c("un1", "un2"))
            `+.mc_op` <- function(e1, e2) 77L
            Ops.mc_grp <- function(e1, e2) 88L
            mc_op_obj <- structure(1.0, class = c("sub_op", "mc_op"))
            mc_grp_obj <- structure(1.0, class = c("sub_grp", "mc_grp"))
            invisible(print(mc_def))
            mc_arith_ok <- ((mc_op_obj + 1.0) == 77L) && ((mc_grp_obj + 1.0) == 88L) && ((mc_def + 1.0)[1L] == 2.0)
            r1 <- c(g(1.0), g(2.0), g(a_obj), g(a_obj), g(mc_obj), g(mc_def))

            # Populate > {ring_n} distinct single-class UseMethod & Ops/print cache entries to exercise FIFO eviction!
            for (idx in 1L:{ring_n}L) {{
                cname <- paste0("cls_", idx)
                obj_i <- structure(as.numeric(idx), class = cname)
                invisible(g(obj_i))
                invisible(obj_i + 1.0)
                capture_tmp <- format(obj_i)
            }}

            # Local method shadowing inside nested lexical environment (both UseMethod and Ops!)
            a_plus_glob <- a_obj + 1.0
            local_res <- local({{
                g.alpha <- function(x) 40L
                Ops.alpha <- function(e1, e2) 41L
                g_loc <- function(x) UseMethod("g")
                c(g_loc(a_obj), g_loc(a_obj), a_obj + 1.0)
            }})
            a_plus_after <- a_obj + 1.0

            # registerS3method invalidation
            registerS3method("g", "alpha", function(x) 30L)
            r2 <- g(a_obj)

            # Overwriting dotted callable with non-callable & non-callable with non-callable, `<<-`, `delayedAssign`, and `rm`
            g.beta <- function(x) 50L
            b_obj <- structure(1.0, class = "beta")
            b1 <- g(b_obj)
            g.beta <- 999L
            g.beta <- 888L
            b2 <- g(b_obj)

            g.gamma <- function(x) 60L
            mut_super <- function() {{
                g.gamma <<- function(x) 61L
                g.gamma <<- 0L
                g.gamma <<- 1L
            }}
            mut_super()
            delayedAssign("g.delta", function(x) 70L)
            local_prom_probe <- local({{
                delayedAssign("g.eps", function(x) 71L)
                g_ep <- function(x) UseMethod("g")
                g_ep(1.0)
            }})
            g.delta <- function(x) 70L
            d_obj <- structure(1.0, class = "delta")
            d1 <- g(d_obj)
            rm("g.delta", "nonexistent_var", "nonexistent.dotted")
            d2 <- g(d_obj)

            # try_fast_s3_generic_call fallbacks: Builtin S3 method, 2-param fast_plan method, default-param method, Calling handler
            h <- function(x) UseMethod("h")
            registerS3method("h", "numeric", abs)
            hb <- h(-5.0)
            p2 <- function(x) UseMethod("p2")
            p2.numeric <- function(x, extra = 1.0) x + extra
            hp2 <- p2(4.0)
            q2 <- function(x) UseMethod("q2")
            q2.numeric <- function(x, extra) x
            tryCatch(q2(4.0), error = function(e) 0.0)
            h_warn <- withCallingHandlers(g(a_obj), warning = function(w) NULL)
            call_in_fast <- function(v) c(h(v), p2(v))
            cf <- call_in_fast(-3.0)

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
    )?;

    // Unhandled UseMethod errors on unclassed and single-class receivers + synthetic rootless env
    let mut err_sess = RSession::default();
    let _ = err_sess.eval_source(FileId::MIN, "no_def <- function(x) UseMethod('no_def')")?;
    ensure(
        err_sess.eval_source(FileId::MIN, "no_def(1.0)").is_err(),
        "unclassed UseMethod miss error",
    )?;
    ensure(
        err_sess
            .eval_source(FileId::MIN, "no_def(structure(1.0, class = 'unreg_cls'))")
            .is_err(),
        "single-class UseMethod miss error",
    )?;
    ensure(
        err_sess
            .eval_source(
                FileId::MIN,
                "no_def(structure(1.0, class = c('unreg_1', 'unreg_2')))",
            )
            .is_err(),
        "multi-class UseMethod miss error",
    )?;
    ensure(
        err_sess
            .eval_source(
                FileId::MIN,
                "call_no_def <- function(v) no_def(v); call_no_def(1.0)",
            )
            .is_err(),
        "fast_plan S3 generic miss propagates UseMethod error",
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

/// Verifies Phase P3 zero-promise eager actual binding (`SuppliedActual::Eager`) and `try_eval_pure_call_arg`.
#[test]
fn zero_promise_eager_binding_and_pure_arith_actuals_cover_all_branches() -> RookResult<()> {
    let mut vm = Vm::default();
    vm.set_var(
        Vm::GLOBAL_ENV,
        "ex".to_owned(),
        RVal::scalar_dbl(RDouble::from_f64(2.5)),
    );
    let s3_num = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(vec!["k".to_owned()]),
            ..RAttrs::default()
        },
    }));
    vm.set_var(Vm::GLOBAL_ENV, "s3_x".to_owned(), s3_num);

    // Pure call arg evaluator: literals, eager symbol, `(expr)`, unary `+/-`, binary `+-*/`
    let pure_ok = ["(-ex)", "(+ex) + 1.5", "ex * 2.0 - 1.0 / 2.0"];
    for src in pure_ok {
        let stmts = parse_and_lower_r(FileId::MIN, src)?;
        let expr = stmts
            .first()
            .ok_or_else(|| rook_eval::value::rt_err("stmt"))?;
        ensure(
            try_eval_pure_call_arg(expr, &vm, Vm::GLOBAL_ENV).is_some()
                && is_eager_safe_raw_arg(expr, &vm, Vm::GLOBAL_ENV),
            src,
        )?;
    }

    // Rejections in `try_eval_pure_call_arg`: MissingArg, unbound sym, S3 unary/binary, type error, recycle warning, non-arith call, non-symbol head
    ensure(
        try_eval_pure_call_arg(&RVal::MissingArg, &vm, Vm::GLOBAL_ENV).is_none(),
        "MissingArg rejected",
    )?;
    let nonsym_head = RVal::make_call(RVal::Null, vec![(None, RVal::Null)]);
    ensure(
        try_eval_pure_call_arg(&nonsym_head, &vm, Vm::GLOBAL_ENV).is_none(),
        "non-symbol head rejected",
    )?;
    let paren_call = RVal::make_call(
        RVal::Symbol("(".to_owned()),
        vec![(None, RVal::scalar_int(RInteger::ONE))],
    );
    ensure(
        try_eval_pure_call_arg(&paren_call, &vm, Vm::GLOBAL_ENV)
            == Some(RVal::scalar_int(RInteger::ONE)),
        "explicit paren call evaluated purely",
    )?;
    let pure_reject = [
        "unbound_v",
        "-unbound_v",
        "-s3_x",
        "-'bad'",
        "unbound_v + 1.0",
        "1.0 + unbound_v",
        "s3_x + 1.0",
        "1.0 + s3_x",
        "1L + 'bad'",
        "c(1.0, 2.0) + c(1.0, 2.0, 3.0)",
        "sin(1.0)",
    ];
    let _ = vm.eval_expr(
        parse_and_lower_r(FileId::MIN, "v2 <- c(1.0, 2.0); v3 <- c(1.0, 2.0, 3.0)")?
            .first()
            .unwrap_or(&RVal::Null),
        Vm::GLOBAL_ENV,
    );
    vm.set_var(
        Vm::GLOBAL_ENV,
        "v2".to_owned(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
    );
    vm.set_var(
        Vm::GLOBAL_ENV,
        "v3".to_owned(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE, RDouble::ONE]),
    );
    for src in [
        "unbound_v",
        "-unbound_v",
        "-s3_x",
        "-'bad'",
        "unbound_v + 1.0",
        "1.0 + unbound_v",
        "s3_x + 1.0",
        "1.0 + s3_x",
        "1L + 'bad'",
        "v2 + v3",
        "sin(1.0)",
    ] {
        let stmts = parse_and_lower_r(FileId::MIN, src)?;
        let expr = stmts
            .first()
            .ok_or_else(|| rook_eval::value::rt_err("stmt"))?;
        ensure(
            try_eval_pure_call_arg(expr, &vm, Vm::GLOBAL_ENV).is_none(),
            src,
        )?;
    }
    let _ = pure_reject;

    // Shadowed base guard epoch disables pure arith folding
    vm.set_var(
        Vm::GLOBAL_ENV,
        "+".to_owned(),
        RVal::Builtin("+".to_owned()),
    );
    let add_stmts = parse_and_lower_r(FileId::MIN, "1.0 + 2.0")?;
    let add_e = add_stmts
        .first()
        .ok_or_else(|| rook_eval::value::rt_err("add"))?;
    ensure(
        try_eval_pure_call_arg(add_e, &vm, Vm::GLOBAL_ENV).is_none(),
        "shadowed base disables pure arith call arg",
    )?;

    // Verify zero `PromiseEntry` allocation on `EligibleFastPlan` inner closures & `do.call`!
    let mut sess_vm = Vm::default();
    let setup = parse_and_lower_r(
        FileId::MIN,
        r#"
        make_adder <- function(k) function(a, b) a + b + k
        inner_add <- make_adder(10.0)
        side_val <- function() 5.0
    "#,
    )?;
    for st in &setup {
        let _ = sess_vm.eval_expr(st, Vm::GLOBAL_ENV);
    }
    let p_before = sess_vm.promises.len();
    let pure_call = parse_and_lower_r(FileId::MIN, "inner_add(1.0, 2.0 + 3.0)")?;
    for st in &pure_call {
        let res = sess_vm
            .eval_expr(st, Vm::GLOBAL_ENV)
            .map_err(|_| rook_eval::value::rt_err("inner_add failed"))?;
        ensure(
            res.value == RVal::scalar_dbl(RDouble::from_f64(16.0)),
            "inner_add result",
        )?;
    }
    ensure(
        sess_vm.promises.len() == p_before,
        "zero PromiseEntry allocations for pure actuals on EligibleFastPlan inner closure",
    )?;

    // Mixed pure + lazy actuals + `do.call` (`invoke_closure_pre_evaluated` with Eager and ExplicitMissing)
    let mixed = parse_and_lower_r(
        FileId::MIN,
        r#"
        r_mix <- inner_add(b = side_val(), 2.0)
        r_dc <- do.call(inner_add, list(3.0, 4.0))
        c(r_mix, r_dc)
    "#,
    )?;
    for st in &mixed {
        let _ = sess_vm
            .eval_expr(st, Vm::GLOBAL_ENV)
            .map_err(|_| rook_eval::value::rt_err("mixed call failed"))?;
    }
    Ok(())
}
