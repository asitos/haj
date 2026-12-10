#![cfg(unix)]

use std::ffi::{CStr, c_char, c_int, c_ulong, c_ushort};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIOCSWINSZ: c_ulong = 0x5414;
const O_NOCTTY: c_int = 0o400;

#[repr(C)]
struct Winsize {
    ws_row: c_ushort,
    ws_col: c_ushort,
    ws_xpixel: c_ushort,
    ws_ypixel: c_ushort,
}

unsafe extern "C" {
    fn grantpt(fd: c_int) -> c_int;
    fn unlockpt(fd: c_int) -> c_int;
    fn ptsname(fd: c_int) -> *const c_char;
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn setsid() -> c_int;
}

struct PtyPair {
    master: File,
    slave: File,
}

fn open_pty(rows: u16, cols: u16) -> PtyPair {
    let master = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/ptmx")
        .expect("open /dev/ptmx");
    let fd = master.as_raw_fd();

    let slave_path = unsafe {
        assert_eq!(grantpt(fd), 0, "grantpt failed");
        assert_eq!(unlockpt(fd), 0, "unlockpt failed");
        let ptr = ptsname(fd);
        assert!(!ptr.is_null(), "ptsname failed");
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    };

    let ws = Winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe {
        assert_eq!(ioctl(fd, TIOCSWINSZ, &ws), 0, "TIOCSWINSZ failed");
    }

    let slave = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(O_NOCTTY)
        .open(&slave_path)
        .expect("open pty slave");

    PtyPair { master, slave }
}

fn setup_sandbox(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("haj_tui_test_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let home = root.join("home");
    let cfg_dir = home.join(".config/haj");
    let bin_dir = root.join("bin");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::create_dir_all(&bin_dir).unwrap();

    fs::write(
        cfg_dir.join("haj.toml"),
        "[general]\nanimations = true\n\n[colors]\ntheme = \"custom\"\naccent = \"#8bd5ca\"\n",
    )
    .unwrap();

    let mock_display3d = bin_dir.join("display3d");
    fs::write(
        &mock_display3d,
        "#!/bin/sh\n\
         printf 'Parsed model for a total of 12 faces. Displaying...\\n\\033[?25l\\n'\n\
         printf '\\033[H\\n\\n  SHARK_FRAME_1\\n'\n\
         i=0\n\
         while [ \"$i\" -lt 30 ]; do\n\
           sleep 0.02\n\
           printf '\\033[H\\n\\n\\n  SHARK_FRAME_2_TOP\\n  SHARK_FRAME_2_MID\\n  SHARK_FRAME_2_BOT\\n'\n\
           i=$((i + 1))\n\
         done\n",
    )
    .unwrap();
    fs::set_permissions(&mock_display3d, fs::Permissions::from_mode(0o755)).unwrap();

    (root, home)
}

fn find_csi_rows(stream: &str, needle: &str) -> Vec<u16> {
    let mut rows = Vec::new();
    let bytes = stream.as_bytes();
    let mut i = 0;
    let mut cur_row = 1u16;

    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            while j < bytes.len() && !(b'@'..=b'~').contains(&bytes[j]) {
                j += 1;
            }
            if j < bytes.len() {
                if matches!(bytes[j], b'H' | b'f')
                    && let Ok(params) = std::str::from_utf8(&bytes[i + 2..j])
                {
                    if params.is_empty() {
                        cur_row = 1;
                    } else if let Some(row_str) = params.split(';').next()
                        && let Ok(r) = row_str.parse::<u16>()
                    {
                        cur_row = r;
                    }
                }
                i = j + 1;
                continue;
            }
        }
        if bytes[i] == b'\n' {
            cur_row = cur_row.saturating_add(1);
        }
        if stream[i..].starts_with(needle) {
            rows.push(cur_row);
        }
        i += stream[i..].chars().next().map_or(1, char::len_utf8);
    }

    rows
}

#[test]
fn test_tui_dashboard_keeps_stats_and_display3d_fixed_in_pty() {
    let (root, home) = setup_sandbox("fixed_layout");
    let bin_dir = root.join("bin");
    let orig_path = std::env::var("PATH").unwrap_or_default();
    let path_env = format!("{}:{orig_path}", bin_dir.display());

    let pty = open_pty(40, 140);
    let mut master_write = pty.master.try_clone().unwrap();
    let mut master_read = pty.master;
    let slave_in = pty.slave.try_clone().unwrap();
    let slave_out = pty.slave.try_clone().unwrap();
    let slave_err = pty.slave;

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_haj"));
    cmd.arg("tui")
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", &path_env)
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .stdin(Stdio::from(slave_in))
        .stdout(Stdio::from(slave_out))
        .stderr(Stdio::from(slave_err));
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            Ok(())
        });
    }

    let mut child = cmd.spawn().expect("spawn haj tui");
    drop(cmd);

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let reader_handle = std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = master_read.read(&mut buf) {
            if n == 0 {
                break;
            }
            if tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let mut captured = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut saw_frame2 = false;
    while Instant::now() < deadline {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(40)) {
            captured.extend_from_slice(&chunk);
            let text = String::from_utf8_lossy(&captured);
            if text.contains("SHARK_FRAME_2_BOT") && text.contains("pkgs") {
                saw_frame2 = true;
                break;
            }
        }
    }

    let _ = master_write.write_all(b"q");
    let _ = master_write.flush();

    let exit_deadline = Instant::now() + Duration::from_secs(4);
    loop {
        while rx.try_recv().is_ok() {}
        if let Some(status) = child.try_wait().expect("poll child") {
            assert!(status.success(), "haj tui exited with {status}");
            break;
        }
        assert!(
            Instant::now() < exit_deadline,
            "haj tui did not exit on 'q'"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(master_write);
    let _ = reader_handle.join();
    let _ = fs::remove_dir_all(&root);

    let output = String::from_utf8_lossy(&captured);
    assert!(saw_frame2, "did not observe mock display3d shark frames");
    assert!(
        !output.contains("Parsed model"),
        "display3d preamble leaked into rendered tui output"
    );
    assert!(
        output.contains("38;2;139;213;202"),
        "custom hex accent from haj.toml was not applied"
    );

    // On a 40x140 terminal with shark_height_fixed=28, padding=0 so stats_text sits on row 38 (1-based).
    let stats_rows = find_csi_rows(&output, "pkgs");
    assert!(
        !stats_rows.is_empty(),
        "stats_text row ('pkgs') missing from tui output"
    );
    assert!(
        stats_rows.iter().all(|&r| r == 38),
        "stats_text shifted rows across draws: {stats_rows:?}"
    );
}

#[test]
fn test_tui_ctrl_c_exits_instead_of_triggering_clean() {
    let (root, home) = setup_sandbox("ctrl_c_exit");
    let bin_dir = root.join("bin");
    let sudo_log = root.join("sudo_called.log");
    let fake_sudo = bin_dir.join("sudo");
    fs::write(
        &fake_sudo,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\n",
            sudo_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_sudo, fs::Permissions::from_mode(0o755)).unwrap();

    let orig_path = std::env::var("PATH").unwrap_or_default();
    let path_env = format!("{}:{orig_path}", bin_dir.display());
    let pty = open_pty(30, 100);
    let mut master_write = pty.master.try_clone().unwrap();
    let mut master_read = pty.master;
    let slave_in = pty.slave.try_clone().unwrap();
    let slave_out = pty.slave.try_clone().unwrap();

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_haj"));
    cmd.arg("tui")
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", &path_env)
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave_in))
        .stdout(Stdio::from(slave_out))
        .stderr(Stdio::from(pty.slave));
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().expect("spawn haj tui");
    drop(cmd);

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let reader_handle = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = master_read.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let mut captured = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(40)) {
            captured.extend_from_slice(&chunk);
            if String::from_utf8_lossy(&captured).contains("pkgs") {
                break;
            }
        }
    }

    master_write.write_all(b"\x03").unwrap();
    master_write.flush().unwrap();

    let exit_deadline = Instant::now() + Duration::from_secs(4);
    loop {
        while rx.try_recv().is_ok() {}
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "haj tui exited with {status}");
            break;
        }
        assert!(
            Instant::now() < exit_deadline,
            "haj tui did not exit on Ctrl+C"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(master_write);
    let _ = reader_handle.join();
    assert!(
        !sudo_log.exists(),
        "Ctrl+C triggered clean action instead of quitting"
    );
    let _ = fs::remove_dir_all(&root);
}
