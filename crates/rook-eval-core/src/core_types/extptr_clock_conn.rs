// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! ExternalPtr arena, hexagonal `ClockPort`, and `ConnectionId` / `sink` session state (`rook-eval-core`).

use crate::coerce::{to_chr_vec, to_int_vec};
use crate::value::{AtomicStorage, ExtPtrBox, FlowResult, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use rook_core::{ConnectionId, RDouble, RInteger};
use rook_error::{RookError, RookResult};
use rook_rt_ffi::RookExtPtrFinalizerFn;
use rook_rt_io::{
    CompressionKind, ConnOpenMode, ConnectionBackend, ConnectionRecord, ConnectionSubclass,
    ConnectionTable,
};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Internal custom attribute key tagging an S3 `"externalptr"` [`RVal`] with its [`FfiExtPtrTable`] id.
pub const EXTPTR_ATTR_KEY: &str = "__rook_extptr_id";

/// Interior mutable state of a foreign C `ExternalPtr` handle.
#[derive(Clone)]
pub struct FfiExtPtrState {
    /// Raw opaque foreign pointer address (`0` when null or cleared).
    pub addr: usize,
    /// Associated R `tag` object.
    pub tag: RVal,
    /// Associated R `protected` object kept alive alongside this external pointer.
    pub prot: RVal,
    /// Optional deterministic C finalizer callback.
    pub finalizer: Option<RookExtPtrFinalizerFn>,
    /// `true` once `finalizer` has been invoked (preventing double-finalization).
    pub finalized: bool,
}

impl core::fmt::Debug for FfiExtPtrState {
    /// Formats [`FfiExtPtrState`] without raw function addresses.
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
        f.debug_struct("FfiExtPtrState")
            .field("addr", &self.addr)
            .field("has_finalizer", &self.finalizer.is_some())
            .field("finalized", &self.finalized)
            .finish_non_exhaustive()
    }
}

impl FfiExtPtrState {
    /// Invokes the C finalizer at most once if `self.finalizer` is `Some` and `!self.finalized`.
    pub fn run_finalizer_once(&mut self) {
        if !self.finalized {
            self.finalized = true;
            if let Some(fin) = self.finalizer.take() {
                let raw = core::ptr::with_exposed_provenance_mut::<c_void>(self.addr);
                // SAFETY: `fin` was registered by the foreign extension for `raw` and runs at most once.
                unsafe { fin(raw) };
            }
        }
    }
}

/// Reference-counted external pointer record invoking its C finalizer deterministically on drop.
#[derive(Debug)]
pub struct FfiExtPtrObj {
    /// One-based session external pointer identifier.
    pub id: u32,
    /// Mutable pointer, tag, protected value, and finalizer state.
    pub state: RefCell<FfiExtPtrState>,
}

impl Drop for FfiExtPtrObj {
    /// Runs any pending C finalizer deterministically when the last reference drops.
    fn drop(&mut self) {
        self.state.get_mut().run_finalizer_once();
    }
}

/// Session registry owning live [`FfiExtPtrObj`] instances and executing deterministic C finalizers.
#[derive(Debug, Default, Clone)]
pub struct FfiExtPtrTable {
    /// Live `id -> Rc<FfiExtPtrObj>` entries.
    entries: BTreeMap<u32, Rc<FfiExtPtrObj>>,
    /// Previously allocated 1-based id (`0` before first allocation).
    last_id: u32,
}

impl FfiExtPtrTable {
    /// Constructs an empty [`FfiExtPtrTable`].
    ///
    /// # Returns
    /// Initialized [`FfiExtPtrTable`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            last_id: 0,
        }
    }

    /// Allocates a new `ExternalPtr` entry and returns its S3 `"externalptr"` [`RVal`] and `u32` id.
    ///
    /// # Arguments
    /// * `addr` - Raw opaque pointer address.
    /// * `tag` - R `tag` value.
    /// * `prot` - R `protected` value.
    /// * `finalizer` - Optional C finalizer callback.
    ///
    /// # Returns
    /// `(extptr_id, extptr_rval)`.
    pub fn alloc_extptr(
        &mut self,
        addr: usize,
        tag: RVal,
        prot: RVal,
        finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> (u32, RVal) {
        let id = self.last_id.saturating_add(1);
        self.last_id = id;
        let obj = Rc::new(FfiExtPtrObj {
            id,
            state: RefCell::new(FfiExtPtrState {
                addr,
                tag,
                prot,
                finalizer,
                finalized: false,
            }),
        });
        self.entries.insert(id, obj.clone());
        let rval = RVal::ExternalPtr(Rc::new(ExtPtrBox::new(id, obj)));
        (id, rval)
    }

    /// Looks up an [`FfiExtPtrObj`] by its 1-based `id`.
    ///
    /// # Arguments
    /// * `id` - External pointer id.
    ///
    /// # Returns
    /// Optional shared [`Rc<FfiExtPtrObj>`].
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&Rc<FfiExtPtrObj>> {
        self.entries.get(&id)
    }

    /// Retains only external pointer entries whose 1-based id satisfies `keep`, running C finalizers
    /// deterministically on every swept entry.
    ///
    /// # Arguments
    /// * `keep` - Predicate returning `true` for reachable external pointer ids.
    pub fn sweep_unmarked(&mut self, mut keep: impl FnMut(u32) -> bool) {
        let dead_ids: Vec<u32> = self
            .entries
            .keys()
            .copied()
            .filter(|&id| !keep(id))
            .collect();
        for id in dead_ids {
            self.remove_and_finalize(id);
        }
    }

    /// Removes `id` from the table and runs its C finalizer immediately.
    ///
    /// # Arguments
    /// * `id` - External pointer id to finalize and remove.
    pub fn remove_and_finalize(&mut self, id: u32) {
        if let Some(obj) = self.entries.remove(&id) {
            obj.state.borrow_mut().run_finalizer_once();
        }
    }

    /// Detaches `id` from `self.entries` without immediately running its C finalizer.
    ///
    /// # Arguments
    /// * `id` - External pointer id to detach.
    ///
    /// # Returns
    /// Detached [`Rc<FfiExtPtrObj>`] if `id` was registered.
    pub fn detach_without_c_finalize(&mut self, id: u32) -> Option<Rc<FfiExtPtrObj>> {
        self.entries.remove(&id)
    }
}

/// Constructs an [`RVal::ExternalPtr`] referencing `id` in [`FfiExtPtrTable`].
///
/// # Arguments
/// * `id` - One-based external pointer id.
///
/// # Returns
/// [`RVal::ExternalPtr`].
#[must_use]
pub fn make_extptr_rval(id: u32) -> RVal {
    RVal::ExternalPtr(Rc::new(ExtPtrBox::dangling(id)))
}

/// Extracts the 1-based [`FfiExtPtrTable`] identifier from `val` if `val` is an `ExternalPtr`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `Some(id)` when `val` is an external pointer, else `None`.
#[must_use]
pub fn extract_extptr_id(val: &RVal) -> Option<u32> {
    if let RVal::ExternalPtr(ep) = val {
        return Some(ep.id);
    }
    let id_val = val.attrs()?.custom.get(EXTPTR_ATTR_KEY)?;
    let RVal::Atomic(vb) = id_val else {
        return None;
    };
    let AtomicStorage::Integer(is) = &vb.storage else {
        return None;
    };
    let raw = is.first()?.to_finite_i32()?;
    u32::try_from(raw).ok().filter(|&v| v > 0)
}

/// Instantaneous wall-clock and process CPU/elapsed timing sample returned by [`ClockPort`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockSnapshot {
    /// UTC seconds since `1970-01-01T00:00:00Z` (fractional sub-second precision).
    pub wall_epoch_seconds: f64,
    /// User-mode CPU time in seconds (`proc.time()[["user.self"]]`).
    pub user_cpu_secs: f64,
    /// Kernel/system CPU time in seconds (`proc.time()[["sys.self"]]`).
    pub sys_cpu_secs: f64,
    /// Monotonic elapsed wall time in seconds (`proc.time()[["elapsed"]]`).
    pub elapsed_secs: f64,
}

/// Hexagonal clock port decoupling `Sys.Date()`, `Sys.time()`, `proc.time()`, and `system.time()`.
pub trait ClockPort {
    /// Samples the active wall-clock timestamp and monotonic process timers.
    ///
    /// # Returns
    /// Current [`ClockSnapshot`].
    fn now(&self) -> ClockSnapshot;
}

/// Default host OS [`ClockPort`] backed by [`SystemTime`] and monotonic [`Instant`].
#[derive(Debug)]
pub struct SystemClockAdapter {
    /// Session creation instant used for monotonic `elapsed` / `proc.time()` deltas.
    start_instant: Instant,
}

impl Default for SystemClockAdapter {
    /// Creates a new [`SystemClockAdapter`] anchored at [`Instant::now`].
    ///
    /// # Returns
    /// Fresh [`SystemClockAdapter`].
    fn default() -> Self {
        Self::new()
    }
}

impl SystemClockAdapter {
    /// Creates a new [`SystemClockAdapter`] anchored at [`Instant::now`].
    ///
    /// # Returns
    /// Fresh [`SystemClockAdapter`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            start_instant: Instant::now(),
        }
    }
}

impl ClockPort for SystemClockAdapter {
    /// Samples host [`SystemTime::now`] and elapsed duration since session startup.
    ///
    /// # Returns
    /// Host [`ClockSnapshot`].
    fn now(&self) -> ClockSnapshot {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        let elapsed = self.start_instant.elapsed().as_secs_f64();
        ClockSnapshot {
            wall_epoch_seconds: wall,
            user_cpu_secs: elapsed,
            sys_cpu_secs: 0.0,
            elapsed_secs: elapsed,
        }
    }
}

/// Deterministic virtual [`ClockPort`] for unit tests and reproducible replay.
#[derive(Debug)]
pub struct FixedClockAdapter {
    /// Mutable snapshot cell advanced on each [`ClockPort::now`] query.
    current: Cell<ClockSnapshot>,
    /// Deterministic increment (in seconds) added to wall, user, and elapsed clocks per sample.
    step_secs: f64,
}

impl FixedClockAdapter {
    /// Constructs a deterministic [`FixedClockAdapter`] starting at `initial` and advancing by `step_secs`.
    ///
    /// # Arguments
    /// * `initial` - Initial [`ClockSnapshot`] returned on the first `now()` call.
    /// * `step_secs` - Seconds added to `wall_epoch_seconds`, `user_cpu_secs`, and `elapsed_secs`.
    ///
    /// # Returns
    /// Configured [`FixedClockAdapter`].
    #[must_use]
    pub const fn new(initial: ClockSnapshot, step_secs: f64) -> Self {
        Self {
            current: Cell::new(initial),
            step_secs,
        }
    }
}

impl ClockPort for FixedClockAdapter {
    /// Returns the current virtual [`ClockSnapshot`] and advances internal timers by `step_secs`.
    ///
    /// # Returns
    /// Sampled [`ClockSnapshot`].
    fn now(&self) -> ClockSnapshot {
        let snap = self.current.get();
        self.current.set(ClockSnapshot {
            wall_epoch_seconds: snap.wall_epoch_seconds + self.step_secs,
            user_cpu_secs: snap.user_cpu_secs + self.step_secs,
            sys_cpu_secs: snap.sys_cpu_secs,
            elapsed_secs: snap.elapsed_secs + self.step_secs,
        });
        snap
    }
}

/// Builds a 5-element R `"proc_time"` vector (`user.self`, `sys.self`, `elapsed`, `user.child`, `sys.child`).
///
/// # Arguments
/// * `user_self` - User CPU seconds.
/// * `sys_self` - System CPU seconds.
/// * `elapsed` - Elapsed wall seconds.
///
/// # Returns
/// `"proc_time"` [`RVal`].
#[must_use]
pub fn build_proc_time_rval(user_self: f64, sys_self: f64, elapsed: f64) -> RVal {
    let vals = vec![
        RDouble::from_f64(user_self),
        RDouble::from_f64(sys_self),
        RDouble::from_f64(elapsed),
        RDouble::ZERO,
        RDouble::ZERO,
    ];
    let names = vec![
        Some("user.self".to_owned()),
        Some("sys.self".to_owned()),
        Some("elapsed".to_owned()),
        Some("user.child".to_owned()),
        Some("sys.child".to_owned()),
    ];
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vals),
        RAttrs {
            names: Some(names),
            class: Some(vec!["proc_time".to_owned()]),
            ..RAttrs::default()
        },
    )))
}

/// Custom R attribute key storing the [`ConnectionId`] generation word on `"connection"` objects.
pub const CONN_GEN_ATTR: &str = ".rook_conn_gen";

/// Active output diversion frame pushed onto [`Vm::output_sinks`] by `sink()` or `capture.output()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputSinkEntry {
    /// Target writable [`ConnectionId`].
    pub conn: ConnectionId,
    /// When `true`, output is written both to `conn` and to the underlying console `Vm::stdout`.
    pub split: bool,
    /// When `true`, `sink(NULL)` automatically closes `conn`.
    pub close_on_pop: bool,
}

/// Guard disposition returned when opening a temporary or pre-existing connection for a single I/O call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopedConn {
    /// Active open [`ConnectionId`].
    pub id: ConnectionId,
    /// `true` if the connection was opened specifically for this call and must be closed upon exit.
    pub close_after: bool,
}

/// Wraps a [`ConnectionId`] and [`ConnectionSubclass`] into an R `integer(1)` S3 `"connection"` object.
///
/// # Arguments
/// * `id` - Generational [`ConnectionId`].
/// * `subclass` - Specific [`ConnectionSubclass`].
///
/// # Returns
/// Classed `"connection"` [`RVal`].
#[must_use]
pub fn make_connection_rval(id: ConnectionId, subclass: ConnectionSubclass) -> RVal {
    let r_num = ConnectionTable::r_conn_number(id);
    let gen_i32 = i32::try_from(id.generation().get()).unwrap_or(1);
    let mut custom = BTreeMap::new();
    custom.insert(
        CONN_GEN_ATTR.to_owned(),
        RVal::scalar_int(RInteger::from_finite_i32(gen_i32).unwrap_or(RInteger::ONE)),
    );
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![
            RInteger::from_finite_i32(r_num).unwrap_or(RInteger::ZERO),
        ]),
        RAttrs {
            class: Some(vec![
                subclass.as_r_class().to_owned(),
                "connection".to_owned(),
            ]),
            custom,
            ..RAttrs::default()
        },
    )))
}

/// Extracts a scalar string argument from `args` by `tag` or `pos`, returning `default` if absent.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Parameter name.
/// * `pos` - 0-based positional index.
/// * `default` - Fallback string slice when omitted.
///
/// # Returns
/// Extracted `String`.
///
/// # Errors
/// Propagates character coercion or empty-vector errors.
pub fn opt_str_arg(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: &str,
) -> FlowResult<String> {
    let Some(val) = Vm::arg_by_tag_or_pos(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    else {
        return Ok(default.to_owned());
    };
    let chrs = to_chr_vec(val)?;
    chrs.first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err(format!("invalid '{tag}' argument")).into())
}

/// Extracts a boolean flag from `args` by `tag` or `pos`, returning `default` if absent.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Parameter name.
/// * `pos` - 0-based positional index.
/// * `default` - Fallback boolean when omitted.
///
/// # Returns
/// Validated `bool`.
///
/// # Errors
/// Propagates non-scalar or `NA` logical condition errors.
pub fn opt_bool_arg(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: bool,
) -> FlowResult<bool> {
    let Some(val) = Vm::arg_by_tag_or_pos(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    else {
        return Ok(default);
    };
    vm.eval_scalar_cond(val)
}

impl Vm {
    /// Routes standard output `text` through active [`Self::output_sinks`] (or directly into [`Self::stdout`]).
    ///
    /// # Arguments
    /// * `text` - UTF-8 output chunk to emit.
    pub fn emit_stdout_str(&mut self, text: &str) {
        if let Some(&top) = self.output_sinks.last() {
            if let Ok(wconn) = self.connections.require_writable(top.conn) {
                let _ = self
                    .connections
                    .write_bytes(wconn, text.as_bytes(), &mut self.io_host);
                let _ = self.connections.flush(top.conn, &mut self.io_host);
                self.sync_text_connection_var(top.conn);
            }
            if top.split {
                self.stdout.push_str(text);
            }
        } else {
            self.stdout.push_str(text);
        }
    }

    /// Routes diagnostic message/warning `text` into [`Self::message_sink`] when diverted.
    ///
    /// # Arguments
    /// * `text` - UTF-8 diagnostic message text.
    ///
    /// # Returns
    /// `true` if diverted into an active message sink connection, `false` otherwise.
    pub fn emit_message_str(&mut self, text: &str) -> bool {
        let Some(cid) = self.message_sink else {
            return false;
        };
        if let Ok(wconn) = self.connections.require_writable(cid) {
            let _ = self
                .connections
                .write_bytes(wconn, text.as_bytes(), &mut self.io_host);
            let _ = self.connections.flush(cid, &mut self.io_host);
            self.sync_text_connection_var(cid);
            return true;
        }
        false
    }

    /// Synchronizes an output `textConnection`'s accumulated lines into its bound lexical variable.
    ///
    /// # Arguments
    /// * `id` - Candidate [`ConnectionId`].
    pub fn sync_text_connection_var(&mut self, id: ConnectionId) {
        let sync_payload = self.connections.get_allocated(id).ok().and_then(|rec| {
            if let ConnectionBackend::TextBuffer {
                target_var: Some(vname),
                target_env: Some(teid),
                output_lines,
                ..
            } = &rec.backend
            {
                let elems: Vec<Option<String>> = output_lines.iter().cloned().map(Some).collect();
                Some((*teid, vname.clone(), elems))
            } else {
                None
            }
        });
        if let Some((teid, vname, elems)) = sync_payload {
            self.set_var(teid, vname, RVal::chr_vec(elems));
        }
    }

    /// Resolves an R `"connection"` object (or integer connection descriptor) to a validated [`ConnectionId`].
    ///
    /// # Arguments
    /// * `val` - Connection [`RVal`].
    ///
    /// # Returns
    /// Validated [`ConnectionId`].
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on invalid, closed, or stale handle.
    pub fn resolve_connection_rval(&self, val: &RVal) -> RookResult<ConnectionId> {
        let mut warns = Vec::new();
        let ints =
            to_int_vec(val, &mut warns).map_err(|_| RookError::ConnectionClosedOrInvalid {
                raw_handle: 0,
                reason: "non-integer connection argument",
            })?;
        let Some(r_num) = ints.first().and_then(|i| i.to_finite_i32()) else {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: 0,
                reason: "empty or NA connection descriptor",
            });
        };
        let Ok(raw_r) = u32::try_from(r_num) else {
            return Err(RookError::ConnectionClosedOrInvalid {
                raw_handle: 0,
                reason: "negative connection descriptor",
            });
        };
        let gen_cid = val
            .attrs()
            .and_then(|a| a.custom.get(CONN_GEN_ATTR))
            .and_then(|gv| to_int_vec(gv, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .and_then(|g| u32::try_from(g).ok())
            .and_then(|gu| ConnectionId::from_raw_parts(raw_r.saturating_add(1), gu));
        if let Some(cid) = gen_cid {
            let _ = self.connections.get_allocated(cid)?;
            return Ok(cid);
        }
        self.connections.resolve_r_number(r_num)
    }

    /// Resolves an R `"connection"` [`RVal`] to `(ConnectionId, &ConnectionRecord)` in a single lookup.
    ///
    /// # Arguments
    /// * `val` - Connection [`RVal`].
    ///
    /// # Returns
    /// Pair `(ConnectionId, &ConnectionRecord)`.
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on invalid, closed, or stale handle.
    pub fn resolve_connection_rec(
        &self,
        val: &RVal,
    ) -> RookResult<(ConnectionId, &ConnectionRecord)> {
        self.resolve_connection_rval(val)
            .and_then(|cid| self.connections.get_allocated(cid).map(|rec| (cid, rec)))
    }

    /// Resolves an R `"connection"` [`RVal`] to `(ConnectionId, &mut ConnectionRecord)` in a single lookup.
    ///
    /// # Arguments
    /// * `val` - Connection [`RVal`].
    ///
    /// # Returns
    /// Pair `(ConnectionId, &mut ConnectionRecord)`.
    ///
    /// # Errors
    /// Returns [`RookError::ConnectionClosedOrInvalid`] (`E1301`) on invalid, closed, or stale handle.
    pub fn resolve_connection_rec_mut(
        &mut self,
        val: &RVal,
    ) -> RookResult<(ConnectionId, &mut ConnectionRecord)> {
        self.resolve_connection_rval(val).and_then(|cid| {
            self.connections
                .get_allocated_mut(cid)
                .map(|rec| (cid, rec))
        })
    }

    /// Opens a temporary connection for a `character(1)` path (or unopened connection) for single-call I/O.
    ///
    /// # Arguments
    /// * `con_arg` - Filename string or `"connection"` [`RVal`].
    /// * `default_mode` - Mode string (`"r"`, `"rb"`, `"w"`, `"wb"`, `"a"`).
    ///
    /// # Returns
    /// [`ScopedConn`] pairing the open [`ConnectionId`] with `close_after`.
    ///
    /// # Errors
    /// Propagates path, mode, or connection open errors.
    pub fn acquire_scoped_conn(
        &mut self,
        con_arg: &RVal,
        default_mode: &str,
    ) -> RookResult<ScopedConn> {
        if matches!(con_arg.typeof_str(), "character") {
            let chrs = to_chr_vec(con_arg).unwrap_or_default();
            let path_str = chrs
                .first()
                .cloned()
                .flatten()
                .ok_or_else(|| rt_err("invalid 'file' / 'con' path"))?;
            if path_str.is_empty() {
                let std_id = if default_mode.starts_with('r') {
                    ConnectionTable::STDIN_ID
                } else {
                    ConnectionTable::stdout_id()
                };
                return Ok(ScopedConn {
                    id: std_id,
                    close_after: false,
                });
            }
            let mode = ConnOpenMode::parse(default_mode).unwrap_or(ConnOpenMode::READ_TEXT);
            let resolved = self.io_host.vfs.resolve_path(&path_str);
            let comp = if mode.readable() && has_compressed_ext(&path_str) {
                CompressionKind::Gzip
            } else {
                CompressionKind::None
            };
            let sub = if comp == CompressionKind::None {
                ConnectionSubclass::File
            } else {
                ConnectionSubclass::GzFile
            };
            let closed = self.connections.alloc_closed(
                (sub, path_str, mode),
                ConnectionBackend::VfsFile {
                    path: resolved,
                    compression: comp,
                },
                Vec::new(),
                "UTF-8".to_owned(),
            );
            self.connections
                .open_typed(closed, mode, &mut self.io_host)?;
            return Ok(ScopedConn {
                id: closed.id(),
                close_after: true,
            });
        }

        let (cid, is_open) = {
            let (id, rec) = self.resolve_connection_rec(con_arg)?;
            (id, rec.state.is_open())
        };
        if is_open {
            Ok(ScopedConn {
                id: cid,
                close_after: false,
            })
        } else {
            let mode = ConnOpenMode::parse(default_mode).unwrap_or(ConnOpenMode::READ_TEXT);
            self.connections.open_typed(
                rook_core::TypedConn::new_closed(cid),
                mode,
                &mut self.io_host,
            )?;
            Ok(ScopedConn {
                id: cid,
                close_after: true,
            })
        }
    }

    /// Releases a [`ScopedConn`] if `scoped.close_after` is `true`, syncing any `textConnection` variable.
    ///
    /// # Arguments
    /// * `scoped` - [`ScopedConn`] acquired via [`Self::acquire_scoped_conn`].
    pub fn release_scoped_conn(&mut self, scoped: ScopedConn) {
        self.sync_text_connection_var(scoped.id);
        if scoped.close_after {
            let _ = self.connections.close(scoped.id, &mut self.io_host);
        }
    }
}

/// Returns `true` when `path_str` ends with `.gz`, `.bz2`, or `.xz` (case-insensitive).
///
/// # Arguments
/// * `path_str` - Candidate file path.
///
/// # Returns
/// `true` if `path_str` carries a compressed stream extension.
fn has_compressed_ext(path_str: &str) -> bool {
    std::path::Path::new(path_str)
        .extension()
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("gz")
                || ext.eq_ignore_ascii_case("bz2")
                || ext.eq_ignore_ascii_case("xz")
        })
}
