// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Contiguous arena-indexed AST nodes (`AstArena`, `AstModule`, `ExprNode`, `StmtNode`).
//!
//! Avoids recursive heap `Box<Expr>` allocations by storing every expression, statement,
//! formal parameter, and call/subset argument slot in flat typed arenas indexed by
//! [`rook_core::ExprId`], [`rook_core::StmtId`], [`rook_core::ParamId`], and [`rook_core::ArgId`].

use crate::ops::{AssignOp, BinaryOp, LambdaFlavor, MemberKind, SubsetKind, UnaryOp};
use rook_core::{
    ArgId, ExprId, FileId, ParamId, RDouble, RInteger, RLogical, Span, StmtId, SymbolId,
};
use rook_error::{RookError, RookResult};
use rook_lexer::Token;

/// Field or exported symbol selector on the right-hand side of `$`, `@`, `::`, or `:::`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemberField {
    /// Syntactic or backticked identifier (`obj$field` or `` obj$`a+b` ``).
    Ident {
        /// Interned field symbol.
        sym: SymbolId,
        /// Whether backticks enclosed the field name in source.
        backticked: bool,
    },
    /// String-quoted selector (`obj$"field"` or `base::"+"`).
    String(
        /// Interned string symbol.
        SymbolId,
    ),
    /// Unquoted `...` selector (`obj$...` or `pkg::...`).
    Ellipsis,
    /// Unquoted `..N` positional dots selector (`obj$..1` or `pkg::..1`).
    DotDotN(
        /// Positive 1-based positional dots index.
        u32,
    ),
}

/// Formal parameter or `for`-loop variable specification (`x`, `...`, or `..N`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamName {
    /// Named identifier (`x` or `` `x` ``).
    Named {
        /// Interned parameter name.
        sym: SymbolId,
        /// Whether the parameter name was backtick-quoted.
        backticked: bool,
    },
    /// Variadic `...` symbol.
    Ellipsis,
    /// Positional dots `..N` symbol (`..1`, `..2`, ...).
    DotDotN(
        /// Positive 1-based positional dots index.
        u32,
    ),
}

/// Arena node for a single formal parameter in a function definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParamNode {
    /// Parameter name, `...`, or `..N`.
    pub name: ParamName,
    /// Optional default value expression (`None` when parameter has no `= expr`).
    pub default: Option<ExprId>,
    /// Source span covering the parameter declaration.
    pub span: Span,
}

/// Tag label on a named call/subset argument (`f(a = 1, "b" = 2, NULL = 3, ... = 4)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArgLabel {
    /// Unquoted or backticked identifier tag (`a = ...` or `` `a+b` = ... ``).
    Ident {
        /// Interned tag symbol.
        sym: SymbolId,
        /// Whether backticks were used.
        backticked: bool,
    },
    /// String literal tag (`"a" = ...`).
    String(
        /// Interned string tag symbol.
        SymbolId,
    ),
    /// `NULL = ...` tag (permitted in R `switch` arms).
    Null,
    /// `... = ...` tag.
    Ellipsis,
    /// `..N = ...` tag.
    DotDotN(
        /// Positive 1-based positional dots index.
        u32,
    ),
}

/// Arena node for a call-site or bracket-subset argument slot (supporting missing slots `f(1, , 3)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArgNode {
    /// Optional argument tag (`Some` when `tag = ...` is present).
    pub label: Option<ArgLabel>,
    /// Optional value expression (`None` for empty/missing argument slots like `x[1, ]` or `f(a = )`).
    pub value: Option<ExprId>,
    /// Source span of the slot (point span at `,` or closing delimiter when completely empty).
    pub span: Span,
}

/// Strongly-typed R 4.x expression variants stored inside [`AstArena`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    /// `NULL` literal.
    Null,
    /// Three-valued logical literal (`TRUE`, `FALSE`, `NA`).
    Logical(
        /// [`RLogical`] constant.
        RLogical,
    ),
    /// 32-bit integer literal (`42L`, `NA_integer_`).
    Integer(
        /// [`RInteger`] constant.
        RInteger,
    ),
    /// IEEE-754 double literal (`1.5`, `Inf`, `NaN`, `NA_real_`).
    Double(
        /// [`RDouble`] constant.
        RDouble,
    ),
    /// Pure imaginary literal (`3i`).
    ComplexImag(
        /// Imaginary magnitude [`RDouble`].
        RDouble,
    ),
    /// `NA_complex_` sentinel.
    NaComplex,
    /// `NA_character_` sentinel.
    NaCharacter,
    /// Character string literal (`"..."` or `r"(...)"`).
    String(
        /// Interned decoded string symbol.
        SymbolId,
    ),
    /// Variable/symbol reference (`foo` or `` `a + b` ``).
    Ident {
        /// Interned symbol identifier.
        sym: SymbolId,
        /// Whether originally backtick-quoted.
        backticked: bool,
    },
    /// Variadic `...` expression.
    Ellipsis,
    /// Positional variadic `..1`, `..2`, ... reference.
    DotDotN(
        /// One-based variadic index.
        u32,
    ),
    /// R 4.1+ `_` pipe placeholder inside a pipe RHS named argument.
    Placeholder,
    /// Prefix unary operation (`+x`, `-x`, `!x`, `~x`, `?x`).
    Unary {
        /// Prefix operator.
        op: UnaryOp,
        /// Operand expression handle.
        operand: ExprId,
    },
    /// Binary infix operation (`x + y`, `2 ^ 3`, `a %in% b`, `y ~ x`).
    Binary {
        /// Infix operator.
        op: BinaryOp,
        /// Left-hand operand handle.
        lhs: ExprId,
        /// Right-hand operand handle.
        rhs: ExprId,
    },
    /// R 4.1+ native forward pipe (`lhs |> rhs_call`).
    Pipe {
        /// Piped left-hand value expression.
        lhs: ExprId,
        /// Validated right-hand [`ExprKind::Call`] expression.
        rhs: ExprId,
    },
    /// Assignment or complex replacement expression (`<-`, `<<-`, `=`, `->`, `->>`).
    Assign {
        /// Assignment operator flavor.
        op: AssignOp,
        /// Left syntactic operand (`target` for `<-`/`<<-`/`=`; `value` for `->`/`->>`).
        lhs: ExprId,
        /// Right syntactic operand (`value` for `<-`/`<<-`/`=`; `target` for `->`/`->>`).
        rhs: ExprId,
    },
    /// Namespace member lookup (`pkg::sym`, `"pkg"::sym`, or `pkg:::sym`, tier `18`).
    Namespace {
        /// Package identifier or string selector.
        pkg: MemberField,
        /// `true` for `:::`, `false` for `::`.
        internal: bool,
        /// Exported or internal member selector.
        member: MemberField,
    },
    /// `$` or `@` member/slot extraction (`base$field`, `base@slot`, tier `17`).
    Member {
        /// Receiver object expression.
        base: ExprId,
        /// `$` vs `@` flavor.
        kind: MemberKind,
        /// Member or slot name.
        field: MemberField,
    },
    /// Function/callable invocation (`callee(arg1, name = arg2)`).
    Call {
        /// Callable expression (`f`, `pkg::f`, `(g)(x)`, `"names<-"`).
        callee: ExprId,
        /// Ordered call-site argument slot handles.
        args: Vec<ArgId>,
    },
    /// Single- or double-bracket subsetting (`base[i, j]` or `base[[k]]`).
    Subset {
        /// Indexed receiver expression.
        base: ExprId,
        /// `[` vs `[[` flavor.
        kind: SubsetKind,
        /// Ordered subscript argument slot handles (preserving empty dims `m[1, ]`).
        args: Vec<ArgId>,
    },
    /// Closure definition (`function(x, y = 1) body` or `\(x) body`).
    Lambda {
        /// `function` keyword vs backslash shorthand flavor.
        flavor: LambdaFlavor,
        /// Formal parameter handles.
        params: Vec<ParamId>,
        /// Body expression handle.
        body: ExprId,
    },
    /// Braced compound expression `{ stmt1; stmt2 }`.
    Block {
        /// Ordered statement handles inside `{ ... }`.
        stmts: Vec<StmtId>,
    },
    /// Conditional `if (cond) then_branch [else else_branch]`.
    If {
        /// Condition expression handle.
        cond: ExprId,
        /// Consequent expression handle.
        then_branch: ExprId,
        /// Optional `else` expression handle.
        else_branch: Option<ExprId>,
    },
    /// `while (cond) body` loop expression.
    While {
        /// Loop condition handle.
        cond: ExprId,
        /// Loop body handle.
        body: ExprId,
    },
    /// `repeat body` unconditional loop expression.
    Repeat {
        /// Loop body handle.
        body: ExprId,
    },
    /// `for (var in iter) body` sequence iteration expression.
    For {
        /// Loop variable (`Ident`, `...`, or `..N`).
        var: ParamName,
        /// Sequence expression handle evaluated once at loop entry.
        iter: ExprId,
        /// Loop body expression handle.
        body: ExprId,
    },
    /// `break` loop exit expression.
    Break,
    /// `next` loop step-continuation expression.
    Next,
}

/// Arena-allocated expression node pairing [`ExprKind`], byte [`Span`], and token-stream trivia bounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprNode {
    /// Expression construct and child handles.
    pub kind: ExprKind,
    /// Exact source byte interval `[start, end)`.
    pub span: Span,
    /// Zero-based index of the first token covered by this expression in [`AstModule::tokens`].
    pub first_token: u32,
    /// Zero-based inclusive index of the last token covered by this expression in [`AstModule::tokens`].
    pub last_token: u32,
}

/// Arena-allocated top-level or block statement wrapping an [`ExprId`] and its [`Span`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StmtNode {
    /// Root expression handle of the statement.
    pub expr: ExprId,
    /// Source byte span of the statement.
    pub span: Span,
}

/// Contiguous typed AST storage arena owning all expressions, statements, parameters, and arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AstArena {
    /// Contiguous expression table (`ExprId(n)` -> `exprs[n - 1]`).
    exprs: Vec<ExprNode>,
    /// Contiguous statement table (`StmtId(n)` -> `stmts[n - 1]`).
    stmts: Vec<StmtNode>,
    /// Contiguous parameter table (`ParamId(n)` -> `params[n - 1]`).
    params: Vec<ParamNode>,
    /// Contiguous call/subset argument table (`ArgId(n)` -> `args[n - 1]`).
    args: Vec<ArgNode>,
    /// Configurable per-table node limit (`u32::MAX - 1` by default).
    max_nodes: usize,
}

impl AstArena {
    /// Creates a new empty [`AstArena`] allowing up to `u32::MAX - 1` nodes per table.
    ///
    /// # Returns
    /// Empty [`AstArena`].
    #[must_use]
    pub fn new() -> Self {
        let cap = usize::try_from(u32::MAX.saturating_sub(1)).unwrap_or(usize::MAX);
        Self::with_max_nodes(cap)
    }

    /// Creates an empty [`AstArena`] enforcing `max_nodes` per table (useful for bounded tests).
    ///
    /// # Arguments
    /// * `max_nodes` - Maximum nodes permitted in each arena vector.
    ///
    /// # Returns
    /// Empty [`AstArena`] with capacity guard `max_nodes`.
    #[must_use]
    pub const fn with_max_nodes(max_nodes: usize) -> Self {
        Self {
            exprs: Vec::new(),
            stmts: Vec::new(),
            params: Vec::new(),
            args: Vec::new(),
            max_nodes,
        }
    }

    /// Returns the number of allocated [`ExprNode`]s.
    ///
    /// # Returns
    /// Expression count.
    #[must_use]
    pub const fn expr_count(&self) -> usize {
        self.exprs.len()
    }

    /// Returns the number of allocated [`StmtNode`]s.
    ///
    /// # Returns
    /// Statement count.
    #[must_use]
    pub const fn stmt_count(&self) -> usize {
        self.stmts.len()
    }

    /// Allocates an [`ExprNode`] in the arena and returns its [`ExprId`].
    ///
    /// # Arguments
    /// * `node` - Expression node to store.
    ///
    /// # Returns
    /// Newly assigned 1-based [`ExprId`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `max_nodes` capacity is exceeded.
    pub fn alloc_expr(&mut self, node: ExprNode) -> RookResult<ExprId> {
        let idx = self.exprs.len();
        if idx >= self.max_nodes {
            return Err(RookError::Ir {
                stage: "AST",
                message: "expression arena capacity exceeded".to_owned(),
                span: Some(node.span),
            });
        }
        let id = ExprId::from_zero_index(idx).unwrap_or(ExprId::MIN);
        self.exprs.push(node);
        Ok(id)
    }

    /// Allocates a [`StmtNode`] in the arena and returns its [`StmtId`].
    ///
    /// # Arguments
    /// * `node` - Statement node to store.
    ///
    /// # Returns
    /// Newly assigned 1-based [`StmtId`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `max_nodes` capacity is exceeded.
    pub fn alloc_stmt(&mut self, node: StmtNode) -> RookResult<StmtId> {
        let idx = self.stmts.len();
        if idx >= self.max_nodes {
            return Err(RookError::Ir {
                stage: "AST",
                message: "statement arena capacity exceeded".to_owned(),
                span: Some(node.span),
            });
        }
        let id = StmtId::from_zero_index(idx).unwrap_or(StmtId::MIN);
        self.stmts.push(node);
        Ok(id)
    }

    /// Allocates a [`ParamNode`] in the arena and returns its [`ParamId`].
    ///
    /// # Arguments
    /// * `node` - Formal parameter node to store.
    ///
    /// # Returns
    /// Newly assigned 1-based [`ParamId`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `max_nodes` capacity is exceeded.
    pub fn alloc_param(&mut self, node: ParamNode) -> RookResult<ParamId> {
        let idx = self.params.len();
        if idx >= self.max_nodes {
            return Err(RookError::Ir {
                stage: "AST",
                message: "parameter arena capacity exceeded".to_owned(),
                span: Some(node.span),
            });
        }
        let id = ParamId::from_zero_index(idx).unwrap_or(ParamId::MIN);
        self.params.push(node);
        Ok(id)
    }

    /// Allocates an [`ArgNode`] in the arena and returns its [`ArgId`].
    ///
    /// # Arguments
    /// * `node` - Argument slot node to store.
    ///
    /// # Returns
    /// Newly assigned 1-based [`ArgId`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `max_nodes` capacity is exceeded.
    pub fn alloc_arg(&mut self, node: ArgNode) -> RookResult<ArgId> {
        let idx = self.args.len();
        if idx >= self.max_nodes {
            return Err(RookError::Ir {
                stage: "AST",
                message: "argument arena capacity exceeded".to_owned(),
                span: Some(node.span),
            });
        }
        let id = ArgId::from_zero_index(idx).unwrap_or(ArgId::MIN);
        self.args.push(node);
        Ok(id)
    }

    /// Looks up an [`ExprNode`] by its [`ExprId`].
    ///
    /// # Arguments
    /// * `id` - 1-based expression identifier.
    ///
    /// # Returns
    /// Shared reference to [`ExprNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds for this arena.
    pub fn expr(&self, id: ExprId) -> RookResult<&ExprNode> {
        self.exprs
            .get(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "AST",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Returns the contiguous slice of all allocated [`ExprNode`]s in 0-based allocation order.
    ///
    /// # Returns
    /// Shared slice of [`ExprNode`] entries.
    #[must_use]
    pub fn expr_slice(&self) -> &[ExprNode] {
        &self.exprs
    }

    /// Updates `span`, `first_token`, and `last_token` on `id` to include outer grouping parentheses.
    ///
    /// # Arguments
    /// * `id` - Target [`ExprId`] to widen.
    /// * `span` - Enclosing byte [`Span`].
    /// * `first_token` - Opening parenthesis token index.
    /// * `last_token` - Closing parenthesis token index.
    ///
    /// # Returns
    /// `Ok(())` when `id` exists in this arena.
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn widen_expr_bounds(
        &mut self,
        id: ExprId,
        span: Span,
        first_token: u32,
        last_token: u32,
    ) -> RookResult<()> {
        let node = self
            .exprs
            .get_mut(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "AST",
                message: format!("invalid {id}"),
                span: None,
            })?;
        node.span = span;
        node.first_token = first_token;
        node.last_token = last_token;
        Ok(())
    }

    /// Looks up a [`StmtNode`] by its [`StmtId`].
    ///
    /// # Arguments
    /// * `id` - 1-based statement identifier.
    ///
    /// # Returns
    /// Shared reference to [`StmtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds for this arena.
    pub fn stmt(&self, id: StmtId) -> RookResult<&StmtNode> {
        self.stmts
            .get(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "AST",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Looks up a [`ParamNode`] by its [`ParamId`].
    ///
    /// # Arguments
    /// * `id` - 1-based parameter identifier.
    ///
    /// # Returns
    /// Shared reference to [`ParamNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds for this arena.
    pub fn param(&self, id: ParamId) -> RookResult<&ParamNode> {
        self.params
            .get(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "AST",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Looks up an [`ArgNode`] by its [`ArgId`].
    ///
    /// # Arguments
    /// * `id` - 1-based argument identifier.
    ///
    /// # Returns
    /// Shared reference to [`ArgNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds for this arena.
    pub fn arg(&self, id: ArgId) -> RookResult<&ArgNode> {
        self.args.get(id.zero_index()).ok_or_else(|| RookError::Ir {
            stage: "AST",
            message: format!("invalid {id}"),
            span: None,
        })
    }
}

/// Complete parsed R source unit pairing its [`AstArena`], top-level [`StmtId`]s, and lossless [`Token`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AstModule {
    /// Source file identifier.
    pub file: FileId,
    /// Arena owning all AST nodes in this module.
    pub arena: AstArena,
    /// Top-level statements in source order.
    pub top_stmts: Vec<StmtId>,
    /// Lossless token stream (including leading/trailing trivia and `Eof`) for exact round-tripping.
    pub tokens: Vec<Token>,
}
