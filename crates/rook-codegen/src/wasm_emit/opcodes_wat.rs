// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! WebAssembly `WasmInstr` IR and deterministic `.wat` disassembly printer (`rook-codegen::wasm_emit::opcodes_wat`).

use super::{WasmExportKind, WasmImportKind, WasmMemoryLimits, WasmModule, WasmValType};
use crate::line_corr::{LineCorrelationMap, OutputLineCursor, record_line_correlation};
use core::fmt::Write as _;
use std::borrow::Cow;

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

    print_wat_declarations(module, &mut out);
    print_wat_funcs_and_data(module, &mut out, &mut corr);

    let _ = writeln!(out, ")");
    (out, corr)
}

/// Appends `.wat` `(type ...)`, `(import ...)`, `(memory ...)`, `(global ...)`, and `(export ...)` declarations.
///
/// # Arguments
/// * `module` - [`WasmModule`] to inspect.
/// * `out` - Destination `.wat` buffer.
fn print_wat_declarations(module: &WasmModule, out: &mut String) {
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
}

/// Appends `.wat` `(func ...)` bodies (with `;; @line` correlation recording) and `(data ...)` segments.
///
/// # Arguments
/// * `module` - [`WasmModule`] to format.
/// * `out` - Destination `.wat` buffer.
/// * `corr` - Mutable [`LineCorrelationMap`] accumulator.
fn print_wat_funcs_and_data(module: &WasmModule, out: &mut String, corr: &mut LineCorrelationMap) {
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
            let wat_line = line_cursor.next_line_1based(out);
            if let Some(&src_line) = fn_lines.and_then(|m| m.get(&i_idx)) {
                let _ = writeln!(out, "{pad}{} ;; @line {src_line}", format_instr_wat(instr));
                record_line_correlation(corr, src_line, wat_line, wat_line);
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
}

/// Formats a structured control header (`block`, `loop`, `if`) with optional `(result <ty>)`.
///
/// # Arguments
/// * `kw` - Control keyword (`"block"`, `"loop"`, `"if"`).
/// * `bt` - Optional block result [`WasmValType`].
///
/// # Returns
/// Owned `.wat` header string.
fn fmt_bt(kw: &'static str, bt: Option<WasmValType>) -> Cow<'static, str> {
    bt.map_or(Cow::Borrowed(kw), |t| {
        Cow::Owned(format!("{kw} (result {})", t.wat_name()))
    })
}

/// Formats a load/store mnemonic with `offset=<offset>` and `align=<2^align_log2>`.
///
/// # Arguments
/// * `op` - Mnemonic (`"i32.load"`, `"v128.store"`, etc.).
/// * `align_log2` - Log2 alignment.
/// * `offset` - Static byte offset.
///
/// # Returns
/// Owned `.wat` instruction string.
fn fmt_mem(op: &str, align_log2: u32, offset: u32) -> Cow<'static, str> {
    let byte_align = 1_u32.checked_shl(align_log2).unwrap_or(1);
    if offset == 0 {
        Cow::Owned(format!("{op} align={byte_align}"))
    } else {
        Cow::Owned(format!("{op} offset={offset} align={byte_align}"))
    }
}

/// Formats `f64.const` handling IEEE-754 `NaN` payloads (`nan:0x...`), `inf`, `-inf`, and finite floats.
///
/// # Arguments
/// * `v` - `f64` immediate value.
///
/// # Returns
/// `.wat` `f64.const` token.
fn fmt_f64_const(v: f64) -> Cow<'static, str> {
    if v.is_nan() {
        Cow::Owned(format!(
            "f64.const nan:0x{:x}",
            v.to_bits() & 0x000F_FFFF_FFFF_FFFF
        ))
    } else if v == f64::INFINITY {
        Cow::Borrowed("f64.const inf")
    } else if v == f64::NEG_INFINITY {
        Cow::Borrowed("f64.const -inf")
    } else {
        Cow::Owned(format!("f64.const {v:?}"))
    }
}

/// Formats a single [`WasmInstr`] into its canonical `.wat` mnemonic text.
///
/// # Arguments
/// * `instr` - Instruction to format.
///
/// # Returns
/// Single-line `.wat` instruction string.
#[must_use]
pub fn format_instr_wat(instr: WasmInstr) -> String {
    let cow: Cow<'static, str> = match instr {
        WasmInstr::Block(bt) => fmt_bt("block", bt),
        WasmInstr::Loop(bt) => fmt_bt("loop", bt),
        WasmInstr::If(bt) => fmt_bt("if", bt),
        WasmInstr::Else => Cow::Borrowed("else"),
        WasmInstr::End => Cow::Borrowed("end"),
        WasmInstr::Br(d) => Cow::Owned(format!("br {d}")),
        WasmInstr::BrIf(d) => Cow::Owned(format!("br_if {d}")),
        WasmInstr::Return => Cow::Borrowed("return"),
        WasmInstr::Call(idx) => Cow::Owned(format!("call {idx}")),
        WasmInstr::ReturnCall(idx) => Cow::Owned(format!("return_call {idx}")),
        WasmInstr::Drop => Cow::Borrowed("drop"),
        WasmInstr::Select => Cow::Borrowed("select"),
        WasmInstr::LocalGet(idx) => Cow::Owned(format!("local.get {idx}")),
        WasmInstr::LocalSet(idx) => Cow::Owned(format!("local.set {idx}")),
        WasmInstr::LocalTee(idx) => Cow::Owned(format!("local.tee {idx}")),
        WasmInstr::GlobalGet(idx) => Cow::Owned(format!("global.get {idx}")),
        WasmInstr::GlobalSet(idx) => Cow::Owned(format!("global.set {idx}")),
        WasmInstr::I32Load { align, offset } => fmt_mem("i32.load", align, offset),
        WasmInstr::I64Load { align, offset } => fmt_mem("i64.load", align, offset),
        WasmInstr::F64Load { align, offset } => fmt_mem("f64.load", align, offset),
        WasmInstr::I32Store { align, offset } => fmt_mem("i32.store", align, offset),
        WasmInstr::I64Store { align, offset } => fmt_mem("i64.store", align, offset),
        WasmInstr::F64Store { align, offset } => fmt_mem("f64.store", align, offset),
        WasmInstr::MemoryCopy => Cow::Borrowed("memory.copy"),
        WasmInstr::MemoryFill => Cow::Borrowed("memory.fill"),
        WasmInstr::I32Const(v) => Cow::Owned(format!("i32.const {v}")),
        WasmInstr::I64Const(v) => Cow::Owned(format!("i64.const {v}")),
        WasmInstr::F64Const(v) => fmt_f64_const(v),
        WasmInstr::I32Eqz => Cow::Borrowed("i32.eqz"),
        WasmInstr::I32Eq => Cow::Borrowed("i32.eq"),
        WasmInstr::I32LtS => Cow::Borrowed("i32.lt_s"),
        WasmInstr::I32GtS => Cow::Borrowed("i32.gt_s"),
        WasmInstr::I32LeS => Cow::Borrowed("i32.le_s"),
        WasmInstr::I32GeS => Cow::Borrowed("i32.ge_s"),
        WasmInstr::I32Add => Cow::Borrowed("i32.add"),
        WasmInstr::I32Sub => Cow::Borrowed("i32.sub"),
        WasmInstr::I32Mul => Cow::Borrowed("i32.mul"),
        WasmInstr::I32DivS => Cow::Borrowed("i32.div_s"),
        WasmInstr::I32And => Cow::Borrowed("i32.and"),
        WasmInstr::I32Shl => Cow::Borrowed("i32.shl"),
        WasmInstr::I64Eq => Cow::Borrowed("i64.eq"),
        WasmInstr::I64LtS => Cow::Borrowed("i64.lt_s"),
        WasmInstr::I64GtS => Cow::Borrowed("i64.gt_s"),
        WasmInstr::I64LeS => Cow::Borrowed("i64.le_s"),
        WasmInstr::I64Add => Cow::Borrowed("i64.add"),
        WasmInstr::I64Sub => Cow::Borrowed("i64.sub"),
        WasmInstr::I64Mul => Cow::Borrowed("i64.mul"),
        WasmInstr::I64DivS => Cow::Borrowed("i64.div_s"),
        WasmInstr::F64Eq => Cow::Borrowed("f64.eq"),
        WasmInstr::F64Lt => Cow::Borrowed("f64.lt"),
        WasmInstr::F64Le => Cow::Borrowed("f64.le"),
        WasmInstr::F64Abs => Cow::Borrowed("f64.abs"),
        WasmInstr::F64Neg => Cow::Borrowed("f64.neg"),
        WasmInstr::F64Ceil => Cow::Borrowed("f64.ceil"),
        WasmInstr::F64Floor => Cow::Borrowed("f64.floor"),
        WasmInstr::F64Trunc => Cow::Borrowed("f64.trunc"),
        WasmInstr::F64Sqrt => Cow::Borrowed("f64.sqrt"),
        WasmInstr::F64Add => Cow::Borrowed("f64.add"),
        WasmInstr::F64Sub => Cow::Borrowed("f64.sub"),
        WasmInstr::F64Mul => Cow::Borrowed("f64.mul"),
        WasmInstr::F64Div => Cow::Borrowed("f64.div"),
        WasmInstr::I32WrapI64 => Cow::Borrowed("i32.wrap_i64"),
        WasmInstr::I64ExtendI32S => Cow::Borrowed("i64.extend_i32_s"),
        WasmInstr::I32Extend8S => Cow::Borrowed("i32.extend8_s"),
        WasmInstr::I32TruncSatF64S => Cow::Borrowed("i32.trunc_sat_f64_s"),
        WasmInstr::V128Load { align, offset } => fmt_mem("v128.load", align, offset),
        WasmInstr::V128Store { align, offset } => fmt_mem("v128.store", align, offset),
        WasmInstr::I32x4Splat => Cow::Borrowed("i32x4.splat"),
        WasmInstr::F64x2Splat => Cow::Borrowed("f64x2.splat"),
        WasmInstr::F64x2ExtractLane(lane) => Cow::Owned(format!("f64x2.extract_lane {lane}")),
        WasmInstr::F64x2ReplaceLane(lane) => Cow::Owned(format!("f64x2.replace_lane {lane}")),
        WasmInstr::F64x2Eq => Cow::Borrowed("f64x2.eq"),
        WasmInstr::F64x2Lt => Cow::Borrowed("f64x2.lt"),
        WasmInstr::F64x2Le => Cow::Borrowed("f64x2.le"),
        WasmInstr::V128And => Cow::Borrowed("v128.and"),
        WasmInstr::V128AndNot => Cow::Borrowed("v128.andnot"),
        WasmInstr::V128Or => Cow::Borrowed("v128.or"),
        WasmInstr::V128Xor => Cow::Borrowed("v128.xor"),
        WasmInstr::V128Bitselect => Cow::Borrowed("v128.bitselect"),
        WasmInstr::V128AnyTrue => Cow::Borrowed("v128.any_true"),
        WasmInstr::F64x2Ceil => Cow::Borrowed("f64x2.ceil"),
        WasmInstr::F64x2Floor => Cow::Borrowed("f64x2.floor"),
        WasmInstr::F64x2Trunc => Cow::Borrowed("f64x2.trunc"),
        WasmInstr::I32x4Add => Cow::Borrowed("i32x4.add"),
        WasmInstr::I32x4Sub => Cow::Borrowed("i32x4.sub"),
        WasmInstr::I32x4Mul => Cow::Borrowed("i32x4.mul"),
        WasmInstr::F64x2Abs => Cow::Borrowed("f64x2.abs"),
        WasmInstr::F64x2Neg => Cow::Borrowed("f64x2.neg"),
        WasmInstr::F64x2Sqrt => Cow::Borrowed("f64x2.sqrt"),
        WasmInstr::F64x2Add => Cow::Borrowed("f64x2.add"),
        WasmInstr::F64x2Sub => Cow::Borrowed("f64x2.sub"),
        WasmInstr::F64x2Mul => Cow::Borrowed("f64x2.mul"),
        WasmInstr::F64x2Div => Cow::Borrowed("f64x2.div"),
        WasmInstr::F64x2Pmin => Cow::Borrowed("f64x2.pmin"),
        WasmInstr::F64x2Pmax => Cow::Borrowed("f64x2.pmax"),
        WasmInstr::F64x2RelaxedMadd => Cow::Borrowed("f64x2.relaxed_madd"),
        WasmInstr::F64x2RelaxedNmadd => Cow::Borrowed("f64x2.relaxed_nmadd"),
    };
    cow.into_owned()
}
