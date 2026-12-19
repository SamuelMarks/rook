// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and 100%-branch unit tests for `rook-codegen::wasm_emit` and `rook-codegen::wasm_lower`.

use rook_codegen::{
    AotCompiler, CodegenContext, CrtLinkage, ElementalKernelOp, LinkerStripPolicy, LlvmToolDriver,
    MlirBlock, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType, MlirVal, OptLevel,
    OsWasmProbe, ResolvedWasmToolchain, SharedMemoryWasmJitPort, SimdIsaTier, TargetConfig,
    TypedWasmModule, WASM_MAGIC, WASM_VERSION, WasmDataSegment, WasmDefinedFunc, WasmExecModel,
    WasmExport, WasmExportKind, WasmFuncType, WasmGlobal, WasmImport, WasmImportKind, WasmInstr,
    WasmMemoryLimits, WasmModule, WasmOptConfig, WasmOptProfile, WasmProbePort, WasmValType,
    build_wasi_standalone_driver_ll, build_wasm_clang_link_args, build_wasm_opt_args, codegen_err,
    decode_sleb128_i32, decode_sleb128_i64, decode_uleb128_u32, decode_uleb128_u64,
    emit_shared_memory_simd_kernel_wasm, encode_sleb128_i32, encode_sleb128_i64,
    encode_uleb128_u32, encode_uleb128_u64, encode_wasm_module, find_exe_in_dirs, format_instr_wat,
    locate_driver_shared_lib_dir, lower_mlir_to_wasm, lower_mlir_to_wasm_with_bundle,
    mlir_type_to_wasm, print_wat_module, resolve_wasm_toolchain, run_wasm_opt_pass,
    validate_wasm_binary_header, validate_wasm_module, wasm_linker_failed_err,
};
use rook_core::PointerWidth;
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Asserts `cond` without panicking, returning a structured [`RookError`] on failure.
///
/// # Arguments
/// * `cond` - Condition expected to hold.
/// * `msg` - Failure diagnostic text.
///
/// # Returns
/// `Ok(())` when `cond` is `true`.
///
/// # Errors
/// Returns [`RookError::Codegen`] when `cond` is `false`.
fn ensure(cond: bool, msg: &str) -> RookResult<()> {
    if cond { Ok(()) } else { Err(codegen_err(msg)) }
}

/// Verifies `ULEB128` and `SLEB128` round-trip encoding and every overflow/EOF error branch.
#[test]
fn leb128_codecs_cover_all_boundary_and_error_branches() -> RookResult<()> {
    for val in [0_u32, 1, 127, 128, 16_384, u32::MAX] {
        let mut buf = Vec::new();
        encode_uleb128_u32(val, &mut buf);
        let (dec, end) = decode_uleb128_u32(&buf, 0)?;
        ensure(dec == val && end == buf.len(), "uleb128 u32 roundtrip")?;
    }
    for val in [0_u64, 127, 128, u64::from(u32::MAX), u64::MAX] {
        let mut buf = Vec::new();
        encode_uleb128_u64(val, &mut buf);
        let (dec, end) = decode_uleb128_u64(&buf, 0)?;
        ensure(dec == val && end == buf.len(), "uleb128 u64 roundtrip")?;
    }
    for val in [
        i32::MIN,
        -16_385,
        -65,
        -64,
        -1,
        0,
        1,
        63,
        64,
        16_384,
        i32::MAX,
    ] {
        let mut buf = Vec::new();
        encode_sleb128_i32(val, &mut buf);
        let (dec, end) = decode_sleb128_i32(&buf, 0)?;
        ensure(dec == val && end == buf.len(), "sleb128 i32 roundtrip")?;
    }
    for val in [i64::MIN, -65, -64, -1, 0, 63, 64, i64::MAX] {
        let mut buf = Vec::new();
        encode_sleb128_i64(val, &mut buf);
        let (dec, end) = decode_sleb128_i64(&buf, 0)?;
        ensure(dec == val && end == buf.len(), "sleb128 i64 roundtrip")?;
    }

    ensure(
        decode_uleb128_u32(&[], 0).is_err()
            && decode_uleb128_u32(&[0x80, 0x80, 0x80, 0x80, 0x10], 0).is_err()
            && decode_uleb128_u32(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x00], 0).is_err()
            && decode_uleb128_u64(&[], 0).is_err()
            && decode_uleb128_u64(&[0x80; 10], 0).is_err()
            && decode_uleb128_u64(
                &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02],
                0,
            )
            .is_err()
            && decode_sleb128_i32(&[], 0).is_err()
            && decode_sleb128_i32(&[0x80, 0x80, 0x80, 0x80, 0x10], 0).is_err()
            && decode_sleb128_i32(&[0x80, 0x80, 0x80, 0x80, 0x40], 0).is_err()
            && decode_sleb128_i32(&[0x80; 6], 0).is_err()
            && decode_sleb128_i64(&[], 0).is_err()
            && decode_sleb128_i64(
                &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02],
                0,
            )
            .is_err()
            && decode_sleb128_i64(&[0x80; 11], 0).is_err(),
        "LEB128 error arms return E0905",
    )
}

/// Verifies binary encoding, `.wat` formatting, and stack validation across scalar, memory, and control opcodes.
#[test]
#[allow(clippy::too_many_lines)]
fn wasm_scalar_memory_and_control_opcodes_validate_and_encode() -> RookResult<()> {
    let mut m = WasmModule {
        module_name: None,
        memory: Some(WasmMemoryLimits {
            min_pages: 1,
            max_pages: Some(4),
            shared: false,
        }),
        globals: vec![
            WasmGlobal {
                val_type: WasmValType::I32,
                mutable: true,
                init_i32: 16,
            },
            WasmGlobal {
                val_type: WasmValType::I64,
                mutable: false,
                init_i32: 64,
            },
        ],
        data_segments: vec![WasmDataSegment {
            offset: 0,
            bytes: b"ROOK".to_vec(),
        }],
        emit_name_section: true,
        ..WasmModule::default()
    };
    let t0 = m.intern_type(WasmFuncType {
        params: vec![WasmValType::I32, WasmValType::I64, WasmValType::F64],
        results: vec![WasmValType::I32],
    });
    let t0_dup = m.intern_type(WasmFuncType {
        params: vec![WasmValType::I32, WasmValType::I64, WasmValType::F64],
        results: vec![WasmValType::I32],
    });
    ensure(
        t0 == t0_dup
            && WasmValType::F32.wat_name() == "f32"
            && WasmValType::F32.binary_byte() == 0x7D,
        "type intern",
    )?;
    m.exports.push(WasmExport {
        name: "mem".to_owned(),
        kind: WasmExportKind::Memory,
        index: 0,
    });
    m.exports.push(WasmExport {
        name: "g0".to_owned(),
        kind: WasmExportKind::Global,
        index: 0,
    });
    m.exports.push(WasmExport {
        name: "f0".to_owned(),
        kind: WasmExportKind::Func,
        index: 0,
    });
    m.funcs.push(WasmDefinedFunc {
        debug_name: "all_scalar".to_owned(),
        type_idx: t0,
        locals: vec![WasmValType::I32],
        body: vec![
            WasmInstr::GlobalGet(0),
            WasmInstr::GlobalSet(0),
            WasmInstr::GlobalGet(1),
            WasmInstr::Drop,
            WasmInstr::I32Const(0),
            WasmInstr::I32Const(1),
            WasmInstr::I32Store {
                align: 2,
                offset: 4,
            },
            WasmInstr::I32Const(0),
            WasmInstr::I32Load {
                align: 2,
                offset: 4,
            },
            WasmInstr::I32Extend8S,
            WasmInstr::Drop,
            WasmInstr::I32Const(8),
            WasmInstr::LocalGet(1),
            WasmInstr::I64Store {
                align: 3,
                offset: 0,
            },
            WasmInstr::I32Const(8),
            WasmInstr::I64Load {
                align: 3,
                offset: 0,
            },
            WasmInstr::I64Const(1),
            WasmInstr::I64Eq,
            WasmInstr::Drop,
            WasmInstr::LocalGet(1),
            WasmInstr::I64Const(2),
            WasmInstr::I64LtS,
            WasmInstr::Drop,
            WasmInstr::LocalGet(1),
            WasmInstr::I64Const(2),
            WasmInstr::I64LeS,
            WasmInstr::Drop,
            WasmInstr::LocalGet(1),
            WasmInstr::I64Const(2),
            WasmInstr::I64Sub,
            WasmInstr::I64Const(3),
            WasmInstr::I64Mul,
            WasmInstr::I64Const(2),
            WasmInstr::I64DivS,
            WasmInstr::I32WrapI64,
            WasmInstr::I64ExtendI32S,
            WasmInstr::Drop,
            WasmInstr::I32Const(0),
            WasmInstr::I32Const(16),
            WasmInstr::I32Const(4),
            WasmInstr::MemoryCopy,
            WasmInstr::I32Const(32),
            WasmInstr::I32Const(0),
            WasmInstr::I32Const(4),
            WasmInstr::MemoryFill,
            WasmInstr::LocalGet(0),
            WasmInstr::I32Const(5),
            WasmInstr::I32Eq,
            WasmInstr::If(Some(WasmValType::I32)),
            WasmInstr::LocalGet(0),
            WasmInstr::I32Const(1),
            WasmInstr::I32LtS,
            WasmInstr::LocalGet(0),
            WasmInstr::I32Const(2),
            WasmInstr::I32GtS,
            WasmInstr::I32Const(1),
            WasmInstr::Select,
            WasmInstr::Else,
            WasmInstr::LocalGet(0),
            WasmInstr::I32Const(3),
            WasmInstr::I32LeS,
            WasmInstr::Drop,
            WasmInstr::LocalGet(2),
            WasmInstr::F64Abs,
            WasmInstr::F64Neg,
            WasmInstr::F64Ceil,
            WasmInstr::F64Floor,
            WasmInstr::F64Trunc,
            WasmInstr::I32TruncSatF64S,
            WasmInstr::End,
            WasmInstr::Block(Some(WasmValType::I32)),
            WasmInstr::I32Const(7),
            WasmInstr::I32Const(1),
            WasmInstr::BrIf(0),
            WasmInstr::Drop,
            WasmInstr::I32Const(9),
            WasmInstr::Br(0),
            WasmInstr::End,
            WasmInstr::I32Add,
            WasmInstr::I32Const(2),
            WasmInstr::I32Sub,
            WasmInstr::I32Const(3),
            WasmInstr::I32Mul,
            WasmInstr::I32Const(2),
            WasmInstr::I32DivS,
        ],
    });
    let validated = validate_wasm_module(TypedWasmModule::new(m))?;
    let bytes = validated.encode_binary();
    validate_wasm_binary_header(&bytes)?;
    let wat = validated.print_wat();
    ensure(
        wat.contains("memory.copy")
            && wat.contains("i32.trunc_sat_f64_s")
            && format_instr_wat(WasmInstr::F64Const(f64::NAN)).contains("nan:0x")
            && format_instr_wat(WasmInstr::F64Const(f64::INFINITY)) == "f64.const inf"
            && format_instr_wat(WasmInstr::F64Const(f64::NEG_INFINITY)) == "f64.const -inf"
            && format_instr_wat(WasmInstr::F64Lt) == "f64.lt"
            && format_instr_wat(WasmInstr::F64Le) == "f64.le"
            && format_instr_wat(WasmInstr::I32x4Sub) == "i32x4.sub"
            && format_instr_wat(WasmInstr::I32x4Mul) == "i32x4.mul"
            && format_instr_wat(WasmInstr::F64x2Add) == "f64x2.add"
            && format_instr_wat(WasmInstr::F64x2Sub) == "f64x2.sub"
            && format_instr_wat(WasmInstr::F64x2Mul) == "f64x2.mul"
            && format_instr_wat(WasmInstr::F64x2Div) == "f64x2.div",
        "scalar/memory/control opcodes encode and print WAT cleanly",
    )
}

/// Verifies binary encoding, `.wat` formatting, and stack validation across all `SIMD128` and `Relaxed-SIMD` opcodes.
#[test]
fn wasm_simd128_and_relaxed_simd_opcodes_validate_and_encode() -> RookResult<()> {
    let mut m = WasmModule {
        module_name: Some("simd_all".to_owned()),
        memory: Some(WasmMemoryLimits {
            min_pages: 1,
            max_pages: Some(2),
            shared: true,
        }),
        emit_name_section: true,
        ..WasmModule::default()
    };
    let t0 = m.intern_type(WasmFuncType {
        params: vec![WasmValType::I32, WasmValType::F64],
        results: vec![WasmValType::I32],
    });
    m.funcs.push(WasmDefinedFunc {
        debug_name: "simd_ops".to_owned(),
        type_idx: t0,
        locals: vec![WasmValType::V128],
        body: vec![
            WasmInstr::LocalGet(1),
            WasmInstr::F64Const(2.0),
            WasmInstr::F64Lt,
            WasmInstr::Drop,
            WasmInstr::LocalGet(1),
            WasmInstr::F64Const(2.0),
            WasmInstr::F64Le,
            WasmInstr::Drop,
            WasmInstr::LocalGet(1),
            WasmInstr::F64x2Splat,
            WasmInstr::LocalGet(1),
            WasmInstr::F64x2ReplaceLane(1),
            WasmInstr::F64x2Abs,
            WasmInstr::F64x2Neg,
            WasmInstr::F64x2Ceil,
            WasmInstr::F64x2Floor,
            WasmInstr::F64x2Trunc,
            WasmInstr::F64x2Sqrt,
            WasmInstr::LocalTee(2),
            WasmInstr::LocalGet(2),
            WasmInstr::F64x2Pmin,
            WasmInstr::LocalGet(2),
            WasmInstr::F64x2Pmax,
            WasmInstr::LocalGet(2),
            WasmInstr::LocalGet(2),
            WasmInstr::F64x2RelaxedMadd,
            WasmInstr::LocalGet(2),
            WasmInstr::LocalGet(2),
            WasmInstr::F64x2RelaxedNmadd,
            WasmInstr::LocalGet(2),
            WasmInstr::F64x2Eq,
            WasmInstr::LocalGet(2),
            WasmInstr::LocalGet(2),
            WasmInstr::F64x2Lt,
            WasmInstr::V128Or,
            WasmInstr::LocalGet(2),
            WasmInstr::LocalGet(2),
            WasmInstr::F64x2Le,
            WasmInstr::V128And,
            WasmInstr::LocalGet(2),
            WasmInstr::V128AndNot,
            WasmInstr::LocalGet(2),
            WasmInstr::V128Xor,
            WasmInstr::LocalGet(2),
            WasmInstr::LocalGet(2),
            WasmInstr::V128Bitselect,
            WasmInstr::F64x2ExtractLane(0),
            WasmInstr::Drop,
            WasmInstr::LocalGet(0),
            WasmInstr::I32x4Splat,
            WasmInstr::V128AnyTrue,
        ],
    });
    let validated = validate_wasm_module(TypedWasmModule::new(m))?;
    ensure(validated.module().has_linear_memory(), "has linear memory")?;
    let bytes = validated.encode_binary();
    validate_wasm_binary_header(&bytes)?;
    let wat = validated.print_wat();
    ensure(
        wat.contains("shared")
            && wat.contains("f64x2.relaxed_madd")
            && wat.contains("f64x2.relaxed_nmadd")
            && wat.contains("v128.bitselect")
            && wat.contains("v128.any_true"),
        "SIMD128 + Relaxed-SIMD WAT output complete",
    )
}

/// Verifies that every malformed binary header and invalid IR condition returns `RookError::WasmModuleInvalid` (`E0905`).
#[test]
#[allow(clippy::too_many_lines)]
fn wasm_validator_rejects_every_malformed_module_and_header_branch() -> RookResult<()> {
    let mut bad_ver = Vec::from(WASM_MAGIC);
    bad_ver.extend_from_slice(&[2, 0, 0, 0]);
    let mut bad_sec = Vec::from(WASM_MAGIC);
    bad_sec.extend_from_slice(&WASM_VERSION);
    bad_sec.extend_from_slice(&[13, 0]);
    let mut ooo_sec = Vec::from(WASM_MAGIC);
    ooo_sec.extend_from_slice(&WASM_VERSION);
    ooo_sec.extend_from_slice(&[3, 0, 1, 0]);
    let mut trunc_sec = Vec::from(WASM_MAGIC);
    trunc_sec.extend_from_slice(&WASM_VERSION);
    trunc_sec.extend_from_slice(&[1, 5, 0]);
    ensure(
        validate_wasm_binary_header(&[0, 1, 2]).is_err()
            && validate_wasm_binary_header(&bad_ver).is_err()
            && validate_wasm_binary_header(&bad_sec).is_err()
            && validate_wasm_binary_header(&ooo_sec).is_err()
            && validate_wasm_binary_header(&trunc_sec).is_err(),
        "binary header error branches",
    )?;

    let mk_single_fn = |body: Vec<WasmInstr>, has_mem: bool| -> RookResult<()> {
        let mut m = WasmModule {
            memory: has_mem.then_some(WasmMemoryLimits {
                min_pages: 1,
                max_pages: None,
                shared: false,
            }),
            globals: vec![WasmGlobal {
                val_type: WasmValType::I32,
                mutable: false,
                init_i32: 0,
            }],
            ..WasmModule::default()
        };
        let t = m.intern_type(WasmFuncType {
            params: vec![WasmValType::I32],
            results: vec![WasmValType::I32],
        });
        m.funcs.push(WasmDefinedFunc {
            debug_name: "bad".to_owned(),
            type_idx: t,
            locals: Vec::new(),
            body,
        });
        validate_wasm_module(TypedWasmModule::new(m)).map(|_| ())
    };

    ensure(
        mk_single_fn(Vec::new(), true).is_err()
            && mk_single_fn(vec![WasmInstr::F64Const(1.0)], true).is_err()
            && mk_single_fn(vec![WasmInstr::I32Add], true).is_err()
            && mk_single_fn(
                vec![
                    WasmInstr::I32Const(1),
                    WasmInstr::F64Const(2.0),
                    WasmInstr::I32Add,
                ],
                true,
            )
            .is_err()
            && mk_single_fn(vec![WasmInstr::If(None), WasmInstr::End], true).is_err()
            && mk_single_fn(
                vec![
                    WasmInstr::I32Const(1),
                    WasmInstr::If(Some(WasmValType::I32)),
                    WasmInstr::Else,
                    WasmInstr::I32Const(2),
                    WasmInstr::End,
                ],
                true,
            )
            .is_err()
            && mk_single_fn(
                vec![WasmInstr::Block(Some(WasmValType::I32)), WasmInstr::End],
                true,
            )
            .is_err()
            && mk_single_fn(
                vec![WasmInstr::Block(None), WasmInstr::BrIf(0), WasmInstr::End],
                true,
            )
            .is_err()
            && mk_single_fn(
                vec![
                    WasmInstr::Block(Some(WasmValType::I32)),
                    WasmInstr::F64Const(1.0),
                    WasmInstr::Br(0),
                    WasmInstr::End,
                ],
                true,
            )
            .is_err()
            && mk_single_fn(vec![WasmInstr::Return], true).is_err()
            && mk_single_fn(vec![WasmInstr::Call(0)], true).is_err()
            && mk_single_fn(vec![WasmInstr::F64Const(1.0), WasmInstr::LocalSet(0)], true).is_err()
            && mk_single_fn(vec![WasmInstr::I32Const(42), WasmInstr::Br(0)], true).is_ok()
            && mk_single_fn(
                vec![
                    WasmInstr::I32Const(1),
                    WasmInstr::If(None),
                    WasmInstr::End,
                    WasmInstr::I32Const(1),
                    WasmInstr::If(Some(WasmValType::I32)),
                    WasmInstr::I32Const(7),
                    WasmInstr::Return,
                    WasmInstr::Else,
                    WasmInstr::I32Const(8),
                    WasmInstr::End,
                ],
                true,
            )
            .is_ok()
            && mk_single_fn(
                vec![
                    WasmInstr::I32Const(0),
                    WasmInstr::I32Load {
                        align: 2,
                        offset: 0,
                    },
                ],
                false,
            )
            .is_err()
            && mk_single_fn(vec![WasmInstr::Else], true).is_err()
            && mk_single_fn(vec![WasmInstr::End], true).is_err()
            && mk_single_fn(
                vec![
                    WasmInstr::I32Const(1),
                    WasmInstr::If(Some(WasmValType::I32)),
                    WasmInstr::I32Const(2),
                    WasmInstr::End,
                ],
                true,
            )
            .is_err()
            && mk_single_fn(vec![WasmInstr::Block(None), WasmInstr::I32Const(1)], true).is_err()
            && mk_single_fn(vec![WasmInstr::Br(5)], true).is_err()
            && mk_single_fn(vec![WasmInstr::Call(9)], true).is_err()
            && mk_single_fn(vec![WasmInstr::Drop], true).is_err()
            && mk_single_fn(vec![WasmInstr::Select], true).is_err()
            && mk_single_fn(vec![WasmInstr::I32Const(1), WasmInstr::Select], true).is_err()
            && mk_single_fn(
                vec![
                    WasmInstr::I32Const(1),
                    WasmInstr::F64Const(1.0),
                    WasmInstr::I32Const(1),
                    WasmInstr::Select,
                ],
                true,
            )
            .is_err()
            && mk_single_fn(vec![WasmInstr::LocalGet(9)], true).is_err()
            && mk_single_fn(vec![WasmInstr::I32Const(1), WasmInstr::LocalSet(9)], true).is_err()
            && mk_single_fn(vec![WasmInstr::GlobalGet(9)], true).is_err()
            && mk_single_fn(vec![WasmInstr::I32Const(1), WasmInstr::GlobalSet(9)], true).is_err()
            && mk_single_fn(vec![WasmInstr::I32Const(1), WasmInstr::GlobalSet(0)], true).is_err()
            && mk_single_fn(
                vec![
                    WasmInstr::F64Const(1.0),
                    WasmInstr::F64x2Splat,
                    WasmInstr::F64x2ExtractLane(2),
                    WasmInstr::I32TruncSatF64S,
                ],
                true,
            )
            .is_err()
            && mk_single_fn(
                vec![
                    WasmInstr::F64Const(1.0),
                    WasmInstr::F64x2Splat,
                    WasmInstr::F64Const(1.0),
                    WasmInstr::F64x2ReplaceLane(2),
                    WasmInstr::V128AnyTrue,
                ],
                true,
            )
            .is_err(),
        "function-body validator rejects every invalid stack/control case",
    )
}

/// Verifies module-level structural validation errors (`E0905`).
#[test]
#[allow(clippy::too_many_lines)]
fn wasm_validator_rejects_module_level_structural_errors() -> RookResult<()> {
    let bad_imp_mem = WasmModule {
        imports: vec![WasmImport {
            module: "env".to_owned(),
            name: "memory".to_owned(),
            kind: WasmImportKind::Memory(WasmMemoryLimits {
                min_pages: 5,
                max_pages: Some(1),
                shared: false,
            }),
        }],
        ..WasmModule::default()
    };
    let mut bad_mut_global = WasmModule {
        globals: vec![WasmGlobal {
            val_type: WasmValType::I32,
            mutable: true,
            init_i32: 0,
        }],
        ..WasmModule::default()
    };
    let void_t = bad_mut_global.intern_type(WasmFuncType {
        params: Vec::new(),
        results: Vec::new(),
    });
    bad_mut_global.funcs.push(WasmDefinedFunc {
        debug_name: "bad_gs".to_owned(),
        type_idx: void_t,
        locals: Vec::new(),
        body: vec![WasmInstr::F64Const(1.0), WasmInstr::GlobalSet(0)],
    });
    let mut void_unreach = WasmModule {
        imports: vec![WasmImport {
            module: "env".to_owned(),
            name: "memory".to_owned(),
            kind: WasmImportKind::Memory(WasmMemoryLimits {
                min_pages: 1,
                max_pages: Some(2),
                shared: false,
            }),
        }],
        ..WasmModule::default()
    };
    let vt = void_unreach.intern_type(WasmFuncType {
        params: Vec::new(),
        results: Vec::new(),
    });
    void_unreach.funcs.push(WasmDefinedFunc {
        debug_name: "unr".to_owned(),
        type_idx: vt,
        locals: Vec::new(),
        body: vec![
            WasmInstr::Block(None),
            WasmInstr::Br(0),
            WasmInstr::Drop,
            WasmInstr::Select,
            WasmInstr::I32Add,
            WasmInstr::End,
            WasmInstr::Return,
        ],
    });
    ensure(
        !WasmModule::default().has_linear_memory()
            && void_unreach.has_linear_memory()
            && validate_wasm_module(TypedWasmModule::new(bad_imp_mem)).is_err()
            && validate_wasm_module(TypedWasmModule::new(bad_mut_global)).is_err()
            && validate_wasm_binary_header(&[0, b'a', b's']).is_err()
            && validate_wasm_binary_header(b"NOT_WASM").is_err()
            && validate_wasm_binary_header(&[0, b'a', b's', b'm', 1, 0, 0, 0, 1]).is_err(),
        "has_linear_memory, imported memory limits, mutable global type mismatch, and truncated binary headers",
    )?;
    let validated_unr = validate_wasm_module(TypedWasmModule::new(void_unreach))?;
    ensure(
        validated_unr
            .print_wat()
            .contains("(import \"env\" \"memory\" (memory 1 2))"),
        "WAT prints imported memory and 0-param func",
    )?;

    let bad_shared = WasmModule {
        memory: Some(WasmMemoryLimits {
            min_pages: 1,
            max_pages: None,
            shared: true,
        }),
        ..WasmModule::default()
    };
    let bad_max = WasmModule {
        memory: Some(WasmMemoryLimits {
            min_pages: 4,
            max_pages: Some(2),
            shared: false,
        }),
        ..WasmModule::default()
    };
    let two_mems = WasmModule {
        imports: vec![WasmImport {
            module: "env".to_owned(),
            name: "memory".to_owned(),
            kind: WasmImportKind::Memory(WasmMemoryLimits {
                min_pages: 1,
                max_pages: None,
                shared: false,
            }),
        }],
        memory: Some(WasmMemoryLimits {
            min_pages: 1,
            max_pages: None,
            shared: false,
        }),
        ..WasmModule::default()
    };
    let bad_imp_ty = WasmModule {
        imports: vec![WasmImport {
            module: "env".to_owned(),
            name: "f".to_owned(),
            kind: WasmImportKind::Func(3),
        }],
        ..WasmModule::default()
    };
    let bad_fn_ty = WasmModule {
        funcs: vec![WasmDefinedFunc {
            debug_name: "f".to_owned(),
            type_idx: 3,
            locals: Vec::new(),
            body: Vec::new(),
        }],
        ..WasmModule::default()
    };
    let bad_exp = WasmModule {
        exports: vec![WasmExport {
            name: "f".to_owned(),
            kind: WasmExportKind::Func,
            index: 0,
        }],
        ..WasmModule::default()
    };
    let data_no_mem = WasmModule {
        data_segments: vec![WasmDataSegment {
            offset: 0,
            bytes: vec![1],
        }],
        ..WasmModule::default()
    };
    let mut bad_ret_call = WasmModule::default();
    let sig_int = bad_ret_call.intern_type(WasmFuncType {
        params: Vec::new(),
        results: vec![WasmValType::I32],
    });
    let sig_flt = bad_ret_call.intern_type(WasmFuncType {
        params: Vec::new(),
        results: vec![WasmValType::F64],
    });
    bad_ret_call.imports.push(WasmImport {
        module: "env".to_owned(),
        name: "g".to_owned(),
        kind: WasmImportKind::Func(sig_flt),
    });
    bad_ret_call.funcs.push(WasmDefinedFunc {
        debug_name: "f".to_owned(),
        type_idx: sig_int,
        locals: Vec::new(),
        body: vec![WasmInstr::ReturnCall(0)],
    });
    ensure(
        validate_wasm_module(TypedWasmModule::new(bad_shared)).is_err()
            && validate_wasm_module(TypedWasmModule::new(bad_max)).is_err()
            && validate_wasm_module(TypedWasmModule::new(two_mems)).is_err()
            && validate_wasm_module(TypedWasmModule::new(bad_imp_ty)).is_err()
            && validate_wasm_module(TypedWasmModule::new(bad_fn_ty)).is_err()
            && validate_wasm_module(TypedWasmModule::new(bad_exp)).is_err()
            && validate_wasm_module(TypedWasmModule::new(data_no_mem)).is_err()
            && validate_wasm_module(TypedWasmModule::new(bad_ret_call)).is_err(),
        "module-level structural errors return E0905",
    )
}

/// Verifies `MlirModule` -> `WasmModule` lowering across `scf`, `memref`, `linalg`, `SIMD128`, `return_call`, and `@ROOK_BUNDLE`.
#[test]
#[allow(clippy::too_many_lines)]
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
                    insts: vec![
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
                    ],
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

/// Verifies scalar, `LinalgGeneric1D`, `MemRefLoad`/`Store`, and non-tail `Call` lowering branches.
#[test]
#[allow(clippy::too_many_lines)]
fn mlir_to_wasm_lowering_covers_remaining_scalar_and_memref_branches() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::wasm32_unknown_unknown(), OptLevel::O2)?;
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
    let mut next_id: u32 = 7;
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
    insts.push(MlirInst {
        result: Some((MlirVal(next_id), MlirType::I64)),
        op: MlirOp::MemRefLoad {
            buffer: buf_val,
            index: MlirVal(2),
        },
        loc: None,
    });
    next_id = next_id.saturating_add(1);
    insts.push(MlirInst {
        result: Some((MlirVal(next_id), MlirType::I32)),
        op: MlirOp::MemRefLoad {
            buffer: buf_val,
            index: MlirVal(2),
        },
        loc: None,
    });
    next_id = next_id.saturating_add(1);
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
    // Cover literal constants ("42" i32, "99" i64), V128 MemRefLoad/Store, second SimdElementalLoop
    // reusing `simd_scratch`, `SimdElementalLoop` with scalar `I32`/`F64` vec_ty, `LinalgGeneric1D`
    // with `I8` and `result: None`, `ScfIf`/`ScfCondition` with `I64` condition, void `RuntimeCall`,
    // and terminating `ScfFor`/`ScfWhile`!
    insts.push(MlirInst {
        result: Some((MlirVal(next_id), MlirType::I32)),
        op: MlirOp::ArithConstant {
            literal: "42".to_owned(),
        },
        loc: None,
    });
    next_id = next_id.saturating_add(1);
    insts.push(MlirInst {
        result: Some((MlirVal(next_id), MlirType::I64)),
        op: MlirOp::ArithConstant {
            literal: "99".to_owned(),
        },
        loc: None,
    });
    next_id = next_id.saturating_add(1);
    let v128_ty = MlirType::Vector {
        lanes: 2,
        elem: MlirElemTy::F64,
    };
    let v128_loaded = MlirVal(next_id);
    insts.push(MlirInst {
        result: Some((v128_loaded, v128_ty)),
        op: MlirOp::MemRefLoad {
            buffer: buf_val,
            index: MlirVal(2),
        },
        loc: None,
    });
    next_id = next_id.saturating_add(1);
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
    insts.push(MlirInst {
        result: None,
        op: MlirOp::LinalgGeneric1D {
            kernel: ElementalKernelOp::Add,
            elem: MlirElemTy::I8,
            inputs: vec![buf_val, buf_val],
            output: buf_val,
            tile_size: None,
        },
        loc: None,
    });
    insts.push(MlirInst {
        result: None,
        op: MlirOp::ScfCondition {
            cond: MlirVal(1),
            args: Vec::new(),
        },
        loc: None,
    });
    insts.push(MlirInst {
        result: None,
        op: MlirOp::ScfIf {
            cond: MlirVal(1),
            then_body: MlirBlock { insts: Vec::new() },
            else_body: MlirBlock { insts: Vec::new() },
        },
        loc: None,
    });
    insts.push(MlirInst {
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
    });
    insts.push(MlirInst {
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
    });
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

    let tail_ctx = CodegenContext::new(
        TargetConfig::from_cli_overrides(
            Some("wasm32-unknown-unknown"),
            Some("relaxed-simd"),
            CrtLinkage::DynamicMd,
        )?,
        OptLevel::O2,
    )?;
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
                next_val: next_id.saturating_add(1),
            },
            MlirFunc {
                sym_name: "helper".to_owned(),
                params: vec![(MlirVal(1), MlirType::I32)],
                ret_ty: MlirType::I32,
                body: MlirBlock { insts: Vec::new() },
                next_val: 2,
            },
            MlirFunc {
                sym_name: "empty_i64".to_owned(),
                params: Vec::new(),
                ret_ty: MlirType::I64,
                body: MlirBlock { insts: Vec::new() },
                next_val: 1,
            },
            MlirFunc {
                sym_name: "empty_f64".to_owned(),
                params: Vec::new(),
                ret_ty: MlirType::F64,
                body: MlirBlock { insts: Vec::new() },
                next_val: 1,
            },
            MlirFunc {
                sym_name: "tail_edge_cases".to_owned(),
                params: vec![(MlirVal(1), MlirType::I32)],
                ret_ty: MlirType::I64,
                body: MlirBlock {
                    insts: vec![
                        // 1. Void RuntimeCall (`let Some(rv) = res_v` false)
                        MlirInst {
                            result: None,
                            op: MlirOp::RuntimeCall {
                                callee: "rook_fn_helper".to_owned(),
                                args: vec![MlirVal(1)],
                            },
                            loc: None,
                        },
                        // 2. Wrong-arity call to `rook_fn_helper` (`args_match_sig` & `*def_sig == call_sig` false)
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
                                    // 3. Call at end of block (`block.insts.get(idx + 1)` false)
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
                                    // 3b. Wrong-arity call followed by `FuncReturn` (`args_match_sig` false)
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
                                    // 3c. Call followed by `FuncReturn` of a DIFFERENT value (`value == rv` false)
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
                                else_body: MlirBlock { insts: Vec::new() },
                            },
                            loc: None,
                        },
                        // 4. Matching call followed by `FuncReturn` where callee ret `I32` != caller ret `I64`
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
            },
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

/// Deterministic in-memory [`WasmProbePort`] fake for testing all `wasm_toolchain` discovery paths.
#[derive(Default)]
struct FakeWasmProbe {
    /// Simulated environment variables.
    env: BTreeMap<String, String>,
    /// Simulated regular files.
    files: BTreeSet<PathBuf>,
    /// Simulated directories.
    dirs: BTreeSet<PathBuf>,
    /// Simulated `PATH` executable lookups.
    path_bins: BTreeMap<String, PathBuf>,
    /// Set of `clang` binaries supporting `--target=wasm32-*`.
    wasm_capable_clangs: BTreeSet<PathBuf>,
    /// When `true`, `run_wasm_opt` returns `Err(WasmOptFailed)`.
    fail_wasm_opt: bool,
}

impl WasmProbePort for FakeWasmProbe {
    /// Reads simulated env var `key`.
    ///
    /// # Arguments
    /// * `key` - Variable name.
    ///
    /// # Returns
    /// Simulated value if set.
    fn read_env(&self, key: &str) -> Option<String> {
        self.env.get(key).cloned()
    }

    /// Checks simulated file set.
    ///
    /// # Arguments
    /// * `path` - File path.
    ///
    /// # Returns
    /// `true` if in `self.files`.
    fn is_file(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    /// Checks simulated directory set.
    ///
    /// # Arguments
    /// * `path` - Directory path.
    ///
    /// # Returns
    /// `true` if in `self.dirs`.
    fn is_dir(&self, path: &Path) -> bool {
        self.dirs.contains(path)
    }

    /// Looks up `exe_name` in `self.path_bins`.
    ///
    /// # Arguments
    /// * `exe_name` - Executable stem.
    ///
    /// # Returns
    /// Simulated path if present.
    fn find_on_path(&self, exe_name: &str) -> Option<PathBuf> {
        self.path_bins.get(exe_name).cloned()
    }

    /// Checks whether `clang_bin` is in `self.wasm_capable_clangs`.
    ///
    /// # Arguments
    /// * `clang_bin` - Path to `clang`.
    /// * `_triple` - Target triple.
    ///
    /// # Returns
    /// `true` if registered.
    fn probe_clang_wasm_target(&self, clang_bin: &Path, _triple: &str) -> bool {
        self.wasm_capable_clangs.contains(clang_bin)
    }

    /// Simulates `wasm-opt` execution.
    ///
    /// # Arguments
    /// * `wasm_opt_bin` - Path to `wasm-opt`.
    /// * `_args` - Arguments.
    ///
    /// # Returns
    /// `Ok(())` unless `self.fail_wasm_opt` is `true`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmOptFailed`] when `self.fail_wasm_opt` is set.
    fn run_wasm_opt(&self, wasm_opt_bin: &Path, _args: &[String]) -> RookResult<()> {
        if self.fail_wasm_opt {
            Err(RookError::WasmOptFailed {
                binary: wasm_opt_bin.to_path_buf(),
                exit_code: 1,
                stderr: "simulated wasm-opt error".to_owned(),
            })
        } else {
            Ok(())
        }
    }
}

/// Verifies `resolve_wasm_toolchain` across `wasi-sdk`, `SystemClangWasm`, `PureRustDirectEmitter`, `E0901`, and `E0902`.
#[test]
#[allow(clippy::too_many_lines)]
fn wasm_toolchain_discovery_and_link_args_cover_all_branches() -> RookResult<()> {
    let mut probe = FakeWasmProbe::default();
    ensure(
        resolve_wasm_toolchain("wasm32-unknown-unknown", true, &probe)?
            == ResolvedWasmToolchain::PureRustDirectEmitter
            && matches!(
                resolve_wasm_toolchain("wasm32-unknown-unknown", false, &probe),
                Err(RookError::WasmToolchainNotFound { .. })
            )
            && matches!(
                resolve_wasm_toolchain("wasm32-wasip1", true, &probe),
                Err(RookError::WasmToolchainNotFound { .. })
            ),
        "fallback vs E0901 when empty",
    )?;

    // Incomplete and complete ROOK_WASI_SDK (including .exe binary discovery)
    probe
        .env
        .insert("ROOK_WASI_SDK".to_owned(), "/sdk".to_owned());
    ensure(
        matches!(
            resolve_wasm_toolchain("wasm32-wasip1", false, &probe),
            Err(RookError::WasiSdkIncomplete { .. })
        ),
        "missing bin/clang returns E0902",
    )?;
    probe.files.insert(PathBuf::from("/sdk/bin/clang.exe"));
    ensure(
        matches!(
            resolve_wasm_toolchain("wasm32-wasip1", false, &probe),
            Err(RookError::WasiSdkIncomplete { .. })
        ),
        "missing share/wasi-sysroot returns E0902",
    )?;
    probe.dirs.insert(PathBuf::from("/sdk/share/wasi-sysroot"));
    probe.files.insert(PathBuf::from("/sdk/bin/wasm-ld"));
    let sdk_tc = resolve_wasm_toolchain("wasm32-wasip1", false, &probe)?;
    ensure(
        matches!(sdk_tc, ResolvedWasmToolchain::WasiSdk { .. }),
        "resolved WasiSdk",
    )?;

    // SystemClangWasm: PATH clang lacking wasm target, missing wasm-ld continue, and with/without WASI sysroot
    probe.env.clear();
    probe.files.insert(PathBuf::from("/usr/bin/apple_clang"));
    probe
        .path_bins
        .insert("clang".to_owned(), PathBuf::from("/usr/bin/apple_clang"));
    probe
        .env
        .insert("ROOK_CLANG".to_owned(), "/llvm/bin/clang".to_owned());
    probe.files.insert(PathBuf::from("/llvm/bin/clang"));
    probe
        .wasm_capable_clangs
        .insert(PathBuf::from("/llvm/bin/clang"));
    ensure(
        resolve_wasm_toolchain("wasm32-unknown-unknown", true, &probe)?
            == ResolvedWasmToolchain::PureRustDirectEmitter,
        "missing wasm-ld skips candidate and falls back",
    )?;
    probe
        .path_bins
        .insert("wasm-ld".to_owned(), PathBuf::from("/usr/bin/wasm-ld"));
    ensure(
        matches!(
            resolve_wasm_toolchain("wasm32-wasip1", false, &probe),
            Err(RookError::WasiSdkIncomplete { .. })
        ),
        "WASI without sysroot returns E0902",
    )?;
    let free_tc = resolve_wasm_toolchain("wasm32-unknown-unknown", false, &probe)?;
    ensure(
        matches!(free_tc, ResolvedWasmToolchain::SystemClangWasm { .. }),
        "freestanding SystemClangWasm without sysroot succeeds",
    )?;
    probe
        .env
        .insert("ROOK_WASI_SYSROOT".to_owned(), "/sysroot".to_owned());
    probe.dirs.insert(PathBuf::from("/sysroot"));
    let sys_wasi = resolve_wasm_toolchain("wasm32-wasip1", false, &probe)?;

    let cmd_args = build_wasm_clang_link_args(
        "wasm32-wasip1",
        &sdk_tc,
        WasmExecModel::WasiCommand,
        OptLevel::O3,
    );
    let reac_args = build_wasm_clang_link_args(
        "wasm32-wasip1",
        &sys_wasi,
        WasmExecModel::WasiReactor,
        OptLevel::O0,
    );
    let free_args = build_wasm_clang_link_args(
        "wasm32-unknown-unknown",
        &free_tc,
        WasmExecModel::FreestandingNoEntry {
            import_memory: true,
        },
        OptLevel::O2,
    );
    let free_no_imp = build_wasm_clang_link_args(
        "wasm32-unknown-unknown",
        &ResolvedWasmToolchain::PureRustDirectEmitter,
        WasmExecModel::FreestandingNoEntry {
            import_memory: false,
        },
        OptLevel::O0,
    );
    ensure(
        cmd_args.iter().any(|a| a == "-Wl,--lto-O3")
            && reac_args.iter().any(|a| a == "-mexec-model=reactor")
            && free_args.iter().any(|a| a == "-Wl,--import-memory")
            && !free_no_imp.iter().any(|a| a == "-Wl,--import-memory")
            && matches!(
                wasm_linker_failed_err(Path::new("wasm-ld"), 1, " undef "),
                RookError::WasmLinkerFailed { exit_code: 1, .. }
            ),
        "build_wasm_clang_link_args and E0903 helper",
    )
}

/// Verifies `WasmOptProfile`, `build_wasm_opt_args`, `run_wasm_opt_pass`, and `OsWasmProbe` live execution.
#[test]
#[allow(clippy::too_many_lines)]
fn wasm_opt_superoptimizer_and_os_probe_cover_all_branches() -> RookResult<()> {
    ensure(
        WasmOptConfig::default() == WasmOptConfig::AutoIfAvailable
            && WasmOptProfile::default() == WasmOptProfile::SpeedO3
            && WasmOptProfile::parse_cli_mode("none")?.0 == WasmOptConfig::Disabled
            && WasmOptProfile::parse_cli_mode("off")?.0 == WasmOptConfig::Disabled
            && WasmOptProfile::AggressiveO4.as_flag() == "-O4"
            && WasmOptProfile::parse_cli_mode("auto")?.0 == WasmOptConfig::AutoIfAvailable
            && WasmOptProfile::parse_cli_mode("O3")?.1 == WasmOptProfile::SpeedO3
            && WasmOptProfile::parse_cli_mode("O4")?.1 == WasmOptProfile::AggressiveO4
            && WasmOptProfile::parse_cli_mode("Oz")?.1 == WasmOptProfile::SizeOz
            && WasmOptProfile::parse_cli_mode("bad").is_err(),
        "WasmOptProfile CLI parsing",
    )?;
    for tier in [
        SimdIsaTier::WasmMvpScalar,
        SimdIsaTier::WasmSimd128,
        SimdIsaTier::WasmRelaxedSimd128,
        SimdIsaTier::WasmThreadsSimd128,
    ] {
        let args = build_wasm_opt_args(
            WasmOptProfile::SizeOz,
            tier,
            Path::new("in.wasm"),
            Path::new("out.wasm"),
        );
        ensure(args.first().is_some_and(|a| a == "-Oz"), "wasm-opt flag")?;
    }

    let mut probe = FakeWasmProbe::default();
    let p = Path::new("k.wasm");
    ensure(
        !run_wasm_opt_pass(
            &WasmOptConfig::Disabled,
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )? && !run_wasm_opt_pass(
            &WasmOptConfig::AutoIfAvailable,
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )? && run_wasm_opt_pass(
            &WasmOptConfig::Required(PathBuf::from("/missing/wasm-opt")),
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )
        .is_err(),
        "Disabled, Auto missing, and Required missing",
    )?;
    probe
        .path_bins
        .insert("wasm-opt".to_owned(), PathBuf::from("/bin/wasm-opt"));
    ensure(
        run_wasm_opt_pass(
            &WasmOptConfig::AutoIfAvailable,
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )? && run_wasm_opt_pass(
            &WasmOptConfig::Required(PathBuf::from("wasm-opt")),
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )?,
        "Auto and Required via PATH",
    )?;
    probe
        .env
        .insert("ROOK_WASM_OPT".to_owned(), "/env/wasm-opt".to_owned());
    probe.files.insert(PathBuf::from("/env/wasm-opt"));
    ensure(
        run_wasm_opt_pass(
            &WasmOptConfig::Required(PathBuf::from("wasm-opt")),
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )? && run_wasm_opt_pass(
            &WasmOptConfig::Required(PathBuf::from("/env/wasm-opt")),
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )?,
        "Required via ROOK_WASM_OPT and explicit file",
    )?;
    probe.fail_wasm_opt = true;
    ensure(
        matches!(
            run_wasm_opt_pass(
                &WasmOptConfig::AutoIfAvailable,
                WasmOptProfile::SpeedO3,
                SimdIsaTier::WasmSimd128,
                p,
                &probe,
            ),
            Err(RookError::WasmOptFailed { .. })
        ),
        "wasm-opt failure maps to E0904",
    )?;

    // Exercise real OsWasmProbe methods deterministically across Linux, macOS, and Windows MSVC
    // without relying on optional host-installed Binaryen `wasm-opt`.
    let os_probe = OsWasmProbe;
    let tmp = std::env::temp_dir().join(format!("rook_wasm_opt_test_{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let wasm_file = tmp.join("kern.wasm");
    let kern = emit_shared_memory_simd_kernel_wasm(
        "k",
        ElementalKernelOp::Fma,
        MlirElemTy::F64,
        1,
        false,
    )?;
    std::fs::write(&wasm_file, kern.encode_binary())?;
    let fake_direct_exe = tmp.join("rook_fake_direct_tool");
    std::fs::write(&fake_direct_exe, b"bin")?;
    let fake_win_exe = tmp.join("rook_fake_win_tool.exe");
    std::fs::write(&fake_win_exe, b"exe")?;
    let _ = os_probe.read_env("PATH");
    let _ = os_probe.find_on_path("rustc");
    let _ = os_probe.find_on_path("rook_nonexistent_binary_xyz");
    let _ = os_probe.probe_clang_wasm_target(Path::new("rustc"), "wasm32-wasip1");
    let _ = os_probe.probe_clang_wasm_target(Path::new("/nonexistent_clang_xyz"), "wasm32-wasip1");
    os_probe.run_wasm_opt(Path::new("rustc"), &["--version".to_owned()])?;
    let bad_exit = os_probe.run_wasm_opt(
        Path::new("rustc"),
        &["--rook-invalid-wasm-opt-flag".to_owned()],
    );
    ensure(
        find_exe_in_dirs("rook_fake_direct_tool", std::slice::from_ref(&tmp))
            == Some(fake_direct_exe.clone())
            && find_exe_in_dirs("rook_fake_win_tool", std::slice::from_ref(&tmp))
                == Some(fake_win_exe.clone())
            && os_probe.is_file(&wasm_file)
            && os_probe.is_dir(&tmp)
            && os_probe
                .run_wasm_opt(Path::new("/nonexistent_wasm_opt_xyz"), &[])
                .is_err()
            && matches!(bad_exit, Err(RookError::WasmOptFailed { exit_code, .. }) if exit_code != 0),
        "OsWasmProbe filesystem, direct & .exe lookup, spawn-error, exit-0, & non-zero exit checks",
    )?;
    let _ = std::fs::remove_file(&fake_direct_exe);
    let _ = std::fs::remove_file(&fake_win_exe);
    let _ = std::fs::remove_file(&wasm_file);
    let _ = std::fs::remove_dir(&tmp);
    Ok(())
}

/// Capturing [`LlvmToolDriver`] recording the `.ll` passed to `compile_ir_and_link_executable`.
struct CapturingWasiDriver;

impl LlvmToolDriver for CapturingWasiDriver {
    /// Unused assembly hook.
    ///
    /// # Arguments
    /// * `_llvm_ir` - IR text.
    /// * `_opt` - Opt level.
    ///
    /// # Returns
    /// Empty string.
    ///
    /// # Errors
    /// Never fails.
    fn ir_to_assembly(&self, _llvm_ir: &str, _opt: OptLevel) -> RookResult<String> {
        Ok(String::new())
    }

    /// Unused object hook.
    ///
    /// # Arguments
    /// * `_llvm_ir` - IR text.
    /// * `_opt` - Opt level.
    /// * `_out_obj` - Object path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn ir_to_object(&self, _llvm_ir: &str, _opt: OptLevel, _out_obj: &Path) -> RookResult<()> {
        Ok(())
    }

    /// Unused link hook.
    ///
    /// # Arguments
    /// * `_obj_path` - Object path.
    /// * `_c_stub` - C stub.
    /// * `_opt` - Opt level.
    /// * `_out_bin` - Out binary.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn link_executable(
        &self,
        _obj_path: &Path,
        _c_stub: &str,
        _opt: OptLevel,
        _out_bin: &Path,
    ) -> RookResult<()> {
        Ok(())
    }

    /// Writes `llvm_ir` directly to `out_bin` so tests can inspect the fused WASI `.ll`.
    ///
    /// # Arguments
    /// * `llvm_ir` - Fused LLVM IR text.
    /// * `_c_stub` - Empty C stub.
    /// * `_opt` - Opt level.
    /// * `out_bin` - Destination path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Propagates filesystem write errors.
    fn compile_ir_and_link_executable(
        &self,
        llvm_ir: &str,
        _c_stub: &str,
        _opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        std::fs::write(out_bin, llvm_ir)?;
        Ok(())
    }
}

/// Verifies `LinkerStripPolicy::WasmLdGcStrip` and `build_wasi_standalone_driver_ll` (`Bits32` & `Bits64`).
#[test]
fn wasi_linker_strip_policy_and_standalone_driver_ir_cover_all_branches() -> RookResult<()> {
    let pol = LinkerStripPolicy::for_target_triple("wasm32-wasip1");
    ensure(
        pol == LinkerStripPolicy::WasmLdGcStrip
            && LinkerStripPolicy::for_target_triple("wasm64-unknown-unknown")
                == LinkerStripPolicy::WasmLdGcStrip
            && pol.dead_strip_flags(OptLevel::O3).contains(&"-Wl,--lto-O3")
            && pol.section_split_flags(OptLevel::O2) == ["-ffunction-sections", "-fdata-sections"]
            && pol.libm_flags().is_empty(),
        "WasmLdGcStrip flags",
    )?;

    let ir32 = build_wasi_standalone_driver_ll(
        "define i32 @rook_fn_sq(i32 %x) {\n  ret i32 %x\n}\n",
        b"ROOKAOT\x02",
        PointerWidth::Bits32,
        None,
    );
    let ir64 = build_wasi_standalone_driver_ll(
        "define i32 @rook_fn_sq(i32 %x) {\n  ret i32 %x\n}\n",
        b"ROOKAOT\x02",
        PointerWidth::Bits64,
        Some(Path::new("/wasi/lib")),
    );
    ensure(
        ir32.contains(
            "declare i32 @rook_driver_exec_bundle_with_kernels_c(ptr, i32, ptr, i32, i32, ptr)",
        ) && ir64.contains("; rook-link-dir: /wasi/lib")
            && ir64.contains(
                "declare i32 @rook_driver_exec_bundle_with_kernels_c(ptr, i64, ptr, i64, i32, ptr)",
            ),
        "32-bit vs 64-bit WASI standalone driver LLVM IR",
    )?;

    let tmp = std::env::temp_dir().join(format!("rook_wasi_aot_{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let fake_drv = tmp.join("rook");
    let fake_wasm_rt = tmp.join("rook_wasm.wasm");
    let out_ll = tmp.join("out.wasm");
    std::fs::write(&fake_drv, b"drv")?;
    std::fs::write(&fake_wasm_rt, b"wasm")?;
    ensure(
        locate_driver_shared_lib_dir(Some(&fake_drv), LinkerStripPolicy::WasmLdGcStrip)
            == Some(tmp.clone()),
        "locate_driver_shared_lib_dir finds rook_wasm.wasm",
    )?;
    let ctx = CodegenContext::new(TargetConfig::wasm32_wasip1(), OptLevel::O3)?;
    let drv = CapturingWasiDriver;
    let aot = AotCompiler::new(&ctx, &drv);
    let mlir = MlirModule {
        target_triple: "wasm32-wasip1".to_owned(),
        funcs: vec![MlirFunc {
            sym_name: "id".to_owned(),
            params: vec![(MlirVal(1), MlirType::I32)],
            ret_ty: MlirType::I32,
            body: MlirBlock {
                insts: vec![MlirInst {
                    result: None,
                    op: MlirOp::FuncReturn { value: MlirVal(1) },
                    loc: None,
                }],
            },
            next_val: 2,
        }],
    };
    aot.emit_standalone_executable(&mlir, &out_ll, b"ROOKAOT\x02", Some(&fake_drv))?;
    let emitted = std::fs::read_to_string(&out_ll)?;
    let _ = std::fs::remove_file(&fake_drv);
    let _ = std::fs::remove_file(&fake_wasm_rt);
    let _ = std::fs::remove_file(&out_ll);
    let _ = std::fs::remove_dir(&tmp);
    ensure(
        emitted.contains("@rook_driver_exec_bundle_with_kernels_c(ptr @ROOK_BUNDLE, i32 8"),
        "AotCompiler::emit_standalone_executable routes WasmLdGcStrip through 32-bit WASI IR",
    )
}
