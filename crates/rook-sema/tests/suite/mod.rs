// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Shared test builders and submodule declarations for `rook-sema` integration tests.

/// Formal parameter `DemandClass`, `PromiseEvalMode`, and 5-axis builtin/operator inference tests.
mod demand_inference;
/// 5-axis algebraic semilattice laws, handle bounds, and malformed-arena propagation tests.
mod lattice_laws;
/// R 4.0–4.6 target standard gating, `declare(...)` refinement, and `--strict-r46` lint tests.
mod r4x_version_gates;
/// Complex LHS replacement canonicalization, setter interner capacity, and replacement error tests.
mod replacements_errors;
/// `ScopeGraph`, `Callable` vs `Variable` lookup, `<<-` upvalues, purity, and recursion summary tests.
mod scope_upvalues_purity;

use rook_ast::{ArgLabel, ArgNode, AstArena, AstModule, ExprKind, ExprNode};
use rook_core::{ArgId, ExprId, FileId, Span, StmtId, Unresolved};
use rook_error::{RookError, RookResult, ensure};
use rook_parser::parse_source;
use rook_sema::{SemaModule, analyze_module};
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
