// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lexical scope, binding, callable-lookup, and super-assignment domain types (`rook-sema::scope::types`).

use crate::lattice::RTypeLattice;
use crate::purity::ScopePurity;
use rook_core::{BindingId, ExprId, ParamId, ScopeId, SymbolId};
use std::collections::{BTreeMap, BTreeSet};

/// Structural kind of a lexical scope node inside [`super::ScopeGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScopeKind {
    /// Root immutable `base` package namespace scope.
    BasePackage,
    /// Imported package namespace scope chained between `BasePackage` and `GlobalEnv`.
    PackageImport {
        /// Interned package name symbol.
        package: SymbolId,
    },
    /// Top-level `.GlobalEnv` module scope.
    GlobalEnv,
    /// Lexical closure environment frame (`function(...)` or `\(...)`).
    Function {
        /// Originating [`ExprId`] of the `ExprKind::Lambda` node.
        expr: ExprId,
    },
    /// Braced `{ ... }` compound block sharing variable bindings with `frame_scope`.
    Block {
        /// Originating [`ExprId`] of the `ExprKind::Block` node.
        expr: ExprId,
        /// Enclosing `GlobalEnv` or `Function` frame owning variables assigned in this block.
        frame_scope: ScopeId,
    },
    /// `for (var in iter) body` loop region sharing variable bindings with `frame_scope`.
    ForLoop {
        /// Originating [`ExprId`] of the `ExprKind::For` node.
        expr: ExprId,
        /// Enclosing `GlobalEnv` or `Function` frame owning the loop induction variable.
        frame_scope: ScopeId,
        /// Bound induction variable handle (`None` for degenerate anonymous slots).
        loop_var: Option<BindingId>,
    },
}

/// Declaration provenance of a [`BindingNode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindingOrigin {
    /// Builtin primitive or function exported by `base`.
    BaseBuiltin,
    /// Symbol imported from an external package namespace.
    ImportedSymbol {
        /// Interned package name symbol.
        package: SymbolId,
    },
    /// Variable bound in `.GlobalEnv`.
    GlobalVar,
    /// Formal closure parameter (`ParamId`).
    Parameter(
        /// AST formal parameter identifier.
        ParamId,
    ),
    /// Local variable assigned via `<-`, `:=`, `=`, or `->` inside a function frame.
    LocalVar,
    /// `for`-loop induction variable bound in the enclosing frame.
    LoopVar,
}

/// Static callability classification of a binding, governing R's `SymbolLookup::Callable` rule
/// (`c <- 42; c(1, 2)` skips non-function binding `c <- 42` to resolve `base::c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindingCategory {
    /// Statically proven callable (`CLOSXP` / `BUILTINSXP` / `SPECIALSXP`).
    CallableKnown,
    /// Statically proven non-callable data value (`Int`, `Double`, `Character`, `Logical`, `Null`, `List`, etc.).
    NonCallableKnown,
    /// Dynamically typed binding (e.g. formal parameter or unknown call result) that may be callable at runtime.
    UnknownDynamic,
}

impl BindingCategory {
    /// Computes the join of two [`BindingCategory`] states when a variable is reassigned.
    ///
    /// # Arguments
    /// * `other` - Category of a subsequent assignment to the same binding.
    ///
    /// # Returns
    /// Preserved category if identical, otherwise [`Self::UnknownDynamic`].
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::CallableKnown, Self::CallableKnown) => Self::CallableKnown,
            (Self::NonCallableKnown, Self::NonCallableKnown) => Self::NonCallableKnown,
            _ => Self::UnknownDynamic,
        }
    }
}

/// Arena-indexed variable, parameter, or builtin binding inside [`super::ScopeGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingNode {
    /// Unique 1-based handle of this binding.
    pub id: BindingId,
    /// Interned symbol identifier.
    pub name: SymbolId,
    /// Owning frame scope (`BasePackage`, `PackageImport`, `GlobalEnv`, or `Function`).
    pub scope: ScopeId,
    /// Declaration provenance.
    pub origin: BindingOrigin,
    /// Callability classification used by [`SymbolLookup::Callable`].
    pub category: BindingCategory,
    /// Joined static [`RTypeLattice`] state across all definitions of this binding.
    pub ty: RTypeLattice,
    /// If this binding holds a single known `Lambda` definition, its function [`ScopeId`].
    pub known_lambda_scope: Option<ScopeId>,
    /// Number of assignments writing to this binding (`0` for unwritten builtins/parameters).
    pub write_count: u32,
    /// `true` if read or written from a nested inner `Function` scope (closure capture).
    pub is_captured: bool,
    /// `true` if mutated via `<<-` or `->>` super-assignment.
    pub is_mutated_by_super_assign: bool,
}

/// Arena-indexed lexical scope node inside [`super::ScopeGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeNode {
    /// Unique 1-based handle of this scope.
    pub id: ScopeId,
    /// Structural [`ScopeKind`] of this scope.
    pub kind: ScopeKind,
    /// Lexical parent scope (`None` only for the root `BasePackage` scope).
    pub parent: Option<ScopeId>,
    /// Deterministic symbol-to-binding table owned directly by this frame scope.
    pub bindings: BTreeMap<SymbolId, BindingId>,
    /// Outer bindings read or written as upvalues inside this function scope.
    pub captured_upvalues: BTreeSet<BindingId>,
    /// Enclosing upvalues explicitly mutated via `<<-` or `->>` from within this scope.
    pub mutated_upvalues: BTreeSet<BindingId>,
    /// Computed [`ScopePurity`] (`ClosedWellBehaved`, `ReadsFrameOnly`, or `DynamicNseEscape`).
    pub purity: ScopePurity,
}

impl ScopeNode {
    /// Returns the variable-owning frame [`ScopeId`] (`self.id` for frames; `frame_scope` for blocks/loops).
    ///
    /// # Returns
    /// Frame [`ScopeId`] where local variable assignments `x <- v` reside.
    #[must_use]
    pub const fn owning_frame(&self) -> ScopeId {
        match self.kind {
            ScopeKind::BasePackage
            | ScopeKind::PackageImport { .. }
            | ScopeKind::GlobalEnv
            | ScopeKind::Function { .. } => self.id,
            ScopeKind::Block { frame_scope, .. } | ScopeKind::ForLoop { frame_scope, .. } => {
                frame_scope
            }
        }
    }
}

/// Lookup discipline distinguishing value reads from function-callee lookups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolLookup {
    /// Value-position variable read (`x + 1`), matching any binding regardless of callability.
    Variable,
    /// Callee-position lookup (`c(1, 2)`), skipping [`BindingCategory::NonCallableKnown`] bindings!
    Callable,
}

/// Detailed result of resolving a symbol in [`super::ScopeGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolResolution {
    /// Resolved directly to `BindingId` with zero skipped bindings or dynamic ambiguity.
    Exact(
        /// Target [`BindingId`].
        BindingId,
    ),
    /// Resolved to `callable` after skipping one or more inner non-callable bindings (`c <- 42; c(1, 2)`).
    CallableAfterSkipping {
        /// Resolved outer callable [`BindingId`].
        callable: BindingId,
        /// Inner [`BindingCategory::NonCallableKnown`] bindings skipped along the lexical chain.
        skipped_non_functions: Vec<BindingId>,
    },
    /// Encountered an [`BindingCategory::UnknownDynamic`] binding during callable lookup.
    ///
    /// Carries an optional static outer callable fallback if the candidate is non-callable at runtime.
    DynamicCallableWithFallback {
        /// Innermost `UnknownDynamic` candidate [`BindingId`].
        dynamic_candidate: BindingId,
        /// Outer known callable [`BindingId`] if `dynamic_candidate` turns out not to be a function.
        outer_callable: Option<BindingId>,
        /// Any inner `NonCallableKnown` bindings skipped prior to `dynamic_candidate`.
        skipped_non_functions: Vec<BindingId>,
    },
    /// Symbol is not statically bound in any enclosing lexical, imported, or `base` scope.
    UnboundDynamic(
        /// Unresolved [`SymbolId`].
        SymbolId,
    ),
}

impl SymbolResolution {
    /// Returns the primary [`BindingId`] referenced by this resolution, if statically anchored.
    ///
    /// # Returns
    /// `Some(BindingId)` for `Exact`, `CallableAfterSkipping`, or `DynamicCallableWithFallback`; `None` for `UnboundDynamic`.
    #[must_use]
    pub const fn primary_binding(&self) -> Option<BindingId> {
        match self {
            Self::Exact(bid) => Some(*bid),
            Self::CallableAfterSkipping { callable, .. } => Some(*callable),
            Self::DynamicCallableWithFallback {
                dynamic_candidate, ..
            } => Some(*dynamic_candidate),
            Self::UnboundDynamic(_) => None,
        }
    }
}

/// Resolution record for a `<<-` or `->>` super-assignment target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SuperAssignTarget {
    /// Target [`BindingId`] mutated in an enclosing `Function` frame or created/updated in `GlobalEnv`.
    pub binding: BindingId,
    /// Enclosing frame [`ScopeId`] owning `binding`.
    pub target_frame: ScopeId,
    /// Whether `binding` had to be newly created in `.GlobalEnv` because no enclosing lexical frame bound it.
    pub created_in_global: bool,
}
