pub mod parser;
use crate::backend::traits::{
    BackendError, Capabilities, CommandPlan, ConflictInfo, ExternalResolution, HistoryEntry,
    InstallSummary, LogEntry, PackageManager, SystemStats, TxOptions,
};
use crate::core::package::PackageModel;
use async_trait::async_trait;
use std::process::Stdio;

pub fn handle_apt_error(code: i32, msg: String) -> BackendError {
    if msg.contains("lock-frontend")
        || msg.contains("/var/lib/apt/lists/lock")
        || msg.contains("/var/lib/dpkg/lock")
        || msg.contains("Could not get lock")
    {
        BackendError::ExecutionError(
            code,
            "Package manager is locked by another process".to_string(),
        )
    } else {
        BackendError::ExecutionError(code, msg)
    }
}

use tokio::process::Command;

fn apt_locale_env(noninteractive: bool) -> Vec<(String, String)> {
    let mut env = vec![("LC_ALL".to_string(), "C.UTF-8".to_string())];
    if noninteractive {
        env.push(("DEBIAN_FRONTEND".to_string(), "noninteractive".to_string()));
    }
    env
}

fn apt_plan(exec: &str, args: Vec<String>, requires_root: bool) -> CommandPlan {
    CommandPlan::new(exec, args, requires_root).with_env(apt_locale_env(requires_root))
}

fn apply_apt_opts(args: &mut Vec<String>, opts: &TxOptions) {
    if let Some(ref cfg) = opts.config {
        args.push("-c".to_string());
        args.push(cfg.clone());
    }
    if let Some(ref root) = opts.root {
        args.push("-o".to_string());
        args.push(format!("RootDir={root}"));
    }
}

pub struct AptBackend;

#[async_trait]
impl PackageManager for AptBackend {
    fn name(&self) -> &'static str {
        "apt"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            supports_external: false,
            supports_downgrade: true,
            supports_interactive_downgrade: false,
            supports_groups: false,
            supports_config_merge: false,
        }
    }

    async fn search(&self, query: &str) -> Result<Vec<PackageModel>, BackendError> {
        let output = Command::new("apt-cache")
            .arg("search")
            .arg("--names-only")
            .arg(query)
            .stdout(Stdio::piped())
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_apt_cache_search(&stdout))
    }

    async fn info(&self, package: &str) -> Result<Option<PackageModel>, BackendError> {
        let output = Command::new("apt-cache")
            .arg("show")
            .arg(package)
            .stdout(Stdio::piped())
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;

        if !output.status.success() {
            return Ok(None);
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_apt_cache_show(&stdout, package))
    }

    async fn list_installed(&self) -> Result<Vec<PackageModel>, BackendError> {
        let output = Command::new("dpkg-query")
            .arg("-W")
            .arg("-f=${binary:Package}\t${Version}\t${Status}\n")
            .stdout(Stdio::piped())
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;

        if !output.status.success() {
            return Err(crate::backend::apt::handle_apt_error(
                output.status.code().unwrap_or(1),
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_dpkg_query_list(&stdout))
    }

    async fn get_all_packages(&self) -> Result<(Vec<PackageModel>, usize, usize), BackendError> {
        let installed = self.list_installed().await?;
        let count = installed.len();
        Ok((installed, count, 0))
    }

    async fn get_install_summaries(
        &self,
        packages: &[&str],
    ) -> Result<Vec<InstallSummary>, BackendError> {
        let mut cmd = Command::new("apt-get");
        cmd.arg("install").arg("-s").arg("-V");
        for pkg in packages {
            cmd.arg(pkg);
        }
        let output = cmd
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let _stdout = String::from_utf8_lossy(&output.stdout);

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_apt_get_install_dry_run(&stdout))
    }

    async fn detect_conflicts(
        &self,
        _packages: &[&str],
    ) -> Result<Vec<ConflictInfo>, BackendError> {
        Ok(Vec::new()) // Mock for now
    }

    async fn resolve_external(
        &self,
        _packages: &[&str],
    ) -> Result<ExternalResolution, BackendError> {
        Ok(ExternalResolution {
            packages: Vec::new(),
        })
    }

    async fn build_external_package(
        &self,
        _package: &str,
        _verbose: bool,
    ) -> Result<std::path::PathBuf, BackendError> {
        Err(BackendError::ExecutionError(
            1,
            "AUR not supported by APT".to_string(),
        ))
    }

    fn build_install(&self, packages: &[&str]) -> Result<CommandPlan, BackendError> {
        self.build_install_with_opts(
            packages,
            &TxOptions {
                noconfirm: true,
                ..Default::default()
            },
        )
    }

    fn build_install_with_opts(
        &self,
        packages: &[&str],
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["install".to_string()];
        if opts.noconfirm {
            args.push("-y".to_string());
        }
        apply_apt_opts(&mut args, opts);
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_remove(&self, packages: &[&str]) -> Result<CommandPlan, BackendError> {
        self.build_remove_with_opts(
            packages,
            &TxOptions {
                noconfirm: true,
                ..Default::default()
            },
        )
    }

    fn build_remove_with_opts(
        &self,
        packages: &[&str],
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["remove".to_string()];
        if opts.noconfirm {
            args.push("-y".to_string());
        }
        apply_apt_opts(&mut args, opts);
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_update(&self) -> Result<CommandPlan, BackendError> {
        self.build_update_with_opts(&TxOptions::default())
    }

    fn build_update_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["update".to_string()];
        apply_apt_opts(&mut args, opts);
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_upgrade(&self) -> Result<CommandPlan, BackendError> {
        self.build_upgrade_with_opts(&TxOptions {
            noconfirm: true,
            ..Default::default()
        })
    }

    fn build_upgrade_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["upgrade".to_string()];
        if opts.noconfirm {
            args.push("-y".to_string());
        }
        apply_apt_opts(&mut args, opts);
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_install_local(&self, path: &std::path::Path) -> Result<CommandPlan, BackendError> {
        self.build_install_local_with_opts(
            path,
            &TxOptions {
                noconfirm: true,
                ..Default::default()
            },
        )
    }

    fn build_install_local_with_opts(
        &self,
        path: &std::path::Path,
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["install".to_string()];
        if opts.noconfirm {
            args.push("-y".to_string());
        }
        apply_apt_opts(&mut args, opts);
        args.push(path.to_string_lossy().to_string());
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_fetch(&self, packages: &[&str]) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["download".to_string()];
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(CommandPlan::new("apt-get", args, false).with_env(apt_locale_env(false)))
    }

    fn build_clean(&self) -> Result<CommandPlan, BackendError> {
        Ok(apt_plan("apt-get", vec!["clean".to_string()], true))
    }

    fn build_clean_orphans(&self) -> Result<CommandPlan, BackendError> {
        Ok(apt_plan(
            "apt-get",
            vec!["autoremove".to_string(), "-y".to_string()],
            true,
        ))
    }

    fn build_mark_explicit(&self, package: &str) -> Result<CommandPlan, BackendError> {
        Ok(CommandPlan::new(
            "apt-mark",
            vec!["manual".to_string(), package.to_string()],
            true,
        ))
    }

    fn build_mark_dependency(&self, package: &str) -> Result<CommandPlan, BackendError> {
        Ok(CommandPlan::new(
            "apt-mark",
            vec!["auto".to_string(), package.to_string()],
            true,
        ))
    }

    fn build_downgrade(&self, package: &str, version: &str) -> Result<CommandPlan, BackendError> {
        Ok(apt_plan(
            "apt-get",
            vec![
                "install".to_string(),
                "-y".to_string(),
                format!("{}={}", package, version),
            ],
            true,
        ))
    }

    fn locate_empty_hint(&self) -> Option<&'static str> {
        Some("you may need to update file index via 'apt-file update'")
    }

    fn build_interactive_downgrade(&self, _package: &str) -> Result<CommandPlan, BackendError> {
        Err(BackendError::NotSupported(
            "apt does not support interactive downgrades".into(),
        ))
    }

    async fn get_orphan_count(&self) -> Result<usize, BackendError> {
        let output = Command::new("apt-get")
            .arg("-s")
            .arg("autoremove")
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut count = 0;
        let mut in_rem = false;
        for line in stdout.lines() {
            if line.starts_with("The following packages will be REMOVED:") {
                in_rem = true;
            } else if line.starts_with("0 upgraded") {
                in_rem = false;
            } else if in_rem && line.starts_with("  ") {
                count += line.split_whitespace().count();
            }
        }
        Ok(count)
    }

    async fn owns_file(&self, path: &str) -> Result<Option<PackageModel>, BackendError> {
        let output = Command::new("dpkg")
            .arg("-S")
            .arg(path)
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Some(pkg) = stdout.split(':').next() {
                return self.info(pkg).await;
            }
        }
        Ok(None)
    }

    async fn list_files(&self, package: &str) -> Result<Vec<String>, BackendError> {
        let output = Command::new("dpkg")
            .arg("-L")
            .arg(package)
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().map(|s| s.to_string()).collect())
    }

    async fn locate_file(&self, query: &str) -> Result<Vec<String>, BackendError> {
        let output = Command::new("apt-file")
            .arg("search")
            .arg(query)
            .output()
            .await
            .map_err(|_| BackendError::NotSupported("apt-file is not installed".into()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().map(|s| s.to_string()).collect())
    }

    async fn list_group_or_meta(&self, _name: &str) -> Result<Vec<PackageModel>, BackendError> {
        Err(BackendError::NotSupported(
            "Package groups not supported by apt".into(),
        ))
    }

    async fn get_history(&self, _limit: usize) -> Result<Vec<HistoryEntry>, BackendError> {
        // Implement parsing of /var/log/apt/history.log
        Ok(Vec::new())
    }

    async fn get_log(&self, lines: usize) -> Result<Vec<LogEntry>, BackendError> {
        let output = Command::new("tail")
            .args(["-n", &lines.to_string(), "/var/log/apt/term.log"])
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
            .map(|s| LogEntry {
                timestamp: "".into(),
                message: s.to_string(),
            })
            .collect())
    }

    async fn get_stats(&self) -> Result<SystemStats, BackendError> {
        let explicit = Command::new("apt-mark")
            .arg("showmanual")
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let auto = Command::new("apt-mark")
            .arg("showauto")
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let explicit_count = String::from_utf8_lossy(&explicit.stdout).lines().count();
        let auto_count = String::from_utf8_lossy(&auto.stdout).lines().count();
        Ok(SystemStats {
            explicit: explicit_count,
            dependencies: auto_count,
            total: explicit_count + auto_count,
        })
    }
}

impl AptBackend {
    pub fn new() -> Result<Self, BackendError> {
        Ok(Self)
    }
}
