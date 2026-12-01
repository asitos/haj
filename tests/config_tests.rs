use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn setup_temp_home(test_name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("haj_config_test_{}", test_name));
    if path.exists() {
        fs::remove_dir_all(&path).unwrap();
    }
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn test_config_missing_home() {
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["completions", "bash"])
        .output()
        .expect("Failed to execute haj");

    assert!(
        output.status.success(),
        "haj should not crash if HOME and XDG_CONFIG_HOME are missing"
    );
}

#[test]
fn test_config_generates_haj_toml_at_home_and_xdg() {
    let home = setup_temp_home("generate_home");
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .args(["completions", "bash"])
        .output()
        .expect("Failed to execute haj");
    assert!(output.status.success());

    let home_cfg = home.join(".config/haj/haj.toml");
    assert!(home_cfg.exists(), "expected ~/.config/haj/haj.toml");
    let body = fs::read_to_string(&home_cfg).unwrap();
    assert!(body.contains("[general]"));
    assert!(body.contains("[colors]"));
    assert!(body.contains("theme = \"default\""));
    assert!(body.contains("# only used when theme = \"custom\""));
    assert!(body.contains("# accent = \"cyan\""));

    let custom_xdg = home.join("custom_xdg");
    let xdg_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &custom_xdg)
        .args(["completions", "bash"])
        .output()
        .expect("Failed to execute haj");
    assert!(xdg_out.status.success());
    assert!(
        custom_xdg.join("haj/haj.toml").exists(),
        "expected $XDG_CONFIG_HOME/haj/haj.toml"
    );

    let empty_xdg_home = setup_temp_home("empty_xdg");
    let empty_xdg_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("HOME", &empty_xdg_home)
        .env("XDG_CONFIG_HOME", "")
        .args(["completions", "bash"])
        .output()
        .expect("Failed to execute haj");
    assert!(empty_xdg_out.status.success());
    assert!(empty_xdg_home.join(".config/haj/haj.toml").exists());

    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&empty_xdg_home);
}

#[test]
fn test_config_invalid_toml() {
    let home = setup_temp_home("invalid_toml");
    let config_dir = home.join(".config").join("haj");
    fs::create_dir_all(&config_dir).unwrap();

    let config_path = config_dir.join("haj.toml");
    fs::write(&config_path, "invalid toml syntax = {[").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .args(["completions", "bash"])
        .output()
        .expect("Failed to execute haj");

    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("failed to parse"),
        "Expected parse warning in stderr, got: {stderr}"
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn test_config_load_custom_and_legacy_fallback() {
    let home = setup_temp_home("custom_config");
    let config_dir = home.join(".config").join("haj");
    fs::create_dir_all(&config_dir).unwrap();

    let config_path = config_dir.join("haj.toml");
    fs::write(
        &config_path,
        "[general]\naur_only = true\n[colors]\ntheme = \"custom\"\naccent = \"#8bd5ca\"\n",
    )
    .unwrap();

    let _output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .arg("install")
        .arg("--dry-run")
        .arg("dummy_pkg")
        .output()
        .expect("Failed to execute haj");

    let legacy_home = setup_temp_home("legacy_config");
    let legacy_dir = legacy_home.join(".config").join("haj");
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(
        legacy_dir.join("config.toml"),
        "[general]\nverbose = true\n",
    )
    .unwrap();

    let legacy_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .env("HOME", &legacy_home)
        .env_remove("XDG_CONFIG_HOME")
        .args(["completions", "bash"])
        .output()
        .expect("Failed to execute haj");
    assert!(legacy_out.status.success());
    assert!(!legacy_dir.join("haj.toml").exists());

    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&legacy_home);
}
