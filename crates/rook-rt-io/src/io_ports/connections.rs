// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R connection domain types, modes, backends, and [`ConnectionTable`] arena (`rook-rt-io::io_ports::connections`).

use super::{HostServerId, HostSocketId};
use crate::compression::CompressionKind;
use core::num::NonZeroU32;
use rook_core::{ClosedConn, ConnectionId, TypedConn};
use rook_error::{RookError, RookResult};

/// R connection `S3` subclass (`c("<subclass>", "connection")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectionSubclass {
    /// Standard stream (`stdin()`, `stdout()`, `stderr()` -> `"terminal"`).
    Terminal,
    /// Plain file or VFS stream (`file()` -> `"file"`).
    File,
    /// `gzip`-compressed file stream (`gzfile()` -> `"gzfile"`).
    GzFile,
    /// `bzip2`-compressed file stream (`bzfile()` -> `"bzfile"`).
    BzFile,
    /// `xz`-compressed file stream (`xzfile()` -> `"xzfile"`).
    XzFile,
    /// `.zip` archive member stream (`unz()` -> `"unz"`).
    Unz,
    /// HTTP/HTTPS/file URL stream (`url()` -> `"url"`).
    Url,
    /// Subprocess pipe stream (`pipe()` -> `"pipe"`).
    Pipe,
    /// Named FIFO stream (`fifo()` -> `"fifo"`).
    Fifo,
    /// Character vector input/output stream (`textConnection()` -> `"textConnection"`).
    TextConnection,
    /// Raw byte vector input/output stream (`rawConnection()` -> `"rawConnection"`).
    RawConnection,
    /// `gzip` wrapper over an existing connection (`gzcon()` -> `"gzcon"`).
    GzCon,
    /// Client TCP socket connection (`socketConnection()` -> `"sockconn"`).
    SockConn,
    /// Listening TCP server socket (`serverSocket()` -> `"servsockconn"`).
    ServSockConn,
}

impl ConnectionSubclass {
    /// Canonical R `class(con)[1]` string for this connection subclass.
    ///
    /// # Returns
    /// Static R S3 subclass identifier.
    #[must_use]
    pub const fn as_r_class(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::File => "file",
            Self::GzFile => "gzfile",
            Self::BzFile => "bzfile",
            Self::XzFile => "xzfile",
            Self::Unz => "unz",
            Self::Url => "url",
            Self::Pipe => "pipe",
            Self::Fifo => "fifo",
            Self::TextConnection => "textConnection",
            Self::RawConnection => "rawConnection",
            Self::GzCon => "gzcon",
            Self::SockConn => "sockconn",
            Self::ServSockConn => "servsockconn",
        }
    }
}

/// Read/write direction capability of an R connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnDirection {
    /// Read-only access (`"r"`, `"rb"`).
    ReadOnly,
    /// Write-only access (`"w"`, `"wb"`, `"a"`, `"ab"`).
    WriteOnly,
    /// Bidirectional read and write access (`"r+"`, `"w+"`, `"a+"`).
    ReadWrite,
}

/// Write cursor and truncation disposition of an R connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnWriteDisposition {
    /// No special truncation or forced end-append (`"r"`, `"r+"`).
    Normal,
    /// Truncate existing contents to zero length on open (`"w"`, `"w+"`).
    TruncateOnOpen,
    /// Position writes at end of stream (`"a"`, `"a+"`).
    Append,
}

/// Validated R connection open-mode descriptor (`"r"`, `"w"`, `"a"`, `"rb"`, `"wb"`, `"r+"`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnOpenMode {
    /// Read/write direction.
    pub direction: ConnDirection,
    /// Write truncation/append disposition.
    pub disposition: ConnWriteDisposition,
    /// `true` for binary mode (`"rb"`, `"wb"`, `"r+b"`), `false` for text mode.
    pub binary: bool,
}

impl ConnOpenMode {
    /// Standard text read-only mode (`"r"`).
    pub const READ_TEXT: Self = Self {
        direction: ConnDirection::ReadOnly,
        disposition: ConnWriteDisposition::Normal,
        binary: false,
    };

    /// Standard text truncate-write mode (`"w"`).
    pub const WRITE_TEXT: Self = Self {
        direction: ConnDirection::WriteOnly,
        disposition: ConnWriteDisposition::TruncateOnOpen,
        binary: false,
    };

    /// Returns `true` when reading is permitted.
    ///
    /// # Returns
    /// `true` for `ReadOnly` or `ReadWrite`.
    #[must_use]
    pub const fn readable(self) -> bool {
        matches!(
            self.direction,
            ConnDirection::ReadOnly | ConnDirection::ReadWrite
        )
    }

    /// Returns `true` when writing is permitted.
    ///
    /// # Returns
    /// `true` for `WriteOnly` or `ReadWrite`.
    #[must_use]
    pub const fn writable(self) -> bool {
        matches!(
            self.direction,
            ConnDirection::WriteOnly | ConnDirection::ReadWrite
        )
    }

    /// Returns `true` when opened in append mode (`"a"`, `"ab"`, `"a+"`).
    ///
    /// # Returns
    /// `true` iff `disposition == ConnWriteDisposition::Append`.
    #[must_use]
    pub const fn append(self) -> bool {
        matches!(self.disposition, ConnWriteDisposition::Append)
    }

    /// Returns `true` when existing contents are truncated on open (`"w"`, `"wb"`, `"w+"`).
    ///
    /// # Returns
    /// `true` iff `disposition == ConnWriteDisposition::TruncateOnOpen`.
    #[must_use]
    pub const fn truncate_on_open(self) -> bool {
        matches!(self.disposition, ConnWriteDisposition::TruncateOnOpen)
    }

    /// Parses an R `open` mode string (`"r"`, `"rt"`, `"rb"`, `"w"`, `"wb"`, `"a"`, `"r+"`, etc.).
    ///
    /// # Arguments
    /// * `mode` - Non-empty R connection open mode string.
    ///
    /// # Returns
    /// Validated [`ConnOpenMode`].
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionModeViolation`] (`E1302`) if `mode` is unrecognized.
    pub fn parse(mode: &str) -> RookResult<Self> {
        match mode.trim() {
            "r" | "rt" => Ok(Self {
                direction: ConnDirection::ReadOnly,
                disposition: ConnWriteDisposition::Normal,
                binary: false,
            }),
            "rb" => Ok(Self {
                direction: ConnDirection::ReadOnly,
                disposition: ConnWriteDisposition::Normal,
                binary: true,
            }),
            "w" | "wt" => Ok(Self {
                direction: ConnDirection::WriteOnly,
                disposition: ConnWriteDisposition::TruncateOnOpen,
                binary: false,
            }),
            "wb" => Ok(Self {
                direction: ConnDirection::WriteOnly,
                disposition: ConnWriteDisposition::TruncateOnOpen,
                binary: true,
            }),
            "a" | "at" => Ok(Self {
                direction: ConnDirection::WriteOnly,
                disposition: ConnWriteDisposition::Append,
                binary: false,
            }),
            "ab" => Ok(Self {
                direction: ConnDirection::WriteOnly,
                disposition: ConnWriteDisposition::Append,
                binary: true,
            }),
            "r+" | "rt+" | "r+t" => Ok(Self {
                direction: ConnDirection::ReadWrite,
                disposition: ConnWriteDisposition::Normal,
                binary: false,
            }),
            "r+b" | "rb+" => Ok(Self {
                direction: ConnDirection::ReadWrite,
                disposition: ConnWriteDisposition::Normal,
                binary: true,
            }),
            "w+" | "wt+" | "w+t" => Ok(Self {
                direction: ConnDirection::ReadWrite,
                disposition: ConnWriteDisposition::TruncateOnOpen,
                binary: false,
            }),
            "w+b" | "wb+" => Ok(Self {
                direction: ConnDirection::ReadWrite,
                disposition: ConnWriteDisposition::TruncateOnOpen,
                binary: true,
            }),
            "a+" | "at+" | "a+t" => Ok(Self {
                direction: ConnDirection::ReadWrite,
                disposition: ConnWriteDisposition::Append,
                binary: false,
            }),
            "a+b" | "ab+" => Ok(Self {
                direction: ConnDirection::ReadWrite,
                disposition: ConnWriteDisposition::Append,
                binary: true,
            }),
            other => Err(RookError::ConnectionModeViolation {
                operation: "open",
                mode: other.to_owned(),
            }),
        }
    }

    /// Formats the canonical R mode string (`"r"`, `"rb"`, `"w"`, `"wb"`, `"a"`, `"r+"`, etc.).
    ///
    /// # Returns
    /// Canonical R mode token.
    #[must_use]
    pub const fn canonical_str(self) -> &'static str {
        match (self.direction, self.disposition, self.binary) {
            (ConnDirection::ReadOnly, _, false) => "r",
            (ConnDirection::ReadOnly, _, true) => "rb",
            (ConnDirection::WriteOnly, ConnWriteDisposition::Append, false) => "a",
            (ConnDirection::WriteOnly, ConnWriteDisposition::Append, true) => "ab",
            (
                ConnDirection::WriteOnly,
                ConnWriteDisposition::Normal | ConnWriteDisposition::TruncateOnOpen,
                false,
            ) => "w",
            (
                ConnDirection::WriteOnly,
                ConnWriteDisposition::Normal | ConnWriteDisposition::TruncateOnOpen,
                true,
            ) => "wb",
            (ConnDirection::ReadWrite, ConnWriteDisposition::Append, false) => "a+",
            (ConnDirection::ReadWrite, ConnWriteDisposition::Append, true) => "a+b",
            (ConnDirection::ReadWrite, ConnWriteDisposition::TruncateOnOpen, false) => "w+",
            (ConnDirection::ReadWrite, ConnWriteDisposition::TruncateOnOpen, true) => "w+b",
            (ConnDirection::ReadWrite, ConnWriteDisposition::Normal, false) => "r+",
            (ConnDirection::ReadWrite, ConnWriteDisposition::Normal, true) => "r+b",
        }
    }
}

/// Origin reference for `seek(con, where, origin)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeekOrigin {
    /// Offset relative to byte `0` (`"start"`).
    Start,
    /// Offset relative to current stream cursor (`"current"`).
    Current,
    /// Offset relative to current buffer end (`"end"`).
    End,
}

impl SeekOrigin {
    /// Parses R's `origin = c("start", "current", "end")` parameter.
    ///
    /// # Arguments
    /// * `s` - Origin string.
    ///
    /// # Returns
    /// Parsed [`SeekOrigin`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unrecognized `origin`.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s.trim() {
            "start" => Ok(Self::Start),
            "current" => Ok(Self::Current),
            "end" => Ok(Self::End),
            other => Err(RookError::Runtime {
                message: format!("unknown 'origin' '{other}' in seek()"),
                span: None,
            }),
        }
    }
}

/// Backing storage or external endpoint associated with a [`ConnectionRecord`].
#[derive(Debug, Clone)]
pub enum ConnectionBackend {
    /// Standard terminal stream (`stdin = 0`, `stdout = 1`, `stderr = 2`).
    StandardStream {
        /// Standard descriptor index (`0`, `1`, or `2`).
        fd: u8,
    },
    /// Virtual/OS file path with optional transparent compression (`file`, `gzfile`, `bzfile`, `xzfile`).
    VfsFile {
        /// Resolved target file path.
        path: String,
        /// Active compression codec (`None` for plain `file` / `fifo`).
        compression: CompressionKind,
    },
    /// Member inside a `.zip` archive (`unz(description, filename)`).
    ZipMember {
        /// Path to the `.zip` archive file.
        archive_path: String,
        /// Target entry path inside the `.zip` archive.
        entry_name: String,
    },
    /// Remote or `file://` URL resource (`url(description)`).
    UrlResource {
        /// Target URL string.
        url: String,
    },
    /// Subprocess command pipe (`pipe(description)`).
    CommandPipe {
        /// Shell/executable command line.
        command: String,
    },
    /// Character vector input/output buffer (`textConnection`).
    TextBuffer {
        /// Optional variable name in `target_env` updated on writes for output text connections.
        target_var: Option<String>,
        /// Optional lexical environment ID owning `target_var`.
        target_env: Option<u32>,
        /// Completed lines accumulated by an output `textConnection`.
        output_lines: Vec<String>,
        /// Unterminated partial trailing line on an output `textConnection`.
        pending_tail: String,
    },
    /// In-memory raw byte buffer (`rawConnection`).
    RawBuffer,
    /// `gzip` stream decorator wrapping an underlying [`ConnectionId`] (`gzcon`).
    GzWrapped {
        /// Underlying wrapped [`ConnectionId`].
        inner: ConnectionId,
    },
    /// Connected TCP client socket (`socketConnection`).
    TcpClient {
        /// Hostname.
        host: String,
        /// Port number.
        port: u16,
        /// Active [`HostSocketId`] once opened.
        sock: Option<HostSocketId>,
    },
    /// Listening TCP server socket (`serverSocket`).
    TcpServer {
        /// Listening port number.
        port: u16,
        /// Active [`HostServerId`].
        server: HostServerId,
    },
}

/// Summary fields returned by `summary.connection(con)` and `showConnections()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionSummary {
    /// Zero-based R connection integer (`0` = `stdin`, `1` = `stdout`, `2` = `stderr`, `3+` = user).
    pub r_number: i32,
    /// Human-readable `description` string.
    pub description: String,
    /// R `S3` subclass name (`"file"`, `"textConnection"`, etc.).
    pub class_name: &'static str,
    /// Canonical mode string (`"r"`, `"wb"`, `""` if closed).
    pub mode: &'static str,
    /// `"text"` or `"binary"`.
    pub text_or_binary: &'static str,
    /// `"opened"` or `"closed"`.
    pub opened: &'static str,
    /// `"yes"` or `"no"`.
    pub can_read: &'static str,
    /// `"yes"` or `"no"`.
    pub can_write: &'static str,
}

/// Lifecycle state of a slot inside [`ConnectionTable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnSlotState {
    /// Slot has been closed and retired (`close()`), available for generational reuse.
    Free,
    /// Slot is allocated (`open = ""`) but not yet opened for stream I/O.
    AllocatedClosed,
    /// Slot is actively open for stream I/O.
    Open,
}

impl ConnSlotState {
    /// Returns `true` when the slot is live (`AllocatedClosed` or `Open`).
    ///
    /// # Returns
    /// `true` unless `Free`.
    #[must_use]
    pub const fn is_allocated(self) -> bool {
        !matches!(self, Self::Free)
    }

    /// Returns `true` when the slot is actively open (`Open`).
    ///
    /// # Returns
    /// `true` iff `self == Self::Open`.
    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

/// Live or recycled slot inside [`ConnectionTable`].
#[derive(Debug, Clone)]
pub struct ConnectionRecord {
    /// Current non-zero slot generation counter.
    pub generation: NonZeroU32,
    /// Lifecycle state (`Free`, `AllocatedClosed`, `Open`).
    pub state: ConnSlotState,
    /// Connection `S3` subclass.
    pub subclass: ConnectionSubclass,
    /// Human-readable description (path, URL, variable name, `"stdin"`, etc.).
    pub description: String,
    /// Configured or active [`ConnOpenMode`].
    pub mode: ConnOpenMode,
    /// Backing storage / endpoint descriptor.
    pub backend: ConnectionBackend,
    /// In-memory byte buffer used by buffered files, text/raw connections, URLs, and archives.
    pub buffer: Vec<u8>,
    /// Current 0-based read/write cursor inside `buffer`.
    pub cursor: usize,
    /// `true` when `buffer` has dirty unwritten mutations needing flush to VFS/pipe/gzcon.
    pub dirty: bool,
    /// `true` when the last `readLines()` call encountered an unterminated trailing line.
    pub is_incomplete: bool,
    /// LIFO lines pushed back onto this connection via `pushBack()`.
    pub pushback_lines: Vec<String>,
    /// Declared character encoding label (`"UTF-8"`, `"latin1"`, `""`).
    pub encoding: String,
}

/// Generational connection arena managing `stdin` (`0`), `stdout` (`1`), `stderr` (`2`), and user slots.
#[derive(Debug)]
pub struct ConnectionTable {
    /// Zero-indexed slot vector (`slot = idx + 1`, `r_number = idx`).
    pub(super) slots: Vec<ConnectionRecord>,
}

impl Default for ConnectionTable {
    /// Constructs a [`ConnectionTable`] initialized with `stdin()` (`0`), `stdout()` (`1`), and `stderr()` (`2`).
    ///
    /// # Returns
    /// Initialized [`ConnectionTable`].
    fn default() -> Self {
        Self::new()
    }
}

impl ConnectionTable {
    /// `ConnectionId` for `stdin()` (`slot = 1, generation = 1`, R integer `0L`).
    pub const STDIN_ID: ConnectionId = ConnectionId::MIN;

    /// Constructs a fresh [`ConnectionTable`] pre-populated with `stdin`, `stdout`, and `stderr`.
    ///
    /// # Returns
    /// Initialized [`ConnectionTable`].
    #[must_use]
    pub fn new() -> Self {
        let gen1 = NonZeroU32::MIN;
        let ro_mode = ConnOpenMode {
            direction: ConnDirection::ReadOnly,
            disposition: ConnWriteDisposition::Normal,
            binary: false,
        };
        let wo_mode = ConnOpenMode {
            direction: ConnDirection::WriteOnly,
            disposition: ConnWriteDisposition::Normal,
            binary: false,
        };
        let mk_std = |fd: u8, desc: &str, mode: ConnOpenMode| ConnectionRecord {
            generation: gen1,
            state: ConnSlotState::Open,
            subclass: ConnectionSubclass::Terminal,
            description: desc.to_owned(),
            mode,
            backend: ConnectionBackend::StandardStream { fd },
            buffer: Vec::new(),
            cursor: 0,
            dirty: false,
            is_incomplete: false,
            pushback_lines: Vec::new(),
            encoding: "UTF-8".to_owned(),
        };
        Self {
            slots: vec![
                mk_std(0, "stdin", ro_mode),
                mk_std(1, "stdout", wo_mode),
                mk_std(2, "stderr", wo_mode),
            ],
        }
    }

    /// Returns the [`ConnectionId`] for `stdout()` (`slot = 2`, R integer `1L`).
    ///
    /// # Returns
    /// `stdout()` [`ConnectionId`].
    #[must_use]
    pub const fn stdout_id() -> ConnectionId {
        ConnectionId::new(NonZeroU32::MIN.saturating_add(1), NonZeroU32::MIN)
    }

    /// Returns the [`ConnectionId`] for `stderr()` (`slot = 3`, R integer `2L`).
    ///
    /// # Returns
    /// `stderr()` [`ConnectionId`].
    #[must_use]
    pub const fn stderr_id() -> ConnectionId {
        ConnectionId::new(NonZeroU32::MIN.saturating_add(2), NonZeroU32::MIN)
    }

    /// Converts a [`ConnectionId`] to R's 0-based connection integer (`0..=2` standard, `3+` user).
    ///
    /// # Arguments
    /// * `id` - Generational [`ConnectionId`].
    ///
    /// # Returns
    /// Zero-based R connection integer.
    #[must_use]
    pub fn r_conn_number(id: ConnectionId) -> i32 {
        i32::try_from(id.slot().get().saturating_sub(1)).unwrap_or(0)
    }

    /// Resolves a 0-based R connection integer (`getConnection(what)`) to its live [`ConnectionId`].
    ///
    /// # Arguments
    /// * `r_num` - Zero-based R connection integer (`0..`).
    ///
    /// # Returns
    /// Active [`ConnectionId`].
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) if `r_num` is negative or closed.
    pub fn resolve_r_number(&self, r_num: i32) -> RookResult<ConnectionId> {
        let raw_u32 = u32::try_from(r_num).map_err(|_| RookError::ConnectionClosedOrInvalid {
            raw_handle: 0,
            reason: "negative connection number",
        })?;
        let idx = usize::try_from(raw_u32).unwrap_or(usize::MAX);
        let Some(rec) = self.slots.get(idx) else {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: raw_u32,
                reason: "unregistered connection",
            });
        };
        if !rec.state.is_allocated() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: raw_u32,
                reason: "closed",
            });
        }
        let slot_nz = NonZeroU32::new(raw_u32.saturating_add(1)).unwrap_or(NonZeroU32::MIN);
        Ok(ConnectionId::new(slot_nz, rec.generation))
    }

    /// Allocates a new connection slot in the [`ClosedConn`] typestate.
    ///
    /// Reuses any previously closed user slot (`idx >= 3`) after bumping its generation counter.
    ///
    /// # Arguments
    /// * `meta` - `(subclass, description, initial_mode)` subclass tag, description, and default open mode.
    /// * `backend` - [`ConnectionBackend`] specification.
    /// * `initial_buffer` - Preloaded byte buffer (for `textConnection` / `rawConnection`).
    /// * `encoding` - Character encoding name.
    ///
    /// # Returns
    /// `TypedConn<ClosedConn>` wrapping the newly allocated generational [`ConnectionId`].
    pub fn alloc_closed(
        &mut self,
        meta: (ConnectionSubclass, String, ConnOpenMode),
        backend: ConnectionBackend,
        initial_buffer: Vec<u8>,
        encoding: String,
    ) -> TypedConn<ClosedConn> {
        let (subclass, description, initial_mode) = meta;
        for (idx, slot) in self.slots.iter_mut().enumerate().skip(3) {
            if !slot.state.is_allocated() {
                let next_gen = slot.generation.saturating_add(1);
                *slot = ConnectionRecord {
                    generation: next_gen,
                    state: ConnSlotState::AllocatedClosed,
                    subclass,
                    description,
                    mode: initial_mode,
                    backend,
                    buffer: initial_buffer,
                    cursor: 0,
                    dirty: false,
                    is_incomplete: false,
                    pushback_lines: Vec::new(),
                    encoding,
                };
                let raw_slot = u32::try_from(idx.saturating_add(1)).unwrap_or(4);
                let slot_nz = NonZeroU32::new(raw_slot).unwrap_or(NonZeroU32::MIN);
                return TypedConn::new_closed(ConnectionId::new(slot_nz, next_gen));
            }
        }
        let idx = self.slots.len();
        let gen1 = NonZeroU32::MIN;
        self.slots.push(ConnectionRecord {
            generation: gen1,
            state: ConnSlotState::AllocatedClosed,
            subclass,
            description,
            mode: initial_mode,
            backend,
            buffer: initial_buffer,
            cursor: 0,
            dirty: false,
            is_incomplete: false,
            pushback_lines: Vec::new(),
            encoding,
        });
        let raw_slot = u32::try_from(idx.saturating_add(1)).unwrap_or(4);
        let slot_nz = NonZeroU32::new(raw_slot).unwrap_or(NonZeroU32::MIN);
        TypedConn::new_closed(ConnectionId::new(slot_nz, gen1))
    }

    /// Borrows a live allocated [`ConnectionRecord`] after verifying both `slot` and `generation`.
    ///
    /// # Arguments
    /// * `id` - Generational [`ConnectionId`].
    ///
    /// # Returns
    /// Shared reference `&ConnectionRecord`.
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on invalid, closed, or stale handle.
    pub fn get_allocated(&self, id: ConnectionId) -> RookResult<&ConnectionRecord> {
        let raw_r = u32::try_from(Self::r_conn_number(id)).unwrap_or(0);
        let Some(rec) = self.slots.get(id.zero_index()) else {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: raw_r,
                reason: "unregistered",
            });
        };
        if rec.generation != id.generation() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: raw_r,
                reason: "generation mismatch",
            });
        }
        if !rec.state.is_allocated() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: raw_r,
                reason: "closed",
            });
        }
        Ok(rec)
    }

    /// Mutably borrows a live allocated [`ConnectionRecord`] after verifying `slot` and `generation`.
    ///
    /// # Arguments
    /// * `id` - Generational [`ConnectionId`].
    ///
    /// # Returns
    /// Mutable reference `&mut ConnectionRecord`.
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on invalid or stale handle.
    pub fn get_allocated_mut(&mut self, id: ConnectionId) -> RookResult<&mut ConnectionRecord> {
        let raw_r = u32::try_from(Self::r_conn_number(id)).unwrap_or(0);
        let Some(rec) = self.slots.get_mut(id.zero_index()) else {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: raw_r,
                reason: "unregistered",
            });
        };
        if rec.generation != id.generation() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: raw_r,
                reason: "generation mismatch",
            });
        }
        if !rec.state.is_allocated() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: raw_r,
                reason: "closed",
            });
        }
        Ok(rec)
    }

    /// Builds a [`ConnectionSummary`] for `id` (`summary.connection`).
    ///
    /// # Arguments
    /// * `id` - Active [`ConnectionId`].
    ///
    /// # Returns
    /// Populated [`ConnectionSummary`].
    ///
    /// # Errors
    /// Returns `E1301` if `id` is closed or invalid.
    pub fn summarize(&self, id: ConnectionId) -> RookResult<ConnectionSummary> {
        let rec = self.get_allocated(id)?;
        Ok(Self::summarize_record(Self::r_conn_number(id), rec))
    }

    /// Lists [`ConnectionSummary`] rows for allocated connections (`showConnections(all)`).
    ///
    /// # Arguments
    /// * `include_std_and_closed` - `true` (`all = TRUE`) to include standard streams (`0..=2`)
    ///   and closed user connections; `false` for open user connections (`>= 3`) only.
    ///
    /// # Returns
    /// Ordered vector of [`ConnectionSummary`] rows.
    #[must_use]
    pub fn list_summaries(&self, include_std_and_closed: bool) -> Vec<ConnectionSummary> {
        let start = if include_std_and_closed { 0 } else { 3 };
        let mut rows = Vec::new();
        for (idx, rec) in self.slots.iter().enumerate().skip(start) {
            if !rec.state.is_allocated() {
                continue;
            }
            if !include_std_and_closed && !rec.state.is_open() {
                continue;
            }
            let r_num = i32::try_from(idx).unwrap_or(0);
            rows.push(Self::summarize_record(r_num, rec));
        }
        rows
    }

    /// Formats one [`ConnectionRecord`] into a [`ConnectionSummary`].
    ///
    /// # Arguments
    /// * `r_number` - Zero-based R connection integer.
    /// * `rec` - Source [`ConnectionRecord`].
    ///
    /// # Returns
    /// Populated [`ConnectionSummary`].
    fn summarize_record(r_number: i32, rec: &ConnectionRecord) -> ConnectionSummary {
        let is_open = rec.state.is_open();
        let mode_str = if is_open {
            rec.mode.canonical_str()
        } else {
            ""
        };
        ConnectionSummary {
            r_number,
            description: rec.description.clone(),
            class_name: rec.subclass.as_r_class(),
            mode: mode_str,
            text_or_binary: if rec.mode.binary { "binary" } else { "text" },
            opened: if is_open { "opened" } else { "closed" },
            can_read: if is_open && rec.mode.readable() {
                "yes"
            } else {
                "no"
            },
            can_write: if is_open && rec.mode.writable() {
                "yes"
            } else {
                "no"
            },
        }
    }
}
