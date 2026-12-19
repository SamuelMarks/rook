// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit, algebraic lattice law, and semantic conformance tests for `rook-sema`.

use rook_ast::{
    ArgLabel, ArgNode, AssignOp, AstArena, AstModule, BinaryOp, ExprKind, ExprNode, LambdaFlavor,
    MemberField, MemberKind, ParamName, ParamNode, StmtNode, SubsetKind, UnaryOp,
};
use rook_core::{
    ArgId, BindingId, BytePos, DimExtent, ExprId, FileId, MAX_ARRAY_RANK, ParamId, RInteger, Rank,
    ScopeId, Span, StmtId, SymbolId, Unresolved,
};
use rook_error::{RookError, RookResult, ensure};
use rook_parser::parse_source;
use rook_sema::{
    BaseBuiltinClass, BindingCategory, BindingOrigin, CowState, DemandClass, EffectSummary,
    FrameEscapeClass, GuardedPrimitive, NaState, ObjectState, PrimitiveGuardStatus,
    PromiseEvalMode, RDataType, RTypeLattice, RecursionSummary, ReplacementAccessor,
    ReplacementRequest, ReplacementTempGen, ReplacementTempId, ScopeGraph, ScopeKind, ScopePurity,
    SemaModule, ShapeDims, ShapeState, SymbolLookup, SymbolResolution, analyze_module,
    canonicalize_replacement, decide_promise_eval, extract_replacement_base_symbol,
    format_sema_summary, resolve_ast, resolve_ast_with_imports,
};
use rook_source::SymbolInterner;

/// Parses and semantically resolves `src` into `(SemaModule, SymbolInterner)`.
///
/// # Arguments
/// * `src` - UTF-8 R source text.
///
/// # Returns
/// Tuple of analyzed [`SemaModule`] and populated [`SymbolInterner`].
///
/// # Errors
/// Propagates lexer, parser, or semantic errors.
fn analyze_src(src: &str) -> RookResult<(SemaModule, SymbolInterner)> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let resolved = analyze_module(Unresolved::new(ast), &mut interner)?;
    Ok((resolved.into_inner(), interner))
}

/// Constructs a [`RookError::ToolQualityGate`] failure for unexpected `None` lookups in tests.
///
/// # Arguments
/// * `msg` - Diagnostic failure message.
///
/// # Returns
/// [`RookError::ToolQualityGate`] tagged with `"sema_tests"`.
fn test_err(msg: &'static str) -> RookError {
    RookError::ToolQualityGate {
        tool: "sema_tests",
        message: msg.to_owned(),
    }
}

/// Verifies `ShapeDims` bounds/products and `RDataType` semilattice laws, coercions, and `Display`.
#[test]
fn shape_dims_and_rdata_type_laws_hold() -> RookResult<()> {
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;

    ensure(
        ShapeDims::try_from_slice(&[], sp).is_err(),
        "empty dims err",
    )?;
    let too_many = vec![DimExtent::ONE; usize::from(MAX_ARRAY_RANK).saturating_add(1)];
    ensure(
        ShapeDims::try_from_slice(&too_many, sp).is_err(),
        "65-D dims err",
    )?;

    let d1 = ShapeDims::try_from_slice(&[DimExtent::new(3)], sp)?;
    let d2 = ShapeDims::try_from_slice(&[DimExtent::new(2), DimExtent::new(4)], sp)?;
    let d3 =
        ShapeDims::try_from_slice(&[DimExtent::ONE, DimExtent::new(2), DimExtent::new(3)], sp)?;
    let d4 = ShapeDims::try_from_slice(&[DimExtent::ONE; 4], sp)?;
    let d5 = ShapeDims::try_from_slice(&[DimExtent::new(2); 5], sp)?;
    ensure(d1.rank() == Rank::VECTOR, "1d rank")?;
    ensure(d2.total_len() == Some(DimExtent::new(8)), "2x4 len")?;
    ensure(d3.as_slice().len() == 3, "3d len")?;
    ensure(d4.as_slice().len() == 4, "4d len")?;
    ensure(d5.total_len() == Some(DimExtent::new(32)), "5d len")?;

    let all_dt = [
        RDataType::Bottom,
        RDataType::Null,
        RDataType::Logical,
        RDataType::Int,
        RDataType::Double,
        RDataType::Complex,
        RDataType::Character,
        RDataType::Raw,
        RDataType::List,
        RDataType::Closure,
        RDataType::AnySexp,
    ];
    for &a in &all_dt {
        ensure(!a.to_string().is_empty(), "dt display")?;
        ensure(a.join(a) == a, "dt idempotent")?;
        for &b in &all_dt {
            ensure(a.join(b) == b.join(a), "dt commutative")?;
            let _ = a.promote_concat(b);
            let _ = a.promote_arithmetic(b);
            for &c in &all_dt {
                ensure(a.join(b).join(c) == a.join(b.join(c)), "dt associative")?;
            }
        }
    }
    ensure(
        RDataType::Raw.promote_concat(RDataType::Int) == RDataType::Int,
        "raw+int->int",
    )?;
    ensure(
        RDataType::Int.promote_concat(RDataType::Raw) == RDataType::Int,
        "int+raw->int",
    )?;
    ensure(
        RDataType::Bottom.promote_concat(RDataType::Int) == RDataType::Bottom,
        "bottom concat",
    )?;
    ensure(
        RDataType::Int.promote_concat(RDataType::Bottom) == RDataType::Bottom,
        "concat bottom",
    )?;
    ensure(
        RDataType::Int.promote_arithmetic(RDataType::Complex) == RDataType::Complex,
        "int+cplx->cplx",
    )?;
    ensure(
        RDataType::Complex.promote_arithmetic(RDataType::Double) == RDataType::Complex,
        "cplx+dbl->cplx",
    )?;
    ensure(
        RDataType::Double.promote_arithmetic(RDataType::Logical) == RDataType::Double,
        "dbl+lgl->dbl",
    )?;
    ensure(
        RDataType::Bottom.promote_arithmetic(RDataType::Int) == RDataType::Bottom,
        "bottom arith",
    )?;
    ensure(
        RDataType::Int.promote_arithmetic(RDataType::Bottom) == RDataType::Bottom,
        "arith bottom",
    )?;
    Ok(())
}

/// Verifies `ShapeState` recycling/join and full 5-axis `RTypeLattice` semilattice laws.
#[test]
fn shape_state_and_five_axis_lattice_laws_hold() -> RookResult<()> {
    let s1 = SymbolId::from_raw(1).ok_or_else(|| test_err("sym1"))?;
    let s2 = SymbolId::from_raw(2).ok_or_else(|| test_err("sym2"))?;
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let d1 = ShapeDims::try_from_slice(&[DimExtent::new(3)], sp)?;
    let d2 = ShapeDims::try_from_slice(&[DimExtent::new(2), DimExtent::new(4)], sp)?;
    let d2_alt = ShapeDims::try_from_slice(&[DimExtent::new(3), DimExtent::new(4)], sp)?;

    let shapes = [
        ShapeState::Scalar,
        ShapeState::KnownLen(DimExtent::ZERO),
        ShapeState::KnownLen(DimExtent::ONE),
        ShapeState::KnownLen(DimExtent::new(5)),
        ShapeState::KnownDims(d1),
        ShapeState::KnownDims(d2),
        ShapeState::KnownDims(d2_alt),
        ShapeState::DynamicRank(Rank::VECTOR),
        ShapeState::DynamicRank(Rank::MATRIX),
        ShapeState::UnknownShape,
    ];
    for a in &shapes {
        ensure(!a.to_string().is_empty(), "shape display")?;
        ensure(&a.join(a) == a, "shape idempotent")?;
        for b in &shapes {
            ensure(a.join(b) == b.join(a), "shape commutative")?;
            let _ = a.recycle_binary(b);
            for c in &shapes {
                ensure(a.join(b).join(c) == a.join(&b.join(c)), "shape associative")?;
            }
        }
    }
    ensure(
        ShapeState::KnownLen(DimExtent::ZERO)
            .recycle_binary(&ShapeState::KnownLen(DimExtent::new(4)))
            == ShapeState::KnownLen(DimExtent::ZERO),
        "zero-len recycle",
    )?;
    ensure(
        ShapeState::KnownLen(DimExtent::new(2))
            .recycle_binary(&ShapeState::KnownLen(DimExtent::new(6)))
            == ShapeState::KnownLen(DimExtent::new(6)),
        "2+6 recycle",
    )?;

    let samples = [
        RTypeLattice::bottom(),
        RTypeLattice::top_any(),
        RTypeLattice::scalar_const(RDataType::Int, NaState::GuaranteedNoNa),
        RTypeLattice::scalar_const(RDataType::Double, NaState::AlwaysNa),
        RTypeLattice {
            data_type: RDataType::List,
            shape: ShapeState::KnownLen(DimExtent::new(2)),
            na: NaState::MayContainNa,
            object: ObjectState::KnownClass(s1),
            cow: CowState::UniqueOwned,
        },
        RTypeLattice {
            data_type: RDataType::List,
            shape: ShapeState::KnownLen(DimExtent::new(2)),
            na: NaState::MayContainNa,
            object: ObjectState::KnownClass(s2),
            cow: CowState::MaybeShared,
        },
    ];
    for a in &samples {
        ensure(!a.to_string().is_empty(), "lattice display")?;
        ensure(&a.join(a) == a, "lattice idempotent")?;
        for b in &samples {
            ensure(a.join(b) == b.join(a), "lattice commutative")?;
            for c in &samples {
                ensure(
                    a.join(b).join(c) == a.join(&b.join(c)),
                    "lattice associative",
                )?;
            }
        }
    }
    Ok(())
}

/// Verifies `SymbolLookup::Variable` vs `SymbolLookup::Callable` (`c <- 42; c(1, 2)` skips `c <- 42`!).
#[test]
fn callable_lookup_skips_non_function_bindings_while_variable_reads_local() -> RookResult<()> {
    let src = "
        c <- 42L
        v <- c(1L, 2L)
        w <- c + 1L
        dyn_caller <- function(c, unknown_fn) {
            a <- c(10L, 20L)
            b <- unknown_fn(a)
            unbound_global_fn(b)
        }
    ";
    let (sema, interner) = analyze_src(src)?;
    let summary = format_sema_summary(&sema, &interner)?;
    ensure(summary.contains("sema_module"), "summary header")?;

    let mut saw_skipped_callable = false;
    let mut saw_dyn_with_fallback = false;
    let mut saw_dyn_no_fallback = false;
    let mut saw_unbound = false;

    for res in sema.symbol_resolutions.values() {
        match res {
            SymbolResolution::CallableAfterSkipping {
                callable,
                skipped_non_functions,
            } => {
                let b = sema.scopes.binding(*callable)?;
                ensure(b.origin == BindingOrigin::BaseBuiltin, "resolved base::c")?;
                ensure(skipped_non_functions.len() == 1, "skipped 1 local c")?;
                saw_skipped_callable = true;
            }
            SymbolResolution::DynamicCallableWithFallback {
                outer_callable: Some(outer),
                ..
            } => {
                ensure(
                    sema.scopes.binding(*outer)?.origin == BindingOrigin::BaseBuiltin,
                    "fallback to base::c",
                )?;
                saw_dyn_with_fallback = true;
            }
            SymbolResolution::DynamicCallableWithFallback {
                outer_callable: None,
                ..
            } => {
                saw_dyn_no_fallback = true;
            }
            SymbolResolution::UnboundDynamic(_) => {
                saw_unbound = true;
            }
            SymbolResolution::Exact(_) => {}
        }
    }
    ensure(saw_skipped_callable, "c(1L, 2L) skipped c <- 42L")?;
    ensure(saw_dyn_with_fallback, "param c has base::c fallback")?;
    ensure(saw_dyn_no_fallback, "param unknown_fn has None fallback")?;
    ensure(saw_unbound, "unbound_global_fn recorded")?;
    Ok(())
}

/// Verifies closure captures, `<<-` / `->>` enclosing lexical frame mutation, and `.GlobalEnv` creation.
#[test]
fn super_assignment_tracks_mutated_upvalues_and_global_fallback() -> RookResult<()> {
    let src = "
        top_super <<- 1L
        outer <- function() {
            counter <- 0L
            step <- function(delta) {
                {
                    counter <<- counter + delta
                    delta ->> fresh_in_global
                }
            }
            step
        }
    ";
    let (sema, interner) = analyze_src(src)?;
    let counter_sym = interner
        .lookup("counter")
        .ok_or_else(|| test_err("counter"))?;
    let fresh_sym = interner
        .lookup("fresh_in_global")
        .ok_or_else(|| test_err("fresh_in_global"))?;

    let global_node = sema.scopes.scope(sema.scopes.global_scope())?;
    let fresh_bid = *global_node
        .bindings
        .get(&fresh_sym)
        .ok_or_else(|| test_err("fresh_in_global in GlobalEnv"))?;
    let fresh_binding = sema.scopes.binding(fresh_bid)?;
    ensure(fresh_binding.is_mutated_by_super_assign, "fresh super flag")?;
    ensure(
        fresh_binding.origin == BindingOrigin::GlobalVar,
        "global origin",
    )?;

    let mut found_counter = false;
    for b in sema.scopes.bindings() {
        if b.name == counter_sym {
            ensure(b.is_captured, "counter captured")?;
            ensure(b.is_mutated_by_super_assign, "counter super-mutated")?;
            ensure(b.ty.cow == CowState::MaybeShared, "captured cow widened")?;
            found_counter = true;
        }
    }
    ensure(found_counter, "located counter binding")?;
    Ok(())
}

/// Verifies `ScopePurity` (`ClosedWellBehaved`, `ReadsFrameOnly`, `DynamicNseEscape`) and
/// `GuardedPrimitive` shadowing status across all 12 primitives.
#[test]
fn scope_purity_and_primitive_guards_classify_closed_frame_and_nse() -> RookResult<()> {
    let src = "
        closed_fn <- function(x, y = 2.0) {
            z <- x * y + 1.0
            z
        }
        frame_reader_1 <- function(a) deparse(substitute(a))
        frame_reader_2 <- function(a) match.call()
        nse_local_sub <- function(a) {
            loc <- 10L
            substitute(loc)
        }
        nse_multi_sub <- function(a, b) substitute(a, b)
        nse_expr_sub <- function(a) substitute(1L + 2L)
        nse_eval_fn <- function(e) eval(e)
        shadow_plus <- function() {
            `+` <- function(p, q) p
            1L + 2L
        }
        dyn_plus <- function(`+`) 1L + 2L
    ";
    let (sema, interner) = analyze_src(src)?;
    let (top_sub_sema, _) = analyze_src("substitute(top_x)")?;
    ensure(
        top_sub_sema
            .scopes
            .scope(top_sub_sema.scopes.global_scope())?
            .purity
            == ScopePurity::DynamicNseEscape,
        "top-level substitute marks GlobalEnv DynamicNseEscape",
    )?;

    for prim in GuardedPrimitive::ALL {
        let name = prim.symbol_name();
        ensure(
            GuardedPrimitive::from_symbol_name(name) == Some(prim),
            "roundtrip prim",
        )?;
        ensure(prim.to_string() == name, "prim display")?;
    }
    ensure(
        GuardedPrimitive::from_symbol_name("not_a_prim").is_none(),
        "unknown prim",
    )?;

    let empty_interner = SymbolInterner::new();
    ensure(
        sema.primitive_guard(
            sema.scopes.global_scope(),
            GuardedPrimitive::Add,
            &empty_interner,
        )? == PrimitiveGuardStatus::ProvenUnshadowed,
        "uninterned prim is ProvenUnshadowed",
    )?;

    let mut purities = Vec::new();
    let mut saw_unshadowed = false;
    let mut saw_shadowed = false;
    let mut saw_epoch_guard = false;

    for s in sema.scopes.scopes() {
        if let ScopeKind::Function { .. } = s.kind {
            purities.push(s.purity);
            let st = sema.primitive_guard(s.id, GuardedPrimitive::Add, &interner)?;
            ensure(!st.to_string().is_empty(), "guard display")?;
            match st {
                PrimitiveGuardStatus::ProvenUnshadowed => saw_unshadowed = true,
                PrimitiveGuardStatus::StaticallyShadowed(_) => saw_shadowed = true,
                PrimitiveGuardStatus::RequiresRuntimeEpochGuard => saw_epoch_guard = true,
            }
        }
    }

    ensure(
        purities.contains(&ScopePurity::ClosedWellBehaved)
            && ScopePurity::ClosedWellBehaved.allows_ssa_locals(),
        "closed fn found",
    )?;
    ensure(
        purities.contains(&ScopePurity::ReadsFrameOnly)
            && ScopePurity::ReadsFrameOnly.allows_ssa_locals(),
        "reads_frame_only fn found",
    )?;
    ensure(
        purities.contains(&ScopePurity::DynamicNseEscape)
            && !ScopePurity::DynamicNseEscape.allows_ssa_locals(),
        "dynamic_nse_escape fn found",
    )?;
    ensure(
        saw_unshadowed && saw_shadowed && saw_epoch_guard,
        "all 3 guard states",
    )?;
    Ok(())
}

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
    )?;
    Ok(())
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
    ensure(!sema.param_demands.is_empty(), "analyzed complex demands")?;
    Ok(())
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
    )?;
    Ok(())
}

/// Verifies nested complex LHS replacement canonicalization (`f(g(x, i), j) <- rhs`), super replacement,
/// namespace/slot/string accessors, and zero `*tmp*` leakage into `ScopeGraph`.
#[test]
fn complex_replacement_canonicalization_preserves_order_and_hides_temps() -> RookResult<()> {
    let src = r#"
        x <- c(1L, 2L, 3L)
        names(x)[1L] <- 'first'
        attr(x, 'meta')$slot_a@s4_slot[[2L]] <- 99L
        pkg::names(x) <- 'a'
        pkg:::names(x) <- 'b'
        x$`...` <- 1L
        x$`..1` <- 2L
        "x"[1L, ] <<- 42L
        f <- function() {
            new_local[1L] <- 10L
        }
    "#;
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let sema = resolve_ast(ast, &mut interner)?;

    ensure(
        interner.lookup("*tmp*").is_none(),
        "zero *tmp* symbol leaked!",
    )?;
    ensure(
        sema.replacements.len() == 8,
        "all 8 complex replacements canonicalized",
    )?;

    let mut saw_four_step = false;
    let mut saw_ns_internal = false;
    let mut saw_super_repl = false;

    for repl in sema.replacements.values() {
        ensure(repl.rhs_temp.raw() >= 1, "valid rhs_temp")?;
        ensure(!repl.rhs_temp.to_string().is_empty(), "temp display")?;
        if repl.is_super {
            saw_super_repl = true;
        }
        if repl.steps.len() == 4 {
            saw_four_step = true;
            for (idx, step) in repl.steps.iter().enumerate() {
                if idx < 3 {
                    ensure(
                        step.extracted_receiver.is_some(),
                        "inner step extracts getter",
                    )?;
                } else {
                    ensure(
                        step.extracted_receiver.is_none(),
                        "outermost step skips getter",
                    )?;
                }
            }
        }
        for step in &repl.steps {
            if matches!(
                step.accessor,
                ReplacementAccessor::NamespaceCall { internal: true, .. }
            ) {
                saw_ns_internal = true;
            }
        }
    }

    ensure(
        saw_four_step,
        "4-layer attr(x, 'meta')$slot_a@s4_slot[[2L]]",
    )?;
    ensure(saw_ns_internal, "pkg:::names<-")?;
    ensure(saw_super_repl, "super replacement <<-")?;
    Ok(())
}

/// Covers out-of-bounds handle queries, classed-object operator fallbacks, and category joins.
#[test]
fn error_branches_and_handle_bounds_in_sema_are_covered() -> RookResult<()> {
    let src = "
        cls_obj <- ~x
        a <- !cls_obj
        b <- +cls_obj
        c <- cls_obj + 1L
        d <- cls_obj < 1L
        e <- cls_obj:5L
        sub_c <- cls_obj[1L]
        c_cls <- c(cls_obj, 1L)
        f <- function(x = 1L) x
        f <- function(x) { warning('w'); x }
        r <- f(1L, 2L)
        for (k in cls_obj) {}
        piped <- 1L |> c(a = _)
    ";
    let (mut sema, mut interner) = analyze_src(src)?;

    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let mut ph_arena = AstArena::new();
    let ph_expr = ph_arena.alloc_expr(ExprNode {
        kind: ExprKind::Placeholder,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let ph_stmt = ph_arena.alloc_stmt(rook_ast::StmtNode {
        expr: ph_expr,
        span: sp,
    })?;
    let ph_mod = rook_ast::AstModule {
        file: FileId::MIN,
        arena: ph_arena,
        tokens: Vec::new(),
        top_stmts: vec![ph_stmt],
    };
    let _ = resolve_ast(ph_mod, &mut interner)?;

    let bad_expr = ExprId::from_raw(99_999).ok_or_else(|| test_err("id"))?;
    let bad_scope = ScopeId::from_raw(99_999).ok_or_else(|| test_err("id"))?;
    let bad_bind = BindingId::from_raw(99_999).ok_or_else(|| test_err("id"))?;

    ensure(sema.expr_type(bad_expr).is_err(), "bad expr_type")?;
    ensure(sema.expr_effect(bad_expr).is_err(), "bad expr_effect")?;
    ensure(sema.expr_scope(bad_expr).is_err(), "bad expr_scope")?;
    ensure(sema.scopes.scope(bad_scope).is_err(), "bad scope")?;
    ensure(sema.scopes.scope_mut(bad_scope).is_err(), "bad scope_mut")?;
    ensure(sema.scopes.binding(bad_bind).is_err(), "bad binding")?;
    ensure(
        sema.scopes.binding_mut(bad_bind).is_err(),
        "bad binding_mut",
    )?;
    sema.scopes.refine_binding_declaration(
        bad_bind,
        RTypeLattice::top_any(),
        BindingCategory::UnknownDynamic,
    );
    ensure(
        BindingCategory::CallableKnown.join(BindingCategory::NonCallableKnown)
            == BindingCategory::UnknownDynamic,
        "mixed category join",
    )?;
    ensure(
        BindingCategory::NonCallableKnown.join(BindingCategory::NonCallableKnown)
            == BindingCategory::NonCallableKnown,
        "non-callable join",
    )?;
    ensure(
        ReplacementTempGen::default().fresh() == ReplacementTempId::MIN,
        "default temp gen",
    )?;
    let _ = BaseBuiltinClass::StrictPureOrWarn;
    let _ = ScopeGraph::new(&mut interner)?;
    Ok(())
}

/// Covers synthetic malformed AST replacement targets and bare-symbol rejection in `canonicalize_replacement`.
#[test]
fn synthetic_invalid_replacement_targets_return_sema_errors() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let mut arena = AstArena::new();
    let sym_x = interner.intern("x")?;
    let sym_f = interner.intern("f")?;
    let id_x = push_e(
        &mut arena,
        ExprKind::Ident {
            sym: sym_x,
            backticked: false,
        },
        sp,
    )?;
    let lit_1 = push_e(&mut arena, ExprKind::Integer(RInteger::ONE), sp)?;
    let id_f = push_e(
        &mut arena,
        ExprKind::Ident {
            sym: sym_f,
            backticked: false,
        },
        sp,
    )?;
    let zero_arg_call = push_e(
        &mut arena,
        ExprKind::Call {
            callee: id_f,
            args: Vec::new(),
        },
        sp,
    )?;
    let empty_arg = push_a(&mut arena, None, None, sp)?;
    let empty_recv_call = push_e(
        &mut arena,
        ExprKind::Call {
            callee: id_f,
            args: vec![empty_arg],
        },
        sp,
    )?;
    let arg_x = push_a(&mut arena, Some(ArgLabel::Null), Some(id_x), sp)?;
    let bad_callee_call = push_e(
        &mut arena,
        ExprKind::Call {
            callee: lit_1,
            args: vec![arg_x],
        },
        sp,
    )?;

    ensure(
        extract_replacement_base_symbol(&arena, id_x, &mut interner)? == sym_x,
        "valid base symbol extracted",
    )?;
    ensure(
        extract_replacement_base_symbol(&arena, lit_1, &mut interner).is_err(),
        "literal receiver err",
    )?;
    ensure(
        extract_replacement_base_symbol(&arena, zero_arg_call, &mut interner).is_err(),
        "0-arg call receiver err",
    )?;
    ensure(
        extract_replacement_base_symbol(&arena, empty_recv_call, &mut interner).is_err(),
        "empty first arg err",
    )?;
    ensure(
        extract_replacement_base_symbol(&arena, bad_callee_call, &mut interner).is_err(),
        "bad callee err",
    )?;

    let mut tgen = ReplacementTempGen::new();
    ensure(
        canonicalize_replacement(
            &arena,
            ReplacementRequest {
                assign_expr: lit_1,
                target: id_x,
                rhs_expr: lit_1,
                is_super: false,
                base_binding: BindingId::MIN,
            },
            &mut tgen,
            &mut interner,
        )
        .is_err(),
        "bare symbol rejected by canonicalize_replacement",
    )
}

/// Covers remaining purity, scope-resolution, and demand-walker branches on valid R constructs.
#[test]
fn semantic_edge_branches_in_purity_scope_and_demand() -> RookResult<()> {
    ensure(
        ScopePurity::ReadsFrameOnly.to_string() == "reads_frame_only",
        "ReadsFrameOnly display",
    )?;
    let src = "
        c <- 42L
        skip_call <- c(1L, 2L)
        nest_dyn <- function(f) { inner <- function(f) f(1L); inner }
        param_rebind <- function(g) { g <- \\(x) x; g(1L) }
        dot1_first <- function(..1) ..1
        dot2_unmatched <- function(a) ..2
        dot1_twice <- function(..1) { ..1; ..1 }
        dots_dot1_twice <- function(...) { ..1; ..1 }
        dots_unmatched <- function(a) list(...)
        dots_twice <- function(...) { list(...); list(...) }
        sub_shadow <- function(x) { x <- 1L; substitute(x) }
        sub_twice <- function(x) { substitute(x); substitute(x) }
        sub_dots_none <- function(x) substitute(...)
        sub_dot1_none <- function(x) substitute(..1)
        sub_if_no_else <- function(x) substitute(if (TRUE) x)
        sub_zero <- function(x) substitute()
        for_other <- function(x) for (i in 1L:3L) x
        lam_dots <- function(x) \\(...) x
        lam_re_shadow <- function(x) \\(y) \\(y) x + y
        bare_dots_none <- function(x) ...
        bare_dots_after_sub <- function(...) { substitute(...); ... }
        unary_force <- function(x) -x
        cond_strict <- function(x) if (TRUE) c(x)
        miss_arg <- function(x) missing(x)
    ";
    let (sema, interner) = analyze_src(src)?;

    let global = sema.scopes.global_scope();
    ensure(
        sema.primitive_guard(global, GuardedPrimitive::Combine, &interner)?
            == PrimitiveGuardStatus::ProvenUnshadowed,
        "non-callable c <- 42L must not shadow callable base::c",
    )?;
    let bad_scope = ScopeId::from_raw(77_777).ok_or_else(|| test_err("scope"))?;
    ensure(
        sema.primitive_guard(bad_scope, GuardedPrimitive::Combine, &interner)
            .is_err(),
        "invalid scope guard error",
    )?;

    let mut saw_skip = false;
    let mut saw_dyn = false;
    for res in sema.symbol_resolutions.values() {
        if matches!(res, SymbolResolution::CallableAfterSkipping { .. }) {
            ensure(res.primary_binding().is_some(), "skip primary_binding")?;
            saw_skip = true;
        }
        if matches!(res, SymbolResolution::DynamicCallableWithFallback { .. }) {
            ensure(res.primary_binding().is_some(), "dyn primary_binding")?;
            saw_dyn = true;
        }
    }
    ensure(saw_skip && saw_dyn, "saw both callable resolution variants")?;

    let base_bid = BindingId::MIN;
    ensure(
        sema.scopes.builtin_class_of(base_bid, &interner).is_some(),
        "base builtin_class_of Some",
    )?;
    let bad_bid = BindingId::from_raw(77_777).ok_or_else(|| test_err("bid"))?;
    ensure(
        sema.scopes.builtin_class_of(bad_bid, &interner).is_none(),
        "out-of-bounds builtin_class_of None",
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

/// Covers `SymbolInterner` capacity limits across `ScopeGraph`, `SemaBuilder`, and `replacement`.
#[test]
fn interner_capacity_limits_propagate_cleanly() -> RookResult<()> {
    let mut lim0 = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(ScopeGraph::new(&mut lim0).is_err(), "base symbols cap err")?;

    let mut probe = SymbolInterner::new();
    let _ = ScopeGraph::new(&mut probe)?;
    let base_count = u32::try_from(probe.len()).map_err(|_| test_err("u32"))?;

    let mut lim_pkg = SymbolInterner::with_buckets_and_limit(2, base_count);
    ensure(
        ScopeGraph::with_package_imports(&mut lim_pkg, &[("custom_pkg", &["custom_export"])])
            .is_err(),
        "pkg_name cap err",
    )?;
    let mut lim_exp = SymbolInterner::with_buckets_and_limit(2, base_count.saturating_add(1));
    ensure(
        ScopeGraph::with_package_imports(&mut lim_exp, &[("custom_pkg", &["custom_export"])])
            .is_err(),
        "export_name cap err",
    )?;

    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let mut empty_arena = AstArena::new();
    let ok_lit = empty_arena.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let ok_stmt = empty_arena.alloc_stmt(StmtNode {
        expr: ok_lit,
        span: sp,
    })?;
    let minimal_mod = AstModule {
        file: FileId::MIN,
        arena: empty_arena,
        tokens: Vec::new(),
        top_stmts: vec![ok_stmt],
    };
    let mut lim_scope_in_run = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        resolve_ast(minimal_mod, &mut lim_scope_in_run).is_err(),
        "SemaBuilder ScopeGraph cap err",
    )?;

    verify_dots_and_replacement_capacity_errors(base_count, sp)
}

/// Tests `...`, `..n`, and `"<getter><-"` interner exhaustion paths in `analyzer` and `replacement`.
///
/// # Arguments
/// * `after_formula_cap` - Exact symbol count after `DEFAULT_BASE_SYMBOLS` + `"formula"`.
/// * `sp` - Synthetic [`Span`].
///
/// # Returns
/// `Ok(())` when every exhaustion point returns `Err`.
///
/// # Errors
/// Propagates unexpected success or setup errors.
fn verify_dots_and_replacement_capacity_errors(after_formula_cap: u32, sp: Span) -> RookResult<()> {
    for kind in [ExprKind::Ellipsis, ExprKind::DotDotN(4)] {
        let mut ar = AstArena::new();
        let e = ar.alloc_expr(ExprNode {
            kind,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let s = ar.alloc_stmt(StmtNode { expr: e, span: sp })?;
        let m = AstModule {
            file: FileId::MIN,
            arena: ar,
            tokens: Vec::new(),
            top_stmts: vec![s],
        };
        let mut lim = SymbolInterner::with_buckets_and_limit(2, after_formula_cap);
        ensure(resolve_ast(m, &mut lim).is_err(), "dots read cap err")?;
    }

    for pname in [ParamName::Ellipsis, ParamName::DotDotN(4)] {
        let mut ar = AstArena::new();
        let body = ar.alloc_expr(ExprNode {
            kind: ExprKind::Null,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let p = ar.alloc_param(ParamNode {
            name: pname,
            default: None,
            span: sp,
        })?;
        let lam = ar.alloc_expr(ExprNode {
            kind: ExprKind::Lambda {
                flavor: LambdaFlavor::Shorthand,
                params: vec![p],
                body,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let s = ar.alloc_stmt(StmtNode {
            expr: lam,
            span: sp,
        })?;
        let m = AstModule {
            file: FileId::MIN,
            arena: ar,
            tokens: Vec::new(),
            top_stmts: vec![s],
        };
        let mut lim = SymbolInterner::with_buckets_and_limit(2, after_formula_cap);
        ensure(resolve_ast(m, &mut lim).is_err(), "lambda param cap err")?;

        let mut ar2 = AstArena::new();
        let n2 = ar2.alloc_expr(ExprNode {
            kind: ExprKind::Null,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let fl = ar2.alloc_expr(ExprNode {
            kind: ExprKind::For {
                var: pname,
                iter: n2,
                body: n2,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let s2 = ar2.alloc_stmt(StmtNode { expr: fl, span: sp })?;
        let m2 = AstModule {
            file: FileId::MIN,
            arena: ar2,
            tokens: Vec::new(),
            top_stmts: vec![s2],
        };
        let mut lim2 = SymbolInterner::with_buckets_and_limit(2, after_formula_cap);
        ensure(resolve_ast(m2, &mut lim2).is_err(), "for var cap err")?;
    }

    let mut lim_set =
        SymbolInterner::with_buckets_and_limit(2, after_formula_cap.saturating_add(2));
    let ast_set = parse_source(FileId::MIN, "myfun(x) <- 1L", &mut lim_set)?;
    ensure(
        resolve_ast(ast_set, &mut lim_set).is_err(),
        "myfun<- setter cap err",
    )?;

    verify_replacement_member_field_dots(sp)
}

/// Covers `MemberField::Ellipsis` and `MemberField::DotDotN` inside `replacement.rs`.
///
/// # Arguments
/// * `sp` - Synthetic [`Span`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unexpected errors.
fn verify_replacement_member_field_dots(sp: Span) -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sym_x = interner.intern("x")?;
    for mf in [MemberField::Ellipsis, MemberField::DotDotN(3)] {
        let mut ar = AstArena::new();
        let id_x = ar.alloc_expr(ExprNode {
            kind: ExprKind::Ident {
                sym: sym_x,
                backticked: false,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let rhs = ar.alloc_expr(ExprNode {
            kind: ExprKind::Null,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let mem = ar.alloc_expr(ExprNode {
            kind: ExprKind::Member {
                base: id_x,
                kind: MemberKind::Dollar,
                field: mf,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let asg = ar.alloc_expr(ExprNode {
            kind: ExprKind::Assign {
                op: AssignOp::Left,
                lhs: mem,
                rhs,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let s = ar.alloc_stmt(StmtNode {
            expr: asg,
            span: sp,
        })?;
        let m = AstModule {
            file: FileId::MIN,
            arena: ar,
            tokens: Vec::new(),
            top_stmts: vec![s],
        };
        let _ = resolve_ast(m, &mut interner)?;
    }
    Ok(())
}

/// Exhaustively verifies `?` error propagation on dangling AST and symbol handles across `rook-sema`.
#[test]
fn dangling_ast_and_symbol_handles_propagate_errors() -> RookResult<()> {
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let mut interner = SymbolInterner::new();
    let sym_sub = interner.intern("substitute")?;
    let sym_mat = interner.intern("matrix")?;
    let sym_base = interner.intern("base")?;
    let sym_x = interner.intern("x")?;

    let bad_expr = ExprId::from_raw(55_555).ok_or_else(|| test_err("expr"))?;
    let bad_arg = ArgId::from_raw(55_555).ok_or_else(|| test_err("arg"))?;
    let bad_param = ParamId::from_raw(55_555).ok_or_else(|| test_err("param"))?;
    let bad_stmt = StmtId::from_raw(55_555).ok_or_else(|| test_err("stmt"))?;
    let bad_sym = SymbolId::from_raw(55_555).ok_or_else(|| test_err("sym"))?;

    verify_dangling_top_and_expr_kinds(
        sp,
        &mut interner,
        (bad_expr, bad_arg, bad_param, bad_stmt, bad_sym),
        (sym_mat, sym_base, sym_x),
    )?;
    verify_dangling_demand_walker_and_replacement(
        sp,
        &mut interner,
        (bad_expr, bad_arg, bad_param, bad_stmt, bad_sym),
        sym_sub,
    )
}

/// Allocates an [`ExprNode`] in `ar` with synthetic token offsets `0`.
///
/// # Arguments
/// * `ar` - Mutable [`AstArena`].
/// * `kind` - [`ExprKind`] payload.
/// * `sp` - Source [`Span`].
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates arena capacity errors.
fn push_e(ar: &mut AstArena, kind: ExprKind, sp: Span) -> RookResult<ExprId> {
    ar.alloc_expr(ExprNode {
        kind,
        span: sp,
        first_token: 0,
        last_token: 0,
    })
}

/// Allocates an [`ArgNode`] in `ar`.
///
/// # Arguments
/// * `ar` - Mutable [`AstArena`].
/// * `label` - Optional [`ArgLabel`].
/// * `value` - Optional value [`ExprId`].
/// * `sp` - Source [`Span`].
///
/// # Returns
/// Allocated [`ArgId`].
///
/// # Errors
/// Propagates arena capacity errors.
fn push_a(
    ar: &mut AstArena,
    label: Option<ArgLabel>,
    value: Option<ExprId>,
    sp: Span,
) -> RookResult<ArgId> {
    ar.alloc_arg(ArgNode {
        label,
        value,
        span: sp,
    })
}

/// Asserts that running [`analyze_module`] on `(arena, top_stmts)` fails cleanly.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `top_stmts` - Top-level statement handles.
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when `analyze_module` returns `Err`.
///
/// # Errors
/// Returns an error if `analyze_module` unexpectedly succeeds.
fn assert_module_err(
    arena: AstArena,
    top_stmts: Vec<StmtId>,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    ensure(
        analyze_module(
            Unresolved::new(AstModule {
                file: FileId::MIN,
                arena,
                tokens: Vec::new(),
                top_stmts,
            }),
            interner,
        )
        .is_err(),
        "expected malformed module error",
    )
}

/// Runs `analyze_module` over every `ExprKind` containing a dangling child handle.
///
/// # Arguments
/// * `sp` - Synthetic [`Span`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `bad` - Tuple of `(bad_expr, bad_arg, bad_param, bad_stmt, bad_sym)`.
/// * `syms` - Tuple of valid `(sym_mat, sym_base, sym_x)`.
///
/// # Returns
/// `Ok(())` when every malformed module returns `Err`.
///
/// # Errors
/// Returns an error if any malformed module unexpectedly succeeds.
fn verify_dangling_top_and_expr_kinds(
    sp: Span,
    interner: &mut SymbolInterner,
    bad: (ExprId, ArgId, ParamId, StmtId, SymbolId),
    syms: (SymbolId, SymbolId, SymbolId),
) -> RookResult<()> {
    let (bad_expr, bad_arg, bad_param, bad_stmt, bad_sym) = bad;
    let (sym_mat, sym_base, sym_x) = syms;

    assert_module_err(AstArena::new(), vec![bad_stmt], interner)?;

    let mut ar = AstArena::new();
    let ok = push_e(&mut ar, ExprKind::Integer(RInteger::ONE), sp)?;
    let id_x = push_e(&mut ar, ExprKind::String(sym_x), sp)?;
    let mat_fn = push_e(&mut ar, ExprKind::String(sym_mat), sp)?;
    let ns_bad = push_e(
        &mut ar,
        ExprKind::Namespace {
            pkg: MemberField::String(bad_sym),
            internal: false,
            member: MemberField::String(sym_mat),
        },
        sp,
    )?;
    let ns_base = push_e(
        &mut ar,
        ExprKind::Namespace {
            pkg: MemberField::String(sym_base),
            internal: false,
            member: MemberField::String(sym_mat),
        },
        sp,
    )?;
    let a_ok = push_a(&mut ar, None, Some(ok), sp)?;
    let a_bad_v = push_a(&mut ar, None, Some(bad_expr), sp)?;
    let a_bad_l = push_a(&mut ar, Some(ArgLabel::String(bad_sym)), Some(ok), sp)?;
    let p_bad_d = ar.alloc_param(ParamNode {
        name: ParamName::Ellipsis,
        default: Some(bad_expr),
        span: sp,
    })?;
    let bad_fm = push_e(
        &mut ar,
        ExprKind::Unary {
            op: UnaryOp::Formula,
            operand: bad_expr,
        },
        sp,
    )?;
    let sub_ok = push_e(
        &mut ar,
        ExprKind::Subset {
            base: id_x,
            kind: SubsetKind::Single,
            args: vec![a_ok],
        },
        sp,
    )?;
    let sub_lit = push_e(
        &mut ar,
        ExprKind::Subset {
            base: ok,
            kind: SubsetKind::Single,
            args: vec![a_ok],
        },
        sp,
    )?;
    let st_bad_e = ar.alloc_stmt(StmtNode {
        expr: bad_expr,
        span: sp,
    })?;

    let mut cases = build_dangling_op_and_call_cases(
        (ok, id_x, mat_fn, ns_bad, ns_base, sub_ok, sub_lit),
        (bad_expr, bad_arg, a_ok, a_bad_v, a_bad_l),
    );
    cases.extend(build_dangling_control_cases(
        (ok, bad_fm),
        (bad_expr, bad_param, p_bad_d, bad_stmt, st_bad_e),
    ));

    for kind in cases {
        let mut cur = ar.clone();
        let root = push_e(&mut cur, kind, sp)?;
        let st = cur.alloc_stmt(StmtNode {
            expr: root,
            span: sp,
        })?;
        assert_module_err(cur, vec![st], interner)?;
    }
    Ok(())
}

/// Builds malformed operator, assignment, member, subset, and call `ExprKind` test cases.
///
/// # Arguments
/// * `exprs` - Valid `(ok, id_x, mat_fn, ns_bad, ns_base, sub_ok, sub_lit)` handles.
/// * `args` - `(bad_expr, bad_arg, a_ok, a_bad_v, a_bad_l)` handles.
///
/// # Returns
/// Vector of malformed [`ExprKind`] cases.
fn build_dangling_op_and_call_cases(
    exprs: (ExprId, ExprId, ExprId, ExprId, ExprId, ExprId, ExprId),
    args: (ExprId, ArgId, ArgId, ArgId, ArgId),
) -> Vec<ExprKind> {
    let (ok, id_x, mat_fn, ns_bad, ns_base, sub_ok, sub_lit) = exprs;
    let (bad_expr, bad_arg, a_ok, a_bad_v, a_bad_l) = args;
    vec![
        ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: bad_expr,
        },
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: bad_expr,
            rhs: ok,
        },
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: ok,
            rhs: bad_expr,
        },
        ExprKind::Binary {
            op: BinaryOp::LogicAnd,
            lhs: bad_expr,
            rhs: ok,
        },
        ExprKind::Binary {
            op: BinaryOp::LogicAnd,
            lhs: ok,
            rhs: bad_expr,
        },
        ExprKind::Pipe {
            lhs: bad_expr,
            rhs: ok,
        },
        ExprKind::Pipe {
            lhs: ok,
            rhs: bad_expr,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: id_x,
            rhs: bad_expr,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: bad_expr,
            rhs: ok,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: sub_ok,
            rhs: bad_expr,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: sub_lit,
            rhs: ok,
        },
        ExprKind::Member {
            base: bad_expr,
            kind: MemberKind::Dollar,
            field: MemberField::Ellipsis,
        },
        ExprKind::Subset {
            base: bad_expr,
            kind: SubsetKind::Single,
            args: Vec::new(),
        },
        ExprKind::Subset {
            base: ok,
            kind: SubsetKind::Single,
            args: vec![bad_arg],
        },
        ExprKind::Subset {
            base: ok,
            kind: SubsetKind::Single,
            args: vec![a_bad_v],
        },
        ExprKind::Call {
            callee: bad_expr,
            args: Vec::new(),
        },
        ExprKind::Call {
            callee: ns_bad,
            args: Vec::new(),
        },
        ExprKind::Call {
            callee: ok,
            args: vec![bad_arg],
        },
        ExprKind::Call {
            callee: ok,
            args: vec![a_bad_v],
        },
        ExprKind::Call {
            callee: mat_fn,
            args: vec![a_ok, a_bad_l],
        },
        ExprKind::Call {
            callee: ns_base,
            args: vec![a_ok, a_ok, a_bad_l],
        },
    ]
}

/// Builds malformed lambda, block, conditional, and loop `ExprKind` test cases.
///
/// # Arguments
/// * `exprs` - Valid `(ok, bad_fm)` handles.
/// * `bads` - `(bad_expr, bad_param, p_bad_d, bad_stmt, st_bad_e)` handles.
///
/// # Returns
/// Vector of malformed [`ExprKind`] cases.
fn build_dangling_control_cases(
    exprs: (ExprId, ExprId),
    bads: (ExprId, ParamId, ParamId, StmtId, StmtId),
) -> Vec<ExprKind> {
    let (ok, bad_fm) = exprs;
    let (bad_expr, bad_param, p_bad_d, bad_stmt, st_bad_e) = bads;
    vec![
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: vec![bad_param],
            body: ok,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: vec![p_bad_d],
            body: ok,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: Vec::new(),
            body: bad_fm,
        },
        ExprKind::Block {
            stmts: vec![bad_stmt],
        },
        ExprKind::Block {
            stmts: vec![st_bad_e],
        },
        ExprKind::If {
            cond: bad_expr,
            then_branch: ok,
            else_branch: None,
        },
        ExprKind::If {
            cond: ok,
            then_branch: bad_expr,
            else_branch: None,
        },
        ExprKind::If {
            cond: ok,
            then_branch: ok,
            else_branch: Some(bad_expr),
        },
        ExprKind::While {
            cond: bad_expr,
            body: ok,
        },
        ExprKind::While {
            cond: ok,
            body: bad_expr,
        },
        ExprKind::Repeat { body: bad_expr },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: bad_expr,
            body: ok,
        },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: ok,
            body: bad_expr,
        },
    ]
}

/// Covers `DemandWalker` and `canonicalize_replacement` dangling-handle propagation paths.
///
/// # Arguments
/// * `sp` - Synthetic [`Span`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `bad` - Tuple of `(bad_expr, bad_arg, bad_param, bad_stmt, bad_sym)`.
/// * `sym_sub` - Interned `"substitute"` [`SymbolId`].
///
/// # Returns
/// `Ok(())` when every malformed body or target returns `Err`.
///
/// # Errors
/// Returns an error if any malformed case unexpectedly succeeds.
fn verify_dangling_demand_walker_and_replacement(
    sp: Span,
    interner: &mut SymbolInterner,
    bad: (ExprId, ArgId, ParamId, StmtId, SymbolId),
    sym_sub: SymbolId,
) -> RookResult<()> {
    let (bad_expr, bad_arg, bad_param, bad_stmt, bad_sym) = bad;
    let mut base_ar = AstArena::new();
    let ok = push_e(&mut base_ar, ExprKind::Null, sp)?;
    let sub_fn = push_e(&mut base_ar, ExprKind::String(sym_sub), sp)?;
    let bad_sym_fn = push_e(&mut base_ar, ExprKind::String(bad_sym), sp)?;
    let a_bad_val = push_a(&mut base_ar, None, Some(bad_expr), sp)?;
    let sub_bad_call = push_e(
        &mut base_ar,
        ExprKind::Call {
            callee: ok,
            args: vec![bad_arg],
        },
        sp,
    )?;
    let sub_bad_blk = push_e(
        &mut base_ar,
        ExprKind::Block {
            stmts: vec![bad_stmt],
        },
        sp,
    )?;
    let a_sub_call = push_a(&mut base_ar, None, Some(sub_bad_call), sp)?;
    let a_sub_blk = push_a(&mut base_ar, None, Some(sub_bad_blk), sp)?;

    let lambda_bodies = vec![
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: bad_expr,
            rhs: ok,
        },
        ExprKind::Subset {
            base: ok,
            kind: SubsetKind::Single,
            args: vec![bad_arg],
        },
        ExprKind::Block {
            stmts: vec![bad_stmt],
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: vec![bad_param],
            body: ok,
        },
        ExprKind::Call {
            callee: bad_expr,
            args: Vec::new(),
        },
        ExprKind::Call {
            callee: bad_sym_fn,
            args: Vec::new(),
        },
        ExprKind::Call {
            callee: ok,
            args: vec![bad_arg],
        },
        ExprKind::Call {
            callee: sub_fn,
            args: vec![a_bad_val],
        },
        ExprKind::Call {
            callee: sub_fn,
            args: vec![a_sub_call],
        },
        ExprKind::Call {
            callee: sub_fn,
            args: vec![a_sub_blk],
        },
    ];

    for bkind in lambda_bodies {
        let mut ar = base_ar.clone();
        let body = push_e(&mut ar, bkind, sp)?;
        run_dangling_lambda_body(&mut ar, body, sp, interner)?;
    }

    let mut ar_root = base_ar.clone();
    run_dangling_lambda_body(&mut ar_root, bad_expr, sp, interner)?;
    verify_dangling_replacement_arg(&mut base_ar, ok, bad_arg, sp, interner)
}

/// Verifies `canonicalize_replacement` propagates invalid [`ArgId`] and [`ExprId`] errors.
///
/// # Arguments
/// * `ar` - Mutable [`AstArena`].
/// * `ok` - Valid [`ExprId`].
/// * `bad_arg` - Out-of-bounds [`ArgId`].
/// * `sp` - Source [`Span`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when every invalid replacement target or capacity limit returns `Err`.
///
/// # Errors
/// Returns an error if any invalid case unexpectedly succeeds.
fn verify_dangling_replacement_arg(
    ar: &mut AstArena,
    ok: ExprId,
    bad_arg: ArgId,
    sp: Span,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    let bad_expr = ExprId::from_raw(55_555).ok_or_else(|| test_err("expr"))?;
    let bad_sym = SymbolId::from_raw(55_555).ok_or_else(|| test_err("sym"))?;
    let mut tgen = ReplacementTempGen::new();
    let sym_x = interner.intern("x")?;
    let id_x = push_e(ar, ExprKind::String(sym_x), sp)?;
    let a_x = push_a(ar, None, Some(id_x), sp)?;
    let sub_bad_arg = push_e(
        ar,
        ExprKind::Subset {
            base: id_x,
            kind: SubsetKind::Single,
            args: vec![bad_arg],
        },
        sp,
    )?;
    let call_bad_callee = push_e(
        ar,
        ExprKind::Call {
            callee: bad_expr,
            args: vec![a_x],
        },
        sp,
    )?;
    let bad_sym_fn = push_e(ar, ExprKind::String(bad_sym), sp)?;
    let call_bad_sym = push_e(
        ar,
        ExprKind::Call {
            callee: bad_sym_fn,
            args: vec![a_x],
        },
        sp,
    )?;
    let call_bad_first_arg = push_e(
        ar,
        ExprKind::Call {
            callee: id_x,
            args: vec![bad_arg],
        },
        sp,
    )?;

    ensure(
        extract_replacement_base_symbol(ar, call_bad_first_arg, interner).is_err(),
        "extract bad first ArgId",
    )?;
    for target in [bad_expr, sub_bad_arg, call_bad_callee, call_bad_sym] {
        ensure(
            canonicalize_replacement(
                ar,
                ReplacementRequest {
                    assign_expr: ok,
                    target,
                    rhs_expr: ok,
                    is_super: false,
                    base_binding: BindingId::MIN,
                },
                &mut tgen,
                interner,
            )
            .is_err(),
            "canonicalize_replacement dangling target err",
        )?;
    }

    verify_assign_and_namespace_replacement_errors(
        ar,
        (ok, id_x, sub_bad_arg, bad_expr),
        sp,
        interner,
    )
}

/// Covers `analyze_assign` target/canonicalize errors, dynamic-callee call error, and namespace replacement capacity limits.
///
/// # Arguments
/// * `ar` - Shared [`AstArena`].
/// * `ids` - Tuple of `(ok, id_x, sub_bad_arg, bad_expr)`.
/// * `sp` - Source [`Span`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all error paths trigger cleanly.
///
/// # Errors
/// Returns an error if any invalid case unexpectedly succeeds.
fn verify_assign_and_namespace_replacement_errors(
    ar: &AstArena,
    ids: (ExprId, ExprId, ExprId, ExprId),
    sp: Span,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    let (ok, id_x, sub_bad_arg, bad_expr) = ids;

    let mut ar1 = ar.clone();
    let asg_bad_tgt = push_e(
        &mut ar1,
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: sub_bad_arg,
            rhs: ok,
        },
        sp,
    )?;
    let st1 = ar1.alloc_stmt(StmtNode {
        expr: asg_bad_tgt,
        span: sp,
    })?;
    assert_module_err(ar1, vec![st1], interner)?;

    let mut ar2 = ar.clone();
    let dyn_bad_callee = push_e(
        &mut ar2,
        ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: bad_expr,
        },
        sp,
    )?;
    let call_dyn_bad = push_e(
        &mut ar2,
        ExprKind::Call {
            callee: dyn_bad_callee,
            args: Vec::new(),
        },
        sp,
    )?;
    let st2 = ar2.alloc_stmt(StmtNode {
        expr: call_dyn_bad,
        span: sp,
    })?;
    assert_module_err(ar2, vec![st2], interner)?;

    let mut probe = SymbolInterner::new();
    let ast_probe = parse_source(FileId::MIN, "myfun(x) <- 1L", &mut probe)?;
    let _ = ScopeGraph::new(&mut probe)?;
    let _ = probe.intern("formula")?;
    let exact_before_setter = u32::try_from(probe.len()).map_err(|_| test_err("u32"))?;
    let mut lim = SymbolInterner::with_buckets_and_limit(2, exact_before_setter);
    let ast_exact = parse_source(FileId::MIN, "myfun(x) <- 1L", &mut lim)?;
    ensure(
        resolve_ast(ast_exact, &mut lim).is_err(),
        "exact setter cap err in analyze_assign",
    )?;
    let _ = ast_probe;

    verify_namespace_setter_capacity_limits(id_x, ok, sp)
}

/// Covers `member_field_symbol` and `intern_setter_symbol` capacity errors on `x$...` and `...::..5(x) <- 1`.
///
/// # Arguments
/// * `id_x_unused` - Unused placeholder `ExprId` (`x` is allocated in local arena).
/// * `ok_unused` - Unused placeholder `ExprId`.
/// * `sp` - Source [`Span`].
///
/// # Returns
/// `Ok(())` when all capacity limits trigger cleanly.
///
/// # Errors
/// Returns an error if any capacity limit unexpectedly succeeds.
fn verify_namespace_setter_capacity_limits(
    id_x_unused: ExprId,
    ok_unused: ExprId,
    sp: Span,
) -> RookResult<()> {
    let _ = (id_x_unused, ok_unused);
    let mut lim_mem = SymbolInterner::with_buckets_and_limit(2, 1);
    let sx = lim_mem.intern("x")?;
    let mut ar_m = AstArena::new();
    let ix = push_e(&mut ar_m, ExprKind::String(sx), sp)?;
    let mem_dots = push_e(
        &mut ar_m,
        ExprKind::Member {
            base: ix,
            kind: MemberKind::Dollar,
            field: MemberField::Ellipsis,
        },
        sp,
    )?;
    ensure(
        extract_replacement_base_symbol(&ar_m, mem_dots, &mut lim_mem).is_err(),
        "member_field_symbol cap err in peel",
    )?;

    for cap in [1_u32, 2_u32, 3_u32] {
        let mut lim = SymbolInterner::with_buckets_and_limit(2, cap);
        let sym_x = lim.intern("x")?;
        let mut ar = AstArena::new();
        let x_node = push_e(&mut ar, ExprKind::String(sym_x), sp)?;
        let ok = push_e(&mut ar, ExprKind::Null, sp)?;
        let a_x = push_a(&mut ar, None, Some(x_node), sp)?;
        let ns_callee = push_e(
            &mut ar,
            ExprKind::Namespace {
                pkg: MemberField::Ellipsis,
                internal: false,
                member: MemberField::DotDotN(5),
            },
            sp,
        )?;
        let ns_call = push_e(
            &mut ar,
            ExprKind::Call {
                callee: ns_callee,
                args: vec![a_x],
            },
            sp,
        )?;
        let mut tgen = ReplacementTempGen::new();
        ensure(
            canonicalize_replacement(
                &ar,
                ReplacementRequest {
                    assign_expr: ok,
                    target: ns_call,
                    rhs_expr: ok,
                    is_super: false,
                    base_binding: BindingId::MIN,
                },
                &mut tgen,
                &mut lim,
            )
            .is_err(),
            "namespace setter cap err",
        )?;
    }
    Ok(())
}

/// Wraps `body` inside a zero-parameter lambda and asserts `resolve_ast` fails cleanly.
///
/// # Arguments
/// * `ar` - Mutable [`AstArena`].
/// * `body` - Lambda body [`ExprId`].
/// * `sp` - Source [`Span`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when `resolve_ast` returns `Err`.
///
/// # Errors
/// Returns an error if `resolve_ast` unexpectedly succeeds.
fn run_dangling_lambda_body(
    ar: &mut AstArena,
    body: ExprId,
    sp: Span,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    let lam = push_e(
        ar,
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: Vec::new(),
            body,
        },
        sp,
    )?;
    let st = ar.alloc_stmt(StmtNode {
        expr: lam,
        span: sp,
    })?;
    let m = AstModule {
        file: FileId::MIN,
        arena: ar.clone(),
        tokens: Vec::new(),
        top_stmts: vec![st],
    };
    ensure(resolve_ast(m, interner).is_err(), "DemandWalker body err")
}

/// Verifies [`FrameEscapeClass`] and [`RecursionSummary`] lattice laws, display strings, and AST classification.
#[test]
#[allow(clippy::too_many_lines)]
fn frame_escape_and_recursion_summaries_cover_all_cases() -> RookResult<()> {
    let sd = FrameEscapeClass::StackDisciplined;
    let cap = FrameEscapeClass::CapturedByInnerClosure;
    let esc = FrameEscapeClass::EscapesViaNseOrEnvReflect;
    ensure(sd.allows_stack_frame(), "StackDisciplined allows stack")?;
    ensure(!cap.allows_stack_frame(), "Captured disallows stack")?;
    ensure(!esc.allows_stack_frame(), "Escapes disallows stack")?;
    ensure(sd.join(sd) == sd, "sd join sd")?;
    ensure(sd.join(cap) == cap && cap.join(sd) == cap, "sd join cap")?;
    ensure(cap.join(cap) == cap, "cap join cap")?;
    ensure(
        sd.join(esc) == esc && esc.join(sd) == esc && cap.join(esc) == esc && esc.join(cap) == esc,
        "join esc",
    )?;
    ensure(sd.to_string() == "stack_disciplined", "sd display")?;
    ensure(
        cap.to_string() == "captured_by_inner_closure",
        "cap display",
    )?;
    ensure(
        esc.to_string() == "escapes_via_nse_or_env_reflect",
        "esc display",
    )?;

    let non_rec = RecursionSummary::default();
    let self_rec = RecursionSummary {
        has_direct_self_call: true,
        has_tail_self_call: false,
    };
    let tail_rec = RecursionSummary {
        has_direct_self_call: true,
        has_tail_self_call: true,
    };
    ensure(!non_rec.is_recursive(), "non_rec")?;
    ensure(
        self_rec.is_recursive() && tail_rec.is_recursive(),
        "is_recursive",
    )?;
    ensure(non_rec.to_string() == "non_recursive", "non_rec str")?;
    ensure(self_rec.to_string() == "self_recursive", "self_rec str")?;
    ensure(
        tail_rec.to_string() == "tail_self_recursive",
        "tail_rec str",
    )?;

    let src = "
        fib <- function(n) {
            if (n <= 1L) {
                n
            } else {
                fib(n - 1L) + fib(n - 2L, 99L)
            }
        }
        fact <- function(n, acc) {
            tmp <- -n
            arr <- c(1L, 2L)
            elem <- arr[1L]
            lst <- list(a = 1L)
            fld <- lst$a
            while (FALSE) { break }
            repeat { break }
            for (k in 1L:2L) { next }
            if (n <= 1L) return(acc)
            n |> fact(acc)
        }
        recall_tail <- function(k) {
            if (k <= 0L) return()
            return(Recall(k - 1L))
        }
        shadowed_self <- function(shadowed_self) {
            (shadowed_self)(1L)
        }
        shadowed_return <- function(return, Recall) {
            return(1L) + Recall(2L)
        }
        make_adder <- function(k) {
            function(x) x + k
        }
        mut_outer <- function(v) {
            total <<- v
        }
        use_dots <- function(a, ..., ..1) {
            list(..., ..1)
        }
        use_formula <- function(x, y) {
            f1 <- ~x
            y ~ x
        }
        use_on_exit <- function(x) {
            on.exit(print(x))
            exists('x')
        }
    ";
    let (mut sema, mut interner) = analyze_src(src)?;
    let summary = format_sema_summary(&sema, &interner)?;
    ensure(
        summary.contains("escape=stack_disciplined recursion=self_recursive")
            && summary.contains("escape=stack_disciplined recursion=tail_self_recursive")
            && summary.contains("escape=captured_by_inner_closure")
            && summary.contains("escape=escapes_via_nse_or_env_reflect"),
        "format_sema_summary includes escape and recursion labels",
    )?;

    ensure(
        sema.function_frame_escape(sema.scopes.global_scope())
            .is_err(),
        "GlobalEnv is not a function_frame_escape entry",
    )?;
    ensure(
        sema.function_recursion(sema.scopes.global_scope()).is_err(),
        "GlobalEnv is not a function_recursion entry",
    )?;

    let fib_sym = interner.intern("fib")?;
    let fib_bid = sema
        .scopes
        .resolve_symbol(sema.scopes.global_scope(), fib_sym, SymbolLookup::Callable)
        .primary_binding()
        .ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    let fib_scope = sema
        .scopes
        .binding(fib_bid)?
        .known_lambda_scope
        .ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    ensure(
        sema.scopes.purity_of(fib_scope) == ScopePurity::ClosedWellBehaved,
        "fib stays ClosedWellBehaved",
    )?;
    ensure(
        sema.function_frame_escape(fib_scope)? == FrameEscapeClass::StackDisciplined,
        "fib is StackDisciplined",
    )?;
    ensure(
        sema.function_recursion(fib_scope)? == self_rec,
        "fib is self_recursive",
    )?;

    let fact_sym = interner.intern("fact")?;
    let fact_bid = sema
        .scopes
        .resolve_symbol(sema.scopes.global_scope(), fact_sym, SymbolLookup::Callable)
        .primary_binding()
        .ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    let fact_scope = sema
        .scopes
        .binding(fact_bid)?
        .known_lambda_scope
        .ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    ensure(
        sema.function_recursion(fact_scope)? == tail_rec,
        "fact is tail_self_recursive",
    )
}

/// Verifies R 4.3-4.6 pipe extractions, `%|%` lazy demand and lattice transfer, `declare(...)`
/// 5-axis type/shape/`no_na` refinement, and all 7 `R46BestPracticeRule` diagnostics.
#[test]
#[allow(clippy::too_many_lines)]
fn r46_pipe_coalesce_declare_and_best_practice_lints_cover_all_branches() -> RookResult<()> {
    let src = r"
        pipe_ext <- list(a = 1L) |> _$a
        c_null <- NULL %|% 42L
        c_non_null <- 10L %|% 99L
        f_dyn_coal <- function(x, lazy_rhs) {
            x %|% lazy_rhs
        }
        f_shadow_coal <- function() {
            `%|%` <- function(lhs_p, rhs_p) rhs_p
            1L %|% 2L
        }
        f_decl <- function(a, b, c, d, e, g, h, k, dyn_len) {
            loc_w <- 1.0
            declare(
                ,
                1L,
                pkg::type(a = double(1L)),
                unknown_clause(a),
                type(
                    double(1L),
                    a = ,
                    a = 1L,
                    a = pkg::double(1L),
                    a = bogus(1L),
                    unbound_z = double(1L),
                    loc_w = double(1L),
                    a = double(1L),
                    b = numeric(4L),
                    c = integer(),
                    d = logical(dyn_len),
                    e = character(2L),
                    g = complex(1L),
                    h = raw(3L),
                    k = list(2L)
                ),
                no_na(, 1L, unbound_z, loc_w, a, b)
            )
            a + 1.0
        }
        outer_v <- 1L
        f_decl_outer <- function() {
            declare(type(outer_v = integer(1L)), no_na(outer_v))
            outer_v
        }
    ";
    let (sema, interner) = analyze_src(src)?;

    let a_sym = interner.lookup("a").ok_or_else(|| test_err("a"))?;
    let b_sym = interner.lookup("b").ok_or_else(|| test_err("b"))?;
    let mut saw_refined_a = false;
    let mut saw_refined_b = false;
    for b in sema.scopes.bindings() {
        if b.name == a_sym && matches!(b.origin, BindingOrigin::Parameter(_)) {
            ensure(
                b.ty.data_type == RDataType::Double
                    && b.ty.shape == ShapeState::Scalar
                    && b.ty.na == NaState::GuaranteedNoNa,
                "declare(type(a = double(1L)), no_na(a)) refined parameter lattice",
            )?;
            saw_refined_a = true;
        }
        if b.name == b_sym && matches!(b.origin, BindingOrigin::Parameter(_)) {
            ensure(
                b.ty.data_type == RDataType::Double
                    && b.ty.shape == ShapeState::KnownLen(DimExtent::new(4))
                    && b.ty.na == NaState::GuaranteedNoNa,
                "declare(type(b = numeric(4L)), no_na(b)) refined KnownLen(4)",
            )?;
            saw_refined_b = true;
        }
    }
    ensure(saw_refined_a && saw_refined_b, "refined both a and b")?;

    let lint_src = r#"
        u1 <- T
        u2 <- F
        T <- TRUE
        FALSE -> F
        local_fn <- function(T) {
            T
        }
        s1 <- 1L:length(u1)
        s2 <- 1.0:nrow(u1)
        s3 <- 1L:ncol(u1)
        s_ok1 <- 2L:length(u1)
        s_ok2 <- 1L:sum(u1)
        s_ok3 <- 1L:(\(z) z)(1L)
        s_ok4 <- NA_real_:length(u1)
        s_ok5 <- u1:5L
        v_idx <- c(1L, 2L)
        v_idx[1L] <- 5L
        if (c(TRUE, FALSE)) 1L
        if (c(TRUE)) 1L
        while (seq_len(0L)) { break }
        b_bad <- c(TRUE, TRUE) && TRUE
        b_bad2 <- FALSE || c(FALSE, TRUE)
        v_sap <- sapply(1L:3L, \(z) z)
        library(stats)
        require("utils")
        df_bad <- data.frame(1L, x = 2L, stringsAsFactors = TRUE)
        df_ok <- read.csv("f.csv", "stringsAsFactors" = FALSE)
        rt_bad <- read.table("f.txt", "stringsAsFactors" = TRUE)
        target_fn <- function(..1, alpha = 1L, alt = 2L, beta = 3L, ..., gamma = 4L) {
            alpha + alt + beta + gamma
        }
        c1 <- target_fn(10L, alpha = 1L, be = 2L, al = 3L, ga = 4L, extra = 5L)
        (function(z) z)(1L)
    "#;
    let (lint_sema, lint_interner) = analyze_src(lint_src)?;
    let diags = rook_sema::check_r46_best_practices(&lint_sema, &lint_interner);

    let all_rules = [
        rook_sema::R46BestPracticeRule::ColonLengthHazard,
        rook_sema::R46BestPracticeRule::MutableTrueFalseSymbol,
        rook_sema::R46BestPracticeRule::TypeUnstableSapply,
        rook_sema::R46BestPracticeRule::LegacyStringsAsFactors,
        rook_sema::R46BestPracticeRule::ImplicitVectorLogicalGuard,
        rook_sema::R46BestPracticeRule::NamespacePollutionLibrary,
        rook_sema::R46BestPracticeRule::PartialMatchHazard,
    ];
    for rule in all_rules {
        ensure(rule.to_string() == rule.as_str(), "rule Display == as_str")?;
        ensure(
            diags.iter().any(|d| d.rule == rule),
            "every R46BestPracticeRule variant triggered",
        )?;
    }
    let first_err = diags
        .into_iter()
        .next()
        .ok_or_else(|| test_err("expected lints"))?
        .into_rook_error();
    ensure(
        first_err.code().as_str() == "E1003",
        "R46LintDiagnostic::into_rook_error produces E1003",
    )
}

/// Verifies `RLanguageVersion` gating across `R 4.0`..`R 4.6` in `rook-sema` (`%||%`, `Tailcall`,
/// `sort_by`, `use`, `grepv`, user shadowing polyfills, and `--strict-r46` gating).
#[test]
#[allow(clippy::too_many_lines)]
fn sema_language_version_gating_covers_all_seven_tiers() -> RookResult<()> {
    use rook_core::{RLanguageVersion, Unresolved};
    use rook_parser::parse_source_for_version;
    use rook_sema::{
        analyze_module_for_version, base_symbol_required_version,
        check_r46_best_practices_for_version, enforce_strict_r46_for_version,
        resolve_ast_for_version, resolve_ast_with_imports_and_version,
    };

    ensure(
        base_symbol_required_version("sum").is_none()
            && base_symbol_required_version("%||%").is_some()
            && base_symbol_required_version("Tailcall").is_some()
            && base_symbol_required_version("sort_by").is_some()
            && base_symbol_required_version("use").is_some()
            && base_symbol_required_version("grepv").is_some(),
        "base_symbol_required_version coverage",
    )?;

    // R 4.3 rejects unshadowed `%||%`, `%|%`, `Tailcall()`, `sort_by()`, and `base::*` references.
    for r44_src in [
        "NULL %||% 42L",
        "NULL %|% 42L",
        "f <- function(n) if (n <= 0L) 0L else Tailcall(f, n - 1L)",
        "sort_by(c(3L, 1L, 2L), c(3L, 1L, 2L))",
        "ref <- sort_by",
        "base::sort_by(1:3, 3:1)",
        r#""base"::"sort_by"(1:3, 3:1)"#,
        "fn_ref <- base::Tailcall",
    ] {
        let mut int = SymbolInterner::new();
        let ast = parse_source_for_version(FileId::MIN, r44_src, &mut int, RLanguageVersion::R4_3)?;
        let err =
            analyze_module_for_version(Unresolved::new(ast), &mut int, RLanguageVersion::R4_3);
        ensure(
            matches!(
                err,
                Err(RookError::FeatureRequiresNewerRVersion {
                    required: RLanguageVersion::R4_4,
                    selected: RLanguageVersion::R4_3,
                    ..
                })
            ),
            "R 4.3 rejects R 4.4 base features",
        )?;
    }

    // R 4.3 allows user-defined polyfills for `%||%` and `sort_by`, and non-base `pkg::sort_by`.
    let polyfill_src = r"
        `%||%` <- function(a, b) if (is.null(a)) b else a
        sort_by <- function(x, y) x
        r1 <- NULL %||% 10L
        r2 <- sort_by(1:3, 3:1)
        r3 <- mypkg::sort_by
        r4 <- mypkg::sort_by(1:3)
        r5 <- 1L %unbound_special_op% 2L
        f_empty_arg <- function(a = 1L) a
        r6 <- f_empty_arg(a = )
    ";
    let mut poly_int = SymbolInterner::new();
    let poly_ast = parse_source_for_version(
        FileId::MIN,
        polyfill_src,
        &mut poly_int,
        RLanguageVersion::R4_3,
    )?;
    let poly_sema = resolve_ast_with_imports_and_version(
        poly_ast,
        &mut poly_int,
        &[("mypkg", &["sort_by"])],
        RLanguageVersion::R4_3,
    )?;
    ensure(
        poly_sema.lang_version == RLanguageVersion::R4_3,
        "R 4.3 user polyfills and non-base namespace lookups succeed",
    )?;

    // R 4.4 accepts `%||%`, `Tailcall()`, and `sort_by()`, while rejecting `use()` and `grepv()`.
    let r44_ok_src = r"
        f_tc <- function(n, acc = 0L) if (n <= 0L) acc else Tailcall(f_tc, n - 1L, acc + n)
        v1 <- (NULL %||% 5L) + f_tc(3L)
        v2 <- sort_by(c(2L, 1L), c(2L, 1L))
        f_lazy <- function(x, y) x %||% y
    ";
    let mut i44 = SymbolInterner::new();
    let ast44 =
        parse_source_for_version(FileId::MIN, r44_ok_src, &mut i44, RLanguageVersion::R4_4)?;
    let sema44 = resolve_ast_for_version(ast44, &mut i44, RLanguageVersion::R4_4)?;
    ensure(sema44.lang_version == RLanguageVersion::R4_4, "R 4.4 valid")?;

    for r45_src in [
        r#"use("stats", c("sd", "var"))"#,
        r#"grepv("^a", c("apple", "pear"))"#,
        r#"base::grepv("^a", c("apple"))"#,
        "gref <- grepv",
    ] {
        let mut int = SymbolInterner::new();
        let ast = parse_source_for_version(FileId::MIN, r45_src, &mut int, RLanguageVersion::R4_4)?;
        let err =
            analyze_module_for_version(Unresolved::new(ast), &mut int, RLanguageVersion::R4_4);
        ensure(
            matches!(
                err,
                Err(RookError::FeatureRequiresNewerRVersion {
                    required: RLanguageVersion::R4_5,
                    selected: RLanguageVersion::R4_4,
                    ..
                })
            ),
            "R 4.4 rejects R 4.5 use() and grepv()",
        )?;
    }

    // R 4.5 accepts `use()` and `grepv()`, suppresses R 4.6 advisories, and rejects `--strict-r46`.
    let r45_lint_candidate = r#"
        use("stats", "sd")
        m <- grepv("^a", c("apple", "banana"))
        bad_seq <- 1:length(m)
    "#;
    let mut i45 = SymbolInterner::new();
    let ast45 = parse_source_for_version(
        FileId::MIN,
        r45_lint_candidate,
        &mut i45,
        RLanguageVersion::R4_5,
    )?;
    let sema45 =
        analyze_module_for_version(Unresolved::new(ast45), &mut i45, RLanguageVersion::R4_5)?;
    ensure(
        check_r46_best_practices_for_version(sema45.inner(), &i45, RLanguageVersion::R4_5)
            .is_empty(),
        "R 4.5 suppresses R 4.6 lint advisories",
    )?;
    ensure(
        matches!(
            enforce_strict_r46_for_version(sema45.inner(), &i45, RLanguageVersion::R4_5),
            Err(RookError::FeatureRequiresNewerRVersion {
                required: RLanguageVersion::R4_6,
                selected: RLanguageVersion::R4_5,
                ..
            })
        ),
        "R 4.5 rejects --strict-r46",
    )?;

    // Empty-token module fallback span in `enforce_strict_r46_for_version`.
    let empty_ast = rook_ast::AstModule {
        file: FileId::MIN,
        arena: rook_ast::AstArena::new(),
        top_stmts: Vec::new(),
        tokens: Vec::new(),
    };
    let mut i_empty = SymbolInterner::new();
    let sema_empty = resolve_ast_for_version(empty_ast, &mut i_empty, RLanguageVersion::R4_0)?;
    ensure(
        enforce_strict_r46_for_version(&sema_empty, &i_empty, RLanguageVersion::R4_0).is_err(),
        "empty-tokens fallback span covered",
    )?;

    // R 4.6 enables R 4.6 advisories and enforces `--strict-r46`.
    let mut i46 = SymbolInterner::new();
    let ast46 = parse_source_for_version(
        FileId::MIN,
        r45_lint_candidate,
        &mut i46,
        RLanguageVersion::R4_6,
    )?;
    let sema46 =
        analyze_module_for_version(Unresolved::new(ast46), &mut i46, RLanguageVersion::R4_6)?;
    ensure(
        !check_r46_best_practices_for_version(sema46.inner(), &i46, RLanguageVersion::R4_6)
            .is_empty()
            && matches!(
                enforce_strict_r46_for_version(sema46.inner(), &i46, RLanguageVersion::R4_6),
                Err(RookError::StrictR46AntiPattern { .. })
            ),
        "R 4.6 emits and enforces R 4.6 lints",
    )?;

    let mut i46_clean = SymbolInterner::new();
    let ast46_clean = parse_source_for_version(
        FileId::MIN,
        "xs <- seq_len(4L); d <- base::...",
        &mut i46_clean,
        RLanguageVersion::R4_6,
    )?;
    let sema46_clean =
        resolve_ast_for_version(ast46_clean, &mut i46_clean, RLanguageVersion::R4_6)?;
    ensure(
        sema46_clean.scopes.guard_status(
            rook_core::ScopeId::MIN,
            rook_sema::GuardedPrimitive::NullCoalesce,
            &SymbolInterner::new(),
        ) == rook_sema::PrimitiveGuardStatus::ProvenUnshadowed,
        "NullCoalesce guard_status on empty interner returns ProvenUnshadowed",
    )?;
    enforce_strict_r46_for_version(&sema46_clean, &i46_clean, RLanguageVersion::R4_6)
}
