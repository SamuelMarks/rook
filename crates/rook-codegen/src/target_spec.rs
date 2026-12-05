// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed target container, ABI, CRT, and SIMD specifications (`rook-codegen::target_spec`).
//!
//! Models Mach-O, ELF, and Windows PE/COFF object conventions, System V AMD64 vs. Microsoft x64
//! (`Win64Msvc`) vs. `AAPCS64` aggregate-passing rules, `/MD` vs. `/MT` MSVC CRT linkage, and
//! `x86-64-v2` / `x86-64-v3` (`AVX2`) / `x86-64-v4` (`AVX512`) / `ARM64` `NEON` SIMD tiers.

use rook_error::{RookError, RookResult};

/// Native binary container format derived from an LLVM target triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryObjectFormat {
    /// Apple macOS / Darwin `Mach-O` container (`*-apple-*`).
    MachO,
    /// Linux, BSD, and SVR4 `ELF` container (`*-linux-*`, `*-freebsd*`).
    Elf,
    /// Microsoft Windows `PE`/`COFF` container (`*-windows-*`).
    PeCoff,
}

impl BinaryObjectFormat {
    /// Classifies an LLVM target `triple` into its [`BinaryObjectFormat`] with zero `#[cfg]` branches.
    ///
    /// # Arguments
    /// * `triple` - LLVM target triple string.
    ///
    /// # Returns
    /// Matching [`BinaryObjectFormat`].
    #[must_use]
    pub fn from_target_triple(triple: &str) -> Self {
        let lower = triple.to_ascii_lowercase();
        if lower.contains("apple") || lower.contains("darwin") {
            Self::MachO
        } else if lower.contains("windows") {
            Self::PeCoff
        } else {
            Self::Elf
        }
    }

    /// Canonical relocatable object file extension (`"obj"` on `PE`/`COFF`, `"o"` on Unix).
    ///
    /// # Returns
    /// Object extension without leading dot.
    #[must_use]
    pub const fn object_ext(self) -> &'static str {
        match self {
            Self::MachO | Self::Elf => "o",
            Self::PeCoff => "obj",
        }
    }

    /// Canonical assembly text extension (`"asm"` on `PE`/`COFF`, `"s"` on Unix).
    ///
    /// # Returns
    /// Assembly extension without leading dot.
    #[must_use]
    pub const fn asm_ext(self) -> &'static str {
        match self {
            Self::MachO | Self::Elf => "s",
            Self::PeCoff => "asm",
        }
    }

    /// Canonical executable filename suffix (`".exe"` on `PE`/`COFF`, `""` on Unix).
    ///
    /// # Returns
    /// Static executable suffix string.
    #[must_use]
    pub const fn exe_suffix(self) -> &'static str {
        match self {
            Self::MachO | Self::Elf => "",
            Self::PeCoff => ".exe",
        }
    }

    /// Canonical dynamic shared-library filename for `rook-driver`.
    ///
    /// # Returns
    /// `"librook_driver.dylib"`, `"librook_driver.so"`, or `"rook_driver.dll"`.
    #[must_use]
    pub const fn driver_shared_lib_filename(self) -> &'static str {
        match self {
            Self::MachO => "librook_driver.dylib",
            Self::Elf => "librook_driver.so",
            Self::PeCoff => "rook_driver.dll",
        }
    }
}

/// Hardware C-ABI calling convention for `extern "C"` aggregate parameters and returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallingConvAbi {
    /// System V AMD64 (`x86_64` Unix): 16-byte structs in `RDI`+`RSI` / `RAX`+`RDX`.
    SysVAmd64,
    /// Microsoft x64 (`x86_64-pc-windows-msvc`): `> 8`-byte structs use indirect `ptr` and `sret` (`RCX`).
    Win64Msvc,
    /// ARM 64-bit `AAPCS64` (`aarch64` Unix & Windows): 16-byte structs in `X0`+`X1`.
    Aapcs64,
}

impl CallingConvAbi {
    /// Selects the [`CallingConvAbi`] matching an LLVM target `triple`.
    ///
    /// # Arguments
    /// * `triple` - LLVM target triple string.
    ///
    /// # Returns
    /// Matching [`CallingConvAbi`].
    #[must_use]
    pub fn from_target_triple(triple: &str) -> Self {
        let lower = triple.to_ascii_lowercase();
        if lower.contains("aarch64") || (lower.contains("arm64") && !lower.contains("arm64ec")) {
            Self::Aapcs64
        } else if lower.contains("windows") {
            Self::Win64Msvc
        } else {
            Self::SysVAmd64
        }
    }

    /// Returns `true` when 16-byte `#[repr(C)]` aggregates (`Sexp`, `F64KernelResult`) must be
    /// passed by hidden pointer and returned via `sret` (`Win64Msvc`).
    ///
    /// # Returns
    /// `true` for [`Self::Win64Msvc`], `false` for [`Self::SysVAmd64`] and [`Self::Aapcs64`].
    #[must_use]
    pub const fn passes_16byte_struct_indirectly(self) -> bool {
        matches!(self, Self::Win64Msvc)
    }
}

/// Windows MSVC target architecture family used for Visual Studio `VC\Tools\MSVC` and Windows SDK
/// subdirectory resolution (`x64` vs. `arm64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MsvcArch {
    /// 64-bit x86 (`x86_64-pc-windows-msvc`).
    X64,
    /// Native 64-bit ARM (`aarch64-pc-windows-msvc`).
    Arm64,
    /// Emulation-compatible 64-bit ARM (`arm64ec-pc-windows-msvc`).
    Arm64Ec,
}

impl MsvcArch {
    /// Classifies a Windows LLVM target `triple` into its [`MsvcArch`].
    ///
    /// # Arguments
    /// * `triple` - LLVM target triple string.
    ///
    /// # Returns
    /// Matching [`MsvcArch`].
    #[must_use]
    pub fn from_target_triple(triple: &str) -> Self {
        let lower = triple.to_ascii_lowercase();
        if lower.contains("arm64ec") {
            Self::Arm64Ec
        } else if lower.contains("aarch64") || lower.contains("arm64") {
            Self::Arm64
        } else {
            Self::X64
        }
    }

    /// Subdirectory name inside `VC\Tools\MSVC\<ver>\lib\` and `Windows Kits\10\Lib\<ver>\um\`.
    ///
    /// # Returns
    /// `"x64"` or `"arm64"`.
    #[must_use]
    pub const fn sdk_lib_subdir(self) -> &'static str {
        match self {
            Self::X64 => "x64",
            Self::Arm64 | Self::Arm64Ec => "arm64",
        }
    }

    /// Canonical LLVM target triple for this [`MsvcArch`].
    ///
    /// # Returns
    /// Canonical `*-pc-windows-msvc` triple string.
    #[must_use]
    pub const fn canonical_triple(self) -> &'static str {
        match self {
            Self::X64 => "x86_64-pc-windows-msvc",
            Self::Arm64 => "aarch64-pc-windows-msvc",
            Self::Arm64Ec => "arm64ec-pc-windows-msvc",
        }
    }
}

/// MSVC C runtime (`UCRT` / `VCRuntime`) linkage policy for Windows `PE`/`COFF` builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CrtLinkage {
    /// Dynamic multithreaded `UCRT` (`/MD`: links `msvcrt.lib`, `vcruntime.lib`, `ucrt.lib`).
    #[default]
    DynamicMd,
    /// Static multithreaded `CRT` (`/MT`: links `libcmt.lib`, `libvcruntime.lib`, `libucrt.lib`
    /// for zero-redistributable single-file `.exe` deployment).
    StaticMt,
}

impl CrtLinkage {
    /// Parses a CLI `--msvc-crt <mode>` token (`"md"`, `"dynamic"`, `"mt"`, `"static"`).
    ///
    /// # Arguments
    /// * `raw` - User-supplied CRT linkage mode string.
    ///
    /// # Returns
    /// Validated [`CrtLinkage`].
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) when `raw` is not recognized.
    pub fn from_cli_str(raw: &str) -> RookResult<Self> {
        if raw.eq_ignore_ascii_case("md") || raw.eq_ignore_ascii_case("dynamic") {
            Ok(Self::DynamicMd)
        } else if raw.eq_ignore_ascii_case("mt") || raw.eq_ignore_ascii_case("static") {
            Ok(Self::StaticMt)
        } else {
            Err(RookError::UnsupportedTargetSpec {
                flag: "--msvc-crt",
                value: raw.to_owned(),
                supported: "md, dynamic, mt, static",
            })
        }
    }

    /// Returns the `cl.exe` / `clang-cl.exe` runtime flag (`"/MD"` or `"/MT"`).
    ///
    /// # Returns
    /// Static MSVC CRT compiler flag.
    #[must_use]
    pub const fn as_cl_flag(self) -> &'static str {
        match self {
            Self::DynamicMd => "/MD",
            Self::StaticMt => "/MT",
        }
    }

    /// Returns the primary MSVC default-library stem (`"msvcrt"` vs `"libcmt"`).
    ///
    /// # Returns
    /// Static library name passed to `--dependent-lib=` or `link.exe`.
    #[must_use]
    pub const fn default_crt_lib(self) -> &'static str {
        match self {
            Self::DynamicMd => "msvcrt",
            Self::StaticMt => "libcmt",
        }
    }
}

/// Hardware SIMD instruction-set tier governing LLVM vector lane widths and target features.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimdIsaTier {
    /// `x86-64-v2` (`SSE4.2` + `POPCNT`, 128-bit XMM: `2 x f64`, `4 x i32` — Windows 11 x64 baseline).
    X86_64V2,
    /// `x86-64-v3` (`AVX2` + `FMA` + `BMI2`, 256-bit YMM: `4 x f64`, `8 x i32`).
    X86_64V3,
    /// `x86-64-v4` (`AVX-512F/DQ/BW/VL` + `FMA`, 512-bit ZMM: `8 x f64`, `16 x i32`).
    X86_64V4,
    /// `AArch64` `NEON` + `FP-ARMv8` (`4 x f64` unrolled 2x128-bit, `8 x i32` unrolled 2x128-bit).
    Arm64Neon,
}

impl SimdIsaTier {
    /// Default LLVM `-mcpu` / `target-cpu` identifier for this [`SimdIsaTier`].
    ///
    /// # Returns
    /// Static LLVM CPU string.
    #[must_use]
    pub const fn default_llvm_cpu(self) -> &'static str {
        match self {
            Self::X86_64V2 => "x86-64-v2",
            Self::X86_64V3 => "x86-64-v3",
            Self::X86_64V4 => "x86-64-v4",
            Self::Arm64Neon => "generic",
        }
    }

    /// LLVM `target-features` string for this [`SimdIsaTier`].
    ///
    /// # Returns
    /// Static comma-delimited LLVM feature string.
    #[must_use]
    pub const fn llvm_features(self) -> &'static str {
        match self {
            Self::X86_64V2 => "+sse4.2,+popcnt,+cx16",
            Self::X86_64V3 => "+avx2,+fma,+bmi,+bmi2,+lzcnt,+movbe,+f16c",
            Self::X86_64V4 => "+avx512f,+avx512dq,+avx512bw,+avx512vl,+fma",
            Self::Arm64Neon => "+neon,+fp-armv8",
        }
    }

    /// Preferred `f64` SIMD lane count (`2`, `4`, or `8`).
    ///
    /// # Returns
    /// Non-zero `f64` lane count.
    #[must_use]
    pub const fn f64_simd_lanes(self) -> u32 {
        match self {
            Self::X86_64V2 => 2,
            Self::X86_64V3 | Self::Arm64Neon => 4,
            Self::X86_64V4 => 8,
        }
    }

    /// Preferred `i32` SIMD lane count (`4`, `8`, or `16`).
    ///
    /// # Returns
    /// Non-zero `i32` lane count.
    #[must_use]
    pub const fn i32_simd_lanes(self) -> u32 {
        match self {
            Self::X86_64V2 => 4,
            Self::X86_64V3 | Self::Arm64Neon => 8,
            Self::X86_64V4 => 16,
        }
    }

    /// Parses a `--target-cpu <cpu>` CLI override against whether the target is `AArch64` (`is_arm64`).
    ///
    /// # Arguments
    /// * `is_arm64` - `true` when the target architecture is `aarch64` / `arm64` (excluding `arm64ec` x64-emulated CPU strings).
    /// * `cpu` - Requested CPU identifier (`"native"`, `"generic"`, `"x86-64-v2"`, `"x86-64-v3"`, `"x86-64-v4"`, `"apple-m1"`, `"oryon-1"`).
    ///
    /// # Returns
    /// Pair `(SimdIsaTier, resolved_llvm_cpu_name)`.
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) when `cpu` is unknown or incompatible with `is_arm64`.
    pub fn from_cpu_str(is_arm64: bool, cpu: &str) -> RookResult<(Self, &'static str)> {
        if is_arm64 {
            match cpu {
                "generic" => Ok((Self::Arm64Neon, "generic")),
                "native" | "apple-m1" => Ok((Self::Arm64Neon, "apple-m1")),
                "oryon-1" | "snapdragon-x" => Ok((Self::Arm64Neon, "oryon-1")),
                _ => Err(RookError::UnsupportedTargetSpec {
                    flag: "--target-cpu",
                    value: cpu.to_owned(),
                    supported: "generic, native, apple-m1, oryon-1",
                }),
            }
        } else {
            match cpu {
                "x86-64-v2" | "generic" => Ok((Self::X86_64V2, "x86-64-v2")),
                "x86-64-v3" | "native" | "avx2" => Ok((Self::X86_64V3, "x86-64-v3")),
                "x86-64-v4" | "avx512" => Ok((Self::X86_64V4, "x86-64-v4")),
                _ => Err(RookError::UnsupportedTargetSpec {
                    flag: "--target-cpu",
                    value: cpu.to_owned(),
                    supported: "generic, x86-64-v2, x86-64-v3, x86-64-v4, native",
                }),
            }
        }
    }
}

/// Pure-Rust CPU capability descriptor used to classify [`SimdIsaTier`] deterministically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HostCpuCapabilities {
    /// `true` when targeting 64-bit ARM (`AArch64`).
    pub is_arm64: bool,
    /// `true` when `AVX2` + `FMA` (`256`-bit) instructions are supported.
    pub has_avx2_fma: bool,
    /// `true` when `AVX-512F/DQ/BW/VL` (`512`-bit) instructions are supported.
    pub has_avx512: bool,
}

impl HostCpuCapabilities {
    /// Classifies CPU feature flags into the highest supported [`SimdIsaTier`].
    ///
    /// # Returns
    /// Optimal [`SimdIsaTier`].
    #[must_use]
    pub const fn classify_simd_tier(self) -> SimdIsaTier {
        if self.is_arm64 {
            SimdIsaTier::Arm64Neon
        } else if self.has_avx512 {
            SimdIsaTier::X86_64V4
        } else if self.has_avx2_fma {
            SimdIsaTier::X86_64V3
        } else {
            SimdIsaTier::X86_64V2
        }
    }
}
