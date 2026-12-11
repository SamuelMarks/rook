# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-llvm -O3 --target wasm32-wasip1 %s && %rook_fc1 --emit-llvm -O3 --target wasm32-wasip1 --wasm-features relaxed-simd %s
#
# Domain 13.5a: Verifies WebAssembly Basic C ABI (`abi=wasm-basic-c-sret`), 32-bit `wasm32`
# datalayout, `<2 x double>` 128-bit SIMD vectorization, contracted `fmul contract` + `fadd contract`
# (zero `@llvm.fma.v2f64` software `libm::fma` traps on baseline `simd128`), omission of external
# `@cblas_dgemm`, `"wasm-export-name"`, and `@llvm.fmuladd.v2f64` under `--wasm-features relaxed-simd`.

# CHECK: ; Rook Clean-Room LLVM IR (-O3, abi=wasm-basic-c-sret)
# CHECK: target datalayout = "e-m:e-p:32:32-p10:8:8-p20:8:8-i64:64-i128:128-f128:64-n32:64-S128-ni:1:10:20"
# CHECK: target triple = "wasm32-wasip1"
# CHECK: %rook.sexp = type { i64, i64 }
# CHECK-NOT: @llvm.fma.v2f64
# CHECK-NOT: @cblas_dgemm
# CHECK-LABEL: define ptr @rook_fn_wasm_simd_fma(ptr noalias %arg_m1, ptr noalias %arg_m2, ptr noalias %arg_m3) #0 "wasm-export-name"="rook_fn_wasm_simd_fma"
# CHECK: load <2 x double>, ptr
# CHECK: fmul contract <2 x double>
# CHECK: fadd contract <2 x double>
# CHECK: store <2 x double>
# CHECK-LABEL: define ptr @rook_fn_wasm_dense_gemm
# CHECK: call ptr @rook_rt_matmul_blas(ptr
# CHECK-NOT: @cblas_dgemm
# CHECK: ret ptr

# CHECK: ; Rook Clean-Room LLVM IR (-O3, abi=wasm-basic-c-sret)
# CHECK: declare <2 x double> @llvm.fmuladd.v2f64(<2 x double>, <2 x double>, <2 x double>)
# CHECK-LABEL: define ptr @rook_fn_wasm_simd_fma
# CHECK: call <2 x double> @llvm.fmuladd.v2f64(<2 x double>

rir.module {
  rir.func #fn1 "wasm_simd_fma" -> !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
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

  rir.func #fn2 "wasm_dense_gemm" -> !rir.vec_box<f64, rank(2), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
  ^bb4(%v20 : !rir.vec_box<f64, rank(2), borrowed, no_na=true, obj=false, attrs=false>, %v21 : !rir.vec_box<f64, rank(2), borrowed, no_na=true, obj=false, attrs=false>):
    %v22 : !rir.vec_box<f64, rank(2), unique, no_na=true, obj=false, attrs=false> = rir.matmul %v20, %v21
    rir.return %v22
  }
}
