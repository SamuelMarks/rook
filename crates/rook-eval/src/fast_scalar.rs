// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unboxed scalar (`f64` / `i32`) registers, small-vector SROA, and scalar self-recursion (`rook-eval::fast_scalar`).
//!
//! Powers Phase 1.2 (unboxed `fib`-style integer/double recursion) and Phase 5.1/5.2 (typed
//! `F64RegIdx` / `I32RegIdx` register files, intraprocedural slot representation classification,
//! zero-allocation `c(...)` buffer recycling, unboxed 1-based `[` / `[<-`, and in-place small-vector
//! `AXPY` updates).

use crate::fast_plan::{FastArithKind, FastCmpKind, LocalSlotIdx};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, LangCall, RVal};
use rook_core::{CANONICAL_NAN_BITS, RDouble, RInteger, fast_contract_fma_f64};
use rook_error::RookError;
use rook_rt::kernels::{
    NAN_PRODUCED_WARNING, rook_rt_f64_idiv, rook_rt_f64_mod, rook_rt_f64_neg, rook_rt_f64_pow,
};
use std::collections::BTreeSet;
use std::rc::Rc;

/// Maximum fixed element count eligible for `FixedF64Vec` small-vector SROA (`k <= 8`).
pub const MAX_SMALL_F64_VEC_LEN: usize = 8;

/// Validated 16-bit index into a closure activation's unboxed `f64` register slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct F64RegIdx(
    /// Raw zero-based 16-bit `f64` register index.
    u16,
);

impl F64RegIdx {
    /// Wraps a raw `u16` unboxed `f64` register index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based `f64` register index.
    ///
    /// # Returns
    /// Typed [`F64RegIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` register index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit index into a closure activation's unboxed `i32` register slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct I32RegIdx(
    /// Raw zero-based 16-bit `i32` register index.
    u16,
);

impl I32RegIdx {
    /// Wraps a raw `u16` unboxed `i32` register index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based `i32` register index.
    ///
    /// # Returns
    /// Typed [`I32RegIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` register index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit index into a closure activation's unboxed `bool` guard register slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct BoolRegIdx(
    /// Raw zero-based 16-bit `bool` register index.
    u16,
);

impl BoolRegIdx {
    /// Wraps a raw `u16` unboxed `bool` register index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based `bool` register index.
    ///
    /// # Returns
    /// Typed [`BoolRegIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` register index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit index into a closure activation's inline [`SmallF64Slot`] array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct SmallVecSlotIdx(
    /// Raw zero-based 16-bit small-vector slot index.
    u16,
);

impl SmallVecSlotIdx {
    /// Wraps a raw `u16` small-vector slot index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based small-vector slot index.
    ///
    /// # Returns
    /// Typed [`SmallVecSlotIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` slot index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Stack-allocated inline small `f64` vector slot (`k <= 8`), avoiding all `Rc<VecBox>` and
/// `Vec<RDouble>` heap allocations across inner timesteps (`len == 0` indicates spilled to `local_slots`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SmallF64Slot {
    /// Inline `f64` element lanes (`0..len`).
    pub lanes: [f64; MAX_SMALL_F64_VEC_LEN],
    /// Active inline lane count (`1..=8`, or `0` if spilled to `local_slots`).
    pub len: u8,
}

impl SmallF64Slot {
    /// Materializes this inline small vector into a boxed `RVal::dbl_vec`.
    ///
    /// # Returns
    /// `Some(RVal)` when `self.len > 0`, or `None` when spilled (`self.len == 0`).
    #[must_use]
    pub fn to_rval(&self) -> Option<RVal> {
        if self.len == 0 {
            return None;
        }
        let n = usize::from(self.len);
        let vec_d: Vec<RDouble> = self
            .lanes
            .get(..n)
            .unwrap_or(&[])
            .iter()
            .map(|&v| RDouble::from_raw_bits(v.to_bits()))
            .collect();
        Some(RVal::dbl_vec(vec_d))
    }
}

/// Unary scalar math intrinsic opcode executed directly on unboxed `f64` registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastMath1Op {
    /// Square root (`sqrt`).
    Sqrt,
    /// Magnitude (`abs`).
    Abs,
    /// Sine (`sin`).
    Sin,
    /// Cosine (`cos`).
    Cos,
    /// Natural exponential (`exp`).
    Exp,
    /// Natural logarithm (`log`).
    Log,
    /// Floor (`floor`).
    Floor,
    /// Ceiling (`ceiling`).
    Ceiling,
    /// Truncation toward zero (`trunc`).
    Trunc,
}

impl FastMath1Op {
    /// Parses a `base` unary math builtin name into [`FastMath1Op`].
    ///
    /// # Arguments
    /// * `name` - Candidate builtin symbol text.
    ///
    /// # Returns
    /// `Some(FastMath1Op)` for supported 1-argument math intrinsics, else `None`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "sqrt" => Some(Self::Sqrt),
            "abs" => Some(Self::Abs),
            "sin" => Some(Self::Sin),
            "cos" => Some(Self::Cos),
            "exp" => Some(Self::Exp),
            "log" => Some(Self::Log),
            "floor" => Some(Self::Floor),
            "ceiling" => Some(Self::Ceiling),
            "trunc" => Some(Self::Trunc),
            _ => None,
        }
    }

    /// Returns the canonical R `base` builtin name for this intrinsic.
    ///
    /// # Returns
    /// Static builtin name slice.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Sqrt => "sqrt",
            Self::Abs => "abs",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Exp => "exp",
            Self::Log => "log",
            Self::Floor => "floor",
            Self::Ceiling => "ceiling",
            Self::Trunc => "trunc",
        }
    }

    /// Evaluates this math intrinsic on an unboxed `f64`, preserving `NA_real_` (`1954` payload)
    /// and pushing `NAN_PRODUCED_WARNING` when a finite domain error produces `NaN` (`sqrt(-1)`, `log(-1)`).
    ///
    /// # Arguments
    /// * `val` - Input `f64` (whose raw bits may carry `RDouble::NA_BITS`).
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Resulting `f64` (preserving `RDouble::NA_BITS` when `val` is `NA_real_`).
    #[must_use]
    pub fn eval_f64(self, val: f64, warns: &mut Vec<&'static str>) -> f64 {
        if val.is_nan() {
            let rd = RDouble::from_raw_bits(val.to_bits());
            return if rd.is_na_real() {
                f64::from_bits(RDouble::NA.to_bits())
            } else {
                f64::from_bits(RDouble::NAN.to_bits())
            };
        }
        let res = match self {
            Self::Sqrt => val.sqrt(),
            Self::Abs => val.abs(),
            Self::Sin => val.sin(),
            Self::Cos => val.cos(),
            Self::Exp => val.exp(),
            Self::Log => val.ln(),
            Self::Floor => val.floor(),
            Self::Ceiling => val.ceil(),
            Self::Trunc => val.trunc(),
        };
        if res.is_nan() {
            warns.push(NAN_PRODUCED_WARNING);
            return f64::from_bits(RDouble::NAN.to_bits());
        }
        res
    }
}

/// Unboxed register binding metadata used to synchronize unboxed local variables into materialized
/// shadow `CallFrame` environments on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnboxedSlotSync {
    /// Local variable lives in an unboxed `f64` register.
    F64(
        /// Backing `f64` register index.
        F64RegIdx,
    ),
    /// Local variable lives in an unboxed `i32` register.
    I32(
        /// Backing `i32` register index.
        I32RegIdx,
    ),
    /// Local variable lives in an inline [`SmallF64Slot`].
    SmallVec(
        /// Backing small-vector slot index.
        SmallVecSlotIdx,
    ),
}

/// Static intraprocedural representation inferred for a closure's [`LocalSlotIdx`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotStaticRep {
    /// Dynamic [`RVal`] stored in `FastExecStack::local_slots`.
    Dynamic,
    /// Unattributed scalar `double` kept in a dedicated [`F64RegIdx`].
    UnboxedF64(
        /// Assigned `f64` register index.
        F64RegIdx,
    ),
    /// Unattributed scalar `integer` kept in a dedicated [`I32RegIdx`] (with `positive_1_based` guarantee).
    UnboxedI32 {
        /// Assigned `i32` register index.
        reg: I32RegIdx,
        /// `true` when statically proven `>= 1` (safe 1-based vector subscript).
        positive_1_based: bool,
    },
    /// Unattributed fixed-length `double` vector (`1 <= len <= 8`) kept in an inline [`SmallF64Slot`].
    FixedF64Vec {
        /// Exact invariant element count (`1..=8`).
        len: u16,
        /// Assigned inline [`SmallVecSlotIdx`].
        sv: SmallVecSlotIdx,
    },
}

impl SlotStaticRep {
    /// Returns the assigned [`SmallVecSlotIdx`] when `self` is [`Self::FixedF64Vec`], or `0` otherwise.
    ///
    /// # Returns
    /// Assigned [`SmallVecSlotIdx`].
    #[must_use]
    pub const fn small_vec_or_zero(self) -> SmallVecSlotIdx {
        match self {
            Self::FixedF64Vec { sv, .. } => sv,
            Self::Dynamic | Self::UnboxedF64(_) | Self::UnboxedI32 { .. } => {
                SmallVecSlotIdx::from_raw(0)
            }
        }
    }
}

/// Complete slot representation table produced by [`classify_closure_slots`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotStoragePlan {
    /// Representation per [`LocalSlotIdx`] (`0..slot_names.len()`).
    pub reps: Vec<SlotStaticRep>,
    /// Number of dedicated `f64` registers pre-allocated for `UnboxedF64` slots.
    pub reserved_f64_regs: u16,
    /// Number of dedicated `i32` registers pre-allocated for `UnboxedI32` slots.
    pub reserved_i32_regs: u16,
    /// Number of inline [`SmallF64Slot`] entries required per frame.
    pub small_vec_count: u16,
    /// Unmutated formal parameter indices (`0..param_count`).
    pub unmutated_formals: BTreeSet<LocalSlotIdx>,
    /// `(slot, UnboxedSlotSync)` pairs for shadow `CallFrame` materialization.
    pub sync_entries: Vec<(LocalSlotIdx, UnboxedSlotSync)>,
}

/// Raw candidate classification prior to fixed-point validation and register assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateRep {
    /// General `RVal` slot.
    Dynamic,
    /// Candidate unboxed `f64` scalar.
    F64Scalar,
    /// Candidate unboxed `i32` scalar (`positive_1_based` when `>= 1`).
    I32Scalar {
        /// Proven `>= 1`.
        positive_1_based: bool,
    },
    /// Candidate fixed-length `double` vector (`1..=8`).
    FixedF64Vec {
        /// Vector length.
        len: u16,
    },
}

/// Infers static unboxed scalar and small-vector slot representations for an eligible closure body.
///
/// # Arguments
/// * `body` - Validated closure body [`RVal`].
/// * `param_count` - Number of formal parameters (`0..=slot_names.len()`).
/// * `slot_names` - Ordered local slot names.
///
/// # Returns
/// Sound [`SlotStoragePlan`] preserving 100% R 4.x observable semantics.
#[must_use]
pub fn classify_closure_slots(
    body: &RVal,
    param_count: usize,
    slot_names: &[String],
) -> SlotStoragePlan {
    let n = slot_names.len();
    let mut def_init = BTreeSet::new();
    let mut disqualified = BTreeSet::new();
    for idx in 0..param_count.min(n) {
        disqualified.insert(idx);
    }
    check_definite_init(body, slot_names, &mut def_init, &mut disqualified);

    let mut cands = vec![CandidateRep::Dynamic; n];
    let mut assign_counts = vec![0_usize; n];
    seed_initial_candidates(
        body,
        slot_names,
        &disqualified,
        &mut cands,
        &mut assign_counts,
    );

    let mut unmutated_formals = BTreeSet::new();
    for p_idx in 0..param_count.min(n) {
        if assign_counts.get(p_idx).copied().unwrap_or(0) == 0 {
            unmutated_formals.insert(LocalSlotIdx::from_raw(u16::try_from(p_idx).unwrap_or(0)));
        }
    }

    loop {
        let prev = cands.clone();
        validate_candidates_in_expr(body, slot_names, &mut cands);
        if cands == prev {
            break;
        }
    }

    let mut reps = Vec::with_capacity(n);
    let mut f64_slot_count: u16 = 0;
    let mut int_slot_count: u16 = 0;
    let mut sv_count: u16 = 0;
    let mut sync_entries = Vec::new();
    for (idx, cand) in cands.into_iter().enumerate() {
        let slot = LocalSlotIdx::from_raw(u16::try_from(idx).unwrap_or(0));
        match cand {
            CandidateRep::Dynamic => reps.push(SlotStaticRep::Dynamic),
            CandidateRep::F64Scalar => {
                let reg = F64RegIdx::from_raw(f64_slot_count);
                f64_slot_count = f64_slot_count.saturating_add(1);
                reps.push(SlotStaticRep::UnboxedF64(reg));
                sync_entries.push((slot, UnboxedSlotSync::F64(reg)));
            }
            CandidateRep::I32Scalar { positive_1_based } => {
                let reg = I32RegIdx::from_raw(int_slot_count);
                int_slot_count = int_slot_count.saturating_add(1);
                reps.push(SlotStaticRep::UnboxedI32 {
                    reg,
                    positive_1_based,
                });
                sync_entries.push((slot, UnboxedSlotSync::I32(reg)));
            }
            CandidateRep::FixedF64Vec { len } => {
                let sv = SmallVecSlotIdx::from_raw(sv_count);
                sv_count = sv_count.saturating_add(1);
                reps.push(SlotStaticRep::FixedF64Vec { len, sv });
                sync_entries.push((slot, UnboxedSlotSync::SmallVec(sv)));
            }
        }
    }
    SlotStoragePlan {
        reps,
        reserved_f64_regs: f64_slot_count,
        reserved_i32_regs: int_slot_count,
        small_vec_count: sv_count,
        unmutated_formals,
        sync_entries,
    }
}

/// Resolves `name` to its 0-based index in `slot_names`.
///
/// # Arguments
/// * `slot_names` - Ordered local slot names.
/// * `name` - Variable identifier.
///
/// # Returns
/// `Some(index)` when present.
fn find_slot_index(slot_names: &[String], name: &str) -> Option<usize> {
    slot_names.iter().position(|s| s == name)
}

/// Extracts a symbol slice from `val` when `val` is [`RVal::Symbol`], else `""`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Symbol slice or `""`.
const fn sym_text(val: &RVal) -> &str {
    if let RVal::Symbol(s) = val {
        s.as_str()
    } else {
        ""
    }
}

/// Writes `val` at `idx` inside `slice` when `idx < slice.len()`.
///
/// # Arguments
/// * `slice` - Mutable destination slice.
/// * `idx` - Zero-based element index.
/// * `val` - Value to store.
pub fn set_slice_at<T>(slice: &mut [T], idx: usize, val: T) {
    let _ = slice.get_mut(idx).map(|cell| *cell = val);
}

/// Strips balanced single-argument `(` call wrappers around `expr`.
///
/// # Arguments
/// * `expr` - Input AST expression.
///
/// # Returns
/// Innermost unwrapped [`RVal`].
#[must_use]
pub fn unwrap_parens(mut expr: &RVal) -> &RVal {
    while let RVal::Call(lc) = expr
        && sym_text(&lc.head) == "("
        && let [(None, inner)] = lc.args.as_slice()
    {
        expr = inner;
    }
    expr
}

/// Walks `expr` disqualifying any local variable read before definite local initialization.
///
/// # Arguments
/// * `expr` - Current AST expression.
/// * `slot_names` - Ordered local slot names.
/// * `init` - Set of slot indices definitely initialized at this program point.
/// * `disq` - Accumulated set of disqualified slot indices.
fn check_definite_init(
    expr: &RVal,
    slot_names: &[String],
    init: &mut BTreeSet<usize>,
    disq: &mut BTreeSet<usize>,
) {
    match expr {
        RVal::Symbol(s) => {
            if let Some(idx) = find_slot_index(slot_names, s)
                && !init.contains(&idx)
            {
                disq.insert(idx);
            }
        }
        RVal::Call(lc) => check_definite_init_call(lc, slot_names, init, disq),
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {}
    }
}

/// Helper checking definite initialization across a [`LangCall`].
///
/// # Arguments
/// * `lc` - Call node.
/// * `slot_names` - Ordered local slot names.
/// * `init` - Definitely initialized slot indices.
/// * `disq` - Disqualified slot indices.
fn check_definite_init_call(
    lc: &LangCall,
    slot_names: &[String],
    init: &mut BTreeSet<usize>,
    disq: &mut BTreeSet<usize>,
) {
    let head = sym_text(&lc.head);
    match head {
        "<-" | ":=" | "=" => {
            let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
            if let RVal::Symbol(vname) = lhs {
                check_definite_init(rhs, slot_names, init, disq);
                let _ = find_slot_index(slot_names, vname).map(|idx| init.insert(idx));
            } else {
                check_definite_init(lhs, slot_names, init, disq);
                check_definite_init(rhs, slot_names, init, disq);
            }
        }
        "if" => {
            let c_e = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            let t_e = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
            check_definite_init(c_e, slot_names, init, disq);
            let mut t_init = init.clone();
            check_definite_init(t_e, slot_names, &mut t_init, disq);
            if let Some((_, e_e)) = lc.args.get(2) {
                let mut e_init = init.clone();
                check_definite_init(e_e, slot_names, &mut e_init, disq);
                *init = t_init.intersection(&e_init).copied().collect();
            }
        }
        "for" => {
            let v_e = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            let s_e = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
            let b_e = lc.args.get(2).map_or(&RVal::Null, |(_, v)| v);
            check_definite_init(s_e, slot_names, init, disq);
            let mut b_init = init.clone();
            let _ = find_slot_index(slot_names, sym_text(v_e)).map(|idx| b_init.insert(idx));
            check_definite_init(b_e, slot_names, &mut b_init, disq);
        }
        "while" | "repeat" => {
            let mut l_init = init.clone();
            for (_, a) in &lc.args {
                check_definite_init(a, slot_names, &mut l_init, disq);
            }
        }
        _ => {
            for (_, a) in &lc.args {
                check_definite_init(a, slot_names, init, disq);
            }
        }
    }
}

/// Extracts an unattributed scalar `RDouble` from `expr` when `expr` is a literal double scalar.
///
/// # Arguments
/// * `expr` - Candidate literal [`RVal`].
///
/// # Returns
/// `Some(RDouble)` when `expr` is a length-1 unattributed `Double`.
#[must_use]
pub fn literal_scalar_f64(expr: &RVal) -> Option<RDouble> {
    let RVal::Atomic(vb) = expr else {
        return None;
    };
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Double(v) = &vb.storage else {
        return None;
    };
    let [only] = v.as_slice() else {
        return None;
    };
    Some(*only)
}

/// Extracts an unattributed finite scalar `i32` from `expr` when `expr` is a literal integer scalar.
///
/// # Arguments
/// * `expr` - Candidate literal [`RVal`].
///
/// # Returns
/// `Some(i32)` when `expr` is a length-1 unattributed finite `Integer`.
#[must_use]
pub fn literal_finite_i32(expr: &RVal) -> Option<i32> {
    let RVal::Atomic(vb) = expr else {
        return None;
    };
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Integer(v) = &vb.storage else {
        return None;
    };
    let [only] = v.as_slice() else {
        return None;
    };
    only.to_finite_i32()
}

/// Seeds initial optimistic `CandidateRep` classifications from assignments and `for` headers.
///
/// # Arguments
/// * `expr` - Closure body expression.
/// * `slot_names` - Ordered local slot names.
/// * `disq` - Pre-disqualified slot indices.
/// * `cands` - Mutable candidate representation array.
/// * `assign_counts` - Accumulated explicit `<-` / `[<-` mutation count per slot.
fn seed_initial_candidates(
    expr: &RVal,
    slot_names: &[String],
    disq: &BTreeSet<usize>,
    cands: &mut [CandidateRep],
    assign_counts: &mut [usize],
) {
    let mut for_vars = BTreeSet::new();
    collect_seed_facts(expr, slot_names, disq, cands, assign_counts, &mut for_vars);
    // Disqualify any `for` variable that is ALSO mutated via `<-` or `[<-`.
    for idx in for_vars {
        if assign_counts.get(idx).copied().unwrap_or(0) > 0 {
            set_slice_at(cands, idx, CandidateRep::Dynamic);
        }
    }
}

/// Recursively collects initial candidate shapes (`c(...)` lengths, `for (k in a:b)`, scalar `<-`).
///
/// # Arguments
/// * `expr` - Current AST node.
/// * `slot_names` - Ordered local slot names.
/// * `disq` - Disqualified slot indices.
/// * `cands` - Candidate slot representations.
/// * `assign_counts` - Count of explicit `<-` / `[<-` mutations per slot.
/// * `for_vars` - Slot indices bound as `for` induction variables.
fn collect_seed_facts(
    expr: &RVal,
    slot_names: &[String],
    disq: &BTreeSet<usize>,
    cands: &mut [CandidateRep],
    assign_counts: &mut [usize],
    for_vars: &mut BTreeSet<usize>,
) {
    let RVal::Call(lc) = expr else {
        return;
    };
    let head = sym_text(&lc.head);
    if matches!(head, "<-" | ":=" | "=") {
        let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let RVal::Symbol(vname) = lhs
            && let Some(idx) = find_slot_index(slot_names, vname)
        {
            let _ = assign_counts
                .get_mut(idx)
                .map(|cnt| *cnt = cnt.saturating_add(1));
            if !disq.contains(&idx) {
                seed_var_assignment(idx, rhs, cands);
            }
        } else if let RVal::Call(sub_lc) = lhs
            && let Some((_, RVal::Symbol(vname))) = sub_lc.args.first()
            && let Some(idx) = find_slot_index(slot_names, vname)
        {
            let _ = assign_counts
                .get_mut(idx)
                .map(|cnt| *cnt = cnt.saturating_add(1));
        }
    } else if head == "for" {
        let v_e = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let s_e = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let Some(idx) = find_slot_index(slot_names, sym_text(v_e)) {
            for_vars.insert(idx);
            if !disq.contains(&idx)
                && let RVal::Call(seq_lc) = s_e
                && sym_text(&seq_lc.head) == ":"
            {
                set_slice_at(
                    cands,
                    idx,
                    CandidateRep::I32Scalar {
                        positive_1_based: true,
                    },
                );
            }
        }
    }
    for (_, a) in &lc.args {
        collect_seed_facts(a, slot_names, disq, cands, assign_counts, for_vars);
    }
}

/// Updates initial candidate slot `idx` from an explicit `var <- rhs` assignment.
///
/// # Arguments
/// * `idx` - Target local slot index.
/// * `rhs` - Assigned RHS expression.
/// * `cands` - Candidate slot representations.
fn seed_var_assignment(idx: usize, rhs: &RVal, cands: &mut [CandidateRep]) {
    if let RVal::Call(c_lc) = rhs
        && sym_text(&c_lc.head) == "c"
        && !c_lc.args.is_empty()
        && c_lc.args.len() <= MAX_SMALL_F64_VEC_LEN
        && c_lc.args.iter().all(|(t, _)| t.is_none())
    {
        let k = u16::try_from(c_lc.args.len()).unwrap_or(1);
        let cur = cands.get(idx).copied().unwrap_or(CandidateRep::Dynamic);
        let next = match cur {
            CandidateRep::Dynamic => CandidateRep::FixedF64Vec { len: k },
            CandidateRep::FixedF64Vec { len } if len == k => CandidateRep::FixedF64Vec { len },
            CandidateRep::FixedF64Vec { .. }
            | CandidateRep::F64Scalar
            | CandidateRep::I32Scalar { .. } => CandidateRep::Dynamic,
        };
        set_slice_at(cands, idx, next);
        return;
    }
    if matches!(cands.get(idx), Some(CandidateRep::Dynamic)) {
        let next =
            literal_finite_i32(rhs).map_or(CandidateRep::F64Scalar, |v| CandidateRep::I32Scalar {
                positive_1_based: v >= 1,
            });
        set_slice_at(cands, idx, next);
    }
}

/// Validates every assignment, subassignment, and `for`-range bound across `expr`, demoting any
/// candidate slot whose invariants do not hold across all control-flow paths.
///
/// # Arguments
/// * `expr` - AST expression to validate.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Mutable candidate representations.
fn validate_candidates_in_expr(expr: &RVal, slot_names: &[String], cands: &mut [CandidateRep]) {
    let RVal::Call(lc) = expr else {
        return;
    };
    let head = sym_text(&lc.head);
    if matches!(head, "<-" | ":=" | "=") {
        let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        validate_assignment_node(lhs, rhs, slot_names, cands);
    } else if head == "for" {
        let v_e = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let s_e = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let Some(idx) = find_slot_index(slot_names, sym_text(v_e))
            && matches!(cands.get(idx), Some(CandidateRep::I32Scalar { .. }))
        {
            let next = if let RVal::Call(seq_lc) = s_e
                && sym_text(&seq_lc.head) == ":"
                && let [(None, a0), (None, a1)] = seq_lc.args.as_slice()
                && let (Some(p0), Some(p1)) = (
                    infer_i32_expr_pos(a0, slot_names, cands),
                    infer_i32_expr_pos(a1, slot_names, cands),
                ) {
                CandidateRep::I32Scalar {
                    positive_1_based: p0 && p1,
                }
            } else {
                CandidateRep::Dynamic
            };
            set_slice_at(cands, idx, next);
        }
    }
    for (_, a) in &lc.args {
        validate_candidates_in_expr(a, slot_names, cands);
    }
}

/// Validates a single `lhs <- rhs` variable assignment or `var[idx] <- rhs` subassignment.
///
/// # Arguments
/// * `lhs` - Assignment target expression.
/// * `rhs` - Assignment value expression.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Mutable candidate representations.
fn validate_assignment_node(
    lhs: &RVal,
    rhs: &RVal,
    slot_names: &[String],
    cands: &mut [CandidateRep],
) {
    if let RVal::Symbol(vname) = lhs {
        let Some(idx) = find_slot_index(slot_names, vname) else {
            return;
        };
        let cur = cands.get(idx).copied().unwrap_or(CandidateRep::Dynamic);
        let next = match cur {
            CandidateRep::Dynamic => CandidateRep::Dynamic,
            CandidateRep::F64Scalar => {
                if is_valid_f64_scalar_expr(rhs, slot_names, cands) {
                    CandidateRep::F64Scalar
                } else {
                    CandidateRep::Dynamic
                }
            }
            CandidateRep::I32Scalar { positive_1_based } => {
                infer_i32_expr_pos(rhs, slot_names, cands).map_or(CandidateRep::Dynamic, |pos| {
                    CandidateRep::I32Scalar {
                        positive_1_based: positive_1_based && pos,
                    }
                })
            }
            CandidateRep::FixedF64Vec { len } => {
                if is_valid_fixed_vec_rhs(rhs, len, slot_names, cands) {
                    CandidateRep::FixedF64Vec { len }
                } else {
                    CandidateRep::Dynamic
                }
            }
        };
        set_slice_at(cands, idx, next);
        return;
    }

    if let RVal::Call(sub_lc) = lhs
        && let Some((_, RVal::Symbol(vname))) = sub_lc.args.first()
        && let Some(idx) = find_slot_index(slot_names, vname)
    {
        let cur = cands.get(idx).copied().unwrap_or(CandidateRep::Dynamic);
        if let CandidateRep::FixedF64Vec { len } = cur {
            let sub_ok = if sym_text(&sub_lc.head) == "["
                && let [(None, _), (None, ie)] = sub_lc.args.as_slice()
            {
                infer_i32_expr_bounded(ie, len, slot_names, cands)
                    && is_valid_f64_scalar_expr(rhs, slot_names, cands)
            } else {
                false
            };
            if !sub_ok {
                set_slice_at(cands, idx, CandidateRep::Dynamic);
            }
        } else {
            set_slice_at(cands, idx, CandidateRep::Dynamic);
        }
    }
}

/// Checks whether `expr` is a pure unboxed `i32` scalar expression and returns `Some(is_positive_1_based)`.
///
/// # Arguments
/// * `expr` - Candidate integer expression.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Current candidate representations.
///
/// # Returns
/// `Some(true)` if proven `>= 1`, `Some(false)` if general `i32`, or `None` if not an `i32` scalar.
fn infer_i32_expr_pos(expr: &RVal, slot_names: &[String], cands: &[CandidateRep]) -> Option<bool> {
    let expr = unwrap_parens(expr);
    if let Some(lit) = literal_finite_i32(expr) {
        return Some(lit >= 1);
    }
    if let RVal::Symbol(s) = expr {
        let idx = find_slot_index(slot_names, s)?;
        return match cands.get(idx).copied().unwrap_or(CandidateRep::Dynamic) {
            CandidateRep::I32Scalar { positive_1_based } => Some(positive_1_based),
            CandidateRep::Dynamic | CandidateRep::F64Scalar | CandidateRep::FixedF64Vec { .. } => {
                None
            }
        };
    }
    let RVal::Call(lc) = expr else {
        return None;
    };
    let head = sym_text(&lc.head);
    if matches!(head, "+" | "-")
        && let [(None, a0), (None, a1)] = lc.args.as_slice()
    {
        if let Some(imm) = literal_finite_i32(a1) {
            let base_pos = infer_i32_expr_pos(a0, slot_names, cands)?;
            let eff_imm = if head == "+" {
                imm
            } else {
                imm.saturating_neg()
            };
            return Some(base_pos && eff_imm >= 0);
        }
        if head == "+"
            && let Some(imm) = literal_finite_i32(a0)
        {
            let base_pos = infer_i32_expr_pos(a1, slot_names, cands)?;
            return Some(base_pos && imm >= 0);
        }
    }
    None
}

/// Checks whether `expr` is an `i32` scalar proven in `1..=max_len` (or positive induction variable
/// bounded by `max_len`) so `[<-` cannot grow the target vector's length.
///
/// # Arguments
/// * `expr` - Subscript expression.
/// * `max_len` - Fixed vector length (`1..=8`).
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Current candidate representations.
///
/// # Returns
/// `true` when `expr` is an `i32` expression with `positive_1_based` guarantee and literal bound `<= max_len`.
fn infer_i32_expr_bounded(
    expr: &RVal,
    max_len: u16,
    slot_names: &[String],
    cands: &[CandidateRep],
) -> bool {
    if let Some(lit) = literal_finite_i32(expr) {
        return lit >= 1 && lit <= i32::from(max_len);
    }
    infer_i32_expr_pos(expr, slot_names, cands) == Some(true)
}

/// Checks whether `expr` is statically guaranteed to produce an unattributed scalar `double`.
///
/// # Arguments
/// * `expr` - Candidate scalar `double` expression.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Current candidate representations.
///
/// # Returns
/// `true` when `expr` can be lowered directly to an [`F64RegIdx`].
fn is_valid_f64_scalar_expr(expr: &RVal, slot_names: &[String], cands: &[CandidateRep]) -> bool {
    let expr = unwrap_parens(expr);
    if literal_scalar_f64(expr).is_some() {
        return true;
    }
    if let RVal::Symbol(s) = expr {
        return find_slot_index(slot_names, s)
            .and_then(|i| cands.get(i))
            .is_some_and(|c| matches!(c, CandidateRep::F64Scalar));
    }
    let RVal::Call(lc) = expr else {
        return false;
    };
    let head = sym_text(&lc.head);
    if matches!(head, "+" | "-")
        && let [(None, inner)] = lc.args.as_slice()
    {
        return is_valid_f64_scalar_expr(inner, slot_names, cands);
    }
    if FastArithKind::from_op_str(head).is_some()
        && let [(None, a0), (None, a1)] = lc.args.as_slice()
    {
        return is_valid_f64_scalar_expr(a0, slot_names, cands)
            && is_valid_f64_scalar_expr(a1, slot_names, cands);
    }
    if FastMath1Op::from_name(head).is_some()
        && let [(None, a0)] = lc.args.as_slice()
    {
        return is_valid_f64_scalar_expr(a0, slot_names, cands);
    }
    if head == "["
        && let [(None, RVal::Symbol(vname)), (None, idx_e)] = lc.args.as_slice()
        && let Some(v_idx) = find_slot_index(slot_names, vname)
        && matches!(cands.get(v_idx), Some(CandidateRep::FixedF64Vec { .. }))
    {
        return infer_i32_expr_pos(idx_e, slot_names, cands) == Some(true);
    }
    false
}

/// Checks whether `rhs` preserves a `FixedF64Vec { len }` invariant (`c(e1..ek)` or `x +/- alpha * y`).
///
/// Runtime execution ops (`VecGetF64ByI32`, `VecSetF64ByI32InPlace`, `SmallF64AxpyLocal`) also
/// verify unattributed `Double` slices and bounds at runtime, falling back cleanly if a dynamic
/// deoptimization ever replaces the slot with an object or resized vector.
///
/// # Arguments
/// * `rhs` - Assigned RHS expression.
/// * `len` - Expected vector length (`1..=8`).
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Current candidate representations.
///
/// # Returns
/// `true` when `rhs` matches `c(e1..ek)` or small-vector `AXPY` (`x +/- alpha * y`).
fn is_valid_fixed_vec_rhs(
    rhs: &RVal,
    len: u16,
    slot_names: &[String],
    cands: &[CandidateRep],
) -> bool {
    let RVal::Call(lc) = rhs else {
        return false;
    };
    let head = sym_text(&lc.head);
    if head == "c"
        && lc.args.len() == usize::from(len)
        && lc
            .args
            .iter()
            .all(|(t, a)| t.is_none() && is_valid_f64_scalar_expr(a, slot_names, cands))
    {
        return true;
    }
    match_small_axpy_pattern(rhs, len, slot_names, cands).is_some()
}

/// Matched small-vector `AXPY` structure `x_slot +/- alpha_expr * y_slot`.
#[derive(Debug, Clone)]
pub struct SmallAxpyMatch<'a> {
    /// Base vector slot `x` (`x + ...` or `x - ...`).
    pub x_slot: LocalSlotIdx,
    /// Scalar multiplier expression `alpha`.
    pub alpha_expr: &'a RVal,
    /// Scaled vector slot `y`.
    pub y_slot: LocalSlotIdx,
    /// `true` for `x - alpha * y`, `false` for `x + alpha * y`.
    pub negate_term: bool,
}

/// Recognizes `x + alpha * y`, `x - alpha * y`, or `alpha * y + x` on fixed-length `double` slots.
///
/// # Arguments
/// * `rhs` - Candidate RHS expression.
/// * `slot_names` - Ordered local slot names.
/// * `is_fixed_vec` - Predicate testing whether a slot index has `FixedF64Vec { len }`.
///
/// # Returns
/// `Some(SmallAxpyMatch)` when matched.
fn match_small_axpy_with<'a>(
    rhs: &'a RVal,
    slot_names: &[String],
    is_fixed_vec: &dyn Fn(usize) -> bool,
) -> Option<SmallAxpyMatch<'a>> {
    let RVal::Call(lc) = rhs else {
        return None;
    };
    let head = sym_text(&lc.head);
    if !matches!(head, "+" | "-") {
        return None;
    }
    let [(None, a0), (None, a1)] = lc.args.as_slice() else {
        return None;
    };
    let negate_term = head == "-";

    if let RVal::Symbol(x_nm) = a0
        && let Some(x_idx) = find_slot_index(slot_names, x_nm)
        && is_fixed_vec(x_idx)
        && let Some((alpha_expr, y_idx)) = extract_scalar_times_vec(a1, slot_names, is_fixed_vec)
    {
        return Some(SmallAxpyMatch {
            x_slot: LocalSlotIdx::from_raw(u16::try_from(x_idx).unwrap_or(0)),
            alpha_expr,
            y_slot: LocalSlotIdx::from_raw(u16::try_from(y_idx).unwrap_or(0)),
            negate_term,
        });
    }
    if !negate_term
        && let RVal::Symbol(x_nm) = a1
        && let Some(x_idx) = find_slot_index(slot_names, x_nm)
        && is_fixed_vec(x_idx)
        && let Some((alpha_expr, y_idx)) = extract_scalar_times_vec(a0, slot_names, is_fixed_vec)
    {
        return Some(SmallAxpyMatch {
            x_slot: LocalSlotIdx::from_raw(u16::try_from(x_idx).unwrap_or(0)),
            alpha_expr,
            y_slot: LocalSlotIdx::from_raw(u16::try_from(y_idx).unwrap_or(0)),
            negate_term: false,
        });
    }
    None
}

/// Matches `alpha * y` or `y * alpha` where `y` satisfies `is_fixed_vec` and `alpha` is not a `FixedF64Vec`.
///
/// # Arguments
/// * `mul_expr` - Candidate `*` call expression.
/// * `slot_names` - Ordered local slot names.
/// * `is_fixed_vec` - Predicate testing whether a slot index is a `FixedF64Vec` of matching length.
///
/// # Returns
/// `Some((alpha_expr, y_slot_idx))` when matched.
fn extract_scalar_times_vec<'a>(
    mul_expr: &'a RVal,
    slot_names: &[String],
    is_fixed_vec: &dyn Fn(usize) -> bool,
) -> Option<(&'a RVal, usize)> {
    let RVal::Call(mul_lc) = mul_expr else {
        return None;
    };
    if sym_text(&mul_lc.head) != "*" {
        return None;
    }
    let [(None, m0), (None, m1)] = mul_lc.args.as_slice() else {
        return None;
    };
    if let RVal::Symbol(y_nm) = m1
        && let Some(y_idx) = find_slot_index(slot_names, y_nm)
        && is_fixed_vec(y_idx)
        && !matches!(m0, RVal::Symbol(s) if find_slot_index(slot_names, s).is_some_and(is_fixed_vec))
    {
        return Some((m0, y_idx));
    }
    if let RVal::Symbol(y_nm) = m0
        && let Some(y_idx) = find_slot_index(slot_names, y_nm)
        && is_fixed_vec(y_idx)
        && !matches!(m1, RVal::Symbol(s) if find_slot_index(slot_names, s).is_some_and(is_fixed_vec))
    {
        return Some((m1, y_idx));
    }
    None
}

/// Internal candidate-phase wrapper around [`match_small_axpy_with`].
///
/// # Arguments
/// * `rhs` - Candidate RHS expression.
/// * `len` - Expected vector length.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Candidate representations.
///
/// # Returns
/// `Some(SmallAxpyMatch)` when matched.
fn match_small_axpy_pattern<'a>(
    rhs: &'a RVal,
    len: u16,
    slot_names: &[String],
    cands: &[CandidateRep],
) -> Option<SmallAxpyMatch<'a>> {
    match_small_axpy_with(
        rhs,
        slot_names,
        &|idx| matches!(cands.get(idx), Some(CandidateRep::FixedF64Vec { len: l }) if *l == len),
    )
}

/// Public lowering-phase matcher for `x +/- alpha * y` on proven `SlotStaticRep::FixedF64Vec` slots.
///
/// # Arguments
/// * `rhs` - Candidate RHS expression.
/// * `len` - Expected vector length (`1..=8`).
/// * `slot_names` - Ordered local slot names.
/// * `reps` - Finalized [`SlotStaticRep`] slice.
///
/// # Returns
/// `Some(SmallAxpyMatch)` when `rhs` is an eligible small-vector `AXPY` expression.
#[must_use]
pub fn match_small_axpy_reps<'a>(
    rhs: &'a RVal,
    len: u16,
    slot_names: &[String],
    reps: &[SlotStaticRep],
) -> Option<SmallAxpyMatch<'a>> {
    match_small_axpy_with(
        rhs,
        slot_names,
        &|idx| matches!(reps.get(idx), Some(SlotStaticRep::FixedF64Vec { len: l, .. }) if *l == len),
    )
}

/// Reads 1-based element `idx_1` directly from an inline [`SmallF64Slot`] (`None` if spilled or `idx_1 <= 0`).
///
/// # Arguments
/// * `sv_slot` - Inline [`SmallF64Slot`].
/// * `idx_1` - 1-based R integer index (`i32::MIN` == `NA_integer_`, or `>= 1`).
///
/// # Returns
/// `Some(f64)` (`NA_real_` if `NA` or `idx_1 > len`), or `None` if spilled (`len == 0`) or `idx_1 <= 0`.
#[must_use]
pub fn read_inline_small_vec_f64(sv_slot: &SmallF64Slot, idx_1: i32) -> Option<f64> {
    if sv_slot.len == 0 {
        return None;
    }
    if idx_1 == i32::MIN {
        return Some(f64::from_bits(RDouble::NA.to_bits()));
    }
    if idx_1 <= 0 {
        return None;
    }
    let z = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    let active = usize::from(sv_slot.len);
    if z < active {
        sv_slot.lanes.get(z).copied()
    } else {
        Some(f64::from_bits(RDouble::NA.to_bits()))
    }
}

/// Writes `val` at 1-based `idx_1` (`1..=len`) of an inline [`SmallF64Slot`] (`false` if spilled or OOB).
///
/// # Arguments
/// * `sv_slot` - Mutable inline [`SmallF64Slot`].
/// * `idx_1` - 1-based R integer index.
/// * `val` - Replacement `f64` value.
///
/// # Returns
/// `true` when updated inline, `false` when spilled or out of bounds.
pub fn write_inline_small_vec_f64(sv_slot: &mut SmallF64Slot, idx_1: i32, val: f64) -> bool {
    if sv_slot.len == 0 || idx_1 <= 0 {
        return false;
    }
    let z = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    if z >= usize::from(sv_slot.len) {
        return false;
    }
    set_slice_at(&mut sv_slot.lanes, z, val);
    true
}

/// Executes `dst_sv <- x_sv +/- alpha * y_sv` directly on inline [`SmallF64Slot`] entries in L1 cache.
///
/// # Arguments
/// * `sv_slice` - Active frame slice of [`SmallF64Slot`]s.
/// * `dst_sv` - Destination [`SmallVecSlotIdx`].
/// * `x_sv` - Base vector [`SmallVecSlotIdx`].
/// * `alpha` - Scalar multiplier (`f64`).
/// * `y_sv` - Scaled vector [`SmallVecSlotIdx`].
/// * `negate_term` - `true` for `x - alpha * y`, `false` for `x + alpha * y`.
///
/// # Returns
/// `true` when both `x_sv` and `y_sv` are active (`len > 0`) and equal-length, else `false`.
pub fn exec_inline_small_axpy(
    sv_slice: &mut [SmallF64Slot],
    dst_sv: SmallVecSlotIdx,
    x_sv: SmallVecSlotIdx,
    alpha: f64,
    y_sv: SmallVecSlotIdx,
    negate_term: bool,
) -> bool {
    let Some(&x) = sv_slice.get(x_sv.index()) else {
        return false;
    };
    let Some(&y) = sv_slice.get(y_sv.index()) else {
        return false;
    };
    if x.len == 0 || x.len != y.len {
        return false;
    }
    let Some(dst) = sv_slice.get_mut(dst_sv.index()) else {
        return false;
    };
    let eff_alpha = if negate_term {
        eval_unboxed_f64_neg(alpha)
    } else {
        alpha
    };
    if x.len == 3 {
        let [x0, x1, x2, ..] = x.lanes;
        let [y0, y1, y2, ..] = y.lanes;
        let [d0, d1, d2, ..] = &mut dst.lanes;
        if [eff_alpha, x0, x1, x2, y0, y1, y2]
            .into_iter()
            .any(f64::is_nan)
        {
            *d0 = eval_unboxed_f64_fma(eff_alpha, y0, x0);
            *d1 = eval_unboxed_f64_fma(eff_alpha, y1, x1);
            *d2 = eval_unboxed_f64_fma(eff_alpha, y2, x2);
        } else {
            *d0 = fast_contract_fma_f64(eff_alpha, y0, x0);
            *d1 = fast_contract_fma_f64(eff_alpha, y1, x1);
            *d2 = fast_contract_fma_f64(eff_alpha, y2, x2);
        }
    } else {
        for i in 0..usize::from(x.len) {
            let xv = x.lanes.get(i).copied().unwrap_or(0.0);
            let yv = y.lanes.get(i).copied().unwrap_or(0.0);
            set_slice_at(&mut dst.lanes, i, eval_unboxed_f64_fma(eff_alpha, yv, xv));
        }
    }
    dst.len = x.len;
    true
}

/// Normalizes any fresh IEEE-754 `NaN` produced from non-`NaN` operands to [`CANONICAL_NAN_BITS`].
///
/// Prevents non-deterministic WebAssembly or x86 `NaN` sign bits and payloads (`0.0 * Inf`, `Inf - Inf`,
/// `0.0 / 0.0`) from colliding with `NA_real_` (`1954`).
///
/// # Arguments
/// * `raw` - Raw IEEE-754 `f64` result from non-`NaN` inputs.
///
/// # Returns
/// `raw` unchanged when non-`NaN`, or canonical quiet `NaN` when `raw.is_nan()`.
#[inline]
#[must_use]
pub const fn canonicalize_fresh_nan_f64(raw: f64) -> f64 {
    if raw.is_nan() {
        f64::from_bits(CANONICAL_NAN_BITS)
    } else {
        raw
    }
}

/// Evaluates an unboxed scalar `f64` binary arithmetic operation preserving `NA_real_` (`1954`)
/// precedence and `NAN_PRODUCED_WARNING` diagnostics.
///
/// # Arguments
/// * `kind` - Arithmetic operator kind.
/// * `a` - Left `f64` operand.
/// * `b` - Right `f64` operand.
/// * `warns` - Mutable warning accumulator.
///
/// # Returns
/// Resulting `f64`.
#[must_use]
pub fn eval_unboxed_f64_arith(
    kind: FastArithKind,
    a: f64,
    b: f64,
    warns: &mut Vec<&'static str>,
) -> f64 {
    if !(a.is_nan() | b.is_nan()) {
        match kind {
            FastArithKind::Add => return canonicalize_fresh_nan_f64(a + b),
            FastArithKind::Sub => return canonicalize_fresh_nan_f64(a - b),
            FastArithKind::Mul => return canonicalize_fresh_nan_f64(a * b),
            FastArithKind::Div => return canonicalize_fresh_nan_f64(a / b),
            FastArithKind::Pow => return f64::from_bits(rook_rt_f64_pow(a.to_bits(), b.to_bits())),
            FastArithKind::Mod => {
                let res = RDouble::from_raw_bits(rook_rt_f64_mod(a.to_bits(), b.to_bits()));
                if res.is_nan_not_na() {
                    warns.push(NAN_PRODUCED_WARNING);
                }
                return f64::from_bits(res.to_bits());
            }
            FastArithKind::IntDiv => {
                let res = RDouble::from_raw_bits(rook_rt_f64_idiv(a.to_bits(), b.to_bits()));
                if res.is_nan_not_na() {
                    warns.push(NAN_PRODUCED_WARNING);
                }
                return f64::from_bits(res.to_bits());
            }
        }
    }
    let ra = RDouble::from_raw_bits(a.to_bits());
    let rb = RDouble::from_raw_bits(b.to_bits());
    let out = match kind {
        FastArithKind::Add => ra.r_add(rb),
        FastArithKind::Sub => ra.r_sub(rb),
        FastArithKind::Mul => ra.r_mul(rb),
        FastArithKind::Div => ra.r_div(rb),
        FastArithKind::Pow => RDouble::from_raw_bits(rook_rt_f64_pow(a.to_bits(), b.to_bits())),
        FastArithKind::Mod => RDouble::from_raw_bits(rook_rt_f64_mod(a.to_bits(), b.to_bits())),
        FastArithKind::IntDiv => RDouble::from_raw_bits(rook_rt_f64_idiv(a.to_bits(), b.to_bits())),
    };
    f64::from_bits(out.to_bits())
}

/// Evaluates unboxed scalar fused multiply-add (`a * b + c`) preserving `NA_real_` (`1954`) payload.
///
/// # Arguments
/// * `a` - First multiplicative `f64`.
/// * `b` - Second multiplicative `f64`.
/// * `c` - Additive `f64`.
///
/// # Returns
/// Resulting `f64`.
#[must_use]
pub fn eval_unboxed_f64_fma(a: f64, b: f64, c: f64) -> f64 {
    if !(a.is_nan() | b.is_nan() | c.is_nan()) {
        return canonicalize_fresh_nan_f64(fast_contract_fma_f64(a, b, c));
    }
    let prod = RDouble::from_raw_bits(a.to_bits()).r_mul(RDouble::from_raw_bits(b.to_bits()));
    f64::from_bits(prod.r_add(RDouble::from_raw_bits(c.to_bits())).to_bits())
}

/// Evaluates unboxed scalar subtraction (`a - b`) preserving `NA_real_` (`1954`) precedence.
///
/// # Arguments
/// * `a` - Left `f64` operand.
/// * `b` - Right `f64` operand.
///
/// # Returns
/// Resulting `f64`.
#[must_use]
pub fn eval_unboxed_f64_sub(a: f64, b: f64) -> f64 {
    if !(a.is_nan() | b.is_nan()) {
        return canonicalize_fresh_nan_f64(a - b);
    }
    f64::from_bits(
        RDouble::from_raw_bits(a.to_bits())
            .r_sub(RDouble::from_raw_bits(b.to_bits()))
            .to_bits(),
    )
}

/// Evaluates `a * a + b * b + c * c + eps` preserving `NA_real_` (`1954`) precedence with zero
/// heap allocations.
///
/// # Arguments
/// * `va` - First coordinate `f64`.
/// * `vb` - Second coordinate `f64`.
/// * `vc` - Third coordinate `f64`.
/// * `eps` - Softening constant `f64`.
///
/// # Returns
/// Squared softened distance `f64`.
#[must_use]
pub fn eval_unboxed_sum_sq3_eps(va: f64, vb: f64, vc: f64, eps: f64) -> f64 {
    if !(va.is_nan() | vb.is_nan() | vc.is_nan() | eps.is_nan()) {
        return canonicalize_fresh_nan_f64(
            fast_contract_fma_f64(vc, vc, fast_contract_fma_f64(vb, vb, va * va)) + eps,
        );
    }
    let s1 = RDouble::from_raw_bits(va.to_bits()).r_mul(RDouble::from_raw_bits(va.to_bits()));
    let s2 = eval_unboxed_f64_fma(vb, vb, f64::from_bits(s1.to_bits()));
    let s3 = eval_unboxed_f64_fma(vc, vc, s2);
    f64::from_bits(
        RDouble::from_raw_bits(s3.to_bits())
            .r_add(RDouble::from_raw_bits(eps.to_bits()))
            .to_bits(),
    )
}

/// Evaluates `cur +/- (m_val * va) * vb` preserving `NA_real_` (`1954`) precedence with zero
/// heap allocations.
///
/// # Arguments
/// * `cur` - Current element value `f64`.
/// * `m_val` - Multiplier vector lane `f64`.
/// * `va` - First scalar factor `f64`.
/// * `vb` - Second scalar factor `f64`.
/// * `negate` - `true` for `-`, `false` for `+`.
///
/// # Returns
/// Updated element value `f64`.
#[must_use]
pub fn eval_unboxed_scaled_prod_acc(cur: f64, m_val: f64, va: f64, vb: f64, negate: bool) -> f64 {
    if !(cur.is_nan() | m_val.is_nan() | va.is_nan() | vb.is_nan()) {
        let ma = m_val * va;
        return canonicalize_fresh_nan_f64(if negate {
            fast_contract_fma_f64(ma, -vb, cur)
        } else {
            fast_contract_fma_f64(ma, vb, cur)
        });
    }
    let ma = f64::from_bits(
        RDouble::from_raw_bits(m_val.to_bits())
            .r_mul(RDouble::from_raw_bits(va.to_bits()))
            .to_bits(),
    );
    if negate {
        let term = RDouble::from_raw_bits(ma.to_bits()).r_mul(RDouble::from_raw_bits(vb.to_bits()));
        f64::from_bits(RDouble::from_raw_bits(cur.to_bits()).r_sub(term).to_bits())
    } else {
        eval_unboxed_f64_fma(ma, vb, cur)
    }
}

/// Evaluates unary `-x` on an unboxed `f64`, preserving `NA_real_` (`1954`) payload.
///
/// # Arguments
/// * `val` - Input `f64`.
///
/// # Returns
/// Negated `f64`.
#[must_use]
pub fn eval_unboxed_f64_neg(val: f64) -> f64 {
    if val.is_nan() {
        f64::from_bits(rook_rt_f64_neg(val.to_bits()))
    } else {
        -val
    }
}

/// Evaluates checked R `i32` immediate addition (`NA_integer_` on `NA` input or signed overflow).
///
/// # Arguments
/// * `val` - Input raw R integer (`i32::MIN` == `NA_integer_`).
/// * `imm` - Finite immediate addend.
///
/// # Returns
/// Resulting raw R integer (`i32::MIN` on overflow or `NA_integer_`) and `true` if overflow occurred.
#[must_use]
pub const fn eval_unboxed_i32_add_imm(val: i32, imm: i32) -> (i32, bool) {
    if val == i32::MIN {
        return (i32::MIN, false);
    }
    match val.checked_add(imm) {
        Some(sum) if sum != i32::MIN => (sum, false),
        _ => (i32::MIN, true),
    }
}

/// Writes `lanes` into `slot_opt` in place when `slot_opt` already holds a uniquely owned,
/// unattributed `Double` vector of matching length, or allocates a fresh `RVal::dbl_vec` once.
///
/// # Arguments
/// * `slot_opt` - Target local slot reference.
/// * `lanes` - Unboxed `f64` lane values (`len` in `1..=8`).
pub fn write_small_f64_vec_in_place(slot_opt: &mut Option<RVal>, lanes: &[f64]) {
    if let Some(RVal::Atomic(rc)) = slot_opt
        && let Some(vb) = Rc::get_mut(rc)
        && vb.attrs.is_completely_empty()
        && let AtomicStorage::Double(vec_d) = &mut vb.storage
        && vec_d.len() == lanes.len()
    {
        for (dst, &src) in vec_d.iter_mut().zip(lanes.iter()) {
            *dst = RDouble::from_raw_bits(src.to_bits());
        }
        return;
    }
    let fresh: Vec<RDouble> = lanes
        .iter()
        .map(|&x| RDouble::from_raw_bits(x.to_bits()))
        .collect();
    *slot_opt = Some(RVal::dbl_vec(fresh));
}

/// Reads 1-based element `idx_1` (`>= 1`) from an unattributed `Double` vector in `slot_opt`.
///
/// # Arguments
/// * `slot_opt` - Source local slot reference.
/// * `idx_1` - 1-based R integer index (`i32::MIN` == `NA_integer_`, or `>= 1`).
///
/// # Returns
/// `Some(f64)` (`NA_real_` when `idx_1 == NA` or `idx_1 > len`), or `None` if `slot_opt` is not an
/// unattributed `Double` vector or `idx_1 <= 0`.
#[must_use]
pub fn read_vec_f64_by_i32(slot_opt: Option<&RVal>, idx_1: i32) -> Option<f64> {
    let Some(RVal::Atomic(vb)) = slot_opt else {
        return None;
    };
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Double(slice) = &vb.storage else {
        return None;
    };
    if idx_1 == i32::MIN {
        return Some(f64::from_bits(RDouble::NA.to_bits()));
    }
    if idx_1 <= 0 {
        return None;
    }
    let z = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    Some(slice.get(z).map_or_else(
        || f64::from_bits(RDouble::NA.to_bits()),
        |d| f64::from_bits(d.to_bits()),
    ))
}

/// Writes `val` at 1-based index `idx_1` (`1..=len`) of `slot_opt` in place when uniquely owned
/// (cloning via `Rc::make_mut` and incrementing `cow_copies` if shared).
///
/// # Arguments
/// * `slot_opt` - Mutable local slot reference.
/// * `idx_1` - 1-based index.
/// * `val` - Replacement `f64` value.
/// * `cow_copies` - VM COW copy counter.
///
/// # Returns
/// `true` when handled on the unattributed `Double` fast path, `false` if fallback is required.
pub fn write_vec_f64_by_i32_in_place(
    slot_opt: &mut Option<RVal>,
    idx_1: i32,
    val: f64,
    cow_copies: &mut u64,
) -> bool {
    if idx_1 <= 0 {
        return false;
    }
    let z = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    let Some(RVal::Atomic(rc)) = slot_opt else {
        return false;
    };
    if !rc.attrs.is_completely_empty() {
        return false;
    }
    if let Some(vb) = Rc::get_mut(rc) {
        let AtomicStorage::Double(s_mut) = &mut vb.storage else {
            return false;
        };
        if z >= s_mut.len() {
            return false;
        }
        let rd = RDouble::from_raw_bits(val.to_bits());
        vb.all_finite_or_no_na &= !rd.is_na_real();
        set_slice_at(s_mut, z, rd);
        return true;
    }
    let AtomicStorage::Double(s_ref) = &rc.storage else {
        return false;
    };
    if z >= s_ref.len() {
        return false;
    }
    *cow_copies = cow_copies.saturating_add(1);
    let mut cloned = s_ref.clone();
    set_slice_at(&mut cloned, z, RDouble::from_raw_bits(val.to_bits()));
    *slot_opt = Some(RVal::dbl_vec(cloned));
    true
}

/// Executes `dst_slot <- x_slot +/- alpha * y_slot` in place when `dst_slot == x_slot` is uniquely
/// owned (or writes into `dst_slot`'s recycled buffer), avoiding all heap allocations.
///
/// # Arguments
/// * `frame_slots` - Mutable slice of the active frame's local slots (`0..slot_len`).
/// * `dst_slot` - Destination [`LocalSlotIdx`].
/// * `x_slot` - Base vector [`LocalSlotIdx`].
/// * `alpha` - Scalar multiplier (`f64`).
/// * `y_slot` - Scaled vector [`LocalSlotIdx`].
/// * `negate_term` - `true` for `x - alpha * y`, `false` for `x + alpha * y`.
///
/// # Returns
/// `true` when executed via the fast small-vector `Double` path, `false` if dynamic fallback is required.
pub fn exec_small_f64_axpy_slots(
    frame_slots: &mut [Option<RVal>],
    dst_slot: LocalSlotIdx,
    x_slot: LocalSlotIdx,
    alpha: f64,
    y_slot: LocalSlotIdx,
    negate_term: bool,
) -> bool {
    if dst_slot.index() >= frame_slots.len() {
        return false;
    }
    let eff_alpha = if negate_term {
        eval_unboxed_f64_neg(alpha)
    } else {
        alpha
    };
    let mut x_buf = [0.0_f64; MAX_SMALL_F64_VEC_LEN];
    let mut y_buf = [0.0_f64; MAX_SMALL_F64_VEC_LEN];
    let len = {
        let Some(Some(RVal::Atomic(x_vb))) = frame_slots.get(x_slot.index()) else {
            return false;
        };
        let Some(Some(RVal::Atomic(y_vb))) = frame_slots.get(y_slot.index()) else {
            return false;
        };
        if !x_vb.attrs.is_completely_empty() || !y_vb.attrs.is_completely_empty() {
            return false;
        }
        let (AtomicStorage::Double(xs), AtomicStorage::Double(ys)) = (&x_vb.storage, &y_vb.storage)
        else {
            return false;
        };
        if xs.is_empty() || xs.len() > MAX_SMALL_F64_VEC_LEN || xs.len() != ys.len() {
            return false;
        }
        for ((dx, dy), (&sx, &sy)) in x_buf
            .iter_mut()
            .zip(y_buf.iter_mut())
            .zip(xs.iter().zip(ys.iter()))
        {
            *dx = f64::from_bits(sx.to_bits());
            *dy = f64::from_bits(sy.to_bits());
        }
        xs.len()
    };

    let mut out_buf = [0.0_f64; MAX_SMALL_F64_VEC_LEN];
    for i in 0..len {
        let xv = x_buf.get(i).copied().unwrap_or(0.0);
        let yv = y_buf.get(i).copied().unwrap_or(0.0);
        set_slice_at(&mut out_buf, i, eval_unboxed_f64_fma(eff_alpha, yv, xv));
    }
    let lanes = out_buf.get(..len).unwrap_or(&[]);
    let _ = frame_slots
        .get_mut(dst_slot.index())
        .map(|dst_ref| write_small_f64_vec_in_place(dst_ref, lanes));
    true
}

// ============================================================================
// Phase 1.2 (Item 6): Unboxed `i32` Self-Recursive Closure Fast Track (`fib`)
// ============================================================================

/// Checked 32-bit integer arithmetic operator inside [`I32SelfOp::BinArith`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I32ArithKind {
    /// Checked addition (`+`).
    Add,
    /// Checked subtraction (`-`).
    Sub,
    /// Checked multiplication (`*`).
    Mul,
}

/// Instruction set for a pure unboxed `i32` self-recursive closure (`fib(28L)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum I32SelfOp {
    /// Loads immediate finite `i32` into `dst`.
    Const {
        /// Destination register.
        dst: I32RegIdx,
        /// Finite integer value.
        val: i32,
    },
    /// Copies `src` into `dst`.
    Move {
        /// Destination register.
        dst: I32RegIdx,
        /// Source register.
        src: I32RegIdx,
    },
    /// Evaluates checked `i32` `+`, `-`, or `*` (deopting if overflow produces `NA_integer_`).
    BinArith {
        /// Destination register.
        dst: I32RegIdx,
        /// `+`, `-`, or `*`.
        kind: I32ArithKind,
        /// Left operand register.
        lhs: I32RegIdx,
        /// Right operand register.
        rhs: I32RegIdx,
    },
    /// Jumps to `target_pc` when `!(lhs <kind> rhs)` (aborting to boxed plan if either operand is `NA_integer_`).
    JumpIfNotCmp {
        /// Comparison operator.
        kind: FastCmpKind,
        /// Left register.
        lhs: I32RegIdx,
        /// Right register.
        rhs: I32RegIdx,
        /// Target PC when false.
        target_pc: u32,
    },
    /// Unconditional jump.
    Jump {
        /// Target PC.
        target_pc: u32,
    },
    /// Direct unboxed recursive call pushing a 12-byte return record onto `frames`.
    SelfCall {
        /// Caller destination register.
        dst: I32RegIdx,
        /// Argument registers (`len == param_count`).
        args: Vec<I32RegIdx>,
    },
    /// Tail-recursive rebinding of `0..param_count` + jump to `pc = 0`.
    TailSelfCall {
        /// Argument registers (`len == param_count`).
        args: Vec<I32RegIdx>,
    },
    /// Returns `regs[src]` from the current activation.
    Return {
        /// Return register.
        src: I32RegIdx,
    },
}

impl I32SelfOp {
    /// Updates the branch destination offset when `self` is a jump instruction.
    ///
    /// # Arguments
    /// * `target` - Resolved destination PC.
    pub const fn patch_target(&mut self, target: u32) {
        match self {
            Self::JumpIfNotCmp { target_pc, .. } | Self::Jump { target_pc } => {
                *target_pc = target;
            }
            Self::Const { .. }
            | Self::Move { .. }
            | Self::BinArith { .. }
            | Self::SelfCall { .. }
            | Self::TailSelfCall { .. }
            | Self::Return { .. } => {}
        }
    }
}

/// Pre-compiled unboxed `i32` self-recursive bytecode program (`fib(28L)` runs with `0` heap allocs!).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnboxedI32SelfProgram {
    /// Formal parameter count (`1..=4`, mapped to registers `0..param_count`).
    pub param_count: u16,
    /// Total `i32` registers per activation frame.
    pub frame_regs: u16,
    /// Flat unboxed `i32` instruction stream.
    pub ops: Vec<I32SelfOp>,
}

/// Saved caller frame for [`exec_unboxed_i32_self_program`].
#[derive(Debug, Clone, Copy)]
struct I32SelfFrame {
    /// Caller resume PC.
    return_pc: usize,
    /// Caller destination register offset (`0..frame_regs`).
    dst: I32RegIdx,
    /// Caller base index in `i32_regs`.
    reg_base: usize,
}

/// Compiles `body` into an [`UnboxedI32SelfProgram`] when `self_name` is `Some` and pure `i32`.
///
/// Requires `1 <= param_count <= 4`, `slot_names.len() == param_count` (no mutable locals), and
/// pure integer comparisons, `+`/`-`/`*`, `if`/`else`, `{ ... }`, `( ... )`, `return(...)`,
/// literals, formals, and direct/tail self-calls.
///
/// # Arguments
/// * `self_name` - Enclosing `.GlobalEnv` function name.
/// * `param_count` - Number of formal parameters.
/// * `slot_names` - Local slot table (`0..param_count` are formals).
/// * `body` - Closure body [`RVal`].
///
/// # Returns
/// `Some(UnboxedI32SelfProgram)` when eligible, else `None`.
#[must_use]
pub fn compile_unboxed_i32_self_program(
    self_name: Option<&str>,
    param_count: usize,
    slot_names: &[String],
    body: &RVal,
) -> Option<UnboxedI32SelfProgram> {
    let fname = self_name?;
    if param_count == 0 || param_count > 4 || slot_names.len() != param_count {
        return None;
    }
    let p_u16 = u16::try_from(param_count).unwrap_or(0);
    let mut b = I32SelfBuilder {
        self_name: fname,
        param_names: slot_names,
        next_reg: p_u16,
        ops: Vec::new(),
        has_self_call: false,
    };
    let ret = b.lower_expr(body, true)?;
    if !b.has_self_call {
        return None;
    }
    b.ops.push(I32SelfOp::Return { src: ret });
    Some(UnboxedI32SelfProgram {
        param_count: p_u16,
        frame_regs: b.next_reg,
        ops: b.ops,
    })
}

/// Compiler state for [`compile_unboxed_i32_self_program`].
struct I32SelfBuilder<'a> {
    /// Function self-name.
    self_name: &'a str,
    /// Formal parameter names (`0..param_count`).
    param_names: &'a [String],
    /// Next fresh `I32RegIdx` raw counter.
    next_reg: u16,
    /// Emitted instructions.
    ops: Vec<I32SelfOp>,
    /// Whether at least one `SelfCall` / `TailSelfCall` was emitted.
    has_self_call: bool,
}

impl I32SelfBuilder<'_> {
    /// Allocates a fresh [`I32RegIdx`].
    ///
    /// # Returns
    /// Fresh [`I32RegIdx`].
    const fn alloc_reg(&mut self) -> I32RegIdx {
        let r = I32RegIdx::from_raw(self.next_reg);
        self.next_reg = self.next_reg.saturating_add(1);
        r
    }

    /// Lowers `expr` into `self.ops`, returning `None` if `expr` is outside the pure `i32` subset.
    ///
    /// # Arguments
    /// * `expr` - Sub-expression to lower.
    /// * `in_tail` - Whether `expr` sits in tail return position.
    ///
    /// # Returns
    /// `Some(I32RegIdx)` on success, `None` if ineligible.
    #[allow(clippy::too_many_lines)]
    fn lower_expr(&mut self, expr: &RVal, in_tail: bool) -> Option<I32RegIdx> {
        let expr = unwrap_parens(expr);
        if let Some(lit) = literal_finite_i32(expr) {
            let dst = self.alloc_reg();
            self.ops.push(I32SelfOp::Const { dst, val: lit });
            return Some(dst);
        }
        if let RVal::Symbol(s) = expr {
            let pos = self.param_names.iter().position(|p| p == s)?;
            return Some(I32RegIdx::from_raw(u16::try_from(pos).unwrap_or(0)));
        }
        let RVal::Call(lc) = expr else {
            return None;
        };
        let head = sym_text(&lc.head);
        match head {
            "{" => {
                if lc.args.is_empty() {
                    return None;
                }
                let last_i = lc.args.len().saturating_sub(1);
                let mut out = I32RegIdx::from_raw(0);
                for (i, (t, stmt)) in lc.args.iter().enumerate() {
                    if t.is_some() {
                        return None;
                    }
                    out = self.lower_expr(stmt, i == last_i && in_tail)?;
                }
                Some(out)
            }
            "return" => {
                let [(None, inner)] = lc.args.as_slice() else {
                    return None;
                };
                let src = self.lower_expr(inner, true)?;
                self.ops.push(I32SelfOp::Return { src });
                Some(src)
            }
            "if" => {
                let [(None, c_e), (None, t_e), (None, e_e)] = lc.args.as_slice() else {
                    return None;
                };
                let RVal::Call(c_lc) = c_e else {
                    return None;
                };
                let cmp_kind = FastCmpKind::from_op_str(sym_text(&c_lc.head))?;
                let [(None, ca), (None, cb)] = c_lc.args.as_slice() else {
                    return None;
                };
                let lhs = self.lower_expr(ca, false)?;
                let rhs = self.lower_expr(cb, false)?;
                let j_false = self.ops.len();
                self.ops.push(I32SelfOp::JumpIfNotCmp {
                    kind: cmp_kind,
                    lhs,
                    rhs,
                    target_pc: 0,
                });
                let out = self.alloc_reg();
                let t_reg = self.lower_expr(t_e, in_tail)?;
                self.ops.push(I32SelfOp::Move {
                    dst: out,
                    src: t_reg,
                });
                let j_end = self.ops.len();
                self.ops.push(I32SelfOp::Jump { target_pc: 0 });
                let false_pc = u32::try_from(self.ops.len()).unwrap_or(u32::MAX);
                patch_i32_self_target(&mut self.ops, j_false, false_pc);
                let e_reg = self.lower_expr(e_e, in_tail)?;
                self.ops.push(I32SelfOp::Move {
                    dst: out,
                    src: e_reg,
                });
                let end_pc = u32::try_from(self.ops.len()).unwrap_or(u32::MAX);
                patch_i32_self_target(&mut self.ops, j_end, end_pc);
                Some(out)
            }
            "+" | "-" | "*" => {
                let [(None, a0), (None, a1)] = lc.args.as_slice() else {
                    return None;
                };
                let kind = match head {
                    "+" => I32ArithKind::Add,
                    "-" => I32ArithKind::Sub,
                    _ => I32ArithKind::Mul,
                };
                let lhs = self.lower_expr(a0, false)?;
                let rhs = self.lower_expr(a1, false)?;
                let dst = self.alloc_reg();
                self.ops.push(I32SelfOp::BinArith {
                    dst,
                    kind,
                    lhs,
                    rhs,
                });
                Some(dst)
            }
            _ if head == self.self_name
                && lc.args.len() == self.param_names.len()
                && lc.args.iter().all(|(t, _)| t.is_none()) =>
            {
                let mut args = Vec::with_capacity(lc.args.len());
                for (_, a_e) in &lc.args {
                    args.push(self.lower_expr(a_e, false)?);
                }
                self.has_self_call = true;
                if in_tail {
                    self.ops.push(I32SelfOp::TailSelfCall { args });
                    return Some(I32RegIdx::from_raw(0));
                }
                let dst = self.alloc_reg();
                self.ops.push(I32SelfOp::SelfCall { dst, args });
                Some(dst)
            }
            _ => None,
        }
    }
}

/// Patches `target_pc` inside a jump instruction at `idx` in `ops`.
///
/// # Arguments
/// * `ops` - Mutable [`I32SelfOp`] slice.
/// * `idx` - Jump instruction index.
/// * `target` - Destination PC.
fn patch_i32_self_target(ops: &mut [I32SelfOp], idx: usize, target: u32) {
    let _ = ops.get_mut(idx).map(|op| op.patch_target(target));
}

/// Attempts zero-allocation unboxed `i32` execution of `prog` on finite `Integer` scalar arguments.
///
/// Returns `None` to fall back to the general `CompiledClosurePlan` when arguments are non-`i32`
/// or encounter `NA`/overflow conditions requiring boxed R warning/error semantics.
///
/// # Arguments
/// * `prog` - Compiled [`UnboxedI32SelfProgram`].
/// * `matched_args` - Borrowed formal parameter [`RVal`]s.
/// * `i32_regs` - Reusable `FastExecStack::i32_regs` scratch buffer.
/// * `base_depth` - Active recursion depth (`call_stack.len() + active_fast_plans`).
/// * `max_depth` - Maximum permitted recursion depth (`Vm::max_recursion_depth`).
///
/// # Returns
/// `Some(Ok(EvalOutput))` on completion, `Some(Err(RecursionDepthExceeded))` on stack limit, or `None` on deopt.
#[allow(clippy::too_many_lines)]
pub fn try_exec_unboxed_i32_self_program(
    prog: &UnboxedI32SelfProgram,
    matched_args: &[RVal],
    i32_regs: &mut Vec<i32>,
    base_depth: usize,
    max_depth: usize,
) -> Option<FlowResult> {
    let frame_len = usize::from(prog.frame_regs);
    i32_regs.clear();
    for arg in matched_args {
        let v = literal_finite_i32(arg)?;
        i32_regs.push(v);
    }
    i32_regs.resize(frame_len, 0);

    let mut frames: Vec<I32SelfFrame> = Vec::new();
    let mut reg_base: usize = 0;
    let mut pc: usize = 0;

    while let Some(op) = prog.ops.get(pc) {
        pc = pc.saturating_add(1);
        match op {
            I32SelfOp::Const { dst, val } => {
                set_slice_at(i32_regs, reg_base.saturating_add(dst.index()), *val);
            }
            I32SelfOp::Move { dst, src } => {
                let v = i32_regs
                    .get(reg_base.saturating_add(src.index()))
                    .copied()
                    .unwrap_or(0);
                set_slice_at(i32_regs, reg_base.saturating_add(dst.index()), v);
            }
            I32SelfOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                let a = i32_regs
                    .get(reg_base.saturating_add(lhs.index()))
                    .copied()
                    .unwrap_or(0);
                let b = i32_regs
                    .get(reg_base.saturating_add(rhs.index()))
                    .copied()
                    .unwrap_or(0);
                let res = match kind {
                    I32ArithKind::Add => a.checked_add(b),
                    I32ArithKind::Sub => a.checked_sub(b),
                    I32ArithKind::Mul => a.checked_mul(b),
                };
                let finite = res.filter(|&v| v != i32::MIN)?;
                set_slice_at(i32_regs, reg_base.saturating_add(dst.index()), finite);
            }
            I32SelfOp::JumpIfNotCmp {
                kind,
                lhs,
                rhs,
                target_pc,
            } => {
                let a = i32_regs
                    .get(reg_base.saturating_add(lhs.index()))
                    .copied()
                    .unwrap_or(0);
                let b = i32_regs
                    .get(reg_base.saturating_add(rhs.index()))
                    .copied()
                    .unwrap_or(0);
                let ok = match kind {
                    FastCmpKind::Eq => a == b,
                    FastCmpKind::Ne => a != b,
                    FastCmpKind::Lt => a < b,
                    FastCmpKind::Le => a <= b,
                    FastCmpKind::Gt => a > b,
                    FastCmpKind::Ge => a >= b,
                };
                if !ok {
                    pc = usize::try_from(*target_pc).unwrap_or(0);
                }
            }
            I32SelfOp::Jump { target_pc } => {
                pc = usize::try_from(*target_pc).unwrap_or(0);
            }
            I32SelfOp::SelfCall { dst, args } => {
                if base_depth.saturating_add(frames.len()).saturating_add(1) > max_depth {
                    return Some(Err(RookError::RecursionDepthExceeded {
                        limit: u32::try_from(max_depth).unwrap_or(u32::MAX),
                        span: None,
                    }
                    .into()));
                }
                let new_base = reg_base.saturating_add(frame_len);
                let new_end = new_base.saturating_add(frame_len);
                if i32_regs.len() < new_end {
                    i32_regs.resize(new_end, 0);
                }
                for (p_i, arg_reg) in args.iter().enumerate() {
                    let av = i32_regs
                        .get(reg_base.saturating_add(arg_reg.index()))
                        .copied()
                        .unwrap_or(0);
                    set_slice_at(i32_regs, new_base.saturating_add(p_i), av);
                }
                frames.push(I32SelfFrame {
                    return_pc: pc,
                    dst: *dst,
                    reg_base,
                });
                reg_base = new_base;
                pc = 0;
            }
            I32SelfOp::TailSelfCall { args } => {
                let mut buf = [0_i32; 4];
                for (p_i, arg_reg) in args.iter().enumerate() {
                    let av = i32_regs
                        .get(reg_base.saturating_add(arg_reg.index()))
                        .copied()
                        .unwrap_or(0);
                    set_slice_at(&mut buf, p_i, av);
                }
                for (p_i, &av) in buf.iter().take(args.len()).enumerate() {
                    set_slice_at(i32_regs, reg_base.saturating_add(p_i), av);
                }
                pc = 0;
            }
            I32SelfOp::Return { src } => {
                let rv = i32_regs
                    .get(reg_base.saturating_add(src.index()))
                    .copied()
                    .unwrap_or(0);
                if let Some(caller) = frames.pop() {
                    reg_base = caller.reg_base;
                    set_slice_at(i32_regs, reg_base.saturating_add(caller.dst.index()), rv);
                    pc = caller.return_pc;
                } else {
                    let ri = RInteger::from_finite_i32(rv).unwrap_or(RInteger::ZERO);
                    return Some(Ok(EvalOutput::vis(RVal::scalar_int(ri))));
                }
            }
        }
    }
    None
}
