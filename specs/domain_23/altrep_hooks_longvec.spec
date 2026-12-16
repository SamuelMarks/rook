# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for ALTREP, Active/Locked Bindings, WeakRefs, srcref, and Long Vectors.

id = DOM23-ALTREP-001
domain = 23
title = Custom AltRepBacking, makeActiveBinding, lockEnvironment/lockBinding, WeakRef + reg.finalizer, srcref, and 64-bit long vectors
contract = Custom ALTREP vectors support O(1) constant/slice/deferred views with transparent COW materialization on mutation; active and locked bindings enforce environment invariants; WeakRef and reg.finalizer run on GC sweeps; and 64-bit > 2^31 compact ranges index without materialization.

case = altrep_constant_sum | { v <- .rook_constant_rep(2.5, 1000L); .rook_is_altrep(v) && sum(v) == 2500.0 } => [1] TRUE
case = active_and_locked_binding | { e <- new.env(); k <- 0L; makeActiveBinding("a", function(v) { if (missing(v)) k <<- k + 1L else k <<- v; k }, e); e$a + e$a } => [1] 3
case = long_vector_compact_len | length(seq_len(3000000000)) == 3000000000 => [1] TRUE
