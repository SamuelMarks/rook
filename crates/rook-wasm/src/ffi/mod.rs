// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Panic-free `#[repr(C)]` `extern "C"` WebAssembly linear-memory ABI (`rook-wasm::ffi`).
//!
//! Exports session management, buffer lifecycle, UTF-8 / `.rookb` evaluation, pure-Rust `.wasm`
//! kernel compilation, zero-copy `Float64Array` / `Int32Array` vector binding and views, virtual
//! filesystem (`MemoryVfs`), monotonic clock injection, and structured diagnostics.

/// `passglass_*` showcase C-ABI entrypoints.
///
mod passglass_abi;
/// Session, buffer, evaluation, and compilation C-ABI exports.
///
mod session_abi;
/// Typed-array vector views, diagnostics, VFS, and clock C-ABI exports.
///
mod vector_views;

pub use passglass_abi::{
    passglass_abi_version, passglass_alloc, passglass_compile_json, passglass_debug_json,
    passglass_free, passglass_result_len, passglass_result_ptr, passglass_run_json,
};
pub use session_abi::{
    compile_r_source_to_wasm_bytes, rook_wasm_buf_alloc, rook_wasm_buf_free, rook_wasm_buf_len,
    rook_wasm_buf_ptr, rook_wasm_check_utf8, rook_wasm_compile_kernel_wasm,
    rook_wasm_compile_rookb, rook_wasm_eval_rookb, rook_wasm_eval_utf8, rook_wasm_format_utf8,
    rook_wasm_session_free, rook_wasm_session_heap_bytes, rook_wasm_session_new,
    rook_wasm_session_reset, rook_wasm_session_trim_memory,
};
pub use vector_views::{
    rook_wasm_bind_f64_vec, rook_wasm_bind_i32_vec, rook_wasm_clock_micros,
    rook_wasm_finalize_f64_vec, rook_wasm_last_error_code, rook_wasm_last_error_rendered,
    rook_wasm_set_clock_micros, rook_wasm_take_canvas_stream, rook_wasm_take_stdout,
    rook_wasm_val_f64_ptr, rook_wasm_val_format_utf8, rook_wasm_val_free, rook_wasm_val_i32_ptr,
    rook_wasm_val_len, rook_wasm_val_type_tag, rook_wasm_vfs_list, rook_wasm_vfs_read,
    rook_wasm_vfs_remove, rook_wasm_vfs_write,
};

use crate::arena::{DEFAULT_MAX_ARENA_SLOTS, GenerationalArena};
use crate::vfs::{HostClockState, MemoryVfs};
use core::cell::RefCell;
use rook_codegen::OptLevel;
use rook_error::{RookError, render_diagnostic};
use rook_eval::value::RVal;
use rook_eval::{OptLevelTag, RSession};
use rook_rt::RtHeap;
use rook_source::SourceMap;
use std::collections::BTreeMap;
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
pub(super) struct WasmHostBuffer {
    /// Logical byte length requested by caller or produced by `rook-wasm`.
    pub(super) byte_len: u32,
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
    pub(super) fn from_vec(bytes: Vec<u8>) -> Self {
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
    pub(super) fn alloc_aligned(byte_len: u32, align_pow2: u32) -> Option<Self> {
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
    pub(super) const fn as_mut_ptr(&mut self) -> *mut u8 {
        match &mut self.backing {
            AlignedBacking::Bytes(v) => v.as_mut_ptr(),
            AlignedBacking::Words64(w) => w.as_mut_ptr().cast::<u8>(),
        }
    }

    /// Borrows the logical `0..self.byte_len` byte slice.
    ///
    /// # Returns
    /// Exact byte slice of length `self.byte_len`.
    pub(super) fn as_slice(&self) -> &[u8] {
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
pub(super) struct WasmSessionSlot {
    /// Active R 4.x interpreter session.
    pub(super) session: RSession,
    /// Companion runtime heap for scratch pool accounting.
    pub(super) rt_heap: RtHeap,
    /// Source map retaining virtual scripts for multi-span diagnostic rendering.
    pub(super) smap: SourceMap,
    /// Monotonic script counter for `<wasm:N>` virtual filenames.
    pub(super) eval_seq: u64,
    /// Generational value arena holding evaluated [`RVal`] handles.
    pub(super) values: GenerationalArena<RVal>,
    /// Last recorded `DiagnosticCode` string (e.g., `"E0101"`).
    pub(super) last_error_code: String,
    /// Last rendered multi-span diagnostic text.
    pub(super) last_error_rendered: String,
}

impl WasmSessionSlot {
    /// Constructs a fresh [`WasmSessionSlot`].
    ///
    /// # Returns
    /// Initialized session slot.
    pub(super) fn new() -> Self {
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
    pub(super) fn record_error(&mut self, err: &RookError) -> WasmStatusCode {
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
        | RookError::FileLineLimitExceeded { .. }
        | RookError::ForbiddenLintSuppression { .. }
        | RookError::ForbiddenErrorPattern { .. }
        | RookError::PythonQualityGate { .. }
        | RookError::ShellQualityGate { .. }
        | RookError::WorkspaceMetadataParse { .. }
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
pub(super) struct WasmBridgeState {
    /// Generational session arena.
    pub(super) sessions: GenerationalArena<WasmSessionSlot>,
    /// Generational linear-memory buffer arena.
    pub(super) buffers: GenerationalArena<WasmHostBuffer>,
    /// Generational checkpointing step-debugger session arena.
    pub(super) debug_sessions: GenerationalArena<crate::showcase::WasmDebugSession>,
    /// Pointer-address-to-`WasmBufferId` lookup table for `passglass_alloc` / `passglass_free`.
    pub(super) passglass_ptr_map: BTreeMap<usize, u32>,
    /// Active `WasmBufferId` holding the latest `passglass_*_json` UTF-8 response payload.
    pub(super) passglass_result_buf: Option<u32>,
    /// Mounted virtual filesystem.
    pub(super) vfs: MemoryVfs,
    /// Injectable monotonic clock.
    pub(super) clock: HostClockState,
    /// Active live-slot ceiling applied to new session value arenas.
    pub(super) max_arena_slots: usize,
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
            passglass_ptr_map: BTreeMap::new(),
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
    pub(super) fn replace_passglass_result(&mut self, bytes: Vec<u8>) -> bool {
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
    pub(super) fn read_utf8_buf(&self, buf_id: u32) -> Result<String, WasmStatusCode> {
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
    ///
    /// # Safety
    /// `out_buf_id` must be a non-null, aligned, writable `*mut u32` pointer.
    pub(super) unsafe fn store_output_buf(
        &mut self,
        bytes: Vec<u8>,
        out_buf_id: *mut u32,
    ) -> WasmStatusCode {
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
pub(super) struct PerThreadBridgeRegistry {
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
    pub(super) fn with<R>(&self, f: impl FnOnce(&RefCell<WasmBridgeState>) -> R) -> R {
        f(self.current_cell())
    }
}

/// Per-thread WASM bridge registry instance.
pub(super) static BRIDGE: PerThreadBridgeRegistry = PerThreadBridgeRegistry {
    entries: Mutex::new(Vec::new()),
};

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
pub(super) const fn decode_opt_u8(raw: u8) -> (OptLevel, OptLevelTag) {
    match raw {
        0 => (OptLevel::O0, OptLevelTag::O0),
        1 => (OptLevel::O1, OptLevelTag::O1),
        2 => (OptLevel::O2, OptLevelTag::O2),
        _ => (OptLevel::O3, OptLevelTag::O3),
    }
}
