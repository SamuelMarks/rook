/* SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception */
/**
 * @file rook_compat_api.h
 * @brief Optional clean-room source-level C macro & prototype adapter mapping public R 4.6 API
 * calls (`Rf_allocVector`, `REAL`, `INTEGER`, `LOGICAL`, `RAW`, `LENGTH`, `XLENGTH`, `VECTOR_ELT`,
 * `SET_VECTOR_ELT`, `Rf_getAttrib`, `Rf_setAttrib`, `R_RegisterRoutines`) onto `rook_ext.h` handles.
 *
 * Designed strictly from clean-room public behavioral specifications without exposing any raw
 * `SEXPREC` struct internals, matching R 4.5-4.6 C-API encapsulation best practices.
 */
#ifndef ROOK_COMPAT_API_H
#define ROOK_COMPAT_API_H

#include "rook_ext.h"

#define NILSXP 0
#define SYMSXP 1
#define CLOSXP 3
#define ENVSXP 4
#define LANGSXP 6
#define LGLSXP 10
#define INTSXP 13
#define REALSXP 14
#define CPLXSXP 15
#define STRSXP 16
#define VECSXP 19
#define EXTPTRSXP 22
#define RAWSXP 24
#define S4SXP 25

#define NA_INTEGER ROOK_NA_INTEGER
#define NA_LOGICAL INT32_MIN

#ifdef __cplusplus
extern "C" {
#endif

/** Clean-room opaque handle alias replacing legacy raw pointer `SEXP`. */
typedef RookHandle SEXP;

/** Clean-room 64-bit vector index type (`ptrdiff_t` equivalent for long vectors). */
typedef ptrdiff_t R_xlen_t;

/** Clean-room DLL registration handle alias (`RookDllRegistrar`). */
typedef RookDllRegistrar DllInfo;

/** Clean-room generic routine pointer alias (`DL_FUNC`). */
typedef RookUntypedFnPtr DL_FUNC;

/** Clean-room `.Call` registration table entry alias. */
typedef RookCallMethodDef R_CallMethodDef;

/** Clean-room `.C` registration table entry alias. */
typedef RookCMethodDef R_CMethodDef;

/** Clean-room `.Fortran` registration table entry alias. */
typedef RookCMethodDef R_FortranMethodDef;

/** Clean-room `.External` registration table entry alias. */
typedef RookCallMethodDef R_ExternalMethodDef;

/**
 * Binds `ctx` as the current thread's active compatibility context, returning the previous context.
 * @param ctx Active `RookContext` pointer.
 * @return Previously bound `RookContext` pointer for nested re-entrant restoration.
 */
RookContext *rook_compat_enter_ctx(RookContext *ctx);

/**
 * Restores `prev` as the current thread's active compatibility context.
 * @param prev Previous `RookContext` pointer returned by `rook_compat_enter_ctx`.
 */
void rook_compat_leave_ctx(RookContext *prev);

/**
 * Returns the currently bound thread-local compatibility `RookContext` pointer.
 * @return Active `RookContext` pointer (`NULL` when unbound).
 */
RookContext *rook_compat_current_ctx(void);

/**
 * Allocates a vector of compatibility `sexp_type` and length `len` (`Rf_allocVector`).
 * @param sexp_type Clean-room `SXP` type constant (`REALSXP`, `INTSXP`, `LGLSXP`, `RAWSXP`, `CPLXSXP`, `STRSXP`, `VECSXP`).
 * @param len Non-negative element count.
 * @return Allocated `SEXP` (`RookHandle`).
 */
SEXP rook_compat_alloc_vector(int sexp_type, R_xlen_t len);

/**
 * Returns the 32-bit element length of `x` (`LENGTH(x)`).
 * @param x Target `SEXP` handle.
 * @return 32-bit clamped element count.
 */
int rook_compat_length(SEXP x);

/**
 * Returns the 64-bit element length of `x` (`XLENGTH(x)`).
 * @param x Target `SEXP` handle.
 * @return 64-bit `R_xlen_t` element count.
 */
R_xlen_t rook_compat_xlength(SEXP x);

/**
 * Reads attribute `attr_name` (NUL-terminated C string) from `x` (`Rf_getAttrib`).
 * @param x Target `SEXP` handle.
 * @param attr_name NUL-terminated UTF-8 attribute key (`"dim"`, `"names"`, `"class"`, etc.).
 * @return Attribute `SEXP` handle.
 */
SEXP rook_compat_get_attrib_cstr(SEXP x, const char *attr_name);

/**
 * Writes attribute `attr_name` = `val` onto `x` (COW-safe) and returns `val` (`Rf_setAttrib`).
 * @param x Target `SEXP` handle.
 * @param attr_name NUL-terminated UTF-8 attribute key.
 * @param val Replacement attribute value `SEXP`.
 * @return `val`.
 */
SEXP rook_compat_set_attrib_cstr(SEXP x, const char *attr_name, SEXP val);

/**
 * Sets generic list element `index` of `x` to `val` and returns `val` (`SET_VECTOR_ELT`).
 * @param x Target `VECSXP` list handle.
 * @param index Zero-based element index.
 * @param val Replacement element handle.
 * @return `val`.
 */
SEXP rook_compat_set_vector_elt(SEXP x, R_xlen_t index, SEXP val);

/**
 * Allocates a 1-element `STRSXP` from a NUL-terminated UTF-8 C string (`Rf_mkString`).
 * @param cstr NUL-terminated UTF-8 C string (`NULL` produces `NA_character_`).
 * @return 1-element character `SEXP`.
 */
SEXP rook_compat_mk_string(const char *cstr);

/**
 * Records a structured `longjmp`-free runtime error on the active compatibility context (`Rf_error`).
 * @param msg NUL-terminated UTF-8 error message.
 */
void rook_compat_error(const char *msg);

#define R_NilValue (rook_ffi_null_handle())
#define PROTECT(x) (x)
#define UNPROTECT(n) ((void)(n))
#define Rf_allocVector(t, n) rook_compat_alloc_vector((t), (R_xlen_t)(n))
#define Rf_duplicate(x) rook_ffi_clone_value(rook_compat_current_ctx(), (x))
#define Rf_ScalarReal(v) rook_ffi_scalar_dbl(rook_compat_current_ctx(), (double)(v))
#define Rf_ScalarInteger(v) rook_ffi_scalar_int(rook_compat_current_ctx(), (int32_t)(v))
#define Rf_ScalarLogical(v) rook_ffi_scalar_lgl(rook_compat_current_ctx(), ((v) == NA_LOGICAL) ? ROOK_LGL_NA : (((v) != 0) ? ROOK_LGL_TRUE : ROOK_LGL_FALSE))
#define Rf_mkString(s) rook_compat_mk_string((s))
#define REAL(x) rook_ffi_rw_dbl_ptr(rook_compat_current_ctx(), (x))
#define REAL_RO(x) rook_ffi_ro_dbl_ptr(rook_compat_current_ctx(), (x))
#define INTEGER(x) rook_ffi_rw_int_ptr(rook_compat_current_ctx(), (x))
#define INTEGER_RO(x) rook_ffi_ro_int_ptr(rook_compat_current_ctx(), (x))
#define LOGICAL(x) rook_ffi_compat_lgl_i32_ptr(rook_compat_current_ctx(), (x))
#define RAW(x) rook_ffi_rw_raw_ptr(rook_compat_current_ctx(), (x))
#define RAW_RO(x) rook_ffi_ro_raw_ptr(rook_compat_current_ctx(), (x))
#define LENGTH(x) rook_compat_length((x))
#define XLENGTH(x) rook_compat_xlength((x))
#define VECTOR_ELT(x, i) rook_ffi_list_get(rook_compat_current_ctx(), (x), (uint64_t)(i))
#define SET_VECTOR_ELT(x, i, v) rook_compat_set_vector_elt((x), (R_xlen_t)(i), (v))
#define Rf_getAttrib(x, k) rook_compat_get_attrib_cstr((x), (k))
#define Rf_setAttrib(x, k, v) rook_compat_set_attrib_cstr((x), (k), (v))
#define Rf_error(msg) rook_compat_error((msg))
#define R_RegisterRoutines(dll, c_t, call_t, f_t, e_t) rook_ffi_register_routines((dll), (c_t), (call_t), (f_t), (e_t))
#define R_registerRoutines(dll, c_t, call_t, f_t, e_t) rook_ffi_register_routines((dll), (c_t), (call_t), (f_t), (e_t))
#define R_useDynamicSymbols(dll, flag) rook_ffi_use_dynamic_symbols((dll), (bool)(flag))
#define R_forceSymbols(dll, flag) rook_ffi_force_symbols((dll), (bool)(flag))
#define ROOK_COMPAT_WRAP_CALL1(wrapper_name, legacy_fn) static RookHandle wrapper_name(RookContext *ctx, size_t argc, const RookHandle *argv) { RookContext *prev = rook_compat_enter_ctx(ctx); RookHandle a0 = (argc >= 1U && argv != NULL) ? argv[0] : rook_ffi_null_handle(); RookHandle out = legacy_fn(a0); rook_compat_leave_ctx(prev); return out; }
#define ROOK_COMPAT_WRAP_CALL2(wrapper_name, legacy_fn) static RookHandle wrapper_name(RookContext *ctx, size_t argc, const RookHandle *argv) { RookContext *prev = rook_compat_enter_ctx(ctx); RookHandle a0 = (argc >= 1U && argv != NULL) ? argv[0] : rook_ffi_null_handle(); RookHandle a1 = (argc >= 2U && argv != NULL) ? argv[1] : rook_ffi_null_handle(); RookHandle out = legacy_fn(a0, a1); rook_compat_leave_ctx(prev); return out; }

#ifdef __cplusplus
}
#endif

#endif
