// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain 02 conformance, error-recovery, and branch-coverage tests for `rook-parser`.

use rook_ast::{
    ArgNode, AssignOp, AstArena, ExprKind, ExprNode, MemberField, MemberKind, SubsetKind,
    format_ast_sexp,
};
use rook_core::{ArgId, BytePos, ExprId, FileId, Span};
use rook_error::{RookError, RookResult, ensure};
use rook_lexer::lex_source;
use rook_lit::{parse_lit_directives, verify_filecheck};
use rook_parser::{
    cursor::ParsedExpr,
    parse_source, parse_source_recovering, parse_tokens_with_arena,
    validate::{validate_assign_target, validate_pipe_rhs},
};
use rook_source::SymbolInterner;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// Runs `rook-lit` `FileCheck` S-expression verification on all top-level Domain 02 `.R` suites.
#[test]
fn domain_02_synthesized_suites_pass_filecheck() -> RookResult<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/02_parser");
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| RookError::io_with_path(&dir, e))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("R"))
        .collect();
    paths.sort();
    ensure(paths.len() >= 4, "at least 4 synthesized Domain 02 suites")?;

    for path in &paths {
        let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
        let spec = parse_lit_directives(path, &src)?;
        let mut interner = SymbolInterner::new();
        let module = parse_source(FileId::MIN, &src, &mut interner)?;
        let dump = format_ast_sexp(&module, &interner)?;
        verify_filecheck(path, &spec.checks, &dump)?;
    }
    Ok(())
}

/// Covers every literal, operator, loop, call/subset slot, and namespace variant in `rook-parser`.
#[test]
fn parses_all_r4_literals_operators_and_control_constructs() -> RookResult<()> {
    let lf = char::from(0x0A);
    let dq = char::from(0x22);
    let bs = char::from(0x5C);
    let src = format!(
        "NULL; TRUE; FALSE; NA; 42L; 3.5; 2i; NA_complex_; NA_character_; 'str'; `bt`{lf}\
         ...::f; ..1:::g; {dq}pkg{dq}::{dq}fn{dq}; obj$...; obj@..2; obj${dq}s{dq}{lf}\
         +1L; -2L; !TRUE; ~x; ?y{lf}\
         2 ^ 3 * 4 / 5 + 6 - 7; 1L:10L; a %in% b{lf}\
         1 < 2; 1 <= 2; 2 > 1; 2 >= 1; 1 == 1; 1 != 2{lf}\
         a & b && c | d || e; y ~ x1 + x2{lf}\
         while (cond){lf}  {lf}  {lf}{{ repeat {{ if (k) break else next }} }}{lf}\
         for (... in seq) 1L; for (..1 in seq) 2L{lf}\
         f(); f(,); f(a = , {dq}b{dq} = 1, NULL = 2, ... = 3, ..1 = 4); x[]; x[1, ]; x[[1]]{lf}\
         fn0 <- function() {{}}; fn1 <- {bs}() 1L"
    );
    let mut interner = SymbolInterner::new();
    let module = parse_source(FileId::MIN, &src, &mut interner)?;
    ensure(module.top_stmts.len() >= 25, "parsed all top statements")
}

/// Verifies rejection of invalid syntax, non-associative chaining, pipe/placeholder rules, and targets.
#[test]
fn rejects_invalid_syntax_pipes_placeholders_and_targets() -> RookResult<()> {
    let lf = char::from(0x0A);
    let dq = char::from(0x22);
    let unterm = format!("{dq}unterminated");
    let top_else = format!("if (TRUE) 1L{lf}else 2L");
    let invalid_cases = [
        // Lexer error propagation
        unterm.as_str(),
        // Unexpected prefix / trailing tokens
        ")",
        "else",
        "1L 2L",
        "{ 1L 2L }",
        // Chained non-associative relational operators
        "1L < 2L < 3L",
        "a == b != c",
        // Top-level newline terminates `if` before `else`
        top_else.as_str(),
        // Semicolon terminates `if` even inside `{ ... }`
        "{ if (TRUE) 1L; else 2L }",
        // Delimiter mismatches & extraneous tokens before closer
        "(1L",
        "(1L]",
        "{ 1L",
        "f(1L",
        "f(1L 2L)",
        "x[1L)",
        "x[[1L]",
        // Malformed namespace / member selectors
        "pkg::123",
        "obj$123",
        // Malformed function / lambda formals
        "function 1L",
        "function(123) 1L",
        "function(x 1L) x",
        "function(x] x",
        // Malformed `if` / `while` / `for` / `repeat` / unary / pipe / named arg
        "if 1L 2L",
        "if () 1L",
        "if (TRUE)",
        "if (TRUE) 1L else",
        "while 1L 2L",
        "while () 1L",
        "while (TRUE] 1L",
        "while (TRUE)",
        "repeat",
        "for 1L 2L",
        "for (123 in x) 1L",
        "for (x y) 1L",
        "for (x in ) 1L",
        "for (x in 1L] 1L",
        "for (x in 1L)",
        "-",
        "x |>",
        "f(a = +)",
        // Native pipe & `_` placeholder violations
        "_",
        "f(a = _)",
        "x |> y",
        "x |> (f(1L))",
        "x |> f(_)",
        "x |> f(a = _, b = _)",
        "x |> f(a = _ + 1L)",
        // Invalid assignment targets (LHS & RHS)
        "1L <- 2L",
        "2L -> 1L",
        "f() <- 1L",
        "f(, 1L) <- 2L",
        "(1L + 2L)(x) <- 3L",
        // Bare `=` disallowed inside `if (cond)` and call arg values
        "if (a = 1L) 2L",
        "f(a = b = 1L)",
    ];

    for bad_src in invalid_cases {
        let mut interner = SymbolInterner::new();
        ensure(
            parse_source(FileId::MIN, bad_src, &mut interner).is_err(),
            bad_src,
        )?;
    }
    Ok(())
}

/// Verifies statement-boundary error recovery across nested delimiters and arena capacity limits.
#[test]
fn error_recovery_and_arena_capacity_edges() -> RookResult<()> {
    let lf = char::from(0x0A);
    let multi_err = format!("1L + ; x <- 2L{lf}y <- (1L + {lf} ; ) ] * ; z <- 3L{lf}1L +");
    let mut interner = SymbolInterner::new();
    let outcome = parse_source_recovering(FileId::MIN, &multi_err, &mut interner)?;
    ensure(outcome.errors.len() == 4, "recovered 4 distinct errors")?;
    ensure(outcome.module.top_stmts.len() == 2, "kept 2 valid stmts")?;

    let neg_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/02_parser/negative_syntax");
    if neg_dir.is_dir() {
        let mut neg_paths: Vec<_> = fs::read_dir(&neg_dir)
            .map_err(|e| RookError::io_with_path(&neg_dir, e))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("R"))
            .collect();
        neg_paths.sort();
        ensure(neg_paths.len() >= 20, "negative syntax corpus present")?;
        for neg_path in &neg_paths {
            let neg_src =
                fs::read_to_string(neg_path).map_err(|e| RookError::io_with_path(neg_path, e))?;
            let mut neg_int = SymbolInterner::new();
            ensure(
                parse_source(FileId::MIN, &neg_src, &mut neg_int).is_err(),
                "negative syntax file rejected",
            )?;
        }
    }

    // Empty token slice fallback in `parse_tokens_with_arena`.
    let empty_outcome =
        parse_tokens_with_arena(FileId::MIN, "", Vec::new(), &interner, AstArena::new());
    ensure(
        empty_outcome.errors.is_empty() && empty_outcome.module.top_stmts.is_empty(),
        "empty token slice ok",
    )?;

    // Bounded arena capacity failures across expr, param, arg, and stmt allocations.
    for cap in [0usize, 1, 2] {
        let mut int2 = SymbolInterner::new();
        let toks = lex_source(FileId::MIN, "function(x) f(1L)", &mut int2)?;
        let capped = parse_tokens_with_arena(
            FileId::MIN,
            "function(x) f(1L)",
            toks,
            &int2,
            AstArena::with_max_nodes(cap),
        );
        ensure(!capped.errors.is_empty(), "bounded arena failed cleanly")?;
    }

    verify_validator_dangling_handle_errors()
}

/// Covers dangling-handle error branches in `validate_assign_target` and `validate_pipe_rhs`.
///
/// # Returns
/// `Ok(())` when all invalid-handle inputs return `Err`.
///
/// # Errors
/// Returns [`RookError`] if any assertion fails.
fn verify_validator_dangling_handle_errors() -> RookResult<()> {
    let sp = Span::point(FileId::MIN, BytePos::ZERO);
    let bad_expr = ExprId::from_zero_index(50).unwrap_or(ExprId::MIN);
    let bad_arg = ArgId::from_zero_index(50).unwrap_or(ArgId::MIN);

    let empty = AstArena::new();
    ensure(
        validate_assign_target(&empty, AssignOp::Left, bad_expr).is_err(),
        "oob target",
    )?;

    // Member with dangling base
    let mut a_mem = AstArena::new();
    let mem_id = a_mem.alloc_expr(ExprNode {
        kind: ExprKind::Member {
            base: bad_expr,
            kind: MemberKind::Dollar,
            field: MemberField::Ellipsis,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    ensure(
        validate_assign_target(&a_mem, AssignOp::Left, mem_id).is_err(),
        "dangling member base",
    )?;

    // Call with dangling callee, dangling arg, and valid arg with dangling value
    let mut a_call1 = AstArena::new();
    let c1 = a_call1.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: bad_expr,
            args: Vec::new(),
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    ensure(
        validate_assign_target(&a_call1, AssignOp::Left, c1).is_err(),
        "dangling callee",
    )?;

    let mut a_call2 = AstArena::new();
    let ok_callee = a_call2.alloc_expr(ExprNode {
        kind: ExprKind::Namespace {
            pkg: MemberField::Ellipsis,
            internal: false,
            member: MemberField::Ellipsis,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let c2 = a_call2.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: ok_callee,
            args: vec![bad_arg],
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    ensure(
        validate_assign_target(&a_call2, AssignOp::Left, c2).is_err(),
        "dangling call arg",
    )?;

    verify_pipe_validator_dangling_errors(sp, bad_expr, bad_arg)
}

/// Covers dangling-handle branches inside `validate_pipe_rhs`.
///
/// # Arguments
/// * `sp` - Dummy [`Span`].
/// * `bad_expr` - Out-of-bounds [`ExprId`].
/// * `bad_arg` - Out-of-bounds [`ArgId`].
///
/// # Returns
/// `Ok(())` when all checks return `Err`.
///
/// # Errors
/// Returns [`RookError`] if any check unexpectedly succeeds.
fn verify_pipe_validator_dangling_errors(
    sp: Span,
    bad_expr: ExprId,
    bad_arg: ArgId,
) -> RookResult<()> {
    let mut set = BTreeSet::new();
    let empty = AstArena::new();
    ensure(
        validate_pipe_rhs(
            &empty,
            &mut set,
            ParsedExpr {
                id: bad_expr,
                first_tok: 0,
                start_span: sp,
                parenthesized: false,
                unparen_nonassoc: false,
            },
        )
        .is_err(),
        "oob pipe rhs",
    )?;

    let mut a1 = AstArena::new();
    let callee = a1.alloc_expr(ExprNode {
        kind: ExprKind::Subset {
            base: bad_expr,
            kind: SubsetKind::Single,
            args: Vec::new(),
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let call_bad_arg = a1.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee,
            args: vec![bad_arg],
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    ensure(
        validate_pipe_rhs(
            &a1,
            &mut set,
            ParsedExpr {
                id: call_bad_arg,
                first_tok: 0,
                start_span: sp,
                parenthesized: false,
                unparen_nonassoc: false,
            },
        )
        .is_err(),
        "pipe bad arg id",
    )?;

    let mut a2 = AstArena::new();
    let callee2 = a2.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let arg_empty = a2.alloc_arg(ArgNode {
        label: None,
        value: None,
        span: sp,
    })?;
    let arg_bad_val = a2.alloc_arg(ArgNode {
        label: None,
        value: Some(bad_expr),
        span: sp,
    })?;
    let call_bad_val = a2.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: callee2,
            args: vec![arg_empty, arg_bad_val],
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    ensure(
        validate_pipe_rhs(
            &a2,
            &mut set,
            ParsedExpr {
                id: call_bad_val,
                first_tok: 0,
                start_span: sp,
                parenthesized: false,
                unparen_nonassoc: false,
            },
        )
        .is_err(),
        "pipe arg bad val",
    )
}

/// Verifies R 4.3-4.6 native pipe `_` extraction chains (`_$col`, `_@prop`, `_[i]`, `_[[i]]`) and rejections.
#[test]
fn r46_pipe_extraction_chains_and_placeholder_rules() -> RookResult<()> {
    for valid_pipe in [
        "x |> _$col",
        "x |> _@prop",
        "x |> _[1L]",
        "x |> _[[1L]]",
        "x |> _$items[[2L]][1L]",
        "x |> _$fn(10L, 20L)",
        "x |> _[[1L]](y)",
    ] {
        let mut int = SymbolInterner::new();
        let m = parse_source(FileId::MIN, valid_pipe, &mut int)?;
        ensure(!m.top_stmts.is_empty(), "valid R 4.3-4.6 pipe extraction")?;
    }

    for invalid_pipe in [
        "x |> _",
        "x |> _(1L)",
        "x |> (_$col)",
        "x |> _$fn(a = _)",
        "x |> _[_]",
    ] {
        let mut int = SymbolInterner::new();
        ensure(
            parse_source(FileId::MIN, invalid_pipe, &mut int).is_err(),
            "rejected invalid R 4.3-4.6 pipe placeholder form",
        )?;
    }
    Ok(())
}

/// Verifies chronological syntax gating across `R 4.0`, `R 4.1`, `R 4.2`, and `R 4.3`..`R 4.6`.
#[test]
fn r_language_version_syntax_gating_covers_all_tiers() -> RookResult<()> {
    use rook_core::RLanguageVersion;
    use rook_parser::parse_source_for_version;

    // R 4.0 allows raw strings and `function(...)`, but rejects `|>` and `\(...)`.
    let mut int = SymbolInterner::new();
    let r40_ok = parse_source_for_version(
        FileId::MIN,
        r#"s <- r"(hello)"; f <- function(x) x + 1L"#,
        &mut int,
        RLanguageVersion::R4_0,
    )?;
    ensure(r40_ok.top_stmts.len() == 2, "R 4.0 valid baseline")?;

    for r40_reject in ["1L |> identity()", r"f <- \(x) x + 1L"] {
        let mut i = SymbolInterner::new();
        let err = parse_source_for_version(FileId::MIN, r40_reject, &mut i, RLanguageVersion::R4_0);
        ensure(
            matches!(
                err,
                Err(RookError::FeatureRequiresNewerRVersion {
                    required: RLanguageVersion::R4_1,
                    selected: RLanguageVersion::R4_0,
                    ..
                })
            ),
            "R 4.0 rejects |> and \\(...)",
        )?;
    }

    // R 4.1 allows `|>` and `\(...)`, but rejects `_` placeholder in `|>` RHS.
    let mut i41 = SymbolInterner::new();
    let r41_ok = parse_source_for_version(
        FileId::MIN,
        r"10L |> (\(x) x * 2L)() |> identity()",
        &mut i41,
        RLanguageVersion::R4_1,
    )?;
    ensure(r41_ok.top_stmts.len() == 1, "R 4.1 allows |> and \\(...)")?;

    let mut i41_ph = SymbolInterner::new();
    ensure(
        matches!(
            parse_source_for_version(
                FileId::MIN,
                "10L |> seq(from = 1L, to = _)",
                &mut i41_ph,
                RLanguageVersion::R4_1,
            ),
            Err(RookError::FeatureRequiresNewerRVersion {
                required: RLanguageVersion::R4_2,
                selected: RLanguageVersion::R4_1,
                ..
            })
        ),
        "R 4.1 rejects named '_' placeholder",
    )?;

    // R 4.2 allows named `_` placeholder, but rejects `_$col` / `_[i]` / `_[[i]]` / `_@slot`.
    let mut i42 = SymbolInterner::new();
    let r42_ok = parse_source_for_version(
        FileId::MIN,
        "10L |> seq(from = 1L, to = _)",
        &mut i42,
        RLanguageVersion::R4_2,
    )?;
    ensure(r42_ok.top_stmts.len() == 1, "R 4.2 allows named '_'")?;

    for ext_chain in ["x |> _$col", "x |> _[1L]", "x |> _[[1L]]", "x |> _@slot"] {
        let mut ie = SymbolInterner::new();
        ensure(
            matches!(
                parse_source_for_version(FileId::MIN, ext_chain, &mut ie, RLanguageVersion::R4_2),
                Err(RookError::FeatureRequiresNewerRVersion {
                    required: RLanguageVersion::R4_3,
                    selected: RLanguageVersion::R4_2,
                    ..
                })
            ),
            "R 4.2 rejects pipe extraction chains",
        )?;
    }

    // R 4.3..R 4.6 all accept pipe extraction chains.
    for ver in [
        RLanguageVersion::R4_3,
        RLanguageVersion::R4_4,
        RLanguageVersion::R4_5,
        RLanguageVersion::R4_6,
    ] {
        let mut iv = SymbolInterner::new();
        let m = parse_source_for_version(FileId::MIN, "x |> _$col[[1L]][1L]", &mut iv, ver)?;
        ensure(m.top_stmts.len() == 1, "R 4.3+ accepts pipe extraction")?;
    }
    Ok(())
}
