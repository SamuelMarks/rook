// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Bundled clean-room R 4.6 standard packages and synthetic statistical datasets.
//!
//! Defines the 11 core R 4.6 virtual standard packages (`base`, `methods`, `stats`, `utils`,
//! `grDevices`, `graphics`, `grid`, `datasets`, `parallel`, `tools`, `compiler`) backed by
//! pre-compiled `ROOKAOT\x02` bytecode and Rust intrinsics.

/// Clean-room statistical dataset fixtures bundled in `datasets::`.
///
pub mod datasets;

pub use datasets::DatasetKind;

use crate::pkg_manifest::{PackageManifest, PackageVersion};
use rook_core::EncodingTag;
use rook_eval_core::builtins::all_base_builtin_names;
use rook_eval_core::core_types::{
    GRAPHICS_PKG_BUILTIN_NAMES, GRDEVICES_BUILTIN_NAMES, GRID_BUILTIN_NAMES, PARALLEL_BUILTIN_NAMES,
};
use std::collections::BTreeMap;

/// Strongly-typed identifier for the 11 core R 4.6 standard packages bundled with `rook`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StdPackageKind {
    /// Core `base` language, operators, vectors, data frames, connections, and OS primitives.
    Base,
    /// `methods` S4 meta-object protocol (`setClass`, `setGeneric`, `setMethod`, `new`, `slot`).
    Methods,
    /// `stats` probability distributions, `RNG`, `fft`, `optim`, `lm`, `glm`, and `"htest"` suite.
    Stats,
    /// `utils` delimited I/O (`read.csv`), `str`, `head`/`tail`, and package metadata inspection.
    Utils,
    /// `grDevices` color spaces (`rgb`, `gray`, `grey`) and output device descriptors.
    GrDevices,
    /// `graphics` base plotting primitives.
    Graphics,
    /// `grid` viewport and graphical object (`unit`, `gpar`) primitives.
    Grid,
    /// `datasets` clean-room statistical tables and numerical matrices (`penguins`, `iris`, etc.).
    Datasets,
    /// `parallel` CPU core detection, index partitioning, and `LEcuyer-CMRG` stream stepping.
    Parallel,
    /// `tools` file path utilities (`file_ext`, `file_path_sans_ext`, `toTitleCase`).
    Tools,
    /// `compiler` R 4.6 closure bytecode compilation interface (`cmpfun`, `compile`, `enableJIT`).
    Compiler,
}

impl StdPackageKind {
    /// All 11 bundled R 4.6 standard packages in canonical installation order.
    pub const ALL: [Self; 11] = [
        Self::Base,
        Self::Methods,
        Self::Stats,
        Self::Utils,
        Self::GrDevices,
        Self::Graphics,
        Self::Grid,
        Self::Datasets,
        Self::Parallel,
        Self::Tools,
        Self::Compiler,
    ];

    /// Standard non-`base` packages attached to `search()` on session startup (`R 4.6` order).
    pub const DEFAULT_ATTACHED: [Self; 6] = [
        Self::Stats,
        Self::Utils,
        Self::GrDevices,
        Self::Graphics,
        Self::Datasets,
        Self::Methods,
    ];

    /// Parses a package name string into its [`StdPackageKind`] when it matches a core package.
    ///
    /// # Arguments
    /// * `name` - Candidate package name.
    ///
    /// # Returns
    /// `Some(StdPackageKind)` for the 11 core R 4.6 standard packages, otherwise `None`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "base" => Some(Self::Base),
            "methods" => Some(Self::Methods),
            "stats" => Some(Self::Stats),
            "utils" => Some(Self::Utils),
            "grDevices" => Some(Self::GrDevices),
            "graphics" => Some(Self::Graphics),
            "grid" => Some(Self::Grid),
            "datasets" => Some(Self::Datasets),
            "parallel" => Some(Self::Parallel),
            "tools" => Some(Self::Tools),
            "compiler" => Some(Self::Compiler),
            _ => None,
        }
    }

    /// Returns the canonical R package name string.
    ///
    /// # Returns
    /// Static package identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Methods => "methods",
            Self::Stats => "stats",
            Self::Utils => "utils",
            Self::GrDevices => "grDevices",
            Self::Graphics => "graphics",
            Self::Grid => "grid",
            Self::Datasets => "datasets",
            Self::Parallel => "parallel",
            Self::Tools => "tools",
            Self::Compiler => "compiler",
        }
    }

    /// Returns the human-readable package title recorded in virtual `DESCRIPTION` metadata.
    ///
    /// # Returns
    /// Static title string.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Base => "The Rook Clean-Room R 4.6 Base Package",
            Self::Methods => "Formal S4 Methods and Classes",
            Self::Stats => "Clean-Room Statistical Functions and Linear Models",
            Self::Utils => "Clean-Room R Utility Functions",
            Self::GrDevices => "Clean-Room Graphics Devices and Color Support",
            Self::Graphics => "Clean-Room Base Graphics Primitives",
            Self::Grid => "Clean-Room Grid Viewport Graphics Layout",
            Self::Datasets => "Clean-Room Synthetic Statistical Datasets",
            Self::Parallel => "Clean-Room Parallel Computation and CMRG Streams",
            Self::Tools => "Tools for Package Development and File Paths",
            Self::Compiler => "Rook Register-Bytecode and SIMD Compiler Interface",
        }
    }

    /// Synthesizes the canonical Debian Control Format (`DESCRIPTION`) text for this package.
    ///
    /// # Returns
    /// Validated DCF `DESCRIPTION` content reporting `Version: 4.6.0`.
    #[must_use]
    pub fn description_dcf(self) -> String {
        let pkg = self.as_str();
        let title = self.title();
        let lazy = if matches!(self, Self::Datasets) {
            "\nLazyData: yes"
        } else {
            ""
        };
        format!(
            "Package: {pkg}\nVersion: 4.6.0\nPriority: base\nTitle: {title}\nAuthor: Rook Project Contributors\nMaintainer: Rook Core <core@rook-lang.org>\nDescription: {title}.\nLicense: Apache-2.0 WITH LLVM-exception\nEncoding: UTF-8{lazy}\n"
        )
    }

    /// Constructs the infallible [`PackageManifest`] for this bundled standard package.
    ///
    /// # Returns
    /// Populated [`PackageManifest`] reporting `Version: 4.6.0`.
    #[must_use]
    pub fn manifest(self) -> PackageManifest {
        let pkg = self.as_str().to_owned();
        let title = self.title().to_owned();
        let desc = format!("{title}.");
        let license = "Apache-2.0 WITH LLVM-exception".to_owned();
        let lazy_data = matches!(self, Self::Datasets);
        let raw_dcf = self.description_dcf();
        let mut raw_fields = BTreeMap::new();
        raw_fields.insert("Package".to_owned(), pkg.clone());
        raw_fields.insert("Version".to_owned(), "4.6.0".to_owned());
        raw_fields.insert("Priority".to_owned(), "base".to_owned());
        raw_fields.insert("Title".to_owned(), title.clone());
        raw_fields.insert("Author".to_owned(), "Rook Project Contributors".to_owned());
        raw_fields.insert(
            "Maintainer".to_owned(),
            "Rook Core <core@rook-lang.org>".to_owned(),
        );
        raw_fields.insert("Description".to_owned(), desc.clone());
        raw_fields.insert("License".to_owned(), license.clone());
        raw_fields.insert("Encoding".to_owned(), "UTF-8".to_owned());
        if lazy_data {
            raw_fields.insert("LazyData".to_owned(), "yes".to_owned());
        }
        PackageManifest {
            package: pkg,
            version: PackageVersion::r_current(),
            title,
            description: desc,
            license,
            depends: Vec::new(),
            imports: Vec::new(),
            suggests: Vec::new(),
            linking_to: Vec::new(),
            collate: Vec::new(),
            encoding: EncodingTag::Utf8,
            lazy_data,
            raw_fields,
            raw_dcf,
        }
    }

    /// Returns the virtual filesystem installation directory path (`"/rook/library/<pkg>"`).
    ///
    /// # Returns
    /// Virtual system library package path.
    #[must_use]
    pub fn virtual_lib_dir(self) -> String {
        format!("/rook/library/{}", self.as_str())
    }

    /// Returns all Rust `RVal::Builtin` symbol names natively exported by this package.
    ///
    /// # Returns
    /// Static slice of intrinsic builtin names.
    #[must_use]
    pub const fn intrinsic_exports(self) -> &'static [&'static str] {
        match self {
            Self::Base => all_base_builtin_names(),
            Self::Methods => METHODS_INTRINSICS,
            Self::Stats => STATS_INTRINSICS,
            Self::Utils => UTILS_INTRINSICS,
            Self::Parallel => PARALLEL_BUILTIN_NAMES,
            Self::GrDevices => GRDEVICES_BUILTIN_NAMES,
            Self::Graphics => GRAPHICS_PKG_BUILTIN_NAMES,
            Self::Grid => GRID_BUILTIN_NAMES,
            Self::Tools => TOOLS_INTRINSICS,
            Self::Datasets | Self::Compiler => &[],
        }
    }

    /// Returns the clean-room R 4.6 source code pre-compiled when hydrating this package.
    ///
    /// # Returns
    /// Static UTF-8 R source defining the package's R-level exported functions.
    #[must_use]
    pub const fn bundled_r_source(self) -> &'static str {
        match self {
            Self::Base
            | Self::Methods
            | Self::Stats
            | Self::GrDevices
            | Self::Graphics
            | Self::Grid
            | Self::Datasets => "",
            Self::Utils => UTILS_BUNDLED_R,
            Self::Parallel => PARALLEL_BUNDLED_R,
            Self::Tools => TOOLS_BUNDLED_R,
            Self::Compiler => COMPILER_BUNDLED_R,
        }
    }

    /// Returns the symbol names defined by [`Self::bundled_r_source`] or `datasets::`.
    ///
    /// # Returns
    /// Static slice of exported R closure or lazy-dataset symbol names.
    #[must_use]
    pub const fn bundled_extra_exports(self) -> &'static [&'static str] {
        match self {
            Self::Base
            | Self::Methods
            | Self::Stats
            | Self::GrDevices
            | Self::Graphics
            | Self::Grid => &[],
            Self::Utils => &["sessionInfo", "object.size"],
            Self::Datasets => DatasetKind::ALL_NAMES,
            Self::Parallel => &["clusterEvalQ"],
            Self::Tools => &["file_ext", "file_path_sans_ext", "toTitleCase"],
            Self::Compiler => &["cmpfun", "compile", "enableJIT"],
        }
    }
}

/// Intrinsic builtins exported by `methods::`.
const METHODS_INTRINSICS: &[&str] = &[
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
];

/// Intrinsic statistical, distribution, modeling, and optimization builtins in `stats::`.
const STATS_INTRINSICS: &[&str] = &[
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
    "dhyper",
    "phyper",
    "qhyper",
    "rhyper",
    "dnbinom",
    "pnbinom",
    "qnbinom",
    "rnbinom",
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
    "quantile",
    "IQR",
    "mad",
    "fivenum",
    "var",
    "sd",
    "cov",
    "cor",
    "cov2cor",
    "weighted.mean",
    "mahalanobis",
    "dist",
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
    "aggregate",
    "ave",
    "xtabs",
    "ftable",
];

/// Intrinsic I/O, inspection, and package metadata builtins exported by `utils::`.
const UTILS_INTRINSICS: &[&str] = &[
    "head",
    "tail",
    "str",
    "capture.output",
    "read.table",
    "read.csv",
    "read.csv2",
    "read.delim",
    "read.delim2",
    "write.table",
    "write.csv",
    "write.csv2",
    "count.fields",
    "combn",
    "adist",
    "packageVersion",
    "packageDescription",
    "data",
    "history",
    "savehistory",
    "loadhistory",
    "timestamp",
    "recover",
    "Rprof",
    "summaryRprof",
    "Rprofmem",
    "?",
    "help",
    "help.search",
    "apropos",
    "find",
    "example",
];

/// Intrinsic `.Rd` conversion builtins exported by `tools::`.
const TOOLS_INTRINSICS: &[&str] = &["Rd2txt", "Rd2HTML"];

/// Clean-room R helpers compiled into `utils::`.
const UTILS_BUNDLED_R: &str = r#"
sessionInfo <- function() {
    structure(
        list(
            R.version = R.version,
            platform = R.version$platform,
            locale = Sys.getlocale(),
            basePkgs = loadedNamespaces()
        ),
        class = "sessionInfo"
    )
}
object.size <- function(x) {
    structure(as.double(length(serialize(x, NULL))), class = "object_size")
}
"#;

/// Clean-room R NSE helper compiled into `parallel::`.
const PARALLEL_BUNDLED_R: &str = r"
clusterEvalQ <- function(cl = NULL, expr) {
    .rook_cluster_evalq(cl, substitute(expr))
}
";

/// Clean-room R path and title-case helpers compiled into `tools::`.
const TOOLS_BUNDLED_R: &str = r#"
file_ext <- function(x) {
    base <- basename(as.character(x))
    has_dot <- grepl("\\.[[:alnum:]]+$", base)
    ifelse(has_dot, sub("^.*\\.", "", base), "")
}
file_path_sans_ext <- function(x, compression = FALSE) {
    out <- as.character(x)
    if (isTRUE(compression)) {
        out <- sub("\\.(gz|bz2|xz)$", "", out)
    }
    sub("\\.[^.\\\\/]+$", "", out)
}
toTitleCase <- function(text) {
    vapply(as.character(text), function(s) {
        if (is.na(s) || !nzchar(s)) return(s)
        words <- strsplit(s, " ", fixed = TRUE)[[1L]]
        capped <- vapply(words, function(w) {
            if (!nzchar(w)) "" else paste0(toupper(substr(w, 1L, 1L)), substr(w, 2L, nchar(w)))
        }, "")
        paste(capped, collapse = " ")
    }, "", USE.NAMES = FALSE)
}
"#;

/// Clean-room R compiler helpers compiled into `compiler::`.
const COMPILER_BUNDLED_R: &str = r"
cmpfun <- function(f, options = NULL) {
    f
}
compile <- function(e, env = .GlobalEnv, options = NULL) {
    e
}
enableJIT <- function(level) {
    invisible(3L)
}
";
