# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-wat -O3 --target wasm32-unknown-unknown %s && %rook_fc1 --emit-wat -O3 --target wasm32-unknown-unknown --wasm-features relaxed-simd %s
#
# Domain 13.5c: Verifies pure-Rust `.wat` emission of `SIMD128` (`v128.load`, `f64x2.mul`,
# `f64x2.add`, `v128.store`, `(export "rook_fn_wasm_wat_fma" ...)`), and `f64x2.relaxed_madd`
# under `--wasm-features relaxed-simd`.

# CHECK: ;; SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# CHECK: (module $rook_module
# CHECK: (export "rook_fn_wasm_wat_fma" (func
# CHECK: v128.load
# CHECK: f64x2.mul
# CHECK: f64x2.add
# CHECK: v128.store

# CHECK: (module $rook_module
# CHECK: (export "rook_fn_wasm_wat_fma" (func
# CHECK: f64x2.relaxed_madd
# CHECK: v128.store

rir.module {
  rir.func #fn1 "wasm_wat_fma" -> !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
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
}
