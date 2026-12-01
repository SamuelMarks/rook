# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 08.4: Call-stack introspection (sys.frame, sys.nframe, sys.call, sys.function, sys.parent, parent.frame).
# RUN: %rook run %s

# --- sys_nframe_sys_frame_sys_call_sys_function_sys_parent_parent_frame ---
level2 <- function(tag) {
  caller_val <- eval(quote(frame1_secret), parent.frame())
  same_fn <- identical(sys.function(0L), level2)
  call_head <- as.character(sys.call(0L)[[1L]])
  parent_delta <- sys.nframe() - sys.parent(1L)
  frame_var <- get("frame1_secret", envir = sys.frame(sys.parent(1L)))
  list(caller_val = caller_val, same_fn = same_fn, call_head = call_head, parent_delta = parent_delta, frame_var = frame_var)
}
level1 <- function() {
  frame1_secret <- 314L
  level2("probe")
}
info <- level1()
print(c(info$caller_val, info$frame_var, info$parent_delta))
print(c(info$same_fn, info$call_head == "level2"))
# CHECK: [1] 314 314   1
# CHECK-NEXT: [1] TRUE TRUE
