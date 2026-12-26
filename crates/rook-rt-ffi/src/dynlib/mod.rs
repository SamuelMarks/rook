// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal `DynLibPort` dynamic shared-library loader (`rook-rt-ffi::dynlib`).
//!
//! Decouples OS shared-object loading (`dlopen`/`dlsym` on Unix, `LoadLibraryExW`/`GetProcAddress`
//! on Windows `MSVC`, and `E0908` [`rook_error::RookError::WasmUnsupportedOperation`] on
//! freestanding WASM) from runtime evaluation via [`DynLibPort`] and [`InMemoryDynLibAdapter`],
//! ensuring 100.00% deterministic branch test coverage across every platform.

/// POSIX (`dlopen`/`dlsym`) and Win32 (`LoadLibraryExW`/`GetProcAddress`) OS dynamic loaders.
///
mod posix_win32;

pub use posix_win32::{
    PosixDlLoader, PosixDlcloseFn, PosixDlerrorFn, PosixDlopenFn, PosixDlsymFn, PosixRtldDialect,
    Win32DllLoader, Win32FreeLibraryFn, Win32GetLastErrorFn, Win32GetProcAddressFn,
    Win32LoadLibraryExWFn, default_host_dynlib_port,
};

use crate::ffi_handle::{RegisteredFfiSymbol, RookDllRegistrar};
use core::ffi::c_void;
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::path::Path;

/// Maximum pointer argument count supported by direct `.C` and `.Fortran` void-subroutine calls.
pub const MAX_DOT_C_ARGS: usize = 8;

/// Dynamic library symbol visibility and binding-time options (`dyn.load(x, local, now)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DynLibOpenFlags {
    /// When `true` (`local = TRUE`), keeps symbols local (`RTLD_LOCAL`) rather than global (`RTLD_GLOBAL`).
    pub local: bool,
    /// When `true` (`now = TRUE`), resolves relocations immediately (`RTLD_NOW`) rather than lazily (`RTLD_LAZY`).
    pub now: bool,
}

impl Default for DynLibOpenFlags {
    /// Returns R's default `dyn.load` flags (`local = TRUE, now = TRUE`).
    ///
    /// # Returns
    /// Default [`DynLibOpenFlags`].
    fn default() -> Self {
        Self {
            local: true,
            now: true,
        }
    }
}

/// Foreign calling convention category for registered or dynamically resolved DLL routines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ForeignRoutineAbi {
    /// `.C` void function receiving typed mutable data pointers (`double*`, `int32_t*`, `char**`, `uint8_t*`).
    DotC,
    /// `.Call` zero-copy `RookHandle(RookContext*, size_t, const RookHandle*)` entrypoint.
    DotCall,
    /// `.Fortran` void subroutine receiving mutable numerical pointers with trailing-underscore symbol convention.
    DotFortran,
    /// `.External` variadic zero-copy `RookHandle` entrypoint.
    DotExternal,
}

impl ForeignRoutineAbi {
    /// Canonical R `type` string accepted by `is.loaded` and `getDLLRegisteredRoutines`.
    ///
    /// # Returns
    /// Static routine category label (`"C"`, `"Call"`, `"Fortran"`, or `"External"`).
    #[must_use]
    pub const fn r_type_label(self) -> &'static str {
        match self {
            Self::DotC => "C",
            Self::DotCall => "Call",
            Self::DotFortran => "Fortran",
            Self::DotExternal => "External",
        }
    }

    /// Canonical S3 class name attached to entries in `getDLLRegisteredRoutines()`.
    ///
    /// # Returns
    /// Static S3 routine class (`"CRoutine"`, `"CallRoutine"`, `"FortranRoutine"`, or `"ExternalRoutine"`).
    #[must_use]
    pub const fn s3_routine_class(self) -> &'static str {
        match self {
            Self::DotC => "CRoutine",
            Self::DotCall => "CallRoutine",
            Self::DotFortran => "FortranRoutine",
            Self::DotExternal => "ExternalRoutine",
        }
    }
}

/// Loaded shared-library metadata record backing R's `"DLLInfo"` S3 objects (`getLoadedDLLs()`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedDllRecord {
    /// Canonical DLL stem name (e.g., `"stats_ext"` for `"/tmp/stats_ext.dylib"`).
    pub name: String,
    /// Resolved filesystem or virtual library path.
    pub path: String,
    /// Opaque non-zero OS / virtual handle token returned by [`DynLibPort::open_library`].
    pub raw_handle: usize,
    /// Whether unregistered symbols may be looked up dynamically via [`DynLibPort::lookup_symbol`].
    pub dynamic_lookup: bool,
    /// Whether callers must supply registered `NativeSymbolInfo` objects (`R_forceSymbols`).
    pub force_symbols: bool,
    /// Registered `.C` routines.
    pub c_routines: Vec<RegisteredFfiSymbol>,
    /// Registered `.Call` routines.
    pub call_routines: Vec<RegisteredFfiSymbol>,
    /// Registered `.Fortran` routines.
    pub fortran_routines: Vec<RegisteredFfiSymbol>,
    /// Registered `.External` routines.
    pub external_routines: Vec<RegisteredFfiSymbol>,
}

impl LoadedDllRecord {
    /// Constructs a [`LoadedDllRecord`] from `name`, `path`, `raw_handle`, and a [`RookDllRegistrar`].
    ///
    /// # Arguments
    /// * `name` - Canonical DLL stem name.
    /// * `path` - Resolved library path.
    /// * `raw_handle` - Non-zero loader handle.
    /// * `reg` - Routine registration table populated by `Rook_init_<name>` / `R_init_<name>`.
    ///
    /// # Returns
    /// Initialized [`LoadedDllRecord`].
    #[must_use]
    pub fn from_registrar(
        name: String,
        path: String,
        raw_handle: usize,
        reg: RookDllRegistrar,
    ) -> Self {
        Self {
            name,
            path,
            raw_handle,
            dynamic_lookup: reg.dynamic_symbols,
            force_symbols: reg.force_symbols,
            c_routines: reg.c_routines,
            call_routines: reg.call_routines,
            fortran_routines: reg.fortran_routines,
            external_routines: reg.external_routines,
        }
    }

    /// Searches the registered routine table corresponding to `abi` for `symbol`.
    ///
    /// # Arguments
    /// * `abi` - Target [`ForeignRoutineAbi`].
    /// * `symbol` - Routine name (matched case-insensitively with optional trailing `_` for `DotFortran`).
    ///
    /// # Returns
    /// `Some(&RegisteredFfiSymbol)` if found in the registered table, else `None`.
    #[must_use]
    pub fn find_registered(
        &self,
        abi: ForeignRoutineAbi,
        symbol: &str,
    ) -> Option<&RegisteredFfiSymbol> {
        let table = match abi {
            ForeignRoutineAbi::DotC => &self.c_routines,
            ForeignRoutineAbi::DotCall => &self.call_routines,
            ForeignRoutineAbi::DotFortran => &self.fortran_routines,
            ForeignRoutineAbi::DotExternal => &self.external_routines,
        };
        if abi == ForeignRoutineAbi::DotFortran {
            let norm = normalize_fortran_symbol(symbol);
            let bare = norm.trim_end_matches('_');
            table.iter().find(|r| {
                let rn = r.name.to_ascii_lowercase();
                rn == norm || rn.trim_end_matches('_') == bare
            })
        } else {
            table.iter().find(|r| r.name == symbol)
        }
    }
}

/// Extracts the canonical R package/DLL stem from a shared-object path.
///
/// Strips `.so`, `.dylib`, or `.dll` extensions; does **not** strip `"lib"` unless no other stem
/// exists, matching R's `DLLInfo$name` file-stem rule.
///
/// # Arguments
/// * `path` - Filesystem or virtual shared-library path.
///
/// # Returns
/// Non-empty canonical DLL stem string.
#[must_use]
pub fn extract_dll_stem(path: &str) -> String {
    let file_name = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(path);
    let stem = file_name
        .strip_suffix(".dylib")
        .or_else(|| file_name.strip_suffix(".dll"))
        .or_else(|| file_name.strip_suffix(".DLL"))
        .or_else(|| file_name.strip_suffix(".so"))
        .unwrap_or_else(|| {
            Path::new(file_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(file_name)
        });
    if stem.is_empty() {
        "dll".to_owned()
    } else {
        stem.to_owned()
    }
}

/// Normalizes a Fortran subroutine name to lowercase with a single trailing underscore.
///
/// # Arguments
/// * `symbol` - User-supplied Fortran routine name.
///
/// # Returns
/// Normalized linker symbol name.
#[must_use]
pub fn normalize_fortran_symbol(symbol: &str) -> String {
    let lower = symbol.trim().to_ascii_lowercase();
    if lower.ends_with('_') {
        lower
    } else {
        format!("{lower}_")
    }
}

/// Library initialization hook signature (`void Rook_init_<pkg>(RookDllRegistrar*)`).
pub type DllInitHookFn = unsafe extern "C" fn(dll: *mut RookDllRegistrar);

/// Hexagonal port abstracting OS and virtual shared-object loading (`dyn.load` / `dyn.unload`).
pub trait DynLibPort {
    /// Opens a shared library at `path` using `flags`, returning a non-zero handle token.
    ///
    /// # Arguments
    /// * `path` - Resolved shared-object path.
    /// * `flags` - Symbol visibility and relocation-binding flags.
    ///
    /// # Returns
    /// Non-zero opaque library handle token.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] (`E1406`) on loader failure, or
    /// [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding WebAssembly.
    fn open_library(&mut self, path: &str, flags: DynLibOpenFlags) -> RookResult<usize>;

    /// Unloads an open shared library handle previously returned by [`Self::open_library`].
    ///
    /// # Arguments
    /// * `handle` - Opaque library handle token.
    /// * `path` - Library path for error diagnostics.
    ///
    /// # Returns
    /// `Ok(())` when closed cleanly.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] (`E1406`) or [`RookError::WasmUnsupportedOperation`] (`E0908`).
    fn close_library(&mut self, handle: usize, path: &str) -> RookResult<()>;

    /// Looks up exported symbol `symbol` inside `handle`.
    ///
    /// # Arguments
    /// * `handle` - Opaque open library handle token.
    /// * `symbol` - Exported C/Fortran symbol name.
    ///
    /// # Returns
    /// `Ok(Some(address))` when found (`address != 0`), or `Ok(None)` when absent.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] on invalid NUL bytes or closed handle, or
    /// [`RookError::WasmUnsupportedOperation`] (`E0908`) on freestanding WebAssembly.
    fn lookup_symbol(&self, handle: usize, symbol: &str) -> RookResult<Option<usize>>;
}

/// Freestanding WebAssembly [`DynLibPort`] returning [`RookError::WasmUnsupportedOperation`] (`E0908`).
#[derive(Debug, Clone, Copy, Default)]
pub struct WasmUnsupportedDynLibAdapter;

impl DynLibPort for WasmUnsupportedDynLibAdapter {
    /// Rejects `dyn.load` cleanly with [`RookError::WasmUnsupportedOperation`] (`E0908`).
    ///
    /// # Arguments
    /// * `path` - Requested shared library path.
    /// * `_flags` - Unused open flags.
    ///
    /// # Returns
    /// Always `Err(RookError::WasmUnsupportedOperation)`.
    ///
    /// # Errors
    /// Always returns [`RookError::WasmUnsupportedOperation`] (`E0908`).
    fn open_library(&mut self, path: &str, _flags: DynLibOpenFlags) -> RookResult<usize> {
        Err(RookError::WasmUnsupportedOperation {
            operation: "dyn.load",
            detail: format!(
                "shared object '{path}' cannot be loaded dynamically in freestanding WebAssembly; link callables statically via register_foreign_callable"
            ),
        })
    }

    /// Rejects `dyn.unload` cleanly with [`RookError::WasmUnsupportedOperation`] (`E0908`).
    ///
    /// # Arguments
    /// * `_handle` - Unused handle.
    /// * `path` - Requested library path.
    ///
    /// # Returns
    /// Always `Err(RookError::WasmUnsupportedOperation)`.
    ///
    /// # Errors
    /// Always returns [`RookError::WasmUnsupportedOperation`] (`E0908`).
    fn close_library(&mut self, _handle: usize, path: &str) -> RookResult<()> {
        Err(RookError::WasmUnsupportedOperation {
            operation: "dyn.unload",
            detail: format!(
                "shared object '{path}' cannot be unloaded in freestanding WebAssembly"
            ),
        })
    }

    /// Rejects dynamic symbol lookup with [`RookError::WasmUnsupportedOperation`] (`E0908`).
    ///
    /// # Arguments
    /// * `_handle` - Unused handle.
    /// * `symbol` - Requested symbol name.
    ///
    /// # Returns
    /// Always `Err(RookError::WasmUnsupportedOperation)`.
    ///
    /// # Errors
    /// Always returns [`RookError::WasmUnsupportedOperation`] (`E0908`).
    fn lookup_symbol(&self, _handle: usize, symbol: &str) -> RookResult<Option<usize>> {
        Err(RookError::WasmUnsupportedOperation {
            operation: "dlsym",
            detail: format!("symbol '{symbol}' lookup unavailable in freestanding WebAssembly"),
        })
    }
}

/// Virtual shared-object image registered inside [`InMemoryDynLibAdapter`].
#[derive(Debug, Clone, Default)]
pub struct VirtualDynLibImage {
    /// Exported symbol name -> executable function address map.
    pub symbols: BTreeMap<String, usize>,
    /// Optional simulated `open_library` failure message.
    pub fail_on_open: Option<String>,
    /// Optional simulated `close_library` failure message.
    pub fail_on_close: Option<String>,
}

impl VirtualDynLibImage {
    /// Constructs an empty [`VirtualDynLibImage`].
    ///
    /// # Returns
    /// Empty virtual library image.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            symbols: BTreeMap::new(),
            fail_on_open: None,
            fail_on_close: None,
        }
    }

    /// Exports an executable symbol address under `symbol`.
    ///
    /// # Arguments
    /// * `symbol` - Exported C/Fortran symbol name.
    /// * `address` - Non-zero function pointer address.
    ///
    /// # Returns
    /// Updated [`VirtualDynLibImage`] builder.
    #[must_use]
    pub fn with_symbol(mut self, symbol: impl Into<String>, address: usize) -> Self {
        self.symbols.insert(symbol.into(), address);
        self
    }
}

/// Deterministic in-memory [`DynLibPort`] for 100% branch-covered unit suites.
#[derive(Debug, Clone, Default)]
pub struct InMemoryDynLibAdapter {
    /// Registered virtual library images keyed by path.
    images: BTreeMap<String, VirtualDynLibImage>,
    /// Currently open `handle -> (library_path, flags, fail_on_close)` entries.
    open_handles: BTreeMap<usize, (String, DynLibOpenFlags, Option<String>)>,
    /// Monotonic non-zero virtual handle allocator (`0x1000`, `0x2000`, ...).
    next_handle: usize,
}

impl InMemoryDynLibAdapter {
    /// Constructs an empty [`InMemoryDynLibAdapter`].
    ///
    /// # Returns
    /// Initialized [`InMemoryDynLibAdapter`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            images: BTreeMap::new(),
            open_handles: BTreeMap::new(),
            next_handle: 0x1000,
        }
    }

    /// Registers a [`VirtualDynLibImage`] at `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual shared-object path (e.g., `"/virtual/demo.so"`).
    /// * `image` - Exported symbols and optional fault-injection settings.
    pub fn register_image(&mut self, path: impl Into<String>, image: VirtualDynLibImage) {
        self.images.insert(path.into(), image);
    }

    /// Returns the `(path, flags)` pair for an open virtual `handle`, if active.
    ///
    /// # Arguments
    /// * `handle` - Virtual handle token.
    ///
    /// # Returns
    /// Optional `(&str, DynLibOpenFlags)`.
    #[must_use]
    pub fn open_info(&self, handle: usize) -> Option<(&str, DynLibOpenFlags)> {
        self.open_handles
            .get(&handle)
            .map(|(p, f, _)| (p.as_str(), *f))
    }
}

impl DynLibPort for InMemoryDynLibAdapter {
    /// Opens a registered virtual image at `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual shared-object path.
    /// * `flags` - Recorded [`DynLibOpenFlags`].
    ///
    /// # Returns
    /// Non-zero virtual handle token.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] (`E1406`) if `path` is unregistered or `fail_on_open` is set.
    fn open_library(&mut self, path: &str, flags: DynLibOpenFlags) -> RookResult<usize> {
        let Some(img) = self.images.get(path) else {
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: "virtual shared object not found".to_owned(),
            });
        };
        if let Some(reason) = &img.fail_on_open {
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: reason.clone(),
            });
        }
        let close_fault = img.fail_on_close.clone();
        let h = if self.next_handle == 0 {
            0x1000
        } else {
            self.next_handle
        };
        self.next_handle = h.saturating_add(0x1000);
        self.open_handles
            .insert(h, (path.to_owned(), flags, close_fault));
        Ok(h)
    }

    /// Closes an open virtual handle.
    ///
    /// # Arguments
    /// * `handle` - Virtual library handle token.
    /// * `path` - Diagnostic path.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] if `handle` is not open or `fail_on_close` is set.
    fn close_library(&mut self, handle: usize, path: &str) -> RookResult<()> {
        let Some((registered_path, _, fail_on_close)) = self.open_handles.remove(&handle) else {
            return Err(RookError::DynLibLoadFailed {
                library: path.to_owned(),
                detail: format!("virtual handle 0x{handle:x} is not open"),
            });
        };
        if let Some(reason) = fail_on_close {
            return Err(RookError::DynLibLoadFailed {
                library: registered_path,
                detail: reason,
            });
        }
        Ok(())
    }

    /// Resolves `symbol` inside an open virtual library `handle`.
    ///
    /// # Arguments
    /// * `handle` - Virtual library handle token.
    /// * `symbol` - Exported symbol name.
    ///
    /// # Returns
    /// `Ok(Some(address))` if present, else `Ok(None)`.
    ///
    /// # Errors
    /// Returns [`RookError::DynLibLoadFailed`] if `handle` is not currently open.
    fn lookup_symbol(&self, handle: usize, symbol: &str) -> RookResult<Option<usize>> {
        let Some((path, _, _)) = self.open_handles.get(&handle) else {
            return Err(RookError::DynLibLoadFailed {
                library: "<closed>".to_owned(),
                detail: format!("virtual handle 0x{handle:x} is closed"),
            });
        };
        Ok(self
            .images
            .get(path)
            .and_then(|img| img.symbols.get(symbol).copied())
            .filter(|&addr| addr != 0))
    }
}

/// 0-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn0 = unsafe extern "C" fn();
/// 1-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn1 = unsafe extern "C" fn(*mut c_void);
/// 2-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn2 = unsafe extern "C" fn(*mut c_void, *mut c_void);
/// 3-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn3 = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);
/// 4-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn4 = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void);
/// 5-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn5 =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void, *mut c_void);
/// 6-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn6 = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
);
/// 7-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn7 = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
);
/// 8-argument `.C` / `.Fortran` void routine pointer signature.
type DotCFn8 = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
);

/// Invokes a `.C` or `.Fortran` void routine at `fn_addr` with `0..=MAX_DOT_C_ARGS` pointer arguments.
///
/// # Arguments
/// * `fn_addr` - Non-zero function entrypoint address.
/// * `ptrs` - Slice of up to [`MAX_DOT_C_ARGS`] (`8`) mutable buffer pointers.
///
/// # Returns
/// `Ok(())` after the foreign void routine returns.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `fn_addr == 0` or `ptrs.len() > MAX_DOT_C_ARGS`.
///
/// # Safety
/// `fn_addr` must point to a valid `extern "C"` void routine expecting `ptrs.len()` pointer arguments
/// matching the element types and lengths of `ptrs`.
pub unsafe fn invoke_dot_c_pointers(fn_addr: usize, ptrs: &[*mut c_void]) -> RookResult<()> {
    if fn_addr == 0 {
        return Err(RookError::Runtime {
            message: "cannot invoke null .C/.Fortran routine address".to_owned(),
            span: None,
        });
    }
    let raw_fn = core::ptr::with_exposed_provenance::<()>(fn_addr);
    // SAFETY: Caller guarantees `fn_addr` has the `extern "C"` void signature matching `ptrs.len()`.
    unsafe {
        match ptrs {
            [] => core::mem::transmute::<*const (), DotCFn0>(raw_fn)(),
            [p0] => core::mem::transmute::<*const (), DotCFn1>(raw_fn)(*p0),
            [p0, p1] => core::mem::transmute::<*const (), DotCFn2>(raw_fn)(*p0, *p1),
            [p0, p1, p2] => core::mem::transmute::<*const (), DotCFn3>(raw_fn)(*p0, *p1, *p2),
            [p0, p1, p2, p3] => {
                core::mem::transmute::<*const (), DotCFn4>(raw_fn)(*p0, *p1, *p2, *p3);
            }
            [p0, p1, p2, p3, p4] => {
                core::mem::transmute::<*const (), DotCFn5>(raw_fn)(*p0, *p1, *p2, *p3, *p4);
            }
            [p0, p1, p2, p3, p4, p5] => {
                core::mem::transmute::<*const (), DotCFn6>(raw_fn)(*p0, *p1, *p2, *p3, *p4, *p5);
            }
            [p0, p1, p2, p3, p4, p5, p6] => {
                core::mem::transmute::<*const (), DotCFn7>(raw_fn)(
                    *p0, *p1, *p2, *p3, *p4, *p5, *p6,
                );
            }
            [p0, p1, p2, p3, p4, p5, p6, p7] => {
                core::mem::transmute::<*const (), DotCFn8>(raw_fn)(
                    *p0, *p1, *p2, *p3, *p4, *p5, *p6, *p7,
                );
            }
            _ => {
                return Err(RookError::Runtime {
                    message: format!(
                        ".C/.Fortran call exceeds maximum {} arguments (got {})",
                        MAX_DOT_C_ARGS,
                        ptrs.len()
                    ),
                    span: None,
                });
            }
        }
    }
    Ok(())
}
