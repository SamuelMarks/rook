# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/directives/biome-ignore-not.R
# RUN: %rook_fc1 --unparse %s

# Biome's own suppression comments are not supported in R files.
# Air uses `# fmt: skip` instead.

# biome-ignore format: not supported
1+1

1+1 # biome-ignore format: not supported
