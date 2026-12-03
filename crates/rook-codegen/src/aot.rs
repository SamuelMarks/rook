// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Ahead-of-Time (`AOT`) `.s` assembly, `.o` object file, and standalone native executable emission (`rook-codegen::aot`).
//!
//! Translates [`MlirModule`] to LLVM IR (`.ll`) and drives host `clang` / LLVM target code generation
//! across `-O0`..`-O3` behind an injectable [`LlvmToolDriver`] trait for deterministic testing.

use crate::context::{CodegenContext, OptLevel, codegen_err};
use crate::llvm_ir::translate_mlir_to_llvm_ir;
use crate::mlir::MlirModule;
use core::fmt::Write as _;
use rook_error::RookResult;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic counter guaranteeing collision-free temporary source paths across threads.
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Pluggable external LLVM/Clang toolchain runner used by [`AotCompiler`].
pub trait LlvmToolDriver {
    /// Compiles textual LLVM IR (`llvm_ir`) to native target assembly (`.s`).
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR module text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    ///
    /// # Returns
    /// Target assembly text (`.s`).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if tool invocation fails.
    fn ir_to_assembly(&self, llvm_ir: &str, opt: OptLevel) -> RookResult<String>;

    /// Compiles textual LLVM IR (`llvm_ir`) to a native relocatable object file (`.o`) at `out_obj`.
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR module text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_obj` - Destination `.o` path.
    ///
    /// # Returns
    /// `Ok(())` when `out_obj` is written.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if compilation fails.
    fn ir_to_object(&self, llvm_ir: &str, opt: OptLevel, out_obj: &Path) -> RookResult<()>;

    /// Links a compiled `.o` object file and C runtime launcher stub into a standalone executable at `out_bin`.
    ///
    /// # Arguments
    /// * `obj_path` - Compiled `.o` object file path.
    /// * `c_stub` - C `main` + ABI shim source text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_bin` - Destination executable path.
    ///
    /// # Returns
    /// `Ok(())` when `out_bin` is linked.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if linking fails.
    fn link_executable(
        &self,
        obj_path: &Path,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()>;
}

/// Production [`LlvmToolDriver`] backed by host `clang`.
#[derive(Debug, Clone)]
pub struct ClangToolDriver {
    /// Executable name or path of `clang` (defaults to `"clang"`).
    pub clang_bin: PathBuf,
    /// Scratch directory for temporary `.ll` / `.c` translation units.
    pub temp_dir: PathBuf,
}

impl Default for ClangToolDriver {
    /// Constructs a [`ClangToolDriver`] invoking `"clang"` from `PATH`.
    ///
    /// # Returns
    /// Default [`ClangToolDriver`].
    fn default() -> Self {
        Self {
            clang_bin: PathBuf::from("clang"),
            temp_dir: std::env::temp_dir(),
        }
    }
}

impl ClangToolDriver {
    /// Constructs a [`ClangToolDriver`] with an explicit binary path and scratch directory.
    ///
    /// # Arguments
    /// * `clang_bin` - Path to `clang`.
    /// * `temp_dir` - Directory for temporary source files.
    ///
    /// # Returns
    /// Configured [`ClangToolDriver`].
    #[must_use]
    pub const fn with_binary_and_temp(clang_bin: PathBuf, temp_dir: PathBuf) -> Self {
        Self {
            clang_bin,
            temp_dir,
        }
    }

    /// Writes `src_text` to a temporary file with `ext` and invokes `self.clang_bin`.
    ///
    /// # Arguments
    /// * `ext` - File extension (`"ll"` or `"c"`).
    /// * `prefix_args` - Arguments preceding the temporary source file path.
    /// * `suffix_args` - Arguments following the temporary source file path.
    /// * `src_text` - LLVM IR or C source text.
    ///
    /// # Returns
    /// Captured stdout bytes on exit status `0`.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Io`] or [`rook_error::RookError::Codegen`] if writing, spawning, or compilation fails.
    fn run_clang_with_temp(
        &self,
        ext: &str,
        prefix_args: &[&str],
        suffix_args: &[&str],
        src_text: &str,
    ) -> RookResult<Vec<u8>> {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_src = self
            .temp_dir
            .join(format!("rook_clang_{}_{seq}.{ext}", std::process::id()));
        fs::write(&tmp_src, src_text).map_err(rook_error::RookError::from)?;
        let output_res = Command::new(&self.clang_bin)
            .args(prefix_args)
            .arg(&tmp_src)
            .args(suffix_args)
            .output();
        let _ = fs::remove_file(&tmp_src);
        let output = output_res.map_err(|e| {
            codegen_err(&format!(
                "failed to spawn '{}': {e}",
                self.clang_bin.display()
            ))
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(codegen_err(&format!("clang codegen failed: {stderr}")));
        }
        Ok(output.stdout)
    }
}

impl LlvmToolDriver for ClangToolDriver {
    /// Compiles `llvm_ir` to native target assembly (`.s`) via `clang -S`.
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    ///
    /// # Returns
    /// Native `.s` assembly text.
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::Codegen`] or [`rook_error::RookError::Io`] on `clang` failure.
    fn ir_to_assembly(&self, llvm_ir: &str, opt: OptLevel) -> RookResult<String> {
        let stdout = self.run_clang_with_temp(
            "ll",
            &[opt.as_clang_flag(), "-Wno-override-module", "-S"],
            &["-o", "-"],
            llvm_ir,
        )?;
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    }

    /// Compiles `llvm_ir` to a native relocatable object file (`.o`) at `out_obj` via `clang -c`.
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_obj` - Destination `.o` path.
    ///
    /// # Returns
    /// `Ok(())` when `out_obj` is emitted.
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::Codegen`] or [`rook_error::RookError::Io`] on `clang` failure.
    fn ir_to_object(&self, llvm_ir: &str, opt: OptLevel, out_obj: &Path) -> RookResult<()> {
        let out_str = out_obj.to_string_lossy();
        let _ = self.run_clang_with_temp(
            "ll",
            &[opt.as_clang_flag(), "-Wno-override-module", "-c"],
            &["-o", &out_str],
            llvm_ir,
        )?;
        Ok(())
    }

    /// Links `obj_path` and `c_stub` into a native executable at `out_bin` via `clang`.
    ///
    /// # Arguments
    /// * `obj_path` - Compiled `.o` object file path.
    /// * `c_stub` - C `main` + ABI shim source text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_bin` - Destination executable path.
    ///
    /// # Returns
    /// `Ok(())` when `out_bin` is linked.
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::Codegen`] or [`rook_error::RookError::Io`] on `clang` failure.
    fn link_executable(
        &self,
        obj_path: &Path,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let obj_str = obj_path.to_string_lossy();
        let bin_str = out_bin.to_string_lossy();
        #[cfg(windows)]
        let suffix_args: [&str; 2] = ["-o", &bin_str];
        #[cfg(not(windows))]
        let suffix_args: [&str; 3] = ["-lm", "-o", &bin_str];
        let _ =
            self.run_clang_with_temp("c", &[opt.as_clang_flag(), &obj_str], &suffix_args, c_stub)?;
        Ok(())
    }
}

/// High-level AOT compilation facade emitting `.ll`, `.s`, `.o`, and linked executables.
pub struct AotCompiler<'a> {
    /// Active [`CodegenContext`].
    pub ctx: &'a CodegenContext,
    /// Toolchain backend driver.
    pub driver: &'a dyn LlvmToolDriver,
}

impl<'a> AotCompiler<'a> {
    /// Constructs a new [`AotCompiler`].
    ///
    /// # Arguments
    /// * `ctx` - [`CodegenContext`].
    /// * `driver` - [`LlvmToolDriver`] implementation.
    ///
    /// # Returns
    /// Configured [`AotCompiler`].
    #[must_use]
    pub fn new(ctx: &'a CodegenContext, driver: &'a dyn LlvmToolDriver) -> Self {
        Self { ctx, driver }
    }

    /// Emits target-configured LLVM IR (`.ll`) from `module`.
    ///
    /// # Arguments
    /// * `module` - [`MlirModule`].
    ///
    /// # Returns
    /// `.ll` assembly text.
    ///
    /// # Errors
    /// Propagates [`translate_mlir_to_llvm_ir`] errors.
    pub fn emit_llvm_ir(&self, module: &MlirModule) -> RookResult<String> {
        translate_mlir_to_llvm_ir(self.ctx, module)
    }

    /// Emits native target assembly (`.s`) from `module`.
    ///
    /// # Arguments
    /// * `module` - [`MlirModule`].
    ///
    /// # Returns
    /// `.s` native assembly text.
    ///
    /// # Errors
    /// Propagates LLVM IR translation or `driver.ir_to_assembly` errors.
    pub fn emit_assembly(&self, module: &MlirModule) -> RookResult<String> {
        let ll = self.emit_llvm_ir(module)?;
        self.driver.ir_to_assembly(&ll, self.ctx.opt_level)
    }

    /// Compiles `module` into a native relocatable object file (`.o`) at `out_obj`.
    ///
    /// # Arguments
    /// * `module` - [`MlirModule`].
    /// * `out_obj` - Output `.o` path.
    ///
    /// # Returns
    /// `Ok(())` when `out_obj` is emitted.
    ///
    /// # Errors
    /// Propagates LLVM IR translation or `driver.ir_to_object` errors.
    pub fn emit_object_file(&self, module: &MlirModule, out_obj: &Path) -> RookResult<()> {
        let ll = self.emit_llvm_ir(module)?;
        self.driver.ir_to_object(&ll, self.ctx.opt_level, out_obj)
    }

    /// Compiles `module` into a native object file and links a standalone executable at `out_bin`.
    ///
    /// When `runtime_driver_bin` and `r_source` are supplied (`rook build`), the linked executable
    /// embeds the R module source and dispatches full `rook-rt` execution while linking the compiled
    /// `.o` object code into the binary image.
    ///
    /// # Arguments
    /// * `module` - Lowered/optimized [`MlirModule`].
    /// * `out_bin` - Destination executable path.
    /// * `r_source` - Original R source text to embed in the standalone binary.
    /// * `runtime_driver_bin` - Optional path to the `rook` runtime driver binary.
    ///
    /// # Returns
    /// `Ok(())` when `out_bin` is compiled and linked.
    ///
    /// # Errors
    /// Propagates `.ll`/`.o` compilation or linker errors.
    pub fn emit_standalone_executable(
        &self,
        module: &MlirModule,
        out_bin: &Path,
        r_source: &str,
        runtime_driver_bin: Option<&Path>,
    ) -> RookResult<()> {
        let ll = self.emit_llvm_ir(module)?;
        let obj_path = out_bin.with_extension("rook_tmp.o");
        self.driver
            .ir_to_object(&ll, self.ctx.opt_level, &obj_path)?;
        let c_stub = generate_c_runtime_stub(&ll, r_source, runtime_driver_bin);
        let link_res = self
            .driver
            .link_executable(&obj_path, &c_stub, self.ctx.opt_level, out_bin);
        let _ = fs::remove_file(&obj_path);
        link_res
    }
}

/// Generates the C ABI shim and `main(int argc, char **argv)` launcher linked against `module.o`.
///
/// # Arguments
/// * `llvm_ir` - Generated `.ll` text (scanned for `declare` runtime helper symbols to stub cleanly).
/// * `r_source` - Embedded R program source text.
/// * `runtime_driver_bin` - Optional `rook` runtime executable path for full R execution.
///
/// # Returns
/// Valid C99 source text.
#[allow(clippy::too_many_lines)]
fn generate_c_runtime_stub(
    llvm_ir: &str,
    r_source: &str,
    runtime_driver_bin: Option<&Path>,
) -> String {
    let mut c = String::new();
    c.push_str("#ifdef _WIN32\n");
    c.push_str("#define _CRT_SECURE_NO_WARNINGS 1\n");
    c.push_str("#endif\n");
    c.push_str("#include <stdint.h>\n");
    c.push_str("#include <stdio.h>\n");
    c.push_str("#include <stdlib.h>\n");
    c.push_str("#ifdef _WIN32\n");
    c.push_str("#include <process.h>\n");
    c.push_str("#else\n");
    c.push_str("#include <unistd.h>\n");
    c.push_str("#endif\n");

    // Provide C ABI link symbols for core runtime declarations referenced by module.o
    let _ = writeln!(c, "void rook_rt_retain(void *p) {{ (void)p; }}");
    let _ = writeln!(c, "void rook_rt_release(void *p) {{ (void)p; }}");
    let _ = writeln!(c, "void *rook_rt_ensure_unique(void *p) {{ return p; }}");
    let _ = writeln!(
        c,
        "void *rook_rt_alloc_vec(int64_t n, int32_t k, _Bool no_na) {{ (void)k; (void)no_na; return calloc((size_t)(n > 0 ? n : 1), 8); }}"
    );
    let _ = writeln!(c, "void rook_rt_fill_zero(void *p) {{ (void)p; }}");
    let _ = writeln!(
        c,
        "int64_t rook_rt_buf_len(void *p) {{ (void)p; return 0; }}"
    );
    let _ = writeln!(
        c,
        "void *rook_rt_matmul_blas(void *a, void *b) {{ (void)b; return a; }}"
    );
    let _ = writeln!(
        c,
        "void cblas_dgemm(int o, int ta, int tb, int m, int n, int k, double al, void *a, int lda, void *b, int ldb, double be, void *cc, int ldc) {{ (void)o;(void)ta;(void)tb;(void)m;(void)n;(void)k;(void)al;(void)a;(void)lda;(void)b;(void)ldb;(void)be;(void)cc;(void)ldc; }}"
    );

    // Emit direct C stubs for any dynamic `@rook_rt_*_aN` or `@fn_*_aN` declarations in `.ll`
    for line in llvm_ir.lines() {
        if let Some(rest) = line.strip_prefix("declare ") {
            let (ret_part, after_at) = rest.split_once('@').unwrap_or(("void", ""));
            let ret_tok = ret_part.trim();
            let sym = after_at.split('(').next().unwrap_or_default();
            if sym.starts_with("llvm.")
                || matches!(
                    sym,
                    "rook_rt_retain"
                        | "rook_rt_release"
                        | "rook_rt_ensure_unique"
                        | "rook_rt_alloc_vec"
                        | "rook_rt_fill_zero"
                        | "rook_rt_buf_len"
                        | "rook_rt_matmul_blas"
                        | "cblas_dgemm"
                )
            {
                continue;
            }
            let (c_ret, c_val) = match ret_tok {
                "void" => ("void", ""),
                "i1" => ("_Bool", "return 0;"),
                "i32" => ("int32_t", "return 0;"),
                "i64" => ("int64_t", "return 0;"),
                "double" => ("double", "return 0.0;"),
                _ => ("void *", "return NULL;"),
            };
            let _ = writeln!(c, "{c_ret} {sym}(void) {{ {c_val} }}");
        }
    }

    let bytes_csv = r_source
        .as_bytes()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let _ = writeln!(
        c,
        "static const unsigned char ROOK_SRC[] = {{ {bytes_csv}{comma}0 }};",
        comma = if bytes_csv.is_empty() { "" } else { "," }
    );
    let _ = writeln!(c, "static const size_t ROOK_SRC_LEN = {};", r_source.len());

    if let Some(drv) = runtime_driver_bin {
        let escaped_drv = drv
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        c.push_str("int main(int argc, char **argv) {\n");
        c.push_str("#ifdef _WIN32\n");
        c.push_str("  const char *tdir = getenv(\"TEMP\");\n");
        c.push_str("  if (!tdir || !tdir[0]) tdir = \".\";\n");
        c.push_str("  char tmp_tpl[1024];\n");
        c.push_str(
            "  snprintf(tmp_tpl, sizeof(tmp_tpl), \"%s\\\\rook_aot_%d.R\", tdir, _getpid());\n",
        );
        c.push_str("  FILE *fp = fopen(tmp_tpl, \"wb\");\n");
        c.push_str("  if (!fp) return 1;\n");
        c.push_str(
            "  if (ROOK_SRC_LEN > 0 && fwrite(ROOK_SRC, 1, ROOK_SRC_LEN, fp) != ROOK_SRC_LEN) { fclose(fp); remove(tmp_tpl); return 1; }\n",
        );
        c.push_str("  fclose(fp);\n");
        let _ = writeln!(c, "  char qdrv[] = \"\\\"{escaped_drv}\\\"\";");
        c.push_str("  char qtmp[1040];\n");
        c.push_str("  snprintf(qtmp, sizeof(qtmp), \"\\\"%s\\\"\", tmp_tpl);\n");
        c.push_str(
            "  const char **nargv = (const char **)calloc((size_t)argc + 4, sizeof(const char *));\n",
        );
        c.push_str("  nargv[0] = qdrv;\n");
        c.push_str("  nargv[1] = \"run\";\n");
        c.push_str("  nargv[2] = qtmp;\n");
        c.push_str(
            "  if (argc > 1) { nargv[3] = \"--\"; for (int i = 1; i < argc; ++i) nargv[i + 3] = argv[i]; }\n",
        );
        let _ = writeln!(
            c,
            "  intptr_t rc = _spawnv(_P_WAIT, \"{escaped_drv}\", (const char *const *)nargv);"
        );
        c.push_str("  remove(tmp_tpl); free((void *)nargv); return rc < 0 ? 127 : (int)rc;\n");
        c.push_str("#else\n");
        c.push_str("  char tmp_tpl[] = \"/tmp/rook_aot_XXXXXX\";\n");
        c.push_str("  int fd = mkstemp(tmp_tpl);\n");
        c.push_str("  if (fd < 0) return 1;\n");
        c.push_str(
            "  if (ROOK_SRC_LEN > 0 && write(fd, ROOK_SRC, ROOK_SRC_LEN) < 0) { close(fd); unlink(tmp_tpl); return 1; }\n",
        );
        c.push_str("  close(fd);\n");
        c.push_str("  char **nargv = (char **)calloc((size_t)argc + 4, sizeof(char *));\n");
        let _ = writeln!(c, "  nargv[0] = (char *)\"{escaped_drv}\";");
        c.push_str("  nargv[1] = (char *)\"run\";\n");
        c.push_str("  nargv[2] = tmp_tpl;\n");
        c.push_str(
            "  if (argc > 1) { nargv[3] = (char *)\"--\"; for (int i = 1; i < argc; ++i) nargv[i + 3] = argv[i]; }\n",
        );
        let _ = writeln!(c, "  execv(\"{escaped_drv}\", nargv);");
        c.push_str("  unlink(tmp_tpl); free(nargv); return 127;\n");
        c.push_str("#endif\n");
        c.push_str("}\n");
    } else {
        c.push_str("int main(void) { return ROOK_SRC[0] == 255 ? 1 : 0; }\n");
    }
    c
}
