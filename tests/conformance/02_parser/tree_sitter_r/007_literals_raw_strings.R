# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: literals.txt :: Raw Strings
# RUN: %rook_fc1 --unparse %s

r"(raw string)"
R"{another raw string}"
R"--[yet another ]- raw string]--"

r"(")"
r"("")"
r"(')"
r"('')"

r"-(-)-"
r"-()-)-"
r"--()-")--"

r"( () )"
r"(())"
r"( ())"
r"(() )"
r"-())-"
r"-(())-)-"

r"(raw
string
)"

# Empty strings with no `string_content` node
r"()"
r'()'
R"{}"
r"--[]--"

# Leading whitespace and newlines after open
r"(  hello)"
r"(\nhello)"
r"(
hello
)"
f(r"(\nhello\n)")
f(r"(
hello
)")

# Single quoted raw strings
r'(a)'
r'(')'
r'(")'

r()
