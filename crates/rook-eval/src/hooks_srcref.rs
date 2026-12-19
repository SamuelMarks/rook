// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Environment hooks, weakrefs, finalizers, `AltRep`, and `srcref` (`rook-eval::hooks_srcref`).
//!
//! Implements active/locked bindings, ephemeron weak references, `reg.finalizer`, `srcref`/`srcfile`
//! source provenance, and 64-bit `lengths()`.

use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use crate::ffi_eval::extract_extptr_id;
use crate::lower_ast::lower_ast_module;
use crate::value::{
    AltRepBox, AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::{EnvGenId, VarSlot, Vm};
use rook_ast::{AstModule, ExprKind};
use rook_core::{
    ActiveBindingId, AltRepClassId, ExprId, FileId, FinalizerId, RDouble, RInteger, RLogical, Span,
    WeakRefId,
};
use rook_error::RookResult;
use rook_lexer::TokenKind;
use rook_parser::parse_source_for_version;
use rook_rt::{
    AltRepBacking, AltRepStateDeserializer, ConstantRepScalar, DeferredCoerceAltRep,
    DeferredCoerceTarget, ReadOnlySliceViewAltRep, u64_to_f64_lossless_hi_lo,
};
use rook_source::SymbolInterner;
use std::rc::Rc;

/// Minimum repetition or lazy coercion element count before base `rep()` / `as.character()` / `as.double()`
/// automatically returns a deferred [`RVal::AltRep`] vector.
pub const ALTREP_AUTO_THRESHOLD: u64 = 1024;

/// Maximum exact integer representable without precision loss in an IEEE-754 `f64` (`2^53 - 1`, R's `R_XLEN_T_MAX` ceiling).
pub const MAX_LONG_VEC_LEN_U64: u64 = 9_007_199_254_740_991;

/// Ephemeron weak-reference slot managed by [`Vm`]'s mark-sweep collector.
#[derive(Debug, Clone)]
pub struct WeakRefSlot {
    /// Strongly-typed 1-based weak-reference identifier.
    pub id: WeakRefId,
    /// Weakly held key (`RVal::Env` or `RVal::ExternalPtr`; cleared to `RVal::Null` upon sweep).
    pub key: RVal,
    /// Ephemeron value kept alive iff `self` AND `self.key` are reachable (`RVal::Null` once cleared).
    pub value: RVal,
    /// Optional R closure/builtin invoked post-sweep with the dying `key` when `key` becomes unreachable.
    pub finalizer: Option<RVal>,
    /// Whether `finalizer` should also run during [`crate::RSession`] shutdown if `key` is still live.
    pub onexit: bool,
    /// `true` once cleared or finalized so `finalizer` executes at most once.
    pub fired: bool,
}

/// GC-collectible target monitored by a [`RegisteredFinalizer`] (`reg.finalizer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalizerTarget {
    /// Generational lexical environment handle (`eid > Vm::GLOBAL_ENV`).
    Env(
        /// Generational environment handle.
        EnvGenId,
    ),
    /// One-based `ExternalPtr` entry identifier in [`crate::ffi_eval::FfiExtPtrTable`].
    ExtPtr(
        /// External pointer table id.
        u32,
    ),
}

/// R finalizer registration created by `reg.finalizer(e, f, onexit = FALSE)`.
#[derive(Debug, Clone)]
pub struct RegisteredFinalizer {
    /// Monotonic 1-based finalizer identifier.
    pub id: FinalizerId,
    /// Monitored environment or external pointer target.
    pub target: FinalizerTarget,
    /// R callable (`Closure` or `Builtin`) invoked with 1 argument (`e`).
    pub callback: RVal,
    /// Attributes captured from `e` at registration time (`ExternalPtr` attributes).
    pub saved_attrs: RAttrs,
    /// When `true`, `callback` also runs deterministically on [`crate::RSession`] shutdown.
    pub onexit: bool,
    /// `true` once queued for post-sweep or shutdown execution.
    pub fired: bool,
}

/// Queued post-sweep R finalizer invocation (`callback(arg)`), executed strictly after arena sweep finishes.
#[derive(Debug, Clone)]
pub struct PendingFinalizerCall {
    /// Finalizer callable (`Closure` or `Builtin`).
    pub callback: RVal,
    /// Single target argument (`RVal::Env` or `RVal::ExternalPtr`) passed to `callback`.
    pub arg: RVal,
}

/// Returns `true` when `name` is handled by [`Vm::eval_hooks_or_srcref_builtin`].
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// `true` if `name` belongs to Phase 9 hooks, weakrefs/finalizers, `AltRep` helpers, `srcref`, or `lengths`.
#[must_use]
pub fn is_hooks_or_srcref_builtin(name: &str) -> bool {
    matches!(
        name,
        "makeActiveBinding"
            | "bindingIsActive"
            | "lockEnvironment"
            | "environmentIsLocked"
            | "lockBinding"
            | "unlockBinding"
            | "bindingIsLocked"
            | "reg.finalizer"
            | "gc"
            | ".rook_make_weakref"
            | ".rook_weakref_key"
            | ".rook_weakref_value"
            | ".rook_is_altrep"
            | ".rook_altrep_class"
            | ".rook_constant_rep"
            | ".rook_deferred_coerce"
            | ".rook_slice_view"
            | "srcfile"
            | "srcfilecopy"
            | "srcref"
            | "getSrcLines"
            | "getSrcref"
            | "getSrcFilename"
            | "getSrcLocation"
            | "as.character.srcref"
            | "print.srcref"
            | "print.srcfile"
            | "lengths"
    )
}

/// Extracts a non-empty symbol or 1-element character string argument (`sym` in binding primitives).
///
/// # Arguments
/// * `arg` - Optional argument [`RVal`].
///
/// # Returns
/// Symbol name string.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when missing, `NA`, empty, or not a symbol/character scalar.
pub fn extract_binding_sym_arg(arg: Option<&RVal>) -> RookResult<String> {
    let Some(val) = arg else {
        return Err(rt_err("argument \"sym\" is missing, with no default"));
    };
    if let RVal::Symbol(s) = val {
        if s.is_empty() {
            return Err(rt_err("zero-length variable name"));
        }
        return Ok(s.clone());
    }
    if val.typeof_str() != "character" || val.r_len_u64() != 1 {
        return Err(rt_err("only symbol or character(1) 'sym' expected"));
    }
    let chrs = to_chr_vec(val).unwrap_or_default();
    let name = chrs
        .first()
        .cloned()
        .flatten()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| rt_err("zero-length or NA variable name"))?;
    Ok(name)
}

/// Extracts a required [`RVal::Env`] argument (`env` in binding/lock primitives).
///
/// # Arguments
/// * `arg` - Optional argument [`RVal`].
/// * `default_env` - Optional default environment id when `arg` is `None`.
///
/// # Returns
/// Resolved environment id in `Vm::envs`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `arg` is not an environment.
pub fn extract_env_arg(arg: Option<&RVal>, default_env: Option<u32>) -> RookResult<u32> {
    match arg {
        None | Some(RVal::MissingArg) => {
            default_env.ok_or_else(|| rt_err("use of NULL environment is defunct"))
        }
        Some(RVal::Env(eid)) => Ok(*eid),
        Some(_) => Err(rt_err("not an environment")),
    }
}

/// Parses a non-negative 64-bit vector length or count from an integer or exact-integer `double` scalar.
///
/// # Arguments
/// * `val` - Scalar numeric [`RVal`].
///
/// # Returns
/// Non-negative `u64` length (`<= MAX_LONG_VEC_LEN_U64`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on empty, negative, `NA`/`NaN`, or out-of-range length arguments.
pub fn parse_nonneg_u64_len(val: &RVal) -> RookResult<u64> {
    let mut warns = Vec::new();
    let dbls = to_dbl_vec(val, &mut warns)?;
    let Some(&first) = dbls.first() else {
        return Err(rt_err("invalid 'length' argument"));
    };
    if dbls.len() != 1 || first.is_na_or_nan() || first.is_infinite() {
        return Err(rt_err("invalid 'length' argument"));
    }
    let f = first.to_f64().trunc();
    if f < 0.0 || f > u64_to_f64_lossless_hi_lo(MAX_LONG_VEC_LEN_U64) {
        return Err(rt_err("invalid 'length' argument"));
    }
    Ok(format!("{f:.0}").parse::<u64>().unwrap_or(0))
}

/// Precomputed 0-based line-start byte offsets for O(log L) `srcref` coordinate lookup.
struct SrcrefLineTable {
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
    fn new(source: &str) -> Self {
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
    fn line_byte_col_1based(&self, source: &str, byte_offset: usize) -> (i32, i32, i32) {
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
    // `last_byte` / `last_col` point to the inclusive final character of `span` when non-empty.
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

    let mut top_srcrefs = Vec::with_capacity(module.top_stmts.len());
    for (&stmt_id, lowered_val) in module.top_stmts.iter().zip(lowered.iter_mut()) {
        let _ = module.arena.stmt(stmt_id).map(|stmt| {
            let sr = make_srcref_rval(
                srcfile.clone(),
                compute_srcref_lloc_with_table(source, &line_table, stmt.span),
            );
            annotate_lowered_expr(
                &module,
                source,
                &line_table,
                &srcfile,
                stmt.expr,
                lowered_val,
            );
            top_srcrefs.push(sr);
        });
    }
    Ok((lowered, srcfile, top_srcrefs))
}

/// Recursively attaches `srcref` / `srcfile` / `wholeSrcref` metadata onto lowered `{` blocks,
/// `function` definitions (via 3rd `srcref` argument), and `Call` nodes.
///
/// # Arguments
/// * `module` - Parsed [`AstModule`].
/// * `source` - Original UTF-8 source text.
/// * `line_table` - Precomputed line-start offset index for `source`.
/// * `srcfile` - `"srcfile"` [`RVal::Env`].
/// * `expr_id` - AST [`ExprId`] corresponding to `val`.
/// * `val` - Mutable lowered [`RVal`].
#[allow(clippy::too_many_lines)]
fn annotate_lowered_expr(
    module: &AstModule,
    source: &str,
    line_table: &SrcrefLineTable,
    srcfile: &RVal,
    expr_id: ExprId,
    val: &mut RVal,
) {
    let RVal::Call(rc) = val else {
        return;
    };
    let _ = module.arena.expr(expr_id).map(|node| {
        let expr_sr = make_srcref_rval(
            srcfile.clone(),
            compute_srcref_lloc_with_table(source, line_table, node.span),
        );
        let lc = Rc::make_mut(rc);
        match &node.kind {
            ExprKind::Lambda { body, .. } => {
                let _ = lc.args.get_mut(1).map(|(_, body_rval)| {
                    annotate_lowered_expr(module, source, line_table, srcfile, *body, body_rval);
                });
                lc.args.push((None, expr_sr.clone()));
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
                lc.attrs
                    .custom
                    .insert("srcfile".to_owned(), srcfile.clone());
            }
            ExprKind::Block { stmts } => {
                let brace_span = usize::try_from(node.first_token)
                    .ok()
                    .and_then(|i| module.tokens.get(i))
                    .filter(|t| matches!(t.kind, TokenKind::LBrace))
                    .map_or(node.span, |t| t.span);
                let mut block_srcrefs = Vec::with_capacity(stmts.len().saturating_add(1));
                block_srcrefs.push(make_srcref_rval(
                    srcfile.clone(),
                    compute_srcref_lloc_with_table(source, line_table, brace_span),
                ));
                for (&sid, (_, stmt_rval)) in stmts.iter().zip(lc.args.iter_mut()) {
                    let _ = module.arena.stmt(sid).map(|s_node| {
                        block_srcrefs.push(make_srcref_rval(
                            srcfile.clone(),
                            compute_srcref_lloc_with_table(source, line_table, s_node.span),
                        ));
                        annotate_lowered_expr(
                            module,
                            source,
                            line_table,
                            srcfile,
                            s_node.expr,
                            stmt_rval,
                        );
                    });
                }
                lc.attrs.custom.insert(
                    "srcref".to_owned(),
                    RVal::list_with_names(block_srcrefs, None),
                );
                lc.attrs
                    .custom
                    .insert("srcfile".to_owned(), srcfile.clone());
                lc.attrs.custom.insert("wholeSrcref".to_owned(), expr_sr);
            }
            ExprKind::Assign { op, lhs, rhs } => {
                if matches!(&lc.head, RVal::Symbol(h) if h == "(") {
                    let _ = lc.args.first_mut().map(|(_, inner_val)| {
                        annotate_lowered_expr(
                            module, source, line_table, srcfile, expr_id, inner_val,
                        );
                    });
                } else {
                    let pair = if op.is_rightward() {
                        [*rhs, *lhs]
                    } else {
                        [*lhs, *rhs]
                    };
                    for (eid, (_, rv)) in pair.into_iter().zip(lc.args.iter_mut()) {
                        annotate_lowered_expr(module, source, line_table, srcfile, eid, rv);
                    }
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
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
                    annotate_lowered_expr(module, source, line_table, srcfile, eid, rv);
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::While { cond, body } => {
                for (eid, (_, rv)) in [*cond, *body].into_iter().zip(lc.args.iter_mut()) {
                    annotate_lowered_expr(module, source, line_table, srcfile, eid, rv);
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::Repeat { body } => {
                let _ = lc.args.first_mut().map(|(_, b_rv)| {
                    annotate_lowered_expr(module, source, line_table, srcfile, *body, b_rv);
                });
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::For { iter, body, .. } => {
                for (eid, (_, rv)) in [*iter, *body].into_iter().zip(lc.args.iter_mut().skip(1)) {
                    annotate_lowered_expr(module, source, line_table, srcfile, eid, rv);
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::Call { callee, args } => {
                annotate_lowered_expr(module, source, line_table, srcfile, *callee, &mut lc.head);
                for (&aid, (_, arg_rv)) in args.iter().zip(lc.args.iter_mut()) {
                    let _ = module
                        .arena
                        .arg(aid)
                        .ok()
                        .and_then(|a| a.value)
                        .map(|veid| {
                            annotate_lowered_expr(
                                module, source, line_table, srcfile, veid, arg_rv,
                            );
                        });
                }
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::Unary { operand, .. } => {
                let _ = lc.args.first_mut().map(|(_, o_rv)| {
                    annotate_lowered_expr(module, source, line_table, srcfile, *operand, o_rv);
                });
                lc.attrs.custom.insert("srcref".to_owned(), expr_sr);
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                for (eid, (_, rv)) in [*lhs, *rhs].into_iter().zip(lc.args.iter_mut()) {
                    annotate_lowered_expr(module, source, line_table, srcfile, eid, rv);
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
    });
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
            .and_then(|v| crate::coerce::to_lgl_vec(v).ok())
            .and_then(|lv| lv.first().copied())
            == Some(RLogical::True)
    }

    /// Validates that `elem_count * elem_bytes` fits within `self.pointer_width`.
    ///
    /// Raises `E0906` ([`rook_error::RookError::WasmMemoryLimitExceeded`]) on 32-bit `wasm32` targets.
    ///
    /// # Arguments
    /// * `elem_count` - Logical 64-bit element count.
    /// * `elem_bytes` - Element byte width (`1`, `4`, `8`, or `16`).
    ///
    /// # Returns
    /// `Ok(())` when allowed on the active target pointer width.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmMemoryLimitExceeded`] (`E0906`) on `PointerWidth::Bits32` overflow,
    /// or [`rook_error::RookError::Runtime`] if `elem_count > MAX_LONG_VEC_LEN_U64`.
    pub fn check_long_vector_allowed(&self, elem_count: u64, elem_bytes: u64) -> RookResult<()> {
        if elem_count > MAX_LONG_VEC_LEN_U64 {
            return Err(rt_err(
                "long vectors above 2^53 - 1 elements are not supported",
            ));
        }
        let _ = self
            .pointer_width
            .check_alloc_bytes(elem_count, elem_bytes.max(1))?;
        Ok(())
    }

    /// Registers a custom Rust [`AltRepBacking`] class in `self.altrep_registry`.
    ///
    /// # Arguments
    /// * `class_name` - Non-empty class identifier.
    /// * `package_name` - Owning package or embedder name.
    /// * `deserializer` - Optional `RDS` state byte decoder.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Propagates empty-name validation errors from [`rook_rt::AltRepRegistry::register_rust_class`].
    pub fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        deserializer: Option<AltRepStateDeserializer>,
    ) -> RookResult<AltRepClassId> {
        self.altrep_registry
            .register_rust_class(class_name, package_name, deserializer)
    }

    /// Instantiates a registered Rust [`AltRepBacking`] into an [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `backing` - Concrete [`AltRepBacking`] implementation.
    ///
    /// # Returns
    /// Wrapped [`RVal::AltRep`].
    ///
    /// # Errors
    /// Propagates unknown `class_id` or 32-bit `E0906` bounds errors.
    pub fn make_altrep_rval(
        &mut self,
        class_id: AltRepClassId,
        backing: Rc<dyn AltRepBacking>,
    ) -> RookResult<RVal> {
        self.check_long_vector_allowed(backing.len(), 8)?;
        let vec = self.altrep_registry.instantiate(class_id, backing)?;
        Ok(RVal::AltRep(Rc::new(AltRepBox::new(vec))))
    }

    /// Wraps a zero-copy read-only `Rc<[RDouble]>` buffer into a [`rook_rt::ReadOnlySliceViewAltRep`] [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `slice` - Shared read-only [`RDouble`] slice.
    ///
    /// # Returns
    /// Zero-copy [`RVal::AltRep`] that materializes only on first mutation.
    pub fn make_slice_view_f64_rval(&mut self, slice: Rc<[RDouble]>) -> RVal {
        let vec = self
            .altrep_registry
            .make_readonly_slice_view(ReadOnlySliceViewAltRep::from_f64_slice(slice));
        RVal::AltRep(Rc::new(AltRepBox::new(vec)))
    }

    /// Wraps a zero-copy read-only `Rc<[RInteger]>` buffer into a [`rook_rt::ReadOnlySliceViewAltRep`] [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `slice` - Shared read-only [`RInteger`] slice.
    ///
    /// # Returns
    /// Zero-copy [`RVal::AltRep`] that materializes only on first mutation.
    pub fn make_slice_view_i32_rval(&mut self, slice: Rc<[RInteger]>) -> RVal {
        let vec = self
            .altrep_registry
            .make_readonly_slice_view(ReadOnlySliceViewAltRep::from_i32_slice(slice));
        RVal::AltRep(Rc::new(AltRepBox::new(vec)))
    }

    /// Wraps a little-endian `f64` byte buffer (`mmap`, WASM `Float64Array`, or lazy `RDS` column) into [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `bytes` - Shared byte buffer whose length is a multiple of `8`.
    ///
    /// # Returns
    /// Zero-copy [`RVal::AltRep`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `bytes.len()` is not a multiple of `8`.
    pub fn make_mmap_f64_bytes_rval(&mut self, bytes: Rc<[u8]>) -> RookResult<RVal> {
        let view = ReadOnlySliceViewAltRep::from_le_f64_bytes(bytes)?;
        let vec = self.altrep_registry.make_readonly_slice_view(view);
        Ok(RVal::AltRep(Rc::new(AltRepBox::new(vec))))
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

    /// Drains and executes all post-sweep R finalizers queued in `self.pending_finalizers`
    /// strictly outside the mark-sweep traversal.
    ///
    /// # Returns
    /// `Ok(())` once the queue is empty.
    ///
    /// # Errors
    /// Propagates uncaught errors signaled by a finalizer callback.
    pub fn drain_pending_finalizers(&mut self) -> FlowResult<()> {
        while !self.pending_finalizers.is_empty() {
            let batch = core::mem::take(&mut self.pending_finalizers);
            let mut c_ext_objs = Vec::new();
            for item in batch {
                if let RVal::ExternalPtr(ref ep) = item.arg {
                    c_ext_objs.extend(ep.obj.clone());
                }
                let _ = self.invoke_evaluated_callable(
                    item.callback,
                    vec![(None, item.arg)],
                    Self::GLOBAL_ENV,
                )?;
            }
            for obj in c_ext_objs {
                obj.state.borrow_mut().run_finalizer_once();
            }
        }
        Ok(())
    }

    /// Runs all unfired `onexit = TRUE` R finalizers (`reg.finalizer` and weak references) plus
    /// remaining `ExternalPtr` C finalizers during deterministic session shutdown.
    pub fn run_onexit_finalizers(&mut self) {
        let _ = self.drain_pending_finalizers();
        let mut shutdown_calls: Vec<PendingFinalizerCall> = Vec::new();
        for idx in 0..self.finalizers.len() {
            let maybe_item = self
                .finalizers
                .get(idx)
                .filter(|f| !f.fired && f.onexit)
                .map(|f| (f.target, f.callback.clone(), f.saved_attrs.clone()));
            if let Some((target, callback, saved_attrs)) = maybe_item {
                let _ = self.finalizers.get_mut(idx).map(|fin_mut| {
                    fin_mut.fired = true;
                });
                match target {
                    FinalizerTarget::Env(egen) => {
                        let _ = self.resolve_env_gen(egen).map(|_| {
                            shutdown_calls.push(PendingFinalizerCall {
                                callback,
                                arg: RVal::Env(egen.slot),
                            });
                        });
                    }
                    FinalizerTarget::ExtPtr(ext_id) => {
                        let eb = crate::value::ExtPtrBox {
                            id: ext_id,
                            obj: self.ffi_extptrs.get(ext_id).cloned(),
                            attrs: saved_attrs,
                        };
                        let arg = RVal::ExternalPtr(Rc::new(eb));
                        shutdown_calls.push(PendingFinalizerCall { callback, arg });
                    }
                }
            }
        }
        for wr in &mut self.weakrefs {
            if !wr.fired && wr.onexit {
                wr.fired = true;
                let dying_key = core::mem::replace(&mut wr.key, RVal::Null);
                wr.value = RVal::Null;
                let _ = wr.finalizer.take().map(|cb| {
                    shutdown_calls.push(PendingFinalizerCall {
                        callback: cb,
                        arg: dying_key,
                    });
                });
            }
        }
        for call in shutdown_calls {
            let _ = self.invoke_evaluated_callable(
                call.callback,
                vec![(None, call.arg)],
                Self::GLOBAL_ENV,
            );
        }
        self.ffi_extptrs.sweep_unmarked(|_| false);
    }

    /// Dispatches Phase 9 active/locked binding, weakref, finalizer, `AltRep`, `srcref`, and `lengths` builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates lock violations, invalid argument errors, or 32-bit `E0906` limits.
    #[allow(clippy::too_many_lines)]
    pub fn eval_hooks_or_srcref_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "makeActiveBinding" => self.eval_make_active_binding(args),
            "bindingIsActive" => self.eval_binding_is_active(args),
            "lockEnvironment" => self.eval_lock_environment(args),
            "environmentIsLocked" => self.eval_environment_is_locked(args),
            "lockBinding" => self.eval_set_binding_lock(args, true),
            "unlockBinding" => self.eval_set_binding_lock(args, false),
            "bindingIsLocked" => self.eval_binding_is_locked(args),
            "reg.finalizer" => self.eval_reg_finalizer(args),
            "gc" => self.eval_gc_builtin(args),
            ".rook_make_weakref" => self.eval_make_weakref(args),
            ".rook_weakref_key" => self.eval_weakref_accessor(args, true),
            ".rook_weakref_value" => self.eval_weakref_accessor(args, false),
            ".rook_is_altrep" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                    x,
                    RVal::AltRep(_) | RVal::CompactSeq(..)
                ))))
            }
            ".rook_altrep_class" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                match x {
                    RVal::CompactSeq(..) => Ok(EvalOutput::vis(RVal::chr_vec(vec![
                        Some("base".to_owned()),
                        Some("compact_arith_seq".to_owned()),
                    ]))),
                    RVal::AltRep(ab) => Ok(EvalOutput::vis(RVal::chr_vec(vec![
                        Some(ab.vec.package_name.clone()),
                        Some(ab.vec.class_name.clone()),
                    ]))),
                    RVal::Null
                    | RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::Atomic(_)
                    | RVal::List(_)
                    | RVal::Call(_)
                    | RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::Env(_)
                    | RVal::S4(_)
                    | RVal::ExternalPtr(_)
                    | RVal::WeakRef(_) => Ok(EvalOutput::vis(RVal::Null)),
                }
            }
            ".rook_constant_rep" => self.eval_rook_constant_rep(args),
            ".rook_deferred_coerce" => self.eval_rook_deferred_coerce(args),
            ".rook_slice_view" => self.eval_rook_slice_view(args),
            "srcfile" => self.eval_srcfile_builtin(args),
            "srcfilecopy" => self.eval_srcfilecopy_builtin(args),
            "srcref" => self.eval_srcref_builtin(args),
            "getSrcLines" => self.eval_get_src_lines(args),
            "getSrcref" => Ok(self.eval_get_srcref(args)),
            "getSrcFilename" => self.eval_get_src_filename(args),
            "getSrcLocation" => self.eval_get_src_location(args),
            "as.character.srcref" => Ok(self.eval_as_character_srcref(args)),
            "print.srcref" => Ok(self.eval_print_srcref(args)),
            "print.srcfile" => Ok(self.eval_print_srcfile(args)),
            _ => self.eval_lengths_builtin(args, env_id),
        }
    }

    /// Evaluates `makeActiveBinding(sym, fun, env = .GlobalEnv)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid symbol/function/environment or locked-binding errors.
    fn eval_make_active_binding(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sym = extract_binding_sym_arg(Self::arg_by_tag_or_pos(args, "sym", 0))?;
        let fun = Self::arg_by_tag_or_pos(args, "fun", 1)
            .cloned()
            .unwrap_or(RVal::Null);
        if !matches!(fun, RVal::Closure(_) | RVal::Builtin(_)) {
            return Err(rt_err("second argument must be a function").into());
        }
        let eid = extract_env_arg(
            Self::arg_by_tag_or_pos(args, "env", 2),
            Some(Self::GLOBAL_ENV),
        )?;
        self.check_env_mutable(eid, &sym)?;
        let idx = usize::try_from(eid).unwrap_or(usize::MAX);
        let raw_ab = self.next_active_binding_raw;
        self.next_active_binding_raw = self.next_active_binding_raw.saturating_add(1);
        let ab_id = ActiveBindingId::from_raw(raw_ab).unwrap_or(ActiveBindingId::MIN);

        let Some(env) = self.envs.get_mut(idx) else {
            return Err(rt_err("invalid environment").into());
        };
        if env.locked_bindings.contains(&sym) {
            return Err(
                rt_err(format!("cannot change value of locked binding for '{sym}'")).into(),
            );
        }
        match env.bindings.get(&sym) {
            Some(VarSlot::ActiveBinding { .. }) => {}
            Some(
                VarSlot::Eager(_) | VarSlot::Promise { .. } | VarSlot::Missing | VarSlot::Dots(_),
            ) => {
                return Err(rt_err("symbol already has a regular binding").into());
            }
            None => {
                if env.is_locked {
                    return Err(rt_err("cannot add bindings to a locked environment").into());
                }
            }
        }
        env.bindings.insert(
            sym,
            VarSlot::ActiveBinding {
                id: ab_id,
                func: fun,
                locked: false,
            },
        );
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `bindingIsActive(sym, env)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing binding or invalid environment errors.
    fn eval_binding_is_active(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sym = extract_binding_sym_arg(Self::arg_by_tag_or_pos(args, "sym", 0))?;
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 1), None)?;
        let env = self
            .envs
            .get(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        let Some(slot) = env.bindings.get(&sym) else {
            return Err(rt_err(format!("no binding for \"{sym}\"")).into());
        };
        Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
            slot,
            VarSlot::ActiveBinding { .. }
        ))))
    }

    /// Evaluates `lockEnvironment(env, bindings = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid environment or `bindings` condition errors.
    fn eval_lock_environment(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 0), None)?;
        let lock_bindings = match Self::arg_by_tag_or_pos(args, "bindings", 1) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let env = self
            .envs
            .get_mut(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        env.is_locked = true;
        if lock_bindings {
            let keys: Vec<String> = env.bindings.keys().cloned().collect();
            for k in keys {
                env.locked_bindings.insert(k.clone());
                if let Some(VarSlot::ActiveBinding { locked, .. }) = env.bindings.get_mut(&k) {
                    *locked = true;
                }
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `environmentIsLocked(env)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid environment errors.
    fn eval_environment_is_locked(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 0), None)?;
        let env = self
            .envs
            .get(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        Ok(EvalOutput::vis(RVal::scalar_bool(
            env.is_locked || env.is_sealed,
        )))
    }

    /// Evaluates `lockBinding(sym, env)` (`lock = true`) and `unlockBinding(sym, env)` (`lock = false`).
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    /// * `lock` - `true` to lock the binding, `false` to unlock it.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing binding, sealed environment, or invalid argument errors.
    fn eval_set_binding_lock(&mut self, args: &[(Option<String>, RVal)], lock: bool) -> FlowResult {
        let sym = extract_binding_sym_arg(Self::arg_by_tag_or_pos(args, "sym", 0))?;
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 1), None)?;
        if !lock {
            self.check_env_mutable(eid, &sym)?;
        }
        let env = self
            .envs
            .get_mut(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        let Some(slot) = env.bindings.get_mut(&sym) else {
            return Err(rt_err(format!("no binding for \"{sym}\"")).into());
        };
        if lock {
            env.locked_bindings.insert(sym);
            if let VarSlot::ActiveBinding { locked, .. } = slot {
                *locked = true;
            }
        } else {
            env.locked_bindings.remove(&sym);
            if let VarSlot::ActiveBinding { locked, .. } = slot {
                *locked = false;
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `bindingIsLocked(sym, env)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing binding or invalid environment errors.
    fn eval_binding_is_locked(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let sym = extract_binding_sym_arg(Self::arg_by_tag_or_pos(args, "sym", 0))?;
        let eid = extract_env_arg(Self::arg_by_tag_or_pos(args, "env", 1), None)?;
        let env = self
            .envs
            .get(usize::try_from(eid).unwrap_or(usize::MAX))
            .ok_or_else(|| rt_err("invalid environment"))?;
        let Some(slot) = env.bindings.get(&sym) else {
            return Err(rt_err(format!("no binding for \"{sym}\"")).into());
        };
        let is_locked = env.is_sealed
            || env.locked_bindings.contains(&sym)
            || matches!(slot, VarSlot::ActiveBinding { locked: true, .. });
        Ok(EvalOutput::vis(RVal::scalar_bool(is_locked)))
    }

    /// Evaluates `reg.finalizer(e, f, onexit = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid target or non-function callback errors.
    fn eval_reg_finalizer(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let e = Self::arg_by_tag_or_pos(args, "e", 0).unwrap_or(&RVal::Null);
        let f = Self::arg_by_tag_or_pos(args, "f", 1)
            .cloned()
            .unwrap_or(RVal::Null);
        if !matches!(f, RVal::Closure(_) | RVal::Builtin(_)) {
            return Err(rt_err("second argument must be a function").into());
        }
        let onexit = match Self::arg_by_tag_or_pos(args, "onexit", 2) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let target = if let RVal::Env(eid) = e {
            if *eid <= Self::GLOBAL_ENV {
                return Err(rt_err("cannot set finalizer for persistent environment").into());
            }
            let egen = self
                .env_gen_id(*eid)
                .ok_or_else(|| rt_err("invalid environment for finalizer"))?;
            FinalizerTarget::Env(egen)
        } else if let Some(ext_id) = extract_extptr_id(e) {
            FinalizerTarget::ExtPtr(ext_id)
        } else {
            return Err(rt_err("first argument must be environment or external pointer").into());
        };

        let saved_attrs = e.attrs().cloned().unwrap_or_default();
        let raw_fid = u32::try_from(self.finalizers.len().saturating_add(1)).unwrap_or(1);
        let fid = FinalizerId::from_raw(raw_fid).unwrap_or(FinalizerId::MIN);
        self.finalizers.push(RegisteredFinalizer {
            id: fid,
            target,
            callback: f,
            saved_attrs,
            onexit,
            fired: false,
        });
        Ok(EvalOutput::vis(RVal::Null))
    }

    /// Evaluates `gc(verbose = FALSE, reset = FALSE, full = TRUE)`, running mark-sweep collection
    /// followed deterministically by the post-sweep finalization queue!
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// `2 x 2` numeric GC summary matrix [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid flag errors or uncaught finalizer errors.
    fn eval_gc_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        if let Some(v) =
            Self::arg_by_tag_or_pos(args, "verbose", 0).filter(|x| !matches!(x, RVal::MissingArg))
        {
            let _ = self.eval_scalar_cond(v)?;
        }
        if let Some(v) =
            Self::arg_by_tag_or_pos(args, "reset", 1).filter(|x| !matches!(x, RVal::MissingArg))
        {
            let _ = self.eval_scalar_cond(v)?;
        }
        if let Some(v) =
            Self::arg_by_tag_or_pos(args, "full", 2).filter(|x| !matches!(x, RVal::MissingArg))
        {
            let _ = self.eval_scalar_cond(v)?;
        }
        self.collect_garbage(&[]);
        self.drain_pending_finalizers()?;

        let live_envs = self.envs.len().saturating_sub(self.free_env_ids.len());
        let live_proms = self
            .promises
            .len()
            .saturating_sub(self.free_promise_ids.len());
        let ncells = RDouble::from_f64(u64_to_f64_lossless_hi_lo(
            u64::try_from(live_envs.saturating_add(live_proms)).unwrap_or(0),
        ));
        let vcells = RDouble::from_f64(u64_to_f64_lossless_hi_lo(self.gc_collections));
        let trig = RDouble::from_f64(u64_to_f64_lossless_hi_lo(
            u64::try_from(self.next_gc_threshold).unwrap_or(0),
        ));
        let attrs = RAttrs {
            dim: Some(vec![2, 2]),
            dimnames: Some(vec![
                Some(vec![Some("Ncells".to_owned()), Some("Vcells".to_owned())]),
                Some(vec![Some("used".to_owned()), Some("gc trigger".to_owned())]),
            ]),
            ..RAttrs::default()
        };
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(vec![ncells, vcells, trig, trig]),
            attrs,
            true,
        )))))
    }

    /// Evaluates `.rook_make_weakref(key, value = NULL, finalizer = NULL, onexit = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// [`RVal::WeakRef`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid key or non-function finalizer errors.
    fn eval_make_weakref(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let key = Self::arg_by_tag_or_pos(args, "key", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let valid_key = match &key {
            RVal::Null => true,
            RVal::Env(eid) => *eid > Self::GLOBAL_ENV,
            other @ (RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_)) => extract_extptr_id(other).is_some(),
        };
        if !valid_key {
            return Err(rt_err(
                "weak reference key must be a user environment, externalptr, or NULL",
            )
            .into());
        }
        let value = Self::arg_by_tag_or_pos(args, "value", 1)
            .cloned()
            .unwrap_or(RVal::Null);
        let fin_opt = match Self::arg_by_tag_or_pos(args, "finalizer", 2) {
            None | Some(RVal::Null | RVal::MissingArg) => None,
            Some(f @ (RVal::Closure(_) | RVal::Builtin(_))) => Some(f.clone()),
            Some(_) => {
                return Err(rt_err("weak reference finalizer must be a function or NULL").into());
            }
        };
        let onexit = match Self::arg_by_tag_or_pos(args, "onexit", 3) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let raw_wid = u32::try_from(self.weakrefs.len().saturating_add(1)).unwrap_or(1);
        let wid = WeakRefId::from_raw(raw_wid).unwrap_or(WeakRefId::MIN);
        let already_null = matches!(key, RVal::Null);
        self.weakrefs.push(WeakRefSlot {
            id: wid,
            key,
            value: if already_null { RVal::Null } else { value },
            finalizer: if already_null { None } else { fin_opt },
            onexit,
            fired: already_null,
        });
        Ok(EvalOutput::vis(RVal::WeakRef(wid)))
    }

    /// Evaluates `.rook_weakref_key(w)` (`is_key = true`) and `.rook_weakref_value(w)` (`is_key = false`).
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    /// * `is_key` - `true` to read the weak key, `false` to read the ephemeron value.
    ///
    /// # Returns
    /// Current key or value (`NULL` once cleared) [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-weakref or stale handle errors.
    fn eval_weakref_accessor(&self, args: &[(Option<String>, RVal)], is_key: bool) -> FlowResult {
        let Some(RVal::WeakRef(wid)) = Self::arg_by_tag_or_pos(args, "w", 0) else {
            return Err(rt_err("not a weak reference").into());
        };
        let slot = self
            .weakrefs
            .get(wid.zero_index())
            .ok_or_else(|| rt_err("invalid weak reference handle"))?;
        let out = if is_key {
            slot.key.clone()
        } else {
            slot.value.clone()
        };
        Ok(EvalOutput::vis(out))
    }

    /// Evaluates `.rook_constant_rep(val, n)` returning an `O(1)` [`rook_rt::ConstantRepAltRep`].
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// [`RVal::AltRep`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-scalar `val`, invalid `n`, or 32-bit `E0906` errors.
    fn eval_rook_constant_rep(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let val = Self::arg_by_tag_or_pos(args, "val", 0).unwrap_or(&RVal::Null);
        let n_arg = Self::arg_by_tag_or_pos(args, "n", 1).unwrap_or(&RVal::Null);
        let count = parse_nonneg_u64_len(n_arg)?;
        let RVal::Atomic(vb) = val else {
            return Err(rt_err(".rook_constant_rep requires a scalar atomic value").into());
        };
        if vb.storage.len() != 1 {
            return Err(rt_err(".rook_constant_rep requires a length-1 scalar value").into());
        }
        let (scalar, elem_bytes) = match &vb.storage {
            AtomicStorage::Logical(v) => (
                ConstantRepScalar::Logical(v.first().copied().unwrap_or(RLogical::Na)),
                4_u64,
            ),
            AtomicStorage::Integer(v) => (
                ConstantRepScalar::Int(v.first().copied().unwrap_or(RInteger::NA)),
                4_u64,
            ),
            AtomicStorage::Double(v) => (
                ConstantRepScalar::Double(v.first().copied().unwrap_or(RDouble::NA)),
                8_u64,
            ),
            AtomicStorage::Character(v) => (
                ConstantRepScalar::Character(v.first().cloned().flatten()),
                8_u64,
            ),
            AtomicStorage::Raw(_) | AtomicStorage::Complex(_) => {
                return Err(rt_err(
                    ".rook_constant_rep supports logical, integer, double, and character scalars",
                )
                .into());
            }
        };
        self.check_long_vector_allowed(count, elem_bytes)?;
        let vec = self.altrep_registry.make_constant_rep(scalar, count);
        Ok(EvalOutput::vis(RVal::AltRep(Rc::new(AltRepBox::new(vec)))))
    }

    /// Evaluates `.rook_deferred_coerce(x, target = "character")` returning a lazy [`rook_rt::DeferredCoerceAltRep`].
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// [`RVal::AltRep`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-integer `x`, invalid `target`, or 32-bit `E0906` errors.
    fn eval_rook_deferred_coerce(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let target_str = Self::arg_by_tag_or_pos(args, "target", 1)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "character".to_owned());
        let target = match target_str.as_str() {
            "double" | "numeric" => DeferredCoerceTarget::ToDouble,
            "character" => DeferredCoerceTarget::ToCharacter,
            _ => {
                return Err(rt_err(
                    "target must be \"character\" or \"double\" in .rook_deferred_coerce",
                )
                .into());
            }
        };
        match x {
            RVal::CompactSeq(seq, ..) => {
                self.check_long_vector_allowed(seq.len, 8)?;
                let vec = self
                    .altrep_registry
                    .make_deferred_coerce(DeferredCoerceAltRep::from_seq(*seq, target));
                Ok(EvalOutput::vis(RVal::AltRep(Rc::new(AltRepBox::new(vec)))))
            }
            RVal::Atomic(vb) => {
                let AtomicStorage::Integer(iv) = &vb.storage else {
                    return Err(rt_err(
                        ".rook_deferred_coerce requires an integer vector or compact sequence",
                    )
                    .into());
                };
                let vec = self.altrep_registry.make_deferred_coerce(
                    DeferredCoerceAltRep::from_int_buffer(Rc::from(iv.as_slice()), target),
                );
                Ok(EvalOutput::vis(RVal::AltRep(Rc::new(AltRepBox::new(vec)))))
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err(
                ".rook_deferred_coerce requires an integer vector or compact sequence",
            )
            .into()),
        }
    }

    /// Evaluates `.rook_slice_view(x)` wrapping a `double`, `integer`, or little-endian `raw` byte vector
    /// into a zero-copy [`rook_rt::ReadOnlySliceViewAltRep`].
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// [`RVal::AltRep`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates unsupported storage kind or unaligned raw byte length errors.
    fn eval_rook_slice_view(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let RVal::Atomic(vb) = x else {
            return Err(
                rt_err(".rook_slice_view requires a double, integer, or raw vector").into(),
            );
        };
        match &vb.storage {
            AtomicStorage::Double(ds) => Ok(EvalOutput::vis(
                self.make_slice_view_f64_rval(Rc::from(ds.as_slice())),
            )),
            AtomicStorage::Integer(is) => Ok(EvalOutput::vis(
                self.make_slice_view_i32_rval(Rc::from(is.as_slice())),
            )),
            AtomicStorage::Raw(bs) => Ok(EvalOutput::vis(
                self.make_mmap_f64_bytes_rval(Rc::from(bs.as_slice()))?,
            )),
            AtomicStorage::Logical(_) | AtomicStorage::Complex(_) | AtomicStorage::Character(_) => {
                Err(rt_err(".rook_slice_view requires a double, integer, or raw vector").into())
            }
        }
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
    fn eval_srcfile_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
    fn eval_srcfilecopy_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
    fn eval_srcref_builtin(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
    fn eval_get_src_lines(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
    fn eval_get_srcref(&self, args: &[(Option<String>, RVal)]) -> EvalOutput {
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
    fn eval_get_src_filename(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
    fn eval_get_src_location(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
    fn eval_as_character_srcref(&mut self, args: &[(Option<String>, RVal)]) -> EvalOutput {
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
    fn eval_print_srcref(&mut self, args: &[(Option<String>, RVal)]) -> EvalOutput {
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
    fn eval_print_srcfile(&mut self, args: &[(Option<String>, RVal)]) -> EvalOutput {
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

    /// Evaluates `lengths(x, use.names = TRUE)` returning `integer` when all element lengths fit `i32`
    /// and upgrading seamlessly to `double` when any element's 64-bit length exceeds `i32::MAX`!
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    /// * `_env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `integer` or `double` element-length vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-vector `x` or invalid `use.names` errors.
    fn eval_lengths_builtin(&self, args: &[(Option<String>, RVal)], _env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let use_names = match Self::arg_by_tag_or_pos(args, "use.names", 1) {
            None | Some(RVal::MissingArg) => true,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let out_names = if use_names {
            x.attrs().and_then(|a| a.names.clone())
        } else {
            None
        };
        let attrs = RAttrs {
            names: out_names,
            ..RAttrs::default()
        };
        match x {
            RVal::Null => Ok(EvalOutput::vis(RVal::int_vec(Vec::new()))),
            RVal::List(lb) => {
                let raw_lens: Vec<u64> = lb.elems.iter().map(RVal::r_len_u64).collect();
                let any_long = raw_lens.iter().any(|&n| i32::try_from(n).is_err());
                if any_long {
                    let dbls: Vec<RDouble> = raw_lens
                        .into_iter()
                        .map(|n| RDouble::from_f64(u64_to_f64_lossless_hi_lo(n)))
                        .collect();
                    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                        AtomicStorage::Double(dbls),
                        attrs,
                        true,
                    )))))
                } else {
                    let ints: Vec<RInteger> = raw_lens
                        .into_iter()
                        .map(|n| {
                            RInteger::from_finite_i32(i32::try_from(n).unwrap_or(0))
                                .unwrap_or(RInteger::ZERO)
                        })
                        .collect();
                    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                        AtomicStorage::Integer(ints),
                        attrs,
                        true,
                    )))))
                }
            }
            RVal::Atomic(_) | RVal::CompactSeq(..) | RVal::AltRep(_) => {
                let total = x.r_len_u64();
                if total > rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN {
                    let vec = self
                        .altrep_registry
                        .clone()
                        .make_constant_rep(ConstantRepScalar::Int(RInteger::ONE), total);
                    return Ok(EvalOutput::vis(RVal::AltRep(Rc::new(AltRepBox::new(vec)))));
                }
                let n = usize::try_from(total).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Integer(vec![RInteger::ONE; n]),
                    attrs,
                    true,
                )))))
            }
            RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("invalid 'x' argument to 'lengths'").into()),
        }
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
