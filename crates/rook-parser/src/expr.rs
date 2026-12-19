// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 18-tier Pratt expression, control-flow, closure, and call/subset parser (`rook-parser::expr`).

use crate::cursor::{ParsedExpr, ParserState};
use crate::validate::{validate_assign_target, validate_pipe_rhs_for_version};
use rook_ast::{
    ArgLabel, ArgNode, AssignOp, Associativity, BinaryOp, ExprKind, LambdaFlavor, MemberField,
    MemberKind, ParamNode, SubsetKind, UnaryOp,
};
use rook_core::{ArgId, ParamId, RLanguageVersion, Span};
use rook_error::{RookError, RookResult};
use rook_lexer::{Keyword, TokenKind};

/// Postfix or binary infix action dispatched inside the Pratt operator loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InfixOp {
    /// `$` or `@` member/slot access (tier `17`).
    Member(
        /// `$` vs `@` flavor.
        MemberKind,
    ),
    /// `(...)` function call invocation (tier `16`).
    Call,
    /// `[...]` or `[[...]]` subsetting (tier `16`).
    Subset(
        /// Single vs double bracket flavor.
        SubsetKind,
    ),
    /// R 4.1+ native pipe `|>` (tier `12`, left-associative).
    Pipe,
    /// Standard binary operator across tiers `1..=15`.
    Binary(
        /// [`BinaryOp`] variant.
        BinaryOp,
    ),
    /// Assignment operator across tiers `2..=4`.
    Assign(
        /// [`AssignOp`] variant.
        AssignOp,
    ),
}

impl ParserState<'_> {
    /// Parses an R expression whose operators have left-binding power `>= min_bp`.
    ///
    /// # Arguments
    /// * `min_bp` - Minimum left-binding power (`2 * tier`).
    /// * `allow_eq_assign` - Whether unparenthesized `=` assignment (`tier 2`) is permitted.
    ///
    /// # Returns
    /// [`ParsedExpr`] representing the parsed subtree.
    ///
    /// # Errors
    /// Returns syntax or arena capacity [`RookError`] on malformed constructs.
    pub(crate) fn parse_expr(
        &mut self,
        min_bp: u8,
        allow_eq_assign: bool,
    ) -> RookResult<ParsedExpr> {
        let mut lhs = self.parse_prefix(allow_eq_assign)?;

        while let Some((op, lbp)) = self.peek_infix_op(allow_eq_assign) {
            if matches!(op, InfixOp::Binary(bin) if bin.associativity() == Associativity::NonAssoc)
                && lhs.unparen_nonassoc
            {
                return Err(RookError::ParserUnexpectedToken {
                    found: self.peek_kind().summary(self.interner),
                    expected: "parentheses around chained non-associative relational operator"
                        .to_owned(),
                    span: self.peek_span(),
                });
            }
            if lbp < min_bp {
                break;
            }
            lhs = self.parse_led(lhs, op, allow_eq_assign)?;
        }
        Ok(lhs)
    }

    /// Parses a prefix (`nud`) expression: literals, symbols, parens, blocks, lambdas, loops, or unary ops.
    ///
    /// # Arguments
    /// * `allow_eq_assign` - Propagated to low-precedence prefix `?` operands.
    ///
    /// # Returns
    /// [`ParsedExpr`] for the prefix atom or compound construct.
    ///
    /// # Errors
    /// Returns syntax or capacity [`RookError`].
    fn parse_prefix(&mut self, allow_eq_assign: bool) -> RookResult<ParsedExpr> {
        let first_tok = self.current_tok_u32();
        let start_span = self.peek_span();

        match self.peek_kind() {
            TokenKind::Null => self.parse_simple_atom(ExprKind::Null),
            TokenKind::Logical(v) => self.parse_simple_atom(ExprKind::Logical(v)),
            TokenKind::Integer(v) => self.parse_simple_atom(ExprKind::Integer(v)),
            TokenKind::Double(v) => self.parse_simple_atom(ExprKind::Double(v)),
            TokenKind::ComplexImag(v) => self.parse_simple_atom(ExprKind::ComplexImag(v)),
            TokenKind::NaComplex => self.parse_simple_atom(ExprKind::NaComplex),
            TokenKind::NaCharacter => self.parse_simple_atom(ExprKind::NaCharacter),
            TokenKind::Ellipsis => {
                self.parse_atom_or_namespace(ExprKind::Ellipsis, MemberField::Ellipsis)
            }
            TokenKind::DotDotN(n) => {
                self.parse_atom_or_namespace(ExprKind::DotDotN(n), MemberField::DotDotN(n))
            }
            TokenKind::Placeholder => self.parse_simple_atom(ExprKind::Placeholder),
            TokenKind::Keyword(Keyword::Break) => self.parse_simple_atom(ExprKind::Break),
            TokenKind::Keyword(Keyword::Next) => self.parse_simple_atom(ExprKind::Next),
            TokenKind::String(sym) => {
                self.parse_atom_or_namespace(ExprKind::String(sym), MemberField::String(sym))
            }
            TokenKind::Ident { sym, backticked } => self.parse_atom_or_namespace(
                ExprKind::Ident { sym, backticked },
                MemberField::Ident { sym, backticked },
            ),
            TokenKind::LParen => self.parse_paren_expr(first_tok, start_span),
            TokenKind::LBrace => self.parse_block_expr(first_tok, start_span),
            TokenKind::Keyword(Keyword::Function) => {
                self.parse_lambda_expr(LambdaFlavor::FunctionKeyword, first_tok, start_span)
            }
            TokenKind::Backslash => {
                self.parse_lambda_expr(LambdaFlavor::Shorthand, first_tok, start_span)
            }
            TokenKind::Keyword(Keyword::If) => self.parse_if_expr(first_tok, start_span),
            TokenKind::Keyword(Keyword::While) => self.parse_while_expr(first_tok, start_span),
            TokenKind::Keyword(Keyword::Repeat) => self.parse_repeat_expr(first_tok, start_span),
            TokenKind::Keyword(Keyword::For) => self.parse_for_expr(first_tok, start_span),
            TokenKind::Plus => self.parse_unary_op(UnaryOp::Plus, first_tok, start_span, false),
            TokenKind::Minus => self.parse_unary_op(UnaryOp::Minus, first_tok, start_span, false),
            TokenKind::Bang => self.parse_unary_op(UnaryOp::Not, first_tok, start_span, false),
            TokenKind::Tilde => self.parse_unary_op(UnaryOp::Formula, first_tok, start_span, false),
            TokenKind::Question => {
                self.parse_unary_op(UnaryOp::Help, first_tok, start_span, allow_eq_assign)
            }
            TokenKind::Keyword(Keyword::Else | Keyword::In)
            | TokenKind::SpecialInfix(_)
            | TokenKind::RParen
            | TokenKind::LBracket
            | TokenKind::RBracket
            | TokenKind::LDoubleBracket
            | TokenKind::RDoubleBracket
            | TokenKind::RBrace
            | TokenKind::Comma
            | TokenKind::Semicolon
            | TokenKind::Newline
            | TokenKind::Star
            | TokenKind::Slash
            | TokenKind::Caret
            | TokenKind::Colon
            | TokenKind::DoubleColon
            | TokenKind::TripleColon
            | TokenKind::Dollar
            | TokenKind::At
            | TokenKind::BangEq
            | TokenKind::Eq
            | TokenKind::EqEq
            | TokenKind::Lt
            | TokenKind::Le
            | TokenKind::Gt
            | TokenKind::Ge
            | TokenKind::And
            | TokenKind::And2
            | TokenKind::Or
            | TokenKind::Or2
            | TokenKind::Pipe
            | TokenKind::LeftAssign
            | TokenKind::SuperLeftAssign
            | TokenKind::RightAssign
            | TokenKind::SuperRightAssign
            | TokenKind::Eof => Err(self.unexpected_current("expression")),
        }
    }

    /// Consumes a single-token atom and allocates its [`ExprKind`].
    ///
    /// # Arguments
    /// * `kind` - Leaf [`ExprKind`] to allocate.
    ///
    /// # Returns
    /// Allocated [`ParsedExpr`].
    ///
    /// # Errors
    /// Propagates arena capacity errors.
    fn parse_simple_atom(&mut self, kind: ExprKind) -> RookResult<ParsedExpr> {
        let first_tok = self.current_tok_u32();
        let (_, start_span) = self.bump();
        self.finish_expr(kind, first_tok, start_span, false)
    }

    /// Parses an atom (`Ident`, `String`, `...`, `..N`) or `pkg::member` / `pkg:::member` lookup.
    ///
    /// # Arguments
    /// * `atom_kind` - [`ExprKind`] when not followed by `::` / `:::`.
    /// * `pkg_field` - [`MemberField`] selector when followed by `::` / `:::`.
    ///
    /// # Returns
    /// [`ParsedExpr`] for `atom_kind` or [`ExprKind::Namespace`].
    ///
    /// # Errors
    /// Propagates member selector or capacity errors.
    fn parse_atom_or_namespace(
        &mut self,
        atom_kind: ExprKind,
        pkg_field: MemberField,
    ) -> RookResult<ParsedExpr> {
        let first_tok = self.current_tok_u32();
        let (_, start_span) = self.bump();
        if matches!(
            self.peek_kind(),
            TokenKind::DoubleColon | TokenKind::TripleColon
        ) {
            return self.parse_namespace_tail(pkg_field, first_tok, start_span);
        }
        self.finish_expr(atom_kind, first_tok, start_span, false)
    }

    /// Parses `::member` or `:::member` following a package [`MemberField`].
    ///
    /// # Arguments
    /// * `pkg` - Package selector.
    /// * `first_tok` - Package token index.
    /// * `start_span` - Package [`Span`].
    ///
    /// # Returns
    /// [`ParsedExpr`] for [`ExprKind::Namespace`].
    ///
    /// # Errors
    /// Returns [`RookError::ParserUnexpectedToken`] if member selector is missing.
    fn parse_namespace_tail(
        &mut self,
        pkg: MemberField,
        first_tok: u32,
        start_span: Span,
    ) -> RookResult<ParsedExpr> {
        let (colon_kind, _) = self.bump();
        let internal = colon_kind == TokenKind::TripleColon;
        let member = self.parse_member_field("identifier or string after '::'/':::'")?;
        self.finish_expr(
            ExprKind::Namespace {
                pkg,
                internal,
                member,
            },
            first_tok,
            start_span,
            false,
        )
    }

    /// Parses a prefix unary operation (`+x`, `-x`, `!x`, `~x`, `?x`) with `%left` binding power.
    ///
    /// # Arguments
    /// * `op` - [`UnaryOp`] variant.
    /// * `first_tok` - Operator token index.
    /// * `start_span` - Operator [`Span`].
    /// * `allow_eq_assign` - Whether `=` is permitted inside `?` operand.
    ///
    /// # Returns
    /// [`ParsedExpr`] for [`ExprKind::Unary`].
    ///
    /// # Errors
    /// Propagates operand syntax errors.
    fn parse_unary_op(
        &mut self,
        op: UnaryOp,
        first_tok: u32,
        start_span: Span,
        allow_eq_assign: bool,
    ) -> RookResult<ParsedExpr> {
        let _ = self.bump();
        let rbp = op.tier().saturating_mul(2).saturating_add(1);
        let operand = self.parse_expr(rbp, allow_eq_assign)?.id;
        self.finish_expr(
            ExprKind::Unary { op, operand },
            first_tok,
            start_span,
            false,
        )
    }

    /// Parses `( expr )`, widening the inner node's span/tokens and marking `parenthesized = true`.
    ///
    /// # Arguments
    /// * `first_tok` - `(` token index.
    /// * `open_span` - `(` [`Span`].
    ///
    /// # Returns
    /// Widened [`ParsedExpr`] with `parenthesized = true` and `unparen_nonassoc = false`.
    ///
    /// # Errors
    /// Returns [`RookError::ParserMismatchedDelimiter`] or inner syntax errors.
    fn parse_paren_expr(&mut self, first_tok: u32, open_span: Span) -> RookResult<ParsedExpr> {
        let _ = self.bump();
        let inner = self.parse_expr(0, true)?;
        let close_span = self.expect_closer(TokenKind::RParen, '(', open_span, ')')?;
        let last_idx = self.pos.saturating_sub(1);
        let last_tok = u32::try_from(last_idx).unwrap_or(first_tok);
        let full_span = open_span.merge(close_span).unwrap_or(open_span);
        let _ = self
            .arena
            .widen_expr_bounds(inner.id, full_span, first_tok, last_tok);
        Ok(ParsedExpr {
            id: inner.id,
            first_tok,
            start_span: open_span,
            parenthesized: true,
            unparen_nonassoc: false,
        })
    }

    /// Parses `{ stmt1; stmt2 ... }`, incrementing `brace_depth` so multi-line `else` is allowed.
    ///
    /// # Arguments
    /// * `first_tok` - `{` token index.
    /// * `open_span` - `{` [`Span`].
    ///
    /// # Returns
    /// [`ParsedExpr`] for [`ExprKind::Block`].
    ///
    /// # Errors
    /// Returns delimiter mismatch or inner statement syntax errors.
    fn parse_block_expr(&mut self, first_tok: u32, open_span: Span) -> RookResult<ParsedExpr> {
        let _ = self.bump();
        self.brace_depth = self.brace_depth.saturating_add(1);
        let block_res = self.parse_block_stmts(open_span);
        self.brace_depth = self.brace_depth.saturating_sub(1);
        let stmts = block_res?;
        self.finish_expr(ExprKind::Block { stmts }, first_tok, open_span, false)
    }

    /// Parses statements inside `{ ... }` up to the matching `}`.
    ///
    /// # Arguments
    /// * `open_span` - Opening `{` [`Span`].
    ///
    /// # Returns
    /// Ordered `Vec<StmtId>` inside the block.
    ///
    /// # Errors
    /// Propagates inner statement or mismatched `}` errors.
    fn parse_block_stmts(&mut self, open_span: Span) -> RookResult<Vec<rook_core::StmtId>> {
        let mut stmts = Vec::new();
        self.skip_stmt_separators();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            let expr_mark = self.arena.expr_count();
            let stmt_id = self.parse_single_stmt(expr_mark, TokenKind::RBrace)?;
            stmts.push(stmt_id);
            self.skip_stmt_separators();
        }
        let _ = self.expect_closer(TokenKind::RBrace, '{', open_span, '}')?;
        Ok(stmts)
    }

    /// Parses `function(params) body` or `\(params) body`.
    ///
    /// # Arguments
    /// * `flavor` - [`LambdaFlavor`] (`FunctionKeyword` vs `Shorthand`).
    /// * `first_tok` - Introducer token index.
    /// * `start_span` - Introducer [`Span`].
    ///
    /// # Returns
    /// [`ParsedExpr`] for [`ExprKind::Lambda`].
    ///
    /// # Errors
    /// Propagates formal parameter list or body syntax errors.
    fn parse_lambda_expr(
        &mut self,
        flavor: LambdaFlavor,
        first_tok: u32,
        start_span: Span,
    ) -> RookResult<ParsedExpr> {
        let _ = self.bump();
        if flavor == LambdaFlavor::Shorthand && !self.lang_version.supports(RLanguageVersion::R4_1)
        {
            return Err(RookError::FeatureRequiresNewerRVersion {
                feature: "shorthand function syntax '\\(...)'",
                required: RLanguageVersion::R4_1,
                selected: self.lang_version,
                span: start_span,
            });
        }
        let params = self.parse_param_list()?;
        self.skip_newlines();
        let body = self.parse_expr(0, true)?.id;
        self.finish_expr(
            ExprKind::Lambda {
                flavor,
                params,
                body,
            },
            first_tok,
            start_span,
            false,
        )
    }

    /// Parses `(x, y = 1, ...)` formal parameter list on a function or shorthand lambda.
    ///
    /// # Returns
    /// Ordered `Vec<ParamId>`.
    ///
    /// # Errors
    /// Returns syntax or delimiter mismatch errors on invalid formals.
    fn parse_param_list(&mut self) -> RookResult<Vec<ParamId>> {
        let open_span = self.expect_token(TokenKind::LParen, "'(' starting formal parameters")?;
        if self.peek_kind() == TokenKind::RParen {
            let _ = self.bump();
            return Ok(Vec::new());
        }
        let mut params = Vec::new();
        loop {
            let param_id = self.parse_single_param()?;
            params.push(param_id);
            if self.peek_kind() == TokenKind::Comma {
                let _ = self.bump();
            } else {
                let _ = self.expect_closer(TokenKind::RParen, '(', open_span, ')')?;
                break;
            }
        }
        Ok(params)
    }

    /// Parses one formal parameter (`x`, `x = def`, `...`, `... = def`, `..1`, `..1 = def`).
    ///
    /// # Returns
    /// Allocated [`ParamId`].
    ///
    /// # Errors
    /// Returns [`RookError::ParserUnexpectedToken`] on invalid parameter syntax.
    fn parse_single_param(&mut self) -> RookResult<ParamId> {
        let (name, id_span) = self.parse_param_name("formal parameter name or '...'")?;
        let (default, span) = if self.peek_kind() == TokenKind::Eq {
            let _ = self.bump();
            let def_expr = self.parse_expr(0, false)?;
            let end_span = self.prev_span(id_span);
            (
                Some(def_expr.id),
                id_span.merge(end_span).unwrap_or(id_span),
            )
        } else {
            (None, id_span)
        };
        self.alloc_param(ParamNode {
            name,
            default,
            span,
        })
    }

    /// Parses `if (cond) then_branch [else else_branch]` with block-aware `else` disambiguation.
    ///
    /// # Arguments
    /// * `first_tok` - `if` keyword token index.
    /// * `start_span` - `if` keyword [`Span`].
    ///
    /// # Returns
    /// [`ParsedExpr`] for [`ExprKind::If`].
    ///
    /// # Errors
    /// Propagates condition, delimiter, or branch syntax errors.
    fn parse_if_expr(&mut self, first_tok: u32, start_span: Span) -> RookResult<ParsedExpr> {
        let _ = self.bump();
        self.skip_newlines();
        let open_span = self.expect_token(TokenKind::LParen, "'(' after 'if'")?;
        let cond = self.parse_expr(0, false)?.id;
        let _ = self.expect_closer(TokenKind::RParen, '(', open_span, ')')?;
        self.skip_newlines();
        let then_branch = self.parse_expr(0, true)?.id;
        let else_branch = if self.has_else_ahead() {
            self.skip_newlines();
            let _ = self.bump();
            Some(self.parse_expr(0, true)?.id)
        } else {
            None
        };
        self.finish_expr(
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            },
            first_tok,
            start_span,
            false,
        )
    }

    /// Parses `while (cond) body`.
    ///
    /// # Arguments
    /// * `first_tok` - `while` token index.
    /// * `start_span` - `while` [`Span`].
    ///
    /// # Returns
    /// [`ParsedExpr`] for [`ExprKind::While`].
    ///
    /// # Errors
    /// Propagates condition, delimiter, or body syntax errors.
    fn parse_while_expr(&mut self, first_tok: u32, start_span: Span) -> RookResult<ParsedExpr> {
        let _ = self.bump();
        self.skip_newlines();
        let open_span = self.expect_token(TokenKind::LParen, "'(' after 'while'")?;
        let cond = self.parse_expr(0, false)?.id;
        let _ = self.expect_closer(TokenKind::RParen, '(', open_span, ')')?;
        self.skip_newlines();
        let body = self.parse_expr(0, true)?.id;
        self.finish_expr(ExprKind::While { cond, body }, first_tok, start_span, false)
    }

    /// Parses `repeat body`.
    ///
    /// # Arguments
    /// * `first_tok` - `repeat` token index.
    /// * `start_span` - `repeat` [`Span`].
    ///
    /// # Returns
    /// [`ParsedExpr`] for [`ExprKind::Repeat`].
    ///
    /// # Errors
    /// Propagates body syntax or capacity errors.
    fn parse_repeat_expr(&mut self, first_tok: u32, start_span: Span) -> RookResult<ParsedExpr> {
        let _ = self.bump();
        let body = self.parse_expr(0, true)?.id;
        self.finish_expr(ExprKind::Repeat { body }, first_tok, start_span, false)
    }

    /// Parses `for (var in iter) body`.
    ///
    /// # Arguments
    /// * `first_tok` - `for` token index.
    /// * `start_span` - `for` [`Span`].
    ///
    /// # Returns
    /// [`ParsedExpr`] for [`ExprKind::For`].
    ///
    /// # Errors
    /// Propagates loop variable, `in` keyword, sequence, or body syntax errors.
    fn parse_for_expr(&mut self, first_tok: u32, start_span: Span) -> RookResult<ParsedExpr> {
        let _ = self.bump();
        self.skip_newlines();
        let open_span = self.expect_token(TokenKind::LParen, "'(' after 'for'")?;
        let (var, _) = self.parse_param_name("loop variable identifier")?;
        let _ = self.expect_token(TokenKind::Keyword(Keyword::In), "'in' inside 'for' header")?;
        let iter = self.parse_expr(0, false)?.id;
        let _ = self.expect_closer(TokenKind::RParen, '(', open_span, ')')?;
        self.skip_newlines();
        let body = self.parse_expr(0, true)?.id;
        self.finish_expr(
            ExprKind::For { var, iter, body },
            first_tok,
            start_span,
            false,
        )
    }

    /// Classifies the current lookahead token into an [`InfixOp`] and its left-binding power (`2 * tier`).
    ///
    /// # Arguments
    /// * `allow_eq_assign` - Whether `=` is enabled as [`AssignOp::Eq`].
    ///
    /// # Returns
    /// `Some((InfixOp, lbp))` for infix/postfix tokens, `None` otherwise.
    #[must_use]
    fn peek_infix_op(&self, allow_eq_assign: bool) -> Option<(InfixOp, u8)> {
        let kind = self.peek_kind();
        if let Some(bin) = token_to_binary_op(kind) {
            return Some((InfixOp::Binary(bin), bin.tier().saturating_mul(2)));
        }
        let (op, tier) = match kind {
            TokenKind::Dollar => (InfixOp::Member(MemberKind::Dollar), 17),
            TokenKind::At => (InfixOp::Member(MemberKind::Slot), 17),
            TokenKind::LParen => (InfixOp::Call, 16),
            TokenKind::LBracket => (InfixOp::Subset(SubsetKind::Single), 16),
            TokenKind::LDoubleBracket => (InfixOp::Subset(SubsetKind::Double), 16),
            TokenKind::Pipe => (InfixOp::Pipe, 12),
            TokenKind::RightAssign => (InfixOp::Assign(AssignOp::Right), AssignOp::Right.tier()),
            TokenKind::SuperRightAssign => (
                InfixOp::Assign(AssignOp::SuperRight),
                AssignOp::SuperRight.tier(),
            ),
            TokenKind::LeftAssign => {
                let asg = self.classify_left_assign();
                (InfixOp::Assign(asg), asg.tier())
            }
            TokenKind::SuperLeftAssign => (
                InfixOp::Assign(AssignOp::SuperLeft),
                AssignOp::SuperLeft.tier(),
            ),
            TokenKind::Eq if allow_eq_assign => {
                (InfixOp::Assign(AssignOp::Eq), AssignOp::Eq.tier())
            }
            TokenKind::Keyword(_)
            | TokenKind::Null
            | TokenKind::Logical(_)
            | TokenKind::Integer(_)
            | TokenKind::Double(_)
            | TokenKind::ComplexImag(_)
            | TokenKind::NaComplex
            | TokenKind::NaCharacter
            | TokenKind::String(_)
            | TokenKind::Ident { .. }
            | TokenKind::Ellipsis
            | TokenKind::DotDotN(_)
            | TokenKind::Placeholder
            | TokenKind::SpecialInfix(_)
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RDoubleBracket
            | TokenKind::LBrace
            | TokenKind::RBrace
            | TokenKind::Comma
            | TokenKind::Semicolon
            | TokenKind::Newline
            | TokenKind::Plus
            | TokenKind::Minus
            | TokenKind::Star
            | TokenKind::Slash
            | TokenKind::Caret
            | TokenKind::Colon
            | TokenKind::DoubleColon
            | TokenKind::TripleColon
            | TokenKind::Tilde
            | TokenKind::Question
            | TokenKind::Backslash
            | TokenKind::Bang
            | TokenKind::BangEq
            | TokenKind::Eq
            | TokenKind::EqEq
            | TokenKind::Lt
            | TokenKind::Le
            | TokenKind::Gt
            | TokenKind::Ge
            | TokenKind::And
            | TokenKind::And2
            | TokenKind::Or
            | TokenKind::Or2
            | TokenKind::Eof => return None,
        };
        Some((op, tier.saturating_mul(2)))
    }

    /// Distinguishes `<-` ([`AssignOp::Left`]) vs `:=` ([`AssignOp::ColonEq`]) on [`TokenKind::LeftAssign`].
    ///
    /// # Returns
    /// [`AssignOp::ColonEq`] if the token starts with `':'`, otherwise [`AssignOp::Left`].
    #[must_use]
    fn classify_left_assign(&self) -> AssignOp {
        let start = self.peek_span().start().as_usize();
        if self.source.as_bytes().get(start) == Some(&b':') {
            AssignOp::ColonEq
        } else {
            AssignOp::Left
        }
    }

    /// Consumes `op` and parses its postfix or right-hand side (`led`) combining with `lhs`.
    ///
    /// # Arguments
    /// * `lhs` - Left-hand [`ParsedExpr`].
    /// * `op` - Matched [`InfixOp`].
    /// * `allow_eq_assign` - Propagated to `?` and `=` right-hand operands.
    ///
    /// # Returns
    /// Combined [`ParsedExpr`].
    ///
    /// # Errors
    /// Propagates syntax, pipe, replacement target, or capacity errors.
    fn parse_led(
        &mut self,
        lhs: ParsedExpr,
        op: InfixOp,
        allow_eq_assign: bool,
    ) -> RookResult<ParsedExpr> {
        let (_, op_span) = self.bump();
        match op {
            InfixOp::Member(kind) => {
                let field = self.parse_member_field("member or slot name after '$'/'@'")?;
                self.finish_expr(
                    ExprKind::Member {
                        base: lhs.id,
                        kind,
                        field,
                    },
                    lhs.first_tok,
                    lhs.start_span,
                    false,
                )
            }
            InfixOp::Call => {
                let args = self.parse_arg_list(TokenKind::RParen, '(', op_span, ')')?;
                self.finish_expr(
                    ExprKind::Call {
                        callee: lhs.id,
                        args,
                    },
                    lhs.first_tok,
                    lhs.start_span,
                    false,
                )
            }
            InfixOp::Subset(kind) => {
                let close_tok = match kind {
                    SubsetKind::Single => TokenKind::RBracket,
                    SubsetKind::Double => TokenKind::RDoubleBracket,
                };
                let args = self.parse_arg_list(close_tok, '[', op_span, ']')?;
                self.finish_expr(
                    ExprKind::Subset {
                        base: lhs.id,
                        kind,
                        args,
                    },
                    lhs.first_tok,
                    lhs.start_span,
                    false,
                )
            }
            InfixOp::Pipe => {
                if !self.lang_version.supports(RLanguageVersion::R4_1) {
                    return Err(RookError::FeatureRequiresNewerRVersion {
                        feature: "native pipe operator '|>'",
                        required: RLanguageVersion::R4_1,
                        selected: self.lang_version,
                        span: op_span,
                    });
                }
                let rhs = self.parse_expr(25, false)?;
                validate_pipe_rhs_for_version(
                    &self.arena,
                    &mut self.valid_placeholders,
                    rhs,
                    self.lang_version,
                )?;
                self.finish_expr(
                    ExprKind::Pipe {
                        lhs: lhs.id,
                        rhs: rhs.id,
                    },
                    lhs.first_tok,
                    lhs.start_span,
                    false,
                )
            }
            InfixOp::Binary(bin_op) => self.parse_binary_led(lhs, bin_op, allow_eq_assign),
            InfixOp::Assign(asg_op) => self.parse_assign_led(lhs, asg_op, allow_eq_assign),
        }
    }

    /// Parses the right-hand operand of `bin_op` and allocates [`ExprKind::Binary`].
    ///
    /// # Arguments
    /// * `lhs` - Left-hand [`ParsedExpr`].
    /// * `bin_op` - Matched [`BinaryOp`].
    /// * `allow_eq_assign` - Propagated to `?` right-hand operands.
    ///
    /// # Returns
    /// Combined [`ParsedExpr`].
    ///
    /// # Errors
    /// Propagates right-hand syntax or capacity errors.
    fn parse_binary_led(
        &mut self,
        lhs: ParsedExpr,
        bin_op: BinaryOp,
        allow_eq_assign: bool,
    ) -> RookResult<ParsedExpr> {
        let base_bp = bin_op.tier().saturating_mul(2);
        let rbp = if bin_op.associativity() == Associativity::Right {
            base_bp
        } else {
            base_bp.saturating_add(1)
        };
        let rhs = self.parse_expr(rbp, allow_eq_assign)?;
        let is_nonassoc = bin_op.associativity() == Associativity::NonAssoc;
        self.finish_expr(
            ExprKind::Binary {
                op: bin_op,
                lhs: lhs.id,
                rhs: rhs.id,
            },
            lhs.first_tok,
            lhs.start_span,
            is_nonassoc,
        )
    }

    /// Parses the right-hand operand of `asg_op`, validates its target, and allocates [`ExprKind::Assign`].
    ///
    /// # Arguments
    /// * `lhs` - Left-hand [`ParsedExpr`].
    /// * `asg_op` - Matched [`AssignOp`].
    /// * `allow_eq_assign` - Propagated to `=` right-hand operands.
    ///
    /// # Returns
    /// Combined [`ParsedExpr`].
    ///
    /// # Errors
    /// Propagates right-hand syntax, invalid assignment target, or capacity errors.
    fn parse_assign_led(
        &mut self,
        lhs: ParsedExpr,
        asg_op: AssignOp,
        allow_eq_assign: bool,
    ) -> RookResult<ParsedExpr> {
        let base_bp = asg_op.tier().saturating_mul(2);
        let rbp = if asg_op.associativity() == Associativity::Right {
            base_bp
        } else {
            base_bp.saturating_add(1)
        };
        let rhs = self.parse_expr(rbp, allow_eq_assign)?;
        let target = if asg_op.is_rightward() {
            rhs.id
        } else {
            lhs.id
        };
        validate_assign_target(&self.arena, asg_op, target)?;
        self.finish_expr(
            ExprKind::Assign {
                op: asg_op,
                lhs: lhs.id,
                rhs: rhs.id,
            },
            lhs.first_tok,
            lhs.start_span,
            false,
        )
    }

    /// Parses comma-separated argument/subscript slots up to `close_kind`, preserving missing slots.
    ///
    /// # Arguments
    /// * `close_kind` - Closing [`TokenKind`] (`RParen`, `RBracket`, or `RDoubleBracket`).
    /// * `opening` - Opening character (`'('` or `'['`).
    /// * `open_span` - Opening delimiter [`Span`].
    /// * `expected_char` - Closing character (`')'` or `']'`).
    ///
    /// # Returns
    /// Ordered `Vec<ArgId>`.
    ///
    /// # Errors
    /// Propagates argument expression or delimiter mismatch errors.
    fn parse_arg_list(
        &mut self,
        close_kind: TokenKind,
        opening: char,
        open_span: Span,
        expected_char: char,
    ) -> RookResult<Vec<ArgId>> {
        if self.peek_kind() == close_kind {
            let _ = self.bump();
            return Ok(Vec::new());
        }
        let mut args = Vec::new();
        loop {
            let arg_id = self.parse_single_arg_slot(close_kind)?;
            args.push(arg_id);
            if self.peek_kind() == TokenKind::Comma {
                let _ = self.bump();
            } else {
                let _ = self.expect_closer(close_kind, opening, open_span, expected_char)?;
                break;
            }
        }
        Ok(args)
    }

    /// Parses a single call or subscript argument slot (`val`, `tag = val`, `tag = `, or empty).
    ///
    /// # Arguments
    /// * `close_kind` - Enclosing delimiter's closing [`TokenKind`].
    ///
    /// # Returns
    /// Allocated [`ArgId`].
    ///
    /// # Errors
    /// Propagates value expression or arena capacity errors.
    fn parse_single_arg_slot(&mut self, close_kind: TokenKind) -> RookResult<ArgId> {
        let cur = self.peek_kind();
        if cur == TokenKind::Comma || cur == close_kind {
            let pt = Span::point(self.file, self.peek_span().start());
            return self.alloc_arg(ArgNode {
                label: None,
                value: None,
                span: pt,
            });
        }
        if let Some(label) = self.try_consume_arg_label() {
            let start_span = self.prev_span(self.peek_span());
            let next = self.peek_kind();
            if next == TokenKind::Comma || next == close_kind {
                return self.alloc_arg(ArgNode {
                    label: Some(label),
                    value: None,
                    span: start_span,
                });
            }
            let val = self.parse_expr(0, false)?;
            let end_span = self.prev_span(start_span);
            let span = start_span.merge(end_span).unwrap_or(start_span);
            return self.alloc_arg(ArgNode {
                label: Some(label),
                value: Some(val.id),
                span,
            });
        }
        let val = self.parse_expr(0, false)?;
        let end_span = self.prev_span(val.start_span);
        let span = val.start_span.merge(end_span).unwrap_or(val.start_span);
        self.alloc_arg(ArgNode {
            label: None,
            value: Some(val.id),
            span,
        })
    }

    /// Consumes `<ident|string|NULL> =` when present at the start of a named argument slot.
    ///
    /// # Returns
    /// `Some(ArgLabel)` if a tag followed immediately by `=` was consumed, otherwise `None`.
    fn try_consume_arg_label(&mut self) -> Option<ArgLabel> {
        if self.peek_nth_kind(1) != TokenKind::Eq {
            return None;
        }
        let cur = self.peek_kind();
        let label = if let TokenKind::Ident { sym, backticked } = cur {
            ArgLabel::Ident { sym, backticked }
        } else if let TokenKind::String(sym) = cur {
            ArgLabel::String(sym)
        } else if cur == TokenKind::Null {
            ArgLabel::Null
        } else if cur == TokenKind::Ellipsis {
            ArgLabel::Ellipsis
        } else if let TokenKind::DotDotN(n) = cur {
            ArgLabel::DotDotN(n)
        } else {
            return None;
        };
        let _ = self.bump();
        let _ = self.bump();
        Some(label)
    }
}

/// Maps binary operator [`TokenKind`] variants to [`BinaryOp`].
///
/// # Arguments
/// * `kind` - Candidate [`TokenKind`].
///
/// # Returns
/// `Some(BinaryOp)` for binary infix tokens, `None` otherwise.
#[must_use]
const fn token_to_binary_op(kind: TokenKind) -> Option<BinaryOp> {
    match kind {
        TokenKind::Caret => Some(BinaryOp::Pow),
        TokenKind::Colon => Some(BinaryOp::Seq),
        TokenKind::SpecialInfix(sym) => Some(BinaryOp::Special(sym)),
        TokenKind::Star => Some(BinaryOp::Mul),
        TokenKind::Slash => Some(BinaryOp::Div),
        TokenKind::Plus => Some(BinaryOp::Add),
        TokenKind::Minus => Some(BinaryOp::Sub),
        TokenKind::Lt => Some(BinaryOp::Lt),
        TokenKind::Le => Some(BinaryOp::Le),
        TokenKind::Gt => Some(BinaryOp::Gt),
        TokenKind::Ge => Some(BinaryOp::Ge),
        TokenKind::EqEq => Some(BinaryOp::EqEq),
        TokenKind::BangEq => Some(BinaryOp::Ne),
        TokenKind::And => Some(BinaryOp::BitAnd),
        TokenKind::And2 => Some(BinaryOp::LogicAnd),
        TokenKind::Or => Some(BinaryOp::BitOr),
        TokenKind::Or2 => Some(BinaryOp::LogicOr),
        TokenKind::Tilde => Some(BinaryOp::Formula),
        TokenKind::Question => Some(BinaryOp::Help),
        TokenKind::Keyword(_)
        | TokenKind::Null
        | TokenKind::Logical(_)
        | TokenKind::Integer(_)
        | TokenKind::Double(_)
        | TokenKind::ComplexImag(_)
        | TokenKind::NaComplex
        | TokenKind::NaCharacter
        | TokenKind::String(_)
        | TokenKind::Ident { .. }
        | TokenKind::Ellipsis
        | TokenKind::DotDotN(_)
        | TokenKind::Placeholder
        | TokenKind::LParen
        | TokenKind::RParen
        | TokenKind::LBracket
        | TokenKind::RBracket
        | TokenKind::LDoubleBracket
        | TokenKind::RDoubleBracket
        | TokenKind::LBrace
        | TokenKind::RBrace
        | TokenKind::Comma
        | TokenKind::Semicolon
        | TokenKind::Newline
        | TokenKind::DoubleColon
        | TokenKind::TripleColon
        | TokenKind::Dollar
        | TokenKind::At
        | TokenKind::Backslash
        | TokenKind::Bang
        | TokenKind::Eq
        | TokenKind::Pipe
        | TokenKind::LeftAssign
        | TokenKind::SuperLeftAssign
        | TokenKind::RightAssign
        | TokenKind::SuperRightAssign
        | TokenKind::Eof => None,
    }
}
