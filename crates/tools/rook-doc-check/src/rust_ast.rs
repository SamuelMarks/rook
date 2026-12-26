// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! AST-level Rust (`*.rs`) 100% documentation and architectural policy verifier (`rook-doc-check::rust_ast`).
//!
//! Parses every `.rs` file with `syn` (using zero `#[allow(clippy::wildcard_enum_match_arm)]`) to enforce:
//! 1. Non-empty file-level `//!` documentation.
//! 2. Non-empty `///` documentation on every module, struct, enum, variant, field, union, trait,
//!    associated type/const, type alias, const, static, `macro_rules!`, `extern` item, function, and method.
//! 3. `# Arguments` naming every bound parameter identifier (including destructured tuples/structs).
//! 4. `# Returns` on every non-`#[test]` callable with a non-unit (`!= ()` and `!= !`) return type.
//! 5. `# Errors` on every non-`#[test]` callable returning `Result` or `RookResult`.
//! 6. `# Safety` on every `unsafe fn`, `unsafe trait`, and foreign `extern` function declaration.
//! 7. Single-error-enum policy: bans `anyhow`/`thiserror`/`eyre`/`miette`/`snafu` imports and any
//!    `#[derive(..., Error)]` enum other than `RookError`.

use syn::{
    Attribute, Field, FnArg, ForeignItem, ImplItem, Item, Lit, Meta, Pat, ReturnType, Signature,
    TraitItem, Type, UseTree,
};

/// Parses Rust `content` with `syn` and verifies 100% AST doc coverage and error-architecture rules.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `content` - Full UTF-8 Rust source code (BOM-stripped).
/// * `violations` - Mutable list receiving violation descriptions.
pub fn check_rust_ast(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let Ok(parsed) = syn::parse_file(content) else {
        violations.push(format!("{display_path}: failed to parse Rust syntax"));
        return;
    };

    if collect_doc_text(&parsed.attrs).trim().is_empty() {
        violations.push(format!(
            "{display_path}: missing file-level `//!` documentation"
        ));
    }

    check_items(display_path, &parsed.items, violations);
    crate::rust_policy::check_rust_architectural_policies(
        display_path,
        content,
        &parsed,
        violations,
    );
}

/// Recursively verifies documentation and architectural invariants on a slice of `syn::Item` nodes.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `items` - AST items inside a file or inline module.
/// * `violations` - Mutable list receiving violation descriptions.
fn check_items(display_path: &str, items: &[Item], violations: &mut Vec<String>) {
    for item in items {
        if let Item::Mod(item_mod) = item {
            let name = item_mod.ident.to_string();
            require_doc(display_path, "module", &name, &item_mod.attrs, violations);
            if let Some((_, inner_items)) = &item_mod.content {
                check_items(display_path, inner_items, violations);
            }
        } else if let Item::Struct(item_struct) = item {
            let name = item_struct.ident.to_string();
            require_doc(
                display_path,
                "struct",
                &name,
                &item_struct.attrs,
                violations,
            );
            check_fields(display_path, &name, item_struct.fields.iter(), violations);
        } else if let Item::Enum(item_enum) = item {
            check_enum_item(display_path, item_enum, violations);
        } else if let Item::Union(item_union) = item {
            let name = item_union.ident.to_string();
            require_doc(display_path, "union", &name, &item_union.attrs, violations);
            check_fields(
                display_path,
                &name,
                item_union.fields.named.iter(),
                violations,
            );
        } else if let Item::Trait(item_trait) = item {
            check_trait_decl(display_path, item_trait, violations);
        } else {
            check_remaining_item(display_path, item, violations);
        }
    }
}

/// Verifies `Item::Type`, `Const`, `Static`, `Macro`, `Fn`, `Impl`, `ForeignMod`, and `Use`.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `item` - Remaining `syn::Item` node.
/// * `violations` - Mutable list receiving violation descriptions.
fn check_remaining_item(display_path: &str, item: &Item, violations: &mut Vec<String>) {
    if let Item::Type(item_ty) = item {
        require_doc(
            display_path,
            "type alias",
            &item_ty.ident.to_string(),
            &item_ty.attrs,
            violations,
        );
    } else if let Item::Const(item_const) = item {
        require_doc(
            display_path,
            "const",
            &item_const.ident.to_string(),
            &item_const.attrs,
            violations,
        );
    } else if let Item::Static(item_static) = item {
        require_doc(
            display_path,
            "static",
            &item_static.ident.to_string(),
            &item_static.attrs,
            violations,
        );
    } else if let Item::Macro(item_macro) = item {
        if let Some(mac_ident) = &item_macro.ident {
            require_doc(
                display_path,
                "macro",
                &mac_ident.to_string(),
                &item_macro.attrs,
                violations,
            );
        }
    } else if let Item::Fn(item_fn) = item {
        check_callable(
            display_path,
            &item_fn.sig,
            &item_fn.attrs,
            item_fn.sig.unsafety.is_some(),
            false,
            violations,
        );
    } else if let Item::Impl(item_impl) = item {
        check_impl_items(
            display_path,
            item_impl.trait_.is_some(),
            &item_impl.items,
            violations,
        );
    } else if let Item::ForeignMod(foreign_mod) = item {
        check_foreign_items(display_path, &foreign_mod.items, violations);
    } else if let Item::Use(item_use) = item {
        check_forbidden_use_tree(display_path, &item_use.tree, violations);
    }
}

/// Checks an `enum` declaration, its variants/fields, and enforces the single-`RookError` policy.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `item_enum` - Parsed `syn::ItemEnum`.
/// * `violations` - Mutable violation accumulator.
fn check_enum_item(display_path: &str, item_enum: &syn::ItemEnum, violations: &mut Vec<String>) {
    let enum_name = item_enum.ident.to_string();
    require_doc(
        display_path,
        "enum",
        &enum_name,
        &item_enum.attrs,
        violations,
    );
    if enum_name != "RookError" && derives_error_trait(&item_enum.attrs) {
        violations.push(format!(
            "{display_path}: secondary error enum `{enum_name}` is forbidden; use `rook_error::RookError`"
        ));
    }
    for variant in &item_enum.variants {
        let vname = format!("{enum_name}::{}", variant.ident);
        require_doc(display_path, "variant", &vname, &variant.attrs, violations);
        check_fields(display_path, &vname, variant.fields.iter(), violations);
    }
}

/// Checks a `trait` declaration (`# Safety` on `unsafe trait`) and its associated items.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `item_trait` - Parsed `syn::ItemTrait`.
/// * `violations` - Mutable violation accumulator.
fn check_trait_decl(display_path: &str, item_trait: &syn::ItemTrait, violations: &mut Vec<String>) {
    let trait_name = item_trait.ident.to_string();
    let doc = collect_doc_text(&item_trait.attrs);
    if doc.trim().is_empty() {
        violations.push(format!(
            "{display_path}: trait `{trait_name}` is missing docs"
        ));
    } else if item_trait.unsafety.is_some() && !doc.contains("# Safety") {
        violations.push(format!(
            "{display_path}: unsafe trait `{trait_name}` is missing `# Safety` section"
        ));
    }
    for item in &item_trait.items {
        if let TraitItem::Fn(method) = item {
            check_callable(
                display_path,
                &method.sig,
                &method.attrs,
                method.sig.unsafety.is_some(),
                true,
                violations,
            );
        } else if let TraitItem::Const(assoc_const) = item {
            let label = format!("{trait_name}::{}", assoc_const.ident);
            require_doc(
                display_path,
                "trait const",
                &label,
                &assoc_const.attrs,
                violations,
            );
        } else if let TraitItem::Type(assoc_ty) = item {
            let label = format!("{trait_name}::{}", assoc_ty.ident);
            require_doc(
                display_path,
                "trait associated type",
                &label,
                &assoc_ty.attrs,
                violations,
            );
        }
    }
}

/// Checks associated items inside an inherent or trait `impl` block.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `is_trait_impl` - `true` when implementing a trait (`impl Trait for Type`).
/// * `items` - Slice of [`ImplItem`] nodes.
/// * `violations` - Mutable list receiving violation descriptions.
fn check_impl_items(
    display_path: &str,
    is_trait_impl: bool,
    items: &[ImplItem],
    violations: &mut Vec<String>,
) {
    for item in items {
        if let ImplItem::Fn(method) = item {
            check_callable(
                display_path,
                &method.sig,
                &method.attrs,
                method.sig.unsafety.is_some(),
                is_trait_impl,
                violations,
            );
        } else if let ImplItem::Const(assoc_const) = item {
            require_doc(
                display_path,
                "associated const",
                &assoc_const.ident.to_string(),
                &assoc_const.attrs,
                violations,
            );
        } else if let ImplItem::Type(assoc_ty) = item {
            require_doc(
                display_path,
                "associated type",
                &assoc_ty.ident.to_string(),
                &assoc_ty.attrs,
                violations,
            );
        }
    }
}

/// Checks foreign declarations inside `extern "C"` / `extern "system"` blocks.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `items` - Foreign items declared in the `extern` block.
/// * `violations` - Mutable violation accumulator.
fn check_foreign_items(display_path: &str, items: &[ForeignItem], violations: &mut Vec<String>) {
    for item in items {
        if let ForeignItem::Fn(foreign_fn) = item {
            check_callable(
                display_path,
                &foreign_fn.sig,
                &foreign_fn.attrs,
                true,
                false,
                violations,
            );
        } else if let ForeignItem::Static(foreign_static) = item {
            require_doc(
                display_path,
                "foreign static",
                &foreign_static.ident.to_string(),
                &foreign_static.attrs,
                violations,
            );
        }
    }
}

/// Rejects `use` statements importing banned ad-hoc error crates (`anyhow`, `thiserror`, `eyre`, `miette`, `snafu`).
///
/// # Arguments
/// * `display_path` - File path label.
/// * `tree` - Parsed `syn::UseTree`.
/// * `violations` - Mutable violation accumulator.
fn check_forbidden_use_tree(display_path: &str, tree: &UseTree, violations: &mut Vec<String>) {
    if let UseTree::Path(use_path) = tree {
        let root = use_path.ident.to_string();
        if matches!(
            root.as_str(),
            "anyhow" | "thiserror" | "eyre" | "miette" | "snafu" | "failure"
        ) {
            violations.push(format!(
                "{display_path}: forbidden error crate `{root}`; use `rook_error::RookError`"
            ));
        }
    }
}

/// Checks whether `attrs` derives an `Error` trait (`#[derive(..., Error)]`).
///
/// # Arguments
/// * `attrs` - Outer attributes on an `enum` item.
///
/// # Returns
/// `true` if any `#[derive(...)]` token list references `Error`.
fn derives_error_trait(attrs: &[Attribute]) -> bool {
    for attr in attrs {
        if attr.path().is_ident("derive")
            && let Meta::List(meta_list) = &attr.meta
        {
            let tokens_str = meta_list.tokens.to_string();
            if tokens_str
                .split(',')
                .any(|part| part.trim() == "Error" || part.trim().ends_with("::Error"))
            {
                return true;
            }
        }
    }
    false
}

/// Verifies that every struct, union, or enum-variant field has a non-empty `///` doc comment.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `owner` - Name of the enclosing struct, union, or enum variant.
/// * `fields` - Iterator over [`Field`] nodes.
/// * `violations` - Mutable list receiving violation descriptions.
fn check_fields<'a>(
    display_path: &str,
    owner: &str,
    fields: impl Iterator<Item = &'a Field>,
    violations: &mut Vec<String>,
) {
    for (idx, field) in fields.enumerate() {
        let field_name = field
            .ident
            .as_ref()
            .map_or_else(|| idx.to_string(), ToString::to_string);
        let qualified = format!("{owner}.{field_name}");
        require_doc(display_path, "field", &qualified, &field.attrs, violations);
    }
}

/// Verifies summary, `# Arguments`, `# Returns`, `# Errors`, and `# Safety` sections on a callable.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `sig` - Parsed function [`Signature`].
/// * `attrs` - Outer attributes attached to the function/method.
/// * `requires_safety` - `true` when callable is `unsafe fn` or foreign `extern` fn.
/// * `is_trait_decl_or_impl` - `true` for trait methods or trait-impl methods.
/// * `violations` - Mutable list receiving violation descriptions.
fn check_callable(
    display_path: &str,
    sig: &Signature,
    attrs: &[Attribute],
    requires_safety: bool,
    is_trait_decl_or_impl: bool,
    violations: &mut Vec<String>,
) {
    let fn_name = sig.ident.to_string();
    let doc = collect_doc_text(attrs);
    if doc.trim().is_empty() {
        violations.push(format!("{display_path}: fn `{fn_name}` is missing docs"));
        return;
    }

    let params = extract_param_names(sig);
    if !params.is_empty() {
        if !doc.contains("# Arguments") {
            violations.push(format!(
                "{display_path}: fn `{fn_name}` is missing `# Arguments` section"
            ));
        }
        for param in &params {
            let needle = format!("`{param}`");
            if !doc.contains(&needle) {
                violations.push(format!(
                    "{display_path}: fn `{fn_name}` does not document argument `{param}`"
                ));
            }
        }
    }

    let is_test = has_test_attribute(attrs);
    if !is_test
        && !is_trait_decl_or_impl
        && !is_result_return(&sig.output)
        && is_non_unit_return(&sig.output)
        && !doc.contains("# Returns")
    {
        violations.push(format!(
            "{display_path}: non-unit fn `{fn_name}` is missing `# Returns` section"
        ));
    }
    if !is_test && is_result_return(&sig.output) {
        if !doc.contains("# Returns") {
            violations.push(format!(
                "{display_path}: fallible fn `{fn_name}` is missing `# Returns` section"
            ));
        }
        if !doc.contains("# Errors") {
            violations.push(format!(
                "{display_path}: fallible fn `{fn_name}` is missing `# Errors` section"
            ));
        }
    }
    if requires_safety && !doc.contains("# Safety") {
        violations.push(format!(
            "{display_path}: unsafe fn `{fn_name}` is missing `# Safety` section"
        ));
    }
}

/// Extracts bound identifier names of all non-receiver parameters in `sig` (including destructured patterns).
///
/// # Arguments
/// * `sig` - Function signature to inspect.
///
/// # Returns
/// Ordered list of bound parameter identifier strings.
fn extract_param_names(sig: &Signature) -> Vec<String> {
    let mut names = Vec::new();
    for input in &sig.inputs {
        if let FnArg::Typed(pat_ty) = input {
            collect_pat_idents(&pat_ty.pat, &mut names);
        }
    }
    names
}

/// Recursively collects bound parameter identifiers from `pat` (ignoring `_` wildcards).
///
/// # Arguments
/// * `pat` - Parameter pattern AST node.
/// * `out` - Mutable list accumulating parameter identifier names.
fn collect_pat_idents(pat: &Pat, out: &mut Vec<String>) {
    if let Pat::Ident(pat_ident) = pat {
        out.push(pat_ident.ident.to_string());
    } else if let Pat::Tuple(pat_tuple) = pat {
        for elem in &pat_tuple.elems {
            collect_pat_idents(elem, out);
        }
    } else if let Pat::TupleStruct(pat_ts) = pat {
        for elem in &pat_ts.elems {
            collect_pat_idents(elem, out);
        }
    } else if let Pat::Struct(pat_struct) = pat {
        for field in &pat_struct.fields {
            collect_pat_idents(&field.pat, out);
        }
    } else if let Pat::Slice(pat_slice) = pat {
        for elem in &pat_slice.elems {
            collect_pat_idents(elem, out);
        }
    } else if let Pat::Reference(pat_ref) = pat {
        collect_pat_idents(&pat_ref.pat, out);
    } else if let Pat::Paren(pat_paren) = pat {
        collect_pat_idents(&pat_paren.pat, out);
    } else if let Pat::Or(pat_or) = pat {
        for first_case in pat_or.cases.iter().take(1) {
            collect_pat_idents(first_case, out);
        }
    }
}

/// Determines whether `attrs` includes a `#[test]` attribute.
///
/// # Arguments
/// * `attrs` - Attribute slice on a function item.
///
/// # Returns
/// `true` if any attribute path ends with `test`, otherwise `false`.
fn has_test_attribute(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "test")
    })
}

/// Determines whether `output` returns a non-unit, non-never value (`!= ()` and `!= !`).
///
/// # Arguments
/// * `output` - Function return type AST node.
///
/// # Returns
/// `true` when `output` specifies a concrete value type other than `()` or `!`.
fn is_non_unit_return(output: &ReturnType) -> bool {
    match output {
        ReturnType::Default => false,
        ReturnType::Type(_, ty) => {
            if let Type::Tuple(tup) = &**ty {
                !tup.elems.is_empty()
            } else {
                !matches!(&**ty, Type::Never(_))
            }
        }
    }
}

/// Determines whether a [`ReturnType`] refers to `Result` or `RookResult`.
///
/// # Arguments
/// * `output` - Function return type AST node.
///
/// # Returns
/// `true` when the return type is a path ending in `Result` or `RookResult`.
fn is_result_return(output: &ReturnType) -> bool {
    match output {
        ReturnType::Default => false,
        ReturnType::Type(_, ty) => {
            if let Type::Path(type_path) = &**ty {
                type_path.path.segments.last().is_some_and(|seg| {
                    let name = seg.ident.to_string();
                    name == "Result" || name == "RookResult"
                })
            } else {
                false
            }
        }
    }
}

/// Asserts that `attrs` contains non-empty `#[doc = "..."]` text, recording a violation otherwise.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `kind` - Human-readable item kind (`"struct"`, `"field"`, etc.).
/// * `name` - Item identifier label.
/// * `attrs` - Attributes attached to the item.
/// * `violations` - Mutable list receiving violation descriptions.
fn require_doc(
    display_path: &str,
    kind: &str,
    name: &str,
    attrs: &[Attribute],
    violations: &mut Vec<String>,
) {
    if collect_doc_text(attrs).trim().is_empty() {
        violations.push(format!("{display_path}: {kind} `{name}` is missing docs"));
    }
}

/// Concatenates all `#[doc = "..."]` string literals present in `attrs`.
///
/// # Arguments
/// * `attrs` - Slice of `syn::Attribute` nodes.
///
/// # Returns
/// Newline-joined documentation text.
fn collect_doc_text(attrs: &[Attribute]) -> String {
    let mut buf = String::new();
    for attr in attrs {
        if attr.path().is_ident("doc")
            && let Meta::NameValue(nv) = &attr.meta
            && let syn::Expr::Lit(expr_lit) = &nv.value
            && let Lit::Str(lit_str) = &expr_lit.lit
        {
            buf.push_str(&lit_str.value());
            buf.push(char::from(0x0A));
        }
    }
    buf
}
