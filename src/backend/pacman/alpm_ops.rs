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
                let name_match = pkg.name().to_lowercase().contains(query_lower);
                let desc_match = !name_match
                    && pkg
                        .desc()
                        .is_some_and(|d| d.to_lowercase().contains(query_lower));
                if name_match || desc_match {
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
            provides: pkg.provides().iter().map(|d| d.to_string()).collect(),
            conflicts: pkg.conflicts().iter().map(|d| d.to_string()).collect(),
            replaces: pkg.replaces().iter().map(|d| d.to_string()).collect(),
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
            provides: pkg.provides().iter().map(|d| d.to_string()).collect(),
            conflicts: pkg.conflicts().iter().map(|d| d.to_string()).collect(),
            replaces: pkg.replaces().iter().map(|d| d.to_string()).collect(),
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
                    if let Some((dep_db, pkg)) = find_sync_pkg(&alpm_handle, dep.name())
                        && seen.insert(pkg.name().to_string())
                    {
                        group_pkgs.push(PackageModel {
                            name: pkg.name().to_string(),
                            version: pkg.version().to_string(),
                            repo: dep_db.name().to_string(),
                            is_installed: local_db.pkg(pkg.name()).is_ok(),
                            is_upgradable: false,
                            size_mb: pkg.isize() as f64 / 1_048_576.0,
                            desc: pkg.desc().map(|s| s.to_string()),
                        });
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

fn push_alpm_rel_candidates(
    candidate: &Path,
    root: Option<&str>,
    canon_root: Option<&Path>,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    let mut push_rel = |p: &Path| {
        let s = p.to_string_lossy();
        let rel = s.trim_start_matches('/').trim_end_matches('/');
        if !rel.is_empty() && seen.insert(rel.to_string()) {
            out.push(rel.to_string());
        }
    };

    if let Some(r) = root {
        let root_path = Path::new(r);
        if let Ok(stripped) = candidate.strip_prefix(root_path) {
            push_rel(stripped);
        }
    }
    if let Some(cr) = canon_root
        && let Ok(stripped) = candidate.strip_prefix(cr)
    {
        push_rel(stripped);
    }
    push_rel(candidate);
}

fn owns_candidate_paths(
    path: &str,
    root: Option<&str>,
    path_env: Option<&std::ffi::OsStr>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let canon_root = root.and_then(|r| Path::new(r).canonicalize().ok());
    let raw_path = Path::new(path);

    let resolve_parent_preserving_name = |p: &Path| -> Option<std::path::PathBuf> {
        let name = p.file_name()?;
        let parent = p.parent().filter(|par| !par.as_os_str().is_empty())?;
        let canon_parent = parent.canonicalize().ok()?;
        Some(canon_parent.join(name))
    };

    if let Some(preserved) = resolve_parent_preserving_name(raw_path) {
        push_alpm_rel_candidates(&preserved, root, canon_root.as_deref(), &mut out, &mut seen);
    }
    push_alpm_rel_candidates(raw_path, root, canon_root.as_deref(), &mut out, &mut seen);

    if !path.contains('/')
        && let Some(paths) = path_env
    {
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
                if let Some(preserved) = resolve_parent_preserving_name(&probe) {
                    push_alpm_rel_candidates(
                        &preserved,
                        root,
                        canon_root.as_deref(),
                        &mut out,
                        &mut seen,
                    );
                }
                push_alpm_rel_candidates(&probe, root, canon_root.as_deref(), &mut out, &mut seen);
                if let Ok(canon) = probe.canonicalize() {
                    push_alpm_rel_candidates(
                        &canon,
                        root,
                        canon_root.as_deref(),
                        &mut out,
                        &mut seen,
                    );
                }
            }
        }
    }

    if let Ok(canon) = raw_path.canonicalize() {
        push_alpm_rel_candidates(&canon, root, canon_root.as_deref(), &mut out, &mut seen);
    }

    out
}

pub fn owns_file(
    path: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Option<PackageModel>, BackendError> {
    let alpm_handle = init_alpm_backend(root, config)?;
    let path_env = std::env::var_os("PATH");
    let candidates = owns_candidate_paths(path, root, path_env.as_deref());

    for cand in &candidates {
        let dir_cand = format!("{cand}/");
        for pkg in alpm_handle.localdb().pkgs() {
            let files = pkg.files();
            if files.contains(cand.as_str()).is_some()
                || files.contains(dir_cand.as_str()).is_some()
            {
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

    let root_prefix = root.map_or("", |r| r.trim_end_matches('/'));
    Ok(pkg
        .files()
        .files()
        .iter()
        .map(|f| format!("{root_prefix}/{}", String::from_utf8_lossy(f.name())))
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

    crate::core::alpm_init::configure_alpm(&mut handle, &conf, true)
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;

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

pub fn list_repo_packages(
    repo: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let handle = init_alpm_backend(root, config)?;
    let localdb = handle.localdb();
    let Some(db) = handle.syncdbs().iter().find(|d| d.name() == repo) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for pkg in db.pkgs() {
        let local_pkg = localdb.pkg(pkg.name()).ok();
        let is_upgradable =
            local_pkg.is_some_and(|lp| pkg.version().as_str() != lp.version().as_str());
        out.push(PackageModel {
            name: pkg.name().to_string(),
            version: pkg.version().to_string(),
            repo: repo.to_string(),
            is_installed: local_pkg.is_some(),
            is_upgradable,
            size_mb: pkg.isize() as f64 / 1_048_576.0,
            desc: pkg.desc().map(str::to_string),
        });
    }
    Ok(out)
}

pub fn what_provides(
    capability: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let handle = init_alpm_backend(root, config)?;
    let localdb = handle.localdb();
    let (cap_name, constraint) = crate::core::conflicts::parse_aur_conflict(capability);
    let mut results = Vec::new();
    let mut seen = HashSet::new();

    for db in handle.syncdbs() {
        for pkg in db.pkgs() {
            let matches_name = pkg.name() == cap_name
                && crate::core::conflicts::version_satisfies_constraint(
                    pkg.version().as_str(),
                    constraint.as_deref(),
                );
            let matches_prov = pkg.provides().iter().any(|prov| {
                crate::core::conflicts::provides_entry_matches(
                    prov.name(),
                    prov.version().map(|v| v.as_str()),
                    cap_name,
                    constraint.as_deref(),
                )
            });
            if (matches_name || matches_prov) && seen.insert(pkg.name().to_string()) {
                let is_installed = localdb.pkg(pkg.name()).is_ok();
                results.push(PackageModel {
                    name: pkg.name().to_string(),
                    version: pkg.version().to_string(),
                    repo: db.name().to_string(),
                    is_installed,
                    is_upgradable: false,
                    size_mb: pkg.isize() as f64 / 1_048_576.0,
                    desc: pkg.desc().map(str::to_string),
                });
            }
        }
    }
    for pkg in localdb.pkgs() {
        let matches_name = pkg.name() == cap_name
            && crate::core::conflicts::version_satisfies_constraint(
                pkg.version().as_str(),
                constraint.as_deref(),
            );
        let matches_prov = pkg.provides().iter().any(|prov| {
            crate::core::conflicts::provides_entry_matches(
                prov.name(),
                prov.version().map(|v| v.as_str()),
                cap_name,
                constraint.as_deref(),
            )
        });
        if (matches_name || matches_prov) && seen.insert(pkg.name().to_string()) {
            results.push(PackageModel {
                name: pkg.name().to_string(),
                version: pkg.version().to_string(),
                repo: "local".to_string(),
                is_installed: true,
                is_upgradable: false,
                size_mb: pkg.isize() as f64 / 1_048_576.0,
                desc: pkg.desc().map(str::to_string),
            });
        }
    }
    results.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(results)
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
    use super::owns_candidate_paths;
    use std::ffi::OsString;
    use std::os::unix::fs::symlink;

    #[test]
    fn test_owns_candidate_paths_preserves_symlink_and_resolves_path() {
        let base = std::env::temp_dir().join(format!("haj_owns_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root_dir = base.join("root");
        let usr_bin = root_dir.join("usr/bin");
        let bin_link = root_dir.join("bin");
        std::fs::create_dir_all(&usr_bin).unwrap();
        symlink("usr/bin", &bin_link).unwrap();

        let target_bin = usr_bin.join("nvim");
        std::fs::write(&target_bin, "bin").unwrap();
        let sym_bin = usr_bin.join("vi");
        symlink("nvim", &sym_bin).unwrap();

        let via_bin_dir = bin_link.join("vi");
        let cands = owns_candidate_paths(
            via_bin_dir.to_str().unwrap(),
            Some(root_dir.to_str().unwrap()),
            None,
        );
        let vi_idx = cands.iter().position(|c| c == "usr/bin/vi").unwrap();
        let nvim_idx = cands.iter().position(|c| c == "usr/bin/nvim").unwrap();
        assert!(
            vi_idx < nvim_idx,
            "expected symlink path usr/bin/vi before target usr/bin/nvim: {cands:?}"
        );

        let path_env = OsString::from("/usr/bin");
        let path_cands =
            owns_candidate_paths("vi", Some(root_dir.to_str().unwrap()), Some(&path_env));
        assert!(path_cands.iter().any(|c| c == "usr/bin/vi"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
