// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 5-axis algebraic semilattice laws, handle bounds, and malformed AST handle propagation tests.

use super::{analyze_src, assert_module_err, push_a, push_e, test_err};
use rook_ast::{
    ArgLabel, AssignOp, AstArena, AstModule, BinaryOp, ExprKind, ExprNode, LambdaFlavor,
    MemberField, MemberKind, ParamName, ParamNode, StmtNode, SubsetKind, UnaryOp,
};
use rook_core::{
    ArgId, BindingId, BytePos, DimExtent, ExprId, FileId, MAX_ARRAY_RANK, ParamId, RInteger, Rank,
    ScopeId, Span, StmtId, SymbolId,
};
use rook_error::{RookResult, ensure};
use rook_sema::{
    BaseBuiltinClass, BindingCategory, CowState, NaState, ObjectState, RDataType, RTypeLattice,
    ReplacementTempGen, ReplacementTempId, ScopeGraph, ShapeDims, ShapeState, resolve_ast,
};
use rook_source::SymbolInterner;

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
        RDataType::Raw.promote_concat(RDataType::Int) == RDataType::Int
            && RDataType::Int.promote_concat(RDataType::Raw) == RDataType::Int
            && RDataType::Bottom.promote_concat(RDataType::Int) == RDataType::Bottom
            && RDataType::Int.promote_concat(RDataType::Bottom) == RDataType::Bottom
            && RDataType::Int.promote_arithmetic(RDataType::Complex) == RDataType::Complex
            && RDataType::Complex.promote_arithmetic(RDataType::Double) == RDataType::Complex
            && RDataType::Double.promote_arithmetic(RDataType::Logical) == RDataType::Double
            && RDataType::Bottom.promote_arithmetic(RDataType::Int) == RDataType::Bottom
            && RDataType::Int.promote_arithmetic(RDataType::Bottom) == RDataType::Bottom,
        "RDataType promotions hold",
    )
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
            == ShapeState::KnownLen(DimExtent::ZERO)
            && ShapeState::KnownLen(DimExtent::new(2))
                .recycle_binary(&ShapeState::KnownLen(DimExtent::new(6)))
                == ShapeState::KnownLen(DimExtent::new(6)),
        "recycle_binary cases",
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
    let ph_stmt = ph_arena.alloc_stmt(StmtNode {
        expr: ph_expr,
        span: sp,
    })?;
    let ph_mod = AstModule {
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
            == BindingCategory::UnknownDynamic
            && BindingCategory::NonCallableKnown.join(BindingCategory::NonCallableKnown)
                == BindingCategory::NonCallableKnown,
        "BindingCategory joins",
    )?;
    ensure(
        ReplacementTempGen::default().fresh() == ReplacementTempId::MIN,
        "default temp gen",
    )?;
    let _ = BaseBuiltinClass::StrictPureOrWarn;
    let _ = ScopeGraph::new(&mut interner)?;
    Ok(())
}

/// Exhaustively verifies `?` error propagation on dangling expression and demand-walker handles.
#[test]
fn dangling_expr_and_demand_walker_handles_propagate_errors() -> RookResult<()> {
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
    verify_dangling_demand_walker(
        sp,
        &mut interner,
        (bad_expr, bad_arg, bad_param, bad_stmt, bad_sym),
        sym_sub,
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

/// Covers `DemandWalker` dangling-handle propagation paths.
///
/// # Arguments
/// * `sp` - Synthetic [`Span`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `bad` - Tuple of `(bad_expr, bad_arg, bad_param, bad_stmt, bad_sym)`.
/// * `sym_sub` - Interned `"substitute"` [`SymbolId`].
///
/// # Returns
/// `Ok(())` when every malformed body returns `Err`.
///
/// # Errors
/// Returns an error if any malformed case unexpectedly succeeds.
fn verify_dangling_demand_walker(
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

    let mut ar_root = base_ar;
    run_dangling_lambda_body(&mut ar_root, bad_expr, sp, interner)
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
