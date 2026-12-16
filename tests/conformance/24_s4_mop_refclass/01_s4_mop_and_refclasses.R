# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 24: Complete S4 Meta-Object Protocol (ClassUnions, Validity, initialize, setAs, callNextMethod, Group Generics, ReferenceClasses).
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. `setClassUnion`, `setValidity`, `initialize`, `setAs`/`as()`, and `callNextMethod`
setClassUnion("NumOrNull", c("numeric", "NULL"))
setClass("BaseMetric", slots = c(val = "numeric", note = "NumOrNull"))
setValidity("BaseMetric", function(object) {
  if (length(object@val) == 1L && is.finite(object@val)) TRUE else "val must be finite scalar"
})
setClass("ScaledMetric", contains = "BaseMetric", slots = c(scale = "numeric"))
invisible(setGeneric("computeScore", function(x) standardGeneric("computeScore")))
setMethod("computeScore", "BaseMetric", function(x) x@val)
setMethod("computeScore", "ScaledMetric", function(x) callNextMethod() * x@scale)
setAs("ScaledMetric", "numeric", function(from) computeScore(from))

sm <- new("ScaledMetric", val = 6.0, note = NULL, scale = 3.5)
invalid_rejected <- tryCatch({ new("BaseMetric", val = Inf, note = NULL); FALSE }, error = function(e) TRUE)
print(as(sm, "numeric") == 21.0 && invalid_rejected)
# CHECK: [1] TRUE

# 2. S4 `Ops` group generic, `setOldClass`, and mutable `setRefClass`
setMethod("Ops", c("BaseMetric", "BaseMetric"), function(e1, e2) {
  new("BaseMetric", val = callGeneric(e1@val, e2@val), note = NULL)
})
m_sum <- new("BaseMetric", val = 10.0, note = NULL) + new("BaseMetric", val = 32.0, note = NULL)

setOldClass("custom_s3_tag")
invisible(setGeneric("tagLabel", function(x) standardGeneric("tagLabel")))
setMethod("tagLabel", "custom_s3_tag", function(x) "matched_old_class")

Wallet <- setRefClass(
  "Wallet",
  fields = list(balance = "numeric"),
  methods = list(
    deposit = function(amount) {
      balance <<- balance + amount
      balance
    }
  )
)
w1 <- Wallet$new(balance = 100.0)
w2 <- w1$copy()
invisible(w1$deposit(50.0))
print(
  m_sum@val == 42.0 &&
    identical(tagLabel(structure(list(), class = "custom_s3_tag")), "matched_old_class") &&
    w1$balance == 150.0 &&
    w2$balance == 100.0
)
# CHECK-NEXT: [1] TRUE
