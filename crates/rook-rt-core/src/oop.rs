// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `S3` and `S4` object systems (`rook-rt::oop`).
//!
//! Implements `UseMethod`, `NextMethod`, `S3` group generics, and `S4` multiple dispatch.

use crate::abi::{ClosureId, DecodedSexp, S4ObjId, Sexp, VecElemKind};
use crate::heap::{RtHeap, VecData};
use rook_core::SymbolId;
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;
use std::collections::{BTreeMap, BTreeSet};

/// Warning emitted when binary `S3` `Ops` double-dispatch resolves two distinct method closures.
pub const S3_OPS_INCOMPATIBLE_WARNING: &str = "Incompatible methods";

/// `S3` group generic families (`Math`, `Ops`, `Summary`, `Complex`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum S3Group {
    /// Unary mathematical functions (`sqrt`, `abs`, `sin`, `cos`, `exp`, `log`, `floor`, `ceiling`, `round`, etc.).
    Math,
    /// Binary/unary arithmetic, relational, and logical operators (`+`, `-`, `*`, `/`, `^`, `%%`, `%/%`, `==`, `<`, `&`, `|`, `!`).
    Ops,
    /// Reductions (`sum`, `prod`, `min`, `max`, `range`, `any`, `all`).
    Summary,
    /// Complex-plane functions (`Arg`, `Conj`, `Im`, `Mod`, `Re`).
    Complex,
}

impl S3Group {
    /// Classifies a primitive/generic name into its [`S3Group`], if any.
    ///
    /// # Arguments
    /// * `generic` - Function name (`"+"`, `"sqrt"`, `"sum"`, `"Conj"`, etc.).
    ///
    /// # Returns
    /// `Some(S3Group)` when `generic` belongs to one of R's four group generics, else `None`.
    #[must_use]
    pub fn classify(generic: &str) -> Option<Self> {
        match generic {
            "abs" | "sign" | "sqrt" | "floor" | "ceiling" | "trunc" | "round" | "signif"
            | "exp" | "log" | "cos" | "sin" | "tan" => Some(Self::Math),
            "+" | "-" | "*" | "/" | "^" | "%%" | "%/%" | "==" | "!=" | "<" | "<=" | ">=" | ">"
            | "&" | "|" | "!" => Some(Self::Ops),
            "all" | "any" | "sum" | "prod" | "min" | "max" | "range" => Some(Self::Summary),
            "Arg" | "Conj" | "Im" | "Mod" | "Re" => Some(Self::Complex),
            _ => None,
        }
    }

    /// Canonical R group generic name (`"Math"`, `"Ops"`, `"Summary"`, `"Complex"`).
    ///
    /// # Returns
    /// Static group identifier string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Math => "Math",
            Self::Ops => "Ops",
            Self::Summary => "Summary",
            Self::Complex => "Complex",
        }
    }
}

/// Active `S3` method frame metadata (`.Generic`, `.Class`, `.Method`) supporting `NextMethod()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3CallContext {
    /// Generic function name (`.Generic`).
    pub generic: String,
    /// Full receiver class vector (`.Class`).
    pub classes: Vec<String>,
    /// Index in `classes` that matched the currently executing method (`usize::MAX` for `.default`).
    pub active_index: usize,
    /// Resolved method name (`.Method`, e.g., `"print.my_cls"` or `"Ops.unit"`).
    pub method_name: String,
    /// Selected [`ClosureId`].
    pub closure: ClosureId,
}

/// Outcome of binary `S3` `Ops` double-dispatch resolution (`lhs <op> rhs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsDoubleDispatch {
    /// Unanimous `S3` method selected (`lhs` only, `rhs` only, or identical closure on both).
    Selected(
        /// Winning [`S3CallContext`].
        S3CallContext,
    ),
    /// Distinct `S3` methods found on `lhs` and `rhs`; emits [`S3_OPS_INCOMPATIBLE_WARNING`] and falls back to base primitive!
    ConflictFallbackToBase,
    /// Neither operand had an `S3` `Ops` or operator-specific method; execute base primitive directly.
    NoMethod,
}

/// Computes `oldClass(val)` (explicit `class` attribute only, `None` on unclassed values).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `interner` - [`SymbolInterner`] resolving class [`SymbolId`]s.
///
/// # Returns
/// `Some(Vec<String>)` if an explicit `class` attribute (or `S4` class) is present, else `None`.
#[must_use]
pub fn old_class(heap: &RtHeap, val: Sexp, interner: &SymbolInterner) -> Option<Vec<String>> {
    match val.decode()? {
        DecodedSexp::Vector(vid) => {
            let slot = heap.vec_slot(vid).ok()?;
            let cls_syms = slot.attrs.class.as_ref()?;
            Some(
                cls_syms
                    .iter()
                    .map(|&s| interner.resolve(s).unwrap_or("").to_owned())
                    .collect(),
            )
        }
        DecodedSexp::S4Object(oid) => {
            let obj = heap.s4_objs.get(oid.zero_index()).filter(|o| o.alive)?;
            Some(vec![
                interner.resolve(obj.class_name).unwrap_or("").to_owned(),
            ])
        }
        DecodedSexp::Null
        | DecodedSexp::Logical(_)
        | DecodedSexp::Int(_)
        | DecodedSexp::Double(_)
        | DecodedSexp::Raw(_)
        | DecodedSexp::Str(_)
        | DecodedSexp::CompactSeq(_)
        | DecodedSexp::Environment(_)
        | DecodedSexp::Promise(_)
        | DecodedSexp::Closure(_) => None,
    }
}

/// Computes R's effective `class(val)` hierarchy (explicit `oldClass` when present, otherwise
/// implicit `matrix`/`array` + `integer`/`numeric`/`character`/`logical`/`list`/`function`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Non-empty class hierarchy vector (`class(matrix(1L))` -> `["matrix", "array"]` in R 4.x, plus
/// base mode fallback during `UseMethod` when needed).
#[must_use]
pub fn effective_classes(heap: &RtHeap, val: Sexp, interner: &SymbolInterner) -> Vec<String> {
    if let Some(explicit) = old_class(heap, val, interner) {
        return explicit;
    }
    let Some(dec) = val.decode() else {
        return vec!["NULL".to_owned()];
    };
    match dec {
        DecodedSexp::Null => vec!["NULL".to_owned()],
        DecodedSexp::Logical(_) => vec!["logical".to_owned()],
        DecodedSexp::Int(_) => vec!["integer".to_owned(), "numeric".to_owned()],
        DecodedSexp::Double(_) => vec!["numeric".to_owned()],
        DecodedSexp::Raw(_) => vec!["raw".to_owned()],
        DecodedSexp::Str(_) => vec!["character".to_owned()],
        DecodedSexp::CompactSeq(sid) => {
            let fits_i32 = heap
                .seq_slot(sid)
                .is_ok_and(crate::seq::CompactSeqDesc::fits_in_i32);
            if fits_i32 {
                vec!["integer".to_owned(), "numeric".to_owned()]
            } else {
                vec!["numeric".to_owned()]
            }
        }
        DecodedSexp::Environment(_) => vec!["environment".to_owned()],
        DecodedSexp::Promise(_) => vec!["promise".to_owned()],
        DecodedSexp::Closure(_) => vec!["function".to_owned()],
        DecodedSexp::S4Object(_) => vec!["S4".to_owned()],
        DecodedSexp::Vector(vid) => {
            let Ok(slot) = heap.vec_slot(vid) else {
                return vec!["NULL".to_owned()];
            };
            if let Some(dims) = &slot.attrs.dim {
                if dims.len() == 2 {
                    return vec!["matrix".to_owned(), "array".to_owned()];
                }
                if !dims.is_empty() {
                    return vec!["array".to_owned()];
                }
            }
            match slot.header.elem_kind {
                VecElemKind::Logical => vec!["logical".to_owned()],
                VecElemKind::Int => vec!["integer".to_owned(), "numeric".to_owned()],
                VecElemKind::Double => vec!["numeric".to_owned()],
                VecElemKind::Complex => vec!["complex".to_owned()],
                VecElemKind::Raw => vec!["raw".to_owned()],
                VecElemKind::Character => vec!["character".to_owned()],
                VecElemKind::List => vec!["list".to_owned()],
            }
        }
    }
}

/// Evaluates `inherits(val, what)` across explicit or implicit `class(val)`.
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Receiver [`Sexp`].
/// * `what` - Target class name.
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// `true` iff `what` appears in `effective_classes(heap, val, interner)`.
#[must_use]
pub fn inherits_class(heap: &RtHeap, val: Sexp, what: &str, interner: &SymbolInterner) -> bool {
    effective_classes(heap, val, interner)
        .iter()
        .any(|c| c == what)
}

/// Implements `unclass(val)` under `COW` value semantics (clearing `attrs.class` and `IS_OBJECT`).
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Input [`Sexp`].
///
/// # Returns
/// Unclassed [`Sexp`].
///
/// # Errors
/// Propagates invalid vector handle errors.
pub fn unclass_sexp(heap: &mut RtHeap, val: Sexp) -> RookResult<Sexp> {
    if let Some(DecodedSexp::Vector(vid)) = val.decode()
        && heap.vec_slot(vid)?.attrs.class.is_some()
    {
        let uniq = heap.ensure_unique_vec(vid).unwrap_or(vid);
        let flags = heap.vecs.get_mut(uniq.zero_index()).map_or_default(|slot| {
            slot.attrs.class = None;
            slot.sync_header();
            slot.header.flags
        });
        return Ok(Sexp::vector(uniq, flags));
    }
    Ok(val)
}

/// Registry of `S3` methods (`registerS3method` + `<generic>.<class>` table).
#[derive(Debug, Clone, Default)]
pub struct S3Registry {
    /// Map from `(generic_name, class_name)` to [`ClosureId`].
    methods: BTreeMap<(String, String), ClosureId>,
}

impl S3Registry {
    /// Creates an empty [`S3Registry`].
    ///
    /// # Returns
    /// Empty [`S3Registry`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an `S3` method (`registerS3method(generic, class, method)`).
    ///
    /// # Arguments
    /// * `generic` - Generic name (`"print"`, `"+"`, `"Ops"`, etc.).
    /// * `class_name` - Receiver class (`"foo"`, `"default"`, etc.).
    /// * `closure` - Method [`ClosureId`].
    pub fn register(&mut self, generic: &str, class_name: &str, closure: ClosureId) {
        self.methods
            .insert((generic.to_owned(), class_name.to_owned()), closure);
    }

    /// Resolves `UseMethod(generic, object)` across `classes`, checking `<generic>.<cls>`,
    /// optional group generic `<Group>.<cls>`, and finally `<generic>.default`.
    ///
    /// # Arguments
    /// * `generic` - Generic name.
    /// * `classes` - Receiver class vector (`effective_classes`).
    ///
    /// # Returns
    /// `Some(S3CallContext)` when a matching method or `.default` exists, else `None`.
    #[must_use]
    pub fn resolve_use_method(&self, generic: &str, classes: &[String]) -> Option<S3CallContext> {
        let group = S3Group::classify(generic);
        for (idx, cls) in classes.iter().enumerate() {
            if let Some(&cid) = self.methods.get(&(generic.to_owned(), cls.clone())) {
                return Some(S3CallContext {
                    generic: generic.to_owned(),
                    classes: classes.to_vec(),
                    active_index: idx,
                    method_name: format!("{generic}.{cls}"),
                    closure: cid,
                });
            }
            if let Some(grp) = group
                && let Some(&cid) = self.methods.get(&(grp.as_str().to_owned(), cls.clone()))
            {
                return Some(S3CallContext {
                    generic: generic.to_owned(),
                    classes: classes.to_vec(),
                    active_index: idx,
                    method_name: format!("{}.{cls}", grp.as_str()),
                    closure: cid,
                });
            }
        }
        self.methods
            .get(&(generic.to_owned(), "default".to_owned()))
            .copied()
            .map(|cid| S3CallContext {
                generic: generic.to_owned(),
                classes: classes.to_vec(),
                active_index: usize::MAX,
                method_name: format!("{generic}.default"),
                closure: cid,
            })
    }

    /// Resolves `NextMethod()` from `ctx`, delegating down the remaining tail of `.Class`
    /// (`ctx.active_index + 1 ..`) before falling back to `<generic>.default`.
    ///
    /// # Arguments
    /// * `ctx` - Active [`S3CallContext`] frame metadata.
    ///
    /// # Returns
    /// `Some(S3CallContext)` for the next method in the chain, or `None` if already at `.default` with no fallback.
    #[must_use]
    pub fn resolve_next_method(&self, ctx: &S3CallContext) -> Option<S3CallContext> {
        if ctx.active_index == usize::MAX {
            return None;
        }
        let next_start = ctx.active_index.saturating_add(1);
        let group = S3Group::classify(&ctx.generic);
        for (offset, cls) in ctx
            .classes
            .get(next_start..)
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            let idx = next_start.saturating_add(offset);
            if let Some(&cid) = self.methods.get(&(ctx.generic.clone(), cls.clone())) {
                return Some(S3CallContext {
                    generic: ctx.generic.clone(),
                    classes: ctx.classes.clone(),
                    active_index: idx,
                    method_name: format!("{}.{cls}", ctx.generic),
                    closure: cid,
                });
            }
            if let Some(grp) = group
                && let Some(&cid) = self.methods.get(&(grp.as_str().to_owned(), cls.clone()))
            {
                return Some(S3CallContext {
                    generic: ctx.generic.clone(),
                    classes: ctx.classes.clone(),
                    active_index: idx,
                    method_name: format!("{}.{cls}", grp.as_str()),
                    closure: cid,
                });
            }
        }
        self.methods
            .get(&(ctx.generic.clone(), "default".to_owned()))
            .copied()
            .map(|cid| S3CallContext {
                generic: ctx.generic.clone(),
                classes: ctx.classes.clone(),
                active_index: usize::MAX,
                method_name: format!("{}.default", ctx.generic),
                closure: cid,
            })
    }

    /// Resolves binary `S3` `Ops` double-dispatch (`lhs <op> rhs`):
    /// - Fast-path: only considers explicit `oldClass` operands (`OBJECT` bit set).
    /// - If both sides resolve to non-default methods with **different** [`ClosureId`]s, returns
    ///   [`OpsDoubleDispatch::ConflictFallbackToBase`] (`Incompatible methods` warning!).
    ///
    /// # Arguments
    /// * `op` - Operator symbol (`"+"`, `"=="`, etc.).
    /// * `lhs_classes` - Explicit `oldClass` of `lhs` (empty when unclassed).
    /// * `rhs_classes` - Explicit `oldClass` of `rhs` (empty when unclassed).
    ///
    /// # Returns
    /// [`OpsDoubleDispatch`] resolution.
    #[must_use]
    pub fn resolve_ops_binary(
        &self,
        op: &str,
        lhs_classes: &[String],
        rhs_classes: &[String],
    ) -> OpsDoubleDispatch {
        let lhs_m = if lhs_classes.is_empty() {
            None
        } else {
            self.resolve_use_method(op, lhs_classes)
                .filter(|m| m.active_index != usize::MAX)
        };
        let rhs_m = if rhs_classes.is_empty() {
            None
        } else {
            self.resolve_use_method(op, rhs_classes)
                .filter(|m| m.active_index != usize::MAX)
        };
        match (lhs_m, rhs_m) {
            (None, None) => OpsDoubleDispatch::NoMethod,
            (Some(m), None) | (None, Some(m)) => OpsDoubleDispatch::Selected(m),
            (Some(lm), Some(rm)) => {
                if lm.closure == rm.closure {
                    OpsDoubleDispatch::Selected(lm)
                } else {
                    OpsDoubleDispatch::ConflictFallbackToBase
                }
            }
        }
    }
}

/// Formal `S4` class definition (`setClass`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S4ClassDef {
    /// Class name.
    pub name: String,
    /// Direct + inherited `(slot_name -> required_type_name)` declarations.
    pub slots: BTreeMap<String, String>,
    /// Direct superclasses (`contains`).
    pub contains: Vec<String>,
}

/// Formal `S4` generic & multiple-dispatch method table (`setGeneric` / `setMethod`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S4GenericDef {
    /// Generic name.
    pub name: String,
    /// Ordered dispatch formal argument names.
    pub arg_names: Vec<String>,
    /// Default fallback closure, if any.
    pub default_closure: Option<ClosureId>,
    /// Registered `(signature_classes, ClosureId)` methods.
    pub methods: Vec<(Vec<String>, ClosureId)>,
}

/// Clean-room `S4` class and multiple-dispatch generic registry.
#[derive(Debug, Clone, Default)]
pub struct S4Registry {
    /// Registered `S4` classes by name.
    pub classes: BTreeMap<String, S4ClassDef>,
    /// Registered `S4` generics by name.
    pub generics: BTreeMap<String, S4GenericDef>,
}

impl S4Registry {
    /// Creates an empty [`S4Registry`].
    ///
    /// # Returns
    /// Empty [`S4Registry`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Defines a new `S4` class (`setClass`), merging inherited slots from `contains`.
    ///
    /// # Arguments
    /// * `name` - New `S4` class name.
    /// * `direct_slots` - `(slot_name, slot_class)` pairs.
    /// * `contains` - Superclass names.
    ///
    /// # Returns
    /// `Ok(())` when all superclasses exist.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if any superclass in `contains` is undefined.
    pub fn set_class(
        &mut self,
        name: &str,
        direct_slots: Vec<(String, String)>,
        contains: Vec<String>,
    ) -> RookResult<()> {
        let mut merged_slots = BTreeMap::new();
        for sup in &contains {
            let sup_def = self.classes.get(sup).ok_or_else(|| RookError::Runtime {
                message: format!("undefined superclass '{sup}' in setClass"),
                span: None,
            })?;
            for (k, v) in &sup_def.slots {
                merged_slots.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in direct_slots {
            merged_slots.insert(k, v);
        }
        let cname = name.to_owned();
        self.classes.insert(
            cname.clone(),
            S4ClassDef {
                name: cname,
                slots: merged_slots,
                contains,
            },
        );
        Ok(())
    }

    /// Computes shortest inheritance distance `0..N` from `actual_class` to `formal_class`
    /// (`0` for exact match, `1` for direct `contains` or `"numeric"` from `"integer"`, `"ANY"` = `1000`).
    ///
    /// # Arguments
    /// * `actual_class` - Runtime class name of argument.
    /// * `formal_class` - Method signature class name.
    ///
    /// # Returns
    /// `Some(distance)` if `is(actual, formal)` holds, else `None`.
    #[must_use]
    pub fn inheritance_distance(&self, actual_class: &str, formal_class: &str) -> Option<u32> {
        if formal_class == "ANY" {
            return Some(1000);
        }
        if actual_class == formal_class {
            return Some(0);
        }
        if actual_class == "integer" && formal_class == "numeric" {
            return Some(1);
        }
        let mut visited = BTreeSet::new();
        let mut queue = std::collections::VecDeque::from([(actual_class.to_owned(), 0_u32)]);
        while let Some((cur, dist)) = queue.pop_front() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            if let Some(def) = self.classes.get(&cur) {
                for sup in &def.contains {
                    let next_d = dist.saturating_add(1);
                    if sup == formal_class {
                        return Some(next_d);
                    }
                    queue.push_back((sup.clone(), next_d));
                }
            }
        }
        None
    }

    /// Evaluates `is(val, class_name)` across both `S4` inheritance and base R types.
    ///
    /// # Arguments
    /// * `heap` - [`RtHeap`].
    /// * `val` - Target [`Sexp`].
    /// * `class_name` - Queried class name.
    /// * `interner` - [`SymbolInterner`].
    ///
    /// # Returns
    /// `true` iff `val` satisfies `class_name`.
    #[must_use]
    pub fn value_is(
        &self,
        heap: &RtHeap,
        val: Sexp,
        class_name: &str,
        interner: &SymbolInterner,
    ) -> bool {
        for cls in effective_classes(heap, val, interner) {
            if self.inheritance_distance(&cls, class_name).is_some() {
                return true;
            }
        }
        false
    }

    /// Instantiates `new(class_name, ...)` on `heap`, validating every provided slot against its
    /// declared `S4` slot type!
    ///
    /// # Arguments
    /// * `class_name` - Registered `S4` class name.
    /// * `init_slots` - `(slot_name, Sexp)` initializers.
    /// * `heap` - Mutable [`RtHeap`].
    /// * `interner` - Mutable [`SymbolInterner`].
    ///
    /// # Returns
    /// `(S4ObjId, Sexp)` instance.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unknown class, unknown slot, or slot type mismatch.
    pub fn new_instance(
        &self,
        class_name: &str,
        init_slots: Vec<(String, Sexp)>,
        heap: &mut RtHeap,
        interner: &mut SymbolInterner,
    ) -> RookResult<(S4ObjId, Sexp)> {
        let def = self
            .classes
            .get(class_name)
            .ok_or_else(|| RookError::Runtime {
                message: format!("'{class_name}' is not a defined S4 class"),
                span: None,
            })?;
        let csym = interner.intern(class_name)?;
        let mut slot_syms = BTreeMap::new();
        let mut slot_map = BTreeMap::new();
        for sname in def.slots.keys() {
            let ssym = interner.intern(sname)?;
            slot_syms.insert(sname.clone(), ssym);
            slot_map.insert(ssym, Sexp::NULL);
        }
        for (sname, sval) in init_slots {
            let req_ty = def.slots.get(&sname).ok_or_else(|| RookError::Runtime {
                message: format!("invalid slot '{sname}' for class '{class_name}'"),
                span: None,
            })?;
            if !self.value_is(heap, sval, req_ty, interner) {
                return Err(RookError::Runtime {
                    message: format!(
                        "invalid object for slot '{sname}' in class '{class_name}': expected '{req_ty}'"
                    ),
                    span: None,
                });
            }
            let ssym = slot_syms.get(&sname).copied().unwrap_or(csym);
            slot_map.insert(ssym, sval);
        }
        Ok(heap.alloc_s4(csym, slot_map))
    }

    /// Reads `slot(obj, slot_name)` (`obj@slot_name`).
    ///
    /// # Arguments
    /// * `heap` - [`RtHeap`].
    /// * `obj_val` - `S4Object` [`Sexp`].
    /// * `slot_sym` - Slot [`SymbolId`].
    ///
    /// # Returns
    /// Stored [`Sexp`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `obj_val` is not an `S4` object or lacks `slot_sym`.
    pub fn get_slot(heap: &RtHeap, obj_val: Sexp, slot_sym: SymbolId) -> RookResult<Sexp> {
        let Some(DecodedSexp::S4Object(oid)) = obj_val.decode() else {
            return Err(RookError::Runtime {
                message: "trying to get slot from non-S4 object".to_owned(),
                span: None,
            });
        };
        let obj = heap
            .s4_objs
            .get(oid.zero_index())
            .filter(|o| o.alive)
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid S4 handle {oid}"),
                span: None,
            })?;
        obj.slots
            .get(&slot_sym)
            .copied()
            .ok_or_else(|| RookError::Runtime {
                message: format!("no slot '{slot_sym}' on S4 object"),
                span: None,
            })
    }

    /// Updates `obj@slot_name <- new_val` with strict `S4` slot type checking and `COW` duplication
    /// when `obj` is shared (`refcount >= 2`).
    ///
    /// # Arguments
    /// * `heap` - Mutable [`RtHeap`].
    /// * `obj_val` - Target `S4Object` [`Sexp`].
    /// * `slot_name` - Slot name.
    /// * `new_val` - Replacement [`Sexp`].
    /// * `interner` - Mutable [`SymbolInterner`].
    ///
    /// # Returns
    /// Updated `S4Object` [`Sexp`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on non-S4 receiver, unknown slot, or slot type mismatch.
    pub fn set_slot(
        &self,
        heap: &mut RtHeap,
        obj_val: Sexp,
        slot_name: &str,
        new_val: Sexp,
        interner: &mut SymbolInterner,
    ) -> RookResult<Sexp> {
        let Some(DecodedSexp::S4Object(oid)) = obj_val.decode() else {
            return Err(RookError::Runtime {
                message: "trying to set slot on non-S4 object".to_owned(),
                span: None,
            });
        };
        let (csym, is_unique, orig_slots) = heap
            .s4_objs
            .get(oid.zero_index())
            .filter(|o| o.alive)
            .map(|o| (o.class_name, o.refcount.is_unique(), o.slots.clone()))
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid S4 handle {oid}"),
                span: None,
            })?;
        let cname = interner.resolve(csym)?.to_owned();
        let req_ty = self
            .classes
            .get(&cname)
            .and_then(|d| d.slots.get(slot_name))
            .cloned()
            .ok_or_else(|| RookError::Runtime {
                message: format!("no slot '{slot_name}' in class '{cname}'"),
                span: None,
            })?;
        if !self.value_is(heap, new_val, &req_ty, interner) {
            return Err(RookError::Runtime {
                message: format!("invalid value for slot '{slot_name}': expected '{req_ty}'"),
                span: None,
            });
        }
        let ssym = interner.intern(slot_name)?;
        if is_unique {
            heap.retain_sexp(new_val);
            let prev = heap
                .s4_objs
                .get_mut(oid.zero_index())
                .and_then(|o| o.slots.insert(ssym, new_val));
            let _ = prev.map(|old_v| heap.release_sexp(old_v));
            return Ok(obj_val);
        }
        let mut updated = orig_slots;
        updated.insert(ssym, new_val);
        heap.release_sexp(obj_val);
        let (_, new_sexp) = heap.alloc_s4(csym, updated);
        heap.cow_copies = heap.cow_copies.saturating_add(1);
        Ok(new_sexp)
    }

    /// Registers an `S4` generic (`setGeneric`).
    ///
    /// # Arguments
    /// * `name` - Generic name.
    /// * `arg_names` - Ordered signature parameter names.
    /// * `default_closure` - Optional default closure.
    pub fn set_generic(
        &mut self,
        name: &str,
        arg_names: Vec<String>,
        default_closure: Option<ClosureId>,
    ) {
        let gname = name.to_owned();
        self.generics.insert(
            gname.clone(),
            S4GenericDef {
                name: gname,
                arg_names,
                default_closure,
                methods: Vec::new(),
            },
        );
    }

    /// Registers an `S4` multiple-dispatch method (`setMethod`).
    ///
    /// # Arguments
    /// * `generic_name` - Target `S4` generic name.
    /// * `signature` - Ordered formal class names matching `arg_names` (shorter signatures pad with `"ANY"`).
    /// * `closure` - Method [`ClosureId`].
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `generic_name` has not been registered via `setGeneric`.
    pub fn set_method(
        &mut self,
        generic_name: &str,
        mut signature: Vec<String>,
        closure: ClosureId,
    ) -> RookResult<()> {
        let g = self
            .generics
            .get_mut(generic_name)
            .ok_or_else(|| RookError::Runtime {
                message: format!("no S4 generic function '{generic_name}'"),
                span: None,
            })?;
        while signature.len() < g.arg_names.len() {
            signature.push("ANY".to_owned());
        }
        if let Some(existing) = g.methods.iter_mut().find(|(sig, _)| *sig == signature) {
            existing.1 = closure;
        } else {
            g.methods.push((signature, closure));
        }
        Ok(())
    }

    /// Resolves multiple-dispatch `S4` method selection (`standardGeneric`) by minimizing the
    /// total and lexicographic inheritance-distance tuple across all arguments!
    ///
    /// # Arguments
    /// * `generic_name` - `S4` generic name.
    /// * `actual_arg_classes` - Primary runtime class name of each argument.
    ///
    /// # Returns
    /// Winning [`ClosureId`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `generic_name` is unknown or no applicable method matches.
    pub fn dispatch(
        &self,
        generic_name: &str,
        actual_arg_classes: &[String],
    ) -> RookResult<ClosureId> {
        let g = self
            .generics
            .get(generic_name)
            .ok_or_else(|| RookError::Runtime {
                message: format!("unknown S4 generic '{generic_name}'"),
                span: None,
            })?;
        let mut best: Option<((u32, Vec<u32>), ClosureId)> = None;
        for (sig, cid) in &g.methods {
            let mut dists = Vec::with_capacity(sig.len());
            let mut all_ok = true;
            for (idx, formal_cls) in sig.iter().enumerate() {
                let actual = actual_arg_classes
                    .get(idx)
                    .map_or("missing", String::as_str);
                if let Some(d) = self.inheritance_distance(actual, formal_cls) {
                    dists.push(d);
                } else {
                    all_ok = false;
                    break;
                }
            }
            if all_ok {
                let sum: u32 = dists.iter().copied().fold(0_u32, u32::saturating_add);
                let score = (sum, dists);
                if best.as_ref().is_none_or(|(prev_s, _)| score < *prev_s) {
                    best = Some((score, *cid));
                }
            }
        }
        if let Some((_, cid)) = best {
            return Ok(cid);
        }
        g.default_closure.ok_or_else(|| RookError::Runtime {
            message: format!("unable to find an inherited method for function '{generic_name}'"),
            span: None,
        })
    }
}

/// Checks `isS4(val)` (`true` iff `val.tag == SexpTag::S4Object`).
///
/// # Arguments
/// * `val` - Runtime [`Sexp`].
///
/// # Returns
/// `true` for `S4` instances, `false` otherwise.
#[must_use]
pub const fn is_s4_sexp(val: Sexp) -> bool {
    matches!(val.tag, crate::abi::SexpTag::S4Object)
}

/// Helper converting a vector of class names to `SymbolId`s and attaching `class(val) <- classes`
/// under `COW` semantics.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Target `Vector`-backed [`Sexp`] (scalars can first be boxed into 1-element vectors).
/// * `classes` - Class names (`empty` removes `class`).
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Updated [`Sexp`].
///
/// # Errors
/// Propagates invalid handle or symbol interner errors.
pub fn set_s3_class(
    heap: &mut RtHeap,
    val: Sexp,
    classes: &[&str],
    interner: &mut SymbolInterner,
) -> RookResult<Sexp> {
    let vid = match val.decode() {
        Some(DecodedSexp::Vector(id)) => heap.ensure_unique_vec(id)?,
        Some(DecodedSexp::Int(i)) => heap.alloc_vec(VecData::Int(vec![i])).0,
        Some(DecodedSexp::Double(d)) => heap.alloc_vec(VecData::Double(vec![d])).0,
        None
        | Some(
            DecodedSexp::Null
            | DecodedSexp::Logical(_)
            | DecodedSexp::Raw(_)
            | DecodedSexp::Str(_)
            | DecodedSexp::CompactSeq(_)
            | DecodedSexp::Environment(_)
            | DecodedSexp::Promise(_)
            | DecodedSexp::Closure(_)
            | DecodedSexp::S4Object(_),
        ) => {
            return Err(RookError::Runtime {
                message: "cannot set class on non-vector value".to_owned(),
                span: None,
            });
        }
    };
    let syms = if classes.is_empty() {
        None
    } else {
        let mut out = Vec::with_capacity(classes.len());
        for &c in classes {
            out.push(interner.intern(c)?);
        }
        Some(out)
    };
    let flags = heap.vecs.get_mut(vid.zero_index()).map_or_default(|slot| {
        slot.attrs.class = syms;
        slot.sync_header();
        slot.header.flags
    });
    Ok(Sexp::vector(vid, flags))
}
