// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x lossless prescanner and context-sensitive tokenizer (`rook-lexer`).
//!
//! Corresponds to the prescanner and character-stream layer of LLVM Flang adapted to R:
//! - Preserves UTF-8 BOM, horizontal whitespace, `#` comments, and absorbed continuation
//!   newlines in [`LeadingTrivia`] / [`TrailingTrivia`] for 100% lossless round-tripping.
//! - Resolves R's context-sensitive CR / LF / CRLF newline termination rules via an explicit
//!   [`DelimiterKind`] nesting stack (`Paren`, `Bracket`, `DoubleBracket`, `Brace`) and
//!   disambiguates nested `]]]` sequences (`x[[y[1]]]`).
//! - Scans R 4.0+ balanced raw strings (`r"---(...)---"`), hexadecimal floats (`0x1.fp-3`),
//!   string/Unicode escapes, backtick identifiers, and `%infix%` operators into strongly-typed
//!   [`Token`] values with zero `unwrap` or unchecked slice indexing.

/// String and backtick escape sequence decoding.
pub mod escape;
/// Decimal, hexadecimal float, integer, and imaginary numeric literal scanning.
pub mod number;
/// Stateful delimiter-aware prescanner and tokenizer.
pub mod scanner;
/// Token, keyword, and lossless trivia data structures.
pub mod token;

pub use scanner::{DelimiterKind, lex_source};
pub use token::{
    Keyword, LeadingTrivia, Token, TokenKind, TrailingTrivia, TriviaKind, TriviaPiece,
    format_token_stream, reconstruct_lossless,
};
