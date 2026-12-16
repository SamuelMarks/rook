// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! S3 (`UseMethod`, `NextMethod`, Group & Internal Generics) and S4 (`setClass`, `setMethod`, `@`) OOP (`rook-eval::oop`).
//!
//! Implements single-evaluation `UseMethod`, `registerS3method`, `NextMethod` `.Class`/argument
//! forwarding, `Ops` double-dispatch conflict warnings, and S4 multiple-inheritance dispatch.

use crate::fast_plan::BaseGuardEpoch;
use crate::format::format_rval_for_print;
use crate::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, EvalOutput, FlowResult, ListBox, RAttrs, RVal,
    VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, VarSlot, Vm};
use rook_core::RInteger;
use std::cell::{Ref, RefCell, RefMut};
use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroU32;
use std::rc::Rc;

/// Monotonic epoch incremented whenever `setClass`, `setGeneric`, or `setMethod` mutates
/// the S4 class or generic dispatch tables.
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

    /// Computes a deterministic non-zero FNV-1a signature in `17..=u32::MAX` for an explicit
    /// single-class S3 or S4 receiver with zero string allocation.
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

    /// Classifies `val` into `(ClassSignatureId, Option<explicit_class_str>)` with **zero heap
    /// allocations**, returning `None` only for multi-class S3 hierarchies (`class = c("a", "b")`).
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
                rook_rt::VecElemKind::Logical => 2,
                rook_rt::VecElemKind::Int => 3,
                rook_rt::VecElemKind::Double => 4,
                rook_rt::VecElemKind::Complex => 5,
                rook_rt::VecElemKind::Character => 6,
                rook_rt::VecElemKind::Raw => 7,
                rook_rt::VecElemKind::List => 8,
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
/// target method [`crate::fast_plan::CompiledClosurePlan`]s with zero heap allocations.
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

    /// Updates (or reuses when `cl.id == self.cached_callee_id`) the cached [`PicGenericKind`]
    /// for `cl`, flushing cached lanes if the callee closure binding changed.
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

/// Interior-mutable per-plan table of [`S3CallSitePic`] slots preserving structural `PartialEq`
/// across `ROOKAOT\x02` bundle serialization round-trips.
#[derive(Debug, Default)]
pub struct PicTable(
    /// Underlying `RefCell`-wrapped PIC vector indexed by [`crate::fast_plan::PicSlotIdx`].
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

/// Monotonic epoch incremented whenever `registerS3method` is called or a dotted binding
/// (`<generic>.<class>`) is defined, mutated, or removed in `.GlobalEnv` or an active frame.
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
struct S3UseMethodSlot {
    /// `S3DispatchEpoch` when this entry was populated.
    epoch: S3DispatchEpoch,
    /// Normalized lexical search environment id.
    search_env: u32,
    /// Generic function name.
    generic: String,
    /// Receiver implicit or single explicit class name.
    class_name: String,
    /// Resolved `<generic>.<cls>` or `<generic>.default` method name.
    method_name: String,
    /// Resolved callable (`Closure` or `Builtin`).
    method_fn: RVal,
    /// `.Class` tail (`[class_name]` for direct class match, empty for `.default` fallback).
    remaining_classes: Vec<String>,
}

/// Cached S3 operator or group-generic (`Ops`, `Math`, `Summary`, `Complex`) resolution for a single-class object.
#[derive(Debug, Clone)]
struct S3OpCacheSlot {
    /// `S3DispatchEpoch` when this entry was populated.
    epoch: S3DispatchEpoch,
    /// Normalized lexical search environment id.
    search_env: u32,
    /// Primitive operator or generic name.
    op: String,
    /// Optional S3 group generic name (`"Ops"`, `"Math"`, `"Summary"`, `"Complex"`).
    group: Option<&'static str>,
    /// Single explicit S3 class name.
    class_name: String,
    /// Resolved `(method_name, method_fn, remaining_classes)` or `None` when unimplemented.
    resolved: Option<(String, RVal, Vec<String>)>,
}

/// Epoch-guarded inline S3 polymorphic dispatch cache stored on [`Vm`].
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
enum S3OpCacheProbe {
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
    fn probe_use_method(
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
    fn insert_use_method(&mut self, slot: S3UseMethodSlot) {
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
    fn probe_op(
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
    fn insert_op(&mut self, slot: S3OpCacheSlot) {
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

/// Returns `true` when `name` is a dotted identifier (`<generic>.<class>`) whose mutation can
/// alter S3 method resolution, excluding R's internal `.Generic`, `.Method`, `.Class`, and `...` slots.
///
/// # Arguments
/// * `name` - Binding symbol name.
///
/// # Returns
/// `true` when `name` may name an S3 method.
#[must_use]
pub fn is_s3_dotted_binding(name: &str) -> bool {
    name.contains('.')
        && !matches!(
            name,
            ".Generic" | ".Method" | ".Class" | ".Environment" | "..."
        )
}

/// Returns the static implicit S3 class name for an unclassed, non-`matrix`/`array`, non-`S4` [`RVal`]
/// with **zero heap allocations**.
///
/// # Arguments
/// * `val` - Candidate dispatch receiver [`RVal`].
///
/// # Returns
/// `Some(implicit_class)` when `val` has no explicit `class`, no `dim`, and is not [`RVal::S4`].
#[must_use]
pub fn implicit_unclassed_s3_class(val: &RVal) -> Option<&'static str> {
    if let Some(attrs) = val.attrs()
        && (attrs.class.as_ref().is_some_and(|c| !c.is_empty()) || attrs.dim.is_some())
    {
        return None;
    }
    match val {
        RVal::Null => Some("NULL"),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Double(_) => Some("numeric"),
            AtomicStorage::Raw(_)
            | AtomicStorage::Logical(_)
            | AtomicStorage::Integer(_)
            | AtomicStorage::Complex(_)
            | AtomicStorage::Character(_) => Some(vb.storage.typeof_str()),
        },
        RVal::CompactSeq(_, CompactSeqMode::Integer, _) => Some("integer"),
        RVal::CompactSeq(_, CompactSeqMode::Double, _) => Some("numeric"),
        RVal::AltRep(ab) => Some(match ab.vec.elem_kind() {
            rook_rt::VecElemKind::Double => "numeric",
            rook_rt::VecElemKind::Raw => "raw",
            rook_rt::VecElemKind::Logical => "logical",
            rook_rt::VecElemKind::Int => "integer",
            rook_rt::VecElemKind::Complex => "complex",
            rook_rt::VecElemKind::Character => "character",
            rook_rt::VecElemKind::List => "list",
        }),
        RVal::List(lb) => {
            if lb.is_expr_vec {
                Some("expression")
            } else if lb.is_pairlist {
                Some("pairlist")
            } else {
                Some("list")
            }
        }
        RVal::Call(_) => Some("call"),
        RVal::Symbol(_) | RVal::MissingArg => Some("name"),
        RVal::Closure(_) | RVal::Builtin(_) => Some("function"),
        RVal::Env(_) => Some("environment"),
        RVal::ExternalPtr(_) => Some("externalptr"),
        RVal::WeakRef(_) => Some("weakref"),
        RVal::S4(_) => None,
    }
}

/// Returns `&str` when `val` is a non-`S4` S3 object carrying **exactly one** explicit class (`class = "foo"`).
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `Some(class_name)` for single-class S3 objects, else `None`.
#[must_use]
pub fn single_explicit_s3_class(val: &RVal) -> Option<&str> {
    if matches!(val, RVal::S4(_)) {
        return None;
    }
    let [only] = val.attrs()?.class.as_deref()? else {
        return None;
    };
    Some(only.as_str())
}

/// Extracts the generic name when `cl` is a 1-parameter S3 generic `function(x) UseMethod("<generic>")`
/// in any lexical scope.
///
/// # Arguments
/// * `cl` - Candidate [`ClosureVal`].
///
/// # Returns
/// `Some(generic_name)` when `cl` is a 1-parameter `UseMethod` generic, else `None`.
#[must_use]
pub fn extract_any_s3_generic_name(cl: &ClosureVal) -> Option<&str> {
    let [p0] = cl.params.as_slice() else {
        return None;
    };
    if p0.is_dots || p0.default_expr.is_some() {
        return None;
    }
    let body = if let RVal::Call(outer) = &cl.body
        && matches!(&outer.head, RVal::Symbol(s) if s == "{")
    {
        let [(_, only)] = outer.args.as_slice() else {
            return None;
        };
        only
    } else {
        &cl.body
    };
    let RVal::Call(lc) = body else {
        return None;
    };
    if !matches!(&lc.head, RVal::Symbol(s) if s == "UseMethod") {
        return None;
    }
    let [(None, RVal::Atomic(vb))] = lc.args.as_slice() else {
        return None;
    };
    let AtomicStorage::Character(chrs) = &vb.storage else {
        return None;
    };
    let [Some(gen_name)] = chrs.as_slice() else {
        return None;
    };
    Some(gen_name.as_str())
}

/// Extracts the generic name when `cl` is a 1-parameter `.GlobalEnv` S3 generic `function(x) UseMethod("<generic>")`.
///
/// # Arguments
/// * `cl` - Candidate [`ClosureVal`].
///
/// # Returns
/// `Some(generic_name)` when `cl` is a standard `.GlobalEnv` 1-parameter `UseMethod` generic, else `None`.
#[must_use]
pub fn extract_simple_s3_generic_name(cl: &ClosureVal) -> Option<&str> {
    if cl.env_id != Vm::GLOBAL_ENV {
        return None;
    }
    extract_any_s3_generic_name(cl)
}

/// Extracts the generic name when `cl` is a 1-parameter S4 generic `function(x) standardGeneric("<generic>")`.
///
/// # Arguments
/// * `cl` - Candidate [`ClosureVal`].
///
/// # Returns
/// `Some(generic_name)` when `cl` is a 1-parameter `standardGeneric` dispatcher, else `None`.
#[must_use]
pub fn extract_s4_generic_name(cl: &ClosureVal) -> Option<&str> {
    let [p0] = cl.params.as_slice() else {
        return None;
    };
    if p0.is_dots || p0.default_expr.is_some() {
        return None;
    }
    let body = if let RVal::Call(outer) = &cl.body
        && matches!(&outer.head, RVal::Symbol(s) if s == "{")
    {
        let [(_, only)] = outer.args.as_slice() else {
            return None;
        };
        only
    } else {
        &cl.body
    };
    let RVal::Call(lc) = body else {
        return None;
    };
    if !matches!(&lc.head, RVal::Symbol(s) if s == "standardGeneric") {
        return None;
    }
    let [(None, RVal::Atomic(vb))] = lc.args.as_slice() else {
        return None;
    };
    let AtomicStorage::Character(chrs) = &vb.storage else {
        return None;
    };
    let [Some(gen_name)] = chrs.as_slice() else {
        return None;
    };
    Some(gen_name.as_str())
}

/// Registered S4 formal class schema (`setClass`, `setClassUnion`, `setOldClass`).
#[derive(Debug, Clone)]
pub struct S4ClassDef {
    /// Class name.
    pub name: String,
    /// Declared direct slot `(slot_name, expected_class)` map.
    pub slots: BTreeMap<String, String>,
    /// Ordered direct superclasses (`contains`, excluding `"VIRTUAL"`).
    pub contains: Vec<String>,
    /// Whether this class is virtual (`contains = "VIRTUAL"`, `setClassUnion`, or empty abstract `setClass`).
    pub is_virtual: bool,
    /// Explicit class-union member class names (`setClassUnion(name, members)`).
    pub union_members: Vec<String>,
    /// Direct prototype `(slot_name -> default_rval)` map (`prototype(...)`).
    pub prototype: BTreeMap<String, RVal>,
    /// Optional validity checker closure (`setValidity(Class, method)`).
    pub validity: Option<RVal>,
    /// Whether redefinition via `setClass` is forbidden (`sealed = TRUE`).
    pub sealed: bool,
    /// Whether registered via `setOldClass` bridging an S3 class hierarchy into S4.
    pub is_old_class: bool,
}

/// Registered S4 method entry (`setMethod`).
#[derive(Debug, Clone)]
pub struct S4MethodDef {
    /// Parameter class constraints in generic formal order.
    pub signature: Vec<String>,
    /// Method closure [`RVal`].
    pub method_fn: RVal,
}

/// Registered S4 generic metadata (`setGeneric`).
#[derive(Debug, Clone)]
pub struct S4GenericDef {
    /// Ordered formal parameter names used for multiple dispatch.
    pub param_names: Vec<String>,
    /// Registered methods for this generic.
    pub methods: Vec<S4MethodDef>,
    /// Optional fallback default callable when promoting an existing closure or builtin to an S4 generic.
    pub default_fn: Option<RVal>,
}

impl Vm {
    /// Computes R's `class(val)` vector (`oldClass` when set, otherwise implicit matrix/array/type class).
    ///
    /// # Arguments
    /// * `val` - Inspected [`RVal`].
    ///
    /// # Returns
    /// Non-empty class hierarchy vector.
    #[must_use]
    pub fn class_of(&self, val: &RVal) -> Vec<String> {
        if let Some(cls) = self.val_attrs(val).and_then(|a| a.class.as_ref())
            && !cls.is_empty()
        {
            return cls.clone();
        }
        if let Some(dims) = self.val_attrs(val).and_then(|a| a.dim.as_ref()) {
            if dims.len() == 2 {
                return vec!["matrix".to_owned(), "array".to_owned()];
            }
            return vec!["array".to_owned()];
        }
        match val {
            RVal::Null => vec!["NULL".to_owned()],
            RVal::Atomic(vb) => match &vb.storage {
                AtomicStorage::Double(_) => vec!["numeric".to_owned()],
                AtomicStorage::Raw(_)
                | AtomicStorage::Logical(_)
                | AtomicStorage::Integer(_)
                | AtomicStorage::Complex(_)
                | AtomicStorage::Character(_) => vec![vb.storage.typeof_str().to_owned()],
            },
            RVal::CompactSeq(_, CompactSeqMode::Integer, _) => vec!["integer".to_owned()],
            RVal::CompactSeq(_, CompactSeqMode::Double, _) => vec!["numeric".to_owned()],
            RVal::AltRep(ab) => vec![match ab.vec.elem_kind() {
                rook_rt::VecElemKind::Double => "numeric".to_owned(),
                rook_rt::VecElemKind::Raw
                | rook_rt::VecElemKind::Logical
                | rook_rt::VecElemKind::Int
                | rook_rt::VecElemKind::Complex
                | rook_rt::VecElemKind::Character
                | rook_rt::VecElemKind::List => ab.vec.typeof_str().to_owned(),
            }],
            RVal::List(lb) => {
                if lb.is_expr_vec {
                    vec!["expression".to_owned()]
                } else if lb.is_pairlist {
                    vec!["pairlist".to_owned()]
                } else {
                    vec!["list".to_owned()]
                }
            }
            RVal::Call(_) => vec!["call".to_owned()],
            RVal::Symbol(_) | RVal::MissingArg => vec!["name".to_owned()],
            RVal::Closure(_) | RVal::Builtin(_) => vec!["function".to_owned()],
            RVal::Env(_) => vec!["environment".to_owned()],
            RVal::ExternalPtr(_) => vec!["externalptr".to_owned()],
            RVal::WeakRef(_) => vec!["weakref".to_owned()],
            RVal::S4(s4) => vec![s4.class_name.clone()],
        }
    }

    /// Evaluates `inherits(x, what, which = FALSE)` across S3 class vectors and S4 `contains` hierarchies.
    ///
    /// # Arguments
    /// * `val` - Object [`RVal`].
    /// * `what` - Target class names.
    /// * `which` - When `true`, returns 1-based match positions (`0L` for unmatched).
    ///
    /// # Returns
    /// Scalar `logical` (`which == false`) or `integer` vector (`which == true`).
    #[must_use]
    pub fn eval_inherits(&self, val: &RVal, what: &[Option<String>], which: bool) -> RVal {
        let classes = self.class_of(val);
        if which {
            let positions: Vec<RInteger> = what
                .iter()
                .map(|w_opt| {
                    let pos = w_opt.as_deref().and_then(|w| {
                        classes
                            .iter()
                            .position(|c| c == w)
                            .map(|p| p.saturating_add(1))
                            .or_else(|| {
                                if let RVal::S4(s4) = val {
                                    self.s4_inheritance_distance(&s4.class_name, w)
                                        .map(|d| d.saturating_add(1))
                                } else {
                                    None
                                }
                            })
                    });
                    RInteger::from_finite_i32(i32::try_from(pos.unwrap_or(0)).unwrap_or(0))
                        .unwrap_or(RInteger::ZERO)
                })
                .collect();
            return RVal::int_vec(positions);
        }
        let matched = what.iter().flatten().any(|w| {
            classes.iter().any(|c| c == w)
                || matches!(val, RVal::S4(s4) if self.s4_inheritance_distance(&s4.class_name, w).is_some())
        });
        RVal::scalar_bool(matched)
    }

    /// Computes S4 inheritance distance (`0` for exact class, `S4_ANY_DISTANCE` for `"ANY"`,
    /// `1+` along `contains` / class-union / built-in `vector` / `oldClass` breadth-first search).
    ///
    /// # Arguments
    /// * `actual_cls` - Concrete or implicit class name of argument.
    /// * `formal_cls` - Required formal parameter class name.
    ///
    /// # Returns
    /// `Some(distance)` when `actual_cls` is-a `formal_cls`, otherwise `None`.
    #[must_use]
    pub fn s4_inheritance_distance(&self, actual_cls: &str, formal_cls: &str) -> Option<usize> {
        if actual_cls == formal_cls {
            return Some(0);
        }
        if formal_cls == "ANY" {
            return Some(crate::s4_mop::S4_ANY_DISTANCE);
        }
        let mut visited = std::collections::BTreeSet::new();
        let mut queue = VecDeque::new();
        queue.push_back((actual_cls.to_owned(), 0_usize));
        while let Some((cur, dist)) = queue.pop_front() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            let next_d = dist.saturating_add(1);
            if cur == "integer" {
                if formal_cls == "numeric" || formal_cls == "vector" {
                    return Some(next_d);
                }
                queue.push_back(("numeric".to_owned(), next_d));
                queue.push_back(("vector".to_owned(), next_d));
            } else if crate::s4_mop::is_base_data_slot_class(&cur) {
                if formal_cls == "vector" {
                    return Some(next_d);
                }
                queue.push_back(("vector".to_owned(), next_d));
            }
            if let Some(def) = self.s4_classes.get(&cur) {
                for sup in &def.contains {
                    if sup == formal_cls {
                        return Some(next_d);
                    }
                    queue.push_back((sup.clone(), next_d));
                }
            }
            for (uname, udef) in &self.s4_classes {
                if !udef.union_members.is_empty() && udef.union_members.iter().any(|m| m == &cur) {
                    if uname == formal_cls {
                        return Some(next_d);
                    }
                    queue.push_back((uname.clone(), next_d));
                }
            }
        }
        None
    }

    /// Collects all inherited S4 slot declarations `(slot_name -> expected_class)` for `class_name`.
    ///
    /// # Arguments
    /// * `class_name` - Registered S4 class name.
    ///
    /// # Returns
    /// Combined slot map (`None` if `class_name` is unregistered).
    #[must_use]
    pub fn s4_all_slots(&self, class_name: &str) -> Option<BTreeMap<String, String>> {
        let def = self.s4_classes.get(class_name)?;
        let mut combined = BTreeMap::new();
        for sup in &def.contains {
            if crate::s4_mop::is_base_data_slot_class(sup) {
                combined.insert(".Data".to_owned(), sup.clone());
            } else if let Some(parent_slots) = self.s4_all_slots(sup) {
                combined.extend(parent_slots);
            }
        }
        for (k, v) in &def.slots {
            combined.insert(k.clone(), v.clone());
        }
        Some(combined)
    }

    /// Validates that `val` conforms to expected S4 slot class `expected_cls`.
    ///
    /// # Arguments
    /// * `val` - Candidate slot value.
    /// * `expected_cls` - Declared slot class name.
    ///
    /// # Returns
    /// `true` iff `val` satisfies `is(val, expected_cls)`.
    #[must_use]
    pub fn s4_value_matches_class(&self, val: &RVal, expected_cls: &str) -> bool {
        let classes = self.class_of(val);
        classes
            .iter()
            .any(|c| self.s4_inheritance_distance(c, expected_cls).is_some())
    }

    /// Resolves the best-matching S4 method callable for a 1-parameter `standardGeneric` without
    /// allocating a transient generic call frame.
    ///
    /// # Arguments
    /// * `generic_name` - Registered S4 generic name.
    /// * `recv` - Evaluated single argument [`RVal`].
    ///
    /// # Returns
    /// `Some(method_fn)` when `generic_name` is a 1-parameter S4 generic with a matching method.
    #[must_use]
    pub fn resolve_single_arg_s4_method(&self, generic_name: &str, recv: &RVal) -> Option<RVal> {
        let gen_def = self.s4_generics.get(generic_name)?;
        if gen_def.param_names.len() != 1 {
            return None;
        }
        let actual_classes = self.class_of(recv);
        let mut best_score: Option<usize> = None;
        let mut best_fn: Option<RVal> = None;
        for m in &gen_def.methods {
            let [req_cls] = m.signature.as_slice() else {
                continue;
            };
            if let Some(d) = actual_classes
                .iter()
                .filter_map(|ac| self.s4_inheritance_distance(ac, req_cls))
                .min()
                && best_score.is_none_or(|cur| d < cur)
            {
                best_score = Some(d);
                best_fn = Some(m.method_fn.clone());
            }
        }
        best_fn
    }

    /// Normalizes `start_env` along its lexical parent chain by skipping transient activation frames
    /// that contain zero dotted S3 method bindings (`<generic>.<class>`).
    ///
    /// Ensures calls through `norm_l2 <- function(x) UseMethod("norm_l2")` hit `.GlobalEnv` cache
    /// entries while preserving lexical method shadowing when an enclosing frame defines a local S3 method.
    ///
    /// # Arguments
    /// * `start_env` - Originating search environment id.
    ///
    /// # Returns
    /// Normalized lexical search environment id.
    #[must_use]
    pub fn effective_s3_search_env(&self, start_env: u32) -> u32 {
        let mut cur = start_env;
        while cur > Self::GLOBAL_ENV {
            if Some(cur) == self.namespaces.base_ns_env_id
                || self.namespaces.is_attached_search_env(cur)
            {
                break;
            }
            let Some(env) = usize::try_from(cur).ok().and_then(|i| self.envs.get(i)) else {
                break;
            };
            let has_local_dotted_callable = env.bindings.iter().any(|(k, vs)| {
                is_s3_dotted_binding(k)
                    && matches!(
                        vs,
                        VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_))
                            | VarSlot::Promise { .. }
                    )
            });
            if has_local_dotted_callable {
                return cur;
            }
            let Some(parent_id) = env.parent else {
                break;
            };
            cur = parent_id;
        }
        cur
    }

    /// Resolves and caches `<generic>.<cls>` (or `<generic>.default`) for an unclassed or single-class receiver.
    ///
    /// # Arguments
    /// * `generic` - Generic function name.
    /// * `cls` - Receiver implicit or single explicit class name.
    /// * `search_env` - Caller/generic search environment id.
    ///
    /// # Returns
    /// `Some((method_name, method_fn, remaining_classes))` when resolved, `None` when neither exists.
    #[must_use]
    pub fn resolve_single_class_use_method(
        &mut self,
        generic: &str,
        cls: &str,
        search_env: u32,
    ) -> Option<(String, RVal, Vec<String>)> {
        let eff_env = self.effective_s3_search_env(search_env);
        let cur_epoch = self.s3_dispatch_epoch;
        if let Some(hit) = self
            .s3_cache
            .probe_use_method(cur_epoch, generic, cls, eff_env)
        {
            return Some(hit);
        }
        let resolved = if let Some((mname, mfn)) = self.find_s3_method(generic, cls, eff_env) {
            Some((mname, mfn, vec![cls.to_owned()]))
        } else {
            self.find_s3_method(generic, "default", eff_env)
                .map(|(mname, dfn)| (mname, dfn, Vec::new()))
        };
        if let Some((ref mname, ref mfn, ref rem)) = resolved {
            self.s3_cache.insert_use_method(S3UseMethodSlot {
                epoch: cur_epoch,
                search_env: eff_env,
                generic: generic.to_owned(),
                class_name: cls.to_owned(),
                method_name: mname.clone(),
                method_fn: mfn.clone(),
                remaining_classes: rem.clone(),
            });
        }
        resolved
    }

    /// Fast-dispatches a 1-argument standard S3 generic (`function(x) UseMethod("<generic>")`) directly
    /// into the resolved method's [`crate::fast_plan::CompiledClosurePlan`] when eligible, avoiding
    /// transient `generic_env` `BTreeMap` and `CallFrame` allocations.
    ///
    /// # Arguments
    /// * `cl` - Candidate generic [`ClosureVal`].
    /// * `recv` - Already-evaluated receiver [`RVal`].
    /// * `caller_env` - Dynamic caller environment id.
    ///
    /// # Returns
    /// `Some(FlowResult)` if dispatched via fast plan, `None` when full `UseMethod` frame setup is required.
    pub fn try_fast_s3_generic_call(
        &mut self,
        cl: &Rc<ClosureVal>,
        recv: &RVal,
        caller_env: u32,
    ) -> Option<FlowResult> {
        if self.base_guard_epoch != BaseGuardEpoch::INITIAL {
            return None;
        }
        let generic = extract_simple_s3_generic_name(cl)?;
        let cls = implicit_unclassed_s3_class(recv).or_else(|| single_explicit_s3_class(recv))?;
        let (_, method_fn, _) =
            self.resolve_single_class_use_method(generic, cls, Self::GLOBAL_ENV)?;
        let RVal::Closure(mcl) = method_fn else {
            return None;
        };
        let mplan = mcl.fast_plan.as_ref()?;
        if !self.can_enter_fast_plan(mplan, mcl.env_id) || mcl.params.len() != 1 {
            return None;
        }
        Some(self.exec_fast_plan(&mcl, mplan, vec![recv.clone()], caller_env, None))
    }

    /// Searches S3 `registerS3method` table and lexical scopes for `<generic>.<cls>`.
    ///
    /// # Arguments
    /// * `generic` - Generic name (e.g. `"greet"`, `"+"`, `"Math"`).
    /// * `cls` - Candidate class name (e.g. `"alpha"`, `"default"`).
    /// * `search_env` - Caller environment id.
    ///
    /// # Returns
    /// `Some((method_name, method_fn))` when found.
    #[must_use]
    pub fn find_s3_method(
        &self,
        generic: &str,
        cls: &str,
        search_env: u32,
    ) -> Option<(String, RVal)> {
        let full_name = format!("{generic}.{cls}");
        if let Some(reg_fn) = self.s3_registry.get(&(generic.to_owned(), cls.to_owned())) {
            return Some((full_name, reg_fn.clone()));
        }
        if let Some(found) = self.lookup_callable_opt(search_env, &full_name) {
            return Some((full_name, found));
        }
        if let Some(found) = self.lookup_callable_opt(Self::GLOBAL_ENV, &full_name) {
            return Some((full_name, found));
        }
        None
    }

    /// Executes S3 `UseMethod(generic, object)` evaluating receiver **at most once**!
    ///
    /// # Arguments
    /// * `generic` - Generic function name.
    /// * `explicit_obj` - Optional explicit second argument passed to `UseMethod`.
    /// * `generic_env` - Active generic activation frame id.
    ///
    /// # Returns
    /// Dispatched S3 method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] when neither a class method nor `<generic>.default` exists.
    pub fn dispatch_use_method(
        &mut self,
        generic: &str,
        explicit_obj: Option<&RVal>,
        generic_env: u32,
    ) -> FlowResult {
        let Some(top_frame) = self.call_stack.last().cloned() else {
            return Err(rt_err("'UseMethod' used outside a function").into());
        };
        let receiver = if let Some(obj) = explicit_obj {
            obj.clone()
        } else if let RVal::Closure(cl) = &top_frame.func
            && let Some(first_p) = cl.params.first()
            && !first_p.is_dots
        {
            self.lookup_var(generic_env, &first_p.name, false)?
        } else {
            RVal::Null
        };

        // Collect evaluated/forwarded call arguments from the generic frame ONCE
        let mut forwarded_args: Vec<(Option<String>, RVal)> = Vec::new();
        if let RVal::Closure(cl) = &top_frame.func {
            for (idx, p) in cl.params.iter().enumerate() {
                if p.is_dots {
                    let dots = self.expand_dots_values(generic_env)?;
                    forwarded_args.extend(dots);
                } else if idx == 0 && explicit_obj.is_none() {
                    forwarded_args.push((Some(p.name.clone()), receiver.clone()));
                } else if !self.is_var_missing(generic_env, &p.name) {
                    let v = self.lookup_var(generic_env, &p.name, false)?;
                    forwarded_args.push((Some(p.name.clone()), v));
                }
            }
        }

        // Fast path 1: Unclassed non-matrix/array/S4 receiver — zero `Vec<String>` allocation!
        if let Some(imp_cls) = implicit_unclassed_s3_class(&receiver) {
            if let Some((method_name, method_fn, remaining_classes)) =
                self.resolve_single_class_use_method(generic, imp_cls, generic_env)
            {
                let ctx = S3ActiveContext {
                    generic: generic.to_owned(),
                    method_name,
                    remaining_classes,
                    forwarded_args,
                    search_env: generic_env,
                };
                return self.invoke_s3_method_with_ctx(method_fn, ctx);
            }
            return Err(rt_err(format!(
                "no applicable method for '{generic}' applied to an object of class \"{imp_cls}\""
            ))
            .into());
        }

        // Fast path 2: Single-class S3 receiver (`class = "scaled_vec"`) — cached lookup!
        if let Some(single_cls) = single_explicit_s3_class(&receiver) {
            if let Some((method_name, method_fn, remaining_classes)) =
                self.resolve_single_class_use_method(generic, single_cls, generic_env)
            {
                let ctx = S3ActiveContext {
                    generic: generic.to_owned(),
                    method_name,
                    remaining_classes,
                    forwarded_args,
                    search_env: generic_env,
                };
                return self.invoke_s3_method_with_ctx(method_fn, ctx);
            }
            return Err(rt_err(format!(
                "no applicable method for '{generic}' applied to an object of class \"{single_cls}\""
            ))
            .into());
        }

        // General multi-class / matrix / array / S4 hierarchy traversal
        let classes = self.class_of(&receiver);
        for (i, cls) in classes.iter().enumerate() {
            if let Some((method_name, method_fn)) = self.find_s3_method(generic, cls, generic_env) {
                let rem_classes = classes.get(i..).unwrap_or_default().to_vec();
                let ctx = S3ActiveContext {
                    generic: generic.to_owned(),
                    method_name,
                    remaining_classes: rem_classes,
                    forwarded_args,
                    search_env: generic_env,
                };
                return self.invoke_s3_method_with_ctx(method_fn, ctx);
            }
        }
        if let Some((method_name, default_fn)) =
            self.find_s3_method(generic, "default", generic_env)
        {
            let ctx = S3ActiveContext {
                generic: generic.to_owned(),
                method_name,
                remaining_classes: Vec::new(),
                forwarded_args,
                search_env: generic_env,
            };
            return self.invoke_s3_method_with_ctx(default_fn, ctx);
        }
        Err(rt_err(format!(
            "no applicable method for '{generic}' applied to an object of class \"{}\"",
            classes.join("\", \"")
        ))
        .into())
    }

    /// Executes S3 `NextMethod(generic = NULL, ...)` advancing `.Class` and propagating overrides!
    ///
    /// # Arguments
    /// * `generic_opt` - Optional explicit generic name.
    /// * `overrides` - Extra/overridden `(tag, value)` arguments passed to `NextMethod`.
    /// * `method_env` - Current S3 method frame id.
    ///
    /// # Returns
    /// Next method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] when no active S3 context or next method exists.
    pub fn dispatch_next_method(
        &mut self,
        generic_opt: Option<String>,
        overrides: Vec<(Option<String>, RVal)>,
        method_env: u32,
    ) -> FlowResult {
        let Some(cur_ctx) = self.call_stack.iter().rev().find_map(|f| f.s3_ctx.clone()) else {
            return Err(rt_err("'NextMethod' called from outside an S3 method").into());
        };
        let generic = generic_opt.unwrap_or_else(|| cur_ctx.generic.clone());
        let mut merged_args = cur_ctx.forwarded_args;
        for (otag, oval) in overrides {
            if let Some(ref t) = otag
                && let Some(slot) = merged_args
                    .iter_mut()
                    .find(|(et, _)| et.as_deref() == Some(t.as_str()))
            {
                slot.1 = oval;
            } else {
                merged_args.push((otag, oval));
            }
        }

        let tail = cur_ctx.remaining_classes.get(1..).unwrap_or_default();
        for (i, cls) in tail.iter().enumerate() {
            if let Some((method_name, method_fn)) =
                self.find_s3_method(&generic, cls, cur_ctx.search_env)
            {
                let next_ctx = S3ActiveContext {
                    generic,
                    method_name,
                    remaining_classes: tail.get(i..).unwrap_or_default().to_vec(),
                    forwarded_args: merged_args,
                    search_env: cur_ctx.search_env,
                };
                return self.invoke_s3_method_with_ctx(method_fn, next_ctx);
            }
        }
        if cur_ctx.method_name != format!("{generic}.default")
            && let Some((method_name, default_fn)) =
                self.find_s3_method(&generic, "default", cur_ctx.search_env)
        {
            let next_ctx = S3ActiveContext {
                generic,
                method_name,
                remaining_classes: Vec::new(),
                forwarded_args: merged_args,
                search_env: cur_ctx.search_env,
            };
            return self.invoke_s3_method_with_ctx(default_fn, next_ctx);
        }
        let _ = method_env;
        Err(rt_err("no 'NextMethod' found").into())
    }

    /// Invokes a resolved S3 `method_fn`, injecting `.Generic`, `.Method`, and `.Class` into its frame.
    ///
    /// # Arguments
    /// * `method_fn` - Resolved S3 method callable.
    /// * `ctx` - [`S3ActiveContext`] metadata and forwarded arguments.
    ///
    /// # Returns
    /// Method [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation flows from `method_fn`.
    pub fn invoke_s3_method_with_ctx(
        &mut self,
        method_fn: RVal,
        ctx: S3ActiveContext,
    ) -> FlowResult {
        if let RVal::Builtin(bname) = method_fn {
            self.builtin_s3_generic_stack.push(ctx.generic);
            let res = self.call_builtin(&bname, ctx.forwarded_args, ctx.search_env);
            let _ = self.builtin_s3_generic_stack.pop();
            return res;
        }
        let args = ctx.forwarded_args.clone();
        let caller_env = ctx.search_env;
        self.invoke_callable_with_s3(method_fn, args, caller_env, Some(ctx))
    }

    /// Resolves a specific `<op>.<cls>` or group `<group>.<cls>` S3 method for `obj`,
    /// probing the epoch-guarded inline [`S3MethodCache`] for single-class S3 objects.
    ///
    /// # Arguments
    /// * `op` - Specific primitive name (e.g. `"sqrt"`, `"+"`, `"sum"`, `"Re"`).
    /// * `group` - Optional static S3 group name (`"Math"`, `"Ops"`, `"Summary"`, `"Complex"`).
    /// * `obj` - Candidate S3 object (`obj.is_object() == true`).
    /// * `env` - Caller environment id.
    ///
    /// # Returns
    /// `Some((method_name, method_fn, remaining_classes))` when found.
    #[must_use]
    pub fn find_s3_op_or_group(
        &mut self,
        op: &str,
        group: Option<&'static str>,
        obj: &RVal,
        env: u32,
    ) -> Option<(String, RVal, Vec<String>)> {
        if !self.val_is_object(obj) || matches!(obj, RVal::S4(_)) {
            return None;
        }
        let single_cls_opt = self
            .val_attrs(obj)
            .and_then(|a| a.class.as_deref())
            .and_then(|s| {
                if let [one] = s {
                    Some(one.clone())
                } else {
                    None
                }
            });
        if let Some(ref single_cls) = single_cls_opt {
            let eff_env = self.effective_s3_search_env(env);
            let cur_epoch = self.s3_dispatch_epoch;
            if let S3OpCacheProbe::Hit(cached) = self
                .s3_cache
                .probe_op(cur_epoch, op, group, single_cls, eff_env)
            {
                return cached;
            }
            let resolved = if let Some((mname, mfn)) = self.find_s3_method(op, single_cls, eff_env)
            {
                Some((mname, mfn, vec![single_cls.clone()]))
            } else if let Some(grp) = group
                && let Some((mname, mfn)) = self.find_s3_method(grp, single_cls, eff_env)
            {
                Some((mname, mfn, vec![single_cls.clone()]))
            } else {
                None
            };
            self.s3_cache.insert_op(S3OpCacheSlot {
                epoch: cur_epoch,
                search_env: eff_env,
                op: op.to_owned(),
                group,
                class_name: single_cls.clone(),
                resolved: resolved.clone(),
            });
            return resolved;
        }

        let classes = self
            .val_attrs(obj)
            .and_then(|a| a.class.clone())
            .unwrap_or_default();
        for (i, cls) in classes.iter().enumerate() {
            if let Some((mname, mfn)) = self.find_s3_method(op, cls, env) {
                return Some((mname, mfn, classes.get(i..).unwrap_or_default().to_vec()));
            }
            if let Some(grp) = group
                && let Some((mname, mfn)) = self.find_s3_method(grp, cls, env)
            {
                return Some((mname, mfn, classes.get(i..).unwrap_or_default().to_vec()));
            }
        }
        None
    }

    /// Attempts S3 `Ops` double-dispatch on `(lhs, rhs)`, emitting an `"Incompatible methods"`
    /// warning and returning `Ok(None)` when `lhs` and `rhs` resolve to distinct methods!
    ///
    /// # Arguments
    /// * `op` - Binary operator (`"+"`, `"-"`, `"=="`, etc.).
    /// * `lhs` - Left operand.
    /// * `rhs` - Right operand.
    /// * `env` - Caller environment id.
    ///
    /// # Returns
    /// `Ok(Some(EvalOutput))` if dispatched, `Ok(None)` if unclassed or incompatible fallback.
    ///
    /// # Errors
    /// Propagates evaluation flows from method execution or warning handlers.
    pub fn try_s3_binary_ops(
        &mut self,
        op: &str,
        lhs: &RVal,
        rhs: &RVal,
        env: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        if (matches!(lhs, RVal::S4(_)) || matches!(rhs, RVal::S4(_)))
            && let Some(out) = self.try_dispatch_s4_direct(
                op,
                &[lhs.clone(), rhs.clone()],
                vec![(None, lhs.clone()), (None, rhs.clone())],
                Some(RVal::Builtin(op.to_owned())),
                env,
            )?
        {
            return Ok(Some(out));
        }
        let l_hit = self.find_s3_op_or_group(op, Some("Ops"), lhs, env);
        let r_hit = self.find_s3_op_or_group(op, Some("Ops"), rhs, env);
        let chosen = match (l_hit, r_hit) {
            (None, None) => {
                if !matches!(lhs, RVal::S4(_))
                    && !matches!(rhs, RVal::S4(_))
                    && let Some(out) = self.try_dispatch_s4_direct(
                        op,
                        &[lhs.clone(), rhs.clone()],
                        vec![(None, lhs.clone()), (None, rhs.clone())],
                        Some(RVal::Builtin(op.to_owned())),
                        env,
                    )?
                {
                    return Ok(Some(out));
                }
                return Ok(None);
            }
            (Some(l), None) => l,
            (None, Some(r)) => r,
            (Some(l), Some(r)) => {
                if l.0 == r.0
                    || (matches!(op, "+" | "-")
                        && matches!(l.0.as_str(), "Ops.Date" | "Ops.POSIXt")
                        && r.0 == "Ops.difftime")
                {
                    l
                } else if matches!(op, "+" | "-")
                    && l.0 == "Ops.difftime"
                    && matches!(r.0.as_str(), "Ops.Date" | "Ops.POSIXt")
                {
                    r
                } else {
                    self.signal_warning(
                        &format!(
                            "Incompatible methods (\"{}\", \"{}\") for \"{op}\"",
                            l.0, r.0
                        ),
                        env,
                    )?;
                    return Ok(None);
                }
            }
        };
        let args = vec![(None, lhs.clone()), (None, rhs.clone())];
        let ctx = S3ActiveContext {
            generic: op.to_owned(),
            method_name: chosen.0,
            remaining_classes: chosen.2,
            forwarded_args: args,
            search_env: env,
        };
        Ok(Some(self.invoke_s3_method_with_ctx(chosen.1, ctx)?))
    }

    /// Renders `print(val)` (dispatching `print.<cls>` for S3 objects when defined) to `self.stdout`.
    ///
    /// # Arguments
    /// * `val` - Value to print.
    /// * `env` - Active environment id.
    ///
    /// # Returns
    /// Invisible `val` (`EvalOutput::invis(val)`).
    ///
    /// # Errors
    /// Propagates errors from custom S3 `print.<cls>` methods.
    pub fn eval_print(&mut self, val: RVal, env: u32) -> FlowResult {
        let single_arg = vec![(None, val.clone())];
        self.eval_print_with_args(val, single_arg, env)
    }

    /// Renders `print(val, ...)` forwarding additional evaluated arguments (such as `row.names = FALSE`)
    /// to S3 `print.<cls>` methods.
    ///
    /// # Arguments
    /// * `val` - Primary value to print.
    /// * `forwarded_args` - Evaluated `(optional_tag, RVal)` call arguments.
    /// * `env` - Active environment id.
    ///
    /// # Returns
    /// Invisible `val` (`EvalOutput::invis(val)`).
    ///
    /// # Errors
    /// Propagates errors from custom S3 `print.<cls>` methods.
    pub fn eval_print_with_args(
        &mut self,
        val: RVal,
        forwarded_args: Vec<(Option<String>, RVal)>,
        env: u32,
    ) -> FlowResult {
        if let RVal::S4(ref s4) = val {
            if let Some(out) = self.try_dispatch_s4_direct(
                "show",
                core::slice::from_ref(&val),
                vec![(Some("object".to_owned()), val.clone())],
                Some(RVal::Builtin("show".to_owned())),
                env,
            )? {
                let _ = out;
                return Ok(EvalOutput::invis(val));
            }
            if self.ref_classes.contains_key(&s4.class_name) {
                return self
                    .eval_ref_class_dollar(&val, "show")
                    .and_then(|o| self.invoke_evaluated_callable(o.value, Vec::new(), env))
                    .map(|_| EvalOutput::invis(val));
            }
        }
        if self.val_is_object(&val)
            && !matches!(val, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("print", None, &val, env)
        {
            let ctx = S3ActiveContext {
                generic: "print".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args,
                search_env: env,
            };
            let _ = self.invoke_s3_method_with_ctx(mfn, ctx)?;
            return Ok(EvalOutput::invis(val));
        }
        let text = format_rval_for_print(&val);
        self.emit_stdout_str(&format!("{text}\n"));
        Ok(EvalOutput::invis(val))
    }

    /// Formats `format(val)` into a `character` vector (splitting lines for closures).
    ///
    /// # Arguments
    /// * `val` - Input [`RVal`].
    ///
    /// # Returns
    /// Character [`RVal`].
    #[must_use]
    pub fn eval_format_builtin(&self, val: &RVal) -> RVal {
        match val {
            RVal::Closure(_) | RVal::Builtin(_) => {
                let s = format_rval_for_print(val);
                RVal::chr_vec(s.lines().map(|l| Some(l.to_owned())).collect())
            }
            RVal::List(lb) => RVal::chr_vec(
                lb.elems
                    .iter()
                    .map(|e| Some(format_rval_for_print(e)))
                    .collect(),
            ),
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::Call(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => {
                let s = format_rval_for_print(val);
                RVal::scalar_str(s)
            }
        }
    }

    /// Builds a structured S3 condition object (`list(message = msg, call = NULL)` with `class`).
    ///
    /// # Arguments
    /// * `msg` - Condition message.
    /// * `classes` - S3 class hierarchy (e.g. `["simpleError", "error", "condition"]`).
    ///
    /// # Returns
    /// Condition [`RVal::List`].
    #[must_use]
    pub fn make_condition_obj(msg: impl Into<String>, classes: Vec<String>) -> RVal {
        RVal::List(Rc::new(ListBox {
            elems: vec![RVal::scalar_str(msg), RVal::Null],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("message".to_owned()), Some("call".to_owned())]),
                class: Some(classes),
                dim: None,
                dimnames: None,
                custom: BTreeMap::new(),
            },
        }))
    }

    /// Extracts `conditionMessage(cond)` from a condition object.
    ///
    /// # Arguments
    /// * `cond` - Condition `list` [`RVal`].
    ///
    /// # Returns
    /// Message string (`""` if absent).
    #[must_use]
    pub fn extract_condition_message(cond: &RVal) -> String {
        if let RVal::List(lb) = cond
            && let Some(nms) = &lb.attrs.names
            && let Some(pos) = nms.iter().position(|n| n.as_deref() == Some("message"))
            && let Some(RVal::Atomic(vb)) = lb.elems.get(pos)
            && let AtomicStorage::Character(chrs) = &vb.storage
            && let Some(Some(s)) = chrs.first()
        {
            return s.clone();
        }
        String::new()
    }
}

/// Ensures `VecBox` construction is imported cleanly for helper modules.
const _: Option<VecBox> = None;
