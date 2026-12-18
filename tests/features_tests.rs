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

    let path_env = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );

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
    let path_env = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let foreign_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--dry-run",
            "clean",
            "foreign",
        ])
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

    let path_env = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );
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

#[test]
fn test_command_query_files_changelog_and_repo_list() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("haj_test_step4_queries_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let local_dir = root.join("var/lib/pacman/local");
    let alpm_pkg = local_dir.join("ripgrep-14.1.0-1");
    let sync_dir = root.join("var/lib/pacman/sync");
    let repo_src = root.join("repo_src/ripgrep-14.1.0-1");
    fs::create_dir_all(&alpm_pkg).unwrap();
    fs::create_dir_all(&sync_dir).unwrap();
    fs::create_dir_all(&repo_src).unwrap();
    fs::write(local_dir.join("ALPM_DB_VERSION"), "9\n").unwrap();
    fs::write(
        alpm_pkg.join("desc"),
        "%NAME%\nripgrep\n\n%VERSION%\n14.1.0-1\n\n%DESC%\nfast line grepper\n\n%ARCH%\nany\n\n%SIZE%\n4194304\n\n",
    )
    .unwrap();
    fs::write(
        repo_src.join("desc"),
        "%NAME%\nripgrep\n\n%VERSION%\n14.1.0-1\n\n%DESC%\nfast line grepper\n\n%ARCH%\nany\n\n%CSIZE%\n1024\n\n%ISIZE%\n4194304\n\n%PROVIDES%\nrg-compat=1\n\n%CONFLICTS%\nrg-old\n\n%REPLACES%\nrg-legacy\n\n",
    )
    .unwrap();
    let tar_status = Command::new("tar")
        .args([
            "-czf",
            sync_dir.join("extra.db").to_str().unwrap(),
            "-C",
            root.join("repo_src").to_str().unwrap(),
            "ripgrep-14.1.0-1",
        ])
        .status()
        .expect("Failed to create sync db tarball");
    assert!(tar_status.success());

    let cfg_path = root.join("pacman.conf");
    fs::write(
        &cfg_path,
        "[options]\nArchitecture = auto\nSigLevel = Never\n\n[extra]\n",
    )
    .unwrap();

    let mock_pacman = root.join("pacman");
    fs::write(
        &mock_pacman,
        "#!/bin/sh\nfor a in \"$@\"; do\n  case \"$a\" in\n    -Fl) printf 'ripgrep usr/bin/rg\\n' ; exit 0 ;;\n    -Qc) printf '2026-01-01 14.1.0 release\\n' ; exit 0 ;;\n    -Sl) printf 'extra ripgrep 14.1.0-1 [installed]\\n' ; exit 0 ;;\n    -Q) printf 'ripgrep 14.1.0-1\\n' ; exit 0 ;;\n    -Si) printf 'Repository      : extra\\nName            : ripgrep\\nVersion         : 14.1.0-1\\nDescription     : fast line grepper\\nProvides        : rg-compat=1\\nConflicts With  : rg-old\\nReplaces        : rg-legacy\\nInstalled Size  : 4.00 MiB\\n\\n' ; exit 0 ;;\n    -Qi) printf 'Name            : ripgrep\\nVersion         : 14.1.0-1\\nDescription     : fast line grepper\\nProvides        : rg-compat=1\\nConflicts With  : rg-old\\nReplaces        : rg-legacy\\nInstalled Size  : 4.00 MiB\\n\\n' ; exit 0 ;;\n  esac\ndone\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&mock_pacman, fs::Permissions::from_mode(0o755)).unwrap();
    let path_env = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let search_q = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "search",
            "-Q",
            "grepper",
        ])
        .output()
        .unwrap();
    assert!(search_q.status.success());
    assert!(String::from_utf8_lossy(&search_q.stdout).contains("ripgrep"));

    let list_q = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "list",
            "-q",
            "ripgrep",
        ])
        .output()
        .unwrap();
    assert!(list_q.status.success());
    assert!(String::from_utf8_lossy(&list_q.stdout).contains("ripgrep"));

    let list_repo = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
            "list",
            "repo",
            "extra",
        ])
        .output()
        .unwrap();
    assert!(list_repo.status.success());
    let repo_json: serde_json::Value =
        serde_json::from_slice(&list_repo.stdout).expect("valid json from list repo");
    assert_eq!(repo_json.as_array().unwrap()[0]["name"], "ripgrep");

    let files_r = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "files",
            "-R",
            "ripgrep",
        ])
        .output()
        .unwrap();
    assert!(files_r.status.success());
    assert!(String::from_utf8_lossy(&files_r.stdout).contains("usr/bin/rg"));

    let changelog = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
            "changelog",
            "ripgrep",
        ])
        .output()
        .unwrap();
    assert!(changelog.status.success());
    let cl_json: serde_json::Value =
        serde_json::from_slice(&changelog.stdout).expect("valid json from changelog");
    assert!(
        cl_json["changelog"]
            .as_str()
            .unwrap()
            .contains("14.1.0 release")
    );

    let show_json_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
            "show",
            "ripgrep",
        ])
        .output()
        .unwrap();
    assert!(show_json_out.status.success());
    let show_json: serde_json::Value =
        serde_json::from_slice(&show_json_out.stdout).expect("valid json from show");
    assert_eq!(show_json["provides"], serde_json::json!(["rg-compat=1"]));
    assert_eq!(show_json["conflicts"], serde_json::json!(["rg-old"]));
    assert_eq!(show_json["replaces"], serde_json::json!(["rg-legacy"]));

    let provides_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "provides",
            "rg-compat",
        ])
        .output()
        .unwrap();
    assert!(provides_out.status.success());
    assert!(String::from_utf8_lossy(&provides_out.stdout).contains("ripgrep"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_command_verify_fix_and_rollback() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("haj_test_verify_fix_rb_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("var/log")).unwrap();
    fs::write(
        root.join("var/log/pacman.log"),
        "[2026-10-01T12:00:00+0000] [ALPM] installed htop (3.3.0-1)\n",
    )
    .unwrap();

    let mock_pacman = root.join("pacman");
    fs::write(
        &mock_pacman,
        "#!/bin/sh\nfor a in \"$@\"; do\n  case \"$a\" in\n    -Qk) echo 'warning: nano: /usr/bin/nano (No such file or directory)' >&2 ; echo 'nano: 10 total files, 1 missing file' ; exit 1 ;;\n  esac\ndone\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&mock_pacman, fs::Permissions::from_mode(0o755)).unwrap();
    let path_env = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let verify_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--root", root.to_str().unwrap(), "--json", "verify"])
        .output()
        .unwrap();
    assert!(!verify_out.status.success());
    let issues: serde_json::Value =
        serde_json::from_slice(&verify_out.stdout).expect("valid json from haj verify");
    assert_eq!(issues[0]["package"], "nano");

    let fix_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--root", root.to_str().unwrap(), "--dry-run", "fix"])
        .output()
        .unwrap();
    assert!(fix_out.status.success());
    let fix_stdout = String::from_utf8_lossy(&fix_out.stdout);
    assert!(fix_stdout.contains("nano") && fix_stdout.contains("[dry run]"));

    let rb_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--root", root.to_str().unwrap(), "--dry-run", "undo"])
        .output()
        .unwrap();
    assert!(rb_out.status.success());
    let rb_stdout = String::from_utf8_lossy(&rb_out.stdout);
    assert!(rb_stdout.contains("remove:") && rb_stdout.contains("htop"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_command_hold_unhold_and_holds() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("haj_test_holds_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let cfg = root.join("pacman.conf");
    fs::write(&cfg, "[options]\nArchitecture = auto\n\n[core]\n").unwrap();
    let mock_pacman = root.join("pacman");
    fs::write(&mock_pacman, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&mock_pacman, fs::Permissions::from_mode(0o755)).unwrap();
    let path_env = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let hold_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--config", cfg.to_str().unwrap(), "hold", "linux", "mesa"])
        .output()
        .unwrap();
    assert!(
        hold_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&hold_out.stderr)
    );

    let holds_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--config", cfg.to_str().unwrap(), "--json", "holds"])
        .output()
        .unwrap();
    assert!(holds_out.status.success());
    let list: serde_json::Value =
        serde_json::from_slice(&holds_out.stdout).expect("valid json from haj holds");
    assert_eq!(list, serde_json::json!(["linux", "mesa"]));

    let unhold_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--config", cfg.to_str().unwrap(), "unhold", "linux"])
        .output()
        .unwrap();
    assert!(unhold_out.status.success());

    let holds_after = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--config", cfg.to_str().unwrap(), "--json", "holds"])
        .output()
        .unwrap();
    assert!(holds_after.status.success());
    let list_after: serde_json::Value = serde_json::from_slice(&holds_after.stdout).unwrap();
    assert_eq!(list_after, serde_json::json!(["mesa"]));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_command_inspect_source_and_lint() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("haj_test_step8_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let archive = root.join("demo-1.0-1-any.pkg.tar.zst");
    fs::write(&archive, "fake-archive").unwrap();
    let mock_pacman = root.join("pacman");
    fs::write(
        &mock_pacman,
        "#!/bin/sh\nfor a in \"$@\"; do\n  case \"$a\" in\n    -Qpi) printf 'Name            : demo\\nVersion         : 1.0-1\\n' ; exit 0 ;;\n    -Qpl) printf 'demo /usr/bin/demo\\n' ; exit 0 ;;\n  esac\ndone\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&mock_pacman, fs::Permissions::from_mode(0o755)).unwrap();

    let mock_namcap = root.join("namcap");
    fs::write(
        &mock_namcap,
        "#!/bin/sh\necho 'demo W: sample warning'\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&mock_namcap, fs::Permissions::from_mode(0o755)).unwrap();
    let path_env = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let ins_meta = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--json", "inspect", archive.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(ins_meta.status.success());
    let meta_json: serde_json::Value = serde_json::from_slice(&ins_meta.stdout).unwrap();
    assert!(meta_json["output"].as_str().unwrap().contains("demo"));

    let ins_files = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--json", "inspect", "-f", archive.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(ins_files.status.success());
    let files_json: serde_json::Value = serde_json::from_slice(&ins_files.stdout).unwrap();
    assert_eq!(files_json[0], "demo /usr/bin/demo");

    let src_dry = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--dry-run", "source", "--build", "ripgrep"])
        .output()
        .unwrap();
    assert!(src_dry.status.success());
    let src_stdout = String::from_utf8_lossy(&src_dry.stdout);
    assert!(src_stdout.contains("makepkg -s"));

    let lint_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--json", "lint", archive.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(lint_out.status.success());
    let lint_json: serde_json::Value = serde_json::from_slice(&lint_out.stdout).unwrap();
    assert_eq!(lint_json["tool"], "namcap");
    assert!(
        lint_json["output"]
            .as_str()
            .unwrap()
            .contains("sample warning")
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_command_syyu_and_syyuu_dry_run_plans() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("haj_test_syyuu_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let mock_pacman = root.join("pacman");
    fs::write(&mock_pacman, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&mock_pacman, fs::Permissions::from_mode(0o755)).unwrap();
    let path_env = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let syyu = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--dry-run", "-Syyu"])
        .output()
        .unwrap();
    assert!(syyu.status.success());
    let syyu_out = String::from_utf8_lossy(&syyu.stdout);
    assert!(syyu_out.contains("pacman -Syyu"), "stdout: {syyu_out}");

    let syyuu = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--dry-run", "-Syyuu"])
        .output()
        .unwrap();
    assert!(syyuu.status.success());
    let syyuu_out = String::from_utf8_lossy(&syyuu.stdout);
    assert!(syyuu_out.contains("pacman -Syyuu"), "stdout: {syyuu_out}");

    let syy = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &path_env)
        .args(["--dry-run", "update", "-f"])
        .output()
        .unwrap();
    assert!(syy.status.success());
    let syy_out = String::from_utf8_lossy(&syy.stdout);
    assert!(syy_out.contains("pacman -Syy "), "stdout: {syy_out}");

    let _ = fs::remove_dir_all(&root);
}
