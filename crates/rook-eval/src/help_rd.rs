// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `.Rd` documentation parser, renderers, and interactive help builtins (`rook-eval::help_rd`).
//!
//! Implements Phase 14.1 of `rook`:
//! - Strongly-typed recursive-descent `.Rd` parser producing [`crate::help_rd::RdDocument`] ASTs and raising
//!   [`rook_error::RookError::RdSyntaxInvalid`] (`E1603`) on malformed tags, unbalanced braces, or missing
//!   mandatory `\name` / `\title` headers.
//! - Clean ASCII/ANSI terminal renderer ([`crate::help_rd::render_rd_to_txt`]) and standalone HTML5 renderer
//!   ([`crate::help_rd::render_rd_to_html`]).
//! - Interactive help & introspection builtins (`?`, `??`, `help`, `help.search`, `apropos`,
//!   `find`, `args`, `example`, `Rd2txt`, `Rd2HTML`).

use crate::builtins::all_base_builtin_names;
use crate::coerce::{to_chr_vec, to_lgl_vec};
use crate::dataframe::{RowCount, RowNamesStorage, build_data_frame_rval};
use crate::std_packages::StdPackageKind;
use crate::value::{
    AtomicStorage, ClosureVal, EvalOutput, FlowResult, FormalSpec, LangCall, RVal, rt_err,
};
use crate::vm::{VarSlot, Vm};
use core::fmt::Write as _;
use rook_core::{FileId, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt::{RegexEngineMode, RegexMatchFlags};
use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;

/// Inline or block AST node inside a parsed `.Rd` section body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RdNode {
    /// Unformatted text run (unescaped `\{`, `\}`, `\%`, `\\`).
    Text(
        /// Decoded literal text.
        String,
    ),
    /// `\code{...}` inline or preformatted R code span.
    Code(
        /// Nested child nodes.
        Vec<Self>,
    ),
    /// `\link{target}` or `\link[pkg]{target}` cross-reference.
    Link {
        /// Optional `[pkg]` package specifier.
        pkg: Option<String>,
        /// Linked topic identifier.
        target: String,
    },
    /// `\item{label}{description}` two-argument entry inside `\arguments{}` or `\value{}`.
    Item {
        /// Item parameter/field label nodes.
        label: Vec<Self>,
        /// Item description body nodes.
        body: Vec<Self>,
    },
    /// `\dontrun{...}` or `\donttest{...}` example region skipped unless `run.dontrun = TRUE`.
    DontRun(
        /// Nested example nodes.
        Vec<Self>,
    ),
    /// Generic inline `.Rd` macro (`\emph{...}`, `\strong{...}`, `\pkg{...}`, `\R`, `\dots`).
    Macro {
        /// Macro name without leading backslash.
        tag: String,
        /// Zero or more `{...}` argument node lists.
        args: Vec<Vec<Self>>,
    },
}

/// Documented parameter entry extracted from `\arguments{\item{name}{description}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RdArgumentItem {
    /// Parameter name(s) rendered from `\item{label}{...}`.
    pub name: String,
    /// Parameter description nodes.
    pub description: Vec<RdNode>,
}

/// Strongly-typed parsed `.Rd` manual page AST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RdDocument {
    /// Canonical `\name{...}` topic identifier.
    pub name: String,
    /// Exported `\alias{...}` lookup keys (always includes `name` if no explicit `\alias` is given).
    pub aliases: Vec<String>,
    /// One-line `\title{...}` summary.
    pub title: String,
    /// `\description{...}` body nodes.
    pub description: Vec<RdNode>,
    /// `\usage{...}` R synopsis nodes.
    pub usage: Vec<RdNode>,
    /// Ordered `\arguments{\item{...}{...}}` entries.
    pub arguments: Vec<RdArgumentItem>,
    /// `\details{...}` extended explanation nodes.
    pub details: Vec<RdNode>,
    /// `\value{...}` return-value nodes.
    pub value: Vec<RdNode>,
    /// `\seealso{...}` cross-reference nodes.
    pub seealso: Vec<RdNode>,
    /// `\examples{...}` executable R code nodes.
    pub examples: Vec<RdNode>,
}

/// Byte cursor tracking 1-based source line numbers across `.Rd` input.
struct RdCursor<'a> {
    /// Logical `.Rd` filename or topic label for [`RookError::RdSyntaxInvalid`].
    source_name: &'a str,
    /// Comment-stripped `.Rd` input string (preserving `\n` line breaks).
    src: &'a str,
    /// Current UTF-8 byte offset in `src`.
    pos: usize,
    /// Current 1-based line number.
    line: u32,
}

impl<'a> RdCursor<'a> {
    /// Constructs a new [`RdCursor`] positioned at line 1, byte 0.
    ///
    /// # Arguments
    /// * `source_name` - Filename or logical label.
    /// * `src` - Comment-stripped `.Rd` text.
    ///
    /// # Returns
    /// Initialized [`RdCursor`].
    const fn new(source_name: &'a str, src: &'a str) -> Self {
        Self {
            source_name,
            src,
            pos: 0,
            line: 1,
        }
    }

    /// Builds an `E1603` [`RookError::RdSyntaxInvalid`] at `at_line`.
    ///
    /// # Arguments
    /// * `at_line` - 1-based offending line number.
    /// * `reason` - Human-readable syntax failure explanation.
    ///
    /// # Returns
    /// [`RookError::RdSyntaxInvalid`].
    fn syntax_err(&self, at_line: u32, reason: impl Into<String>) -> RookError {
        RookError::RdSyntaxInvalid {
            source_name: self.source_name.to_owned(),
            line: at_line,
            reason: reason.into(),
        }
    }

    /// Peeks the next `char` at `self.pos` without advancing.
    ///
    /// # Returns
    /// `Some(char)` or `None` at `EOF`.
    fn peek_char(&self) -> Option<char> {
        self.src.get(self.pos..).and_then(|s| s.chars().next())
    }

    /// Consumes and returns the next `char`, incrementing `self.line` on `'\n'`.
    ///
    /// # Returns
    /// `Some(char)` or `None` at `EOF`.
    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos = self.pos.saturating_add(ch.len_utf8());
        if ch == '\n' {
            self.line = self.line.saturating_add(1);
        }
        Some(ch)
    }

    /// Skips horizontal and vertical ASCII whitespace while updating `self.line`.
    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek_char() {
            if ch.is_ascii_whitespace() {
                let _ = self.next_char();
            } else {
                break;
            }
        }
    }

    /// Parses a macro tag identifier immediately after `\` (`[A-Za-z][A-Za-z0-9._]*`).
    ///
    /// # Arguments
    /// * `slash_line` - 1-based line where `\` appeared.
    ///
    /// # Returns
    /// Non-empty macro tag string.
    ///
    /// # Errors
    /// Returns [`RookError::RdSyntaxInvalid`] (`E1603`) if `\` is not followed by an ASCII letter.
    fn parse_macro_tag(&mut self, slash_line: u32) -> RookResult<String> {
        let Some(first) = self.peek_char() else {
            return Err(self.syntax_err(slash_line, "dangling '\\' at end of .Rd input"));
        };
        if !first.is_ascii_alphabetic() {
            return Err(
                self.syntax_err(slash_line, format!("invalid .Rd macro escape '\\{first}'"))
            );
        }
        let mut tag = String::new();
        while let Some(ch) = self.peek_char() {
            if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' {
                tag.push(ch);
                let _ = self.next_char();
            } else {
                break;
            }
        }
        Ok(tag)
    }

    /// Parses an optional `[pkg]` bracketed option immediately following `\link`.
    ///
    /// # Returns
    /// `Ok(Some(opt))` when `[...]` is present, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Returns [`RookError::RdSyntaxInvalid`] (`E1603`) if `[` is unclosed.
    fn parse_optional_bracket(&mut self) -> RookResult<Option<String>> {
        if self.peek_char() != Some('[') {
            return Ok(None);
        }
        let open_line = self.line;
        let _ = self.next_char();
        let mut opt = String::new();
        while let Some(ch) = self.next_char() {
            if ch == ']' {
                return Ok(Some(opt.trim().to_owned()));
            }
            opt.push(ch);
        }
        Err(self.syntax_err(open_line, "unclosed '[' option bracket in .Rd macro"))
    }

    /// Parses a mandatory `{...}` braced node sequence.
    ///
    /// # Arguments
    /// * `macro_name` - Enclosing macro tag for error reporting.
    /// * `verbatim_mode` - When `true` (`\usage`, `\examples`, `\code`), preserves unknown `{...}` blocks as literal R braces!
    ///
    /// # Returns
    /// Parsed child [`RdNode`] vector.
    ///
    /// # Errors
    /// Returns [`RookError::RdSyntaxInvalid`] (`E1603`) if `{` is missing or unclosed before `EOF`.
    fn parse_braced_group(
        &mut self,
        macro_name: &str,
        verbatim_mode: bool,
    ) -> RookResult<Vec<RdNode>> {
        self.skip_ws();
        let open_line = self.line;
        if self.peek_char() != Some('{') {
            return Err(self.syntax_err(open_line, format!("expected '{{' after '\\{macro_name}'")));
        }
        let _ = self.next_char();
        let nodes = self.parse_nodes_until_close_brace(open_line, verbatim_mode)?;
        Ok(nodes)
    }

    /// Parses [`RdNode`] items until the matching closing `}` for the `{` opened at `open_line`.
    ///
    /// # Arguments
    /// * `open_line` - 1-based line number of the opening `{`.
    /// * `verbatim_mode` - Whether literal R `{ ... }` blocks inside code/examples are preserved as text.
    ///
    /// # Returns
    /// Parsed [`RdNode`] list.
    ///
    /// # Errors
    /// Returns [`RookError::RdSyntaxInvalid`] (`E1603`) on unclosed `{` or malformed nested macro.
    fn parse_nodes_until_close_brace(
        &mut self,
        open_line: u32,
        verbatim_mode: bool,
    ) -> RookResult<Vec<RdNode>> {
        let mut nodes = Vec::new();
        let mut text_buf = String::new();

        while let Some(ch) = self.next_char() {
            match ch {
                '}' => {
                    if !text_buf.is_empty() {
                        nodes.push(RdNode::Text(text_buf));
                    }
                    return Ok(nodes);
                }
                '{' => {
                    let inner_line = self.line;
                    let inner = self.parse_nodes_until_close_brace(inner_line, verbatim_mode)?;
                    if verbatim_mode {
                        text_buf.push('{');
                        text_buf.push_str(&flatten_nodes_raw(&inner, true));
                        text_buf.push('}');
                    } else {
                        if !text_buf.is_empty() {
                            nodes.push(RdNode::Text(core::mem::take(&mut text_buf)));
                        }
                        nodes.extend(inner);
                    }
                }
                '\\' => {
                    let slash_line = self.line;
                    if let Some(esc) = self.peek_char()
                        && matches!(esc, '{' | '}' | '%' | '\\')
                    {
                        let _ = self.next_char();
                        text_buf.push(esc);
                        continue;
                    }
                    if !text_buf.is_empty() {
                        nodes.push(RdNode::Text(core::mem::take(&mut text_buf)));
                    }
                    let tag = self.parse_macro_tag(slash_line)?;
                    let node = self.parse_inline_macro(&tag)?;
                    nodes.push(node);
                }
                other => text_buf.push(other),
            }
        }
        Err(self.syntax_err(open_line, "unclosed '{' brace in .Rd document"))
    }

    /// Parses an inline `.Rd` macro after its `tag` name has been read.
    ///
    /// # Arguments
    /// * `tag` - Macro name without leading `\`.
    ///
    /// # Returns
    /// Constructed [`RdNode`].
    ///
    /// # Errors
    /// Propagates [`RookError::RdSyntaxInvalid`] on malformed macro arguments.
    fn parse_inline_macro(&mut self, tag: &str) -> RookResult<RdNode> {
        match tag {
            "code" => {
                let inner = self.parse_braced_group("code", true)?;
                Ok(RdNode::Code(inner))
            }
            "link" => {
                let pkg = self.parse_optional_bracket()?;
                let inner = self.parse_braced_group("link", false)?;
                let target = flatten_nodes_plain(&inner).trim().to_owned();
                Ok(RdNode::Link { pkg, target })
            }
            "dontrun" | "donttest" => {
                let inner = self.parse_braced_group(tag, true)?;
                Ok(RdNode::DontRun(inner))
            }
            "item" => {
                self.skip_ws();
                if self.peek_char() == Some('{') {
                    let label = self.parse_braced_group("item", false)?;
                    let body = self.parse_braced_group("item", false)?;
                    Ok(RdNode::Item { label, body })
                } else {
                    Ok(RdNode::Macro {
                        tag: "item".to_owned(),
                        args: Vec::new(),
                    })
                }
            }
            "R" => Ok(RdNode::Text("R".to_owned())),
            "dots" | "ldots" => Ok(RdNode::Text("...".to_owned())),
            other => {
                let mut args = Vec::new();
                while self.peek_char() == Some('{') {
                    args.push(self.parse_braced_group(other, false)?);
                }
                Ok(RdNode::Macro {
                    tag: other.to_owned(),
                    args,
                })
            }
        }
    }
}

/// Strips unescaped `% ...` `.Rd` comments while preserving `\n` line numbers and `\%` escapes.
///
/// # Arguments
/// * `raw_rd` - Raw `.Rd` file text.
///
/// # Returns
/// Comment-stripped `.Rd` string with identical line numbering.
#[must_use]
pub fn strip_rd_comments(raw_rd: &str) -> String {
    let mut out = String::with_capacity(raw_rd.len());
    for line in raw_rd.split_inclusive('\n') {
        let mut chars = line.chars().peekable();
        let mut has_newline = false;
        while let Some(ch) = chars.next() {
            if ch == '\n' {
                has_newline = true;
                break;
            }
            if ch == '\\' {
                out.push('\\');
                if let Some(&next_ch) = chars.peek()
                    && next_ch != '\n'
                {
                    out.push(next_ch);
                    let _ = chars.next();
                }
            } else if ch == '%' {
                has_newline = line.ends_with('\n');
                break;
            } else {
                out.push(ch);
            }
        }
        if has_newline {
            out.push('\n');
        }
    }
    out
}

/// Parses a complete `.Rd` documentation source buffer into a strongly-typed [`RdDocument`].
///
/// # Arguments
/// * `source_name` - Filename or topic identifier reported in [`RookError::RdSyntaxInvalid`].
/// * `rd_src` - UTF-8 `.Rd` source text.
///
/// # Returns
/// Validated [`RdDocument`] AST.
///
/// # Errors
/// Returns [`RookError::RdSyntaxInvalid`] (`E1603`) on malformed tags, unbalanced braces, stray
/// top-level tokens, or missing mandatory `\name{...}` / `\title{...}` sections.
#[allow(clippy::too_many_lines)]
pub fn parse_rd_document(source_name: &str, rd_src: &str) -> RookResult<RdDocument> {
    let stripped = strip_rd_comments(rd_src);
    let mut cur = RdCursor::new(source_name, &stripped);

    let mut name: Option<String> = None;
    let mut aliases = Vec::new();
    let mut title: Option<String> = None;
    let mut description = Vec::new();
    let mut usage = Vec::new();
    let mut arguments = Vec::new();
    let mut details = Vec::new();
    let mut value = Vec::new();
    let mut seealso = Vec::new();
    let mut examples = Vec::new();

    loop {
        cur.skip_ws();
        let Some(ch) = cur.peek_char() else {
            break;
        };
        let tok_line = cur.line;
        if ch != '\\' {
            return Err(cur.syntax_err(
                tok_line,
                format!("unexpected top-level character '{ch}' (expected '\\section{{...}}')"),
            ));
        }
        let _ = cur.next_char();
        let sec_tag = cur.parse_macro_tag(tok_line)?;
        let is_verbatim = matches!(sec_tag.as_str(), "usage" | "examples");
        let body = cur.parse_braced_group(&sec_tag, is_verbatim)?;

        match sec_tag.as_str() {
            "name" => {
                let n = flatten_nodes_plain(&body).trim().to_owned();
                if !n.is_empty() {
                    name = Some(n);
                }
            }
            "alias" => {
                let a = flatten_nodes_plain(&body).trim().to_owned();
                if !a.is_empty() {
                    aliases.push(a);
                }
            }
            "title" => {
                let t = flatten_nodes_plain(&body)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if !t.is_empty() {
                    title = Some(t);
                }
            }
            "description" => description.extend(body),
            "usage" => usage.extend(body),
            "arguments" => {
                for node in body {
                    if let RdNode::Item {
                        label,
                        body: item_desc,
                    } = node
                    {
                        arguments.push(RdArgumentItem {
                            name: flatten_nodes_plain(&label).trim().to_owned(),
                            description: item_desc,
                        });
                    }
                }
            }
            "details" => details.extend(body),
            "value" => value.extend(body),
            "seealso" => seealso.extend(body),
            "examples" => examples.extend(body),
            "keyword" | "concept" | "docType" | "encoding" => {}
            unknown => {
                return Err(cur.syntax_err(
                    tok_line,
                    format!("unrecognized top-level .Rd section '\\{unknown}'"),
                ));
            }
        }
    }

    let Some(doc_name) = name else {
        return Err(RookError::RdSyntaxInvalid {
            source_name: source_name.to_owned(),
            line: 1,
            reason: "missing mandatory \\name{...} section".to_owned(),
        });
    };
    let Some(doc_title) = title else {
        return Err(RookError::RdSyntaxInvalid {
            source_name: source_name.to_owned(),
            line: 1,
            reason: "missing mandatory \\title{...} section".to_owned(),
        });
    };
    if aliases.is_empty() {
        aliases.push(doc_name.clone());
    }

    Ok(RdDocument {
        name: doc_name,
        aliases,
        title: doc_title,
        description,
        usage,
        arguments,
        details,
        value,
        seealso,
        examples,
    })
}

/// Flattens [`RdNode`] slices into plain unformatted text.
///
/// # Arguments
/// * `nodes` - Slice of [`RdNode`] AST elements.
///
/// # Returns
/// Concatenated plain-text representation.
#[must_use]
pub fn flatten_nodes_plain(nodes: &[RdNode]) -> String {
    render_nodes_txt(nodes, false)
}

/// Flattens [`RdNode`] slices into raw executable R source code, optionally including `\dontrun{}`.
///
/// # Arguments
/// * `nodes` - Slice of [`RdNode`] elements (typically `doc.examples` or `doc.usage`).
/// * `include_dontrun` - Whether `RdNode::DontRun` blocks are emitted (`true`) or omitted (`false`).
///
/// # Returns
/// Extracted R source code string.
#[must_use]
pub fn flatten_nodes_raw(nodes: &[RdNode], include_dontrun: bool) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            RdNode::Text(s) => out.push_str(s),
            RdNode::Code(inner) => out.push_str(&flatten_nodes_raw(inner, include_dontrun)),
            RdNode::Link { target, .. } => out.push_str(target),
            RdNode::Item { label, body } => {
                out.push_str(&flatten_nodes_raw(label, include_dontrun));
                out.push_str(": ");
                out.push_str(&flatten_nodes_raw(body, include_dontrun));
            }
            RdNode::DontRun(inner) => {
                if include_dontrun {
                    out.push_str(&flatten_nodes_raw(inner, true));
                }
            }
            RdNode::Macro { args, .. } => {
                for arg in args {
                    out.push_str(&flatten_nodes_raw(arg, include_dontrun));
                }
            }
        }
    }
    out
}

/// Extracts executable R example lines from `doc.examples`.
///
/// # Arguments
/// * `doc` - Parsed [`RdDocument`].
/// * `run_dontrun` - When `true`, includes `\dontrun{...}` / `\donttest{...}` blocks.
///
/// # Returns
/// Trimmed R source string ready for [`crate::RSession::eval_source`].
#[must_use]
pub fn extract_rd_examples_r(doc: &RdDocument, run_dontrun: bool) -> String {
    flatten_nodes_raw(&doc.examples, run_dontrun)
        .trim()
        .to_owned()
}

/// Renders inline [`RdNode`] slices for terminal display (`ASCII` or `ANSI`).
///
/// # Arguments
/// * `nodes` - Slice of [`RdNode`] elements.
/// * `ansi` - When `true`, wraps `\code{...}` spans in ANSI bold escapes.
///
/// # Returns
/// Rendered terminal text fragment.
#[must_use]
fn render_nodes_txt(nodes: &[RdNode], ansi: bool) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            RdNode::Text(s) => out.push_str(s),
            RdNode::Code(inner) => {
                let inner_txt = render_nodes_txt(inner, false);
                if ansi {
                    let _ = write!(out, "\x1b[1m{inner_txt}\x1b[0m");
                } else {
                    let _ = write!(out, "'{inner_txt}'");
                }
            }
            RdNode::Link { pkg, target } => {
                let label = pkg
                    .as_ref()
                    .map_or_else(|| target.clone(), |p| format!("{p}::{target}"));
                out.push_str(&label);
            }
            RdNode::Item { label, body } => {
                let lbl = render_nodes_txt(label, ansi).trim().to_owned();
                let bdy = render_nodes_txt(body, ansi).trim().to_owned();
                let _ = writeln!(out, "\n  {lbl}: {bdy}");
            }
            RdNode::DontRun(inner) => {
                let inner_txt = flatten_nodes_raw(inner, true);
                out.push_str("## Not run:\n");
                for line in inner_txt.trim().lines() {
                    let _ = writeln!(out, "## {line}");
                }
                out.push_str("## End(Not run)\n");
            }
            RdNode::Macro { tag, args } => {
                if tag == "item" {
                    out.push_str("\n  * ");
                }
                for arg in args {
                    out.push_str(&render_nodes_txt(arg, ansi));
                }
            }
        }
    }
    out
}

/// Renders an [`RdDocument`] to a clean GNU R-compatible plain-text or ANSI terminal manual page.
///
/// # Arguments
/// * `doc` - Parsed [`RdDocument`].
/// * `package` - Optional owning package name (`"base"`, `"stats"`, etc.).
/// * `ansi` - When `true`, formats section headers with ANSI underline/bold codes.
///
/// # Returns
/// Multi-line formatted manual page text.
#[must_use]
pub fn render_rd_to_txt(doc: &RdDocument, package: Option<&str>, ansi: bool) -> String {
    let mut out = String::new();
    let pkg_tag = package
        .filter(|p| !p.is_empty())
        .map_or_else(|| "R Documentation".to_owned(), |p| format!("package:{p}"));
    let _ = writeln!(out, "{:<24}{:>32}\n", doc.name, pkg_tag);

    let write_heading = |buf: &mut String, title: &str| {
        if ansi {
            let _ = writeln!(buf, "\x1b[1;4m{title}\x1b[0m\n");
        } else {
            let _ = writeln!(buf, "{title}:\n");
        }
    };

    let _ = writeln!(out, "{}\n", doc.title);

    if !doc.description.is_empty() {
        write_heading(&mut out, "Description");
        let desc = render_nodes_txt(&doc.description, ansi);
        let _ = writeln!(out, "  {}\n", desc.trim());
    }
    if !doc.usage.is_empty() {
        write_heading(&mut out, "Usage");
        let usg = flatten_nodes_raw(&doc.usage, true);
        for line in usg.trim().lines() {
            let _ = writeln!(out, "  {line}");
        }
        out.push('\n');
    }
    if !doc.arguments.is_empty() {
        write_heading(&mut out, "Arguments");
        for item in &doc.arguments {
            let desc = render_nodes_txt(&item.description, ansi);
            let compact = desc.split_whitespace().collect::<Vec<_>>().join(" ");
            let _ = writeln!(out, "  {:<14} {}", format!("{}:", item.name), compact);
        }
        out.push('\n');
    }
    if !doc.details.is_empty() {
        write_heading(&mut out, "Details");
        let det = render_nodes_txt(&doc.details, ansi);
        let _ = writeln!(out, "  {}\n", det.trim());
    }
    if !doc.value.is_empty() {
        write_heading(&mut out, "Value");
        let val = render_nodes_txt(&doc.value, ansi);
        let _ = writeln!(out, "  {}\n", val.trim());
    }
    if !doc.seealso.is_empty() {
        write_heading(&mut out, "See Also");
        let see = render_nodes_txt(&doc.seealso, ansi);
        let _ = writeln!(out, "  {}\n", see.trim());
    }
    if !doc.examples.is_empty() {
        write_heading(&mut out, "Examples");
        let ex = render_nodes_txt(&doc.examples, false);
        for line in ex.trim().lines() {
            let _ = writeln!(out, "  {line}");
        }
    }
    out
}

/// Escapes `&`, `<`, `>`, and `"` for safe HTML5 text and attribute emission.
///
/// # Arguments
/// * `raw` - Unescaped UTF-8 text.
///
/// # Returns
/// HTML-escaped string.
#[must_use]
pub fn html_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

/// Renders inline [`RdNode`] slices into HTML5 markup.
///
/// # Arguments
/// * `nodes` - Slice of [`RdNode`] elements.
///
/// # Returns
/// HTML5 fragment string.
#[must_use]
fn render_nodes_html(nodes: &[RdNode]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            RdNode::Text(s) => out.push_str(&html_escape(s)),
            RdNode::Code(inner) => {
                let _ = write!(out, "<code>{}</code>", render_nodes_html(inner));
            }
            RdNode::Link { pkg, target } => {
                let esc_t = html_escape(target);
                let label = pkg
                    .as_ref()
                    .map_or_else(|| esc_t.clone(), |p| format!("{}::{esc_t}", html_escape(p)));
                let _ = write!(out, "<a href=\"#{esc_t}\"><code>{label}</code></a>");
            }
            RdNode::Item { label, body } => {
                let _ = write!(
                    out,
                    "<dt><code>{}</code></dt><dd>{}</dd>",
                    render_nodes_html(label).trim(),
                    render_nodes_html(body).trim()
                );
            }
            RdNode::DontRun(inner) => {
                let raw = html_escape(flatten_nodes_raw(inner, true).trim());
                let _ = write!(out, "## Not run:\n{raw}\n## End(Not run)");
            }
            RdNode::Macro { tag, args } => {
                let joined: String = args.iter().map(|a| render_nodes_html(a)).collect();
                match tag.as_str() {
                    "emph" => {
                        let _ = write!(out, "<em>{joined}</em>");
                    }
                    "strong" | "bold" => {
                        let _ = write!(out, "<strong>{joined}</strong>");
                    }
                    _ => out.push_str(&joined),
                }
            }
        }
    }
    out
}

/// Renders an [`RdDocument`] into a standalone HTML5 reference document (`tools::Rd2HTML`).
///
/// # Arguments
/// * `doc` - Parsed [`RdDocument`].
/// * `package` - Optional owning package name.
///
/// # Returns
/// Complete `<!DOCTYPE html>` HTML5 document string.
#[must_use]
pub fn render_rd_to_html(doc: &RdDocument, package: Option<&str>) -> String {
    let pkg_label = package.filter(|p| !p.is_empty()).unwrap_or("R");
    let esc_name = html_escape(&doc.name);
    let esc_pkg = html_escape(pkg_label);
    let esc_title = html_escape(&doc.title);

    let mut html = String::new();
    let _ = writeln!(
        html,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\" />\n<title>R: {esc_title}</title>\n</head>\n<body>\n<main>"
    );
    let _ = writeln!(
        html,
        "<header><span>{esc_name} {{{esc_pkg}}}</span></header>\n<h2>{esc_title}</h2>"
    );

    if !doc.description.is_empty() {
        let _ = writeln!(
            html,
            "<h3>Description</h3>\n<p>{}</p>",
            render_nodes_html(&doc.description).trim()
        );
    }
    if !doc.usage.is_empty() {
        let usg = html_escape(flatten_nodes_raw(&doc.usage, true).trim());
        let _ = writeln!(html, "<h3>Usage</h3>\n<pre><code>{usg}</code></pre>");
    }
    if !doc.arguments.is_empty() {
        html.push_str("<h3>Arguments</h3>\n<dl>\n");
        for item in &doc.arguments {
            let _ = writeln!(
                html,
                "<dt><code>{}</code></dt><dd>{}</dd>",
                html_escape(&item.name),
                render_nodes_html(&item.description).trim()
            );
        }
        html.push_str("</dl>\n");
    }
    if !doc.details.is_empty() {
        let _ = writeln!(
            html,
            "<h3>Details</h3>\n<p>{}</p>",
            render_nodes_html(&doc.details).trim()
        );
    }
    if !doc.value.is_empty() {
        let _ = writeln!(
            html,
            "<h3>Value</h3>\n<p>{}</p>",
            render_nodes_html(&doc.value).trim()
        );
    }
    if !doc.seealso.is_empty() {
        let _ = writeln!(
            html,
            "<h3>See Also</h3>\n<p>{}</p>",
            render_nodes_html(&doc.seealso).trim()
        );
    }
    if !doc.examples.is_empty() {
        let ex = render_nodes_html(&doc.examples);
        let _ = writeln!(
            html,
            "<h3>Examples</h3>\n<pre><code>{}</code></pre>",
            ex.trim()
        );
    }
    html.push_str("</main>\n</body>\n</html>\n");
    html
}

/// Bundled clean-room `(package, raw_rd_source)` catalog entry.
struct BundledRdEntry {
    /// Owning standard package name.
    package: &'static str,
    /// Clean-room `.Rd` source text.
    rd_source: &'static str,
}

/// Clean-room `.Rd` reference pages bundled for R 4.6 standard packages.
const BUNDLED_STD_RD_CATALOG: &[BundledRdEntry] = &[
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{sum}
\alias{sum}
\title{Sum of Vector Elements}
\description{Computes the arithmetic sum of all values present in its input arguments.}
\usage{sum(..., na.rm = FALSE)}
\arguments{
  \item{...}{numeric, integer, complex, or logical vectors.}
  \item{na.rm}{logical scalar; should missing values (\code{NA} and \code{NaN}) be omitted?}
}
\value{Scalar integer or double sum (promoting integer overflow cleanly to double).}
\seealso{\code{\link{mean}}, \code{\link{prod}}}
\examples{
x <- sum(1L:5L)
y <- sum(c(10, NA), na.rm = TRUE)
\dontrun{
stop('skipped_dontrun_in_sum')
}
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{mean}
\alias{mean}
\title{Arithmetic Mean}
\description{Generic function computing the (optionally trimmed) arithmetic mean.}
\usage{mean(x, trim = 0, na.rm = FALSE, ...)}
\arguments{
  \item{x}{numeric, logical, complex, or Date/POSIXt vector.}
  \item{trim}{fraction (0 to 0.5) of observations trimmed from each end.}
  \item{na.rm}{logical evaluating whether \code{NA} elements are stripped prior to averaging.}
}
\value{Arithmetic mean of \code{x}.}
\seealso{\code{\link{sum}}, \code{\link[stats]{median}}}
\examples{
m <- mean(c(2, 4, 6, 8))
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{seq}
\alias{seq}
\alias{seq.int}
\title{Sequence Generation}
\description{Generates regular arithmetic sequences backed by O(1) compact ranges when unit-strided.}
\usage{seq(from = 1, to = 1, by = ((to - from)/(length.out - 1)), length.out = NULL)}
\arguments{
  \item{from}{starting value of the sequence.}
  \item{to}{end (maximal) value of the sequence.}
  \item{by}{step increment of the sequence.}
  \item{length.out}{desired non-negative sequence length.}
}
\value{Numeric or integer vector.}
\examples{
s <- seq(1L, 9L, by = 2L)
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{Tailcall}
\alias{Tailcall}
\title{R 4.4+ Explicit Tail-Call Trampoline}
\description{Invokes \code{FUN} in constant O(1) call-stack space via rook's tail-call trampoline.}
\usage{Tailcall(FUN, ...)}
\arguments{
  \item{FUN}{callable function or symbol.}
  \item{...}{forwarded arguments to \code{FUN}.}
}
\value{Result returned by the terminal tail call.}
\examples{
countdown <- function(n, acc = 0L) if (n <= 0L) acc else Tailcall(countdown, n - 1L, acc + n)
countdown(10L)
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{declare}
\alias{declare}
\title{R 4.4-4.6 Compiler Type and Shape Declarations}
\description{Communicates static type, shape, and \code{no_na} invariants to the rook optimizer.}
\usage{declare(...)}
\arguments{
  \item{...}{type or shape declaration clauses such as \code{type(x = double(n))}.}
}
\value{Invisible \code{NULL}.}
\examples{
fast_scale <- function(x) { declare(type(x = double(NA))); x * 2.0 }
fast_scale(c(1.5, 2.5))
}",
    },
    BundledRdEntry {
        package: "base",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{use}
\alias{use}
\title{R 4.5+ Granular Package Attachment}
\description{Attaches a package (or explicit \code{include.only} symbol subset) cleanly onto the search path.}
\usage{use(package, include.only)}
\arguments{
  \item{package}{character scalar naming the package to attach.}
  \item{include.only}{optional character vector restricting attached exports.}
}
\value{Invisible \code{TRUE}.}
\examples{
use('stats', c('rnorm', 'qnorm'))
}",
    },
    BundledRdEntry {
        package: "stats",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{rnorm}
\alias{rnorm}
\alias{dnorm}
\alias{pnorm}
\alias{qnorm}
\title{The Normal Distribution}
\description{Density, cumulative distribution, quantile function, and random variate generation for the Gaussian distribution.}
\usage{rnorm(n, mean = 0, sd = 1)}
\arguments{
  \item{n}{number of observations.}
  \item{mean}{vector of means.}
  \item{sd}{vector of standard deviations.}
}
\details{Uses rook's deterministic Mersenne-Twister + Inversion normal generator by default.}
\value{Numeric vector of length \code{n}.}
\seealso{\code{\link{lm}}, \code{\link{glm}}}
\examples{
set.seed(42L)
draws <- rnorm(4L, mean = 10, sd = 2)
}",
    },
    BundledRdEntry {
        package: "stats",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{lm}
\alias{lm}
\title{Fitting Linear Models}
\description{Fits linear regression models via QR decomposition overWilkinson-Rogers formulas.}
\usage{lm(formula, data, subset, weights)}
\arguments{
  \item{formula}{symbolic model description of class \code{formula}.}
  \item{data}{optional \code{data.frame} supplying model variables.}
  \item{subset}{optional row subset vector.}
  \item{weights}{optional non-negative observation weights.}
}
\value{An object of S3 class \code{lm}.}
\examples{
df <- data.frame(x = c(1, 2, 3, 4), y = c(3, 5, 7, 9))
fit <- lm(y ~ x, data = df)
}",
    },
    BundledRdEntry {
        package: "utils",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{help}
\alias{help}
\alias{?}
\alias{help.search}
\alias{example}
\title{Documentation and Example Execution}
\description{Queries clean-room \code{.Rd} reference pages and executes documented \code{\\examples} blocks.}
\usage{help(topic, package = NULL, help_type = 'text')}
\arguments{
  \item{topic}{symbol or character string naming the help topic.}
  \item{package}{optional character string restricting lookup to a single package.}
  \item{help_type}{output format: \code{'text'} or \code{'html'}.}
}
\value{Invisible character topic descriptor of class \code{help_files_with_topic}.}
\examples{
h <- help('sum', package = 'base')
}",
    },
    BundledRdEntry {
        package: "datasets",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{penguins}
\alias{penguins}
\title{Palmer Archipelago Antarctic Penguins (Clean-Room R 4.5+ Schema)}
\description{Clean-room 3-species Antarctic penguin morphometric tablebundled with rook.}
\usage{penguins}
\value{A \code{data.frame} with 36 rows and 8 variables.}
\examples{
nrow(penguins)
}",
    },
    BundledRdEntry {
        package: "tools",
        rd_source: r"% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
\name{Rd2txt}
\alias{Rd2txt}
\alias{Rd2HTML}
\title{Convert .Rd Documentation to Plain Text or HTML5}
\description{Parses an \code{.Rd} file or string into an \code{RdDocument} AST and renders terminal text or standalone HTML5.}
\usage{Rd2txt(Rd, out = '', package = '')}
\arguments{
  \item{Rd}{path to an \code{.Rd} file or raw \code{.Rd} markup string.}
  \item{out}{destination file path or \code{''} for standard output.}
  \item{package}{optional package header label.}
}
\value{Invisible rendered character scalar.}
\examples{
txt <- tools::Rd2txt('\\name{demo}\\title{Demo}\\description{Hi}')
}",
    },
];

/// Returns `true` when `name` is dispatched by [`Vm::eval_help_rd_builtin`].
///
/// # Arguments
/// * `name` - Builtin function identifier.
///
/// # Returns
/// `true` for Phase 14.1 help, introspection, and `.Rd` rendering builtins.
#[must_use]
pub fn is_help_rd_builtin(name: &str) -> bool {
    matches!(
        name,
        "help" | "help.search" | "apropos" | "find" | "args" | "example" | "Rd2txt" | "Rd2HTML"
    )
}

/// Returns default formal parameter lists for known `RVal::Builtin` primitives to power `args(fn)`.
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// Vector of [`FormalSpec`] descriptors.
#[must_use]
fn builtin_formal_params(name: &str) -> Vec<FormalSpec> {
    let mk_req = |n: &str| FormalSpec {
        name: n.to_owned(),
        default_expr: None,
        is_dots: n == "...",
    };
    let mk_opt = |n: &str, def: RVal| FormalSpec {
        name: n.to_owned(),
        default_expr: Some(def),
        is_dots: false,
    };
    match name {
        "sum" | "prod" | "min" | "max" | "range" => {
            vec![mk_req("..."), mk_opt("na.rm", RVal::scalar_bool(false))]
        }
        "mean" => vec![
            mk_req("x"),
            mk_opt("trim", RVal::scalar_dbl(RDouble::from_f64(0.0))),
            mk_opt("na.rm", RVal::scalar_bool(false)),
            mk_req("..."),
        ],
        "seq" | "seq.int" => {
            let one = RInteger::from_finite_i32(1).unwrap_or(RInteger::ZERO);
            vec![
                mk_opt("from", RVal::scalar_int(one)),
                mk_opt("to", RVal::scalar_int(one)),
                mk_opt("by", RVal::Null),
                mk_opt("length.out", RVal::Null),
                mk_opt("along.with", RVal::Null),
            ]
        }
        "rnorm" => vec![
            mk_req("n"),
            mk_opt("mean", RVal::scalar_dbl(RDouble::from_f64(0.0))),
            mk_opt("sd", RVal::scalar_dbl(RDouble::from_f64(1.0))),
        ],
        "help" => vec![
            mk_req("topic"),
            mk_opt("package", RVal::Null),
            mk_opt("help_type", RVal::scalar_str("text")),
        ],
        "example" => vec![
            mk_req("topic"),
            mk_opt("package", RVal::Null),
            mk_opt("run.dontrun", RVal::scalar_bool(false)),
        ],
        _ => vec![mk_req("...")],
    }
}

impl Vm {
    /// Collects all available `(package_name, RdDocument)` entries from the bundled standard catalog
    /// and any installed `<lib>/<pkg>/man/*.Rd` files in `self.vfs`.
    ///
    /// # Returns
    /// Deterministic vector of `(package_name, RdDocument)` pairs.
    #[must_use]
    pub fn collect_all_rd_documents(&self) -> Vec<(String, RdDocument)> {
        let mut docs: Vec<(String, RdDocument)> = BUNDLED_STD_RD_CATALOG
            .iter()
            .filter_map(|entry| {
                parse_rd_document(entry.package, entry.rd_source)
                    .ok()
                    .map(|parsed| (entry.package.to_owned(), parsed))
            })
            .collect();
        for lib_dir in &self.namespaces.lib_paths {
            for (pkg_name, is_dir) in self.io_host.vfs.list_dir(lib_dir) {
                if !is_dir {
                    continue;
                }
                let man_dir = format!("{lib_dir}/{pkg_name}/man");
                for (file_name, file_is_dir) in self.io_host.vfs.list_dir(&man_dir) {
                    if !file_is_dir
                        && Path::new(&file_name)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("Rd"))
                    {
                        let full_path = self
                            .io_host
                            .vfs
                            .resolve_path(&format!("{man_dir}/{file_name}"));
                        if let Some(doc) =
                            self.io_host
                                .vfs
                                .read_file(&full_path)
                                .ok()
                                .and_then(|raw_bytes| {
                                    parse_rd_document(
                                        &file_name,
                                        &String::from_utf8_lossy(&raw_bytes),
                                    )
                                    .ok()
                                })
                        {
                            docs.push((pkg_name.clone(), doc));
                        }
                    }
                }
            }
        }
        docs
    }

    /// Looks up or synthesizes an `(owning_package, RdDocument)` for `topic` (optionally restricted to `pkg_filter`).
    ///
    /// # Arguments
    /// * `topic` - Requested symbol, alias, or package topic name.
    /// * `pkg_filter` - Optional package restriction (`Some("stats")`).
    ///
    /// # Returns
    /// `Some((package_name, RdDocument))` when found in `.Rd` catalogs or standard package exports.
    #[must_use]
    pub fn resolve_rd_topic(
        &self,
        topic: &str,
        pkg_filter: Option<&str>,
    ) -> Option<(String, RdDocument)> {
        for (pkg, doc) in self.collect_all_rd_documents() {
            if pkg_filter.is_none_or(|want| want == pkg)
                && (doc.name == topic || doc.aliases.iter().any(|a| a == topic))
            {
                return Some((pkg, doc));
            }
        }

        // Synthesize a clean fallback `RdDocument` for any exported standard-package builtin/dataset!
        for std_pkg in StdPackageKind::ALL {
            let pkg_str = std_pkg.as_str();
            if pkg_filter.is_some_and(|want| want != pkg_str) {
                continue;
            }
            let exported = if std_pkg == StdPackageKind::Base {
                all_base_builtin_names().contains(&topic)
            } else {
                std_pkg.intrinsic_exports().contains(&topic)
                    || std_pkg.bundled_extra_exports().contains(&topic)
            };
            if exported {
                return Some((
                    pkg_str.to_owned(),
                    RdDocument {
                        name: topic.to_owned(),
                        aliases: vec![topic.to_owned()],
                        title: format!("R 4.6 '{topic}' in package '{pkg_str}'"),
                        description: vec![RdNode::Text(format!(
                            "Clean-room rook implementation of '{pkg_str}::{topic}'."
                        ))],
                        usage: vec![RdNode::Text(format!("{topic}(...)"))],
                        arguments: Vec::new(),
                        details: Vec::new(),
                        value: Vec::new(),
                        seealso: Vec::new(),
                        examples: Vec::new(),
                    },
                ));
            }
        }
        None
    }

    /// Evaluates unary `?topic`, `?pkg::topic`, `??pattern`, and binary `type?topic` special forms.
    ///
    /// # Arguments
    /// * `lc` - Lowered [`LangCall`] with head `"?"`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Invisible `"help_files_with_topic"` or `"hsearch"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation or regex search errors.
    pub fn eval_question_help_special(&mut self, lc: &LangCall, env_id: u32) -> FlowResult {
        if lc.args.len() == 2 {
            let lhs_topic = Self::extract_nse_topic_str(lc.args.first().map(|(_, v)| v));
            let rhs_topic = Self::extract_nse_topic_str(lc.args.get(1).map(|(_, v)| v));
            let combined = if lhs_topic == "package" {
                rhs_topic
            } else {
                format!("{rhs_topic}-{lhs_topic}")
            };
            let fallback_topic = Self::extract_nse_topic_str(lc.args.get(1).map(|(_, v)| v));
            if self.resolve_rd_topic(&combined, None).is_some() {
                return self.present_help_topic(&combined, None, "text");
            }
            let pkg_hint = if lhs_topic == "package" {
                Some(fallback_topic.as_str())
            } else {
                None
            };
            return self.present_help_topic(&fallback_topic, pkg_hint, "text");
        }

        let Some((_, arg0)) = lc.args.first() else {
            return Err(rt_err("missing topic in '?' help operator").into());
        };

        // `??pattern` lowers to `Call("?", [Call("?", [expr])])`!
        if let RVal::Call(inner_lc) = arg0
            && inner_lc.head == RVal::Symbol("?".to_owned())
        {
            let pat = Self::extract_nse_topic_str(inner_lc.args.first().map(|(_, v)| v));
            return self.run_help_search(&pat, None);
        }

        // `?pkg::topic` or `?pkg:::topic`
        if let RVal::Call(ns_lc) = arg0
            && let RVal::Symbol(ref op) = ns_lc.head
            && matches!(op.as_str(), "::" | ":::")
        {
            let pkg = Self::extract_nse_topic_str(ns_lc.args.first().map(|(_, v)| v));
            let topic = Self::extract_nse_topic_str(ns_lc.args.get(1).map(|(_, v)| v));
            return self.present_help_topic(&topic, Some(&pkg), "text");
        }

        let topic = if let RVal::Symbol(s) = arg0 {
            s.clone()
        } else {
            let evaluated = self.eval_expr(arg0, env_id)?.value;
            to_chr_vec(&evaluated)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default()
        };
        self.present_help_topic(&topic, None, "text")
    }

    /// Extracts a bare topic string from an unevaluated `Symbol`, character scalar, or call head.
    ///
    /// # Arguments
    /// * `expr` - Optional unevaluated [`RVal`].
    ///
    /// # Returns
    /// Extracted topic name string.
    #[must_use]
    pub fn extract_nse_topic_str(expr: Option<&RVal>) -> String {
        let Some(val) = expr else {
            return String::new();
        };
        if let RVal::Symbol(s) = val {
            s.clone()
        } else if let RVal::Atomic(vb) = val {
            if let AtomicStorage::Character(v) = &vb.storage {
                v.first().cloned().flatten().unwrap_or_default()
            } else {
                crate::format::deparse_val(val)
            }
        } else if let RVal::Call(lc) = val {
            Self::extract_nse_topic_str(Some(&lc.head))
        } else {
            crate::format::deparse_val(val)
        }
    }

    /// Renders `topic` (in `text` or `html` format) to `self.stdout` and returns an invisible
    /// `"help_files_with_topic"` character vector (or `character(0)` with a message if missing).
    ///
    /// # Arguments
    /// * `topic` - Topic or alias string.
    /// * `pkg_filter` - Optional package name filter.
    /// * `help_type` - `"text"` or `"html"`.
    ///
    /// # Returns
    /// Invisible `"help_files_with_topic"` [`EvalOutput`].
    ///
    /// # Errors
    /// Returns runtime error if `help_type` is unsupported.
    pub fn present_help_topic(
        &mut self,
        topic: &str,
        pkg_filter: Option<&str>,
        help_type: &str,
    ) -> FlowResult {
        if !matches!(help_type, "text" | "html") {
            return Err(rt_err(format!(
                "unsupported help_type '{help_type}' (expected 'text' or 'html')"
            ))
            .into());
        }
        let mut res_vec = if let Some((pkg, doc)) = self.resolve_rd_topic(topic, pkg_filter) {
            let rendered = if help_type == "html" {
                render_rd_to_html(&doc, Some(&pkg))
            } else {
                render_rd_to_txt(&doc, Some(&pkg), false)
            };
            self.emit_stdout_str(&rendered);
            RVal::chr_vec(vec![Some(format!("{pkg}::{}", doc.name))])
        } else {
            self.emit_stdout_str(&format!(
                "No documentation for '{topic}' in specified packages and libraries.\n"
            ));
            RVal::chr_vec(Vec::new())
        };
        let mut dummy_cow = 0_u64;
        let _ = res_vec.attrs_mut(&mut dummy_cow).map(|at| {
            at.class = Some(vec!["help_files_with_topic".to_owned()]);
            at.custom
                .insert("topic".to_owned(), RVal::scalar_str(topic));
        });
        Ok(EvalOutput::invis(res_vec))
    }

    /// Executes `help.search(pattern, package)` / `??pattern` across all `.Rd` documents.
    ///
    /// # Arguments
    /// * `pattern` - Case-insensitive regex or substring query.
    /// * `pkg_filter` - Optional package restriction.
    ///
    /// # Returns
    /// Invisible S3 `"hsearch"` list containing `pattern` and `matches` `data.frame`.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] if `pattern` is an invalid regular expression.
    pub fn run_help_search(&mut self, pattern: &str, pkg_filter: Option<&str>) -> FlowResult {
        let rx = self.regex_cache.get_or_compile(
            pattern,
            RegexEngineMode::PosixExtended,
            RegexMatchFlags::new(true, false, false),
        )?;

        let mut pkgs = Vec::new();
        let mut topics = Vec::new();
        let mut titles = Vec::new();

        for (pkg, doc) in self.collect_all_rd_documents() {
            if pkg_filter.is_some_and(|want| want != pkg) {
                continue;
            }
            let hit = rx.is_match(&doc.name)
                || rx.is_match(&doc.title)
                || doc.aliases.iter().any(|a| rx.is_match(a));
            if hit {
                self.emit_stdout_str(&format!("{}::{:<16} {}\n", pkg, doc.name, doc.title));
                pkgs.push(Some(pkg));
                topics.push(Some(doc.name));
                titles.push(Some(doc.title));
            }
        }
        let nrows = pkgs.len();
        let matches_df = build_data_frame_rval(
            vec![
                RVal::chr_vec(pkgs),
                RVal::chr_vec(topics),
                RVal::chr_vec(titles),
            ],
            vec!["Package".to_owned(), "Topic".to_owned(), "Title".to_owned()],
            &RowNamesStorage::CompactAuto(RowCount::new(nrows)),
            None,
        );
        let mut hsearch = RVal::list_with_names(
            vec![RVal::scalar_str(pattern), matches_df],
            Some(vec![Some("pattern".to_owned()), Some("matches".to_owned())]),
        );
        let mut dummy_cow = 0_u64;
        let _ = hsearch.attrs_mut(&mut dummy_cow).map(|at| {
            at.class = Some(vec!["hsearch".to_owned()]);
        });
        Ok(EvalOutput::invis(hsearch))
    }

    /// Dispatches Phase 14.1 help, search, introspection, example-runner, and `.Rd` converter builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` argument list.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`] produced by the builtin.
    ///
    /// # Errors
    /// Propagates `.Rd` syntax (`E1603`), regex, argument coercion, I/O, or example evaluation errors.
    pub fn eval_help_rd_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "help" => self.eval_help_fn(args),
            "help.search" => self.eval_help_search_fn(args),
            "apropos" => self.eval_apropos_fn(args),
            "find" => self.eval_find_fn(args),
            "args" => self.eval_args_fn(args, env_id),
            "example" => self.eval_example_fn(args, env_id),
            "Rd2txt" => self.eval_rd_convert_fn(args, false),
            _ => self.eval_rd_convert_fn(args, true),
        }
    }

    /// Evaluates `help(topic, package = NULL, help_type = "text")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    ///
    /// # Returns
    /// Invisible `"help_files_with_topic"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid argument coercion or unsupported `help_type` errors.
    fn eval_help_fn(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some(topic_val) =
            Self::arg_by_tag_or_pos(args, "topic", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'topic' is missing in help()").into());
        };
        let topic = to_chr_vec(topic_val)?
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        let pkg = Self::arg_by_tag_or_pos(args, "package", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        let help_type = Self::arg_by_tag_or_pos(args, "help_type", 2)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "text".to_owned());
        self.present_help_topic(&topic, pkg.as_deref(), &help_type)
    }

    /// Evaluates `help.search(pattern, package = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    ///
    /// # Returns
    /// Invisible `"hsearch"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing/non-character `pattern` or invalid regex errors.
    fn eval_help_search_fn(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some(pat_val) =
            Self::arg_by_tag_or_pos(args, "pattern", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'pattern' is missing in help.search()").into());
        };
        let pattern = to_chr_vec(pat_val)?
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("'pattern' in help.search() must be a non-NA string"))?;
        let pkg = Self::arg_by_tag_or_pos(args, "package", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        self.run_help_search(&pattern, pkg.as_deref())
    }

    /// Collects ordered `(search_entry_name, sorted_binding_names_with_is_function)` across `search()`.
    ///
    /// # Returns
    /// Vector of `(search_label, Vec<(symbol_name, is_callable)>)` along the active search path.
    #[must_use]
    fn collect_search_path_bindings(&self) -> Vec<(String, Vec<(String, bool)>)> {
        let mut chain = Vec::new();
        let mut cur = Some(Self::GLOBAL_ENV);
        let mut pos_idx = 0_usize;

        while let Some((eid, slot)) = cur.and_then(|eid| {
            usize::try_from(eid)
                .ok()
                .and_then(|i| self.envs.get(i))
                .map(|s| (eid, s))
        }) {
            let label = if eid == Self::GLOBAL_ENV {
                ".GlobalEnv".to_owned()
            } else if eid == Self::BASE_ENV {
                "package:base".to_owned()
            } else {
                slot.label
                    .clone()
                    .unwrap_or_else(|| format!("env:{pos_idx}"))
            };
            let mut entries_map: std::collections::BTreeMap<String, bool> = slot
                .bindings
                .iter()
                .map(|(sym, vslot)| {
                    (
                        sym.clone(),
                        matches!(vslot, VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_))),
                    )
                })
                .collect();
            if eid != Self::BASE_ENV
                && let Some(std_pkg) = label
                    .strip_prefix("package:")
                    .and_then(StdPackageKind::from_name)
            {
                for &s in std_pkg.intrinsic_exports() {
                    let _ = entries_map.entry(s.to_owned()).or_insert(true);
                }
                let extra_is_fn = std_pkg != StdPackageKind::Datasets;
                for &s in std_pkg.bundled_extra_exports() {
                    let _ = entries_map.entry(s.to_owned()).or_insert(extra_is_fn);
                }
            }
            let entries: Vec<(String, bool)> = entries_map.into_iter().collect();
            chain.push((label, entries));
            cur = slot.parent;
            pos_idx = pos_idx.saturating_add(1);
        }
        chain
    }

    /// Evaluates `apropos(what, where = FALSE, ignore.case = TRUE, mode = "any")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    ///
    /// # Returns
    /// Character vector of matching object names (or named integer vector of `search()` indices when `where = TRUE`).
    ///
    /// # Errors
    /// Propagates invalid regex or coercion errors.
    fn eval_apropos_fn(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some(what_val) =
            Self::arg_by_tag_or_pos(args, "what", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'what' is missing in apropos()").into());
        };
        let what = to_chr_vec(what_val)?
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("'what' in apropos() must be a character string"))?;
        let where_flag = Self::arg_by_tag_or_pos(args, "where", 1)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(to_lgl_vec)
            .transpose()?
            .and_then(|v| v.first().copied())
            == Some(RLogical::True);
        let ignore_case = Self::arg_by_tag_or_pos(args, "ignore.case", 2)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(to_lgl_vec)
            .transpose()?
            .and_then(|v| v.first().copied())
            != Some(RLogical::False);
        let mode = Self::arg_by_tag_or_pos(args, "mode", 3)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "any".to_owned());

        let rx = self.regex_cache.get_or_compile(
            &what,
            RegexEngineMode::PosixExtended,
            RegexMatchFlags::new(ignore_case, false, false),
        )?;

        let chain = self.collect_search_path_bindings();
        if where_flag {
            let mut positions = Vec::new();
            let mut names = Vec::new();
            for (idx, (_, syms)) in chain.iter().enumerate() {
                let pos_1 = i32::try_from(idx.saturating_add(1)).unwrap_or(i32::MAX);
                for (sym, is_fn) in syms {
                    if (mode != "function" || *is_fn) && rx.is_match(sym) {
                        positions.push(RInteger::from_finite_i32(pos_1).unwrap_or(RInteger::ZERO));
                        names.push(Some(sym.clone()));
                    }
                }
            }
            let mut out = RVal::int_vec(positions);
            let mut dummy_cow = 0_u64;
            let _ = out.attrs_mut(&mut dummy_cow).map(|at| {
                at.names = Some(names);
            });
            Ok(EvalOutput::vis(out))
        } else {
            let mut unique_syms = BTreeSet::new();
            for (_, syms) in &chain {
                for (sym, is_fn) in syms {
                    if (mode != "function" || *is_fn) && rx.is_match(sym) {
                        unique_syms.insert(sym.clone());
                    }
                }
            }
            Ok(EvalOutput::vis(RVal::chr_vec(
                unique_syms.into_iter().map(Some).collect(),
            )))
        }
    }

    /// Evaluates `find(what, mode = "any", numeric. = FALSE, simple.words = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    ///
    /// # Returns
    /// Character vector of `search()` environment names (or named integer positions when `numeric. = TRUE`).
    ///
    /// # Errors
    /// Propagates invalid regex or coercion errors.
    fn eval_find_fn(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some(what_val) =
            Self::arg_by_tag_or_pos(args, "what", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'what' is missing in find()").into());
        };
        let what = to_chr_vec(what_val)?
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("'what' in find() must be a character string"))?;
        let mode = Self::arg_by_tag_or_pos(args, "mode", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "any".to_owned());
        let numeric = Self::arg_by_tag_or_pos(args, "numeric.", 2)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(to_lgl_vec)
            .transpose()?
            .and_then(|v| v.first().copied())
            == Some(RLogical::True);
        let simple_words = Self::arg_by_tag_or_pos(args, "simple.words", 3)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(to_lgl_vec)
            .transpose()?
            .and_then(|v| v.first().copied())
            != Some(RLogical::False);

        let rx_opt = if simple_words {
            None
        } else {
            Some(self.regex_cache.get_or_compile(
                &what,
                RegexEngineMode::PosixExtended,
                RegexMatchFlags::new(false, false, false),
            )?)
        };

        let chain = self.collect_search_path_bindings();
        let mut env_labels = Vec::new();
        let mut positions = Vec::new();
        for (idx, (env_name, syms)) in chain.iter().enumerate() {
            let hit = syms.iter().any(|(sym, is_fn)| {
                let name_matches = rx_opt
                    .as_ref()
                    .map_or_else(|| sym == &what, |rx| rx.is_match(sym));
                (mode != "function" || *is_fn) && name_matches
            });
            if hit {
                env_labels.push(Some(env_name.clone()));
                let pos_1 = i32::try_from(idx.saturating_add(1)).unwrap_or(i32::MAX);
                positions.push(RInteger::from_finite_i32(pos_1).unwrap_or(RInteger::ZERO));
            }
        }

        if numeric {
            let mut out = RVal::int_vec(positions);
            let mut dummy_cow = 0_u64;
            let _ = out.attrs_mut(&mut dummy_cow).map(|at| {
                at.names = Some(env_labels);
            });
            Ok(EvalOutput::vis(out))
        } else {
            Ok(EvalOutput::vis(RVal::chr_vec(env_labels)))
        }
    }

    /// Evaluates `args(name)` returning a header-only `Closure` (`body == NULL`) for closures and
    /// builtins, or `NULL` for non-functions.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Header-only [`RVal::Closure`] or [`RVal::Null`].
    ///
    /// # Errors
    /// Propagates missing `name` argument errors.
    fn eval_args_fn(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some(raw) =
            Self::arg_by_tag_or_pos(args, "name", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'name' is missing in args()").into());
        };
        let resolved = if let RVal::Atomic(vb) = raw
            && let AtomicStorage::Character(chrs) = &vb.storage
            && let Some(Some(fname)) = chrs.first()
        {
            self.lookup_var(env_id, fname, true).unwrap_or(RVal::Null)
        } else {
            raw.clone()
        };

        let out = if let RVal::Closure(cl) = resolved {
            RVal::Closure(Rc::new(ClosureVal::new(
                self.fresh_id(),
                cl.params.clone(),
                RVal::Null,
                cl.env_id,
                self.base_guard_epoch,
            )))
        } else if let RVal::Builtin(bname) = resolved {
            RVal::Closure(Rc::new(ClosureVal::new(
                self.fresh_id(),
                builtin_formal_params(&bname),
                RVal::Null,
                Self::BASE_ENV,
                self.base_guard_epoch,
            )))
        } else {
            RVal::Null
        };
        Ok(EvalOutput::vis(out))
    }

    /// Evaluates `example(topic, package = NULL, give.lines = FALSE, local = FALSE, echo = TRUE, run.dontrun = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Character lines when `give.lines = TRUE`, or invisible result of evaluating `\examples{}`.
    ///
    /// # Errors
    /// Propagates parse/eval errors thrown by the documented `\examples{}` code.
    fn eval_example_fn(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some(topic_val) =
            Self::arg_by_tag_or_pos(args, "topic", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'topic' is missing in example()").into());
        };
        let topic = to_chr_vec(topic_val)?
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        let pkg = Self::arg_by_tag_or_pos(args, "package", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        let give_lines = Self::arg_by_tag_or_pos(args, "give.lines", 4)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(to_lgl_vec)
            .transpose()?
            .and_then(|v| v.first().copied())
            == Some(RLogical::True);
        let local_flag = Self::arg_by_tag_or_pos(args, "local", 5)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(to_lgl_vec)
            .transpose()?
            .and_then(|v| v.first().copied())
            == Some(RLogical::True);
        let echo_flag = Self::arg_by_tag_or_pos(args, "echo", 6)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(to_lgl_vec)
            .transpose()?
            .and_then(|v| v.first().copied())
            != Some(RLogical::False);
        let run_dontrun = Self::arg_by_tag_or_pos(args, "run.dontrun", 7)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(to_lgl_vec)
            .transpose()?
            .and_then(|v| v.first().copied())
            == Some(RLogical::True);

        let Some((_, doc)) = self.resolve_rd_topic(&topic, pkg.as_deref()) else {
            self.signal_warning(&format!("no help found for '{topic}'"), env_id)?;
            return Ok(EvalOutput::invis(RVal::Null));
        };
        let code = extract_rd_examples_r(&doc, run_dontrun);
        if give_lines {
            let lines: Vec<Option<String>> = code.lines().map(|l| Some(l.to_owned())).collect();
            return Ok(EvalOutput::vis(RVal::chr_vec(lines)));
        }
        if code.is_empty() {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        if echo_flag {
            for line in code.lines() {
                self.emit_stdout_str(&format!("{topic}> {line}\n"));
            }
        }
        let exec_env = if local_flag {
            self.alloc_env(Some(env_id))
        } else {
            Self::GLOBAL_ENV
        };
        let stmts = crate::lower_ast::parse_and_lower_r(FileId::MIN, &code)?;
        let mut last = RVal::Null;
        for stmt in &stmts {
            last = self.eval_expr(stmt, exec_env)?.value;
        }
        Ok(EvalOutput::invis(last))
    }

    /// Evaluates `tools::Rd2txt(Rd, out = "", package = "")` (`to_html == false`) or `tools::Rd2HTML(...)` (`true`).
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `to_html` - `true` for `Rd2HTML`, `false` for `Rd2txt`.
    ///
    /// # Returns
    /// Invisible rendered string [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates [`RookError::RdSyntaxInvalid`] (`E1603`), missing arguments, or `VfsPort` I/O errors.
    fn eval_rd_convert_fn(&mut self, args: &[(Option<String>, RVal)], to_html: bool) -> FlowResult {
        let Some(rd_arg) =
            Self::arg_by_tag_or_pos(args, "Rd", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'Rd' is missing in Rd2txt/Rd2HTML").into());
        };
        let rd_input = to_chr_vec(rd_arg)?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        let out_dest = Self::arg_by_tag_or_pos(args, "out", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let pkg = Self::arg_by_tag_or_pos(args, "package", 2)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();

        let trimmed_rd = rd_input.trim_start();
        let is_inline_rd = trimmed_rd.starts_with('\\') || trimmed_rd.starts_with('%');
        let (src_label, raw_rd) = if is_inline_rd {
            ("<Rd>".to_owned(), rd_input)
        } else {
            let resolved = self.io_host.vfs.resolve_path(&rd_input);
            let bytes = self.io_host.vfs.read_file(&resolved)?;
            (rd_input, String::from_utf8_lossy(&bytes).into_owned())
        };

        let doc = parse_rd_document(&src_label, &raw_rd)?;
        let pkg_opt = (!pkg.is_empty()).then_some(pkg.as_str());
        let rendered = if to_html {
            render_rd_to_html(&doc, pkg_opt)
        } else {
            render_rd_to_txt(&doc, pkg_opt, false)
        };

        if out_dest.is_empty() {
            self.emit_stdout_str(&rendered);
        } else {
            let resolved_out = self.io_host.vfs.resolve_path(&out_dest);
            self.io_host
                .vfs
                .write_file(&resolved_out, rendered.as_bytes(), false)?;
        }
        Ok(EvalOutput::invis(RVal::scalar_str(rendered)))
    }
}
