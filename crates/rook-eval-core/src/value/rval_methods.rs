// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Constructors, type queries, and Copy-On-Modify (`COW`) mutators on [`super::RVal`].

use super::{
    AtomicStorage, CompactSeqMode, LangCall, ListBox, RAttrs, RVal, VecBox,
    materialize_compact_storage, rt_err,
};
use crate::core_types::{is_sparse_s4, sparse_length_u64};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_core::VecElemKind;
use std::rc::Rc;

impl RVal {
    /// Constructs a 1-element unattributed logical vector.
    ///
    /// # Arguments
    /// * `v` - [`RLogical`] scalar.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_lgl(v: RLogical) -> Self {
        Self::lgl_vec(vec![v])
    }

    /// Constructs a 1-element unattributed boolean logical vector.
    ///
    /// # Arguments
    /// * `b` - Rust boolean.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_bool(b: bool) -> Self {
        Self::scalar_lgl(RLogical::from_bool(b))
    }

    /// Constructs a 1-element unattributed integer vector.
    ///
    /// # Arguments
    /// * `v` - [`RInteger`] scalar.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_int(v: RInteger) -> Self {
        Self::int_vec(vec![v])
    }

    /// Constructs a 1-element unattributed double vector.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] scalar.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_dbl(v: RDouble) -> Self {
        Self::dbl_vec_with_no_na(vec![v], !v.is_na_real())
    }

    /// Constructs a 1-element unattributed complex vector.
    ///
    /// # Arguments
    /// * `v` - [`RComplex`] scalar.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_cplx(v: RComplex) -> Self {
        Self::cplx_vec(vec![v])
    }

    /// Constructs a 1-element unattributed character vector (`Some(s)` or `None` for `NA_character_`).
    ///
    /// # Arguments
    /// * `v` - Optional string value.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_chr(v: Option<String>) -> Self {
        Self::chr_vec(vec![v])
    }

    /// Constructs a 1-element unattributed non-`NA` character string vector.
    ///
    /// # Arguments
    /// * `s` - UTF-8 string value.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_str(s: impl Into<String>) -> Self {
        Self::scalar_chr(Some(s.into()))
    }

    /// Constructs an unattributed raw byte vector.
    ///
    /// # Arguments
    /// * `v` - Raw bytes.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Raw`].
    #[must_use]
    pub fn raw_vec(v: Vec<u8>) -> Self {
        Self::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Raw(v),
            RAttrs::default(),
            true,
        )))
    }

    /// Constructs an unattributed logical vector.
    ///
    /// # Arguments
    /// * `v` - [`RLogical`] elements.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Logical`].
    #[must_use]
    pub fn lgl_vec(v: Vec<RLogical>) -> Self {
        Self::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Logical(v),
            RAttrs::default(),
        )))
    }

    /// Constructs an unattributed integer vector.
    ///
    /// # Arguments
    /// * `v` - [`RInteger`] elements.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Integer`].
    #[must_use]
    pub fn int_vec(v: Vec<RInteger>) -> Self {
        Self::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(v),
            RAttrs::default(),
        )))
    }

    /// Constructs an unattributed double vector.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] elements.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Double`].
    #[must_use]
    pub fn dbl_vec(v: Vec<RDouble>) -> Self {
        let no_na = v.len() <= 8 && v.iter().all(|d| !d.is_na_real());
        Self::dbl_vec_with_no_na(v, no_na)
    }

    /// Constructs an unattributed `double` vector proven free of `NA_real_` (`1954`) lanes.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] elements proven free of `NA_real_`.
    ///
    /// # Returns
    /// [`RVal::Atomic`] with `all_finite_or_no_na = true`.
    #[must_use]
    pub fn dbl_vec_no_na(v: Vec<RDouble>) -> Self {
        Self::dbl_vec_with_no_na(v, true)
    }

    /// Constructs an unattributed `double` vector with an explicit `no_na` invariant flag.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] elements.
    /// * `no_na` - Whether `v` is proven free of `NA_real_` (`1954`).
    ///
    /// # Returns
    /// [`RVal::Atomic`].
    #[must_use]
    pub fn dbl_vec_with_no_na(v: Vec<RDouble>, no_na: bool) -> Self {
        Self::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(v),
            RAttrs::default(),
            no_na,
        )))
    }

    /// Returns `true` when `self` is a `double` vector or compact sequence proven free of `NA_real_`.
    ///
    /// # Returns
    /// `true` when `NA_real_` (`1954`) cannot appear in `self`.
    #[must_use]
    pub fn is_no_na_dbl(&self) -> bool {
        match self {
            Self::Atomic(vb) => {
                matches!(vb.storage, AtomicStorage::Double(_)) && vb.all_finite_or_no_na
            }
            Self::CompactSeq(_, CompactSeqMode::Double, _) => true,
            Self::AltRep(ab) => {
                ab.vec.elem_kind() == VecElemKind::Double && ab.vec.backing.is_known_no_na()
            }
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::CompactSeq(_, CompactSeqMode::Integer, _)
            | Self::List(_)
            | Self::Call(_)
            | Self::Closure(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_)
            | Self::ExternalPtr(_)
            | Self::WeakRef(_) => false,
        }
    }

    /// Constructs an unattributed complex vector.
    ///
    /// # Arguments
    /// * `v` - [`RComplex`] elements.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Complex`].
    #[must_use]
    pub fn cplx_vec(v: Vec<RComplex>) -> Self {
        Self::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Complex(v),
            RAttrs::default(),
        )))
    }

    /// Constructs an unattributed character vector.
    ///
    /// # Arguments
    /// * `v` - Optional string elements (`None` == `NA_character_`).
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Character`].
    #[must_use]
    pub fn chr_vec(v: Vec<Option<String>>) -> Self {
        Self::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(v),
            RAttrs::default(),
        )))
    }

    /// Constructs an unattributed generic `list` (or named `list` when `names` is `Some`).
    ///
    /// # Arguments
    /// * `elems` - List elements.
    /// * `names` - Optional element names.
    ///
    /// # Returns
    /// [`RVal::List`].
    #[must_use]
    pub fn list_with_names(elems: Vec<Self>, names: Option<Vec<Option<String>>>) -> Self {
        Self::List(Rc::new(ListBox {
            elems,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names,
                ..RAttrs::default()
            },
        }))
    }

    /// Constructs a homoiconic language [`RVal::Call`] node.
    ///
    /// # Arguments
    /// * `head` - Callee expression (`RVal::Symbol` or callable).
    /// * `args` - Ordered `(optional_tag, arg_expr)` pairs.
    ///
    /// # Returns
    /// [`RVal::Call`].
    #[must_use]
    pub fn make_call(head: Self, args: Vec<(Option<String>, Self)>) -> Self {
        Self::Call(Rc::new(LangCall {
            head,
            args,
            attrs: RAttrs::default(),
        }))
    }

    /// Returns R's `typeof(self)` string.
    ///
    /// # Returns
    /// Canonical R internal storage type string.
    #[must_use]
    pub fn typeof_str(&self) -> &'static str {
        match self {
            Self::Null => "NULL",
            Self::MissingArg | Self::Symbol(_) => "symbol",
            Self::Atomic(vb) => vb.storage.typeof_str(),
            Self::CompactSeq(_, CompactSeqMode::Integer, _) => "integer",
            Self::CompactSeq(_, CompactSeqMode::Double, _) => "double",
            Self::AltRep(ab) => ab.vec.typeof_str(),
            Self::List(lb) => {
                if lb.is_expr_vec {
                    "expression"
                } else if lb.is_pairlist {
                    "pairlist"
                } else {
                    "list"
                }
            }
            Self::Call(_) => "language",
            Self::Closure(_) | Self::Builtin(_) => "closure",
            Self::Env(_) => "environment",
            Self::S4(_) => "S4",
            Self::ExternalPtr(_) => "externalptr",
            Self::WeakRef(_) => "weakref",
        }
    }

    /// Returns the element count (`length(self)`) in `O(1)` time (supporting 64-bit compact ranges).
    ///
    /// # Returns
    /// Logical element length (`u64`).
    #[must_use]
    pub fn r_len_u64(&self) -> u64 {
        match self {
            Self::Null | Self::ExternalPtr(_) | Self::WeakRef(_) => 0,
            Self::S4(_) if is_sparse_s4(self) => sparse_length_u64(self),
            Self::MissingArg
            | Self::Symbol(_)
            | Self::Closure(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_) => 1,
            Self::Atomic(vb) => u64::try_from(vb.storage.len()).unwrap_or(u64::MAX),
            Self::CompactSeq(seq, ..) => seq.len(),
            Self::AltRep(ab) => ab.vec.len(),
            Self::List(lb) => u64::try_from(lb.elems.len()).unwrap_or(u64::MAX),
            Self::Call(lc) => u64::try_from(lc.args.len()).unwrap_or(0).saturating_add(1),
        }
    }

    /// Returns `&RAttrs` attached to this value, if any.
    ///
    /// # Returns
    /// Optional reference to [`RAttrs`].
    #[must_use]
    pub fn attrs(&self) -> Option<&RAttrs> {
        match self {
            Self::Atomic(vb) => Some(&vb.attrs),
            Self::CompactSeq(_, _, a) => Some(a.as_ref()),
            Self::AltRep(ab) => Some(&ab.attrs),
            Self::List(lb) => Some(&lb.attrs),
            Self::Call(lc) => Some(&lc.attrs),
            Self::Closure(cl) => Some(&cl.attrs),
            Self::ExternalPtr(ep) => Some(&ep.attrs),
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_)
            | Self::WeakRef(_) => None,
        }
    }

    /// Returns `true` when R's `is.object(self)` bit holds (explicit S3 `class` attr or S4 object).
    ///
    /// # Returns
    /// `true` iff `oldClass(self)` is non-empty or `self` is [`RVal::S4`].
    #[must_use]
    pub fn is_object(&self) -> bool {
        if matches!(self, Self::S4(_)) {
            return true;
        }
        self.attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| !c.is_empty())
    }

    /// Returns the heap allocation identity address for `tracemem()` / `Rprofmem()`, or `None` for
    /// non-traceable immediates (`NULL`, `Symbol`, `Builtin`, `Env`, `MissingArg`, `WeakRef`).
    ///
    /// # Returns
    /// `Some(addr)` for `Rc`-backed COW containers, otherwise `None`.
    #[must_use]
    pub fn tracemem_addr(&self) -> Option<usize> {
        match self {
            Self::Atomic(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::CompactSeq(_, _, rc) => Some(Rc::as_ptr(rc).addr()),
            Self::AltRep(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::List(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::Call(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::Closure(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::S4(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::ExternalPtr(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::WeakRef(_) => None,
        }
    }

    /// Estimates the heap allocation footprint in bytes of a newly materialized or COW-cloned [`RVal`].
    ///
    /// # Returns
    /// Estimated byte size (`0` for non-heap immediates).
    #[must_use]
    pub fn estimated_alloc_bytes(&self) -> u64 {
        match self {
            Self::Atomic(vb) => {
                let payload = match &vb.storage {
                    AtomicStorage::Raw(v) => v.len(),
                    AtomicStorage::Logical(v) => v.len(),
                    AtomicStorage::Integer(v) => v.len().saturating_mul(4),
                    AtomicStorage::Double(v) => v.len().saturating_mul(8),
                    AtomicStorage::Complex(v) => v.len().saturating_mul(16),
                    AtomicStorage::Character(v) => v
                        .iter()
                        .map(|o| o.as_ref().map_or(16, |s| s.len().saturating_add(24)))
                        .fold(0_usize, usize::saturating_add),
                };
                u64::try_from(payload.saturating_add(48)).unwrap_or(u64::MAX)
            }
            Self::CompactSeq(..) => 32,
            Self::AltRep(_) => 64,
            Self::List(lb) => u64::try_from(lb.elems.len().saturating_mul(32).saturating_add(48))
                .unwrap_or(u64::MAX),
            Self::Call(lc) => u64::try_from(lc.args.len().saturating_mul(40).saturating_add(48))
                .unwrap_or(u64::MAX),
            Self::Closure(cl) => {
                u64::try_from(cl.params.len().saturating_mul(32).saturating_add(96))
                    .unwrap_or(u64::MAX)
            }
            Self::S4(s4) => u64::try_from(s4.slots.len().saturating_mul(48).saturating_add(64))
                .unwrap_or(u64::MAX),
            Self::ExternalPtr(_) => 48,
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::WeakRef(_) => 0,
        }
    }

    /// Acquires mutable access to [`RAttrs`], incrementing `cow_copies` iff shared (`strong_count > 1`).
    ///
    /// # Arguments
    /// * `cow_copies` - Mutable COW copy counter incremented when cloning shared storage.
    ///
    /// # Returns
    /// Mutable reference to [`RAttrs`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] when setting attributes on `NULL` or immediates.
    pub fn attrs_mut(&mut self, cow_copies: &mut u64) -> RookResult<&mut RAttrs> {
        match self {
            Self::Atomic(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::CompactSeq(_, _, rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(Rc::make_mut(rc))
            }
            Self::AltRep(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::List(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::Call(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::Closure(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::ExternalPtr(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::Null => Err(rt_err("attempt to set an attribute on NULL")),
            Self::MissingArg
            | Self::Symbol(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_)
            | Self::WeakRef(_) => Err(rt_err("cannot set attributes on this object")),
        }
    }

    /// Materializes [`RVal::CompactSeq`] or [`RVal::AltRep`] into a uniquely owned mutable [`VecBox`].
    ///
    /// # Arguments
    /// * `cow_copies` - Mutable COW copy counter incremented iff `strong_count > 1`.
    ///
    /// # Returns
    /// Mutable reference to the uniquely owned [`VecBox`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `self` is not an atomic, compact, or `AltRep` vector.
    pub fn make_atomic_mut(&mut self, cow_copies: &mut u64) -> RookResult<&mut VecBox> {
        if let Self::CompactSeq(seq, mode, attrs) = self {
            let storage = materialize_compact_storage(seq, *mode)?;
            let cloned_attrs = (**attrs).clone();
            *self = Self::Atomic(Rc::new(VecBox::with_no_na(storage, cloned_attrs, true)));
        } else if let Self::AltRep(ab) = self {
            let storage = ab.materialize_storage()?;
            let no_na = ab.vec.backing.is_known_no_na();
            let cloned_attrs = ab.attrs.clone();
            *self = Self::Atomic(Rc::new(VecBox::with_no_na(storage, cloned_attrs, no_na)));
        }
        match self {
            Self::Atomic(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                let vb = Rc::make_mut(rc);
                vb.all_finite_or_no_na = false;
                Ok(vb)
            }
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::CompactSeq(..)
            | Self::AltRep(_)
            | Self::List(_)
            | Self::Call(_)
            | Self::Closure(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_)
            | Self::ExternalPtr(_)
            | Self::WeakRef(_) => Err(rt_err("object is not an atomic vector")),
        }
    }
}
