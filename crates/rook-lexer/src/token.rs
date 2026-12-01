// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.x token kinds, keywords, and lossless trivia spans (`rook-lexer::token`).
//!
//! Every [`Token`] carries its [`LeadingTrivia`] and [`TrailingTrivia`] byte intervals so
//! concatenating all tokens (including [`TokenKind::Eof`]) reproduces the input source buffer
//! byte-for-byte without loss.

use core::fmt::Write as _;
use rook_core::{BytePos, FileId, RDouble, RInteger, RLogical, Span, SymbolId};
use rook_source::SymbolInterner;

/// Ordered list of non-code trivia pieces preceding a [`Token`].
pub type LeadingTrivia = Vec<TriviaPiece>;

/// Ordered list of same-line non-code trivia pieces trailing a [`Token`].
pub type TrailingTrivia = Vec<TriviaPiece>;

/// Classification of a non-significant source trivia span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriviaKind {
    /// Leading UTF-8 Byte Order Mark (`U+FEFF`) at byte `0`.
    Bom,
    /// Horizontal whitespace (`0x20`, `0x09`, `0x0B`, `0x0C`).
    Whitespace,
    /// `# ...` line comment up to (not including) the line break.
    Comment,
    /// Absorbed continuation line break (`LF`, `CRLF`, or `CR`) inside delimiters or after trailing operators.
    Newline,
}

/// Single contiguous span of source trivia attached to a [`Token`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TriviaPiece {
    /// Category of trivia (`Bom`, `Whitespace`, `Comment`, or `Newline`).
    pub kind: TriviaKind,
    /// Exact half-open byte interval `[start, end)` in the source buffer.
    pub span: Span,
}

/// Reserved R control-flow and function definition keywords.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Keyword {
    /// `if` conditional keyword.
    If,
    /// `else` branch keyword.
    Else,
    /// `repeat` unconditional loop keyword.
    Repeat,
    /// `while` loop keyword.
    While,
    /// `function` closure definition keyword.
    Function,
    /// `for` iterator loop keyword.
    For,
    /// `in` sequence membership keyword inside `for (v in seq)`.
    In,
    /// `next` loop step-continuation keyword.
    Next,
    /// `break` loop exit keyword.
    Break,
}

impl Keyword {
    /// Classifies an unquoted identifier string if it matches a reserved R control keyword.
    ///
    /// # Arguments
    /// * `ident` - Unquoted identifier slice.
    ///
    /// # Returns
    /// `Some(Keyword)` for reserved control keywords, otherwise `None`.
    #[must_use]
    pub fn from_ident(ident: &str) -> Option<Self> {
        match ident {
            "if" => Some(Self::If),
            "else" => Some(Self::Else),
            "repeat" => Some(Self::Repeat),
            "while" => Some(Self::While),
            "function" => Some(Self::Function),
            "for" => Some(Self::For),
            "in" => Some(Self::In),
            "next" => Some(Self::Next),
            "break" => Some(Self::Break),
            _ => None,
        }
    }

    /// Returns the canonical R source spelling of this [`Keyword`].
    ///
    /// # Returns
    /// Static keyword slice (`"if"`, `"else"`, etc.).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::If => "if",
            Self::Else => "else",
            Self::Repeat => "repeat",
            Self::While => "while",
            Self::Function => "function",
            Self::For => "for",
            Self::In => "in",
            Self::Next => "next",
            Self::Break => "break",
        }
    }
}

/// Strongly-typed R 4.x lexical token payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// Reserved control-flow or `function` keyword.
    Keyword(
        /// Matched reserved keyword.
        Keyword,
    ),
    /// `NULL` singleton literal.
    Null,
    /// Logical literal (`TRUE`, `FALSE`, `NA`).
    Logical(
        /// Three-valued [`RLogical`] payload.
        RLogical,
    ),
    /// 32-bit integer literal (`42L`, `0x1AL`, `NA_integer_`).
    Integer(
        /// Strongly-typed [`RInteger`] payload.
        RInteger,
    ),
    /// IEEE-754 double literal (`1.5`, `0x1.fp3`, `Inf`, `NaN`, `NA_real_`).
    Double(
        /// Strongly-typed [`RDouble`] payload.
        RDouble,
    ),
    /// Pure imaginary numeric literal (`3i`, `2.5i`, `0i`).
    ComplexImag(
        /// Imaginary component [`RDouble`] magnitude.
        RDouble,
    ),
    /// Missing complex sentinel `NA_complex_`.
    NaComplex,
    /// Missing character sentinel `NA_character_`.
    NaCharacter,
    /// Decoded string or balanced raw string literal.
    String(
        /// Interned decoded UTF-8 string value.
        SymbolId,
    ),
    /// Syntactic or backtick-quoted identifier.
    Ident {
        /// Interned identifier name (unescaped when `backticked == true`).
        sym: SymbolId,
        /// `true` when originally enclosed in backticks.
        backticked: bool,
    },
    /// Variadic dots symbol `...`.
    Ellipsis,
    /// Positional variadic reference `..1`, `..2`, ...
    DotDotN(
        /// One-based variadic index (`>= 1`).
        u32,
    ),
    /// R 4.1+ native pipe placeholder `_`.
    Placeholder,
    /// User-defined or built-in `%...%` infix operator (`%%`, `%/%`, `%*%`, `%in%`, etc.).
    SpecialInfix(
        /// Interned operator spelling including enclosing `%` delimiters.
        SymbolId,
    ),
    /// Opening parenthesis `(`.
    LParen,
    /// Closing parenthesis `)`.
    RParen,
    /// Opening single bracket `[`.
    LBracket,
    /// Closing single bracket `]`.
    RBracket,
    /// Opening double bracket `[[`.
    LDoubleBracket,
    /// Closing double bracket `]]`.
    RDoubleBracket,
    /// Opening brace `{`.
    LBrace,
    /// Closing brace `}`.
    RBrace,
    /// Argument/index separator `,`.
    Comma,
    /// Explicit statement separator `;`.
    Semicolon,
    /// Context-sensitive statement-terminating newline (`LF`, `CRLF`, or `CR`).
    Newline,
    /// `+` operator.
    Plus,
    /// `-` operator.
    Minus,
    /// `*` operator.
    Star,
    /// `/` operator.
    Slash,
    /// `^` or `**` exponentiation operator.
    Caret,
    /// `:` sequence operator.
    Colon,
    /// `::` exported namespace access operator.
    DoubleColon,
    /// `:::` internal namespace access operator.
    TripleColon,
    /// `$` list/environment member extraction operator.
    Dollar,
    /// `@` S4 slot extraction operator.
    At,
    /// `~` formula operator.
    Tilde,
    /// `?` help inquiry operator.
    Question,
    /// Backslash R 4.1+ shorthand lambda introducer (`\(x) x + 1`).
    Backslash,
    /// `!` negation operator.
    Bang,
    /// `!=` inequality operator.
    BangEq,
    /// `=` named-argument or assignment operator.
    Eq,
    /// `==` equality operator.
    EqEq,
    /// `<` less-than operator.
    Lt,
    /// `<=` less-than-or-equal operator.
    Le,
    /// `>` greater-than operator.
    Gt,
    /// `>=` greater-than-or-equal operator.
    Ge,
    /// `&` elementwise logical `AND` operator.
    And,
    /// `&&` scalar short-circuit logical `AND` operator.
    And2,
    /// `|` elementwise logical `OR` operator.
    Or,
    /// `||` scalar short-circuit logical `OR` operator.
    Or2,
    /// `|>` R 4.1+ native forward pipe operator.
    Pipe,
    /// `<-` or `:=` left assignment operator.
    LeftAssign,
    /// `<<-` super-environment left assignment operator.
    SuperLeftAssign,
    /// `->` right assignment operator.
    RightAssign,
    /// `->>` super-environment right assignment operator.
    SuperRightAssign,
    /// End-of-file sentinel token carrying any trailing file trivia.
    Eof,
}

impl TokenKind {
    /// Returns `true` when this token cannot terminate a complete R expression, meaning any
    /// immediately following line break at top-level or inside `{ ... }` is a line continuation
    /// rather than a [`TokenKind::Newline`] statement separator.
    ///
    /// # Returns
    /// `true` if a subsequent newline must be absorbed into trivia, `false` if it terminates a statement.
    #[must_use]
    pub const fn forces_line_continuation(self) -> bool {
        matches!(
            self,
            Self::Keyword(Keyword::Else | Keyword::Repeat | Keyword::Function | Keyword::In)
                | Self::SpecialInfix(_)
                | Self::LParen
                | Self::LBracket
                | Self::LDoubleBracket
                | Self::LBrace
                | Self::Comma
                | Self::Semicolon
                | Self::Newline
                | Self::Plus
                | Self::Minus
                | Self::Star
                | Self::Slash
                | Self::Caret
                | Self::Colon
                | Self::DoubleColon
                | Self::TripleColon
                | Self::Dollar
                | Self::At
                | Self::Tilde
                | Self::Question
                | Self::Backslash
                | Self::Bang
                | Self::BangEq
                | Self::Eq
                | Self::EqEq
                | Self::Lt
                | Self::Le
                | Self::Gt
                | Self::Ge
                | Self::And
                | Self::And2
                | Self::Or
                | Self::Or2
                | Self::Pipe
                | Self::LeftAssign
                | Self::SuperLeftAssign
                | Self::RightAssign
                | Self::SuperRightAssign
        )
    }

    /// Formats a deterministic human- and `FileCheck`-readable summary of this [`TokenKind`].
    ///
    /// # Arguments
    /// * `interner` - [`SymbolInterner`] resolving interned identifier/string/operator symbols.
    ///
    /// # Returns
    /// Canonical diagnostic/dump string (e.g., `"INT(42L)"`, `"IDENT(foo)"`, `"PIPE"`).
    #[must_use]
    pub fn summary(self, interner: &SymbolInterner) -> String {
        match self {
            Self::Keyword(kw) => format!("KW({})", kw.as_str()),
            Self::Null => "NULL".to_owned(),
            Self::Logical(v) => format!("LOGICAL({v})"),
            Self::Integer(v) => format!("INT({v})"),
            Self::Double(v) => format!("DBL({v})"),
            Self::ComplexImag(v) => format!("IMAG({v}i)"),
            Self::NaComplex => "NA_COMPLEX".to_owned(),
            Self::NaCharacter => "NA_CHAR".to_owned(),
            Self::String(sym) => {
                let text = interner.resolve(sym).unwrap_or("");
                format!("STR({text:?})")
            }
            Self::Ident { sym, backticked } => {
                let text = interner.resolve(sym).unwrap_or("");
                if backticked {
                    format!("BACKTICK({text})")
                } else {
                    format!("IDENT({text})")
                }
            }
            Self::Ellipsis => "ELLIPSIS".to_owned(),
            Self::DotDotN(n) => format!("DOTDOT({n})"),
            Self::Placeholder => "PLACEHOLDER".to_owned(),
            Self::SpecialInfix(sym) => {
                let text = interner.resolve(sym).unwrap_or("");
                format!("INFIX({text})")
            }
            Self::LParen => "LPAREN".to_owned(),
            Self::RParen => "RPAREN".to_owned(),
            Self::LBracket => "LBRACKET".to_owned(),
            Self::RBracket => "RBRACKET".to_owned(),
            Self::LDoubleBracket => "LDBRACKET".to_owned(),
            Self::RDoubleBracket => "RDBRACKET".to_owned(),
            Self::LBrace => "LBRACE".to_owned(),
            Self::RBrace => "RBRACE".to_owned(),
            Self::Comma => "COMMA".to_owned(),
            Self::Semicolon => "SEMI".to_owned(),
            Self::Newline => "NEWLINE".to_owned(),
            Self::Plus => "PLUS".to_owned(),
            Self::Minus => "MINUS".to_owned(),
            Self::Star => "STAR".to_owned(),
            Self::Slash => "SLASH".to_owned(),
            Self::Caret => "CARET".to_owned(),
            Self::Colon => "COLON".to_owned(),
            Self::DoubleColon => "DCOLON".to_owned(),
            Self::TripleColon => "TCOLON".to_owned(),
            Self::Dollar => "DOLLAR".to_owned(),
            Self::At => "AT".to_owned(),
            Self::Tilde => "TILDE".to_owned(),
            Self::Question => "QUESTION".to_owned(),
            Self::Backslash => "BACKSLASH".to_owned(),
            Self::Bang => "BANG".to_owned(),
            Self::BangEq => "BANGEQ".to_owned(),
            Self::Eq => "EQ".to_owned(),
            Self::EqEq => "EQEQ".to_owned(),
            Self::Lt => "LT".to_owned(),
            Self::Le => "LE".to_owned(),
            Self::Gt => "GT".to_owned(),
            Self::Ge => "GE".to_owned(),
            Self::And => "AND".to_owned(),
            Self::And2 => "AND2".to_owned(),
            Self::Or => "OR".to_owned(),
            Self::Or2 => "OR2".to_owned(),
            Self::Pipe => "PIPE".to_owned(),
            Self::LeftAssign => "LASSIGN".to_owned(),
            Self::SuperLeftAssign => "SLASSIGN".to_owned(),
            Self::RightAssign => "RASSIGN".to_owned(),
            Self::SuperRightAssign => "SRASSIGN".to_owned(),
            Self::Eof => "EOF".to_owned(),
        }
    }
}

/// Lossless source token pairing a [`TokenKind`], exact [`Span`], and surrounding trivia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// Lexical category and strongly-typed scalar/symbol payload.
    pub kind: TokenKind,
    /// Half-open byte span `[start, end)` of the token text itself (excluding trivia).
    pub span: Span,
    /// Preceding whitespace, comments, BOM, and absorbed continuation newlines.
    pub leading_trivia: LeadingTrivia,
    /// Same-line trailing horizontal whitespace and `#` comment.
    pub trailing_trivia: TrailingTrivia,
}

impl Token {
    /// Constructs a [`Span`] from validated byte indices inside `file`.
    ///
    /// # Arguments
    /// * `file` - Source [`FileId`].
    /// * `start` - Start byte index (`<= end`).
    /// * `end` - End byte index (`>= start`).
    ///
    /// # Returns
    /// Validated [`Span`].
    #[must_use]
    pub fn make_span(file: FileId, start: usize, end: usize) -> Span {
        let s = BytePos::new(u32::try_from(start).unwrap_or(u32::MAX));
        let e = BytePos::new(u32::try_from(end).unwrap_or(u32::MAX));
        Span::try_new(file, s, e).unwrap_or_else(|_| Span::point(file, s))
    }
}

/// Reconstructs the exact original source text from a lossless slice of [`Token`]s.
///
/// # Arguments
/// * `source` - Original UTF-8 source buffer referenced by token/trivia spans.
/// * `tokens` - Complete token stream returned by [`crate::lex_source`].
///
/// # Returns
/// Concatenated UTF-8 string across all leading trivia, token spans, and trailing trivia.
#[must_use]
pub fn reconstruct_lossless(source: &str, tokens: &[Token]) -> String {
    let mut out = String::with_capacity(source.len());
    for tok in tokens {
        for piece in &tok.leading_trivia {
            out.push_str(
                source
                    .get(piece.span.start().as_usize()..piece.span.end().as_usize())
                    .unwrap_or(""),
            );
        }
        out.push_str(
            source
                .get(tok.span.start().as_usize()..tok.span.end().as_usize())
                .unwrap_or(""),
        );
        for piece in &tok.trailing_trivia {
            out.push_str(
                source
                    .get(piece.span.start().as_usize()..piece.span.end().as_usize())
                    .unwrap_or(""),
            );
        }
    }
    out
}

/// Formats a token stream into deterministic line-per-token `FileCheck` text (`--emit-tokens`).
///
/// # Arguments
/// * `interner` - [`SymbolInterner`] used when lexing `tokens`.
/// * `tokens` - Token sequence to format.
///
/// # Returns
/// Newline-delimited token summary lines (`<start>..<end> <SUMMARY>`).
#[must_use]
pub fn format_token_stream(interner: &SymbolInterner, tokens: &[Token]) -> String {
    let mut out = String::new();
    for tok in tokens {
        let _ = writeln!(
            out,
            "{}..{} {}",
            tok.span.start().raw(),
            tok.span.end().raw(),
            tok.kind.summary(interner)
        );
    }
    out
}
