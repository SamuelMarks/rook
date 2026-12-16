/* SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception */
/**
 * @file rook_ext.h
 * @brief Clean-room C23/C17/C++20 zero-copy handle-table foreign extension ABI for `rook` (R 4.6).
 *
 * Exposes generational opaque handles (`RookHandle`, `RookPinScope`), zero-copy read-only vector
 * views (`rook_ffi_ro_*_ptr`), Copy-On-Modify single-owner mutable pointers (`rook_ffi_rw_*_ptr`),
 * structured `longjmp`-free error codes (`RookFfiStatus`), R closure callbacks, S4 slots,
 * deterministic `ExternalPtr` C finalizers, and DLL routine registration.
 */
#ifndef ROOK_EXT_H
#define ROOK_EXT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32)
#define ROOK_EXT_EXPORT __declspec(dllexport)
#else
#define ROOK_EXT_EXPORT __attribute__((visibility("default")))
#endif

#define ROOK_LGL_FALSE ((uint8_t)0U)
#define ROOK_LGL_TRUE ((uint8_t)1U)
#define ROOK_LGL_NA ((uint8_t)2U)
#define ROOK_NA_INTEGER INT32_MIN
#define ROOK_NA_REAL_BITS ((uint64_t)0x7ff80000000007a2ULL)
#define ROOK_MAX_FFI_ALLOC_ELEMS ((uint64_t)134217728ULL)

#ifdef __cplusplus
extern "C" {
#endif

/** Opaque per-invocation evaluation context owned by the `rook` runtime. */
typedef struct RookContext RookContext;

/** Opaque shared-library routine registration sink passed to `Rook_init_<pkg>` / `R_init_<pkg>`. */
typedef struct RookDllRegistrar RookDllRegistrar;

/** Generational opaque R value handle passed by value across the C23 foreign ABI. */
typedef struct RookHandle {
    /** One-based handle table slot index (`0` denotes null). */
    uint32_t slot;
    /** Monotonic non-zero slot generation counter (`0` denotes null). */
    uint32_t generation;
} RookHandle;

/** Generational RAII scope token returned by `rook_ffi_scope_push` and popped by `rook_ffi_scope_pop`. */
typedef struct RookPinScope {
    /** One-based scope depth index (`0` denotes invalid). */
    uint32_t slot;
    /** Monotonic non-zero scope generation counter (`0` denotes invalid). */
    uint32_t generation;
} RookPinScope;

/** Runtime value type tags returned by `rook_ffi_handle_type`. */
typedef enum RookFfiTypeTag {
    /** R `NULL` value (`0`). */
    ROOK_TYPE_NULL = 0,
    /** Three-valued `logical` vector (`1`). */
    ROOK_TYPE_LOGICAL = 1,
    /** Signed 32-bit `integer` vector (`2`). */
    ROOK_TYPE_INTEGER = 2,
    /** IEEE-754 64-bit `double` vector (`3`). */
    ROOK_TYPE_DOUBLE = 3,
    /** IEEE-754 `complex` pair vector (`4`). */
    ROOK_TYPE_COMPLEX = 4,
    /** Unsigned 8-bit `raw` byte vector (`5`). */
    ROOK_TYPE_RAW = 5,
    /** UTF-8 `character` string vector (`6`). */
    ROOK_TYPE_CHARACTER = 6,
    /** Generic heterogeneous `list` vector (`7`). */
    ROOK_TYPE_LIST = 7,
    /** Unclassified or stale handle (`8`). */
    ROOK_TYPE_OTHER = 8,
    /** Lexical R `environment` frame (`9`). */
    ROOK_TYPE_ENVIRONMENT = 9,
    /** R `closure` or built-in primitive callable (`10`). */
    ROOK_TYPE_CLOSURE = 10,
    /** Formal `S4` class instance (`11`). */
    ROOK_TYPE_S4 = 11,
    /** Foreign `externalptr` handle (`12`). */
    ROOK_TYPE_EXTPTR = 12,
    /** Interned language `symbol` (`13`). */
    ROOK_TYPE_SYMBOL = 13,
    /** Homoiconic `language` call object (`14`). */
    ROOK_TYPE_LANGUAGE = 14
} RookFfiTypeTag;

/** Structured `longjmp`-free status codes returned by fallible `rook_ffi_*` operations. */
typedef enum RookFfiStatus {
    /** Operation succeeded (`0`). */
    ROOK_STATUS_OK = 0,
    /** Context or required output pointer was null or inactive (`1`). */
    ROOK_STATUS_NULL_CONTEXT = 1,
    /** Handle was zero, out-of-range, stale, or popped (`2`). */
    ROOK_STATUS_INVALID_HANDLE = 2,
    /** Value type did not match the requested operation (`3`). */
    ROOK_STATUS_TYPE_MISMATCH = 3,
    /** Element index exceeded vector or list bounds (`4`). */
    ROOK_STATUS_INDEX_OUT_OF_BOUNDS = 4,
    /** Requested vector length exceeded `ROOK_MAX_FFI_ALLOC_ELEMS` (`5`). */
    ROOK_STATUS_ALLOC_LIMIT_EXCEEDED = 5,
    /** `rook_ffi_scope_pop` received an out-of-order or invalid scope token (`6`). */
    ROOK_STATUS_SCOPE_MISMATCH = 6,
    /** R evaluation, environment mutation, or UTF-8 validation failed (`7`). */
    ROOK_STATUS_EVAL_ERROR = 7
} RookFfiStatus;

/** IEEE-754 binary64 complex scalar (`re + im*i`, 16 bytes). */
typedef struct RookFfiComplex {
    /** Real `double` component. */
    double re;
    /** Imaginary `double` component. */
    double im;
} RookFfiComplex;

/** Zero-copy UTF-8 slice view into an element of a `character` vector. */
typedef struct RookFfiUtf8View {
    /** Pointer to `len` UTF-8 bytes (null when `is_na` is `true` or `len == 0`). */
    const uint8_t *ptr;
    /** Byte length of the UTF-8 string element. */
    size_t len;
    /** `true` iff this element is `NA_character_`. */
    bool is_na;
} RookFfiUtf8View;

/** Deterministic C finalizer callback invoked when an `ExternalPtr` is cleared or collected. */
typedef void (*RookExtPtrFinalizerFn)(void *addr);

/** Zero-copy `.Call` / `.External` foreign C23 kernel entrypoint signature. */
typedef RookHandle (*RookHandleKernelFn)(RookContext *ctx, size_t argc, const RookHandle *argv);

/** Generic untyped `.C` / `.Fortran` routine pointer. */
typedef const void *RookUntypedFnPtr;

/** Sentinel-terminated `.Call` / `.External` routine registration descriptor. */
typedef struct RookCallMethodDef {
    /** NUL-terminated routine name (`NULL` terminates the registration table). */
    const char *name;
    /** Target `.Call` or `.External` handle-kernel function pointer. */
    RookHandleKernelFn fun;
    /** Expected argument count (`-1` permits variadic argument lists). */
    int32_t num_args;
} RookCallMethodDef;

/** Sentinel-terminated `.C` / `.Fortran` routine registration descriptor. */
typedef struct RookCMethodDef {
    /** NUL-terminated routine name (`NULL` terminates the registration table). */
    const char *name;
    /** Target `.C` or `.Fortran` void routine pointer. */
    RookUntypedFnPtr fun;
    /** Expected pointer argument count (`-1` permits variadic argument lists). */
    int32_t num_args;
} RookCMethodDef;

/** Element ordering codes reported by custom `AltRep` classes (`RookAltRepClassDef::sortedness`). */
typedef enum RookAltRepSortedness {
    /** Ordering is unknown (`0`). */
    ROOK_ALTREP_SORTED_UNKNOWN = 0,
    /** Non-decreasing order with `NA` last (`1`). */
    ROOK_ALTREP_SORTED_INC = 1,
    /** Non-decreasing order with `NA` first (`2`). */
    ROOK_ALTREP_SORTED_INC_NA_FIRST = 2,
    /** Non-increasing order with `NA` last (`3`). */
    ROOK_ALTREP_SORTED_DEC = 3,
    /** Non-increasing order with `NA` first (`4`). */
    ROOK_ALTREP_SORTED_DEC_NA_FIRST = 4,
    /** Proven unsorted (`5`). */
    ROOK_ALTREP_SORTED_UNSORTED = 5
} RookAltRepSortedness;

/** C23 callback reading one `double` element at `idx_0` from foreign `AltRep` `state`. */
typedef uint8_t (*RookAltRepGetF64Fn)(const void *state, uint64_t idx_0, double *out_val);

/** C23 callback reading one `int32_t` element at `idx_0` from foreign `AltRep` `state`. */
typedef uint8_t (*RookAltRepGetI32Fn)(const void *state, uint64_t idx_0, int32_t *out_val);

/** C23 callback reading one UTF-8 `RookFfiUtf8View` at `idx_0` from foreign `AltRep` `state`. */
typedef uint8_t (*RookAltRepGetUtf8Fn)(const void *state, uint64_t idx_0, RookFfiUtf8View *out_view);

/** C23 optional fast `O(1)` `sum(x, na.rm)` callback returning `true` when supported. */
typedef bool (*RookAltRepFastSumF64Fn)(const void *state, bool na_rm, double *out_sum);

/** C23 optional contiguous `double` region extractor copying up to `count` elements from `start_0`. */
typedef uint8_t (*RookAltRepExtractRegionF64Fn)(const void *state, uint64_t start_0, double *out_buf, size_t count, size_t *out_written);

/** C23 foreign `AltRep` class registration descriptor passed to `rook_ffi_register_altrep_class`. */
typedef struct RookAltRepClassDef {
    /** UTF-8 class name byte pointer. */
    const uint8_t *class_name_ptr;
    /** Byte length of `class_name_ptr`. */
    size_t class_name_len;
    /** UTF-8 package name byte pointer. */
    const uint8_t *package_name_ptr;
    /** Byte length of `package_name_ptr`. */
    size_t package_name_len;
    /** Logical element type tag (`ROOK_TYPE_INTEGER`, `ROOK_TYPE_DOUBLE`, `ROOK_TYPE_LOGICAL`, `ROOK_TYPE_CHARACTER`). */
    uint8_t elem_type;
    /** Static `NO_NA` guarantee (`true` when elements are never `NA` or `NaN`). */
    bool known_no_na;
    /** Static `RookAltRepSortedness` byte (`0..5`). */
    uint8_t sortedness;
    /** Optional `double` element getter callback. */
    RookAltRepGetF64Fn get_f64;
    /** Optional `int32_t` element getter callback. */
    RookAltRepGetI32Fn get_i32;
    /** Optional UTF-8 `character` element getter callback. */
    RookAltRepGetUtf8Fn get_utf8;
    /** Optional `O(1)` fast `sum` callback. */
    RookAltRepFastSumF64Fn fast_sum_f64;
    /** Optional contiguous `double` region extractor callback. */
    RookAltRepExtractRegionF64Fn extract_region_f64;
} RookAltRepClassDef;

/**
 * Returns the canonical null `RookHandle` (`{ 0, 0 }`).
 * @return Null `RookHandle`.
 */
RookHandle rook_ffi_null_handle(void);

/**
 * Queries whether `h` is the null `RookHandle`.
 * @param h Candidate handle.
 * @return `true` if `h` is null.
 */
bool rook_ffi_handle_is_null(RookHandle h);

/**
 * Queries whether `h` resolves to a currently live, non-stale value in `ctx`.
 * @param ctx Active read-only `RookContext` pointer.
 * @param h Candidate handle.
 * @return `true` if `h` is live.
 */
bool rook_ffi_handle_is_valid(const RookContext *ctx, RookHandle h);

/**
 * Returns the most recent `RookFfiStatus` recorded on `ctx`.
 * @param ctx Active read-only `RookContext` pointer.
 * @return Latest `RookFfiStatus` (`ROOK_STATUS_NULL_CONTEXT` if `ctx` is null).
 */
uint8_t rook_ffi_last_status(const RookContext *ctx);

/**
 * Records a structured UTF-8 runtime error on `ctx` without C `longjmp`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param msg_ptr UTF-8 error message byte pointer.
 * @param msg_len Byte length of `msg_ptr`.
 */
void rook_ffi_raise_error(RookContext *ctx, const uint8_t *msg_ptr, size_t msg_len);

/**
 * Clears any pending error recorded on `ctx`.
 * @param ctx Active mutable `RookContext` pointer.
 */
void rook_ffi_clear_error(RookContext *ctx);

/**
 * Queries whether `ctx` currently holds a pending error.
 * @param ctx Active read-only `RookContext` pointer.
 * @return `true` if an error is pending.
 */
bool rook_ffi_ctx_has_error(const RookContext *ctx);

/**
 * Pushes a nested RAII handle protection scope onto `ctx`.
 * @param ctx Active mutable `RookContext` pointer.
 * @return Generational `RookPinScope` token.
 */
RookPinScope rook_ffi_scope_push(RookContext *ctx);

/**
 * Pops `scope`, promoting `escape` into the enclosing scope and freeing all other handles in `scope`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param scope Scope token returned by `rook_ffi_scope_push`.
 * @param escape Handle to keep alive in the parent scope (or `rook_ffi_null_handle()`).
 * @return Surviving `escape` handle (or null handle).
 */
RookHandle rook_ffi_scope_pop(RookContext *ctx, RookPinScope scope, RookHandle escape);

/**
 * Deep-clones `h` into a fresh uniquely-owned (`refcount == 1`) handle.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Source handle to duplicate.
 * @return Cloned `RookHandle`.
 */
RookHandle rook_ffi_clone_value(RookContext *ctx, RookHandle h);

/**
 * Returns the `RookFfiTypeTag` (`uint8_t`) of `h`.
 * @param ctx Active read-only `RookContext` pointer.
 * @param h Target handle.
 * @return `RookFfiTypeTag` discriminant.
 */
uint8_t rook_ffi_handle_type(const RookContext *ctx, RookHandle h);

/**
 * Returns the 64-bit element count of `h` (`0` for `NULL`).
 * @param ctx Active read-only `RookContext` pointer.
 * @param h Target handle.
 * @return Element length.
 */
uint64_t rook_ffi_handle_len(const RookContext *ctx, RookHandle h);

/**
 * Returns the active Copy-On-Modify strong reference count of `h` (`1` = single owner).
 * @param ctx Active read-only `RookContext` pointer.
 * @param h Target handle.
 * @return Strong reference count (`0` if invalid).
 */
uint32_t rook_ffi_cow_refcount(const RookContext *ctx, RookHandle h);

/**
 * Returns `true` when `h` is a `double` vector proven free of `NA_real_`.
 * @param ctx Active read-only `RookContext` pointer.
 * @param h Target handle.
 * @return `true` if proven free of `NA_real_`.
 */
bool rook_ffi_is_no_na_dbl(const RookContext *ctx, RookHandle h);

/**
 * Returns a zero-copy read-only `const double*` pointer into `double` vector `h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `double` handle.
 * @return Direct `const double*` pointer (`NULL` on type mismatch).
 */
const double *rook_ffi_ro_dbl_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a zero-copy read-only `const int32_t*` pointer into `integer` vector `h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `integer` handle.
 * @return Direct `const int32_t*` pointer (`NULL` on type mismatch).
 */
const int32_t *rook_ffi_ro_int_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a zero-copy read-only `const uint8_t*` (`0/1/2`) pointer into `logical` vector `h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `logical` handle.
 * @return Direct `const uint8_t*` pointer (`NULL` on type mismatch).
 */
const uint8_t *rook_ffi_ro_lgl_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a zero-copy read-only `const uint8_t*` pointer into `raw` byte vector `h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `raw` handle.
 * @return Direct `const uint8_t*` pointer (`NULL` on type mismatch).
 */
const uint8_t *rook_ffi_ro_raw_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a zero-copy read-only `const RookFfiComplex*` pointer into `complex` vector `h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `complex` handle.
 * @return Direct `const RookFfiComplex*` pointer (`NULL` on type mismatch).
 */
const RookFfiComplex *rook_ffi_ro_cplx_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a writable `double*` into `h` (`0` COW copies when `refcount == 1`; single COW clone when `> 1`).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `double` handle.
 * @return Writable `double*` (`NULL` on type mismatch).
 */
double *rook_ffi_rw_dbl_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a writable `int32_t*` into `h` (`0` COW copies when `refcount == 1`; single COW clone when `> 1`).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `integer` handle.
 * @return Writable `int32_t*` (`NULL` on type mismatch).
 */
int32_t *rook_ffi_rw_int_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a writable `uint8_t*` into `raw` byte vector `h` (`0` COW copies when `refcount == 1`).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `raw` handle.
 * @return Writable `uint8_t*` (`NULL` on type mismatch).
 */
uint8_t *rook_ffi_rw_raw_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a writable `RookFfiComplex*` into `complex` vector `h` (`0` COW copies when `refcount == 1`).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `complex` handle.
 * @return Writable `RookFfiComplex*` (`NULL` on type mismatch).
 */
RookFfiComplex *rook_ffi_rw_cplx_ptr(RookContext *ctx, RookHandle h);

/**
 * Returns a staged `int32_t*` (`0 / 1 / INT32_MIN`) compatibility logical buffer synchronized on exit.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `logical` handle.
 * @return Writable `int32_t*` (`NULL` on type mismatch).
 */
int32_t *rook_ffi_compat_lgl_i32_ptr(RookContext *ctx, RookHandle h);

/**
 * Allocates a zero-initialized single-owner `double` vector of length `len`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param len Element count (`<= ROOK_MAX_FFI_ALLOC_ELEMS`).
 * @param out_ptr Optional output pointer receiving the writable `double*` buffer.
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_new_dbl(RookContext *ctx, uint64_t len, double **out_ptr);

/**
 * Allocates a zero-initialized single-owner `integer` vector of length `len`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param len Element count (`<= ROOK_MAX_FFI_ALLOC_ELEMS`).
 * @param out_ptr Optional output pointer receiving the writable `int32_t*` buffer.
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_new_int(RookContext *ctx, uint64_t len, int32_t **out_ptr);

/**
 * Allocates a `FALSE`-initialized single-owner `logical` vector of length `len`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param len Element count (`<= ROOK_MAX_FFI_ALLOC_ELEMS`).
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_new_lgl(RookContext *ctx, uint64_t len);

/**
 * Sets element `index` (0-based) of `logical` vector `h` to `code` (`0/1/2`).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `logical` handle.
 * @param index Zero-based element index.
 * @param code Logical byte code (`ROOK_LGL_FALSE`, `ROOK_LGL_TRUE`, or `ROOK_LGL_NA`).
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_set_lgl_elem(RookContext *ctx, RookHandle h, uint64_t index, uint8_t code);

/**
 * Allocates a zero-initialized single-owner `raw` byte vector of length `len`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param len Byte length (`<= ROOK_MAX_FFI_ALLOC_ELEMS`).
 * @param out_ptr Optional output pointer receiving the writable `uint8_t*` buffer.
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_new_raw(RookContext *ctx, uint64_t len, uint8_t **out_ptr);

/**
 * Allocates a zero-initialized single-owner `complex` vector of length `len`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param len Element count (`<= ROOK_MAX_FFI_ALLOC_ELEMS`).
 * @param out_ptr Optional output pointer receiving the writable `RookFfiComplex*` buffer.
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_new_cplx(RookContext *ctx, uint64_t len, RookFfiComplex **out_ptr);

/**
 * Allocates an empty-string-initialized `character` vector of length `len`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param len Element count (`<= ROOK_MAX_FFI_ALLOC_ELEMS`).
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_new_chr(RookContext *ctx, uint64_t len);

/**
 * Allocates a `NULL`-initialized generic `list` vector of length `len`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param len Element count (`<= ROOK_MAX_FFI_ALLOC_ELEMS`).
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_new_list(RookContext *ctx, uint64_t len);

/**
 * Allocates a 1-element `double` vector initialized to `val`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param val Scalar `double` value.
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_scalar_dbl(RookContext *ctx, double val);

/**
 * Allocates a 1-element `integer` vector initialized to `val`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param val Scalar `int32_t` value (`ROOK_NA_INTEGER` for `NA_integer_`).
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_scalar_int(RookContext *ctx, int32_t val);

/**
 * Allocates a 1-element `logical` vector initialized to `code`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param code Logical byte code (`0/1/2`).
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_scalar_lgl(RookContext *ctx, uint8_t code);

/**
 * Allocates a 1-element `character` vector from `(utf8_ptr, utf8_len)` or `NA_character_`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param utf8_ptr UTF-8 byte slice pointer.
 * @param utf8_len UTF-8 byte length.
 * @param is_na `true` to construct `NA_character_`.
 * @return Allocated `RookHandle`.
 */
RookHandle rook_ffi_scalar_str(RookContext *ctx, const uint8_t *utf8_ptr, size_t utf8_len, bool is_na);

/**
 * Obtains a zero-copy UTF-8 view of element `index` (0-based) in `character` vector `h`.
 * @param ctx Active read-only `RookContext` pointer.
 * @param h Target `character` handle.
 * @param index Zero-based element index.
 * @param out_view Writable output pointer receiving `RookFfiUtf8View`.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_str_utf8_view(const RookContext *ctx, RookHandle h, uint64_t index, RookFfiUtf8View *out_view);

/**
 * Replaces element `index` (0-based) of `character` vector `h` with `(utf8_ptr, utf8_len)` or `NA`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target `character` handle.
 * @param index Zero-based element index.
 * @param utf8_ptr UTF-8 byte slice pointer.
 * @param utf8_len UTF-8 byte length.
 * @param is_na `true` to store `NA_character_`.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_set_str_elem(RookContext *ctx, RookHandle h, uint64_t index, const uint8_t *utf8_ptr, size_t utf8_len, bool is_na);

/**
 * Extracts element `index` (0-based) from generic `list` `list_h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param list_h Target `list` handle.
 * @param index Zero-based element index.
 * @return Element `RookHandle`.
 */
RookHandle rook_ffi_list_get(RookContext *ctx, RookHandle list_h, uint64_t index);

/**
 * Sets element `index` (0-based) of generic `list` `list_h` to `elem_h` (COW-safe).
 * @param ctx Active mutable `RookContext` pointer.
 * @param list_h Target `list` handle.
 * @param index Zero-based element index.
 * @param elem_h Replacement element handle.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_list_set(RookContext *ctx, RookHandle list_h, uint64_t index, RookHandle elem_h);

/**
 * Reads `names(h)` (`rook_ffi_null_handle()` if unnamed).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target object handle.
 * @return Character vector `RookHandle` or null handle.
 */
RookHandle rook_ffi_get_names(RookContext *ctx, RookHandle h);

/**
 * Sets `names(h) <- names_h` (COW-safe).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target object handle.
 * @param names_h Replacement `character` handle (or null handle to clear).
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_set_names(RookContext *ctx, RookHandle h, RookHandle names_h);

/**
 * Reads `dim(h)` (`rook_ffi_null_handle()` if 1-D).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target object handle.
 * @return Integer vector `RookHandle` or null handle.
 */
RookHandle rook_ffi_get_dim(RookContext *ctx, RookHandle h);

/**
 * Sets `dim(h) <- dim_h` (COW-safe).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target object handle.
 * @param dim_h Replacement `integer` handle (or null handle to clear).
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_set_dim(RookContext *ctx, RookHandle h, RookHandle dim_h);

/**
 * Reads explicit `class(h)` (`rook_ffi_null_handle()` if unclassed).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target object handle.
 * @return Character vector `RookHandle` or null handle.
 */
RookHandle rook_ffi_get_class(RookContext *ctx, RookHandle h);

/**
 * Sets `class(h) <- class_h` (COW-safe).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target object handle.
 * @param class_h Replacement `character` handle (or null handle to unclass).
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_set_class(RookContext *ctx, RookHandle h, RookHandle class_h);

/**
 * Reads arbitrary attribute `(name_ptr, name_len)` from `h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target object handle.
 * @param name_ptr UTF-8 attribute name pointer.
 * @param name_len UTF-8 attribute name byte length.
 * @return Attribute value `RookHandle` or null handle.
 */
RookHandle rook_ffi_get_attr(RookContext *ctx, RookHandle h, const uint8_t *name_ptr, size_t name_len);

/**
 * Sets or deletes (`val_h` null) arbitrary attribute `(name_ptr, name_len)` on `h` (COW-safe).
 * @param ctx Active mutable `RookContext` pointer.
 * @param h Target object handle.
 * @param name_ptr UTF-8 attribute name pointer.
 * @param name_len UTF-8 attribute name byte length.
 * @param val_h Replacement attribute value handle.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_set_attr(RookContext *ctx, RookHandle h, const uint8_t *name_ptr, size_t name_len, RookHandle val_h);

/**
 * Returns a `RookHandle` referencing `.GlobalEnv`.
 * @param ctx Active mutable `RookContext` pointer.
 * @return `.GlobalEnv` `RookHandle`.
 */
RookHandle rook_ffi_global_env(RookContext *ctx);

/**
 * Looks up symbol `(sym_ptr, sym_len)` inside environment `env_h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param env_h Environment handle.
 * @param sym_ptr UTF-8 symbol name pointer.
 * @param sym_len UTF-8 symbol name byte length.
 * @param inherits `true` to search parent environments.
 * @param out_val Writable output pointer receiving the resolved `RookHandle`.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_env_get(RookContext *ctx, RookHandle env_h, const uint8_t *sym_ptr, size_t sym_len, bool inherits, RookHandle *out_val);

/**
 * Binds symbol `(sym_ptr, sym_len)` to `val_h` inside environment `env_h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param env_h Environment handle.
 * @param sym_ptr UTF-8 symbol name pointer.
 * @param sym_len UTF-8 symbol name byte length.
 * @param val_h Bound value handle.
 * @return `RookFfiStatus` code (`ROOK_STATUS_EVAL_ERROR` if `env_h` is sealed).
 */
uint8_t rook_ffi_env_set(RookContext *ctx, RookHandle env_h, const uint8_t *sym_ptr, size_t sym_len, RookHandle val_h);

/**
 * Invokes R callable `fun_h` with `arg_count` positional arguments `arg_ptrs` without C `longjmp`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param fun_h Callable `closure` or `builtin` handle.
 * @param arg_count Positional argument count.
 * @param arg_ptrs Pointer to `arg_count` argument handles.
 * @param out_ret Writable output pointer receiving the returned `RookHandle`.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_call_closure(RookContext *ctx, RookHandle fun_h, size_t arg_count, const RookHandle *arg_ptrs, RookHandle *out_ret);

/**
 * Reads slot `(slot_ptr, slot_len)` from formal `S4` object `s4_h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param s4_h Target `S4` handle.
 * @param slot_ptr UTF-8 slot name pointer.
 * @param slot_len UTF-8 slot name byte length.
 * @param out_val Writable output pointer receiving the slot `RookHandle`.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_s4_get_slot(RookContext *ctx, RookHandle s4_h, const uint8_t *slot_ptr, size_t slot_len, RookHandle *out_val);

/**
 * Writes `val_h` into slot `(slot_ptr, slot_len)` of formal `S4` object `s4_h` (COW-safe).
 * @param ctx Active mutable `RookContext` pointer.
 * @param s4_h Target `S4` handle.
 * @param slot_ptr UTF-8 slot name pointer.
 * @param slot_len UTF-8 slot name byte length.
 * @param val_h Replacement slot value handle.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_s4_set_slot(RookContext *ctx, RookHandle s4_h, const uint8_t *slot_ptr, size_t slot_len, RookHandle val_h);

/**
 * Creates a foreign `ExternalPtr` wrapping `addr`, `tag_h`, `prot_h`, and optional deterministic C `finalizer`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param addr Opaque foreign pointer (`void*`).
 * @param tag_h Optional R tag handle.
 * @param prot_h Optional R protected handle.
 * @param finalizer Optional deterministic C finalizer callback (`NULL` if none).
 * @return Allocated `ExternalPtr` `RookHandle`.
 */
RookHandle rook_ffi_make_extptr(RookContext *ctx, void *addr, RookHandle tag_h, RookHandle prot_h, RookExtPtrFinalizerFn finalizer);

/**
 * Returns the raw `void*` stored inside `ExternalPtr` `ext_h`.
 * @param ctx Active read-only `RookContext` pointer.
 * @param ext_h Target `ExternalPtr` handle.
 * @return Stored `void*` (`NULL` if cleared or invalid).
 */
void *rook_ffi_extptr_addr(const RookContext *ctx, RookHandle ext_h);

/**
 * Runs `ext_h`'s C finalizer (if not yet run) and clears its stored pointer to `NULL`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param ext_h Target `ExternalPtr` handle.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_extptr_clear(RookContext *ctx, RookHandle ext_h);

/**
 * Returns the `tag` object handle attached to `ExternalPtr` `ext_h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param ext_h Target `ExternalPtr` handle.
 * @return Tag `RookHandle`.
 */
RookHandle rook_ffi_extptr_tag(RookContext *ctx, RookHandle ext_h);

/**
 * Returns the `protected` object handle attached to `ExternalPtr` `ext_h`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param ext_h Target `ExternalPtr` handle.
 * @return Protected `RookHandle`.
 */
RookHandle rook_ffi_extptr_prot(RookContext *ctx, RookHandle ext_h);

/**
 * Registers `.C`, `.Call`, `.Fortran`, and `.External` routine tables during `Rook_init_<pkg>`.
 * @param dll Mutable `RookDllRegistrar` pointer supplied to `Rook_init_<pkg>`.
 * @param c_routines Optional `{ NULL, NULL, 0 }`-terminated `.C` table.
 * @param call_routines Optional `{ NULL, NULL, 0 }`-terminated `.Call` table.
 * @param fortran_routines Optional `{ NULL, NULL, 0 }`-terminated `.Fortran` table.
 * @param external_routines Optional `{ NULL, NULL, 0 }`-terminated `.External` table.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_register_routines(RookDllRegistrar *dll, const RookCMethodDef *c_routines, const RookCallMethodDef *call_routines, const RookCMethodDef *fortran_routines, const RookCallMethodDef *external_routines);

/**
 * Controls whether unregistered symbols in `dll` remain discoverable via dynamic `dlsym`.
 * @param dll Mutable `RookDllRegistrar` pointer.
 * @param allow_dynamic `true` to permit dynamic symbol search, `false` to restrict to registered tables.
 * @return Previous `allow_dynamic` setting.
 */
bool rook_ffi_use_dynamic_symbols(RookDllRegistrar *dll, bool allow_dynamic);

/**
 * Controls whether routines in `dll` require `NativeSymbolInfo` objects instead of string names.
 * @param dll Mutable `RookDllRegistrar` pointer.
 * @param force `true` to require registered symbol objects.
 * @return Previous `force` setting.
 */
bool rook_ffi_force_symbols(RookDllRegistrar *dll, bool force);

/**
 * Registers a custom C23 `AltRep` virtual vector class and writes its 1-based class id to `out_class_id`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param def Non-null `RookAltRepClassDef` descriptor pointer.
 * @param out_class_id Non-null output pointer receiving the 1-based `uint32_t` class identifier.
 * @return `RookFfiStatus` code.
 */
uint8_t rook_ffi_register_altrep_class(RookContext *ctx, const RookAltRepClassDef *def, uint32_t *out_class_id);

/**
 * Instantiates a custom C23 `AltRep` virtual vector of length `len` for `class_id`.
 * @param ctx Active mutable `RookContext` pointer.
 * @param class_id One-based `AltRep` class identifier registered via `rook_ffi_register_altrep_class`.
 * @param len Logical 64-bit element length.
 * @param state Opaque foreign state pointer forwarded to `RookAltRepClassDef` callbacks.
 * @param state_finalizer Optional deterministic C finalizer freeing `state` when the vector drops.
 * @return Newly allocated `RookHandle` (`{ 0, 0 }` on error).
 */
RookHandle rook_ffi_make_altrep(RookContext *ctx, uint32_t class_id, uint64_t len, void *state, RookExtPtrFinalizerFn state_finalizer);

/**
 * Queries whether `h` references an unmaterialized `AltRep` or compact sequence vector.
 * @param ctx Active `RookContext` pointer.
 * @param h Target `RookHandle`.
 * @return `true` if `h` is an unmaterialized `AltRep` vector.
 */
bool rook_ffi_is_altrep(const RookContext *ctx, RookHandle h);

/**
 * Returns the 1-based `AltRep` class identifier of `h` (`0` when `h` is eager or non-`AltRep`).
 * @param ctx Active `RookContext` pointer.
 * @param h Target `RookHandle`.
 * @return One-based `uint32_t` class id (`0` if not `AltRep`).
 */
uint32_t rook_ffi_altrep_class_id(const RookContext *ctx, RookHandle h);

#ifdef __cplusplus
}
#endif

#endif
