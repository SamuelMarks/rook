// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `FileCheck` pattern compiler supporting `[[VAR:regex]]` captures and `[[VAR]]` backreferences.
//!
//! Compiles human-readable `FileCheck` patterns into anchored-or-substring [`regex::Regex`]
//! matchers while maintaining deterministic variable bindings across directives.

use regex::Regex;
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::path::Path;

/// Compiled `FileCheck` pattern ready to match against candidate output text.
#[derive(Debug)]
pub struct CompiledPattern {
    /// Underlying compiled regular expression.
    regex: Regex,
    /// Variable names newly captured by `[[VAR:regex]]` blocks in this pattern.
    capture_names: Vec<String>,
}

impl CompiledPattern {
    /// Searches `haystack` for the leftmost match, returning `(byte_start, byte_end)` and
    /// updating `vars` with any newly captured `[[VAR:regex]]` values.
    ///
    /// # Arguments
    /// * `haystack` - Candidate line or text slice to search.
    /// * `vars` - Mutable variable symbol table updated when a match succeeds.
    ///
    /// # Returns
    /// `Some((start_byte, end_byte))` on match, or `None` when `haystack` does not match.
    pub fn find_and_bind(
        &self,
        haystack: &str,
        vars: &mut BTreeMap<String, String>,
    ) -> Option<(usize, usize)> {
        let caps = self.regex.captures(haystack)?;
        let full = caps.get_match();
        for name in &self.capture_names {
            let _ = caps
                .name(name)
                .map(|m| vars.insert(name.clone(), m.as_str().to_owned()));
        }
        Some((full.start(), full.end()))
    }
}

/// Compiles `raw_pattern` into a [`CompiledPattern`], resolving `[[VAR]]` against `vars`.
///
/// # Arguments
/// * `path` - Test file path for diagnostic error reporting.
/// * `raw_pattern` - Pattern text from a `CHECK*:` directive.
/// * `vars` - Currently bound `FileCheck` variables available for backreferences.
///
/// # Returns
/// Compiled [`CompiledPattern`].
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] if a `[[...]]` bracket is unclosed, a variable
/// name is invalid, an undefined variable is referenced, or a capture regex is invalid.
pub fn compile_pattern(
    path: &Path,
    raw_pattern: &str,
    vars: &BTreeMap<String, String>,
) -> RookResult<CompiledPattern> {
    let mut regex_src = String::new();
    let mut capture_names = Vec::new();
    let mut rest = raw_pattern;

    while let Some(open_idx) = rest.find("[[") {
        let literal_prefix = rest.get(..open_idx).unwrap_or("");
        regex_src.push_str(&regex::escape(literal_prefix));

        let after_open = rest.get(open_idx.saturating_add(2)..).unwrap_or("");
        let Some(close_idx) = after_open.find("]]") else {
            return Err(RookError::LitCheckFailure {
                path: path.to_path_buf(),
                message: format!("unclosed `[[` in FileCheck pattern `{raw_pattern}`"),
            });
        };

        let inside = after_open.get(..close_idx).unwrap_or("");
        rest = after_open.get(close_idx.saturating_add(2)..).unwrap_or("");

        if let Some((var_name, sub_regex)) = inside.split_once(':') {
            validate_var_name(path, var_name, sub_regex)?;
            regex_src.push_str("(?P<");
            regex_src.push_str(var_name);
            regex_src.push('>');
            regex_src.push_str(sub_regex);
            regex_src.push(')');
            capture_names.push(var_name.to_owned());
        } else {
            let Some(bound) = vars.get(inside) else {
                return Err(RookError::LitCheckFailure {
                    path: path.to_path_buf(),
                    message: format!("undefined FileCheck variable `[[{inside}]]`"),
                });
            };
            regex_src.push_str(&regex::escape(bound));
        }
    }

    regex_src.push_str(&regex::escape(rest));

    let regex = Regex::new(&regex_src).map_err(|err| RookError::LitCheckFailure {
        path: path.to_path_buf(),
        message: format!("invalid regex in FileCheck pattern `{raw_pattern}`: {err}"),
    })?;

    Ok(CompiledPattern {
        regex,
        capture_names,
    })
}

/// Validates a `[[NAME:REGEX]]` capture definition.
///
/// # Arguments
/// * `path` - Test file path for diagnostics.
/// * `var_name` - Proposed capture variable identifier.
/// * `sub_regex` - Regular expression body for the capture.
///
/// # Returns
/// `Ok(())` when `var_name` is a valid identifier and `sub_regex` is non-empty.
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] if `var_name` or `sub_regex` is invalid.
fn validate_var_name(path: &Path, var_name: &str, sub_regex: &str) -> RookResult<()> {
    let mut chars = var_name.chars();
    let valid_first = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let valid_rest = chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid_first || !valid_rest || sub_regex.is_empty() {
        return Err(RookError::LitCheckFailure {
            path: path.to_path_buf(),
            message: format!("invalid FileCheck capture `[[{var_name}:{sub_regex}]]`"),
        });
    }
    Ok(())
}
