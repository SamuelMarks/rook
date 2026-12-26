// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core R 4.x base primitives, operators, predicates, coercions, and attribute setters (`rook-eval-core::builtins`).
//!
//! Dispatches S3 and S4 internal/group generics via [`crate::ports::EvalPkgPort`] before primitive
//! fast paths and delegates extended sequence, sort/match, NSE, environment, and domain builtins to
//! [`crate::builtins_ext`].

/// Arithmetic, relational, logical, subsetting, colon, math/rounding, and summary reduction helpers.
///
pub mod apply_print;
/// Attribute, dimension, `dimnames`, `rownames`/`colnames`, and S3 class/factor helpers.
///
pub mod attrs_dims;
/// Vector/list constructors, `as.*` coercions, `typeof`/`mode`/`length`, and `is.*` predicates.
///
pub mod constructors_predicates;

use crate::coerce::to_int_vec;
use crate::value::{EvalOutput, FlowResult, RVal, rt_err};
use crate::vm::Vm;
use rook_core::RDouble;
use rook_rt_core::CompactSeqDesc;
use rook_rt_stats::PAdjustMethod;

/// Expands string literals into a `&'static [&'static str]` slice without vertical array bloat.
macro_rules! base_name_slice {
    ($($s:literal),* $(,)?) => {
        &[$($s),*]
    };
}

/// Names of all built-in functions populated into `baseenv()` on [`Vm`] startup.
pub const BASE_BUILTIN_NAMES: &[&str] = base_name_slice! {
    "+", "-", "*", "/", "^", "%%", "%/%", ":", "%*%", "%o%", "%x%", "%in%", "%|%", "%||%",
    "!", "&", "|", "xor", "<", "<=", ">", ">=", "==", "!=",
    "[", "[[", "[<-", "[[<-", "$<-", "@<-",
    "c", "list", "pairlist", "expression", "unlist",
    "length", "length<-", "typeof", "mode", "storage.mode",
    "class", "class<-", "oldClass", "oldClass<-", "unclass", "inherits",
    "is.object", "is.null", "is.na", "is.na<-", "is.nan", "is.infinite", "is.finite",
    "is.logical", "is.integer", "is.double", "is.numeric", "is.complex", "is.character",
    "is.raw", "is.list", "is.atomic", "is.matrix", "is.array", "is.function",
    "is.symbol", "is.call", "is.language", "is.environment", "isTRUE", "isFALSE",
    "as.logical", "as.integer", "as.double", "as.numeric", "as.complex", "as.character",
    "as.raw", "as.list", "as.pairlist", "as.symbol", "as.name", "as.call", "as.environment",
    "logical", "integer", "numeric", "double", "complex", "character", "raw",
    "sqrt", "abs", "sign", "sin", "cos", "tan", "asin", "acos", "atan",
    "exp", "expm1", "log", "log1p", "log2", "log10",
    "floor", "ceiling", "trunc", "round", "signif",
    "Re", "Im", "Mod", "Arg", "Conj",
    "sum", "prod", "min", "max", "range", "mean", "any", "all",
    "cumsum", "cumprod", "cummin", "cummax", "pmin", "pmax",
    "names", "names<-", "unname", "setNames",
    "dim", "dim<-", "nrow", "ncol", "dimnames", "dimnames<-",
    "rownames", "rownames<-", "colnames", "colnames<-",
    "attr", "attr<-", "attributes", "structure",
    "levels", "levels<-", "factor",
    "seq", "seq.int", "seq_len", "seq_along", "rep", "rep.int", "rep_len",
    "rev", "head", "tail", "sort", "sort.int", "sort_by", "order",
    "unique", "duplicated", "anyDuplicated", "match", "tabulate",
    "which", "which.min", "which.max", "ifelse",
    "matrix", "array", "cbind", "rbind", "t", "aperm", "drop",
    "crossprod", "tcrossprod", "outer", "kronecker",
    "rowSums", "colSums", "rowMeans", "colMeans",
    "diag", "diag<-", "upper.tri", "lower.tri", "sweep",
    "apply", "lapply", "vapply", "sapply", "Map", "Reduce", "Filter",
    "solve", "det", "backsolve", "chol", "qr", "qr.Q", "qr.R", "eigen", "svd",
    "paste", "paste0", "sprintf", "nchar", "substr", "substring",
    "toupper", "tolower", "trimws", "grep", "grepl", "sub", "gsub", "strsplit",
    "print", "print.default", "cat", "format", "deparse", "str", "dput", "show",
    "call", "eval", "do.call", "match.call", "Recall",
    "sys.nframe", "sys.parent", "sys.function", "sys.call", "sys.frame", "parent.frame",
    "...length", "...elt", "...names",
    "new.env", "emptyenv", "baseenv", "globalenv", "environment",
    "ls", "get", "exists", "rm", "formals", "body",
    "stop", "warning", "message", "simpleError", "simpleWarning", "simpleMessage",
    "conditionMessage", "invokeRestart", "globalCallingHandlers",
    "UseMethod", "NextMethod", "registerS3method",
    "setClass", "setClassUnion", "isVirtualClass", "prototype", "setValidity",
    "validObject", "initialize", "setGeneric", "standardGeneric", "signature",
    "setMethod", "setReplaceMethod", "callNextMethod", "callGeneric",
    "new", "slot", "slot<-", "slotNames", ".hasSlot", "isS4", "is",
    "setAs", "as", "as<-", "canCoerce", "extends",
    "selectMethod", "findMethod", "getMethod", "hasMethod", "existsMethod", "showMethods",
    "isGeneric", "getGenerics", "getClass", "getClassDef", "getClasses",
    "removeClass", "removeGeneric", "removeMethod", "setOldClass", "setRefClass", "callSuper",
    ".rook_refgen_op", ".rook_refinst_op", ".rook_ref_call_super",
    "sort.default", "xtfrm", "xtfrm.default", "identical", "all.equal",
    "writeBin", "invisible", "identity", "trace", "Tailcall", "declare", "commandArgs",
    "data.frame", "is.data.frame", "as.data.frame", "as.data.frame.default",
    "as.data.frame.data.frame", "as.data.frame.list", "as.data.frame.matrix",
    "as.data.frame.vector", "as.data.frame.character", "as.data.frame.numeric",
    "as.data.frame.integer", "as.data.frame.logical", "as.data.frame.factor",
    "row.names", "row.names<-", ".row_names_info", "dim.data.frame", "NROW", "NCOL",
    "make.names", "make.unique",
    "[.data.frame", "[[.data.frame", "$.data.frame",
    "[<-.data.frame", "[[<-.data.frame", "$<-.data.frame",
    "cbind.data.frame", "rbind.data.frame", "head.data.frame", "tail.data.frame",
    "print.data.frame", "format.data.frame", "str.data.frame",
    "summary", "summary.default", "summary.data.frame",
    "duplicated.data.frame", "unique.data.frame",
    "with", "within", "subset", "transform",
    "is.factor", "is.ordered", "ordered", "as.factor", "as.ordered", "droplevels",
    "interaction", "split", "split.default", "split.data.frame", "unsplit",
    "tapply", "by", "by.default", "by.data.frame", "print.by", "ave",
    "aggregate", "aggregate.default", "aggregate.data.frame", "aggregate.formula",
    "table", "is.table", "as.table", "as.table.default", "print.table", "as.data.frame.table",
    "ftable", "format.ftable", "print.ftable", "xtabs",
    "margin.table", "marginSums", "prop.table", "proportions", "addmargins",
    "merge", "merge.default", "merge.data.frame", "cut", "cut.default", "findInterval",
    "Sys.Date", "Sys.time", "Sys.timezone", "proc.time", "print.proc_time", "system.time",
    "as.Date", "as.Date.default", "as.Date.character", "as.Date.numeric",
    "as.Date.POSIXct", "as.Date.POSIXlt", "as.Date.Date",
    "format.Date", "as.character.Date", "print.Date", "as.data.frame.Date",
    "seq.Date", "cut.Date", "weekdays", "months", "quarters", "julian",
    "[.Date", "[[.Date", "c.Date", "mean.Date", "Math.Date", "Summary.Date", "Ops.Date",
    "as.POSIXct", "as.POSIXct.default", "as.POSIXct.POSIXlt", "as.POSIXct.Date",
    "as.POSIXct.numeric", "as.POSIXct.character",
    "as.POSIXlt", "as.POSIXlt.default", "as.POSIXlt.POSIXct", "as.POSIXlt.Date",
    "as.POSIXlt.numeric", "as.POSIXlt.character",
    "strptime", "strftime", "format.POSIXct", "format.POSIXlt", "as.character.POSIXt",
    "print.POSIXct", "print.POSIXlt", "as.data.frame.POSIXct", "as.data.frame.POSIXlt",
    "as.double.POSIXlt", "length.POSIXlt", "is.na.POSIXlt",
    "[.POSIXct", "[[.POSIXct", "[.POSIXlt", "[[.POSIXlt",
    "seq.POSIXt", "cut.POSIXt", "c.POSIXct", "c.POSIXlt",
    "mean.POSIXct", "mean.POSIXlt", "Summary.POSIXct", "Summary.POSIXlt", "Ops.POSIXt",
    "difftime", "as.difftime", "units", "units<-", "format.difftime", "print.difftime",
    "as.double.difftime", "as.data.frame.difftime", "[.difftime", "c.difftime",
    "mean.difftime", "Math.difftime", "Summary.difftime", "Ops.difftime",
    "simplify2array", "match.fun", "mapply", "eapply", "rapply",
    "Find", "Position", "Negate", "Vectorize", ".rook_vectorize_exec",
    "union", "intersect", "setdiff", "setequal", "is.element", "append", "replace",
    "rle", "print.rle", "inverse.rle", "diff", "diff.default", "diff.Date", "diff.POSIXt",
    "scale", "expand.grid", "combn", "max.col", "row", "col", "slice.index",
    "bitwNot", "bitwAnd", "bitwOr", "bitwXor", "bitwShiftL", "bitwShiftR",
    "options", "getOption", "R.Version", "capabilities", "extSoftVersion", "print.simple.list",
    "grepv", "regexpr", "gregexpr", "regexec", "gregexec", "regmatches", "regmatches<-",
    "nzchar", "startsWith", "endsWith", "chartr", "strrep", "strtrim", "strwrap",
    "abbreviate", "adist", "agrep", "agrepl", "strtoi", "formatC", "prettyNum",
    "Encoding", "Encoding<-", "enc2utf8", "enc2native", "validUTF8", "validEnc",
    "utf8ToInt", "intToUtf8", "iconv", "iconvlist", "charToRaw", "rawToChar",
    "Sys.getlocale", "Sys.setlocale",
    "cosh", "sinh", "tanh", "acosh", "asinh", "atanh", "cospi", "sinpi", "tanpi",
    "gamma", "lgamma", "digamma", "trigamma", "factorial", "lfactorial", "erf", "erfc",
    "psigamma", "beta", "lbeta", "choose", "lchoose", "atan2",
    "besselI", "besselJ", "besselK", "besselY",
    "set.seed", "RNGkind", "RNGversion", "sample", "sample.int",
    "dnorm", "pnorm", "qnorm", "rnorm", "dunif", "punif", "qunif", "runif",
    "dexp", "pexp", "qexp", "rexp", "dgamma", "pgamma", "qgamma", "rgamma",
    "dchisq", "pchisq", "qchisq", "rchisq", "dt", "pt", "qt", "rt",
    "df", "pf", "qf", "rf", "dbeta", "pbeta", "qbeta", "rbeta",
    "dlnorm", "plnorm", "qlnorm", "rlnorm", "dweibull", "pweibull", "qweibull", "rweibull",
    "dcauchy", "pcauchy", "qcauchy", "rcauchy", "dlogis", "plogis", "qlogis", "rlogis",
    "dbinom", "pbinom", "qbinom", "rbinom", "dpois", "ppois", "qpois", "rpois",
    "dgeom", "pgeom", "qgeom", "rgeom", "dnbinom", "pnbinom", "qnbinom", "rnbinom",
    "dhyper", "phyper", "qhyper", "rhyper", "dmultinom", "rmultinom",
    "dwilcox", "pwilcox", "qwilcox", "rwilcox",
    "dsignrank", "psignrank", "qsignrank", "rsignrank", "ptukey", "qtukey", "p.adjust",
    "median", "median.default", "quantile", "quantile.default", "IQR", "mad", "fivenum",
    "weighted.mean", "weighted.mean.default", "var", "sd", "cov", "cor", "cov2cor",
    "mahalanobis", "dist", "print.dist",
    "as.matrix", "as.matrix.default", "as.matrix.data.frame", "as.matrix.dist",
    "fft", "mvfft", "convolve", "filter", "acf", "pacf", "ccf", "print.acf",
    "uniroot", "polyroot", "integrate", "print.integrate",
    "approx", "approxfun", ".rook_approxfun_eval",
    "spline", "splinefun", ".rook_splinefun_eval",
    "optimize", "optimise", "optim", "nlminb", "nlm",
    "as.formula", "formula", "terms", "terms.formula", "delete.response",
    "na.omit", "na.fail", "na.pass",
    "model.frame", "model.response", "model.offset", "model.weights", "model.matrix",
    "contr.treatment", "contr.sum", "contr.helmert", "contr.poly", "contrasts", "contrasts<-",
    "lm", "lm.fit", "lm.wfit", "summary.lm", "print.lm", "print.summary.lm", "predict.lm",
    "gaussian", "binomial", "poisson", "Gamma", "quasi", "quasibinomial", "quasipoisson",
    "glm.control", "glm", "glm.fit", "summary.glm", "print.glm", "print.summary.glm",
    "predict.glm", "residuals.glm", "vcov.glm",
    "coef", "coefficients", "residuals", "resid", "fitted", "fitted.values",
    "vcov", "confint", "predict", "anova", "anova.lm", "anova.glm", "print.anova",
    "deviance", "df.residual", "nobs", "logLik", "print.logLik", "AIC", "BIC",
    "hatvalues", "cooks.distance", "rstandard", "rstudent",
    "print.htest", "t.test", "t.test.default", "t.test.formula",
    "wilcox.test", "wilcox.test.default", "wilcox.test.formula",
    "chisq.test", "fisher.test", "prop.test", "binom.test", "ks.test",
    "var.test", "var.test.default", "var.test.formula", "cor.test", "shapiro.test",
    "kmeans", "print.kmeans",
    "stdin", "stdout", "stderr", "file", "gzfile", "bzfile", "xzfile", "fifo", "unz", "url",
    "pipe", "textConnection", "textConnectionValue", "rawConnection", "rawConnectionValue",
    "gzcon", "memCompress", "memDecompress",
    "socketConnection", "serverSocket", "socketAccept", "socketSelect",
    "open", "open.connection", "close", "close.connection",
    "isOpen", "isIncomplete", "isSeekable",
    "flush", "flush.connection", "seek", "seek.connection",
    "truncate", "truncate.connection", "pushBack", "pushBackLength",
    "summary.connection", "print.connection", "showConnections", "getConnection",
    "closeAllConnections", "sink", "sink.number", "capture.output",
    "readLines", "writeLines", "readChar", "writeChar", "scan", "count.fields",
    "read.table", "read.csv", "read.csv2", "read.delim", "read.delim2",
    "write.table", "write.csv", "write.csv2", "readBin",
    "source", "sys.source", "parse", "str2lang", "str2expression", "dump", "dget",
    "getwd", "setwd", "file.path", "path.expand", "basename", "dirname", "normalizePath",
    "file.exists", "dir.exists", "file.create", "file.remove", "unlink",
    "file.rename", "file.copy", "file.append",
    "file.info", "file.size", "file.mtime", "file.mode", "file.access",
    "as.character.octmode", "format.octmode", "print.octmode",
    "dir.create", "list.files", "dir", "list.dirs", "tempdir", "tempfile", "Sys.glob",
    "Sys.getenv", "Sys.setenv", "Sys.unsetenv", "Sys.getpid", "Sys.info", "Sys.which",
    "Sys.sleep", "Sys.chmod", "Sys.umask", "system2", "system",
    "serialize", "unserialize", "saveRDS", "readRDS", "save", "load",
    "loadNamespace", "unloadNamespace", "isNamespaceLoaded", "loadedNamespaces",
    "asNamespace", "getNamespace", "isNamespace", "getNamespaceName", "getNamespaceVersion",
    "getNamespaceExports", "getNamespaceImports", "getExportedValue", "attachNamespace",
    "library", "require", "requireNamespace", "use", "attach", "detach",
    "search", "searchpaths", ".libPaths", "find.package", "path.package", "system.file",
    "packageVersion", "packageDescription", "package_version", "numeric_version",
    "as.character.numeric_version", "print.numeric_version", "Ops.numeric_version",
    "[[.numeric_version", "print.packageDescription", "data",
    "assign", "environmentName", "parent.env", "parent.env<-", "list2env",
    "as.list.environment", "stopifnot",
    ".rook_load_dataset", ".rook_cmrg_step", ".rook_cow_copies", ".rook_is_compact_seq",
    ".RookCall", ".Call", ".External", ".C", ".Fortran",
    "dyn.load", "dyn.unload", "is.loaded", "getLoadedDLLs",
    "getDLLRegisteredRoutines", "print.DLLInfo", "print.externalptr",
    "makeActiveBinding", "bindingIsActive", "lockEnvironment", "environmentIsLocked",
    "lockBinding", "unlockBinding", "bindingIsLocked", "reg.finalizer", "gc",
    ".rook_make_weakref", ".rook_weakref_key", ".rook_weakref_value",
    ".rook_is_altrep", ".rook_altrep_class", ".rook_constant_rep",
    ".rook_deferred_coerce", ".rook_slice_view",
    "srcfile", "srcfilecopy", "srcref", "getSrcLines", "getSrcref",
    "getSrcFilename", "getSrcLocation", "as.character.srcref", "print.srcref", "print.srcfile",
    "lengths",
    "chol2inv", "forwardsolve", "is.qr", "qr.X", "qr.qy", "qr.qty", "qr.coef",
    "qr.fitted", "qr.resid", "qr.solve", "norm", "rcond", "kappa", "kappa.default",
    "expm", "Schur", "determinant", "sparseMatrix", "Matrix", "Diagonal", "nnzero",
    ".rook_validate_sparse_csc",
    ".rook_cluster_evalq", "print.SOCKcluster", "print.cluster",
    "colors", "colours", "rgb", "gray", "grey", "hsv", "hcl", "hcl.colors",
    "palette.colors", "palette", "col2rgb", "adjustcolor", "as.raster", "is.raster",
    "svg", "pdf", "png", "wasmCanvasDevice",
    "dev.cur", "dev.list", "dev.next", "dev.prev", "dev.set", "dev.off", "graphics.off",
    "dev.size", "dev.control", "recordPlot", "replayPlot",
    "plot", "plot.new", "plot.window", "par", "plot.default", "plot.formula", "plot.lm",
    "points", "lines", "segments", "arrows", "abline", "rect", "polygon", "polypath",
    "text", "mtext", "title", "axis", "Axis", "box", "grid", "legend", "rasterImage",
    "strwidth", "strheight", "hist", "boxplot", "boxplot.default", "boxplot.formula",
    "barplot", "pie", "dotchart", "stripchart", "image", "contour", "filled.contour",
    "pairs", "matplot", "matlines", "matpoints", "curve", "qqnorm", "qqline", "qqplot",
    "layout", "layout.show", "split.screen", "screen", "erase.screen", "close.screen",
    "history", "savehistory", "loadhistory", "timestamp",
    "browser", "browserText", "browserCondition",
    "debug", "debugonce", "undebug", "isdebugged", "untrace", "traceback", "recover",
    "Rprof", "summaryRprof", "Rprofmem", "tracemem", "untracemem", "retracemem",
    "?", "help", "help.search", "apropos", "find", "args", "example", "Rd2txt", "Rd2HTML",
};

/// Returns the static table of all builtin symbol names registered in `baseenv()`.
///
/// # Returns
/// Static slice of `base` builtin names.
#[must_use]
pub const fn all_base_builtin_names() -> &'static [&'static str] {
    BASE_BUILTIN_NAMES
}

/// Maps a primitive math, complex, or summary builtin name to its S3 group generic name.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `Some("Math" | "Complex" | "Summary")` when `name` participates in group generic dispatch.
#[must_use]
fn builtin_s3_group_name(name: &str) -> Option<&'static str> {
    match name {
        "sqrt" | "abs" | "sign" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "cosh"
        | "sinh" | "tanh" | "acosh" | "asinh" | "atanh" | "cospi" | "sinpi" | "tanpi" | "gamma"
        | "lgamma" | "digamma" | "trigamma" | "exp" | "expm1" | "log" | "log1p" | "log2"
        | "log10" | "floor" | "ceiling" | "trunc" | "round" | "signif" | "cumsum" | "cumprod"
        | "cummax" | "cummin" => Some("Math"),
        "Re" | "Im" | "Mod" | "Arg" | "Conj" => Some("Complex"),
        "sum" | "prod" | "min" | "max" | "range" | "any" | "all" => Some("Summary"),
        _ => None,
    }
}

impl Vm {
    /// Populates `baseenv()` with all built-in functions and standard R constants (`pi`, `T`, `F`, `letters`, `LETTERS`).
    pub fn populate_base_env(&mut self) {
        for &name in all_base_builtin_names() {
            self.set_var(
                Self::BASE_ENV,
                name.to_owned(),
                RVal::Builtin(name.to_owned()),
            );
        }
        self.set_var(
            Self::BASE_ENV,
            "pi".to_owned(),
            RVal::scalar_dbl(RDouble::from_f64(core::f64::consts::PI)),
        );
        self.set_var(Self::BASE_ENV, "T".to_owned(), RVal::scalar_bool(true));
        self.set_var(Self::BASE_ENV, "F".to_owned(), RVal::scalar_bool(false));
        let lower: Vec<Option<String>> = ('a'..='z').map(|c| Some(c.to_string())).collect();
        let upper: Vec<Option<String>> = ('A'..='Z').map(|c| Some(c.to_string())).collect();
        self.set_var(Self::BASE_ENV, "letters".to_owned(), RVal::chr_vec(lower));
        self.set_var(Self::BASE_ENV, "LETTERS".to_owned(), RVal::chr_vec(upper));
        let p_adj_methods: Vec<Option<String>> = PAdjustMethod::ALL_R_NAMES
            .into_iter()
            .map(|s| Some(s.to_owned()))
            .collect();
        self.set_var(
            Self::BASE_ENV,
            "p.adjust.methods".to_owned(),
            RVal::chr_vec(p_adj_methods),
        );
        self.populate_phase34_base_metadata();
    }

    /// Finds an argument by `tag` or falls back to `pos` among unnamed arguments.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `tag` - Formal parameter name.
    /// * `pos` - 0-based positional index among unnamed arguments.
    ///
    /// # Returns
    /// Optional reference to matched [`RVal`].
    #[must_use]
    pub fn arg_by_tag_or_pos<'a>(
        args: &'a [(Option<String>, RVal)],
        tag: &str,
        pos: usize,
    ) -> Option<&'a RVal> {
        if let Some((_, v)) = args.iter().find(|(t, _)| t.as_deref() == Some(tag)) {
            return Some(v);
        }
        args.iter()
            .filter(|(t, _)| t.as_deref().is_none_or(str::is_empty))
            .nth(pos)
            .map(|(_, v)| v)
    }

    /// Extracts an optional `usize` parameter (`NULL` / `MissingArg` -> `None`).
    ///
    /// # Arguments
    /// * `val_opt` - Optional argument [`RVal`].
    /// * `env_id` - Active environment id for coercion warnings.
    ///
    /// # Returns
    /// `Option<usize>`.
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] on negative or `NA` sizes.
    pub fn opt_usize_arg(
        &mut self,
        val_opt: Option<&RVal>,
        env_id: u32,
    ) -> FlowResult<Option<usize>> {
        let Some(val) = val_opt else {
            return Ok(None);
        };
        if matches!(val, RVal::Null | RVal::MissingArg) {
            return Ok(None);
        }
        let mut warns = Vec::new();
        let ints = to_int_vec(val, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        let Some(i) = ints.first().and_then(|x| x.to_finite_i32()) else {
            return Err(rt_err("invalid size/length argument").into());
        };
        usize::try_from(i)
            .ok()
            .filter(|&n| {
                u64::try_from(n).unwrap_or(u64::MAX) <= CompactSeqDesc::MAX_MATERIALIZE_LEN
            })
            .map(Some)
            .ok_or_else(|| rt_err("negative or oversized length/extent is not allowed").into())
    }

    /// Dispatches a built-in R primitive or base function, running active `trace()` and `Rprofmem` hooks.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates runtime or control-flow errors.
    pub fn call_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let trace_spec = if !self.debugger.suspended_hooks && !self.debugger.traced_names.is_empty()
        {
            self.debugger.traced_names.get(name).cloned()
        } else {
            None
        };
        if let Some(ref spec) = trace_spec {
            if spec.print {
                self.emit_stdout_str(&format!("Tracing {name}(...) on entry\n"));
            }
            if let Some(ref hook) = spec.tracer {
                self.exec_trace_hook_expr(hook, env_id)?;
            }
        }
        let res = self.call_builtin_inner(name, args, env_id);
        if let Some(ref spec) = trace_spec
            && let Some(ref exit_hook) = spec.exit
        {
            if spec.print {
                self.emit_stdout_str(&format!("Tracing {name}(...) on exit\n"));
            }
            self.exec_trace_hook_expr(exit_hook, env_id)?;
        }
        if self.profiler.is_mem_active()
            && let Ok(ref out) = res
        {
            self.record_rprofmem_event(&out.value, None);
        }
        res
    }

    /// Attempts S3/S4 internal generic and `Ops`/`Math`/`Complex`/`Summary` group generic dispatch.
    ///
    /// # Arguments
    /// * `name` - Primitive builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched to an S3/S4 method, else `Ok(None)`.
    ///
    /// # Errors
    /// Propagates method evaluation errors.
    fn try_call_builtin_oop_dispatch(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        let pkg = self.domain_ports.pkg;
        if let Some(out) = pkg.try_dispatch_internal_generic(self, name, args, env_id)? {
            return Ok(Some(out));
        }
        if matches!(
            name,
            "+" | "-"
                | "*"
                | "/"
                | "^"
                | "%%"
                | "%/%"
                | "!"
                | "&"
                | "|"
                | "<"
                | "<="
                | ">"
                | ">="
                | "=="
                | "!="
        ) && self.builtin_s3_generic_stack.last().map(String::as_str) != Some(name)
        {
            if let [(_, a0)] = args
                && let Some(out) = pkg.try_oop_unary_op(self, name, a0, env_id)?
            {
                return Ok(Some(out));
            }
            if let [(_, a0), (_, a1)] = args
                && let Some(out) = self.try_s3_binary_ops(name, a0, a1, env_id)?
            {
                return Ok(Some(out));
            }
        }
        if let Some(s3_grp) = builtin_s3_group_name(name)
            && let Some(out) = pkg.try_oop_group_dispatch(self, name, s3_grp, args, env_id)?
        {
            return Ok(Some(out));
        }
        Ok(None)
    }

    /// Inner dispatch implementation for [`Self::call_builtin`].
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates runtime or control-flow errors.
    fn call_builtin_inner(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        if name == ".rook_muffle_warning" {
            return self.invoke_restart_by_name("muffleWarning", Vec::new());
        }
        if name == ".rook_muffle_message" {
            return self.invoke_restart_by_name("muffleMessage", Vec::new());
        }
        if let Some(out) = self.try_call_builtin_oop_dispatch(name, &args, env_id)? {
            return Ok(out);
        }

        match name {
            "+" | "-" | "*" | "/" | "^" | "%%" | "%/%" | "!" | "<" | "<=" | ">" | ">=" | "=="
            | "!=" | "&" | "|" | "xor" | "%*%" | "%x%" | "kronecker" | "c" => {
                self.eval_arith_rel_logic_builtin(name, args, env_id)
            }
            ":" => self.eval_colon_op(&args, env_id),
            "[" | "[[" | "[<-" | "[[<-" | "$<-" | "@<-" | "slot<-" => {
                self.eval_subset_slot_builtin(name, args, env_id)
            }
            "sqrt" | "abs" | "sign" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "cosh"
            | "sinh" | "tanh" | "acosh" | "asinh" | "atanh" | "cospi" | "sinpi" | "tanpi"
            | "gamma" | "lgamma" | "digamma" | "trigamma" | "factorial" | "lfactorial" | "erf"
            | "erfc" | "exp" | "expm1" | "log" | "log1p" | "log2" | "log10" | "floor"
            | "ceiling" | "trunc" | "Re" | "Im" | "Mod" | "Arg" | "Conj" | "round" | "signif"
            | "cumsum" | "cumprod" | "cummin" | "cummax" | "pmin" | "pmax" => {
                self.eval_math_round_cum_builtin(name, args, env_id)
            }
            "sum" | "prod" | "min" | "max" | "range" | "mean" | "any" | "all" => {
                self.eval_summary_builtin(name, &args, env_id)
            }
            "list" | "pairlist" | "expression" | "length" | "length<-" | "is.na<-" | "xtfrm"
            | "xtfrm.default" | "typeof" | "mode" | "storage.mode" => {
                self.eval_list_type_len_builtin(name, args, env_id)
            }
            "is.na" | "is.nan" | "is.infinite" | "is.finite" | "is.null" | "is.object"
            | "is.logical" | "is.integer" | "is.double" | "is.numeric" | "is.complex"
            | "is.character" | "is.raw" | "is.list" | "is.atomic" | "is.matrix" | "is.array"
            | "is.function" | "is.symbol" | "is.call" | "is.language" | "is.environment"
            | "isTRUE" | "isFALSE" => self.eval_predicate_builtin(name, &args),
            "as.logical" | "as.integer" | "as.double" | "as.numeric" | "as.complex"
            | "as.character" | "as.raw" | "as.list" | "as.pairlist" | "as.symbol" | "as.name"
            | "as.call" | "as.environment" | "logical" | "integer" | "numeric" | "double"
            | "complex" | "character" | "raw" => {
                self.eval_coerce_alloc_builtin(name, &args, env_id)
            }
            "names" | "names<-" | "unname" | "setNames" | "dim" | "dim<-" | "nrow" | "ncol"
            | "dimnames" | "dimnames<-" | "rownames" | "rownames<-" | "colnames" | "colnames<-"
            | "attr" | "attr<-" | "attributes" | "structure" | "class" | "class<-" | "oldClass"
            | "oldClass<-" | "unclass" | "inherits" | "levels" | "levels<-" | "factor" => {
                self.eval_attr_class_builtin(name, args, env_id)
            }
            _ => self.call_builtin_ext(name, args, env_id),
        }
    }
}
