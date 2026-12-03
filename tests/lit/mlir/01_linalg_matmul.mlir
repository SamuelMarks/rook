# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-mlir %s
#
# Domain 12.5a: Verifies `RIR` rank-2 unclassed `f64` matrix multiplication lowers to upstream
# `linalg.matmul` over `memref<?x?xf64>` descriptors.

# CHECK-LABEL: func.func @dense_gemm(%m1: memref<?x?xf64>, %m2: memref<?x?xf64>) -> memref<?x?xf64>
# CHECK: %m3 = linalg.matmul ins(%m1, %m2 : memref<?x?xf64>, memref<?x?xf64>) -> memref<?x?xf64>
# CHECK: func.return %m3

rir.module {
  rir.func #fn1 "dense_gemm" -> !rir.vec_box<f64, rank(2), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
  ^bb1(%v1 : !rir.vec_box<f64, rank(2), borrowed, no_na=true, obj=false, attrs=false>, %v2 : !rir.vec_box<f64, rank(2), borrowed, no_na=true, obj=false, attrs=false>):
    %v3 : !rir.vec_box<f64, rank(2), unique, no_na=true, obj=false, attrs=false> = rir.matmul %v1, %v2
    rir.return %v3
  }
}
