// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Flang-inspired canonical minimal-parenthesis and lossless R 4.x unparser (`rook-unparser`).
//!
//! Mirrors `flang/lib/Parser/unparse.cpp`:
//! - [`unparse_canonical`] formats any [`rook_ast::AstModule`] (parsed or synthetically
//!   constructed in [`rook_ast::AstArena`]) into valid, minimal-parenthesis R 4.x source code.
//! - [`unparse_lossless`] reconstructs byte-exact source text preserving BOM, whitespace,
//!   comments, raw string delimiters, and line endings from [`rook_ast::AstModule::tokens`].
//! - [`verify_lossless_roundtrip`] and [`verify_ast_roundtrip`] mechanically enforce the
//!   Flang round-trip invariants (`unparse_lossless(parse(src)) == src` and
//!   `parse(unparse_canonical(ast)) == ast`).

/// Precedence-guided minimal-parenthesis canonical R 4.x AST emitter.
pub mod canonical;
/// Syntactic identifier classification, backtick quoting, and string/float formatting.
pub mod quote;

pub use canonical::unparse_canonical;

use rook_ast::{AstModule, modules_structurally_eq};
use rook_core::{BytePos, Span};
use rook_error::{RookError, RookResult};
use rook_lexer::reconstruct_lossless;
use rook_parser::parse_source;
use rook_source::SymbolInterner;

/// Reconstructs byte-exact R source code including all trivia from `module.tokens`.
///
/// # Arguments
/// * `source` - Original source buffer sliced by token and trivia spans.
/// * `module` - Parsed [`AstModule`] carrying lossless tokens.
///
/// # Returns
/// Reconstructed source string.
#[must_use]
pub fn unparse_lossless(source: &str, module: &AstModule) -> String {
    reconstruct_lossless(source, &module.tokens)
}

/// Verifies that lossless token-trivia unparsing reproduces `source` byte-for-byte.
///
/// # Arguments
/// * `source` - Expected original source text.
/// * `module` - Parsed [`AstModule`] to reconstruct.
///
/// # Returns
/// Losslessly reconstructed string when equal to `source`.
///
/// # Errors
/// Returns [`RookError::UnparserRoundTripMismatch`] if the reconstructed text diverges from `source`.
pub fn verify_lossless_roundtrip(source: &str, module: &AstModule) -> RookResult<String> {
    let reconstructed = unparse_lossless(source, module);
    if reconstructed != source {
        return Err(RookError::UnparserRoundTripMismatch {
            detail: "lossless token reconstruction diverged from input source".to_owned(),
            span: Span::point(module.file, BytePos::ZERO),
        });
    }
    Ok(reconstructed)
}

/// Verifies Flang's structural AST round-trip law: `parse(unparse_canonical(module)) == module`.
///
/// # Arguments
/// * `module` - Input [`AstModule`] (parsed from source or synthetically built in an arena).
/// * `interner` - [`SymbolInterner`] resolving symbols inside `module`.
///
/// # Returns
/// Canonical unparsed R source code when re-parsing yields a structurally identical AST.
///
/// # Errors
/// Returns [`RookError::UnparserRoundTripMismatch`] if re-parsed AST differs structurally,
/// or propagates unparse/re-parse errors.
pub fn verify_ast_roundtrip(module: &AstModule, interner: &SymbolInterner) -> RookResult<String> {
    let unparsed = unparse_canonical(module, interner)?;
    let mut reparsed_interner = SymbolInterner::new();
    let reparsed = parse_source(module.file, &unparsed, &mut reparsed_interner)?;
    if !modules_structurally_eq(module, interner, &reparsed, &reparsed_interner).unwrap_or(false) {
        return Err(RookError::UnparserRoundTripMismatch {
            detail: format!("re-parsed canonical output differed: {unparsed}"),
            span: Span::point(module.file, BytePos::ZERO),
        });
    }
    Ok(unparsed)
}
