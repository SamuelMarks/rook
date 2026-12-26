// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Terminal (`Rd2txt`), HTML5 (`Rd2HTML`), and `\examples{}` `.Rd` AST renderers.

use super::{RdDocument, RdNode};
use core::fmt::Write;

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

/// Flattens [`RdNode`] slices into raw executable R source code, optionally keeping `\dontrun{}`.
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
/// Trimmed R source string ready for evaluation.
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

/// Writes a section heading into a terminal manual page buffer.
///
/// # Arguments
/// * `buf` - Destination string buffer.
/// * `title` - Section title (`"Description"`, `"Usage"`, etc.).
/// * `ansi` - Whether to wrap `title` in ANSI bold/underline codes.
fn write_txt_heading(buf: &mut String, title: &str, ansi: bool) {
    if ansi {
        let _ = writeln!(buf, "\x1b[1;4m{title}\x1b[0m\n");
    } else {
        let _ = writeln!(buf, "{title}:\n");
    }
}

/// Renders an [`RdDocument`] to a clean plain-text or ANSI terminal manual page.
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
    let _ = writeln!(out, "{}\n", doc.title);

    if !doc.description.is_empty() {
        write_txt_heading(&mut out, "Description", ansi);
        let desc = render_nodes_txt(&doc.description, ansi);
        let _ = writeln!(out, "  {}\n", desc.trim());
    }
    if !doc.usage.is_empty() {
        write_txt_heading(&mut out, "Usage", ansi);
        for line in flatten_nodes_raw(&doc.usage, true).trim().lines() {
            let _ = writeln!(out, "  {line}");
        }
        out.push('\n');
    }
    if !doc.arguments.is_empty() {
        write_txt_heading(&mut out, "Arguments", ansi);
        for item in &doc.arguments {
            let desc = render_nodes_txt(&item.description, ansi);
            let compact = desc.split_whitespace().collect::<Vec<_>>().join(" ");
            let _ = writeln!(out, "  {:<14} {}", format!("{}:", item.name), compact);
        }
        out.push('\n');
    }
    append_rd_txt_tail_sections(doc, ansi, &mut out);
    out
}

/// Appends optional `Details`, `Value`, `See Also`, and `Examples` blocks to terminal output.
///
/// # Arguments
/// * `doc` - Parsed [`RdDocument`].
/// * `ansi` - ANSI escape toggle.
/// * `out` - Destination string buffer.
fn append_rd_txt_tail_sections(doc: &RdDocument, ansi: bool, out: &mut String) {
    for (heading, nodes) in [
        ("Details", &doc.details),
        ("Value", &doc.value),
        ("See Also", &doc.seealso),
    ] {
        if !nodes.is_empty() {
            write_txt_heading(out, heading, ansi);
            let txt = render_nodes_txt(nodes, ansi);
            let _ = writeln!(out, "  {}\n", txt.trim());
        }
    }
    if !doc.examples.is_empty() {
        write_txt_heading(out, "Examples", ansi);
        let ex = render_nodes_txt(&doc.examples, false);
        for line in ex.trim().lines() {
            let _ = writeln!(out, "  {line}");
        }
    }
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
    for (heading, nodes) in [
        ("Details", &doc.details),
        ("Value", &doc.value),
        ("See Also", &doc.seealso),
    ] {
        if !nodes.is_empty() {
            let _ = writeln!(
                html,
                "<h3>{heading}</h3>\n<p>{}</p>",
                render_nodes_html(nodes).trim()
            );
        }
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
