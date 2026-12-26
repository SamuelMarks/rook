// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic S-expression AST printer and span-independent structural equivalence (`rook-ast::equiv`).
//!
//! Enables `rook-lit` `--emit-ast` conformance tests and Flang-style round-trip assertions
//! (`parse(unparse(ast)) == ast`) across distinct [`rook_source::SymbolInterner`] instances.

use crate::arena::{
    ArgLabel, ArgNode, AstArena, AstModule, ExprKind, MemberField, ParamName, ParamNode,
};
use crate::ops::{LambdaFlavor, SubsetKind};
use core::fmt::Write as _;
use rook_core::{ArgId, ExprId, ParamId, StmtId, SymbolId};
use rook_error::RookResult;
use rook_source::SymbolInterner;

/// Formats an [`AstModule`] into a canonical span-independent S-expression dump (`--emit-ast`).
///
/// # Arguments
/// * `module` - Parsed [`AstModule`] to format.
/// * `interner` - [`SymbolInterner`] resolving symbols in `module`.
///
/// # Returns
/// Multi-line canonical S-expression text.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] if `module` contains an out-of-bounds arena handle.
pub fn format_ast_sexp(module: &AstModule, interner: &SymbolInterner) -> RookResult<String> {
    let mut out = String::new();
    let _ = writeln!(out, "(program");
    for &stmt_id in &module.top_stmts {
        let stmt = module.arena.stmt(stmt_id)?;
        out.push_str("  ");
        write_expr_sexp(&module.arena, interner, stmt.expr, &mut out)?;
        let _ = writeln!(out);
    }
    let _ = writeln!(out, ")");
    Ok(out)
}

/// Checks whether `left` and `right` represent the exact same semantic AST structure,
/// independent of byte [`rook_core::Span`]s, token trivia, and `SymbolId` numbering.
///
/// # Arguments
/// * `left` - First [`AstModule`].
/// * `left_interner` - [`SymbolInterner`] associated with `left`.
/// * `right` - Second [`AstModule`].
/// * `right_interner` - [`SymbolInterner`] associated with `right`.
///
/// # Returns
/// `Ok(true)` if both modules have identical canonical AST S-expressions, `Ok(false)` otherwise.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] if either arena contains a dangling node handle.
pub fn modules_structurally_eq(
    left: &AstModule,
    left_interner: &SymbolInterner,
    right: &AstModule,
    right_interner: &SymbolInterner,
) -> RookResult<bool> {
    let l_sexp = format_ast_sexp(left, left_interner)?;
    let r_sexp = format_ast_sexp(right, right_interner)?;
    Ok(l_sexp == r_sexp)
}

/// Recursively appends the canonical S-expression for `expr_id` to `out`.
///
/// # Arguments
/// * `arena` - Owning [`AstArena`].
/// * `interner` - [`SymbolInterner`] resolving symbols.
/// * `expr_id` - Expression handle to render.
/// * `out` - Destination string buffer.
///
/// # Returns
/// `Ok(())` when `expr_id` and its descendants are valid.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] if any handle is out of bounds.
fn write_expr_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    expr_id: ExprId,
    out: &mut String,
) -> RookResult<()> {
    let node = arena.expr(expr_id)?;
    match &node.kind {
        ExprKind::Null => out.push_str("null"),
        ExprKind::Logical(v) => {
            let _ = write!(out, "(logical {v})");
        }
        ExprKind::Integer(v) => {
            let _ = write!(out, "(int {v})");
        }
        ExprKind::Double(v) => {
            let _ = write!(out, "(dbl {} {:#018x})", v, v.to_bits());
        }
        ExprKind::ComplexImag(v) => {
            let _ = write!(out, "(imag {v}i)");
        }
        ExprKind::NaComplex => out.push_str("na_complex"),
        ExprKind::NaCharacter => out.push_str("na_character"),
        ExprKind::String(sym) => write_quoted_sym("str", *sym, interner, out),
        ExprKind::Ident { sym, .. } => write_quoted_sym("sym", *sym, interner, out),
        ExprKind::Ellipsis => out.push_str("ellipsis"),
        ExprKind::DotDotN(n) => {
            let _ = write!(out, "(dotdot {n})");
        }
        ExprKind::Placeholder => out.push_str("placeholder"),
        ExprKind::Break => out.push_str("break"),
        ExprKind::Next => out.push_str("next"),
        ExprKind::Unary { op, operand } => {
            write_prefix_sexp(arena, interner, "unary", op.as_str(), *operand, out)?;
        }
        ExprKind::Binary { op, lhs, rhs } => {
            write_pair_sexp(
                arena,
                interner,
                ("binary", op.as_str(interner)),
                (*lhs, *rhs),
                out,
            )?;
        }
        ExprKind::Pipe { lhs, rhs } => {
            write_pair_sexp(arena, interner, ("pipe", "|>"), (*lhs, *rhs), out)?;
        }
        ExprKind::Assign { op, lhs, rhs } => {
            write_pair_sexp(arena, interner, ("assign", op.as_str()), (*lhs, *rhs), out)?;
        }
        ExprKind::Namespace {
            pkg,
            internal,
            member,
        } => write_ns_sexp(interner, *pkg, *internal, *member, out),
        ExprKind::Member { base, kind, field } => {
            let _ = write!(out, "(member {} ", kind.as_str());
            write_expr_sexp(arena, interner, *base, out)?;
            out.push(' ');
            write_member_field_sexp(interner, *field, out);
            out.push(')');
        }
        ExprKind::Call { callee, args } => {
            write_call_or_subset(arena, interner, "call", *callee, args, out)?;
        }
        ExprKind::Subset { base, kind, args } => {
            let tag = match kind {
                SubsetKind::Single => "subset1",
                SubsetKind::Double => "subset2",
            };
            write_call_or_subset(arena, interner, tag, *base, args, out)?;
        }
        ExprKind::Lambda {
            flavor,
            params,
            body,
        } => write_lambda_sexp(arena, interner, *flavor, params, *body, out)?,
        ExprKind::Block { stmts } => write_block_sexp(arena, interner, stmts, out)?,
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => write_if_sexp(arena, interner, *cond, *then_branch, *else_branch, out)?,
        ExprKind::While { cond, body } => {
            write_pair_sexp(arena, interner, ("while", "cond"), (*cond, *body), out)?;
        }
        ExprKind::Repeat { body } => {
            write_prefix_sexp(arena, interner, "repeat", "loop", *body, out)?;
        }
        ExprKind::For { var, iter, body } => {
            write_for_sexp(arena, interner, *var, *iter, *body, out)?;
        }
    }
    Ok(())
}

/// Writes `(<tag> "<resolved>")` for string/symbol leaves.
///
/// # Arguments
/// * `tag` - Atom prefix (`"str"` or `"sym"`).
/// * `sym` - Interned symbol ID.
/// * `interner` - [`SymbolInterner`].
/// * `out` - Destination buffer.
fn write_quoted_sym(tag: &str, sym: SymbolId, interner: &SymbolInterner, out: &mut String) {
    let s = interner.resolve(sym).unwrap_or("");
    let _ = write!(out, "({tag} {s:?})");
}

/// Writes `(<head> <subtag> <expr>)` for unary-child constructs.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `head` - Construct tag.
/// * `subtag` - Operator or sub-label.
/// * `child` - Child [`ExprId`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_prefix_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    head: &str,
    subtag: &str,
    child: ExprId,
    out: &mut String,
) -> RookResult<()> {
    let _ = write!(out, "({head} {subtag} ");
    write_expr_sexp(arena, interner, child, out)?;
    out.push(')');
    Ok(())
}

/// Writes `(<head> <op_str> <lhs> <rhs>)` for binary-child constructs.
///
/// # Arguments
/// Writes `(<head> <op_str> <lhs> <rhs>)`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `head_op` - `(head, op_str)` construct tag and operator spelling.
/// * `pair` - `(lhs, rhs)` operand [`ExprId`]s.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_pair_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    head_op: (&str, &str),
    pair: (ExprId, ExprId),
    out: &mut String,
) -> RookResult<()> {
    let (head, op_str) = head_op;
    let (lhs, rhs) = pair;
    let _ = write!(out, "({head} {op_str} ");
    write_expr_sexp(arena, interner, lhs, out)?;
    out.push(' ');
    write_expr_sexp(arena, interner, rhs, out)?;
    out.push(')');
    Ok(())
}

/// Writes `(ns <::|:::> <pkg> <member>)`.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `pkg` - Package [`MemberField`] selector.
/// * `internal` - `true` for `:::`.
/// * `member` - Exported/internal [`MemberField`] selector.
/// * `out` - Destination buffer.
fn write_ns_sexp(
    interner: &SymbolInterner,
    pkg: MemberField,
    internal: bool,
    member: MemberField,
    out: &mut String,
) {
    let op_str = if internal { ":::" } else { "::" };
    let _ = write!(out, "(ns {op_str} ");
    write_member_field_sexp(interner, pkg, out);
    out.push(' ');
    write_member_field_sexp(interner, member, out);
    out.push(')');
}

/// Writes `(<tag> <receiver> <arg>...)` for calls and subsetting.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `tag` - `"call"`, `"subset1"`, or `"subset2"`.
/// * `target` - Callee or base [`ExprId`].
/// * `args` - Argument slot IDs.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_call_or_subset(
    arena: &AstArena,
    interner: &SymbolInterner,
    tag: &str,
    target: ExprId,
    args: &[ArgId],
    out: &mut String,
) -> RookResult<()> {
    let _ = write!(out, "({tag} ");
    write_expr_sexp(arena, interner, target, out)?;
    write_args_sexp(arena, interner, args, out)?;
    out.push(')');
    Ok(())
}

/// Writes `(function|lambda (params ...) <body>)`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `flavor` - [`LambdaFlavor`].
/// * `params` - Formal parameter IDs.
/// * `body` - Body [`ExprId`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_lambda_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    flavor: LambdaFlavor,
    params: &[ParamId],
    body: ExprId,
    out: &mut String,
) -> RookResult<()> {
    let kw = match flavor {
        LambdaFlavor::FunctionKeyword => "function",
        LambdaFlavor::Shorthand => "lambda",
    };
    let _ = write!(out, "({kw} (params");
    write_params_sexp(arena, interner, params, out)?;
    out.push_str(") ");
    write_expr_sexp(arena, interner, body, out)?;
    out.push(')');
    Ok(())
}

/// Writes `(block <stmt>...)`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `stmts` - Statement IDs.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_block_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    stmts: &[StmtId],
    out: &mut String,
) -> RookResult<()> {
    out.push_str("(block");
    for &sid in stmts {
        let s = arena.stmt(sid)?;
        out.push(' ');
        write_expr_sexp(arena, interner, s.expr, out)?;
    }
    out.push(')');
    Ok(())
}

/// Writes `(if <cond> <then> [<else>])`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `cond` - Condition [`ExprId`].
/// * `then_branch` - Consequent [`ExprId`].
/// * `else_branch` - Optional else [`ExprId`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_if_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    cond: ExprId,
    then_branch: ExprId,
    else_branch: Option<ExprId>,
    out: &mut String,
) -> RookResult<()> {
    out.push_str("(if ");
    write_expr_sexp(arena, interner, cond, out)?;
    out.push(' ');
    write_expr_sexp(arena, interner, then_branch, out)?;
    if let Some(eb) = else_branch {
        out.push(' ');
        write_expr_sexp(arena, interner, eb, out)?;
    }
    out.push(')');
    Ok(())
}

/// Writes `(for <var> <iter> <body>)`.
///
/// # Arguments
/// * `arena` - [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `var` - Loop variable [`ParamName`].
/// * `iter` - Sequence [`ExprId`].
/// * `body` - Body [`ExprId`].
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates invalid handle errors.
fn write_for_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    var: ParamName,
    iter: ExprId,
    body: ExprId,
    out: &mut String,
) -> RookResult<()> {
    out.push_str("(for ");
    write_param_name_sexp(interner, var, out);
    out.push(' ');
    write_expr_sexp(arena, interner, iter, out)?;
    out.push(' ');
    write_expr_sexp(arena, interner, body, out)?;
    out.push(')');
    Ok(())
}

/// Formats a [`ParamName`] as a quoted symbol atom.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `name` - [`ParamName`] to format.
/// * `out` - Destination buffer.
fn write_param_name_sexp(interner: &SymbolInterner, name: ParamName, out: &mut String) {
    match name {
        ParamName::Named { sym, .. } => {
            let s = interner.resolve(sym).unwrap_or("");
            let _ = write!(out, "{s:?}");
        }
        ParamName::Ellipsis => out.push_str("\"...\""),
        ParamName::DotDotN(n) => {
            let _ = write!(out, "\"..{n}\"");
        }
    }
}

/// Appends formatted formal parameter list entries to `out`.
///
/// # Arguments
/// * `arena` - Owning [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `params` - Parameter ID slice.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on invalid handles.
fn write_params_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    params: &[ParamId],
    out: &mut String,
) -> RookResult<()> {
    for &pid in params {
        let ParamNode { name, default, .. } = *arena.param(pid)?;
        out.push(' ');
        if let Some(def_expr) = default {
            out.push('(');
            write_param_name_sexp(interner, name, out);
            out.push(' ');
            write_expr_sexp(arena, interner, def_expr, out)?;
            out.push(')');
        } else {
            write_param_name_sexp(interner, name, out);
        }
    }
    Ok(())
}

/// Appends formatted call/subset argument slots to `out`.
///
/// # Arguments
/// * `arena` - Owning [`AstArena`].
/// * `interner` - [`SymbolInterner`].
/// * `args` - Argument ID slice.
/// * `out` - Destination buffer.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on invalid handles.
fn write_args_sexp(
    arena: &AstArena,
    interner: &SymbolInterner,
    args: &[ArgId],
    out: &mut String,
) -> RookResult<()> {
    for &aid in args {
        let ArgNode { label, value, .. } = *arena.arg(aid)?;
        out.push_str(" (arg ");
        match label {
            None => out.push('_'),
            Some(ArgLabel::Ident { sym, .. }) => {
                let s = interner.resolve(sym).unwrap_or("");
                let _ = write!(out, "id:{s:?}");
            }
            Some(ArgLabel::String(sym)) => {
                let s = interner.resolve(sym).unwrap_or("");
                let _ = write!(out, "str:{s:?}");
            }
            Some(ArgLabel::Null) => out.push_str("null"),
            Some(ArgLabel::Ellipsis) => out.push_str("id:\"...\""),
            Some(ArgLabel::DotDotN(n)) => {
                let _ = write!(out, "id:\"..{n}\"");
            }
        }
        out.push(' ');
        if let Some(val_id) = value {
            write_expr_sexp(arena, interner, val_id, out)?;
        } else {
            out.push_str("missing");
        }
        out.push(')');
    }
    Ok(())
}

/// Appends a [`MemberField`] S-expression atom to `out`.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `field` - [`MemberField`] selector.
/// * `out` - Destination buffer.
fn write_member_field_sexp(interner: &SymbolInterner, field: MemberField, out: &mut String) {
    match field {
        MemberField::Ident { sym, .. } => {
            let s = interner.resolve(sym).unwrap_or("");
            let _ = write!(out, "id:{s:?}");
        }
        MemberField::String(sym) => {
            let s = interner.resolve(sym).unwrap_or("");
            let _ = write!(out, "str:{s:?}");
        }
        MemberField::Ellipsis => out.push_str("id:\"...\""),
        MemberField::DotDotN(n) => {
            let _ = write!(out, "id:\"..{n}\"");
        }
    }
}
