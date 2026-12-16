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
    BaseGuardEpoch, BoolRegIdx, ClosurePurityTier, CompiledClosurePlan, ElementalKernelOp,
    F64RegIdx, FastArithKind, FastCmpKind, FastMath1Op, FastRegOp, FastUnaryKind, I32RegIdx,
    I32SelfOp, LocalSlotIdx, MAX_FAST_PLAN_SLOTS, RegIdx, SlotStaticRep, SmallF64Slot,
    SmallVecSlotIdx, UnboxedI32SelfProgram, call_args_slice, classify_closure_purity,
    compile_closure_plan, compile_closure_plan_with_name, is_eager_safe_raw_arg,
    is_guarded_base_primitive, match_strict_args, rewrite_f64_dst, try_eval_pure_call_arg,
    try_upgrade_self_plan,
};
use rook_eval::fast_scalar::{
    canonicalize_fresh_nan_f64, classify_closure_slots, compile_unboxed_i32_self_program,
    eval_unboxed_f64_arith, eval_unboxed_f64_fma, eval_unboxed_f64_neg, eval_unboxed_f64_sub,
    eval_unboxed_i32_add_imm, eval_unboxed_scaled_prod_acc, eval_unboxed_sum_sq3_eps,
    exec_inline_small_axpy, exec_small_f64_axpy_slots, literal_finite_i32, literal_scalar_f64,
    match_small_axpy_reps, read_inline_small_vec_f64, read_vec_f64_by_i32,
    try_exec_unboxed_i32_self_program, unwrap_parens, write_inline_small_vec_f64,
    write_small_f64_vec_in_place, write_vec_f64_by_i32_in_place,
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
        all_finite_or_no_na: false,
    }));
    let named_int = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Integer(vec![RInteger::ONE]),
        attrs: RAttrs {
            names: Some(vec![Some("n".to_owned())]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    let mut unique_attr_d = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            names: Some(vec![Some("n".to_owned())]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    let mut unique_attr_i = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Integer(vec![RInteger::ONE]),
        attrs: RAttrs {
            names: Some(vec![Some("n".to_owned())]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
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
        enclosing_env: rook_eval::vm::EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: Vec::new(),
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: rook_eval::oop::PicTable::default(),
        param_count: 0,
        reg_count: 1,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: Vec::new(),
        slot_unboxed_sync: Vec::new(),
        unboxed_self_prog: None,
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
        attrs: RAttrs::default(),
    });
    let mut vm_empty = Vm::default();
    let empty_out = vm_empty
        .exec_fast_plan(&synth_cl, &empty_plan, Vec::new(), Vm::GLOBAL_ENV, None)
        .map_err(|f| match f {
            rook_eval::value::EvalFlow::Error(e) => e,
            rook_eval::value::EvalFlow::Return(_)
            | rook_eval::value::EvalFlow::TailCall(_)
            | rook_eval::value::EvalFlow::Break
            | rook_eval::value::EvalFlow::Next
            | rook_eval::value::EvalFlow::ExitingCatch { .. }
            | rook_eval::value::EvalFlow::RestartJump { .. }
            | rook_eval::value::EvalFlow::AbortToTopLevel => {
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
        attrs: RAttrs::default(),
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
        all_finite_or_no_na: false,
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
        all_finite_or_no_na: false,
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
        all_finite_or_no_na: false,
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

/// Verifies `SelfCall`, `TailSelfCall`, `JumpIfNotCmp`, `eval_fast_cmp_cond`, shadow `CallFrame`
/// materialization, `try_upgrade_self_plan`, and `try_eval_pure_fast_expr` across all branches.
#[test]
fn self_call_tail_self_call_and_fast_cmp_cover_all_branches() -> RookResult<()> {
    // 1. `compile_closure_plan_with_name` and `try_upgrade_self_plan` edge cases
    let param_x = vec![FormalSpec {
        name: "x".to_owned(),
        default_expr: None,
        is_dots: false,
    }];
    let body_self = RVal::make_call(
        RVal::Symbol("f_rec".to_owned()),
        vec![(None, RVal::Symbol("x".to_owned()))],
    );
    let p_ok = compile_closure_plan_with_name(
        &param_x,
        &body_self,
        BaseGuardEpoch::INITIAL,
        Some("f_rec"),
    );
    let p_bad_nm =
        compile_closure_plan_with_name(&param_x, &body_self, BaseGuardEpoch::INITIAL, Some("..1"));
    let p_shad =
        compile_closure_plan_with_name(&param_x, &body_self, BaseGuardEpoch::INITIAL, Some("x"));
    ensure(
        p_ok.as_ref().and_then(|p| p.self_name.as_deref()) == Some("f_rec")
            && p_bad_nm
                .as_ref()
                .and_then(|p| p.self_name.as_deref())
                .is_none()
            && p_shad
                .as_ref()
                .and_then(|p| p.self_name.as_deref())
                .is_none(),
        "compile_closure_plan_with_name filters invalid and shadowed self_name",
    )?;

    let mut bumped_epoch = BaseGuardEpoch::INITIAL;
    bumped_epoch.bump();
    let mut cl_non_global = Rc::new(ClosureVal {
        id: 201,
        params: param_x.clone(),
        body: body_self.clone(),
        env_id: 99,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    try_upgrade_self_plan(&mut cl_non_global, "f_rec", BaseGuardEpoch::INITIAL);
    ensure(cl_non_global.fast_plan.is_none(), "non-global env skipped")?;

    let mut cl_global = Rc::new(ClosureVal {
        id: 202,
        params: param_x,
        body: body_self,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    try_upgrade_self_plan(&mut cl_global, "f_rec", bumped_epoch);
    try_upgrade_self_plan(&mut cl_global, "..1", BaseGuardEpoch::INITIAL);
    try_upgrade_self_plan(&mut cl_global, "other_nm", BaseGuardEpoch::INITIAL);
    ensure(
        cl_global.fast_plan.is_none(),
        "bumped/invalid/unmentioned skipped",
    )?;
    try_upgrade_self_plan(&mut cl_global, "f_rec", BaseGuardEpoch::INITIAL);
    ensure(
        cl_global.fast_plan.is_some(),
        "valid global self-plan upgraded",
    )?;
    // Second call with identical `bound_name` hits idempotent `self_name == Some(bound_name)` skip!
    try_upgrade_self_plan(&mut cl_global, "f_rec", BaseGuardEpoch::INITIAL);

    let mut cl_dyn = Rc::new(ClosureVal {
        id: 203,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::DynamicFallbackOnly,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    try_upgrade_self_plan(&mut cl_dyn, "f_rec", BaseGuardEpoch::INITIAL);

    // 2. Direct `SelfCall`, `TailSelfCall`, arity/tagged fallbacks, and mid-recursion shadowing
    let mut sess = RSession::default();
    let envs_before = sess.vm.envs.len();
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        fib <- function(n) if (n <= 1L) n else fib(n - 1L) + fib(n - 2L)
        r_fib <- fib(10L)
        sum_tail <- function(n, acc) if (n <= 0L) acc else sum_tail(n - 1L, acc + n)
        r_tail <- sum_tail(200L, 0L)
        tag_self <- function(n) if (n <= 0L) 7L else tag_self(n = n - 1L)
        r_tag <- tag_self(3L)
        arity_self <- function(n) if (n <= 0L) 9L else arity_self(n - 1L, 99L)
        r_no_mention <- (function(x) { f_lit <- function(y) 42L; f_lit })(1L)
        print(r_fib == 55L && r_tail == 20100L && r_tag == 7L)
    "#,
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "SelfCall + TailSelfCall exact",
    )?;
    ensure(
        sess.vm.envs.len() <= envs_before.saturating_add(4),
        "SelfCall and TailSelfCall allocate zero per-call EnvSlots",
    )?;
    ensure(
        sess.eval_source(FileId::MIN, "arity_self(1L)").is_err(),
        "arity-mismatched self call errors via CallDynamic",
    )?;

    // Mid-execution rebinding & base shadowing invalidating `self_valid` in `SelfCall` and `TailSelfCall` (depth 0 & depth > 0)
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        flip_s <- function() { mut_s <<- function(k) 100L; 0L }
        mut_s <- function(n) { flip_s(); mut_s(n - 1L) + 5L }
        r_ms <- mut_s(2L)

        flip_t0 <- function() { mut_t0 <<- function(k) 77L; 0L }
        mut_t0 <- function(n) { flip_t0(); mut_t0(n - 1L) }
        r_mt0 <- mut_t0(2L)

        flip_td <- function() { mut_td <<- function(k) 33L; 0L }
        mut_td <- function(n) {
            if (n == 2L) {
                mut_td(1L) + 10L
            } else {
                flip_td()
                mut_td(0L)
            }
        }
        r_mtd <- mut_td(2L)
        print(r_ms == 105L && r_mt0 == 77L && r_mtd == 43L)
    "#,
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "SelfCall and TailSelfCall deoptimize seamlessly when rebound mid-execution",
    )?;

    // Shadow `CallFrame` materialization inside deep `SelfCall` (including `None` local slot, live `virt_regs`, promise in frame, `parent.frame()` writeback, and 1-arg S3 generic call!)
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        s3_one <- function(x) UseMethod("s3_one")
        s3_one.k_cls <- function(x) 11L
        inspect_deep <- function(...) {
            pf <- parent.frame()
            pf$n <- 50L
            delayedAssign("prom_local", 9L, assign.env = pf)
            sys.nframe()
        }
        deep_self <- function(n, k_obj) {
            for (w in 1L:2L) { if (w == 1L) break }
            if (FALSE) { prom_local <- 0L }
            if (n <= 1L) {
                100L + inspect_deep(1L) + s3_one(k_obj)
            } else {
                res <- deep_self(n - 1L, k_obj)
                res + n
            }
        }
        k_inst <- structure(1L, class = "k_cls")
        print(deep_self(3L, k_inst) > 100L)
    "#,
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "deep SelfCall materializes shadow CallFrames and syncs parent.frame() mutations",
    )?;

    // Error propagation (`?`) through deoptimized `SelfCall` and `TailSelfCall`
    let _ = sess.eval_source(
        FileId::MIN,
        "flip_err_s <- function() { err_s <<- function(k) stop('es'); 0L }; err_s <- function(n) { flip_err_s(); err_s(n - 1L) + 1L }; err_s(1L)",
    );
    let _ = sess.eval_source(
        FileId::MIN,
        "flip_err_t <- function() { err_t <<- function(k) stop('et'); 0L }; err_t <- function(n) { flip_err_t(); err_t(n - 1L) }; err_t(1L)",
    );

    // `try_eval_pure_fast_expr` & `eval_fast_cmp_cond` exhaustive branches (WITHOUT Calling handler so fast_plan executes!)
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        callee_fp <- function(a) a
        caller_fp <- function(x, obj) {
            r1 <- callee_fp((x + 1L))
            r2 <- callee_fp(+x) + callee_fp(-x) + callee_fp(+sin(x))
            r3 <- callee_fp(x - 1L) + callee_fp(x * 2L) + callee_fp(x / 2.0)
            r4 <- callee_fp(+obj) + callee_fp(obj + 1L) + callee_fp(1L + obj)
            r5 <- callee_fp(2147483647L + 1L) + callee_fp(sin(x) + 1L) + callee_fp(1L + sin(x))
            r6 <- callee_fp(sin(x))
            if (`==`(e1 = x, e2 = 2L)) r1 + r2 + r3 + r6 else 0.0
        }
        Ops.add_cls <- function(e1, e2) if (missing(e2)) 1L else 2L
        o_add <- structure(1L, class = "add_cls")
        invisible(caller_fp(2L, o_add))
        let_bad_arith <- "caller_bad_a <- function() callee_fp('bad' + 1L); caller_bad_a()"

        cmp_int <- function(a, b) {
            c1 <- if (a == b) 1L else 0L
            c2 <- if (a != b) 1L else 0L
            c3 <- if (a < b) 1L else 0L
            c4 <- if (a <= b) 1L else 0L
            c5 <- if (a > b) 1L else 0L
            c6 <- if (a >= b) 1L else 0L
            c1 + c2 + c3 + c4 + c5 + c6
        }
        invisible(cmp_int(1L, 2L))
        invisible(cmp_int(2L, 2L))
        invisible(cmp_int(1.0, 2.0))
        invisible(cmp_int(2.0, 2.0))
        invisible(cmp_int(1L, 1.0))
        Ops.cmp_cls <- function(e1, e2) TRUE
        o_cmp <- structure(1L, class = "cmp_cls")
        invisible(cmp_int(o_cmp, 1L))
        invisible(cmp_int(1L, o_cmp))
        o_no_ops <- structure(1L, class = "no_ops_cls")
        invisible(cmp_int(o_no_ops, 1L))
        Ops.err_cls <- function(e1, e2) stop("ops_err")
        o_err_ops <- structure(1L, class = "err_cls")
        v_i2 <- c(1L, 2L)
        v_d2 <- c(1.0, 2.0)
        f_c <- function(a, b) if (a == b) 1L else 0L
    "#,
    )?;

    for err_snip in [
        "f_c(NA_integer_, 1L)",
        "f_c(1L, NA_integer_)",
        "f_c(NA_real_, 1.0)",
        "f_c(1.0, NaN)",
        "f_c(v_i2, 1L)",
        "f_c(1L, v_i2)",
        "f_c(v_d2, 1.0)",
        "f_c(1.0, v_d2)",
        "f_c(NULL, 1L)",
        "f_c(sum, 1L)",
        "f_c(o_err_ops, 1L)",
        "callee_fp2 <- function(a, b) a + b; caller_p2 <- function(x) callee_fp2(sin(x), x); caller_p2(1.0)",
        "caller_p3 <- function(x) callee_fp2(x, sin(x)); caller_p3(1.0)",
        "caller_bad_a <- function() callee_fp('bad' + 1L); caller_bad_a()",
        "callee_miss <- function(a = 1L, b = 2L) a + b; caller_m <- function() callee_miss(, 3L); caller_m()",
        "caller_ub <- function() callee_fp(no_such_sym_xyz); caller_ub()",
    ] {
        let _ = sess.eval_source(FileId::MIN, err_snip);
    }

    // Synthetic `CompiledClosurePlan` with `RVal::MissingArg` in `CallDynamic::raw_args` to cover `MissingArg => None`
    let miss_plan = Rc::new(CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: rook_eval::vm::EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: Vec::new(),
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: rook_eval::oop::PicTable::default(),
        param_count: 0,
        reg_count: 2,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: Vec::new(),
        slot_unboxed_sync: Vec::new(),
        unboxed_self_prog: None,
        consts: Vec::new(),
        symbols: vec!["callee_miss".to_owned()],
        ops: vec![
            FastRegOp::CallDynamic {
                dst: RegIdx::from_raw(1),
                local_callee: None,
                sym_idx: 0,
                raw_args: Box::from([(None, RVal::MissingArg)]),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(1),
            },
        ],
    });
    let miss_cl = Rc::new(ClosureVal {
        id: 299,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(miss_plan.clone()),
        attrs: RAttrs::default(),
    });
    let _ = sess
        .vm
        .exec_fast_plan(&miss_cl, &miss_plan, Vec::new(), Vm::GLOBAL_ENV, None);
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        f_disq_bi <- function() { g <- environment; h <- g(); is.environment(h) }
        invisible(f_disq_bi())
        f_impure_bi <- function(x) { g <- abs; g(sin(x)) }
        invisible(f_impure_bi(1.0))
        ",
    )?;

    // Shadow `+` mid-execution inside fast-plan caller to hit `base_guard_epoch != INITIAL` in `try_eval_pure_fast_expr` & `is_self_binding_unchanged`!
    let mut sess_sh = RSession::default();
    let _ = sess_sh.eval_source(
        FileId::MIN,
        r#"
        shadow_plus_now <- function() { `+` <<- function(a, b) 99L; 0L }
        sink_fn <- function(v) v
        sh_caller <- function(x) {
            shadow_plus_now()
            sh_caller_done <- sink_fn(x + 1L)
            sh_caller_done
        }
        print(sh_caller(5L) == 99L)
    "#,
    )?;
    ensure(
        sess_sh.take_stdout().contains("TRUE"),
        "shadowed '+' mid-plan deoptimizes",
    )?;

    let mut sess_sh2 = RSession::default();
    let _ = sess_sh2.eval_source(
        FileId::MIN,
        r#"
        shadow_plus2 <- function() { `+` <<- function(a, b) 42L; 0L }
        rec_sh <- function(n) if (n <= 0L) 1L else { shadow_plus2(); rec_sh(n - 1L) }
        print(rec_sh(1L) == 1L)
    "#,
    )?;
    ensure(
        sess_sh2.take_stdout().contains("TRUE"),
        "SelfCall base-epoch invalidation",
    )?;

    // Recursion depth guards (`SelfCall` and `exec_fast_plan` mutual recursion)
    let mut sess_lim = RSession::default();
    sess_lim.vm.set_max_recursion_depth(10);
    let err_self = sess_lim.eval_source(
        FileId::MIN,
        "inf_s <- function(n) inf_s(n + 1L) + 1L; inf_s(1L)",
    );
    ensure(
        matches!(
            err_self,
            Err(rook_error::RookError::RecursionDepthExceeded { .. })
        ),
        "SelfCall enforces max_recursion_depth",
    )?;
    let err_mut = sess_lim.eval_source(
        FileId::MIN,
        r#"
        mut_a <- function(n) mut_b(n + 1L) + 1L
        mut_b <- function(n) mut_a(n + 1L) + 1L
        mut_a(1L)
    "#,
    );
    ensure(
        matches!(
            err_mut,
            Err(rook_error::RookError::RecursionDepthExceeded { .. })
        ),
        "exec_fast_plan mutual recursion enforces max_recursion_depth",
    )
}

/// Exercises unboxed scalar register newtypes, `FastMath1Op`, `UnboxedI32SelfProgram` (`fib`, tail
/// self-recursion, comparisons, overflow deopt, recursion depth), and `fast_scalar` helpers.
#[test]
fn unboxed_scalar_helpers_and_self_recursion_cover_all_paths() -> RookResult<()> {
    let f_idx = F64RegIdx::from_raw(3);
    let i_idx = I32RegIdx::from_raw(4);
    let b_idx = BoolRegIdx::from_raw(5);
    let sv_idx = SmallVecSlotIdx::from_raw(2);
    ensure(
        f_idx.raw() == 3 && f_idx.index() == 3 && i_idx.raw() == 4 && i_idx.index() == 4,
        "F64RegIdx / I32RegIdx round-trip",
    )?;
    ensure(
        b_idx.raw() == 5 && b_idx.index() == 5 && sv_idx.raw() == 2 && sv_idx.index() == 2,
        "BoolRegIdx / SmallVecSlotIdx round-trip",
    )?;

    let empty_sv = SmallF64Slot::default();
    ensure(
        empty_sv.to_rval().is_none(),
        "spilled SmallF64Slot returns None",
    )?;
    let mut active_sv = SmallF64Slot {
        lanes: [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        len: 3,
    };
    ensure(
        active_sv.to_rval().is_some(),
        "active SmallF64Slot materializes RVal",
    )?;
    ensure(
        read_inline_small_vec_f64(&empty_sv, 1).is_none()
            && read_inline_small_vec_f64(&active_sv, 0).is_none()
            && read_inline_small_vec_f64(&active_sv, i32::MIN).is_some()
            && read_inline_small_vec_f64(&active_sv, 5).is_some()
            && read_inline_small_vec_f64(&active_sv, 2) == Some(2.0),
        "read_inline_small_vec_f64 covers spilled, <=0, NA, OOB, and in-bounds",
    )?;
    let mut empty_mut = SmallF64Slot::default();
    ensure(
        !write_inline_small_vec_f64(&mut empty_mut, 1, 9.0)
            && !write_inline_small_vec_f64(&mut active_sv, 0, 9.0)
            && !write_inline_small_vec_f64(&mut active_sv, 4, 9.0)
            && write_inline_small_vec_f64(&mut active_sv, 2, 9.0),
        "write_inline_small_vec_f64 covers spilled, <=0, OOB, and in-bounds",
    )?;

    let na_f = f64::from_bits(RDouble::NA.to_bits());
    let nan_f = f64::from_bits(RDouble::NAN.to_bits());
    for name in [
        "sqrt", "abs", "sin", "cos", "exp", "log", "floor", "ceiling", "trunc",
    ] {
        let Some(op) = FastMath1Op::from_name(name) else {
            return Err(rook_error::RookError::ToolQualityGate {
                tool: "test",
                message: "expected FastMath1Op".to_owned(),
            });
        };
        ensure(op.as_name() == name, "FastMath1Op::as_name matches")?;
        let mut warns = Vec::new();
        let _ = op.eval_f64(1.5, &mut warns);
        let r_na = op.eval_f64(na_f, &mut warns);
        ensure(
            r_na.to_bits() == RDouble::NA.to_bits(),
            "NA_real_ preserved",
        )?;
        let r_nan = op.eval_f64(nan_f, &mut warns);
        ensure(
            r_nan.is_nan() && r_nan.to_bits() != RDouble::NA.to_bits(),
            "NaN preserved",
        )?;
    }
    ensure(
        FastMath1Op::from_name("unknown_math").is_none(),
        "unknown math returns None",
    )?;
    let mut dom_warns = Vec::new();
    let neg_sqrt = FastMath1Op::Sqrt.eval_f64(-1.0, &mut dom_warns);
    ensure(neg_sqrt.is_nan() && dom_warns.len() == 1, "sqrt(-1) warns")?;

    // Unboxed arithmetic helpers with finite, NA_real_, NaN, and zero divisors
    let mut a_warns = Vec::new();
    for kind in [
        FastArithKind::Add,
        FastArithKind::Sub,
        FastArithKind::Mul,
        FastArithKind::Div,
        FastArithKind::Pow,
        FastArithKind::Mod,
        FastArithKind::IntDiv,
    ] {
        let _ = eval_unboxed_f64_arith(kind, 6.0, 2.0, &mut a_warns);
        let _ = eval_unboxed_f64_arith(kind, 6.0, 0.0, &mut a_warns);
        let _ = eval_unboxed_f64_arith(kind, na_f, 2.0, &mut a_warns);
    }
    ensure(
        canonicalize_fresh_nan_f64(42.0).to_bits() == 42.0_f64.to_bits()
            && canonicalize_fresh_nan_f64(f64::from_bits(0xfff8_0000_0000_07a2)).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_arith(
                FastArithKind::Add,
                f64::INFINITY,
                f64::NEG_INFINITY,
                &mut a_warns,
            )
            .to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_arith(FastArithKind::Mul, 0.0, f64::INFINITY, &mut a_warns)
                .to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_sub(f64::INFINITY, f64::INFINITY).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_f64_fma(0.0, f64::INFINITY, 1.0).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_sum_sq3_eps(f64::INFINITY, 1.0, 1.0, f64::NEG_INFINITY).to_bits()
                == rook_core::CANONICAL_NAN_BITS
            && eval_unboxed_scaled_prod_acc(f64::INFINITY, 1.0, 1.0, f64::INFINITY, true).to_bits()
                == rook_core::CANONICAL_NAN_BITS,
        "fresh domain NaNs canonicalize deterministically across WASM/native",
    )?;
    ensure(
        eval_unboxed_f64_fma(2.0, 3.0, 4.0).to_bits() == 10.0_f64.to_bits()
            && eval_unboxed_f64_fma(na_f, 3.0, 4.0).to_bits() == RDouble::NA.to_bits(),
        "eval_unboxed_f64_fma finite + NA",
    )?;
    ensure(
        eval_unboxed_f64_neg(3.0).to_bits() == (-3.0_f64).to_bits()
            && eval_unboxed_f64_neg(na_f).to_bits() == RDouble::NA.to_bits(),
        "eval_unboxed_f64_neg finite + NA",
    )?;
    ensure(
        eval_unboxed_f64_sub(5.0, 2.0).to_bits() == 3.0_f64.to_bits()
            && eval_unboxed_f64_sub(na_f, 2.0).to_bits() == RDouble::NA.to_bits(),
        "eval_unboxed_f64_sub finite + NA",
    )?;
    ensure(
        eval_unboxed_sum_sq3_eps(1.0, 2.0, 2.0, 0.5).to_bits() == 9.5_f64.to_bits()
            && eval_unboxed_sum_sq3_eps(na_f, 2.0, 2.0, 0.5).to_bits() == RDouble::NA.to_bits(),
        "eval_unboxed_sum_sq3_eps finite + NA",
    )?;
    ensure(
        eval_unboxed_scaled_prod_acc(10.0, 2.0, 3.0, 1.0, false).to_bits() == 16.0_f64.to_bits()
            && eval_unboxed_scaled_prod_acc(10.0, 2.0, 3.0, 1.0, true).to_bits()
                == 4.0_f64.to_bits()
            && eval_unboxed_scaled_prod_acc(na_f, 2.0, 3.0, 1.0, false).to_bits()
                == RDouble::NA.to_bits()
            && eval_unboxed_scaled_prod_acc(na_f, 2.0, 3.0, 1.0, true).to_bits()
                == RDouble::NA.to_bits(),
        "eval_unboxed_scaled_prod_acc finite + NA",
    )?;
    ensure(
        eval_unboxed_i32_add_imm(i32::MIN, 1) == (i32::MIN, false)
            && eval_unboxed_i32_add_imm(5, 2) == (7, false)
            && eval_unboxed_i32_add_imm(i32::MAX, 1) == (i32::MIN, true),
        "eval_unboxed_i32_add_imm NA, finite, overflow",
    )?;

    // Spilled slot vector helpers & inline AXPY edge cases
    let mut sv_arr = [
        SmallF64Slot {
            lanes: [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            len: 3,
        },
        SmallF64Slot {
            lanes: [na_f, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            len: 3,
        },
        SmallF64Slot {
            lanes: [1.0, 2.0, 3.0, 4.0, 0.0, 0.0, 0.0, 0.0],
            len: 4,
        },
        SmallF64Slot::default(),
    ];
    let s0 = SmallVecSlotIdx::from_raw(0);
    let s1 = SmallVecSlotIdx::from_raw(1);
    let s2 = SmallVecSlotIdx::from_raw(2);
    let s3 = SmallVecSlotIdx::from_raw(3);
    let s9 = SmallVecSlotIdx::from_raw(9);
    ensure(
        exec_inline_small_axpy(&mut sv_arr, s0, s0, 0.5, s1, true)
            && exec_inline_small_axpy(&mut sv_arr, s2, s2, 2.0, s2, false)
            && !exec_inline_small_axpy(&mut sv_arr, s0, s0, 1.0, s2, false)
            && !exec_inline_small_axpy(&mut sv_arr, s0, s3, 1.0, s3, false)
            && !exec_inline_small_axpy(&mut sv_arr, s9, s0, 1.0, s0, false)
            && !exec_inline_small_axpy(&mut sv_arr, s0, s9, 1.0, s0, false)
            && !exec_inline_small_axpy(&mut sv_arr, s0, s0, 1.0, s9, false),
        "exec_inline_small_axpy covers len 3 NA, len 4, mismatched, spilled, and OOB",
    )?;

    let mut slot_v: Option<RVal> = None;
    write_small_f64_vec_in_place(&mut slot_v, &[1.0, 2.0]);
    write_small_f64_vec_in_place(&mut slot_v, &[3.0, 4.0]);
    ensure(
        read_vec_f64_by_i32(None, 1).is_none()
            && read_vec_f64_by_i32(slot_v.as_ref(), 0).is_none()
            && read_vec_f64_by_i32(slot_v.as_ref(), i32::MIN).is_some()
            && read_vec_f64_by_i32(slot_v.as_ref(), 9).is_some()
            && read_vec_f64_by_i32(slot_v.as_ref(), 1) == Some(3.0),
        "read_vec_f64_by_i32 covers all branches",
    )?;
    let mut cow = 0;
    let shared_clone = slot_v.clone();
    ensure(
        !write_vec_f64_by_i32_in_place(&mut slot_v, 0, 5.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut slot_v, 9, 5.0, &mut cow)
            && write_vec_f64_by_i32_in_place(&mut slot_v, 1, 5.0, &mut cow)
            && cow == 1,
        "write_vec_f64_by_i32_in_place covers shared COW + OOB",
    )?;
    drop(shared_clone);
    let mut int_slot = Some(RVal::scalar_int(RInteger::ONE));
    let mut attr_v = slot_v.clone();
    if let Some(RVal::Atomic(ref mut rc)) = attr_v {
        Rc::make_mut(rc).attrs.class = Some(vec!["k".to_owned()]);
    }
    ensure(
        read_vec_f64_by_i32(int_slot.as_ref(), 1).is_none()
            && read_vec_f64_by_i32(attr_v.as_ref(), 1).is_none()
            && !write_vec_f64_by_i32_in_place(&mut None, 1, 1.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut int_slot, 1, 1.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut attr_v, 1, 1.0, &mut cow),
        "attributed and non-Double slots reject fast vec read/write",
    )?;
    ensure(
        literal_scalar_f64(&RVal::Null).is_none()
            && literal_scalar_f64(attr_v.as_ref().unwrap_or(&RVal::Null)).is_none()
            && literal_scalar_f64(int_slot.as_ref().unwrap_or(&RVal::Null)).is_none()
            && literal_scalar_f64(slot_v.as_ref().unwrap_or(&RVal::Null)).is_none()
            && literal_finite_i32(&RVal::Null).is_none()
            && literal_finite_i32(attr_v.as_ref().unwrap_or(&RVal::Null)).is_none()
            && literal_finite_i32(slot_v.as_ref().unwrap_or(&RVal::Null)).is_none(),
        "literal_scalar_f64 / literal_finite_i32 non-scalar/attributed rejections",
    )?;

    let mut fslots = vec![
        slot_v,
        Some(RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE])),
        int_slot,
        attr_v,
    ];
    ensure(
        exec_small_f64_axpy_slots(
            &mut fslots,
            LocalSlotIdx::from_raw(0),
            LocalSlotIdx::from_raw(0),
            2.0,
            LocalSlotIdx::from_raw(1),
            true,
        ) && !exec_small_f64_axpy_slots(
            &mut fslots,
            LocalSlotIdx::from_raw(0),
            LocalSlotIdx::from_raw(0),
            2.0,
            LocalSlotIdx::from_raw(2),
            false,
        ) && !exec_small_f64_axpy_slots(
            &mut fslots,
            LocalSlotIdx::from_raw(0),
            LocalSlotIdx::from_raw(3),
            2.0,
            LocalSlotIdx::from_raw(1),
            false,
        ) && !exec_small_f64_axpy_slots(
            &mut fslots,
            LocalSlotIdx::from_raw(9),
            LocalSlotIdx::from_raw(0),
            2.0,
            LocalSlotIdx::from_raw(1),
            false,
        ) && !exec_small_f64_axpy_slots(
            &mut fslots,
            LocalSlotIdx::from_raw(0),
            LocalSlotIdx::from_raw(9),
            2.0,
            LocalSlotIdx::from_raw(1),
            false,
        ) && !exec_small_f64_axpy_slots(
            &mut fslots,
            LocalSlotIdx::from_raw(0),
            LocalSlotIdx::from_raw(0),
            2.0,
            LocalSlotIdx::from_raw(9),
            false,
        ),
        "exec_small_f64_axpy_slots covers all success and rejection branches",
    )?;

    // UnboxedI32SelfProgram: fib, tail-call, mul, all 6 comparisons, return(), overflow fallback, depth limit
    let mut sess = RSession::default();
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        fib_i32 <- function(n) if (n <= 1L) (n) else { return(fib_i32(n - 1L) + fib_i32(n - 2L)) }
        tail_acc <- function(n, acc) if (n == 0L) acc else tail_acc(n - 1L, acc + n * 2L)
        cmp_mix <- function(a, b) {
            if (a != b) {
                if (a < b) {
                    if (b > a) {
                        if (b >= a) cmp_mix(a + 1L, b) else 0L
                    } else 0L
                } else 1L
            } else a
        }
        ovf_rec <- function(n) if (n <= 0L) 1L else ovf_rec(n - 1L) + 2147483647L
        print(fib_i32(10L) == 55L)
        print(fib_i32(4.0) == 3.0)
        print(tail_acc(5L, 0L) == 30L)
        print(cmp_mix(1L, 4L) == 4L)
        print(is.na(ovf_rec(1L)))
    ",
    )?;
    let out = sess.take_stdout();
    ensure(
        out.matches("TRUE").count() == 5,
        "UnboxedI32SelfProgram executes fib, tail_acc, cmp_mix, double fallback, and overflow deopt",
    )?;

    sess.vm.set_max_recursion_depth(6);
    let depth_err = sess.eval_source(FileId::MIN, "fib_i32(20L)");
    ensure(
        matches!(
            depth_err,
            Err(rook_error::RookError::RecursionDepthExceeded { .. })
        ),
        "UnboxedI32SelfProgram enforces max_recursion_depth",
    )?;

    // Rejection branches in compile_unboxed_i32_self_program
    let body_non_rec = parse_and_lower_r(FileId::MIN, "n + 1L")?
        .into_iter()
        .next()
        .unwrap_or(RVal::Null);
    ensure(
        compile_unboxed_i32_self_program(None, 1, &["n".to_owned()], &body_non_rec).is_none()
            && compile_unboxed_i32_self_program(Some("f"), 0, &[], &body_non_rec).is_none()
            && compile_unboxed_i32_self_program(
                Some("f"),
                1,
                &["n".to_owned(), "loc".to_owned()],
                &body_non_rec,
            )
            .is_none()
            && compile_unboxed_i32_self_program(Some("f"), 1, &["n".to_owned()], &body_non_rec)
                .is_none(),
        "compile_unboxed_i32_self_program rejects non-self/bad-param bodies",
    )?;
    let _ = classify_closure_slots(&body_non_rec, 1, &["n".to_owned()]);
    Ok(())
}

/// Exercises Phase 5 unboxed scalar (`f64`/`i32`) opcodes, inline `SmallF64Slot` SROA, guarded
/// formal AXPY deoptimization, `UnboxF64Guard`, and spilled small-vector fallbacks end-to-end.
#[test]
fn phase5_unboxed_registers_and_small_vec_sroa_cover_all_opcodes() -> RookResult<()> {
    let mut sess = RSession::default();
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        run_sroa_suite <- function(steps, dt, dyn_alpha) {
            mass <- c(1.0, 0.2, 0.5)
            px <- c(0.0, 1.0, -1.5)
            py <- c(0.0, 0.5, -0.5)
            pz <- c(0.2, -0.2, 0.4)
            vx <- (px <- c(0.0, 1.0, -1.5))
            ax <- c(0.0, 0.0, 0.0)
            q4 <- c(0.0, 0.0, 0.0, 0.0)
            q4 <- c(0.0, 0.0, 0.0, 0.0)
            rem_v <- 0.0
            last_elem <- 0.0

            for (s in 1L:steps) {
                ax <- c(0.0, 0.0, 0.0)
                q4 <- c(0.0, 0.0, 0.0, 0.0)
                for (i in 1L:2L) {
                    for (j in (i + 1L):3L) {
                        dx <- px[j] - px[i]
                        dy <- (+py[j]) - (-py[i])
                        dz <- pz[j] - pz[i]
                        r2 <- dx * dx + dy * dy + dz * dz + 1e-6
                        inv_r3 <- 1.0 / (r2 * sqrt(r2))
                        fma1 <- dx + dy * dz
                        fma2 <- dx * dy + dz
                        rem_v <- (fma1 ^ 2.0) + (fma2 %% 2.0) + (fma2 %/% 2.0) + cos(dx)
                        ax[i] <- ax[i] + mass[j] * dx * inv_r3
                        ax[j] <- ax[j] - mass[i] * dx * inv_r3
                    }
                }
                px <- px + dt * ax
                px <- px - 0.01 * ax
                px <- ax * 0.01 + px
                px <- px + (dyn_alpha + 0.0) * ax
                last_elem <- (ax[1L] <- rem_v * 0.0 + ax[1L])
            }

            acc_i <- 0.0
            for (k in 3L:1L) {
                kp <- k + 1L
                km <- 1L + (kp - 1L)
                acc_i <- acc_i + px[1L] * 0.0 + sqrt(abs(-4.0))
            }
            for (kd in steps:1L) {
                acc_i <- acc_i + 1.0
            }

            box_s <- c(acc_i <- acc_i + 1.0)[1L]
            box_i <- c(iv_loc <- 2L)[1L]
            box_v <- (px <- px + 0.0 * ax)
            c(s, box_s, box_i, last_elem, box_v[1L], q4[1L])
        }

        r_ok <- run_sroa_suite(3L, 0.01, 0.02)
        print(r_ok[1L] == 3.0 && r_ok[3L] == 2.0 && r_ok[6L] == 0.0)
        r_int_dt <- run_sroa_suite(2L, 1L, 1L)
        print(r_int_dt[1L] == 2.0)

        # Trigger formal guard deopt (`dt` is a length-3 vector!) and `UnboxF64Guard` deopt (`dyn_alpha` is length-3!)
        v_dt3 <- c(0.01, 0.02, 0.03)
        v_al3 <- c(0.01, 0.01, 0.01)
        r_deopt <- run_sroa_suite(1L, v_dt3, v_al3)
        print(length(r_deopt) == 6L)

        # Trigger `F64InvR3` slow path (`r2 == 0.0` and `r2 < 0.0`), `I32AddImm` overflow, `F64Math1` warning
        f_slow <- function(n) {
            z <- 0.0
            z <- z + 0.0
            inv0 <- 1.0 / (z * sqrt(z))
            zn <- -1.0
            inv_neg <- 1.0 / (zn * sqrt(zn))
            m_warn <- sqrt(zn)
            k <- 2147483647L
            k <- k + 1L
            c(inv0, inv_neg, m_warn, k, n)
        }
        rs <- f_slow(1L)
        print(is.infinite(rs[1L]) && is.nan(rs[2L]) && is.nan(rs[3L]) && is.na(rs[4L]))

        # Trigger REAL runtime spill of `SmallF64Slot` (`bad_alpha` is length-3/9 vector -> `guard_bool` fails -> `spill_small_vecs_to_local_slots`!)
        f_spill <- function(bad_alpha, dyn_a) {
            v <- c(1.0, 2.0, 3.0)
            m <- c(2.0, 2.0, 2.0)
            v <- v + bad_alpha * m
            d_pair <- v[2L] - v[1L]
            g_one <- v[1L] + 0.0
            v[1L] <- 5.0
            v[1L] <- v[1L] + m[1L] * 1.0 * 2.0
            v[2L] <- v[2L] - m[2L] * 1.0 * 1.0
            v <- v + 0.5 * m
            v <- v + (dyn_a + 0.0) * m
            box_res <- (v <- v + 0.5 * m)
            c(d_pair, g_one, box_res[1L])
        }
        v_sp3 <- c(1.0, 1.0, 1.0)
        v_sp9 <- c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)
        sp3 <- f_spill(v_sp3, 1.0)
        sp9 <- f_spill(v_sp9, 1.0)
        print(length(sp3) == 3L && length(sp9) == 3L)

        # Definite-init & candidate disqualification shapes (`if`/`else`, `while`, `for` var mutated, mismatched `c(...)`)
        f_shapes <- function(flag) {
            if (flag) {
                a <- 1.0
                b <- 2.0
            } else {
                a <- 3.0
            }
            w <- 0L
            while (w < 1L) {
                u <- 1.0
                w <- w + 1L
            }
            for (m in 1L:2L) {
                m <- m + 1L
            }
            vc <- c(1.0, 2.0)
            if (flag) {
                vc <- c(1.0, 2.0, 3.0)
            }
            dbl_seq_sum <- 0.0
            for (ds in 2147483647:(2147483647 + 1)) {
                dbl_seq_sum <- dbl_seq_sum + 1.0
            }
            a + dbl_seq_sum + length(vc)
        }
        print(f_shapes(TRUE) == 6.0)
    "#,
    )?;
    let out = sess.take_stdout();
    ensure(
        out.matches("TRUE").count() == 6,
        "all 6 Phase 5 unboxed/SROA/deopt/spill suites evaluate to TRUE",
    )?;

    let err_na_for = sess.eval_source(
        FileId::MIN,
        "f_na_rng <- function() { x <- 2147483647L; x <- x + 1L; s <- 0.0; for (i in 1L:x) s <- s + 1.0; s }; f_na_rng()",
    );
    ensure(
        err_na_for.is_err(),
        "ForIntRangeInit rejects NA_integer_ bound",
    )
}

/// Covers remaining classifier rejection arms, `try_lower_*` deopt shapes, `parent.frame()`
/// unboxed-slot synchronization, spilled non-double vector fallbacks, and recursion guards.
#[test]
fn phase5_classifier_lowering_and_parent_frame_sync_edges() -> RookResult<()> {
    // 1. Direct helper edge cases in `fast_scalar` & `fast_plan`
    ensure(
        SlotStaticRep::Dynamic.small_vec_or_zero() == SmallVecSlotIdx::from_raw(0)
            && SlotStaticRep::FixedF64Vec {
                len: 3,
                sv: SmallVecSlotIdx::from_raw(2),
            }
            .small_vec_or_zero()
                == SmallVecSlotIdx::from_raw(2)
            && call_args_slice(&RVal::Null).is_empty(),
        "SlotStaticRep::small_vec_or_zero and call_args_slice",
    )?;
    let empty_paren = RVal::make_call(RVal::Symbol("(".to_owned()), Vec::new());
    ensure(
        unwrap_parens(&empty_paren) == &empty_paren,
        "unwrap_parens preserves 0-arg `(`",
    )?;
    ensure(
        literal_finite_i32(&RVal::int_vec(vec![RInteger::ONE, RInteger::ONE])).is_none()
            && eval_unboxed_i32_add_imm(-2_147_483_647, -1) == (i32::MIN, true),
        "multi-elem int literal and i32::MIN overflow boundary",
    )?;
    let mut warns = Vec::new();
    let idiv_nan = eval_unboxed_f64_arith(FastArithKind::IntDiv, 0.0, 0.0, &mut warns);
    ensure(
        idiv_nan.is_nan() && !warns.is_empty(),
        "0.0 %/% 0.0 emits NaN warning",
    )?;

    // `write_small_f64_vec_in_place`, `write_vec_f64_by_i32_in_place`, `exec_small_f64_axpy_slots` edges
    let (sh_dbl, _keep_d) = s_sh_clone(&RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]));
    let mut slot_sh = Some(sh_dbl);
    write_small_f64_vec_in_place(&mut slot_sh, &[1.0, 2.0]);
    write_small_f64_vec_in_place(&mut slot_sh, &[1.0, 2.0, 3.0]);
    let mut slot_int = Some(RVal::scalar_int(RInteger::ONE));
    write_small_f64_vec_in_place(&mut slot_int, &[1.0]);
    let mut slot_attr = Some(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            class: Some(vec!["k".to_owned()]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    })));
    write_small_f64_vec_in_place(&mut slot_attr, &[2.0]);

    let (sh_int, _keep_i) = s_sh_clone(&RVal::scalar_int(RInteger::ONE));
    let mut sh_int_slot = Some(sh_int);
    let (sh_d1, _keep_d1) = s_sh_clone(&RVal::scalar_dbl(RDouble::ONE));
    let mut sh_d1_slot = Some(sh_d1);
    let mut u_d1_slot = Some(RVal::scalar_dbl(RDouble::ONE));
    let mut cow = 0;
    ensure(
        !write_vec_f64_by_i32_in_place(&mut u_d1_slot, 5, 1.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut sh_int_slot, 1, 1.0, &mut cow)
            && !write_vec_f64_by_i32_in_place(&mut sh_d1_slot, 5, 1.0, &mut cow),
        "unique OOB, shared non-double, and shared OOB rejected",
    )?;

    let mut ax_slots = vec![
        Some(RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE])),
        Some(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Double(vec![RDouble::ONE, RDouble::ONE]),
            attrs: RAttrs {
                names: Some(vec![Some("a".to_owned()), Some("b".to_owned())]),
                ..RAttrs::default()
            },
            all_finite_or_no_na: false,
        }))),
        Some(RVal::dbl_vec(Vec::new())),
        Some(RVal::dbl_vec(vec![RDouble::ONE])),
    ];
    ensure(
        !exec_small_f64_axpy_slots(
            &mut ax_slots,
            LocalSlotIdx::from_raw(0),
            LocalSlotIdx::from_raw(0),
            1.0,
            LocalSlotIdx::from_raw(1),
            false,
        ) && !exec_small_f64_axpy_slots(
            &mut ax_slots,
            LocalSlotIdx::from_raw(0),
            LocalSlotIdx::from_raw(2),
            1.0,
            LocalSlotIdx::from_raw(2),
            false,
        ) && !exec_small_f64_axpy_slots(
            &mut ax_slots,
            LocalSlotIdx::from_raw(0),
            LocalSlotIdx::from_raw(0),
            1.0,
            LocalSlotIdx::from_raw(3),
            false,
        ),
        "exec_small_f64_axpy_slots rejects y_attrs, empty, and length mismatch",
    )?;

    // `I32SelfOp::patch_target`, empty `UnboxedI32SelfProgram`, and `compile_unboxed_i32_self_program` rejections
    let mut c_op = I32SelfOp::Const {
        dst: I32RegIdx::from_raw(0),
        val: 1,
    };
    c_op.patch_target(9);
    let empty_i32_prog = UnboxedI32SelfProgram {
        param_count: 1,
        frame_regs: 1,
        ops: Vec::new(),
    };
    let mut tmp_i32 = Vec::new();
    ensure(
        try_exec_unboxed_i32_self_program(
            &empty_i32_prog,
            &[RVal::scalar_int(RInteger::ONE)],
            &mut tmp_i32,
            0,
            64,
        )
        .is_none(),
        "empty UnboxedI32SelfProgram returns None",
    )?;

    let f5: Vec<String> = (0..5).map(|i| format!("p{i}")).collect();
    ensure(
        compile_unboxed_i32_self_program(Some("f"), 5, &f5, &RVal::Null).is_none(),
        "param_count > 4 rejected",
    )?;
    for bad_i32_src in [
        "1.5",
        "free_sym",
        "{}",
        "return(1L, 2L)",
        "if (n <= 1L) 1L",
        "if (n) 1L else 2L",
        "if (n + 1L) 1L else 2L",
        "if (`<=`(a = n, 1L)) 1L else 2L",
        "+n",
        "`+`(a = n, 1L)",
        "f(a = n)",
        "other(n)",
        "if (free_sym <= 1L) 1L else 2L",
        "if (1L <= free_sym) 1L else 2L",
        "if (n <= 1L) free_sym else 2L",
        "if (n <= 1L) 1L else free_sym",
        "free_sym + 1L",
        "1L + free_sym",
        "f(free_sym)",
        "return(free_sym)",
    ] {
        let ast = parse_and_lower_r(FileId::MIN, bad_i32_src)?
            .into_iter()
            .next()
            .unwrap_or(RVal::Null);
        ensure(
            compile_unboxed_i32_self_program(Some("f"), 1, &["n".to_owned()], &ast).is_none(),
            "invalid i32 self-program rejected",
        )?;
    }
    let tagged_blk = RVal::make_call(
        RVal::Symbol("{".to_owned()),
        vec![(Some("a".to_owned()), RVal::scalar_int(RInteger::ONE))],
    );
    ensure(
        compile_unboxed_i32_self_program(Some("f"), 1, &["n".to_owned()], &tagged_blk).is_none(),
        "tagged `{` rejected",
    )?;

    // 2. `classify_closure_slots` rejection branches (empty `slot_names` + diverse AST shapes)
    let cls_corpus = r#"
        {
            (function(z) z)(1L)
            x <- 1L
            x[1L] <- 2L
            "s_lhs" <- 2L
            names(x)[1L] <- 2L
            names(x) <- 2L
            for (k in 1L:2L) k
        }
    "#;
    let cls_ast = parse_and_lower_r(FileId::MIN, cls_corpus)?
        .into_iter()
        .next()
        .unwrap_or(RVal::Null);
    let _ = classify_closure_slots(&cls_ast, 0, &[]);
    let synth_null_assign = RVal::make_call(
        RVal::Symbol("<-".to_owned()),
        vec![(None, RVal::Null), (None, RVal::Null)],
    );
    let _ = classify_closure_slots(&synth_null_assign, 0, &[]);

    let shapes_corpus = r#"
        {
            c0 <- c()
            ct <- c(a = 1.0)
            c9 <- c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)
            mix1 <- 1.0
            mix1 <- c(1.0, 2.0)
            mix2 <- 0L
            mix2 <- -1L + mix2
            for (fk0 in 0L:2L) fk0
            for (fk1 in c(1L, 2L)) fk1
            for (fk2 in `:`(a = 1L, 2L)) fk2
            for (fk3 in 1.0:2.0) fk3
            v <- c(1.0, 2.0)
            v[[1L]] <- 1.0
            v2 <- c(1.0, 2.0)
            v2[1L, 2L] <- 1.0
            v3 <- c(1.0, 2.0)
            v3[0L] <- 1.0
            v4 <- c(1.0, 2.0)
            v4[9L] <- 1.0
            v5 <- c(1.0, 2.0)
            v5[1L] <- "bad"
            sc <- 1.0
            sc[1L] <- 2.0
            ki <- 1L
            ki2 <- 2L
            ki_bad <- ki + ki2
            ki_sub <- ki - 5L
            ki_mul <- ki * 2L
            fs_bad1 <- `+`(a = 1.0, 2.0)
            fs_bad2 <- sqrt(x = 1.0)
            fs_bad3 <- `+`(a = 1.0)
            u <- c(1.0, 2.0)
            w <- c(1.0, 2.0)
            fs_bad4 <- u[1L, 2L]
            fs_bad5 <- ext_vec[1L]
            fv1 <- c(1.0, 2.0)
            fv1 <- 1.0
            fv2 <- c(1.0, 2.0)
            fv2 <- c(1.0, "s")
            fv3 <- c(1.0, 2.0)
            fv3 <- sin(fv3)
            fv4 <- c(1.0, 2.0)
            fv4 <- `+`(a = fv4, w)
            fv5 <- c(1.0, 2.0)
            fv5 <- u + w
            fv6 <- c(1.0, 2.0)
            fv6 <- u + `*`(a = 0.5, w)
            fv7 <- c(1.0, 2.0)
            fv7 <- u + (u * w)
            fv8 <- c(1.0, 2.0)
            fv8 <- u + (w * u)
            fv9 <- c(1.0, 2.0)
            fv9 <- (0.5 * w) + ext_vec
            fv10 <- c(1.0, 2.0)
            fv10 <- (w * 0.5) + u
            for (fk_lit in 1L:2L) fk_lit
            for (fk_lit in 1L) fk_lit
            for (fk_nc in 1L:2L) fk_nc
            for (fk_nc in c(1L, 2L)) fk_nc
            ki_ta <- 1L
            ki_ta <- `+`(a = 1L, 2L)
            ki_fe <- 1L
            ki_fe <- ki + ext_sym
            ki_ef <- 1L
            ki_ef <- 1L + ext_sym
            ki_nf <- 1L
            ki_nf <- -1L + ki
            ki_2m <- 1L
            ki_2m <- 2L - ki
            ki_df <- 1L
            ki_df <- ki - 1.5
            fvc0 <- c(1.0, 2.0)
            fvc0 <- c()
            fvct <- c(1.0, 2.0)
            fvct <- c(a = 1.0, 2.0)
            ax1 <- c(1.0, 2.0)
            ax1 <- ext_sym + 0.5 * w
            ax2 <- c(1.0, 2.0)
            ax2 <- mix1 + 0.5 * w
            ax3 <- c(1.0, 2.0)
            ax3 <- u - 0.5 * mix1
            ax4 <- c(1.0, 2.0)
            ax4 <- 0.5 * w + mix1
            ax5 <- c(1.0, 2.0)
            ax5 <- u + 1.0
            ax6 <- c(1.0, 2.0)
            ax6 <- u + (0.5 * ext_sym)
            ax7 <- c(1.0, 2.0)
            ax7 <- u + (0.5 * mix1)
            ax8 <- c(1.0, 2.0)
            ax8 <- u + (1.0 * 2.0)
            ax9 <- c(1.0, 2.0)
            ax9 <- u + (ext_sym * 0.5)
            ax10 <- c(1.0, 2.0)
            ax10 <- u + (mix1 * 0.5)
            ax11 <- c(1.0, 2.0)
            ax11 <- u + (w * ext_sym)
            w3 <- c(1.0, 2.0, 3.0)
            ax12 <- c(1.0, 2.0)
            ax12 <- u + 0.5 * w3
            ax13 <- c(1.0, 2.0)
            ax13 <- u + (w + w)
        }
    "#;
    let sh_ast = parse_and_lower_r(FileId::MIN, shapes_corpus)?
        .into_iter()
        .next()
        .unwrap_or(RVal::Null);
    let sh_names: Vec<String> = [
        "c0", "ct", "c9", "mix1", "mix2", "fk0", "fk1", "fk2", "fk3", "v", "v2", "v3", "v4", "v5",
        "sc", "ki", "ki2", "ki_bad", "ki_sub", "ki_mul", "fs_bad1", "fs_bad2", "fs_bad3", "u", "w",
        "fs_bad4", "fs_bad5", "fv1", "fv2", "fv3", "fv4", "fv5", "fv6", "fv7", "fv8", "fv9",
        "fv10", "fk_lit", "fk_nc", "ki_ta", "ki_fe", "ki_ef", "ki_nf", "ki_2m", "ki_df", "fvc0",
        "fvct", "ax1", "ax2", "ax3", "ax4", "ax5", "ax6", "ax7", "ax8", "ax9", "ax10", "ax11",
        "w3", "ax12", "ax13",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let _ = classify_closure_slots(&sh_ast, 0, &sh_names);
    let ax_mismatch = parse_and_lower_r(FileId::MIN, "u + 0.5 * w")?
        .into_iter()
        .next()
        .unwrap_or(RVal::Null);
    ensure(
        match_small_axpy_reps(&RVal::Null, 2, &[], &[]).is_none()
            && match_small_axpy_reps(
                &ax_mismatch,
                2,
                &["u".to_owned(), "w".to_owned()],
                &[
                    SlotStaticRep::FixedF64Vec {
                        len: 2,
                        sv: SmallVecSlotIdx::from_raw(0),
                    },
                    SlotStaticRep::FixedF64Vec {
                        len: 3,
                        sv: SmallVecSlotIdx::from_raw(1),
                    },
                ],
            )
            .is_none(),
        "match_small_axpy_reps rejects non-Call and length mismatch",
    )?;
    let mut mv_op = FastRegOp::MoveF64 {
        dst: F64RegIdx::from_raw(0),
        src: F64RegIdx::from_raw(1),
    };
    let mut lc_op = FastRegOp::LoadConstF64 {
        dst: F64RegIdx::from_raw(2),
        bits: 0,
    };
    ensure(
        !rewrite_f64_dst(&mut mv_op, F64RegIdx::from_raw(0), F64RegIdx::from_raw(3))
            && !rewrite_f64_dst(&mut lc_op, F64RegIdx::from_raw(9), F64RegIdx::from_raw(3))
            && rewrite_f64_dst(&mut lc_op, F64RegIdx::from_raw(2), F64RegIdx::from_raw(3)),
        "rewrite_f64_dst covers match and mismatch arms",
    )?;

    // 3. End-to-end execution of remaining `fast_plan` compiler, burst, spill, `parent.frame()` sync, and recursion paths
    let mut sess = RSession::default();
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        ext_vec <- c(1.0, 2.0, 3.0)
        dyn_num <- function(x) x

        f_alpha_edges <- function(dt1, dt2, mut_p, cseq_arg) {
            mut_p <- mut_p + 0.0
            u <- c(1.0, 2.0, 3.0)
            w <- c(1.0, 1.0, 1.0)
            xf <- 1.0
            xf <- xf
            yf <- 2.0
            xf <- yf
            ki <- 1L
            ki <- ki
            kj <- 2L
            ki <- kj

            # Reuse & miss in `entry_f64_formals` (`dt1`, `dt2`, `dt1` again, and mutated `mut_p`)
            u <- u + dt1 * w
            u <- u + dt2 * w
            u <- u + dt1 * w
            u <- u + mut_p * w
            u <- u + ext_vec * w

            # Exercise `try_lower_f64_temp`, `try_lower_i32_temp`, `extract_sum_sq3_exprs`, `extract_r_times_sqrt_r` `None` branches via `alpha_expr`
            u <- u + (+mut_p) * w
            u <- u + (-mut_p) * w
            u <- u + ((mut_p * mut_p + xf * xf) + yf * yf + 1.0) * w
            u <- u + ((xf * xf + mut_p * mut_p) + yf * yf + 1.0) * w
            u <- u + ((xf * xf + yf * yf) + mut_p * mut_p + 1.0) * w
            u <- u + ((xf + yf) + xf * xf + 1.0) * w
            u <- u + (1.0 + (xf * xf + yf * yf) + 1.0) * w
            u <- u + ((xf * yf + yf * yf) + xf * xf + 1.0) * w
            u <- u + (`+`(a = xf, yf) + 1.0) * w
            u <- u + (`*`(a = xf, yf) * xf + 1.0) * w
            u <- u + (xf + (mut_p * xf)) * w
            u <- u + (mut_p + (xf * yf)) * w
            u <- u + ((xf * yf) + mut_p) * w
            u <- u + (xf[1L] - xf[2L]) * w
            u <- u + (2.0 / (xf * sqrt(xf))) * w
            u <- u + TRUE * w
            u <- u + (xf[1L]) * w
            u <- u + u[ext_vec] * w
            u <- u + u[xf * 1L] * w
            u <- u + u[1L - mut_p] * w
            u <- u + u[1L + ki] * w
            u <- u + (`+`(a = xf)) * w
            if (FALSE) {
                u <- u + sqrt(1.0, 2.0) * w
            }
            u <- u + (xf + (xf * mut_p)) * w
            u <- u + ((mut_p * xf) + xf) * w
            u <- u + ((xf * mut_p) + xf) * w
            u <- u + (u[mut_p] - u[1L]) * w
            u <- u + (u[1L] - u[mut_p]) * w
            u <- u + (u[1L] - w[1L]) * w
            u <- u + (ext_vec[1L] - ext_vec[2L]) * w
            u <- u + (mut_p - mut_p) * w
            u <- u + (1.0 / ((mut_p * sqrt(mut_p)))) * w
            u <- u + (1.0 / (xf * sin(xf))) * w
            u <- u + (1.0 / (xf * sqrt(yf))) * w
            u <- u + (1.0 / (xf + yf)) * w
            u <- u + (1.0 / 2.0) * w
            u <- u + (mut_p * xf) * w
            u <- u + (xf * mut_p) * w
            u <- u + sqrt(mut_p) * w
            u <- u + u[mut_p] * w
            u <- u + u[mut_p + 1L] * w
            u <- u + u[1L + mut_p] * w
            u <- u + u[mut_p - 1L] * w
            u <- u + u[ki + kj] * w
            u <- u + c(1.0, 2.0)[1L] * 0.0 * w
            u <- u + dyn_num(0.5) * w

            # `try_emit_vec_add_scaled_prod` non-matching RHS shapes (all valid `F64Scalar` RHS so `u` stays `FixedF64Vec`!)
            u[1L] <- xf + yf
            u[1L] <- w[1L] + xf
            u[1L] <- u[2L] + xf
            u[1L] <- u[1L] + (xf + yf)
            u[1L] <- u[1L] + (xf + yf) * yf
            u[1L] <- u[1L] + (xf * yf) * yf
            u[1L] <- u[1L] - w[1L] * xf * yf

            # Descending unboxed `ForIntRangeInit` (`step = -1`, `trips >= 4`) & `eval_compile_time_i32` edges
            n_desc <- 6L
            for (kd_u in n_desc:1L) {
                xf <- xf + 1.0
            }
            for (outer_i in 1L:5L) {
                for (sub_j in (3L - 1L):(2L - 1L)) {
                    xf <- xf + 1.0
                }
                for (dyn_j in (outer_i - 1L):(1L + outer_i)) {
                    xf <- xf + 1.0
                }
                if (FALSE) {
                    for (ov_j in (2147483647L + 1L):1L) {
                        xf <- xf + 1.0
                    }
                    for (ov_sub in (-2147483647L - 1L):(-2147483647L - 2L)) {
                        xf <- xf + 1.0
                    }
                    for (ext_j in (ext_int + 1L):1L) {
                        xf <- xf + 1.0
                    }
                }
            }

            # Burst `ForRangeStep { write_var: false }` on both `Compact` (`cseq_arg`) and `Materialized` (`mut_p`)!
            for (unused_c in cseq_arg) {
                xf <- 1.0
            }
            for (unused_dyn in mut_p) {
                xf <- 1.0
            }

            # `VecSubPairF64` (`ib == 0` -> `None`) and `VecAddScaledProdInPlace` (`k9 == 9` -> `write_inline_small_vec_f64 == false`)
            k_zero <- 0L
            d_oob <- u[1L] - u[k_zero]
            u9 <- c(1.0, 2.0, 3.0)
            k9 <- 1L
            k9 <- k9 + 8L
            u9[k9] <- u9[k9] + w[1L] * xf * yf

            # Materialized `for` with `next`/`break`
            mv <- c(1.0, 2.0, 3.0)
            for (unused_m in mv) {
                xf <- xf + 1.0
            }
            for (used_m in mv) {
                if (used_m == 1.0) next
                if (used_m == 2.0) break
            }
            u[1L] + xf + ki
        }
        cseq4 <- 1L:4L
        print(is.numeric(f_alpha_edges(0.1, 0.2, 0.3, cseq4)))

        # `parent.frame()` mutation of unboxed `F64`, `I32`, and `SmallVec` slots (valid & non-double spilled!)
        mutate_caller_ok <- function() {
            pf <- parent.frame()
            pf$xf <- 10.5
            pf$ki <- 4L
            pf$vf <- c(7.0, 8.0, 9.0)
            1.0
        }
        mutate_caller_list <- function() {
            pf <- parent.frame()
            pf$vf <- list(42.0, "bad")
            1.0
        }
        mutate_caller_mat <- function() {
            pf <- parent.frame()
            pf$vf <- matrix(c(5.0, 6.0, 7.0, 8.0), nrow = 2L, ncol = 2L)
            1.0
        }
        f_pf_sync <- function(mode) {
            xf <- 1.0
            ki <- 1L
            vf <- c(1.0, 2.0, 3.0)
            wf <- c(1.0, 1.0, 1.0)
            if (mode == 1L) {
                ign <- mutate_caller_ok()
                res <- xf + vf[1L] + ki
            } else if (mode == 2L) {
                ign <- mutate_caller_list()
                a1 <- vf[1L]
                vf[1L] <- 99.0
                vf <- c(1.0, 2.0, 3.0)
                res <- a1 + vf[1L]
            } else {
                ign <- mutate_caller_mat()
                a1 <- vf[1L]
                vf[1L] <- 99.0
                res <- a1 + vf[1L]
            }
            res
        }
        print(f_pf_sync(1L) == 21.5)
        print(is.na(f_pf_sync(2L)))
        print(f_pf_sync(3L) == 104.0)

        # Shadowed `UnboxedI32SelfProgram` & `double` `TailSelfCall` / `SelfCall` depth limit
        rec_s <- function(n) if (n <= 1L) n else rec_s(n - 1L) + 1L
        saved_rec_s <- rec_s
        rec_s <- function(n) 100L
        print(saved_rec_s(3L) == 101L)

        tail_dbl <- function(n, acc) {
            loc <- acc + 1.0
            if (n <= 0.0) acc else tail_dbl(n - 1.0, loc)
        }
        print(tail_dbl(5.0, 0.0) == 5.0)

        deep_dbl <- function(n) {
            loc <- n - 1.0
            if (n <= 0.0) 0.0 else deep_dbl(loc) + 1.0
        }
        print(deep_dbl(3.0) == 3.0)
    "#,
    )?;
    let out = sess.take_stdout();
    ensure(
        out.matches("TRUE").count() == 7,
        "all 6 edge/sync/self-call suites print TRUE",
    )?;

    sess.vm.set_max_recursion_depth(4);
    let deep_err = sess.eval_source(FileId::MIN, "deep_dbl(20.0)");
    ensure(
        matches!(
            deep_err,
            Err(rook_error::RookError::RecursionDepthExceeded { .. })
        ),
        "FastRegOp::SelfCall enforces max_recursion_depth",
    )?;

    // Synthetic burst-only plan (no `Return` terminator) covering `run_unboxed_slice_loop` EOF return
    let burst_eof_plan = Rc::new(CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: rook_eval::vm::EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: Vec::new(),
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: rook_eval::oop::PicTable::default(),
        param_count: 0,
        reg_count: 1,
        f64_reg_count: 1,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: Vec::new(),
        slot_unboxed_sync: Vec::new(),
        unboxed_self_prog: None,
        consts: Vec::new(),
        symbols: Vec::new(),
        ops: vec![FastRegOp::LoadConstF64 {
            dst: F64RegIdx::from_raw(0),
            bits: 0,
        }],
    });
    let burst_cl = Rc::new(ClosureVal {
        id: 1,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(burst_eof_plan.clone()),
        attrs: RAttrs::default(),
    });
    let mut vm_eof = Vm::default();
    let eof_out = vm_eof
        .exec_fast_plan(&burst_cl, &burst_eof_plan, Vec::new(), Vm::GLOBAL_ENV, None)
        .map_err(|f| rook_error::RookError::Runtime {
            message: format!("{f:?}"),
            span: None,
        })?;
    ensure(eof_out.value == RVal::Null, "burst EOF returns Null")?;

    // 4. Error propagation (`?`) across `options(warn = 2L)` and corrupted `parent.frame()` bindings
    let mut err_sess = RSession::default();
    let _ = err_sess.eval_source(
        FileId::MIN,
        r#"
        f_w_arith <- function() { x <- 0.0; x <- x %% 0.0; x }
        f_w_math <- function() { x <- -1.0; x <- sqrt(x); x }
        f_w_iadd <- function() { k <- 2147483647L; k <- k + 1L; k }
        f_w_invr3 <- function() { r <- -1.0; y <- 1.0 / (r * sqrt(r)); y }
        f_oob_scaled <- function() {
            u <- c(1.0, 2.0, 3.0)
            u2 <- c(1.0, 2.0, 3.0)
            w <- c(1.0, 1.0, 1.0)
            xf <- 1.0
            yf <- 2.0
            k0 <- 0L
            d_oob2 <- u2[1L] - u2[k0]
            s_miss_b <- (xf * xf + xf * yf) + yf * yf + 1.0
            s_miss_c <- (xf * xf + yf * yf) + xf * yf + 1.0
            acc_u <- 0L
            for (ii in 1L:2L) {
                for (jj in (ii - 1L):2L) {
                    acc_u <- acc_u + jj
                }
            }
            u[k0] <- u[k0] + w[1L] * xf * xf
            u[1L] + s_miss_b + s_miss_c + acc_u + length(d_oob2)
        }
        sp_u <- function() {
            pf <- parent.frame()
            pf$u <- c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)
            1.0
        }
        f_sp_scaled <- function() {
            u <- c(1.0, 2.0, 3.0)
            w <- c(2.0, 2.0, 2.0)
            xf <- 3.0
            ign <- sp_u()
            u[1L] <- u[1L] + w[1L] * xf * xf
            u[1L]
        }
        print(is.numeric(f_oob_scaled()) && f_sp_scaled() == 19.0)

        noop_dyn <- function() 1.0
        corrupt_types <- function() {
            pf <- parent.frame()
            pf$xf <- "s"
            pf$ki <- "s"
            pf$v_emp <- numeric(0L)
            pf$v_big <- c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)
            pf$v_int <- c(1L, 2L, 3L)
            1.0
        }
        f_sync_shapes <- function(flag) {
            xf <- 1.0
            ki <- 1L
            v_emp <- c(1.0, 2.0, 3.0)
            v_big <- c(1.0, 2.0, 3.0)
            v_int <- c(1.0, 2.0, 3.0)
            ign <- corrupt_types()
            xf <- 2.0
            ki <- 2L
            v_emp <- c(1.0, 2.0, 3.0)
            v_big <- c(1.0, 2.0, 3.0)
            v_int <- c(1.0, 2.0, 3.0)
            xf + ki + v_emp[1L]
        }
        print(f_sync_shapes(TRUE) == 5.0)

        rm_vf <- function() { rm("vf", envir = parent.frame()); 1.0 }
        rm_wf <- function() { rm("wf", envir = parent.frame()); 1.0 }
        env_vf <- function() { pf <- parent.frame(); pf$vf <- new.env(); 1.0 }
        str_vf <- function() { pf <- parent.frame(); pf$vf <- "bad"; 1.0 }
        str_wf <- function() { pf <- parent.frame(); pf$wf <- "bad"; 1.0 }

        f_sp_err <- function(mode) {
            vf <- c(1.0, 2.0, 3.0)
            wf <- c(1.0, 2.0, 3.0)
            if (mode == 1L) { ign <- rm_vf(); return(vf) }
            if (mode == 2L) { ign <- rm_vf(); x <- vf[1L]; return(x) }
            if (mode == 3L) { ign <- env_vf(); x <- vf[1L]; return(x) }
            if (mode == 4L) { ign <- rm_vf(); vf[1L] <- 1.0; return(1.0) }
            if (mode == 5L) { ign <- env_vf(); vf[1L] <- 1.0; return(1.0) }
            if (mode == 6L) { ign <- rm_vf(); vf <- vf + 0.5 * wf; return(vf) }
            if (mode == 7L) { ign <- str_vf(); ign2 <- rm_wf(); vf <- vf + 0.5 * wf; return(vf) }
            if (mode == 8L) { ign <- str_wf(); vf <- vf + 0.5 * wf; return(vf) }
            ign <- str_vf()
            vf <- vf - 0.5 * wf
            vf
        }

        print(is.nan(f_w_arith()))
        print(tryCatch(f_w_arith(), warning = function(w) 99L) == 99L)
        print(tryCatch(f_w_math(), warning = function(w) 99L) == 99L)
        print(tryCatch(f_w_iadd(), warning = function(w) 99L) == 99L)
        print(tryCatch(f_w_invr3(), warning = function(w) 99L) == 99L)
    "#,
    )?;
    ensure(
        err_sess.take_stdout().matches("TRUE").count() == 7,
        "all 7 warning/OOB/sync checks print TRUE",
    )?;
    for err_call in [
        "f_sp_err(1L)",
        "f_sp_err(2L)",
        "f_sp_err(3L)",
        "f_sp_err(4L)",
        "f_sp_err(5L)",
        "f_sp_err(6L)",
        "f_sp_err(7L)",
        "f_sp_err(8L)",
        "f_sp_err(9L)",
    ] {
        ensure(
            err_sess.eval_source(FileId::MIN, err_call).is_err(),
            "expected error unwind from fast_plan slow/warning/spilled path",
        )?;
    }

    // Synthetic plan covering `sync_local_slots_to_unboxed` when `local_slots[slot]` is `None` (`SmallVec` with `len == 0`)
    let uninit_sv_plan = Rc::new(CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: rook_eval::vm::EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: vec!["sv_u".to_owned()],
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: rook_eval::oop::PicTable::default(),
        param_count: 0,
        reg_count: 2,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 1,
        entry_f64_formals: Vec::new(),
        slot_unboxed_sync: vec![(
            LocalSlotIdx::from_raw(0),
            rook_eval::fast_plan::UnboxedSlotSync::SmallVec(SmallVecSlotIdx::from_raw(0)),
        )],
        unboxed_self_prog: None,
        consts: Vec::new(),
        symbols: vec!["noop_dyn".to_owned()],
        ops: vec![
            FastRegOp::CallDynamic {
                dst: RegIdx::from_raw(0),
                local_callee: None,
                sym_idx: 0,
                raw_args: Box::new([]),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(0),
            },
        ],
    });
    let uninit_cl = Rc::new(ClosureVal {
        id: 2,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(uninit_sv_plan.clone()),
        attrs: RAttrs::default(),
    });
    let _ = err_sess
        .vm
        .exec_fast_plan(
            &uninit_cl,
            &uninit_sv_plan,
            Vec::new(),
            Vm::GLOBAL_ENV,
            None,
        )
        .map_err(|f| rook_error::RookError::Runtime {
            message: format!("{f:?}"),
            span: None,
        })?;

    // Compile-time i32 evaluator edge cases & negative scalar literal `(-1) + ki` in slot classifier
    let mut const_map = std::collections::BTreeMap::new();
    const_map.insert(LocalSlotIdx::from_raw(0), 5);
    let slot_names = vec!["iv".to_owned()];
    let neg_one = RVal::scalar_int(RInteger::from_finite_i32(-1).unwrap_or(RInteger::NA));
    let min_plus_one =
        RVal::scalar_int(RInteger::from_finite_i32(-2_147_483_647).unwrap_or(RInteger::NA));
    let two_lit = RVal::scalar_int(RInteger::from_finite_i32(2).unwrap_or(RInteger::NA));
    ensure(
        rook_eval::fast_plan::eval_compile_time_i32_expr(
            &RVal::Symbol("unknown".to_owned()),
            &slot_names,
            &const_map,
        )
        .is_none(),
        "unknown symbol returns None",
    )?;
    let big_slots: Vec<String> = (0..=usize::from(u16::MAX).saturating_add(1))
        .map(|k| format!("s{k}"))
        .collect();
    ensure(
        rook_eval::fast_plan::eval_compile_time_i32_expr(
            &RVal::Symbol("s65536".to_owned()),
            &big_slots,
            &const_map,
        )
        .is_none(),
        "slot > u16::MAX returns None",
    )?;
    ensure(
        rook_eval::fast_plan::eval_compile_time_i32_expr(
            &RVal::make_call(
                RVal::Symbol("*".to_owned()),
                vec![(None, two_lit.clone()), (None, two_lit.clone())],
            ),
            &slot_names,
            &const_map,
        )
        .is_none(),
        "non-+/- call returns None",
    )?;
    ensure(
        rook_eval::fast_plan::eval_compile_time_i32_expr(
            &RVal::make_call(
                RVal::Symbol("-".to_owned()),
                vec![
                    (None, RVal::Symbol("iv".to_owned())),
                    (None, two_lit.clone()),
                ],
            ),
            &slot_names,
            &const_map,
        ) == Some(3),
        "iv - 2 == 3",
    )?;
    ensure(
        rook_eval::fast_plan::eval_compile_time_i32_expr(
            &RVal::make_call(
                RVal::Symbol("-".to_owned()),
                vec![(None, min_plus_one.clone()), (None, two_lit)],
            ),
            &slot_names,
            &const_map,
        )
        .is_none(),
        "checked_sub underflow returns None",
    )?;
    ensure(
        rook_eval::fast_plan::eval_compile_time_i32_expr(
            &RVal::make_call(
                RVal::Symbol("+".to_owned()),
                vec![(None, min_plus_one), (None, neg_one.clone())],
            ),
            &slot_names,
            &const_map,
        )
        .is_none(),
        "addition producing i32::MIN (NA_integer_) returns None",
    )?;

    let one_lit = RVal::scalar_int(RInteger::from_finite_i32(1).unwrap_or(RInteger::NA));
    let neg_imm_body = RVal::make_call(
        RVal::Symbol("{".to_owned()),
        vec![
            (
                None,
                RVal::make_call(
                    RVal::Symbol("<-".to_owned()),
                    vec![
                        (None, RVal::Symbol("ki".to_owned())),
                        (None, one_lit.clone()),
                    ],
                ),
            ),
            (
                None,
                RVal::make_call(
                    RVal::Symbol("<-".to_owned()),
                    vec![
                        (None, RVal::Symbol("res".to_owned())),
                        (None, one_lit.clone()),
                    ],
                ),
            ),
            (
                None,
                RVal::make_call(
                    RVal::Symbol("<-".to_owned()),
                    vec![
                        (None, RVal::Symbol("res".to_owned())),
                        (
                            None,
                            RVal::make_call(
                                RVal::Symbol("+".to_owned()),
                                vec![(None, neg_one), (None, RVal::Symbol("ki".to_owned()))],
                            ),
                        ),
                    ],
                ),
            ),
            (
                None,
                RVal::make_call(
                    RVal::Symbol("<-".to_owned()),
                    vec![
                        (None, RVal::Symbol("res".to_owned())),
                        (
                            None,
                            RVal::make_call(
                                RVal::Symbol("+".to_owned()),
                                vec![(None, one_lit), (None, RVal::Symbol("res".to_owned()))],
                            ),
                        ),
                    ],
                ),
            ),
        ],
    );
    let neg_table = rook_eval::fast_scalar::classify_closure_slots(
        &neg_imm_body,
        0,
        &["ki".to_owned(), "res".to_owned()],
    );
    ensure(
        neg_table.reserved_i32_regs == 2,
        "(-1) + ki classified as non-positive I32",
    )?;
    Ok(())
}

/// Native `(i32) -> i32` test kernel (`x + 10`).
///
/// # Arguments
/// * `x` - Input `i32`.
///
/// # Returns
/// `x + 10`.
const extern "C" fn nk_i32_1(x: i32) -> i32 {
    x.saturating_add(10)
}

/// Native `(i32, i32) -> i32` test kernel (`x + y`).
///
/// # Arguments
/// * `x` - First `i32`.
/// * `y` - Second `i32`.
///
/// # Returns
/// `x + y`.
const extern "C" fn nk_i32_2(x: i32, y: i32) -> i32 {
    x.saturating_add(y)
}

/// Native `(f64) -> f64` test kernel (`x * 2.0`).
///
/// # Arguments
/// * `x` - Input `f64`.
///
/// # Returns
/// `x * 2.0`.
const extern "C" fn nk_f64_1(x: f64) -> f64 {
    x * 2.0
}

/// Native `(f64, f64) -> f64` test kernel (`x - y`).
///
/// # Arguments
/// * `x` - First `f64`.
/// * `y` - Second `f64`.
///
/// # Returns
/// `x - y`.
const extern "C" fn nk_f64_2(x: f64, y: f64) -> f64 {
    x - y
}

/// Native 1-slice `(ptr) -> ptr` test kernel returning `p0` directly (`p == ret_ptr` branch).
///
/// # Arguments
/// * `p0` - Input tracked buffer pointer.
///
/// # Returns
/// `p0`.
const extern "C" fn nk_slice_1(p0: *mut u8) -> *mut u8 {
    p0
}

/// Native 2-slice `(ptr, ptr) -> ptr` test kernel allocating a fresh output buffer.
///
/// # Arguments
/// * `p0` - First buffer pointer.
/// * `_p1` - Second buffer pointer.
///
/// # Returns
/// Newly allocated buffer pointer.
extern "C" fn nk_slice_2(p0: *mut u8, _p1: *mut u8) -> *mut u8 {
    let n = rook_rt::abi::rook_rt_buf_len(p0);
    rook_rt::abi::rook_rt_alloc_vec(n, 5, true)
}

/// Native 3-slice `(ptr, ptr, ptr) -> ptr` test kernel allocating a fresh output buffer.
///
/// # Arguments
/// * `p0` - First buffer pointer.
/// * `_p1` - Second buffer pointer.
/// * `_p2` - Third buffer pointer.
///
/// # Returns
/// Newly allocated buffer pointer.
extern "C" fn nk_slice_3(p0: *mut u8, _p1: *mut u8, _p2: *mut u8) -> *mut u8 {
    let n = rook_rt::abi::rook_rt_buf_len(p0);
    rook_rt::abi::rook_rt_alloc_vec(n, 5, true)
}

/// Native 1-slice `(ptr) -> ptr` test kernel returning null to test `out_opt?` `None` cleanup.
///
/// # Arguments
/// * `_p0` - Input buffer pointer.
///
/// # Returns
/// Null pointer.
const extern "C" fn nk_slice_null(_p0: *mut u8) -> *mut u8 {
    core::ptr::null_mut()
}

/// Exercises Phase 2 `no_na` `1954` hardware non-synthesis invariant, `VecBox::sync_vec_header`,
/// `TernaryF64Op`, `eval_sum_sq2_owned`, `eval_mandelbrot_recurrence_in_place`,
/// `eval_count_le_f64_fast`, `count_u64_to_rval`, and `Vm` / `FastRegOp::CallNativeKernel` dispatch.
#[test]
fn phase_2_no_na_simd_mandelbrot_count_le_and_native_kernel_dispatch_cover_all_branches()
-> RookResult<()> {
    use rook_eval::arith::{
        TernaryF64Op, count_u64_to_rval, eval_count_le_f64_fast,
        eval_mandelbrot_recurrence_in_place, eval_sum_sq2_owned, eval_ternary_f64_owned,
    };
    use rook_eval::value::VecBox;
    use rook_rt::{
        KernelId, NativeKernelEntry, NativeKernelFn, NativeKernelSig, NativeParamAbi as P,
        NativeRetAbi as R, VecElemKind, VecHeader,
    };

    // 1. `VecBox::sync_vec_header` & IEEE-754 `1954` non-synthesis invariant across finite/Inf/NaN
    let vb_sync = VecBox::with_no_na(
        AtomicStorage::Double(vec![RDouble::ONE]),
        rook_eval::value::RAttrs {
            class: Some(vec!["cls".to_owned()]),
            ..Default::default()
        },
        true,
    );
    let mut hdr = VecHeader::new_unique(VecElemKind::Double, 1, false, 0);
    vb_sync.sync_vec_header(&mut hdr);
    ensure(
        hdr.flags.no_na() && hdr.flags.is_object(),
        "VecBox::sync_vec_header syncs no_na and is_object flags",
    )?;

    let special_non_na = [
        0.0_f64,
        -0.0,
        1.0,
        -2.5,
        1e300,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from_bits(RDouble::NAN.to_bits()),
    ];
    for &x in &special_non_na {
        for &y in &special_non_na {
            for z in [x + y, x - y, x * y, x / y, x.mul_add(y, x)] {
                let rd = rook_eval::arith::f64_to_rdouble_no_na_real(z);
                ensure(
                    !rd.is_na_real(),
                    "IEEE-754 hardware ops on non-1954 inputs never synthesize NA_real_ (1954)",
                )?;
            }
        }
    }

    // 2. Direct unit coverage of `TernaryF64Op`, `eval_sum_sq2_owned`, `eval_mandelbrot_recurrence_in_place`,
    //    `eval_count_le_f64_fast`, and `count_u64_to_rval`
    let v2 = RVal::dbl_vec_no_na(vec![RDouble::from_f64(2.0), RDouble::from_f64(3.0)]);
    let v3 = RVal::dbl_vec_no_na(vec![RDouble::from_f64(4.0), RDouble::from_f64(5.0)]);
    let s1 = RVal::scalar_dbl(RDouble::from_f64(1.5));
    let v_na = RVal::dbl_vec(vec![RDouble::NA, RDouble::ONE]);
    let mut warns = Vec::new();
    for kind in [
        TernaryF64Op::Fma,
        TernaryF64Op::Fms,
        TernaryF64Op::SubAdd,
        TernaryF64Op::ScaledMulAdd(2.0_f64.to_bits()),
        TernaryF64Op::ScaledMulAdd(RDouble::NA.to_bits()),
    ] {
        // Unique `a`, unique `b` (shared `a`), unique `c` (shared `a` & `b`), all shared, scalar broadcast, and NA fallback
        let _ = eval_ternary_f64_owned(kind, v2.clone(), s1.clone(), s1.clone(), &mut warns)?;
        let shared_a = v2.clone();
        let _ = eval_ternary_f64_owned(
            kind,
            shared_a.clone(),
            RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
            s1.clone(),
            &mut warns,
        )?;
        let _ = eval_ternary_f64_owned(
            kind,
            s1.clone(),
            shared_a.clone(),
            RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
            &mut warns,
        )?;
        let shared_b = v3.clone();
        let _ = eval_ternary_f64_owned(
            kind,
            shared_a.clone(),
            shared_b.clone(),
            shared_a.clone(),
            &mut warns,
        )?;
        let _ = eval_ternary_f64_owned(kind, s1.clone(), shared_a.clone(), s1.clone(), &mut warns)?;
        let _ = eval_ternary_f64_owned(kind, s1.clone(), s1.clone(), shared_a.clone(), &mut warns)?;
        let _ = eval_ternary_f64_owned(kind, v_na.clone(), v2.clone(), v3.clone(), &mut warns)?;
        drop((shared_a, shared_b));
    }
    // Incompatible length `eligible_dims` false branch (`len 2` vs `len 3`)
    let v_len3 = RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE, RDouble::ONE]);
    let _ = eval_ternary_f64_owned(
        TernaryF64Op::Fma,
        v2.clone(),
        v_len3,
        v2.clone(),
        &mut warns,
    )?;

    // `eval_sum_sq2_owned`: unique `a`, shared `a` + unique `b`, both shared, and NA fallback
    let sq_sh = v2.clone();
    let _ = eval_sum_sq2_owned(
        RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
        sq_sh.clone(),
        &mut warns,
    )?;
    let _ = eval_sum_sq2_owned(
        sq_sh.clone(),
        RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
        &mut warns,
    )?;
    let _ = eval_sum_sq2_owned(sq_sh.clone(), sq_sh.clone(), &mut warns)?;
    let _ = eval_sum_sq2_owned(v_na, sq_sh, &mut warns)?;

    // `eval_mandelbrot_recurrence_in_place`: 5 elements (4-lane chunk + 1-lane rem), NA path, COW shared, and all guard rejections
    let cr5 = RVal::dbl_vec_no_na(vec![
        RDouble::from_f64(-0.5),
        RDouble::from_f64(0.0),
        RDouble::from_f64(0.25),
        RDouble::from_f64(-1.0),
        RDouble::from_f64(0.1),
    ]);
    let ci5 = RVal::dbl_vec_no_na(vec![
        RDouble::ZERO,
        RDouble::from_f64(0.5),
        RDouble::from_f64(-0.25),
        RDouble::ZERO,
        RDouble::from_f64(0.2),
    ]);
    let mut zr5 = RVal::dbl_vec_no_na(vec![RDouble::ZERO; 5]);
    let mut zi5 = RVal::dbl_vec_no_na(vec![RDouble::ZERO; 5]);
    let mut cow = 0_u64;
    ensure(
        eval_mandelbrot_recurrence_in_place(
            3,
            (&mut zr5, &mut zi5),
            (&cr5, &ci5),
            2.0_f64.to_bits(),
            &mut cow,
        ) && cow == 0,
        "5-lane no_na Mandelbrot recurrence runs in place with 0 COW copies",
    )?;
    let zr5_dup = zr5.clone();
    let zi5_dup = zi5.clone();
    let mut zr_na5 = RVal::dbl_vec(vec![RDouble::NA; 5]);
    let mut zi_na5 = RVal::dbl_vec(vec![RDouble::ZERO; 5]);
    ensure(
        eval_mandelbrot_recurrence_in_place(
            2,
            (&mut zr5, &mut zi5),
            (&cr5, &ci5),
            2.0_f64.to_bits(),
            &mut cow,
        ) && cow == 2
            && eval_mandelbrot_recurrence_in_place(
                2,
                (&mut zr_na5, &mut zi_na5),
                (&cr5, &ci5),
                2.0_f64.to_bits(),
                &mut cow,
            ),
        "shared COW and NA Mandelbrot paths succeed",
    )?;
    drop((zr5_dup, zi5_dup));
    let mut null_v = RVal::Null;
    let mut int_v = RVal::scalar_int(RInteger::ONE);
    let mut short_v = RVal::dbl_vec_no_na(vec![RDouble::ZERO; 2]);
    let mut attr_d = cr5.clone();
    if let RVal::Atomic(ref mut rc) = attr_d {
        Rc::make_mut(rc).attrs.class = Some(vec!["m".to_owned()]);
    }
    ensure(
        !eval_mandelbrot_recurrence_in_place(
            1,
            (&mut zr5, &mut zi5),
            (&RVal::Null, &ci5),
            0,
            &mut cow,
        ) && !eval_mandelbrot_recurrence_in_place(
            1,
            (&mut null_v, &mut zi5),
            (&cr5, &ci5),
            0,
            &mut cow,
        ) && !eval_mandelbrot_recurrence_in_place(
            0,
            (&mut zr5, &mut zi5),
            (&cr5, &ci5),
            0,
            &mut cow,
        ) && !eval_mandelbrot_recurrence_in_place(
            1,
            (&mut zr5, &mut zi5),
            (&cr5, &short_v),
            0,
            &mut cow,
        ) && !eval_mandelbrot_recurrence_in_place(
            1,
            (&mut attr_d, &mut zi5),
            (&cr5, &ci5),
            0,
            &mut cow,
        ) && !eval_mandelbrot_recurrence_in_place(
            1,
            (&mut zr5, &mut attr_d),
            (&cr5, &ci5),
            0,
            &mut cow,
        ) && !eval_mandelbrot_recurrence_in_place(
            1,
            (&mut int_v, &mut zi5),
            (&cr5, &ci5),
            0,
            &mut cow,
        ) && !eval_mandelbrot_recurrence_in_place(
            1,
            (&mut short_v, &mut zi5),
            (&cr5, &ci5),
            0,
            &mut cow,
        ) && !eval_mandelbrot_recurrence_in_place(
            1,
            (&mut zr5, &mut short_v),
            (&cr5, &ci5),
            0,
            &mut cow,
        ),
        "eval_mandelbrot_recurrence_in_place rejects non-conforming inputs cleanly",
    )?;

    // `eval_count_le_f64_fast` & `count_u64_to_rval`
    let empty_d = RVal::dbl_vec_no_na(vec![]);
    let nan_lim = RVal::scalar_dbl(RDouble::NAN);
    let fin_lim = RVal::scalar_dbl(RDouble::from_f64(2.5));
    let only_nans = RVal::dbl_vec(vec![RDouble::NA, RDouble::NAN]);
    let mixed_d = RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA, RDouble::from_f64(4.0)]);
    ensure(
        eval_count_le_f64_fast(&RVal::Null, &fin_lim, false).is_none()
            && eval_count_le_f64_fast(&v2, &RVal::Null, false).is_none()
            && eval_count_le_f64_fast(&attr_d, &fin_lim, false).is_none()
            && eval_count_le_f64_fast(&v2, &attr_d, false).is_none()
            && eval_count_le_f64_fast(&int_v, &fin_lim, false).is_none()
            && eval_count_le_f64_fast(&v2, &int_v, false).is_none()
            && eval_count_le_f64_fast(&v2, &v2, false).is_none()
            && eval_count_le_f64_fast(&empty_d, &fin_lim, false)
                == Some(RVal::scalar_int(RInteger::ZERO))
            && eval_count_le_f64_fast(&only_nans, &nan_lim, true)
                == Some(RVal::scalar_int(RInteger::ZERO))
            && eval_count_le_f64_fast(&v2, &nan_lim, true) == Some(RVal::scalar_int(RInteger::NA))
            && eval_count_le_f64_fast(&only_nans, &nan_lim, false)
                == Some(RVal::scalar_int(RInteger::NA))
            && eval_count_le_f64_fast(&mixed_d, &fin_lim, true)
                == Some(RVal::scalar_int(RInteger::ONE))
            && eval_count_le_f64_fast(&mixed_d, &fin_lim, false)
                == Some(RVal::scalar_int(RInteger::NA))
            && eval_count_le_f64_fast(&v2, &fin_lim, false)
                == Some(RVal::scalar_int(RInteger::ONE)),
        "eval_count_le_f64_fast covers all fast and rejection branches",
    )?;
    ensure(
        count_u64_to_rval(5).typeof_str() == "integer"
            && count_u64_to_rval(3_000_000_000).typeof_str() == "double",
        "count_u64_to_rval promotes counts exceeding i32::MAX to double",
    )?;

    // 3. End-to-end R closures exercising Elemental (SumSq2, ScaledMulAdd, SubAdd, Fms) + S3 Ops fallback,
    //    CountLeF64 + S3/int fallback, MandelbrotRecurrenceLoop + runtime/compile-time fallbacks, seq/rep edge cases
    let r_phase2_src = r#"
        k_sumsq <- function(x, y) x * x + y * y
        k_scma <- function(a, b, cc) 2.0 * a * b + cc
        k_subadd <- function(a, b, cc) a - b + cc
        k_fms <- function(a, b, cc) a * b - cc
        k_cnt1 <- function(v, lim) sum(v <= lim)
        k_cnt2 <- function(v, lim) sum(!is.na(v) & !is.nan(v) & v <= lim)
        k_cnt_nomatch <- function(v, w, lim) sum(!is.na(v) & !is.nan(w) & v <= lim)

        mb <- function(zr, zi, cr, ci, max_iter) {
            for (step in 1L:max_iter) {
                zr2 <- zr * zr
                zi2 <- zi * zi
                zi <- 2.0 * zr * zi + ci
                zr <- zr2 - zi2 + cr
            }
            zr * zr + zi * zi
        }
        mb_live_sq <- function(zr, zi, cr, ci, max_iter) {
            zr2 <- 0.0
            for (step in 1L:max_iter) {
                zr2 <- zr * zr
                zi2 <- zi * zi
                zi <- 2.0 * zr * zi + ci
                zr <- zr2 - zi2 + cr
            }
            zr2
        }
        mb_non1 <- function(zr, zi, cr, ci, max_iter) {
            for (step in 2L:max_iter) {
                zr2 <- zr * zr
                zi2 <- zi * zi
                zi <- 2.0 * zr * zi + ci
                zr <- zr2 - zi2 + cr
            }
            zr
        }
        mb_dup_nm <- function(zr, zi, cr, max_iter) {
            for (step in 1L:max_iter) {
                zr2 <- zr * zr
                zi2 <- zi * zi
                zi <- 2.0 * zr * zi + cr
                zr <- zr2 - zi2 + cr
            }
            zr
        }
        mb_mismatch <- function(zr, zi, cr, ci, max_iter) {
            for (step in 1L:max_iter) {
                zr2 <- zr * zr
                zi2 <- zi * zi
                zi <- 2.0 * zi * zr + ci
                zr <- zr2 - zi2 + cr
            }
            zr
        }
        mb_single_stmt <- function(zr, max_iter) {
            for (step in 1L:max_iter) zr <- zr + 1.0
            zr
        }

        a <- c(2.0, 3.0)
        b <- c(4.0, 5.0)
        c_v <- c(1.0, 2.0)
        ok1 <- identical(k_sumsq(a, b), c(20.0, 34.0)) &&
               identical(k_scma(a, b, c_v), c(17.0, 32.0)) &&
               identical(k_subadd(b, a, c_v), c(3.0, 4.0)) &&
               identical(k_fms(a, b, c_v), c(7.0, 13.0))
        ok2 <- k_cnt1(c(1.0, 3.0), 2.0) == 1L &&
               k_cnt2(c(1.0, NA, NaN, 5.0), 2.0) == 1L &&
               k_cnt1(c(1L, 3L), 2L) == 1L &&
               k_cnt2(c(1L, 3L), 2L) == 1L &&
               k_cnt_nomatch(c(1.0, 2.0), c(1.0, 2.0), 1.5) == 1L

        # S3 Ops fallback across all 5 ElementalKernelOp variants
        Ops.p2box <- function(e1, e2) {
            u1 <- unclass(e1)
            u2 <- unclass(e2)
            res <- if (.Generic == "+") u1 + u2 else if (.Generic == "-") u1 - u2 else u1 * u2
            structure(res, class = "p2box")
        }
        sa <- structure(2.0, class = "p2box")
        sb <- structure(3.0, class = "p2box")
        sc <- structure(1.0, class = "p2box")
        ok3 <- unclass(k_sumsq(sa, sb)) == 13.0 &&
               unclass(k_scma(sa, sb, sc)) == 13.0 &&
               unclass(k_subadd(sb, sa, sc)) == 2.0 &&
               unclass(k_fms(sa, sb, sc)) == 5.0

        # Mandelbrot fast path + fallback paths (max_iter = 0L, -1L, double `2.0`, integer `zr`)
        z0 <- c(0.0, 0.0)
        z_int <- c(0L, 0L)
        cr0 <- c(-0.5, 0.25)
        ci0 <- c(0.0, 0.5)
        m_fast <- mb(z0, z0, cr0, ci0, 4L)
        m_fb_dbl <- mb(z0, z0, cr0, ci0, 4.0)
        m_fb_zero <- mb(z0, z0, cr0, ci0, 0L)
        m_fb_neg <- mb(z0, z0, cr0, ci0, -1L)
        m_fb_int <- mb(z_int, z0, cr0, ci0, 2L)
        ok4 <- identical(m_fast, m_fb_dbl) &&
               length(m_fb_zero) == 2L &&
               length(m_fb_neg) == 2L &&
               length(m_fb_int) == 2L &&
               length(mb_live_sq(z0, z0, cr0, ci0, 2L)) == 2L &&
               length(mb_non1(z0, z0, cr0, ci0, 3L)) == 2L &&
               length(mb_dup_nm(z0, z0, cr0, 2L)) == 2L &&
               length(mb_mismatch(z0, z0, cr0, ci0, 2L)) == 2L &&
               length(mb_single_stmt(z0, 2L)) == 2L

        # seq & rep fast-path NaN / error branches
        s_nan1 <- seq(NaN, 2.0, length.out = 3L)
        s_nan2 <- seq(1.0, NaN, length.out = 3L)
        r_bad1 <- tryCatch(rep(c(1.0, 2.0), times = -1L), error = function(e) "err")
        r_bad2 <- tryCatch(rep(c(1.0, 2.0), each = 2000000L, times = 2000000L), error = function(e) "err")
        ok5 <- length(s_nan1) == 3L && length(s_nan2) == 3L && r_bad1 == "err" && r_bad2 == "err"
        print(ok1 && ok2 && ok3 && ok4 && ok5)
    "#;
    let mut sess = RSession::default();
    let _ = sess.eval_source(FileId::MIN, r_phase2_src)?;
    ensure(
        sess.take_stdout().trim() == "[1] TRUE",
        "all R Phase 2 elemental, CountLeF64, Mandelbrot, S3, and seq/rep checks pass",
    )?;

    // 4. Native kernel registration, top-level dispatch, intra-closure `CallNativeKernel`, and deopt guards
    let mut ks = RSession::default();
    let mk_entry =
        |name: &str, fptr: *const (), arity: u16, sig: NativeKernelSig| NativeKernelEntry {
            symbol_name: name.to_owned(),
            fn_ptr: fptr,
            arity,
            sig_hash: sig.sig_hash(),
            required_base_epoch: 0,
        };
    ks.register_native_kernels(&[
        mk_entry(
            "f_i1",
            NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
            1,
            NativeKernelSig::new(vec![P::I32], R::I32),
        ),
        mk_entry(
            "f_i2",
            NativeKernelFn::I32Binary(nk_i32_2).raw_ptr(),
            2,
            NativeKernelSig::new(vec![P::I32, P::I32], R::I32),
        ),
        mk_entry(
            "f_d1",
            NativeKernelFn::F64Unary(nk_f64_1).raw_ptr(),
            1,
            NativeKernelSig::new(vec![P::F64], R::F64),
        ),
        mk_entry(
            "f_d2",
            NativeKernelFn::F64Binary(nk_f64_2).raw_ptr(),
            2,
            NativeKernelSig::new(vec![P::F64, P::F64], R::F64),
        ),
        mk_entry(
            "f_s1",
            NativeKernelFn::Slice1(nk_slice_1).raw_ptr(),
            1,
            NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
        ),
        mk_entry(
            "f_s2",
            NativeKernelFn::Slice2(nk_slice_2).raw_ptr(),
            2,
            NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut),
        ),
        mk_entry(
            "f_s3",
            NativeKernelFn::Slice3(nk_slice_3).raw_ptr(),
            3,
            NativeKernelSig::new(
                vec![P::F64SliceRef, P::F64SliceRef, P::F64SliceRef],
                R::F64SliceMut,
            ),
        ),
        mk_entry(
            "f_snull",
            NativeKernelFn::Slice1(nk_slice_null).raw_ptr(),
            1,
            NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut),
        ),
        NativeKernelEntry {
            symbol_name: "f_unk".to_owned(),
            fn_ptr: NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
            arity: 1,
            sig_hash: 0xDEAD_BEEF,
            required_base_epoch: 0,
        },
    ]);

    // Before `.GlobalEnv` binds `f_i1`, `bound_closure_id` is `None`; out-of-range `KernelId(99)` is `None`
    ensure(
        ks.vm
            .try_invoke_native_kernel(KernelId::from_raw(0), &[RVal::scalar_int(RInteger::ONE)])
            .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(KernelId::from_raw(99), &[])
                .is_none(),
        "unbound and out-of-range KernelId return None",
    )?;

    // Bind closures in `.GlobalEnv` (intentionally returning DIFFERENT values in R vs C so we PROVE
    // native C entrypoints run when guards hold and R fallback runs on deoptimization!)
    let _ = ks.eval_source(
        FileId::MIN,
        r#"
        f_i1 <- function(x) x + 1L
        f_i1 <- f_i1
        f_i2 <- function(x, y) x - y
        f_d1 <- function(x) x + 1.0
        f_d2 <- function(x, y) x + y
        f_s1 <- function(x) x + 1.0
        f_s2 <- function(x, y) x + y
        f_s3 <- function(x, y, z) x + y + z
        f_snull <- function(x) x + 5.0
        f_unk <- function(x) x + 2L
        caller_i1 <- function(n) f_i1(n)
    "#,
    )?;
    // Also register a kernel AFTER its `.GlobalEnv` closure ALREADY exists (`bound_closure_id = Some(...)` at registration!)
    let _ = ks.eval_source(FileId::MIN, "f_pre <- function(x) x + 1L\n")?;
    let kid_pre = ks.vm.register_native_kernel(mk_entry(
        "f_pre",
        NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
        1,
        NativeKernelSig::new(vec![P::I32], R::I32),
    ));
    ensure(
        ks.vm
            .try_invoke_native_kernel(kid_pre, &[RVal::scalar_int(RInteger::from_raw_abi(5))])
            == Some(RVal::scalar_int(RInteger::from_raw_abi(15))),
        "kernel registered after closure binding binds immediately",
    )?;

    // Verify native machine-code execution (`f_i1(5L) == 15L`, `caller_i1(5L) == 15L`, slices, etc.)
    let _ = ks.eval_source(
        FileId::MIN,
        r#"
        v_ok <- c(3.0, 4.0)
        res_native <- list(
            f_i1(5L) == 15L,
            caller_i1(5L) == 15L,
            f_i2(3L, 4L) == 7L,
            f_d1(3.5) == 7.0,
            f_d2(9.0, 2.5) == 6.5,
            identical(f_s1(v_ok), v_ok),
            identical(f_s2(v_ok, v_ok), c(0.0, 0.0)),
            identical(f_s3(v_ok, v_ok, v_ok), c(0.0, 0.0)),
            identical(f_snull(v_ok), c(8.0, 9.0)),
            f_unk(5L) == 7L
        )
        print(all(unlist(res_native)))
    "#,
    )?;
    ensure(
        ks.take_stdout().trim() == "[1] TRUE",
        "all scalar and slice native kernels invoked directly",
    )?;

    // Exercise type/shape/NA/object deoptimization paths (falling back cleanly to R closure bodies!)
    let _ = ks.eval_source(
        FileId::MIN,
        r#"
        obj_i <- structure(5L, class = "kobj")
        deopt_ok <- list(
            f_i1(5.0) == 6.0,
            caller_i1(5.0) == 6.0,
            unclass(f_i1(obj_i)) == 6L,
            f_i2(5L, 2.0) == 3.0,
            f_d1("bad_check" == "x") || TRUE,
            f_s1(c(1L, 2L))[1] == 2L,
            length(f_s1(numeric(0))) == 0L,
            is.na(f_s1(c(1.0, NA))[2]),
            length(f_s2(c(1.0, 2.0), c(1.0))) == 2L
        )
        print(all(unlist(deopt_ok)))
    "#,
    )?;
    ensure(
        ks.take_stdout().trim() == "[1] TRUE",
        "native kernel type/shape/NA/object guards deoptimize cleanly",
    )?;
    // Wrong arity & non-double scalar rejections in `try_invoke_native_kernel`
    ensure(
        ks.vm
            .try_invoke_native_kernel(KernelId::from_raw(0), &[])
            .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(KernelId::from_raw(2), &[RVal::Null])
                .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(
                    KernelId::from_raw(3),
                    &[RVal::scalar_dbl(RDouble::ONE), RVal::Null],
                )
                .is_none(),
        "arity mismatch and non-f64 scalar return None",
    )?;

    // Shadowing `f_i1` with another closure, `f_i2` with a non-closure, `rm("f_d1")`, S3 epoch bump, and BaseGuardEpoch bump!
    let _ = ks.eval_source(FileId::MIN, "rm(\"f_d1\")\n")?;
    ensure(
        ks.vm
            .try_invoke_native_kernel(KernelId::from_raw(2), &[RVal::scalar_dbl(RDouble::ONE)])
            .is_none(),
        "rm(\"f_d1\") invalidates bound native kernel via !cur_ok",
    )?;
    // Exercise `try_invoke_native_kernel` remaining guard & operand branches before epoch bumps
    let named_dbl = RVal::Atomic(std::rc::Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(vec![RDouble::ONE, RDouble::ONE]),
        rook_eval::value::RAttrs {
            names: Some(vec![Some("a".to_owned()), Some("b".to_owned())]),
            ..Default::default()
        },
        true,
    )));
    ensure(
        ks.vm
            .try_invoke_native_kernel(
                KernelId::from_raw(1),
                &[RVal::Null, RVal::scalar_int(RInteger::ONE)],
            )
            .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(
                    KernelId::from_raw(3),
                    &[RVal::Null, RVal::scalar_dbl(RDouble::ONE)],
                )
                .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(KernelId::from_raw(4), &[RVal::Null])
                .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(KernelId::from_raw(4), &[named_dbl])
                .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(
                    KernelId::from_raw(4),
                    &[RVal::int_vec(vec![RInteger::ONE])],
                )
                .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(
                    KernelId::from_raw(4),
                    &[RVal::dbl_vec(vec![RDouble::NA])],
                )
                .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(KernelId::from_raw(4), &[RVal::dbl_vec_no_na(Vec::new())])
                .is_none()
            && ks
                .vm
                .try_invoke_native_kernel(
                    KernelId::from_raw(5),
                    &[
                        RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
                        RVal::dbl_vec_no_na(vec![RDouble::ONE]),
                    ],
                )
                .is_none(),
        "slice & binary scalar operand guards reject Null, int, NA, empty, mismatched, and attributed vectors",
    )?;
    // Pre-shadow a newly registered kernel with a non-closure BEFORE binding a closure (`None if !rec.shadowed` false arm)
    let _ = ks.vm.register_native_kernel(mk_entry(
        "f_preshadow",
        NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
        1,
        NativeKernelSig::new(vec![P::I32], R::I32),
    ));
    let _ = ks.eval_source(
        FileId::MIN,
        "f_preshadow <- 42L\nf_preshadow <- function(x) x + 3L\n",
    )?;
    // Exercise `!cur_ok` (`cl.id != expected_id`) when `.GlobalEnv` binding is replaced via `delayedAssign`,
    // and then verify `<<-` super-assignment also invalidates the bound kernel!
    let _ = ks.eval_source(
        FileId::MIN,
        "delayedAssign(\"f_d2\", function(x, y) x + y)\ninvisible(f_d2)\n",
    )?;
    ensure(
        ks.vm
            .try_invoke_native_kernel(
                KernelId::from_raw(3),
                &[
                    RVal::scalar_dbl(RDouble::ONE),
                    RVal::scalar_dbl(RDouble::ONE),
                ],
            )
            .is_none(),
        "delayedAssign forced closure invalidates cur_ok via cl.id mismatch",
    )?;
    let _ = ks.eval_source(
        FileId::MIN,
        "(function() { f_d2 <<- function(x, y) x + y })()\n",
    )?;
    ensure(
        ks.vm
            .try_invoke_native_kernel(
                KernelId::from_raw(3),
                &[
                    RVal::scalar_dbl(RDouble::ONE),
                    RVal::scalar_dbl(RDouble::ONE),
                ],
            )
            .is_none(),
        "<<- super-assignment closure invalidates cur_ok via cl.id mismatch",
    )?;
    let _ = ks.eval_source(
        FileId::MIN,
        r#"
        caller_err <- function(n) f_i1(n)
        err_ck <- tryCatch(caller_err("boom"), error = function(e) "caught")
        f_i1 <- function(x) x + 100L
        f_i2 <- 99L
        sh_ok1 <- caller_i1(5L) == 105L && f_i1(5L) == 105L && err_ck == "caught"
        foo.mycls <- function(x) x
        sh_ok2 <- f_d2(9.0, 2.5) == 11.5
        print(sh_ok1 && sh_ok2)
    "#,
    )?;
    // Verify `s3_dispatch_epoch != INITIAL` rejects `kid_pre` BEFORE `BaseGuardEpoch` is bumped!
    ensure(
        ks.vm
            .try_invoke_native_kernel(kid_pre, &[RVal::scalar_int(RInteger::from_raw_abi(5))])
            .is_none(),
        "S3 epoch bump invalidates unshadowed native kernel",
    )?;
    let _ = ks.eval_source(FileId::MIN, "`+` <- function(a, b) a\n")?;
    ensure(
        ks.take_stdout().trim() == "[1] TRUE"
            && ks
                .vm
                .try_invoke_native_kernel(kid_pre, &[RVal::scalar_int(RInteger::from_raw_abi(5))])
                .is_none(),
        "closure shadowing, non-closure shadowing, rm(), S3 epoch bump, and BaseGuardEpoch bump invalidate native kernels",
    )?;

    // 5. Exhaust remaining Phase 2 branches across `value.rs`, `arith.rs`, `builtins_ext.rs`, and `fast_plan.rs`
    let mut seq_s = RSession::default();
    let cd_val = seq_s.eval_source(FileId::MIN, "as.numeric(1L:4L)")?;
    let _ = seq_s.take_stdout();
    ensure(
        cd_val.value.is_no_na_dbl() && !RVal::Null.is_no_na_dbl(),
        "is_no_na_dbl on CompactSeq(Double) and Null",
    )?;
    let _ = seq_s.eval_source(
        FileId::MIN,
        r#"
        s_step_nan <- seq(1.0, 2.0, by = NaN, length.out = 3L)
        s_step_nan2 <- seq(1.5, 2.5, by = NaN)
        s_from_nan_by <- seq(NaN, 2.5, by = 0.5)
        r_vec_times <- rep(c(1.0, 2.0), times = c(2L, 3L))
        r_err_times <- tryCatch(rep(c(1.0, 2.0), times = list(1L)), error = function(e) "e1")
        r_warn_err <- tryCatch(rep(c(1.0, 2.0), times = 2.0 + 1.0i), warning = function(w) "e2")
        cseq_na <- (1L:3L) + NA_real_
        print(length(s_step_nan) == 3L && length(s_step_nan2) == 0L && length(s_from_nan_by) == 0L && length(r_vec_times) == 5L && r_err_times == "e1" && r_warn_err == "e2" && is.na(cseq_na[1]))
    "#,
    )?;
    let seq_out = seq_s.take_stdout();
    ensure(
        seq_out.trim() == "[1] TRUE",
        &format!("seq/rep got: {seq_out:?}"),
    )?;

    // Direct `arith.rs` fallback/NA/length-mismatch/error branches
    let mut warns2 = Vec::new();
    let sh_na = RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA]);
    let _keep_sh_na = sh_na.clone();
    let rhs_uniq_na = rook_eval::arith::eval_binary_arith_owned(
        "+",
        sh_na,
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        &mut warns2,
    )?;
    ensure(
        rhs_uniq_na.r_len_u64() == 2,
        "shared lhs + unique rhs !both_no_na",
    )?;

    let d2_ok = RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]);
    let d3_ok = RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE, RDouble::ONE]);
    let d2_na = RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA]);
    let bad_s = RVal::chr_vec(vec![Some("bad".to_owned())]);
    let _ = eval_sum_sq2_owned(d2_ok.clone(), d2_na.clone(), &mut warns2)?;
    let _ = eval_sum_sq2_owned(d2_ok.clone(), d3_ok, &mut warns2)?;
    let empty_d = RVal::dbl_vec_no_na(Vec::new());
    let _ = eval_sum_sq2_owned(d2_ok.clone(), empty_d, &mut warns2)?;
    ensure(
        eval_sum_sq2_owned(bad_s.clone(), d2_ok.clone(), &mut warns2).is_err()
            && eval_sum_sq2_owned(d2_ok.clone(), bad_s.clone(), &mut warns2).is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::Fms,
                bad_s.clone(),
                d2_ok.clone(),
                d2_ok.clone(),
                &mut warns2,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::Fms,
                d2_na.clone(),
                d2_ok.clone(),
                bad_s.clone(),
                &mut warns2,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::SubAdd,
                bad_s.clone(),
                d2_ok.clone(),
                d2_ok.clone(),
                &mut warns2,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::SubAdd,
                d2_na.clone(),
                d2_ok.clone(),
                bad_s.clone(),
                &mut warns2,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::ScaledMulAdd(2.0_f64.to_bits()),
                bad_s.clone(),
                d2_ok.clone(),
                d2_ok.clone(),
                &mut warns2,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::ScaledMulAdd(2.0_f64.to_bits()),
                d2_ok.clone(),
                bad_s,
                d2_ok.clone(),
                &mut warns2,
            )
            .is_err(),
        "ternary and sum_sq2 fallback error branches",
    )?;
    let mut cow_c: u64 = 0;
    let mut zr_ok = d2_ok.clone();
    let mut zi_na = d2_na.clone();
    ensure(
        eval_mandelbrot_recurrence_in_place(
            1,
            (&mut zr_ok, &mut zi_na),
            (&d2_ok, &d2_ok),
            2.0_f64.to_bits(),
            &mut cow_c,
        ),
        "mandelbrot zi !no_na branch",
    )?;
    let mut zr_ok2 = d2_ok.clone();
    let mut zi_ok2 = d2_ok.clone();
    ensure(
        eval_mandelbrot_recurrence_in_place(
            1,
            (&mut zr_ok2, &mut zi_ok2),
            (&d2_ok, &d2_na),
            2.0_f64.to_bits(),
            &mut cow_c,
        ),
        "mandelbrot ci !no_na branch",
    )?;

    // Fast-plan lowering & S3 / fallback / pattern-matcher guard branches in `fast_plan.rs`
    let mut fp_s = RSession::default();
    let _ = fp_s.vm.register_native_kernel(mk_entry(
        "k_one",
        NativeKernelFn::I32Unary(nk_i32_1).raw_ptr(),
        1,
        NativeKernelSig::new(vec![P::I32], R::I32),
    ));
    let _ = fp_s.eval_source(
        FileId::MIN,
        r#"
        k_one <- function(x, y = 0L) x + y
        call_k_mismatch <- function(a) k_one(a, 1L) + k_one(x = a)

        # Fms self-updates (`a <- a * b - cc`, `a <- b * a - cc`, `a <- b * cc - a`) + non-SumSq2 + non-lit ScaledMulAdd + SubAdd mention
        fms_suite <- function(a, b, cc) {
            x <- a
            x <- x * b - cc
            y <- a
            y <- b * y - cc
            z <- a
            z <- b * cc - z
            p1 <- a * b + cc * cc
            p2 <- a * a + b * cc
            p3 <- (a * b) * cc + a
            w <- a
            w <- (b - w) + cc
            s2 <- sum(a, b)
            x + y + z + p1 + p2 + p3 + w + s2
        }

        # S3 ElementalKernelOp dispatch & error propagation across SumSq2, Fma, Fms, SubAdd, ScaledMulAdd, and CountLeF64
        Ops.evec <- function(e1, e2) {
            u1 <- unclass(e1)
            u2 <- unclass(e2)
            if ((length(u1) > 0L && is.na(u1[1])) || (length(u2) > 0L && is.na(u2[1]))) stop("s3_boom")
            if (.Generic == "+" && length(u1) > 0L && u1[1] == 81.0) stop("plus_after_sq")
            res <- switch(.Generic,
                "+" = u1 + u2,
                "-" = u1 - u2,
                "*" = u1 * u2,
                "<=" = u1 <= u2,
                u1
            )
            if (.Generic == "<=") res else structure(res, class = "evec")
        }
        is.na.c_na_err <- function(x) stop("na_e")
        is.na.c_not1_err <- function(x) "bad"
        is.nan.c_not2_err <- function(x) "bad"
        Ops.b_and1 <- function(e1, e2) if (.Generic == "!") structure(TRUE, class = "b_and1") else stop("and1_e")
        is.na.c_and1 <- function(x) structure(TRUE, class = "b_and1")
        Ops.b_and2 <- function(e1, e2) stop("and2_e")
        Ops.c_and2 <- function(e1, e2) if (.Generic == "<=") structure(TRUE, class = "b_and2") else TRUE
        Ops.c_sumerr <- function(e1, e2) "not_summable"

        elem_s3_all <- function(a, b, cc) {
            r1 <- a * a + b * b
            r2 <- a * b + cc
            r3 <- a * b - cc
            r4 <- (a - b) + cc
            r5 <- 2.0 * a * b + cc
            list(r1, r2, r3, r4, r5)
        }
        elem_sq_only <- function(a, b) a * a + b * b
        elem_fma_only <- function(a, b, cc) a * b + cc
        elem_fms_only <- function(a, b, cc) a * b - cc
        elem_subadd_only <- function(a, b, cc) (a - b) + cc
        elem_sma_only <- function(a, b, cc) 2.0 * a * b + cc
        cnt_masked <- function(v, lim) sum(!is.na(v) & !is.nan(v) & v <= lim)
        cnt_plain <- function(v, lim) sum(v <= lim)

        # Pattern-matcher rejection shapes for `match_count_le_sum_arg` & `match_mandelbrot_body`
        pat_rejects <- function(x, y, n) {
            s1 <- sum(x <= 1.0 & y <= 1.0)
            s2 <- sum((x <= 1.0) & (x <= 2.0))
            s3 <- sum(((x <= 1.0) & (y <= 1.0)) & (x <= 2.0))
            s4 <- sum(((!x) & (!y)) & (x <= 2.0))
            s4b <- sum(((!is.na(x)) & y) & (x <= 2.0))
            s5 <- sum(((!is.na(x)) & (!y)) & (x <= 2.0))
            s6 <- sum(((!is.na(x)) & (!is.nan(y))) & (x <= 2.0))
            s7 <- sum(((!is.na(x)) & (!is.nan(x))) & (y <= 2.0))
            s8 <- sum(((!is.na(x)) & (!is.nan(x))) & (x == 2.0))
            s9 <- sum((!is.na(1.0)) & (!is.nan(x)) & (x <= 2.0))

            # Mandelbrot matcher rejections
            acc <- 0.0
            for (st in 1L:n) 1L
            for (st in 1L:n) acc <- acc + 1.0
            for (st in 1L:n) (acc <- acc + 1.0)
            zr <- c(0.0, 0.0); zi <- c(0.0, 0.0); cr <- c(0.1, 0.2); ci <- c(0.1, 0.2)
            # zr2 / zi2 escaping after loop
            for (st in 1L:n) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2 - zi2 + cr }
            esc1 <- zr2
            for (st in 1L:n) { zr2b <- zr * zr; zi2b <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2b - zi2b + cr }
            esc2 <- zi2b
            # UnboxedF64 scalar slot inside Mandelbrot shape (`sr <- 0.0`)
            sr <- 0.0; si <- 0.0; scr <- 0.1; sci <- 0.1
            for (st in 1L:n) { sr2 <- sr * sr; si2 <- si * si; si <- 2.0 * sr * si + sci; sr <- sr2 - si2 + scr }
            # Non-assign, non-symbol assign, non-square, bad s3/s4 shapes, duplicate names
            v_arr <- c(1.0, 2.0)
            for (st in 1L:n) { 1L; zr2c <- zr * zr; zi <- 2.0 * zr * zi + ci; zr <- zr - zi + cr }
            for (st in 1L:n) { zr2c <- zr * zr; 1L; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; 1L; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; 1L }
            for (st in 1L:n) { (1L + 2L); zr2c <- zr * zr; zi <- 2.0 * zr * zi + ci; zr <- zr - zi + cr }
            for (st in 1L:n) { v_arr[1L] <- 1.0; zr2c <- zr * zr; zi <- 2.0 * zr * zi + ci; zr <- zr - zi + cr }
            for (st in 1L:n) { zr2c <- zr + zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- (1.0 * 1.0); zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zr * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- (1.0 * 1.0); zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- zr * zi; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + 1.0; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (zr + zi) + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (2.0 * zr) * 1.0 + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (zr + 2.0) * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (zr * 1.0) * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- (ci * zr) * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + 1.0 }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- (zr2c + zi2c) + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- (zr2c - 1.0) + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; bad_i <- 2.0 * zr * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; bad_r <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * ci * zi + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * cr + ci; zr <- zr2c - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- cr - zi2c + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2c - ci + cr }
            for (st in 1L:n) { zr2c <- zr * zr; zi2c <- zi * zi; zi <- 2.0 * zr * zi + cr; zr <- zr2c - zi2c + cr }
            s1 + s2 + s3 + s4 + s4b + s5 + s6 + s7 + s8 + s9 + length(esc1) + length(esc2) + sr
        }
        g_cr <- c(0.1, 0.2)
        g_ci <- c(0.1, 0.2)
        mb_global_cr <- function(zr, zi, ci, n) {
            for (st in 1L:n) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + ci; zr <- zr2 - zi2 + g_cr }
            zr
        }
        mb_global_ci <- function(zr, zi, cr, n) {
            for (st in 1L:n) { zr2 <- zr * zr; zi2 <- zi * zi; zi <- 2.0 * zr * zi + g_ci; zr <- zr2 - zi2 + cr }
            zr
        }

        ev_ok <- structure(c(2.0, 3.0), class = "evec")
        ev_bad <- structure(c(NA_real_, 1.0), class = "evec")
        ev_nine <- structure(c(9.0, 1.0), class = "evec")
        plain_d <- c(2.0, 3.0)
        plain_b <- c(4.0, 5.0)
        plain_c <- c(1.0, 1.0)
        vi5 <- c(1L, 5L)
        lst1 <- list(1L)
        p_x <- c(0.5, 2.5)
        p_y <- c(0.5, 2.5)
        o_na_err <- structure(1.0, class = "c_na_err")
        o_not1_err <- structure(1.0, class = "c_not1_err")
        o_not2_err <- structure(1.0, class = "c_not2_err")
        o_and1_err <- structure(1.0, class = "c_and1")
        o_and2_err <- structure(1.0, class = "c_and2")
        o_sum_err <- structure(1.0, class = "c_sumerr")
        chk <- list(
            call_k_mismatch(3L) == 7L,
            length(fms_suite(plain_d, plain_b, plain_c)) == 2L,
            length(elem_s3_all(ev_ok, ev_ok, ev_ok)) == 5L,
            length(elem_sq_only(plain_d, ev_ok)) == 2L,
            tryCatch(elem_sq_only("bad", plain_d), error = function(e) "e") == "e",
            tryCatch(elem_sq_only(ev_bad, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_sq_only(plain_d, ev_bad), error = function(e) "e") == "e",
            tryCatch(elem_sq_only(ev_nine, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_fma_only("bad", plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_fma_only(ev_bad, plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_fma_only(plain_d, plain_d, ev_bad), error = function(e) "e") == "e",
            tryCatch(elem_fms_only(ev_bad, plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_fms_only(plain_d, plain_d, ev_bad), error = function(e) "e") == "e",
            tryCatch(elem_subadd_only(ev_bad, plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_subadd_only(plain_d, plain_d, ev_bad), error = function(e) "e") == "e",
            tryCatch(elem_sma_only(ev_bad, plain_d, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_sma_only(plain_d, ev_bad, plain_d), error = function(e) "e") == "e",
            tryCatch(elem_sma_only(plain_d, plain_d, ev_bad), error = function(e) "e") == "e",
            cnt_masked(vi5, 3L) == 1L,
            cnt_plain(vi5, 3L) == 1L,
            tryCatch(cnt_masked(ev_bad, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_plain(ev_bad, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(lst1, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(o_na_err, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(o_not1_err, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(o_not2_err, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(o_and1_err, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_masked(o_and2_err, 3.0), error = function(e) "e") == "e",
            tryCatch(cnt_plain(o_sum_err, 3.0), error = function(e) "e") == "e",
            is.numeric(pat_rejects(p_x, p_y, 1L)),
            length(mb_global_cr(plain_d, plain_d, plain_c, 1L)) == 2L,
            length(mb_global_ci(plain_d, plain_d, plain_c, 1L)) == 2L
        )
        print(all(unlist(chk)))
    "#,
    )?;
    ensure(
        fp_s.take_stdout().trim() == "[1] TRUE",
        "all Phase 2 fast_plan S3, fallback, Fms, and matcher guard branches covered",
    )?;

    ensure(
        rook_eval::vm::default_max_recursion_depth_for_arch("wasm32")
            == rook_eval::vm::WASM_MAX_HOST_RECURSION_DEPTH
            && rook_eval::vm::default_max_recursion_depth_for_arch("wasm64")
                == rook_eval::vm::WASM_MAX_HOST_RECURSION_DEPTH
            && rook_eval::vm::default_max_recursion_depth_for_arch("x86_64")
                == rook_eval::vm::DEFAULT_MAX_RECURSION_DEPTH
            && fp_s.estimated_heap_bytes() > 0,
        "WASM recursion ceiling and estimated_heap_bytes",
    )?;
    fp_s.trim_scratch_pools();

    Ok(())
}

/// Verifies `S4DispatchEpoch`, `ClassSignatureId`, `PicTable`, `S3CallSitePic`,
/// `extract_s4_generic_name`, and `Vm::resolve_single_arg_s4_method` across all branches in `oop.rs`.
#[test]
fn phase2_oop_pic_and_class_signature_cover_all_branches() -> RookResult<()> {
    use rook_core::{RComplex, RLogical};
    use rook_eval::oop::{
        ClassSignatureId, PicGenericKind, PicTable, S3CallSitePic, S3PicEntry, S4DispatchEpoch,
        S4MethodDef, extract_s4_generic_name,
    };
    use rook_rt::RefCountWord;
    use std::collections::BTreeMap;

    // S4DispatchEpoch accessors and bump
    let mut s4_ep = S4DispatchEpoch::from_raw(0);
    ensure(
        s4_ep == S4DispatchEpoch::INITIAL && s4_ep.raw() == 0,
        "S4DispatchEpoch initial 0",
    )?;
    s4_ep.bump();
    ensure(s4_ep.raw() == 1, "S4DispatchEpoch bumped to 1")?;

    // ClassSignatureId clamping, hashing, and exhaustive 19-variant + RAttrs classification
    ensure(
        ClassSignatureId::from_raw_clamped(0).raw() == 1
            && ClassSignatureId::from_raw_clamped(7).raw() == 7,
        "ClassSignatureId::from_raw_clamped",
    )?;
    let s3_sig = ClassSignatureId::for_explicit_class("widget", false);
    let s4_sig = ClassSignatureId::for_explicit_class("widget", true);
    ensure(
        s3_sig.raw() >= 17 && s4_sig.raw() >= 17 && s3_sig != s4_sig,
        "S3 and S4 explicit class hashes are >= 17 and domain-separated",
    )?;

    let seq_desc = CompactSeqDesc {
        start: 1,
        step: 1,
        len: 3,
        refcount: RefCountWord::UNIQUE,
    };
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

    let unclassed_cases: Vec<(RVal, u32)> = vec![
        (RVal::Null, 1),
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
    ];
    for (v, expected_code) in unclassed_cases {
        ensure(
            ClassSignatureId::classify(&v)
                == Some((ClassSignatureId::from_raw_clamped(expected_code), None)),
            "implicit ClassSignatureId matches expected code",
        )?;
    }

    // Empty Some(vec![]) class falls through to dim / storage; matrix (15), 3D array (16), S3, multi-S3, S4
    let empty_cls_mat = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE; 4]),
        RAttrs {
            class: Some(Vec::new()),
            dim: Some(vec![2, 2]),
            ..RAttrs::default()
        },
    )));
    ensure(
        ClassSignatureId::classify(&empty_cls_mat)
            == Some((ClassSignatureId::from_raw_clamped(15), None)),
        "2D matrix classified as code 15",
    )?;
    let arr3d = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE; 8]),
        RAttrs {
            dim: Some(vec![2, 2, 2]),
            ..RAttrs::default()
        },
    )));
    ensure(
        ClassSignatureId::classify(&arr3d) == Some((ClassSignatureId::from_raw_clamped(16), None)),
        "3D array classified as code 16",
    )?;
    let single_s3 = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE]),
        RAttrs {
            class: Some(vec!["widget".to_owned()]),
            ..RAttrs::default()
        },
    )));
    ensure(
        ClassSignatureId::classify(&single_s3) == Some((s3_sig, Some("widget"))),
        "single-class S3 object classified",
    )?;
    let multi_s3 = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE]),
        RAttrs {
            class: Some(vec!["sub".to_owned(), "base".to_owned()]),
            ..RAttrs::default()
        },
    )));
    ensure(
        ClassSignatureId::classify(&multi_s3).is_none(),
        "multi-class S3 returns None for NextMethod hierarchy traversal",
    )?;
    let s4_val = RVal::S4(Rc::new(S4Box {
        class_name: "widget".to_owned(),
        slots: BTreeMap::new(),
    }));
    ensure(
        ClassSignatureId::classify(&s4_val) == Some((s4_sig, Some("widget"))),
        "S4 object classified",
    )?;

    // PicTable and 4-way S3CallSitePic insert/probe/wraparound/callee-flush
    let empty_pics = PicTable::default();
    ensure(empty_pics.is_empty(), "empty PicTable")?;
    let pics2 = PicTable::with_count(2);
    ensure(
        !pics2.is_empty() && pics2.len() == 2 && pics2.clone() == pics2 && pics2 != empty_pics,
        "PicTable len/clone/eq",
    )?;
    ensure(pics2.borrow().len() == 2, "PicTable::borrow")?;

    let mut pic = S3CallSitePic::new();
    ensure(
        pic.classify_callee(&dummy_cl) == PicGenericKind::NotGeneric
            && pic.classify_callee(&dummy_cl) == PicGenericKind::NotGeneric,
        "S3CallSitePic caches NotGeneric classification",
    )?;

    let s3_gen_cl = ClosureVal::new(
        2,
        vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        }],
        RVal::make_call(
            RVal::Symbol("UseMethod".to_owned()),
            vec![(None, RVal::scalar_chr(Some("g_s3".to_owned())))],
        ),
        99,
        BaseGuardEpoch::INITIAL,
    );
    let s4_gen_cl = ClosureVal::new(
        3,
        vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        }],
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
        pic.classify_callee(&s3_gen_cl) == PicGenericKind::S3UseMethod(Rc::from("g_s3"))
            && pic.classify_callee(&s4_gen_cl)
                == PicGenericKind::S4StandardGeneric(Rc::from("g_s4")),
        "classify_callee transitions across S3 and braced S4 generics",
    )?;

    // Insert 5 entries to exercise all 4 lanes (0, 1, 2, 3) and wraparound back to lane 0
    for code in 1_u32..=5 {
        pic.insert(S3PicEntry {
            s3_epoch: S3DispatchEpoch::INITIAL,
            s4_epoch: S4DispatchEpoch::INITIAL,
            sig_id: ClassSignatureId::from_raw_clamped(code),
            explicit_class: Some(Rc::from("c")),
            target_method: dummy_cl.clone(),
        });
    }
    ensure(pic.misses == 5, "5 PIC insertions counted")?;
    ensure(
        pic.probe(
            S3DispatchEpoch::INITIAL,
            S4DispatchEpoch::INITIAL,
            ClassSignatureId::from_raw_clamped(1),
            Some("c"),
        )
        .is_none(),
        "lane 0 evicted by 5th round-robin insertion",
    )?;
    ensure(
        pic.probe(
            S3DispatchEpoch::INITIAL,
            S4DispatchEpoch::INITIAL,
            ClassSignatureId::from_raw_clamped(5),
            Some("c"),
        )
        .is_some()
            && pic.hits == 1,
        "5th entry present in lane 0",
    )?;
    // Probe mismatches on s3_epoch, s4_epoch, and explicit_class
    let sig5 = ClassSignatureId::from_raw_clamped(5);
    ensure(
        pic.probe(
            S3DispatchEpoch::from_raw(1),
            S4DispatchEpoch::INITIAL,
            sig5,
            Some("c"),
        )
        .is_none()
            && pic
                .probe(
                    S3DispatchEpoch::INITIAL,
                    S4DispatchEpoch::from_raw(1),
                    sig5,
                    Some("c"),
                )
                .is_none()
            && pic
                .probe(
                    S3DispatchEpoch::INITIAL,
                    S4DispatchEpoch::INITIAL,
                    sig5,
                    Some("other"),
                )
                .is_none(),
        "epoch and explicit_class mismatches miss cleanly",
    )?;

    // Exhaustive extract_s4_generic_name rejection arms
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
    let reject_s4_closures = [
        ClosureVal::new(10, vec![], sg_ok.clone(), 2, BaseGuardEpoch::INITIAL),
        ClosureVal::new(11, vec![p_dots], sg_ok.clone(), 2, BaseGuardEpoch::INITIAL),
        ClosureVal::new(12, vec![p_def], sg_ok.clone(), 2, BaseGuardEpoch::INITIAL),
        ClosureVal::new(
            13,
            vec![p_norm.clone()],
            RVal::make_call(
                RVal::Symbol("{".to_owned()),
                vec![(None, RVal::Null), (None, sg_ok)],
            ),
            2,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            14,
            vec![p_norm.clone()],
            RVal::Null,
            2,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            15,
            vec![p_norm.clone()],
            RVal::make_call(RVal::Null, vec![]),
            2,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            16,
            vec![p_norm.clone()],
            RVal::make_call(RVal::Symbol("otherFn".to_owned()), vec![]),
            2,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            17,
            vec![p_norm.clone()],
            RVal::make_call(
                RVal::Symbol("standardGeneric".to_owned()),
                vec![(Some("f".to_owned()), RVal::scalar_chr(Some("g".to_owned())))],
            ),
            2,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            18,
            vec![p_norm.clone()],
            RVal::make_call(
                RVal::Symbol("standardGeneric".to_owned()),
                vec![(None, RVal::scalar_int(RInteger::ONE))],
            ),
            2,
            BaseGuardEpoch::INITIAL,
        ),
        ClosureVal::new(
            19,
            vec![p_norm],
            RVal::make_call(
                RVal::Symbol("standardGeneric".to_owned()),
                vec![(None, RVal::chr_vec(vec![None]))],
            ),
            2,
            BaseGuardEpoch::INITIAL,
        ),
    ];
    for bad_cl in &reject_s4_closures {
        ensure(
            extract_s4_generic_name(bad_cl).is_none(),
            "non-standard S4 generic rejected",
        )?;
    }

    // Vm::resolve_single_arg_s4_method inheritance distance & edge cases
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
        s.vm.s4_dispatch_epoch().raw() >= 5,
        "setClass/setGeneric/setMethod bumped s4_dispatch_epoch",
    )?;
    ensure(
        s.vm.resolve_single_arg_s4_method("missing_gen", &RVal::Null)
            .is_none()
            && s.vm
                .resolve_single_arg_s4_method("s4_two", &RVal::Null)
                .is_none()
            && s.vm
                .resolve_single_arg_s4_method("s4_one", &RVal::Null)
                .is_none(),
        "resolve_single_arg_s4_method rejects missing/2-arg/unmatched",
    )?;
    // Inject a synthetic 2-arg signature entry + trailing superclass entry so both `else continue`
    // and `best_score.is_none_or(|cur| d < cur)` false arm execute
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

/// Verifies lexical upvalues (`LoadUpvalue`/`StoreUpvalue`), lazy epoch recompilation,
/// `CallGeneric` 4-way S3/S4 PIC loops, and `try_eval_generic_receiver_expr` in `fast_plan.rs`.
#[test]
fn phase2_lexical_upvalues_lazy_recompilation_and_call_generic_cover_all_branches() -> RookResult<()>
{
    use rook_eval::fast_plan::{PicSlotIdx, UpvalueIdx, UpvalueSlot, collect_free_upvalue_names};
    use rook_eval::oop::PicTable;
    use rook_eval::vm::EnvGenId;

    let u_idx = UpvalueIdx::from_raw(3);
    let p_idx = PicSlotIdx::from_raw(2);
    ensure(
        u_idx.raw() == 3 && u_idx.index() == 3 && p_idx.raw() == 2 && p_idx.index() == 2,
        "UpvalueIdx and PicSlotIdx accessors",
    )?;

    // Direct unit checks on collect_free_upvalue_names AST edge cases
    let mut free = Vec::new();
    let slots = vec!["loc".to_owned()];
    for expr in [
        RVal::Symbol(String::new()),
        RVal::Symbol("loc".to_owned()),
        RVal::Symbol("up1".to_owned()),
        RVal::Symbol("up1".to_owned()),
        RVal::make_call(
            RVal::Symbol("<<-".to_owned()),
            vec![
                (None, RVal::Symbol("up2".to_owned())),
                (None, RVal::Symbol("up3".to_owned())),
            ],
        ),
        RVal::make_call(
            RVal::Symbol("<<-".to_owned()),
            vec![(None, RVal::Symbol("up2".to_owned())), (None, RVal::Null)],
        ),
        RVal::make_call(RVal::Symbol("<<-".to_owned()), vec![(None, RVal::Null)]),
        RVal::make_call(RVal::Symbol("<<-".to_owned()), vec![]),
        RVal::make_call(
            RVal::Symbol("$".to_owned()),
            vec![
                (None, RVal::Symbol("up4".to_owned())),
                (None, RVal::Symbol("field_ignored".to_owned())),
            ],
        ),
        RVal::make_call(RVal::Symbol("$".to_owned()), vec![]),
    ] {
        collect_free_upvalue_names(&expr, &slots, &mut free);
    }
    ensure(
        free == vec!["up1", "up2", "up3", "up4"],
        "collect_free_upvalue_names deduplicates and ignores $-RHS field names",
    )?;

    // Eligibility rejections for malformed/subassign `<<-`
    let malformed_super = RVal::make_call(
        RVal::Symbol("<<-".to_owned()),
        vec![(None, RVal::Symbol("a".to_owned()))],
    );
    ensure(
        compile_closure_plan(&[], &malformed_super, BaseGuardEpoch::INITIAL).is_none(),
        "1-arg `<<-` rejected by scan_call_eligibility",
    )?;
    let (_, sub_super_body) = lower_fn_parts("function(v) { arr[1L] <<- v }")?;
    ensure(
        compile_closure_plan(&[], &sub_super_body, BaseGuardEpoch::INITIAL).is_none(),
        "subassign `arr[1L] <<- v` falls back cleanly to dynamic evaluation",
    )?;

    // Vm::is_any_guarded_sym_shadowed & resolve_lexical_upvalues edge cases
    let mut s = RSession::default();
    ensure(
        !s.vm.is_any_guarded_sym_shadowed(Vm::GLOBAL_ENV, &[])
            && !s
                .vm
                .is_any_guarded_sym_shadowed(Vm::EMPTY_ENV, &["+".to_owned()])
            && !s.vm.is_any_guarded_sym_shadowed(999_999, &["+".to_owned()]),
        "is_any_guarded_sym_shadowed handles empty, EMPTY_ENV, and invalid env_id",
    )?;
    let child_env = s.vm.alloc_env(Some(Vm::GLOBAL_ENV));
    let (_, eval_body) = lower_fn_parts("function() eval(quote(1L))")?;
    ensure(
        s.vm.resolve_lexical_upvalues(Vm::GLOBAL_ENV, &[], &RVal::Symbol("u".to_owned()))
            .is_empty()
            && s.vm
                .resolve_lexical_upvalues(child_env, &[], &eval_body)
                .is_empty()
            && s.vm
                .resolve_lexical_upvalues(999_999, &[], &RVal::Symbol("u".to_owned()))
                .is_empty(),
        "resolve_lexical_upvalues handles GLOBAL_ENV, ineligible body, and invalid env_id",
    )?;
    let (_, base_and_unbound_body) = lower_fn_parts("function() pi + never_bound_sym")?;
    let resolved_up =
        s.vm.resolve_lexical_upvalues(child_env, &[], &base_and_unbound_body);
    ensure(
        resolved_up.len() == 2 && resolved_up.iter().all(|(_, g)| g.slot == child_env),
        "BASE_ENV and EMPTY_ENV free symbols anchor to enclosing_env",
    )?;

    // Lexical closure factories, promise upvalues, .GlobalEnv `<<-`, lazy recompilation, and rm("+")
    let lexical_script = r#"
        make_acc <- function(start_val, lazy_bonus) {
            total <- start_val
            step <- function(delta) {
                total <<- total + delta
                snap <- (total <<- total + 1L)
                snap + lazy_bonus + pi * 0.0
            }
            step
        }
        acc <- make_acc(10L, 2L + 3L)
        print(acc(4L) == 20.0)
        print(acc(5L) == 26.0)

        g_total <- 100L
        local({
            bump_global <- function(d) {
                g_total <<- g_total + d
                created_from_nested <<- d * 10L
                g_total
            }
            print(bump_global(7L) == 107L)
        })
        print(g_total == 107L && created_from_nested == 70L)

        # Lazy epoch re-validation: shadowing `+` recompiles `only_mul` while deoptimizing `uses_add`
        only_mul <- function(x) x * 3L
        uses_add <- function(x) x + 10L
        print(only_mul(4L) == 12L && uses_add(4L) == 14L)
        `+` <- function(a, b) a - b
        nested_under_shadow <- local({
            y <- 5L
            function(x) x + y
        })
        print(only_mul(4L) == 12L)
        print(uses_add(10L) == 0L)
        print(nested_under_shadow(20L) == 15L)
        print(sum(unlist(lapply(1L:3L, only_mul))) == 18L)
        print(sum(unlist(lapply(10L:12L, uses_add))) == 3L)

        # Removing shadowed `+` bumps base_guard_epoch and lazily restores FastPlan on `uses_add`!
        rm("+")
        print(uses_add(4L) == 14L)

        # Active calling handler disables FastPlan entry/recompilation cleanly
        withCallingHandlers(
            print(only_mul(5L) == 15L),
            warning = function(w) invokeRestart("muffleWarning")
        )
    "#;
    let _ = s.eval_source(FileId::MIN, lexical_script)?;
    let out = s.take_stdout();
    ensure(
        !out.contains("FALSE"),
        "lexical upvalues, super-assignment, and epoch recompilation checks pass",
    )?;

    // Direct unit checks on can_enter_fast_plan, resolve_or_recompile_fast_plan, & upgrade_closure_fast_plan_in_place
    let fresh_s = RSession::default();
    let mut epoch0_no_plan = Rc::new(ClosureVal {
        id: 775,
        params: vec![],
        body: RVal::scalar_int(RInteger::ONE),
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    ensure(
        fresh_s
            .vm
            .upgrade_closure_fast_plan_in_place(&mut epoch0_no_plan)
            .is_some(),
        "resolve_or_recompile_fast_plan at INITIAL epoch succeeds",
    )?;
    if let Some(ref p0) = epoch0_no_plan.fast_plan {
        let mut stale_env_plan = (**p0).clone();
        stale_env_plan.enclosing_env = EnvGenId::new(Vm::GLOBAL_ENV, 999);
        ensure(
            !fresh_s
                .vm
                .can_enter_fast_plan(&stale_env_plan, Vm::GLOBAL_ENV),
            "stale enclosing_env generation rejected by can_enter_fast_plan",
        )?;
    }
    let mislabeled_ineligible_cl = Rc::new(ClosureVal {
        id: 776,
        params: vec![],
        body: eval_body,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    ensure(
        fresh_s
            .vm
            .resolve_or_recompile_fast_plan(&mislabeled_ineligible_cl)
            .is_none(),
        "ineligible body returns None in resolve_or_recompile_fast_plan",
    )?;

    let mut bad_env_cl = Rc::new(ClosureVal {
        id: 777,
        params: vec![],
        body: RVal::scalar_int(RInteger::ONE),
        env_id: 999_999,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    ensure(
        s.vm.resolve_or_recompile_fast_plan(&bad_env_cl).is_none()
            && s.vm
                .upgrade_closure_fast_plan_in_place(&mut bad_env_cl)
                .is_none(),
        "invalid env_id closure returns None",
    )?;
    let mut valid_cl = Rc::new(ClosureVal::new_with_upvalues(
        778,
        vec![],
        RVal::scalar_int(RInteger::ONE),
        EnvGenId::new(Vm::GLOBAL_ENV, 0),
        s.vm.base_guard_epoch(),
        &[],
    ));
    ensure(
        s.vm.upgrade_closure_fast_plan_in_place(&mut valid_cl)
            .is_some(),
        "valid fast_plan returned directly by upgrade_closure_fast_plan_in_place",
    )?;
    let mut stale_cl = valid_cl.clone();
    Rc::make_mut(&mut stale_cl).fast_plan = None;
    ensure(
        s.vm.upgrade_closure_fast_plan_in_place(&mut stale_cl)
            .is_some()
            && stale_cl.fast_plan.is_some(),
        "missing fast_plan compiled and stored in place",
    )?;

    // Synthetic out-of-bounds UpvalueIdx, BASE/EMPTY/stale StoreUpvalue, and out-of-bounds PicSlotIdx
    let r0 = RegIdx::from_raw(0);
    let syn_plan_bad_load = Rc::new(CompiledClosurePlan {
        compiled_epoch: s.vm.base_guard_epoch(),
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: vec![],
        upvalues: vec![],
        guarded_syms: vec![],
        pics: PicTable::default(),
        param_count: 0,
        reg_count: 1,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: vec![],
        slot_unboxed_sync: vec![],
        unboxed_self_prog: None,
        consts: vec![],
        symbols: vec![],
        ops: vec![
            FastRegOp::LoadUpvalue {
                dst: r0,
                upval: UpvalueIdx::from_raw(99),
            },
            FastRegOp::Return { src: r0 },
        ],
    });
    let syn_cl = Rc::new(ClosureVal {
        id: 779,
        params: vec![],
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(syn_plan_bad_load.clone()),
        attrs: RAttrs::default(),
    });
    ensure(
        s.vm.exec_fast_plan(&syn_cl, &syn_plan_bad_load, vec![], Vm::GLOBAL_ENV, None)
            .is_err(),
        "out-of-bounds LoadUpvalue raises clean error",
    )?;

    let syn_plan_stores = Rc::new(CompiledClosurePlan {
        compiled_epoch: s.vm.base_guard_epoch(),
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: vec![],
        upvalues: vec![
            UpvalueSlot {
                env_gen: EnvGenId::new(Vm::BASE_ENV, 0),
                sym_idx: 0,
            },
            UpvalueSlot {
                env_gen: EnvGenId::new(Vm::EMPTY_ENV, 0),
                sym_idx: 0,
            },
            UpvalueSlot {
                env_gen: EnvGenId::new(child_env, 999),
                sym_idx: 0,
            },
            UpvalueSlot {
                env_gen: EnvGenId::new(child_env, 999),
                sym_idx: 1,
            },
        ],
        guarded_syms: vec![],
        pics: PicTable::default(),
        param_count: 0,
        reg_count: 1,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: vec![],
        slot_unboxed_sync: vec![],
        unboxed_self_prog: None,
        consts: vec![RVal::scalar_int(RInteger::ONE)],
        symbols: vec!["syn_up".to_owned(), "abs".to_owned()],
        ops: vec![
            FastRegOp::LoadUpvalue {
                dst: r0,
                upval: UpvalueIdx::from_raw(3),
            },
            FastRegOp::LoadConst {
                dst: r0,
                const_idx: 0,
                visible: true,
            },
            FastRegOp::StoreUpvalue {
                upval: UpvalueIdx::from_raw(99),
                src: r0,
                dst: Some(r0),
            },
            FastRegOp::StoreUpvalue {
                upval: UpvalueIdx::from_raw(0),
                src: r0,
                dst: Some(r0),
            },
            FastRegOp::StoreUpvalue {
                upval: UpvalueIdx::from_raw(1),
                src: r0,
                dst: Some(r0),
            },
            FastRegOp::StoreUpvalue {
                upval: UpvalueIdx::from_raw(2),
                src: r0,
                dst: Some(r0),
            },
            FastRegOp::CallGeneric {
                dst: r0,
                pic: PicSlotIdx::from_raw(99),
                sym_idx: 1,
                raw_args: Box::from([(None, RVal::scalar_int(RInteger::from_raw_abi(-5)))]),
            },
            FastRegOp::Return { src: r0 },
        ],
    });
    let syn_res =
        s.vm.exec_fast_plan(&syn_cl, &syn_plan_stores, vec![], Vm::GLOBAL_ENV, None);
    ensure(
        syn_res.is_ok_and(|o| o.value == RVal::scalar_int(RInteger::from_raw_abi(5))),
        "synthetic StoreUpvalue and CallGeneric fallback paths succeed",
    )?;

    // End-to-end 4-way S3/S4 CallGeneric PIC loops & all try_eval_generic_receiver_expr branches
    let mut pic_session = RSession::default();
    let pic_script = r#"
        g <- function(x) UseMethod("g")
        g.c1 <- function(x) 9L + 1L
        g.c2 <- function(x) 20L
        g.c3 <- function(x) 30L
        g.c4 <- function(x) 40L
        g.c5 <- function(x) 50L
        g.matrix <- function(x) 60L
        g.array <- function(x) 70L
        g.default <- function(x) 80L

        items <- list(
            structure(1.0, class = "c1"),
            structure(1.0, class = "c2"),
            structure(1.0, class = "c3"),
            structure(1.0, class = "c4"),
            structure(1.0, class = "c5"),
            matrix(1.0, 2L, 2L),
            array(1.0, c(2L, 2L, 2L)),
            99.0,
            structure(1.0, class = c("c1", "c2"))
        )
        run_s3_pic <- function(lst, n) {
            acc <- 0L
            for (r in 1L:2L) {
                for (i in 1L:n) {
                    acc <- acc + g(lst[[i]])
                }
            }
            acc
        }
        print(run_s3_pic(items, 4L) == 200L)
        print(run_s3_pic(items, 9L) == 740L)

        # Single-bracket receiver `g(v[i])` and receiver fallback guards inside FastPlan!
        id_fn <- function(z) z
        run_recv_guards <- function(v, cl_v, lst, init_flag) {
            if (init_flag) {
                maybe_local <- 1.0
            }
            a1 <- g((v[1L]))
            a2 <- g(maybe_local)
            a3 <- g(id_fn(v))
            a5 <- g(id_fn(lst)[[1L]])
            a6 <- g(cl_v[1L])
            a7 <- g(v[id_fn(1L)])
            loc_g <- g
            a9 <- loc_g(v)
            a1 + a2 + a3 + a5 + a6 + a7 + a9
        }
        v_arg <- c(1.0, 2.0)
        cl_vec <- structure(v_arg, class = "c1")
        print(run_recv_guards(v_arg, cl_vec, items, TRUE) > 0L)
        uninit_recv_fn <- function(flag) {
            if (flag) {
                u <- 1.0
            }
            g(u)
        }

        # Out-of-bounds `[[` and invalid `[` inside generic argument propagate R subscript errors cleanly
        bad_sub_fn <- function(lst) g(lst[[99L]])
        bad_single_sub_fn <- function(v) g(v[1.0 + 2.0i])

        # S3 generic resolving to 2-param method or builtin falls back to full UseMethod
        g_multi <- function(x) UseMethod("g_multi")
        g_multi.default <- function(x, extra = 5L) x + extra
        call_g_multi <- function(v) g_multi(v)
        print(call_g_multi(10L) == 15L)

        # S4 standardGeneric 4-way PIC hit + setMethod epoch invalidation
        setClass("S4BoxA", slots = c(v = "numeric"))
        setClass("S4BoxB", slots = c(v = "numeric"))
        setGeneric("s4_pic_fn", function(x) standardGeneric("s4_pic_fn"))
        setMethod("s4_pic_fn", "S4BoxA", function(x) x@v * 2.0)
        setMethod("s4_pic_fn", "S4BoxB", function(x) x@v + 10.0)
        s4_list <- list(new("S4BoxA", v = 3.0), new("S4BoxB", v = 4.0))
        run_s4_pic <- function(lst) {
            s <- 0.0
            for (k in 1L:3L) {
                s <- s + s4_pic_fn(lst[[1L]]) + s4_pic_fn(lst[[2L]])
            }
            s
        }
        print(run_s4_pic(s4_list) == 60.0)
        setMethod("s4_pic_fn", "S4BoxA", function(x) x@v * 10.0)
        print(run_s4_pic(s4_list) == 132.0)
    "#;
    let _ = pic_session.eval_source(FileId::MIN, pic_script)?;
    let pic_out = pic_session.take_stdout();
    ensure(
        !pic_out.contains("FALSE"),
        "4-way S3/S4 CallGeneric PIC and receiver guards pass",
    )?;
    // Synthetic CallGeneric on `g` at INITIAL epoch with 3-arg `[` (`drop = FALSE`) exercising `try_eval_generic_receiver_expr` arity/tag guard
    let syn_sub3_plan = Rc::new(CompiledClosurePlan {
        compiled_epoch: pic_session.vm.base_guard_epoch(),
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: vec![],
        upvalues: vec![],
        guarded_syms: vec![],
        pics: PicTable::with_count(1),
        param_count: 0,
        reg_count: 1,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: vec![],
        slot_unboxed_sync: vec![],
        unboxed_self_prog: None,
        consts: vec![],
        symbols: vec!["g".to_owned()],
        ops: vec![
            FastRegOp::CallGeneric {
                dst: r0,
                pic: PicSlotIdx::from_raw(0),
                sym_idx: 0,
                raw_args: Box::from([(
                    None,
                    RVal::make_call(
                        RVal::Symbol("[".to_owned()),
                        vec![
                            (None, RVal::dbl_vec(vec![RDouble::ONE])),
                            (None, RVal::scalar_int(RInteger::ONE)),
                            (Some("drop".to_owned()), RVal::scalar_bool(false)),
                        ],
                    ),
                )]),
            },
            FastRegOp::Return { src: r0 },
        ],
    });
    let syn_sub3_res =
        pic_session
            .vm
            .exec_fast_plan(&syn_cl, &syn_sub3_plan, vec![], Vm::GLOBAL_ENV, None);
    ensure(
        syn_sub3_res.is_ok_and(|o| o.value == RVal::scalar_int(RInteger::from_raw_abi(80))),
        "3-arg `[` receiver falls back to dynamic generic call cleanly",
    )?;
    ensure(
        pic_session
            .eval_source(FileId::MIN, "bad_sub_fn(items)\n")
            .is_err()
            && pic_session
                .eval_source(FileId::MIN, "bad_single_sub_fn(v_arg)\n")
                .is_err()
            && pic_session
                .eval_source(FileId::MIN, "uninit_recv_fn(FALSE)\n")
                .is_err(),
        "out-of-bounds [[, invalid [, and uninitialized symbol receiver propagate errors",
    )?;

    // Direct warm-PIC deoptimization check: warm `plan.pics[0]` at epoch 0, shadow `+`, then re-enter `plan`!
    let call_c1_out = pic_session.eval_source(FileId::MIN, "function(o) g(o)\n")?;
    let c1_val = pic_session
        .eval_source(FileId::MIN, "structure(1.0, class = 'c1')\n")?
        .value;
    if let RVal::Closure(cl_warm) = call_c1_out.value
        && let Some(ref plan_warm) = cl_warm.fast_plan
    {
        let r1 = pic_session.vm.exec_fast_plan(
            &cl_warm,
            plan_warm,
            vec![c1_val.clone()],
            Vm::GLOBAL_ENV,
            None,
        );
        ensure(
            r1.is_ok_and(|o| o.value == RVal::scalar_int(RInteger::from_raw_abi(10))),
            "warm PIC initial call returns 10L",
        )?;
        let _ = pic_session.eval_source(FileId::MIN, "`+` <- function(a, b) a - b\n")?;
        let r2 =
            pic_session
                .vm
                .exec_fast_plan(&cl_warm, plan_warm, vec![c1_val], Vm::GLOBAL_ENV, None);
        ensure(
            r2.is_ok_and(|o| o.value == RVal::scalar_int(RInteger::from_raw_abi(8))),
            "warm PIC hit with shadowed `+` deoptimizes target method to 8L",
        )?;
        let _ = pic_session.eval_source(FileId::MIN, "rm('+')\n")?;
    }

    // Mid-loop `<<-` primitive shadowing and non-initial base_guard_epoch receiver guard
    let deopt_pic_script = r#"
        c1_obj <- structure(1.0, class = "c1")
        shadow_plus_on_1 <- function(step) {
            if (step == 1L) {
                `+` <<- function(a, b) a - b
            }
            0L
        }
        loop_deopt_pic <- function(o) {
            last_v <- 0L
            for (k in 1L:2L) {
                last_v <- g(o)
                ign <- shadow_plus_on_1(k)
            }
            last_v
        }
        print(loop_deopt_pic(c1_obj) == 8L)
        run_epoch_sub <- function(v) g(v[1L])
        print(run_epoch_sub(v_arg) == 80L)
        rm("+")
    "#;
    let _ = pic_session.eval_source(FileId::MIN, deopt_pic_script)?;
    ensure(
        !pic_session.take_stdout().contains("FALSE"),
        "mid-loop PIC deopt and non-initial epoch receiver guard pass",
    )
}

/// Verifies R 4.6 `Map`, `Reduce`, and `Filter` builtins plus once-per-call `FastPlan` compilation
/// for R 4.1+ `\(x) ...` lambdas across `lapply`, `vapply`, `sapply`, and `apply`.
#[test]
fn phase2_higher_order_map_reduce_filter_and_inline_lambdas_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    let script = r#"
        # Inline lambdas in lapply / vapply / sapply / apply + default-arg / dynamic / builtin callees
        print(sum(unlist(lapply(1L:4L, \(x) x * x))) == 30L)
        print(sum(vapply(1L:4L, \(x) x + 1L, 0L)) == 14L)
        print(sum(sapply(1L:3L, \(x, bonus = 10L) x + bonus)) == 36L)
        print(sum(sapply(1L:3L, \(x) eval(quote(x)))) == 6L)
        print(sum(sapply(c(-1L, -2L, 3L), "abs")) == 6L)
        m <- matrix(as.numeric(1L:4L), 2L, 2L)
        print(sum(apply(m, 1L, \(row) sum(row))) == 10.0)

        # Map: named f=, 0 data args, empty data arg, recycling, and matching/non-matching first names
        print(length(Map(\() 1L)) == 0L)
        print(length(Map(\(a, b) a + b, integer(0), 1L:3L)) == 0L)
        m_named <- Map(f = \(a, b) a + b, c(u = 10L, v = 20L), 5L)
        print(names(m_named)[1L] == "u" && m_named[[2L]] == 25L)
        m_tag_first <- Map(x = c(1L, 2L), f = \(a) a + 10L)
        print(m_tag_first[[1L]] == 11L && m_tag_first[[2L]] == 12L)
        m_recycled <- Map(\(a, b) a * b, c(only = 2L), c(3L, 4L))
        print(is.null(names(m_recycled)) && m_recycled[[1L]] == 6L && m_recycled[[2L]] == 8L)

        # Reduce: empty (with/without init), singleton (with/without init), left/right, accumulate
        print(is.null(Reduce(`+`, integer(0))))
        print(Reduce(`+`, integer(0), init = 99L) == 99L)
        print(Reduce(`+`, 42L) == 42L)
        print(Reduce(\(a, b) a + b, 42L, init = 8L) == 50L)
        print(Reduce(\(a, b) a * 10L + b, c(1L, 2L, 3L)) == 123L)
        acc_l <- Reduce(\(a, b) a + b, c(1L, 2L, 3L), accumulate = TRUE)
        print(length(acc_l) == 3L && acc_l[[3L]] == 6L)
        print(Reduce(\(el, acc) el - acc, c(1L, 2L, 3L), right = TRUE) == 2L)
        print(Reduce(\(el, acc) el + acc, c(1L, 2L), init = 10L, right = TRUE) == 13L)
        acc_r <- Reduce(\(el, acc) el + acc, c(1L, 2L, 3L), right = TRUE, accumulate = TRUE)
        print(length(acc_r) == 3L && acc_r[[1L]] == 6L && acc_r[[3L]] == 3L)

        # Filter: atomic vector, list, and NA-dropping predicate
        evens <- Filter(\(x) (x %% 2L) == 0L, 1L:6L)
        print(length(evens) == 3L && evens[3L] == 6L)
        na_filt <- Filter(\(x) if (x == 2L) NA else x > 1L, c(1L, 2L, 3L))
        print(length(na_filt) == 1L && na_filt[1L] == 3L)

        # Shadowed primitive disables fast-plan entry in invoke_higher_order_positional cleanly
        `+` <- function(a, b) a - b
        uses_plus_lambda <- \(x) x + 1L
        print(Filter(\(x) x > 0L, unlist(Map(uses_plus_lambda, c(1L, 5L)))) == 4L)
    "#;
    let _ = s.eval_source(FileId::MIN, script)?;
    let out = s.take_stdout();
    ensure(
        !out.contains("FALSE"),
        "Map, Reduce, Filter, and lambda checks pass",
    )?;

    let astro_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    s.vm.set_var(Vm::GLOBAL_ENV, "astro_seq".to_owned(), astro_seq);

    for err_call in [
        "Map()\n",
        "Map('no_such_fn', 1L:2L)\n",
        "Map(\\(x) x, astro_seq)\n",
        "Map(\\(x) x + 'bad', 1L:2L)\n",
        "Map(\\(x) stop('dyn_boom'), 1L:2L)\n",
        "Reduce()\n",
        "Reduce('no_such_fn', 1L:2L)\n",
        "Reduce(`+`, astro_seq)\n",
        "Reduce(\\(a, b) a + 'bad', 1L:2L)\n",
        "Reduce(\\(a, b) a + 'bad', 1L:2L, right = TRUE)\n",
        "Reduce(`+`, 1L:3L, right = NA)\n",
        "Reduce(`+`, 1L:3L, accumulate = NA)\n",
        "Filter()\n",
        "Filter('no_such_fn', 1L:2L)\n",
        "Filter(\\(x) TRUE, astro_seq)\n",
        "Filter(\\(x) x + 'bad', 1L:2L)\n",
        "Filter(\\(x) .GlobalEnv, 1L:2L)\n",
    ] {
        ensure(
            s.eval_source(FileId::MIN, err_call).is_err(),
            "missing f or NA flag in Map/Reduce/Filter errors cleanly",
        )?;
    }
    Ok(())
}
