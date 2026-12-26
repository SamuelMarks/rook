// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! POSIX `dlopen`/`dlsym` and Windows `LoadLibraryExW`/`GetProcAddress` [`DynLibPort`] adapters.

#[cfg(not(any(unix, windows)))]
use super::WasmUnsupportedDynLibAdapter;
use super::{DynLibOpenFlags, DynLibPort};
use core::ffi::{CStr, c_char, c_int, c_void};
use rook_error::{RookError, RookResult};
use std::ffi::CString;

/// POSIX `RTLD_*` bitmask convention (`Darwin` Mach-O vs `Linux`/`BSD` ELF).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosixRtldDialect {
    /// Apple `Darwin` / `macOS` (`RTLD_LAZY = 1, RTLD_NOW = 2, RTLD_LOCAL = 4, RTLD_GLOBAL = 8`).
    DarwinMachO,
    /// `Linux` and `BSD` ELF (`RTLD_LAZY = 1, RTLD_NOW = 2, RTLD_LOCAL = 0, RTLD_GLOBAL = 0x100`).
    LinuxOrBsdElf,
}

impl PosixRtldDialect {
    /// Selects the [`PosixRtldDialect`] corresponding to `os_name` (`std::env::consts::OS`).
    ///
    /// # Arguments
    /// * `os_name` - Operating system identifier (`"macos"`, `"linux"`, etc.).
    ///
    /// # Returns
    /// Matching [`PosixRtldDialect`].
    #[must_use]
    pub fn for_os_name(os_name: &str) -> Self {
        if os_name == "macos" || os_name == "ios" {
            Self::DarwinMachO
        } else {
            Self::LinuxOrBsdElf
        }
    }

    /// Encodes [`DynLibOpenFlags`] into the platform's `dlopen` `mode` integer.
    ///
    /// # Arguments
    /// * `flags` - `local` and `now` booleans.
    ///
    /// # Returns
    /// Bitwise `RTLD_*` mode mask.
    #[must_use]
    pub const fn encode_mode(self, flags: DynLibOpenFlags) -> c_int {
        let bind_bits = if flags.now { 0x2 } else { 0x1 };
        let vis_bits = match (self, flags.local) {
            (Self::DarwinMachO, true) => 0x4,
            (Self::DarwinMachO, false) => 0x8,
            (Self::LinuxOrBsdElf, true) => 0x0,
            (Self::LinuxOrBsdElf, false) => 0x100,
        };
        bind_bits | vis_bits
    }
}

/// Function pointer type for POSIX `dlopen`.
pub type PosixDlopenFn = unsafe extern "C" fn(filename: *const c_char, flags: c_int) -> *mut c_void;

/// Function pointer type for POSIX `dlsym`.
pub type PosixDlsymFn =
    unsafe extern "C" fn(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;

/// Function pointer type for POSIX `dlclose`.
pub type PosixDlcloseFn = unsafe extern "C" fn(handle: *mut c_void) -> c_int;

/// Function pointer type for POSIX `dlerror`.
pub type PosixDlerrorFn = unsafe extern "C" fn() -> *const c_char;

/// Dependency-injected POSIX dynamic-library loader implementing [`DynLibPort`].
#[derive(Clone, Copy)]
pub struct PosixDlLoader {
    /// Target `RTLD_*` bitmask dialect.
    pub dialect: PosixRtldDialect,
    /// `dlopen` entrypoint.
    pub dlopen_fn: PosixDlopenFn,
    /// `dlsym` entrypoint.
    pub dlsym_fn: PosixDlsymFn,
    /// `dlclose` entrypoint.
    pub dlclose_fn: PosixDlcloseFn,
    /// `dlerror` entrypoint.
    pub dlerror_fn: PosixDlerrorFn,
}

impl core::fmt::Debug for PosixDlLoader {
    /// Formats [`PosixDlLoader`] dialect without raw function pointers.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `core::fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PosixDlLoader")
            .field("dialect", &self.dialect)
            .finish_non_exhaustive()
    }
}

impl PosixDlLoader {
    /// Reads the latest `dlerror()` string or returns `fallback` when `dlerror()` returns null.
    ///
    /// # Arguments
    /// * `fallback` - Default error explanation.
    ///
    /// # Returns
    /// Human-readable loader diagnostic string.
    fn last_dlerror_or(&self, fallback: &str) -> String {
        // SAFETY: `dlerror_fn` requires no input arguments and returns null or a thread-local C string.
        let err_ptr = unsafe { (self.dlerror_fn)() };
        if err_ptr.is_null() {
            fallback.to_owned()
        } else {
            // SAFETY: Non-null `dlerror()` points to a NUL-terminated C string.
            unsafe { CStr::from_ptr(err_ptr) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

impl DynLibPort for PosixDlLoader {
    /// Opens `path` via POSIX `dlopen` with `self.dialect.encode_mode(flags)`.
    ///
    /// # Arguments
    /// * `path` - Shared object filesystem path.
    /// * `flags` - `local` and `now` flags.
    ///
    /// # Returns
    /// Non-zero opaque `dlopen` handle address.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] (`E1406`) on NUL-byte paths or null `dlopen` return.
    fn open_library(&mut self, path: &str, flags: DynLibOpenFlags) -> RookResult<usize> {
        let c_path = CString::new(path).map_err(|_| RookError::DynLibLoadFailed {
            library: path.to_owned(),
            detail: "library path contains an embedded NUL byte".to_owned(),
        })?;
        let mode = self.dialect.encode_mode(flags);
        // SAFETY: Clear stale `dlerror` state and pass valid NUL-terminated `c_path` to `dlopen_fn`.
        let handle = unsafe {
            let _ = (self.dlerror_fn)();
            (self.dlopen_fn)(c_path.as_ptr(), mode)
        };
        if handle.is_null() {
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: self.last_dlerror_or("dlopen returned NULL"),
            });
        }
        Ok(handle.addr())
    }

    /// Closes `handle` via POSIX `dlclose`.
    ///
    /// # Arguments
    /// * `handle` - Opaque `dlopen` handle token.
    /// * `path` - Shared object path for diagnostics.
    ///
    /// # Returns
    /// `Ok(())` when `dlclose` returns `0`.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] (`E1406`) on zero handle or non-zero `dlclose` status.
    fn close_library(&mut self, handle: usize, path: &str) -> RookResult<()> {
        if handle == 0 {
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: "cannot dlclose a null library handle".to_owned(),
            });
        }
        let raw_ptr = core::ptr::with_exposed_provenance_mut::<c_void>(handle);
        // SAFETY: `raw_ptr` is a non-null handle previously returned by `dlopen_fn`.
        let rc = unsafe { (self.dlclose_fn)(raw_ptr) };
        if rc != 0 {
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: self.last_dlerror_or("dlclose returned non-zero status"),
            });
        }
        Ok(())
    }

    /// Resolves `symbol` inside `handle` via POSIX `dlsym`.
    ///
    /// # Arguments
    /// * `handle` - Opaque `dlopen` handle token.
    /// * `symbol` - Exported C/Fortran symbol name.
    ///
    /// # Returns
    /// `Ok(Some(addr))` when found, or `Ok(None)` when `dlsym` returns null.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] on zero handle or embedded NUL byte in `symbol`.
    fn lookup_symbol(&self, handle: usize, symbol: &str) -> RookResult<Option<usize>> {
        if handle == 0 {
            return Err(RookError::DynLibLoadFailed {
                library: "<null>".to_owned(),
                detail: "cannot dlsym on a null library handle".to_owned(),
            });
        }
        let c_sym = CString::new(symbol).map_err(|_| RookError::DynLibLoadFailed {
            library: symbol.to_owned(),
            detail: "symbol name contains an embedded NUL byte".to_owned(),
        })?;
        let raw_ptr = core::ptr::with_exposed_provenance_mut::<c_void>(handle);
        // SAFETY: `raw_ptr` is a valid open library handle and `c_sym` is NUL-terminated.
        let sym_ptr = unsafe {
            let _ = (self.dlerror_fn)();
            (self.dlsym_fn)(raw_ptr, c_sym.as_ptr())
        };
        if sym_ptr.is_null() {
            Ok(None)
        } else {
            Ok(Some(sym_ptr.addr()))
        }
    }
}

/// Function pointer type for Win32 `LoadLibraryExW`.
pub type Win32LoadLibraryExWFn =
    unsafe extern "system" fn(path_utf16: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;

/// Function pointer type for Win32 `GetProcAddress`.
pub type Win32GetProcAddressFn =
    unsafe extern "system" fn(module: *mut c_void, proc_name: *const c_char) -> *mut c_void;

/// Function pointer type for Win32 `FreeLibrary`.
pub type Win32FreeLibraryFn = unsafe extern "system" fn(module: *mut c_void) -> i32;

/// Function pointer type for Win32 `GetLastError`.
pub type Win32GetLastErrorFn = unsafe extern "system" fn() -> u32;

/// Dependency-injected Windows `PE`/`DLL` loader implementing [`DynLibPort`].
#[derive(Clone, Copy)]
pub struct Win32DllLoader {
    /// `LoadLibraryExW` entrypoint.
    pub load_library_ex_w: Win32LoadLibraryExWFn,
    /// `GetProcAddress` entrypoint.
    pub get_proc_address: Win32GetProcAddressFn,
    /// `FreeLibrary` entrypoint.
    pub free_library: Win32FreeLibraryFn,
    /// `GetLastError` entrypoint.
    pub get_last_error: Win32GetLastErrorFn,
}

impl core::fmt::Debug for Win32DllLoader {
    /// Formats [`Win32DllLoader`] without raw function pointers.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `core::fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Win32DllLoader").finish_non_exhaustive()
    }
}

impl DynLibPort for Win32DllLoader {
    /// Opens a Windows `.dll` at `path` via `LoadLibraryExW`.
    ///
    /// # Arguments
    /// * `path` - UTF-8 DLL path encoded to NUL-terminated UTF-16.
    /// * `_flags` - Unused on Windows `PE` loader (relocations are resolved eagerly by the PE loader).
    ///
    /// # Returns
    /// Non-zero `HMODULE` handle token.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] (`E1406`) on embedded NUL or null `HMODULE`.
    fn open_library(&mut self, path: &str, _flags: DynLibOpenFlags) -> RookResult<usize> {
        if path.contains('\0') {
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: "DLL path contains an embedded NUL code unit".to_owned(),
            });
        }
        let mut wide: Vec<u16> = path.encode_utf16().collect();
        wide.push(0);
        // SAFETY: `wide` is NUL-terminated UTF-16 and `hFile` is null.
        let hmod = unsafe { (self.load_library_ex_w)(wide.as_ptr(), core::ptr::null_mut(), 0) };
        if hmod.is_null() {
            // SAFETY: `GetLastError` reads thread-local Win32 error code safely.
            let code = unsafe { (self.get_last_error)() };
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: format!("LoadLibraryExW failed with Win32 error 0x{code:08x}"),
            });
        }
        Ok(hmod.addr())
    }

    /// Closes a Windows `HMODULE` via `FreeLibrary`.
    ///
    /// # Arguments
    /// * `handle` - Non-zero `HMODULE` address.
    /// * `path` - DLL path for diagnostics.
    ///
    /// # Returns
    /// `Ok(())` when `FreeLibrary` returns non-zero.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] (`E1406`) on null handle or zero `FreeLibrary` status.
    fn close_library(&mut self, handle: usize, path: &str) -> RookResult<()> {
        if handle == 0 {
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: "cannot FreeLibrary a null HMODULE".to_owned(),
            });
        }
        let raw_ptr = core::ptr::with_exposed_provenance_mut::<c_void>(handle);
        // SAFETY: `raw_ptr` is an open `HMODULE` returned by `load_library_ex_w`.
        let ok = unsafe { (self.free_library)(raw_ptr) };
        if ok == 0 {
            // SAFETY: `GetLastError` reads thread-local Win32 error code safely.
            let code = unsafe { (self.get_last_error)() };
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: format!("FreeLibrary failed with Win32 error 0x{code:08x}"),
            });
        }
        Ok(())
    }

    /// Resolves `symbol` inside `handle` via `GetProcAddress`.
    ///
    /// # Arguments
    /// * `handle` - Non-zero `HMODULE` address.
    /// * `symbol` - Exported symbol name.
    ///
    /// # Returns
    /// `Ok(Some(addr))` when found, or `Ok(None)` when `GetProcAddress` returns null.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] on null handle or embedded NUL byte in `symbol`.
    fn lookup_symbol(&self, handle: usize, symbol: &str) -> RookResult<Option<usize>> {
        if handle == 0 {
            return Err(RookError::DynLibLoadFailed {
                library: "<null>".to_owned(),
                detail: "cannot GetProcAddress on a null HMODULE".to_owned(),
            });
        }
        let c_sym = CString::new(symbol).map_err(|_| RookError::DynLibLoadFailed {
            library: symbol.to_owned(),
            detail: "symbol name contains an embedded NUL byte".to_owned(),
        })?;
        let raw_ptr = core::ptr::with_exposed_provenance_mut::<c_void>(handle);
        // SAFETY: `raw_ptr` is an open `HMODULE` and `c_sym` is NUL-terminated ASCII/UTF-8.
        let proc_ptr = unsafe { (self.get_proc_address)(raw_ptr, c_sym.as_ptr()) };
        if proc_ptr.is_null() {
            Ok(None)
        } else {
            Ok(Some(proc_ptr.addr()))
        }
    }
}

#[cfg(unix)]
unsafe extern "C" {
    /// Host POSIX `dlopen`.
    ///
    /// # Arguments
    /// * `filename` - NUL-terminated shared object path pointer (or null).
    /// * `flags` - Bitwise `RTLD_*` load mode flags.
    ///
    /// # Returns
    /// Non-null opaque handle on success, or null on load failure.
    ///
    /// # Safety
    /// When non-null, `filename` must reference a valid NUL-terminated C string.
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    /// Host POSIX `dlsym`.
    ///
    /// # Arguments
    /// * `handle` - Valid open handle returned by `dlopen`.
    /// * `symbol` - NUL-terminated symbol name C string.
    ///
    /// # Returns
    /// Resolved symbol address, or null if not found.
    ///
    /// # Safety
    /// `handle` must be an active `dlopen` handle and `symbol` must be NUL-terminated.
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    /// Host POSIX `dlclose`.
    ///
    /// # Arguments
    /// * `handle` - Valid open handle returned by `dlopen`.
    ///
    /// # Returns
    /// `0` on success, non-zero on error.
    ///
    /// # Safety
    /// `handle` must be a live handle returned by `dlopen` and not yet closed.
    fn dlclose(handle: *mut c_void) -> c_int;
    /// Host POSIX `dlerror`.
    ///
    /// # Returns
    /// Pointer to thread-local NUL-terminated diagnostic message, or null if no error is pending.
    ///
    /// # Safety
    /// Returned C string pointer is valid only until the next `dlopen`/`dlsym`/`dlclose`/`dlerror` call.
    fn dlerror() -> *const c_char;
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    /// Host Win32 `LoadLibraryExW`.
    ///
    /// # Arguments
    /// * `path_utf16` - NUL-terminated UTF-16 module path pointer.
    /// * `file` - Reserved file handle (must be null).
    /// * `flags` - `LOAD_LIBRARY_*` Win32 flags.
    ///
    /// # Returns
    /// Non-null `HMODULE` on success, or null on failure.
    ///
    /// # Safety
    /// `path_utf16` must point to a valid NUL-terminated UTF-16 string and `file` must be null.
    fn LoadLibraryExW(path_utf16: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    /// Host Win32 `GetProcAddress`.
    ///
    /// # Arguments
    /// * `module` - Valid `HMODULE` returned by `LoadLibraryExW`.
    /// * `proc_name` - NUL-terminated ASCII symbol name pointer.
    ///
    /// # Returns
    /// Exported procedure address, or null if absent.
    ///
    /// # Safety
    /// `module` must be a live `HMODULE` and `proc_name` must be a NUL-terminated C string.
    fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *mut c_void;
    /// Host Win32 `FreeLibrary`.
    ///
    /// # Arguments
    /// * `module` - Valid `HMODULE` returned by `LoadLibraryExW`.
    ///
    /// # Returns
    /// Non-zero on success, `0` on failure.
    ///
    /// # Safety
    /// `module` must be a live `HMODULE` not previously freed.
    fn FreeLibrary(module: *mut c_void) -> i32;
    /// Host Win32 `GetLastError`.
    ///
    /// # Returns
    /// Calling thread's 32-bit Win32 last-error code.
    ///
    /// # Safety
    /// Safe to invoke from any Win32 thread context.
    fn GetLastError() -> u32;
}

/// Constructs the default host [`DynLibPort`] for the target operating system.
///
/// Uses [`PosixDlLoader`] on Unix, [`Win32DllLoader`] on Windows, and
/// `WasmUnsupportedDynLibAdapter` on freestanding WebAssembly.
///
/// # Returns
/// Boxed host [`DynLibPort`].
#[must_use]
pub fn default_host_dynlib_port() -> Box<dyn DynLibPort> {
    #[cfg(unix)]
    {
        Box::new(PosixDlLoader {
            dialect: PosixRtldDialect::for_os_name(std::env::consts::OS),
            dlopen_fn: dlopen,
            dlsym_fn: dlsym,
            dlclose_fn: dlclose,
            dlerror_fn: dlerror,
        })
    }

    #[cfg(windows)]
    {
        Box::new(Win32DllLoader {
            load_library_ex_w: LoadLibraryExW,
            get_proc_address: GetProcAddress,
            free_library: FreeLibrary,
            get_last_error: GetLastError,
        })
    }

    #[cfg(not(any(unix, windows)))]
    {
        Box::new(WasmUnsupportedDynLibAdapter)
    }
}
