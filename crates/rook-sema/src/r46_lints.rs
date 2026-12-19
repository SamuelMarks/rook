// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 best-practice static analyzer and anti-pattern linter (`rook-sema::r46_lints`).
//!
//! Powers `rook check --strict-r46`, scanning a resolved [`crate::SemaModule`] in a single
//! arena-linear pass to flag legacy R hazards (`1:length(x)`, mutable `T`/`F`, `sapply`,
//! `stringsAsFactors = TRUE`, non-scalar logical conditions, `library()` namespace pollution,
//! and partial formal argument prefix matching).

use crate::analyzer::SemaModule;
use crate::lattice::ShapeState;
use crate::scope::SymbolResolution;
use core::fmt;
use rook_ast::{ArgLabel, AssignOp, BinaryOp, ExprKind, ParamName};
use rook_core::{ArgId, BytePos, ExprId, ParamId, RLanguageVersion, RLogical, Span};
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;

/// Strongly-typed R 4.6 best-practice lint rule category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum R46BestPracticeRule {
    /// `1:length(x)` / `1:nrow(x)` / `1:ncol(x)` evaluates to `c(1L, 0L)` on empty inputs.
    ColonLengthHazard,
    /// Reliance on or assignment to mutable `T` / `F` bindings instead of reserved `TRUE` / `FALSE`.
    MutableTrueFalseSymbol,
    /// Type-unstable `sapply(...)` call instead of `vapply(..., FUN.VALUE = ...)`.
    TypeUnstableSapply,
    /// Legacy `stringsAsFactors = TRUE` flag in `data.frame` / `read.csv` / `read.table`.
    LegacyStringsAsFactors,
    /// Non-scalar (`length == 0` or `length > 1`) expression used in `if`, `while`, `&&`, or `||`.
    ImplicitVectorLogicalGuard,
    /// Global search-path attachment via `library()` / `require()` instead of R 4.5+ `use()` or `pkg::fn`.
    NamespacePollutionLibrary,
    /// Call-site named argument relying on partial prefix matching against a known closure's formals.
    PartialMatchHazard,
}

impl R46BestPracticeRule {
    /// Returns the canonical diagnostic rule identifier string.
    ///
    /// # Returns
    /// Static rule code name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ColonLengthHazard => "ColonLengthHazard",
            Self::MutableTrueFalseSymbol => "MutableTrueFalseSymbol",
            Self::TypeUnstableSapply => "TypeUnstableSapply",
            Self::LegacyStringsAsFactors => "LegacyStringsAsFactors",
            Self::ImplicitVectorLogicalGuard => "ImplicitVectorLogicalGuard",
            Self::NamespacePollutionLibrary => "NamespacePollutionLibrary",
            Self::PartialMatchHazard => "PartialMatchHazard",
        }
    }
}

impl fmt::Display for R46BestPracticeRule {
    /// Formats [`R46BestPracticeRule`] as its canonical identifier.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Actionable static R 4.6 best-practice violation emitted by [`check_r46_best_practices`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct R46LintDiagnostic {
    /// Triggered [`R46BestPracticeRule`].
    pub rule: R46BestPracticeRule,
    /// Human-readable explanation and modern R 4.6 replacement guidance.
    pub message: String,
    /// Primary source [`Span`] of the flagged expression.
    pub span: Span,
}

impl R46LintDiagnostic {
    /// Converts this lint finding into a unified [`RookError::StrictR46AntiPattern`] (`E1003`).
    ///
    /// # Returns
    /// [`RookError::StrictR46AntiPattern`] preserving `rule`, `message`, and `span`.
    #[must_use]
    pub fn into_rook_error(self) -> RookError {
        RookError::StrictR46AntiPattern {
            rule: self.rule.as_str(),
            message: self.message,
            span: self.span,
        }
    }
}

/// Scans `sema` for all seven [`R46BestPracticeRule`] anti-patterns in deterministic source order.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`] populated during parsing and semantic analysis.
///
/// # Returns
/// Ordered vector of [`R46LintDiagnostic`] findings (empty when compliant).
#[must_use]
pub fn check_r46_best_practices(
    sema: &SemaModule,
    interner: &SymbolInterner,
) -> Vec<R46LintDiagnostic> {
    let mut out = Vec::new();
    for (idx, node) in sema.ast.arena.expr_slice().iter().enumerate() {
        let expr_id = ExprId::from_zero_index(idx).unwrap_or(ExprId::MIN);
        match &node.kind {
            ExprKind::Ident { sym, .. } => {
                let name = interner.resolve(*sym).unwrap_or("");
                if matches!(name, "T" | "F")
                    && matches!(
                        sema.symbol_resolutions.get(&expr_id),
                        Some(SymbolResolution::UnboundDynamic(_))
                    )
                {
                    let replacement = if name == "T" { "TRUE" } else { "FALSE" };
                    out.push(R46LintDiagnostic {
                        rule: R46BestPracticeRule::MutableTrueFalseSymbol,
                        message: format!(
                            "use reserved literal `{replacement}` instead of mutable symbol `{name}`"
                        ),
                        span: node.span,
                    });
                }
            }
            ExprKind::Assign { op, lhs, rhs } => {
                check_assign_tf(sema, interner, *op, *lhs, *rhs, node.span, &mut out);
            }
            ExprKind::Binary { op, lhs, rhs } => {
                check_binary_r46(sema, interner, *op, *lhs, *rhs, node.span, &mut out);
            }
            ExprKind::If { cond, .. } | ExprKind::While { cond, .. } => {
                check_scalar_guard(sema, *cond, node.span, &mut out);
            }
            ExprKind::Call { callee, args } => {
                check_call_r46(sema, interner, *callee, args, node.span, &mut out);
            }
            ExprKind::Null
            | ExprKind::Logical(_)
            | ExprKind::Integer(_)
            | ExprKind::Double(_)
            | ExprKind::ComplexImag(_)
            | ExprKind::NaComplex
            | ExprKind::NaCharacter
            | ExprKind::String(_)
            | ExprKind::Ellipsis
            | ExprKind::DotDotN(_)
            | ExprKind::Placeholder
            | ExprKind::Pipe { .. }
            | ExprKind::Unary { .. }
            | ExprKind::Namespace { .. }
            | ExprKind::Member { .. }
            | ExprKind::Subset { .. }
            | ExprKind::Lambda { .. }
            | ExprKind::Block { .. }
            | ExprKind::Repeat { .. }
            | ExprKind::For { .. }
            | ExprKind::Break
            | ExprKind::Next => {}
        }
    }
    out
}

/// Scans `sema` for [`R46BestPracticeRule`] anti-patterns gated on `lang_version == RLanguageVersion::R4_6`.
///
/// Under `R 4.0`–`R 4.5` target standards, R 4.6 best-practice lint advisories are suppressed.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`] populated during parsing and semantic analysis.
/// * `lang_version` - Active [`RLanguageVersion`].
///
/// # Returns
/// Ordered vector of [`R46LintDiagnostic`] findings when `lang_version >= RLanguageVersion::R4_6`,
/// or an empty vector for `R 4.0`–`R 4.5`.
#[must_use]
pub fn check_r46_best_practices_for_version(
    sema: &SemaModule,
    interner: &SymbolInterner,
    lang_version: RLanguageVersion,
) -> Vec<R46LintDiagnostic> {
    if lang_version.supports(RLanguageVersion::R4_6) {
        check_r46_best_practices(sema, interner)
    } else {
        Vec::new()
    }
}

/// Enforces `--strict-r46` static lint checks, rejecting `--strict-r46` when `lang_version < RLanguageVersion::R4_6`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`].
/// * `lang_version` - Selected [`RLanguageVersion`].
///
/// # Returns
/// `Ok(())` when `lang_version == RLanguageVersion::R4_6` and zero anti-patterns were found.
///
/// # Errors
/// Returns [`RookError::FeatureRequiresNewerRVersion`] (`E1005`) if `lang_version < RLanguageVersion::R4_6`,
/// or [`RookError::StrictR46AntiPattern`] (`E1003`) on the first detected anti-pattern.
pub fn enforce_strict_r46_for_version(
    sema: &SemaModule,
    interner: &SymbolInterner,
    lang_version: RLanguageVersion,
) -> RookResult<()> {
    if !lang_version.supports(RLanguageVersion::R4_6) {
        let span = sema
            .ast
            .tokens
            .first()
            .map_or_else(|| Span::point(sema.ast.file, BytePos::ZERO), |tok| tok.span);
        return Err(RookError::FeatureRequiresNewerRVersion {
            feature: "'--strict-r46' R 4.6 static lint advisories",
            required: RLanguageVersion::R4_6,
            selected: lang_version,
            span,
        });
    }
    let mut lints = check_r46_best_practices(sema, interner).into_iter();
    if let Some(first_lint) = lints.next() {
        return Err(first_lint.into_rook_error());
    }
    Ok(())
}

/// Flags assignments targeting `T` or `F` (`T <- ...`, `... -> F`).
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`].
/// * `op` - [`AssignOp`].
/// * `lhs` - Left operand [`ExprId`].
/// * `rhs` - Right operand [`ExprId`].
/// * `span` - Assignment [`Span`].
/// * `out` - Diagnostic accumulator.
fn check_assign_tf(
    sema: &SemaModule,
    interner: &SymbolInterner,
    op: AssignOp,
    lhs: ExprId,
    rhs: ExprId,
    span: Span,
    out: &mut Vec<R46LintDiagnostic>,
) {
    let target = if op.is_rightward() { rhs } else { lhs };
    if let Some(ExprKind::Ident { sym, .. }) = sema
        .ast
        .arena
        .expr_slice()
        .get(target.zero_index())
        .map(|n| &n.kind)
    {
        let name = interner.resolve(*sym).unwrap_or("");
        if matches!(name, "T" | "F") {
            out.push(R46LintDiagnostic {
                rule: R46BestPracticeRule::MutableTrueFalseSymbol,
                message: format!("do not shadow or mutate `{name}`; use distinct variable names"),
                span,
            });
        }
    }
}

/// Checks `1:length(x)` / `1:nrow(x)` / `1:ncol(x)` and non-scalar `&&` / `||` operands.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`].
/// * `op` - [`BinaryOp`].
/// * `lhs` - Left operand [`ExprId`].
/// * `rhs` - Right operand [`ExprId`].
/// * `span` - Binary expression [`Span`].
/// * `out` - Diagnostic accumulator.
fn check_binary_r46(
    sema: &SemaModule,
    interner: &SymbolInterner,
    op: BinaryOp,
    lhs: ExprId,
    rhs: ExprId,
    span: Span,
    out: &mut Vec<R46LintDiagnostic>,
) {
    if op == BinaryOp::Seq && is_literal_one(sema, lhs) {
        if let Some(ExprKind::Call { callee, .. }) = sema
            .ast
            .arena
            .expr_slice()
            .get(rhs.zero_index())
            .map(|n| &n.kind)
            && let Some(ExprKind::Ident { sym, .. }) = sema
                .ast
                .arena
                .expr_slice()
                .get(callee.zero_index())
                .map(|n| &n.kind)
        {
            let fn_name = interner.resolve(*sym).unwrap_or("");
            if matches!(fn_name, "length" | "nrow" | "ncol") {
                let fix = if fn_name == "length" {
                    "seq_along(x)"
                } else {
                    "seq_len(...)"
                };
                out.push(R46LintDiagnostic {
                    rule: R46BestPracticeRule::ColonLengthHazard,
                    message: format!(
                        "`1:{fn_name}(...)` produces `c(1L, 0L)` when empty; use `{fix}`"
                    ),
                    span,
                });
            }
        }
    } else if matches!(op, BinaryOp::LogicAnd | BinaryOp::LogicOr) {
        check_scalar_guard(sema, lhs, span, out);
        check_scalar_guard(sema, rhs, span, out);
    }
}

/// Returns `true` when `expr_id` is literal `1L` or `1` / `1.0`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `expr_id` - Candidate [`ExprId`].
///
/// # Returns
/// `true` if `expr_id` is numeric literal `1`.
#[must_use]
fn is_literal_one(sema: &SemaModule, expr_id: ExprId) -> bool {
    match sema
        .ast
        .arena
        .expr_slice()
        .get(expr_id.zero_index())
        .map(|n| &n.kind)
    {
        Some(ExprKind::Integer(i)) => i.to_finite_i32() == Some(1),
        Some(ExprKind::Double(d)) => !d.is_na_or_nan() && (d.to_f64() - 1.0).abs() == 0.0,
        _ => false,
    }
}

/// Checks whether `cond_id` is statically proven to have `KnownLen(n)` with `n != 1`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `cond_id` - Condition [`ExprId`].
/// * `fallback_span` - Enclosing statement [`Span`] fallback.
/// * `out` - Diagnostic accumulator.
fn check_scalar_guard(
    sema: &SemaModule,
    cond_id: ExprId,
    fallback_span: Span,
    out: &mut Vec<R46LintDiagnostic>,
) {
    if let Some(ShapeState::KnownLen(ext)) = sema.expr_type(cond_id).ok().map(|t| &t.shape)
        && ext.raw() != 1
    {
        let span = sema
            .ast
            .arena
            .expr_slice()
            .get(cond_id.zero_index())
            .map_or(fallback_span, |n| n.span);
        out.push(R46LintDiagnostic {
            rule: R46BestPracticeRule::ImplicitVectorLogicalGuard,
            message: format!(
                "R 4.6 requires `logical(1)` condition, found static length {}",
                ext.raw()
            ),
            span,
        });
    }
}

/// Checks call-site R 4.6 anti-patterns (`sapply`, `stringsAsFactors = TRUE`, `library`/`require`,
/// and partial argument prefix matching).
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`].
/// * `callee` - Callee [`ExprId`].
/// * `args` - Call [`ArgId`] slice.
/// * `span` - Call [`Span`].
/// * `out` - Diagnostic accumulator.
fn check_call_r46(
    sema: &SemaModule,
    interner: &SymbolInterner,
    callee: ExprId,
    args: &[ArgId],
    span: Span,
    out: &mut Vec<R46LintDiagnostic>,
) {
    if let Some(ExprKind::Ident { sym, .. }) = sema
        .ast
        .arena
        .expr_slice()
        .get(callee.zero_index())
        .map(|n| &n.kind)
    {
        let name = interner.resolve(*sym).unwrap_or("");
        if name == "sapply" {
            out.push(R46LintDiagnostic {
                rule: R46BestPracticeRule::TypeUnstableSapply,
                message: "prefer type-checked `vapply(X, FUN, FUN.VALUE)` over `sapply`".to_owned(),
                span,
            });
        } else if matches!(name, "library" | "require") {
            out.push(R46LintDiagnostic {
                rule: R46BestPracticeRule::NamespacePollutionLibrary,
                message: format!(
                    "prefer R 4.5+ `use(\"pkg\", c(...))` or explicit `pkg::fn` over `{name}()`"
                ),
                span,
            });
        } else if matches!(name, "data.frame" | "read.csv" | "read.table") {
            check_strings_as_factors_arg(sema, interner, args, out);
        }
    }

    if let Some(SymbolResolution::Exact(bid)) = sema.symbol_resolutions.get(&callee)
        && let Some(params) = sema
            .scopes
            .bindings()
            .get(bid.zero_index())
            .and_then(|b| b.known_lambda_scope)
            .and_then(|fn_scope| sema.function_params.get(&fn_scope))
    {
        check_partial_arg_matches(sema, interner, params, args, out);
    }
}

/// Flags `stringsAsFactors = TRUE` in tabular constructors/readers.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`].
/// * `args` - Call [`ArgId`]s.
/// * `out` - Diagnostic accumulator.
fn check_strings_as_factors_arg(
    sema: &SemaModule,
    interner: &SymbolInterner,
    args: &[ArgId],
    out: &mut Vec<R46LintDiagnostic>,
) {
    for arg in args.iter().filter_map(|&aid| sema.ast.arena.arg(aid).ok()) {
        if let Some(ArgLabel::Ident { sym, .. } | ArgLabel::String(sym)) = arg.label
            && interner.resolve(sym).unwrap_or("") == "stringsAsFactors"
            && arg
                .value
                .and_then(|veid| sema.ast.arena.expr_slice().get(veid.zero_index()))
                .is_some_and(|n| n.kind == ExprKind::Logical(RLogical::True))
        {
            out.push(R46LintDiagnostic {
                rule: R46BestPracticeRule::LegacyStringsAsFactors,
                message: "keep R 4.x default `stringsAsFactors = FALSE`; use explicit `factor()`"
                    .to_owned(),
                span: arg.span,
            });
        }
    }
}

/// Flags named call-site arguments that partially prefix-match a formal parameter before `...`.
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`].
/// * `params` - Target function's [`ParamId`] slice.
/// * `args` - Call [`ArgId`] slice.
/// * `out` - Diagnostic accumulator.
fn check_partial_arg_matches(
    sema: &SemaModule,
    interner: &SymbolInterner,
    params: &[ParamId],
    args: &[ArgId],
    out: &mut Vec<R46LintDiagnostic>,
) {
    let mut all_names: Vec<&str> = Vec::with_capacity(params.len());
    let mut prefix_candidates: Vec<&str> = Vec::new();
    let mut saw_dots = false;
    for pnode in params
        .iter()
        .filter_map(|&pid| sema.ast.arena.param(pid).ok())
    {
        match pnode.name {
            ParamName::Named { sym, .. } => {
                let pname = interner.resolve(sym).unwrap_or("");
                all_names.push(pname);
                if !saw_dots {
                    prefix_candidates.push(pname);
                }
            }
            ParamName::Ellipsis => saw_dots = true,
            ParamName::DotDotN(_) => {}
        }
    }

    for arg in args.iter().filter_map(|&aid| sema.ast.arena.arg(aid).ok()) {
        let Some(ArgLabel::Ident { sym, .. } | ArgLabel::String(sym)) = arg.label else {
            continue;
        };
        let label = interner.resolve(sym).unwrap_or("");
        if all_names.contains(&label) {
            continue;
        }
        let mut matches = prefix_candidates
            .iter()
            .copied()
            .filter(|p| p.starts_with(label));
        if let Some(matched) = matches.next()
            && matches.next().is_none()
        {
            out.push(R46LintDiagnostic {
                rule: R46BestPracticeRule::PartialMatchHazard,
                message: format!(
                    "partial argument match of `{label}` to `{matched}`; spell out `{matched} =`"
                ),
                span: arg.span,
            });
        }
    }
}
