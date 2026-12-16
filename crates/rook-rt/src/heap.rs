// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Copy-On-Modify (`COW`) reference-counted runtime heap and deterministic cycle collector (`rook-rt::heap`).
//!
//! Manages heap vectors/lists ([`VecId`]), compact sequences ([`SeqId`]), lexical environments
//! ([`EnvArena`]), lazy promises ([`PromiseArena`]), lexical closures ([`ClosureId`]), and `S4`
//! slot instances ([`S4ObjId`]):
//! - Numerical vectors never participate in reference cycles and are freed deterministically in
//!   `O(1)` when `RefCountWord::UNIQUE` (`1`) is released — zero stop-the-world pauses!
//! - [`RtHeap::ensure_unique_vec`] mutates in place with **zero** copies (`cow_copies` unchanged)
//!   when `refcount == 1`, and clones + increments `cow_copies` only when `refcount >= 2`.
//! - [`RtHeap::collect_cycles`] performs deterministic root-reachability tracing to reclaim
//!   unreachable recursive closure/environment cycles cleanly.

use crate::abi::{
    ClosureId, DecodedSexp, RefCountWord, S4ObjId, SeqId, Sexp, SexpTag, VecElemKind, VecHeader,
    VecId,
};
use crate::altrep::AltRepRegistry;
use crate::env::EnvArena;
use crate::promise::{PromiseArena, PromiseState};
use crate::regex_engine::RegexCache;
use crate::seq::CompactSeqDesc;
use rook_core::{
    EnvId, InternedStr, PromiseId, RComplex, RDouble, RInteger, RLogical, RRaw, ReleaseOutcome,
    SymbolId,
};
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};

/// Structured R attribute metadata attached to a [`HeapVecSlot`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttrTable {
    /// Element `names` attribute (`character` vector matching element length).
    pub names: Option<Vec<InternedStr>>,
    /// Array dimensions `dim` (`[nrow, ncol, ...]`).
    pub dim: Option<Vec<u64>>,
    /// Per-axis `dimnames` (`list` of optional `character` name vectors).
    pub dimnames: Option<Vec<Option<Vec<InternedStr>>>>,
    /// Explicit `S3` `class` vector (`c("tbl_df", "data.frame")`).
    pub class: Option<Vec<SymbolId>>,
    /// Arbitrary user attributes (`attr(x, "custom")`).
    pub extra: BTreeMap<SymbolId, Sexp>,
}

impl AttrTable {
    /// Returns `true` iff no attributes are attached.
    ///
    /// # Returns
    /// `true` when `names`, `dim`, `dimnames`, `class`, and `extra` are all empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_none()
            && self.dim.is_none()
            && self.dimnames.is_none()
            && self.class.is_none()
            && self.extra.is_empty()
    }
}

/// Strongly-typed homogeneous backing payload of a [`HeapVecSlot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VecData {
    /// Three-valued `logical` vector.
    Logical(
        /// Element buffer.
        Vec<RLogical>,
    ),
    /// Signed 32-bit `integer` vector (`i32::MIN` == `NA_integer_`).
    Int(
        /// Element buffer.
        Vec<RInteger>,
    ),
    /// 64-bit IEEE-754 `double` vector.
    Double(
        /// Element buffer.
        Vec<RDouble>,
    ),
    /// Pair-of-`f64` `complex` vector.
    Complex(
        /// Element buffer.
        Vec<RComplex>,
    ),
    /// Unsigned 8-bit `raw` vector.
    Raw(
        /// Element buffer.
        Vec<RRaw>,
    ),
    /// Interned `character` vector.
    Character(
        /// Element buffer.
        Vec<InternedStr>,
    ),
    /// Generic `list` (`VECSXP`) of boxed [`Sexp`] elements.
    List(
        /// Element buffer.
        Vec<Sexp>,
    ),
}

impl VecData {
    /// Returns the [`VecElemKind`] discriminant for this payload.
    ///
    /// # Returns
    /// Matching [`VecElemKind`].
    #[must_use]
    pub const fn elem_kind(&self) -> VecElemKind {
        match self {
            Self::Logical(_) => VecElemKind::Logical,
            Self::Int(_) => VecElemKind::Int,
            Self::Double(_) => VecElemKind::Double,
            Self::Complex(_) => VecElemKind::Complex,
            Self::Raw(_) => VecElemKind::Raw,
            Self::Character(_) => VecElemKind::Character,
            Self::List(_) => VecElemKind::List,
        }
    }

    /// Returns the element count as `u64`.
    ///
    /// # Returns
    /// Element count.
    #[must_use]
    pub fn len_u64(&self) -> u64 {
        let n = match self {
            Self::Logical(v) => v.len(),
            Self::Int(v) => v.len(),
            Self::Double(v) => v.len(),
            Self::Complex(v) => v.len(),
            Self::Raw(v) => v.len(),
            Self::Character(v) => v.len(),
            Self::List(v) => v.len(),
        };
        u64::try_from(n).unwrap_or(u64::MAX)
    }

    /// Computes whether this payload is completely free of `NA` / `NaN` values.
    ///
    /// # Returns
    /// `true` when `NO_NA` fast-path execution is valid.
    #[must_use]
    pub fn compute_no_na(&self) -> bool {
        match self {
            Self::Logical(v) => v.iter().all(|x| !x.is_na()),
            Self::Int(v) => v.iter().all(|x| !x.is_na()),
            Self::Double(v) => v.iter().all(|x| !x.is_na_or_nan()),
            Self::Complex(v) => v.iter().all(|x| !x.is_na()),
            Self::Raw(_) => true,
            Self::Character(v) => v.iter().all(|x| !x.is_na()),
            Self::List(_) => false,
        }
    }

    /// Returns the contiguous backing slice base address (`0` when empty) widened to `u64`.
    ///
    /// # Returns
    /// Pointer address as `u64` for [`VecHeader::data_addr`].
    #[must_use]
    pub fn base_addr(&self) -> u64 {
        if self.len_u64() == 0 {
            return 0;
        }
        let raw_addr = match self {
            Self::Logical(v) => v.as_ptr().addr(),
            Self::Int(v) => v.as_ptr().addr(),
            Self::Double(v) => v.as_ptr().addr(),
            Self::Complex(v) => v.as_ptr().addr(),
            Self::Raw(v) => v.as_ptr().addr(),
            Self::Character(v) => v.as_ptr().addr(),
            Self::List(v) => v.as_ptr().addr(),
        };
        u64::try_from(raw_addr).unwrap_or(0)
    }
}

/// Heap-allocated vector/list descriptor and payload slot inside [`RtHeap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeapVecSlot {
    /// 1-based [`VecId`] handle.
    pub id: VecId,
    /// `#[repr(C)]` [`VecHeader`] synchronized with `data` and `attrs`.
    pub header: VecHeader,
    /// Homogeneous element payload.
    pub data: VecData,
    /// Attached R attributes (`names`, `dim`, `dimnames`, `class`, custom).
    pub attrs: AttrTable,
    /// `true` while live; `false` after reclamation.
    pub alive: bool,
}

impl HeapVecSlot {
    /// Refreshes `header.len`, `header.data_addr`, `header.rank`, `header.attr_handle`, and flags
    /// after mutating `data` or `attrs`.
    pub fn sync_header(&mut self) {
        self.header.elem_kind = self.data.elem_kind();
        self.header.len = self.data.len_u64();
        self.header.data_addr = self.data.base_addr();
        self.header.rank = self
            .attrs
            .dim
            .as_ref()
            .and_then(|d| u8::try_from(d.len()).ok())
            .unwrap_or(1);
        self.header.flags.set_no_na(self.data.compute_no_na());
        self.header.flags.set_is_object(self.attrs.class.is_some());
        self.header.attr_handle = u32::from(!self.attrs.is_empty());
    }
}

/// Heap-allocated first-class R closure record inside [`RtHeap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureSlot {
    /// 1-based [`ClosureId`] handle.
    pub id: ClosureId,
    /// Ordered formal parameter names.
    pub formals: Vec<SymbolId>,
    /// Compiled function or AST body identifier.
    pub body_tag: u32,
    /// Captured defining lexical [`EnvId`].
    pub env: EnvId,
    /// Additional SSA-captured values.
    pub captures: Vec<Sexp>,
    /// Saturating reference count.
    pub refcount: RefCountWord,
    /// `true` while live; `false` after reclamation.
    pub alive: bool,
}

/// Heap-allocated `S4` class instance slot record inside [`RtHeap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S4ObjSlot {
    /// 1-based [`S4ObjId`] handle.
    pub id: S4ObjId,
    /// Concrete `S4` class name [`SymbolId`].
    pub class_name: SymbolId,
    /// Named slot map (`slot_sym -> Sexp`).
    pub slots: BTreeMap<SymbolId, Sexp>,
    /// Saturating reference count.
    pub refcount: RefCountWord,
    /// `true` while live; `false` after reclamation.
    pub alive: bool,
}

/// Clean-room Copy-On-Modify (`COW`) heap and deterministic cycle-collecting runtime state.
#[derive(Debug, Clone, Default)]
pub struct RtHeap {
    /// Heap vector and list arena.
    pub vecs: Vec<HeapVecSlot>,
    /// Compact sequence arena (`(CompactSeqDesc, alive)`).
    pub seqs: Vec<(CompactSeqDesc, bool)>,
    /// Lexical environment arena.
    pub envs: EnvArena,
    /// Lazy promise arena.
    pub promises: PromiseArena,
    /// Lexical closure arena.
    pub closures: Vec<ClosureSlot>,
    /// `S4` instance arena.
    pub s4_objs: Vec<S4ObjSlot>,
    /// Cumulative number of vector/S4 duplications triggered by `COW` (`refcount >= 2` mutations).
    pub cow_copies: u64,
    /// Reusable `Vec<f64>` scratch buffers avoiding repeated WASM `memory.grow` page allocations.
    pub scratch_f64_pool: Vec<Vec<f64>>,
    /// Reusable `Vec<u64>` radix-sort / histogram scratch buffers.
    pub scratch_u64_pool: Vec<Vec<u64>>,
    /// Per-heap LRU compiled regular-expression pattern cache (`grep*`, `*sub`, `*regexpr`, `*regexec`, `strsplit`).
    pub regex_cache: RegexCache,
    /// Per-heap extensible `AltRep` class descriptor and instance registry.
    pub altrep_registry: AltRepRegistry,
}

impl RtHeap {
    /// Creates a fresh [`RtHeap`] with initialized `BaseEnv`, `GlobalEnv`, and zero `cow_copies`.
    ///
    /// # Returns
    /// Fresh [`RtHeap`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the cumulative count of `COW` vector/object copies (`.rook_cow_copies()`).
    ///
    /// # Returns
    /// Total `COW` copy count since heap creation.
    #[must_use]
    pub const fn cow_copies(&self) -> u64 {
        self.cow_copies
    }

    /// Returns `true` iff `val` is backed by an unmaterialized [`CompactSeqDesc`] (`.rook_is_compact_seq(x)`).
    ///
    /// # Arguments
    /// * `val` - Runtime [`Sexp`] value.
    ///
    /// # Returns
    /// `true` when `val.tag == SexpTag::CompactSeq`.
    #[must_use]
    pub const fn is_compact_seq(val: Sexp) -> bool {
        matches!(val.tag, SexpTag::CompactSeq)
    }

    /// Allocates a fresh single-owner (`Unique`) heap vector from `data` and returns its `(VecId, Sexp)`.
    ///
    /// # Arguments
    /// * `data` - Homogeneous [`VecData`] payload.
    ///
    /// # Returns
    /// `(VecId, Sexp)` with synchronized [`VecHeader`].
    pub fn alloc_vec(&mut self, data: VecData) -> (VecId, Sexp) {
        let id = VecId::from_zero_index(self.vecs.len()).unwrap_or(VecId::MIN);
        let no_na = data.compute_no_na();
        let header =
            VecHeader::new_unique(data.elem_kind(), data.len_u64(), no_na, data.base_addr());
        let flags = header.flags;
        self.vecs.push(HeapVecSlot {
            id,
            header,
            data,
            attrs: AttrTable::default(),
            alive: true,
        });
        (id, Sexp::vector(id, flags))
    }

    /// Allocates an `O(1)` [`CompactSeqDesc`] and returns its `(SeqId, Sexp)`.
    ///
    /// # Arguments
    /// * `desc` - [`CompactSeqDesc`] descriptor.
    ///
    /// # Returns
    /// `(SeqId, Sexp)`.
    pub fn alloc_seq(&mut self, desc: CompactSeqDesc) -> (SeqId, Sexp) {
        let id = SeqId::from_zero_index(self.seqs.len()).unwrap_or(SeqId::MIN);
        self.seqs.push((desc, true));
        (id, Sexp::compact_seq(id))
    }

    /// Allocates a first-class lexical closure and retains its defining environment and captures.
    ///
    /// # Arguments
    /// * `formals` - Formal parameter [`SymbolId`]s.
    /// * `body_tag` - Function/AST body tag.
    /// * `env` - Captured lexical [`EnvId`].
    /// * `captures` - Captured [`Sexp`] values.
    ///
    /// # Returns
    /// `(ClosureId, Sexp)`.
    pub fn alloc_closure(
        &mut self,
        formals: Vec<SymbolId>,
        body_tag: u32,
        env: EnvId,
        captures: Vec<Sexp>,
    ) -> (ClosureId, Sexp) {
        self.retain_sexp(Sexp::environment(env));
        for &c in &captures {
            self.retain_sexp(c);
        }
        let id = ClosureId::from_zero_index(self.closures.len()).unwrap_or(ClosureId::MIN);
        self.closures.push(ClosureSlot {
            id,
            formals,
            body_tag,
            env,
            captures,
            refcount: RefCountWord::UNIQUE,
            alive: true,
        });
        (id, Sexp::closure(id))
    }

    /// Allocates a new `S4` instance slot in the heap.
    ///
    /// # Arguments
    /// * `class_name` - Concrete class [`SymbolId`].
    /// * `slots` - Validated `slot -> Sexp` map.
    ///
    /// # Returns
    /// `(S4ObjId, Sexp)`.
    pub fn alloc_s4(
        &mut self,
        class_name: SymbolId,
        slots: BTreeMap<SymbolId, Sexp>,
    ) -> (S4ObjId, Sexp) {
        for &v in slots.values() {
            self.retain_sexp(v);
        }
        let id = S4ObjId::from_zero_index(self.s4_objs.len()).unwrap_or(S4ObjId::MIN);
        self.s4_objs.push(S4ObjSlot {
            id,
            class_name,
            slots,
            refcount: RefCountWord::UNIQUE,
            alive: true,
        });
        (id, Sexp::s4_object(id))
    }

    /// Borrows a live [`HeapVecSlot`] by [`VecId`].
    ///
    /// # Arguments
    /// * `id` - Target [`VecId`].
    ///
    /// # Returns
    /// Shared reference to [`HeapVecSlot`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is out of bounds or freed.
    pub fn vec_slot(&self, id: VecId) -> RookResult<&HeapVecSlot> {
        self.vecs
            .get(id.zero_index())
            .filter(|s| s.alive)
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid or freed vector {id}"),
                span: None,
            })
    }

    /// Mutably borrows a live [`HeapVecSlot`] by [`VecId`].
    ///
    /// # Arguments
    /// * `id` - Target [`VecId`].
    ///
    /// # Returns
    /// Mutable reference to [`HeapVecSlot`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is out of bounds or freed.
    pub fn vec_slot_mut(&mut self, id: VecId) -> RookResult<&mut HeapVecSlot> {
        self.vecs
            .get_mut(id.zero_index())
            .filter(|s| s.alive)
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid or freed vector {id}"),
                span: None,
            })
    }

    /// Borrows a live [`CompactSeqDesc`] by [`SeqId`].
    ///
    /// # Arguments
    /// * `id` - Target [`SeqId`].
    ///
    /// # Returns
    /// Shared reference to [`CompactSeqDesc`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is out of bounds or freed.
    pub fn seq_slot(&self, id: SeqId) -> RookResult<&CompactSeqDesc> {
        self.seqs
            .get(id.zero_index())
            .filter(|(_, alive)| *alive)
            .map(|(d, _)| d)
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid or freed compact sequence {id}"),
                span: None,
            })
    }

    /// Increments the reference count of `val` if it points to a heap-managed slot.
    ///
    /// # Arguments
    /// * `val` - [`Sexp`] value to retain.
    pub fn retain_sexp(&mut self, val: Sexp) {
        let Some(decoded) = val.decode() else {
            return;
        };
        match decoded {
            DecodedSexp::Null
            | DecodedSexp::Logical(_)
            | DecodedSexp::Int(_)
            | DecodedSexp::Double(_)
            | DecodedSexp::Raw(_)
            | DecodedSexp::Str(_) => {}
            DecodedSexp::Vector(id) => {
                let _ = self
                    .vecs
                    .get_mut(id.zero_index())
                    .filter(|s| s.alive)
                    .map(|s| s.header.refcount = s.header.refcount.retain());
            }
            DecodedSexp::CompactSeq(id) => {
                let _ = self
                    .seqs
                    .get_mut(id.zero_index())
                    .filter(|(_, alive)| *alive)
                    .map(|(d, _)| d.refcount = d.refcount.retain());
            }
            DecodedSexp::Environment(id) => {
                let _ = self
                    .envs
                    .frames
                    .get_mut(id.zero_index())
                    .filter(|f| f.alive)
                    .map(|f| f.refcount = f.refcount.retain());
            }
            DecodedSexp::Promise(id) => {
                let _ = self
                    .promises
                    .slots
                    .get_mut(id.zero_index())
                    .filter(|p| p.alive)
                    .map(|p| p.refcount = p.refcount.retain());
            }
            DecodedSexp::Closure(id) => {
                let _ = self
                    .closures
                    .get_mut(id.zero_index())
                    .filter(|c| c.alive)
                    .map(|c| c.refcount = c.refcount.retain());
            }
            DecodedSexp::S4Object(id) => {
                let _ = self
                    .s4_objs
                    .get_mut(id.zero_index())
                    .filter(|o| o.alive)
                    .map(|o| o.refcount = o.refcount.retain());
            }
        }
    }

    /// Decrements the reference count of `val` and deterministically frees the backing slot (plus
    /// child references) whenever a `Unique` (`1`) count drops to zero.
    ///
    /// # Arguments
    /// * `val` - [`Sexp`] value to release.
    pub fn release_sexp(&mut self, val: Sexp) {
        let mut work = vec![val];
        while let Some(cur) = work.pop() {
            let Some(decoded) = cur.decode() else {
                continue;
            };
            match decoded {
                DecodedSexp::Null
                | DecodedSexp::Logical(_)
                | DecodedSexp::Int(_)
                | DecodedSexp::Double(_)
                | DecodedSexp::Raw(_)
                | DecodedSexp::Str(_) => {}
                DecodedSexp::Vector(id) => self.release_vec_slot(id, &mut work),
                DecodedSexp::CompactSeq(id) => {
                    if let Some((desc, alive)) =
                        self.seqs.get_mut(id.zero_index()).filter(|(_, a)| *a)
                    {
                        let (next, out) = desc.refcount.release();
                        desc.refcount = next;
                        if out == ReleaseOutcome::Deallocate {
                            *alive = false;
                        }
                    }
                }
                DecodedSexp::Environment(id) => self.release_env_slot(id, &mut work),
                DecodedSexp::Promise(id) => self.release_promise_slot(id, &mut work),
                DecodedSexp::Closure(id) => self.release_closure_slot(id, &mut work),
                DecodedSexp::S4Object(id) => self.release_s4_slot(id, &mut work),
            }
        }
    }

    /// Releases a `Vector` slot and queues child list/attribute [`Sexp`]s on deallocation.
    ///
    /// # Arguments
    /// * `id` - [`VecId`].
    /// * `work` - Cascaded release queue.
    fn release_vec_slot(&mut self, id: VecId, work: &mut Vec<Sexp>) {
        let Some(slot) = self.vecs.get_mut(id.zero_index()).filter(|s| s.alive) else {
            return;
        };
        let (next, out) = slot.header.refcount.release();
        slot.header.refcount = next;
        if out == ReleaseOutcome::Deallocate {
            slot.alive = false;
            if let VecData::List(items) = &mut slot.data {
                work.append(items);
            }
            for (_, av) in std::mem::take(&mut slot.attrs.extra) {
                work.push(av);
            }
        }
    }

    /// Releases an `EnvFrame` slot and queues bound [`Sexp`]s + parent [`EnvId`] on deallocation.
    ///
    /// # Arguments
    /// * `id` - [`EnvId`].
    /// * `work` - Cascaded release queue.
    fn release_env_slot(&mut self, id: EnvId, work: &mut Vec<Sexp>) {
        let Some(frame) = self
            .envs
            .frames
            .get_mut(id.zero_index())
            .filter(|f| f.alive)
        else {
            return;
        };
        let (next, out) = frame.refcount.release();
        frame.refcount = next;
        if out == ReleaseOutcome::Deallocate {
            frame.alive = false;
            for (_, v) in frame.bindings.all_values() {
                work.push(v);
            }
        }
    }

    /// Releases a `PromiseSlot` and queues its captured env or memoized value on deallocation.
    ///
    /// # Arguments
    /// * `id` - [`PromiseId`].
    /// * `work` - Cascaded release queue.
    fn release_promise_slot(&mut self, id: PromiseId, work: &mut Vec<Sexp>) {
        let Some(slot) = self
            .promises
            .slots
            .get_mut(id.zero_index())
            .filter(|p| p.alive)
        else {
            return;
        };
        let (next, out) = slot.refcount.release();
        slot.refcount = next;
        if out == ReleaseOutcome::Deallocate {
            slot.alive = false;
            match slot.state {
                PromiseState::Unevaluated { env } | PromiseState::UnderEvaluation { env } => {
                    work.push(Sexp::environment(env));
                }
                PromiseState::Evaluated { value } => work.push(value),
            }
        }
    }

    /// Releases a `ClosureSlot` and queues its `env` + `captures` on deallocation.
    ///
    /// # Arguments
    /// * `id` - [`ClosureId`].
    /// * `work` - Cascaded release queue.
    fn release_closure_slot(&mut self, id: ClosureId, work: &mut Vec<Sexp>) {
        let Some(clos) = self.closures.get_mut(id.zero_index()).filter(|c| c.alive) else {
            return;
        };
        let (next, out) = clos.refcount.release();
        clos.refcount = next;
        if out == ReleaseOutcome::Deallocate {
            clos.alive = false;
            work.push(Sexp::environment(clos.env));
            work.append(&mut clos.captures);
        }
    }

    /// Releases an `S4ObjSlot` and queues its slot [`Sexp`]s on deallocation.
    ///
    /// # Arguments
    /// * `id` - [`S4ObjId`].
    /// * `work` - Cascaded release queue.
    fn release_s4_slot(&mut self, id: S4ObjId, work: &mut Vec<Sexp>) {
        let Some(obj) = self.s4_objs.get_mut(id.zero_index()).filter(|o| o.alive) else {
            return;
        };
        let (next, out) = obj.refcount.release();
        obj.refcount = next;
        if out == ReleaseOutcome::Deallocate {
            obj.alive = false;
            for (_, v) in std::mem::take(&mut obj.slots) {
                work.push(v);
            }
        }
    }

    /// Ensures `id` has `Unique` (`1`) single ownership for destructive mutation:
    /// - If `refcount == 1`, returns `id` immediately with **zero** vector copies!
    /// - If `refcount >= 2` (`Shared` or `Immortal`), duplicates the payload/attributes, decrements
    ///   the shared slot, increments `cow_copies`, and returns the fresh `Unique` [`VecId`].
    ///
    /// # Arguments
    /// * `id` - Input [`VecId`].
    ///
    /// # Returns
    /// Mutable single-owner [`VecId`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is invalid or freed.
    pub fn ensure_unique_vec(&mut self, id: VecId) -> RookResult<VecId> {
        let (is_unique, cloned_data, cloned_attrs) = {
            let slot = self.vec_slot(id)?;
            if slot.header.refcount.is_unique() {
                (true, VecData::Raw(Vec::new()), AttrTable::default())
            } else {
                (false, slot.data.clone(), slot.attrs.clone())
            }
        };
        if is_unique {
            return Ok(id);
        }
        if let VecData::List(items) = &cloned_data {
            for &item in items {
                self.retain_sexp(item);
            }
        }
        for &av in cloned_attrs.extra.values() {
            self.retain_sexp(av);
        }
        let _ = self.vecs.get_mut(id.zero_index()).map(|orig| {
            let (next, _) = orig.header.refcount.release();
            orig.header.refcount = next;
        });
        let (new_id, _) = self.alloc_vec(cloned_data);
        let _ = self.vecs.get_mut(new_id.zero_index()).map(|new_slot| {
            new_slot.attrs = cloned_attrs;
            new_slot.sync_header();
        });
        self.cow_copies = self.cow_copies.saturating_add(1);
        Ok(new_id)
    }

    /// Materializes a [`SeqId`] compact sequence lazily into a mutable `Unique` [`VecId`] upon
    /// sub-assignment or attribute mutation (`x <- 1:10; x[2] <- 99`).
    ///
    /// # Arguments
    /// * `seq_id` - Source [`SeqId`].
    ///
    /// # Returns
    /// Newly materialized `Unique` [`VecId`].
    ///
    /// # Errors
    /// Propagates invalid `SeqId` or oversized sequence materialization errors.
    pub fn materialize_seq_for_mutation(&mut self, seq_id: SeqId) -> RookResult<VecId> {
        let desc = *self.seq_slot(seq_id)?;
        let vec_data = if let Some(ints) = desc.materialize_i32() {
            VecData::Int(ints)
        } else {
            VecData::Double(desc.materialize_f64()?)
        };
        self.release_sexp(Sexp::compact_seq(seq_id));
        let (vid, _) = self.alloc_vec(vec_data);
        Ok(vid)
    }

    /// Runs deterministic cycle collection starting from `roots` (plus immortal `base_env` and
    /// `global_env`), reclaiming unreachable reference cycles (such as recursive closures bound
    /// inside their own lexical `EnvFrame`).
    /// Traces and marks reachable heap objects starting from `roots` and immortal anchors.
    ///
    /// # Arguments
    /// * `roots` - Active stack / register root [`Sexp`] values.
    ///
    /// # Returns
    /// Populated [`MarkSets`] of reachable heap identifiers.
    fn trace_reachable(&self, roots: &[Sexp]) -> MarkSets {
        let mut marks = MarkSets::default();

        let mut stack: Vec<Sexp> = roots.to_vec();
        stack.push(Sexp::environment(self.envs.base_env));
        stack.push(Sexp::environment(self.envs.global_env));

        for s in &self.vecs {
            if s.alive && s.header.refcount.is_immortal() {
                stack.push(Sexp::vector(s.id, s.header.flags));
            }
        }

        while let Some(cur) = stack.pop() {
            let Some(dec) = cur.decode() else {
                continue;
            };
            self.visit_decoded_sexp(dec, &mut stack, &mut marks);
        }

        marks
    }

    /// Visits a single decoded [`DecodedSexp`] during cycle-collector graph tracing.
    ///
    /// # Arguments
    /// * `dec` - Decoded [`DecodedSexp`] node.
    /// * `stack` - DFS worklist of [`Sexp`] references to visit.
    /// * `marks` - Mutable [`MarkSets`] accumulator.
    fn visit_decoded_sexp(&self, dec: DecodedSexp, stack: &mut Vec<Sexp>, marks: &mut MarkSets) {
        match dec {
            DecodedSexp::Null
            | DecodedSexp::Logical(_)
            | DecodedSexp::Int(_)
            | DecodedSexp::Double(_)
            | DecodedSexp::Raw(_)
            | DecodedSexp::Str(_) => {}
            DecodedSexp::Vector(id) => {
                if marks.vecs.insert(id) {
                    for s in self
                        .vecs
                        .get(id.zero_index())
                        .into_iter()
                        .filter(|s| s.alive)
                    {
                        if let VecData::List(items) = &s.data {
                            stack.extend(items.iter().copied());
                        }
                        stack.extend(s.attrs.extra.values().copied());
                    }
                }
            }
            DecodedSexp::CompactSeq(id) => {
                marks.seqs.insert(id);
            }
            DecodedSexp::Environment(id) => {
                if marks.envs.insert(id) {
                    for f in self
                        .envs
                        .frames
                        .get(id.zero_index())
                        .into_iter()
                        .filter(|f| f.alive)
                    {
                        if let Some(p) = f.parent {
                            stack.push(Sexp::environment(p));
                        }
                        for (_, v) in f.bindings.all_values() {
                            stack.push(v);
                        }
                    }
                }
            }
            DecodedSexp::Promise(id) => {
                if marks.proms.insert(id) {
                    for p in self
                        .promises
                        .slots
                        .get(id.zero_index())
                        .into_iter()
                        .filter(|p| p.alive)
                    {
                        match p.state {
                            PromiseState::Unevaluated { env }
                            | PromiseState::UnderEvaluation { env } => {
                                stack.push(Sexp::environment(env));
                            }
                            PromiseState::Evaluated { value } => stack.push(value),
                        }
                    }
                }
            }
            DecodedSexp::Closure(id) => {
                if marks.clos.insert(id) {
                    for c in self
                        .closures
                        .get(id.zero_index())
                        .into_iter()
                        .filter(|c| c.alive)
                    {
                        stack.push(Sexp::environment(c.env));
                        stack.extend(c.captures.iter().copied());
                    }
                }
            }
            DecodedSexp::S4Object(id) => {
                if marks.s4.insert(id) {
                    for o in self
                        .s4_objs
                        .get(id.zero_index())
                        .into_iter()
                        .filter(|o| o.alive)
                    {
                        stack.extend(o.slots.values().copied());
                    }
                }
            }
        }
    }

    /// Runs deterministic mark-sweep cycle collection over environments, closures, promises,
    /// lists, and S4 objects reachable from `roots` (plus `.BaseEnv` / `.GlobalEnv`).
    ///
    /// # Arguments
    /// * `roots` - Active stack / register root [`Sexp`] values.
    ///
    /// # Returns
    /// Total number of heap objects (`EnvFrame`, `ClosureSlot`, `HeapVecSlot`, `PromiseSlot`, `S4ObjSlot`)
    /// reclaimed by the cycle sweep.
    pub fn collect_cycles(&mut self, roots: &[Sexp]) -> usize {
        let marks = self.trace_reachable(roots);
        self.sweep_unmarked(&marks)
    }

    /// Sweeps unmarked live heap slots after [`Self::collect_cycles`] tracing completes.
    ///
    /// # Arguments
    /// * `marks` - Reachable [`MarkSets`] computed during mark tracing.
    ///
    /// # Returns
    /// Count of swept unreachable slots.
    fn sweep_unmarked(&mut self, marks: &MarkSets) -> usize {
        let mut swept = 0_usize;
        for s in &mut self.vecs {
            if s.alive && !marks.vecs.contains(&s.id) {
                s.alive = false;
                swept = swept.saturating_add(1);
            }
        }
        for (idx, (_, alive)) in self.seqs.iter_mut().enumerate() {
            let sid = SeqId::from_zero_index(idx).unwrap_or(SeqId::MIN);
            if *alive && !marks.seqs.contains(&sid) {
                *alive = false;
                swept = swept.saturating_add(1);
            }
        }
        for f in &mut self.envs.frames {
            if f.alive && !f.refcount.is_immortal() && !marks.envs.contains(&f.id) {
                f.alive = false;
                swept = swept.saturating_add(1);
            }
        }
        for p in &mut self.promises.slots {
            if p.alive && !marks.proms.contains(&p.id) {
                p.alive = false;
                swept = swept.saturating_add(1);
            }
        }
        for c in &mut self.closures {
            if c.alive && !marks.clos.contains(&c.id) {
                c.alive = false;
                swept = swept.saturating_add(1);
            }
        }
        for o in &mut self.s4_objs {
            if o.alive && !marks.s4.contains(&o.id) {
                o.alive = false;
                swept = swept.saturating_add(1);
            }
        }
        swept
    }

    /// Checks out a pre-warmed `Vec<f64>` scratch buffer with capacity `>= min_cap`.
    ///
    /// # Arguments
    /// * `min_cap` - Minimum required `f64` element capacity.
    ///
    /// # Returns
    /// Empty `Vec<f64>` with `capacity() >= min_cap`.
    #[must_use]
    pub fn checkout_scratch_f64(&mut self, min_cap: usize) -> Vec<f64> {
        self.scratch_f64_pool.pop().map_or_else(
            || Vec::with_capacity(min_cap),
            |mut buf| {
                buf.clear();
                if buf.capacity() < min_cap {
                    buf.reserve(min_cap);
                }
                buf
            },
        )
    }

    /// Returns a `Vec<f64>` scratch buffer to `self.scratch_f64_pool` (retaining up to `8` slabs).
    ///
    /// # Arguments
    /// * `buf` - Scratch buffer to recycle.
    pub fn checkin_scratch_f64(&mut self, mut buf: Vec<f64>) {
        if self.scratch_f64_pool.len() < 8 {
            buf.clear();
            self.scratch_f64_pool.push(buf);
        }
    }

    /// Checks out a pre-warmed `Vec<u64>` scratch buffer with capacity `>= min_cap`.
    ///
    /// # Arguments
    /// * `min_cap` - Minimum required `u64` element capacity.
    ///
    /// # Returns
    /// Empty `Vec<u64>` with `capacity() >= min_cap`.
    #[must_use]
    pub fn checkout_scratch_u64(&mut self, min_cap: usize) -> Vec<u64> {
        self.scratch_u64_pool.pop().map_or_else(
            || Vec::with_capacity(min_cap),
            |mut buf| {
                buf.clear();
                if buf.capacity() < min_cap {
                    buf.reserve(min_cap);
                }
                buf
            },
        )
    }

    /// Returns a `Vec<u64>` scratch buffer to `self.scratch_u64_pool` (retaining up to `8` slabs).
    ///
    /// # Arguments
    /// * `buf` - Scratch buffer to recycle.
    pub fn checkin_scratch_u64(&mut self, mut buf: Vec<u64>) {
        if self.scratch_u64_pool.len() < 8 {
            buf.clear();
            self.scratch_u64_pool.push(buf);
        }
    }

    /// Releases pooled scratch slabs and shrinks dead heap vector backing allocations.
    pub fn trim_scratch_pools(&mut self) {
        self.scratch_f64_pool.clear();
        self.scratch_f64_pool.shrink_to_fit();
        self.scratch_u64_pool.clear();
        self.scratch_u64_pool.shrink_to_fit();
        for slot in &mut self.vecs {
            if !slot.alive {
                slot.data = VecData::Raw(Vec::new());
            }
        }
    }
}

/// Reachable heap identifier sets accumulated during [`RtHeap::collect_cycles`].
#[derive(Default)]
struct MarkSets {
    /// Reachable [`VecId`]s.
    vecs: BTreeSet<VecId>,
    /// Reachable [`SeqId`]s.
    seqs: BTreeSet<SeqId>,
    /// Reachable [`EnvId`]s.
    envs: BTreeSet<EnvId>,
    /// Reachable [`PromiseId`]s.
    proms: BTreeSet<PromiseId>,
    /// Reachable [`ClosureId`]s.
    clos: BTreeSet<ClosureId>,
    /// Reachable [`S4ObjId`]s.
    s4: BTreeSet<S4ObjId>,
}
