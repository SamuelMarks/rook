// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.0–4.6 target standard gating, `declare(...)` refinement, and `--strict-r46` lint tests.

use super::{analyze_src, test_err};
use rook_ast::{AstArena, AstModule};
use rook_core::{DimExtent, FileId, RLanguageVersion, ScopeId, Unresolved};
use rook_error::{RookError, RookResult, ensure};
use rook_parser::parse_source_for_version;
use rook_sema::{
    BindingOrigin, GuardedPrimitive, NaState, PrimitiveGuardStatus, R46BestPracticeRule, RDataType,
    ShapeState, analyze_module_for_version, base_symbol_required_version, check_r46_best_practices,
    check_r46_best_practices_for_version, enforce_strict_r46_for_version, resolve_ast_for_version,
    resolve_ast_with_imports_and_version,
};
use rook_source::SymbolInterner;

/// Verifies R 4.3–4.6 pipe extractions, `%|%` lazy demand and lattice transfer, and `declare(...)`
/// 5-axis type/shape/`no_na` refinement.
#[test]
fn r46_pipe_coalesce_and_declare_refinement_cover_all_branches() -> RookResult<()> {
    let src = r"
        pipe_ext <- list(a = 1L) |> _$a
        c_null <- NULL %|% 42L
        c_non_null <- 10L %|% 99L
        f_dyn_coal <- function(x, lazy_rhs) {
            x %|% lazy_rhs
        }
        f_shadow_coal <- function() {
            `%|%` <- function(lhs_p, rhs_p) rhs_p
            1L %|% 2L
        }
        f_decl <- function(a, b, c, d, e, g, h, k, dyn_len) {
            loc_w <- 1.0
            declare(
                ,
                1L,
                pkg::type(a = double(1L)),
                unknown_clause(a),
                type(
                    double(1L),
                    a = ,
                    a = 1L,
                    a = pkg::double(1L),
                    a = bogus(1L),
                    unbound_z = double(1L),
                    loc_w = double(1L),
                    a = double(1L),
                    b = numeric(4L),
                    c = integer(),
                    d = logical(dyn_len),
                    e = character(2L),
                    g = complex(1L),
                    h = raw(3L),
                    k = list(2L)
                ),
                no_na(, 1L, unbound_z, loc_w, a, b)
            )
            a + 1.0
        }
        outer_v <- 1L
        f_decl_outer <- function() {
            declare(type(outer_v = integer(1L)), no_na(outer_v))
            outer_v
        }
    ";
    let (sema, interner) = analyze_src(src)?;

    let a_sym = interner.lookup("a").ok_or_else(|| test_err("a"))?;
    let b_sym = interner.lookup("b").ok_or_else(|| test_err("b"))?;
    let mut saw_refined_a = false;
    let mut saw_refined_b = false;
    for b in sema.scopes.bindings() {
        if b.name == a_sym && matches!(b.origin, BindingOrigin::Parameter(_)) {
            ensure(
                b.ty.data_type == RDataType::Double
                    && b.ty.shape == ShapeState::Scalar
                    && b.ty.na == NaState::GuaranteedNoNa,
                "declare(type(a = double(1L)), no_na(a)) refined parameter lattice",
            )?;
            saw_refined_a = true;
        }
        if b.name == b_sym && matches!(b.origin, BindingOrigin::Parameter(_)) {
            ensure(
                b.ty.data_type == RDataType::Double
                    && b.ty.shape == ShapeState::KnownLen(DimExtent::new(4))
                    && b.ty.na == NaState::GuaranteedNoNa,
                "declare(type(b = numeric(4L)), no_na(b)) refined KnownLen(4)",
            )?;
            saw_refined_b = true;
        }
    }
    ensure(saw_refined_a && saw_refined_b, "refined both a and b")
}

/// Verifies all 7 `R46BestPracticeRule` static lint diagnostics and `E1003` diagnostic conversion.
#[test]
fn r46_best_practice_lints_cover_all_seven_rules() -> RookResult<()> {
    let lint_src = r#"
        u1 <- T
        u2 <- F
        T <- TRUE
        FALSE -> F
        local_fn <- function(T) {
            T
        }
        s1 <- 1L:length(u1)
        s2 <- 1.0:nrow(u1)
        s3 <- 1L:ncol(u1)
        s_ok1 <- 2L:length(u1)
        s_ok2 <- 1L:sum(u1)
        s_ok3 <- 1L:(\(z) z)(1L)
        s_ok4 <- NA_real_:length(u1)
        s_ok5 <- u1:5L
        v_idx <- c(1L, 2L)
        v_idx[1L] <- 5L
        if (c(TRUE, FALSE)) 1L
        if (c(TRUE)) 1L
        while (seq_len(0L)) { break }
        b_bad <- c(TRUE, TRUE) && TRUE
        b_bad2 <- FALSE || c(FALSE, TRUE)
        v_sap <- sapply(1L:3L, \(z) z)
        library(stats)
        require("utils")
        df_bad <- data.frame(1L, x = 2L, stringsAsFactors = TRUE)
        df_ok <- read.csv("f.csv", "stringsAsFactors" = FALSE)
        rt_bad <- read.table("f.txt", "stringsAsFactors" = TRUE)
        target_fn <- function(..1, alpha = 1L, alt = 2L, beta = 3L, ..., gamma = 4L) {
            alpha + alt + beta + gamma
        }
        c1 <- target_fn(10L, alpha = 1L, be = 2L, al = 3L, ga = 4L, extra = 5L)
        (function(z) z)(1L)
    "#;
    let (lint_sema, lint_interner) = analyze_src(lint_src)?;
    let diags = check_r46_best_practices(&lint_sema, &lint_interner);

    let all_rules = [
        R46BestPracticeRule::ColonLengthHazard,
        R46BestPracticeRule::MutableTrueFalseSymbol,
        R46BestPracticeRule::TypeUnstableSapply,
        R46BestPracticeRule::LegacyStringsAsFactors,
        R46BestPracticeRule::ImplicitVectorLogicalGuard,
        R46BestPracticeRule::NamespacePollutionLibrary,
        R46BestPracticeRule::PartialMatchHazard,
    ];
    for rule in all_rules {
        ensure(rule.to_string() == rule.as_str(), "rule Display == as_str")?;
        ensure(
            diags.iter().any(|d| d.rule == rule),
            "every R46BestPracticeRule variant triggered",
        )?;
    }
    let first_err = diags
        .into_iter()
        .next()
        .ok_or_else(|| test_err("expected lints"))?
        .into_rook_error();
    ensure(
        first_err.code().as_str() == "E1003",
        "R46LintDiagnostic::into_rook_error produces E1003",
    )
}

/// Verifies `RLanguageVersion` gating across `R 4.3` and `R 4.4` (`%||%`, `Tailcall`, `sort_by`, polyfills).
#[test]
fn sema_language_version_gating_r43_and_r44_tiers() -> RookResult<()> {
    ensure(
        base_symbol_required_version("sum").is_none()
            && base_symbol_required_version("%||%").is_some()
            && base_symbol_required_version("Tailcall").is_some()
            && base_symbol_required_version("sort_by").is_some()
            && base_symbol_required_version("use").is_some()
            && base_symbol_required_version("grepv").is_some(),
        "base_symbol_required_version coverage",
    )?;

    for r44_src in [
        "NULL %||% 42L",
        "NULL %|% 42L",
        "f <- function(n) if (n <= 0L) 0L else Tailcall(f, n - 1L)",
        "sort_by(c(3L, 1L, 2L), c(3L, 1L, 2L))",
        "ref <- sort_by",
        "base::sort_by(1:3, 3:1)",
        r#""base"::"sort_by"(1:3, 3:1)"#,
        "fn_ref <- base::Tailcall",
    ] {
        let mut int = SymbolInterner::new();
        let ast = parse_source_for_version(FileId::MIN, r44_src, &mut int, RLanguageVersion::R4_3)?;
        let err =
            analyze_module_for_version(Unresolved::new(ast), &mut int, RLanguageVersion::R4_3);
        ensure(
            matches!(
                err,
                Err(RookError::FeatureRequiresNewerRVersion {
                    required: RLanguageVersion::R4_4,
                    selected: RLanguageVersion::R4_3,
                    ..
                })
            ),
            "R 4.3 rejects R 4.4 base features",
        )?;
    }

    let polyfill_src = r"
        `%||%` <- function(a, b) if (is.null(a)) b else a
        sort_by <- function(x, y) x
        r1 <- NULL %||% 10L
        r2 <- sort_by(1:3, 3:1)
        r3 <- mypkg::sort_by
        r4 <- mypkg::sort_by(1:3)
        r5 <- 1L %unbound_special_op% 2L
        f_empty_arg <- function(a = 1L) a
        r6 <- f_empty_arg(a = )
    ";
    let mut poly_int = SymbolInterner::new();
    let poly_ast = parse_source_for_version(
        FileId::MIN,
        polyfill_src,
        &mut poly_int,
        RLanguageVersion::R4_3,
    )?;
    let poly_sema = resolve_ast_with_imports_and_version(
        poly_ast,
        &mut poly_int,
        &[("mypkg", &["sort_by"])],
        RLanguageVersion::R4_3,
    )?;
    ensure(
        poly_sema.lang_version == RLanguageVersion::R4_3,
        "R 4.3 user polyfills and non-base namespace lookups succeed",
    )?;

    let r44_ok_src = r"
        f_tc <- function(n, acc = 0L) if (n <= 0L) acc else Tailcall(f_tc, n - 1L, acc + n)
        v1 <- (NULL %||% 5L) + f_tc(3L)
        v2 <- sort_by(c(2L, 1L), c(2L, 1L))
        f_lazy <- function(x, y) x %||% y
    ";
    let mut i44 = SymbolInterner::new();
    let ast44 =
        parse_source_for_version(FileId::MIN, r44_ok_src, &mut i44, RLanguageVersion::R4_4)?;
    let sema44 = resolve_ast_for_version(ast44, &mut i44, RLanguageVersion::R4_4)?;
    ensure(sema44.lang_version == RLanguageVersion::R4_4, "R 4.4 valid")
}

/// Verifies `RLanguageVersion` gating across `R 4.4`, `R 4.5`, and `R 4.6` (`use`, `grepv`, `--strict-r46`).
#[test]
fn sema_language_version_gating_r45_and_r46_tiers() -> RookResult<()> {
    for r45_src in [
        r#"use("stats", c("sd", "var"))"#,
        r#"grepv("^a", c("apple", "pear"))"#,
        r#"base::grepv("^a", c("apple"))"#,
        "gref <- grepv",
    ] {
        let mut int = SymbolInterner::new();
        let ast = parse_source_for_version(FileId::MIN, r45_src, &mut int, RLanguageVersion::R4_4)?;
        let err =
            analyze_module_for_version(Unresolved::new(ast), &mut int, RLanguageVersion::R4_4);
        ensure(
            matches!(
                err,
                Err(RookError::FeatureRequiresNewerRVersion {
                    required: RLanguageVersion::R4_5,
                    selected: RLanguageVersion::R4_4,
                    ..
                })
            ),
            "R 4.4 rejects R 4.5 use() and grepv()",
        )?;
    }

    let r45_lint_candidate = r#"
        use("stats", "sd")
        m <- grepv("^a", c("apple", "banana"))
        bad_seq <- 1:length(m)
    "#;
    let mut i45 = SymbolInterner::new();
    let ast45 = parse_source_for_version(
        FileId::MIN,
        r45_lint_candidate,
        &mut i45,
        RLanguageVersion::R4_5,
    )?;
    let sema45 =
        analyze_module_for_version(Unresolved::new(ast45), &mut i45, RLanguageVersion::R4_5)?;
    ensure(
        check_r46_best_practices_for_version(sema45.inner(), &i45, RLanguageVersion::R4_5)
            .is_empty()
            && matches!(
                enforce_strict_r46_for_version(sema45.inner(), &i45, RLanguageVersion::R4_5),
                Err(RookError::FeatureRequiresNewerRVersion {
                    required: RLanguageVersion::R4_6,
                    selected: RLanguageVersion::R4_5,
                    ..
                })
            ),
        "R 4.5 suppresses R 4.6 lints and rejects --strict-r46",
    )?;

    let empty_ast = AstModule {
        file: FileId::MIN,
        arena: AstArena::new(),
        top_stmts: Vec::new(),
        tokens: Vec::new(),
    };
    let mut i_empty = SymbolInterner::new();
    let sema_empty = resolve_ast_for_version(empty_ast, &mut i_empty, RLanguageVersion::R4_0)?;
    ensure(
        enforce_strict_r46_for_version(&sema_empty, &i_empty, RLanguageVersion::R4_0).is_err(),
        "empty-tokens fallback span covered",
    )?;

    let mut i46 = SymbolInterner::new();
    let ast46 = parse_source_for_version(
        FileId::MIN,
        r45_lint_candidate,
        &mut i46,
        RLanguageVersion::R4_6,
    )?;
    let sema46 =
        analyze_module_for_version(Unresolved::new(ast46), &mut i46, RLanguageVersion::R4_6)?;
    ensure(
        !check_r46_best_practices_for_version(sema46.inner(), &i46, RLanguageVersion::R4_6)
            .is_empty()
            && matches!(
                enforce_strict_r46_for_version(sema46.inner(), &i46, RLanguageVersion::R4_6),
                Err(RookError::StrictR46AntiPattern { .. })
            ),
        "R 4.6 emits and enforces R 4.6 lints",
    )?;

    let mut i46_clean = SymbolInterner::new();
    let ast46_clean = parse_source_for_version(
        FileId::MIN,
        "xs <- seq_len(4L); d <- base::...",
        &mut i46_clean,
        RLanguageVersion::R4_6,
    )?;
    let sema46_clean =
        resolve_ast_for_version(ast46_clean, &mut i46_clean, RLanguageVersion::R4_6)?;
    ensure(
        sema46_clean.scopes.guard_status(
            ScopeId::MIN,
            GuardedPrimitive::NullCoalesce,
            &SymbolInterner::new(),
        ) == PrimitiveGuardStatus::ProvenUnshadowed,
        "NullCoalesce guard_status on empty interner returns ProvenUnshadowed",
    )?;
    enforce_strict_r46_for_version(&sema46_clean, &i46_clean, RLanguageVersion::R4_6)
}
