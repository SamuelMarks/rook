// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Facade smoke tests verifying `rook-rt` re-exports across all 7 `rook-rt-*` subcrates.

use rook_rt::{ColorRgba8, CompressionKind, DenseMatrix, RegexCache, RookHandle, SessionRng, Sexp};

/// Verifies `rook-rt` re-exports types and constructors from all 7 layered domain subcrates.
#[test]
fn facade_reexports_all_layered_domain_subcrates() {
    assert!(Sexp::NULL.is_null());
    assert_eq!(DenseMatrix::zeros(2, 2).rows, 2);
    assert!(SessionRng::default().next_unit_open_f64() > 0.0);
    assert!(RegexCache::default().is_empty());
    assert_eq!(CompressionKind::Gzip, CompressionKind::Gzip);
    assert_eq!(ColorRgba8::BLACK.a, 255);
    assert!(RookHandle::NULL.is_null());
}
