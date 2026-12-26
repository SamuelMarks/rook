// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! S3 (`UseMethod`, `NextMethod`, Group Generics), S4 schemas, and 4-way PIC caches (`rook-eval-core::oop`).
//!
//! Implements single-evaluation `UseMethod`, `registerS3method`, `NextMethod` `.Class`/argument
//! forwarding, `Ops` double-dispatch conflict warnings, and S4/S7 inheritance resolution.

/// S3 `Ops` double-dispatch, `Math`/`Summary`/`Complex` group resolution, `print`, and conditions.
///
pub mod group_generics;
/// S3 `UseMethod`, `NextMethod`, `registerS3method` lookup, and implicit/explicit class helpers.
///
pub mod s3_dispatch;
/// S4/S7 inheritance distance, slot schema validation, and 1-argument `standardGeneric` lookup.
///
pub mod s7_dispatch;

pub use s3_dispatch::{
    extract_any_s3_generic_name, extract_simple_s3_generic_name, implicit_unclassed_s3_class,
    is_s3_dotted_binding, single_explicit_s3_class,
};
pub use s7_dispatch::{S4ClassDef, S4GenericDef, S4MethodDef, extract_s4_generic_name};

use crate::value::{AtomicStorage, ClosureVal, CompactSeqMode, RVal};
use rook_rt_core::VecElemKind;
use std::cell::{Ref, RefCell, RefMut};
use std::num::NonZeroU32;
use std::rc::Rc;

/// Monotonic epoch bumped whenever `setClass`, `setGeneric`, or `setMethod` mutates S4 dispatch tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct S4DispatchEpoch(
    /// Raw monotonic 64-bit S4 dispatch cache epoch counter.
    u64,
);

impl S4DispatchEpoch {
    /// Initial unmutated S4 dispatch epoch (`0`).
    pub const INITIAL: Self = Self(0);

    /// Wraps a raw `u64` epoch value.
    ///
    /// # Arguments
    /// * `raw` - Raw epoch counter.
    ///
    /// # Returns
    /// Typed [`S4DispatchEpoch`].
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw `u64` epoch value.
    ///
    /// # Returns
    /// Raw epoch counter.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Increments this epoch saturatingly by `1` to invalidate cached S4 method resolutions.
    pub const fn bump(&mut self) {
        self.0 = self.0.saturating_add(1);
    }
}

/// Non-zero 32-bit receiver class signature identifier used in 4-way [`S3CallSitePic`] slots.
///
/// IDs `1..=16` represent unclassed built-in implicit R classes (`NULL`, `logical`, `integer`,
/// `numeric`, `complex`, `character`, `raw`, `list`, `pairlist`, `expression`, `call`, `name`,
/// `function`, `environment`, `matrix`, `array`), while `17..=u32::MAX` hash single explicit S3
/// or S4 class names with zero heap allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct ClassSignatureId(
    /// Underlying non-zero 32-bit signature digest.
    NonZeroU32,
);

impl ClassSignatureId {
    /// Constructs a [`ClassSignatureId`] from a `u32`, clamping `0` to `1`.
    ///
    /// # Arguments
    /// * `raw` - Raw 32-bit identifier (`0` is normalized to `1`).
    ///
    /// # Returns
    /// Non-zero [`ClassSignatureId`].
    #[must_use]
    pub const fn from_raw_clamped(raw: u32) -> Self {
        match NonZeroU32::new(raw) {
            Some(nz) => Self(nz),
            None => Self(NonZeroU32::MIN),
        }
    }

    /// Returns the raw `u32` signature value.
    ///
    /// # Returns
    /// Non-zero `u32` identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }

    /// Computes a non-zero FNV-1a signature (`17..=u32::MAX`) for an explicit S3 or S4 class name.
    ///
    /// # Arguments
    /// * `class_name` - Explicit S3 or S4 class name.
    /// * `is_s4` - `true` when `val` is an [`RVal::S4`] formal object.
    ///
    /// # Returns
    /// Hashed [`ClassSignatureId`] (`>= 17`).
    #[must_use]
    pub fn for_explicit_class(class_name: &str, is_s4: bool) -> Self {
        let mut h: u32 = if is_s4 { 0x9e37_79b9 } else { 0x811c_9dc5 };
        for &b in class_name.as_bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        let shifted = h.max(17);
        Self::from_raw_clamped(shifted)
    }

    /// Classifies `val` into `(ClassSignatureId, Option<&str>)` without heap allocation (`None` if multi-class).
    ///
    /// # Arguments
    /// * `val` - Receiver [`RVal`] at a generic call site.
    ///
    /// # Returns
    /// `Some((sig_id, explicit_class))` for unclassed, `matrix`/`array`, single-class S3, or S4 objects.
    #[must_use]
    pub fn classify(val: &RVal) -> Option<(Self, Option<&str>)> {
        if let Some(attrs) = val.attrs() {
            if let Some(cls_vec) = attrs.class.as_deref()
                && !cls_vec.is_empty()
            {
                let [only] = cls_vec else {
                    return None;
                };
                return Some((Self::for_explicit_class(only, false), Some(only.as_str())));
            }
            if let Some(dims) = attrs.dim.as_deref() {
                let code = if dims.len() == 2 { 15 } else { 16 };
                return Some((Self::from_raw_clamped(code), None));
            }
        }
        let code: u32 = match val {
            RVal::S4(s4) => {
                return Some((
                    Self::for_explicit_class(&s4.class_name, true),
                    Some(s4.class_name.as_str()),
                ));
            }
            RVal::Null => 1,
            RVal::Atomic(vb) => match &vb.storage {
                AtomicStorage::Logical(_) => 2,
                AtomicStorage::Integer(_) => 3,
                AtomicStorage::Double(_) => 4,
                AtomicStorage::Complex(_) => 5,
                AtomicStorage::Character(_) => 6,
                AtomicStorage::Raw(_) => 7,
            },
            RVal::CompactSeq(_, CompactSeqMode::Integer, _) => 3,
            RVal::CompactSeq(_, CompactSeqMode::Double, _) => 4,
            RVal::AltRep(ab) => match ab.vec.elem_kind() {
                VecElemKind::Logical => 2,
                VecElemKind::Int => 3,
                VecElemKind::Double => 4,
                VecElemKind::Complex => 5,
                VecElemKind::Character => 6,
                VecElemKind::Raw => 7,
                VecElemKind::List => 8,
            },
            RVal::List(lb) => {
                if lb.is_expr_vec {
                    10
                } else if lb.is_pairlist {
                    9
                } else {
                    8
                }
            }
            RVal::Call(_) => 11,
            RVal::Symbol(_) | RVal::MissingArg => 12,
            RVal::Closure(_) | RVal::Builtin(_) => 13,
            RVal::Env(_) => 14,
            RVal::ExternalPtr(_) => 17,
            RVal::WeakRef(_) => 18,
        };
        Some((Self::from_raw_clamped(code), None))
    }
}

/// Number of polymorphic inline cache lanes per [`S3CallSitePic`].
pub const PIC_WAYS: usize = 4;

/// Cached classification of the resolved callee closure at a [`S3CallSitePic`] call site.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PicGenericKind {
    /// Callee has not yet been inspected or its closure identity changed.
    #[default]
    Unknown,
    /// Callee is a regular closure (not a 1-arg `UseMethod` or `standardGeneric` dispatcher).
    NotGeneric,
    /// Callee is a 1-parameter S3 `UseMethod("<generic>")` closure.
    S3UseMethod(
        /// Shared generic name string.
        Rc<str>,
    ),
    /// Callee is a 1-parameter S4 `standardGeneric("<generic>")` closure.
    S4StandardGeneric(
        /// Shared generic name string.
        Rc<str>,
    ),
}

/// Single lane inside a 4-way [`S3CallSitePic`].
#[derive(Debug, Clone)]
pub struct S3PicEntry {
    /// `S3DispatchEpoch` captured when this lane was populated.
    pub s3_epoch: S3DispatchEpoch,
    /// `S4DispatchEpoch` captured when this lane was populated.
    pub s4_epoch: S4DispatchEpoch,
    /// Receiver [`ClassSignatureId`].
    pub sig_id: ClassSignatureId,
    /// Exact explicit class name (`None` for built-in implicit classes `1..=16`).
    pub explicit_class: Option<Rc<str>>,
    /// Resolved target method [`ClosureVal`] (`params.len() == 1`, eligible for `FastPlan`).
    pub target_method: Rc<ClosureVal>,
}

/// 4-way Polymorphic Inline Cache (`PIC`) attached to a `FastRegOp::CallGeneric` call site.
///
/// Dispatches monomorphic, bimorphic, and up-to-4-way polymorphic S3/S4 loops directly into
/// target method [`crate::fast_ir::CompiledClosurePlan`]s with zero heap allocations.
#[derive(Debug, Clone, Default)]
pub struct S3CallSitePic {
    /// `ClosureVal::id` of the last observed generic callee at this call site.
    pub cached_callee_id: u32,
    /// Cached [`PicGenericKind`] for `cached_callee_id`.
    pub cached_kind: PicGenericKind,
    /// Fixed 4-way inline cache lanes.
    entries: [Option<S3PicEntry>; PIC_WAYS],
    /// Next round-robin replacement index in `0..PIC_WAYS`.
    next_way: u8,
    /// Total fast-path PIC lane hits recorded at this call site.
    pub hits: u64,
    /// Total PIC misses recorded at this call site.
    pub misses: u64,
}

impl S3CallSitePic {
    /// Creates an empty 4-way [`S3CallSitePic`].
    ///
    /// # Returns
    /// Empty [`S3CallSitePic`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Classifies `cl` into [`PicGenericKind`], reusing `cached_kind` or flushing lanes on callee change.
    ///
    /// # Arguments
    /// * `cl` - Resolved callee [`ClosureVal`].
    ///
    /// # Returns
    /// Cloned [`PicGenericKind`] classification.
    pub fn classify_callee(&mut self, cl: &ClosureVal) -> PicGenericKind {
        if self.cached_callee_id == cl.id && self.cached_kind != PicGenericKind::Unknown {
            return self.cached_kind.clone();
        }
        self.cached_callee_id = cl.id;
        self.entries = [None, None, None, None];
        self.next_way = 0;
        let kind = extract_any_s3_generic_name(cl).map_or_else(
            || {
                extract_s4_generic_name(cl).map_or(PicGenericKind::NotGeneric, |g| {
                    PicGenericKind::S4StandardGeneric(Rc::from(g))
                })
            },
            |g| PicGenericKind::S3UseMethod(Rc::from(g)),
        );
        self.cached_kind = kind.clone();
        kind
    }

    /// Probes all 4 ways for `(s3_epoch, s4_epoch, sig_id, explicit_cls)` with zero heap allocations.
    ///
    /// # Arguments
    /// * `s3_epoch` - Current [`S3DispatchEpoch`].
    /// * `s4_epoch` - Current [`S4DispatchEpoch`].
    /// * `sig_id` - Receiver [`ClassSignatureId`].
    /// * `explicit_cls` - Optional explicit single class slice.
    ///
    /// # Returns
    /// `Some(Rc<ClosureVal>)` on PIC hit (incrementing `self.hits`), or `None` on miss.
    pub fn probe(
        &mut self,
        s3_epoch: S3DispatchEpoch,
        s4_epoch: S4DispatchEpoch,
        sig_id: ClassSignatureId,
        explicit_cls: Option<&str>,
    ) -> Option<Rc<ClosureVal>> {
        for slot in self.entries.iter().flatten() {
            if slot.sig_id == sig_id
                && slot.s3_epoch == s3_epoch
                && slot.s4_epoch == s4_epoch
                && slot.explicit_class.as_deref() == explicit_cls
            {
                self.hits = self.hits.saturating_add(1);
                return Some(slot.target_method.clone());
            }
        }
        None
    }

    /// Records a resolved target method into the next round-robin lane (`0..4`) and increments `self.misses`.
    ///
    /// # Arguments
    /// * `entry` - Newly resolved [`S3PicEntry`].
    pub fn insert(&mut self, entry: S3PicEntry) {
        self.misses = self.misses.saturating_add(1);
        let [e0, e1, e2, e3] = &mut self.entries;
        match self.next_way {
            0 => {
                *e0 = Some(entry);
                self.next_way = 1;
            }
            1 => {
                *e1 = Some(entry);
                self.next_way = 2;
            }
            2 => {
                *e2 = Some(entry);
                self.next_way = 3;
            }
            _ => {
                *e3 = Some(entry);
                self.next_way = 0;
            }
        }
    }
}

/// Interior-mutable per-plan table of [`S3CallSitePic`] slots with structural slot-count `PartialEq`.
#[derive(Debug, Default)]
pub struct PicTable(
    /// Underlying `RefCell`-wrapped PIC vector indexed by [`crate::fast_ir::PicSlotIdx`].
    RefCell<Vec<S3CallSitePic>>,
);

impl Clone for PicTable {
    /// Clones a fresh unpopulated [`PicTable`] with identical slot count.
    ///
    /// # Returns
    /// Fresh [`PicTable`] of length `self.len()`.
    fn clone(&self) -> Self {
        Self::with_count(self.len())
    }
}

impl PartialEq for PicTable {
    /// Compares two [`PicTable`] instances by structural call-site count.
    ///
    /// # Arguments
    /// * `other` - Right-hand [`PicTable`].
    ///
    /// # Returns
    /// `true` when both tables have equal call-site slot counts.
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
    }
}

impl Eq for PicTable {}

impl PicTable {
    /// Creates a [`PicTable`] pre-populated with `count` empty [`S3CallSitePic`] slots.
    ///
    /// # Arguments
    /// * `count` - Number of `CallGeneric` PIC call sites in the plan.
    ///
    /// # Returns
    /// Initialized [`PicTable`].
    #[must_use]
    pub fn with_count(count: usize) -> Self {
        Self(RefCell::new(
            (0..count).map(|_| S3CallSitePic::new()).collect(),
        ))
    }

    /// Returns the number of PIC slots in this table.
    ///
    /// # Returns
    /// Slot count.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }

    /// Returns `true` when this table contains zero PIC slots.
    ///
    /// # Returns
    /// `true` iff `self.len() == 0`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }

    /// Borrows the PIC slot slice immutably for inspection and metrics verification.
    ///
    /// # Returns
    /// [`Ref`] guard over `Vec<S3CallSitePic>`.
    #[must_use]
    pub fn borrow(&self) -> Ref<'_, Vec<S3CallSitePic>> {
        self.0.borrow()
    }

    /// Borrows the PIC slot vector mutably during `CallGeneric` dispatch.
    ///
    /// # Returns
    /// [`RefMut`] guard over `Vec<S3CallSitePic>`.
    pub fn borrow_mut(&self) -> RefMut<'_, Vec<S3CallSitePic>> {
        self.0.borrow_mut()
    }
}

/// Monotonic epoch bumped when `registerS3method` runs or a dotted `<generic>.<class>` binding changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct S3DispatchEpoch(
    /// Raw monotonic 64-bit S3 dispatch cache epoch counter.
    u64,
);

impl S3DispatchEpoch {
    /// Initial unmutated S3 dispatch epoch (`0`).
    pub const INITIAL: Self = Self(0);

    /// Wraps a raw `u64` epoch value.
    ///
    /// # Arguments
    /// * `raw` - Raw epoch counter.
    ///
    /// # Returns
    /// Typed [`S3DispatchEpoch`].
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw `u64` epoch value.
    ///
    /// # Returns
    /// Raw epoch counter.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Increments this epoch saturatingly by `1` to invalidate cached S3 method resolutions.
    pub const fn bump(&mut self) {
        self.0 = self.0.saturating_add(1);
    }
}

/// Maximum number of inline cache entries retained per S3 lookup table before FIFO ring eviction.
pub const MAX_S3_CACHE_SLOTS: usize = 32;

/// Cached S3 `UseMethod` resolution for an unclassed or single-class receiver.
#[derive(Debug, Clone)]
pub(super) struct S3UseMethodSlot {
    /// `S3DispatchEpoch` when this entry was populated.
    pub(super) epoch: S3DispatchEpoch,
    /// Normalized lexical search environment id.
    pub(super) search_env: u32,
    /// Generic function name.
    pub(super) generic: String,
    /// Receiver implicit or single explicit class name.
    pub(super) class_name: String,
    /// Resolved `<generic>.<cls>` or `<generic>.default` method name.
    pub(super) method_name: String,
    /// Resolved callable (`Closure` or `Builtin`).
    pub(super) method_fn: RVal,
    /// `.Class` tail (`[class_name]` for direct class match, empty for `.default` fallback).
    pub(super) remaining_classes: Vec<String>,
}

/// Cached S3 operator or group-generic (`Ops`, `Math`, `Summary`, `Complex`) resolution slot.
#[derive(Debug, Clone)]
pub(super) struct S3OpCacheSlot {
    /// `S3DispatchEpoch` when this entry was populated.
    pub(super) epoch: S3DispatchEpoch,
    /// Normalized lexical search environment id.
    pub(super) search_env: u32,
    /// Primitive operator or generic name.
    pub(super) op: String,
    /// Optional S3 group generic name (`"Ops"`, `"Math"`, `"Summary"`, `"Complex"`).
    pub(super) group: Option<&'static str>,
    /// Single explicit S3 class name.
    pub(super) class_name: String,
    /// Resolved `(method_name, method_fn, remaining_classes)` or `None` when unimplemented.
    pub(super) resolved: Option<(String, RVal, Vec<String>)>,
}

/// Epoch-guarded inline S3 polymorphic dispatch cache stored on [`crate::vm::Vm`].
#[derive(Debug, Clone, Default)]
pub struct S3MethodCache {
    /// Bounded `UseMethod` cache slots.
    use_method_slots: Vec<S3UseMethodSlot>,
    /// Next FIFO overwrite index for `use_method_slots`.
    use_method_cursor: usize,
    /// Bounded operator / group-generic cache slots.
    op_slots: Vec<S3OpCacheSlot>,
    /// Next FIFO overwrite index for `op_slots`.
    op_cursor: usize,
}

/// Outcome of probing [`S3MethodCache`] for an operator or group-generic entry.
#[derive(Debug, Clone)]
pub(super) enum S3OpCacheProbe {
    /// No valid cache entry matched the current [`S3DispatchEpoch`] and lookup key.
    Miss,
    /// Valid cache hit (`Some` for resolved method, `None` for cached negative lookup).
    Hit(
        /// Cached resolution result.
        Option<(String, RVal, Vec<String>)>,
    ),
}

impl S3MethodCache {
    /// Probes cached `UseMethod(generic)` resolution without allocating `String` or `Vec<String>` keys.
    ///
    /// # Arguments
    /// * `epoch` - Active [`S3DispatchEpoch`].
    /// * `generic` - Generic function name.
    /// * `cls` - Implicit or single explicit class name.
    /// * `search_env` - Normalized search environment id.
    ///
    /// # Returns
    /// `Some((method_name, method_fn, remaining_classes))` on valid epoch hit, else `None`.
    #[must_use]
    pub(super) fn probe_use_method(
        &self,
        epoch: S3DispatchEpoch,
        generic: &str,
        cls: &str,
        search_env: u32,
    ) -> Option<(String, RVal, Vec<String>)> {
        self.use_method_slots
            .iter()
            .rev()
            .find(|s| {
                s.epoch == epoch
                    && s.search_env == search_env
                    && s.generic == generic
                    && s.class_name == cls
            })
            .map(|s| {
                (
                    s.method_name.clone(),
                    s.method_fn.clone(),
                    s.remaining_classes.clone(),
                )
            })
    }

    /// Inserts a resolved `UseMethod` cache slot with bounded FIFO ring eviction.
    ///
    /// # Arguments
    /// * `slot` - Newly resolved [`S3UseMethodSlot`].
    pub(super) fn insert_use_method(&mut self, slot: S3UseMethodSlot) {
        if self.use_method_slots.len() < MAX_S3_CACHE_SLOTS {
            self.use_method_slots.push(slot);
        } else {
            let idx = self.use_method_cursor;
            let _ = self.use_method_slots.get_mut(idx).map(|dst| *dst = slot);
            self.use_method_cursor = idx
                .saturating_add(1)
                .checked_rem(MAX_S3_CACHE_SLOTS)
                .unwrap_or(0);
        }
    }

    /// Probes cached operator / group-generic resolution without allocating lookup keys.
    ///
    /// # Arguments
    /// * `epoch` - Active [`S3DispatchEpoch`].
    /// * `op` - Primitive operator name.
    /// * `group` - Optional group generic name.
    /// * `cls` - Single explicit class name.
    /// * `search_env` - Normalized search environment id.
    ///
    /// # Returns
    /// [`S3OpCacheProbe::Hit`] on valid epoch hit, [`S3OpCacheProbe::Miss`] on cache miss.
    #[must_use]
    pub(super) fn probe_op(
        &self,
        epoch: S3DispatchEpoch,
        op: &str,
        group: Option<&'static str>,
        cls: &str,
        search_env: u32,
    ) -> S3OpCacheProbe {
        self.op_slots
            .iter()
            .rev()
            .find(|s| {
                s.epoch == epoch
                    && s.search_env == search_env
                    && s.group == group
                    && s.op == op
                    && s.class_name == cls
            })
            .map_or(S3OpCacheProbe::Miss, |s| {
                S3OpCacheProbe::Hit(s.resolved.clone())
            })
    }

    /// Inserts an operator / group-generic cache slot with bounded FIFO ring eviction.
    ///
    /// # Arguments
    /// * `slot` - Newly resolved [`S3OpCacheSlot`].
    pub(super) fn insert_op(&mut self, slot: S3OpCacheSlot) {
        if self.op_slots.len() < MAX_S3_CACHE_SLOTS {
            self.op_slots.push(slot);
        } else {
            let idx = self.op_cursor;
            let _ = self.op_slots.get_mut(idx).map(|dst| *dst = slot);
            self.op_cursor = idx
                .saturating_add(1)
                .checked_rem(MAX_S3_CACHE_SLOTS)
                .unwrap_or(0);
        }
    }
}
