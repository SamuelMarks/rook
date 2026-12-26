// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain 12 `.hlrir` `FileCheck` lit suites and high-level optimization pass edge-case suites
//! (`rook-hlrir`).

use super::compile_r_to_hlrir;
use rook_core::{SymbolId, Unverified};
use rook_error::{RookError, RookResult, ensure};
use rook_hlrir::{
    HlModule, HlOp, HlType, elide_cow_copies, fold_constants_and_propagate_facts, fuse_elementals,
    inline_and_elide_promises, optimize_hlrir, parse_hlrir, print_hlrir,
    promote_scalar_loop_accumulators, scalarize_small_vectors, verify_hlrir,
};
use rook_lit::{parse_lit_directives, verify_filecheck};
use rook_source::SymbolInterner;
use std::fs;
use std::path::Path;

/// Executes all Domain 12 `.hlrir` `FileCheck` suites under `tests/lit/hlrir/`.
#[test]
fn domain_12_hlrir_lit_suites_pass_filecheck() -> RookResult<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/lit/hlrir");
    let mut files: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| RookError::io_with_path(&dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("hlrir"))
        .collect();
    files.sort();
    ensure(files.len() >= 3, "expected >= 3 Domain 12 .hlrir lit files")?;

    for path in &files {
        let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
        let spec = parse_lit_directives(path, &src)?;
        let mut interner = SymbolInterner::new();
        let unverified = parse_hlrir(&src, &mut interner)?;
        let verified = verify_hlrir(unverified)?;
        let optimized = optimize_hlrir(verified)?;
        let text = print_hlrir(optimized.inner(), &interner)?;
        verify_filecheck(path, &spec.checks, &text)?;
    }
    Ok(())
}

/// Verifies end-to-end R → Sema → HLRIR lowering and 4-pass optimization across R 4.x constructs.
#[test]
fn lowers_and_optimizes_comprehensive_r_constructs() -> RookResult<()> {
    let src = "
        x <- c(1.0, 2.0, 3.0)
        y <- c(4.0, 5.0, 6.0)
        hyp <- sqrt(x * x + y * y)
        s <- sum(hyp, na.rm = TRUE)
        s2 <- sum(hyp)
        rng <- 1L:10L
        acc <- c(0L, 0L, 0L)
        for (i in 1L:3L) {
            acc[i] <- i
        }
        for (el in x) {
            s2 <- s2
        }
        w <- 0L
        while (w < 2L) {
            w <- w + 1L
        }
        repeat {
            break
        }
        cond_fold <- if (1L + 2L == 3L) 10L else 20L
        sc_and <- TRUE && FALSE
        sc_or <- FALSE || TRUE
        helper <- function(a, b = 1L) {
            if (TRUE) a else b
        }
        res_h <- helper(5L + 7L)
        cap_outer <- 99L
        mk_clos <- function(z) z + cap_outer
        print(res_h)
    ";
    let (before, after) = compile_r_to_hlrir(src)?;
    ensure(before.contains("hlrir.elemental"), "emits elemental")?;
    ensure(
        after.contains("in_place=true"),
        "COW elision marks loop subassign in_place=true",
    )?;
    ensure(
        after.contains("len(10), no_na"),
        "compact_seq 1L:10L refines to len(10), no_na",
    )?;
    Ok(())
}

/// Covers remaining lowering and constant/COW/elemental optimization branches across R constructs.
#[test]
fn comprehensive_lowering_and_pass_edge_cases() -> RookResult<()> {
    let (_, empty_opt) = compile_r_to_hlrir("")?;
    ensure(
        empty_opt.contains("hlrir.const_scalar null"),
        "empty module returns null",
    )?;

    let rich_r = "
        10L -> right_var
        nse_both <- function(eag, laz) {
            first <- eag
            eval(laz)
        }
        dots_fn <- function(..., a = 1L) {
            x <- ..1
            list(..., x, a)
        }
        u_vec_plus <- +c(1L, 2L)
        u_vec_neg <- -c(1L, 2L)
        u_vec_not <- !c(TRUE, FALSE)
        u_scal <- c(+1L, +1.5, +TRUE, -1L, -1.5, !TRUE, !1L)
        help_u <- ?topic
        help_b <- a ? b
        fm <- y ~ x
        s3_u <- -fm
        s3_b <- fm + 1L
        idiv_s <- 7L %/% 2L
        mod_s <- 7L %% 2L
        idiv_v <- c(7L, 9L) %/% c(2L, 3L)
        mod_v <- c(7L, 9L) %% c(2L, 3L)
        cmps <- list(1L < 2L, 1L <= 2L, 2L > 1L, 2L >= 1L, 1L != 2L, NA_integer_ == 1L)
        dops <- list(1.5 + 2.5, 3.5 - 1.5, 2.0 * 3.0, 6.0 / 2.0, 4L / 2L, 1L + 2.5, 2.5 + 1L, 2.0 ^ 3.0)
        lops <- list(TRUE & FALSE, FALSE | TRUE)
        mops <- list(sqrt(4.0), abs(-3L), sin(0.0), cos(0.0), exp(0.0), log(1.0), floor(1.5), ceiling(1.5), trunc(1.5), sqrt(NA_real_), sqrt(NaN))
        cf_false <- if (FALSE) 1L else 2L
        mut_if <- 1L
        if (right_var > 0L) {
            mut_if <- 2L
        }
        mut_rep <- 0L
        repeat {
            mut_rep <- 1L
            next
        }
        empty_blk <- {}
        obj_slot <- list(1L)
        obj_slot@s <- 2L
        attr(obj_slot@s, 'k')$m[1L, ] <- 3L
        sub_empty <- u_vec_plus[]
        c_log <- c(TRUE, FALSE)
        c_chr <- c('a', NA_character_)
        c_mix <- c(1L, 2.5)
        c_lab <- c(a = 1L)
        red_f <- sum(u_vec_plus, na.rm = FALSE)
        red_bad <- sum(u_vec_plus, other = TRUE)
        red_zero <- sum()
        def_fn <- function(p = 1L, q = 2L) if (TRUE) p else q
        def_res <- def_fn()
        ind_call <- (def_fn)(1L)
        cow_elem <- c(1.0, 2.0) + c(3.0, 4.0)
    ";
    let (_before, after) = compile_r_to_hlrir(rich_r)?;
    ensure(
        after.contains("in_place=0"),
        "elemental COW marks in_place=0",
    )?;
    Ok(())
}

/// Tests local intraprocedural pure promise inlining and duplicate-BlockId / out-of-region branch rejection.
#[test]
fn local_promise_inlining_and_synthetic_module_errors() -> RookResult<()> {
    let local_prom = r#"hlrir.module {
  hlrir.func #fn1 "local_p" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1():
    %v1 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create {
    ^bb2():
      %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 11L
      hlrir.yield (%v2)
    }
    %v3 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v1
    %v4 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create {
    ^bb3():
      %v5 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 22L
      hlrir.yield (%v5)
    }
    %v6 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.scf.if %v3 then {
    ^bb4():
      %v7 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.scf.if %v3 then {
      ^bb6():
        hlrir.yield (%v3)
      } else {
      ^bb7():
        hlrir.yield (%v3)
      }
      hlrir.yield (%v7)
    } else {
    ^bb5():
      hlrir.yield (%v3)
    }
    hlrir.return %v6
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let v = verify_hlrir(parse_hlrir(local_prom, &mut interner)?)?;
    let opt = inline_and_elide_promises(v)?;
    let txt = print_hlrir(opt.inner(), &interner)?;
    ensure(
        !txt.contains("hlrir.promise.create"),
        "local promises inlined & DCEd",
    )?;

    let mut dup_m = HlModule::new();
    let bb = dup_m.alloc_block(Vec::new());
    let dup_reg = dup_m.alloc_region(vec![bb, bb]);
    let s = interner.intern("dup")?;
    let _ = dup_m.alloc_func(
        s,
        HlType::Index,
        rook_sema::ScopePurity::ClosedWellBehaved,
        dup_reg,
    );
    ensure(
        verify_hlrir(Unverified::new(dup_m)).is_err(),
        "duplicate BlockId in region",
    )?;

    let mut out_br_m = HlModule::new();
    let v_idx = out_br_m.fresh_val();
    let other_bb = out_br_m.alloc_block(Vec::new());
    let br_iid = out_br_m.alloc_inst(
        Vec::new(),
        HlOp::Br {
            target: other_bb,
            args: Vec::new(),
        },
        None,
    );
    let entry_bb = out_br_m.alloc_block(vec![rook_hlrir::HlBlockParam {
        val: v_idx,
        ty: HlType::Index,
    }]);
    out_br_m.push_inst_to_block(entry_bb, br_iid);
    let reg = out_br_m.alloc_region(vec![entry_bb]);
    let _ = out_br_m.alloc_func(
        s,
        HlType::Index,
        rook_sema::ScopePurity::ClosedWellBehaved,
        reg,
    );
    ensure(
        verify_hlrir(Unverified::new(out_br_m)).is_err(),
        "out-of-region Br target rejected",
    )?;
    let _ = SymbolId::MIN;
    Ok(())
}

/// Directly exercises remaining optimization pass edge cases in `passes/` (`fuse_elementals`,
/// `inline_and_elide_promises`, `elide_cow_copies`, and `fold_constants_and_propagate_facts`).
#[test]
fn passes_edge_cases_and_individual_entrypoints() -> RookResult<()> {
    let ir = r#"hlrir.module {
  hlrir.func #fn1 "escaped" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1(%v1 : !hlrir.promise<int, scalar, no_na, unclassed, unique>):
    %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v1
    hlrir.return %v2
  }
  hlrir.func #fn2 "mixed_callee" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb2(%v3 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>, %v4 : !hlrir.promise<int, scalar, no_na, unclassed, unique>, %v5 : !hlrir.promise<int, scalar, no_na, unclassed, unique>):
    %v6 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.scf.if %v3 then {
    ^bb3():
      %v7 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v5
      hlrir.yield (%v7)
    } else {
    ^bb4():
      %v8 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v4
      hlrir.yield (%v8)
    }
    hlrir.return %v6
  }
  hlrir.func #fn3 "unused_fn" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb5(%v9 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>):
    hlrir.return %v9
  }
  hlrir.func #fn4 "driver" -> !hlrir.tensor<double, len(4), may_na, unclassed, unique> purity=closed_well_behaved {
  ^bb6(%v10 : !hlrir.tensor<double, len(4), no_na, unclassed, shared>, %v11 : !hlrir.tensor<double, len(4), may_na, unclassed, unique>):
    %v12 : !hlrir.tensor<closure, scalar, no_na, unclassed, unique> = hlrir.closure.create #fn1 ()
    %v13 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create {
    ^bb7():
      %v14 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 3L
      %v15 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 4L
      %v16 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v14, %v15
      hlrir.yield (%v16)
    }
    %v17 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create {
    ^bb8():
      %v18 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.call builtin("impure") ()
      hlrir.yield (%v18)
    }
    %v19 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create {
    ^bb9():
      hlrir.br ^bb10()
    ^bb10():
      %v20 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 5L
      hlrir.yield (%v20)
    }
    %v21 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    %v22 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.call direct(#fn1) (%v13)
    %v23 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.call direct(#fn2) (%v21, %v17, %v13)
    %v24 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.promise.force %v19
    %v25 : !hlrir.tensor<double, len(4), no_na, unclassed, unique> = hlrir.elemental (%v10) {
    ^bb11(%v26 : !hlrir.index):
      %v27 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v10[%v26]
      %v28 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x4000000000000000)
      %v29 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith mul %v27, %v28
      hlrir.yield (%v29)
    }
    %v30 : !hlrir.tensor<double, len(4), no_na, unclassed, unique> = hlrir.elemental (%v10, %v25) {
    ^bb12(%v31 : !hlrir.index):
      %v32 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v10[%v31]
      %v33 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v25[%v31]
      %v34 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v32, %v33
      hlrir.yield (%v34)
    }
    %v35 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental (%v30, %v11) {
    ^bb13(%v36 : !hlrir.index):
      %v37 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.elem_at %v11[%v36]
      hlrir.yield (%v37)
    }
    hlrir.return %v35
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let v = verify_hlrir(parse_hlrir(ir, &mut interner)?)?;
    let v = fuse_elementals(v)?;
    let v = inline_and_elide_promises(v)?;
    let v = fold_constants_and_propagate_facts(v)?;
    let v = elide_cow_copies(v)?;
    let _ = print_hlrir(v.inner(), &interner)?;

    verify_elemental_and_loop_pass_edges()?;
    verify_fold_and_subst_edges()
}

/// Exercises non-fusable multi-block / impure / zero-input / `in_place` `hlrir.elemental` regions
/// and multi-block `hlrir.scf.for` COW propagation.
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Propagates parser, verifier, or pass errors.
fn verify_elemental_and_loop_pass_edges() -> RookResult<()> {
    let ir = r#"hlrir.module {
  hlrir.func #fn1 "elem_edges" -> !hlrir.tensor<double, len(4), may_na, unclassed, shared> purity=closed_well_behaved {
  ^bb1(%v10 : !hlrir.tensor<double, len(4), no_na, unclassed, shared>, %v35 : !hlrir.tensor<double, len(4), may_na, unclassed, unique>):
    %v21 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    %v60 : !hlrir.promise<int, scalar, no_na, unclassed, unique> = hlrir.promise.create {
    ^bb21():
      %v61 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.call builtin("side_fx") ()
      hlrir.yield (%v61)
    }
    %v62 : !hlrir.tensor<double, len(4), no_na, unclassed, unique> = hlrir.elemental (%v10) {
    ^bb22(%v63 : !hlrir.index):
      %v64 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v10[%v63]
      %v80 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.math abs %v64
      hlrir.yield (%v80)
    }
    %v81 : !hlrir.tensor<double, len(4), no_na, unclassed, unique> = hlrir.elemental (%v62) {
    ^bb26(%v82 : !hlrir.index):
      %v83 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v62[%v82]
      hlrir.yield (%v83)
    }
    %v65 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental (%v62) {
    ^bb23(%v66 : !hlrir.index):
      %v67 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v62[%v21]
      %v68 : !hlrir.tensor<double, scalar, always_na, unclassed, unique> = hlrir.const_scalar double NA_real_
      %v69 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith add %v67, %v68
      hlrir.yield (%v69)
    }
    %v70 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.subassign single %v65[%v21] <- %v21  in_place=false
    %v71 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.call builtin("use") (%v65, %v70)
    (%v72 : !hlrir.tensor<double, len(4), may_na, unclassed, unique>) = hlrir.scf.for %v21 to %v21 iter_args(%v71) {
    ^bb24(%v73 : !hlrir.index, %v74 : !hlrir.tensor<double, len(4), may_na, unclassed, unique>):
      hlrir.yield (%v74)
    }
    %v75 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.call builtin("use2") (%v71, %v72)
    (%v76 : !hlrir.tensor<double, len(4), no_na, unclassed, shared>) = hlrir.scf.for %v21 to %v21 iter_args(%v75) {
    ^bb25(%v77 : !hlrir.index, %v78 : !hlrir.tensor<double, len(4), may_na, unclassed, shared>):
      hlrir.yield (%v10)
    }
    %v38 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental (%v10) {
    ^bb14(%v39 : !hlrir.index):
      hlrir.br ^bb15()
    ^bb15():
      %v40 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.const_scalar double NA_real_
      hlrir.yield (%v40)
    }
    %v41 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental (%v10) {
    ^bb16(%v42 : !hlrir.index):
      %v43 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.call builtin("f") (%v21)
      hlrir.yield (%v43)
    }
    %v44 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental () {
    ^bb17(%v45 : !hlrir.index):
      %v46 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x3ff0000000000000)
      hlrir.yield (%v46)
    }
    %v47 : !hlrir.tensor<double, len(4), may_na, unclassed, unique> = hlrir.elemental (%v10) in_place=0 {
    ^bb18(%v48 : !hlrir.index):
      %v49 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.elem_at %v10[%v48]
      %v50 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith div %v49, %v49
      hlrir.yield (%v50)
    }
    (%v51 : !hlrir.tensor<double, len(4), no_na, unclassed, shared>, %v52 : !hlrir.tensor<double, len(4), may_na, unclassed, shared>) = hlrir.scf.for %v21 to %v21 iter_args(%v10, %v35) {
    ^bb19(%v53 : !hlrir.index, %v54 : !hlrir.tensor<double, len(4), no_na, unclassed, shared>, %v55 : !hlrir.tensor<double, len(4), may_na, unclassed, shared>):
      hlrir.br ^bb20()
    ^bb20():
      hlrir.yield (%v54, %v55)
    }
    hlrir.return %v52
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let v = verify_hlrir(parse_hlrir(ir, &mut interner)?)?;
    let v = fuse_elementals(v)?;
    let v = inline_and_elide_promises(v)?;
    let v = fold_constants_and_propagate_facts(v)?;
    let v = elide_cow_copies(v)?;
    let _ = print_hlrir(v.inner(), &interner)?;
    Ok(())
}

/// Exercises constant-folding edge cases (`CondBr` & `Indirect` operand substitution, multi-block
/// `scf.if`, non-foldable scalar types, incompatible `matmul`/`transpose`/`compact_seq` shapes).
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Propagates parser, verifier, or pass errors.
fn verify_fold_and_subst_edges() -> RookResult<()> {
    let ir = r#"hlrir.module {
  hlrir.func #fn1 "fold_edges" -> !hlrir.tensor<int, scalar, may_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1(%v1 : !hlrir.tensor<double, dims(2x3x4), no_na, unclassed, unique>, %v2 : !hlrir.tensor<double, dims(2x3), no_na, unclassed, unique>, %v3 : !hlrir.tensor<double, dims(5x4), no_na, unclassed, unique>, %v4 : !hlrir.tensor<double, len(2), no_na, unclassed, unique>, %v40 : !hlrir.index):
    %v5 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique> = hlrir.const_scalar logical TRUE
    %v6 : !hlrir.tensor<logical, scalar, always_na, unclassed, unique> = hlrir.const_scalar logical NA
    %v7 : !hlrir.tensor<int, scalar, always_na, unclassed, unique> = hlrir.const_scalar int NA_integer_
    %v8 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 2L
    %v9 : !hlrir.tensor<character, scalar, no_na, unclassed, unique> = hlrir.const_scalar str "x"
    %v10 : !hlrir.tensor<null, scalar, no_na, unclassed, unique> = hlrir.const_scalar null

    %v11 : !hlrir.tensor<character, scalar, may_na, unclassed, unique> = hlrir.unary not %v9
    %v12 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.arith pow %v8, %v8
    %v44 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.arith add %v8, %v11
    %v13 : !hlrir.tensor<logical, scalar, always_na, unclassed, unique> = hlrir.arith eq %v8, %v7
    %v14 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.arith add %v5, %v5
    %v15 : !hlrir.tensor<character, scalar, may_na, unclassed, unique> = hlrir.arith add %v9, %v9
    %v16 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.math sqrt %v10

    %v17 : !hlrir.tensor<int, unknown, may_na, unclassed, unique> = hlrir.compact_seq %v7, %v8
    %v18 : !hlrir.tensor<int, unknown, may_na, unclassed, unique> = hlrir.compact_seq %v11, %v8
    %v19 : !hlrir.tensor<double, dims(2x3x4), no_na, unclassed, unique> = hlrir.transpose %v1
    %v20 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.transpose %v4
    %v41 : !hlrir.tensor<double, unknown, may_na, unclassed, unique> = hlrir.transpose %v40
    %v21 : !hlrir.tensor<double, unknown, may_na, unclassed, unique> = hlrir.matmul %v2, %v3
    %v22 : !hlrir.tensor<double, unknown, may_na, unclassed, unique> = hlrir.matmul %v4, %v2
    %v42 : !hlrir.tensor<double, unknown, may_na, unclassed, unique> = hlrir.matmul %v2, %v1
    %v43 : !hlrir.tensor<double, unknown, may_na, unclassed, unique> = hlrir.matmul %v40, %v40
    %v23 : !hlrir.tensor<double, len(2), may_na, may_obj, unique> = hlrir.elemental (%v4) {
    ^bb2(%v24 : !hlrir.index):
      %v25 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v4[%v24]
      hlrir.yield (%v25)
    }

    %v26 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.scf.if %v5 then {
    ^bb3():
      %v27 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 99L
      hlrir.yield (%v27)
    } else {
    ^bb4():
      hlrir.yield (%v8)
    }
    %v28 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.scf.if %v5 then {
    ^bb5():
      hlrir.br ^bb6()
    ^bb6():
      hlrir.yield (%v26)
    } else {
    ^bb7():
      hlrir.yield (%v8)
    }
    %v29 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.scf.if %v6 then {
    ^bb8():
      hlrir.yield (%v26)
    } else {
    ^bb9():
      hlrir.yield (%v8)
    }
    %v30 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.call indirect(%v26) (%v26)
    hlrir.cond_br %v5, ^bb10(%v30), ^bb10(%v29)
  ^bb10(%v31 : !hlrir.tensor<int, scalar, may_na, unclassed, unique>):
    hlrir.return %v31
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let v = verify_hlrir(parse_hlrir(ir, &mut interner)?)?;
    let opt = optimize_hlrir(v)?;
    let _ = print_hlrir(opt.inner(), &interner)?;
    verify_scalar_loop_accumulator_promotion_edges()
}

/// Exercises every branch of `promote_scalar_loop_accumulators` (Double/Int promotion, rollback when
/// loop body yields `NA_real_`, `Inf` constant rejection, non-promotable `iter_args`, and multi-block `ScfFor`).
///
/// # Returns
/// `RookResult<()>`.
///
/// # Errors
/// Propagates parser, verifier, or pass errors.
fn verify_scalar_loop_accumulator_promotion_edges() -> RookResult<()> {
    let ir = r#"hlrir.module {
  hlrir.func #fn1 "accum_edges" -> !hlrir.tensor<double, scalar, may_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1(%v1 : !hlrir.tensor<double, scalar, no_na, unclassed, unique>, %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique>, %v3 : !hlrir.tensor<double, len(2), no_na, unclassed, unique>, %v4 : !hlrir.tensor<double, scalar, no_na, class("k"), unique>, %v5 : !hlrir.index):
    %v6 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    %v7 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 4L
    %v8 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double Inf
    %v9 : !hlrir.tensor<double, scalar, always_na, unclassed, unique> = hlrir.const_scalar double NA_real_
    %v10 : !hlrir.tensor<logical, scalar, no_na, unclassed, unique> = hlrir.const_scalar logical TRUE
    %v35 : !hlrir.tensor<int, scalar, always_na, unclassed, unique> = hlrir.const_scalar int NA_integer_

    %v11 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith add %v1, %v8
    %v36 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith add %v1, %v35
    %v12 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.arith add %v6, %v7
    %v13 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith div %v1, %v1
    %v14 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith sub %v6, %v1
    %v15 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith add %v1, %v4
    %v16 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith add %v3, %v1
    %v17 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith add %v5, %v1
    %v18 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.arith add %v10, %v1
    %v19 : !hlrir.tensor<int, scalar, may_na, unclassed, unique> = hlrir.arith add %v2, %v6

    (%v20 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>, %v21 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>, %v22 : !hlrir.tensor<int, scalar, may_na, unclassed, shared>) = hlrir.scf.for %v6 to %v7 iter_args(%v1, %v1, %v2) {
    ^bb2(%v23 : !hlrir.index, %v24 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>, %v25 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>, %v26 : !hlrir.tensor<int, scalar, may_na, unclassed, shared>):
      %v27 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith add %v24, %v6
      hlrir.yield (%v27, %v9, %v26)
    }

    (%v28 : !hlrir.tensor<double, len(2), no_na, unclassed, shared>, %v37 : !hlrir.tensor<double, scalar, no_na, class("k"), shared>) = hlrir.scf.for %v6 to %v7 iter_args(%v3, %v4) {
    ^bb3(%v29 : !hlrir.index, %v30 : !hlrir.tensor<double, len(2), no_na, unclassed, shared>, %v38 : !hlrir.tensor<double, scalar, no_na, class("k"), shared>):
      hlrir.yield (%v30, %v38)
    }

    %v31 : !hlrir.tensor<double, scalar, may_na, unclassed, shared> = hlrir.scf.for %v6 to %v7 iter_args(%v1) {
    ^bb4(%v32 : !hlrir.index, %v33 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>):
      hlrir.br ^bb5()
    ^bb5():
      hlrir.yield (%v33)
    }

    %v34 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.scf.if %v10 then {
    ^bb6():
      hlrir.yield (%v20)
    } else {
    ^bb7():
      hlrir.yield (%v21)
    }
    hlrir.return %v34
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let v = verify_hlrir(parse_hlrir(ir, &mut interner)?)?;
    let prom = promote_scalar_loop_accumulators(v)?;
    let txt = print_hlrir(prom.inner(), &interner)?;
    ensure(
        txt.contains("%v24 : !hlrir.tensor<double, scalar, no_na, unclassed, borrowed>")
            && txt.contains("%v25 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>")
            && txt.contains("%v26 : !hlrir.tensor<int, scalar, no_na, unclassed, borrowed>"),
        "promotes preserved scalar accumulators and rolls back NA-contaminated ones",
    )
}

/// Verifies `scalarize_small_vectors` unrolling of nested constant `hlrir.scf.for` loops (`<= 4` trips)
/// and non-escaping small-vector `SROA` (`ConstVec` + `Subassign` + `Subset` + `ElemAt`).
#[test]
fn scalarize_small_vectors_unrolls_nested_for_and_replaces_small_vecs() -> RookResult<()> {
    let nbody_ir = r#"hlrir.module {
  hlrir.func #fn1 "nbody_step" -> !hlrir.tensor<double, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1():
    %v1 : !hlrir.tensor<double, len(3), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x0000000000000000), double bits(0x3ff0000000000000), double bits(0x4008000000000000)]
    %v2 : !hlrir.tensor<double, len(3), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x0000000000000000), double bits(0x0000000000000000), double bits(0x0000000000000000)]
    %v3 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 0L
    %v4 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    %v5 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 2L
    %v6 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 3L

    %v25 : !hlrir.tensor<double, len(3), no_na, unclassed, unique> = hlrir.scf.for %v4 to %v5 iter_args(%v2) {
    ^bb2(%v7 : !hlrir.index, %v8 : !hlrir.tensor<double, len(3), no_na, unclassed, unique>):
      %v9 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v7, %v3
      %v10 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v9, %v4
      %v24 : !hlrir.tensor<double, len(3), no_na, unclassed, unique> = hlrir.scf.for %v10 to %v6 iter_args(%v8) {
      ^bb3(%v11 : !hlrir.index, %v12 : !hlrir.tensor<double, len(3), no_na, unclassed, unique>):
        %v13 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.arith add %v11, %v3
        %v14 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.subset single %v1[%v13]
        %v15 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.subset single %v1[%v9]
        %v16 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith sub %v14, %v15
        %v17 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.subset single %v12[%v9]
        %v18 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v17, %v16
        %v19 : !hlrir.tensor<double, len(3), no_na, unclassed, unique> = hlrir.subassign single %v12[%v9] <- %v18 in_place=false
        %v20 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.subset single %v19[%v13]
        %v21 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith sub %v20, %v16
        %v22 : !hlrir.tensor<double, len(3), no_na, unclassed, unique> = hlrir.subassign single %v19[%v13] <- %v21 in_place=false
        hlrir.yield (%v22)
      }
      hlrir.yield (%v24)
    }

    %v26 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.subset single %v25[%v4]
    %v27 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.subset single %v25[%v5]
    %v28 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v25[%v6]
    %v29 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v26, %v27
    %v30 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.arith add %v29, %v28
    hlrir.return %v30
  }
}
"#;
    let mut interner = SymbolInterner::new();
    let v_nb = verify_hlrir(parse_hlrir(nbody_ir, &mut interner)?)?;
    let sroa = scalarize_small_vectors(v_nb)?;
    let txt = print_hlrir(sroa.inner(), &interner)?;
    ensure(
        !txt.contains("hlrir.scf.for")
            && !txt.contains("hlrir.const_vec")
            && !txt.contains("hlrir.subassign")
            && !txt.contains("hlrir.subset")
            && !txt.contains("hlrir.elem_at"),
        &format!("non-escaping 3-element vectors scalarized, got:\n{txt}"),
    )
}

/// Verifies `scalarize_small_vectors` preserves escaping vectors and non-unrollable `hlrir.scf.for` loops.
#[test]
fn scalarize_small_vectors_preserves_escaping_vectors_and_ineligible_loops() -> RookResult<()> {
    let edge_ir = r#"hlrir.module {
  hlrir.func #fn1 "sroa_edges" -> !hlrir.tensor<double, scalar, may_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1(%v50 : !hlrir.tensor<double, unknown, may_na, unclassed, unique>):
    %v1 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    %v2 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 2L
    %v3 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 5L
    %v4 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 0L
    %v5 : !hlrir.tensor<int, scalar, always_na, unclassed, unique> = hlrir.const_scalar int NA_integer_
    %v6 : !hlrir.tensor<logical, scalar, may_na, unclassed, unique> = hlrir.const_scalar logical NA
    %v7 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.const_scalar double bits(0x4024000000000000)

    %v51 : !hlrir.tensor<double, unknown, may_na, unclassed, unique> = hlrir.subassign single %v50[%v1, %v2] <- %v7 in_place=false
    %v52 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x3ff0000000000000), double bits(0x4000000000000000)]
    %v53 : !hlrir.tensor<double, len(2), may_na, unclassed, unique> = hlrir.subassign single %v52[%v1, %v2] <- %v7 in_place=false
    %v8 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x3ff0000000000000), double bits(0x4000000000000000)]
    %v9 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.subassign single %v8[%v1] <- %v7 in_place=false
    %v10 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.elem_at %v9[%v1]
    %v11 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.scf.if %v6 then {
    ^bb2():
      %v12 : !hlrir.tensor<double, scalar, no_na, unclassed, unique> = hlrir.subset single %v9[%v2]
      hlrir.yield (%v12)
    } else {
    ^bb3():
      hlrir.yield (%v10)
    }

    %v13 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x3ff0000000000000), double bits(0x4000000000000000)]
    %v14 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.elem_at %v13[%v4]
    %v15 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x3ff0000000000000), double bits(0x4000000000000000)]
    %v16 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.elem_at %v15[%v3]
    %v17 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x3ff0000000000000), double bits(0x4000000000000000)]
    %v18 : !hlrir.tensor<double, unknown, may_na, unclassed, unique> = hlrir.subset single %v17[%v1, %v2]
    %v19 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x3ff0000000000000), double bits(0x4000000000000000)]
    %v20 : !hlrir.tensor<double, len(2), may_na, unclassed, unique> = hlrir.subassign single %v19[%v3] <- %v7 in_place=false
    %v21 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.reduce sum %v20 na_rm=false
    %v22 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x3ff0000000000000), double bits(0x4000000000000000)]
    %v23 : !hlrir.tensor<double, len(2), no_na, unclassed, unique> = hlrir.subassign single %v22[%v1] <- %v7 in_place=false
    %v24 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.reduce sum %v23 na_rm=false
    %v25 : !hlrir.tensor<double, len(0), no_na, unclassed, unique> = hlrir.const_vec double []
    %v26 : !hlrir.tensor<double, len(9), no_na, unclassed, unique> = hlrir.const_vec double [double bits(0x0000000000000000), double bits(0x0000000000000000), double bits(0x0000000000000000), double bits(0x0000000000000000), double bits(0x0000000000000000), double bits(0x0000000000000000), double bits(0x0000000000000000), double bits(0x0000000000000000), double bits(0x0000000000000000)]

    %v27 : !hlrir.tensor<double, scalar, may_na, unclassed, shared> = hlrir.scf.for %v1 to %v3 iter_args(%v7) {
    ^bb4(%v28 : !hlrir.index, %v29 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>):
      hlrir.yield (%v29)
    }
    %v30 : !hlrir.tensor<double, scalar, may_na, unclassed, shared> = hlrir.scf.for %v2 to %v1 iter_args(%v7) {
    ^bb5(%v31 : !hlrir.index, %v32 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>):
      hlrir.yield (%v32)
    }
    %v33 : !hlrir.tensor<double, scalar, may_na, unclassed, shared> = hlrir.scf.for %v1 to %v2 iter_args(%v7) {
    ^bb6(%v34 : !hlrir.index, %v35 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>):
      hlrir.br ^bb7()
    ^bb7():
      hlrir.yield (%v35)
    }
    %v36 : !hlrir.tensor<double, scalar, may_na, unclassed, shared> = hlrir.scf.for %v1 to %v2 iter_args(%v7) {
    ^bb8(%v37 : !hlrir.index, %v38 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>):
      %v39 : !hlrir.tensor<double, scalar, may_na, unclassed, shared> = hlrir.scf.for %v1 to %v2 iter_args(%v38) {
      ^bb9(%v40 : !hlrir.index, %v41 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>):
        %v42 : !hlrir.tensor<any, unknown, may_na, may_obj, shared> = hlrir.call builtin("abs") (%v41)
        hlrir.yield (%v42)
      }
      hlrir.yield (%v39)
    }
    %v43 : !hlrir.tensor<double, scalar, may_na, unclassed, shared> = hlrir.scf.for %v5 to %v2 iter_args(%v7) {
    ^bb10(%v44 : !hlrir.index, %v45 : !hlrir.tensor<double, scalar, may_na, unclassed, shared>):
      hlrir.yield (%v45)
    }

    %v46 : !hlrir.tensor<double, scalar, may_na, unclassed, unique> = hlrir.arith add %v11, %v24
    hlrir.return %v46
  }
  hlrir.func #fn2 "empty_sroa" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb11():
    %v47 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 7L
    hlrir.return %v47
  }
}
"#;
    let mut edge_int = SymbolInterner::new();
    let v_edge = verify_hlrir(parse_hlrir(edge_ir, &mut edge_int)?)?;
    let out_edge = scalarize_small_vectors(v_edge)?;
    let edge_txt = print_hlrir(out_edge.inner(), &edge_int)?;
    ensure(
        edge_txt.contains("hlrir.scf.for") && edge_txt.contains("hlrir.const_vec"),
        "escaping vectors and ineligible loops remain valid and un-scalarized",
    )
}

/// Verifies direct self-recursive lambda lowering (`HlCallee::Direct`), arity-mismatch fallback,
/// shadowed self-parameter exclusion, and top-level unbound call lowering.
#[test]
fn direct_self_recursive_lambdas_lower_to_direct_calls() -> RookResult<()> {
    let (raw_ir, opt_ir) = compile_r_to_hlrir(
        r"
        fib <- function(n) {
            if (n <= 1L) n else fib(n - 1L) + fib(n - 2L)
        }
        bad_arity <- function(n) {
            if (n <= 1L) n else bad_arity(n - 1L, 2L)
        }
        shadow_self <- function(shadow_self) {
            shadow_self(1L)
        }
        unbound_top_fn(10L)
        fib(6L)
    ",
    )?;
    ensure(
        raw_ir.contains("hlrir.call direct(#fn") && opt_ir.contains("hlrir.call direct(#fn"),
        "self-recursive fib lowers to direct #fn call",
    )?;
    ensure(
        raw_ir.contains("hlrir.call indirect("),
        "arity-mismatched and shadowed self calls fall back to indirect call",
    )
}

/// Verifies HLRIR lowering of R 4.3-4.6 pipe extractions, `%|%` (`is.null` + `hlrir.scf.if`),
/// `declare(...)`, and `Tailcall(...)` (`HlCallee::Direct` resolution and fallbacks).
#[test]
fn r46_pipe_null_coalesce_declare_and_tailcall_lower_cleanly() -> RookResult<()> {
    let (raw_ir, opt_ir) = compile_r_to_hlrir(
        r"
        p_val <- list(a = 1L) |> _$a
        nc1 <- NULL %|% 10L
        nc1_double <- NULL %||% 10L
        nc2 <- p_val %|% 20L
        nc2_double <- p_val %||% 20L
        shadow_nc <- function() {
            `%|%` <- function(a, b) b
            `%||%` <- function(a, b) b
            (1L %|% 2L) + (1L %||% 2L)
        }
        helper <- function(v) v + 1L
        tc_self <- function(n, acc) {
            declare(type(n = integer(1L), acc = integer(1L)), no_na(n, acc))
            if (n <= 0L) Tailcall(helper, acc) else Tailcall(tc_self, n - 1L, acc + n)
        }
        tc_bad <- function(f_dyn, x) {
            a <- Tailcall()
            a2 <- Tailcall(, x)
            b <- Tailcall(tc_self, x)
            c <- Tailcall(f_dyn, x)
            d <- Tailcall(unbound_other_tc, x)
            Tailcall(1L, x)
        }
        tc_skip <- function(x) {
            helper <- 42L
            Tailcall(helper, x)
        }
        tc_self(5L, 0L)
    ",
    )?;
    ensure(
        raw_ir.contains("builtin(\"is.null\")") && raw_ir.contains("hlrir.scf.if"),
        "%|% lowers to is.null + hlrir.scf.if",
    )?;
    ensure(
        raw_ir.contains("hlrir.call direct(#fn") && opt_ir.contains("hlrir.call direct(#fn"),
        "Tailcall to static/self closure lowers to HlCallee::Direct",
    )
}
