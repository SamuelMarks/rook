// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex LHS replacement canonicalization, setter interner capacity, and replacement error tests.

use super::{assert_module_err, push_a, push_e, test_err};
use rook_ast::{
    ArgLabel, AssignOp, AstArena, AstModule, ExprKind, ExprNode, LambdaFlavor, MemberField,
    MemberKind, ParamName, ParamNode, StmtNode, SubsetKind, UnaryOp,
};
use rook_core::{ArgId, BindingId, BytePos, ExprId, FileId, RInteger, Span, SymbolId};
use rook_error::{RookResult, ensure};
use rook_parser::parse_source;
use rook_sema::{
    ReplacementAccessor, ReplacementRequest, ReplacementTempGen, ScopeGraph,
    canonicalize_replacement, extract_replacement_base_symbol, resolve_ast,
};
use rook_source::SymbolInterner;

/// Verifies nested complex LHS replacement canonicalization (`f(g(x, i), j) <- rhs`), super replacement,
/// namespace/slot/string accessors, and zero `*tmp*` leakage into `ScopeGraph`.
#[test]
fn complex_replacement_canonicalization_preserves_order_and_hides_temps() -> RookResult<()> {
    let src = r#"
        x <- c(1L, 2L, 3L)
        names(x)[1L] <- 'first'
        attr(x, 'meta')$slot_a@s4_slot[[2L]] <- 99L
        pkg::names(x) <- 'a'
        pkg:::names(x) <- 'b'
        x$`...` <- 1L
        x$`..1` <- 2L
        "x"[1L, ] <<- 42L
        f <- function() {
            new_local[1L] <- 10L
        }
    "#;
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let sema = resolve_ast(ast, &mut interner)?;

    ensure(
        interner.lookup("*tmp*").is_none(),
        "zero *tmp* symbol leaked!",
    )?;
    ensure(
        sema.replacements.len() == 8,
        "all 8 complex replacements canonicalized",
    )?;

    let mut saw_four_step = false;
    let mut saw_ns_internal = false;
    let mut saw_super_repl = false;

    for repl in sema.replacements.values() {
        ensure(repl.rhs_temp.raw() >= 1, "valid rhs_temp")?;
        ensure(!repl.rhs_temp.to_string().is_empty(), "temp display")?;
        if repl.is_super {
            saw_super_repl = true;
        }
        if repl.steps.len() == 4 {
            saw_four_step = true;
            for (idx, step) in repl.steps.iter().enumerate() {
                if idx < 3 {
                    ensure(
                        step.extracted_receiver.is_some(),
                        "inner step extracts getter",
                    )?;
                } else {
                    ensure(
                        step.extracted_receiver.is_none(),
                        "outermost step skips getter",
                    )?;
                }
            }
        }
        for step in &repl.steps {
            if matches!(
                step.accessor,
                ReplacementAccessor::NamespaceCall { internal: true, .. }
            ) {
                saw_ns_internal = true;
            }
        }
    }

    ensure(
        saw_four_step && saw_ns_internal && saw_super_repl,
        "4-layer, pkg:::names<-, and super replacement <<- verified",
    )
}

/// Covers synthetic malformed AST replacement targets and bare-symbol rejection in `canonicalize_replacement`.
#[test]
fn synthetic_invalid_replacement_targets_return_sema_errors() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let mut arena = AstArena::new();
    let sym_x = interner.intern("x")?;
    let sym_f = interner.intern("f")?;
    let id_x = push_e(
        &mut arena,
        ExprKind::Ident {
            sym: sym_x,
            backticked: false,
        },
        sp,
    )?;
    let lit_1 = push_e(&mut arena, ExprKind::Integer(RInteger::ONE), sp)?;
    let id_f = push_e(
        &mut arena,
        ExprKind::Ident {
            sym: sym_f,
            backticked: false,
        },
        sp,
    )?;
    let zero_arg_call = push_e(
        &mut arena,
        ExprKind::Call {
            callee: id_f,
            args: Vec::new(),
        },
        sp,
    )?;
    let empty_arg = push_a(&mut arena, None, None, sp)?;
    let empty_recv_call = push_e(
        &mut arena,
        ExprKind::Call {
            callee: id_f,
            args: vec![empty_arg],
        },
        sp,
    )?;
    let arg_x = push_a(&mut arena, Some(ArgLabel::Null), Some(id_x), sp)?;
    let bad_callee_call = push_e(
        &mut arena,
        ExprKind::Call {
            callee: lit_1,
            args: vec![arg_x],
        },
        sp,
    )?;

    ensure(
        extract_replacement_base_symbol(&arena, id_x, &mut interner)? == sym_x,
        "valid base symbol extracted",
    )?;
    ensure(
        extract_replacement_base_symbol(&arena, lit_1, &mut interner).is_err()
            && extract_replacement_base_symbol(&arena, zero_arg_call, &mut interner).is_err()
            && extract_replacement_base_symbol(&arena, empty_recv_call, &mut interner).is_err()
            && extract_replacement_base_symbol(&arena, bad_callee_call, &mut interner).is_err(),
        "invalid replacement targets rejected",
    )?;

    let mut tgen = ReplacementTempGen::new();
    ensure(
        canonicalize_replacement(
            &arena,
            ReplacementRequest {
                assign_expr: lit_1,
                target: id_x,
                rhs_expr: lit_1,
                is_super: false,
                base_binding: BindingId::MIN,
            },
            &mut tgen,
            &mut interner,
        )
        .is_err(),
        "bare symbol rejected by canonicalize_replacement",
    )
}

/// Covers `SymbolInterner` capacity limits across `ScopeGraph`, `SemaBuilder`, and `replacement`.
#[test]
fn interner_capacity_limits_propagate_cleanly() -> RookResult<()> {
    let mut lim0 = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(ScopeGraph::new(&mut lim0).is_err(), "base symbols cap err")?;

    let mut probe = SymbolInterner::new();
    let _ = ScopeGraph::new(&mut probe)?;
    let base_count = u32::try_from(probe.len()).map_err(|_| test_err("u32"))?;

    let mut lim_pkg = SymbolInterner::with_buckets_and_limit(2, base_count);
    ensure(
        ScopeGraph::with_package_imports(&mut lim_pkg, &[("custom_pkg", &["custom_export"])])
            .is_err(),
        "pkg_name cap err",
    )?;
    let mut lim_exp = SymbolInterner::with_buckets_and_limit(2, base_count.saturating_add(1));
    ensure(
        ScopeGraph::with_package_imports(&mut lim_exp, &[("custom_pkg", &["custom_export"])])
            .is_err(),
        "export_name cap err",
    )?;

    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let mut empty_arena = AstArena::new();
    let ok_lit = empty_arena.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let ok_stmt = empty_arena.alloc_stmt(StmtNode {
        expr: ok_lit,
        span: sp,
    })?;
    let minimal_mod = AstModule {
        file: FileId::MIN,
        arena: empty_arena,
        tokens: Vec::new(),
        top_stmts: vec![ok_stmt],
    };
    let mut lim_scope_in_run = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        resolve_ast(minimal_mod, &mut lim_scope_in_run).is_err(),
        "SemaBuilder ScopeGraph cap err",
    )?;

    verify_dots_and_replacement_capacity_errors(base_count, sp)
}

/// Tests `...`, `..n`, and `"<getter><-"` interner exhaustion paths in `analyzer` and `replacement`.
///
/// # Arguments
/// * `after_formula_cap` - Exact symbol count after `DEFAULT_BASE_SYMBOLS` + `"formula"`.
/// * `sp` - Synthetic [`Span`].
///
/// # Returns
/// `Ok(())` when every exhaustion point returns `Err`.
///
/// # Errors
/// Propagates unexpected success or setup errors.
fn verify_dots_and_replacement_capacity_errors(after_formula_cap: u32, sp: Span) -> RookResult<()> {
    for kind in [ExprKind::Ellipsis, ExprKind::DotDotN(4)] {
        let mut ar = AstArena::new();
        let e = ar.alloc_expr(ExprNode {
            kind,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let s = ar.alloc_stmt(StmtNode { expr: e, span: sp })?;
        let m = AstModule {
            file: FileId::MIN,
            arena: ar,
            tokens: Vec::new(),
            top_stmts: vec![s],
        };
        let mut lim = SymbolInterner::with_buckets_and_limit(2, after_formula_cap);
        ensure(resolve_ast(m, &mut lim).is_err(), "dots read cap err")?;
    }

    for pname in [ParamName::Ellipsis, ParamName::DotDotN(4)] {
        let mut ar = AstArena::new();
        let body = ar.alloc_expr(ExprNode {
            kind: ExprKind::Null,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let p = ar.alloc_param(ParamNode {
            name: pname,
            default: None,
            span: sp,
        })?;
        let lam = ar.alloc_expr(ExprNode {
            kind: ExprKind::Lambda {
                flavor: LambdaFlavor::Shorthand,
                params: vec![p],
                body,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let s = ar.alloc_stmt(StmtNode {
            expr: lam,
            span: sp,
        })?;
        let m = AstModule {
            file: FileId::MIN,
            arena: ar,
            tokens: Vec::new(),
            top_stmts: vec![s],
        };
        let mut lim = SymbolInterner::with_buckets_and_limit(2, after_formula_cap);
        ensure(resolve_ast(m, &mut lim).is_err(), "lambda param cap err")?;

        let mut ar2 = AstArena::new();
        let n2 = ar2.alloc_expr(ExprNode {
            kind: ExprKind::Null,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let fl = ar2.alloc_expr(ExprNode {
            kind: ExprKind::For {
                var: pname,
                iter: n2,
                body: n2,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let s2 = ar2.alloc_stmt(StmtNode { expr: fl, span: sp })?;
        let m2 = AstModule {
            file: FileId::MIN,
            arena: ar2,
            tokens: Vec::new(),
            top_stmts: vec![s2],
        };
        let mut lim2 = SymbolInterner::with_buckets_and_limit(2, after_formula_cap);
        ensure(resolve_ast(m2, &mut lim2).is_err(), "for var cap err")?;
    }

    let mut lim_set =
        SymbolInterner::with_buckets_and_limit(2, after_formula_cap.saturating_add(2));
    let ast_set = parse_source(FileId::MIN, "myfun(x) <- 1L", &mut lim_set)?;
    ensure(
        resolve_ast(ast_set, &mut lim_set).is_err(),
        "myfun<- setter cap err",
    )?;

    verify_replacement_member_field_dots(sp)
}

/// Covers `MemberField::Ellipsis` and `MemberField::DotDotN` inside `replacement.rs`.
///
/// # Arguments
/// * `sp` - Synthetic [`Span`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unexpected errors.
fn verify_replacement_member_field_dots(sp: Span) -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sym_x = interner.intern("x")?;
    for mf in [MemberField::Ellipsis, MemberField::DotDotN(3)] {
        let mut ar = AstArena::new();
        let id_x = ar.alloc_expr(ExprNode {
            kind: ExprKind::Ident {
                sym: sym_x,
                backticked: false,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let rhs = ar.alloc_expr(ExprNode {
            kind: ExprKind::Null,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let mem = ar.alloc_expr(ExprNode {
            kind: ExprKind::Member {
                base: id_x,
                kind: MemberKind::Dollar,
                field: mf,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let asg = ar.alloc_expr(ExprNode {
            kind: ExprKind::Assign {
                op: AssignOp::Left,
                lhs: mem,
                rhs,
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let s = ar.alloc_stmt(StmtNode {
            expr: asg,
            span: sp,
        })?;
        let m = AstModule {
            file: FileId::MIN,
            arena: ar,
            tokens: Vec::new(),
            top_stmts: vec![s],
        };
        let _ = resolve_ast(m, &mut interner)?;
    }
    Ok(())
}

/// Verifies `canonicalize_replacement`, `analyze_assign`, and namespace setter capacity error propagation.
#[test]
fn dangling_replacement_and_setter_handles_propagate_errors() -> RookResult<()> {
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(1))?;
    let mut interner = SymbolInterner::new();
    let mut ar = AstArena::new();
    let ok = push_e(&mut ar, ExprKind::Null, sp)?;
    let bad_arg = ArgId::from_raw(55_555).ok_or_else(|| test_err("arg"))?;
    let bad_expr = ExprId::from_raw(55_555).ok_or_else(|| test_err("expr"))?;
    let bad_sym = SymbolId::from_raw(55_555).ok_or_else(|| test_err("sym"))?;
    let mut tgen = ReplacementTempGen::new();
    let sym_x = interner.intern("x")?;
    let id_x = push_e(&mut ar, ExprKind::String(sym_x), sp)?;
    let a_x = push_a(&mut ar, None, Some(id_x), sp)?;
    let sub_bad_arg = push_e(
        &mut ar,
        ExprKind::Subset {
            base: id_x,
            kind: SubsetKind::Single,
            args: vec![bad_arg],
        },
        sp,
    )?;
    let call_bad_callee = push_e(
        &mut ar,
        ExprKind::Call {
            callee: bad_expr,
            args: vec![a_x],
        },
        sp,
    )?;
    let bad_sym_fn = push_e(&mut ar, ExprKind::String(bad_sym), sp)?;
    let call_bad_sym = push_e(
        &mut ar,
        ExprKind::Call {
            callee: bad_sym_fn,
            args: vec![a_x],
        },
        sp,
    )?;
    let call_bad_first_arg = push_e(
        &mut ar,
        ExprKind::Call {
            callee: id_x,
            args: vec![bad_arg],
        },
        sp,
    )?;

    ensure(
        extract_replacement_base_symbol(&ar, call_bad_first_arg, &mut interner).is_err(),
        "extract bad first ArgId",
    )?;
    for target in [bad_expr, sub_bad_arg, call_bad_callee, call_bad_sym] {
        ensure(
            canonicalize_replacement(
                &ar,
                ReplacementRequest {
                    assign_expr: ok,
                    target,
                    rhs_expr: ok,
                    is_super: false,
                    base_binding: BindingId::MIN,
                },
                &mut tgen,
                &mut interner,
            )
            .is_err(),
            "canonicalize_replacement dangling target err",
        )?;
    }

    verify_assign_and_namespace_replacement_errors(
        &ar,
        (ok, sub_bad_arg, bad_expr),
        sp,
        &mut interner,
    )
}

/// Covers `analyze_assign` target/canonicalize errors, dynamic-callee call error, and namespace replacement capacity limits.
///
/// # Arguments
/// * `ar` - Shared [`AstArena`].
/// * `ids` - Tuple of `(ok, sub_bad_arg, bad_expr)`.
/// * `sp` - Source [`Span`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all error paths trigger cleanly.
///
/// # Errors
/// Returns an error if any invalid case unexpectedly succeeds.
fn verify_assign_and_namespace_replacement_errors(
    ar: &AstArena,
    ids: (ExprId, ExprId, ExprId),
    sp: Span,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    let (ok, sub_bad_arg, bad_expr) = ids;

    let mut ar1 = ar.clone();
    let asg_bad_tgt = push_e(
        &mut ar1,
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: sub_bad_arg,
            rhs: ok,
        },
        sp,
    )?;
    let st1 = ar1.alloc_stmt(StmtNode {
        expr: asg_bad_tgt,
        span: sp,
    })?;
    assert_module_err(ar1, vec![st1], interner)?;

    let mut ar2 = ar.clone();
    let dyn_bad_callee = push_e(
        &mut ar2,
        ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: bad_expr,
        },
        sp,
    )?;
    let call_dyn_bad = push_e(
        &mut ar2,
        ExprKind::Call {
            callee: dyn_bad_callee,
            args: Vec::new(),
        },
        sp,
    )?;
    let st2 = ar2.alloc_stmt(StmtNode {
        expr: call_dyn_bad,
        span: sp,
    })?;
    assert_module_err(ar2, vec![st2], interner)?;

    let mut probe = SymbolInterner::new();
    let _ = parse_source(FileId::MIN, "myfun(x) <- 1L", &mut probe)?;
    let _ = ScopeGraph::new(&mut probe)?;
    let _ = probe.intern("formula")?;
    let exact_before_setter = u32::try_from(probe.len()).map_err(|_| test_err("u32"))?;
    let mut lim = SymbolInterner::with_buckets_and_limit(2, exact_before_setter);
    let ast_exact = parse_source(FileId::MIN, "myfun(x) <- 1L", &mut lim)?;
    ensure(
        resolve_ast(ast_exact, &mut lim).is_err(),
        "exact setter cap err in analyze_assign",
    )?;

    verify_namespace_setter_capacity_limits(sp)
}

/// Covers `member_field_symbol` and `intern_setter_symbol` capacity errors on `x$...` and `...::..5(x) <- 1`.
///
/// # Arguments
/// * `sp` - Source [`Span`].
///
/// # Returns
/// `Ok(())` when all capacity limits trigger cleanly.
///
/// # Errors
/// Returns an error if any capacity limit unexpectedly succeeds.
fn verify_namespace_setter_capacity_limits(sp: Span) -> RookResult<()> {
    let mut lim_mem = SymbolInterner::with_buckets_and_limit(2, 1);
    let sx = lim_mem.intern("x")?;
    let mut ar_m = AstArena::new();
    let ix = push_e(&mut ar_m, ExprKind::String(sx), sp)?;
    let mem_dots = push_e(
        &mut ar_m,
        ExprKind::Member {
            base: ix,
            kind: MemberKind::Dollar,
            field: MemberField::Ellipsis,
        },
        sp,
    )?;
    ensure(
        extract_replacement_base_symbol(&ar_m, mem_dots, &mut lim_mem).is_err(),
        "member_field_symbol cap err in peel",
    )?;

    for cap in [1_u32, 2_u32, 3_u32] {
        let mut lim = SymbolInterner::with_buckets_and_limit(2, cap);
        let sym_x = lim.intern("x")?;
        let mut ar = AstArena::new();
        let x_node = push_e(&mut ar, ExprKind::String(sym_x), sp)?;
        let ok = push_e(&mut ar, ExprKind::Null, sp)?;
        let a_x = push_a(&mut ar, None, Some(x_node), sp)?;
        let ns_callee = push_e(
            &mut ar,
            ExprKind::Namespace {
                pkg: MemberField::Ellipsis,
                internal: false,
                member: MemberField::DotDotN(5),
            },
            sp,
        )?;
        let ns_call = push_e(
            &mut ar,
            ExprKind::Call {
                callee: ns_callee,
                args: vec![a_x],
            },
            sp,
        )?;
        let mut tgen = ReplacementTempGen::new();
        ensure(
            canonicalize_replacement(
                &ar,
                ReplacementRequest {
                    assign_expr: ok,
                    target: ns_call,
                    rhs_expr: ok,
                    is_super: false,
                    base_binding: BindingId::MIN,
                },
                &mut tgen,
                &mut lim,
            )
            .is_err(),
            "namespace setter cap err",
        )?;
    }
    Ok(())
}
