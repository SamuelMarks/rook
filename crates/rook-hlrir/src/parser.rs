// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Round-trip `.hlrir` textual assembly parser (`rook-hlrir::parser`).
//!
//! Parses canonical `.hlrir` text (ignoring `#` comments such as `# RUN:` and `# CHECK:` lit
//! directives) into [`rook_core::Unverified<HlModule>`], ready for [`crate::verify::verify_hlrir`].

use crate::ir::{
    HlArithOp, HlBlockParam, HlCallee, HlMathOp, HlModule, HlOp, HlReduceKind, HlScalar,
    HlSubsetKind, HlType, HlUnaryOp, ValId, hlrir_err,
};
use rook_core::{
    BlockId, BytePos, DimExtent, FileId, FuncId, InstId, InternedStr, RComplex, RDouble, RInteger,
    RLogical, RRaw, Rank, RegionId, Span, SymbolId, Unverified,
};
use rook_error::RookResult;
use rook_sema::{
    CowState, NaState, ObjectState, RDataType, RTypeLattice, ScopePurity, ShapeDims, ShapeState,
};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Lexical token produced by the `.hlrir` assembly scanner.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HlTok {
    /// Opening brace `{`.
    LBrace,
    /// Closing brace `}`.
    RBrace,
    /// Opening parenthesis `(`.
    LParen,
    /// Closing parenthesis `)`.
    RParen,
    /// Opening bracket `[`.
    LBrack,
    /// Closing bracket `]`.
    RBrack,
    /// Opening angle `<`.
    Lt,
    /// Closing angle `>`.
    Gt,
    /// Comma `,`.
    Comma,
    /// Colon `:`.
    Colon,
    /// Equals `=`.
    Eq,
    /// Right arrow `->`.
    RArrow,
    /// Left arrow `<-`.
    LArrow,
    /// Unescaped double-quoted string literal.
    Str(
        /// Decoded UTF-8 text.
        String,
    ),
    /// Identifier, sigil handle (`%v1`, `^bb1`, `#fn1`, `!hlrir.index`), or number word.
    Word(
        /// Raw word slice.
        String,
    ),
}

/// Tokenizes `.hlrir` textual source into [`HlTok`]s, stripping whitespace and `#` line comments.
///
/// # Arguments
/// * `src` - UTF-8 `.hlrir` assembly text.
///
/// # Returns
/// Ordered token vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on unterminated strings, unknown escape codes, or invalid characters.
fn tokenize_hlrir(src: &str) -> RookResult<Vec<HlTok>> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();

    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_whitespace() {
            i = i.saturating_add(1);
            continue;
        }
        if b == b'#' {
            if bytes.get(i.saturating_add(1)) == Some(&b'f') {
                let start = i;
                i = i.saturating_add(1);
                while let Some(&wb) = bytes.get(i) {
                    if is_word_byte(wb) {
                        i = i.saturating_add(1);
                    } else {
                        break;
                    }
                }
                let word = src.get(start..i).unwrap_or("");
                out.push(HlTok::Word(word.to_owned()));
                continue;
            }
            while let Some(&cb) = bytes.get(i) {
                i = i.saturating_add(1);
                if cb == 0x0A {
                    break;
                }
            }
            continue;
        }
        if b == 0x22 {
            let (decoded, next_i) = scan_quoted_string(src, i)?;
            out.push(HlTok::Str(decoded));
            i = next_i;
            continue;
        }
        if let Some((tok, step)) = scan_punct(b, bytes.get(i.saturating_add(1)).copied()) {
            out.push(tok);
            i = i.saturating_add(step);
            continue;
        }
        if is_word_start_byte(b) {
            let start = i;
            i = i.saturating_add(1);
            while let Some(&wb) = bytes.get(i) {
                if is_word_byte(wb) {
                    i = i.saturating_add(1);
                } else {
                    break;
                }
            }
            let word = src.get(start..i).unwrap_or("");
            out.push(HlTok::Word(word.to_owned()));
            continue;
        }
        return Err(hlrir_err(
            format!("unexpected byte 0x{b:02x} in .hlrir input"),
            None,
        ));
    }
    Ok(out)
}

/// Recognizes single- or two-byte punctuation tokens starting with `b`.
///
/// # Arguments
/// * `b` - Current ASCII byte.
/// * `next` - Optional lookahead byte.
///
/// # Returns
/// `Some((HlTok, consumed_bytes))` if punctuation matched, otherwise `None`.
const fn scan_punct(b: u8, next: Option<u8>) -> Option<(HlTok, usize)> {
    match (b, next) {
        (b'-', Some(b'>')) => Some((HlTok::RArrow, 2)),
        (b'<', Some(b'-')) => Some((HlTok::LArrow, 2)),
        (b'{', _) => Some((HlTok::LBrace, 1)),
        (b'}', _) => Some((HlTok::RBrace, 1)),
        (b'(', _) => Some((HlTok::LParen, 1)),
        (b')', _) => Some((HlTok::RParen, 1)),
        (b'[', _) => Some((HlTok::LBrack, 1)),
        (b']', _) => Some((HlTok::RBrack, 1)),
        (b'<', _) => Some((HlTok::Lt, 1)),
        (b'>', _) => Some((HlTok::Gt, 1)),
        (b',', _) => Some((HlTok::Comma, 1)),
        (b':', _) => Some((HlTok::Colon, 1)),
        (b'=', _) => Some((HlTok::Eq, 1)),
        _ => None,
    }
}

/// Scans a double-quoted string literal starting at `src[start]` (`0x22`).
///
/// # Arguments
/// * `src` - Full source slice.
/// * `start` - Byte index of the opening `"`.
///
/// # Returns
/// `(decoded_string, next_byte_offset)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on unterminated quotes or unsupported escape codes.
fn scan_quoted_string(src: &str, start: usize) -> RookResult<(String, usize)> {
    let tail = src.get(start.saturating_add(1)..).unwrap_or("");
    let mut chars = tail.char_indices();
    let mut out = String::new();
    while let Some((rel, ch)) = chars.next() {
        match u32::from(ch) {
            0x22 => {
                return Ok((
                    out,
                    start
                        .saturating_add(1)
                        .saturating_add(rel)
                        .saturating_add(1),
                ));
            }
            0x5C => {
                let Some((_, esc)) = chars.next() else {
                    return Err(hlrir_err("unterminated escape in .hlrir string", None));
                };
                match u32::from(esc) {
                    0x5C => out.push(char::from(0x5C)),
                    0x22 => out.push(char::from(0x22)),
                    0x6E => out.push(char::from(0x0A)),
                    0x72 => out.push(char::from(0x0D)),
                    0x74 => out.push(char::from(0x09)),
                    _ => {
                        return Err(hlrir_err(
                            format!("unsupported escape '{esc}' in .hlrir string"),
                            None,
                        ));
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    Err(hlrir_err(
        "unterminated quoted string in .hlrir input",
        None,
    ))
}

/// Returns `true` if `b` may start a `.hlrir` word token.
///
/// # Arguments
/// * `b` - Candidate ASCII byte.
///
/// # Returns
/// `true` for letters, digits, `%`, `^`, `!`, `_`, `.`, `+`, or `-`.
const fn is_word_start_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'%' | b'^' | b'!' | b'_' | b'.' | b'+' | b'-')
}

/// Returns `true` if `b` may continue a `.hlrir` word token.
///
/// # Arguments
/// * `b` - Candidate ASCII byte.
///
/// # Returns
/// `true` for word-body bytes.
const fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-')
}

/// Deferred function-reference patch (`#fnN` -> [`FuncId`]) resolved once all module functions are parsed.
enum PendingFuncPatch {
    /// `hlrir.closure.create` `#fnN` patch.
    Closure {
        /// Instruction [`InstId`].
        inst_id: InstId,
        /// Textual `#fnN` label.
        func_label: String,
        /// Captured environment/value [`ValId`]s.
        captures: Vec<ValId>,
    },
    /// `hlrir.call direct(#fnN)` patch.
    DirectCall {
        /// Instruction [`InstId`].
        inst_id: InstId,
        /// Textual `#fnN` label.
        func_label: String,
        /// Call argument [`ValId`]s.
        args: Vec<ValId>,
    },
}

/// Deferred intra-region branch patch (`^bbN` -> [`BlockId`]) resolved at the end of a region.
enum PendingBranchPatch {
    /// Unconditional branch patch.
    Br {
        /// Branch [`InstId`].
        inst_id: InstId,
        /// Target block label (`"^bb2"`).
        target_label: String,
        /// Forwarded block argument [`ValId`]s.
        args: Vec<ValId>,
    },
    /// Conditional branch patch.
    CondBr {
        /// Branch [`InstId`].
        inst_id: InstId,
        /// Condition [`ValId`].
        cond: ValId,
        /// `then` block label.
        then_label: String,
        /// `then` block argument [`ValId`]s.
        then_args: Vec<ValId>,
        /// `else` block label.
        else_label: String,
        /// `else` block argument [`ValId`]s.
        else_args: Vec<ValId>,
    },
}

/// Parses textual `.hlrir` assembly into an [`Unverified<HlModule>`].
///
/// # Arguments
/// * `src` - `.hlrir` source text.
/// * `interner` - Mutable [`SymbolInterner`] interning function, class, and string symbols.
///
/// # Returns
/// Parsed [`Unverified<HlModule>`] ready for [`crate::verify::verify_hlrir`].
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on lexical, syntactic, or unresolved label errors.
pub fn parse_hlrir(src: &str, interner: &mut SymbolInterner) -> RookResult<Unverified<HlModule>> {
    let tokens = tokenize_hlrir(src)?;
    let mut parser = HlParser {
        tokens,
        pos: 0,
        interner,
        module: HlModule::new(),
        func_labels: BTreeMap::new(),
        func_patches: Vec::new(),
    };
    parser.parse_module()?;
    Ok(Unverified::new(parser.module))
}

/// Recursive-descent `.hlrir` assembly parser.
struct HlParser<'a> {
    /// Token stream.
    tokens: Vec<HlTok>,
    /// Current cursor index in `tokens`.
    pos: usize,
    /// Mutable [`SymbolInterner`].
    interner: &'a mut SymbolInterner,
    /// Module being constructed.
    module: HlModule,
    /// Map from `#fnN` textual labels to allocated [`FuncId`]s.
    func_labels: BTreeMap<String, FuncId>,
    /// Deferred `#fnN` patches.
    func_patches: Vec<PendingFuncPatch>,
}

impl HlParser<'_> {
    /// Parses `hlrir.module { hlrir.func ... }` through EOF and applies deferred `#fnN` patches.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates syntax or unresolved `#fnN` label errors.
    fn parse_module(&mut self) -> RookResult<()> {
        self.expect_word("hlrir.module")?;
        self.expect_tok(&HlTok::LBrace, "{")?;
        while self.peek() != Some(&HlTok::RBrace) {
            self.parse_func()?;
        }
        self.pos = self.pos.saturating_add(1);
        if self.peek().is_some() {
            return Err(hlrir_err("trailing tokens after hlrir.module", None));
        }
        for patch in &self.func_patches {
            match patch {
                PendingFuncPatch::Closure {
                    inst_id,
                    func_label,
                    captures,
                } => {
                    let Some(&fid) = self.func_labels.get(func_label) else {
                        return Err(hlrir_err(
                            format!("unknown function label {func_label}"),
                            None,
                        ));
                    };
                    let caps = captures.clone();
                    self.module.update_inst(*inst_id, |inst| {
                        inst.op = HlOp::ClosureCreate {
                            func: fid,
                            captures: caps,
                        };
                    });
                }
                PendingFuncPatch::DirectCall {
                    inst_id,
                    func_label,
                    args,
                } => {
                    let Some(&fid) = self.func_labels.get(func_label) else {
                        return Err(hlrir_err(
                            format!("unknown function label {func_label}"),
                            None,
                        ));
                    };
                    let call_args = args.clone();
                    self.module.update_inst(*inst_id, |inst| {
                        inst.op = HlOp::Call {
                            callee: HlCallee::Direct(fid),
                            args: call_args,
                        };
                    });
                }
            }
        }
        Ok(())
    }

    /// Parses `hlrir.func #fnN "name" -> <ty> purity=<p> { ... }`.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates syntax or duplicate `#fnN` label errors.
    fn parse_func(&mut self) -> RookResult<()> {
        self.expect_word("hlrir.func")?;
        let fn_label = self.next_prefixed_word("#fn")?;
        let name_sym = self.next_interned_str()?;
        self.expect_tok(&HlTok::RArrow, "->")?;
        let ret_ty = self.parse_type()?;
        self.expect_word("purity")?;
        self.expect_tok(&HlTok::Eq, "=")?;
        let purity = self.parse_purity()?;
        let body = self.parse_region()?;
        let fid = self.module.alloc_func(name_sym, ret_ty, purity, body);
        if self.func_labels.insert(fn_label.clone(), fid).is_some() {
            return Err(hlrir_err(
                format!("duplicate function label {fn_label}"),
                None,
            ));
        }
        Ok(())
    }

    /// Parses `{ ^bb1(...): <insts>... }` and resolves intra-region branch labels.
    ///
    /// # Returns
    /// Allocated [`RegionId`].
    ///
    /// # Errors
    /// Propagates block/instruction syntax or unresolved `^bbN` branch label errors.
    fn parse_region(&mut self) -> RookResult<RegionId> {
        self.expect_tok(&HlTok::LBrace, "{")?;
        let mut blocks = Vec::new();
        let mut bb_labels: BTreeMap<String, BlockId> = BTreeMap::new();
        let mut patches: Vec<PendingBranchPatch> = Vec::new();

        while self.peek() != Some(&HlTok::RBrace) {
            let bb_label = self.next_prefixed_word("^bb")?;
            let params = self.parse_block_params()?;
            self.expect_tok(&HlTok::Colon, ":")?;
            let bb_id = self.module.alloc_block(params);
            if bb_labels.insert(bb_label.clone(), bb_id).is_some() {
                return Err(hlrir_err(format!("duplicate block label {bb_label}"), None));
            }
            while !self.at_block_or_region_end() {
                let inst_id = self.parse_inst(&mut patches)?;
                self.module.push_inst_to_block(bb_id, inst_id);
            }
            blocks.push(bb_id);
        }
        self.pos = self.pos.saturating_add(1);
        self.apply_branch_patches(&bb_labels, &patches)?;
        Ok(self.module.alloc_region(blocks))
    }

    /// Resolves deferred `Br` and `CondBr` target labels inside a completed region.
    ///
    /// # Arguments
    /// * `bb_labels` - Map from `^bbN` label strings to [`BlockId`]s.
    /// * `patches` - Deferred branch patches collected in the region.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if any branch references an unknown `^bbN` label.
    fn apply_branch_patches(
        &mut self,
        bb_labels: &BTreeMap<String, BlockId>,
        patches: &[PendingBranchPatch],
    ) -> RookResult<()> {
        for patch in patches {
            match patch {
                PendingBranchPatch::Br {
                    inst_id,
                    target_label,
                    args,
                } => {
                    let Some(&target_id) = bb_labels.get(target_label) else {
                        return Err(hlrir_err(
                            format!("unknown block label {target_label}"),
                            None,
                        ));
                    };
                    let br_args = args.clone();
                    self.module.update_inst(*inst_id, |inst| {
                        inst.op = HlOp::Br {
                            target: target_id,
                            args: br_args,
                        };
                    });
                }
                PendingBranchPatch::CondBr {
                    inst_id,
                    cond,
                    then_label,
                    then_args,
                    else_label,
                    else_args,
                } => {
                    let Some(&t_id) = bb_labels.get(then_label) else {
                        return Err(hlrir_err(format!("unknown block label {then_label}"), None));
                    };
                    let Some(&e_id) = bb_labels.get(else_label) else {
                        return Err(hlrir_err(format!("unknown block label {else_label}"), None));
                    };
                    let c = *cond;
                    let ta = then_args.clone();
                    let ea = else_args.clone();
                    self.module.update_inst(*inst_id, |inst| {
                        inst.op = HlOp::CondBr {
                            cond: c,
                            then_bb: t_id,
                            then_args: ta,
                            else_bb: e_id,
                            else_args: ea,
                        };
                    });
                }
            }
        }
        Ok(())
    }

    /// Parses `(%v1 : <ty>, ...)` block parameter list.
    ///
    /// # Returns
    /// Vector of [`HlBlockParam`]s.
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_block_params(&mut self) -> RookResult<Vec<HlBlockParam>> {
        self.expect_tok(&HlTok::LParen, "(")?;
        let mut params = Vec::new();
        while self.peek() != Some(&HlTok::RParen) {
            if !params.is_empty() {
                self.expect_tok(&HlTok::Comma, ",")?;
            }
            let val = self.parse_val_id()?;
            self.module.observe_val(val);
            self.expect_tok(&HlTok::Colon, ":")?;
            let ty = self.parse_type()?;
            params.push(HlBlockParam { val, ty });
        }
        self.pos = self.pos.saturating_add(1);
        Ok(params)
    }

    /// Parses one instruction (`0`, `1`, or `N` results followed by `hlrir.<op>`).
    ///
    /// # Arguments
    /// * `patches` - Region branch patch collector.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_inst(&mut self, patches: &mut Vec<PendingBranchPatch>) -> RookResult<InstId> {
        let results = match self.peek() {
            Some(HlTok::LParen) => {
                self.pos = self.pos.saturating_add(1);
                let mut list = Vec::new();
                while self.peek() != Some(&HlTok::RParen) {
                    if !list.is_empty() {
                        self.expect_tok(&HlTok::Comma, ",")?;
                    }
                    let v = self.parse_val_id()?;
                    self.expect_tok(&HlTok::Colon, ":")?;
                    let ty = self.parse_type()?;
                    list.push((v, ty));
                }
                self.pos = self.pos.saturating_add(1);
                self.expect_tok(&HlTok::Eq, "=")?;
                list
            }
            Some(HlTok::Word(w)) if w.starts_with("%v") => {
                let v = self.parse_val_id()?;
                self.expect_tok(&HlTok::Colon, ":")?;
                let ty = self.parse_type()?;
                self.expect_tok(&HlTok::Eq, "=")?;
                vec![(v, ty)]
            }
            _ => Vec::new(),
        };

        let op_name = self.next_word()?;
        self.parse_op_by_name(&op_name, results, patches)
    }

    /// Dispatches `hlrir.*` instruction parsing by opcode mnemonic.
    ///
    /// # Arguments
    /// * `op_name` - Full mnemonic (`"hlrir.const_scalar"`, `"hlrir.elemental"`, etc.).
    /// * `results` - Parsed `(ValId, HlType)` result list.
    /// * `patches` - Region branch patch collector.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on unknown mnemonics or malformed operands.
    fn parse_op_by_name(
        &mut self,
        op_name: &str,
        results: Vec<(ValId, HlType)>,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
        let op = match op_name {
            "hlrir.const_scalar" => HlOp::ConstScalar(self.parse_typed_scalar()?),
            "hlrir.const_vec" => {
                let elem_type = self.parse_data_type()?;
                self.expect_tok(&HlTok::LBrack, "[")?;
                let mut elements = Vec::new();
                while self.peek() != Some(&HlTok::RBrack) {
                    if !elements.is_empty() {
                        self.expect_tok(&HlTok::Comma, ",")?;
                    }
                    elements.push(self.parse_typed_scalar()?);
                }
                self.pos = self.pos.saturating_add(1);
                HlOp::ConstVec {
                    elem_type,
                    elements,
                }
            }
            "hlrir.compact_seq" => {
                let start = self.parse_val_id()?;
                self.expect_tok(&HlTok::Comma, ",")?;
                let end = self.parse_val_id()?;
                HlOp::CompactSeq { start, end }
            }
            "hlrir.elem_at" => {
                let base = self.parse_val_id()?;
                self.expect_tok(&HlTok::LBrack, "[")?;
                let index = self.parse_val_id()?;
                self.expect_tok(&HlTok::RBrack, "]")?;
                HlOp::ElemAt { base, index }
            }
            "hlrir.arith" => {
                let m = self.next_word()?;
                let aop = HlArithOp::from_mnemonic(&m)
                    .ok_or_else(|| hlrir_err(format!("unknown arith op {m}"), None))?;
                let lhs = self.parse_val_id()?;
                self.expect_tok(&HlTok::Comma, ",")?;
                let rhs = self.parse_val_id()?;
                HlOp::Arith { op: aop, lhs, rhs }
            }
            "hlrir.unary" => {
                let m = self.next_word()?;
                let uop = HlUnaryOp::from_mnemonic(&m)
                    .ok_or_else(|| hlrir_err(format!("unknown unary op {m}"), None))?;
                HlOp::Unary {
                    op: uop,
                    input: self.parse_val_id()?,
                }
            }
            "hlrir.math" => {
                let m = self.next_word()?;
                let mop = HlMathOp::from_mnemonic(&m)
                    .ok_or_else(|| hlrir_err(format!("unknown math op {m}"), None))?;
                HlOp::Math {
                    op: mop,
                    input: self.parse_val_id()?,
                }
            }
            "hlrir.elemental" => self.parse_elemental_op()?,
            "hlrir.reduce" => {
                let m = self.next_word()?;
                let kind = HlReduceKind::from_mnemonic(&m)
                    .ok_or_else(|| hlrir_err(format!("unknown reduce op {m}"), None))?;
                let input = self.parse_val_id()?;
                let na_rm = self.parse_key_bool("na_rm")?;
                HlOp::Reduce { kind, input, na_rm }
            }
            "hlrir.matmul" => {
                let lhs = self.parse_val_id()?;
                self.expect_tok(&HlTok::Comma, ",")?;
                HlOp::MatMul {
                    lhs,
                    rhs: self.parse_val_id()?,
                }
            }
            "hlrir.transpose" => HlOp::Transpose {
                input: self.parse_val_id()?,
            },
            "hlrir.subset" | "hlrir.subassign" => self.parse_subset_or_subassign(op_name)?,
            other => return self.parse_call_env_scf_or_term(other, results, patches),
        };
        Ok(self.module.alloc_inst(results, op, None))
    }

    /// Parses `hlrir.elemental (%v1, ...) [in_place=K] { ... }`.
    ///
    /// # Returns
    /// Parsed [`HlOp::Elemental`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_elemental_op(&mut self) -> RookResult<HlOp> {
        let inputs = self.parse_val_tuple()?;
        let in_place_input = if self.peek() == Some(&HlTok::Word("in_place".to_owned())) {
            self.pos = self.pos.saturating_add(1);
            self.expect_tok(&HlTok::Eq, "=")?;
            let idx_word = self.next_word()?;
            let idx = idx_word
                .parse::<usize>()
                .map_err(|_| hlrir_err(format!("invalid in_place index {idx_word}"), None))?;
            Some(idx)
        } else {
            None
        };
        let body = self.parse_region()?;
        Ok(HlOp::Elemental {
            inputs,
            in_place_input,
            body,
        })
    }

    /// Parses `hlrir.subset` or `hlrir.subassign`.
    ///
    /// # Arguments
    /// * `op_name` - `"hlrir.subset"` or `"hlrir.subassign"`.
    ///
    /// # Returns
    /// Parsed [`HlOp`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_subset_or_subassign(&mut self, op_name: &str) -> RookResult<HlOp> {
        let kw = self.next_word()?;
        let kind = HlSubsetKind::from_mnemonic(&kw)
            .ok_or_else(|| hlrir_err(format!("invalid subset kind {kw}"), None))?;
        let base = self.parse_val_id()?;
        self.expect_tok(&HlTok::LBrack, "[")?;
        let mut indices = Vec::new();
        while self.peek() != Some(&HlTok::RBrack) {
            if !indices.is_empty() {
                self.expect_tok(&HlTok::Comma, ",")?;
            }
            indices.push(self.parse_val_id()?);
        }
        self.pos = self.pos.saturating_add(1);
        if op_name == "hlrir.subset" {
            Ok(HlOp::Subset {
                kind,
                base,
                indices,
            })
        } else {
            self.expect_tok(&HlTok::LArrow, "<-")?;
            let value = self.parse_val_id()?;
            let in_place = self.parse_key_bool("in_place")?;
            Ok(HlOp::Subassign {
                kind,
                base,
                indices,
                value,
                in_place,
            })
        }
    }

    /// Parses promise, closure, call, S3, env, `scf.*`, and terminator operations.
    ///
    /// # Arguments
    /// * `op_name` - Opcode mnemonic.
    /// * `results` - Parsed result `(ValId, HlType)` pairs.
    /// * `patches` - Region branch patch collector.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on unknown mnemonics or malformed syntax.
    fn parse_call_env_scf_or_term(
        &mut self,
        op_name: &str,
        results: Vec<(ValId, HlType)>,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
        match op_name {
            "hlrir.promise.create" => {
                let expr_hint = if self.peek() == Some(&HlTok::Word("sym".to_owned())) {
                    self.pos = self.pos.saturating_add(1);
                    self.expect_tok(&HlTok::Eq, "=")?;
                    Some(self.next_interned_str()?)
                } else {
                    None
                };
                let body = self.parse_region()?;
                Ok(self
                    .module
                    .alloc_inst(results, HlOp::PromiseCreate { expr_hint, body }, None))
            }
            "hlrir.promise.force" => {
                let promise = self.parse_val_id()?;
                Ok(self
                    .module
                    .alloc_inst(results, HlOp::PromiseForce { promise }, None))
            }
            "hlrir.closure.create" => {
                let fn_label = self.next_prefixed_word("#fn")?;
                let captures = self.parse_val_tuple()?;
                let inst_id = self.module.alloc_inst(
                    results,
                    HlOp::ClosureCreate {
                        func: FuncId::MIN,
                        captures: captures.clone(),
                    },
                    None,
                );
                self.func_patches.push(PendingFuncPatch::Closure {
                    inst_id,
                    func_label: fn_label,
                    captures,
                });
                Ok(inst_id)
            }
            "hlrir.call" => self.parse_call_inst(results),
            "hlrir.dispatch_s3" => {
                let generic = self.next_interned_str()?;
                let args = self.parse_val_tuple()?;
                Ok(self
                    .module
                    .alloc_inst(results, HlOp::DispatchS3 { generic, args }, None))
            }
            "hlrir.env.alloc" => Ok(self.module.alloc_inst(results, HlOp::EnvAlloc, None)),
            "hlrir.env.load" => {
                let env = self.parse_val_id()?;
                self.expect_tok(&HlTok::Comma, ",")?;
                let sym = self.next_interned_str()?;
                Ok(self
                    .module
                    .alloc_inst(results, HlOp::EnvLoad { env, sym }, None))
            }
            "hlrir.env.store" => {
                let env = self.parse_val_id()?;
                self.expect_tok(&HlTok::Comma, ",")?;
                let sym = self.next_interned_str()?;
                self.expect_tok(&HlTok::Comma, ",")?;
                let value = self.parse_val_id()?;
                let is_super = self.parse_key_bool("super")?;
                Ok(self.module.alloc_inst(
                    results,
                    HlOp::EnvStore {
                        env,
                        sym,
                        value,
                        is_super,
                    },
                    None,
                ))
            }
            other => self.parse_scf_or_term(other, results, patches),
        }
    }

    /// Parses `hlrir.call <direct(#fnN)|builtin("...")|indirect(%vN)> (%a1, ...)`.
    ///
    /// # Arguments
    /// * `results` - Parsed result list.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_call_inst(&mut self, results: Vec<(ValId, HlType)>) -> RookResult<InstId> {
        let mode = self.next_word()?;
        self.expect_tok(&HlTok::LParen, "(")?;
        let mut patch_label = None;
        let callee = match mode.as_str() {
            "direct" => {
                let lbl = self.next_prefixed_word("#fn")?;
                patch_label = Some(lbl);
                HlCallee::Direct(FuncId::MIN)
            }
            "builtin" => HlCallee::Builtin(self.next_interned_str()?),
            "indirect" => HlCallee::Indirect(self.parse_val_id()?),
            _ => return Err(hlrir_err(format!("unknown call mode {mode}"), None)),
        };
        self.expect_tok(&HlTok::RParen, ")")?;
        let args = self.parse_val_tuple()?;
        let inst_id = self.module.alloc_inst(
            results,
            HlOp::Call {
                callee,
                args: args.clone(),
            },
            None,
        );
        if let Some(lbl) = patch_label {
            self.func_patches.push(PendingFuncPatch::DirectCall {
                inst_id,
                func_label: lbl,
                args,
            });
        }
        Ok(inst_id)
    }

    /// Parses structured `hlrir.scf.*` and terminator instructions.
    ///
    /// # Arguments
    /// * `op_name` - Opcode mnemonic.
    /// * `results` - Parsed result list.
    /// * `patches` - Deferred branch patch collector.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on unknown mnemonics or malformed syntax.
    fn parse_scf_or_term(
        &mut self,
        op_name: &str,
        results: Vec<(ValId, HlType)>,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
        let op = match op_name {
            "hlrir.scf.if" => {
                let cond = self.parse_val_id()?;
                self.expect_word("then")?;
                let then_region = self.parse_region()?;
                self.expect_word("else")?;
                let else_region = self.parse_region()?;
                HlOp::ScfIf {
                    cond,
                    then_region,
                    else_region,
                }
            }
            "hlrir.scf.for" => {
                let lower = self.parse_val_id()?;
                self.expect_word("to")?;
                let upper = self.parse_val_id()?;
                self.expect_word("iter_args")?;
                let iter_args = self.parse_val_tuple()?;
                let body = self.parse_region()?;
                HlOp::ScfFor {
                    lower,
                    upper,
                    iter_args,
                    body,
                }
            }
            "hlrir.scf.while" => {
                self.expect_word("iter_args")?;
                let init_args = self.parse_val_tuple()?;
                self.expect_word("cond")?;
                let cond_region = self.parse_region()?;
                self.expect_word("do")?;
                let body_region = self.parse_region()?;
                HlOp::ScfWhile {
                    init_args,
                    cond_region,
                    body_region,
                }
            }
            "hlrir.return" => HlOp::Return {
                value: self.parse_val_id()?,
            },
            "hlrir.yield" => HlOp::Yield {
                values: self.parse_val_tuple()?,
            },
            "hlrir.condition" => {
                let cond = self.parse_val_id()?;
                let args = self.parse_val_tuple()?;
                HlOp::Condition { cond, args }
            }
            "hlrir.br" | "hlrir.cond_br" => {
                return self.parse_branch_term(op_name, results, patches);
            }
            _ => return Err(hlrir_err(format!("unknown HLRIR opcode {op_name}"), None)),
        };
        Ok(self.module.alloc_inst(results, op, None))
    }

    /// Parses `hlrir.br` and `hlrir.cond_br` block-branch terminators.
    ///
    /// # Arguments
    /// * `op_name` - Branch opcode (`"hlrir.br"` or `"hlrir.cond_br"`).
    /// * `results` - Parsed result list.
    /// * `patches` - Deferred branch patch collector.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on malformed branch syntax.
    fn parse_branch_term(
        &mut self,
        op_name: &str,
        results: Vec<(ValId, HlType)>,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
        if op_name == "hlrir.br" {
            let target_label = self.next_prefixed_word("^bb")?;
            let args = self.parse_val_tuple()?;
            let id = self.module.alloc_inst(
                results,
                HlOp::Br {
                    target: BlockId::MIN,
                    args: args.clone(),
                },
                None,
            );
            patches.push(PendingBranchPatch::Br {
                inst_id: id,
                target_label,
                args,
            });
            return Ok(id);
        }
        let cond = self.parse_val_id()?;
        self.expect_tok(&HlTok::Comma, ",")?;
        let then_label = self.next_prefixed_word("^bb")?;
        let then_args = self.parse_val_tuple()?;
        self.expect_tok(&HlTok::Comma, ",")?;
        let else_label = self.next_prefixed_word("^bb")?;
        let else_args = self.parse_val_tuple()?;
        let id = self.module.alloc_inst(
            results,
            HlOp::CondBr {
                cond,
                then_bb: BlockId::MIN,
                then_args: then_args.clone(),
                else_bb: BlockId::MIN,
                else_args: else_args.clone(),
            },
            None,
        );
        patches.push(PendingBranchPatch::CondBr {
            inst_id: id,
            cond,
            then_label,
            then_args,
            else_label,
            else_args,
        });
        Ok(id)
    }

    /// Parses `!hlrir.index`, `!hlrir.env`, `!hlrir.promise<...>`, or `!hlrir.tensor<...>`.
    ///
    /// # Returns
    /// Parsed [`HlType`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on invalid type syntax.
    fn parse_type(&mut self) -> RookResult<HlType> {
        let head = self.next_word()?;
        match head.as_str() {
            "!hlrir.index" => Ok(HlType::Index),
            "!hlrir.env" => Ok(HlType::Env),
            "!hlrir.promise" => {
                self.expect_tok(&HlTok::Lt, "<")?;
                let lat = self.parse_lattice()?;
                self.expect_tok(&HlTok::Gt, ">")?;
                Ok(HlType::Promise(lat))
            }
            "!hlrir.tensor" => {
                self.expect_tok(&HlTok::Lt, "<")?;
                let lat = self.parse_lattice()?;
                self.expect_tok(&HlTok::Gt, ">")?;
                Ok(HlType::Tensor(lat))
            }
            _ => Err(hlrir_err(format!("unknown HLRIR type {head}"), None)),
        }
    }

    /// Parses `<data_type>, <shape>, <na>, <obj>, <cow>`.
    ///
    /// # Returns
    /// Parsed [`RTypeLattice`].
    ///
    /// # Errors
    /// Propagates invalid lattice component errors.
    fn parse_lattice(&mut self) -> RookResult<RTypeLattice> {
        let data_type = self.parse_data_type()?;
        self.expect_tok(&HlTok::Comma, ",")?;
        let shape = self.parse_shape()?;
        self.expect_tok(&HlTok::Comma, ",")?;
        let na_w = self.next_word()?;
        let na = match na_w.as_str() {
            "no_na" => NaState::GuaranteedNoNa,
            "may_na" => NaState::MayContainNa,
            "always_na" => NaState::AlwaysNa,
            _ => return Err(hlrir_err(format!("invalid NA state {na_w}"), None)),
        };
        self.expect_tok(&HlTok::Comma, ",")?;
        let obj_w = self.next_word()?;
        let object = match obj_w.as_str() {
            "unclassed" => ObjectState::GuaranteedUnclassed,
            "may_obj" => ObjectState::MayBeObject,
            "class" => {
                self.expect_tok(&HlTok::LParen, "(")?;
                let csym = self.next_interned_str()?;
                self.expect_tok(&HlTok::RParen, ")")?;
                ObjectState::KnownClass(csym)
            }
            _ => return Err(hlrir_err(format!("invalid object state {obj_w}"), None)),
        };
        self.expect_tok(&HlTok::Comma, ",")?;
        let cow_w = self.next_word()?;
        let cow = match cow_w.as_str() {
            "unique" => CowState::UniqueOwned,
            "borrowed" => CowState::BorrowedReadOnly,
            "shared" => CowState::MaybeShared,
            _ => return Err(hlrir_err(format!("invalid COW state {cow_w}"), None)),
        };
        Ok(RTypeLattice {
            data_type,
            shape,
            na,
            object,
            cow,
        })
    }

    /// Parses an [`RDataType`] keyword.
    ///
    /// # Returns
    /// Parsed [`RDataType`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on unknown data type names.
    fn parse_data_type(&mut self) -> RookResult<RDataType> {
        let w = self.next_word()?;
        match w.as_str() {
            "bottom" => Ok(RDataType::Bottom),
            "null" => Ok(RDataType::Null),
            "logical" => Ok(RDataType::Logical),
            "int" => Ok(RDataType::Int),
            "double" => Ok(RDataType::Double),
            "complex" => Ok(RDataType::Complex),
            "character" => Ok(RDataType::Character),
            "raw" => Ok(RDataType::Raw),
            "list" => Ok(RDataType::List),
            "closure" => Ok(RDataType::Closure),
            "any" => Ok(RDataType::AnySexp),
            _ => Err(hlrir_err(format!("unknown data type {w}"), None)),
        }
    }

    /// Parses `scalar`, `len(N)`, `dims(AxB)`, `rank(R)`, or `unknown`.
    ///
    /// # Returns
    /// Parsed [`ShapeState`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on invalid shapes or ranks.
    fn parse_shape(&mut self) -> RookResult<ShapeState> {
        let w = self.next_word()?;
        match w.as_str() {
            "scalar" => Ok(ShapeState::Scalar),
            "unknown" => Ok(ShapeState::UnknownShape),
            "len" => {
                self.expect_tok(&HlTok::LParen, "(")?;
                let nw = self.next_word()?;
                self.expect_tok(&HlTok::RParen, ")")?;
                let n = nw
                    .parse::<u64>()
                    .map_err(|_| hlrir_err(format!("invalid len({nw})"), None))?;
                Ok(ShapeState::KnownLen(DimExtent::new(n)))
            }
            "dims" => {
                self.expect_tok(&HlTok::LParen, "(")?;
                let dw = self.next_word()?;
                self.expect_tok(&HlTok::RParen, ")")?;
                let mut exts = Vec::new();
                for part in dw.split('x') {
                    let v = part
                        .parse::<u64>()
                        .map_err(|_| hlrir_err(format!("invalid dim {part}"), None))?;
                    exts.push(DimExtent::new(v));
                }
                let sp = Span::point(FileId::MIN, BytePos::ZERO);
                Ok(ShapeState::KnownDims(ShapeDims::try_from_slice(&exts, sp)?))
            }
            "rank" => {
                self.expect_tok(&HlTok::LParen, "(")?;
                let rw = self.next_word()?;
                self.expect_tok(&HlTok::RParen, ")")?;
                let r = rw
                    .parse::<u8>()
                    .map_err(|_| hlrir_err(format!("invalid rank({rw})"), None))?;
                Ok(ShapeState::DynamicRank(Rank::try_new(r)?))
            }
            _ => Err(hlrir_err(format!("unknown shape {w}"), None)),
        }
    }

    /// Parses a domain-tagged [`HlScalar`] (`null`, `logical TRUE`, `int 42L`, `double ...`, `complex ...`, `str ...`, `raw 0x..`).
    ///
    /// # Returns
    /// Parsed [`HlScalar`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on malformed scalar constants.
    fn parse_typed_scalar(&mut self) -> RookResult<HlScalar> {
        let tag = self.next_word()?;
        match tag.as_str() {
            "null" => Ok(HlScalar::Null),
            "logical" => {
                let lw = self.next_word()?;
                let l = match lw.as_str() {
                    "TRUE" => RLogical::True,
                    "FALSE" => RLogical::False,
                    "NA" => RLogical::Na,
                    _ => return Err(hlrir_err(format!("invalid logical {lw}"), None)),
                };
                Ok(HlScalar::Logical(l))
            }
            "int" => {
                let iw = self.next_word()?;
                if iw == "NA_integer_" {
                    return Ok(HlScalar::Int(RInteger::NA));
                }
                let trimmed = iw.strip_suffix('L').unwrap_or(&iw);
                let val = trimmed
                    .parse::<i32>()
                    .map_err(|_| hlrir_err(format!("invalid integer {iw}"), None))?;
                let ri = RInteger::from_finite_i32(val)
                    .ok_or_else(|| hlrir_err("use NA_integer_ for i32::MIN", None))?;
                Ok(HlScalar::Int(ri))
            }
            "double" => Ok(HlScalar::Double(self.parse_rdouble()?)),
            "complex" => {
                self.expect_tok(&HlTok::LParen, "(")?;
                let re = self.parse_rdouble()?;
                self.expect_tok(&HlTok::Comma, ",")?;
                let im = self.parse_rdouble()?;
                self.expect_tok(&HlTok::RParen, ")")?;
                Ok(HlScalar::Complex(RComplex::new(re, im)))
            }
            "str" => match self.peek() {
                Some(HlTok::Word(w)) if w == "NA_character_" => {
                    self.pos = self.pos.saturating_add(1);
                    Ok(HlScalar::Str(InternedStr::Na))
                }
                _ => Ok(HlScalar::Str(InternedStr::Present(
                    self.next_interned_str()?,
                ))),
            },
            "raw" => {
                let rw = self.next_word()?;
                let hex = rw
                    .strip_prefix("0x")
                    .ok_or_else(|| hlrir_err(format!("expected 0x raw literal, got {rw}"), None))?;
                let byte = u8::from_str_radix(hex, 16)
                    .map_err(|_| hlrir_err(format!("invalid raw hex {rw}"), None))?;
                Ok(HlScalar::Raw(RRaw::new(byte)))
            }
            _ => Err(hlrir_err(format!("unknown scalar tag {tag}"), None)),
        }
    }

    /// Parses `NA_real_`, `NaN`, `bits(0x...)`, or a decimal float literal into [`RDouble`].
    ///
    /// # Returns
    /// Parsed [`RDouble`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on malformed floating-point tokens.
    fn parse_rdouble(&mut self) -> RookResult<RDouble> {
        let w = self.next_word()?;
        match w.as_str() {
            "NA_real_" => Ok(RDouble::NA),
            "NaN" => Ok(RDouble::NAN),
            "Inf" => Ok(RDouble::POS_INF),
            "-Inf" => Ok(RDouble::NEG_INF),
            "bits" => {
                self.expect_tok(&HlTok::LParen, "(")?;
                let bw = self.next_word()?;
                self.expect_tok(&HlTok::RParen, ")")?;
                let hex = bw
                    .strip_prefix("0x")
                    .ok_or_else(|| hlrir_err(format!("expected 0x hex bits, got {bw}"), None))?;
                let bits = u64::from_str_radix(hex, 16)
                    .map_err(|_| hlrir_err(format!("invalid hex bits {bw}"), None))?;
                Ok(RDouble::from_raw_bits(bits))
            }
            other => {
                let val = other
                    .parse::<f64>()
                    .map_err(|_| hlrir_err(format!("invalid double literal {other}"), None))?;
                Ok(RDouble::from_f64(val))
            }
        }
    }

    /// Parses `ScopePurity` spelling (`closed_well_behaved`, `reads_frame_only`, `dynamic_nse_escape`).
    ///
    /// # Returns
    /// Parsed [`ScopePurity`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on unknown purity names.
    fn parse_purity(&mut self) -> RookResult<ScopePurity> {
        let w = self.next_word()?;
        match w.as_str() {
            "closed_well_behaved" => Ok(ScopePurity::ClosedWellBehaved),
            "reads_frame_only" => Ok(ScopePurity::ReadsFrameOnly),
            "dynamic_nse_escape" => Ok(ScopePurity::DynamicNseEscape),
            _ => Err(hlrir_err(format!("unknown scope purity {w}"), None)),
        }
    }

    /// Parses `<key>=<true|false>`.
    ///
    /// # Arguments
    /// * `key` - Expected attribute key name.
    ///
    /// # Returns
    /// Parsed boolean flag.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if `key`, `=`, or boolean value is invalid.
    fn parse_key_bool(&mut self, key: &str) -> RookResult<bool> {
        self.expect_word(key)?;
        self.expect_tok(&HlTok::Eq, "=")?;
        let bw = self.next_word()?;
        match bw.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(hlrir_err(
                format!("expected true/false for {key}, got {bw}"),
                None,
            )),
        }
    }

    /// Parses `(%v1, %v2, ...)`.
    ///
    /// # Returns
    /// Vector of [`ValId`]s.
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_val_tuple(&mut self) -> RookResult<Vec<ValId>> {
        self.expect_tok(&HlTok::LParen, "(")?;
        let mut vals = Vec::new();
        while self.peek() != Some(&HlTok::RParen) {
            if !vals.is_empty() {
                self.expect_tok(&HlTok::Comma, ",")?;
            }
            vals.push(self.parse_val_id()?);
        }
        self.pos = self.pos.saturating_add(1);
        Ok(vals)
    }

    /// Parses a `%v<N>` [`ValId`] word (`N >= 1`).
    ///
    /// # Returns
    /// Validated [`ValId`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if the token is not `%v<N>` with `N >= 1`.
    fn parse_val_id(&mut self) -> RookResult<ValId> {
        let w = self.next_prefixed_word("%v")?;
        let digits = w.strip_prefix("%v").unwrap_or("");
        let raw = digits
            .parse::<u32>()
            .ok()
            .and_then(ValId::from_raw)
            .ok_or_else(|| hlrir_err(format!("invalid SSA value id {w}"), None))?;
        Ok(raw)
    }

    /// Returns `true` when the next token starts a new `^bb` header, closes `}`, or hits EOF.
    ///
    /// # Returns
    /// `true` if block instruction loop should stop.
    fn at_block_or_region_end(&self) -> bool {
        match self.peek() {
            None | Some(HlTok::RBrace) => true,
            Some(HlTok::Word(w)) => w.starts_with("^bb"),
            _ => false,
        }
    }

    /// Peeks the current [`HlTok`] at `self.pos`.
    ///
    /// # Returns
    /// `Some(&HlTok)` or `None` at EOF.
    fn peek(&self) -> Option<&HlTok> {
        self.tokens.get(self.pos)
    }

    /// Consumes and returns the next [`HlTok::Word`].
    ///
    /// # Returns
    /// Word string.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if the next token is not a word.
    fn next_word(&mut self) -> RookResult<String> {
        match self.tokens.get(self.pos).cloned() {
            Some(HlTok::Word(w)) => {
                self.pos = self.pos.saturating_add(1);
                Ok(w)
            }
            other => Err(hlrir_err(
                format!("expected identifier/word, found {other:?}"),
                None,
            )),
        }
    }

    /// Consumes a word starting with `prefix` (`"%v"`, `"^bb"`, `"#fn"`).
    ///
    /// # Arguments
    /// * `prefix` - Required sigil prefix.
    ///
    /// # Returns
    /// Full word string.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if missing or lacking `prefix`.
    fn next_prefixed_word(&mut self, prefix: &str) -> RookResult<String> {
        let w = self.next_word()?;
        if w.starts_with(prefix) && w.len() > prefix.len() {
            Ok(w)
        } else {
            Err(hlrir_err(format!("expected {prefix}<id>, found {w}"), None))
        }
    }

    /// Consumes the next [`HlTok::Str`] and interns it into `self.interner`.
    ///
    /// # Returns
    /// Interned [`SymbolId`].
    ///
    /// # Errors
    /// Propagates missing string token or interner capacity errors.
    fn next_interned_str(&mut self) -> RookResult<SymbolId> {
        let s = self.next_str()?;
        self.interner.intern(&s)
    }

    /// Consumes and returns the next [`HlTok::Str`].
    ///
    /// # Returns
    /// Unescaped string literal.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if the next token is not a string literal.
    fn next_str(&mut self) -> RookResult<String> {
        match self.tokens.get(self.pos).cloned() {
            Some(HlTok::Str(s)) => {
                self.pos = self.pos.saturating_add(1);
                Ok(s)
            }
            other => Err(hlrir_err(
                format!("expected quoted string, found {other:?}"),
                None,
            )),
        }
    }

    /// Consumes an exact keyword `expected`.
    ///
    /// # Arguments
    /// * `expected` - Exact word text.
    ///
    /// # Returns
    /// `Ok(())` when matched.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on mismatch.
    fn expect_word(&mut self, expected: &str) -> RookResult<()> {
        let w = self.next_word()?;
        if w == expected {
            Ok(())
        } else {
            Err(hlrir_err(
                format!("expected '{expected}', found '{w}'"),
                None,
            ))
        }
    }

    /// Consumes an exact punctuation token `expected`.
    ///
    /// # Arguments
    /// * `expected` - Expected [`HlTok`].
    /// * `label` - Printable symbol for error messages.
    ///
    /// # Returns
    /// `Ok(())` when matched.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on mismatch.
    fn expect_tok(&mut self, expected: &HlTok, label: &str) -> RookResult<()> {
        if self.tokens.get(self.pos) == Some(expected) {
            self.pos = self.pos.saturating_add(1);
            Ok(())
        } else {
            Err(hlrir_err(
                format!("expected '{label}', found {:?}", self.peek()),
                None,
            ))
        }
    }
}
