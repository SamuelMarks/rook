// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and branch-coverage tests for `InMemoryHostAdapter` and generational `ConnectionTable`.

use core::num::NonZeroU32;
use rook_core::ConnectionId;
use rook_error::{RookError, RookResult, ensure};
use rook_rt_io::{
    CompressionKind, ConnDirection, ConnOpenMode, ConnWriteDisposition, ConnectionBackend,
    ConnectionSubclass, ConnectionTable, EnvVarPort, HostIoBundle, HostServerId,
    InMemoryClockAdapter, InMemoryEnvAdapter, InMemoryHostAdapter, InMemoryVfsAdapter, IoClockPort,
    ProcessSpawnPort, ProcessSpawnResult, SeekOrigin, SocketPort, VfsPort,
    build_shell_command_request, build_shell_command_request_for_os, expand_and_resolve_path,
    normalize_lexical_path, resolve_home_dir_with_fallback, validate_sleep_duration,
};
use std::path::{Path, PathBuf};

/// Tests path normalizers, sleep duration validation, and OS shell command builders.
#[test]
fn path_normalization_sleep_and_shell_helpers_cover_branches() -> RookResult<()> {
    ensure(
        resolve_home_dir_with_fallback(
            Some(PathBuf::from("/h1")),
            Some(PathBuf::from("/h2")),
            Path::new("/fb"),
        ) == Path::new("/h1")
            && resolve_home_dir_with_fallback(None, Some(PathBuf::from("/h2")), Path::new("/fb"))
                == Path::new("/h2")
            && resolve_home_dir_with_fallback(None, None, Path::new("/fb")) == Path::new("/fb"),
        "resolve_home_dir_with_fallback mismatch",
    )?;
    ensure(
        normalize_lexical_path("/a/./b/../c/") == "/a/c"
            && normalize_lexical_path("/") == "/"
            && normalize_lexical_path("") == "."
            && normalize_lexical_path("../up") == "up"
            && normalize_lexical_path("a/..") == "."
            && normalize_lexical_path("C:\\Users\\rook\\..\\data") == "C:/Users/data"
            && normalize_lexical_path("C:\\") == "C:/",
        "normalize_lexical_path mismatch",
    )?;
    ensure(
        expand_and_resolve_path("~", "/work", "/home/u") == "/home/u"
            && expand_and_resolve_path("~/f.R", "/work", "/home/u") == "/home/u/f.R"
            && expand_and_resolve_path("~\\f.R", "/work", "/home/u") == "/home/u/f.R"
            && expand_and_resolve_path("rel.R", "/work", "/home/u") == "/work/rel.R"
            && expand_and_resolve_path("\\win_abs.R", "/work", "/home/u") == "/win_abs.R"
            && expand_and_resolve_path("C:/abs.R", "/work", "/home/u") == "C:/abs.R",
        "expand_and_resolve_path mismatch",
    )?;
    ensure(
        validate_sleep_duration(0.0).is_ok()
            && validate_sleep_duration(-1.0).is_err()
            && validate_sleep_duration(f64::NAN).is_err()
            && validate_sleep_duration(f64::INFINITY).is_err(),
        "validate_sleep_duration mismatch",
    )?;
    let expected_host_shell = if std::env::consts::OS.eq_ignore_ascii_case("windows") {
        "cmd"
    } else {
        "sh"
    };
    let sh_empty = build_shell_command_request("   ", "/w", None);
    let sh_empty_unix = build_shell_command_request_for_os("   ", "/w", None, "linux");
    let sh_empty_win = build_shell_command_request_for_os("   ", "/w", None, "windows");
    let sh_simple = build_shell_command_request("echo hi there", "/w", None);
    let sh_unix = build_shell_command_request_for_os("echo a | cat", "/w", None, "linux");
    let sh_win = build_shell_command_request_for_os("echo a | cat", "/w", None, "windows");
    ensure(
        sh_empty.command == expected_host_shell
            && sh_empty
                == build_shell_command_request_for_os("   ", "/w", None, std::env::consts::OS)
            && sh_empty_unix.command == "sh"
            && sh_empty_unix.args == vec!["-c".to_owned(), "   ".to_owned()]
            && sh_empty_win.command == "cmd"
            && sh_empty_win.args == vec!["/C".to_owned(), "   ".to_owned()]
            && sh_simple.command == "echo"
            && sh_simple.args == vec!["hi".to_owned(), "there".to_owned()]
            && sh_unix.command == "sh"
            && sh_win.command == "cmd",
        "build_shell_command_request_for_os mismatch",
    )?;
    Ok(())
}

/// Tests `HostIoBundle::for_target` selection and freestanding `WASM` `E0908` network/process guards.
#[test]
fn host_io_bundle_target_selection_and_wasm_e0908_guards_cover_branches() -> RookResult<()> {
    let sh_simple = build_shell_command_request("echo hi", "/w", None);
    let mut wasm_host = HostIoBundle::for_target("wasm32", "unknown");
    ensure(
        wasm_host.env.sys_info().sysname == "WASM"
            && HostIoBundle::for_target("wasm32", "wasi")
                .env
                .sys_info()
                .sysname
                != "WASM"
            && HostIoBundle::for_target("wasm64", "unknown")
                .env
                .sys_info()
                .sysname
                == "WASM"
            && HostIoBundle::for_target("x86_64", "linux")
                .env
                .sys_info()
                .sysname
                != "WASM",
        "HostIoBundle::for_target mismatch",
    )?;
    wasm_host
        .vfs
        .write_file("/workspace/local.txt", b"ok", false)?;
    ensure(
        wasm_host
            .sockets
            .fetch_url("file:///workspace/local.txt", wasm_host.vfs.as_ref())?
            == b"ok"
            && matches!(
                wasm_host
                    .sockets
                    .fetch_url("https://example.com", wasm_host.vfs.as_ref()),
                Err(RookError::WasmUnsupportedOperation { .. })
            )
            && matches!(
                wasm_host.sockets.connect_socket("127.0.0.1", 80),
                Err(RookError::WasmUnsupportedOperation { .. })
            )
            && matches!(
                wasm_host.sockets.bind_server(0),
                Err(RookError::WasmUnsupportedOperation { .. })
            )
            && matches!(
                wasm_host
                    .sockets
                    .accept_socket(HostServerId(NonZeroU32::MIN)),
                Err(RookError::WasmUnsupportedOperation { .. })
            )
            && matches!(
                wasm_host.process.spawn_process(&sh_simple),
                Err(RookError::WasmUnsupportedOperation { .. })
            ),
        "WASM E0908 guards did not fire",
    )?;
    Ok(())
}

/// Tests `InMemoryVfsAdapter` file/directory CRUD, permissions, `umask`, copy/rename, and `tempfile`.
#[test]
fn in_memory_vfs_read_write_chmod_dir_copy_rename_and_temp_cover_branches() -> RookResult<()> {
    let _ = InMemoryVfsAdapter::default();
    let _ = InMemoryEnvAdapter::default();
    let _ = InMemoryClockAdapter::default();
    let _ = InMemoryHostAdapter::default();
    let mut mem = InMemoryHostAdapter::new(false);
    ensure(
        mem.vfs.getcwd() == "/workspace"
            && mem.vfs.home_dir() == "/home/rook"
            && mem.vfs.setwd("/missing").is_err(),
        "cwd/home/setwd",
    )?;
    mem.vfs.write_file("a.txt", b"hello", false)?;
    mem.vfs.write_file("a.txt", b"!", true)?;
    ensure(
        mem.vfs.read_file("a.txt")? == b"hello!"
            && mem.vfs.setwd("a.txt").is_err()
            && mem.vfs.read_file("/workspace").is_err()
            && mem.vfs.read_file("nope.txt").is_err()
            && mem.vfs.write_file("/workspace", b"x", false).is_err()
            && mem.vfs.write_file("/no_parent/x.txt", b"x", false).is_err(),
        "VFS file/dir error branches",
    )?;

    let prev_umask = mem.vfs.umask(Some(0o027));
    ensure(prev_umask == 0o022 && mem.vfs.umask(None) == 0o027, "umask")?;
    let _ = mem.vfs.umask(Some(0o022));
    ensure(
        mem.vfs.chmod("a.txt", 0o444, false)
            && !mem.vfs.chmod("missing.txt", 0o644, true)
            && mem.vfs.write_file("a.txt", b"ro", false).is_err(),
        "readonly chmod must block writes",
    )?;
    let _ = mem.vfs.chmod("a.txt", 0o755, true);

    ensure(
        !mem.vfs.create_dir("/", false, 0o755)
            && !mem.vfs.create_dir("/workspace", false, 0o755)
            && !mem.vfs.create_dir("a.txt/under_file", true, 0o755)
            && !mem.vfs.create_dir("deep/nested", false, 0o755)
            && mem.vfs.create_dir("single_shallow", false, 0o755)
            && mem.vfs.create_dir("deep/nested", true, 0o755),
        "create_dir branches",
    )?;
    mem.vfs.write_file("deep/nested/f.txt", b"data", false)?;
    ensure(
        mem.vfs.copy_file("a.txt", "deep/nested", false)
            && !mem.vfs.copy_file("a.txt", "deep/nested/a.txt", false)
            && mem.vfs.copy_file("a.txt", "deep/nested/a.txt", true)
            && !mem.vfs.copy_file("a.txt", "/no_parent_dir/a.txt", true)
            && !mem.vfs.copy_file("missing", "x", true)
            && !mem.vfs.rename_path("a.txt", "/no_parent_dir/a.txt")
            && mem.vfs.rename_path("deep", "deep_renamed")
            && mem.vfs.rename_path("deep_renamed", "deep")
            && mem.vfs.rename_path("deep/nested/a.txt", "deep/moved.txt")
            && !mem.vfs.rename_path("missing", "y"),
        "copy/rename branches",
    )?;
    ensure(
        !mem.vfs.list_dir("/").is_empty()
            && !mem.vfs.list_dir("deep").is_empty()
            && mem.vfs.list_dir("a.txt").is_empty()
            && !mem.vfs.remove_path("/", true)
            && !mem.vfs.remove_path("deep", false)
            && mem.vfs.remove_path("deep", true)
            && !mem.vfs.remove_path("deep", true),
        "list_dir & remove_path branches",
    )?;
    let td = mem.vfs.temp_dir(false);
    let _ = mem.vfs.remove_path(&td, true);
    let _ = mem.vfs.temp_dir(false);
    let td2 = mem.vfs.temp_dir(true);
    let _ = mem.vfs.temp_dir(true);
    mem.vfs
        .write_file(&format!("{td2}/p00000001.rds"), b"x", false)?;
    let tp = mem.vfs.next_temp_path("p", &td2, ".rds");
    ensure(
        mem.vfs.metadata(&td2).is_some() && tp.ends_with("p00000002.rds"),
        "temp_dir recreate & collision",
    )?;
    Ok(())
}

/// Tests `InMemoryEnvAdapter`, `InMemoryClockAdapter`, and `InMemoryProcessAdapter`.
#[test]
fn in_memory_env_clock_and_process_adapters_cover_branches() -> RookResult<()> {
    let mut mem = InMemoryHostAdapter::new(false);
    mem.env.set_env("PATH", "/usr/bin;/bin");
    let _ = mem.vfs.create_dir("/usr/bin", true, 0o755);
    mem.vfs.write_file("/usr/bin/tool.exe", b"bin", false)?;
    ensure(
        mem.env.which("", &mem.vfs).is_none()
            && mem.env.which("/usr/bin/tool.exe", &mem.vfs).is_some()
            && mem.env.which("\\usr\\bin\\tool.exe", &mem.vfs).is_some()
            && mem.env.which("tool", &mem.vfs).is_some()
            && mem.env.which("unknown_tool", &mem.vfs).is_none(),
        "InMemoryEnvAdapter semicolon PATH branches",
    )?;
    mem.env.set_env("PATH", "/usr/bin:/bin");
    ensure(
        mem.env.which("tool.exe", &mem.vfs).is_some()
            && mem.env.get_pid() == 4242
            && mem.env.unset_env("R_HOME")
            && !mem.env.all_env().contains_key("R_HOME"),
        "InMemoryEnvAdapter colon PATH branches",
    )?;

    let t0 = mem.clock.wall_epoch_secs();
    mem.clock.sleep_secs(2.5)?;
    ensure(
        (mem.clock.wall_epoch_secs() - (t0 + 2.5)).abs() < 1e-9
            && (mem.clock.elapsed_secs() - 2.5).abs() < 1e-9,
        "InMemoryClockAdapter sleep",
    )?;

    mem.process.handlers.insert(
        "custom".to_owned(),
        ProcessSpawnResult {
            exit_code: 7,
            stdout: b"out".to_vec(),
            stderr: b"err".to_vec(),
        },
    );
    let echo_res =
        mem.process
            .spawn_process(&build_shell_command_request("echo a b", "/workspace", None))?;
    let cat_res = mem.process.spawn_process(&build_shell_command_request(
        "cat",
        "/workspace",
        Some(b"piped".to_vec()),
    ))?;
    let cust_res =
        mem.process
            .spawn_process(&build_shell_command_request("custom", "/workspace", None))?;
    ensure(
        echo_res.stdout == b"a b\n"
            && cat_res.stdout == b"piped"
            && cust_res.exit_code == 7
            && mem
                .process
                .spawn_process(&build_shell_command_request(
                    "missing_cmd",
                    "/workspace",
                    None,
                ))
                .is_err(),
        "InMemoryProcessAdapter branches",
    )?;
    Ok(())
}

/// Tests `InMemorySocketAdapter` URL fixtures, duplex loopback sockets, `socketSelect`, and close errors.
#[test]
fn in_memory_socket_adapter_duplex_transfer_and_errors_cover_branches() -> RookResult<()> {
    let mut mem = InMemoryHostAdapter::new(false);
    mem.sockets
        .insert_url_fixture("https://rook.test/hello", b"hi-http".to_vec());
    ensure(
        mem.sockets.fetch_url("https://rook.test/hello", &mem.vfs)? == b"hi-http"
            && mem
                .sockets
                .fetch_url("https://rook.test/404", &mem.vfs)
                .is_err(),
        "virtual fetch_url",
    )?;
    let (srv, port) = mem.sockets.bind_server(0)?;
    ensure(
        mem.sockets.bind_server(port).is_err()
            && mem.sockets.accept_socket(srv).is_err()
            && mem.sockets.connect_socket("localhost", 9999).is_err(),
        "virtual server errors",
    )?;
    let cli = mem.sockets.connect_socket("localhost", port)?;
    let acc = mem.sockets.accept_socket(srv)?;
    ensure(
        !mem.sockets.socket_select_ready(acc, false)?
            && mem.sockets.socket_select_ready(cli, true)?,
        "virtual select before write",
    )?;
    let _ = mem.sockets.socket_write(cli, b"ping")?;
    ensure(
        mem.sockets.socket_select_ready(acc, false)?
            && mem.sockets.socket_read(acc, 16)? == b"ping",
        "virtual socket duplex transfer",
    )?;
    mem.sockets.close_socket(cli);
    mem.sockets.close_socket(acc);
    mem.sockets.close_server(srv);
    ensure(
        mem.sockets.socket_read(cli, 4).is_err()
            && mem.sockets.socket_write(cli, b"x").is_err()
            && mem.sockets.socket_select_ready(cli, false).is_err()
            && mem.sockets.accept_socket(srv).is_err(),
        "closed virtual socket errors",
    )?;
    Ok(())
}

/// Tests `ConnOpenMode`, `SeekOrigin`, `ConnectionSubclass`, and standard streams (`0..=2`).
#[test]
fn conn_open_mode_seek_origin_and_standard_streams_cover_branches() -> RookResult<()> {
    for m_str in [
        "r", "rb", "w", "wb", "a", "ab", "r+", "r+b", "w+", "w+b", "a+", "a+b",
    ] {
        let parsed = ConnOpenMode::parse(m_str)?;
        ensure(
            parsed.canonical_str() == m_str,
            "ConnOpenMode canonical round-trip",
        )?;
    }
    let normal_wo = ConnOpenMode {
        direction: ConnDirection::WriteOnly,
        disposition: ConnWriteDisposition::Normal,
        binary: false,
    };
    let normal_wob = ConnOpenMode {
        direction: ConnDirection::WriteOnly,
        disposition: ConnWriteDisposition::Normal,
        binary: true,
    };
    ensure(
        normal_wo.canonical_str() == "w"
            && normal_wob.canonical_str() == "wb"
            && ConnOpenMode::parse("bad").is_err()
            && SeekOrigin::from_r_str("start")? == SeekOrigin::Start
            && SeekOrigin::from_r_str("current")? == SeekOrigin::Current
            && SeekOrigin::from_r_str("end")? == SeekOrigin::End
            && SeekOrigin::from_r_str("bad").is_err(),
        "ConnOpenMode & SeekOrigin variants",
    )?;
    for sub in [
        ConnectionSubclass::Terminal,
        ConnectionSubclass::File,
        ConnectionSubclass::GzFile,
        ConnectionSubclass::BzFile,
        ConnectionSubclass::XzFile,
        ConnectionSubclass::Unz,
        ConnectionSubclass::Url,
        ConnectionSubclass::Pipe,
        ConnectionSubclass::Fifo,
        ConnectionSubclass::TextConnection,
        ConnectionSubclass::RawConnection,
        ConnectionSubclass::GzCon,
        ConnectionSubclass::SockConn,
        ConnectionSubclass::ServSockConn,
    ] {
        ensure(
            !sub.as_r_class().is_empty(),
            "ConnectionSubclass::as_r_class",
        )?;
    }

    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    ensure(
        table.resolve_r_number(0)? == ConnectionTable::STDIN_ID
            && table.resolve_r_number(1)? == ConnectionTable::stdout_id()
            && table.resolve_r_number(2)? == ConnectionTable::stderr_id()
            && table.resolve_r_number(-1).is_err()
            && table.resolve_r_number(99).is_err()
            && table.close(ConnectionTable::STDIN_ID, &mut host).is_err(),
        "standard stream resolution & close protection",
    )?;
    Ok(())
}

/// Tests `ConnectionTable` read/write, `seek`, `truncate`, `pushBack`, and `list_summaries`.
#[test]
fn connection_table_rw_seek_truncate_and_pushback_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    let rw_mode = ConnOpenMode::parse("w+b")?;
    let c1 = table.alloc_closed(
        (ConnectionSubclass::File, "test.bin".to_owned(), rw_mode),
        ConnectionBackend::VfsFile {
            path: "/workspace/test.bin".to_owned(),
            compression: CompressionKind::None,
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    ensure(
        table.require_readable(c1.id()).is_err()
            && table.require_writable(c1.id()).is_err()
            && table.require_read_write(c1.id()).is_err()
            && table.flush(c1.id(), &mut host).is_err()
            && table.seek(c1.id(), None, SeekOrigin::Start).is_err()
            && table.summarize(c1.id())?.opened == "closed",
        "unopened connection guards",
    )?;
    table.open_typed(c1, rw_mode, &mut host)?;
    ensure(
        table.open_typed(c1, rw_mode, &mut host).is_err(),
        "re-opening open connection must fail with E1302",
    )?;
    let _ = table.require_read_write(c1.id())?;
    let w1 = table.require_writable(c1.id())?;
    table.write_bytes(w1, b"line1\r\nl\0ine2\ntail_EXTRA", &mut host)?;
    let _ = table.seek(c1.id(), Some(-6), SeekOrigin::End)?;
    table.truncate(c1.id())?;
    let _ = table.seek(c1.id(), Some(0), SeekOrigin::Start)?;
    let _ = table.seek(c1.id(), Some(0), SeekOrigin::Current)?;
    ensure(
        table.seek(c1.id(), Some(-5), SeekOrigin::Start).is_err(),
        "negative seek offset must fail",
    )?;
    if let Ok(rec) = table.get_allocated_mut(c1.id()) {
        rec.pushback_lines.push("pushed".to_owned());
    }
    let r1 = table.require_readable(c1.id())?;
    ensure(
        table
            .read_lines(r1, Some(0), false, &mut host)?
            .0
            .is_empty(),
        "read_lines(0)",
    )?;
    let (lines, inc) = table.read_lines(r1, None, true, &mut host)?;
    ensure(
        lines == vec!["pushed", "line1", "line2", "tail"]
            && inc
            && table.list_summaries(false).len() == 1
            && table.list_summaries(true).len() >= 4,
        "read_lines & list_summaries",
    )?;
    Ok(())
}

/// Tests generational ABA detection, `skip_nul = false`, and unregistered high slot handles.
#[test]
fn connection_table_aba_generation_and_unregistered_slots_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    let c1 = table.alloc_closed(
        (
            ConnectionSubclass::RawConnection,
            "first".to_owned(),
            ConnOpenMode::parse("rb")?,
        ),
        ConnectionBackend::RawBuffer,
        Vec::new(),
        String::new(),
    );
    let old_id = c1.id();
    let _ = table.close(old_id, &mut host)?;
    ensure(
        table.get_allocated(old_id).is_err()
            && table.get_allocated_mut(old_id).is_err()
            && table.resolve_r_number(3).is_err(),
        "closed connection must fail lookup",
    )?;
    let c2 = table.alloc_closed(
        (
            ConnectionSubclass::RawConnection,
            "raw".to_owned(),
            ConnOpenMode::parse("rb")?,
        ),
        ConnectionBackend::RawBuffer,
        b"ab\0cd\n".to_vec(),
        String::new(),
    );
    ensure(
        c2.id().slot() == old_id.slot()
            && c2.id().generation() != old_id.generation()
            && table.get_allocated(old_id).is_err()
            && table.get_allocated_mut(old_id).is_err(),
        "generational ABA detection failed",
    )?;
    table.open_typed(c2, ConnOpenMode::parse("rb")?, &mut host)?;
    ensure(
        table.require_writable(c2.id()).is_err()
            && table.require_read_write(c2.id()).is_err()
            && table.truncate(c2.id()).is_err(),
        "read-only mode violations",
    )?;
    let r2 = table.require_readable(c2.id())?;
    let (nul_trunc_lines, _) = table.read_lines(r2, None, false, &mut host)?;
    ensure(
        nul_trunc_lines == vec!["ab"] && table.close_all_user_connections(&mut host) == 1,
        "skip_nul = false truncation & close_all_user_connections",
    )?;

    if let Some(unreg) = ConnectionId::from_raw_parts(999, 1) {
        ensure(
            table.get_allocated(unreg).is_err()
                && table.get_allocated_mut(unreg).is_err()
                && table.require_readable(unreg).is_err()
                && table.require_writable(unreg).is_err()
                && table.require_read_write(unreg).is_err()
                && table.flush(unreg, &mut host).is_err()
                && table.is_seekable(unreg).is_err()
                && table.seek(unreg, None, SeekOrigin::Start).is_err()
                && table.truncate(unreg).is_err()
                && table.close(unreg, &mut host).is_err()
                && table.summarize(unreg).is_err(),
            "unregistered high slot",
        )?;
    }
    Ok(())
}

/// Tests stale `TypedConn` witnesses and `stdout`/`stdin` mode and seekability guards.
#[test]
fn connection_table_stale_witness_and_standard_mode_guards_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    let c_stale = table.alloc_closed(
        (
            ConnectionSubclass::RawConnection,
            "stale".to_owned(),
            ConnOpenMode::parse("w+b")?,
        ),
        ConnectionBackend::RawBuffer,
        b"01234567".to_vec(),
        String::new(),
    );
    ensure(
        table.truncate(c_stale.id()).is_err() && table.list_summaries(false).is_empty(),
        "unopened truncate & list_summaries(false) skip unopened",
    )?;
    let _ = table.close(c_stale.id(), &mut host)?;

    let c_rw = table.alloc_closed(
        (
            ConnectionSubclass::RawConnection,
            "rw".to_owned(),
            ConnOpenMode::parse("r+b")?,
        ),
        ConnectionBackend::RawBuffer,
        b"01234567".to_vec(),
        String::new(),
    );
    table.open_typed(c_rw, ConnOpenMode::parse("r+b")?, &mut host)?;
    let r_wit = table.require_readable(c_rw.id())?;
    let w_wit = table.require_writable(c_rw.id())?;
    table.write_bytes(w_wit, b"XY", &mut host)?;
    let _ = table.seek(c_rw.id(), Some(0), SeekOrigin::Start)?;
    table.write_bytes(w_wit, b"a\nb\nc\n", &mut host)?;
    let _ = table.seek(c_rw.id(), Some(0), SeekOrigin::Start)?;
    if let Ok(rec) = table.get_allocated_mut(c_rw.id()) {
        rec.pushback_lines.push("pb_one".to_owned());
    }
    let (two_lines, _) = table.read_lines(r_wit, Some(2), false, &mut host)?;
    ensure(
        two_lines == vec!["pb_one", "a"],
        "read_lines partial pushback + partial buffer limit",
    )?;
    let _ = table.close(c_rw.id(), &mut host)?;
    ensure(
        table.read_bytes(r_wit, Some(2), &mut host).is_err()
            && table.read_lines(r_wit, Some(2), false, &mut host).is_err()
            && table.write_bytes(w_wit, b"z", &mut host).is_err()
            && table
                .open_typed(c_rw, ConnOpenMode::READ_TEXT, &mut host)
                .is_err()
            && table
                .require_readable(ConnectionTable::stdout_id())
                .is_err()
            && table
                .require_read_write(ConnectionTable::stdout_id())
                .is_err()
            && table
                .seek(ConnectionTable::STDIN_ID, None, SeekOrigin::Start)
                .is_err()
            && table.truncate(ConnectionTable::stdout_id()).is_err(),
        "stale witness & stdout/stdin mode guards",
    )?;
    Ok(())
}

/// Tests `TextBuffer` trailing partial lines on `close()` and `TcpServer` connection close.
#[test]
fn connection_table_text_buffer_tail_and_tcp_server_close_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    let c_tb = table.alloc_closed(
        (
            ConnectionSubclass::TextConnection,
            "tb".to_owned(),
            ConnOpenMode::WRITE_TEXT,
        ),
        ConnectionBackend::TextBuffer {
            target_var: None,
            target_env: None,
            output_lines: Vec::new(),
            pending_tail: String::new(),
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    table.open_typed(c_tb, ConnOpenMode::WRITE_TEXT, &mut host)?;
    let w_tb = table.require_writable(c_tb.id())?;
    table.write_bytes(w_tb, b"l1\r\npartial_tail", &mut host)?;
    let _ = table.close(c_tb.id(), &mut host)?;

    let (srv_id, srv_port) = host.sockets.bind_server(0)?;
    let c_srv = table.alloc_closed(
        (
            ConnectionSubclass::ServSockConn,
            "srv".to_owned(),
            ConnOpenMode::READ_TEXT,
        ),
        ConnectionBackend::TcpServer {
            port: srv_port,
            server: srv_id,
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_srv, ConnOpenMode::READ_TEXT, &mut host)?;
    let _ = table.close(c_srv.id(), &mut host)?;
    Ok(())
}

/// Covers remaining `InMemoryVfsAdapter`, `InMemoryClockAdapter`, and `ConnectionTable` edge branches.
///
/// # Returns
/// `Ok(())` when all VFS, clock, hydration, NUL-line, flush, seek, and summary branches pass.
///
/// # Errors
/// Returns [`RookError`] on unexpected failure.
#[test]
fn connection_table_and_in_memory_vfs_remaining_edge_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    ensure(host.clock.sleep_secs(-1.0).is_err(), "negative sleep_secs")?;
    host.vfs.write_file("/reg.txt", b"seed", false)?;
    let init_cwd = host.vfs.getcwd();
    let _ = host.vfs.create_dir("/sub_dir", false, 0o755);
    ensure(
        host.vfs.setwd("/sub_dir")? == init_cwd
            && host.vfs.setwd(&init_cwd)? == "/sub_dir"
            && host.vfs.setwd("/reg.txt").is_err()
            && host.vfs.remove_path("/reg.txt", false),
        "setwd on directory succeeds, setwd on file errors, and remove_path removes file",
    )?;

    host.vfs.write_file("/existing.txt", b"hi", false)?;
    let gz_payload = rook_rt_io::gzip_compress(b"gz_line\0ignored\ntail\n");
    host.vfs.write_file("/existing.gz", &gz_payload, false)?;
    let zip_payload = rook_rt_io::zip_build_single_entry("only.txt", b"z", false);
    host.vfs.write_file("/arch.zip", &zip_payload, false)?;

    let append_mode = ConnOpenMode {
        direction: ConnDirection::WriteOnly,
        disposition: ConnWriteDisposition::Append,
        binary: false,
    };
    let mut table = ConnectionTable::default();
    let c_app = table.alloc_closed(
        (
            ConnectionSubclass::File,
            "/existing.txt".to_owned(),
            append_mode,
        ),
        ConnectionBackend::VfsFile {
            path: "/existing.txt".to_owned(),
            compression: CompressionKind::None,
        },
        Vec::new(),
        String::new(),
    );
    ensure(
        table.list_summaries(false).is_empty() && table.flush(c_app.id(), &mut host).is_err(),
        "closed user connection skipped by list_summaries(false) and rejected by flush",
    )?;
    table.open_typed(c_app, append_mode, &mut host)?;
    table.flush(c_app.id(), &mut host)?;
    let w_app = table.require_writable(c_app.id())?;
    table.write_bytes(w_app, b"!", &mut host)?;
    ensure(
        table.seek(c_app.id(), None, SeekOrigin::Start)? == 3
            && table.seek(c_app.id(), Some(-9), SeekOrigin::Start).is_err(),
        "append write_bytes, seek query-only, and negative target error",
    )?;

    let c_gz = table.alloc_closed(
        (
            ConnectionSubclass::GzFile,
            "/existing.gz".to_owned(),
            ConnOpenMode::READ_TEXT,
        ),
        ConnectionBackend::VfsFile {
            path: "/existing.gz".to_owned(),
            compression: CompressionKind::Gzip,
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_gz, ConnOpenMode::READ_TEXT, &mut host)?;
    let r_gz = table.require_readable(c_gz.id())?;
    let (nul_lines, _) = table.read_lines(r_gz, Some(1), false, &mut host)?;
    let gz_tail_bytes = table.read_bytes(r_gz, Some(4), &mut host)?;
    let _ = table.close(c_app.id(), &mut host)?;
    ensure(
        nul_lines == vec!["gz_line"]
            && gz_tail_bytes == b"tail"
            && table.list_summaries(false).len() == 1,
        "gzip hydration, skip_nul=false, buffered read_bytes, and list_summaries over freed slot",
    )?;
    let _ = table.close(c_gz.id(), &mut host)?;

    verify_backend_open_errors_and_clean_text_close(&mut table, &mut host)
}

/// Exercises `ZipMember`/`UrlResource`/`TcpClient` open failures, write `CommandPipe`, and clean `TextBuffer` close.
///
/// # Arguments
/// * `table` - Mutable [`ConnectionTable`].
/// * `host` - Mutable [`HostIoBundle`].
///
/// # Returns
/// `Ok(())` when all backend open/close branches behave as expected.
///
/// # Errors
/// Returns [`RookError`] on unexpected failure.
fn verify_backend_open_errors_and_clean_text_close(
    table: &mut ConnectionTable,
    host: &mut HostIoBundle,
) -> RookResult<()> {
    let c_zip_miss = table.alloc_closed(
        (
            ConnectionSubclass::Unz,
            "miss".to_owned(),
            ConnOpenMode::READ_TEXT,
        ),
        ConnectionBackend::ZipMember {
            archive_path: "/arch.zip".to_owned(),
            entry_name: "nope.txt".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    let c_url_miss = table.alloc_closed(
        (
            ConnectionSubclass::Url,
            "http://missing.invalid/404".to_owned(),
            ConnOpenMode::READ_TEXT,
        ),
        ConnectionBackend::UrlResource {
            url: "http://missing.invalid/404".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    let c_tcp_miss = table.alloc_closed(
        (
            ConnectionSubclass::SockConn,
            "127.0.0.1:59999".to_owned(),
            ConnOpenMode::READ_TEXT,
        ),
        ConnectionBackend::TcpClient {
            host: "127.0.0.1".to_owned(),
            port: 59_999,
            sock: None,
        },
        Vec::new(),
        String::new(),
    );
    ensure(
        table
            .open_typed(c_zip_miss, ConnOpenMode::READ_TEXT, host)
            .is_err()
            && table
                .open_typed(c_url_miss, ConnOpenMode::READ_TEXT, host)
                .is_err()
            && table
                .open_typed(c_tcp_miss, ConnOpenMode::READ_TEXT, host)
                .is_err(),
        "ZipMember, UrlResource, and unbound TcpClient open errors",
    )?;

    let c_pipe_w = table.alloc_closed(
        (
            ConnectionSubclass::Pipe,
            "cat".to_owned(),
            ConnOpenMode::WRITE_TEXT,
        ),
        ConnectionBackend::CommandPipe {
            command: "cat".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_pipe_w, ConnOpenMode::WRITE_TEXT, host)?;
    verify_backend_open_successes_and_tcp_write(table, host)
}

/// Exercises successful `ZipMember`, `UrlResource`, read `CommandPipe`, `TcpClient` write, and clean `TextBuffer` close.
///
/// # Arguments
/// * `table` - Mutable [`ConnectionTable`].
/// * `host` - Mutable [`HostIoBundle`].
///
/// # Returns
/// `Ok(())` when all open, write, and close paths succeed.
///
/// # Errors
/// Returns [`RookError`] on unexpected failure.
fn verify_backend_open_successes_and_tcp_write(
    table: &mut ConnectionTable,
    host: &mut HostIoBundle,
) -> RookResult<()> {
    let c_zip_ok = table.alloc_closed(
        (
            ConnectionSubclass::Unz,
            "only.txt".to_owned(),
            ConnOpenMode::READ_TEXT,
        ),
        ConnectionBackend::ZipMember {
            archive_path: "/arch.zip".to_owned(),
            entry_name: "only.txt".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    let c_url_ok = table.alloc_closed(
        (
            ConnectionSubclass::Url,
            "file:///existing.txt".to_owned(),
            ConnOpenMode::READ_TEXT,
        ),
        ConnectionBackend::UrlResource {
            url: "file:///existing.txt".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    let c_pipe_r = table.alloc_closed(
        (
            ConnectionSubclass::Pipe,
            "echo ok".to_owned(),
            ConnOpenMode::READ_TEXT,
        ),
        ConnectionBackend::CommandPipe {
            command: "echo ok".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_zip_ok, ConnOpenMode::READ_TEXT, host)?;
    table.open_typed(c_url_ok, ConnOpenMode::READ_TEXT, host)?;
    table.open_typed(c_pipe_r, ConnOpenMode::READ_TEXT, host)?;

    let (_, port) = host.sockets.bind_server(0)?;
    let pre_sock = host.sockets.connect_socket("127.0.0.1", port)?;
    let rw_mode = ConnOpenMode {
        direction: ConnDirection::ReadWrite,
        disposition: ConnWriteDisposition::Normal,
        binary: true,
    };
    let c_tcp_pre = table.alloc_closed(
        (ConnectionSubclass::SockConn, "pre".to_owned(), rw_mode),
        ConnectionBackend::TcpClient {
            host: "127.0.0.1".to_owned(),
            port,
            sock: Some(pre_sock),
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_tcp_pre, rw_mode, host)?;
    let w_tcp = table.require_writable(c_tcp_pre.id())?;
    table.write_bytes(w_tcp, b"ping", host)?;
    let _ = table.close(c_tcp_pre.id(), host)?;

    let c_tb_clean = table.alloc_closed(
        (
            ConnectionSubclass::TextConnection,
            "tb_clean".to_owned(),
            ConnOpenMode::WRITE_TEXT,
        ),
        ConnectionBackend::TextBuffer {
            target_var: None,
            target_env: None,
            output_lines: Vec::new(),
            pending_tail: String::new(),
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    table.open_typed(c_tb_clean, ConnOpenMode::WRITE_TEXT, host)?;
    let w_tb = table.require_writable(c_tb_clean.id())?;
    table.write_bytes(w_tb, b"complete_line\n", host)?;
    let _ = table.close(c_tb_clean.id(), host)?;
    Ok(())
}
