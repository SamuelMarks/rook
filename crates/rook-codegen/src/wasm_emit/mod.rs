// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust `.wasm` & `.wat` `SIMD128` encoder and validator (`rook-codegen::wasm_emit`).
//!
//! Encodes W3C WebAssembly 2.0/3.0 modules (`\0asm\x01\0\0\0`) including `ULEB128`/`SLEB128`,
//! `sign-ext`, `nontrapping-fptoint`, `bulk-memory`, `SIMD128` (`v128` `f64x2` / `i32x4`),
//! `Relaxed-SIMD` (`f64x2.relaxed_madd`), `Tail-Call` (`return_call`), `@ROOK_BUNDLE` data
//! segments, deterministic `.wat` disassembly, typestate validation, and shared-memory JIT kernels.

/// W3C WebAssembly 2.0 binary section and opcode encoder.
mod binary_encoder;
/// `WasmInstr` enum and deterministic `.wat` disassembly printer with `LineCorrelationMap` spans.
mod opcodes_wat;
/// Shared-memory `< 2 KiB` `SIMD128` JIT kernel emitter and `SharedMemoryWasmJitPort` trait.
mod simd_jit;
/// Pure-Rust operand/control-frame stack typechecker and structural `.wasm` module validator.
mod validator;

pub use binary_encoder::{encode_instr, encode_wasm_module};
pub use opcodes_wat::{WasmInstr, format_instr_wat, print_wat_module, print_wat_module_correlated};
pub use simd_jit::{SharedMemoryWasmJitPort, emit_shared_memory_simd_kernel_wasm};
pub(crate) use simd_jit::{SimdStripLoopSpec, append_raw_simd_strip_loop};
pub use validator::{validate_wasm_binary_header, validate_wasm_module};

use crate::line_corr::LineCorrelationMap;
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
        validator::validate_wasm_module_ir(&self.module)?;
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
