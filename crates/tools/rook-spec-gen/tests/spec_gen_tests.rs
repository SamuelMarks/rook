// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-spec-gen`.

use rook_error::{RookError, RookResult, ensure};
use rook_spec_gen::{compile_spec_file, parse_spec_card, synthesize_lit_from_card};
use std::fs;
use std::path::Path;

/// Verifies compilation of the repository's real `specs/domain_03/na_real_payload.spec` card.
#[test]
fn real_domain_03_spec_card_compiles_into_valid_lit_test() -> RookResult<()> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "test",
            message: "missing workspace root".to_owned(),
        })?;
    let spec_path = workspace_root.join("specs/domain_03/na_real_payload.spec");
    let out_dir = std::env::temp_dir().join("rook_spec_gen_test_out");
    let _ = fs::remove_dir_all(&out_dir);
    fs::create_dir_all(&out_dir)?;
    let out_r = out_dir.join("na_real_payload.R");

    let card = compile_spec_file(&spec_path, &out_r)?;
    ensure(card.id == "DOM03-SCALAR-001", "card id")?;
    ensure(card.domain == 3, "domain 3")?;
    ensure(card.cases.len() == 4, "4 cases")?;

    let generated = fs::read_to_string(&out_r)?;
    ensure(generated.contains("# CHECK: [1] TRUE"), "first CHECK")?;
    ensure(generated.contains("# CHECK-NEXT: [1] FALSE"), "CHECK-NEXT")?;

    // Exercise `compile_spec_file` read error and write error paths.
    ensure(
        matches!(
            compile_spec_file(&out_dir.join("missing.spec"), &out_r),
            Err(RookError::Io(_))
        ),
        "missing spec Io error",
    )?;
    ensure(
        matches!(
            compile_spec_file(&spec_path, &out_dir),
            Err(RookError::Io(_))
        ),
        "dir as output file Io error",
    )?;
    let bad_spec_path = out_dir.join("invalid.spec");
    fs::write(&bad_spec_path, "invalid")?;
    ensure(
        matches!(
            compile_spec_file(&bad_spec_path, &out_r),
            Err(RookError::ToolQualityGate { .. })
        ),
        "invalid spec file error",
    )?;

    let _ = fs::remove_dir_all(&out_dir);
    Ok(())
}

/// Verifies all validation and malformed syntax error branches in `parse_spec_card`.
#[test]
fn malformed_spec_cards_are_rejected_with_diagnostics() -> RookResult<()> {
    let lf = char::from(0x0A);
    let spdx = "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

    let invalid_cards = [
        "id = NO-SPDX".to_owned(),
        format!("{spdx}{lf}line_without_equals"),
        format!("{spdx}{lf}domain = 0"),
        format!("{spdx}{lf}domain = 14"),
        format!("{spdx}{lf}domain = abc"),
        format!("{spdx}{lf}unknown_key = 1"),
        format!("{spdx}{lf}id = A"),
        format!("{spdx}{lf}domain = 1{lf}id = {lf}title = t{lf}contract = c{lf}case = n | 1 => 1"),
        format!("{spdx}{lf}domain = 1{lf}id = A{lf}title = t{lf}contract = c"),
        format!(
            "{spdx}{lf}domain = 1{lf}id = A{lf}title = t{lf}contract = c{lf}case = missing_pipe"
        ),
        format!(
            "{spdx}{lf}domain = 1{lf}id = A{lf}title = t{lf}contract = c{lf}case = n | missing_arrow"
        ),
        format!("{spdx}{lf}domain = 1{lf}id = A{lf}title = t{lf}contract = c{lf}case =  | 1 => 1"),
    ];

    for bad in &invalid_cards {
        ensure(
            matches!(parse_spec_card(bad), Err(RookError::ToolQualityGate { .. })),
            "expected spec validation error",
        )?;
    }

    let ok_card = parse_spec_card(&format!(
        "{spdx}{lf}id = D01{lf}domain = 1{lf}title = T{lf}contract = C{lf}case = c1 | 1L => [1] 1{lf}"
    ))?;
    ensure(
        synthesize_lit_from_card(&ok_card).contains("Domain 01"),
        "synthesized domain header",
    )
}

/// Validates every Room-1 `.spec` card under `specs/` across Domains 03 through 13.
#[test]
fn all_repository_spec_cards_parse_and_synthesize_cleanly() -> RookResult<()> {
    let specs_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../specs");
    let mut domain_dirs: Vec<_> = fs::read_dir(&specs_root)
        .map_err(|e| RookError::io_with_path(&specs_root, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    domain_dirs.sort();
    ensure(
        domain_dirs.len() >= 9,
        "expected specs/domain_03..domain_11",
    )?;

    let mut total_cards = 0usize;
    for dir in domain_dirs {
        let mut cards: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| RookError::io_with_path(&dir, e))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("spec"))
            .collect();
        cards.sort();
        ensure(!cards.is_empty(), "each domain spec folder non-empty")?;
        for path in cards {
            let text = fs::read_to_string(&path).map_err(|e| RookError::io_with_path(&path, e))?;
            let card = parse_spec_card(&text)?;
            let synthesized = synthesize_lit_from_card(&card);
            ensure(
                synthesized.contains("# RUN: %rook"),
                "synthesized RUN header",
            )?;
            total_cards = total_cards.saturating_add(1);
        }
    }
    ensure(total_cards >= 20, "expected >= 20 validated .spec cards")
}
