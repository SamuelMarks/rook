// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed lossless CST & AST arenas for R 4.x (`rook-ast`).
//!
//! Corresponds to `flang/include/flang/Parser/parse-tree.h` adapted to Rust arenas:
//! - Zero recursive `Box<Expr>` heap pointers; all nodes live in [`AstArena`] indexed by
//!   1-based [`rook_core::ExprId`], [`rook_core::StmtId`], [`rook_core::ParamId`], and
//!   [`rook_core::ArgId`].
//! - Preserves exact [`rook_core::Span`]s and [`rook_lexer::Token`] bounds for diagnostics and
//!   trivia-preserving unparsing.
//! - Provides canonical S-expression formatting ([`format_ast_sexp`]) and structural AST
//!   equivalence ([`modules_structurally_eq`]) for round-trip verification.

/// Arena-allocated expression, statement, parameter, and argument nodes.
pub mod arena;
/// Canonical S-expression AST printer and span-independent structural equivalence.
pub mod equiv;
/// R 4.x operator enums, 18-tier precedence table, and associativity rules.
pub mod ops;

pub use arena::{
    ArgLabel, ArgNode, AstArena, AstModule, ExprKind, ExprNode, MemberField, ParamName, ParamNode,
    StmtNode,
};
pub use equiv::{format_ast_sexp, modules_structurally_eq};
pub use ops::{AssignOp, Associativity, BinaryOp, LambdaFlavor, MemberKind, SubsetKind, UnaryOp};
