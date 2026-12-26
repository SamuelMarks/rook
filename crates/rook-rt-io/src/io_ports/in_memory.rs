// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Virtual environment, clock, duplex socket, and process adapters (`rook-rt-io::io_ports::in_memory`).

use super::{
    EnvVarPort, HostServerId, HostSocketId, HostSysInfo, InMemoryVfsAdapter, IoClockPort,
    ProcessSpawnPort, ProcessSpawnRequest, ProcessSpawnResult, SocketPort, VfsPort,
    validate_sleep_duration,
};
use core::num::NonZeroU32;
use rook_error::{IoFailure, RookError, RookResult};
use std::collections::BTreeMap;
use std::io::{Error, ErrorKind};

/// Pure-Rust in-memory [`EnvVarPort`] adapter.
#[derive(Debug, Clone)]
pub struct InMemoryEnvAdapter {
    /// Virtual environment variable table.
    vars: BTreeMap<String, String>,
    /// Virtual process ID.
    pid: i32,
    /// Virtual `Sys.info()` payload.
    info: HostSysInfo,
}

impl Default for InMemoryEnvAdapter {
    /// Creates an [`InMemoryEnvAdapter`] with standard `HOME`, `PATH`, and `R_HOME` defaults.
    ///
    /// # Returns
    /// Initialized [`InMemoryEnvAdapter`].
    fn default() -> Self {
        Self::new(false)
    }
}

impl InMemoryEnvAdapter {
    /// Creates an [`InMemoryEnvAdapter`] for virtual tests or freestanding WebAssembly.
    ///
    /// # Arguments
    /// * `freestanding_wasm` - `true` to report `"WASM"` / `"wasm32"` in [`HostSysInfo`].
    ///
    /// # Returns
    /// Configured [`InMemoryEnvAdapter`].
    #[must_use]
    pub fn new(freestanding_wasm: bool) -> Self {
        let mut vars = BTreeMap::new();
        vars.insert("HOME".to_owned(), "/home/rook".to_owned());
        vars.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
        vars.insert("R_HOME".to_owned(), "/usr/lib/rook".to_owned());
        let (sysname, machine) = if freestanding_wasm {
            ("WASM", "wasm32")
        } else {
            ("RookVirtual", "virtual64")
        };
        Self {
            vars,
            pid: 4242,
            info: HostSysInfo {
                sysname: sysname.to_owned(),
                release: "4.6.0".to_owned(),
                version: "rook-clean-room".to_owned(),
                nodename: "rook-host".to_owned(),
                machine: machine.to_owned(),
                login: "rook".to_owned(),
                user: "rook".to_owned(),
                effective_user: "rook".to_owned(),
            },
        }
    }
}

impl EnvVarPort for InMemoryEnvAdapter {
    /// Looks up virtual environment variable `key`.
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    /// `Some(value)` if bound, `None` otherwise.
    fn get_env(&self, key: &str) -> Option<String> {
        self.vars.get(key).cloned()
    }

    /// Returns a snapshot of all virtual environment variables.
    ///
    /// # Returns
    /// Cloned `key -> value` map.
    fn all_env(&self) -> BTreeMap<String, String> {
        self.vars.clone()
    }

    /// Sets virtual environment variable `key = value`.
    ///
    /// # Arguments
    /// * `key` - Variable name.
    /// * `value` - Variable value.
    fn set_env(&mut self, key: &str, value: &str) {
        self.vars.insert(key.to_owned(), value.to_owned());
    }

    /// Removes virtual environment variable `key`.
    ///
    /// # Arguments
    /// * `key` - Variable name.
    ///
    /// # Returns
    /// `true`.
    fn unset_env(&mut self, key: &str) -> bool {
        let _ = self.vars.remove(key);
        true
    }

    /// Returns the virtual process identifier.
    ///
    /// # Returns
    /// Virtual PID integer.
    fn get_pid(&self) -> i32 {
        self.pid
    }

    /// Returns virtual system metadata.
    ///
    /// # Returns
    /// Cloned [`HostSysInfo`].
    fn sys_info(&self) -> HostSysInfo {
        self.info.clone()
    }

    /// Resolves command `name` against virtual `PATH` directories in `vfs`.
    ///
    /// # Arguments
    /// * `name` - Executable name or path.
    /// * `vfs` - Active [`VfsPort`].
    ///
    /// # Returns
    /// `Some(resolved_path)` if a matching file exists, else `None`.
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
        let sep = if path_var.contains(';') { ';' } else { ':' };
        for dir in path_var.split(sep).filter(|d| !d.is_empty()) {
            for ext in ["", ".exe"] {
                let cand = vfs.resolve_path(&format!("{dir}/{name}{ext}"));
                if vfs.metadata(&cand).is_some_and(|m| !m.is_dir) {
                    return Some(cand);
                }
            }
        }
        None
    }
}

/// Deterministic virtual [`IoClockPort`] advancing instantaneously on `sleep_secs`.
#[derive(Debug, Clone)]
pub struct InMemoryClockAdapter {
    /// Current virtual UTC epoch timestamp in seconds.
    wall_secs: f64,
    /// Current virtual elapsed session time in seconds.
    elapsed: f64,
}

impl Default for InMemoryClockAdapter {
    /// Creates an [`InMemoryClockAdapter`] anchored at `1_700_000_000.0` UTC.
    ///
    /// # Returns
    /// Initialized [`InMemoryClockAdapter`].
    fn default() -> Self {
        Self::new(1_700_000_000.0)
    }
}

impl InMemoryClockAdapter {
    /// Creates an [`InMemoryClockAdapter`] starting at `initial_wall_secs`.
    ///
    /// # Arguments
    /// * `initial_wall_secs` - Initial UTC seconds since Unix epoch.
    ///
    /// # Returns
    /// Initialized [`InMemoryClockAdapter`].
    #[must_use]
    pub const fn new(initial_wall_secs: f64) -> Self {
        Self {
            wall_secs: initial_wall_secs,
            elapsed: 0.0,
        }
    }
}

impl IoClockPort for InMemoryClockAdapter {
    /// Returns the current virtual UTC epoch timestamp in seconds.
    ///
    /// # Returns
    /// Virtual wall-clock seconds.
    fn wall_epoch_secs(&self) -> f64 {
        self.wall_secs
    }

    /// Returns virtual elapsed session time in seconds.
    ///
    /// # Returns
    /// Virtual elapsed seconds.
    fn elapsed_secs(&self) -> f64 {
        self.elapsed
    }

    /// Advances the virtual wall and elapsed clocks by `secs` without sleeping.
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
        let delta = dur.as_secs_f64();
        self.wall_secs += delta;
        self.elapsed += delta;
        Ok(())
    }
}

/// Virtual duplex socket endpoint inside [`InMemorySocketAdapter`].
#[derive(Debug, Clone, Default)]
struct VirtualSocketState {
    /// Inbound unread bytes queued for `socket_read`.
    inbound: Vec<u8>,
    /// Read cursor inside `inbound`.
    read_pos: usize,
    /// Optional peer socket receiving bytes written via `socket_write`.
    peer: Option<HostSocketId>,
}

/// Pure-Rust virtual [`SocketPort`] supporting URL fixtures, virtual sockets, and WASM `E0908` mode.
#[derive(Debug, Clone, Default)]
pub struct InMemorySocketAdapter {
    /// When `true`, network URL and socket calls raise [`RookError::WasmUnsupportedOperation`] (`E0908`).
    pub freestanding_wasm: bool,
    /// Canned `url -> response_bytes` map for virtual HTTP/HTTPS tests.
    pub url_fixtures: BTreeMap<String, Vec<u8>>,
    /// Active virtual client sockets.
    sockets: BTreeMap<HostSocketId, VirtualSocketState>,
    /// Active virtual server sockets mapping `server_id -> (port, pending_clients)`.
    servers: BTreeMap<HostServerId, (u16, Vec<HostSocketId>)>,
    /// Port-to-server lookup table for virtual loopback `connect_socket`.
    port_map: BTreeMap<u16, HostServerId>,
    /// Next 1-based handle sequence counter.
    next_id: u32,
}

impl InMemorySocketAdapter {
    /// Creates a new [`InMemorySocketAdapter`].
    ///
    /// # Arguments
    /// * `freestanding_wasm` - `true` to reject network calls with `E0908`.
    ///
    /// # Returns
    /// Configured [`InMemorySocketAdapter`].
    #[must_use]
    pub const fn new(freestanding_wasm: bool) -> Self {
        Self {
            freestanding_wasm,
            url_fixtures: BTreeMap::new(),
            sockets: BTreeMap::new(),
            servers: BTreeMap::new(),
            port_map: BTreeMap::new(),
            next_id: 1,
        }
    }

    /// Registers a canned URL response payload for deterministic `url()` testing.
    ///
    /// # Arguments
    /// * `url` - Exact URL string.
    /// * `payload` - Response body bytes.
    pub fn insert_url_fixture(&mut self, url: impl Into<String>, payload: Vec<u8>) {
        self.url_fixtures.insert(url.into(), payload);
    }

    /// Allocates the next [`NonZeroU32`] handle word.
    ///
    /// # Returns
    /// Non-zero 1-based identifier.
    fn alloc_nz(&mut self) -> NonZeroU32 {
        let raw = self.next_id.max(1);
        self.next_id = raw.saturating_add(1);
        NonZeroU32::new(raw).unwrap_or(NonZeroU32::MIN)
    }
}

impl SocketPort for InMemorySocketAdapter {
    /// Fetches `file://` via `vfs` or canned `url_fixtures` (`E0908` in freestanding WASM mode).
    ///
    /// # Arguments
    /// * `url` - Target URL string.
    /// * `vfs` - Active [`VfsPort`].
    ///
    /// # Returns
    /// Response byte vector.
    ///
    /// # Errors
    /// Returns `E0908` on freestanding WASM or [`RookError::Io`] if URL fixture is missing.
    fn fetch_url(&mut self, url: &str, vfs: &dyn VfsPort) -> RookResult<Vec<u8>> {
        if let Some(file_path) = url.strip_prefix("file://") {
            return vfs.read_file(file_path);
        }
        if self.freestanding_wasm {
            return Err(RookError::WasmUnsupportedOperation {
                operation: "url",
                detail: "network URL connections require a native or WASI host".to_owned(),
            });
        }
        self.url_fixtures.get(url).cloned().ok_or_else(|| {
            RookError::io_with_path(
                url,
                Error::new(ErrorKind::NotFound, "URL fixture not found"),
            )
        })
    }

    /// Connects a virtual duplex client socket to virtual listening `port`.
    ///
    /// # Arguments
    /// * `_host` - Ignored virtual hostname.
    /// * `port` - Virtual listening port.
    ///
    /// # Returns
    /// Client [`HostSocketId`].
    ///
    /// # Errors
    /// Returns `E0908` on freestanding WASM or [`RookError::Io`] if `port` is not bound.
    fn connect_socket(&mut self, _host: &str, port: u16) -> RookResult<HostSocketId> {
        if self.freestanding_wasm {
            return Err(RookError::WasmUnsupportedOperation {
                operation: "socketConnection",
                detail: "TCP sockets are unavailable on freestanding WebAssembly".to_owned(),
            });
        }
        let Some(&srv_id) = self.port_map.get(&port) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::ConnectionRefused, "virtual port not listening"),
            }));
        };
        let client_id = HostSocketId(self.alloc_nz());
        let accepted_id = HostSocketId(self.alloc_nz());
        self.sockets.insert(
            client_id,
            VirtualSocketState {
                inbound: Vec::new(),
                read_pos: 0,
                peer: Some(accepted_id),
            },
        );
        self.sockets.insert(
            accepted_id,
            VirtualSocketState {
                inbound: Vec::new(),
                read_pos: 0,
                peer: Some(client_id),
            },
        );
        let _ = self
            .servers
            .get_mut(&srv_id)
            .map(|(_, queue)| queue.push(accepted_id));
        Ok(client_id)
    }

    /// Binds a virtual server socket on `port` (`0` assigns a deterministic high port).
    ///
    /// # Arguments
    /// * `port` - Requested TCP port.
    ///
    /// # Returns
    /// Pair `(server_id, bound_port)`.
    ///
    /// # Errors
    /// Returns `E0908` on freestanding WASM or [`RookError::Io`] if `port` is already in use.
    fn bind_server(&mut self, port: u16) -> RookResult<(HostServerId, u16)> {
        if self.freestanding_wasm {
            return Err(RookError::WasmUnsupportedOperation {
                operation: "serverSocket",
                detail: "TCP server sockets are unavailable on freestanding WebAssembly".to_owned(),
            });
        }
        let assigned = if port == 0 {
            let base = u16::try_from(self.next_id & 0x3FFF).unwrap_or(1);
            base.saturating_add(40_000)
        } else {
            port
        };
        if self.port_map.contains_key(&assigned) {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::AddrInUse, "virtual port already in use"),
            }));
        }
        let id = HostServerId(self.alloc_nz());
        self.servers.insert(id, (assigned, Vec::new()));
        self.port_map.insert(assigned, id);
        Ok((id, assigned))
    }

    /// Dequeues one pending accepted peer socket from virtual `server`.
    ///
    /// # Arguments
    /// * `server` - Listening [`HostServerId`].
    ///
    /// # Returns
    /// Accepted [`HostSocketId`].
    ///
    /// # Errors
    /// Returns `E0908` on freestanding WASM or [`RookError::Io`] if `server` has no pending client.
    fn accept_socket(&mut self, server: HostServerId) -> RookResult<HostSocketId> {
        if self.freestanding_wasm {
            return Err(RookError::WasmUnsupportedOperation {
                operation: "socketAccept",
                detail: "TCP server accept is unavailable on freestanding WebAssembly".to_owned(),
            });
        }
        let Some((_, queue)) = self.servers.get_mut(&server) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::NotConnected, "invalid virtual server socket"),
            }));
        };
        if queue.is_empty() {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::WouldBlock, "no pending virtual client"),
            }));
        }
        Ok(queue.remove(0))
    }

    /// Reads up to `max_bytes` from virtual socket `sock`.
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `max_bytes` - Maximum byte count to read.
    ///
    /// # Returns
    /// Read byte slice copy.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is closed.
    fn socket_read(&mut self, sock: HostSocketId, max_bytes: usize) -> RookResult<Vec<u8>> {
        let Some(st) = self.sockets.get_mut(&sock) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::NotConnected, "virtual socket closed"),
            }));
        };
        let avail = st.inbound.len().saturating_sub(st.read_pos);
        let take = avail.min(max_bytes);
        let end = st.read_pos.saturating_add(take);
        let out = st.inbound.get(st.read_pos..end).unwrap_or(&[]).to_vec();
        st.read_pos = end;
        Ok(out)
    }

    /// Appends `data` to the inbound queue of `sock`'s connected peer.
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `data` - Outbound bytes.
    ///
    /// # Returns
    /// Number of bytes written (`data.len()`).
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is closed.
    fn socket_write(&mut self, sock: HostSocketId, data: &[u8]) -> RookResult<usize> {
        let Some(peer_opt) = self.sockets.get(&sock).map(|s| s.peer) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::NotConnected, "virtual socket closed"),
            }));
        };
        let _ = peer_opt
            .and_then(|peer_id| self.sockets.get_mut(&peer_id))
            .map(|peer_st| peer_st.inbound.extend_from_slice(data));
        Ok(data.len())
    }

    /// Reports virtual read/write readiness for `sock`.
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `write` - `true` for write readiness, `false` for unread inbound data.
    ///
    /// # Returns
    /// Readiness boolean.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is closed.
    fn socket_select_ready(&self, sock: HostSocketId, write: bool) -> RookResult<bool> {
        let Some(st) = self.sockets.get(&sock) else {
            return Err(RookError::Io(IoFailure {
                path: None,
                source: Error::new(ErrorKind::NotConnected, "virtual socket closed"),
            }));
        };
        if write {
            Ok(true)
        } else {
            Ok(st.read_pos < st.inbound.len())
        }
    }

    /// Closes virtual client socket `sock`.
    ///
    /// # Arguments
    /// * `sock` - [`HostSocketId`] to remove.
    fn close_socket(&mut self, sock: HostSocketId) {
        let _ = self.sockets.remove(&sock);
    }

    /// Closes virtual server socket `server` and releases its port binding.
    ///
    /// # Arguments
    /// * `server` - [`HostServerId`] to remove.
    fn close_server(&mut self, server: HostServerId) {
        let _ = self
            .servers
            .remove(&server)
            .map(|(port, _)| self.port_map.remove(&port));
    }
}

/// Pure-Rust virtual [`ProcessSpawnPort`] supporting command handlers and WASM `E0908` mode.
#[derive(Debug, Clone, Default)]
pub struct InMemoryProcessAdapter {
    /// When `true`, process spawning raises [`RookError::WasmUnsupportedOperation`] (`E0908`).
    pub freestanding_wasm: bool,
    /// Canned command responses keyed by command name.
    pub handlers: BTreeMap<String, ProcessSpawnResult>,
}

impl InMemoryProcessAdapter {
    /// Creates a new [`InMemoryProcessAdapter`].
    ///
    /// # Arguments
    /// * `freestanding_wasm` - `true` to reject subprocesses with `E0908`.
    ///
    /// # Returns
    /// Configured [`InMemoryProcessAdapter`].
    #[must_use]
    pub fn new(freestanding_wasm: bool) -> Self {
        let mut handlers = BTreeMap::new();
        handlers.insert(
            "echo".to_owned(),
            ProcessSpawnResult {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            },
        );
        Self {
            freestanding_wasm,
            handlers,
        }
    }
}

impl ProcessSpawnPort for InMemoryProcessAdapter {
    /// Simulates running `req` against built-in `"echo"`/`"cat"` or registered `self.handlers`.
    ///
    /// # Arguments
    /// * `req` - [`ProcessSpawnRequest`] specification.
    ///
    /// # Returns
    /// Simulated [`ProcessSpawnResult`].
    ///
    /// # Errors
    /// Returns `E0908` on freestanding WASM or [`RookError::Io`] if `req.command` is unregistered.
    fn spawn_process(&mut self, req: &ProcessSpawnRequest) -> RookResult<ProcessSpawnResult> {
        if self.freestanding_wasm {
            return Err(RookError::WasmUnsupportedOperation {
                operation: "system2",
                detail: "OS subprocesses are unavailable on freestanding WebAssembly".to_owned(),
            });
        }
        if req.command == "echo" {
            let mut line = req.args.join(" ");
            line.push('\n');
            return Ok(ProcessSpawnResult {
                exit_code: 0,
                stdout: line.into_bytes(),
                stderr: Vec::new(),
            });
        }
        if req.command == "cat" {
            return Ok(ProcessSpawnResult {
                exit_code: 0,
                stdout: req.stdin_bytes.clone().unwrap_or_default(),
                stderr: Vec::new(),
            });
        }
        self.handlers.get(&req.command).cloned().ok_or_else(|| {
            RookError::io_with_path(
                &req.command,
                Error::new(ErrorKind::NotFound, "virtual command not registered"),
            )
        })
    }
}

/// Complete deterministic virtual host adapter suite.
#[derive(Debug, Clone, Default)]
pub struct InMemoryHostAdapter {
    /// Virtual filesystem adapter.
    pub vfs: InMemoryVfsAdapter,
    /// Virtual environment adapter.
    pub env: InMemoryEnvAdapter,
    /// Virtual clock adapter.
    pub clock: InMemoryClockAdapter,
    /// Virtual socket adapter.
    pub sockets: InMemorySocketAdapter,
    /// Virtual process adapter.
    pub process: InMemoryProcessAdapter,
}

impl InMemoryHostAdapter {
    /// Constructs a complete [`InMemoryHostAdapter`].
    ///
    /// # Arguments
    /// * `freestanding_wasm` - `true` to raise `E0908` on network and subprocess requests.
    ///
    /// # Returns
    /// Initialized [`InMemoryHostAdapter`].
    #[must_use]
    pub fn new(freestanding_wasm: bool) -> Self {
        Self {
            vfs: InMemoryVfsAdapter::new(),
            env: InMemoryEnvAdapter::new(freestanding_wasm),
            clock: InMemoryClockAdapter::default(),
            sockets: InMemorySocketAdapter::new(freestanding_wasm),
            process: InMemoryProcessAdapter::new(freestanding_wasm),
        }
    }
}
