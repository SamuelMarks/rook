// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 graphics scene IR, device manager, and vector/raster emitters (`rook-rt-graphics`).
//!
//! Provides:
//! - [`graphics_ir`]: Color spaces, `par()` state, `grid` unit transforms, `plotmath` layout, and device manager.
//! - [`graphics_devices`]: Pure-Rust deterministic `SVG` 1.1, multi-page `PDF` 1.7, `PNG`, and `Canvas2D` emitters.

/// Pure-Rust deterministic `SVG` 1.1, multi-page `PDF` 1.7, scanline `PNG`, and `Canvas2D` emitters.
///
pub mod graphics_devices;
/// Strongly-typed R 4.6 graphics device manager, color spaces, viewport transforms, and scene IR.
///
pub mod graphics_ir;

pub use graphics_devices::{
    CanvasStreamOpcode, WASM_CANVAS_MAGIC, WASM_CANVAS_VERSION, encode_base64, encode_rgba_png,
    encode_scene_canvas_binary, expand_math_to_primitives, render_pages_pdf, render_scene_png,
    render_scene_svg,
};
pub use graphics_ir::{
    CM_PER_INCH, ClosedDeviceOutput, ColorRgba8, CoordUnit, DeviceBackendSpec, FontFace,
    GraphicalParams, GraphicsDeviceId, GraphicsDeviceManager, GraphicsDeviceState,
    GridViewportEntry, LayoutGridSpec, LineEnd, LineJoin, LineType, MM_PER_INCH, MathBoxLayout,
    MathExpr, MathPositionedSpan, MathRuleSegment, MultiFigureOrder, NextFrameMode, PT_PER_INCH,
    PdfColorModel, RecordedPlot, ScenePage, ScenePrimitive, UnitExpr, ViewportTransform,
    f64_channel_to_u8, generate_hcl_colors, generate_palette_colors, layout_math_expr,
    lookup_plotmath_symbol, measure_text_width_pt, r_named_colors, usize_to_pt_f64,
};
