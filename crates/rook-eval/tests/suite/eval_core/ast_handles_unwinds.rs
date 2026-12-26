// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exhaustive arena/symbol `?` propagation tests for `lower_ast.rs` and oversized `CompactSeq` /
//! `tryCatch(..., warning = ...)` error-unwind tests across `rook-eval`.

use rook_ast::{
    ArgLabel, ArgNode, AssignOp, AstArena, AstModule, BinaryOp, ExprKind, ExprNode, LambdaFlavor,
    MemberField, MemberKind, ParamName, ParamNode, SubsetKind, UnaryOp,
};
use rook_core::{ArgId, BytePos, ExprId, FileId, ParamId, Span, StmtId, SymbolId};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::lower_ast::lower_expr;
use rook_eval::value::{CompactSeqMode, RAttrs, RVal};
use rook_eval::vm::Vm;
use rook_rt::CompactSeqDesc;
use rook_source::SymbolInterner;
use std::rc::Rc;

/// Appends dangling-ID assignment, namespace, and member [`ExprKind`] nodes to `kinds`.
///
/// # Arguments
/// * `kinds` - Destination [`ExprKind`] vector.
/// * `ok_expr` - Valid `Null` [`ExprId`].
/// * `bad_expr` - Out-of-bounds [`ExprId`].
/// * `bad_sym` - Uninterned [`SymbolId`].
fn append_bad_assign_namespace_and_member_kinds(
    kinds: &mut Vec<ExprKind>,
    ok_expr: ExprId,
    bad_expr: ExprId,
    bad_sym: SymbolId,
) {
    kinds.extend([
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: ok_expr,
            rhs: bad_expr,
        },
        ExprKind::Namespace {
            pkg: MemberField::Ident {
                sym: bad_sym,
                backticked: false,
            },
            internal: false,
            member: MemberField::Ellipsis,
        },
        ExprKind::Namespace {
            pkg: MemberField::Ellipsis,
            internal: false,
            member: MemberField::String(bad_sym),
        },
        ExprKind::Member {
            base: ok_expr,
            kind: MemberKind::Dollar,
            field: MemberField::Ident {
                sym: bad_sym,
                backticked: false,
            },
        },
        ExprKind::Member {
            base: bad_expr,
            kind: MemberKind::Dollar,
            field: MemberField::Ellipsis,
        },
    ]);
}

/// Builds operator, pipe, assignment, namespace, and member [`ExprKind`] nodes with dangling IDs.
///
/// # Arguments
/// * `arena` - Target [`AstArena`].
/// * `sp` - Dummy [`Span`].
/// * `ok_expr` - Valid `Null` [`ExprId`].
///
/// # Returns
/// Tuple of `(bad_kinds_part1, arg_bad_lbl, arg_bad_val, bad_arg)`.
///
/// # Errors
/// Propagates arena capacity errors.
fn build_bad_operator_and_pipe_kinds(
    arena: &mut AstArena,
    sp: Span,
    ok_expr: ExprId,
) -> RookResult<(Vec<ExprKind>, ArgId, ArgId, ArgId)> {
    let bad_sym = SymbolId::MIN;
    let bad_expr = ExprId::from_raw(999).unwrap_or(ExprId::MIN);
    let bad_arg = ArgId::from_raw(999).unwrap_or(ArgId::MIN);
    let arg_bad_lbl = arena.alloc_arg(ArgNode {
        label: Some(ArgLabel::Ident {
            sym: bad_sym,
            backticked: false,
        }),
        value: None,
        span: sp,
    })?;
    let arg_bad_val = arena.alloc_arg(ArgNode {
        label: None,
        value: Some(bad_expr),
        span: sp,
    })?;
    let pipe_sub_expr = arena.alloc_expr(ExprNode {
        kind: ExprKind::String(bad_sym),
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let arg_pipe_sub = arena.alloc_arg(ArgNode {
        label: None,
        value: Some(pipe_sub_expr),
        span: sp,
    })?;
    let mut mk_call = |callee, args| {
        arena.alloc_expr(ExprNode {
            kind: ExprKind::Call { callee, args },
            span: sp,
            first_token: 0,
            last_token: 0,
        })
    };
    let (c_callee, c_arg, c_lbl, c_val, c_psub) = (
        mk_call(bad_expr, Vec::new())?,
        mk_call(ok_expr, vec![bad_arg])?,
        mk_call(ok_expr, vec![arg_bad_lbl])?,
        mk_call(ok_expr, vec![arg_bad_val])?,
        mk_call(ok_expr, vec![arg_pipe_sub])?,
    );
    let mut kinds = vec![
        ExprKind::String(bad_sym),
        ExprKind::Ident {
            sym: bad_sym,
            backticked: false,
        },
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
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: bad_expr,
        },
    ];
    for rhs_id in [c_callee, c_arg, c_lbl, c_val, c_psub, pipe_sub_expr] {
        kinds.push(ExprKind::Pipe {
            lhs: ok_expr,
            rhs: rhs_id,
        });
    }
    append_bad_assign_namespace_and_member_kinds(&mut kinds, ok_expr, bad_expr, bad_sym);
    Ok((kinds, arg_bad_lbl, arg_bad_val, bad_arg))
}

/// Appends dangling-ID block, `if`, `while`, `repeat`, and `for` [`ExprKind`] nodes to `kinds`.
///
/// # Arguments
/// * `kinds` - Destination [`ExprKind`] vector.
/// * `ok_expr` - Valid `Null` [`ExprId`].
/// * `bad_expr` - Out-of-bounds [`ExprId`].
/// * `bad_sym` - Uninterned [`SymbolId`].
fn append_bad_control_flow_kinds(
    kinds: &mut Vec<ExprKind>,
    ok_expr: ExprId,
    bad_expr: ExprId,
    bad_sym: SymbolId,
) {
    let bad_stmt = StmtId::from_raw(999).unwrap_or(StmtId::MIN);
    kinds.extend([
        ExprKind::Block {
            stmts: vec![bad_stmt],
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
        ExprKind::While {
            cond: ok_expr,
            body: bad_expr,
        },
        ExprKind::Repeat { body: bad_expr },
        ExprKind::For {
            var: ParamName::Named {
                sym: bad_sym,
                backticked: false,
            },
            iter: ok_expr,
            body: ok_expr,
        },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: bad_expr,
            body: ok_expr,
        },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: ok_expr,
            body: bad_expr,
        },
    ]);
}

/// Builds call, subset, lambda, block, and control-flow [`ExprKind`] nodes with dangling IDs.
///
/// # Arguments
/// * `arena` - Target [`AstArena`].
/// * `sp` - Dummy [`Span`].
/// * `ok_expr` - Valid `Null` [`ExprId`].
/// * `bad_args` - `(arg_bad_lbl, arg_bad_val, bad_arg)` tuple.
///
/// # Returns
/// Vector of dangling-handle [`ExprKind`] nodes.
///
/// # Errors
/// Propagates arena capacity errors.
fn build_bad_call_lambda_and_control_kinds(
    arena: &mut AstArena,
    sp: Span,
    ok_expr: ExprId,
    bad_args: (ArgId, ArgId, ArgId),
) -> RookResult<Vec<ExprKind>> {
    let (arg_bad_lbl, arg_bad_val, bad_arg) = bad_args;
    let bad_sym = SymbolId::MIN;
    let bad_expr = ExprId::from_raw(999).unwrap_or(ExprId::MIN);
    let bad_param = ParamId::from_raw(999).unwrap_or(ParamId::MIN);
    let param_bad_name = arena.alloc_param(ParamNode {
        name: ParamName::Named {
            sym: bad_sym,
            backticked: false,
        },
        default: None,
        span: sp,
    })?;
    let param_bad_def = arena.alloc_param(ParamNode {
        name: ParamName::Ellipsis,
        default: Some(bad_expr),
        span: sp,
    })?;
    let param_ok = arena.alloc_param(ParamNode {
        name: ParamName::Ellipsis,
        default: None,
        span: sp,
    })?;

    let mut kinds = vec![
        ExprKind::Call {
            callee: bad_expr,
            args: Vec::new(),
        },
        ExprKind::Call {
            callee: ok_expr,
            args: vec![bad_arg],
        },
        ExprKind::Call {
            callee: ok_expr,
            args: vec![arg_bad_lbl],
        },
        ExprKind::Call {
            callee: ok_expr,
            args: vec![arg_bad_val],
        },
        ExprKind::Subset {
            base: bad_expr,
            kind: SubsetKind::Single,
            args: Vec::new(),
        },
        ExprKind::Subset {
            base: ok_expr,
            kind: SubsetKind::Single,
            args: vec![bad_arg],
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![bad_param],
            body: ok_expr,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![param_bad_name],
            body: ok_expr,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![param_bad_def],
            body: ok_expr,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![param_ok],
            body: bad_expr,
        },
    ];
    append_bad_control_flow_kinds(&mut kinds, ok_expr, bad_expr, bad_sym);
    Ok(kinds)
}

/// Exercises every arena/symbol `?` propagation region in `lower_ast.rs`.
///
/// # Returns
/// `Ok(())` when every synthetic dangling AST handle propagates an error cleanly.
///
/// # Errors
/// Propagates span, arena, or assertion failures.
#[test]
fn lower_ast_dangling_handles_and_symbol_errors_cover_all_regions() -> RookResult<()> {
    let interner = SymbolInterner::new();
    let sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::ZERO)?;
    let mut arena = AstArena::new();
    let ok_expr = arena.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let (mut bad_kinds, arg_bad_lbl, arg_bad_val, bad_arg) =
        build_bad_operator_and_pipe_kinds(&mut arena, sp, ok_expr)?;
    bad_kinds.extend(build_bad_call_lambda_and_control_kinds(
        &mut arena,
        sp,
        ok_expr,
        (arg_bad_lbl, arg_bad_val, bad_arg),
    )?);

    let mut case_ids = Vec::with_capacity(bad_kinds.len());
    for k in bad_kinds {
        case_ids.push(arena.alloc_expr(ExprNode {
            kind: k,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?);
    }
    let ph_only = arena.alloc_expr(ExprNode {
        kind: ExprKind::Placeholder,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let ok_pipe_bare_ph = arena.alloc_expr(ExprNode {
        kind: ExprKind::Pipe {
            lhs: ok_expr,
            rhs: ph_only,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let ok_pipe_non_call = arena.alloc_expr(ExprNode {
        kind: ExprKind::Pipe {
            lhs: ok_expr,
            rhs: ok_expr,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let module = AstModule {
        file: FileId::MIN,
        tokens: Vec::new(),
        arena,
        top_stmts: Vec::new(),
    };
    ensure(
        lower_expr(&module, &interner, ok_pipe_non_call).is_ok()
            && lower_expr(&module, &interner, ok_pipe_bare_ph).is_ok(),
        "non-call pipe rhs fallback lowers cleanly",
    )?;
    for eid in case_ids {
        ensure(
            lower_expr(&module, &interner, eid).is_err(),
            "expected lower_expr error",
        )?;
    }
    Ok(())
}

/// Verifies arithmetic, comparison, reduction, and coercion `astro` / closure error snippets.
///
/// # Arguments
/// * `s` - Session with `astro`, `i64_small`, `i32_min_seq`, and `i64_mat22` bound.
///
/// # Returns
/// `Ok(())` when every snippet fails cleanly.
///
/// # Errors
/// Propagates unexpected successes.
fn verify_astro_arith_coercion_and_array_errors(s: &mut RSession) -> RookResult<()> {
    for snip in [
        "astro + 1L",
        "1L + astro",
        "astro + 1.0",
        "1.0 + astro",
        "astro + (1+1i)",
        "(1+1i) + astro",
        "(1+2i) %% (1+1i)",
        "!astro",
        "-astro",
        "astro < 1L",
        "1L < astro",
        "astro < 1.0",
        "1.0 < astro",
        "astro == 'a'",
        "'a' == astro",
        "astro == (1+1i)",
        "(1+1i) == astro",
        "sum < 1L",
        "1L < sum",
        "matrix(1:4, 2L, 2L) == matrix(1:6, 3L, 2L)",
        "matrix(TRUE, 2L, 2L) & matrix(TRUE, 3L, 2L)",
        "astro & TRUE",
        "TRUE & astro",
        "Re(astro)",
        "abs(astro)",
        "sin(astro)",
        "min(sum)",
        "min('a', astro)",
        "cumsum(astro)",
        "cumprod(astro)",
        "pmin(sum)",
        "pmin(astro, 1L)",
        "pmin(astro, 1.0)",
        "c(sum)",
        "c(1L, i64_small)",
        "c(1.0, astro)",
        "c(1+1i, astro)",
        "c('a', astro)",
        "c(list(1L), astro)",
        "as.raw(astro)",
        "as.raw(sum)",
        "as.character(structure(astro, tag = 1L))",
        "as.character(sum)",
        "as.list(astro)",
        "as.symbol(sum)",
        "as.call(astro)",
    ] {
        ensure(
            s.eval_source(FileId::MIN, snip).is_err(),
            &format!("expected astro/closure error for: {snip}"),
        )?;
    }
    verify_astro_array_and_linalg_errors(s)
}

/// Verifies constructor, matrix, array, and linalg `astro` / closure error snippets.
///
/// # Arguments
/// * `s` - Session with `astro` bound.
///
/// # Returns
/// `Ok(())` when every snippet fails cleanly.
///
/// # Errors
/// Propagates unexpected successes.
fn verify_astro_array_and_linalg_errors(s: &mut RSession) -> RookResult<()> {
    for snip in [
        "complex(length.out = astro)",
        "complex(real = astro)",
        "complex(real = 1.0, imaginary = astro)",
        "integer(astro)",
        "matrix(astro, 2L, 2L)",
        "matrix(sum, 2L, 2L)",
        "matrix(1:4, 2L, 2L, dimnames = list(sum, NULL))",
        "array(astro, dim = c(2L, 2L))",
        "t(astro)",
        "cbind(astro, 1L)",
        "rbind(astro, 1L)",
        "rbind(array(1:8, c(2L, 2L, 2L)), 1L)",
        "astro %*% 1L",
        "1L %*% astro",
        "astro %x% 1L",
        "1L %x% astro",
        "crossprod(astro)",
        "crossprod(array(1:8, c(2L, 2L, 2L)), 1L)",
        "tcrossprod(1L, array(1:8, c(2L, 2L, 2L)))",
        "m_na <- matrix(1:4, 2L, 2L); storage.mode; rowSums(structure(astro, dim = c(2L, 2L)))",
        "diag(astro)",
        "solve(astro)",
        "solve(diag(2L), astro)",
        "solve(matrix(0, 2L, 2L), c(1, 2))",
        "det(astro)",
        "det(matrix(1:6, 2L, 3L))",
        "backsolve(astro, 1L)",
        "backsolve(diag(2L), astro)",
        "backsolve(matrix(0, 2L, 2L), c(1, 2))",
        "chol(astro)",
        "qr(astro)",
        "qr(matrix(NA_real_, 2L, 2L))",
        "eigen(astro)",
        "svd(astro)",
    ] {
        ensure(
            s.eval_source(FileId::MIN, snip).is_err(),
            &format!("expected astro/closure error for: {snip}"),
        )?;
    }
    Ok(())
}

/// Verifies extended-builtin, OOP, subsetting, and subassignment `astro` / closure error snippets.
///
/// # Arguments
/// * `s` - Session with `astro`, `i64_small`, `i32_min_seq`, and `i64_mat22` bound.
///
/// # Returns
/// `Ok(())` when every snippet fails cleanly.
///
/// # Errors
/// Propagates unexpected successes.
fn verify_astro_builtins_oop_and_subset_errors(s: &mut RSession) -> RookResult<()> {
    for snip in [
        "1L:astro",
        "astro:1L",
        "log(astro, base = 2)",
        "log(2, base = astro)",
        "log(matrix(1:4, 2L, 2L), base = matrix(1:6, 3L, 2L))",
        "round(1.5, digits = astro)",
        "round(astro)",
        "(1:4)[1L, drop = sum]",
        "list(1L)[[1L, exact = sum]]",
        "pmin(1L, na.rm = sum)",
        "sum(1L, na.rm = sum)",
        "prod(astro)",
        "mean(sum)",
        "any(astro)",
        "all(astro)",
        "names(x_tmp) <- sum; x_tmp <- 1:2; names(x_tmp) <- sum",
        "x_tmp <- 1:2; dim(x_tmp) <- astro",
        "m_tmp <- matrix(1:4, 2L, 2L); colnames(m_tmp) <- sum",
        "attr(1L, sum)",
        "x_tmp <- 1L; attr(x_tmp, sum) <- 2L",
        "x_tmp <- NULL; attr(x_tmp, 'k') <- 2L",
        "structure(NULL, k = 1L)",
        "x_tmp <- 1L; class(x_tmp) <- sum",
        "inherits(1L, 'integer', which = sum)",
        "inherits(1L, sum)",
        "x_tmp <- NULL; levels(x_tmp) <- 'a'",
        "factor(sum)",
        "factor('a', levels = sum)",
        "cat(sum)",
        "seq_len(astro)",
        "seq(from = astro)",
        "seq(to = astro)",
        "seq(by = astro)",
        "seq(length.out = astro)",
        "rep_len(1:2, i64_small)",
        "rep_len(sum, 2L)",
        "rep(1:2, each = i64_small)",
        "rep(1:2, length.out = i64_small)",
        "rep(1:2, times = i64_small)",
        "rep(sum, times = 1L)",
        "rev(sum)",
        "head(1:2, i64_small)",
        "head(sum, 2L)",
        "unlist(list(sum))",
        "unlist(list(1L), recursive = sum)",
        "unlist(list(1L), use.names = sum)",
        "sort(sum)",
        "sort(1:2, decreasing = sum)",
        "sort(astro)",
        "unique(astro)",
        "match(sum, 1L)",
        "match(1L, sum)",
        "match(astro, 1L)",
        "match(1L, astro)",
        "which(astro)",
        "which.min(astro)",
        "ifelse(astro, 1L, 2L)",
        "ifelse(TRUE, astro, 2L)",
        "ifelse(TRUE, 1L, astro)",
        "ifelse(TRUE, sum, 2L)",
    ] {
        ensure(
            s.eval_source(FileId::MIN, snip).is_err(),
            &format!("expected astro/closure error for: {snip}"),
        )?;
    }
    verify_astro_strings_oop_and_subassign_errors(s)
}

/// Verifies string, OOP, subsetting, and subassignment `astro` / closure error snippets.
///
/// # Arguments
/// * `s` - Session with `astro`, `i64_small`, and `i64_mat22` bound.
///
/// # Returns
/// `Ok(())` when every snippet fails cleanly.
///
/// # Errors
/// Propagates unexpected successes.
fn verify_astro_strings_oop_and_subassign_errors(s: &mut RSession) -> RookResult<()> {
    for snip in [
        "paste('a', sep = sum)",
        "paste('a', collapse = sum)",
        "paste(sum)",
        "sprintf('%d', astro)",
        "sprintf('%f', astro)",
        "sprintf('%s', sum)",
        "nchar(sum)",
        "substr(sum, 1L, 2L)",
        "toupper(sum)",
        "grep('a', sum)",
        "sub('a', 'b', sum)",
        "strsplit(sum, ',')",
        "do.call('no_such_fn_xyz', list())",
        "match.call(expand.dots = sum)",
        "...length()",
        "...elt(astro)",
        "(function(...) ...elt(9L))(1L)",
        "...names()",
        "get(sum)",
        "rm(sum)",
        "stop(sum)",
        "warning(sum)",
        "message(sum)",
        "registerS3method('g', 'c', 'no_such_fn_xyz')",
        "setClass('BadS4', slots = sum)",
        "setClass('BadS4b', contains = sum)",
        "signature(sum)",
        "setMethod('g', sum, function(x) x)",
        "writeBin(astro, raw())",
        "writeBin(sum, raw())",
        "(i64_small)[c(-1L)]",
        "(1:4)[astro]",
        "(1:4)[sum]",
        "i64_mat22[matrix(c(1L, 1L), 1L, 2L)]",
        "i64_mat22[1L, 1L]",
        "list(1L)[[sum]]",
        "list(1L)[[list(1L)]]",
        "eval(call('<-', as.call(list(1L, quote(x))), 2L))",
        "v_ds5 <- list(a = 1L); eval(call('<-', call('$', quote(v_ds5), sum), 1L))",
        "tryCatch(stop('nh'), error = 1L)",
        "list(list(1L))[[c(1L, 5L)]]",
        "list(1L)[[astro]]",
        "x_s <- 1:4; x_s[sum] <- 1L",
        "x_s <- list(1L); x_s[sum] <- NULL",
        "x_s <- 1:2; x_s[1:2] <- sum",
        "x_s <- i64_small; x_s[1:2] <- 1L",
        "x_s <- astro; x_s[1:2] <- 1.0",
        "x_s <- i64_small; x_s[1:2] <- 'a'",
        "x_s <- i64_small; x_s[1:2] <- list(1L)",
        "x_s <- list(1L, 2L); x_s[1:2] <- i64_small",
        "x_s <- astro; x_s[1:2] <- 1+1i",
        "x_s <- quote(f(1L)); x_s[[sum]] <- 1L",
        "x_s <- list(a = 1L); x_s[[sum]] <- 1L",
        "x_s <- list(1L); x_s[[astro]] <- 1L",
    ] {
        ensure(
            s.eval_source(FileId::MIN, snip).is_err(),
            &format!("expected astro/closure error for: {snip}"),
        )?;
    }
    Ok(())
}

/// Exercises oversized `CompactSeq` (`1:3000000000`), non-vector coercions, and `tryCatch` warning unwinds
/// across every builtin and arithmetic/subset/array helper.
///
/// # Returns
/// `Ok(())` when all oversized `CompactSeq` and `flush_warnings` unwind regions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn astro_compact_seq_and_warning_unwinds_cover_all_error_regions() -> RookResult<()> {
    let mut s = RSession::default();
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "astro".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(1, 3_000_000_000)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i64_small".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i32_min_seq".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(i64::from(i32::MIN), i64::from(i32::MIN))?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i64_mat22".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(3_000_000_000, 3_000_000_003)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs {
                dim: Some(vec![2, 2]),
                ..RAttrs::default()
            }),
        ),
    );

    verify_astro_arith_coercion_and_array_errors(&mut s)?;
    verify_astro_builtins_oop_and_subset_errors(&mut s)?;

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        invisible(sum(1.5, 1:5)); invisible(sum(c(-2147483647L, -1L)))
        invisible(min(1:5, 2:6)); invisible(max(1:5, 2:6))
        invisible(max(i64_small)); invisible(min(i32_min_seq))
        invisible(pmin(character(0), "a")); invisible(pmin(numeric(0), 1.0)); invisible(pmin(integer(0), 1L))
        invisible(length(astro))
        for (elem_64 in i64_small) { break }
        for (elem_astro in astro) { break }

        cw <- function(expr) tryCatch(expr, warning = function(w) "caught", error = function(e) "caught_err")
        cw(c(1L, 2L) + c(1L, 2L, 3L)); cw(c(1L, 2L) < c(1L, 2L, 3L)); cw(c(TRUE, FALSE) & c(TRUE, FALSE, TRUE))
        cw(c(1L, 2L):5L); cw(1L:c(4L, 5L)); cw("bad" %*% 1.0); cw("bad" %x% 1.0)
        cw((1:3)[[1+2i]]); cw({ x_w <- 1:3; x_w[1:2] <- 1:3 }); cw({ x_w <- list(1L); x_w[[1+2i]] <- 2L })
        cw(c(as.raw(1L), 1L)); cw({ 1L })
        cw(log(-1, base = 2)); cw(round("bad")); cw(cumsum(c(2147483647L, 1L)))
        cw(pmin("bad", 1.0)); cw(min(integer(0)))
        cw(prod(c("bad", NA_character_), na.rm = FALSE)); cw(mean(c("bad", NA_character_), na.rm = FALSE))
        cw(as.integer("bad")); cw(as.raw("bad")); cw({ x_w <- 1:4; dim(x_w) <- c("2", "bad") })
        cw(integer("bad")); cw(seq(from = "bad", to = 2))
        cw(rep(integer(0), times = "2", length.out = 2L)); cw(rep(1:2, times = "2"))
        cw(sort(1+2i)); cw(which.min("bad")); cw(matrix(1:3, 2L, 2L))
        cw({ d_w <- matrix(0L, 2L, 2L); diag(d_w) <- 1:3 })
        cw(sprintf("%d", "bad")); cw(substr("abc", "bad", 2L))
        cw((function() sys.parent("bad"))()); cw((function() sys.frame("bad"))())
        cw(writeBin("bad", raw())); cw(switch(1+2i, "a"))
        cw(warning("explicit_warn")); cw(message("explicit_msg"))
        tryCatch(message("m"), message = function(m) "caught_msg")
        "#,
    )?;
    Ok(())
}
