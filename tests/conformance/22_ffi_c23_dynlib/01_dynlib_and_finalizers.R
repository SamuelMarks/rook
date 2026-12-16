# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 22: Zero-Copy rook_ext.h FFI Handle Safety, External-Pointer Finalizers, and DynLibPort.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. `DynLibPort` registry introspection (`getLoadedDLLs`, `is.loaded`) and `dyn.load` error discipline
dlls <- getLoadedDLLs()
load_missing_failed <- tryCatch({
  dyn.load("/nonexistent_cleanroom_ext_xyz.so")
  FALSE
}, error = function(e) TRUE)
print(is.list(dlls) && !is.loaded("nonexistent_sym_xyz") && load_missing_failed)
# CHECK: [1] TRUE

# 2. Weak references and deterministic `reg.finalizer` cleanup on `gc()` sweep
fin_log <- integer(0L)
on_fin <- function(e) {
  fin_log <<- c(fin_log, 77L)
}
make_ephemeral_wref <- function() {
  ephemeral <- new.env(parent = emptyenv())
  reg.finalizer(ephemeral, on_fin)
  .rook_make_weakref(ephemeral, "payload")
}
holder <- make_ephemeral_wref()
invisible(gc())
print(identical(fin_log, 77L) && is.null(.rook_weakref_key(holder)))
# CHECK-NEXT: [1] TRUE
