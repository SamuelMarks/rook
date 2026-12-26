// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `rook build-shlib` cross-platform shared-object planner and C23 `dyn.load` tests.

use rook_codegen::{ClangToolDriver, OptLevel};
use rook_driver::{
    BuildShlibOptions, OsShlibToolRunner, RookCommand, ShlibCompilerPlan, ShlibPlatformKind,
    ShlibSourceLang, ShlibToolRunner, TargetOverrides, execute_build_shlib_in_dir,
    execute_build_shlib_with_runner, execute_rook_command, parse_rook_args, plan_shlib_invocation,
};
use rook_error::{RookError, RookResult, ensure};
use std::cell::RefCell;
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};

/// Writer that always fails with [`io::ErrorKind::BrokenPipe`] to test output stream error propagation.
struct FailingShlibWriter;

impl Write for FailingShlibWriter {
    /// Always returns `BrokenPipe`.
    ///
    /// # Arguments
    /// * `_buf` - Ignored payload.
    ///
    /// # Returns
    /// Always `Err`.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"))
    }

    /// Always returns `BrokenPipe`.
    ///
    /// # Returns
    /// Always `Err`.
    ///
    /// # Errors
    /// Always returns [`io::ErrorKind::BrokenPipe`].
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"))
    }
}

/// Recording mock [`ShlibToolRunner`] verifying staged headers exist during compilation.
struct MockShlibRunner {
    /// Recorded plans.
    plans: RefCell<Vec<ShlibCompilerPlan>>,
    /// Whether to simulate a compiler failure.
    should_fail: bool,
}

impl ShlibToolRunner for MockShlibRunner {
    /// Records `plan` after verifying staged `rook_ext.h` and `rook_compat_api.h` exist in `-I <dir>`.
    ///
    /// # Arguments
    /// * `plan` - Planned compiler command.
    ///
    /// # Returns
    /// `Ok(())` when `!self.should_fail`.
    ///
    /// # Errors
    /// Returns [`RookError::Codegen`] when `self.should_fail` or staged headers are missing.
    fn run_shlib_compiler(&self, plan: &ShlibCompilerPlan) -> RookResult<()> {
        if let Some(inc_pos) = plan.args.iter().position(|a| a == "-I")
            && let Some(dir_str) = plan.args.get(inc_pos.saturating_add(1))
        {
            let dir = Path::new(dir_str);
            ensure(
                dir.join("rook_ext.h").is_file() && dir.join("rook_compat_api.h").is_file(),
                "staged C23 headers present during compilation",
            )?;
        }
        self.plans.borrow_mut().push(plan.clone());
        if self.should_fail {
            Err(RookError::Codegen {
                message: "mock shlib compiler failed".to_owned(),
            })
        } else {
            Ok(())
        }
    }
}

/// Converts whitespace-separated tokens into `Vec<String>`.
///
/// # Arguments
/// * `s` - Space-separated CLI command line.
///
/// # Returns
/// Token vector.
fn argv(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

/// Verifies `parse_rook_args` (`build-shlib`), `ShlibPlatformKind`, and `ShlibSourceLang` classification.
#[test]
fn build_shlib_cli_platform_and_source_lang_cover_all_branches() -> RookResult<()> {
    let cmd = parse_rook_args(&argv(
        "rook build-shlib a.c b.cpp c.f90 -o out.so -I inc1 -Iinc2 -L lib1 -Llib2 -l m -lblas -O3 --target x86_64-unknown-linux-gnu",
    ))?;
    let RookCommand::BuildShlib(parsed) = cmd else {
        return Err(RookError::Codegen {
            message: "expected BuildShlib".to_owned(),
        });
    };
    ensure(
        parsed.sources.len() == 3
            && parsed.include_dirs.len() == 2
            && parsed.lib_dirs.len() == 2
            && parsed.libs == vec!["m".to_owned(), "blas".to_owned()]
            && parsed.opt_level == OptLevel::O3,
        "parsed build-shlib options",
    )?;
    for bad_cli in [
        "rook build-shlib",
        "rook build-shlib a.c -o",
        "rook build-shlib a.c -I",
        "rook build-shlib a.c -L",
        "rook build-shlib a.c -l",
        "rook build-shlib a.c --unknown-flag",
        "rook build-shlib a.c --target",
    ] {
        ensure(parse_rook_args(&argv(bad_cli)).is_err(), bad_cli)?;
    }
    ensure(
        ShlibPlatformKind::from_target_triple("x86_64-unknown-linux-gnu")?
            == ShlibPlatformKind::LinuxElfSo
            && ShlibPlatformKind::from_target_triple("aarch64-apple-darwin")?
                == ShlibPlatformKind::MacosMachODylib
            && ShlibPlatformKind::from_target_triple("x86_64-pc-darwin")?
                == ShlibPlatformKind::MacosMachODylib
            && ShlibPlatformKind::from_target_triple("x86_64-pc-windows-msvc")?
                == ShlibPlatformKind::WindowsMsvcDll
            && ShlibPlatformKind::from_target_triple("wasm32-unknown-unknown").is_err()
            && ShlibPlatformKind::from_target_triple("wasm64-unknown-unknown").is_err(),
        "ShlibPlatformKind triples",
    )?;
    for ext in ["c", "cc", "cpp", "cxx", "f", "for", "f90", "f95"] {
        let _ = ShlibSourceLang::classify(Path::new(&format!("kern.{ext}")))?;
    }
    ensure(
        ShlibSourceLang::classify(Path::new("kern.py")).is_err()
            && ShlibSourceLang::classify(Path::new("no_ext")).is_err(),
        "unsupported source extension rejected",
    )
}

/// Verifies `plan_shlib_invocation` across single-language Linux, macOS, and Windows targets.
#[test]
fn build_shlib_invocation_planner_covers_single_language_platforms() -> RookResult<()> {
    let inc_dir = Path::new("/tmp/rook_inc");
    let empty_opts = BuildShlibOptions {
        sources: Vec::new(),
        output: None,
        include_dirs: Vec::new(),
        lib_dirs: Vec::new(),
        libs: Vec::new(),
        opt_level: OptLevel::O0,
        target: TargetOverrides::default(),
    };
    ensure(
        plan_shlib_invocation(&empty_opts, inc_dir).is_err(),
        "empty sources rejected",
    )?;
    for (triple, opt, src_name, expected_prog, expected_ext) in [
        (
            "x86_64-unknown-linux-gnu",
            OptLevel::O0,
            "k.c",
            "clang",
            "so",
        ),
        (
            "aarch64-apple-darwin",
            OptLevel::O1,
            "k.cpp",
            "clang++",
            "dylib",
        ),
        (
            "x86_64-pc-windows-msvc",
            OptLevel::O2,
            "k.f90",
            "gfortran",
            "dll",
        ),
    ] {
        let opts = BuildShlibOptions {
            sources: vec![PathBuf::from(src_name)],
            include_dirs: vec![PathBuf::from("/inc")],
            lib_dirs: vec![PathBuf::from("/lib")],
            libs: vec!["m".to_owned()],
            opt_level: opt,
            target: TargetOverrides {
                triple: Some(triple.to_owned()),
                ..TargetOverrides::default()
            },
            ..empty_opts.clone()
        };
        let plan = plan_shlib_invocation(&opts, inc_dir)?;
        ensure(
            plan.program == expected_prog && plan.platform.extension() == expected_ext,
            expected_prog,
        )?;
    }
    Ok(())
}

/// Verifies `plan_shlib_invocation` mixed C/C++/Fortran driver selection and target/extension errors.
#[test]
fn build_shlib_invocation_planner_covers_mixed_langs_and_rejections() -> RookResult<()> {
    let inc_dir = Path::new("/tmp/rook_inc");
    let empty_opts = BuildShlibOptions {
        sources: Vec::new(),
        output: None,
        include_dirs: Vec::new(),
        lib_dirs: Vec::new(),
        libs: Vec::new(),
        opt_level: OptLevel::O2,
        target: TargetOverrides::default(),
    };
    let mk_srcs = |names: &[&str]| BuildShlibOptions {
        sources: names.iter().map(PathBuf::from).collect(),
        ..empty_opts.clone()
    };
    let mixed = plan_shlib_invocation(
        &BuildShlibOptions {
            opt_level: OptLevel::O3,
            ..mk_srcs(&["a.c", "b.cpp", "c.f90"])
        },
        inc_dir,
    )?;
    let c_and_cpp = plan_shlib_invocation(&mk_srcs(&["a.c", "b.cpp"]), inc_dir)?;
    let cpp_and_fort = plan_shlib_invocation(&mk_srcs(&["b.cpp", "c.f90"]), inc_dir)?;
    let c_and_fort = plan_shlib_invocation(&mk_srcs(&["a.c", "c.f90"]), inc_dir)?;
    ensure(
        mixed.args.iter().any(|a| a == "-lgfortran")
            && c_and_cpp.program == "clang++"
            && c_and_fort.program == "clang"
            && cpp_and_fort.program == "clang++"
            && cpp_and_fort.args.iter().any(|a| a == "-lgfortran"),
        "mixed language driver selection",
    )?;
    for bad_opts in [
        mk_srcs(&["a.py"]),
        BuildShlibOptions {
            target: TargetOverrides {
                triple: Some("wasm32-unknown-unknown".to_owned()),
                ..TargetOverrides::default()
            },
            ..mk_srcs(&["a.c"])
        },
        BuildShlibOptions {
            target: TargetOverrides {
                triple: Some("unknown-bad-triple".to_owned()),
                ..TargetOverrides::default()
            },
            ..mk_srcs(&["a.c"])
        },
    ] {
        ensure(
            plan_shlib_invocation(&bad_opts, inc_dir).is_err(),
            "planner rejection",
        )?;
    }
    Ok(())
}

/// Verifies `execute_build_shlib_with_runner`, `execute_build_shlib_in_dir`, and `OsShlibToolRunner` faults.
#[test]
fn build_shlib_mock_and_os_runners_cover_all_io_and_process_faults() -> RookResult<()> {
    let empty_opts = BuildShlibOptions {
        sources: Vec::new(),
        output: None,
        include_dirs: Vec::new(),
        lib_dirs: Vec::new(),
        libs: Vec::new(),
        opt_level: OptLevel::O0,
        target: TargetOverrides::default(),
    };
    let c_only = BuildShlibOptions {
        sources: vec![PathBuf::from("ext.c")],
        opt_level: OptLevel::O2,
        ..empty_opts.clone()
    };
    let ok_runner = MockShlibRunner {
        plans: RefCell::new(Vec::new()),
        should_fail: false,
    };
    let fail_runner = MockShlibRunner {
        plans: RefCell::new(Vec::new()),
        should_fail: true,
    };
    let mut out_buf = Vec::new();
    let built_path = execute_build_shlib_with_runner(&c_only, &ok_runner, &mut out_buf)?;
    ensure(
        !built_path.as_os_str().is_empty() && ok_runner.plans.borrow().len() == 1,
        "mock runner recorded plan",
    )?;
    ensure(
        execute_build_shlib_with_runner(&c_only, &ok_runner, &mut FailingShlibWriter).is_err()
            && execute_build_shlib_with_runner(&empty_opts, &ok_runner, &mut out_buf).is_err()
            && execute_build_shlib_with_runner(&c_only, &fail_runner, &mut out_buf).is_err(),
        "writer, planner, and runner failures propagated",
    )?;
    let fault_root = std::env::temp_dir().join(format!("rook_shlib_fault_{}", std::process::id()));
    let _ = fs::remove_dir_all(&fault_root);
    fs::create_dir_all(&fault_root).map_err(RookError::from)?;
    let blocker_file = fault_root.join("blocker_file");
    fs::write(&blocker_file, b"x").map_err(RookError::from)?;
    let blocked_s1 = fault_root.join("s1");
    let blocked_s2 = fault_root.join("s2");
    fs::create_dir_all(blocked_s1.join("rook_ext.h")).map_err(RookError::from)?;
    fs::create_dir_all(blocked_s2.join("rook_compat_api.h")).map_err(RookError::from)?;
    let io_errs =
        execute_build_shlib_in_dir(&c_only, &ok_runner, &blocker_file.join("sub"), &mut out_buf)
            .is_err()
            && execute_build_shlib_in_dir(&c_only, &ok_runner, &blocked_s1, &mut out_buf).is_err()
            && execute_build_shlib_in_dir(&c_only, &ok_runner, &blocked_s2, &mut out_buf).is_err();
    let _ = fs::remove_dir_all(&fault_root);
    ensure(io_errs, "create_dir_all and header write I/O failures")?;

    let host_runner = OsShlibToolRunner;
    host_runner.run_shlib_compiler(&ShlibCompilerPlan {
        program: "rustc".to_owned(),
        args: vec!["--version".to_owned()],
        output_path: PathBuf::from("ok"),
        platform: ShlibPlatformKind::LinuxElfSo,
    })?;
    ensure(
        host_runner
            .run_shlib_compiler(&ShlibCompilerPlan {
                program: "rustc".to_owned(),
                args: vec!["--definitely-invalid-rook-flag".to_owned()],
                output_path: PathBuf::from("fail"),
                platform: ShlibPlatformKind::LinuxElfSo,
            })
            .is_err()
            && host_runner
                .run_shlib_compiler(&ShlibCompilerPlan {
                    program: "/nonexistent_rook_compiler_bin_xyz".to_owned(),
                    args: Vec::new(),
                    output_path: PathBuf::from("fail"),
                    platform: ShlibPlatformKind::LinuxElfSo,
                })
                .is_err(),
        "OsShlibToolRunner failure branches",
    )
}

/// Verifies end-to-end `RookCommand::BuildShlib` compilation of a real C23 library and live `dyn.load` + `.C`.
#[test]
fn build_shlib_compiles_live_c23_extension_and_runs_via_dyn_load() -> RookResult<()> {
    let tmp_dir = std::env::temp_dir().join(format!("rook_e2e_shlib_{}", std::process::id()));
    fs::create_dir_all(&tmp_dir).map_err(|e| RookError::io_with_path(&tmp_dir, e))?;
    let c_src = tmp_dir.join("real_c23_ext.c");
    let out_lib = tmp_dir.join(format!("real_c23_ext.{}", std::env::consts::DLL_EXTENSION));
    fs::write(
        &c_src,
        "/* SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception */\n#include \"rook_compat_api.h\"\nROOK_EXT_EXPORT void c_triple_val(double *x) { *x = (*x) * 3.0; }\n",
    )
    .map_err(|e| RookError::io_with_path(&c_src, e))?;
    let real_cmd = RookCommand::BuildShlib(BuildShlibOptions {
        sources: vec![c_src],
        output: Some(out_lib.clone()),
        include_dirs: Vec::new(),
        lib_dirs: Vec::new(),
        libs: Vec::new(),
        opt_level: OptLevel::O2,
        target: TargetOverrides::default(),
    });
    let build_res = execute_rook_command(
        &real_cmd,
        &ClangToolDriver::default(),
        None,
        &mut Cursor::new(Vec::<u8>::new()),
        &mut Vec::new(),
    );
    if build_res.is_ok() {
        let mut live_session = rook_eval::RSession::default();
        let norm_lib = out_lib.to_string_lossy().replace('\\', "/");
        let script = format!(
            "dyn.load(r\"---({norm_lib})---\")\nr <- .C('c_triple_val', x = 7.0)\nstopifnot(r$x == 21.0)\ndyn.unload(r\"---({norm_lib})---\")\n"
        );
        live_session.eval_source(rook_core::FileId::MIN, &script)?;
    }
    let _ = fs::remove_dir_all(&tmp_dir);
    build_res
}
