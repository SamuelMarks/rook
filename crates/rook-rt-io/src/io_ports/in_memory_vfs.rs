// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust virtual filesystem adapter (`rook-rt-io::io_ports::in_memory_vfs`).

use super::{VfsEntryMeta, VfsPort, expand_and_resolve_path, normalize_lexical_path};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::io::{Error, ErrorKind};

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
    /// Returns [`RookError::Io`] if parent directory is missing, target is a dir, or file is read-only.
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
