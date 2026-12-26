// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated package, FFI/dynlib, parallel, complex/sparse linear algebra, graphics, and `.Rd`
//! help evaluation test suite for `rook-eval`.

/// Base `graphics::` core primitives, `par`, `plotmath`, and statistical/multipanel chart tests.
///
mod base_graphics_tests;
/// Complex and pivoted `LAPACK` decompositions plus S4 `dgCMatrix`/`lgCMatrix` sparse matrix tests.
///
mod complex_sparse_eval_tests;
/// `dyn.load`, `dyn.unload`, `is.loaded`, `getDLLRegisteredRoutines`, `.Call`, `.C`, and `.Fortran` tests.
///
mod dynlib_dot_c_tests;
/// Zero-copy `VmFfiSession`, COW mutation, object-graph FFI, and `ExternalPtr` finalizer tests.
///
mod ffi_handle_eval_tests;
/// `grDevices::` color spaces/palettes/devices and `grid::` viewports/grobs tests.
///
mod grid_devices_tests;
/// `.Rd` parser, ASCII/ANSI/HTML5 renderers, `?`, `help`, `apropos`, `find`, `args`, and `example` tests.
///
mod help_rd_tests;
/// `DESCRIPTION` DCF, `NAMESPACE`, `.rookpkg` codecs, bundled standard packages, and `/badlib` validation tests.
///
mod namespace_manifest_tests;
/// Dual lexical/attached `search()` graph, `.onLoad` sealing, `library()`, R 4.5+ `use()`, and `/covlib` tests.
///
mod namespace_search_tests;
/// `parallel::` multi-core `mclapply`/`mcmapply`, `PSOCK`/`FORK` worker clusters, and CMRG stream tests.
///
mod parallel_cluster_tests;

use rook_core::{FileId, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::{AtomicStorage, RVal};

/// Evaluates `code` in `s` and asserts that the result coerces to scalar `TRUE`.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `code` - R source snippet expected to evaluate to `TRUE`.
/// * `label` - Diagnostic label on failure.
///
/// # Returns
/// `Ok(())` when `code` evaluates to `TRUE`.
///
/// # Errors
/// Propagates evaluation failure or non-`TRUE` result.
pub(super) fn assert_r_true(s: &mut RSession, code: &str, label: &str) -> RookResult<()> {
    let out = s.eval_source(FileId::MIN, code)?;
    let lgl = rook_eval::coerce::to_lgl_vec(&out.value)?;
    ensure(
        lgl.as_slice() == [RLogical::True],
        &format!("{label}: expected TRUE, got {:?}", out.value),
    )
}

/// Evaluates `code` in `s` and asserts that evaluation raises a [`RookError`].
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `code` - R source expected to raise an error.
/// * `label` - Diagnostic label on unexpected success.
///
/// # Returns
/// Captured [`RookError`].
///
/// # Errors
/// Returns an error if `code` unexpectedly succeeds.
pub(super) fn assert_r_err(s: &mut RSession, code: &str, label: &str) -> RookResult<RookError> {
    match s.eval_source(FileId::MIN, code) {
        Err(err) => Ok(err),
        Ok(val) => Err(RookError::Runtime {
            message: format!("{label}: expected error, got {:?}", val.value),
            span: None,
        }),
    }
}

/// Evaluates every snippet in `snippets` inside `s` and asserts each returns an error.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `snippets` - Slice of R source snippets expected to fail.
///
/// # Returns
/// `Ok(())` when every snippet produces an error.
///
/// # Errors
/// Returns an error naming the first snippet that unexpectedly succeeds.
pub(super) fn assert_session_errs(s: &mut RSession, snippets: &[&str]) -> RookResult<()> {
    for &bad in snippets {
        ensure(
            s.eval_source(FileId::MIN, bad).is_err(),
            &format!("expected error on: {bad}"),
        )?;
    }
    Ok(())
}

/// Evaluates every snippet in `snippets` inside its own fresh virtualized [`RSession`] and asserts each errors.
///
/// # Arguments
/// * `snippets` - Slice of R source snippets expected to fail in a fresh session.
///
/// # Returns
/// `Ok(())` when every snippet raises an R error.
///
/// # Errors
/// Returns an error naming the first snippet that unexpectedly succeeds.
pub(super) fn assert_fresh_r_errs(snippets: &[&str]) -> RookResult<()> {
    for &bad in snippets {
        let mut fresh = RSession::with_in_memory_io(Vec::new());
        let _ = assert_r_err(&mut fresh, bad, bad)?;
    }
    Ok(())
}

/// Evaluates `script` in a fresh virtualized [`RSession`], asserts scalar `TRUE`, and returns the session.
///
/// # Arguments
/// * `script` - R script source text expected to evaluate to scalar `TRUE`.
/// * `label` - Diagnostic assertion label.
///
/// # Returns
/// [`RSession`] after script execution.
///
/// # Errors
/// Propagates evaluation or assertion errors.
pub(super) fn assert_script_true(script: &str, label: &str) -> RookResult<RSession> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    let out = sess.eval_source(FileId::MIN, script)?;
    let is_true = matches!(
        &out.value,
        RVal::Atomic(vb) if matches!(&vb.storage, AtomicStorage::Logical(v) if v.as_slice() == [RLogical::True])
    );
    ensure(
        is_true,
        &format!("{label}: expected TRUE, got {:?}", out.value),
    )?;
    Ok(sess)
}

/// Writes a virtual UTF-8 file into `s.vm.io_host.vfs`, creating parent directories automatically.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`].
/// * `path` - Virtual file path.
/// * `content` - UTF-8 text content.
///
/// # Returns
/// `Ok(())` on write success.
///
/// # Errors
/// Propagates VFS write errors.
pub(super) fn write_vfs_text(s: &mut RSession, path: &str, content: &str) -> RookResult<()> {
    write_vfs_bytes(s, path, content.as_bytes())
}

/// Writes raw bytes into `s.vm.io_host.vfs`, creating parent directories automatically.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`].
/// * `path` - Virtual file path.
/// * `bytes` - Raw byte slice.
///
/// # Returns
/// `Ok(())` on write success.
///
/// # Errors
/// Propagates VFS write errors.
pub(super) fn write_vfs_bytes(s: &mut RSession, path: &str, bytes: &[u8]) -> RookResult<()> {
    if let Some((parent, _)) = path.rsplit_once('/')
        && !parent.is_empty()
    {
        let _ = s.vm.io_host.vfs.create_dir(parent, true, 0o755);
    }
    s.vm.io_host.vfs.write_file(path, bytes, false)
}
