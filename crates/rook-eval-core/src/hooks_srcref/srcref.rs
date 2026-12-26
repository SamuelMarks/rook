// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `SrcrefLineTable`, `srcfile()`, `srcfilecopy()`, `srcref()`, and source-annotated AST lowering.

use crate::coerce::{to_chr_vec, to_int_vec, to_lgl_vec};
use crate::lower_ast::lower_ast_module;
use crate::value::{AtomicStorage, EvalOutput, FlowResult, LangCall, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use rook_ast::{AstModule, ExprKind, ExprNode};
use rook_core::{ExprId, FileId, RInteger, RLogical, Span, StmtId};
use rook_error::RookResult;
use rook_lexer::TokenKind;
use rook_parser::parse_source_for_version;
use rook_source::SymbolInterner;
use std::rc::Rc;

/// Precomputed 0-based line-start byte offsets for O(log L) `srcref` coordinate lookup.
pub struct SrcrefLineTable {
    /// Sorted byte offsets of line starts inside a UTF-8 buffer (always begins with `0`).
    line_starts: Vec<usize>,
}

impl SrcrefLineTable {
    /// Builds a line-start offset index for `source`.
    ///
    /// # Arguments
    /// * `source` - Full UTF-8 R source buffer.
    ///
    /// # Returns
    /// Precomputed [`Self`] containing `0` plus the byte offset immediately after each `'\n'`.
    #[must_use]
    pub fn new(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (idx, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(idx.saturating_add(1));
            }
        }
        Self { line_starts }
    }

    /// Computes 1-based `(line, byte_in_line, char_col_in_line)` at UTF-8 char boundary `byte_offset`.
    ///
    /// # Arguments
    /// * `source` - UTF-8 source text.
    /// * `byte_offset` - Validated byte index (`<= source.len()`).
    ///
    /// # Returns
    /// `(line_1, byte_col_1, char_col_1)`.
    #[must_use]
    pub fn line_byte_col_1based(&self, source: &str, byte_offset: usize) -> (i32, i32, i32) {
        let line_1_usize = self
            .line_starts
            .partition_point(|&start| start <= byte_offset);
        let line_idx_0 = line_1_usize.saturating_sub(1);
        let line_start_byte = self.line_starts.get(line_idx_0).copied().unwrap_or(0);
        let line_slice = source.get(line_start_byte..byte_offset).unwrap_or("");
        let line = i32::try_from(line_1_usize).unwrap_or(1);
        let byte_col = i32::try_from(line_slice.len().saturating_add(1)).unwrap_or(1);
        let char_col = i32::try_from(line_slice.chars().count().saturating_add(1)).unwrap_or(1);
        (line, byte_col, char_col)
    }
}

/// Computes R's 8-element `srcref` location vector for `span` inside UTF-8 `source`.
///
/// Produces `c(first_line, first_byte, last_line, last_byte, first_col, last_col, first_parsed, last_parsed)`.
///
/// # Arguments
/// * `source` - Full UTF-8 R source buffer.
/// * `span` - Byte-offset [`Span`] within `source`.
///
/// # Returns
/// Eight 1-based [`RInteger`] coordinates.
#[must_use]
pub fn compute_srcref_lloc(source: &str, span: Span) -> [RInteger; 8] {
    let line_table = SrcrefLineTable::new(source);
    compute_srcref_lloc_with_table(source, &line_table, span)
}

/// Computes R's 8-element `srcref` location vector using a precomputed [`SrcrefLineTable`].
///
/// # Arguments
/// * `source` - Full UTF-8 R source buffer.
/// * `line_table` - Precomputed line-start offset index for `source`.
/// * `span` - Byte-offset [`Span`] within `source`.
///
/// # Returns
/// Eight 1-based [`RInteger`] coordinates.
fn compute_srcref_lloc_with_table(
    source: &str,
    line_table: &SrcrefLineTable,
    span: Span,
) -> [RInteger; 8] {
    let bytes = source.as_bytes();
    let total = bytes.len();
    let start_off = usize::try_from(span.start().raw()).unwrap_or(0).min(total);
    let raw_end = usize::try_from(span.end().raw())
        .unwrap_or(start_off)
        .min(total);
    let end_incl = if raw_end > start_off {
        let mut idx = raw_end.saturating_sub(1);
        while idx > start_off && !source.is_char_boundary(idx) {
            idx = idx.saturating_sub(1);
        }
        idx
    } else {
        start_off
    };

    let (l1, b1, c1) = line_table.line_byte_col_1based(source, start_off);
    let (l2, raw_b2, c2) = line_table.line_byte_col_1based(source, end_incl);
    let ch_len = source
        .get(end_incl..)
        .and_then(|s| s.chars().next())
        .map_or(0, char::len_utf8);
    let b2 = if raw_end > start_off {
        raw_b2.saturating_add(i32::try_from(ch_len.saturating_sub(1)).unwrap_or(0))
    } else {
        raw_b2
    };

    let ri = |v: i32| RInteger::from_finite_i32(v.max(1)).unwrap_or(RInteger::ONE);
    [
        ri(l1),
        ri(b1),
        ri(l2),
        ri(b2),
        ri(c1),
        ri(c2),
        ri(l1),
        ri(l2),
    ]
}

/// Constructs an [`RVal::Atomic`] `integer(8)` carrying `class = "srcref"` and `attr("srcfile") = srcfile`.
///
/// # Arguments
/// * `srcfile` - `"srcfile"` [`RVal::Env`].
/// * `lloc` - Eight 1-based location integers.
///
/// # Returns
/// Classed `"srcref"` [`RVal`].
#[must_use]
pub fn make_srcref_rval(srcfile: RVal, lloc: [RInteger; 8]) -> RVal {
    let mut attrs = RAttrs {
        class: Some(vec!["srcref".to_owned()]),
        ..RAttrs::default()
    };
    attrs.custom.insert("srcfile".to_owned(), srcfile);
    RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Integer(lloc.to_vec()),
        attrs,
        true,
    )))
}

/// Splits UTF-8 `source` into lines without trailing `\r` or `\n` terminators (`srcfilecopy$lines`).
///
/// # Arguments
/// * `source` - Full UTF-8 source string.
///
/// # Returns
/// Vector of optional line strings.
#[must_use]
pub fn split_source_lines_for_srcfile(source: &str) -> Vec<Option<String>> {
    if source.is_empty() {
        return Vec::new();
    }
    source
        .lines()
        .map(|l| Some(l.strip_suffix('\r').unwrap_or(l).to_owned()))
        .collect()
}

/// Parses UTF-8 R `source` and lowers top-level statements while attaching R 4.6 `srcref`,
/// `srcfile`, and `wholeSrcref` attributes onto blocks, closures, calls, and top-level expressions.
///
/// # Arguments
/// * `vm` - Active [`Vm`] allocating the `"srcfilecopy"` environment.
/// * `file` - Source [`FileId`].
/// * `filename` - Display filename (`"<text>"` or script path).
/// * `source` - Full UTF-8 R source text.
///
/// # Returns
/// `(annotated_stmts, srcfile_env_rval, top_level_srcrefs)`.
///
/// # Errors
/// Propagates lexical or syntax [`rook_error::RookError`]s.
pub fn parse_and_lower_r_with_srcref(
    vm: &mut Vm,
    file: FileId,
    filename: &str,
    source: &str,
) -> RookResult<(Vec<RVal>, RVal, Vec<RVal>)> {
    let mut interner = SymbolInterner::new();
    let module = parse_source_for_version(file, source, &mut interner, vm.lang_version)?;
    let mut lowered = lower_ast_module(&module, &interner).unwrap_or_default();
    let lines = split_source_lines_for_srcfile(source);
    let srcfile = vm.make_srcfilecopy_env(filename, lines, false);
    let line_table = SrcrefLineTable::new(source);
    let annotator = SrcrefAnnotator {
        module: &module,
        source,
        line_table: &line_table,
        srcfile: &srcfile,
    };

    let mut top_srcrefs = Vec::with_capacity(module.top_stmts.len());
    for (&stmt_id, lowered_val) in module.top_stmts.iter().zip(lowered.iter_mut()) {
        let _ = module.arena.stmt(stmt_id).map(|stmt| {
            let sr = annotator.make_srcref(stmt.span);
            annotator.annotate(stmt.expr, lowered_val);
            top_srcrefs.push(sr);
        });
    }
    Ok((lowered, srcfile, top_srcrefs))
}

/// Immutable source-reference context recursively annotating lowered [`RVal`] call trees.
struct SrcrefAnnotator<'a> {
    /// Parsed AST arena and token slice.
    module: &'a AstModule,
    /// Original UTF-8 source buffer.
    source: &'a str,
    /// Precomputed line-start byte offsets.
    line_table: &'a SrcrefLineTable,
    /// Allocated `"srcfile"` [`RVal::Env`].
    srcfile: &'a RVal,
}

impl SrcrefAnnotator<'_> {
    /// Builds a `"srcref"` [`RVal`] for `span`.
    ///
    /// # Arguments
    /// * `span` - Byte-offset [`Span`].
    ///
    /// # Returns
    /// Classed `"srcref"` [`RVal`].
    fn make_srcref(&self, span: Span) -> RVal {
        make_srcref_rval(
            self.srcfile.clone(),
            compute_srcref_lloc_with_table(self.source, self.line_table, span),
        )
    }

    /// Annotates `{ ... }` block expressions with per-statement `srcref`, `srcfile`, and `wholeSrcref`.
    ///
    /// # Arguments
    /// * `node` - Block [`ExprNode`].
    /// * `stmts` - Inner statement handles.
    /// * `lc` - Mutable lowered [`LangCall`].
    /// * `expr_sr` - Whole-block `srcref` [`RVal`].
    fn annotate_block(&self, node: &ExprNode, stmts: &[StmtId], lc: &mut LangCall, expr_sr: RVal) {
        let brace_span = usize::try_from(node.first_token)
            .ok()
            .and_then(|i| self.module.tokens.get(i))
            .filter(|t| matches!(t.kind, TokenKind::LBrace))
            .map_or(node.span, |t| t.span);
        let mut block_srcrefs = Vec::with_capacity(stmts.len().saturating_add(1));
        block_srcrefs.push(self.make_srcref(brace_span));
        for (&sid, (_, stmt_rval)) in stmts.iter().zip(lc.args.iter_mut()) {
            let _ = self.module.arena.stmt(sid).map(|s_node| {
                block_srcrefs.push(self.make_srcref(s_node.span));
                self.annotate(s_node.expr, stmt_rval);
            });
        }
        lc.attrs.custom.insert(
            "srcref".to_owned(),
            RVal::list_with_names(block_srcrefs, None),
        );
        lc.attrs
            .custom
            .insert("srcfile".to_owned(), self.srcfile.clone());
        lc.attrs.custom.insert("wholeSrcref".to_owned(), expr_sr);
    }

    /// Recursively attaches `srcref`, `srcfile`, and `wholeSrcref` metadata onto `val`.
    ///
    /// # Arguments
    /// * `expr_id` - AST [`ExprId`] corresponding to `val`.
    /// * `val` - Mutable lowered [`RVal`].
    fn annotate(&self, expr_id: ExprId, val: &mut RVal) {
        let RVal::Call(rc) = val else {
            return;
        };
        let _ = self
            .module
            .arena
            .expr(expr_id)
            .map(|node| self.annotate_call_node(expr_id, node, rc));
    }

    /// Attaches `srcref`, `srcfile`, and `wholeSrcref` metadata onto a resolved [`LangCall`] node.
    ///
    /// # Arguments
    /// * `expr_id` - AST [`ExprId`] corresponding to `rc`.
    /// * `node` - Resolved [`ExprNode`].
    /// * `rc` - Mutable `Rc<LangCall>`.
    fn annotate_call_node(&self, expr_id: ExprId, node: &ExprNode, rc: &mut Rc<LangCall>) {
        let expr_sr = self.make_srcref(node.span);
        let lc = Rc::make_mut(rc);
        match &node.kind {
            ExprKind::Lambda { body, .. } => {
                let _ = lc
                    .args
                    .get_mut(1)
                    .map(|(_, body_rval)| self.annotate(*body, body_rval));
                lc.args.push((None, expr_sr.clone()));
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
                lc.attrs
                    .custom
                    .insert("srcfile".to_owned(), self.srcfile.clone());
            }
            ExprKind::Block { stmts } => self.annotate_block(node, stmts, lc, expr_sr),
            ExprKind::Assign { op, lhs, rhs } => {
                self.annotate_assign(*op, (*lhs, *rhs), expr_id, lc, expr_sr);
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                for (eid, (_, rv)) in [*cond, *then_branch]
                    .into_iter()
                    .chain(*else_branch)
                    .zip(lc.args.iter_mut())
                {
                    self.annotate(eid, rv);
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::While { cond, body }
            | ExprKind::Binary {
                lhs: cond,
                rhs: body,
                ..
            } => {
                for (eid, (_, rv)) in [*cond, *body].into_iter().zip(lc.args.iter_mut()) {
                    self.annotate(eid, rv);
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::Repeat { body: sub } | ExprKind::Unary { operand: sub, .. } => {
                let _ = lc.args.first_mut().map(|(_, rv)| self.annotate(*sub, rv));
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::For { iter, body, .. } => {
                for (eid, (_, rv)) in [*iter, *body].into_iter().zip(lc.args.iter_mut().skip(1)) {
                    self.annotate(eid, rv);
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::Call { callee, args } => {
                self.annotate(*callee, &mut lc.head);
                for (&aid, (_, arg_rv)) in args.iter().zip(lc.args.iter_mut()) {
                    let _ = self
                        .module
                        .arena
                        .arg(aid)
                        .ok()
                        .and_then(|a| a.value)
                        .map(|veid| self.annotate(veid, arg_rv));
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::Pipe { .. }
            | ExprKind::Namespace { .. }
            | ExprKind::Member { .. }
            | ExprKind::Subset { .. }
            | ExprKind::Break
            | ExprKind::Next
            | ExprKind::Null
            | ExprKind::Logical(_)
            | ExprKind::Integer(_)
            | ExprKind::Double(_)
            | ExprKind::ComplexImag(_)
            | ExprKind::NaComplex
            | ExprKind::NaCharacter
            | ExprKind::String(_)
            | ExprKind::Ident { .. }
            | ExprKind::Ellipsis
            | ExprKind::DotDotN(_)
            | ExprKind::Placeholder => {
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
        }
    }

    /// Attaches `srcref` metadata to an `ExprKind::Assign` node and its children.
    ///
    /// # Arguments
    /// * `op` - Assignment operator direction.
    /// * `sides` - `(lhs_expr_id, rhs_expr_id)` operand pair.
    /// * `expr_id` - Outer assignment [`ExprId`].
    /// * `lc` - Mutable lowered [`crate::value::LangCall`].
    /// * `expr_sr` - Computed `"srcref"` [`RVal`].
    fn annotate_assign(
        &self,
        op: rook_ast::AssignOp,
        sides: (ExprId, ExprId),
        expr_id: ExprId,
        lc: &mut crate::value::LangCall,
        expr_sr: RVal,
    ) {
        if matches!(&lc.head, RVal::Symbol(h) if h == "(") {
            let _ = lc
                .args
                .first_mut()
                .map(|(_, inner_val)| self.annotate(expr_id, inner_val));
        } else {
            let pair = if op.is_rightward() {
                [sides.1, sides.0]
            } else {
                <[ExprId; 2]>::from(sides)
            };
            for (eid, (_, rv)) in pair.into_iter().zip(lc.args.iter_mut()) {
                self.annotate(eid, rv);
            }
        }
        lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
    }
}

impl Vm {
    /// Returns `true` when `options("keep.source")` is currently `TRUE`.
    ///
    /// # Returns
    /// `true` iff `keep.source` is enabled.
    #[must_use]
    pub fn keep_source_enabled(&self) -> bool {
        self.options
            .get("keep.source")
            .and_then(|v| to_lgl_vec(v).ok())
            .and_then(|lv| lv.first().copied())
            == Some(RLogical::True)
    }

    /// Allocates a `"srcfilecopy"` environment storing `filename`, `lines`, `wd`, and `isFile`.
    ///
    /// # Arguments
    /// * `filename` - Source file path or `"<text>"`.
    /// * `lines` - Source text lines.
    /// * `is_file` - Whether backed by an on-disk/VFS file.
    ///
    /// # Returns
    /// Classed `"srcfilecopy"` / `"srcfile"` [`RVal::Env`].
    pub fn make_srcfilecopy_env(
        &mut self,
        filename: &str,
        lines: Vec<Option<String>>,
        is_file: bool,
    ) -> RVal {
        let eid = self.alloc_env(Some(Self::EMPTY_ENV));
        let wd = self.io_host.vfs.getcwd();
        self.set_var(eid, "filename".to_owned(), RVal::scalar_str(filename));
        self.set_var(eid, "lines".to_owned(), RVal::chr_vec(lines));
        self.set_var(eid, "wd".to_owned(), RVal::scalar_str(wd));
        self.set_var(eid, "isFile".to_owned(), RVal::scalar_bool(is_file));
        let cls = if is_file {
            vec!["srcfile".to_owned()]
        } else {
            vec!["srcfilecopy".to_owned(), "srcfile".to_owned()]
        };
        let _ = self
            .envs
            .get_mut(usize::try_from(eid).unwrap_or(usize::MAX))
            .map(|slot| {
                slot.env_attrs.class = Some(cls);
            });
        RVal::Env(eid)
    }

    /// Evaluates `srcfile(filename)` creating a `"srcfile"` environment backed by `self.io_host.vfs`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Classed `"srcfile"` [`RVal::Env`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing or `NA` `filename` errors.
    pub(super) fn eval_srcfile_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let fv = Self::arg_by_tag_or_pos(args, "filename", 0)
            .ok_or_else(|| rt_err("argument \"filename\" is missing, with no default"))?;
        let filename = to_chr_vec(fv)?
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("'filename' must be a single non-NA string"))?;
        let resolved = self.io_host.vfs.resolve_path(&filename);
        let lines = self
            .io_host
            .vfs
            .read_file(&resolved)
            .ok()
            .map_or_default(|b| split_source_lines_for_srcfile(&String::from_utf8_lossy(&b)));
        Ok(EvalOutput::vis(
            self.make_srcfilecopy_env(&filename, lines, true),
        ))
    }

    /// Evaluates `srcfilecopy(filename, lines, timestamp = Sys.time(), isFile = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Classed `"srcfilecopy"` / `"srcfile"` [`RVal::Env`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `filename`/`lines` or invalid `isFile` errors.
    pub(super) fn eval_srcfilecopy_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let fv = Self::arg_by_tag_or_pos(args, "filename", 0)
            .ok_or_else(|| rt_err("argument \"filename\" is missing, with no default"))?;
        let filename = to_chr_vec(fv)?
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("'filename' must be a single non-NA string"))?;
        let lv = Self::arg_by_tag_or_pos(args, "lines", 1)
            .ok_or_else(|| rt_err("argument \"lines\" is missing, with no default"))?;
        let raw_lines = to_chr_vec(lv)?;
        let mut flat_lines = Vec::new();
        for opt in raw_lines {
            if let Some(txt) = opt {
                if txt.contains('\n') {
                    flat_lines.extend(split_source_lines_for_srcfile(&txt));
                } else {
                    flat_lines.push(Some(txt));
                }
            } else {
                flat_lines.push(None);
            }
        }
        let is_file = match Self::arg_by_tag_or_pos(args, "isFile", 3) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        Ok(EvalOutput::vis(
            self.make_srcfilecopy_env(&filename, flat_lines, is_file),
        ))
    }

    /// Evaluates `srcref(srcfile, lloc)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Classed `"srcref"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-`srcfile` or invalid `lloc` length/`NA` errors.
    pub(super) fn eval_srcref_builtin(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sf = Self::arg_by_tag_or_pos(args, "srcfile", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        if !matches!(sf, RVal::Env(_)) || !self.class_of(&sf).iter().any(|c| c == "srcfile") {
            return Err(rt_err("'srcfile' is not a srcfile").into());
        }
        let lloc_v = Self::arg_by_tag_or_pos(args, "lloc", 1).unwrap_or(&RVal::Null);
        let mut warns = Vec::new();
        let ints = to_int_vec(lloc_v, &mut warns)?;
        let lloc = match ints.as_slice() {
            [l1, b1, l2, b2, c1, c2] => [*l1, *b1, *l2, *b2, *c1, *c2, *l1, *l2],
            [l1, b1, l2, b2, c1, c2, p1, p2] => [*l1, *b1, *l2, *b2, *c1, *c2, *p1, *p2],
            _ => {
                return Err(rt_err("'lloc' must be an integer vector of length 6 or 8").into());
            }
        };
        if lloc.iter().any(|i| i.is_na()) {
            return Err(rt_err("'lloc' must not contain NA").into());
        }
        Ok(EvalOutput::vis(make_srcref_rval(sf, lloc)))
    }

    /// Evaluates `getSrcLines(srcfile, first, last)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Character vector of requested source lines [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `srcfile`, `first`, or `last` errors.
    pub(super) fn eval_get_src_lines(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sf = Self::arg_by_tag_or_pos(args, "srcfile", 0).unwrap_or(&RVal::Null);
        let RVal::Env(eid) = sf else {
            return Err(rt_err("'srcfile' is not a srcfile").into());
        };
        let mut warns = Vec::new();
        let first = Self::arg_by_tag_or_pos(args, "first", 1)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .ok_or_else(|| rt_err("invalid 'first' line number"))?;
        let last = Self::arg_by_tag_or_pos(args, "last", 2)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .ok_or_else(|| rt_err("invalid 'last' line number"))?;
        let lines = self.read_srcfile_lines(*eid);
        if first > last || last < 1 {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        }
        let lo = usize::try_from(first.max(1).saturating_sub(1)).unwrap_or(0);
        let hi = usize::try_from(last).unwrap_or(0).min(lines.len());
        let slice = lines.get(lo..hi).unwrap_or(&[]).to_vec();
        Ok(EvalOutput::vis(RVal::chr_vec(slice)))
    }

    /// Reads cached `lines` from a `"srcfile"` environment (re-reading from `VfsPort` if empty and `isFile`).
    ///
    /// # Arguments
    /// * `eid` - `"srcfile"` environment id in `self.envs`.
    ///
    /// # Returns
    /// Vector of source lines.
    fn read_srcfile_lines(&mut self, eid: u32) -> Vec<Option<String>> {
        let cached = self
            .lookup_var(eid, "lines", false)
            .ok()
            .and_then(|v| to_chr_vec(&v).ok())
            .unwrap_or_default();
        if !cached.is_empty() {
            return cached;
        }
        self.lookup_var(eid, "filename", false)
            .ok()
            .and_then(|v| to_chr_vec(&v).ok())
            .and_then(|chrs| chrs.first().cloned().flatten())
            .and_then(|fname| {
                let resolved = self.io_host.vfs.resolve_path(&fname);
                self.io_host.vfs.read_file(&resolved).ok()
            })
            .map_or_default(|bytes| {
                split_source_lines_for_srcfile(&String::from_utf8_lossy(&bytes))
            })
    }

    /// Resolves `srcref` on `x` (`x` itself if already `"srcref"`, else `attr(x, "srcref")` or `body(x)`'s `srcref`).
    ///
    /// # Arguments
    /// * `x` - Target [`RVal`].
    ///
    /// # Returns
    /// Extracted `srcref` [`RVal`] if present.
    fn extract_srcref_obj(&self, x: &RVal) -> Option<RVal> {
        if self.class_of(x).iter().any(|c| c == "srcref") {
            return Some(x.clone());
        }
        if let Some(sr) = self
            .val_attrs(x)
            .and_then(|a| a.custom.get("srcref"))
            .cloned()
        {
            return Some(sr);
        }
        if let RVal::Closure(cl) = x {
            return cl
                .body
                .attrs()
                .and_then(|a| {
                    a.custom
                        .get("wholeSrcref")
                        .or_else(|| a.custom.get("srcref"))
                })
                .cloned();
        }
        None
    }

    /// Evaluates `getSrcref(x)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Attached `srcref` or `NULL` [`EvalOutput`].
    pub(super) fn eval_get_srcref(&self, args: &[(Option<String>, RVal)]) -> EvalOutput {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        if let RVal::List(lb) = x
            && lb.is_expr_vec
            && let Some(sr) = lb.attrs.custom.get("srcref").cloned()
        {
            return EvalOutput::vis(sr);
        }
        EvalOutput::vis(self.extract_srcref_obj(x).unwrap_or(RVal::Null))
    }

    /// Evaluates `getSrcFilename(x, full.names = FALSE, unique = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Character vector [`EvalOutput`] containing the source filename (or `character(0)`).
    ///
    /// # Errors
    /// Propagates invalid `full.names` condition errors.
    pub(super) fn eval_get_src_filename(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let full_names = match Self::arg_by_tag_or_pos(args, "full.names", 1) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let Some(sr) = self.extract_srcref_obj(x) else {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        };
        let sf_opt = sr
            .attrs()
            .and_then(|a| a.custom.get("srcfile"))
            .cloned()
            .or_else(|| {
                if let RVal::List(lb) = &sr {
                    lb.elems
                        .first()
                        .and_then(|e| e.attrs())
                        .and_then(|a| a.custom.get("srcfile"))
                        .cloned()
                } else {
                    None
                }
            });
        let Some(RVal::Env(sf_eid)) = sf_opt else {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        };
        let raw_name = self
            .lookup_var(sf_eid, "filename", false)
            .ok()
            .and_then(|v| to_chr_vec(&v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let out_name = if full_names {
            raw_name
        } else {
            raw_name.rsplit('/').next().unwrap_or(&raw_name).to_owned()
        };
        Ok(EvalOutput::vis(RVal::scalar_str(out_name)))
    }

    /// Evaluates `getSrcLocation(x, which = "line", first = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Integer location coordinate(s) or `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `which` or `first` errors.
    pub(super) fn eval_get_src_location(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let which = Self::arg_by_tag_or_pos(args, "which", 1)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "line".to_owned());
        let first = match Self::arg_by_tag_or_pos(args, "first", 2) {
            None | Some(RVal::MissingArg) => true,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let Some(sr) = self.extract_srcref_obj(x) else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let coord_idx: usize = match (which.as_str(), first) {
            ("line", true) => 0,
            ("line", false) => 2,
            ("byte", true) => 1,
            ("byte", false) => 3,
            ("column", true) => 4,
            ("column", false) => 5,
            ("parse", true) => 6,
            ("parse", false) => 7,
            _ => return Err(rt_err("invalid 'which' in getSrcLocation").into()),
        };
        let mut warns = Vec::new();
        if let RVal::List(lb) = &sr {
            let mut out = Vec::with_capacity(lb.elems.len());
            for el in &lb.elems {
                let ints = to_int_vec(el, &mut warns).unwrap_or_default();
                out.push(ints.get(coord_idx).copied().unwrap_or(RInteger::NA));
            }
            return Ok(EvalOutput::vis(RVal::int_vec(out)));
        }
        let ints = to_int_vec(&sr, &mut warns)?;
        let val = ints.get(coord_idx).copied().unwrap_or(RInteger::NA);
        Ok(EvalOutput::vis(RVal::scalar_int(val)))
    }

    /// Formats a `"srcref"` object into its exact source lines (`as.character.srcref`).
    ///
    /// # Arguments
    /// * `sr` - Target `"srcref"` [`RVal`].
    ///
    /// # Returns
    /// Extracted source text lines spanned by `sr`.
    pub fn format_srcref_lines(&mut self, sr: &RVal) -> Vec<Option<String>> {
        let mut warns = Vec::new();
        let Ok(ints) = to_int_vec(sr, &mut warns) else {
            return Vec::new();
        };
        let Some(RVal::Env(sf_eid)) = sr.attrs().and_then(|a| a.custom.get("srcfile")).cloned()
        else {
            return Vec::new();
        };
        let l1 = ints.first().and_then(|i| i.to_finite_i32()).unwrap_or(1);
        let b1 = ints.get(1).and_then(|i| i.to_finite_i32()).unwrap_or(1);
        let l2 = ints.get(2).and_then(|i| i.to_finite_i32()).unwrap_or(l1);
        let b2 = ints.get(3).and_then(|i| i.to_finite_i32()).unwrap_or(b1);
        let all_lines = self.read_srcfile_lines(sf_eid);
        if l1 > l2 || l1 < 1 {
            return Vec::new();
        }
        let start_idx = usize::try_from(l1.saturating_sub(1)).unwrap_or(0);
        let end_idx = usize::try_from(l2).unwrap_or(0).min(all_lines.len());
        let mut out = Vec::new();
        for (offset, line_opt) in all_lines
            .get(start_idx..end_idx)
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            let cur_line = l1.saturating_add(i32::try_from(offset).unwrap_or(0));
            let Some(txt) = line_opt.as_deref() else {
                out.push(None);
                continue;
            };
            let lo_b = if cur_line == l1 {
                usize::try_from(b1.max(1).saturating_sub(1))
                    .unwrap_or(0)
                    .min(txt.len())
            } else {
                0
            };
            let hi_b = if cur_line == l2 {
                usize::try_from(b2.max(0))
                    .unwrap_or(txt.len())
                    .min(txt.len())
            } else {
                txt.len()
            };
            let safe_lo = clamp_char_boundary(txt, lo_b);
            let safe_hi = clamp_char_boundary(txt, hi_b.max(safe_lo));
            out.push(Some(txt.get(safe_lo..safe_hi).unwrap_or("").to_owned()));
        }
        out
    }

    /// Evaluates `as.character.srcref(x, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Character vector [`EvalOutput`] of formatted `srcref` lines.
    pub(super) fn eval_as_character_srcref(
        &mut self,
        args: &[(Option<String>, RVal)],
    ) -> EvalOutput {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let lines = self.format_srcref_lines(&x);
        EvalOutput::vis(RVal::chr_vec(lines))
    }

    /// Evaluates `print.srcref(x, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Invisible `x` [`EvalOutput`].
    pub(super) fn eval_print_srcref(&mut self, args: &[(Option<String>, RVal)]) -> EvalOutput {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        for opt in self.format_srcref_lines(&x) {
            let s = opt.unwrap_or_else(|| "NA".to_owned());
            self.emit_stdout_str(&format!("{s}\n"));
        }
        EvalOutput::invis(x)
    }

    /// Evaluates `print.srcfile(x, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Invisible `x` [`EvalOutput`].
    pub(super) fn eval_print_srcfile(&mut self, args: &[(Option<String>, RVal)]) -> EvalOutput {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let fname = if let RVal::Env(eid) = &x {
            self.lookup_var(*eid, "filename", false)
                .ok()
                .and_then(|v| to_chr_vec(&v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default()
        } else {
            String::new()
        };
        self.emit_stdout_str(&format!("{fname}\n"));
        EvalOutput::invis(x)
    }
}

/// Clamps `byte_pos` down to the nearest UTF-8 character boundary in `s`.
///
/// # Arguments
/// * `s` - UTF-8 string slice.
/// * `byte_pos` - Candidate byte index (`<= s.len()`).
///
/// # Returns
/// Validated UTF-8 char boundary `<= byte_pos`.
fn clamp_char_boundary(s: &str, byte_pos: usize) -> usize {
    let mut p = byte_pos.min(s.len());
    while p > 0 && !s.is_char_boundary(p) {
        p = p.saturating_sub(1);
    }
    p
}
