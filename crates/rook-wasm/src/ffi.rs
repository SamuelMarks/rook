// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Panic-free `#[repr(C)]` `extern "C"` WebAssembly linear-memory ABI (`rook-wasm::ffi`).
//!
//! Exports session management, buffer lifecycle, UTF-8 / `.rookb` evaluation, pure-Rust `.wasm`
//! kernel compilation, zero-copy `Float64Array` / `Int32Array` vector binding and views, virtual
//! filesystem (`MemoryVfs`), monotonic clock injection, and structured diagnostics.

use crate::arena::{DEFAULT_MAX_ARENA_SLOTS, GenerationalArena};
use crate::vfs::{HostClockState, MemoryVfs};
use core::cell::RefCell;
use rook_codegen::{
    CodegenContext, CrtLinkage, OptLevel, TargetConfig, lower_mlir_to_wasm, lower_rir_to_mlir,
    run_mlir_passes,
};
use rook_core::{RDouble, RInteger, Unresolved};
use rook_error::{RookError, RookResult, render_diagnostic};
use rook_eval::format::format_rval_for_print;
use rook_eval::value::{AtomicStorage, RAttrs, RVal, VecBox, materialize_compact_storage};
use rook_eval::vm::Vm;
use rook_eval::{OptLevelTag, PreloweredBundle, RSession};
use rook_hlrir::{lower_sema_module, optimize_hlrir, scalarize_small_vectors};
use rook_parser::parse_source;
use rook_rir::{bufferize_hlrir, optimize_rir};
use rook_rt::{RtHeap, default_simd128_kernels};
use rook_sema::analyze_module;
use rook_source::{SourceMap, SymbolInterner};
use rook_unparser::{unparse_canonical, unparse_lossless};
use std::rc::Rc;
use std::sync::Mutex;

/// Maximum single host buffer allocation permitted via `rook_wasm_buf_alloc` (`256 MiB`).
pub const MAX_WASM_SINGLE_BUF_BYTES: u32 = 268_435_456;

/// Stable `#[repr(u32)]` status code returned by every fallible `rook_wasm_*` C-ABI entrypoint.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WasmStatusCode {
    /// Operation completed cleanly (`0`).
    Ok = 0,
    /// Zero, stale, freed, out-of-range, or null handle/pointer (`1`, `E0907`).
    InvalidHandle = 1,
    /// Lexical, syntax, or static semantic error (`2`).
    SyntaxOrSemaError = 2,
    /// Uncaught R runtime condition, VFS error, or recursion limit error (`3`).
    RuntimeError = 3,
    /// IR verification or WebAssembly codegen error (`4`, `E0905`).
    CodegenError = 4,
    /// Requested buffer or vector exceeded linear-memory limits (`5`, `E0906`).
    MemoryLimitExceeded = 5,
    /// Input buffer contained invalid UTF-8 byte sequences (`6`).
    InvalidUtf8 = 6,
    /// Serialized `.rookb` bundle failed magic, version, or structure checks (`7`).
    BundleCorrupt = 7,
}

impl WasmStatusCode {
    /// Returns the `u32` ABI status code without `as` casts.
    ///
    /// # Returns
    /// `0..=7` status discriminant.
    #[must_use]
    pub const fn code(self) -> u32 {
        match self {
            Self::Ok => 0,
            Self::InvalidHandle => 1,
            Self::SyntaxOrSemaError => 2,
            Self::RuntimeError => 3,
            Self::CodegenError => 4,
            Self::MemoryLimitExceeded => 5,
            Self::InvalidUtf8 => 6,
            Self::BundleCorrupt => 7,
        }
    }
}

/// Stable `u32` R value type tag returned by [`rook_wasm_val_type_tag`].
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WasmValueTag {
    /// Invalid session or value handle (`0`).
    Invalid = 0,
    /// R `NULL` (`1`).
    Null = 1,
    /// R `logical` vector (`2`).
    Logical = 2,
    /// R `integer` vector (`3`).
    Integer = 3,
    /// R `double` (`numeric`) vector (`4`).
    Double = 4,
    /// R `character` vector (`5`).
    Character = 5,
    /// R `raw` byte vector (`6`).
    Raw = 6,
    /// R `complex` vector (`7`).
    Complex = 7,
    /// R `list`, `closure`, `environment`, `language`, or `S4` object (`8`).
    Composite = 8,
}

impl WasmValueTag {
    /// Returns the `u32` ABI discriminant without `as` casts.
    ///
    /// # Returns
    /// `0..=8` integer tag.
    #[must_use]
    pub const fn code(self) -> u32 {
        match self {
            Self::Invalid => 0,
            Self::Null => 1,
            Self::Logical => 2,
            Self::Integer => 3,
            Self::Double => 4,
            Self::Character => 5,
            Self::Raw => 6,
            Self::Complex => 7,
            Self::Composite => 8,
        }
    }
}
/// Safe aligned linear-memory backing storage for a [`WasmHostBuffer`].
#[derive(Debug)]
enum AlignedBacking {
    /// 1-byte aligned byte vector.
    Bytes(
        /// Backing byte slice.
        Vec<u8>,
    ),
    /// 8-byte aligned 64-bit word vector (`align_pow2` in `2..=8`).
    Words64(
        /// Backing 64-bit words.
        Vec<u64>,
    ),
}

/// Pinned linear-memory byte buffer managed by [`WasmBridgeState::buffers`].
#[derive(Debug)]
struct WasmHostBuffer {
    /// Logical byte length requested by caller or produced by `rook-wasm`.
    byte_len: u32,
    /// Backing storage.
    backing: AlignedBacking,
}

impl WasmHostBuffer {
    /// Wraps an existing `Vec<u8>` output payload into a [`WasmHostBuffer`].
    ///
    /// # Arguments
    /// * `bytes` - Owned payload bytes.
    ///
    /// # Returns
    /// Initialized [`WasmHostBuffer`].
    fn from_vec(bytes: Vec<u8>) -> Self {
        let byte_len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        Self {
            byte_len,
            backing: AlignedBacking::Bytes(bytes),
        }
    }

    /// Allocates a zero-initialized [`WasmHostBuffer`] of `byte_len` with power-of-two `align_pow2` (`1..=8`).
    ///
    /// # Arguments
    /// * `byte_len` - Logical byte length (`<= MAX_WASM_SINGLE_BUF_BYTES`).
    /// * `align_pow2` - Power-of-two alignment (`1`, `2`, `4`, or `8`).
    ///
    /// # Returns
    /// `Some(WasmHostBuffer)` when within limits and valid alignment, else `None`.
    fn alloc_aligned(byte_len: u32, align_pow2: u32) -> Option<Self> {
        if byte_len > MAX_WASM_SINGLE_BUF_BYTES
            || align_pow2 == 0
            || align_pow2 > 8
            || !align_pow2.is_power_of_two()
        {
            return None;
        }
        let n = usize::try_from(byte_len).unwrap_or(0);
        let backing = if align_pow2 == 1 {
            AlignedBacking::Bytes(vec![0_u8; n.max(1)])
        } else {
            let words = n.saturating_add(7).wrapping_shr(3).max(1);
            AlignedBacking::Words64(vec![0_u64; words])
        };
        Some(Self { byte_len, backing })
    }

    /// Returns the mutable base `*mut u8` pointer in linear memory.
    ///
    /// # Returns
    /// Non-null linear-memory byte pointer.
    #[allow(clippy::missing_const_for_fn)]
    fn as_mut_ptr(&mut self) -> *mut u8 {
        match &mut self.backing {
            AlignedBacking::Bytes(v) => v.as_mut_ptr(),
            AlignedBacking::Words64(w) => w.as_mut_ptr().cast::<u8>(),
        }
    }

    /// Borrows the logical `0..self.byte_len` byte slice.
    ///
    /// # Returns
    /// Exact byte slice of length `self.byte_len`.
    fn as_slice(&self) -> &[u8] {
        let len = usize::try_from(self.byte_len).unwrap_or(0);
        match &self.backing {
            AlignedBacking::Bytes(v) => v.get(..len).unwrap_or(v.as_slice()),
            AlignedBacking::Words64(w) => {
                let total_bytes = w.len().saturating_mul(8);
                let ptr = w.as_ptr().cast::<u8>();
                // SAFETY: `Vec<u64>` owns `total_bytes` initialized bytes at `ptr`.
                let full = unsafe { core::slice::from_raw_parts(ptr, total_bytes) };
                full.get(..len).unwrap_or(full)
            }
        }
    }
}

/// Per-session state isolating `.GlobalEnv`, `RtHeap`, evaluated value handles, and last diagnostic.
struct WasmSessionSlot {
    /// Active R 4.x interpreter session.
    session: RSession,
    /// Companion runtime heap for scratch pool accounting.
    rt_heap: RtHeap,
    /// Source map retaining virtual scripts for multi-span diagnostic rendering.
    smap: SourceMap,
    /// Monotonic script counter for `<wasm:N>` virtual filenames.
    eval_seq: u64,
    /// Generational value arena holding evaluated [`RVal`] handles.
    values: GenerationalArena<RVal>,
    /// Last recorded `DiagnosticCode` string (e.g., `"E0101"`).
    last_error_code: String,
    /// Last rendered multi-span diagnostic text.
    last_error_rendered: String,
}

impl WasmSessionSlot {
    /// Constructs a fresh [`WasmSessionSlot`].
    ///
    /// # Returns
    /// Initialized session slot.
    fn new() -> Self {
        Self {
            session: RSession::default(),
            rt_heap: RtHeap::new(),
            smap: SourceMap::new(),
            eval_seq: 0,
            values: GenerationalArena::new("value"),
            last_error_code: String::new(),
            last_error_rendered: String::new(),
        }
    }

    /// Records `err` into `last_error_code` and `last_error_rendered` and maps it to [`WasmStatusCode`].
    ///
    /// # Arguments
    /// * `err` - [`RookError`] encountered during evaluation or compilation.
    ///
    /// # Returns
    /// Corresponding [`WasmStatusCode`].
    fn record_error(&mut self, err: &RookError) -> WasmStatusCode {
        err.code().as_str().clone_into(&mut self.last_error_code);
        self.last_error_rendered = render_diagnostic(err, &self.smap);
        classify_error_status(err)
    }
}

/// Maps any [`RookError`] variant to its ABI [`WasmStatusCode`].
///
/// # Arguments
/// * `err` - Reference to [`RookError`].
///
/// # Returns
/// Categorized [`WasmStatusCode`].
#[must_use]
pub const fn classify_error_status(err: &RookError) -> WasmStatusCode {
    match err {
        RookError::WasmInvalidHandle { .. } => WasmStatusCode::InvalidHandle,
        RookError::WasmMemoryLimitExceeded { .. }
        | RookError::SourceFileTooLarge { .. }
        | RookError::SourceMapCapacityExceeded { .. }
        | RookError::SymbolTableCapacityExceeded { .. } => WasmStatusCode::MemoryLimitExceeded,
        RookError::AotBundleCorrupt { .. } => WasmStatusCode::BundleCorrupt,
        RookError::Ir { .. }
        | RookError::Codegen { .. }
        | RookError::WasmModuleInvalid { .. }
        | RookError::UnsupportedTargetSpec { .. } => WasmStatusCode::CodegenError,
        RookError::LexerUnexpectedCharacter { .. }
        | RookError::LexerUnterminatedLiteral { .. }
        | RookError::LexerMalformedLiteral { .. }
        | RookError::ParserUnexpectedToken { .. }
        | RookError::ParserMismatchedDelimiter { .. }
        | RookError::ParserInvalidAssignmentTarget { .. }
        | RookError::UnparserRoundTripMismatch { .. }
        | RookError::Sema { .. }
        | RookError::PipeExtractionInvalid { .. }
        | RookError::StrictR46AntiPattern { .. }
        | RookError::FeatureRequiresNewerRVersion { .. } => WasmStatusCode::SyntaxOrSemaError,
        RookError::InvalidSpanBounds { .. }
        | RookError::SpanFileMismatch { .. }
        | RookError::SourceOffsetOutOfBounds { .. }
        | RookError::SourceNotCharBoundary { .. }
        | RookError::UnknownFileId { .. }
        | RookError::UnknownSymbolId { .. }
        | RookError::Runtime { .. }
        | RookError::RecursionDepthExceeded { .. }
        | RookError::LapackBackend { .. }
        | RookError::WasmUnsupportedOperation { .. }
        | RookError::WasmRuntimeExecFailed { .. }
        | RookError::Io(_)
        | RookError::NativeKernelAbi { .. }
        | RookError::ToolQualityGate { .. }
        | RookError::LitDirective { .. }
        | RookError::LitCheckFailure { .. }
        | RookError::BenchmarkCliUsage { .. }
        | RookError::BenchmarkJsonParse { .. }
        | RookError::BenchmarkProcessFailed { .. }
        | RookError::BenchmarkParityMismatch { .. }
        | RookError::MsvcToolchainNotFound { .. }
        | RookError::WindowsSdkIncomplete { .. }
        | RookError::PeLinkerFailed { .. }
        | RookError::PgoWorkflowFailed { .. }
        | RookError::WasmToolchainNotFound { .. }
        | RookError::WasiSdkIncomplete { .. }
        | RookError::WasmLinkerFailed { .. }
        | RookError::WasmOptFailed { .. }
        | RookError::WitContractViolation { .. }
        | RookError::DeclareConstraintMismatch { .. }
        | RookError::TailcallNonCallable { .. }
        | RookError::DataFrameRowLengthMismatch { .. }
        | RookError::TemporalParseInvalid { .. }
        | RookError::EncodingConversionFailed { .. }
        | RookError::RegexPatternInvalid { .. }
        | RookError::InvalidRngSeedState { .. }
        | RookError::DistributionDomainError { .. }
        | RookError::OptimizerNonConvergence { .. }
        | RookError::SingularModelMatrix { .. }
        | RookError::ConnectionClosedOrInvalid { .. }
        | RookError::ConnectionModeViolation { .. }
        | RookError::CsvMalformedRecord { .. }
        | RookError::RdsFormatCorrupt { .. }
        | RookError::RdsUnsupportedVersion { .. }
        | RookError::PackageNotFound { .. }
        | RookError::NamespaceExportMissing { .. }
        | RookError::NamespaceCycleDetected { .. }
        | RookError::NamespaceSealedMutation { .. }
        | RookError::FfiStaleOrInvalidHandle { .. }
        | RookError::DynLibLoadFailed { .. }
        | RookError::NoActiveGraphicsDevice { .. }
        | RookError::GraphicsViewportInvalid { .. }
        | RookError::SparseDimensionMismatch { .. }
        | RookError::ParallelWorkerFault { .. }
        | RookError::DebuggerCommandInvalid { .. }
        | RookError::ProfilerAlreadyActive { .. }
        | RookError::RdSyntaxInvalid { .. }
        | RookError::LspProtocolError { .. } => WasmStatusCode::RuntimeError,
    }
}

/// Top-level thread-local bridge state owning sessions, host buffers, virtual filesystem, and clock.
struct WasmBridgeState {
    /// Generational session arena.
    sessions: GenerationalArena<WasmSessionSlot>,
    /// Generational linear-memory buffer arena.
    buffers: GenerationalArena<WasmHostBuffer>,
    /// Generational checkpointing step-debugger session arena.
    debug_sessions: GenerationalArena<crate::showcase::WasmDebugSession>,
    /// Pointer-address-to-`WasmBufferId` lookup table for `passglass_alloc` / `passglass_free`.
    passglass_ptr_map: std::collections::BTreeMap<usize, u32>,
    /// Active `WasmBufferId` holding the latest `passglass_*_json` UTF-8 response payload.
    passglass_result_buf: Option<u32>,
    /// Mounted virtual filesystem.
    vfs: MemoryVfs,
    /// Injectable monotonic clock.
    clock: HostClockState,
    /// Active live-slot ceiling applied to new session value arenas.
    max_arena_slots: usize,
}

impl WasmBridgeState {
    /// Constructs a fresh [`WasmBridgeState`].
    ///
    /// # Returns
    /// Initialized state.
    fn new() -> Self {
        Self {
            sessions: GenerationalArena::new("session"),
            buffers: GenerationalArena::new("buffer"),
            debug_sessions: GenerationalArena::new("debug_session"),
            passglass_ptr_map: std::collections::BTreeMap::new(),
            passglass_result_buf: None,
            vfs: MemoryVfs::new(),
            clock: HostClockState::default(),
            max_arena_slots: DEFAULT_MAX_ARENA_SLOTS,
        }
    }

    /// Replaces the active `passglass_result_buf` in `self.buffers`, freeing any prior result buffer.
    ///
    /// # Arguments
    /// * `bytes` - UTF-8 JSON response bytes.
    ///
    /// # Returns
    /// `true` when stored cleanly, or `false` when `self.buffers` reached `max_slots`.
    fn replace_passglass_result(&mut self, bytes: Vec<u8>) -> bool {
        if let Some(prev_id) = self.passglass_result_buf.take() {
            let _ = self.buffers.remove(prev_id);
        }
        match self.buffers.insert(WasmHostBuffer::from_vec(bytes)) {
            Ok(nz) => {
                self.passglass_result_buf = Some(nz.get());
                true
            }
            Err(_) => false,
        }
    }

    /// Reads a UTF-8 string out of `buf_id`.
    ///
    /// # Arguments
    /// * `buf_id` - Raw buffer handle.
    ///
    /// # Returns
    /// Owned `String` when `buf_id` is live and valid UTF-8.
    ///
    /// # Errors
    /// Returns [`WasmStatusCode::InvalidHandle`] or [`WasmStatusCode::InvalidUtf8`] on failure.
    fn read_utf8_buf(&self, buf_id: u32) -> Result<String, WasmStatusCode> {
        let buf = self
            .buffers
            .get(buf_id)
            .map_err(|_| WasmStatusCode::InvalidHandle)?;
        core::str::from_utf8(buf.as_slice())
            .map(ToOwned::to_owned)
            .map_err(|_| WasmStatusCode::InvalidUtf8)
    }

    /// Allocates a new output buffer containing `bytes` and writes its handle into `*out_buf_id`.
    ///
    /// # Arguments
    /// * `bytes` - Payload bytes.
    /// * `out_buf_id` - Valid non-null output handle pointer.
    ///
    /// # Returns
    /// [`WasmStatusCode::Ok`] or [`WasmStatusCode::MemoryLimitExceeded`].
    unsafe fn store_output_buf(&mut self, bytes: Vec<u8>, out_buf_id: *mut u32) -> WasmStatusCode {
        let Ok(handle) = self.buffers.insert(WasmHostBuffer::from_vec(bytes)) else {
            return WasmStatusCode::MemoryLimitExceeded;
        };
        // SAFETY: Caller verified `!out_buf_id.is_null()` and valid writable `u32` slot.
        unsafe { *out_buf_id = handle.get() };
        WasmStatusCode::Ok
    }
}

/// Raw pointer to a [`RefCell<WasmBridgeState>`] pinned exclusively to its creating [`std::thread::ThreadId`].
#[derive(Clone, Copy)]
struct ThreadPinnedBridge(
    /// Heap-pinned per-thread [`RefCell<WasmBridgeState>`].
    *mut RefCell<WasmBridgeState>,
);

// SAFETY: Every `ThreadPinnedBridge` entry in `PerThreadBridgeRegistry` is keyed by its creating
// `ThreadId` and is only ever dereferenced by that exact thread, ensuring `!Send` `Rc` values inside
// `WasmBridgeState` never cross thread boundaries.
unsafe impl Send for ThreadPinnedBridge {}

/// Per-thread [`WasmBridgeState`] registry providing `.with(...)` ergonomics without `std::thread_local!`.
struct PerThreadBridgeRegistry {
    /// Synchronized `(ThreadId, ThreadPinnedBridge)` table (`len == 1` on single-threaded WASM).
    entries: Mutex<Vec<(std::thread::ThreadId, ThreadPinnedBridge)>>,
}

impl PerThreadBridgeRegistry {
    /// Resolves the calling thread's isolated [`RefCell<WasmBridgeState>`].
    ///
    /// # Returns
    /// Thread-pinned reference to [`RefCell<WasmBridgeState>`].
    fn current_cell(&self) -> &'static RefCell<WasmBridgeState> {
        let tid = std::thread::current().id();
        let pinned = {
            let mut guard = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .iter()
                .find_map(|&(id, ptr)| (id == tid).then_some(ptr))
                .unwrap_or_else(|| {
                    let created = ThreadPinnedBridge(Box::into_raw(Box::new(RefCell::new(
                        WasmBridgeState::new(),
                    ))));
                    guard.push((tid, created));
                    created
                })
        };
        // SAFETY: `pinned.0` was allocated on `tid`, lives for `'static`, and is never accessed from another thread.
        unsafe { &*pinned.0 }
    }

    /// Invokes `f` with the calling thread's isolated [`RefCell<WasmBridgeState>`].
    ///
    /// # Arguments
    /// * `f` - Closure receiving `&RefCell<WasmBridgeState>`.
    ///
    /// # Returns
    /// Value returned by `f`.
    fn with<R>(&self, f: impl FnOnce(&RefCell<WasmBridgeState>) -> R) -> R {
        f(self.current_cell())
    }
}

/// Per-thread WASM bridge registry instance.
static BRIDGE: PerThreadBridgeRegistry = PerThreadBridgeRegistry {
    entries: Mutex::new(Vec::new()),
};

/// Materializes lazy `RVal::CompactSeq` values into eager `RVal::Atomic` storage for zero-copy WASM views.
///
/// # Arguments
/// * `val` - Evaluated [`RVal`].
///
/// # Returns
/// Materialized [`RVal`].
///
/// # Errors
/// Propagates any [`materialize_compact_storage`] error.
fn materialize_eval_rval(val: RVal) -> RookResult<RVal> {
    if let RVal::CompactSeq(ref desc, mode, ref attrs) = val {
        materialize_compact_storage(desc, mode).map(|storage| {
            RVal::Atomic(Rc::new(VecBox::with_no_na(
                storage,
                (**attrs).clone(),
                true,
            )))
        })
    } else {
        Ok(val)
    }
}

/// Configures the maximum live-slot ceiling across session, buffer, and value arenas (`0` restores `1_048_576`).
///
/// # Arguments
/// * `max_slots` - Maximum simultaneously live handles per arena (`0` resets to [`DEFAULT_MAX_ARENA_SLOTS`]).
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_set_max_arena_slots(max_slots: u32) {
    let raw_cap = if max_slots == 0 {
        DEFAULT_MAX_ARENA_SLOTS
    } else {
        usize::try_from(max_slots).unwrap_or(DEFAULT_MAX_ARENA_SLOTS)
    };
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.sessions.set_max_slots(raw_cap);
        st.buffers.set_max_slots(raw_cap);
        st.debug_sessions.set_max_slots(raw_cap);
        st.max_arena_slots = raw_cap.min(DEFAULT_MAX_ARENA_SLOTS);
        st.sessions
            .for_each_live_mut(|slot| slot.values.set_max_slots(raw_cap));
    });
}

/// Converts a raw `u8` optimization level (`0..=3`) into [`OptLevel`] and [`OptLevelTag`].
///
/// # Arguments
/// * `raw` - Optimization level integer (`0..=3`, clamped to `O3` for `>= 3`).
///
/// # Returns
/// Pair `(OptLevel, OptLevelTag)`.
const fn decode_opt_u8(raw: u8) -> (OptLevel, OptLevelTag) {
    match raw {
        0 => (OptLevel::O0, OptLevelTag::O0),
        1 => (OptLevel::O1, OptLevelTag::O1),
        2 => (OptLevel::O2, OptLevelTag::O2),
        _ => (OptLevel::O3, OptLevelTag::O3),
    }
}

/// Allocates a zero-initialized linear-memory buffer of `byte_len` bytes aligned to `align_pow2` (`1`, `2`, `4`, `8`).
///
/// # Arguments
/// * `byte_len` - Requested byte capacity (`<= 256 MiB`).
/// * `align_pow2` - Power-of-two byte alignment (`1`, `2`, `4`, or `8`).
///
/// # Returns
/// Non-zero `WasmBufferId` raw handle on success, or `0` on invalid alignment / memory limit (`E0906`).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_buf_alloc(byte_len: u32, align_pow2: u32) -> u32 {
    let Some(slab) = WasmHostBuffer::alloc_aligned(byte_len, align_pow2) else {
        return 0;
    };
    BRIDGE.with(|cell| {
        cell.borrow_mut()
            .buffers
            .insert(slab)
            .map_or(0, core::num::NonZeroU32::get)
    })
}

/// Returns the mutable linear-memory pointer for `buf_id` (`null` on invalid handle).
///
/// # Arguments
/// * `buf_id` - Raw `WasmBufferId` handle.
///
/// # Returns
/// Linear-memory `*mut u8` pointer, or `null` if `buf_id` is invalid.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_buf_ptr(buf_id: u32) -> *mut u8 {
    BRIDGE.with(|cell| {
        cell.borrow_mut()
            .buffers
            .get_mut(buf_id)
            .map_or(core::ptr::null_mut(), WasmHostBuffer::as_mut_ptr)
    })
}

/// Returns the logical byte length of `buf_id` (`0` on invalid handle).
///
/// # Arguments
/// * `buf_id` - Raw `WasmBufferId` handle.
///
/// # Returns
/// Byte length of `buf_id`.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_buf_len(buf_id: u32) -> u32 {
    BRIDGE.with(|cell| cell.borrow().buffers.get(buf_id).map_or(0, |b| b.byte_len))
}

/// Frees a linear-memory buffer handle (`buf_id`) and advances its slot generation.
///
/// # Arguments
/// * `buf_id` - Raw `WasmBufferId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_buf_free(buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        if cell.borrow_mut().buffers.remove(buf_id).is_ok() {
            WasmStatusCode::Ok
        } else {
            WasmStatusCode::InvalidHandle
        }
    })
}

/// Creates a fresh, isolated R 4.x evaluation session and returns its non-zero `WasmSessionId`.
///
/// # Returns
/// Non-zero `WasmSessionId` raw handle (`0` only if `> 1_048_576` sessions are simultaneously live).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_new() -> u32 {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let mut slot = WasmSessionSlot::new();
        slot.values.set_max_slots(st.max_arena_slots);
        st.sessions
            .insert(slot)
            .map_or(0, core::num::NonZeroU32::get)
    })
}

/// Resets `sess_id` back to a clean `.GlobalEnv`, clearing stored values and diagnostics.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_reset(sess_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        *slot = WasmSessionSlot::new();
        WasmStatusCode::Ok
    })
}

/// Frees `sess_id` and bumps its arena slot generation.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_free(sess_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        if cell.borrow_mut().sessions.remove(sess_id).is_ok() {
            WasmStatusCode::Ok
        } else {
            WasmStatusCode::InvalidHandle
        }
    })
}

/// Returns the estimated live heap footprint in bytes for `sess_id` (`0` on invalid handle).
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
///
/// # Returns
/// Estimated heap byte usage.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_heap_bytes(sess_id: u32) -> u64 {
    BRIDGE.with(|cell| {
        cell.borrow()
            .sessions
            .get(sess_id)
            .map_or(0, |s| s.session.estimated_heap_bytes())
    })
}

/// Releases reusable scratch slabs and excess buffer capacity inside `sess_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_session_trim_memory(sess_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        slot.session.trim_scratch_pools();
        slot.rt_heap.trim_scratch_pools();
        WasmStatusCode::Ok
    })
}

/// Evaluates UTF-8 R source in `src_buf_id` inside `sess_id`, writing the resulting `WasmValueId` to `*out_val_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source code.
/// * `out_val_id` - Non-null pointer receiving the new `WasmValueId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success, or categorized error code (recording diagnostics on `sess_id`).
///
/// # Safety
/// When non-null, `out_val_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_eval_utf8(
    sess_id: u32,
    src_buf_id: u32,
    out_val_id: *mut u32,
) -> WasmStatusCode {
    if out_val_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let raw_src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let expanded_res = st.vfs.expand_virtual_source_directives(&raw_src);
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let expanded = match expanded_res {
            Ok(s) => s,
            Err(err) => return slot.record_error(&err),
        };
        slot.eval_seq = slot.eval_seq.saturating_add(1);
        let vname = format!("<wasm:{}>", slot.eval_seq);
        let eval_res = slot
            .smap
            .add_virtual_file(vname, expanded.clone())
            .and_then(|file_id| slot.session.eval_source(file_id, &expanded))
            .and_then(|out| materialize_eval_rval(out.value));
        match eval_res {
            Ok(val) => {
                let Ok(vid) = slot.values.insert(val) else {
                    return WasmStatusCode::MemoryLimitExceeded;
                };
                // SAFETY: Caller upholds non-null writable `out_val_id`.
                unsafe { *out_val_id = vid.get() };
                WasmStatusCode::Ok
            }
            Err(err) => slot.record_error(&err),
        }
    })
}

/// Evaluates a serialized `.rookb` (`ROOKAOT\x02`) bundle in `bundle_buf_id` inside `sess_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `bundle_buf_id` - Raw `WasmBufferId` holding `.rookb` bytes.
/// * `out_val_id` - Non-null pointer receiving the new `WasmValueId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success, or [`WasmStatusCode::BundleCorrupt`] / [`WasmStatusCode::RuntimeError`].
///
/// # Safety
/// When non-null, `out_val_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_eval_rookb(
    sess_id: u32,
    bundle_buf_id: u32,
    out_val_id: *mut u32,
) -> WasmStatusCode {
    if out_val_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let Ok(bundle_buf) = st.buffers.get(bundle_buf_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let bytes = bundle_buf.as_slice().to_vec();
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        match slot.session.eval_prelowered_bundle(&bytes) {
            Ok(out) => {
                let Ok(vid) = slot.values.insert(out.value) else {
                    return WasmStatusCode::MemoryLimitExceeded;
                };
                // SAFETY: Caller upholds non-null writable `out_val_id`.
                unsafe { *out_val_id = vid.get() };
                WasmStatusCode::Ok
            }
            Err(err) => slot.record_error(&err),
        }
    })
}

/// Compiles UTF-8 R source in `src_buf_id` into a portable `.rookb` (`ROOKAOT\x02`) byte buffer.
///
/// # Arguments
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source.
/// * `opt_level` - Optimization tier (`0..=3`).
/// * `out_buf_id` - Non-null pointer receiving the newly allocated `.rookb` `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success, or categorized syntax/memory error.
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_compile_rookb(
    src_buf_id: u32,
    opt_level: u8,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let mut smap = SourceMap::new();
        let (_, tag) = decode_opt_u8(opt_level);
        let bundle_res = smap
            .add_virtual_file("<rookb>", src.clone())
            .and_then(|fid| PreloweredBundle::compile_source(fid, &src, tag));
        match bundle_res {
            Ok(bundle) => {
                // SAFETY: `out_buf_id` was checked non-null above.
                unsafe { st.store_output_buf(bundle.encode(), out_buf_id) }
            }
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Compiles UTF-8 R source into a validated WebAssembly `SIMD128` / `Relaxed-SIMD` binary module (`.wasm`).
///
/// # Arguments
/// * `src` - UTF-8 R source text.
/// * `opt` - [`OptLevel`] (`O0`..`O3`).
/// * `relaxed_simd` - `true` to enable `+relaxed-simd,+tail-call`.
///
/// # Returns
/// Encoded `.wasm` module bytes.
///
/// # Errors
/// Propagates frontend, IR, or WebAssembly lowering/validation errors.
pub fn compile_r_source_to_wasm_bytes(
    src: &str,
    opt: OptLevel,
    relaxed_simd: bool,
) -> RookResult<Vec<u8>> {
    let mut smap = SourceMap::new();
    let mut interner = SymbolInterner::new();
    let cpu = if relaxed_simd {
        "relaxed-simd"
    } else {
        "simd128"
    };
    smap.add_virtual_file("<wasm-jit>", src.to_owned())
        .and_then(|fid| {
            TargetConfig::from_cli_overrides(
                Some("wasm32-unknown-unknown"),
                Some(cpu),
                CrtLinkage::DynamicMd,
            )
            .map(|target| (fid, CodegenContext::from_validated_target(target, opt)))
        })
        .and_then(|(fid, ctx)| {
            parse_source(fid, src, &mut interner)
                .and_then(|ast| analyze_module(Unresolved::new(ast), &mut interner))
                .and_then(|sema| lower_sema_module(&sema, &mut interner))
                .and_then(optimize_hlrir)
                .and_then(|hl| {
                    if opt >= OptLevel::O2 {
                        scalarize_small_vectors(hl)
                    } else {
                        Ok(hl)
                    }
                })
                .and_then(|hl_sc| bufferize_hlrir(&hl_sc, &mut interner))
                .and_then(optimize_rir)
                .and_then(|rir| lower_rir_to_mlir(&ctx, &rir, &interner))
                .and_then(|mlir| run_mlir_passes(&ctx, &mlir))
                .and_then(|mlir| lower_mlir_to_wasm(&ctx, &mlir))
                .map(|wasm| wasm.encode_binary())
        })
}

/// Compiles UTF-8 R source in `src_buf_id` into a standalone `.wasm` binary module buffer.
///
/// # Arguments
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source.
/// * `opt_level` - Optimization tier (`0..=3`).
/// * `relaxed_simd` - `true` to emit `+relaxed-simd,+tail-call` instructions.
/// * `out_buf_id` - Non-null pointer receiving the `.wasm` `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success, or categorized syntax/codegen error.
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_compile_kernel_wasm(
    src_buf_id: u32,
    opt_level: u8,
    relaxed_simd: bool,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let (opt, _) = decode_opt_u8(opt_level);
        match compile_r_source_to_wasm_bytes(&src, opt, relaxed_simd) {
            Ok(bytes) => {
                // SAFETY: `out_buf_id` was checked non-null above.
                unsafe { st.store_output_buf(bytes, out_buf_id) }
            }
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Canonically formats (or losslessly unparses) UTF-8 R source in `src_buf_id`.
///
/// # Arguments
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source.
/// * `lossless` - `true` for trivia-preserving unparse, `false` for canonical formatting.
/// * `out_buf_id` - Non-null pointer receiving the formatted UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or syntax/handle error.
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_format_utf8(
    src_buf_id: u32,
    lossless: bool,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let mut smap = SourceMap::new();
        let mut interner = SymbolInterner::new();
        let formatted_res = smap
            .add_virtual_file("<fmt>", src.clone())
            .and_then(|fid| parse_source(fid, &src, &mut interner))
            .and_then(|ast| {
                if lossless {
                    Ok(unparse_lossless(&src, &ast))
                } else {
                    unparse_canonical(&ast, &interner)
                }
            });
        match formatted_res {
            Ok(txt) => {
                // SAFETY: `out_buf_id` was checked non-null above.
                unsafe { st.store_output_buf(txt.into_bytes(), out_buf_id) }
            }
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Runs static syntax, lexical scope, purity, and lattice analysis on `src_buf_id`.
///
/// # Arguments
/// * `src_buf_id` - Raw `WasmBufferId` holding UTF-8 R source.
///
/// # Returns
/// [`WasmStatusCode::Ok`] when valid, or [`WasmStatusCode::SyntaxOrSemaError`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_check_utf8(src_buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        let src = match st.read_utf8_buf(src_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let mut smap = SourceMap::new();
        let mut interner = SymbolInterner::new();
        match smap
            .add_virtual_file("<check>", src.clone())
            .and_then(|fid| parse_source(fid, &src, &mut interner))
            .and_then(|ast| analyze_module(Unresolved::new(ast), &mut interner))
        {
            Ok(_) => WasmStatusCode::Ok,
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Allocates an R `double` vector of `len` elements directly in `sess_id`'s `.GlobalEnv` under
/// `name_buf_id` and returns its contiguous `*mut f64` linear-memory pointer for zero-copy JS filling.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `name_buf_id` - Raw `WasmBufferId` holding the UTF-8 R variable name.
/// * `len` - Element count (`<= 33_554_432` doubles = `256 MiB`).
/// * `no_na_hint` - Initial `no_na` invariant hint.
/// * `out_write_ptr` - Non-null pointer receiving the contiguous `*mut f64` data address.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success.
///
/// # Safety
/// When non-null, `out_write_ptr` must point to a valid, aligned, writable `*mut f64` slot.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_bind_f64_vec(
    sess_id: u32,
    name_buf_id: u32,
    len: u32,
    no_na_hint: bool,
    out_write_ptr: *mut *mut f64,
) -> WasmStatusCode {
    if out_write_ptr.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    if len > MAX_WASM_SINGLE_BUF_BYTES.wrapping_shr(3) {
        return WasmStatusCode::MemoryLimitExceeded;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let name = match st.read_utf8_buf(name_buf_id) {
            Ok(s) if !s.trim().is_empty() => s,
            Ok(_) => return WasmStatusCode::SyntaxOrSemaError,
            Err(code) => return code,
        };
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let n = usize::try_from(len).unwrap_or(0);
        let mut vec = vec![RDouble::ZERO; n];
        let ptr = if vec.is_empty() {
            core::ptr::NonNull::<f64>::dangling().as_ptr()
        } else {
            vec.as_mut_ptr().cast::<f64>()
        };
        let rval = RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(vec),
            RAttrs::default(),
            no_na_hint,
        )));
        slot.session.vm.set_var(Vm::GLOBAL_ENV, name, rval);
        // SAFETY: Caller upholds non-null writable `out_write_ptr`.
        unsafe { *out_write_ptr = ptr };
        WasmStatusCode::Ok
    })
}

/// Scans a bound `.GlobalEnv` `double` vector via `SIMD128` `has_na_or_nan_f64` to update its `no_na` flag.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `name_buf_id` - Raw `WasmBufferId` holding the UTF-8 R variable name.
///
/// # Returns
/// [`WasmStatusCode::Ok`] when found and verified, or [`WasmStatusCode::RuntimeError`] / [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_finalize_f64_vec(sess_id: u32, name_buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let name = match st.read_utf8_buf(name_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let Some(rook_eval::vm::VarSlot::Eager(RVal::Atomic(rc_box))) = slot
            .session
            .vm
            .envs
            .get_mut(2)
            .and_then(|env| env.bindings.get_mut(&name))
        else {
            return WasmStatusCode::RuntimeError;
        };
        let Some(vbox) = Rc::get_mut(rc_box) else {
            return WasmStatusCode::Ok;
        };
        let AtomicStorage::Double(ref dbls) = vbox.storage else {
            return WasmStatusCode::RuntimeError;
        };
        // SAFETY: `RDouble` is `#[repr(transparent)]` over `u64` (exact IEEE-754 `f64` layout).
        let raw_f64 =
            unsafe { core::slice::from_raw_parts(dbls.as_ptr().cast::<f64>(), dbls.len()) };
        vbox.all_finite_or_no_na = default_simd128_kernels().prescan_f64_is_no_na(raw_f64);
        WasmStatusCode::Ok
    })
}

/// Allocates an R `integer` vector of `len` elements directly in `sess_id`'s `.GlobalEnv` under
/// `name_buf_id` and returns its contiguous `*mut i32` linear-memory pointer for zero-copy JS filling.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `name_buf_id` - Raw `WasmBufferId` holding the UTF-8 R variable name.
/// * `len` - Element count (`<= 67_108_864` ints = `256 MiB`).
/// * `no_na_hint` - Initial `no_na` invariant hint.
/// * `out_write_ptr` - Non-null pointer receiving the contiguous `*mut i32` data address.
///
/// # Returns
/// [`WasmStatusCode::Ok`] on success.
///
/// # Safety
/// When non-null, `out_write_ptr` must point to a valid, aligned, writable `*mut i32` slot.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_bind_i32_vec(
    sess_id: u32,
    name_buf_id: u32,
    len: u32,
    no_na_hint: bool,
    out_write_ptr: *mut *mut i32,
) -> WasmStatusCode {
    if out_write_ptr.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    if len > MAX_WASM_SINGLE_BUF_BYTES.wrapping_shr(2) {
        return WasmStatusCode::MemoryLimitExceeded;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let name = match st.read_utf8_buf(name_buf_id) {
            Ok(s) if !s.trim().is_empty() => s,
            Ok(_) => return WasmStatusCode::SyntaxOrSemaError,
            Err(code) => return code,
        };
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let n = usize::try_from(len).unwrap_or(0);
        let mut vec = vec![RInteger::ZERO; n];
        let ptr = if vec.is_empty() {
            core::ptr::NonNull::<i32>::dangling().as_ptr()
        } else {
            vec.as_mut_ptr().cast::<i32>()
        };
        let rval = RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Integer(vec),
            RAttrs::default(),
            no_na_hint,
        )));
        slot.session.vm.set_var(Vm::GLOBAL_ENV, name, rval);
        // SAFETY: Caller upholds non-null writable `out_write_ptr`.
        unsafe { *out_write_ptr = ptr };
        WasmStatusCode::Ok
    })
}

/// Returns the [`WasmValueTag`] (`0..=8`) of `val_id` inside `sess_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// `WasmValueTag` `u32` (`0` if either handle is invalid).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_type_tag(sess_id: u32, val_id: u32) -> u32 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        let Ok(slot) = st.sessions.get(sess_id) else {
            return WasmValueTag::Invalid.code();
        };
        let Ok(val) = slot.values.get(val_id) else {
            return WasmValueTag::Invalid.code();
        };
        let tag = match val {
            RVal::Null => WasmValueTag::Null,
            RVal::Atomic(vb) => match vb.storage {
                AtomicStorage::Logical(_) => WasmValueTag::Logical,
                AtomicStorage::Integer(_) => WasmValueTag::Integer,
                AtomicStorage::Double(_) => WasmValueTag::Double,
                AtomicStorage::Character(_) => WasmValueTag::Character,
                AtomicStorage::Raw(_) => WasmValueTag::Raw,
                AtomicStorage::Complex(_) => WasmValueTag::Complex,
            },
            RVal::MissingArg
            | RVal::CompactSeq(_, _, _)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Symbol(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => WasmValueTag::Composite,
        };
        tag.code()
    })
}

/// Returns the logical element length of `val_id` inside `sess_id` (`0` on invalid handle or `NULL`).
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// Element count as `u64`.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_len(sess_id: u32, val_id: u32) -> u64 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        st.sessions
            .get(sess_id)
            .and_then(|s| s.values.get(val_id))
            .map_or(0, RVal::r_len_u64)
    })
}

/// Returns a zero-copy read-only `*const f64` linear-memory pointer into an R `double` vector `val_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// Contiguous `*const f64` pointer, or `null` if `val_id` is invalid, empty, or not `double`.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_f64_ptr(sess_id: u32, val_id: u32) -> *const f64 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        let Ok(val) = st.sessions.get(sess_id).and_then(|s| s.values.get(val_id)) else {
            return core::ptr::null();
        };
        if let RVal::Atomic(vb) = val
            && let AtomicStorage::Double(ref v) = vb.storage
            && !v.is_empty()
        {
            v.as_ptr().cast::<f64>()
        } else {
            core::ptr::null()
        }
    })
}

/// Returns a zero-copy read-only `*const i32` linear-memory pointer into an R `integer` vector `val_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// Contiguous `*const i32` pointer, or `null` if `val_id` is invalid, empty, or not `integer`.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_i32_ptr(sess_id: u32, val_id: u32) -> *const i32 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        let Ok(val) = st.sessions.get(sess_id).and_then(|s| s.values.get(val_id)) else {
            return core::ptr::null();
        };
        if let RVal::Atomic(vb) = val
            && let AtomicStorage::Integer(ref v) = vb.storage
            && !v.is_empty()
        {
            v.as_ptr().cast::<i32>()
        } else {
            core::ptr::null()
        }
    })
}

/// Formats `val_id` using R 4.x `print()` formatting into a newly allocated UTF-8 `WasmBufferId`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
/// * `out_buf_id` - Non-null pointer receiving the formatted UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_val_format_utf8(
    sess_id: u32,
    val_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let formatted = {
            let Ok(val) = st.sessions.get(sess_id).and_then(|s| s.values.get(val_id)) else {
                return WasmStatusCode::InvalidHandle;
            };
            format_rval_for_print(val)
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(formatted.into_bytes(), out_buf_id) }
    })
}

/// Releases `val_id` inside `sess_id` and bumps its value-arena generation.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `val_id` - Raw `WasmValueId` handle.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_val_free(sess_id: u32, val_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let Ok(slot) = st.sessions.get_mut(sess_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        if slot.values.remove(val_id).is_ok() {
            WasmStatusCode::Ok
        } else {
            WasmStatusCode::InvalidHandle
        }
    })
}

/// Drains captured UTF-8 `stdout` from `sess_id` into a newly allocated `WasmBufferId`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `out_buf_id` - Non-null pointer receiving the UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_take_stdout(
    sess_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let stdout = {
            let Ok(slot) = st.sessions.get_mut(sess_id) else {
                return WasmStatusCode::InvalidHandle;
            };
            slot.session.take_stdout()
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(stdout.into_bytes(), out_buf_id) }
    })
}

/// Drains the latest `RKCV\x01` `wasmCanvasDevice()` binary scene frame of `sess_id` into `*out_buf_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `out_buf_id` - Non-null pointer receiving the newly allocated binary `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_take_canvas_stream(
    sess_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let stream = {
            let Ok(slot) = st.sessions.get_mut(sess_id) else {
                return WasmStatusCode::InvalidHandle;
            };
            slot.session.take_wasm_canvas_stream()
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(stream, out_buf_id) }
    })
}

/// Copies the last recorded `DiagnosticCode` (`"E0001"`..`"E0910"`) of `sess_id` into `*out_buf_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `out_buf_id` - Non-null pointer receiving the UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_last_error_code(
    sess_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let code = {
            let Ok(slot) = st.sessions.get(sess_id) else {
                return WasmStatusCode::InvalidHandle;
            };
            slot.last_error_code.clone()
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(code.into_bytes(), out_buf_id) }
    })
}

/// Copies the last rendered multi-span diagnostic message of `sess_id` into `*out_buf_id`.
///
/// # Arguments
/// * `sess_id` - Raw `WasmSessionId` handle.
/// * `out_buf_id` - Non-null pointer receiving the UTF-8 `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_last_error_rendered(
    sess_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let rendered = {
            let Ok(slot) = st.sessions.get(sess_id) else {
                return WasmStatusCode::InvalidHandle;
            };
            slot.last_error_rendered.clone()
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(rendered.into_bytes(), out_buf_id) }
    })
}

/// Writes `data_buf_id` into `MemoryVfs` at `path_buf_id`.
///
/// # Arguments
/// * `path_buf_id` - Raw `WasmBufferId` holding UTF-8 virtual path.
/// * `data_buf_id` - Raw `WasmBufferId` holding file contents.
///
/// # Returns
/// [`WasmStatusCode::Ok`], [`WasmStatusCode::InvalidHandle`], [`WasmStatusCode::InvalidUtf8`], or [`WasmStatusCode::RuntimeError`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_vfs_write(path_buf_id: u32, data_buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let path = match st.read_utf8_buf(path_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let Ok(data_buf) = st.buffers.get(data_buf_id) else {
            return WasmStatusCode::InvalidHandle;
        };
        let payload = data_buf.as_slice().to_vec();
        match st.vfs.write_file(&path, payload) {
            Ok(()) => WasmStatusCode::Ok,
            Err(err) => classify_error_status(&err),
        }
    })
}

/// Reads the virtual file at `path_buf_id` from `MemoryVfs` into `*out_buf_id`.
///
/// # Arguments
/// * `path_buf_id` - Raw `WasmBufferId` holding UTF-8 virtual path.
/// * `out_buf_id` - Non-null pointer receiving the file's `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or error code if missing/invalid.
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_vfs_read(
    path_buf_id: u32,
    out_buf_id: *mut u32,
) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let path = match st.read_utf8_buf(path_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        let bytes = match st.vfs.read_file(&path) {
            Ok(b) => b.to_vec(),
            Err(err) => return classify_error_status(&err),
        };
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(bytes, out_buf_id) }
    })
}

/// Removes the virtual file at `path_buf_id` from `MemoryVfs`.
///
/// # Arguments
/// * `path_buf_id` - Raw `WasmBufferId` holding UTF-8 virtual path.
///
/// # Returns
/// [`WasmStatusCode::Ok`] if removed, [`WasmStatusCode::RuntimeError`] if absent or empty path.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_vfs_remove(path_buf_id: u32) -> WasmStatusCode {
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let path = match st.read_utf8_buf(path_buf_id) {
            Ok(s) => s,
            Err(code) => return code,
        };
        match st.vfs.remove_file(&path) {
            Ok(true) => WasmStatusCode::Ok,
            Ok(false) | Err(_) => WasmStatusCode::RuntimeError,
        }
    })
}

/// Lists all virtual file paths in `MemoryVfs` (newline-delimited UTF-8) into `*out_buf_id`.
///
/// # Arguments
/// * `out_buf_id` - Non-null pointer receiving the UTF-8 listing `WasmBufferId`.
///
/// # Returns
/// [`WasmStatusCode::Ok`] or [`WasmStatusCode::InvalidHandle`].
///
/// # Safety
/// When non-null, `out_buf_id` must point to a valid, aligned, writable `u32` memory location.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_wasm_vfs_list(out_buf_id: *mut u32) -> WasmStatusCode {
    if out_buf_id.is_null() {
        return WasmStatusCode::InvalidHandle;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let listing = st.vfs.list_files_newline();
        // SAFETY: `out_buf_id` checked non-null above.
        unsafe { st.store_output_buf(listing.into_bytes(), out_buf_id) }
    })
}

/// Updates the injectable monotonic host clock in microseconds.
///
/// # Arguments
/// * `micros` - Monotonic timestamp in microseconds.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_set_clock_micros(micros: u64) {
    BRIDGE.with(|cell| {
        cell.borrow_mut().clock.set_micros(micros);
    });
}

/// Reads and ticks the injectable monotonic host clock in microseconds.
///
/// # Returns
/// Monotonic microsecond reading.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_wasm_clock_micros() -> u64 {
    BRIDGE.with(|cell| cell.borrow_mut().clock.read_and_tick())
}

/// Validates and decodes a raw `(req_ptr, req_len)` linear-memory slice into UTF-8.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 request pointer.
/// * `req_len` - Request byte length.
///
/// # Returns
/// Owned UTF-8 string on success.
///
/// # Errors
/// Returns `(WasmStatusCode, error_json)` on null pointer, oversized length, or invalid UTF-8 bytes.
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
unsafe fn read_passglass_request_utf8(
    req_ptr: *const u8,
    req_len: u32,
) -> Result<String, (WasmStatusCode, String)> {
    if req_len > MAX_WASM_SINGLE_BUF_BYTES || (req_len > 0 && req_ptr.is_null()) {
        return Err((
            WasmStatusCode::InvalidHandle,
            r#"{"ok":false,"statusCode":1,"diagnosticCode":"E0907","message":"null or oversized passglass request pointer"}"#.to_owned(),
        ));
    }
    if req_len == 0 {
        return Ok(String::new());
    }
    let n = usize::try_from(req_len).unwrap_or(0);
    // SAFETY: Caller upholds readable `[req_ptr..req_ptr + n]` slice when `req_len > 0 && !req_ptr.is_null()`.
    let slice = unsafe { core::slice::from_raw_parts(req_ptr, n) };
    core::str::from_utf8(slice).map(str::to_owned).map_err(|_| {
        (
            WasmStatusCode::InvalidUtf8,
            r#"{"ok":false,"statusCode":6,"diagnosticCode":"E0908","message":"invalid UTF-8 in passglass JSON request"}"#.to_owned(),
        )
    })
}

/// Dispatches a `passglass_*_json` C-ABI request, storing the JSON response in `passglass_result_buf`.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 JSON request pointer.
/// * `req_len` - Request byte length.
/// * `handler` - Handler closure receiving `&mut WasmBridgeState` and `&str`.
///
/// # Returns
/// `u32` [`WasmStatusCode`] discriminant (`0` = `Ok`).
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
unsafe fn dispatch_passglass_json(
    req_ptr: *const u8,
    req_len: u32,
    handler: impl FnOnce(&mut WasmBridgeState, &str) -> (WasmStatusCode, String),
) -> u32 {
    // SAFETY: Forwarded from `extern "C"` entrypoint contract.
    let decoded = unsafe { read_passglass_request_utf8(req_ptr, req_len) };
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        let (status, payload) = match decoded {
            Ok(decoded_json) => handler(&mut st, &decoded_json),
            Err(err_pair) => err_pair,
        };
        if st.replace_passglass_result(payload.into_bytes()) {
            status.code()
        } else {
            WasmStatusCode::MemoryLimitExceeded.code()
        }
    })
}

/// Returns the Passglass showcase C-ABI protocol version (`1`).
///
/// # Returns
/// Non-zero protocol version integer (`1`).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const extern "C" fn passglass_abi_version() -> u32 {
    crate::ROOK_WASM_ABI_VERSION
}

/// Allocates an 8-byte-aligned linear-memory request buffer of `byte_len` bytes managed by `WasmBridgeState::buffers`.
///
/// # Arguments
/// * `byte_len` - Requested byte capacity (`<= 256 MiB`).
///
/// # Returns
/// Non-null writable `*mut u8` pointer on success, or `null` if limits are exceeded.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn passglass_alloc(byte_len: u32) -> *mut u8 {
    let Some(mut slab) = WasmHostBuffer::alloc_aligned(byte_len, 8) else {
        return core::ptr::null_mut();
    };
    let ptr = slab.as_mut_ptr();
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        match st.buffers.insert(slab) {
            Ok(nz) => {
                let _ = st.passglass_ptr_map.insert(ptr.addr(), nz.get());
                ptr
            }
            Err(_) => core::ptr::null_mut(),
        }
    })
}

/// Frees a linear-memory buffer previously returned by [`passglass_alloc`].
///
/// # Arguments
/// * `ptr` - Base pointer returned by [`passglass_alloc`] (`null` is a safe no-op).
/// * `_byte_len` - Optional byte length passed by callers (ignored; exact handle is tracked by `ptr`).
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn passglass_free(ptr: *mut u8, _byte_len: u32) {
    if ptr.is_null() {
        return;
    }
    BRIDGE.with(|cell| {
        let mut st = cell.borrow_mut();
        if let Some(buf_id) = st.passglass_ptr_map.remove(&ptr.addr()) {
            let _ = st.buffers.remove(buf_id);
        }
    });
}

/// Returns the linear-memory pointer to the most recent `passglass_*_json` UTF-8 response buffer.
///
/// # Returns
/// Read-only `*const u8` pointer (`null` when no result buffer is active).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn passglass_result_ptr() -> *const u8 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        st.passglass_result_buf
            .and_then(|id| st.buffers.get(id).ok())
            .map_or(core::ptr::null(), |b| b.as_slice().as_ptr())
    })
}

/// Returns the byte length of the most recent `passglass_*_json` UTF-8 response buffer.
///
/// # Returns
/// Byte length (`0` when no result buffer is active).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn passglass_result_len() -> u32 {
    BRIDGE.with(|cell| {
        let st = cell.borrow();
        st.passglass_result_buf
            .and_then(|id| st.buffers.get(id).ok())
            .map_or(0, |b| b.byte_len)
    })
}

/// Compiles UTF-8 R source JSON request `[req_ptr..req_ptr + req_len]` through all `rook` IR and assembly stages.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 JSON request pointer.
/// * `req_len` - Request byte length.
///
/// # Returns
/// `u32` [`WasmStatusCode`] (`0` on success; inspect JSON response via [`passglass_result_ptr`] / [`passglass_result_len`]).
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn passglass_compile_json(req_ptr: *const u8, req_len: u32) -> u32 {
    // SAFETY: Caller upholds readable `[req_ptr..req_ptr + req_len]` slice.
    unsafe {
        dispatch_passglass_json(req_ptr, req_len, |_st, req| {
            crate::showcase::showcase_compile_json(req)
        })
    }
}

/// Executes UTF-8 R source JSON request `[req_ptr..req_ptr + req_len]` in a fuel-bounded `RSession`.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 JSON request pointer.
/// * `req_len` - Request byte length.
///
/// # Returns
/// `u32` [`WasmStatusCode`] (`0` on success; inspect JSON response via [`passglass_result_ptr`] / [`passglass_result_len`]).
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn passglass_run_json(req_ptr: *const u8, req_len: u32) -> u32 {
    // SAFETY: Caller upholds readable `[req_ptr..req_ptr + req_len]` slice.
    unsafe {
        dispatch_passglass_json(req_ptr, req_len, |_st, req| {
            crate::showcase::showcase_run_json(req)
        })
    }
}

/// Executes a non-blocking step-debugger command JSON request `[req_ptr..req_ptr + req_len]`.
///
/// # Arguments
/// * `req_ptr` - Linear-memory UTF-8 JSON request pointer.
/// * `req_len` - Request byte length.
///
/// # Returns
/// `u32` [`WasmStatusCode`] (`0` on success; inspect JSON response via [`passglass_result_ptr`] / [`passglass_result_len`]).
///
/// # Safety
/// When `req_len > 0` and `!req_ptr.is_null()`, `req_ptr` must reference `req_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn passglass_debug_json(req_ptr: *const u8, req_len: u32) -> u32 {
    // SAFETY: Caller upholds readable `[req_ptr..req_ptr + req_len]` slice.
    unsafe {
        dispatch_passglass_json(req_ptr, req_len, |st, req| {
            crate::showcase::showcase_debug_json(&mut st.debug_sessions, req)
        })
    }
}
