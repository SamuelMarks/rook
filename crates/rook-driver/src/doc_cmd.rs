// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `rook doc <pkg_or_file.R> [-o <dir>]` `.Rd` and Markdown documentation generator (`rook-driver::doc_cmd`).
//!
//! Extracts `#'` Roxygen-style docblocks above top-level R function definitions, enforces 100%
//! `@param` and `@returns` coverage against the parsed AST formal parameter list, and emits both
//! SPDX-compliant `.Rd` manual pages and `GitHub`-Flavored Markdown API reference documentation.

use crate::cli::driver_err;
use core::fmt::Write as _;
use rook_ast::{ExprKind, ParamName};
use rook_core::FileId;
use rook_error::{RookError, RookResult};
use rook_parser::parse_source;
use rook_source::SymbolInterner;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Parsed `#'` docblock paired with a top-level R function signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDocSpec {
    /// Exported R function name.
    pub name: String,
    /// One-line title summary.
    pub title: String,
    /// Extended description text.
    pub description: String,
    /// Canonical R usage synopsis (`fn_name(a, b = 1L)`).
    pub usage: String,
    /// Ordered `(param_name, param_description)` pairs matching formal parameter order.
    pub params: Vec<(String, String)>,
    /// Documented `@returns` / `@return` summary.
    pub returns: String,
    /// Optional `@examples` R snippet lines.
    pub examples: String,
}

/// Summary report returned by [`generate_docs_for_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedDocsReport {
    /// Package or module title.
    pub module_title: String,
    /// Ordered `(topic_name, rd_content)` manual pages.
    pub rd_pages: Vec<(String, String)>,
    /// Combined `GitHub`-Flavored Markdown API reference document.
    pub markdown: String,
}

/// Active tag state while scanning a contiguous `#'` Roxygen block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoxygenSection {
    /// Leading untagged summary / description paragraphs.
    Intro,
    /// `@examples` verbatim R lines.
    Examples,
}

/// Raw parsed `#'` Roxygen fields prior to AST formal parameter cross-checking.
#[derive(Debug, Default)]
struct RawRoxygenBlock {
    /// Intro paragraphs or `@title` / `@description` lines.
    intro_lines: Vec<String>,
    /// Explicit `@title` override.
    explicit_title: Option<String>,
    /// Explicit `@description` override.
    explicit_desc: Option<String>,
    /// `@param <name> <desc>` entries.
    params: BTreeMap<String, String>,
    /// `@returns` / `@return` text.
    returns: Option<String>,
    /// `@examples` lines.
    example_lines: Vec<String>,
}

/// Parses contiguous `#'` comment lines immediately preceding `def_line_0based`.
///
/// # Arguments
/// * `source_lines` - Full slice of lines in the `.R` file.
/// * `def_line_0based` - Zero-based line number where `fn_name <- function(...)` starts.
///
/// # Returns
/// `Some(RawRoxygenBlock)` when at least one `#'` line immediately precedes `def_line_0based`.
#[must_use]
fn extract_preceding_roxygen(
    source_lines: &[&str],
    def_line_0based: usize,
) -> Option<RawRoxygenBlock> {
    let mut raw_doc_lines = Vec::new();
    let mut idx = def_line_0based;
    while idx > 0 {
        idx = idx.saturating_sub(1);
        let line = source_lines.get(idx).copied().unwrap_or("").trim_start();
        if let Some(rest) = line.strip_prefix("#'") {
            raw_doc_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
        } else {
            break;
        }
    }
    if raw_doc_lines.is_empty() {
        return None;
    }
    raw_doc_lines.reverse();

    let mut block = RawRoxygenBlock::default();
    let mut section = RoxygenSection::Intro;

    for dline in raw_doc_lines {
        let trimmed = dline.trim();
        if let Some(rest) = trimmed.strip_prefix("@title ") {
            block.explicit_title = Some(rest.trim().to_owned());
            section = RoxygenSection::Intro;
        } else if let Some(rest) = trimmed.strip_prefix("@description ") {
            block.explicit_desc = Some(rest.trim().to_owned());
            section = RoxygenSection::Intro;
        } else if let Some(rest) = trimmed.strip_prefix("@param ") {
            let mut parts = rest.trim().splitn(2, char::is_whitespace);
            let pname = parts.next().unwrap_or("").trim();
            let pdesc = parts.next().unwrap_or("").trim();
            if !pdesc.is_empty() {
                block.params.insert(pname.to_owned(), pdesc.to_owned());
            }
            section = RoxygenSection::Intro;
        } else if let Some(rest) = trimmed
            .strip_prefix("@returns ")
            .or_else(|| trimmed.strip_prefix("@return "))
        {
            block.returns = Some(rest.trim().to_owned());
            section = RoxygenSection::Intro;
        } else if trimmed == "@examples" {
            section = RoxygenSection::Examples;
        } else if trimmed.starts_with('@') {
            section = RoxygenSection::Intro;
        } else {
            match section {
                RoxygenSection::Intro => {
                    if !trimmed.is_empty() {
                        block.intro_lines.push(trimmed.to_owned());
                    }
                }
                RoxygenSection::Examples => block.example_lines.push((*dline).to_owned()),
            }
        }
    }
    Some(block)
}

/// Escapes `{`, `}`, and `%` inside prose text emitted into `.Rd` macro bodies.
///
/// # Arguments
/// * `text` - Plain UTF-8 documentation text.
///
/// # Returns
/// `.Rd`-escaped text string.
#[must_use]
fn escape_rd_prose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '{' | '}' | '%') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Renders a [`FunctionDocSpec`] into a complete SPDX-compliant `.Rd` manual page.
///
/// # Arguments
/// * `spec` - Validated function documentation record.
///
/// # Returns
/// `.Rd` manual page string starting with `% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception`.
#[must_use]
pub fn render_spec_to_rd(spec: &FunctionDocSpec) -> String {
    let mut rd = String::from("% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n");
    let _ = writeln!(rd, "\\name{{{}}}", spec.name);
    let _ = writeln!(rd, "\\alias{{{}}}", spec.name);
    let _ = writeln!(rd, "\\title{{{}}}", escape_rd_prose(&spec.title));
    let _ = writeln!(
        rd,
        "\\description{{{}}}",
        escape_rd_prose(&spec.description)
    );
    let _ = writeln!(rd, "\\usage{{{}}}", spec.usage);
    if !spec.params.is_empty() {
        rd.push_str("\\arguments{\n");
        for (pname, pdesc) in &spec.params {
            let _ = writeln!(
                rd,
                "  \\item{{{}}}{{{}}}",
                escape_rd_prose(pname),
                escape_rd_prose(pdesc)
            );
        }
        rd.push_str("}\n");
    }
    let _ = writeln!(rd, "\\value{{{}}}", escape_rd_prose(&spec.returns));
    if !spec.examples.trim().is_empty() {
        let _ = writeln!(rd, "\\examples{{\n{}\n}}", spec.examples.trim());
    }
    rd
}

/// Renders a slice of [`FunctionDocSpec`]s into a combined Markdown API reference page.
///
/// # Arguments
/// * `module_title` - Package or script heading.
/// * `specs` - Ordered documented functions.
///
/// # Returns
/// `GitHub`-Flavored Markdown string.
#[must_use]
pub fn render_specs_to_markdown(module_title: &str, specs: &[FunctionDocSpec]) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# `{module_title}` API Reference\n");
    for spec in specs {
        let _ = writeln!(md, "## `{}` — {}\n", spec.name, spec.title);
        let _ = writeln!(md, "{}\n", spec.description);
        let _ = writeln!(md, "```r\n{}\n```\n", spec.usage);
        if !spec.params.is_empty() {
            md.push_str("### Arguments\n\n");
            for (pname, pdesc) in &spec.params {
                let _ = writeln!(md, "- **`{pname}`**: {pdesc}");
            }
            md.push('\n');
        }
        let _ = writeln!(md, "### Returns\n\n{}\n", spec.returns);
        if !spec.examples.trim().is_empty() {
            let _ = writeln!(md, "### Examples\n\n```r\n{}\n```\n", spec.examples.trim());
        }
    }
    md
}

/// Parses `r_source` (from `display_name`), verifies 100% `#'` `@param` and `@returns` coverage
/// across all top-level function definitions, and appends validated [`FunctionDocSpec`]s to `out_specs`.
///
/// # Arguments
/// * `display_name` - Human-readable `.R` file path for diagnostics.
/// * `r_source` - UTF-8 R source text.
/// * `out_specs` - Accumulator for verified function documentation specs.
///
/// # Returns
/// `Ok(())` when all top-level functions satisfy 100% `@param` and `@returns` coverage.
///
/// # Errors
/// Returns [`RookError`] on R syntax errors or missing docblocks / `@param` / `@returns` tags.
pub fn extract_verified_file_docs(
    display_name: &str,
    r_source: &str,
    out_specs: &mut Vec<FunctionDocSpec>,
) -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, r_source, &mut interner)?;
    let source_lines: Vec<&str> = r_source.lines().collect();

    let mut line_starts = vec![0_usize];
    for (idx, b) in r_source.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(idx.saturating_add(1));
        }
    }

    for (stmt_span, enode) in ast.top_stmts.iter().filter_map(|&sid| {
        ast.arena
            .stmt(sid)
            .ok()
            .and_then(|s| ast.arena.expr(s.expr).ok().map(|e| (s.span, e)))
    }) {
        let ExprKind::Assign { op, lhs, rhs } = enode.kind else {
            continue;
        };
        let (target_eid, val_eid) = if op.is_rightward() {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };
        let Some((&ExprKind::Ident { sym: fn_sym, .. }, ExprKind::Lambda { params, .. })) = ast
            .arena
            .expr(target_eid)
            .ok()
            .zip(ast.arena.expr(val_eid).ok())
            .map(|(t, v)| (&t.kind, &v.kind))
        else {
            continue;
        };

        let fn_name = interner.resolve(fn_sym).unwrap_or("fn").to_owned();
        let def_byte = stmt_span.start().as_usize();
        let def_line_0 = line_starts
            .partition_point(|&start| start <= def_byte)
            .saturating_sub(1);

        let Some(roxy) = extract_preceding_roxygen(&source_lines, def_line_0) else {
            return Err(driver_err(
                "rook",
                format!(
                    "{display_name}: function '{fn_name}' is missing a preceding `#'` docblock"
                ),
            ));
        };
        out_specs.push(build_verified_fn_doc_spec(
            (display_name, r_source, &ast, &interner),
            fn_name,
            params,
            roxy,
        )?);
    }
    Ok(())
}

/// Validates a parsed `#'` roxygen block against `params` and constructs a [`FunctionDocSpec`].
///
/// # Arguments
/// * `ctx` - `(display_name, r_source, ast, interner)` borrowed file parsing context.
/// * `fn_name` - Top-level function name.
/// * `params` - Formal parameter IDs from the lambda AST node.
/// * `roxy` - Parsed preceding [`RawRoxygenBlock`].
///
/// # Returns
/// Verified [`FunctionDocSpec`].
///
/// # Errors
/// Returns [`RookError`] when `@title`/summary, `@param`, or `@returns` is missing.
fn build_verified_fn_doc_spec(
    ctx: (&str, &str, &rook_ast::AstModule, &SymbolInterner),
    fn_name: String,
    params: &[rook_core::ParamId],
    roxy: RawRoxygenBlock,
) -> RookResult<FunctionDocSpec> {
    let (display_name, r_source, ast, interner) = ctx;
    let title = roxy
        .explicit_title
        .or_else(|| roxy.intro_lines.first().cloned())
        .unwrap_or_default();
    if title.is_empty() {
        return Err(driver_err(
            "rook",
            format!(
                "{display_name}: function '{fn_name}' docblock is missing a summary or `@title`"
            ),
        ));
    }
    let description = roxy.explicit_desc.unwrap_or_else(|| {
        if roxy.intro_lines.len() > 1 {
            roxy.intro_lines.get(1..).unwrap_or_default().join(" ")
        } else {
            title.clone()
        }
    });

    let mut formal_labels = Vec::with_capacity(params.len());
    let mut verified_params = Vec::with_capacity(params.len());
    for pnode in params.iter().filter_map(|&pid| ast.arena.param(pid).ok()) {
        let pname = match pnode.name {
            ParamName::Named { sym, .. } => interner.resolve(sym).unwrap_or("arg").to_owned(),
            ParamName::Ellipsis => "...".to_owned(),
            ParamName::DotDotN(k) => format!("..{k}"),
        };
        let Some(pdesc) = roxy.params.get(&pname) else {
            return Err(driver_err(
                "rook",
                format!(
                    "{display_name}: function '{fn_name}' is missing `@param {pname}` documentation"
                ),
            ));
        };
        let usage_slot = pnode
            .default
            .and_then(|def_eid| ast.arena.expr(def_eid).ok())
            .map_or_else(
                || pname.clone(),
                |def_node| {
                    let start = def_node.span.start().as_usize();
                    let end = def_node.span.end().as_usize();
                    let raw_def = r_source.get(start..end).unwrap_or("NULL").trim();
                    format!("{pname} = {raw_def}")
                },
            );
        formal_labels.push(usage_slot);
        verified_params.push((pname, pdesc.clone()));
    }

    let Some(returns_doc) = roxy.returns else {
        return Err(driver_err(
            "rook",
            format!("{display_name}: function '{fn_name}' is missing `@returns` documentation"),
        ));
    };

    Ok(FunctionDocSpec {
        usage: format!("{fn_name}({})", formal_labels.join(", ")),
        name: fn_name,
        title,
        description,
        params: verified_params,
        returns: returns_doc,
        examples: roxy.example_lines.join("\n"),
    })
}

/// Reads UTF-8 text from `path`, attaching `path` context to any [`RookError::Io`] failure.
///
/// # Arguments
/// * `path` - Source file path to read.
///
/// # Returns
/// Owned UTF-8 string contents.
///
/// # Errors
/// Returns [`RookError::Io`] when `path` cannot be read.
fn read_text_file(path: &Path) -> RookResult<String> {
    fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))
}

/// Writes UTF-8 `content` to `path`, attaching `path` context to any [`RookError::Io`] failure.
///
/// # Arguments
/// * `path` - Destination file path.
/// * `content` - UTF-8 text payload to write.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`RookError::Io`] when `path` cannot be written.
fn write_text_file(path: &Path, content: &str) -> RookResult<()> {
    fs::write(path, content).map_err(|e| RookError::io_with_path(path, e))
}

/// Generates `.Rd` manual pages and Markdown API reference documentation for `<pkg_or_file.R>`.
///
/// # Arguments
/// * `target` - Path to either a source package directory (containing `R/*.R`) or a single `.R` file.
///
/// # Returns
/// [`GeneratedDocsReport`] containing verified `.Rd` pages and Markdown documentation.
///
/// # Errors
/// Propagates I/O errors, R syntax errors, missing `#' @param`/`@returns` violations, or `.Rd` validation errors.
pub fn generate_docs_for_target(target: &Path) -> RookResult<GeneratedDocsReport> {
    let mut specs = Vec::new();
    let module_title = if target.is_dir() {
        let desc_path = target.join("DESCRIPTION");
        let pkg_title = fs::read_to_string(&desc_path).ok().and_then(|txt| {
            txt.lines().find_map(|line| {
                line.strip_prefix("Package:")
                    .map(|rest| rest.trim().to_owned())
            })
        });
        let resolved_title = pkg_title.unwrap_or_else(|| {
            target
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("package")
                .to_owned()
        });
        let r_dir = target.join("R");
        let mut r_files: Vec<PathBuf> = fs::read_dir(&r_dir)
            .map_err(|e| RookError::io_with_path(&r_dir, e))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("R"))
            .collect();
        r_files.sort();
        if r_files.is_empty() {
            return Err(driver_err(
                "rook",
                format!("no R/*.R files found inside package '{}'", target.display()),
            ));
        }
        for rf in &r_files {
            let src = read_text_file(rf)?;
            extract_verified_file_docs(&rf.to_string_lossy(), &src, &mut specs)?;
        }
        resolved_title
    } else {
        let src = read_text_file(target)?;
        extract_verified_file_docs(&target.to_string_lossy(), &src, &mut specs)?;
        target
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("module")
            .to_owned()
    };

    if specs.is_empty() {
        return Err(driver_err(
            "rook",
            format!(
                "no top-level documented functions found in '{}'",
                target.display()
            ),
        ));
    }

    let mut rd_pages = Vec::with_capacity(specs.len());
    for spec in &specs {
        let rd_text = render_spec_to_rd(spec);
        rd_pages.push((spec.name.clone(), rd_text));
    }
    let markdown = render_specs_to_markdown(&module_title, &specs);

    Ok(GeneratedDocsReport {
        module_title,
        rd_pages,
        markdown,
    })
}

/// Executes `rook doc <pkg_or_file.R> [-o <out_dir>]`, writing `.Rd` + `API.md` artifacts or printing to `out_writer`.
///
/// # Arguments
/// * `target` - Package directory or `.R` file path.
/// * `output_dir` - Optional destination directory (`-o <dir>`).
/// * `out_writer` - Standard output stream.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates doc coverage errors, `.Rd` syntax errors, or filesystem write errors.
pub fn execute_doc_command(
    target: &Path,
    output_dir: Option<&Path>,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let report = generate_docs_for_target(target)?;
    let effective_out = output_dir.or_else(|| target.is_dir().then_some(target));
    if let Some(base_dir) = effective_out {
        let man_dir = if target.is_dir() {
            base_dir.join("man")
        } else {
            base_dir.to_path_buf()
        };
        fs::create_dir_all(&man_dir).map_err(|e| RookError::io_with_path(&man_dir, e))?;
        for (topic, rd_txt) in &report.rd_pages {
            let rd_path = man_dir.join(format!("{topic}.Rd"));
            write_text_file(&rd_path, rd_txt)?;
        }
        let md_path = base_dir.join("API.md");
        write_text_file(&md_path, &report.markdown)?;
        writeln!(
            out_writer,
            "rook doc ok: generated {} .Rd topic(s) and '{}'",
            report.rd_pages.len(),
            md_path.display()
        )
        .map_err(RookError::from)
    } else {
        out_writer
            .write_all(report.markdown.as_bytes())
            .map_err(RookError::from)
    }
}
