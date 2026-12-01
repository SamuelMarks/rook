# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 10.6: Core S4 (setClass, inheritance, new, slot/@, setGeneric, setMethod multiple dispatch).
# RUN: %rook run %s

# --- s4_setclass_inheritance_new_and_slot_access ---
setClass("Pt2D", slots = c(x = "numeric", y = "numeric"))
setClass("MassPt2D", contains = "Pt2D", slots = c(mass = "numeric"))
p <- new("MassPt2D", x = 3.0, y = 4.0, mass = 2.5)
print(c(isS4(p), is(p, "Pt2D"), slot(p, "x"), p@y, p@mass))
p@x <- 6.0
print(p@x)
print(tryCatch({ p@x <- "bad_type"; "OK" }, error = function(e) "S4_SLOT_TYPE_ERR"))
# CHECK: [1] 1.0 1.0 3.0 4.0 2.5
# CHECK-NEXT: [1] 6
# CHECK-NEXT: [1] "S4_SLOT_TYPE_ERR"

# --- s4_setgeneric_and_multiple_dispatch_signatures ---
setGeneric("interact", function(a, b) standardGeneric("interact"))
setMethod("interact", signature(a = "Pt2D", b = "numeric"), function(a, b) (a@x + a@y) * b)
setMethod("interact", signature(a = "MassPt2D", b = "MassPt2D"), function(a, b) a@mass * b@mass + a@x * b@x)
p1 <- new("Pt2D", x = 2.0, y = 5.0)
mp1 <- new("MassPt2D", x = 2.0, y = 5.0, mass = 3.0)
mp2 <- new("MassPt2D", x = 4.0, y = 1.0, mass = 10.0)
print(interact(p1, 3.0))
print(interact(mp1, 3.0))
print(interact(mp1, mp2))
# CHECK-NEXT: [1] "interact"
# CHECK-NEXT: [1] 21
# CHECK-NEXT: [1] 21
# CHECK-NEXT: [1] 38
