// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 connection constructors across VFS, archive, memory, and TCP socket backends.

pub use super::{
    eval_gzcon_ctor, eval_raw_connection_value, eval_std_stream_ctor, eval_text_connection_value,
};

use rook_core::{RInteger, RLogical};
use rook_error::RookError;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec, to_lgl_vec, to_list_elems, to_raw_vec};
use rook_eval_core::core_types::{make_connection_rval, opt_bool_arg, opt_str_arg};
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::{
    CompressionKind, ConnDirection, ConnOpenMode, ConnWriteDisposition, ConnectionBackend,
    ConnectionSubclass, HostServerId,
};

/// Returns `true` when `name` is a VFS, archive, memory, or TCP socket connection constructor.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when `name` is handled by [`eval_conn_constructor`].
#[must_use]
pub(super) fn is_conn_ctor_name(name: &str) -> bool {
    matches!(
        name,
        "file"
            | "gzfile"
            | "bzfile"
            | "xzfile"
            | "fifo"
            | "unz"
            | "url"
            | "pipe"
            | "textConnection"
            | "rawConnection"
            | "socketConnection"
            | "serverSocket"
            | "socketAccept"
            | "socketSelect"
    )
}

/// Dispatches VFS, archive, memory, and TCP socket connection constructors.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Constructor builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Constructed `"connection"` or readiness [`FlowResult`].
///
/// # Errors
/// Propagates mode, coercion, VFS, or socket errors.
pub(super) fn eval_conn_constructor(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "file" | "gzfile" | "bzfile" | "xzfile" | "fifo" => eval_vfs_file_conn_ctor(vm, name, args),
        "unz" => eval_unz_conn_ctor(vm, args),
        "url" => eval_url_conn_ctor(vm, args),
        "pipe" => eval_pipe_conn_ctor(vm, args),
        "textConnection" => eval_text_connection_ctor(vm, args, env_id),
        "rawConnection" => eval_raw_connection_ctor(vm, args),
        "socketConnection" => eval_socket_connection_ctor(vm, args),
        "serverSocket" => eval_server_socket_ctor(vm, args),
        "socketAccept" => eval_socket_accept(vm, args),
        _ => eval_socket_select(vm, args),
    }
}

/// Constructs a `file`, `gzfile`, `bzfile`, `xzfile`, or `fifo` VFS connection.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Constructor name.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"connection"` [`FlowResult`].
///
/// # Errors
/// Propagates mode parsing or VFS file opening errors.
pub fn eval_vfs_file_conn_ctor(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let mut desc = opt_str_arg(args, "description", 0, "")?;
    let mut open_str = opt_str_arg(args, "open", 1, "")?;
    let enc = opt_str_arg(args, "encoding", 3, "UTF-8")?;
    if desc.is_empty() {
        let td = vm.io_host.vfs.temp_dir(true);
        desc = vm.io_host.vfs.next_temp_path("Rf", &td, "");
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
    let resolved = vm.io_host.vfs.resolve_path(&desc);
    let closed = vm.connections.alloc_closed(
        (sub, desc, default_mode),
        ConnectionBackend::VfsFile {
            path: resolved,
            compression: comp,
        },
        Vec::new(),
        enc,
    );
    if !open_str.is_empty() {
        vm.connections
            .open_typed(closed, default_mode, &mut vm.io_host)?;
    }
    Ok(EvalOutput::vis(make_connection_rval(closed.id(), sub)))
}

/// Constructs a `.zip` archive member connection (`unz(description, filename, open, encoding)`).
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"unz"` connection [`FlowResult`].
///
/// # Errors
/// Propagates archive read, member lookup, or mode errors.
pub fn eval_unz_conn_ctor(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let archive = opt_str_arg(args, "description", 0, "")?;
    let filename = opt_str_arg(args, "filename", 1, "")?;
    let open_str = opt_str_arg(args, "open", 2, "")?;
    let enc = opt_str_arg(args, "encoding", 3, "UTF-8")?;
    let mode = if open_str.is_empty() {
        ConnOpenMode::READ_TEXT
    } else {
        ConnOpenMode::parse(&open_str)?
    };
    let resolved = vm.io_host.vfs.resolve_path(&archive);
    let closed = vm.connections.alloc_closed(
        (
            ConnectionSubclass::Unz,
            format!("{archive}:{filename}"),
            mode,
        ),
        ConnectionBackend::ZipMember {
            archive_path: resolved,
            entry_name: filename,
        },
        Vec::new(),
        enc,
    );
    if !open_str.is_empty() {
        vm.connections.open_typed(closed, mode, &mut vm.io_host)?;
    }
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::Unz,
    )))
}

/// Constructs a URL stream connection (`url(description, open, blocking, encoding)`).
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"url"` connection [`FlowResult`].
///
/// # Errors
/// Propagates `E0908` on freestanding `WASM` or network/mode errors.
pub fn eval_url_conn_ctor(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let url_str = opt_str_arg(args, "description", 0, "")?;
    let open_str = opt_str_arg(args, "open", 1, "")?;
    let enc = opt_str_arg(args, "encoding", 3, "UTF-8")?;
    if vm.io_host.env.sys_info().sysname == "WASM" && !url_str.starts_with("file://") {
        return Err(RookError::WasmUnsupportedOperation {
            operation: "url",
            detail: "remote URL connections are unsupported on freestanding WebAssembly".to_owned(),
        }
        .into());
    }
    let mode = if open_str.is_empty() {
        ConnOpenMode::READ_TEXT
    } else {
        ConnOpenMode::parse(&open_str)?
    };
    let closed = vm.connections.alloc_closed(
        (ConnectionSubclass::Url, url_str.clone(), mode),
        ConnectionBackend::UrlResource { url: url_str },
        Vec::new(),
        enc,
    );
    if !open_str.is_empty() {
        vm.connections.open_typed(closed, mode, &mut vm.io_host)?;
    }
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::Url,
    )))
}

/// Constructs a subprocess pipe connection (`pipe(description, open, encoding)`).
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"pipe"` connection [`FlowResult`].
///
/// # Errors
/// Propagates `E0908` on freestanding `WASM` or process errors.
pub fn eval_pipe_conn_ctor(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let cmd = opt_str_arg(args, "description", 0, "")?;
    let open_str = opt_str_arg(args, "open", 1, "")?;
    let enc = opt_str_arg(args, "encoding", 2, "UTF-8")?;
    if vm.io_host.env.sys_info().sysname == "WASM" {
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
    let closed = vm.connections.alloc_closed(
        (ConnectionSubclass::Pipe, cmd.clone(), mode),
        ConnectionBackend::CommandPipe { command: cmd },
        Vec::new(),
        enc,
    );
    if !open_str.is_empty() {
        vm.connections.open_typed(closed, mode, &mut vm.io_host)?;
    }
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::Pipe,
    )))
}

/// Constructs an input or output `textConnection(object, open = "r", local = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// `"textConnection"` [`FlowResult`].
///
/// # Errors
/// Propagates mode parsing or character coercion errors.
pub fn eval_text_connection_ctor(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0)
        .cloned()
        .unwrap_or(RVal::Null);
    let open_str = opt_str_arg(args, "open", 1, "r")?;
    let local = opt_bool_arg(vm, args, "local", 2, false)?;
    let mode = ConnOpenMode::parse(if open_str.is_empty() { "r" } else { &open_str })?;
    let target_env = if local { env_id } else { Vm::GLOBAL_ENV };
    if mode.writable() {
        open_output_text_conn(vm, &obj, mode, target_env)
    } else {
        open_input_text_conn(vm, &obj, mode)
    }
}

/// Allocates and opens a writable output `textConnection` optionally bound to `target_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `obj` - Target variable name or `NULL`.
/// * `mode` - Validated writable [`ConnOpenMode`].
/// * `target_env` - Destination environment ID for synced output lines.
///
/// # Returns
/// `"textConnection"` [`FlowResult`].
///
/// # Errors
/// Propagates character coercion errors.
fn open_output_text_conn(
    vm: &mut Vm,
    obj: &RVal,
    mode: ConnOpenMode,
    target_env: u32,
) -> FlowResult {
    let var_opt = if matches!(obj, RVal::Null) {
        None
    } else {
        to_chr_vec(obj)?.first().cloned().flatten()
    };
    let existing_lines: Vec<String> = if mode.append()
        && let Some(ref vname) = var_opt
        && let Ok(existing_val) = vm.lookup_var(target_env, vname, false)
    {
        to_chr_vec(&existing_val)?
            .into_iter()
            .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
            .collect()
    } else {
        Vec::new()
    };
    let desc = var_opt.clone().unwrap_or_else(|| "NULL".to_owned());
    let closed = vm.connections.alloc_closed(
        (ConnectionSubclass::TextConnection, desc, mode),
        ConnectionBackend::TextBuffer {
            target_var: var_opt,
            target_env: Some(target_env),
            output_lines: existing_lines,
            pending_tail: String::new(),
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    let _ = vm.connections.open_typed(closed, mode, &mut vm.io_host);
    vm.sync_text_connection_var(closed.id());
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::TextConnection,
    )))
}

/// Allocates and opens a readable input `textConnection` over `obj`'s character lines.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `obj` - Input character vector [`RVal`].
/// * `mode` - Validated readable [`ConnOpenMode`].
///
/// # Returns
/// `"textConnection"` [`FlowResult`].
///
/// # Errors
/// Propagates character coercion errors.
fn open_input_text_conn(vm: &mut Vm, obj: &RVal, mode: ConnOpenMode) -> FlowResult {
    let lines: Vec<String> = to_chr_vec(obj)?
        .into_iter()
        .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
        .collect();
    let mut payload = lines.join("\n");
    if !lines.is_empty() {
        payload.push('\n');
    }
    let closed = vm.connections.alloc_closed(
        (
            ConnectionSubclass::TextConnection,
            "textConnection".to_owned(),
            mode,
        ),
        ConnectionBackend::TextBuffer {
            target_var: None,
            target_env: None,
            output_lines: Vec::new(),
            pending_tail: String::new(),
        },
        payload.into_bytes(),
        "UTF-8".to_owned(),
    );
    let _ = vm.connections.open_typed(closed, mode, &mut vm.io_host);
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::TextConnection,
    )))
}

/// Constructs a `rawConnection(object, open = "r")` over an in-memory raw byte vector.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"rawConnection"` [`FlowResult`].
///
/// # Errors
/// Propagates raw coercion or mode errors.
pub fn eval_raw_connection_ctor(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
    let open_str = opt_str_arg(args, "open", 1, "r")?;
    let mut mode = ConnOpenMode::parse(if open_str.is_empty() { "rb" } else { &open_str })?;
    mode.binary = true;
    let mut warns = Vec::new();
    let bytes = to_raw_vec(obj, &mut warns)?;
    let closed = vm.connections.alloc_closed(
        (
            ConnectionSubclass::RawConnection,
            "rawConnection".to_owned(),
            mode,
        ),
        ConnectionBackend::RawBuffer,
        bytes,
        String::new(),
    );
    let _ = vm.connections.open_typed(closed, mode, &mut vm.io_host);
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::RawConnection,
    )))
}

/// Evaluates `socketConnection(host = "localhost", port, server = FALSE, open = "a+")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"sockconn"` [`FlowResult`].
///
/// # Errors
/// Propagates `E0908` on freestanding `WASM` or TCP connect/accept errors.
pub fn eval_socket_connection_ctor(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let host = opt_str_arg(args, "host", 0, "localhost")?;
    let mut warns = Vec::new();
    let port_i32 = Vm::arg_by_tag_or_pos(args, "port", 1)
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .ok_or_else(|| rt_err("invalid 'port' in socketConnection"))?;
    let port = u16::try_from(port_i32)
        .map_err(|_| rt_err("'port' out of range 0..65535 in socketConnection"))?;
    let server = opt_bool_arg(vm, args, "server", 2, false)?;
    let mode = ConnOpenMode::parse(&opt_str_arg(args, "open", 4, "a+")?)?;

    let sock_opt = if server {
        let (srv, _) = vm.io_host.sockets.bind_server(port)?;
        let accepted = vm.io_host.sockets.accept_socket(srv)?;
        vm.io_host.sockets.close_server(srv);
        Some(accepted)
    } else {
        None
    };
    let closed = vm.connections.alloc_closed(
        (
            ConnectionSubclass::SockConn,
            format!("->{host}:{port}"),
            mode,
        ),
        ConnectionBackend::TcpClient {
            host,
            port,
            sock: sock_opt,
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    vm.connections.open_typed(closed, mode, &mut vm.io_host)?;
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::SockConn,
    )))
}

/// Evaluates `serverSocket(port)` returning a listening `"servsockconn"` connection.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"servsockconn"` [`FlowResult`] carrying a `"port"` integer attribute.
///
/// # Errors
/// Propagates `E0908` on freestanding `WASM` or TCP bind failure.
pub fn eval_server_socket_ctor(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let mut warns = Vec::new();
    let port_i32 = Vm::arg_by_tag_or_pos(args, "port", 0)
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .ok_or_else(|| rt_err("invalid 'port' in serverSocket"))?;
    let port = u16::try_from(port_i32)
        .map_err(|_| rt_err("'port' out of range 0..65535 in serverSocket"))?;
    let (srv_id, bound_port) = vm.io_host.sockets.bind_server(port)?;
    let mode = ConnOpenMode::READ_TEXT;
    let closed = vm.connections.alloc_closed(
        (
            ConnectionSubclass::ServSockConn,
            format!("localhost:{bound_port}"),
            mode,
        ),
        ConnectionBackend::TcpServer {
            port: bound_port,
            server: srv_id,
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    let _ = vm.connections.open_typed(closed, mode, &mut vm.io_host);
    let mut val = make_connection_rval(closed.id(), ConnectionSubclass::ServSockConn);
    let port_ri = RInteger::from_finite_i32(i32::from(bound_port)).unwrap_or(RInteger::ZERO);
    let _ = val.attrs_mut(&mut vm.cow_copies).map(|at| {
        at.custom
            .insert("port".to_owned(), RVal::scalar_int(port_ri))
    });
    Ok(EvalOutput::vis(val))
}

/// Evaluates `socketAccept(socket, blocking = FALSE, open = "a+")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Accepted `"sockconn"` [`FlowResult`].
///
/// # Errors
/// Propagates invalid server handle or accept errors.
pub fn eval_socket_accept(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let srv_val = Vm::arg_by_tag_or_pos(args, "socket", 0).unwrap_or(&RVal::Null);
    let mode = ConnOpenMode::parse(&opt_str_arg(args, "open", 2, "a+")?)?;
    let (_, srv_rec) = vm.resolve_connection_rec(srv_val)?;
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
    let client_sock = vm.io_host.sockets.accept_socket(srv_handle)?;
    let closed = vm.connections.alloc_closed(
        (
            ConnectionSubclass::SockConn,
            format!("<-localhost:{port}"),
            mode,
        ),
        ConnectionBackend::TcpClient {
            host: "localhost".to_owned(),
            port,
            sock: Some(client_sock),
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    let _ = vm.connections.open_typed(closed, mode, &mut vm.io_host);
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::SockConn,
    )))
}

/// Evaluates `socketSelect(socklist, write = FALSE, timeout = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Logical readiness vector [`FlowResult`].
///
/// # Errors
/// Propagates invalid socket connection errors.
pub fn eval_socket_select(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let list_val = Vm::arg_by_tag_or_pos(args, "socklist", 0).unwrap_or(&RVal::Null);
    let elems = to_list_elems(list_val)?;
    let write_flags = match Vm::arg_by_tag_or_pos(args, "write", 1) {
        Some(wv) => to_lgl_vec(wv)?,
        None => vec![RLogical::False],
    };
    let mut ready = Vec::with_capacity(elems.len());
    for (idx, item) in elems.iter().enumerate() {
        let (_, rec) = vm.resolve_connection_rec(item)?;
        let w_flag = write_flags
            .get(idx.checked_rem(write_flags.len()).unwrap_or(0))
            .copied()
            .unwrap_or(RLogical::False)
            == RLogical::True;
        let is_ready = if let ConnectionBackend::TcpClient {
            sock: Some(sock_id),
            ..
        } = rec.backend
        {
            vm.io_host.sockets.socket_select_ready(sock_id, w_flag)?
        } else if w_flag {
            rec.mode.writable()
        } else {
            rec.cursor < rec.buffer.len()
        };
        ready.push(RLogical::from_bool(is_ready));
    }
    Ok(EvalOutput::vis(RVal::lgl_vec(ready)))
}
