// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Shared R → Sema → HLRIR compilation helper and test suite declarations (`rook-hlrir`).

/// Parser, printer, verifier, R 4.x/4.6 lowering, and synthetic error suites.
mod hlrir_lowering_parser;
/// Domain 12 `FileCheck` lit suites and high-level optimization pass edge-case suites.
mod hlrir_passes_lit;

use rook_core::{FileId, Unresolved};
use rook_error::{RookResult, ensure};
use rook_hlrir::{lower_sema_module, optimize_hlrir, parse_hlrir, print_hlrir, verify_hlrir};
use rook_parser::parse_source;
use rook_sema::analyze_module;
use rook_source::SymbolInterner;

/// Compiles UTF-8 R source through `rook-parser` → `rook-sema` → `lower_sema_module` → `optimize_hlrir`.
///
/// # Arguments
/// * `src` - UTF-8 R 4.x source text.
///
/// # Returns
/// `(printed_unoptimized, printed_optimized)` `.hlrir` assembly pair.
///
/// # Errors
/// Propagates front-end, lowering, pass, or printing errors.
fn compile_r_to_hlrir(src: &str) -> RookResult<(String, String)> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let sema = analyze_module(Unresolved::new(ast), &mut interner)?;
    let lowered = lower_sema_module(&sema, &mut interner)?;
    let before = print_hlrir(lowered.inner(), &interner)?;

    let reparsed = verify_hlrir(parse_hlrir(&before, &mut interner)?)?;
    let roundtrip = print_hlrir(reparsed.inner(), &interner)?;
    ensure(before == roundtrip, "unoptimized HLRIR round-trip exact")?;

    let optimized = optimize_hlrir(lowered)?;
    let after = print_hlrir(optimized.inner(), &interner)?;
    let reparsed_after = verify_hlrir(parse_hlrir(&after, &mut interner)?)?;
    let roundtrip_after = print_hlrir(reparsed_after.inner(), &interner)?;
    ensure(after == roundtrip_after, "optimized HLRIR round-trip exact")?;

    Ok((before, after))
}
