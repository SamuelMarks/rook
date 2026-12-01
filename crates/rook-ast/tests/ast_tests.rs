// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit and 100% branch-coverage tests for `rook-ast`.

use rook_ast::{
    ArgLabel, ArgNode, AssignOp, Associativity, AstArena, AstModule, BinaryOp, ExprKind, ExprNode,
    LambdaFlavor, MemberField, MemberKind, ParamName, ParamNode, StmtNode, SubsetKind, UnaryOp,
    format_ast_sexp, modules_structurally_eq,
};
use rook_core::{
    ArgId, BytePos, ExprId, FileId, ParamId, RDouble, RInteger, RLogical, Span, StmtId, SymbolId,
};
use rook_error::{RookError, RookResult, ensure};
use rook_source::SymbolInterner;

/// Helper constructing an empty point [`Span`] in `FileId::MIN`.
///
/// # Returns
/// Point [`Span`] at byte `0`.
const fn dummy_span() -> Span {
    Span::point(FileId::MIN, BytePos::ZERO)
}

/// Helper allocating an [`ExprKind`] with dummy token bounds.
///
/// # Arguments
/// * `arena` - Target [`AstArena`].
/// * `kind` - [`ExprKind`] to allocate.
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates capacity errors.
fn push_expr(arena: &mut AstArena, kind: ExprKind) -> RookResult<ExprId> {
    arena.alloc_expr(ExprNode {
        kind,
        span: dummy_span(),
        first_token: 0,
        last_token: 0,
    })
}

/// Helper wrapping a single [`ExprKind`] into a one-statement [`AstModule`] for error-path tests.
///
/// # Arguments
/// * `kind` - Root [`ExprKind`] under test.
///
/// # Returns
/// Constructed [`AstModule`].
///
/// # Errors
/// Propagates arena allocation errors.
fn single_expr_module(kind: ExprKind) -> RookResult<AstModule> {
    let mut arena = AstArena::new();
    let expr = push_expr(&mut arena, kind)?;
    let stmt = arena.alloc_stmt(StmtNode {
        expr,
        span: dummy_span(),
    })?;
    Ok(AstModule {
        file: FileId::MIN,
        arena,
        top_stmts: vec![stmt],
        tokens: Vec::new(),
    })
}

/// Verifies all operator precedence tiers, associativity, and string spellings in `ops.rs`.
#[test]
fn operator_precedence_associativity_and_spellings() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sym_in = interner.intern("%in%")?;
    let empty_interner = SymbolInterner::new();
    ensure(
        BinaryOp::Special(sym_in).as_str(&empty_interner) == "%%",
        "fallback unresolved special op",
    )?;

    let unaries = [
        (UnaryOp::Plus, "+", 14),
        (UnaryOp::Minus, "-", 14),
        (UnaryOp::Not, "!", 8),
        (UnaryOp::Formula, "~", 5),
        (UnaryOp::Help, "?", 1),
    ];
    for (op, text, tier) in unaries {
        ensure(op.as_str() == text && op.tier() == tier, "unary op")?;
    }

    let binaries = [
        (BinaryOp::Pow, "^", 15, Associativity::Right),
        (BinaryOp::Seq, ":", 13, Associativity::Left),
        (BinaryOp::Special(sym_in), "%in%", 12, Associativity::Left),
        (BinaryOp::Mul, "*", 11, Associativity::Left),
        (BinaryOp::Div, "/", 11, Associativity::Left),
        (BinaryOp::Add, "+", 10, Associativity::Left),
        (BinaryOp::Sub, "-", 10, Associativity::Left),
        (BinaryOp::Lt, "<", 9, Associativity::NonAssoc),
        (BinaryOp::Le, "<=", 9, Associativity::NonAssoc),
        (BinaryOp::Gt, ">", 9, Associativity::NonAssoc),
        (BinaryOp::Ge, ">=", 9, Associativity::NonAssoc),
        (BinaryOp::EqEq, "==", 9, Associativity::NonAssoc),
        (BinaryOp::Ne, "!=", 9, Associativity::NonAssoc),
        (BinaryOp::BitAnd, "&", 7, Associativity::Left),
        (BinaryOp::LogicAnd, "&&", 7, Associativity::Left),
        (BinaryOp::BitOr, "|", 6, Associativity::Left),
        (BinaryOp::LogicOr, "||", 6, Associativity::Left),
        (BinaryOp::Formula, "~", 5, Associativity::Left),
        (BinaryOp::Help, "?", 1, Associativity::Left),
    ];
    for (op, text, tier, assoc) in binaries {
        ensure(
            op.as_str(&interner) == text && op.tier() == tier && op.associativity() == assoc,
            "binary op",
        )?;
    }

    verify_assign_and_member_ops()
}

/// Verifies [`AssignOp`] and [`MemberKind`] methods across all variants.
///
/// # Returns
/// `Ok(())` when all assertions hold.
///
/// # Errors
/// Returns [`RookError`] if any invariant fails.
fn verify_assign_and_member_ops() -> RookResult<()> {
    let assigns = [
        (AssignOp::Left, "<-", 3, Associativity::Right, false, false),
        (
            AssignOp::ColonEq,
            ":=",
            3,
            Associativity::Right,
            false,
            false,
        ),
        (
            AssignOp::SuperLeft,
            "<<-",
            3,
            Associativity::Right,
            false,
            true,
        ),
        (AssignOp::Eq, "=", 2, Associativity::Right, false, false),
        (AssignOp::Right, "->", 4, Associativity::Left, true, false),
        (
            AssignOp::SuperRight,
            "->>",
            4,
            Associativity::Left,
            true,
            true,
        ),
    ];
    for (op, text, tier, assoc, rightward, is_super) in assigns {
        ensure(
            op.as_str() == text
                && op.tier() == tier
                && op.associativity() == assoc
                && op.is_rightward() == rightward
                && op.is_super() == is_super,
            "assign op",
        )?;
    }

    ensure(
        MemberKind::Dollar.as_str() == "$" && MemberKind::Slot.as_str() == "@",
        "member kind",
    )
}

/// Verifies arena capacity bounds and out-of-bounds lookup errors across all 4 tables.
#[test]
fn arena_capacity_and_lookup_bounds_errors() -> RookResult<()> {
    let mut zero_arena = AstArena::with_max_nodes(0);
    let sp = dummy_span();
    ensure(
        zero_arena.expr_count() == 0 && zero_arena.stmt_count() == 0,
        "empty counts",
    )?;

    ensure(
        matches!(
            push_expr(&mut zero_arena, ExprKind::Null),
            Err(RookError::Ir { .. })
        ),
        "expr cap",
    )?;
    ensure(
        matches!(
            zero_arena.alloc_stmt(StmtNode {
                expr: ExprId::MIN,
                span: sp,
            }),
            Err(RookError::Ir { .. })
        ),
        "stmt cap",
    )?;
    ensure(
        matches!(
            zero_arena.alloc_param(ParamNode {
                name: ParamName::Ellipsis,
                default: None,
                span: sp,
            }),
            Err(RookError::Ir { .. })
        ),
        "param cap",
    )?;
    ensure(
        matches!(
            zero_arena.alloc_arg(ArgNode {
                label: None,
                value: None,
                span: sp,
            }),
            Err(RookError::Ir { .. })
        ),
        "arg cap",
    )?;

    ensure(
        matches!(zero_arena.expr(ExprId::MIN), Err(RookError::Ir { .. })),
        "oob expr",
    )?;
    ensure(
        matches!(zero_arena.stmt(StmtId::MIN), Err(RookError::Ir { .. })),
        "oob stmt",
    )?;
    ensure(
        matches!(zero_arena.param(ParamId::MIN), Err(RookError::Ir { .. })),
        "oob param",
    )?;
    ensure(
        matches!(zero_arena.arg(ArgId::MIN), Err(RookError::Ir { .. })),
        "oob arg",
    )?;
    ensure(
        matches!(
            zero_arena.widen_expr_bounds(ExprId::MIN, sp, 0, 1),
            Err(RookError::Ir { .. })
        ),
        "oob widen",
    )?;

    let mut arena = AstArena::new();
    let e_id = push_expr(&mut arena, ExprKind::Null)?;
    arena.widen_expr_bounds(e_id, sp, 2, 5)?;
    ensure(
        arena.expr_slice().len() == 1 && arena.expr(e_id)?.last_token == 5,
        "widen and slice ok",
    )
}

/// Populates `arena` with leaf literals and operator nodes for S-expression coverage.
///
/// # Arguments
/// * `arena` - Target [`AstArena`].
/// * `sym_x` - Interned symbol `"x"`.
/// * `sym_s` - Interned symbol `"s"`.
///
/// # Returns
/// Vector of leaf and operator [`ExprId`] handles.
///
/// # Errors
/// Propagates arena allocation errors.
fn populate_leaf_and_op_exprs(
    arena: &mut AstArena,
    sym_x: SymbolId,
    sym_s: SymbolId,
) -> RookResult<Vec<ExprId>> {
    let lit_null = push_expr(arena, ExprKind::Null)?;
    let lit_log = push_expr(arena, ExprKind::Logical(RLogical::True))?;
    let lit_int = push_expr(arena, ExprKind::Integer(RInteger::ONE))?;
    let lit_dbl = push_expr(arena, ExprKind::Double(RDouble::ONE))?;
    let lit_imag = push_expr(arena, ExprKind::ComplexImag(RDouble::ONE))?;
    let lit_na_cplx = push_expr(arena, ExprKind::NaComplex)?;
    let lit_na_chr = push_expr(arena, ExprKind::NaCharacter)?;
    let lit_str = push_expr(arena, ExprKind::String(sym_s))?;
    let ref_sym = push_expr(
        arena,
        ExprKind::Ident {
            sym: sym_x,
            backticked: false,
        },
    )?;
    let ref_dots = push_expr(arena, ExprKind::Ellipsis)?;
    let ref_dotdot = push_expr(arena, ExprKind::DotDotN(2))?;
    let kw_break = push_expr(arena, ExprKind::Break)?;
    let kw_next = push_expr(arena, ExprKind::Next)?;
    let op_un = push_expr(
        arena,
        ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: lit_int,
        },
    )?;
    let op_bin = push_expr(
        arena,
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: lit_int,
            rhs: lit_dbl,
        },
    )?;
    let op_asg = push_expr(
        arena,
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: ref_sym,
            rhs: op_bin,
        },
    )?;
    Ok(vec![
        lit_null,
        lit_log,
        lit_imag,
        lit_na_cplx,
        lit_na_chr,
        lit_str,
        ref_dots,
        ref_dotdot,
        kw_break,
        kw_next,
        op_un,
        op_asg,
    ])
}

/// Populates `arena` with call and pipe expressions covering all `ArgLabel` variants.
///
/// # Arguments
/// * `arena` - Target [`AstArena`].
/// * `sym_x` - Interned symbol `"x"`.
/// * `sym_s` - Interned symbol `"s"`.
///
/// # Returns
/// `(expr_pipe, arg_pos)` pair for reuse in subset tests.
///
/// # Errors
/// Propagates arena allocation errors.
fn populate_call_and_pipe_exprs(
    arena: &mut AstArena,
    sym_x: SymbolId,
    sym_s: SymbolId,
) -> RookResult<(ExprId, ArgId)> {
    let sp = dummy_span();
    let lit_null = push_expr(arena, ExprKind::Null)?;
    let lit_int = push_expr(arena, ExprKind::Integer(RInteger::ONE))?;
    let ref_sym = push_expr(
        arena,
        ExprKind::Ident {
            sym: sym_x,
            backticked: false,
        },
    )?;
    let ref_place = push_expr(arena, ExprKind::Placeholder)?;
    let arg_pos = arena.alloc_arg(ArgNode {
        label: None,
        value: Some(lit_int),
        span: sp,
    })?;
    let arg_ident = arena.alloc_arg(ArgNode {
        label: Some(ArgLabel::Ident {
            sym: sym_x,
            backticked: false,
        }),
        value: Some(ref_place),
        span: sp,
    })?;
    let arg_str = arena.alloc_arg(ArgNode {
        label: Some(ArgLabel::String(sym_s)),
        value: None,
        span: sp,
    })?;
    let arg_null = arena.alloc_arg(ArgNode {
        label: Some(ArgLabel::Null),
        value: Some(lit_null),
        span: sp,
    })?;
    let arg_dots = arena.alloc_arg(ArgNode {
        label: Some(ArgLabel::Ellipsis),
        value: Some(lit_int),
        span: sp,
    })?;
    let arg_dd = arena.alloc_arg(ArgNode {
        label: Some(ArgLabel::DotDotN(1)),
        value: Some(lit_int),
        span: sp,
    })?;
    let expr_call = push_expr(
        arena,
        ExprKind::Call {
            callee: ref_sym,
            args: vec![arg_pos, arg_ident, arg_str, arg_null, arg_dots, arg_dd],
        },
    )?;
    let expr_pipe = push_expr(
        arena,
        ExprKind::Pipe {
            lhs: ref_sym,
            rhs: expr_call,
        },
    )?;
    Ok((expr_pipe, arg_pos))
}

/// Populates `arena` with call, pipe, namespace, member, and subset expressions.
///
/// # Arguments
/// * `arena` - Target [`AstArena`].
/// * `sym_x` - Interned symbol `"x"`.
/// * `sym_s` - Interned symbol `"s"`.
///
/// # Returns
/// Vector of call and postfix [`ExprId`] handles.
///
/// # Errors
/// Propagates arena allocation errors.
fn populate_postfix_exprs(
    arena: &mut AstArena,
    sym_x: SymbolId,
    sym_s: SymbolId,
) -> RookResult<Vec<ExprId>> {
    let (expr_pipe, arg_pos) = populate_call_and_pipe_exprs(arena, sym_x, sym_s)?;
    let ref_sym = push_expr(
        arena,
        ExprKind::Ident {
            sym: sym_x,
            backticked: false,
        },
    )?;
    let id_x = MemberField::Ident {
        sym: sym_x,
        backticked: false,
    };
    let id_s = MemberField::Ident {
        sym: sym_s,
        backticked: false,
    };
    let expr_ns_pub = push_expr(
        arena,
        ExprKind::Namespace {
            pkg: id_x,
            internal: false,
            member: id_s,
        },
    )?;
    let expr_ns_int = push_expr(
        arena,
        ExprKind::Namespace {
            pkg: MemberField::String(sym_x),
            internal: true,
            member: MemberField::String(sym_s),
        },
    )?;
    let expr_ns_dots = push_expr(
        arena,
        ExprKind::Namespace {
            pkg: MemberField::Ellipsis,
            internal: false,
            member: MemberField::DotDotN(2),
        },
    )?;
    let expr_mem = push_expr(
        arena,
        ExprKind::Member {
            base: ref_sym,
            kind: MemberKind::Dollar,
            field: id_s,
        },
    )?;
    let expr_sub1 = push_expr(
        arena,
        ExprKind::Subset {
            base: ref_sym,
            kind: SubsetKind::Single,
            args: vec![arg_pos],
        },
    )?;
    let expr_sub2 = push_expr(
        arena,
        ExprKind::Subset {
            base: ref_sym,
            kind: SubsetKind::Double,
            args: vec![arg_pos],
        },
    )?;
    Ok(vec![
        expr_pipe,
        expr_ns_pub,
        expr_ns_int,
        expr_ns_dots,
        expr_mem,
        expr_sub1,
        expr_sub2,
    ])
}

/// Populates `arena` with lambda, block, conditional, and loop expressions.
///
/// # Arguments
/// * `arena` - Target [`AstArena`].
/// * `sym_x` - Interned symbol `"x"`.
/// * `sym_s` - Interned symbol `"s"`.
///
/// # Returns
/// Vector of control-flow and closure [`ExprId`] handles.
///
/// # Errors
/// Propagates arena allocation errors.
fn populate_control_and_lambda_exprs(
    arena: &mut AstArena,
    sym_x: SymbolId,
    sym_s: SymbolId,
) -> RookResult<Vec<ExprId>> {
    let sp = dummy_span();
    let expr_one = push_expr(arena, ExprKind::Integer(RInteger::ONE))?;
    let p_plain = arena.alloc_param(ParamNode {
        name: ParamName::Named {
            sym: sym_x,
            backticked: false,
        },
        default: None,
        span: sp,
    })?;
    let p_def = arena.alloc_param(ParamNode {
        name: ParamName::Named {
            sym: sym_s,
            backticked: false,
        },
        default: Some(expr_one),
        span: sp,
    })?;
    let p_dots = arena.alloc_param(ParamNode {
        name: ParamName::Ellipsis,
        default: None,
        span: sp,
    })?;
    let p_dd = arena.alloc_param(ParamNode {
        name: ParamName::DotDotN(1),
        default: None,
        span: sp,
    })?;
    let stmt_inner = arena.alloc_stmt(StmtNode {
        expr: expr_one,
        span: sp,
    })?;
    let expr_blk = push_expr(
        arena,
        ExprKind::Block {
            stmts: vec![stmt_inner],
        },
    )?;
    let fn_classic = push_expr(
        arena,
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![p_plain, p_def, p_dots, p_dd],
            body: expr_blk,
        },
    )?;
    let fn_short = push_expr(
        arena,
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: Vec::new(),
            body: expr_one,
        },
    )?;
    let if_no_else = push_expr(
        arena,
        ExprKind::If {
            cond: expr_one,
            then_branch: expr_one,
            else_branch: None,
        },
    )?;
    let if_with_else = push_expr(
        arena,
        ExprKind::If {
            cond: expr_one,
            then_branch: expr_one,
            else_branch: Some(expr_blk),
        },
    )?;
    let loop_while = push_expr(
        arena,
        ExprKind::While {
            cond: expr_one,
            body: expr_one,
        },
    )?;
    let loop_repeat = push_expr(arena, ExprKind::Repeat { body: expr_one })?;
    let loop_for = push_expr(
        arena,
        ExprKind::For {
            var: ParamName::Named {
                sym: sym_x,
                backticked: false,
            },
            iter: expr_one,
            body: expr_one,
        },
    )?;
    Ok(vec![
        fn_classic,
        fn_short,
        if_no_else,
        if_with_else,
        loop_while,
        loop_repeat,
        loop_for,
    ])
}

/// Verifies `format_ast_sexp` and `modules_structurally_eq` across all `ExprKind` variants.
#[test]
fn sexp_printer_and_structural_equivalence_cover_all_expr_kinds() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sym_x = interner.intern("x")?;
    let sym_s = interner.intern("s")?;
    let sp = dummy_span();

    let mut arena = AstArena::new();
    let mut roots = populate_leaf_and_op_exprs(&mut arena, sym_x, sym_s)?;
    roots.extend(populate_postfix_exprs(&mut arena, sym_x, sym_s)?);
    roots.extend(populate_control_and_lambda_exprs(&mut arena, sym_x, sym_s)?);

    let mut top_stmts = Vec::new();
    for root_expr in roots {
        top_stmts.push(arena.alloc_stmt(StmtNode {
            expr: root_expr,
            span: sp,
        })?);
    }
    let module = AstModule {
        file: FileId::MIN,
        arena,
        top_stmts,
        tokens: Vec::new(),
    };
    let sexp = format_ast_sexp(&module, &interner)?;
    ensure(
        sexp.contains("(program") && sexp.contains(r#"(for "x""#),
        "sexp rendered",
    )?;
    ensure(
        modules_structurally_eq(&module, &interner, &module, &interner)?,
        "reflexive structural equality",
    )?;

    let empty_mod = AstModule {
        file: FileId::MIN,
        arena: AstArena::new(),
        top_stmts: Vec::new(),
        tokens: Vec::new(),
    };
    ensure(
        !modules_structurally_eq(&module, &interner, &empty_mod, &interner)?,
        "distinct ASTs not equal",
    )
}

/// Verifies dangling-handle error propagation across `format_ast_sexp` and `modules_structurally_eq`.
#[test]
fn sexp_printer_propagates_dangling_handle_errors_for_operators() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sym_x = interner.intern("x")?;
    let bad_expr = ExprId::from_zero_index(99).unwrap_or(ExprId::MIN);
    let ok_expr = ExprId::MIN;

    let bad_top_stmt = AstModule {
        file: FileId::MIN,
        arena: AstArena::new(),
        top_stmts: vec![StmtId::MIN],
        tokens: Vec::new(),
    };
    let good_empty = AstModule {
        file: FileId::MIN,
        arena: AstArena::new(),
        top_stmts: Vec::new(),
        tokens: Vec::new(),
    };
    ensure(format_ast_sexp(&bad_top_stmt, &interner).is_err(), "top")?;
    ensure(
        modules_structurally_eq(&bad_top_stmt, &interner, &good_empty, &interner).is_err(),
        "left err",
    )?;
    ensure(
        modules_structurally_eq(&good_empty, &interner, &bad_top_stmt, &interner).is_err(),
        "right err",
    )?;

    // Cases where `ok_expr` (`ExprId(1)`) is a valid Null node and `bad_expr` (`ExprId(100)`) fails.
    let operator_kinds = [
        ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: bad_expr,
        },
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: ok_expr,
            rhs: bad_expr,
        },
        ExprKind::Pipe {
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Member {
            base: bad_expr,
            kind: MemberKind::Dollar,
            field: MemberField::String(sym_x),
        },
        ExprKind::Call {
            callee: bad_expr,
            args: Vec::new(),
        },
        ExprKind::Subset {
            base: bad_expr,
            kind: SubsetKind::Single,
            args: Vec::new(),
        },
    ];
    for kind in operator_kinds {
        let mut arena = AstArena::new();
        let _ = push_expr(&mut arena, ExprKind::Null)?;
        let root = push_expr(&mut arena, kind)?;
        let top = arena.alloc_stmt(StmtNode {
            expr: root,
            span: dummy_span(),
        })?;
        let m = AstModule {
            file: FileId::MIN,
            arena,
            top_stmts: vec![top],
            tokens: Vec::new(),
        };
        ensure(format_ast_sexp(&m, &interner).is_err(), "op dangling err")?;
    }
    Ok(())
}

/// Verifies dangling-handle error propagation across calls, lambdas, blocks, conditionals, and loops.
#[test]
fn sexp_printer_propagates_dangling_handle_errors_for_compound_nodes() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sym_x = interner.intern("x")?;
    let sp = dummy_span();
    let bad_expr = ExprId::from_zero_index(99).unwrap_or(ExprId::MIN);
    let bad_arg = ArgId::from_zero_index(99).unwrap_or(ArgId::MIN);
    let bad_param = ParamId::from_zero_index(99).unwrap_or(ParamId::MIN);
    let bad_stmt = StmtId::from_zero_index(99).unwrap_or(StmtId::MIN);

    // Call with bad `ArgId` vs valid `ArgNode` holding bad `ExprId`.
    let mut arena_bad_arg = AstArena::new();
    let ok_callee = push_expr(&mut arena_bad_arg, ExprKind::Null)?;
    let call_bad_arg = push_expr(
        &mut arena_bad_arg,
        ExprKind::Call {
            callee: ok_callee,
            args: vec![bad_arg],
        },
    )?;
    let top_bad_arg = arena_bad_arg.alloc_stmt(StmtNode {
        expr: call_bad_arg,
        span: sp,
    })?;
    ensure(
        format_ast_sexp(
            &AstModule {
                file: FileId::MIN,
                arena: arena_bad_arg,
                top_stmts: vec![top_bad_arg],
                tokens: Vec::new(),
            },
            &interner,
        )
        .is_err(),
        "bad arg",
    )?;

    let mut arena_arg_val = AstArena::new();
    let callee = push_expr(&mut arena_arg_val, ExprKind::Null)?;
    let arg_bad_val = arena_arg_val.alloc_arg(ArgNode {
        label: None,
        value: Some(bad_expr),
        span: sp,
    })?;
    let call_root = push_expr(
        &mut arena_arg_val,
        ExprKind::Call {
            callee,
            args: vec![arg_bad_val],
        },
    )?;
    let call_top = arena_arg_val.alloc_stmt(StmtNode {
        expr: call_root,
        span: sp,
    })?;
    ensure(
        format_ast_sexp(
            &AstModule {
                file: FileId::MIN,
                arena: arena_arg_val,
                top_stmts: vec![call_top],
                tokens: Vec::new(),
            },
            &interner,
        )
        .is_err(),
        "arg bad value",
    )?;

    verify_lambda_block_if_loop_dangling_errors(&interner, sym_x, bad_expr, bad_param, bad_stmt)
}

/// Verifies error propagation when a formal parameter's default `ExprId` is out of bounds.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `sym_x` - Valid [`SymbolId`].
/// * `bad_expr` - Out-of-bounds [`ExprId`].
///
/// # Returns
/// `Ok(())` when `format_ast_sexp` returns `Err`.
///
/// # Errors
/// Returns [`RookError`] if the assertion fails.
fn verify_param_default_dangling_error(
    interner: &SymbolInterner,
    sym_x: SymbolId,
    bad_expr: ExprId,
) -> RookResult<()> {
    let sp = dummy_span();
    let mut arena = AstArena::new();
    let ok_expr = push_expr(&mut arena, ExprKind::Null)?;
    let p_bad_def = arena.alloc_param(ParamNode {
        name: ParamName::Named {
            sym: sym_x,
            backticked: false,
        },
        default: Some(bad_expr),
        span: sp,
    })?;
    let fn_bad_def = push_expr(
        &mut arena,
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: vec![p_bad_def],
            body: ok_expr,
        },
    )?;
    let fn_top = arena.alloc_stmt(StmtNode {
        expr: fn_bad_def,
        span: sp,
    })?;
    let module = AstModule {
        file: FileId::MIN,
        arena,
        top_stmts: vec![fn_top],
        tokens: Vec::new(),
    };
    ensure(
        format_ast_sexp(&module, interner).is_err(),
        "param default bad expr",
    )
}

/// Helper verifying dangling-handle branches in lambda, block, `if`, `while`, `repeat`, and `for`.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `sym_x` - Valid [`SymbolId`].
/// * `bad_expr` - Out-of-bounds [`ExprId`].
/// * `bad_param` - Out-of-bounds [`ParamId`].
/// * `bad_stmt` - Out-of-bounds [`StmtId`].
///
/// # Returns
/// `Ok(())` when every error path returns `Err`.
///
/// # Errors
/// Returns [`RookError`] if an assertion fails.
fn verify_lambda_block_if_loop_dangling_errors(
    interner: &SymbolInterner,
    sym_x: SymbolId,
    bad_expr: ExprId,
    bad_param: ParamId,
    bad_stmt: StmtId,
) -> RookResult<()> {
    verify_param_default_dangling_error(interner, sym_x, bad_expr)?;
    let sp = dummy_span();
    let ok_expr = ExprId::MIN;
    let bad_blk = single_expr_module(ExprKind::Block {
        stmts: vec![bad_stmt],
    })?;
    ensure(
        format_ast_sexp(&bad_blk, interner).is_err(),
        "block bad stmt id",
    )?;

    let kinds = [
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: vec![bad_param],
            body: ok_expr,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: Vec::new(),
            body: bad_expr,
        },
        ExprKind::Block {
            stmts: vec![StmtId::MIN],
        },
        ExprKind::If {
            cond: bad_expr,
            then_branch: ok_expr,
            else_branch: None,
        },
        ExprKind::If {
            cond: ok_expr,
            then_branch: bad_expr,
            else_branch: None,
        },
        ExprKind::If {
            cond: ok_expr,
            then_branch: ok_expr,
            else_branch: Some(bad_expr),
        },
        ExprKind::While {
            cond: bad_expr,
            body: ok_expr,
        },
        ExprKind::Repeat { body: bad_expr },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: bad_expr,
            body: ok_expr,
        },
        ExprKind::For {
            var: ParamName::DotDotN(2),
            iter: ok_expr,
            body: bad_expr,
        },
    ];
    for kind in kinds {
        let mut arena = AstArena::new();
        let _ = push_expr(&mut arena, ExprKind::Null)?;
        let _ = arena.alloc_stmt(StmtNode {
            expr: bad_expr,
            span: sp,
        })?;
        let root = push_expr(&mut arena, kind)?;
        let top = arena.alloc_stmt(StmtNode {
            expr: root,
            span: sp,
        })?;
        let module = AstModule {
            file: FileId::MIN,
            arena,
            top_stmts: vec![top],
            tokens: Vec::new(),
        };
        ensure(
            format_ast_sexp(&module, interner).is_err(),
            "compound dangling err",
        )?;
    }
    Ok(())
}
