// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `.Rd` documentation parser, terminal/HTML5 renderers, and interactive help builtins.
//!
//! Parses `.Rd` documentation into [`RdDocument`] ASTs (`E1603` on syntax errors), renders plain
//! text, ANSI, and HTML5 reference pages, and implements `?`, `??`, `help()`, `help.search()`,
//! `apropos()`, `find()`, `args()`, `example()`, `Rd2txt`, and `Rd2HTML`.

/// Bundled `.Rd` corpus and `?`, `help()`, `help.search()`, `apropos()`, `example()` builtins.
///
pub mod catalog_builtins;
/// Bundled R 4.6 `.Rd` reference catalog and VFS `man/*.Rd` topic resolver.
///
pub mod corpus;
/// Terminal (`Rd2txt`), HTML5 (`Rd2HTML`), and `\examples{}` `.Rd` AST renderers.
///
pub mod render;

pub use catalog_builtins::{
    eval_help_rd_builtin, eval_question_help_special, extract_nse_topic_str, is_help_rd_builtin,
    present_help_topic, run_help_search,
};
pub use corpus::{BundledRdEntry, collect_all_rd_documents, resolve_rd_topic};
pub use render::{
    extract_rd_examples_r, flatten_nodes_plain, flatten_nodes_raw, html_escape, render_rd_to_html,
    render_rd_to_txt,
};

use rook_error::{RookError, RookResult};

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
    /// Exported `\alias{...}` lookup keys (defaults to `[name]` when omitted).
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
pub struct RdCursor<'a> {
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
    #[must_use]
    pub const fn new(source_name: &'a str, src: &'a str) -> Self {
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
    /// * `verbatim_mode` - Preserves literal `{...}` blocks inside `\usage`, `\examples`, `\code`.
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
        self.parse_nodes_until_close_brace(open_line, verbatim_mode)
    }

    /// Parses [`RdNode`] items until the matching closing `}` for `{` opened at `open_line`.
    ///
    /// # Arguments
    /// * `open_line` - 1-based line number of the opening `{`.
    /// * `verbatim_mode` - Whether literal R `{ ... }` blocks inside code/examples are preserved.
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
                    nodes.push(self.parse_inline_macro(&tag)?);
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
            "code" => Ok(RdNode::Code(self.parse_braced_group("code", true)?)),
            "link" => {
                let pkg = self.parse_optional_bracket()?;
                let inner = self.parse_braced_group("link", false)?;
                let target = flatten_nodes_plain(&inner).trim().to_owned();
                Ok(RdNode::Link { pkg, target })
            }
            "dontrun" | "donttest" => Ok(RdNode::DontRun(self.parse_braced_group(tag, true)?)),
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

/// Mutable section builder used while assembling an [`RdDocument`].
#[derive(Default)]
struct RdDocumentBuilder {
    /// Parsed `\name{...}` topic.
    name: Option<String>,
    /// Parsed `\alias{...}` entries.
    aliases: Vec<String>,
    /// Parsed `\title{...}` string.
    title: Option<String>,
    /// `\description{...}` nodes.
    description: Vec<RdNode>,
    /// `\usage{...}` nodes.
    usage: Vec<RdNode>,
    /// `\arguments{...}` entries.
    arguments: Vec<RdArgumentItem>,
    /// `\details{...}` nodes.
    details: Vec<RdNode>,
    /// `\value{...}` nodes.
    value: Vec<RdNode>,
    /// `\seealso{...}` nodes.
    seealso: Vec<RdNode>,
    /// `\examples{...}` nodes.
    examples: Vec<RdNode>,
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
pub fn parse_rd_document(source_name: &str, rd_src: &str) -> RookResult<RdDocument> {
    let stripped = strip_rd_comments(rd_src);
    let mut cur = RdCursor::new(source_name, &stripped);
    let mut bld = RdDocumentBuilder::default();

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
        apply_rd_section(&cur, tok_line, &sec_tag, body, &mut bld)?;
    }

    finalize_rd_document(source_name, bld)
}

/// Appends one parsed top-level `.Rd` section into `bld`.
///
/// # Arguments
/// * `cur` - Active [`RdCursor`] for syntax diagnostics.
/// * `tok_line` - 1-based line of the `\section` tag.
/// * `sec_tag` - Section tag identifier.
/// * `body` - Parsed [`RdNode`] body list.
/// * `bld` - Mutable [`RdDocumentBuilder`].
///
/// # Returns
/// `Ok(())` on recognized section tags.
///
/// # Errors
/// Returns [`RookError::RdSyntaxInvalid`] on unrecognized top-level `.Rd` tags.
fn apply_rd_section(
    cur: &RdCursor<'_>,
    tok_line: u32,
    sec_tag: &str,
    body: Vec<RdNode>,
    bld: &mut RdDocumentBuilder,
) -> RookResult<()> {
    match sec_tag {
        "name" => {
            let n = flatten_nodes_plain(&body).trim().to_owned();
            if !n.is_empty() {
                bld.name = Some(n);
            }
        }
        "alias" => {
            let a = flatten_nodes_plain(&body).trim().to_owned();
            if !a.is_empty() {
                bld.aliases.push(a);
            }
        }
        "title" => {
            let t = flatten_nodes_plain(&body)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !t.is_empty() {
                bld.title = Some(t);
            }
        }
        "description" => bld.description.extend(body),
        "usage" => bld.usage.extend(body),
        "arguments" => {
            for node in body {
                if let RdNode::Item {
                    label,
                    body: item_desc,
                } = node
                {
                    bld.arguments.push(RdArgumentItem {
                        name: flatten_nodes_plain(&label).trim().to_owned(),
                        description: item_desc,
                    });
                }
            }
        }
        "details" => bld.details.extend(body),
        "value" => bld.value.extend(body),
        "seealso" => bld.seealso.extend(body),
        "examples" => bld.examples.extend(body),
        "keyword" | "concept" | "docType" | "encoding" => {}
        unknown => {
            return Err(cur.syntax_err(
                tok_line,
                format!("unrecognized top-level .Rd section '\\{unknown}'"),
            ));
        }
    }
    Ok(())
}

/// Validates mandatory `\name` and `\title` headers and produces the final [`RdDocument`].
///
/// # Arguments
/// * `source_name` - `.Rd` filename or topic label.
/// * `bld` - Populated [`RdDocumentBuilder`].
///
/// # Returns
/// Validated [`RdDocument`].
///
/// # Errors
/// Returns [`RookError::RdSyntaxInvalid`] (`E1603`) if `\name` or `\title` is missing.
fn finalize_rd_document(source_name: &str, mut bld: RdDocumentBuilder) -> RookResult<RdDocument> {
    let Some(doc_name) = bld.name else {
        return Err(RookError::RdSyntaxInvalid {
            source_name: source_name.to_owned(),
            line: 1,
            reason: "missing mandatory \\name{...} section".to_owned(),
        });
    };
    let Some(doc_title) = bld.title else {
        return Err(RookError::RdSyntaxInvalid {
            source_name: source_name.to_owned(),
            line: 1,
            reason: "missing mandatory \\title{...} section".to_owned(),
        });
    };
    if bld.aliases.is_empty() {
        bld.aliases.push(doc_name.clone());
    }
    Ok(RdDocument {
        name: doc_name,
        aliases: bld.aliases,
        title: doc_title,
        description: bld.description,
        usage: bld.usage,
        arguments: bld.arguments,
        details: bld.details,
        value: bld.value,
        seealso: bld.seealso,
        examples: bld.examples,
    })
}
