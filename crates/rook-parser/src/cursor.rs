// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Token-stream cursor, delimiter-aware lookahead, and statement-boundary error recovery.

use crate::validate::check_unconsumed_placeholders;
use rook_ast::{ArgNode, AstArena, ExprKind, ExprNode, MemberField, ParamNode, StmtNode};
use rook_core::{ArgId, BytePos, ExprId, FileId, ParamId, RLanguageVersion, Span, StmtId};
use rook_error::{RookError, RookResult};
use rook_lexer::{Keyword, Token, TokenKind};
use rook_source::SymbolInterner;
use std::collections::BTreeSet;

/// Parsed expression wrapper tracking token bounds, grouping parens, and relational state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedExpr {
    /// Arena handle for the parsed expression.
    pub id: ExprId,
    /// Zero-based index of the first token belonging to this expression.
    pub first_tok: u32,
    /// Starting byte [`Span`] of this expression.
    pub start_span: Span,
    /// `true` when the expression was enclosed directly in `( ... )` grouping parentheses.
    pub parenthesized: bool,
    /// `true` when the expression is an unparenthesized tier-9 relational binary expression.
    pub unparen_nonassoc: bool,
}

/// Mutable parser state cursor over a lossless [`Token`] slice.
pub struct ParserState<'src> {
    /// Originating file identifier.
    pub(crate) file: FileId,
    /// Raw source buffer (used to distinguish `<-` vs `:=` on [`TokenKind::LeftAssign`]).
    pub(crate) source: &'src str,
    /// Borrowed token stream ending with [`TokenKind::Eof`].
    pub(crate) tokens: &'src [Token],
    /// Symbol interner for diagnostic token formatting.
    pub(crate) interner: &'src SymbolInterner,
    /// Owned AST node arena being populated.
    pub(crate) arena: AstArena,
    /// Validated R 4.1+ `_` placeholder [`ExprId`]s consumed by enclosing `|>` calls.
    pub(crate) valid_placeholders: BTreeSet<ExprId>,
    /// Active R 4.0–4.6 language standard governing syntax availability.
    pub(crate) lang_version: RLanguageVersion,
    /// Current `{ ... }` nesting depth (`> 0` permits newlines before `else`).
    pub(crate) brace_depth: u32,
    /// Current zero-based cursor index into `tokens`.
    pub(crate) pos: usize,
}

impl<'src> ParserState<'src> {
    /// Initializes a new [`ParserState`] positioned at token `0` targeting `lang_version`.
    ///
    /// # Arguments
    /// * `file` - Source [`FileId`].
    /// * `source` - Backing source text.
    /// * `tokens` - Token slice.
    /// * `interner` - [`SymbolInterner`] for diagnostics.
    /// * `arena` - Destination [`AstArena`].
    /// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
    ///
    /// # Returns
    /// Fresh [`ParserState`] enforcing `lang_version` syntax gates.
    #[must_use]
    pub const fn with_version(
        file: FileId,
        source: &'src str,
        tokens: &'src [Token],
        interner: &'src SymbolInterner,
        arena: AstArena,
        lang_version: RLanguageVersion,
    ) -> Self {
        Self {
            file,
            source,
            tokens,
            interner,
            arena,
            valid_placeholders: BTreeSet::new(),
            lang_version,
            brace_depth: 0,
            pos: 0,
        }
    }

    /// Consumes `self` and returns the populated [`AstArena`].
    ///
    /// # Returns
    /// Owned [`AstArena`].
    #[must_use]
    pub fn into_arena(self) -> AstArena {
        self.arena
    }

    /// Parses all top-level statements with error recovery across `;` and newline boundaries.
    ///
    /// # Returns
    /// `(top_stmts, errors)` collected across the entire file.
    pub fn parse_program(&mut self) -> (Vec<StmtId>, Vec<RookError>) {
        let mut stmts = Vec::new();
        let mut errors = Vec::new();

        self.skip_stmt_separators();
        while self.peek_kind() != TokenKind::Eof {
            let expr_mark = self.arena.expr_count();
            match self.parse_single_stmt(expr_mark, TokenKind::Eof) {
                Ok(stmt_id) => stmts.push(stmt_id),
                Err(err) => {
                    errors.push(err);
                    self.synchronize_top_level();
                }
            }
            self.skip_stmt_separators();
        }
        (stmts, errors)
    }

    /// Parses one complete statement and verifies statement termination and `_` placeholders.
    ///
    /// # Arguments
    /// * `expr_mark` - Expression count prior to this statement for placeholder checking.
    /// * `block_closer` - [`TokenKind::Eof`] at top-level or [`TokenKind::RBrace`] inside `{...}`.
    ///
    /// # Returns
    /// Allocated [`StmtId`].
    ///
    /// # Errors
    /// Returns syntax or capacity [`RookError`] on malformed statement or trailing tokens.
    pub(crate) fn parse_single_stmt(
        &mut self,
        expr_mark: usize,
        block_closer: TokenKind,
    ) -> RookResult<StmtId> {
        let parsed = self.parse_expr(0, true)?;
        let next = self.peek_kind();
        if !matches!(
            next,
            TokenKind::Semicolon | TokenKind::Newline | TokenKind::Eof
        ) && next != block_closer
        {
            return Err(self.unexpected_current("statement separator (';' or newline)"));
        }
        check_unconsumed_placeholders(&self.arena, &self.valid_placeholders, expr_mark)?;
        let end_span = self.prev_span(parsed.start_span);
        let span = parsed
            .start_span
            .merge(end_span)
            .unwrap_or(parsed.start_span);
        self.arena.alloc_stmt(StmtNode {
            expr: parsed.id,
            span,
        })
    }

    /// Returns the [`TokenKind`] at the current cursor (`Eof` when empty or at end).
    ///
    /// # Returns
    /// Current [`TokenKind`].
    #[must_use]
    pub(crate) fn peek_kind(&self) -> TokenKind {
        self.tokens
            .get(self.pos)
            .map_or(TokenKind::Eof, |tok| tok.kind)
    }

    /// Returns the [`TokenKind`] at `self.pos + offset` (`Eof` when out of bounds).
    ///
    /// # Arguments
    /// * `offset` - Lookahead offset from `self.pos`.
    ///
    /// # Returns
    /// Lookahead [`TokenKind`].
    #[must_use]
    pub(crate) fn peek_nth_kind(&self, offset: usize) -> TokenKind {
        self.tokens
            .get(self.pos.saturating_add(offset))
            .map_or(TokenKind::Eof, |tok| tok.kind)
    }

    /// Returns the byte [`Span`] of the current token (or empty point span when `tokens` is empty).
    ///
    /// # Returns
    /// Current token [`Span`].
    #[must_use]
    pub(crate) fn peek_span(&self) -> Span {
        let default_span = Span::point(self.file, BytePos::ZERO);
        self.tokens
            .get(self.pos)
            .map_or(default_span, |tok| tok.span)
    }

    /// Returns the byte [`Span`] of the previously consumed token, or `fallback` at index `0`.
    ///
    /// # Arguments
    /// * `fallback` - Fallback [`Span`] when `self.pos == 0`.
    ///
    /// # Returns
    /// Previous token [`Span`].
    #[must_use]
    pub(crate) fn prev_span(&self, fallback: Span) -> Span {
        self.pos
            .checked_sub(1)
            .and_then(|idx| self.tokens.get(idx))
            .map_or(fallback, |tok| tok.span)
    }

    /// Returns the current zero-based token index clamped to `u32`.
    ///
    /// # Returns
    /// Current `u32` token index.
    #[must_use]
    pub(crate) fn current_tok_u32(&self) -> u32 {
        u32::try_from(self.pos).unwrap_or(u32::MAX)
    }

    /// Advances the cursor by 1 token and returns `(kind, span)`.
    ///
    /// # Returns
    /// Consumed `(TokenKind, Span)` pair.
    pub(crate) fn bump(&mut self) -> (TokenKind, Span) {
        let kind = self.peek_kind();
        let span = self.peek_span();
        self.pos = self.pos.saturating_add(1);
        (kind, span)
    }

    /// Skips any contiguous [`TokenKind::Newline`] tokens.
    pub(crate) fn skip_newlines(&mut self) {
        while self.peek_kind() == TokenKind::Newline {
            self.pos = self.pos.saturating_add(1);
        }
    }

    /// Skips any contiguous `;` and [`TokenKind::Newline`] statement separators.
    pub(crate) fn skip_stmt_separators(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Semicolon | TokenKind::Newline) {
            self.pos = self.pos.saturating_add(1);
        }
    }

    /// Checks whether an `else` clause follows the current `if` consequent, respecting `{ ... }` rules.
    ///
    /// # Returns
    /// `true` if `else` immediately follows, or follows across newlines inside `{ ... }`.
    #[must_use]
    pub(crate) fn has_else_ahead(&self) -> bool {
        if self.peek_kind() == TokenKind::Keyword(Keyword::Else) {
            return true;
        }
        if self.brace_depth == 0 {
            return false;
        }
        let mut offset = 0usize;
        while self.peek_nth_kind(offset) == TokenKind::Newline {
            offset = offset.saturating_add(1);
        }
        self.peek_nth_kind(offset) == TokenKind::Keyword(Keyword::Else)
    }

    /// Consumes `expected` or returns [`RookError::ParserUnexpectedToken`].
    ///
    /// # Arguments
    /// * `expected` - Exact [`TokenKind`] required.
    /// * `description` - Human-readable description of `expected`.
    ///
    /// # Returns
    /// [`Span`] of the consumed token.
    ///
    /// # Errors
    /// Returns [`RookError::ParserUnexpectedToken`] if `peek_kind() != expected`.
    pub(crate) fn expect_token(
        &mut self,
        expected: TokenKind,
        description: &str,
    ) -> RookResult<Span> {
        if self.peek_kind() == expected {
            let (_, span) = self.bump();
            Ok(span)
        } else {
            Err(self.unexpected_current(description))
        }
    }

    /// Consumes a matching closing delimiter (`)`, `]`, `]]`, or `}`), reporting delimiter mismatches.
    ///
    /// # Arguments
    /// * `expected_kind` - Expected closing [`TokenKind`].
    /// * `opening` - Opening delimiter character (`'('`, `'['`, or `'{'`).
    /// * `open_span` - [`Span`] of the opening delimiter.
    /// * `expected_char` - Expected closing character (`')'`, `']'`, or `'}'`).
    ///
    /// # Returns
    /// [`Span`] of the matched closing delimiter.
    ///
    /// # Errors
    /// Returns [`RookError::ParserMismatchedDelimiter`] on EOF or wrong closing delimiter,
    /// or [`RookError::ParserUnexpectedToken`] on an extraneous inner token.
    pub(crate) fn expect_closer(
        &mut self,
        expected_kind: TokenKind,
        opening: char,
        open_span: Span,
        expected_char: char,
    ) -> RookResult<Span> {
        let cur = self.peek_kind();
        if cur == expected_kind {
            let (_, span) = self.bump();
            return Ok(span);
        }
        if matches!(
            cur,
            TokenKind::Eof
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RDoubleBracket
                | TokenKind::RBrace
        ) {
            return Err(RookError::ParserMismatchedDelimiter {
                opening,
                open_span,
                expected: expected_char,
                close_span: self.peek_span(),
            });
        }
        Err(self.unexpected_current(&format!("'{expected_char}'")))
    }

    /// Parses an identifier, string, `...`, or `..N` selector after `::`, `:::`, `$`, or `@`.
    ///
    /// # Arguments
    /// * `expected_desc` - Expected grammar description for error reporting.
    ///
    /// # Returns
    /// Parsed [`MemberField`].
    ///
    /// # Errors
    /// Returns [`RookError::ParserUnexpectedToken`] if current token is not a valid selector.
    pub(crate) fn parse_member_field(&mut self, expected_desc: &str) -> RookResult<MemberField> {
        let cur = self.peek_kind();
        if let TokenKind::Ident { sym, backticked } = cur {
            let _ = self.bump();
            Ok(MemberField::Ident { sym, backticked })
        } else if let TokenKind::String(sym) = cur {
            let _ = self.bump();
            Ok(MemberField::String(sym))
        } else if cur == TokenKind::Ellipsis {
            let _ = self.bump();
            Ok(MemberField::Ellipsis)
        } else if let TokenKind::DotDotN(n) = cur {
            let _ = self.bump();
            Ok(MemberField::DotDotN(n))
        } else {
            Err(self.unexpected_current(expected_desc))
        }
    }

    /// Parses a formal parameter or `for`-loop variable name (`Ident`, `...`, or `..N`).
    ///
    /// # Arguments
    /// * `expected_desc` - Expected grammar description for error reporting.
    ///
    /// # Returns
    /// `(ParamName, Span)` of the consumed symbol token.
    ///
    /// # Errors
    /// Returns [`RookError::ParserUnexpectedToken`] if current token is not an `Ident`, `...`, or `..N`.
    pub(crate) fn parse_param_name(
        &mut self,
        expected_desc: &str,
    ) -> RookResult<(rook_ast::ParamName, Span)> {
        let cur = self.peek_kind();
        if let TokenKind::Ident { sym, backticked } = cur {
            let (_, sp) = self.bump();
            Ok((rook_ast::ParamName::Named { sym, backticked }, sp))
        } else if cur == TokenKind::Ellipsis {
            let (_, sp) = self.bump();
            Ok((rook_ast::ParamName::Ellipsis, sp))
        } else if let TokenKind::DotDotN(n) = cur {
            let (_, sp) = self.bump();
            Ok((rook_ast::ParamName::DotDotN(n), sp))
        } else {
            Err(self.unexpected_current(expected_desc))
        }
    }

    /// Formats a [`RookError::ParserUnexpectedToken`] for the current lookahead token.
    ///
    /// # Arguments
    /// * `expected` - Description of what grammar construct was expected.
    ///
    /// # Returns
    /// Structured [`RookError::ParserUnexpectedToken`].
    #[must_use]
    pub(crate) fn unexpected_current(&self, expected: &str) -> RookError {
        RookError::ParserUnexpectedToken {
            found: self.peek_kind().summary(self.interner),
            expected: expected.to_owned(),
            span: self.peek_span(),
        }
    }

    /// Allocates a finished [`ExprNode`] in `self.arena` spanning from `first_tok` to `pos - 1`.
    ///
    /// # Arguments
    /// * `kind` - Constructed [`ExprKind`].
    /// * `first_tok` - Starting token index.
    /// * `start_span` - Starting token [`Span`].
    /// * `unparen_nonassoc` - Whether this node is an unparenthesized tier-9 relational binary op.
    ///
    /// # Returns
    /// [`ParsedExpr`] wrapping the allocated [`ExprId`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `self.arena` exceeds `max_nodes`.
    pub(crate) fn finish_expr(
        &mut self,
        kind: ExprKind,
        first_tok: u32,
        start_span: Span,
        unparen_nonassoc: bool,
    ) -> RookResult<ParsedExpr> {
        let last_idx = self.pos.saturating_sub(1);
        let last_tok = u32::try_from(last_idx).unwrap_or(first_tok);
        let end_span = self.prev_span(start_span);
        let span = start_span.merge(end_span).unwrap_or(start_span);
        let id = self.arena.alloc_expr(ExprNode {
            kind,
            span,
            first_token: first_tok,
            last_token: last_tok,
        })?;
        Ok(ParsedExpr {
            id,
            first_tok,
            start_span,
            parenthesized: false,
            unparen_nonassoc,
        })
    }

    /// Allocates a [`ParamNode`] in `self.arena`.
    ///
    /// # Arguments
    /// * `node` - Parameter specification.
    ///
    /// # Returns
    /// Allocated [`ParamId`].
    ///
    /// # Errors
    /// Propagates arena capacity errors.
    pub(crate) fn alloc_param(&mut self, node: ParamNode) -> RookResult<ParamId> {
        self.arena.alloc_param(node)
    }

    /// Allocates an [`ArgNode`] in `self.arena`.
    ///
    /// # Arguments
    /// * `node` - Argument slot specification.
    ///
    /// # Returns
    /// Allocated [`ArgId`].
    ///
    /// # Errors
    /// Propagates arena capacity errors.
    pub(crate) fn alloc_arg(&mut self, node: ArgNode) -> RookResult<ArgId> {
        self.arena.alloc_arg(node)
    }

    /// Advances past tokens up to the next top-level `;`, newline, or `Eof`, balancing delimiters.
    fn synchronize_top_level(&mut self) {
        let mut depth: u32 = 0;
        loop {
            let kind = self.peek_kind();
            if kind == TokenKind::Eof {
                break;
            }
            if depth == 0 && matches!(kind, TokenKind::Semicolon | TokenKind::Newline) {
                let _ = self.bump();
                break;
            }
            if matches!(
                kind,
                TokenKind::LParen
                    | TokenKind::LBracket
                    | TokenKind::LDoubleBracket
                    | TokenKind::LBrace
            ) {
                depth = depth.saturating_add(1);
            } else if matches!(
                kind,
                TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::RDoubleBracket
                    | TokenKind::RBrace
            ) {
                depth = depth.saturating_sub(1);
            }
            let _ = self.bump();
        }
        self.brace_depth = 0;
    }
}
