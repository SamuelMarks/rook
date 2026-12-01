# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/value/string_value.R
# RUN: %rook_fc1 --unparse %s

"hi there!"
"\""
'hi there!'
'\''
"'"
"multiline
string"
r"("some raw string
business")"
r"|some raw string|"
r"-|some raw string|-"

# ------------------------------------------------------------------------
# Comments

# comment
"hi"

"hi" # comment

"hi"
# comment

" # not-a-comment
hi"

"hi # not-a-comment
"
