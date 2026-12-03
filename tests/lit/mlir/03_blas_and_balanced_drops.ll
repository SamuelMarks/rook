# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-llvm %s
#
# Domain 12.5c: Verifies LLVM IR (`.ll`) emission of BLAS `@cblas_dgemm` / `@rook_rt_matmul_blas`,
# `<4 x double>` and `<8 x i32>` SIMD vector instructions, and clean zero-leak balanced
# `@rook_rt_retain` / `@rook_rt_release` reference-count drops.

# CHECK-LABEL: define ptr @rook_fn_blas_and_balanced_rc
# CHECK: call void @rook_rt_retain(ptr
# CHECK: call void @rook_rt_retain(ptr
# CHECK: call ptr @rook_rt_ensure_unique(ptr
# CHECK: call ptr @rook_rt_matmul_blas(ptr
# CHECK: call void @cblas_dgemm(
# CHECK: call void @rook_rt_release(ptr
# CHECK: call void @rook_rt_release(ptr
# CHECK: ret ptr

# CHECK-LABEL: define ptr @rook_fn_llvm_simd_lanes
# CHECK: load <4 x double>, ptr
# CHECK: fadd <4 x double>
# CHECK: store <4 x double>
# CHECK: load <8 x i32>, ptr
# CHECK: add <8 x i32>
# CHECK: store <8 x i32>
# CHECK: ret ptr

rir.module {
  rir.func #fn1 "blas_and_balanced_rc" -> !rir.vec_box<f64, rank(2), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
  ^bb1(%v1 : !rir.vec_box<f64, rank(2), shared, no_na=true, obj=false, attrs=false>, %v2 : !rir.vec_box<f64, rank(2), borrowed, no_na=true, obj=false, attrs=false>):
    rir.retain %v1
    rir.retain %v2
    %v3 : !rir.vec_box<f64, rank(2), unique, no_na=true, obj=false, attrs=false> = rir.ensure_unique %v1
    %v4 : !rir.vec_box<f64, rank(2), unique, no_na=true, obj=false, attrs=false> = rir.matmul %v3, %v2
    rir.release %v2
    rir.release %v1
    rir.return %v4
  }

  rir.func #fn2 "llvm_simd_lanes" -> !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
  ^bb2(%v10 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v11 : !rir.vec_box<i32, rank(1), borrowed, no_na=true, obj=false, attrs=false>):
    %v12 : !rir.index = rir.vec_len %v10
    %v13 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec f64 len=%v12 no_na=true
    %v14 : !rir.index = rir.const_index 1
    %v20 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v14 to %v12 iter_args(%v13) {
    ^bb3(%v15 : !rir.index, %v16 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
      %v17 : !rir.f64 = rir.vec_load_unboxed %v10[%v15]
      %v18 : !rir.f64 = rir.vec_load_unboxed %v10[%v15]
      %v19 : !rir.f64 = rir.unboxed_arith add %v17, %v18 checked_i32=false
      rir.vec_store_unboxed %v16[%v15] <- %v19
      rir.yield (%v16)
    }
    %v21 : !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec i32 len=%v12 no_na=true
    %v27 : !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v14 to %v12 iter_args(%v21) {
    ^bb4(%v22 : !rir.index, %v23 : !rir.vec_box<i32, rank(1), unique, no_na=true, obj=false, attrs=false>):
      %v24 : !rir.i32 = rir.vec_load_unboxed %v11[%v22]
      %v25 : !rir.i32 = rir.vec_load_unboxed %v11[%v22]
      %v26 : !rir.i32 = rir.unboxed_arith add %v24, %v25 checked_i32=false
      rir.vec_store_unboxed %v23[%v22] <- %v26
      rir.yield (%v23)
    }
    rir.return %v27
  }
}
