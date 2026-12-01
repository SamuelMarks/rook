// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex LHS replacement canonicalization (`f(g(x, i), j) <- rhs`, `rook-sema::replacement`).
//!
//! Preserves R's exact evaluation order and single-evaluation invariants for nested replacement
//! targets (`names(x)[1] <- "a"`, `attr(x, "k")$m[[2]] <- 10`, `pkg::names(x) <- v`) using
//! compiler-private [`ReplacementTempId`] slots that never leak `*tmp*` symbols into user `ls()`.

use core::fmt;
use core::num::NonZeroU32;
use rook_ast::{ArgLabel, AstArena, ExprKind, MemberField, MemberKind, SubsetKind};
use rook_core::{ArgId, BindingId, ExprId, Span, SymbolId};
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;

/// Strongly-typed 1-based compiler temporary identifier invisible to R lexical environments / `ls()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReplacementTempId(
    /// Non-zero 1-based temporary slot index.
    NonZeroU32,
);

impl ReplacementTempId {
    /// Minimum valid temporary slot (`1`).
    pub const MIN: Self = Self(NonZeroU32::MIN);

    /// Constructs a [`ReplacementTempId`] from a 0-based counter (`counter + 1`).
    ///
    /// # Arguments
    /// * `zero_idx` - Zero-based temporary index.
    ///
    /// # Returns
    /// Validated [`ReplacementTempId`].
    #[must_use]
    pub fn from_zero_index(zero_idx: u32) -> Self {
        NonZeroU32::new(zero_idx.saturating_add(1)).map_or(Self::MIN, Self)
    }

    /// Returns the raw 1-based `u32` slot number.
    ///
    /// # Returns
    /// 1-based `u32` identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for ReplacementTempId {
    /// Formats [`ReplacementTempId`] as `%rtmp<n>`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%rtmp{}", self.0.get())
    }
}

/// Paired getter and setter operation for one layer of a complex replacement target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplacementAccessor {
    /// Unqualified replacement call (`names(x) <- v` -> getter `names`, setter `names<-`).
    NamedCall {
        /// Getter function symbol (`names`).
        getter: SymbolId,
        /// Replacement function symbol (`names<-`).
        setter: SymbolId,
    },
    /// Namespace-qualified replacement call (`pkg::names(x) <- v` -> `pkg::"names<-"`).
    NamespaceCall {
        /// Package name symbol.
        pkg: SymbolId,
        /// `true` for `:::`, `false` for `::`.
        internal: bool,
        /// Getter symbol (`names`).
        getter: SymbolId,
        /// Replacement symbol (`names<-`).
        setter: SymbolId,
    },
    /// Single-bracket subset replacement (`x[i, j] <- v` -> getter `[`, setter `[<-`).
    SubsetSingle,
    /// Double-bracket element replacement (`x[[i]] <- v` -> getter `[[`, setter `[[<-`).
    SubsetDouble,
    /// `$` member replacement (`x$field <- v` -> getter `$`, setter `$<-`).
    MemberDollar {
        /// Extracted/replaced member symbol.
        field: SymbolId,
    },
    /// `@` S4 slot replacement (`x@slot <- v` -> getter `@`, setter `@<-`).
    MemberSlot {
        /// Extracted/replaced S4 slot symbol.
        slot: SymbolId,
    },
}

/// Pre-evaluated extra argument slot in a [`ReplacementStep`] (excluding the receiver and `value =`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReplacementArg {
    /// Optional named argument tag (`a = ...`).
    pub label: Option<ArgLabel>,
    /// Pre-evaluated `(temp, expr)` pair, or `None` for empty subscript slots (`m[1, ] <- 0`).
    pub evaluated: Option<(ReplacementTempId, ExprId)>,
}

/// Single canonicalized getter/setter layer in a nested replacement chain (`f(g(x, i), j) <- rhs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacementStep {
    /// Accessor kind (`NamedCall`, `NamespaceCall`, `SubsetSingle`, `SubsetDouble`, `MemberDollar`, `MemberSlot`).
    pub accessor: ReplacementAccessor,
    /// Additional index/selector arguments evaluated **once** before getter/setter invocation.
    pub extra_args: Vec<ReplacementArg>,
    /// Hidden temporary storing the intermediate getter result (`Some` for inner layers like `g(x, i)`,
    /// `None` for the outermost layer which only invokes its setter!).
    pub extracted_receiver: Option<ReplacementTempId>,
    /// Hidden temporary receiving the updated container returned by the setter call.
    pub updated_result: ReplacementTempId,
    /// Originating AST [`Span`] of this layer.
    pub span: Span,
}

/// Canonical SSA-ready lowering plan for a complex assignment (`target <- rhs` where `target` is not a bare symbol).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalReplacement {
    /// Enclosing `ExprKind::Assign` [`ExprId`].
    pub assign_expr: ExprId,
    /// `true` when using `<<-` or `->>` super-assignment to write back `base_binding`.
    pub is_super: bool,
    /// Root receiver variable [`SymbolId`] (`x` in `f(g(x, i), j) <- rhs`).
    pub base_symbol: SymbolId,
    /// Resolved [`BindingId`] of `base_symbol` written back after the outermost setter unwinds.
    pub base_binding: BindingId,
    /// Original RHS value [`ExprId`].
    pub rhs_expr: ExprId,
    /// Hidden temporary holding the single evaluation of `rhs_expr` (also the value of the whole expression).
    pub rhs_temp: ReplacementTempId,
    /// Replacement steps ordered from **innermost** (`g(x, i)`) to **outermost** (`f(..., j)`).
    ///
    /// 1. Evaluate `rhs_expr` into `rhs_temp`.
    /// 2. Forward pass (`0..steps.len()`): evaluate `extra_args` once; for `0..steps.len() - 1`, call getter into `extracted_receiver`.
    /// 3. Backward pass (`(0..steps.len()).rev()`): call setter with `value = rhs_temp` (outermost) or child's `updated_result`, writing step `0`'s `updated_result` back into `base_binding`.
    pub steps: Vec<ReplacementStep>,
}

/// Monotonic generator for module-unique [`ReplacementTempId`] handles.
#[derive(Debug, Clone, Default)]
pub struct ReplacementTempGen {
    /// Current 0-based count of allocated replacement temporaries.
    next_idx: u32,
}

impl ReplacementTempGen {
    /// Creates a new [`ReplacementTempGen`] starting at `%rtmp1`.
    ///
    /// # Returns
    /// Fresh [`ReplacementTempGen`].
    #[must_use]
    pub const fn new() -> Self {
        Self { next_idx: 0 }
    }

    /// Allocates the next [`ReplacementTempId`].
    ///
    /// # Returns
    /// Fresh [`ReplacementTempId`].
    pub fn fresh(&mut self) -> ReplacementTempId {
        let id = ReplacementTempId::from_zero_index(self.next_idx);
        self.next_idx = self.next_idx.saturating_add(1);
        id
    }
}

/// Raw un-numbered layer extracted while peeling a complex LHS target from outside in.
struct RawLayer {
    /// Parsed [`ReplacementAccessor`] for this layer.
    accessor: ReplacementAccessor,
    /// AST argument handles after the first (receiver) slot.
    extra_arg_ids: Vec<ArgId>,
    /// Layer source span.
    span: Span,
}

/// Extracts the root receiver [`SymbolId`] of a complex LHS target (`x` in `f(g(x, i), j)`).
///
/// # Arguments
/// * `arena` - [`AstArena`] containing target nodes.
/// * `target` - Complex LHS target [`ExprId`].
/// * `interner` - Mutable [`SymbolInterner`] (interns string targets like `"x"[1] <- 2`).
///
/// # Returns
/// Root receiver [`SymbolId`].
///
/// # Errors
/// Returns [`RookError::Sema`] if `target` does not bottom out in a symbol or string name.
pub fn extract_replacement_base_symbol(
    arena: &AstArena,
    target: ExprId,
    interner: &mut SymbolInterner,
) -> RookResult<SymbolId> {
    let (sym, _, _) = peel_target_layers(arena, target, interner)?;
    Ok(sym)
}

/// Resolves a [`MemberField`] selector into an interned [`SymbolId`].
///
/// # Arguments
/// * `field` - AST [`MemberField`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Interned [`SymbolId`] for the field/member name.
///
/// # Errors
/// Propagates symbol interner capacity errors.
fn member_field_symbol(field: MemberField, interner: &mut SymbolInterner) -> RookResult<SymbolId> {
    match field {
        MemberField::Ident { sym, .. } | MemberField::String(sym) => Ok(sym),
        MemberField::Ellipsis => interner.intern("..."),
        MemberField::DotDotN(n) => interner.intern(&format!("..{n}")),
    }
}

/// Builds the setter symbol (`"<getter><-"`) for `getter` inside `interner`.
///
/// # Arguments
/// * `getter` - Getter [`SymbolId`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Interned `"<getter><-"` [`SymbolId`].
///
/// # Errors
/// Propagates unknown symbol or interner capacity errors.
fn intern_setter_symbol(getter: SymbolId, interner: &mut SymbolInterner) -> RookResult<SymbolId> {
    let base_name = interner.resolve(getter)?.to_owned();
    interner.intern(&format!("{base_name}<-"))
}

/// Peels one complex target expression into `(base_symbol, base_span, Vec<RawLayer>)` ordered innermost-to-outermost.
///
/// # Arguments
/// * `arena` - [`AstArena`] owning the target expressions.
/// * `target` - Complex LHS target [`ExprId`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `(base_symbol, base_span, innermost_to_outermost_layers)`.
///
/// # Errors
/// Returns [`RookError::Sema`] if any callee or receiver in the target chain is invalid.
fn peel_target_layers(
    arena: &AstArena,
    target: ExprId,
    interner: &mut SymbolInterner,
) -> RookResult<(SymbolId, Span, Vec<RawLayer>)> {
    let mut outer_to_inner: Vec<RawLayer> = Vec::new();
    let mut cursor = target;

    loop {
        let node = arena.expr(cursor)?;
        match &node.kind {
            ExprKind::Ident { sym, .. } | ExprKind::String(sym) => {
                outer_to_inner.reverse();
                return Ok((*sym, node.span, outer_to_inner));
            }
            ExprKind::Subset { base, kind, args } => {
                let accessor = match kind {
                    SubsetKind::Single => ReplacementAccessor::SubsetSingle,
                    SubsetKind::Double => ReplacementAccessor::SubsetDouble,
                };
                outer_to_inner.push(RawLayer {
                    accessor,
                    extra_arg_ids: args.clone(),
                    span: node.span,
                });
                cursor = *base;
            }
            ExprKind::Member { base, kind, field } => {
                let field_sym = member_field_symbol(*field, interner)?;
                let accessor = match kind {
                    MemberKind::Dollar => ReplacementAccessor::MemberDollar { field: field_sym },
                    MemberKind::Slot => ReplacementAccessor::MemberSlot { slot: field_sym },
                };
                outer_to_inner.push(RawLayer {
                    accessor,
                    extra_arg_ids: Vec::new(),
                    span: node.span,
                });
                cursor = *base;
            }
            ExprKind::Call { callee, args } => {
                let (first_arg, rest_args) = args.split_first().ok_or_else(|| RookError::Sema {
                    message: "replacement call target requires at least 1 argument".to_owned(),
                    span: node.span,
                })?;
                let first_node = arena.arg(*first_arg)?;
                let next_base = first_node.value.ok_or_else(|| RookError::Sema {
                    message: "replacement call receiver argument cannot be empty".to_owned(),
                    span: first_node.span,
                })?;
                let accessor = parse_call_accessor(arena, *callee, interner)?;
                outer_to_inner.push(RawLayer {
                    accessor,
                    extra_arg_ids: rest_args.to_vec(),
                    span: node.span,
                });
                cursor = next_base;
            }
            ExprKind::Null
            | ExprKind::Logical(_)
            | ExprKind::Integer(_)
            | ExprKind::Double(_)
            | ExprKind::ComplexImag(_)
            | ExprKind::NaComplex
            | ExprKind::NaCharacter
            | ExprKind::Ellipsis
            | ExprKind::DotDotN(_)
            | ExprKind::Placeholder
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Pipe { .. }
            | ExprKind::Assign { .. }
            | ExprKind::Namespace { .. }
            | ExprKind::Lambda { .. }
            | ExprKind::Block { .. }
            | ExprKind::If { .. }
            | ExprKind::While { .. }
            | ExprKind::Repeat { .. }
            | ExprKind::For { .. }
            | ExprKind::Break
            | ExprKind::Next => {
                return Err(RookError::Sema {
                    message: "invalid complex replacement target".to_owned(),
                    span: node.span,
                });
            }
        }
    }
}

/// Converts a replacement call's `callee` expression into a [`ReplacementAccessor`].
///
/// # Arguments
/// * `arena` - [`AstArena`] owning `callee`.
/// * `callee` - Callee [`ExprId`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// [`ReplacementAccessor::NamedCall`] or [`ReplacementAccessor::NamespaceCall`].
///
/// # Errors
/// Returns [`RookError::Sema`] if `callee` is neither a symbol/string nor a `::`/`:::` lookup.
fn parse_call_accessor(
    arena: &AstArena,
    callee: ExprId,
    interner: &mut SymbolInterner,
) -> RookResult<ReplacementAccessor> {
    let callee_node = arena.expr(callee)?;
    match &callee_node.kind {
        ExprKind::Ident { sym, .. } | ExprKind::String(sym) => {
            let getter = *sym;
            let setter = intern_setter_symbol(getter, interner)?;
            Ok(ReplacementAccessor::NamedCall { getter, setter })
        }
        ExprKind::Namespace {
            pkg,
            internal,
            member,
        } => {
            let pkg_sym = member_field_symbol(*pkg, interner)?;
            let getter = member_field_symbol(*member, interner)?;
            let setter = intern_setter_symbol(getter, interner)?;
            Ok(ReplacementAccessor::NamespaceCall {
                pkg: pkg_sym,
                internal: *internal,
                getter,
                setter,
            })
        }
        ExprKind::Null
        | ExprKind::Logical(_)
        | ExprKind::Integer(_)
        | ExprKind::Double(_)
        | ExprKind::ComplexImag(_)
        | ExprKind::NaComplex
        | ExprKind::NaCharacter
        | ExprKind::Ellipsis
        | ExprKind::DotDotN(_)
        | ExprKind::Placeholder
        | ExprKind::Unary { .. }
        | ExprKind::Binary { .. }
        | ExprKind::Pipe { .. }
        | ExprKind::Assign { .. }
        | ExprKind::Member { .. }
        | ExprKind::Call { .. }
        | ExprKind::Subset { .. }
        | ExprKind::Lambda { .. }
        | ExprKind::Block { .. }
        | ExprKind::If { .. }
        | ExprKind::While { .. }
        | ExprKind::Repeat { .. }
        | ExprKind::For { .. }
        | ExprKind::Break
        | ExprKind::Next => Err(RookError::Sema {
            message: "replacement function callee must be a symbol, string, or namespace lookup"
                .to_owned(),
            span: callee_node.span,
        }),
    }
}

/// Input specification for canonicalizing a complex replacement assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplacementRequest {
    /// Enclosing `ExprKind::Assign` [`ExprId`].
    pub assign_expr: ExprId,
    /// Complex LHS target [`ExprId`] (must contain `>= 1` replacement step).
    pub target: ExprId,
    /// Value [`ExprId`] on the right-hand side.
    pub rhs_expr: ExprId,
    /// `true` for `<<-` / `->>`, `false` for local assignment.
    pub is_super: bool,
    /// Resolved [`BindingId`] of the root variable `x`.
    pub base_binding: BindingId,
}

/// Canonicalizes a complex replacement expression (`f(g(x, i), j) <- rhs`) into a [`CanonicalReplacement`].
///
/// # Arguments
/// * `arena` - [`AstArena`] containing the assignment and target nodes.
/// * `req` - [`ReplacementRequest`] specifying the assignment handles and root binding.
/// * `temps` - Module [`ReplacementTempGen`] allocating hidden `%rtmp` handles.
/// * `interner` - Mutable [`SymbolInterner`] interning `<fn><-` setter symbols.
///
/// # Returns
/// Validated [`CanonicalReplacement`].
///
/// # Errors
/// Returns [`RookError::Sema`] if `req.target` is a bare symbol (0 steps) or structurally invalid.
pub fn canonicalize_replacement(
    arena: &AstArena,
    req: ReplacementRequest,
    temps: &mut ReplacementTempGen,
    interner: &mut SymbolInterner,
) -> RookResult<CanonicalReplacement> {
    let (base_symbol, base_span, raw_layers) = peel_target_layers(arena, req.target, interner)?;
    if raw_layers.is_empty() {
        return Err(RookError::Sema {
            message: "simple variable assignment does not use complex replacement canonicalization"
                .to_owned(),
            span: base_span,
        });
    }

    let rhs_temp = temps.fresh();
    let last_idx = raw_layers.len().saturating_sub(1);
    let mut steps = Vec::with_capacity(raw_layers.len());

    for (idx, layer) in raw_layers.into_iter().enumerate() {
        let mut extra_args = Vec::with_capacity(layer.extra_arg_ids.len());
        for arg_id in layer.extra_arg_ids {
            let arg_node = arena.arg(arg_id)?;
            let evaluated = arg_node.value.map(|val_expr| (temps.fresh(), val_expr));
            extra_args.push(ReplacementArg {
                label: arg_node.label,
                evaluated,
            });
        }
        let extracted_receiver = if idx < last_idx {
            Some(temps.fresh())
        } else {
            None
        };
        let updated_result = temps.fresh();
        steps.push(ReplacementStep {
            accessor: layer.accessor,
            extra_args,
            extracted_receiver,
            updated_result,
            span: layer.span,
        });
    }

    Ok(CanonicalReplacement {
        assign_expr: req.assign_expr,
        is_super: req.is_super,
        base_symbol,
        base_binding: req.base_binding,
        rhs_expr: req.rhs_expr,
        rhs_temp,
        steps,
    })
}
