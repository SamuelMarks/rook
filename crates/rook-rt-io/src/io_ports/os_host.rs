// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Native OS environment, clock, TCP socket, and child-process adapters (`rook-rt-io::io_ports::os_host`).

use super::{
    EnvVarPort, HostServerId, HostSocketId, HostSysInfo, IoClockPort, OsVfsAdapter,
    ProcessSpawnPort, ProcessSpawnRequest, ProcessSpawnResult, SocketPort, VfsPort,
    validate_sleep_duration,
};
use core::num::NonZeroU32;
use rook_error::{IoFailure, RookError, RookResult};
use std::collections::BTreeMap;
use std::io::{Error, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Safe session-layered OS [`EnvVarPort`] (`Sys.setenv` / `Sys.unsetenv` require zero `unsafe`!).
#[derive(Debug, Default)]
pub struct OsEnvAdapter {
    /// Session-local overrides (`Some(val)` = set, `None` = explicitly unset).
    overrides: BTreeMap<String, Option<String>>,
}

impl OsEnvAdapter {
    /// Constructs a fresh [`OsEnvAdapter`].
    ///
    /// # Returns
    /// Initialized [`OsEnvAdapter`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            overrides: BTreeMap::new(),
        }
    }
}

impl EnvVarPort for OsEnvAdapter {
    /// Looks up `key` in session overrides falling back to `std::env::var`.
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    /// `Some(value)` if defined and not unset, else `None`.
    fn get_env(&self, key: &str) -> Option<String> {
        if let Some(ov) = self.overrides.get(key) {
            return ov.clone();
        }
        std::env::var(key).ok()
    }

    /// Merges ambient process environment variables with session overrides.
    ///
    /// # Returns
    /// Ordered `key -> value` map.
    fn all_env(&self) -> BTreeMap<String, String> {
        let mut map: BTreeMap<String, String> = std::env::vars().collect();
        for (k, ov) in &self.overrides {
            match ov {
                Some(v) => {
                    map.insert(k.clone(), v.clone());
                }
                None => {
                    let _ = map.remove(k);
                }
            }
        }
        map
    }

    /// Sets `key = value` in the session-local override table.
    ///
    /// # Arguments
    /// * `key` - Variable name.
    /// * `value` - Variable value.
    fn set_env(&mut self, key: &str, value: &str) {
        self.overrides
            .insert(key.to_owned(), Some(value.to_owned()));
    }

    /// Marks `key` as unset in the session-local override table.
    ///
    /// # Arguments
    /// * `key` - Variable name.
    ///
    /// # Returns
    /// `true`.
    fn unset_env(&mut self, key: &str) -> bool {
        self.overrides.insert(key.to_owned(), None);
        true
    }

    /// Returns the host OS process ID (`std::process::id()`).
    ///
    /// # Returns
    /// Positive 32-bit PID.
    fn get_pid(&self) -> i32 {
        i32::try_from(std::process::id()).unwrap_or(1)
    }

    /// Queries host OS and CPU architecture metadata for `Sys.info()`.
    ///
    /// # Returns
    /// Populated [`HostSysInfo`].
    fn sys_info(&self) -> HostSysInfo {
        let user = self
            .get_env("USER")
            .or_else(|| self.get_env("USERNAME"))
            .unwrap_or_else(|| "rook".to_owned());
        let host = self
            .get_env("HOSTNAME")
            .or_else(|| self.get_env("COMPUTERNAME"))
            .unwrap_or_else(|| "localhost".to_owned());
        HostSysInfo {
            sysname: std::env::consts::OS.to_owned(),
            release: "4.6.0".to_owned(),
            version: "rook-os-host".to_owned(),
            nodename: host,
            machine: std::env::consts::ARCH.to_owned(),
            login: user.clone(),
            user: user.clone(),
            effective_user: user,
        }
    }

    /// Searches host `PATH` directories via `vfs` for executable `name`.
    ///
    /// # Arguments
    /// * `name` - Executable name or path.
    /// * `vfs` - Active [`VfsPort`].
    ///
    /// # Returns
    /// `Some(resolved_path)` if found, else `None`.
    fn which(&self, name: &str, vfs: &dyn VfsPort) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        if name.contains('/') || name.contains('\\') {
            let resolved = vfs.resolve_path(name);
            return vfs
                .metadata(&resolved)
                .filter(|m| !m.is_dir)
                .map(|_| resolved);
        }
        let path_var = self.get_env("PATH").unwrap_or_default();
        for dir in std::env::split_paths(&path_var) {
            for ext in ["", ".exe", ".cmd"] {
                let cand = dir.join(format!("{name}{ext}"));
                let cand_s = cand.to_string_lossy().into_owned();
                if vfs.metadata(&cand_s).is_some_and(|m| !m.is_dir) {
                    return Some(cand_s);
                }
            }
        }
        None
    }
}

/// Host [`IoClockPort`] backed by [`SystemTime`], [`Instant`], and [`std::thread::sleep`].
#[derive(Debug)]
pub struct OsClockAdapter {
    /// Session startup instant.
    start: Instant,
}

impl Default for OsClockAdapter {
    /// Creates an [`OsClockAdapter`] anchored at [`Instant::now`].
    ///
    /// # Returns
    /// Initialized [`OsClockAdapter`].
    fn default() -> Self {
        Self::new()
    }
}

impl OsClockAdapter {
    /// Creates an [`OsClockAdapter`] anchored at [`Instant::now`].
    ///
    /// # Returns
    /// Initialized [`OsClockAdapter`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl IoClockPort for OsClockAdapter {
    /// Samples [`SystemTime::now`] in UTC seconds since `1970-01-01T00:00:00Z`.
    ///
    /// # Returns
    /// Wall-clock epoch seconds.
    fn wall_epoch_secs(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
    }

    /// Samples monotonic elapsed seconds since [`Self::new`].
    ///
    /// # Returns
    /// Elapsed seconds.
    fn elapsed_secs(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// Suspends the active host thread for `secs` seconds via [`std::thread::sleep`].
    ///
    /// # Arguments
    /// * `secs` - Non-negative finite duration in seconds.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `secs` is negative or non-finite.
    fn sleep_secs(&mut self, secs: f64) -> RookResult<()> {
        let dur = validate_sleep_duration(secs)?;
        std::thread::sleep(dur);
        Ok(())
    }
}

/// Host [`SocketPort`] backed by `TcpListener`, `TcpStream`, and clean-room `HTTP/1.1` / `file://`.
#[derive(Debug, Default)]
#[cfg_attr(
    target_arch = "wasm32",
    allow(
        clippy::zero_sized_map_values,
        reason = "std::net TcpStream and TcpListener stubs are zero-sized on wasm32"
    )
)]
pub struct OsSocketAdapter {
    /// Open client TCP streams.
    sockets: BTreeMap<HostSocketId, TcpStream>,
    /// Open listening TCP servers.
    servers: BTreeMap<HostServerId, TcpListener>,
    /// Next 1-based handle sequence counter.
    next_id: u32,
}

#[cfg_attr(
    target_arch = "wasm32",
    allow(
        clippy::zero_sized_map_values,
        reason = "std::net TcpStream and TcpListener stubs are zero-sized on wasm32"
    )
)]
impl OsSocketAdapter {
    /// Constructs an empty [`OsSocketAdapter`].
    ///
    /// # Returns
    /// Initialized [`OsSocketAdapter`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sockets: BTreeMap::new(),
            servers: BTreeMap::new(),
            next_id: 1,
        }
    }

    /// Allocates the next [`NonZeroU32`] socket identifier.
    ///
    /// # Returns
    /// Non-zero 1-based handle.
    fn alloc_nz(&mut self) -> NonZeroU32 {
        let raw = self.next_id.max(1);
        self.next_id = raw.saturating_add(1);
        NonZeroU32::new(raw).unwrap_or(NonZeroU32::MIN)
    }
}

impl SocketPort for OsSocketAdapter {
    /// Fetches `file://` URLs from `vfs` or `http://` URLs via a clean-room `HTTP/1.1` TCP request.
    ///
    /// # Arguments
    /// * `url` - Target `file://` or `http://` URL.
    /// * `vfs` - Active [`VfsPort`].
    ///
    /// # Returns
    /// Response body bytes.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on unsupported scheme or socket error.
    fn fetch_url(&mut self, url: &str, vfs: &dyn VfsPort) -> RookResult<Vec<u8>> {
        if let Some(file_path) = url.strip_prefix("file://") {
            return vfs.read_file(file_path);
        }
        let Some(rest) = url.strip_prefix("http://") else {
            return Err(RookError::io_with_path(
                url,
                Error::new(
                    ErrorKind::Unsupported,
                    "unsupported URL scheme (expected file:// or http://)",
                ),
            ));
        };
        let (authority, path_part) = rest.find('/').map_or((rest, "/"), |idx| {
            (
                rest.get(..idx).unwrap_or(rest),
                rest.get(idx..).unwrap_or("/"),
            )
        });
        let addr = if authority.contains(':') {
            authority.to_owned()
        } else {
            format!("{authority}:80")
        };
        let req =
            format!("GET {path_part} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
        let response_bytes = TcpStream::connect(&addr)
            .and_then(|mut stream| {
                stream.write_all(req.as_bytes()).and_then(|()| {
                    let mut buf = Vec::new();
                    stream.read_to_end(&mut buf).map(|_| buf)
                })
            })
            .map_err(|e| RookError::io_with_path(url, e))?;
        if let Some(split_pos) = response_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            Ok(response_bytes
                .get(split_pos.saturating_add(4)..)
                .unwrap_or(&[])
                .to_vec())
        } else {
            Ok(response_bytes)
        }
    }

    /// Opens a client [`TcpStream`] to `host:port`.
    ///
    /// # Arguments
    /// * `host` - Hostname or IP address.
    /// * `port` - TCP port.
    ///
    /// # Returns
    /// Connected [`HostSocketId`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on connection refusal or DNS failure.
    fn connect_socket(&mut self, host: &str, port: u16) -> RookResult<HostSocketId> {
        TcpStream::connect((host, port))
            .map(|stream| {
                let id = HostSocketId(self.alloc_nz());
                self.sockets.insert(id, stream);
                id
            })
            .map_err(RookError::from)
    }

    /// Binds a [`TcpListener`] on `127.0.0.1:port`.
    ///
    /// # Arguments
    /// * `port` - TCP port (`0` for OS-assigned ephemeral port).
    ///
    /// # Returns
    /// Pair `(server_id, bound_port)`.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if binding fails.
    fn bind_server(&mut self, port: u16) -> RookResult<(HostServerId, u16)> {
        TcpListener::bind(("127.0.0.1", port))
            .and_then(|listener| listener.local_addr().map(|addr| (listener, addr.port())))
            .map(|(listener, bound_port)| {
                let id = HostServerId(self.alloc_nz());
                self.servers.insert(id, listener);
                (id, bound_port)
            })
            .map_err(RookError::from)
    }

    /// Accepts one incoming client connection on `server`.
    ///
    /// # Arguments
    /// * `server` - Open [`HostServerId`].
    ///
    /// # Returns
    /// Accepted client [`HostSocketId`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `server` is unregistered or `accept` fails.
    fn accept_socket(&mut self, server: HostServerId) -> RookResult<HostSocketId> {
        let Some(accept_res) = self.servers.get(&server).map(TcpListener::accept) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::NotConnected, "server socket not open"),
            }));
        };
        accept_res
            .map(|(stream, _)| {
                let id = HostSocketId(self.alloc_nz());
                self.sockets.insert(id, stream);
                id
            })
            .map_err(RookError::from)
    }

    /// Reads up to `max_bytes` from `sock`.
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `max_bytes` - Maximum byte count to read.
    ///
    /// # Returns
    /// Read byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is closed or read fails.
    fn socket_read(&mut self, sock: HostSocketId, max_bytes: usize) -> RookResult<Vec<u8>> {
        let Some(stream) = self.sockets.get_mut(&sock) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::NotConnected, "socket not open"),
            }));
        };
        let mut buf = vec![0_u8; max_bytes.max(1)];
        stream
            .read(&mut buf)
            .map(|n| {
                buf.truncate(n);
                buf
            })
            .map_err(RookError::from)
    }

    /// Writes all bytes in `data` to `sock`.
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `data` - Outbound payload bytes.
    ///
    /// # Returns
    /// Written byte count (`data.len()`).
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is closed or write fails.
    fn socket_write(&mut self, sock: HostSocketId, data: &[u8]) -> RookResult<usize> {
        let Some(stream) = self.sockets.get_mut(&sock) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::NotConnected, "socket not open"),
            }));
        };
        let len = data.len();
        stream
            .write_all(data)
            .map(|()| len)
            .map_err(RookError::from)
    }

    /// Probes non-blocking read (`peek`) or write readiness on `sock`.
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `write` - `true` for write readiness, `false` for non-blocking read readiness.
    ///
    /// # Returns
    /// Readiness boolean.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is unregistered.
    fn socket_select_ready(&self, sock: HostSocketId, write: bool) -> RookResult<bool> {
        let Some(stream) = self.sockets.get(&sock) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::NotConnected, "socket not open"),
            }));
        };
        if write {
            return Ok(true);
        }
        let _ = stream.set_nonblocking(true);
        let mut probe = [0_u8; 1];
        let ready = stream.peek(&mut probe).is_ok_and(|n| n > 0);
        let _ = stream.set_nonblocking(false);
        Ok(ready)
    }

    /// Closes client TCP stream `sock`.
    ///
    /// # Arguments
    /// * `sock` - [`HostSocketId`] to drop.
    fn close_socket(&mut self, sock: HostSocketId) {
        let _ = self.sockets.remove(&sock);
    }

    /// Closes listening TCP server `server`.
    ///
    /// # Arguments
    /// * `server` - [`HostServerId`] to drop.
    fn close_server(&mut self, server: HostServerId) {
        let _ = self.servers.remove(&server);
    }
}

/// Host [`ProcessSpawnPort`] backed by [`Command`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsProcessAdapter;

impl ProcessSpawnPort for OsProcessAdapter {
    /// Spawns `req.command` via [`Command`] and captures exit status, `stdout`, and `stderr`.
    ///
    /// # Arguments
    /// * `req` - [`ProcessSpawnRequest`] specification.
    ///
    /// # Returns
    /// Captured [`ProcessSpawnResult`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if spawning or waiting on the child process fails.
    fn spawn_process(&mut self, req: &ProcessSpawnRequest) -> RookResult<ProcessSpawnResult> {
        let mut cmd = Command::new(&req.command);
        cmd.args(&req.args)
            .current_dir(&req.cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if req.stdin_bytes.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        for (k, v) in &req.env_pairs {
            cmd.env(k, v);
        }
        let output = cmd
            .spawn()
            .and_then(|mut child| {
                if let Some(input) = &req.stdin_bytes {
                    let _ = child.stdin.take().map(|mut cin| cin.write_all(input));
                }
                child.wait_with_output()
            })
            .map_err(|e| RookError::io_with_path(&req.command, e))?;
        Ok(ProcessSpawnResult {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// Production host OS adapter suite combining `Os*Adapter` implementations.
#[derive(Debug, Default)]
pub struct OsHostAdapter {
    /// Host filesystem adapter.
    pub vfs: OsVfsAdapter,
    /// Host environment adapter.
    pub env: OsEnvAdapter,
    /// Host clock adapter.
    pub clock: OsClockAdapter,
    /// Host socket adapter.
    pub sockets: OsSocketAdapter,
    /// Host process spawn adapter.
    pub process: OsProcessAdapter,
}

impl OsHostAdapter {
    /// Constructs a fresh [`OsHostAdapter`].
    ///
    /// # Returns
    /// Initialized [`OsHostAdapter`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            vfs: OsVfsAdapter::new(),
            env: OsEnvAdapter::new(),
            clock: OsClockAdapter::new(),
            sockets: OsSocketAdapter::new(),
            process: OsProcessAdapter,
        }
    }
}
