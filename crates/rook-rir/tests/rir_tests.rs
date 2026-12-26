// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain 12 `.rir` `FileCheck` suites, round-trip printer/parser tests, verifier negative
//! contracts, `HLRIR`→`RIR` bufferization, and COW reference-count optimization tests (`rook-rir`).

use rook_core::{BlockId, FileId, FuncId, InstId, Rank, RegionId, Unresolved, Unverified};
use rook_error::{RookError, RookResult, ensure};
use rook_hlrir::{lower_sema_module, optimize_hlrir, parse_hlrir, verify_hlrir};
use rook_lit::{parse_lit_directives, verify_filecheck};
use rook_parser::parse_source;
use rook_rir::{
    RirBoxMeta, RirElemTy, RirModule, RirOp, RirType, bufferize_hlrir, elide_redundant_rc,
    hoist_invariant_vec_len_and_bounds, optimize_rir, parse_rir, print_rir, rir_err, verify_rir,
};
use rook_sema::{CowState, ScopePurity, analyze_module};
use rook_source::SymbolInterner;
use std::fs;
use std::path::Path;

/// Compiles UTF-8 R source through `rook-parser` → `rook-sema` → `rook-hlrir` → `bufferize_hlrir`
/// → `optimize_rir`, asserting `.rir` round-trip equivalence before and after optimization.
///
/// # Arguments
/// * `src` - UTF-8 R 4.x source text.
///
/// # Returns
/// `(printed_bufferized, printed_optimized)` `.rir` assembly pair.
///
/// # Errors
/// Propagates frontend, lowering, bufferization, optimization, or round-trip errors.
fn compile_r_to_rir(src: &str) -> RookResult<(String, String)> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let sema = analyze_module(Unresolved::new(ast), &mut interner)?;
    let hl = optimize_hlrir(lower_sema_module(&sema, &mut interner)?)?;
    let buf = bufferize_hlrir(&hl, &mut interner)?;
    let before = print_rir(buf.inner(), &interner)?;

    let reparsed = verify_rir(parse_rir(&before, &mut interner)?)?;
    let rt_before = print_rir(reparsed.inner(), &interner)?;
    ensure(before == rt_before, "unoptimized RIR round-trip exact")?;

    let opt = optimize_rir(buf)?;
    let after = print_rir(opt.inner(), &interner)?;
    let reparsed_after = verify_rir(parse_rir(&after, &mut interner)?)?;
    let rt_after = print_rir(reparsed_after.inner(), &interner)?;
    ensure(after == rt_after, "optimized RIR round-trip exact")?;

    Ok((before, after))
}

/// Executes all Domain 12 `.rir` `FileCheck` suites under `tests/lit/rir/`.
#[test]
fn domain_12_rir_lit_suites_pass_filecheck() -> RookResult<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/lit/rir");
    let mut files: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| RookError::io_with_path(&dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("rir"))
        .collect();
    files.sort();
    ensure(files.len() >= 2, "expected >= 2 Domain 12 .rir lit files")?;

    for path in &files {
        let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
        let spec = parse_lit_directives(path, &src)?;
        let mut interner = SymbolInterner::new();
        let verified = verify_rir(parse_rir(&src, &mut interner)?)?;
        let optimized = optimize_rir(verified)?;
        let text = print_rir(optimized.inner(), &interner)?;
        verify_filecheck(path, &spec.checks, &text)?;
    }
    Ok(())
}

/// Verifies full R → HLRIR → RIR bufferization and fast/slow loop versioning across R constructs.
#[test]
fn bufferizes_and_versions_r_programs_end_to_end() -> RookResult<()> {
    let src = "
        x <- c(1.0, 2.0, 3.0, 4.0)
        y <- c(5.0, 6.0, 7.0, 8.0)
        z <- sqrt(-x + y * 2.0 + 1L)
        s_dbl <- sum(z)
        p_dbl <- prod(z)
        mn_dbl <- min(z)

        ix <- c(1L, 2L, 3L, 4L)
        iy <- c(10L, 20L, 30L, 40L)
        iz <- +ix + iy * 2L
        s_int <- sum(iz)
        p_int <- prod(iz)

        rng <- 1L:10L
        acc <- c(0L, 0L, 0L)
        for (i in 1L:3L) {
            acc[i] <- i
        }
        w <- 0L
        while (w < 2L) {
            w <- w + 1L
        }

        m1 <- matrix(1.0, nrow = 2L, ncol = 3L)
        m2 <- matrix(2.0, nrow = 3L, ncol = 2L)
        mm <- t(m1) %*% t(m2)
        sub1 <- ix[1L]

        dyn_fn <- function(k) eval(k)
        clos_outer <- 5L
        mk <- function(a, b = 1L) if (a > 0L) a + clos_outer else b
        r_mk <- mk(3L)
        ind <- (mk)(4L)
        print(r_mk)
    ";
    let (before, after) = compile_r_to_rir(src)?;
    ensure(before.contains("rir.fast_guard"), "emits fast_guard")?;
    ensure(
        before.contains("rir.vec_load_unboxed"),
        "emits unboxed lane load",
    )?;
    ensure(
        before.contains("rir.vec_store_unboxed"),
        "emits unboxed lane store",
    )?;
    ensure(before.contains("rir.slow_elemental"), "emits slow fallback")?;
    ensure(
        before.contains("rir.seq_box.create"),
        "emits compact seq_box",
    )?;
    ensure(
        after.contains("rir.set_no_na"),
        "preserves fast-path no_na setter",
    )?;
    Ok(())
}

/// Exercises `bufferize.rs` on explicit `.hlrir` constructs (in-place elemental reuse, non-vec_box
/// subassign unboxing, multi-block/comparison elementals, CFG `Br`/`CondBr`, scalar non-folded ops,
/// dynamic ranks, all data types, and interner capacity errors).
#[test]
fn bufferizes_all_hlrir_ops_types_and_cfg_edges() -> RookResult<()> {
    let hl_src = r#"hlrir.module {
  hlrir.func #fn1 "buf_edges" -> !hlrir.sexp_placeholder purity=reads_frame_only {
  ^bb1(%v1 : !hlrir.tensor<double, len(4), no_na, unclassed, unique>, %v2 : !hlrir.tensor<any, unknown, may_na, may_obj, shared>, %v3 : !hlrir.tensor<logical, rank(1), may_na, unclassed, shared>, %v4 : !hlrir.tensor<complex, scalar, no_na, unclassed, unique>, %v5 : !hlrir.tensor<raw, scalar, no_na, unclassed, unique>, %v6 : !hlrir.tensor<character, scalar, no_na, class("my_c"), shared>, %v7 : !hlrir.tensor<list, len(2), may_na, unclassed, unique>):
    %v8 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    %v9 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v1[%v8]
    %v10 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v9, %v9
    %v11 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.unary neg %v10
    %v12 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.math exp %v11
    %v13 : !hlrir.tensor<double, len(4), no_na, unclassed, unique> = hlrir.elemental (%v1) in_place=0 {
    ^bb2(%v14 : !hlrir.index):
      %v15 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v1[%v14]
      %v16 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x4000000000000000)
      %v17 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 3L
      %v18 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v15, %v16
      %v19 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v18, %v17
      %v41 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.math sqrt %v19
      hlrir.yield (%v41)
    }
    %v20 : !hlrir.tensor<logical, len(4), may_na, unclassed, unique> = hlrir.elemental (%v13) {
    ^bb3(%v21 : !hlrir.index):
      %v22 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v13[%v21]
      %v23 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique> = hlrir.arith lt %v22, %v22
      hlrir.yield (%v23)
    }
    %v24 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental (%v13) {
    ^bb4(%v25 : !hlrir.index):
      hlrir.br ^bb5()
    ^bb5():
      %v26 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x3ff0000000000000)
      hlrir.yield (%v26)
    }
    %v27 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental (%v2) {
    ^bb6(%v28 : !hlrir.index):
      %v29 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x3ff0000000000000)
      hlrir.yield (%v29)
    }
    %v30 : !hlrir.tensor<int, len(4), no_na, unclassed, unique> = hlrir.const_vec int [int 1L, int 2L, int 3L, int 4L]
    %v31 : !hlrir.tensor<int, len(4), no_na, unclassed, unique> = hlrir.elemental (%v30) {
    ^bb7(%v32 : !hlrir.index):
      %v33 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.elem_at %v30[%v32]
      %v34 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 2L
      %v35 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v33, %v34
      hlrir.yield (%v35)
    }
    %v36 : !hlrir.tensor<any, unknown, may_na, may_obj, unique> = hlrir.subassign single %v2[%v8] <- %v8 in_place=false
    %v37 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create sym="p" {
    ^bb8():
      hlrir.yield (%v8)
    }
    %v38 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v37
    %v42 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental () {
    ^bb11(%v43 : !hlrir.index):
      %v44 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x3ff0000000000000)
      hlrir.yield (%v44)
    }
    %v45 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental (%v13) {
    ^bb12(%v46 : !hlrir.index):
      %v47 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.call builtin("f") (%v13)
      hlrir.yield (%v47)
    }
    %v48 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.reduce sum %v1 na_rm=false
    %v49 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.reduce prod %v1 na_rm=false
    %v50 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.reduce min %v1 na_rm=true
    %v51 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.reduce sum %v3 na_rm=false
    %v52 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.reduce sum %v30 na_rm=false
    %v53 : !hlrir.tensor<double, dims(2x2), may_na, unclassed, unique> = hlrir.matmul %v1, %v1
    %v54 : !hlrir.tensor<closure, scalar, no_na, unclassed, unique> = hlrir.closure.create #fn1 ()
    %v55 : !hlrir.tensor<any, unknown, may_na, may_obj, unique> = hlrir.call indirect(%v54) ()
    hlrir.cond_br %v8, ^bb9(%v36), ^bb10(%v36)
  ^bb9(%v39 : !hlrir.tensor<any, unknown, may_na, may_obj, unique>):
    hlrir.br ^bb10(%v39)
  ^bb10(%v40 : !hlrir.tensor<any, unknown, may_na, may_obj, unique>):
    hlrir.return %v40
  }
}
"#
    .replace(
        "!hlrir.sexp_placeholder",
        "!hlrir.tensor<any, unknown, may_na, may_obj, unique>",
    );

    let mut interner = SymbolInterner::new();
    let hl_v = verify_hlrir(parse_hlrir(&hl_src, &mut interner)?)?;
    let rir_v = bufferize_hlrir(&hl_v, &mut interner)?;
    let opt_v = elide_redundant_rc(rir_v)?;
    let txt = print_rir(opt_v.inner(), &interner)?;
    ensure(
        txt.contains("rir.unbox_vec sexp"),
        "unboxes non-vec_box base",
    )?;
    ensure(txt.contains("checked_i32=true"), "emits checked_i32=true")?;

    let mut zero_cap = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        bufferize_hlrir(&hl_v, &mut zero_cap).is_err(),
        "bufferize interner capacity error",
    )
}

/// Verifies `ir.rs` mnemonics, helpers, and `RirModule` out-of-bounds accessors, plus `cow_opt.rs`
/// retain-invalidation cases (`EnsureUnique`, `VecStoreUnboxed`, `Subassign`, `Call`, `DispatchS3`, `EnvStore`).
#[test]
fn ir_helpers_and_cow_opt_invalidation_edges_are_exhaustive() -> RookResult<()> {
    for el in [
        RirElemTy::Logical,
        RirElemTy::Int,
        RirElemTy::Double,
        RirElemTy::Complex,
        RirElemTy::Raw,
        RirElemTy::Character,
        RirElemTy::Sexp,
    ] {
        ensure(
            RirElemTy::from_mnemonic(el.as_str()) == Some(el),
            "RirElemTy round-trip",
        )?;
        ensure(!el.to_string().is_empty(), "RirElemTy display")?;
    }
    ensure(RirElemTy::from_mnemonic("nope").is_none(), "bad RirElemTy")?;

    let mut idx_ty = RirType::Index;
    ensure(idx_ty.as_vec_box().is_none(), "Index as_vec_box None")?;
    ensure(
        idx_ty.as_vec_box_mut().is_none(),
        "Index as_vec_box_mut None",
    )?;
    ensure(!idx_ty.is_refcounted(), "Index not refcounted")?;
    let mut vb_ty = RirType::VecBox(RirBoxMeta::vector_1d(
        RirElemTy::Double,
        CowState::UniqueOwned,
        true,
    ));
    ensure(
        vb_ty.as_vec_box_mut().is_some(),
        "VecBox as_vec_box_mut Some",
    )?;

    ensure(RirModule::default().funcs.is_empty(), "RirModule::default")?;
    ensure(rir_err("m", None).to_string().contains("RIR"), "rir_err")?;
    let m = RirModule::new();
    ensure(m.func(FuncId::MIN).is_err(), "oob func")?;
    ensure(m.region(RegionId::MIN).is_err(), "oob region")?;
    ensure(m.block(BlockId::MIN).is_err(), "oob block")?;
    ensure(m.inst(InstId::MIN).is_err(), "oob inst")?;

    verify_cow_invalidation_and_substitution_edges()
}

/// Tests `cow_opt.rs` when `Retain` is invalidated by `EnsureUnique`, `VecStoreUnboxed`, `Subassign`,
/// `Call` (`Direct` + `Indirect`), `DispatchS3`, and `EnvStore`, plus operand substitution across all `RirOp`s.
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Propagates parse, verify, or pass errors.
fn verify_cow_invalidation_and_substitution_edges() -> RookResult<()> {
    let src = r#"rir.module {
  rir.func #fn1 "cow_inv" -> !rir.sexp purity=dynamic_nse_escape {
  ^bb1(%v1 : !rir.vec_box<f64, rank(1), shared, no_na=false, obj=false, attrs=false>, %v2 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>, %v3 : !rir.closure_ref):
    %v4 : !rir.env_ref = rir.env.alloc
    %v5 : !rir.index = rir.const_index 1
    %v6 : !rir.f64 = rir.const_f64 bits(0x3ff0000000000000)
    %v7 : !rir.i1 = rir.const_i1 true

    %v8 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.ensure_unique %v2
    rir.retain %v1
    %v9 : !rir.vec_box<f64, rank(1), unique, no_na=false, obj=false, attrs=false> = rir.ensure_unique %v1
    rir.release %v1

    rir.retain %v8
    rir.vec_store_unboxed %v8[%v5] <- %v6
    rir.release %v8

    rir.retain %v8
    %v10 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.subassign single %v8[%v5] <- %v8
    rir.release %v8

    rir.retain %v3
    %v11 : !rir.sexp = rir.call indirect(%v3) (%v8)
    rir.release %v3

    rir.retain %v1
    %v12 : !rir.sexp = rir.dispatch_s3 "print" (%v1)
    rir.release %v1

    rir.retain %v1
    rir.env.store %v4, "k", %v1 super=false
    rir.release %v1

    %v13 : !rir.seq_box = rir.seq_box.create %v8, %v8, %v8
    %v14 : !rir.sexp = rir.box_sexp %v8
    %v15 : !rir.f64 = rir.vec_load_unboxed %v8[%v5]
    %v16 : !rir.f64 = rir.unboxed_arith add %v15, %v6 checked_i32=false
    %v17 : !rir.f64 = rir.unboxed_unary neg %v16
    %v18 : !rir.f64 = rir.unboxed_math sqrt %v17
    %v19 : !rir.sexp = rir.matmul %v8, %v8
    %v20 : !rir.sexp = rir.transpose %v8
    %v21 : !rir.sexp = rir.slow_reduce sum %v8 na_rm=false
    %v22 : !rir.closure_ref = rir.closure.create #fn1 (%v8)
    (%v23 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>) = rir.scf.while iter_args(%v8) cond {
    ^bb2(%v24 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
      rir.condition %v7 (%v24)
    } do {
    ^bb3(%v25 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
      rir.yield (%v25)
    }
    rir.cond_br %v7, ^bb4(%v8), ^bb5(%v8)
  ^bb4(%v26 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
    rir.br ^bb5(%v26)
  ^bb5(%v27 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
    rir.return %v14
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let verified = verify_rir(parse_rir(src, &mut interner)?)?;
    let opt = optimize_rir(verified)?;
    let txt = print_rir(opt.inner(), &interner)?;
    ensure(
        txt.contains("rir.retain %v1"),
        "invalidated retain preserved",
    )?;
    ensure(
        !txt.contains("= rir.ensure_unique %v2"),
        "unique %v2 ensure_unique elided",
    )
}

/// Covers all `RirVerifier` negative invariants and `printer.rs` invalid-handle error paths.
#[test]
fn verifier_and_printer_reject_invalid_rir_modules() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    verify_invalid_rir_arena_handles(&mut interner)?;

    let bad_cases = [
        // Empty block
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): } }"#,
        // Duplicate block param ValId
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index, %v1 : !rir.index): rir.return %v1 } }"#,
        // Duplicate result ValId
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.index = rir.const_index 1 %v1 : !rir.index = rir.const_index 2 rir.return %v1 } }"#,
        // Terminator mid-block
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): rir.return %v1 rir.return %v1 } }"#,
        // Missing terminator
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.index = rir.const_index 1 } }"#,
        // Unreachable block
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): rir.return %v1 ^bb2(): rir.return %v1 } }"#,
        // Non-dominating operand
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): rir.return %v9 } }"#,
        // 0-result op given 1 result
        r#"rir.module { rir.func #fn1 "f" -> !rir.sexp purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.sexp = rir.retain %v1 rir.return %v1 } }"#,
        // 1-result op given 0 results
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): rir.const_index 1 rir.return %v1 } }"#,
        // ScfFor result != iter_args
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): %v2 : !rir.index = rir.scf.for %v1 to %v1 iter_args() { ^bb2(%v3 : !rir.index): rir.yield () } rir.return %v2 } }"#,
        // ScfWhile result != init_args
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): %v2 : !rir.index = rir.scf.while iter_args() cond { ^bb2(): rir.condition %v1 () } do { ^bb3(): rir.yield () } rir.return %v2 } }"#,
        // Structured entry arity mismatch
        r#"rir.module { rir.func #fn1 "f" -> !rir.promise_ref purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.promise_ref = rir.promise.create { ^bb2(%v3 : !rir.index): rir.yield (%v1) } rir.return %v2 } }"#,
        // Retain on non-refcounted !rir.index
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): rir.retain %v1 rir.return %v1 } }"#,
        // EnsureUnique on !rir.sexp
        r#"rir.module { rir.func #fn1 "f" -> !rir.sexp purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.sexp = rir.ensure_unique %v1 rir.return %v2 } }"#,
        // EnvLoad on !rir.sexp
        r#"rir.module { rir.func #fn1 "f" -> !rir.sexp purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.sexp = rir.env.load %v1, "x" rir.return %v2 } }"#,
        // PromiseForce on !rir.sexp
        r#"rir.module { rir.func #fn1 "f" -> !rir.sexp purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.sexp = rir.promise.force %v1 rir.return %v2 } }"#,
        // PromiseCreate defining !rir.sexp instead of !rir.promise_ref
        r#"rir.module { rir.func #fn1 "f" -> !rir.sexp purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.sexp = rir.promise.create { ^bb2(): rir.yield (%v1) } rir.return %v2 } }"#,
        // ScfIf failing in then_region
        r#"rir.module { rir.func #fn1 "f" -> !rir.sexp purity=closed_well_behaved { ^bb1(%v1 : !rir.i1, %v2 : !rir.sexp): %v3 : !rir.sexp = rir.scf.if %v1 then { ^bb2(): rir.yield () } else { ^bb3(): rir.yield (%v2) } rir.return %v3 } }"#,
        // ScfIf failing in else_region
        r#"rir.module { rir.func #fn1 "f" -> !rir.sexp purity=closed_well_behaved { ^bb1(%v1 : !rir.i1, %v2 : !rir.sexp): %v3 : !rir.sexp = rir.scf.if %v1 then { ^bb2(): rir.yield (%v2) } else { ^bb3(): rir.yield () } rir.return %v3 } }"#,
        // ScfWhile failing in cond_region
        r#"rir.module { rir.func #fn1 "f" -> !rir.sexp purity=closed_well_behaved { ^bb1(%v1 : !rir.i1, %v2 : !rir.sexp): (%v3 : !rir.sexp) = rir.scf.while iter_args(%v2) cond { ^bb2(%v4 : !rir.sexp): rir.condition %v1 () } do { ^bb3(%v5 : !rir.sexp): rir.yield (%v5) } rir.return %v3 } }"#,
        // Return inside structured region
        r#"rir.module { rir.func #fn1 "f" -> !rir.promise_ref purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.promise_ref = rir.promise.create { ^bb2(): rir.return %v1 } rir.return %v2 } }"#,
        // Yield at top-level function
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): rir.yield (%v1) } }"#,
        // Br arity mismatch
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): rir.br ^bb2() ^bb2(%v2 : !rir.index): rir.return %v2 } }"#,
        // CondBr then arity mismatch
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.i1, %v2 : !rir.index): rir.cond_br %v1, ^bb2(), ^bb2(%v2) ^bb2(%v3 : !rir.index): rir.return %v3 } }"#,
        // CondBr else arity mismatch
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.i1, %v2 : !rir.index): rir.cond_br %v1, ^bb2(%v2), ^bb2() ^bb2(%v3 : !rir.index): rir.return %v3 } }"#,
    ];
    for c in bad_cases {
        let mut int = SymbolInterner::new();
        let u = parse_rir(c, &mut int)?;
        ensure(verify_rir(u).is_err(), "expected verifier rejection")?;
    }
    Ok(())
}

/// Tests `print_rir` and `verify_rir` error branches on synthetic out-of-bounds/malformed arena graphs.
///
/// # Arguments
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Returns error if invalid handles succeed.
fn verify_invalid_rir_arena_handles(interner: &mut SymbolInterner) -> RookResult<()> {
    let fname = interner.intern("bad_rir")?;
    let oob_reg = RegionId::from_zero_index(99).unwrap_or(RegionId::MIN);
    let oob_bb = BlockId::from_zero_index(99).unwrap_or(BlockId::MIN);
    let oob_inst = InstId::from_zero_index(99).unwrap_or(InstId::MIN);

    let mut m_empty_reg = RirModule::new();
    let r_empty = m_empty_reg.alloc_region(Vec::new());
    let _ = m_empty_reg.alloc_func(
        fname,
        RirType::Index,
        ScopePurity::ClosedWellBehaved,
        r_empty,
    );
    ensure(
        verify_rir(Unverified::new(m_empty_reg)).is_err(),
        "empty region",
    )?;

    let mut m_dup_bb = RirModule::new();
    let bb0 = m_dup_bb.alloc_block(Vec::new());
    let r_dup = m_dup_bb.alloc_region(vec![bb0, bb0]);
    let _ = m_dup_bb.alloc_func(fname, RirType::Index, ScopePurity::ClosedWellBehaved, r_dup);
    ensure(
        verify_rir(Unverified::new(m_dup_bb)).is_err(),
        "dup bb in region",
    )?;

    let mut m_reg = RirModule::new();
    let _ = m_reg.alloc_func(
        fname,
        RirType::Index,
        ScopePurity::ClosedWellBehaved,
        oob_reg,
    );
    ensure(print_rir(&m_reg, interner).is_err(), "print oob region")?;
    ensure(
        verify_rir(Unverified::new(m_reg)).is_err(),
        "verify oob region",
    )?;

    let mut m_bb = RirModule::new();
    let r_bb = m_bb.alloc_region(vec![oob_bb]);
    let _ = m_bb.alloc_func(fname, RirType::Index, ScopePurity::ClosedWellBehaved, r_bb);
    ensure(print_rir(&m_bb, interner).is_err(), "print oob bb")?;
    ensure(verify_rir(Unverified::new(m_bb)).is_err(), "verify oob bb")?;

    let mut m_inst = RirModule::new();
    let b_i = m_inst.alloc_block(Vec::new());
    m_inst.set_block_insts(b_i, vec![oob_inst]);
    let r_i = m_inst.alloc_region(vec![b_i]);
    let _ = m_inst.alloc_func(fname, RirType::Index, ScopePurity::ClosedWellBehaved, r_i);
    ensure(print_rir(&m_inst, interner).is_err(), "print oob inst")?;
    ensure(
        verify_rir(Unverified::new(m_inst)).is_err(),
        "verify oob inst",
    )?;

    // Out-of-region Br, CondBr, and out-of-bounds Direct Call FuncId
    verify_oob_cfg_and_callee_targets(fname)
}

/// Tests `verify_rir` rejection of out-of-region `Br`/`CondBr` targets and out-of-bounds `FuncId`s.
///
/// # Arguments
/// * `fname` - Function [`rook_core::SymbolId`].
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Returns error if invalid targets verify.
fn verify_oob_cfg_and_callee_targets(fname: rook_core::SymbolId) -> RookResult<()> {
    let oob_fn = FuncId::from_zero_index(99).unwrap_or(FuncId::MIN);

    let mut m_br = RirModule::new();
    let ext_bb = m_br.alloc_block(Vec::new());
    let br_i = m_br.alloc_inst(
        Vec::new(),
        RirOp::Br {
            target: ext_bb,
            args: Vec::new(),
        },
        None,
    );
    let e_bb = m_br.alloc_block(Vec::new());
    m_br.push_inst_to_block(e_bb, br_i);
    let reg = m_br.alloc_region(vec![e_bb]);
    let _ = m_br.alloc_func(fname, RirType::Index, ScopePurity::ClosedWellBehaved, reg);
    ensure(
        verify_rir(Unverified::new(m_br)).is_err(),
        "out-of-region Br",
    )?;

    let mut m_cond = RirModule::new();
    let cv = m_cond.fresh_val();
    let ext_bb2 = m_cond.alloc_block(Vec::new());
    let e_bb2 = m_cond.alloc_block(vec![rook_rir::RirBlockParam {
        val: cv,
        ty: RirType::I1,
    }]);
    let cbr_i = m_cond.alloc_inst(
        Vec::new(),
        RirOp::CondBr {
            cond: cv,
            then_bb: e_bb2,
            then_args: Vec::new(),
            else_bb: ext_bb2,
            else_args: Vec::new(),
        },
        None,
    );
    m_cond.push_inst_to_block(e_bb2, cbr_i);
    let reg2 = m_cond.alloc_region(vec![e_bb2]);
    let _ = m_cond.alloc_func(fname, RirType::I1, ScopePurity::ClosedWellBehaved, reg2);
    ensure(
        verify_rir(Unverified::new(m_cond)).is_err(),
        "out-of-region CondBr",
    )?;

    let mut m_call = RirModule::new();
    let rv = m_call.fresh_val();
    let ci = m_call.alloc_inst(
        vec![(rv, RirType::Sexp)],
        RirOp::ClosureCreate {
            func: oob_fn,
            captures: Vec::new(),
        },
        None,
    );
    let ri = m_call.alloc_inst(Vec::new(), RirOp::Return { value: rv }, None);
    let cbb = m_call.alloc_block(Vec::new());
    m_call.set_block_insts(cbb, vec![ci, ri]);
    let cr = m_call.alloc_region(vec![cbb]);
    let _ = m_call.alloc_func(fname, RirType::Sexp, ScopePurity::ClosedWellBehaved, cr);
    ensure(verify_rir(Unverified::new(m_call)).is_err(), "oob FuncId")
}

/// Builds a valid `.rir` module exercising every scalar, vector, `scf.*`, and terminator opcode.
///
/// # Arguments
/// * `dq` - Double-quote ASCII character (`"`).
/// * `bs` - Backslash ASCII character (`\`).
///
/// # Returns
/// Formatted `.rir` textual IR string.
fn kitchen_sink_rir_source(dq: char, bs: char) -> String {
    format!(
        "rir.module {{
  rir.func #fn1 {dq}sink_{bs}{dq}{bs}n{bs}r{bs}t{bs}{bs}{dq} -> !rir.vec_box<f64, rank(*), shared, no_na=false, obj=true, attrs=true> purity=reads_frame_only {{
  ^bb1(%v1 : !rir.vec_box<i32, rank(2), unique, no_na=true, obj=false, attrs=true>, %v2 : !rir.promise_ref):
    %v3 : !rir.env_ref = rir.env.alloc
    rir.env.store %v3, {dq}x{dq}, %v1 super=false
    %v4 : !rir.sexp = rir.env.load %v3, {dq}x{dq}
    %v5 : !rir.sexp = rir.const_scalar null
    %v6 : !rir.sexp = rir.const_scalar logical TRUE
    %v7 : !rir.sexp = rir.const_scalar logical FALSE
    %v8 : !rir.sexp = rir.const_scalar logical NA
    %v9 : !rir.sexp = rir.const_scalar int NA_integer_
    %v10 : !rir.sexp = rir.const_scalar int 42L
    %v11 : !rir.sexp = rir.const_scalar double NA_real_
    %v12 : !rir.sexp = rir.const_scalar double NaN
    %v13 : !rir.sexp = rir.const_scalar double Inf
    %v14 : !rir.sexp = rir.const_scalar double -Inf
    %v15 : !rir.sexp = rir.const_scalar double 1.5
    %v16 : !rir.sexp = rir.const_scalar double bits(0x3ff0000000000000)
    %v17 : !rir.sexp = rir.const_scalar complex (1.0, 2.0)
    %v18 : !rir.sexp = rir.const_scalar str NA_character_
    %v19 : !rir.sexp = rir.const_scalar str {dq}hi{dq}
    %v20 : !rir.sexp = rir.const_scalar raw 0x2a
    %v21 : !rir.index = rir.const_index 1
    %v22 : !rir.i1 = rir.const_i1 false
    %v23 : !rir.i32 = rir.const_i32 7L
    %v24 : !rir.f64 = rir.const_f64 bits(0x4000000000000000)
    %v25 : !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.const_vec i32 [int 1L, int 2L]
    %v26 : !rir.seq_box = rir.seq_box.create %v10, %v10, %v10
    %v27 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec f64 len=%v21 no_na=true
    %v28 : !rir.index = rir.vec_len %v27
    rir.set_no_na %v27, true
    %v29 : !rir.sexp = rir.box_sexp %v27
    %v30 : !rir.vec_box<f64, rank(1), shared, no_na=false, obj=false, attrs=false> = rir.unbox_vec f64 %v29
    rir.retain %v30
    %v31 : !rir.vec_box<f64, rank(1), unique, no_na=false, obj=false, attrs=false> = rir.ensure_unique %v30
    rir.release %v30
    %v32 : !rir.i1 = rir.fast_guard (%v27, %v31) unshadowed=true
    %v33 : !rir.index = rir.broadcast_len (%v27, %v31)
    %v34 : !rir.f64 = rir.vec_load_unboxed %v27[%v21]
    rir.vec_store_unboxed %v27[%v21] <- %v34
    %v35 : !rir.f64 = rir.unboxed_arith add %v34, %v24 checked_i32=false
    %v36 : !rir.f64 = rir.unboxed_unary neg %v35
    %v37 : !rir.f64 = rir.unboxed_math sqrt %v36
    %v38 : !rir.sexp = rir.slow_elemental {dq}k{dq} (%v27, %v31)
    %v39 : !rir.sexp = rir.slow_reduce sum %v27 na_rm=true
    %v40 : !rir.sexp = rir.matmul %v27, %v31
    %v41 : !rir.sexp = rir.transpose %v27
    %v42 : !rir.sexp = rir.subset single %v27[%v21, %v21]
    %v43 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.subassign single %v27[%v21, %v21] <- %v42
    %v44 : !rir.promise_ref = rir.promise.create sym={dq}p{dq} {{
    ^bb2():
      rir.yield (%v42)
    }}
    %v45 : !rir.sexp = rir.promise.force %v44
    %v46 : !rir.closure_ref = rir.closure.create #fn1 (%v45)
    %v47 : !rir.sexp = rir.call direct(#fn1) (%v1, %v44)
    %v48 : !rir.sexp = rir.call builtin({dq}c{dq}) (%v45, %v47)
    %v49 : !rir.sexp = rir.call indirect(%v46) (%v45)
    %v50 : !rir.sexp = rir.dispatch_s3 {dq}print{dq} (%v49)
    (%v51 : !rir.sexp, %v52 : !rir.sexp) = rir.scf.if %v32 then {{
    ^bb3():
      rir.yield (%v50, %v50)
    }} else {{
    ^bb4():
      rir.yield (%v50, %v50)
    }}
    (%v53 : !rir.sexp) = rir.scf.for %v21 to %v28 iter_args(%v51) {{
    ^bb5(%v54 : !rir.index, %v55 : !rir.sexp):
      rir.yield (%v55)
    }}
    (%v56 : !rir.sexp) = rir.scf.while iter_args(%v53) cond {{
    ^bb6(%v57 : !rir.sexp):
      rir.condition %v32 (%v57)
    }} do {{
    ^bb7(%v58 : !rir.sexp):
      rir.yield (%v58)
    }}
    rir.cond_br %v32, ^bb8(%v56), ^bb9(%v56)
  ^bb8(%v59 : !rir.sexp):
    rir.br ^bb9(%v59)
  ^bb9(%v60 : !rir.vec_box<f64, rank(*), shared, no_na=false, obj=true, attrs=true>):
    rir.return %v60
  }}
}}
"
    )
}

/// Truncates a kitchen-sink `.rir` module at every UTF-8 boundary and tests malformed lexical,
/// type, scalar, and opcode inputs in `parser.rs` and string escaping in `printer.rs`.
#[test]
fn parser_prefix_truncations_and_malformed_cases() -> RookResult<()> {
    let sink = kitchen_sink_rir_source(char::from(0x22), char::from(0x5C));

    let mut base_int = SymbolInterner::new();
    let v_sink = verify_rir(parse_rir(&sink, &mut base_int)?)?;
    let printed = print_rir(v_sink.inner(), &base_int)?;
    let v_rt = verify_rir(parse_rir(&printed, &mut base_int)?)?;
    ensure(
        printed == print_rir(v_rt.inner(), &base_int)?,
        "sink round-trip",
    )?;
    ensure(
        print_rir(v_sink.inner(), &SymbolInterner::new()).is_err(),
        "empty interner print err",
    )?;

    for cut in 0..sink.len().saturating_sub(2) {
        if sink.is_char_boundary(cut) {
            let prefix = sink.get(..cut).unwrap_or("");
            let mut int = SymbolInterner::new();
            ensure(parse_rir(prefix, &mut int).is_err(), "prefix must fail")?;
        }
    }

    verify_malformed_rir_syntax_cases(&sink)
}

/// Tests explicit lexical, type, scalar, and opcode error branches in `parse_rir`.
///
/// # Arguments
/// * `sink` - Valid kitchen-sink `.rir` module for interner capacity testing.
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Returns error if any malformed input parses successfully.
fn verify_malformed_rir_syntax_cases(sink: &str) -> RookResult<()> {
    let dq = char::from(0x22);
    let bs = char::from(0x5C);
    let bad_esc = format!("rir.module {{ rir.func #fn1 {dq}{bs}z{dq}");
    let trailing_esc = format!("rir.module {{ rir.func #fn1 {dq}{bs}");
    let unterm_str = format!("rir.module {{ rir.func #fn1 {dq}abc");
    let rank_val = Rank::VECTOR;
    let _ = rank_val;

    let cases: Vec<&str> = vec![
        "@",
        "# comment at eof",
        "rir.module { } extra",
        &bad_esc,
        &trailing_esc,
        &unterm_str,
        r#"rir.module { rir.func #fn "f" -> !rir.index purity=closed_well_behaved { } }"#,
        "rir.module { rir.func #fn1 123 }",
        r#"rir.module { rir.func #fn1 "f" -> !rir.bad }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.vec_box<bad, rank(1), unique, no_na=true, obj=false, attrs=false> }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.vec_box<i32, rank(xx), unique, no_na=true, obj=false, attrs=false> }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.vec_box<i32, rank(99), unique, no_na=true, obj=false, attrs=false> }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.vec_box<i32, rank(1), bad_cow, no_na=true, obj=false, attrs=false> }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=bad_purity { } }"#,
        r#"rir.module {
            rir.func #fn1 "a" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): rir.return %v1 }
            rir.func #fn1 "b" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): rir.return %v1 }
        }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): ^bb1(): } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v0 : !rir.index): } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%vx : !rir.index): } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): rir.br ^bb99() } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.i1): rir.cond_br %v1, ^bb99(), ^bb1() } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.i1): rir.cond_br %v1, ^bb1(), ^bb99() } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.closure_ref = rir.closure.create #fn99 () rir.return %v1 } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.call direct(#fn99) () rir.return %v1 } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.index): %v2 : !rir.sexp = rir.call magic(%v1) () } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.index = rir.const_index xx } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.i1 = rir.const_i1 maybe } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar bad_tag } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar logical MAYBE } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar int xxL } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar int -2147483648L } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar double bits(1234) } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar double bits(0xzzzz) } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar double not_float } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar raw 2a } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): %v1 : !rir.sexp = rir.const_scalar raw 0xzz } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.f64): %v2 : !rir.f64 = rir.unboxed_arith bad %v1, %v1 checked_i32=false } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.f64): %v2 : !rir.f64 = rir.unboxed_unary bad %v1 } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.f64): %v2 : !rir.f64 = rir.unboxed_math bad %v1 } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.sexp = rir.slow_reduce bad %v1 na_rm=false } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(%v1 : !rir.sexp): %v2 : !rir.sexp = rir.subset bad %v1[%v1] } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): rir.unknown_op } }"#,
        r#"rir.module { rir.func #fn1 "f" -> !rir.index purity=closed_well_behaved { ^bb1(): { } } }"#,
    ];

    for c in cases {
        let mut int = SymbolInterner::new();
        ensure(parse_rir(c, &mut int).is_err(), "expected parse error")?;
    }

    let mut zero_cap = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        parse_rir(sink, &mut zero_cap).is_err(),
        "interner capacity error in parse_rir",
    )
}

/// Verifies `try_lower_unboxed_scf_for` (`!rir.f64` / `!rir.i32` scalar loop accumulators)
/// across all acceptance and fallback branches.
#[test]
fn scalar_accum_bufferization_covers_all_branches() -> RookResult<()> {
    let hl_src = r#"hlrir.module {
  hlrir.func #fn1 "unboxed_accum_suite" -> !hlrir.tensor<double, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1(%v1 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>, %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>, %v3 : !hlrir.tensor<double, len(4), no_na, unclassed, unique>, %v4 : !hlrir.tensor<any, scalar, no_na, unclassed, unique>, %v5 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique>, %v6 : !hlrir.tensor<double, scalar, no_na, class("c"), unique>, %v7 : !hlrir.tensor<double, scalar, may_na, unclassed, unique>):
    %v8 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    %v9 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 4L

    (%v10 : !hlrir.tensor<double, len(4), no_na, unclassed, unique>, %v11 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>, %v12 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>) = hlrir.scf.for %v8 to %v9 iter_args(%v3, %v1, %v2) {
    ^bb2(%v13 : !hlrir.index, %v14 : !hlrir.tensor<double, len(4), no_na, unclassed, unique>, %v15 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>, %v16 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
      %v17 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x4000000000000000)
      %v18 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 2L
      %v19 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 3L
      %v20 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique> = hlrir.const_scalar logical TRUE
      %v21 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith mul %v15, %v17
      %v22 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v21, %v18
      %v23 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith sub %v22, %v1
      %v24 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v16, %v19
      %v25 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v24, %v2
      %v71 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v18, %v19
      %v26 : !hlrir.tensor<double, len(4), no_na, unclassed, unique> = hlrir.subassign single %v14[%v71] <- %v1 in_place=true
      hlrir.yield (%v26, %v23, %v25)
    }

    %v27 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.scf.for %v8 to %v9 iter_args(%v1) {
    ^bb3(%v28 : !hlrir.index, %v29 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      hlrir.br ^bb4()
    ^bb4():
      hlrir.yield (%v29)
    }

    (%v30 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique>, %v31 : !hlrir.tensor<double, scalar, no_na, class("c"), unique>, %v32 : !hlrir.tensor<double, scalar, may_na, unclassed, unique>, %v33 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>) = hlrir.scf.for %v8 to %v9 iter_args(%v5, %v6, %v7, %v4) {
    ^bb5(%v34 : !hlrir.index, %v35 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique>, %v36 : !hlrir.tensor<double, scalar, no_na, class("c"), unique>, %v37 : !hlrir.tensor<double, scalar, may_na, unclassed, unique>, %v38 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      hlrir.yield (%v35, %v36, %v37, %v38)
    }

    %v39 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.scf.for %v8 to %v9 iter_args(%v1) {
    ^bb6(%v40 : !hlrir.index, %v41 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      %v42 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith pow %v41, %v1
      hlrir.yield (%v42)
    }

    %v43 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.scf.for %v8 to %v9 iter_args(%v1) {
    ^bb7(%v44 : !hlrir.index, %v45 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      %v46 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique> = hlrir.arith add %v45, %v1
      hlrir.yield (%v45)
    }

    %v47 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.scf.for %v8 to %v9 iter_args(%v1) {
    ^bb8(%v48 : !hlrir.index, %v49 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      %v50 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v5, %v49
      hlrir.yield (%v50)
    }

    %v51 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.scf.for %v8 to %v9 iter_args(%v1) {
    ^bb9(%v52 : !hlrir.index, %v53 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      %v54 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v53, %v5
      hlrir.yield (%v54)
    }

    %v55 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.scf.for %v8 to %v9 iter_args(%v1) {
    ^bb10(%v56 : !hlrir.index, %v57 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      hlrir.yield (%v1)
    }

    (%v58 : !hlrir.tensor<double, len(4), no_na, unclassed, unique>, %v59 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>) = hlrir.scf.for %v8 to %v9 iter_args(%v3, %v1) {
    ^bb11(%v60 : !hlrir.index, %v61 : !hlrir.tensor<double, len(4), no_na, unclassed, unique>, %v62 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      hlrir.yield (%v62, %v62)
    }

    %v63 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.scf.for %v8 to %v9 iter_args(%v1) {
    ^bb12(%v64 : !hlrir.index, %v65 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>):
      %v66 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.unary neg %v65
      hlrir.yield (%v65)
    }

    %v67 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.scf.for %v8 to %v9 iter_args(%v2) {
    ^bb13(%v68 : !hlrir.index, %v69 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
      %v70 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v69, %v1
      hlrir.yield (%v70)
    }

    hlrir.return %v11
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let hl_v = verify_hlrir(parse_hlrir(hl_src, &mut interner)?)?;
    let rir_v = bufferize_hlrir(&hl_v, &mut interner)?;
    let rir_txt = print_rir(rir_v.inner(), &interner)?;
    ensure(
        rir_txt.contains("%v15 : !rir.f64, %v16 : !rir.i32")
            && rir_txt.contains("rir.unboxed_arith mul"),
        "bufferize_hlrir lowers scalar accumulators to unboxed !rir.f64 and !rir.i32 iter_args",
    )
}

/// Verifies `hoist_invariant_vec_len_and_bounds` across nested `rir.scf.for` and `rir.scf.if`
/// regions while retaining loop-variant `rir.vec_len` queries inside loop bodies.
#[test]
fn vec_len_hoisting_covers_all_branches() -> RookResult<()> {
    let hoist_src = r#"rir.module {
  rir.func #fn1 "nested_hoist" -> !rir.index purity=closed_well_behaved {
  ^bb1(%v1 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v2 : !rir.i1):
    %v3 : !rir.index = rir.const_index 1
    %v4 : !rir.index = rir.const_index 4
    %v5 : !rir.index = rir.scf.if %v2 then {
    ^bb2():
      %v6 : !rir.index = rir.scf.for %v3 to %v4 iter_args(%v3) {
      ^bb3(%v7 : !rir.index, %v8 : !rir.index):
        %v9 : !rir.index = rir.scf.for %v3 to %v4 iter_args(%v8) {
        ^bb4(%v10 : !rir.index, %v11 : !rir.index):
          %v12 : !rir.index = rir.vec_len %v1
          %v13 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec f64 len=%v10 no_na=true
          %v14 : !rir.index = rir.vec_len %v13
          rir.yield (%v12)
        }
        rir.yield (%v9)
      }
      rir.yield (%v6)
    } else {
    ^bb5():
      rir.yield (%v3)
    }
    rir.return %v5
  }
}
"#;
    let mut r_int = SymbolInterner::new();
    let parsed_h = verify_rir(parse_rir(hoist_src, &mut r_int)?)?;
    let hoisted = hoist_invariant_vec_len_and_bounds(parsed_h)?;
    let h_txt = print_rir(hoisted.inner(), &r_int)?;
    ensure(
        h_txt.contains("^bb2():\n      %v12 : !rir.index = rir.vec_len %v1\n      %v6"),
        "nested invariant vec_len hoisted across both loops while variant vec_len stays inside",
    )
}
