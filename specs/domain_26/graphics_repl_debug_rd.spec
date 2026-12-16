# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Vector/Raster Graphics, REPL, Debugger, Profiler, LSP, and .Rd Help.

id = DOM26-TOOLS-001
domain = 26
title = Deterministic SVG/PDF/PNG graphics devices, REPL continuation, browser/traceback, Rprof, LSP, and .Rd help/example
contract = Headless svg(), pdf(), and png() devices render deterministic vector and raster plots from the Base/grid display list; traceback/browser/trace/Rprof support interactive diagnosis and stack sampling; and .Rd ?/help()/example()/Rd2HTML execute and render clean-room documentation.

case = rd_help_and_example | { h <- help("sum", package = "base"); ex <- example("mean", give.lines = TRUE); inherits(h, "help_files_with_topic") && length(ex) >= 1L } => [1] TRUE
case = rd2html_doctype | grepl("<!DOCTYPE html>", tools::Rd2HTML("\\name{t}\\title{T}\\description{D}", out = "")) => [1] TRUE
