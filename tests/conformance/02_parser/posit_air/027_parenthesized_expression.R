# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/parenthesized_expression.R
# RUN: %rook_fc1 --unparse %s

(1)

# Parentheses always tightly hug
({ 1 + 1 })
(function() { 1 + 1 })

(fn(a, b, c))
(fn_call_that_is_really_long(with_really_long, arguments_like_this, and_this_one_too))

((1))

# All comments enclosed by the parenthesized expression node should belong to
# the `body` node inside the `()`. Note `comment5` here is not enclosed by the
# parenthesized expression node so it stays where it is.
( # comment1
  # comment2
  1 # comment3
  # comment4
) # comment5
