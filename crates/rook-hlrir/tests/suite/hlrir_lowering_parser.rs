// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `.hlrir` round-trip printer/parser tests, `HlVerifier` negative tests, and R 4.x–4.6
//! semantic lowering tests (`rook-hlrir`).

use super::compile_r_to_hlrir;
use rook_core::{
    ArgId, BindingId, BlockId, BytePos, ExprId, FileId, FuncId, InstId, RRaw, RegionId, Resolved,
    Span, StmtId, Unresolved, Unverified,
};
use rook_error::{RookResult, ensure};
use rook_hlrir::{
    HlArithOp, HlCallee, HlMathOp, HlModule, HlOp, HlReduceKind, HlScalar, HlSubsetKind, HlType,
    HlUnaryOp, hlrir_err, lower_sema_module, optimize_hlrir, parse_hlrir, print_hlrir,
    verify_hlrir,
};
use rook_parser::parse_source;
use rook_sema::analyze_module;
use rook_source::SymbolInterner;

/// Covers NSE scopes, super-assignment `<<-`, complex multi-layer replacements, pipes, S3, and matrix ops.
#[test]
fn lowers_nse_replacements_pipes_s3_and_matrix_ops() -> RookResult<()> {
    let src = "
        dyn_fn <- function(k) {
            eval(k)
        }
        sup_x <- 1L
        bump <- function() {
            sup_x <<- 2L
        }
        lst <- list(1L, 2L)
        lst[[1L]] <- 9L
        lst$a <- 3L
        names(lst)[1L] <- 'first'
        base::names(lst) <- 'n'
        piped <- 10L |> c(a = _)
        m1 <- matrix(1.0, nrow = 2L, ncol = 3L)
        m2 <- matrix(2.0, nrow = 3L, ncol = 4L)
        mt <- t(m1)
        mm <- m1 %*% m2
        f_expr <- ~x
        c_lit <- 3i
        na_c <- NA_complex_
        na_s <- NA_character_
    ";
    let (_before, after) = compile_r_to_hlrir(src)?;
    ensure(after.contains("dims(3x2)"), "transpose swaps 2x3 to 3x2")?;
    ensure(
        after.contains("dims(2x4)"),
        "matmul infers 2x3 * 3x4 -> 2x4",
    )?;
    ensure(after.contains("hlrir.env.alloc"), "NSE frame allocates env")?;
    Ok(())
}

/// Verifies every `.hlrir` type, scalar, CFG branch, and opcode round-trips cleanly.
#[test]
fn all_hlrir_types_scalars_and_cfg_ops_round_trip() -> RookResult<()> {
    let dq = char::from(0x22);
    let bs = char::from(0x5C);
    let assembly = format!(
        "hlrir.module {{
  hlrir.func #fn1 {dq}cfg_{bs}{dq}{bs}n{bs}r{bs}t{bs}{bs}{dq} -> !hlrir.tensor<any, unknown, may_na, class({dq}df{dq}), shared> purity=reads_frame_only {{
  ^bb1(%v1 : !hlrir.tensor<logical, scalar, no_na, unclassed, borrowed>):
    %v2 : !hlrir.tensor<null, scalar, no_na, unclassed, unique> = hlrir.const_scalar null
    %v3 : !hlrir.tensor<int, scalar, always_na, unclassed, unique> = hlrir.const_scalar int NA_integer_
    %v4 : !hlrir.tensor<double, scalar, always_na, unclassed, unique> = hlrir.const_scalar double NA_real_
    %v5 : !hlrir.tensor<double, scalar, always_na, unclassed, unique> = hlrir.const_scalar double NaN
    %v6 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double Inf
    %v7 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double -Inf
    %v8 : !hlrir.tensor<complex, scalar, no_na, unclassed, unique> = hlrir.const_scalar complex (1.5, 2.5)
    %v9 : !hlrir.tensor<character, scalar, always_na, unclassed, unique> = hlrir.const_scalar str NA_character_
    %v10 : !hlrir.tensor<raw, scalar, no_na, unclassed, unique> = hlrir.const_scalar raw 0x2a
    %v11 : !hlrir.tensor<bottom, rank(1), may_na, may_obj, unique> = hlrir.subset double %v10[%v3]
    hlrir.cond_br %v1, ^bb2(%v2), ^bb3(%v2)
  ^bb2(%v12 : !hlrir.tensor<null, scalar, no_na, unclassed, unique>):
    hlrir.br ^bb4(%v12)
  ^bb3(%v13 : !hlrir.tensor<null, scalar, no_na, unclassed, unique>):
    hlrir.br ^bb4(%v13)
  ^bb4(%v14 : !hlrir.tensor<any, unknown, may_na, class({dq}df{dq}), shared>):
    hlrir.return %v14
  }}
}}
"
    );
    let mut interner = SymbolInterner::new();
    let parsed = parse_hlrir(&assembly, &mut interner)?;
    let verified = verify_hlrir(parsed)?;
    let printed = print_hlrir(verified.inner(), &interner)?;
    let reparsed = verify_hlrir(parse_hlrir(&printed, &mut interner)?)?;
    let reprinted = print_hlrir(reparsed.inner(), &interner)?;
    ensure(
        printed == reprinted,
        "CFG + all scalar/type variants round-trip",
    )?;
    ensure(HlModule::default().funcs.is_empty(), "HlModule::default")?;
    ensure(
        hlrir_err("msg", None).to_string().contains("HLRIR"),
        "hlrir_err",
    )?;
    ensure(HlArithOp::Add.to_string() == "add", "arith display")?;
    ensure(HlUnaryOp::Neg.to_string() == "neg", "unary display")?;
    ensure(HlMathOp::Sqrt.to_string() == "sqrt", "math display")?;
    ensure(HlReduceKind::Sum.to_string() == "sum", "reduce display")?;
    ensure(
        HlSubsetKind::Single.to_string() == "single",
        "subset display",
    )
}

/// Verifies `HlVerifier` rejects invalid dominance, duplicate SSA defs, bad terminators, and bad arity.
#[test]
fn verifier_rejects_malformed_ssa_and_region_invariants() -> RookResult<()> {
    let invalid_cases = [
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index, %v1 : !hlrir.index): hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): hlrir.return %v9 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v1 hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, len(2), no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(%v1 : !hlrir.tensor<int, len(2), no_na, unclassed, unique>): %v2 : !hlrir.tensor<int, len(2), no_na, unclassed, unique> = hlrir.elemental (%v1) in_place=5 { ^bb2(%v3 : !hlrir.index): %v4 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.elem_at %v1[%v3] hlrir.yield (%v4) } hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): hlrir.yield (%v1) } }"#,
    ];
    for case in invalid_cases {
        let mut interner = SymbolInterner::new();
        let unverified = parse_hlrir(case, &mut interner)?;
        ensure(
            verify_hlrir(unverified).is_err(),
            "verifier must reject invalid IR",
        )?;
    }

    let mut m = HlModule::new();
    let empty_reg = m.alloc_region(Vec::new());
    let mut interner = SymbolInterner::new();
    let s = interner.intern("empty")?;
    let _ = m.alloc_func(
        s,
        HlType::Index,
        rook_sema::ScopePurity::ClosedWellBehaved,
        empty_reg,
    );
    ensure(
        verify_hlrir(Unverified::new(m)).is_err(),
        "empty region rejected",
    )
}

/// Tests every mnemonic round-trip, `HlType::as_tensor`, and `HlModule` out-of-bounds error accessor in `ir.rs`.
#[test]
fn ir_mnemonics_types_and_arena_bounds_are_exhaustive() -> RookResult<()> {
    let arith_all = [
        HlArithOp::Add,
        HlArithOp::Sub,
        HlArithOp::Mul,
        HlArithOp::Div,
        HlArithOp::Pow,
        HlArithOp::IntDiv,
        HlArithOp::Modulo,
        HlArithOp::Eq,
        HlArithOp::Ne,
        HlArithOp::Lt,
        HlArithOp::Le,
        HlArithOp::Gt,
        HlArithOp::Ge,
        HlArithOp::And,
        HlArithOp::Or,
    ];
    for op in arith_all {
        ensure(
            HlArithOp::from_mnemonic(op.as_str()) == Some(op),
            "arith round-trip",
        )?;
    }
    ensure(HlArithOp::from_mnemonic("nope").is_none(), "bad arith")?;

    for op in [HlUnaryOp::Plus, HlUnaryOp::Neg, HlUnaryOp::Not] {
        ensure(
            HlUnaryOp::from_mnemonic(op.as_str()) == Some(op),
            "unary round-trip",
        )?;
    }
    ensure(HlUnaryOp::from_mnemonic("nope").is_none(), "bad unary")?;

    let math_all = [
        HlMathOp::Sqrt,
        HlMathOp::Abs,
        HlMathOp::Sin,
        HlMathOp::Cos,
        HlMathOp::Exp,
        HlMathOp::Log,
        HlMathOp::Floor,
        HlMathOp::Ceiling,
        HlMathOp::Trunc,
    ];
    for op in math_all {
        ensure(
            HlMathOp::from_mnemonic(op.as_str()) == Some(op),
            "math round-trip",
        )?;
    }
    ensure(HlMathOp::from_mnemonic("nope").is_none(), "bad math")?;

    let red_all = [
        HlReduceKind::Sum,
        HlReduceKind::Prod,
        HlReduceKind::Min,
        HlReduceKind::Max,
        HlReduceKind::Any,
        HlReduceKind::All,
    ];
    for op in red_all {
        ensure(
            HlReduceKind::from_mnemonic(op.as_str()) == Some(op),
            "reduce round-trip",
        )?;
    }
    ensure(HlReduceKind::from_mnemonic("nope").is_none(), "bad reduce")?;

    for op in [HlSubsetKind::Single, HlSubsetKind::Double] {
        ensure(
            HlSubsetKind::from_mnemonic(op.as_str()) == Some(op),
            "subset round-trip",
        )?;
    }
    ensure(HlSubsetKind::from_mnemonic("nope").is_none(), "bad subset")?;

    ensure(HlType::Index.as_tensor().is_none(), "Index not tensor")?;
    ensure(HlType::Env.as_tensor().is_none(), "Env not tensor")?;
    ensure(
        HlType::Promise(rook_sema::RTypeLattice::top_any())
            .as_tensor()
            .is_none(),
        "Promise not tensor",
    )?;

    let mut m = HlModule::new();
    ensure(m.func(FuncId::MIN).is_err(), "oob func")?;
    ensure(m.region(RegionId::MIN).is_err(), "oob region")?;
    ensure(m.block(BlockId::MIN).is_err(), "oob block")?;
    ensure(m.block_mut(BlockId::MIN).is_err(), "oob block_mut")?;
    ensure(m.inst(InstId::MIN).is_err(), "oob inst")?;
    ensure(
        m.append_inst(BlockId::MIN, InstId::MIN).is_err(),
        "oob append",
    )?;
    let bb = m.alloc_block(Vec::new());
    let iid = m.alloc_inst(Vec::new(), HlOp::EnvAlloc, None);
    m.append_inst(bb, iid)
}

/// Covers all lexical and syntactic error branches in `parse_hlrir`.
#[test]
fn parser_rejects_malformed_tokens_types_scalars_and_ops() -> RookResult<()> {
    let bs = char::from(0x5C);
    let dq = char::from(0x22);
    let bad_escape = format!("hlrir.module {{ hlrir.func #fn1 {dq}{bs}z{dq}");
    let trailing_esc = format!("hlrir.module {{ hlrir.func #fn1 {dq}{bs}");
    let unclosed_str = format!("hlrir.module {{ hlrir.func #fn1 {dq}abc");
    let rank_65_dims = format!(
        "hlrir.module {{ hlrir.func #fn1 {dq}f{dq} -> !hlrir.tensor<int, dims({}), no_na, unclassed, unique> purity=closed_well_behaved {{ }} }}",
        vec!["1"; 65].join("x")
    );

    let mut cases: Vec<&str> = vec![
        "@",
        "# comment without newline",
        "#fn1",
        "hlrir.module",
        &bad_escape,
        &trailing_esc,
        &unclosed_str,
        &rank_65_dims,
        "hlrir.module { } extra",
        r#"hlrir.module { hlrir.func bad "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): hlrir.return %v1 } }"#,
        "hlrir.module { hlrir.func #fn1 123 }",
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.bad }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=bad_purity { ^bb1(): } }"#,
        r#"hlrir.module {
            hlrir.func #fn1 "a" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): hlrir.return %v1 }
            hlrir.func #fn1 "b" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): hlrir.return %v1 }
        }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): ^bb1(): } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): hlrir.br ^bb99() } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): hlrir.cond_br %v1, ^bb99(), ^bb1() } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): hlrir.cond_br %v1, ^bb1(), ^bb99() } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.call direct(#fn99) () hlrir.return %v1 } }"#,
    ];
    cases.extend(parser_bad_type_scalar_and_op_cases());

    for src in cases {
        let mut interner = SymbolInterner::new();
        ensure(
            parse_hlrir(src, &mut interner).is_err(),
            "expected parse err",
        )?;
    }
    Ok(())
}

/// Returns additional malformed `.hlrir` snippets exercising type, shape, scalar, and opcode errors.
///
/// # Returns
/// Static slice of invalid `.hlrir` strings.
fn parser_bad_type_scalar_and_op_cases() -> Vec<&'static str> {
    vec![
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<bad_dt, scalar, no_na, unclassed, unique> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, bad_shape, no_na, unclassed, unique> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, len(xx), no_na, unclassed, unique> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, dims(2xzz), no_na, unclassed, unique> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, rank(zz), no_na, unclassed, unique> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, rank(99), no_na, unclassed, unique> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, bad_na, unclassed, unique> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, bad_obj, unique> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, unclassed, bad_cow> purity=closed_well_behaved { } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v0 : !hlrir.index): } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar bad_tag } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar logical MAYBE } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar int xxL } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar int -2147483648L } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar raw 2a } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar raw 0xzz } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar double bits(1234) } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar double bits(0xzzzz) } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar double not_a_float } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.arith bad %v1, %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.unary bad %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.math bad %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.reduce bad %v1 na_rm=false } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.reduce sum %v1 na_rm=maybe } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.elemental (%v1) in_place=xx { ^bb2(%v3 : !hlrir.index): hlrir.yield (%v1) } } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.subset bad %v1[%v1] } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.call magic(%v1) () } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): hlrir.unknown_op } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): { } } }"#,
    ]
}

/// Covers remaining `HlVerifier` negative contracts and multi-result/promise-hint round-trips.
#[test]
fn verifier_contracts_and_multi_result_round_trips() -> RookResult<()> {
    let valid_multi = r#"hlrir.module {
  hlrir.func #fn1 "multi" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1(%v1 : !hlrir.tensor<logical, scalar, no_na, unclassed, borrowed>):
    %v2 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create sym="x" {
    ^bb2():
      %v3 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 7L
      hlrir.yield (%v3)
    }
    %v4 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v2
    (%v5 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>, %v6 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>) = hlrir.scf.if %v1 then {
    ^bb3():
      hlrir.yield (%v4, %v4)
    } else {
    ^bb4():
      hlrir.yield (%v4, %v4)
    }
    hlrir.return %v5
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let v = verify_hlrir(parse_hlrir(valid_multi, &mut interner)?)?;
    let opt = optimize_hlrir(v)?;
    let txt = print_hlrir(opt.inner(), &interner)?;
    ensure(txt.contains("sym=\"x\""), "preserves sym hint on promise")?;
    ensure(txt.contains("(%v5 :"), "prints multi-result tuple")?;
    let empty_int = SymbolInterner::new();
    ensure(
        print_hlrir(opt.inner(), &empty_int).is_err(),
        "empty interner err",
    )?;

    let bad_verifies = [
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L %v1 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 2L hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L hlrir.return %v1 hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create { ^bb2(%v2 : !hlrir.index): %v3 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L hlrir.yield (%v3) } %v4 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v1 hlrir.return %v4 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.env.load %v1, "x" hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.env purity=closed_well_behaved { ^bb1(%v1 : !hlrir.env): %v2 : !hlrir.env = hlrir.env.store %v1, "x", %v1 super=false hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.scf.for %v1 to %v1 iter_args() { ^bb2(%v3 : !hlrir.index): hlrir.yield () } hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.scf.while iter_args() cond { ^bb2(): hlrir.condition %v1 () } do { ^bb3(): hlrir.yield () } hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.promise<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create { ^bb2(): hlrir.yield () } hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): (%v2 : !hlrir.index) = hlrir.scf.while iter_args(%v1) cond { ^bb2(%v3 : !hlrir.index): hlrir.condition %v3 () } do { ^bb3(%v4 : !hlrir.index): hlrir.yield (%v4) } hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): hlrir.br ^bb2() ^bb2(%v2 : !hlrir.index): hlrir.return %v2 ^bb3(): hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): hlrir.const_scalar null hlrir.return %v1 } }"#,
    ];
    for case in bad_verifies {
        let mut int = SymbolInterner::new();
        let u = parse_hlrir(case, &mut int)?;
        ensure(verify_hlrir(u).is_err(), "expected verifier rejection")?;
    }
    Ok(())
}

/// Tests `ir.rs`, `printer.rs`, `verify.rs`, and `parser.rs` prefix-truncation and capacity errors.
#[test]
fn ir_printer_verifier_and_parser_prefix_truncation_coverage() -> RookResult<()> {
    let raw_pair = HlScalar::Raw(RRaw::new(0xAB)).lattice_type_and_na();
    ensure(
        raw_pair
            == (
                rook_sema::RDataType::Raw,
                rook_sema::NaState::GuaranteedNoNa,
            ),
        "raw scalar lattice",
    )?;
    let mut non_tensor = HlType::Index;
    ensure(
        non_tensor.as_tensor_mut().is_none(),
        "Index as_tensor_mut None",
    )?;
    let mut yes_tensor = HlType::any_tensor();
    ensure(
        yes_tensor.as_tensor_mut().is_some(),
        "Tensor as_tensor_mut Some",
    )?;

    let ind_ir = r#"hlrir.module {
  hlrir.func #fn1 "ind" -> !hlrir.tensor<list, scalar, may_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1(%v1 : !hlrir.tensor<closure, scalar, no_na, unclassed, unique>, %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
    %v3 : !hlrir.tensor<list, scalar, may_na, unclassed, unique> = hlrir.call indirect(%v1) (%v2)
    hlrir.return %v3
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let verified = verify_hlrir(parse_hlrir(ind_ir, &mut interner)?)?;
    let printed_ind = print_hlrir(verified.inner(), &interner)?;
    ensure(
        printed_ind.contains("indirect(%v1)") && printed_ind.contains("<list,"),
        "indirect + list printed",
    )?;
    let _ = verify_hlrir(parse_hlrir(&printed_ind, &mut interner)?)?;

    verify_invalid_arena_handles_rejected(&mut interner)?;
    verify_remaining_verifier_negative_cases()?;
    verify_parser_prefix_truncations_and_capacity()
}

/// Verifies `print_hlrir` and `verify_hlrir` reject out-of-bounds `RegionId`, `BlockId`, `InstId`, and `FuncId`.
///
/// # Arguments
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Returns error if any invalid handle is accepted.
fn verify_invalid_arena_handles_rejected(interner: &mut SymbolInterner) -> RookResult<()> {
    let fname = interner.intern("bad_h")?;
    let oob_reg = RegionId::from_zero_index(99).unwrap_or(RegionId::MIN);
    let oob_bb = BlockId::from_zero_index(99).unwrap_or(BlockId::MIN);
    let oob_inst = InstId::from_zero_index(99).unwrap_or(InstId::MIN);
    let oob_fn = FuncId::from_zero_index(99).unwrap_or(FuncId::MIN);

    let mut m_reg = HlModule::new();
    let _ = m_reg.alloc_func(
        fname,
        HlType::Index,
        rook_sema::ScopePurity::ClosedWellBehaved,
        oob_reg,
    );
    ensure(print_hlrir(&m_reg, interner).is_err(), "print oob region")?;
    ensure(
        verify_hlrir(Unverified::new(m_reg)).is_err(),
        "verify oob region",
    )?;

    let mut m_bb = HlModule::new();
    let r_bb = m_bb.alloc_region(vec![oob_bb]);
    let _ = m_bb.alloc_func(
        fname,
        HlType::Index,
        rook_sema::ScopePurity::ClosedWellBehaved,
        r_bb,
    );
    ensure(print_hlrir(&m_bb, interner).is_err(), "print oob bb")?;
    ensure(
        verify_hlrir(Unverified::new(m_bb)).is_err(),
        "verify oob bb",
    )?;

    let mut m_inst = HlModule::new();
    let bb = m_inst.alloc_block(Vec::new());
    m_inst.set_block_insts(bb, vec![oob_inst]);
    let r_i = m_inst.alloc_region(vec![bb]);
    let _ = m_inst.alloc_func(
        fname,
        HlType::Index,
        rook_sema::ScopePurity::ClosedWellBehaved,
        r_i,
    );
    ensure(print_hlrir(&m_inst, interner).is_err(), "print oob inst")?;
    ensure(
        verify_hlrir(Unverified::new(m_inst)).is_err(),
        "verify oob inst",
    )?;

    let mut m_fn = HlModule::new();
    let v_out = m_fn.fresh_val();
    let ci = m_fn.alloc_inst(
        vec![(v_out, HlType::any_tensor())],
        HlOp::ClosureCreate {
            func: oob_fn,
            captures: Vec::new(),
        },
        None,
    );
    let ri = m_fn.alloc_inst(Vec::new(), HlOp::Return { value: v_out }, None);
    let fbb = m_fn.alloc_block(Vec::new());
    m_fn.set_block_insts(fbb, vec![ci, ri]);
    let fr = m_fn.alloc_region(vec![fbb]);
    let _ = m_fn.alloc_func(
        fname,
        HlType::any_tensor(),
        rook_sema::ScopePurity::ClosedWellBehaved,
        fr,
    );
    ensure(
        verify_hlrir(Unverified::new(m_fn)).is_err(),
        "verify oob closure FuncId",
    )?;

    let mut m_call = HlModule::new();
    let call_res = m_call.fresh_val();
    let call_i = m_call.alloc_inst(
        vec![(call_res, HlType::any_tensor())],
        HlOp::Call {
            callee: HlCallee::Direct(oob_fn),
            args: Vec::new(),
        },
        None,
    );
    let ret_inst = m_call.alloc_inst(Vec::new(), HlOp::Return { value: call_res }, None);
    let cbb = m_call.alloc_block(Vec::new());
    m_call.set_block_insts(cbb, vec![call_i, ret_inst]);
    let cr = m_call.alloc_region(vec![cbb]);
    let _ = m_call.alloc_func(
        fname,
        HlType::any_tensor(),
        rook_sema::ScopePurity::ClosedWellBehaved,
        cr,
    );
    ensure(
        verify_hlrir(Unverified::new(m_call)).is_err(),
        "verify oob direct Call FuncId",
    )
}

/// Tests remaining `HlVerifier` negative result-kind, region, and `CondBr` checks.
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Returns error if any malformed module verifies.
fn verify_remaining_verifier_negative_cases() -> RookResult<()> {
    let cases = [
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.const_scalar null hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.tensor<int, len(2), no_na, unclassed, unique>): %v2 : !hlrir.index = hlrir.elemental (%v1) { ^bb2(%v3 : !hlrir.index): %v4 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.elem_at %v1[%v3] hlrir.yield (%v4) } hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.promise.create { ^bb2(): %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L hlrir.yield (%v2) } hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.promise<int, scalar, no_na, unclassed, unique>): %v2 : !hlrir.index = hlrir.promise.force %v1 hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.closure.create #fn1 () hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.env): %v2 : !hlrir.index = hlrir.env.load %v1, "x" hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved { ^bb1(%v1 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique>): %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.scf.if %v1 then { ^bb2(): hlrir.yield () } else { ^bb3(): hlrir.yield (%v1) } hlrir.return %v2 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.index): %v2 : !hlrir.index = hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(%v1 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique>, %v2 : !hlrir.index): hlrir.cond_br %v1, ^bb2(), ^bb2(%v2) ^bb2(%v3 : !hlrir.index): hlrir.return %v3 } }"#,
    ];
    for c in cases {
        let mut int = SymbolInterner::new();
        let u = parse_hlrir(c, &mut int)?;
        ensure(verify_hlrir(u).is_err(), "verifier negative case")?;
    }
    Ok(())
}

/// Truncates a kitchen-sink `.hlrir` module at every byte boundary to exercise every `expect_*` /
/// `parse_*` EOF and syntax error edge in `parser/`, plus interner capacity exhaustion.
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Returns error if an invalid input unexpectedly succeeds.
fn verify_parser_prefix_truncations_and_capacity() -> RookResult<()> {
    let sink = r#"hlrir.module {
  hlrir.func #fn1 "sink" -> !hlrir.tensor<int, dims(2x2), no_na, class("mycls"), unique> purity=closed_well_behaved {
  ^bb1(%v1 : !hlrir.tensor<int, len(4), no_na, unclassed, unique>, %v2 : !hlrir.promise<int, rank(1), may_na, may_obj, shared>):
    %v3 : !hlrir.env = hlrir.env.alloc
    hlrir.env.store %v3, "k", %v1 super=false
    %v4 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.env.load %v3, "k"
    %v5 : !hlrir.tensor<character, scalar, no_na, unclassed, unique> = hlrir.const_scalar str "hi"
    %v50 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique> = hlrir.const_scalar logical TRUE
    %v51 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x3ff0000000000000)
    %v6 : !hlrir.tensor<complex, scalar, no_na, unclassed, unique> = hlrir.const_scalar complex (1.0, 2.0)
    %v7 : !hlrir.tensor<raw, scalar, no_na, unclassed, unique> = hlrir.const_scalar raw 0x0f
    %v8 : !hlrir.tensor<int, len(2), no_na, unclassed, unique> = hlrir.const_vec int [int 1L, int 2L]
    %v9 : !hlrir.tensor<int, len(2), no_na, unclassed, unique> = hlrir.compact_seq %v4, %v4
    %v10 : !hlrir.tensor<int, len(4), no_na, unclassed, unique> = hlrir.elemental (%v1) in_place=0 {
    ^bb2(%v11 : !hlrir.index):
      %v12 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.elem_at %v1[%v11]
      %v13 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.unary neg %v12
      %v14 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.math abs %v13
      %v15 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v12, %v13
      hlrir.yield (%v15)
    }
    %v16 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.reduce sum %v10 na_rm=true
    %v17 : !hlrir.tensor<int, len(4), no_na, unclassed, unique> = hlrir.matmul %v10, %v10
    %v18 : !hlrir.tensor<int, len(4), no_na, unclassed, unique> = hlrir.transpose %v17
    %v19 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.subset single %v18[%v4, %v4]
    %v20 : !hlrir.tensor<int, len(4), no_na, unclassed, unique> = hlrir.subassign single %v18[%v4, %v4] <- %v19  in_place=false
    %v21 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create sym="x" {
    ^bb3():
      hlrir.yield (%v19)
    }
    %v22 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v21
    %v23 : !hlrir.tensor<closure, scalar, no_na, unclassed, unique> = hlrir.closure.create #fn1 (%v19)
    %v24 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.call direct(#fn1) (%v20, %v21)
    %v25 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.call builtin("c") (%v19, %v22)
    %v26 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.call indirect(%v23) (%v19)
    %v27 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.dispatch_s3 "print" (%v26)
    (%v28 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>, %v29 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>) = hlrir.scf.if %v4 then {
    ^bb4():
      hlrir.yield (%v27, %v27)
    } else {
    ^bb5():
      hlrir.yield (%v27, %v27)
    }
    (%v30 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>) = hlrir.scf.for %v4 to %v4 iter_args(%v28) {
    ^bb6(%v31 : !hlrir.index, %v32 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
      hlrir.yield (%v32)
    }
    (%v33 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>) = hlrir.scf.while iter_args(%v30) cond {
    ^bb7(%v34 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
      hlrir.condition %v4 (%v34)
    } do {
    ^bb8(%v35 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
      hlrir.yield (%v35)
    }
    hlrir.cond_br %v4, ^bb9(%v33), ^bb10(%v33)
  ^bb9(%v36 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
    hlrir.br ^bb10(%v36)
  ^bb10(%v37 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
    hlrir.return %v37
  }
}
"#;
    let mut base_int = SymbolInterner::new();
    let _ = parse_hlrir(sink, &mut base_int)?;

    for cut in 0..sink.len().saturating_sub(2) {
        if sink.is_char_boundary(cut) {
            let prefix = sink.get(..cut).unwrap_or("");
            let mut int = SymbolInterner::new();
            ensure(
                parse_hlrir(prefix, &mut int).is_err(),
                "truncated prefix must fail",
            )?;
        }
    }

    let extra_bad = [
        r#"hlrir.module { hlrir.func #fn "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.tensor<character, scalar, no_na, unclassed, unique> = hlrir.const_scalar str badword hlrir.return %v1 } }"#,
        r#"hlrir.module { hlrir.func #fn1 "f" -> !hlrir.index purity=closed_well_behaved { ^bb1(): %v1 : !hlrir.index = hlrir.closure.create #fn99 () hlrir.return %v1 } }"#,
    ];
    for c in extra_bad {
        let mut int = SymbolInterner::new();
        ensure(parse_hlrir(c, &mut int).is_err(), "extra bad syntax")?;
    }

    let mut zero_cap = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        parse_hlrir(sink, &mut zero_cap).is_err(),
        "interner capacity error in parser",
    )
}

/// Exercises all remaining R constructs in `lower/` plus synthetic `SemaModule` error propagation.
#[test]
fn lower_remaining_r_constructs_and_synthetic_sema_errors() -> RookResult<()> {
    let r_constructs = r#"
        ns1 <- pkg::fn_a
        ns2 <- pkg::"fn_b"
        ns3 <- pkg::...
        ns4 <- pkg::..1
        rec <- list(1L, 2L)
        m1 <- rec$a
        m2 <- rec$"b"
        m3 <- rec$...
        m4 <- rec$..1
        dsub <- rec[[1L]]
        infx <- 1L %in% rec
        "str_lhs" <- 42L
        rec[1L][1L] <- 5L
        rec[[1L]][1L] <- 6L

        carried_fn <- function(cnd) {
            acc <- 1L
            if (cnd) {
                acc <- 2L
            } else {
                acc <- 3L
            }
            if (cnd) {
                acc <- 4L
            }
            while (cnd) {
                if (cnd) { acc <- acc + 1L } else { acc <- acc + 2L }
                if (cnd) { acc <- acc + 3L }
                tmp <- c(acc, )[1L]
                { acc <- tmp }
                for (q in 1L:2L) { acc <- acc + q }
                repeat { acc <- acc + 1L; break }
                break
            }
            repeat {
                acc <- acc + 1L
                break
            }
            acc
        }

        eager_fn <- function(z) z + 1L
        e1 <- eager_fn(5L)
        e2 <- eager_fn()
        outer_v <- 10L
        cap_fn <- function(z) z + outer_v
        c1 <- cap_fn(2L)
        prom_upd <- function(flag, p) {
            if (flag) {
                p[1L] <- 9L
                p
            } else {
                0L
            }
        }
        pu1 <- prom_upd(TRUE, c(1L, 2L))

        s_math <- sqrt(4.0)
        bad_sqrt0 <- sqrt(); bad_sqrt_miss <- sqrt(x = ); bad_t0 <- t(); bad_t_miss <- t(x = )
        int_folds <- list(5L - 2L, 3L * 4L)
        caller_fn <- function(fn_arg) fn_arg(1L)
        c_empty <- c(); c_miss <- c(1L, )
        sum_lab0 <- sum(x = 1L)
        sum_3 <- sum(1L, 2L, 3L)
        sum_unlab2 <- sum(1L, TRUE)
        sum_str_narm <- sum(c(1L, 2L), "na.rm" = TRUE)
        sum_na_narm <- sum(c(1L, 2L), na.rm = NA)
        sum_int_narm <- sum(c(1L, 2L), na.rm = 1L)
        sum_miss0 <- sum(, na.rm = TRUE)
        sum_miss1 <- sum(1L, na.rm = )

        cls_v <- y ~ x
        cls_math <- sqrt(cls_v)
        cls_red <- sum(cls_v)
        cls_tr <- t(cls_v)
        cls_v[1L] <- 2L
        cls_bin <- 1L + cls_v
        cls_seq <- cls_v:2L
        u_sub <- c(1L, 2L); names(u_sub)[1L] <- cls_v
        sub_fn <- function() { v <- c(1L, 2L); v[1L] <- y ~ x }

        dots_for <- function(...) {
            for (... in 1L:2L) 0L
            for (..1 in c(1L, 2L)) 0L
        }
        shadow_ops <- function() {
            `:` <- function(a, b) a
            `+` <- function(a, b) a
            `-` <- function(a, b) a
            `*` <- function(a, b) a
            `/` <- function(a, b) a
            for (i in 1L:2L) i
            (1L:2L) + (3L - 4L) * (5L / 6L)
        }
        nse_laz <- function(a, b) {
            eval(quote(1L))
            if (FALSE) b else a
        }
    "#;
    let (_before, _after) = compile_r_to_hlrir(r_constructs)?;
    verify_synthetic_sema_errors()
}

/// Tests sticky error recording on out-of-bounds handles and interner capacity limits in `lower/`.
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Returns error if invalid synthetic inputs fail to report `RookError`.
fn verify_synthetic_sema_errors() -> RookResult<()> {
    let mut base_int = SymbolInterner::new();
    let ast = parse_source(
        FileId::MIN,
        "f <- function(x) c(x + 1L); f(2L)",
        &mut base_int,
    )?;
    let sema = analyze_module(Unresolved::new(ast), &mut base_int)?;

    let mut zero_int = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        lower_sema_module(&sema, &mut zero_int).is_err(),
        "interner capacity error in lower",
    )?;

    let mut empty_int = SymbolInterner::new();
    ensure(
        lower_sema_module(&sema, &mut empty_int).is_err(),
        "resolve_sym error on mismatched interner",
    )?;

    let zero_span = Span::point(FileId::MIN, BytePos::ZERO);
    let oob_stmt = StmtId::from_zero_index(999).unwrap_or(StmtId::MIN);
    let oob_expr = ExprId::from_zero_index(999).unwrap_or(ExprId::MIN);

    let mut bad_stmt = sema.inner().clone();
    bad_stmt.ast.top_stmts.push(oob_stmt);
    ensure(
        lower_sema_module(&Resolved::new(bad_stmt), &mut base_int).is_err(),
        "oob StmtId",
    )?;

    let mut bad_expr = sema.inner().clone();
    let bad_sid = bad_expr.ast.arena.alloc_stmt(rook_ast::StmtNode {
        expr: oob_expr,
        span: zero_span,
    })?;
    bad_expr.ast.top_stmts.push(bad_sid);
    ensure(
        lower_sema_module(&Resolved::new(bad_expr), &mut base_int).is_err(),
        "oob ExprId",
    )?;

    let mut bad_lam = sema.inner().clone();
    bad_lam.ast.arena = rook_ast::AstArena::new();
    ensure(
        lower_sema_module(&Resolved::new(bad_lam), &mut base_int).is_err(),
        "empty arena lambda",
    )?;

    verify_synthetic_arg_and_binding_errors(sema.inner(), &mut base_int, zero_span)
}

/// Exercises out-of-bounds `ArgId`, `Placeholder`, non-identifier assignment, and `BindingId` errors.
///
/// # Arguments
/// * `sema_inner` - Base [`rook_sema::SemaModule`] template to mutate.
/// * `base_int` - Mutable [`SymbolInterner`].
/// * `zero_span` - Synthetic zero [`Span`].
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Returns error if invalid synthetic inputs fail to report `RookError`.
fn verify_synthetic_arg_and_binding_errors(
    sema_inner: &rook_sema::SemaModule,
    base_int: &mut SymbolInterner,
    zero_span: Span,
) -> RookResult<()> {
    let oob_arg = ArgId::from_zero_index(999).unwrap_or(ArgId::MIN);
    let oob_bind = BindingId::from_zero_index(999).unwrap_or(BindingId::MIN);

    let mut bad_arg = sema_inner.clone();
    let callee_e = bad_arg.ast.arena.alloc_expr(rook_ast::ExprNode {
        kind: rook_ast::ExprKind::Null,
        span: zero_span,
        first_token: 0,
        last_token: 0,
    })?;
    let call_e = bad_arg.ast.arena.alloc_expr(rook_ast::ExprNode {
        kind: rook_ast::ExprKind::Call {
            callee: callee_e,
            args: vec![oob_arg],
        },
        span: zero_span,
        first_token: 0,
        last_token: 0,
    })?;
    let ph_e = bad_arg.ast.arena.alloc_expr(rook_ast::ExprNode {
        kind: rook_ast::ExprKind::Placeholder,
        span: zero_span,
        first_token: 0,
        last_token: 0,
    })?;
    let non_id_assign = bad_arg.ast.arena.alloc_expr(rook_ast::ExprNode {
        kind: rook_ast::ExprKind::Assign {
            op: rook_ast::AssignOp::Left,
            lhs: ph_e,
            rhs: callee_e,
        },
        span: zero_span,
        first_token: 0,
        last_token: 0,
    })?;
    let s1 = bad_arg.ast.arena.alloc_stmt(rook_ast::StmtNode {
        expr: call_e,
        span: zero_span,
    })?;
    let s2 = bad_arg.ast.arena.alloc_stmt(rook_ast::StmtNode {
        expr: non_id_assign,
        span: zero_span,
    })?;
    let s3 = bad_arg.ast.arena.alloc_stmt(rook_ast::StmtNode {
        expr: ph_e,
        span: zero_span,
    })?;
    bad_arg.ast.top_stmts.extend([s1, s2, s3]);
    ensure(
        lower_sema_module(&Resolved::new(bad_arg), base_int).is_err(),
        "oob ArgId",
    )?;

    let mut bad_bind = sema_inner.clone();
    let _ = bad_bind
        .symbol_resolutions
        .insert(ExprId::MIN, rook_sema::SymbolResolution::Exact(oob_bind));
    let call_bad_b = bad_bind.ast.arena.alloc_expr(rook_ast::ExprNode {
        kind: rook_ast::ExprKind::Call {
            callee: ExprId::MIN,
            args: Vec::new(),
        },
        span: zero_span,
        first_token: 0,
        last_token: 0,
    })?;
    let sb = bad_bind.ast.arena.alloc_stmt(rook_ast::StmtNode {
        expr: call_bad_b,
        span: zero_span,
    })?;
    bad_bind.ast.top_stmts.push(sb);
    ensure(
        lower_sema_module(&Resolved::new(bad_bind), base_int).is_err(),
        "oob BindingId",
    )
}
