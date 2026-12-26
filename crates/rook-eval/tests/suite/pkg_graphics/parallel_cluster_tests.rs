// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration tests for Phase 11 `parallel::` multi-core `mclapply`, `mcmapply`, `PSOCK`/`FORK`
//! worker clusters, `L'Ecuyer-CMRG` stream stepping, and `E1504` worker fault propagation.

use super::{assert_fresh_r_errs, assert_r_err, assert_r_true};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::{FixedParallelHostAdapter, RSession};

/// Verifies `OsParallelHostAdapter` and `FixedParallelHostAdapter` core-detection ports.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`] left configured with `FixedParallelHostAdapter(Some(2), Some(1))`.
///
/// # Returns
/// `Ok(())` when all core-detection assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_parallel_host_adapters(s: &mut RSession) -> RookResult<()> {
    let mut os_sess = RSession::new(Vec::new());
    assert_r_true(
        &mut os_sess,
        r"
        library(parallel)
        c_log <- detectCores(logical = TRUE)
        c_phys <- detectCores(all.tests = TRUE, logical = FALSE)
        is.integer(c_log) && c_log >= 1L && is.integer(c_phys) && c_phys >= 1L
        ",
        "OsParallelHostAdapter detectCores",
    )?;
    s.vm.set_parallel_host(Box::new(FixedParallelHostAdapter::new(Some(8), Some(4))));
    assert_r_true(
        s,
        "parallel::detectCores(logical = TRUE) == 8L && parallel::detectCores(logical = FALSE) == 4L",
        "FixedParallelHostAdapter 8/4",
    )?;
    s.vm.set_parallel_host(Box::new(FixedParallelHostAdapter::new(None, None)));
    assert_r_true(
        s,
        "is.na(parallel::detectCores(logical = TRUE)) && is.na(parallel::detectCores(logical = FALSE))",
        "FixedParallelHostAdapter None -> NA",
    )?;
    s.vm.set_parallel_host(Box::new(FixedParallelHostAdapter::new(Some(2), Some(1))));
    Ok(())
}

/// Verifies `mclapply`, `mcmapply`, `splitIndices`, and `L'Ecuyer-CMRG` stream reproducibility.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`] configured with `FixedParallelHostAdapter`.
///
/// # Returns
/// `Ok(())` when all `mclapply`, `mcmapply`, and CMRG reproducibility assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_mclapply_mcmapply_and_cmrg_reproducibility(s: &mut RSession) -> RookResult<()> {
    verify_parallel_host_adapters(s)?;

    assert_r_true(
        s,
        r#"
        library(parallel)
        si1 <- splitIndices(7L, 3L); si2 <- splitIndices(2L, 5L)
        si3 <- splitIndices(0L, 3L); si3b <- splitIndices(5L, 0L); si4 <- splitIndices(4L, 1L)
        set.seed(77L, kind = "L'Ecuyer-CMRG")
        st_a <- nextRNGStream(.Random.seed)
        st_b <- nextRNGSubStream(st_a)
        cmrg_raw1 <- .rook_cmrg_step(.Random.seed, FALSE)
        cmrg_raw2 <- .rook_cmrg_step(.Random.seed, TRUE)
        ns_fast_clos <- evalq((function(a) function(x) x + a + pi)(1)(2), asNamespace("parallel"))
        identical(cmrg_raw1, st_a) && identical(cmrg_raw2, nextRNGSubStream(.Random.seed)) &&
            length(st_b) == length(st_a) && length(si3b) == 0L && abs(ns_fast_clos - (3 + pi)) < 1e-12 &&
        {
            delayedAssign("lazy_global_unused", 99L)
            mc_single_2core <- mclapply(list(42L), identity, mc.cores = 2L)
            mc_named_chr <- mclapply(c(k1 = "x", k2 = "y"), paste0, "_z", mc.cores = 1L)

            set.seed(10L, kind = "Mersenne-Twister")
            mc.reset.stream()
            mt_draws <- mclapply(1:3, function(i) runif(1L), mc.cores = 2L, mc.set.seed = TRUE)
            mt_same <- mclapply(1:2, function(i) runif(1L), mc.cores = 2L, mc.set.seed = FALSE)

            set.seed(2026L, kind = "L'Ecuyer-CMRG")
            mc.reset.stream()
            draws_1core <- unlist(mclapply(1:6, function(i) rnorm(2L), mc.cores = 1L, mc.preschedule = FALSE, mc.set.seed = TRUE))
            set.seed(2026L, kind = "L'Ecuyer-CMRG")
            draws_4core <- unlist(mclapply(1:6, function(i) rnorm(2L), mc.cores = 4L, mc.preschedule = FALSE, mc.set.seed = TRUE))
            draws_next <- unlist(mclapply(1:4, function(i) rnorm(1L), mc.cores = 2L, mc.preschedule = TRUE))

            global_bias <- 100L
            make_adder <- function(k) function(x, scale = 1L, shift = 0L) (x + k) * scale + shift + global_bias
            fn_add <- make_adder(5L)
            options(mc.cores = 2L)
            res_named <- mclapply(c(a = 1L, b = 2L, c = 3L), fn_add, 2L, shift = 7L)
            res_chr <- mclapply(c("x", "y"), paste0, "_ok", mc.cores = 2L)
            res_empty <- mclapply(list(), identity, mc.cores = 2L)

            mm_vec <- mcmapply(function(x, y, z, w = 0L) x + y + z + w, c(u = 1L, v = 2L), 10:13,
                               MoreArgs = list(100L, w = 5L), SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.cores = 2L)
            mm_mat <- mcmapply(function(x, y) c(r1 = x, r2 = y), c("c1", "c2", "c3"), 1:3,
                               SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.preschedule = FALSE, mc.cores = 2L)
            mm_rag <- mcmapply(function(n) seq_len(n), 1:3, MoreArgs = NULL, SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.cores = 2L)
            mm_unnamed_num <- mcmapply(`+`, x = 1:2, y = 3:4, SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.cores = 1L)
            mm_nosimp <- mcmapply(`+`, 1:3, 4:6, SIMPLIFY = FALSE, USE.NAMES = FALSE, mc.cores = 1L)
            mm_empty1 <- mcmapply(`+`)
            mm_empty2 <- mcmapply(`+`, integer(0), 1:3)

            length(mc_single_2core) == 1L && length(mc_named_chr) == 2L && length(mm_unnamed_num) == 2L &&
                length(si1) == 3L && length(si2) == 2L && length(si3) == 0L && length(si4) == 1L &&
                mt_draws[[1L]] != mt_draws[[2L]] && mt_same[[1L]] == mt_same[[2L]] &&
                identical(draws_1core, draws_4core) && length(draws_next) == 4L &&
                identical(names(res_named), c("a", "b", "c")) && res_named$a == (1L + 5L) * 2L + 7L + 100L &&
                is.null(names(res_chr)) && res_chr[[2L]] == "y_ok" && length(res_empty) == 0L &&
                identical(names(mm_vec), c("u", "v", "u", "v")) && mm_vec[1L] == 116L &&
                identical(dim(mm_mat), c(2L, 3L)) && identical(colnames(mm_mat), c("c1", "c2", "c3")) &&
                is.list(mm_rag) && is.list(mm_nosimp) && length(mm_empty1) == 0L && length(mm_empty2) == 0L
        }
        "#,
        "mclapply, mcmapply, and L'Ecuyer-CMRG multi-core reproducibility",
    )
}

/// Verifies `PSOCK` and `FORK` clusters, `clusterSetRNGStream`, `clusterExport`, `clusterEvalQ`, and `par*` apply helpers.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`] with `FixedParallelHostAdapter(Some(2), Some(1))`.
///
/// # Returns
/// `Ok(())` when all cluster lifecycle and `parApply` family assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_psock_fork_clusters_and_par_apply(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        library(parallel)
        cl_def <- makeCluster(); stopCluster(cl_def)
        cl_hosts <- makeCluster(c("worker1", NA_character_), type = "SOCK")
        txt_cl <- paste(capture.output(print(cl_hosts)), collapse = "\n")
        txt_empty_cl <- paste(capture.output(print.cluster(structure(list(), class = "cluster"))), collapse = "\n")
        let_na <- paste(capture.output(print.cluster(structure(list(list(NA_character_)), class = "cluster"))), collapse = "\n")
        let_prim <- paste(capture.output(print.cluster(structure(list(1L), class = "cluster"))), collapse = "\n")
        let_nonl <- paste(capture.output(print.cluster(structure(1L, class = "cluster"))), collapse = "\n")
        stopCluster(cl_hosts)

        fork_var <- 77L
        cl_fork <- makeForkCluster(2L)
        fork_vals <- parSapply(cl_fork, 1:2, function(i) i + fork_var)
        stopCluster(cl_fork)

        cl <- makePSOCKcluster(2L)
        setDefaultCluster(cl)
        has_def <- inherits(getDefaultCluster(), "SOCKcluster")

        shared_k <- 10L
        custom_env <- new.env(parent = emptyenv()); custom_env$mult <- 3L
        clusterExport(NULL, "shared_k")
        clusterExport(cl, "mult", envir = custom_env)

        eq_res <- clusterEvalQ(NULL, { local_bias <- 5L; shared_k + local_bias })
        cc_res <- clusterCall(cl = NULL, fun = function(a, b = 1L) local_bias + a + b, 2L, b = 4L)

        clusterSetRNGStream(NULL, 999L)
        r_a <- unlist(clusterEvalQ(cl, runif(2L)))
        clusterSetRNGStream(cl, 999L)
        r_b <- unlist(clusterEvalQ(cl, runif(2L)))
        clusterSetRNGStream(cl, NULL)
        r_c <- unlist(clusterEvalQ(cl, runif(1L)))

        ca1 <- clusterApply(NULL, 1:5, function(x, p, q = 0L) x * mult + p + q, 10L, q = 1L)
        ca2 <- clusterApplyLB(cl, 1L, function(x) x + local_bias)
        ca_empty <- clusterApply(cl, list(), identity)

        pl <- parLapply(NULL, c(p = 1L, q = 2L, r = 3L), function(x, d, e = 0L) x + d + e, 5L, e = 2L)
        pl_unnamed <- parLapply(cl, c("a", "b"), identity)
        ps_zero_len <- parSapply(cl, 1:2, function(x) integer(0))
        ps_list_elem <- parSapply(cl, 1:2, function(x) list(x))
        ps_mat_nonames <- parSapply(cl, 1:2, function(x) c(x, x + 1L))
        ps_mat_outer_only <- parSapply(cl, c(c1 = 1L, c2 = 2L), function(x) c(x, x + 1L))
        ps_chr <- parSapply(cl, c("aa", "bbb"), nchar)
        ps_noname <- parSapply(cl, c("aa", "bbb"), nchar, USE.NAMES = FALSE)
        ps_list <- parSapply(cl, 1:2, function(x) x * 2L, simplify = FALSE)
        ps_empty <- parSapply(cl, list(), identity)

        M <- matrix(1:6, nrow = 2L, ncol = 3L, dimnames = list(c("row1", "row2"), c("col1", "col2", "col3")))
        M_nodn <- matrix(1:6, nrow = 2L, ncol = 3L)
        pa_row <- parApply(NULL, M, 1L, function(v, add, sc = 1L) sum(v) * sc + add, 1L, sc = 2L)
        pa_col_list <- parApply(cl, M_nodn, 2L, range, simplify = FALSE)
        pr_sum <- parRapply(NULL, M, sum)
        pc_rng <- parCapply(cl, M, range)
        pr_zero <- parRapply(cl, matrix(numeric(0), nrow = 0L, ncol = 2L), sum)

        stopCluster(cl)
        cleared_def <- is.null(getDefaultCluster())
        cl2 <- makeCluster(1L, type = "FORK")
        setDefaultCluster(cl2); setDefaultCluster(NULL)
        cleared_null <- is.null(getDefaultCluster())
        stopCluster(cl2)

        nzchar(let_na) && nzchar(let_prim) && nzchar(let_nonl) && length(pl_unnamed) == 2L &&
            is.list(ps_zero_len) && is.list(ps_list_elem) && is.matrix(ps_mat_nonames) && is.matrix(ps_mat_outer_only) &&
            grepl("worker1", txt_cl) && grepl("localhost", txt_empty_cl) &&
            identical(fork_vals, c(78L, 79L)) && has_def &&
            identical(eq_res, list(15L, 15L)) && identical(cc_res, list(11L, 11L)) &&
            identical(r_a, r_b) && r_a[1L] != r_a[3L] && length(r_c) == 2L &&
            length(ca1) == 5L && ca1[[1L]] == 14L && identical(ca2, list(6L)) && length(ca_empty) == 0L &&
            identical(names(pl), c("p", "q", "r")) && pl$p == 8L &&
            identical(names(ps_chr), c("aa", "bbb")) && is.null(names(ps_noname)) &&
            is.list(ps_list) && is.list(ps_empty) &&
            identical(names(pa_row), c("row1", "row2")) && pa_row[1L] == 19L &&
            is.list(pa_col_list) && identical(names(pr_sum), c("row1", "row2")) &&
            length(pc_rng) == 6L && length(pr_zero) == 0L && cleared_def && cleared_null
        "#,
        "PSOCK/FORK clusters, clusterSetRNGStream, clusterEvalQ, and parApply family",
    )
}

/// Validation error snippets exercised across `parallel::` multi-core and cluster builtins.
const PARALLEL_VALIDATION_ERRS: &[&str] = &[
    "parallel::detectCores(all.tests = new.env())",
    "parallel::detectCores(all.tests = NA)",
    "parallel::detectCores(logical = NA)",
    "parallel::detectCores(logical = logical(0))",
    "parallel::splitIndices(new.env(), 2L)",
    "parallel::splitIndices(4L, new.env())",
    "parallel::nextRNGStream(new.env())",
    "parallel::nextRNGStream(1:5)",
    "{ set.seed(1L, kind = 'Mersenne-Twister'); parallel::nextRNGStream(.Random.seed) }",
    "{ .Random.seed <- 'bad'; parallel::mc.reset.stream() }",
    "{ .Random.seed <- 'bad'; parallel::mclapply(1:2, identity) }",
    "{ .Random.seed <- 'bad'; parallel::mcmapply(identity, 1:2) }",
    "parallel::mclapply()",
    "parallel::mclapply(1:2)",
    "parallel::mclapply(1:2, 'no_such_fn_xyz')",
    "parallel::mclapply(1:2, identity, mc.preschedule = NA)",
    "parallel::mclapply(1:2, identity, mc.set.seed = NA)",
    "parallel::mclapply(1:2, identity, mc.cores = new.env())",
    "parallel::mclapply(1:2, identity, mc.cores = 0L)",
    "parallel::mclapply(1:2, identity, mc.cores = NA_integer_)",
    "parallel::mclapply(1:1e11, identity)",
    "parallel::mcmapply()",
    "parallel::mcmapply('no_such_fn_xyz', 1:2)",
    "parallel::mcmapply(`+`, 1:2, 3:4, SIMPLIFY = NA)",
    "parallel::mcmapply(`+`, 1:2, 3:4, USE.NAMES = NA)",
    "parallel::mcmapply(`+`, 1:2, 3:4, mc.preschedule = NA)",
    "parallel::mcmapply(`+`, 1:2, 3:4, mc.set.seed = NA)",
    "parallel::mcmapply(`+`, 1:2, 3:4, mc.cores = 0L)",
    "parallel::mcmapply(`+`, 1:2, 3:4, MoreArgs = 5L)",
    "parallel::mcmapply(identity, 1:1e11)",
    "parallel::mcmapply(function(x) stop('mcm_boom'), 1:2, mc.cores = 2L)",
    "parallel::makeCluster(2L, type = 'MPI')",
    "parallel::makeCluster(character(0))",
    "parallel::makeCluster(new.env())",
    "parallel::makeCluster(0L)",
    "parallel::makeCluster(NA_integer_)",
    "parallel::stopCluster()",
    "parallel::stopCluster(123L)",
    "parallel::setDefaultCluster(123L)",
    "{ cbad <- structure(list(), class = 'cluster'); parallel::stopCluster(cbad) }",
    "{ cbad2 <- structure(list(), class = 'cluster', cluster_id = NA_integer_); parallel::stopCluster(cbad2) }",
    "{ cbad3 <- structure(list(), class = 'cluster'); attr(cbad3, 'cluster_id') <- new.env(); parallel::stopCluster(cbad3) }",
    "{ c1 <- parallel::makeCluster(1L); parallel::stopCluster(c1); parallel::stopCluster(c1) }",
    "parallel::clusterSetRNGStream(123L, 1L)",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterSetRNGStream(c1, new.env()) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterSetRNGStream(c1, NA_integer_) }",
    "{ c1 <- parallel::makeCluster(1L); .Random.seed <- 'bad'; parallel::clusterSetRNGStream(c1, NULL) }",
    "parallel::clusterExport(123L, 'x')",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1, new.env()) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1, 'x', envir = 123L) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1, NA_character_) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1, 'no_such_var_xyz') }",
    "parallel::clusterEvalQ(123L, 1L)",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterEvalQ(c1, break) }",
    "parallel::clusterCall(123L, identity)",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterCall(c1) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterCall(c1, 'no_such_fn_xyz') }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterCall(c1, function() stop('cc_boom')) }",
    "parallel::clusterApply(123L, 1:2, identity)",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1, 1:2) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1, 1:2, 'no_such_fn_xyz') }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1, 1:1e11, identity) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1, 1:2, function(z) stop('ca_boom')) }",
    "parallel::parLapply(123L, 1:2, identity)",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1, 1:2) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1, 1:2, 'no_such_fn_xyz') }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parSapply(c1, 1:2, identity, simplify = NA) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parSapply(c1, 1:2, identity, USE.NAMES = NA) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1, 1:1e11, identity) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1, 1:2, function(z) stop('pl_boom')) }",
    "parallel::parApply(123L, matrix(1, 2, 2), 1L, sum)",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2)) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), new.env(), sum) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 3L, sum) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 1L) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 1L, 'no_such_fn_xyz') }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 1L, sum, simplify = NA) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, 1:4, 1L, sum) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 1L, function(r) stop('pa_boom')) }",
    "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parRapply(c1, matrix(1:4, 2, 2), function(r) new.env()) }",
    "withCallingHandlers(parallel::splitIndices('not_int', 2L), warning = function(w) stop('warn_abort'))",
];

/// Verifies `E1504` `ParallelWorkerFault` and all `parallel::` validation/error branches.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`].
///
/// # Returns
/// `Ok(())` when `ParallelWorkerFault` and every invalid invocation fail as expected.
///
/// # Errors
/// Propagates assertion errors.
fn verify_parallel_worker_fault_and_validation_errors(s: &mut RSession) -> RookResult<()> {
    let worker_err = assert_r_err(
        s,
        "parallel::mclapply(1:2, function(i) if (i == 2L) stop('worker_boom') else i, mc.cores = 2L)",
        "mclapply worker stop",
    )?;
    ensure(
        matches!(worker_err, RookError::ParallelWorkerFault { .. }),
        "expected E1504 ParallelWorkerFault",
    )?;
    assert_fresh_r_errs(PARALLEL_VALIDATION_ERRS)
}

/// Verifies `parallel::` multi-core `mclapply`, `mcmapply`, `PSOCK`/`FORK` worker clusters, and `L'Ecuyer-CMRG` stream stepping.
///
/// # Returns
/// `Ok(())` when all `parallel::` positive and negative checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn parallel_multicore_mclapply_clusters_and_cmrg_streams_cover_all_paths() -> RookResult<()> {
    let mut s = RSession::with_in_memory_io(Vec::new());
    verify_mclapply_mcmapply_and_cmrg_reproducibility(&mut s)?;
    verify_psock_fork_clusters_and_par_apply(&mut s)?;
    verify_parallel_worker_fault_and_validation_errors(&mut s)
}
