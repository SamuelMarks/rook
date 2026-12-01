# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/directives/skip-file-not.R
# RUN: %rook_fc1 --unparse %s

# foo

NULL

# fmt: skip file

1+1



# bar



2



#foo
