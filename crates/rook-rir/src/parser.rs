// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Round-trip `.rir` textual assembly parser (`rook-rir::parser`).
//!
//! Parses `.rir` modules (skipping `#` directive/comment lines so standalone `rook-lit` test
//! files parse directly) into [`Unverified<RirModule>`] ready for [`crate::verify::verify_rir`].

use crate::ir::{
    RirBlockParam, RirBoxMeta, RirElemTy, RirModule, RirOp, RirRank, RirType, ValId, rir_err,
};
use rook_core::{
    BlockId, FuncId, InstId, InternedStr, RComplex, RDouble, RInteger, RLogical, RRaw, Rank,
    RegionId, SymbolId, Unverified,
};
use rook_error::RookResult;
use rook_hlrir::{HlArithOp, HlCallee, HlMathOp, HlReduceKind, HlScalar, HlSubsetKind, HlUnaryOp};
use rook_sema::{CowState, ScopePurity};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Lexical token inside `.rir` textual assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RirTok {
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `[`
    LBrack,
    /// `]`
    RBrack,
    /// `<`
    LAngle,
    /// `>`
    RAngle,
    /// `,`
    Comma,
    /// `:`
    Colon,
    /// `=`
    Eq,
    /// `->`
    RArrow,
    /// `<-`
    LArrow,
    /// Double-quoted string literal (`"..."`).
    Str(
        /// Unescaped string payload.
        String,
    ),
    /// Identifier, mnemonic, number, `%vN`, `^bbN`, `#fnN`, or `!rir.*` word.
    Word(
        /// Raw word text.
        String,
    ),
}

/// Deferred `#fnN` resolution patch for forward function references.
enum PendingFuncPatch {
    /// `rir.closure.create #fnN (...)`.
    Closure {
        /// Instruction to patch.
        inst_id: InstId,
        /// `#fnN` label string.
        func_label: String,
        /// Captured [`ValId`]s.
        captures: Vec<ValId>,
    },
    /// `rir.call direct(#fnN) (...)`.
    DirectCall {
        /// Instruction to patch.
        inst_id: InstId,
        /// `#fnN` label string.
        func_label: String,
        /// Argument [`ValId`]s.
        args: Vec<ValId>,
    },
}

/// Deferred `^bbN` branch patch inside a single [`RegionId`].
enum PendingBranchPatch {
    /// `rir.br ^bbN(...)`.
    Br {
        /// Instruction to patch.
        inst_id: InstId,
        /// Target `^bbN` label.
        target_label: String,
        /// Branch [`ValId`] arguments.
        args: Vec<ValId>,
    },
    /// `rir.cond_br %c, ^bbT(...), ^bbF(...)`.
    CondBr {
        /// Instruction to patch.
        inst_id: InstId,
        /// Condition [`ValId`].
        cond: ValId,
        /// True `^bbN` label.
        then_label: String,
        /// True [`ValId`] arguments.
        then_args: Vec<ValId>,
        /// False `^bbN` label.
        else_label: String,
        /// False [`ValId`] arguments.
        else_args: Vec<ValId>,
    },
}

/// Parses `.rir` textual assembly into [`Unverified<RirModule>`].
///
/// # Arguments
/// * `src` - UTF-8 `.rir` textual assembly.
/// * `interner` - Mutable [`SymbolInterner`] receiving function, kernel, and string symbols.
///
/// # Returns
/// [`Unverified<RirModule>`] ready for [`crate::verify::verify_rir`].
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on lexical or syntactic malformedness, or interner errors.
pub fn parse_rir(src: &str, interner: &mut SymbolInterner) -> RookResult<Unverified<RirModule>> {
    let tokens = tokenize_rir(src)?;
    let mut parser = RirParser {
        tokens,
        pos: 0,
        interner,
        module: RirModule::new(),
        func_labels: BTreeMap::new(),
        func_patches: Vec::new(),
    };
    parser.parse_module()?;
    Ok(Unverified::new(parser.module))
}

/// Tokenizes `.rir` source text into [`RirTok`]s, skipping whitespace and `# ` comment lines.
///
/// # Arguments
/// * `src` - UTF-8 `.rir` source text.
///
/// # Returns
/// Ordered `Vec<RirTok>`.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on unterminated strings, bad escapes, or invalid characters.
fn tokenize_rir(src: &str) -> RookResult<Vec<RirTok>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::new();

    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_whitespace() {
            i = i.saturating_add(1);
            continue;
        }
        if b == b'#' {
            if bytes.get(i.saturating_add(1)) == Some(&b'f')
                && bytes.get(i.saturating_add(2)) == Some(&b'n')
            {
                let (w, next_i) = scan_word(src, i);
                out.push(RirTok::Word(w));
                i = next_i;
            } else {
                while bytes.get(i).is_some_and(|&c| c != 0x0A) {
                    i = i.saturating_add(1);
                }
            }
            continue;
        }
        if b == b'"' {
            let (s, next_i) = scan_string(src, i)?;
            out.push(RirTok::Str(s));
            i = next_i;
            continue;
        }
        if let Some((punct, step)) = match_punct(bytes, i) {
            out.push(punct);
            i = i.saturating_add(step);
            continue;
        }
        if is_word_char(b) {
            let (w, next_i) = scan_word(src, i);
            out.push(RirTok::Word(w));
            i = next_i;
            continue;
        }
        let _ = len;
        return Err(rir_err(
            format!("unexpected byte 0x{b:02x} in .rir assembly"),
            None,
        ));
    }
    Ok(out)
}

/// Matches single- or two-byte punctuation tokens at byte offset `i`.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `i` - Current byte index.
///
/// # Returns
/// `Some((RirTok, byte_len))` when matched, else `None`.
fn match_punct(bytes: &[u8], i: usize) -> Option<(RirTok, usize)> {
    let b0 = *bytes.get(i)?;
    let b1 = bytes.get(i.saturating_add(1)).copied();
    match (b0, b1) {
        (b'-', Some(b'>')) => Some((RirTok::RArrow, 2)),
        (b'<', Some(b'-')) => Some((RirTok::LArrow, 2)),
        (b'{', _) => Some((RirTok::LBrace, 1)),
        (b'}', _) => Some((RirTok::RBrace, 1)),
        (b'(', _) => Some((RirTok::LParen, 1)),
        (b')', _) => Some((RirTok::RParen, 1)),
        (b'[', _) => Some((RirTok::LBrack, 1)),
        (b']', _) => Some((RirTok::RBrack, 1)),
        (b'<', _) => Some((RirTok::LAngle, 1)),
        (b'>', _) => Some((RirTok::RAngle, 1)),
        (b',', _) => Some((RirTok::Comma, 1)),
        (b':', _) => Some((RirTok::Colon, 1)),
        (b'=', _) => Some((RirTok::Eq, 1)),
        _ => None,
    }
}

/// Returns `true` iff `b` may appear inside a `.rir` word token.
///
/// # Arguments
/// * `b` - ASCII byte candidate.
///
/// # Returns
/// `true` for word characters (`a-zA-Z0-9_.%!^+-*`).
const fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'%' | b'!' | b'^' | b'+' | b'-' | b'*')
}

/// Scans a contiguous word starting at `start` (`#fnN` or word bytes).
///
/// # Arguments
/// * `src` - Full UTF-8 source.
/// * `start` - Starting byte offset.
///
/// # Returns
/// `(word_string, next_offset)`.
fn scan_word(src: &str, start: usize) -> (String, usize) {
    let bytes = src.as_bytes();
    let mut end = start.saturating_add(1);
    while bytes.get(end).is_some_and(|&b| is_word_char(b)) {
        end = end.saturating_add(1);
    }
    let slice = src.get(start..end).unwrap_or("");
    (slice.to_owned(), end)
}

/// Scans a double-quoted string starting at `start` (`"`), unescaping `\\`, `\"`, `\n`, `\r`, `\t`.
///
/// # Arguments
/// * `src` - Full UTF-8 source.
/// * `start` - Index of opening `"`.
///
/// # Returns
/// `(unescaped_string, next_offset)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on unterminated strings or unknown escape sequences.
fn scan_string(src: &str, start: usize) -> RookResult<(String, usize)> {
    let tail = src.get(start.saturating_add(1)..).unwrap_or("");
    let mut chars = tail.char_indices();
    let mut out = String::new();
    while let Some((rel, ch)) = chars.next() {
        if ch == '"' {
            return Ok((out, start.saturating_add(2).saturating_add(rel)));
        }
        if ch == '\\' {
            let Some((_, esc)) = chars.next() else {
                return Err(rir_err("unterminated escape in string literal", None));
            };
            let mapped = match esc {
                '\\' => '\\',
                '"' => '"',
                'n' => char::from(0x0A),
                'r' => char::from(0x0D),
                't' => char::from(0x09),
                other => return Err(rir_err(format!("invalid string escape \\{other}"), None)),
            };
            out.push(mapped);
        } else {
            out.push(ch);
        }
    }
    Err(rir_err("unterminated string literal in .rir", None))
}

/// Recursive-descent `.rir` assembly parser.
struct RirParser<'a> {
    /// Tokenized input stream.
    tokens: Vec<RirTok>,
    /// Current token cursor.
    pos: usize,
    /// Symbol interner.
    interner: &'a mut SymbolInterner,
    /// Module under construction.
    module: RirModule,
    /// Map from `#fnN` label string to [`FuncId`].
    func_labels: BTreeMap<String, FuncId>,
    /// Forward function patches resolved once all `rir.func` definitions are parsed.
    func_patches: Vec<PendingFuncPatch>,
}

impl RirParser<'_> {
    /// Peeks at the current token without advancing `self.pos`.
    ///
    /// # Returns
    /// `Option<&RirTok>`.
    fn peek(&self) -> Option<&RirTok> {
        self.tokens.get(self.pos)
    }

    /// Consumes and returns the next word token.
    ///
    /// # Returns
    /// Word string.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if the next token is not [`RirTok::Word`].
    fn next_word(&mut self) -> RookResult<String> {
        match self.tokens.get(self.pos).cloned() {
            Some(RirTok::Word(w)) => {
                self.pos = self.pos.saturating_add(1);
                Ok(w)
            }
            other => Err(rir_err(format!("expected word, got {other:?}"), None)),
        }
    }

    /// Consumes a word starting with `prefix` (and strictly longer than `prefix`).
    ///
    /// # Arguments
    /// * `prefix` - Required prefix (`"#fn"`, `"^bb"`, `"%v"`).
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
            Err(rir_err(format!("expected {prefix}* word, got {w}"), None))
        }
    }

    /// Asserts that the next token equals the word `expected` and consumes it.
    ///
    /// # Arguments
    /// * `expected` - Exact required keyword.
    ///
    /// # Returns
    /// `Ok(())` on match.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on mismatch.
    fn expect_word(&mut self, expected: &str) -> RookResult<()> {
        let got = self.next_word()?;
        if got == expected {
            Ok(())
        } else {
            Err(rir_err(format!("expected `{expected}`, got `{got}`"), None))
        }
    }

    /// Asserts that the next token equals `expected` punctuation and consumes it.
    ///
    /// # Arguments
    /// * `expected` - Target [`RirTok`].
    /// * `label` - Human-readable token spelling.
    ///
    /// # Returns
    /// `Ok(())` on match.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on mismatch.
    fn expect_tok(&mut self, expected: &RirTok, label: &str) -> RookResult<()> {
        if self.peek() == Some(expected) {
            self.pos = self.pos.saturating_add(1);
            Ok(())
        } else {
            Err(rir_err(
                format!("expected `{label}`, got {:?}", self.peek()),
                None,
            ))
        }
    }

    /// Consumes a quoted string literal and interns it in `self.interner`.
    ///
    /// # Returns
    /// Interned [`SymbolId`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if not a string literal, or interner capacity error.
    fn next_interned_str(&mut self) -> RookResult<SymbolId> {
        match self.tokens.get(self.pos).cloned() {
            Some(RirTok::Str(s)) => {
                self.pos = self.pos.saturating_add(1);
                self.interner.intern(&s)
            }
            other => Err(rir_err(
                format!("expected string literal, got {other:?}"),
                None,
            )),
        }
    }

    /// Parses `rir.module { <funcs>... }` and resolves all deferred `#fnN` patches.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates syntax or unresolved `#fnN` errors.
    fn parse_module(&mut self) -> RookResult<()> {
        self.expect_word("rir.module")?;
        self.expect_tok(&RirTok::LBrace, "{")?;
        while self.peek() != Some(&RirTok::RBrace) {
            self.parse_func()?;
        }
        self.pos = self.pos.saturating_add(1);
        if self.peek().is_some() {
            return Err(rir_err("trailing tokens after rir.module", None));
        }
        for patch in &self.func_patches {
            match patch {
                PendingFuncPatch::Closure {
                    inst_id,
                    func_label,
                    captures,
                } => {
                    let Some(&fid) = self.func_labels.get(func_label) else {
                        return Err(rir_err(
                            format!("unknown function label {func_label}"),
                            None,
                        ));
                    };
                    let caps = captures.clone();
                    let _ = self.module.inst_mut(*inst_id).map(|inst| {
                        inst.op = RirOp::ClosureCreate {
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
                        return Err(rir_err(
                            format!("unknown function label {func_label}"),
                            None,
                        ));
                    };
                    let call_args = args.clone();
                    let _ = self.module.inst_mut(*inst_id).map(|inst| {
                        inst.op = RirOp::Call {
                            callee: HlCallee::Direct(fid),
                            args: call_args,
                        };
                    });
                }
            }
        }
        Ok(())
    }

    /// Parses `rir.func #fnN "name" -> <ty> purity=<p> { ... }`.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates syntax or duplicate `#fnN` label errors.
    fn parse_func(&mut self) -> RookResult<()> {
        self.expect_word("rir.func")?;
        let fn_label = self.next_prefixed_word("#fn")?;
        let name_sym = self.next_interned_str()?;
        self.expect_tok(&RirTok::RArrow, "->")?;
        let ret_ty = self.parse_type()?;
        self.expect_word("purity")?;
        self.expect_tok(&RirTok::Eq, "=")?;
        let purity = self.parse_purity()?;
        let body = self.parse_region()?;
        let fid = self.module.alloc_func(name_sym, ret_ty, purity, body);
        if self.func_labels.insert(fn_label.clone(), fid).is_some() {
            return Err(rir_err(
                format!("duplicate function label {fn_label}"),
                None,
            ));
        }
        Ok(())
    }

    /// Returns `true` when positioned at `}` or the next `^bbN` header.
    ///
    /// # Returns
    /// `true` if block instructions have ended.
    fn at_block_or_region_end(&self) -> bool {
        match self.peek() {
            None | Some(RirTok::RBrace) => true,
            Some(RirTok::Word(w)) => w.starts_with("^bb"),
            _ => false,
        }
    }

    /// Parses `{ ^bb1(...): <insts>... }` and resolves intra-region branch labels.
    ///
    /// # Returns
    /// Allocated [`RegionId`].
    ///
    /// # Errors
    /// Propagates block/instruction syntax or unresolved `^bbN` branch label errors.
    fn parse_region(&mut self) -> RookResult<RegionId> {
        self.expect_tok(&RirTok::LBrace, "{")?;
        let mut blocks = Vec::new();
        let mut bb_labels: BTreeMap<String, BlockId> = BTreeMap::new();
        let mut patches: Vec<PendingBranchPatch> = Vec::new();

        while self.peek() != Some(&RirTok::RBrace) {
            let bb_label = self.next_prefixed_word("^bb")?;
            let params = self.parse_block_params()?;
            self.expect_tok(&RirTok::Colon, ":")?;
            let bb_id = self.module.alloc_block(params);
            if bb_labels.insert(bb_label.clone(), bb_id).is_some() {
                return Err(rir_err(format!("duplicate block label {bb_label}"), None));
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
                        return Err(rir_err(format!("unknown block label {target_label}"), None));
                    };
                    let br_args = args.clone();
                    let _ = self.module.inst_mut(*inst_id).map(|inst| {
                        inst.op = RirOp::Br {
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
                        return Err(rir_err(format!("unknown block label {then_label}"), None));
                    };
                    let Some(&e_id) = bb_labels.get(else_label) else {
                        return Err(rir_err(format!("unknown block label {else_label}"), None));
                    };
                    let c = *cond;
                    let ta = then_args.clone();
                    let ea = else_args.clone();
                    let _ = self.module.inst_mut(*inst_id).map(|inst| {
                        inst.op = RirOp::CondBr {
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
    /// Vector of [`RirBlockParam`]s.
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_block_params(&mut self) -> RookResult<Vec<RirBlockParam>> {
        self.expect_tok(&RirTok::LParen, "(")?;
        let mut params = Vec::new();
        while self.peek() != Some(&RirTok::RParen) {
            if !params.is_empty() {
                self.expect_tok(&RirTok::Comma, ",")?;
            }
            let val = self.parse_val_id()?;
            self.expect_tok(&RirTok::Colon, ":")?;
            let ty = self.parse_type()?;
            params.push(RirBlockParam { val, ty });
        }
        self.pos = self.pos.saturating_add(1);
        Ok(params)
    }

    /// Parses one instruction (`0`, `1`, or `N` results followed by `rir.<op>`).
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
            Some(RirTok::LParen) => {
                self.pos = self.pos.saturating_add(1);
                let mut list = Vec::new();
                while self.peek() != Some(&RirTok::RParen) {
                    if !list.is_empty() {
                        self.expect_tok(&RirTok::Comma, ",")?;
                    }
                    let v = self.parse_val_id()?;
                    self.expect_tok(&RirTok::Colon, ":")?;
                    let ty = self.parse_type()?;
                    list.push((v, ty));
                }
                self.pos = self.pos.saturating_add(1);
                self.expect_tok(&RirTok::Eq, "=")?;
                list
            }
            Some(RirTok::Word(w)) if w.starts_with("%v") => {
                let v = self.parse_val_id()?;
                self.expect_tok(&RirTok::Colon, ":")?;
                let ty = self.parse_type()?;
                self.expect_tok(&RirTok::Eq, "=")?;
                vec![(v, ty)]
            }
            _ => Vec::new(),
        };

        let op_name = self.next_word()?;
        self.parse_op_by_name(&op_name, results, patches)
    }

    /// Dispatches `rir.*` instruction parsing by opcode mnemonic.
    ///
    /// # Arguments
    /// * `op_name` - Full mnemonic (`"rir.const_scalar"`, `"rir.fast_guard"`, etc.).
    /// * `results` - Parsed `(ValId, RirType)` result list.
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
        results: Vec<(ValId, RirType)>,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
        let op = match op_name {
            "rir.const_scalar" => RirOp::ConstScalar(self.parse_typed_scalar()?),
            "rir.const_index" => {
                let w = self.next_word()?;
                let idx = w
                    .parse::<u64>()
                    .map_err(|_| rir_err(format!("invalid const_index {w}"), None))?;
                RirOp::ConstIndex(idx)
            }
            "rir.const_i1" => RirOp::ConstI1(self.parse_bool_word()?),
            "rir.const_i32" => RirOp::ConstI32(self.parse_rinteger()?),
            "rir.const_f64" => RirOp::ConstF64(self.parse_rdouble()?),
            "rir.const_vec" => {
                let elem_ty = self.parse_elem_ty()?;
                self.expect_tok(&RirTok::LBrack, "[")?;
                let mut elements = Vec::new();
                while self.peek() != Some(&RirTok::RBrack) {
                    if !elements.is_empty() {
                        self.expect_tok(&RirTok::Comma, ",")?;
                    }
                    elements.push(self.parse_typed_scalar()?);
                }
                self.pos = self.pos.saturating_add(1);
                RirOp::ConstVec { elem_ty, elements }
            }
            "rir.seq_box.create" => {
                let start = self.parse_val_id()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let end = self.parse_val_id()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let step = self.parse_val_id()?;
                RirOp::SeqBoxCreate { start, end, step }
            }
            "rir.alloc_vec" => {
                let elem_ty = self.parse_elem_ty()?;
                self.expect_word("len")?;
                self.expect_tok(&RirTok::Eq, "=")?;
                let len = self.parse_val_id()?;
                let no_na = self.parse_key_bool("no_na")?;
                RirOp::AllocVec {
                    elem_ty,
                    len,
                    no_na,
                }
            }
            "rir.vec_len" => RirOp::VecLen {
                input: self.parse_val_id()?,
            },
            "rir.set_no_na" => {
                let target = self.parse_val_id()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let no_na = self.parse_bool_word()?;
                RirOp::SetNoNa { target, no_na }
            }
            "rir.box_sexp" => RirOp::BoxSexp {
                input: self.parse_val_id()?,
            },
            "rir.unbox_vec" => {
                let elem_ty = self.parse_elem_ty()?;
                RirOp::UnboxVec {
                    elem_ty,
                    input: self.parse_val_id()?,
                }
            }
            "rir.retain" => RirOp::Retain {
                value: self.parse_val_id()?,
            },
            "rir.release" => RirOp::Release {
                value: self.parse_val_id()?,
            },
            "rir.ensure_unique" => RirOp::EnsureUnique {
                input: self.parse_val_id()?,
            },
            other => return self.parse_fast_slow_or_cf_op(other, results, patches),
        };
        Ok(self.module.alloc_inst(results, op, None))
    }

    /// Parses fast-path loop ops, slow-path fallbacks, subsetting, or delegates to env/call/scf/term.
    ///
    /// # Arguments
    /// * `op_name` - Mnemonic string.
    /// * `results` - Result list.
    /// * `patches` - Branch patch collector.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_fast_slow_or_cf_op(
        &mut self,
        op_name: &str,
        results: Vec<(ValId, RirType)>,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
        let op = match op_name {
            "rir.fast_guard" => {
                let inputs = self.parse_val_tuple()?;
                let unshadowed = self.parse_key_bool("unshadowed")?;
                RirOp::FastGuard { inputs, unshadowed }
            }
            "rir.broadcast_len" => RirOp::BroadcastLen {
                inputs: self.parse_val_tuple()?,
            },
            "rir.vec_load_unboxed" => {
                let base = self.parse_val_id()?;
                self.expect_tok(&RirTok::LBrack, "[")?;
                let index = self.parse_val_id()?;
                self.expect_tok(&RirTok::RBrack, "]")?;
                RirOp::VecLoadUnboxed { base, index }
            }
            "rir.vec_store_unboxed" => {
                let base = self.parse_val_id()?;
                self.expect_tok(&RirTok::LBrack, "[")?;
                let index = self.parse_val_id()?;
                self.expect_tok(&RirTok::RBrack, "]")?;
                self.expect_tok(&RirTok::LArrow, "<-")?;
                let value = self.parse_val_id()?;
                RirOp::VecStoreUnboxed { base, index, value }
            }
            "rir.unboxed_arith" => {
                let m = self.next_word()?;
                let op = HlArithOp::from_mnemonic(&m)
                    .ok_or_else(|| rir_err(format!("unknown arith op {m}"), None))?;
                let lhs = self.parse_val_id()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let rhs = self.parse_val_id()?;
                let checked_i32 = self.parse_key_bool("checked_i32")?;
                RirOp::UnboxedArith {
                    op,
                    lhs,
                    rhs,
                    checked_i32,
                }
            }
            "rir.unboxed_unary" => {
                let m = self.next_word()?;
                let op = HlUnaryOp::from_mnemonic(&m)
                    .ok_or_else(|| rir_err(format!("unknown unary op {m}"), None))?;
                RirOp::UnboxedUnary {
                    op,
                    input: self.parse_val_id()?,
                }
            }
            "rir.unboxed_math" => {
                let m = self.next_word()?;
                let op = HlMathOp::from_mnemonic(&m)
                    .ok_or_else(|| rir_err(format!("unknown math op {m}"), None))?;
                RirOp::UnboxedMath {
                    op,
                    input: self.parse_val_id()?,
                }
            }
            "rir.slow_elemental" => {
                let kernel = self.next_interned_str()?;
                let inputs = self.parse_val_tuple()?;
                RirOp::SlowElemental { kernel, inputs }
            }
            "rir.slow_reduce" => {
                let m = self.next_word()?;
                let kind = HlReduceKind::from_mnemonic(&m)
                    .ok_or_else(|| rir_err(format!("unknown reduce op {m}"), None))?;
                let input = self.parse_val_id()?;
                let na_rm = self.parse_key_bool("na_rm")?;
                RirOp::SlowReduce { kind, input, na_rm }
            }
            "rir.matmul" => {
                let lhs = self.parse_val_id()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                RirOp::MatMul {
                    lhs,
                    rhs: self.parse_val_id()?,
                }
            }
            "rir.transpose" => RirOp::Transpose {
                input: self.parse_val_id()?,
            },
            "rir.subset" | "rir.subassign" => self.parse_subset_or_subassign(op_name)?,
            other => return self.parse_env_call_scf_or_term(other, results, patches),
        };
        Ok(self.module.alloc_inst(results, op, None))
    }

    /// Parses `rir.subset` or `rir.subassign`.
    ///
    /// # Arguments
    /// * `op_name` - `"rir.subset"` or `"rir.subassign"`.
    ///
    /// # Returns
    /// Parsed [`RirOp`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_subset_or_subassign(&mut self, op_name: &str) -> RookResult<RirOp> {
        let kw = self.next_word()?;
        let kind = HlSubsetKind::from_mnemonic(&kw)
            .ok_or_else(|| rir_err(format!("invalid subset kind {kw}"), None))?;
        let base = self.parse_val_id()?;
        self.expect_tok(&RirTok::LBrack, "[")?;
        let mut indices = Vec::new();
        while self.peek() != Some(&RirTok::RBrack) {
            if !indices.is_empty() {
                self.expect_tok(&RirTok::Comma, ",")?;
            }
            indices.push(self.parse_val_id()?);
        }
        self.pos = self.pos.saturating_add(1);
        if op_name == "rir.subset" {
            Ok(RirOp::Subset {
                kind,
                base,
                indices,
            })
        } else {
            self.expect_tok(&RirTok::LArrow, "<-")?;
            let value = self.parse_val_id()?;
            Ok(RirOp::Subassign {
                kind,
                base,
                indices,
                value,
            })
        }
    }

    /// Parses environment, promise, closure, call, `scf`, and terminator instructions.
    ///
    /// # Arguments
    /// * `op_name` - Mnemonic string.
    /// * `results` - Result list.
    /// * `patches` - Branch patch collector.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_env_call_scf_or_term(
        &mut self,
        op_name: &str,
        results: Vec<(ValId, RirType)>,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
        match op_name {
            "rir.closure.create" => {
                let func_label = self.next_prefixed_word("#fn")?;
                let captures = self.parse_val_tuple()?;
                let iid = self.module.alloc_inst(
                    results,
                    RirOp::ClosureCreate {
                        func: FuncId::MIN,
                        captures: captures.clone(),
                    },
                    None,
                );
                self.func_patches.push(PendingFuncPatch::Closure {
                    inst_id: iid,
                    func_label,
                    captures,
                });
                return Ok(iid);
            }
            "rir.call" => return self.parse_call_inst(results),
            "rir.br" => {
                let target_label = self.next_prefixed_word("^bb")?;
                let args = self.parse_val_tuple()?;
                let iid = self.module.alloc_inst(
                    results,
                    RirOp::Br {
                        target: BlockId::MIN,
                        args: args.clone(),
                    },
                    None,
                );
                patches.push(PendingBranchPatch::Br {
                    inst_id: iid,
                    target_label,
                    args,
                });
                return Ok(iid);
            }
            "rir.cond_br" => return self.parse_cond_br_inst(results, patches),
            _ => {}
        }

        let op = match op_name {
            "rir.env.alloc" => RirOp::EnvAlloc,
            "rir.env.load" => {
                let env = self.parse_val_id()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let sym = self.next_interned_str()?;
                RirOp::EnvLoad { env, sym }
            }
            "rir.env.store" => {
                let env = self.parse_val_id()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let sym = self.next_interned_str()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let value = self.parse_val_id()?;
                let is_super = self.parse_key_bool("super")?;
                RirOp::EnvStore {
                    env,
                    sym,
                    value,
                    is_super,
                }
            }
            "rir.promise.create" => {
                let expr_hint = if self.peek() == Some(&RirTok::Word("sym".to_owned())) {
                    self.pos = self.pos.saturating_add(1);
                    self.expect_tok(&RirTok::Eq, "=")?;
                    Some(self.next_interned_str()?)
                } else {
                    None
                };
                let body = self.parse_region()?;
                RirOp::PromiseCreate { expr_hint, body }
            }
            "rir.promise.force" => RirOp::PromiseForce {
                promise: self.parse_val_id()?,
            },
            "rir.dispatch_s3" => {
                let generic = self.next_interned_str()?;
                let args = self.parse_val_tuple()?;
                RirOp::DispatchS3 { generic, args }
            }
            other => self.parse_scf_or_term_op(other)?,
        };
        Ok(self.module.alloc_inst(results, op, None))
    }

    /// Parses structured control flow (`scf.if`, `scf.for`, `scf.while`) and terminators (`return`, `yield`, `condition`).
    ///
    /// # Arguments
    /// * `op_name` - Mnemonic string.
    ///
    /// # Returns
    /// Parsed [`RirOp`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on unknown mnemonics or malformed regions/operands.
    fn parse_scf_or_term_op(&mut self, op_name: &str) -> RookResult<RirOp> {
        let op = match op_name {
            "rir.scf.if" => {
                let cond = self.parse_val_id()?;
                self.expect_word("then")?;
                let then_region = self.parse_region()?;
                self.expect_word("else")?;
                let else_region = self.parse_region()?;
                RirOp::ScfIf {
                    cond,
                    then_region,
                    else_region,
                }
            }
            "rir.scf.for" => {
                let lower = self.parse_val_id()?;
                self.expect_word("to")?;
                let upper = self.parse_val_id()?;
                self.expect_word("iter_args")?;
                let iter_args = self.parse_val_tuple()?;
                let body = self.parse_region()?;
                RirOp::ScfFor {
                    lower,
                    upper,
                    iter_args,
                    body,
                }
            }
            "rir.scf.while" => {
                self.expect_word("iter_args")?;
                let init_args = self.parse_val_tuple()?;
                self.expect_word("cond")?;
                let cond_region = self.parse_region()?;
                self.expect_word("do")?;
                let body_region = self.parse_region()?;
                RirOp::ScfWhile {
                    init_args,
                    cond_region,
                    body_region,
                }
            }
            "rir.return" => RirOp::Return {
                value: self.parse_val_id()?,
            },
            "rir.yield" => RirOp::Yield {
                values: self.parse_val_tuple()?,
            },
            "rir.condition" => {
                let cond = self.parse_val_id()?;
                let args = self.parse_val_tuple()?;
                RirOp::Condition { cond, args }
            }
            _ => return Err(rir_err(format!("unknown RIR opcode `{op_name}`"), None)),
        };
        Ok(op)
    }

    /// Parses `rir.call direct(#fnN) | builtin("...") | indirect(%v) (...)`.
    ///
    /// # Arguments
    /// * `results` - Result list.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_call_inst(&mut self, results: Vec<(ValId, RirType)>) -> RookResult<InstId> {
        let mode = self.next_word()?;
        self.expect_tok(&RirTok::LParen, "(")?;
        match mode.as_str() {
            "direct" => {
                let func_label = self.next_prefixed_word("#fn")?;
                self.expect_tok(&RirTok::RParen, ")")?;
                let args = self.parse_val_tuple()?;
                let iid = self.module.alloc_inst(
                    results,
                    RirOp::Call {
                        callee: HlCallee::Direct(FuncId::MIN),
                        args: args.clone(),
                    },
                    None,
                );
                self.func_patches.push(PendingFuncPatch::DirectCall {
                    inst_id: iid,
                    func_label,
                    args,
                });
                Ok(iid)
            }
            "builtin" => {
                let sym = self.next_interned_str()?;
                self.expect_tok(&RirTok::RParen, ")")?;
                let args = self.parse_val_tuple()?;
                Ok(self.module.alloc_inst(
                    results,
                    RirOp::Call {
                        callee: HlCallee::Builtin(sym),
                        args,
                    },
                    None,
                ))
            }
            "indirect" => {
                let fv = self.parse_val_id()?;
                self.expect_tok(&RirTok::RParen, ")")?;
                let args = self.parse_val_tuple()?;
                Ok(self.module.alloc_inst(
                    results,
                    RirOp::Call {
                        callee: HlCallee::Indirect(fv),
                        args,
                    },
                    None,
                ))
            }
            _ => Err(rir_err(format!("unknown call mode `{mode}`"), None)),
        }
    }

    /// Parses `rir.cond_br %cond, ^bbT(...), ^bbF(...)`.
    ///
    /// # Arguments
    /// * `results` - Result list.
    /// * `patches` - Branch patch collector.
    ///
    /// # Returns
    /// Allocated [`InstId`].
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_cond_br_inst(
        &mut self,
        results: Vec<(ValId, RirType)>,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
        let cond = self.parse_val_id()?;
        self.expect_tok(&RirTok::Comma, ",")?;
        let then_label = self.next_prefixed_word("^bb")?;
        let then_args = self.parse_val_tuple()?;
        self.expect_tok(&RirTok::Comma, ",")?;
        let else_label = self.next_prefixed_word("^bb")?;
        let else_args = self.parse_val_tuple()?;
        let iid = self.module.alloc_inst(
            results,
            RirOp::CondBr {
                cond,
                then_bb: BlockId::MIN,
                then_args: then_args.clone(),
                else_bb: BlockId::MIN,
                else_args: else_args.clone(),
            },
            None,
        );
        patches.push(PendingBranchPatch::CondBr {
            inst_id: iid,
            cond,
            then_label,
            then_args,
            else_label,
            else_args,
        });
        Ok(iid)
    }

    /// Parses an [`RirType`] descriptor spelling.
    ///
    /// # Returns
    /// Parsed [`RirType`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on invalid type descriptors.
    fn parse_type(&mut self) -> RookResult<RirType> {
        let w = self.next_word()?;
        match w.as_str() {
            "!rir.sexp" => Ok(RirType::Sexp),
            "!rir.seq_box" => Ok(RirType::SeqBox),
            "!rir.env_ref" => Ok(RirType::EnvRef),
            "!rir.promise_ref" => Ok(RirType::PromiseRef),
            "!rir.closure_ref" => Ok(RirType::ClosureRef),
            "!rir.index" => Ok(RirType::Index),
            "!rir.i1" => Ok(RirType::I1),
            "!rir.i32" => Ok(RirType::I32),
            "!rir.f64" => Ok(RirType::F64),
            "!rir.vec_box" => {
                self.expect_tok(&RirTok::LAngle, "<")?;
                let elem_ty = self.parse_elem_ty()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                self.expect_word("rank")?;
                self.expect_tok(&RirTok::LParen, "(")?;
                let rw = self.next_word()?;
                self.expect_tok(&RirTok::RParen, ")")?;
                let rank = if rw == "*" {
                    RirRank::Dynamic
                } else {
                    let rk_u8 = rw
                        .parse::<u8>()
                        .map_err(|_| rir_err(format!("invalid rank {rw}"), None))?;
                    RirRank::Known(Rank::try_new(rk_u8)?)
                };
                self.expect_tok(&RirTok::Comma, ",")?;
                let cw = self.next_word()?;
                let cow = match cw.as_str() {
                    "unique" => CowState::UniqueOwned,
                    "borrowed" => CowState::BorrowedReadOnly,
                    "shared" => CowState::MaybeShared,
                    _ => return Err(rir_err(format!("invalid cow state {cw}"), None)),
                };
                self.expect_tok(&RirTok::Comma, ",")?;
                let no_na = self.parse_key_bool("no_na")?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let is_object = self.parse_key_bool("obj")?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let has_attrs = self.parse_key_bool("attrs")?;
                self.expect_tok(&RirTok::RAngle, ">")?;
                Ok(RirType::VecBox(RirBoxMeta {
                    elem_ty,
                    rank,
                    cow,
                    no_na,
                    is_object,
                    has_attrs,
                }))
            }
            _ => Err(rir_err(format!("unknown RIR type `{w}`"), None)),
        }
    }

    /// Parses an [`RirElemTy`] mnemonic.
    ///
    /// # Returns
    /// Parsed [`RirElemTy`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on unknown element type mnemonics.
    fn parse_elem_ty(&mut self) -> RookResult<RirElemTy> {
        let w = self.next_word()?;
        RirElemTy::from_mnemonic(&w)
            .ok_or_else(|| rir_err(format!("unknown element type `{w}`"), None))
    }

    /// Parses a domain-tagged [`HlScalar`] literal.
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
                    _ => return Err(rir_err(format!("invalid logical {lw}"), None)),
                };
                Ok(HlScalar::Logical(l))
            }
            "int" => Ok(HlScalar::Int(self.parse_rinteger()?)),
            "double" => Ok(HlScalar::Double(self.parse_rdouble()?)),
            "complex" => {
                self.expect_tok(&RirTok::LParen, "(")?;
                let re = self.parse_rdouble()?;
                self.expect_tok(&RirTok::Comma, ",")?;
                let im = self.parse_rdouble()?;
                self.expect_tok(&RirTok::RParen, ")")?;
                Ok(HlScalar::Complex(RComplex::new(re, im)))
            }
            "str" => match self.peek() {
                Some(RirTok::Word(w)) if w == "NA_character_" => {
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
                    .ok_or_else(|| rir_err(format!("expected 0x raw literal, got {rw}"), None))?;
                let byte = u8::from_str_radix(hex, 16)
                    .map_err(|_| rir_err(format!("invalid raw hex {rw}"), None))?;
                Ok(HlScalar::Raw(RRaw::new(byte)))
            }
            _ => Err(rir_err(format!("unknown scalar tag {tag}"), None)),
        }
    }

    /// Parses `NA_integer_` or `<i32>L` into [`RInteger`].
    ///
    /// # Returns
    /// Parsed [`RInteger`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on invalid integer tokens.
    fn parse_rinteger(&mut self) -> RookResult<RInteger> {
        let iw = self.next_word()?;
        if iw == "NA_integer_" {
            return Ok(RInteger::NA);
        }
        let trimmed = iw.strip_suffix('L').unwrap_or(&iw);
        let val = trimmed
            .parse::<i32>()
            .map_err(|_| rir_err(format!("invalid integer {iw}"), None))?;
        RInteger::from_finite_i32(val).ok_or_else(|| rir_err("use NA_integer_ for i32::MIN", None))
    }

    /// Parses `NA_real_`, `NaN`, `Inf`, `-Inf`, `bits(0x...)`, or decimal float into [`RDouble`].
    ///
    /// # Returns
    /// Parsed [`RDouble`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on invalid float tokens.
    fn parse_rdouble(&mut self) -> RookResult<RDouble> {
        let w = self.next_word()?;
        match w.as_str() {
            "NA_real_" => Ok(RDouble::NA),
            "NaN" => Ok(RDouble::NAN),
            "Inf" => Ok(RDouble::POS_INF),
            "-Inf" => Ok(RDouble::NEG_INF),
            "bits" => {
                self.expect_tok(&RirTok::LParen, "(")?;
                let bw = self.next_word()?;
                self.expect_tok(&RirTok::RParen, ")")?;
                let hex = bw
                    .strip_prefix("0x")
                    .ok_or_else(|| rir_err(format!("expected 0x hex bits, got {bw}"), None))?;
                let bits = u64::from_str_radix(hex, 16)
                    .map_err(|_| rir_err(format!("invalid hex bits {bw}"), None))?;
                Ok(RDouble::from_raw_bits(bits))
            }
            other => {
                let val = other
                    .parse::<f64>()
                    .map_err(|_| rir_err(format!("invalid double literal {other}"), None))?;
                Ok(RDouble::from_f64(val))
            }
        }
    }

    /// Parses [`ScopePurity`] spelling.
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
            _ => Err(rir_err(format!("unknown scope purity {w}"), None)),
        }
    }

    /// Parses `<true|false>` word.
    ///
    /// # Returns
    /// Boolean value.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if neither `true` nor `false`.
    fn parse_bool_word(&mut self) -> RookResult<bool> {
        let bw = self.next_word()?;
        match bw.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(rir_err(format!("expected true/false, got {bw}"), None)),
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
    /// Returns [`rook_error::RookError::Ir`] on mismatch.
    fn parse_key_bool(&mut self, key: &str) -> RookResult<bool> {
        self.expect_word(key)?;
        self.expect_tok(&RirTok::Eq, "=")?;
        self.parse_bool_word()
    }

    /// Parses `(%v1, %v2, ...)`.
    ///
    /// # Returns
    /// Vector of [`ValId`]s.
    ///
    /// # Errors
    /// Propagates syntax errors.
    fn parse_val_tuple(&mut self) -> RookResult<Vec<ValId>> {
        self.expect_tok(&RirTok::LParen, "(")?;
        let mut vals = Vec::new();
        while self.peek() != Some(&RirTok::RParen) {
            if !vals.is_empty() {
                self.expect_tok(&RirTok::Comma, ",")?;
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
    /// Returns [`rook_error::RookError::Ir`] if invalid or `%v0`.
    fn parse_val_id(&mut self) -> RookResult<ValId> {
        let w = self.next_prefixed_word("%v")?;
        let digits = w.strip_prefix("%v").unwrap_or("");
        let raw = digits
            .parse::<u32>()
            .map_err(|_| rir_err(format!("invalid SSA value id `{w}`"), None))?;
        ValId::from_raw(raw).ok_or_else(|| rir_err("SSA value id %v0 is reserved", None))
    }
}
