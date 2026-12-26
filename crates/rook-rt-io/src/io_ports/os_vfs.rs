// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Portable `std::fs`-backed virtual filesystem adapter (`rook-rt-io::io_ports::os_vfs`).

use super::{VfsEntryMeta, VfsPort, resolve_home_dir_with_fallback};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Error, ErrorKind, Write};
use std::path::{Component, PathBuf};
use std::time::UNIX_EPOCH;

/// Portable `std::fs`-backed [`VfsPort`] with session-isolated `cwd`, `tempdir()`, and mode table.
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
    /// Portable 9-bit octal mode table ensuring `Sys.chmod` + `file.mode` parity across OSes.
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
