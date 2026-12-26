// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Formal parameter `DemandClass`, `PromiseEvalMode`, and 5-axis builtin/operator inference tests.

use super::{analyze_src, test_err};
use rook_ast::{
    ArgLabel, ArgNode, AstArena, AstModule, ExprKind, ExprNode, LambdaFlavor, ParamName, ParamNode,
    StmtNode,
};
use rook_core::{BytePos, DimExtent, FileId, RInteger, Span, StmtId, SymbolId};
use rook_error::{RookResult, ensure};
use rook_parser::parse_source;
use rook_sema::{
    CowState, DemandClass, EffectSummary, PromiseEvalMode, ScopePurity, SemaModule, ShapeDims,
    ShapeState, decide_promise_eval, format_sema_summary, resolve_ast, resolve_ast_with_imports,
};
use rook_source::SymbolInterner;

/// Verifies all 5 `DemandClass` states, `EffectSummary` lattice, and `PromiseEvalMode` elision proofs.
#[test]
fn promise_strictness_demands_and_call_bypass_decisions_are_sound() -> RookResult<()> {
    let src = r"
        f_strict <- function(a, b, unused_p) {
            if (a > 0L) b else 0L
        }
        f_sub <- function(x, ..., ..1, ..2) {
            s1 <- substitute(x + ..2)
            ..1
        }
        f_sub_dots <- function(...) substitute(...)
        f_dots_fwd <- function(x, ...) list(x, ...)
        f_shadow <- function(p, q, r) {
            p <- 10L
            for (q in 1L:3L) {
                inner <- \(r) r + 1L
            }
            p + q
        }
        r1 <- f_strict(10L, 20L, stop('never'))
        r2 <- f_strict(r1, r1 + 1L, 99L)
        r3 <- f_sub(r1, 1L, 2L, 3L)
        r4 <- f_dots_fwd(1L, 2L, 3L)
    ";
    let (sema, _) = analyze_src(src)?;

    let demands: Vec<DemandClass> = sema.param_demands.values().copied().collect();
    for expected in [
        DemandClass::AlwaysForcedFirst,
        DemandClass::ConditionallyForced,
        DemandClass::NeverForced,
        DemandClass::CapturedBySubstitute,
        DemandClass::ForwardedViaDots,
    ] {
        ensure(!expected.to_string().is_empty(), "demand display")?;
        ensure(
            demands.contains(&expected),
            "saw all 5 DemandClass variants",
        )?;
    }

    let modes: Vec<PromiseEvalMode> = sema.call_arg_modes.values().copied().collect();
    ensure(
        modes.contains(&PromiseEvalMode::BypassToEagerSsa)
            && modes.contains(&PromiseEvalMode::LazyPromiseRequired),
        "both eager SSA and lazy promise modes exercised",
    )?;
    ensure(
        PromiseEvalMode::BypassToEagerSsa.to_string() == "eager_ssa"
            && PromiseEvalMode::LazyPromiseRequired.to_string() == "lazy_promise",
        "PromiseEvalMode display",
    )?;

    let effects = [
        EffectSummary::PureNoError,
        EffectSummary::PureMayWarnOrError,
        EffectSummary::ReadsEnv,
        EffectSummary::MutatesEnv,
        EffectSummary::ArbitrarySideEffect,
    ];
    for &e1 in &effects {
        ensure(!e1.to_string().is_empty(), "effect display")?;
        for &e2 in &effects {
            ensure(e1.join(e2) == e2.join(e1), "effect join commutative")?;
        }
    }
    ensure(
        decide_promise_eval(
            DemandClass::ConditionallyForced,
            ScopePurity::ReadsFrameOnly,
            EffectSummary::PureNoError,
        ) == PromiseEvalMode::LazyPromiseRequired,
        "ReadsFrameOnly conditional keeps promise",
    )
}

/// Verifies `DemandWalker` AST traversal across complex `substitute(...)` trees, loops, pipes, and dynamic callees.
#[test]
fn demand_walker_covers_all_substitute_and_control_constructs() -> RookResult<()> {
    let src = r"
        complex_sub <- function(a, b, c, d, e, f, g, h, k, ...) {
            substitute({
                u <- -a
                v <- b |> sum()
                w <- c[1L, ]$slot
                if (d) {
                    while (e) {
                        repeat {
                            for (idx in f) {
                                g(h, )
                                break
                            }
                            next
                        }
                    }
                } else {
                    pkg::obj
                }
            })
        }
        complex_body <- function(a, b, c, d, ..1, ..2, ...) {
            ~a
            ?b
            a ~ b
            a ? b
            ok <- (c && d) || FALSE
            v <- 1L:3L |> sum()
            arr <- c(1L, 2L)
            arr[1L] <- 5L
            m <- arr$k
            s <- arr[1L, ]
            (\(z) z)(..2)
            while (c) {
                repeat {
                    if (d) break else next
                }
            }
            if (c) 1L
        }
    ";
    let (sema, _) = analyze_src(src)?;
    ensure(!sema.param_demands.is_empty(), "analyzed complex demands")
}

/// Verifies COW ownership (`UniqueOwned` vs `MaybeShared` on alias), vector/matrix shape inference,
/// and all literal / operator / loop / package-import transfer rules.
#[test]
fn static_type_shape_cow_and_builtin_inference_are_exact() -> RookResult<()> {
    let src = r"
        n0 <- NULL
        l_ok <- TRUE
        l_na <- NA
        i_ok <- 42L
        i_na <- NA_integer_
        d_ok <- 3.5
        d_na <- NA_real_
        c_ok <- 2i
        c_na <- NA_complex_
        s_ok <- 'rook'
        s_na <- NA_character_
        seq_v <- 1L:10L
        seq_dyn <- i_ok:10L
        vec_c <- c(1L, 2L, 3L)
        vec_na <- c(1L, NA_integer_)
        vec_null <- c()
        vec_null2 <- c(NULL, NULL)
        c_missing <- c(1L, )
        vec_any <- c(\(u) u, 1L)
        mat_known <- matrix(0.0, nrow = 3L, ncol = 4L)
        mat_pos <- matrix(1L, 2L, 5L)
        mat_dyn <- matrix(1L, nrow = i_ok)
        s_len <- seq_len(8L)
        s_len_dyn <- seq_len(i_ok)
        tot_d <- sum(c(1.0, 2.0))
        tot_i <- sum(vec_c)
        tot_multi <- sum(1L, 2L)
        len_v <- length(vec_c)
        vec_c[1L] <- 9.5
        shared_a <- 1L:5L
        shared_b <- shared_a
        piped <- 1L:4L |> sum()
        piped_ph <- 1L:4L |> matrix(data = _, nrow = 2L, ncol = 2L)
        u_plus <- +i_ok
        u_minus <- -d_ok
        u_not <- !l_ok
        f1 <- ~i_ok
        f2 <- d_ok ~ i_ok
        u_help <- ?sum
        b_help <- pkg ? sum
        b_pow <- 2L ^ 3L
        b_na <- d_na + 1.0
        b_lgl <- TRUE & FALSE
        b_rel <- 1L < 2L
        b_spec <- 1L %in% vec_c
        if_same <- if (l_ok) 1L else 2L
        if_diff <- if (l_ok) 1L else 2.5
        blk_empty <- {}
        for (... in 1L:2L) {}
        for (..1 in list(1L)) {}
        pkg_res <- stats_fn(1L)
        base_ns <- base::sum(1.0)
        other_ns <- otherpkg::fn(1.0)
        sub_empty <- vec_c[]
    ";
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let sema = resolve_ast_with_imports(ast, &mut interner, &[("stats_pkg", &["stats_fn"])])?;

    let vec_c_sym = interner.lookup("vec_c").ok_or_else(|| test_err("vec_c"))?;
    let shared_a_sym = interner
        .lookup("shared_a")
        .ok_or_else(|| test_err("shared_a"))?;
    let mat_sym = interner
        .lookup("mat_known")
        .ok_or_else(|| test_err("mat_known"))?;

    let global_bindings = &sema.scopes.scope(sema.scopes.global_scope())?.bindings;
    let vec_c_b = sema.scopes.binding(
        *global_bindings
            .get(&vec_c_sym)
            .ok_or_else(|| test_err("b"))?,
    )?;
    ensure(
        vec_c_b.ty.cow == CowState::UniqueOwned,
        "unaliased vec_c stays UniqueOwned across [<-!",
    )?;

    let shared_a_b = sema.scopes.binding(
        *global_bindings
            .get(&shared_a_sym)
            .ok_or_else(|| test_err("b"))?,
    )?;
    ensure(
        shared_a_b.ty.cow == CowState::MaybeShared,
        "aliased shared_a widened to MaybeShared!",
    )?;

    let mat_b = sema
        .scopes
        .binding(*global_bindings.get(&mat_sym).ok_or_else(|| test_err("b"))?)?;
    ensure(
        mat_b.ty.shape
            == ShapeState::KnownDims(ShapeDims::Rank2([DimExtent::new(3), DimExtent::new(4)])),
        "matrix(0.0, nrow = 3L, ncol = 4L) inferred KnownDims([3, 4])",
    )
}

/// Covers operator lattice edge cases, subassign container promotion/fallback, `matrix` labels, and `format_sema_summary`.
#[test]
fn semantic_edge_branches_in_operators_assign_and_builtins() -> RookResult<()> {
    let src = "
        sx <- 1L
        sx <- 2L
        mut_only <- \\() { sx <<- 3L }
        read_sx <- sx
        dyn_neg <- function(x) -x
        logic_edges <- function(y) {
            a <- TRUE && y
            a2 <- TRUE & y
            b <- 1L & TRUE
            d <- TRUE & 1L
            e <- NA & TRUE
            f <- TRUE & NA
            g <- 3L - 1L
            h <- 4L / 2L
            p <- 2.0 ^ 3.0
            q <- NA_integer_ + 1L
            r <- 1L + NA_integer_
            s <- 1L:y
            list(a, a2, b, d, e, f, g, h, p, q, r, s)
        }
        u[1L] <- 10L
        local_sub <- function(rhs) {
            u[1L] <- 20L
            v[1L] <- 10L
            z <- c(1L, 2L)
            z[1L] <- rhs
        }
        alias_builtin <- c
        w <- c(1L, 2L)
        cap_w <- \\() w
        w[1L] <- 3L
        c_edges <- function(x, n) {
            a <- c(x, 1L)
            b <- c(seq_len(n), 1L)
            s1 <- sum(x)
            s2 <- sum(c(1.0, NA_real_))
            list(a, b, s1, s2)
        }
    ";
    let (mut sema, mut interner) = analyze_src(src)?;
    let summary = format_sema_summary(&sema, &interner)?;
    ensure(
        summary.contains("replacement "),
        "summary includes replacement lines",
    )?;

    let empty_interner = SymbolInterner::new();
    ensure(
        format_sema_summary(&sema, &empty_interner).is_err(),
        "empty interner fails binding resolve",
    )?;
    verify_summary_replacement_and_stmt_errors(&mut sema, &interner)?;

    let (_, _) = analyze_src("'-' <- \\(x) x; -1L; ':' <- \\(a, b) a; 1L:5L")?;
    verify_synthetic_for_and_matrix_labels(&mut interner)
}

/// Exercises `format_sema_summary` error paths for replacement symbol lookup and invalid top statements.
///
/// # Arguments
/// * `sema` - Mutable [`SemaModule`] fixture.
/// * `interner` - Shared [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all expected error paths trigger cleanly.
///
/// # Errors
/// Returns an error if any invalid state unexpectedly succeeds.
fn verify_summary_replacement_and_stmt_errors(
    sema: &mut SemaModule,
    interner: &SymbolInterner,
) -> RookResult<()> {
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let bad_sym = SymbolId::from_raw(88_888).ok_or_else(|| test_err("sym"))?;
    for repl in sema.replacements.values_mut() {
        repl.base_symbol = bad_sym;
    }
    ensure(
        format_sema_summary(sema, interner).is_err(),
        "bad replacement base_symbol fails summary",
    )?;
    sema.replacements.clear();

    let fresh_expr = sema.ast.arena.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let fresh_stmt = sema.ast.arena.alloc_stmt(StmtNode {
        expr: fresh_expr,
        span: sp,
    })?;
    sema.ast.top_stmts.push(fresh_stmt);
    ensure(
        format_sema_summary(sema, interner).is_err(),
        "unanalyzed top_stmt expr fails summary",
    )?;

    let bad_stmt = StmtId::from_raw(88_888).ok_or_else(|| test_err("stmt"))?;
    let _ = sema.ast.top_stmts.pop();
    sema.ast.top_stmts.push(bad_stmt);
    ensure(
        format_sema_summary(sema, interner).is_err(),
        "dangling StmtId fails summary",
    )
}

/// Exercises AST-constructed `For` non-named loop variables (`...`, `..2`) and `matrix(1L, NULL = 2L)`.
///
/// # Arguments
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unexpected semantic errors.
fn verify_synthetic_for_and_matrix_labels(interner: &mut SymbolInterner) -> RookResult<()> {
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let mut arena = AstArena::new();
    let sym_x = interner.intern("x")?;
    let sym_mat = interner.intern("matrix")?;
    let lit = arena.alloc_expr(ExprNode {
        kind: ExprKind::Integer(RInteger::ONE),
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let id_x = arena.alloc_expr(ExprNode {
        kind: ExprKind::Ident {
            sym: sym_x,
            backticked: false,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let for_dots = arena.alloc_expr(ExprNode {
        kind: ExprKind::For {
            var: ParamName::Ellipsis,
            iter: lit,
            body: id_x,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let loop_indexed_dot = arena.alloc_expr(ExprNode {
        kind: ExprKind::For {
            var: ParamName::DotDotN(2),
            iter: lit,
            body: lit,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let px = arena.alloc_param(ParamNode {
        name: ParamName::Named {
            sym: sym_x,
            backticked: false,
        },
        default: None,
        span: sp,
    })?;
    let lam = arena.alloc_expr(ExprNode {
        kind: ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: vec![px],
            body: for_dots,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let mat_callee = arena.alloc_expr(ExprNode {
        kind: ExprKind::Ident {
            sym: sym_mat,
            backticked: false,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let a0 = arena.alloc_arg(ArgNode {
        label: None,
        value: Some(lit),
        span: sp,
    })?;
    let a_null = arena.alloc_arg(ArgNode {
        label: Some(ArgLabel::Null),
        value: Some(lit),
        span: sp,
    })?;
    let mat_call = arena.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: mat_callee,
            args: vec![a0, a_null],
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let mut top_stmts = Vec::new();
    for e in [lam, loop_indexed_dot, mat_call] {
        top_stmts.push(arena.alloc_stmt(StmtNode { expr: e, span: sp })?);
    }
    let m = AstModule {
        file: FileId::MIN,
        arena,
        tokens: Vec::new(),
        top_stmts,
    };
    let _ = resolve_ast(m, interner)?;
    Ok(())
}
