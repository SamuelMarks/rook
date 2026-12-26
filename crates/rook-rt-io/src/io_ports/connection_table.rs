// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Generational [`ConnectionTable`] typestate and stream operations (`rook-rt-io::io_ports::connection_table`).

use super::{
    ConnOpenMode, ConnSlotState, ConnectionBackend, ConnectionSubclass, ConnectionTable,
    HostIoBundle, HostSocketId, SeekOrigin, build_shell_command_request,
};
use crate::compression::{
    CompressionKind, auto_decompress, compress_bytes, gzip_compress, zip_extract_entry,
};
use core::num::NonZeroU32;
use rook_core::{ClosedConn, ConnectionId, ReadWriteConn, ReadableConn, TypedConn, WritableConn};
use rook_error::{RookError, RookResult};

impl ConnectionTable {
    /// Hydrates a [`ConnectionBackend::VfsFile`] byte buffer when opening under `mode`.
    ///
    /// # Arguments
    /// * `path` - Resolved VFS or host file path.
    /// * `compression` - Active [`CompressionKind`].
    /// * `mode` - Requested [`ConnOpenMode`].
    /// * `host` - Active [`HostIoBundle`].
    ///
    /// # Returns
    /// Loaded (and optionally decompressed) initial file bytes.
    ///
    /// # Errors
    /// Propagates host VFS read/write or decompression failures.
    fn hydrate_vfs_file_on_open(
        path: &str,
        compression: CompressionKind,
        mode: ConnOpenMode,
        host: &mut HostIoBundle,
    ) -> RookResult<Vec<u8>> {
        if mode.truncate_on_open() {
            host.vfs.write_file(path, &[], false)?;
            return Ok(Vec::new());
        }
        if mode.append() && host.vfs.metadata(path).is_none() {
            host.vfs.write_file(path, &[], false)?;
            return Ok(Vec::new());
        }
        let raw = host.vfs.read_file(path)?;
        if compression == CompressionKind::None {
            Ok(raw)
        } else {
            auto_decompress(&raw)
        }
    }

    /// Hydrates initial byte buffer or live TCP socket when opening `backend` under `mode`.
    ///
    /// # Arguments
    /// * `backend` - Snapshot of the connection's [`ConnectionBackend`].
    /// * `mode` - Requested [`ConnOpenMode`].
    /// * `host` - Active [`HostIoBundle`].
    ///
    /// # Returns
    /// Pair `(optional_loaded_buffer, optional_connected_socket)`.
    ///
    /// # Errors
    /// Propagates mode violations (`E1302`), `WASM` `E0908`, or host `Io` errors.
    fn hydrate_backend_on_open(
        &self,
        backend: &ConnectionBackend,
        mode: ConnOpenMode,
        host: &mut HostIoBundle,
    ) -> RookResult<(Option<Vec<u8>>, Option<HostSocketId>)> {
        match backend {
            ConnectionBackend::VfsFile { path, compression } => {
                let decoded = Self::hydrate_vfs_file_on_open(path, *compression, mode, host)?;
                Ok((Some(decoded), None))
            }
            ConnectionBackend::ZipMember {
                archive_path,
                entry_name,
            } => {
                if mode.writable() {
                    return Err(RookError::ConnectionModeViolation {
                        operation: "write",
                        mode: mode.canonical_str().to_owned(),
                    });
                }
                let zip_bytes = host.vfs.read_file(archive_path)?;
                Ok((Some(zip_extract_entry(&zip_bytes, entry_name)?), None))
            }
            ConnectionBackend::UrlResource { url } => {
                if mode.writable() {
                    return Err(RookError::ConnectionModeViolation {
                        operation: "write",
                        mode: mode.canonical_str().to_owned(),
                    });
                }
                Ok((Some(host.sockets.fetch_url(url, host.vfs.as_ref())?), None))
            }
            ConnectionBackend::CommandPipe { command } => {
                if mode.readable() && !mode.writable() {
                    let req = build_shell_command_request(command, &host.vfs.getcwd(), None);
                    let res = host.process.spawn_process(&req)?;
                    return Ok((Some(res.stdout), None));
                }
                Ok((None, None))
            }
            ConnectionBackend::GzWrapped { inner } => {
                let inner_rec = self.get_allocated(*inner)?;
                if inner_rec.mode.readable() {
                    let rem = inner_rec
                        .buffer
                        .get(inner_rec.cursor..)
                        .unwrap_or(&[])
                        .to_vec();
                    return Ok((Some(auto_decompress(&rem)?), None));
                }
                Ok((None, None))
            }
            ConnectionBackend::TcpClient {
                host: h,
                port,
                sock,
            } => {
                if sock.is_none() {
                    return Ok((None, Some(host.sockets.connect_socket(h, *port)?)));
                }
                Ok((None, None))
            }
            ConnectionBackend::StandardStream { .. }
            | ConnectionBackend::TextBuffer { .. }
            | ConnectionBackend::RawBuffer
            | ConnectionBackend::TcpServer { .. } => Ok((None, None)),
        }
    }

    /// Opens an allocated closed connection `closed` under `mode` (`open(con, open = mode)`).
    ///
    /// # Arguments
    /// * `closed` - [`TypedConn<ClosedConn>`] handle.
    /// * `mode` - Validated [`ConnOpenMode`].
    /// * `host` - Active [`HostIoBundle`].
    ///
    /// # Returns
    /// `Ok(())` once opened.
    ///
    /// # Errors
    /// Propagates stale handle (`E1301`), already-open mode conflict (`E1302`), `WASM` `E0908`,
    /// or host `Io` errors.
    pub fn open_typed(
        &mut self,
        closed: TypedConn<ClosedConn>,
        mode: ConnOpenMode,
        host: &mut HostIoBundle,
    ) -> RookResult<()> {
        let id = closed.id();
        let backend_snapshot = {
            let rec = self.get_allocated(id)?;
            if rec.state.is_open() {
                return Err(RookError::ConnectionModeViolation {
                    operation: "open",
                    mode: rec.mode.canonical_str().to_owned(),
                });
            }
            rec.backend.clone()
        };

        let (loaded_buf, connected_sock) =
            self.hydrate_backend_on_open(&backend_snapshot, mode, host)?;

        let _ = self.get_allocated_mut(id).map(|rec| {
            if let Some(buf) = loaded_buf {
                let cur = if mode.append() { buf.len() } else { 0 };
                rec.buffer = buf;
                rec.cursor = cur;
            } else if mode.truncate_on_open() {
                rec.buffer.clear();
                rec.cursor = 0;
            } else if mode.append() {
                rec.cursor = rec.buffer.len();
            }
            if let (ConnectionBackend::TcpClient { sock, .. }, Some(s)) =
                (&mut rec.backend, connected_sock)
            {
                *sock = Some(s);
            }
            rec.mode = mode;
            rec.state = ConnSlotState::Open;
        });
        Ok(())
    }

    /// Validates that `id` is open and readable, returning a [`TypedConn<ReadableConn>`] witness.
    ///
    /// # Arguments
    /// * `id` - Candidate [`ConnectionId`].
    ///
    /// # Returns
    /// Validated [`TypedConn<ReadableConn>`].
    ///
    /// # Errors
    /// Returns `E1301` if closed/stale or `E1302` if write-only.
    pub fn require_readable(&self, id: ConnectionId) -> RookResult<TypedConn<ReadableConn>> {
        let rec = self.get_allocated(id)?;
        if !rec.state.is_open() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: u32::try_from(Self::r_conn_number(id)).unwrap_or(0),
                reason: "connection is not open",
            });
        }
        if !rec.mode.readable() {
            return Err(RookError::ConnectionModeViolation {
                operation: "read",
                mode: rec.mode.canonical_str().to_owned(),
            });
        }
        Ok(TypedConn::new_closed(id).open_read())
    }

    /// Validates that `id` is open and writable, returning a [`TypedConn<WritableConn>`] witness.
    ///
    /// # Arguments
    /// * `id` - Candidate [`ConnectionId`].
    ///
    /// # Returns
    /// Validated [`TypedConn<WritableConn>`].
    ///
    /// # Errors
    /// Returns `E1301` if closed/stale or `E1302` if read-only.
    pub fn require_writable(&self, id: ConnectionId) -> RookResult<TypedConn<WritableConn>> {
        let rec = self.get_allocated(id)?;
        if !rec.state.is_open() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: u32::try_from(Self::r_conn_number(id)).unwrap_or(0),
                reason: "connection is not open",
            });
        }
        if !rec.mode.writable() {
            return Err(RookError::ConnectionModeViolation {
                operation: "write",
                mode: rec.mode.canonical_str().to_owned(),
            });
        }
        Ok(TypedConn::new_closed(id).open_write())
    }

    /// Validates that `id` is open for both reading and writing (`"r+"` / `"w+"` / `"a+"`).
    ///
    /// # Arguments
    /// * `id` - Candidate [`ConnectionId`].
    ///
    /// # Returns
    /// Validated [`TypedConn<ReadWriteConn>`].
    ///
    /// # Errors
    /// Returns `E1301` if closed/stale or `E1302` if not bidirectional.
    pub fn require_read_write(&self, id: ConnectionId) -> RookResult<TypedConn<ReadWriteConn>> {
        let rec = self.get_allocated(id)?;
        if !rec.state.is_open() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: u32::try_from(Self::r_conn_number(id)).unwrap_or(0),
                reason: "connection is not open",
            });
        }
        if !rec.mode.readable() || !rec.mode.writable() {
            return Err(RookError::ConnectionModeViolation {
                operation: "read/write",
                mode: rec.mode.canonical_str().to_owned(),
            });
        }
        Ok(TypedConn::new_closed(id).open_read_write())
    }

    /// Reads raw bytes from a validated [`TypedConn<ReadableConn>`].
    ///
    /// # Arguments
    /// * `conn` - Read-validated connection handle.
    /// * `max_bytes` - `Some(limit)` for bounded reads, or `None` to drain until EOF.
    /// * `host` - Active [`HostIoBundle`] (for live TCP sockets).
    ///
    /// # Returns
    /// Read byte vector.
    ///
    /// # Errors
    /// Propagates stale handle or socket read failures.
    pub fn read_bytes(
        &mut self,
        conn: TypedConn<ReadableConn>,
        max_bytes: Option<usize>,
        host: &mut HostIoBundle,
    ) -> RookResult<Vec<u8>> {
        let rec = self.get_allocated_mut(conn.id())?;
        if let ConnectionBackend::TcpClient {
            sock: Some(sock_id),
            ..
        } = rec.backend
        {
            return host
                .sockets
                .socket_read(sock_id, max_bytes.unwrap_or(65_536));
        }
        let avail = rec.buffer.len().saturating_sub(rec.cursor);
        let take = max_bytes.map_or(avail, |m| avail.min(m));
        let end = rec.cursor.saturating_add(take);
        let out = rec.buffer.get(rec.cursor..end).unwrap_or(&[]).to_vec();
        rec.cursor = end;
        Ok(out)
    }

    /// Reads up to `max_lines` text lines from `conn`, stripping `\r\n` and `\n`.
    ///
    /// Drains any LIFO `pushBack()` lines before consuming the underlying stream buffer.
    ///
    /// # Arguments
    /// * `conn` - Read-validated connection handle.
    /// * `max_lines` - Optional maximum line count (`None` reads all remaining lines).
    /// * `skip_nul` - `true` to strip embedded `'\0'` bytes instead of truncating.
    /// * `host` - Active [`HostIoBundle`].
    ///
    /// # Returns
    /// Pair `(lines, final_line_was_incomplete)`.
    ///
    /// # Errors
    /// Propagates socket read or invalid handle errors.
    pub fn read_lines(
        &mut self,
        conn: TypedConn<ReadableConn>,
        max_lines: Option<usize>,
        skip_nul: bool,
        host: &mut HostIoBundle,
    ) -> RookResult<(Vec<String>, bool)> {
        if max_lines == Some(0) {
            return Ok((Vec::new(), false));
        }
        let rec = self.get_allocated_mut(conn.id())?;
        if let ConnectionBackend::TcpClient {
            sock: Some(sock_id),
            ..
        } = rec.backend
        {
            let chunk = host.sockets.socket_read(sock_id, 65_536)?;
            rec.buffer.extend_from_slice(&chunk);
        }

        let mut lines = Vec::new();
        while !rec.pushback_lines.is_empty() && max_lines.is_none_or(|lim| lines.len() < lim) {
            lines.push(rec.pushback_lines.pop().unwrap_or_default());
        }
        let mut incomplete = false;
        while rec.cursor < rec.buffer.len() && max_lines.is_none_or(|lim| lines.len() < lim) {
            let rem = rec.buffer.get(rec.cursor..).unwrap_or(&[]);
            let (raw_line, consumed, had_newline) =
                rem.iter()
                    .position(|&b| b == b'\n')
                    .map_or((rem, rem.len(), false), |nl_pos| {
                        let raw_prefix = rem.get(..nl_pos).unwrap_or(&[]);
                        let line_slice = raw_prefix.strip_suffix(b"\r").unwrap_or(raw_prefix);
                        (line_slice, nl_pos.saturating_add(1), true)
                    });
            rec.cursor = rec.cursor.saturating_add(consumed);
            let cleaned: Vec<u8> = if skip_nul {
                raw_line.iter().copied().filter(|&b| b != 0).collect()
            } else {
                let end_nul = raw_line
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(raw_line.len());
                raw_line.get(..end_nul).unwrap_or(&[]).to_vec()
            };
            lines.push(String::from_utf8_lossy(&cleaned).into_owned());
            if !had_newline {
                incomplete = true;
            }
        }
        rec.is_incomplete = incomplete;
        Ok((lines, incomplete))
    }

    /// Writes `data` to a validated [`TypedConn<WritableConn>`].
    ///
    /// Updates `TextBuffer` completed lines incrementally so live output `textConnection`
    /// variables stay synchronized.
    ///
    /// # Arguments
    /// * `conn` - Write-validated connection handle.
    /// * `data` - Payload bytes to write.
    /// * `host` - Active [`HostIoBundle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates socket write or invalid handle errors.
    pub fn write_bytes(
        &mut self,
        conn: TypedConn<WritableConn>,
        data: &[u8],
        host: &mut HostIoBundle,
    ) -> RookResult<()> {
        let rec = self.get_allocated_mut(conn.id())?;
        if let ConnectionBackend::TcpClient {
            sock: Some(sock_id),
            ..
        } = rec.backend
        {
            let _ = host.sockets.socket_write(sock_id, data)?;
            return Ok(());
        }

        if rec.mode.append() {
            rec.cursor = rec.buffer.len();
        }
        let needed_end = rec.cursor.saturating_add(data.len());
        if needed_end > rec.buffer.len() {
            rec.buffer.resize(needed_end, 0);
        }
        let _ = rec
            .buffer
            .get_mut(rec.cursor..needed_end)
            .map(|dest| dest.copy_from_slice(data));
        rec.cursor = needed_end;
        rec.dirty = true;

        if let ConnectionBackend::TextBuffer {
            output_lines,
            pending_tail,
            ..
        } = &mut rec.backend
        {
            let text = String::from_utf8_lossy(data);
            for ch in text.chars() {
                if ch == '\n' {
                    let finished = pending_tail.trim_end_matches('\r').to_owned();
                    output_lines.push(finished);
                    pending_tail.clear();
                } else {
                    pending_tail.push(ch);
                }
            }
        }
        Ok(())
    }

    /// Flushes any dirty write buffer on `id` to its `VfsFile`, `CommandPipe`, or `GzWrapped` target.
    ///
    /// # Arguments
    /// * `id` - Active [`ConnectionId`].
    /// * `host` - Active [`HostIoBundle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates closed-connection (`E1301`) or host write/subprocess errors.
    pub fn flush(&mut self, id: ConnectionId, host: &mut HostIoBundle) -> RookResult<()> {
        let (is_open, dirty, backend, buf_copy) = {
            let rec = self.get_allocated(id)?;
            (
                rec.state.is_open(),
                rec.dirty,
                rec.backend.clone(),
                rec.buffer.clone(),
            )
        };
        if !is_open {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: u32::try_from(Self::r_conn_number(id)).unwrap_or(0),
                reason: "connection is not open",
            });
        }
        if !dirty {
            return Ok(());
        }
        match backend {
            ConnectionBackend::VfsFile { path, compression } => {
                let encoded = compress_bytes(compression, &buf_copy);
                host.vfs.write_file(&path, &encoded, false)?;
            }
            ConnectionBackend::CommandPipe { command } => {
                let req = build_shell_command_request(&command, &host.vfs.getcwd(), Some(buf_copy));
                let _ = host.process.spawn_process(&req)?;
            }
            ConnectionBackend::GzWrapped { inner } => {
                let gz_bytes = gzip_compress(&buf_copy);
                let inner_w = self.require_writable(inner)?;
                self.write_bytes(inner_w, &gz_bytes, host)?;
                self.flush(inner, host)?;
            }
            ConnectionBackend::StandardStream { .. }
            | ConnectionBackend::ZipMember { .. }
            | ConnectionBackend::UrlResource { .. }
            | ConnectionBackend::TextBuffer { .. }
            | ConnectionBackend::RawBuffer
            | ConnectionBackend::TcpClient { .. }
            | ConnectionBackend::TcpServer { .. } => {}
        }
        let _ = self.get_allocated_mut(id).map(|rec| rec.dirty = false);
        Ok(())
    }

    /// Returns `true` when `id` supports random-access `seek()` and `truncate()`.
    ///
    /// # Arguments
    /// * `id` - Candidate [`ConnectionId`].
    ///
    /// # Returns
    /// `Ok(true)` for seekable file and raw connections, `Ok(false)` otherwise.
    ///
    /// # Errors
    /// Returns `E1301` if `id` is invalid or closed.
    pub fn is_seekable(&self, id: ConnectionId) -> RookResult<bool> {
        let rec = self.get_allocated(id)?;
        Ok(matches!(
            rec.subclass,
            ConnectionSubclass::File | ConnectionSubclass::RawConnection
        ))
    }

    /// Queries and optionally repositions the byte cursor of `id` (`seek(con, where, origin)`).
    ///
    /// # Arguments
    /// * `id` - Open [`ConnectionId`].
    /// * `where_pos` - `Some(offset)` to reposition, or `None` (`where = NA`) to query only.
    /// * `origin` - [`SeekOrigin`] anchor (`Start`, `Current`, `End`).
    ///
    /// # Returns
    /// Previous 0-based byte offset `u64` prior to repositioning.
    ///
    /// # Errors
    /// Returns `E1301` if closed, or `E1302` if `id` is not seekable or target `< 0`.
    pub fn seek(
        &mut self,
        id: ConnectionId,
        where_pos: Option<i64>,
        origin: SeekOrigin,
    ) -> RookResult<u64> {
        let rec = self.get_allocated_mut(id)?;
        if !matches!(
            rec.subclass,
            ConnectionSubclass::File | ConnectionSubclass::RawConnection
        ) {
            return Err(RookError::ConnectionModeViolation {
                operation: "seek",
                mode: rec.mode.canonical_str().to_owned(),
            });
        }
        if !rec.state.is_open() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: u32::try_from(Self::r_conn_number(id)).unwrap_or(0),
                reason: "connection is not open",
            });
        }
        let prev = u64::try_from(rec.cursor).unwrap_or(0);
        if let Some(delta) = where_pos {
            let base: i64 = match origin {
                SeekOrigin::Start => 0,
                SeekOrigin::Current => i64::try_from(rec.cursor).unwrap_or(0),
                SeekOrigin::End => i64::try_from(rec.buffer.len()).unwrap_or(0),
            };
            let target = base.checked_add(delta).unwrap_or(-1);
            let Ok(new_cur) = usize::try_from(target) else {
                return Err(RookError::ConnectionModeViolation {
                    operation: "seek",
                    mode: rec.mode.canonical_str().to_owned(),
                });
            };
            rec.cursor = new_cur.min(rec.buffer.len());
        }
        Ok(prev)
    }

    /// Truncates a writable seekable connection at its current cursor (`truncate(con)`).
    ///
    /// # Arguments
    /// * `id` - Open writable seekable [`ConnectionId`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns `E1301` if closed or `E1302` if read-only or non-seekable.
    pub fn truncate(&mut self, id: ConnectionId) -> RookResult<()> {
        let rec = self.get_allocated_mut(id)?;
        if !rec.state.is_open() {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: u32::try_from(Self::r_conn_number(id)).unwrap_or(0),
                reason: "connection is not open",
            });
        }
        if !rec.mode.writable()
            || !matches!(
                rec.subclass,
                ConnectionSubclass::File | ConnectionSubclass::RawConnection
            )
        {
            return Err(RookError::ConnectionModeViolation {
                operation: "truncate",
                mode: rec.mode.canonical_str().to_owned(),
            });
        }
        let cur = rec.cursor;
        rec.buffer.truncate(cur);
        rec.dirty = true;
        Ok(())
    }

    /// Closes a user connection (`close(con)`), flushing writes, releasing sockets, and retiring the slot.
    ///
    /// Standard streams (`stdin`, `stdout`, `stderr`) cannot be closed by user code (`E1302`).
    ///
    /// # Arguments
    /// * `id` - Generational [`ConnectionId`] to close.
    /// * `host` - Active [`HostIoBundle`].
    ///
    /// # Returns
    /// Retired `TypedConn<ClosedConn>` witness.
    ///
    /// # Errors
    /// Returns `E1301` if already closed/stale, `E1302` for standard streams, or flush I/O errors.
    pub fn close(
        &mut self,
        id: ConnectionId,
        host: &mut HostIoBundle,
    ) -> RookResult<TypedConn<ClosedConn>> {
        if id.slot().get() <= 3 {
            return Err(RookError::ConnectionModeViolation {
                operation: "close",
                mode: "terminal".to_owned(),
            });
        }
        let (was_open, backend) = {
            let rec = self.get_allocated_mut(id)?;
            if let ConnectionBackend::TextBuffer {
                output_lines,
                pending_tail,
                ..
            } = &mut rec.backend
                && !pending_tail.is_empty()
            {
                output_lines.push(core::mem::take(pending_tail));
            }
            (rec.state.is_open(), rec.backend.clone())
        };
        if was_open {
            self.flush(id, host)?;
        }
        match backend {
            ConnectionBackend::TcpClient {
                sock: Some(sock_id),
                ..
            } => host.sockets.close_socket(sock_id),
            ConnectionBackend::TcpServer { server, .. } => host.sockets.close_server(server),
            ConnectionBackend::StandardStream { .. }
            | ConnectionBackend::VfsFile { .. }
            | ConnectionBackend::ZipMember { .. }
            | ConnectionBackend::UrlResource { .. }
            | ConnectionBackend::CommandPipe { .. }
            | ConnectionBackend::TextBuffer { .. }
            | ConnectionBackend::RawBuffer
            | ConnectionBackend::GzWrapped { .. }
            | ConnectionBackend::TcpClient { sock: None, .. } => {}
        }
        let _ = self
            .get_allocated_mut(id)
            .map(|rec| rec.state = ConnSlotState::Free);
        Ok(TypedConn::new_closed(id))
    }

    /// Closes all active user connections (`>= 3`) (`closeAllConnections()`).
    ///
    /// # Arguments
    /// * `host` - Active [`HostIoBundle`].
    ///
    /// # Returns
    /// Count of closed user connections.
    pub fn close_all_user_connections(&mut self, host: &mut HostIoBundle) -> usize {
        let live_ids: Vec<ConnectionId> = self
            .slots
            .iter()
            .enumerate()
            .skip(3)
            .filter(|(_, r)| r.state.is_allocated())
            .map(|(idx, r)| {
                let raw = u32::try_from(idx.saturating_add(1)).unwrap_or(1);
                let slot = NonZeroU32::new(raw).unwrap_or(NonZeroU32::MIN);
                ConnectionId::new(slot, r.generation)
            })
            .collect();
        let mut count: usize = 0;
        for id in live_ids {
            let _ = self.close(id, host);
            count = count.saturating_add(1);
        }
        count
    }
}
