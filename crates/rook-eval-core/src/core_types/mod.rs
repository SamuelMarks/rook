// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Shared runtime data types, port traits, and structural helpers stored on [`crate::vm::Vm`].

/// Core `data.frame`, temporal constructor, and string encoding tag helpers.
///
pub mod df_sparse;
/// `ExternalPtr` table, hexagonal `ClockPort`, and `ConnectionId` / `sink` session state.
///
pub mod extptr_clock_conn;
/// Package manifest, `NAMESPACE` directives, and [`NamespaceArena`] schemas.
///
pub mod ns_arena;
/// Parallel host/cluster state and S4/RefClass descriptors.
///
pub mod parallel_s4_ns;
/// `DESCRIPTION` (DCF) and `NAMESPACE` parsers for `PackageManifest` and `NamespaceSpec`.
///
pub mod pkg_manifest_parse;
/// Sparse S4 matrix (`dgCMatrix` / `lgCMatrix`) registration and [`rook_rt_linalg::CscMatrix`] conversion helpers.
///
pub mod sparse_s4;

pub use df_sparse::{
    HIDDEN_ENC_ATTR_KEY, RowCount, RowNamesStorage, as_data_frame_list, as_s4_rc,
    build_data_frame_rval, build_date_rval, build_difftime_rval, build_posixct_rval,
    build_s4_dimnames_slot, column_obs_len, csc_f64_to_s4, csc_lgl_to_s4, data_frame_dims,
    extract_sparse_dimnames, has_s3_class, is_data_frame, is_lgc_s4, is_sparse_s4,
    make_single_r_name, make_unique_vec, posixlt_obs_len, register_builtin_sparse_s4_classes,
    s4_to_csc_f64, s4_to_csc_lgl, set_sparse_dimnames, sparse_dim_rval, sparse_dimnames_rval,
    sparse_length_u64,
};
pub use extptr_clock_conn::{
    CONN_GEN_ATTR, ClockPort, ClockSnapshot, EXTPTR_ATTR_KEY, FfiExtPtrObj, FfiExtPtrState,
    FfiExtPtrTable, FixedClockAdapter, OutputSinkEntry, ScopedConn, SystemClockAdapter,
    build_proc_time_rval, extract_extptr_id, make_connection_rval, make_extptr_rval, opt_bool_arg,
    opt_str_arg,
};
pub use parallel_s4_ns::{
    ClusterWorkerNode, DepVersionOp, DynLibDirective, FixedParallelHostAdapter,
    GRAPHICS_PKG_BUILTIN_NAMES, GRDEVICES_BUILTIN_NAMES, GRID_BUILTIN_NAMES, ImportDirective,
    ImportFromSymbol, LoadedNamespace, LoadingNamespaceInput, NamespaceArena, NamespaceLifecycle,
    NamespaceSpec, OsParallelHostAdapter, PARALLEL_BUILTIN_NAMES, PackageDepSpec, PackageManifest,
    PackageVersion, ParallelClusterArena, ParallelClusterRecord, ParallelHostPort, RefClassDef,
    RefFieldSpec, S3MethodDirective, S4_ANY_DISTANCE, S4ActiveContext, S4CoerceDef,
    SearchPathEntry, VIRTUAL_SYSTEM_LIB, is_base_data_slot_class, is_parallel_builtin,
};
pub use pkg_manifest_parse::{
    is_valid_r_package_name, os_family_for_target, parse_collate_tokens, parse_dcf_key_values,
};
