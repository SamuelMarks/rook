// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal host I/O ports and generational `ConnectionId` stream engine (`rook-rt-io::io_ports`).
//!
//! Provides [`OsHostAdapter`] and [`InMemoryHostAdapter`] behind [`VfsPort`], [`EnvVarPort`],
//! [`IoClockPort`], [`SocketPort`], and [`ProcessSpawnPort`] with [`rook_core::TypedConn`] validation.

/// Generational [`ConnectionTable`] lifecycle, typestate verification, and buffered stream operations.
///
mod connection_table;

/// R connection domain types, modes, backends, summaries, and [`ConnectionTable`] state definitions.
///
mod connections;

/// Pure-Rust virtual environment, clock, duplex socket, and subprocess adapters.
///
mod in_memory;

/// Deterministic pure-Rust virtual filesystem adapter (`InMemoryVfsAdapter`).
///
mod in_memory_vfs;

/// Native host OS environment, clock, loopback/TCP socket, and child-process adapters.
///
mod os_host;

/// Portable `std::fs`-backed virtual filesystem adapter (`OsVfsAdapter`).
///
mod os_vfs;

pub use connections::{
    ConnDirection, ConnOpenMode, ConnSlotState, ConnWriteDisposition, ConnectionBackend,
    ConnectionRecord, ConnectionSubclass, ConnectionSummary, ConnectionTable, SeekOrigin,
};
pub use in_memory::{
    InMemoryClockAdapter, InMemoryEnvAdapter, InMemoryHostAdapter, InMemoryProcessAdapter,
    InMemorySocketAdapter,
};
pub use in_memory_vfs::InMemoryVfsAdapter;
pub use os_host::{OsClockAdapter, OsEnvAdapter, OsHostAdapter, OsProcessAdapter, OsSocketAdapter};
pub use os_vfs::OsVfsAdapter;

use core::num::NonZeroU32;
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Strongly-typed 1-based handle to an open host or virtual client socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostSocketId(
    /// Non-zero 1-based socket slot identifier.
    pub NonZeroU32,
);

/// Strongly-typed 1-based handle to an open host or virtual listening server socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostServerId(
    /// Non-zero 1-based server socket slot identifier.
    pub NonZeroU32,
);

/// Portable file or directory metadata returned by [`VfsPort::metadata`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VfsEntryMeta {
    /// Logical byte size (`0` for directories).
    pub size: u64,
    /// `true` when the entry is a directory.
    pub is_dir: bool,
    /// Modification timestamp in UTC seconds since `1970-01-01T00:00:00Z`.
    pub mtime_epoch_secs: f64,
    /// Nine-bit POSIX octal permission mask (`0o755`, `0o644`, etc.).
    pub mode_octal: u32,
    /// `true` when write permission is disabled.
    pub readonly: bool,
}

/// System identification fields returned by `Sys.info()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSysInfo {
    /// Operating system kernel name (`"Linux"`, `"Darwin"`, `"Windows"`, `"WASM"`).
    pub sysname: String,
    /// Kernel or runtime release string.
    pub release: String,
    /// OS build or runtime version string.
    pub version: String,
    /// Network hostname.
    pub nodename: String,
    /// CPU hardware architecture (`"x86_64"`, `"aarch64"`, `"wasm32"`).
    pub machine: String,
    /// Login account name.
    pub login: String,
    /// Real user name.
    pub user: String,
    /// Effective user name.
    pub effective_user: String,
}

/// Subprocess execution specification passed to [`ProcessSpawnPort::spawn_process`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpawnRequest {
    /// Executable name or path.
    pub command: String,
    /// Positional command-line arguments.
    pub args: Vec<String>,
    /// Optional standard-input payload piped to the child process.
    pub stdin_bytes: Option<Vec<u8>>,
    /// Additional `KEY=VALUE` environment overrides for the child process.
    pub env_pairs: Vec<(String, String)>,
    /// Working directory path for the child process.
    pub cwd: String,
}

/// Completed subprocess execution output returned by [`ProcessSpawnPort::spawn_process`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpawnResult {
    /// Child process exit status code (`0` on success).
    pub exit_code: i32,
    /// Captured standard output bytes.
    pub stdout: Vec<u8>,
    /// Captured standard error bytes.
    pub stderr: Vec<u8>,
}

/// Hexagonal virtual filesystem port decoupling R file/directory/path operations from `std::fs`.
pub trait VfsPort {
    /// Returns the active session working directory (`getwd()`).
    ///
    /// # Returns
    /// Canonical UTF-8 working directory string.
    fn getcwd(&self) -> String;

    /// Changes the active session working directory to `dir` (`setwd(dir)`).
    ///
    /// # Arguments
    /// * `dir` - Target directory path (relative or absolute).
    ///
    /// # Returns
    /// Previous working directory string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `dir` does not exist or is not a directory.
    fn setwd(&mut self, dir: &str) -> RookResult<String>;

    /// Returns the session home directory used for `~` expansion (`path.expand`).
    ///
    /// # Returns
    /// UTF-8 home directory path.
    fn home_dir(&self) -> String;

    /// Expands `~` and resolves relative `path` against [`Self::getcwd`].
    ///
    /// # Arguments
    /// * `path` - Raw user-supplied path.
    ///
    /// # Returns
    /// Resolved normalized virtual or host path string.
    fn resolve_path(&self, path: &str) -> String;

    /// Reads the full byte contents of `path`.
    ///
    /// # Arguments
    /// * `path` - File path (relative or absolute).
    ///
    /// # Returns
    /// Owned file byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `path` does not exist or is a directory.
    fn read_file(&self, path: &str) -> RookResult<Vec<u8>>;

    /// Writes or appends `data` to `path`, creating the file if absent.
    ///
    /// # Arguments
    /// * `path` - Destination file path.
    /// * `data` - Bytes to write.
    /// * `append` - `true` to append to existing bytes, `false` to truncate/overwrite.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if parent directory is missing, target is a dir, or file is read-only.
    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> RookResult<()>;

    /// Queries metadata for `path`, returning `None` when `path` does not exist.
    ///
    /// # Arguments
    /// * `path` - Candidate file or directory path.
    ///
    /// # Returns
    /// `Some(VfsEntryMeta)` if present, `None` if absent.
    fn metadata(&self, path: &str) -> Option<VfsEntryMeta>;

    /// Creates a directory at `path` (`dir.create`).
    ///
    /// # Arguments
    /// * `path` - Directory path to create.
    /// * `recursive` - `true` to create missing parent directories.
    /// * `mode_octal` - Nine-bit POSIX octal mode (`0o777` default, masked by `umask`).
    ///
    /// # Returns
    /// `true` if newly created, `false` if already present or parent missing.
    fn create_dir(&mut self, path: &str, recursive: bool, mode_octal: u32) -> bool;

    /// Removes a file or directory at `path` (`file.remove` / `unlink`).
    ///
    /// # Arguments
    /// * `path` - File or directory path to delete.
    /// * `recursive` - `true` to recursively remove non-empty directories.
    ///
    /// # Returns
    /// `true` if removed, `false` if missing or directory removal disallowed.
    fn remove_path(&mut self, path: &str, recursive: bool) -> bool;

    /// Renames or moves `from` to `to` (`file.rename`).
    ///
    /// # Arguments
    /// * `from` - Existing source path.
    /// * `to` - Destination path.
    ///
    /// # Returns
    /// `true` on success, `false` on failure.
    fn rename_path(&mut self, from: &str, to: &str) -> bool;

    /// Copies a regular file `from` to `to` (`file.copy`).
    ///
    /// # Arguments
    /// * `from` - Source file path.
    /// * `to` - Destination file or directory path.
    /// * `overwrite` - Whether overwriting an existing file at `to` is permitted.
    ///
    /// # Returns
    /// `true` on success, `false` if source missing or destination exists with `!overwrite`.
    fn copy_file(&mut self, from: &str, to: &str, overwrite: bool) -> bool;

    /// Updates POSIX octal permissions on `path` (`Sys.chmod`).
    ///
    /// # Arguments
    /// * `path` - Target file or directory path.
    /// * `mode_octal` - Requested 9-bit octal mode.
    /// * `use_umask` - Whether to clear bits set in the session `umask`.
    ///
    /// # Returns
    /// `true` if updated, `false` if `path` does not exist.
    fn chmod(&mut self, path: &str, mode_octal: u32, use_umask: bool) -> bool;

    /// Queries or updates the session file-creation `umask` (`Sys.umask`).
    ///
    /// # Arguments
    /// * `new_mask` - `Some(mask)` to update and return previous mask, or `None` to query only.
    ///
    /// # Returns
    /// Previous 9-bit octal `umask`.
    fn umask(&mut self, new_mask: Option<u32>) -> u32;

    /// Lists immediate `(entry_name, is_dir)` children of `dir` sorted lexicographically.
    ///
    /// # Arguments
    /// * `dir` - Directory path to enumerate.
    ///
    /// # Returns
    /// Sorted `(name, is_dir)` pairs (empty if `dir` does not exist or is not a directory).
    fn list_dir(&self, dir: &str) -> Vec<(String, bool)>;

    /// Returns (creating if needed) the session-isolated temporary directory (`tempdir()`).
    ///
    /// # Arguments
    /// * `recreate_if_missing` - `true` (`tempdir(check = TRUE)`) to ensure the directory exists.
    ///
    /// # Returns
    /// Temporary directory path string.
    fn temp_dir(&mut self, recreate_if_missing: bool) -> String;

    /// Generates a unique candidate temporary file path (`tempfile(pattern, tmpdir, fileext)`).
    ///
    /// # Arguments
    /// * `pattern` - Filename prefix.
    /// * `tmpdir` - Parent temporary directory.
    /// * `fileext` - Optional extension suffix (e.g. `".csv"`).
    ///
    /// # Returns
    /// Non-colliding candidate temporary file path.
    fn next_temp_path(&mut self, pattern: &str, tmpdir: &str, fileext: &str) -> String;
}

/// Hexagonal environment-variable and OS process metadata port (`Sys.getenv`, `Sys.setenv`, `Sys.info`).
pub trait EnvVarPort {
    /// Looks up a single environment variable by `key`.
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    /// `Some(value)` if defined, otherwise `None`.
    fn get_env(&self, key: &str) -> Option<String>;

    /// Returns all active environment variables sorted by key.
    ///
    /// # Returns
    /// Ordered `key -> value` map.
    fn all_env(&self) -> BTreeMap<String, String>;

    /// Sets `key = value` in the session environment without mutating global `libc` state.
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    /// * `value` - Environment variable value.
    fn set_env(&mut self, key: &str, value: &str);

    /// Removes `key` from the session environment (`Sys.unsetenv`).
    ///
    /// # Arguments
    /// * `key` - Environment variable name to remove.
    ///
    /// # Returns
    /// `true` when unset succeeded.
    fn unset_env(&mut self, key: &str) -> bool;

    /// Returns the active or virtual process identifier (`Sys.getpid()`).
    ///
    /// # Returns
    /// Positive 32-bit process ID.
    fn get_pid(&self) -> i32;

    /// Returns platform identification fields (`Sys.info()`).
    ///
    /// # Returns
    /// Populated [`HostSysInfo`].
    fn sys_info(&self) -> HostSysInfo;

    /// Searches `PATH` entries via `vfs` to locate executable `name` (`Sys.which`).
    ///
    /// # Arguments
    /// * `name` - Command name or path.
    /// * `vfs` - Active [`VfsPort`] used to probe candidate paths.
    ///
    /// # Returns
    /// Resolved executable path or `None` if not found.
    fn which(&self, name: &str, vfs: &dyn VfsPort) -> Option<String>;
}

/// Hexagonal wall-clock, elapsed timer, and `Sys.sleep` port.
pub trait IoClockPort {
    /// Returns UTC seconds since `1970-01-01T00:00:00Z`.
    ///
    /// # Returns
    /// Epoch seconds `f64`.
    fn wall_epoch_secs(&self) -> f64;

    /// Returns monotonic seconds elapsed since session startup.
    ///
    /// # Returns
    /// Non-negative elapsed seconds `f64`.
    fn elapsed_secs(&self) -> f64;

    /// Suspends execution (or advances virtual time) by `secs` seconds (`Sys.sleep`).
    ///
    /// # Arguments
    /// * `secs` - Non-negative finite sleep duration in seconds.
    ///
    /// # Returns
    /// `Ok(())` on valid duration.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `secs` is negative, `NaN`, or infinite.
    fn sleep_secs(&mut self, secs: f64) -> RookResult<()>;
}

/// Hexagonal network URL and TCP socket port (`url`, `socketConnection`, `serverSocket`).
pub trait SocketPort {
    /// Fetches raw payload bytes from `url` (`file://` or `http://`).
    ///
    /// # Arguments
    /// * `url` - Target URL string.
    /// * `vfs` - Active [`VfsPort`] for `file://` URL resolution.
    ///
    /// # Returns
    /// Downloaded byte payload.
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or
    /// [`RookError::Io`] on network error.
    fn fetch_url(&mut self, url: &str, vfs: &dyn VfsPort) -> RookResult<Vec<u8>>;

    /// Connects a client TCP stream to `host:port`.
    ///
    /// # Arguments
    /// * `host` - Hostname or IPv4/IPv6 literal.
    /// * `port` - TCP port number.
    ///
    /// # Returns
    /// Connected [`HostSocketId`].
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or
    /// [`RookError::Io`] on connection refusal.
    fn connect_socket(&mut self, host: &str, port: u16) -> RookResult<HostSocketId>;

    /// Binds a listening TCP server socket on `127.0.0.1:port` (`0` picks an ephemeral port).
    ///
    /// # Arguments
    /// * `port` - Requested TCP listening port.
    ///
    /// # Returns
    /// Pair `(server_id, bound_port)`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or
    /// [`RookError::Io`] if bind fails.
    fn bind_server(&mut self, port: u16) -> RookResult<(HostServerId, u16)>;

    /// Accepts one pending client connection from `server` (`socketAccept`).
    ///
    /// # Arguments
    /// * `server` - Listening [`HostServerId`].
    ///
    /// # Returns
    /// Accepted client [`HostSocketId`].
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or
    /// [`RookError::Io`] if invalid/closed.
    fn accept_socket(&mut self, server: HostServerId) -> RookResult<HostSocketId>;

    /// Reads up to `max_bytes` from `sock`.
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `max_bytes` - Maximum byte count to read.
    ///
    /// # Returns
    /// Read byte vector (empty at EOF).
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is invalid or read fails.
    fn socket_read(&mut self, sock: HostSocketId, max_bytes: usize) -> RookResult<Vec<u8>>;

    /// Writes `data` to `sock`.
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `data` - Outbound payload bytes.
    ///
    /// # Returns
    /// Number of bytes written.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is invalid or write fails.
    fn socket_write(&mut self, sock: HostSocketId, data: &[u8]) -> RookResult<usize>;

    /// Checks whether `sock` is ready for reading (`write = false`) or writing (`write = true`).
    ///
    /// # Arguments
    /// * `sock` - Open [`HostSocketId`].
    /// * `write` - `true` to query write readiness, `false` for read readiness.
    ///
    /// # Returns
    /// `true` if ready, `false` otherwise.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `sock` is unregistered.
    fn socket_select_ready(&self, sock: HostSocketId, write: bool) -> RookResult<bool>;

    /// Closes client socket `sock`.
    ///
    /// # Arguments
    /// * `sock` - [`HostSocketId`] to close.
    fn close_socket(&mut self, sock: HostSocketId);

    /// Closes listening server socket `server`.
    ///
    /// # Arguments
    /// * `server` - [`HostServerId`] to close.
    fn close_server(&mut self, server: HostServerId);
}

/// Hexagonal child-process spawning port (`system`, `system2`, `pipe`).
pub trait ProcessSpawnPort {
    /// Spawns a child command according to `req` and captures its exit status and output streams.
    ///
    /// # Arguments
    /// * `req` - [`ProcessSpawnRequest`] specification.
    ///
    /// # Returns
    /// [`ProcessSpawnResult`] containing `exit_code`, `stdout`, and `stderr`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or
    /// [`RookError::Io`] if process launch fails.
    fn spawn_process(&mut self, req: &ProcessSpawnRequest) -> RookResult<ProcessSpawnResult>;
}

/// Composite host I/O adapter bundle injected into an R evaluation session.
pub struct HostIoBundle {
    /// Virtual or OS filesystem port.
    pub vfs: Box<dyn VfsPort>,
    /// Virtual or OS environment variable and process info port.
    pub env: Box<dyn EnvVarPort>,
    /// Virtual or OS wall/elapsed clock and sleep port.
    pub clock: Box<dyn IoClockPort>,
    /// Virtual or OS network URL and TCP socket port.
    pub sockets: Box<dyn SocketPort>,
    /// Virtual or OS subprocess spawning port.
    pub process: Box<dyn ProcessSpawnPort>,
}

impl HostIoBundle {
    /// Selects the default [`HostIoBundle`] for `(arch, os)` (`std::env::consts::{ARCH, OS}`).
    ///
    /// Freestanding WebAssembly (`arch == "wasm32"` and `os == "unknown"`) uses
    /// [`Self::in_memory_wasm_guest`]; native Linux/macOS/Windows and `WASI` use [`Self::os_default`].
    ///
    /// # Arguments
    /// * `arch` - Target CPU architecture identifier.
    /// * `os` - Target operating system identifier.
    ///
    /// # Returns
    /// Configured [`HostIoBundle`].
    #[must_use]
    pub fn for_target(arch: &str, os: &str) -> Self {
        if (arch.eq_ignore_ascii_case("wasm32") || arch.eq_ignore_ascii_case("wasm64"))
            && !os.eq_ignore_ascii_case("wasi")
        {
            Self::in_memory_wasm_guest()
        } else {
            Self::os_default()
        }
    }

    /// Constructs a production OS-backed [`HostIoBundle`] (`OsHostAdapter` suite).
    ///
    /// # Returns
    /// OS-backed [`HostIoBundle`].
    #[must_use]
    pub fn os_default() -> Self {
        let host = OsHostAdapter::new();
        Self {
            vfs: Box::new(host.vfs),
            env: Box::new(host.env),
            clock: Box::new(host.clock),
            sockets: Box::new(host.sockets),
            process: Box::new(host.process),
        }
    }

    /// Constructs a deterministic in-memory [`HostIoBundle`] with virtual socket & process simulation.
    ///
    /// # Returns
    /// Pure-Rust virtual [`HostIoBundle`].
    #[must_use]
    pub fn in_memory() -> Self {
        let mem = InMemoryHostAdapter::new(false);
        Self {
            vfs: Box::new(mem.vfs),
            env: Box::new(mem.env),
            clock: Box::new(mem.clock),
            sockets: Box::new(mem.sockets),
            process: Box::new(mem.process),
        }
    }

    /// Constructs a freestanding WebAssembly [`HostIoBundle`] (`MemoryVfs` + `E0908` network/process guards).
    ///
    /// # Returns
    /// Freestanding WebAssembly [`HostIoBundle`].
    #[must_use]
    pub fn in_memory_wasm_guest() -> Self {
        let mem = InMemoryHostAdapter::new(true);
        Self {
            vfs: Box::new(mem.vfs),
            env: Box::new(mem.env),
            clock: Box::new(mem.clock),
            sockets: Box::new(mem.sockets),
            process: Box::new(mem.process),
        }
    }
}

/// Normalizes forward/backslash separators to `'/'` and resolves `.` and `..` segments lexically.
///
/// # Arguments
/// * `raw` - Absolute or joined path string.
///
/// # Returns
/// Normalized POSIX-style virtual path (preserving Windows drive prefixes such as `C:/...`).
#[must_use]
pub fn normalize_lexical_path(raw: &str) -> String {
    let unified = raw.replace('\\', "/");
    let (prefix, rest) = if let Some(colon_rest) = unified.get(1..)
        && colon_rest.starts_with(":/")
    {
        (
            unified.get(..2).unwrap_or(""),
            unified.get(2..).unwrap_or("/"),
        )
    } else {
        ("", unified.as_str())
    };
    let is_abs = !prefix.is_empty() || unified.starts_with('/');
    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if !stack.is_empty() {
                let _ = stack.pop();
            }
        } else {
            stack.push(seg);
        }
    }
    if is_abs {
        if stack.is_empty() {
            format!("{prefix}/")
        } else {
            format!("{prefix}/{}", stack.join("/"))
        }
    } else if stack.is_empty() {
        ".".to_owned()
    } else {
        stack.join("/")
    }
}

/// Expands a leading `~` or `~/...` prefix using `home` and joins relative paths against `cwd`.
///
/// # Arguments
/// * `path` - User-supplied path string.
/// * `cwd` - Active working directory.
/// * `home` - Session home directory.
///
/// # Returns
/// Resolved normalized path string.
#[must_use]
pub fn expand_and_resolve_path(path: &str, cwd: &str, home: &str) -> String {
    let expanded = if path == "~" {
        home.to_owned()
    } else if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        format!("{home}/{rest}")
    } else {
        path.to_owned()
    };
    let is_abs = expanded.starts_with('/')
        || expanded.starts_with('\\')
        || (expanded.len() >= 2 && expanded.as_bytes().get(1) == Some(&b':'));
    if is_abs {
        normalize_lexical_path(&expanded)
    } else {
        normalize_lexical_path(&format!("{cwd}/{expanded}"))
    }
}

/// Validates and converts a sleep duration `secs` to [`Duration`].
///
/// # Arguments
/// * `secs` - Requested sleep duration in seconds.
///
/// # Returns
/// Validated [`Duration`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `secs` is negative or non-finite.
pub fn validate_sleep_duration(secs: f64) -> RookResult<Duration> {
    if !secs.is_finite() || secs < 0.0 {
        return Err(RookError::Runtime {
            message: "invalid 'time' value in Sys.sleep".to_owned(),
            span: None,
        });
    }
    Ok(Duration::from_secs_f64(secs))
}

/// Selects the session home directory from optional `HOME`, `USERPROFILE`, or `fallback_cwd`.
///
/// # Arguments
/// * `home_env` - Optional `HOME` path.
/// * `userprofile_env` - Optional `USERPROFILE` path.
/// * `fallback_cwd` - Fallback working directory when neither variable is set.
///
/// # Returns
/// Resolved home [`PathBuf`].
#[must_use]
pub fn resolve_home_dir_with_fallback(
    home_env: Option<PathBuf>,
    userprofile_env: Option<PathBuf>,
    fallback_cwd: &Path,
) -> PathBuf {
    home_env
        .or(userprofile_env)
        .unwrap_or_else(|| fallback_cwd.to_path_buf())
}

/// Splits a command string into a [`ProcessSpawnRequest`] for `host_os` (`cmd /C` vs `sh -c`).
///
/// # Arguments
/// * `command_line` - Command string passed to `pipe()` or `system()`.
/// * `cwd` - Working directory string.
/// * `stdin_bytes` - Optional standard-input payload.
/// * `host_os` - Target OS name (`std::env::consts::OS`).
///
/// # Returns
/// [`ProcessSpawnRequest`] ready for [`ProcessSpawnPort::spawn_process`].
#[must_use]
pub fn build_shell_command_request_for_os(
    command_line: &str,
    cwd: &str,
    stdin_bytes: Option<Vec<u8>>,
    host_os: &str,
) -> ProcessSpawnRequest {
    let parts: Vec<&str> = command_line.split_whitespace().collect();
    let has_shell_meta = command_line
        .chars()
        .any(|c| matches!(c, '|' | ';' | '&' | '>' | '<' | '$' | '\'' | '"'));
    if !has_shell_meta && let Some((&prog, rest)) = parts.split_first() {
        return ProcessSpawnRequest {
            command: prog.to_owned(),
            args: rest.iter().map(|&s| s.to_owned()).collect(),
            stdin_bytes,
            env_pairs: Vec::new(),
            cwd: cwd.to_owned(),
        };
    }
    let (shell, flag) = if host_os.eq_ignore_ascii_case("windows") {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    ProcessSpawnRequest {
        command: shell.to_owned(),
        args: vec![flag.to_owned(), command_line.to_owned()],
        stdin_bytes,
        env_pairs: Vec::new(),
        cwd: cwd.to_owned(),
    }
}

/// Splits a command string into a [`ProcessSpawnRequest`] using `std::env::consts::OS`.
///
/// # Arguments
/// * `command_line` - Command string passed to `pipe()` or `system()`.
/// * `cwd` - Working directory string.
/// * `stdin_bytes` - Optional standard-input payload.
///
/// # Returns
/// [`ProcessSpawnRequest`] ready for [`ProcessSpawnPort::spawn_process`].
#[must_use]
pub fn build_shell_command_request(
    command_line: &str,
    cwd: &str,
    stdin_bytes: Option<Vec<u8>>,
) -> ProcessSpawnRequest {
    build_shell_command_request_for_os(command_line, cwd, stdin_bytes, std::env::consts::OS)
}
