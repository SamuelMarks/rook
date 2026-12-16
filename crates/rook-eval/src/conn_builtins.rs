// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 connection constructors, stream lifecycle, and `sink` diversions.
//!
//! Bridges generational [`rook_core::ConnectionId`] handles and [`rook_rt::ConnectionTable`] into
//! R `"connection"` S3 objects across standard streams, files, memory streams, compressed streams,
//! and TCP sockets.

use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_list_elems, to_raw_vec};
use crate::value::{AtomicStorage, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use rook_core::{ConnectionId, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt::{
    CompressionKind, ConnDirection, ConnOpenMode, ConnWriteDisposition, ConnectionBackend,
    ConnectionSubclass, ConnectionSummary, ConnectionTable, HostServerId, SeekOrigin,
    auto_decompress, compress_bytes, decompress_bytes,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Custom R attribute key storing the [`ConnectionId`] generation word on `"connection"` objects.
pub const CONN_GEN_ATTR: &str = ".rook_conn_gen";

/// Active output diversion frame pushed onto [`Vm::output_sinks`] by `sink()` or `capture.output()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputSinkEntry {
    /// Target writable [`ConnectionId`].
    pub conn: ConnectionId,
    /// When `true`, output is written both to `conn` and to the underlying console `Vm::stdout`.
    pub split: bool,
    /// When `true`, `sink(NULL)` automatically closes `conn` (created when `sink("path.txt")` opened a file).
    pub close_on_pop: bool,
}

/// Guard disposition returned when opening a temporary or pre-existing connection for a single I/O call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopedConn {
    /// Active open [`ConnectionId`].
    pub id: ConnectionId,
    /// `true` if the connection was opened specifically for this call and must be closed upon exit.
    pub close_after: bool,
}

/// Wraps a [`ConnectionId`] and [`ConnectionSubclass`] into an R `integer(1)` S3 `c("<subclass>", "connection")` object.
///
/// # Arguments
/// * `id` - Generational [`ConnectionId`].
/// * `subclass` - Specific [`ConnectionSubclass`].
///
/// # Returns
/// Classed `"connection"` [`RVal`].
#[must_use]
pub fn make_connection_rval(id: ConnectionId, subclass: ConnectionSubclass) -> RVal {
    let r_num = ConnectionTable::r_conn_number(id);
    let gen_i32 = i32::try_from(id.generation().get()).unwrap_or(1);
    let mut custom = BTreeMap::new();
    custom.insert(
        CONN_GEN_ATTR.to_owned(),
        RVal::scalar_int(RInteger::from_finite_i32(gen_i32).unwrap_or(RInteger::ONE)),
    );
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![
            RInteger::from_finite_i32(r_num).unwrap_or(RInteger::ZERO),
        ]),
        RAttrs {
            class: Some(vec![
                subclass.as_r_class().to_owned(),
                "connection".to_owned(),
            ]),
            custom,
            ..RAttrs::default()
        },
    )))
}

/// Extracts a scalar string argument from `args` by `tag` or `pos`, returning `default` if absent.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Parameter name.
/// * `pos` - 0-based positional index.
/// * `default` - Fallback string slice when omitted.
///
/// # Returns
/// Extracted `String`.
///
/// # Errors
/// Propagates character coercion or empty-vector errors.
pub fn opt_str_arg(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: &str,
) -> FlowResult<String> {
    let Some(val) = Vm::arg_by_tag_or_pos(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    else {
        return Ok(default.to_owned());
    };
    let chrs = to_chr_vec(val)?;
    chrs.first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err(format!("invalid '{tag}' argument")).into())
}

/// Extracts a boolean flag from `args` by `tag` or `pos`, returning `default` if absent.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Parameter name.
/// * `pos` - 0-based positional index.
/// * `default` - Fallback boolean when omitted.
///
/// # Returns
/// Validated `bool`.
///
/// # Errors
/// Propagates non-scalar or `NA` logical condition errors.
pub fn opt_bool_arg(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: bool,
) -> FlowResult<bool> {
    let Some(val) = Vm::arg_by_tag_or_pos(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    else {
        return Ok(default);
    };
    vm.eval_scalar_cond(val)
}

/// Returns `true` when `name` is handled by [`Vm::eval_conn_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is a Phase 6.1 connection, `sink`, or codec builtin.
#[must_use]
pub fn is_conn_builtin(name: &str) -> bool {
    matches!(
        name,
        "stdin"
            | "stdout"
            | "stderr"
            | "file"
            | "gzfile"
            | "bzfile"
            | "xzfile"
            | "fifo"
            | "unz"
            | "url"
            | "pipe"
            | "textConnection"
            | "textConnectionValue"
            | "rawConnection"
            | "rawConnectionValue"
            | "gzcon"
            | "memCompress"
            | "memDecompress"
            | "socketConnection"
            | "serverSocket"
            | "socketAccept"
            | "socketSelect"
            | "open"
            | "open.connection"
            | "close"
            | "close.connection"
            | "isOpen"
            | "isIncomplete"
            | "isSeekable"
            | "flush"
            | "flush.connection"
            | "seek"
            | "seek.connection"
            | "truncate"
            | "truncate.connection"
            | "pushBack"
            | "pushBackLength"
            | "summary.connection"
            | "print.connection"
            | "showConnections"
            | "getConnection"
            | "closeAllConnections"
            | "sink"
            | "sink.number"
            | "capture.output"
    )
}

impl Vm {
    /// Routes standard output `text` through active [`Self::output_sinks`] (or directly into [`Self::stdout`]).
    ///
    /// # Arguments
    /// * `text` - UTF-8 output chunk to emit.
    pub fn emit_stdout_str(&mut self, text: &str) {
        if let Some(&top) = self.output_sinks.last() {
            if let Ok(wconn) = self.connections.require_writable(top.conn) {
                let _ = self
                    .connections
                    .write_bytes(wconn, text.as_bytes(), &mut self.io_host);
                let _ = self.connections.flush(top.conn, &mut self.io_host);
                self.sync_text_connection_var(top.conn);
            }
            if top.split {
                self.stdout.push_str(text);
            }
        } else {
            self.stdout.push_str(text);
        }
    }

    /// Routes diagnostic message/warning `text` into [`Self::message_sink`] when diverted.
    ///
    /// # Arguments
    /// * `text` - UTF-8 diagnostic message text.
    ///
    /// # Returns
    /// `true` if diverted into an active message sink connection, `false` otherwise.
    pub fn emit_message_str(&mut self, text: &str) -> bool {
        let Some(cid) = self.message_sink else {
            return false;
        };
        if let Ok(wconn) = self.connections.require_writable(cid) {
            let _ = self
                .connections
                .write_bytes(wconn, text.as_bytes(), &mut self.io_host);
            let _ = self.connections.flush(cid, &mut self.io_host);
            self.sync_text_connection_var(cid);
            return true;
        }
        false
    }

    /// Synchronizes an output `textConnection`'s accumulated lines into its bound lexical variable.
    ///
    /// # Arguments
    /// * `id` - Candidate [`ConnectionId`].
    pub fn sync_text_connection_var(&mut self, id: ConnectionId) {
        let sync_payload = self.connections.get_allocated(id).ok().and_then(|rec| {
            if let ConnectionBackend::TextBuffer {
                target_var: Some(vname),
                target_env: Some(teid),
                output_lines,
                ..
            } = &rec.backend
            {
                let elems: Vec<Option<String>> = output_lines.iter().cloned().map(Some).collect();
                Some((*teid, vname.clone(), elems))
            } else {
                None
            }
        });
        if let Some((teid, vname, elems)) = sync_payload {
            self.set_var(teid, vname, RVal::chr_vec(elems));
        }
    }

    /// Resolves an R `"connection"` object (or integer connection descriptor) to a validated [`ConnectionId`].
    ///
    /// # Arguments
    /// * `val` - Connection [`RVal`].
    ///
    /// # Returns
    /// Validated [`ConnectionId`].
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on invalid, closed, or stale-generation handle.
    pub fn resolve_connection_rval(&self, val: &RVal) -> RookResult<ConnectionId> {
        let mut warns = Vec::new();
        let ints =
            to_int_vec(val, &mut warns).map_err(|_| RookError::ConnectionClosedOrInvalid {
                raw_handle: 0,
                reason: "non-integer connection argument",
            })?;
        let Some(r_num) = ints.first().and_then(|i| i.to_finite_i32()) else {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: 0,
                reason: "empty or NA connection descriptor",
            });
        };
        let Ok(raw_r) = u32::try_from(r_num) else {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: 0,
                reason: "negative connection descriptor",
            });
        };
        let gen_cid = val
            .attrs()
            .and_then(|a| a.custom.get(CONN_GEN_ATTR))
            .and_then(|gv| to_int_vec(gv, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .and_then(|g| u32::try_from(g).ok())
            .and_then(|gu| ConnectionId::from_raw_parts(raw_r.saturating_add(1), gu));
        if let Some(cid) = gen_cid {
            let _ = self.connections.get_allocated(cid)?;
            return Ok(cid);
        }
        self.connections.resolve_r_number(r_num)
    }

    /// Resolves an R `"connection"` [`RVal`] to `(ConnectionId, &ConnectionRecord)` in a single lookup.
    ///
    /// # Arguments
    /// * `val` - Connection [`RVal`].
    ///
    /// # Returns
    /// Pair `(ConnectionId, &ConnectionRecord)`.
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on invalid, closed, or stale handle.
    pub fn resolve_connection_rec(
        &self,
        val: &RVal,
    ) -> RookResult<(ConnectionId, &rook_rt::ConnectionRecord)> {
        self.resolve_connection_rval(val)
            .and_then(|cid| self.connections.get_allocated(cid).map(|rec| (cid, rec)))
    }

    /// Resolves an R `"connection"` [`RVal`] to `(ConnectionId, &mut ConnectionRecord)` in a single lookup.
    ///
    /// # Arguments
    /// * `val` - Connection [`RVal`].
    ///
    /// # Returns
    /// Pair `(ConnectionId, &mut ConnectionRecord)`.
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on invalid, closed, or stale handle.
    pub fn resolve_connection_rec_mut(
        &mut self,
        val: &RVal,
    ) -> RookResult<(ConnectionId, &mut rook_rt::ConnectionRecord)> {
        self.resolve_connection_rval(val).and_then(|cid| {
            self.connections
                .get_allocated_mut(cid)
                .map(|rec| (cid, rec))
        })
    }

    /// Opens a temporary connection for a `character(1)` path (or opens an unopened connection) for single-call I/O.
    ///
    /// # Arguments
    /// * `con_arg` - Filename string or `"connection"` [`RVal`].
    /// * `default_mode` - Mode string (`"r"`, `"rb"`, `"w"`, `"wb"`, `"a"`) used if a path or closed connection is supplied.
    ///
    /// # Returns
    /// [`ScopedConn`] pairing the open [`ConnectionId`] with `close_after`.
    ///
    /// # Errors
    /// Propagates path, mode, or connection open errors.
    pub fn acquire_scoped_conn(
        &mut self,
        con_arg: &RVal,
        default_mode: &str,
    ) -> RookResult<ScopedConn> {
        if matches!(con_arg.typeof_str(), "character") {
            let chrs = to_chr_vec(con_arg).unwrap_or_default();
            let path_str = chrs
                .first()
                .cloned()
                .flatten()
                .ok_or_else(|| rt_err("invalid 'file' / 'con' path"))?;
            if path_str.is_empty() {
                let std_id = if default_mode.starts_with('r') {
                    ConnectionTable::STDIN_ID
                } else {
                    ConnectionTable::stdout_id()
                };
                return Ok(ScopedConn {
                    id: std_id,
                    close_after: false,
                });
            }
            let mode = ConnOpenMode::parse(default_mode).unwrap_or(ConnOpenMode::READ_TEXT);
            let resolved = self.io_host.vfs.resolve_path(&path_str);
            let comp = if mode.readable()
                && std::path::Path::new(&path_str)
                    .extension()
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("gz")
                            || ext.eq_ignore_ascii_case("bz2")
                            || ext.eq_ignore_ascii_case("xz")
                    }) {
                CompressionKind::Gzip
            } else {
                CompressionKind::None
            };
            let sub = if comp == CompressionKind::None {
                ConnectionSubclass::File
            } else {
                ConnectionSubclass::GzFile
            };
            let closed = self.connections.alloc_closed(
                sub,
                path_str,
                mode,
                ConnectionBackend::VfsFile {
                    path: resolved,
                    compression: comp,
                },
                Vec::new(),
                "UTF-8".to_owned(),
            );
            self.connections
                .open_typed(closed, mode, &mut self.io_host)?;
            return Ok(ScopedConn {
                id: closed.id(),
                close_after: true,
            });
        }

        let (cid, is_open) = {
            let (id, rec) = self.resolve_connection_rec(con_arg)?;
            (id, rec.state.is_open())
        };
        if is_open {
            Ok(ScopedConn {
                id: cid,
                close_after: false,
            })
        } else {
            let mode = ConnOpenMode::parse(default_mode).unwrap_or(ConnOpenMode::READ_TEXT);
            self.connections.open_typed(
                rook_core::TypedConn::new_closed(cid),
                mode,
                &mut self.io_host,
            )?;
            Ok(ScopedConn {
                id: cid,
                close_after: true,
            })
        }
    }

    /// Releases a [`ScopedConn`] if `scoped.close_after` is `true`, syncing any `textConnection` target variable.
    ///
    /// # Arguments
    /// * `scoped` - [`ScopedConn`] acquired via [`Self::acquire_scoped_conn`].
    pub fn release_scoped_conn(&mut self, scoped: ScopedConn) {
        self.sync_text_connection_var(scoped.id);
        if scoped.close_after {
            let _ = self.connections.close(scoped.id, &mut self.io_host);
        }
    }

    /// Dispatches Phase 6.1 connection, stream, `sink`, and compression builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E1301`/`E1302`/`E0908` or host I/O errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_conn_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "stdin" => Ok(EvalOutput::vis(make_connection_rval(
                ConnectionTable::STDIN_ID,
                ConnectionSubclass::Terminal,
            ))),
            "stdout" => Ok(EvalOutput::vis(make_connection_rval(
                ConnectionTable::stdout_id(),
                ConnectionSubclass::Terminal,
            ))),
            "stderr" => Ok(EvalOutput::vis(make_connection_rval(
                ConnectionTable::stderr_id(),
                ConnectionSubclass::Terminal,
            ))),
            "file" | "gzfile" | "bzfile" | "xzfile" | "fifo" => {
                self.eval_vfs_file_conn_ctor(name, args)
            }
            "unz" => self.eval_unz_conn_ctor(args),
            "url" => self.eval_url_conn_ctor(args),
            "pipe" => self.eval_pipe_conn_ctor(args),
            "textConnection" => self.eval_text_connection_ctor(args, env_id),
            "textConnectionValue" => self.eval_text_connection_value(args),
            "rawConnection" => self.eval_raw_connection_ctor(args),
            "rawConnectionValue" => self.eval_raw_connection_value(args),
            "gzcon" => self.eval_gzcon_ctor(args),
            "memCompress" => Self::eval_mem_compress(args),
            "memDecompress" => self.eval_mem_decompress(args),
            "socketConnection" => self.eval_socket_connection_ctor(args),
            "serverSocket" => self.eval_server_socket_ctor(args),
            "socketAccept" => self.eval_socket_accept(args),
            "socketSelect" => self.eval_socket_select(args),
            "open" | "open.connection" => self.eval_open_conn(args),
            "close" | "close.connection" => self.eval_close_conn(args),
            "isOpen" => self.eval_is_open_conn(args),
            "isIncomplete" => {
                let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
                let (_, rec) = self.resolve_connection_rec(con)?;
                Ok(EvalOutput::vis(RVal::scalar_bool(rec.is_incomplete)))
            }
            "isSeekable" => {
                let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
                let (_, rec) = self.resolve_connection_rec(con)?;
                let seekable = matches!(
                    rec.subclass,
                    ConnectionSubclass::File | ConnectionSubclass::RawConnection
                );
                Ok(EvalOutput::vis(RVal::scalar_bool(seekable)))
            }
            "flush" | "flush.connection" => {
                let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
                let cid = self.resolve_connection_rval(con)?;
                if cid.slot().get() > 3 {
                    self.connections.flush(cid, &mut self.io_host)?;
                    self.sync_text_connection_var(cid);
                }
                Ok(EvalOutput::invis(RVal::Null))
            }
            "seek" | "seek.connection" => self.eval_seek_conn(args),
            "truncate" | "truncate.connection" => {
                let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
                let cid = self.resolve_connection_rval(con)?;
                self.connections.truncate(cid)?;
                Ok(EvalOutput::invis(RVal::Null))
            }
            "pushBack" => self.eval_push_back(args),
            "pushBackLength" => {
                let con = Self::arg_by_tag_or_pos(args, "connection", 0).unwrap_or(&RVal::Null);
                let (_, rec) = self.resolve_connection_rec(con)?;
                let len = i32::try_from(rec.pushback_lines.len()).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(len).unwrap_or(RInteger::ZERO),
                )))
            }
            "summary.connection" => self.eval_summary_connection(args),
            "print.connection" => self.eval_print_connection(args),
            "showConnections" => self.eval_show_connections(args),
            "getConnection" => {
                let what = Self::arg_by_tag_or_pos(args, "what", 0).unwrap_or(&RVal::Null);
                let mut warns = Vec::new();
                let r_num = to_int_vec(what, &mut warns)?
                    .first()
                    .and_then(|i| i.to_finite_i32())
                    .ok_or_else(|| rt_err("invalid 'what' argument in getConnection"))?;
                let cid = self.connections.resolve_r_number(r_num)?;
                let sub = self
                    .connections
                    .get_allocated(cid)
                    .map_or(ConnectionSubclass::File, |r| r.subclass);
                Ok(EvalOutput::vis(make_connection_rval(cid, sub)))
            }
            "closeAllConnections" => {
                self.output_sinks.clear();
                self.message_sink = None;
                let _ = self
                    .connections
                    .close_all_user_connections(&mut self.io_host);
                Ok(EvalOutput::invis(RVal::Null))
            }
            "sink" => self.eval_sink_builtin(args),
            "capture.output" => self.eval_capture_output_special(args, env_id),
            _ => {
                // `sink.number(type = c("output", "message"))`
                let kind = opt_str_arg(args, "type", 0, "output")?;
                let num = if kind == "message" {
                    self.message_sink.map_or(2, ConnectionTable::r_conn_number)
                } else {
                    i32::try_from(self.output_sinks.len()).unwrap_or(0)
                };
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(num).unwrap_or(RInteger::ZERO),
                )))
            }
        }
    }

    /// Constructs a `file`, `gzfile`, `bzfile`, `xzfile`, or `fifo` connection.
    ///
    /// # Arguments
    /// * `name` - Constructor name.
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"connection"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates mode or file opening errors.
    fn eval_vfs_file_conn_ctor(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let mut desc = opt_str_arg(args, "description", 0, "")?;
        let mut open_str = opt_str_arg(args, "open", 1, "")?;
        let enc = opt_str_arg(args, "encoding", 3, "UTF-8")?;
        if desc.is_empty() {
            let td = self.io_host.vfs.temp_dir(true);
            desc = self.io_host.vfs.next_temp_path("Rf", &td, "");
            if open_str.is_empty() {
                "w+b".clone_into(&mut open_str);
            }
        }
        let (sub, comp) = match name {
            "gzfile" => (ConnectionSubclass::GzFile, CompressionKind::Gzip),
            "bzfile" => (ConnectionSubclass::BzFile, CompressionKind::Bzip2),
            "xzfile" => (ConnectionSubclass::XzFile, CompressionKind::Xz),
            "fifo" => (ConnectionSubclass::Fifo, CompressionKind::None),
            _ => (ConnectionSubclass::File, CompressionKind::None),
        };
        let default_mode = if open_str.is_empty() {
            ConnOpenMode {
                direction: ConnDirection::ReadOnly,
                disposition: ConnWriteDisposition::Normal,
                binary: comp != CompressionKind::None,
            }
        } else {
            ConnOpenMode::parse(&open_str)?
        };
        let resolved = self.io_host.vfs.resolve_path(&desc);
        let closed = self.connections.alloc_closed(
            sub,
            desc,
            default_mode,
            ConnectionBackend::VfsFile {
                path: resolved,
                compression: comp,
            },
            Vec::new(),
            enc,
        );
        if !open_str.is_empty() {
            self.connections
                .open_typed(closed, default_mode, &mut self.io_host)?;
        }
        Ok(EvalOutput::vis(make_connection_rval(closed.id(), sub)))
    }

    /// Constructs a `.zip` archive member connection (`unz(description, filename, open, encoding)`).
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"unz"` connection [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates archive read, member lookup, or mode errors.
    fn eval_unz_conn_ctor(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let archive = opt_str_arg(args, "description", 0, "")?;
        let filename = opt_str_arg(args, "filename", 1, "")?;
        let open_str = opt_str_arg(args, "open", 2, "")?;
        let enc = opt_str_arg(args, "encoding", 3, "UTF-8")?;
        let mode = if open_str.is_empty() {
            ConnOpenMode::READ_TEXT
        } else {
            ConnOpenMode::parse(&open_str)?
        };
        let resolved = self.io_host.vfs.resolve_path(&archive);
        let label = format!("{archive}:{filename}");
        let closed = self.connections.alloc_closed(
            ConnectionSubclass::Unz,
            label,
            mode,
            ConnectionBackend::ZipMember {
                archive_path: resolved,
                entry_name: filename,
            },
            Vec::new(),
            enc,
        );
        if !open_str.is_empty() {
            self.connections
                .open_typed(closed, mode, &mut self.io_host)?;
        }
        Ok(EvalOutput::vis(make_connection_rval(
            closed.id(),
            ConnectionSubclass::Unz,
        )))
    }

    /// Constructs a URL stream connection (`url(description, open, blocking, encoding)`).
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"url"` connection [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E0908` on freestanding `WASM` or network/mode errors.
    fn eval_url_conn_ctor(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let url_str = opt_str_arg(args, "description", 0, "")?;
        let open_str = opt_str_arg(args, "open", 1, "")?;
        let enc = opt_str_arg(args, "encoding", 3, "UTF-8")?;
        if self.io_host.env.sys_info().sysname == "WASM" && !url_str.starts_with("file://") {
            return Err(RookError::WasmUnsupportedOperation {
                operation: "url",
                detail: "remote URL connections are unsupported on freestanding WebAssembly"
                    .to_owned(),
            }
            .into());
        }
        let mode = if open_str.is_empty() {
            ConnOpenMode::READ_TEXT
        } else {
            ConnOpenMode::parse(&open_str)?
        };
        let closed = self.connections.alloc_closed(
            ConnectionSubclass::Url,
            url_str.clone(),
            mode,
            ConnectionBackend::UrlResource { url: url_str },
            Vec::new(),
            enc,
        );
        if !open_str.is_empty() {
            self.connections
                .open_typed(closed, mode, &mut self.io_host)?;
        }
        Ok(EvalOutput::vis(make_connection_rval(
            closed.id(),
            ConnectionSubclass::Url,
        )))
    }

    /// Constructs a subprocess pipe connection (`pipe(description, open, encoding)`).
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"pipe"` connection [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E0908` on freestanding `WASM` or process errors.
    fn eval_pipe_conn_ctor(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let cmd = opt_str_arg(args, "description", 0, "")?;
        let open_str = opt_str_arg(args, "open", 1, "")?;
        let enc = opt_str_arg(args, "encoding", 2, "UTF-8")?;
        if self.io_host.env.sys_info().sysname == "WASM" {
            return Err(RookError::WasmUnsupportedOperation {
                operation: "pipe",
                detail: "OS command pipes are unsupported on freestanding WebAssembly".to_owned(),
            }
            .into());
        }
        let mode = if open_str.is_empty() {
            ConnOpenMode::READ_TEXT
        } else {
            ConnOpenMode::parse(&open_str)?
        };
        let closed = self.connections.alloc_closed(
            ConnectionSubclass::Pipe,
            cmd.clone(),
            mode,
            ConnectionBackend::CommandPipe { command: cmd },
            Vec::new(),
            enc,
        );
        if !open_str.is_empty() {
            self.connections
                .open_typed(closed, mode, &mut self.io_host)?;
        }
        Ok(EvalOutput::vis(make_connection_rval(
            closed.id(),
            ConnectionSubclass::Pipe,
        )))
    }

    /// Constructs an input or output `textConnection(object, open = "r", local = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// `"textConnection"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates mode or character coercion errors.
    fn eval_text_connection_ctor(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let obj = Self::arg_by_tag_or_pos(args, "object", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let open_str = opt_str_arg(args, "open", 1, "r")?;
        let local = opt_bool_arg(self, args, "local", 2, false)?;
        let mode = ConnOpenMode::parse(if open_str.is_empty() { "r" } else { &open_str })?;
        let target_env = if local { env_id } else { Self::GLOBAL_ENV };

        if mode.writable() {
            let var_opt = if matches!(obj, RVal::Null) {
                None
            } else {
                to_chr_vec(&obj)?.first().cloned().flatten()
            };
            let existing_lines: Vec<String> = if mode.append()
                && let Some(ref vname) = var_opt
                && let Ok(existing_val) = self.lookup_var(target_env, vname, false)
            {
                to_chr_vec(&existing_val)?
                    .into_iter()
                    .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
                    .collect()
            } else {
                Vec::new()
            };
            let desc = var_opt.clone().unwrap_or_else(|| "NULL".to_owned());
            let closed = self.connections.alloc_closed(
                ConnectionSubclass::TextConnection,
                desc,
                mode,
                ConnectionBackend::TextBuffer {
                    target_var: var_opt,
                    target_env: Some(target_env),
                    output_lines: existing_lines,
                    pending_tail: String::new(),
                },
                Vec::new(),
                "UTF-8".to_owned(),
            );
            let _ = self.connections.open_typed(closed, mode, &mut self.io_host);
            self.sync_text_connection_var(closed.id());
            Ok(EvalOutput::vis(make_connection_rval(
                closed.id(),
                ConnectionSubclass::TextConnection,
            )))
        } else {
            let lines: Vec<String> = to_chr_vec(&obj)?
                .into_iter()
                .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
                .collect();
            let mut payload = lines.join("\n");
            if !lines.is_empty() {
                payload.push('\n');
            }
            let closed = self.connections.alloc_closed(
                ConnectionSubclass::TextConnection,
                "textConnection".to_owned(),
                mode,
                ConnectionBackend::TextBuffer {
                    target_var: None,
                    target_env: None,
                    output_lines: Vec::new(),
                    pending_tail: String::new(),
                },
                payload.into_bytes(),
                "UTF-8".to_owned(),
            );
            let _ = self.connections.open_typed(closed, mode, &mut self.io_host);
            Ok(EvalOutput::vis(make_connection_rval(
                closed.id(),
                ConnectionSubclass::TextConnection,
            )))
        }
    }

    /// Evaluates `textConnectionValue(con)` returning the character vector accumulated by an output `textConnection`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Character vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns `E1301` or runtime error if `con` is not an output `textConnection`.
    fn eval_text_connection_value(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let (_, rec) = self.resolve_connection_rec(con)?;
        let ConnectionBackend::TextBuffer {
            output_lines,
            pending_tail,
            ..
        } = &rec.backend
        else {
            return Err(rt_err("'con' is not a textConnection").into());
        };
        if !rec.mode.writable() {
            return Err(rt_err("'con' is not an output textConnection").into());
        }
        let mut out: Vec<Option<String>> = output_lines.iter().cloned().map(Some).collect();
        if !pending_tail.is_empty() {
            out.push(Some(pending_tail.clone()));
        }
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Constructs a `rawConnection(object, open = "r")` over an in-memory raw byte vector.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"rawConnection"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates raw coercion or mode errors.
    fn eval_raw_connection_ctor(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let obj = Self::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
        let open_str = opt_str_arg(args, "open", 1, "r")?;
        let mut mode = ConnOpenMode::parse(if open_str.is_empty() { "rb" } else { &open_str })?;
        mode.binary = true;
        let mut warns = Vec::new();
        let bytes = to_raw_vec(obj, &mut warns)?;
        let closed = self.connections.alloc_closed(
            ConnectionSubclass::RawConnection,
            "rawConnection".to_owned(),
            mode,
            ConnectionBackend::RawBuffer,
            bytes,
            String::new(),
        );
        let _ = self.connections.open_typed(closed, mode, &mut self.io_host);
        Ok(EvalOutput::vis(make_connection_rval(
            closed.id(),
            ConnectionSubclass::RawConnection,
        )))
    }

    /// Evaluates `rawConnectionValue(con)` returning the raw byte vector stored inside a `rawConnection`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Raw vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns `E1301` or runtime error if `con` is not a `rawConnection`.
    fn eval_raw_connection_value(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let (_, rec) = self.resolve_connection_rec(con)?;
        if rec.subclass != ConnectionSubclass::RawConnection {
            return Err(rt_err("'con' is not a rawConnection").into());
        }
        Ok(EvalOutput::vis(RVal::raw_vec(rec.buffer.clone())))
    }

    /// Wraps an existing connection in a `gzcon(con)` decompression/compression stream.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"gzcon"` connection [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates underlying connection or gzip errors.
    fn eval_gzcon_ctor(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let con_val = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let text = opt_bool_arg(self, args, "text", 3, false)?;
        let (inner_id, mut inner_mode, inner_open, inner_desc) = {
            let (cid, rec) = self.resolve_connection_rec(con_val)?;
            (cid, rec.mode, rec.state.is_open(), rec.description.clone())
        };
        inner_mode.binary = !text;
        let closed = self.connections.alloc_closed(
            ConnectionSubclass::GzCon,
            format!("gzcon({inner_desc})"),
            inner_mode,
            ConnectionBackend::GzWrapped { inner: inner_id },
            Vec::new(),
            "UTF-8".to_owned(),
        );
        if inner_open {
            self.connections
                .open_typed(closed, inner_mode, &mut self.io_host)?;
        }
        Ok(EvalOutput::vis(make_connection_rval(
            closed.id(),
            ConnectionSubclass::GzCon,
        )))
    }

    /// Evaluates `memCompress(from, type = c("gzip", "bzip2", "xz", "none"))`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Compressed `raw` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates unknown type or coercion errors.
    fn eval_mem_compress(args: &[(Option<String>, RVal)]) -> FlowResult {
        let from_val = Self::arg_by_tag_or_pos(args, "from", 0).unwrap_or(&RVal::Null);
        let kind_str = opt_str_arg(args, "type", 1, "gzip")?;
        let kind = CompressionKind::from_r_type(&kind_str, true)?;
        let src_bytes = if from_val.typeof_str() == "character" {
            let lines: Vec<String> = to_chr_vec(from_val)
                .unwrap_or_default()
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect();
            lines.join("\n").into_bytes()
        } else {
            let mut warns = Vec::new();
            to_raw_vec(from_val, &mut warns)?
        };
        Ok(EvalOutput::vis(RVal::raw_vec(compress_bytes(
            kind, &src_bytes,
        ))))
    }

    /// Evaluates `memDecompress(from, type = c("unknown", "gzip", "bzip2", "xz", "none"), asChar = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `raw` vector (or `character(1)` when `asChar = TRUE`).
    ///
    /// # Errors
    /// Propagates corrupt stream or unknown type errors.
    fn eval_mem_decompress(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let from_val = Self::arg_by_tag_or_pos(args, "from", 0).unwrap_or(&RVal::Null);
        let kind_str = opt_str_arg(args, "type", 1, "unknown")?;
        let as_char = opt_bool_arg(self, args, "asChar", 2, false)?;
        let mut warns = Vec::new();
        let raw = to_raw_vec(from_val, &mut warns)?;
        let decoded = if kind_str == "unknown" {
            auto_decompress(&raw)?
        } else {
            let kind = CompressionKind::from_r_type(&kind_str, true)?;
            decompress_bytes(kind, &raw)?
        };
        if as_char {
            let s = String::from_utf8_lossy(&decoded).into_owned();
            Ok(EvalOutput::vis(RVal::scalar_str(s)))
        } else {
            Ok(EvalOutput::vis(RVal::raw_vec(decoded)))
        }
    }

    /// Evaluates `socketConnection(host = "localhost", port, server = FALSE, open = "a+")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"sockconn"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E0908` on freestanding `WASM` or TCP connect/accept errors.
    fn eval_socket_connection_ctor(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let host = opt_str_arg(args, "host", 0, "localhost")?;
        let mut warns = Vec::new();
        let port_i32 = Self::arg_by_tag_or_pos(args, "port", 1)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .ok_or_else(|| rt_err("invalid 'port' in socketConnection"))?;
        let port = u16::try_from(port_i32)
            .map_err(|_| rt_err("'port' out of range 0..65535 in socketConnection"))?;
        let server = opt_bool_arg(self, args, "server", 2, false)?;
        let open_str = opt_str_arg(args, "open", 4, "a+")?;
        let mode = ConnOpenMode::parse(&open_str)?;

        let sock_opt = if server {
            let (srv, _) = self.io_host.sockets.bind_server(port)?;
            let accepted = self.io_host.sockets.accept_socket(srv)?;
            self.io_host.sockets.close_server(srv);
            Some(accepted)
        } else {
            None
        };
        let desc = format!("->{host}:{port}");
        let closed = self.connections.alloc_closed(
            ConnectionSubclass::SockConn,
            desc,
            mode,
            ConnectionBackend::TcpClient {
                host,
                port,
                sock: sock_opt,
            },
            Vec::new(),
            "UTF-8".to_owned(),
        );
        self.connections
            .open_typed(closed, mode, &mut self.io_host)?;
        Ok(EvalOutput::vis(make_connection_rval(
            closed.id(),
            ConnectionSubclass::SockConn,
        )))
    }

    /// Evaluates `serverSocket(port)` returning a listening `"servsockconn"` connection.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"servsockconn"` [`EvalOutput`] (with `"port"` attribute holding the bound TCP port).
    ///
    /// # Errors
    /// Propagates `E0908` on freestanding `WASM` or bind failure.
    fn eval_server_socket_ctor(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let mut warns = Vec::new();
        let port_i32 = Self::arg_by_tag_or_pos(args, "port", 0)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .ok_or_else(|| rt_err("invalid 'port' in serverSocket"))?;
        let port = u16::try_from(port_i32)
            .map_err(|_| rt_err("'port' out of range 0..65535 in serverSocket"))?;
        let (srv_id, bound_port) = self.io_host.sockets.bind_server(port)?;
        let mode = ConnOpenMode::READ_TEXT;
        let closed = self.connections.alloc_closed(
            ConnectionSubclass::ServSockConn,
            format!("localhost:{bound_port}"),
            mode,
            ConnectionBackend::TcpServer {
                port: bound_port,
                server: srv_id,
            },
            Vec::new(),
            "UTF-8".to_owned(),
        );
        let _ = self.connections.open_typed(closed, mode, &mut self.io_host);
        let mut val = make_connection_rval(closed.id(), ConnectionSubclass::ServSockConn);
        let _ = val.attrs_mut(&mut self.cow_copies).map(|at| {
            at.custom.insert(
                "port".to_owned(),
                RVal::scalar_int(
                    RInteger::from_finite_i32(i32::from(bound_port)).unwrap_or(RInteger::ZERO),
                ),
            )
        });
        Ok(EvalOutput::vis(val))
    }

    /// Evaluates `socketAccept(socket, blocking = FALSE, open = "a+")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Accepted `"sockconn"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid server handle or accept errors.
    fn eval_socket_accept(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let srv_val = Self::arg_by_tag_or_pos(args, "socket", 0).unwrap_or(&RVal::Null);
        let open_str = opt_str_arg(args, "open", 2, "a+")?;
        let mode = ConnOpenMode::parse(&open_str)?;
        let (_, srv_rec) = self.resolve_connection_rec(srv_val)?;
        let (port, srv_handle): (u16, HostServerId) = match srv_rec.backend {
            ConnectionBackend::TcpServer { port, server } => (port, server),
            ConnectionBackend::StandardStream { .. }
            | ConnectionBackend::VfsFile { .. }
            | ConnectionBackend::ZipMember { .. }
            | ConnectionBackend::UrlResource { .. }
            | ConnectionBackend::CommandPipe { .. }
            | ConnectionBackend::TextBuffer { .. }
            | ConnectionBackend::RawBuffer
            | ConnectionBackend::GzWrapped { .. }
            | ConnectionBackend::TcpClient { .. } => {
                return Err(rt_err("'socket' is not a serverSocket connection").into());
            }
        };
        let client_sock = self.io_host.sockets.accept_socket(srv_handle)?;
        let closed = self.connections.alloc_closed(
            ConnectionSubclass::SockConn,
            format!("<-localhost:{port}"),
            mode,
            ConnectionBackend::TcpClient {
                host: "localhost".to_owned(),
                port,
                sock: Some(client_sock),
            },
            Vec::new(),
            "UTF-8".to_owned(),
        );
        let _ = self.connections.open_typed(closed, mode, &mut self.io_host);
        Ok(EvalOutput::vis(make_connection_rval(
            closed.id(),
            ConnectionSubclass::SockConn,
        )))
    }

    /// Evaluates `socketSelect(socklist, write = FALSE, timeout = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Logical readiness vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid socket connection errors.
    fn eval_socket_select(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let list_val = Self::arg_by_tag_or_pos(args, "socklist", 0).unwrap_or(&RVal::Null);
        let elems = to_list_elems(list_val)?;
        let write_flags = if let Some(wv) = Self::arg_by_tag_or_pos(args, "write", 1) {
            to_lgl_vec(wv)?
        } else {
            vec![RLogical::False]
        };
        let mut ready = Vec::with_capacity(elems.len());
        for (idx, item) in elems.iter().enumerate() {
            let (_, rec) = self.resolve_connection_rec(item)?;
            let w_flag = write_flags
                .get(idx.checked_rem(write_flags.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RLogical::False)
                == RLogical::True;
            let is_ready = match rec.backend {
                ConnectionBackend::TcpClient {
                    sock: Some(sock_id),
                    ..
                } => self.io_host.sockets.socket_select_ready(sock_id, w_flag)?,
                ConnectionBackend::StandardStream { .. }
                | ConnectionBackend::VfsFile { .. }
                | ConnectionBackend::ZipMember { .. }
                | ConnectionBackend::UrlResource { .. }
                | ConnectionBackend::CommandPipe { .. }
                | ConnectionBackend::TextBuffer { .. }
                | ConnectionBackend::RawBuffer
                | ConnectionBackend::GzWrapped { .. }
                | ConnectionBackend::TcpClient { sock: None, .. }
                | ConnectionBackend::TcpServer { .. } => {
                    if w_flag {
                        rec.mode.writable()
                    } else {
                        rec.cursor < rec.buffer.len()
                    }
                }
            };
            ready.push(RLogical::from_bool(is_ready));
        }
        Ok(EvalOutput::vis(RVal::lgl_vec(ready)))
    }

    /// Evaluates `open(con, open = "r", blocking = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates `E1301`, `E1302`, or host open errors.
    fn eval_open_conn(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let (cid, default_mode_str) = {
            let (id, rec) = self.resolve_connection_rec(con)?;
            (id, rec.mode.canonical_str())
        };
        let mode_str = opt_str_arg(args, "open", 1, default_mode_str)?;
        let mode = ConnOpenMode::parse(&mode_str)?;
        self.connections.open_typed(
            rook_core::TypedConn::new_closed(cid),
            mode,
            &mut self.io_host,
        )?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `close(con)` flushing output, syncing `textConnection` variables, and retiring `con`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates `E1301` or `E1302`.
    fn eval_close_conn(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let cid = {
            let (id, rec) = self.resolve_connection_rec_mut(con)?;
            if let ConnectionBackend::TextBuffer {
                output_lines,
                pending_tail,
                ..
            } = &mut rec.backend
                && !pending_tail.is_empty()
            {
                output_lines.push(core::mem::take(pending_tail));
            }
            id
        };
        self.sync_text_connection_var(cid);
        let _ = self.connections.close(cid, &mut self.io_host)?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `isOpen(con, rw = "")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Logical scalar [`EvalOutput`].
    ///
    /// # Errors
    /// Returns `E1301` if `con` is closed/unregistered, or runtime error on unknown `rw`.
    fn eval_is_open_conn(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let rw = opt_str_arg(args, "rw", 1, "")?;
        let (_, rec) = self.resolve_connection_rec(con)?;
        if !rec.state.is_open() {
            return Ok(EvalOutput::vis(RVal::scalar_bool(false)));
        }
        let ans = match rw.as_str() {
            "" => true,
            "r" | "read" => rec.mode.readable(),
            "w" | "write" => rec.mode.writable(),
            other => {
                return Err(rt_err(format!("unknown 'rw' value '{other}' in isOpen")).into());
            }
        };
        Ok(EvalOutput::vis(RVal::scalar_bool(ans)))
    }

    /// Evaluates `seek(con, where = NA, origin = "start", rw = "")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Previous byte offset `double(1)` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E1301` or `E1302` on non-seekable connections.
    fn eval_seek_conn(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let con = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let cid = self.resolve_connection_rval(con)?;
        let where_opt: Option<i64> = if let Some(wv) = Self::arg_by_tag_or_pos(args, "where", 1) {
            let mut warns = Vec::new();
            let dbls = to_dbl_vec(wv, &mut warns)?;
            match dbls.first().copied() {
                None => None,
                Some(d) if d.is_na_or_nan() => None,
                Some(d) => {
                    #[allow(clippy::as_conversions, clippy::cast_possible_truncation)]
                    let offset = d.to_f64() as i64;
                    Some(offset)
                }
            }
        } else {
            None
        };
        let origin_str = opt_str_arg(args, "origin", 2, "start")?;
        let origin = SeekOrigin::from_r_str(&origin_str)?;
        let prev = self.connections.seek(cid, where_opt, origin)?;
        #[allow(clippy::as_conversions, clippy::cast_precision_loss)]
        let prev_f64 = prev as f64;
        Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(
            prev_f64,
        ))))
    }

    /// Evaluates `pushBack(data, connection, newLine = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates `E1301`/`E1302` or character coercion errors.
    fn eval_push_back(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let data = Self::arg_by_tag_or_pos(args, "data", 0).unwrap_or(&RVal::Null);
        let con = Self::arg_by_tag_or_pos(args, "connection", 1).unwrap_or(&RVal::Null);
        let _ = opt_bool_arg(self, args, "newLine", 2, true)?;
        let cid = self.resolve_connection_rval(con)?;
        let _ = self.connections.require_readable(cid)?;
        let lines: Vec<String> = to_chr_vec(data)?
            .into_iter()
            .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
            .collect();
        let _ = self.connections.get_allocated_mut(cid).map(|rec| {
            // Push in reverse so LIFO pop yields `lines` in forward order!
            for line in lines.into_iter().rev() {
                rec.pushback_lines.push(line);
            }
        });
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `summary.connection(object)` returning a named 7-element `list`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Named `list` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E1301` on invalid/closed connection.
    fn eval_summary_connection(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let obj = Self::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
        let sum = self
            .resolve_connection_rval(obj)
            .and_then(|cid| self.connections.summarize(cid))?;
        Ok(EvalOutput::vis(summary_to_rval(&sum)))
    }

    /// Evaluates `print.connection(x)` emitting a formatted connection table to stdout.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Invisible `x`.
    ///
    /// # Errors
    /// Propagates `E1301` if invalid.
    fn eval_print_connection(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let sum = self
            .resolve_connection_rval(&x)
            .and_then(|cid| self.connections.summarize(cid))?;
        let line = format!(
            "A connection with\ndescription \"{}\"\nclass       \"{}\"\nmode        \"{}\"\ntext        \"{}\"\nopened      \"{}\"\ncan read    \"{}\"\ncan write   \"{}\"\n",
            sum.description,
            sum.class_name,
            sum.mode,
            sum.text_or_binary,
            sum.opened,
            sum.can_read,
            sum.can_write
        );
        self.emit_stdout_str(&line);
        Ok(EvalOutput::invis(x))
    }

    /// Evaluates `showConnections(all = FALSE)` returning a `7`-column character matrix.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `N x 7` character matrix [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates argument errors.
    fn eval_show_connections(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let all = opt_bool_arg(self, args, "all", 0, false)?;
        let rows = self.connections.list_summaries(all);
        let nrows = rows.len();
        let col_headers = [
            "description",
            "class",
            "mode",
            "text",
            "isopen",
            "can read",
            "can write",
        ];
        let mut flat: Vec<Option<String>> = Vec::with_capacity(nrows.saturating_mul(7));
        for col_idx in 0..7 {
            for r in &rows {
                let cell = match col_idx {
                    0 => r.description.clone(),
                    1 => r.class_name.to_owned(),
                    2 => r.mode.to_owned(),
                    3 => r.text_or_binary.to_owned(),
                    4 => r.opened.to_owned(),
                    5 => r.can_read.to_owned(),
                    _ => r.can_write.to_owned(),
                };
                flat.push(Some(cell));
            }
        }
        let row_names: Vec<Option<String>> =
            rows.iter().map(|r| Some(r.r_number.to_string())).collect();
        let col_names: Vec<Option<String>> = col_headers
            .into_iter()
            .map(|s| Some(s.to_owned()))
            .collect();
        let mat = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(flat),
            RAttrs {
                dim: Some(vec![nrows, 7]),
                dimnames: Some(vec![Some(row_names), Some(col_names)]),
                ..RAttrs::default()
            },
        )));
        Ok(EvalOutput::vis(mat))
    }

    /// Evaluates `sink(file = NULL, append = FALSE, type = c("output", "message"), split = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates invalid sink stack pop or connection open errors.
    fn eval_sink_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let file_arg = Self::arg_by_tag_or_pos(args, "file", 0);
        let append = opt_bool_arg(self, args, "append", 1, false)?;
        let kind = opt_str_arg(args, "type", 2, "output")?;
        let split = opt_bool_arg(self, args, "split", 3, false)?;

        let is_pop = match file_arg {
            None | Some(RVal::Null | RVal::MissingArg) => true,
            Some(_) => false,
        };
        if is_pop {
            if kind == "message" {
                self.message_sink = None;
            } else {
                let Some(popped) = self.output_sinks.pop() else {
                    return Err(rt_err("no sink to remove").into());
                };
                self.sync_text_connection_var(popped.conn);
                if popped.close_on_pop {
                    let _ = self.connections.close(popped.conn, &mut self.io_host);
                }
            }
            return Ok(EvalOutput::invis(RVal::Null));
        }

        let target = file_arg.unwrap_or(&RVal::Null);
        let mode_str = if append { "a" } else { "w" };
        let scoped = self.acquire_scoped_conn(target, mode_str)?;
        let _ = self.connections.require_writable(scoped.id)?;
        if kind == "message" {
            if split {
                return Err(rt_err("cannot split the message connection").into());
            }
            self.message_sink = Some(scoped.id);
        } else {
            self.output_sinks.push(OutputSinkEntry {
                conn: scoped.id,
                split,
                close_on_pop: scoped.close_after,
            });
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `capture.output(..., file = NULL, append = FALSE, type = c("output", "message"), split = FALSE)`.
    ///
    /// # Arguments
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// Captured character vector of lines when `file = NULL`, else `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates any error signaled while evaluating `...` after deterministically restoring sink state!
    pub fn eval_capture_output_special(
        &mut self,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut exprs: Vec<&RVal> = Vec::new();
        let mut file_val = RVal::Null;
        let mut append = false;
        let mut kind = "output".to_owned();
        let mut split = false;

        for (tag, raw_e) in raw_args {
            match tag.as_deref() {
                Some("file") => file_val = self.eval_expr(raw_e, env_id)?.value,
                Some("append") => {
                    let v = self.eval_expr(raw_e, env_id)?.value;
                    append = self.eval_scalar_cond(&v)?;
                }
                Some("type") => {
                    let v = self.eval_expr(raw_e, env_id)?.value;
                    kind = to_chr_vec(&v)?
                        .first()
                        .cloned()
                        .flatten()
                        .unwrap_or_else(|| "output".to_owned());
                }
                Some("split") => {
                    let v = self.eval_expr(raw_e, env_id)?.value;
                    split = self.eval_scalar_cond(&v)?;
                }
                _ => exprs.push(raw_e),
            }
        }

        let return_lines = matches!(file_val, RVal::Null);
        let scoped = if return_lines {
            let mode = ConnOpenMode::WRITE_TEXT;
            let closed = self.connections.alloc_closed(
                ConnectionSubclass::TextConnection,
                "capture.output".to_owned(),
                mode,
                ConnectionBackend::TextBuffer {
                    target_var: None,
                    target_env: None,
                    output_lines: Vec::new(),
                    pending_tail: String::new(),
                },
                Vec::new(),
                "UTF-8".to_owned(),
            );
            let _ = self.connections.open_typed(closed, mode, &mut self.io_host);
            ScopedConn {
                id: closed.id(),
                close_after: true,
            }
        } else {
            self.acquire_scoped_conn(&file_val, if append { "a" } else { "w" })?
        };

        let prev_msg = self.message_sink;
        if kind == "message" {
            self.message_sink = Some(scoped.id);
        } else {
            self.output_sinks.push(OutputSinkEntry {
                conn: scoped.id,
                split,
                close_on_pop: false,
            });
        }

        let mut eval_err: Option<EvalFlow> = None;
        for ex in exprs {
            match self.eval_expr(ex, env_id) {
                Ok(out) => {
                    if out.visible
                        && let Err(e) = self.eval_print(out.value, env_id)
                    {
                        eval_err = Some(e);
                        break;
                    }
                }
                Err(e) => {
                    eval_err = Some(e);
                    break;
                }
            }
        }

        if kind == "message" {
            self.message_sink = prev_msg;
        } else {
            let _ = self.output_sinks.pop();
        }

        if let Some(err_flow) = eval_err {
            self.release_scoped_conn(scoped);
            return Err(err_flow);
        }

        if return_lines {
            let tc_rval = make_connection_rval(scoped.id, ConnectionSubclass::TextConnection);
            let lines_rval = self
                .eval_text_connection_value(&[(None, tc_rval)])
                .map_or(RVal::Null, |o| o.value);
            self.release_scoped_conn(scoped);
            Ok(EvalOutput::vis(lines_rval))
        } else {
            self.release_scoped_conn(scoped);
            Ok(EvalOutput::invis(RVal::Null))
        }
    }
}

/// Converts a [`ConnectionSummary`] into a named 7-element R `list`.
///
/// # Arguments
/// * `sum` - [`ConnectionSummary`] record.
///
/// # Returns
/// Named `list` [`RVal`].
fn summary_to_rval(sum: &ConnectionSummary) -> RVal {
    RVal::list_with_names(
        vec![
            RVal::scalar_str(sum.description.clone()),
            RVal::scalar_str(sum.class_name),
            RVal::scalar_str(sum.mode),
            RVal::scalar_str(sum.text_or_binary),
            RVal::scalar_str(sum.opened),
            RVal::scalar_str(sum.can_read),
            RVal::scalar_str(sum.can_write),
        ],
        Some(vec![
            Some("description".to_owned()),
            Some("class".to_owned()),
            Some("mode".to_owned()),
            Some("text".to_owned()),
            Some("opened".to_owned()),
            Some("can read".to_owned()),
            Some("can write".to_owned()),
        ]),
    )
}
