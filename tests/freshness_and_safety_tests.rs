use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn setup_temp_root(test_name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("haj_test_{}", test_name));
    if path.exists() {
        fs::remove_dir_all(&path).unwrap();
    }
    fs::create_dir_all(&path).unwrap();
    path
}

fn install_mock_bin(dir: &std::path::Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn test_freshness_missing_db() {
    let root_path = setup_temp_root("missing_db");

    // Create necessary sync dir
    let sync_dir = root_path.join("var/lib/pacman/sync");
    fs::create_dir_all(&sync_dir).unwrap();

    let mut path_env = std::env::var("PATH").unwrap_or_default();
    path_env = format!("{}:{}", root_path.display(), path_env);

    // Prepend mock pacman & sudo so this pacman freshness test stays independent of host distro.
    install_mock_bin(
        &root_path,
        "sudo",
        "#!/bin/sh\necho \"fake sudo\"\nexit 0\n",
    );
    install_mock_bin(&root_path, "pacman", "#!/bin/sh\nexit 0\n");

    let child = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("HOME", &root_path)
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", path_env)
        .arg("--root")
        .arg(&root_path)
        .arg("--noconfirm")
        .arg("search")
        .arg("dummy_pkg")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(stdout.contains("package databases are missing."));
}

#[test]
fn test_freshness_stale_db() {
    let root_path = setup_temp_root("stale_db");

    let sync_dir = root_path.join("var/lib/pacman/sync");
    fs::create_dir_all(&sync_dir).unwrap();

    let db_path = sync_dir.join("core.db");
    fs::write(&db_path, "dummy data").unwrap();

    // Set file mtime to 8 days ago using touch
    let _ = Command::new("touch")
        .arg("-d")
        .arg("8 days ago")
        .arg(&db_path)
        .status()
        .unwrap();

    let mut path_env = std::env::var("PATH").unwrap_or_default();
    path_env = format!("{}:{}", root_path.display(), path_env);

    install_mock_bin(
        &root_path,
        "sudo",
        "#!/bin/sh\necho \"fake sudo\"\nexit 0\n",
    );
    install_mock_bin(&root_path, "pacman", "#!/bin/sh\nexit 0\n");

    let child = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("HOME", &root_path)
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", path_env)
        .arg("--root")
        .arg(&root_path)
        .arg("--noconfirm")
        .arg("search")
        .arg("dummy_pkg")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(stdout.contains("package databases are stale (older than 7 days)."));
}

fn find_bin_in_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
    })
}

fn link_system_bins_without(dst: &std::path::Path, excluded: &[&str]) {
    fs::create_dir_all(dst).unwrap();
    let mut seen = std::collections::HashSet::new();
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    if excluded.contains(&name_str.as_ref()) || !seen.insert(name.clone()) {
                        continue;
                    }
                    let src = entry.path();
                    if src.is_file() {
                        let _ = std::os::unix::fs::symlink(&src, dst.join(&name));
                    }
                }
            }
        }
    }
}

fn write_repo_db(tar_path: &std::path::Path, staging_dir: &std::path::Path, name: &str, ver: &str) {
    let entry = staging_dir.join(format!("{name}-{ver}"));
    fs::create_dir_all(&entry).unwrap();
    fs::write(
        entry.join("desc"),
        format!("%FILENAME%\n{name}-{ver}-any.pkg.tar.zst\n\n%NAME%\n{name}\n\n%VERSION%\n{ver}\n\n%ARCH%\nany\n"),
    )
    .unwrap();
    let status = Command::new("tar")
        .args([
            "-czf",
            tar_path.to_str().unwrap(),
            "-C",
            staging_dir.to_str().unwrap(),
            &format!("{name}-{ver}"),
        ])
        .status()
        .unwrap();
    assert!(status.success(), "tar failed to create synthetic repo db");
}

fn setup_synthetic_local_db(sys_root: &std::path::Path, name: &str, ver: &str) {
    let local_dir = sys_root.join("var/lib/pacman/local");
    let local_pkg = local_dir.join(format!("{name}-{ver}"));
    let sync_dir = sys_root.join("var/lib/pacman/sync");
    fs::create_dir_all(&local_pkg).unwrap();
    fs::create_dir_all(&sync_dir).unwrap();
    fs::write(local_dir.join("ALPM_DB_VERSION"), "9\n").unwrap();
    fs::write(
        local_pkg.join("desc"),
        format!("%NAME%\n{name}\n\n%VERSION%\n{ver}\n\n%ARCH%\nany\n"),
    )
    .unwrap();
}

#[test]
fn test_upgrade_syncs_scratch_repo_without_checkupdates() {
    if find_bin_in_path("pacman-conf").is_none() || find_bin_in_path("tar").is_none() {
        return;
    }

    let root = setup_temp_root("upgrade_scratch_sync");
    let sys_root = root.join("root");
    let sync_dir = sys_root.join("var/lib/pacman/sync");
    let repo_dir = root.join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    setup_synthetic_local_db(&sys_root, "foo", "1.0-1");

    // Live sync DB only knows about 1.0-1 (stale), while remote repo serves 2.0-1.
    let stale_stage = root.join("stage_stale");
    let live_stage = root.join("stage_live");
    let live_db = sync_dir.join("testrepo.db");
    let remote_db = repo_dir.join("testrepo.db");
    write_repo_db(&live_db, &stale_stage, "foo", "1.0-1");
    write_repo_db(&remote_db, &live_stage, "foo", "2.0-1");
    let live_db_before = fs::read(&live_db).unwrap();

    let conf = root.join("pacman.conf");
    fs::write(
        &conf,
        format!(
            "[options]\nRootDir = {}\nDBPath = {}\nArchitecture = auto\nSigLevel = Never\n\n[testrepo]\nSigLevel = Never\nServer = file://{}\n",
            sys_root.display(),
            sys_root.join("var/lib/pacman").display(),
            repo_dir.display(),
        ),
    )
    .unwrap();

    let fake_bin = root.join("bin");
    link_system_bins_without(&fake_bin, &["checkupdates", "fakeroot"]);

    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("PATH", &fake_bin)
        .args([
            "--root",
            sys_root.to_str().unwrap(),
            "--config",
            conf.to_str().unwrap(),
            "--repo",
            "--dry-run",
            "upgrade",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "haj upgrade dry-run failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        !stdout.contains("system is fully up to date!"),
        "upgrade falsely reported up-to-date:\nstdout:\n{stdout}"
    );

    if cfg!(feature = "pacman") {
        assert!(
            stdout.contains("foo") && stdout.contains("1.0-1") && stdout.contains("2.0-1"),
            "expected synced foo 1.0-1 -> 2.0-1 upgrade:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    } else {
        let previewed =
            stdout.contains("foo") && stdout.contains("1.0-1") && stdout.contains("2.0-1");
        let direct_fallback = stderr.contains("proceeding directly via 'pacman -Syu'")
            && stdout.contains("pacman -Syu");
        assert!(
            previewed || direct_fallback,
            "expected synced upgrade or explicit pacman -Syu fallback:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }

    // Scratch sync must never mutate the live sync DB prior to confirmed upgrade.
    assert_eq!(fs::read(&live_db).unwrap(), live_db_before);
}

#[test]
fn test_upgrade_reports_sync_failure_instead_of_up_to_date() {
    if find_bin_in_path("pacman-conf").is_none() || find_bin_in_path("tar").is_none() {
        return;
    }

    let root = setup_temp_root("upgrade_sync_failure");
    let sys_root = root.join("root");
    let sync_dir = sys_root.join("var/lib/pacman/sync");
    setup_synthetic_local_db(&sys_root, "foo", "1.0-1");
    let stale_stage = root.join("stage_stale");
    write_repo_db(&sync_dir.join("testrepo.db"), &stale_stage, "foo", "1.0-1");

    let conf = root.join("pacman.conf");
    fs::write(
        &conf,
        format!(
            "[options]\nRootDir = {}\nDBPath = {}\nArchitecture = auto\nSigLevel = Never\n\n[testrepo]\nSigLevel = Never\nServer = file://{}\n",
            sys_root.display(),
            sys_root.join("var/lib/pacman").display(),
            root.join("missing_mirror").display(),
        ),
    )
    .unwrap();

    // With default feature (libalpm) OR with checkupdates/fakeroot available, a broken mirror must fail cleanly.
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .args([
            "--root",
            sys_root.to_str().unwrap(),
            "--config",
            conf.to_str().unwrap(),
            "--repo",
            "--noconfirm",
            "--dry-run",
            "upgrade",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stdout.contains("system is fully up to date!"),
        "broken sync must never report up-to-date:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    if cfg!(feature = "pacman") || find_bin_in_path("fakeroot").is_some() {
        assert!(
            !output.status.success() && stderr.contains("failed to sync package databases"),
            "expected sync failure error:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
}

#[test]
fn test_freshness_missing_configured_repo_db() {
    if !cfg!(feature = "pacman") && find_bin_in_path("pacman-conf").is_none() {
        return;
    }

    let root = setup_temp_root("missing_configured_repo");
    let sys_root = root.join("root");
    let sync_dir = sys_root.join("var/lib/pacman/sync");
    let stage = root.join("stage");
    setup_synthetic_local_db(&sys_root, "bash", "5.2-1");
    write_repo_db(&sync_dir.join("core.db"), &stage, "bash", "5.2-1");

    let conf = root.join("pacman.conf");
    fs::write(
        &conf,
        format!(
            "[options]\nRootDir = {}\nDBPath = {}\nArchitecture = auto\nSigLevel = Never\n\n[core]\nSigLevel = Never\nServer = file://{}\n\n[arch4edu]\nSigLevel = Never\nServer = file://{}\n",
            sys_root.display(),
            sys_root.join("var/lib/pacman").display(),
            root.join("mirror_core").display(),
            root.join("mirror_arch4edu").display(),
        ),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .args([
            "--root",
            sys_root.to_str().unwrap(),
            "--config",
            conf.to_str().unwrap(),
            "--noconfirm",
            "--repo",
            "search",
            "dummy_pkg",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("missing database file(s) for configured repo(s): arch4edu"),
        "expected missing configured repo warning:\nstdout:\n{stdout}"
    );

    let stage2 = root.join("stage2");
    write_repo_db(&sync_dir.join("arch4edu.db"), &stage2, "edu-pkg", "1.0-1");
    let synced_output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .args([
            "--root",
            sys_root.to_str().unwrap(),
            "--config",
            conf.to_str().unwrap(),
            "--noconfirm",
            "--repo",
            "search",
            "dummy_pkg",
        ])
        .output()
        .unwrap();
    let synced_stdout = String::from_utf8_lossy(&synced_output.stdout);
    assert!(
        !synced_stdout.contains("missing") && !synced_stdout.contains("stale"),
        "expected no freshness warning when all repo DBs exist:\nstdout:\n{synced_stdout}"
    );
}

#[cfg(unix)]
#[test]
fn test_freshness_prompts_and_syncs_in_pty() {
    use std::ffi::{CStr, c_char, c_int};
    use std::fs::OpenOptions;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    if !cfg!(feature = "pacman") && find_bin_in_path("pacman-conf").is_none() {
        return;
    }

    unsafe extern "C" {
        fn grantpt(fd: c_int) -> c_int;
        fn unlockpt(fd: c_int) -> c_int;
        fn ptsname(fd: c_int) -> *const c_char;
        fn setsid() -> c_int;
    }

    let master = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/ptmx")
        .expect("open /dev/ptmx");
    let fd = master.as_raw_fd();
    let slave_path = unsafe {
        assert_eq!(grantpt(fd), 0);
        assert_eq!(unlockpt(fd), 0);
        CStr::from_ptr(ptsname(fd)).to_string_lossy().into_owned()
    };
    let slave = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(0o400)
        .open(&slave_path)
        .expect("open pty slave");

    let root = setup_temp_root("prompt_sync_pty");
    let sys_root = root.join("root");
    let sync_dir = sys_root.join("var/lib/pacman/sync");
    let stage = root.join("stage");
    setup_synthetic_local_db(&sys_root, "bash", "5.2-1");
    write_repo_db(&sync_dir.join("core.db"), &stage, "bash", "5.2-1");

    let conf = root.join("pacman.conf");
    fs::write(
        &conf,
        format!(
            "[options]\nRootDir = {}\nDBPath = {}\nArchitecture = auto\nSigLevel = Never\n\n[core]\nSigLevel = Never\nServer = file://{}\n\n[arch4edu]\nSigLevel = Never\nServer = file://{}\n",
            sys_root.display(),
            sys_root.join("var/lib/pacman").display(),
            root.join("mirror_core").display(),
            root.join("mirror_arch4edu").display(),
        ),
    )
    .unwrap();

    let bin_dir = root.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let sync_log = root.join("sync.log");
    let fake_sudo = bin_dir.join("sudo");
    fs::write(
        &fake_sudo,
        "#!/bin/sh\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    -n|-v) shift ;;\n    --) shift; break ;;\n    *) break ;;\n  esac\ndone\n[ $# -eq 0 ] && exit 0\nexec \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&fake_sudo, fs::Permissions::from_mode(0o755)).unwrap();

    let fake_pacman = bin_dir.join("pacman");
    fs::write(
        &fake_pacman,
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"-Sy\" ]; then\n    printf '%s\\n' \"$*\" >> \"{}\"\n    cp \"{}\" \"{}\"\n    exit 0\n  fi\ndone\nexec /usr/bin/pacman \"$@\"\n",
            sync_log.display(),
            sync_dir.join("core.db").display(),
            sync_dir.join("arch4edu.db").display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_pacman, fs::Permissions::from_mode(0o755)).unwrap();

    let path_env = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut master_write = master.try_clone().unwrap();
    let mut master_read = master;
    let slave_in = slave.try_clone().unwrap();
    let slave_out = slave.try_clone().unwrap();

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_haj"));
    cmd.env("HOME", &root)
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", path_env)
        .args([
            "--root",
            sys_root.to_str().unwrap(),
            "--config",
            conf.to_str().unwrap(),
            "--repo",
            "search",
            "dummy_pkg",
        ])
        .stdin(Stdio::from(slave_in))
        .stdout(Stdio::from(slave_out))
        .stderr(Stdio::from(slave));
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            Ok(())
        });
    }

    let mut child = cmd.spawn().expect("spawn haj in pty");
    drop(cmd);

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = master_read.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let mut captured = Vec::new();
    let prompt_deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_prompt = false;
    while Instant::now() < prompt_deadline {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(40)) {
            captured.extend_from_slice(&chunk);
            if String::from_utf8_lossy(&captured).contains("sync package databases now?") {
                saw_prompt = true;
                break;
            }
        }
    }
    assert!(
        saw_prompt,
        "expected sync prompt in PTY:\n{}",
        String::from_utf8_lossy(&captured)
    );

    master_write.write_all(b"y").unwrap();
    master_write.flush().unwrap();

    let wait_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        while let Ok(chunk) = rx.try_recv() {
            captured.extend_from_slice(&chunk);
        }
        if let Some(status) = child.try_wait().unwrap() {
            while let Ok(chunk) = rx.try_recv() {
                captured.extend_from_slice(&chunk);
            }
            assert!(
                status.success(),
                "haj exited with {status}:\n{}",
                String::from_utf8_lossy(&captured)
            );
            break;
        }
        assert!(
            Instant::now() < wait_deadline,
            "haj did not finish after sync confirm"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(master_write);

    let logged = fs::read_to_string(&sync_log).expect("sync log should exist");
    assert!(
        logged.contains("-Sy"),
        "expected -Sy in pacman args: {logged}"
    );
    assert!(
        sync_dir.join("arch4edu.db").exists(),
        "expected fake sync to populate arch4edu.db"
    );
}
