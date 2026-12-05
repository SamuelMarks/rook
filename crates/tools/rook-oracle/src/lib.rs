// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R grammar fuzzer and black-box differential `Rscript` oracle (`rook-oracle`).
//!
//! Synthesizes deterministic, clean-room R expressions via a `SplitMix64` PRNG and
//! queries an external `Rscript --vanilla` binary strictly as a black-box subprocess
//! during offline golden test generation, freezing expected outputs into standalone
//! `Apache-2.0 WITH LLVM-exception` `rook-lit` test files.

use rook_error::{RookError, RookResult};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Portable deterministic 64-bit `SplitMix64` pseudo-random number generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitMix64 {
    /// Internal 64-bit state word.
    state: u64,
}

impl SplitMix64 {
    /// Creates a new [`SplitMix64`] generator from `seed`.
    ///
    /// # Arguments
    /// * `seed` - Arbitrary 64-bit seed value.
    ///
    /// # Returns
    /// Initialized [`SplitMix64`] generator.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Advances the state and produces the next deterministic `u64`.
    ///
    /// # Returns
    /// Next pseudo-random `u64` word.
    pub const fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Picks a bounded index in `0..upper_bound` (`0` if `upper_bound == 0`).
    ///
    /// # Arguments
    /// * `upper_bound` - Exclusive upper bound.
    ///
    /// # Returns
    /// Deterministic value in `0..upper_bound` (or `0` when `upper_bound <= 1`).
    pub const fn gen_index(&mut self, upper_bound: u64) -> u64 {
        match self.next_u64().checked_rem(upper_bound) {
            Some(rem) => rem,
            None => 0,
        }
    }
}

/// Binary operators generated in clean-room vector/scalar R expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RBinOp {
    /// `+` addition.
    Add,
    /// `-` subtraction.
    Sub,
    /// `*` multiplication.
    Mul,
    /// `==` elementwise equality.
    Eq,
    /// `&` vectorized Kleene AND.
    BitAnd,
    /// `|` vectorized Kleene OR.
    BitOr,
}

impl RBinOp {
    /// Returns the R operator token string.
    ///
    /// # Returns
    /// Static R infix token.
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Eq => "==",
            Self::BitAnd => "&",
            Self::BitOr => "|",
        }
    }
}

/// Strongly-typed clean-room R expression tree for differential test synthesis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeneratedExpr {
    /// Signed integer literal (`42L`) or `NA_integer_`.
    IntScalar(
        /// `Some(v)` for `vL`, or `None` for `NA_integer_`.
        Option<i16>,
    ),
    /// Double-precision literal (`"1.5"`, `"Inf"`, `"NaN"`, `"NA_real_"`).
    DoubleAtom(
        /// Canonical R numeric literal token.
        &'static str,
    ),
    /// Three-valued logical literal (`TRUE`, `FALSE`, `NA`).
    LogicalAtom(
        /// `Some(true)`, `Some(false)`, or `None` (`NA`).
        Option<bool>,
    ),
    /// `c(e1, e2, ...)` vector constructor.
    Combine(
        /// Element expressions.
        Vec<Self>,
    ),
    /// `start:end` compact integer range.
    Range {
        /// Inclusive start integer.
        start: i8,
        /// Inclusive end integer.
        end: i8,
    },
    /// Parenthesized binary operation `(lhs op rhs)`.
    Binary {
        /// Operator kind.
        op: RBinOp,
        /// Left operand.
        lhs: Box<Self>,
        /// Right operand.
        rhs: Box<Self>,
    },
}

impl GeneratedExpr {
    /// Formats this clean-room expression tree into valid R source code.
    ///
    /// # Returns
    /// Deterministic R expression string.
    #[must_use]
    pub fn to_r_code(&self) -> String {
        match self {
            Self::IntScalar(Some(v)) => {
                if *v < 0 {
                    format!("({v}L)")
                } else {
                    format!("{v}L")
                }
            }
            Self::IntScalar(None) => "NA_integer_".to_owned(),
            Self::DoubleAtom(tok) => (*tok).to_owned(),
            Self::LogicalAtom(Some(true)) => "TRUE".to_owned(),
            Self::LogicalAtom(Some(false)) => "FALSE".to_owned(),
            Self::LogicalAtom(None) => "NA".to_owned(),
            Self::Combine(elems) => {
                let parts: Vec<String> = elems.iter().map(Self::to_r_code).collect();
                format!("c({})", parts.join(", "))
            }
            Self::Range { start, end } => format!("({start}L:{end}L)"),
            Self::Binary { op, lhs, rhs } => {
                format!(
                    "({} {} {})",
                    lhs.to_r_code(),
                    op.as_r_str(),
                    rhs.to_r_code()
                )
            }
        }
    }
}

/// Synthesizes a deterministic clean-room [`GeneratedExpr`] using `rng` up to `max_depth`.
///
/// # Arguments
/// * `rng` - Mutable `SplitMix64` generator.
/// * `max_depth` - Maximum expression nesting depth (`0` produces leaf atoms/ranges).
///
/// # Returns
/// Generated [`GeneratedExpr`].
#[must_use]
pub fn synthesize_expr(rng: &mut SplitMix64, max_depth: u8) -> GeneratedExpr {
    if max_depth == 0 {
        return match rng.gen_index(4) {
            0 => {
                let raw = rng.gen_index(7);
                if raw == 0 {
                    GeneratedExpr::IntScalar(None)
                } else {
                    let signed = i16::try_from(raw).unwrap_or(1).saturating_sub(3);
                    GeneratedExpr::IntScalar(Some(signed))
                }
            }
            1 => {
                const ATOMS: [&str; 5] = ["0.0", "1.5", "-2.25", "NA_real_", "NaN"];
                let idx = usize::try_from(rng.gen_index(5)).unwrap_or(0);
                GeneratedExpr::DoubleAtom(ATOMS.get(idx).copied().unwrap_or("0.0"))
            }
            2 => match rng.gen_index(3) {
                0 => GeneratedExpr::LogicalAtom(Some(true)),
                1 => GeneratedExpr::LogicalAtom(Some(false)),
                _ => GeneratedExpr::LogicalAtom(None),
            },
            _ => {
                let s = i8::try_from(rng.gen_index(5)).unwrap_or(1);
                let e = i8::try_from(rng.gen_index(5)).unwrap_or(3);
                GeneratedExpr::Range { start: s, end: e }
            }
        };
    }

    let next_depth = max_depth.saturating_sub(1);
    if rng.gen_index(3) == 0 {
        let len = usize::try_from(rng.gen_index(3).saturating_add(1)).unwrap_or(1);
        let mut items = Vec::with_capacity(len);
        for _ in 0..len {
            items.push(synthesize_expr(rng, next_depth));
        }
        GeneratedExpr::Combine(items)
    } else {
        const OPS: [RBinOp; 6] = [
            RBinOp::Add,
            RBinOp::Sub,
            RBinOp::Mul,
            RBinOp::Eq,
            RBinOp::BitAnd,
            RBinOp::BitOr,
        ];
        let op_idx = usize::try_from(rng.gen_index(6)).unwrap_or(0);
        let op = OPS.get(op_idx).copied().unwrap_or(RBinOp::Add);
        let lhs = Box::new(synthesize_expr(rng, next_depth));
        let rhs = Box::new(synthesize_expr(rng, next_depth));
        GeneratedExpr::Binary { op, lhs, rhs }
    }
}

/// Observable black-box outcome captured from evaluating a clean-room R expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OracleObservation {
    /// Expression evaluated to a value with canonical `dput` representation and `typeof`.
    Value {
        /// Single-line `deparse` / `dput` representation of the result.
        dput_repr: String,
        /// R `typeof(res)` string (e.g., `"integer"`, `"double"`, `"logical"`).
        r_typeof: String,
    },
    /// Expression signaled a runtime error condition.
    RuntimeError,
}

/// Black-box oracle interface decouplable from the external `Rscript` binary in unit tests.
pub trait OracleBackend {
    /// Evaluates `r_expr` in an isolated vanilla R session and captures its [`OracleObservation`].
    ///
    /// # Arguments
    /// * `r_expr` - Self-contained clean-room R expression string.
    ///
    /// # Returns
    /// Captured [`OracleObservation`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] or [`RookError::ToolQualityGate`] if the oracle process fails.
    fn observe(&self, r_expr: &str) -> RookResult<OracleObservation>;
}

/// Subprocess boundary port decoupling [`RscriptOracle`] from OS shell scripts in unit tests.
pub trait RscriptRunner {
    /// Invokes `binary` with `args` and returns `(exit_ok, stdout, stderr)`.
    ///
    /// # Arguments
    /// * `binary` - Executable path to spawn.
    /// * `args` - Command-line arguments.
    ///
    /// # Returns
    /// Tuple `(succeeded, stdout_utf8, stderr_utf8)`.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if process spawning fails.
    fn run(&self, binary: &Path, args: &[&str]) -> RookResult<(bool, String, String)>;
}

/// Production [`RscriptRunner`] backed by [`std::process::Command`].
#[derive(Debug, Clone, Copy, Default)]
pub struct OsRscriptRunner;

impl RscriptRunner for OsRscriptRunner {
    /// Spawns `binary` with `args` via [`std::process::Command`].
    ///
    /// # Arguments
    /// * `binary` - Executable path to spawn.
    /// * `args` - Command-line arguments.
    ///
    /// # Returns
    /// Tuple `(succeeded, stdout_utf8, stderr_utf8)`.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `binary` if spawning fails.
    fn run(&self, binary: &Path, args: &[&str]) -> RookResult<(bool, String, String)> {
        let out = Command::new(binary)
            .args(args)
            .output()
            .map_err(|e| RookError::io_with_path(binary, e))?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }
}

/// External subprocess [`OracleBackend`] invoking `Rscript --vanilla` strictly as a black box.
#[derive(Debug, Clone)]
pub struct RscriptOracle {
    /// Path to external `Rscript` executable.
    pub rscript_bin: PathBuf,
}

impl RscriptOracle {
    /// Constructs an [`RscriptOracle`] pointing to `rscript_bin`.
    ///
    /// # Arguments
    /// * `rscript_bin` - Path or command name for `Rscript`.
    ///
    /// # Returns
    /// Configured [`RscriptOracle`].
    #[must_use]
    pub const fn new(rscript_bin: PathBuf) -> Self {
        Self { rscript_bin }
    }

    /// Evaluates `r_expr` through `runner` and parses the `OK|<typeof>|<dput>` or `ERR` wire line.
    ///
    /// # Arguments
    /// * `r_expr` - Clean-room R expression to evaluate.
    /// * `runner` - [`RscriptRunner`] subprocess port.
    ///
    /// # Returns
    /// Parsed [`OracleObservation`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on spawn failure or [`RookError::ToolQualityGate`] on non-zero exit
    /// or malformed wire output.
    pub fn observe_with_runner(
        &self,
        r_expr: &str,
        runner: &dyn RscriptRunner,
    ) -> RookResult<OracleObservation> {
        let script = format!(
            "tryCatch({{ v <- ({r_expr}); cat('OK|', typeof(v), '|', paste(deparse(v, control = c('keepNA', 'keepInteger', 'niceNames')), collapse = ' '), sep = '') }}, error = function(e) cat('ERR'))"
        );
        let (ok, stdout, stderr) = runner.run(&self.rscript_bin, &["--vanilla", "-e", &script])?;
        if !ok {
            return Err(RookError::ToolQualityGate {
                tool: "rook-oracle",
                message: stderr,
            });
        }
        parse_oracle_wire(&stdout)
    }
}

impl OracleBackend for RscriptOracle {
    /// Invokes `Rscript --vanilla -e <wrapper>` and parses `OK|<typeof>|<dput>` or `ERR`.
    ///
    /// # Arguments
    /// * `r_expr` - Clean-room R expression to evaluate.
    ///
    /// # Returns
    /// Parsed [`OracleObservation`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if spawning `Rscript` fails, or [`RookError::ToolQualityGate`]
    /// if `Rscript` exits non-zero or emits unexpected protocol output.
    fn observe(&self, r_expr: &str) -> RookResult<OracleObservation> {
        self.observe_with_runner(r_expr, &OsRscriptRunner)
    }
}

/// Parses the wire line emitted by [`RscriptOracle::observe`].
///
/// # Arguments
/// * `stdout` - Captured UTF-8 stdout from the oracle wrapper expression.
///
/// # Returns
/// Parsed [`OracleObservation`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if `stdout` does not match `ERR` or `OK|<type>|<dput>`.
pub fn parse_oracle_wire(stdout: &str) -> RookResult<OracleObservation> {
    let trimmed = stdout.trim();
    if trimmed == "ERR" {
        return Ok(OracleObservation::RuntimeError);
    }
    if let Some(rest) = trimmed.strip_prefix("OK|")
        && let Some((ty, dput)) = rest.split_once('|')
    {
        return Ok(OracleObservation::Value {
            dput_repr: dput.to_owned(),
            r_typeof: ty.to_owned(),
        });
    }
    Err(RookError::ToolQualityGate {
        tool: "rook-oracle",
        message: format!("malformed oracle wire output `{trimmed}`"),
    })
}

/// Freezes a clean-room R expression and its [`OracleObservation`] into a standalone
/// `Apache-2.0 WITH LLVM-exception` `rook-lit` `.R` golden test file.
///
/// # Arguments
/// * `r_expr` - Clean-room R expression under test.
/// * `obs` - Expected [`OracleObservation`] captured from the oracle.
/// * `seed_tag` - Provenance seed identifier recorded in header comments.
///
/// # Returns
/// Complete `.R` `rook-lit` test file text requiring zero runtime access to GNU R.
#[must_use]
pub fn freeze_golden_lit_test(r_expr: &str, obs: &OracleObservation, seed_tag: &str) -> String {
    let lf = char::from(0x0A);
    let header = format!(
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception{lf}# Clean-Room-Oracle-Seed: {seed_tag}{lf}# RUN: %rook run %s{lf}"
    );
    match obs {
        OracleObservation::Value {
            dput_repr,
            r_typeof,
        } => format!(
            r#"{header}# CHECK: [1] "{r_typeof}"{lf}# CHECK-NEXT: [1] TRUE{lf}res <- {r_expr}{lf}print(typeof(res)){lf}print(identical(res, {dput_repr})){lf}"#
        ),
        OracleObservation::RuntimeError => format!(
            r#"{header}# CHECK: [1] "ORACLE_ERR"{lf}print(tryCatch({{ {r_expr}; "OK" }}, error = function(e) "ORACLE_ERR")){lf}"#
        ),
    }
}

/// Writes a batch of deterministic oracle-generated golden `.R` files into `out_dir`.
///
/// # Arguments
/// * `seed` - Starting `SplitMix64` seed.
/// * `count` - Number of golden `.R` files to generate.
/// * `max_depth` - Maximum expression tree depth.
/// * `oracle` - Black-box [`OracleBackend`] queried for expected outcomes.
/// * `out_dir` - Output directory where `oracle_XXXX.R` files are written.
///
/// # Returns
/// Vector of written golden `.R` file paths.
///
/// # Errors
/// Returns [`RookError::Io`] or [`RookError::ToolQualityGate`] if directory creation,
/// oracle evaluation, or file writing fails.
pub fn generate_golden_batch(
    seed: u64,
    count: usize,
    max_depth: u8,
    oracle: &dyn OracleBackend,
    out_dir: &Path,
) -> RookResult<Vec<PathBuf>> {
    std::fs::create_dir_all(out_dir).map_err(|e| RookError::io_with_path(out_dir, e))?;
    let mut rng = SplitMix64::new(seed);
    let mut written = Vec::with_capacity(count);

    for i in 0..count {
        let expr = synthesize_expr(&mut rng, max_depth);
        let code = expr.to_r_code();
        let obs = oracle.observe(&code)?;
        let tag = format!("seed-{seed}-case-{i}");
        let lit_text = freeze_golden_lit_test(&code, &obs, &tag);
        let file_path = out_dir.join(format!("oracle_{i:04}.R"));
        std::fs::write(&file_path, lit_text).map_err(|e| RookError::io_with_path(&file_path, e))?;
        written.push(file_path);
    }

    Ok(written)
}
