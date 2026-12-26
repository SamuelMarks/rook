// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pre-compiled `ROOKPKG\x01` binary package archive serializer and decoder.

use super::{NamespaceSpec, PackageManifest};
use rook_core::FileId;
use rook_error::{RookError, RookResult};
use rook_eval_fast::bundle::{AotBundle, OptLevelTag, fnv1a64};

/// 8-byte magic header identifying a pre-compiled `ROOKPKG\x01` package archive (`.rookpkg`).
pub const ROOKPKG_MAGIC_V1: &[u8; 8] = b"ROOKPKG\x01";

/// Fixed byte length of the `ROOKPKG\x01` header (`8` magic + `8` FNV-1a64 checksum).
const ROOKPKG_HEADER_LEN: usize = 16;

/// Pre-compiled, self-contained `ROOKPKG\x01` binary package archive (`.rookpkg`).
///
/// Packs `DESCRIPTION`, `NAMESPACE`, pre-lowered & register-bytecode-compiled `ROOKAOT\x02`
/// statements, pre-serialized RDS v3 lazy datasets, and `inst/` + `man/` package assets into a
/// single checksummed binary blob.
#[derive(Debug, Clone, PartialEq)]
pub struct RookPkgArchive {
    /// Validated `DESCRIPTION` manifest.
    pub manifest: PackageManifest,
    /// Validated `NAMESPACE` directives.
    pub namespace_spec: NamespaceSpec,
    /// Pre-compiled `ROOKAOT\x02` bytecode bundle covering all `Collate`-ordered `R/*.R` files.
    pub code_bundle: AotBundle,
    /// Embedded `(dataset_symbol, rds_v3_bytes)` lazy datasets.
    pub lazy_datasets: Vec<(String, Vec<u8>)>,
    /// Embedded `(relative_path, raw_bytes)` package files (`inst/**`, `man/*.Rd`).
    pub package_files: Vec<(String, Vec<u8>)>,
}

impl RookPkgArchive {
    /// Compiles ordered `(filename, r_source)` scripts and metadata into a [`RookPkgArchive`].
    ///
    /// # Arguments
    /// * `manifest` - Validated [`PackageManifest`].
    /// * `namespace_spec` - Validated [`NamespaceSpec`].
    /// * `r_sources` - Ordered `(relative_path, utf8_source)` pairs.
    /// * `opt_level` - Bytecode optimization tier tag.
    /// * `lazy_datasets` - Pre-serialized `(symbol, rds_bytes)` entries.
    /// * `package_files` - Embedded `(relative_path, bytes)` package assets.
    ///
    /// # Returns
    /// Compiled [`RookPkgArchive`].
    ///
    /// # Errors
    /// Propagates R lexical or syntax errors across `r_sources`.
    pub fn compile_from_sources(
        manifest: PackageManifest,
        namespace_spec: NamespaceSpec,
        r_sources: &[(String, String)],
        opt_level: OptLevelTag,
        lazy_datasets: Vec<(String, Vec<u8>)>,
        package_files: Vec<(String, Vec<u8>)>,
    ) -> RookResult<Self> {
        let mut all_stmts = Vec::new();
        for (idx, (_rel, src)) in r_sources.iter().enumerate() {
            let raw_fid = u32::try_from(idx.saturating_add(1)).unwrap_or(1);
            let fid = FileId::from_raw(raw_fid).unwrap_or(FileId::MIN);
            let bundle_part = AotBundle::compile_source(fid, src, opt_level)?;
            all_stmts.extend(bundle_part.statements);
        }
        let code_bundle = AotBundle::new(opt_level, all_stmts);
        Ok(Self {
            manifest,
            namespace_spec,
            code_bundle,
            lazy_datasets,
            package_files,
        })
    }

    /// Encodes this [`RookPkgArchive`] into deterministic `ROOKPKG\x01` bytes with FNV-1a64.
    ///
    /// # Returns
    /// Binary `.rookpkg` payload.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut payload = Vec::new();
        write_lp_bytes(&mut payload, self.manifest.raw_dcf.as_bytes());
        write_lp_bytes(&mut payload, self.namespace_spec.raw_text.as_bytes());
        let aot_bytes = self.code_bundle.encode();
        write_lp_bytes(&mut payload, &aot_bytes);
        write_u32_le(
            &mut payload,
            u32::try_from(self.lazy_datasets.len()).unwrap_or(0),
        );
        for (name, bytes) in &self.lazy_datasets {
            write_lp_bytes(&mut payload, name.as_bytes());
            write_lp_bytes(&mut payload, bytes);
        }
        write_u32_le(
            &mut payload,
            u32::try_from(self.package_files.len()).unwrap_or(0),
        );
        for (rel_path, bytes) in &self.package_files {
            write_lp_bytes(&mut payload, rel_path.as_bytes());
            write_lp_bytes(&mut payload, bytes);
        }

        let checksum = fnv1a64(&payload);
        let mut out = Vec::with_capacity(ROOKPKG_HEADER_LEN.saturating_add(payload.len()));
        out.extend_from_slice(ROOKPKG_MAGIC_V1);
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    /// Validates and decodes a `ROOKPKG\x01` binary archive from `bytes`.
    ///
    /// # Arguments
    /// * `bytes` - Raw `.rookpkg` byte slice.
    ///
    /// # Returns
    /// Verified [`RookPkgArchive`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on truncated headers/fields, invalid magic,
    /// checksum mismatch, or corrupt inner `ROOKAOT\x02` / manifest data.
    pub fn decode(bytes: &[u8]) -> RookResult<Self> {
        let payload = verify_rookpkg_header(bytes)?;
        let mut cursor: usize = 0;
        let dcf_str = read_lp_utf8(payload, &mut cursor)?;
        let ns_str = read_lp_utf8(payload, &mut cursor)?;
        let aot_bytes = read_lp_slice(payload, &mut cursor)?;
        let Ok(manifest) = PackageManifest::parse_description_dcf(&dcf_str) else {
            return Err(pkg_corrupt("corrupt embedded DESCRIPTION"));
        };
        let Ok(namespace_spec) = NamespaceSpec::parse_namespace_source(&ns_str) else {
            return Err(pkg_corrupt("corrupt embedded NAMESPACE"));
        };
        let code_bundle = AotBundle::decode(aot_bytes)?;
        let lazy_datasets = read_named_blobs(payload, &mut cursor, 1024)?;
        let package_files = read_named_blobs(payload, &mut cursor, 2048)?;
        if cursor != payload.len() {
            return Err(pkg_corrupt("unexpected trailing bytes in ROOKPKG archive"));
        }
        Ok(Self {
            manifest,
            namespace_spec,
            code_bundle,
            lazy_datasets,
            package_files,
        })
    }
}

/// Validates the 16-byte `ROOKPKG\x01` magic header and FNV-1a64 payload checksum.
///
/// # Arguments
/// * `bytes` - Raw `.rookpkg` bytes.
///
/// # Returns
/// Verified payload slice following the 16-byte header.
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on truncated header, bad magic, or checksum mismatch.
fn verify_rookpkg_header(bytes: &[u8]) -> RookResult<&[u8]> {
    let Some(header) = bytes.get(0..ROOKPKG_HEADER_LEN) else {
        return Err(pkg_corrupt("rookpkg shorter than 16-byte header"));
    };
    if header.get(0..8) != Some(ROOKPKG_MAGIC_V1.as_slice()) {
        return Err(pkg_corrupt("invalid ROOKPKG magic header"));
    }
    let expected_csum = u64::from_le_bytes([
        header.get(8).copied().unwrap_or(0),
        header.get(9).copied().unwrap_or(0),
        header.get(10).copied().unwrap_or(0),
        header.get(11).copied().unwrap_or(0),
        header.get(12).copied().unwrap_or(0),
        header.get(13).copied().unwrap_or(0),
        header.get(14).copied().unwrap_or(0),
        header.get(15).copied().unwrap_or(0),
    ]);
    let payload = bytes.get(ROOKPKG_HEADER_LEN..).unwrap_or_default();
    if fnv1a64(payload) != expected_csum {
        return Err(pkg_corrupt("ROOKPKG FNV-1a64 checksum mismatch"));
    }
    Ok(payload)
}

/// Reads a `u32`-counted table of `(utf8_key, raw_bytes)` entries from `payload`.
///
/// # Arguments
/// * `payload` - Archive payload slice.
/// * `cursor` - Mutable byte offset.
/// * `cap_clamp` - Preallocation upper cap preventing untrusted reserve spikes.
///
/// # Returns
/// Decoded `(String, Vec<u8>)` pairs.
///
/// # Errors
/// Propagates truncation or UTF-8 errors.
fn read_named_blobs(
    payload: &[u8],
    cursor: &mut usize,
    cap_clamp: usize,
) -> RookResult<Vec<(String, Vec<u8>)>> {
    let count = usize::try_from(read_u32_le(payload, cursor)?).unwrap_or(0);
    let mut entries = Vec::with_capacity(count.min(cap_clamp));
    for _ in 0..count {
        let key = read_lp_utf8(payload, cursor)?;
        let data = read_lp_slice(payload, cursor)?.to_vec();
        entries.push((key, data));
    }
    Ok(entries)
}

/// Constructs [`RookError::AotBundleCorrupt`] for `.rookpkg` format errors.
///
/// # Arguments
/// * `reason` - Human-readable corruption description.
///
/// # Returns
/// [`RookError::AotBundleCorrupt`].
fn pkg_corrupt(reason: impl Into<String>) -> RookError {
    RookError::AotBundleCorrupt {
        reason: reason.into(),
    }
}

/// Appends a little-endian `u32` integer to `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `val` - Unsigned 32-bit value.
fn write_u32_le(buf: &mut Vec<u8>, val: u32) {
    buf.extend_from_slice(&val.to_le_bytes());
}

/// Appends a `u32`-length-prefixed byte slice to `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `slice` - Payload bytes.
fn write_lp_bytes(buf: &mut Vec<u8>, slice: &[u8]) {
    write_u32_le(buf, u32::try_from(slice.len()).unwrap_or(u32::MAX));
    buf.extend_from_slice(slice);
}

/// Reads a little-endian `u32` from `buf` at `*cursor`, advancing `*cursor` by `4`.
///
/// # Arguments
/// * `buf` - Input byte slice.
/// * `cursor` - Mutable byte offset.
///
/// # Returns
/// Decoded `u32`.
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] if fewer than 4 bytes remain.
fn read_u32_le(buf: &[u8], cursor: &mut usize) -> RookResult<u32> {
    let Some(w) = buf.get(*cursor..).and_then(|rem| rem.get(..4)) else {
        return Err(pkg_corrupt("truncated u32 in ROOKPKG payload"));
    };
    *cursor = cursor.saturating_add(4);
    Ok(u32::from_le_bytes([
        w.first().copied().unwrap_or(0),
        w.get(1).copied().unwrap_or(0),
        w.get(2).copied().unwrap_or(0),
        w.get(3).copied().unwrap_or(0),
    ]))
}

/// Reads a `u32`-length-prefixed byte slice from `buf` at `*cursor`.
///
/// # Arguments
/// * `buf` - Input byte slice.
/// * `cursor` - Mutable byte offset.
///
/// # Returns
/// Borrowed payload slice.
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on truncated length or slice bounds.
fn read_lp_slice<'a>(buf: &'a [u8], cursor: &mut usize) -> RookResult<&'a [u8]> {
    let len = usize::try_from(read_u32_le(buf, cursor)?).unwrap_or(usize::MAX);
    let Some(slice) = buf.get(*cursor..).and_then(|rem| rem.get(..len)) else {
        return Err(pkg_corrupt("truncated length-prefixed slice in ROOKPKG"));
    };
    *cursor = cursor.saturating_add(len);
    Ok(slice)
}

/// Reads a `u32`-length-prefixed UTF-8 string from `buf` at `*cursor`.
///
/// # Arguments
/// * `buf` - Input byte slice.
/// * `cursor` - Mutable byte offset.
///
/// # Returns
/// Decoded UTF-8 `String`.
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on truncation or invalid UTF-8 bytes.
fn read_lp_utf8(buf: &[u8], cursor: &mut usize) -> RookResult<String> {
    let slice = read_lp_slice(buf, cursor)?;
    let Ok(text) = core::str::from_utf8(slice) else {
        return Err(pkg_corrupt("invalid UTF-8 string in ROOKPKG archive"));
    };
    Ok(text.to_owned())
}
