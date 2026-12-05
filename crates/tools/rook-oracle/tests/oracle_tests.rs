// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-oracle`.

use rook_error::{RookError, RookResult, ensure};
use rook_oracle::{
    GeneratedExpr, OracleBackend, OracleObservation, OsRscriptRunner, RBinOp, RscriptOracle,
    RscriptRunner, SplitMix64, freeze_golden_lit_test, generate_golden_batch, parse_oracle_wire,
    synthesize_expr,
};
use std::fs;
use std::path::{Path, PathBuf};

/// Cross-platform [`RscriptRunner`] stub returning canned wire output.
struct CannedRscriptRunner;

impl RscriptRunner for CannedRscriptRunner {
    /// Returns a valid `OK|double|3.5` wire frame.
    ///
    /// # Arguments
    /// * `_binary` - Ignored executable path.
    /// * `_args` - Ignored CLI arguments.
    ///
    /// # Returns
    /// Canned `(true, "OK|double|3.5", "")` tuple.
    ///
    /// # Errors
    /// Never fails.
    fn run(&self, _binary: &Path, _args: &[&str]) -> RookResult<(bool, String, String)> {
        Ok((true, "OK|double|3.5".to_owned(), String::new()))
    }
}

/// Deterministic in-memory [`OracleBackend`] used for fast, offline coverage tests.
struct MockOracle {
    /// Whether `observe` should return an error to exercise error propagation.
    should_fail: bool,
}

impl OracleBackend for MockOracle {
    /// Returns deterministic canned observations or a simulated error.
    ///
    /// # Arguments
    /// * `r_expr` - Generated clean-room R expression.
    ///
    /// # Returns
    /// [`OracleObservation`] based on expression length parity.
    ///
    /// # Errors
    /// Returns [`RookError::ToolQualityGate`] when `self.should_fail` is `true`.
    fn observe(&self, r_expr: &str) -> RookResult<OracleObservation> {
        if self.should_fail {
            return Err(RookError::ToolQualityGate {
                tool: "mock-oracle",
                message: "simulated oracle failure".to_owned(),
            });
        }
        if r_expr.len().is_multiple_of(2) {
            Ok(OracleObservation::Value {
                dput_repr: "1L".to_owned(),
                r_typeof: "integer".to_owned(),
            })
        } else {
            Ok(OracleObservation::RuntimeError)
        }
    }
}

/// Verifies `SplitMix64`, expression synthesis across seeds/depths, and R code formatting.
#[test]
fn prng_and_clean_room_generator_cover_all_ast_variants() -> RookResult<()> {
    let mut rng = SplitMix64::new(0x1234_5678_9abc_def0);
    ensure(rng.gen_index(0) == 0, "bound 0")?;
    ensure(rng.gen_index(1) == 0, "bound 1")?;

    // Generate 64 depth-2 expressions to deterministically exercise all atoms, ranges,
    // negative/positive integers, NA, logicals, Combine, and all 6 RBinOp variants.
    let mut combined_code = String::new();
    for _ in 0..64 {
        let expr = synthesize_expr(&mut rng, 2);
        combined_code.push_str(&expr.to_r_code());
        combined_code.push(';');
    }
    for expected_piece in ["NA_integer_", "NA_real_", "TRUE", "FALSE", "NA", "c(", ":"] {
        ensure(
            combined_code.contains(expected_piece),
            "expected AST construct in synthesized batch",
        )?;
    }

    // Explicit check on all RBinOp variants.
    let ops = [
        (RBinOp::Add, "+"),
        (RBinOp::Sub, "-"),
        (RBinOp::Mul, "*"),
        (RBinOp::Eq, "=="),
        (RBinOp::BitAnd, "&"),
        (RBinOp::BitOr, "|"),
    ];
    for (op, sym) in ops {
        let bin = GeneratedExpr::Binary {
            op,
            lhs: Box::new(GeneratedExpr::IntScalar(Some(-2))),
            rhs: Box::new(GeneratedExpr::IntScalar(Some(3))),
        };
        ensure(bin.to_r_code().contains(sym), "binop symbol")?;
    }
    Ok(())
}

/// Verifies wire parsing, golden `.R` freezing, batch writing, and `RscriptOracle` subprocess paths.
#[test]
fn wire_parser_batch_freezer_and_rscript_subprocess() -> RookResult<()> {
    ensure(
        parse_oracle_wire(
            "ERR
",
        )? == OracleObservation::RuntimeError,
        "ERR wire",
    )?;
    ensure(
        parse_oracle_wire("OK|integer|c(1L, 2L)")?
            == OracleObservation::Value {
                dput_repr: "c(1L, 2L)".to_owned(),
                r_typeof: "integer".to_owned(),
            },
        "OK wire",
    )?;
    ensure(parse_oracle_wire("GARBAGE").is_err(), "bad wire")?;
    ensure(
        parse_oracle_wire("OK|no_second_pipe").is_err(),
        "missing second |",
    )?;

    let val_lit = freeze_golden_lit_test(
        "1L + 2L",
        &OracleObservation::Value {
            dput_repr: "3L".to_owned(),
            r_typeof: "integer".to_owned(),
        },
        "s1",
    );
    ensure(val_lit.contains("identical(res, 3L)"), "value lit")?;
    let err_lit = freeze_golden_lit_test("stop('x')", &OracleObservation::RuntimeError, "s2");
    ensure(err_lit.contains("ORACLE_ERR"), "err lit")?;

    let base = std::env::temp_dir().join("rook_oracle_test_batch");
    let _ = fs::remove_dir_all(&base);
    let written = generate_golden_batch(7, 6, 2, &MockOracle { should_fail: false }, &base)?;
    ensure(written.len() == 6, "6 golden files written")?;

    ensure(
        generate_golden_batch(7, 2, 1, &MockOracle { should_fail: true }, &base).is_err(),
        "failing oracle propagates error",
    )?;

    // Exercise blocked output directory (`written[0]` is a regular file, not a directory).
    if let Some(first_file) = written.first() {
        ensure(
            matches!(
                generate_golden_batch(1, 1, 0, &MockOracle { should_fail: false }, first_file),
                Err(RookError::Io(_))
            ),
            "file-as-dir Io error",
        )?;
    }

    // Exercise `fs::write(&file_path, ...)` Io error when `oracle_0000.R` is an existing directory.
    let collide_dir = base.join("collide");
    fs::create_dir_all(collide_dir.join("oracle_0000.R"))?;
    ensure(
        matches!(
            generate_golden_batch(1, 1, 0, &MockOracle { should_fail: false }, &collide_dir),
            Err(RookError::Io(_))
        ),
        "dir-at-target-file Io error",
    )?;

    // Exercise `OsRscriptRunner` and `RscriptOracle` across Windows, Linux, and macOS without `/bin/sh`.
    let (rustc_ok, rustc_ver, _) = OsRscriptRunner.run(Path::new("rustc"), &["--version"])?;
    ensure(
        rustc_ok && rustc_ver.contains("rustc"),
        "OsRscriptRunner ok",
    )?;

    let oracle_ok = RscriptOracle::new(PathBuf::from("Rscript"));
    ensure(
        matches!(
            oracle_ok.observe_with_runner("1.5 + 2.0", &CannedRscriptRunner)?,
            OracleObservation::Value { .. }
        ),
        "RscriptOracle observe_with_runner ok",
    )?;

    let fake_fail = RscriptOracle::new(PathBuf::from("rustc"));
    ensure(
        matches!(
            fake_fail.observe("1"),
            Err(RookError::ToolQualityGate { .. })
        ),
        "non-zero Rscript exit",
    )?;

    let missing_bin = RscriptOracle::new(PathBuf::from("/nonexistent_rscript_99999"));
    ensure(
        matches!(missing_bin.observe("1"), Err(RookError::Io(_))),
        "missing Rscript Io error",
    )?;

    let _ = fs::remove_dir_all(&base);
    Ok(())
}
