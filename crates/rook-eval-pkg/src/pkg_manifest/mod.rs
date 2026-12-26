// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.6 `DESCRIPTION` (DCF), `NAMESPACE`, and `.rookpkg` binary archive codecs.

/// Pre-compiled `ROOKPKG\x01` binary package archive serializer and decoder.
///
pub mod archive;

pub use archive::{ROOKPKG_MAGIC_V1, RookPkgArchive};
pub use rook_eval_core::core_types::{
    DepVersionOp, DynLibDirective, ImportDirective, ImportFromSymbol, NamespaceSpec,
    PackageDepSpec, PackageManifest, PackageVersion, S3MethodDirective, is_valid_r_package_name,
    os_family_for_target, parse_collate_tokens, parse_dcf_key_values,
};
