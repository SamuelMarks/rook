// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `AotCompiler`, `ClangToolDriver`, `LinkerStripPolicy`, and standalone executable integration tests.

use rook_codegen::{
    AotCompiler, ClangToolDriver, CodegenContext, LinkerStripPolicy, LlvmToolDriver, MlirInst,
    MlirModule, MlirOp, MlirType, MlirVal, OptLevel, TargetConfig, build_self_contained_driver_ll,
    extract_link_dir_from_ir, extract_triple_from_ir, locate_driver_shared_lib_dir,
    lower_rir_to_mlir, resolve_clang_toolchain, run_mlir_passes,
};
use rook_error::{RookResult, ensure};
use rook_rir::{parse_rir, verify_rir};
use rook_source::SymbolInterner;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Builds the `aot_probe` [`MlirModule`] with `F64` and `SexpStruct` external runtime calls.
///
/// # Arguments
/// * `ctx` - [`CodegenContext`].
///
/// # Returns
/// Lowered and augmented [`MlirModule`].
///
/// # Errors
/// Propagates RIR parse/verify or MLIR pass errors.
fn build_aot_probe_mlir(ctx: &CodegenContext) -> RookResult<MlirModule> {
    let rir_src = r#"
    rir.module {
      rir.func #fn1 "aot_probe" -> !rir.sexp purity=closed_well_behaved {
      ^bb1(%v1 : !rir.sexp, %v7 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
        %v2 : !rir.i1 = rir.fast_guard (%v1) unshadowed=true
        %v3 : !rir.index = rir.vec_len %v1
        %v4 : !rir.i32 = rir.const_i32 7
        %v5 : !rir.i32 = rir.unboxed_arith add %v4, %v4 checked_i32=true
        %v6 : !rir.f64 = rir.const_f64 1.5
        rir.set_no_na %v7, true
        rir.return %v1
      }
    }
    "#;
    let mut interner = SymbolInterner::new();
    let rir = verify_rir(parse_rir(rir_src, &mut interner)?)?;
    let mut mlir_ext = run_mlir_passes(ctx, &lower_rir_to_mlir(ctx, &rir, &interner)?)?;
    if let Some(f0) = mlir_ext.funcs.first_mut() {
        f0.body.insts.splice(
            0..0,
            [
                MlirInst {
                    result: Some((MlirVal(88), MlirType::F64)),
                    op: MlirOp::RuntimeCall {
                        callee: "rook_rt_dbl_probe".to_owned(),
                        args: vec![],
                    },
                    loc: None,
                },
                MlirInst {
                    result: Some((MlirVal(89), MlirType::SexpStruct)),
                    op: MlirOp::RuntimeCall {
                        callee: "rook_rt_ptr_probe".to_owned(),
                        args: vec![],
                    },
                    loc: None,
                },
            ],
        );
    }
    Ok(mlir_ext)
}

/// Tests `LinkerStripPolicy` flags across Mach-O, ELF, and PE/Windows triples plus IR header extractors.
///
/// # Returns
/// `Ok(())` when all policy flags and header extractors match expected values.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn aot_linker_strip_policies_and_ir_header_extractors_validate() -> RookResult<()> {
    for (triple, expected_pol, strip_o3, libm) in [
        (
            "arm64-apple-macosx14.0.0",
            LinkerStripPolicy::MachODeadStrip,
            &["-Wl,-dead_strip"][..],
            &["-lm"][..],
        ),
        (
            "x86_64-pc-darwin23.0.0",
            LinkerStripPolicy::MachODeadStrip,
            &["-Wl,-dead_strip"][..],
            &["-lm"][..],
        ),
        (
            "x86_64-unknown-linux-gnu",
            LinkerStripPolicy::ElfGcSections,
            &["-Wl,--gc-sections"][..],
            &["-lm"][..],
        ),
        (
            "x86_64-unknown-freebsd14",
            LinkerStripPolicy::ElfGcSections,
            &["-Wl,--gc-sections"][..],
            &["-lm"][..],
        ),
        (
            "x86_64-pc-windows-msvc",
            LinkerStripPolicy::PeOrDefault,
            &[
                "-Xlinker",
                "/OPT:REF",
                "-Xlinker",
                "/OPT:ICF",
                "-Xlinker",
                "/INCREMENTAL:NO",
                "-Xlinker",
                "/BREPRO",
            ][..],
            &[][..],
        ),
    ] {
        let pol = LinkerStripPolicy::for_target_triple(triple);
        ensure(pol == expected_pol, triple)?;
        ensure(pol.dead_strip_flags(OptLevel::O0).is_empty(), "O0 no strip")?;
        ensure(pol.dead_strip_flags(OptLevel::O1).is_empty(), "O1 no strip")?;
        ensure(pol.dead_strip_flags(OptLevel::O2) == strip_o3, "O2 strip")?;
        ensure(pol.dead_strip_flags(OptLevel::O3) == strip_o3, "O3 strip")?;
        ensure(
            pol.section_split_flags(OptLevel::O0).is_empty()
                && pol.section_split_flags(OptLevel::O1).is_empty(),
            "O0/O1 no split",
        )?;
        let expect_split = pol != LinkerStripPolicy::MachODeadStrip;
        ensure(
            pol.section_split_flags(OptLevel::O2).is_empty() != expect_split
                && pol.section_split_flags(OptLevel::O3).is_empty() != expect_split
                && pol.libm_flags() == libm,
            "O2/O3 section_split_flags and libm flags",
        )?;
    }
    ensure(
        extract_triple_from_ir("; hdr\ntarget triple = \"x86_64-unknown-linux-gnu\"\n")
            == Some("x86_64-unknown-linux-gnu")
            && extract_triple_from_ir("; no triple\ntarget triple = \"unclosed\n").is_none()
            && extract_link_dir_from_ir("; rook-link-dir: /tmp/lib\n") == Some("/tmp/lib")
            && extract_link_dir_from_ir("; plain\n").is_none(),
        "extract_triple_from_ir & extract_link_dir_from_ir branches",
    )
}

/// Tests `resolve_clang_toolchain`, `locate_driver_shared_lib_dir`, and `build_self_contained_driver_ll`.
///
/// # Returns
/// `Ok(())` when Mach-O, ELF, and PE shared-lib discovery and fused IR rewriting validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn aot_shared_lib_discovery_and_self_contained_ir_validate() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O2)?;
    let mlir_ext = build_aot_probe_mlir(&ctx)?;
    let tmp_dir = std::env::temp_dir().join(format!("rook_aot_shlib_{}", std::process::id()));
    fs::create_dir_all(&tmp_dir).map_err(|e| rook_error::RookError::io_with_path(&tmp_dir, e))?;

    let fake_clang_file = tmp_dir.join("fake_clang_bin");
    fs::write(&fake_clang_file, b"stub")?;
    let missing_p = tmp_dir.join("missing_entry");
    let (res_fb, args_fb) = resolve_clang_toolchain(
        Path::new("clang"),
        &[(&missing_p, &tmp_dir), (&fake_clang_file, &missing_p)],
    );
    let (res_ok, args_ok) =
        resolve_clang_toolchain(Path::new("clang"), &[(&fake_clang_file, &tmp_dir)]);
    ensure(
        res_fb == Path::new("clang")
            && args_fb.is_empty()
            && res_ok == fake_clang_file
            && args_ok.len() == 2,
        "resolve_clang_toolchain fallback and sysroot hit",
    )?;

    ensure(
        locate_driver_shared_lib_dir(None, LinkerStripPolicy::MachODeadStrip).is_none()
            && locate_driver_shared_lib_dir(Some(Path::new("")), LinkerStripPolicy::MachODeadStrip)
                .is_none()
            && locate_driver_shared_lib_dir(
                Some(Path::new("rel_rook")),
                LinkerStripPolicy::MachODeadStrip,
            )
            .is_none()
            && locate_driver_shared_lib_dir(Some(&fake_clang_file), LinkerStripPolicy::PeOrDefault)
                .is_none()
            && locate_driver_shared_lib_dir(
                Some(&fake_clang_file),
                LinkerStripPolicy::MachODeadStrip,
            )
            .is_none(),
        "locate_driver_shared_lib_dir negative cases",
    )?;
    for fname in [
        "librook_driver.dylib",
        "librook_driver.so",
        "rook_driver.dll",
    ] {
        fs::write(tmp_dir.join(fname), b"shlib")?;
    }
    ensure(
        locate_driver_shared_lib_dir(Some(&fake_clang_file), LinkerStripPolicy::MachODeadStrip)
            == Some(tmp_dir.clone())
            && locate_driver_shared_lib_dir(
                Some(&fake_clang_file),
                LinkerStripPolicy::ElfGcSections,
            ) == Some(tmp_dir.clone())
            && locate_driver_shared_lib_dir(Some(&fake_clang_file), LinkerStripPolicy::PeOrDefault)
                == Some(tmp_dir.clone()),
        "locate_driver_shared_lib_dir Mach-O, ELF, & PE hits",
    )?;

    let macho_ctx = CodegenContext::new(TargetConfig::apple_silicon(), OptLevel::O2)?;
    let pe_ctx = CodegenContext::new(TargetConfig::x86_64_windows_msvc(), OptLevel::O2)?;
    let no_clang = ClangToolDriver::with_binary_and_temp(
        PathBuf::from("/nonexistent/rook_clang_fused"),
        std::env::temp_dir(),
    );
    ensure(
        AotCompiler::new(&macho_ctx, &no_clang)
            .emit_standalone_executable(
                &mlir_ext,
                &tmp_dir.join("fused_probe_bin"),
                b"bundle",
                Some(&fake_clang_file),
            )
            .is_err()
            && AotCompiler::new(&pe_ctx, &no_clang)
                .emit_standalone_executable(
                    &mlir_ext,
                    &tmp_dir.join("fused_pe_probe.exe"),
                    b"bundle",
                    Some(&fake_clang_file),
                )
                .is_err(),
        "emit_standalone_executable exercises both Unix and PE fused shared-lib IR branches",
    )?;

    let all_decl_ir = concat!(
        "; sample\n",
        "declare void @rt_v(ptr)\ndeclare i1 @rt_b(ptr)\ndeclare i32 @rt_i32(ptr)\n",
        "declare i64 @rt_i64(ptr)\ndeclare double @rt_f64(ptr)\ndeclare ptr @rt_ptr(ptr)\n",
        "declare double @llvm.sqrt.f64(double)\n",
        "define ptr @rook_fn_main() {\nentry:\n  ret ptr null\n}\n",
    );
    let fused_text = build_self_contained_driver_ll(all_decl_ir, b"AB", &tmp_dir);
    let _ = fs::remove_dir_all(&tmp_dir);
    ensure(
        fused_text.contains("@rook_driver_exec_bundle_c")
            && fused_text.contains("declare double @llvm.sqrt.f64(double)")
            && fused_text.contains("define internal ptr @rook_fn_main()"),
        "build_self_contained_driver_ll rewrites all return types",
    )
}

/// Tests `AotCompiler` `.o` object emission, `link_executable`, and standalone executable execution.
///
/// # Returns
/// `Ok(())` when native `.o` and executable builds run cleanly and exit `0`.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn aot_object_and_standalone_executable_compile_and_run() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O2)?;
    let mlir_ext = build_aot_probe_mlir(&ctx)?;
    let clang = ClangToolDriver::default();
    let aot = AotCompiler::new(&ctx, &clang);
    let tmp_dir = std::env::temp_dir().join(format!("rook_codegen_aot_{}", std::process::id()));
    fs::create_dir_all(&tmp_dir).map_err(|e| rook_error::RookError::io_with_path(&tmp_dir, e))?;

    let obj_path = tmp_dir.join("probe.o");
    aot.emit_object_file(&mlir_ext, &obj_path)?;
    ensure(obj_path.exists(), ".o object file created")?;

    let min_ir = "define internal void @rook_min_probe() {\n  ret void\n}\n";
    let min_c = "int main(void) { return 0; }\n";
    let min_obj = tmp_dir.join("min_probe.o");
    clang.ir_to_object(min_ir, OptLevel::O2, &min_obj)?;
    let bin_linked_obj = tmp_dir.join(format!("probe_obj_lnk{}", std::env::consts::EXE_SUFFIX));
    clang.link_executable(&min_obj, min_c, OptLevel::O2, &bin_linked_obj)?;
    let bin_notriple = tmp_dir.join(format!("probe_notriple{}", std::env::consts::EXE_SUFFIX));
    clang.compile_ir_and_link_executable(min_ir, min_c, OptLevel::O0, &bin_notriple)?;
    ensure(
        bin_linked_obj.exists() && bin_notriple.exists(),
        "link_executable & triple-less compile_ir_and_link_executable succeeded",
    )?;

    let bin_plain = tmp_dir.join(format!("probe_plain{}", std::env::consts::EXE_SUFFIX));
    aot.emit_standalone_executable(&mlir_ext, &bin_plain, b"1 + 1\n", None)?;
    let st_plain = Command::new(&bin_plain)
        .status()
        .map_err(|e| rook_error::RookError::io_with_path(&bin_plain, e))?;
    ensure(st_plain.success(), "standalone native executable exited 0")?;

    let bin_drv = tmp_dir.join(format!("probe_drv{}", std::env::consts::EXE_SUFFIX));
    aot.emit_standalone_executable(&mlir_ext, &bin_drv, b"", Some(&bin_plain))?;
    let st_drv = Command::new(&bin_drv)
        .arg("--sample-arg")
        .status()
        .map_err(|e| rook_error::RookError::io_with_path(&bin_drv, e))?;
    let _ = fs::remove_dir_all(&tmp_dir);
    ensure(
        st_drv.success(),
        "driver-backed standalone executable exited 0",
    )
}

/// Verifies `ClangToolDriver` and `AotCompiler` error paths on missing binaries, bad IR, and empty modules.
///
/// # Returns
/// `Ok(())` when all error branches return structured [`rook_error::RookError`] values.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn aot_clang_driver_and_empty_module_errors_fail_cleanly() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O2)?;
    let mlir_ext = build_aot_probe_mlir(&ctx)?;
    let clang = ClangToolDriver::default();
    let aot = AotCompiler::new(&ctx, &clang);
    let obj_path = PathBuf::from("/tmp/rook_err_probe.o");
    let bin_plain = PathBuf::from("/tmp/rook_err_probe_bin");

    let bad_tmp_clang = ClangToolDriver::with_binary_and_temp(
        PathBuf::from("clang"),
        PathBuf::from("/nonexistent_dir_rook_aot/sub"),
    );
    let missing_clang = ClangToolDriver::with_binary_and_temp(
        PathBuf::from("/nonexistent/rook_clang_xyz"),
        std::env::temp_dir(),
    );
    ensure(
        bad_tmp_clang
            .ir_to_assembly("invalid", OptLevel::O0)
            .is_err()
            && missing_clang
                .ir_to_assembly("invalid", OptLevel::O0)
                .is_err()
            && missing_clang
                .ir_to_object("invalid", OptLevel::O0, &obj_path)
                .is_err()
            && missing_clang
                .link_executable(&obj_path, "invalid", OptLevel::O0, &bin_plain)
                .is_err()
            && missing_clang
                .compile_ir_and_link_executable(
                    "target triple = \"x86_64-pc-windows-msvc\"\n",
                    "int main(void) { return 0; }\n",
                    OptLevel::O2,
                    &bin_plain,
                )
                .is_err()
            && missing_clang
                .compile_ir_and_link_executable(
                    "; rook-link-dir: /tmp\ntarget triple = \"x86_64-pc-windows-msvc\"\n",
                    "",
                    OptLevel::O2,
                    &bin_plain,
                )
                .is_err()
            && clang
                .ir_to_assembly("not valid llvm ir {{{", OptLevel::O0)
                .is_err(),
        "ClangToolDriver error paths",
    )?;

    let aot_bad = AotCompiler::new(&ctx, &missing_clang);
    let empty_m = MlirModule {
        target_triple: "arm64-apple-macosx14.0.0".to_owned(),
        funcs: vec![],
    };
    ensure(
        aot_bad
            .emit_standalone_executable(&mlir_ext, &bin_plain, b"", None)
            .is_err()
            && aot.emit_assembly(&empty_m).is_err()
            && aot.emit_object_file(&empty_m, &obj_path).is_err()
            && aot
                .emit_standalone_executable(&empty_m, &bin_plain, b"", None)
                .is_err(),
        "AotCompiler missing clang and empty module error paths",
    )
}
