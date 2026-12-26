// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 6 integration test suite for connections, text/CSV/binary I/O, VFS/`Sys.*`, and `RDS` v3.

/// Connection constructors, `sink`, `capture.output`, codecs, sockets, WASM guards, and text/CSV/binary I/O.
///
mod connections_sinks_csv;
/// Argument-validation, coercion, broken-socket, and callback `?` error-propagation tests across Phase 6.
///
mod io_error_branches;
/// Virtual filesystem, `Sys.*`, subprocesses, `RDS` v3 / `RData` serialization, and positive edge branches.
///
mod sys_vfs_rds;

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::fast_plan::BaseGuardEpoch;
use rook_eval::value::{ClosureVal, CompactSeqMode, EvalOutput, FormalSpec, RAttrs, RVal};
use rook_eval::vm::{EnvGenId, Vm};
use rook_rt::{
    CompactSeqDesc, CompressionKind, HostIoBundle, InMemoryHostAdapter, ProcessSpawnResult,
    RdsAttrs, RdsEnvDef, RdsEnvRef, RdsFormatVersion, RdsValue, RdsWireFormat, VfsPort,
    encode_rdata, zip_build_single_entry,
};
use std::rc::Rc;

/// Evaluates `src` in a deterministic in-memory `RSession` and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R source snippet.
///
/// # Returns
/// Pair `(EvalOutput, captured_stdout)`.
///
/// # Errors
/// Propagates lexical, parse, or runtime errors.
pub(super) fn run_mem_r(src: &str) -> RookResult<(EvalOutput, String)> {
    let mut session = RSession::with_in_memory_io(Vec::new());
    let out = session.eval_source(FileId::MIN, src)?;
    let stdout = session.take_stdout();
    Ok((out, stdout))
}

/// Evaluates `src` in `session` expecting a named `list` of `TRUE` logical assertions.
///
/// # Arguments
/// * `session` - Mutable `RSession`.
/// * `src` - UTF-8 R snippet returning a named `list` of boolean assertions.
///
/// # Returns
/// Captured stdout string.
///
/// # Errors
/// Names the first failing check if any list element is not `TRUE`.
pub(super) fn assert_session_checks(session: &mut RSession, src: &str) -> RookResult<String> {
    let out = session.eval_source(FileId::MIN, src)?;
    let stdout = session.take_stdout();
    let RVal::List(lb) = &out.value else {
        return Err(RookError::ToolQualityGate {
            tool: "phase6_io_rds_tests",
            message: format!("expected RVal::List, got {:?}", out.value),
        });
    };
    let names = lb.attrs.names.clone().unwrap_or_default();
    for (idx, elem) in lb.elems.iter().enumerate() {
        if *elem != RVal::scalar_bool(true) {
            let nm = names
                .get(idx)
                .and_then(Option::as_deref)
                .unwrap_or("<unnamed>");
            return Err(RookError::ToolQualityGate {
                tool: "phase6_io_rds_tests",
                message: format!("check '{nm}' (#{idx}) failed: got {elem:?}"),
            });
        }
    }
    Ok(stdout)
}

/// Asserts that evaluating `src` in `session` returns an error containing `expected_substr`.
///
/// # Arguments
/// * `session` - Seeded `RSession`.
/// * `src` - R snippet expected to fail.
/// * `expected_substr` - Required error message substring (`""` accepts any error).
///
/// # Returns
/// `Ok(())` when the expected error is observed.
///
/// # Errors
/// Returns a quality-gate error if `src` succeeds or misses `expected_substr`.
fn expect_session_err(session: &mut RSession, src: &str, expected_substr: &str) -> RookResult<()> {
    match session.eval_source(FileId::MIN, src) {
        Ok(v) => Err(RookError::ToolQualityGate {
            tool: "phase6_io_rds_tests",
            message: format!(
                "expected error '{expected_substr}' for `{src}`, got {:?}",
                v.value
            ),
        }),
        Err(e) => {
            let msg = e.to_string();
            ensure(
                msg.contains(expected_substr),
                &format!("expected '{expected_substr}' in '{msg}' for `{src}`"),
            )
        }
    }
}

/// Asserts that every snippet in `snippets` fails when evaluated in `session`.
///
/// # Arguments
/// * `session` - Seeded `RSession`.
/// * `snippets` - Slice of R snippets expected to fail.
///
/// # Returns
/// `Ok(())` when every snippet fails.
///
/// # Errors
/// Returns an error if any snippet unexpectedly succeeds.
pub(super) fn expect_session_any_errs(session: &mut RSession, snippets: &[&str]) -> RookResult<()> {
    for &src in snippets {
        expect_session_err(session, src, "")?;
    }
    Ok(())
}

/// Asserts that every `(src, expected_substr)` pair fails when evaluated in `session`.
///
/// # Arguments
/// * `session` - Seeded `RSession`.
/// * `cases` - Slice of `(r_snippet, expected_error_substring)` pairs.
///
/// # Returns
/// `Ok(())` when every snippet fails as expected.
///
/// # Errors
/// Propagates the first mismatched case.
pub(super) fn expect_session_errs(
    session: &mut RSession,
    cases: &[(&str, &str)],
) -> RookResult<()> {
    for &(src, substr) in cases {
        expect_session_err(session, src, substr)?;
    }
    Ok(())
}

/// Builds the virtualized `HostIoBundle` pre-populated with Phase 6 edge-case VFS and process fixtures.
///
/// # Returns
/// Configured `HostIoBundle`.
///
/// # Errors
/// Propagates VFS fixture write errors.
fn build_phase6_edge_host_bundle() -> RookResult<HostIoBundle> {
    let mut mem = InMemoryHostAdapter::new(false);
    let zip_bytes = zip_build_single_entry("inner/hello.txt", b"zip-open\n", false);
    mem.vfs
        .write_file("/workspace/archive.zip", &zip_bytes, false)?;
    mem.vfs
        .write_file("/workspace/corrupt.gz", &[0x1f, 0x8b, 0x08, 0xFF], false)?;
    mem.vfs.write_file("/workspace/ro.txt", b"ro", false)?;
    let _ = mem.vfs.chmod("/workspace/ro.txt", 0o444, false);
    let hook_env_rdata = encode_rdata(
        &[("x".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(0)))],
        vec![RdsEnvDef {
            locked: false,
            parent: RdsEnvRef::PersistentHook {
                hook_id: 0,
                key: "K".to_owned(),
            },
            bindings: Vec::new(),
            attrs: RdsAttrs::default(),
        }],
        RdsWireFormat::Xdr,
        RdsFormatVersion::V3,
        CompressionKind::None,
    );
    let hook_root_rdata = encode_rdata(
        &[(
            "x".to_owned(),
            RdsValue::Env(RdsEnvRef::PersistentHook {
                hook_id: 0,
                key: "K".to_owned(),
            }),
        )],
        Vec::new(),
        RdsWireFormat::Xdr,
        RdsFormatVersion::V3,
        CompressionKind::None,
    );
    mem.vfs
        .write_file("/workspace/hook_env.RData", &hook_env_rdata, false)?;
    mem.vfs
        .write_file("/workspace/hook_root.RData", &hook_root_rdata, false)?;
    mem.process.handlers.insert(
        "fail_cmd".to_owned(),
        ProcessSpawnResult {
            exit_code: 2,
            stdout: b"f_out\n".to_vec(),
            stderr: b"f_err\n".to_vec(),
        },
    );
    mem.process.handlers.insert(
        "empty_cmd".to_owned(),
        ProcessSpawnResult {
            exit_code: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        },
    );
    Ok(HostIoBundle {
        vfs: Box::new(mem.vfs),
        env: Box::new(mem.env),
        clock: Box::new(mem.clock),
        sockets: Box::new(mem.sockets),
        process: Box::new(mem.process),
    })
}

/// Constructs an `RSession` seeded with `astro`, `astro_dbl`, `fn_env_formal`, `fn_env_body`, and VFS fixtures.
///
/// # Returns
/// Seeded `RSession` ready for Phase 6 positive edge and negative error tests.
///
/// # Errors
/// Propagates VFS or `CompactSeqDesc` construction errors.
pub(super) fn build_phase6_edge_session() -> RookResult<RSession> {
    let mut sess = RSession::with_host_io(Vec::new(), build_phase6_edge_host_bundle()?);
    let astro = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let astro_dbl = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    sess.vm.set_var(Vm::GLOBAL_ENV, "astro".to_owned(), astro);
    sess.vm
        .set_var(Vm::GLOBAL_ENV, "astro_dbl".to_owned(), astro_dbl);
    let hook_cl_eid = sess.vm.alloc_env(Some(Vm::EMPTY_ENV));
    let fn_env_formal = RVal::Closure(Rc::new(ClosureVal::new_with_upvalues(
        900_001,
        vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: Some(RVal::Env(hook_cl_eid)),
            is_dots: false,
        }],
        RVal::Null,
        EnvGenId::new(Vm::GLOBAL_ENV, 0),
        BaseGuardEpoch::INITIAL,
        &[],
    )));
    let fn_env_body = RVal::Closure(Rc::new(ClosureVal::new_with_upvalues(
        900_002,
        Vec::new(),
        RVal::Env(hook_cl_eid),
        EnvGenId::new(Vm::GLOBAL_ENV, 0),
        BaseGuardEpoch::INITIAL,
        &[],
    )));
    sess.vm.set_var(
        Vm::GLOBAL_ENV,
        "hook_env_for_cl".to_owned(),
        RVal::Env(hook_cl_eid),
    );
    sess.vm
        .set_var(Vm::GLOBAL_ENV, "fn_env_formal".to_owned(), fn_env_formal);
    sess.vm
        .set_var(Vm::GLOBAL_ENV, "fn_env_body".to_owned(), fn_env_body);
    let _ = sess.vm.signal_condition(RVal::Null, false, Vm::GLOBAL_ENV);
    Ok(sess)
}
