// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `#[repr(C)]` native AOT kernel descriptor table and C-ABI vector buffer runtime (`rook-rt::native_kernel`).
//!
//! Bridges compiled `@rook_fn_*` machine-code functions emitted by `rook-codegen` into
//! `rook-driver` and `rook-eval` without `pipe` or serialization overhead.

use core::fmt;
use rook_core::{PointerWidth, RDouble};
use rook_error::RookResult;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Strongly-typed zero-based identifier indexing a registered native `@rook_fn_*` kernel in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct KernelId(
    /// Underlying zero-based kernel slot index.
    u32,
);

impl KernelId {
    /// Wraps a raw zero-based `u32` kernel index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based index in the session's native kernel table.
    ///
    /// # Returns
    /// Typed [`KernelId`].
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the raw zero-based `u32` kernel index.
    ///
    /// # Returns
    /// Zero-based `u32` index.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Converts this [`KernelId`] into a `usize` slice index without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::try_from(self.0).unwrap_or(0)
    }
}

impl fmt::Display for KernelId {
    /// Formats the kernel handle as `kernel#<id>`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// [`fmt::Result`].
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "kernel#{}", self.0)
    }
}

/// Deterministic C-ABI parameter representation tag for compiled `@rook_fn_*` kernels (`#[repr(u8)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum NativeParamAbi {
    /// 16-byte `#[repr(C)]` [`crate::abi::Sexp`] value (`SexpVal`).
    SexpVal = 0,
    /// Unboxed 32-bit R integer (`i32`, `i32::MIN` == `NA_integer_`).
    I32 = 1,
    /// Unboxed 64-bit IEEE-754 float (`f64`).
    F64 = 2,
    /// Mutable contiguous `f64` data buffer pointer (`*mut f64` / `memref<?xf64>`).
    F64SliceMut = 3,
    /// Read-only contiguous `f64` data buffer pointer (`*const f64` / `memref<?xf64>`).
    F64SliceRef = 4,
    /// Unboxed 64-bit length or index (`u64` / `i64`).
    LenU64 = 5,
}

impl NativeParamAbi {
    /// Returns the deterministic 1-byte ABI tag for signature hashing.
    ///
    /// # Returns
    /// Tag byte in `0..=5`.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::SexpVal => 0,
            Self::I32 => 1,
            Self::F64 => 2,
            Self::F64SliceMut => 3,
            Self::F64SliceRef => 4,
            Self::LenU64 => 5,
        }
    }

    /// Decodes a 1-byte ABI tag back into [`NativeParamAbi`].
    ///
    /// # Arguments
    /// * `tag` - Encoded parameter tag byte.
    ///
    /// # Returns
    /// `Some(NativeParamAbi)` for `0..=5`, or `None` for unknown tags.
    #[must_use]
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::SexpVal),
            1 => Some(Self::I32),
            2 => Some(Self::F64),
            3 => Some(Self::F64SliceMut),
            4 => Some(Self::F64SliceRef),
            5 => Some(Self::LenU64),
            _ => None,
        }
    }
}

/// Deterministic C-ABI return representation tag for compiled `@rook_fn_*` kernels (`#[repr(u8)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum NativeRetAbi {
    /// 16-byte `#[repr(C)]` [`crate::abi::Sexp`] value (`SexpVal`).
    SexpVal = 0,
    /// Unboxed 32-bit R integer (`i32`).
    I32 = 1,
    /// Unboxed 64-bit IEEE-754 float (`f64`).
    F64 = 2,
    /// Newly allocated / recycled mutable `f64` buffer pointer (`*mut f64`).
    F64SliceMut = 3,
    /// Borrowed `f64` buffer pointer (`*const f64`).
    F64SliceRef = 4,
    /// Unboxed 64-bit length or index (`u64` / `i64`).
    LenU64 = 5,
}

impl NativeRetAbi {
    /// Returns the deterministic 1-byte ABI tag for signature hashing.
    ///
    /// # Returns
    /// Tag byte in `0..=5`.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::SexpVal => 0,
            Self::I32 => 1,
            Self::F64 => 2,
            Self::F64SliceMut => 3,
            Self::F64SliceRef => 4,
            Self::LenU64 => 5,
        }
    }

    /// Decodes a 1-byte ABI tag back into [`NativeRetAbi`].
    ///
    /// # Arguments
    /// * `tag` - Encoded return tag byte.
    ///
    /// # Returns
    /// `Some(NativeRetAbi)` for `0..=5`, or `None` for unknown tags.
    #[must_use]
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::SexpVal),
            1 => Some(Self::I32),
            2 => Some(Self::F64),
            3 => Some(Self::F64SliceMut),
            4 => Some(Self::F64SliceRef),
            5 => Some(Self::LenU64),
            _ => None,
        }
    }
}

/// Complete strongly-typed C-ABI signature of a compiled `@rook_fn_*` kernel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NativeKernelSig {
    /// Ordered parameter ABI kinds.
    pub params: Vec<NativeParamAbi>,
    /// Return value ABI kind.
    pub ret: NativeRetAbi,
}

impl NativeKernelSig {
    /// Constructs a [`NativeKernelSig`] from parameter and return ABI descriptors.
    ///
    /// # Arguments
    /// * `params` - Ordered parameter ABI tags.
    /// * `ret` - Return ABI tag.
    ///
    /// # Returns
    /// [`NativeKernelSig`].
    #[must_use]
    pub const fn new(params: Vec<NativeParamAbi>, ret: NativeRetAbi) -> Self {
        Self { params, ret }
    }

    /// Computes a deterministic 64-bit FNV-1a hash uniquely identifying `(arity, ret, params)`.
    ///
    /// # Returns
    /// 64-bit signature digest matching `@ROOK_NATIVE_KERNELS` `sig_hash` fields.
    #[must_use]
    pub fn sig_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let arity_u64 = u64::try_from(self.params.len()).unwrap_or(u64::MAX);
        for b in arity_u64.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        h = (h ^ u64::from(self.ret.tag())).wrapping_mul(0x0100_0000_01b3);
        for p in &self.params {
            h = (h ^ u64::from(p.tag())).wrapping_mul(0x0100_0000_01b3);
        }
        h
    }
}

/// `#[repr(C)]` native kernel descriptor emitted into `@ROOK_NATIVE_KERNELS` by `rook-codegen::aot`.
///
/// Exact 48-byte layout on 64-bit targets (`LP64`, `LLP64`, `wasm64`) and 40-byte layout on 32-bit
/// `wasm32` targets, matching LLVM IR `%rook.kernel_desc = type { ptr, i64, ptr, i16, i64, i64 }`
/// across all pointer widths.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct NativeKernelDescriptor {
    /// Pointer to UTF-8 symbol name bytes (without `@rook_fn_` prefix).
    pub symbol_name_ptr: *const u8,
    /// Fixed 64-bit byte length of `symbol_name_ptr`.
    pub symbol_name_len: u64,
    /// Function pointer to the compiled `extern "C"` `@rook_fn_*` machine-code entrypoint.
    pub fn_ptr: *const (),
    /// Parameter count (`0..=u16::MAX`), padded naturally to 8-byte alignment before `sig_hash`.
    pub arity: u16,
    /// Deterministic [`NativeKernelSig::sig_hash`] digest.
    pub sig_hash: u64,
    /// Required `base_guard_epoch` (`0` for unshadowed `BaseGuardEpoch::INITIAL`).
    pub required_base_epoch: u64,
}

/// Returns the expected `size_of::<NativeKernelDescriptor>()` in bytes for `ptr_width`.
///
/// # Arguments
/// * `ptr_width` - Target [`PointerWidth`] (`Bits32` -> `40` bytes, `Bits64` -> `48` bytes).
///
/// # Returns
/// Exact `#[repr(C)]` byte size of [`NativeKernelDescriptor`].
#[must_use]
pub const fn native_kernel_descriptor_size(ptr_width: PointerWidth) -> usize {
    match ptr_width {
        PointerWidth::Bits32 => 40,
        PointerWidth::Bits64 => 48,
    }
}

impl NativeKernelDescriptor {
    /// Validates and copies this C-ABI descriptor into an owned [`NativeKernelEntry`].
    ///
    /// # Returns
    /// `Some(NativeKernelEntry)` when `fn_ptr` is non-null and `symbol_name_ptr` is valid non-empty UTF-8.
    ///
    /// # Safety
    /// When `symbol_name_len > 0` and `!symbol_name_ptr.is_null()`, `symbol_name_ptr` must
    /// reference `symbol_name_len` initialized readable bytes.
    #[must_use]
    pub unsafe fn to_owned_entry(self) -> Option<NativeKernelEntry> {
        if self.fn_ptr.is_null() || self.symbol_name_ptr.is_null() || self.symbol_name_len == 0 {
            return None;
        }
        let sym_len = PointerWidth::host()
            .try_len_to_usize(self.symbol_name_len, 1)
            .ok()?;
        // SAFETY: Caller guarantees `symbol_name_ptr` points to `sym_len` readable bytes.
        let raw_bytes = unsafe { core::slice::from_raw_parts(self.symbol_name_ptr, sym_len) };
        let sym = core::str::from_utf8(raw_bytes).ok()?;
        Some(NativeKernelEntry {
            symbol_name: sym.to_owned(),
            fn_ptr: self.fn_ptr,
            arity: self.arity,
            sig_hash: self.sig_hash,
            required_base_epoch: self.required_base_epoch,
        })
    }
}

/// Strongly-typed `extern "C"` entrypoint enum erasing concrete kernel function pointers into
/// `*const ()` descriptor pointers without `as` casts.
#[derive(Debug, Clone, Copy)]
pub enum NativeKernelFn {
    /// Unary `i32 -> i32` scalar kernel.
    I32Unary(
        /// Typed `extern "C"` function pointer.
        extern "C" fn(i32) -> i32,
    ),
    /// Binary `(i32, i32) -> i32` scalar kernel.
    I32Binary(
        /// Typed `extern "C"` function pointer.
        extern "C" fn(i32, i32) -> i32,
    ),
    /// Unary `f64 -> f64` scalar kernel.
    F64Unary(
        /// Typed `extern "C"` function pointer.
        extern "C" fn(f64) -> f64,
    ),
    /// Binary `(f64, f64) -> f64` scalar kernel.
    F64Binary(
        /// Typed `extern "C"` function pointer.
        extern "C" fn(f64, f64) -> f64,
    ),
    /// Unary `*mut u8 -> *mut u8` vector buffer kernel.
    Slice1(
        /// Typed `extern "C"` function pointer.
        extern "C" fn(*mut u8) -> *mut u8,
    ),
    /// Binary `(*mut u8, *mut u8) -> *mut u8` vector buffer kernel.
    Slice2(
        /// Typed `extern "C"` function pointer.
        extern "C" fn(*mut u8, *mut u8) -> *mut u8,
    ),
    /// Ternary `(*mut u8, *mut u8, *mut u8) -> *mut u8` vector buffer kernel.
    Slice3(
        /// Typed `extern "C"` function pointer.
        extern "C" fn(*mut u8, *mut u8, *mut u8) -> *mut u8,
    ),
}

impl NativeKernelFn {
    /// Type-erases this `extern "C"` function pointer into a `*const ()` code address.
    ///
    /// # Returns
    /// Non-null `*const ()` function pointer for [`NativeKernelDescriptor::fn_ptr`].
    #[must_use]
    pub const fn raw_ptr(self) -> *const () {
        // SAFETY: Thin `extern "C" fn` pointers and `*const ()` share identical size and alignment.
        unsafe {
            match self {
                Self::I32Unary(f) => core::ptr::from_ref(&f).cast::<*const ()>().read(),
                Self::I32Binary(f) => core::ptr::from_ref(&f).cast::<*const ()>().read(),
                Self::F64Unary(f) => core::ptr::from_ref(&f).cast::<*const ()>().read(),
                Self::F64Binary(f) => core::ptr::from_ref(&f).cast::<*const ()>().read(),
                Self::Slice1(f) => core::ptr::from_ref(&f).cast::<*const ()>().read(),
                Self::Slice2(f) => core::ptr::from_ref(&f).cast::<*const ()>().read(),
                Self::Slice3(f) => core::ptr::from_ref(&f).cast::<*const ()>().read(),
            }
        }
    }
}

/// Owned, validated runtime registration entry for a compiled `@rook_fn_*` kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeKernelEntry {
    /// R function name (e.g., `"fma_vec"`, `"fib"`).
    pub symbol_name: String,
    /// Non-null `extern "C"` machine-code entrypoint pointer.
    pub fn_ptr: *const (),
    /// Formal parameter count.
    pub arity: u16,
    /// Deterministic [`NativeKernelSig::sig_hash`].
    pub sig_hash: u64,
    /// Required `base_guard_epoch` (`0` == `INITIAL`).
    pub required_base_epoch: u64,
}

/// Tracked contiguous 8-byte-aligned vector allocation managed by `@rook_rt_alloc_vec` for native SIMD kernels.
#[derive(Debug, Clone)]
struct KernelBufRecord {
    /// Backing 64-bit word buffer (`f64` bits or packed `i32` lanes, 8-byte aligned).
    words: Box<[u64]>,
    /// Logical element count (`>= 0`).
    elem_len: i64,
    /// Element kind code (`1=i1`, `2=i8`, `3=i32`, `4=i64`, `5=f64`).
    elem_code: i32,
    /// Proven `no_na` invariant flag.
    no_na: bool,
    /// Saturating reference count (`>= 1`).
    refcount: u32,
}

/// Process-wide thread-safe table tracking live `@rook_rt_alloc_vec` buffers by data address.
static KERNEL_BUFS: Mutex<BTreeMap<usize, KernelBufRecord>> = Mutex::new(BTreeMap::new());

/// Acquires [`KERNEL_BUFS`] without panicking.
///
/// # Returns
/// Exclusive [`MutexGuard`] over the live kernel buffer map.
fn lock_kernel_bufs() -> MutexGuard<'static, BTreeMap<usize, KernelBufRecord>> {
    KERNEL_BUFS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Computes the validated number of 64-bit words needed to store `len` elements of `elem_code`
/// under `width` without overflowing 32-bit WebAssembly or 64-bit native linear memory.
///
/// # Arguments
/// * `len` - Logical element count.
/// * `elem_code` - Element kind code (`3` = 4-byte `i32`, `1|2` = 1-byte, else 8-byte).
/// * `width` - Target [`PointerWidth`] governing maximum slab bytes.
///
/// # Returns
/// Non-zero `usize` count of `u64` words.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmMemoryLimitExceeded`] (`E0906`) when `words * 8` exceeds
/// `width.max_alloc_bytes()`.
pub fn try_words_for_kernel_buf(
    len: i64,
    elem_code: i32,
    width: PointerWidth,
) -> RookResult<usize> {
    let n = u64::try_from(len.max(0)).unwrap_or(0);
    let words = match elem_code {
        1 | 2 => n.div_ceil(8),
        3 => n.div_ceil(2),
        _ => n,
    }
    .max(1);
    width.try_len_to_usize(words, 8)
}

/// Allocates a contiguous 8-byte-aligned runtime vector buffer for compiled `@rook_fn_*` kernels.
///
/// # Arguments
/// * `len` - Logical element count (`>= 0`).
/// * `elem_code` - Element kind (`1=i1`, `2=i8`, `3=i32`, `4=i64`, `5=f64`).
/// * `no_na` - Whether the buffer is proven free of `NA` values.
///
/// # Returns
/// Non-null 8-byte-aligned data pointer tracked in the kernel buffer table, or `null` when `len`
/// exceeds the target address-space allocation budget.
#[must_use]
pub extern "C" fn rook_rt_alloc_vec(len: i64, elem_code: i32, no_na: bool) -> *mut u8 {
    let Ok(word_cnt) = try_words_for_kernel_buf(len, elem_code, PointerWidth::host()) else {
        return core::ptr::null_mut();
    };
    let mut boxed = vec![0_u64; word_cnt].into_boxed_slice();
    let ptr = boxed.as_mut_ptr().cast::<u8>();
    let addr = ptr.addr();
    lock_kernel_bufs().insert(
        addr,
        KernelBufRecord {
            words: boxed,
            elem_len: len.max(0),
            elem_code,
            no_na,
            refcount: 1,
        },
    );
    ptr
}

/// Returns the logical element count of a buffer allocated by [`rook_rt_alloc_vec`] (`0` if unknown/null).
///
/// # Arguments
/// * `ptr` - Data pointer returned by [`rook_rt_alloc_vec`].
///
/// # Returns
/// Logical element length (`>= 0`).
#[must_use]
pub extern "C" fn rook_rt_buf_len(ptr: *mut u8) -> i64 {
    if ptr.is_null() {
        return 0;
    }
    lock_kernel_bufs()
        .get(&ptr.addr())
        .map_or(0, |rec| rec.elem_len)
}

/// Zero-fills all elements of a buffer allocated by [`rook_rt_alloc_vec`].
///
/// # Arguments
/// * `ptr` - Data pointer returned by [`rook_rt_alloc_vec`].
pub extern "C" fn rook_rt_fill_zero(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    if let Some(rec) = lock_kernel_bufs().get_mut(&ptr.addr()) {
        rec.words.fill(0);
    }
}

/// Increments the reference count of a buffer allocated by [`rook_rt_alloc_vec`].
///
/// # Arguments
/// * `ptr` - Data pointer returned by [`rook_rt_alloc_vec`].
pub extern "C" fn rook_rt_retain(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    if let Some(rec) = lock_kernel_bufs().get_mut(&ptr.addr()) {
        rec.refcount = rec.refcount.saturating_add(1);
    }
}

/// Decrements the reference count of a buffer allocated by [`rook_rt_alloc_vec`], freeing it at `0`.
///
/// # Arguments
/// * `ptr` - Data pointer returned by [`rook_rt_alloc_vec`].
pub extern "C" fn rook_rt_release(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    let mut map = lock_kernel_bufs();
    let addr = ptr.addr();
    let should_drop = if let Some(rec) = map.get_mut(&addr) {
        if rec.refcount <= 1 {
            true
        } else {
            rec.refcount = rec.refcount.saturating_sub(1);
            false
        }
    } else {
        false
    };
    if should_drop {
        map.remove(&addr);
    }
}

/// Ensures `ptr` has unique ownership (`refcount == 1`), cloning its backing words on `COW` sharing.
///
/// # Arguments
/// * `ptr` - Data pointer returned by [`rook_rt_alloc_vec`].
///
/// # Returns
/// Unique writable data pointer (identical to `ptr` when already unique, or a fresh copy when shared).
#[must_use]
pub extern "C" fn rook_rt_ensure_unique(ptr: *mut u8) -> *mut u8 {
    if ptr.is_null() {
        return ptr;
    }
    let addr = ptr.addr();
    let cloned = match lock_kernel_bufs().get_mut(&addr) {
        Some(r) if r.refcount > 1 => {
            r.refcount = r.refcount.saturating_sub(1);
            Some((r.words.clone(), r.elem_len, r.elem_code, r.no_na))
        }
        _ => None,
    };
    let Some((mut new_words, elem_len, elem_code, no_na)) = cloned else {
        return ptr;
    };
    let new_ptr = new_words.as_mut_ptr().cast::<u8>();
    let new_addr = new_ptr.addr();
    lock_kernel_bufs().insert(
        new_addr,
        KernelBufRecord {
            words: new_words,
            elem_len,
            elem_code,
            no_na,
            refcount: 1,
        },
    );
    new_ptr
}

/// Executes square `f64` matrix multiplication (`lhs %*% rhs`) on two [`rook_rt_alloc_vec`] buffers.
///
/// # Arguments
/// * `lhs` - Left column-major `f64` buffer pointer (`n * n` elements).
/// * `rhs` - Right column-major `f64` buffer pointer (`n * n` elements).
///
/// # Returns
/// Newly allocated `n * n` column-major `f64` product buffer pointer (or `lhs` if lengths are invalid).
#[must_use]
pub extern "C" fn rook_rt_matmul_blas(lhs: *mut u8, rhs: *mut u8) -> *mut u8 {
    if lhs.is_null() || rhs.is_null() {
        return lhs;
    }
    let extracted = {
        let map = lock_kernel_bufs();
        match (map.get(&lhs.addr()), map.get(&rhs.addr())) {
            (Some(lrec), Some(rrec)) if lrec.elem_len > 0 && lrec.elem_len == rrec.elem_len => {
                let total = usize::try_from(lrec.elem_len).unwrap_or(0);
                let a: Vec<u64> = lrec.words.iter().take(total).copied().collect();
                let b: Vec<u64> = rrec.words.iter().take(total).copied().collect();
                Some((a, b, lrec.no_na && rrec.no_na))
            }
            _ => None,
        }
    };
    let Some((a, b, no_na)) = extracted else {
        return lhs;
    };
    let n = a.len().isqrt();
    if n.saturating_mul(n) != a.len() {
        return lhs;
    }
    let elem_len = i64::try_from(a.len()).unwrap_or(0);
    let mut words: Box<[u64]> = (0..n)
        .flat_map(|col| {
            let a_ref = &a;
            let b_ref = &b;
            (0..n).map(move |row| {
                (0..n).fold(0.0_f64.to_bits(), |acc, step| {
                    let lhs_bits = a_ref
                        .get(step.saturating_mul(n).saturating_add(row))
                        .copied()
                        .unwrap_or(0);
                    let rhs_bits = b_ref
                        .get(col.saturating_mul(n).saturating_add(step))
                        .copied()
                        .unwrap_or(0);
                    crate::kernels::rook_rt_f64_add(
                        acc,
                        crate::kernels::rook_rt_f64_mul(lhs_bits, rhs_bits),
                    )
                })
            })
        })
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let ptr = words.as_mut_ptr().cast::<u8>();
    let addr = ptr.addr();
    lock_kernel_bufs().insert(
        addr,
        KernelBufRecord {
            words,
            elem_len,
            elem_code: 5,
            no_na,
            refcount: 1,
        },
    );
    ptr
}

/// Allocates a tracked `f64` kernel buffer populated from `slice` (`RDouble` bits) for `@rook_fn_*` calls.
///
/// # Arguments
/// * `slice` - Source [`RDouble`] elements.
/// * `no_na` - Proven `no_na` invariant.
///
/// # Returns
/// Tracked 8-byte-aligned buffer pointer suitable for `F64SliceRef` / `F64SliceMut` kernel parameters.
#[must_use]
pub fn alloc_f64_kernel_buf_from_rdouble(slice: &[RDouble], no_na: bool) -> *mut u8 {
    let elem_len = i64::try_from(slice.len()).unwrap_or(0);
    let mut words: Box<[u64]> = if slice.is_empty() {
        vec![0_u64; 1].into_boxed_slice()
    } else {
        slice
            .iter()
            .copied()
            .map(RDouble::to_bits)
            .collect::<Vec<_>>()
            .into_boxed_slice()
    };
    let ptr = words.as_mut_ptr().cast::<u8>();
    let addr = ptr.addr();
    lock_kernel_bufs().insert(
        addr,
        KernelBufRecord {
            words,
            elem_len,
            elem_code: 5,
            no_na,
            refcount: 1,
        },
    );
    ptr
}

/// Reads a tracked `f64` slice from a live kernel buffer pointer without consuming it.
///
/// # Arguments
/// * `ptr` - Data pointer returned by [`rook_rt_alloc_vec`] or [`alloc_f64_kernel_buf_from_rdouble`].
///
/// # Returns
/// `Some(Vec<f64>)` when `ptr` names a live tracked buffer, else `None`.
#[must_use]
pub fn read_f64_kernel_buf(ptr: *mut u8) -> Option<Vec<f64>> {
    if ptr.is_null() {
        return None;
    }
    lock_kernel_bufs().get(&ptr.addr()).map(|rec| {
        let n = usize::try_from(rec.elem_len).unwrap_or(0);
        rec.words
            .iter()
            .take(n)
            .copied()
            .map(f64::from_bits)
            .collect()
    })
}

/// Allocates a tracked `f64` kernel buffer populated directly from raw `f64` values.
///
/// # Arguments
/// * `slice` - Source `f64` elements.
/// * `no_na` - Proven `no_na` invariant.
///
/// # Returns
/// Tracked 8-byte-aligned buffer pointer suitable for `@rook_fn_*` returns.
#[must_use]
pub fn alloc_f64_kernel_buf_from_f64(slice: &[f64], no_na: bool) -> *mut u8 {
    let elem_len = i64::try_from(slice.len()).unwrap_or(0);
    let mut words: Box<[u64]> = if slice.is_empty() {
        vec![0_u64; 1].into_boxed_slice()
    } else {
        slice
            .iter()
            .copied()
            .map(f64::to_bits)
            .collect::<Vec<_>>()
            .into_boxed_slice()
    };
    let ptr = words.as_mut_ptr().cast::<u8>();
    let addr = ptr.addr();
    lock_kernel_bufs().insert(
        addr,
        KernelBufRecord {
            words,
            elem_len,
            elem_code: 5,
            no_na,
            refcount: 1,
        },
    );
    ptr
}

/// Extracts `(Vec<RDouble>, no_na)` from a buffer returned by a compiled `@rook_fn_*` kernel and releases it.
///
/// # Arguments
/// * `ptr` - Returned kernel buffer pointer.
///
/// # Returns
/// `Some((elements, no_na))` when `ptr` names a live tracked buffer, else `None`.
#[must_use]
pub fn take_f64_kernel_buf_to_rdouble(ptr: *mut u8) -> Option<(Vec<RDouble>, bool)> {
    if ptr.is_null() {
        return None;
    }
    let rec = lock_kernel_bufs().remove(&ptr.addr())?;
    let n = usize::try_from(rec.elem_len).unwrap_or(0);
    let out: Vec<RDouble> = rec
        .words
        .iter()
        .take(n)
        .copied()
        .map(RDouble::from_raw_bits_normalized)
        .collect();
    Some((out, rec.no_na))
}

/// Compile-time layout assertions for [`NativeKernelDescriptor`] across 32-bit and 64-bit targets.
const _: () = {
    assert!(core::mem::size_of::<KernelId>() == 4);
    assert!(
        core::mem::size_of::<NativeKernelDescriptor>()
            == native_kernel_descriptor_size(PointerWidth::host())
    );
    assert!(core::mem::align_of::<NativeKernelDescriptor>() == 8);
};
