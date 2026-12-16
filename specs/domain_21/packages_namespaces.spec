# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Packages, Namespaces, Sealed Exports, and R 4.5+ use().

id = DOM21-PKG-001
domain = 21
title = DESCRIPTION, NAMESPACE, loadNamespace, library, R 4.5+ use(), sealed namespace invariants, and .rookpkg archives
contract = Package namespaces separate lexical PkgNamespaceEnv -> PkgImportsEnv -> BaseNamespaceEnv chains from dynamic search() attachments; sealed namespaces reject runtime binding mutation with E1404; and R 4.5+ use(pkg, include.only) attaches selected exports cleanly.

case = std_namespace_loaded | isNamespaceLoaded("stats") && "rnorm" %in% getNamespaceExports("stats") => [1] TRUE
case = r45_use_granular | { use("tools", c("file_ext")); identical(file_ext("demo.R"), "R") } => [1] TRUE
case = datasets_penguins_rows | nrow(datasets::penguins) >= 30L && ncol(datasets::penguins) == 8L => [1] TRUE
