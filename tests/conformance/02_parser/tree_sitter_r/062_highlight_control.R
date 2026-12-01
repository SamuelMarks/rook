# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: test/highlight/control.R
# RUN: %rook_fc1 --unparse %s

for (i in 1:5) {
# ^ repeat
#      ^ keyword
  next
  # ^ @keyword

  break
  # ^ @keyword
}

while (a > b) {
# ^ repeat
}

repeat {
# ^ repeat
}

if (a > b) {
# <- conditional
} else if (b > c) {
# ^ conditional
#      ^ conditional
} else {
# ^ conditional
}

function(return = 1) {
         # ^ @variable.parameter
}

function() {
  return()
  # ^ @keyword
}

function() {
  return
  # ^ @variable
}
