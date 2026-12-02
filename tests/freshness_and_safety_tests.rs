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

#[test]
fn test_freshness_missing_db() {
    let root_path = setup_temp_root("missing_db");

    // Create necessary sync dir
    let sync_dir = root_path.join("var/lib/pacman/sync");
    fs::create_dir_all(&sync_dir).unwrap();

    let mut path_env = std::env::var("PATH").unwrap_or_default();
    path_env = format!("{}:{}", root_path.display(), path_env);

    let fake_sudo = root_path.join("sudo");
    fs::write(&fake_sudo, "#!/bin/sh\necho \"fake sudo\"\nexit 0").unwrap();
    std::process::Command::new("chmod")
        .args(["+x", fake_sudo.to_str().unwrap()])
        .status()
        .unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_haj"))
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

    let fake_sudo = root_path.join("sudo");
    fs::write(&fake_sudo, "#!/bin/sh\necho \"fake sudo\"\nexit 0").unwrap();
    std::process::Command::new("chmod")
        .args(["+x", fake_sudo.to_str().unwrap()])
        .status()
        .unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_haj"))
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
