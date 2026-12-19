// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Semantic analysis (`rook-sema`) — Flang `semantics` equivalent for R 4.x.
//!
//! Bridges `rook-ast` (`Unresolved<AstModule>`) and `rook-hlrir` (`Resolved<SemaModule>`):
//! - **Lexical Scope Graphs & Binding Resolution** ([`scope`]): Tracks `BasePackage`, package
//!   imports, `.GlobalEnv`, `Function` frames, `Block`s, `ForLoop`s, closure captures, `<<-`/`->>`
//!   mutated upvalues, and R's `SymbolLookup::Callable` rule skipping non-function local bindings!
//! - **Scope Purity & Shadowing Guards** ([`purity`]): Classifies scopes into `ClosedWellBehaved`,
//!   `ReadsFrameOnly`, and `DynamicNseEscape`, and proves `base` primitive unshadowed status.
//! - **Promise Strictness & Effect Summaries** ([`strictness`]): Computes formal parameter
//!   `DemandClass`, expression `EffectSummary`, and sound call-site `PromiseBox` elision proofs.
//! - **Monotone Type/Shape/`NoNa`/Object/`COW` Lattice & Replacement Canonicalization**
//!   ([`lattice`], [`replacement`]): Infers 5-axis static lattice facts and canonicalizes nested
//!   `f(g(x, i), j) <- rhs` assignments without leaking `*tmp*` bindings into `ls()`.

/// Full AST semantic walker and `SemaModule` representation.
pub mod analyzer;
/// Monotone 5-axis `(RDataType, ShapeState, NaState, ObjectState, CowState)` lattice.
pub mod lattice;
/// `ScopePurity` (`ClosedWellBehaved`, `ReadsFrameOnly`, `DynamicNseEscape`) and primitive guards.
pub mod purity;
/// R 4.6 best-practice static analyzer (`rook check --strict-r46`).
pub mod r46_lints;
/// Complex LHS replacement target canonicalization (`f(g(x, i), j) <- rhs`).
pub mod replacement;
/// `ScopeGraph`, `Variable` vs `Callable` lookup, and `<<-`/`->>` upvalue resolution.
pub mod scope;
/// Formal parameter `DemandClass`, `EffectSummary`, and `PromiseBox` bypass prover.
pub mod strictness;

pub use analyzer::SemaModule;
pub use lattice::{CowState, NaState, ObjectState, RDataType, RTypeLattice, ShapeDims, ShapeState};
pub use purity::{
    BaseBuiltinClass, FrameEscapeClass, GuardedPrimitive, PrimitiveGuardStatus, RecursionSummary,
    ScopePurity, base_symbol_required_version,
};
pub use r46_lints::{
    R46BestPracticeRule, R46LintDiagnostic, check_r46_best_practices,
    check_r46_best_practices_for_version, enforce_strict_r46_for_version,
};
pub use replacement::{
    CanonicalReplacement, ReplacementAccessor, ReplacementArg, ReplacementRequest, ReplacementStep,
    ReplacementTempGen, ReplacementTempId, canonicalize_replacement,
    extract_replacement_base_symbol,
};
pub use scope::{
    BindingCategory, BindingNode, BindingOrigin, ScopeGraph, ScopeKind, ScopeNode,
    SuperAssignTarget, SymbolLookup, SymbolResolution,
};
pub use strictness::{DemandClass, EffectSummary, PromiseEvalMode, decide_promise_eval};

use analyzer::SemaBuilder;
use core::fmt::Write as _;
use rook_ast::AstModule;
use rook_core::{RLanguageVersion, Resolved, Unresolved};
use rook_error::RookResult;
use rook_source::SymbolInterner;

/// Performs full semantic analysis on a typestate-tagged `Unresolved<AstModule>`, producing a
/// typestate-verified `Resolved<SemaModule>` targeting [`RLanguageVersion::R4_6`].
///
/// # Arguments
/// * `module` - Unresolved [`AstModule`] wrapped in [`Unresolved`].
/// * `interner` - Mutable [`SymbolInterner`] populated with builtins and setter symbols.
///
/// # Returns
/// Typestate-upgraded [`Resolved<SemaModule>`].
///
/// # Errors
/// Returns [`rook_error::RookError`] on invalid AST arena handles, malformed replacement targets,
/// or symbol interner exhaustion.
pub fn analyze_module(
    module: Unresolved<AstModule>,
    interner: &mut SymbolInterner,
) -> RookResult<Resolved<SemaModule>> {
    analyze_module_for_version(module, interner, RLanguageVersion::R4_6)
}

/// Performs full semantic analysis on `Unresolved<AstModule>` gated against `lang_version`.
///
/// # Arguments
/// * `module` - Unresolved [`AstModule`] wrapped in [`Unresolved`].
/// * `interner` - Mutable [`SymbolInterner`] populated with builtins and setter symbols.
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// Typestate-upgraded [`Resolved<SemaModule>`].
///
/// # Errors
/// Returns [`rook_error::RookError`] on invalid AST handles, malformed replacement targets,
/// standard-version feature mismatches (`E1005`), or symbol interner exhaustion.
pub fn analyze_module_for_version(
    module: Unresolved<AstModule>,
    interner: &mut SymbolInterner,
    lang_version: RLanguageVersion,
) -> RookResult<Resolved<SemaModule>> {
    let sema = SemaBuilder::run_with_version(module.into_inner(), interner, &[], lang_version)?;
    Ok(Resolved::new(sema))
}

/// Resolves an [`AstModule`] with optional imported package namespaces (`(pkg, &[exports])`).
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `imports` - Slice of `(package_name, exported_callable_symbols)` pairs.
///
/// # Returns
/// Completed [`SemaModule`].
///
/// # Errors
/// Propagates semantic, arena, or interner errors.
pub fn resolve_ast_with_imports(
    module: AstModule,
    interner: &mut SymbolInterner,
    imports: &[(&str, &[&str])],
) -> RookResult<SemaModule> {
    resolve_ast_with_imports_and_version(module, interner, imports, RLanguageVersion::R4_6)
}

/// Resolves an [`AstModule`] with optional package `imports` gated against `lang_version`.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `imports` - Slice of `(package_name, exported_callable_symbols)` pairs.
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// Completed [`SemaModule`].
///
/// # Errors
/// Propagates semantic, standard-version (`E1005`), arena, or interner errors.
pub fn resolve_ast_with_imports_and_version(
    module: AstModule,
    interner: &mut SymbolInterner,
    imports: &[(&str, &[&str])],
    lang_version: RLanguageVersion,
) -> RookResult<SemaModule> {
    SemaBuilder::run_with_version(module, interner, imports, lang_version)
}

/// Convenience entrypoint resolving an [`AstModule`] directly with standard `base` builtins.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Completed [`SemaModule`].
///
/// # Errors
/// Propagates semantic, arena, or interner errors.
pub fn resolve_ast(module: AstModule, interner: &mut SymbolInterner) -> RookResult<SemaModule> {
    resolve_ast_for_version(module, interner, RLanguageVersion::R4_6)
}

/// Resolves an [`AstModule`] directly with standard `base` builtins gated against `lang_version`.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// Completed [`SemaModule`].
///
/// # Errors
/// Propagates semantic, standard-version (`E1005`), arena, or interner errors.
pub fn resolve_ast_for_version(
    module: AstModule,
    interner: &mut SymbolInterner,
    lang_version: RLanguageVersion,
) -> RookResult<SemaModule> {
    SemaBuilder::run_with_version(module, interner, &[], lang_version)
}

/// Formats a deterministic textual summary of `sema` suitable for `--emit-sema` and `FileCheck`.
///
/// # Arguments
/// * `sema` - Completed [`SemaModule`] to format.
/// * `interner` - [`SymbolInterner`] resolving symbol names.
///
/// # Returns
/// Deterministic multi-line summary string.
///
/// # Errors
/// Propagates invalid handle errors if `sema` was mutated inconsistently.
pub fn format_sema_summary(sema: &SemaModule, interner: &SymbolInterner) -> RookResult<String> {
    let lf = char::from(0x0A);
    let dq = char::from(0x22);
    let mut out = String::new();
    let global = sema.scopes.global_scope();
    let global_purity = sema.scopes.purity_of(global);
    let _ = write!(out, "sema_module global_purity={global_purity}{lf}");

    for scope in sema.scopes.scopes() {
        if matches!(scope.kind, ScopeKind::BasePackage) {
            continue;
        }
        if matches!(scope.kind, ScopeKind::Function { .. }) {
            let esc = sema
                .function_frame_escapes
                .get(&scope.id)
                .copied()
                .unwrap_or(FrameEscapeClass::StackDisciplined);
            let rec = sema
                .function_recursions
                .get(&scope.id)
                .copied()
                .unwrap_or_default();
            let _ = write!(
                out,
                "  scope {} kind={:?} purity={} escape={esc} recursion={rec} captures={} super_mutated={}{lf}",
                scope.id,
                scope.kind,
                scope.purity,
                scope.captured_upvalues.len(),
                scope.mutated_upvalues.len()
            );
        } else {
            let _ = write!(
                out,
                "  scope {} kind={:?} purity={} captures={} super_mutated={}{lf}",
                scope.id,
                scope.kind,
                scope.purity,
                scope.captured_upvalues.len(),
                scope.mutated_upvalues.len()
            );
        }
        for b in sema.scopes.bindings() {
            if b.scope == scope.id {
                let name = interner.resolve(b.name)?;
                let _ = write!(
                    out,
                    "    binding {} {dq}{name}{dq} origin={:?} cat={:?} captured={} super={} ty={}{lf}",
                    b.id, b.origin, b.category, b.is_captured, b.is_mutated_by_super_assign, b.ty
                );
            }
        }
    }

    for (&pid, &demand) in &sema.param_demands {
        let _ = write!(out, "  param {pid} demand={demand}{lf}");
    }
    for (&expr_id, repl) in &sema.replacements {
        let base_name = interner.resolve(repl.base_symbol)?;
        let _ = write!(
            out,
            "  replacement {expr_id} base={dq}{base_name}{dq} steps={} rhs_temp={} super={}{lf}",
            repl.steps.len(),
            repl.rhs_temp,
            repl.is_super
        );
    }
    for &stmt_id in &sema.ast.top_stmts {
        let expr_id = sema.ast.arena.stmt(stmt_id)?.expr;
        let (ty, eff) = sema.expr_type_and_effect(expr_id)?;
        let _ = write!(
            out,
            "  top_stmt {stmt_id} expr={expr_id} ty={ty} effect={eff}{lf}"
        );
    }
    Ok(out)
}
