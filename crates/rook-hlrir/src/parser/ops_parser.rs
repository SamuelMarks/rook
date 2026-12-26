// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `hlrir.*` instruction, control-flow, and terminator parser methods (`rook-hlrir::parser::ops_parser`).

use super::lexer_cursor::HlTok;
use super::{HlParser, PendingBranchPatch, PendingFuncPatch};
use crate::ir::{
    HlArithOp, HlCallee, HlMathOp, HlOp, HlReduceKind, HlSubsetKind, HlType, HlUnaryOp, ValId,
    hlrir_err,
};
use rook_core::{BlockId, FuncId, InstId};
use rook_error::RookResult;

impl HlParser<'_> {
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
    pub(super) fn parse_inst(
        &mut self,
        patches: &mut Vec<PendingBranchPatch>,
    ) -> RookResult<InstId> {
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
}
