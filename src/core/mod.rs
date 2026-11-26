#[cfg(feature = "pacman")]
pub mod alpm_init;
pub mod aur;
pub mod cache;
#[cfg(feature = "pacman")]
pub mod conflicts;
pub mod downgrade;
pub mod history;
pub mod package;
pub mod pacman;
pub mod process;
pub mod ui;

#[cfg(feature = "pacman")]
use alpm::Alpm;
#[allow(unused_imports)]
use anyhow::Result;
use crossterm::style::Stylize;
use std::process::Stdio;
use tokio::process::Command;

pub const PRIVILEGE_CANDIDATES: &[&str] = &["sudo", "doas", "run0", "pkexec"];

pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

fn binary_in_path(bin: &str) -> bool {
    let path = std::path::Path::new(bin);
    if path.is_absolute() || bin.contains('/') {
        return path.is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file()))
}

pub fn select_privilege_cmd(
    env_override: Option<&str>,
    configured: Option<&str>,
    has_bin: impl Fn(&str) -> bool,
) -> String {
    if let Some(cmd) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return cmd.to_string();
    }
    if let Some(cmd) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        return cmd.to_string();
    }
    PRIVILEGE_CANDIDATES
        .iter()
        .find(|&&c| has_bin(c))
        .copied()
        .unwrap_or("sudo")
        .to_string()
}

/// Resolves privilege escalation command (`HAJ_PRIVILEGE_CMD` -> config -> PATH fallback).
pub fn resolve_privilege_cmd() -> String {
    let env_val = std::env::var("HAJ_PRIVILEGE_CMD").ok();
    let cfg = crate::config::load_config();
    select_privilege_cmd(
        env_val.as_deref(),
        cfg.general.privilege_cmd.as_deref(),
        binary_in_path,
    )
}

pub fn priv_bin_name(cmd: &str) -> &str {
    std::path::Path::new(cmd)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cmd)
}

/// Builds `(program, args)` to execute `executable args...`, escalating when not root.
pub fn build_privileged_invocation(
    priv_cmd: &str,
    executable: &str,
    args: &[String],
    env: &[(String, String)],
) -> (String, Vec<String>) {
    if is_root() {
        return (executable.to_string(), args.to_vec());
    }
    let mut final_args = Vec::with_capacity(args.len() + env.len() + 2);
    if !env.is_empty() {
        // `sudo` supports inline `K=V`; `doas`/`run0`/`pkexec` need `env K=V`.
        if priv_bin_name(priv_cmd) != "sudo" {
            final_args.push("env".to_string());
        }
        for (k, v) in env {
            final_args.push(format!("{k}={v}"));
        }
    }
    final_args.push(executable.to_string());
    final_args.extend(args.iter().cloned());
    (priv_cmd.to_string(), final_args)
}

pub fn format_dry_run_prefix(requires_root: bool) -> String {
    if !requires_root || is_root() {
        String::new()
    } else {
        format!("{} ", resolve_privilege_cmd())
    }
}

pub fn pre_auth_sync() -> anyhow::Result<()> {
    if is_root() {
        return Ok(());
    }
    let priv_cmd = resolve_privilege_cmd();
    let ok = match priv_bin_name(&priv_cmd) {
        "sudo" => std::process::Command::new(&priv_cmd)
            .arg("-v")
            .status()?
            .success(),
        "doas" => std::process::Command::new(&priv_cmd)
            .arg("true")
            .status()?
            .success(),
        // `run0` / `pkexec` prompt at invocation via polkit.
        _ => true,
    };
    if !ok {
        anyhow::bail!("{priv_cmd} authentication failed or was cancelled.");
    }
    Ok(())
}

pub async fn refresh_privilege_ticket() {
    if is_root() {
        return;
    }
    let priv_cmd = resolve_privilege_cmd();
    match priv_bin_name(&priv_cmd) {
        "sudo" => {
            let _ = Command::new(&priv_cmd).args(["-n", "-v"]).status().await;
        }
        "doas" => {
            let _ = Command::new(&priv_cmd).args(["-n", "true"]).status().await;
        }
        _ => {}
    }
}

pub async fn ensure_sudo() -> anyhow::Result<()> {
    if is_root() {
        return Ok(());
    }

    let priv_cmd = resolve_privilege_cmd();
    match priv_bin_name(&priv_cmd) {
        "sudo" => {
            let check = Command::new(&priv_cmd)
                .args(["-n", "-v"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await?;

            if !check.success() {
                println!("{} haj demands elevated privileges.", "::".blue().bold());
                let auth = Command::new(&priv_cmd).arg("-v").status().await?;
                if !auth.success() {
                    anyhow::bail!("authentication failed or aborted.");
                }
            }
        }
        "doas" => {
            let check = Command::new(&priv_cmd)
                .args(["-n", "true"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await?;

            if !check.success() {
                println!("{} haj demands elevated privileges.", "::".blue().bold());
                let auth = Command::new(&priv_cmd).arg("true").status().await?;
                if !auth.success() {
                    anyhow::bail!("authentication failed or aborted.");
                }
            }
        }
        _ => {}
    }

    Ok(())
}

#[allow(dead_code)]
pub fn manage_pacnew_files() -> anyhow::Result<()> {
    println!("{} launching pacdiff...", "::".blue());

    let priv_cmd = resolve_privilege_cmd();
    let (prog, args) = build_privileged_invocation(&priv_cmd, "pacdiff", &[], &[]);
    let mut child = std::process::Command::new(&prog)
        .args(&args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| {
            anyhow::anyhow!("failed to launch pacdiff. is pacman-contrib installed? ({e})")
        })?;

    let status = child
        .wait()
        .map_err(|e| anyhow::anyhow!("failed to wait on pacdiff: {e}"))?;

    if status.success() {
        println!("{} pacnew management complete.", "✓".green());
    } else {
        println!("{} pacnew management aborted or failed.", "✗".red());
    }

    Ok(())
}

#[cfg(feature = "pacman")]
pub struct InstallSummary {
    pub name: String,
    pub version: String,
    pub download_size_mb: f64,
    pub install_size_mb: f64,
}

#[cfg(feature = "pacman")]
pub fn get_install_summaries(alpm: &Alpm, targets: &[String]) -> Result<Vec<InstallSummary>> {
    let mut summaries = Vec::new();

    for target in targets {
        let mut found = false;

        for db in alpm.syncdbs() {
            if let Ok(pkg) = db.pkg(target.as_str()) {
                summaries.push(InstallSummary {
                    name: pkg.name().to_string(),
                    version: pkg.version().to_string(),
                    download_size_mb: pkg.download_size() as f64 / 1024.0 / 1024.0,
                    install_size_mb: pkg.isize() as f64 / 1024.0 / 1024.0,
                });
                found = true;
                break;
            }
        }

        if !found {
            anyhow::bail!("package '{target}' not found in any repository.");
        }
    }

    Ok(summaries)
}

#[cfg(test)]
mod privilege_tests {
    use super::*;

    #[test]
    fn test_select_privilege_cmd_priority() {
        assert_eq!(
            select_privilege_cmd(Some("doas"), Some("run0"), |_| true),
            "doas"
        );
        assert_eq!(select_privilege_cmd(None, Some("run0"), |_| true), "run0");
        assert_eq!(
            select_privilege_cmd(Some("   "), None, |bin| bin == "doas"),
            "doas"
        );
        assert_eq!(
            select_privilege_cmd(None, None, |bin| bin == "pkexec"),
            "pkexec"
        );
        assert_eq!(select_privilege_cmd(None, None, |_| false), "sudo");
    }

    #[test]
    fn test_build_privileged_invocation_env_handling() {
        if is_root() {
            return;
        }
        let args = vec!["install".into(), "-y".into(), "htop".into()];
        let env = vec![("LC_ALL".into(), "C.UTF-8".into())];

        let (prog_sudo, args_sudo) = build_privileged_invocation("sudo", "apt-get", &args, &env);
        assert_eq!(prog_sudo, "sudo");
        assert_eq!(
            args_sudo,
            vec!["LC_ALL=C.UTF-8", "apt-get", "install", "-y", "htop"]
        );

        let (prog_doas, args_doas) =
            build_privileged_invocation("/usr/bin/doas", "apt-get", &args, &env);
        assert_eq!(prog_doas, "/usr/bin/doas");
        assert_eq!(
            args_doas,
            vec!["env", "LC_ALL=C.UTF-8", "apt-get", "install", "-y", "htop"]
        );
    }
}
