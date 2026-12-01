# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM09-CTRL-001)

id = DOM09-CTRL-001
domain = 9
title = Conditional guards, for-loop sequence snapshots, and switch fallthrough
contract = if rejects NA and length != 1 conditions, for snapshots its iterable and returns invisible(NULL), and switch supports empty character fallthrough arms.

case = if_untaken_invisible_null | identical(withVisible(if (FALSE) 10L), list(value = NULL, visible = FALSE)) => [1] TRUE
case = if_na_err | identical(tryCatch({ if (NA) 1L; "OK" }, error = function(e) "ERR"), "ERR") => [1] TRUE
case = if_len2_err | identical(tryCatch({ if (c(TRUE, FALSE)) 1L; "OK" }, error = function(e) "ERR"), "ERR") => [1] TRUE
case = for_snapshot | identical({ s <- 1L:3L; out <- 0L; for (v in s) { s <- 99L; out <- out + v }; out }, 6L) => [1] TRUE
case = switch_fallthrough | identical(switch("a", a = , b = 42L, 99L), 42L) => [1] TRUE
