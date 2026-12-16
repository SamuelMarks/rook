# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for R 4.3-4.6 Modern Language Extensions.

id = DOM14-R46-001
domain = 14
title = R 4.3-4.6 pipe extraction chains, null-coalescing, Tailcall, declare, sort_by, grepv, use, and @ dispatch
contract = Native forward pipes support R 4.3+ _$field, _[[i]], and _[i] extraction chains; %|% returns RHS iff LHS is NULL; Tailcall executes mutual and self recursion in O(1) stack space; declare() validates type/shape invariants; sort_by() and grepv() preserve R 4.4-4.6 semantics; and @ dispatches S4 slots and S7 properties.

case = pipe_extract_chain | list(inner = list(vals = c(10L, 20L, 30L))) |> _$inner |> _$vals |> _[[2L]] => [1] 20
case = null_coalesce_op | identical(c(NULL %|% 42L, 7L %|% stop("lazy")), c(42L, 7L)) => [1] TRUE
case = grepv_value_filter | identical(grepv("^ap", c("apple", "pear", "apricot")), c("apple", "apricot")) => [1] TRUE
case = sort_by_dataframe | identical(sort_by(data.frame(k = c(3L, 1L, 2L)), ~ k)$k, c(1L, 2L, 3L)) => [1] TRUE
