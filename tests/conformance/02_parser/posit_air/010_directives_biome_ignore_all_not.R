# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/directives/biome-ignore-all-not.R
# RUN: %rook_fc1 --unparse %s

# biome-ignore-all format: not supported

# Biome's own suppression comments are not supported in R files.
# Air uses `# fmt: skip file` instead.

1+1
