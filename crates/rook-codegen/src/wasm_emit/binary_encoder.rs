// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! W3C WebAssembly 2.0 binary section and opcode encoder (`rook-codegen::wasm_emit::binary_encoder`).

use super::{
    WASM_MAGIC, WASM_VERSION, WasmExportKind, WasmImportKind, WasmInstr, WasmMemoryLimits,
    WasmModule, WasmValType, encode_sleb128_i32, encode_sleb128_i64, encode_uleb128_u32,
};

/// Appends a length-prefixed UTF-8 name vector to `out`.
///
/// # Arguments
/// * `s` - UTF-8 string.
/// * `out` - Destination binary buffer.
fn encode_wasm_name(s: &str, out: &mut Vec<u8>) {
    encode_uleb128_u32(u32::try_from(s.len()).unwrap_or(0), out);
    out.extend_from_slice(s.as_bytes());
}

/// Appends a non-empty WebAssembly section `(section_id, uleb_len, payload)` to `out`.
///
/// # Arguments
/// * `section_id` - W3C section ID (`0..=11`).
/// * `payload` - Encoded section payload bytes.
/// * `out` - Destination `.wasm` buffer.
fn append_section(section_id: u8, payload: &[u8], out: &mut Vec<u8>) {
    out.push(section_id);
    encode_uleb128_u32(u32::try_from(payload.len()).unwrap_or(0), out);
    out.extend_from_slice(payload);
}

/// Encodes [`WasmMemoryLimits`] into `out`.
///
/// # Arguments
/// * `lim` - Memory limits.
/// * `out` - Destination buffer.
fn encode_limits(lim: WasmMemoryLimits, out: &mut Vec<u8>) {
    match (lim.max_pages, lim.shared) {
        (None, _) => {
            out.push(0x00);
            encode_uleb128_u32(lim.min_pages, out);
        }
        (Some(max_p), false) => {
            out.push(0x01);
            encode_uleb128_u32(lim.min_pages, out);
            encode_uleb128_u32(max_p, out);
        }
        (Some(max_p), true) => {
            out.push(0x03);
            encode_uleb128_u32(lim.min_pages, out);
            encode_uleb128_u32(max_p, out);
        }
    }
}

/// Encodes a complete [`WasmModule`] into W3C WebAssembly binary bytes (`\0asm\x01\0\0\0`).
///
/// # Arguments
/// * `module` - [`WasmModule`] to serialize.
///
/// # Returns
/// Serialized `.wasm` bytes.
#[must_use]
pub fn encode_wasm_module(module: &WasmModule) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(&WASM_MAGIC);
    out.extend_from_slice(&WASM_VERSION);

    encode_declaration_sections(module, &mut out);
    encode_code_and_data_sections(module, &mut out);

    if module.emit_name_section {
        encode_custom_name_section(module, &mut out);
    }

    out
}

/// Encodes WebAssembly Type (`1`), Import (`2`), Function (`3`), Memory (`5`), Global (`6`), and Export (`7`) sections.
///
/// # Arguments
/// * `module` - Source [`WasmModule`].
/// * `out` - Destination `.wasm` buffer.
fn encode_declaration_sections(module: &WasmModule, out: &mut Vec<u8>) {
    if !module.types.is_empty() {
        let mut sec = Vec::new();
        encode_uleb128_u32(u32::try_from(module.types.len()).unwrap_or(0), &mut sec);
        for sig in &module.types {
            sec.push(0x60);
            encode_uleb128_u32(u32::try_from(sig.params.len()).unwrap_or(0), &mut sec);
            for &pty in &sig.params {
                sec.push(pty.binary_byte());
            }
            encode_uleb128_u32(u32::try_from(sig.results.len()).unwrap_or(0), &mut sec);
            for &rty in &sig.results {
                sec.push(rty.binary_byte());
            }
        }
        append_section(1, &sec, out);
    }

    if !module.imports.is_empty() {
        let mut sec = Vec::new();
        encode_uleb128_u32(u32::try_from(module.imports.len()).unwrap_or(0), &mut sec);
        for imp in &module.imports {
            encode_wasm_name(&imp.module, &mut sec);
            encode_wasm_name(&imp.name, &mut sec);
            match imp.kind {
                WasmImportKind::Func(tidx) => {
                    sec.push(0x00);
                    encode_uleb128_u32(tidx, &mut sec);
                }
                WasmImportKind::Memory(lim) => {
                    sec.push(0x02);
                    encode_limits(lim, &mut sec);
                }
            }
        }
        append_section(2, &sec, out);
    }

    if !module.funcs.is_empty() {
        let mut sec = Vec::new();
        encode_uleb128_u32(u32::try_from(module.funcs.len()).unwrap_or(0), &mut sec);
        for f in &module.funcs {
            encode_uleb128_u32(f.type_idx, &mut sec);
        }
        append_section(3, &sec, out);
    }

    if let Some(lim) = module.memory {
        let mut sec = Vec::new();
        encode_uleb128_u32(1, &mut sec);
        encode_limits(lim, &mut sec);
        append_section(5, &sec, out);
    }

    if !module.globals.is_empty() {
        let mut sec = Vec::new();
        encode_uleb128_u32(u32::try_from(module.globals.len()).unwrap_or(0), &mut sec);
        for g in &module.globals {
            sec.push(g.val_type.binary_byte());
            sec.push(u8::from(g.mutable));
            if g.val_type == WasmValType::I64 {
                sec.push(0x42);
                encode_sleb128_i64(i64::from(g.init_i32), &mut sec);
            } else {
                sec.push(0x41);
                encode_sleb128_i32(g.init_i32, &mut sec);
            }
            sec.push(0x0B);
        }
        append_section(6, &sec, out);
    }

    if !module.exports.is_empty() {
        let mut sec = Vec::new();
        encode_uleb128_u32(u32::try_from(module.exports.len()).unwrap_or(0), &mut sec);
        for exp in &module.exports {
            encode_wasm_name(&exp.name, &mut sec);
            sec.push(match exp.kind {
                WasmExportKind::Func => 0x00,
                WasmExportKind::Memory => 0x02,
                WasmExportKind::Global => 0x03,
            });
            encode_uleb128_u32(exp.index, &mut sec);
        }
        append_section(7, &sec, out);
    }
}

/// Encodes WebAssembly Code (`10`) and Data (`11`) sections.
///
/// # Arguments
/// * `module` - Source [`WasmModule`].
/// * `out` - Destination `.wasm` buffer.
fn encode_code_and_data_sections(module: &WasmModule, out: &mut Vec<u8>) {
    if !module.funcs.is_empty() {
        let mut sec = Vec::new();
        encode_uleb128_u32(u32::try_from(module.funcs.len()).unwrap_or(0), &mut sec);
        for f in &module.funcs {
            let mut body_bytes = Vec::new();
            encode_uleb128_u32(u32::try_from(f.locals.len()).unwrap_or(0), &mut body_bytes);
            for &lty in &f.locals {
                encode_uleb128_u32(1, &mut body_bytes);
                body_bytes.push(lty.binary_byte());
            }
            for &instr in &f.body {
                encode_instr(instr, &mut body_bytes);
            }
            body_bytes.push(0x0B);
            encode_uleb128_u32(u32::try_from(body_bytes.len()).unwrap_or(0), &mut sec);
            sec.extend_from_slice(&body_bytes);
        }
        append_section(10, &sec, out);
    }

    if !module.data_segments.is_empty() {
        let mut sec = Vec::new();
        encode_uleb128_u32(
            u32::try_from(module.data_segments.len()).unwrap_or(0),
            &mut sec,
        );
        for seg in &module.data_segments {
            sec.push(0x00);
            sec.push(0x41);
            encode_sleb128_i32(seg.offset.cast_signed(), &mut sec);
            sec.push(0x0B);
            encode_uleb128_u32(u32::try_from(seg.bytes.len()).unwrap_or(0), &mut sec);
            sec.extend_from_slice(&seg.bytes);
        }
        append_section(11, &sec, out);
    }
}

/// Appends the W3C custom `"name"` section (`section 0`) carrying module and function names.
///
/// # Arguments
/// * `module` - Source [`WasmModule`].
/// * `out` - Destination `.wasm` buffer.
fn encode_custom_name_section(module: &WasmModule, out: &mut Vec<u8>) {
    let mut sec = Vec::new();
    encode_wasm_name("name", &mut sec);
    if let Some(mname) = &module.module_name {
        let mut sub0 = Vec::new();
        encode_wasm_name(mname, &mut sub0);
        sec.push(0x00);
        encode_uleb128_u32(u32::try_from(sub0.len()).unwrap_or(0), &mut sec);
        sec.extend_from_slice(&sub0);
    }
    let imp_base = module.imported_func_count();
    let mut sub1 = Vec::new();
    encode_uleb128_u32(u32::try_from(module.funcs.len()).unwrap_or(0), &mut sub1);
    for (idx, f) in module.funcs.iter().enumerate() {
        let fn_idx = imp_base.saturating_add(u32::try_from(idx).unwrap_or(0));
        encode_uleb128_u32(fn_idx, &mut sub1);
        encode_wasm_name(&f.debug_name, &mut sub1);
    }
    sec.push(0x01);
    encode_uleb128_u32(u32::try_from(sub1.len()).unwrap_or(0), &mut sec);
    sec.extend_from_slice(&sub1);
    append_section(0, &sec, out);
}

/// Encodes a single-byte opcode followed by one `ULEB128` `u32` immediate.
///
/// # Arguments
/// * `opcode` - Primary opcode byte.
/// * `imm` - Unsigned 32-bit immediate index/depth.
/// * `out` - Destination buffer.
fn encode_u32_op(opcode: u8, imm: u32, out: &mut Vec<u8>) {
    out.push(opcode);
    encode_uleb128_u32(imm, out);
}

/// Encodes a single-byte memory opcode followed by `(align, offset)` `memarg` `ULEB128`s.
///
/// # Arguments
/// * `opcode` - Primary load/store opcode byte.
/// * `align` - Log2 alignment.
/// * `offset` - Static byte offset.
/// * `out` - Destination buffer.
fn encode_memarg(opcode: u8, align: u32, offset: u32, out: &mut Vec<u8>) {
    out.push(opcode);
    encode_uleb128_u32(align, out);
    encode_uleb128_u32(offset, out);
}

/// Encodes a `0xFD`-prefixed `SIMD128` / `Relaxed-SIMD` opcode.
///
/// # Arguments
/// * `sub_opcode` - `ULEB128` `0xFD` sub-opcode.
/// * `out` - Destination buffer.
fn encode_simd_op(sub_opcode: u32, out: &mut Vec<u8>) {
    out.push(0xFD);
    encode_uleb128_u32(sub_opcode, out);
}

/// Encodes a `0xFD`-prefixed `SIMD128` load/store opcode followed by `(align, offset)` `ULEB128`s.
///
/// # Arguments
/// * `sub_opcode` - `0xFD` sub-opcode (`0` for `v128.load`, `11` for `v128.store`).
/// * `align` - Log2 alignment.
/// * `offset` - Static byte offset.
/// * `out` - Destination buffer.
fn encode_simd_memarg(sub_opcode: u32, align: u32, offset: u32, out: &mut Vec<u8>) {
    encode_simd_op(sub_opcode, out);
    encode_uleb128_u32(align, out);
    encode_uleb128_u32(offset, out);
}

/// Encodes a `0xFD`-prefixed lane instruction followed by its 1-byte lane index.
///
/// # Arguments
/// * `sub_opcode` - `0xFD` sub-opcode (`33` or `34`).
/// * `lane` - Lane index byte.
/// * `out` - Destination buffer.
fn encode_simd_lane(sub_opcode: u32, lane: u8, out: &mut Vec<u8>) {
    encode_simd_op(sub_opcode, out);
    out.push(lane);
}

/// Encodes an `i32.const` (`0x41`) instruction into `out`.
///
/// # Arguments
/// * `val` - Signed 32-bit immediate value.
/// * `out` - Destination buffer.
fn encode_i32_const(val: i32, out: &mut Vec<u8>) {
    out.push(0x41);
    encode_sleb128_i32(val, out);
}

/// Encodes an `i64.const` (`0x42`) instruction into `out`.
///
/// # Arguments
/// * `val` - Signed 64-bit immediate value.
/// * `out` - Destination buffer.
fn encode_i64_const(val: i64, out: &mut Vec<u8>) {
    out.push(0x42);
    encode_sleb128_i64(val, out);
}

/// Encodes an `f64.const` (`0x44`) IEEE-754 little-endian instruction into `out`.
///
/// # Arguments
/// * `val` - 64-bit floating-point immediate value.
/// * `out` - Destination buffer.
fn encode_f64_const(val: f64, out: &mut Vec<u8>) {
    out.push(0x44);
    out.extend_from_slice(&val.to_le_bytes());
}

/// Maps an optional block result type to its binary `blocktype` byte (`0x40` for empty).
///
/// # Arguments
/// * `opt` - Optional result [`WasmValType`].
///
/// # Returns
/// Binary `blocktype` byte.
fn block_type_byte(opt: Option<WasmValType>) -> u8 {
    opt.map_or(0x40, WasmValType::binary_byte)
}

/// Encodes a single [`WasmInstr`] into binary opcodes in `out`.
///
/// # Arguments
/// * `instr` - Instruction to encode.
/// * `out` - Destination function-body byte vector.
pub fn encode_instr(instr: WasmInstr, out: &mut Vec<u8>) {
    match instr {
        WasmInstr::Block(bt) => out.extend_from_slice(&[0x02, block_type_byte(bt)]),
        WasmInstr::Loop(bt) => out.extend_from_slice(&[0x03, block_type_byte(bt)]),
        WasmInstr::If(bt) => out.extend_from_slice(&[0x04, block_type_byte(bt)]),
        WasmInstr::Else => out.push(0x05),
        WasmInstr::End => out.push(0x0B),
        WasmInstr::Br(d) => encode_u32_op(0x0C, d, out),
        WasmInstr::BrIf(d) => encode_u32_op(0x0D, d, out),
        WasmInstr::Return => out.push(0x0F),
        WasmInstr::Call(idx) => encode_u32_op(0x10, idx, out),
        WasmInstr::ReturnCall(idx) => encode_u32_op(0x12, idx, out),
        WasmInstr::Drop => out.push(0x1A),
        WasmInstr::Select => out.push(0x1B),
        WasmInstr::LocalGet(idx) => encode_u32_op(0x20, idx, out),
        WasmInstr::LocalSet(idx) => encode_u32_op(0x21, idx, out),
        WasmInstr::LocalTee(idx) => encode_u32_op(0x22, idx, out),
        WasmInstr::GlobalGet(idx) => encode_u32_op(0x23, idx, out),
        WasmInstr::GlobalSet(idx) => encode_u32_op(0x24, idx, out),
        WasmInstr::I32Load { align, offset } => encode_memarg(0x28, align, offset, out),
        WasmInstr::I64Load { align, offset } => encode_memarg(0x29, align, offset, out),
        WasmInstr::F64Load { align, offset } => encode_memarg(0x2B, align, offset, out),
        WasmInstr::I32Store { align, offset } => encode_memarg(0x36, align, offset, out),
        WasmInstr::I64Store { align, offset } => encode_memarg(0x37, align, offset, out),
        WasmInstr::F64Store { align, offset } => encode_memarg(0x39, align, offset, out),
        WasmInstr::MemoryCopy => out.extend_from_slice(&[0xFC, 0x0A, 0x00, 0x00]),
        WasmInstr::MemoryFill => out.extend_from_slice(&[0xFC, 0x0B, 0x00]),
        WasmInstr::I32Const(v) => encode_i32_const(v, out),
        WasmInstr::I64Const(v) => encode_i64_const(v, out),
        WasmInstr::F64Const(v) => encode_f64_const(v, out),
        WasmInstr::I32Eqz => out.push(0x45),
        WasmInstr::I32Eq => out.push(0x46),
        WasmInstr::I32LtS => out.push(0x48),
        WasmInstr::I32GtS => out.push(0x4A),
        WasmInstr::I32LeS => out.push(0x4C),
        WasmInstr::I32GeS => out.push(0x4E),
        WasmInstr::I32Add => out.push(0x6A),
        WasmInstr::I32Sub => out.push(0x6B),
        WasmInstr::I32Mul => out.push(0x6C),
        WasmInstr::I32DivS => out.push(0x6D),
        WasmInstr::I32And => out.push(0x71),
        WasmInstr::I32Shl => out.push(0x74),
        WasmInstr::I64Eq => out.push(0x51),
        WasmInstr::I64LtS => out.push(0x53),
        WasmInstr::I64GtS => out.push(0x55),
        WasmInstr::I64LeS => out.push(0x57),
        WasmInstr::I64Add => out.push(0x7C),
        WasmInstr::I64Sub => out.push(0x7D),
        WasmInstr::I64Mul => out.push(0x7E),
        WasmInstr::I64DivS => out.push(0x7F),
        WasmInstr::F64Eq => out.push(0x61),
        WasmInstr::F64Lt => out.push(0x63),
        WasmInstr::F64Le => out.push(0x65),
        WasmInstr::F64Abs => out.push(0x99),
        WasmInstr::F64Neg => out.push(0x9A),
        WasmInstr::F64Ceil => out.push(0x9B),
        WasmInstr::F64Floor => out.push(0x9C),
        WasmInstr::F64Trunc => out.push(0x9D),
        WasmInstr::F64Sqrt => out.push(0x9F),
        WasmInstr::F64Add => out.push(0xA0),
        WasmInstr::F64Sub => out.push(0xA1),
        WasmInstr::F64Mul => out.push(0xA2),
        WasmInstr::F64Div => out.push(0xA3),
        WasmInstr::I32WrapI64 => out.push(0xA7),
        WasmInstr::I64ExtendI32S => out.push(0xAC),
        WasmInstr::I32Extend8S => out.push(0xC0),
        WasmInstr::I32TruncSatF64S => out.extend_from_slice(&[0xFC, 0x02]),
        WasmInstr::V128Load { align, offset } => encode_simd_memarg(0, align, offset, out),
        WasmInstr::V128Store { align, offset } => encode_simd_memarg(11, align, offset, out),
        WasmInstr::I32x4Splat => encode_simd_op(17, out),
        WasmInstr::F64x2Splat => encode_simd_op(20, out),
        WasmInstr::F64x2ExtractLane(lane) => encode_simd_lane(33, lane, out),
        WasmInstr::F64x2ReplaceLane(lane) => encode_simd_lane(34, lane, out),
        WasmInstr::F64x2Eq => encode_simd_op(71, out),
        WasmInstr::F64x2Lt => encode_simd_op(73, out),
        WasmInstr::F64x2Le => encode_simd_op(75, out),
        WasmInstr::V128And => encode_simd_op(78, out),
        WasmInstr::V128AndNot => encode_simd_op(79, out),
        WasmInstr::V128Or => encode_simd_op(80, out),
        WasmInstr::V128Xor => encode_simd_op(81, out),
        WasmInstr::V128Bitselect => encode_simd_op(82, out),
        WasmInstr::V128AnyTrue => encode_simd_op(83, out),
        WasmInstr::F64x2Ceil => encode_simd_op(116, out),
        WasmInstr::F64x2Floor => encode_simd_op(117, out),
        WasmInstr::F64x2Trunc => encode_simd_op(122, out),
        WasmInstr::I32x4Add => encode_simd_op(174, out),
        WasmInstr::I32x4Sub => encode_simd_op(177, out),
        WasmInstr::I32x4Mul => encode_simd_op(181, out),
        WasmInstr::F64x2Abs => encode_simd_op(236, out),
        WasmInstr::F64x2Neg => encode_simd_op(237, out),
        WasmInstr::F64x2Sqrt => encode_simd_op(239, out),
        WasmInstr::F64x2Add => encode_simd_op(240, out),
        WasmInstr::F64x2Sub => encode_simd_op(241, out),
        WasmInstr::F64x2Mul => encode_simd_op(242, out),
        WasmInstr::F64x2Div => encode_simd_op(243, out),
        WasmInstr::F64x2Pmin => encode_simd_op(246, out),
        WasmInstr::F64x2Pmax => encode_simd_op(247, out),
        WasmInstr::F64x2RelaxedMadd => encode_simd_op(263, out),
        WasmInstr::F64x2RelaxedNmadd => encode_simd_op(264, out),
    }
}
