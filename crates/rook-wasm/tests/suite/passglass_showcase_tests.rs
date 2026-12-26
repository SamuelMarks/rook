// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed `passglass_*` showcase compile, run, and step-debugger C-ABI tests.

use rook_codegen::OptLevel;
use rook_core::RLanguageVersion;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::debugger::TracebackFrame;
use rook_wasm::{
    MAX_WASM_SINGLE_BUF_BYTES, PassglassCompileResponse, PassglassDebugStateResponse,
    PassglassErrorResponse, PassglassRunResponse, ROOK_WASM_ABI_VERSION, ShowcaseDebugCommand,
    WasmDebugSession, WasmDebugSessionId, WasmStatusCode, passglass_abi_version, passglass_alloc,
    passglass_compile_json, passglass_debug_json, passglass_free, passglass_result_len,
    passglass_result_ptr, passglass_run_json, rook_wasm_buf_alloc, rook_wasm_buf_free,
    rook_wasm_set_max_arena_slots, traceback_frame_to_json,
};
use serde::de::DeserializeOwned;
use std::collections::BTreeSet;

/// Calls a `passglass_*_json` export using `passglass_alloc`/`passglass_free` and decodes response type `T`.
///
/// # Arguments
/// * `call_fn` - Unsafe `extern "C"` showcase entrypoint.
/// * `req` - UTF-8 JSON request text.
///
/// # Returns
/// Pair `(status_code, decoded_response)`.
///
/// # Errors
/// Returns [`RookError`] if `passglass_alloc` fails or response JSON fails to deserialize into `T`.
fn invoke_passglass_typed<T: DeserializeOwned>(
    call_fn: unsafe extern "C" fn(*const u8, u32) -> u32,
    req: &str,
) -> RookResult<(u32, T)> {
    let bytes = req.as_bytes();
    let len = u32::try_from(bytes.len()).unwrap_or(0);
    let ptr = passglass_alloc(len);
    ensure(!ptr.is_null(), "passglass_alloc succeeded")?;
    if !bytes.is_empty() {
        // SAFETY: `passglass_alloc(len)` returned at least `bytes.len()` writable bytes at `ptr`.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
    }
    // SAFETY: `[ptr..ptr + len]` is initialized and readable.
    let status = unsafe { call_fn(ptr, len) };
    passglass_free(ptr, len);

    let out_ptr = passglass_result_ptr();
    let out_len = usize::try_from(passglass_result_len()).unwrap_or(0);
    ensure(
        !out_ptr.is_null() && out_len > 0,
        "passglass_result non-empty",
    )?;
    // SAFETY: `[out_ptr..out_ptr + out_len]` is owned by `passglass_result_buf`.
    let out_slice = unsafe { core::slice::from_raw_parts(out_ptr, out_len) };
    let val: T = serde_json::from_slice(out_slice).map_err(|e| RookError::Codegen {
        message: format!("invalid passglass JSON response: {e}"),
    })?;
    Ok((status, val))
}

/// Verifies `WasmStatusCode::code`, `ShowcaseDebugCommand::parse_token`, `traceback_frame_to_json`, and C-ABI pointer guards.
#[test]
fn passglass_status_tokens_tracebacks_and_c_abi_guards_cover_all_branches() -> RookResult<()> {
    ensure(
        WasmStatusCode::Ok.code() == 0
            && WasmStatusCode::InvalidHandle.code() == 1
            && WasmStatusCode::SyntaxOrSemaError.code() == 2
            && WasmStatusCode::RuntimeError.code() == 3
            && WasmStatusCode::CodegenError.code() == 4
            && WasmStatusCode::MemoryLimitExceeded.code() == 5
            && WasmStatusCode::InvalidUtf8.code() == 6
            && WasmStatusCode::BundleCorrupt.code() == 7
            && WasmDebugSessionId(core::num::NonZeroU32::MIN).0.get() == 1,
        "WasmStatusCode::code & WasmDebugSessionId",
    )?;

    for (tok, expected) in [
        ("Start", ShowcaseDebugCommand::Start),
        ("continue", ShowcaseDebugCommand::Continue),
        ("cont", ShowcaseDebugCommand::Continue),
        ("StepInto", ShowcaseDebugCommand::StepInto),
        ("step_into", ShowcaseDebugCommand::StepInto),
        ("StepOver", ShowcaseDebugCommand::StepOver),
        ("step_over", ShowcaseDebugCommand::StepOver),
        ("StepOut", ShowcaseDebugCommand::StepOut),
        ("step_out", ShowcaseDebugCommand::StepOut),
        ("StepBack", ShowcaseDebugCommand::StepBack),
        ("step_back", ShowcaseDebugCommand::StepBack),
        ("SyncBreakpoints", ShowcaseDebugCommand::SyncBreakpoints),
        ("sync_breakpoints", ShowcaseDebugCommand::SyncBreakpoints),
        ("Dispose", ShowcaseDebugCommand::Dispose),
        ("stop", ShowcaseDebugCommand::Dispose),
    ] {
        ensure(ShowcaseDebugCommand::parse_token(tok)? == expected, tok)?;
    }
    ensure(
        ShowcaseDebugCommand::parse_token("unknown_action").is_err(),
        "unknown ShowcaseDebugCommand rejected",
    )?;

    let tf_valid = traceback_frame_to_json(&TracebackFrame {
        call_lines: vec!["inc(1L)".to_owned()],
        srcref_loc: Some("demo.R#12".to_owned()),
    });
    let tf_nonnum = traceback_frame_to_json(&TracebackFrame {
        call_lines: vec!["inc(1L)".to_owned()],
        srcref_loc: Some("demo.R#nan".to_owned()),
    });
    let tf_nohash = traceback_frame_to_json(&TracebackFrame {
        call_lines: vec!["inc(1L)".to_owned()],
        srcref_loc: Some("raw_loc".to_owned()),
    });
    let tf_none = traceback_frame_to_json(&TracebackFrame {
        call_lines: vec!["inc(1L)".to_owned()],
        srcref_loc: None,
    });
    ensure(
        tf_valid.srcref.as_deref() == Some("demo.R:12")
            && tf_valid.line == Some(12)
            && tf_nonnum.line.is_none()
            && tf_nohash.srcref.as_deref() == Some("raw_loc")
            && tf_none.srcref.is_none(),
        "traceback_frame_to_json covers all srcref shapes",
    )?;

    verify_passglass_c_abi_pointer_and_oom_guards()
}

/// Exercises `passglass_alloc`/`passglass_free`, null/oversized/bad-UTF8 inputs, and arena-cap OOM paths.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_passglass_c_abi_pointer_and_oom_guards() -> RookResult<()> {
    let init_ok = std::thread::spawn(|| {
        passglass_abi_version() == ROOK_WASM_ABI_VERSION
            && passglass_result_ptr().is_null()
            && passglass_result_len() == 0
    })
    .join()
    .unwrap_or(false);
    ensure(
        init_ok && passglass_alloc(MAX_WASM_SINGLE_BUF_BYTES.saturating_add(1)).is_null(),
        "fresh thread result_ptr null & oversized alloc null",
    )?;
    passglass_free(core::ptr::null_mut(), 0);
    let p_tmp = passglass_alloc(16);
    ensure(!p_tmp.is_null(), "16-byte passglass_alloc")?;
    passglass_free(p_tmp, 16);
    passglass_free(p_tmp, 16);

    // SAFETY: Null/oversized/empty/invalid-UTF-8 inputs tested explicitly.
    unsafe {
        let bad_utf8 = [0xFF_u8, 0xFE_u8];
        ensure(
            passglass_compile_json(core::ptr::null(), 5) == WasmStatusCode::InvalidHandle.code()
                && passglass_compile_json(
                    b"{}".as_ptr(),
                    MAX_WASM_SINGLE_BUF_BYTES.saturating_add(1),
                ) == WasmStatusCode::InvalidHandle.code()
                && passglass_compile_json(core::ptr::null(), 0)
                    == WasmStatusCode::SyntaxOrSemaError.code()
                && passglass_compile_json(bad_utf8.as_ptr(), 2)
                    == WasmStatusCode::InvalidUtf8.code(),
            "null, oversized, zero-len, and invalid-UTF-8 passglass_compile_json inputs",
        )?;
    }

    let cap_thread_ok = std::thread::spawn(|| {
        rook_wasm_set_max_arena_slots(1);
        let held = rook_wasm_buf_alloc(8, 1);
        let alloc_null = passglass_alloc(8).is_null();
        // SAFETY: `b"{}"` is a valid 2-byte slice.
        let compile_oom = unsafe { passglass_compile_json(b"{}".as_ptr(), 2) }
            == WasmStatusCode::MemoryLimitExceeded.code();
        let _ = rook_wasm_buf_free(held);
        rook_wasm_set_max_arena_slots(0);
        alloc_null && compile_oom
    })
    .join()
    .unwrap_or(false);
    ensure(
        cap_thread_ok,
        "arena cap triggers null alloc and MemoryLimitExceeded",
    )
}

/// Verifies `passglass_compile_json` and `passglass_run_json` across all valid/invalid schemas, R 4.0..4.6, O0..O3, and fuel bounds.
#[test]
fn passglass_compile_and_run_json_cover_all_branches() -> RookResult<()> {
    for bad_compile_req in [
        "{malformed",
        "[1, 2, 3]",
        "{}",
        r#"{"source": 42}"#,
        r#"{"source": "1+1", "std": "r3.6"}"#,
        r#"{"source": "1+1", "std": true}"#,
        r#"{"source": "1+1", "optLevel": 9}"#,
        r#"{"source": "1+1", "optLevel": "O9"}"#,
        r#"{"source": "1+1", "optLevel": false}"#,
        r#"{"source": "1:length(x)", "std": "r4.6", "strictR46": true}"#,
        r#"{"source": "1 |> identity()", "langVersion": "r4.0"}"#,
    ] {
        let (st, body): (u32, PassglassErrorResponse) =
            invoke_passglass_typed(passglass_compile_json, bad_compile_req)?;
        ensure(st != WasmStatusCode::Ok.code() && !body.ok, bad_compile_req)?;
    }

    for opt_json in [
        "null", "0", "1", "2", "3", r#""O0""#, r#""O1""#, r#""O2""#, r#""O3""#,
    ] {
        let req = format!(
            r#"{{"source":"x <- c(1, 2, 3)\nfor (i in 1:length(x)) x[i] <- x[i] * 2\nx","filename":"kern.R","std":null,"optLevel":{opt_json},"strictR46":false}}"#
        );
        let (st, body): (u32, PassglassCompileResponse) =
            invoke_passglass_typed(passglass_compile_json, &req)?;
        ensure(
            st == WasmStatusCode::Ok.code()
                && body.ok
                && body.mlir.contains("loc(\"kern.R\":")
                && body.llvm_ir.contains("!dbg")
                && body.wat.contains("(module")
                && body.wasm_size_bytes > 8
                && !body.x86_64_asm.is_empty()
                && !body.aarch64_asm.is_empty()
                && !body.lints.is_empty()
                && !body.line_correlations.is_empty(),
            &req,
        )?;
    }

    for bad_run_req in [
        "{}",
        r#"{"source": "1+1", "std": "bad"}"#,
        r#"{"source": "x <- (1 +"}"#,
        r#"{"source": "boom <- function(z) stop('run_boom')\nboom(1L)", "filename": "boom.R"}"#,
    ] {
        let (st, body): (u32, PassglassErrorResponse) =
            invoke_passglass_typed(passglass_run_json, bad_run_req)?;
        ensure(st != WasmStatusCode::Ok.code() && !body.ok, bad_run_req)?;
    }
    let (run_st, run_ok): (u32, PassglassRunResponse) = invoke_passglass_typed(
        passglass_run_json,
        r#"{"source":"vals <- c(2, 4, 6)\ncat('sum=', sum(vals), '\n', sep='')\ndata.frame(v = vals)","std":"r4.6"}"#,
    )?;
    ensure(
        run_st == WasmStatusCode::Ok.code()
            && !run_ok.fuel_exhausted
            && run_ok.stdout.contains("sum=12")
            && !run_ok.global_bindings.is_empty(),
        "passglass_run_json executes RSession and summarizes .GlobalEnv",
    )?;
    let (fuel_st, fuel_body): (u32, PassglassRunResponse) = invoke_passglass_typed(
        passglass_run_json,
        r#"{"source":"k <- 0L\nwhile (TRUE) k <- k + 1L","fuel":4}"#,
    )?;
    ensure(
        fuel_st == WasmStatusCode::Ok.code() && fuel_body.fuel_exhausted,
        "passglass_run_json halts runaway loop on fuel exhaustion",
    )
}

/// Verifies `passglass_debug_json` error cases, empty scripts, fuel exhaustion, and runtime tracebacks.
#[test]
fn passglass_debug_errors_empty_script_and_fuel_faults_cover_all_branches() -> RookResult<()> {
    let (mut direct_dbg, _) = WasmDebugSession::start_new(
        "direct.R".to_owned(),
        "x <- 1L",
        RLanguageVersion::R4_6,
        OptLevel::O1,
        BTreeSet::new(),
        100,
    )?;
    ensure(
        direct_dbg
            .apply_step_command(ShowcaseDebugCommand::Start, None, 100)?
            .is_empty(),
        "apply_step_command(Start) no-op arm",
    )?;

    for bad_dbg_req in [
        "{bad",
        "{}",
        r#"{"command": "bogus"}"#,
        r#"{"command": "Start"}"#,
        r#"{"command": "Start", "source": "1+1", "std": "bad"}"#,
        r#"{"command": "Start", "source": "1+1", "optLevel": 99}"#,
        r#"{"command": "Start", "source": "x <- ("}"#,
        r#"{"command": "Dispose"}"#,
        r#"{"command": "Dispose", "sessionId": 999999}"#,
        r#"{"command": "StepOver"}"#,
        r#"{"command": "StepOver", "sessionId": 999999}"#,
    ] {
        let (st, _): (u32, PassglassErrorResponse) =
            invoke_passglass_typed(passglass_debug_json, bad_dbg_req)?;
        ensure(st != WasmStatusCode::Ok.code(), bad_dbg_req)?;
    }

    let (emp_st, emp_body): (u32, PassglassDebugStateResponse) =
        invoke_passglass_typed(passglass_debug_json, r#"{"command":"Start","source":""}"#)?;
    let emp_sid = emp_body.session_id;
    ensure(
        emp_st == WasmStatusCode::Ok.code() && emp_body.state == "completed",
        "empty script completes on Start",
    )?;
    let _: (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepBack","sessionId":{emp_sid}}}"#),
    )?;
    let _: (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{emp_sid}}}"#),
    )?;
    let (disp_st, _): (u32, rook_wasm::PassglassDebugDisposeResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Dispose","sessionId":{emp_sid}}}"#),
    )?;
    ensure(
        disp_st == WasmStatusCode::Ok.code(),
        "Dispose empty session",
    )?;

    let (_, b_loop_start): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        r#"{"command":"Start","source":"while (TRUE) 1L"}"#,
    )?;
    let loop_sid = b_loop_start.session_id;
    let (_, b_loop_fuel): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{loop_sid},"fuel":3}}"#),
    )?;
    ensure(
        b_loop_fuel.state == "fuel_exhausted",
        "debug session reports fuel_exhausted on runaway loop",
    )?;
    let _: (u32, rook_wasm::PassglassDebugDisposeResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Dispose","sessionId":{loop_sid}}}"#),
    )?;

    let (_, b_err_start): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        r#"{"command":"Start","source":"fail_fn <- function() stop('dbg_boom')\nfail_fn()"}"#,
    )?;
    let err_sid = b_err_start.session_id;
    let (err_step_st, err_step_body): (u32, PassglassErrorResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{err_sid}}}"#),
    )?;
    ensure(
        err_step_st == WasmStatusCode::RuntimeError.code() && !err_step_body.traceback.is_empty(),
        "debug session captures runtime error traceback",
    )?;
    let _: (u32, rook_wasm::PassglassDebugDisposeResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Dispose","sessionId":{err_sid}}}"#),
    )?;
    Ok(())
}

/// Verifies full `passglass_debug_json` multi-statement stepping (`StepInto`, `StepOver`, `StepOut`, `StepBack`, `SyncBreakpoints`).
#[test]
fn passglass_debug_step_into_over_out_back_and_breakpoints_succeed() -> RookResult<()> {
    let dbg_script = [
        "inc <- function(v) {",
        "  w <- v + 1L",
        "  w * 2L",
        "}",
        "fmt.box <- function(x) paste0('box:', unclass(x))",
        "fmt <- function(x) UseMethod('fmt')",
        "acc <- 0L",
        "for (k in 1:3) {",
        "  acc <- acc + inc(k)",
        "}",
        "msg <- fmt(structure(acc, class = 'box'))",
        "cat(msg, '\\n', sep = '')",
        "df <- data.frame(k = 1:2, v = c(acc, acc + 1L))",
    ]
    .join("\n");
    let start_payload = rook_wasm::PassglassDebugRequest {
        command: "Start".to_owned(),
        source: Some(dbg_script),
        filename: Some("step.R".to_owned()),
        std: None,
        lang_version: None,
        opt_level: None,
        session_id: None,
        breakpoints: Some(vec![
            rook_wasm::PassglassBreakpointEntry::Line(0),
            rook_wasm::PassglassBreakpointEntry::Line(5_000_000_000),
            rook_wasm::PassglassBreakpointEntry::IgnoredText("ignore".to_owned()),
            rook_wasm::PassglassBreakpointEntry::Line(9),
        ]),
        fuel: None,
    };
    let start_req = serde_json::to_string(&start_payload).map_err(|e| RookError::Codegen {
        message: format!("serialize PassglassDebugRequest: {e}"),
    })?;
    let (st0, b0): (u32, PassglassDebugStateResponse) =
        invoke_passglass_typed(passglass_debug_json, &start_req)?;
    let sid = b0.session_id;
    ensure(
        st0 == WasmStatusCode::Ok.code()
            && b0.state == "paused"
            && b0.step_ordinal == 0
            && !b0.flags.can_step_back,
        "Start paused at ordinal 0",
    )?;

    let (_, b_back0): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepBack","sessionId":{sid}}}"#),
    )?;
    let (_, b_sync): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"SyncBreakpoints","sessionId":{sid},"breakpoints":[9,12]}}"#),
    )?;
    let (_, b_bp9): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{sid}}}"#),
    )?;
    let (_, b_in_inc): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepInto","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_back0.step_ordinal == 0
            && b_sync.breakpoints.len() == 2
            && b_bp9.source_line == Some(9)
            && b_in_inc.source_line == Some(2)
            && !b_in_inc.frame_bindings.is_empty()
            && !b_in_inc.call_stack.is_empty(),
        "StepBack 0, SyncBreakpoints, Continue bp 9, and StepInto inc(k)",
    )?;

    let _: (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepOut","sessionId":{sid},"breakpoints":[12]}}"#),
    )?;
    let (_, b_after_loop): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepOut","sessionId":{sid}}}"#),
    )?;
    let _: (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepInto","sessionId":{sid}}}"#),
    )?;
    let (_, b_s3): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepInto","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_after_loop.source_line == Some(11) && b_s3.source_line == Some(5),
        "StepOut loop & StepInto S3 method fmt.box",
    )?;

    verify_debug_stdout_delta_and_checkpoint_rewind(sid)
}

/// Completes the `sid` stepping session through `stdoutDelta` verification and multi-checkpoint `StepBack` replay.
///
/// # Arguments
/// * `sid` - Active debug session handle (disposed before returning).
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_debug_stdout_delta_and_checkpoint_rewind(sid: u32) -> RookResult<()> {
    let (_, b_bp12): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{sid}}}"#),
    )?;
    let (_, b_after_cat): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepOver","sessionId":{sid}}}"#),
    )?;
    let (_, b_done): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_bp12.source_line == Some(12)
            && b_after_cat.stdout_delta == "box:18\n"
            && b_done.state == "completed"
            && b_done.stdout_delta.is_empty()
            && b_done.stdout_total == "box:18\n",
        "Continue bp 12, StepOver stdoutDelta, and completion",
    )?;

    let (_, b_rewind1): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"StepBack","sessionId":{sid},"breakpoints":[]}}"#),
    )?;
    ensure(
        b_rewind1.state == "paused" && b_rewind1.source_line == Some(13),
        "StepBack from completed rewound to line 13",
    )?;
    for _ in 0..5 {
        let _: (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
            passglass_debug_json,
            &format!(r#"{{"command":"StepBack","sessionId":{sid}}}"#),
        )?;
    }
    let (_, b_recont): (u32, PassglassDebugStateResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Continue","sessionId":{sid}}}"#),
    )?;
    ensure(
        b_recont.state == "completed",
        "Continue after multi-checkpoint StepBack completed deterministically",
    )?;
    let _: (u32, rook_wasm::PassglassDebugDisposeResponse) = invoke_passglass_typed(
        passglass_debug_json,
        &format!(r#"{{"command":"Dispose","sessionId":{sid}}}"#),
    )?;
    Ok(())
}
