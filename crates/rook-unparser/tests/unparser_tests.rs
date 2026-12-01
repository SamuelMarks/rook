// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain 02 corpus round-trip (`tree-sitter-r` + `posit-dev/air`), 10,000-AST property fuzzer,
//! and 100% branch-coverage tests for `rook-unparser`.

use rook_ast::{
    ArgLabel, ArgNode, AssignOp, AstArena, AstModule, BinaryOp, ExprKind, ExprNode, LambdaFlavor,
    MemberField, MemberKind, ParamName, ParamNode, StmtNode, SubsetKind, UnaryOp,
};
use rook_core::{
    ArgId, BytePos, ExprId, FileId, ParamId, RDouble, RInteger, RLogical, Span, StmtId, SymbolId,
};
use rook_error::{RookError, RookResult, ensure};
use rook_lit::parse_lit_directives;
use rook_parser::parse_source;
use rook_source::SymbolInterner;
use rook_unparser::{
    quote::is_syntactic_r_ident, unparse_canonical, unparse_lossless, verify_ast_roundtrip,
    verify_lossless_roundtrip,
};
use std::fs;
use std::path::{Path, PathBuf};

/// Collects all `.R` files recursively under `dir` in deterministic sorted order.
///
/// # Arguments
/// * `dir` - Root directory to walk.
/// * `out` - Destination path buffer list.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates filesystem I/O errors.
fn collect_r_files(dir: &Path, out: &mut Vec<PathBuf>) -> RookResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| RookError::io_with_path(dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.file_name().and_then(|s| s.to_str()) != Some("negative_syntax") {
                collect_r_files(&path, out)?;
            }
        } else if path.extension().and_then(|s| s.to_str()) == Some("R") {
            out.push(path);
        }
    }
    Ok(())
}

/// Enforces `unparse_lossless(parse(src)) == src` and `parse(unparse_canonical(parse(src))) == parse(src)`
/// across every valid `.R` file in `tests/conformance/02_parser/` (`tree-sitter-r`, `posit-dev/air`, and Domain 02).
#[test]
fn domain_02_full_corpus_satisfies_lossless_and_canonical_roundtrip() -> RookResult<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/02_parser");
    let mut r_files = Vec::new();
    collect_r_files(&root, &mut r_files)?;
    ensure(
        r_files.len() >= 95,
        "full tree-sitter-r + posit-dev/air + Domain 02 corpus present",
    )?;

    let mut failures = Vec::new();
    for path in &r_files {
        let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
        let mut interner = SymbolInterner::new();
        match parse_source(FileId::MIN, &src, &mut interner) {
            Ok(module) => {
                if let Err(e) = verify_lossless_roundtrip(&src, &module) {
                    failures.push(format!("{}: lossless: {e}", path.display()));
                } else if let Err(e) = verify_ast_roundtrip(&module, &interner) {
                    failures.push(format!("{}: ast: {e}", path.display()));
                }
            }
            Err(e) => {
                failures.push(format!("{}: parse: {e}", path.display()));
            }
        }
    }

    if !failures.is_empty() {
        let sep = String::from(char::from(0x0A));
        return Err(RookError::ToolQualityGate {
            tool: "rook-unparser",
            message: format!("{} failure(s):{sep}{}", failures.len(), failures.join(&sep)),
        });
    }
    Ok(())
}

/// Deterministic `SplitMix64` PRNG for reproducible 10,000-AST property generation.
struct SplitMix64(
    /// Internal 64-bit state.
    u64,
);

impl SplitMix64 {
    /// Advances state and returns next 64-bit random integer.
    ///
    /// # Returns
    /// Pseudorandom `u64`.
    const fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Picks a bounded index in `0..bound`.
    ///
    /// # Arguments
    /// * `bound` - Exclusive upper bound (`>= 1`).
    ///
    /// # Returns
    /// Index in `0..bound`.
    fn pick(&mut self, bound: usize) -> usize {
        let b64 = u64::try_from(bound).unwrap_or(1);
        let rem = self.next_u64().checked_rem(b64).unwrap_or(0);
        usize::try_from(rem).unwrap_or(0)
    }
}

/// Pre-interned symbol pool for fast 10,000-AST random generation.
struct GenPool {
    /// Syntactic and non-syntactic identifiers (`x`, `.y`, `if`, `a + b`, `..0`, `.2`, etc.).
    idents: Vec<(SymbolId, bool)>,
    /// Strings containing quotes, backslashes, newlines, tabs, CRs, and control chars.
    strings: Vec<SymbolId>,
    /// Custom `%...%` infix operator symbols.
    specials: Vec<SymbolId>,
}

/// Builds a [`GenPool`] exercising every identifier, string escape, and operator edge case.
///
/// # Arguments
/// * `interner` - Target [`SymbolInterner`].
///
/// # Returns
/// Populated [`GenPool`].
///
/// # Errors
/// Propagates interner errors.
fn build_gen_pool(interner: &mut SymbolInterner) -> RookResult<GenPool> {
    let bs = char::from(0x5C);
    let dq = char::from(0x22);
    let lf = char::from(0x0A);
    let cr = char::from(0x0D);
    let tab = char::from(0x09);
    let bell = char::from(0x07);

    let id_specs = [
        ("x", false),
        ("y_1", false),
        (".hidden", false),
        ("x", true),
        ("if", true),
        ("TRUE", false),
        (".2", false),
        ("1bad", false),
        ("..0", false),
        ("a + b", true),
        (&format!("bt`{bs}{lf}{cr}{tab}{bell}"), true),
    ];
    let mut idents = Vec::new();
    for (name, bt) in id_specs {
        idents.push((interner.intern(name)?, bt));
    }

    let str_specs = [
        "hello",
        "",
        &format!("quote{dq}bs{bs}lf{lf}cr{cr}tab{tab}ctrl{bell}"),
        "café 🚀",
    ];
    let mut strings = Vec::new();
    for s in str_specs {
        strings.push(interner.intern(s)?);
    }

    let specials = vec![interner.intern("%in%")?, interner.intern("%*%")?];
    Ok(GenPool {
        idents,
        strings,
        specials,
    })
}

/// Generates a random valid R expression up to `depth` in `arena`.
///
/// # Arguments
/// * `rng` - [`SplitMix64`] generator.
/// * `pool` - Pre-interned [`GenPool`].
/// * `arena` - Target [`AstArena`].
/// * `depth` - Remaining recursion budget.
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates arena allocation errors.
fn gen_expr(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    depth: usize,
) -> RookResult<ExprId> {
    let sp = Span::point(FileId::MIN, BytePos::ZERO);
    if depth == 0 {
        return gen_leaf(rng, pool, arena, sp);
    }
    match rng.pick(12) {
        0 | 1 => gen_leaf(rng, pool, arena, sp),
        2 => {
            let ops = [
                UnaryOp::Plus,
                UnaryOp::Minus,
                UnaryOp::Not,
                UnaryOp::Formula,
                UnaryOp::Help,
            ];
            let op = *ops.get(rng.pick(ops.len())).unwrap_or(&UnaryOp::Minus);
            let operand = gen_expr(rng, pool, arena, depth.saturating_sub(1))?;
            arena.alloc_expr(ExprNode {
                kind: ExprKind::Unary { op, operand },
                span: sp,
                first_token: 0,
                last_token: 0,
            })
        }
        3..=5 => gen_binary(rng, pool, arena, depth.saturating_sub(1), sp),
        6 => gen_assign(rng, pool, arena, depth.saturating_sub(1), sp),
        7 => gen_pipe(rng, pool, arena, depth.saturating_sub(1), sp),
        8 => gen_postfix(rng, pool, arena, depth.saturating_sub(1), sp),
        _ => gen_control_or_lambda(rng, pool, arena, depth.saturating_sub(1), sp),
    }
}

/// Generates a leaf literal, identifier, namespace, or break/next atom.
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
/// * `arena` - [`AstArena`].
/// * `sp` - Dummy [`Span`].
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates arena errors.
fn gen_leaf(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    sp: Span,
) -> RookResult<ExprId> {
    let kind = match rng.pick(14) {
        0 => ExprKind::Null,
        1 => ExprKind::Logical(match rng.pick(3) {
            0 => RLogical::False,
            1 => RLogical::True,
            _ => RLogical::Na,
        }),
        2 => ExprKind::Integer(match rng.pick(3) {
            0 => RInteger::ZERO,
            1 => RInteger::from_finite_i32(42).unwrap_or(RInteger::ONE),
            _ => RInteger::NA,
        }),
        3 => ExprKind::Double(match rng.pick(5) {
            0 => RDouble::ZERO,
            1 => RDouble::from_f64(1.25),
            2 => RDouble::POS_INF,
            3 => RDouble::NAN,
            _ => RDouble::NA,
        }),
        4 => ExprKind::ComplexImag(RDouble::from_f64(3.5)),
        5 => ExprKind::NaComplex,
        6 => ExprKind::NaCharacter,
        7 => {
            let s = *pool
                .strings
                .get(rng.pick(pool.strings.len()))
                .unwrap_or(&SymbolId::MIN);
            ExprKind::String(s)
        }
        8 | 9 => {
            let (sym, backticked) = *pool
                .idents
                .get(rng.pick(pool.idents.len()))
                .unwrap_or(&(SymbolId::MIN, false));
            ExprKind::Ident { sym, backticked }
        }
        10 => ExprKind::Ellipsis,
        11 => ExprKind::DotDotN(2),
        12 => ExprKind::Break,
        _ => ExprKind::Next,
    };
    arena.alloc_expr(ExprNode {
        kind,
        span: sp,
        first_token: 0,
        last_token: 0,
    })
}

/// Generates a random binary expression across all 19 [`BinaryOp`] variants.
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
/// * `arena` - [`AstArena`].
/// * `depth` - Recursion depth.
/// * `sp` - [`Span`].
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates arena errors.
fn gen_binary(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    depth: usize,
    sp: Span,
) -> RookResult<ExprId> {
    let sp_sym = *pool
        .specials
        .get(rng.pick(pool.specials.len()))
        .unwrap_or(&SymbolId::MIN);
    let ops = [
        BinaryOp::Pow,
        BinaryOp::Seq,
        BinaryOp::Special(sp_sym),
        BinaryOp::Mul,
        BinaryOp::Div,
        BinaryOp::Add,
        BinaryOp::Sub,
        BinaryOp::Lt,
        BinaryOp::Le,
        BinaryOp::Gt,
        BinaryOp::Ge,
        BinaryOp::EqEq,
        BinaryOp::Ne,
        BinaryOp::BitAnd,
        BinaryOp::LogicAnd,
        BinaryOp::BitOr,
        BinaryOp::LogicOr,
        BinaryOp::Formula,
        BinaryOp::Help,
    ];
    let op = *ops.get(rng.pick(ops.len())).unwrap_or(&BinaryOp::Add);
    let lhs = gen_expr(rng, pool, arena, depth)?;
    let rhs = gen_expr(rng, pool, arena, depth)?;
    arena.alloc_expr(ExprNode {
        kind: ExprKind::Binary { op, lhs, rhs },
        span: sp,
        first_token: 0,
        last_token: 0,
    })
}

/// Generates a valid assignment expression across all 6 [`AssignOp`] variants.
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
/// * `arena` - [`AstArena`].
/// * `depth` - Recursion depth.
/// * `sp` - [`Span`].
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates arena errors.
fn gen_assign(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    depth: usize,
    sp: Span,
) -> RookResult<ExprId> {
    let ops = [
        AssignOp::Left,
        AssignOp::ColonEq,
        AssignOp::SuperLeft,
        AssignOp::Eq,
        AssignOp::Right,
        AssignOp::SuperRight,
    ];
    let op = *ops.get(rng.pick(ops.len())).unwrap_or(&AssignOp::Left);
    let (sym, backticked) = *pool
        .idents
        .get(rng.pick(pool.idents.len()))
        .unwrap_or(&(SymbolId::MIN, false));
    let base_id = arena.alloc_expr(ExprNode {
        kind: ExprKind::Ident { sym, backticked },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let target = if rng.pick(2) == 0 {
        base_id
    } else {
        let idx = gen_expr(rng, pool, arena, depth)?;
        let arg = arena.alloc_arg(ArgNode {
            label: None,
            value: Some(idx),
            span: sp,
        })?;
        arena.alloc_expr(ExprNode {
            kind: ExprKind::Subset {
                base: base_id,
                kind: SubsetKind::Single,
                args: vec![arg],
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?
    };
    let val = gen_expr(rng, pool, arena, depth)?;
    let (lhs, rhs) = if op.is_rightward() {
        (val, target)
    } else {
        (target, val)
    };
    arena.alloc_expr(ExprNode {
        kind: ExprKind::Assign { op, lhs, rhs },
        span: sp,
        first_token: 0,
        last_token: 0,
    })
}

/// Generates a valid R 4.1+ native pipe (`|>`) with or without a named `_` placeholder.
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
/// * `arena` - [`AstArena`].
/// * `depth` - Recursion depth.
/// * `sp` - [`Span`].
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates arena errors.
fn gen_pipe(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    depth: usize,
    sp: Span,
) -> RookResult<ExprId> {
    let lhs = gen_expr(rng, pool, arena, depth)?;
    let (sym, backticked) = *pool
        .idents
        .get(rng.pick(pool.idents.len()))
        .unwrap_or(&(SymbolId::MIN, false));
    let callee = arena.alloc_expr(ExprNode {
        kind: ExprKind::Ident { sym, backticked },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let mut args = Vec::new();
    if rng.pick(2) == 0 {
        let ph = arena.alloc_expr(ExprNode {
            kind: ExprKind::Placeholder,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        args.push(arena.alloc_arg(ArgNode {
            label: Some(ArgLabel::Ident { sym, backticked }),
            value: Some(ph),
            span: sp,
        })?);
    }
    let rhs = arena.alloc_expr(ExprNode {
        kind: ExprKind::Call { callee, args },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    arena.alloc_expr(ExprNode {
        kind: ExprKind::Pipe { lhs, rhs },
        span: sp,
        first_token: 0,
        last_token: 0,
    })
}

/// Generates a random `MemberField` (`Ident`, `String`, `...`, `..N`).
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
///
/// # Returns
/// Random [`MemberField`].
fn gen_member_field(rng: &mut SplitMix64, pool: &GenPool) -> MemberField {
    match rng.pick(4) {
        0 => {
            let (sym, backticked) = *pool
                .idents
                .get(rng.pick(pool.idents.len()))
                .unwrap_or(&(SymbolId::MIN, false));
            MemberField::Ident { sym, backticked }
        }
        1 => {
            let s = *pool
                .strings
                .get(rng.pick(pool.strings.len()))
                .unwrap_or(&SymbolId::MIN);
            MemberField::String(s)
        }
        2 => MemberField::Ellipsis,
        _ => MemberField::DotDotN(1),
    }
}

/// Generates a namespace, member, call, or single/double bracket subset expression.
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
/// * `arena` - [`AstArena`].
/// * `depth` - Recursion depth.
/// * `sp` - [`Span`].
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates arena errors.
fn gen_postfix(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    depth: usize,
    sp: Span,
) -> RookResult<ExprId> {
    let kind = match rng.pick(4) {
        0 => ExprKind::Namespace {
            pkg: gen_member_field(rng, pool),
            internal: rng.pick(2) == 0,
            member: gen_member_field(rng, pool),
        },
        1 => ExprKind::Member {
            base: gen_expr(rng, pool, arena, depth)?,
            kind: if rng.pick(2) == 0 {
                MemberKind::Dollar
            } else {
                MemberKind::Slot
            },
            field: gen_member_field(rng, pool),
        },
        2 => {
            let callee = gen_expr(rng, pool, arena, depth)?;
            let args = gen_args(rng, pool, arena, depth, sp)?;
            ExprKind::Call { callee, args }
        }
        _ => {
            let base = gen_expr(rng, pool, arena, depth)?;
            let args = gen_args(rng, pool, arena, depth, sp)?;
            ExprKind::Subset {
                base,
                kind: if rng.pick(2) == 0 {
                    SubsetKind::Single
                } else {
                    SubsetKind::Double
                },
                args,
            }
        }
    };
    arena.alloc_expr(ExprNode {
        kind,
        span: sp,
        first_token: 0,
        last_token: 0,
    })
}

/// Generates valid call/subset argument lists (avoiding ambiguous single unnamed missing slot).
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
/// * `arena` - [`AstArena`].
/// * `depth` - Recursion depth.
/// * `sp` - [`Span`].
///
/// # Returns
/// `Vec<ArgId>`.
///
/// # Errors
/// Propagates arena errors.
fn gen_args(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    depth: usize,
    sp: Span,
) -> RookResult<Vec<ArgId>> {
    let count = rng.pick(4);
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut args = Vec::new();
    for _ in 0..count {
        let (sym, backticked) = *pool
            .idents
            .get(rng.pick(pool.idents.len()))
            .unwrap_or(&(SymbolId::MIN, false));
        let label = match rng.pick(6) {
            0 => None,
            1 => Some(ArgLabel::Ident { sym, backticked }),
            2 => Some(ArgLabel::String(sym)),
            3 => Some(ArgLabel::Null),
            4 => Some(ArgLabel::Ellipsis),
            _ => Some(ArgLabel::DotDotN(2)),
        };
        let value = if count == 1 && label.is_none() || rng.pick(3) != 0 {
            Some(gen_expr(rng, pool, arena, depth)?)
        } else {
            None
        };
        args.push(arena.alloc_arg(ArgNode {
            label,
            value,
            span: sp,
        })?);
    }
    Ok(args)
}

/// Generates a random lambda, block, `if`/`else`, `while`, `repeat`, or `for` expression.
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
/// * `arena` - [`AstArena`].
/// * `depth` - Recursion depth.
/// * `sp` - [`Span`].
///
/// # Returns
/// Allocated [`ExprId`].
///
/// # Errors
/// Propagates arena errors.
fn gen_control_or_lambda(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    depth: usize,
    sp: Span,
) -> RookResult<ExprId> {
    let kind = match rng.pick(6) {
        0 => {
            let params = gen_params(rng, pool, arena, depth, sp)?;
            let body = gen_expr(rng, pool, arena, depth)?;
            ExprKind::Lambda {
                flavor: if rng.pick(2) == 0 {
                    LambdaFlavor::FunctionKeyword
                } else {
                    LambdaFlavor::Shorthand
                },
                params,
                body,
            }
        }
        1 => {
            let n_stmts = rng.pick(3);
            let mut stmts = Vec::new();
            for _ in 0..n_stmts {
                let expr = gen_expr(rng, pool, arena, depth)?;
                stmts.push(arena.alloc_stmt(StmtNode { expr, span: sp })?);
            }
            ExprKind::Block { stmts }
        }
        2 => {
            let cond = gen_expr(rng, pool, arena, depth)?;
            let then_branch = gen_expr(rng, pool, arena, depth)?;
            let else_branch = if rng.pick(2) == 0 {
                Some(gen_expr(rng, pool, arena, depth)?)
            } else {
                None
            };
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            }
        }
        3 => ExprKind::While {
            cond: gen_expr(rng, pool, arena, depth)?,
            body: gen_expr(rng, pool, arena, depth)?,
        },
        4 => ExprKind::Repeat {
            body: gen_expr(rng, pool, arena, depth)?,
        },
        _ => {
            let (sym, backticked) = *pool
                .idents
                .get(rng.pick(pool.idents.len()))
                .unwrap_or(&(SymbolId::MIN, false));
            let var = match rng.pick(3) {
                0 => ParamName::Named { sym, backticked },
                1 => ParamName::Ellipsis,
                _ => ParamName::DotDotN(1),
            };
            ExprKind::For {
                var,
                iter: gen_expr(rng, pool, arena, depth)?,
                body: gen_expr(rng, pool, arena, depth)?,
            }
        }
    };
    arena.alloc_expr(ExprNode {
        kind,
        span: sp,
        first_token: 0,
        last_token: 0,
    })
}

/// Generates random formal parameter lists for `Lambda`.
///
/// # Arguments
/// * `rng` - [`SplitMix64`].
/// * `pool` - [`GenPool`].
/// * `arena` - [`AstArena`].
/// * `depth` - Recursion depth.
/// * `sp` - [`Span`].
///
/// # Returns
/// `Vec<ParamId>`.
///
/// # Errors
/// Propagates arena errors.
fn gen_params(
    rng: &mut SplitMix64,
    pool: &GenPool,
    arena: &mut AstArena,
    depth: usize,
    sp: Span,
) -> RookResult<Vec<ParamId>> {
    let n = rng.pick(3);
    let mut params = Vec::new();
    for _ in 0..n {
        let (sym, backticked) = *pool
            .idents
            .get(rng.pick(pool.idents.len()))
            .unwrap_or(&(SymbolId::MIN, false));
        let name = match rng.pick(3) {
            0 => ParamName::Named { sym, backticked },
            1 => ParamName::Ellipsis,
            _ => ParamName::DotDotN(1),
        };
        let default = if rng.pick(2) == 0 {
            Some(gen_expr(rng, pool, arena, depth)?)
        } else {
            None
        };
        params.push(arena.alloc_param(ParamNode {
            name,
            default,
            span: sp,
        })?);
    }
    Ok(params)
}

/// Asserts `parse(unparse_canonical(ast)) == ast` across 10,000 generated ASTs.
#[test]
fn ten_thousand_generated_asts_roundtrip_identically() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let pool = build_gen_pool(&mut interner)?;
    let mut rng = SplitMix64(0x2026_1130_cafe_babe);
    let sp = Span::point(FileId::MIN, BytePos::ZERO);

    for iter_idx in 0..10_000usize {
        let mut arena = AstArena::new();
        let depth = 1usize.saturating_add(iter_idx % 4);
        let root = gen_expr(&mut rng, &pool, &mut arena, depth)?;
        let stmt = arena.alloc_stmt(StmtNode {
            expr: root,
            span: sp,
        })?;
        let module = AstModule {
            file: FileId::MIN,
            arena,
            top_stmts: vec![stmt],
            tokens: Vec::new(),
        };
        verify_ast_roundtrip(&module, &interner)?;
    }
    Ok(())
}

/// Covers identifier quoting edge cases, `-Inf`, mismatch errors, and dangling-handle errors.
#[test]
fn unparser_error_and_quoting_edge_branches() -> RookResult<()> {
    ensure(!is_syntactic_r_ident(""), "empty not syntactic")?;
    ensure(!is_syntactic_r_ident("if"), "keyword not syntactic")?;
    ensure(!is_syntactic_r_ident("..12"), "..12 reserved")?;
    ensure(is_syntactic_r_ident(".."), ".. syntactic")?;
    ensure(is_syntactic_r_ident("..0"), "..0 syntactic")?;
    ensure(is_syntactic_r_ident("..1a"), "..1a syntactic")?;
    ensure(!is_syntactic_r_ident(".9"), ".9 not syntactic")?;
    ensure(is_syntactic_r_ident(".a9"), ".a9 syntactic")?;

    let lf = char::from(0x0A);
    let ok_src = format!("x <- 1L{lf}");
    let diff_src = format!("x <- 222L{lf}");
    let mut interner = SymbolInterner::new();
    let module = parse_source(FileId::MIN, &ok_src, &mut interner)?;
    ensure(unparse_lossless(&ok_src, &module) == ok_src, "lossless ok")?;
    ensure(
        matches!(
            verify_lossless_roundtrip(&diff_src, &module),
            Err(RookError::UnparserRoundTripMismatch { .. })
        ),
        "lossless mismatch detected",
    )?;

    // Custom unnormalized quiet-NaN payload triggers `UnparserRoundTripMismatch` in `verify_ast_roundtrip`.
    let sp = Span::point(FileId::MIN, BytePos::ZERO);
    let mut nan_arena = AstArena::new();
    let custom_nan = nan_arena.alloc_expr(ExprNode {
        kind: ExprKind::Double(RDouble::from_raw_bits(0x7ff8_0000_0000_0042)),
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let neg_inf = nan_arena.alloc_expr(ExprNode {
        kind: ExprKind::Double(RDouble::NEG_INF),
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let s1 = nan_arena.alloc_stmt(StmtNode {
        expr: custom_nan,
        span: sp,
    })?;
    let s2 = nan_arena.alloc_stmt(StmtNode {
        expr: neg_inf,
        span: sp,
    })?;
    let nan_mod = AstModule {
        file: FileId::MIN,
        arena: nan_arena,
        top_stmts: vec![s1, s2],
        tokens: Vec::new(),
    };
    ensure(
        matches!(
            verify_ast_roundtrip(&nan_mod, &interner),
            Err(RookError::UnparserRoundTripMismatch { .. })
        ),
        "custom NaN payload roundtrip mismatch detected",
    )?;

    // Standalone `_` unparses to `"_\n"` which fails `parse_source` inside `verify_ast_roundtrip`.
    let mut ph_arena = AstArena::new();
    let ph_e = ph_arena.alloc_expr(ExprNode {
        kind: ExprKind::Placeholder,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let ph_s = ph_arena.alloc_stmt(StmtNode {
        expr: ph_e,
        span: sp,
    })?;
    let ph_mod = AstModule {
        file: FileId::MIN,
        arena: ph_arena,
        top_stmts: vec![ph_s],
        tokens: Vec::new(),
    };
    ensure(
        verify_ast_roundtrip(&ph_mod, &interner).is_err(),
        "standalone placeholder fails reparse in verify_ast_roundtrip",
    )?;

    verify_unparser_dangling_handle_errors(&interner, sp)
}

/// Verifies dangling-handle error propagation across all `canonical.rs` writers.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `sp` - Dummy [`Span`].
///
/// # Returns
/// `Ok(())` when all dangling handles return `Err`.
///
/// # Errors
/// Returns [`RookError`] if an assertion fails.
fn verify_unparser_dangling_handle_errors(interner: &SymbolInterner, sp: Span) -> RookResult<()> {
    let bad_expr = ExprId::from_zero_index(99).unwrap_or(ExprId::MIN);
    let bad_arg = ArgId::from_zero_index(99).unwrap_or(ArgId::MIN);
    let bad_param = ParamId::from_zero_index(99).unwrap_or(ParamId::MIN);
    let bad_stmt = StmtId::from_zero_index(99).unwrap_or(StmtId::MIN);

    let bad_top = AstModule {
        file: FileId::MIN,
        arena: AstArena::new(),
        top_stmts: vec![bad_stmt],
        tokens: Vec::new(),
    };
    ensure(unparse_canonical(&bad_top, interner).is_err(), "bad top")?;
    ensure(
        verify_ast_roundtrip(&bad_top, interner).is_err(),
        "roundtrip bad top",
    )?;

    let ok_expr = ExprId::MIN;
    let op_kinds = [
        ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: bad_expr,
        },
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: ok_expr,
            rhs: bad_expr,
        },
        ExprKind::Pipe {
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: bad_expr,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: ok_expr,
            rhs: bad_expr,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Member {
            base: bad_expr,
            kind: MemberKind::Dollar,
            field: MemberField::Ellipsis,
        },
        ExprKind::Call {
            callee: bad_expr,
            args: Vec::new(),
        },
        ExprKind::Call {
            callee: ok_expr,
            args: vec![bad_arg],
        },
        ExprKind::Subset {
            base: bad_expr,
            kind: SubsetKind::Single,
            args: Vec::new(),
        },
    ];
    verify_unparser_dangling_kind_list(interner, sp, bad_expr, &op_kinds)?;
    verify_unparser_dangling_control_kinds(interner, sp, bad_expr, bad_param, bad_stmt)
}

/// Covers dangling-handle errors across lambda, block, conditional `if`, and loop unparsers.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `sp` - Dummy [`Span`].
/// * `bad_expr` - Out-of-bounds [`ExprId`].
/// * `bad_param` - Out-of-bounds [`ParamId`].
/// * `bad_stmt` - Out-of-bounds [`StmtId`].
///
/// # Returns
/// `Ok(())` when all cases fail cleanly.
///
/// # Errors
/// Returns [`RookError`] if any assertion fails.
fn verify_unparser_dangling_control_kinds(
    interner: &SymbolInterner,
    sp: Span,
    bad_expr: ExprId,
    bad_param: ParamId,
    bad_stmt: StmtId,
) -> RookResult<()> {
    let ok_expr = ExprId::MIN;
    let ctrl_kinds = [
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: vec![bad_param],
            body: ok_expr,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::Shorthand,
            params: Vec::new(),
            body: bad_expr,
        },
        ExprKind::Block {
            stmts: vec![bad_stmt],
        },
        ExprKind::If {
            cond: bad_expr,
            then_branch: ok_expr,
            else_branch: None,
        },
        ExprKind::If {
            cond: ok_expr,
            then_branch: bad_expr,
            else_branch: None,
        },
        ExprKind::If {
            cond: ok_expr,
            then_branch: bad_expr,
            else_branch: Some(ok_expr),
        },
        ExprKind::If {
            cond: ok_expr,
            then_branch: ok_expr,
            else_branch: Some(bad_expr),
        },
        ExprKind::While {
            cond: bad_expr,
            body: ok_expr,
        },
        ExprKind::While {
            cond: ok_expr,
            body: bad_expr,
        },
        ExprKind::Repeat { body: bad_expr },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: bad_expr,
            body: ok_expr,
        },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: ok_expr,
            body: bad_expr,
        },
    ];
    verify_unparser_dangling_kind_list(interner, sp, bad_expr, &ctrl_kinds)
}

/// Runs `unparse_canonical` over each dangling [`ExprKind`] in `kinds`.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `sp` - Dummy [`Span`].
/// * `bad_expr` - Out-of-bounds [`ExprId`].
/// * `kinds` - Slice of test [`ExprKind`]s.
///
/// # Returns
/// `Ok(())` when every case returns `Err`.
///
/// # Errors
/// Returns [`RookError`] if any case unexpectedly succeeds.
fn verify_unparser_dangling_kind_list(
    interner: &SymbolInterner,
    sp: Span,
    bad_expr: ExprId,
    kinds: &[ExprKind],
) -> RookResult<()> {
    for kind in kinds {
        let mut arena = AstArena::new();
        let _ = arena.alloc_expr(ExprNode {
            kind: ExprKind::Null,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let root = arena.alloc_expr(ExprNode {
            kind: kind.clone(),
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let top = arena.alloc_stmt(StmtNode {
            expr: root,
            span: sp,
        })?;
        let m = AstModule {
            file: FileId::MIN,
            arena,
            top_stmts: vec![top],
            tokens: Vec::new(),
        };
        ensure(unparse_canonical(&m, interner).is_err(), "dangling err")?;
    }

    // Also cover param with bad default expr, arg with bad value expr, and block with stmt holding bad expr.
    let mut a_extra = AstArena::new();
    let ok = a_extra.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let p_bad = a_extra.alloc_param(ParamNode {
        name: ParamName::Ellipsis,
        default: Some(bad_expr),
        span: sp,
    })?;
    let a_bad = a_extra.alloc_arg(ArgNode {
        label: None,
        value: Some(bad_expr),
        span: sp,
    })?;
    let s_bad = a_extra.alloc_stmt(StmtNode {
        expr: bad_expr,
        span: sp,
    })?;
    for k in [
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![p_bad],
            body: ok,
        },
        ExprKind::Call {
            callee: ok,
            args: vec![a_bad],
        },
        ExprKind::Block { stmts: vec![s_bad] },
    ] {
        let mut ar = a_extra.clone();
        let r = ar.alloc_expr(ExprNode {
            kind: k,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let t = ar.alloc_stmt(StmtNode { expr: r, span: sp })?;
        let m = AstModule {
            file: FileId::MIN,
            arena: ar,
            top_stmts: vec![t],
            tokens: Vec::new(),
        };
        ensure(unparse_canonical(&m, interner).is_err(), "extra dangling")?;
    }
    verify_unparser_paren_and_if_then_dangling(interner, sp, bad_expr)
}

/// Covers dangling-handle errors inside parenthesized children and `if`/`else` `then_branch` paths.
///
/// # Arguments
/// * `interner` - [`SymbolInterner`].
/// * `sp` - Dummy [`Span`].
/// * `bad_expr` - Out-of-bounds [`ExprId`].
///
/// # Returns
/// `Ok(())` when all three paths return `Err`.
///
/// # Errors
/// Returns [`RookError`] if any assertion fails.
fn verify_unparser_paren_and_if_then_dangling(
    interner: &SymbolInterner,
    sp: Span,
    bad_expr: ExprId,
) -> RookResult<()> {
    // 1. Child requiring parens (`Add` inside `Mul`) whose inner operand is `bad_expr`.
    let mut a_paren = AstArena::new();
    let ok1 = a_paren.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let bad_add = a_paren.alloc_expr(ExprNode {
        kind: ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: ok1,
            rhs: bad_expr,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let mul = a_paren.alloc_expr(ExprNode {
        kind: ExprKind::Binary {
            op: BinaryOp::Mul,
            lhs: bad_add,
            rhs: ok1,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let t_mul = a_paren.alloc_stmt(StmtNode {
        expr: mul,
        span: sp,
    })?;
    ensure(
        unparse_canonical(
            &AstModule {
                file: FileId::MIN,
                arena: a_paren,
                top_stmts: vec![t_mul],
                tokens: Vec::new(),
            },
            interner,
        )
        .is_err(),
        "paren child err",
    )?;

    // 2 & 3. Outer `if (...) then_branch else ok`: both unclosed-if `then_branch` and unary `then_branch`.
    for inner_then in [
        ExprKind::If {
            cond: bad_expr,
            then_branch: ExprId::MIN,
            else_branch: None,
        },
        ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: bad_expr,
        },
    ] {
        let mut ar = AstArena::new();
        let ok = ar.alloc_expr(ExprNode {
            kind: ExprKind::Null,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let tb = ar.alloc_expr(ExprNode {
            kind: inner_then,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let outer_if = ar.alloc_expr(ExprNode {
            kind: ExprKind::If {
                cond: ok,
                then_branch: tb,
                else_branch: Some(ok),
            },
            span: sp,
            first_token: 0,
            last_token: 0,
        })?;
        let top = ar.alloc_stmt(StmtNode {
            expr: outer_if,
            span: sp,
        })?;
        ensure(
            unparse_canonical(
                &AstModule {
                    file: FileId::MIN,
                    arena: ar,
                    top_stmts: vec![top],
                    tokens: Vec::new(),
                },
                interner,
            )
            .is_err(),
            "if then_branch err",
        )?;
    }
    Ok(())
}

/// Validates that all 11 clean-room `.R` conformance domains (`01_lexer`..`11_cow_memory`, 17,000+
/// `FileCheck` assertions) parse cleanly, satisfy lossless + canonical AST round-tripping, and
/// carry well-formed `rook-lit` directives.
#[test]
fn all_eleven_conformance_domains_parse_roundtrip_and_validate_lit_directives() -> RookResult<()> {
    let conf_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance");
    let mut r_files = Vec::new();
    collect_r_files(&conf_root, &mut r_files)?;
    ensure(
        r_files.len() >= 190,
        "expected >= 190 positive .R conformance files across Domains 01-11",
    )?;

    let mut total_checks = 0usize;
    for path in &r_files {
        let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
        let lit_spec = parse_lit_directives(path, &src)?;
        total_checks = total_checks.saturating_add(lit_spec.checks.len());

        let mut interner = SymbolInterner::new();
        let is_lexer_only = path.components().any(|c| c.as_os_str() == "01_lexer");
        if is_lexer_only {
            let _ = rook_lexer::lex_source(FileId::MIN, &src, &mut interner)?;
        } else {
            let module = parse_source(FileId::MIN, &src, &mut interner).map_err(|e| {
                RookError::ToolQualityGate {
                    tool: "conformance-parse",
                    message: format!("{}: {e}", path.display()),
                }
            })?;
            verify_lossless_roundtrip(&src, &module)?;
            verify_ast_roundtrip(&module, &interner)?;
        }
    }
    ensure(
        total_checks >= 17_000,
        "expected 17,000+ clean-room FileCheck assertions across Domains 01-11",
    )
}
