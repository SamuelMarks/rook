// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! SPDX-verified permissive R corpus harvester (`rook-cran-harvest`).
//!
//! Enforces Rook's clean-room copyleft firewall when importing upstream syntax and
//! base-R assertions from `tree-sitter-r`, `posit-dev/air`, `posit-dev/ark`, and
//! pure-permissive CRAN `testthat` suites (`MIT`, `Apache-2.0`, `BSD-2-Clause`,
//! `BSD-3-Clause`, `CC0-1.0`).

use core::fmt;
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Verified permissive SPDX license accepted for upstream test harvesting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissiveSpdx {
    /// `MIT` license.
    Mit,
    /// `Apache-2.0` license.
    Apache2,
    /// `BSD-2-Clause` license.
    Bsd2Clause,
    /// `BSD-3-Clause` license.
    Bsd3Clause,
    /// `CC0-1.0` public-domain dedication.
    Cc0,
}

impl PermissiveSpdx {
    /// Returns the canonical SPDX identifier string.
    ///
    /// # Returns
    /// Static SPDX identifier (`"MIT"`, `"Apache-2.0"`, etc.).
    #[must_use]
    pub const fn as_spdx_str(self) -> &'static str {
        match self {
            Self::Mit => "MIT",
            Self::Apache2 => "Apache-2.0",
            Self::Bsd2Clause => "BSD-2-Clause",
            Self::Bsd3Clause => "BSD-3-Clause",
            Self::Cc0 => "CC0-1.0",
        }
    }
}

impl fmt::Display for PermissiveSpdx {
    /// Formats [`PermissiveSpdx`] as its canonical SPDX string.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_spdx_str())
    }
}

/// Validated metadata extracted from an upstream `DESCRIPTION` manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageMetadata {
    /// Upstream package or repository name.
    pub package_name: String,
    /// Upstream version string.
    pub version: String,
    /// Verified permissive SPDX license.
    pub license: PermissiveSpdx,
    /// Copyright / author attribution line for `third_party/NOTICE`.
    pub attribution: String,
}

/// Kind of harvested R test case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarvestKind {
    /// Syntax parse + round-trip unparse test (`%rook_fc1 --unparse`).
    SyntaxRoundTrip,
    /// Runtime base-R equality assertion (`identical(actual, expected)`).
    EvalEqual {
        /// Expected R expression string.
        expected_expr: String,
    },
    /// Runtime base-R error expectation (`tryCatch` must catch an error).
    EvalError,
}

/// Self-contained harvested R test case ready for conversion into a `rook-lit` `.R` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarvestedCase {
    /// Sanitized `snake_case` test identifier.
    pub name: String,
    /// Self-contained R expression or snippet.
    pub r_code: String,
    /// Verification mode (`SyntaxRoundTrip`, `EvalEqual`, or `EvalError`).
    pub kind: HarvestKind,
}

/// Parses and validates a CRAN `DESCRIPTION` manifest, rejecting any copyleft or compound
/// license expression (`GPL`, `LGPL`, `AGPL`, `GFDL`, `|`, or unrecognized license).
///
/// # Arguments
/// * `description_text` - Full UTF-8 text of a CRAN `DESCRIPTION` file.
///
/// # Returns
/// Verified [`PackageMetadata`] when the package uses an unambiguous permissive license.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if required fields (`Package`, `Version`,
/// `License`) are missing or if the license is copyleft, dual-licensed, or unrecognized.
pub fn verify_cran_description(description_text: &str) -> RookResult<PackageMetadata> {
    let fields = parse_dcf_fields(description_text);
    let package_name =
        fields
            .get("Package")
            .cloned()
            .ok_or_else(|| RookError::ToolQualityGate {
                tool: "rook-cran-harvest",
                message: "DESCRIPTION missing `Package` field".to_owned(),
            })?;
    let version = fields
        .get("Version")
        .cloned()
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "rook-cran-harvest",
            message: "DESCRIPTION missing `Version` field".to_owned(),
        })?;
    let raw_license = fields
        .get("License")
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "rook-cran-harvest",
            message: "DESCRIPTION missing `License` field".to_owned(),
        })?;

    let license = parse_strict_permissive_license(raw_license)?;
    let attribution = fields
        .get("Copyright")
        .or_else(|| fields.get("Author"))
        .cloned()
        .unwrap_or_else(|| format!("{package_name} authors"));

    Ok(PackageMetadata {
        package_name,
        version,
        license,
        attribution,
    })
}

/// Parses simple Debian Control Format (`Key: Value`) lines with indented continuations.
///
/// # Arguments
/// * `text` - Raw DCF text.
///
/// # Returns
/// Map of field names to trimmed values.
fn parse_dcf_fields(text: &str) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut current_key: Option<String> = None;

    let tab = char::from(0x09);
    for line in text.lines() {
        if line.starts_with(' ') || line.starts_with(tab) {
            if let Some(key) = &current_key {
                let _ = map.get_mut(key).map(|val| {
                    val.push(' ');
                    val.push_str(line.trim());
                });
            }
        } else if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_owned();
            let _ = map.insert(key.clone(), v.trim().to_owned());
            current_key = Some(key);
        }
    }
    map
}

/// Strictly classifies a CRAN `License:` string into [`PermissiveSpdx`] or rejects it.
///
/// # Arguments
/// * `raw` - Raw `License:` field string from `DESCRIPTION`.
///
/// # Returns
/// Validated [`PermissiveSpdx`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if `raw` contains `|`, `GPL`, or any unapproved license.
pub fn parse_strict_permissive_license(raw: &str) -> RookResult<PermissiveSpdx> {
    let upper = raw.to_ascii_uppercase();
    if upper.contains("GPL") || upper.contains("GFDL") || upper.contains('|') {
        return Err(RookError::ToolQualityGate {
            tool: "rook-cran-harvest",
            message: format!("rejected copyleft or compound license `{raw}`"),
        });
    }

    let normalized = raw.split('+').next().unwrap_or(raw).trim();

    match normalized {
        "MIT" => Ok(PermissiveSpdx::Mit),
        "Apache-2.0"
        | "Apache License 2.0"
        | "Apache License (>= 2.0)"
        | "Apache License (== 2.0)" => Ok(PermissiveSpdx::Apache2),
        "BSD_2_clause" | "BSD-2-Clause" => Ok(PermissiveSpdx::Bsd2Clause),
        "BSD_3_clause" | "BSD-3-Clause" => Ok(PermissiveSpdx::Bsd3Clause),
        "CC0" | "CC0-1.0" => Ok(PermissiveSpdx::Cc0),
        _ => Err(RookError::ToolQualityGate {
            tool: "rook-cran-harvest",
            message: format!("unrecognized or non-allowlisted license `{raw}`"),
        }),
    }
}

/// Extracts syntax round-trip test cases from a `tree-sitter-r` `===` / `---` corpus file.
///
/// # Arguments
/// * `corpus_text` - Full UTF-8 text of a `tree-sitter` corpus `.txt` file.
///
/// # Returns
/// Vector of [`HarvestedCase`] entries with [`HarvestKind::SyntaxRoundTrip`].
#[must_use]
pub fn extract_tree_sitter_corpus(corpus_text: &str) -> Vec<HarvestedCase> {
    let lines: Vec<&str> = corpus_text.lines().collect();
    let mut cases = Vec::new();
    let mut i: usize = 0;
    let lf = char::from(0x0A);

    while let Some(&line) = lines.get(i) {
        if is_eq_fence(line)
            && let Some(&title_line) = lines.get(i.saturating_add(1))
            && let Some(&close_fence) = lines.get(i.saturating_add(2))
            && is_eq_fence(close_fence)
        {
            let title = sanitize_identifier(title_line);
            let mut code_lines = Vec::new();
            let mut cursor = i.saturating_add(3);
            while let Some(&body_line) = lines.get(cursor) {
                if is_dash_fence(body_line) {
                    break;
                }
                code_lines.push(body_line);
                cursor = cursor.saturating_add(1);
            }
            let r_code = code_lines.join(&lf.to_string()).trim().to_owned();
            if !r_code.is_empty() {
                cases.push(HarvestedCase {
                    name: title,
                    r_code,
                    kind: HarvestKind::SyntaxRoundTrip,
                });
            }
            i = cursor.saturating_add(1);
            continue;
        }
        i = i.saturating_add(1);
    }
    cases
}

/// Checks whether `line` is a `tree-sitter` `===...` header fence (`>= 3` `=` chars).
///
/// # Arguments
/// * `line` - Candidate line.
///
/// # Returns
/// `true` if `line` consists of at least 3 `=` characters.
fn is_eq_fence(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3 && t.bytes().all(|b| b == b'=')
}

/// Checks whether `line` is a `tree-sitter` `---...` tree separator fence (`>= 3` `-` chars).
///
/// # Arguments
/// * `line` - Candidate line.
///
/// # Returns
/// `true` if `line` consists of at least 3 `-` characters.
fn is_dash_fence(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3 && t.bytes().all(|b| b == b'-')
}

/// Extracts self-contained base-R assertions from `testthat` lines (`expect_identical`,
/// `expect_equal`, `expect_true`, `expect_false`, `expect_error`).
///
/// Automatically filters out expressions referencing C FFI (`.Call`, `.External`, `.C`)
/// or external namespace operators (`::`, `:::`).
///
/// # Arguments
/// * `test_source` - UTF-8 source of a permissive `tests/testthat/test-*.R` file.
///
/// # Returns
/// Vector of self-contained [`HarvestedCase`] assertions.
#[must_use]
pub fn extract_testthat_assertions(test_source: &str) -> Vec<HarvestedCase> {
    let mut out = Vec::new();
    for (idx, raw_line) in test_source.lines().enumerate() {
        let trimmed = raw_line.trim();
        if !is_self_contained_base_r(trimmed) {
            continue;
        }
        let case_name = format!("line_{}", idx.saturating_add(1));
        if let Some(inner) =
            strip_call(trimmed, "expect_identical").or_else(|| strip_call(trimmed, "expect_equal"))
        {
            if let Some((lhs, rhs)) = split_top_level_comma(inner) {
                out.push(HarvestedCase {
                    name: case_name,
                    r_code: lhs.trim().to_owned(),
                    kind: HarvestKind::EvalEqual {
                        expected_expr: rhs.trim().to_owned(),
                    },
                });
            }
        } else if let Some(inner) = strip_call(trimmed, "expect_true") {
            out.push(HarvestedCase {
                name: case_name,
                r_code: inner.trim().to_owned(),
                kind: HarvestKind::EvalEqual {
                    expected_expr: "TRUE".to_owned(),
                },
            });
        } else if let Some(inner) = strip_call(trimmed, "expect_false") {
            out.push(HarvestedCase {
                name: case_name,
                r_code: inner.trim().to_owned(),
                kind: HarvestKind::EvalEqual {
                    expected_expr: "FALSE".to_owned(),
                },
            });
        } else if let Some(inner) = strip_call(trimmed, "expect_error") {
            let expr = split_top_level_comma(inner).map_or(inner, |(first, _)| first);
            out.push(HarvestedCase {
                name: case_name,
                r_code: expr.trim().to_owned(),
                kind: HarvestKind::EvalError,
            });
        }
    }
    out
}

/// Verifies that an R snippet does not invoke package namespaces, FFI, or external files.
///
/// # Arguments
/// * `snippet` - Trimmed R expression line.
///
/// # Returns
/// `true` if free of external package/FFI markers, `false` otherwise.
fn is_self_contained_base_r(snippet: &str) -> bool {
    const FORBIDDEN: [&str; 7] = [
        ".Call(",
        ".External(",
        ".C(",
        "::",
        "library(",
        "require(",
        "test_path(",
    ];
    !FORBIDDEN.iter().any(|bad| snippet.contains(bad))
}

/// Strips `func_name(...)` from a single-line call expression, returning the argument slice.
///
/// # Arguments
/// * `line` - Trimmed R line.
/// * `func_name` - Callee identifier to match.
///
/// # Returns
/// `Some(&str)` inside outer parentheses when matched, otherwise `None`.
fn strip_call<'a>(line: &'a str, func_name: &str) -> Option<&'a str> {
    let after_name = line.strip_prefix(func_name)?.trim_start();
    let after_open = after_name.strip_prefix('(')?;
    after_open.strip_suffix(')')
}

/// Splits an argument list on the first top-level comma outside nested `()`, `[]`, and `""`.
///
/// # Arguments
/// * `args` - Raw argument list slice.
///
/// # Returns
/// `Some((first_arg, rest_args))` if a top-level comma exists, else `None`.
fn split_top_level_comma(args: &str) -> Option<(&str, &str)> {
    let mut depth: u32 = 0;
    let mut in_quotes = false;
    for (idx, ch) in args.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes {
            match ch {
                '(' | '[' | '{' => depth = depth.saturating_add(1),
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    let left = args.get(..idx).unwrap_or("");
                    let right = args.get(idx.saturating_add(1)..).unwrap_or("");
                    return Some((left, right));
                }
                _ => {}
            }
        }
    }
    None
}

/// Sanitizes an arbitrary title string into a lowercase ASCII `snake_case` identifier.
///
/// # Arguments
/// * `raw` - Raw human-readable test title.
///
/// # Returns
/// Non-empty ASCII identifier suitable for filenames.
fn sanitize_identifier(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "case".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Renders a [`HarvestedCase`] and its [`PackageMetadata`] into a standalone `rook-lit` `.R` file.
///
/// # Arguments
/// * `case` - Harvested test case.
/// * `meta` - Verified upstream permissive package metadata.
///
/// # Returns
/// Complete `.R` test file string starting with the mandatory SPDX header.
#[must_use]
pub fn render_lit_test(case: &HarvestedCase, meta: &PackageMetadata) -> String {
    let lf = char::from(0x0A);
    let header = format!(
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception{lf}# Upstream-Source: {} {} ({}) — {}{lf}",
        meta.package_name, meta.version, meta.license, meta.attribution
    );
    match &case.kind {
        HarvestKind::SyntaxRoundTrip => format!(
            "{header}# RUN: %rook_fc1 --unparse %s{lf}{}{lf}",
            case.r_code
        ),
        HarvestKind::EvalEqual { expected_expr } => format!(
            "{header}# RUN: %rook run %s{lf}# CHECK: [1] TRUE{lf}print(identical({}, {})){lf}",
            case.r_code, expected_expr
        ),
        HarvestKind::EvalError => format!(
            r#"{header}# RUN: %rook run %s{lf}# CHECK: [1] "ERROR"{lf}print(tryCatch({{ {}; "OK" }}, error = function(e) "ERROR")){lf}"#,
            case.r_code
        ),
    }
}

/// Hexagonal filesystem port for [`record_notice_attribution_with_fs`].
pub trait NoticeFs {
    /// Reads UTF-8 text from `path`.
    ///
    /// # Arguments
    /// * `path` - File path to read.
    ///
    /// # Returns
    /// Owned UTF-8 file contents.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on read failure.
    fn read_to_string(&self, path: &Path) -> RookResult<String>;

    /// Writes `contents` to `path`.
    ///
    /// # Arguments
    /// * `path` - Destination file path.
    /// * `contents` - UTF-8 text to write.
    ///
    /// # Returns
    /// `Ok(())` on write completion.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on write failure.
    fn write_str(&self, path: &Path, contents: &str) -> RookResult<()>;
}

/// Production [`NoticeFs`] backed by `std::fs`.
#[derive(Debug, Clone, Copy, Default)]
pub struct StdNoticeFs;

impl NoticeFs for StdNoticeFs {
    /// Reads `path` via `std::fs::read_to_string`.
    ///
    /// # Arguments
    /// * `path` - File path to read.
    ///
    /// # Returns
    /// Owned UTF-8 string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `path` on failure.
    fn read_to_string(&self, path: &Path) -> RookResult<String> {
        fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))
    }

    /// Writes `contents` to `path` via `std::fs::write`.
    ///
    /// # Arguments
    /// * `path` - Destination file path.
    /// * `contents` - UTF-8 payload.
    ///
    /// # Returns
    /// `Ok(())` on write completion.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `path` on failure.
    fn write_str(&self, path: &Path, contents: &str) -> RookResult<()> {
        fs::write(path, contents).map_err(|e| RookError::io_with_path(path, e))
    }
}

/// Idempotently appends an attribution entry for `meta` into `notice_path` via `fs_port`.
///
/// # Arguments
/// * `notice_path` - Path to `third_party/NOTICE`.
/// * `meta` - Verified upstream package metadata.
/// * `fs_port` - [`NoticeFs`] filesystem implementation.
///
/// # Returns
/// `Ok(true)` if a new attribution line was appended, or `Ok(false)` if already present.
///
/// # Errors
/// Returns [`RookError::Io`] if reading or writing `notice_path` fails.
pub fn record_notice_attribution_with_fs(
    notice_path: &Path,
    meta: &PackageMetadata,
    fs_port: &dyn NoticeFs,
) -> RookResult<bool> {
    let existing = fs_port.read_to_string(notice_path)?;
    let entry = format!(
        "- {} {} ({}) — Copyright / Authors: {}",
        meta.package_name, meta.version, meta.license, meta.attribution
    );
    if existing.contains(&entry) {
        return Ok(false);
    }
    let lf = char::from(0x0A);
    let updated = format!("{existing}{lf}{entry}{lf}");
    fs_port.write_str(notice_path, &updated)?;
    Ok(true)
}

/// Idempotently appends an attribution entry for `meta` into `third_party/NOTICE`.
///
/// # Arguments
/// * `notice_path` - Path to `third_party/NOTICE`.
/// * `meta` - Verified upstream package metadata.
///
/// # Returns
/// `Ok(true)` if a new attribution line was appended, or `Ok(false)` if already present.
///
/// # Errors
/// Returns [`RookError::Io`] if reading or writing `notice_path` fails.
pub fn record_notice_attribution(notice_path: &Path, meta: &PackageMetadata) -> RookResult<bool> {
    record_notice_attribution_with_fs(notice_path, meta, &StdNoticeFs)
}
