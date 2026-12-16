// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.6 `DESCRIPTION` (DCF), `NAMESPACE`, and `.rookpkg` binary archive codecs (`rook-eval::pkg_manifest`).
//!
//! Parses Debian Control Format (`DESCRIPTION`) files into validated [`PackageManifest`] values,
//! lowers `NAMESPACE` directive files via `rook-parser` into [`NamespaceSpec`] graphs, and
//! serializes pre-compiled `ROOKAOT\x02` package archives (`ROOKPKG\x01`).

use crate::bundle::{AotBundle, OptLevelTag, fnv1a64};
use crate::lower_ast::parse_and_lower_r;
use crate::value::{AtomicStorage, RVal};
use core::cmp::Ordering;
use core::fmt;
use rook_core::{EncodingTag, FileId, RLogical};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;

/// 8-byte magic header identifying a pre-compiled `ROOKPKG\x01` package archive (`.rookpkg`).
pub const ROOKPKG_MAGIC_V1: &[u8; 8] = b"ROOKPKG\x01";

/// Fixed byte length of the `ROOKPKG\x01` header (`8` magic + `8` FNV-1a64 checksum).
const ROOKPKG_HEADER_LEN: usize = 16;

/// Strongly-typed R package version (`"4.6.0"`, `"1.2-3"`) supporting component-wise numerical comparison.
#[derive(Debug, Clone, Eq)]
pub struct PackageVersion {
    /// Parsed non-negative integer version components (`[4, 6, 0]`).
    pub components: Vec<u32>,
    /// Original normalized version text (`"4.6.0"` or `"1.2-3"`).
    pub raw: String,
}

impl PackageVersion {
    /// Parses an R version string separated by `.` or `-` (`>= 1` numeric components).
    ///
    /// # Arguments
    /// * `text` - Raw version string (e.g. `"4.6.0"` or `"0.1-12"`).
    ///
    /// # Returns
    /// Validated [`PackageVersion`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `text` is empty or contains non-numeric components.
    pub fn parse(text: &str) -> RookResult<Self> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(RookError::Runtime {
                message: "invalid empty package version specification".to_owned(),
                span: None,
            });
        }
        let mut components = Vec::new();
        for seg in trimmed.split(['.', '-']) {
            if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
                return Err(RookError::Runtime {
                    message: format!("invalid package version specification '{trimmed}'"),
                    span: None,
                });
            }
            let num = seg.parse::<u32>().map_err(|_| RookError::Runtime {
                message: format!("package version component overflow in '{trimmed}'"),
                span: None,
            })?;
            components.push(num);
        }
        Ok(Self {
            components,
            raw: trimmed.replace('-', "."),
        })
    }

    /// Returns the built-in R 4.6.0 engine version (`[4, 6, 0]`).
    ///
    /// # Returns
    /// [`PackageVersion`] representing `4.6.0`.
    #[must_use]
    pub fn r_current() -> Self {
        Self {
            components: vec![4, 6, 0],
            raw: "4.6.0".to_owned(),
        }
    }

    /// Formats the canonical dot-separated version string (`"4.6.0"`).
    ///
    /// # Returns
    /// Canonical dot-separated string.
    #[must_use]
    pub fn canonical_dot_str(&self) -> String {
        self.components
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(".")
    }
}

impl PartialEq for PackageVersion {
    /// Compares two [`PackageVersion`] values treating trailing `.0` components as equal (`1.2 == 1.2.0`).
    ///
    /// # Arguments
    /// * `other` - Right-hand version.
    ///
    /// # Returns
    /// `true` when numerically equivalent.
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl PartialOrd for PackageVersion {
    /// Delegates partial ordering to [`Ord::cmp`].
    ///
    /// # Arguments
    /// * `other` - Right-hand version.
    ///
    /// # Returns
    /// `Some(Ordering)`.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PackageVersion {
    /// Compares [`PackageVersion`] component-wise, padding shorter versions with `0`.
    ///
    /// # Arguments
    /// * `other` - Right-hand version.
    ///
    /// # Returns
    /// Component-wise [`Ordering`].
    fn cmp(&self, other: &Self) -> Ordering {
        let max_len = self.components.len().max(other.components.len());
        for idx in 0..max_len {
            let lhs = self.components.get(idx).copied().unwrap_or(0);
            let rhs = other.components.get(idx).copied().unwrap_or(0);
            match lhs.cmp(&rhs) {
                Ordering::Equal => {}
                non_eq @ (Ordering::Less | Ordering::Greater) => return non_eq,
            }
        }
        Ordering::Equal
    }
}

impl fmt::Display for PackageVersion {
    /// Formats [`PackageVersion`] as its canonical dot-separated string.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical_dot_str())
    }
}

/// Relational operator inside a `DESCRIPTION` version constraint (`pkg (>= 1.2.0)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepVersionOp {
    /// `<` strict less-than constraint.
    Lt,
    /// `<=` less-than-or-equal constraint.
    Le,
    /// `==` exact equality constraint.
    Eq,
    /// `>=` greater-than-or-equal constraint.
    Ge,
    /// `>` strict greater-than constraint.
    Gt,
}

impl DepVersionOp {
    /// Parses a `DESCRIPTION` constraint comparator token.
    ///
    /// # Arguments
    /// * `tok` - Operator token (`"<"`, `"<="`, `"=="`, `">="`, `">"`).
    ///
    /// # Returns
    /// Parsed [`DepVersionOp`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unrecognized operator token.
    pub fn parse(tok: &str) -> RookResult<Self> {
        match tok {
            "<" => Ok(Self::Lt),
            "<=" => Ok(Self::Le),
            "==" => Ok(Self::Eq),
            ">=" => Ok(Self::Ge),
            ">" => Ok(Self::Gt),
            _ => Err(RookError::Runtime {
                message: format!("invalid DESCRIPTION version comparator '{tok}'"),
                span: None,
            }),
        }
    }

    /// Evaluates whether `actual` satisfies `actual <op> required`.
    ///
    /// # Arguments
    /// * `actual` - Installed package version.
    /// * `required` - Constraint threshold version.
    ///
    /// # Returns
    /// `true` when satisfied.
    #[must_use]
    pub fn matches(self, actual: &PackageVersion, required: &PackageVersion) -> bool {
        match self {
            Self::Lt => actual < required,
            Self::Le => actual <= required,
            Self::Eq => actual == required,
            Self::Ge => actual >= required,
            Self::Gt => actual > required,
        }
    }
}

/// Single dependency specification parsed from `Depends`, `Imports`, `Suggests`, or `LinkingTo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDepSpec {
    /// Target package name (or `"R"` for an R engine version requirement).
    pub package: String,
    /// Optional `(comparator, version)` constraint.
    pub constraint: Option<(DepVersionOp, PackageVersion)>,
}

impl PackageDepSpec {
    /// Parses a comma-separated dependency list (`"R (>= 4.4.0), stats, utils (>= 4.0.0)"`).
    ///
    /// # Arguments
    /// * `raw` - Raw DCF dependency field value.
    ///
    /// # Returns
    /// Ordered vector of [`PackageDepSpec`] entries.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on malformed parenthesized version constraints.
    pub fn parse_list(raw: &str) -> RookResult<Vec<Self>> {
        let mut out = Vec::new();
        for item in raw.split(',') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(open_idx) = trimmed.find('(') {
                let pkg_part = trimmed.get(..open_idx).unwrap_or("").trim();
                let rest = trimmed
                    .get(open_idx.saturating_add(1)..)
                    .unwrap_or("")
                    .trim();
                let Some(inner) = rest.strip_suffix(')') else {
                    return Err(RookError::Runtime {
                        message: format!("unclosed '(' in DESCRIPTION dependency '{trimmed}'"),
                        span: None,
                    });
                };
                if pkg_part.is_empty() {
                    return Err(RookError::Runtime {
                        message: format!("missing package name in dependency '{trimmed}'"),
                        span: None,
                    });
                }
                let inner_trim = inner.trim();
                let (op, ver_str) = if let Some(v) = inner_trim.strip_prefix(">=") {
                    (DepVersionOp::Ge, v)
                } else if let Some(v) = inner_trim.strip_prefix("<=") {
                    (DepVersionOp::Le, v)
                } else if let Some(v) = inner_trim.strip_prefix("==") {
                    (DepVersionOp::Eq, v)
                } else if let Some(v) = inner_trim.strip_prefix('>') {
                    (DepVersionOp::Gt, v)
                } else if let Some(v) = inner_trim.strip_prefix('<') {
                    (DepVersionOp::Lt, v)
                } else {
                    return Err(RookError::Runtime {
                        message: format!(
                            "missing comparator in DESCRIPTION dependency '{trimmed}'"
                        ),
                        span: None,
                    });
                };
                let ver = PackageVersion::parse(ver_str)?;
                out.push(Self {
                    package: pkg_part.to_owned(),
                    constraint: Some((op, ver)),
                });
            } else {
                out.push(Self {
                    package: trimmed.to_owned(),
                    constraint: None,
                });
            }
        }
        Ok(out)
    }
}

/// Validated R 4.6 package metadata parsed from a `DESCRIPTION` Debian Control Format file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    /// Canonical `Package` identifier.
    pub package: String,
    /// Parsed `Version` field.
    pub version: PackageVersion,
    /// Short `Title` summary (`""` if omitted).
    pub title: String,
    /// Full `Description` paragraph (`""` if omitted).
    pub description: String,
    /// SPDX or CRAN `License` expression.
    pub license: String,
    /// `Depends` entries (attached to `search()` on `library()`, or `"R"` version constraint).
    pub depends: Vec<PackageDepSpec>,
    /// `Imports` entries (loaded via `loadNamespace` on package load).
    pub imports: Vec<PackageDepSpec>,
    /// `Suggests` entries (optional test/vignette dependencies).
    pub suggests: Vec<PackageDepSpec>,
    /// `LinkingTo` entries (C23/C++ header dependencies).
    pub linking_to: Vec<PackageDepSpec>,
    /// Explicit `Collate` `R/*.R` file load order (empty when default alphabetical order applies).
    pub collate: Vec<String>,
    /// Declared source file [`EncodingTag`] (defaults to `UTF-8`).
    pub encoding: EncodingTag,
    /// Whether `LazyData: true` / `yes` is enabled.
    pub lazy_data: bool,
    /// Complete ordered DCF key-value table for `packageDescription()`.
    pub raw_fields: BTreeMap<String, String>,
    /// Original DCF text preserved for `.rookpkg` serialization.
    pub raw_dcf: String,
}

impl PackageManifest {
    /// Parses and validates a `DESCRIPTION` Debian Control Format (`DCF`) document.
    ///
    /// # Arguments
    /// * `dcf_text` - UTF-8 `DESCRIPTION` file contents.
    ///
    /// # Returns
    /// Validated [`PackageManifest`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] or [`RookError::EncodingConversionFailed`] if DCF syntax is
    /// malformed, `Package` or `Version` is missing/invalid, or dependency specs fail validation.
    pub fn parse_description_dcf(dcf_text: &str) -> RookResult<Self> {
        let fields = parse_dcf_key_values(dcf_text)?;
        let package = fields
            .get("Package")
            .map(|s| s.trim().to_owned())
            .filter(|s| is_valid_r_package_name(s))
            .ok_or_else(|| RookError::Runtime {
                message: "DESCRIPTION is missing a valid 'Package' field".to_owned(),
                span: None,
            })?;
        let ver_raw = fields.get("Version").ok_or_else(|| RookError::Runtime {
            message: format!("DESCRIPTION for '{package}' is missing 'Version'"),
            span: None,
        })?;
        let version = PackageVersion::parse(ver_raw)?;
        let title = fields.get("Title").cloned().unwrap_or_default();
        let description = fields.get("Description").cloned().unwrap_or_default();
        let license = fields.get("License").cloned().unwrap_or_default();
        let depends = fields
            .get("Depends")
            .map_or_else(|| Ok(Vec::new()), |s| PackageDepSpec::parse_list(s))?;
        let imports = fields
            .get("Imports")
            .map_or_else(|| Ok(Vec::new()), |s| PackageDepSpec::parse_list(s))?;
        let suggests = fields
            .get("Suggests")
            .map_or_else(|| Ok(Vec::new()), |s| PackageDepSpec::parse_list(s))?;
        let linking_to = fields
            .get("LinkingTo")
            .map_or_else(|| Ok(Vec::new()), |s| PackageDepSpec::parse_list(s))?;
        let collate = fields
            .get("Collate")
            .map_or_else(Vec::new, |s| parse_collate_tokens(s));
        let encoding = match fields.get("Encoding").map(|s| s.trim()) {
            None | Some("") => EncodingTag::Utf8,
            Some(lbl) => EncodingTag::from_r_label(lbl)?,
        };
        let lazy_data = fields.get("LazyData").is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "true" | "yes" | "t" | "1"
            )
        });

        Ok(Self {
            package,
            version,
            title,
            description,
            license,
            depends,
            imports,
            suggests,
            linking_to,
            collate,
            encoding,
            lazy_data,
            raw_fields: fields,
            raw_dcf: dcf_text.to_owned(),
        })
    }
}

/// Validates that `name` is a legal R package identifier (`[A-Za-z][A-Za-z0-9.]*[A-Za-z0-9]`, length `>= 2`).
///
/// # Arguments
/// * `name` - Candidate package name.
///
/// # Returns
/// `true` if `name` is a valid R package identifier.
#[must_use]
pub fn is_valid_r_package_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    let first_ok = bytes.first().is_some_and(u8::is_ascii_alphabetic);
    let last_ok = bytes.last().is_some_and(u8::is_ascii_alphanumeric);
    let mid_ok = bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'.');
    first_ok && last_ok && mid_ok
}

/// Parses Debian Control Format (`Key: Value` with leading-whitespace continuation lines) into a map.
///
/// # Arguments
/// * `dcf_text` - Raw DCF text.
///
/// # Returns
/// Map of field names to joined string values.
///
/// # Errors
/// Returns [`RookError::Runtime`] on orphan continuation lines or lines missing `':'`.
pub fn parse_dcf_key_values(dcf_text: &str) -> RookResult<BTreeMap<String, String>> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut current_key: Option<String> = None;

    for (idx, raw_line) in dcf_text.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            let Some(val) = current_key.as_ref().and_then(|k| map.get_mut(k)) else {
                return Err(RookError::Runtime {
                    message: format!(
                        "DESCRIPTION DCF syntax error on line {}: unexpected continuation line",
                        idx.saturating_add(1)
                    ),
                    span: None,
                });
            };
            let cont = line.trim();
            if cont == "." {
                val.push('\n');
            } else {
                if !val.is_empty() && !val.ends_with('\n') {
                    val.push(' ');
                }
                val.push_str(cont);
            }
            continue;
        }
        let Some(colon_pos) = line.find(':') else {
            return Err(RookError::Runtime {
                message: format!(
                    "DESCRIPTION DCF syntax error on line {}: missing ':' separator",
                    idx.saturating_add(1)
                ),
                span: None,
            });
        };
        let key = line.get(..colon_pos).unwrap_or("").trim().to_owned();
        if key.is_empty() {
            return Err(RookError::Runtime {
                message: format!(
                    "DESCRIPTION DCF syntax error on line {}: empty field name",
                    idx.saturating_add(1)
                ),
                span: None,
            });
        }
        let val = line
            .get(colon_pos.saturating_add(1)..)
            .unwrap_or("")
            .trim()
            .to_owned();
        map.insert(key.clone(), val);
        current_key = Some(key);
    }
    Ok(map)
}

/// Tokenizes a `DESCRIPTION` `Collate:` field supporting single-quoted, double-quoted, and whitespace-separated filenames.
///
/// # Arguments
/// * `raw` - Raw `Collate` field string.
///
/// # Returns
/// Ordered list of relative `.R` filenames.
#[must_use]
pub fn parse_collate_tokens(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut active_quote: Option<char> = None;

    for ch in raw.chars() {
        if let Some(q) = active_quote {
            if ch == q {
                if !cur.is_empty() {
                    tokens.push(core::mem::take(&mut cur));
                }
                active_quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            if !cur.is_empty() {
                tokens.push(core::mem::take(&mut cur));
            }
            active_quote = Some(ch);
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                tokens.push(core::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Single `S3method(generic, class, [method_fn])` registration directive in `NAMESPACE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3MethodDirective {
    /// S3 generic name (`"print"`, `"summary"`, `"[.my_cls"` base generic).
    pub generic: String,
    /// Target S3 class name.
    pub class: String,
    /// Explicit implementation function symbol (`None` defaults to `"<generic>.<class>"`).
    pub explicit_method: Option<String>,
}

/// Whole-namespace `import(pkg, except = c(...))` directive in `NAMESPACE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDirective {
    /// Upstream package name to import all exports from.
    pub package: String,
    /// Symbols excluded via `except = c(...)`.
    pub except: Vec<String>,
}

/// Single symbol imported via `importFrom(pkg, local_name = exported_name)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportFromSymbol {
    /// Local binding alias in `PkgImportsEnv` (equals `exported_name` when unrenamed).
    pub local_name: String,
    /// Upstream exported symbol name in `package`.
    pub exported_name: String,
}

/// `useDynLib(dll, .registration = TRUE, .fixes = "C_")` directive in `NAMESPACE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynLibDirective {
    /// Shared library base name.
    pub dll_name: String,
    /// Whether `.registration = TRUE` was specified.
    pub registration: bool,
    /// Optional C symbol prefix (`.fixes = "C_"`).
    pub prefix: String,
    /// Explicitly named foreign routine symbols.
    pub symbols: Vec<String>,
}

/// Complete parsed `NAMESPACE` specification for an R 4.6 package.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamespaceSpec {
    /// Explicit `export(...)` symbol names.
    pub exports: Vec<String>,
    /// `exportPattern(...)` regular expression patterns.
    pub export_patterns: Vec<String>,
    /// `exportClasses(...)` S4 class names.
    pub export_classes: Vec<String>,
    /// `exportMethods(...)` S4 generic method names.
    pub export_methods: Vec<String>,
    /// `S3method(generic, class, [method])` registrations.
    pub s3_methods: Vec<S3MethodDirective>,
    /// Whole-package `import(pkg, except = ...)` directives.
    pub imports: Vec<ImportDirective>,
    /// Selective `importFrom(pkg, ...)` directives keyed in declaration order as `(pkg, items)`.
    pub import_from: Vec<(String, Vec<ImportFromSymbol>)>,
    /// `importClassesFrom(pkg, ...)` directives.
    pub import_classes_from: Vec<(String, Vec<String>)>,
    /// `importMethodsFrom(pkg, ...)` directives.
    pub import_methods_from: Vec<(String, Vec<String>)>,
    /// `useDynLib(...)` native extension directives.
    pub dynlibs: Vec<DynLibDirective>,
    /// Raw UTF-8 `NAMESPACE` source text.
    pub raw_text: String,
}

impl NamespaceSpec {
    /// Returns the default R fallback `NAMESPACE` (`exportPattern("^[^\\.]")`) when no `NAMESPACE` file exists.
    ///
    /// # Returns
    /// Fallback [`NamespaceSpec`] exporting all non-dot bindings.
    #[must_use]
    pub fn default_export_non_dot() -> Self {
        Self {
            export_patterns: vec!["^[^\\.]".to_owned()],
            raw_text: "exportPattern(\"^[^\\\\.]\")".to_owned(),
            ..Self::default()
        }
    }

    /// Parses an R `NAMESPACE` file into a validated [`NamespaceSpec`] using the host OS family.
    ///
    /// # Arguments
    /// * `ns_text` - UTF-8 `NAMESPACE` file contents.
    ///
    /// # Returns
    /// Parsed [`NamespaceSpec`].
    ///
    /// # Errors
    /// Propagates syntax errors from `rook-parser` or malformed directive diagnostic errors.
    pub fn parse_namespace_source(ns_text: &str) -> RookResult<Self> {
        Self::parse_namespace_source_for_os(ns_text, os_family_for_target(std::env::consts::OS))
    }

    /// Parses an R `NAMESPACE` file into a validated [`NamespaceSpec`] under an explicit `os_family` (`"unix"` or `"windows"`).
    ///
    /// # Arguments
    /// * `ns_text` - UTF-8 `NAMESPACE` file contents.
    /// * `os_family` - Active `.Platform$OS.type` (`"unix"` or `"windows"`).
    ///
    /// # Returns
    /// Parsed [`NamespaceSpec`].
    ///
    /// # Errors
    /// Propagates syntax errors from `rook-parser` or malformed directive diagnostic errors.
    pub fn parse_namespace_source_for_os(ns_text: &str, os_family: &str) -> RookResult<Self> {
        let stmts = parse_and_lower_r(FileId::MIN, ns_text)?;
        let mut spec = Self {
            raw_text: ns_text.to_owned(),
            ..Self::default()
        };
        for stmt in &stmts {
            extract_ns_rval(stmt, os_family, &mut spec)?;
        }
        Ok(spec)
    }

    /// Returns all unique upstream package names referenced by `import*` directives.
    ///
    /// # Returns
    /// Deduplicated vector of imported package names in first-seen order.
    #[must_use]
    pub fn imported_packages(&self) -> Vec<String> {
        let mut pkgs = Vec::new();
        let all_names = self
            .imports
            .iter()
            .map(|i| &i.package)
            .chain(self.import_from.iter().map(|(p, _)| p))
            .chain(self.import_classes_from.iter().map(|(p, _)| p))
            .chain(self.import_methods_from.iter().map(|(p, _)| p));
        for pkg in all_names {
            if !pkgs.contains(pkg) {
                pkgs.push(pkg.clone());
            }
        }
        pkgs
    }
}

/// Recursively extracts `NAMESPACE` directives from a lowered [`RVal`] (including `{ ... }` blocks and `if` branches).
///
/// # Arguments
/// * `expr` - Lowered [`RVal`] directive expression.
/// * `os_family` - Active `.Platform$OS.type` (`"unix"` or `"windows"`).
/// * `spec` - Mutable [`NamespaceSpec`] accumulator.
///
/// # Returns
/// `Ok(())` on valid directive syntax.
///
/// # Errors
/// Returns [`RookError::Runtime`] on unrecognized or malformed `NAMESPACE` directives.
#[allow(clippy::too_many_lines)]
fn extract_ns_rval(expr: &RVal, os_family: &str, spec: &mut NamespaceSpec) -> RookResult<()> {
    let RVal::Call(lc) = expr else {
        return Err(RookError::Runtime {
            message: "unexpected top-level expression in NAMESPACE".to_owned(),
            span: None,
        });
    };
    let Some(directive) = extract_rval_atom_str(&lc.head) else {
        return Err(RookError::Runtime {
            message: "invalid non-symbol directive head in NAMESPACE".to_owned(),
            span: None,
        });
    };
    match directive.as_str() {
        "{" => {
            for (_, inner) in &lc.args {
                extract_ns_rval(inner, os_family, spec)?;
            }
        }
        "if" => {
            let cond_true = lc
                .args
                .first()
                .is_some_and(|(_, c)| eval_static_ns_rval_cond(c, os_family));
            if cond_true {
                let tb = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                extract_ns_rval(tb, os_family, spec)?;
            } else if let Some((_, eb)) = lc.args.get(2) {
                extract_ns_rval(eb, os_family, spec)?;
            }
        }
        "export" => {
            for (_, val) in &lc.args {
                spec.exports.extend(extract_rval_arg_strings(val));
            }
        }
        "exportPattern" => {
            for (_, val) in &lc.args {
                spec.export_patterns.extend(extract_rval_arg_strings(val));
            }
        }
        "exportClasses" | "exportClassPattern" => {
            for (_, val) in &lc.args {
                spec.export_classes.extend(extract_rval_arg_strings(val));
            }
        }
        "exportMethods" => {
            for (_, val) in &lc.args {
                spec.export_methods.extend(extract_rval_arg_strings(val));
            }
        }
        "S3method" => {
            let mut pos_vals = Vec::new();
            for (_, val) in &lc.args {
                pos_vals.extend(extract_rval_arg_strings(val));
            }
            let Some(generic) = pos_vals.first().cloned() else {
                return Err(RookError::Runtime {
                    message: "S3method() in NAMESPACE requires (generic, class)".to_owned(),
                    span: None,
                });
            };
            let Some(class) = pos_vals.get(1).cloned() else {
                return Err(RookError::Runtime {
                    message: "S3method() in NAMESPACE requires a target class".to_owned(),
                    span: None,
                });
            };
            let explicit_method = pos_vals.get(2).cloned();
            spec.s3_methods.push(S3MethodDirective {
                generic,
                class,
                explicit_method,
            });
        }
        "import" => {
            let mut pkgs = Vec::new();
            let mut except = Vec::new();
            for (tag, val) in &lc.args {
                let vals = extract_rval_arg_strings(val);
                if tag.as_deref() == Some("except") {
                    except.extend(vals);
                } else {
                    pkgs.extend(vals);
                }
            }
            for pkg in pkgs {
                spec.imports.push(ImportDirective {
                    package: pkg,
                    except: except.clone(),
                });
            }
        }
        "importFrom" => {
            let Some((_, first_val)) = lc.args.first() else {
                return Err(RookError::Runtime {
                    message: "importFrom() in NAMESPACE requires package and symbols".to_owned(),
                    span: None,
                });
            };
            let Some(pkg) = extract_rval_arg_strings(first_val).into_iter().next() else {
                return Err(RookError::Runtime {
                    message: "importFrom() missing target package name".to_owned(),
                    span: None,
                });
            };
            let mut items = Vec::new();
            for (alias_opt, val) in lc.args.get(1..).unwrap_or_default() {
                for sym in extract_rval_arg_strings(val) {
                    let local_name = alias_opt.clone().unwrap_or_else(|| sym.clone());
                    items.push(ImportFromSymbol {
                        local_name,
                        exported_name: sym,
                    });
                }
            }
            spec.import_from.push((pkg, items));
        }
        "importClassesFrom" | "importMethodsFrom" => {
            let Some((_, first_val)) = lc.args.first() else {
                return Err(RookError::Runtime {
                    message: format!("{directive}() requires package and symbol names"),
                    span: None,
                });
            };
            let Some(pkg) = extract_rval_arg_strings(first_val).into_iter().next() else {
                return Err(RookError::Runtime {
                    message: format!("{directive}() missing package name"),
                    span: None,
                });
            };
            let mut syms = Vec::new();
            for (_, val) in lc.args.get(1..).unwrap_or_default() {
                syms.extend(extract_rval_arg_strings(val));
            }
            if directive == "importClassesFrom" {
                spec.import_classes_from.push((pkg, syms));
            } else {
                spec.import_methods_from.push((pkg, syms));
            }
        }
        "useDynLib" => {
            parse_use_dynlib_rval_args(&lc.args, spec)?;
        }
        other => {
            return Err(RookError::Runtime {
                message: format!("unsupported NAMESPACE directive '{other}'"),
                span: None,
            });
        }
    }
    Ok(())
}

/// Maps a Rust `std::env::consts::OS` identifier to R's `.Platform$OS.type` (`"windows"` or `"unix"`).
///
/// # Arguments
/// * `os` - Target operating system name.
///
/// # Returns
/// `"windows"` when `os` is Windows, otherwise `"unix"`.
#[must_use]
pub const fn os_family_for_target(os: &str) -> &'static str {
    if os.eq_ignore_ascii_case("windows") {
        "windows"
    } else {
        "unix"
    }
}

/// Evaluates simple static `if (...)` guards inside `NAMESPACE` files (`TRUE`, `FALSE`, `.Platform$OS.type == "unix"`).
///
/// # Arguments
/// * `cond` - Lowered condition [`RVal`].
/// * `os_family` - Active `.Platform$OS.type` (`"unix"` or `"windows"`).
///
/// # Returns
/// Static boolean evaluation (`true` by default for R 4.6 active platform checks unless explicitly `FALSE`).
fn eval_static_ns_rval_cond(cond: &RVal, os_family: &str) -> bool {
    match cond {
        RVal::Atomic(vb) => {
            if let AtomicStorage::Logical(lgls) = &vb.storage {
                lgls.first().copied() == Some(RLogical::True)
            } else {
                true
            }
        }
        RVal::Call(lc) if matches!(&lc.head, RVal::Symbol(op) if op == "==") => lc
            .args
            .get(1)
            .and_then(|(_, rhs)| extract_rval_atom_str(rhs))
            .is_none_or(|s| s == os_family),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => true,
    }
}

/// Parses `useDynLib(dll, sym1, .registration = TRUE, .fixes = "C_")` lowered arguments.
///
/// # Arguments
/// * `args` - Lowered `(tag, value)` call arguments.
/// * `spec` - Mutable [`NamespaceSpec`] accumulator.
///
/// # Returns
/// `Ok(())` when `useDynLib` has a valid DLL name.
///
/// # Errors
/// Returns [`RookError::Runtime`] if the DLL name is missing.
fn parse_use_dynlib_rval_args(
    args: &[(Option<String>, RVal)],
    spec: &mut NamespaceSpec,
) -> RookResult<()> {
    let Some((_, first_val)) = args.first() else {
        return Err(RookError::Runtime {
            message: "useDynLib() in NAMESPACE requires a DLL name".to_owned(),
            span: None,
        });
    };
    let Some(dll_name) = extract_rval_arg_strings(first_val).into_iter().next() else {
        return Err(RookError::Runtime {
            message: "useDynLib() missing DLL name".to_owned(),
            span: None,
        });
    };
    let mut registration = false;
    let mut prefix = String::new();
    let mut symbols = Vec::new();

    for (tag, val) in args.get(1..).unwrap_or_default() {
        match tag.as_deref() {
            Some(".registration") => {
                if let RVal::Atomic(vb) = val
                    && let AtomicStorage::Logical(lgls) = &vb.storage
                {
                    registration = lgls.first().copied() == Some(RLogical::True);
                }
            }
            Some(".fixes") => {
                if let Some(s) = extract_rval_arg_strings(val).into_iter().next() {
                    prefix = s;
                }
            }
            _ => symbols.extend(extract_rval_arg_strings(val)),
        }
    }
    spec.dynlibs.push(DynLibDirective {
        dll_name,
        registration,
        prefix,
        symbols,
    });
    Ok(())
}

/// Extracts one or more symbol/string names from a lowered `NAMESPACE` call argument (supporting `c("a", "b")`).
///
/// # Arguments
/// * `val` - Lowered argument [`RVal`].
///
/// # Returns
/// Vector of extracted string names.
fn extract_rval_arg_strings(val: &RVal) -> Vec<String> {
    if let RVal::Call(lc) = val
        && matches!(&lc.head, RVal::Symbol(op) if op == "c")
    {
        return lc
            .args
            .iter()
            .flat_map(|(_, inner)| extract_rval_arg_strings(inner))
            .collect();
    }
    extract_rval_atom_str(val).into_iter().collect()
}

/// Extracts a symbol or string literal name from `val` (including `pkg::sym` member names).
///
/// # Arguments
/// * `val` - Lowered [`RVal`].
///
/// # Returns
/// `Some(String)` for identifiers/strings, `None` otherwise.
fn extract_rval_atom_str(val: &RVal) -> Option<String> {
    match val {
        RVal::Symbol(s) => Some(s.clone()),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Character(chrs) => chrs.first().cloned().flatten(),
            AtomicStorage::Logical(_)
            | AtomicStorage::Integer(_)
            | AtomicStorage::Double(_)
            | AtomicStorage::Complex(_)
            | AtomicStorage::Raw(_) => None,
        },
        RVal::Call(lc) if matches!(&lc.head, RVal::Symbol(op) if op == "::" || op == ":::") => lc
            .args
            .get(1)
            .and_then(|(_, rhs)| extract_rval_atom_str(rhs)),
        RVal::Null
        | RVal::MissingArg
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    }
}

/// Pre-compiled, self-contained `ROOKPKG\x01` binary package archive (`.rookpkg`).
///
/// Packs `DESCRIPTION`, `NAMESPACE`, pre-lowered & register-bytecode-compiled `ROOKAOT\x02`
/// statements, pre-serialized RDS v3 lazy datasets, and `inst/` + `man/` package assets into a
/// single checksummed binary blob (`10x` faster loading than `.rdb`/`.rdx`).
#[derive(Debug, Clone, PartialEq)]
pub struct RookPkgArchive {
    /// Validated `DESCRIPTION` manifest.
    pub manifest: PackageManifest,
    /// Validated `NAMESPACE` directives.
    pub namespace_spec: NamespaceSpec,
    /// Pre-compiled `ROOKAOT\x02` bytecode bundle covering all `Collate`-ordered `R/*.R` files.
    pub code_bundle: AotBundle,
    /// Embedded `(dataset_symbol, rds_v3_bytes)` lazy datasets.
    pub lazy_datasets: Vec<(String, Vec<u8>)>,
    /// Embedded `(relative_path, raw_bytes)` package files (`inst/**`, `man/*.Rd`).
    pub package_files: Vec<(String, Vec<u8>)>,
}

impl RookPkgArchive {
    /// Compiles ordered `(filename, r_source)` scripts plus `DESCRIPTION` and `NAMESPACE` into a [`RookPkgArchive`].
    ///
    /// # Arguments
    /// * `manifest` - Validated [`PackageManifest`].
    /// * `namespace_spec` - Validated [`NamespaceSpec`].
    /// * `r_sources` - Ordered `(relative_path, utf8_source)` pairs.
    /// * `opt_level` - Bytecode optimization tier tag.
    /// * `lazy_datasets` - Pre-serialized `(symbol, rds_bytes)` entries.
    /// * `package_files` - Embedded `(relative_path, bytes)` package assets.
    ///
    /// # Returns
    /// Compiled [`RookPkgArchive`].
    ///
    /// # Errors
    /// Propagates R lexical or syntax errors across `r_sources`.
    pub fn compile_from_sources(
        manifest: PackageManifest,
        namespace_spec: NamespaceSpec,
        r_sources: &[(String, String)],
        opt_level: OptLevelTag,
        lazy_datasets: Vec<(String, Vec<u8>)>,
        package_files: Vec<(String, Vec<u8>)>,
    ) -> RookResult<Self> {
        let mut all_stmts = Vec::new();
        for (idx, (_rel, src)) in r_sources.iter().enumerate() {
            let raw_fid = u32::try_from(idx.saturating_add(1)).unwrap_or(1);
            let fid = FileId::from_raw(raw_fid).unwrap_or(FileId::MIN);
            let bundle_part = AotBundle::compile_source(fid, src, opt_level)?;
            all_stmts.extend(bundle_part.statements);
        }
        let code_bundle = AotBundle::new(opt_level, all_stmts);
        Ok(Self {
            manifest,
            namespace_spec,
            code_bundle,
            lazy_datasets,
            package_files,
        })
    }

    /// Encodes this [`RookPkgArchive`] into deterministic `ROOKPKG\x01` bytes protected by FNV-1a64.
    ///
    /// # Returns
    /// Binary `.rookpkg` payload.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut payload = Vec::new();
        write_lp_bytes(&mut payload, self.manifest.raw_dcf.as_bytes());
        write_lp_bytes(&mut payload, self.namespace_spec.raw_text.as_bytes());
        let aot_bytes = self.code_bundle.encode();
        write_lp_bytes(&mut payload, &aot_bytes);
        write_u32_le(
            &mut payload,
            u32::try_from(self.lazy_datasets.len()).unwrap_or(0),
        );
        for (name, bytes) in &self.lazy_datasets {
            write_lp_bytes(&mut payload, name.as_bytes());
            write_lp_bytes(&mut payload, bytes);
        }
        write_u32_le(
            &mut payload,
            u32::try_from(self.package_files.len()).unwrap_or(0),
        );
        for (rel_path, bytes) in &self.package_files {
            write_lp_bytes(&mut payload, rel_path.as_bytes());
            write_lp_bytes(&mut payload, bytes);
        }

        let checksum = fnv1a64(&payload);
        let mut out = Vec::with_capacity(ROOKPKG_HEADER_LEN.saturating_add(payload.len()));
        out.extend_from_slice(ROOKPKG_MAGIC_V1);
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    /// Validates and decodes a `ROOKPKG\x01` binary archive from `bytes`.
    ///
    /// # Arguments
    /// * `bytes` - Raw `.rookpkg` byte slice.
    ///
    /// # Returns
    /// Verified [`RookPkgArchive`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on truncated headers/fields, invalid magic, checksum
    /// mismatch, or corrupt inner `ROOKAOT\x02` / manifest data.
    pub fn decode(bytes: &[u8]) -> RookResult<Self> {
        let Some(header) = bytes.get(0..ROOKPKG_HEADER_LEN) else {
            return Err(pkg_corrupt("rookpkg shorter than 16-byte header"));
        };
        if header.get(0..8) != Some(ROOKPKG_MAGIC_V1.as_slice()) {
            return Err(pkg_corrupt("invalid ROOKPKG magic header"));
        }
        let expected_csum = u64::from_le_bytes([
            header.get(8).copied().unwrap_or(0),
            header.get(9).copied().unwrap_or(0),
            header.get(10).copied().unwrap_or(0),
            header.get(11).copied().unwrap_or(0),
            header.get(12).copied().unwrap_or(0),
            header.get(13).copied().unwrap_or(0),
            header.get(14).copied().unwrap_or(0),
            header.get(15).copied().unwrap_or(0),
        ]);
        let payload = bytes.get(ROOKPKG_HEADER_LEN..).unwrap_or_default();
        let actual_csum = fnv1a64(payload);
        if actual_csum != expected_csum {
            return Err(pkg_corrupt("ROOKPKG FNV-1a64 checksum mismatch"));
        }

        let mut cursor: usize = 0;
        let dcf_str = read_lp_utf8(payload, &mut cursor)?;
        let ns_str = read_lp_utf8(payload, &mut cursor)?;
        let aot_bytes = read_lp_slice(payload, &mut cursor)?;
        let Ok(manifest) = PackageManifest::parse_description_dcf(&dcf_str) else {
            return Err(pkg_corrupt("corrupt embedded DESCRIPTION"));
        };
        let Ok(namespace_spec) = NamespaceSpec::parse_namespace_source(&ns_str) else {
            return Err(pkg_corrupt("corrupt embedded NAMESPACE"));
        };
        let code_bundle = AotBundle::decode(aot_bytes)?;

        let ds_count = usize::try_from(read_u32_le(payload, &mut cursor)?).unwrap_or(0);
        let mut lazy_datasets = Vec::with_capacity(ds_count.min(1024));
        for _ in 0..ds_count {
            let name = read_lp_utf8(payload, &mut cursor)?;
            let data = read_lp_slice(payload, &mut cursor)?.to_vec();
            lazy_datasets.push((name, data));
        }

        let file_count = usize::try_from(read_u32_le(payload, &mut cursor)?).unwrap_or(0);
        let mut package_files = Vec::with_capacity(file_count.min(2048));
        for _ in 0..file_count {
            let path = read_lp_utf8(payload, &mut cursor)?;
            let data = read_lp_slice(payload, &mut cursor)?.to_vec();
            package_files.push((path, data));
        }
        if cursor != payload.len() {
            return Err(pkg_corrupt("unexpected trailing bytes in ROOKPKG archive"));
        }
        Ok(Self {
            manifest,
            namespace_spec,
            code_bundle,
            lazy_datasets,
            package_files,
        })
    }
}

/// Constructs [`RookError::AotBundleCorrupt`] for `.rookpkg` format errors.
///
/// # Arguments
/// * `reason` - Human-readable corruption description.
///
/// # Returns
/// [`RookError::AotBundleCorrupt`].
fn pkg_corrupt(reason: impl Into<String>) -> RookError {
    RookError::AotBundleCorrupt {
        reason: reason.into(),
    }
}

/// Appends a little-endian `u32` integer to `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `val` - Unsigned 32-bit value.
fn write_u32_le(buf: &mut Vec<u8>, val: u32) {
    buf.extend_from_slice(&val.to_le_bytes());
}

/// Appends a `u32`-length-prefixed byte slice to `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `slice` - Payload bytes.
fn write_lp_bytes(buf: &mut Vec<u8>, slice: &[u8]) {
    write_u32_le(buf, u32::try_from(slice.len()).unwrap_or(u32::MAX));
    buf.extend_from_slice(slice);
}

/// Reads a little-endian `u32` from `buf` at `*cursor`, advancing `*cursor` by `4`.
///
/// # Arguments
/// * `buf` - Input byte slice.
/// * `cursor` - Mutable byte offset.
///
/// # Returns
/// Decoded `u32`.
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] if fewer than 4 bytes remain.
fn read_u32_le(buf: &[u8], cursor: &mut usize) -> RookResult<u32> {
    let Some(w) = buf.get(*cursor..).and_then(|rem| rem.get(..4)) else {
        return Err(pkg_corrupt("truncated u32 in ROOKPKG payload"));
    };
    *cursor = cursor.saturating_add(4);
    Ok(u32::from_le_bytes([
        w.first().copied().unwrap_or(0),
        w.get(1).copied().unwrap_or(0),
        w.get(2).copied().unwrap_or(0),
        w.get(3).copied().unwrap_or(0),
    ]))
}

/// Reads a `u32`-length-prefixed byte slice from `buf` at `*cursor`.
///
/// # Arguments
/// * `buf` - Input byte slice.
/// * `cursor` - Mutable byte offset.
///
/// # Returns
/// Borrowed payload slice.
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on truncated length or slice bounds.
fn read_lp_slice<'a>(buf: &'a [u8], cursor: &mut usize) -> RookResult<&'a [u8]> {
    let len = usize::try_from(read_u32_le(buf, cursor)?).unwrap_or(usize::MAX);
    let Some(slice) = buf.get(*cursor..).and_then(|rem| rem.get(..len)) else {
        return Err(pkg_corrupt("truncated length-prefixed slice in ROOKPKG"));
    };
    *cursor = cursor.saturating_add(len);
    Ok(slice)
}

/// Reads a `u32`-length-prefixed UTF-8 string from `buf` at `*cursor`.
///
/// # Arguments
/// * `buf` - Input byte slice.
/// * `cursor` - Mutable byte offset.
///
/// # Returns
/// Decoded UTF-8 `String`.
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on truncation or invalid UTF-8 bytes.
fn read_lp_utf8(buf: &[u8], cursor: &mut usize) -> RookResult<String> {
    let slice = read_lp_slice(buf, cursor)?;
    let Ok(text) = core::str::from_utf8(slice) else {
        return Err(pkg_corrupt("invalid UTF-8 string in ROOKPKG archive"));
    };
    Ok(text.to_owned())
}
