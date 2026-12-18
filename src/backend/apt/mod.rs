pub mod parser;
use crate::backend::traits::{
    BackendError, Capabilities, CommandPlan, ConflictInfo, DoctorCheck, ExternalResolution,
    HistoryEntry, InstallSummary, LogEntry, PackageDetails, PackageManager, SystemStats, TxOptions,
    VerifyIssue,
};
use crate::core::package::PackageModel;
use async_trait::async_trait;
use std::collections::{HashMap, HashSet};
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
    } else if msg.contains("Error reading the CPU table") || msg.contains("cputable") {
        BackendError::ExecutionError(
            code,
            format!(
                "apt '--root' requires an initialized Debian/Ubuntu chroot (missing usr/share/dpkg/cputable): {}",
                msg.trim()
            ),
        )
    } else {
        BackendError::ExecutionError(code, msg)
    }
}

use tokio::process::Command;

fn push_dpkg_candidate(
    candidate: &std::path::Path,
    root: Option<&str>,
    canon_root: Option<&std::path::Path>,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    let mut push_abs = |p: &std::path::Path| {
        let s = p.to_string_lossy();
        let abs = if s.starts_with('/') {
            s.into_owned()
        } else {
            format!("/{s}")
        };
        if seen.insert(abs.clone()) {
            out.push(abs);
        }
    };

    if let Some(r) = root
        && let Ok(stripped) = candidate.strip_prefix(std::path::Path::new(r))
    {
        push_abs(stripped);
        return;
    }
    if let Some(cr) = canon_root
        && let Ok(stripped) = candidate.strip_prefix(cr)
    {
        push_abs(stripped);
        return;
    }
    if root.is_none() && candidate.is_absolute() {
        push_abs(candidate);
    }
}

fn apt_owns_candidate_paths(
    path: &str,
    root: Option<&str>,
    path_env: Option<&std::ffi::OsStr>,
) -> Vec<String> {
    use std::path::{Path, PathBuf};

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let canon_root = root.and_then(|r| Path::new(r).canonicalize().ok());
    let raw_path = Path::new(path);

    let resolve_parent_preserving_name = |p: &Path| -> Option<PathBuf> {
        let name = p.file_name()?;
        let parent = p.parent().filter(|par| !par.as_os_str().is_empty())?;
        let canon_parent = parent.canonicalize().ok()?;
        Some(canon_parent.join(name))
    };

    let push_with_resolutions = |p: &Path, out: &mut Vec<String>, seen: &mut HashSet<String>| {
        if p.is_absolute() || p.components().count() > 1 {
            let abs_probe = if p.is_absolute() {
                p.to_path_buf()
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(p))
                    .unwrap_or_else(|_| p.to_path_buf())
            };
            if let Some(preserved) = resolve_parent_preserving_name(&abs_probe) {
                push_dpkg_candidate(&preserved, root, canon_root.as_deref(), out, seen);
            }
            push_dpkg_candidate(&abs_probe, root, canon_root.as_deref(), out, seen);
            if let Ok(canon) = abs_probe.canonicalize() {
                push_dpkg_candidate(&canon, root, canon_root.as_deref(), out, seen);
            }
        }
    };

    if path.contains('/') {
        push_dpkg_candidate(raw_path, root, canon_root.as_deref(), &mut out, &mut seen);
        push_with_resolutions(raw_path, &mut out, &mut seen);
    } else if let Some(paths) = path_env {
        for dir in std::env::split_paths(paths) {
            let probe = if let Some(r) = root {
                let rel_dir = dir.to_string_lossy();
                Path::new(r)
                    .join(rel_dir.trim_start_matches('/'))
                    .join(path)
            } else {
                dir.join(path)
            };
            if probe.symlink_metadata().is_ok() {
                push_with_resolutions(&probe, &mut out, &mut seen);
            }
        }
    }

    out
}

fn apt_locale_env(noninteractive: bool) -> Vec<(String, String)> {
    let mut env = vec![("LC_ALL".to_string(), "C.UTF-8".to_string())];
    if noninteractive {
        env.push(("DEBIAN_FRONTEND".to_string(), "noninteractive".to_string()));
    }
    env
}

fn apt_plan(exec: &str, args: Vec<String>, requires_root: bool) -> CommandPlan {
    debug_assert_ne!(
        exec, "apt",
        "must not invoke bare `apt` (shadowed on Linux Mint)"
    );
    CommandPlan::new(exec, args, requires_root).with_env(apt_locale_env(requires_root))
}

pub(crate) fn is_mint_apt_wrapper(path: &std::path::Path) -> bool {
    path.is_file()
        && std::fs::read_to_string(path)
            .is_ok_and(|body| body.contains("linuxmint") || body.contains("mint"))
}

fn parse_deb_archive_filename(filename: &str) -> Option<(String, String)> {
    let stem = filename.strip_suffix(".deb")?;
    let mut parts = stem.rsplitn(3, '_');
    let _arch = parts.next().filter(|s| !s.is_empty())?;
    let raw_ver = parts.next().filter(|s| !s.is_empty())?;
    let name = parts.next().filter(|s| !s.is_empty())?;
    Some((name.to_string(), raw_ver.replace("%3a", ":")))
}

fn list_deb_candidates_in_dir(
    dir: &std::path::Path,
    package: &str,
) -> Vec<(std::path::PathBuf, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        if let Some((name, ver)) = parse_deb_archive_filename(&fname)
            && name == package
        {
            out.push((path, ver));
        }
    }
    out.sort_by(|a, b| crate::core::pacman::vercmp(&b.1, &a.1));
    out
}

fn format_apt_local_path(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    if path.is_absolute() || raw.contains('/') {
        raw.into_owned()
    } else {
        format!("./{raw}")
    }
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

fn apt_cmd_with_paths(program: &str, root: Option<&str>, config: Option<&str>) -> Command {
    debug_assert_ne!(
        program, "apt",
        "must not invoke bare `apt` (shadowed on Linux Mint)"
    );
    let mut cmd = Command::new(program);
    cmd.env("LC_ALL", "C.UTF-8").stdout(Stdio::piped());
    match program {
        "apt-get" | "apt-cache" | "apt-mark" => {
            if let Some(cfg) = config {
                cmd.args(["-c", cfg]);
            }
            if let Some(r) = root {
                cmd.args(["-o", &format!("RootDir={r}")]);
            }
        }
        "dpkg-query" | "dpkg" => {
            if let Some(r) = root {
                cmd.args(["--root", r]);
            }
        }
        _ => {}
    }
    cmd
}

async fn installed_packages_map(
    root: Option<&str>,
    config: Option<&str>,
) -> HashMap<String, PackageModel> {
    let Ok(output) = apt_cmd_with_paths("dpkg-query", root, config)
        .args([
            "-W",
            "-f=${binary:Package}\t${Version}\t${Status}\t${Installed-Size}\t${binary:Summary}\n",
        ])
        .output()
        .await
    else {
        return HashMap::new();
    };
    if !output.status.success() {
        return HashMap::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parser::parse_dpkg_query_list(&stdout)
        .into_iter()
        .map(|p| (p.name.clone(), p))
        .collect()
}

#[derive(Default)]
pub struct AptBackend {
    pub root: Option<String>,
    pub config: Option<String>,
}

impl AptBackend {
    pub fn with_paths(root: Option<String>, config: Option<String>) -> Result<Self, BackendError> {
        Ok(Self { root, config })
    }

    fn cmd(&self, program: &str) -> Command {
        apt_cmd_with_paths(program, self.root.as_deref(), self.config.as_deref())
    }

    fn merge_opts(&self, opts: Option<&TxOptions>) -> TxOptions {
        TxOptions::merged_with_paths(opts, self.root.as_deref(), self.config.as_deref())
    }
}

#[async_trait]
impl PackageManager for AptBackend {
    fn name(&self) -> &'static str {
        "apt"
    }

    fn catalog_scope(&self) -> String {
        crate::backend::traits::scoped_catalog_key(
            "apt",
            self.root.as_deref(),
            self.config.as_deref(),
        )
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
        let terms: Vec<&str> = query.split_whitespace().collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }

        let mut search_cmd = self.cmd("apt-cache");
        search_cmd.arg("search").arg("--").args(&terms);

        let (search_res, installed_map) = tokio::join!(
            search_cmd.output(),
            installed_packages_map(self.root.as_deref(), self.config.as_deref())
        );
        let output =
            search_res.map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if !output.status.success() {
            return Err(crate::backend::apt::handle_apt_error(
                output.status.code().unwrap_or(1),
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut results = parser::parse_apt_cache_search(&stdout);
        let mut missing_names = Vec::new();
        let mut seen_missing = HashSet::new();
        for pkg in &mut results {
            if let Some(inst) = installed_map.get(&pkg.name) {
                pkg.is_installed = true;
                pkg.version = inst.version.clone();
                pkg.size_mb = inst.size_mb;
            } else if seen_missing.insert(pkg.name.clone()) {
                missing_names.push(pkg.name.clone());
            }
        }

        if !missing_names.is_empty() {
            let mut candidate_versions = HashMap::new();
            for chunk in missing_names.chunks(500) {
                if let Ok(out) = self
                    .cmd("apt-cache")
                    .arg("policy")
                    .arg("--")
                    .args(chunk)
                    .output()
                    .await
                    && out.status.success()
                {
                    candidate_versions.extend(parser::parse_apt_cache_policy(
                        &String::from_utf8_lossy(&out.stdout),
                    ));
                }
            }
            for pkg in &mut results {
                if !pkg.is_installed
                    && let Some(ver) = candidate_versions.get(&pkg.name)
                {
                    pkg.version = ver.clone();
                }
            }
        }
        Ok(results)
    }

    async fn info(&self, package: &str) -> Result<Option<PackageModel>, BackendError> {
        Ok(self.details(package).await?.map(|d| d.package))
    }

    async fn details(&self, package: &str) -> Result<Option<PackageDetails>, BackendError> {
        let (show_res, dpkg_res) = tokio::join!(
            self.cmd("apt-cache")
                .args(["show", "--no-all-versions", "--", package])
                .output(),
            self.cmd("dpkg-query")
                .args([
                    "-W",
                    "-f=${Version}\t${Status}\t${Installed-Size}\n",
                    "--",
                    package
                ])
                .output(),
        );

        let output =
            show_res.map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let show_stdout = String::from_utf8_lossy(&output.stdout);
        let mut details = if output.status.success() {
            parser::parse_apt_cache_show_details(&show_stdout, package)
        } else {
            None
        };

        let mut is_installed = false;
        let mut installed_parts: Vec<String> = Vec::new();
        if let Ok(dpkg_out) = dpkg_res
            && dpkg_out.status.success()
        {
            let line = String::from_utf8_lossy(&dpkg_out.stdout);
            let parts: Vec<String> = line.trim().split('\t').map(str::to_string).collect();
            if parts.len() >= 2 && parts[1].contains("installed") {
                is_installed = true;
                installed_parts = parts;
            }
        }

        if is_installed {
            let (manual_res, rdepends_res) = tokio::join!(
                self.cmd("apt-mark")
                    .args(["showmanual", "--", package])
                    .output(),
                self.cmd("apt-cache")
                    .args([
                        "rdepends",
                        "--installed",
                        "--no-replaces",
                        "--no-suggests",
                        "--no-conflicts",
                        "--",
                        package,
                    ])
                    .output()
            );

            let d = details.get_or_insert_with(|| PackageDetails {
                package: PackageModel {
                    name: parser::strip_arch(package),
                    version: installed_parts[0].clone(),
                    repo: "local".to_string(),
                    is_installed: true,
                    ..Default::default()
                },
                ..Default::default()
            });
            d.package.is_installed = true;
            d.package.version = installed_parts[0].clone();
            if let Some(kib) = installed_parts
                .get(2)
                .and_then(|s| s.trim().parse::<f64>().ok())
                && d.package.size_mb == 0.0
            {
                d.package.size_mb = kib / 1024.0;
            }
            let is_manual = manual_res
                .as_ref()
                .is_ok_and(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty());
            d.install_reason = Some(
                if is_manual {
                    "Explicitly installed"
                } else {
                    "Installed as a dependency"
                }
                .to_string(),
            );
            if let Ok(rdep_out) = rdepends_res
                && rdep_out.status.success()
            {
                d.required_by =
                    parser::parse_apt_cache_rdepends(&String::from_utf8_lossy(&rdep_out.stdout));
            }
        }

        Ok(details)
    }

    async fn list_installed(&self) -> Result<Vec<PackageModel>, BackendError> {
        let output = self
            .cmd("dpkg-query")
            .args([
                "-W",
                "-f=${binary:Package}\t${Version}\t${Status}\t${Installed-Size}\t${binary:Summary}\n",
            ])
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

    async fn list_installed_filtered(
        &self,
        explicit: bool,
        deps: bool,
        foreign: bool,
    ) -> Result<Vec<PackageModel>, BackendError> {
        let mut installed = self.list_installed().await?;
        if explicit && !deps {
            if let Ok(out) = self.cmd("apt-mark").arg("showmanual").output().await {
                let manual: HashSet<String> = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(parser::strip_arch)
                    .collect();
                installed.retain(|p| manual.contains(&p.name));
            }
        } else if deps
            && !explicit
            && let Ok(out) = self.cmd("apt-mark").arg("showauto").output().await
        {
            let auto: HashSet<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(parser::strip_arch)
                .collect();
            installed.retain(|p| auto.contains(&p.name));
        }

        if foreign && !installed.is_empty() {
            let names: Vec<String> = installed.iter().map(|p| p.name.clone()).collect();
            let mut repo_backed = HashSet::new();
            let mut probed_ok = false;
            for chunk in names.chunks(500) {
                if let Ok(out) = self
                    .cmd("apt-cache")
                    .arg("policy")
                    .arg("--")
                    .args(chunk)
                    .output()
                    .await
                    && out.status.success()
                {
                    probed_ok = true;
                    repo_backed.extend(parser::parse_apt_policy_repo_backed(
                        &String::from_utf8_lossy(&out.stdout),
                    ));
                }
            }
            if probed_ok {
                installed.retain(|p| !repo_backed.contains(&p.name));
            }
        }

        Ok(installed)
    }

    async fn get_all_packages(&self) -> Result<(Vec<PackageModel>, usize, usize), BackendError> {
        let (installed_map, dump_res, updates_res) = tokio::join!(
            installed_packages_map(self.root.as_deref(), self.config.as_deref()),
            self.cmd("apt-cache").arg("dumpavail").output(),
            self.check_native_updates()
        );

        let updates = updates_res.unwrap_or_default();
        let updates_count = updates.len();
        let installed_count = installed_map.len();
        let upgradable: HashSet<String> = updates.into_iter().map(|(n, _, _)| n).collect();

        let all = match dump_res {
            Ok(out) if out.status.success() => tokio::task::spawn_blocking(move || {
                let stdout = String::from_utf8_lossy(&out.stdout);
                parser::parse_apt_dumpavail(&stdout, &installed_map, &upgradable)
            })
            .await
            .unwrap_or_default(),
            _ => installed_map
                .into_values()
                .map(|mut p| {
                    p.is_upgradable = upgradable.contains(&p.name);
                    p
                })
                .collect(),
        };
        Ok((all, installed_count, updates_count))
    }

    async fn get_install_summaries(
        &self,
        packages: &[&str],
    ) -> Result<Vec<InstallSummary>, BackendError> {
        let mut cmd = self.cmd("apt-get");
        cmd.args(["install", "-s", "-V", "-o", "Debug::NoLocking=true"]);
        for pkg in packages {
            cmd.arg(pkg);
        }
        let output = cmd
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
        Ok(parser::parse_apt_get_install_dry_run(&stdout))
    }

    async fn detect_conflicts(&self, packages: &[&str]) -> Result<Vec<ConflictInfo>, BackendError> {
        let mut cmd = self.cmd("apt-get");
        cmd.args(["install", "-s", "-o", "Debug::NoLocking=true"]);
        for pkg in packages {
            cmd.arg(pkg);
        }
        let output = cmd
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let conflicts = parser::parse_apt_conflicts(&stdout, packages);
        if conflicts.is_empty() && !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() {
                return Err(crate::backend::apt::handle_apt_error(
                    output.status.code().unwrap_or(1),
                    stderr.to_string(),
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
        let merged = self.merge_opts(Some(opts));
        let mut args = vec!["install".to_string()];
        if merged.noconfirm {
            args.push("-y".to_string());
        }
        if merged.reinstall {
            args.push("--reinstall".to_string());
        } else if merged.needed {
            args.push("--no-upgrade".to_string());
        }
        if let Some(ref rel) = merged.target_release {
            args.push("-t".to_string());
            args.push(rel.clone());
        }
        apply_apt_opts(&mut args, &merged);
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_install_plans_with_opts(
        &self,
        packages: &[&str],
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let mut plans = vec![self.build_install_with_opts(packages, &merged)?];
        if merged.as_deps && !packages.is_empty() {
            let mut mark_args = vec!["auto".to_string()];
            apply_apt_opts(&mut mark_args, &merged);
            mark_args.push("--".to_string());
            mark_args.extend(packages.iter().map(|s| s.to_string()));
            plans.push(CommandPlan::new("apt-mark", mark_args, true));
        }
        Ok(plans)
    }

    fn build_install_upgraded_with_opts(
        &self,
        packages: &[&str],
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let mut plans = vec![self.build_update_with_opts(&merged)?];
        plans.extend(self.build_install_plans_with_opts(packages, &merged)?);
        Ok(plans)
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
        let merged = self.merge_opts(Some(opts));
        let sub = if merged.purge { "purge" } else { "remove" };
        let mut args = vec![sub.to_string(), "--auto-remove".to_string()];
        if merged.noconfirm {
            args.push("-y".to_string());
        }
        apply_apt_opts(&mut args, &merged);
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_update(&self) -> Result<CommandPlan, BackendError> {
        self.build_update_with_opts(&TxOptions::default())
    }

    fn build_update_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let mut args = vec!["update".to_string()];
        apply_apt_opts(&mut args, &merged);
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_upgrade(&self) -> Result<CommandPlan, BackendError> {
        self.build_upgrade_with_opts(&TxOptions {
            noconfirm: true,
            ..Default::default()
        })
    }

    fn build_upgrade_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let mut args = if merged.full_upgrade {
            vec!["dist-upgrade".to_string()]
        } else {
            vec!["upgrade".to_string(), "--with-new-pkgs".to_string()]
        };
        if merged.noconfirm {
            args.push("-y".to_string());
        }
        if merged.allow_downgrades {
            args.push("--allow-downgrades".to_string());
        }
        if let Some(ref rel) = merged.target_release {
            args.push("-t".to_string());
            args.push(rel.clone());
        }
        apply_apt_opts(&mut args, &merged);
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
        let merged = self.merge_opts(Some(opts));
        let mut args = vec!["install".to_string()];
        if merged.noconfirm {
            args.push("-y".to_string());
        }
        if merged.needed {
            args.push("--no-upgrade".to_string());
        }
        if merged.allow_downgrades {
            args.push("--allow-downgrades".to_string());
        }
        apply_apt_opts(&mut args, &merged);
        args.push(format_apt_local_path(path));
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_fetch(&self, packages: &[&str]) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(None);
        let mut args = vec!["download".to_string()];
        apply_apt_opts(&mut args, &merged);
        args.push("--".to_string());
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(CommandPlan::new("apt-get", args, false).with_env(apt_locale_env(false)))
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
        let merged = self.merge_opts(Some(opts));
        let sub = if keep == 0 { "clean" } else { "autoclean" };
        let mut args = vec![sub.to_string()];
        apply_apt_opts(&mut args, &merged);
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_clean_orphans(&self) -> Result<CommandPlan, BackendError> {
        self.build_clean_orphans_with_opts(&TxOptions {
            noconfirm: true,
            ..Default::default()
        })
    }

    fn build_clean_orphans_with_opts(&self, opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let mut args = vec!["autoremove".to_string()];
        if merged.purge {
            args.push("--purge".to_string());
        }
        if merged.noconfirm {
            args.push("-y".to_string());
        }
        apply_apt_opts(&mut args, &merged);
        Ok(apt_plan("apt-get", args, true))
    }

    fn build_mark_explicit(&self, package: &str) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["manual".to_string()];
        apply_apt_opts(&mut args, &self.merge_opts(None));
        args.push("--".to_string());
        args.push(package.to_string());
        Ok(CommandPlan::new("apt-mark", args, true))
    }

    fn build_mark_dependency(&self, package: &str) -> Result<CommandPlan, BackendError> {
        let mut args = vec!["auto".to_string()];
        apply_apt_opts(&mut args, &self.merge_opts(None));
        args.push("--".to_string());
        args.push(package.to_string());
        Ok(CommandPlan::new("apt-mark", args, true))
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
        let merged = self.merge_opts(Some(opts));
        let mut args = vec!["install".to_string(), "--allow-downgrades".to_string()];
        if merged.noconfirm {
            args.push("-y".to_string());
        }
        apply_apt_opts(&mut args, &merged);
        args.push(format!("{package}={version}"));
        Ok(apt_plan("apt-get", args, true))
    }

    async fn pre_query_check(
        &self,
        root: Option<&str>,
        dry_run: bool,
        noconfirm: bool,
        verbose: bool,
    ) {
        use crossterm::style::Stylize;
        use std::io::IsTerminal;

        let eff_root = root.or(self.root.as_deref());
        let lists_dir = crate::backend::traits::rooted_path(eff_root, "/var/lib/apt/lists");
        if !lists_dir.exists() {
            return;
        }
        let newest = crate::backend::traits::newest_mtime_epoch(&lists_dir, None, false);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        const SEVEN_DAYS: i64 = 7 * 24 * 60 * 60;

        let reason = match newest {
            None => Some("package lists are missing."),
            Some(ts) if now.saturating_sub(ts) > SEVEN_DAYS => {
                Some("package lists are stale (older than 7 days).")
            }
            _ => None,
        };
        let Some(msg) = reason else {
            return;
        };
        println!("{} {}", "::".yellow(), msg);

        if dry_run || noconfirm || !std::io::stdin().is_terminal() {
            return;
        }
        if crate::core::ui::prompt_confirm("sync package databases now? [Y/n]") {
            let sync_opts = TxOptions {
                noconfirm: true,
                root: root.map(str::to_string).or_else(|| self.root.clone()),
                config: self.config.clone(),
                ..Default::default()
            };
            if let Ok(plan) = self.build_update_with_opts(&sync_opts) {
                crate::core::process::execute_or_exit(
                    &plan,
                    "updating repositories...",
                    "repositories synced successfully.",
                    false,
                    verbose,
                )
                .await;
            }
        }
    }

    fn locate_empty_hint(&self) -> Option<&'static str> {
        Some("you may need to update file index via 'apt-file update'")
    }

    fn list_downgrade_candidates(&self, package: &str) -> Vec<(std::path::PathBuf, String)> {
        let cache_dir =
            crate::backend::traits::rooted_path(self.root.as_deref(), "/var/cache/apt/archives");
        list_deb_candidates_in_dir(&cache_dir, package)
    }

    fn select_downgrade_target(&self, package: &str) -> Option<std::path::PathBuf> {
        let candidates = self.list_downgrade_candidates(package);
        let mut cmd = std::process::Command::new("dpkg-query");
        if let Some(ref r) = self.root {
            cmd.args(["--root", r]);
        }
        let current = cmd
            .args(["-W", "-f=${Version}", "--", package])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
        crate::core::downgrade::prompt_downgrade_selection(package, current.as_deref(), &candidates)
    }

    fn build_interactive_downgrade(&self, _package: &str) -> Result<CommandPlan, BackendError> {
        Err(BackendError::NotSupported(
            "apt does not support interactive downgrades".into(),
        ))
    }

    async fn toggle_mark(
        &self,
        package: &str,
    ) -> Result<(CommandPlan, &'static str), BackendError> {
        let out = self
            .cmd("apt-mark")
            .args(["showmanual", package])
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if !String::from_utf8_lossy(&out.stdout).trim().is_empty() {
            Ok((self.build_mark_dependency(package)?, "dependency"))
        } else {
            Ok((self.build_mark_explicit(package)?, "explicit"))
        }
    }

    async fn check_native_updates(&self) -> Result<Vec<(String, String, String)>, BackendError> {
        let output = self
            .cmd("apt-get")
            .args([
                "-s",
                "-o",
                "Debug::NoLocking=true",
                "upgrade",
                "--with-new-pkgs",
            ])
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
        Ok(parser::parse_apt_upgrades(&stdout))
    }

    async fn get_orphan_count(&self) -> Result<usize, BackendError> {
        let output = self
            .cmd("apt-get")
            .args(["-s", "-o", "Debug::NoLocking=true", "autoremove"])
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
        Ok(parser::parse_apt_autoremove(&stdout).len())
    }

    async fn list_orphans(&self) -> Result<Vec<PackageModel>, BackendError> {
        let (autoremove_res, installed_map) = tokio::join!(
            self.cmd("apt-get")
                .args(["-s", "-o", "Debug::NoLocking=true", "autoremove"])
                .output(),
            installed_packages_map(self.root.as_deref(), self.config.as_deref())
        );
        let output =
            autoremove_res.map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if !output.status.success() {
            return Err(crate::backend::apt::handle_apt_error(
                output.status.code().unwrap_or(1),
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let names = parser::parse_apt_autoremove(&stdout);
        Ok(names
            .into_iter()
            .map(|name| {
                installed_map.get(&name).cloned().unwrap_or(PackageModel {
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
        let candidates = apt_owns_candidate_paths(
            path,
            self.root.as_deref(),
            std::env::var_os("PATH").as_deref(),
        );
        for candidate in candidates {
            let output = self
                .cmd("dpkg")
                .args(["-S", &candidate])
                .output()
                .await
                .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(first_owner) = parser::parse_dpkg_owner(&stdout) {
                    return self.info(&first_owner).await;
                }
            }
        }
        Ok(None)
    }

    async fn list_files(&self, package: &str) -> Result<Vec<String>, BackendError> {
        let output = self
            .cmd("dpkg")
            .args(["-L", "--", package])
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if !output.status.success() {
            return Err(BackendError::NotFound(format!(
                "package '{package}' not installed"
            )));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().map(|s| s.to_string()).collect())
    }

    async fn list_remote_files(&self, package: &str) -> Result<Vec<String>, BackendError> {
        let output = self
            .cmd("apt-file")
            .args(["list", "--", package])
            .output()
            .await
            .map_err(|_| BackendError::NotSupported("apt-file is not installed".into()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("cache is empty") || stderr.contains("apt-file update") {
                return Ok(Vec::new());
            }
            if !stderr.trim().is_empty() {
                return Err(crate::backend::apt::handle_apt_error(
                    output.status.code().unwrap_or(1),
                    stderr.to_string(),
                ));
            }
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().map(|s| s.to_string()).collect())
    }

    async fn get_changelog(&self, package: &str) -> Result<String, BackendError> {
        let output = self
            .cmd("apt-get")
            .args(["changelog", "--", package])
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(if stderr.is_empty() {
                BackendError::NotFound(format!("no changelog available for '{package}'"))
            } else {
                crate::backend::apt::handle_apt_error(output.status.code().unwrap_or(1), stderr)
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn list_repo_packages(&self, repo: &str) -> Result<Vec<PackageModel>, BackendError> {
        let idx_out = self
            .cmd("apt-get")
            .args([
                "indextargets",
                "--format",
                "$(IDENTIFIER)\t$(SUITE)\t$(CODENAME)\t$(COMPONENT)\t$(FILENAME)",
            ])
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if !idx_out.status.success() {
            return Err(crate::backend::apt::handle_apt_error(
                idx_out.status.code().unwrap_or(1),
                String::from_utf8_lossy(&idx_out.stderr).to_string(),
            ));
        }
        let files = parser::parse_apt_indextargets(&String::from_utf8_lossy(&idx_out.stdout), repo);
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let installed_map =
            installed_packages_map(self.root.as_deref(), self.config.as_deref()).await;
        let mut combined = String::new();
        for file in files {
            if let Ok(out) = self
                .cmd("/usr/lib/apt/apt-helper")
                .args(["cat-file", &file])
                .output()
                .await
                && out.status.success()
            {
                combined.push_str(&String::from_utf8_lossy(&out.stdout));
                combined.push('\n');
            }
        }
        let mut pkgs = parser::parse_apt_dumpavail(&combined, &installed_map, &HashSet::new());
        for p in &mut pkgs {
            p.repo = repo.to_string();
        }
        pkgs.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(pkgs)
    }

    async fn what_provides(&self, capability: &str) -> Result<Vec<PackageModel>, BackendError> {
        let (showpkg_res, installed_map) = tokio::join!(
            self.cmd("apt-cache")
                .args(["showpkg", "--", capability])
                .output(),
            installed_packages_map(self.root.as_deref(), self.config.as_deref())
        );
        let output =
            showpkg_res.map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        let mut results: Vec<PackageModel> =
            parser::parse_apt_cache_showpkg_provides(&String::from_utf8_lossy(&output.stdout))
                .into_iter()
                .map(|(name, version)| {
                    let inst = installed_map.get(&name);
                    PackageModel {
                        name: name.clone(),
                        version: inst.map_or(version, |p| p.version.clone()),
                        repo: "apt".to_string(),
                        is_installed: inst.is_some(),
                        is_upgradable: false,
                        size_mb: inst.map_or(0.0, |p| p.size_mb),
                        desc: inst.and_then(|p| p.desc.clone()),
                    }
                })
                .collect();
        results.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(results)
    }

    async fn verify_packages(
        &self,
        package: Option<&str>,
        thorough: bool,
    ) -> Result<Vec<VerifyIssue>, BackendError> {
        if thorough && crate::core::binary_in_path("debsums") {
            let mut cmd = tokio::process::Command::new("debsums");
            cmd.env("LC_ALL", "C.UTF-8").arg("-s");
            if let Some(ref r) = self.root {
                cmd.arg(format!("--root={r}"));
            }
            if let Some(pkg) = package {
                cmd.arg(pkg);
            }
            let out = cmd
                .output()
                .await
                .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Ok(parser::parse_debsums_output(&stdout, &stderr));
        }

        let mut cmd = self.cmd("dpkg");
        cmd.arg("--verify");
        if let Some(pkg) = package {
            cmd.args(["--", pkg]);
        }
        let out = cmd
            .output()
            .await
            .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() && stdout.trim().is_empty() && stderr.contains("is not installed")
        {
            return Err(BackendError::NotFound(stderr.trim().to_string()));
        }
        Ok(parser::parse_dpkg_verify(&stdout))
    }

    fn build_fix(&self, opts: &TxOptions) -> Result<Vec<CommandPlan>, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let mut dpkg_args = Vec::new();
        if let Some(ref r) = merged.root {
            dpkg_args.push("--root".to_string());
            dpkg_args.push(r.clone());
        }
        dpkg_args.extend(["--configure".to_string(), "-a".to_string()]);
        let dpkg_plan = CommandPlan::new("dpkg", dpkg_args, true).with_env(apt_locale_env(true));

        let mut fix_args = vec!["install".to_string(), "--fix-broken".to_string()];
        if merged.noconfirm {
            fix_args.push("-y".to_string());
        }
        apply_apt_opts(&mut fix_args, &merged);
        let apt_fix = apt_plan("apt-get", fix_args, true);
        Ok(vec![dpkg_plan, apt_fix])
    }

    async fn list_holds(&self) -> Result<Vec<String>, BackendError> {
        let out = self
            .cmd("apt-mark")
            .arg("showhold")
            .output()
            .await
            .map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        if !out.status.success() {
            return Err(crate::backend::apt::handle_apt_error(
                out.status.code().unwrap_or(1),
                String::from_utf8_lossy(&out.stderr).to_string(),
            ));
        }
        let mut pkgs: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(parser::strip_arch)
            .filter(|s| !s.is_empty())
            .collect();
        pkgs.sort();
        pkgs.dedup();
        Ok(pkgs)
    }

    fn build_hold_with_opts(
        &self,
        packages: &[&str],
        hold: bool,
        opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        let merged = self.merge_opts(Some(opts));
        let mut args = vec![if hold { "hold" } else { "unhold" }.to_string()];
        apply_apt_opts(&mut args, &merged);
        args.push("--".to_string());
        args.extend(packages.iter().map(|s| s.to_string()));
        Ok(apt_plan("apt-mark", args, true))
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
                "dpkg-deb",
                vec!["-x".into(), archive_str, dir.to_string_lossy().to_string()],
                false,
            ));
        }
        let flag = if files { "-c" } else { "-I" };
        Ok(CommandPlan::new(
            "dpkg",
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
        let merged = self.merge_opts(Some(opts));
        let mut plans = Vec::new();
        if build_deps {
            let mut bd_args = vec!["build-dep".to_string()];
            if merged.noconfirm {
                bd_args.push("-y".to_string());
            }
            apply_apt_opts(&mut bd_args, &merged);
            bd_args.push("--".to_string());
            bd_args.push(package.to_string());
            plans.push(apt_plan("apt-get", bd_args, true));
        }
        if build || !build_deps {
            let mut src_args = vec!["source".to_string()];
            if build {
                src_args.push("--compile".to_string());
                if merged.noconfirm {
                    src_args.push("-y".to_string());
                }
            }
            apply_apt_opts(&mut src_args, &merged);
            src_args.push("--".to_string());
            src_args.push(package.to_string());
            plans.push(apt_plan("apt-get", src_args, false));
        }
        Ok(plans)
    }

    fn build_lint(&self, target: &str) -> Result<CommandPlan, BackendError> {
        Ok(CommandPlan::new("lintian", vec![target.to_string()], false))
    }

    async fn locate_file(&self, query: &str) -> Result<Vec<String>, BackendError> {
        let output = self
            .cmd("apt-file")
            .args(["search", "--", query])
            .output()
            .await
            .map_err(|_| BackendError::NotSupported("apt-file is not installed".into()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("cache is empty") || stderr.contains("apt-file update") {
                return Ok(Vec::new());
            }
            if !stderr.trim().is_empty() {
                return Err(crate::backend::apt::handle_apt_error(
                    output.status.code().unwrap_or(1),
                    stderr.to_string(),
                ));
            }
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().map(|s| s.to_string()).collect())
    }

    async fn list_group_or_meta(&self, _name: &str) -> Result<Vec<PackageModel>, BackendError> {
        Err(BackendError::NotSupported(
            "Package groups not supported by apt".into(),
        ))
    }

    async fn get_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, BackendError> {
        let path =
            crate::backend::traits::rooted_path(self.root.as_deref(), "/var/log/apt/history.log");
        let Ok(content) = tokio::fs::read_to_string(&path).await else {
            return Ok(Vec::new());
        };
        let mut entries = parser::parse_history_log(&content);
        entries.reverse();
        entries.truncate(limit);
        Ok(entries)
    }

    async fn get_log(&self, lines: usize) -> Result<Vec<LogEntry>, BackendError> {
        let path =
            crate::backend::traits::rooted_path(self.root.as_deref(), "/var/log/apt/term.log");
        let Ok(content) = tokio::fs::read_to_string(&path).await else {
            return Ok(Vec::new());
        };
        let all: Vec<&str> = content.lines().collect();
        let start = all.len().saturating_sub(lines);
        Ok(all[start..]
            .iter()
            .map(|s| LogEntry {
                timestamp: String::new(),
                message: (*s).to_string(),
            })
            .collect())
    }

    async fn get_stats(&self) -> Result<SystemStats, BackendError> {
        let (explicit, auto) = tokio::join!(
            self.cmd("apt-mark").arg("showmanual").output(),
            self.cmd("apt-mark").arg("showauto").output()
        );
        let explicit =
            explicit.map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let auto = auto.map_err(|e| crate::backend::apt::handle_apt_error(1, e.to_string()))?;
        let explicit_count = String::from_utf8_lossy(&explicit.stdout).lines().count();
        let auto_count = String::from_utf8_lossy(&auto.stdout).lines().count();
        Ok(SystemStats {
            explicit: explicit_count,
            dependencies: auto_count,
            total: explicit_count + auto_count,
        })
    }

    fn cache_size(&self) -> Option<String> {
        let dir =
            crate::backend::traits::rooted_path(self.root.as_deref(), "/var/cache/apt/archives");
        dir.exists().then(|| {
            crate::backend::traits::format_byte_size(crate::backend::traits::dir_size_bytes(&dir))
        })
    }

    fn last_sync_timestamp(&self) -> Option<i64> {
        let dir = crate::backend::traits::rooted_path(self.root.as_deref(), "/var/lib/apt/lists");
        crate::backend::traits::newest_mtime_epoch(&dir, None, false)
    }

    async fn doctor_checks(&self) -> Vec<DoctorCheck> {
        let mut checks = Vec::new();
        if let Some(ref root) = self.root {
            let cputable =
                crate::backend::traits::rooted_path(Some(root), "/usr/share/dpkg/cputable");
            let status = crate::backend::traits::rooted_path(Some(root), "/var/lib/dpkg/status");
            let ok = cputable.is_file() && status.is_file();
            if !ok {
                checks.push(DoctorCheck {
                    name: "apt chroot root".to_string(),
                    ok: false,
                    detail: format!(
                        "'{root}' is missing usr/share/dpkg/cputable or var/lib/dpkg/status"
                    ),
                });
            }
        }
        let (audit_res, apt_check_res) = tokio::join!(
            self.cmd("dpkg").arg("--audit").output(),
            self.cmd("apt-get")
                .args(["-o", "Debug::NoLocking=true", "check"])
                .output()
        );

        match audit_res {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let ok = out.status.success() && stdout.is_empty();
                let detail = if ok {
                    "no broken dpkg packages".to_string()
                } else if !stdout.is_empty() {
                    stdout
                        .lines()
                        .next()
                        .unwrap_or("dpkg audit warning")
                        .to_string()
                } else {
                    stderr
                };
                checks.push(DoctorCheck {
                    name: "dpkg audit".to_string(),
                    ok,
                    detail,
                });
            }
            Err(e) => checks.push(DoctorCheck {
                name: "dpkg audit".to_string(),
                ok: false,
                detail: format!("failed to run dpkg --audit: {e}"),
            }),
        }

        match apt_check_res {
            Ok(out) => {
                let ok = out.status.success();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                checks.push(DoctorCheck {
                    name: "apt dependency check".to_string(),
                    ok,
                    detail: if ok {
                        "dependency tree consistent".to_string()
                    } else if stderr.is_empty() {
                        format!("apt-get check exited {}", out.status.code().unwrap_or(1))
                    } else {
                        stderr
                            .lines()
                            .next()
                            .unwrap_or("apt-get check failed")
                            .to_string()
                    },
                });
            }
            Err(e) => checks.push(DoctorCheck {
                name: "apt dependency check".to_string(),
                ok: false,
                detail: format!("failed to run apt-get check: {e}"),
            }),
        }

        let mint_path =
            crate::backend::traits::rooted_path(self.root.as_deref(), "/usr/local/bin/apt");
        if is_mint_apt_wrapper(&mint_path) {
            checks.push(DoctorCheck {
                name: "mint apt wrapper".to_string(),
                ok: true,
                detail: "detected /usr/local/bin/apt; safely bypassed via apt-get/apt-cache"
                    .to_string(),
            });
        }

        checks
    }
}

impl AptBackend {
    pub fn new() -> Result<Self, BackendError> {
        Ok(Self::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apt_command_plans_and_root_config_merging() {
        let backend =
            AptBackend::with_paths(Some("/mnt/deb".into()), Some("/etc/custom-apt.conf".into()))
                .unwrap();
        assert_ne!(backend.catalog_scope(), "apt");

        let down = backend
            .build_downgrade_with_opts(
                "bash",
                "5.2-1",
                &TxOptions {
                    noconfirm: false,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(down.args.contains(&"--allow-downgrades".to_string()));
        assert!(!down.args.contains(&"-y".to_string()));
        assert!(down.args.contains(&"/etc/custom-apt.conf".to_string()));
        assert!(down.args.contains(&"RootDir=/mnt/deb".to_string()));
        assert!(down.args.contains(&"bash=5.2-1".to_string()));

        let bare = backend
            .build_install_local(std::path::Path::new("wikid.deb"))
            .unwrap();
        assert!(bare.args.contains(&"./wikid.deb".to_string()));

        let abs = backend
            .build_install_local(std::path::Path::new("/tmp/wikid.deb"))
            .unwrap();
        assert!(abs.args.contains(&"/tmp/wikid.deb".to_string()));

        let needed = backend
            .build_install_with_opts(
                &["htop"],
                &TxOptions {
                    noconfirm: true,
                    needed: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(needed.args.contains(&"--no-upgrade".to_string()));

        let asdeps = backend
            .build_install_plans_with_opts(
                &["htop"],
                &TxOptions {
                    noconfirm: true,
                    as_deps: true,
                    reinstall: true,
                    target_release: Some("noble-backports".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(asdeps.len(), 2);
        assert!(asdeps[0].args.contains(&"--reinstall".to_string()));
        assert!(
            asdeps[0]
                .args
                .windows(2)
                .any(|w| w == ["-t", "noble-backports"])
        );
        assert_eq!(asdeps[1].executable, "apt-mark");
        assert_eq!(asdeps[1].args[0], "auto");

        let full_up = backend
            .build_upgrade_with_opts(&TxOptions {
                noconfirm: true,
                full_upgrade: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(full_up.args[0], "dist-upgrade");

        let local_down = backend
            .build_install_local_with_opts(
                std::path::Path::new("/var/cache/apt/archives/vim_2%3a9.1-1_amd64.deb"),
                &TxOptions {
                    noconfirm: true,
                    allow_downgrades: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(local_down.args.contains(&"--allow-downgrades".to_string()));

        assert_eq!(
            parse_deb_archive_filename("vim_2%3a9.1.0-1ubuntu1_amd64.deb"),
            Some(("vim".to_string(), "2:9.1.0-1ubuntu1".to_string()))
        );
        assert_eq!(parse_deb_archive_filename("broken.deb"), None);

        let up = backend.build_upgrade().unwrap();
        assert!(up.args.contains(&"--with-new-pkgs".to_string()));
        let rm = backend.build_remove(&["htop"]).unwrap();
        assert!(rm.args.contains(&"--auto-remove".to_string()));
        let purge = backend
            .build_remove_with_opts(
                &["htop"],
                &TxOptions {
                    noconfirm: true,
                    purge: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(purge.args[0], "purge");
        let purge_orphans = backend
            .build_clean_orphans_with_opts(&TxOptions {
                noconfirm: true,
                purge: true,
                ..Default::default()
            })
            .unwrap();
        assert!(purge_orphans.args.contains(&"--purge".to_string()));

        let plans = vec![
            backend.build_install(&["htop"]).unwrap(),
            rm,
            backend.build_update().unwrap(),
            up,
            backend.build_fetch(&["htop"]).unwrap(),
            backend.build_clean().unwrap(),
            backend.build_clean_keep(2).unwrap(),
            backend.build_clean_orphans().unwrap(),
            backend.build_mark_explicit("htop").unwrap(),
            backend.build_mark_dependency("htop").unwrap(),
            down,
            local_down,
        ];
        for plan in plans {
            assert_ne!(
                plan.executable, "apt",
                "APT plans must bypass bare `apt` wrapper: {:?}",
                plan.args
            );
        }

        let err = handle_apt_error(100, "E: Error reading the CPU table".into()).to_string();
        assert!(err.contains("initialized Debian/Ubuntu chroot"));
        let locked =
            handle_apt_error(100, "Could not get lock /var/lib/dpkg/lock".into()).to_string();
        assert!(locked.contains("locked by another process"));

        let fix_plans = backend
            .build_fix(&TxOptions {
                noconfirm: true,
                root: Some("/mnt/ubuntu".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(fix_plans.len(), 2);
        assert_eq!(fix_plans[0].executable, "dpkg");
        assert!(
            fix_plans[0]
                .args
                .windows(2)
                .any(|w| w == ["--root", "/mnt/ubuntu"])
        );
        assert_eq!(fix_plans[1].executable, "apt-get");
        assert!(fix_plans[1].args.contains(&"--fix-broken".to_string()));

        let hold_plan = backend
            .build_hold_with_opts(&["linux-image-generic"], true, &TxOptions::default())
            .unwrap();
        assert_eq!(hold_plan.executable, "apt-mark");
        assert_eq!(hold_plan.args[0], "hold");
        let unhold_plan = backend
            .build_hold_with_opts(&["linux-image-generic"], false, &TxOptions::default())
            .unwrap();
        assert_eq!(unhold_plan.executable, "apt-mark");
        assert_eq!(unhold_plan.args[0], "unhold");

        let inspect_meta = backend
            .build_inspect_archive(std::path::Path::new("/tmp/foo.deb"), false, None)
            .unwrap();
        assert_eq!(inspect_meta.executable, "dpkg");
        assert_eq!(inspect_meta.args, vec!["-I", "/tmp/foo.deb"]);
        let inspect_files = backend
            .build_inspect_archive(std::path::Path::new("/tmp/foo.deb"), true, None)
            .unwrap();
        assert_eq!(inspect_files.args[0], "-c");
        let extract_deb = backend
            .build_inspect_archive(
                std::path::Path::new("/tmp/foo.deb"),
                false,
                Some(std::path::Path::new("/tmp/out")),
            )
            .unwrap();
        assert_eq!(extract_deb.executable, "dpkg-deb");
        assert_eq!(extract_deb.args[0], "-x");

        let src_plans = backend
            .build_source_plans(
                "htop",
                true,
                true,
                &TxOptions {
                    noconfirm: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(src_plans.len(), 2);
        assert_eq!(src_plans[0].args[0], "build-dep");
        assert_eq!(src_plans[1].args[0], "source");
        assert!(src_plans[1].args.contains(&"--compile".to_string()));
        assert_eq!(backend.build_lint("foo.deb").unwrap().executable, "lintian");

        let up_down = backend
            .build_upgrade_with_opts(&TxOptions {
                noconfirm: true,
                allow_downgrades: true,
                ..Default::default()
            })
            .unwrap();
        assert!(up_down.args.contains(&"--allow-downgrades".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn test_apt_owns_candidate_paths_resolves_usrmerge_and_symlinks() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!("haj_apt_owns_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let usr_bin = base.join("usr/bin");
        std::fs::create_dir_all(&usr_bin).unwrap();
        let dash = usr_bin.join("dash");
        std::fs::write(&dash, "").unwrap();
        symlink("dash", usr_bin.join("sh")).unwrap();
        symlink("usr/bin", base.join("bin")).unwrap();

        let root_str = base.to_string_lossy().to_string();
        let cands = apt_owns_candidate_paths(
            &format!("{root_str}/bin/sh"),
            Some(&root_str),
            Some(std::ffi::OsStr::new("/usr/bin")),
        );
        assert!(cands.iter().any(|c| c == "/usr/bin/sh"));
        assert!(cands.iter().any(|c| c == "/usr/bin/dash"));

        let bare = apt_owns_candidate_paths(
            "sh",
            Some(&root_str),
            Some(std::ffi::OsStr::new("/usr/bin")),
        );
        assert_eq!(
            bare,
            vec!["/usr/bin/sh".to_string(), "/usr/bin/dash".to_string()]
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
