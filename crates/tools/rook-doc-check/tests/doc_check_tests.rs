// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-doc-check`.

use rook_doc_check::{
    DocFs, FileCheckKind, check_directory, check_directory_with_fs, check_file_content,
    classify_path,
};
use rook_error::{RookError, RookResult, ensure};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Cross-platform fault-injecting [`DocFs`] mock testing unreadable nested directories.
struct LockedSubdirDocFs;

impl DocFs for LockedSubdirDocFs {
    /// Returns a nested directory at root and fails with `PermissionDenied` on the child directory.
    ///
    /// # Arguments
    /// * `dir` - Directory requested by traversal.
    ///
    /// # Returns
    /// Root child list or simulated `Io` error.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on any nested directory.
    fn read_dir_sorted(&self, dir: &Path) -> RookResult<Vec<(PathBuf, bool)>> {
        if dir == Path::new("/root") {
            Ok(vec![(PathBuf::from("/root/locked"), true)])
        } else {
            Err(RookError::io_with_path(
                dir,
                io::Error::new(io::ErrorKind::PermissionDenied, "simulated locked dir"),
            ))
        }
    }

    /// Unused file reader in `LockedSubdirDocFs`.
    ///
    /// # Arguments
    /// * `path` - File path.
    ///
    /// # Returns
    /// Never succeeds.
    ///
    /// # Errors
    /// Always returns [`RookError::Io`].
    fn read_to_string(&self, path: &Path) -> RookResult<String> {
        Err(RookError::io_with_path(
            path,
            io::Error::other("unreachable in LockedSubdirDocFs"),
        ))
    }
}

/// Verifies that the entire live `rook` workspace satisfies 100% SPDX and AST doc coverage!
#[test]
fn entire_rook_workspace_passes_100_percent_doc_and_spdx_check() -> RookResult<()> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "test",
            message: "failed to locate workspace root".to_owned(),
        })?;
    let checked = check_directory(workspace_root)?;
    ensure(checked >= 10, "expected workspace files to be checked")
}

/// Verifies [`classify_path`] and [`check_file_content`] across Rust, TOML/R/IR, and ignored files.
#[test]
fn classify_and_spdx_header_checks_cover_all_kinds() -> RookResult<()> {
    ensure(
        classify_path(Path::new("lib.rs")) == FileCheckKind::Rust,
        "rs",
    )?;
    ensure(
        classify_path(Path::new("Cargo.toml")) == FileCheckKind::HashSpdx,
        "toml",
    )?;
    ensure(
        classify_path(Path::new("test.R")) == FileCheckKind::HashSpdx,
        "R",
    )?;
    ensure(
        classify_path(Path::new("ir.hlrir")) == FileCheckKind::HashSpdx,
        "hlrir",
    )?;
    ensure(
        classify_path(Path::new("ir.rir")) == FileCheckKind::HashSpdx,
        "rir",
    )?;
    ensure(
        classify_path(Path::new("README.md")) == FileCheckKind::Ignored,
        "md",
    )?;
    ensure(
        classify_path(Path::new("LICENSE")) == FileCheckKind::Ignored,
        "no ext",
    )?;

    let mut violations = Vec::new();
    check_file_content(
        "README.md",
        FileCheckKind::Ignored,
        "no header",
        &mut violations,
    );
    ensure(violations.is_empty(), "ignored produces 0 violations")?;

    check_file_content(
        "ok.toml",
        FileCheckKind::HashSpdx,
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        &mut violations,
    );
    ensure(violations.is_empty(), "valid hash spdx")?;

    check_file_content(
        "bad.toml",
        FileCheckKind::HashSpdx,
        "[package]",
        &mut violations,
    );
    ensure(violations.len() == 1, "missing hash spdx")?;

    let mut syntax_err = Vec::new();
    check_file_content("broken.rs", FileCheckKind::Rust, "fn ???", &mut syntax_err);
    ensure(syntax_err.len() == 2, "missing spdx + syntax error")?;

    let mut bom_violations = Vec::new();
    check_file_content(
        "bom.rs",
        FileCheckKind::Rust,
        "\u{feff}// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! Doc.\n",
        &mut bom_violations,
    );
    check_file_content(
        "bom.toml",
        FileCheckKind::HashSpdx,
        "\u{feff}# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n",
        &mut bom_violations,
    );
    ensure(
        bom_violations.len() == 2 && bom_violations.iter().all(|v| v.contains("UTF-8 BOM")),
        "UTF-8 BOM rejected on .rs and .toml",
    )
}

/// Verifies AST checks on documented vs undocumented modules, types, traits, consts, statics, and impls.
#[test]
fn rust_ast_item_and_callable_checks_cover_all_branches() -> RookResult<()> {
    let lf = char::from(0x0A);
    let valid_src = [
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "//! File doc.",
        "#[doc(hidden)]",
        "use core::fmt;",
        "/// Inline module.",
        "pub mod inner {",
        "    #[doc(hidden)]",
        r#"    #[doc = include_str!("x")]"#,
        "    #[doc = 1]",
        "    /// Constant.",
        "    pub const C: u32 = 1;",
        "    /// Static.",
        "    pub static S: u32 = 2;",
        "    /// Alias.",
        "    pub type Num = u32;",
        "}",
        "/// External module decl.",
        "pub mod ext;",
        "/// Sample trait.",
        "pub trait Sample {",
        "    /// Associated const.",
        "    const ID: u32;",
        "    /// Associated type.",
        "    type Out;",
        "    /// Computes value.",
        "    /// # Arguments",
        "    /// * `x` - Input.",
        "    fn compute(&self, x: u32) -> (u32, u32);",
        "}",
        "/// Tuple struct.",
        "pub struct Wrap(/// Inner field.",
        "pub u32);",
        "/// Sample enum.",
        "pub enum Choice {",
        "    /// First arm.",
        "    One { /// Payload.",
        "    val: u32 },",
        "}",
        "impl Sample for Wrap {",
        "    const ID: u32 = 1;",
        "    type Out = u32;",
        "    /// Computes pair.",
        "    /// # Arguments",
        "    /// * `x` - Input.",
        "    fn compute(&self, x: u32) -> (u32, u32) { (self.0, x) }",
        "}",
        "impl Wrap {",
        "    /// Associated constant.",
        "    pub const ZERO: u32 = 0;",
        "    /// Fallible constructor.",
        "    /// # Arguments",
        "    /// * `raw` - Value.",
        "    /// # Returns",
        "    /// Wrapped value.",
        "    /// # Errors",
        "    /// Never fails.",
        "    pub fn build((a, _b): (u32, u32), raw: u32) -> RookResult<Self> { let _ = a; Ok(Self(raw)) }",
        "}",
        "/// Unit test fn.",
        "#[test]",
        "fn sample_test() -> Result<(), ()> { Ok(()) }",
    ]
    .join(&lf.to_string());

    let mut v_ok = Vec::new();
    check_file_content("valid.rs", FileCheckKind::Rust, &valid_src, &mut v_ok);
    // Notice `impl Sample for Wrap { const ID: u32 = 1; }` intentionally lacked doc on `const ID`
    // to exercise `ImplItem::Const` missing-doc branch; verify exact count == 1!
    ensure(
        v_ok.len() == 1,
        "expected only undocumented trait-impl const",
    )?;

    let invalid_src = [
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "mod nodoc {}",
        "struct Undoc { a: u32 }",
        "enum E { V }",
        "trait T { const K: u32; fn f(x: u32); }",
        "fn missing_sections(x: u32, y: u32) -> Result<u32, u32> { Ok(x + y) }",
        "/// Has summary only, missing sections and second parameter.",
        "/// `x` is mentioned without Arguments header.",
        "fn partial_docs(x: u32, y: u32) -> RookResult<u32> { Ok(x + y) }",
    ]
    .join(&lf.to_string());

    let mut v_bad = Vec::new();
    check_file_content("invalid.rs", FileCheckKind::Rust, &invalid_src, &mut v_bad);
    ensure(
        v_bad.len() >= 10,
        "expected multiple violations on invalid_src",
    )
}

/// Verifies directory traversal skipping `.git` / `target` and reporting errors cleanly on all OSes.
#[test]
fn directory_traversal_skips_ignored_dirs_and_reports_errors() -> RookResult<()> {
    let base = std::env::temp_dir().join("rook_doc_check_temp_tree");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join(".git"))?;
    fs::create_dir_all(base.join("target"))?;
    fs::create_dir_all(base.join("sub"))?;

    // Bad files inside `.git` and `target` must be skipped completely.
    fs::write(base.join(".git/bad.rs"), "undocumented")?;
    fs::write(base.join("target/bad.toml"), "no_spdx = true")?;
    fs::write(base.join("notes.txt"), "ignored extension")?;
    fs::write(base.join("sub/bad.toml"), "missing_spdx = 1")?;

    let err_res = check_directory(&base);
    ensure(
        matches!(err_res, Err(RookError::ToolQualityGate { .. })),
        "bad.toml must trigger ToolQualityGate",
    )?;

    fs::remove_file(base.join("sub/bad.toml"))?;
    fs::write(base.join("sub/invalid_utf8.rs"), [0xFF_u8, 0xFE_u8])?;
    ensure(
        matches!(check_directory(&base), Err(RookError::Io(_))),
        "non-UTF-8 file must return RookError::Io",
    )?;
    let _ = fs::remove_dir_all(&base);

    let locked_res = check_directory_with_fs(Path::new("/root"), &LockedSubdirDocFs);
    ensure(
        matches!(locked_res, Err(RookError::Io(_))),
        "locked nested dir must return RookError::Io",
    )?;
    ensure(
        LockedSubdirDocFs.read_to_string(Path::new("/x")).is_err(),
        "LockedSubdirDocFs read_to_string",
    )?;

    let missing_dir = std::env::temp_dir().join("rook_doc_check_nonexistent_987654");
    ensure(
        matches!(check_directory(&missing_dir), Err(RookError::Io(_))),
        "missing root dir must return RookError::Io",
    )
}
