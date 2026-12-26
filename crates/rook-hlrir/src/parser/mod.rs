// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Round-trip `.hlrir` textual assembly parser (`rook-hlrir::parser`).
//!
//! Parses canonical `.hlrir` text (ignoring `#` comments such as `# RUN:` and `# CHECK:` lit
//! directives) into [`rook_core::Unverified<HlModule>`], ready for [`crate::verify::verify_hlrir`].

/// Lexical scanner and token-stream cursor methods.
mod lexer_cursor;
/// Instruction, structured control-flow, and terminator parser methods.
mod ops_parser;

use crate::ir::{HlBlockParam, HlCallee, HlModule, HlOp, HlScalar, HlType, ValId, hlrir_err};
use lexer_cursor::{HlTok, tokenize_hlrir};
use rook_core::{
    BlockId, BytePos, DimExtent, FileId, FuncId, InstId, InternedStr, RComplex, RDouble, RInteger,
    RLogical, RRaw, Rank, RegionId, Span, Unverified,
};
use rook_error::RookResult;
use rook_sema::{CowState, NaState, ObjectState, RDataType, RTypeLattice, ShapeDims, ShapeState};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Deferred function-reference patch (`#fnN` -> [`FuncId`]) resolved once all module functions are parsed.
pub(super) enum PendingFuncPatch {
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
pub(super) enum PendingBranchPatch {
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
pub(super) struct HlParser<'a> {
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
    pub(super) fn parse_region(&mut self) -> RookResult<RegionId> {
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

    /// Parses `!hlrir.index`, `!hlrir.env`, `!hlrir.promise<...>`, or `!hlrir.tensor<...>`.
    ///
    /// # Returns
    /// Parsed [`HlType`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on invalid type syntax.
    pub(super) fn parse_type(&mut self) -> RookResult<HlType> {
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
    pub(super) fn parse_data_type(&mut self) -> RookResult<RDataType> {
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
    pub(super) fn parse_typed_scalar(&mut self) -> RookResult<HlScalar> {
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
}
