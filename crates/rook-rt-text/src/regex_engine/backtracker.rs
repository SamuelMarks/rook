// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room bounded backtracking NFA parser and execution engine (`\1`..`\9`, lookarounds).

use super::{
    BtNode, BuiltinCharClass, MAX_BACKTRACK_STEPS, RegexEngineMode, RepeatSpec, chars_eq_case,
};
use rook_error::{RookError, RookResult};

/// Recursive-descent parser state for compiling `BacktrackingRegex`.
pub(super) struct BtParser<'a> {
    /// Pattern characters.
    chars: Vec<char>,
    /// Current cursor in `chars`.
    pos: usize,
    /// Source pattern slice for diagnostics.
    raw: &'a str,
    /// Active engine mode (`PosixExtended` or `PerlCompatible`).
    mode: RegexEngineMode,
    /// Next 1-based capture group index to assign.
    next_group: usize,
}

impl<'a> BtParser<'a> {
    /// Constructs a [`BtParser`] over `raw`.
    ///
    /// # Arguments
    /// * `raw` - Raw pattern string.
    /// * `mode` - Engine mode.
    ///
    /// # Returns
    /// Initialized [`BtParser`].
    pub(super) fn new(raw: &'a str, mode: RegexEngineMode) -> Self {
        Self {
            chars: raw.chars().collect(),
            pos: 0,
            raw,
            mode,
            next_group: 1,
        }
    }

    /// Creates a [`RookError::RegexPatternInvalid`] diagnostic for the active pattern.
    ///
    /// # Arguments
    /// * `reason` - Human-readable syntax error explanation.
    ///
    /// # Returns
    /// [`RookError::RegexPatternInvalid`].
    fn err(&self, reason: impl Into<String>) -> RookError {
        RookError::RegexPatternInvalid {
            engine: self.mode.engine_label(),
            pattern: self.raw.to_owned(),
            reason: reason.into(),
        }
    }

    /// Peeks the current character without advancing.
    ///
    /// # Returns
    /// `Some(char)` or `None` at end of pattern.
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    /// Consumes and returns the current character.
    ///
    /// # Returns
    /// `Some(char)` or `None` at end of pattern.
    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos = self.pos.saturating_add(1);
        Some(ch)
    }

    /// Parses an alternation `seq ('|' seq)*` up to EOF or `')'` (depending on `in_group`).
    ///
    /// # Arguments
    /// * `in_group` - `true` when parsing inside `(...)`.
    ///
    /// # Returns
    /// Parsed `Vec<BtNode>`.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on unmatched parentheses or malformed atoms.
    pub(super) fn parse_alt(&mut self, in_group: bool) -> RookResult<Vec<BtNode>> {
        let mut branches: Vec<Vec<BtNode>> = vec![self.parse_seq(in_group)?];
        while self.peek() == Some('|') {
            let _ = self.bump();
            branches.push(self.parse_seq(in_group)?);
        }
        if branches.len() == 1 {
            Ok(branches.into_iter().next().unwrap_or_default())
        } else {
            Ok(vec![BtNode::Alt(branches)])
        }
    }

    /// Parses a concatenation sequence up to `'|'`, `')'`, or EOF.
    ///
    /// # Arguments
    /// * `in_group` - `true` when `')'` terminates this sequence; `false` when `')'` is unmatched.
    ///
    /// # Returns
    /// Sequence of [`BtNode`]s.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on dangling quantifiers or unmatched `')'`.
    fn parse_seq(&mut self, in_group: bool) -> RookResult<Vec<BtNode>> {
        let mut seq = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' {
                break;
            }
            if ch == ')' {
                if in_group {
                    break;
                }
                return Err(self.err("unmatched closing parenthesis ')'"));
            }
            let _ = self.bump();
            let atom = self.parse_atom(ch)?;
            seq.push(self.parse_quantifier(atom)?);
        }
        Ok(seq)
    }

    /// Parses a single primary atom starting with `ch`.
    ///
    /// # Arguments
    /// * `ch` - Already-consumed leading character of the atom.
    ///
    /// # Returns
    /// Parsed [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on invalid syntax.
    fn parse_atom(&mut self, ch: char) -> RookResult<BtNode> {
        match ch {
            '^' => Ok(BtNode::AnchorStart),
            '$' => Ok(BtNode::AnchorEnd),
            '.' => Ok(BtNode::AnyDot),
            '*' | '+' | '?' => Err(self.err("quantifier follows nothing")),
            '[' => self.parse_bracket_class(),
            '(' => self.parse_group(),
            '\\' => self.parse_escape(),
            other => Ok(BtNode::Literal(other)),
        }
    }

    /// Parses a parenthesized sub-expression up to its closing `')'`.
    ///
    /// # Arguments
    /// * `err_msg` - Diagnostic message if closing `')'` is absent.
    ///
    /// # Returns
    /// Inner [`BtNode`] sequence.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on syntax error or missing `')'`.
    fn parse_closed_seq(&mut self, err_msg: &'static str) -> RookResult<Vec<BtNode>> {
        let sub = self.parse_alt(true)?;
        if self.bump() != Some(')') {
            return Err(self.err(err_msg));
        }
        Ok(sub)
    }

    /// Parses a `(?...` group extension after `'('` and `'?'` have been consumed.
    ///
    /// # Returns
    /// Non-capturing, named-capturing, or lookaround [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on unclosed groups or unsupported headers.
    fn parse_quest_group(&mut self) -> RookResult<BtNode> {
        match self.bump() {
            Some(':') => Ok(BtNode::Group {
                slot_1based: None,
                sub: self.parse_closed_seq("unclosed non-capturing group")?,
            }),
            Some('=' | '!') => {
                let prev_idx = self.pos.saturating_sub(1);
                let positive = self.chars.get(prev_idx).copied() == Some('=');
                Ok(BtNode::Lookaround {
                    positive,
                    ahead: true,
                    sub: self.parse_closed_seq("unclosed lookahead assertion")?,
                })
            }
            Some('<') => {
                if matches!(self.peek(), Some('=' | '!')) {
                    let positive = self.bump() == Some('=');
                    return Ok(BtNode::Lookaround {
                        positive,
                        ahead: false,
                        sub: self.parse_closed_seq("unclosed lookbehind assertion")?,
                    });
                }
                self.skip_validated_group_name();
                let slot = self.next_group;
                self.next_group = self.next_group.saturating_add(1);
                Ok(BtNode::Group {
                    slot_1based: Some(slot),
                    sub: self.parse_closed_seq("unclosed named capture group")?,
                })
            }
            Some('P') if self.peek() == Some('<') => {
                let _ = self.bump();
                self.skip_validated_group_name();
                let slot = self.next_group;
                self.next_group = self.next_group.saturating_add(1);
                Ok(BtNode::Group {
                    slot_1based: Some(slot),
                    sub: self.parse_closed_seq("unclosed (?P<name>...) capture group")?,
                })
            }
            _ => Err(self.err("unrecognized '(?...' extension")),
        }
    }

    /// Parses a `(...)`, `(?:...)`, `(?<name>...)`, `(?P<name>...)`, or lookaround group after `'('`.
    ///
    /// # Returns
    /// Group or lookaround [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on unclosed groups or unsupported headers.
    fn parse_group(&mut self) -> RookResult<BtNode> {
        if self.peek() == Some('?') {
            let _ = self.bump();
            return self.parse_quest_group();
        }
        let slot = self.next_group;
        self.next_group = self.next_group.saturating_add(1);
        Ok(BtNode::Group {
            slot_1based: Some(slot),
            sub: self.parse_closed_seq("unclosed '(' capture group")?,
        })
    }

    /// Advances past `<name>>` already validated during pattern pre-scanning.
    fn skip_validated_group_name(&mut self) {
        while self.bump().is_some_and(|c| c != '>') {}
    }

    /// Parses an escape sequence after `'\\'` (backreference bounds verified during pre-scanning).
    ///
    /// # Returns
    /// Corresponding [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on trailing backslash.
    fn parse_escape(&mut self) -> RookResult<BtNode> {
        let esc = self
            .bump()
            .ok_or_else(|| self.err("trailing backslash in pattern"))?;
        match esc {
            '1'..='9' => {
                let idx =
                    usize::try_from(u32::from(esc).saturating_sub(u32::from('0'))).unwrap_or(1);
                Ok(BtNode::Backref(idx))
            }
            'b' => Ok(BtNode::WordBoundary { negated: false }),
            'B' => Ok(BtNode::WordBoundary { negated: true }),
            'd' => Ok(BtNode::shorthand_class(BuiltinCharClass::Digit)),
            'D' => Ok(BtNode::shorthand_class(BuiltinCharClass::NotDigit)),
            'w' => Ok(BtNode::shorthand_class(BuiltinCharClass::Word)),
            'W' => Ok(BtNode::shorthand_class(BuiltinCharClass::NotWord)),
            's' => Ok(BtNode::shorthand_class(BuiltinCharClass::Space)),
            'S' => Ok(BtNode::shorthand_class(BuiltinCharClass::NotSpace)),
            'n' => Ok(BtNode::Literal('\n')),
            'r' => Ok(BtNode::Literal('\r')),
            't' => Ok(BtNode::Literal('\t')),
            other => Ok(BtNode::Literal(other)),
        }
    }

    /// Parses a POSIX `[:name:]` class inside `[...]` after `'['` and `':'` are seen.
    ///
    /// # Returns
    /// Resolved [`BuiltinCharClass`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on unclosed or unknown POSIX class names.
    fn parse_posix_named_class(&mut self) -> RookResult<BuiltinCharClass> {
        let _ = self.bump();
        let mut name = String::new();
        let mut closed = false;
        while let Some(nc) = self.bump() {
            if nc == ':' && self.peek() == Some(']') {
                let _ = self.bump();
                closed = true;
                break;
            }
            name.push(nc);
        }
        if !closed {
            return Err(self.err("unclosed POSIX character class '[[:...:]'"));
        }
        BuiltinCharClass::from_posix_name(&name)
            .ok_or_else(|| self.err(format!("unknown POSIX character class '[:{name}:]'")))
    }

    /// Parses a `[...]` bracket character class after `'['`.
    ///
    /// # Returns
    /// [`BtNode::CharClass`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on unclosed `[` or reversed range `[z-a]`.
    fn parse_bracket_class(&mut self) -> RookResult<BtNode> {
        let negated = if self.peek() == Some('^') {
            let _ = self.bump();
            true
        } else {
            false
        };
        let mut ranges: Vec<(char, char)> = Vec::new();
        let mut classes: Vec<BuiltinCharClass> = Vec::new();
        let mut first = true;
        while let Some(ch) = self.bump() {
            if ch == ']' && !first {
                return Ok(BtNode::CharClass {
                    negated,
                    ranges,
                    classes,
                });
            }
            first = false;
            if ch == '[' && self.peek() == Some(':') {
                classes.push(self.parse_posix_named_class()?);
                continue;
            }
            let start_c = if ch == '\\' {
                let e = self
                    .bump()
                    .ok_or_else(|| self.err("unclosed '[' character class"))?;
                match e {
                    'd' => {
                        classes.push(BuiltinCharClass::Digit);
                        continue;
                    }
                    'w' => {
                        classes.push(BuiltinCharClass::Word);
                        continue;
                    }
                    's' => {
                        classes.push(BuiltinCharClass::Space);
                        continue;
                    }
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    lit => lit,
                }
            } else {
                ch
            };
            if self.peek() == Some('-') && self.chars.get(self.pos.saturating_add(1)) != Some(&']')
            {
                let _ = self.bump();
                let raw_end = self
                    .bump()
                    .ok_or_else(|| self.err("unclosed '[' character class"))?;
                let end_c = if raw_end == '\\' {
                    self.bump()
                        .ok_or_else(|| self.err("unclosed '[' character class"))?
                } else {
                    raw_end
                };
                if end_c < start_c {
                    return Err(self.err("invalid character class range"));
                }
                ranges.push((start_c, end_c));
            } else {
                ranges.push((start_c, start_c));
            }
        }
        Err(self.err("unclosed '[' character class"))
    }

    /// Parses an optional postfix quantifier (`*`, `+`, `?`, `{m,n}`, lazy `?`) following `atom`.
    ///
    /// # Arguments
    /// * `atom` - Preceding primary [`BtNode`].
    ///
    /// # Returns
    /// Quantified or unchanged [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on malformed `{m,n}` bounds (`m > n`).
    fn parse_quantifier(&mut self, atom: BtNode) -> RookResult<BtNode> {
        let (min, max) = match self.peek() {
            Some('*') => {
                let _ = self.bump();
                (0_usize, None)
            }
            Some('+') => {
                let _ = self.bump();
                (1_usize, None)
            }
            Some('?') => {
                let _ = self.bump();
                (0_usize, Some(1_usize))
            }
            Some('{') => {
                if let Some(bounds) = self.try_parse_brace_bounds()? {
                    bounds
                } else {
                    return Ok(atom);
                }
            }
            _ => return Ok(atom),
        };
        let greedy = if self.mode == RegexEngineMode::PerlCompatible && self.peek() == Some('?') {
            let _ = self.bump();
            false
        } else {
            true
        };
        Ok(BtNode::Repeat {
            inner: Box::new(atom),
            min,
            max,
            greedy,
            done: 0,
        })
    }

    /// Parses `{m}`, `{m,}`, or `{m,n}` when `{` begins a valid repetition specification.
    ///
    /// # Returns
    /// `Ok(Some((min, max)))` if `{...}` was a repetition bound, `Ok(None)` if `{` was literal.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] if `{m,n}` has `m > n`.
    fn try_parse_brace_bounds(&mut self) -> RookResult<Option<(usize, Option<usize>)>> {
        let saved = self.pos;
        let _ = self.bump();
        let mut min_str = String::new();
        while let Some(c) = self.peek().filter(char::is_ascii_digit) {
            min_str.push(c);
            let _ = self.bump();
        }
        if min_str.is_empty() {
            self.pos = saved;
            return Ok(None);
        }
        let min_v = min_str
            .parse::<usize>()
            .map_err(|_| self.err("repetition count overflow"))?;
        match self.peek() {
            Some('}') => {
                let _ = self.bump();
                Ok(Some((min_v, Some(min_v))))
            }
            Some(',') => {
                let _ = self.bump();
                if self.peek() == Some('}') {
                    let _ = self.bump();
                    return Ok(Some((min_v, None)));
                }
                let mut max_str = String::new();
                while let Some(c) = self.peek().filter(char::is_ascii_digit) {
                    max_str.push(c);
                    let _ = self.bump();
                }
                if max_str.is_empty() || self.peek() != Some('}') {
                    self.pos = saved;
                    return Ok(None);
                }
                let _ = self.bump();
                let max_v = max_str
                    .parse::<usize>()
                    .map_err(|_| self.err("repetition count overflow"))?;
                if max_v < min_v {
                    return Err(self.err("invalid {m,n} repetition bounds: min > max"));
                }
                Ok(Some((min_v, Some(max_v))))
            }
            _ => {
                self.pos = saved;
                Ok(None)
            }
        }
    }
}

/// Capture table mapping 0-based group slot -> optional `(unit_start, unit_end)` pair.
type UnitCaps = Vec<Option<(usize, usize)>>;

/// Mutable execution context during a `BacktrackingRegex` search.
pub(super) struct BtExec<'a> {
    /// Haystack units (`char`s in UTF-8 mode, raw bytes widened to `char` in `use_bytes` mode).
    units: &'a [char],
    /// Case-insensitive comparison flag.
    ignore_case: bool,
    /// Remaining backtracking steps before terminating search at current position.
    steps_left: usize,
}

impl<'a> BtExec<'a> {
    /// Constructs a [`BtExec`] with [`MAX_BACKTRACK_STEPS`] budget.
    ///
    /// # Arguments
    /// * `units` - Encoded haystack units.
    /// * `ignore_case` - Case-insensitive matching flag.
    ///
    /// # Returns
    /// Initialized [`BtExec`].
    pub(super) const fn new(units: &'a [char], ignore_case: bool) -> Self {
        Self {
            units,
            ignore_case,
            steps_left: MAX_BACKTRACK_STEPS,
        }
    }

    /// Returns `true` when unit at `idx` is a word character (`_` or alphanumeric).
    ///
    /// # Arguments
    /// * `idx` - Unit index.
    ///
    /// # Returns
    /// `true` iff `idx < units.len()` and `units[idx]` is a word character.
    fn is_word_at(&self, idx: usize) -> bool {
        self.units
            .get(idx)
            .copied()
            .is_some_and(|c| c == '_' || c.is_alphanumeric())
    }

    /// Continues matching `rest` at `next_idx` when `cond` holds, otherwise returns `None`.
    ///
    /// # Arguments
    /// * `cond` - Step predicate.
    /// * `rest` - Continuation AST slice.
    /// * `next_idx` - Next unit cursor position.
    /// * `caps` - Current capture spans.
    ///
    /// # Returns
    /// `Some((end_idx, updated_caps))` when `cond` and `rest` match, else `None`.
    fn step_if(
        &mut self,
        cond: bool,
        rest: &[BtNode],
        next_idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> Option<(usize, UnitCaps)> {
        if cond {
            self.match_seq(rest, next_idx, caps)
        } else {
            None
        }
    }

    /// Tests whether `got` satisfies a bracket/shorthand [`BtNode::CharClass`].
    ///
    /// # Arguments
    /// * `got` - Candidate character at `idx`.
    /// * `negated` - `true` when class is complemented (`[^...]`).
    /// * `ranges` - Inclusive `(lo, hi)` ranges.
    /// * `classes` - Shorthand/POSIX [`BuiltinCharClass`] list.
    ///
    /// # Returns
    /// `true` iff `got` matches the class.
    fn eval_char_class(
        &self,
        got: char,
        negated: bool,
        ranges: &[(char, char)],
        classes: &[BuiltinCharClass],
    ) -> bool {
        let in_ranges = ranges.iter().any(|&(lo, hi)| {
            (got >= lo && got <= hi)
                || (self.ignore_case && {
                    let gl = got.to_ascii_lowercase();
                    gl >= lo.to_ascii_lowercase() && gl <= hi.to_ascii_lowercase()
                })
        });
        let in_classes = classes.iter().any(|cls| cls.matches(got));
        (in_ranges || in_classes) != negated
    }

    /// Evaluates alternation `branches` at `idx` followed by `rest`.
    ///
    /// # Arguments
    /// * `branches` - Ordered alternative sequences.
    /// * `rest` - Continuation nodes.
    /// * `idx` - Current unit cursor.
    /// * `caps` - Active capture table.
    ///
    /// # Returns
    /// `Some((end_idx, updated_caps))` on first matching branch, else `None`.
    fn match_alt(
        &mut self,
        branches: &[Vec<BtNode>],
        rest: &[BtNode],
        idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> Option<(usize, UnitCaps)> {
        for br in branches {
            let mut combined = Vec::with_capacity(br.len().saturating_add(rest.len()));
            combined.extend_from_slice(br);
            combined.extend_from_slice(rest);
            if let Some(hit) = self.match_seq(&combined, idx, caps) {
                return Some(hit);
            }
        }
        None
    }

    /// Evaluates a capturing or non-capturing `Group` node at `idx` followed by `rest`.
    ///
    /// # Arguments
    /// * `slot_1based` - Optional 1-based capture slot index.
    /// * `sub` - Group body nodes.
    /// * `rest` - Continuation nodes.
    /// * `idx` - Current unit cursor.
    /// * `caps` - Active capture table.
    ///
    /// # Returns
    /// `Some((end_idx, updated_caps))` on match, else `None`.
    fn match_group(
        &mut self,
        slot_1based: Option<usize>,
        sub: &[BtNode],
        rest: &[BtNode],
        idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> Option<(usize, UnitCaps)> {
        let extra = usize::from(slot_1based.is_some());
        let mut combined =
            Vec::with_capacity(sub.len().saturating_add(rest.len()).saturating_add(extra));
        combined.extend_from_slice(sub);
        if let Some(s1) = slot_1based {
            combined.push(BtNode::CloseGroup {
                slot_1based: s1,
                group_start: idx,
            });
        }
        combined.extend_from_slice(rest);
        self.match_seq(&combined, idx, caps)
    }

    /// Evaluates a `\1`..`\9` backreference at `idx` followed by `rest`.
    ///
    /// # Arguments
    /// * `slot1` - 1-based capture group index.
    /// * `rest` - Continuation nodes.
    /// * `idx` - Current unit cursor.
    /// * `caps` - Active capture table.
    ///
    /// # Returns
    /// `Some((end_idx, updated_caps))` on match, else `None`.
    fn match_backref(
        &mut self,
        slot1: usize,
        rest: &[BtNode],
        idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> Option<(usize, UnitCaps)> {
        let (cs, ce) = caps.get(slot1.saturating_sub(1)).copied().flatten()?;
        let cap_slice = self.units.get(cs..ce).unwrap_or(&[]);
        let cand_end = idx.saturating_add(cap_slice.len());
        let cand_slice = self.units.get(idx..cand_end)?;
        let all_eq = cap_slice
            .iter()
            .zip(cand_slice.iter())
            .all(|(&a, &b)| chars_eq_case(a, b, self.ignore_case));
        self.step_if(all_eq, rest, cand_end, caps)
    }

    /// Evaluates a zero-width lookahead or lookbehind assertion at `idx`.
    ///
    /// # Arguments
    /// * `positive` - `true` for positive (`=`), `false` for negative (`!`).
    /// * `ahead` - `true` for lookahead, `false` for lookbehind.
    /// * `sub` - Assertion AST sequence.
    /// * `idx` - Current unit cursor.
    /// * `caps` - Active capture table.
    ///
    /// # Returns
    /// `true` iff the zero-width assertion holds at `idx`.
    fn eval_lookaround(
        &mut self,
        positive: bool,
        ahead: bool,
        sub: &[BtNode],
        idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> bool {
        let ok = if ahead {
            self.match_seq(sub, idx, caps).is_some()
        } else {
            (0..=idx).rev().any(|start_cand| {
                self.match_seq(sub, start_cand, caps)
                    .is_some_and(|(end_u, _)| end_u == idx)
            })
        };
        ok == positive
    }

    /// Evaluates `nodes` starting at unit position `idx` with current `caps` table.
    ///
    /// # Arguments
    /// * `nodes` - Sequence of [`BtNode`]s to match.
    /// * `idx` - Current unit position in `self.units`.
    /// * `caps` - Current 0-indexed capture spans (`len == num_captures`).
    ///
    /// # Returns
    /// `Some((end_unit_idx, updated_caps))` on match, else `None`.
    pub(super) fn match_seq(
        &mut self,
        nodes: &[BtNode],
        idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> Option<(usize, UnitCaps)> {
        if self.steps_left == 0 {
            return None;
        }
        self.steps_left = self.steps_left.saturating_sub(1);
        let Some((first, rest)) = nodes.split_first() else {
            return Some((idx, caps.to_vec()));
        };
        match first {
            BtNode::Alt(branches) => self.match_alt(branches, rest, idx, caps),
            BtNode::Literal(want) => {
                let got = *self.units.get(idx)?;
                let ok = chars_eq_case(got, *want, self.ignore_case);
                self.step_if(ok, rest, idx.saturating_add(1), caps)
            }
            BtNode::AnyDot => {
                let got = *self.units.get(idx)?;
                self.step_if(got != '\n', rest, idx.saturating_add(1), caps)
            }
            BtNode::AnchorStart => self.step_if(idx == 0, rest, idx, caps),
            BtNode::AnchorEnd => self.step_if(idx == self.units.len(), rest, idx, caps),
            BtNode::WordBoundary { negated } => {
                let is_b =
                    (idx > 0 && self.is_word_at(idx.saturating_sub(1))) != self.is_word_at(idx);
                self.step_if(is_b != *negated, rest, idx, caps)
            }
            BtNode::CharClass {
                negated,
                ranges,
                classes,
            } => {
                let got = *self.units.get(idx)?;
                let ok = self.eval_char_class(got, *negated, ranges, classes);
                self.step_if(ok, rest, idx.saturating_add(1), caps)
            }
            BtNode::Group { slot_1based, sub } => {
                self.match_group(*slot_1based, sub, rest, idx, caps)
            }
            BtNode::CloseGroup {
                slot_1based,
                group_start,
            } => {
                let mut updated = caps.to_vec();
                let _ = updated
                    .get_mut(slot_1based.saturating_sub(1))
                    .map(|slot_ref| *slot_ref = Some((*group_start, idx)));
                self.match_seq(rest, idx, &updated)
            }
            BtNode::ProgressGuard { prev_idx } => self.step_if(idx > *prev_idx, rest, idx, caps),
            BtNode::Backref(slot1) => self.match_backref(*slot1, rest, idx, caps),
            BtNode::Lookaround {
                positive,
                ahead,
                sub,
            } => {
                let ok = self.eval_lookaround(*positive, *ahead, sub, idx, caps);
                self.step_if(ok, rest, idx, caps)
            }
            BtNode::Repeat {
                inner,
                min,
                max,
                greedy,
                done,
            } => {
                let spec = RepeatSpec {
                    inner,
                    min: *min,
                    max: *max,
                    greedy: *greedy,
                    count: *done,
                };
                self.match_repeat(spec, rest, idx, caps)
            }
        }
    }

    /// Evaluates `BtNode::Repeat` via continuation-passing for nested group and lazy backtracking.
    ///
    /// # Arguments
    /// * `spec` - Bundled [`RepeatSpec`] quantifier bounds and state.
    /// * `rest` - Continuation nodes following the repetition.
    /// * `idx` - Current unit cursor.
    /// * `caps` - Current capture table.
    ///
    /// # Returns
    /// `Some((final_end, final_caps))` on match, else `None`.
    fn match_repeat(
        &mut self,
        spec: RepeatSpec<'_>,
        rest: &[BtNode],
        idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> Option<(usize, UnitCaps)> {
        let can_stop = spec.count >= spec.min;
        let can_more = spec.max.is_none_or(|m| spec.count < m);
        if !spec.greedy
            && can_stop
            && let Some(hit) = self.match_seq(rest, idx, caps)
        {
            return Some(hit);
        }
        if can_more {
            let mut step_seq = Vec::with_capacity(rest.len().saturating_add(3));
            step_seq.push(spec.inner.clone());
            if spec.count >= spec.min {
                step_seq.push(BtNode::ProgressGuard { prev_idx: idx });
            }
            step_seq.push(BtNode::Repeat {
                inner: Box::new(spec.inner.clone()),
                min: spec.min,
                max: spec.max,
                greedy: spec.greedy,
                done: spec.count.saturating_add(1),
            });
            step_seq.extend_from_slice(rest);
            if let Some(hit) = self.match_seq(&step_seq, idx, caps) {
                return Some(hit);
            }
        }
        if spec.greedy && can_stop {
            return self.match_seq(rest, idx, caps);
        }
        None
    }
}
