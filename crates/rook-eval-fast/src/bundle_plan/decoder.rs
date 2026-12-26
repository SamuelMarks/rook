// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Bounds-checked `ROOKAOT\x02` `RVal`, `CompiledClosurePlan`, and `FastRegOp` binary deserializer.

use super::{
    RawArgSlice, V2Reader, corrupt, decode_arith_kind, decode_cmp_kind, decode_i32_arith,
    decode_math1_op, decode_unary_kind,
};
use crate::fast_plan::{
    BaseGuardEpoch, BoolRegIdx, ClosurePurityTier, CompiledClosurePlan, ElementalKernelOp,
    F64RegIdx, FastRegOp, I32RegIdx, I32SelfOp, LocalSlotIdx, MandelbrotLoopPayload,
    NativeCallPayload, PicSlotIdx, RegIdx, SelfCallPayload, SmallVecSlotIdx, UnboxedI32SelfProgram,
    UnboxedSlotSync, UpvalueIdx, UpvalueSlot,
};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::oop::PicTable;
use rook_eval_core::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, LangCall, ListBox, RAttrs, RVal, S4Box,
    VecBox,
};
use rook_eval_core::vm::EnvGenId;
use rook_rt_core::{CompactSeqDesc, KernelId, RefCountWord};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Optional per-axis dimension label list (`dimnames`).
type DimNamesList = Vec<Option<Vec<Option<String>>>>;

/// Unboxed register metadata decoded for a [`CompiledClosurePlan`].
type UnboxedPlanTables = (
    Vec<(LocalSlotIdx, F64RegIdx, BoolRegIdx)>,
    Vec<(LocalSlotIdx, UnboxedSlotSync)>,
    Option<UnboxedI32SelfProgram>,
);

impl V2Reader<'_> {
    /// Reads an optional [`RegIdx`] (`0` => `None`, `r + 1` => `Some(RegIdx(r))`).
    ///
    /// # Returns
    /// Decoded `Option<RegIdx>`.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on EOF or `u16` overflow.
    fn read_opt_reg(&mut self) -> RookResult<Option<RegIdx>> {
        let raw = self.read_uleb128()?;
        if raw == 0 {
            return Ok(None);
        }
        let r = u16::try_from(raw.saturating_sub(1)).map_err(|_| corrupt("opt RegIdx overflow"))?;
        Ok(Some(RegIdx::from_raw(r)))
    }

    /// Reads a [`RegIdx`].
    ///
    /// # Returns
    /// Decoded [`RegIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_reg(&mut self) -> RookResult<RegIdx> {
        self.read_u16_var().map(RegIdx::from_raw)
    }

    /// Reads a [`LocalSlotIdx`].
    ///
    /// # Returns
    /// Decoded [`LocalSlotIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_slot(&mut self) -> RookResult<LocalSlotIdx> {
        self.read_u16_var().map(LocalSlotIdx::from_raw)
    }

    /// Reads an [`F64RegIdx`].
    ///
    /// # Returns
    /// Decoded [`F64RegIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_f64_reg(&mut self) -> RookResult<F64RegIdx> {
        self.read_u16_var().map(F64RegIdx::from_raw)
    }

    /// Reads an [`I32RegIdx`].
    ///
    /// # Returns
    /// Decoded [`I32RegIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_i32_reg(&mut self) -> RookResult<I32RegIdx> {
        self.read_u16_var().map(I32RegIdx::from_raw)
    }

    /// Reads a [`SmallVecSlotIdx`].
    ///
    /// # Returns
    /// Decoded [`SmallVecSlotIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_sv_reg(&mut self) -> RookResult<SmallVecSlotIdx> {
        self.read_u16_var().map(SmallVecSlotIdx::from_raw)
    }

    /// Reads an [`RAttrs`] bitmask bundle.
    ///
    /// # Returns
    /// Decoded [`RAttrs`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on unknown attribute bitflags or EOF.
    fn read_attrs(&mut self) -> RookResult<RAttrs> {
        let mask = self.read_u8()?;
        if mask == 0 {
            return Ok(RAttrs::default());
        }
        if (mask & !0x1F) != 0 {
            return Err(corrupt(format!("invalid v2 RAttrs bitmask {mask:#x}")));
        }
        let names = if (mask & 1) != 0 {
            let n = self.read_bounded_len()?;
            let mut v = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                v.push(self.read_opt_str()?);
            }
            Some(v)
        } else {
            None
        };
        let dim = if (mask & 2) != 0 {
            let n = self.read_bounded_len()?;
            let mut v = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                v.push(self.read_usize_scalar()?);
            }
            Some(v)
        } else {
            None
        };
        let dimnames = self.read_dimnames_if_present((mask & 4) != 0)?;
        let class = if (mask & 8) != 0 {
            let n = self.read_bounded_len()?;
            let mut v = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                v.push(self.read_str()?);
            }
            Some(v)
        } else {
            None
        };
        let mut custom = BTreeMap::new();
        if (mask & 16) != 0 {
            let n_custom = self.read_bounded_len()?;
            for _ in 0..n_custom {
                custom.insert(self.read_str()?, self.read_rval()?);
            }
        }
        Ok(RAttrs {
            names,
            dim,
            dimnames,
            class,
            custom,
        })
    }

    /// Reads optional `dimnames` axes when `present` is `true`.
    ///
    /// # Arguments
    /// * `present` - Whether `mask & 4` was set.
    ///
    /// # Returns
    /// Decoded optional `dimnames`.
    ///
    /// # Errors
    /// Propagates truncation or string-index errors.
    fn read_dimnames_if_present(&mut self, present: bool) -> RookResult<Option<DimNamesList>> {
        if !present {
            return Ok(None);
        }
        let n_ax = self.read_bounded_len()?;
        let mut axes = Vec::with_capacity(n_ax.min(256));
        for _ in 0..n_ax {
            if self.read_bool()? {
                let m = self.read_bounded_len()?;
                let mut ax_v = Vec::with_capacity(m.min(256));
                for _ in 0..m {
                    ax_v.push(self.read_opt_str()?);
                }
                axes.push(Some(ax_v));
            } else {
                axes.push(None);
            }
        }
        Ok(Some(axes))
    }

    /// Reads an [`AtomicStorage`] vector payload.
    ///
    /// # Returns
    /// Decoded [`AtomicStorage`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on bad tags or truncation.
    fn read_atomic(&mut self) -> RookResult<AtomicStorage> {
        match self.read_u8()? {
            0 => {
                let n = self.read_bounded_len()?;
                Ok(AtomicStorage::Raw(self.read_slice(n)?.to_vec()))
            }
            1 => {
                let n = self.read_bounded_len()?;
                let bytes = self.read_slice(n)?;
                let mut v = Vec::with_capacity(n.min(256));
                for &tag in bytes {
                    v.push(match tag {
                        0 => RLogical::False,
                        1 => RLogical::True,
                        2 => RLogical::Na,
                        other => return Err(corrupt(format!("invalid v2 RLogical tag {other}"))),
                    });
                }
                Ok(AtomicStorage::Logical(v))
            }
            2 => {
                let n = self.read_bounded_len()?;
                let mut v = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    let item = if self.read_bool()? {
                        RInteger::NA
                    } else {
                        RInteger::from_raw_abi(self.read_i32_var()?)
                    };
                    v.push(item);
                }
                Ok(AtomicStorage::Integer(v))
            }
            3 => {
                let n = self.read_bounded_len()?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(RDouble::from_raw_bits(self.read_f64_bits()?));
                }
                Ok(AtomicStorage::Double(v))
            }
            4 => {
                let n = self.read_bounded_len()?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    let re = RDouble::from_raw_bits(self.read_f64_bits()?);
                    let im = RDouble::from_raw_bits(self.read_f64_bits()?);
                    v.push(RComplex::new(re, im));
                }
                Ok(AtomicStorage::Complex(v))
            }
            5 => {
                let n = self.read_bounded_len()?;
                let mut v = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    v.push(self.read_opt_str()?);
                }
                Ok(AtomicStorage::Character(v))
            }
            other => Err(corrupt(format!("invalid v2 AtomicStorage tag {other}"))),
        }
    }

    /// Reads any [`RVal`] recursively without invoking runtime bytecode compilation.
    ///
    /// # Returns
    /// Decoded [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on bad tags or truncation.
    pub(super) fn read_rval(&mut self) -> RookResult<RVal> {
        match self.read_u8()? {
            0 => Ok(RVal::Null),
            1 => Ok(RVal::MissingArg),
            2 => Ok(RVal::Symbol(self.read_str()?)),
            3 => {
                let storage = self.read_atomic()?;
                let attrs = self.read_attrs()?;
                let no_na = match &storage {
                    AtomicStorage::Double(ds) => ds.iter().all(|d| !d.is_na_real()),
                    AtomicStorage::Raw(_) => true,
                    AtomicStorage::Logical(_)
                    | AtomicStorage::Integer(_)
                    | AtomicStorage::Complex(_)
                    | AtomicStorage::Character(_) => false,
                };
                Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    storage, attrs, no_na,
                ))))
            }
            4 => {
                let start = self.read_i64_var()?;
                let step = self.read_i64_var()?;
                let len = self.read_uleb128()?;
                let mode = match self.read_u8()? {
                    0 => CompactSeqMode::Integer,
                    1 => CompactSeqMode::Double,
                    other => return Err(corrupt(format!("invalid v2 CompactSeqMode tag {other}"))),
                };
                let attrs = self.read_attrs()?;
                let seq = CompactSeqDesc {
                    start,
                    step,
                    len,
                    refcount: RefCountWord::UNIQUE,
                };
                Ok(RVal::CompactSeq(seq, mode, Rc::new(attrs)))
            }
            5 => self.read_list_rval(),
            6 => {
                let head = self.read_rval()?;
                let args = self.read_raw_args()?.into_vec();
                let attrs = self.read_attrs()?;
                Ok(RVal::Call(Rc::new(LangCall { head, args, attrs })))
            }
            7 => self.read_closure_rval(),
            8 => Ok(RVal::Builtin(self.read_str()?)),
            9 => Ok(RVal::Env(self.read_u32_var()?)),
            10 => {
                let class_name = self.read_str()?;
                let n = self.read_bounded_len()?;
                let mut slots = BTreeMap::new();
                for _ in 0..n {
                    slots.insert(self.read_str()?, self.read_rval()?);
                }
                Ok(RVal::S4(Rc::new(S4Box { class_name, slots })))
            }
            other => Err(corrupt(format!("invalid v2 RVal tag {other}"))),
        }
    }

    /// Reads an [`RVal::List`] (`5`).
    ///
    /// # Returns
    /// Decoded [`RVal::List`].
    ///
    /// # Errors
    /// Propagates truncation or element decode errors.
    fn read_list_rval(&mut self) -> RookResult<RVal> {
        let n = self.read_bounded_len()?;
        let mut elems = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            elems.push(self.read_rval()?);
        }
        let is_pairlist = self.read_bool()?;
        let is_expr_vec = self.read_bool()?;
        let attrs = self.read_attrs()?;
        Ok(RVal::List(Rc::new(ListBox {
            elems,
            is_pairlist,
            is_expr_vec,
            attrs,
        })))
    }

    /// Reads an [`RVal::Closure`] (`7`) including its pre-compiled [`CompiledClosurePlan`].
    ///
    /// # Returns
    /// Decoded [`RVal::Closure`].
    ///
    /// # Errors
    /// Propagates bad purity tags, opcode errors, or truncation.
    fn read_closure_rval(&mut self) -> RookResult<RVal> {
        let id = self.read_u32_var()?;
        let n = self.read_bounded_len()?;
        let mut params = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            let name = self.read_str()?;
            let default_expr = if self.read_bool()? {
                Some(self.read_rval()?)
            } else {
                None
            };
            let is_dots = self.read_bool()?;
            params.push(FormalSpec {
                name,
                default_expr,
                is_dots,
            });
        }
        let body = self.read_rval()?;
        let env_id = self.read_u32_var()?;
        let purity_tier = match self.read_u8()? {
            0 => ClosurePurityTier::EligibleFastPlan,
            1 => ClosurePurityTier::DynamicFallbackOnly,
            other => return Err(corrupt(format!("invalid ClosurePurityTier tag {other}"))),
        };
        let fast_plan = if self.read_bool()? {
            Some(Rc::new(self.read_compiled_plan()?))
        } else {
            None
        };
        Ok(RVal::Closure(Rc::new(ClosureVal {
            id,
            params,
            body,
            env_id,
            purity_tier,
            fast_plan,
            attrs: RAttrs::default(),
        })))
    }

    /// Reads a boxed fallback `(Option<String>, RVal)` slice.
    ///
    /// # Returns
    /// Boxed argument list.
    ///
    /// # Errors
    /// Propagates truncation or element decode errors.
    fn read_raw_args(&mut self) -> RookResult<RawArgSlice> {
        let n = self.read_bounded_len()?;
        let mut out = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            out.push((self.read_opt_str()?, self.read_rval()?));
        }
        Ok(out.into_boxed_slice())
    }

    /// Reads a [`SelfCallPayload`].
    ///
    /// # Returns
    /// Decoded [`SelfCallPayload`].
    ///
    /// # Errors
    /// Propagates truncation or element decode errors.
    fn read_self_call_payload(&mut self) -> RookResult<SelfCallPayload> {
        let sym_idx = self.read_u16_var()?;
        let n_regs = self.read_bounded_len()?;
        let mut arg_regs = Vec::with_capacity(n_regs.min(256));
        for _ in 0..n_regs {
            arg_regs.push(self.read_reg()?);
        }
        Ok(SelfCallPayload {
            sym_idx,
            arg_regs: arg_regs.into_boxed_slice(),
            raw_args: self.read_raw_args()?,
        })
    }

    /// Reads a serialized [`CompiledClosurePlan`].
    ///
    /// # Returns
    /// Decoded [`CompiledClosurePlan`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on bad opcode tags or truncation.
    fn read_compiled_plan(&mut self) -> RookResult<CompiledClosurePlan> {
        let compiled_epoch = BaseGuardEpoch::from_raw(self.read_uleb128()?);
        let enclosing_env = EnvGenId::new(self.read_u32_var()?, self.read_u32_var()?);
        let self_name = self.read_opt_str()?;
        let n_slots = self.read_bounded_len()?;
        let mut slot_names = Vec::with_capacity(n_slots.min(256));
        for _ in 0..n_slots {
            slot_names.push(self.read_str()?);
        }
        let n_upvals = self.read_bounded_len()?;
        let mut upvalues = Vec::with_capacity(n_upvals.min(256));
        for _ in 0..n_upvals {
            let env_gen = EnvGenId::new(self.read_u32_var()?, self.read_u32_var()?);
            upvalues.push(UpvalueSlot {
                env_gen,
                sym_idx: self.read_u16_var()?,
            });
        }
        let n_guarded = self.read_bounded_len()?;
        let mut guarded_syms = Vec::with_capacity(n_guarded.min(256));
        for _ in 0..n_guarded {
            guarded_syms.push(self.read_str()?);
        }
        let pics = PicTable::with_count(self.read_bounded_len()?.min(4096));
        let param_count = self.read_usize_scalar()?;
        let reg_count = self.read_usize_scalar()?;
        let f64_reg_count = self.read_usize_scalar()?;
        let i32_reg_count = self.read_usize_scalar()?;
        let bool_reg_count = self.read_usize_scalar()?;
        let small_vec_count = self.read_usize_scalar()?;
        let (entry_f64_formals, slot_unboxed_sync, unboxed_self_prog) =
            self.read_plan_unboxed_tables()?;
        let (consts, symbols, ops) = self.read_plan_pools_and_ops()?;
        Ok(CompiledClosurePlan {
            compiled_epoch,
            enclosing_env,
            self_name,
            slot_names,
            upvalues,
            guarded_syms,
            pics,
            param_count,
            reg_count,
            f64_reg_count,
            i32_reg_count,
            bool_reg_count,
            small_vec_count,
            entry_f64_formals,
            slot_unboxed_sync,
            unboxed_self_prog,
            consts,
            symbols,
            ops,
        })
    }

    /// Reads `entry_f64_formals`, `slot_unboxed_sync`, and `unboxed_self_prog`.
    ///
    /// # Returns
    /// Decoded [`UnboxedPlanTables`] tuple.
    ///
    /// # Errors
    /// Propagates unknown sync/opcode tags or truncation errors.
    fn read_plan_unboxed_tables(&mut self) -> RookResult<UnboxedPlanTables> {
        let n_entry = self.read_bounded_len()?;
        let mut entry_f64_formals = Vec::with_capacity(n_entry.min(256));
        for _ in 0..n_entry {
            entry_f64_formals.push((
                self.read_slot()?,
                self.read_f64_reg()?,
                BoolRegIdx::from_raw(self.read_u16_var()?),
            ));
        }
        let n_sync = self.read_bounded_len()?;
        let mut slot_unboxed_sync = Vec::with_capacity(n_sync.min(256));
        for _ in 0..n_sync {
            let slot = self.read_slot()?;
            let sync = match self.read_u8()? {
                0 => UnboxedSlotSync::F64(self.read_f64_reg()?),
                1 => UnboxedSlotSync::I32(self.read_i32_reg()?),
                2 => UnboxedSlotSync::SmallVec(self.read_sv_reg()?),
                other => return Err(corrupt(format!("invalid UnboxedSlotSync tag {other}"))),
            };
            slot_unboxed_sync.push((slot, sync));
        }
        let unboxed_self_prog = if self.read_bool()? {
            let param_count = self.read_u16_var()?;
            let frame_regs = self.read_u16_var()?;
            let n_iops = self.read_bounded_len()?;
            let mut ops = Vec::with_capacity(n_iops.min(256));
            for _ in 0..n_iops {
                ops.push(self.read_i32_self_op()?);
            }
            Some(UnboxedI32SelfProgram {
                param_count,
                frame_regs,
                ops,
            })
        } else {
            None
        };
        Ok((entry_f64_formals, slot_unboxed_sync, unboxed_self_prog))
    }

    /// Reads `(consts, symbols, ops)` pools for a [`CompiledClosurePlan`].
    ///
    /// # Returns
    /// Decoded `(consts, symbols, ops)` tuple.
    ///
    /// # Errors
    /// Propagates bad opcode tags or truncation errors.
    fn read_plan_pools_and_ops(&mut self) -> RookResult<(Vec<RVal>, Vec<String>, Vec<FastRegOp>)> {
        let n_consts = self.read_bounded_len()?;
        let mut consts = Vec::with_capacity(n_consts.min(256));
        for _ in 0..n_consts {
            consts.push(self.read_rval()?);
        }
        let n_syms = self.read_bounded_len()?;
        let mut symbols = Vec::with_capacity(n_syms.min(256));
        for _ in 0..n_syms {
            symbols.push(self.read_str()?);
        }
        let n_ops = self.read_bounded_len()?;
        let mut ops = Vec::with_capacity(n_ops.min(256));
        for _ in 0..n_ops {
            ops.push(self.read_fast_op()?);
        }
        Ok((consts, symbols, ops))
    }

    /// Reads one [`I32SelfOp`] instruction.
    ///
    /// # Returns
    /// Decoded [`I32SelfOp`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on unknown opcode tag or truncation.
    fn read_i32_self_op(&mut self) -> RookResult<I32SelfOp> {
        match self.read_u8()? {
            0 => Ok(I32SelfOp::Const {
                dst: self.read_i32_reg()?,
                val: self.read_i32_var()?,
            }),
            1 => Ok(I32SelfOp::Move {
                dst: self.read_i32_reg()?,
                src: self.read_i32_reg()?,
            }),
            2 => Ok(I32SelfOp::BinArith {
                dst: self.read_i32_reg()?,
                kind: decode_i32_arith(self.read_u8()?)?,
                lhs: self.read_i32_reg()?,
                rhs: self.read_i32_reg()?,
            }),
            3 => Ok(I32SelfOp::JumpIfNotCmp {
                kind: decode_cmp_kind(self.read_u8()?)?,
                lhs: self.read_i32_reg()?,
                rhs: self.read_i32_reg()?,
                target_pc: self.read_u32_var()?,
            }),
            4 => Ok(I32SelfOp::Jump {
                target_pc: self.read_u32_var()?,
            }),
            5 => {
                let dst = self.read_i32_reg()?;
                let n = self.read_bounded_len()?;
                let mut args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    args.push(self.read_i32_reg()?);
                }
                Ok(I32SelfOp::SelfCall { dst, args })
            }
            6 => {
                let n = self.read_bounded_len()?;
                let mut args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    args.push(self.read_i32_reg()?);
                }
                Ok(I32SelfOp::TailSelfCall { args })
            }
            7 => Ok(I32SelfOp::Return {
                src: self.read_i32_reg()?,
            }),
            other => Err(corrupt(format!("invalid I32SelfOp tag {other}"))),
        }
    }

    /// Reads one [`FastRegOp`] instruction across all 58 variants (`0..=57`).
    ///
    /// # Returns
    /// Decoded [`FastRegOp`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on unknown opcode tag or truncation.
    fn read_fast_op(&mut self) -> RookResult<FastRegOp> {
        let tag = self.read_u8()?;
        match tag {
            0..=14 => self.read_fast_boxed_data_op(tag),
            15..=30 => self.read_fast_ctrl_or_call_op(tag),
            31..=47 => self.read_fast_scalar_op(tag),
            48..=57 => self.read_fast_sroa_or_upval_op(tag),
            other => Err(corrupt(format!("invalid FastRegOp tag {other}"))),
        }
    }

    /// Reads boxed data, arithmetic, and subsetting [`FastRegOp`] variants (`0..=14`).
    ///
    /// # Arguments
    /// * `tag` - Opcode tag in `0..=14`.
    ///
    /// # Returns
    /// Decoded [`FastRegOp`].
    ///
    /// # Errors
    /// Propagates bad sub-tags or truncation errors.
    fn read_fast_boxed_data_op(&mut self, tag: u8) -> RookResult<FastRegOp> {
        match tag {
            0 => Ok(FastRegOp::LoadConst {
                dst: self.read_reg()?,
                const_idx: self.read_u16_var()?,
                visible: self.read_bool()?,
            }),
            1 => Ok(FastRegOp::MoveReg {
                dst: self.read_reg()?,
                src: self.read_reg()?,
                visible: self.read_bool()?,
            }),
            2 => Ok(FastRegOp::LoadLocal {
                dst: self.read_reg()?,
                slot: self.read_slot()?,
            }),
            3 => Ok(FastRegOp::TakeLocal {
                dst: self.read_reg()?,
                slot: self.read_slot()?,
            }),
            4 => Ok(FastRegOp::LoadFree {
                dst: self.read_reg()?,
                sym_idx: self.read_u16_var()?,
            }),
            5 => Ok(FastRegOp::StoreLocal {
                slot: self.read_slot()?,
                src: self.read_reg()?,
                dst: self.read_opt_reg()?,
            }),
            6 => Ok(FastRegOp::Unary {
                dst: self.read_reg()?,
                kind: decode_unary_kind(self.read_u8()?)?,
                src: self.read_reg()?,
            }),
            7 => Ok(FastRegOp::BinArith {
                dst: self.read_reg()?,
                kind: decode_arith_kind(self.read_u8()?)?,
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
            }),
            8 => {
                let dst = self.read_reg()?;
                let kernel = match self.read_u8()? {
                    0 => ElementalKernelOp::Fma,
                    1 => ElementalKernelOp::Fms,
                    2 => ElementalKernelOp::SubAdd,
                    3 => ElementalKernelOp::ScaledMulAdd {
                        scale_bits: self.read_f64_bits()?,
                    },
                    4 => ElementalKernelOp::SumSq2,
                    other => return Err(corrupt(format!("invalid ElementalKernelOp tag {other}"))),
                };
                Ok(FastRegOp::Elemental {
                    dst,
                    kernel,
                    a: self.read_reg()?,
                    b: self.read_reg()?,
                    c: self.read_reg()?,
                })
            }
            9 => Ok(FastRegOp::Cmp {
                dst: self.read_reg()?,
                kind: decode_cmp_kind(self.read_u8()?)?,
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
            }),
            10 => Ok(FastRegOp::VecLogic {
                dst: self.read_reg()?,
                is_or: self.read_bool()?,
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
            }),
            11 => Ok(FastRegOp::Colon {
                dst: self.read_reg()?,
                start: self.read_reg()?,
                end: self.read_reg()?,
            }),
            12 => Ok(FastRegOp::Subset1D {
                dst: self.read_reg()?,
                is_double_bracket: self.read_bool()?,
                base: self.read_reg()?,
                index: self.read_reg()?,
            }),
            13 => Ok(FastRegOp::SubassignLocal1D {
                slot: self.read_slot()?,
                is_double_bracket: self.read_bool()?,
                index: self.read_reg()?,
                value: self.read_reg()?,
                dst: self.read_opt_reg()?,
            }),
            _ => Ok(FastRegOp::Dollar {
                dst: self.read_reg()?,
                base: self.read_reg()?,
                field_sym_idx: self.read_u16_var()?,
            }),
        }
    }

    /// Reads control-flow, loop, and call [`FastRegOp`] variants (`15..=30`).
    ///
    /// # Arguments
    /// * `tag` - Opcode tag in `15..=30`.
    ///
    /// # Returns
    /// Decoded [`FastRegOp`].
    ///
    /// # Errors
    /// Propagates bad sub-tags or truncation errors.
    fn read_fast_ctrl_or_call_op(&mut self, tag: u8) -> RookResult<FastRegOp> {
        match tag {
            15 => Ok(FastRegOp::Jump {
                target_pc: self.read_u32_var()?,
            }),
            16 => Ok(FastRegOp::JumpIfFalse {
                cond: self.read_reg()?,
                target_pc: self.read_u32_var()?,
            }),
            17 => Ok(FastRegOp::JumpIfNotCmp {
                kind: decode_cmp_kind(self.read_u8()?)?,
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
                target_pc: self.read_u32_var()?,
            }),
            18 => Ok(FastRegOp::ShortCircuitJump {
                lhs: self.read_reg()?,
                is_or: self.read_bool()?,
                dst: self.read_reg()?,
                done_pc: self.read_u32_var()?,
            }),
            19 => Ok(FastRegOp::ShortCircuitCombine {
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
                is_or: self.read_bool()?,
                dst: self.read_reg()?,
            }),
            20 => Ok(FastRegOp::ForRangeInit {
                seq_src: self.read_reg()?,
                var_slot: self.read_slot()?,
                exit_pc: self.read_u32_var()?,
            }),
            21 => Ok(FastRegOp::ForRangeStep {
                var_slot: self.read_slot()?,
                write_var: self.read_bool()?,
                body_pc: self.read_u32_var()?,
                exit_pc: self.read_u32_var()?,
            }),
            22 => Ok(FastRegOp::ForRangePop {
                target_depth: self.read_u16_var()?,
            }),
            23..=27 => self.read_fast_call_op(tag),
            28 => Ok(FastRegOp::MandelbrotRecurrenceLoop {
                payload: Box::new(MandelbrotLoopPayload {
                    max_iter_reg: self.read_reg()?,
                    iv_slot: self.read_slot()?,
                    zr_slot: self.read_slot()?,
                    zi_slot: self.read_slot()?,
                    cr_slot: self.read_slot()?,
                    ci_slot: self.read_slot()?,
                    scale_bits: self.read_f64_bits()?,
                    fallback_pc: self.read_u32_var()?,
                }),
            }),
            29 => Ok(FastRegOp::CountLeF64 {
                dst: self.read_reg()?,
                vec_reg: self.read_reg()?,
                lim_reg: self.read_reg()?,
                masked_non_nan: self.read_bool()?,
            }),
            _ => Ok(FastRegOp::Return {
                src: self.read_reg()?,
            }),
        }
    }

    /// Reads `CallBuiltin` (`23`), `CallDynamic` (`24`), `SelfCall` (`25`), `TailSelfCall` (`26`), or `CallNativeKernel` (`27`).
    ///
    /// # Arguments
    /// * `tag` - Call opcode tag (`23..=27`).
    ///
    /// # Returns
    /// Decoded call [`FastRegOp`].
    ///
    /// # Errors
    /// Propagates truncation or overflow errors.
    fn read_fast_call_op(&mut self, tag: u8) -> RookResult<FastRegOp> {
        match tag {
            23 => {
                let dst = self.read_reg()?;
                let sym_idx = self.read_u16_var()?;
                let n = self.read_bounded_len()?;
                let mut args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    args.push((self.read_opt_str()?, self.read_reg()?));
                }
                Ok(FastRegOp::CallBuiltin {
                    dst,
                    sym_idx,
                    args: args.into_boxed_slice(),
                })
            }
            24 => {
                let dst = self.read_reg()?;
                let raw_lc = self.read_uleb128()?;
                let local_callee = if raw_lc == 0 {
                    None
                } else {
                    let s = u16::try_from(raw_lc.saturating_sub(1))
                        .map_err(|_| corrupt("local_callee overflow"))?;
                    Some(LocalSlotIdx::from_raw(s))
                };
                Ok(FastRegOp::CallDynamic {
                    dst,
                    local_callee,
                    sym_idx: self.read_u16_var()?,
                    raw_args: self.read_raw_args()?,
                })
            }
            25 => Ok(FastRegOp::SelfCall {
                dst: self.read_reg()?,
                payload: Box::new(self.read_self_call_payload()?),
            }),
            26 => Ok(FastRegOp::TailSelfCall {
                payload: Box::new(self.read_self_call_payload()?),
            }),
            _ => {
                let dst = self.read_reg()?;
                let kernel_id = KernelId::from_raw(self.read_u32_var()?);
                let sym_idx = self.read_u16_var()?;
                let n = self.read_bounded_len()?;
                let mut arg_regs = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    arg_regs.push(self.read_reg()?);
                }
                Ok(FastRegOp::CallNativeKernel {
                    dst,
                    payload: Box::new(NativeCallPayload {
                        kernel_id,
                        sym_idx,
                        arg_regs: arg_regs.into_boxed_slice(),
                        raw_args: self.read_raw_args()?,
                    }),
                })
            }
        }
    }

    /// Reads unboxed scalar [`FastRegOp`] variants (`31..=47`).
    ///
    /// # Arguments
    /// * `tag` - Opcode tag in `31..=47`.
    ///
    /// # Returns
    /// Decoded [`FastRegOp`].
    ///
    /// # Errors
    /// Propagates bad sub-tags or truncation errors.
    fn read_fast_scalar_op(&mut self, tag: u8) -> RookResult<FastRegOp> {
        match tag {
            31 => Ok(FastRegOp::LoadConstF64 {
                dst: self.read_f64_reg()?,
                bits: self.read_f64_bits()?,
            }),
            32 => {
                let dst = self.read_i32_reg()?;
                let raw = if self.read_bool()? {
                    i32::MIN
                } else {
                    self.read_i32_var()?
                };
                Ok(FastRegOp::LoadConstI32 { dst, raw })
            }
            33 => Ok(FastRegOp::MoveF64 {
                dst: self.read_f64_reg()?,
                src: self.read_f64_reg()?,
            }),
            34 => Ok(FastRegOp::MoveI32 {
                dst: self.read_i32_reg()?,
                src: self.read_i32_reg()?,
            }),
            35 => Ok(FastRegOp::F64UnaryNeg {
                dst: self.read_f64_reg()?,
                src: self.read_f64_reg()?,
            }),
            36 => Ok(FastRegOp::F64Arith {
                dst: self.read_f64_reg()?,
                kind: decode_arith_kind(self.read_u8()?)?,
                lhs: self.read_f64_reg()?,
                rhs: self.read_f64_reg()?,
            }),
            37 => Ok(FastRegOp::F64Fma {
                dst: self.read_f64_reg()?,
                a: self.read_f64_reg()?,
                b: self.read_f64_reg()?,
                c: self.read_f64_reg()?,
            }),
            38 => Ok(FastRegOp::F64Math1 {
                dst: self.read_f64_reg()?,
                op: decode_math1_op(self.read_u8()?)?,
                src: self.read_f64_reg()?,
            }),
            39 => Ok(FastRegOp::F64SumSq3Eps {
                dst: self.read_f64_reg()?,
                a: self.read_f64_reg()?,
                b: self.read_f64_reg()?,
                c: self.read_f64_reg()?,
                eps_bits: self.read_f64_bits()?,
            }),
            40 => Ok(FastRegOp::F64InvR3 {
                dst: self.read_f64_reg()?,
                src: self.read_f64_reg()?,
            }),
            41 => Ok(FastRegOp::I32AddImm {
                dst: self.read_i32_reg()?,
                src: self.read_i32_reg()?,
                imm: self.read_i32_var()?,
            }),
            42 => Ok(FastRegOp::ForIntRangeInit {
                iv: self.read_i32_reg()?,
                start: self.read_i32_reg()?,
                end: self.read_i32_reg()?,
            }),
            43 => Ok(FastRegOp::ForIntRangeStep {
                body_pc: self.read_u32_var()?,
                exit_pc: self.read_u32_var()?,
            }),
            44 => Ok(FastRegOp::BoxF64 {
                dst: self.read_reg()?,
                src: self.read_f64_reg()?,
            }),
            45 => Ok(FastRegOp::BoxI32 {
                dst: self.read_reg()?,
                src: self.read_i32_reg()?,
            }),
            46 => Ok(FastRegOp::BoxSmallF64Vec {
                dst: self.read_reg()?,
                slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
            }),
            _ => Ok(FastRegOp::UnboxF64Guard {
                dst: self.read_f64_reg()?,
                src: self.read_reg()?,
                deopt_pc: self.read_u32_var()?,
            }),
        }
    }

    /// Reads small-vector SROA, upvalue, and PIC generic [`FastRegOp`] variants (`48..=57`).
    ///
    /// # Arguments
    /// * `tag` - Opcode tag in `48..=57`.
    ///
    /// # Returns
    /// Decoded [`FastRegOp`].
    ///
    /// # Errors
    /// Propagates truncation or overflow errors.
    fn read_fast_sroa_or_upval_op(&mut self, tag: u8) -> RookResult<FastRegOp> {
        match tag {
            48 => Ok(FastRegOp::ResetZeroSmallF64Vec {
                sv: self.read_sv_reg()?,
                len: self.read_u8()?,
            }),
            49 => {
                let slot = self.read_slot()?;
                let sv = self.read_sv_reg()?;
                let n = self.read_bounded_len()?;
                let mut elems = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    elems.push(self.read_f64_reg()?);
                }
                Ok(FastRegOp::ConstructSmallF64Vec {
                    slot,
                    sv,
                    elems: elems.into_boxed_slice(),
                    dst: self.read_opt_reg()?,
                })
            }
            50 => Ok(FastRegOp::VecGetF64ByI32 {
                dst: self.read_f64_reg()?,
                base_slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
                idx: self.read_i32_reg()?,
            }),
            51 => Ok(FastRegOp::VecSubPairF64 {
                dst: self.read_f64_reg()?,
                base_slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
                idx_a: self.read_i32_reg()?,
                idx_b: self.read_i32_reg()?,
            }),
            52 => Ok(FastRegOp::VecSetF64ByI32InPlace {
                slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
                idx: self.read_i32_reg()?,
                val: self.read_f64_reg()?,
                dst: self.read_opt_reg()?,
            }),
            53 => Ok(FastRegOp::VecAddScaledProdInPlace {
                slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
                idx: self.read_i32_reg()?,
                m_slot: self.read_slot()?,
                m_sv: self.read_sv_reg()?,
                m_idx: self.read_i32_reg()?,
                a: self.read_f64_reg()?,
                b: self.read_f64_reg()?,
                negate: self.read_bool()?,
            }),
            54 => {
                let dst_slot = self.read_slot()?;
                let dst_sv = self.read_sv_reg()?;
                let x_slot = self.read_slot()?;
                let x_sv = self.read_sv_reg()?;
                let alpha = self.read_f64_reg()?;
                let y_slot = self.read_slot()?;
                let y_sv = self.read_sv_reg()?;
                let negate_term = self.read_bool()?;
                let guard_bool = if self.read_bool()? {
                    Some((
                        BoolRegIdx::from_raw(self.read_u16_var()?),
                        self.read_u32_var()?,
                    ))
                } else {
                    None
                };
                Ok(FastRegOp::SmallF64AxpyLocal {
                    dst_slot,
                    dst_sv,
                    x_slot,
                    x_sv,
                    alpha,
                    y_slot,
                    y_sv,
                    negate_term,
                    guard_bool,
                    dst: self.read_opt_reg()?,
                })
            }
            55 => Ok(FastRegOp::LoadUpvalue {
                dst: self.read_reg()?,
                upval: UpvalueIdx::from_raw(self.read_u16_var()?),
            }),
            56 => Ok(FastRegOp::StoreUpvalue {
                upval: UpvalueIdx::from_raw(self.read_u16_var()?),
                src: self.read_reg()?,
                dst: self.read_opt_reg()?,
            }),
            _ => Ok(FastRegOp::CallGeneric {
                dst: self.read_reg()?,
                pic: PicSlotIdx::from_raw(self.read_u16_var()?),
                sym_idx: self.read_u16_var()?,
                raw_args: self.read_raw_args()?,
            }),
        }
    }
}
