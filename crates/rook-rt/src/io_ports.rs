// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal host I/O ports and generational `ConnectionId` stream engine (`rook-rt::io_ports`).
//!
//! Provides [`OsHostAdapter`] and [`InMemoryHostAdapter`] behind `VfsPort`, `EnvVarPort`,
//! `IoClockPort`, `SocketPort`, and `ProcessSpawnPort` with [`rook_core::TypedConn`] validation.

use crate::compression::{
    CompressionKind, auto_decompress, compress_bytes, gzip_compress, zip_extract_entry,
};
use core::num::NonZeroU32;
use rook_core::{ClosedConn, ConnectionId, ReadWriteConn, ReadableConn, TypedConn, WritableConn};
use rook_error::{IoFailure, RookError, RookResult};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Error, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ============================================================================
// Section 1: Hexagonal Host Port Domain Types & Traits
// ============================================================================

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

    /// Changes the active session working directory to `dir` (`setwd(dir)`), returning the previous working directory.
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
    /// Returns [`RookError::Io`] if parent directory is missing, target is a directory, or file is read-only.
    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> RookResult<()>;

    /// Queries metadata for `path`, returning `Ok(None)` when `path` does not exist.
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
    /// `Ok(true)` if newly created, `Ok(false)` if already present or parent missing.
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
    /// * `new_mask` - `Some(mask)` to update and return previous mask, or `None` to query without mutating.
    ///
    /// # Returns
    /// Previous 9-bit octal `umask`.
    fn umask(&mut self, new_mask: Option<u32>) -> u32;

    /// Lists immediate `(entry_name, is_dir)` children of `dir` sorted lexicographically (`list.files`).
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

    /// Sets `key = value` in the session environment without mutating global `libc` state unsafely.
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
    /// `true` whenunset succeeded.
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

/// Hexagonal network URL and TCP socket port (`url`, `socketConnection`, `serverSocket`, `socketAccept`, `socketSelect`).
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
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or [`RookError::Io`] on network error.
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
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or [`RookError::Io`] on connection refusal.
    fn connect_socket(&mut self, host: &str, port: u16) -> RookResult<HostSocketId>;

    /// Binds a listening TCP server socket on `127.0.0.1:port` (`port == 0` picks an ephemeral port).
    ///
    /// # Arguments
    /// * `port` - Requested TCP listening port.
    ///
    /// # Returns
    /// Pair `(server_id, bound_port)`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or [`RookError::Io`] if bind fails.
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
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or [`RookError::Io`] if invalid/closed.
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

    /// Checks whether `sock` is ready for reading (`write = false`) or writing (`write = true`) (`socketSelect`).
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
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding `WASM`, or [`RookError::Io`] if process launch fails.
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

    /// Constructs a deterministic in-memory [`HostIoBundle`] with full virtual socket & process simulation.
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

// ============================================================================
// Section 2: Path Normalization Helpers (Shared by OS & In-Memory VFS)
// ============================================================================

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

// ============================================================================
// Section 3: Deterministic `InMemoryHostAdapter` (Unit Tests & Freestanding WASM)
// ============================================================================

/// Virtual node stored inside [`InMemoryVfsAdapter`].
#[derive(Debug, Clone)]
enum VirtualFsNode {
    /// Regular virtual file holding raw bytes, mtime, and 9-bit octal mode.
    File {
        /// Stored byte payload.
        bytes: Vec<u8>,
        /// Modification timestamp in UTC epoch seconds.
        mtime: f64,
        /// Nine-bit POSIX octal mode.
        mode: u32,
    },
    /// Virtual directory holding mtime and 9-bit octal mode.
    Dir {
        /// Modification timestamp in UTC epoch seconds.
        mtime: f64,
        /// Nine-bit POSIX octal mode.
        mode: u32,
    },
}

/// Pure-Rust in-memory [`VfsPort`] adapter for deterministic tests and freestanding WebAssembly.
#[derive(Debug, Clone)]
pub struct InMemoryVfsAdapter {
    /// Virtual filesystem tree keyed by normalized absolute path (`"/"`, `"/workspace"`, etc.).
    entries: BTreeMap<String, VirtualFsNode>,
    /// Current virtual working directory.
    cwd: String,
    /// Virtual home directory (`"/home/rook"`).
    home: String,
    /// Virtual session temporary directory (`"/tmp/Rtmp_rook"`).
    tmp_dir: String,
    /// Active 9-bit file creation `umask`.
    umask_val: u32,
    /// Monotonic counter for deterministic `tempfile()` names and timestamps.
    temp_seq: u64,
}

impl Default for InMemoryVfsAdapter {
    /// Creates an [`InMemoryVfsAdapter`] pre-populated with `/`, `/home/rook`, `/workspace`, and `/tmp/Rtmp_rook`.
    ///
    /// # Returns
    /// Initialized [`InMemoryVfsAdapter`].
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryVfsAdapter {
    /// Creates a new [`InMemoryVfsAdapter`] rooted at `/workspace`.
    ///
    /// # Returns
    /// Initialized [`InMemoryVfsAdapter`].
    #[must_use]
    pub fn new() -> Self {
        let mut entries = BTreeMap::new();
        for dir in [
            "/",
            "/home",
            "/home/rook",
            "/workspace",
            "/tmp",
            "/tmp/Rtmp_rook",
        ] {
            entries.insert(
                dir.to_owned(),
                VirtualFsNode::Dir {
                    mtime: 1_700_000_000.0,
                    mode: 0o755,
                },
            );
        }
        Self {
            entries,
            cwd: "/workspace".to_owned(),
            home: "/home/rook".to_owned(),
            tmp_dir: "/tmp/Rtmp_rook".to_owned(),
            umask_val: 0o022,
            temp_seq: 0,
        }
    }

    /// Returns the parent virtual directory of normalized absolute `abs_path`.
    ///
    /// # Arguments
    /// * `abs_path` - Normalized absolute path (`"/a/b"`).
    ///
    /// # Returns
    /// Normalized parent path (`"/a"` or `"/"`).
    fn parent_of(abs_path: &str) -> String {
        match abs_path.rfind('/') {
            Some(0) | None => "/".to_owned(),
            Some(idx) => abs_path.get(..idx).unwrap_or("/").to_owned(),
        }
    }
}

impl VfsPort for InMemoryVfsAdapter {
    /// Returns the active virtual working directory.
    ///
    /// # Returns
    /// Cloned virtual `cwd` string.
    fn getcwd(&self) -> String {
        self.cwd.clone()
    }

    /// Changes the virtual working directory to `dir` if it exists as a directory.
    ///
    /// # Arguments
    /// * `dir` - Target virtual directory path.
    ///
    /// # Returns
    /// Previous virtual working directory string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `dir` does not exist or is a regular file.
    fn setwd(&mut self, dir: &str) -> RookResult<String> {
        let target = self.resolve_path(dir);
        match self.entries.get(&target) {
            Some(VirtualFsNode::Dir { .. }) => {
                let prev = core::mem::replace(&mut self.cwd, target);
                Ok(prev)
            }
            Some(VirtualFsNode::File { .. }) | None => Err(RookError::io_with_path(
                &target,
                Error::new(ErrorKind::NotFound, "cannot change working directory"),
            )),
        }
    }

    /// Returns the virtual home directory (`"/home/rook"`).
    ///
    /// # Returns
    /// Cloned virtual home directory path.
    fn home_dir(&self) -> String {
        self.home.clone()
    }

    /// Expands `~` and resolves relative `path` against `self.cwd`.
    ///
    /// # Arguments
    /// * `path` - User-supplied path string.
    ///
    /// # Returns
    /// Normalized virtual absolute path.
    fn resolve_path(&self, path: &str) -> String {
        expand_and_resolve_path(path, &self.cwd, &self.home)
    }

    /// Reads the byte contents of virtual file `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// Cloned file byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `path` is missing or is a directory.
    fn read_file(&self, path: &str) -> RookResult<Vec<u8>> {
        let key = self.resolve_path(path);
        match self.entries.get(&key) {
            Some(VirtualFsNode::File { bytes, .. }) => Ok(bytes.clone()),
            Some(VirtualFsNode::Dir { .. }) => Err(RookError::io_with_path(
                &key,
                Error::new(ErrorKind::IsADirectory, "path is a directory"),
            )),
            None => Err(RookError::io_with_path(
                &key,
                Error::new(ErrorKind::NotFound, "file not found"),
            )),
        }
    }

    /// Writes or appends `data` into virtual file `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    /// * `data` - Payload bytes to write.
    /// * `append` - `true` to append, `false` to overwrite.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if parent directory is missing, target is a directory, or file is read-only.
    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> RookResult<()> {
        let key = self.resolve_path(path);
        let parent = Self::parent_of(&key);
        if !matches!(self.entries.get(&parent), Some(VirtualFsNode::Dir { .. })) {
            return Err(RookError::io_with_path(
                &key,
                Error::new(ErrorKind::NotFound, "parent directory does not exist"),
            ));
        }
        let default_mode = 0o666 & !self.umask_val;
        match self.entries.get_mut(&key) {
            Some(VirtualFsNode::Dir { .. }) => Err(RookError::io_with_path(
                &key,
                Error::new(ErrorKind::IsADirectory, "cannot write bytes to a directory"),
            )),
            Some(VirtualFsNode::File { bytes, mtime, mode }) => {
                if (*mode & 0o222) == 0 {
                    return Err(RookError::io_with_path(
                        &key,
                        Error::new(ErrorKind::PermissionDenied, "virtual file is read-only"),
                    ));
                }
                if !append {
                    bytes.clear();
                }
                bytes.extend_from_slice(data);
                *mtime += 1.0;
                Ok(())
            }
            None => {
                self.entries.insert(
                    key,
                    VirtualFsNode::File {
                        bytes: data.to_vec(),
                        mtime: 1_700_000_000.0,
                        mode: default_mode,
                    },
                );
                Ok(())
            }
        }
    }

    /// Queries metadata for virtual `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual file or directory path.
    ///
    /// # Returns
    /// `Some(VfsEntryMeta)` if present, `None` otherwise.
    fn metadata(&self, path: &str) -> Option<VfsEntryMeta> {
        let key = self.resolve_path(path);
        match self.entries.get(&key)? {
            VirtualFsNode::File { bytes, mtime, mode } => Some(VfsEntryMeta {
                size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                is_dir: false,
                mtime_epoch_secs: *mtime,
                mode_octal: *mode,
                readonly: (*mode & 0o222) == 0,
            }),
            VirtualFsNode::Dir { mtime, mode } => Some(VfsEntryMeta {
                size: 0,
                is_dir: true,
                mtime_epoch_secs: *mtime,
                mode_octal: *mode,
                readonly: (*mode & 0o222) == 0,
            }),
        }
    }

    /// Creates a virtual directory at `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual directory path.
    /// * `recursive` - `true` to create intermediate directories.
    /// * `mode_octal` - Requested 9-bit octal mode.
    ///
    /// # Returns
    /// `true` if newly created, `false` otherwise.
    fn create_dir(&mut self, path: &str, recursive: bool, mode_octal: u32) -> bool {
        let key = self.resolve_path(path);
        if self.entries.contains_key(&key) {
            return false;
        }
        let eff_mode = (mode_octal & 0o777) & !self.umask_val;
        if recursive {
            let mut cur = String::new();
            for seg in key.split('/').filter(|s| !s.is_empty()) {
                cur.push('/');
                cur.push_str(seg);
                if matches!(self.entries.get(&cur), Some(VirtualFsNode::File { .. })) {
                    return false;
                }
                self.entries
                    .entry(cur.clone())
                    .or_insert(VirtualFsNode::Dir {
                        mtime: 1_700_000_000.0,
                        mode: eff_mode,
                    });
            }
        } else {
            let parent = Self::parent_of(&key);
            if !matches!(self.entries.get(&parent), Some(VirtualFsNode::Dir { .. })) {
                return false;
            }
            self.entries.insert(
                key,
                VirtualFsNode::Dir {
                    mtime: 1_700_000_000.0,
                    mode: eff_mode,
                },
            );
        }
        true
    }

    /// Removes virtual file or directory `path`.
    ///
    /// # Arguments
    /// * `path` - Target virtual path.
    /// * `recursive` - `true` to delete non-empty virtual directories.
    ///
    /// # Returns
    /// `true` if removed, `false` otherwise.
    fn remove_path(&mut self, path: &str, recursive: bool) -> bool {
        let key = self.resolve_path(path);
        if key == "/" {
            return false;
        }
        match self.entries.get(&key) {
            None => false,
            Some(VirtualFsNode::File { .. }) => self.entries.remove(&key).is_some(),
            Some(VirtualFsNode::Dir { .. }) => {
                let prefix = format!("{key}/");
                let has_children = self.entries.keys().any(|k| k.starts_with(&prefix));
                if has_children && !recursive {
                    return false;
                }
                let doomed: Vec<String> = self
                    .entries
                    .keys()
                    .filter(|k| *k == &key || k.starts_with(&prefix))
                    .cloned()
                    .collect();
                for d in doomed {
                    let _ = self.entries.remove(&d);
                }
                true
            }
        }
    }

    /// Renames virtual entry `from` (and any subtree) to `to`.
    ///
    /// # Arguments
    /// * `from` - Source virtual path.
    /// * `to` - Destination virtual path.
    ///
    /// # Returns
    /// `true` on success, `false` otherwise.
    fn rename_path(&mut self, from: &str, to: &str) -> bool {
        let src = self.resolve_path(from);
        let dst = self.resolve_path(to);
        let dst_parent = Self::parent_of(&dst);
        if !self.entries.contains_key(&src)
            || !matches!(
                self.entries.get(&dst_parent),
                Some(VirtualFsNode::Dir { .. })
            )
        {
            return false;
        }
        let prefix = format!("{src}/");
        let moved_keys: Vec<String> = self
            .entries
            .keys()
            .filter(|k| *k == &src || k.starts_with(&prefix))
            .cloned()
            .collect();
        for old_k in moved_keys {
            let _ = self.entries.remove(&old_k).map(|node| {
                let new_k = if old_k == src {
                    dst.clone()
                } else {
                    let tail = old_k.strip_prefix(&prefix).unwrap_or("");
                    format!("{dst}/{tail}")
                };
                self.entries.insert(new_k, node)
            });
        }
        true
    }

    /// Copies virtual regular file `from` to `to`.
    ///
    /// # Arguments
    /// * `from` - Source virtual file path.
    /// * `to` - Destination file or directory path.
    /// * `overwrite` - Whether overwriting an existing destination is allowed.
    ///
    /// # Returns
    /// `true` on success, `false` otherwise.
    fn copy_file(&mut self, from: &str, to: &str, overwrite: bool) -> bool {
        let src = self.resolve_path(from);
        let mut dst = self.resolve_path(to);
        if matches!(self.entries.get(&dst), Some(VirtualFsNode::Dir { .. })) {
            let base = src.rsplit('/').next().unwrap_or("copy");
            dst = normalize_lexical_path(&format!("{dst}/{base}"));
        }
        let Some(VirtualFsNode::File { bytes, mtime, mode }) = self.entries.get(&src).cloned()
        else {
            return false;
        };
        if self.entries.contains_key(&dst) && !overwrite {
            return false;
        }
        let parent = Self::parent_of(&dst);
        if !matches!(self.entries.get(&parent), Some(VirtualFsNode::Dir { .. })) {
            return false;
        }
        self.entries
            .insert(dst, VirtualFsNode::File { bytes, mtime, mode });
        true
    }

    /// Updates 9-bit octal mode on virtual `path`.
    ///
    /// # Arguments
    /// * `path` - Target virtual path.
    /// * `mode_octal` - Requested octal permission mask.
    /// * `use_umask` - `true` to mask against `self.umask_val`.
    ///
    /// # Returns
    /// `true` if updated, `false` if `path` is absent.
    fn chmod(&mut self, path: &str, mode_octal: u32, use_umask: bool) -> bool {
        let key = self.resolve_path(path);
        let eff = if use_umask {
            (mode_octal & 0o777) & !self.umask_val
        } else {
            mode_octal & 0o777
        };
        match self.entries.get_mut(&key) {
            Some(VirtualFsNode::File { mode, .. } | VirtualFsNode::Dir { mode, .. }) => {
                *mode = eff;
                true
            }
            None => false,
        }
    }

    /// Queries or updates the virtual file-creation `umask`.
    ///
    /// # Arguments
    /// * `new_mask` - Optional replacement 9-bit `umask`.
    ///
    /// # Returns
    /// Previous `umask`.
    fn umask(&mut self, new_mask: Option<u32>) -> u32 {
        let prev = self.umask_val;
        if let Some(m) = new_mask {
            self.umask_val = m & 0o777;
        }
        prev
    }

    /// Lists sorted `(entry_name, is_dir)` immediate children of virtual directory `dir`.
    ///
    /// # Arguments
    /// * `dir` - Virtual directory path.
    ///
    /// # Returns
    /// Sorted vector of `(name, is_dir)` pairs.
    fn list_dir(&self, dir: &str) -> Vec<(String, bool)> {
        let key = self.resolve_path(dir);
        if !matches!(self.entries.get(&key), Some(VirtualFsNode::Dir { .. })) {
            return Vec::new();
        }
        let prefix = if key == "/" {
            "/".to_owned()
        } else {
            format!("{key}/")
        };
        let mut out = Vec::new();
        for (k, node) in &self.entries {
            if k == &key {
                continue;
            }
            if let Some(rem) = k.strip_prefix(&prefix)
                && !rem.contains('/')
            {
                let is_d = matches!(node, VirtualFsNode::Dir { .. });
                out.push((rem.to_owned(), is_d));
            }
        }
        out
    }

    /// Returns (and optionally recreates) the virtual session temporary directory.
    ///
    /// # Arguments
    /// * `recreate_if_missing` - `true` to recreate `self.tmp_dir` if deleted.
    ///
    /// # Returns
    /// Virtual temporary directory path.
    fn temp_dir(&mut self, recreate_if_missing: bool) -> String {
        if recreate_if_missing && !self.entries.contains_key(&self.tmp_dir) {
            let td = self.tmp_dir.clone();
            let _ = self.create_dir(&td, true, 0o755);
        }
        self.tmp_dir.clone()
    }

    /// Generates the next unique virtual temporary file path.
    ///
    /// # Arguments
    /// * `pattern` - Filename prefix.
    /// * `tmpdir` - Parent directory path.
    /// * `fileext` - Filename extension suffix.
    ///
    /// # Returns
    /// Unique virtual path string.
    fn next_temp_path(&mut self, pattern: &str, tmpdir: &str, fileext: &str) -> String {
        let base_dir = self.resolve_path(tmpdir);
        loop {
            self.temp_seq = self.temp_seq.saturating_add(1);
            let candidate = normalize_lexical_path(&format!(
                "{base_dir}/{pattern}{:08x}{fileext}",
                self.temp_seq
            ));
            if !self.entries.contains_key(&candidate) {
                return candidate;
            }
        }
    }
}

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

/// Pure-Rust virtual [`SocketPort`] supporting canned URLs, virtual loopback sockets, and `E0908` freestanding WASM mode.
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
    /// Fetches `file://` via `vfs` or canned `url_fixtures` responses (`E0908` in freestanding WASM mode).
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
    /// Returns `E0908` on freestanding WASM or [`RookError::Io`] if `server` is invalid or has no pending client.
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

/// Pure-Rust virtual [`ProcessSpawnPort`] supporting registered command handlers and `E0908` freestanding WASM mode.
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

// ============================================================================
// Section 4: Production `OsHostAdapter` (Linux, macOS, Windows MSVC, & WASI)
// ============================================================================

/// Portable `std::fs`-backed [`VfsPort`] with session-isolated `cwd`, `tempdir()`, and octal mode tracking.
#[derive(Debug)]
pub struct OsVfsAdapter {
    /// Session-scoped current working directory.
    cwd: PathBuf,
    /// Session home directory.
    home: PathBuf,
    /// Lazily created session temporary directory.
    tmp_dir: PathBuf,
    /// Session file-creation `umask`.
    umask_val: u32,
    /// Portable 9-bit octal mode table ensuring `Sys.chmod` + `file.mode` parity on NTFS and Unix alike.
    mode_overrides: BTreeMap<PathBuf, u32>,
    /// Monotonic counter for `tempfile()` uniqueness.
    temp_seq: u64,
}

impl Default for OsVfsAdapter {
    /// Constructs an [`OsVfsAdapter`] anchored at `std::env::current_dir()`.
    ///
    /// # Returns
    /// Initialized [`OsVfsAdapter`].
    fn default() -> Self {
        Self::new()
    }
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

impl OsVfsAdapter {
    /// Constructs an [`OsVfsAdapter`] anchored at the process startup directory.
    ///
    /// # Returns
    /// Initialized [`OsVfsAdapter`].
    #[must_use]
    pub fn new() -> Self {
        let cwd = std::env::current_dir().unwrap_or_default();
        let home = resolve_home_dir_with_fallback(
            std::env::var_os("HOME").map(PathBuf::from),
            std::env::var_os("USERPROFILE").map(PathBuf::from),
            &cwd,
        );
        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("Rtmp_rook_{pid}"));
        Self {
            cwd,
            home,
            tmp_dir,
            umask_val: 0o022,
            mode_overrides: BTreeMap::new(),
            temp_seq: 0,
        }
    }

    /// Resolves `path` against `self.cwd` and `self.home` into a cleaned [`PathBuf`].
    ///
    /// # Arguments
    /// * `path` - User-supplied path string.
    ///
    /// # Returns
    /// Normalized [`PathBuf`].
    fn resolve_path_buf(&self, path: &str) -> PathBuf {
        let expanded = if path == "~" {
            self.home.clone()
        } else if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
            self.home.join(rest)
        } else {
            PathBuf::from(path)
        };
        let joined = if expanded.is_absolute() {
            expanded
        } else {
            self.cwd.join(expanded)
        };
        let mut clean = PathBuf::new();
        for comp in joined.components() {
            if comp == Component::ParentDir {
                let _ = clean.pop();
            } else {
                clean.push(comp.as_os_str());
            }
        }
        clean
    }
}

impl VfsPort for OsVfsAdapter {
    /// Returns the session-scoped current working directory.
    ///
    /// # Returns
    /// UTF-8 working directory string.
    fn getcwd(&self) -> String {
        self.cwd.to_string_lossy().into_owned()
    }

    /// Validates `dir` on the host filesystem and updates the session working directory.
    ///
    /// # Arguments
    /// * `dir` - Target directory path.
    ///
    /// # Returns
    /// Previous working directory string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if `dir` does not exist or is not a directory.
    fn setwd(&mut self, dir: &str) -> RookResult<String> {
        let target = self.resolve_path_buf(dir);
        let meta = fs::metadata(&target).map_err(|e| RookError::io_with_path(&target, e))?;
        if !meta.is_dir() {
            return Err(RookError::io_with_path(
                &target,
                Error::new(ErrorKind::NotADirectory, "not a directory"),
            ));
        }
        let prev = self.getcwd();
        self.cwd = target;
        Ok(prev)
    }

    /// Returns the discovered host home directory.
    ///
    /// # Returns
    /// UTF-8 home directory string.
    fn home_dir(&self) -> String {
        self.home.to_string_lossy().into_owned()
    }

    /// Expands `~` and resolves relative `path` against `self.cwd`.
    ///
    /// # Arguments
    /// * `path` - User-supplied path string.
    ///
    /// # Returns
    /// Resolved host path string.
    fn resolve_path(&self, path: &str) -> String {
        self.resolve_path_buf(path).to_string_lossy().into_owned()
    }

    /// Reads the byte contents of host file `path`.
    ///
    /// # Arguments
    /// * `path` - Host file path.
    ///
    /// # Returns
    /// Owned byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on missing file or permission error.
    fn read_file(&self, path: &str) -> RookResult<Vec<u8>> {
        let p = self.resolve_path_buf(path);
        fs::read(&p).map_err(|e| RookError::io_with_path(&p, e))
    }

    /// Writes or appends `data` to host file `path`.
    ///
    /// # Arguments
    /// * `path` - Destination host file path.
    /// * `data` - Payload bytes.
    /// * `append` - `true` to append, `false` to overwrite.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on open or write failure.
    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> RookResult<()> {
        let p = self.resolve_path_buf(path);
        OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(&p)
            .and_then(|mut file| file.write_all(data))
            .map_err(|e| RookError::io_with_path(&p, e))
    }

    /// Queries portable metadata for host `path`.
    ///
    /// # Arguments
    /// * `path` - Host file or directory path.
    ///
    /// # Returns
    /// `Some(VfsEntryMeta)` if present, `None` otherwise.
    fn metadata(&self, path: &str) -> Option<VfsEntryMeta> {
        let p = self.resolve_path_buf(path);
        let meta = fs::metadata(&p).ok()?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_secs_f64());
        let readonly = meta.permissions().readonly();
        let default_mode = if meta.is_dir() {
            if readonly { 0o555 } else { 0o755 }
        } else if readonly {
            0o444
        } else {
            0o644
        };
        let mode_octal = self.mode_overrides.get(&p).copied().unwrap_or(default_mode);
        Some(VfsEntryMeta {
            size: meta.len(),
            is_dir: meta.is_dir(),
            mtime_epoch_secs: mtime,
            mode_octal,
            readonly,
        })
    }

    /// Creates a host directory at `path`.
    ///
    /// # Arguments
    /// * `path` - Directory path to create.
    /// * `recursive` - `true` to create missing parent directories.
    /// * `mode_octal` - Requested 9-bit octal mode.
    ///
    /// # Returns
    /// `true` if created, `false` otherwise.
    fn create_dir(&mut self, path: &str, recursive: bool, mode_octal: u32) -> bool {
        let p = self.resolve_path_buf(path);
        if p.exists() {
            return false;
        }
        let res = if recursive {
            fs::create_dir_all(&p)
        } else {
            fs::create_dir(&p)
        };
        if res.is_ok() {
            let eff = (mode_octal & 0o777) & !self.umask_val;
            self.mode_overrides.insert(p, eff);
            true
        } else {
            false
        }
    }

    /// Removes host file or directory `path`.
    ///
    /// # Arguments
    /// * `path` - Target host path.
    /// * `recursive` - `true` to remove directory trees recursively.
    ///
    /// # Returns
    /// `true` if removed, `false` otherwise.
    fn remove_path(&mut self, path: &str, recursive: bool) -> bool {
        let p = self.resolve_path_buf(path);
        let Ok(meta) = fs::metadata(&p) else {
            return false;
        };
        let res = if meta.is_dir() {
            if recursive {
                fs::remove_dir_all(&p)
            } else {
                fs::remove_dir(&p)
            }
        } else {
            fs::remove_file(&p)
        };
        if res.is_ok() {
            let _ = self.mode_overrides.remove(&p);
            true
        } else {
            false
        }
    }

    /// Renames host path `from` to `to`.
    ///
    /// # Arguments
    /// * `from` - Source host path.
    /// * `to` - Destination host path.
    ///
    /// # Returns
    /// `true` on success, `false` otherwise.
    fn rename_path(&mut self, from: &str, to: &str) -> bool {
        let src = self.resolve_path_buf(from);
        let dst = self.resolve_path_buf(to);
        fs::rename(src, dst).is_ok()
    }

    /// Copies host file `from` to `to`.
    ///
    /// # Arguments
    /// * `from` - Source host file path.
    /// * `to` - Destination file or directory path.
    /// * `overwrite` - Whether overwriting an existing destination is permitted.
    ///
    /// # Returns
    /// `true` on success, `false` otherwise.
    fn copy_file(&mut self, from: &str, to: &str, overwrite: bool) -> bool {
        let src = self.resolve_path_buf(from);
        let mut dst = self.resolve_path_buf(to);
        if dst.is_dir() {
            dst = dst.join(src.file_name().unwrap_or_default());
        }
        if dst.exists() && !overwrite {
            return false;
        }
        fs::copy(src, dst).is_ok()
    }

    /// Updates write/octal permissions on host `path`.
    ///
    /// # Arguments
    /// * `path` - Target host path.
    /// * `mode_octal` - Requested 9-bit octal mode.
    /// * `use_umask` - `true` to mask against `self.umask_val`.
    ///
    /// # Returns
    /// `true` if updated, `false` otherwise.
    fn chmod(&mut self, path: &str, mode_octal: u32, use_umask: bool) -> bool {
        let p = self.resolve_path_buf(path);
        let Ok(meta) = fs::metadata(&p) else {
            return false;
        };
        let eff = if use_umask {
            (mode_octal & 0o777) & !self.umask_val
        } else {
            mode_octal & 0o777
        };
        let mut perms = meta.permissions();
        perms.set_readonly((eff & 0o222) == 0);
        let _ = fs::set_permissions(&p, perms);
        self.mode_overrides.insert(p, eff);
        true
    }

    /// Queries or updates the session `umask`.
    ///
    /// # Arguments
    /// * `new_mask` - Optional replacement 9-bit `umask`.
    ///
    /// # Returns
    /// Previous `umask`.
    fn umask(&mut self, new_mask: Option<u32>) -> u32 {
        let prev = self.umask_val;
        if let Some(m) = new_mask {
            self.umask_val = m & 0o777;
        }
        prev
    }

    /// Lists sorted `(entry_name, is_dir)` immediate children of host directory `dir`.
    ///
    /// # Arguments
    /// * `dir` - Host directory path.
    ///
    /// # Returns
    /// Sorted vector of `(name, is_dir)` pairs.
    fn list_dir(&self, dir: &str) -> Vec<(String, bool)> {
        let p = self.resolve_path_buf(dir);
        let Ok(rd) = fs::read_dir(&p) else {
            return Vec::new();
        };
        let mut out: Vec<(String, bool)> = rd
            .filter_map(Result::ok)
            .map(|ent| {
                let name = ent.file_name().to_string_lossy().into_owned();
                let is_dir = ent.path().is_dir();
                (name, is_dir)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Returns (creating if needed) the session-isolated host temporary directory.
    ///
    /// # Arguments
    /// * `recreate_if_missing` - `true` to ensure the directory exists on disk.
    ///
    /// # Returns
    /// Temporary directory path string.
    fn temp_dir(&mut self, recreate_if_missing: bool) -> String {
        let _ = recreate_if_missing;
        if !self.tmp_dir.exists() {
            let _ = fs::create_dir_all(&self.tmp_dir);
        }
        self.tmp_dir.to_string_lossy().into_owned()
    }

    /// Generates a unique candidate temporary file path under `tmpdir`.
    ///
    /// # Arguments
    /// * `pattern` - Filename prefix.
    /// * `tmpdir` - Parent directory path.
    /// * `fileext` - Filename extension suffix.
    ///
    /// # Returns
    /// Non-colliding temporary path string.
    fn next_temp_path(&mut self, pattern: &str, tmpdir: &str, fileext: &str) -> String {
        let base = self.resolve_path_buf(tmpdir);
        loop {
            self.temp_seq = self.temp_seq.saturating_add(1);
            let candidate = base.join(format!("{pattern}{:08x}{fileext}", self.temp_seq));
            if !candidate.exists() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
}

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

/// Host [`SocketPort`] backed by `std::net::{TcpListener, TcpStream}` and clean-room `HTTP/1.1` / `file://` fetch.
#[derive(Debug, Default)]
#[cfg_attr(target_arch = "wasm32", allow(clippy::zero_sized_map_values))]
pub struct OsSocketAdapter {
    /// Open client TCP streams.
    sockets: BTreeMap<HostSocketId, TcpStream>,
    /// Open listening TCP servers.
    servers: BTreeMap<HostServerId, TcpListener>,
    /// Next 1-based handle sequence counter.
    next_id: u32,
}

#[cfg_attr(target_arch = "wasm32", allow(clippy::zero_sized_map_values))]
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

/// Host [`ProcessSpawnPort`] backed by [`std::process::Command`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsProcessAdapter;

impl ProcessSpawnPort for OsProcessAdapter {
    /// Spawns `req.command` via [`std::process::Command`] and captures exit status, `stdout`, and `stderr`.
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

// ============================================================================
// Section 5: Generational `ConnectionTable` & `TypedConn` Lifecycle Engine
// ============================================================================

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

    /// Parses an R `open` mode string (`"r"`, `"rt"`, `"rb"`, `"w"`, `"wt"`, `"wb"`, `"a"`, `"at"`, `"ab"`, `"r+"`, `"w+"`, `"a+"`, etc.).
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
    /// Virtual/OS file path with optional transparent compression (`file`, `gzfile`, `bzfile`, `xzfile`, `fifo`).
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

/// Generational connection arena managing `stdin` (`0`), `stdout` (`1`), `stderr` (`2`), and user connections (`3+`).
#[derive(Debug)]
pub struct ConnectionTable {
    /// Zero-indexed slot vector (`slot = idx + 1`, `r_number = idx`).
    slots: Vec<ConnectionRecord>,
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

    /// Converts a [`ConnectionId`] to R's 0-based connection integer (`0 = stdin`, `1 = stdout`, `2 = stderr`, `3+ = user`).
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
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) if `r_num` is negative, out of bounds, or closed.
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
    /// * `subclass` - R connection [`ConnectionSubclass`].
    /// * `description` - Human-readable connection description.
    /// * `initial_mode` - Default [`ConnOpenMode`] used if later opened without explicit mode.
    /// * `backend` - [`ConnectionBackend`] specification.
    /// * `initial_buffer` - Preloaded byte buffer (for `textConnection` / `rawConnection`).
    /// * `encoding` - Character encoding name.
    ///
    /// # Returns
    /// `TypedConn<ClosedConn>` wrapping the newly allocated generational [`ConnectionId`].
    pub fn alloc_closed(
        &mut self,
        subclass: ConnectionSubclass,
        description: String,
        initial_mode: ConnOpenMode,
        backend: ConnectionBackend,
        initial_buffer: Vec<u8>,
        encoding: String,
    ) -> TypedConn<ClosedConn> {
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
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on unregistered, closed, or stale-generation handle.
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
                if mode.truncate_on_open() {
                    host.vfs.write_file(path, &[], false)?;
                    return Ok((Some(Vec::new()), None));
                }
                if mode.append() && host.vfs.metadata(path).is_none() {
                    host.vfs.write_file(path, &[], false)?;
                    return Ok((Some(Vec::new()), None));
                }
                let raw = host.vfs.read_file(path)?;
                let decoded = if *compression == CompressionKind::None {
                    raw
                } else {
                    auto_decompress(&raw)?
                };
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

    /// Opens an allocated closed connection `id` under `mode` (`open(con, open = mode)`).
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
    /// Propagates stale handle (`E1301`), already-open mode conflict (`E1302`), `WASM` `E0908`, or host `Io` errors.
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

    /// Reads up to `max_lines` text lines from `conn` (`None` reads all remaining lines), stripping `\r\n` / `\n`.
    ///
    /// Drains any LIFO `pushBack()` lines before consuming the underlying stream buffer.
    ///
    /// # Arguments
    /// * `conn` - Read-validated connection handle.
    /// * `max_lines` - Optional maximum line count (`n < 0` -> `None`).
    /// * `skip_nul` - `true` to strip embedded `'\0'` bytes instead of truncating/warning.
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
    /// Updates `TextBuffer` completed lines incrementally so live output `textConnection` variables stay synchronized!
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

    /// Flushes any dirty write buffer on `id` to its backing `VfsFile`, `CommandPipe`, or `GzWrapped` target.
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
    /// `Ok(true)` for seekable file and raw connections, `Ok(false)` for pipes, sockets, text connections, and terminals.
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
    /// * `where_pos` - `Some(offset)` to reposition, or `None` (`where = NA`) to query without moving.
    /// * `origin` - [`SeekOrigin`] anchor (`Start`, `Current`, `End`).
    ///
    /// # Returns
    /// Previous 0-based byte offset `u64` prior to repositioning.
    ///
    /// # Errors
    /// Returns `E1301` if closed, or `E1302` (`ConnectionModeViolation`) if `id` is not seekable or target `< 0`.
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

    /// Closes a user connection (`close(con)`), flushing pending writes, releasing sockets, and retiring the slot.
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
        // Finalize any unterminated trailing line on output textConnection before flush.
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

    /// Lists [`ConnectionSummary`] rows for all allocated connections (`showConnections(all)`).
    ///
    /// # Arguments
    /// * `include_std_and_closed` - `true` (`all = TRUE`) to include `stdin`/`stdout`/`stderr` (`0..=2`) and closed user connections; `false` for open user connections (`>= 3`) only.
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

/// Splits a command string into a [`ProcessSpawnRequest`] for `host_os` (`"windows"` -> `cmd /C`, else `sh -c`).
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
