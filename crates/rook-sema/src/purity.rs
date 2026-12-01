// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Scope purity classification and `base` primitive shadowing guards (`rook-sema::purity`).

use core::fmt;
use rook_core::BindingId;

/// Lexical frame discipline determining whether local variables may be promoted to SSA registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScopePurity {
    /// Closed lexical scope with zero frame reflection or dynamic NSE calls.
    ///
    /// All non-escaped local variables are eligible for direct unboxed SSA register promotion.
    ClosedWellBehaved,
    /// Reads call/promise metadata (`match.call`, `deparse(substitute(param))`, `missing`) only.
    ///
    /// Values stay in SSA while emitting read-only frame metadata.
    ReadsFrameOnly,
    /// Arbitrary dynamic frame access or NSE possible (`eval`, `assign`, `get`, `sys.frame`, etc.).
    ///
    /// Materializes a first-class runtime `EnvRef` frame with deoptimization hooks.
    DynamicNseEscape,
}

impl ScopePurity {
    /// Computes the join (`max`) of two [`ScopePurity`] classifications.
    ///
    /// # Arguments
    /// * `other` - Purity classification of a child expression or nested block.
    ///
    /// # Returns
    /// Conservative upper-bound [`ScopePurity`].
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::DynamicNseEscape, _) | (_, Self::DynamicNseEscape) => Self::DynamicNseEscape,
            (Self::ReadsFrameOnly, _) | (_, Self::ReadsFrameOnly) => Self::ReadsFrameOnly,
            (Self::ClosedWellBehaved, Self::ClosedWellBehaved) => Self::ClosedWellBehaved,
        }
    }

    /// Returns `true` when local bindings can be held in SSA values (`ClosedWellBehaved` or `ReadsFrameOnly`).
    ///
    /// # Returns
    /// `true` unless [`Self::DynamicNseEscape`].
    #[must_use]
    pub const fn allows_ssa_locals(self) -> bool {
        !matches!(self, Self::DynamicNseEscape)
    }

    /// Returns canonical snake-case spelling for diagnostics.
    ///
    /// # Returns
    /// Static label slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClosedWellBehaved => "closed_well_behaved",
            Self::ReadsFrameOnly => "reads_frame_only",
            Self::DynamicNseEscape => "dynamic_nse_escape",
        }
    }
}

impl fmt::Display for ScopePurity {
    /// Formats [`ScopePurity`] using [`Self::as_str`].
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

/// Core `base` primitives tracked by fast-path lowering and speculative loop versioning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuardedPrimitive {
    /// `+` addition / unary plus primitive.
    Add,
    /// `-` subtraction / unary minus primitive.
    Sub,
    /// `*` multiplication primitive.
    Mul,
    /// `/` division primitive.
    Div,
    /// `[` single-bracket subsetting primitive.
    SubsetSingle,
    /// `[[` double-bracket extraction primitive.
    SubsetDouble,
    /// `:` compact sequence operator.
    Seq,
    /// `for` loop control primitive.
    For,
    /// `if` conditional control primitive.
    If,
    /// `c` vector concatenation primitive.
    Combine,
    /// `sum` reduction primitive.
    Sum,
    /// `length` cardinality inquiry primitive.
    Length,
}

impl GuardedPrimitive {
    /// Ordered slice of all 12 tracked `base` primitives.
    pub const ALL: [Self; 12] = [
        Self::Add,
        Self::Sub,
        Self::Mul,
        Self::Div,
        Self::SubsetSingle,
        Self::SubsetDouble,
        Self::Seq,
        Self::For,
        Self::If,
        Self::Combine,
        Self::Sum,
        Self::Length,
    ];

    /// Returns the exact R symbol spelling of this primitive.
    ///
    /// # Returns
    /// Static R symbol name (`"+"`, `"c"`, `"length"`, etc.).
    #[must_use]
    pub const fn symbol_name(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::SubsetSingle => "[",
            Self::SubsetDouble => "[[",
            Self::Seq => ":",
            Self::For => "for",
            Self::If => "if",
            Self::Combine => "c",
            Self::Sum => "sum",
            Self::Length => "length",
        }
    }

    /// Maps an R symbol spelling to its [`GuardedPrimitive`], if tracked.
    ///
    /// # Arguments
    /// * `name` - Candidate symbol name string.
    ///
    /// # Returns
    /// `Some(GuardedPrimitive)` for the 12 tracked primitives, otherwise `None`.
    #[must_use]
    pub fn from_symbol_name(name: &str) -> Option<Self> {
        match name {
            "+" => Some(Self::Add),
            "-" => Some(Self::Sub),
            "*" => Some(Self::Mul),
            "/" => Some(Self::Div),
            "[" => Some(Self::SubsetSingle),
            "[[" => Some(Self::SubsetDouble),
            ":" => Some(Self::Seq),
            "for" => Some(Self::For),
            "if" => Some(Self::If),
            "c" => Some(Self::Combine),
            "sum" => Some(Self::Sum),
            "length" => Some(Self::Length),
            _ => None,
        }
    }
}

impl fmt::Display for GuardedPrimitive {
    /// Formats [`GuardedPrimitive`] as its R symbol name.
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
        f.write_str(self.symbol_name())
    }
}

/// Static proof or guard requirement for a [`GuardedPrimitive`] at a scope or call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimitiveGuardStatus {
    /// Proven unshadowed across all enclosing lexical frames and `.GlobalEnv`.
    ///
    /// Non-callable variable bindings like `c <- 42` are skipped by R's callable lookup.
    ProvenUnshadowed,
    /// Requires a runtime epoch or callable check before entering fast loops.
    ///
    /// Triggered by dynamic NSE (`assign`/`attach`) or an `UnknownDynamic` parameter along the chain.
    RequiresRuntimeEpochGuard,
    /// Explicitly shadowed by a known lexical or `.GlobalEnv` callable binding (`+ <- function(...)`).
    StaticallyShadowed(
        /// Shadowing callable [`BindingId`].
        BindingId,
    ),
}

impl fmt::Display for PrimitiveGuardStatus {
    /// Formats [`PrimitiveGuardStatus`] for diagnostics.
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
            Self::ProvenUnshadowed => f.write_str("unshadowed"),
            Self::RequiresRuntimeEpochGuard => f.write_str("runtime_guard"),
            Self::StaticallyShadowed(bid) => write!(f, "shadowed_by({bid})"),
        }
    }
}

/// Builtin behavior category of standard `base` symbols for purity and effect classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BaseBuiltinClass {
    /// Strict, frame-pure mathematical, logical, vector, or array primitive (`+`, `c`, `sum`, `sin`, `[`, etc.).
    StrictPureOrWarn,
    /// Reads caller/current frame metadata without mutating bindings (`match.call`, `missing`, `sys.call`, `sys.nframe`).
    FrameMetadataReader,
    /// `substitute` special form (is `ReadsFrameOnly` when applied to a formal parameter, else `DynamicNseEscape`).
    SubstituteSpecial,
    /// `deparse` formatting function (pure on values; combines with `substitute(param)` as `ReadsFrameOnly`).
    Deparse,
    /// Arbitrary dynamic environment access, mutation, or NSE (`eval`, `assign`, `get`, etc.).
    ///
    /// Includes `eval`, `evalq`, `assign`, `get`, `rm`, `attach`, `environment`, `sys.frame`, `parent.frame`, `local`, and `do.call`.
    DynamicNse,
    /// Condition signaling or I/O builtin (`stop`, `warning`, `message`, `print`, `cat`, `UseMethod`, `NextMethod`).
    EffectfulRuntime,
}

/// Classifies a `base` package symbol name into its [`BaseBuiltinClass`], if it is a known `base` builtin.
///
/// # Arguments
/// * `name` - Resolved UTF-8 symbol name.
///
/// # Returns
/// `Some(BaseBuiltinClass)` for recognized `base` symbols, or `None` for non-builtin names.
#[must_use]
pub fn classify_base_symbol(name: &str) -> Option<BaseBuiltinClass> {
    match name {
        "+" | "-" | "*" | "/" | "^" | "**" | ":" | "%%" | "%/%" | "%*%" | "%in%" | "%o%"
        | "%x%" | "<" | "<=" | ">" | ">=" | "==" | "!=" | "!" | "&" | "&&" | "|" | "||" | "["
        | "[[" | "$" | "@" | "[<-" | "[[<-" | "$<-" | "@<-" | "<-" | "<<-" | "=" | "for" | "if"
        | "while" | "repeat" | "return" | "c" | "list" | "sum" | "prod" | "min" | "max"
        | "range" | "mean" | "length" | "seq" | "seq.int" | "seq_len" | "seq_along" | "rep"
        | "rep.int" | "rep_len" | "matrix" | "array" | "t" | "aperm" | "names" | "names<-"
        | "dim" | "dim<-" | "attr" | "attr<-" | "attributes" | "class" | "class<-" | "unclass"
        | "inherits" | "sin" | "cos" | "tan" | "exp" | "log" | "sqrt" | "abs" | "floor"
        | "ceiling" | "trunc" | "round" | "signif" | "is.na" | "is.nan" | "is.finite"
        | "is.infinite" | "is.null" | "isTRUE" | "isFALSE" | "any" | "all" | "xor" | "cumsum"
        | "cumprod" | "cummin" | "cummax" | "pmin" | "pmax" | "as.numeric" | "as.double"
        | "as.integer" | "as.logical" | "as.character" | "as.complex" | "as.raw" | "as.list"
        | "numeric" | "double" | "integer" | "logical" | "character" | "complex" | "raw"
        | "typeof" | "mode" | "storage.mode" | "nrow" | "ncol" | "rowSums" | "colSums"
        | "rowMeans" | "colMeans" | "diag" | "crossprod" | "tcrossprod" | "outer" | "solve" => {
            Some(BaseBuiltinClass::StrictPureOrWarn)
        }
        "match.call" | "missing" | "sys.call" | "sys.nframe" => {
            Some(BaseBuiltinClass::FrameMetadataReader)
        }
        "substitute" => Some(BaseBuiltinClass::SubstituteSpecial),
        "deparse" => Some(BaseBuiltinClass::Deparse),
        "eval" | "evalq" | "assign" | "get" | "mget" | "rm" | "remove" | "attach" | "detach"
        | "environment" | "sys.frame" | "sys.frames" | "sys.parent" | "sys.function"
        | "parent.frame" | "local" | "do.call" | "bquote" => Some(BaseBuiltinClass::DynamicNse),
        "stop"
        | "warning"
        | "message"
        | "print"
        | "cat"
        | "str"
        | "dput"
        | "tryCatch"
        | "withCallingHandlers"
        | "withRestarts"
        | "invokeRestart"
        | "on.exit"
        | "UseMethod"
        | "NextMethod"
        | "switch" => Some(BaseBuiltinClass::EffectfulRuntime),
        _ => None,
    }
}
