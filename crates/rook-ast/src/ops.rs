// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.x operators, precedence tiers, and associativity rules (`rook-ast::ops`).
//!
//! Encodes R's exact 18 operator precedence tiers (`1` = lowest `?` through `18` = highest
//! `::` / `:::`) shared identically by `rook-parser` and `rook-unparser`.

use rook_core::SymbolId;
use rook_source::SymbolInterner;

/// Operator associativity discipline within a precedence tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Associativity {
    /// Left-associative (`a - b - c == (a - b) - c`).
    Left,
    /// Right-associative (`2 ^ 3 ^ 2 == 2 ^ (3 ^ 2)`, `a <- b <- 1`).
    Right,
    /// Non-associative (`1 < 2 < 3` is a syntax error in R).
    NonAssoc,
}

/// Prefix unary operators in R (`+x`, `-x`, `!x`, `~x`, `?x`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// Unary `+` (tier `14`).
    Plus,
    /// Unary `-` (tier `14`).
    Minus,
    /// Logical negation `!` (tier `8`).
    Not,
    /// One-sided formula `~` (tier `5`).
    Formula,
    /// Prefix help inquiry `?` (tier `1`).
    Help,
}

impl UnaryOp {
    /// Returns the canonical R operator spelling.
    ///
    /// # Returns
    /// Static operator symbol slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plus => "+",
            Self::Minus => "-",
            Self::Not => "!",
            Self::Formula => "~",
            Self::Help => "?",
        }
    }

    /// Returns R's 1..=18 precedence tier for this prefix operator.
    ///
    /// # Returns
    /// Precedence tier (`14`, `8`, `5`, or `1`).
    #[must_use]
    pub const fn tier(self) -> u8 {
        match self {
            Self::Plus | Self::Minus => 14,
            Self::Not => 8,
            Self::Formula => 5,
            Self::Help => 1,
        }
    }
}

/// Binary infix operators in R (excluding assignments, pipes, and member/namespace extractors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// Exponentiation `^` or `**` (tier `15`, right-associative).
    Pow,
    /// Sequence generation `:` (tier `13`, left-associative).
    Seq,
    /// `%...%` special infix operator (`%%`, `%/%`, `%*%`, `%in%`, etc.; tier `12`, left-associative).
    Special(
        /// Interned `%...%` operator symbol.
        SymbolId,
    ),
    /// Multiplication `*` (tier `11`, left-associative).
    Mul,
    /// Division `/` (tier `11`, left-associative).
    Div,
    /// Addition `+` (tier `10`, left-associative).
    Add,
    /// Subtraction `-` (tier `10`, left-associative).
    Sub,
    /// Strictly less `<` (tier `9`, non-associative).
    Lt,
    /// Less or equal `<=` (tier `9`, non-associative).
    Le,
    /// Strictly greater `>` (tier `9`, non-associative).
    Gt,
    /// Greater or equal `>=` (tier `9`, non-associative).
    Ge,
    /// Elementwise equality `==` (tier `9`, non-associative).
    EqEq,
    /// Elementwise inequality `!=` (tier `9`, non-associative).
    Ne,
    /// Elementwise logical/raw `AND` `&` (tier `7`, left-associative).
    BitAnd,
    /// Scalar short-circuit `AND` `&&` (tier `7`, left-associative).
    LogicAnd,
    /// Elementwise logical/raw `OR` `|` (tier `6`, left-associative).
    BitOr,
    /// Scalar short-circuit `OR` `||` (tier `6`, left-associative).
    LogicOr,
    /// Two-sided formula `y ~ x` (tier `5`, left-associative).
    Formula,
    /// Binary topic help `type ? topic` (tier `1`, left-associative).
    Help,
}

impl BinaryOp {
    /// Returns R's 1..=18 precedence tier for this binary operator.
    ///
    /// # Returns
    /// Precedence tier in `1..=15`.
    #[must_use]
    pub const fn tier(self) -> u8 {
        match self {
            Self::Pow => 15,
            Self::Seq => 13,
            Self::Special(_) => 12,
            Self::Mul | Self::Div => 11,
            Self::Add | Self::Sub => 10,
            Self::Lt | Self::Le | Self::Gt | Self::Ge | Self::EqEq | Self::Ne => 9,
            Self::BitAnd | Self::LogicAnd => 7,
            Self::BitOr | Self::LogicOr => 6,
            Self::Formula => 5,
            Self::Help => 1,
        }
    }

    /// Returns the [`Associativity`] of this binary operator in R.
    ///
    /// # Returns
    /// [`Associativity::Right`] for `Pow`, [`Associativity::NonAssoc`] for relational operators,
    /// and [`Associativity::Left`] for all others.
    #[must_use]
    pub const fn associativity(self) -> Associativity {
        match self {
            Self::Pow => Associativity::Right,
            Self::Lt | Self::Le | Self::Gt | Self::Ge | Self::EqEq | Self::Ne => {
                Associativity::NonAssoc
            }
            Self::Seq
            | Self::Special(_)
            | Self::Mul
            | Self::Div
            | Self::Add
            | Self::Sub
            | Self::BitAnd
            | Self::LogicAnd
            | Self::BitOr
            | Self::LogicOr
            | Self::Formula
            | Self::Help => Associativity::Left,
        }
    }

    /// Formats the canonical spelling of this binary operator using `interner` for `%...%`.
    ///
    /// # Arguments
    /// * `interner` - [`SymbolInterner`] resolving [`BinaryOp::Special`].
    ///
    /// # Returns
    /// Operator spelling slice (`"^"`, `"+"`, `"%in%"`, etc.).
    #[must_use]
    pub fn as_str(self, interner: &SymbolInterner) -> &str {
        match self {
            Self::Pow => "^",
            Self::Seq => ":",
            Self::Special(sym) => interner.resolve(sym).unwrap_or("%%"),
            Self::Mul => "*",
            Self::Div => "/",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::EqEq => "==",
            Self::Ne => "!=",
            Self::BitAnd => "&",
            Self::LogicAnd => "&&",
            Self::BitOr => "|",
            Self::LogicOr => "||",
            Self::Formula => "~",
            Self::Help => "?",
        }
    }
}

/// R assignment operator flavor (`<-`, `:=`, `<<-`, `=`, `->`, `->>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssignOp {
    /// Local leftward assignment `<-` (tier `3`, right-associative).
    Left,
    /// Colon-equals leftward assignment `:=` (tier `3`, right-associative).
    ColonEq,
    /// Enclosing-environment leftward super-assignment `<<-` (tier `3`, right-associative).
    SuperLeft,
    /// Low-precedence leftward assignment `=` (tier `2`, right-associative).
    Eq,
    /// Local rightward assignment `->` (tier `4`, left-associative).
    Right,
    /// Enclosing-environment rightward super-assignment `->>` (tier `4`, left-associative).
    SuperRight,
}

impl AssignOp {
    /// Returns R's 1..=18 precedence tier (`4` for `->`/`->>`, `3` for `<-`/`:=`/`<<-`, `2` for `=`).
    ///
    /// # Returns
    /// Precedence tier in `2..=4`.
    #[must_use]
    pub const fn tier(self) -> u8 {
        match self {
            Self::Right | Self::SuperRight => 4,
            Self::Left | Self::ColonEq | Self::SuperLeft => 3,
            Self::Eq => 2,
        }
    }

    /// Returns [`Associativity::Left`] for `->`/`->>` and [`Associativity::Right`] for `<-`/`:=`/`<<-`/`=`.
    ///
    /// # Returns
    /// [`Associativity`] of this assignment operator.
    #[must_use]
    pub const fn associativity(self) -> Associativity {
        match self {
            Self::Right | Self::SuperRight => Associativity::Left,
            Self::Left | Self::ColonEq | Self::SuperLeft | Self::Eq => Associativity::Right,
        }
    }

    /// Returns `true` when the assignment target appears on the right-hand side (`->` or `->>`).
    ///
    /// # Returns
    /// `true` for `Right` / `SuperRight`, `false` for `Left` / `ColonEq` / `SuperLeft` / `Eq`.
    #[must_use]
    pub const fn is_rightward(self) -> bool {
        matches!(self, Self::Right | Self::SuperRight)
    }

    /// Returns `true` when this operator performs enclosing-frame super-assignment (`<<-` or `->>`).
    ///
    /// # Returns
    /// `true` for `SuperLeft` / `SuperRight`, otherwise `false`.
    #[must_use]
    pub const fn is_super(self) -> bool {
        matches!(self, Self::SuperLeft | Self::SuperRight)
    }

    /// Returns the canonical R operator spelling.
    ///
    /// # Returns
    /// Static operator symbol slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "<-",
            Self::ColonEq => ":=",
            Self::SuperLeft => "<<-",
            Self::Eq => "=",
            Self::Right => "->",
            Self::SuperRight => "->>",
        }
    }
}

/// Member extraction operator flavor (`$` vs `@`, tier `17`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemberKind {
    /// `$` list/pairlist/environment member extraction.
    Dollar,
    /// `@` S4 formal slot extraction.
    Slot,
}

impl MemberKind {
    /// Returns `"$"` or `"@"`.
    ///
    /// # Returns
    /// Static operator symbol slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dollar => "$",
            Self::Slot => "@",
        }
    }
}

/// Bracket subsetting flavor (`[...]` vs `[[...]]`, tier `16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubsetKind {
    /// Single-bracket slice/subset `x[i, j]`.
    Single,
    /// Double-bracket element extraction `x[[i]]`.
    Double,
}

/// Syntactic introducer used for a closure/function literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LambdaFlavor {
    /// Classic `function(...) body` keyword syntax.
    FunctionKeyword,
    /// R 4.1+ `\(...) body` shorthand syntax.
    Shorthand,
}
