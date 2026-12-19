// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core R 4.x base primitives, operators, predicates, coercions, and attribute setters (`rook-eval::builtins`).
//!
//! Dispatches S3 internal/group generics before primitive fast paths and delegates extended
//! sequence, string, NSE, environment, OOP, and linear algebra builtins to `builtins_ext`.

use crate::arith::{
    eval_binary_arith, eval_binary_arith_owned, eval_cumulative, eval_math_unary,
    eval_math_unary_owned, eval_min_max, eval_pmin_pmax, eval_relational, eval_sum, eval_unary_op,
    eval_vec_logic, round_half_even, signif_half_even,
};
use crate::arrays::{eval_kronecker, eval_matmul_r, parse_dimnames_arg};
use crate::coerce::{
    combine_c, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_list_elems,
    to_raw_vec,
};
use crate::subset::{
    apply_subassign_double, apply_subassign_single, eval_subset_double, eval_subset_single,
};
use crate::value::{
    AtomicStorage, CompactSeqMode, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox,
    rt_err,
};
use crate::vm::{S3ActiveContext, Vm};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Names of all built-in functions populated into `baseenv()` on [`Vm`] startup.
const BASE_BUILTIN_NAMES: &[&str] = &[
    "+",
    "-",
    "*",
    "/",
    "^",
    "%%",
    "%/%",
    ":",
    "%*%",
    "%o%",
    "%x%",
    "%in%",
    "%|%",
    "%||%",
    "!",
    "&",
    "|",
    "xor",
    "<",
    "<=",
    ">",
    ">=",
    "==",
    "!=",
    "[",
    "[[",
    "[<-",
    "[[<-",
    "$<-",
    "@<-",
    "c",
    "list",
    "pairlist",
    "expression",
    "unlist",
    "length",
    "length<-",
    "typeof",
    "mode",
    "storage.mode",
    "class",
    "class<-",
    "oldClass",
    "oldClass<-",
    "unclass",
    "inherits",
    "is.object",
    "is.null",
    "is.na",
    "is.na<-",
    "is.nan",
    "is.infinite",
    "is.finite",
    "is.logical",
    "is.integer",
    "is.double",
    "is.numeric",
    "is.complex",
    "is.character",
    "is.raw",
    "is.list",
    "is.atomic",
    "is.matrix",
    "is.array",
    "is.function",
    "is.symbol",
    "is.call",
    "is.language",
    "is.environment",
    "isTRUE",
    "isFALSE",
    "as.logical",
    "as.integer",
    "as.double",
    "as.numeric",
    "as.complex",
    "as.character",
    "as.raw",
    "as.list",
    "as.pairlist",
    "as.symbol",
    "as.name",
    "as.call",
    "as.environment",
    "logical",
    "integer",
    "numeric",
    "double",
    "complex",
    "character",
    "raw",
    "sqrt",
    "abs",
    "sign",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "exp",
    "expm1",
    "log",
    "log1p",
    "log2",
    "log10",
    "floor",
    "ceiling",
    "trunc",
    "round",
    "signif",
    "Re",
    "Im",
    "Mod",
    "Arg",
    "Conj",
    "sum",
    "prod",
    "min",
    "max",
    "range",
    "mean",
    "any",
    "all",
    "cumsum",
    "cumprod",
    "cummin",
    "cummax",
    "pmin",
    "pmax",
    "names",
    "names<-",
    "unname",
    "setNames",
    "dim",
    "dim<-",
    "nrow",
    "ncol",
    "dimnames",
    "dimnames<-",
    "rownames",
    "rownames<-",
    "colnames",
    "colnames<-",
    "attr",
    "attr<-",
    "attributes",
    "structure",
    "levels",
    "levels<-",
    "factor",
    "seq",
    "seq.int",
    "seq_len",
    "seq_along",
    "rep",
    "rep.int",
    "rep_len",
    "rev",
    "head",
    "tail",
    "sort",
    "sort.int",
    "sort_by",
    "order",
    "unique",
    "duplicated",
    "anyDuplicated",
    "match",
    "tabulate",
    "which",
    "which.min",
    "which.max",
    "ifelse",
    "matrix",
    "array",
    "cbind",
    "rbind",
    "t",
    "aperm",
    "drop",
    "crossprod",
    "tcrossprod",
    "outer",
    "kronecker",
    "rowSums",
    "colSums",
    "rowMeans",
    "colMeans",
    "diag",
    "diag<-",
    "upper.tri",
    "lower.tri",
    "sweep",
    "apply",
    "lapply",
    "vapply",
    "sapply",
    "Map",
    "Reduce",
    "Filter",
    "solve",
    "det",
    "backsolve",
    "chol",
    "qr",
    "qr.Q",
    "qr.R",
    "eigen",
    "svd",
    "paste",
    "paste0",
    "sprintf",
    "nchar",
    "substr",
    "substring",
    "toupper",
    "tolower",
    "trimws",
    "grep",
    "grepl",
    "sub",
    "gsub",
    "strsplit",
    "print",
    "print.default",
    "cat",
    "format",
    "deparse",
    "str",
    "dput",
    "show",
    "call",
    "eval",
    "do.call",
    "match.call",
    "Recall",
    "sys.nframe",
    "sys.parent",
    "sys.function",
    "sys.call",
    "sys.frame",
    "parent.frame",
    "...length",
    "...elt",
    "...names",
    "new.env",
    "emptyenv",
    "baseenv",
    "globalenv",
    "environment",
    "ls",
    "get",
    "exists",
    "rm",
    "formals",
    "body",
    "stop",
    "warning",
    "message",
    "simpleError",
    "simpleWarning",
    "simpleMessage",
    "conditionMessage",
    "invokeRestart",
    "globalCallingHandlers",
    "UseMethod",
    "NextMethod",
    "registerS3method",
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
    ".rook_refgen_op",
    ".rook_refinst_op",
    ".rook_ref_call_super",
    "sort.default",
    "xtfrm",
    "xtfrm.default",
    "identical",
    "all.equal",
    "writeBin",
    "invisible",
    "identity",
    "trace",
    "Tailcall",
    "declare",
    "commandArgs",
    "data.frame",
    "is.data.frame",
    "as.data.frame",
    "as.data.frame.default",
    "as.data.frame.data.frame",
    "as.data.frame.list",
    "as.data.frame.matrix",
    "as.data.frame.vector",
    "as.data.frame.character",
    "as.data.frame.numeric",
    "as.data.frame.integer",
    "as.data.frame.logical",
    "as.data.frame.factor",
    "row.names",
    "row.names<-",
    ".row_names_info",
    "dim.data.frame",
    "NROW",
    "NCOL",
    "make.names",
    "make.unique",
    "[.data.frame",
    "[[.data.frame",
    "$.data.frame",
    "[<-.data.frame",
    "[[<-.data.frame",
    "$<-.data.frame",
    "cbind.data.frame",
    "rbind.data.frame",
    "head.data.frame",
    "tail.data.frame",
    "print.data.frame",
    "format.data.frame",
    "str.data.frame",
    "summary",
    "summary.default",
    "summary.data.frame",
    "duplicated.data.frame",
    "unique.data.frame",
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
    "split.default",
    "split.data.frame",
    "unsplit",
    "tapply",
    "by",
    "by.default",
    "by.data.frame",
    "print.by",
    "ave",
    "aggregate",
    "aggregate.default",
    "aggregate.data.frame",
    "aggregate.formula",
    "table",
    "is.table",
    "as.table",
    "as.table.default",
    "print.table",
    "as.data.frame.table",
    "ftable",
    "format.ftable",
    "print.ftable",
    "xtabs",
    "margin.table",
    "marginSums",
    "prop.table",
    "proportions",
    "addmargins",
    "merge",
    "merge.default",
    "merge.data.frame",
    "cut",
    "cut.default",
    "findInterval",
    "Sys.Date",
    "Sys.time",
    "Sys.timezone",
    "proc.time",
    "print.proc_time",
    "system.time",
    "as.Date",
    "as.Date.default",
    "as.Date.character",
    "as.Date.numeric",
    "as.Date.POSIXct",
    "as.Date.POSIXlt",
    "as.Date.Date",
    "format.Date",
    "as.character.Date",
    "print.Date",
    "as.data.frame.Date",
    "seq.Date",
    "cut.Date",
    "weekdays",
    "months",
    "quarters",
    "julian",
    "[.Date",
    "[[.Date",
    "c.Date",
    "mean.Date",
    "Math.Date",
    "Summary.Date",
    "Ops.Date",
    "as.POSIXct",
    "as.POSIXct.default",
    "as.POSIXct.POSIXlt",
    "as.POSIXct.Date",
    "as.POSIXct.numeric",
    "as.POSIXct.character",
    "as.POSIXlt",
    "as.POSIXlt.default",
    "as.POSIXlt.POSIXct",
    "as.POSIXlt.Date",
    "as.POSIXlt.numeric",
    "as.POSIXlt.character",
    "strptime",
    "strftime",
    "format.POSIXct",
    "format.POSIXlt",
    "as.character.POSIXt",
    "print.POSIXct",
    "print.POSIXlt",
    "as.data.frame.POSIXct",
    "as.data.frame.POSIXlt",
    "as.double.POSIXlt",
    "length.POSIXlt",
    "is.na.POSIXlt",
    "[.POSIXct",
    "[[.POSIXct",
    "[.POSIXlt",
    "[[.POSIXlt",
    "seq.POSIXt",
    "cut.POSIXt",
    "c.POSIXct",
    "c.POSIXlt",
    "mean.POSIXct",
    "mean.POSIXlt",
    "Summary.POSIXct",
    "Summary.POSIXlt",
    "Ops.POSIXt",
    "difftime",
    "as.difftime",
    "units",
    "units<-",
    "format.difftime",
    "print.difftime",
    "as.double.difftime",
    "as.data.frame.difftime",
    "[.difftime",
    "c.difftime",
    "mean.difftime",
    "Math.difftime",
    "Summary.difftime",
    "Ops.difftime",
    "simplify2array",
    "match.fun",
    "mapply",
    "eapply",
    "rapply",
    "Find",
    "Position",
    "Negate",
    "Vectorize",
    ".rook_vectorize_exec",
    "union",
    "intersect",
    "setdiff",
    "setequal",
    "is.element",
    "append",
    "replace",
    "rle",
    "print.rle",
    "inverse.rle",
    "diff",
    "diff.default",
    "diff.Date",
    "diff.POSIXt",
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
    "R.Version",
    "capabilities",
    "extSoftVersion",
    "print.simple.list",
    "grepv",
    "regexpr",
    "gregexpr",
    "regexec",
    "gregexec",
    "regmatches",
    "regmatches<-",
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
    "median",
    "median.default",
    "quantile",
    "quantile.default",
    "IQR",
    "mad",
    "fivenum",
    "weighted.mean",
    "weighted.mean.default",
    "var",
    "sd",
    "cov",
    "cor",
    "cov2cor",
    "mahalanobis",
    "dist",
    "print.dist",
    "as.matrix",
    "as.matrix.default",
    "as.matrix.data.frame",
    "as.matrix.dist",
    "fft",
    "mvfft",
    "convolve",
    "filter",
    "acf",
    "pacf",
    "ccf",
    "print.acf",
    "uniroot",
    "polyroot",
    "integrate",
    "print.integrate",
    "approx",
    "approxfun",
    ".rook_approxfun_eval",
    "spline",
    "splinefun",
    ".rook_splinefun_eval",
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
    "print.lm",
    "print.summary.lm",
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
    "print.glm",
    "print.summary.glm",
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
    "print.anova",
    "deviance",
    "df.residual",
    "nobs",
    "logLik",
    "print.logLik",
    "AIC",
    "BIC",
    "hatvalues",
    "cooks.distance",
    "rstandard",
    "rstudent",
    "print.htest",
    "t.test",
    "t.test.default",
    "t.test.formula",
    "wilcox.test",
    "wilcox.test.default",
    "wilcox.test.formula",
    "chisq.test",
    "fisher.test",
    "prop.test",
    "binom.test",
    "ks.test",
    "var.test",
    "var.test.default",
    "var.test.formula",
    "cor.test",
    "shapiro.test",
    "kmeans",
    "print.kmeans",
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
    "open.connection",
    "close",
    "close.connection",
    "isOpen",
    "isIncomplete",
    "isSeekable",
    "flush",
    "flush.connection",
    "seek",
    "seek.connection",
    "truncate",
    "truncate.connection",
    "pushBack",
    "pushBackLength",
    "summary.connection",
    "print.connection",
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
    "as.character.octmode",
    "format.octmode",
    "print.octmode",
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
    "as.character.numeric_version",
    "print.numeric_version",
    "Ops.numeric_version",
    "[[.numeric_version",
    "print.packageDescription",
    "data",
    "assign",
    "environmentName",
    "parent.env",
    "parent.env<-",
    "list2env",
    "as.list.environment",
    "stopifnot",
    ".rook_load_dataset",
    ".rook_cmrg_step",
    ".rook_cow_copies",
    ".rook_is_compact_seq",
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
    "chol2inv",
    "forwardsolve",
    "is.qr",
    "qr.X",
    "qr.qy",
    "qr.qty",
    "qr.coef",
    "qr.fitted",
    "qr.resid",
    "qr.solve",
    "norm",
    "rcond",
    "kappa",
    "kappa.default",
    "expm",
    "Schur",
    "determinant",
    "sparseMatrix",
    "Matrix",
    "Diagonal",
    "nnzero",
    ".rook_validate_sparse_csc",
    ".rook_cluster_evalq",
    "print.SOCKcluster",
    "print.cluster",
    "colors",
    "colours",
    "rgb",
    "gray",
    "grey",
    "hsv",
    "hcl",
    "hcl.colors",
    "palette.colors",
    "palette",
    "col2rgb",
    "adjustcolor",
    "as.raster",
    "is.raster",
    "svg",
    "pdf",
    "png",
    "wasmCanvasDevice",
    "dev.cur",
    "dev.list",
    "dev.next",
    "dev.prev",
    "dev.set",
    "dev.off",
    "graphics.off",
    "dev.size",
    "dev.control",
    "recordPlot",
    "replayPlot",
    "plot",
    "plot.new",
    "plot.window",
    "par",
    "plot.default",
    "plot.formula",
    "plot.lm",
    "points",
    "lines",
    "segments",
    "arrows",
    "abline",
    "rect",
    "polygon",
    "polypath",
    "text",
    "mtext",
    "title",
    "axis",
    "Axis",
    "box",
    "grid",
    "legend",
    "rasterImage",
    "strwidth",
    "strheight",
    "hist",
    "boxplot",
    "boxplot.default",
    "boxplot.formula",
    "barplot",
    "pie",
    "dotchart",
    "stripchart",
    "image",
    "contour",
    "filled.contour",
    "pairs",
    "matplot",
    "matlines",
    "matpoints",
    "curve",
    "qqnorm",
    "qqline",
    "qqplot",
    "layout",
    "layout.show",
    "split.screen",
    "screen",
    "erase.screen",
    "close.screen",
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

/// Returns the static table of all builtin symbol names registered in `baseenv()`.
///
/// # Returns
/// Static slice of `base` builtin names.
#[must_use]
pub const fn all_base_builtin_names() -> &'static [&'static str] {
    BASE_BUILTIN_NAMES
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
        let p_adj_methods: Vec<Option<String>> = rook_rt::PAdjustMethod::ALL_R_NAMES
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
    #[allow(clippy::too_many_lines)]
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

        // 1. S3 & S4 Internal Generics (`O(1)` `val_is_object` guard; zero overhead on unclassed vectors)
        if let Some(out) = self.try_dispatch_internal_generic(name, &args, env_id)? {
            return Ok(out);
        }

        // 2. S3 & S4 `Ops` (`Arith`, `Compare`, `Logic`) binary/unary group generics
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
            if let [(_, a0)] = args.as_slice()
                && let Some(out) = self.try_oop_unary_op(name, a0, env_id)?
            {
                return Ok(out);
            }
            if let [(_, a0), (_, a1)] = args.as_slice()
                && let Some(out) = self.try_s3_binary_ops(name, a0, a1, env_id)?
            {
                return Ok(out);
            }
        }

        // 3. S3 & S4 `Math`, `Math2`, `Complex`, and `Summary` group generics
        if let Some(s3_grp) = match name {
            "sqrt" | "abs" | "sign" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "cosh"
            | "sinh" | "tanh" | "acosh" | "asinh" | "atanh" | "cospi" | "sinpi" | "tanpi"
            | "gamma" | "lgamma" | "digamma" | "trigamma" | "exp" | "expm1" | "log" | "log1p"
            | "log2" | "log10" | "floor" | "ceiling" | "trunc" | "round" | "signif" | "cumsum"
            | "cumprod" | "cummax" | "cummin" => Some("Math"),
            "Re" | "Im" | "Mod" | "Arg" | "Conj" => Some("Complex"),
            "sum" | "prod" | "min" | "max" | "range" | "any" | "all" => Some("Summary"),
            _ => None,
        } && let Some(out) = self.try_oop_group_dispatch(name, s3_grp, &args, env_id)?
        {
            return Ok(out);
        }

        match name {
            "+" | "-" if args.len() == 1 => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_unary_op(name, a0, &mut warns)?;
                Ok(EvalOutput::vis(res))
            }
            "!" => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_unary_op("!", a0, &mut warns)?;
                Ok(EvalOutput::vis(res))
            }
            "+" | "-" | "*" | "/" | "^" | "%%" | "%/%" => {
                let mut iter = args.into_iter();
                let lhs = iter.next().map_or(RVal::Null, |(_, v)| v);
                let rhs = iter.next().map_or(RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_binary_arith_owned(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "<" | "<=" | ">" | ">=" | "==" | "!=" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_relational(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "&" | "|" | "xor" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_vec_logic(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            ":" => self.eval_colon_op(&args, env_id),
            "%*%" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_matmul_r(lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "%x%" | "kronecker" => {
                let lhs = Self::arg_by_tag_or_pos(&args, "X", 0).unwrap_or(&RVal::Null);
                let rhs = Self::arg_by_tag_or_pos(&args, "Y", 1).unwrap_or(&RVal::Null);
                let mut warns = Vec::new();
                let res = eval_kronecker(lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "[" => {
                let base = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut drop = true;
                let mut subs = Vec::new();
                for (t, v) in args.iter().skip(1) {
                    if t.as_deref() == Some("drop") {
                        drop = self.eval_scalar_cond(v)?;
                    } else {
                        subs.push(v.clone());
                    }
                }
                let mut warns = Vec::new();
                let res = eval_subset_single(base, &subs, drop, &mut warns)?;
                Ok(EvalOutput::vis(res))
            }
            "[[" => {
                let base = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::Env(eid) = base {
                    let key_arg = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                    if key_arg.typeof_str() != "character" || key_arg.r_len_u64() != 1 {
                        return Err(rt_err("wrong args for environment subsetting").into());
                    }
                    let key = to_chr_vec(key_arg)
                        .unwrap_or_default()
                        .first()
                        .cloned()
                        .flatten()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| rt_err("wrong args for environment subsetting"))?;
                    let has_exact = usize::try_from(*eid)
                        .ok()
                        .and_then(|i| self.envs.get(i))
                        .is_some_and(|e| e.bindings.contains_key(&key));
                    return if has_exact {
                        Ok(EvalOutput::vis(self.lookup_var(*eid, &key, false)?))
                    } else {
                        Ok(EvalOutput::vis(RVal::Null))
                    };
                }
                let mut exact = true;
                let mut subs = Vec::new();
                for (t, v) in args.iter().skip(1) {
                    if t.as_deref() == Some("exact") {
                        exact = self.eval_scalar_cond(v)?;
                    } else {
                        subs.push(v.clone());
                    }
                }
                let mut warns = Vec::new();
                let res = eval_subset_double(base, &subs, exact, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "[<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                let mid_end = args.len().saturating_sub(1);
                let subs: Vec<RVal> = args
                    .get(1..mid_end)
                    .unwrap_or_default()
                    .iter()
                    .map(|(_, v)| v.clone())
                    .collect();
                let mut warns = Vec::new();
                apply_subassign_single(&mut target, &subs, rhs, &mut self.cow_copies, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::invis(target))
            }
            "[[<-" | "$<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let idx = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                apply_subassign_double(&mut target, idx, rhs, &mut self.cow_copies, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::invis(target))
            }
            "@<-" | "slot<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let sname = args
                    .get(1)
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                if matches!(target, RVal::S4(_))
                    && self.builtin_s3_generic_stack.last().map(String::as_str) != Some(name)
                    && let Some(out) = self.try_dispatch_s4_direct(
                        name,
                        &[target.clone(), RVal::scalar_str(sname.clone()), rhs.clone()],
                        args,
                        Some(RVal::Builtin(name.to_owned())),
                        env_id,
                    )?
                {
                    return Ok(out);
                }
                if name == "@<-"
                    && self.val_is_object(&target)
                    && !matches!(target, RVal::S4(_))
                    && let Some((mname, mfn, rem)) =
                        self.find_s3_op_or_group("@<-", None, &target, env_id)
                {
                    let ctx = S3ActiveContext {
                        generic: "@<-".to_owned(),
                        method_name: mname,
                        remaining_classes: rem,
                        forwarded_args: vec![
                            (None, target),
                            (None, RVal::scalar_str(sname)),
                            (Some("value".to_owned()), rhs),
                        ],
                        search_env: env_id,
                    };
                    return self.invoke_s3_method_with_ctx(mfn, ctx);
                }
                self.apply_s4_slot_assign(&mut target, &sname, rhs)?;
                Ok(EvalOutput::invis(target))
            }
            "c" => {
                let mut warns = Vec::new();
                combine_c(&args, &mut warns)
                    .map_err(EvalFlow::from)
                    .and_then(|res| {
                        self.flush_warnings(warns, env_id)
                            .map(|()| EvalOutput::vis(res))
                    })
            }
            "list" | "pairlist" => {
                let is_pl = name == "pairlist";
                if is_pl && args.is_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let any_named = args
                    .iter()
                    .any(|(t, _)| t.as_ref().is_some_and(|s| !s.is_empty()));
                let names = any_named.then(|| {
                    args.iter()
                        .map(|(t, _)| Some(t.clone().unwrap_or_default()))
                        .collect()
                });
                let elems = args.into_iter().map(|(_, v)| v).collect();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: is_pl,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names,
                        ..RAttrs::default()
                    },
                }))))
            }
            "expression" => {
                let elems = args.into_iter().map(|(_, v)| v).collect();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: false,
                    is_expr_vec: true,
                    attrs: RAttrs::default(),
                }))))
            }
            "length" => {
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                let len = v.r_len_u64();
                if let Ok(i32_len) = i32::try_from(len) {
                    return Ok(EvalOutput::vis(RVal::scalar_int(RInteger::from_raw_abi(
                        i32_len,
                    ))));
                }
                Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(
                    rook_rt::u64_to_f64_lossless_hi_lo(len),
                ))))
            }
            "length<-" => self.eval_length_assign(args, env_id),
            "is.na<-" => self.eval_is_na_assign(args, env_id),
            "xtfrm" | "xtfrm.default" => self.eval_xtfrm_default(&args, env_id),
            "typeof" => {
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                Ok(EvalOutput::vis(RVal::scalar_str(v.typeof_str())))
            }
            "mode" | "storage.mode" => {
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                let m = match v.typeof_str() {
                    "integer" | "double" => {
                        if name == "mode" {
                            "numeric"
                        } else {
                            v.typeof_str()
                        }
                    }
                    "closure" | "builtin" => "function",
                    "symbol" => "name",
                    "language" => "call",
                    other => other,
                };
                Ok(EvalOutput::vis(RVal::scalar_str(m)))
            }
            "sqrt" | "abs" | "sign" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "cosh"
            | "sinh" | "tanh" | "acosh" | "asinh" | "atanh" | "cospi" | "sinpi" | "tanpi"
            | "gamma" | "lgamma" | "digamma" | "trigamma" | "factorial" | "lfactorial" | "erf"
            | "erfc" | "exp" | "expm1" | "log" | "log1p" | "log2" | "log10" | "floor"
            | "ceiling" | "trunc" | "Re" | "Im" | "Mod" | "Arg" | "Conj" => {
                if name == "log"
                    && let Some(base_v) = Self::arg_by_tag_or_pos(&args, "base", 1)
                {
                    let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                    let mut warns = Vec::new();
                    let ln_x = eval_math_unary("log", a0, &mut warns)?;
                    let ln_b = eval_math_unary("log", base_v, &mut warns)?;
                    let ratio = eval_binary_arith("/", &ln_x, &ln_b, &mut warns)?;
                    self.flush_warnings(warns, env_id)?;
                    return Ok(EvalOutput::vis(ratio));
                }
                let owned_a0 = args.into_iter().next().map_or(RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_math_unary_owned(name, owned_a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "round" | "signif" => {
                let a0 = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let default_dig = if name == "signif" { 6 } else { 0 };
                let mut warns = Vec::new();
                let digits = if let Some(dv) = Self::arg_by_tag_or_pos(&args, "digits", 1) {
                    to_int_vec(dv, &mut warns)?
                        .first()
                        .and_then(|i| i.to_finite_i32())
                        .unwrap_or(default_dig)
                } else {
                    default_dig
                };
                let dbls = to_dbl_vec(a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                let attrs = a0.attrs().cloned().unwrap_or_default();
                let out = dbls
                    .into_iter()
                    .map(|d| {
                        if d.is_na_or_nan() || d.is_infinite() {
                            d
                        } else if name == "round" {
                            RDouble::from_f64(round_half_even(d.to_f64(), digits))
                        } else {
                            RDouble::from_f64(signif_half_even(d.to_f64(), digits))
                        }
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Double(out),
                    attrs,
                    a0.is_no_na_dbl(),
                )))))
            }
            "sum" | "prod" | "min" | "max" | "range" | "mean" | "any" | "all" => {
                self.eval_summary_builtin(name, &args, env_id)
            }
            "cumsum" | "cumprod" | "cummin" | "cummax" => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_cumulative(name, a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "pmin" | "pmax" => {
                let mut na_rm = false;
                let mut vecs = Vec::new();
                for (t, v) in args {
                    if t.as_deref() == Some("na.rm") {
                        na_rm = self.eval_scalar_cond(&v)?;
                    } else {
                        vecs.push(v);
                    }
                }
                let mut warns = Vec::new();
                let res = eval_pmin_pmax(&vecs, name == "pmax", na_rm, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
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

    /// Evaluates R's colon sequence `a:b` (producing `CompactSeq` on exact integer bounds!).
    ///
    /// # Arguments
    /// * `args` - `[from, to]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `CompactSeq` or `double` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on `NA`/`NaN`/`Inf` or empty endpoints!
    pub fn eval_colon_op(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let a = args.first().map_or(&RVal::Null, |(_, v)| v);
        let b = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let (RVal::Atomic(avb), RVal::Atomic(bvb)) = (a, b)
            && let (AtomicStorage::Integer(av), AtomicStorage::Integer(bv)) =
                (&avb.storage, &bvb.storage)
            && let ([ai], [bi]) = (av.as_slice(), bv.as_slice())
            && let (Some(fa), Some(fb)) = (ai.to_finite_i32(), bi.to_finite_i32())
        {
            let empty_seq = CompactSeqDesc {
                start: 0,
                step: 1,
                len: 0,
                refcount: rook_rt::RefCountWord::UNIQUE,
            };
            let seq = CompactSeqDesc::colon(i64::from(fa), i64::from(fb)).unwrap_or(empty_seq);
            let elem_bytes = if i32::try_from(seq.len).is_ok() { 1 } else { 8 };
            self.check_long_vector_allowed(seq.len, elem_bytes)?;
            let mode = if i32::try_from(seq.len).is_ok() {
                CompactSeqMode::Integer
            } else {
                CompactSeqMode::Double
            };
            return Ok(EvalOutput::vis(RVal::CompactSeq(
                seq,
                mode,
                Rc::new(RAttrs::default()),
            )));
        }
        let mut warns = Vec::new();
        let da = to_dbl_vec(a, &mut warns)?;
        let db = to_dbl_vec(b, &mut warns)?;
        if da.len() > 1 || db.len() > 1 {
            warns.push("numerical expression has > 1 elements: only the first used");
        }
        self.flush_warnings(warns, env_id)?;
        let (Some(&fa), Some(&fb)) = (da.first(), db.first()) else {
            return Err(rt_err("argument of length 0").into());
        };
        if fa.is_na_or_nan() || fb.is_na_or_nan() || fa.is_infinite() || fb.is_infinite() {
            return Err(rt_err("NA/NaN argument").into());
        }
        let va = fa.to_f64();
        let vb = fb.to_f64();
        // If `va` is an exact integer up to `2^53 - 1`, construct `O(1)` `CompactSeqDesc` (Integer or 64-bit Double)!
        if va.fract() == 0.0
            && (-9_007_199_254_740_991.0..=9_007_199_254_740_991.0).contains(&va)
            && (-9_007_199_254_740_991.0..=9_007_199_254_740_991.0).contains(&vb)
        {
            let step_f = if va <= vb { 1.0 } else { -1.0 };
            let n_steps = ((vb - va) * step_f).floor().max(0.0);
            let end_f = n_steps.mul_add(step_f, va);
            let from64 = format!("{va:.0}").parse::<i64>().unwrap_or(0);
            let to64 = format!("{end_f:.0}").parse::<i64>().unwrap_or(0);
            let empty_seq = CompactSeqDesc {
                start: 0,
                step: 1,
                len: 0,
                refcount: rook_rt::RefCountWord::UNIQUE,
            };
            if (-2_147_483_647.0..=2_147_483_647.0).contains(&va)
                && (-2_147_483_647.0..=2_147_483_647.0).contains(&end_f)
            {
                let seq = CompactSeqDesc::colon(from64, to64).unwrap_or(empty_seq);
                let elem_bytes = if i32::try_from(seq.len).is_ok() { 1 } else { 8 };
                self.check_long_vector_allowed(seq.len, elem_bytes)?;
                let mode = if i32::try_from(seq.len).is_ok() {
                    CompactSeqMode::Integer
                } else {
                    CompactSeqMode::Double
                };
                return Ok(EvalOutput::vis(RVal::CompactSeq(
                    seq,
                    mode,
                    Rc::new(RAttrs::default()),
                )));
            }
            if n_steps + 1.0 > 4_194_304.0 {
                let seq = CompactSeqDesc::colon(from64, to64).unwrap_or(empty_seq);
                self.check_long_vector_allowed(seq.len, 8)?;
                return Ok(EvalOutput::vis(RVal::CompactSeq(
                    seq,
                    CompactSeqMode::Double,
                    Rc::new(RAttrs::default()),
                )));
            }
        }
        let step = if va <= vb { 1.0 } else { -1.0 };
        let count_f = ((vb - va) * step).floor() + 1.0;
        if count_f > 4_194_304.0 {
            return Err(rt_err("result would be too long a vector").into());
        }
        let count = format!("{count_f:.0}").parse::<usize>().unwrap_or(0);
        let mut out = Vec::with_capacity(count);
        for k in 0..count {
            let kf = k.to_string().parse::<f64>().unwrap_or(0.0);
            out.push(RDouble::from_f64(kf.mul_add(step, va)));
        }
        Ok(EvalOutput::vis(RVal::dbl_vec(out)))
    }

    /// Evaluates `sum`, `prod`, `min`, `max`, `range`, `mean`, `any`, and `all`.
    ///
    /// # Arguments
    /// * `name` - Reduction function name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Reduced [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates type or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_summary_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut na_rm = false;
        let mut vals = Vec::new();
        for (t, v) in args {
            if t.as_deref() == Some("na.rm") {
                na_rm = self.eval_scalar_cond(v)?;
            } else {
                vals.push(v.clone());
            }
        }
        let mut warns = Vec::new();
        let res = match name {
            "sum" => eval_sum(&vals, na_rm, &mut warns)?,
            "min" => eval_min_max(&vals, false, na_rm, &mut warns)?,
            "max" => eval_min_max(&vals, true, na_rm, &mut warns)?,
            "range" => eval_min_max(&vals, false, na_rm, &mut warns).and_then(|lo| {
                eval_min_max(&vals, true, na_rm, &mut warns)
                    .and_then(|hi| combine_c(&[(None, lo), (None, hi)], &mut warns))
            })?,
            "prod" => {
                let mut acc = RDouble::ONE;
                for v in &vals {
                    for d in to_dbl_vec(v, &mut warns)? {
                        if d.is_na_or_nan() {
                            if !na_rm {
                                self.flush_warnings(warns, env_id)?;
                                return Ok(EvalOutput::vis(RVal::scalar_dbl(d)));
                            }
                        } else {
                            acc = RDouble::from_f64(acc.to_f64() * d.to_f64());
                        }
                    }
                }
                RVal::scalar_dbl(acc)
            }
            "mean" => {
                let Some(first) = vals.first() else {
                    return Err(rt_err("argument \"x\" is missing").into());
                };
                if let RVal::CompactSeq(seq, ..) = first {
                    let nf =
                        rook_rt::seq::i64_to_f64_approx(i64::try_from(seq.len).unwrap_or(i64::MAX));
                    let m = seq.sum_f64().to_f64() / nf;
                    return Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(m))));
                }
                let mut sum = 0.0_f64;
                let mut cnt: usize = 0;
                for d in to_dbl_vec(first, &mut warns)? {
                    if d.is_na_or_nan() {
                        if !na_rm {
                            self.flush_warnings(warns, env_id)?;
                            return Ok(EvalOutput::vis(RVal::scalar_dbl(d)));
                        }
                    } else {
                        sum += d.to_f64();
                        cnt = cnt.saturating_add(1);
                    }
                }
                if cnt == 0 {
                    RVal::scalar_dbl(RDouble::NAN)
                } else {
                    let cf = cnt.to_string().parse::<f64>().unwrap_or(1.0);
                    RVal::scalar_dbl(RDouble::from_f64(sum / cf))
                }
            }
            "any" => {
                let mut seen_na = false;
                for v in &vals {
                    for l in to_lgl_vec(v)? {
                        match l {
                            RLogical::True => return Ok(EvalOutput::vis(RVal::scalar_bool(true))),
                            RLogical::False => {}
                            RLogical::Na => {
                                if !na_rm {
                                    seen_na = true;
                                }
                            }
                        }
                    }
                }
                RVal::scalar_lgl(if seen_na {
                    RLogical::Na
                } else {
                    RLogical::False
                })
            }
            _ => {
                let mut seen_na = false;
                for v in &vals {
                    for l in to_lgl_vec(v)? {
                        match l {
                            RLogical::False => {
                                return Ok(EvalOutput::vis(RVal::scalar_bool(false)));
                            }
                            RLogical::True => {}
                            RLogical::Na => {
                                if !na_rm {
                                    seen_na = true;
                                }
                            }
                        }
                    }
                }
                RVal::scalar_lgl(if seen_na {
                    RLogical::Na
                } else {
                    RLogical::True
                })
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates type/value predicates (`is.na`, `is.nan`, `is.finite`, `is.infinite`, `isTRUE`, `isFALSE`, `is.*`).
    ///
    /// # Arguments
    /// * `name` - Predicate name.
    /// * `args` - Argument slice.
    ///
    /// # Returns
    /// Logical [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `is.finite`/`is.infinite`/`is.nan` is called on non-atomic types!
    #[allow(clippy::too_many_lines, clippy::self_only_used_in_recursion)]
    fn eval_predicate_builtin(&self, name: &str, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = args.first().map_or(&RVal::Null, |(_, v)| v);
        match name {
            "is.null" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(x, RVal::Null)))),
            "is.object" => Ok(EvalOutput::vis(RVal::scalar_bool(self.val_is_object(x)))),
            "is.logical" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "logical",
            ))),
            "is.integer" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "integer"
                    && !x
                        .attrs()
                        .and_then(|a| a.class.as_ref())
                        .is_some_and(|c| c.iter().any(|s| s == "factor")),
            ))),
            "is.double" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "double",
            ))),
            "is.numeric" => Ok(EvalOutput::vis(RVal::scalar_bool(
                matches!(x.typeof_str(), "integer" | "double")
                    && !x
                        .attrs()
                        .and_then(|a| a.class.as_ref())
                        .is_some_and(|c| c.iter().any(|s| s == "factor")),
            ))),
            "is.complex" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "complex",
            ))),
            "is.character" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "character",
            ))),
            "is.raw" => Ok(EvalOutput::vis(RVal::scalar_bool(x.typeof_str() == "raw"))),
            "is.list" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x.typeof_str(),
                "list" | "pairlist"
            )))),
            "is.atomic" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Atomic(_) | RVal::CompactSeq(..) | RVal::AltRep(_)
            )))),
            "is.matrix" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.attrs()
                    .and_then(|a| a.dim.as_ref())
                    .is_some_and(|d| d.len() == 2),
            ))),
            "is.array" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.attrs()
                    .and_then(|a| a.dim.as_ref())
                    .is_some_and(|d| !d.is_empty()),
            ))),
            "is.function" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Closure(_) | RVal::Builtin(_)
            )))),
            "is.symbol" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Symbol(_) | RVal::MissingArg
            )))),
            "is.call" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Call(_)
            )))),
            "is.language" => Ok(EvalOutput::vis(RVal::scalar_bool(
                matches!(x, RVal::Symbol(_) | RVal::Call(_))
                    || matches!(x, RVal::List(lb) if lb.is_expr_vec),
            ))),
            "is.environment" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Env(_)
            )))),
            "isTRUE" | "isFALSE" => {
                // Ignore `names`, reject `is.object(x)` or length != 1 or non-logical!
                let ok = if x.is_object() {
                    false
                } else if let RVal::Atomic(vb) = x
                    && let AtomicStorage::Logical(v) = &vb.storage
                    && let [only] = v.as_slice()
                {
                    if name == "isTRUE" {
                        only.is_true()
                    } else {
                        only.is_false()
                    }
                } else {
                    false
                };
                Ok(EvalOutput::vis(RVal::scalar_bool(ok)))
            }
            "is.na" => {
                let keep_attrs = RAttrs {
                    names: x.attrs().and_then(|a| a.names.clone()),
                    dim: x.attrs().and_then(|a| a.dim.clone()),
                    dimnames: x.attrs().and_then(|a| a.dimnames.clone()),
                    ..RAttrs::default()
                };
                let out: Vec<RLogical> = match x {
                    RVal::Null => Vec::new(),
                    RVal::CompactSeq(seq, ..) => {
                        let n = usize::try_from(seq.len).unwrap_or(0);
                        vec![RLogical::False; n]
                    }
                    RVal::Atomic(vb) => match &vb.storage {
                        AtomicStorage::Raw(v) => vec![RLogical::False; v.len()],
                        AtomicStorage::Logical(v) => {
                            v.iter().map(|l| RLogical::from_bool(l.is_na())).collect()
                        }
                        AtomicStorage::Integer(v) => {
                            v.iter().map(|i| RLogical::from_bool(i.is_na())).collect()
                        }
                        AtomicStorage::Double(v) => v
                            .iter()
                            .map(|d| RLogical::from_bool(d.is_na_or_nan()))
                            .collect(),
                        AtomicStorage::Complex(v) => {
                            v.iter().map(|z| RLogical::from_bool(z.is_na())).collect()
                        }
                        AtomicStorage::Character(v) => {
                            v.iter().map(|s| RLogical::from_bool(s.is_none())).collect()
                        }
                    },
                    RVal::List(lb) => lb
                        .elems
                        .iter()
                        .map(|e| {
                            if e.r_len_u64() == 1
                                && self
                                    .eval_predicate_builtin("is.na", &[(None, e.clone())])
                                    .ok()
                                    .and_then(|eo| to_lgl_vec(&eo.value).ok())
                                    .and_then(|lv| lv.first().copied())
                                    == Some(RLogical::True)
                            {
                                RLogical::True
                            } else {
                                RLogical::False
                            }
                        })
                        .collect(),
                    RVal::AltRep(ab) => {
                        if ab.vec.backing.is_known_no_na() {
                            let n = usize::try_from(ab.vec.len()).unwrap_or(0);
                            vec![RLogical::False; n]
                        } else {
                            let mat = crate::coerce::materialize_altrep_to_atomic(ab)?;
                            return self.eval_predicate_builtin("is.na", &[(None, mat)]);
                        }
                    }
                    RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::Call(_)
                    | RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::Env(_)
                    | RVal::S4(_)
                    | RVal::ExternalPtr(_)
                    | RVal::WeakRef(_) => vec![RLogical::False],
                };
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Logical(out),
                    keep_attrs,
                    true,
                )))))
            }
            _ => {
                // `is.nan`, `is.infinite`, `is.finite` MUST error on `closure` / `list` / `environment` / `S4`!
                let keep_attrs = RAttrs {
                    names: x.attrs().and_then(|a| a.names.clone()),
                    dim: x.attrs().and_then(|a| a.dim.clone()),
                    dimnames: x.attrs().and_then(|a| a.dimnames.clone()),
                    ..RAttrs::default()
                };
                let out: Vec<RLogical> = match x {
                    RVal::Null => Vec::new(),
                    RVal::CompactSeq(seq, ..) => {
                        let n = usize::try_from(seq.len).unwrap_or(0);
                        vec![RLogical::from_bool(name == "is.finite"); n]
                    }
                    RVal::Atomic(vb) => match &vb.storage {
                        AtomicStorage::Raw(v) => {
                            vec![RLogical::from_bool(name == "is.finite"); v.len()]
                        }
                        AtomicStorage::Character(v) => vec![RLogical::False; v.len()],
                        AtomicStorage::Logical(v) => v
                            .iter()
                            .map(|l| RLogical::from_bool(name == "is.finite" && !l.is_na()))
                            .collect(),
                        AtomicStorage::Integer(v) => v
                            .iter()
                            .map(|i| RLogical::from_bool(name == "is.finite" && !i.is_na()))
                            .collect(),
                        AtomicStorage::Double(v) => v
                            .iter()
                            .map(|d| {
                                let b = match name {
                                    "is.nan" => d.is_nan_not_na(),
                                    "is.infinite" => d.is_infinite(),
                                    _ => !d.is_na_or_nan() && !d.is_infinite(),
                                };
                                RLogical::from_bool(b)
                            })
                            .collect(),
                        AtomicStorage::Complex(v) => v
                            .iter()
                            .map(|z| {
                                let b = match name {
                                    "is.nan" => {
                                        (z.re.is_nan_not_na() || z.im.is_nan_not_na())
                                            && !z.re.is_na_real()
                                            && !z.im.is_na_real()
                                    }
                                    "is.infinite" => z.re.is_infinite() || z.im.is_infinite(),
                                    _ => !z.is_na() && !z.re.is_infinite() && !z.im.is_infinite(),
                                };
                                RLogical::from_bool(b)
                            })
                            .collect(),
                    },
                    RVal::AltRep(ab) => {
                        let mat = crate::coerce::materialize_altrep_to_atomic(ab)?;
                        return self.eval_predicate_builtin(name, &[(None, mat)]);
                    }
                    RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::List(_)
                    | RVal::Call(_)
                    | RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::Env(_)
                    | RVal::S4(_)
                    | RVal::ExternalPtr(_)
                    | RVal::WeakRef(_) => {
                        return Err(rt_err(format!(
                            "default method not implemented for type '{}'",
                            x.typeof_str()
                        ))
                        .into());
                    }
                };
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Logical(out),
                    keep_attrs,
                    true,
                )))))
            }
        }
    }

    /// Evaluates explicit `as.*` coercions and zero-filled vector constructors (`integer(n)`, `numeric(n)`, `complex(...)`).
    ///
    /// # Arguments
    /// * `name` - Function name.
    /// * `args` - Argument slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Coerced or allocated [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid size or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_coerce_alloc_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let res = match name {
            "as.logical" => {
                RVal::lgl_vec(to_lgl_vec(args.first().map_or(&RVal::Null, |(_, v)| v))?)
            }
            "as.integer" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::CompactSeq(seq, ..) = x
                    && seq.fits_in_i32()
                {
                    RVal::CompactSeq(*seq, CompactSeqMode::Integer, Rc::new(RAttrs::default()))
                } else {
                    RVal::int_vec(to_int_vec(x, &mut warns)?)
                }
            }
            "as.double" | "as.numeric" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::CompactSeq(seq, ..) = x {
                    RVal::CompactSeq(*seq, CompactSeqMode::Double, Rc::new(RAttrs::default()))
                } else if let RVal::Atomic(vb) = x
                    && let AtomicStorage::Integer(iv) = &vb.storage
                    && vb.attrs.is_completely_empty()
                    && u64::try_from(iv.len()).unwrap_or(0)
                        >= crate::hooks_srcref::ALTREP_AUTO_THRESHOLD
                {
                    let vec = self.altrep_registry.make_deferred_coerce(
                        rook_rt::DeferredCoerceAltRep::from_int_buffer(
                            Rc::from(iv.as_slice()),
                            rook_rt::DeferredCoerceTarget::ToDouble,
                        ),
                    );
                    RVal::AltRep(Rc::new(crate::value::AltRepBox::new(vec)))
                } else {
                    RVal::dbl_vec(to_dbl_vec(x, &mut warns)?)
                }
            }
            "as.complex" => RVal::cplx_vec(to_cplx_vec(
                args.first().map_or(&RVal::Null, |(_, v)| v),
                &mut warns,
            )?),
            "as.character" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::CompactSeq(seq, CompactSeqMode::Integer, attrs) = x
                    && attrs.is_completely_empty()
                    && seq.len >= crate::hooks_srcref::ALTREP_AUTO_THRESHOLD
                {
                    self.check_long_vector_allowed(seq.len, 8)?;
                    let vec = self.altrep_registry.make_deferred_coerce(
                        rook_rt::DeferredCoerceAltRep::from_seq(
                            *seq,
                            rook_rt::DeferredCoerceTarget::ToCharacter,
                        ),
                    );
                    RVal::AltRep(Rc::new(crate::value::AltRepBox::new(vec)))
                } else {
                    RVal::chr_vec(to_chr_vec(x)?)
                }
            }
            "as.raw" => RVal::raw_vec(to_raw_vec(
                args.first().map_or(&RVal::Null, |(_, v)| v),
                &mut warns,
            )?),
            "as.list" | "as.pairlist" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if name == "as.pairlist" && x.r_len_u64() == 0 {
                    RVal::Null
                } else {
                    let elems = to_list_elems(x)?;
                    let names = x.attrs().and_then(|a| a.names.clone());
                    RVal::List(Rc::new(ListBox {
                        elems,
                        is_pairlist: name == "as.pairlist",
                        is_expr_vec: false,
                        attrs: RAttrs {
                            names,
                            ..RAttrs::default()
                        },
                    }))
                }
            }
            "as.symbol" | "as.name" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let s = to_chr_vec(x)?
                    .first()
                    .cloned()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| rt_err("attempt to use zero-length variable name"))?;
                RVal::Symbol(s)
            }
            "as.call" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let elems = to_list_elems(x)?;
                let Some(head) = elems.first().cloned() else {
                    return Err(rt_err("invalid length 0 argument to 'as.call'").into());
                };
                let nms = x.attrs().and_then(|a| a.names.clone());
                let call_args = elems
                    .into_iter()
                    .enumerate()
                    .skip(1)
                    .map(|(i, e)| {
                        let tag = nms
                            .as_ref()
                            .and_then(|n| n.get(i))
                            .cloned()
                            .flatten()
                            .filter(|s| !s.is_empty());
                        (tag, e)
                    })
                    .collect();
                RVal::make_call(head, call_args)
            }
            "as.environment" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                match x {
                    RVal::Env(eid) => RVal::Env(*eid),
                    RVal::List(lb) => {
                        let eid = self.alloc_env(Some(Self::EMPTY_ENV));
                        if let Some(nms) = &lb.attrs.names {
                            for (nm_opt, val) in nms.iter().zip(&lb.elems) {
                                if let Some(nm) = nm_opt
                                    && !nm.is_empty()
                                {
                                    self.set_var(eid, nm.clone(), val.clone());
                                }
                            }
                        }
                        RVal::Env(eid)
                    }
                    RVal::Atomic(_)
                        if matches!(x.typeof_str(), "character" | "integer" | "double") =>
                    {
                        let eid = self.resolve_env_or_search_arg(x)?;
                        self.ensure_attached_std_hydrated(eid);
                        RVal::Env(eid)
                    }
                    RVal::Null
                    | RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::Atomic(_)
                    | RVal::CompactSeq(..)
                    | RVal::AltRep(_)
                    | RVal::Call(_)
                    | RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::S4(_)
                    | RVal::ExternalPtr(_)
                    | RVal::WeakRef(_) => {
                        return Err(rt_err("invalid object for 'as.environment'").into());
                    }
                }
            }
            "complex" => {
                let len_opt =
                    self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "length.out", 0), env_id)?;
                let re_opt = Self::arg_by_tag_or_pos(args, "real", 1);
                let im_opt = Self::arg_by_tag_or_pos(args, "imaginary", 2);
                if re_opt.is_none() && im_opt.is_none() {
                    let n = len_opt.unwrap_or(0);
                    RVal::cplx_vec(vec![RComplex::new(RDouble::ZERO, RDouble::ZERO); n])
                } else {
                    let rv = re_opt
                        .map_or_else(|| Ok(vec![RDouble::ZERO]), |v| to_dbl_vec(v, &mut warns))?;
                    let iv = im_opt
                        .map_or_else(|| Ok(vec![RDouble::ZERO]), |v| to_dbl_vec(v, &mut warns))?;
                    let n = len_opt.unwrap_or_else(|| rv.len().max(iv.len()));
                    let mut out = Vec::with_capacity(n);
                    for i in 0..n {
                        let r = rv
                            .get(i.checked_rem(rv.len().max(1)).unwrap_or(0))
                            .copied()
                            .unwrap_or(RDouble::ZERO);
                        let im = iv
                            .get(i.checked_rem(iv.len().max(1)).unwrap_or(0))
                            .copied()
                            .unwrap_or(RDouble::ZERO);
                        if r.is_na_real() || im.is_na_real() {
                            out.push(RComplex::NA);
                        } else {
                            out.push(RComplex::new(r, im));
                        }
                    }
                    RVal::cplx_vec(out)
                }
            }
            _ => {
                let elem_bytes: u64 = match name {
                    "logical" | "integer" => 4,
                    "numeric" | "double" | "character" => 8,
                    _ => 1,
                };
                if let Some((_, raw_len_arg)) = args.first()
                    && raw_len_arg.typeof_str() == "double"
                    && raw_len_arg.r_len_u64() == 1
                    && let Ok(n_u64) = crate::hooks_srcref::parse_nonneg_u64_len(raw_len_arg)
                    && n_u64 > CompactSeqDesc::MAX_MATERIALIZE_LEN
                {
                    self.check_long_vector_allowed(n_u64, elem_bytes)?;
                    if name == "raw" {
                        return Err(
                            rt_err("negative or oversized length/extent is not allowed").into()
                        );
                    }
                    let scalar = match name {
                        "logical" => rook_rt::ConstantRepScalar::Logical(RLogical::False),
                        "integer" => rook_rt::ConstantRepScalar::Int(RInteger::ZERO),
                        "numeric" | "double" => rook_rt::ConstantRepScalar::Double(RDouble::ZERO),
                        _ => rook_rt::ConstantRepScalar::Character(Some(String::new())),
                    };
                    let vec = self.altrep_registry.make_constant_rep(scalar, n_u64);
                    return Ok(EvalOutput::vis(RVal::AltRep(Rc::new(
                        crate::value::AltRepBox::new(vec),
                    ))));
                }
                let n = self
                    .opt_usize_arg(args.first().map(|(_, v)| v), env_id)?
                    .unwrap_or(0);
                match name {
                    "logical" => RVal::lgl_vec(vec![RLogical::False; n]),
                    "integer" => RVal::int_vec(vec![RInteger::ZERO; n]),
                    "numeric" | "double" => RVal::dbl_vec_no_na(vec![RDouble::ZERO; n]),
                    "character" => RVal::chr_vec(vec![Some(String::new()); n]),
                    _ => RVal::raw_vec(vec![0_u8; n]),
                }
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates attribute, dimension, and S3 class builtins (`names`, `dim`, `dimnames`, `attr`, `structure`, `class`, `factor`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `NULL` attribute errors or dimension mismatches.
    #[allow(clippy::too_many_lines)]
    fn eval_attr_class_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "names" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::Env(eid) = x {
                    let nms = usize::try_from(*eid)
                        .ok()
                        .and_then(|i| self.envs.get(i))
                        .map_or_default(|e| e.bindings.keys().cloned().map(Some).collect());
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms)));
                }
                if let Some(nms) = x.attrs().and_then(|a| a.names.clone()) {
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "names<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                if matches!(x, RVal::Null) {
                    if matches!(val, RVal::Null) {
                        return Ok(EvalOutput::invis(RVal::Null));
                    }
                    return Err(rt_err("attempt to set an attribute on NULL").into());
                }
                if matches!(val, RVal::Null) {
                    let at = x.attrs_mut(&mut self.cow_copies)?;
                    at.names = None;
                    return Ok(EvalOutput::invis(x));
                }
                let mut nms = to_chr_vec(val)?;
                let x_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                if nms.len() > x_len {
                    return Err(
                        rt_err("'names' attribute must be the same length as the vector").into(),
                    );
                }
                if nms.len() < x_len {
                    nms.resize(x_len, None);
                }
                let at = x.attrs_mut(&mut self.cow_copies)?;
                at.names = Some(nms);
                Ok(EvalOutput::invis(x))
            }
            "unname" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let Ok(at) = x.attrs_mut(&mut self.cow_copies) {
                    at.names = None;
                    at.dimnames = None;
                }
                Ok(EvalOutput::vis(x))
            }
            "setNames" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let nm = Self::arg_by_tag_or_pos(&args, "nm", 1)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let out = self.eval_attr_class_builtin(
                    "names<-",
                    vec![(None, obj), (Some("value".to_owned()), nm)],
                    env_id,
                )?;
                Ok(EvalOutput::vis(out.value))
            }
            "dim" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if crate::linalg_sparse_builtins::is_sparse_s4(x) {
                    return Ok(EvalOutput::vis(
                        crate::linalg_sparse_builtins::sparse_dim_rval(x),
                    ));
                }
                if let Some(dims) = x.attrs().and_then(|a| a.dim.as_ref()) {
                    let ints = dims
                        .iter()
                        .map(|&d| {
                            RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                    return Ok(EvalOutput::vis(RVal::int_vec(ints)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "nrow" | "ncol" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let ax = usize::from(name == "ncol");
                if x.is_object() {
                    let dim_val = self
                        .call_builtin("dim", vec![(None, x.clone())], env_id)?
                        .value;
                    let mut warns = Vec::new();
                    if !matches!(dim_val, RVal::Null)
                        && let Ok(ints) = to_int_vec(&dim_val, &mut warns)
                        && let Some(&ri) = ints.get(ax)
                    {
                        return Ok(EvalOutput::vis(RVal::scalar_int(ri)));
                    }
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                if let Some(d) = x.attrs().and_then(|a| a.dim.as_ref()?.get(ax).copied()) {
                    let ri = RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0))
                        .unwrap_or(RInteger::NA);
                    return Ok(EvalOutput::vis(RVal::scalar_int(ri)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "dim<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                if matches!(val, RVal::Null) {
                    let at = x.attrs_mut(&mut self.cow_copies)?;
                    at.dim = None;
                    at.dimnames = None;
                    return Ok(EvalOutput::invis(x));
                }
                let mut warns = Vec::new();
                let ints = to_int_vec(val, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                if ints.is_empty() {
                    return Err(rt_err("length-0 dimension vector is invalid").into());
                }
                let mut dims = Vec::with_capacity(ints.len());
                let mut prod: usize = 1;
                for item in ints {
                    let Some(k) = item.to_finite_i32() else {
                        return Err(rt_err("the dims contain missing values").into());
                    };
                    let uk = usize::try_from(k)
                        .map_err(|_| rt_err("the dims contain negative values"))?;
                    prod = prod
                        .checked_mul(uk)
                        .ok_or_else(|| rt_err("too many elements"))?;
                    dims.push(uk);
                }
                let x_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                if prod != x_len {
                    return Err(rt_err("dims do not match the length of object").into());
                }
                let at = x.attrs_mut(&mut self.cow_copies)?;
                at.dim = Some(dims);
                at.dimnames = None;
                at.names = None;
                Ok(EvalOutput::invis(x))
            }
            "dimnames" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if crate::linalg_sparse_builtins::is_sparse_s4(x) {
                    return Ok(EvalOutput::vis(
                        crate::linalg_sparse_builtins::sparse_dimnames_rval(x),
                    ));
                }
                if let Some(lb) = crate::dataframe::as_data_frame_list(x) {
                    let rn =
                        crate::dataframe::RowNamesStorage::from_list_box(lb).to_character_rval();
                    let cn = lb
                        .attrs
                        .names
                        .as_ref()
                        .map_or(RVal::Null, |nms| RVal::chr_vec(nms.clone()));
                    return Ok(EvalOutput::vis(RVal::list_with_names(vec![rn, cn], None)));
                }
                if let Some(dn) = x.attrs().and_then(|a| a.dimnames.as_ref()) {
                    let elems = dn
                        .iter()
                        .map(|opt| {
                            opt.as_ref()
                                .map_or(RVal::Null, |v| RVal::chr_vec(v.clone()))
                        })
                        .collect();
                    let dnn = x
                        .attrs()
                        .and_then(|a| a.custom.get(".dnn"))
                        .and_then(|v| to_chr_vec(v).ok())
                        .filter(|n| n.len() == dn.len());
                    return Ok(EvalOutput::vis(RVal::list_with_names(elems, dnn)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "dimnames<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                if crate::linalg_sparse_builtins::is_sparse_s4(&x) {
                    let updated = crate::linalg_sparse_builtins::set_sparse_dimnames(
                        &x,
                        val,
                        &mut self.cow_copies,
                    )?;
                    return Ok(EvalOutput::invis(updated));
                }
                let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
                    return Err(rt_err("'dimnames' applied to non-array").into());
                };
                let parsed = parse_dimnames_arg(val, &dims)?;
                let dnn_names = if let RVal::List(lb) = val {
                    lb.attrs.names.clone()
                } else {
                    None
                };
                let _ = x.attrs_mut(&mut self.cow_copies).map(|at| {
                    if parsed.is_some()
                        && let Some(nms) = dnn_names
                    {
                        at.custom.insert(".dnn".to_owned(), RVal::chr_vec(nms));
                    } else {
                        at.custom.remove(".dnn");
                    }
                    at.dimnames = parsed;
                });
                Ok(EvalOutput::invis(x))
            }
            "rownames" | "colnames" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if crate::dataframe::is_data_frame(x) {
                    if name == "rownames" {
                        return self.eval_dataframe_builtin("row.names", args, env_id);
                    }
                    return self.eval_attr_class_builtin("names", args, env_id);
                }
                let ax = usize::from(name == "colnames");
                if crate::linalg_sparse_builtins::is_sparse_s4(x) {
                    if let Some(Some(nms)) =
                        crate::linalg_sparse_builtins::extract_sparse_dimnames(x)
                            .and_then(|dn| dn.get(ax).cloned())
                    {
                        return Ok(EvalOutput::vis(RVal::chr_vec(nms)));
                    }
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                if let Some(Some(nms)) = x.attrs().and_then(|a| a.dimnames.as_ref()?.get(ax)) {
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms.clone())));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "rownames<-" | "colnames<-" => {
                if args
                    .first()
                    .is_some_and(|(_, v)| crate::dataframe::is_data_frame(v))
                {
                    if name == "rownames<-" {
                        return self.eval_dataframe_builtin("row.names<-", args, env_id);
                    }
                    return self.eval_attr_class_builtin("names<-", args, env_id);
                }
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                let ax = usize::from(name == "colnames<-");
                let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
                    return Err(rt_err(
                        "attempt to set rownames/colnames on an object with no dimensions",
                    )
                    .into());
                };
                if ax >= dims.len() {
                    return Err(rt_err(
                        "attempt to set colnames on an object with less than two dimensions",
                    )
                    .into());
                }
                let new_ax = if matches!(val, RVal::Null) {
                    None
                } else {
                    let ch = to_chr_vec(val)?;
                    if ch.len() != dims.get(ax).copied().unwrap_or(0) {
                        return Err(rt_err("length of 'dimnames' not equal to array extent").into());
                    }
                    Some(ch)
                };
                let _ = x.attrs_mut(&mut self.cow_copies).map(|at| {
                    let dn = at.dimnames.get_or_insert_with(|| vec![None; dims.len()]);
                    let _ = dn.get_mut(ax).map(|slot| *slot = new_ax);
                    if dn.iter().all(Option::is_none) {
                        at.dimnames = None;
                    }
                });
                Ok(EvalOutput::invis(x))
            }
            "attr" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let which_v = Self::arg_by_tag_or_pos(&args, "which", 1).unwrap_or(&RVal::Null);
                let key = to_chr_vec(which_v)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("'which' must be of mode character"))?;
                if matches!(x, RVal::Null) {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let res = match key.as_str() {
                    "names" => self
                        .eval_attr_class_builtin("names", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    "dim" => self
                        .eval_attr_class_builtin("dim", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    "dimnames" => self
                        .eval_attr_class_builtin("dimnames", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    "class" => self
                        .eval_attr_class_builtin("oldClass", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    k if k == crate::string_builtins::HIDDEN_ENC_ATTR_KEY => RVal::Null,
                    _ => self
                        .val_attrs(x)
                        .and_then(|a| a.custom.get(&key).cloned())
                        .unwrap_or(RVal::Null),
                };
                Ok(EvalOutput::vis(res))
            }
            "attr<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let which_v = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let val = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                let key = to_chr_vec(which_v)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("'which' must be non-empty string"))?;
                self.set_single_attr(&mut x, &key, val, env_id)?;
                Ok(EvalOutput::invis(x))
            }
            "attributes" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let Some(at) = self.val_attrs(x) else {
                    return Ok(EvalOutput::vis(RVal::Null));
                };
                if at.is_completely_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let mut elems = Vec::new();
                let mut keys = Vec::new();
                if let Some(nms) = &at.names {
                    keys.push(Some("names".to_owned()));
                    elems.push(RVal::chr_vec(nms.clone()));
                }
                if let Some(dims) = &at.dim {
                    keys.push(Some("dim".to_owned()));
                    let iv = dims
                        .iter()
                        .map(|&d| {
                            RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                    elems.push(RVal::int_vec(iv));
                }
                if let Some(cls) = &at.class {
                    keys.push(Some("class".to_owned()));
                    elems.push(RVal::chr_vec(cls.iter().cloned().map(Some).collect()));
                }
                for (k, v) in &at.custom {
                    if k == ".dnn" || k == crate::string_builtins::HIDDEN_ENC_ATTR_KEY {
                        continue;
                    }
                    keys.push(Some(k.clone()));
                    elems.push(v.clone());
                }
                if keys.is_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(keys))))
            }
            "structure" => {
                let mut data = Self::arg_by_tag_or_pos(&args, ".Data", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                for (idx, (tag, val)) in args.into_iter().enumerate() {
                    if idx == 0 && tag.as_deref().is_none_or(|t| t == ".Data") {
                        continue;
                    }
                    if let Some(k) = tag
                        && k != ".Data"
                    {
                        self.set_single_attr(&mut data, &k, val, env_id)?;
                    }
                }
                Ok(EvalOutput::vis(data))
            }
            "oldClass" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let Some(cls) = self.val_attrs(x).and_then(|a| a.class.as_ref())
                    && !cls.is_empty()
                {
                    return Ok(EvalOutput::vis(RVal::chr_vec(
                        cls.iter().cloned().map(Some).collect(),
                    )));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "class" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let cls = self.class_of(x);
                Ok(EvalOutput::vis(RVal::chr_vec(
                    cls.into_iter().map(Some).collect(),
                )))
            }
            "class<-" | "oldClass<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                let clean_opt = if matches!(val, RVal::Null) {
                    None
                } else {
                    let ch = to_chr_vec(val)?;
                    let clean: Vec<String> = ch.into_iter().flatten().collect();
                    (!clean.is_empty()).then_some(clean)
                };
                if let RVal::Env(eid) = &x {
                    self.env_attrs_mut(*eid)?.class = clean_opt;
                } else {
                    x.attrs_mut(&mut self.cow_copies)?.class = clean_opt;
                }
                Ok(EvalOutput::invis(x))
            }
            "unclass" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let RVal::Env(eid) = &x {
                    if let Ok(at) = self.env_attrs_mut(*eid) {
                        at.class = None;
                    }
                } else if !matches!(x, RVal::Null)
                    && let Ok(at) = x.attrs_mut(&mut self.cow_copies)
                {
                    at.class = None;
                }
                Ok(EvalOutput::vis(x))
            }
            "inherits" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let what_v = Self::arg_by_tag_or_pos(&args, "what", 1).unwrap_or(&RVal::Null);
                let which = if let Some(wv) = Self::arg_by_tag_or_pos(&args, "which", 2) {
                    self.eval_scalar_cond(wv)?
                } else {
                    false
                };
                let what = to_chr_vec(what_v)?;
                Ok(EvalOutput::vis(self.eval_inherits(x, &what, which)))
            }
            "levels" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let lv = x
                    .attrs()
                    .and_then(|a| a.custom.get("levels").cloned())
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(lv))
            }
            "levels<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                self.set_single_attr(&mut x, "levels", val, env_id)?;
                Ok(EvalOutput::invis(x))
            }
            _ => {
                // `factor(x = character(), levels)`
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let chrs = to_chr_vec(x)?;
                let lvls: Vec<String> =
                    if let Some(lv_arg) = Self::arg_by_tag_or_pos(&args, "levels", 1) {
                        to_chr_vec(lv_arg)?.into_iter().flatten().collect()
                    } else {
                        let mut uniq: Vec<String> = chrs.iter().flatten().cloned().collect();
                        uniq.sort();
                        uniq.dedup();
                        uniq
                    };
                let codes: Vec<RInteger> = chrs
                    .into_iter()
                    .map(|opt| {
                        opt.and_then(|s| lvls.iter().position(|l| *l == s))
                            .and_then(|p| i32::try_from(p.saturating_add(1)).ok())
                            .and_then(RInteger::from_finite_i32)
                            .unwrap_or(RInteger::NA)
                    })
                    .collect();
                let mut fac = RVal::int_vec(codes);
                let mut cow: u64 = 0;
                let _ = fac.attrs_mut(&mut cow).map(|at| {
                    at.custom.insert(
                        "levels".to_owned(),
                        RVal::chr_vec(lvls.into_iter().map(Some).collect()),
                    );
                    at.class = Some(vec!["factor".to_owned()]);
                });
                Ok(EvalOutput::vis(fac))
            }
        }
    }

    /// Sets a single named attribute (`names`, `dim`, `dimnames`, `class`, or custom) on `target`.
    ///
    /// # Arguments
    /// * `target` - Mutable [`RVal`].
    /// * `key` - Attribute key.
    /// * `val` - Attribute value (`NULL` removes attribute).
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates `NULL` target or invalid attribute errors.
    pub fn set_single_attr(
        &mut self,
        target: &mut RVal,
        key: &str,
        val: RVal,
        env_id: u32,
    ) -> FlowResult<()> {
        match key {
            "names" => {
                *target = self
                    .eval_attr_class_builtin(
                        "names<-",
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            "dim" => {
                *target = self
                    .eval_attr_class_builtin(
                        "dim<-",
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            "dimnames" => {
                *target = self
                    .eval_attr_class_builtin(
                        "dimnames<-",
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            "class" => {
                *target = self
                    .eval_attr_class_builtin(
                        "class<-",
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            _ => {
                if matches!(target, RVal::Null) && matches!(val, RVal::Null) {
                    return Ok(());
                }
                if let RVal::Env(eid) = target {
                    let at = self.env_attrs_mut(*eid)?;
                    if matches!(val, RVal::Null) {
                        at.custom.remove(key);
                    } else {
                        at.custom.insert(key.to_owned(), val);
                    }
                    return Ok(());
                }
                let at = target.attrs_mut(&mut self.cow_copies)?;
                if matches!(val, RVal::Null) {
                    at.custom.remove(key);
                } else {
                    at.custom.insert(key.to_owned(), val);
                }
            }
        }
        Ok(())
    }
}
