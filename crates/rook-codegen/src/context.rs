// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Safe, strongly-typed MLIR/LLVM context, target configuration, and SSA builders (`rook-codegen::context`).
//!
//! Encapsulates dialect registration, optimization levels (`-O0`..`-O3`), host CPU vector width
//! configuration (`NEON` `vector<4xf64>` / `AVX2` `vector<8xi32>`), and zero-`unwrap` MLIR SSA builders
//! returning structured [`rook_error::RookError::Codegen`] errors.

use crate::target_spec::{
    BinaryObjectFormat, CallingConvAbi, CrtLinkage, SimdIsaTier, TargetArchFamily,
};
use core::fmt;
use rook_core::PointerWidth;
use rook_error::{RookError, RookResult};

/// Constructs a structured [`rook_error::RookError::Codegen`] diagnostic.
///
/// # Arguments
/// * `message` - Human-readable MLIR/LLVM backend error description.
///
/// # Returns
/// [`rook_error::RookError::Codegen`] carrying `message`.
#[must_use]
pub fn codegen_err(message: &str) -> RookError {
    RookError::Codegen {
        message: message.to_owned(),
    }
}

/// Backend optimization tier mirroring `clang` / `flang` `-O0`..`-O3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum OptLevel {
    /// Unoptimized fast compilation (`-O0`): skips loop tiling and SIMD vectorization.
    O0,
    /// Local canonicalization, CSE, and LICM without aggressive vectorization (`-O1`).
    O1,
    /// Standard production optimization including `linalg` fusion and SIMD vectorization (`-O2`).
    #[default]
    O2,
    /// Aggressive optimization including loop tiling, FMA fusion, SIMD vectorization, and BLAS lowering (`-O3`).
    O3,
}

impl OptLevel {
    /// Parses an [`OptLevel`] from a CLI flag (`"-O0"`, `"-O1"`, `"-O2"`, `"-O3"`, or `"0"`..`"3"`).
    ///
    /// # Arguments
    /// * `flag` - CLI optimization flag text.
    ///
    /// # Returns
    /// Parsed [`OptLevel`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if `flag` is not a recognized optimization level.
    pub fn from_cli_flag(flag: &str) -> RookResult<Self> {
        match flag {
            "-O0" | "O0" | "0" => Ok(Self::O0),
            "-O1" | "O1" | "1" => Ok(Self::O1),
            "-O2" | "O2" | "2" => Ok(Self::O2),
            "-O3" | "O3" | "3" => Ok(Self::O3),
            _ => Err(codegen_err(&format!(
                "invalid optimization level '{flag}': expected -O0, -O1, -O2, or -O3"
            ))),
        }
    }

    /// Returns the canonical `-O<n>` CLI flag for `clang` / `opt` / `llc`.
    ///
    /// # Returns
    /// Static CLI flag string (`"-O0"`..`"-O3"`).
    #[must_use]
    pub const fn as_clang_flag(self) -> &'static str {
        match self {
            Self::O0 => "-O0",
            Self::O1 => "-O1",
            Self::O2 => "-O2",
            Self::O3 => "-O3",
        }
    }

    /// Returns `true` when SIMD vectorization (`vector<4xf64>` / `vector<8xi32>`) is enabled.
    ///
    /// # Returns
    /// `true` for [`Self::O2`] and [`Self::O3`].
    #[must_use]
    pub const fn enables_vectorization(self) -> bool {
        matches!(self, Self::O2 | Self::O3)
    }

    /// Returns `true` when aggressive loop tiling is enabled.
    ///
    /// # Returns
    /// `true` for [`Self::O3`].
    #[must_use]
    pub const fn enables_tiling(self) -> bool {
        matches!(self, Self::O3)
    }
}

impl fmt::Display for OptLevel {
    /// Formats the optimization flag (`-O0`..`-O3`).
    ///
    /// # Arguments
    /// * `f` - Formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_clang_flag())
    }
}

/// Upstream MLIR dialect identifier registered in [`CodegenContext`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MlirDialect {
    /// `func` dialect (`func.func`, `func.call`, `func.return`).
    Func,
    /// `arith` dialect (`arith.constant`, `arith.addf`, `arith.addi`, `arith.cmpi`, ...).
    Arith,
    /// `math` dialect (`math.sqrt`, `math.log`, `math.exp`, `math.fma`, ...).
    Math,
    /// `scf` structured control flow dialect (`scf.if`, `scf.for`, `scf.while`, `scf.yield`).
    Scf,
    /// `memref` buffer dialect (`memref.alloc`, `memref.load`, `memref.store`, `memref.dim`).
    MemRef,
    /// `linalg` structured tensor/buffer dialect (`linalg.fill`, `linalg.generic`, `linalg.matmul`).
    Linalg,
    /// `vector` SIMD dialect (`vector.load`, `vector.store`, `vector.fma`, `vector.reduction`).
    Vector,
    /// `llvm` low-level IR dialect (`llvm.call`, `llvm.mlir.undef`, `llvm.return`).
    Llvm,
}

impl MlirDialect {
    /// Canonical upstream MLIR dialect namespace string.
    ///
    /// # Returns
    /// Dialect prefix (`"func"`, `"linalg"`, `"vector"`, etc.).
    #[must_use]
    pub const fn namespace(self) -> &'static str {
        match self {
            Self::Func => "func",
            Self::Arith => "arith",
            Self::Math => "math",
            Self::Scf => "scf",
            Self::MemRef => "memref",
            Self::Linalg => "linalg",
            Self::Vector => "vector",
            Self::Llvm => "llvm",
        }
    }

    /// Complete set of upstream dialects registered by `rook-codegen`.
    pub const ALL: [Self; 8] = [
        Self::Func,
        Self::Arith,
        Self::Math,
        Self::Scf,
        Self::MemRef,
        Self::Linalg,
        Self::Vector,
        Self::Llvm,
    ];
}

/// Strongly-typed host CPU architecture family for [`TargetConfig`] selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostArch {
    /// 64-bit ARM (`aarch64` / `arm64`).
    Aarch64,
    /// 64-bit x86 (`x86_64`).
    X86_64,
    /// 32-bit WebAssembly (`wasm32`).
    Wasm32,
    /// 64-bit `Memory64` WebAssembly (`wasm64`).
    Wasm64,
}

impl HostArch {
    /// Classifies a Rust `std::env::consts::ARCH` identifier with zero `#[cfg]` branches.
    ///
    /// # Arguments
    /// * `arch` - Architecture string (e.g., `"aarch64"`, `"arm64"`, `"x86_64"`, `"wasm32"`, or `"wasm64"`).
    ///
    /// # Returns
    /// Matching [`HostArch`].
    #[must_use]
    pub const fn from_env_arch(arch: &str) -> Self {
        if arch.eq_ignore_ascii_case("wasm64") {
            Self::Wasm64
        } else if arch.eq_ignore_ascii_case("wasm32") {
            Self::Wasm32
        } else if arch.eq_ignore_ascii_case("aarch64") || arch.eq_ignore_ascii_case("arm64") {
            Self::Aarch64
        } else {
            Self::X86_64
        }
    }
}

/// Strongly-typed host operating system binary format family for [`TargetConfig`] selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostOs {
    /// Apple macOS / Darwin Mach-O (`"macos"` / `"darwin"`).
    MacOs,
    /// Microsoft Windows PE/COFF (`"windows"`).
    Windows,
    /// Linux, BSD, or POSIX ELF (`"linux"`, `"freebsd"`, etc.).
    LinuxOrBsd,
    /// WebAssembly System Interface (`"wasi"`, `"wasip1"`, `"wasip2"`).
    Wasi,
    /// Freestanding / browser WebAssembly guest (`"unknown"` / `"none"`).
    UnknownFreestanding,
}

impl HostOs {
    /// Classifies a Rust `std::env::consts::OS` identifier with zero `#[cfg]` branches.
    ///
    /// # Arguments
    /// * `os` - Operating system string (e.g., `"macos"`, `"windows"`, `"linux"`, `"wasi"`, or `"unknown"`).
    ///
    /// # Returns
    /// Matching [`HostOs`].
    #[must_use]
    pub const fn from_env_os(os: &str) -> Self {
        if os.eq_ignore_ascii_case("macos") || os.eq_ignore_ascii_case("darwin") {
            Self::MacOs
        } else if os.eq_ignore_ascii_case("windows") {
            Self::Windows
        } else if os.eq_ignore_ascii_case("wasi")
            || os.eq_ignore_ascii_case("wasip1")
            || os.eq_ignore_ascii_case("wasip2")
        {
            Self::Wasi
        } else if os.eq_ignore_ascii_case("unknown") || os.eq_ignore_ascii_case("none") {
            Self::UnknownFreestanding
        } else {
            Self::LinuxOrBsd
        }
    }
}

/// Target triple, CPU microarchitecture, pointer width, MSVC CRT linkage, and SIMD lane configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetConfig {
    /// LLVM target triple (e.g., `"arm64-apple-macosx14.0.0"`, `"x86_64-unknown-linux-gnu"`, or `"wasm32-wasip1"`).
    pub triple: String,
    /// LLVM target CPU name (e.g., `"apple-m1"`, `"x86-64-v3"`, `"generic"`, or `"bleeding-edge"`).
    pub cpu: String,
    /// LLVM target feature string (e.g., `"+neon,+fp-armv8"`, `"+avx2,+fma"`, or `"+simd128,..."`).
    pub features: String,
    /// LLVM target datalayout string.
    pub data_layout: String,
    /// Preferred SIMD lane count for `f64` elemental kernels (`4` on native, `2` on `WASM` `SIMD128`).
    pub f64_simd_lanes: u32,
    /// Preferred SIMD lane count for `i32` elemental kernels (`8` on native, `4` on `WASM` `SIMD128`).
    pub i32_simd_lanes: u32,
    /// Windows MSVC C runtime linkage mode (`/MD` dynamic vs `/MT` static; ignored on Unix/WASM).
    pub crt_linkage: CrtLinkage,
    /// Target linear-memory / virtual-address pointer width (`Bits32` on `wasm32`, `Bits64` on 64-bit targets).
    pub pointer_width: PointerWidth,
}

impl TargetConfig {
    /// Constructs a [`TargetConfig`] tuned for Apple Silicon (`arm64-apple-macosx` + `NEON`).
    ///
    /// # Returns
    /// Apple Silicon [`TargetConfig`].
    #[must_use]
    pub fn apple_silicon() -> Self {
        Self {
            triple: "arm64-apple-macosx14.0.0".to_owned(),
            cpu: "apple-m1".to_owned(),
            features: "+neon,+fp-armv8".to_owned(),
            data_layout: "e-m:o-i64:64-i128:128-n32:64-S128".to_owned(),
            f64_simd_lanes: 4,
            i32_simd_lanes: 8,
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits64,
        }
    }

    /// Constructs a [`TargetConfig`] tuned for `x86_64` macOS Mach-O (`x86_64-apple-macosx` + `AVX2`/`FMA`).
    ///
    /// # Returns
    /// `x86_64` macOS [`TargetConfig`].
    #[must_use]
    pub fn x86_64_macos() -> Self {
        Self {
            triple: "x86_64-apple-macosx14.0.0".to_owned(),
            cpu: "x86-64-v3".to_owned(),
            features: "+avx2,+fma".to_owned(),
            data_layout:
                "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
                    .to_owned(),
            f64_simd_lanes: 4,
            i32_simd_lanes: 8,
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits64,
        }
    }

    /// Constructs a [`TargetConfig`] tuned for `x86_64` `AVX2` + `FMA` Linux/ELF targets.
    ///
    /// # Returns
    /// `x86_64` `AVX2` [`TargetConfig`].
    #[must_use]
    pub fn x86_64_avx2() -> Self {
        Self {
            triple: "x86_64-unknown-linux-gnu".to_owned(),
            cpu: "x86-64-v3".to_owned(),
            features: "+avx2,+fma".to_owned(),
            data_layout:
                "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
                    .to_owned(),
            f64_simd_lanes: 4,
            i32_simd_lanes: 8,
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits64,
        }
    }

    /// Constructs a [`TargetConfig`] tuned for `aarch64` Linux/ELF targets (`aarch64-unknown-linux-gnu` + `NEON`).
    ///
    /// # Returns
    /// `aarch64` Linux [`TargetConfig`].
    #[must_use]
    pub fn aarch64_linux() -> Self {
        Self {
            triple: "aarch64-unknown-linux-gnu".to_owned(),
            cpu: "generic".to_owned(),
            features: "+neon,+fp-armv8".to_owned(),
            data_layout: "e-m:e-i8:8:32-i16:16:32-i64:64-i128:128-n32:64-S128".to_owned(),
            f64_simd_lanes: 4,
            i32_simd_lanes: 8,
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits64,
        }
    }

    /// Constructs a [`TargetConfig`] tuned for `x86_64` Windows MSVC PE/COFF targets (`x86_64-pc-windows-msvc`).
    ///
    /// # Returns
    /// `x86_64` Windows MSVC [`TargetConfig`].
    #[must_use]
    pub fn x86_64_windows_msvc() -> Self {
        Self {
            triple: "x86_64-pc-windows-msvc".to_owned(),
            cpu: "x86-64-v3".to_owned(),
            features: "+avx2,+fma".to_owned(),
            data_layout:
                "e-m:w-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
                    .to_owned(),
            f64_simd_lanes: 4,
            i32_simd_lanes: 8,
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits64,
        }
    }

    /// Constructs a [`TargetConfig`] tuned for `aarch64` Windows MSVC PE/COFF targets (`aarch64-pc-windows-msvc`).
    ///
    /// # Returns
    /// `aarch64` Windows MSVC [`TargetConfig`].
    #[must_use]
    pub fn aarch64_windows_msvc() -> Self {
        Self {
            triple: "aarch64-pc-windows-msvc".to_owned(),
            cpu: "generic".to_owned(),
            features: "+neon,+fp-armv8".to_owned(),
            data_layout: "e-m:w-p:64:64-i32:32-i64:64-i128:128-n32:64-S128".to_owned(),
            f64_simd_lanes: 4,
            i32_simd_lanes: 8,
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits64,
        }
    }

    /// Constructs a [`TargetConfig`] tuned for `ARM64EC` Windows MSVC PE/COFF targets (`arm64ec-pc-windows-msvc`).
    ///
    /// # Returns
    /// `arm64ec` Windows MSVC [`TargetConfig`].
    #[must_use]
    pub fn arm64ec_windows_msvc() -> Self {
        Self {
            triple: "arm64ec-pc-windows-msvc".to_owned(),
            cpu: "generic".to_owned(),
            features: "+neon,+fp-armv8".to_owned(),
            data_layout:
                "e-m:w-p270:32:32-p271:32:32-p272:64:64-p:64:64-i32:32-i64:64-i128:128-n32:64-S128"
                    .to_owned(),
            f64_simd_lanes: 4,
            i32_simd_lanes: 8,
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits64,
        }
    }

    /// Constructs a [`TargetConfig`] tuned for freestanding / browser `wasm32-unknown-unknown` (`SIMD128`).
    ///
    /// # Returns
    /// Freestanding 32-bit WebAssembly [`TargetConfig`].
    #[must_use]
    pub fn wasm32_unknown_unknown() -> Self {
        let tier = SimdIsaTier::WasmSimd128;
        Self {
            triple: "wasm32-unknown-unknown".to_owned(),
            cpu: tier.default_llvm_cpu().to_owned(),
            features: tier.llvm_features().to_owned(),
            data_layout:
                "e-m:e-p:32:32-p10:8:8-p20:8:8-i64:64-i128:128-f128:64-n32:64-S128-ni:1:10:20"
                    .to_owned(),
            f64_simd_lanes: tier.f64_simd_lanes(),
            i32_simd_lanes: tier.i32_simd_lanes(),
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits32,
        }
    }

    /// Constructs a [`TargetConfig`] tuned for `WASI` Preview 1 (`wasm32-wasip1` + `SIMD128`).
    ///
    /// # Returns
    /// `wasm32-wasip1` [`TargetConfig`].
    #[must_use]
    pub fn wasm32_wasip1() -> Self {
        let mut cfg = Self::wasm32_unknown_unknown();
        "wasm32-wasip1".clone_into(&mut cfg.triple);
        cfg
    }

    /// Constructs a [`TargetConfig`] tuned for `WASI` Preview 2 Component Model (`wasm32-wasip2` + `SIMD128`).
    ///
    /// # Returns
    /// `wasm32-wasip2` [`TargetConfig`].
    #[must_use]
    pub fn wasm32_wasip2() -> Self {
        let mut cfg = Self::wasm32_unknown_unknown();
        "wasm32-wasip2".clone_into(&mut cfg.triple);
        cfg
    }

    /// Constructs a [`TargetConfig`] tuned for 64-bit `Memory64` WebAssembly (`wasm64-unknown-unknown` + `SIMD128`).
    ///
    /// # Returns
    /// `wasm64-unknown-unknown` [`TargetConfig`].
    #[must_use]
    pub fn wasm64_unknown_unknown() -> Self {
        let tier = SimdIsaTier::WasmSimd128;
        Self {
            triple: "wasm64-unknown-unknown".to_owned(),
            cpu: tier.default_llvm_cpu().to_owned(),
            features: tier.llvm_features().to_owned(),
            data_layout:
                "e-m:e-p:64:64-p10:8:8-p20:8:8-i64:64-i128:128-f128:64-n32:64-S128-ni:1:10:20"
                    .to_owned(),
            f64_simd_lanes: tier.f64_simd_lanes(),
            i32_simd_lanes: tier.i32_simd_lanes(),
            crt_linkage: CrtLinkage::DynamicMd,
            pointer_width: PointerWidth::Bits64,
        }
    }

    /// Returns `true` when `self.triple` targets WebAssembly (`wasm32-*` or `wasm64-*`).
    ///
    /// # Returns
    /// `true` when [`Self::object_format`] is [`BinaryObjectFormat::Wasm`].
    #[must_use]
    pub fn is_wasm(&self) -> bool {
        self.object_format() == BinaryObjectFormat::Wasm
    }

    /// Returns the [`BinaryObjectFormat`] (`MachO`, `Elf`, `PeCoff`, or `Wasm`) for `self.triple`.
    ///
    /// # Returns
    /// Target [`BinaryObjectFormat`].
    #[must_use]
    pub fn object_format(&self) -> BinaryObjectFormat {
        BinaryObjectFormat::from_target_triple(&self.triple)
    }

    /// Returns the C-ABI [`CallingConvAbi`] (`SysVAmd64`, `Win64Msvc`, `Aapcs64`, or `WasmBasicCAbi`) for `self.triple`.
    ///
    /// # Returns
    /// Target [`CallingConvAbi`].
    #[must_use]
    pub fn calling_conv_abi(&self) -> CallingConvAbi {
        CallingConvAbi::from_target_triple(&self.triple)
    }

    /// Resolves a [`TargetConfig`] from optional CLI `--target`, `--target-cpu`, and `--msvc-crt` overrides.
    ///
    /// # Arguments
    /// * `triple_override` - Optional canonical LLVM/Rust target triple (`None` selects [`Self::host`]).
    /// * `cpu_override` - Optional CPU microarchitecture tier (`"x86-64-v2"`, `"x86-64-v3"`, `"x86-64-v4"`, `"native"`, `"generic"`, `"apple-m1"`, `"oryon-1"`, `"mvp"`, `"simd128"`, `"relaxed-simd"`, `"threads-simd128"`).
    /// * `crt_linkage` - Windows MSVC CRT linkage policy.
    ///
    /// # Returns
    /// Validated [`TargetConfig`].
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) on unrecognized `triple_override` or `cpu_override`.
    pub fn from_cli_overrides(
        triple_override: Option<&str>,
        cpu_override: Option<&str>,
        crt_linkage: CrtLinkage,
    ) -> RookResult<Self> {
        let mut base = match triple_override {
            None => Self::host(),
            Some(raw) => match raw {
                "x86_64-pc-windows-msvc" => Self::x86_64_windows_msvc(),
                "aarch64-pc-windows-msvc" => Self::aarch64_windows_msvc(),
                "arm64ec-pc-windows-msvc" => Self::arm64ec_windows_msvc(),
                "x86_64-unknown-linux-gnu" => Self::x86_64_avx2(),
                "aarch64-unknown-linux-gnu" => Self::aarch64_linux(),
                "aarch64-apple-darwin" | "arm64-apple-macosx14.0.0" => Self::apple_silicon(),
                "x86_64-apple-darwin" | "x86_64-apple-macosx14.0.0" => Self::x86_64_macos(),
                "wasm32-unknown-unknown" => Self::wasm32_unknown_unknown(),
                "wasm32-wasip1" | "wasm32-wasi" => Self::wasm32_wasip1(),
                "wasm32-wasip2" => Self::wasm32_wasip2(),
                "wasm64-unknown-unknown" => Self::wasm64_unknown_unknown(),
                _ => {
                    return Err(RookError::UnsupportedTargetSpec {
                        flag: "--target",
                        value: raw.to_owned(),
                        supported: "x86_64-pc-windows-msvc, aarch64-pc-windows-msvc, arm64ec-pc-windows-msvc, x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, aarch64-apple-darwin, x86_64-apple-darwin, wasm32-unknown-unknown, wasm32-wasip1, wasm32-wasip2, wasm64-unknown-unknown",
                    });
                }
            },
        };
        base.crt_linkage = crt_linkage;
        if let Some(cpu_str) = cpu_override {
            let arch = TargetArchFamily::from_target_triple(&base.triple);
            let (tier, resolved_cpu) = SimdIsaTier::from_arch_and_cpu(arch, cpu_str)?;
            resolved_cpu.clone_into(&mut base.cpu);
            tier.llvm_features().clone_into(&mut base.features);
            base.f64_simd_lanes = tier.f64_simd_lanes();
            base.i32_simd_lanes = tier.i32_simd_lanes();
        }
        Ok(base)
    }

    /// Selects the canonical [`TargetConfig`] for `(arch, os)` with zero `#[cfg]` branches.
    ///
    /// # Arguments
    /// * `arch` - Strongly-typed [`HostArch`].
    /// * `os` - Strongly-typed [`HostOs`].
    ///
    /// # Returns
    /// Platform-matched [`TargetConfig`] whose LLVM triple aligns with [`crate::aot::LinkerStripPolicy`].
    #[must_use]
    pub fn for_host_platform(arch: HostArch, os: HostOs) -> Self {
        match (arch, os) {
            (HostArch::Wasm32, HostOs::Wasi) => Self::wasm32_wasip1(),
            (
                HostArch::Wasm32,
                HostOs::MacOs | HostOs::Windows | HostOs::LinuxOrBsd | HostOs::UnknownFreestanding,
            ) => Self::wasm32_unknown_unknown(),
            (
                HostArch::Wasm64,
                HostOs::MacOs
                | HostOs::Windows
                | HostOs::LinuxOrBsd
                | HostOs::Wasi
                | HostOs::UnknownFreestanding,
            ) => Self::wasm64_unknown_unknown(),
            (HostArch::Aarch64, HostOs::MacOs) => Self::apple_silicon(),
            (HostArch::X86_64, HostOs::MacOs) => Self::x86_64_macos(),
            (HostArch::Aarch64, HostOs::Windows) => Self::aarch64_windows_msvc(),
            (HostArch::X86_64, HostOs::Windows) => Self::x86_64_windows_msvc(),
            (
                HostArch::Aarch64,
                HostOs::LinuxOrBsd | HostOs::Wasi | HostOs::UnknownFreestanding,
            ) => Self::aarch64_linux(),
            (HostArch::X86_64, HostOs::LinuxOrBsd | HostOs::Wasi | HostOs::UnknownFreestanding) => {
                Self::x86_64_avx2()
            }
        }
    }

    /// Detects the active host [`TargetConfig`] from `std::env::consts::{ARCH, OS}`.
    ///
    /// # Returns
    /// Host-matched [`TargetConfig`].
    #[must_use]
    pub fn host() -> Self {
        Self::for_host_platform(
            HostArch::from_env_arch(std::env::consts::ARCH),
            HostOs::from_env_os(std::env::consts::OS),
        )
    }
}

impl Default for TargetConfig {
    /// Returns [`Self::host`].
    ///
    /// # Returns
    /// Host [`TargetConfig`].
    fn default() -> Self {
        Self::host()
    }
}

/// Safe, strongly-typed MLIR/LLVM compilation context (`melior`-style dialect & target registry).
#[derive(Debug, Clone)]
pub struct CodegenContext {
    /// Registered MLIR dialects available for lowering and verification.
    dialects: Vec<MlirDialect>,
    /// Target triple, CPU, and SIMD configuration.
    pub target: TargetConfig,
    /// Optimization pipeline tier (`-O0`..`-O3`).
    pub opt_level: OptLevel,
}

impl CodegenContext {
    /// Initializes a new [`CodegenContext`] with all 8 upstream dialects registered.
    ///
    /// # Arguments
    /// * `target` - Target architecture configuration.
    /// * `opt_level` - Optimization tier.
    ///
    /// # Returns
    /// Initialized [`CodegenContext`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if `target.f64_simd_lanes == 0` or `target.i32_simd_lanes == 0`
    /// or `target.triple` is empty.
    pub fn new(target: TargetConfig, opt_level: OptLevel) -> RookResult<Self> {
        if target.triple.trim().is_empty() {
            return Err(codegen_err("target triple must not be empty"));
        }
        if target.f64_simd_lanes == 0 || target.i32_simd_lanes == 0 {
            return Err(codegen_err("SIMD lane counts must be non-zero"));
        }
        Ok(Self {
            dialects: MlirDialect::ALL.to_vec(),
            target,
            opt_level,
        })
    }

    /// Initializes a [`CodegenContext`] for [`TargetConfig::host`] with all 8 upstream dialects registered.
    ///
    /// # Arguments
    /// * `opt_level` - Optimization tier (`-O0`..`-O3`).
    ///
    /// # Returns
    /// Host-configured [`CodegenContext`].
    #[must_use]
    pub fn host(opt_level: OptLevel) -> Self {
        Self::from_validated_target(TargetConfig::host(), opt_level)
    }

    /// Initializes a [`CodegenContext`] from a pre-validated [`TargetConfig`] (such as [`TargetConfig::from_cli_overrides`]).
    ///
    /// # Arguments
    /// * `target` - Pre-validated [`TargetConfig`].
    /// * `opt_level` - Optimization tier (`-O0`..`-O3`).
    ///
    /// # Returns
    /// Initialized [`CodegenContext`] with all 8 upstream dialects registered.
    #[must_use]
    pub fn from_validated_target(target: TargetConfig, opt_level: OptLevel) -> Self {
        Self {
            dialects: MlirDialect::ALL.to_vec(),
            target,
            opt_level,
        }
    }

    /// Initializes a [`CodegenContext`] with minimal custom dialects (for dialect-check verification).
    ///
    /// # Arguments
    /// * `dialects` - Explicitly registered [`MlirDialect`] list.
    /// * `target` - Target configuration.
    /// * `opt_level` - Optimization tier.
    ///
    /// # Returns
    /// Initialized [`CodegenContext`].
    ///
    /// # Errors
    /// Propagates [`Self::new`] target validation errors.
    pub fn with_dialects(
        dialects: Vec<MlirDialect>,
        target: TargetConfig,
        opt_level: OptLevel,
    ) -> RookResult<Self> {
        let mut ctx = Self::new(target, opt_level)?;
        ctx.dialects = dialects;
        Ok(ctx)
    }

    /// Checks that `dialect` is registered in this context.
    ///
    /// # Arguments
    /// * `dialect` - Required [`MlirDialect`].
    ///
    /// # Returns
    /// `Ok(())` when registered.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if `dialect` was not loaded into this context.
    pub fn require_dialect(&self, dialect: MlirDialect) -> RookResult<()> {
        if self.dialects.contains(&dialect) {
            Ok(())
        } else {
            Err(codegen_err(&format!(
                "MLIR dialect '{}' is not registered in CodegenContext",
                dialect.namespace()
            )))
        }
    }

    /// Returns whether the `llvm-backend` Cargo feature is enabled in this build.
    ///
    /// # Returns
    /// `true` when compiled with `--features llvm-backend`.
    #[must_use]
    pub const fn llvm_backend_enabled() -> bool {
        cfg!(feature = "llvm-backend")
    }
}
