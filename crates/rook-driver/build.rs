// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cargo build script embedding the Win32 UTF-8 and long-path application manifest on `MSVC` targets.

use std::env;
use std::path::PathBuf;

/// Emits `/MANIFEST:EMBED` and `/MANIFESTINPUT:` binary linker flags when targeting `*-windows-msvc`.
fn main() {
    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default();
    let manifest_path = PathBuf::from(manifest_dir)
        .join("res")
        .join("rook.exe.manifest");
    println!("cargo::rerun-if-changed={}", manifest_path.display());

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo::rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
    }
}
