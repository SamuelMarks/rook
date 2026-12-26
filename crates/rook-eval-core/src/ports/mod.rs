// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal VM domain port registry decoupling `rook-eval-core` from the 6 domain subcrates.

/// `EvalFastPort`, `EvalDataPort`, and `EvalIoPort` trait definitions.
///
pub mod fast_data_io;
/// `EvalStatsPort`, `EvalPkgPort`, and `EvalGraphicsPort` trait definitions.
///
pub mod stats_pkg_graphics;

pub use fast_data_io::{
    ClosureCompileReq, EvalDataPort, EvalFastPort, EvalIoPort, FastPlanExecReq,
};
pub use stats_pkg_graphics::{EvalGraphicsPort, EvalPkgPort, EvalStatsPort, S4DirectDispatchReq};

use crate::value::RVal;
use core::sync::atomic::{AtomicPtr, Ordering};

/// Tagged runtime argument slice `(optional_tag, evaluated_rval)`.
pub type TaggedArgs = [(Option<String>, RVal)];

/// Owned tagged runtime argument vector.
pub type OwnedTaggedArgs = Vec<(Option<String>, RVal)>;

/// Composite hexagonal domain port bundle attached to every [`crate::vm::Vm`].
#[derive(Clone, Copy)]
pub struct VmDomainPorts {
    /// Register-bytecode compiler and executor port (`rook-eval-fast`).
    pub fast: &'static dyn EvalFastPort,
    /// Data frame, relational, temporal, string, and regex port (`rook-eval-data`).
    pub data: &'static dyn EvalDataPort,
    /// Statistical distributions, models, numerics, and complex/sparse linalg port (`rook-eval-stats`).
    pub stats: &'static dyn EvalStatsPort,
    /// Connections, tabular/binary I/O, VFS/RDS, and parallel cluster port (`rook-eval-io`).
    pub io: &'static dyn EvalIoPort,
    /// S4 MOP, namespaces, manifests, `.Rd` help, and FFI/dynlib port (`rook-eval-pkg`).
    pub pkg: &'static dyn EvalPkgPort,
    /// Base `graphics::`, `grDevices::`, and `grid::` plotting port (`rook-eval-graphics`).
    pub graphics: &'static dyn EvalGraphicsPort,
}

impl core::fmt::Debug for VmDomainPorts {
    /// Formats [`VmDomainPorts`] as a non-exhaustive summary.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `core::fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VmDomainPorts").finish_non_exhaustive()
    }
}

/// Minimal core-only fallback adapter exercising default port methods in standalone `rook-eval-core` tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct CoreOnlyFallbackAdapter;

impl EvalFastPort for CoreOnlyFallbackAdapter {}
impl EvalDataPort for CoreOnlyFallbackAdapter {}
impl EvalStatsPort for CoreOnlyFallbackAdapter {}
impl EvalIoPort for CoreOnlyFallbackAdapter {}
impl EvalPkgPort for CoreOnlyFallbackAdapter {}
impl EvalGraphicsPort for CoreOnlyFallbackAdapter {}

/// Core-only fallback [`VmDomainPorts`] active prior to `rook-eval` installing full domain adapters.
pub static CORE_FALLBACK_PORTS: VmDomainPorts = VmDomainPorts {
    fast: &CoreOnlyFallbackAdapter,
    data: &CoreOnlyFallbackAdapter,
    stats: &CoreOnlyFallbackAdapter,
    io: &CoreOnlyFallbackAdapter,
    pkg: &CoreOnlyFallbackAdapter,
    graphics: &CoreOnlyFallbackAdapter,
};

/// Process-wide default [`VmDomainPorts`] pointer (`&'static VmDomainPorts`).
static DEFAULT_DOMAIN_PORTS: AtomicPtr<VmDomainPorts> =
    AtomicPtr::new((&raw const CORE_FALLBACK_PORTS).cast_mut());

/// Installs `ports` as the process-wide default [`VmDomainPorts`] used by `Vm::new` and `ClosureVal::new`.
///
/// # Arguments
/// * `ports` - Static [`VmDomainPorts`] bundle assembling all domain subcrate adapters.
pub fn install_default_domain_ports(ports: &'static VmDomainPorts) {
    DEFAULT_DOMAIN_PORTS.store(core::ptr::from_ref(ports).cast_mut(), Ordering::Release);
}

/// Returns the active process-wide [`VmDomainPorts`] bundle (`O(1)` lock-free atomic load).
///
/// # Returns
/// Static reference to the active [`VmDomainPorts`].
#[must_use]
pub fn default_domain_ports() -> &'static VmDomainPorts {
    let ptr = DEFAULT_DOMAIN_PORTS.load(Ordering::Acquire);
    // SAFETY: `DEFAULT_DOMAIN_PORTS` is initialized to `&CORE_FALLBACK_PORTS` (`'static`) and
    // `install_default_domain_ports` only ever stores `'static` `&VmDomainPorts` references.
    unsafe { &*ptr }
}
