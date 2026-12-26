// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Bundled R 4.6 `.Rd` reference catalog and VFS `man/*.Rd` topic resolver.

use super::{RdDocument, RdNode, parse_rd_document};
use crate::std_packages::StdPackageKind;
use rook_core::{RDouble, RInteger};
use rook_eval_core::builtins::all_base_builtin_names;
use rook_eval_core::value::{
    AtomicStorage, ClosureVal, EvalOutput, FlowResult, FormalSpec, RVal, rt_err,
};
use rook_eval_core::vm::Vm;
use std::path::Path;
use std::rc::Rc;

/// Bundled clean-room `(package, raw_rd_source)` catalog entry.
pub struct BundledRdEntry {
    /// Owning standard package name.
    pub package: &'static str,
    /// Clean-room `.Rd` source text.
    pub rd_source: &'static str,
}

/// Clean-room `.Rd` reference pages bundled for R 4.6 standard packages.
const BUNDLED_STD_RD_CATALOG: &[BundledRdEntry] = &[
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{sum}
\alias{sum}
\title{Sum of Vector Elements}
\description{Computes the arithmetic sum of all values present in its input arguments.}
\usage{sum(..., na.rm = FALSE)}
\arguments{
  \item{...}{numeric, integer, complex, or logical vectors.}
  \item{na.rm}{logical scalar; should missing values (\code{NA} and \code{NaN}) be omitted?}
}
\value{Scalar integer or double sum (promoting integer overflow cleanly to double).}
\seealso{\code{\link{mean}}, \code{\link{prod}}}
\examples{
x <- sum(1L:5L)
y <- sum(c(10, NA), na.rm = TRUE)
\dontrun{
stop('skipped_dontrun_in_sum')
}
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{mean}
\alias{mean}
\title{Arithmetic Mean}
\description{Generic function computing the (optionally trimmed) arithmetic mean.}
\usage{mean(x, trim = 0, na.rm = FALSE, ...)}
\arguments{
  \item{x}{numeric, logical, complex, or Date/POSIXt vector.}
  \item{trim}{fraction (0 to 0.5) of observations trimmed from each end.}
  \item{na.rm}{logical evaluating whether \code{NA} elements are stripped prior to averaging.}
}
\value{Arithmetic mean of \code{x}.}
\seealso{\code{\link{sum}}, \code{\link[stats]{median}}}
\examples{
m <- mean(c(2, 4, 6, 8))
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{seq}
\alias{seq}
\alias{seq.int}
\title{Sequence Generation}
\description{Generates regular arithmetic sequences backed by O(1) compact ranges when unit-strided.}
\usage{seq(from = 1, to = 1, by = ((to - from)/(length.out - 1)), length.out = NULL)}
\arguments{
  \item{from}{starting value of the sequence.}
  \item{to}{end (maximal) value of the sequence.}
  \item{by}{step increment of the sequence.}
  \item{length.out}{desired non-negative sequence length.}
}
\value{Numeric or integer vector.}
\examples{
s <- seq(1L, 9L, by = 2L)
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{Tailcall}
\alias{Tailcall}
\title{R 4.4+ Explicit Tail-Call Trampoline}
\description{Invokes \code{FUN} in constant O(1) call-stack space via rook's tail-call trampoline.}
\usage{Tailcall(FUN, ...)}
\arguments{
  \item{FUN}{callable function or symbol.}
  \item{...}{forwarded arguments to \code{FUN}.}
}
\value{Result returned by the terminal tail call.}
\examples{
countdown <- function(n, acc = 0L) if (n <= 0L) acc else Tailcall(countdown, n - 1L, acc + n)
countdown(10L)
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{declare}
\alias{declare}
\title{R 4.4-4.6 Compiler Type and Shape Declarations}
\description{Communicates static type, shape, and \code{no_na} invariants to the rook optimizer.}
\usage{declare(...)}
\arguments{
  \item{...}{type or shape declaration clauses such as \code{type(x = double(n))}.}
}
\value{Invisible \code{NULL}.}
\examples{
fast_scale <- function(x) { declare(type(x = double(NA))); x * 2.0 }
fast_scale(c(1.5, 2.5))
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{use}
\alias{use}
\title{R 4.5+ Granular Package Attachment}
\description{Attaches a package (or explicit \code{include.only} symbol subset) cleanly onto the search path.}
\usage{use(package, include.only)}
\arguments{
  \item{package}{character scalar naming the package to attach.}
  \item{include.only}{optional character vector restricting attached exports.}
}
\value{Invisible \code{TRUE}.}
\examples{
use('stats', c('rnorm', 'qnorm'))
}",
    },
    BundledRdEntry {
        package: "stats",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{rnorm}
\alias{rnorm}
\alias{dnorm}
\alias{pnorm}
\alias{qnorm}
\title{The Normal Distribution}
\description{Density, cumulative distribution, quantile function, and random variate generation for the Gaussian distribution.}
\usage{rnorm(n, mean = 0, sd = 1)}
\arguments{
  \item{n}{number of observations.}
  \item{mean}{vector of means.}
  \item{sd}{vector of standard deviations.}
}
\details{Uses rook's deterministic Mersenne-Twister + Inversion normal generator by default.}
\value{Numeric vector of length \code{n}.}
\seealso{\code{\link{lm}}, \code{\link{glm}}}
\examples{
set.seed(42L)
draws <- rnorm(4L, mean = 10, sd = 2)
}",
    },
    BundledRdEntry {
        package: "stats",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{lm}
\alias{lm}
\title{Fitting Linear Models}
\description{Fits linear regression models via QR decomposition overWilkinson-Rogers formulas.}
\usage{lm(formula, data, subset, weights)}
\arguments{
  \item{formula}{symbolic model description of class \code{formula}.}
  \item{data}{optional \code{data.frame} supplying model variables.}
  \item{subset}{optional row subset vector.}
  \item{weights}{optional non-negative observation weights.}
}
\value{An object of S3 class \code{lm}.}
\examples{
df <- data.frame(x = c(1, 2, 3, 4), y = c(3, 5, 7, 9))
fit <- lm(y ~ x, data = df)
}",
    },
    BundledRdEntry {
        package: "utils",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{help}
\alias{help}
\alias{?}
\alias{help.search}
\alias{example}
\title{Documentation and Example Execution}
\description{Queries clean-room \code{.Rd} reference pages and executes documented \code{\\examples} blocks.}
\usage{help(topic, package = NULL, help_type = 'text')}
\arguments{
  \item{topic}{symbol or character string naming the help topic.}
  \item{package}{optional character string restricting lookup to a single package.}
  \item{help_type}{output format: \code{'text'} or \code{'html'}.}
}
\value{Invisible character topic descriptor of class \code{help_files_with_topic}.}
\examples{
h <- help('sum', package = 'base')
}",
    },
    BundledRdEntry {
        package: "datasets",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{penguins}
\alias{penguins}
\title{Palmer Archipelago Antarctic Penguins (Clean-Room R 4.5+ Schema)}
\description{Clean-room 3-species Antarctic penguin morphometric tablebundled with rook.}
\usage{penguins}
\value{A \code{data.frame} with 36 rows and 8 variables.}
\examples{
nrow(penguins)
}",
    },
    BundledRdEntry {
        package: "tools",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{Rd2txt}
\alias{Rd2txt}
\alias{Rd2HTML}
\title{Convert .Rd Documentation to Plain Text or HTML5}
\description{Parses an \code{.Rd} file or string into an \code{RdDocument} AST and renders terminal text or standalone HTML5.}
\usage{Rd2txt(Rd, out = '', package = '')}
\arguments{
  \item{Rd}{path to an \code{.Rd} file or raw \code{.Rd} markup string.}
  \item{out}{destination file path or \code{''} for standard output.}
  \item{package}{optional package header label.}
}
\value{Invisible rendered character scalar.}
\examples{
txt <- tools::Rd2txt('\\name{demo}\\title{Demo}\\description{Hi}')
}",
    },
];

/// Collects all `(package_name, RdDocument)` entries from bundled and VFS `man/*.Rd` catalogs.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Deterministic vector of `(package_name, RdDocument)` pairs.
#[must_use]
pub fn collect_all_rd_documents(vm: &Vm) -> Vec<(String, RdDocument)> {
    let mut docs: Vec<(String, RdDocument)> = BUNDLED_STD_RD_CATALOG
        .iter()
        .filter_map(|entry| {
            parse_rd_document(entry.package, entry.rd_source)
                .ok()
                .map(|parsed| (entry.package.to_owned(), parsed))
        })
        .collect();
    for lib_dir in &vm.namespaces.lib_paths {
        for (pkg_name, is_dir) in vm.io_host.vfs.list_dir(lib_dir) {
            if !is_dir {
                continue;
            }
            let man_dir = format!("{lib_dir}/{pkg_name}/man");
            for (file_name, file_is_dir) in vm.io_host.vfs.list_dir(&man_dir) {
                if !file_is_dir
                    && Path::new(&file_name)
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("Rd"))
                {
                    let full_path = vm
                        .io_host
                        .vfs
                        .resolve_path(&format!("{man_dir}/{file_name}"));
                    if let Some(doc) =
                        vm.io_host
                            .vfs
                            .read_file(&full_path)
                            .ok()
                            .and_then(|raw_bytes| {
                                parse_rd_document(&file_name, &String::from_utf8_lossy(&raw_bytes))
                                    .ok()
                            })
                    {
                        docs.push((pkg_name.clone(), doc));
                    }
                }
            }
        }
    }
    docs
}

/// Looks up or synthesizes `(owning_package, RdDocument)` for `topic`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `topic` - Requested symbol, alias, or package topic name.
/// * `pkg_filter` - Optional package restriction (`Some("stats")`).
///
/// # Returns
/// `Some((package_name, RdDocument))` when found in `.Rd` catalogs or standard package exports.
#[must_use]
pub fn resolve_rd_topic(
    vm: &Vm,
    topic: &str,
    pkg_filter: Option<&str>,
) -> Option<(String, RdDocument)> {
    for (pkg, doc) in collect_all_rd_documents(vm) {
        if pkg_filter.is_none_or(|want| want == pkg)
            && (doc.name == topic || doc.aliases.iter().any(|a| a == topic))
        {
            return Some((pkg, doc));
        }
    }

    for std_pkg in StdPackageKind::ALL {
        let pkg_str = std_pkg.as_str();
        if pkg_filter.is_some_and(|want| want != pkg_str) {
            continue;
        }
        let exported = if std_pkg == StdPackageKind::Base {
            all_base_builtin_names().contains(&topic)
        } else {
            std_pkg.intrinsic_exports().contains(&topic)
                || std_pkg.bundled_extra_exports().contains(&topic)
        };
        if exported {
            return Some((
                pkg_str.to_owned(),
                RdDocument {
                    name: topic.to_owned(),
                    aliases: vec![topic.to_owned()],
                    title: format!("R 4.6 '{topic}' in package '{pkg_str}'"),
                    description: vec![RdNode::Text(format!(
                        "Clean-room rook implementation of '{pkg_str}::{topic}'."
                    ))],
                    usage: vec![RdNode::Text(format!("{topic}(...)"))],
                    arguments: Vec::new(),
                    details: Vec::new(),
                    value: Vec::new(),
                    seealso: Vec::new(),
                    examples: Vec::new(),
                },
            ));
        }
    }
    None
}

/// Returns default formal parameter lists for known `RVal::Builtin` primitives to power `args(fn)`.
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// Vector of [`FormalSpec`] descriptors.
#[must_use]
fn builtin_formal_params(name: &str) -> Vec<FormalSpec> {
    let mk_req = |n: &str| FormalSpec {
        name: n.to_owned(),
        default_expr: None,
        is_dots: n == "...",
    };
    let mk_opt = |n: &str, def: RVal| FormalSpec {
        name: n.to_owned(),
        default_expr: Some(def),
        is_dots: false,
    };
    match name {
        "sum" | "prod" | "min" | "max" | "range" => {
            vec![mk_req("..."), mk_opt("na.rm", RVal::scalar_bool(false))]
        }
        "mean" => vec![
            mk_req("x"),
            mk_opt("trim", RVal::scalar_dbl(RDouble::from_f64(0.0))),
            mk_opt("na.rm", RVal::scalar_bool(false)),
            mk_req("..."),
        ],
        "seq" | "seq.int" => {
            let one = RInteger::from_finite_i32(1).unwrap_or(RInteger::ZERO);
            vec![
                mk_opt("from", RVal::scalar_int(one)),
                mk_opt("to", RVal::scalar_int(one)),
                mk_opt("by", RVal::Null),
                mk_opt("length.out", RVal::Null),
                mk_opt("along.with", RVal::Null),
            ]
        }
        "rnorm" => vec![
            mk_req("n"),
            mk_opt("mean", RVal::scalar_dbl(RDouble::from_f64(0.0))),
            mk_opt("sd", RVal::scalar_dbl(RDouble::from_f64(1.0))),
        ],
        "help" => vec![
            mk_req("topic"),
            mk_opt("package", RVal::Null),
            mk_opt("help_type", RVal::scalar_str("text")),
        ],
        "example" => vec![
            mk_req("topic"),
            mk_opt("package", RVal::Null),
            mk_opt("run.dontrun", RVal::scalar_bool(false)),
        ],
        _ => vec![mk_req("...")],
    }
}

/// Evaluates `args(name)` returning a header-only `Closure` (`body == NULL`) or `NULL`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller lexical environment id.
///
/// # Returns
/// Header-only [`RVal::Closure`] or [`RVal::Null`].
///
/// # Errors
/// Propagates missing `name` argument errors.
pub(super) fn eval_args_fn(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let Some(raw) =
        Vm::arg_by_tag_or_pos(args, "name", 0).filter(|v| !matches!(v, RVal::MissingArg))
    else {
        return Err(rt_err("argument 'name' is missing in args()").into());
    };
    let resolved = if let RVal::Atomic(vb) = raw
        && let AtomicStorage::Character(chrs) = &vb.storage
        && let Some(Some(fname)) = chrs.first()
    {
        vm.lookup_var(env_id, fname, true).unwrap_or(RVal::Null)
    } else {
        raw.clone()
    };

    let out = if let RVal::Closure(cl) = resolved {
        let cid = vm.fresh_id();
        RVal::Closure(Rc::new(ClosureVal::new(
            cid,
            cl.params.clone(),
            RVal::Null,
            cl.env_id,
            vm.base_guard_epoch,
        )))
    } else if let RVal::Builtin(bname) = resolved {
        let cid = vm.fresh_id();
        RVal::Closure(Rc::new(ClosureVal::new(
            cid,
            builtin_formal_params(&bname),
            RVal::Null,
            Vm::BASE_ENV,
            vm.base_guard_epoch,
        )))
    } else {
        RVal::Null
    };
    Ok(EvalOutput::vis(out))
}
