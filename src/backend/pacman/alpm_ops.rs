use crate::backend::traits::{
    BackendError, ConflictInfo, InstallSummary, PackageDetails, SystemStats, TransactionAction,
};
use crate::core::package::PackageModel;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

fn init_alpm_backend(root: Option<&str>, config: Option<&str>) -> Result<alpm::Alpm, BackendError> {
    crate::core::alpm_init::init_alpm_with_opts(root, config)
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))
}

fn find_sync_pkg<'a>(
    alpm_handle: &'a alpm::Alpm,
    target: &str,
) -> Option<(&'a alpm::Db, &'a alpm::Package)> {
    let (repo_filter, lookup) = match target.split_once('/') {
        Some((repo, name)) => (Some(repo), name),
        None => (None, target),
    };
    for db in alpm_handle.syncdbs() {
        if let Some(repo) = repo_filter
            && db.name() != repo
        {
            continue;
        }
        if let Ok(pkg) = db.pkg(lookup) {
            return Some((db, pkg));
        }
    }
    for db in alpm_handle.syncdbs() {
        if let Some(repo) = repo_filter
            && db.name() != repo
        {
            continue;
        }
        if let Some(pkg) = db
            .pkgs()
            .iter()
            .find(|p| p.provides().iter().any(|prov| prov.name() == lookup))
        {
            return Some((db, pkg));
        }
    }
    None
}

fn collect_orphans(alpm_handle: &alpm::Alpm) -> Vec<PackageModel> {
    alpm_handle
        .localdb()
        .pkgs()
        .iter()
        .filter(|pkg| crate::core::pacman::is_alpm_orphan(pkg))
        .map(|pkg| PackageModel {
            name: pkg.name().to_string(),
            version: pkg.version().to_string(),
            repo: "local".to_string(),
            is_installed: true,
            is_upgradable: false,
            size_mb: pkg.isize() as f64 / 1_048_576.0,
            desc: pkg.desc().map(|s| s.to_string()),
        })
        .collect()
}

pub fn foreign_versions(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<(String, String)>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    Ok(alpm_handle
        .localdb()
        .pkgs()
        .iter()
        .filter(|pkg| {
            !alpm_handle
                .syncdbs()
                .iter()
                .any(|db| db.pkg(pkg.name()).is_ok())
        })
        .map(|pkg| (pkg.name().to_string(), pkg.version().to_string()))
        .collect())
}

pub fn search_native_and_installed(
    query_lower: &str,
    include_sync: bool,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<(Vec<PackageModel>, HashSet<String>), BackendError> {
    let mut results = Vec::new();
    let mut installed_pkgs = HashSet::new();

    let alpm_handle = init_alpm_backend(root, config)?;
    let local_db = alpm_handle.localdb();

    for pkg in local_db.pkgs() {
        installed_pkgs.insert(pkg.name().to_string());
    }

    if include_sync {
        for db in alpm_handle.syncdbs() {
            for pkg in db.pkgs() {
                if pkg.name().to_lowercase().contains(query_lower) {
                    results.push(PackageModel {
                        name: pkg.name().to_string(),
                        version: pkg.version().to_string(),
                        repo: db.name().to_string(),
                        desc: pkg.desc().map(|s| s.to_string()),
                        is_installed: local_db.pkg(pkg.name()).is_ok(),
                        is_upgradable: false,
                        size_mb: pkg.isize() as f64 / 1_048_576.0,
                    });
                }
            }
        }
    }

    Ok((results, installed_pkgs))
}

pub fn native_or_local_details(
    package: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Option<PackageDetails>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let local_db = alpm_handle.localdb();

    if let Some((db, pkg)) = find_sync_pkg(&alpm_handle, package) {
        let local_pkg = local_db.pkg(pkg.name()).ok();
        let install_reason = local_pkg.as_ref().map(|lp| match lp.reason() {
            alpm::PackageReason::Explicit => "explicitly installed".to_string(),
            alpm::PackageReason::Depend => "installed as a dependency".to_string(),
        });
        let required_by = local_pkg
            .as_ref()
            .map(|lp| lp.required_by().iter().map(|s| s.to_string()).collect())
            .unwrap_or_default();

        return Ok(Some(PackageDetails {
            package: PackageModel {
                name: pkg.name().to_string(),
                version: pkg.version().to_string(),
                repo: db.name().to_string(),
                desc: pkg.desc().map(|s| s.to_string()),
                is_installed: local_pkg.is_some(),
                is_upgradable: false,
                size_mb: pkg.isize() as f64 / 1_048_576.0,
            },
            install_reason,
            depends: pkg.depends().iter().map(|d| d.name().to_string()).collect(),
            required_by,
            opt_depends: pkg
                .optdepends()
                .iter()
                .map(|d| d.name().to_string())
                .collect(),
            votes: None,
        }));
    }

    if !package.contains('/')
        && let Ok(pkg) = local_db.pkg(package)
    {
        let reason = match pkg.reason() {
            alpm::PackageReason::Explicit => "explicitly installed".to_string(),
            alpm::PackageReason::Depend => "installed as a dependency".to_string(),
        };
        return Ok(Some(PackageDetails {
            package: PackageModel {
                name: pkg.name().to_string(),
                version: pkg.version().to_string(),
                repo: "local/aur".to_string(),
                desc: pkg.desc().map(|s| s.to_string()),
                is_installed: true,
                is_upgradable: false,
                size_mb: pkg.isize() as f64 / 1_048_576.0,
            },
            install_reason: Some(reason),
            depends: pkg.depends().iter().map(|d| d.name().to_string()).collect(),
            required_by: pkg.required_by().iter().map(|s| s.to_string()).collect(),
            opt_depends: pkg
                .optdepends()
                .iter()
                .map(|d| d.name().to_string())
                .collect(),
            votes: None,
        }));
    }

    Ok(None)
}

pub fn list_installed_filtered(
    explicit: bool,
    deps: bool,
    foreign: bool,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let local_db = alpm_handle.localdb();
    let mut results = Vec::new();

    for pkg in local_db.pkgs() {
        let is_explicit = pkg.reason() == alpm::PackageReason::Explicit;
        if explicit && !is_explicit {
            continue;
        }
        if deps && is_explicit {
            continue;
        }

        let found_in_repo = alpm_handle
            .syncdbs()
            .iter()
            .any(|db| db.pkg(pkg.name()).is_ok());
        if foreign && found_in_repo {
            continue;
        }

        results.push(PackageModel {
            name: pkg.name().to_string(),
            version: pkg.version().to_string(),
            repo: if found_in_repo { "native" } else { "aur" }.to_string(),
            is_installed: true,
            is_upgradable: false,
            size_mb: pkg.isize() as f64 / 1_048_576.0,
            desc: pkg.desc().map(|s| s.to_string()),
        });
    }

    Ok(results)
}

pub fn get_all_packages(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<(Vec<PackageModel>, usize, usize), BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    Ok(crate::core::pacman::get_all_packages(&alpm_handle))
}

pub fn get_tui_local_snapshot(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<crate::backend::traits::TuiLocalSnapshot, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let snap = crate::core::pacman::collect_alpm_catalog(&alpm_handle, true);
    Ok(crate::backend::traits::TuiLocalSnapshot {
        packages: snap.packages,
        installed_count: snap.installed_count,
        updates_count: snap.updates_count,
        explicit_count: snap.explicit_count,
        orphan_count: snap.orphan_count,
        groups: snap.groups,
    })
}

pub fn get_install_summaries(
    packages: &[&str],
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<InstallSummary>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let mut summaries = Vec::with_capacity(packages.len());
    for &target in packages {
        let Some((_, pkg)) = find_sync_pkg(&alpm_handle, target) else {
            return Err(BackendError::NotFound(format!(
                "package '{target}' not found in any repository"
            )));
        };
        summaries.push(InstallSummary {
            action: TransactionAction::Install,
            name: pkg.name().to_string(),
            version: pkg.version().to_string(),
            download_size_mb: pkg.download_size() as f64 / 1_048_576.0,
            install_size_mb: pkg.isize() as f64 / 1_048_576.0,
        });
    }
    Ok(summaries)
}

pub fn filter_non_repo(packages: &[&str], root: Option<&str>, config: Option<&str>) -> Vec<String> {
    let Ok(alpm_handle) = init_alpm_backend(root, config) else {
        return Vec::new();
    };
    packages
        .iter()
        .filter(|&&pkg| find_sync_pkg(&alpm_handle, pkg).is_none())
        .map(|s| (*s).to_string())
        .collect()
}

pub fn detect_conflicts(
    packages: &[&str],
    aur_conflicts_map: &HashMap<String, Vec<String>>,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<ConflictInfo>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let pkgs = packages.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let conflicts =
        crate::core::conflicts::detect_conflicts(&alpm_handle, &pkgs, aur_conflicts_map);
    Ok(conflicts
        .into_iter()
        .map(|c| ConflictInfo {
            incoming_pkg: c.incoming_pkg,
            installed_pkg: c.installed_pkg,
            constraint: c.constraint,
        })
        .collect())
}

pub fn local_versions(
    packages: &[&str],
    root: Option<&str>,
    config: Option<&str>,
) -> HashMap<String, String> {
    let Ok(alpm_handle) = init_alpm_backend(root, config) else {
        return HashMap::new();
    };
    let local_db = alpm_handle.localdb();
    packages
        .iter()
        .filter_map(|&pkg| {
            local_db
                .pkg(pkg)
                .ok()
                .map(|p| (pkg.to_string(), p.version().to_string()))
        })
        .collect()
}

pub fn list_group_or_meta(
    name: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let local_db = alpm_handle.localdb();
    let mut seen = HashSet::new();
    let mut group_pkgs = Vec::new();

    for db in alpm_handle.syncdbs() {
        for pkg in db.pkgs() {
            if pkg.groups().iter().any(|g| g == name) && seen.insert(pkg.name().to_string()) {
                group_pkgs.push(PackageModel {
                    name: pkg.name().to_string(),
                    version: pkg.version().to_string(),
                    repo: db.name().to_string(),
                    is_installed: local_db.pkg(pkg.name()).is_ok(),
                    is_upgradable: false,
                    size_mb: pkg.isize() as f64 / 1_048_576.0,
                    desc: pkg.desc().map(|s| s.to_string()),
                });
            }
        }
    }

    if group_pkgs.is_empty() {
        for db in alpm_handle.syncdbs() {
            if let Ok(meta) = db.pkg(name)
                && meta.isize() == 0
                && !meta.depends().is_empty()
            {
                for dep in meta.depends() {
                    let dep_name = dep.name();
                    if !seen.insert(dep_name.to_string()) {
                        continue;
                    }
                    for dep_db in alpm_handle.syncdbs() {
                        if let Ok(pkg) = dep_db.pkg(dep_name) {
                            group_pkgs.push(PackageModel {
                                name: pkg.name().to_string(),
                                version: pkg.version().to_string(),
                                repo: dep_db.name().to_string(),
                                is_installed: local_db.pkg(pkg.name()).is_ok(),
                                is_upgradable: false,
                                size_mb: pkg.isize() as f64 / 1_048_576.0,
                                desc: pkg.desc().map(|s| s.to_string()),
                            });
                            break;
                        }
                    }
                }
                break;
            }
        }
    }

    Ok(group_pkgs)
}

pub fn list_groups(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<(String, Vec<String>)>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let mut map: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for db in alpm_handle.syncdbs() {
        for pkg in db.pkgs() {
            for group in pkg.groups() {
                map.entry(group.to_string())
                    .or_default()
                    .push(pkg.name().to_string());
            }
        }
    }
    Ok(map
        .into_iter()
        .map(|(k, mut pkgs)| {
            pkgs.sort();
            pkgs.dedup();
            (k, pkgs)
        })
        .collect())
}

pub fn get_stats(root: Option<&str>, config: Option<&str>) -> Result<SystemStats, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let mut explicit = 0usize;
    let mut dependencies = 0usize;
    for pkg in alpm_handle.localdb().pkgs() {
        match pkg.reason() {
            alpm::PackageReason::Explicit => explicit += 1,
            alpm::PackageReason::Depend => dependencies += 1,
        }
    }
    Ok(SystemStats {
        explicit,
        dependencies,
        total: explicit + dependencies,
    })
}

pub fn get_orphan_count(root: Option<&str>, config: Option<&str>) -> Result<usize, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    Ok(alpm_handle
        .localdb()
        .pkgs()
        .iter()
        .filter(|p| crate::core::pacman::is_alpm_orphan(p))
        .count())
}

pub fn list_orphans(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    Ok(collect_orphans(&alpm_handle))
}

pub fn owns_file(
    path: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Option<PackageModel>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let target = Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| Path::new(path).to_path_buf());
    let clean_target = target.to_string_lossy();
    let clean_rel = clean_target.trim_start_matches('/');
    let raw_rel = path.trim_start_matches('/');

    for pkg in alpm_handle.localdb().pkgs() {
        let files = pkg.files();
        if files.contains(clean_rel).is_some() || files.contains(raw_rel).is_some() {
            return Ok(Some(PackageModel {
                name: pkg.name().to_string(),
                version: pkg.version().to_string(),
                repo: "local".to_string(),
                is_installed: true,
                is_upgradable: false,
                size_mb: pkg.isize() as f64 / 1_048_576.0,
                desc: pkg.desc().map(|s| s.to_string()),
            }));
        }
    }

    Ok(None)
}

pub fn list_files(
    package: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<String>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let pkg = alpm_handle
        .localdb()
        .pkg(package)
        .map_err(|_| BackendError::NotFound(package.to_string()))?;

    Ok(pkg
        .files()
        .files()
        .iter()
        .map(|f| format!("/{}", String::from_utf8_lossy(f.name())))
        .collect())
}

pub fn is_explicitly_installed(
    package: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<bool, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let pkg = alpm_handle
        .localdb()
        .pkg(package)
        .map_err(|_| BackendError::NotFound(package.to_string()))?;

    Ok(pkg.reason() == alpm::PackageReason::Explicit)
}

fn parse_siglevel(tokens: &[String], base: alpm::SigLevel) -> alpm::SigLevel {
    use alpm::SigLevel;
    let mut level = base;
    for tok in tokens {
        match tok.as_str() {
            "Never" => {
                level.remove(
                    SigLevel::PACKAGE
                        | SigLevel::PACKAGE_OPTIONAL
                        | SigLevel::DATABASE
                        | SigLevel::DATABASE_OPTIONAL,
                );
            }
            "Optional" => {
                level |= SigLevel::PACKAGE
                    | SigLevel::PACKAGE_OPTIONAL
                    | SigLevel::DATABASE
                    | SigLevel::DATABASE_OPTIONAL;
            }
            "Required" => {
                level.remove(SigLevel::PACKAGE_OPTIONAL | SigLevel::DATABASE_OPTIONAL);
                level |= SigLevel::PACKAGE | SigLevel::DATABASE;
            }
            "TrustedOnly" => {
                level.remove(
                    SigLevel::PACKAGE_MARGINAL_OK
                        | SigLevel::PACKAGE_UNKNOWN_OK
                        | SigLevel::DATABASE_MARGINAL_OK
                        | SigLevel::DATABASE_UNKNOWN_OK,
                );
            }
            "TrustAll" => {
                level |= SigLevel::PACKAGE_MARGINAL_OK
                    | SigLevel::PACKAGE_UNKNOWN_OK
                    | SigLevel::DATABASE_MARGINAL_OK
                    | SigLevel::DATABASE_UNKNOWN_OK;
            }
            "PackageNever" => level.remove(SigLevel::PACKAGE | SigLevel::PACKAGE_OPTIONAL),
            "PackageOptional" => level |= SigLevel::PACKAGE | SigLevel::PACKAGE_OPTIONAL,
            "PackageRequired" => {
                level.remove(SigLevel::PACKAGE_OPTIONAL);
                level |= SigLevel::PACKAGE;
            }
            "PackageTrustedOnly" => {
                level.remove(SigLevel::PACKAGE_MARGINAL_OK | SigLevel::PACKAGE_UNKNOWN_OK);
            }
            "PackageTrustAll" => {
                level |= SigLevel::PACKAGE_MARGINAL_OK | SigLevel::PACKAGE_UNKNOWN_OK;
            }
            "DatabaseNever" => level.remove(SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL),
            "DatabaseOptional" => level |= SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL,
            "DatabaseRequired" => {
                level.remove(SigLevel::DATABASE_OPTIONAL);
                level |= SigLevel::DATABASE;
            }
            "DatabaseTrustedOnly" => {
                level.remove(SigLevel::DATABASE_MARGINAL_OK | SigLevel::DATABASE_UNKNOWN_OK);
            }
            "DatabaseTrustAll" => {
                level |= SigLevel::DATABASE_MARGINAL_OK | SigLevel::DATABASE_UNKNOWN_OK;
            }
            _ => {}
        }
    }
    level
}

fn parse_usage(tokens: &[String]) -> alpm::Usage {
    use alpm::Usage;
    let mut usage = Usage::NONE;
    for tok in tokens {
        match tok.as_str() {
            "All" => usage |= Usage::ALL,
            "Sync" => usage |= Usage::SYNC,
            "Search" => usage |= Usage::SEARCH,
            "Install" => usage |= Usage::INSTALL,
            "Upgrade" => usage |= Usage::UPGRADE,
            _ => {}
        }
    }
    if usage.is_empty() { Usage::ALL } else { usage }
}

fn collect_synced_updates_from_handle(handle: &alpm::Alpm) -> Vec<(String, String, String)> {
    let syncdbs = handle.syncdbs();
    let mut updates = Vec::new();
    for pkg in handle.localdb().pkgs() {
        if let Some(new_pkg) = pkg.sync_new_version(syncdbs)
            && !pkg.should_ignore()
            && !new_pkg.should_ignore()
            && new_pkg
                .db()
                .is_none_or(|d| d.usage().is_ok_and(|u| u.contains(alpm::Usage::UPGRADE)))
        {
            updates.push((
                pkg.name().to_string(),
                pkg.version().as_str().to_string(),
                new_pkg.version().as_str().to_string(),
            ));
        }
    }
    updates.sort_by(|a, b| a.0.cmp(&b.0));
    updates
}

fn check_synced_native_updates_sync(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<(String, String, String)>, BackendError> {
    let conf = crate::core::alpm_init::load_pacman_config(root, config)
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
    if conf.repos.is_empty() {
        return Ok(Vec::new());
    }

    let local_src = Path::new(&conf.db_path).join("local");
    if !local_src.is_dir() {
        return Ok(Vec::new());
    }

    let scratch = super::ScratchDir::new("haj-sync").map_err(|e| {
        BackendError::ExecutionError(1, format!("failed to create scratch db: {e}"))
    })?;
    scratch.link_local(&local_src).map_err(|e| {
        BackendError::ExecutionError(1, format!("failed to link local db into scratch db: {e}"))
    })?;

    let mut handle = alpm::Alpm::new(
        conf.root_dir.as_str(),
        &scratch.path().to_string_lossy() as &str,
    )
    .map_err(|e| BackendError::ExecutionError(1, format!("failed to init scratch alpm: {e}")))?;

    // Querying into a user-owned scratch db cannot use the privileged `DownloadUser` sandbox.
    handle.set_disable_sandbox_filesystem(true);
    handle.set_disable_sandbox_syscalls(true);

    let err_lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let err_sink = Arc::clone(&err_lines);
    handle.set_log_cb((), move |lvl, msg, _| {
        if lvl == alpm::LogLevel::ERROR {
            let trimmed = msg.trim();
            if !trimmed.is_empty()
                && let Ok(mut guard) = err_sink.lock()
                && !guard.iter().any(|existing| existing == trimmed)
            {
                guard.push(trimmed.to_string());
            }
        }
    });

    if !conf.gpg_dir.is_empty() {
        handle
            .set_gpgdir(conf.gpg_dir.as_str())
            .map_err(|e| BackendError::ExecutionError(1, format!("failed to set gpgdir: {e}")))?;
    }
    if !conf.architecture.is_empty() {
        handle
            .set_architectures(conf.architecture.iter().map(String::as_str))
            .map_err(|e| {
                BackendError::ExecutionError(1, format!("failed to set architectures: {e}"))
            })?;
    }
    if conf.parallel_downloads > 0 {
        handle.set_parallel_downloads(conf.parallel_downloads as u32);
    }
    if conf.disable_download_timeout {
        handle.set_disable_dl_timeout(true);
    }

    let builtin_sig = alpm::SigLevel::PACKAGE | alpm::SigLevel::DATABASE;
    let default_sig = if conf.sig_level.is_empty() {
        builtin_sig
    } else {
        parse_siglevel(&conf.sig_level, builtin_sig)
    };
    handle.set_default_siglevel(default_sig).map_err(|e| {
        BackendError::ExecutionError(1, format!("failed to set default siglevel: {e}"))
    })?;
    if !conf.remote_file_sig_level.is_empty() {
        let _ = handle
            .set_remote_file_siglevel(parse_siglevel(&conf.remote_file_sig_level, default_sig));
    }

    handle
        .set_ignorepkgs(conf.ignore_pkg.iter().map(String::as_str))
        .map_err(|e| BackendError::ExecutionError(1, format!("failed to set ignorepkg: {e}")))?;
    handle
        .set_ignoregroups(conf.ignore_group.iter().map(String::as_str))
        .map_err(|e| BackendError::ExecutionError(1, format!("failed to set ignoregroup: {e}")))?;

    for repo in &conf.repos {
        let sig = if repo.sig_level.is_empty() {
            alpm::SigLevel::USE_DEFAULT
        } else {
            parse_siglevel(&repo.sig_level, default_sig)
        };
        let db = handle
            .register_syncdb_mut(repo.name.as_str(), sig)
            .map_err(|e| {
                BackendError::ExecutionError(
                    1,
                    format!("failed to register repo '{}': {e}", repo.name),
                )
            })?;
        db.set_usage(parse_usage(&repo.usage)).map_err(|e| {
            BackendError::ExecutionError(1, format!("failed to set usage for '{}': {e}", repo.name))
        })?;
        db.set_servers(repo.servers.iter().map(String::as_str))
            .map_err(|e| {
                BackendError::ExecutionError(
                    1,
                    format!("failed to set servers for '{}': {e}", repo.name),
                )
            })?;
    }

    if let Err(err) = handle.syncdbs_mut().update(false) {
        let detail = err_lines
            .lock()
            .ok()
            .filter(|lines| !lines.is_empty())
            .map(|lines| lines.join("; "))
            .unwrap_or_else(|| err.to_string());
        if matches!(
            err,
            alpm::Error::Retrieve
                | alpm::Error::RetrievePrepare
                | alpm::Error::Libcurl
                | alpm::Error::ExternalDownload
        ) {
            return Err(BackendError::NetworkError(detail));
        }
        return Err(BackendError::ExecutionError(1, detail));
    }

    Ok(collect_synced_updates_from_handle(&handle))
}

pub async fn check_synced_native_updates(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<(String, String, String)>, BackendError> {
    let root = root.map(str::to_string);
    let config = config.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        check_synced_native_updates_sync(root.as_deref(), config.as_deref())
    })
    .await
    .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_siglevel_and_usage() {
        use alpm::{SigLevel, Usage};

        let base = SigLevel::PACKAGE | SigLevel::DATABASE;
        assert_eq!(
            parse_siglevel(
                &[
                    "PackageRequired".into(),
                    "PackageTrustedOnly".into(),
                    "DatabaseOptional".into(),
                    "DatabaseTrustedOnly".into(),
                ],
                SigLevel::NONE,
            ),
            SigLevel::PACKAGE | SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL
        );

        // Later tokens override earlier Never.
        assert_eq!(
            parse_siglevel(&["Never".into(), "DatabaseOptional".into()], base),
            SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL
        );

        assert_eq!(
            parse_siglevel(&["Optional".into(), "TrustAll".into()], base),
            SigLevel::PACKAGE
                | SigLevel::PACKAGE_OPTIONAL
                | SigLevel::PACKAGE_MARGINAL_OK
                | SigLevel::PACKAGE_UNKNOWN_OK
                | SigLevel::DATABASE
                | SigLevel::DATABASE_OPTIONAL
                | SigLevel::DATABASE_MARGINAL_OK
                | SigLevel::DATABASE_UNKNOWN_OK
        );

        assert_eq!(parse_usage(&[]), Usage::ALL);
        assert_eq!(
            parse_usage(&["Sync".into(), "Search".into()]),
            Usage::SYNC | Usage::SEARCH
        );
    }
}
