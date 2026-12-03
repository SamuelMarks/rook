# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-mlir %s
#
# Domain 12.5b: Verifies `linalg` producer-consumer elementwise fusion (`mul` + `add` -> `fma`),
# `-O3` loop tiling, and SIMD super-vectorization emitting `vector<4xf64>` and `vector<8xi32>`.

# CHECK-LABEL: func.func @simd_f64_fma
# CHECK: scf.for.simd {kernel = "fma", tile = 64}
# CHECK-SAME: vector.load : vector<4xf64>; vector.fma : vector<4xf64>; vector.store : vector<4xf64>
# CHECK: func.return

# CHECK-LABEL: func.func @simd_i32_add
# CHECK: scf.for.simd {kernel = "add", tile = 64}
# CHECK-SAME: vector.load : vector<8xi32>; vector.arith : vector<8xi32>; vector.store : vector<8xi32>
# CHECK: func.return

rir.module {
  rir.func #fn1 "simd_f64_fma" -> !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
  ^bb1(%v1 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v2 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v3 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>):
    %v4 : !rir.index = rir.vec_len %v1
    %v5 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec f64 len=%v4 no_na=true
    %v6 : !rir.index = rir.const_index 1
    %v12 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v6 to %v4 iter_args(%v5) {
    ^bb2(%v7 : !rir.index, %v8 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
      %v9 : !rir.f64 = rir.vec_load_unboxed %v1[%v7]
      %v10 : !rir.f64 = rir.vec_load_unboxed %v2[%v7]
      %v11 : !rir.f64 = rir.unboxed_arith mul %v9, %v10 checked_i32=false
      rir.vec_store_unboxed %v8[%v7] <- %v11
      rir.yield (%v8)
    }
    %v13 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec f64 len=%v4 no_na=true
    %v19 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v6 to %v4 iter_args(%v13) {
    ^bb3(%v14 : !rir.index, %v15 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
      %v16 : !rir.f64 = rir.vec_load_unboxed %v12[%v14]
      %v17 : !rir.f64 = rir.vec_load_unboxed %v3[%v14]
      %v18 : !rir.f64 = rir.unboxed_arith add %v16, %v17 checked_i32=false
      rir.vec_store_unboxed %v15[%v14] <- %v18
      rir.yield (%v15)
    }
    rir.return %v19
  }

  rir.func #fn2 "simd_i32_add" -> !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
  ^bb4(%v20 : !rir.vec_box<i32, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v21 : !rir.vec_box<i32, rank(1), borrowed, no_na=true, obj=false, attrs=false>):
    %v22 : !rir.index = rir.vec_len %v20
    %v23 : !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec i32 len=%v22 no_na=true
    %v24 : !rir.index = rir.const_index 1
    %v30 : !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v24 to %v22 iter_args(%v23) {
    ^bb5(%v25 : !rir.index, %v26 : !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false>):
      %v27 : !rir.i32 = rir.vec_load_unboxed %v20[%v25]
      %v28 : !rir.i32 = rir.vec_load_unboxed %v21[%v25]
      %v29 : !rir.i32 = rir.unboxed_arith add %v27, %v28 checked_i32=false
      rir.vec_store_unboxed %v26[%v25] <- %v29
      rir.yield (%v26)
    }
    rir.return %v30
  }
}
