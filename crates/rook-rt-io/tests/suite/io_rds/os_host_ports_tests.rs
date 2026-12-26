// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and branch-coverage tests for `OsHostAdapter` and `ConnectionTable` backend hydration/flush.

use rook_error::{RookError, RookResult, ensure};
use rook_rt_io::{
    CompressionKind, ConnOpenMode, ConnectionBackend, ConnectionSubclass, ConnectionTable,
    EnvVarPort, HostIoBundle, IoClockPort, OsEnvAdapter, OsHostAdapter, OsVfsAdapter,
    ProcessSpawnPort, ProcessSpawnRequest, SocketPort, VfsPort, zip_build_single_entry,
};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

/// Helper verifying `open_typed` expected outcome for a single `(subclass, mode, backend)` case.
///
/// # Arguments
/// * `table` - Active [`ConnectionTable`].
/// * `host` - Active [`HostIoBundle`].
/// * `sub` - [`ConnectionSubclass`] under test.
/// * `mode_s` - R mode string.
/// * `backend` - [`ConnectionBackend`] fixture.
/// * `should_fail` - Whether `open_typed` must return `Err`.
///
/// # Returns
/// `Ok(())` when observed result matches `should_fail`.
///
/// # Errors
/// Returns [`RookError`] if mode parsing or outcome assertion fails.
fn assert_open_outcome(
    table: &mut ConnectionTable,
    host: &mut HostIoBundle,
    sub: ConnectionSubclass,
    mode_s: &str,
    backend: ConnectionBackend,
    should_fail: bool,
) -> RookResult<()> {
    let m = ConnOpenMode::parse(mode_s)?;
    let c = table.alloc_closed((sub, "t".to_owned(), m), backend, Vec::new(), String::new());
    let res = table.open_typed(c, m, host);
    ensure(res.is_err() == should_fail, "hydrate_backend_on_open check")?;
    let _ = table.close(c.id(), host);
    Ok(())
}

/// Tests `ConnectionTable` backend hydration across `VfsFile`, `ZipMember`, `UrlResource`, and `Pipe`.
#[test]
fn connection_table_backend_hydration_errors_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    host.vfs.write_file("/workspace/ro.txt", b"ro", false)?;
    let _ = host.vfs.chmod("/workspace/ro.txt", 0o444, false);
    host.vfs
        .write_file("/workspace/corrupt.gz", &[0x1f, 0x8b, 0x08, 0xFF], false)?;

    for (path, comp, mode_s, fail) in [
        (
            "/workspace/new_append.txt",
            CompressionKind::None,
            "a",
            false,
        ),
        ("/workspace/ro.txt", CompressionKind::None, "w", true),
        ("/no_such_dir/app.txt", CompressionKind::None, "a", true),
        ("/workspace/missing.txt", CompressionKind::None, "r", true),
        ("/workspace/corrupt.gz", CompressionKind::Gzip, "rb", true),
    ] {
        let sub = if comp == CompressionKind::Gzip {
            ConnectionSubclass::GzFile
        } else {
            ConnectionSubclass::File
        };
        assert_open_outcome(
            &mut table,
            &mut host,
            sub,
            mode_s,
            ConnectionBackend::VfsFile {
                path: path.to_owned(),
                compression: comp,
            },
            fail,
        )?;
    }

    for (arch_path, mode_s) in [("/workspace/z.zip", "w"), ("/workspace/missing.zip", "r")] {
        assert_open_outcome(
            &mut table,
            &mut host,
            ConnectionSubclass::Unz,
            mode_s,
            ConnectionBackend::ZipMember {
                archive_path: arch_path.to_owned(),
                entry_name: "a.txt".to_owned(),
            },
            true,
        )?;
    }
    for (url, mode_s) in [("https://rook.test/x", "w"), ("https://rook.test/404", "r")] {
        assert_open_outcome(
            &mut table,
            &mut host,
            ConnectionSubclass::Url,
            mode_s,
            ConnectionBackend::UrlResource {
                url: url.to_owned(),
            },
            true,
        )?;
    }
    for (cmd, mode_s, fail) in [("cat", "r+", false), ("missing_pipe_cmd", "r", true)] {
        assert_open_outcome(
            &mut table,
            &mut host,
            ConnectionSubclass::Pipe,
            mode_s,
            ConnectionBackend::CommandPipe {
                command: cmd.to_owned(),
            },
            fail,
        )?;
    }
    Ok(())
}

/// Tests `ZipMember` missing entries and `GzWrapped` corrupt/closed inner connection open errors.
#[test]
fn connection_table_zip_absent_entry_and_gzcon_open_errors_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    host.vfs.write_file(
        "/workspace/ok.zip",
        &zip_build_single_entry("present.txt", b"hi", false),
        false,
    )?;
    assert_open_outcome(
        &mut table,
        &mut host,
        ConnectionSubclass::Unz,
        "r",
        ConnectionBackend::ZipMember {
            archive_path: "/workspace/ok.zip".to_owned(),
            entry_name: "absent.txt".to_owned(),
        },
        true,
    )?;

    let c_raw_bad = table.alloc_closed(
        (
            ConnectionSubclass::RawConnection,
            "bad_gz".to_owned(),
            ConnOpenMode::parse("rb")?,
        ),
        ConnectionBackend::RawBuffer,
        vec![0x1f, 0x8b, 0x08, 0xFF],
        String::new(),
    );
    table.open_typed(c_raw_bad, ConnOpenMode::parse("rb")?, &mut host)?;
    let c_gz_bad = table.alloc_closed(
        (
            ConnectionSubclass::GzCon,
            "gz_bad".to_owned(),
            ConnOpenMode::parse("rb")?,
        ),
        ConnectionBackend::GzWrapped {
            inner: c_raw_bad.id(),
        },
        Vec::new(),
        String::new(),
    );
    ensure(
        table
            .open_typed(c_gz_bad, ConnOpenMode::parse("rb")?, &mut host)
            .is_err(),
        "GzWrapped corrupt inner must fail",
    )?;
    let _ = table.close(c_raw_bad.id(), &mut host)?;
    ensure(
        table
            .open_typed(c_gz_bad, ConnOpenMode::parse("rb")?, &mut host)
            .is_err(),
        "GzWrapped closed inner must fail",
    )?;
    let _ = table.close(c_gz_bad.id(), &mut host);
    Ok(())
}

/// Tests `VfsFile` and `CommandPipe` flush failures on `ConnectionTable`.
#[test]
fn connection_table_vfs_and_pipe_flush_failures_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    let c_vfs_fail = table.alloc_closed(
        (
            ConnectionSubclass::File,
            "later_ro".to_owned(),
            ConnOpenMode::WRITE_TEXT,
        ),
        ConnectionBackend::VfsFile {
            path: "/workspace/later_ro.txt".to_owned(),
            compression: CompressionKind::None,
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_vfs_fail, ConnOpenMode::WRITE_TEXT, &mut host)?;
    let w_vf = table.require_writable(c_vfs_fail.id())?;
    table.write_bytes(w_vf, b"x", &mut host)?;
    let _ = host.vfs.chmod("/workspace/later_ro.txt", 0o444, false);
    ensure(
        table.close(c_vfs_fail.id(), &mut host).is_err(),
        "close/flush on readonly VFS file must propagate Err",
    )?;
    let _ = host.vfs.chmod("/workspace/later_ro.txt", 0o644, false);
    let _ = table.close(c_vfs_fail.id(), &mut host)?;

    let c_pipe_fail = table.alloc_closed(
        (
            ConnectionSubclass::Pipe,
            "bad_pipe".to_owned(),
            ConnOpenMode::WRITE_TEXT,
        ),
        ConnectionBackend::CommandPipe {
            command: "nonexistent_cmd_on_flush".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_pipe_fail, ConnOpenMode::WRITE_TEXT, &mut host)?;
    let w_pipe_handle = table.require_writable(c_pipe_fail.id())?;
    table.write_bytes(w_pipe_handle, b"x", &mut host)?;
    ensure(
        table.flush(c_pipe_fail.id(), &mut host).is_err(),
        "flush on failing CommandPipe must error",
    )?;
    if let Ok(rec) = table.get_allocated_mut(c_pipe_fail.id()) {
        rec.dirty = false;
    }
    let _ = table.close(c_pipe_fail.id(), &mut host)?;
    Ok(())
}

/// Tests `GzWrapped` read-only/failing inner flush, `is_seekable`, and LIFO `pushBack`.
#[test]
fn connection_table_gzcon_flush_and_lifo_pushback_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    let wb = ConnOpenMode::parse("wb")?;
    let c_ro_inner = table.alloc_closed(
        (ConnectionSubclass::RawConnection, "ro_in".to_owned(), wb),
        ConnectionBackend::RawBuffer,
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_ro_inner, wb, &mut host)?;
    let c_gz_ro = table.alloc_closed(
        (ConnectionSubclass::GzCon, "gz_ro".to_owned(), wb),
        ConnectionBackend::GzWrapped {
            inner: c_ro_inner.id(),
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_gz_ro, wb, &mut host)?;
    let w_gz_ro = table.require_writable(c_gz_ro.id())?;
    table.write_bytes(w_gz_ro, b"hello", &mut host)?;
    if let Ok(rec) = table.get_allocated_mut(c_ro_inner.id()) {
        rec.mode = ConnOpenMode::parse("rb")?;
        rec.pushback_lines.push("pb2".to_owned());
        rec.pushback_lines.push("pb1".to_owned());
    }
    ensure(
        table.flush(c_gz_ro.id(), &mut host).is_err()
            && !table.is_seekable(ConnectionTable::STDIN_ID)?
            && table.is_seekable(c_ro_inner.id())?,
        "GzWrapped flush with read-only inner & is_seekable",
    )?;
    let rc_pb = table.require_readable(c_ro_inner.id())?;
    let (pb_one, _) = table.read_lines(rc_pb, Some(1), false, &mut host)?;
    let (pb_two, _) = table.read_lines(rc_pb, Some(1), false, &mut host)?;
    ensure(
        pb_one == vec!["pb1".to_owned()] && pb_two == vec!["pb2".to_owned()],
        "read_lines max_lines=Some(1) LIFO pushback queue",
    )?;
    if let Ok(rec) = table.get_allocated_mut(c_gz_ro.id()) {
        rec.dirty = false;
    }
    let _ = table.close_all_user_connections(&mut host);
    Ok(())
}

/// Tests `GzWrapped` propagation of inner `VfsFile` flush errors.
#[test]
fn connection_table_gzcon_inner_vfs_flush_error_covers_branch() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    let wb = ConnOpenMode::parse("wb")?;
    let c_in = table.alloc_closed(
        (ConnectionSubclass::File, "in_vfs".to_owned(), wb),
        ConnectionBackend::VfsFile {
            path: "/workspace/in_vfs_ro.gz".to_owned(),
            compression: CompressionKind::None,
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_in, wb, &mut host)?;
    let _ = host.vfs.chmod("/workspace/in_vfs_ro.gz", 0o444, false);
    let c_gz = table.alloc_closed(
        (ConnectionSubclass::GzCon, "gz".to_owned(), wb),
        ConnectionBackend::GzWrapped { inner: c_in.id() },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_gz, wb, &mut host)?;
    let w_gz = table.require_writable(c_gz.id())?;
    table.write_bytes(w_gz, b"payload", &mut host)?;
    ensure(
        table.flush(c_gz.id(), &mut host).is_err(),
        "GzWrapped inner flush fail",
    )?;
    for id in [c_gz.id(), c_in.id()] {
        if let Ok(rec) = table.get_allocated_mut(id) {
            rec.dirty = false;
        }
    }
    let _ = table.close_all_user_connections(&mut host);
    Ok(())
}

/// Tests `TcpClient` socket read/write, empty `read_lines`, and closed-socket flush/I/O errors.
#[test]
fn connection_table_tcp_socket_io_and_closed_errors_cover_branches() -> RookResult<()> {
    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    let wb = ConnOpenMode::parse("wb")?;
    let (tsrv, tport) = host.sockets.bind_server(0)?;
    let ab = ConnOpenMode::parse("a+b")?;
    let c_tcp_cli = table.alloc_closed(
        (ConnectionSubclass::SockConn, "tcp".to_owned(), ab),
        ConnectionBackend::TcpClient {
            host: "localhost".to_owned(),
            port: tport,
            sock: None,
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_tcp_cli, ab, &mut host)?;
    let c_gz = table.alloc_closed(
        (ConnectionSubclass::GzCon, "gz_tcp".to_owned(), wb),
        ConnectionBackend::GzWrapped {
            inner: c_tcp_cli.id(),
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_gz, wb, &mut host)?;
    let w_gz = table.require_writable(c_gz.id())?;
    table.write_bytes(w_gz, b"gz", &mut host)?;

    let tacc = host.sockets.accept_socket(tsrv)?;
    let _ = host.sockets.socket_write(tacc, b"ABCD")?;
    let r_tcp = table.require_readable(c_tcp_cli.id())?;
    let w_tcp = table.require_writable(c_tcp_cli.id())?;
    ensure(
        table.read_bytes(r_tcp, Some(4), &mut host)? == b"ABCD"
            && table
                .read_lines(r_tcp, Some(1), false, &mut host)?
                .0
                .is_empty(),
        "TcpClient read_bytes & empty read_lines",
    )?;
    if let Ok(rec) = table.get_allocated(c_tcp_cli.id())
        && let ConnectionBackend::TcpClient {
            sock: Some(sid), ..
        } = rec.backend
    {
        host.sockets.close_socket(sid);
    }
    ensure(
        table.read_bytes(r_tcp, Some(4), &mut host).is_err()
            && table.read_lines(r_tcp, Some(1), false, &mut host).is_err()
            && table.write_bytes(w_tcp, b"x", &mut host).is_err()
            && table.flush(c_gz.id(), &mut host).is_err(),
        "TcpClient closed-socket I/O errors",
    )?;
    host.sockets.close_socket(tacc);
    host.sockets.close_server(tsrv);
    for id in [c_gz.id(), c_tcp_cli.id()] {
        if let Ok(rec) = table.get_allocated_mut(id) {
            rec.dirty = false;
        }
    }
    let _ = table.close_all_user_connections(&mut host);
    Ok(())
}

/// Tests `OsVfsAdapter` file/directory CRUD, copy/rename, `tempfile` collision, and cleanup.
#[test]
fn os_vfs_adapter_sandbox_crud_and_temp_collision_cover_branches() -> RookResult<()> {
    let _ = OsHostAdapter::default();
    let _ = OsVfsAdapter::default();
    let mut os = OsHostAdapter::new();
    let orig_cwd = os.vfs.getcwd();
    let os_tmp = os.vfs.temp_dir(true);
    let _ = os.vfs.temp_dir(false);
    let sandbox = os.vfs.next_temp_path("rook_os_test_", &os_tmp, "");
    ensure(
        os.vfs.create_dir(&sandbox, true, 0o755),
        "create sandbox dir",
    )?;

    let prev = os.vfs.setwd(&sandbox)?;
    ensure(
        prev == orig_cwd
            && !os.vfs.home_dir().is_empty()
            && os.vfs.setwd("nonexistent_subdir").is_err()
            && os.vfs.read_file("missing_file.xyz").is_err()
            && os
                .vfs
                .write_file("missing_parent_dir/x.txt", b"bad", false)
                .is_err(),
        "OsVfs setwd/home & error paths",
    )?;

    let mut vfs_col = OsVfsAdapter::new();
    let _ = vfs_col.setwd(&sandbox)?;
    vfs_col.write_file("col00000001.tmp", b"1", false)?;
    ensure(
        vfs_col
            .next_temp_path("col", ".", ".tmp")
            .ends_with("col00000002.tmp"),
        "OsVfs next_temp_path collision",
    )?;

    os.vfs.write_file("hello.txt", b"abc", false)?;
    os.vfs.write_file("./hello.txt", b"def", true)?;
    let _ = os.vfs.resolve_path("~");
    let _ = os.vfs.resolve_path("~/test_rel");
    ensure(
        os.vfs.read_file("sub/../hello.txt")? == b"abcdef"
            && os.vfs.setwd("hello.txt").is_err()
            && !os.vfs.create_dir(".", false, 0o755)
            && !os.vfs.create_dir("a/b/c", false, 0o755)
            && os.vfs.create_dir("a/b", true, 0o755)
            && os.vfs.copy_file("hello.txt", "a/b", false)
            && !os.vfs.copy_file("hello.txt", "a/b/hello.txt", false)
            && os.vfs.copy_file("hello.txt", "a/b/hello.txt", true)
            && os.vfs.rename_path("a/b/hello.txt", "a/moved.txt"),
        "OsVfs read/write, create_dir, copy, and rename",
    )?;

    let _ = os.vfs.setwd(&orig_cwd)?;
    ensure(
        os.vfs.remove_path(&format!("{sandbox}/hello.txt"), false)
            && !os.vfs.remove_path(&format!("{sandbox}/a"), false)
            && os.vfs.remove_path(&sandbox, true)
            && !os.vfs.remove_path(&sandbox, true),
        "OsVfs cleanup remove_path",
    )?;
    Ok(())
}

/// Tests `OsVfsAdapter` `umask`, `chmod`, `metadata` (writable/readonly dir & file), and `list_dir`.
#[test]
fn os_vfs_adapter_chmod_umask_metadata_and_list_dir_cover_branches() -> RookResult<()> {
    let mut os = OsHostAdapter::new();
    let orig_cwd = os.vfs.getcwd();
    let os_tmp = os.vfs.temp_dir(true);
    let sandbox = os.vfs.next_temp_path("rook_os_meta_", &os_tmp, "");
    ensure(os.vfs.create_dir(&sandbox, true, 0o755), "create sandbox")?;
    let _ = os.vfs.setwd(&sandbox)?;
    os.vfs.write_file("hello.txt", b"abc", false)?;

    let old_u = os.vfs.umask(Some(0o022));
    ensure(os.vfs.umask(None) == 0o022, "OsVfs umask(None)")?;
    let _ = os.vfs.umask(Some(old_u));

    let vfs_meta = OsVfsAdapter::new();
    let _ = os.vfs.create_dir("ro_dir", false, 0o755);
    ensure(
        vfs_meta
            .metadata(&format!("{sandbox}/ro_dir"))
            .is_some_and(|m| m.is_dir),
        "OsVfs writable dir metadata",
    )?;
    let _ = os.vfs.chmod("ro_dir", 0o555, false);
    ensure(
        vfs_meta
            .metadata(&format!("{sandbox}/ro_dir"))
            .is_some_and(|m| m.is_dir),
        "OsVfs readonly dir metadata",
    )?;
    let _ = os.vfs.chmod("ro_dir", 0o755, false);
    ensure(
        os.vfs.chmod("hello.txt", 0o444, false)
            && vfs_meta
                .metadata(&format!("{sandbox}/hello.txt"))
                .is_some_and(|m| m.readonly)
            && os.vfs.metadata("hello.txt").is_some_and(|m| m.readonly)
            && os.vfs.chmod("hello.txt", 0o755, true)
            && !os.vfs.chmod("no_such_file.txt", 0o644, true)
            && !os.vfs.list_dir(".").is_empty()
            && os.vfs.list_dir("no_such_dir").is_empty(),
        "OsVfs chmod/metadata/list_dir",
    )?;

    let _ = os.vfs.setwd(&orig_cwd)?;
    let _ = os.vfs.remove_path(&sandbox, true);
    Ok(())
}

/// Tests `OsEnvAdapter` overrides, `sys_info` fallbacks, `which`, and `OsClockAdapter`.
#[test]
fn os_env_and_clock_adapters_cover_overrides_which_and_fallbacks() -> RookResult<()> {
    let mut os = OsHostAdapter::new();
    let orig_cwd = os.vfs.getcwd();
    let os_tmp = os.vfs.temp_dir(true);
    let sandbox = os.vfs.next_temp_path("rook_os_env_", &os_tmp, "");
    ensure(os.vfs.create_dir(&sandbox, true, 0o755), "create sandbox")?;
    let _ = os.vfs.setwd(&sandbox)?;
    os.vfs.write_file("hello.txt", b"x", false)?;

    os.env.set_env("ROOK_TEST_KEY", "val123");
    ensure(
        os.env.get_env("ROOK_TEST_KEY").as_deref() == Some("val123")
            && os.env.all_env().contains_key("ROOK_TEST_KEY"),
        "OsEnv set/get",
    )?;
    let _ = os.env.unset_env("ROOK_TEST_KEY");
    ensure(
        os.env.get_env("ROOK_TEST_KEY").is_none()
            && os.env.get_pid() > 0
            && !os.env.sys_info().sysname.is_empty(),
        "OsEnv unset/pid/sys_info",
    )?;

    let mut env_fb = OsEnvAdapter::new();
    let _ = env_fb.unset_env("USER");
    let _ = env_fb.unset_env("HOSTNAME");
    env_fb.set_env("USERNAME", "win_u");
    env_fb.set_env("COMPUTERNAME", "win_h");
    ensure(
        env_fb.sys_info().user == "win_u" && env_fb.sys_info().nodename == "win_h",
        "OsEnv sys_info secondary fallback",
    )?;
    let _ = env_fb.unset_env("USERNAME");
    let _ = env_fb.unset_env("COMPUTERNAME");
    let _ = env_fb.unset_env("PATH");
    ensure(
        env_fb.sys_info().user == "rook"
            && env_fb.sys_info().nodename == "localhost"
            && !env_fb.all_env().contains_key("PATH")
            && os.env.which("", &os.vfs).is_none()
            && os.env.which("hello.txt", &os.vfs).is_none()
            && os.env.which("./hello.txt", &os.vfs).is_some()
            && os.env.which(".\\no_such.txt", &os.vfs).is_none()
            && os
                .env
                .which("sh", &os.vfs)
                .or_else(|| os.env.which("cmd", &os.vfs))
                .is_some(),
        "OsEnv sys_info default fallback & which",
    )?;
    ensure(
        os.clock.wall_epoch_secs() > 1_000_000_000.0
            && os.clock.elapsed_secs() >= 0.0
            && os.clock.sleep_secs(0.0).is_ok()
            && os.clock.sleep_secs(-1.0).is_err(),
        "OsClockAdapter",
    )?;

    let _ = os.vfs.setwd(&orig_cwd)?;
    let _ = os.vfs.remove_path(&sandbox, true);
    Ok(())
}

/// Tests `OsSocketAdapter` loopback TCP server/client transfer, `socketSelect`, and close errors.
#[test]
fn os_socket_adapter_loopback_tcp_and_select_cover_branches() -> RookResult<()> {
    let mut os = OsHostAdapter::new();
    let orig_cwd = os.vfs.getcwd();
    let os_tmp = os.vfs.temp_dir(true);
    let sandbox = os.vfs.next_temp_path("rook_os_tcp_", &os_tmp, "");
    ensure(os.vfs.create_dir(&sandbox, true, 0o755), "create sandbox")?;
    let _ = os.vfs.setwd(&sandbox)?;
    os.vfs.write_file("hello.txt", b"abcdef", false)?;

    let file_url = format!("file://{}", os.vfs.resolve_path("hello.txt"));
    ensure(
        os.sockets.fetch_url(&file_url, &os.vfs)? == b"abcdef"
            && os.sockets.fetch_url("ftp://unsupported", &os.vfs).is_err(),
        "OsSocket file:// and unsupported scheme",
    )?;

    let (srv_id, port) = os.sockets.bind_server(0)?;
    ensure(
        os.sockets.bind_server(port).is_err()
            && os
                .sockets
                .connect_socket("nonexistent.invalid", 80)
                .is_err(),
        "OsSocket bind_server AddrInUse & connect_socket DNS error",
    )?;
    let client_id = os.sockets.connect_socket("127.0.0.1", port)?;
    let accepted_id = os.sockets.accept_socket(srv_id)?;
    ensure(
        os.sockets.socket_select_ready(client_id, true)?
            && !os.sockets.socket_select_ready(accepted_id, false)?,
        "OsSocket select initial",
    )?;
    let _ = os.sockets.socket_write(client_id, b"loopback-msg")?;
    let mut ready_rx = false;
    for _ in 0..50 {
        if os.sockets.socket_select_ready(accepted_id, false)? {
            ready_rx = true;
            break;
        }
        os.clock.sleep_secs(0.001)?;
    }
    ensure(
        ready_rx && os.sockets.socket_read(accepted_id, 64)? == b"loopback-msg",
        "OsSocket TCP loopback read/write",
    )?;
    os.sockets.close_socket(client_id);
    os.sockets.close_socket(accepted_id);
    os.sockets.close_server(srv_id);
    ensure(
        os.sockets.socket_read(client_id, 8).is_err()
            && os.sockets.socket_write(client_id, b"x").is_err()
            && os.sockets.socket_select_ready(client_id, false).is_err()
            && os.sockets.accept_socket(srv_id).is_err(),
        "OsSocket closed handle errors",
    )?;

    let _ = os.vfs.setwd(&orig_cwd)?;
    let _ = os.vfs.remove_path(&sandbox, true);
    Ok(())
}

/// Tests `OsSocketAdapter` `HTTP/1.1` and headerless `fetch_url` responses.
#[test]
fn os_socket_http_fetch_url_covers_headers_and_raw_branches() -> RookResult<()> {
    let mut os = OsHostAdapter::new();
    let http_listener = TcpListener::bind("127.0.0.1:0").map_err(RookError::from)?;
    let http_port = http_listener.local_addr().map_err(RookError::from)?.port();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = http_listener.accept() {
            let mut req_buf = [0_u8; 512];
            let _ = stream.read(&mut req_buf);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello-http!",
            );
        }
    });
    let body = os
        .sockets
        .fetch_url(&format!("http://127.0.0.1:{http_port}/data"), &os.vfs)?;
    let _ = handle.join();

    let raw_http_listener = TcpListener::bind("127.0.0.1:0").map_err(RookError::from)?;
    let raw_http_port = raw_http_listener
        .local_addr()
        .map_err(RookError::from)?
        .port();
    let raw_handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = raw_http_listener.accept() {
            let mut req_buf = [0_u8; 256];
            let _ = stream.read(&mut req_buf);
            let _ = stream.write_all(b"raw-no-headers");
        }
    });
    let raw_body = os
        .sockets
        .fetch_url(&format!("http://127.0.0.1:{raw_http_port}"), &os.vfs)?;
    let _ = raw_handle.join();
    ensure(
        body == b"hello-http!"
            && raw_body == b"raw-no-headers"
            && os
                .sockets
                .fetch_url("http://nonexistent.invalid", &os.vfs)
                .is_err(),
        "OsSocket HTTP 200, raw response, & port-80 fallback error",
    )?;
    Ok(())
}

/// Tests `OsProcessAdapter` spawning with/without `stdin` and missing-binary errors.
#[test]
fn os_process_adapter_spawns_with_and_without_stdin_and_errors() -> RookResult<()> {
    let mut os = OsHostAdapter::new();
    let (sh_cmd, no_stdin_args, with_stdin_args) = if std::env::consts::OS == "windows" {
        (
            "cmd".to_owned(),
            vec!["/C".to_owned(), "echo ok".to_owned()],
            vec!["/C".to_owned(), "echo %ROOK_P%".to_owned()],
        )
    } else {
        (
            "sh".to_owned(),
            vec!["-c".to_owned(), "printf ok".to_owned()],
            vec!["-c".to_owned(), "cat; printf '%s' \"$ROOK_P\"".to_owned()],
        )
    };
    let proc_no_stdin = ProcessSpawnRequest {
        command: sh_cmd.clone(),
        args: no_stdin_args,
        stdin_bytes: None,
        env_pairs: Vec::new(),
        cwd: os.vfs.getcwd(),
    };
    let proc_with_stdin = ProcessSpawnRequest {
        command: sh_cmd,
        args: with_stdin_args,
        stdin_bytes: Some(b"in:".to_vec()),
        env_pairs: vec![("ROOK_P".to_owned(), "ok".to_owned())],
        cwd: os.vfs.getcwd(),
    };
    let bad_proc = ProcessSpawnRequest {
        command: "/nonexistent_rook_binary_xyz".to_owned(),
        args: Vec::new(),
        stdin_bytes: None,
        env_pairs: Vec::new(),
        cwd: os.vfs.getcwd(),
    };
    let proc_out = os.process.spawn_process(&proc_with_stdin)?;
    ensure(
        os.process.spawn_process(&proc_no_stdin)?.exit_code == 0
            && proc_out.exit_code == 0
            && !proc_out.stdout.is_empty()
            && os.process.spawn_process(&bad_proc).is_err(),
        "OsProcessAdapter spawn branches",
    )?;
    Ok(())
}
