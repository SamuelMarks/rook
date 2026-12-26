// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `MlirModule` -> `WasmModule` lowering and `SharedMemoryWasmJitPort` SIMD128 kernel emission tests.

use rook_codegen::{
    CodegenContext, CrtLinkage, ElementalKernelOp, MlirBlock, MlirElemTy, MlirFunc, MlirInst,
    MlirModule, MlirOp, MlirType, MlirVal, OptLevel, SharedMemoryWasmJitPort, TargetConfig,
    WasmModule, WasmValType, emit_shared_memory_simd_kernel_wasm, encode_wasm_module,
    lower_mlir_to_wasm, lower_mlir_to_wasm_with_bundle, mlir_type_to_wasm, print_wat_module,
    validate_wasm_binary_header,
};
use rook_error::{RookError, RookResult, ensure};
use std::path::PathBuf;

/// Builds the `driver` function's memory, SIMD, and arithmetic prefix instructions.
///
/// # Returns
/// Prefix vector of [`MlirInst`].
fn build_wasm_driver_mem_and_simd_insts() -> Vec<MlirInst> {
    let mut insts = vec![
        MlirInst {
            result: Some((MlirVal(4), MlirType::I1)),
            op: MlirOp::ArithConstant {
                literal: "true".to_owned(),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(5), MlirType::F64)),
            op: MlirOp::ArithConstant {
                literal: "0x3ff8000000000000".to_owned(),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(6), MlirType::MemRef1D(MlirElemTy::F64))),
            op: MlirOp::MemRefAlloc {
                len: MlirVal(1),
                elem: MlirElemTy::F64,
                no_na: true,
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::LinalgFill {
                value: MlirVal(5),
                dst: MlirVal(6),
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::Retain { value: MlirVal(6) },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(7), MlirType::MemRef1D(MlirElemTy::F64))),
            op: MlirOp::EnsureUnique { input: MlirVal(6) },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::MemRefStore {
                value: MlirVal(5),
                buffer: MlirVal(7),
                index: MlirVal(1),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(8), MlirType::F64)),
            op: MlirOp::MemRefLoad {
                buffer: MlirVal(7),
                index: MlirVal(1),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(9), MlirType::I64)),
            op: MlirOp::MemRefDim { buffer: MlirVal(7) },
            loc: None,
        },
    ];
    append_wasm_driver_simd_arith_insts(&mut insts);
    insts
}

/// Appends `SimdElementalLoop`, `LinalgMatmul`, `Release`, `ArithBinary`, and `UnaryIntrinsic`
/// instructions to `insts`.
///
/// # Arguments
/// * `insts` - Mutable instruction list.
fn append_wasm_driver_simd_arith_insts(insts: &mut Vec<MlirInst>) {
    insts.extend([
        MlirInst {
            result: Some((MlirVal(10), MlirType::MemRef1D(MlirElemTy::F64))),
            op: MlirOp::SimdElementalLoop {
                kernel: ElementalKernelOp::Fma,
                vec_ty: MlirType::Vector {
                    lanes: 2,
                    elem: MlirElemTy::F64,
                },
                inputs: vec![MlirVal(7), MlirVal(7), MlirVal(7)],
                output: MlirVal(7),
                tile_size: None,
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(11), MlirType::MemRef2D(MlirElemTy::F64))),
            op: MlirOp::LinalgMatmul {
                lhs: MlirVal(7),
                rhs: MlirVal(7),
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::Release { value: MlirVal(6) },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(12), MlirType::F64)),
            op: MlirOp::ArithBinary {
                mnemonic: "arith.addf",
                lhs: MlirVal(2),
                rhs: MlirVal(8),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(13), MlirType::F64)),
            op: MlirOp::UnaryIntrinsic {
                mnemonic: "math.sqrt",
                input: MlirVal(12),
            },
            loc: None,
        },
    ]);
}

/// Appends structured `ScfIf`, `ScfFor`, `ScfWhile`, `RuntimeCall`, and `FuncReturn` instructions to `insts`.
///
/// # Arguments
/// * `insts` - Mutable instruction list.
fn append_wasm_driver_scf_and_tail_insts(insts: &mut Vec<MlirInst>) {
    insts.extend([
        MlirInst {
            result: Some((MlirVal(14), MlirType::F64)),
            op: MlirOp::ScfIf {
                cond: MlirVal(4),
                then_body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(13)],
                        },
                        loc: None,
                    }],
                },
                else_body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(5)],
                        },
                        loc: None,
                    }],
                },
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(15), MlirType::F64)),
            op: MlirOp::ScfFor {
                iv: MlirVal(16),
                lower: MlirVal(1),
                upper: MlirVal(9),
                iter_args: vec![(MlirVal(17), MlirVal(14), MlirType::F64)],
                body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(17)],
                        },
                        loc: None,
                    }],
                },
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(18), MlirType::F64)),
            op: MlirOp::ScfWhile {
                init_args: vec![(MlirVal(19), MlirVal(15), MlirType::F64)],
                cond_block: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfCondition {
                            cond: MlirVal(4),
                            args: vec![MlirVal(19)],
                        },
                        loc: None,
                    }],
                },
                body_block: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(19)],
                        },
                        loc: None,
                    }],
                },
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(20), MlirType::F64)),
            op: MlirOp::RuntimeCall {
                callee: "ext_helper".to_owned(),
                args: vec![MlirVal(18), MlirVal(3)],
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(21), MlirType::F64)),
            op: MlirOp::RuntimeCall {
                callee: "rook_fn_tail_id".to_owned(),
                args: vec![MlirVal(20)],
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::FuncReturn { value: MlirVal(21) },
            loc: None,
        },
    ]);
}

/// Verifies `MlirModule` -> `WasmModule` lowering across `scf`, `memref`, `linalg`, `SIMD128`, `return_call`, and `@ROOK_BUNDLE`.
///
/// # Returns
/// `Ok(())` when bundle globals, `f64x2.relaxed_madd`, and `return_call` lower and validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn mlir_to_wasm_lowering_covers_scf_simd_ops_and_bundle_data() -> RookResult<()> {
    let ctx = CodegenContext::new(
        TargetConfig::from_cli_overrides(
            Some("wasm32-unknown-unknown"),
            Some("relaxed-simd"),
            CrtLinkage::DynamicMd,
        )?,
        OptLevel::O3,
    )?;
    ensure(
        lower_mlir_to_wasm(
            &ctx,
            &MlirModule {
                target_triple: "wasm32-unknown-unknown".to_owned(),
                funcs: Vec::new(),
            },
        )
        .is_err()
            && mlir_type_to_wasm(MlirType::Vector {
                lanes: 2,
                elem: MlirElemTy::F64,
            }) == WasmValType::V128,
        "empty module rejected and vector type maps to V128",
    )?;

    let mut driver_insts = build_wasm_driver_mem_and_simd_insts();
    append_wasm_driver_scf_and_tail_insts(&mut driver_insts);
    let mlir = MlirModule {
        target_triple: "wasm32-unknown-unknown".to_owned(),
        funcs: vec![
            MlirFunc {
                sym_name: "driver".to_owned(),
                params: vec![
                    (MlirVal(1), MlirType::I64),
                    (MlirVal(2), MlirType::F64),
                    (MlirVal(3), MlirType::I32),
                ],
                ret_ty: MlirType::F64,
                body: MlirBlock {
                    insts: driver_insts,
                },
                next_val: 22,
            },
            MlirFunc {
                sym_name: "tail_id".to_owned(),
                params: vec![(MlirVal(1), MlirType::F64)],
                ret_ty: MlirType::F64,
                body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::FuncReturn { value: MlirVal(1) },
                        loc: None,
                    }],
                },
                next_val: 2,
            },
        ],
    };

    let lowered = lower_mlir_to_wasm_with_bundle(&ctx, &mlir, Some(b"ROOKAOT\x02test"))?;
    let bin = lowered.encode_binary();
    validate_wasm_binary_header(&bin)?;
    let wat = lowered.print_wat();
    ensure(
        wat.contains("ROOK_BUNDLE_PTR")
            && wat.contains("ROOK_BUNDLE_LEN")
            && wat.contains("f64x2.relaxed_madd")
            && wat.contains("return_call"),
        "lower_mlir_to_wasm_with_bundle emits bundle globals, relaxed-simd loop, and return_call",
    )
}

/// Builds scalar arithmetic, unary intrinsic, and `MemRefAlloc` instructions for `misc` WASM lowering.
///
/// # Returns
/// Pair `(insts, next_id)`.
fn build_wasm_misc_arith_and_alloc_insts() -> (Vec<MlirInst>, u32) {
    let mut insts = vec![
        MlirInst {
            result: Some((MlirVal(4), MlirType::I1)),
            op: MlirOp::ArithConstant {
                literal: "false".to_owned(),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(5), MlirType::F64)),
            op: MlirOp::ArithConstant {
                literal: "2.5".to_owned(),
            },
            loc: None,
        },
        MlirInst {
            result: Some((
                MlirVal(6),
                MlirType::Vector {
                    lanes: 2,
                    elem: MlirElemTy::F64,
                },
            )),
            op: MlirOp::ArithConstant {
                literal: "0".to_owned(),
            },
            loc: None,
        },
    ];
    let mut next_id = 7_u32;
    for (mnem, lhs, rhs, rty) in [
        ("arith.subf", MlirVal(3), MlirVal(5), MlirType::F64),
        ("arith.mulf", MlirVal(3), MlirVal(5), MlirType::F64),
        ("arith.divf", MlirVal(3), MlirVal(5), MlirType::F64),
        ("arith.cmpf", MlirVal(3), MlirVal(5), MlirType::I64),
        ("arith.addi", MlirVal(1), MlirVal(1), MlirType::I64),
        ("arith.subi", MlirVal(1), MlirVal(1), MlirType::I64),
        ("arith.muli", MlirVal(1), MlirVal(1), MlirType::I64),
        ("arith.divsi", MlirVal(1), MlirVal(1), MlirType::I64),
        ("arith.cmpi", MlirVal(1), MlirVal(1), MlirType::I64),
        ("arith.addi", MlirVal(2), MlirVal(2), MlirType::I32),
        ("arith.subi", MlirVal(2), MlirVal(2), MlirType::I32),
        ("arith.muli", MlirVal(2), MlirVal(2), MlirType::I32),
        ("arith.divsi", MlirVal(2), MlirVal(2), MlirType::I32),
        ("arith.cmpi", MlirVal(2), MlirVal(2), MlirType::I64),
        ("arith.cmpf", MlirVal(3), MlirVal(5), MlirType::I1),
        ("arith.cmpi", MlirVal(1), MlirVal(1), MlirType::I1),
        ("arith.cmpi", MlirVal(2), MlirVal(2), MlirType::I1),
        ("arith.other", MlirVal(2), MlirVal(2), MlirType::I32),
    ] {
        insts.push(MlirInst {
            result: Some((MlirVal(next_id), rty)),
            op: MlirOp::ArithBinary {
                mnemonic: mnem,
                lhs,
                rhs,
            },
            loc: None,
        });
        next_id = next_id.saturating_add(1);
    }
    for (mnem, inp, rty) in [
        ("arith.negf", MlirVal(3), MlirType::F64),
        ("math.other", MlirVal(3), MlirType::F64),
        ("arith.negi", MlirVal(1), MlirType::I64),
        ("arith.negi", MlirVal(2), MlirType::I32),
    ] {
        insts.push(MlirInst {
            result: Some((MlirVal(next_id), rty)),
            op: MlirOp::UnaryIntrinsic {
                mnemonic: mnem,
                input: inp,
            },
            loc: None,
        });
        next_id = next_id.saturating_add(1);
    }
    for elem in [
        MlirElemTy::I1,
        MlirElemTy::I8,
        MlirElemTy::I32,
        MlirElemTy::I64,
    ] {
        insts.push(MlirInst {
            result: Some((MlirVal(next_id), MlirType::MemRef1D(elem))),
            op: MlirOp::MemRefAlloc {
                len: MlirVal(2),
                elem,
                no_na: false,
            },
            loc: None,
        });
        next_id = next_id.saturating_add(1);
    }
    (insts, next_id)
}

/// Appends `MemRefLoad`/`Store`, `LinalgGeneric1D`, `SimdElementalLoop`, `scf`, and `RuntimeCall` ops to `insts`.
///
/// # Arguments
/// * `insts` - Mutable instruction list.
/// * `next_id` - Next SSA value ID.
///
/// # Returns
/// Updated `next_id`.
fn append_wasm_misc_memref_and_scf_insts(insts: &mut Vec<MlirInst>, mut next_id: u32) -> u32 {
    let buf_val = MlirVal(2);
    insts.push(MlirInst {
        result: None,
        op: MlirOp::MemRefStore {
            value: MlirVal(1),
            buffer: buf_val,
            index: MlirVal(2),
        },
        loc: None,
    });
    insts.push(MlirInst {
        result: None,
        op: MlirOp::MemRefStore {
            value: MlirVal(2),
            buffer: buf_val,
            index: MlirVal(2),
        },
        loc: None,
    });
    for load_ty in [MlirType::I64, MlirType::I32] {
        insts.push(MlirInst {
            result: Some((MlirVal(next_id), load_ty)),
            op: MlirOp::MemRefLoad {
                buffer: buf_val,
                index: MlirVal(2),
            },
            loc: None,
        });
        next_id = next_id.saturating_add(1);
    }
    insts.push(MlirInst {
        result: Some((MlirVal(next_id), MlirType::MemRef1D(MlirElemTy::I32))),
        op: MlirOp::LinalgGeneric1D {
            kernel: ElementalKernelOp::Add,
            elem: MlirElemTy::I32,
            inputs: vec![buf_val, buf_val],
            output: buf_val,
            tile_size: None,
        },
        loc: None,
    });
    next_id = next_id.saturating_add(1);
    for (lit, ty) in [("42", MlirType::I32), ("99", MlirType::I64)] {
        insts.push(MlirInst {
            result: Some((MlirVal(next_id), ty)),
            op: MlirOp::ArithConstant {
                literal: lit.to_owned(),
            },
            loc: None,
        });
        next_id = next_id.saturating_add(1);
    }
    let v128_ty = MlirType::Vector {
        lanes: 2,
        elem: MlirElemTy::F64,
    };
    let v128_loaded = MlirVal(next_id);
    next_id = next_id.saturating_add(1);
    insts.push(MlirInst {
        result: Some((v128_loaded, v128_ty)),
        op: MlirOp::MemRefLoad {
            buffer: buf_val,
            index: MlirVal(2),
        },
        loc: None,
    });
    insts.push(MlirInst {
        result: None,
        op: MlirOp::MemRefStore {
            value: v128_loaded,
            buffer: buf_val,
            index: MlirVal(2),
        },
        loc: None,
    });
    for vt in [MlirType::I32, MlirType::F64] {
        insts.push(MlirInst {
            result: None,
            op: MlirOp::SimdElementalLoop {
                kernel: ElementalKernelOp::Add,
                vec_ty: vt,
                inputs: vec![buf_val, buf_val],
                output: buf_val,
                tile_size: None,
            },
            loc: None,
        });
    }
    append_wasm_misc_control_tail(insts, next_id)
}

/// Appends void `LinalgGeneric1D`, `ScfCondition`, `ScfIf`, terminating `ScfWhile`/`ScfFor`, and `RuntimeCall` ops.
///
/// # Arguments
/// * `insts` - Mutable instruction list.
/// * `next_id` - Next SSA value ID.
///
/// # Returns
/// Updated `next_id`.
fn append_wasm_misc_control_tail(insts: &mut Vec<MlirInst>, mut next_id: u32) -> u32 {
    let buf_val = MlirVal(2);
    insts.extend([
        MlirInst {
            result: None,
            op: MlirOp::LinalgGeneric1D {
                kernel: ElementalKernelOp::Add,
                elem: MlirElemTy::I8,
                inputs: vec![buf_val, buf_val],
                output: buf_val,
                tile_size: None,
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::ScfCondition {
                cond: MlirVal(1),
                args: Vec::new(),
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::ScfIf {
                cond: MlirVal(1),
                then_body: MlirBlock::default(),
                else_body: MlirBlock::default(),
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::ScfWhile {
                init_args: Vec::new(),
                cond_block: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfCondition {
                            cond: MlirVal(1),
                            args: Vec::new(),
                        },
                        loc: None,
                    }],
                },
                body_block: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::FuncReturn { value: MlirVal(2) },
                        loc: None,
                    }],
                },
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::ScfFor {
                iv: MlirVal(next_id),
                lower: MlirVal(1),
                upper: MlirVal(1),
                iter_args: Vec::new(),
                body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::FuncReturn { value: MlirVal(2) },
                        loc: None,
                    }],
                },
            },
            loc: None,
        },
    ]);
    next_id = next_id.saturating_add(1);
    insts.push(MlirInst {
        result: None,
        op: MlirOp::RuntimeCall {
            callee: "ext_void".to_owned(),
            args: vec![MlirVal(2)],
        },
        loc: None,
    });
    insts.push(MlirInst {
        result: Some((MlirVal(next_id), MlirType::I32)),
        op: MlirOp::RuntimeCall {
            callee: "rook_fn_helper".to_owned(),
            args: vec![MlirVal(2)],
        },
        loc: None,
    });
    next_id
}

/// Builds the `tail_edge_cases` [`MlirFunc`] covering all `is_tail_return_call` false branches.
///
/// # Returns
/// [`MlirFunc`] exercising non-tail `RuntimeCall` edges.
fn build_wasm_tail_edge_cases_func() -> MlirFunc {
    MlirFunc {
        sym_name: "tail_edge_cases".to_owned(),
        params: vec![(MlirVal(1), MlirType::I32)],
        ret_ty: MlirType::I64,
        body: MlirBlock {
            insts: vec![
                MlirInst {
                    result: None,
                    op: MlirOp::RuntimeCall {
                        callee: "rook_fn_helper".to_owned(),
                        args: vec![MlirVal(1)],
                    },
                    loc: None,
                },
                MlirInst {
                    result: Some((MlirVal(2), MlirType::I32)),
                    op: MlirOp::RuntimeCall {
                        callee: "rook_fn_helper".to_owned(),
                        args: Vec::new(),
                    },
                    loc: None,
                },
                MlirInst {
                    result: None,
                    op: MlirOp::ScfIf {
                        cond: MlirVal(1),
                        then_body: MlirBlock {
                            insts: vec![MlirInst {
                                result: Some((MlirVal(3), MlirType::I32)),
                                op: MlirOp::RuntimeCall {
                                    callee: "rook_fn_helper".to_owned(),
                                    args: vec![MlirVal(1)],
                                },
                                loc: None,
                            }],
                        },
                        else_body: MlirBlock {
                            insts: vec![
                                MlirInst {
                                    result: Some((MlirVal(2), MlirType::I32)),
                                    op: MlirOp::RuntimeCall {
                                        callee: "rook_fn_helper".to_owned(),
                                        args: Vec::new(),
                                    },
                                    loc: None,
                                },
                                MlirInst {
                                    result: None,
                                    op: MlirOp::FuncReturn { value: MlirVal(2) },
                                    loc: None,
                                },
                            ],
                        },
                    },
                    loc: None,
                },
                MlirInst {
                    result: None,
                    op: MlirOp::ScfIf {
                        cond: MlirVal(1),
                        then_body: MlirBlock {
                            insts: vec![
                                MlirInst {
                                    result: Some((MlirVal(5), MlirType::I32)),
                                    op: MlirOp::RuntimeCall {
                                        callee: "rook_fn_helper".to_owned(),
                                        args: vec![MlirVal(1)],
                                    },
                                    loc: None,
                                },
                                MlirInst {
                                    result: None,
                                    op: MlirOp::FuncReturn { value: MlirVal(1) },
                                    loc: None,
                                },
                            ],
                        },
                        else_body: MlirBlock::default(),
                    },
                    loc: None,
                },
                MlirInst {
                    result: Some((MlirVal(4), MlirType::I32)),
                    op: MlirOp::RuntimeCall {
                        callee: "rook_fn_helper".to_owned(),
                        args: vec![MlirVal(1)],
                    },
                    loc: None,
                },
                MlirInst {
                    result: None,
                    op: MlirOp::FuncReturn { value: MlirVal(4) },
                    loc: None,
                },
            ],
        },
        next_val: 6,
    }
}

/// Verifies scalar, `LinalgGeneric1D`, `MemRefLoad`/`Store`, and non-tail `Call` lowering branches.
///
/// # Returns
/// `Ok(())` when all remaining scalar, memref, and tail-call edges lower and validate cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn mlir_to_wasm_lowering_covers_remaining_scalar_and_memref_branches() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::wasm32_unknown_unknown(), OptLevel::O2)?;
    let tail_ctx = CodegenContext::new(
        TargetConfig::from_cli_overrides(
            Some("wasm32-unknown-unknown"),
            Some("relaxed-simd"),
            CrtLinkage::DynamicMd,
        )?,
        OptLevel::O2,
    )?;
    let (mut insts, next_id) = build_wasm_misc_arith_and_alloc_insts();
    let final_id = append_wasm_misc_memref_and_scf_insts(&mut insts, next_id);

    let mlir = MlirModule {
        target_triple: "wasm32-unknown-unknown".to_owned(),
        funcs: vec![
            MlirFunc {
                sym_name: "misc".to_owned(),
                params: vec![
                    (MlirVal(1), MlirType::I64),
                    (MlirVal(2), MlirType::I32),
                    (MlirVal(3), MlirType::F64),
                ],
                ret_ty: MlirType::I32,
                body: MlirBlock { insts },
                next_val: final_id.saturating_add(1),
            },
            MlirFunc {
                sym_name: "helper".to_owned(),
                params: vec![(MlirVal(1), MlirType::I32)],
                ret_ty: MlirType::I32,
                body: MlirBlock::default(),
                next_val: 2,
            },
            MlirFunc {
                sym_name: "empty_i64".to_owned(),
                params: Vec::new(),
                ret_ty: MlirType::I64,
                body: MlirBlock::default(),
                next_val: 1,
            },
            MlirFunc {
                sym_name: "empty_f64".to_owned(),
                params: Vec::new(),
                ret_ty: MlirType::F64,
                body: MlirBlock::default(),
                next_val: 1,
            },
            build_wasm_tail_edge_cases_func(),
        ],
    };
    let _ = lower_mlir_to_wasm(&tail_ctx, &mlir)?;
    let lowered = lower_mlir_to_wasm(&ctx, &mlir)?;
    let bin = encode_wasm_module(lowered.module());
    validate_wasm_binary_header(&bin)?;
    let wat = print_wat_module(lowered.module());
    ensure(wat.contains("i32x4.add"), "i32x4 generic loop lowered")
}

/// Deterministic mock [`SharedMemoryWasmJitPort`] verifying emitted `.wasm` headers and returning `out_ptr`.
struct MockSharedMemJit {
    /// Count of compiled & executed kernels.
    calls: u32,
}

impl SharedMemoryWasmJitPort for MockSharedMemJit {
    /// Validates `wasm_bytes` and increments `self.calls`.
    ///
    /// # Arguments
    /// * `wasm_bytes` - Emitted `.wasm` bytes.
    /// * `export_name` - Exported kernel name.
    /// * `out_ptr` - Output byte offset.
    /// * `in_ptrs` - Input byte offsets.
    /// * `elem_len` - Element count.
    ///
    /// # Returns
    /// `Ok(out_ptr)`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmRuntimeExecFailed`] if `export_name` is empty or `wasm_bytes` invalid.
    fn instantiate_and_run_simd_kernel(
        &mut self,
        wasm_bytes: &[u8],
        export_name: &str,
        out_ptr: u32,
        in_ptrs: &[u32],
        elem_len: u32,
    ) -> RookResult<u32> {
        validate_wasm_binary_header(wasm_bytes)?;
        if export_name.is_empty() || in_ptrs.is_empty() || elem_len == 0 {
            return Err(RookError::WasmRuntimeExecFailed {
                runtime: PathBuf::from("mock-v8"),
                exit_code: 1,
                stderr: "invalid JIT invocation".to_owned(),
            });
        }
        self.calls = self.calls.saturating_add(1);
        Ok(out_ptr)
    }
}

/// Verifies `emit_shared_memory_simd_kernel_wasm` across all 10 `f64x2` ops, 3 `i32x4` ops, and `SharedMemoryWasmJitPort`.
///
/// # Returns
/// `Ok(())` when all 23 `SIMD128` / `Relaxed-SIMD` JIT kernels emit `< 2 KiB` validated `.wasm` binaries.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn shared_memory_simd_jit_kernels_cover_all_elemental_ops_and_port() -> RookResult<()> {
    ensure(
        emit_shared_memory_simd_kernel_wasm("k", ElementalKernelOp::Add, MlirElemTy::I8, 1, false)
            .is_err()
            && emit_shared_memory_simd_kernel_wasm(
                "k",
                ElementalKernelOp::Div,
                MlirElemTy::I32,
                1,
                false,
            )
            .is_err(),
        "unsupported element/op combinations rejected with E0905",
    )?;

    let mut jit = MockSharedMemJit { calls: 0 };
    for relaxed in [false, true] {
        for op in [
            ElementalKernelOp::Add,
            ElementalKernelOp::Sub,
            ElementalKernelOp::Mul,
            ElementalKernelOp::Div,
            ElementalKernelOp::Fma,
            ElementalKernelOp::Fms,
            ElementalKernelOp::SubAdd,
            ElementalKernelOp::ScaledMulAdd,
            ElementalKernelOp::SumSq2,
            ElementalKernelOp::Sqrt,
        ] {
            let m = emit_shared_memory_simd_kernel_wasm("k_f64", op, MlirElemTy::F64, 1, relaxed)?;
            let bytes = m.encode_binary();
            ensure(
                bytes.len() < 2048,
                "compact < 2 KiB shared-memory SIMD kernel",
            )?;
            let out =
                jit.instantiate_and_run_simd_kernel(&bytes, "k_f64", 256, &[0, 64, 128, 192], 5)?;
            ensure(out == 256, "JIT returned out_ptr")?;
        }
    }
    for op in [
        ElementalKernelOp::Add,
        ElementalKernelOp::Sub,
        ElementalKernelOp::Mul,
    ] {
        let m = emit_shared_memory_simd_kernel_wasm("k_i32", op, MlirElemTy::I32, 1, false)?;
        let bytes = m.encode_binary();
        let out = jit.instantiate_and_run_simd_kernel(&bytes, "k_i32", 128, &[0, 64], 7)?;
        ensure(out == 128, "i32x4 JIT returned out_ptr")?;
    }
    ensure(
        jit.calls == 23
            && jit
                .instantiate_and_run_simd_kernel(
                    &encode_wasm_module(&WasmModule::default()),
                    "",
                    0,
                    &[],
                    0,
                )
                .is_err(),
        "all 23 SIMD128/Relaxed-SIMD JIT kernels validated",
    )
}
