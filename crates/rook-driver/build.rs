// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cargo build script configuring Win32 manifests and relocatable `cdylib` runtime identities.

use std::env;
use std::path::PathBuf;

/// Emits target-specific linker flags for `rook` binaries and the `rook_driver` shared library.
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

    let target_vendor = env::var("CARGO_CFG_TARGET_VENDOR").unwrap_or_default();
    if target_vendor == "apple" {
        println!("cargo::rustc-cdylib-link-arg=-Wl,-install_name,@rpath/librook_driver.dylib");
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "linux" {
        println!("cargo::rustc-cdylib-link-arg=-Wl,-soname,librook_driver.so");
    }

    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_arch == "wasm32" || target_arch == "wasm64" {
        println!("cargo::rustc-link-arg=--stack-first");
        println!("cargo::rustc-link-arg=-z");
        println!("cargo::rustc-link-arg=stack-size=4194304");
    }
}
