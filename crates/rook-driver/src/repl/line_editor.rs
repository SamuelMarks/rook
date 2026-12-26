// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal [`TtyLinePort`] adapters and pure-Rust raw ANSI/VT100 terminal line editor (`rook-driver::repl::line_editor`).

use super::completion_history::{clamp_char_boundary, complete_r_line, shared_insert_prefix};
use rook_error::{RookError, RookResult};
use rook_eval::RSession;
use std::io::{BufRead, Read, Write};

/// Result of a single interactive prompt read from [`TtyLinePort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtyReadOutcome {
    /// User submitted a line of text.
    Line(
        /// Submitted UTF-8 line content.
        String,
    ),
    /// User pressed `Ctrl-C`, cancelling active input without exiting the REPL.
    Interrupt,
    /// User pressed `Ctrl-D` on an empty prompt or the input stream reached `EOF`.
    Eof,
}

/// Hexagonal terminal line-editing port abstracting line readers, raw ANSI TTYs, and scripted tests.
pub trait TtyLinePort {
    /// Prompts with `prompt` and reads the next interactive [`TtyReadOutcome`].
    ///
    /// # Arguments
    /// * `prompt` - Prompt string (`"rook> "` or `"+ "`).
    /// * `session` - Active [`RSession`] for live `Tab` completion.
    /// * `out` - Output stream for prompt rendering and completion menus.
    ///
    /// # Returns
    /// [`TtyReadOutcome`] (`Line`, `Interrupt`, or `Eof`).
    ///
    /// # Errors
    /// Propagates stream read/write [`RookError::Io`] failures.
    fn read_repl_line(
        &mut self,
        prompt: &str,
        session: &RSession,
        out: &mut dyn Write,
    ) -> RookResult<TtyReadOutcome>;

    /// Appends a completed statement to the editor's command history ring.
    ///
    /// # Arguments
    /// * `entry` - Trimmed R expression string.
    fn record_history(&mut self, entry: &str);

    /// Replaces the editor's command history list.
    ///
    /// # Arguments
    /// * `entries` - Ordered history entries from oldest to newest.
    fn set_history_entries(&mut self, entries: Vec<String>);

    /// Returns the editor's current command history slice.
    ///
    /// # Returns
    /// Ordered history slice.
    fn history_entries(&self) -> &[String];
}

/// [`TtyLinePort`] adapter wrapping a standard [`BufRead`] stream (`stdin`, pipe, or `Cursor`).
pub struct BufReadTtyAdapter<'a> {
    /// Underlying line-buffered reader.
    reader: &'a mut dyn BufRead,
    /// Recorded command history entries.
    history: Vec<String>,
}

impl<'a> BufReadTtyAdapter<'a> {
    /// Wraps `reader` into a [`BufReadTtyAdapter`].
    ///
    /// # Arguments
    /// * `reader` - Line-buffered input stream.
    ///
    /// # Returns
    /// Initialized [`BufReadTtyAdapter`].
    pub fn new(reader: &'a mut dyn BufRead) -> Self {
        Self {
            reader,
            history: Vec::new(),
        }
    }
}

/// Writes `text` to `out` and flushes `out` as a single terminal output choke point.
///
/// # Arguments
/// * `out` - Destination output writer.
/// * `text` - UTF-8 terminal bytes to emit.
///
/// # Returns
/// `Ok(())` once written and flushed.
///
/// # Errors
/// Propagates [`RookError::Io`] stream write or flush errors.
fn write_and_flush(out: &mut dyn Write, text: &str) -> RookResult<()> {
    out.write_all(text.as_bytes()).map_err(RookError::from)?;
    out.flush().map_err(RookError::from)
}

impl TtyLinePort for BufReadTtyAdapter<'_> {
    /// Reads one newline-terminated line from `self.reader` after writing `prompt`.
    ///
    /// # Arguments
    /// * `prompt` - Prompt string written to `out`.
    /// * `_session` - Unused [`RSession`] reference.
    /// * `out` - Destination prompt writer.
    ///
    /// # Returns
    /// [`TtyReadOutcome::Line`] or [`TtyReadOutcome::Eof`].
    ///
    /// # Errors
    /// Propagates stream read/write [`RookError::Io`] errors.
    fn read_repl_line(
        &mut self,
        prompt: &str,
        _session: &RSession,
        out: &mut dyn Write,
    ) -> RookResult<TtyReadOutcome> {
        write_and_flush(out, prompt)?;
        let mut line = String::new();
        let n = self.reader.read_line(&mut line).map_err(RookError::from)?;
        if n == 0 {
            return Ok(TtyReadOutcome::Eof);
        }
        Ok(TtyReadOutcome::Line(
            line.trim_end_matches(['\r', '\n']).to_owned(),
        ))
    }

    /// Appends a non-empty command string to `self.history`.
    ///
    /// # Arguments
    /// * `entry` - Trimmed R expression string.
    fn record_history(&mut self, entry: &str) {
        if !entry.is_empty() {
            self.history.push(entry.to_owned());
        }
    }

    /// Replaces `self.history` with `entries`.
    ///
    /// # Arguments
    /// * `entries` - Ordered history entries.
    fn set_history_entries(&mut self, entries: Vec<String>) {
        self.history = entries;
    }

    /// Returns the recorded history entries slice.
    ///
    /// # Returns
    /// Ordered history entries.
    fn history_entries(&self) -> &[String] {
        &self.history
    }
}

/// Scripted interactive terminal event consumed by [`InMemoryTtyAdapter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptedTtyEvent {
    /// Submit `line` directly as if `Enter` was pressed.
    Line(
        /// Input line text.
        String,
    ),
    /// Trigger `Tab` completion at `cursor` on `partial`, then submit the resulting line.
    TabCompleteAndSubmit {
        /// Partial line text before `Tab`.
        partial: String,
        /// Byte offset of cursor when `Tab` is pressed.
        cursor: usize,
    },
    /// Perform `Ctrl-R` reverse history search for `query` and submit the matched line.
    ReverseSearchAndSubmit(
        /// Substring search query.
        String,
    ),
    /// Emit `Ctrl-C` (`TtyReadOutcome::Interrupt`).
    Interrupt,
    /// Emit `Ctrl-D` / end-of-input (`TtyReadOutcome::Eof`).
    Eof,
}

/// Deterministic in-memory [`TtyLinePort`] adapter driving scripted unit and integration tests.
#[derive(Debug, Default)]
pub struct InMemoryTtyAdapter {
    /// Ordered queue of scripted events (`0..cursor`).
    events: Vec<ScriptedTtyEvent>,
    /// Next event index to dequeue.
    cursor: usize,
    /// Recorded command history entries.
    history: Vec<String>,
}

impl InMemoryTtyAdapter {
    /// Constructs a new [`InMemoryTtyAdapter`] from an ordered vector of [`ScriptedTtyEvent`]s.
    ///
    /// # Arguments
    /// * `events` - Scripted terminal interactions.
    ///
    /// # Returns
    /// Initialized [`InMemoryTtyAdapter`].
    #[must_use]
    pub const fn new(events: Vec<ScriptedTtyEvent>) -> Self {
        Self {
            events,
            cursor: 0,
            history: Vec::new(),
        }
    }
}

impl TtyLinePort for InMemoryTtyAdapter {
    /// Dequeues and processes the next [`ScriptedTtyEvent`] after writing `prompt` to `out`.
    ///
    /// # Arguments
    /// * `prompt` - Prompt string written to `out`.
    /// * `session` - Active [`RSession`] queried for `Tab` completions.
    /// * `out` - Output stream receiving prompts and completion menus.
    ///
    /// # Returns
    /// Next [`TtyReadOutcome`] (`Eof` once the scripted event queue is exhausted).
    ///
    /// # Errors
    /// Propagates output stream [`RookError::Io`] errors.
    fn read_repl_line(
        &mut self,
        prompt: &str,
        session: &RSession,
        out: &mut dyn Write,
    ) -> RookResult<TtyReadOutcome> {
        let mut rendered = String::from(prompt);
        let outcome = if let Some(ev) = self.events.get(self.cursor).cloned() {
            self.cursor = self.cursor.saturating_add(1);
            match ev {
                ScriptedTtyEvent::Line(s) => TtyReadOutcome::Line(s),
                ScriptedTtyEvent::TabCompleteAndSubmit {
                    mut partial,
                    cursor,
                } => {
                    let cands = complete_r_line(session, &partial, cursor);
                    let ins_pos = clamp_char_boundary(&partial, cursor);
                    match cands.as_slice() {
                        [] => {}
                        [only] => partial.insert_str(ins_pos, &only.insert_suffix),
                        many => {
                            let shared = shared_insert_prefix(many);
                            if shared.is_empty() {
                                let listing: Vec<&str> =
                                    many.iter().map(|c| c.display.as_str()).collect();
                                rendered.push('\n');
                                rendered.push_str(&listing.join("  "));
                                rendered.push('\n');
                            } else {
                                partial.insert_str(ins_pos, &shared);
                            }
                        }
                    }
                    TtyReadOutcome::Line(partial)
                }
                ScriptedTtyEvent::ReverseSearchAndSubmit(query) => {
                    let found = self
                        .history
                        .iter()
                        .rev()
                        .find(|entry| entry.contains(&query))
                        .cloned()
                        .unwrap_or_default();
                    TtyReadOutcome::Line(found)
                }
                ScriptedTtyEvent::Interrupt => {
                    rendered.push_str("^C\n");
                    TtyReadOutcome::Interrupt
                }
                ScriptedTtyEvent::Eof => TtyReadOutcome::Eof,
            }
        } else {
            TtyReadOutcome::Eof
        };
        write_and_flush(out, &rendered)?;
        Ok(outcome)
    }

    /// Appends a non-empty command string to `self.history`.
    ///
    /// # Arguments
    /// * `entry` - Trimmed R expression string.
    fn record_history(&mut self, entry: &str) {
        if !entry.is_empty() {
            self.history.push(entry.to_owned());
        }
    }

    /// Replaces `self.history` with `entries`.
    ///
    /// # Arguments
    /// * `entries` - Ordered history entries.
    fn set_history_entries(&mut self, entries: Vec<String>) {
        self.history = entries;
    }

    /// Returns the recorded history entries slice.
    ///
    /// # Returns
    /// Ordered history entries.
    fn history_entries(&self) -> &[String] {
        &self.history
    }
}

/// Pure-Rust raw ANSI/VT100 terminal line editor implementing [`TtyLinePort`] over a [`Read`] stream.
pub struct RawAnsiTtyEditor<'a> {
    /// Raw byte input stream.
    input: &'a mut dyn Read,
    /// Persistent command history ring.
    history: Vec<String>,
}

/// Multi-byte ANSI/UTF-8 input decoder state inside [`RawAnsiTtyEditor`].
enum AnsiDecodeMode {
    /// Waiting for a top-level ASCII, control, `ESC`, or UTF-8 lead byte.
    Normal,
    /// Saw `0x1B` (`ESC`), awaiting `'['` to enter CSI mode.
    Esc,
    /// Saw `\x1b[`, awaiting a CSI command byte (`A`, `B`, `C`, `D`, `H`, `F`, `3`).
    Csi,
    /// Saw `\x1b[3`, awaiting `'~'` (`Delete` key).
    CsiDelete,
    /// Accumulating multi-byte UTF-8 continuation bytes.
    Utf8 {
        /// Collected UTF-8 bytes so far.
        bytes: Vec<u8>,
        /// Remaining continuation bytes needed.
        remaining: usize,
    },
}

/// Active per-line editing state for [`RawAnsiTtyEditor::read_repl_line`].
struct AnsiLineState {
    /// Current UTF-8 line buffer.
    buf: String,
    /// Current cursor byte offset in `buf`.
    cursor: usize,
    /// Current index into `history` (`history.len()` represents the live edit line).
    hist_idx: usize,
    /// Active `Ctrl-R` reverse search query string, if in search mode.
    reverse_query: Option<String>,
    /// Multi-byte escape/UTF-8 state machine.
    decode: AnsiDecodeMode,
}

impl<'a> RawAnsiTtyEditor<'a> {
    /// Constructs a new [`RawAnsiTtyEditor`] reading keystroke bytes from `input`.
    ///
    /// # Arguments
    /// * `input` - Raw byte reader.
    ///
    /// # Returns
    /// Initialized [`RawAnsiTtyEditor`].
    pub fn new(input: &'a mut dyn Read) -> Self {
        Self {
            input,
            history: Vec::new(),
        }
    }

    /// Reads one raw byte from `self.input`, returning `Ok(None)` on clean `EOF`.
    ///
    /// # Returns
    /// `Ok(Some(byte))` or `Ok(None)` at `EOF`.
    ///
    /// # Errors
    /// Propagates underlying stream [`RookError::Io`] errors.
    fn next_byte(&mut self) -> RookResult<Option<u8>> {
        let mut buf = [0_u8; 1];
        let n = self.input.read(&mut buf).map_err(RookError::from)?;
        if n == 0 { Ok(None) } else { Ok(Some(buf[0])) }
    }

    /// Appends an ANSI `\r`, prompt, buffer, `\x1b[K`, and cursor-back sequence onto `frame_out`.
    ///
    /// # Arguments
    /// * `frame_out` - Pending ANSI terminal output buffer.
    /// * `prompt` - Active prompt label.
    /// * `buf` - Current UTF-8 line buffer.
    /// * `cursor` - Current cursor byte offset in `buf`.
    fn append_redraw(frame_out: &mut String, prompt: &str, buf: &str, cursor: usize) {
        use core::fmt::Write as _;
        let _ = write!(frame_out, "\r{prompt}{buf}\x1b[K");
        let tail_chars = buf.get(cursor..).map_or(0, |tail| tail.chars().count());
        if tail_chars > 0 {
            let _ = write!(frame_out, "\x1b[{tail_chars}D");
        }
    }

    /// Applies a CSI `\x1b[<cmd>` command byte `b` to `st` and `frame_out`.
    ///
    /// # Arguments
    /// * `b` - CSI command byte.
    /// * `prompt` - Active prompt label.
    /// * `st` - Mutable line state.
    /// * `frame_out` - Pending ANSI output buffer.
    fn apply_csi_byte(&self, b: u8, prompt: &str, st: &mut AnsiLineState, frame_out: &mut String) {
        match b {
            b'D' => {
                if let Some((prev_idx, _)) = st
                    .buf
                    .get(..st.cursor)
                    .and_then(|s| s.char_indices().next_back())
                {
                    st.cursor = prev_idx;
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
            }
            b'C' => {
                if let Some(ch) = st.buf.get(st.cursor..).and_then(|s| s.chars().next()) {
                    st.cursor = st.cursor.saturating_add(ch.len_utf8());
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
            }
            b'H' => {
                st.cursor = 0;
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
            }
            b'F' => {
                st.cursor = st.buf.len();
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
            }
            b'A' => {
                if st.hist_idx > 0 {
                    st.hist_idx = st.hist_idx.saturating_sub(1);
                    st.buf = self.history.get(st.hist_idx).cloned().unwrap_or_default();
                    st.cursor = st.buf.len();
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
            }
            b'B' => {
                if st.hist_idx < self.history.len() {
                    st.hist_idx = st.hist_idx.saturating_add(1);
                    if let Some(h) = self.history.get(st.hist_idx) {
                        st.buf.clone_from(h);
                    } else {
                        st.buf.clear();
                    }
                    st.cursor = st.buf.len();
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
            }
            b'3' => st.decode = AnsiDecodeMode::CsiDelete,
            _ => {}
        }
    }

    /// Advances an in-flight multi-byte escape or UTF-8 decode sequence, returning `true` if consumed.
    ///
    /// # Arguments
    /// * `b` - Incoming byte.
    /// * `prompt` - Active prompt label.
    /// * `st` - Mutable line state.
    /// * `frame_out` - Pending ANSI output buffer.
    ///
    /// # Returns
    /// `true` when `b` was consumed by an active escape/UTF-8 state.
    fn consume_in_flight_decode(
        &self,
        b: u8,
        prompt: &str,
        st: &mut AnsiLineState,
        frame_out: &mut String,
    ) -> bool {
        match &mut st.decode {
            AnsiDecodeMode::Normal => false,
            AnsiDecodeMode::Esc => {
                st.decode = if b == b'[' {
                    AnsiDecodeMode::Csi
                } else {
                    AnsiDecodeMode::Normal
                };
                true
            }
            AnsiDecodeMode::Csi => {
                st.decode = AnsiDecodeMode::Normal;
                self.apply_csi_byte(b, prompt, st, frame_out);
                true
            }
            AnsiDecodeMode::CsiDelete => {
                st.decode = AnsiDecodeMode::Normal;
                if b == b'~'
                    && let Some(ch) = st.buf.get(st.cursor..).and_then(|s| s.chars().next())
                {
                    st.buf
                        .drain(st.cursor..st.cursor.saturating_add(ch.len_utf8()));
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
                true
            }
            AnsiDecodeMode::Utf8 { bytes, remaining } => {
                bytes.push(b);
                *remaining = remaining.saturating_sub(1);
                if *remaining == 0 {
                    if let Ok(decoded) = core::str::from_utf8(bytes) {
                        st.buf.insert_str(st.cursor, decoded);
                        st.cursor = st.cursor.saturating_add(decoded.len());
                        Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                    }
                    st.decode = AnsiDecodeMode::Normal;
                }
                true
            }
        }
    }

    /// Processes a byte while `Ctrl-R` reverse history search mode is active.
    ///
    /// # Arguments
    /// * `b` - Incoming keystroke byte.
    /// * `prompt` - Normal prompt label (restored if search is exited).
    /// * `st` - Mutable line state.
    /// * `frame_out` - Pending ANSI output buffer.
    ///
    /// # Returns
    /// `Some(TtyReadOutcome)` if `Enter` or `Ctrl-C` finished the line, else `None`.
    fn step_reverse_search_byte(
        &self,
        b: u8,
        prompt: &str,
        st: &mut AnsiLineState,
        frame_out: &mut String,
    ) -> Option<TtyReadOutcome> {
        let mut q = st.reverse_query.take().unwrap_or_default();
        match b {
            b'\r' | b'\n' => {
                frame_out.push('\n');
                return Some(TtyReadOutcome::Line(core::mem::take(&mut st.buf)));
            }
            0x03 => {
                frame_out.push_str("^C\n");
                return Some(TtyReadOutcome::Interrupt);
            }
            0x7F | 0x08 => {
                let _ = q.pop();
            }
            0x12 => {}
            ch_b if (0x20..0x7F).contains(&ch_b) => q.push(char::from(ch_b)),
            _ => {
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                return None;
            }
        }
        if let Some(matched) = self.history.iter().rev().find(|h| h.contains(q.as_str())) {
            st.buf.clone_from(matched);
            st.cursor = st.buf.len();
        }
        let search_prompt = format!("(reverse-i-search)`{q}': ");
        st.reverse_query = Some(q);
        Self::append_redraw(frame_out, &search_prompt, &st.buf, st.cursor);
        None
    }

    /// Applies `Tab` completion at `st.cursor` onto `st.buf` and `frame_out`.
    ///
    /// # Arguments
    /// * `prompt` - Active prompt label.
    /// * `session` - Active [`RSession`].
    /// * `st` - Mutable line state.
    /// * `frame_out` - Pending ANSI output buffer.
    fn apply_tab_keystroke(
        prompt: &str,
        session: &RSession,
        st: &mut AnsiLineState,
        frame_out: &mut String,
    ) {
        let cands = complete_r_line(session, &st.buf, st.cursor);
        match cands.as_slice() {
            [] => {}
            [only] => {
                st.buf.insert_str(st.cursor, &only.insert_suffix);
                st.cursor = st.cursor.saturating_add(only.insert_suffix.len());
            }
            many => {
                let shared = shared_insert_prefix(many);
                if shared.is_empty() {
                    let names: Vec<&str> = many.iter().map(|c| c.display.as_str()).collect();
                    frame_out.push('\n');
                    frame_out.push_str(&names.join("  "));
                    frame_out.push('\n');
                } else {
                    st.buf.insert_str(st.cursor, &shared);
                    st.cursor = st.cursor.saturating_add(shared.len());
                }
            }
        }
        Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
    }

    /// Applies non-terminating control-key edits (`Ctrl-A/E/K/U/R` and `Backspace`) to `st`.
    ///
    /// # Arguments
    /// * `b` - Control byte (`0x01`, `0x05`, `0x0B`, `0x15`, `0x12`, `0x7F`, or `0x08`).
    /// * `prompt` - Active prompt label.
    /// * `st` - Mutable line editing state.
    /// * `frame_out` - Pending ANSI output buffer.
    fn apply_ctrl_edit_byte(b: u8, prompt: &str, st: &mut AnsiLineState, frame_out: &mut String) {
        match b {
            0x01 => {
                st.cursor = 0;
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
            }
            0x05 => {
                st.cursor = st.buf.len();
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
            }
            0x0B => {
                st.buf.truncate(st.cursor);
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
            }
            0x15 => {
                st.buf.clear();
                st.cursor = 0;
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
            }
            0x12 => {
                st.reverse_query = Some(String::new());
                Self::append_redraw(frame_out, "(reverse-i-search)`': ", &st.buf, st.cursor);
            }
            _ => {
                if let Some((prev_idx, _)) = st
                    .buf
                    .get(..st.cursor)
                    .and_then(|s| s.char_indices().next_back())
                {
                    st.buf.drain(prev_idx..st.cursor);
                    st.cursor = prev_idx;
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
            }
        }
    }

    /// Processes a single incoming byte (or `None` at `EOF`), updating `st` and `frame_out`.
    ///
    /// # Arguments
    /// * `opt_byte` - Next input byte, or `None` on stream `EOF`.
    /// * `prompt` - Active prompt label.
    /// * `session` - Active [`RSession`] for `Tab` completion.
    /// * `st` - Mutable per-line editing state.
    /// * `frame_out` - Pending ANSI output buffer to flush.
    ///
    /// # Returns
    /// `Some(TtyReadOutcome)` when the line read finishes, or `None` to keep reading bytes.
    fn step_ansi_byte(
        &self,
        opt_byte: Option<u8>,
        prompt: &str,
        session: &RSession,
        st: &mut AnsiLineState,
        frame_out: &mut String,
    ) -> Option<TtyReadOutcome> {
        let Some(b) = opt_byte else {
            return if st.buf.is_empty() {
                Some(TtyReadOutcome::Eof)
            } else {
                frame_out.push('\n');
                Some(TtyReadOutcome::Line(core::mem::take(&mut st.buf)))
            };
        };
        if self.consume_in_flight_decode(b, prompt, st, frame_out) {
            return None;
        }
        if st.reverse_query.is_some() {
            return self.step_reverse_search_byte(b, prompt, st, frame_out);
        }

        match b {
            b'\r' | b'\n' => {
                frame_out.push('\n');
                Some(TtyReadOutcome::Line(core::mem::take(&mut st.buf)))
            }
            0x03 => {
                frame_out.push_str("^C\n");
                Some(TtyReadOutcome::Interrupt)
            }
            0x04 => {
                if st.buf.is_empty() {
                    return Some(TtyReadOutcome::Eof);
                }
                if let Some(ch) = st.buf.get(st.cursor..).and_then(|s| s.chars().next()) {
                    st.buf
                        .drain(st.cursor..st.cursor.saturating_add(ch.len_utf8()));
                    Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                }
                None
            }
            0x01 | 0x05 | 0x0B | 0x15 | 0x12 | 0x7F | 0x08 => {
                Self::apply_ctrl_edit_byte(b, prompt, st, frame_out);
                None
            }
            b'\t' => {
                Self::apply_tab_keystroke(prompt, session, st, frame_out);
                None
            }
            0x1B => {
                st.decode = AnsiDecodeMode::Esc;
                None
            }
            ascii_ch if (0x20..0x80).contains(&ascii_ch) => {
                st.buf.insert(st.cursor, char::from(ascii_ch));
                st.cursor = st.cursor.saturating_add(1);
                Self::append_redraw(frame_out, prompt, &st.buf, st.cursor);
                None
            }
            lead_utf8 if lead_utf8 >= 0x80 => {
                let extra = if lead_utf8 < 0xE0 {
                    1_usize
                } else if lead_utf8 < 0xF0 {
                    2_usize
                } else {
                    3_usize
                };
                st.decode = AnsiDecodeMode::Utf8 {
                    bytes: vec![lead_utf8],
                    remaining: extra,
                };
                None
            }
            _ => None,
        }
    }
}

impl TtyLinePort for RawAnsiTtyEditor<'_> {
    /// Processes raw ANSI/VT100 keystrokes from `self.input` until `Enter`, `Ctrl-C`, or `EOF`.
    ///
    /// # Arguments
    /// * `prompt` - Active prompt label (`"rook> "` or `"+ "`).
    /// * `session` - Active [`RSession`] queried for `Tab` completion.
    /// * `out` - Terminal output stream receiving ANSI cursor and line redraw sequences.
    ///
    /// # Returns
    /// [`TtyReadOutcome`] (`Line`, `Interrupt`, or `Eof`).
    ///
    /// # Errors
    /// Propagates input/output stream [`RookError::Io`] errors.
    fn read_repl_line(
        &mut self,
        prompt: &str,
        session: &RSession,
        out: &mut dyn Write,
    ) -> RookResult<TtyReadOutcome> {
        let mut st = AnsiLineState {
            buf: String::new(),
            cursor: 0,
            hist_idx: self.history.len(),
            reverse_query: None,
            decode: AnsiDecodeMode::Normal,
        };
        write_and_flush(out, prompt)?;
        let mut frame_out = String::new();
        loop {
            let opt_b = self.next_byte()?;
            let outcome = self.step_ansi_byte(opt_b, prompt, session, &mut st, &mut frame_out);
            if !frame_out.is_empty() {
                write_and_flush(out, &frame_out)?;
                frame_out.clear();
            }
            if let Some(done) = outcome {
                return Ok(done);
            }
        }
    }

    /// Appends a non-empty command string to `self.history`.
    ///
    /// # Arguments
    /// * `entry` - Trimmed R expression string.
    fn record_history(&mut self, entry: &str) {
        if !entry.is_empty() {
            self.history.push(entry.to_owned());
        }
    }

    /// Replaces `self.history` with `entries`.
    ///
    /// # Arguments
    /// * `entries` - Ordered history entries.
    fn set_history_entries(&mut self, entries: Vec<String>) {
        self.history = entries;
    }

    /// Returns the recorded history entries slice.
    ///
    /// # Returns
    /// Ordered history entries.
    fn history_entries(&self) -> &[String] {
        &self.history
    }
}
