// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Promise strictness, side-effect summaries, and `PromiseBox` bypass proofs (`rook-sema::strictness`).

use crate::purity::ScopePurity;
use core::fmt;

/// Static demand classification of a formal parameter within its enclosing function body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DemandClass {
    /// Unconditionally evaluated before any observable side effect, warning, or error in the body.
    AlwaysForcedFirst,
    /// Evaluated conditionally (`if`/`else`, loop body) or after a potentially effectful operation.
    ConditionallyForced,
    /// Never referenced as a value or promise inside the function body (`f <- function(a, b) a`).
    NeverForced,
    /// Unevaluated argument AST is inspected via `substitute(param)` (requires promise expression metadata).
    CapturedBySubstitute,
    /// Variadic `...` (or argument forwarded through `...`) whose lazy promises must pass through intact.
    ForwardedViaDots,
}

impl DemandClass {
    /// Returns canonical snake-case spelling for `--emit-sema` diagnostics.
    ///
    /// # Returns
    /// Static label slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AlwaysForcedFirst => "always_forced_first",
            Self::ConditionallyForced => "conditionally_forced",
            Self::NeverForced => "never_forced",
            Self::CapturedBySubstitute => "captured_by_substitute",
            Self::ForwardedViaDots => "forwarded_via_dots",
        }
    }
}

impl fmt::Display for DemandClass {
    /// Formats [`DemandClass`] using [`Self::as_str`].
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
        f.write_str(self.as_str())
    }
}

/// Monotone static summary of an expression's observable evaluation effects.
///
/// Ordered from purest (`PureNoError`) to most general (`ArbitrarySideEffect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EffectSummary {
    /// Guaranteed pure, total, and environment-independent (literals, `NULL`, lambda creation).
    PureNoError,
    /// Environment-independent pure computation that may emit a warning or domain error (`1L / 0L`, overflow).
    PureMayWarnOrError,
    /// Reads lexical or `.GlobalEnv` bindings (which may also error if unbound) without mutating frames.
    ReadsEnv,
    /// Mutates local or super-assigned lexical bindings (`<-`, `<<-`) without external I/O or NSE.
    MutatesEnv,
    /// Arbitrary I/O, condition signaling (`stop`, `warning`), control transfer, or dynamic NSE call.
    ArbitrarySideEffect,
}

impl EffectSummary {
    /// Computes the least upper bound (`max`) of two sequential or combined [`EffectSummary`] values.
    ///
    /// # Arguments
    /// * `other` - Effect summary of a sibling or child subexpression.
    ///
    /// # Returns
    /// Combined [`EffectSummary`].
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::ArbitrarySideEffect, _) | (_, Self::ArbitrarySideEffect) => {
                Self::ArbitrarySideEffect
            }
            (Self::MutatesEnv, _) | (_, Self::MutatesEnv) => Self::MutatesEnv,
            (Self::ReadsEnv, _) | (_, Self::ReadsEnv) => Self::ReadsEnv,
            (Self::PureMayWarnOrError, _) | (_, Self::PureMayWarnOrError) => {
                Self::PureMayWarnOrError
            }
            (Self::PureNoError, Self::PureNoError) => Self::PureNoError,
        }
    }

    /// Returns `true` when evaluating this expression earlier or later could be observed via
    /// warnings, errors, binding mutations, or I/O.
    ///
    /// # Returns
    /// `false` only for [`Self::PureNoError`], `true` otherwise.
    #[must_use]
    pub const fn has_observable_order(self) -> bool {
        !matches!(self, Self::PureNoError)
    }

    /// Returns canonical snake-case spelling for `--emit-sema`.
    ///
    /// # Returns
    /// Static label slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PureNoError => "pure_no_error",
            Self::PureMayWarnOrError => "pure_may_warn_or_error",
            Self::ReadsEnv => "reads_env",
            Self::MutatesEnv => "mutates_env",
            Self::ArbitrarySideEffect => "arbitrary_side_effect",
        }
    }
}

impl fmt::Display for EffectSummary {
    /// Formats [`EffectSummary`] using [`Self::as_str`].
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
        f.write_str(self.as_str())
    }
}

/// Call-site argument lowering decision determining whether heap `PromiseBox` allocation can be elided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PromiseEvalMode {
    /// Argument can be evaluated eagerly at the call site and passed as a direct SSA value.
    BypassToEagerSsa,
    /// Argument must remain wrapped in a lazy `PromiseBox` (or retain unevaluated AST metadata).
    LazyPromiseRequired,
}

impl fmt::Display for PromiseEvalMode {
    /// Formats [`PromiseEvalMode`] as `"eager_ssa"` or `"lazy_promise"`.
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
        match self {
            Self::BypassToEagerSsa => f.write_str("eager_ssa"),
            Self::LazyPromiseRequired => f.write_str("lazy_promise"),
        }
    }
}

/// Proves whether a call-site argument with `arg_effect` passed to a parameter with `demand`
/// inside a callee of `callee_purity` can safely bypass lazy `PromiseBox` allocation.
///
/// Soundness invariants preserved:
/// 1. `DynamicNseEscape` callees or `CapturedBySubstitute` / `ForwardedViaDots` parameters *always*
///    preserve lazy promises so NSE reflection (`substitute`, `sys.frame`, `...`) observes the exact AST.
/// 2. `AlwaysForcedFirst` parameters in non-escaping callees evaluate unconditionally before any other
///    effect in the callee, so eager evaluation at the call site preserves exact R evaluation order.
/// 3. `PureNoError` arguments (constants, closures) in `ClosedWellBehaved` callees never warn, error,
///    or touch environments, so eliding `PromiseBox` is unobservable even for `ConditionallyForced` / `NeverForced`.
///
/// # Arguments
/// * `demand` - Formal parameter [`DemandClass`] in the callee.
/// * `callee_purity` - Callee [`ScopePurity`].
/// * `arg_effect` - Call-site argument [`EffectSummary`].
///
/// # Returns
/// [`PromiseEvalMode::BypassToEagerSsa`] when proven safe, otherwise [`PromiseEvalMode::LazyPromiseRequired`].
#[must_use]
pub const fn decide_promise_eval(
    demand: DemandClass,
    callee_purity: ScopePurity,
    arg_effect: EffectSummary,
) -> PromiseEvalMode {
    if matches!(callee_purity, ScopePurity::DynamicNseEscape) {
        return PromiseEvalMode::LazyPromiseRequired;
    }
    match demand {
        DemandClass::CapturedBySubstitute | DemandClass::ForwardedViaDots => {
            PromiseEvalMode::LazyPromiseRequired
        }
        DemandClass::AlwaysForcedFirst => PromiseEvalMode::BypassToEagerSsa,
        DemandClass::ConditionallyForced | DemandClass::NeverForced => {
            if matches!(callee_purity, ScopePurity::ClosedWellBehaved)
                && !arg_effect.has_observable_order()
            {
                PromiseEvalMode::BypassToEagerSsa
            } else {
                PromiseEvalMode::LazyPromiseRequired
            }
        }
    }
}
