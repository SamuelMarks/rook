// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `DESCRIPTION` (DCF) and `NAMESPACE` parsers for [`PackageManifest`] and [`NamespaceSpec`].

use super::parallel_s4_ns::{
    DepVersionOp, DynLibDirective, ImportDirective, ImportFromSymbol, NamespaceSpec,
    PackageDepSpec, PackageManifest, PackageVersion, S3MethodDirective,
};
use crate::lower_ast::parse_and_lower_r;
use crate::value::{AtomicStorage, LangCall, RVal};
use rook_core::{EncodingTag, FileId, RLogical};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;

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
            out.push(parse_single_dep_spec(trimmed)?);
        }
        Ok(out)
    }
}

/// Parses one dependency clause (`"pkg"` or `"pkg (>= 1.2.0)"`).
///
/// # Arguments
/// * `trimmed` - Trimmed single dependency token.
///
/// # Returns
/// Parsed [`PackageDepSpec`].
///
/// # Errors
/// Returns [`RookError::Runtime`] on unclosed parentheses, missing comparator, or bad version.
fn parse_single_dep_spec(trimmed: &str) -> RookResult<PackageDepSpec> {
    let Some(open_idx) = trimmed.find('(') else {
        return Ok(PackageDepSpec {
            package: trimmed.to_owned(),
            constraint: None,
        });
    };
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
            message: format!("missing comparator in DESCRIPTION dependency '{trimmed}'"),
            span: None,
        });
    };
    let ver = PackageVersion::parse(ver_str)?;
    Ok(PackageDepSpec {
        package: pkg_part.to_owned(),
        constraint: Some((op, ver)),
    })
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

/// Validates that `name` is a legal R package identifier (`[A-Za-z][A-Za-z0-9.]*[A-Za-z0-9]`).
///
/// # Arguments
/// * `name` - Candidate package name.
///
/// # Returns
/// `true` if `name` is a valid R package identifier of length `>= 2`.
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

/// Parses Debian Control Format (`Key: Value` with continuation lines) into a field map.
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

/// Tokenizes a `DESCRIPTION` `Collate:` field supporting quoted and whitespace-separated names.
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

impl NamespaceSpec {
    /// Returns the default R fallback `NAMESPACE` (`exportPattern("^[^\\.]")`) when absent.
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
    /// Propagates syntax errors or malformed directive diagnostic errors.
    pub fn parse_namespace_source(ns_text: &str) -> RookResult<Self> {
        Self::parse_namespace_source_for_os(ns_text, os_family_for_target(std::env::consts::OS))
    }

    /// Parses an R `NAMESPACE` file into a validated [`NamespaceSpec`] under an explicit `os_family`.
    ///
    /// # Arguments
    /// * `ns_text` - UTF-8 `NAMESPACE` file contents.
    /// * `os_family` - Active `.Platform$OS.type` (`"unix"` or `"windows"`).
    ///
    /// # Returns
    /// Parsed [`NamespaceSpec`].
    ///
    /// # Errors
    /// Propagates syntax errors or malformed directive diagnostic errors.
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

/// Maps a target OS identifier to R's `.Platform$OS.type` (`"windows"` or `"unix"`).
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

/// Recursively extracts `NAMESPACE` directives from a lowered [`RVal`] expression.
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
            Ok(())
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
            Ok(())
        }
        "export" | "exportPattern" | "exportClasses" | "exportClassPattern" | "exportMethods"
        | "S3method" => extract_ns_export_or_s3(&directive, lc, spec),
        "import" | "importFrom" | "importClassesFrom" | "importMethodsFrom" | "useDynLib" => {
            extract_ns_import_or_dynlib(&directive, lc, spec)
        }
        other => Err(RookError::Runtime {
            message: format!("unsupported NAMESPACE directive '{other}'"),
            span: None,
        }),
    }
}

/// Extracts `export*` and `S3method` directives into `spec`.
///
/// # Arguments
/// * `directive` - Directive head identifier.
/// * `lc` - Lowered [`LangCall`].
/// * `spec` - Mutable [`NamespaceSpec`] accumulator.
///
/// # Returns
/// `Ok(())` on valid directive arguments.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `S3method()` is missing `(generic, class)`.
fn extract_ns_export_or_s3(
    directive: &str,
    lc: &LangCall,
    spec: &mut NamespaceSpec,
) -> RookResult<()> {
    match directive {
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
        _ => {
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
    }
    Ok(())
}

/// Extracts `import`, `importFrom`, `importClassesFrom`, `importMethodsFrom`, and `useDynLib`.
///
/// # Arguments
/// * `directive` - Directive head identifier.
/// * `lc` - Lowered [`LangCall`].
/// * `spec` - Mutable [`NamespaceSpec`] accumulator.
///
/// # Returns
/// `Ok(())` on valid directive arguments.
///
/// # Errors
/// Returns [`RookError::Runtime`] when required package or DLL identifiers are absent.
fn extract_ns_import_or_dynlib(
    directive: &str,
    lc: &LangCall,
    spec: &mut NamespaceSpec,
) -> RookResult<()> {
    match directive {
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
            Ok(())
        }
        "importFrom" => {
            let pkg = extract_first_pkg_arg(directive, &lc.args)?;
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
            Ok(())
        }
        "importClassesFrom" | "importMethodsFrom" => {
            let pkg = extract_first_pkg_arg(directive, &lc.args)?;
            let mut syms = Vec::new();
            for (_, val) in lc.args.get(1..).unwrap_or_default() {
                syms.extend(extract_rval_arg_strings(val));
            }
            if directive == "importClassesFrom" {
                spec.import_classes_from.push((pkg, syms));
            } else {
                spec.import_methods_from.push((pkg, syms));
            }
            Ok(())
        }
        _ => parse_use_dynlib_rval_args(&lc.args, spec),
    }
}

/// Extracts the leading package identifier argument from `importFrom*` directives.
///
/// # Arguments
/// * `directive` - Directive label for diagnostics.
/// * `args` - Lowered `(optional_tag, RVal)` argument slice.
///
/// # Returns
/// Target upstream package name.
///
/// # Errors
/// Returns [`RookError::Runtime`] if the package argument is missing.
fn extract_first_pkg_arg(directive: &str, args: &[(Option<String>, RVal)]) -> RookResult<String> {
    let Some((_, first_val)) = args.first() else {
        return Err(RookError::Runtime {
            message: format!("{directive}() in NAMESPACE requires package and symbols"),
            span: None,
        });
    };
    extract_rval_arg_strings(first_val)
        .into_iter()
        .next()
        .ok_or_else(|| RookError::Runtime {
            message: format!("{directive}() missing target package name"),
            span: None,
        })
}

/// Evaluates simple static `if (...)` guards inside `NAMESPACE` files.
///
/// # Arguments
/// * `cond` - Lowered condition [`RVal`].
/// * `os_family` - Active `.Platform$OS.type` (`"unix"` or `"windows"`).
///
/// # Returns
/// Static boolean evaluation (`true` unless explicitly `FALSE` or mismatched `OS.type`).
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

/// Extracts one or more symbol/string names from a lowered `NAMESPACE` call argument.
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
