// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Homoiconic lowering from `rook-ast::AstModule` into [`crate::value::RVal`] (`rook-eval-core::lower_ast`).
//!
//! Converts every R 4.x syntactic construct into its canonical R language object (`Call`,
//! `Symbol`, `MissingArg`, or literal `Atomic` / `Null`), enabling unified execution, `quote()`,
//! `eval()`, `substitute()`, `bquote()`, `deparse()`, and call-tree mutation.

use crate::value::{ListBox, RAttrs, RVal};
use rook_ast::{
    ArgLabel, ArgNode, AssignOp, AstModule, ExprKind, MemberField, ParamName, SubsetKind,
};
use rook_core::{ArgId, ExprId, FileId, ParamId, RComplex, RDouble, RLanguageVersion, StmtId};
use rook_error::RookResult;
use rook_lexer::TokenKind;
use rook_parser::parse_source_for_version;
use rook_source::SymbolInterner;
use std::rc::Rc;

/// Parses UTF-8 R `source` and lowers its top-level statements into homoiconic [`RVal`] expressions.
///
/// # Arguments
/// * `file` - Originating [`FileId`].
/// * `source` - Full UTF-8 R source text.
///
/// # Returns
/// Ordered vector of lowered top-level [`RVal`] expressions.
///
/// # Errors
/// Propagates lexical, syntax, or symbol-resolution [`rook_error::RookError`]s.
pub fn parse_and_lower_r(file: FileId, source: &str) -> RookResult<Vec<RVal>> {
    parse_and_lower_r_for_version(file, source, RLanguageVersion::R4_6)
}

/// Parses UTF-8 R `source` gated against `lang_version` and lowers top-level statements into [`RVal`]s.
///
/// # Arguments
/// * `file` - Originating [`FileId`].
/// * `source` - Full UTF-8 R source text.
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// Ordered vector of lowered top-level [`RVal`] expressions.
///
/// # Errors
/// Propagates lexical, syntax, standard-version (`E1005`), or symbol-resolution errors.
pub fn parse_and_lower_r_for_version(
    file: FileId,
    source: &str,
    lang_version: RLanguageVersion,
) -> RookResult<Vec<RVal>> {
    let mut interner = SymbolInterner::new();
    let module = parse_source_for_version(file, source, &mut interner, lang_version)?;
    lower_ast_module(&module, &interner)
}

/// Lowers a parsed [`AstModule`] into top-level homoiconic [`RVal`] statements.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`] populated during lexing/parsing.
///
/// # Returns
/// Ordered top-level [`RVal`] statements.
///
/// # Errors
/// Propagates arena lookup or symbol-resolution errors.
pub fn lower_ast_module(module: &AstModule, interner: &SymbolInterner) -> RookResult<Vec<RVal>> {
    let mut out = Vec::with_capacity(module.top_stmts.len());
    for &stmt_id in &module.top_stmts {
        out.push(lower_stmt(module, interner, stmt_id)?);
    }
    Ok(out)
}

/// Lowers a single [`StmtId`] in `module`.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`].
/// * `stmt_id` - Statement handle.
///
/// # Returns
/// Lowered [`RVal`].
///
/// # Errors
/// Propagates arena or symbol lookup errors.
fn lower_stmt(module: &AstModule, interner: &SymbolInterner, stmt_id: StmtId) -> RookResult<RVal> {
    let stmt = module.arena.stmt(stmt_id)?;
    lower_expr(module, interner, stmt.expr)
}

/// Resolves a [`MemberField`] selector into its string name.
///
/// # Arguments
/// * `field` - [`MemberField`] node.
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Resolved member/package/slot name.
///
/// # Errors
/// Propagates [`SymbolInterner::resolve`] errors.
fn resolve_member_field(field: MemberField, interner: &SymbolInterner) -> RookResult<String> {
    match field {
        MemberField::Ident { sym, .. } | MemberField::String(sym) => {
            Ok(interner.resolve(sym)?.to_owned())
        }
        MemberField::Ellipsis => Ok("...".to_owned()),
        MemberField::DotDotN(n) => Ok(format!("..{n}")),
    }
}

/// Resolves a [`ParamName`] into its canonical formal parameter string.
///
/// # Arguments
/// * `name` - [`ParamName`] node.
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Parameter name string.
///
/// # Errors
/// Propagates [`SymbolInterner::resolve`] errors.
fn resolve_param_name(name: ParamName, interner: &SymbolInterner) -> RookResult<String> {
    match name {
        ParamName::Named { sym, .. } => Ok(interner.resolve(sym)?.to_owned()),
        ParamName::Ellipsis => Ok("...".to_owned()),
        ParamName::DotDotN(n) => Ok(format!("..{n}")),
    }
}

/// Resolves an optional [`ArgLabel`] into an optional tag string.
///
/// # Arguments
/// * `label` - Optional [`ArgLabel`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Optional tag string (`Some("NULL")` for `NULL = ...`).
///
/// # Errors
/// Propagates [`SymbolInterner::resolve`] errors.
fn resolve_arg_label(
    label: Option<ArgLabel>,
    interner: &SymbolInterner,
) -> RookResult<Option<String>> {
    match label {
        None => Ok(None),
        Some(ArgLabel::Ident { sym, .. } | ArgLabel::String(sym)) => {
            Ok(Some(interner.resolve(sym)?.to_owned()))
        }
        Some(ArgLabel::Null) => Ok(Some("NULL".to_owned())),
        Some(ArgLabel::Ellipsis) => Ok(Some("...".to_owned())),
        Some(ArgLabel::DotDotN(n)) => Ok(Some(format!("..{n}"))),
    }
}

/// Lowers a slice of [`ArgId`] handles into `(Option<String>, RVal)` call arguments.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`].
/// * `arg_ids` - Argument handles.
/// * `ph_sub` - Optional `(placeholder_expr_id, replacement_rval)` substitution pair.
///
/// # Returns
/// Lowered argument pairs (`RVal::MissingArg` for empty slots).
///
/// # Errors
/// Propagates arena or symbol lookup errors.
fn lower_arg_list(
    module: &AstModule,
    interner: &SymbolInterner,
    arg_ids: &[ArgId],
    ph_sub: Option<(ExprId, &RVal)>,
) -> RookResult<Vec<(Option<String>, RVal)>> {
    let mut out = Vec::with_capacity(arg_ids.len());
    for &aid in arg_ids {
        let ArgNode { label, value, .. } = *module.arena.arg(aid)?;
        let tag = resolve_arg_label(label, interner)?;
        let val = match value {
            Some(eid) => lower_expr_with_sub(module, interner, eid, ph_sub)?,
            None => RVal::MissingArg,
        };
        out.push((tag, val));
    }
    Ok(out)
}

/// Finds the root `_` [`ExprId`] if `rhs_id` is an R 4.3-4.6 extraction chain (`_$col`, `_@prop`,
/// `_[i]`, `_[[i]]`, `_$fn(...)`).
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `rhs_id` - Candidate pipe RHS [`ExprId`].
///
/// # Returns
/// `Some(placeholder_id)` when `rhs_id` is an extraction chain rooted at `_`, else `None`.
#[must_use]
fn find_pipe_head_placeholder(module: &AstModule, rhs_id: ExprId) -> Option<ExprId> {
    let mut cur = rhs_id;
    let mut saw_extraction = false;
    while let Some(node) = module.arena.expr_slice().get(cur.zero_index()) {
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

/// Desugars R 4.1-4.6 native pipe `lhs |> rhs` by substituting `_` or prepending `lhs` to `rhs`.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`].
/// * `lhs` - Piped left-hand [`ExprId`].
/// * `rhs` - Validated right-hand call or extraction [`ExprId`].
///
/// # Returns
/// Desugared [`RVal::Call`].
///
/// # Errors
/// Propagates arena or symbol lookup errors.
fn lower_pipe_expr(
    module: &AstModule,
    interner: &SymbolInterner,
    lhs: ExprId,
    rhs: ExprId,
) -> RookResult<RVal> {
    let lhs_val = lower_expr(module, interner, lhs)?;
    if let Some(head_ph) = find_pipe_head_placeholder(module, rhs) {
        return lower_expr_with_sub(module, interner, rhs, Some((head_ph, &lhs_val)));
    }
    let rhs_node = module.arena.expr(rhs)?;
    if let ExprKind::Call { callee, args } = &rhs_node.kind {
        let head = lower_expr(module, interner, *callee)?;
        let mut out_args = Vec::with_capacity(args.len().saturating_add(1));
        let mut replaced_placeholder = false;
        for &aid in args {
            let arg_node = *module.arena.arg(aid)?;
            let tag = resolve_arg_label(arg_node.label, interner)?;
            if let Some(val_eid) = arg_node.value {
                if matches!(module.arena.expr(val_eid)?.kind, ExprKind::Placeholder) {
                    out_args.push((tag, lhs_val.clone()));
                    replaced_placeholder = true;
                    continue;
                }
                out_args.push((tag, lower_expr(module, interner, val_eid)?));
            } else {
                out_args.push((tag, RVal::MissingArg));
            }
        }
        if !replaced_placeholder {
            out_args.insert(0, (None, lhs_val));
        }
        return Ok(RVal::make_call(head, out_args));
    }
    let fallback_head = lower_expr(module, interner, rhs)?;
    Ok(RVal::make_call(fallback_head, vec![(None, lhs_val)]))
}

/// Lowers any [`ExprId`] in `module` into its homoiconic [`RVal`] representation.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`].
/// * `expr_id` - Expression handle.
///
/// # Returns
/// Homoiconic [`RVal`].
///
/// # Errors
/// Propagates arena or symbol lookup errors.
pub fn lower_expr(
    module: &AstModule,
    interner: &SymbolInterner,
    expr_id: ExprId,
) -> RookResult<RVal> {
    lower_expr_with_sub(module, interner, expr_id, None)
}

/// Lowers `expr_id` into [`RVal`], optionally replacing a specific pipe-head `_` [`ExprId`].
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`].
/// * `expr_id` - Expression handle.
/// * `ph_sub` - Optional `(placeholder_expr_id, replacement_rval)` pair.
///
/// # Returns
/// Homoiconic [`RVal`].
///
/// # Errors
/// Propagates arena or symbol lookup errors.
fn lower_expr_with_sub(
    module: &AstModule,
    interner: &SymbolInterner,
    expr_id: ExprId,
    ph_sub: Option<(ExprId, &RVal)>,
) -> RookResult<RVal> {
    if let Some((target_ph, sub_val)) = ph_sub
        && expr_id == target_ph
    {
        return Ok(sub_val.clone());
    }
    let node = module.arena.expr(expr_id)?;
    match &node.kind {
        ExprKind::Null => Ok(RVal::Null),
        ExprKind::Logical(v) => Ok(RVal::scalar_lgl(*v)),
        ExprKind::Integer(v) => Ok(RVal::scalar_int(*v)),
        ExprKind::Double(v) => Ok(RVal::scalar_dbl(*v)),
        ExprKind::ComplexImag(im) => Ok(RVal::scalar_cplx(RComplex::new(RDouble::ZERO, *im))),
        ExprKind::NaComplex => Ok(RVal::scalar_cplx(RComplex::NA)),
        ExprKind::NaCharacter => Ok(RVal::scalar_chr(None)),
        ExprKind::String(sym) => Ok(RVal::scalar_str(interner.resolve(*sym)?)),
        ExprKind::Ident { sym, .. } => Ok(RVal::Symbol(interner.resolve(*sym)?.to_owned())),
        ExprKind::Ellipsis => Ok(RVal::Symbol("...".to_owned())),
        ExprKind::DotDotN(n) => Ok(RVal::Symbol(format!("..{n}"))),
        ExprKind::Placeholder => Ok(RVal::Symbol("_".to_owned())),
        ExprKind::Unary { op, operand } => Ok(RVal::make_call(
            RVal::Symbol(op.as_str().to_owned()),
            vec![(None, lower_expr(module, interner, *operand)?)],
        )),
        ExprKind::Binary { op, lhs, rhs } => Ok(RVal::make_call(
            RVal::Symbol(op.as_str(interner).to_owned()),
            vec![
                (None, lower_expr(module, interner, *lhs)?),
                (None, lower_expr(module, interner, *rhs)?),
            ],
        )),
        ExprKind::Pipe { lhs, rhs } => lower_pipe_expr(module, interner, *lhs, *rhs),
        ExprKind::Assign { op, lhs, rhs } => {
            lower_assign_expr(module, interner, node.first_token, *op, *lhs, *rhs)
        }
        ExprKind::Namespace {
            pkg,
            internal,
            member,
        } => {
            let op = if *internal { ":::" } else { "::" };
            let pkg_s = resolve_member_field(*pkg, interner)?;
            let mem_s = resolve_member_field(*member, interner)?;
            Ok(RVal::make_call(
                RVal::Symbol(op.to_owned()),
                vec![(None, RVal::Symbol(pkg_s)), (None, RVal::Symbol(mem_s))],
            ))
        }
        ExprKind::Member { base, kind, field } => {
            let mem_s = resolve_member_field(*field, interner)?;
            Ok(RVal::make_call(
                RVal::Symbol(kind.as_str().to_owned()),
                vec![
                    (None, lower_expr_with_sub(module, interner, *base, ph_sub)?),
                    (None, RVal::Symbol(mem_s)),
                ],
            ))
        }
        ExprKind::Call { callee, args } => {
            let head = lower_expr_with_sub(module, interner, *callee, ph_sub)?;
            let arg_list = lower_arg_list(module, interner, args, ph_sub)?;
            Ok(RVal::make_call(head, arg_list))
        }
        ExprKind::Subset { base, kind, args } => {
            let op = match kind {
                SubsetKind::Single => "[",
                SubsetKind::Double => "[[",
            };
            let mut full_args = Vec::with_capacity(args.len().saturating_add(1));
            full_args.push((None, lower_expr_with_sub(module, interner, *base, ph_sub)?));
            full_args.extend(lower_arg_list(module, interner, args, ph_sub)?);
            Ok(RVal::make_call(RVal::Symbol(op.to_owned()), full_args))
        }
        ExprKind::Lambda { params, body, .. } => lower_lambda_expr(module, interner, params, *body),
        ExprKind::Block { .. }
        | ExprKind::If { .. }
        | ExprKind::While { .. }
        | ExprKind::Repeat { .. }
        | ExprKind::For { .. }
        | ExprKind::Break
        | ExprKind::Next => lower_control_flow_expr(module, interner, &node.kind),
    }
}

/// Lowers an [`ExprKind::Assign`] node (`<-`, `<<-`, `->`, `->>`, `=`) preserving enclosing `(` visibility.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`].
/// * `first_token` - First token index of the assignment node.
/// * `op` - [`AssignOp`] variant.
/// * `lhs` - Left-hand [`ExprId`].
/// * `rhs` - Right-hand [`ExprId`].
///
/// # Returns
/// Lowered assignment [`RVal::Call`].
///
/// # Errors
/// Propagates arena or symbol lookup errors.
fn lower_assign_expr(
    module: &AstModule,
    interner: &SymbolInterner,
    first_token: u32,
    op: AssignOp,
    lhs: ExprId,
    rhs: ExprId,
) -> RookResult<RVal> {
    let (target_eid, val_eid) = if op.is_rightward() {
        (rhs, lhs)
    } else {
        (lhs, rhs)
    };
    let op_sym = if op.is_super() { "<<-" } else { "<-" };
    let assign_call = RVal::make_call(
        RVal::Symbol(op_sym.to_owned()),
        vec![
            (None, lower_expr(module, interner, target_eid)?),
            (None, lower_expr(module, interner, val_eid)?),
        ],
    );
    let starts_with_paren = usize::try_from(first_token)
        .ok()
        .and_then(|idx| module.tokens.get(idx))
        .is_some_and(|t| matches!(t.kind, TokenKind::LParen));
    if starts_with_paren {
        Ok(RVal::make_call(
            RVal::Symbol("(".to_owned()),
            vec![(None, assign_call)],
        ))
    } else {
        Ok(assign_call)
    }
}

/// Lowers an [`ExprKind::Lambda`] (`function(...)` or `\(...)`) into `call("function", formals, body)`.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`].
/// * `params` - Formal parameter handles.
/// * `body` - Closure body [`ExprId`].
///
/// # Returns
/// Lowered `function` [`RVal::Call`].
///
/// # Errors
/// Propagates arena or symbol lookup errors.
fn lower_lambda_expr(
    module: &AstModule,
    interner: &SymbolInterner,
    params: &[ParamId],
    body: ExprId,
) -> RookResult<RVal> {
    let mut p_names = Vec::with_capacity(params.len());
    let mut p_defaults = Vec::with_capacity(params.len());
    for &pid in params {
        let pnode = *module.arena.param(pid)?;
        p_names.push(Some(resolve_param_name(pnode.name, interner)?));
        let def_val = match pnode.default {
            Some(deid) => lower_expr(module, interner, deid)?,
            None => RVal::MissingArg,
        };
        p_defaults.push(def_val);
    }
    let formals_pl = RVal::List(Rc::new(ListBox {
        elems: p_defaults,
        is_pairlist: true,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(p_names),
            ..RAttrs::default()
        },
    }));
    let body_val = lower_expr(module, interner, body)?;
    Ok(RVal::make_call(
        RVal::Symbol("function".to_owned()),
        vec![(None, formals_pl), (None, body_val)],
    ))
}

/// Lowers block, conditional, loop, `break`, and `next` [`ExprKind`] nodes into homoiconic [`RVal::Call`]s.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `interner` - [`SymbolInterner`].
/// * `kind` - Control-flow [`ExprKind`].
///
/// # Returns
/// Lowered control-flow [`RVal::Call`].
///
/// # Errors
/// Propagates arena or symbol lookup errors.
fn lower_control_flow_expr(
    module: &AstModule,
    interner: &SymbolInterner,
    kind: &ExprKind,
) -> RookResult<RVal> {
    match kind {
        ExprKind::Block { stmts } => {
            let mut body_args = Vec::with_capacity(stmts.len());
            for &sid in stmts {
                body_args.push((None, lower_stmt(module, interner, sid)?));
            }
            Ok(RVal::make_call(RVal::Symbol("{".to_owned()), body_args))
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            let mut args = vec![
                (None, lower_expr(module, interner, *cond)?),
                (None, lower_expr(module, interner, *then_branch)?),
            ];
            if let Some(eb) = else_branch {
                args.push((None, lower_expr(module, interner, *eb)?));
            }
            Ok(RVal::make_call(RVal::Symbol("if".to_owned()), args))
        }
        ExprKind::While { cond, body } => Ok(RVal::make_call(
            RVal::Symbol("while".to_owned()),
            vec![
                (None, lower_expr(module, interner, *cond)?),
                (None, lower_expr(module, interner, *body)?),
            ],
        )),
        ExprKind::Repeat { body } => Ok(RVal::make_call(
            RVal::Symbol("repeat".to_owned()),
            vec![(None, lower_expr(module, interner, *body)?)],
        )),
        ExprKind::For { var, iter, body } => {
            let vname = resolve_param_name(*var, interner)?;
            Ok(RVal::make_call(
                RVal::Symbol("for".to_owned()),
                vec![
                    (None, RVal::Symbol(vname)),
                    (None, lower_expr(module, interner, *iter)?),
                    (None, lower_expr(module, interner, *body)?),
                ],
            ))
        }
        ExprKind::Break => Ok(RVal::make_call(
            RVal::Symbol("break".to_owned()),
            Vec::new(),
        )),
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
        | ExprKind::Member { .. }
        | ExprKind::Call { .. }
        | ExprKind::Subset { .. }
        | ExprKind::Lambda { .. }
        | ExprKind::Next => Ok(RVal::make_call(RVal::Symbol("next".to_owned()), Vec::new())),
    }
}
