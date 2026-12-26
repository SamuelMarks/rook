// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `ScopeGraph`, `Callable` vs `Variable` lookup, `<<-` upvalues, purity, and recursion summary tests.

use super::{analyze_src, test_err};
use rook_core::{BindingId, ScopeId};
use rook_error::{RookError, RookResult, ensure};
use rook_sema::{
    BindingOrigin, CowState, FrameEscapeClass, GuardedPrimitive, PrimitiveGuardStatus,
    RecursionSummary, ScopeKind, ScopePurity, SymbolLookup, SymbolResolution, format_sema_summary,
};
use rook_source::SymbolInterner;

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
    ensure(saw_unbound, "unbound_global_fn recorded")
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
    ensure(found_counter, "located counter binding")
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

/// Verifies [`FrameEscapeClass`] and [`RecursionSummary`] lattice laws and display formatting.
#[test]
fn frame_escape_and_recursion_lattice_laws_hold() -> RookResult<()> {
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
    )
}

/// Verifies AST classification of [`FrameEscapeClass`] across inner closures, `<<-`, `...`, `~`, and `on.exit`.
#[test]
fn frame_escape_ast_summaries_cover_closure_super_formula_and_on_exit() -> RookResult<()> {
    let src = "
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
    let (sema, interner) = analyze_src(src)?;
    let summary = format_sema_summary(&sema, &interner)?;
    ensure(
        summary.contains("escape=captured_by_inner_closure")
            && summary.contains("escape=escapes_via_nse_or_env_reflect"),
        "format_sema_summary includes frame escape labels",
    )?;
    ensure(
        sema.function_frame_escape(sema.scopes.global_scope())
            .is_err()
            && sema.function_recursion(sema.scopes.global_scope()).is_err(),
        "GlobalEnv is not a function summary entry",
    )
}

/// Verifies AST classification of [`RecursionSummary`] across direct, tail, `Recall`, and shadowed self calls.
#[test]
fn recursion_ast_summaries_cover_self_tail_recall_and_shadowed_calls() -> RookResult<()> {
    let self_rec = RecursionSummary {
        has_direct_self_call: true,
        has_tail_self_call: false,
    };
    let tail_rec = RecursionSummary {
        has_direct_self_call: true,
        has_tail_self_call: true,
    };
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
    ";
    let (mut sema, mut interner) = analyze_src(src)?;
    let summary = format_sema_summary(&sema, &interner)?;
    ensure(
        summary.contains("escape=stack_disciplined recursion=self_recursive")
            && summary.contains("escape=stack_disciplined recursion=tail_self_recursive"),
        "format_sema_summary includes recursion labels",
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
        sema.scopes.purity_of(fib_scope) == ScopePurity::ClosedWellBehaved
            && sema.function_frame_escape(fib_scope)? == FrameEscapeClass::StackDisciplined
            && sema.function_recursion(fib_scope)? == self_rec,
        "fib summary exact",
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
