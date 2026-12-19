// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.0–4.6 language standard selector (`RLanguageVersion`).
//!
//! Lives in `rook-error` (and is publicly re-exported by `rook-core`) so that
//! [`crate::RookError::FeatureRequiresNewerRVersion`] carries strongly-typed
//! `required` and `selected` language standards without circular crate dependencies.

use crate::{RookError, RookResult};
use core::fmt;

/// Chronologically ordered R 4.x language standard (`R 4.0` through `R 4.6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RLanguageVersion {
    /// R `4.0` (`2020-04-24`): `r"(...)"` raw strings and `stringsAsFactors = FALSE` default.
    R4_0,
    /// R `4.1` (`2021-05-18`): `|>` native pipe and `\(...)` shorthand function syntax.
    R4_1,
    /// R `4.2` (`2022-04-22`): `_` named placeholder in `|>` right-hand side calls (`x |> f(a = _)`).
    R4_2,
    /// R `4.3` (`2023-04-21`): `_$col`, `_[i]`, `_[[i]]`, and `_@slot` pipe extraction chains.
    R4_3,
    /// R `4.4` (`2024-04-24`): `%||%` null-coalescing default, `Tailcall()`, and `sort_by()` in `base`.
    R4_4,
    /// R `4.5` (`2025-04-11`): `use()` fine-grained package import and `grepv()`.
    R4_5,
    /// R `4.6` (`2026-04-24`): R 4.6 runtime metadata and `--strict-r46` static lint advisories.
    #[default]
    R4_6,
}

impl RLanguageVersion {
    /// Ordered array of all seven supported R 4.x language standard tiers (`R 4.0`..`R 4.6`).
    pub const ALL: [Self; 7] = [
        Self::R4_0,
        Self::R4_1,
        Self::R4_2,
        Self::R4_3,
        Self::R4_4,
        Self::R4_5,
        Self::R4_6,
    ];

    /// Parses a CLI or JSON R language standard token (`"r4.0"`..`"r4.6"`, `"R 4.0"`..`"R 4.6"`, or `"4.0"`..`"4.6"`).
    ///
    /// # Arguments
    /// * `raw` - User-supplied standard version string.
    ///
    /// # Returns
    /// Parsed [`RLanguageVersion`].
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) when `raw` does not match an R `4.0`–`4.6` tier.
    pub fn from_token(raw: &str) -> RookResult<Self> {
        let norm = raw.trim().to_ascii_lowercase();
        let stripped = norm
            .strip_prefix("r ")
            .or_else(|| norm.strip_prefix('r'))
            .unwrap_or(&norm);
        match stripped {
            "4.0" => Ok(Self::R4_0),
            "4.1" => Ok(Self::R4_1),
            "4.2" => Ok(Self::R4_2),
            "4.3" => Ok(Self::R4_3),
            "4.4" => Ok(Self::R4_4),
            "4.5" => Ok(Self::R4_5),
            "4.6" => Ok(Self::R4_6),
            _ => Err(RookError::UnsupportedTargetSpec {
                flag: "--std",
                value: raw.to_owned(),
                supported: "r4.0, r4.1, r4.2, r4.3, r4.4, r4.5, r4.6",
            }),
        }
    }

    /// Returns the canonical lowercase CLI/JSON token (`"r4.0"`..`"r4.6"`).
    ///
    /// # Returns
    /// Static CLI/JSON standard token string.
    #[must_use]
    pub const fn as_token(self) -> &'static str {
        match self {
            Self::R4_0 => "r4.0",
            Self::R4_1 => "r4.1",
            Self::R4_2 => "r4.2",
            Self::R4_3 => "r4.3",
            Self::R4_4 => "r4.4",
            Self::R4_5 => "r4.5",
            Self::R4_6 => "r4.6",
        }
    }

    /// Returns the human-readable standard display name (`"R 4.0"`..`"R 4.6"`).
    ///
    /// # Returns
    /// Static human-readable standard label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::R4_0 => "R 4.0",
            Self::R4_1 => "R 4.1",
            Self::R4_2 => "R 4.2",
            Self::R4_3 => "R 4.3",
            Self::R4_4 => "R 4.4",
            Self::R4_5 => "R 4.5",
            Self::R4_6 => "R 4.6",
        }
    }

    /// Returns the `minor.patch` string reported by `R.version$minor` under this target standard.
    ///
    /// # Returns
    /// Static `"minor.patch"` string (e.g., `"0.5"` for `R 4.0`, `"6.0"` for `R 4.6`).
    #[must_use]
    pub const fn minor_patch_str(self) -> &'static str {
        match self {
            Self::R4_0 => "0.5",
            Self::R4_1 => "1.3",
            Self::R4_2 => "2.3",
            Self::R4_3 => "3.3",
            Self::R4_4 => "4.3",
            Self::R4_5 => "5.0",
            Self::R4_6 => "6.0",
        }
    }

    /// Returns the `(year, month, day)` release date triple reported by `R.version` under this standard.
    ///
    /// # Returns
    /// Tuple `(year, month, day)` of static numeric strings.
    #[must_use]
    pub const fn release_ymd(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::R4_0 => ("2021", "03", "31"),
            Self::R4_1 => ("2022", "03", "10"),
            Self::R4_2 => ("2023", "03", "15"),
            Self::R4_3 => ("2024", "02", "29"),
            Self::R4_4 => ("2025", "02", "28"),
            Self::R4_5 => ("2025", "04", "11"),
            Self::R4_6 => ("2026", "04", "24"),
        }
    }

    /// Returns the canonical `R.version.string` banner corresponding to this target standard.
    ///
    /// # Returns
    /// Static `R.version.string` banner.
    #[must_use]
    pub const fn version_banner(self) -> &'static str {
        match self {
            Self::R4_0 => "R version 4.0.5 (2021-03-31) [rook]",
            Self::R4_1 => "R version 4.1.3 (2022-03-10) [rook]",
            Self::R4_2 => "R version 4.2.3 (2023-03-15) [rook]",
            Self::R4_3 => "R version 4.3.3 (2024-02-29) [rook]",
            Self::R4_4 => "R version 4.4.3 (2025-02-28) [rook]",
            Self::R4_5 => "R version 4.5.0 (2025-04-11) [rook]",
            Self::R4_6 => "R version 4.6.0 (2026-04-24) [rook]",
        }
    }

    /// Returns `true` when `self` supports features introduced in `required` (`self >= required`).
    ///
    /// # Arguments
    /// * `required` - Minimum [`RLanguageVersion`] needed by a language feature.
    ///
    /// # Returns
    /// `true` if `self` is at least `required`, `false` otherwise.
    #[must_use]
    pub fn supports(self, required: Self) -> bool {
        self >= required
    }
}

impl fmt::Display for RLanguageVersion {
    /// Formats [`RLanguageVersion`] as its human-readable standard name (`"R 4.0"`..`"R 4.6"`).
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
        f.write_str(self.display_name())
    }
}
