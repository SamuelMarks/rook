// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 1-based `LineCorrelationMap` tracking and pure-Rust `x86_64` / `AArch64` assembly preview tests.

use rook_codegen::{
    CodegenContext, ElementalKernelOp, LineCorrelationMap, MlirBlock, MlirElemTy, MlirFunc,
    MlirInst, MlirModule, MlirOp, MlirSourceLoc, MlirType, MlirVal, NativeAsmArch, OptLevel,
    OutputLineRange, TargetConfig, emit_aarch64_asm_preview, emit_native_asm_preview,
    emit_x86_64_asm_preview, last_written_line_1based, lower_mlir_to_wasm,
    lower_rir_to_mlir_with_sources, next_output_line_1based, print_mlir_correlated,
    print_wat_module_correlated, record_line_correlation, run_mlir_passes, shift_line_correlations,
    translate_mlir_to_llvm_ir_correlated,
};
use rook_core::{BytePos, ColumnNumber, FileId, LineNumber, Span, Unresolved};
use rook_error::{RookResult, ensure};
use rook_hlrir::{lower_sema_module, optimize_hlrir};
use rook_parser::parse_source;
use rook_rir::{bufferize_hlrir, optimize_rir};
use rook_sema::analyze_module;
use rook_source::{SourceMap, SymbolInterner};

/// Creates a synthetic [`MlirSourceLoc`] at 1-based `line` in `"synth.R"` (`None` when `line == 0`).
///
/// # Arguments
/// * `line` - 1-based line number (`0` yields `None`).
///
/// # Returns
/// `Some(MlirSourceLoc)` when `line >= 1`, else `None`.
fn mk_synth_loc(line: u32) -> Option<MlirSourceLoc> {
    LineNumber::from_raw(line).map(|ln| MlirSourceLoc::new("synth.R", ln, ColumnNumber::MIN))
}

/// Verifies `MlirSourceLoc`, `OutputLineRange`, `LineCorrelationMap` coalescing, and end-to-end
/// correlated MLIR, LLVM IR, WAT, `x86_64`, and `AArch64` pipelines.
///
/// # Returns
/// `Ok(())` when all correlation helpers and correlated backend outputs validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase2_line_corr_map_and_end_to_end_correlated_backends_validate() -> RookResult<()> {
    let mut smap = SourceMap::new();
    let r_src = "a <- c(1.0, 2.0, 3.0, 4.0)\nb <- c(2.0, 3.0, 4.0, 5.0)\nc <- a * b + a\n";
    let fid = smap.add_virtual_file("dir\\\"bad\n\rname.R", r_src)?;
    let unknown_fid = FileId::from_raw(99).unwrap_or(FileId::MIN);
    ensure(
        MlirSourceLoc::from_span(None, &smap).is_none()
            && MlirSourceLoc::from_span(Some(Span::point(unknown_fid, BytePos::ZERO)), &smap)
                .is_none(),
        "from_span None and unknown FileId return None",
    )?;
    let loc_esc = MlirSourceLoc::from_span(Some(Span::point(fid, BytePos::ZERO)), &smap)
        .ok_or_else(|| rook_error::RookError::Codegen {
            message: "resolved loc".to_owned(),
        })?;
    ensure(
        loc_esc
            .format_mlir_suffix()
            .contains(r#"loc("dir\\\"bad__name.R":1:1)"#)
            && loc_esc.format_llvm_dbg_suffix().contains("; !dbg")
            && loc_esc.format_asm_loc_suffix("#").contains("# loc")
            && loc_esc.to_string().ends_with(":1:1"),
        "MlirSourceLoc escaping and formatting",
    )?;

    ensure(
        OutputLineRange::new(0, 0)
            == OutputLineRange {
                start_line: 1,
                end_line: 1,
            }
            && OutputLineRange::new(5, 2)
                == OutputLineRange {
                    start_line: 5,
                    end_line: 5,
                }
            && OutputLineRange::new(2, 6)
                == OutputLineRange {
                    start_line: 2,
                    end_line: 6,
                }
            && next_output_line_1based("a\nb\n") == 3
            && last_written_line_1based("a\nb\n", 1) == 2,
        "OutputLineRange clamping and line helpers",
    )?;

    let mut cmap = LineCorrelationMap::new();
    record_line_correlation(&mut cmap, 0, 1, 2);
    ensure(cmap.is_empty(), "source_line 0 ignored")?;
    for (start_l, end_l) in [(10, 12), (13, 15), (11, 14), (8, 9), (2, 4), (20, 22)] {
        record_line_correlation(&mut cmap, 3, start_l, end_l);
    }
    let shifted = shift_line_correlations(&cmap, 5);
    ensure(
        shifted
            .get(&3)
            .is_some_and(|v| v.len() == 3 && v.first().is_some_and(|r| r.start_line == 13)),
        "record_line_correlation coalescing and shift_line_correlations",
    )?;

    verify_end_to_end_correlated_outputs(fid, r_src, &smap)
}

/// Runs R source `fid` through MLIR, LLVM IR, WAT, `x86_64`, and `AArch64` correlated emitters.
///
/// # Arguments
/// * `fid` - Registered [`FileId`].
/// * `r_src` - R source text.
/// * `smap` - Populated [`SourceMap`].
///
/// # Returns
/// `Ok(())` when all 5 backends emit non-empty correlated line maps.
///
/// # Errors
/// Propagates frontend or codegen errors.
fn verify_end_to_end_correlated_outputs(
    fid: FileId,
    r_src: &str,
    smap: &SourceMap,
) -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(fid, r_src, &mut interner)?;
    let sema = analyze_module(Unresolved::new(ast), &mut interner)?;
    let hl = optimize_hlrir(lower_sema_module(&sema, &mut interner)?)?;
    let rir = optimize_rir(bufferize_hlrir(&hl, &mut interner)?)?;
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let raw_mlir = lower_rir_to_mlir_with_sources(&ctx, &rir, &interner, smap)?;
    let opt_mlir = run_mlir_passes(&ctx, &raw_mlir)?;

    let (mlir_txt, mlir_corr) = print_mlir_correlated(&opt_mlir);
    let (llvm_txt, llvm_corr) = translate_mlir_to_llvm_ir_correlated(&ctx, &opt_mlir)?;
    let wasm_ctx =
        CodegenContext::from_validated_target(TargetConfig::wasm32_unknown_unknown(), OptLevel::O3);
    let wasm_mod = lower_mlir_to_wasm(&wasm_ctx, &opt_mlir)?;
    let (wat_primary, wat_corr) = wasm_mod.print_wat_correlated();
    let (wat_direct, _) = print_wat_module_correlated(wasm_mod.module());
    let (x64_txt, x64_corr) = emit_x86_64_asm_preview(&opt_mlir)?;
    let (arm_txt, arm_corr) = emit_aarch64_asm_preview(&opt_mlir)?;
    ensure(
        mlir_txt.contains("loc(\"")
            && !mlir_corr.is_empty()
            && llvm_txt.contains("; !dbg")
            && !llvm_corr.is_empty()
            && wat_primary == wat_direct
            && wat_primary.contains(";; @line")
            && !wat_corr.is_empty()
            && x64_txt.contains("rook_fn_")
            && !x64_corr.is_empty()
            && arm_txt.contains("_rook_fn_")
            && !arm_corr.is_empty(),
        "end-to-end correlated MLIR, LLVM IR, WAT, x86_64, and AArch64 outputs",
    )
}

/// Verifies `NativeAsmArch` display/error paths and tail-call (`musttail` / `return_call`) correlations.
///
/// # Returns
/// `Ok(())` when tail-call spans and empty-module errors validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase2_tail_call_correlations_and_native_asm_arch_errors_validate() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let empty_mlir = MlirModule {
        target_triple: "x86_64-unknown-linux-gnu".to_owned(),
        funcs: Vec::new(),
    };
    ensure(
        NativeAsmArch::X86_64.to_string() == "x86_64"
            && NativeAsmArch::Aarch64.to_string() == "aarch64"
            && emit_native_asm_preview(&empty_mlir, NativeAsmArch::X86_64).is_err()
            && translate_mlir_to_llvm_ir_correlated(&ctx, &empty_mlir).is_err(),
        "NativeAsmArch Display and empty module errors",
    )?;

    let mut tail_target = TargetConfig::wasm32_unknown_unknown();
    tail_target.features = "+simd128,+relaxed-simd,+tail-call".to_owned();
    let tail_ctx = CodegenContext::from_validated_target(tail_target, OptLevel::O3);
    let tail_mod = MlirModule {
        target_triple: "wasm32-unknown-unknown".to_owned(),
        funcs: vec![
            MlirFunc {
                sym_name: "tc".to_owned(),
                params: vec![(MlirVal(1), MlirType::I64)],
                ret_ty: MlirType::I64,
                body: MlirBlock {
                    insts: vec![
                        MlirInst {
                            result: Some((MlirVal(2), MlirType::I64)),
                            op: MlirOp::RuntimeCall {
                                callee: "rook_fn_tc".to_owned(),
                                args: vec![MlirVal(1)],
                            },
                            loc: mk_synth_loc(7),
                        },
                        MlirInst {
                            result: None,
                            op: MlirOp::FuncReturn { value: MlirVal(2) },
                            loc: mk_synth_loc(7),
                        },
                    ],
                },
                next_val: 3,
            },
            MlirFunc {
                sym_name: "tc_ext".to_owned(),
                params: vec![(MlirVal(1), MlirType::I64)],
                ret_ty: MlirType::I64,
                body: MlirBlock {
                    insts: vec![
                        MlirInst {
                            result: Some((MlirVal(2), MlirType::I64)),
                            op: MlirOp::RuntimeCall {
                                callee: "rook_rt_ext_tail".to_owned(),
                                args: vec![MlirVal(1)],
                            },
                            loc: mk_synth_loc(8),
                        },
                        MlirInst {
                            result: None,
                            op: MlirOp::FuncReturn { value: MlirVal(2) },
                            loc: mk_synth_loc(8),
                        },
                    ],
                },
                next_val: 3,
            },
        ],
    };
    let (_, tc_ll_corr) = translate_mlir_to_llvm_ir_correlated(&tail_ctx, &tail_mod)?;
    let tc_wasm = lower_mlir_to_wasm(&tail_ctx, &tail_mod)?;
    let (_, tc_wat_corr) = tc_wasm.print_wat_correlated();
    ensure(
        tc_ll_corr.contains_key(&7) && tc_wat_corr.contains_key(&7),
        "tail-call correlated spans in LLVM IR and WAT",
    )
}

/// Builds the constant, `MemRefAlloc`, `LinalgFill`, `LinalgGeneric1D`, and `SimdElementalLoop` instructions
/// for exhaustive `native_asm_preview` coverage.
///
/// # Returns
/// Prefix vector of [`MlirInst`].
fn build_native_asm_simd_and_alloc_insts() -> Vec<MlirInst> {
    let mut insts = Vec::new();
    for (idx, lit) in [
        "true",
        "false",
        "0x123456789abcdef0",
        "0X0000000000000010",
        "-42",
        "3.5",
        "invalid_lit",
    ]
    .into_iter()
    .enumerate()
    {
        let vid = u32::try_from(idx.saturating_add(20)).unwrap_or(20);
        insts.push(MlirInst {
            result: Some((MlirVal(vid), MlirType::I64)),
            op: MlirOp::ArithConstant {
                literal: lit.to_owned(),
            },
            loc: mk_synth_loc(u32::from(idx % 2 == 0)),
        });
    }
    for (idx, (elem, no_na)) in [
        (MlirElemTy::I1, true),
        (MlirElemTy::I8, false),
        (MlirElemTy::I32, true),
        (MlirElemTy::I64, false),
        (MlirElemTy::F64, true),
    ]
    .into_iter()
    .enumerate()
    {
        let vid = u32::try_from(idx.saturating_add(30)).unwrap_or(30);
        insts.push(MlirInst {
            result: Some((MlirVal(vid), MlirType::MemRef1D(elem))),
            op: MlirOp::MemRefAlloc {
                len: MlirVal(20),
                elem,
                no_na,
            },
            loc: mk_synth_loc(2),
        });
    }
    insts.extend([
        MlirInst {
            result: None,
            op: MlirOp::LinalgFill {
                value: MlirVal(25),
                dst: MlirVal(34),
            },
            loc: mk_synth_loc(3),
        },
        MlirInst {
            result: Some((MlirVal(40), MlirType::MemRef1D(MlirElemTy::F64))),
            op: MlirOp::LinalgGeneric1D {
                kernel: ElementalKernelOp::Add,
                elem: MlirElemTy::F64,
                inputs: vec![MlirVal(34), MlirVal(34)],
                output: MlirVal(34),
                tile_size: Some(64),
            },
            loc: mk_synth_loc(4),
        },
        MlirInst {
            result: None,
            op: MlirOp::LinalgGeneric1D {
                kernel: ElementalKernelOp::Add,
                elem: MlirElemTy::I32,
                inputs: vec![MlirVal(32), MlirVal(32)],
                output: MlirVal(32),
                tile_size: None,
            },
            loc: None,
        },
    ]);
    append_native_asm_simd_loop_insts(&mut insts);
    insts
}

/// Appends `f64` and `i32` `SimdElementalLoop` kernel instructions onto `insts`.
///
/// # Arguments
/// * `insts` - Mutable instruction list.
fn append_native_asm_simd_loop_insts(insts: &mut Vec<MlirInst>) {
    let f64_vty = MlirType::Vector {
        lanes: 4,
        elem: MlirElemTy::F64,
    };
    let i32_vty = MlirType::Vector {
        lanes: 8,
        elem: MlirElemTy::I32,
    };
    for (k, arity) in [
        (ElementalKernelOp::Add, 2_usize),
        (ElementalKernelOp::Sub, 2),
        (ElementalKernelOp::Mul, 2),
        (ElementalKernelOp::Div, 2),
        (ElementalKernelOp::Fma, 3),
        (ElementalKernelOp::Fms, 3),
        (ElementalKernelOp::SubAdd, 3),
        (ElementalKernelOp::ScaledMulAdd, 4),
        (ElementalKernelOp::SumSq2, 2),
        (ElementalKernelOp::Sqrt, 1),
    ] {
        insts.push(MlirInst {
            result: None,
            op: MlirOp::SimdElementalLoop {
                kernel: k,
                vec_ty: f64_vty,
                inputs: vec![MlirVal(34); arity],
                output: MlirVal(34),
                tile_size: None,
            },
            loc: mk_synth_loc(5),
        });
    }
    for k_i32 in [
        ElementalKernelOp::Add,
        ElementalKernelOp::Sub,
        ElementalKernelOp::Mul,
    ] {
        insts.push(MlirInst {
            result: None,
            op: MlirOp::SimdElementalLoop {
                kernel: k_i32,
                vec_ty: i32_vty,
                inputs: vec![MlirVal(32), MlirVal(32)],
                output: MlirVal(32),
                tile_size: None,
            },
            loc: None,
        });
    }
}

/// Appends memory, refcount, 7-arg `RuntimeCall`, arithmetic, unary, and structured `scf` instructions
/// to `insts` for exhaustive `native_asm_preview` coverage.
///
/// # Arguments
/// * `insts` - Mutable instruction list.
fn append_native_asm_mem_arith_and_scf_insts(insts: &mut Vec<MlirInst>) {
    insts.extend([
        MlirInst {
            result: Some((MlirVal(41), MlirType::MemRef2D(MlirElemTy::F64))),
            op: MlirOp::LinalgMatmul {
                lhs: MlirVal(34),
                rhs: MlirVal(34),
            },
            loc: mk_synth_loc(6),
        },
        MlirInst {
            result: Some((MlirVal(42), MlirType::Index)),
            op: MlirOp::MemRefDim {
                buffer: MlirVal(34),
            },
            loc: mk_synth_loc(6),
        },
        MlirInst {
            result: Some((MlirVal(43), MlirType::F64)),
            op: MlirOp::MemRefLoad {
                buffer: MlirVal(34),
                index: MlirVal(20),
            },
            loc: mk_synth_loc(6),
        },
        MlirInst {
            result: None,
            op: MlirOp::MemRefStore {
                value: MlirVal(43),
                buffer: MlirVal(34),
                index: MlirVal(20),
            },
            loc: mk_synth_loc(6),
        },
        MlirInst {
            result: None,
            op: MlirOp::Retain { value: MlirVal(34) },
            loc: mk_synth_loc(7),
        },
        MlirInst {
            result: None,
            op: MlirOp::Release { value: MlirVal(34) },
            loc: mk_synth_loc(7),
        },
        MlirInst {
            result: Some((MlirVal(44), MlirType::MemRef1D(MlirElemTy::F64))),
            op: MlirOp::EnsureUnique { input: MlirVal(34) },
            loc: mk_synth_loc(7),
        },
        MlirInst {
            result: Some((MlirVal(45), MlirType::I64)),
            op: MlirOp::RuntimeCall {
                callee: "rook_rt_many_args".to_owned(),
                args: (1..=7).map(MlirVal).collect(),
            },
            loc: mk_synth_loc(8),
        },
    ]);
    append_native_asm_arith_unary_insts(insts);
    append_native_asm_scf_and_return_insts(insts);
}

/// Appends `ArithBinary` and `UnaryIntrinsic` instructions to `insts`.
///
/// # Arguments
/// * `insts` - Mutable instruction list.
fn append_native_asm_arith_unary_insts(insts: &mut Vec<MlirInst>) {
    for (idx, (mnem, rty, has_res)) in [
        ("arith.addf", MlirType::F64, true),
        ("arith.subf", MlirType::F64, true),
        ("arith.mulf", MlirType::F64, true),
        ("arith.divf", MlirType::F64, false),
        ("arith.cmpf", MlirType::I1, true),
        ("arith.addi", MlirType::I64, true),
        ("arith.subi", MlirType::I64, true),
        ("arith.muli", MlirType::I64, true),
        ("arith.andi", MlirType::I64, true),
        ("arith.ori", MlirType::I64, false),
    ]
    .into_iter()
    .enumerate()
    {
        let vid = u32::try_from(idx.saturating_add(50)).unwrap_or(50);
        insts.push(MlirInst {
            result: has_res.then_some((MlirVal(vid), rty)),
            op: MlirOp::ArithBinary {
                mnemonic: mnem,
                lhs: MlirVal(1),
                rhs: MlirVal(2),
            },
            loc: mk_synth_loc(9),
        });
    }
    for (idx, (umnem, has_res)) in [
        ("math.sqrt", true),
        ("arith.negf", true),
        ("rook.pos", false),
    ]
    .into_iter()
    .enumerate()
    {
        let vid = u32::try_from(idx.saturating_add(65)).unwrap_or(65);
        insts.push(MlirInst {
            result: has_res.then_some((MlirVal(vid), MlirType::F64)),
            op: MlirOp::UnaryIntrinsic {
                mnemonic: umnem,
                input: MlirVal(8),
            },
            loc: mk_synth_loc(10),
        });
    }
    append_native_asm_scf_and_return_insts(insts);
}

/// Appends structured `ScfIf`, `ScfFor`, `ScfWhile`, and `FuncReturn` instructions to `insts`.
///
/// # Arguments
/// * `insts` - Mutable instruction list.
fn append_native_asm_scf_and_return_insts(insts: &mut Vec<MlirInst>) {
    insts.extend([
        MlirInst {
            result: Some((MlirVal(70), MlirType::I64)),
            op: MlirOp::ScfIf {
                cond: MlirVal(20),
                then_body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(1)],
                        },
                        loc: mk_synth_loc(11),
                    }],
                },
                else_body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(2)],
                        },
                        loc: mk_synth_loc(12),
                    }],
                },
            },
            loc: mk_synth_loc(11),
        },
        MlirInst {
            result: Some((MlirVal(71), MlirType::I64)),
            op: MlirOp::ScfFor {
                iv: MlirVal(72),
                lower: MlirVal(20),
                upper: MlirVal(21),
                iter_args: vec![(MlirVal(73), MlirVal(1), MlirType::I64)],
                body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(73)],
                        },
                        loc: mk_synth_loc(13),
                    }],
                },
            },
            loc: mk_synth_loc(13),
        },
        MlirInst {
            result: None,
            op: MlirOp::ScfFor {
                iv: MlirVal(74),
                lower: MlirVal(20),
                upper: MlirVal(21),
                iter_args: Vec::new(),
                body: MlirBlock::default(),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(75), MlirType::I64)),
            op: MlirOp::ScfWhile {
                init_args: vec![(MlirVal(76), MlirVal(1), MlirType::I64)],
                cond_block: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfCondition {
                            cond: MlirVal(20),
                            args: vec![MlirVal(76)],
                        },
                        loc: mk_synth_loc(14),
                    }],
                },
                body_block: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(76)],
                        },
                        loc: mk_synth_loc(15),
                    }],
                },
            },
            loc: mk_synth_loc(14),
        },
        MlirInst {
            result: None,
            op: MlirOp::ScfWhile {
                init_args: Vec::new(),
                cond_block: MlirBlock::default(),
                body_block: MlirBlock::default(),
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::FuncReturn {
                value: MlirVal(999),
            },
            loc: mk_synth_loc(16),
        },
    ]);
}

/// Verifies pure-Rust `x86_64` (AVX2/FMA) and `AArch64` (NEON) assembly previews across every `MlirOp`
/// and ABI register spill threshold.
///
/// # Returns
/// `Ok(())` when MLIR, `x86_64`, and `AArch64` assembly previews and correlations match.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase2_pure_rust_x86_64_and_aarch64_asm_previews_cover_all_ops() -> RookResult<()> {
    let mut big_insts = build_native_asm_simd_and_alloc_insts();
    append_native_asm_mem_arith_and_scf_insts(&mut big_insts);

    let mut big_params = Vec::new();
    for pid in 1_u32..=7 {
        big_params.push((MlirVal(pid), MlirType::I64));
    }
    for pid in 8_u32..=14 {
        big_params.push((MlirVal(pid), MlirType::F64));
    }

    let synth_mod = MlirModule {
        target_triple: "x86_64-unknown-linux-gnu".to_owned(),
        funcs: vec![
            MlirFunc {
                sym_name: "all_ops_gpr".to_owned(),
                params: big_params,
                ret_ty: MlirType::I64,
                body: MlirBlock { insts: big_insts },
                next_val: 100,
            },
            MlirFunc {
                sym_name: "ret_f64".to_owned(),
                params: vec![(MlirVal(1), MlirType::F64)],
                ret_ty: MlirType::F64,
                body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::FuncReturn { value: MlirVal(1) },
                        loc: mk_synth_loc(17),
                    }],
                },
                next_val: 2,
            },
            MlirFunc {
                sym_name: "fallthrough_gpr".to_owned(),
                params: Vec::new(),
                ret_ty: MlirType::I64,
                body: MlirBlock::default(),
                next_val: 1,
            },
            MlirFunc {
                sym_name: "fallthrough_f64".to_owned(),
                params: Vec::new(),
                ret_ty: MlirType::F64,
                body: MlirBlock::default(),
                next_val: 1,
            },
        ],
    };

    let (mlir_synth_text, mlir_synth_corr) = print_mlir_correlated(&synth_mod);
    let (x64_synth_text, x64_synth_corr) = emit_x86_64_asm_preview(&synth_mod)?;
    let (arm_synth_text, arm_synth_corr) = emit_aarch64_asm_preview(&synth_mod)?;
    ensure(
        mlir_synth_text.contains("scf.while")
            && mlir_synth_corr.contains_key(&14)
            && x64_synth_text.contains("vfmadd213pd")
            && x64_synth_text.contains("vmulpd")
            && x64_synth_text.contains("callq\trook_rt_alloc_vec")
            && x64_synth_corr.contains_key(&5)
            && arm_synth_text.contains("fmla\tv")
            && arm_synth_text.contains("bl\t_rook_rt_alloc_vec")
            && arm_synth_corr.contains_key(&5),
        "x86_64 AVX2/FMA and AArch64 NEON instructions and correlations verified",
    )
}
