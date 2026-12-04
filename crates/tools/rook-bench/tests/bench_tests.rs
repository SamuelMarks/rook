// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and 100% branch-coverage tests for `rook-bench`.

use rook_bench::{
    DEFAULT_COW_HLRIR, DEFAULT_FUSION_HLRIR, DEFAULT_SIMD_RIR, bench_exit_code,
    collect_bench_files, run_bench_cli, run_benchmark_suite, run_single_r_bench,
    verify_o3_optimizations, verify_o3_optimizations_with_inputs,
};
use rook_codegen::{ClangToolDriver, LlvmToolDriver, OptLevel, codegen_err};
use rook_error::{RookError, RookResult, ensure};
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};

/// Configurable mock [`LlvmToolDriver`] returning canned assembly or failing on demand.
struct MockAsmDriver {
    /// Assembly payload returned by `ir_to_assembly` when `fail` is `false`.
    asm_text: &'static str,
    /// When `true`, `ir_to_assembly` returns [`RookError::Codegen`].
    fail: bool,
}

impl LlvmToolDriver for MockAsmDriver {
    /// Returns `self.asm_text` or a simulated [`RookError::Codegen`].
    ///
    /// # Arguments
    /// * `llvm_ir` - LLVM IR input text.
    /// * `opt` - Optimization level.
    ///
    /// # Returns
    /// Assembly string on success.
    ///
    /// # Errors
    /// Returns [`RookError::Codegen`] when `self.fail` is `true`.
    fn ir_to_assembly(&self, llvm_ir: &str, opt: OptLevel) -> RookResult<String> {
        let _ = (llvm_ir, opt);
        if self.fail {
            return Err(codegen_err("mock assembly failure"));
        }
        Ok(self.asm_text.to_owned())
    }

    /// Unused stub for object emission.
    ///
    /// # Arguments
    /// * `llvm_ir` - LLVM IR input text.
    /// * `opt` - Optimization level.
    /// * `out_obj` - Object output path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails in this mock.
    fn ir_to_object(&self, llvm_ir: &str, opt: OptLevel, out_obj: &Path) -> RookResult<()> {
        let _ = (llvm_ir, opt, out_obj);
        Ok(())
    }

    /// Unused stub for executable linking.
    ///
    /// # Arguments
    /// * `obj_path` - Object path.
    /// * `c_stub` - C launcher stub.
    /// * `opt` - Optimization level.
    /// * `out_bin` - Executable output path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails in this mock.
    fn link_executable(
        &self,
        obj_path: &Path,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let _ = (obj_path, c_stub, opt, out_bin);
        Ok(())
    }

    /// Unused stub for single-step IR + C stub linking.
    ///
    /// # Arguments
    /// * `llvm_ir` - LLVM IR input text.
    /// * `c_stub` - C launcher stub.
    /// * `opt` - Optimization level.
    /// * `out_bin` - Executable output path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails in this mock.
    fn compile_ir_and_link_executable(
        &self,
        llvm_ir: &str,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let _ = (llvm_ir, c_stub, opt, out_bin);
        Ok(())
    }
}

/// Runs the live workspace `benches/` suite and verifies `-O3` fusion, compact ranges, COW, and SIMD!
#[test]
fn live_workspace_r_benchmarks_and_o3_optimizations_pass() -> RookResult<()> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "test",
            message: "failed to locate workspace root".to_owned(),
        })?;

    let clang = ClangToolDriver::default();
    let summary = run_benchmark_suite(workspace_root, &clang)?;
    ensure(
        summary.cases.len() == 7,
        "expected all 7 clean-room R benchmarks",
    )?;
    ensure(
        summary.opt_audit.unopt_elemental_kernels == 2
            && summary.opt_audit.fused_elemental_kernels == 1,
        "elemental fusion 2 -> 1",
    )?;
    ensure(
        summary.opt_audit.compact_range_zero_alloc,
        "O(1) compact range zero-alloc verified",
    )?;
    ensure(
        summary.opt_audit.cow_in_place_verified,
        "COW in-place loop update verified",
    )?;
    ensure(
        summary.opt_audit.o0_kernel_loops == 2 && summary.opt_audit.o3_kernel_loops == 1,
        "MLIR kernel loop passes halved 2 -> 1",
    )?;
    ensure(
        summary.opt_audit.o3_simd_verified && summary.opt_audit.jit_fast_path_nanos > 0,
        "-O3 SIMD and JIT fast-path verified",
    )?;

    // Also test `bench_exit_code` and `run_bench_cli` with explicit workspace root!
    let ok_mock = MockAsmDriver {
        asm_text: "\t.text\n\tret\n",
        fail: false,
    };
    let explicit_args = vec![
        "rook-bench".to_owned(),
        "run-all".to_owned(),
        workspace_root.to_string_lossy().into_owned(),
    ];
    let code = bench_exit_code(&explicit_args, Path::new("/unused"), &ok_mock);
    ensure(code == ExitCode::SUCCESS, "explicit root SUCCESS")
}

/// Covers all file-discovery, single-bench error, CLI error, and binary `main` branches.
#[test]
fn discovery_and_cli_error_branches_cover_all_paths() -> RookResult<()> {
    let ok_mock = MockAsmDriver {
        asm_text: "\t.text\n\tret\n",
        fail: false,
    };
    let fail_mock = MockAsmDriver {
        asm_text: "",
        fail: true,
    };

    let tmp = std::env::temp_dir().join("rook_bench_cov_ws");
    let _ = fs::remove_dir_all(&tmp);
    ensure(
        collect_bench_files(&tmp.join("missing")).is_err(),
        "missing benches dir fails",
    )?;

    let benches_dir = tmp.join("benches");
    fs::create_dir_all(&benches_dir)?;
    fs::write(benches_dir.join("notes.txt"), "ignored non-R file")?;
    ensure(
        collect_bench_files(&benches_dir).is_err(),
        "directory with zero .R files fails",
    )?;

    ensure(
        run_single_r_bench(&benches_dir.join("nonexistent.R")).is_err(),
        "missing .R file fails",
    )?;

    let bad_lit = benches_dir.join("01_bad_lit.R");
    fs::write(&bad_lit, "# CHECK: [[UNCLOSED\nprint(1L)\n")?;
    ensure(
        run_single_r_bench(&bad_lit).is_err(),
        "bad lit directive fails",
    )?;
    let _ = fs::remove_file(&bad_lit);

    let bad_eval = benches_dir.join("02_bad_eval.R");
    fs::write(&bad_eval, "# RUN: %rook run %s\nstop('bench boom')\n")?;
    ensure(
        run_single_r_bench(&bad_eval).is_err(),
        "runtime R error fails",
    )?;
    ensure(
        run_benchmark_suite(&tmp, &ok_mock).is_err(),
        "suite propagates failing R bench",
    )?;
    let _ = fs::remove_file(&bad_eval);

    let bad_check = benches_dir.join("03_bad_check.R");
    fs::write(
        &bad_check,
        "# RUN: %rook run %s\nprint(1L)\n# CHECK: [1] 999\n",
    )?;
    ensure(
        run_single_r_bench(&bad_check).is_err(),
        "FileCheck mismatch fails",
    )?;
    let _ = fs::remove_file(&bad_check);

    let good_bench = benches_dir.join("04_good.R");
    fs::write(
        &good_bench,
        "# RUN: %rook run %s\nprint(42L)\n# CHECK: [1] 42\n",
    )?;
    let single_ok = run_single_r_bench(&good_bench)?;
    ensure(single_ok.name == "04_good", "stem extracted")?;

    let default_args = vec!["rook-bench".to_owned(), "run-all".to_owned()];
    let cli_line = run_bench_cli(&default_args, &tmp, &ok_mock)?;
    ensure(
        cli_line.contains("rook-bench ok: 1 R benchmarks"),
        "default root ok",
    )?;
    ensure(
        run_benchmark_suite(&tmp, &fail_mock).is_err(),
        "suite propagates verify_o3_optimizations failure",
    )?;
    ensure(
        run_bench_cli(
            &default_args,
            Path::new("/nonexistent_rook_bench_ws"),
            &ok_mock,
        )
        .is_err(),
        "run_bench_cli propagates missing benches dir",
    )?;

    let bad_cli = vec!["rook-bench".to_owned(), "invalid-sub".to_owned()];
    ensure(
        bench_exit_code(&bad_cli, &tmp, &ok_mock) == ExitCode::FAILURE,
        "bad subcommand returns FAILURE",
    )?;
    let _ = fs::remove_dir_all(&tmp);

    let bin_out = Command::new(env!("CARGO_BIN_EXE_rook-bench")).output()?;
    ensure(
        !bin_out.status.success(),
        "no-arg rook-bench binary exits non-zero",
    )
}

/// Covers all `verify_o3_optimizations_with_inputs` IR parse, invariant, and toolchain error branches.
#[test]
fn o3_audit_ir_and_toolchain_error_branches_cover_all_paths() -> RookResult<()> {
    let ok_mock = MockAsmDriver {
        asm_text: "\t.text\n\tret\n",
        fail: false,
    };
    let fail_mock = MockAsmDriver {
        asm_text: "",
        fail: true,
    };
    let empty_asm_mock = MockAsmDriver {
        asm_text: "   ",
        fail: false,
    };
    let no_fusion_hlrir = r#"hlrir.module {
  hlrir.func #fn1 "no_fuse" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1():
    %v1 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 1L
    hlrir.return %v1
  }
}"#;

    ensure(
        verify_o3_optimizations_with_inputs(
            "not hlrir",
            DEFAULT_COW_HLRIR,
            DEFAULT_SIMD_RIR,
            &ok_mock,
        )
        .is_err(),
        "bad fusion HLRIR fails",
    )?;
    ensure(
        verify_o3_optimizations_with_inputs(
            no_fusion_hlrir,
            DEFAULT_COW_HLRIR,
            DEFAULT_SIMD_RIR,
            &ok_mock,
        )
        .is_err(),
        "non-fusing HLRIR fails fusion invariant",
    )?;
    ensure(
        verify_o3_optimizations_with_inputs(
            DEFAULT_FUSION_HLRIR,
            "not hlrir",
            DEFAULT_SIMD_RIR,
            &ok_mock,
        )
        .is_err(),
        "bad COW HLRIR fails",
    )?;
    ensure(
        verify_o3_optimizations_with_inputs(
            DEFAULT_FUSION_HLRIR,
            no_fusion_hlrir,
            DEFAULT_SIMD_RIR,
            &ok_mock,
        )
        .is_err(),
        "HLRIR without COW subassign fails COW invariant",
    )?;
    ensure(
        verify_o3_optimizations_with_inputs(
            DEFAULT_FUSION_HLRIR,
            DEFAULT_COW_HLRIR,
            "not rir",
            &ok_mock,
        )
        .is_err(),
        "bad SIMD RIR fails",
    )?;
    ensure(
        verify_o3_optimizations(&fail_mock).is_err(),
        "failing LlvmToolDriver propagates Codegen error",
    )?;
    ensure(
        verify_o3_optimizations(&empty_asm_mock).is_err(),
        "empty assembly fails o3_simd_verified check",
    )
}
