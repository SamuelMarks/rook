# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: test/highlight/constant.R
# RUN: %rook_fc1 --unparse %s

NULL
# ^ @constant.builtin
Inf
# ^ @constant.builtin
-Inf
# ^ @constant.builtin
NaN
# ^ @constant.builtin
NA
#^ @constant.builtin
NA_real_
# ^ @constant.builtin
NA_integer_
# ^ @constant.builtin
NA_character_
# ^ @constant.builtin
NA_complex_
# ^ @constant.builtin
...
# ^ @constant.builtin
..1
# ^ @constant.builtin

TRUE
# ^ @boolean
FALSE
# ^ @boolean
