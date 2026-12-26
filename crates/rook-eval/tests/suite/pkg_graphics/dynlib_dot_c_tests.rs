// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and 100%-branch-coverage tests for Phase 8 `dyn.load`, `dyn.unload`, `is.loaded`,
//! `getLoadedDLLs`, `getDLLRegisteredRoutines`, `.Call`, `.External`, `.C`, `.Fortran`, and WASM `E0908`.

use super::assert_session_errs;
use super::ffi_handle_eval_tests::{c_inplace_scale_dbl, c_object_graph_kernel};
use core::ffi::{c_char, c_void};
use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::ffi_eval::make_extptr_rval;
use rook_eval::value::{CompactSeqMode, RAttrs, RVal};
use rook_rt::{
    CompactSeqDesc, ForeignCallable, InMemoryDynLibAdapter, RookCMethodDef, RookCallMethodDef,
    RookDllRegistrar, RookFfiComplex, RookHandleKernelFn, VirtualDynLibImage,
    WasmUnsupportedDynLibAdapter, rook_ffi_force_symbols, rook_ffi_register_routines,
    rook_ffi_use_dynamic_symbols,
};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Deterministic invocation counter for `R_unload_<pkg>` hooks during `dyn.unload`.
static UNLOAD_HOOK_HITS: AtomicUsize = AtomicUsize::new(0);

/// Sample `.C` routine mutating double, int, logical, raw, complex, and character pointer args.
///
/// # Arguments
/// * `dbl_p` - `double*` staged buffer.
/// * `int_p` - `int32_t*` staged buffer.
/// * `lgl_p` - `int32_t*` staged buffer.
/// * `raw_p` - `uint8_t*` staged buffer.
/// * `cplx_p` - `RookFfiComplex*` staged buffer.
/// * `chr_p` - `const char**` staged buffer.
///
/// # Safety
/// Staged pointers supplied by `eval_dot_c_or_fortran` must each reference at least 1 element.
unsafe extern "C" fn sample_dot_c_all(
    dbl_p: *mut f64,
    int_p: *mut i32,
    lgl_p: *mut i32,
    raw_p: *mut u8,
    cplx_p: *mut RookFfiComplex,
    chr_p: *mut *const c_char,
) {
    // SAFETY: Each staged buffer has at least 1 element provided by `.C`.
    unsafe {
        *dbl_p += 10.0;
        *int_p = (*int_p).saturating_mul(2);
        *lgl_p = 1;
        *raw_p ^= 0xff;
        (*cplx_p).re += 1.0;
        *chr_p = c"updated_from_c".as_ptr();
    }
}

/// Sample `.Fortran` subroutine `daxpy_step_(x, n)` scaling `x[0..*n]` by `2.0`.
///
/// # Arguments
/// * `x` - `double*` array.
/// * `n` - `const int32_t*` length.
///
/// # Safety
/// `n` must point to 1 `i32` and `x` must point to at least `*n` `f64` elements.
unsafe extern "C" fn sample_fortran_daxpy_step(x: *mut f64, n: *const i32) {
    // SAFETY: `n` points to 1 `i32` and `x` has `*n` elements supplied by `.Fortran`/`.C`.
    unsafe {
        let len = usize::try_from(*n).unwrap_or(0);
        for i in 0..len {
            *x.add(i) *= 2.0;
        }
    }
}

/// Null sentinel entry terminating a `.C` or `.Fortran` method registration table.
const NULL_C_DEF: RookCMethodDef = RookCMethodDef {
    name: core::ptr::null(),
    fun: core::ptr::null(),
    num_args: 0,
};

/// Null sentinel entry terminating a `.Call` or `.External` method registration table.
const NULL_CALL_DEF: RookCallMethodDef = RookCallMethodDef {
    name: core::ptr::null(),
    fun: None,
    num_args: 0,
};

/// Virtual DLL init hook `Rook_init_virt_ext` registering `.C`, `.Call`, `.Fortran`, and `.External`.
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`].
///
/// # Safety
/// `dll` must be a valid [`RookDllRegistrar`] pointer passed by `dyn.load`.
unsafe extern "C" fn virt_ext_init(dll: *mut RookDllRegistrar) {
    let f_c_all: unsafe extern "C" fn(
        *mut f64,
        *mut i32,
        *mut i32,
        *mut u8,
        *mut RookFfiComplex,
        *mut *const c_char,
    ) = sample_dot_c_all;
    let f_fort: unsafe extern "C" fn(*mut f64, *const i32) = sample_fortran_daxpy_step;
    // SAFETY: `f_c_all` and `f_fort` are concrete pointer-sized C-ABI `fn` pointers.
    let (c_all_ptr, fort_ptr) = unsafe {
        (
            *core::ptr::from_ref(&f_c_all).cast::<*const c_void>(),
            *core::ptr::from_ref(&f_fort).cast::<*const c_void>(),
        )
    };
    let c_tbl = [
        RookCMethodDef {
            name: c"c_all".as_ptr(),
            fun: c_all_ptr,
            num_args: 6,
        },
        RookCMethodDef {
            name: c"c_var".as_ptr(),
            fun: fort_ptr,
            num_args: -1,
        },
        NULL_C_DEF,
    ];
    let call_tbl = [
        RookCallMethodDef {
            name: c"inplace_scale".as_ptr(),
            fun: Some(c_inplace_scale_dbl),
            num_args: -1,
        },
        RookCallMethodDef {
            name: c"fixed2".as_ptr(),
            fun: Some(c_inplace_scale_dbl),
            num_args: 2,
        },
        NULL_CALL_DEF,
    ];
    let fort_tbl = [
        RookCMethodDef {
            name: c"daxpy_step_".as_ptr(),
            fun: fort_ptr,
            num_args: 2,
        },
        NULL_C_DEF,
    ];
    let ext_tbl = [
        RookCallMethodDef {
            name: c"obj_graph".as_ptr(),
            fun: Some(c_object_graph_kernel),
            num_args: -1,
        },
        NULL_CALL_DEF,
    ];
    // SAFETY: Sentinel-terminated static arrays on stack passed to valid `dll` registrar.
    unsafe {
        let _ = rook_ffi_register_routines(
            dll,
            c_tbl.as_ptr(),
            call_tbl.as_ptr(),
            fort_tbl.as_ptr(),
            ext_tbl.as_ptr(),
        );
    }
}

/// Virtual DLL init hook enabling `force_symbols = true` and `dynamic_symbols = false`.
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`].
///
/// # Safety
/// `dll` must be a valid [`RookDllRegistrar`] pointer passed by `dyn.load`.
unsafe extern "C" fn strict_dll_init(dll: *mut RookDllRegistrar) {
    let f_fort: unsafe extern "C" fn(*mut f64, *const i32) = sample_fortran_daxpy_step;
    // SAFETY: `f_fort` is a concrete pointer-sized C-ABI `fn` pointer.
    let fort_ptr = unsafe { *core::ptr::from_ref(&f_fort).cast::<*const c_void>() };
    let c_tbl = [
        RookCMethodDef {
            name: c"strict_c".as_ptr(),
            fun: fort_ptr,
            num_args: 2,
        },
        RookCMethodDef {
            name: core::ptr::null(),
            fun: core::ptr::null(),
            num_args: 0,
        },
    ];
    let call_tbl = [
        RookCallMethodDef {
            name: c"strict_scale".as_ptr(),
            fun: Some(c_inplace_scale_dbl),
            num_args: 1,
        },
        RookCallMethodDef {
            name: core::ptr::null(),
            fun: None,
            num_args: 0,
        },
    ];
    // SAFETY: Sentinel-terminated tables passed to valid `dll` registrar.
    unsafe {
        let _ = rook_ffi_register_routines(
            dll,
            c_tbl.as_ptr(),
            call_tbl.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
        );
        let _ = rook_ffi_use_dynamic_symbols(dll, false);
        let _ = rook_ffi_force_symbols(dll, true);
    }
}

/// Virtual DLL init hook enabling BOTH `dynamic_symbols = true` AND `force_symbols = true`.
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`].
///
/// # Safety
/// `dll` must be a valid [`RookDllRegistrar`] pointer passed by `dyn.load`.
unsafe extern "C" fn force_dyn_dll_init(dll: *mut RookDllRegistrar) {
    // SAFETY: `dll` is valid during `dyn.load` initialization.
    unsafe {
        let _ = rook_ffi_use_dynamic_symbols(dll, true);
        let _ = rook_ffi_force_symbols(dll, true);
    }
}

/// Virtual DLL unload hook incrementing [`UNLOAD_HOOK_HITS`].
///
/// # Arguments
/// * `_dll` - Unused registrar pointer.
///
/// # Safety
/// Safe for any `_dll` pointer because `_dll` is not dereferenced.
unsafe extern "C" fn virt_ext_unload(_dll: *mut RookDllRegistrar) {
    let _ = UNLOAD_HOOK_HITS.fetch_add(1, Ordering::Relaxed);
}

/// Exposed provenance addresses for the virtual DLL init, unload, and kernel symbols.
struct DynLibAddrs {
    /// Exposed address of `virt_ext_init`.
    init: usize,
    /// Exposed address of `virt_ext_unload`.
    unload: usize,
    /// Exposed address of `c_inplace_scale_dbl`.
    scale: usize,
    /// Exposed address of `sample_fortran_daxpy_step`.
    fort: usize,
    /// Exposed address of `strict_dll_init`.
    strict_init: usize,
    /// Exposed address of `force_dyn_dll_init`.
    force_dyn: usize,
}

/// Computes exposed provenance addresses for all virtual DLL function pointers without `as` or `transmute`.
///
/// # Returns
/// Populated [`DynLibAddrs`] table.
fn collect_dynlib_symbol_addrs() -> DynLibAddrs {
    let f_init: unsafe extern "C" fn(*mut RookDllRegistrar) = virt_ext_init;
    let f_unload: unsafe extern "C" fn(*mut RookDllRegistrar) = virt_ext_unload;
    let f_scale: RookHandleKernelFn = c_inplace_scale_dbl;
    let f_fort: unsafe extern "C" fn(*mut f64, *const i32) = sample_fortran_daxpy_step;
    let f_strict: unsafe extern "C" fn(*mut RookDllRegistrar) = strict_dll_init;
    let f_force_dyn: unsafe extern "C" fn(*mut RookDllRegistrar) = force_dyn_dll_init;
    // SAFETY: Each binding is a concrete pointer-sized C-ABI `fn` pointer.
    unsafe {
        DynLibAddrs {
            init: (*core::ptr::from_ref(&f_init).cast::<*const c_void>()).expose_provenance(),
            unload: (*core::ptr::from_ref(&f_unload).cast::<*const c_void>()).expose_provenance(),
            scale: (*core::ptr::from_ref(&f_scale).cast::<*const c_void>()).expose_provenance(),
            fort: (*core::ptr::from_ref(&f_fort).cast::<*const c_void>()).expose_provenance(),
            strict_init: (*core::ptr::from_ref(&f_strict).cast::<*const c_void>())
                .expose_provenance(),
            force_dyn: (*core::ptr::from_ref(&f_force_dyn).cast::<*const c_void>())
                .expose_provenance(),
        }
    }
}

/// Verifies `dyn.load`, `print.DLLInfo`, `getLoadedDLLs`, `getDLLRegisteredRoutines`, and `is.loaded`.
///
/// # Arguments
/// * `s` - Active [`RSession`] configured with `InMemoryDynLibAdapter`.
///
/// # Returns
/// `Ok(())` when all DLL loading, introspection, and symbol-lookup checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_dyn_load_and_is_loaded_suite(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        info1 <- dyn.load("virt.ext.so", TRUE, TRUE, extra = 1L)
        info1 <- dyn.load("virt.ext.so", , )
        info1 <- dyn.load(x = "virt.ext.so", local = FALSE, now = FALSE)
        print(info1)
        info2 <- dyn.load("/work/strict_pkg.so")
        info3 <- dyn.load("/work/force_dyn.so")
        print(info2)
        print.DLLInfo(123L)
        print.DLLInfo(list())
        print.DLLInfo(list(name = character(0)))
        print.DLLInfo(list(name = 1L, path = list(), dynamicLookup = 1L))
        print.DLLInfo(list(name = "m", path = "p", dynamicLookup = list()))

        dlls <- getLoadedDLLs()
        stopifnot(inherits(dlls, "DLLInfoList"), "virt.ext" %in% names(dlls), "base" %in% names(dlls))

        reg1 <- getDLLRegisteredRoutines(info1)
        reg1_pos <- getDLLRegisteredRoutines("virt.ext", FALSE, extra = 1L)
        reg_base <- getDLLRegisteredRoutines("base", addNames = FALSE)
        stopifnot(inherits(reg1, "DLLRegisteredRoutines"), length(reg1$.Call) == 2L)

        stopifnot(
            is.loaded("inplace_scale"),
            is.loaded("inplace_scale", , ),
            is.loaded("c_all", "virt.ext", "C", extra = 1L),
            is.loaded(symbol = "c_all", PACKAGE = "virt.ext", type = "C"),
            is.loaded("strict_scale"),
            is.loaded("dyn_in_forced", PACKAGE = "force_dyn"),
            !is.loaded("missing_in_strict", PACKAGE = "strict_pkg"),
            is.loaded("inplace_scale", PACKAGE = "virt.ext", type = "Call"),
            is.loaded("c_all", type = "C"),
            is.loaded("daxpy_step", type = "Fortran"),
            is.loaded("dyn_fort", type = "Fortran"),
            is.loaded("dyn_unreg_call", PACKAGE = "virt.ext"),
            is.loaded("obj_graph", type = "External"),
            is.loaded("base_registered_fn"),
            is.loaded("base_registered_fn", PACKAGE = "base", type = "Call"),
            !is.loaded("base_registered_fn", type = "C"),
            !is.loaded("unregistered_sym"),
            !is.loaded("nonexistent_sym", PACKAGE = "virt.ext")
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `.Call`, `.External`, `.C`, `.Fortran`, and `dyn.unload` hook execution.
///
/// # Arguments
/// * `s` - Active [`RSession`] with `virt.ext`, `strict_pkg`, and `force_dyn` loaded.
///
/// # Returns
/// `Ok(())` when all foreign calls and unload hooks succeed.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_dot_call_external_c_fortran_and_unload(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        custom_sym1 <- list(address = reg1$.Call$inplace_scale$address, numParameters = "bad")
        custom_sym2 <- list(address = reg1$.Call$inplace_scale$address, numParameters = list())
        custom_sym3 <- list(address = reg1$.Call$inplace_scale$address, numParameters = NA_integer_)
        custom_sym4 <- list(address = reg1$.Call$inplace_scale$address, numParameters = integer(0))
        stopifnot(
            identical(.Call("inplace_scale", c(2.0, 3.0), PACKAGE = ""), c(6.0, 9.0)),
            identical(.Call("inplace_scale", c(2.0, 3.0), PACKAGE = "virt.ext"), c(6.0, 9.0)),
            is.na(.Call("fixed2", c(2.0), TRUE, PACKAGE = "virt.ext")[1L]),
            identical(.Call("dyn_unreg_call", c(4.0)), c(12.0)),
            identical(.Call(reg1$.Call$inplace_scale, c(5.0)), c(15.0)),
            identical(.Call(custom_sym1, c(5.0)), c(15.0)),
            identical(.Call(custom_sym2, c(5.0)), c(15.0)),
            identical(.Call(custom_sym3, c(5.0)), c(15.0)),
            identical(.Call(custom_sym4, c(5.0)), c(15.0)),
            identical(.Call(reg1$.Call$inplace_scale$address, c(7.0)), c(21.0)),
            identical(.Call("base_registered_fn", c(1.0)), c(3.0)),
            identical(.Call(reg2_sym <- getDLLRegisteredRoutines(dll = info2, addNames = TRUE)$.Call$strict_scale, c(8.0)), c(24.0))
        )

        ext_res <- .External("obj_graph", 5L, PACKAGE = "virt.ext")
        stopifnot(ext_res == FALSE)

        cres <- .C(
            "c_all",
            d = c(1.5, NA_real_), i = 1L:2L, l = c(FALSE, NA),
            r = as.raw(0L), z = complex(real = 2.0, imaginary = 1.0),
            s = c("old", NA_character_),
            NAOK = TRUE, DUP = TRUE, PACKAGE = ""
        )
        stopifnot(cres$d[1L] == 11.5, cres$i[1L] == 2L, cres$l[1L] == TRUE, cres$s[1L] == "updated_from_c", is.na(cres$s[2L]))
        cres2 <- .C(.NAME = reg1$.C$c_all, c(1.0), 1L, TRUE, as.raw(1L), complex(real = 0.0, imaginary = 0.0), "a")
        stopifnot(cres2[[1L]] == 11.0)
        cvar_res <- .C("c_var", as.numeric(1L:2L), 2L, PACKAGE = "virt.ext")
        stopifnot(identical(cvar_res[[1L]], c(2.0, 4.0)))

        fres1 <- .Fortran("daxpy_step", x = as.numeric(1L:3L), n = 3L, PACKAGE = "virt.ext")
        fres2 <- .Fortran("dyn_fort", as.double(c(5.0, 6.0)), 2L)
        stopifnot(identical(fres1$x, c(2.0, 4.0, 6.0)), identical(fres2[[1L]], c(10.0, 12.0)))

        dyn.unload("virt.ext.so")
        dyn.unload("strict_pkg")
        dyn.unload("force_dyn")
        "#,
    )?;
    let out = s.take_stdout();
    ensure(
        out.contains("DLL name: virt.ext") && UNLOAD_HOOK_HITS.load(Ordering::Relaxed) == 1,
        "print.DLLInfo and unload hook executed",
    )
}

/// Foreign-interface validation error expressions for `dyn.load`, `is.loaded`, `.Call`, and `.C`.
const DYNLIB_FOREIGN_VALIDATION_ERRS: &[&str] = &[
    "dyn.load()",
    "dyn.load(environment())",
    "dyn.load(c('a', 'b'))",
    "dyn.load('a.so', local = NA)",
    "dyn.load('a.so', local = environment())",
    "dyn.load('a.so', now = NA)",
    "dyn.load('missing.so')",
    "dyn.unload()",
    "dyn.unload(environment())",
    "dyn.unload(NA_character_)",
    "dyn.unload('not_loaded.so')",
    "dyn.unload('/work/bad_close.so')",
    "is.loaded()",
    "is.loaded(environment())",
    "is.loaded(NA_character_)",
    "is.loaded('a', PACKAGE = environment())",
    "is.loaded('a', PACKAGE = c('x', 'y'))",
    "is.loaded('a', type = environment())",
    "is.loaded('a', type = c('C', 'Call'))",
    "is.loaded('a', type = 'UnknownABI')",
    "getDLLRegisteredRoutines()",
    "getDLLRegisteredRoutines(123L)",
    "getDLLRegisteredRoutines(list(other = 'x'))",
    "getDLLRegisteredRoutines(NA_character_)",
    "getDLLRegisteredRoutines(environment())",
    "getDLLRegisteredRoutines('base', addNames = NA)",
    "getDLLRegisteredRoutines('unloaded_dll')",
    ".Call()",
    ".Call(123L)",
    ".Call(NA_character_)",
    ".Call(environment())",
    ".Call(null_ext)",
    ".Call(dangling_ext)",
    ".Call(list())",
    ".Call(list(other = 1L))",
    ".Call(list(address = 1L))",
    ".Call(list(address = null_ext))",
    ".Call(list(address = dangling_ext))",
    ".Call('x', PACKAGE = NA_character_)",
    ".Call('x', PACKAGE = environment())",
    ".Call('base_registered_fn', c(1.0), PACKAGE = 'other_pkg')",
    ".Call('unregistered_call')",
    ".Call('strict_scale', c(1.0))",
    ".Call('dyn_in_forced', c(1.0), PACKAGE = 'force_dyn')",
    ".Call(getDLLRegisteredRoutines(s_info)$.Call$strict_scale, 1.0, 2.0)",
    ".C()",
    ".C(x = 1.0)",
    ".C(123L)",
    ".C(NA_character_)",
    ".C(environment())",
    ".C('x', NAOK = NA)",
    ".C('x', PACKAGE = NA_character_)",
    ".C('x', PACKAGE = environment())",
    ".C(.NAME = 'missing_c', .NAME = 1.0)",
    ".C('missing_c', 1.0)",
    ".C('strict_c', 1.0, 1L)",
];

/// Verifies `force_symbols` rejection, `fail_on_close`, null/dangling `ExternalPtr`, and foreign validation errors.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `addrs` - Exposed symbol addresses for reloading test DLL images.
///
/// # Returns
/// `Ok(())` when all foreign interface validation errors fire as expected.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_dynlib_foreign_validation_errors(
    s: &mut RSession,
    addrs: &DynLibAddrs,
) -> RookResult<()> {
    let (_, null_ext_rval) =
        s.vm.ffi_extptrs
            .alloc_extptr(0, RVal::Null, RVal::Null, None);
    s.vm.set_var(0, "null_ext".to_owned(), null_ext_rval);
    s.vm.set_var(0, "dangling_ext".to_owned(), make_extptr_rval(9999));
    s.vm.set_var(
        0,
        "huge_int_seq".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(3_000_000_000, 3_000_000_001)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    let mut adapter2 = InMemoryDynLibAdapter::new();
    adapter2.register_image(
        "/work/strict_pkg.so",
        VirtualDynLibImage::new().with_symbol("R_init_strict_pkg", addrs.strict_init),
    );
    adapter2.register_image(
        "/work/force_dyn.so",
        VirtualDynLibImage::new()
            .with_symbol("R_init_force_dyn", addrs.force_dyn)
            .with_symbol("dyn_in_forced", addrs.scale),
    );
    adapter2.register_image(
        "/work/bad_close.so",
        VirtualDynLibImage {
            symbols: BTreeMap::new(),
            fail_on_open: None,
            fail_on_close: Some("close fault".to_owned()),
        },
    );
    s.set_dynlib_port(Box::new(adapter2));
    let _ = s.eval_source(
        FileId::MIN,
        "s_info <- dyn.load('/work/strict_pkg.so')\nf_info <- dyn.load('/work/force_dyn.so')\nb_info <- dyn.load('/work/bad_close.so')\n",
    )?;
    assert_session_errs(s, DYNLIB_FOREIGN_VALIDATION_ERRS)
}

/// Verifies `NAOK = FALSE` rejections, `.C`/`.Call` arity mismatches, and WASM `E0908` errors.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `init_addr` - Exposed address of `virt_ext_init`.
///
/// # Returns
/// `Ok(())` when all `NAOK = FALSE` and `WasmUnsupportedDynLibAdapter` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_naok_arity_and_wasm_e0908(s: &mut RSession, init_addr: usize) -> RookResult<()> {
    let mut adapter3 = InMemoryDynLibAdapter::new();
    adapter3.register_image(
        "/work/virt.ext.so",
        VirtualDynLibImage::new().with_symbol("Rook_init_virt_ext", init_addr),
    );
    s.set_dynlib_port(Box::new(adapter3));
    let _ = s.eval_source(FileId::MIN, "v_info <- dyn.load('/work/virt.ext.so')\n")?;
    assert_session_errs(
        s,
        &[
            ".Call('fixed2', 1.0)",
            ".External('obj_graph', 7L, PACKAGE = 'virt.ext')",
            ".External(getDLLRegisteredRoutines(v_info)$.External$obj_graph, 7L)",
            ".C('c_all', 1.0)",
            ".C('c_var', list())",
            ".C('c_var', huge_int_seq)",
            ".C('c_var', 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)",
            ".Fortran('daxpy_step', 'chr_forbidden', 1L)",
            ".C('c_all', NA_real_, 1L, TRUE, as.raw(0L), 0i, 'a')",
            ".C('c_all', 1.0, NA_integer_, TRUE, as.raw(0L), 0i, 'a')",
            ".C('c_all', 1.0, 1L, NA, as.raw(0L), 0i, 'a')",
            ".C('c_all', 1.0, 1L, TRUE, as.raw(0L), complex(real = NA_real_, imaginary = 0), 'a')",
            ".C('c_all', 1.0, 1L, TRUE, as.raw(0L), 0i, NA_character_)",
            ".C('c_all', v_info$handle, 1L, TRUE, as.raw(0L), 0i, 'a')",
        ],
    )?;

    s.set_dynlib_port(Box::new(WasmUnsupportedDynLibAdapter));
    ensure(
        s.eval_source(FileId::MIN, "is.loaded('unreg_fort', type = 'Fortran')\n")
            .is_err()
            && s.eval_source(FileId::MIN, "is.loaded('unreg_call', type = 'Call')\n")
                .is_err(),
        "dynamic lookup propagates E0908 when port fails",
    )?;
    let wasm_err = s.eval_source(FileId::MIN, "dyn.load('any.so')\n");
    ensure(
        matches!(wasm_err, Err(RookError::WasmUnsupportedOperation { .. })),
        "dyn.load returns E0908 on freestanding WASM",
    )
}

/// Exercises `dyn.load`, `dyn.unload`, `is.loaded`, `getLoadedDLLs`, `getDLLRegisteredRoutines`,
/// `print.DLLInfo`, `.Call`, `.External`, `.C`, `.Fortran`, and WASM `E0908` errors.
///
/// # Returns
/// `Ok(())` when all dynamic-library and foreign-interface assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn dyn_load_registered_routines_dot_c_and_fortran_cover_all_branches() -> RookResult<()> {
    UNLOAD_HOOK_HITS.store(0, Ordering::Relaxed);
    let addrs = collect_dynlib_symbol_addrs();
    let mut adapter = InMemoryDynLibAdapter::new();
    adapter.register_image(
        "/work/virt.ext.so",
        VirtualDynLibImage::new()
            .with_symbol("Rook_init_virt_ext", addrs.init)
            .with_symbol("R_unload_virt_ext", addrs.unload)
            .with_symbol("dyn_unreg_call", addrs.scale)
            .with_symbol("dyn_fort_", addrs.fort),
    );
    adapter.register_image(
        "/work/strict_pkg.so",
        VirtualDynLibImage::new().with_symbol("R_init_strict_pkg", addrs.strict_init),
    );
    adapter.register_image(
        "/work/force_dyn.so",
        VirtualDynLibImage::new()
            .with_symbol("R_init_force_dyn", addrs.force_dyn)
            .with_symbol("dyn_in_forced", addrs.scale),
    );

    let mut s = RSession::with_in_memory_io(Vec::new());
    let _ = s.vm.io_host.vfs.create_dir("/work", true, 0o755);
    s.vm.io_host
        .vfs
        .write_file("/work/virt.ext.so", b"placeholder", false)?;
    let _ = s.vm.io_host.vfs.setwd("/work")?;
    s.set_dynlib_port(Box::new(adapter));
    s.register_foreign_callable(ForeignCallable::new_handle(
        "base_registered_fn",
        Some(1),
        c_inplace_scale_dbl,
    ));

    verify_dyn_load_and_is_loaded_suite(&mut s)?;
    verify_dot_call_external_c_fortran_and_unload(&mut s)?;
    verify_dynlib_foreign_validation_errors(&mut s, &addrs)?;
    verify_naok_arity_and_wasm_e0908(&mut s, addrs.init)
}
