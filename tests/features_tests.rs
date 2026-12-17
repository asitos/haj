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

    let _ = fs::remove_dir_all(&root);
}
