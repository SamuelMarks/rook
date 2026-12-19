// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lexical scope graph, `Variable` vs `Callable` lookup, and upvalue tracking (`rook-sema::scope`).

use crate::lattice::RTypeLattice;
use crate::purity::{GuardedPrimitive, PrimitiveGuardStatus, ScopePurity, classify_base_symbol};
use rook_core::{BindingId, ExprId, ParamId, ScopeId, SymbolId};
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;
use std::collections::{BTreeMap, BTreeSet};

/// Structural kind of a lexical scope node inside [`ScopeGraph`].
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

/// Arena-indexed variable, parameter, or builtin binding inside [`ScopeGraph`].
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

/// Arena-indexed lexical scope node inside [`ScopeGraph`].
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

/// Detailed result of resolving a symbol in [`ScopeGraph`].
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

/// Standard `base` symbol names pre-populated into the root `BasePackage` scope.
const DEFAULT_BASE_SYMBOLS: &[&str] = &[
    "+",
    "-",
    "*",
    "/",
    "^",
    "**",
    ":",
    "%%",
    "%/%",
    "%*%",
    "%in%",
    "%o%",
    "%x%",
    "<",
    "<=",
    ">",
    ">=",
    "==",
    "!=",
    "!",
    "&",
    "&&",
    "|",
    "||",
    "[",
    "[[",
    "$",
    "@",
    "[<-",
    "[[<-",
    "$<-",
    "@<-",
    "for",
    "if",
    "while",
    "repeat",
    "return",
    "c",
    "list",
    "sum",
    "prod",
    "min",
    "max",
    "range",
    "mean",
    "length",
    "seq",
    "seq.int",
    "seq_len",
    "seq_along",
    "rep",
    "rep.int",
    "rep_len",
    "matrix",
    "array",
    "t",
    "aperm",
    "names",
    "names<-",
    "dim",
    "dim<-",
    "attr",
    "attr<-",
    "attributes",
    "class",
    "class<-",
    "unclass",
    "inherits",
    "sin",
    "cos",
    "tan",
    "exp",
    "log",
    "sqrt",
    "abs",
    "floor",
    "ceiling",
    "trunc",
    "round",
    "signif",
    "is.na",
    "is.nan",
    "is.finite",
    "is.infinite",
    "is.null",
    "isTRUE",
    "isFALSE",
    "any",
    "all",
    "xor",
    "cumsum",
    "cumprod",
    "cummin",
    "cummax",
    "pmin",
    "pmax",
    "as.numeric",
    "as.double",
    "as.integer",
    "as.logical",
    "as.character",
    "as.complex",
    "as.raw",
    "as.list",
    "numeric",
    "double",
    "integer",
    "logical",
    "character",
    "complex",
    "raw",
    "typeof",
    "mode",
    "storage.mode",
    "nrow",
    "ncol",
    "rowSums",
    "colSums",
    "rowMeans",
    "colMeans",
    "diag",
    "crossprod",
    "tcrossprod",
    "outer",
    "solve",
    "match.call",
    "missing",
    "sys.call",
    "sys.nframe",
    "substitute",
    "deparse",
    "%|%",
    "%||%",
    "Tailcall",
    "declare",
    "identity",
    "sort_by",
    "use",
    "lapply",
    "sapply",
    "vapply",
    "apply",
    "Map",
    "Reduce",
    "Filter",
    "eval",
    "evalq",
    "assign",
    "get",
    "mget",
    "rm",
    "remove",
    "attach",
    "detach",
    "environment",
    "sys.frame",
    "sys.frames",
    "sys.parent",
    "sys.function",
    "parent.frame",
    "local",
    "do.call",
    "bquote",
    "exists",
    "ls",
    "objects",
    "delayedAssign",
    "stop",
    "warning",
    "message",
    "print",
    "cat",
    "str",
    "dput",
    "tryCatch",
    "withCallingHandlers",
    "withRestarts",
    "invokeRestart",
    "on.exit",
    "UseMethod",
    "NextMethod",
    "Recall",
    "switch",
    "data.frame",
    "is.data.frame",
    "as.data.frame",
    "row.names",
    "row.names<-",
    ".row_names_info",
    "NROW",
    "NCOL",
    "make.names",
    "make.unique",
    "summary",
    "with",
    "within",
    "subset",
    "transform",
    "is.factor",
    "is.ordered",
    "ordered",
    "as.factor",
    "as.ordered",
    "droplevels",
    "interaction",
    "split",
    "unsplit",
    "tapply",
    "by",
    "ave",
    "aggregate",
    "table",
    "is.table",
    "as.table",
    "ftable",
    "xtabs",
    "margin.table",
    "marginSums",
    "prop.table",
    "proportions",
    "addmargins",
    "merge",
    "cut",
    "findInterval",
    "Sys.Date",
    "Sys.time",
    "Sys.timezone",
    "proc.time",
    "system.time",
    "as.Date",
    "weekdays",
    "months",
    "quarters",
    "julian",
    "as.POSIXct",
    "as.POSIXlt",
    "strptime",
    "strftime",
    "difftime",
    "as.difftime",
    "units",
    "units<-",
    "simplify2array",
    "match.fun",
    "mapply",
    "eapply",
    "rapply",
    "Find",
    "Position",
    "Negate",
    "Vectorize",
    "union",
    "intersect",
    "setdiff",
    "setequal",
    "is.element",
    "append",
    "replace",
    "rle",
    "inverse.rle",
    "diff",
    "scale",
    "expand.grid",
    "combn",
    "max.col",
    "row",
    "col",
    "slice.index",
    "bitwNot",
    "bitwAnd",
    "bitwOr",
    "bitwXor",
    "bitwShiftL",
    "bitwShiftR",
    "options",
    "getOption",
    ".Platform",
    "R.version",
    "R.version.string",
    "R.Version",
    "capabilities",
    "extSoftVersion",
    "grep",
    "grepl",
    "grepv",
    "sub",
    "gsub",
    "regexpr",
    "gregexpr",
    "regexec",
    "gregexec",
    "regmatches",
    "regmatches<-",
    "strsplit",
    "sort.int",
    "nzchar",
    "startsWith",
    "endsWith",
    "chartr",
    "strrep",
    "strtrim",
    "strwrap",
    "abbreviate",
    "adist",
    "agrep",
    "agrepl",
    "strtoi",
    "formatC",
    "prettyNum",
    "Encoding",
    "Encoding<-",
    "enc2utf8",
    "enc2native",
    "validUTF8",
    "validEnc",
    "utf8ToInt",
    "intToUtf8",
    "iconv",
    "iconvlist",
    "charToRaw",
    "rawToChar",
    "Sys.getlocale",
    "Sys.setlocale",
    "cosh",
    "sinh",
    "tanh",
    "acosh",
    "asinh",
    "atanh",
    "cospi",
    "sinpi",
    "tanpi",
    "gamma",
    "lgamma",
    "digamma",
    "trigamma",
    "factorial",
    "lfactorial",
    "erf",
    "erfc",
    "psigamma",
    "beta",
    "lbeta",
    "choose",
    "lchoose",
    "atan2",
    "besselI",
    "besselJ",
    "besselK",
    "besselY",
    "set.seed",
    "RNGkind",
    "RNGversion",
    "sample",
    "sample.int",
    "dnorm",
    "pnorm",
    "qnorm",
    "rnorm",
    "dunif",
    "punif",
    "qunif",
    "runif",
    "dexp",
    "pexp",
    "qexp",
    "rexp",
    "dgamma",
    "pgamma",
    "qgamma",
    "rgamma",
    "dchisq",
    "pchisq",
    "qchisq",
    "rchisq",
    "dt",
    "pt",
    "qt",
    "rt",
    "df",
    "pf",
    "qf",
    "rf",
    "dbeta",
    "pbeta",
    "qbeta",
    "rbeta",
    "dlnorm",
    "plnorm",
    "qlnorm",
    "rlnorm",
    "dweibull",
    "pweibull",
    "qweibull",
    "rweibull",
    "dcauchy",
    "pcauchy",
    "qcauchy",
    "rcauchy",
    "dlogis",
    "plogis",
    "qlogis",
    "rlogis",
    "dbinom",
    "pbinom",
    "qbinom",
    "rbinom",
    "dpois",
    "ppois",
    "qpois",
    "rpois",
    "dgeom",
    "pgeom",
    "qgeom",
    "rgeom",
    "dnbinom",
    "pnbinom",
    "qnbinom",
    "rnbinom",
    "dhyper",
    "phyper",
    "qhyper",
    "rhyper",
    "dmultinom",
    "rmultinom",
    "dwilcox",
    "pwilcox",
    "qwilcox",
    "rwilcox",
    "dsignrank",
    "psignrank",
    "qsignrank",
    "rsignrank",
    "ptukey",
    "qtukey",
    "p.adjust",
    "p.adjust.methods",
    "median",
    "quantile",
    "IQR",
    "mad",
    "fivenum",
    "weighted.mean",
    "var",
    "sd",
    "cov",
    "cor",
    "cov2cor",
    "mahalanobis",
    "dist",
    "as.matrix",
    "fft",
    "mvfft",
    "convolve",
    "filter",
    "acf",
    "pacf",
    "ccf",
    "uniroot",
    "polyroot",
    "integrate",
    "approx",
    "approxfun",
    "spline",
    "splinefun",
    "optimize",
    "optimise",
    "optim",
    "nlminb",
    "nlm",
    "as.formula",
    "formula",
    "terms",
    "terms.formula",
    "delete.response",
    "na.omit",
    "na.fail",
    "na.pass",
    "model.frame",
    "model.response",
    "model.offset",
    "model.weights",
    "model.matrix",
    "contr.treatment",
    "contr.sum",
    "contr.helmert",
    "contr.poly",
    "contrasts",
    "contrasts<-",
    "lm",
    "lm.fit",
    "lm.wfit",
    "summary.lm",
    "predict.lm",
    "gaussian",
    "binomial",
    "poisson",
    "Gamma",
    "quasi",
    "quasibinomial",
    "quasipoisson",
    "glm.control",
    "glm",
    "glm.fit",
    "summary.glm",
    "predict.glm",
    "residuals.glm",
    "vcov.glm",
    "coef",
    "coefficients",
    "residuals",
    "resid",
    "fitted",
    "fitted.values",
    "vcov",
    "confint",
    "predict",
    "anova",
    "anova.lm",
    "anova.glm",
    "deviance",
    "df.residual",
    "nobs",
    "logLik",
    "AIC",
    "BIC",
    "hatvalues",
    "cooks.distance",
    "rstandard",
    "rstudent",
    "t.test",
    "wilcox.test",
    "chisq.test",
    "fisher.test",
    "prop.test",
    "binom.test",
    "ks.test",
    "var.test",
    "cor.test",
    "shapiro.test",
    "kmeans",
    "stdin",
    "stdout",
    "stderr",
    "file",
    "gzfile",
    "bzfile",
    "xzfile",
    "fifo",
    "unz",
    "url",
    "pipe",
    "textConnection",
    "textConnectionValue",
    "rawConnection",
    "rawConnectionValue",
    "gzcon",
    "memCompress",
    "memDecompress",
    "socketConnection",
    "serverSocket",
    "socketAccept",
    "socketSelect",
    "open",
    "close",
    "isOpen",
    "isIncomplete",
    "isSeekable",
    "flush",
    "seek",
    "truncate",
    "pushBack",
    "pushBackLength",
    "showConnections",
    "getConnection",
    "closeAllConnections",
    "sink",
    "sink.number",
    "capture.output",
    "readLines",
    "writeLines",
    "readChar",
    "writeChar",
    "scan",
    "count.fields",
    "read.table",
    "read.csv",
    "read.csv2",
    "read.delim",
    "read.delim2",
    "write.table",
    "write.csv",
    "write.csv2",
    "writeBin",
    "readBin",
    "source",
    "sys.source",
    "parse",
    "str2lang",
    "str2expression",
    "dump",
    "dget",
    "getwd",
    "setwd",
    "file.path",
    "path.expand",
    "basename",
    "dirname",
    "normalizePath",
    "file.exists",
    "dir.exists",
    "file.create",
    "file.remove",
    "unlink",
    "file.rename",
    "file.copy",
    "file.append",
    "file.info",
    "file.size",
    "file.mtime",
    "file.mode",
    "file.access",
    "dir.create",
    "list.files",
    "dir",
    "list.dirs",
    "tempdir",
    "tempfile",
    "Sys.glob",
    "Sys.getenv",
    "Sys.setenv",
    "Sys.unsetenv",
    "Sys.getpid",
    "Sys.info",
    "Sys.which",
    "Sys.sleep",
    "Sys.chmod",
    "Sys.umask",
    "system2",
    "system",
    "serialize",
    "unserialize",
    "saveRDS",
    "readRDS",
    "save",
    "load",
    "loadNamespace",
    "unloadNamespace",
    "isNamespaceLoaded",
    "loadedNamespaces",
    "asNamespace",
    "getNamespace",
    "isNamespace",
    "getNamespaceName",
    "getNamespaceVersion",
    "getNamespaceExports",
    "getNamespaceImports",
    "getExportedValue",
    "attachNamespace",
    "library",
    "require",
    "requireNamespace",
    "use",
    "attach",
    "detach",
    "search",
    "searchpaths",
    ".libPaths",
    "find.package",
    "path.package",
    "system.file",
    "packageVersion",
    "packageDescription",
    "package_version",
    "numeric_version",
    "data",
    "assign",
    "environmentName",
    "parent.env",
    "parent.env<-",
    "list2env",
    "paste",
    "paste0",
    "sprintf",
    "nchar",
    "substr",
    "substring",
    "toupper",
    "tolower",
    "trimws",
    "ifelse",
    "identical",
    "all.equal",
    "invisible",
    "structure",
    "factor",
    "levels",
    "levels<-",
    "setNames",
    "unname",
    "unlist",
    "rev",
    "sort",
    "order",
    "unique",
    "duplicated",
    "anyDuplicated",
    "match",
    "tabulate",
    "which",
    "which.min",
    "which.max",
    "cbind",
    "rbind",
    "drop",
    "sweep",
    "upper.tri",
    "lower.tri",
    "diag<-",
    "colnames",
    "colnames<-",
    "rownames",
    "rownames<-",
    "dimnames",
    "dimnames<-",
    "kronecker",
    "backsolve",
    "chol",
    "det",
    "eigen",
    "qr",
    "qr.Q",
    "qr.R",
    "svd",
    "acos",
    "asin",
    "atan",
    "expm1",
    "log1p",
    "log2",
    "log10",
    "sign",
    "Re",
    "Im",
    "Mod",
    "Arg",
    "Conj",
    "is.atomic",
    "is.logical",
    "is.integer",
    "is.double",
    "is.numeric",
    "is.complex",
    "is.character",
    "is.raw",
    "is.list",
    "is.matrix",
    "is.array",
    "is.function",
    "is.symbol",
    "is.call",
    "is.language",
    "is.environment",
    "is.object",
    "as.environment",
    "as.symbol",
    "as.name",
    "as.call",
    "as.pairlist",
    "pairlist",
    "expression",
    "call",
    "formals",
    "body",
    "new.env",
    "emptyenv",
    "baseenv",
    "globalenv",
    "format",
    "commandArgs",
    "conditionMessage",
    "simpleError",
    "simpleWarning",
    "simpleMessage",
    "registerS3method",
    "oldClass",
    "oldClass<-",
    "stopifnot",
    ".RookCall",
    ".Call",
    ".External",
    ".C",
    ".Fortran",
    "dyn.load",
    "dyn.unload",
    "is.loaded",
    "getLoadedDLLs",
    "getDLLRegisteredRoutines",
    "print.DLLInfo",
    "print.externalptr",
    "makeActiveBinding",
    "bindingIsActive",
    "lockEnvironment",
    "environmentIsLocked",
    "lockBinding",
    "unlockBinding",
    "bindingIsLocked",
    "reg.finalizer",
    "gc",
    ".rook_make_weakref",
    ".rook_weakref_key",
    ".rook_weakref_value",
    ".rook_is_altrep",
    ".rook_altrep_class",
    ".rook_constant_rep",
    ".rook_deferred_coerce",
    ".rook_slice_view",
    "srcfile",
    "srcfilecopy",
    "srcref",
    "getSrcLines",
    "getSrcref",
    "getSrcFilename",
    "getSrcLocation",
    "as.character.srcref",
    "print.srcref",
    "print.srcfile",
    "lengths",
    "length<-",
    "is.na<-",
    "xtfrm",
    "xtfrm.default",
    "sort.default",
    "as.matrix.default",
    "setClass",
    "setClassUnion",
    "isVirtualClass",
    "prototype",
    "setValidity",
    "validObject",
    "initialize",
    "setGeneric",
    "standardGeneric",
    "signature",
    "setMethod",
    "setReplaceMethod",
    "callNextMethod",
    "callGeneric",
    "new",
    "slot",
    "slot<-",
    "slotNames",
    ".hasSlot",
    "isS4",
    "is",
    "show",
    "setAs",
    "as",
    "as<-",
    "canCoerce",
    "extends",
    "selectMethod",
    "findMethod",
    "getMethod",
    "hasMethod",
    "existsMethod",
    "showMethods",
    "isGeneric",
    "getGenerics",
    "getClass",
    "getClassDef",
    "getClasses",
    "removeClass",
    "removeGeneric",
    "removeMethod",
    "setOldClass",
    "setRefClass",
    "callSuper",
    "...length",
    "...elt",
    "...names",
    "history",
    "savehistory",
    "loadhistory",
    "timestamp",
    "browser",
    "browserText",
    "browserCondition",
    "debug",
    "debugonce",
    "undebug",
    "isdebugged",
    "untrace",
    "traceback",
    "recover",
    "Rprof",
    "summaryRprof",
    "Rprofmem",
    "tracemem",
    "untracemem",
    "retracemem",
    "?",
    "help",
    "help.search",
    "apropos",
    "find",
    "args",
    "example",
    "Rd2txt",
    "Rd2HTML",
];

/// Strongly-typed arena-backed lexical scope and binding graph for an R module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeGraph {
    /// Contiguous scope arena (`ScopeId(n)` -> `scopes[n - 1]`).
    scopes: Vec<ScopeNode>,
    /// Contiguous binding arena (`BindingId(n)` -> `bindings[n - 1]`).
    bindings: Vec<BindingNode>,
    /// Root `BasePackage` [`ScopeId`].
    base_scope: ScopeId,
    /// Top-level `.GlobalEnv` [`ScopeId`].
    global_scope: ScopeId,
}

impl ScopeGraph {
    /// Constructs a new [`ScopeGraph`] initialized with `BasePackage` builtins and an empty `GlobalEnv`.
    ///
    /// # Arguments
    /// * `interner` - Mutable [`SymbolInterner`] used to intern standard `base` builtin names.
    ///
    /// # Returns
    /// Initialized [`ScopeGraph`].
    ///
    /// # Errors
    /// Propagates symbol table capacity errors from `interner`.
    pub fn new(interner: &mut SymbolInterner) -> RookResult<Self> {
        Self::with_package_imports(interner, &[])
    }

    /// Constructs a [`ScopeGraph`] with optional imported package namespaces chained between
    /// `BasePackage` and `GlobalEnv`.
    ///
    /// # Arguments
    /// * `interner` - Mutable [`SymbolInterner`] used to intern builtin and imported symbol names.
    /// * `imports` - Slice of `(package_name, exported_callable_symbols)` pairs.
    ///
    /// # Returns
    /// Initialized [`ScopeGraph`].
    ///
    /// # Errors
    /// Propagates symbol interner capacity errors.
    pub fn with_package_imports(
        interner: &mut SymbolInterner,
        imports: &[(&str, &[&str])],
    ) -> RookResult<Self> {
        let mut graph = Self {
            scopes: Vec::new(),
            bindings: Vec::new(),
            base_scope: ScopeId::MIN,
            global_scope: ScopeId::MIN,
        };
        let base_id = ScopeId::MIN;
        let builtin_ty = RTypeLattice::scalar_const(
            crate::lattice::RDataType::Closure,
            crate::lattice::NaState::GuaranteedNoNa,
        );

        let mut base_map = BTreeMap::new();
        for &name in DEFAULT_BASE_SYMBOLS {
            let sym = interner.intern(name)?;
            let bid = graph.push_binding_node(
                base_id,
                sym,
                BindingOrigin::BaseBuiltin,
                BindingCategory::CallableKnown,
                builtin_ty.clone(),
                None,
            );
            base_map.insert(sym, bid);
        }
        let allocated_base =
            graph.alloc_scope_with_bindings(ScopeKind::BasePackage, None, base_map);
        graph.base_scope = allocated_base;

        let mut chain_parent = allocated_base;
        for &(pkg_name, exports) in imports {
            let pkg_sym = interner.intern(pkg_name)?;
            let pkg_scope = ScopeId::from_zero_index(graph.scopes.len()).unwrap_or(ScopeId::MIN);
            let mut pkg_map = BTreeMap::new();
            for &export_name in exports {
                let sym = interner.intern(export_name)?;
                let bid = graph.push_binding_node(
                    pkg_scope,
                    sym,
                    BindingOrigin::ImportedSymbol { package: pkg_sym },
                    BindingCategory::CallableKnown,
                    builtin_ty.clone(),
                    None,
                );
                pkg_map.insert(sym, bid);
            }
            let _ = graph.alloc_scope_with_bindings(
                ScopeKind::PackageImport { package: pkg_sym },
                Some(chain_parent),
                pkg_map,
            );
            chain_parent = pkg_scope;
        }

        let global_id = graph.alloc_scope(ScopeKind::GlobalEnv, Some(chain_parent));
        graph.global_scope = global_id;
        Ok(graph)
    }

    /// Returns the root `BasePackage` [`ScopeId`].
    ///
    /// # Returns
    /// `BasePackage` [`ScopeId`].
    #[must_use]
    pub const fn base_scope(&self) -> ScopeId {
        self.base_scope
    }

    /// Returns the module's `.GlobalEnv` [`ScopeId`].
    ///
    /// # Returns
    /// `GlobalEnv` [`ScopeId`].
    #[must_use]
    pub const fn global_scope(&self) -> ScopeId {
        self.global_scope
    }

    /// Returns all allocated [`ScopeNode`]s in arena order.
    ///
    /// # Returns
    /// Shared slice of [`ScopeNode`]s.
    #[must_use]
    pub fn scopes(&self) -> &[ScopeNode] {
        &self.scopes
    }

    /// Returns all allocated [`BindingNode`]s in arena order.
    ///
    /// # Returns
    /// Shared slice of [`BindingNode`]s.
    #[must_use]
    pub fn bindings(&self) -> &[BindingNode] {
        &self.bindings
    }

    /// Looks up a [`ScopeNode`] by [`ScopeId`].
    ///
    /// # Arguments
    /// * `id` - Target [`ScopeId`].
    ///
    /// # Returns
    /// Shared reference to [`ScopeNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn scope(&self, id: ScopeId) -> RookResult<&ScopeNode> {
        self.scopes
            .get(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Looks up a mutable [`ScopeNode`] by [`ScopeId`].
    ///
    /// # Arguments
    /// * `id` - Target [`ScopeId`].
    ///
    /// # Returns
    /// Mutable reference to [`ScopeNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn scope_mut(&mut self, id: ScopeId) -> RookResult<&mut ScopeNode> {
        self.scopes
            .get_mut(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Looks up a [`BindingNode`] by [`BindingId`].
    ///
    /// # Arguments
    /// * `id` - Target [`BindingId`].
    ///
    /// # Returns
    /// Shared reference to [`BindingNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn binding(&self, id: BindingId) -> RookResult<&BindingNode> {
        self.bindings
            .get(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Looks up a mutable [`BindingNode`] by [`BindingId`].
    ///
    /// # Arguments
    /// * `id` - Target [`BindingId`].
    ///
    /// # Returns
    /// Mutable reference to [`BindingNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn binding_mut(&mut self, id: BindingId) -> RookResult<&mut BindingNode> {
        self.bindings
            .get_mut(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Allocates a new child [`ScopeNode`] with `kind` and `parent`.
    ///
    /// # Arguments
    /// * `kind` - [`ScopeKind`] of the new scope.
    /// * `parent` - Optional lexical parent [`ScopeId`].
    ///
    /// # Returns
    /// Newly assigned [`ScopeId`].
    pub fn alloc_scope(&mut self, kind: ScopeKind, parent: Option<ScopeId>) -> ScopeId {
        self.alloc_scope_with_bindings(kind, parent, BTreeMap::new())
    }

    /// Allocates a new [`ScopeNode`] with pre-populated `bindings`.
    ///
    /// # Arguments
    /// * `kind` - [`ScopeKind`] of the new scope.
    /// * `parent` - Optional lexical parent [`ScopeId`].
    /// * `bindings` - Initial symbol-to-binding table for the scope.
    ///
    /// # Returns
    /// Newly assigned [`ScopeId`].
    fn alloc_scope_with_bindings(
        &mut self,
        kind: ScopeKind,
        parent: Option<ScopeId>,
        bindings: BTreeMap<SymbolId, BindingId>,
    ) -> ScopeId {
        let id = ScopeId::from_zero_index(self.scopes.len()).unwrap_or(ScopeId::MIN);
        self.scopes.push(ScopeNode {
            id,
            kind,
            parent,
            bindings,
            captured_upvalues: BTreeSet::new(),
            mutated_upvalues: BTreeSet::new(),
            purity: ScopePurity::ClosedWellBehaved,
        });
        id
    }

    /// Returns `owning_frame()` for `id` (defaulting to `id` if out of bounds).
    ///
    /// # Arguments
    /// * `id` - Target [`ScopeId`].
    ///
    /// # Returns
    /// Owning frame [`ScopeId`].
    #[must_use]
    pub fn owning_frame_of(&self, id: ScopeId) -> ScopeId {
        self.scopes
            .get(id.zero_index())
            .map_or(id, ScopeNode::owning_frame)
    }

    /// Returns the [`ScopePurity`] of `id` (defaulting to `ClosedWellBehaved` if out of bounds).
    ///
    /// # Arguments
    /// * `id` - Target [`ScopeId`].
    ///
    /// # Returns
    /// Active [`ScopePurity`].
    #[must_use]
    pub fn purity_of(&self, id: ScopeId) -> ScopePurity {
        self.scopes
            .get(id.zero_index())
            .map_or(ScopePurity::ClosedWellBehaved, |s| s.purity)
    }

    /// Inserts or updates a local/frame binding in the owning frame of `in_scope`.
    ///
    /// # Arguments
    /// * `in_scope` - Current [`ScopeId`] (delegates automatically to `owning_frame()`).
    /// * `name` - Symbol being bound.
    /// * `origin` - [`BindingOrigin`] if creating a new binding.
    /// * `category` - [`BindingCategory`] of the value being bound.
    /// * `ty` - Static [`RTypeLattice`] of the assigned value.
    /// * `lambda_scope` - Optional [`ScopeId`] if binding a literal closure.
    ///
    /// # Returns
    /// Created or updated [`BindingId`].
    pub fn bind_in_frame(
        &mut self,
        in_scope: ScopeId,
        name: SymbolId,
        origin: BindingOrigin,
        category: BindingCategory,
        ty: &RTypeLattice,
        lambda_scope: Option<ScopeId>,
    ) -> BindingId {
        let frame_id = self.owning_frame_of(in_scope);
        let existing = self
            .scopes
            .get(frame_id.zero_index())
            .and_then(|s| s.bindings.get(&name).copied());
        if let Some(b) = existing.and_then(|bid| self.bindings.get_mut(bid.zero_index())) {
            let id = b.id;
            b.category = b.category.join(category);
            b.ty = b.ty.join(ty);
            b.known_lambda_scope = if b.write_count == 0 || b.known_lambda_scope == lambda_scope {
                lambda_scope
            } else {
                None
            };
            b.write_count = b.write_count.saturating_add(1);
            return id;
        }

        let bid =
            self.push_binding_node(frame_id, name, origin, category, ty.clone(), lambda_scope);
        for s in &mut self.scopes {
            if s.id == frame_id {
                s.bindings.insert(name, bid);
            }
        }
        bid
    }

    /// Elevates `purity` on `scope` and its owning frame scope.
    ///
    /// # Arguments
    /// * `scope` - Target [`ScopeId`].
    /// * `purity` - Discovered [`ScopePurity`] requirement.
    pub fn elevate_purity(&mut self, scope: ScopeId, purity: ScopePurity) {
        let frame = self.owning_frame_of(scope);
        for s in &mut self.scopes {
            if s.id == scope || s.id == frame {
                s.purity = s.purity.join(purity);
            }
        }
    }

    /// Refines an existing parameter or local [`BindingNode`] with an explicit R 4.4-4.6 `declare()`
    /// static type/shape/`no_na` contract.
    ///
    /// # Arguments
    /// * `bid` - Target [`BindingId`] to refine.
    /// * `ty` - Declared [`RTypeLattice`] state.
    /// * `category` - Updated [`BindingCategory`] derived from `ty`.
    pub fn refine_binding_declaration(
        &mut self,
        bid: BindingId,
        ty: RTypeLattice,
        category: BindingCategory,
    ) {
        if let Some(b) = self.bindings.get_mut(bid.zero_index())
            && b.write_count == 0
        {
            b.ty = ty;
            b.category = category;
        }
    }

    /// Appends a fresh [`BindingNode`] to `self.bindings` and returns its [`BindingId`].
    ///
    /// # Arguments
    /// * `frame_scope` - Frame [`ScopeId`] owning the binding.
    /// * `name` - Interned symbol name.
    /// * `origin` - [`BindingOrigin`] classification.
    /// * `category` - Initial [`BindingCategory`].
    /// * `ty` - Initial [`RTypeLattice`].
    /// * `known_lambda_scope` - Initial literal closure scope, if any.
    ///
    /// # Returns
    /// Newly created [`BindingId`].
    fn push_binding_node(
        &mut self,
        frame_scope: ScopeId,
        name: SymbolId,
        origin: BindingOrigin,
        category: BindingCategory,
        ty: RTypeLattice,
        known_lambda_scope: Option<ScopeId>,
    ) -> BindingId {
        let bid = BindingId::from_zero_index(self.bindings.len()).unwrap_or(BindingId::MIN);
        let write_count = u32::from(!matches!(
            origin,
            BindingOrigin::Parameter(_)
                | BindingOrigin::BaseBuiltin
                | BindingOrigin::ImportedSymbol { .. }
        ));
        self.bindings.push(BindingNode {
            id: bid,
            name,
            scope: frame_scope,
            origin,
            category,
            ty,
            known_lambda_scope,
            write_count,
            is_captured: false,
            is_mutated_by_super_assign: false,
        });
        bid
    }

    /// Resolves `sym` starting at `start_scope` under `mode` (`Variable` vs `Callable`),
    /// recording closure captures when crossing `Function` boundaries.
    ///
    /// # Arguments
    /// * `start_scope` - Lexical [`ScopeId`] where the symbol reference occurs.
    /// * `sym` - Interned [`SymbolId`] to resolve.
    /// * `mode` - [`SymbolLookup::Variable`] or [`SymbolLookup::Callable`].
    ///
    /// # Returns
    /// Detailed [`SymbolResolution`].
    pub fn resolve_symbol(
        &mut self,
        start_scope: ScopeId,
        sym: SymbolId,
        mode: SymbolLookup,
    ) -> SymbolResolution {
        let mut cursor = Some(start_scope);
        let mut crossed_functions: Vec<ScopeId> = Vec::new();
        let mut skipped_non_functions: Vec<BindingId> = Vec::new();
        let mut dynamic_candidate: Option<BindingId> = None;

        while let Some(s) = cursor.and_then(|sid| self.scopes.get(sid.zero_index())) {
            let sid = s.id;
            let kind = s.kind;
            let parent = s.parent;
            let found_bid = s.bindings.get(&sym).copied();

            if let Some((bid, cat)) = found_bid.and_then(|bid| {
                self.bindings
                    .get(bid.zero_index())
                    .map(|b| (bid, b.category))
            }) {
                match mode {
                    SymbolLookup::Variable => {
                        self.record_upvalue_capture(&crossed_functions, bid);
                        return SymbolResolution::Exact(bid);
                    }
                    SymbolLookup::Callable => match cat {
                        BindingCategory::NonCallableKnown => {
                            if dynamic_candidate.is_none() {
                                skipped_non_functions.push(bid);
                            }
                        }
                        BindingCategory::UnknownDynamic => {
                            self.record_upvalue_capture(&crossed_functions, bid);
                            if dynamic_candidate.is_none() {
                                dynamic_candidate = Some(bid);
                            }
                        }
                        BindingCategory::CallableKnown => {
                            self.record_upvalue_capture(&crossed_functions, bid);
                            return if let Some(dyn_cand) = dynamic_candidate {
                                SymbolResolution::DynamicCallableWithFallback {
                                    dynamic_candidate: dyn_cand,
                                    outer_callable: Some(bid),
                                    skipped_non_functions,
                                }
                            } else if skipped_non_functions.is_empty() {
                                SymbolResolution::Exact(bid)
                            } else {
                                SymbolResolution::CallableAfterSkipping {
                                    callable: bid,
                                    skipped_non_functions,
                                }
                            };
                        }
                    },
                }
            }

            if matches!(kind, ScopeKind::Function { .. }) {
                crossed_functions.push(sid);
            }
            cursor = parent;
        }

        dynamic_candidate.map_or(SymbolResolution::UnboundDynamic(sym), |dyn_cand| {
            SymbolResolution::DynamicCallableWithFallback {
                dynamic_candidate: dyn_cand,
                outer_callable: None,
                skipped_non_functions,
            }
        })
    }

    /// Resolves and updates a `<<-` or `->>` super-assignment target from `from_scope`.
    ///
    /// Searches enclosing lexical frames starting at the parent of `from_scope`'s owning frame,
    /// stopping at `GlobalEnv` (creating a new `.GlobalEnv` binding if absent in all enclosing
    /// lexical frames, matching R's exact `<<-` rule).
    ///
    /// # Arguments
    /// * `from_scope` - Scope where `<<-` or `->>` appears.
    /// * `name` - Target variable [`SymbolId`].
    /// * `category` - [`BindingCategory`] of the assigned RHS value.
    /// * `ty` - [`RTypeLattice`] of the assigned RHS value.
    ///
    /// # Returns
    /// [`SuperAssignTarget`] describing the mutated outer/global binding.
    pub fn resolve_super_assign(
        &mut self,
        from_scope: ScopeId,
        name: SymbolId,
        category: BindingCategory,
        ty: &RTypeLattice,
    ) -> SuperAssignTarget {
        let origin_frame = self.owning_frame_of(from_scope);
        let mut crossed_scopes = vec![from_scope];
        if origin_frame != from_scope {
            crossed_scopes.push(origin_frame);
        }

        let mut cursor = if origin_frame == self.global_scope {
            Some(self.global_scope)
        } else {
            self.scopes
                .get(origin_frame.zero_index())
                .and_then(|s| s.parent)
        };

        while let Some(s) = cursor.and_then(|sid| self.scopes.get(sid.zero_index())) {
            let sid = s.id;
            let kind = s.kind;
            let parent = s.parent;
            let existing_bid = s.bindings.get(&name).copied();

            if !matches!(
                kind,
                ScopeKind::BasePackage | ScopeKind::PackageImport { .. }
            ) {
                if let Some(bid) = existing_bid {
                    self.mark_super_mutation(&crossed_scopes, bid, category, ty);
                    return SuperAssignTarget {
                        binding: bid,
                        target_frame: sid,
                        created_in_global: false,
                    };
                }

                if matches!(kind, ScopeKind::Function { .. }) {
                    crossed_scopes.push(sid);
                }
            }
            cursor = parent;
        }

        let global_id = self.global_scope;
        let bid = self.push_binding_node(
            global_id,
            name,
            BindingOrigin::GlobalVar,
            category,
            ty.clone(),
            None,
        );
        for s in &mut self.scopes {
            if s.id == global_id {
                s.bindings.insert(name, bid);
            }
        }
        self.mark_super_mutation(&crossed_scopes, bid, category, ty);
        SuperAssignTarget {
            binding: bid,
            target_frame: global_id,
            created_in_global: true,
        }
    }

    /// Marks `bid` as captured when accessed across one or more `Function` boundaries.
    ///
    /// # Arguments
    /// * `crossed_functions` - Enclosing `Function` scopes traversed before reaching `bid`.
    /// * `bid` - Resolved [`BindingId`].
    fn record_upvalue_capture(&mut self, crossed_functions: &[ScopeId], bid: BindingId) {
        if crossed_functions.is_empty() {
            return;
        }
        let mut should_capture = false;
        for b in &mut self.bindings {
            if b.id == bid
                && !matches!(
                    b.origin,
                    BindingOrigin::BaseBuiltin | BindingOrigin::ImportedSymbol { .. }
                )
            {
                b.is_captured = true;
                should_capture = true;
            }
        }
        if should_capture {
            for s in &mut self.scopes {
                if crossed_functions.contains(&s.id) {
                    s.captured_upvalues.insert(bid);
                }
            }
        }
    }

    /// Updates `bid` and intermediate scopes to reflect `<<-` / `->>` super-assignment mutation.
    ///
    /// # Arguments
    /// * `crossed_scopes` - Inner scopes traversed from the `<<-` site outward.
    /// * `bid` - Mutated [`BindingId`].
    /// * `category` - Assigned RHS [`BindingCategory`].
    /// * `ty` - Assigned RHS [`RTypeLattice`].
    fn mark_super_mutation(
        &mut self,
        crossed_scopes: &[ScopeId],
        bid: BindingId,
        category: BindingCategory,
        ty: &RTypeLattice,
    ) {
        for b in &mut self.bindings {
            if b.id == bid {
                b.is_captured = true;
                b.is_mutated_by_super_assign = true;
                b.category = b.category.join(category);
                b.ty = b.ty.join(ty);
                b.known_lambda_scope = None;
                b.write_count = b.write_count.saturating_add(1);
            }
        }
        for s in &mut self.scopes {
            if crossed_scopes.contains(&s.id) {
                s.mutated_upvalues.insert(bid);
                if matches!(s.kind, ScopeKind::Function { .. }) {
                    s.captured_upvalues.insert(bid);
                }
            }
        }
    }

    /// Computes the [`PrimitiveGuardStatus`] of `prim` at `at_scope`.
    ///
    /// Respects R's callable lookup rule: non-callable local/global bindings (`c <- 42`) are
    /// skipped and do *not* shadow `base::c`!
    ///
    /// # Arguments
    /// * `at_scope` - [`ScopeId`] where `prim` is used.
    /// * `prim` - [`GuardedPrimitive`] to check.
    /// * `interner` - [`SymbolInterner`] used to look up `prim.symbol_name()`.
    ///
    /// # Returns
    /// [`PrimitiveGuardStatus`] proving unshadowed status, requiring an epoch guard, or identifying a static shadow.
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `at_scope` is invalid.
    pub fn primitive_guard_status(
        &self,
        at_scope: ScopeId,
        prim: GuardedPrimitive,
        interner: &SymbolInterner,
    ) -> RookResult<PrimitiveGuardStatus> {
        let _ = self.scope(at_scope)?;
        Ok(self.guard_status(at_scope, prim, interner))
    }

    /// Computes [`PrimitiveGuardStatus`] at a known-valid [`ScopeId`] without returning a `Result`.
    ///
    /// # Arguments
    /// * `at_scope` - Known-valid [`ScopeId`].
    /// * `prim` - [`GuardedPrimitive`] to check.
    /// * `interner` - [`SymbolInterner`] resolving `prim.symbol_name()`.
    ///
    /// # Returns
    /// [`PrimitiveGuardStatus`].
    #[must_use]
    pub fn guard_status(
        &self,
        at_scope: ScopeId,
        prim: GuardedPrimitive,
        interner: &SymbolInterner,
    ) -> PrimitiveGuardStatus {
        if prim == GuardedPrimitive::NullCoalesce {
            for candidate in ["%||%", "%|%"] {
                if let Some(sym) = interner.lookup(candidate) {
                    let st = self.guard_status_for_symbol(at_scope, sym);
                    if st != PrimitiveGuardStatus::ProvenUnshadowed {
                        return st;
                    }
                }
            }
            return PrimitiveGuardStatus::ProvenUnshadowed;
        }
        let Some(sym) = interner.lookup(prim.symbol_name()) else {
            return PrimitiveGuardStatus::ProvenUnshadowed;
        };
        self.guard_status_for_symbol(at_scope, sym)
    }

    /// Computes [`PrimitiveGuardStatus`] for an interned `base` symbol `sym` at `at_scope`.
    ///
    /// # Arguments
    /// * `at_scope` - Known-valid [`ScopeId`].
    /// * `sym` - Interned `base` symbol identifier.
    ///
    /// # Returns
    /// [`PrimitiveGuardStatus`] reflecting lexical callable shadowing or `DynamicNseEscape`.
    #[must_use]
    pub fn guard_status_for_symbol(
        &self,
        at_scope: ScopeId,
        sym: SymbolId,
    ) -> PrimitiveGuardStatus {
        let mut cursor = Some(at_scope);
        let mut any_dynamic_escape = false;

        while let Some(s) = cursor.and_then(|sid| self.scopes.get(sid.zero_index())) {
            if s.purity == ScopePurity::DynamicNseEscape {
                any_dynamic_escape = true;
            }
            if !matches!(s.kind, ScopeKind::BasePackage)
                && let Some(b) = s
                    .bindings
                    .get(&sym)
                    .and_then(|bid| self.bindings.get(bid.zero_index()))
            {
                match b.category {
                    BindingCategory::NonCallableKnown => {}
                    BindingCategory::CallableKnown => {
                        return PrimitiveGuardStatus::StaticallyShadowed(b.id);
                    }
                    BindingCategory::UnknownDynamic => {
                        return PrimitiveGuardStatus::RequiresRuntimeEpochGuard;
                    }
                }
            }
            cursor = s.parent;
        }

        if any_dynamic_escape {
            PrimitiveGuardStatus::RequiresRuntimeEpochGuard
        } else {
            PrimitiveGuardStatus::ProvenUnshadowed
        }
    }

    /// Resolves the `base` builtin name for `bid` if `bid` is a `BindingOrigin::BaseBuiltin`.
    ///
    /// # Arguments
    /// * `bid` - Candidate [`BindingId`].
    /// * `interner` - [`SymbolInterner`] resolving the binding's symbol name.
    ///
    /// # Returns
    /// `Some(&str)` when `bid` is a `BaseBuiltin`, otherwise `None`.
    #[must_use]
    pub fn builtin_name_of<'a>(
        &self,
        bid: BindingId,
        interner: &'a SymbolInterner,
    ) -> Option<&'a str> {
        self.bindings
            .get(bid.zero_index())
            .filter(|b| b.origin == BindingOrigin::BaseBuiltin)
            .and_then(|b| interner.resolve(b.name).ok())
    }

    /// Returns the `BaseBuiltinClass` if `bid` is a `BaseBuiltin` in `BasePackage`.
    ///
    /// # Arguments
    /// * `bid` - Candidate [`BindingId`].
    /// * `interner` - [`SymbolInterner`] resolving the binding's symbol name.
    ///
    /// # Returns
    /// `Some(BaseBuiltinClass)` when `bid` is a known `base` builtin, otherwise `None`.
    #[must_use]
    pub fn builtin_class_of(
        &self,
        bid: BindingId,
        interner: &SymbolInterner,
    ) -> Option<crate::purity::BaseBuiltinClass> {
        self.builtin_name_of(bid, interner)
            .and_then(classify_base_symbol)
    }
}
