# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 21: DESCRIPTION, NAMESPACE, loadNamespace, library, R 4.5+ use(), and Sealed Namespace Invariants.
# RUN: %rook run %s

# 1. Build and install a clean-room source package into a temporary library path
lib_root <- tempfile("rook_dom21_lib_")
pkg_src <- file.path(lib_root, "demopkg")
dir.create(file.path(pkg_src, "R"), recursive = TRUE)
writeLines(c(
  "Package: demopkg",
  "Version: 1.2.0",
  "Title: Clean-Room Domain 21 Package",
  "Description: Verifies lexical namespace sealing and R 4.5+ use().",
  "License: Apache-2.0"
), file.path(pkg_src, "DESCRIPTION"))
writeLines(c(
  "export(exported_double)",
  "export(exported_triple)"
), file.path(pkg_src, "NAMESPACE"))
writeLines(c(
  "internal_scale <- function(x, k) x * k",
  "exported_double <- function(x) internal_scale(x, 2L)",
  "exported_triple <- function(x) internal_scale(x, 3L)"
), file.path(pkg_src, "R", "ops.R"))

.libPaths(lib_root)
ns <- loadNamespace("demopkg")
sealed_err <- tryCatch({
  assign("hack", 1L, envir = ns)
  FALSE
}, error = function(e) TRUE)

use("demopkg", include.only = "exported_double")
has_double <- exists("exported_double")
no_triple_yet <- !exists("exported_triple")
detach("package:demopkg")
library(demopkg)
both_now <- exists("exported_triple") && exported_triple(7L) == 21L

print(
  isNamespaceLoaded("demopkg") &&
    sealed_err &&
    has_double &&
    exported_double(9L) == 18L &&
    no_triple_yet &&
    both_now &&
    identical(as.character(packageVersion("demopkg")), "1.2.0")
)
# CHECK: [1] TRUE
