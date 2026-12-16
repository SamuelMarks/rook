// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R runtime library (`rook-rt`, `flang-rt` equivalent).
//!
//! Provides:
//! - [`abi`]: Stable `#[repr(C)]` [`Sexp`], [`VecHeader`], and [`RefCountWord`] layout + `extern "C"` ABI.
//! - [`heap`]: Copy-On-Modify (`COW`) reference-counted heap and deterministic cycle collector.
//! - [`kernels`]: Cross-platform IEEE-754 `NA_real_` (`0x7ff8_0000_0000_07a2`) and checked `i32` kernels.
//! - [`seq`]: `O(1)` compact arithmetic sequence descriptors (`1:n`, `seq.int`).
//! - [`mod@env`]: Hybrid inline/indexed lexical environment frames + base-primitive epoch guards.
//! - [`promise`]: Lazy evaluation thunks with `UnderEvaluation` cycle detection.
//! - [`conditions`]: Unwind-safe `tryCatch`, `withCallingHandlers`, `withRestarts`, and `on.exit` stack.
//! - [`oop`]: `S3` (`UseMethod`, `NextMethod`, group generics) and `S4` (`setClass`, `new`, `slot`, multiple dispatch).
//! - [`primitives`]: Clean-room base primitives (`c`, `list`, `unlist`, `match`, `sort`, `paste`, `sprintf`, `gsub`, `print`, `str`, `dput`, etc.).
//! - [`linalg`]: Audited platform `BLAS`/`LAPACK` (`Accelerate`) and numerical matrix decompositions.

#![debugger_visualizer(natvis_file = "../../../share/natvis/rook.natvis")]

/// Stable `#[repr(C)]` `Sexp` / `VecHeader` / `RefCountWord` layout and `extern "C"` ABI helpers.
pub mod abi;
/// Extensible strongly-typed `AltRep` virtual vector protocol, built-in deferred classes, and C23 class registry.
pub mod altrep;
/// Cache-blocked (`NB = 64`) `DGEMM`-accelerated pure-Rust `LU`, `Cholesky`, `QR`, and `SVD` panels.
pub mod blocked_linalg;
/// Session locale state, `UCA` collation keys, and multi-method string ordering.
pub mod collation;
/// Pure-Rust `RFC 1950`/`1951`/`1952` (`zlib`, `DEFLATE`, `gzip`), `bzip2`/`xz`, and `PKZIP` codecs.
pub mod compression;
/// Unwind-safe structured condition, restart, and `on.exit` control-transfer stack.
pub mod conditions;
/// `RFC-4180` and R delimited tabular (`CSV`/`TSV`/whitespace) parser, type-inference engine, and writer.
pub mod csv_table;
/// All 20 standard `d/p/q/r` probability distribution families, `ptukey`/`qtukey`, and `p.adjust`.
pub mod distributions;
/// Hexagonal `DynLibPort` dynamic shared-library loader (`dyn.load`, `.Call`, `.C`, `.Fortran`).
pub mod dynlib;
/// Character encoding tags, `utf8ToInt`/`intToUtf8`, and cross-platform `iconv`.
pub mod encoding;
/// Lexical environment frames, hybrid small-frame storage, and base-primitive invalidation epochs.
pub mod env;
/// Clean-room `#[repr(C)]` foreign C-ABI extension interface (`rook_ffi_*` and `ForeignCallable`).
pub mod ffi_bridge;
/// Zero-copy generational `RookHandle` table, RAII pin scopes, and C23 `rook_ext.h` entrypoints.
pub mod ffi_handle;
/// Pure-Rust deterministic `SVG` 1.1, multi-page `PDF` 1.7, scanline `PNG`, and Canvas2D emitters.
pub mod graphics_devices;
/// Strongly-typed R 4.6 Graphics Device Manager, Color Spaces, Viewport Transforms, and Scene IR.
pub mod graphics_ir;
/// Dense integer LUTs and open-addressed primitive hash tables (`match`, `%in%`, `duplicated`, `tabulate`).
pub mod hash_index;
///Copy-On-Modify (`COW`) reference-counted heap and deterministic cycle collector.
pub mod heap;
/// Hexagonal `VfsPort`, `EnvVarPort`, `IoClockPort`, `SocketPort`, `ProcessSpawnPort`, and `ConnectionTable`.
pub mod io_ports;
/// Cross-platform IEEE-754 `NA_real_` and checked `NA_integer_` `extern "C"` kernels.
pub mod kernels;
/// Hexagonal `LapackBackend` port, `LapackInfo` / `MatrixTranspose` / `TriangularPart` types, and vendor `CLAPACK` bindings.
pub mod lapack;
/// Complex and pivoted real `BLAS`/`LAPACK` decompositions.
pub mod lapack_complex;
/// Dense column-major linear algebra and platform `BLAS`/`LAPACK` (`Accelerate`) wrappers.
pub mod linalg;
/// `#[repr(C)]` native AOT kernel descriptor table and safe C-ABI vector buffer runtime.
pub mod native_kernel;
/// Descriptive statistics, `FFT`, signal filtering, quadrature, root-finding, splines, and `optim`.
pub mod numerics;
/// `S3` and `S4` object-system registries and method dispatchers.
pub mod oop;
/// Clean-room base R primitives (`c`, `list`, `unlist`, `match`, `sort`, `paste`, `sprintf`, `gsub`, `print`, `dput`).
pub mod primitives;
/// Lazy evaluation `Promise` thunks with `UnderEvaluation` cycle detection.
pub mod promise;
/// `NA`/`NaN`-partitioned IEEE-754 LSD radix `sort` and `order` kernels.
pub mod radix;
/// Clean-room `RDS` Format Version 2/3 (`XDR`, Binary, `ASCII`) and `RData` serializer & deserializer.
pub mod rds;
/// Multi-engine (`fixed`, `POSIX-ERE`, `PCRE`) compiled regular-expression engine and LRU pattern cache.
pub mod regex_engine;
/// Deterministic `PRNG` engines and discrete sampling (`sample`, `AliasTable`).
pub mod rng;
/// `O(1)` compact arithmetic sequence descriptors (`from:to`, `seq.int`).
pub mod seq;
/// WebAssembly `SIMD128` / `Relaxed-SIMD` numerical microkernels and shared-memory tile partitioning.
pub mod simd_wasm;
/// Compressed Sparse Column (`dgCMatrix` / `lgCMatrix`) sparse linear algebra.
pub mod sparse;
/// High-accuracy clean-room special mathematical functions (`gamma`, `beta`, `erf`, `bessel*`, `pgamma`, `pbeta`).
pub mod special_math;
/// Display-width, Myers edit-distance, and number/printf formatting kernels.
pub mod string_ops;

pub use abi::{
    AbiReleaseResult, ClosureId, DecodedSexp, KernelId, NativeKernelDescriptor, NativeKernelEntry,
    NativeKernelFn, NativeKernelSig, NativeParamAbi, NativeRetAbi, RefCountWord, S4ObjId, SeqId,
    Sexp, SexpTag, VecElemKind, VecFlags, VecHeader, VecId, native_kernel_descriptor_size,
    try_words_for_kernel_buf,
};
pub use altrep::{
    AltRepBacking, AltRepClassDescriptor, AltRepRegistry, AltRepStateDeserializer, AltRepVector,
    ArithSeqElemMode, CompactArithSeqAltRep, ConstantRepAltRep, ConstantRepScalar,
    DeferredCoerceAltRep, DeferredCoerceSource, DeferredCoerceTarget, ForeignCAltRepBacking,
    ReadOnlySliceViewAltRep, RookAltRepClassVtable, RookAltRepExtractRegionF64Fn,
    RookAltRepFastSumF64Fn, RookAltRepGetF64Fn, RookAltRepGetI32Fn, RookAltRepGetUtf8Fn,
    SliceViewPayload, Sortedness, rdouble_to_rinteger_lossy, u64_to_f64_lossless_hi_lo,
};
pub use collation::{
    CollationMode, DEFAULT_SESSION_LOCALE, LocaleCategory, SessionLocaleState, SortMethod,
    UcaTailoringProfile, compare_strings_in_locale, msd_radix_sort_pairs, order_character_slice,
    quick_sort_indices, quick_sort_indices_bounded, shell_sort_indices, uca_sort_key,
};
pub use compression::{
    CompressionKind, adler32_sum, auto_decompress, compress_bytes, crc32_ieee, decompress_bytes,
    deflate_compress, deflate_store_uncompressed, gzip_compress, gzip_decompress,
    inflate_decompress, zip_build_single_entry, zip_extract_entry, zlib_compress, zlib_decompress,
};
pub use conditions::{
    ConditionFrame, ConditionStack, HandlerSpec, OnExitQueue, RCondition, RConditionKind,
    RestartTarget, SignalResolution,
};
pub use csv_table::{
    ColClassSpec, CsvParseOptions, CsvWriteOptions, DelimSep, FieldEscapeMode, JaggedRowPolicy,
    ParsedField, ParsedTable, ParsedTableColumn, count_fields_in_text, format_delimited_cell,
    parse_delimited_table, scan_tokens_from_text, tokenize_delimited_records, try_parse_r_double,
    try_parse_r_integer, try_parse_r_logical, unescape_c_field,
};
pub use distributions::{
    PAdjustMethod, dbeta, dbinom, dcauchy, dchisq, dexp, df_dist, dgamma, dgeom, dhyper, dlnorm,
    dlogis, dmultinom, dnbinom, dnorm, dpois, dsignrank, dt_dist, dunif, dweibull, dwilcox,
    p_adjust, pbeta, pbinom, pcauchy, pchisq, pexp, pf_dist, pgamma, pgeom, phyper, plnorm, plogis,
    pnbinom, pnorm, ppois, psignrank, pt_dist, ptukey, punif, pweibull, pwilcox, qbeta, qbinom,
    qcauchy, qchisq, qexp, qf_dist, qgamma, qgeom, qhyper, qlnorm, qlogis, qnbinom, qnorm, qpois,
    qsignrank, qt_dist, qtukey, qunif, qweibull, qwilcox, rbeta, rbinom, rcauchy, rchisq, rexp,
    rf_dist, rgamma, rgeom, rhyper, rlnorm, rlogis, rmultinom, rnbinom, rnorm, rpois, rsignrank,
    rt_dist, runif, rweibull, rwilcox, std_normal_cdf,
};
pub use dynlib::{
    DllInitHookFn, DynLibOpenFlags, DynLibPort, ForeignRoutineAbi, InMemoryDynLibAdapter,
    LoadedDllRecord, MAX_DOT_C_ARGS, PosixDlLoader, PosixDlcloseFn, PosixDlerrorFn, PosixDlopenFn,
    PosixDlsymFn, PosixRtldDialect, VirtualDynLibImage, WasmUnsupportedDynLibAdapter,
    Win32DllLoader, Win32FreeLibraryFn, Win32GetLastErrorFn, Win32GetProcAddressFn,
    Win32LoadLibraryExWFn, default_host_dynlib_port, extract_dll_stem, invoke_dot_c_pointers,
    normalize_fortran_symbol,
};
pub use encoding::{
    CanonicalCharset, EncodedStringElem, ICONV_SUPPORTED_LIST, IconvSubPolicy, IconvTargetSpec,
    codepoints_to_utf8_strings, decode_charset_stream, decode_latin1_to_utf8, encode_cp1252_char,
    escape_invalid_utf8_bytes, escape_non_ascii_bytes, iconv_transcode_elem,
    transliterate_to_ascii, try_encode_char_in_charset, utf8_elem_to_codepoints,
};
pub use env::{EnvArena, EnvBindings, EnvFrame, INLINE_ENV_CAP};
pub use ffi_bridge::{
    ForeignCFn, ForeignCallable, ForeignCallableTarget, MAX_FFI_ALLOC_ELEMS, RookFfiContext,
    RookFfiTypeTag, check_ffi_alloc_len, rook_ffi_alloc_dbl, rook_ffi_alloc_int, rook_ffi_dbl_ptr,
    rook_ffi_has_error, rook_ffi_int_ptr, rook_ffi_len, rook_ffi_set_error, rook_ffi_type_tag,
};
pub use ffi_handle::{
    COMPAT_CPLXSXP, COMPAT_INTSXP, COMPAT_LGLSXP, COMPAT_RAWSXP, COMPAT_REALSXP, COMPAT_STRSXP,
    COMPAT_VECSXP, FfiHandleArena, FfiSessionPort, ROOK_FFI_LGL_FALSE, ROOK_FFI_LGL_NA,
    ROOK_FFI_LGL_TRUE, RegisteredFfiSymbol, RookAltRepClassDef, RookCMethodDef, RookCallMethodDef,
    RookContext, RookDllRegistrar, RookExtPtrFinalizerFn, RookFfiComplex, RookFfiStatus,
    RookFfiUtf8View, RookHandle, RookHandleKernelFn, RookPinScope, ffi_tag_to_altrep_elem_kind,
    invoke_handle_kernel, rook_compat_alloc_vector, rook_compat_current_ctx, rook_compat_enter_ctx,
    rook_compat_error, rook_compat_get_attrib_cstr, rook_compat_leave_ctx, rook_compat_length,
    rook_compat_mk_string, rook_compat_set_attrib_cstr, rook_compat_set_vector_elt,
    rook_compat_xlength, rook_ffi_altrep_class_id, rook_ffi_call_closure, rook_ffi_clear_error,
    rook_ffi_clone_value, rook_ffi_compat_lgl_i32_ptr, rook_ffi_cow_refcount,
    rook_ffi_ctx_has_error, rook_ffi_env_get, rook_ffi_env_set, rook_ffi_extptr_addr,
    rook_ffi_extptr_clear, rook_ffi_extptr_prot, rook_ffi_extptr_tag, rook_ffi_force_symbols,
    rook_ffi_get_attr, rook_ffi_get_class, rook_ffi_get_dim, rook_ffi_get_names,
    rook_ffi_global_env, rook_ffi_handle_is_null, rook_ffi_handle_is_valid, rook_ffi_handle_len,
    rook_ffi_handle_type, rook_ffi_is_altrep, rook_ffi_is_no_na_dbl, rook_ffi_last_status,
    rook_ffi_list_get, rook_ffi_list_set, rook_ffi_make_altrep, rook_ffi_make_extptr,
    rook_ffi_new_chr, rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int, rook_ffi_new_lgl,
    rook_ffi_new_list, rook_ffi_new_raw, rook_ffi_null_handle, rook_ffi_raise_error,
    rook_ffi_register_altrep_class, rook_ffi_register_routines, rook_ffi_ro_cplx_ptr,
    rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr, rook_ffi_ro_lgl_ptr, rook_ffi_ro_raw_ptr,
    rook_ffi_rw_cplx_ptr, rook_ffi_rw_dbl_ptr, rook_ffi_rw_int_ptr, rook_ffi_rw_raw_ptr,
    rook_ffi_s4_get_slot, rook_ffi_s4_set_slot, rook_ffi_scalar_dbl, rook_ffi_scalar_int,
    rook_ffi_scalar_lgl, rook_ffi_scalar_str, rook_ffi_scope_pop, rook_ffi_scope_push,
    rook_ffi_set_attr, rook_ffi_set_class, rook_ffi_set_dim, rook_ffi_set_lgl_elem,
    rook_ffi_set_names, rook_ffi_set_str_elem, rook_ffi_str_utf8_view,
    rook_ffi_use_dynamic_symbols, verify_dbl_slice_no_na,
};
pub use graphics_devices::{
    CanvasStreamOpcode, WASM_CANVAS_MAGIC, WASM_CANVAS_VERSION, encode_base64, encode_rgba_png,
    encode_scene_canvas_binary, expand_math_to_primitives, render_pages_pdf, render_scene_png,
    render_scene_svg,
};
pub use graphics_ir::{
    CM_PER_INCH, ClosedDeviceOutput, ColorRgba8, CoordUnit, DeviceBackendSpec, FontFace,
    GraphicalParams, GraphicsDeviceId, GraphicsDeviceManager, GraphicsDeviceState,
    GridViewportEntry, LayoutGridSpec, LineEnd, LineJoin, LineType, MM_PER_INCH, MathBoxLayout,
    MathExpr, MathPositionedSpan, MathRuleSegment, PT_PER_INCH, PdfColorModel, RecordedPlot,
    ScenePage, ScenePrimitive, UnitExpr, ViewportTransform, f64_channel_to_u8, generate_hcl_colors,
    generate_palette_colors, layout_math_expr, lookup_plotmath_symbol, measure_text_width_pt,
    r_named_colors, usize_to_pt_f64,
};
pub use heap::{AttrTable, ClosureSlot, HeapVecSlot, RtHeap, S4ObjSlot, VecData};
pub use io_ports::{
    ConnDirection, ConnOpenMode, ConnSlotState, ConnWriteDisposition, ConnectionBackend,
    ConnectionRecord, ConnectionSubclass, ConnectionSummary, ConnectionTable, EnvVarPort,
    HostIoBundle, HostServerId, HostSocketId, HostSysInfo, InMemoryClockAdapter,
    InMemoryEnvAdapter, InMemoryHostAdapter, InMemoryProcessAdapter, InMemorySocketAdapter,
    InMemoryVfsAdapter, IoClockPort, OsClockAdapter, OsEnvAdapter, OsHostAdapter, OsProcessAdapter,
    OsSocketAdapter, OsVfsAdapter, ProcessSpawnPort, ProcessSpawnRequest, ProcessSpawnResult,
    SeekOrigin, SocketPort, VfsEntryMeta, VfsPort, build_shell_command_request,
    build_shell_command_request_for_os, expand_and_resolve_path, normalize_lexical_path,
    resolve_home_dir_with_fallback, validate_sleep_duration,
};
pub use kernels::{CheckedI32Result, F64KernelResult, RtMathOp, VectorKernelWarnings};
pub use lapack_complex::{
    CblasZgemmFn, CleanRoomComplexLapack, Complex64, ComplexCompactQr, ComplexEigen,
    ComplexLapackBackend, ComplexMatrix, ComplexSchur, ComplexSvd, ExternalComplexLapackProvider,
    MatrixNormKind, PivotedCholesky, RealCompactQr, ZgetrfFn, ZgetrsFn, chol_pivoted, chol2inv,
    clean_room_complex_lu, clean_room_complex_lu_solve, clean_room_zgemm_finite, complex_crossprod,
    complex_det, complex_eigen, complex_invert, complex_matmul, complex_matrix_norm, complex_qr,
    complex_qr_apply_q, complex_qr_coef, complex_qr_q, complex_qr_r, complex_rcond, complex_schur,
    complex_schur_with_max_iters, complex_solve, complex_svd, complex_tcrossprod,
    complex_triangular_solve, is_numerically_hermitian, real_expm, real_kappa, real_matrix_norm,
    real_qr_apply_q, real_qr_coef, real_qr_fitted, real_qr_pivoted, real_qr_q, real_qr_r,
    real_qr_resid, real_qr_x, real_rcond, real_triangular_solve, usize_to_f64,
};
pub use linalg::{
    BLOCK_PANEL_NB, CblasDgemmFn, CleanRoomBlockedLapack, CompactQr, DenseMatrix, EigenSymmetric,
    ExternalCblasProvider, ExternalLapackProvider, LapackBackend, LapackInfo, MatrixTranspose,
    QrDecomposition, SvdDecomposition, TriangularPart, clean_room_blocked_chol,
    clean_room_blocked_lu, clean_room_blocked_qr, clean_room_blocked_svd, clean_room_orgqr_blocked,
    clean_room_tiled_dgemm_finite, default_lapack_backend,
};
pub use numerics::{
    AcfType, ApproxInterpolant, ApproxMethod, ApproxRule, ConvolveType, CorMethod,
    CubicSplineModel, DistMetric, ExtendInt, FilterMethod, IntegrateResult, MultivariateGrad,
    MultivariateObj, NaUsePolicy, NlmResult, NlminbResult, OptimConfig, OptimMethod, OptimResult,
    Optimize1dResult, QuantileType, ScalarCallback, SplineMethod, UnirootResult, acf_1d,
    average_ranks_finite, ccf_1d, convolve_1d, cov_or_cor_matrix, cov2cor_matrix,
    dist_lower_triangle, fft_1d, fivenum_r, integrate_gk15, iqr_r, mad_r, mahalanobis_sq, median_r,
    mvfft_cols, nlm_unconstrained, nlminb_box, numerical_hessian, optim_multivariate,
    optimize_1d_brent, polyroot_aberth, quantile_r, sd_1d, time_series_filter, uniroot_brent,
    var_1d, weighted_mean_r,
};
pub use oop::{OpsDoubleDispatch, S3CallContext, S3Group, S3Registry, S4Registry};
pub use promise::{PromiseArena, PromiseForceStep, PromiseSlot, PromiseState};
pub use radix::{
    NaPlacement, NaSortPolicy, SortDirection, SortOrder, encode_f64_radix_key,
    encode_i32_radix_key, radix_order_f64, radix_order_i32, radix_sort_f64, radix_sort_i32,
};
pub use rds::{
    RDS_WIRE_NA_REAL_BITS, RDS_WRITER_VERSION_R46, RDataContents, RdsAttrs, RdsDocument, RdsEnvDef,
    RdsEnvRef, RdsFormal, RdsFormatVersion, RdsValue, RdsWireFormat, decode_rdata, decode_rds,
    encode_rdata, encode_rds,
};
pub use regex_engine::{
    ByteSpan, CompiledPattern, DEFAULT_REGEX_CACHE_CAPACITY, IndexSpan, RegexCache,
    RegexEngineMode, RegexMatch, RegexMatchFlags, byte_span_to_index_span, expand_replacement,
    extract_index_span_str, index_span_to_byte_span,
};
pub use rng::{
    AliasTable, DEFAULT_INITIAL_SEED, LEcuyerCmrgState, Mt19937State, NormalKind, RngAlgorithm,
    RngCoreState, SampleKind, SessionRng, SplitMix64State, Xoshiro256PlusPlusState,
    inv_std_normal_wichura, u64_to_f64_exact_53, u64_to_unit_open_f64,
};
pub use seq::CompactSeqDesc;
pub use simd_wasm::{
    DEFAULT_PARALLEL_THRESHOLD, DEFAULT_TILE_ELEMS, PortableSimd128Kernels, SharedTileQueue,
    Simd128Kernels, SimdBinOp, SimdF64Reduction, SimdTernaryOp, SimdUnaryOp,
    default_simd128_kernels, partitioned_f64_sum_no_na,
};
pub use sparse::{
    CscMatrix, SparseCholesky, SparseLu, SparseScalar, slice_add_f64, slice_bucket,
    slice_bucket_push, slice_get_copy, slice_set_copy, sparse_cholesky, sparse_lu, sparse_solve,
};
pub use special_math::{
    acosh_fn, asinh_fn, atan2_fn, atanh_fn, bessel_i, bessel_j, bessel_k, bessel_y, beta_fn,
    choose_fn, cosh_fn, cospi_fn, digamma_fn, erf_fn, erfc_fn, erfcx_fn, extract_target_prob,
    factorial_fn, gamma_fn, lbeta_fn, lchoose_fn, lfactorial_fn, lgamma_fn, pbeta_reg, pgamma_reg,
    project_tail_prob, psigamma_fn, qbeta_reg, qgamma_reg, sinh_fn, sinpi_fn, tanh_fn, tanpi_fn,
    trigamma_fn,
};
pub use string_ops::{
    DetailedEditResult, EditCosts, NcharCountKind, SprintfAlign, SprintfConversion,
    SprintfParamSource, SprintfSignStyle, SprintfToken, abbreviate_strings, apply_chartr,
    apply_sprintf_padding, build_chartr_map, char_display_width, decorate_numeric_marks,
    expand_chartr_spec, extract_comparison_units, format_c99_general_unsigned,
    format_c99_scientific_unsigned, format_ieee_hex_float_unsigned, myers_bit_parallel_distance,
    parse_sprintf_template, parse_strtoi_scalar, str_display_width, strtrim_to_width,
    strwrap_element, weighted_edit_distance_with_counts,
};
