# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Data Frames and Relational Algebra.

id = DOM16-DF-001
domain = 16
title = COW data.frame compact row.names, subsetting, split/tapply/aggregate/table, merge joins, and cut/findInterval
contract = Automatic 1:n data.frame row.names use O(1) compact c(NA_integer_, -n) storage; single/double bracket and $ subsetting/subassignment preserve column types and COW sharing; and merge, aggregate, table, cut, and findInterval match R 4.6 relational semantics.

case = compact_rownames_info | .row_names_info(data.frame(x = 1L:5L), type = 1L) => [1] -5
case = hash_merge_inner | nrow(merge(data.frame(id = c(1L, 2L, 3L), a = 10L:12L), data.frame(id = c(2L, 3L, 4L), b = 20L:22L), by = "id")) => [1] 2
case = find_interval_bins | identical(findInterval(c(0.5, 1.5, 3.0), c(1.0, 2.0, 3.0)), c(0L, 1L, 3L)) => [1] TRUE
