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

/// Exercises 100% of branches across `.wit`, `.wat`, `.mjs`, and `.d.ts` documentation verifiers.
#[test]
#[allow(clippy::too_many_lines)]
fn wit_wat_mjs_and_dts_verifiers_cover_all_branches() -> RookResult<()> {
    ensure(
        classify_path(Path::new("rook.wit")) == FileCheckKind::SlashSpdxWit
            && classify_path(Path::new("mod.wat")) == FileCheckKind::SemicolonSpdxWat
            && classify_path(Path::new("rook.mjs")) == FileCheckKind::JsTsAstDoc
            && classify_path(Path::new("rook.d.ts")) == FileCheckKind::JsTsAstDoc,
        "classify_path recognizes wit, wat, mjs, and d.ts",
    )?;

    // 1. `.wat` valid + BOM + missing SPDX + empty/missing `;;!`
    let mut wat_ok = Vec::new();
    check_file_content(
        "ok.wat",
        FileCheckKind::SemicolonSpdxWat,
        ";; SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n;;! Summary\n(module)\n",
        &mut wat_ok,
    );
    ensure(wat_ok.is_empty(), "valid wat passes")?;

    let mut wat_bad = Vec::new();
    check_file_content(
        "bad.wat",
        FileCheckKind::SemicolonSpdxWat,
        "\u{feff};;!   \n(module)\n",
        &mut wat_bad,
    );
    ensure(
        wat_bad.len() == 3,
        "wat BOM + missing SPDX + empty ;;! summary caught",
    )?;

    // 2. `.wit` valid + all violation arms
    let valid_wit = [
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "// section comment",
        "/// Package doc.",
        "package rook:demo@0.1.0;",
        "",
        "/// Types interface.",
        "interface types {",
        "    use other.{thing};",
        "    /// Color enum.",
        "    enum color {",
        "        /// Red.",
        "        red,",
        "    }",
        "    /// Point record.",
        "    record pt {",
        "        /// X coord.",
        "        x: u32,",
        "    }",
        "    /// Item variant.",
        "    variant item {",
        "        /// Empty.",
        "        none,",
        "    }",
        "    /// Helper with `a` and `b`.",
        "    add: func(a: u32, b: u32) -> u32;",
        "    /// Zero-arg ping.",
        "    ping: func();",
        "    /// Opaque resource.",
        "    resource box {",
        "        /// New box with `init`.",
        "        constructor(init: u32);",
        "    }",
        "}",
        "/// Demo world.",
        "world demo {",
        "    /// Export types.",
        "    export types;",
        "}",
        "top-note;",
    ]
    .join("\n");
    let mut contract_ok = Vec::new();
    check_file_content(
        "ok.wit",
        FileCheckKind::SlashSpdxWit,
        &valid_wit,
        &mut contract_ok,
    );
    ensure(contract_ok.is_empty(), "valid wit passes with 0 violations")?;

    let bad_wit = [
        "package bad:pkg@0.1.0;",
        "interface api {",
        "    enum e { a }",
        "    enum open_e {",
        "        undoc_case,",
        "    }",
        "    undoc-fn: func(x: u32);",
        "    /// Documented summary missing param backtick.",
        "    bad-param: func(x: u32, bare) -> u32;",
        "    /// Malformed callable without parens.",
        "    no-parens: u32;",
        "    /// Unclosed paren callable.",
        "    unclosed: func(x: u32;",
        "}",
        "world w {",
        "    export api;",
        "}",
    ]
    .join("\n");
    let mut contract_bad = Vec::new();
    check_file_content(
        "bad.wit",
        FileCheckKind::SlashSpdxWit,
        &bad_wit,
        &mut contract_bad,
    );
    ensure(contract_bad.len() >= 7, "all wit violation arms covered")?;

    // 3. `.mjs` & `.d.ts` valid + all violation arms (including nested generic/arrow params & EOF comment)
    let valid_dts = [
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "/** @file Demo TypeScript declarations. */",
        "// module note",
        "import {",
        "   Something,",
        "} from './other.mjs';",
        "import x from './single.mjs';",
        "/** Constant flag. */",
        "export declare const FLAG = 1;",
        "/** Multi-line const. */",
        "const TABLE = [",
        "  1,",
        "];",
        "/** Alias. */",
        "export type Id = number;",
        "/** Mode enum. */",
        "export enum Mode {",
        "  Fast = 1,",
        "}",
        "/** Port interface. */",
        "export interface Port {",
        "  /** Name prop. */",
        "  name: string;",
        "  /**",
        "   * Complex callback method.",
        "   * @param cb - Callback.",
        "   * @param map - Generic map.",
        "   * @param rest - Variadic tail.",
        "   */",
        "  send(",
        "    cb: (v: number) => void,",
        "    map: Map<string, { k: number }>,",
        "    ...rest: number[]",
        "  ): void;",
        "  /**",
        "   * Non-void query.",
        "   * @returns Count.",
        "   */",
        "  count(): number;",
        "}",
        "/** Box class. */",
        "export declare class Box {",
        "  /** Readonly tag. */",
        "  readonly tag: string;",
        "  /**",
        "   * Ctor.",
        "   * @param [tag] - Optional tag.",
        "   */",
        "  constructor(tag?: string);",
        "  /** Dispose hook. */",
        "  [Symbol.dispose](): void;",
        "}",
        "/**",
        " * Top-level helper.",
        " * @param a - Value.",
        " * @returns Doubled.",
        " */",
        "export declare function helper(a: number): number;",
        "/**",
        " * Complex parameter types & multi-line signature.",
        " * @param cb - Callback.",
        " * @param map - Generic map.",
        " * @param obj - Object literal.",
        " */",
        "export declare function complexParams(",
        "  cb: (x: number, y: number) => void,",
        "  map: Record<string, number>,",
        "  obj: { k: string, v: number }",
        "): void;",
        "export default Box;",
    ]
    .join("\n");
    let mut dts_ok = Vec::new();
    check_file_content(
        "ok.d.ts",
        FileCheckKind::JsTsAstDoc,
        &valid_dts,
        &mut dts_ok,
    );
    ensure(dts_ok.is_empty(), "valid .d.ts passes with 0 violations")?;

    let valid_mjs = [
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "/** @file Demo ESM module. */",
        "/** No-op single-line fn. */",
        "function noop() {}",
        "/**",
        " * Adds one.",
        " * @param x - Number.",
        " * @returns Sum.",
        " */",
        "export async function addOne(x) {",
        "  if (!x) {",
        "    return;",
        "  }",
        "  return x + 1;",
        "}",
        "/** Runner class. */",
        "export class Runner {",
        "  /** Empty single-line method. */",
        "  idle() {}",
        "  /**",
        "   * Computes two.",
        "   * @returns Two.",
        "   */",
        "  two() {",
        "    return 2;",
        "  }",
        "  // trailing member comment",
        "}",
        "test(",
        "  'multiline paren close',",
        "  noop",
        ");",
    ]
    .join("\n");
    let mut mjs_ok = Vec::new();
    check_file_content("ok.mjs", FileCheckKind::JsTsAstDoc, &valid_mjs, &mut mjs_ok);
    ensure(mjs_ok.is_empty(), "valid .mjs passes with 0 violations")?;

    let bad_jsts = [
        "const UNDOC = 1;",
        "  const TOP_INDENTED = 2;",
        "export interface BadIface {",
        "  undocProp: number;",
        "  /** Missing param and returns, plus destructured param. */",
        "  compute(a: number, { x }: Opts, , ...): number;",
        "}",
        "export class BadCls {",
        "  readonly badField: number;",
        "  /** Malformed member without parens. */",
        "  malformedNoParen;",
        "  undocMethod() {",
        "    return 1;",
        "  }",
        "  /** Missing returns in mjs. */",
        "  noRetTag(z) {",
        "    return z;",
        "  }",
        "}",
        "function undocFn() {",
        "  return 1;",
        "}",
        "/** Unclosed jsdoc at EOF",
        " * still open",
    ]
    .join("\n");
    let mut jsts_bad = Vec::new();
    check_file_content(
        "bad.mjs",
        FileCheckKind::JsTsAstDoc,
        &bad_jsts,
        &mut jsts_bad,
    );
    let mut dts_bad = Vec::new();
    check_file_content(
        "bad.d.ts",
        FileCheckKind::JsTsAstDoc,
        &bad_jsts,
        &mut dts_bad,
    );
    for eof_snippet in [
        "const UNCLOSED = [\n  1",
        "function unclosedFn() {\n  const x = 1;",
        "class C {\n  unclosedMethod() {\n    const x = 1;",
        "function unclosedSig(\n  a",
    ] {
        let mut eof_v = Vec::new();
        check_file_content(
            "eof.mjs",
            FileCheckKind::JsTsAstDoc,
            eof_snippet,
            &mut eof_v,
        );
        ensure(
            !eof_v.is_empty(),
            "unclosed EOF snippet produces violations",
        )?;
    }
    ensure(
        jsts_bad.len() >= 6 && dts_bad.len() >= 6,
        "all .mjs and .d.ts violation branches covered",
    )
}
