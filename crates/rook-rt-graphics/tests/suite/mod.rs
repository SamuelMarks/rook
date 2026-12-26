// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain-partitioned integration test submodules for `rook-rt-graphics`.

/// `SVG` 1.1, `PDF` 1.7, `PNG` software rasterizer, and `RKCV\x01` `Canvas2D` emitter tests.
///
pub mod graphics_devices_tests;
/// Color spaces, `GraphicalParams`, `ViewportTransform`, `plotmath`, and device manager tests.
///
mod graphics_ir_tests;
