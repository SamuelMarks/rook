// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `ULEB128`/`SLEB128` codecs, WebAssembly opcode/WAT formatting, and `.wasm` stack/module validator tests.

use rook_codegen::{
    TypedWasmModule, WASM_MAGIC, WASM_VERSION, WasmDataSegment, WasmDefinedFunc, WasmExport,
    WasmExportKind, WasmFuncType, WasmGlobal, WasmImport, WasmImportKind, WasmInstr,
    WasmMemoryLimits, WasmModule, WasmValType, decode_sleb128_i32, decode_sleb128_i64,
    decode_uleb128_u32, decode_uleb128_u64, encode_sleb128_i32, encode_sleb128_i64,
    encode_uleb128_u32, encode_uleb128_u64, format_instr_wat, validate_wasm_binary_header,
    validate_wasm_module,
};
use rook_error::{RookResult, ensure};

/// Validates a single `(i32) -> (i32)` [`WasmModule`] function with `body` and optional linear memory.
///
/// # Arguments
/// * `body` - Instruction body to validate.
/// * `has_mem` - Whether to attach a 1-page linear memory.
///
/// # Returns
/// `Ok(())` when `validate_wasm_module` accepts `body`.
///
/// # Errors
/// Propagates [`rook_error::RookError::WasmModuleInvalid`] on invalid stacks or indices.
fn validate_single_i32_fn(body: Vec<WasmInstr>, has_mem: bool) -> RookResult<()> {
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
}

/// Verifies `ULEB128` and `SLEB128` round-trip encoding and every overflow/EOF error branch.
///
/// # Returns
/// `Ok(())` when all LEB128 round-trip and error assertions hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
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

/// Builds the scalar, `i64`, and bulk-memory instruction prefix for `wasm_scalar_memory_and_control_opcodes_validate_and_encode`.
///
/// # Returns
/// Prefix vector of [`WasmInstr`].
fn build_scalar_and_memory_op_body() -> Vec<WasmInstr> {
    let mut body = vec![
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
    ];
    body.extend(build_control_and_float_op_tail());
    body
}

/// Builds the `If`/`Else`/`Select`/`Block`/`BrIf`/`Br` and `f64` rounding tail instructions.
///
/// # Returns
/// Tail vector of [`WasmInstr`].
fn build_control_and_float_op_tail() -> Vec<WasmInstr> {
    vec![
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
    ]
}

/// Verifies binary encoding, `.wat` formatting, and stack validation across scalar, memory, and control opcodes.
///
/// # Returns
/// `Ok(())` when all scalar/memory/control opcodes validate, encode, and print WAT cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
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
    for (name, kind) in [
        ("mem", WasmExportKind::Memory),
        ("g0", WasmExportKind::Global),
        ("f0", WasmExportKind::Func),
    ] {
        m.exports.push(WasmExport {
            name: name.to_owned(),
            kind,
            index: 0,
        });
    }
    m.funcs.push(WasmDefinedFunc {
        debug_name: "all_scalar".to_owned(),
        type_idx: t0,
        locals: vec![WasmValType::I32],
        body: build_scalar_and_memory_op_body(),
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
///
/// # Returns
/// `Ok(())` when all `SIMD128` and `Relaxed-SIMD` opcodes validate and encode.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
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

/// Verifies malformed `.wasm` binary headers and invalid control-flow / operand stack errors (`E0905`).
///
/// # Returns
/// `Ok(())` when every malformed header and invalid control/stack body is rejected.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn wasm_validator_rejects_malformed_headers_and_control_stacks() -> RookResult<()> {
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

    ensure(
        validate_single_i32_fn(Vec::new(), true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::F64Const(1.0)], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::I32Add], true).is_err()
            && validate_single_i32_fn(
                vec![
                    WasmInstr::I32Const(1),
                    WasmInstr::F64Const(2.0),
                    WasmInstr::I32Add,
                ],
                true,
            )
            .is_err()
            && validate_single_i32_fn(vec![WasmInstr::If(None), WasmInstr::End], true).is_err()
            && validate_single_i32_fn(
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
            && validate_single_i32_fn(
                vec![WasmInstr::Block(Some(WasmValType::I32)), WasmInstr::End],
                true,
            )
            .is_err()
            && validate_single_i32_fn(
                vec![WasmInstr::Block(None), WasmInstr::BrIf(0), WasmInstr::End],
                true,
            )
            .is_err()
            && validate_single_i32_fn(
                vec![
                    WasmInstr::Block(Some(WasmValType::I32)),
                    WasmInstr::F64Const(1.0),
                    WasmInstr::Br(0),
                    WasmInstr::End,
                ],
                true,
            )
            .is_err()
            && validate_single_i32_fn(vec![WasmInstr::Return], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::Call(0)], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::I32Const(42), WasmInstr::Br(0)], true)
                .is_ok()
            && validate_single_i32_fn(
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
            .is_ok(),
        "control-flow and polymorphic return/br stack cases",
    )
}

/// Verifies invalid memory, local/global index, `Select`, and `SIMD128` lane-index rejections (`E0905`).
///
/// # Returns
/// `Ok(())` when every invalid local/global/memory/lane instruction is rejected.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn wasm_validator_rejects_invalid_locals_globals_and_simd_lanes() -> RookResult<()> {
    ensure(
        validate_single_i32_fn(vec![WasmInstr::F64Const(1.0), WasmInstr::LocalSet(0)], true)
            .is_err()
            && validate_single_i32_fn(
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
            && validate_single_i32_fn(vec![WasmInstr::Else], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::End], true).is_err()
            && validate_single_i32_fn(
                vec![
                    WasmInstr::I32Const(1),
                    WasmInstr::If(Some(WasmValType::I32)),
                    WasmInstr::I32Const(2),
                    WasmInstr::End,
                ],
                true,
            )
            .is_err()
            && validate_single_i32_fn(vec![WasmInstr::Block(None), WasmInstr::I32Const(1)], true)
                .is_err()
            && validate_single_i32_fn(vec![WasmInstr::Br(5)], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::Call(9)], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::Drop], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::Select], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::I32Const(1), WasmInstr::Select], true)
                .is_err()
            && validate_single_i32_fn(
                vec![
                    WasmInstr::I32Const(1),
                    WasmInstr::F64Const(1.0),
                    WasmInstr::I32Const(1),
                    WasmInstr::Select,
                ],
                true,
            )
            .is_err()
            && validate_single_i32_fn(vec![WasmInstr::LocalGet(9)], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::I32Const(1), WasmInstr::LocalSet(9)], true)
                .is_err()
            && validate_single_i32_fn(vec![WasmInstr::GlobalGet(9)], true).is_err()
            && validate_single_i32_fn(vec![WasmInstr::I32Const(1), WasmInstr::GlobalSet(9)], true)
                .is_err()
            && validate_single_i32_fn(vec![WasmInstr::I32Const(1), WasmInstr::GlobalSet(0)], true)
                .is_err()
            && validate_single_i32_fn(
                vec![
                    WasmInstr::F64Const(1.0),
                    WasmInstr::F64x2Splat,
                    WasmInstr::F64x2ExtractLane(2),
                    WasmInstr::I32TruncSatF64S,
                ],
                true,
            )
            .is_err()
            && validate_single_i32_fn(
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
        "function-body validator rejects invalid locals, globals, select, and lane indices",
    )
}

/// Verifies imported-memory limits, mutable global type mismatches, and unreachable polymorphic void blocks.
///
/// # Returns
/// `Ok(())` when memory/global errors reject and unreachable polymorphic stacks validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn wasm_validator_rejects_bad_memories_globals_and_unreachable_void() -> RookResult<()> {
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
    )
}

/// Verifies module-level structural errors (shared memory without max, multiple memories, bad type/export indices, `ReturnCall` mismatch).
///
/// # Returns
/// `Ok(())` when every invalid module structure returns `E0905`.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn wasm_validator_rejects_out_of_bounds_types_exports_and_return_call() -> RookResult<()> {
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
