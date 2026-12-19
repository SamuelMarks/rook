// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust `.wasm` & `.wat` `SIMD128` encoder and validator (`rook-codegen::wasm_emit`).
//!
//! Encodes W3C WebAssembly 2.0/3.0 modules (`\0asm\x01\0\0\0`) including `ULEB128`/`SLEB128`,
//! `sign-ext`, `nontrapping-fptoint`, `bulk-memory`, `SIMD128` (`v128` `f64x2` / `i32x4`),
//! `Relaxed-SIMD` (`f64x2.relaxed_madd`), `Tail-Call` (`return_call`), `@ROOK_BUNDLE` data
//! segments, deterministic `.wat` disassembly, typestate validation, and shared-memory JIT kernels.

use crate::line_corr::{LineCorrelationMap, OutputLineCursor, record_line_correlation};
use crate::mlir::{ElementalKernelOp, MlirElemTy};
use core::fmt::Write as _;
use core::marker::PhantomData;
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;

/// WebAssembly 4-byte binary magic header (`\0asm`).
pub const WASM_MAGIC: [u8; 4] = [0x00, 0x61, 0x73, 0x6D];

/// WebAssembly binary format version 1 (`\x01\0\0\0`).
pub const WASM_VERSION: [u8; 4] = [0x01, 0x00, 0x00, 0x00];

/// Constructs a structured [`RookError::WasmModuleInvalid`] (`E0905`) diagnostic.
///
/// # Arguments
/// * `section` - Logical WebAssembly section or validation phase (`"leb128"`, `"header"`, `"type"`, `"code"`, `"stack"`).
/// * `reason` - Detailed validation failure description.
///
/// # Returns
/// [`RookError::WasmModuleInvalid`].
pub(crate) fn wasm_mod_err(section: &'static str, reason: impl Into<String>) -> RookError {
    RookError::WasmModuleInvalid {
        section,
        reason: reason.into(),
    }
}

/// Encodes an unsigned 32-bit integer `value` as `ULEB128` into `out`.
///
/// # Arguments
/// * `value` - Unsigned 32-bit value to encode.
/// * `out` - Destination byte buffer.
pub fn encode_uleb128_u32(mut value: u32, out: &mut Vec<u8>) {
    loop {
        let low = u8::try_from(value & 0x7F).unwrap_or(0);
        value = value.wrapping_shr(7);
        if value == 0 {
            out.push(low);
            break;
        }
        out.push(low | 0x80);
    }
}

/// Encodes an unsigned 64-bit integer `value` as `ULEB128` into `out`.
///
/// # Arguments
/// * `value` - Unsigned 64-bit value to encode.
/// * `out` - Destination byte buffer.
pub fn encode_uleb128_u64(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let low = u8::try_from(value & 0x7F).unwrap_or(0);
        value = value.wrapping_shr(7);
        if value == 0 {
            out.push(low);
            break;
        }
        out.push(low | 0x80);
    }
}

/// Decodes a `ULEB128`-encoded `u32` from `bytes` starting at `offset`.
///
/// # Arguments
/// * `bytes` - Source WebAssembly binary slice.
/// * `offset` - Starting byte offset.
///
/// # Returns
/// Pair `(decoded_value, next_offset)`.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on unexpected EOF or 32-bit overflow.
pub fn decode_uleb128_u32(bytes: &[u8], offset: usize) -> RookResult<(u32, usize)> {
    let mut result: u32 = 0;
    let mut shift: u32 = 0;
    let mut pos = offset;
    loop {
        let Some(&byte) = bytes.get(pos) else {
            return Err(wasm_mod_err("leb128", "truncated ULEB128 u32"));
        };
        pos = pos.saturating_add(1);
        let low = u32::from(byte & 0x7F);
        if shift == 28 && (byte & 0xF0) != 0 {
            return Err(wasm_mod_err(
                "leb128",
                "ULEB128 u32 overflow beyond 32 bits",
            ));
        }
        result |= low.wrapping_shl(shift);
        if (byte & 0x80) == 0 {
            return Ok((result, pos));
        }
        shift = shift.saturating_add(7);
    }
}

/// Decodes a `ULEB128`-encoded `u64` from `bytes` starting at `offset`.
///
/// # Arguments
/// * `bytes` - Source WebAssembly binary slice.
/// * `offset` - Starting byte offset.
///
/// # Returns
/// Pair `(decoded_value, next_offset)`.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on unexpected EOF or 64-bit overflow.
pub fn decode_uleb128_u64(bytes: &[u8], offset: usize) -> RookResult<(u64, usize)> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    let mut pos = offset;
    loop {
        let Some(&byte) = bytes.get(pos) else {
            return Err(wasm_mod_err("leb128", "truncated ULEB128 u64"));
        };
        pos = pos.saturating_add(1);
        let low = u64::from(byte & 0x7F);
        if shift == 63 && byte > 1 {
            return Err(wasm_mod_err(
                "leb128",
                "ULEB128 u64 overflow beyond 64 bits",
            ));
        }
        result |= low.wrapping_shl(shift);
        if (byte & 0x80) == 0 {
            return Ok((result, pos));
        }
        shift = shift.saturating_add(7);
    }
}

/// Encodes a signed 32-bit integer `value` as `SLEB128` into `out`.
///
/// # Arguments
/// * `value` - Signed 32-bit value to encode.
/// * `out` - Destination byte buffer.
pub fn encode_sleb128_i32(mut value: i32, out: &mut Vec<u8>) {
    loop {
        let low = u8::try_from(value & 0x7F).unwrap_or(0);
        value = value.wrapping_shr(7);
        let sign_bit_set = (low & 0x40) != 0;
        if (value == 0 && !sign_bit_set) || (value == -1 && sign_bit_set) {
            out.push(low);
            break;
        }
        out.push(low | 0x80);
    }
}

/// Encodes a signed 64-bit integer `value` as `SLEB128` into `out`.
///
/// # Arguments
/// * `value` - Signed 64-bit value to encode.
/// * `out` - Destination byte buffer.
pub fn encode_sleb128_i64(mut value: i64, out: &mut Vec<u8>) {
    loop {
        let low = u8::try_from(value & 0x7F).unwrap_or(0);
        value = value.wrapping_shr(7);
        let sign_bit_set = (low & 0x40) != 0;
        if (value == 0 && !sign_bit_set) || (value == -1 && sign_bit_set) {
            out.push(low);
            break;
        }
        out.push(low | 0x80);
    }
}

/// Decodes an `SLEB128`-encoded `i32` from `bytes` starting at `offset`.
///
/// # Arguments
/// * `bytes` - Source WebAssembly binary slice.
/// * `offset` - Starting byte offset.
///
/// # Returns
/// Pair `(decoded_value, next_offset)`.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on unexpected EOF or 32-bit signed overflow.
pub fn decode_sleb128_i32(bytes: &[u8], offset: usize) -> RookResult<(i32, usize)> {
    let mut result: i64 = 0;
    let mut shift: u32 = 0;
    let mut pos = offset;
    loop {
        let Some(&byte) = bytes.get(pos) else {
            return Err(wasm_mod_err("leb128", "truncated SLEB128 i32"));
        };
        pos = pos.saturating_add(1);
        result |= i64::from(byte & 0x7F).wrapping_shl(shift);
        shift = shift.saturating_add(7);
        if (byte & 0x80) == 0 {
            if shift == 35 {
                let sign_ext_ok = ((byte & 0x40) == 0 && (byte & 0x78) == 0)
                    || ((byte & 0x40) != 0 && (byte & 0x78) == 0x78);
                if !sign_ext_ok {
                    return Err(wasm_mod_err(
                        "leb128",
                        "SLEB128 i32 unused upper bits invalid",
                    ));
                }
            }
            if (byte & 0x40) != 0 {
                result |= (!0_i64).wrapping_shl(shift);
            }
            let low32 = u32::try_from(result.cast_unsigned() & 0xFFFF_FFFF).unwrap_or(0);
            return Ok((low32.cast_signed(), pos));
        }
        if shift >= 35 {
            return Err(wasm_mod_err("leb128", "SLEB128 i32 exceeded 5 bytes"));
        }
    }
}

/// Decodes an `SLEB128`-encoded `i64` from `bytes` starting at `offset`.
///
/// # Arguments
/// * `bytes` - Source WebAssembly binary slice.
/// * `offset` - Starting byte offset.
///
/// # Returns
/// Pair `(decoded_value, next_offset)`.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on unexpected EOF or 64-bit signed overflow.
pub fn decode_sleb128_i64(bytes: &[u8], offset: usize) -> RookResult<(i64, usize)> {
    let mut result: i64 = 0;
    let mut shift: u32 = 0;
    let mut pos = offset;
    loop {
        let Some(&byte) = bytes.get(pos) else {
            return Err(wasm_mod_err("leb128", "truncated SLEB128 i64"));
        };
        pos = pos.saturating_add(1);
        if shift == 63 && byte != 0x00 && byte != 0x7F {
            return Err(wasm_mod_err(
                "leb128",
                "SLEB128 i64 unused upper bits invalid",
            ));
        }
        result |= i64::from(byte & 0x7F).wrapping_shl(shift);
        shift = shift.saturating_add(7);
        if (byte & 0x80) == 0 {
            if shift < 64 && (byte & 0x40) != 0 {
                result |= (!0_i64).wrapping_shl(shift);
            }
            return Ok((result, pos));
        }
    }
}

/// Strongly-typed WebAssembly value type (`valtype`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WasmValType {
    /// 32-bit integer / linear-memory pointer (`i32`, `0x7F`).
    I32,
    /// 64-bit integer (`i64`, `0x7E`).
    I64,
    /// 32-bit IEEE-754 float (`f32`, `0x7D`).
    F32,
    /// 64-bit IEEE-754 float (`f64`, `0x7C`).
    F64,
    /// 128-bit `SIMD128` vector register (`v128`, `0x7B`).
    V128,
}

impl WasmValType {
    /// Binary `valtype` tag byte in W3C WebAssembly format.
    ///
    /// # Returns
    /// Binary tag byte (`0x7B`..`0x7F`).
    #[must_use]
    pub const fn binary_byte(self) -> u8 {
        match self {
            Self::I32 => 0x7F,
            Self::I64 => 0x7E,
            Self::F32 => 0x7D,
            Self::F64 => 0x7C,
            Self::V128 => 0x7B,
        }
    }

    /// Canonical WebAssembly Text Format (`.wat`) token.
    ///
    /// # Returns
    /// `"i32"`, `"i64"`, `"f32"`, `"f64"`, or `"v128"`.
    #[must_use]
    pub const fn wat_name(self) -> &'static str {
        match self {
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::V128 => "v128",
        }
    }
}

/// Strongly-typed WebAssembly function signature (`(param ...) (result ...)`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WasmFuncType {
    /// Ordered parameter value types.
    pub params: Vec<WasmValType>,
    /// Ordered result value types (`0` or `1` in MVP, `>= 2` with `multivalue`).
    pub results: Vec<WasmValType>,
}

/// WebAssembly linear-memory page limits (`64 KiB` per page).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WasmMemoryLimits {
    /// Initial minimum page count (`64 KiB` units).
    pub min_pages: u32,
    /// Optional maximum page count (`Required` when `shared` is `true`).
    pub max_pages: Option<u32>,
    /// `true` when linear memory is backed by a multi-worker `SharedArrayBuffer` (`+atomics`).
    pub shared: bool,
}

/// Descriptor for an imported host function or shared linear memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasmImportKind {
    /// Imported function referencing a [`WasmModule::types`] signature index.
    Func(
        /// Type section index.
        u32,
    ),
    /// Imported host linear memory (e.g., `(import "env" "memory" (memory ...))`).
    Memory(
        /// Memory page limits.
        WasmMemoryLimits,
    ),
}

/// Single entry in the WebAssembly Import section (`section 2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmImport {
    /// Two-level host module namespace (e.g., `"env"` or `"rook_rt"`).
    pub module: String,
    /// Symbol name within `module` (e.g., `"memory"` or `"alloc_vec"`).
    pub name: String,
    /// Function or linear-memory import payload.
    pub kind: WasmImportKind,
}

/// Global variable definition in the WebAssembly Global section (`section 6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmGlobal {
    /// Value type (`I32` or `I64` for stack/heap pointers).
    pub val_type: WasmValType,
    /// `true` for `(mut ...)`, `false` for immutable constant global.
    pub mutable: bool,
    /// Constant `i32` initializer value.
    pub init_i32: i32,
}

/// Kind of item exported in the WebAssembly Export section (`section 7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WasmExportKind {
    /// Exported function (`0x00`).
    Func,
    /// Exported linear memory (`0x02`).
    Memory,
    /// Exported global variable (`0x03`).
    Global,
}

/// Single entry in the WebAssembly Export section (`section 7`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmExport {
    /// Public UTF-8 export symbol name.
    pub name: String,
    /// Kind of exported entity.
    pub kind: WasmExportKind,
    /// Index into the corresponding index space.
    pub index: u32,
}

/// Active linear-memory data segment in the WebAssembly Data section (`section 11`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmDataSegment {
    /// Constant `i32` byte offset in linear memory `0`.
    pub offset: u32,
    /// Raw payload bytes (e.g., serialized `@ROOK_BUNDLE` `ROOKAOT\x02` image).
    pub bytes: Vec<u8>,
}

/// Strongly-typed WebAssembly MVP + `bulk-memory` + `SIMD128` + `Relaxed-SIMD` + `Tail-Call` instruction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WasmInstr {
    /// `block (result <ty>)?` structured forward-branch target.
    Block(
        /// Optional block result type.
        Option<WasmValType>,
    ),
    /// `loop (result <ty>)?` structured backward-branch header.
    Loop(
        /// Optional loop result type.
        Option<WasmValType>,
    ),
    /// `if (result <ty>)?` conditional branch consuming `i32` predicate.
    If(
        /// Optional conditional result type.
        Option<WasmValType>,
    ),
    /// `else` arm separator inside `If`.
    Else,
    /// `end` delimiter closing `Block`, `Loop`, `If`, or function body.
    End,
    /// `br <depth>` unconditional relative branch.
    Br(
        /// Relative label depth (`0` = innermost enclosing block/loop/if).
        u32,
    ),
    /// `br_if <depth>` conditional relative branch consuming `i32` predicate.
    BrIf(
        /// Relative label depth.
        u32,
    ),
    /// `return` early exit from enclosing function.
    Return,
    /// `call <func_idx>` direct function call.
    Call(
        /// Function index (imports precede defined functions).
        u32,
    ),
    /// `return_call <func_idx>` (`Tail-Call` `0x12`) zero-stack tail call.
    ReturnCall(
        /// Target function index with matching return signature.
        u32,
    ),
    /// `drop` pops and discards top operand.
    Drop,
    /// `select` pops `(val1, val2, cond: i32)` and pushes `val1` if `cond != 0` else `val2`.
    Select,
    /// `local.get <idx>`.
    LocalGet(
        /// Local index.
        u32,
    ),
    /// `local.set <idx>`.
    LocalSet(
        /// Local index.
        u32,
    ),
    /// `local.tee <idx>`.
    LocalTee(
        /// Local index.
        u32,
    ),
    /// `global.get <idx>`.
    GlobalGet(
        /// Global index.
        u32,
    ),
    /// `global.set <idx>`.
    GlobalSet(
        /// Global index.
        u32,
    ),
    /// `i32.load align=<2^align_log2> offset=<offset>`.
    I32Load {
        /// Log2 alignment (`0..=2`).
        align: u32,
        /// Static byte offset.
        offset: u32,
    },
    /// `i64.load align=<2^align_log2> offset=<offset>`.
    I64Load {
        /// Log2 alignment (`0..=3`).
        align: u32,
        /// Static byte offset.
        offset: u32,
    },
    /// `f64.load align=<2^align_log2> offset=<offset>`.
    F64Load {
        /// Log2 alignment (`0..=3`).
        align: u32,
        /// Static byte offset.
        offset: u32,
    },
    /// `i32.store align=<2^align_log2> offset=<offset>`.
    I32Store {
        /// Log2 alignment (`0..=2`).
        align: u32,
        /// Static byte offset.
        offset: u32,
    },
    /// `i64.store align=<2^align_log2> offset=<offset>`.
    I64Store {
        /// Log2 alignment (`0..=3`).
        align: u32,
        /// Static byte offset.
        offset: u32,
    },
    /// `f64.store align=<2^align_log2> offset=<offset>`.
    F64Store {
        /// Log2 alignment (`0..=3`).
        align: u32,
        /// Static byte offset.
        offset: u32,
    },
    /// `memory.copy` (`bulk-memory` `0xFC 0x0A`): pops `(dst: i32, src: i32, len: i32)`.
    MemoryCopy,
    /// `memory.fill` (`bulk-memory` `0xFC 0x0B`): pops `(dst: i32, byte_val: i32, len: i32)`.
    MemoryFill,
    /// `i32.const <val>`.
    I32Const(
        /// Immediate 32-bit signed constant.
        i32,
    ),
    /// `i64.const <val>`.
    I64Const(
        /// Immediate 64-bit signed constant.
        i64,
    ),
    /// `f64.const <val>`.
    F64Const(
        /// Immediate 64-bit IEEE-754 constant.
        f64,
    ),
    /// `i32.eqz`.
    I32Eqz,
    /// `i32.eq`.
    I32Eq,
    /// `i32.lt_s`.
    I32LtS,
    /// `i32.gt_s`.
    I32GtS,
    /// `i32.le_s`.
    I32LeS,
    /// `i32.ge_s`.
    I32GeS,
    /// `i32.add`.
    I32Add,
    /// `i32.sub`.
    I32Sub,
    /// `i32.mul`.
    I32Mul,
    /// `i32.div_s`.
    I32DivS,
    /// `i32.and`.
    I32And,
    /// `i32.shl`.
    I32Shl,
    /// `i64.eq`.
    I64Eq,
    /// `i64.lt_s`.
    I64LtS,
    /// `i64.gt_s`.
    I64GtS,
    /// `i64.le_s`.
    I64LeS,
    /// `i64.add`.
    I64Add,
    /// `i64.sub`.
    I64Sub,
    /// `i64.mul`.
    I64Mul,
    /// `i64.div_s`.
    I64DivS,
    /// `f64.eq`.
    F64Eq,
    /// `f64.lt`.
    F64Lt,
    /// `f64.le`.
    F64Le,
    /// `f64.abs`.
    F64Abs,
    /// `f64.neg`.
    F64Neg,
    /// `f64.ceil`.
    F64Ceil,
    /// `f64.floor`.
    F64Floor,
    /// `f64.trunc`.
    F64Trunc,
    /// `f64.sqrt`.
    F64Sqrt,
    /// `f64.add`.
    F64Add,
    /// `f64.sub`.
    F64Sub,
    /// `f64.mul`.
    F64Mul,
    /// `f64.div`.
    F64Div,
    /// `i32.wrap_i64` (`i64 -> i32`).
    I32WrapI64,
    /// `i64.extend_i32_s` (`i32 -> i64`).
    I64ExtendI32S,
    /// `i32.extend8_s` (`sign-ext` `0xC0`).
    I32Extend8S,
    /// `i32.trunc_sat_f64_s` (`nontrapping-fptoint` `0xFC 0x02`).
    I32TruncSatF64S,
    /// `v128.load` (`0xFD 0x00`).
    V128Load {
        /// Log2 alignment (`0..=4`).
        align: u32,
        /// Static byte offset.
        offset: u32,
    },
    /// `v128.store` (`0xFD 0x0B`).
    V128Store {
        /// Log2 alignment (`0..=4`).
        align: u32,
        /// Static byte offset.
        offset: u32,
    },
    /// `i32x4.splat` (`0xFD 0x11`).
    I32x4Splat,
    /// `f64x2.splat` (`0xFD 0x14`).
    F64x2Splat,
    /// `f64x2.extract_lane <lane>` (`0xFD 0x21`).
    F64x2ExtractLane(
        /// Lane index (`0` or `1`).
        u8,
    ),
    /// `f64x2.replace_lane <lane>` (`0xFD 0x22`).
    F64x2ReplaceLane(
        /// Lane index (`0` or `1`).
        u8,
    ),
    /// `f64x2.eq` (`0xFD 0x47`).
    F64x2Eq,
    /// `f64x2.lt` (`0xFD 0x49`).
    F64x2Lt,
    /// `f64x2.le` (`0xFD 0x4B`).
    F64x2Le,
    /// `v128.and` (`0xFD 0x4E`).
    V128And,
    /// `v128.andnot` (`0xFD 0x4F`).
    V128AndNot,
    /// `v128.or` (`0xFD 0x50`).
    V128Or,
    /// `v128.xor` (`0xFD 0x51`).
    V128Xor,
    /// `v128.bitselect` (`0xFD 0x52`): pops `(v1, v2, mask)` -> `(v1 & mask) | (v2 & ~mask)`.
    V128Bitselect,
    /// `v128.any_true` (`0xFD 0x53`): pops `v128`, pushes `i32`.
    V128AnyTrue,
    /// `f64x2.ceil` (`0xFD 0x74`).
    F64x2Ceil,
    /// `f64x2.floor` (`0xFD 0x75`).
    F64x2Floor,
    /// `f64x2.trunc` (`0xFD 0x7A`).
    F64x2Trunc,
    /// `i32x4.add` (`0xFD 0xAE 0x01`).
    I32x4Add,
    /// `i32x4.sub` (`0xFD 0xB1 0x01`).
    I32x4Sub,
    /// `i32x4.mul` (`0xFD 0xB5 0x01`).
    I32x4Mul,
    /// `f64x2.abs` (`0xFD 0xEC 0x01`).
    F64x2Abs,
    /// `f64x2.neg` (`0xFD 0xED 0x01`).
    F64x2Neg,
    /// `f64x2.sqrt` (`0xFD 0xEF 0x01`).
    F64x2Sqrt,
    /// `f64x2.add` (`0xFD 0xF0 0x01`).
    F64x2Add,
    /// `f64x2.sub` (`0xFD 0xF1 0x01`).
    F64x2Sub,
    /// `f64x2.mul` (`0xFD 0xF2 0x01`).
    F64x2Mul,
    /// `f64x2.div` (`0xFD 0xF3 0x01`).
    F64x2Div,
    /// `f64x2.pmin` (`0xFD 0xF6 0x01`).
    F64x2Pmin,
    /// `f64x2.pmax` (`0xFD 0xF7 0x01`).
    F64x2Pmax,
    /// `f64x2.relaxed_madd` (`Relaxed-SIMD` `0xFD 0x87 0x02`): `(a * b) + c`.
    F64x2RelaxedMadd,
    /// `f64x2.relaxed_nmadd` (`Relaxed-SIMD` `0xFD 0x88 0x02`): `-(a * b) + c`.
    F64x2RelaxedNmadd,
}

/// Defined WebAssembly function body in the Function/Code sections (`sections 3 & 10`).
#[derive(Debug, Clone, PartialEq)]
pub struct WasmDefinedFunc {
    /// Debug symbol name emitted in `.wat` and the custom `"name"` section.
    pub debug_name: String,
    /// Index into [`WasmModule::types`].
    pub type_idx: u32,
    /// Additional non-parameter local variables (`params` occupy indices `0..params.len()`).
    pub locals: Vec<WasmValType>,
    /// Structured WebAssembly instruction sequence (without trailing function-end `0x0B`, appended automatically).
    pub body: Vec<WasmInstr>,
}

/// Complete in-memory WebAssembly module IR ready for validation, `.wasm` encoding, or `.wat` printing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WasmModule {
    /// Optional module debug name (`(module $<name> ...)`).
    pub module_name: Option<String>,
    /// Deduplicated function signatures (`section 1`).
    pub types: Vec<WasmFuncType>,
    /// Host imports (`section 2`).
    pub imports: Vec<WasmImport>,
    /// Defined functions (`sections 3 & 10`).
    pub funcs: Vec<WasmDefinedFunc>,
    /// Optional module-owned linear memory (`section 5`; `None` when memory is imported or unused).
    pub memory: Option<WasmMemoryLimits>,
    /// Module globals (`section 6`).
    pub globals: Vec<WasmGlobal>,
    /// Module exports (`section 7`).
    pub exports: Vec<WasmExport>,
    /// Active linear-memory data segments (`section 11`, e.g. `@ROOK_BUNDLE`).
    pub data_segments: Vec<WasmDataSegment>,
    /// When `true`, appends the W3C custom `"name"` debug section (`section 0`).
    pub emit_name_section: bool,
    /// Optional per-defined-function map from `body` instruction index to 1-based R source line.
    pub func_instr_lines: Vec<BTreeMap<usize, u32>>,
}

impl WasmModule {
    /// Interns a [`WasmFuncType`] in `self.types` and returns its `u32` type index.
    ///
    /// # Arguments
    /// * `sig` - Function signature to intern.
    ///
    /// # Returns
    /// Zero-based index in `self.types`.
    pub fn intern_type(&mut self, sig: WasmFuncType) -> u32 {
        if let Some(pos) = self.types.iter().position(|existing| *existing == sig) {
            return u32::try_from(pos).unwrap_or(0);
        }
        let idx = u32::try_from(self.types.len()).unwrap_or(0);
        self.types.push(sig);
        idx
    }

    /// Returns the count of imported functions (which occupy function indices `0..num_imported_funcs`).
    ///
    /// # Returns
    /// Number of [`WasmImportKind::Func`] entries in `self.imports`.
    #[must_use]
    pub fn imported_func_count(&self) -> u32 {
        let cnt = self
            .imports
            .iter()
            .filter(|imp| matches!(imp.kind, WasmImportKind::Func(_)))
            .count();
        u32::try_from(cnt).unwrap_or(0)
    }

    /// Returns `true` when linear memory `0` exists (either owned in `self.memory` or imported).
    ///
    /// # Returns
    /// `true` if memory `0` is declared.
    #[must_use]
    pub fn has_linear_memory(&self) -> bool {
        self.memory.is_some()
            || self
                .imports
                .iter()
                .any(|imp| matches!(imp.kind, WasmImportKind::Memory(_)))
    }
}

/// Typestate marker for an unvalidated [`WasmModule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unvalidated;

/// Typestate marker for a structurally & stack-type validated [`WasmModule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Validated;

/// Typestate-guarded WebAssembly module wrapper enforcing validation prior to binary emission.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedWasmModule<S> {
    /// Underlying [`WasmModule`].
    module: WasmModule,
    /// Compile-time validation typestate marker.
    _state: PhantomData<S>,
}

impl TypedWasmModule<Unvalidated> {
    /// Wraps a raw [`WasmModule`] in the [`Unvalidated`] typestate.
    ///
    /// # Arguments
    /// * `module` - Raw [`WasmModule`].
    ///
    /// # Returns
    /// [`TypedWasmModule<Unvalidated>`].
    #[must_use]
    pub const fn new(module: WasmModule) -> Self {
        Self {
            module,
            _state: PhantomData,
        }
    }

    /// Validates all index spaces, structured control-flow blocks, and operand stack types.
    ///
    /// # Returns
    /// Promoted [`TypedWasmModule<Validated>`].
    ///
    /// # Errors
    /// Returns [`RookError::WasmModuleInvalid`] (`E0905`) if any structural or type rule is violated.
    pub fn validate(self) -> RookResult<TypedWasmModule<Validated>> {
        validate_wasm_module_ir(&self.module)?;
        Ok(TypedWasmModule {
            module: self.module,
            _state: PhantomData,
        })
    }
}

impl TypedWasmModule<Validated> {
    /// Borrows the validated [`WasmModule`].
    ///
    /// # Returns
    /// Shared reference to [`WasmModule`].
    #[must_use]
    pub const fn module(&self) -> &WasmModule {
        &self.module
    }

    /// Encodes the validated module into W3C WebAssembly binary format (`\0asm\x01\0\0\0`).
    ///
    /// # Returns
    /// Self-contained `.wasm` byte vector.
    #[must_use]
    pub fn encode_binary(&self) -> Vec<u8> {
        encode_wasm_module(&self.module)
    }

    /// Formats the validated module as deterministic WebAssembly Text Format (`.wat`).
    ///
    /// # Returns
    /// SPDX-headered `.wat` source string.
    #[must_use]
    pub fn print_wat(&self) -> String {
        print_wat_module(&self.module)
    }

    /// Formats the validated module as deterministic `.wat` alongside exact
    /// `source_line -> wat_line_range` spans.
    ///
    /// # Returns
    /// Pair `(wat_text, line_correlations)`.
    #[must_use]
    pub fn print_wat_correlated(&self) -> (String, LineCorrelationMap) {
        print_wat_module_correlated(&self.module)
    }
}

/// Validates a [`WasmModule`] and transitions it from [`Unvalidated`] to [`Validated`].
///
/// # Arguments
/// * `unvalidated` - [`TypedWasmModule<Unvalidated>`] to verify.
///
/// # Returns
/// [`TypedWasmModule<Validated>`] on success.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) if any structural or operand-stack invariant fails.
pub fn validate_wasm_module(
    unvalidated: TypedWasmModule<Unvalidated>,
) -> RookResult<TypedWasmModule<Validated>> {
    unvalidated.validate()
}

/// Validates a serialized `.wasm` binary buffer's magic header, version, monotonic section order,
/// and section payload bounds.
///
/// # Arguments
/// * `bytes` - Raw `.wasm` binary slice.
///
/// # Returns
/// `Ok(())` when header and section framing conform to W3C WebAssembly 2.0/3.0.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on bad magic/version, out-of-order sections, or truncated payloads.
pub fn validate_wasm_binary_header(bytes: &[u8]) -> RookResult<()> {
    if bytes.len() < 8 || bytes.get(0..4) != Some(&WASM_MAGIC) {
        return Err(wasm_mod_err("header", "missing \\0asm magic header"));
    }
    if bytes.get(4..8) != Some(&WASM_VERSION) {
        return Err(wasm_mod_err(
            "header",
            "unsupported WebAssembly binary version",
        ));
    }
    let mut pos: usize = 8;
    let mut last_non_custom_sec: u8 = 0;
    while let Some(&sec_id) = bytes.get(pos) {
        pos = pos.saturating_add(1);
        if sec_id > 12 {
            return Err(wasm_mod_err(
                "header",
                format!("unknown WebAssembly section id {sec_id}"),
            ));
        }
        if sec_id != 0 {
            if sec_id <= last_non_custom_sec {
                return Err(wasm_mod_err(
                    "header",
                    format!(
                        "out-of-order WebAssembly section {sec_id} after {last_non_custom_sec}"
                    ),
                ));
            }
            last_non_custom_sec = sec_id;
        }
        let (sec_len_u32, after_len) = decode_uleb128_u32(bytes, pos)?;
        let sec_len = usize::try_from(sec_len_u32).unwrap_or(usize::MAX);
        if bytes.len().saturating_sub(after_len) < sec_len {
            return Err(wasm_mod_err(
                "header",
                format!("section {sec_id} payload extends past EOF"),
            ));
        }
        pos = after_len.saturating_add(sec_len);
    }
    Ok(())
}

/// Control-frame descriptor used during operand-stack validation.
#[derive(Debug, Clone, Copy)]
struct ControlFrame {
    /// Kind of frame (`0` = func/block, `1` = loop, `2` = if, `3` = else).
    kind: u8,
    /// Operand stack height at entry to this frame.
    base_height: usize,
    /// Optional result value produced at `end` of this frame.
    end_result: Option<WasmValType>,
    /// Target arity/type expected when branching (`br` / `br_if`) to this frame (`None` for `Loop`).
    label_type: Option<WasmValType>,
    /// `true` after an unconditional `br` / `return` / `return_call` inside this frame.
    unreachable: bool,
}

/// Validates index bounds, memory requirements, and operand stack types across `module`.
///
/// # Arguments
/// * `module` - [`WasmModule`] to verify.
///
/// # Returns
/// `Ok(())` when every section and function body is valid.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on any structural or type error.
fn validate_wasm_module_ir(module: &WasmModule) -> RookResult<()> {
    let mut all_fn_sigs: Vec<WasmFuncType> = Vec::new();
    let mut mem_count: usize = usize::from(module.memory.is_some());
    for imp in &module.imports {
        match imp.kind {
            WasmImportKind::Func(tidx) => {
                let idx = usize::try_from(tidx).unwrap_or(usize::MAX);
                let Some(sig) = module.types.get(idx) else {
                    return Err(wasm_mod_err(
                        "import",
                        format!("import '{}' references invalid type {tidx}", imp.name),
                    ));
                };
                all_fn_sigs.push(sig.clone());
            }
            WasmImportKind::Memory(lim) => {
                validate_memory_limits(lim)?;
                mem_count = mem_count.saturating_add(1);
            }
        }
    }
    if let Some(lim) = module.memory {
        validate_memory_limits(lim)?;
    }
    if mem_count > 1 {
        return Err(wasm_mod_err(
            "memory",
            "multiple linear memories are not permitted in MVP memory index 0",
        ));
    }
    let mut defined_sigs: Vec<&WasmFuncType> = Vec::with_capacity(module.funcs.len());
    for f in &module.funcs {
        let idx = usize::try_from(f.type_idx).unwrap_or(usize::MAX);
        let Some(sig) = module.types.get(idx) else {
            return Err(wasm_mod_err(
                "type",
                format!(
                    "func '{}' references invalid type {}",
                    f.debug_name, f.type_idx
                ),
            ));
        };
        all_fn_sigs.push(sig.clone());
        defined_sigs.push(sig);
    }
    validate_exports_and_data(module, all_fn_sigs.len(), mem_count > 0)?;
    for (f, sig) in module.funcs.iter().zip(defined_sigs) {
        validate_func_body(f, sig, &all_fn_sigs, &module.globals, mem_count > 0)?;
    }
    Ok(())
}

/// Validates [`WasmMemoryLimits`] (`max >= min` and `shared` requires `max_pages`).
///
/// # Arguments
/// * `lim` - Memory page limits.
///
/// # Returns
/// `Ok(())` when valid.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on invalid page limits.
fn validate_memory_limits(lim: WasmMemoryLimits) -> RookResult<()> {
    if lim.shared && lim.max_pages.is_none() {
        return Err(wasm_mod_err(
            "memory",
            "shared WebAssembly memory requires max_pages",
        ));
    }
    if let Some(max_p) = lim.max_pages
        && max_p < lim.min_pages
    {
        return Err(wasm_mod_err("memory", "memory max_pages < min_pages"));
    }
    Ok(())
}

/// Validates export index bounds and data-segment memory availability.
///
/// # Arguments
/// * `module` - [`WasmModule`].
/// * `total_funcs` - Total imported + defined functions.
/// * `has_mem` - `true` when linear memory `0` is present.
///
/// # Returns
/// `Ok(())` when valid.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on out-of-bounds export or missing memory.
fn validate_exports_and_data(
    module: &WasmModule,
    total_funcs: usize,
    has_mem: bool,
) -> RookResult<()> {
    for exp in &module.exports {
        let idx = usize::try_from(exp.index).unwrap_or(usize::MAX);
        let bound = match exp.kind {
            WasmExportKind::Func => total_funcs,
            WasmExportKind::Memory => usize::from(has_mem),
            WasmExportKind::Global => module.globals.len(),
        };
        if idx >= bound {
            return Err(wasm_mod_err(
                "export",
                format!(
                    "export '{}' index {} out of bounds ({bound})",
                    exp.name, exp.index
                ),
            ));
        }
    }
    if !module.data_segments.is_empty() && !has_mem {
        return Err(wasm_mod_err(
            "data",
            "data segment requires declared or imported linear memory",
        ));
    }
    Ok(())
}

/// Validates a single [`WasmDefinedFunc`] body for structured control-flow and operand stack typing.
///
/// # Arguments
/// * `func` - Defined function to check.
/// * `sig` - Function signature.
/// * `all_fn_sigs` - Signatures of all imported + defined functions.
/// * `globals` - Module globals.
/// * `has_mem` - `true` when linear memory `0` is available.
///
/// # Returns
/// `Ok(())` when stack-disciplined.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on stack underflow, type mismatch, or unbalanced blocks.
#[allow(clippy::too_many_lines)]
fn validate_func_body(
    func: &WasmDefinedFunc,
    sig: &WasmFuncType,
    all_fn_sigs: &[WasmFuncType],
    globals: &[WasmGlobal],
    has_mem: bool,
) -> RookResult<()> {
    let mut local_tys = sig.params.clone();
    local_tys.extend_from_slice(&func.locals);
    let fn_ret = sig.results.first().copied();
    let mut stack: Vec<WasmValType> = Vec::new();
    let mut root_frame = ControlFrame {
        kind: 0,
        base_height: 0,
        end_result: fn_ret,
        label_type: fn_ret,
        unreachable: false,
    };
    let mut nested_frames: Vec<ControlFrame> = Vec::new();

    for &instr in &func.body {
        validate_single_instr(
            instr,
            &local_tys,
            fn_ret,
            all_fn_sigs,
            globals,
            has_mem,
            &mut stack,
            &mut root_frame,
            &mut nested_frames,
        )?;
    }

    if !nested_frames.is_empty() {
        return Err(wasm_mod_err(
            "code",
            format!("unclosed control block in func '{}'", func.debug_name),
        ));
    }
    if !root_frame.unreachable {
        check_frame_exit(&stack, 0, fn_ret, &func.debug_name)?;
    }
    Ok(())
}

/// Pops one expected [`WasmValType`] from `stack` (allowing polymorphic underflow when `unreachable`).
///
/// # Arguments
/// * `stack` - Active operand stack.
/// * `base` - Minimum frame height.
/// * `unreachable` - Whether the current control frame is post-branch polymorphic.
/// * `expected` - Expected [`WasmValType`].
///
/// # Returns
/// `Ok(())` when matched.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on underflow or type mismatch.
fn pop_expect(
    stack: &mut Vec<WasmValType>,
    base: usize,
    unreachable: bool,
    expected: WasmValType,
) -> RookResult<()> {
    if stack.len() <= base {
        if unreachable {
            return Ok(());
        }
        return Err(wasm_mod_err(
            "stack",
            format!("operand stack underflow expecting {}", expected.wat_name()),
        ));
    }
    let actual = stack.pop().unwrap_or(expected);
    if actual != expected {
        return Err(wasm_mod_err(
            "stack",
            format!(
                "operand type mismatch: expected {}, found {}",
                expected.wat_name(),
                actual.wat_name()
            ),
        ));
    }
    Ok(())
}

/// Verifies that the operand stack above `base` matches `expected_res` at block/function exit.
///
/// # Arguments
/// * `stack` - Operand stack.
/// * `base` - Frame base stack height.
/// * `expected_res` - Optional result value type.
/// * `ctx_name` - Diagnostic context label.
///
/// # Returns
/// `Ok(())` when exact.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on arity or type mismatch.
fn check_frame_exit(
    stack: &[WasmValType],
    base: usize,
    expected_res: Option<WasmValType>,
    ctx_name: &str,
) -> RookResult<()> {
    let slice = stack.get(base..).unwrap_or(&[]);
    let ok = expected_res.map_or(slice.is_empty(), |ty| slice == [ty]);
    if ok {
        Ok(())
    } else {
        Err(wasm_mod_err(
            "stack",
            format!("invalid operand stack at exit of '{ctx_name}'"),
        ))
    }
}

/// Validates a single [`WasmInstr`] against `stack`, `root_frame`, and `nested_frames`.
///
/// # Arguments
/// * `instr` - Instruction to validate.
/// * `local_tys` - Parameter + local value types.
/// * `fn_ret` - Enclosing function return type.
/// * `all_fn_sigs` - Module-wide function signature table.
/// * `globals` - Module globals.
/// * `has_mem` - Whether linear memory `0` is available.
/// * `stack` - Mutable operand stack.
/// * `root_frame` - Enclosing function control frame.
/// * `nested_frames` - Nested `block`/`loop`/`if` control-frame stack.
///
/// # Returns
/// `Ok(())` when valid.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) on any validation error.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn validate_single_instr(
    instr: WasmInstr,
    local_tys: &[WasmValType],
    fn_ret: Option<WasmValType>,
    all_fn_sigs: &[WasmFuncType],
    globals: &[WasmGlobal],
    has_mem: bool,
    stack: &mut Vec<WasmValType>,
    root_frame: &mut ControlFrame,
    nested_frames: &mut Vec<ControlFrame>,
) -> RookResult<()> {
    let cur = nested_frames.last().copied().unwrap_or(*root_frame);
    let base = cur.base_height;
    let unr = cur.unreachable;
    let needs_mem = matches!(
        instr,
        WasmInstr::I32Load { .. }
            | WasmInstr::I64Load { .. }
            | WasmInstr::F64Load { .. }
            | WasmInstr::I32Store { .. }
            | WasmInstr::I64Store { .. }
            | WasmInstr::F64Store { .. }
            | WasmInstr::V128Load { .. }
            | WasmInstr::V128Store { .. }
            | WasmInstr::MemoryCopy
            | WasmInstr::MemoryFill
    );
    if needs_mem && !has_mem {
        return Err(wasm_mod_err(
            "memory",
            "memory instruction requires linear memory 0",
        ));
    }

    let (pops, push_opt): (&[WasmValType], Option<WasmValType>) = match instr {
        WasmInstr::Block(res) => {
            nested_frames.push(ControlFrame {
                kind: 0,
                base_height: stack.len(),
                end_result: res,
                label_type: res,
                unreachable: false,
            });
            (&[], None)
        }
        WasmInstr::Loop(res) => {
            nested_frames.push(ControlFrame {
                kind: 1,
                base_height: stack.len(),
                end_result: res,
                label_type: None,
                unreachable: false,
            });
            (&[], None)
        }
        WasmInstr::If(res) => {
            pop_expect(stack, base, unr, WasmValType::I32)?;
            nested_frames.push(ControlFrame {
                kind: 2,
                base_height: stack.len(),
                end_result: res,
                label_type: res,
                unreachable: false,
            });
            (&[], None)
        }
        WasmInstr::Else => {
            if cur.kind != 2 {
                return Err(wasm_mod_err("code", "`else` without matching `if`"));
            }
            if !unr {
                check_frame_exit(stack, base, cur.end_result, "if-then")?;
            }
            stack.truncate(base);
            let top = nested_frames.last_mut().unwrap_or(root_frame);
            top.kind = 3;
            top.unreachable = false;
            (&[], None)
        }
        WasmInstr::End => {
            let Some(ended) = nested_frames.pop() else {
                return Err(wasm_mod_err(
                    "code",
                    "unexpected `end` closing function early",
                ));
            };
            if ended.kind == 2 && ended.end_result.is_some() {
                return Err(wasm_mod_err(
                    "code",
                    "result-producing `if` requires `else` branch",
                ));
            }
            if !unr {
                check_frame_exit(stack, base, ended.end_result, "block")?;
            }
            stack.truncate(base);
            (&[], ended.end_result)
        }
        WasmInstr::Br(depth) | WasmInstr::BrIf(depth) => {
            if matches!(instr, WasmInstr::BrIf(_)) {
                pop_expect(stack, base, unr, WasmValType::I32)?;
            }
            let d = usize::try_from(depth).unwrap_or(usize::MAX);
            let total_frames = nested_frames.len().saturating_add(1);
            let Some(target_idx) = total_frames.checked_sub(d.saturating_add(1)) else {
                return Err(wasm_mod_err(
                    "code",
                    format!("branch depth {depth} exceeds control stack"),
                ));
            };
            let target_ty = if target_idx == 0 {
                root_frame.label_type
            } else {
                nested_frames
                    .get(target_idx.saturating_sub(1))
                    .and_then(|f| f.label_type)
            };
            if let Some(lty) = target_ty {
                pop_expect(stack, base, unr, lty)?;
                if matches!(instr, WasmInstr::BrIf(_)) {
                    stack.push(lty);
                }
            }
            if matches!(instr, WasmInstr::Br(_)) {
                stack.truncate(base);
                nested_frames.last_mut().unwrap_or(root_frame).unreachable = true;
            }
            (&[], None)
        }
        WasmInstr::Return => {
            if let Some(rty) = fn_ret {
                pop_expect(stack, base, unr, rty)?;
            }
            stack.truncate(base);
            nested_frames.last_mut().unwrap_or(root_frame).unreachable = true;
            (&[], None)
        }
        WasmInstr::Call(fidx) | WasmInstr::ReturnCall(fidx) => {
            let fn_pos = usize::try_from(fidx).unwrap_or(usize::MAX);
            let Some(callee_sig) = all_fn_sigs.get(fn_pos) else {
                return Err(wasm_mod_err(
                    "code",
                    format!("call to out-of-bounds func index {fidx}"),
                ));
            };
            for &pty in callee_sig.params.iter().rev() {
                pop_expect(stack, base, unr, pty)?;
            }
            if matches!(instr, WasmInstr::ReturnCall(_)) {
                if callee_sig.results.first().copied() != fn_ret {
                    return Err(wasm_mod_err(
                        "stack",
                        "return_call callee result mismatches caller return type",
                    ));
                }
                stack.truncate(base);
                nested_frames.last_mut().unwrap_or(root_frame).unreachable = true;
            } else {
                stack.extend_from_slice(&callee_sig.results);
            }
            (&[], None)
        }
        WasmInstr::Drop => {
            if stack.len() <= base {
                if !unr {
                    return Err(wasm_mod_err("stack", "drop on empty operand stack"));
                }
            } else {
                let _ = stack.pop();
            }
            (&[], None)
        }
        WasmInstr::Select => {
            pop_expect(stack, base, unr, WasmValType::I32)?;
            if stack.len() >= base.saturating_add(2) {
                let t2 = stack.pop().unwrap_or(WasmValType::I32);
                let t1 = stack.pop().unwrap_or(WasmValType::I32);
                if t1 != t2 {
                    return Err(wasm_mod_err(
                        "stack",
                        "select operands must have identical types",
                    ));
                }
                stack.push(t1);
            } else if !unr {
                return Err(wasm_mod_err("stack", "select stack underflow"));
            }
            (&[], None)
        }
        WasmInstr::LocalGet(local_id) => {
            let slot_pos = usize::try_from(local_id).unwrap_or(usize::MAX);
            let Some(&lty) = local_tys.get(slot_pos) else {
                return Err(wasm_mod_err(
                    "code",
                    format!("local.get out-of-bounds index {local_id}"),
                ));
            };
            (&[], Some(lty))
        }
        WasmInstr::LocalSet(local_id) | WasmInstr::LocalTee(local_id) => {
            let slot_pos = usize::try_from(local_id).unwrap_or(usize::MAX);
            let Some(&lty) = local_tys.get(slot_pos) else {
                return Err(wasm_mod_err(
                    "code",
                    format!("local.set/tee out-of-bounds index {local_id}"),
                ));
            };
            pop_expect(stack, base, unr, lty)?;
            let out = matches!(instr, WasmInstr::LocalTee(_)).then_some(lty);
            (&[], out)
        }
        WasmInstr::GlobalGet(global_id) => {
            let g_pos = usize::try_from(global_id).unwrap_or(usize::MAX);
            let Some(g) = globals.get(g_pos) else {
                return Err(wasm_mod_err(
                    "code",
                    format!("global.get out-of-bounds index {global_id}"),
                ));
            };
            (&[], Some(g.val_type))
        }
        WasmInstr::GlobalSet(global_id) => {
            let g_pos = usize::try_from(global_id).unwrap_or(usize::MAX);
            let Some(g) = globals.get(g_pos) else {
                return Err(wasm_mod_err(
                    "code",
                    format!("global.set out-of-bounds index {global_id}"),
                ));
            };
            if !g.mutable {
                return Err(wasm_mod_err(
                    "code",
                    format!("global.set on immutable global {global_id}"),
                ));
            }
            pop_expect(stack, base, unr, g.val_type)?;
            (&[], None)
        }
        WasmInstr::I32Load { .. } | WasmInstr::I32Eqz | WasmInstr::I32Extend8S => {
            (&[WasmValType::I32], Some(WasmValType::I32))
        }
        WasmInstr::I64Load { .. } | WasmInstr::I64ExtendI32S => {
            (&[WasmValType::I32], Some(WasmValType::I64))
        }
        WasmInstr::F64Load { .. } => (&[WasmValType::I32], Some(WasmValType::F64)),
        WasmInstr::V128Load { .. } | WasmInstr::I32x4Splat => {
            (&[WasmValType::I32], Some(WasmValType::V128))
        }
        WasmInstr::I32Store { .. } => (&[WasmValType::I32, WasmValType::I32], None),
        WasmInstr::I64Store { .. } => (&[WasmValType::I64, WasmValType::I32], None),
        WasmInstr::F64Store { .. } => (&[WasmValType::F64, WasmValType::I32], None),
        WasmInstr::V128Store { .. } => (&[WasmValType::V128, WasmValType::I32], None),
        WasmInstr::MemoryCopy | WasmInstr::MemoryFill => (
            &[WasmValType::I32, WasmValType::I32, WasmValType::I32],
            None,
        ),
        WasmInstr::I32Const(_) => (&[], Some(WasmValType::I32)),
        WasmInstr::I64Const(_) => (&[], Some(WasmValType::I64)),
        WasmInstr::F64Const(_) => (&[], Some(WasmValType::F64)),
        WasmInstr::I32Eq
        | WasmInstr::I32LtS
        | WasmInstr::I32GtS
        | WasmInstr::I32LeS
        | WasmInstr::I32GeS
        | WasmInstr::I32Add
        | WasmInstr::I32Sub
        | WasmInstr::I32Mul
        | WasmInstr::I32DivS
        | WasmInstr::I32And
        | WasmInstr::I32Shl => (
            &[WasmValType::I32, WasmValType::I32],
            Some(WasmValType::I32),
        ),
        WasmInstr::I64Eq | WasmInstr::I64LtS | WasmInstr::I64GtS | WasmInstr::I64LeS => (
            &[WasmValType::I64, WasmValType::I64],
            Some(WasmValType::I32),
        ),
        WasmInstr::I64Add | WasmInstr::I64Sub | WasmInstr::I64Mul | WasmInstr::I64DivS => (
            &[WasmValType::I64, WasmValType::I64],
            Some(WasmValType::I64),
        ),
        WasmInstr::F64Eq | WasmInstr::F64Lt | WasmInstr::F64Le => (
            &[WasmValType::F64, WasmValType::F64],
            Some(WasmValType::I32),
        ),
        WasmInstr::F64Abs
        | WasmInstr::F64Neg
        | WasmInstr::F64Ceil
        | WasmInstr::F64Floor
        | WasmInstr::F64Trunc
        | WasmInstr::F64Sqrt => (&[WasmValType::F64], Some(WasmValType::F64)),
        WasmInstr::F64Add | WasmInstr::F64Sub | WasmInstr::F64Mul | WasmInstr::F64Div => (
            &[WasmValType::F64, WasmValType::F64],
            Some(WasmValType::F64),
        ),
        WasmInstr::I32WrapI64 => (&[WasmValType::I64], Some(WasmValType::I32)),
        WasmInstr::I32TruncSatF64S => (&[WasmValType::F64], Some(WasmValType::I32)),
        WasmInstr::F64x2Splat => (&[WasmValType::F64], Some(WasmValType::V128)),
        WasmInstr::F64x2ExtractLane(lane) => {
            if lane > 1 {
                return Err(wasm_mod_err(
                    "code",
                    format!("f64x2.extract_lane index {lane} > 1"),
                ));
            }
            (&[WasmValType::V128], Some(WasmValType::F64))
        }
        WasmInstr::F64x2ReplaceLane(lane) => {
            if lane > 1 {
                return Err(wasm_mod_err(
                    "code",
                    format!("f64x2.replace_lane index {lane} > 1"),
                ));
            }
            (
                &[WasmValType::F64, WasmValType::V128],
                Some(WasmValType::V128),
            )
        }
        WasmInstr::V128AnyTrue => (&[WasmValType::V128], Some(WasmValType::I32)),
        WasmInstr::F64x2Ceil
        | WasmInstr::F64x2Floor
        | WasmInstr::F64x2Trunc
        | WasmInstr::F64x2Abs
        | WasmInstr::F64x2Neg
        | WasmInstr::F64x2Sqrt => (&[WasmValType::V128], Some(WasmValType::V128)),
        WasmInstr::F64x2Eq
        | WasmInstr::F64x2Lt
        | WasmInstr::F64x2Le
        | WasmInstr::V128And
        | WasmInstr::V128AndNot
        | WasmInstr::V128Or
        | WasmInstr::V128Xor
        | WasmInstr::I32x4Add
        | WasmInstr::I32x4Sub
        | WasmInstr::I32x4Mul
        | WasmInstr::F64x2Add
        | WasmInstr::F64x2Sub
        | WasmInstr::F64x2Mul
        | WasmInstr::F64x2Div
        | WasmInstr::F64x2Pmin
        | WasmInstr::F64x2Pmax => (
            &[WasmValType::V128, WasmValType::V128],
            Some(WasmValType::V128),
        ),
        WasmInstr::V128Bitselect | WasmInstr::F64x2RelaxedMadd | WasmInstr::F64x2RelaxedNmadd => (
            &[WasmValType::V128, WasmValType::V128, WasmValType::V128],
            Some(WasmValType::V128),
        ),
    };
    for &expected in pops {
        pop_expect(stack, base, unr, expected)?;
    }
    if let Some(out_ty) = push_opt {
        stack.push(out_ty);
    }
    Ok(())
}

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
#[allow(clippy::too_many_lines)]
pub fn encode_wasm_module(module: &WasmModule) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(&WASM_MAGIC);
    out.extend_from_slice(&WASM_VERSION);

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
        append_section(1, &sec, &mut out);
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
        append_section(2, &sec, &mut out);
    }

    if !module.funcs.is_empty() {
        let mut sec = Vec::new();
        encode_uleb128_u32(u32::try_from(module.funcs.len()).unwrap_or(0), &mut sec);
        for f in &module.funcs {
            encode_uleb128_u32(f.type_idx, &mut sec);
        }
        append_section(3, &sec, &mut out);
    }

    if let Some(lim) = module.memory {
        let mut sec = Vec::new();
        encode_uleb128_u32(1, &mut sec);
        encode_limits(lim, &mut sec);
        append_section(5, &sec, &mut out);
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
        append_section(6, &sec, &mut out);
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
        append_section(7, &sec, &mut out);
    }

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
        append_section(10, &sec, &mut out);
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
        append_section(11, &sec, &mut out);
    }

    if module.emit_name_section {
        encode_custom_name_section(module, &mut out);
    }

    out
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

/// Encodes a single [`WasmInstr`] into binary opcodes in `out`.
///
/// # Arguments
/// * `instr` - Instruction to encode.
/// * `out` - Destination function-body byte vector.
#[allow(clippy::too_many_lines)]
pub fn encode_instr(instr: WasmInstr, out: &mut Vec<u8>) {
    let bt_byte = |opt: Option<WasmValType>| opt.map_or(0x40, WasmValType::binary_byte);
    match instr {
        WasmInstr::Block(bt) => out.extend_from_slice(&[0x02, bt_byte(bt)]),
        WasmInstr::Loop(bt) => out.extend_from_slice(&[0x03, bt_byte(bt)]),
        WasmInstr::If(bt) => out.extend_from_slice(&[0x04, bt_byte(bt)]),
        WasmInstr::Else => out.push(0x05),
        WasmInstr::End => out.push(0x0B),
        WasmInstr::Br(d) => {
            out.push(0x0C);
            encode_uleb128_u32(d, out);
        }
        WasmInstr::BrIf(d) => {
            out.push(0x0D);
            encode_uleb128_u32(d, out);
        }
        WasmInstr::Return => out.push(0x0F),
        WasmInstr::Call(idx) => {
            out.push(0x10);
            encode_uleb128_u32(idx, out);
        }
        WasmInstr::ReturnCall(idx) => {
            out.push(0x12);
            encode_uleb128_u32(idx, out);
        }
        WasmInstr::Drop => out.push(0x1A),
        WasmInstr::Select => out.push(0x1B),
        WasmInstr::LocalGet(idx) => {
            out.push(0x20);
            encode_uleb128_u32(idx, out);
        }
        WasmInstr::LocalSet(idx) => {
            out.push(0x21);
            encode_uleb128_u32(idx, out);
        }
        WasmInstr::LocalTee(idx) => {
            out.push(0x22);
            encode_uleb128_u32(idx, out);
        }
        WasmInstr::GlobalGet(idx) => {
            out.push(0x23);
            encode_uleb128_u32(idx, out);
        }
        WasmInstr::GlobalSet(idx) => {
            out.push(0x24);
            encode_uleb128_u32(idx, out);
        }
        WasmInstr::I32Load { align, offset } => encode_memarg(0x28, align, offset, out),
        WasmInstr::I64Load { align, offset } => encode_memarg(0x29, align, offset, out),
        WasmInstr::F64Load { align, offset } => encode_memarg(0x2B, align, offset, out),
        WasmInstr::I32Store { align, offset } => encode_memarg(0x36, align, offset, out),
        WasmInstr::I64Store { align, offset } => encode_memarg(0x37, align, offset, out),
        WasmInstr::F64Store { align, offset } => encode_memarg(0x39, align, offset, out),
        WasmInstr::MemoryCopy => out.extend_from_slice(&[0xFC, 0x0A, 0x00, 0x00]),
        WasmInstr::MemoryFill => out.extend_from_slice(&[0xFC, 0x0B, 0x00]),
        WasmInstr::I32Const(v) => {
            out.push(0x41);
            encode_sleb128_i32(v, out);
        }
        WasmInstr::I64Const(v) => {
            out.push(0x42);
            encode_sleb128_i64(v, out);
        }
        WasmInstr::F64Const(v) => {
            out.push(0x44);
            out.extend_from_slice(&v.to_le_bytes());
        }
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
        WasmInstr::V128Load { align, offset } => {
            out.push(0xFD);
            encode_uleb128_u32(0, out);
            encode_uleb128_u32(align, out);
            encode_uleb128_u32(offset, out);
        }
        WasmInstr::V128Store { align, offset } => {
            out.push(0xFD);
            encode_uleb128_u32(11, out);
            encode_uleb128_u32(align, out);
            encode_uleb128_u32(offset, out);
        }
        WasmInstr::I32x4Splat => encode_simd_op(17, out),
        WasmInstr::F64x2Splat => encode_simd_op(20, out),
        WasmInstr::F64x2ExtractLane(lane) => {
            encode_simd_op(33, out);
            out.push(lane);
        }
        WasmInstr::F64x2ReplaceLane(lane) => {
            encode_simd_op(34, out);
            out.push(lane);
        }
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

/// Formats [`WasmMemoryLimits`] as `.wat` limit tokens (`"1"`, `"1 16"`, `"1 16 shared"`).
///
/// # Arguments
/// * `lim` - Memory page limits.
///
/// # Returns
/// Formatted `.wat` limit string.
fn format_limits_wat(lim: WasmMemoryLimits) -> String {
    match (lim.max_pages, lim.shared) {
        (None, _) => format!("{}", lim.min_pages),
        (Some(max_p), false) => format!("{} {max_p}", lim.min_pages),
        (Some(max_p), true) => format!("{} {max_p} shared", lim.min_pages),
    }
}

/// Pretty-prints a [`WasmModule`] in deterministic WebAssembly Text Format (`.wat`).
///
/// # Arguments
/// * `module` - [`WasmModule`] to format.
///
/// # Returns
/// Complete `.wat` module text with line-1 SPDX header and `;;!` module summary.
#[must_use]
pub fn print_wat_module(module: &WasmModule) -> String {
    print_wat_module_correlated(module).0
}

/// Pretty-prints a [`WasmModule`] in deterministic WebAssembly Text Format (`.wat`) and records
/// exact `source_line -> wat_line_range` spans from [`WasmModule::func_instr_lines`].
///
/// # Arguments
/// * `module` - [`WasmModule`] to format.
///
/// # Returns
/// Pair `(wat_text, line_correlations)`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn print_wat_module_correlated(module: &WasmModule) -> (String, LineCorrelationMap) {
    let mut out = String::new();
    let mut corr = LineCorrelationMap::new();
    let _ = writeln!(
        out,
        ";; SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception"
    );
    let _ = writeln!(
        out,
        ";;! Rook Clean-Room WebAssembly Text Module (SIMD128 / Relaxed-SIMD)"
    );
    if let Some(mname) = &module.module_name {
        let _ = writeln!(out, "(module ${mname}");
    } else {
        let _ = writeln!(out, "(module");
    }

    for (idx, sig) in module.types.iter().enumerate() {
        let params = sig
            .params
            .iter()
            .map(|t| t.wat_name())
            .collect::<Vec<_>>()
            .join(" ");
        let results = sig
            .results
            .iter()
            .map(|t| t.wat_name())
            .collect::<Vec<_>>()
            .join(" ");
        let p_clause = if params.is_empty() {
            String::new()
        } else {
            format!(" (param {params})")
        };
        let r_clause = if results.is_empty() {
            String::new()
        } else {
            format!(" (result {results})")
        };
        let _ = writeln!(out, "  (type (;{idx};) (func{p_clause}{r_clause}))");
    }

    for imp in &module.imports {
        match imp.kind {
            WasmImportKind::Func(tidx) => {
                let _ = writeln!(
                    out,
                    "  (import \"{}\" \"{}\" (func (type {tidx})))",
                    imp.module, imp.name
                );
            }
            WasmImportKind::Memory(lim) => {
                let _ = writeln!(
                    out,
                    "  (import \"{}\" \"{}\" (memory {}))",
                    imp.module,
                    imp.name,
                    format_limits_wat(lim)
                );
            }
        }
    }

    if let Some(lim) = module.memory {
        let _ = writeln!(out, "  (memory {})", format_limits_wat(lim));
    }

    for (idx, g) in module.globals.iter().enumerate() {
        let ty_str = if g.mutable {
            format!("(mut {})", g.val_type.wat_name())
        } else {
            g.val_type.wat_name().to_owned()
        };
        let init_kw = if g.val_type == WasmValType::I64 {
            "i64.const"
        } else {
            "i32.const"
        };
        let _ = writeln!(
            out,
            "  (global (;{idx};) {ty_str} ({init_kw} {}))",
            g.init_i32
        );
    }

    for exp in &module.exports {
        let kind_kw = match exp.kind {
            WasmExportKind::Func => "func",
            WasmExportKind::Memory => "memory",
            WasmExportKind::Global => "global",
        };
        let _ = writeln!(out, "  (export \"{}\" ({kind_kw} {}))", exp.name, exp.index);
    }

    let mut line_cursor = OutputLineCursor::new();
    for (f_idx, f) in module.funcs.iter().enumerate() {
        let fn_lines = module.func_instr_lines.get(f_idx);
        let _ = writeln!(out, "  (func ${} (type {})", f.debug_name, f.type_idx);
        if !f.locals.is_empty() {
            let locs = f
                .locals
                .iter()
                .map(|t| t.wat_name())
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(out, "    (local {locs})");
        }
        let mut indent: usize = 4;
        for (i_idx, &instr) in f.body.iter().enumerate() {
            if matches!(instr, WasmInstr::Else | WasmInstr::End) {
                indent = indent.saturating_sub(2);
            }
            let pad = " ".repeat(indent);
            let wat_line = line_cursor.next_line_1based(&out);
            if let Some(&src_line) = fn_lines.and_then(|m| m.get(&i_idx)) {
                let _ = writeln!(out, "{pad}{} ;; @line {src_line}", format_instr_wat(instr));
                record_line_correlation(&mut corr, src_line, wat_line, wat_line);
            } else {
                let _ = writeln!(out, "{pad}{}", format_instr_wat(instr));
            }
            if matches!(
                instr,
                WasmInstr::Block(_) | WasmInstr::Loop(_) | WasmInstr::If(_) | WasmInstr::Else
            ) {
                indent = indent.saturating_add(2);
            }
        }
        let _ = writeln!(out, "  )");
    }

    for seg in &module.data_segments {
        let mut escaped = String::with_capacity(seg.bytes.len().saturating_mul(3));
        for &b in &seg.bytes {
            let _ = write!(escaped, "\\{b:02x}");
        }
        let _ = writeln!(out, "  (data (i32.const {}) \"{escaped}\")", seg.offset);
    }

    let _ = writeln!(out, ")");
    (out, corr)
}

/// Formats a single [`WasmInstr`] into its canonical `.wat` mnemonic text.
///
/// # Arguments
/// * `instr` - Instruction to format.
///
/// # Returns
/// Single-line `.wat` instruction string.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn format_instr_wat(instr: WasmInstr) -> String {
    let bt_str = |opt: Option<WasmValType>| {
        opt.map_or_else(String::new, |t| format!(" (result {})", t.wat_name()))
    };
    let memarg_str = |op: &str, align_log2: u32, offset: u32| {
        let byte_align = 1_u32.checked_shl(align_log2).unwrap_or(1);
        if offset == 0 {
            format!("{op} align={byte_align}")
        } else {
            format!("{op} offset={offset} align={byte_align}")
        }
    };
    match instr {
        WasmInstr::Block(bt) => format!("block{}", bt_str(bt)),
        WasmInstr::Loop(bt) => format!("loop{}", bt_str(bt)),
        WasmInstr::If(bt) => format!("if{}", bt_str(bt)),
        WasmInstr::Else => "else".to_owned(),
        WasmInstr::End => "end".to_owned(),
        WasmInstr::Br(d) => format!("br {d}"),
        WasmInstr::BrIf(d) => format!("br_if {d}"),
        WasmInstr::Return => "return".to_owned(),
        WasmInstr::Call(idx) => format!("call {idx}"),
        WasmInstr::ReturnCall(idx) => format!("return_call {idx}"),
        WasmInstr::Drop => "drop".to_owned(),
        WasmInstr::Select => "select".to_owned(),
        WasmInstr::LocalGet(idx) => format!("local.get {idx}"),
        WasmInstr::LocalSet(idx) => format!("local.set {idx}"),
        WasmInstr::LocalTee(idx) => format!("local.tee {idx}"),
        WasmInstr::GlobalGet(idx) => format!("global.get {idx}"),
        WasmInstr::GlobalSet(idx) => format!("global.set {idx}"),
        WasmInstr::I32Load { align, offset } => memarg_str("i32.load", align, offset),
        WasmInstr::I64Load { align, offset } => memarg_str("i64.load", align, offset),
        WasmInstr::F64Load { align, offset } => memarg_str("f64.load", align, offset),
        WasmInstr::I32Store { align, offset } => memarg_str("i32.store", align, offset),
        WasmInstr::I64Store { align, offset } => memarg_str("i64.store", align, offset),
        WasmInstr::F64Store { align, offset } => memarg_str("f64.store", align, offset),
        WasmInstr::MemoryCopy => "memory.copy".to_owned(),
        WasmInstr::MemoryFill => "memory.fill".to_owned(),
        WasmInstr::I32Const(v) => format!("i32.const {v}"),
        WasmInstr::I64Const(v) => format!("i64.const {v}"),
        WasmInstr::F64Const(v) => {
            if v.is_nan() {
                format!("f64.const nan:0x{:x}", v.to_bits() & 0x000F_FFFF_FFFF_FFFF)
            } else if v == f64::INFINITY {
                "f64.const inf".to_owned()
            } else if v == f64::NEG_INFINITY {
                "f64.const -inf".to_owned()
            } else {
                format!("f64.const {v:?}")
            }
        }
        WasmInstr::I32Eqz => "i32.eqz".to_owned(),
        WasmInstr::I32Eq => "i32.eq".to_owned(),
        WasmInstr::I32LtS => "i32.lt_s".to_owned(),
        WasmInstr::I32GtS => "i32.gt_s".to_owned(),
        WasmInstr::I32LeS => "i32.le_s".to_owned(),
        WasmInstr::I32GeS => "i32.ge_s".to_owned(),
        WasmInstr::I32Add => "i32.add".to_owned(),
        WasmInstr::I32Sub => "i32.sub".to_owned(),
        WasmInstr::I32Mul => "i32.mul".to_owned(),
        WasmInstr::I32DivS => "i32.div_s".to_owned(),
        WasmInstr::I32And => "i32.and".to_owned(),
        WasmInstr::I32Shl => "i32.shl".to_owned(),
        WasmInstr::I64Eq => "i64.eq".to_owned(),
        WasmInstr::I64LtS => "i64.lt_s".to_owned(),
        WasmInstr::I64GtS => "i64.gt_s".to_owned(),
        WasmInstr::I64LeS => "i64.le_s".to_owned(),
        WasmInstr::I64Add => "i64.add".to_owned(),
        WasmInstr::I64Sub => "i64.sub".to_owned(),
        WasmInstr::I64Mul => "i64.mul".to_owned(),
        WasmInstr::I64DivS => "i64.div_s".to_owned(),
        WasmInstr::F64Eq => "f64.eq".to_owned(),
        WasmInstr::F64Lt => "f64.lt".to_owned(),
        WasmInstr::F64Le => "f64.le".to_owned(),
        WasmInstr::F64Abs => "f64.abs".to_owned(),
        WasmInstr::F64Neg => "f64.neg".to_owned(),
        WasmInstr::F64Ceil => "f64.ceil".to_owned(),
        WasmInstr::F64Floor => "f64.floor".to_owned(),
        WasmInstr::F64Trunc => "f64.trunc".to_owned(),
        WasmInstr::F64Sqrt => "f64.sqrt".to_owned(),
        WasmInstr::F64Add => "f64.add".to_owned(),
        WasmInstr::F64Sub => "f64.sub".to_owned(),
        WasmInstr::F64Mul => "f64.mul".to_owned(),
        WasmInstr::F64Div => "f64.div".to_owned(),
        WasmInstr::I32WrapI64 => "i32.wrap_i64".to_owned(),
        WasmInstr::I64ExtendI32S => "i64.extend_i32_s".to_owned(),
        WasmInstr::I32Extend8S => "i32.extend8_s".to_owned(),
        WasmInstr::I32TruncSatF64S => "i32.trunc_sat_f64_s".to_owned(),
        WasmInstr::V128Load { align, offset } => memarg_str("v128.load", align, offset),
        WasmInstr::V128Store { align, offset } => memarg_str("v128.store", align, offset),
        WasmInstr::I32x4Splat => "i32x4.splat".to_owned(),
        WasmInstr::F64x2Splat => "f64x2.splat".to_owned(),
        WasmInstr::F64x2ExtractLane(lane) => format!("f64x2.extract_lane {lane}"),
        WasmInstr::F64x2ReplaceLane(lane) => format!("f64x2.replace_lane {lane}"),
        WasmInstr::F64x2Eq => "f64x2.eq".to_owned(),
        WasmInstr::F64x2Lt => "f64x2.lt".to_owned(),
        WasmInstr::F64x2Le => "f64x2.le".to_owned(),
        WasmInstr::V128And => "v128.and".to_owned(),
        WasmInstr::V128AndNot => "v128.andnot".to_owned(),
        WasmInstr::V128Or => "v128.or".to_owned(),
        WasmInstr::V128Xor => "v128.xor".to_owned(),
        WasmInstr::V128Bitselect => "v128.bitselect".to_owned(),
        WasmInstr::V128AnyTrue => "v128.any_true".to_owned(),
        WasmInstr::F64x2Ceil => "f64x2.ceil".to_owned(),
        WasmInstr::F64x2Floor => "f64x2.floor".to_owned(),
        WasmInstr::F64x2Trunc => "f64x2.trunc".to_owned(),
        WasmInstr::I32x4Add => "i32x4.add".to_owned(),
        WasmInstr::I32x4Sub => "i32x4.sub".to_owned(),
        WasmInstr::I32x4Mul => "i32x4.mul".to_owned(),
        WasmInstr::F64x2Abs => "f64x2.abs".to_owned(),
        WasmInstr::F64x2Neg => "f64x2.neg".to_owned(),
        WasmInstr::F64x2Sqrt => "f64x2.sqrt".to_owned(),
        WasmInstr::F64x2Add => "f64x2.add".to_owned(),
        WasmInstr::F64x2Sub => "f64x2.sub".to_owned(),
        WasmInstr::F64x2Mul => "f64x2.mul".to_owned(),
        WasmInstr::F64x2Div => "f64x2.div".to_owned(),
        WasmInstr::F64x2Pmin => "f64x2.pmin".to_owned(),
        WasmInstr::F64x2Pmax => "f64x2.pmax".to_owned(),
        WasmInstr::F64x2RelaxedMadd => "f64x2.relaxed_madd".to_owned(),
        WasmInstr::F64x2RelaxedNmadd => "f64x2.relaxed_nmadd".to_owned(),
    }
}

/// Pluggable host callback port for self-hosting in-browser / V8 shared-memory WebAssembly JIT.
///
/// Allows `rook-wasm` to compile a hot vector or scalar kernel into a `< 2 KiB` `.wasm` module
/// importing `(import "env" "memory" (memory ...))`, pass the bytes to the host JavaScript
/// `new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: { memory } })` loader, and
/// invoke the compiled native SIMD function directly over `rook-wasm`'s own linear memory with
/// zero buffer copies.
pub trait SharedMemoryWasmJitPort {
    /// Compiles and executes an exported shared-memory kernel over `wasm_bytes`.
    ///
    /// # Arguments
    /// * `wasm_bytes` - Validated `.wasm` module importing `("env", "memory")`.
    /// * `export_name` - Exported kernel symbol name (e.g., `"rook_jit_kernel"`).
    /// * `out_ptr` - Destination 32-bit byte offset in shared linear memory.
    /// * `in_ptrs` - Input 32-bit byte offsets in shared linear memory (`1..=4` slices).
    /// * `elem_len` - Number of elements to process.
    ///
    /// # Returns
    /// `Ok(out_ptr)` on successful kernel execution.
    ///
    /// # Errors
    /// Returns [`RookError::WasmRuntimeExecFailed`] (`E0909`) if host compilation or execution traps.
    fn instantiate_and_run_simd_kernel(
        &mut self,
        wasm_bytes: &[u8],
        export_name: &str,
        out_ptr: u32,
        in_ptrs: &[u32],
        elem_len: u32,
    ) -> RookResult<u32>;
}

/// Emits a validated `< 2 KiB` `.wasm` SIMD128 kernel importing `("env", "memory")` for in-browser JIT.
///
/// Exported signature: `(func (export "<export_name>") (param $out i32) (param $in0.. i32) (param $len i32) (result i32))`
/// returning `$out` after computing `elem_len` elements via `v128` (`f64x2` / `i32x4`) + scalar remainder.
///
/// # Arguments
/// * `export_name` - Exported kernel function name.
/// * `kernel` - [`ElementalKernelOp`] (`Add`, `Sub`, `Mul`, `Div`, `Fma`, `Fms`, `SubAdd`, `ScaledMulAdd`, `SumSq2`, `Sqrt`).
/// * `elem` - Element scalar type (`F64` or `I32`).
/// * `min_pages` - Minimum imported linear-memory page count (`>= 1`).
/// * `relaxed_simd` - When `true`, lowers `Fma`/`Fms`/`ScaledMulAdd`/`SumSq2` via `f64x2.relaxed_madd`.
///
/// # Returns
/// Validated [`TypedWasmModule<Validated>`] ready for `.encode_binary()` or `.print_wat()`.
///
/// # Errors
/// Returns [`RookError::WasmModuleInvalid`] (`E0905`) if `elem` is not `F64` or `I32`.
pub fn emit_shared_memory_simd_kernel_wasm(
    export_name: &str,
    kernel: ElementalKernelOp,
    elem: MlirElemTy,
    min_pages: u32,
    relaxed_simd: bool,
) -> RookResult<TypedWasmModule<Validated>> {
    let is_f64 = match elem {
        MlirElemTy::F64 => true,
        MlirElemTy::I32 => false,
        MlirElemTy::I1 | MlirElemTy::I8 | MlirElemTy::I64 => {
            return Err(wasm_mod_err(
                "lower",
                format!("unsupported SIMD JIT element type '{}'", elem.as_str()),
            ));
        }
    };
    if !is_f64
        && !matches!(
            kernel,
            ElementalKernelOp::Add | ElementalKernelOp::Sub | ElementalKernelOp::Mul
        )
    {
        return Err(wasm_mod_err(
            "lower",
            format!(
                "integer i32x4 SIMD kernel does not support '{}'",
                kernel.as_str()
            ),
        ));
    }
    let arity: u32 = match kernel {
        ElementalKernelOp::Sqrt => 1,
        ElementalKernelOp::Add
        | ElementalKernelOp::Sub
        | ElementalKernelOp::Mul
        | ElementalKernelOp::Div
        | ElementalKernelOp::SumSq2 => 2,
        ElementalKernelOp::Fma | ElementalKernelOp::Fms | ElementalKernelOp::SubAdd => 3,
        ElementalKernelOp::ScaledMulAdd => 4,
    };

    // Params: [out_ptr, in0..in_{arity-1}, len]
    let total_params = usize::try_from(arity.saturating_add(2)).unwrap_or(3);
    let mut module = WasmModule {
        module_name: Some("rook_simd_jit".to_owned()),
        imports: vec![WasmImport {
            module: "env".to_owned(),
            name: "memory".to_owned(),
            kind: WasmImportKind::Memory(WasmMemoryLimits {
                min_pages: min_pages.max(1),
                max_pages: None,
                shared: false,
            }),
        }],
        exports: vec![WasmExport {
            name: export_name.to_owned(),
            kind: WasmExportKind::Func,
            index: 0,
        }],
        emit_name_section: false,
        ..WasmModule::default()
    };
    let sig = WasmFuncType {
        params: vec![WasmValType::I32; total_params],
        results: vec![WasmValType::I32],
    };
    let tidx = module.intern_type(sig);

    let len_local = arity.saturating_add(1);
    let idx_local = arity.saturating_add(2);
    let vec_end_local = arity.saturating_add(3);
    let tmp_v128_local = arity.saturating_add(4);
    let tmp_f64_local = arity.saturating_add(5);

    let mut body = Vec::with_capacity(96);
    let in_locals: Vec<u32> = (1..=arity).collect();
    append_raw_simd_strip_loop(
        &mut body,
        kernel,
        is_f64,
        relaxed_simd,
        0,
        &in_locals,
        len_local,
        (idx_local, vec_end_local, tmp_v128_local, tmp_f64_local),
    );
    body.push(WasmInstr::LocalGet(0));

    module.funcs.push(WasmDefinedFunc {
        debug_name: export_name.to_owned(),
        type_idx: tidx,
        locals: vec![
            WasmValType::I32,
            WasmValType::I32,
            WasmValType::V128,
            WasmValType::F64,
        ],
        body,
    });
    TypedWasmModule::new(module).validate()
}

/// Appends a strip-mined `v128` (`f64x2` / `i32x4`) main loop + scalar remainder epilogue into `body`.
///
/// # Arguments
/// * `body` - Destination [`WasmInstr`] buffer.
/// * `kernel` - [`ElementalKernelOp`].
/// * `is_f64` - `true` for `f64x2`, `false` for `i32x4`.
/// * `relaxed_simd` - `true` to emit `f64x2.relaxed_madd` on multiply-add kernels.
/// * `out_ptr_local` - Local index holding destination 32-bit byte pointer.
/// * `in_ptr_locals` - Local indices holding input 32-bit byte pointers (`1..=4`).
/// * `len_local` - Local index holding `i32` element count.
/// * `scratch` - Tuple `(idx_i32, vec_end_i32, tmp_v128, tmp_f64)` scratch local indices.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) fn append_raw_simd_strip_loop(
    body: &mut Vec<WasmInstr>,
    kernel: ElementalKernelOp,
    is_f64: bool,
    relaxed_simd: bool,
    out_ptr_local: u32,
    in_ptr_locals: &[u32],
    len_local: u32,
    scratch: (u32, u32, u32, u32),
) {
    let (idx_local, vec_end_local, tmp_v128, tmp_f64) = scratch;
    let lanes_i32: i32 = if is_f64 { 2 } else { 4 };
    let mask_i32: i32 = if is_f64 { -2 } else { -4 };
    let shift_i32: i32 = if is_f64 { 3 } else { 2 };
    let in_loc = |pos: usize| in_ptr_locals.get(pos).copied().unwrap_or(out_ptr_local);

    body.push(WasmInstr::I32Const(0));
    body.push(WasmInstr::LocalSet(idx_local));
    body.push(WasmInstr::LocalGet(len_local));
    body.push(WasmInstr::I32Const(mask_i32));
    body.push(WasmInstr::I32And);
    body.push(WasmInstr::LocalSet(vec_end_local));

    // Vector loop: while (idx < vec_end)
    body.push(WasmInstr::Block(None));
    body.push(WasmInstr::Loop(None));
    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::LocalGet(vec_end_local));
    body.push(WasmInstr::I32GeS);
    body.push(WasmInstr::BrIf(1));

    // Push destination byte address `out_ptr + (idx << shift)`
    push_elem_addr(body, out_ptr_local, idx_local, shift_i32);
    emit_simd_vec_expr(
        body,
        kernel,
        is_f64,
        relaxed_simd,
        [in_loc(0), in_loc(1), in_loc(2), in_loc(3)],
        idx_local,
        shift_i32,
        tmp_v128,
    );
    body.push(WasmInstr::V128Store {
        align: 3,
        offset: 0,
    });

    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::I32Const(lanes_i32));
    body.push(WasmInstr::I32Add);
    body.push(WasmInstr::LocalSet(idx_local));
    body.push(WasmInstr::Br(0));
    body.push(WasmInstr::End);
    body.push(WasmInstr::End);

    // Scalar remainder loop: while (idx < len)
    body.push(WasmInstr::Block(None));
    body.push(WasmInstr::Loop(None));
    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::LocalGet(len_local));
    body.push(WasmInstr::I32GeS);
    body.push(WasmInstr::BrIf(1));

    push_elem_addr(body, out_ptr_local, idx_local, shift_i32);
    emit_simd_rem_scalar_expr(
        body,
        kernel,
        is_f64,
        [in_loc(0), in_loc(1), in_loc(2), in_loc(3)],
        idx_local,
        shift_i32,
        tmp_f64,
    );
    if is_f64 {
        body.push(WasmInstr::F64Store {
            align: 3,
            offset: 0,
        });
    } else {
        body.push(WasmInstr::I32Store {
            align: 2,
            offset: 0,
        });
    }

    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::I32Const(1));
    body.push(WasmInstr::I32Add);
    body.push(WasmInstr::LocalSet(idx_local));
    body.push(WasmInstr::Br(0));
    body.push(WasmInstr::End);
    body.push(WasmInstr::End);
}

/// Pushes `base_ptr + (idx << elem_shift)` onto the WebAssembly operand stack.
///
/// # Arguments
/// * `body` - Destination instruction vector.
/// * `base_local` - Base byte pointer local.
/// * `idx_local` - Element index local.
/// * `elem_shift` - Byte-stride shift (`3` for `f64`, `2` for `i32`).
fn push_elem_addr(body: &mut Vec<WasmInstr>, base_local: u32, idx_local: u32, elem_shift: i32) {
    body.push(WasmInstr::LocalGet(base_local));
    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::I32Const(elem_shift));
    body.push(WasmInstr::I32Shl);
    body.push(WasmInstr::I32Add);
}

/// Loads one `v128` vector from `base_local + (idx_local << elem_shift)`.
///
/// # Arguments
/// * `body` - Destination instruction vector.
/// * `base_local` - Input slice pointer local.
/// * `idx_local` - Element index local.
/// * `elem_shift` - Byte-stride shift (`3` or `2`).
fn push_v128_at(body: &mut Vec<WasmInstr>, base_local: u32, idx_local: u32, elem_shift: i32) {
    push_elem_addr(body, base_local, idx_local, elem_shift);
    body.push(WasmInstr::V128Load {
        align: 3,
        offset: 0,
    });
}

/// Emits the `v128` vector expression for `kernel` onto `body`.
///
/// # Arguments
/// * `body` - Destination instruction vector.
/// * `kernel` - [`ElementalKernelOp`].
/// * `is_f64` - `true` for `f64x2`, `false` for `i32x4`.
/// * `relaxed_simd` - `true` to use `f64x2.relaxed_madd`.
/// * `ins` - Four input pointer locals.
/// * `idx_local` - Current element index local.
/// * `shift` - Byte-stride shift.
/// * `tmp_v128` - Scratch `v128` local for `SumSq2` squaring.
#[allow(clippy::too_many_arguments)]
fn emit_simd_vec_expr(
    body: &mut Vec<WasmInstr>,
    kernel: ElementalKernelOp,
    is_f64: bool,
    relaxed_simd: bool,
    ins: [u32; 4],
    idx_local: u32,
    shift: i32,
    tmp_v128: u32,
) {
    let [in0, in1, in2, in3] = ins;
    match (kernel, is_f64) {
        (ElementalKernelOp::Add, true) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Add);
        }
        (ElementalKernelOp::Add, false) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::I32x4Add);
        }
        (ElementalKernelOp::Sub, true) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Sub);
        }
        (ElementalKernelOp::Sub, false) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::I32x4Sub);
        }
        (ElementalKernelOp::Mul, true) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Mul);
        }
        (ElementalKernelOp::Mul, false) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::I32x4Mul);
        }
        (ElementalKernelOp::Div, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Div);
        }
        (ElementalKernelOp::Sqrt, _) => {
            push_v128_at(body, in0, idx_local, shift);
            body.push(WasmInstr::F64x2Sqrt);
        }
        (ElementalKernelOp::Fma, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            if relaxed_simd {
                push_v128_at(body, in2, idx_local, shift);
                body.push(WasmInstr::F64x2RelaxedMadd);
            } else {
                body.push(WasmInstr::F64x2Mul);
                push_v128_at(body, in2, idx_local, shift);
                body.push(WasmInstr::F64x2Add);
            }
        }
        (ElementalKernelOp::Fms, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            if relaxed_simd {
                push_v128_at(body, in2, idx_local, shift);
                body.push(WasmInstr::F64x2Neg);
                body.push(WasmInstr::F64x2RelaxedMadd);
            } else {
                body.push(WasmInstr::F64x2Mul);
                push_v128_at(body, in2, idx_local, shift);
                body.push(WasmInstr::F64x2Sub);
            }
        }
        (ElementalKernelOp::SubAdd, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Sub);
            push_v128_at(body, in2, idx_local, shift);
            body.push(WasmInstr::F64x2Add);
        }
        (ElementalKernelOp::ScaledMulAdd, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Mul);
            push_v128_at(body, in2, idx_local, shift);
            if relaxed_simd {
                push_v128_at(body, in3, idx_local, shift);
                body.push(WasmInstr::F64x2RelaxedMadd);
            } else {
                body.push(WasmInstr::F64x2Mul);
                push_v128_at(body, in3, idx_local, shift);
                body.push(WasmInstr::F64x2Add);
            }
        }
        (ElementalKernelOp::SumSq2, _) => {
            push_v128_at(body, in0, idx_local, shift);
            body.push(WasmInstr::LocalTee(tmp_v128));
            body.push(WasmInstr::LocalGet(tmp_v128));
            body.push(WasmInstr::F64x2Mul);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::LocalTee(tmp_v128));
            body.push(WasmInstr::LocalGet(tmp_v128));
            body.push(WasmInstr::F64x2Mul);
            body.push(WasmInstr::F64x2Add);
        }
    }
}

/// Emits the scalar remainder expression for `kernel` onto `body`.
///
/// # Arguments
/// * `body` - Destination instruction vector.
/// * `kernel` - [`ElementalKernelOp`].
/// * `is_f64` - `true` for `f64`, `false` for `i32`.
/// * `ins` - Four input pointer locals.
/// * `idx_local` - Current element index local.
/// * `shift` - Byte-stride shift.
/// * `tmp_f64` - Scratch `f64` local for `SumSq2` squaring.
fn emit_simd_rem_scalar_expr(
    body: &mut Vec<WasmInstr>,
    kernel: ElementalKernelOp,
    is_f64: bool,
    ins: [u32; 4],
    idx_local: u32,
    shift: i32,
    tmp_f64: u32,
) {
    let [in0, in1, in2, in3] = ins;
    let load_sc = |b: &mut Vec<WasmInstr>, ptr_loc: u32| {
        push_elem_addr(b, ptr_loc, idx_local, shift);
        if is_f64 {
            b.push(WasmInstr::F64Load {
                align: 3,
                offset: 0,
            });
        } else {
            b.push(WasmInstr::I32Load {
                align: 2,
                offset: 0,
            });
        }
    };
    match (kernel, is_f64) {
        (ElementalKernelOp::Add, true) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Add);
        }
        (ElementalKernelOp::Add, false) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::I32Add);
        }
        (ElementalKernelOp::Sub, true) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Sub);
        }
        (ElementalKernelOp::Sub, false) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::I32Sub);
        }
        (ElementalKernelOp::Mul, true) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Mul);
        }
        (ElementalKernelOp::Mul, false) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::I32Mul);
        }
        (ElementalKernelOp::Div, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Div);
        }
        (ElementalKernelOp::Sqrt, _) => {
            load_sc(body, in0);
            body.push(WasmInstr::F64Sqrt);
        }
        (ElementalKernelOp::Fma, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Mul);
            load_sc(body, in2);
            body.push(WasmInstr::F64Add);
        }
        (ElementalKernelOp::Fms, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Mul);
            load_sc(body, in2);
            body.push(WasmInstr::F64Sub);
        }
        (ElementalKernelOp::SubAdd, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Sub);
            load_sc(body, in2);
            body.push(WasmInstr::F64Add);
        }
        (ElementalKernelOp::ScaledMulAdd, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Mul);
            load_sc(body, in2);
            body.push(WasmInstr::F64Mul);
            load_sc(body, in3);
            body.push(WasmInstr::F64Add);
        }
        (ElementalKernelOp::SumSq2, _) => {
            load_sc(body, in0);
            body.push(WasmInstr::LocalTee(tmp_f64));
            body.push(WasmInstr::LocalGet(tmp_f64));
            body.push(WasmInstr::F64Mul);
            load_sc(body, in1);
            body.push(WasmInstr::LocalTee(tmp_f64));
            body.push(WasmInstr::LocalGet(tmp_f64));
            body.push(WasmInstr::F64Mul);
            body.push(WasmInstr::F64Add);
        }
    }
}
