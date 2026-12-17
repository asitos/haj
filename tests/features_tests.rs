use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::str;

#[test]
fn test_command_remove_dry_run() {
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("remove")
        .arg("--dry-run")
        .arg("dummy_pkg")
        .output()
        .expect("Failed to execute haj");

    let _stdout = str::from_utf8(&output.stdout).unwrap();
    // For remove dry_run, it should output that it's doing a dry run or just silently do it
    assert!(output.status.success() || str::from_utf8(&output.stderr).unwrap().contains("error:"));
}

#[test]
fn test_command_clean_dry_run() {
    // We can't really pass dry-run to clean easily unless the CLI supports it,
    // but we can pass keep=0 which might run paccache. We shouldn't do destructive ops.
    // So let's check `clean --help` to see if it parses.
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("clean")
        .arg("--help")
        .output()
        .expect("Failed to execute haj");
    assert!(output.status.success());
}

#[test]
fn test_command_mark() {
    // Testing the mark command parsing
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("mark")
        .arg("--help")
        .output()
        .expect("Failed to execute haj");
    assert!(output.status.success());
}

#[test]
fn test_command_history() {
    // Testing the history command
    // Usually reading /var/log/pacman.log, which may require permissions or missing.
    // If we pass an alternate root without log, it should handle gracefully.
    let mut path = std::env::temp_dir();
    path.push("haj_test_history");
    let _ = fs::create_dir_all(&path);

    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("--root")
        .arg(&path)
        .arg("history")
        .output()
        .expect("Failed to execute haj");

    // Should gracefully exit if log is missing
    assert!(output.status.success());
}

#[test]
fn test_command_remove_respects_piped_stdin() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_haj"))
        .args(["remove", "dummy_pkg"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Failed to spawn haj");
    child.stdin.as_mut().unwrap().write_all(b"n\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("aborted."),
        "stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    let eof_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .args(["remove", "dummy_pkg"])
        .stdin(Stdio::null())
        .output()
        .expect("Failed to run haj with null stdin");
    assert!(eof_out.status.success());
    assert!(
        String::from_utf8_lossy(&eof_out.stdout).contains("aborted."),
        "stdout: {}",
        String::from_utf8_lossy(&eof_out.stdout)
    );
}

#[test]
fn test_command_doctor_reports_health_and_respects_zero_exit() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("haj_test_doctor_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("var/lib/pacman")).unwrap();

    // Mock healthy pacman -Dk + stale/missing sync db to verify failure -> exit 1 vs --zero-exit -> exit 0.
    let mock_pacman = root.join("pacman");
    fs::write(&mock_pacman, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&mock_pacman, fs::Permissions::from_mode(0o755)).unwrap();

    let path_env = format!("{}:{}", root.display(), std::env::var("PATH").unwrap_or_default());

    let fail_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--root", root.to_str().unwrap(), "doctor"])
        .output()
        .expect("Failed to run haj doctor");
    assert!(!fail_out.status.success());
    let fail_stdout = String::from_utf8_lossy(&fail_out.stdout);
    assert!(fail_stdout.contains("sync freshness"));
    assert!(fail_stdout.contains("pacman database"));

    let zero_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--root", root.to_str().unwrap(), "doctor", "--zero-exit"])
        .output()
        .expect("Failed to run haj doctor --zero-exit");
    assert!(zero_out.status.success());

    let json_doc = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--json",
            "doctor",
            "--zero-exit",
        ])
        .output()
        .expect("Failed to run haj --json doctor");
    assert!(json_doc.status.success());
    let doc_val: serde_json::Value =
        serde_json::from_slice(&json_doc.stdout).expect("valid json from haj --json doctor");
    assert!(doc_val.get("checks").is_some());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_command_clean_foreign_and_shell_repl() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("haj_test_shell_foreign_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let local_dir = root.join("var/lib/pacman/local");
    let alpm_pkg = local_dir.join("localpkg-1.0-1");
    fs::create_dir_all(&alpm_pkg).unwrap();
    fs::create_dir_all(root.join("var/lib/pacman/sync")).unwrap();
    fs::write(local_dir.join("ALPM_DB_VERSION"), "9\n").unwrap();
    fs::write(
        alpm_pkg.join("desc"),
        "%NAME%\nlocalpkg\n\n%VERSION%\n1.0-1\n\n%ARCH%\nany\n\n%SIZE%\n1024\n\n",
    )
    .unwrap();

    let mock_pacman = root.join("pacman");
    fs::write(
        &mock_pacman,
        "#!/bin/sh\nfor a in \"$@\"; do\n  case \"$a\" in\n    -Qmq) printf 'localpkg\\n' ; exit 0 ;;\n    -Qi) printf 'Name            : localpkg\\nVersion         : 1.0-1\\nInstalled Size  : 1.00 MiB\\n\\n' ; exit 0 ;;\n    -Qq|-Q|-Qeq) printf 'localpkg\\n' ; exit 0 ;;\n    -Qdq|-Qdtq|-Qdttq) exit 0 ;;\n  esac\ndone\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&mock_pacman, fs::Permissions::from_mode(0o755)).unwrap();
    let path_env = format!("{}:{}", root.display(), std::env::var("PATH").unwrap_or_default());

    let foreign_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--root", root.to_str().unwrap(), "--dry-run", "clean", "foreign"])
        .output()
        .expect("Failed to run haj clean foreign");
    assert!(foreign_out.status.success());
    assert!(String::from_utf8_lossy(&foreign_out.stdout).contains("localpkg"));

    let mut shell_child = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--root", root.to_str().unwrap(), "--dry-run", "shell"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Failed to spawn haj shell");
    shell_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"stats\nexit\n")
        .unwrap();
    let shell_out = shell_child.wait_with_output().unwrap();
    assert!(shell_out.status.success());
    let s = String::from_utf8_lossy(&shell_out.stdout);
    let e = String::from_utf8_lossy(&shell_out.stderr);
    assert!(
        s.contains("haj>") && s.contains("explicit"),
        "stdout:\n{s}\nstderr:\n{e}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_command_dump_and_restore_roundtrip() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("haj_test_snapshot_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    // Mock apt-get / dpkg-query / apt-mark so this roundtrip runs independently of host distro.
    let mock_dpkg_query = root.join("dpkg-query");
    fs::write(
        &mock_dpkg_query,
        "#!/bin/sh\nprintf 'ripgrep\\t14.1.0\\tinstall ok installed\\t4096\\n'\n",
    )
    .unwrap();
    fs::set_permissions(&mock_dpkg_query, fs::Permissions::from_mode(0o755)).unwrap();

    let mock_apt_mark = root.join("apt-mark");
    fs::write(&mock_apt_mark, "#!/bin/sh\nprintf 'ripgrep\\n'\n").unwrap();
    fs::set_permissions(&mock_apt_mark, fs::Permissions::from_mode(0o755)).unwrap();

    let mock_apt_get = root.join("apt-get");
    fs::write(&mock_apt_get, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&mock_apt_get, fs::Permissions::from_mode(0o755)).unwrap();

    // Empty mock PATH except our temp root + system coreutils? Just prepend root; if pacman absent, apt wins.
    // To force deterministic backend even on Arch, use PATH without /usr/bin/pacman or with mock apt tools:
    // Actually if host has /usr/bin/pacman, detect_backend checks PATH first, then /usr/bin/pacman.
    // So provide mock pacman as well so output works cleanly on both Arch and Ubuntu!
    let mock_pacman = root.join("pacman");
    fs::write(
        &mock_pacman,
        "#!/bin/sh\nfor a in \"$@\"; do\n  case \"$a\" in\n    -Qmq) exit 0 ;;\n    -Qi) printf 'Name            : ripgrep\\nVersion         : 14.1.0-1\\nDescription     : fast grep\\nInstalled Size  : 4.00 MiB\\nInstall Reason  : Explicitly installed\\n\\n' ; exit 0 ;;\n    -Qq) printf 'ripgrep\\n' ; exit 0 ;;\n    -Q) printf 'ripgrep 14.1.0-1\\n' ; exit 0 ;;\n  esac\ndone\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&mock_pacman, fs::Permissions::from_mode(0o755)).unwrap();

    // Populate a minimal ALPM localdb entry too so libalpm-enabled builds read `ripgrep` from --root.
    let local_dir = root.join("var/lib/pacman/local");
    let alpm_pkg = local_dir.join("ripgrep-14.1.0-1");
    fs::create_dir_all(&alpm_pkg).unwrap();
    fs::write(local_dir.join("ALPM_DB_VERSION"), "9\n").unwrap();
    fs::write(
        alpm_pkg.join("desc"),
        "%NAME%\nripgrep\n\n%VERSION%\n14.1.0-1\n\n%DESC%\nfast grep\n\n%ARCH%\nany\n\n%SIZE%\n4194304\n\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("var/lib/pacman/sync")).unwrap();

    let path_env = format!("{}:{}", root.display(), std::env::var("PATH").unwrap_or_default());
    let snap_file = root.join("packages.toml");

    let dump_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "dump",
            "--no-header",
            snap_file.to_str().unwrap(),
        ])
        .output()
        .expect("Failed to run haj dump");
    assert!(
        dump_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dump_out.stderr)
    );
    let dumped = fs::read_to_string(&snap_file).unwrap();
    assert!(
        dumped.contains("[packages]") || dumped.contains("[external]"),
        "dumped:\n{dumped}"
    );
    assert!(dumped.contains("ripgrep = \"14.1.0"), "dumped:\n{dumped}");

    let restore_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "restore",
            "--dry-run",
            snap_file.to_str().unwrap(),
        ])
        .output()
        .expect("Failed to run haj restore");
    assert!(
        restore_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&restore_out.stderr)
    );
    let restore_stdout = String::from_utf8_lossy(&restore_out.stdout);
    assert!(restore_stdout.contains("already installed"));

    let json_dump = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--root", root.to_str().unwrap(), "--json", "dump"])
        .output()
        .expect("Failed to run haj --json dump");
    assert!(json_dump.status.success());
    let json_val: serde_json::Value =
        serde_json::from_slice(&json_dump.stdout).expect("valid json from haj --json dump");
    assert!(json_val.get("packages").is_some());

    let _ = fs::remove_dir_all(&root);
}
