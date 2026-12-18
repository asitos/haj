use crate::backend::traits::{
    BackendError, Capabilities, CommandPlan, ConflictInfo, ExternalResolution, HistoryEntry,
    InstallSummary, LogEntry, PackageDetails, PackageManager, SystemStats, TxOptions, VerifyIssue,
};
use crate::core::package::PackageModel;
use async_trait::async_trait;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

#[cfg(feature = "pacman")]
mod alpm_ops;
#[cfg(feature = "pacman")]
use alpm_ops as ops;

#[cfg(not(feature = "pacman"))]
mod cli_ops;
#[cfg(not(feature = "pacman"))]
use cli_ops as ops;

fn parse_pacman_history_lines<I>(lines: I, limit: usize) -> Vec<HistoryEntry>
where
    I: IntoIterator<Item = String>,
{
    let mut matched = Vec::new();
    for line in lines {
        let Some((raw_ts, rest)) = line.split_once(" [ALPM] ") else {
            continue;
        };
        let ts = raw_ts.trim_matches(|c| c == '[' || c == ']').to_string();
        let rest = rest.trim();

        let parsed = if let Some(s) = rest.strip_prefix("installed ") {
            Some(("installed", s))
        } else if let Some(s) = rest.strip_prefix("upgraded ") {
            Some(("upgraded", s))
        } else if let Some(s) = rest.strip_prefix("removed ") {
            Some(("removed", s))
        } else if let Some(s) = rest.strip_prefix("reinstalled ") {
            Some(("reinstalled", s))
        } else {
            rest.strip_prefix("downgraded ").map(|s| ("downgraded", s))
        };

        if let Some((action, body)) = parsed
            && let Some((pkg, ver)) = body.split_once(' ')
        {
            let ver_str = ver.trim().to_string();
            let prev_version = if action == "upgraded" || action == "downgraded" {
                ver_str
                    .trim_matches(|c| c == '(' || c == ')')
                    .split_once(" -> ")
                    .map(|(old, _)| old.trim().to_string())
            } else {
                None
            };
            matched.push(HistoryEntry {
                timestamp: ts,
                action: action.to_string(),
                package: pkg.to_string(),
                version: ver_str,
                prev_version,
            });
        }
    }

    let start = matched.len().saturating_sub(limit);
    let mut entries = matched[start..].to_vec();
    entries.reverse();
    entries
}

fn parse_pacman_verify(stdout: &str, stderr: &str) -> Vec<VerifyIssue> {
    let mut issues = Vec::new();
    for line in stderr.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("warning: ")
            && let Some((pkg, detail)) = rest.split_once(": ")
        {
            issues.push(VerifyIssue {
                package: pkg.trim().to_string(),
                detail: detail.trim().to_string(),
            });
        }
    }
    if issues.is_empty() {
        for line in stdout.lines() {
            let trimmed = line.trim();
            if let Some((pkg, rest)) = trimmed.split_once(": ")
                && ((rest.contains("missing file") && !rest.contains("0 missing file"))
                    || (rest.contains("altered file") && !rest.contains("0 altered file")))
            {
                issues.push(VerifyIssue {
                    package: pkg.trim().to_string(),
                    detail: rest.trim().to_string(),
                });
            }
        }
    }
    issues
}

#[derive(Default)]
pub struct PacmanBackend {
    pub root: Option<String>,
    pub config: Option<String>,
}

impl PacmanBackend {
    pub fn new() -> Result<Self, BackendError> {
        Ok(Self::default())
    }

    pub fn with_paths(root: Option<String>, config: Option<String>) -> Result<Self, BackendError> {
        Ok(Self { root, config })
    }

    fn paths(&self) -> (Option<&str>, Option<&str>) {
        (self.root.as_deref(), self.config.as_deref())
    }

    fn merge_opts(&self, opts: Option<&TxOptions>) -> TxOptions {
        TxOptions::merged_with_paths(opts, self.root.as_deref(), self.config.as_deref())
    }

    async fn run_blocking<T, F>(&self, op: F) -> Result<T, BackendError>
    where
        T: Send + 'static,
        F: FnOnce(Option<&str>, Option<&str>) -> Result<T, BackendError> + Send + 'static,
    {
        let root = self.root.clone();
        let config = self.config.clone();
        tokio::task::spawn_blocking(move || op(root.as_deref(), config.as_deref()))
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?
    }
}

fn has_paccache() -> bool {
    std::process::Command::new("paccache")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub(super) struct ScratchDir(pub(super) std::path::PathBuf);

impl ScratchDir {
    pub(super) fn new(prefix: &str) -> std::io::Result<Self> {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        std::fs::create_dir_all(dir.join("sync"))?;
        Ok(Self(dir))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    pub(super) fn link_local(&self, local_src: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(local_src, self.0.join("local"))
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn only_warning_lines(stderr: &str) -> bool {
    stderr.trim().is_empty()
        || stderr.lines().all(|line| {
            let trimmed = line.trim();
            trimmed.is_empty() || trimmed.to_ascii_lowercase().starts_with("warning:")
        })
}

pub(super) fn classify_qu_output(
    success: bool,
    code: i32,
    stdout: &str,
    stderr: &str,
) -> Result<Vec<(String, String, String)>, BackendError> {
    if success {
        return Ok(parse_update_lines(stdout));
    }
    if only_warning_lines(stderr) {
        return Ok(Vec::new());
    }
    let trimmed = stderr.trim();
    Err(BackendError::ExecutionError(
        code,
        if trimmed.is_empty() {
            format!("pacman -Qu exited with status {code}")
        } else {
            trimmed.to_string()
        },
    ))
}

fn classify_locate_output(
    success: bool,
    code: i32,
    stdout: &str,
    stderr: &str,
) -> Result<Vec<String>, BackendError> {
    if success {
        return Ok(stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect());
    }
    if only_warning_lines(stderr) {
        return Ok(Vec::new());
    }
    Err(BackendError::ExecutionError(
        code,
        stderr.trim().to_string(),
    ))
}

pub(super) fn parse_update_lines(stdout: &str) -> Vec<(String, String, String)> {
    stdout
        .lines()
        .filter(|line| !line.contains("[ignored]"))
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 && parts[2] == "->" {
                Some((
                    parts[0].to_string(),
                    parts[1].to_string(),
                    parts[3].to_string(),
                ))
            } else {
                None
            }
        })
        .collect()
}

fn pacman_upgrade_flag(sync: bool, force_sync: bool, allow_downgrades: bool) -> &'static str {
    match (sync, force_sync, allow_downgrades) {
        (true, true, true) => "-Syyuu",
        (true, true, false) => "-Syyu",
        (true, false, true) => "-Syuu",
        (true, false, false) => "-Syu",
        (false, _, true) => "-Suu",
        (false, _, false) => "-Su",
    }
}

fn pacman_plan(
    base_args: Vec<String>,
    opts: Option<&TxOptions>,
    install_flags: bool,
) -> CommandPlan {
    // Keep end-of-options ("--") and trailing targets after all injected pacman flags.
    let split_idx = base_args
        .iter()
        .position(|a| a == "--")
        .unwrap_or(base_args.len());
    let mut args = base_args[..split_idx].to_vec();
    let tail = &base_args[split_idx..];

    if !args.iter().any(|a| a == "--color=never") {
        args.push("--color=never".to_string());
    }
    if let Some(o) = opts {
        if let Some(ref cfg) = o.config {
            args.push("--config".to_string());
            args.push(cfg.clone());
        }
        if let Some(ref root) = o.root {
            args.push("--root".to_string());
            args.push(root.clone());
        }
        if install_flags {
            if o.allow_conflict_removal {
                args.push("--ask=4".to_string());
            }
            if o.as_deps {
                args.push("--asdeps".to_string());
            }
            if o.needed && !o.reinstall {
                args.push("--needed".to_string());
            }
            if !o.ignore.is_empty() {
                args.push("--ignore".to_string());
                args.push(o.ignore.join(","));
            }
        }
    }
    args.extend_from_slice(tail);
    CommandPlan::new("pacman", args, true)
}

#[async_trait]
impl PackageManager for PacmanBackend {
    fn name(&self) -> &'static str {
        "pacman"
    }

    fn catalog_scope(&self) -> String {
        crate::backend::traits::scoped_catalog_key(
            "pacman",
            self.root.as_deref(),
            self.config.as_deref(),
        )
    }

    fn lock_file_path(&self) -> Option<&'static str> {
        Some("/var/lib/pacman/db.lck")
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            supports_external: true,
            supports_downgrade: true,
            supports_interactive_downgrade: true,
            supports_groups: true,
            supports_config_merge: true,
        }
    }

    async fn search(&self, query: &str) -> Result<Vec<PackageModel>, BackendError> {
        let config = crate::config::load_config();
        self.search_filtered(query, config.general.repo_only, config.general.aur_only)
            .await
    }

    async fn search_filtered(
        &self,
        query: &str,
        repo_only: bool,
        aur_only: bool,
    ) -> Result<Vec<PackageModel>, BackendError> {
        let query_lower = query.to_lowercase();
        let query_bg = query_lower.clone();
        let include_sync = !aur_only || repo_only;
        let (mut results, installed_pkgs) = self
            .run_blocking(move |root, config| {
                ops::search_native_and_installed(&query_bg, include_sync, root, config)
            })
            .await?;

        if !repo_only {
            match crate::core::aur::search(query).await {
                Ok(aur_res) => {
                    for pkg in aur_res.results {
                        if pkg.name.to_lowercase().contains(&query_lower) {
                            results.push(PackageModel {
                                name: pkg.name.clone(),
                                version: pkg.version,
                                repo: "aur".to_string(),
                                desc: pkg.description,
                                is_installed: installed_pkgs.contains(&pkg.name),
                                is_upgradable: false,
                                size_mb: 0.0,
                            });
                        }
                    }
                }
                Err(e) if aur_only => {
                    return Err(BackendError::NetworkError(e.to_string()));
                }
                Err(_) => {}
            }
        }

        Ok(results)
    }

    async fn info(&self, package: &str) -> Result<Option<PackageModel>, BackendError> {
        Ok(self.details(package).await?.map(|d| d.package))
    }

    async fn details(&self, package: &str) -> Result<Option<PackageDetails>, BackendError> {
        let pkg_owned = package.to_string();
        if let Some(details) = self
            .run_blocking(move |root, config| {
                ops::native_or_local_details(&pkg_owned, root, config)
            })
            .await?
        {
            return Ok(Some(details));
        }

        let cfg = crate::config::load_config();
        if !cfg.general.repo_only
            && let Ok(res) = crate::core::aur::info(&[package]).await
            && let Some(pkg) = res.results.into_iter().find(|p| p.name == package)
        {
            return Ok(Some(PackageDetails {
                package: PackageModel {
                    name: pkg.name,
                    version: pkg.version,
                    repo: "aur".to_string(),
                    desc: pkg.description,
                    is_installed: false,
                    is_upgradable: false,
                    size_mb: 0.0,
                },
                install_reason: None,
                depends: pkg.depends,
                required_by: Vec::new(),
                opt_depends: pkg.opt_depends,
                provides: pkg.provides,
                conflicts: pkg.conflicts,
                replaces: Vec::new(),
                votes: Some(pkg.num_votes),
            }));
        }

        Ok(None)
    }

    async fn list_installed(&self) -> Result<Vec<PackageModel>, BackendError> {
        self.list_installed_filtered(false, false, false).await
    }

    async fn list_installed_filtered(
        &self,
        explicit: bool,
        deps: bool,
        foreign: bool,
    ) -> Result<Vec<PackageModel>, BackendError> {
        self.run_blocking(move |root, config| {
            ops::list_installed_filtered(explicit, deps, foreign, root, config)
        })
        .await
    }

    async fn get_all_packages(&self) -> Result<(Vec<PackageModel>, usize, usize), BackendError> {
        self.run_blocking(ops::get_all_packages).await
    }

    async fn get_tui_local_snapshot(
        &self,
    ) -> Result<crate::backend::traits::TuiLocalSnapshot, BackendError> {
        self.run_blocking(ops::get_tui_local_snapshot).await
    }

    async fn get_install_summaries(
        &self,
        packages: &[&str],
    ) -> Result<Vec<InstallSummary>, BackendError> {
        let pkgs_owned: Vec<String> = packages.iter().map(|s| (*s).to_string()).collect();
        self.run_blocking(move |root, config| {
            let refs: Vec<&str> = pkgs_owned.iter().map(String::as_str).collect();
            ops::get_install_summaries(&refs, root, config)
        })
        .await
    }

    async fn detect_conflicts(&self, packages: &[&str]) -> Result<Vec<ConflictInfo>, BackendError> {
        if packages.is_empty() {
            return Ok(Vec::new());
        }
        let pkgs_owned: Vec<String> = packages.iter().map(|s| (*s).to_string()).collect();
        let non_repo_in = pkgs_owned.clone();
        let non_repo = self
            .run_blocking(move |root, config| {
                let refs: Vec<&str> = non_repo_in.iter().map(String::as_str).collect();
                Ok(ops::filter_non_repo(&refs, root, config))
            })
            .await?;
        let mut aur_conflicts = HashMap::new();
        if !non_repo.is_empty() && !crate::config::load_config().general.repo_only {
            let refs: Vec<&str> = non_repo.iter().map(String::as_str).collect();
            if let Ok(res) = crate::core::aur::info(&refs).await {
                for pkg in res.results {
                    if !pkg.conflicts.is_empty() {
                        aur_conflicts.insert(pkg.name, pkg.conflicts);
                    }
                }
            }
        }
        self.run_blocking(move |root, config| {
            let refs: Vec<&str> = pkgs_owned.iter().map(String::as_str).collect();
            ops::detect_conflicts(&refs, &aur_conflicts, root, config)
        })
        .await
    }

    async fn resolve_external(
        &self,
        packages: &[&str],
    ) -> Result<ExternalResolution, BackendError> {
        let res = crate::core::aur::info(packages)
            .await
            .map_err(|e| BackendError::NetworkError(e.to_string()))?;

        let pkgs_owned: Vec<String> = packages.iter().map(|s| (*s).to_string()).collect();
        let local_versions = self
            .run_blocking(move |root, config| {
                let refs: Vec<&str> = pkgs_owned.iter().map(String::as_str).collect();
                Ok(ops::local_versions(&refs, root, config))
            })
            .await?;
        let mut by_name: HashMap<String, crate::core::aur::AurPackage> = res
            .results
            .into_iter()
            .map(|p| (p.name.clone(), p))
            .collect();

        let mut resolved = Vec::new();
        let mut git_candidates = Vec::new();
        for &pkg in packages {
            if let Some(r) = by_name.remove(pkg) {
                let local_ver = local_versions.get(pkg).cloned();
                let is_update = local_ver
                    .as_ref()
                    .is_some_and(|lv| crate::core::aur::is_newer(&r.version, lv));
                if !is_update
                    && crate::core::aur::is_git_package(&r.name)
                    && let Some(ref lv) = local_ver
                {
                    let base = r.package_base.unwrap_or_else(|| r.name.clone());
                    git_candidates.push((r.name.clone(), base, lv.clone()));
                }
                resolved.push((r.name, r.version, is_update, local_ver));
            } else {
                return Err(BackendError::NotFound(pkg.to_string()));
            }
        }

        if !git_candidates.is_empty() {
            let git_updates = crate::core::aur::check_git_updates(&git_candidates).await;
            for item in &mut resolved {
                if !item.2
                    && let Some(new_label) = git_updates.get(&item.0)
                {
                    item.1 = new_label.clone();
                    item.2 = true;
                }
            }
        }
        Ok(ExternalResolution { packages: resolved })
    }

    async fn build_external_package(
        &self,
        package: &str,
        verbose: bool,
    ) -> Result<std::path::PathBuf, BackendError> {
        crate::core::aur::build_with_paths_and_progress(
            package,
            verbose,
            None,
            None,
            self.root.as_deref(),
            self.config.as_deref(),
        )
        .await
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))
    }

    async fn build_external_package_with_progress(
        &self,
        package: &str,
        progress_tx: Option<&crate::core::aur::AurProgressTx>,
        priv_hook: Option<&crate::core::aur::AurPrivHook>,
    ) -> Result<std::path::PathBuf, BackendError> {
        crate::core::aur::build_with_paths_and_progress(
            package,
            false,
            progress_tx,
            priv_hook,
            self.root.as_deref(),
            self.config.as_deref(),
        )
        .await
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))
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
        let merged = self.merge_opts(Some(opts));
        let mut args = vec!["-S".to_string(), "--noconfirm".to_string()];
        for &pkg in packages {
            if let Some(ref repo) = merged.target_release
                && !pkg.contains('/')
            {
                args.push(format!("{repo}/{pkg}"));
            } else {
                args.push(pkg.to_string());
            }
        }
        Ok(pacman_plan(args, Some(&merged), true))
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
        let flag = if opts.purge { "-Rns" } else { "-Rs" };
        let mut args = vec![flag.to_string(), "--noconfirm".to_string()];
        args.extend(packages.iter().map(|s| s.to_string()));
        let merged = self.merge_opts(Some(opts));
        Ok(pacman_plan(args, Some(&merged), false))
    }

    fn build_update(&self) -> Result<CommandPlan, BackendError> {
        self.build_update_with_opts(&TxOptions {
            noconfirm: true,
            ..Default::default()
        })
    }

    fn build_update_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let flag = if merged.force_sync { "-Syy" } else { "-Sy" };
        Ok(pacman_plan(
            vec![flag.to_string(), "--noconfirm".to_string()],
            Some(&merged),
            false,
        ))
    }

    fn build_upgrade(&self) -> Result<CommandPlan, BackendError> {
        self.build_upgrade_with_opts(&TxOptions {
            noconfirm: true,
            ..Default::default()
        })
    }

    fn build_upgrade_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let flag = pacman_upgrade_flag(false, merged.force_sync, merged.allow_downgrades);
        let mut args = vec![flag.to_string(), "--noconfirm".to_string()];
        if merged.needed {
            args.push("--needed".to_string());
        }
        if !merged.ignore.is_empty() {
            args.push("--ignore".to_string());
            args.push(merged.ignore.join(","));
        }
        Ok(pacman_plan(args, Some(&merged), false))
    }

    fn build_upgrade_plans_with_opts(
        &self,
        sync: bool,
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let flag = pacman_upgrade_flag(sync, merged.force_sync, merged.allow_downgrades);
        let mut args = vec![flag.to_string(), "--noconfirm".to_string()];
        if merged.needed {
            args.push("--needed".to_string());
        }
        if !merged.ignore.is_empty() {
            args.push("--ignore".to_string());
            args.push(merged.ignore.join(","));
        }
        Ok(vec![pacman_plan(args, Some(&merged), false)])
    }

    fn build_install_upgraded_with_opts(
        &self,
        packages: &[&str],
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let flag = pacman_upgrade_flag(true, merged.force_sync, merged.allow_downgrades);
        let mut args = vec![flag.to_string(), "--noconfirm".to_string()];
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(vec![pacman_plan(args, Some(&merged), true)])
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
        let mut args = vec!["-U".to_string()];
        if opts.noconfirm {
            args.push("--noconfirm".to_string());
        }
        args.push("--".to_string());
        args.push(path.to_string_lossy().to_string());
        let merged = self.merge_opts(Some(opts));
        Ok(pacman_plan(args, Some(&merged), true))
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
        let Some(archive_path) = crate::core::downgrade::find_cached_version_with_paths(
            self.root.as_deref(),
            self.config.as_deref(),
            package,
            version,
        ) else {
            return Err(BackendError::NotFound(format!(
                "cached archive for '{package}' version '{version}' not found"
            )));
        };
        self.build_install_local_with_opts(&archive_path, opts)
    }

    fn build_interactive_downgrade(&self, package: &str) -> Result<CommandPlan, BackendError> {
        let has_downgrade = std::process::Command::new("downgrade")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok();
        if !has_downgrade {
            return Err(BackendError::NotFound(format!(
                "no cached versions found for '{package}' (and 'downgrade' is not installed)."
            )));
        }
        Ok(CommandPlan::new("downgrade", vec![package.to_string()], true).with_interactive(true))
    }

    async fn pre_query_check(
        &self,
        root: Option<&str>,
        dry_run: bool,
        noconfirm: bool,
        verbose: bool,
    ) {
        use std::io::IsTerminal;

        let eff_root = root.or(self.root.as_deref()).map(str::to_string);
        let eff_cfg = self.config.clone();
        let status = self
            .run_blocking(move |r, c| {
                Ok(crate::core::pacman::check_sync_freshness(
                    eff_root.as_deref().or(r),
                    eff_cfg.as_deref().or(c),
                    dry_run,
                ))
            })
            .await
            .unwrap_or_default();

        if dry_run || noconfirm || status.no_repos_configured || !std::io::stdin().is_terminal() {
            return;
        }
        if (status.missing_all || !status.missing_repos.is_empty())
            && crate::core::ui::prompt_confirm("sync package databases now? [Y/n]")
        {
            let sync_opts = TxOptions {
                noconfirm: true,
                root: root.map(str::to_string).or_else(|| self.root.clone()),
                config: self.config.clone(),
                ..Default::default()
            };
            match self.build_update_with_opts(&sync_opts) {
                Ok(plan) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "updating repositories...",
                        "repositories synced successfully.",
                        false,
                        verbose,
                    )
                    .await;
                }
                Err(e) => {
                    eprintln!("{} {}", crossterm::style::Stylize::red("✗"), e);
                    std::process::exit(1);
                }
            }
        }
    }

    fn list_downgrade_candidates(&self, package: &str) -> Vec<(std::path::PathBuf, String)> {
        crate::core::downgrade::list_candidates_with_paths(
            self.root.as_deref(),
            self.config.as_deref(),
            package,
        )
    }

    fn select_downgrade_target(&self, package: &str) -> Option<std::path::PathBuf> {
        crate::core::downgrade::select_downgrade_target_with_paths(
            self.root.as_deref(),
            self.config.as_deref(),
            package,
        )
    }

    fn build_config_merge(&self) -> Result<CommandPlan, BackendError> {
        let diff_prog = std::env::var("DIFFPROG")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| crate::config::load_config().general.diff_prog.clone());
        let mut plan = CommandPlan::new("pacdiff", Vec::new(), true).with_interactive(true);
        if !diff_prog.trim().is_empty() {
            plan = plan.with_env(vec![("DIFFPROG".to_string(), diff_prog.trim().to_string())]);
        }
        Ok(plan)
    }

    fn build_clean_external_cache(&self, keep: usize) -> Vec<CommandPlan> {
        if !has_paccache() {
            return Vec::new();
        }
        let aur_cache = crate::config::resolve_aur_cache_dir();
        let Ok(entries) = std::fs::read_dir(&aur_cache) else {
            return Vec::new();
        };
        let keep_str = keep.to_string();
        entries
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter(|e| {
                std::fs::read_dir(e.path())
                    .ok()
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .any(|f| f.file_name().to_string_lossy().contains(".pkg.tar"))
            })
            .filter_map(|e| e.path().to_str().map(str::to_string))
            .map(|path_str| {
                CommandPlan::new(
                    "paccache",
                    vec![
                        "-r".into(),
                        "-k".into(),
                        keep_str.clone(),
                        "-c".into(),
                        path_str,
                    ],
                    false,
                )
            })
            .collect()
    }

    fn locate_empty_hint(&self) -> Option<&'static str> {
        Some("you may need to sync file databases with 'pacman -Fy'")
    }

    async fn list_group_or_meta(&self, name: &str) -> Result<Vec<PackageModel>, BackendError> {
        let name_owned = name.to_string();
        self.run_blocking(move |root, config| ops::list_group_or_meta(&name_owned, root, config))
            .await
    }

    async fn list_groups(&self) -> Result<Vec<(String, Vec<String>)>, BackendError> {
        self.run_blocking(ops::list_groups).await
    }

    async fn get_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, BackendError> {
        let log_path = Path::new(self.root.as_deref().unwrap_or("/")).join("var/log/pacman.log");
        tokio::task::spawn_blocking(move || {
            let Ok(file) = std::fs::File::open(log_path) else {
                return Vec::new();
            };
            parse_pacman_history_lines(BufReader::new(file).lines().map_while(Result::ok), limit)
        })
        .await
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))
    }

    async fn get_log(&self, lines: usize) -> Result<Vec<LogEntry>, BackendError> {
        let log_path = Path::new(self.root.as_deref().unwrap_or("/")).join("var/log/pacman.log");
        tokio::task::spawn_blocking(move || {
            let Ok(mut file) = std::fs::File::open(log_path) else {
                return Vec::new();
            };
            let len = file.metadata().map(|m| m.len()).unwrap_or(0);
            let tail_window = ((lines.max(1).saturating_mul(192)).max(512 * 1024)) as u64;
            let seek_pos = len.saturating_sub(tail_window);
            if seek_pos > 0 && file.seek(SeekFrom::Start(seek_pos)).is_err() {
                return Vec::new();
            }
            let mut reader = BufReader::new(file);
            if seek_pos > 0 {
                // Drop truncated partial line at the seek boundary.
                let mut discard = String::new();
                let _ = reader.read_line(&mut discard);
            }
            let all_lines: Vec<String> = reader.lines().map_while(Result::ok).collect();
            let start = all_lines.len().saturating_sub(lines);

            all_lines[start..]
                .iter()
                .filter_map(|line| {
                    let idx = line.find(']')?;
                    if !line.starts_with('[') {
                        return None;
                    }
                    let ts = line[1..idx].to_string();
                    let msg = line[idx + 1..].trim().to_string();
                    Some(LogEntry {
                        timestamp: ts,
                        message: msg,
                    })
                })
                .collect()
        })
        .await
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))
    }

    async fn get_stats(&self) -> Result<SystemStats, BackendError> {
        self.run_blocking(ops::get_stats).await
    }

    fn cache_size(&self) -> Option<String> {
        let pkg_dir_buf =
            Path::new(self.root.as_deref().unwrap_or("/")).join("var/cache/pacman/pkg");
        let pkg_dir = pkg_dir_buf.as_path();
        let aur_dir = crate::config::resolve_aur_cache_dir();
        if !pkg_dir.exists() && !aur_dir.exists() {
            return None;
        }
        let mut bytes = crate::backend::traits::dir_size_bytes(pkg_dir);
        bytes = bytes.saturating_add(crate::backend::traits::dir_size_bytes(&aur_dir));
        Some(crate::backend::traits::format_byte_size(bytes))
    }

    fn last_sync_timestamp(&self) -> Option<i64> {
        let sync_dir = Path::new(self.root.as_deref().unwrap_or("/")).join("var/lib/pacman/sync");
        crate::backend::traits::newest_mtime_epoch(&sync_dir, Some("db"), false)
    }

    async fn doctor_checks(&self) -> Vec<crate::backend::traits::DoctorCheck> {
        let mut checks = Vec::new();
        let mut cmd = tokio::process::Command::new("pacman");
        cmd.env("LC_ALL", "C").arg("-Dk");
        if let Some(ref cfg) = self.config {
            cmd.args(["--config", cfg]);
        }
        if let Some(ref root) = self.root {
            cmd.args(["--root", root]);
        }
        match cmd.output().await {
            Ok(out) => {
                let ok = out.status.success();
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                checks.push(crate::backend::traits::DoctorCheck {
                    name: "pacman database".to_string(),
                    ok,
                    detail: if ok {
                        "local & sync databases consistent".to_string()
                    } else if err.is_empty() {
                        format!("pacman -Dk exited {}", out.status.code().unwrap_or(1))
                    } else {
                        err.lines()
                            .next()
                            .unwrap_or("pacman -Dk failed")
                            .to_string()
                    },
                });
            }
            Err(e) => checks.push(crate::backend::traits::DoctorCheck {
                name: "pacman database".to_string(),
                ok: false,
                detail: format!("failed to run pacman -Dk: {e}"),
            }),
        }

        let eff_root = self.root.clone();
        let eff_cfg = self.config.clone();
        if let Ok(freshness) = self
            .run_blocking(move |r, c| {
                let (db_root, repos) = crate::core::pacman::resolve_db_and_repos(
                    eff_root.as_deref().or(r),
                    eff_cfg.as_deref().or(c),
                );
                Ok(crate::core::pacman::inspect_sync_freshness_in(
                    &db_root.join("sync"),
                    repos.as_deref(),
                ))
            })
            .await
            && !freshness.missing_repos.is_empty()
        {
            checks.push(crate::backend::traits::DoctorCheck {
                name: "configured repos".to_string(),
                ok: false,
                detail: format!(
                    "missing sync db for: {}",
                    freshness.missing_repos.join(", ")
                ),
            });
        }
        checks
    }

    async fn get_orphan_count(&self) -> Result<usize, BackendError> {
        self.run_blocking(ops::get_orphan_count).await
    }

    async fn list_orphans(&self) -> Result<Vec<PackageModel>, BackendError> {
        self.run_blocking(ops::list_orphans).await
    }

    async fn owns_file(&self, path: &str) -> Result<Option<PackageModel>, BackendError> {
        let path_owned = path.to_string();
        self.run_blocking(move |root, config| ops::owns_file(&path_owned, root, config))
            .await
    }

    async fn list_files(&self, package: &str) -> Result<Vec<String>, BackendError> {
        let pkg_owned = package.to_string();
        self.run_blocking(move |root, config| ops::list_files(&pkg_owned, root, config))
            .await
    }

    async fn list_remote_files(&self, package: &str) -> Result<Vec<String>, BackendError> {
        let mut cmd = tokio::process::Command::new("pacman");
        cmd.env("LC_ALL", "C").arg("-Fl");
        if let Some(ref cfg) = self.config {
            cmd.args(["--config", cfg]);
        }
        if let Some(ref root) = self.root {
            cmd.args(["--root", root]);
        }
        let output = cmd
            .args(["--", package])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        classify_locate_output(
            output.status.success(),
            output.status.code().unwrap_or(1),
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        )
    }

    async fn get_changelog(&self, package: &str) -> Result<String, BackendError> {
        let mut cmd = tokio::process::Command::new("pacman");
        cmd.env("LC_ALL", "C").arg("-Qc");
        if let Some(ref cfg) = self.config {
            cmd.args(["--config", cfg]);
        }
        if let Some(ref root) = self.root {
            cmd.args(["--root", root]);
        }
        let output = cmd
            .args(["--", package])
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(BackendError::NotFound(if stderr.is_empty() {
                format!("no changelog found for '{package}'")
            } else {
                stderr
            }));
        }
        if stdout.trim().is_empty() {
            return Err(BackendError::NotFound(format!(
                "package '{package}' has no changelog"
            )));
        }
        Ok(stdout)
    }

    async fn list_repo_packages(&self, repo: &str) -> Result<Vec<PackageModel>, BackendError> {
        let repo_owned = repo.to_string();
        self.run_blocking(move |root, config| ops::list_repo_packages(&repo_owned, root, config))
            .await
    }

    async fn what_provides(&self, capability: &str) -> Result<Vec<PackageModel>, BackendError> {
        let cap_owned = capability.to_string();
        self.run_blocking(move |root, config| ops::what_provides(&cap_owned, root, config))
            .await
    }

    async fn verify_packages(
        &self,
        package: Option<&str>,
        thorough: bool,
    ) -> Result<Vec<VerifyIssue>, BackendError> {
        let mut cmd = tokio::process::Command::new("pacman");
        cmd.env("LC_ALL", "C")
            .arg(if thorough { "-Qkk" } else { "-Qk" });
        if let Some(ref cfg) = self.config {
            cmd.args(["--config", cfg]);
        }
        if let Some(ref root) = self.root {
            cmd.args(["--root", root]);
        }
        if let Some(pkg) = package {
            cmd.args(["--", pkg]);
        }
        let out = cmd
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() && stderr.contains("error:") && !stderr.contains("warning:") {
            let msg = stderr
                .lines()
                .find(|l| l.contains("error:"))
                .unwrap_or("pacman verify failed");
            return Err(BackendError::ExecutionError(
                out.status.code().unwrap_or(1),
                msg.to_string(),
            ));
        }
        Ok(parse_pacman_verify(&stdout, &stderr))
    }

    async fn list_holds(&self) -> Result<Vec<String>, BackendError> {
        let mut holds =
            crate::core::pacman::resolve_ignore_pkgs(self.root.as_deref(), self.config.as_deref());
        let conf_path = if let Some(ref c) = self.config {
            std::path::PathBuf::from(c)
        } else {
            crate::backend::traits::rooted_path(self.root.as_deref(), "/etc/pacman.conf")
        };
        if holds.is_empty()
            && let Ok(raw) = std::fs::read_to_string(&conf_path)
        {
            for line in raw.lines() {
                let t = line.trim();
                if let Some((k, v)) = t.split_once('=')
                    && k.trim() == "IgnorePkg"
                {
                    holds.extend(v.split_whitespace().map(str::to_string));
                }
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
        let merged = self.merge_opts(Some(opts));
        let conf_path = if let Some(ref c) = merged.config {
            std::path::PathBuf::from(c)
        } else {
            crate::backend::traits::rooted_path(merged.root.as_deref(), "/etc/pacman.conf")
        };
        let existing = std::fs::read_to_string(&conf_path).unwrap_or_default();
        let updated = crate::backend::traits::update_ini_list_key(
            &existing,
            "options",
            "IgnorePkg",
            packages,
            hold,
        );
        if updated == existing {
            return Ok(());
        }
        crate::backend::traits::write_config_with_priv(&conf_path, &updated, dry_run, verbose).await
    }

    fn build_inspect_archive(
        &self,
        archive: &std::path::Path,
        files: bool,
        extract_dir: Option<&std::path::Path>,
    ) -> Result<CommandPlan, BackendError> {
        let archive_str = archive.to_string_lossy().to_string();
        if let Some(dir) = extract_dir {
            return Ok(CommandPlan::new(
                "tar",
                vec![
                    "-xf".into(),
                    archive_str,
                    "-C".into(),
                    dir.to_string_lossy().to_string(),
                ],
                false,
            ));
        }
        let flag = if files { "-Qpl" } else { "-Qpi" };
        Ok(CommandPlan::new(
            "pacman",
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
        let pkg_path = Path::new(package);
        let is_local_pkgbuild = pkg_path.join("PKGBUILD").is_file()
            || (package == "." && Path::new("PKGBUILD").is_file());

        let workdir = if is_local_pkgbuild {
            pkg_path.to_path_buf()
        } else {
            let fetch_plan = if crate::core::binary_in_path("pkgctl") {
                CommandPlan::new(
                    "pkgctl",
                    vec![
                        "repo".into(),
                        "clone".into(),
                        "--protocol=https".into(),
                        package.into(),
                    ],
                    false,
                )
            } else {
                CommandPlan::new(
                    "git",
                    vec![
                        "clone".into(),
                        format!("https://aur.archlinux.org/{package}.git"),
                        package.into(),
                    ],
                    false,
                )
            };
            plans.push(fetch_plan);
            pkg_path.to_path_buf()
        };

        if build || build_deps {
            let mut mp_args = vec!["-s".to_string()];
            if !build {
                mp_args.push("--nobuild".to_string());
            }
            if opts.noconfirm {
                mp_args.push("--noconfirm".to_string());
            }
            plans.push(CommandPlan::new("makepkg", mp_args, false).with_cwd(workdir));
        } else if is_local_pkgbuild {
            plans.push(
                CommandPlan::new("makepkg", vec!["--verifysource".into()], false).with_cwd(workdir),
            );
        }
        Ok(plans)
    }

    fn build_lint(&self, target: &str) -> Result<CommandPlan, BackendError> {
        Ok(CommandPlan::new("namcap", vec![target.to_string()], false))
    }

    async fn locate_file(&self, file: &str) -> Result<Vec<String>, BackendError> {
        let mut cmd = tokio::process::Command::new("pacman");
        cmd.env("LC_ALL", "C").arg("-F");
        if let Some(ref cfg) = self.config {
            cmd.args(["--config", cfg]);
        }
        if let Some(ref root) = self.root {
            cmd.args(["--root", root]);
        }
        let output = cmd
            .arg(file)
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;

        classify_locate_output(
            output.status.success(),
            output.status.code().unwrap_or(1),
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        )
    }

    fn build_clean(&self) -> Result<CommandPlan, BackendError> {
        self.build_clean_keep(3)
    }

    fn build_clean_keep(&self, keep: usize) -> Result<CommandPlan, BackendError> {
        self.build_clean_keep_with_opts(keep, &TxOptions::default())
    }

    fn build_clean_keep_with_opts(
        &self,
        keep: usize,
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        if has_paccache() {
            let mut args = vec!["-r".into(), "-k".into(), keep.to_string()];
            if merged.root.is_some() || merged.config.is_some() {
                for cache in crate::core::pacman::resolve_cache_dirs(
                    merged.root.as_deref(),
                    merged.config.as_deref(),
                ) {
                    args.push("-c".into());
                    args.push(cache.to_string_lossy().to_string());
                }
            }
            Ok(CommandPlan::new("paccache", args, true))
        } else {
            let flag = if keep == 0 { "-Scc" } else { "-Sc" };
            Ok(pacman_plan(
                vec![flag.into(), "--noconfirm".into()],
                Some(&merged),
                false,
            ))
        }
    }

    fn build_clean_orphans(&self) -> Result<CommandPlan, BackendError> {
        self.build_clean_orphans_with_opts(&TxOptions::default())
    }

    fn build_clean_orphans_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let orphans = ops::list_orphans(merged.root.as_deref(), merged.config.as_deref())?;
        if orphans.is_empty() {
            return Err(BackendError::NotFound(
                "no orphaned packages found".to_string(),
            ));
        }

        let mut args = vec!["-Rns".to_string(), "--noconfirm".to_string()];
        args.extend(orphans.into_iter().map(|p| p.name));

        Ok(pacman_plan(args, Some(&merged), false))
    }

    fn build_fetch(&self, packages: &[&str]) -> Result<CommandPlan, BackendError> {
        self.build_fetch_with_opts(packages, &TxOptions::default())
    }

    fn build_fetch_with_opts(
        &self,
        packages: &[&str],
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let mut args = vec!["-Sw".to_string(), "--noconfirm".to_string()];
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(pacman_plan(args, Some(&merged), false))
    }

    fn build_mark_explicit(&self, package: &str) -> Result<CommandPlan, BackendError> {
        self.build_mark_explicit_with_opts(package, &TxOptions::default())
    }

    fn build_mark_explicit_with_opts(
        &self,
        package: &str,
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        Ok(pacman_plan(
            vec!["-D".into(), "--asexplicit".into(), package.to_string()],
            Some(&merged),
            false,
        ))
    }

    fn build_mark_dependency(&self, package: &str) -> Result<CommandPlan, BackendError> {
        self.build_mark_dependency_with_opts(package, &TxOptions::default())
    }

    fn build_mark_dependency_with_opts(
        &self,
        package: &str,
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        Ok(pacman_plan(
            vec!["-D".into(), "--asdeps".into(), package.to_string()],
            Some(&merged),
            false,
        ))
    }

    async fn toggle_mark(
        &self,
        package: &str,
    ) -> Result<(CommandPlan, &'static str), BackendError> {
        self.toggle_mark_with_opts(package, &TxOptions::default())
            .await
    }

    async fn toggle_mark_with_opts(
        &self,
        package: &str,
        opts: &TxOptions,
    ) -> Result<(CommandPlan, &'static str), BackendError> {
        let merged = self.merge_opts(Some(opts));
        let pkg_owned = package.to_string();
        let r = merged.root.clone();
        let c = merged.config.clone();
        let is_explicit = tokio::task::spawn_blocking(move || {
            ops::is_explicitly_installed(&pkg_owned, r.as_deref(), c.as_deref())
        })
        .await
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))??;
        if is_explicit {
            Ok((
                self.build_mark_dependency_with_opts(package, &merged)?,
                "dependency",
            ))
        } else {
            Ok((
                self.build_mark_explicit_with_opts(package, &merged)?,
                "explicit",
            ))
        }
    }

    async fn check_native_updates(&self) -> Result<Vec<(String, String, String)>, BackendError> {
        let mut cmd = tokio::process::Command::new("pacman");
        cmd.env("LC_ALL", "C").arg("-Qu");
        if let Some(ref cfg) = self.config {
            cmd.args(["--config", cfg]);
        }
        if let Some(ref root) = self.root {
            cmd.args(["--root", root]);
        }
        let output = cmd
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;

        classify_qu_output(
            output.status.success(),
            output.status.code().unwrap_or(1),
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        )
    }

    async fn check_synced_native_updates(
        &self,
    ) -> Result<Vec<(String, String, String)>, BackendError> {
        let (root, config) = self.paths();
        ops::check_synced_native_updates(root, config).await
    }

    async fn check_external_updates(&self) -> Result<Vec<(String, String, String)>, BackendError> {
        let (root, config) = self.paths();
        let foreign_pkgs = ops::foreign_versions(root, config)?;
        let ignored_patterns = crate::core::pacman::resolve_ignore_pkgs(root, config);
        let foreign_pkgs: Vec<(String, String)> = foreign_pkgs
            .into_iter()
            .filter(|(name, _)| {
                !ignored_patterns
                    .iter()
                    .any(|pat| crate::core::pacman::wildcard_match(pat, name))
            })
            .collect();

        let mut updates = Vec::new();
        let mut git_candidates = Vec::new();
        for chunk in foreign_pkgs.chunks(50) {
            let names: Vec<&str> = chunk.iter().map(|(n, _)| n.as_str()).collect();
            let res = crate::core::aur::info(&names).await.map_err(|e| {
                BackendError::ExecutionError(1, format!("AUR RPC request failed: {e}"))
            })?;
            for pkg in res.results {
                if let Some((_, local_ver)) = chunk.iter().find(|(n, _)| n == &pkg.name) {
                    if crate::core::aur::is_newer(&pkg.version, local_ver) {
                        updates.push((pkg.name, local_ver.clone(), pkg.version));
                    } else if crate::core::aur::is_git_package(&pkg.name) {
                        let base = pkg.package_base.unwrap_or_else(|| pkg.name.clone());
                        git_candidates.push((pkg.name, base, local_ver.clone()));
                    }
                }
            }
        }

        let git_updates = crate::core::aur::check_git_updates(&git_candidates).await;
        for (name, _, local_ver) in git_candidates {
            if let Some(new_ver) = git_updates.get(&name) {
                updates.push((name, local_ver, new_ver.clone()));
            }
        }
        Ok(updates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_iso_pacman_history_lines() {
        let lines = vec![
            "[2026-11-25T18:34:28+0530] [ALPM] transaction started".to_string(),
            "[2026-11-25T18:34:28+0530] [ALPM] removed beeper-bin (1:4.3.308-1)".to_string(),
            "[2026-11-25T18:36:00+0530] [ALPM] reinstalled bar (1.0-1)".to_string(),
            "[2026-11-25T18:37:00+0530] [ALPM] upgraded foo (1.0-1 -> 2.0-1)".to_string(),
            "[2026-11-25T18:53:34+0530] [ALPM] installed zapfast-bin (0.21.3-1)".to_string(),
        ];
        let parsed = parse_pacman_history_lines(lines, 3);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].action, "installed");
        assert_eq!(parsed[0].package, "zapfast-bin");
        assert_eq!(parsed[0].version, "(0.21.3-1)");
        assert_eq!(parsed[1].action, "upgraded");
        assert_eq!(parsed[1].package, "foo");
        assert_eq!(parsed[2].action, "reinstalled");
        assert_eq!(parsed[2].package, "bar");
    }

    #[test]
    fn test_backend_lock_file_paths() {
        let pacman = PacmanBackend::new().unwrap();
        assert_eq!(pacman.lock_file_path(), Some("/var/lib/pacman/db.lck"));
        assert_eq!(
            crate::backend::apt::AptBackend::default().lock_file_path(),
            None
        );
    }

    #[test]
    fn test_atomic_upgrade_plans_and_parse_updates() {
        let pacman = PacmanBackend::new().unwrap();
        let opts = TxOptions {
            noconfirm: true,
            needed: true,
            ignore: vec!["linux".into()],
            ..Default::default()
        };

        let sync_plans = pacman.build_upgrade_plans_with_opts(true, &opts).unwrap();
        assert_eq!(sync_plans.len(), 1);
        assert_eq!(
            sync_plans[0].args,
            vec![
                "-Syu",
                "--noconfirm",
                "--needed",
                "--ignore",
                "linux",
                "--color=never"
            ]
        );

        let nosync_plans = pacman.build_upgrade_plans_with_opts(false, &opts).unwrap();
        assert_eq!(nosync_plans.len(), 1);
        assert_eq!(
            nosync_plans[0].args,
            vec![
                "-Su",
                "--noconfirm",
                "--needed",
                "--ignore",
                "linux",
                "--color=never"
            ]
        );

        let pkg_plans = pacman
            .build_install_upgraded_with_opts(&["bash"], &opts)
            .unwrap();
        assert_eq!(pkg_plans.len(), 1);
        assert_eq!(
            pkg_plans[0].args,
            vec![
                "-Syu",
                "--noconfirm",
                "bash",
                "--color=never",
                "--needed",
                "--ignore",
                "linux"
            ]
        );

        let local_plan = pacman
            .build_install_local_with_opts(
                std::path::Path::new("/tmp/demo-1.0-1-x86_64.pkg.tar.zst"),
                &opts,
            )
            .unwrap();
        assert_eq!(
            local_plan.args,
            vec![
                "-U",
                "--noconfirm",
                "--color=never",
                "--needed",
                "--ignore",
                "linux",
                "--",
                "/tmp/demo-1.0-1-x86_64.pkg.tar.zst"
            ]
        );

        let parsed = parse_update_lines(
            "bash 5.2-1 -> 5.3-1\nlinux 6.1-1 -> 6.2-1 [ignored]\nmalformed line\n",
        );
        assert_eq!(
            parsed,
            vec![("bash".into(), "5.2-1".into(), "5.3-1".into())]
        );
    }

    #[test]
    fn test_scratch_dir_cleanup_preserves_symlink_target() {
        let target = ScratchDir::new("haj-target-test").unwrap();
        let target_path = target.path().to_path_buf();
        let sentinel = target_path.join("sentinel.txt");
        std::fs::write(&sentinel, "keep-me").unwrap();

        let scratch_path = {
            let scratch = ScratchDir::new("haj-scratch-test").unwrap();
            scratch.link_local(&target_path).unwrap();
            assert!(scratch.path().join("sync").is_dir());
            assert!(scratch.path().join("local/sentinel.txt").is_file());
            scratch.path().to_path_buf()
        };

        assert!(!scratch_path.exists());
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep-me");
    }

    #[test]
    fn test_classify_qu_and_locate_outputs() {
        assert_eq!(
            classify_qu_output(true, 0, "vim 9.0-1 -> 9.1-1\n", "")
                .unwrap()
                .len(),
            1
        );
        assert!(classify_qu_output(false, 1, "", "").unwrap().is_empty());
        assert!(
            classify_qu_output(
                false,
                1,
                "",
                "warning: foo: local (2.0-1) is newer than extra (1.0-1)\n"
            )
            .unwrap()
            .is_empty()
        );
        assert!(classify_qu_output(false, 1, "", "error: failed to init transaction\n").is_err());

        assert!(
            classify_locate_output(
                false,
                1,
                "",
                "warning: database file for 'core' does not exist (use '-Fy' to download)\n"
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            classify_locate_output(false, 1, "", "error: failed to initialize alpm library\n")
                .is_err()
        );
    }

    #[test]
    fn test_pacman_purge_flag_in_remove_plan() {
        let backend = PacmanBackend::default();
        let rm = backend.build_remove(&["htop"]).unwrap();
        assert_eq!(rm.args[0], "-Rs");
        let purge = backend
            .build_remove_with_opts(
                &["htop"],
                &TxOptions {
                    purge: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(purge.args[0], "-Rns");

        let deps_inst = backend
            .build_install_with_opts(
                &["htop"],
                &TxOptions {
                    as_deps: true,
                    needed: true,
                    reinstall: true,
                    target_release: Some("extra".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(deps_inst.args.contains(&"--asdeps".to_string()));
        assert!(!deps_inst.args.contains(&"--needed".to_string()));
        assert!(deps_inst.args.contains(&"extra/htop".to_string()));
    }

    #[test]
    fn test_parse_pacman_verify_and_history_prev_version() {
        let warn_out = parse_pacman_verify(
            "bash: 100 total files, 1 missing file\nripgrep: 10 total files, 0 missing files\n",
            "warning: bash: /usr/bin/bash (No such file or directory)\n",
        );
        assert_eq!(warn_out.len(), 1);
        assert_eq!(warn_out[0].package, "bash");
        assert!(warn_out[0].detail.contains("/usr/bin/bash"));

        let summary_only = parse_pacman_verify(
            "nano: 40 total files, 2 missing files\nvim: 80 total files, 0 missing files\n",
            "",
        );
        assert_eq!(summary_only.len(), 1);
        assert_eq!(summary_only[0].package, "nano");

        let lines =
            vec!["[2026-11-25T18:37:00+0530] [ALPM] upgraded foo (1.0-1 -> 2.0-1)".to_string()];
        let parsed = parse_pacman_history_lines(lines, 5);
        assert_eq!(parsed[0].prev_version.as_deref(), Some("1.0-1"));

        let pac = PacmanBackend::default();
        assert_eq!(
            pac.build_inspect_archive(Path::new("/tmp/x.pkg.tar.zst"), false, None)
                .unwrap()
                .args[0],
            "-Qpi"
        );
        assert_eq!(
            pac.build_inspect_archive(Path::new("/tmp/x.pkg.tar.zst"), true, None)
                .unwrap()
                .args[0],
            "-Qpl"
        );
        assert_eq!(
            pac.build_inspect_archive(
                Path::new("/tmp/x.pkg.tar.zst"),
                false,
                Some(Path::new("/tmp/ex"))
            )
            .unwrap()
            .executable,
            "tar"
        );
        assert_eq!(pac.build_lint("PKGBUILD").unwrap().executable, "namcap");

        let syy = pac
            .build_update_with_opts(&TxOptions {
                force_sync: true,
                ..Default::default()
            })
            .unwrap();
        assert!(syy.requires_root);
        assert_eq!(syy.args[0], "-Syy");

        let syyu = pac
            .build_upgrade_plans_with_opts(
                true,
                &TxOptions {
                    force_sync: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(syyu[0].requires_root);
        assert_eq!(syyu[0].args[0], "-Syyu");

        let syyuu = pac
            .build_upgrade_plans_with_opts(
                true,
                &TxOptions {
                    force_sync: true,
                    allow_downgrades: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(syyuu[0].requires_root);
        assert_eq!(syyuu[0].args[0], "-Syyuu");

        let suu = pac
            .build_upgrade_plans_with_opts(
                false,
                &TxOptions {
                    allow_downgrades: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(suu[0].args[0], "-Suu");
    }
}
