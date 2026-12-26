// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Graphics device backend descriptors, per-device state, and session [`GraphicsDeviceManager`].
#![allow(
    clippy::suboptimal_flops,
    reason = "Cross-target deterministic viewport and page geometry avoids target-dependent FMA rounding"
)]

use super::{
    ColorRgba8, GraphicalParams, GraphicsDeviceId, GridViewportEntry, LayoutGridSpec,
    NextFrameMode, ScenePrimitive, ViewportTransform, scale_primitive, usize_to_pt_f64,
};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;

/// Complete single-page scene description.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenePage {
    /// Page width in `PostScript` points (`1/72` inch).
    pub width_pt: f64,
    /// Page height in `PostScript` points (`1/72` inch).
    pub height_pt: f64,
    /// Page background color.
    pub bg: ColorRgba8,
    /// Ordered drawing primitives on this page.
    pub primitives: Vec<ScenePrimitive>,
}

impl ScenePage {
    /// Creates an empty [`ScenePage`] of `(width_pt, height_pt)` with background `bg`.
    ///
    /// # Arguments
    /// * `width_pt` - Page width in points.
    /// * `height_pt` - Page height in points.
    /// * `bg` - Background color.
    ///
    /// # Returns
    /// Fresh [`ScenePage`].
    #[must_use]
    pub const fn new(width_pt: f64, height_pt: f64, bg: ColorRgba8) -> Self {
        Self {
            width_pt,
            height_pt,
            bg,
            primitives: Vec::new(),
        }
    }
}

/// Snapshot produced by `recordPlot()` for later replay on any device via `replayPlot()`.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedPlot {
    /// Source page width in points.
    pub width_pt: f64,
    /// Source page height in points.
    pub height_pt: f64,
    /// Source background color.
    pub bg: ColorRgba8,
    /// Recorded display-list primitives.
    pub primitives: Vec<ScenePrimitive>,
    /// Snapshot of `par()` state at recording time.
    pub par_snapshot: GraphicalParams,
}

/// Color model for `pdf(..., colormodel = ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PdfColorModel {
    /// Standard RGB (`"srgb"` / `"rgb"`).
    Srgb,
    /// Grayscale (`"gray"` / `"grey"`).
    Gray,
    /// Cyan-Magenta-Yellow-Black (`"cmyk"`).
    Cmyk,
}

impl PdfColorModel {
    /// Parses a `pdf()` `colormodel` string.
    ///
    /// # Arguments
    /// * `s` - Color model string.
    ///
    /// # Returns
    /// [`PdfColorModel`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unknown `colormodel`.
    pub fn from_name(s: &str) -> RookResult<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "srgb" | "rgb" | "srgb-iec" => Ok(Self::Srgb),
            "gray" | "grey" => Ok(Self::Gray),
            "cmyk" => Ok(Self::Cmyk),
            other => Err(RookError::Runtime {
                message: format!("unknown PDF colormodel '{other}'"),
                span: None,
            }),
        }
    }
}

/// Device backend specification configured when opening a graphics device.
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceBackendSpec {
    /// W3C `SVG` 1.1 vector device (`svg()`).
    Svg {
        /// Output virtual/OS filename (`"%03d"` supported when multi-page).
        filename: String,
    },
    /// Pure-Rust `PDF` 1.7 vector stream device (`pdf()`).
    Pdf {
        /// Output virtual/OS filename.
        filename: String,
        /// Combine all pages into a single multi-page PDF document (`onefile = TRUE`).
        onefile: bool,
        /// PDF `/Title` metadata string.
        title: String,
        /// Paper name (`"special"`, `"a4"`, `"letter"`, `"legal"`).
        paper: String,
        /// Color space (`"srgb"`, `"gray"`, `"cmyk"`).
        colormodel: PdfColorModel,
        /// Apply `FlateDecode` (`zlib`) stream compression (`compress = TRUE`).
        compress: bool,
    },
    /// Pure-Rust anti-aliased raster `PNG` device (`png()`).
    Png {
        /// Output virtual/OS filename.
        filename: String,
        /// Raster width in pixels.
        width_px: u32,
        /// Raster height in pixels.
        height_px: u32,
        /// Resolution in dots per inch (`res`).
        res_dpi: f64,
    },
    /// Browser HTML5 `<canvas>` / `OffscreenCanvas` streaming command device (`wasmCanvasDevice()`).
    WasmCanvas,
}

impl DeviceBackendSpec {
    /// Returns the R `names(dev.cur())` device label (`"svg"`, `"pdf"`, `"png"`, `"wasmCanvas"`).
    ///
    /// # Returns
    /// Static device type name.
    #[inline]
    #[must_use]
    pub const fn device_name(&self) -> &'static str {
        match self {
            Self::Svg { .. } => "svg",
            Self::Pdf { .. } => "pdf",
            Self::Png { .. } => "png",
            Self::WasmCanvas => "wasmCanvas",
        }
    }
}

/// Finalized pages and backend configuration emitted when a device is closed via `dev.off()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedDeviceOutput {
    /// Closed device identifier.
    pub id: GraphicsDeviceId,
    /// Backend configuration (`Svg`, `Pdf`, `Png`, or `WasmCanvas`).
    pub backend: DeviceBackendSpec,
    /// Completed pages in chronological order (at least 1 blank page if closed without `plot.new()`).
    pub pages: Vec<ScenePage>,
}

/// Mutable state for a single open graphics device.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphicsDeviceState {
    /// Unique `>= 2` device ID.
    pub id: GraphicsDeviceId,
    /// Target backend descriptor.
    pub backend: DeviceBackendSpec,
    /// Page width in `PostScript` points (`1/72` inch).
    pub width_pt: f64,
    /// Page height in `PostScript` points (`1/72` inch).
    pub height_pt: f64,
    /// Base `par()` state.
    pub par: GraphicalParams,
    /// Whether display-list recording (`recordPlot`) is enabled (`dev.control`).
    pub display_list_enabled: bool,
    /// Pages already finalized before the active page.
    pub completed_pages: Vec<ScenePage>,
    /// Currently open page (`None` before first `plot.new()` / `grid.newpage()`).
    pub current_page: Option<ScenePage>,
    /// Display-list primitives recorded on the active page when `display_list_enabled` is `true`.
    pub display_list: Vec<ScenePrimitive>,
    /// Optional `graphics::layout()` multi-panel matrix.
    pub layout_grid: Option<LayoutGridSpec>,
    /// Optional `graphics::split.screen()` `[x0, x1, y0, y1]` screen list.
    pub screens: Vec<[f64; 4]>,
    /// Active 1-based `screen(n)` index when `split.screen` is active.
    pub active_screen: Option<usize>,
    /// Active `grid::` viewport stack (`index 0` is `"ROOT"`).
    pub grid_stack: Vec<GridViewportEntry>,
    /// Active `grid::` navigation depth inside `grid_stack` (supports `upViewport` / `downViewport`).
    pub grid_nav_idx: usize,
}

impl GraphicsDeviceState {
    /// Creates a new [`GraphicsDeviceState`] and initializes its `"ROOT"` `grid` viewport.
    ///
    /// # Arguments
    /// * `id` - Assigned device ID (`>= 2`).
    /// * `backend` - Backend configuration.
    /// * `width_pt` - Page width in points (`> 0`).
    /// * `height_pt` - Page height in points (`> 0`).
    /// * `pointsize` - Default font size in points (`> 0`).
    /// * `bg` - Initial background color.
    ///
    /// # Returns
    /// Validated [`GraphicsDeviceState`].
    ///
    /// # Errors
    /// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) if `width_pt` or `height_pt` is `<= 0`.
    pub fn new(
        id: GraphicsDeviceId,
        backend: DeviceBackendSpec,
        width_pt: f64,
        height_pt: f64,
        pointsize: f64,
        bg: ColorRgba8,
    ) -> RookResult<Self> {
        let mut par = GraphicalParams::with_defaults(pointsize, bg);
        par.recompute_plt_from_margins(width_pt, height_pt);
        let root_vp = ViewportTransform::new(
            [0.0, 0.0, width_pt, height_pt],
            [0.0, 1.0],
            [0.0, 1.0],
            par.ps,
            par.line_height_pt(),
        )?;
        let display_list_enabled = matches!(backend, DeviceBackendSpec::WasmCanvas);
        Ok(Self {
            id,
            backend,
            width_pt,
            height_pt,
            par,
            display_list_enabled,
            completed_pages: Vec::new(),
            current_page: None,
            display_list: Vec::new(),
            layout_grid: None,
            screens: Vec::new(),
            active_screen: None,
            grid_stack: vec![GridViewportEntry {
                name: "ROOT".to_owned(),
                transform: root_vp,
                clip: false,
                remembered_children: Vec::new(),
            }],
            grid_nav_idx: 0,
        })
    }

    /// Advances to a new figure/page per `plot.new()`, handling overlays, screens, `layout()`, and `mfrow`.
    pub fn begin_base_plot_frame(&mut self) {
        if self.par.next_frame.is_overlay() && self.current_page.is_some() {
            self.par.next_frame = NextFrameMode::NewPage;
            self.par
                .recompute_plt_from_margins(self.width_pt, self.height_pt);
            return;
        }
        self.par.next_frame = NextFrameMode::NewPage;

        if let Some(scr_1b) = self.active_screen
            && let Some(&scr_box) = self.screens.get(scr_1b.saturating_sub(1))
        {
            if self.current_page.is_none() {
                self.start_fresh_page();
            }
            self.par.fig = scr_box;
            self.par
                .recompute_plt_from_margins(self.width_pt, self.height_pt);
            return;
        }

        if let Some(ref mut lgrid) = self.layout_grid {
            if lgrid.next_panel == 1
                || lgrid.next_panel > lgrid.max_panel
                || self.current_page.is_none()
            {
                lgrid.next_panel = 1;
                let fig_box = lgrid.figure_box_for_panel(1);
                lgrid.next_panel = 2;
                self.start_fresh_page();
                self.par.fig = fig_box;
            } else {
                let p = lgrid.next_panel;
                lgrid.next_panel = p.saturating_add(1);
                self.par.fig = lgrid.figure_box_for_panel(p);
            }
            self.par
                .recompute_plt_from_margins(self.width_pt, self.height_pt);
            return;
        }

        self.advance_mfgrid_cell();
    }

    /// Advances `mfrow` / `mfcol` cell state and updates `self.par.fig` and `self.par.plt`.
    fn advance_mfgrid_cell(&mut self) {
        let nr = self.par.mfgrid[0].max(1);
        let nc = self.par.mfgrid[1].max(1);
        let total_cells = nr.saturating_mul(nc);
        if total_cells <= 1 {
            self.start_fresh_page();
            self.par.fig = [0.0, 1.0, 0.0, 1.0];
            self.par
                .recompute_plt_from_margins(self.width_pt, self.height_pt);
            return;
        }

        if self.par.mf_next_cell == 0
            || self.par.mf_next_cell >= total_cells
            || self.current_page.is_none()
        {
            self.par.mf_next_cell = 0;
            self.start_fresh_page();
        }
        let cell = self.par.mf_next_cell;
        self.par.mf_next_cell = cell.saturating_add(1);
        let (r_idx, c_idx) = if self.par.mf_order.is_by_row() {
            (
                cell.checked_div(nc).unwrap_or(0),
                cell.checked_rem(nc).unwrap_or(0),
            )
        } else {
            (
                cell.checked_rem(nr).unwrap_or(0),
                cell.checked_div(nr).unwrap_or(0),
            )
        };
        let cw = 1.0 / usize_to_pt_f64(nc);
        let rh = 1.0 / usize_to_pt_f64(nr);
        let x0 = usize_to_pt_f64(c_idx) * cw;
        let x1 = x0 + cw;
        let y1 = 1.0 - usize_to_pt_f64(r_idx) * rh;
        let y0 = y1 - rh;
        self.par.fig = [x0, x1, y0, y1];
        self.par
            .recompute_plt_from_margins(self.width_pt, self.height_pt);
    }

    /// Commits any in-progress `current_page` and starts a blank [`ScenePage`] with `"ROOT"` grid stack.
    pub fn start_fresh_page(&mut self) {
        if let Some(prev) = self.current_page.take() {
            self.completed_pages.push(prev);
        }
        self.current_page = Some(ScenePage::new(self.width_pt, self.height_pt, self.par.bg));
        self.display_list.clear();
        if let Some(root) = self.grid_stack.first().cloned() {
            self.grid_stack.clear();
            self.grid_stack.push(GridViewportEntry {
                remembered_children: Vec::new(),
                ..root
            });
            self.grid_nav_idx = 0;
        }
    }

    /// Appends a [`ScenePrimitive`] onto the active page (and display list if enabled).
    ///
    /// # Arguments
    /// * `prim` - Scene primitive to record.
    /// * `operation` - Calling operation name for `E1501` diagnostics if `plot.new()` was never called.
    ///
    /// # Returns
    /// `Ok(())` when recorded.
    ///
    /// # Errors
    /// Returns [`RookError::NoActiveGraphicsDevice`] (`E1501`) if no page has been started yet.
    pub fn push_primitive(
        &mut self,
        prim: ScenePrimitive,
        operation: &'static str,
    ) -> RookResult<()> {
        let Some(ref mut page) = self.current_page else {
            return Err(RookError::NoActiveGraphicsDevice { operation });
        };
        if self.display_list_enabled {
            self.display_list.push(prim.clone());
        }
        page.primitives.push(prim);
        Ok(())
    }

    /// Returns the currently active `grid` [`ViewportTransform`].
    ///
    /// # Returns
    /// Active [`ViewportTransform`].
    #[must_use]
    pub fn current_grid_transform(&self) -> ViewportTransform {
        self.grid_stack
            .get(self.grid_nav_idx)
            .or_else(|| self.grid_stack.first())
            .map_or_else(
                || ViewportTransform {
                    left_pt: 0.0,
                    top_pt: 0.0,
                    width_pt: self.width_pt,
                    height_pt: self.height_pt,
                    xscale: [0.0, 1.0],
                    yscale: [0.0, 1.0],
                    xlog: false,
                    ylog: false,
                    font_size_pt: self.par.ps,
                    line_height_pt: self.par.line_height_pt(),
                },
                |e| e.transform,
            )
    }
}

/// Session-scoped R graphics device manager (`dev.cur`, `dev.list`, `dev.set`, `dev.off`, `palette`).
#[derive(Debug, Clone)]
pub struct GraphicsDeviceManager {
    /// Ordered map of open devices (`id >= 2`).
    pub devices: BTreeMap<GraphicsDeviceId, GraphicsDeviceState>,
    /// Currently active device ID (`None` means `"null device"` `1`).
    pub active_id: Option<GraphicsDeviceId>,
    /// Monotonically increasing next device number (`starts at 2`).
    next_raw_id: u32,
    /// Session-wide `grDevices::palette()` color vector.
    pub palette: Vec<ColorRgba8>,
    /// Binary command frames accumulated by `wasmCanvasDevice` across page flushes / `dev.off()`.
    pub wasm_canvas_packets: Vec<Vec<u8>>,
}

impl Default for GraphicsDeviceManager {
    /// Creates an empty [`GraphicsDeviceManager`] at `"null device"` (`1`) with R4's default palette.
    ///
    /// # Returns
    /// Default [`GraphicsDeviceManager`].
    fn default() -> Self {
        Self::new()
    }
}

impl GraphicsDeviceManager {
    /// Constructs a fresh [`GraphicsDeviceManager`].
    ///
    /// # Returns
    /// Empty [`GraphicsDeviceManager`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            devices: BTreeMap::new(),
            active_id: None,
            next_raw_id: 2,
            palette: ColorRgba8::default_r4_palette(),
            wasm_canvas_packets: Vec::new(),
        }
    }

    /// Opens and activates a new graphics device.
    ///
    /// # Arguments
    /// * `backend` - Target backend configuration.
    /// * `width_pt` - Page width in points.
    /// * `height_pt` - Page height in points.
    /// * `pointsize` - Default font size in points.
    /// * `bg` - Background color.
    ///
    /// # Returns
    /// Newly assigned [`GraphicsDeviceId`] (`>= 2`).
    ///
    /// # Errors
    /// Propagates [`RookError::GraphicsViewportInvalid`] (`E1502`) on invalid dimensions.
    pub fn open_device(
        &mut self,
        backend: DeviceBackendSpec,
        width_pt: f64,
        height_pt: f64,
        pointsize: f64,
        bg: ColorRgba8,
    ) -> RookResult<GraphicsDeviceId> {
        let raw = self.next_raw_id;
        let id = GraphicsDeviceId::new(raw).unwrap_or(GraphicsDeviceId::NULL_DEVICE);
        let st = GraphicsDeviceState::new(id, backend, width_pt, height_pt, pointsize, bg)?;
        self.next_raw_id = raw.saturating_add(1).max(2);
        self.devices.insert(id, st);
        self.active_id = Some(id);
        Ok(id)
    }

    /// Returns `(id, device_name)` for `dev.cur()` (`(1, "null device")` when no devices are open).
    ///
    /// # Returns
    /// `(GraphicsDeviceId, &'static str)`.
    #[must_use]
    pub fn dev_cur(&self) -> (GraphicsDeviceId, &'static str) {
        self.active_id
            .and_then(|id| self.devices.get(&id).map(|d| (id, d.backend.device_name())))
            .unwrap_or((GraphicsDeviceId::NULL_DEVICE, "null device"))
    }

    /// Lists all open non-null devices in ascending ID order (`dev.list()`).
    ///
    /// # Returns
    /// Ordered `Vec<(GraphicsDeviceId, &'static str)>`.
    #[must_use]
    pub fn dev_list(&self) -> Vec<(GraphicsDeviceId, &'static str)> {
        self.devices
            .iter()
            .map(|(&id, st)| (id, st.backend.device_name()))
            .collect()
    }

    /// Returns the next device after `which` (`dev.next(which)`), wrapping to `"null device"` when empty.
    ///
    /// # Arguments
    /// * `which` - Optional raw device ID (defaults to `dev.cur()`).
    ///
    /// # Returns
    /// `(GraphicsDeviceId, &'static str)`.
    #[must_use]
    pub fn dev_next(&self, which: Option<u32>) -> (GraphicsDeviceId, &'static str) {
        if self.devices.is_empty() {
            return (GraphicsDeviceId::NULL_DEVICE, "null device");
        }
        let cur = which.unwrap_or_else(|| self.dev_cur().0.raw());
        for (&id, st) in &self.devices {
            if id.raw() > cur {
                return (id, st.backend.device_name());
            }
        }
        self.devices.iter().next().map_or(
            (GraphicsDeviceId::NULL_DEVICE, "null device"),
            |(&id, st)| (id, st.backend.device_name()),
        )
    }

    /// Returns the previous device before `which` (`dev.prev(which)`), wrapping around open devices.
    ///
    /// # Arguments
    /// * `which` - Optional raw device ID (defaults to `dev.cur()`).
    ///
    /// # Returns
    /// `(GraphicsDeviceId, &'static str)`.
    #[must_use]
    pub fn dev_prev(&self, which: Option<u32>) -> (GraphicsDeviceId, &'static str) {
        if self.devices.is_empty() {
            return (GraphicsDeviceId::NULL_DEVICE, "null device");
        }
        let cur = which.unwrap_or_else(|| self.dev_cur().0.raw());
        for (&id, st) in self.devices.iter().rev() {
            if id.raw() < cur {
                return (id, st.backend.device_name());
            }
        }
        self.devices.iter().next_back().map_or(
            (GraphicsDeviceId::NULL_DEVICE, "null device"),
            |(&id, st)| (id, st.backend.device_name()),
        )
    }

    /// Activates device `which` (or `dev.next` when `which` is not currently open, per R `dev.set`).
    ///
    /// # Arguments
    /// * `which` - Target raw device integer.
    ///
    /// # Returns
    /// Newly active `(GraphicsDeviceId, &'static str)`.
    pub fn dev_set(&mut self, which: u32) -> (GraphicsDeviceId, &'static str) {
        if let Some(id) = GraphicsDeviceId::new(which)
            && self.devices.contains_key(&id)
        {
            self.active_id = Some(id);
            return self.dev_cur();
        }
        let (next_id, next_nm) = self.dev_next(Some(which));
        if !next_id.is_null_device() {
            self.active_id = Some(next_id);
        }
        (next_id, next_nm)
    }

    /// Closes device `which` (defaulting to `dev.cur()`), returning its output and new `dev.cur()`.
    ///
    /// # Arguments
    /// * `which` - Optional raw device ID to close.
    ///
    /// # Returns
    /// `(ClosedDeviceOutput, new_dev_cur)`.
    ///
    /// # Errors
    /// Returns [`RookError::NoActiveGraphicsDevice`] (`E1501`) on `"null device"` (`1`) or unknown ID.
    pub fn dev_off(
        &mut self,
        which: Option<u32>,
    ) -> RookResult<(ClosedDeviceOutput, (GraphicsDeviceId, &'static str))> {
        let target_raw = which.unwrap_or_else(|| self.dev_cur().0.raw());
        let Some(id) = GraphicsDeviceId::new(target_raw).filter(|i| !i.is_null_device()) else {
            return Err(RookError::NoActiveGraphicsDevice {
                operation: "dev.off",
            });
        };
        let next_candidate = self.dev_next(Some(target_raw)).0;
        let Some(removed) = self.devices.remove(&id) else {
            return Err(RookError::NoActiveGraphicsDevice {
                operation: "dev.off",
            });
        };
        if self.active_id == Some(id) {
            self.active_id = if next_candidate == id {
                None
            } else {
                Some(next_candidate)
            };
        }
        Ok((Self::finalize_removed_device(id, removed), self.dev_cur()))
    }

    /// Finalizes a removed [`GraphicsDeviceState`] into a non-empty [`ClosedDeviceOutput`].
    ///
    /// # Arguments
    /// * `id` - Closed device identifier.
    /// * `removed` - Removed device state.
    ///
    /// # Returns
    /// Finalized [`ClosedDeviceOutput`].
    fn finalize_removed_device(
        id: GraphicsDeviceId,
        mut removed: GraphicsDeviceState,
    ) -> ClosedDeviceOutput {
        if let Some(cur_page) = removed.current_page.take() {
            removed.completed_pages.push(cur_page);
        }
        if removed.completed_pages.is_empty() {
            removed.completed_pages.push(ScenePage::new(
                removed.width_pt,
                removed.height_pt,
                removed.par.bg,
            ));
        }
        ClosedDeviceOutput {
            id,
            backend: removed.backend,
            pages: removed.completed_pages,
        }
    }

    /// Closes every open device (`graphics.off()`), returning all finalized outputs in ID order.
    ///
    /// # Returns
    /// Vector of closed device artifacts.
    pub fn graphics_off(&mut self) -> Vec<ClosedDeviceOutput> {
        self.active_id = None;
        core::mem::take(&mut self.devices)
            .into_iter()
            .map(|(id, st)| Self::finalize_removed_device(id, st))
            .collect()
    }

    /// Returns `(width_pt, height_pt)` of the active device (or `(0.0, 0.0)` on `"null device"`).
    ///
    /// # Returns
    /// `(width_pt, height_pt)`.
    #[must_use]
    pub fn dev_size_pt(&self) -> (f64, f64) {
        self.active_id
            .and_then(|id| self.devices.get(&id))
            .map_or((0.0, 0.0), |d| (d.width_pt, d.height_pt))
    }

    /// Returns a mutable reference to the active [`GraphicsDeviceState`], raising `E1501` if none is open.
    ///
    /// # Arguments
    /// * `operation` - Operation name for `E1501` diagnostics.
    ///
    /// # Returns
    /// Mutable reference to the active [`GraphicsDeviceState`].
    ///
    /// # Errors
    /// Returns [`RookError::NoActiveGraphicsDevice`] (`E1501`) when on `"null device"`.
    pub fn active_device_mut(
        &mut self,
        operation: &'static str,
    ) -> RookResult<&mut GraphicsDeviceState> {
        let Some(id) = self.active_id else {
            return Err(RookError::NoActiveGraphicsDevice { operation });
        };
        self.devices
            .get_mut(&id)
            .ok_or(RookError::NoActiveGraphicsDevice { operation })
    }

    /// Enables or inhibits display-list recording on the active device (`dev.control(displaylist = ...)`).
    ///
    /// # Arguments
    /// * `enable` - `true` for `"enable"`, `false` for `"inhibit"`.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates [`RookError::NoActiveGraphicsDevice`] (`E1501`).
    pub fn dev_control(&mut self, enable: bool) -> RookResult<()> {
        let dev = self.active_device_mut("dev.control")?;
        dev.display_list_enabled = enable;
        if enable
            && dev.display_list.is_empty()
            && let Some(ref page) = dev.current_page
        {
            dev.display_list.clone_from(&page.primitives);
        }
        Ok(())
    }

    /// Snapshots the active device's current page into a [`RecordedPlot`] (`recordPlot()`).
    ///
    /// # Returns
    /// [`RecordedPlot`] snapshot.
    ///
    /// # Errors
    /// Returns [`RookError::NoActiveGraphicsDevice`] (`E1501`) if no device or active page is open.
    pub fn record_plot(&self) -> RookResult<RecordedPlot> {
        let dev = self.active_id.and_then(|id| self.devices.get(&id)).ok_or(
            RookError::NoActiveGraphicsDevice {
                operation: "recordPlot",
            },
        )?;
        let Some(ref page) = dev.current_page else {
            return Err(RookError::NoActiveGraphicsDevice {
                operation: "recordPlot",
            });
        };
        let prims = if dev.display_list_enabled {
            dev.display_list.clone()
        } else {
            page.primitives.clone()
        };
        Ok(RecordedPlot {
            width_pt: page.width_pt,
            height_pt: page.height_pt,
            bg: page.bg,
            primitives: prims,
            par_snapshot: dev.par.clone(),
        })
    }

    /// Replays a [`RecordedPlot`] onto the active graphics device (`replayPlot(x)`), starting a fresh page.
    ///
    /// # Arguments
    /// * `recorded` - Previously captured [`RecordedPlot`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates [`RookError::NoActiveGraphicsDevice`] (`E1501`) if no device is open.
    pub fn replay_plot(&mut self, recorded: &RecordedPlot) -> RookResult<()> {
        let dev = self.active_device_mut("replayPlot")?;
        dev.par = recorded.par_snapshot.clone();
        dev.par.bg = recorded.bg;
        dev.start_fresh_page();
        let sx = dev.width_pt / recorded.width_pt.max(1.0);
        let sy = dev.height_pt / recorded.height_pt.max(1.0);
        let s_uni = sx.min(sy);
        for prim in &recorded.primitives {
            let scaled = scale_primitive(prim, sx, sy, s_uni);
            let _ = dev.push_primitive(scaled, "replayPlot");
        }
        Ok(())
    }
}
