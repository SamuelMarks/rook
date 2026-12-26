// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage tests for [`DynLibPort`] loaders, metadata helpers, and `.C` arity dispatch.

use super::handle_arena_c23_api::exhaustive_c23_kernel;
use core::ffi::{c_char, c_int, c_void};
use rook_error::{RookResult, ensure};
use rook_rt_ffi::{
    DynLibOpenFlags, DynLibPort, ForeignRoutineAbi, InMemoryDynLibAdapter, LoadedDllRecord,
    PosixDlLoader, PosixRtldDialect, RegisteredFfiSymbol, RookCMethodDef, RookCallMethodDef,
    RookDllRegistrar, RookFfiStatus, VirtualDynLibImage, WasmUnsupportedDynLibAdapter,
    Win32DllLoader, default_host_dynlib_port, extract_dll_stem, invoke_dot_c_pointers,
    normalize_fortran_symbol, rook_ffi_force_symbols, rook_ffi_register_routines,
    rook_ffi_use_dynamic_symbols,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Controls whether [`mock_dlerror`] returns null (`0`) or a detail message (`1`).
static MOCK_DL_ERR_MODE: AtomicUsize = AtomicUsize::new(0);
/// Accumulates argument counts across [`c_arity0`]..=[`c_arity8`].
static DOT_C_ARITY_SUM: AtomicUsize = AtomicUsize::new(0);

/// Mock POSIX `dlopen`.
///
/// # Arguments
/// * `path` - NUL-terminated library path.
/// * `_flags` - Ignored `RTLD_*` mode flags.
///
/// # Returns
/// Non-null mock handle or null on simulated failure.
///
/// # Safety
/// `path` must be a valid NUL-terminated C string pointer.
unsafe extern "C" fn mock_dlopen(path: *const c_char, _flags: c_int) -> *mut c_void {
    // SAFETY: Valid C string passed by `PosixDlLoader`.
    let s = unsafe { core::ffi::CStr::from_ptr(path) }.to_string_lossy();
    if s.contains("fail_null_err") {
        MOCK_DL_ERR_MODE.store(0, Ordering::Relaxed);
        core::ptr::null_mut()
    } else if s.contains("fail_msg") {
        MOCK_DL_ERR_MODE.store(1, Ordering::Relaxed);
        core::ptr::null_mut()
    } else {
        core::ptr::with_exposed_provenance_mut(0x5500)
    }
}

/// Mock POSIX `dlsym`.
///
/// # Arguments
/// * `_handle` - Open handle.
/// * `sym` - NUL-terminated symbol name.
///
/// # Returns
/// Non-null address for `"found_sym"`, otherwise null.
///
/// # Safety
/// `sym` must be a valid NUL-terminated C string pointer.
unsafe extern "C" fn mock_dlsym(_handle: *mut c_void, sym: *const c_char) -> *mut c_void {
    // SAFETY: Valid C string passed by `PosixDlLoader`.
    let s = unsafe { core::ffi::CStr::from_ptr(sym) }.to_string_lossy();
    if s == "found_sym" {
        core::ptr::with_exposed_provenance_mut(0x7700)
    } else {
        core::ptr::null_mut()
    }
}

/// Mock POSIX `dlclose`.
///
/// # Arguments
/// * `handle` - Open library handle (`0x9999` simulates failure).
///
/// # Returns
/// `0` on success, `-1` on failure.
///
/// # Safety
/// Safe for any synthetic mock handle address.
unsafe extern "C" fn mock_dlclose(handle: *mut c_void) -> c_int {
    if handle.addr() == 0x9999 {
        MOCK_DL_ERR_MODE.store(1, Ordering::Relaxed);
        -1
    } else {
        0
    }
}

/// Mock POSIX `dlerror`.
///
/// # Returns
/// Detail C string when [`MOCK_DL_ERR_MODE`] is `1`, otherwise null.
///
/// # Safety
/// Safe to invoke from test harnesses.
unsafe extern "C" fn mock_dlerror() -> *const c_char {
    if MOCK_DL_ERR_MODE.load(Ordering::Relaxed) == 1 {
        c"mock dlerror detail".as_ptr()
    } else {
        core::ptr::null()
    }
}

/// Mock Win32 `LoadLibraryExW`.
///
/// # Arguments
/// * `path_utf16` - NUL-terminated UTF-16 path (`!` prefix simulates failure).
/// * `_file` - Reserved file handle.
/// * `_flags` - Win32 load flags.
///
/// # Returns
/// Non-null `HMODULE` or null on failure.
///
/// # Safety
/// `path_utf16` must point to at least one initialized `u16` code unit.
unsafe extern "system" fn mock_win_load(
    path_utf16: *const u16,
    _file: *mut c_void,
    _flags: u32,
) -> *mut c_void {
    // SAFETY: First code unit exists (`NUL` at minimum).
    let first = unsafe { *path_utf16 };
    if first == u16::from(b'!') {
        core::ptr::null_mut()
    } else {
        core::ptr::with_exposed_provenance_mut(0x6600)
    }
}

/// Mock Win32 `GetProcAddress`.
///
/// # Arguments
/// * `_mod` - Open `HMODULE`.
/// * `sym` - NUL-terminated symbol name.
///
/// # Returns
/// Non-null address for `"win_sym"`, otherwise null.
///
/// # Safety
/// `sym` must be a valid NUL-terminated C string pointer.
unsafe extern "system" fn mock_win_proc(_mod: *mut c_void, sym: *const c_char) -> *mut c_void {
    // SAFETY: Valid C string.
    let s = unsafe { core::ffi::CStr::from_ptr(sym) }.to_string_lossy();
    if s == "win_sym" {
        core::ptr::with_exposed_provenance_mut(0x8800)
    } else {
        core::ptr::null_mut()
    }
}

/// Mock Win32 `FreeLibrary`.
///
/// # Arguments
/// * `module` - Open `HMODULE` (`0x9999` simulates failure).
///
/// # Returns
/// `1` on success, `0` on failure.
///
/// # Safety
/// Safe for any synthetic mock `HMODULE` address.
unsafe extern "system" fn mock_win_free(module: *mut c_void) -> i32 {
    i32::from(module.addr() != 0x9999)
}

/// Mock Win32 `GetLastError`.
///
/// # Returns
/// Mock error code `0x7e`.
///
/// # Safety
/// Safe pure constant test stub.
const unsafe extern "system" fn mock_win_err() -> u32 {
    0x7e
}

/// 0-arg `.C` mock.
///
/// # Safety
/// Safe atomic test counter increment.
unsafe extern "C" fn c_arity0() {
    let _ = DOT_C_ARITY_SUM.fetch_add(1, Ordering::Relaxed);
}
/// 1-arg `.C` mock.
///
/// # Safety
/// Ignores raw pointer parameter without dereferencing.
unsafe extern "C" fn c_arity1(_: *mut c_void) {
    let _ = DOT_C_ARITY_SUM.fetch_add(1, Ordering::Relaxed);
}
/// 2-arg `.C` mock.
///
/// # Safety
/// Ignores raw pointer parameters without dereferencing.
unsafe extern "C" fn c_arity2(_: *mut c_void, _: *mut c_void) {
    let _ = DOT_C_ARITY_SUM.fetch_add(2, Ordering::Relaxed);
}
/// 3-arg `.C` mock.
///
/// # Safety
/// Ignores raw pointer parameters without dereferencing.
unsafe extern "C" fn c_arity3(_: *mut c_void, _: *mut c_void, _: *mut c_void) {
    let _ = DOT_C_ARITY_SUM.fetch_add(3, Ordering::Relaxed);
}
/// 4-arg `.C` mock.
///
/// # Safety
/// Ignores raw pointer parameters without dereferencing.
unsafe extern "C" fn c_arity4(_: *mut c_void, _: *mut c_void, _: *mut c_void, _: *mut c_void) {
    let _ = DOT_C_ARITY_SUM.fetch_add(4, Ordering::Relaxed);
}
/// 5-arg `.C` mock.
///
/// # Safety
/// Ignores raw pointer parameters without dereferencing.
unsafe extern "C" fn c_arity5(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
) {
    let _ = DOT_C_ARITY_SUM.fetch_add(5, Ordering::Relaxed);
}
/// 6-arg `.C` mock.
///
/// # Safety
/// Ignores raw pointer parameters without dereferencing.
unsafe extern "C" fn c_arity6(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
) {
    let _ = DOT_C_ARITY_SUM.fetch_add(6, Ordering::Relaxed);
}
/// 7-arg `.C` mock.
///
/// # Safety
/// Ignores raw pointer parameters without dereferencing.
unsafe extern "C" fn c_arity7(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
) {
    let _ = DOT_C_ARITY_SUM.fetch_add(7, Ordering::Relaxed);
}
/// 8-arg `.C` mock.
///
/// # Safety
/// Ignores raw pointer parameters without dereferencing.
unsafe extern "C" fn c_arity8(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
) {
    let _ = DOT_C_ARITY_SUM.fetch_add(8, Ordering::Relaxed);
}

/// Exercises `DynLibOpenFlags`, `ForeignRoutineAbi`, `LoadedDllRecord`, and stem/Fortran helpers.
#[test]
fn dynlib_metadata_and_loaded_record_cover_all_branches() -> RookResult<()> {
    let def_flags = DynLibOpenFlags::default();
    ensure(def_flags.local && def_flags.now, "default flags")?;
    for (abi, lbl, cls) in [
        (ForeignRoutineAbi::DotC, "C", "CRoutine"),
        (ForeignRoutineAbi::DotCall, "Call", "CallRoutine"),
        (ForeignRoutineAbi::DotFortran, "Fortran", "FortranRoutine"),
        (
            ForeignRoutineAbi::DotExternal,
            "External",
            "ExternalRoutine",
        ),
    ] {
        ensure(
            abi.r_type_label() == lbl && abi.s3_routine_class() == cls,
            "ForeignRoutineAbi labels",
        )?;
    }

    let mut reg = RookDllRegistrar::new("pkg");
    reg.c_routines.push(RegisteredFfiSymbol {
        name: "c_fn".to_owned(),
        address: 1,
        num_args: 1,
    });
    reg.call_routines.push(RegisteredFfiSymbol {
        name: "call_fn".to_owned(),
        address: 2,
        num_args: 1,
    });
    reg.fortran_routines.push(RegisteredFfiSymbol {
        name: "daxpy_".to_owned(),
        address: 3,
        num_args: 2,
    });
    reg.fortran_routines.push(RegisteredFfiSymbol {
        name: "dbare".to_owned(),
        address: 5,
        num_args: 1,
    });
    reg.external_routines.push(RegisteredFfiSymbol {
        name: "ext_fn".to_owned(),
        address: 4,
        num_args: -1,
    });
    let rec = LoadedDllRecord::from_registrar("pkg".to_owned(), "/p/pkg.so".to_owned(), 1, reg);
    ensure(
        rec.find_registered(ForeignRoutineAbi::DotC, "c_fn")
            .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotCall, "call_fn")
                .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotFortran, "DAXPY")
                .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotFortran, "daxpy_")
                .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotFortran, "dbare_")
                .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotFortran, "no_such_fort")
                .is_none()
            && rec
                .find_registered(ForeignRoutineAbi::DotExternal, "ext_fn")
                .is_some(),
        "LoadedDllRecord::find_registered all ABIs",
    )?;
    ensure(
        extract_dll_stem("/a/foo.dylib") == "foo"
            && extract_dll_stem("/a/foo.dll") == "foo"
            && extract_dll_stem("/a/foo.DLL") == "foo"
            && extract_dll_stem("/a/foo.so") == "foo"
            && extract_dll_stem("/a/foo.custom") == "foo"
            && extract_dll_stem(".so") == "dll"
            && normalize_fortran_symbol("DGEMV") == "dgemv_"
            && normalize_fortran_symbol("dgemv_") == "dgemv_",
        "stem & fortran symbol helpers",
    )
}

/// Exercises `PosixRtldDialect`, `PosixDlLoader`, and `Win32DllLoader` across all branches.
#[test]
fn dynlib_posix_and_win32_loaders_cover_all_branches() -> RookResult<()> {
    let def_flags = DynLibOpenFlags::default();
    let d_mac = PosixRtldDialect::for_os_name("macos");
    let d_ios = PosixRtldDialect::for_os_name("ios");
    let d_lin = PosixRtldDialect::for_os_name("linux");
    ensure(
        d_mac == PosixRtldDialect::DarwinMachO
            && d_ios == PosixRtldDialect::DarwinMachO
            && d_lin == PosixRtldDialect::LinuxOrBsdElf,
        "dialect classification",
    )?;
    for dialect in [d_mac, d_lin] {
        for local in [true, false] {
            for now in [true, false] {
                ensure(
                    dialect.encode_mode(DynLibOpenFlags { local, now }) > 0,
                    "encode_mode non-zero",
                )?;
            }
        }
    }

    let mut posix = PosixDlLoader {
        dialect: d_lin,
        dlopen_fn: mock_dlopen,
        dlsym_fn: mock_dlsym,
        dlclose_fn: mock_dlclose,
        dlerror_fn: mock_dlerror,
    };
    ensure(
        format!("{posix:?}").contains("PosixDlLoader"),
        "Posix Debug",
    )?;
    ensure(
        posix.open_library("bad\0path", def_flags).is_err()
            && posix.open_library("fail_null_err", def_flags).is_err()
            && posix.open_library("fail_msg", def_flags).is_err()
            && posix.lookup_symbol(0, "x").is_err()
            && posix.close_library(0, "x").is_err()
            && posix.close_library(0x9999, "x").is_err(),
        "PosixDlLoader error branches",
    )?;
    let ph = posix.open_library("ok.so", def_flags)?;
    ensure(
        posix.lookup_symbol(ph, "bad\0sym").is_err()
            && posix.lookup_symbol(ph, "found_sym")? == Some(0x7700)
            && posix.lookup_symbol(ph, "missing")?.is_none(),
        "PosixDlLoader dlsym",
    )?;
    posix.close_library(ph, "ok.so")?;

    let mut win = Win32DllLoader {
        load_library_ex_w: mock_win_load,
        get_proc_address: mock_win_proc,
        free_library: mock_win_free,
        get_last_error: mock_win_err,
    };
    ensure(format!("{win:?}").contains("Win32DllLoader"), "Win32 Debug")?;
    ensure(
        win.open_library("bad\0dll", def_flags).is_err()
            && win.open_library("!fail.dll", def_flags).is_err()
            && win.lookup_symbol(0, "x").is_err()
            && win.close_library(0, "x").is_err()
            && win.close_library(0x9999, "x").is_err(),
        "Win32DllLoader error branches",
    )?;
    let wh = win.open_library("ok.dll", def_flags)?;
    ensure(
        win.lookup_symbol(wh, "bad\0sym").is_err()
            && win.lookup_symbol(wh, "win_sym")? == Some(0x8800)
            && win.lookup_symbol(wh, "missing")?.is_none(),
        "Win32DllLoader GetProcAddress",
    )?;
    win.close_library(wh, "ok.dll")
}

/// Exercises `WasmUnsupportedDynLibAdapter`, `default_host_dynlib_port`, and `InMemoryDynLibAdapter`.
#[test]
fn dynlib_wasm_host_and_in_memory_adapters_cover_all_branches() -> RookResult<()> {
    let def_flags = DynLibOpenFlags::default();
    let mut wasm = WasmUnsupportedDynLibAdapter;
    ensure(
        wasm.open_library("a.so", def_flags).is_err()
            && wasm.close_library(1, "a.so").is_err()
            && wasm.lookup_symbol(1, "f").is_err(),
        "WasmUnsupportedDynLibAdapter E0908",
    )?;
    let mut host_port = default_host_dynlib_port();
    let _ = host_port.open_library("/definitely_nonexistent_rook_test_lib_12345.so", def_flags);

    let mut mem = InMemoryDynLibAdapter::default();
    let _ = InMemoryDynLibAdapter::new();
    mem.register_image(
        "good.so",
        VirtualDynLibImage::new().with_symbol("sym1", 0x42),
    );
    mem.register_image(
        "fail_open.so",
        VirtualDynLibImage {
            symbols: BTreeMap::new(),
            fail_on_open: Some("open denied".to_owned()),
            fail_on_close: None,
        },
    );
    mem.register_image(
        "fail_close.so",
        VirtualDynLibImage {
            symbols: BTreeMap::new(),
            fail_on_open: None,
            fail_on_close: Some("close denied".to_owned()),
        },
    );
    ensure(
        mem.open_library("unregistered.so", def_flags).is_err()
            && mem.open_library("fail_open.so", def_flags).is_err()
            && mem.close_library(0xdead, "x").is_err()
            && mem.lookup_symbol(0xdead, "x").is_err(),
        "InMemoryDynLibAdapter errors",
    )?;
    let mh1 = mem.open_library("good.so", def_flags)?;
    let mh2 = mem.open_library("fail_close.so", def_flags)?;
    ensure(
        mem.open_info(mh1).is_some()
            && mem.lookup_symbol(mh1, "sym1")? == Some(0x42)
            && mem.lookup_symbol(mh1, "absent")?.is_none(),
        "InMemoryDynLibAdapter lookup",
    )?;
    mem.close_library(mh1, "good.so")?;
    ensure(
        mem.close_library(mh2, "fail_close.so").is_err(),
        "fail_on_close",
    )
}

/// Exercises `invoke_dot_c_pointers` across null, `0..=8` pointer arities, and `> 8` rejection.
#[test]
fn dynlib_invoke_dot_c_pointers_arities_cover_all_branches() -> RookResult<()> {
    DOT_C_ARITY_SUM.store(0, Ordering::Relaxed);
    let p = core::ptr::null_mut::<c_void>();
    let f0: unsafe extern "C" fn() = c_arity0;
    let f1: unsafe extern "C" fn(*mut c_void) = c_arity1;
    let f2: unsafe extern "C" fn(*mut c_void, *mut c_void) = c_arity2;
    let f3: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) = c_arity3;
    let f4: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) = c_arity4;
    let f5: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void, *mut c_void) =
        c_arity5;
    let f6: unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
    ) = c_arity6;
    let f7: unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
    ) = c_arity7;
    let f8: unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut c_void,
    ) = c_arity8;

    // SAFETY: `f0`..`f8` are concrete pointer-sized C-ABI `fn` pointers accepting `0..=8` `c_void` args.
    unsafe {
        let a0 = (*(&raw const f0).cast::<*const c_void>()).addr();
        let a1 = (*(&raw const f1).cast::<*const c_void>()).addr();
        let a2 = (*(&raw const f2).cast::<*const c_void>()).addr();
        let a3 = (*(&raw const f3).cast::<*const c_void>()).addr();
        let a4 = (*(&raw const f4).cast::<*const c_void>()).addr();
        let a5 = (*(&raw const f5).cast::<*const c_void>()).addr();
        let a6 = (*(&raw const f6).cast::<*const c_void>()).addr();
        let a7 = (*(&raw const f7).cast::<*const c_void>()).addr();
        let a8 = (*(&raw const f8).cast::<*const c_void>()).addr();
        ensure(
            invoke_dot_c_pointers(0, &[]).is_err(),
            "null fn_addr rejected",
        )?;
        invoke_dot_c_pointers(a0, &[])?;
        invoke_dot_c_pointers(a1, &[p])?;
        invoke_dot_c_pointers(a2, &[p; 2])?;
        invoke_dot_c_pointers(a3, &[p; 3])?;
        invoke_dot_c_pointers(a4, &[p; 4])?;
        invoke_dot_c_pointers(a5, &[p; 5])?;
        invoke_dot_c_pointers(a6, &[p; 6])?;
        invoke_dot_c_pointers(a7, &[p; 7])?;
        invoke_dot_c_pointers(a8, &[p; 8])?;
        ensure(
            invoke_dot_c_pointers(a0, &[p; 9]).is_err(),
            "> 8 args rejected",
        )?;
    }
    ensure(
        DOT_C_ARITY_SUM.load(Ordering::Relaxed) == 37,
        "all 0..=8 arities executed",
    )
}

/// Exercises `RookDllRegistrar` null guards and empty/null routine table registration.
#[test]
fn c23_dll_registrar_null_guards_cover_all_branches() -> RookResult<()> {
    let mut reg = RookDllRegistrar::new("demo");
    // SAFETY: Null and valid stack pointers tested deterministically.
    unsafe {
        let null_reg_ok = rook_ffi_register_routines(
            core::ptr::null_mut(),
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
        ) == RookFfiStatus::NullContext
            && !rook_ffi_use_dynamic_symbols(core::ptr::null_mut(), false)
            && !rook_ffi_force_symbols(core::ptr::null_mut(), true);
        ensure(null_reg_ok, "null registrar guards")?;
        let st1 = rook_ffi_register_routines(
            &raw mut reg,
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
        );
        ensure(st1 == RookFfiStatus::Ok, "null routine tables accepted")
    }
}

/// Exercises `RookCMethodDef` and `RookCallMethodDef` sentinel-table collection and symbol flags.
#[test]
fn c23_dll_registrar_sentinel_tables_cover_all_branches() -> RookResult<()> {
    let c_defs = [
        RookCMethodDef {
            name: c"c_one".as_ptr(),
            fun: core::ptr::with_exposed_provenance(0x10),
            num_args: 1,
        },
        RookCMethodDef {
            name: c"null_c_fn".as_ptr(),
            fun: core::ptr::null(),
            num_args: 0,
        },
        RookCMethodDef {
            name: c"".as_ptr(),
            fun: core::ptr::with_exposed_provenance(0x20),
            num_args: 0,
        },
        RookCMethodDef {
            name: core::ptr::null(),
            fun: core::ptr::null(),
            num_args: 0,
        },
    ];
    let call_defs = [
        RookCallMethodDef {
            name: c"call_one".as_ptr(),
            fun: Some(exhaustive_c23_kernel),
            num_args: 2,
        },
        RookCallMethodDef {
            name: c"null_fn".as_ptr(),
            fun: None,
            num_args: 0,
        },
        RookCallMethodDef {
            name: c"".as_ptr(),
            fun: Some(exhaustive_c23_kernel),
            num_args: 0,
        },
        RookCallMethodDef {
            name: core::ptr::null(),
            fun: None,
            num_args: 0,
        },
    ];
    ensure(
        format!("{:?} {:?}", c_defs.first(), call_defs.first()).contains("RookCallMethodDef"),
        "method def Debug",
    )?;
    let mut reg = RookDllRegistrar::new("demo");
    // SAFETY: Valid stack registrar and sentinel-terminated routine arrays.
    unsafe {
        let st2 = rook_ffi_register_routines(
            &raw mut reg,
            c_defs.as_ptr(),
            call_defs.as_ptr(),
            c_defs.as_ptr(),
            call_defs.as_ptr(),
        );
        let prev_dyn = rook_ffi_use_dynamic_symbols(&raw mut reg, false);
        let prev_force = rook_ffi_force_symbols(&raw mut reg, true);
        ensure(
            st2 == RookFfiStatus::Ok
                && prev_dyn
                && !prev_force
                && !reg.dynamic_symbols
                && reg.force_symbols
                && reg.c_routines.len() == 1
                && reg.call_routines.len() == 1,
            "registrar populated",
        )
    }
}
