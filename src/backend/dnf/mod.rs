pub mod parser;

use crate::backend::traits::{
    BackendError, Capabilities, CommandPlan, ConflictInfo, ExternalResolution, HistoryEntry,
    InstallSummary, LogEntry, PackageDetails, PackageManager, SystemStats, TxOptions, VerifyIssue,
};
use crate::core::package::PackageModel;
use async_trait::async_trait;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command;

pub struct DnfBackend {
    exec: &'static str,
    is_dnf5: bool,
    pub root: Option<String>,
    pub config: Option<String>,
}

impl DnfBackend {
    pub fn new() -> Result<Self, BackendError> {
        Self::with_paths(None, None)
    }

    pub fn with_paths(root: Option<String>, config: Option<String>) -> Result<Self, BackendError> {
        let has_dnf5_bin =
            crate::core::binary_in_path("dnf5") || Path::new("/usr/bin/dnf5").exists();
        let version_stdout = std::process::Command::new(if has_dnf5_bin { "dnf5" } else { "dnf" })
            .arg("--version")
            .env("LC_ALL", "C.UTF-8")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let (exec, is_dnf5) = parser::detect_dnf_flavor(has_dnf5_bin, &version_stdout);
        Ok(Self {
            exec,
            is_dnf5,
            root,
            config,
        })
    }

    fn merge_opts(&self, opts: Option<&TxOptions>) -> TxOptions {
        TxOptions::merged_with_paths(opts, self.root.as_deref(), self.config.as_deref())
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(self.exec);
        c.env("LC_ALL", "C.UTF-8").stdout(Stdio::piped());
        if let Some(ref cfg) = self.config {
            c.args(["-c", cfg]);
        }
        if let Some(ref root) = self.root {
            c.arg(format!("--installroot={root}"));
        }
        c
    }

    fn rpm_cmd(&self) -> Command {
        let mut c = Command::new("rpm");
        c.env("LC_ALL", "C.UTF-8").stdout(Stdio::piped());
        if let Some(ref root) = self.root {
            c.args(["--root", root]);
        }
        c
    }

    fn dnf_plan(
        &self,
        mut args: Vec<String>,
        opts: Option<&TxOptions>,
        requires_root: bool,
    ) -> CommandPlan {
        let merged = self.merge_opts(opts);
        if merged.noconfirm && !args.iter().any(|a| a == "-y" || a == "--assumeyes") {
            args.push("-y".to_string());
        }
        if let Some(ref cfg) = merged.config {
            args.push("-c".to_string());
            args.push(cfg.clone());
        }
        if let Some(ref root) = merged.root {
            args.push(format!("--installroot={root}"));
        }
        if !merged.ignore.is_empty() {
            args.push(format!("--exclude={}", merged.ignore.join(",")));
        }
        CommandPlan::new(self.exec, args, requires_root)
            .with_env(vec![("LC_ALL".to_string(), "C.UTF-8".to_string())])
    }

    async fn installed_rpm_map(&self) -> Result<HashMap<String, PackageModel>, BackendError> {
        let output = self
            .rpm_cmd()
            .args([
                "-qa",
                "--queryformat",
                "%{NAME}\t%{EPOCH}:%{VERSION}-%{RELEASE}\t%{SIZE}\t%{SUMMARY}\n",
            ])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;

        if !output.status.success() {
            return Err(BackendError::ExecutionError(
                output.status.code().unwrap_or(1),
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_rpm_qa(&stdout)
            .into_iter()
            .map(|p| (p.name.clone(), p))
            .collect())
    }

    async fn userinstalled_set(&self) -> HashSet<String> {
        let Ok(out) = self
            .cmd()
            .args(["-q", "repoquery", "--userinstalled", "--qf", "%{name}\n"])
            .output()
            .await
        else {
            return HashSet::new();
        };
        if !out.status.success() {
            return HashSet::new();
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }

    async fn query_repo_packages(
        &self,
        pattern: &str,
        installed: &HashSet<String>,
    ) -> Result<Vec<PackageModel>, BackendError> {
        let qf = if self.is_dnf5 {
            "%{name}\t%{evr}\t%{reponame}\t%{installsize}\t%{summary}\n"
        } else {
            "%{name}\t%{epoch}:%{version}-%{release}\t%{reponame}\t%{size}\t%{summary}\n"
        };
        let output = self
            .cmd()
            .args(["-q", "repoquery", "--qf", qf, pattern])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !output.status.success() {
            return Err(BackendError::ExecutionError(
                output.status.code().unwrap_or(1),
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_dnf4_repoquery(&stdout, installed))
    }
}

#[async_trait]
impl PackageManager for DnfBackend {
    fn name(&self) -> &'static str {
        "dnf"
    }

    fn catalog_scope(&self) -> String {
        crate::backend::traits::scoped_catalog_key(
            "dnf",
            self.root.as_deref(),
            self.config.as_deref(),
        )
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            supports_external: false,
            supports_downgrade: true,
            supports_interactive_downgrade: true,
            supports_groups: true,
            supports_config_merge: false,
        }
    }

    async fn search(&self, query: &str) -> Result<Vec<PackageModel>, BackendError> {
        let installed_map = self.installed_rpm_map().await.unwrap_or_default();
        let installed_names: HashSet<String> = installed_map.keys().cloned().collect();
        let pattern = format!("*{query}*");
        self.query_repo_packages(&pattern, &installed_names).await
    }

    async fn info(&self, package: &str) -> Result<Option<PackageModel>, BackendError> {
        Ok(self.details(package).await?.map(|d| d.package))
    }

    async fn details(&self, package: &str) -> Result<Option<PackageDetails>, BackendError> {
        let (dnf_res, rpm_q, rpm_req, rpm_rdep, user_set) = tokio::join!(
            self.cmd().args(["info", package]).output(),
            self.rpm_cmd()
                .args([
                    "-q",
                    "--queryformat",
                    "%{NAME}\t%{EPOCH}:%{VERSION}-%{RELEASE}\t%{SIZE}\t%{SUMMARY}\n",
                    package,
                ])
                .output(),
            self.rpm_cmd().args(["-q", "--requires", package]).output(),
            self.rpm_cmd()
                .args(["-q", "--whatrequires", package])
                .output(),
            self.userinstalled_set(),
        );

        let mut details = if let Ok(out) = dnf_res
            && out.status.success()
        {
            let stdout = String::from_utf8_lossy(&out.stdout);
            parser::parse_dnf_info_details(&stdout, package)
        } else {
            None
        };

        if let Ok(out) = rpm_q
            && out.status.success()
        {
            let parsed = parser::parse_rpm_qa(&String::from_utf8_lossy(&out.stdout));
            if let Some(inst) = parsed.into_iter().next() {
                let d = details.get_or_insert_with(|| PackageDetails {
                    package: inst.clone(),
                    ..Default::default()
                });
                d.package.is_installed = true;
                d.package.version = inst.version;
                if d.package.size_mb == 0.0 {
                    d.package.size_mb = inst.size_mb;
                }
                d.install_reason = Some(
                    if user_set.contains(&d.package.name) {
                        "Explicitly installed"
                    } else {
                        "Installed as a dependency"
                    }
                    .to_string(),
                );
            }
        }

        if let Some(ref mut d) = details {
            if d.depends.is_empty()
                && let Ok(req) = rpm_req
                && req.status.success()
            {
                d.depends = String::from_utf8_lossy(&req.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.starts_with("rpmlib("))
                    .map(str::to_string)
                    .collect();
            }
            if let Ok(rdep) = rpm_rdep
                && rdep.status.success()
            {
                d.required_by = String::from_utf8_lossy(&rdep.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.starts_with("no package requires"))
                    .map(str::to_string)
                    .collect();
            }
        }

        Ok(details)
    }

    async fn list_installed(&self) -> Result<Vec<PackageModel>, BackendError> {
        Ok(self.installed_rpm_map().await?.into_values().collect())
    }

    async fn list_installed_filtered(
        &self,
        explicit: bool,
        deps: bool,
        _foreign: bool,
    ) -> Result<Vec<PackageModel>, BackendError> {
        let mut pkgs = self.list_installed().await?;
        if explicit || deps {
            let manual = self.userinstalled_set().await;
            if explicit && !deps {
                pkgs.retain(|p| manual.contains(&p.name));
            } else if deps && !explicit && !manual.is_empty() {
                pkgs.retain(|p| !manual.contains(&p.name));
            }
        }
        pkgs.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(pkgs)
    }

    async fn get_all_packages(&self) -> Result<(Vec<PackageModel>, usize, usize), BackendError> {
        let (inst_res, updates_res) =
            tokio::join!(self.installed_rpm_map(), self.check_native_updates());
        let map = inst_res?;
        let installed_count = map.len();
        let updates = updates_res.unwrap_or_default();
        let updates_count = updates.len();
        let installed_names: HashSet<String> = map.keys().cloned().collect();
        let available = self
            .query_repo_packages("*", &installed_names)
            .await
            .unwrap_or_default();
        let all = parser::merge_dnf_catalog(available, map, &updates);
        Ok((all, installed_count, updates_count))
    }

    async fn get_install_summaries(
        &self,
        packages: &[&str],
    ) -> Result<Vec<InstallSummary>, BackendError> {
        let mut args = vec!["install", "--assumeno"];
        args.extend_from_slice(packages);
        let output = self
            .cmd()
            .args(&args)
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let (summaries, _) = parser::parse_dnf_transaction_preview(&stdout);
        if summaries.is_empty() && !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() {
                return Err(BackendError::ExecutionError(
                    output.status.code().unwrap_or(1),
                    stderr.trim().to_string(),
                ));
            }
        }
        Ok(summaries)
    }

    async fn detect_conflicts(&self, packages: &[&str]) -> Result<Vec<ConflictInfo>, BackendError> {
        let mut args = vec!["install", "--assumeno"];
        args.extend_from_slice(packages);
        let output = self
            .cmd()
            .args(&args)
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let (summaries, conflicts) = parser::parse_dnf_transaction_preview(&stdout);
        if summaries.is_empty() && conflicts.is_empty() && !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() {
                return Err(BackendError::ExecutionError(
                    output.status.code().unwrap_or(1),
                    stderr.trim().to_string(),
                ));
            }
        }
        Ok(conflicts)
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
        Err(BackendError::NotSupported(
            "AUR builds are not supported by dnf".to_string(),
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
        let sub = if opts.reinstall {
            "reinstall"
        } else {
            "install"
        };
        let mut args = vec![sub.to_string()];
        if let Some(ref rel) = opts.target_release {
            args.push(format!("--releasever={rel}"));
        }
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(self.dnf_plan(args, Some(opts), true))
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
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(self.dnf_plan(args, Some(opts), true))
    }

    fn build_update(&self) -> Result<CommandPlan, BackendError> {
        self.build_update_with_opts(&TxOptions::default())
    }

    fn build_update_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["makecache".to_string()];
        if opts.force_sync {
            args.push("--refresh".to_string());
        }
        Ok(self.dnf_plan(args, Some(opts), true))
    }

    fn build_upgrade(&self) -> Result<CommandPlan, BackendError> {
        self.build_upgrade_with_opts(&TxOptions {
            noconfirm: true,
            ..Default::default()
        })
    }

    fn build_upgrade_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let sub = if opts.full_upgrade {
            "distro-sync"
        } else {
            "upgrade"
        };
        let mut args = vec![sub.to_string()];
        if let Some(ref rel) = opts.target_release {
            args.push(format!("--releasever={rel}"));
        }
        Ok(self.dnf_plan(args, Some(opts), true))
    }

    fn build_install_local(&self, path: &Path) -> Result<CommandPlan, BackendError> {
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
        path: &Path,
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        Ok(self.dnf_plan(
            vec!["install".to_string(), path.to_string_lossy().to_string()],
            Some(opts),
            true,
        ))
    }

    fn build_downgrade(&self, package: &str, version: &str) -> Result<CommandPlan, BackendError> {
        self.build_downgrade_with_opts(
            package,
            version,
            &TxOptions {
                noconfirm: true,
                ..Default::default()
            },
        )
    }

    fn build_downgrade_with_opts(
        &self,
        package: &str,
        version: &str,
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        Ok(self.dnf_plan(
            vec!["downgrade".to_string(), format!("{package}-{version}")],
            Some(opts),
            true,
        ))
    }

    fn build_interactive_downgrade(&self, package: &str) -> Result<CommandPlan, BackendError> {
        Ok(self
            .dnf_plan(
                vec!["downgrade".to_string(), package.to_string()],
                None,
                true,
            )
            .with_interactive(true))
    }

    async fn list_group_or_meta(&self, name: &str) -> Result<Vec<PackageModel>, BackendError> {
        let (out, inst_map) = tokio::join!(
            self.cmd().args(["group", "info", name]).output(),
            self.installed_rpm_map()
        );
        let output = out.map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !output.status.success() {
            return Err(BackendError::NotFound(format!("group '{name}' not found")));
        }
        let installed: HashSet<String> = inst_map
            .map(|m| m.into_keys().collect())
            .unwrap_or_default();
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_dnf_group_info(&stdout, &installed))
    }

    async fn list_groups(&self) -> Result<Vec<(String, Vec<String>)>, BackendError> {
        let output = self
            .cmd()
            .args(["group", "list"])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_dnf_group_list(&stdout))
    }

    async fn get_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, BackendError> {
        let output = self
            .cmd()
            .args(["history", "list"])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_dnf_history_list(&stdout, limit))
    }

    async fn get_log(&self, lines: usize) -> Result<Vec<LogEntry>, BackendError> {
        for raw_path in [
            "/var/log/dnf.rpm.log",
            "/var/log/dnf5.log",
            "/var/log/dnf.log",
        ] {
            let path = crate::backend::traits::rooted_path(self.root.as_deref(), raw_path);
            if let Ok(content) = tokio::fs::read_to_string(&path).await {
                return Ok(parser::parse_dnf_rpm_log(&content, lines));
            }
        }
        Ok(Vec::new())
    }

    async fn get_stats(&self) -> Result<SystemStats, BackendError> {
        let (all, explicit) = tokio::join!(self.installed_rpm_map(), self.userinstalled_set());
        let total = all.map(|m| m.len()).unwrap_or(0);
        let exp_count = explicit.len().min(total);
        Ok(SystemStats {
            explicit: exp_count,
            dependencies: total.saturating_sub(exp_count),
            total,
        })
    }

    async fn get_orphan_count(&self) -> Result<usize, BackendError> {
        Ok(self.list_orphans().await?.len())
    }

    async fn list_orphans(&self) -> Result<Vec<PackageModel>, BackendError> {
        let (auto_res, inst_res) = tokio::join!(
            self.cmd().args(["autoremove", "--assumeno"]).output(),
            self.installed_rpm_map()
        );
        let output = auto_res.map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        let inst = inst_res.unwrap_or_default();
        let names = parser::parse_dnf_autoremove_preview(&String::from_utf8_lossy(&output.stdout));
        Ok(names
            .into_iter()
            .map(|name| {
                inst.get(&name).cloned().unwrap_or(PackageModel {
                    name,
                    version: "Unknown".to_string(),
                    repo: "local".to_string(),
                    is_installed: true,
                    ..Default::default()
                })
            })
            .collect())
    }

    async fn owns_file(&self, path: &str) -> Result<Option<PackageModel>, BackendError> {
        let output = self
            .rpm_cmd()
            .args(["-qf", "--queryformat", "%{NAME}\n", path])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if output.status.success() {
            let pkg = String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if !pkg.is_empty() {
                return self.info(&pkg).await;
            }
        }
        Ok(None)
    }

    async fn list_files(&self, package: &str) -> Result<Vec<String>, BackendError> {
        let output = self
            .rpm_cmd()
            .args(["-ql", package])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !output.status.success() {
            return Err(BackendError::NotFound(format!(
                "package '{package}' not installed"
            )));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().map(str::to_string).collect())
    }

    async fn list_remote_files(&self, package: &str) -> Result<Vec<String>, BackendError> {
        let output = self
            .cmd()
            .args(["repoquery", "-l", package])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !output.status.success() {
            return Err(BackendError::ExecutionError(
                output.status.code().unwrap_or(1),
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().map(str::to_string).collect())
    }

    async fn get_changelog(&self, package: &str) -> Result<String, BackendError> {
        let output = self
            .cmd()
            .args(["changelog", package])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !output.status.success() {
            return Err(BackendError::ExecutionError(
                output.status.code().unwrap_or(1),
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn list_repo_packages(&self, repo: &str) -> Result<Vec<PackageModel>, BackendError> {
        let inst = self.installed_rpm_map().await.unwrap_or_default();
        let installed_names: HashSet<String> = inst.keys().cloned().collect();
        let out = self
            .cmd()
            .args([
                "repoquery",
                "--repo",
                repo,
                "--qf",
                "%{name}\t%{epoch}:%{version}-%{release}\t%{reponame}\t%{size}\t%{summary}\n",
            ])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !out.status.success() {
            return Ok(Vec::new());
        }
        Ok(parser::parse_dnf4_repoquery(
            &String::from_utf8_lossy(&out.stdout),
            &installed_names,
        ))
    }

    async fn what_provides(&self, capability: &str) -> Result<Vec<PackageModel>, BackendError> {
        let inst = self.installed_rpm_map().await.unwrap_or_default();
        let installed_names: HashSet<String> = inst.keys().cloned().collect();
        let out = self
            .cmd()
            .args([
                "repoquery",
                "--whatprovides",
                capability,
                "--qf",
                "%{name}\t%{epoch}:%{version}-%{release}\t%{reponame}\t%{size}\t%{summary}\n",
            ])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !out.status.success() {
            return Ok(Vec::new());
        }
        Ok(parser::parse_dnf4_repoquery(
            &String::from_utf8_lossy(&out.stdout),
            &installed_names,
        ))
    }

    async fn verify_packages(
        &self,
        package: Option<&str>,
        _thorough: bool,
    ) -> Result<Vec<VerifyIssue>, BackendError> {
        let mut cmd = self.rpm_cmd();
        if let Some(pkg) = package {
            cmd.args(["-V", pkg]);
        } else {
            cmd.arg("-Va");
        }
        let out = cmd
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        let issues = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| VerifyIssue {
                package: package.unwrap_or("").to_string(),
                detail: l.trim().to_string(),
            })
            .collect();
        Ok(issues)
    }

    fn build_fix(&self, opts: &TxOptions) -> Result<Vec<CommandPlan>, BackendError> {
        let mut args = vec!["check".to_string()];
        if opts.noconfirm {
            args.push("-y".to_string());
        }
        Ok(vec![CommandPlan::new(self.exec, args, false)])
    }

    fn build_rollback_plans(
        &self,
        _steps: usize,
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        let mut args = vec![
            "history".to_string(),
            "undo".to_string(),
            "last".to_string(),
        ];
        if opts.noconfirm {
            args.push("-y".to_string());
        }
        Ok(vec![CommandPlan::new(self.exec, args, true)])
    }

    async fn list_holds(&self) -> Result<Vec<String>, BackendError> {
        let conf_path =
            crate::backend::traits::rooted_path(self.root.as_deref(), "/etc/dnf/dnf.conf");
        let Ok(raw) = std::fs::read_to_string(&conf_path) else {
            return Ok(Vec::new());
        };
        let mut holds = Vec::new();
        for line in raw.lines() {
            let t = line.trim();
            if let Some((k, v)) = t.split_once('=')
                && k.trim() == "exclude"
            {
                holds.extend(
                    v.split(|c: char| c.is_whitespace() || c == ',')
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                );
            }
        }
        holds.sort();
        holds.dedup();
        Ok(holds)
    }

    async fn apply_hold(
        &self,
        packages: &[&str],
        hold: bool,
        opts: &TxOptions,
        dry_run: bool,
        verbose: bool,
    ) -> Result<(), BackendError> {
        let eff_root = opts.root.as_deref().or(self.root.as_deref());
        let conf_path = crate::backend::traits::rooted_path(eff_root, "/etc/dnf/dnf.conf");
        let existing = std::fs::read_to_string(&conf_path).unwrap_or_default();
        let updated = crate::backend::traits::update_ini_list_key(
            &existing, "main", "exclude", packages, hold,
        );
        if updated == existing {
            return Ok(());
        }
        crate::backend::traits::write_config_with_priv(&conf_path, &updated, dry_run, verbose).await
    }

    fn build_inspect_archive(
        &self,
        archive: &Path,
        files: bool,
        extract_dir: Option<&Path>,
    ) -> Result<CommandPlan, BackendError> {
        let archive_str = archive.to_string_lossy().to_string();
        if let Some(dir) = extract_dir {
            return Ok(CommandPlan::new(
                "bsdtar",
                vec![
                    "-xf".into(),
                    archive_str,
                    "-C".into(),
                    dir.to_string_lossy().to_string(),
                ],
                false,
            ));
        }
        let flag = if files { "-qpl" } else { "-qpi" };
        Ok(CommandPlan::new(
            "rpm",
            vec![flag.into(), archive_str],
            false,
        ))
    }

    fn build_source_plans(
        &self,
        package: &str,
        build_deps: bool,
        build: bool,
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        let mut plans = Vec::new();
        if build_deps {
            let mut bd = vec!["builddep".to_string()];
            if opts.noconfirm {
                bd.push("-y".to_string());
            }
            bd.push(package.to_string());
            plans.push(CommandPlan::new(self.exec, bd, true));
        }
        if !build_deps || build {
            plans.push(CommandPlan::new(
                self.exec,
                vec!["download".into(), "--source".into(), package.into()],
                false,
            ));
        }
        Ok(plans)
    }

    fn build_lint(&self, target: &str) -> Result<CommandPlan, BackendError> {
        Ok(CommandPlan::new("rpmlint", vec![target.to_string()], false))
    }

    async fn locate_file(&self, file: &str) -> Result<Vec<String>, BackendError> {
        let output = self
            .cmd()
            .args(["provides", file])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() && !stderr.contains("No matches found") {
                return Err(BackendError::ExecutionError(
                    output.status.code().unwrap_or(1),
                    stderr.trim().to_string(),
                ));
            }
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect())
    }

    fn locate_empty_hint(&self) -> Option<&'static str> {
        Some("you may need to refresh metadata with 'dnf makecache'")
    }

    fn build_clean(&self) -> Result<CommandPlan, BackendError> {
        self.build_clean_keep(0)
    }

    fn build_clean_keep(&self, keep: usize) -> Result<CommandPlan, BackendError> {
        self.build_clean_keep_with_opts(keep, &TxOptions::default())
    }

    fn build_clean_keep_with_opts(
        &self,
        keep: usize,
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let sub = if keep == 0 { "all" } else { "packages" };
        Ok(self.dnf_plan(vec!["clean".to_string(), sub.to_string()], Some(opts), true))
    }

    fn build_clean_orphans(&self) -> Result<CommandPlan, BackendError> {
        self.build_clean_orphans_with_opts(&TxOptions {
            noconfirm: true,
            ..Default::default()
        })
    }

    fn build_clean_orphans_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        Ok(self.dnf_plan(vec!["autoremove".to_string()], Some(opts), true))
    }

    fn build_fetch(&self, packages: &[&str]) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["download".to_string()];
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(self.dnf_plan(args, None, false))
    }

    fn build_mark_explicit(&self, package: &str) -> Result<CommandPlan, BackendError> {
        let sub = if self.is_dnf5 { "user" } else { "install" };
        Ok(self.dnf_plan(
            vec!["mark".to_string(), sub.to_string(), package.to_string()],
            None,
            true,
        ))
    }

    fn build_mark_dependency(&self, package: &str) -> Result<CommandPlan, BackendError> {
        let sub = if self.is_dnf5 { "dependency" } else { "remove" };
        Ok(self.dnf_plan(
            vec!["mark".to_string(), sub.to_string(), package.to_string()],
            None,
            true,
        ))
    }

    async fn toggle_mark(
        &self,
        package: &str,
    ) -> Result<(CommandPlan, &'static str), BackendError> {
        let manual = self.userinstalled_set().await;
        if manual.contains(package) {
            Ok((self.build_mark_dependency(package)?, "dependency"))
        } else {
            Ok((self.build_mark_explicit(package)?, "explicit"))
        }
    }

    async fn check_native_updates(&self) -> Result<Vec<(String, String, String)>, BackendError> {
        let (chk_res, inst_res) = tokio::join!(
            self.cmd().arg("check-update").output(),
            self.installed_rpm_map()
        );
        let output = chk_res.map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        let code = output.status.code();
        // `dnf check-update` exits 100 when updates are available and 0 when up-to-date.
        if code != Some(0) && code != Some(100) {
            return Err(BackendError::ExecutionError(
                code.unwrap_or(1),
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }
        let versions: HashMap<String, String> = inst_res
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| (k, v.version))
            .collect();
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parser::parse_dnf_check_update(&stdout, &versions))
    }

    fn cache_size(&self) -> Option<String> {
        let dirs = if self.is_dnf5 {
            ["/var/cache/libdnf5", "/var/cache/dnf"]
        } else {
            ["/var/cache/dnf", "/var/cache/libdnf5"]
        };
        dirs.iter()
            .map(|p| crate::backend::traits::rooted_path(self.root.as_deref(), p))
            .find(|p| p.exists())
            .map(|p| {
                crate::backend::traits::format_byte_size(crate::backend::traits::dir_size_bytes(&p))
            })
    }

    fn last_sync_timestamp(&self) -> Option<i64> {
        let dirs = if self.is_dnf5 {
            ["/var/cache/libdnf5", "/var/cache/dnf"]
        } else {
            ["/var/cache/dnf", "/var/cache/libdnf5"]
        };
        dirs.iter()
            .map(|p| crate::backend::traits::rooted_path(self.root.as_deref(), p))
            .find_map(|p| crate::backend::traits::newest_mtime_epoch(&p, None, true))
    }

    async fn doctor_checks(&self) -> Vec<crate::backend::traits::DoctorCheck> {
        let mut checks = Vec::new();
        match self.cmd().arg("check").output().await {
            Ok(out) => {
                let ok = out.status.success();
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                checks.push(crate::backend::traits::DoctorCheck {
                    name: "dnf dependency check".to_string(),
                    ok,
                    detail: if ok {
                        "dependency tree consistent".to_string()
                    } else if err.is_empty() {
                        format!(
                            "{} check exited {}",
                            self.exec,
                            out.status.code().unwrap_or(1)
                        )
                    } else {
                        err.lines().next().unwrap_or("dnf check failed").to_string()
                    },
                });
            }
            Err(e) => checks.push(crate::backend::traits::DoctorCheck {
                name: "dnf dependency check".to_string(),
                ok: false,
                detail: format!("failed to run {} check: {e}", self.exec),
            }),
        }
        checks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dnf5_vs_dnf4_command_plans() {
        let dnf5 = DnfBackend {
            exec: "dnf5",
            is_dnf5: true,
            root: None,
            config: None,
        };
        let dnf4 = DnfBackend {
            exec: "dnf",
            is_dnf5: false,
            root: None,
            config: None,
        };

        assert_eq!(
            dnf5.build_mark_explicit("htop").unwrap().args,
            vec!["mark", "user", "htop"]
        );
        assert_eq!(
            dnf5.build_mark_dependency("htop").unwrap().args,
            vec!["mark", "dependency", "htop"]
        );
        assert_eq!(
            dnf4.build_mark_explicit("htop").unwrap().args,
            vec!["mark", "install", "htop"]
        );
        assert_eq!(
            dnf4.build_mark_dependency("htop").unwrap().args,
            vec!["mark", "remove", "htop"]
        );

        let opts = TxOptions {
            noconfirm: true,
            ignore: vec!["kernel".into(), "glibc".into()],
            root: Some("/mnt/sys".into()),
            config: Some("/etc/custom-dnf.conf".into()),
            ..Default::default()
        };
        let plan = dnf5.build_install_with_opts(&["ripgrep"], &opts).unwrap();
        assert_eq!(plan.executable, "dnf5");
        assert!(plan.args.contains(&"-y".to_string()));
        assert!(plan.args.contains(&"--installroot=/mnt/sys".to_string()));
        assert!(plan.args.contains(&"--exclude=kernel,glibc".to_string()));
        assert!(plan.args.contains(&"/etc/custom-dnf.conf".to_string()));
    }
}
