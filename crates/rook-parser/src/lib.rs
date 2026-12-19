// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Resilient Pratt and recursive-descent R 4.x parser (`rook-parser`).
//!
//! Corresponds to `flang/lib/Parser` adapted to R 4.x's 18 operator precedence tiers:
//! - Resolves prefix vs infix `+`, `-`, `~`, and `?`, right-associative `^`, `<-`, `:=`,
//!   `<<-`, and `=`, and non-associative relational operators (`<`, `<=`, `>`, `>=`, `==`, `!=`).
//! - Implements R's block-vs-statement dangling-`else` newline disambiguation rule.
//! - Enforces R 4.1+ native pipe (`|>`) RHS call and `_` placeholder invariants.
//! - Validates complex LHS/RHS replacement targets (`names(x)[1] <- "a"`).
//! - Supports error-recovery synchronization across statement boundaries to report multiple
//!   structured [`rook_error::RookError`] diagnostics while failing strictly on invalid files.

/// Stateful token-stream cursor, arena helpers, and statement synchronization.
pub mod cursor;
/// 18-tier Pratt expression, control-flow, closure, and call/subset parser.
pub mod expr;
/// Native pipe, `_` placeholder, and complex replacement target validators.
pub mod validate;

use cursor::ParserState;
use rook_ast::{AstArena, AstModule};
use rook_core::{FileId, RLanguageVersion};
use rook_error::{RookError, RookResult};
use rook_lexer::{Token, lex_source};
use rook_source::SymbolInterner;

/// Combined result of error-recovering parsing containing partial AST nodes and all diagnostics.
#[derive(Debug)]
pub struct ParseOutcome {
    /// Constructed [`AstModule`] containing all successfully parsed statements and lossless tokens.
    pub module: AstModule,
    /// Ordered syntax diagnostics collected during parsing (`is_empty()` on valid programs).
    pub errors: Vec<RookError>,
}

/// Lexes and strictly parses `source` into an [`AstModule`], failing on the first diagnostic.
///
/// # Arguments
/// * `file` - Originating [`FileId`].
/// * `source` - Full UTF-8 R source text.
/// * `interner` - Mutable [`SymbolInterner`] populated during tokenization.
///
/// # Returns
/// Verified [`AstModule`] when `source` contains zero lexical or syntax errors.
///
/// # Errors
/// Returns the first lexical or syntax [`RookError`] encountered.
pub fn parse_source(
    file: FileId,
    source: &str,
    interner: &mut SymbolInterner,
) -> RookResult<AstModule> {
    parse_source_for_version(file, source, interner, RLanguageVersion::R4_6)
}

/// Lexes and strictly parses `source` into an [`AstModule`] gated against `lang_version`.
///
/// # Arguments
/// * `file` - Originating [`FileId`].
/// * `source` - Full UTF-8 R source text.
/// * `interner` - Mutable [`SymbolInterner`] populated during tokenization.
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// Verified [`AstModule`] when `source` contains zero lexical, syntax, or version-gating errors.
///
/// # Errors
/// Returns the first lexical, syntax, or [`RookError::FeatureRequiresNewerRVersion`] diagnostic encountered.
pub fn parse_source_for_version(
    file: FileId,
    source: &str,
    interner: &mut SymbolInterner,
    lang_version: RLanguageVersion,
) -> RookResult<AstModule> {
    let outcome = parse_source_recovering_for_version(file, source, interner, lang_version)?;
    let mut errs = outcome.errors.into_iter();
    if let Some(first_err) = errs.next() {
        return Err(first_err);
    }
    Ok(outcome.module)
}

/// Lexes `source` and parses all statements with synchronization recovery across syntax errors.
///
/// # Arguments
/// * `file` - Originating [`FileId`].
/// * `source` - Full UTF-8 R source text.
/// * `interner` - Mutable [`SymbolInterner`] populated during tokenization.
///
/// # Returns
/// [`ParseOutcome`] pairing the recovered [`AstModule`] with all syntax [`RookError`]s.
///
/// # Errors
/// Returns lexical [`RookError`] if tokenization fails before a token stream can be formed.
pub fn parse_source_recovering(
    file: FileId,
    source: &str,
    interner: &mut SymbolInterner,
) -> RookResult<ParseOutcome> {
    parse_source_recovering_for_version(file, source, interner, RLanguageVersion::R4_6)
}

/// Lexes `source` and parses all statements with recovery while enforcing `lang_version` syntax gates.
///
/// # Arguments
/// * `file` - Originating [`FileId`].
/// * `source` - Full UTF-8 R source text.
/// * `interner` - Mutable [`SymbolInterner`] populated during tokenization.
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// [`ParseOutcome`] pairing the recovered [`AstModule`] with all syntax and version-gating [`RookError`]s.
///
/// # Errors
/// Returns lexical [`RookError`] if tokenization fails before a token stream can be formed.
pub fn parse_source_recovering_for_version(
    file: FileId,
    source: &str,
    interner: &mut SymbolInterner,
    lang_version: RLanguageVersion,
) -> RookResult<ParseOutcome> {
    let tokens = lex_source(file, source, interner)?;
    Ok(parse_tokens_with_arena_and_version(
        file,
        source,
        tokens,
        interner,
        AstArena::new(),
        lang_version,
    ))
}

/// Parses a pre-lexed `tokens` vector into a [`ParseOutcome`] using the provided `arena`.
///
/// # Arguments
/// * `file` - Originating [`FileId`].
/// * `source` - Full UTF-8 R source text backing `tokens`.
/// * `tokens` - Lossless token stream ending with [`rook_lexer::TokenKind::Eof`].
/// * `interner` - [`SymbolInterner`] resolving token symbols for diagnostics.
/// * `arena` - Pre-configured [`AstArena`] (allowing bounded-capacity testing).
///
/// # Returns
/// [`ParseOutcome`] containing the parsed [`AstModule`] and any syntax/capacity diagnostics.
#[must_use]
pub fn parse_tokens_with_arena(
    file: FileId,
    source: &str,
    tokens: Vec<Token>,
    interner: &SymbolInterner,
    arena: AstArena,
) -> ParseOutcome {
    parse_tokens_with_arena_and_version(
        file,
        source,
        tokens,
        interner,
        arena,
        RLanguageVersion::R4_6,
    )
}

/// Parses a pre-lexed `tokens` vector into a [`ParseOutcome`] using `arena` and `lang_version`.
///
/// # Arguments
/// * `file` - Originating [`FileId`].
/// * `source` - Full UTF-8 R source text backing `tokens`.
/// * `tokens` - Lossless token stream ending with [`rook_lexer::TokenKind::Eof`].
/// * `interner` - [`SymbolInterner`] resolving token symbols for diagnostics.
/// * `arena` - Pre-configured [`AstArena`].
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// [`ParseOutcome`] containing the parsed [`AstModule`] and any syntax, version-gating, or capacity diagnostics.
#[must_use]
pub fn parse_tokens_with_arena_and_version(
    file: FileId,
    source: &str,
    tokens: Vec<Token>,
    interner: &SymbolInterner,
    arena: AstArena,
    lang_version: RLanguageVersion,
) -> ParseOutcome {
    let mut state = ParserState::with_version(file, source, &tokens, interner, arena, lang_version);
    let (top_stmts, errors) = state.parse_program();
    let final_arena = state.into_arena();
    ParseOutcome {
        module: AstModule {
            file,
            arena: final_arena,
            top_stmts,
            tokens,
        },
        errors,
    }
}
