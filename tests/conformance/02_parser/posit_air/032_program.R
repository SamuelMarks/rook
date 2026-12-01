# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/program.R
# RUN: %rook_fc1 --unparse %s





# Up to two lines between elements
1



# Up to two lines between elements

2



# Up to two lines between elements

fn <- function() {
    1


    # Up to one line between elements
    2
}


# Up to two lines between elements
# Currently failing but that doesn't seem too bad: It makes it so that a comment
# is required to stick to its node with at most one empty line.



1



# Up to two lines between elements.
# Currently failing but a trailing comment in the file does not matter too much.
# To change the behaviour of these last two examples we'd have to fully take
# over formatting of trivia in expression list


