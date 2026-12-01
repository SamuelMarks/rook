# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-tokens %s
# Domain 01.4: Standard string escapes, octal/hex/Unicode escapes, and R 4.0+ balanced raw strings.

'single'; "double"
"\101\x42\u0043\u{44}\U0001F600\U{45}\a\v\ "
r"(raw-paren)"
R"---[a]b]---"
r'{braced}'

# CHECK: STR("single")
# CHECK-NEXT: SEMI
# CHECK-NEXT: STR("double")
# CHECK-NEXT: NEWLINE
# CHECK-NEXT: STR("ABCD😀E\u{7}\u{b} ")
# CHECK-NEXT: NEWLINE
# CHECK-NEXT: STR("raw-paren")
# CHECK-NEXT: NEWLINE
# CHECK-NEXT: STR("a]b")
# CHECK-NEXT: NEWLINE
# CHECK-NEXT: STR("braced")
# CHECK-NEXT: NEWLINE
# CHECK-NEXT: EOF
