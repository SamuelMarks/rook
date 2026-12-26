// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Precedence-guided minimal-parenthesis canonical R 4.x unparser (`rook-unparser::canonical`).

use crate::quote::{write_double_literal, write_ident, write_string_literal};
use core::fmt::Write as _;
use rook_ast::{
    ArgLabel, AssignOp, Associativity, AstArena, AstModule, BinaryOp, ExprKind, LambdaFlavor,
    MemberField, MemberKind, ParamName, SubsetKind, UnaryOp,
};
use rook_core::{ArgId, ExprId, ParamId, StmtId};
use rook_error::RookResult;
use rook_lexer::escape::{BACKSLASH_BYTE, LF_BYTE};
use rook_source::SymbolInterner;

/// Contextual precedence and layout constraints passed down during canonical unparsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UnparseCtx {
    /// Minimum intrinsic precedence tier allowed without enclosing parentheses.
    min_tier: u8,
    /// Whether unparenthesized `AssignOp::Eq` (`=`) is permitted at this position.
    allow_eq: bool,
    /// Whether an operator follows on the right of this expression without an intervening delimiter.
    has_right_sibling: bool,
    /// Current 2-space indentation level for braced `{ ... }` blocks.
    indent: usize,
}

impl UnparseCtx {
    /// Root statement context at `indent` (`min_tier = 0`, `allow_eq = true`, no right sibling).
    ///
    /// # Arguments
    /// * `indent` - Current block indentation depth.
    ///
    /// # Returns
    /// Statement-root [`UnparseCtx`].
    #[must_use]
    const fn stmt_root(indent: usize) -> Self {
        Self {
            min_tier: 0,
            allow_eq: true,
            has_right_sibling: false,
            indent,
        }
    }

    /// Delimited value context inside `if (...)`, `while (...)`, `for (... in ...)`, args, and defaults.
    ///
    /// # Arguments
    /// * `indent` - Current block indentation depth.
    ///
    /// # Returns
    /// Delimited expression [`UnparseCtx`] disallowing bare `=`.
    #[must_use]
    const fn delimited_no_eq(indent: usize) -> Self {
        Self {
            min_tier: 0,
            allow_eq: false,
            has_right_sibling: false,
            indent,
        }
    }
}

/// Formats `module` into canonical, minimal-parenthesis R 4.x source code.
///
/// # Arguments
/// * `module` - [`AstModule`] to format.
/// * `interner` - [`SymbolInterner`] resolving identifiers, strings, and `%...%` operators.
///
/// # Returns
/// Canonical UTF-8 R source text ending with line feed (`0x0A`) when non-empty.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] if `module` contains an out-of-bounds arena handle.
pub fn unparse_canonical(module: &AstModule, interner: &SymbolInterner) -> RookResult<String> {
    let mut out = String::new();
    let lf = char::from(LF_BYTE);
    for &stmt_id in &module.top_stmts {
        let stmt = module.arena.stmt(stmt_id)?;
        write_expr(
            &module.arena,
            interner,
            stmt.expr,
            UnparseCtx::stmt_root(0),
            &mut out,
        )?;
        out.push(lf);
    }
    Ok(out)
}

/// Returns the intrinsic precedence tier (`0..=19`) of `kind`.
///
/// # Arguments
/// * `kind` - [`ExprKind`] to classify.
///
/// # Returns
/// Precedence tier (`19` for atoms/blocks, `1..=18` for operators, `0` for control/lambdas).
#[must_use]
const fn intrinsic_tier(kind: &ExprKind) -> u8 {
    match kind {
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
        | ExprKind::Block { .. }
        | ExprKind::Break
        | ExprKind::Next => 19,
        ExprKind::Namespace { .. } => 18,
        ExprKind::Member { .. } => 17,
        ExprKind::Call { .. } | ExprKind::Subset { .. } => 16,
        ExprKind::Binary { op, .. } => op.tier(),
        ExprKind::Pipe { .. } => 12,
        ExprKind::Unary { op, .. } => op.tier(),
        ExprKind::Assign { op, .. } => op.tier(),
        ExprKind::Lambda { .. }
        | ExprKind::If { .. }
        | ExprKind::While { .. }
        | ExprKind::Repeat { .. }
        | ExprKind::For { .. } => 0,
    }
}

/// Determines whether `kind` requires enclosing `(...)` under `ctx`.
///
/// # Arguments
/// * `kind` - Candidate [`ExprKind`].
/// * `ctx` - Surrounding [`UnparseCtx`].
///
/// # Returns
/// `true` if omitting parentheses would alter parse precedence or grammar validity.
#[must_use]
const fn needs_parens(kind: &ExprKind, ctx: UnparseCtx) -> bool {
    if matches!(
        kind,
        ExprKind::Assign {
            op: AssignOp::Eq,
            ..
        }
    ) && !ctx.allow_eq
    {
        return true;
    }
    let tier = intrinsic_tier(kind);
    if tier == 0 {
        return ctx.has_right_sibling || ctx.min_tier > 0;
    }
    tier < ctx.min_tier
}

/// Checks whether `expr_id`'s unparenthesized right tail ends with an `if` lacking an `else` branch.
///
/// Used to parenthesize `then_branch` in `if (c1) (if (c2) a) else b` so outer `else` is not stolen.
///
/// # Arguments
/// * `arena` - [`AstArena`] owning `expr_id`.
/// * `expr_id` - Candidate expression handle.
///
/// # Returns
/// `Ok(true)` if an unclosed `if` sits on the unparenthesized right edge of `expr_id`.
///
/// # Errors
/// Propagates invalid handle errors.
fn ends_with_unclosed_if(arena: &AstArena, expr_id: ExprId) -> RookResult<bool> {
    let node = arena.expr(expr_id)?;
    match &node.kind {
        ExprKind::If {
            else_branch: None, ..
        } => Ok(true),
        ExprKind::If {
            else_branch: Some(eb),
            ..
        } => ends_with_unclosed_if(arena, *eb),
        ExprKind::While { body, .. }
        | ExprKind::Repeat { body }
        | ExprKind::For { body, .. }
        | ExprKind::Lambda { body, .. } => ends_with_unclosed_if(arena, *body),
        ExprKind::Assign { op, rhs, .. } if !op.is_rightward() => {
            ends_with_unclosed_if(arena, *rhs)
        }
        ExprKind::Assign { .. }
        | ExprKind::Null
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
        | ExprKind::Namespace { .. }
        | ExprKind::Member { .. }
        | ExprKind::Call { .. }
        | ExprKind::Subset { .. }
        | ExprKind::Block { .. }
        | ExprKind::Break
        | ExprKind::Next => Ok(false),
    }
}

/// Recursively writes `expr_id` to `out`, inserting minimal grouping parentheses when required.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `expr_id` - Expression handle.
/// * `ctx` - Precedence and layout context.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_expr(
    arena: &AstArena,
    interner: &SymbolInterner,
    expr_id: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    let node = arena.expr(expr_id)?;
    if needs_parens(&node.kind, ctx) {
        out.push('(');
        write_expr_unwrapped(
            arena,
            interner,
            &node.kind,
            UnparseCtx::stmt_root(ctx.indent),
            out,
        )?;
        out.push(')');
        return Ok(());
    }
    write_expr_unwrapped(arena, interner, &node.kind, ctx, out)
}

/// Exhaustively formats all 27 [`ExprKind`] variants without outer grouping parentheses.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `kind` - [`ExprKind`] reference.
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_expr_unwrapped(
    arena: &AstArena,
    interner: &SymbolInterner,
    kind: &ExprKind,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    match kind {
        ExprKind::Null => out.push_str("NULL"),
        ExprKind::Logical(v) => {
            let _ = write!(out, "{v}");
        }
        ExprKind::Integer(v) => {
            let _ = write!(out, "{v}");
        }
        ExprKind::Double(v) => write_double_literal(*v, out),
        ExprKind::ComplexImag(v) => {
            let _ = write!(out, "{}i", v.to_f64());
        }
        ExprKind::NaComplex => out.push_str("NA_complex_"),
        ExprKind::NaCharacter => out.push_str("NA_character_"),
        ExprKind::String(sym) => write_string_literal(interner.resolve(*sym).unwrap_or(""), out),
        ExprKind::Ident { sym, backticked } => {
            write_ident(interner.resolve(*sym).unwrap_or(""), *backticked, out);
        }
        ExprKind::Ellipsis => out.push_str("..."),
        ExprKind::DotDotN(n) => {
            let _ = write!(out, "..{n}");
        }
        ExprKind::Placeholder => out.push('_'),
        ExprKind::Break => out.push_str("break"),
        ExprKind::Next => out.push_str("next"),
        ExprKind::Unary { op, operand } => write_unary(arena, interner, *op, *operand, ctx, out)?,
        ExprKind::Binary { op, lhs, rhs } => {
            write_binary((arena, interner), *op, *lhs, *rhs, ctx, out)?;
        }
        ExprKind::Pipe { lhs, rhs } => write_pipe(arena, interner, *lhs, *rhs, ctx, out)?,
        ExprKind::Assign { op, lhs, rhs } => {
            write_assign((arena, interner), *op, *lhs, *rhs, ctx, out)?;
        }
        ExprKind::Namespace {
            pkg,
            internal,
            member,
        } => write_namespace(interner, *pkg, *internal, *member, out),
        ExprKind::Member { base, kind, field } => {
            write_member((arena, interner), *base, *kind, *field, ctx.indent, out)?;
        }
        ExprKind::Call { callee, args } => {
            write_call_or_subset(
                (arena, interner),
                *callee,
                args,
                ("(", ")"),
                ctx.indent,
                out,
            )?;
        }
        ExprKind::Subset { base, kind, args } => {
            let delims = match kind {
                SubsetKind::Single => ("[", "]"),
                SubsetKind::Double => ("[[", "]]"),
            };
            write_call_or_subset((arena, interner), *base, args, delims, ctx.indent, out)?;
        }
        ExprKind::Lambda {
            flavor,
            params,
            body,
        } => write_lambda((arena, interner), *flavor, params, *body, ctx, out)?,
        ExprKind::Block { stmts } => write_block(arena, interner, stmts, ctx.indent, out)?,
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => write_if(
            (arena, interner),
            *cond,
            *then_branch,
            *else_branch,
            ctx,
            out,
        )?,
        ExprKind::While { cond, body } => write_while(arena, interner, *cond, *body, ctx, out)?,
        ExprKind::Repeat { body } => write_repeat(arena, interner, *body, ctx, out)?,
        ExprKind::For { var, iter, body } => {
            write_for((arena, interner), *var, *iter, *body, ctx, out)?;
        }
    }
    Ok(())
}

/// Writes `pkg::member` or `pkg:::member`.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `pkg` - Package selector.
/// * `internal` - `true` for `:::`.
/// * `member` - Member selector.
/// * `out` - Destination buffer.
fn write_namespace(
    interner: &SymbolInterner,
    pkg: MemberField,
    internal: bool,
    member: MemberField,
    out: &mut String,
) {
    write_member_field(interner, pkg, out);
    out.push_str(if internal { ":::" } else { "::" });
    write_member_field(interner, member, out);
}

/// Writes `base$field` or `base@field`.
///
/// # Arguments
/// * `env` - `(arena, interner)` AST arena and symbol interner.
/// * `base` - Receiver [`ExprId`].
/// * `kind` - `$` vs `@` flavor.
/// * `field` - [`MemberField`] selector.
/// * `indent` - Current indentation level.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_member(
    env: (&AstArena, &SymbolInterner),
    base: ExprId,
    kind: MemberKind,
    field: MemberField,
    indent: usize,
    out: &mut String,
) -> RookResult<()> {
    let (arena, interner) = env;
    let base_ctx = UnparseCtx {
        min_tier: 16,
        allow_eq: false,
        has_right_sibling: true,
        indent,
    };
    write_expr(arena, interner, base, base_ctx, out)?;
    out.push_str(kind.as_str());
    write_member_field(interner, field, out);
    Ok(())
}

/// Writes `lhs |> rhs`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `lhs` - Left [`ExprId`].
/// * `rhs` - Right [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_pipe(
    arena: &AstArena,
    interner: &SymbolInterner,
    lhs: ExprId,
    rhs: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    let lhs_ctx = UnparseCtx {
        min_tier: 12,
        allow_eq: false,
        has_right_sibling: true,
        indent: ctx.indent,
    };
    let rhs_ctx = UnparseCtx {
        min_tier: 13,
        allow_eq: false,
        has_right_sibling: ctx.has_right_sibling,
        indent: ctx.indent,
    };
    write_expr(arena, interner, lhs, lhs_ctx, out)?;
    out.push_str(" |> ");
    write_expr(arena, interner, rhs, rhs_ctx, out)
}

/// Writes a prefix unary expression (`+x`, `-x`, `!x`, `~x`, `?x`).
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `op` - [`UnaryOp`].
/// * `operand` - Operand [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_unary(
    arena: &AstArena,
    interner: &SymbolInterner,
    op: UnaryOp,
    operand: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    out.push_str(op.as_str());
    let child_ctx = UnparseCtx {
        min_tier: op.tier().saturating_add(1),
        allow_eq: false,
        has_right_sibling: ctx.has_right_sibling,
        indent: ctx.indent,
    };
    write_expr(arena, interner, operand, child_ctx, out)
}

/// Writes a binary infix expression (`lhs <op> rhs`) with minimal associativity-aware parentheses.
///
/// # Arguments
/// * `env` - `(arena, interner)` AST arena and symbol interner.
/// * `op` - [`BinaryOp`].
/// * `lhs` - Left [`ExprId`].
/// * `rhs` - Right [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_binary(
    env: (&AstArena, &SymbolInterner),
    op: BinaryOp,
    lhs: ExprId,
    rhs: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    let (arena, interner) = env;
    let t = op.tier();
    let (lhs_min, rhs_min) = match op.associativity() {
        Associativity::Left => (t, t.saturating_add(1)),
        Associativity::Right => (t.saturating_add(1), t),
        Associativity::NonAssoc => (t.saturating_add(1), t.saturating_add(1)),
    };
    let lhs_ctx = UnparseCtx {
        min_tier: lhs_min,
        allow_eq: false,
        has_right_sibling: true,
        indent: ctx.indent,
    };
    let rhs_ctx = UnparseCtx {
        min_tier: rhs_min,
        allow_eq: false,
        has_right_sibling: ctx.has_right_sibling,
        indent: ctx.indent,
    };
    write_expr(arena, interner, lhs, lhs_ctx, out)?;
    let sep = if op == BinaryOp::Seq { "" } else { " " };
    let _ = write!(out, "{sep}{}{sep}", op.as_str(interner));
    write_expr(arena, interner, rhs, rhs_ctx, out)
}

/// Writes an assignment expression (`<-`, `:=`, `<<-`, `=`, `->`, `->>`), allowing unparenthesized
/// right-hand lambdas/conditionals on leftward assignments (`f <- function(x) x + 1`).
///
/// # Arguments
/// * `env` - `(arena, interner)` AST arena and symbol interner.
/// * `op` - [`AssignOp`].
/// * `lhs` - Left [`ExprId`].
/// * `rhs` - Right [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_assign(
    env: (&AstArena, &SymbolInterner),
    op: AssignOp,
    lhs: ExprId,
    rhs: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    let (arena, interner) = env;
    let t = op.tier();
    let rhs_node = arena.expr(rhs)?;
    let rhs_is_control_or_lambda = intrinsic_tier(&rhs_node.kind) == 0;
    let (lhs_min, rhs_min) = if op.is_rightward() {
        (t, t.saturating_add(1))
    } else if rhs_is_control_or_lambda {
        (t.saturating_add(1), 0)
    } else {
        (t.saturating_add(1), t)
    };
    let lhs_ctx = UnparseCtx {
        min_tier: lhs_min,
        allow_eq: false,
        has_right_sibling: true,
        indent: ctx.indent,
    };
    let rhs_ctx = UnparseCtx {
        min_tier: rhs_min,
        allow_eq: op == AssignOp::Eq,
        has_right_sibling: ctx.has_right_sibling,
        indent: ctx.indent,
    };
    write_expr(arena, interner, lhs, lhs_ctx, out)?;
    let _ = write!(out, " {} ", op.as_str());
    write_expr(arena, interner, rhs, rhs_ctx, out)
}

/// Writes `receiver(args...)`, `receiver[args...]`, or `receiver[[args...]]`.
///
/// # Arguments
/// * `env` - `(arena, interner)` AST arena and symbol interner.
/// * `receiver` - Callee or subsetted base [`ExprId`].
/// * `args` - Slice of [`ArgId`] slots.
/// * `delims` - Opening and closing delimiter pair.
/// * `indent` - Current indentation level.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_call_or_subset(
    env: (&AstArena, &SymbolInterner),
    receiver: ExprId,
    args: &[ArgId],
    delims: (&str, &str),
    indent: usize,
    out: &mut String,
) -> RookResult<()> {
    let (arena, interner) = env;
    let recv_ctx = UnparseCtx {
        min_tier: 16,
        allow_eq: false,
        has_right_sibling: true,
        indent,
    };
    write_expr(arena, interner, receiver, recv_ctx, out)?;
    out.push_str(delims.0);
    for (idx, &arg_id) in args.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let arg = arena.arg(arg_id)?;
        if let Some(lbl) = arg.label {
            write_arg_label(interner, lbl, out);
            if arg.value.is_some() {
                out.push_str(" = ");
            } else {
                out.push_str(" =");
            }
        }
        if let Some(val_id) = arg.value {
            write_expr(
                arena,
                interner,
                val_id,
                UnparseCtx::delimited_no_eq(indent),
                out,
            )?;
        }
    }
    out.push_str(delims.1);
    Ok(())
}

/// Writes `function(params) body` or `\(params) body`.
///
/// # Arguments
/// * `env` - `(arena, interner)` AST arena and symbol interner.
/// * `flavor` - [`LambdaFlavor`].
/// * `params` - Formal parameter handles.
/// * `body` - Closure body [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_lambda(
    env: (&AstArena, &SymbolInterner),
    flavor: LambdaFlavor,
    params: &[ParamId],
    body: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    let (arena, interner) = env;
    match flavor {
        LambdaFlavor::FunctionKeyword => out.push_str("function("),
        LambdaFlavor::Shorthand => {
            out.push(char::from(BACKSLASH_BYTE));
            out.push('(');
        }
    }
    write_param_list(arena, interner, params, ctx.indent, out)?;
    out.push_str(") ");
    let body_ctx = UnparseCtx {
        min_tier: 0,
        allow_eq: true,
        has_right_sibling: ctx.has_right_sibling,
        indent: ctx.indent,
    };
    write_expr(arena, interner, body, body_ctx, out)
}

/// Writes `while (cond) body`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `cond` - Condition [`ExprId`].
/// * `body` - Loop body [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_while(
    arena: &AstArena,
    interner: &SymbolInterner,
    cond: ExprId,
    body: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    out.push_str("while (");
    write_expr(
        arena,
        interner,
        cond,
        UnparseCtx::delimited_no_eq(ctx.indent),
        out,
    )?;
    out.push_str(") ");
    let body_ctx = UnparseCtx {
        min_tier: 0,
        allow_eq: true,
        has_right_sibling: ctx.has_right_sibling,
        indent: ctx.indent,
    };
    write_expr(arena, interner, body, body_ctx, out)
}

/// Writes `repeat body`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `body` - Loop body [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_repeat(
    arena: &AstArena,
    interner: &SymbolInterner,
    body: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    out.push_str("repeat ");
    let body_ctx = UnparseCtx {
        min_tier: 0,
        allow_eq: true,
        has_right_sibling: ctx.has_right_sibling,
        indent: ctx.indent,
    };
    write_expr(arena, interner, body, body_ctx, out)
}

/// Writes `for (var in iter) body`.
///
/// # Arguments
/// * `env` - `(arena, interner)` AST arena and symbol interner.
/// * `var` - Loop variable [`ParamName`].
/// * `iter` - Sequence [`ExprId`].
/// * `body` - Loop body [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_for(
    env: (&AstArena, &SymbolInterner),
    var: ParamName,
    iter: ExprId,
    body: ExprId,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    let (arena, interner) = env;
    out.push_str("for (");
    write_param_name(interner, var, out);
    out.push_str(" in ");
    write_expr(
        arena,
        interner,
        iter,
        UnparseCtx::delimited_no_eq(ctx.indent),
        out,
    )?;
    out.push_str(") ");
    let body_ctx = UnparseCtx {
        min_tier: 0,
        allow_eq: true,
        has_right_sibling: ctx.has_right_sibling,
        indent: ctx.indent,
    };
    write_expr(arena, interner, body, body_ctx, out)
}

/// Writes `if (cond) then_branch [else else_branch]`, guarding against dangling-`else` capture.
///
/// # Arguments
/// * `env` - `(arena, interner)` AST arena and symbol interner.
/// * `cond` - Condition [`ExprId`].
/// * `then_branch` - Consequent [`ExprId`].
/// * `else_branch` - Optional alternative [`ExprId`].
/// * `ctx` - Surrounding [`UnparseCtx`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_if(
    env: (&AstArena, &SymbolInterner),
    cond: ExprId,
    then_branch: ExprId,
    else_branch: Option<ExprId>,
    ctx: UnparseCtx,
    out: &mut String,
) -> RookResult<()> {
    let (arena, interner) = env;
    out.push_str("if (");
    write_expr(
        arena,
        interner,
        cond,
        UnparseCtx::delimited_no_eq(ctx.indent),
        out,
    )?;
    out.push_str(") ");
    if let Some(eb) = else_branch {
        if ends_with_unclosed_if(arena, then_branch)? {
            out.push('(');
            write_expr(
                arena,
                interner,
                then_branch,
                UnparseCtx::stmt_root(ctx.indent),
                out,
            )?;
            out.push(')');
        } else {
            let then_ctx = UnparseCtx {
                min_tier: 0,
                allow_eq: true,
                has_right_sibling: false,
                indent: ctx.indent,
            };
            write_expr(arena, interner, then_branch, then_ctx, out)?;
        }
        out.push_str(" else ");
        let else_ctx = UnparseCtx {
            min_tier: 0,
            allow_eq: true,
            has_right_sibling: ctx.has_right_sibling,
            indent: ctx.indent,
        };
        write_expr(arena, interner, eb, else_ctx, out)
    } else {
        let then_ctx = UnparseCtx {
            min_tier: 0,
            allow_eq: true,
            has_right_sibling: ctx.has_right_sibling,
            indent: ctx.indent,
        };
        write_expr(arena, interner, then_branch, then_ctx, out)
    }
}

/// Writes `{ ... }` block expressions with 2-space indentation per nested level.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `stmts` - Statements inside the block.
/// * `indent` - Enclosing indentation level.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_block(
    arena: &AstArena,
    interner: &SymbolInterner,
    stmts: &[StmtId],
    indent: usize,
    out: &mut String,
) -> RookResult<()> {
    if stmts.is_empty() {
        out.push_str("{}");
        return Ok(());
    }
    let lf = char::from(LF_BYTE);
    let inner_indent = indent.saturating_add(1);
    let inner_pad = "  ".repeat(inner_indent);
    let close_pad = "  ".repeat(indent);
    out.push('{');
    out.push(lf);
    for &stmt_id in stmts {
        let stmt = arena.stmt(stmt_id)?;
        out.push_str(&inner_pad);
        write_expr(
            arena,
            interner,
            stmt.expr,
            UnparseCtx::stmt_root(inner_indent),
            out,
        )?;
        out.push(lf);
    }
    out.push_str(&close_pad);
    out.push('}');
    Ok(())
}

/// Writes formal parameter definitions inside `function(...)` or `\(...)`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `params` - Formal parameter handles.
/// * `indent` - Current indentation level.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_param_list(
    arena: &AstArena,
    interner: &SymbolInterner,
    params: &[ParamId],
    indent: usize,
    out: &mut String,
) -> RookResult<()> {
    for (idx, &param_id) in params.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let param = arena.param(param_id)?;
        write_param_name(interner, param.name, out);
        if let Some(def_id) = param.default {
            out.push_str(" = ");
            write_expr(
                arena,
                interner,
                def_id,
                UnparseCtx::delimited_no_eq(indent),
                out,
            )?;
        }
    }
    Ok(())
}

/// Writes a [`ParamName`] (`Ident`, `...`, or `..N`).
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `name` - [`ParamName`] symbol.
/// * `out` - Destination buffer.
fn write_param_name(interner: &SymbolInterner, name: ParamName, out: &mut String) {
    match name {
        ParamName::Named { sym, backticked } => {
            write_ident(interner.resolve(sym).unwrap_or(""), backticked, out);
        }
        ParamName::Ellipsis => out.push_str("..."),
        ParamName::DotDotN(n) => {
            let _ = write!(out, "..{n}");
        }
    }
}

/// Writes a [`MemberField`] (`Ident`, `String`, `...`, or `..N`).
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `field` - [`MemberField`] selector.
/// * `out` - Destination buffer.
fn write_member_field(interner: &SymbolInterner, field: MemberField, out: &mut String) {
    match field {
        MemberField::Ident { sym, backticked } => {
            write_ident(interner.resolve(sym).unwrap_or(""), backticked, out);
        }
        MemberField::String(sym) => {
            write_string_literal(interner.resolve(sym).unwrap_or(""), out);
        }
        MemberField::Ellipsis => out.push_str("..."),
        MemberField::DotDotN(n) => {
            let _ = write!(out, "..{n}");
        }
    }
}

/// Writes an [`ArgLabel`] (`Ident`, `String`, `NULL`, `...`, or `..N`).
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `label` - [`ArgLabel`] tag.
/// * `out` - Destination buffer.
fn write_arg_label(interner: &SymbolInterner, label: ArgLabel, out: &mut String) {
    match label {
        ArgLabel::Ident { sym, backticked } => {
            write_ident(interner.resolve(sym).unwrap_or(""), backticked, out);
        }
        ArgLabel::String(sym) => {
            write_string_literal(interner.resolve(sym).unwrap_or(""), out);
        }
        ArgLabel::Null => out.push_str("NULL"),
        ArgLabel::Ellipsis => out.push_str("..."),
        ArgLabel::DotDotN(n) => {
            let _ = write!(out, "..{n}");
        }
    }
}
