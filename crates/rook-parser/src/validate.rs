// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x assignment target, native pipe (`|>`), and `_` placeholder validators.

use crate::cursor::ParsedExpr;
use rook_ast::{ArgLabel, AssignOp, AstArena, ExprKind};
use rook_core::{ExprId, RLanguageVersion, Span};
use rook_error::{RookError, RookResult};
use std::collections::BTreeSet;

/// Validates the target expression of an assignment (`<-`, `<<-`, `=`, `->`, `->>`, `:=`).
///
/// `AssignOp::ColonEq` (`:=`) accepts general expressions for `rlang` / `data.table` NSE idioms,
/// whereas standard R assignments require an identifier, string name, or recursive replacement
/// expression (`x[i]`, `x[[i]]`, `x$k`, `x@s`, or `f(target, ...)`).
///
/// # Arguments
/// * `arena` - [`AstArena`] owning `target_id`.
/// * `op` - [`AssignOp`] flavor.
/// * `target_id` - Syntactic target [`ExprId`].
///
/// # Returns
/// `Ok(())` if `target_id` is a valid assignment/replacement target.
///
/// # Errors
/// Returns [`RookError::ParserInvalidAssignmentTarget`] if `target_id` cannot be assigned to,
/// or [`RookError::Ir`] if `target_id` is out of bounds.
pub fn validate_assign_target(arena: &AstArena, op: AssignOp, target_id: ExprId) -> RookResult<()> {
    if op == AssignOp::ColonEq {
        return Ok(());
    }
    let node = arena.expr(target_id)?;
    if is_valid_replacement_target(arena, target_id)? {
        Ok(())
    } else {
        Err(RookError::ParserInvalidAssignmentTarget {
            reason: "target must be a symbol, string literal, or valid replacement call/subset",
            span: node.span,
        })
    }
}

/// Recursively checks whether `expr_id` is a valid R assignment or replacement target.
///
/// # Arguments
/// * `arena` - [`AstArena`] owning `expr_id`.
/// * `expr_id` - Candidate target [`ExprId`].
///
/// # Returns
/// `Ok(true)` if valid target, `Ok(false)` otherwise.
///
/// # Errors
/// Propagates invalid handle errors.
fn is_valid_replacement_target(arena: &AstArena, expr_id: ExprId) -> RookResult<bool> {
    let node = arena.expr(expr_id)?;
    match &node.kind {
        ExprKind::Ident { .. }
        | ExprKind::String(_)
        | ExprKind::Namespace { .. }
        | ExprKind::Ellipsis
        | ExprKind::DotDotN(_) => Ok(true),
        ExprKind::Member { base, .. } | ExprKind::Subset { base, .. } => {
            is_valid_replacement_target(arena, *base)
        }
        ExprKind::Call { callee, args } => {
            let callee_ok = is_valid_replacement_callee(arena, *callee)?;
            if !callee_ok {
                return Ok(false);
            }
            let Some(&first_arg_id) = args.first() else {
                return Ok(false);
            };
            let first_arg = arena.arg(first_arg_id)?;
            let Some(first_val) = first_arg.value else {
                return Ok(false);
            };
            is_valid_replacement_target(arena, first_val)
        }
        ExprKind::Null
        | ExprKind::Logical(_)
        | ExprKind::Integer(_)
        | ExprKind::Double(_)
        | ExprKind::ComplexImag(_)
        | ExprKind::NaComplex
        | ExprKind::NaCharacter
        | ExprKind::Placeholder
        | ExprKind::Unary { .. }
        | ExprKind::Binary { .. }
        | ExprKind::Pipe { .. }
        | ExprKind::Assign { .. }
        | ExprKind::Lambda { .. }
        | ExprKind::Block { .. }
        | ExprKind::If { .. }
        | ExprKind::While { .. }
        | ExprKind::Repeat { .. }
        | ExprKind::For { .. }
        | ExprKind::Break
        | ExprKind::Next => Ok(false),
    }
}

/// Checks whether `callee_id` can name a replacement function `f<-` (`Ident`, `String`, `Namespace`, `Member`).
///
/// # Arguments
/// * `arena` - [`AstArena`] owning `callee_id`.
/// * `callee_id` - Callee [`ExprId`].
///
/// # Returns
/// `Ok(true)` if `callee_id` is a valid replacement callee form.
///
/// # Errors
/// Propagates invalid handle errors.
fn is_valid_replacement_callee(arena: &AstArena, callee_id: ExprId) -> RookResult<bool> {
    let callee = arena.expr(callee_id)?;
    Ok(matches!(
        callee.kind,
        ExprKind::Ident { .. }
            | ExprKind::String(_)
            | ExprKind::Namespace { .. }
            | ExprKind::Member { .. }
    ))
}

/// Extracts the root `_` [`ExprId`] if `rhs_id` is an R 4.3-4.6 extraction chain (`_$a`, `_@s`,
/// `_[i]`, `_[[i]]`, `_$f(...)`) containing at least one `$`/`@`/`[`/`[[` step rooted at `_`.
///
/// # Arguments
/// * `arena` - [`AstArena`] owning `rhs_id`.
/// * `rhs_id` - Candidate pipe right-hand side [`ExprId`].
///
/// # Returns
/// `Some(placeholder_id)` when `rhs_id` is an extraction chain rooted at `_`, else `None`.
#[must_use]
fn extract_pipe_head_placeholder(arena: &AstArena, rhs_id: ExprId) -> Option<ExprId> {
    let mut cur = rhs_id;
    let mut saw_extraction = false;
    while let Some(node) = arena.expr_slice().get(cur.zero_index()) {
        match &node.kind {
            ExprKind::Member { base, .. } | ExprKind::Subset { base, .. } => {
                saw_extraction = true;
                cur = *base;
            }
            ExprKind::Call { callee, .. } => {
                cur = *callee;
            }
            ExprKind::Placeholder if saw_extraction => return Some(cur),
            ExprKind::Null
            | ExprKind::Logical(_)
            | ExprKind::Integer(_)
            | ExprKind::Double(_)
            | ExprKind::ComplexImag(_)
            | ExprKind::NaComplex
            | ExprKind::NaCharacter
            | ExprKind::String(_)
            | ExprKind::Ident { .. }
            | ExprKind::Ellipsis
            | ExprKind::DotDotN(_)
            | ExprKind::Placeholder
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Pipe { .. }
            | ExprKind::Assign { .. }
            | ExprKind::Namespace { .. }
            | ExprKind::Lambda { .. }
            | ExprKind::Block { .. }
            | ExprKind::If { .. }
            | ExprKind::While { .. }
            | ExprKind::Repeat { .. }
            | ExprKind::For { .. }
            | ExprKind::Break
            | ExprKind::Next => return None,
        }
    }
    None
}

/// Validates R 4.1-4.6 native pipe (`|>`) right-hand side call, `_` placeholder, and extraction rules.
///
/// Enforces:
/// 1. `rhs` must not be parenthesized.
/// 2. `rhs` must be either an extraction chain (`$`, `@`, `[`, `[[`) rooted at `_` (`x |> _$col`),
///    or an [`ExprKind::Call`] with at most one top-level named `_` argument (`a = _`).
///
/// # Arguments
/// * `arena` - [`AstArena`] owning `rhs`.
/// * `valid_placeholders` - Set where a validated `_` [`ExprId`] is registered.
/// * `rhs` - Parsed right-hand side of `|>`.
///
/// # Returns
/// `Ok(())` when `rhs` satisfies all R 4.1-4.6 native pipe invariants.
///
/// # Errors
/// Returns [`RookError::ParserUnexpectedToken`] on invalid RHS or invalid `_` usage,
/// or [`RookError::Ir`] on invalid handles.
pub fn validate_pipe_rhs(
    arena: &AstArena,
    valid_placeholders: &mut BTreeSet<ExprId>,
    rhs: ParsedExpr,
) -> RookResult<()> {
    validate_pipe_rhs_for_version(arena, valid_placeholders, rhs, RLanguageVersion::R4_6)
}

/// Validates R 4.1–4.6 native pipe (`|>`) right-hand side syntax gated against `lang_version`.
///
/// # Arguments
/// * `arena` - [`AstArena`] owning `rhs`.
/// * `valid_placeholders` - Set where a validated `_` [`ExprId`] is registered.
/// * `rhs` - Parsed right-hand side of `|>`.
/// * `lang_version` - Active [`RLanguageVersion`] (`R 4.1`..`R 4.6`).
///
/// # Returns
/// `Ok(())` when `rhs` satisfies all pipe invariants supported by `lang_version`.
///
/// # Errors
/// Returns [`RookError::ParserUnexpectedToken`] on invalid RHS or invalid `_` usage,
/// [`RookError::FeatureRequiresNewerRVersion`] when `_` (`R 4.2+`) or `_$...` (`R 4.3+`) exceeds `lang_version`,
/// or [`RookError::Ir`] on invalid handles.
pub fn validate_pipe_rhs_for_version(
    arena: &AstArena,
    valid_placeholders: &mut BTreeSet<ExprId>,
    rhs: ParsedExpr,
    lang_version: RLanguageVersion,
) -> RookResult<()> {
    let rhs_node = arena.expr(rhs.id)?;
    if rhs.parenthesized {
        return Err(RookError::ParserUnexpectedToken {
            found: "parenthesized expression".to_owned(),
            expected: "unparenthesized function call or '_' extraction on right-hand side of '|>'"
                .to_owned(),
            span: rhs_node.span,
        });
    }
    if let Some(head_ph) = extract_pipe_head_placeholder(arena, rhs.id) {
        if !lang_version.supports(RLanguageVersion::R4_3) {
            return Err(RookError::FeatureRequiresNewerRVersion {
                feature: "pipe placeholder extraction chain ('_$...', '_[...]', '_[[...]]', '_@...')",
                required: RLanguageVersion::R4_3,
                selected: lang_version,
                span: rhs_node.span,
            });
        }
        let _ = valid_placeholders.insert(head_ph);
        return Ok(());
    }
    let ExprKind::Call { args, .. } = &rhs_node.kind else {
        return Err(RookError::ParserUnexpectedToken {
            found: "non-call expression".to_owned(),
            expected: "function call or '_' extraction on right-hand side of '|>'".to_owned(),
            span: rhs_node.span,
        });
    };

    let mut matched_placeholder: Option<(ExprId, Span)> = None;
    for &arg_id in args {
        let arg = arena.arg(arg_id)?;
        let Some(val_id) = arg.value else {
            continue;
        };
        let val_node = arena.expr(val_id)?;
        if val_node.kind != ExprKind::Placeholder {
            continue;
        }
        if !matches!(
            arg.label,
            Some(ArgLabel::Ident { .. } | ArgLabel::String(_))
        ) {
            return Err(RookError::ParserUnexpectedToken {
                found: "'_'".to_owned(),
                expected: "named argument ('name = _') for pipe placeholder".to_owned(),
                span: val_node.span,
            });
        }
        if matched_placeholder.is_some() {
            return Err(RookError::ParserUnexpectedToken {
                found: "'_'".to_owned(),
                expected: "at most one '_' placeholder in '|>' right-hand side call".to_owned(),
                span: val_node.span,
            });
        }
        matched_placeholder = Some((val_id, val_node.span));
    }

    if let Some((ph_id, ph_span)) = matched_placeholder {
        if !lang_version.supports(RLanguageVersion::R4_2) {
            return Err(RookError::FeatureRequiresNewerRVersion {
                feature: "pipe placeholder '_'",
                required: RLanguageVersion::R4_2,
                selected: lang_version,
                span: ph_span,
            });
        }
        let _ = valid_placeholders.insert(ph_id);
    }
    Ok(())
}

/// Rejects any [`ExprKind::Placeholder`] allocated since `start_expr_idx` that was not
/// consumed by an enclosing `|>` right-hand side named argument.
///
/// # Arguments
/// * `arena` - [`AstArena`] to inspect.
/// * `valid_placeholders` - Set of legal `_` [`ExprId`] handles.
/// * `start_expr_idx` - Zero-based expression index marking the beginning of the statement.
///
/// # Returns
/// `Ok(())` when no stray `_` placeholder exists.
///
/// # Errors
/// Returns [`RookError::ParserUnexpectedToken`] pointing at the first stray `_`.
pub fn check_unconsumed_placeholders(
    arena: &AstArena,
    valid_placeholders: &BTreeSet<ExprId>,
    start_expr_idx: usize,
) -> RookResult<()> {
    for (idx, node) in arena.expr_slice().iter().enumerate().skip(start_expr_idx) {
        let expr_id = ExprId::from_zero_index(idx).unwrap_or(ExprId::MIN);
        if node.kind == ExprKind::Placeholder && !valid_placeholders.contains(&expr_id) {
            return Err(RookError::ParserUnexpectedToken {
                found: "'_'".to_owned(),
                expected: "valid expression ('_' is only allowed as a named '|>' RHS argument)"
                    .to_owned(),
                span: node.span,
            });
        }
    }
    Ok(())
}
