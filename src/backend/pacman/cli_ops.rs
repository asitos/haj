use crate::backend::traits::{
    BackendError, ConflictInfo, InstallSummary, PackageDetails, SystemStats, TransactionAction,
};
use crate::core::package::PackageModel;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::{Command, Output};

type Stanza = HashMap<String, Vec<String>>;

fn pacman_output(
    args: &[&str],
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Output, BackendError> {
    let mut cmd = Command::new("pacman");
    cmd.env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .args(args);
    if let Some(c) = config {
        cmd.args(["--config", c]);
    }
    if let Some(r) = root {
        cmd.args(["--root", r]);
    }
    cmd.output()
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))
}

fn pacman_lines(
    args: &[&str],
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<String>, BackendError> {
    let out = pacman_output(args, root, config)?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if super::only_warning_lines(&stderr) {
        return Ok(Vec::new());
    }
    Err(BackendError::ExecutionError(
        out.status.code().unwrap_or(1),
        stderr,
    ))
}

fn resolve_sync_target(target: &str, root: Option<&str>, config: Option<&str>) -> Option<String> {
    let out = pacman_output(&["-Sddp", "--print-format", "%r/%n", target], root, config).ok()?;
    if !out.status.success() {
        return None;
    }
    let lines: Vec<&str> = std::str::from_utf8(&out.stdout)
        .ok()?
        .lines()
        .map(str::trim)
        .filter(|line| line.contains('/'))
        .collect();
    if lines.len() != 1 {
        return None;
    }
    if pacman_output(&["-Sgq", target], root, config).is_ok_and(|g| g.status.success()) {
        return None;
    }
    Some(lines[0].to_string())
}

fn escape_regex(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '^' | '$' | '\\'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn parse_stanzas(raw: &str) -> Vec<Stanza> {
    let mut stanzas = Vec::new();
    let mut current: Stanza = HashMap::new();
    let mut last_key: Option<String> = None;

    for line in raw.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                stanzas.push(std::mem::take(&mut current));
            }
            last_key = None;
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(ref key) = last_key
                && let Some(vals) = current.get_mut(key)
            {
                vals.push(line.trim().to_string());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            current.insert(key.clone(), vec![val]);
            last_key = Some(key);
        }
    }

    if !current.is_empty() {
        stanzas.push(current);
    }
    stanzas
}

fn field_str(stanza: &Stanza, key: &str) -> Option<String> {
    let vals = stanza.get(key)?;
    let joined = vals.join(" ");
    let trimmed = joined.trim();
    if trimmed.is_empty() || trimmed == "None" {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn field_tokens(stanza: &Stanza, key: &str) -> Vec<String> {
    let Some(vals) = stanza.get(key) else {
        return Vec::new();
    };
    vals.iter()
        .flat_map(|line| line.split_whitespace())
        .filter(|tok| *tok != "None")
        .map(strip_dep_constraint)
        .collect()
}

fn field_optdeps(stanza: &Stanza) -> Vec<String> {
    let Some(vals) = stanza.get("Optional Deps") else {
        return Vec::new();
    };
    vals.iter()
        .filter(|line| line.trim() != "None")
        .filter_map(|line| {
            let name = line.split(':').next()?.trim();
            if name.is_empty() {
                None
            } else {
                Some(name.to_string())
            }
        })
        .collect()
}

fn strip_dep_constraint(dep: &str) -> String {
    dep.split(['<', '>', '=']).next().unwrap_or(dep).to_string()
}

fn parse_size_mb(raw: Option<String>) -> f64 {
    let Some(s) = raw else {
        return 0.0;
    };
    let mut parts = s.split_whitespace();
    let Some(num) = parts.next().and_then(|v| v.parse::<f64>().ok()) else {
        return 0.0;
    };
    match parts.next().unwrap_or("B") {
        "B" => num / 1_048_576.0,
        "KiB" => num / 1024.0,
        "MiB" => num,
        "GiB" => num * 1024.0,
        "TiB" => num * 1_048_576.0,
        _ => 0.0,
    }
}

fn parse_install_reason(stanza: &Stanza) -> Option<String> {
    field_str(stanza, "Install Reason").map(|r| {
        if r.starts_with("Explicitly") {
            "explicitly installed".to_string()
        } else {
            "installed as a dependency".to_string()
        }
    })
}

fn model_from_stanza(stanza: &Stanza, repo: String, is_installed: bool) -> PackageModel {
    PackageModel {
        name: field_str(stanza, "Name").unwrap_or_default(),
        version: field_str(stanza, "Version").unwrap_or_default(),
        repo,
        desc: field_str(stanza, "Description"),
        is_installed,
        is_upgradable: false,
        size_mb: parse_size_mb(field_str(stanza, "Installed Size")),
    }
}

fn fetch_first_stanzas(
    args: &[&str],
    root: Option<&str>,
    config: Option<&str>,
) -> HashMap<String, Stanza> {
    let Ok(out) = pacman_output(args, root, config) else {
        return HashMap::new();
    };
    let mut by_name = HashMap::new();
    for stanza in parse_stanzas(&String::from_utf8_lossy(&out.stdout)) {
        if let Some(name) = field_str(&stanza, "Name") {
            by_name.entry(name).or_insert(stanza);
        }
    }
    by_name
}

pub fn search_native_and_installed(
    query_lower: &str,
    include_sync: bool,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<(Vec<PackageModel>, HashSet<String>), BackendError> {
    let installed_pkgs: HashSet<String> =
        pacman_lines(&["-Qq"], root, config)?.into_iter().collect();
    let mut results = Vec::new();

    if include_sync {
        let pattern = escape_regex(query_lower);
        let out = pacman_output(&["-Ss", &pattern], root, config)?;
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut lines = stdout.lines().peekable();
            while let Some(header) = lines.next() {
                if header.starts_with(' ') || header.trim().is_empty() {
                    continue;
                }
                let desc = if lines.peek().is_some_and(|l| l.starts_with(' ')) {
                    lines.next().map(|l| l.trim().to_string())
                } else {
                    None
                };

                let mut parts = header.split_whitespace();
                let Some(repo_name) = parts.next() else {
                    continue;
                };
                let Some((repo, name)) = repo_name.split_once('/') else {
                    continue;
                };
                let version = parts.next().unwrap_or_default();

                let name_match = name.to_lowercase().contains(query_lower);
                let desc_match = !name_match
                    && desc
                        .as_deref()
                        .is_some_and(|d| d.to_lowercase().contains(query_lower));
                if name_match || desc_match {
                    results.push(PackageModel {
                        name: name.to_string(),
                        version: version.to_string(),
                        repo: repo.to_string(),
                        desc,
                        is_installed: installed_pkgs.contains(name),
                        is_upgradable: false,
                        size_mb: 0.0,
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
    let mut sync_out = pacman_output(&["-Si", package], root, config)?;
    if !sync_out.status.success()
        && let Some(resolved) = resolve_sync_target(package, root, config)
    {
        sync_out = pacman_output(&["-Si", &resolved], root, config)?;
    }
    let sync_stanza = if sync_out.status.success() {
        parse_stanzas(&String::from_utf8_lossy(&sync_out.stdout))
            .into_iter()
            .next()
    } else {
        None
    };

    let local_lookup = sync_stanza
        .as_ref()
        .and_then(|s| field_str(s, "Name"))
        .unwrap_or_else(|| {
            package
                .split('/')
                .next_back()
                .unwrap_or(package)
                .to_string()
        });
    let local_out = if package.contains('/') && sync_stanza.is_none() {
        None
    } else {
        Some(pacman_output(&["-Qi", &local_lookup], root, config)?)
    };
    let local_stanza = local_out.filter(|o| o.status.success()).and_then(|o| {
        parse_stanzas(&String::from_utf8_lossy(&o.stdout))
            .into_iter()
            .next()
    });

    if let Some(sync_stanza) = sync_stanza {
        let repo = field_str(&sync_stanza, "Repository").unwrap_or_else(|| "sync".to_string());
        let install_reason = local_stanza.as_ref().and_then(parse_install_reason);
        let required_by = local_stanza
            .as_ref()
            .map(|s| field_tokens(s, "Required By"))
            .unwrap_or_default();

        return Ok(Some(PackageDetails {
            package: model_from_stanza(&sync_stanza, repo, local_stanza.is_some()),
            install_reason,
            depends: field_tokens(&sync_stanza, "Depends On"),
            required_by,
            opt_depends: field_optdeps(&sync_stanza),
            provides: field_raw_tokens(&sync_stanza, "Provides"),
            conflicts: field_raw_tokens(&sync_stanza, "Conflicts With"),
            replaces: field_raw_tokens(&sync_stanza, "Replaces"),
            votes: None,
        }));
    }

    if let Some(local) = local_stanza {
        let install_reason = parse_install_reason(&local);
        return Ok(Some(PackageDetails {
            package: model_from_stanza(&local, "local/aur".to_string(), true),
            install_reason,
            depends: field_tokens(&local, "Depends On"),
            required_by: field_tokens(&local, "Required By"),
            opt_depends: field_optdeps(&local),
            provides: field_raw_tokens(&local, "Provides"),
            conflicts: field_raw_tokens(&local, "Conflicts With"),
            replaces: field_raw_tokens(&local, "Replaces"),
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
    let foreign_set: HashSet<String> = pacman_lines(&["-Qmq"], root, config)?.into_iter().collect();
    let out = pacman_output(&["-Qi"], root, config)?;
    if !out.status.success() {
        return Ok(Vec::new());
    }

    let mut results = Vec::new();
    for stanza in parse_stanzas(&String::from_utf8_lossy(&out.stdout)) {
        let Some(name) = field_str(&stanza, "Name") else {
            continue;
        };
        let is_explicit =
            field_str(&stanza, "Install Reason").is_some_and(|r| r.starts_with("Explicitly"));
        if explicit && !is_explicit {
            continue;
        }
        if deps && is_explicit {
            continue;
        }
        let is_foreign = foreign_set.contains(&name);
        if foreign && !is_foreign {
            continue;
        }

        let repo = if is_foreign { "aur" } else { "native" }.to_string();
        results.push(model_from_stanza(&stanza, repo, true));
    }

    Ok(results)
}

fn parse_sl_packages(
    stdout: &str,
    local_models: &HashMap<String, PackageModel>,
) -> (Vec<PackageModel>, HashSet<String>, usize) {
    let mut packages = Vec::new();
    let mut seen_names = HashSet::new();
    let mut updates_count = 0usize;

    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let (Some(repo), Some(name), Some(version)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if !seen_names.insert(name.to_string()) {
            continue;
        }
        let local_pkg = local_models.get(name);
        let is_installed = local_pkg.is_some();
        let is_upgradable = local_pkg.is_some_and(|lp| {
            crate::core::pacman::vercmp(version, &lp.version) == std::cmp::Ordering::Greater
        });
        if is_upgradable {
            updates_count += 1;
        }
        packages.push(PackageModel {
            name: name.to_string(),
            version: version.to_string(),
            repo: repo.to_string(),
            desc: local_pkg.and_then(|lp| lp.desc.clone()),
            is_installed,
            is_upgradable,
            size_mb: local_pkg.map_or(0.0, |lp| lp.size_mb),
        });
    }

    (packages, seen_names, updates_count)
}

pub fn get_all_packages(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<(Vec<PackageModel>, usize, usize), BackendError> {
    let (local_res, sl_res) = std::thread::scope(|s| {
        let local_handle = s.spawn(|| -> Result<HashMap<String, PackageModel>, BackendError> {
            let mut local_models: HashMap<String, PackageModel> = HashMap::new();
            let qi_out = pacman_output(&["-Qi"], root, config)?;
            if qi_out.status.success() {
                for stanza in parse_stanzas(&String::from_utf8_lossy(&qi_out.stdout)) {
                    if let Some(name) = field_str(&stanza, "Name") {
                        let model = model_from_stanza(&stanza, "local/aur".to_string(), true);
                        local_models.insert(name, model);
                    }
                }
            } else {
                let local_out = pacman_output(&["-Q"], root, config)?;
                if local_out.status.success() {
                    for line in String::from_utf8_lossy(&local_out.stdout).lines() {
                        let mut parts = line.split_whitespace();
                        if let (Some(name), Some(ver)) = (parts.next(), parts.next()) {
                            local_models.insert(
                                name.to_string(),
                                PackageModel {
                                    name: name.to_string(),
                                    version: ver.to_string(),
                                    repo: "local/aur".to_string(),
                                    is_installed: true,
                                    ..Default::default()
                                },
                            );
                        }
                    }
                }
            }
            Ok(local_models)
        });
        let sl_out = pacman_output(&["-Sl"], root, config);
        let local_models = local_handle.join().unwrap_or_else(|_| Ok(HashMap::new()));
        (local_models, sl_out)
    });

    let local_models = local_res?;
    let local_count = local_models.len();
    let sl_out = sl_res?;
    let (mut packages, mut seen_names, updates_count) = if sl_out.status.success() {
        parse_sl_packages(&String::from_utf8_lossy(&sl_out.stdout), &local_models)
    } else {
        (Vec::new(), HashSet::new(), 0)
    };

    for (name, model) in local_models {
        if seen_names.insert(name) {
            packages.push(model);
        }
    }

    Ok((packages, local_count, updates_count))
}

pub fn get_install_summaries(
    packages: &[&str],
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<InstallSummary>, BackendError> {
    if packages.is_empty() {
        return Ok(Vec::new());
    }

    let mut args = vec!["-Si"];
    args.extend_from_slice(packages);
    let mut by_name = fetch_first_stanzas(&args, root, config);

    let mut resolved_targets = Vec::with_capacity(packages.len());
    for &target in packages {
        let lookup = target.split('/').next_back().unwrap_or(target).to_string();
        if by_name.contains_key(&lookup) {
            resolved_targets.push(lookup);
            continue;
        }
        if let Some(resolved) = resolve_sync_target(target, root, config) {
            let resolved_map = fetch_first_stanzas(&["-Si", &resolved], root, config);
            let resolved_name = resolved
                .split('/')
                .next_back()
                .unwrap_or(&resolved)
                .to_string();
            for (k, v) in resolved_map {
                by_name.entry(k).or_insert(v);
            }
            resolved_targets.push(resolved_name);
        } else {
            return Err(BackendError::NotFound(format!(
                "package '{target}' not found in any repository"
            )));
        }
    }

    let mut summaries = Vec::with_capacity(resolved_targets.len());
    for lookup in resolved_targets {
        let Some(stanza) = by_name.get(&lookup) else {
            return Err(BackendError::NotFound(format!(
                "package '{lookup}' not found in any repository"
            )));
        };
        summaries.push(InstallSummary {
            action: TransactionAction::Install,
            name: field_str(stanza, "Name").unwrap_or(lookup),
            version: field_str(stanza, "Version").unwrap_or_default(),
            download_size_mb: parse_size_mb(field_str(stanza, "Download Size")),
            install_size_mb: parse_size_mb(field_str(stanza, "Installed Size")),
        });
    }

    Ok(summaries)
}

pub fn filter_non_repo(packages: &[&str], root: Option<&str>, config: Option<&str>) -> Vec<String> {
    if packages.is_empty() {
        return Vec::new();
    }
    let mut args = vec!["-Si"];
    args.extend_from_slice(packages);
    let stanzas = fetch_first_stanzas(&args, root, config);
    packages
        .iter()
        .filter(|&&p| {
            let lookup = p.split('/').next_back().unwrap_or(p);
            !stanzas.contains_key(lookup) && resolve_sync_target(p, root, config).is_none()
        })
        .map(|s| (*s).to_string())
        .collect()
}

fn field_raw_tokens(stanza: &Stanza, key: &str) -> Vec<String> {
    let Some(vals) = stanza.get(key) else {
        return Vec::new();
    };
    vals.iter()
        .flat_map(|line| line.split_whitespace())
        .filter(|tok| *tok != "None")
        .map(str::to_string)
        .collect()
}

struct StanzaConflictEntry {
    name: String,
    version: Option<String>,
    provides: Vec<String>,
    conflicts: Vec<String>,
}

fn parse_conflict_entries(stanzas: &[Stanza]) -> Vec<StanzaConflictEntry> {
    stanzas
        .iter()
        .filter_map(|st| {
            let name = field_str(st, "Name")?;
            Some(StanzaConflictEntry {
                name,
                version: field_str(st, "Version"),
                provides: field_raw_tokens(st, "Provides"),
                conflicts: field_raw_tokens(st, "Conflicts With"),
            })
        })
        .collect()
}

fn pkg_matches_conflict(
    entry: &StanzaConflictEntry,
    c_name: &str,
    constraint: Option<&str>,
) -> bool {
    if entry.name == c_name {
        return entry
            .version
            .as_deref()
            .is_none_or(|v| crate::core::conflicts::version_satisfies_constraint(v, constraint));
    }
    entry.provides.iter().any(|raw_prov| {
        let (p_name, p_ver) = raw_prov
            .split_once('=')
            .map_or((raw_prov.as_str(), None), |(n, v)| (n, Some(v)));
        crate::core::conflicts::provides_entry_matches(p_name, p_ver, c_name, constraint)
    })
}

fn detect_conflicts_from_stanzas(
    incoming_stanzas: &[Stanza],
    aur_conflicts_map: &HashMap<String, Vec<String>>,
    installed_stanzas: &[Stanza],
) -> Vec<ConflictInfo> {
    let installed_entries = parse_conflict_entries(installed_stanzas);
    let incoming_entries = parse_conflict_entries(incoming_stanzas);

    let mut conflicts = Vec::new();

    for inc in &incoming_entries {
        for raw_conflict in &inc.conflicts {
            let (c_name, constraint) = crate::core::conflicts::parse_aur_conflict(raw_conflict);
            for inst in &installed_entries {
                if inst.name != inc.name
                    && pkg_matches_conflict(inst, c_name, constraint.as_deref())
                {
                    conflicts.push(ConflictInfo {
                        incoming_pkg: inc.name.clone(),
                        installed_pkg: inst.name.clone(),
                        constraint: constraint.clone(),
                    });
                }
            }
        }
    }

    for (aur_pkg, aur_conflicts) in aur_conflicts_map {
        for raw_conflict in aur_conflicts {
            let (c_name, constraint) = crate::core::conflicts::parse_aur_conflict(raw_conflict);
            for inst in &installed_entries {
                if inst.name != *aur_pkg
                    && pkg_matches_conflict(inst, c_name, constraint.as_deref())
                {
                    conflicts.push(ConflictInfo {
                        incoming_pkg: aur_pkg.clone(),
                        installed_pkg: inst.name.clone(),
                        constraint: constraint.clone(),
                    });
                }
            }
        }
    }

    for inst in &installed_entries {
        for raw_conflict in &inst.conflicts {
            let (c_name, constraint) = crate::core::conflicts::parse_aur_conflict(raw_conflict);
            for inc in &incoming_entries {
                if inc.name != inst.name && pkg_matches_conflict(inc, c_name, constraint.as_deref())
                {
                    conflicts.push(ConflictInfo {
                        incoming_pkg: inc.name.clone(),
                        installed_pkg: inst.name.clone(),
                        constraint: constraint.clone(),
                    });
                }
            }
            if aur_conflicts_map.contains_key(c_name) && c_name != inst.name {
                conflicts.push(ConflictInfo {
                    incoming_pkg: c_name.to_string(),
                    installed_pkg: inst.name.clone(),
                    constraint,
                });
            }
        }
    }

    conflicts.sort();
    conflicts.dedup();
    conflicts
}

pub fn detect_conflicts(
    packages: &[&str],
    aur_conflicts_map: &HashMap<String, Vec<String>>,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<ConflictInfo>, BackendError> {
    if packages.is_empty() && aur_conflicts_map.is_empty() {
        return Ok(Vec::new());
    }

    let mut stanzas = if packages.is_empty() {
        HashMap::new()
    } else {
        let mut args = vec!["-Si"];
        args.extend_from_slice(packages);
        fetch_first_stanzas(&args, root, config)
    };

    let mut incoming_stanzas = Vec::with_capacity(packages.len());
    for &pkg in packages {
        let lookup = crate::core::conflicts::strip_repo_prefix(pkg);
        if let Some(st) = stanzas.get(lookup) {
            incoming_stanzas.push(st.clone());
        } else if let Some(resolved) = resolve_sync_target(pkg, root, config) {
            let resolved_name = crate::core::conflicts::strip_repo_prefix(&resolved);
            for (k, v) in fetch_first_stanzas(&["-Si", &resolved], root, config) {
                stanzas.entry(k).or_insert(v);
            }
            if let Some(st) = stanzas.get(resolved_name) {
                incoming_stanzas.push(st.clone());
            }
        }
    }

    let qi_out = pacman_output(&["-Qi"], root, config)?;
    let installed_stanzas = if qi_out.status.success() {
        parse_stanzas(&String::from_utf8_lossy(&qi_out.stdout))
    } else {
        Vec::new()
    };

    Ok(detect_conflicts_from_stanzas(
        &incoming_stanzas,
        aur_conflicts_map,
        &installed_stanzas,
    ))
}

pub fn local_versions(
    _packages: &[&str],
    root: Option<&str>,
    config: Option<&str>,
) -> HashMap<String, String> {
    let Ok(out) = pacman_output(&["-Q"], root, config) else {
        return HashMap::new();
    };
    if !out.status.success() {
        return HashMap::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            Some((parts.next()?.to_string(), parts.next()?.to_string()))
        })
        .collect()
}

pub fn list_group_or_meta(
    name: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let installed: HashSet<String> = pacman_lines(&["-Qq"], root, config)?.into_iter().collect();
    let sg_out = pacman_output(&["-Sgq", name], root, config)?;
    let mut member_names: Vec<String> = if sg_out.status.success() {
        String::from_utf8_lossy(&sg_out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    } else if sg_out.status.code() == Some(1) {
        Vec::new()
    } else {
        let stderr = String::from_utf8_lossy(&sg_out.stderr).trim().to_string();
        return Err(BackendError::ExecutionError(
            sg_out.status.code().unwrap_or(1),
            stderr,
        ));
    };

    if member_names.is_empty() {
        let meta_out = pacman_output(&["-Si", name], root, config)?;
        if meta_out.status.success()
            && let Some(meta) = parse_stanzas(&String::from_utf8_lossy(&meta_out.stdout))
                .into_iter()
                .next()
        {
            let size_mb = parse_size_mb(field_str(&meta, "Installed Size"));
            if size_mb == 0.0 {
                member_names = field_tokens(&meta, "Depends On");
            }
        }
    }

    if member_names.is_empty() {
        return Ok(Vec::new());
    }

    let mut seen = HashSet::new();
    let unique_names: Vec<String> = member_names
        .into_iter()
        .filter(|m| seen.insert(m.clone()))
        .collect();

    let mut args = vec!["-Si"];
    args.extend(unique_names.iter().map(String::as_str));
    let mut stanzas = fetch_first_stanzas(&args, root, config);

    let mut out_pkgs = Vec::new();
    let mut seen_resolved = HashSet::new();
    for pkg_name in unique_names {
        let resolved_key = if stanzas.contains_key(&pkg_name) {
            pkg_name
        } else if let Some(resolved) = resolve_sync_target(&pkg_name, root, config) {
            let resolved_name = crate::core::conflicts::strip_repo_prefix(&resolved).to_string();
            if !stanzas.contains_key(&resolved_name) {
                for (k, v) in fetch_first_stanzas(&["-Si", &resolved], root, config) {
                    stanzas.entry(k).or_insert(v);
                }
            }
            resolved_name
        } else {
            continue;
        };
        if !seen_resolved.insert(resolved_key.clone()) {
            continue;
        }
        if let Some(stanza) = stanzas.get(&resolved_key) {
            let repo = field_str(stanza, "Repository").unwrap_or_else(|| "sync".to_string());
            out_pkgs.push(model_from_stanza(
                stanza,
                repo,
                installed.contains(&resolved_key),
            ));
        }
    }
    Ok(out_pkgs)
}

pub(crate) fn parse_pacman_sg_lines<'a>(
    lines: impl IntoIterator<Item = &'a str>,
) -> Vec<(String, Vec<String>)> {
    let mut map: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for line in lines {
        let mut parts = line.split_whitespace();
        if let (Some(group), Some(pkg)) = (parts.next(), parts.next()) {
            map.entry(group.to_string())
                .or_default()
                .push(pkg.to_string());
        }
    }
    map.into_iter()
        .map(|(k, mut pkgs)| {
            pkgs.sort();
            pkgs.dedup();
            (k, pkgs)
        })
        .collect()
}

pub fn list_groups(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<(String, Vec<String>)>, BackendError> {
    let lines = pacman_lines(&["-Sg"], root, config)?;
    Ok(parse_pacman_sg_lines(lines.iter().map(String::as_str)))
}

pub fn get_stats(root: Option<&str>, config: Option<&str>) -> Result<SystemStats, BackendError> {
    let (explicit_res, deps_res) = std::thread::scope(|s| {
        let eq = s.spawn(|| pacman_lines(&["-Qeq"], root, config));
        let dq = pacman_lines(&["-Qdq"], root, config);
        let eq_res = eq.join().unwrap_or_else(|_| {
            Err(BackendError::ExecutionError(
                1,
                "stats worker panicked".into(),
            ))
        });
        (eq_res, dq)
    });
    let explicit = explicit_res?.len();
    let dependencies = deps_res?.len();
    Ok(SystemStats {
        explicit,
        dependencies,
        total: explicit + dependencies,
    })
}

pub fn get_orphan_count(root: Option<&str>, config: Option<&str>) -> Result<usize, BackendError> {
    Ok(pacman_lines(&["-Qdtq"], root, config)?.len())
}

pub fn get_tui_local_snapshot(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<crate::backend::traits::TuiLocalSnapshot, BackendError> {
    let ((packages, installed_count, updates_count), groups, explicit_count, orphan_count) =
        std::thread::scope(|s| {
            let pkgs_h = s.spawn(|| get_all_packages(root, config).unwrap_or_default());
            let groups_h = s.spawn(|| list_groups(root, config).unwrap_or_default());
            let exp_h = s.spawn(|| pacman_lines(&["-Qeq"], root, config).map_or(0, |v| v.len()));
            let orphan_count = get_orphan_count(root, config).unwrap_or(0);
            (
                pkgs_h.join().unwrap_or_default(),
                groups_h.join().unwrap_or_default(),
                exp_h.join().unwrap_or(0),
                orphan_count,
            )
        });
    Ok(crate::backend::traits::TuiLocalSnapshot {
        packages,
        installed_count,
        updates_count,
        explicit_count,
        orphan_count,
        groups,
    })
}

pub fn list_orphans(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let names = pacman_lines(&["-Qdtq"], root, config)?;
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["-Qi"];
    args.extend(names.iter().map(String::as_str));
    let out = pacman_output(&args, root, config)?;
    if !out.status.success() {
        return Ok(Vec::new());
    }

    Ok(parse_stanzas(&String::from_utf8_lossy(&out.stdout))
        .into_iter()
        .filter_map(|stanza| {
            let _ = field_str(&stanza, "Name")?;
            Some(model_from_stanza(&stanza, "local".to_string(), true))
        })
        .collect())
}

pub fn owns_file(
    path: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Option<PackageModel>, BackendError> {
    let target = Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| Path::new(path).to_path_buf());
    let target_str = target.to_string_lossy();

    let mut owner_out = pacman_output(&["-Qoq", &target_str], root, config)?;
    if !owner_out.status.success() && target_str != path {
        owner_out = pacman_output(&["-Qoq", path], root, config)?;
    }
    if !owner_out.status.success() {
        return Ok(None);
    }

    let Some(owner) = String::from_utf8_lossy(&owner_out.stdout)
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
    else {
        return Ok(None);
    };

    let info_out = pacman_output(&["-Qi", &owner], root, config)?;
    if info_out.status.success()
        && let Some(stanza) = parse_stanzas(&String::from_utf8_lossy(&info_out.stdout))
            .into_iter()
            .next()
    {
        return Ok(Some(model_from_stanza(&stanza, "local".to_string(), true)));
    }

    Ok(None)
}

pub fn list_files(
    package: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<String>, BackendError> {
    let out = pacman_output(&["-Qlq", package], root, config)?;
    if !out.status.success() {
        return Err(BackendError::NotFound(package.to_string()));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect())
}

pub fn is_explicitly_installed(
    package: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<bool, BackendError> {
    let out = pacman_output(&["-Qi", package], root, config)?;
    if !out.status.success() {
        return Err(BackendError::NotFound(package.to_string()));
    }
    let is_explicit = parse_stanzas(&String::from_utf8_lossy(&out.stdout))
        .into_iter()
        .next()
        .and_then(|s| field_str(&s, "Install Reason"))
        .is_some_and(|r| r.starts_with("Explicitly"));
    Ok(is_explicit)
}

pub fn foreign_versions(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<(String, String)>, BackendError> {
    Ok(pacman_lines(&["-Qm"], root, config)?
        .into_iter()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            Some((parts.next()?.to_string(), parts.next()?.to_string()))
        })
        .collect())
}

async fn resolve_db_path(root: Option<&str>, config: Option<&str>) -> std::path::PathBuf {
    let mut cmd = tokio::process::Command::new("pacman-conf");
    if let Some(r) = root {
        cmd.args(["--root", r]);
    }
    if let Some(c) = config {
        cmd.args(["--config", c]);
    }
    cmd.arg("DBPath");
    if let Ok(out) = cmd.output().await
        && out.status.success()
    {
        let raw = String::from_utf8_lossy(&out.stdout);
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed);
        }
    }
    Path::new(root.unwrap_or("/")).join("var/lib/pacman")
}

fn classify_checkupdates_failure(code: i32, stderr: &str) -> Option<BackendError> {
    let trimmed = stderr.trim();
    if trimmed.to_ascii_lowercase().contains("fakeroot") {
        return None;
    }
    let msg = if trimmed.is_empty() {
        format!("checkupdates exited with status {code}")
    } else {
        trimmed.to_string()
    };
    Some(BackendError::ExecutionError(code, msg))
}

fn build_scratch_sync_cmd(
    is_root: bool,
    disable_sandbox: bool,
    scratch_str: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> tokio::process::Command {
    let mut sync_cmd = if is_root {
        tokio::process::Command::new("pacman")
    } else {
        let mut cmd = tokio::process::Command::new("fakeroot");
        cmd.args(["--", "pacman"]);
        cmd
    };
    sync_cmd.env("LC_ALL", "C").arg("-Sy");
    if disable_sandbox {
        sync_cmd.arg("--disable-sandbox-filesystem");
    }
    sync_cmd.args(["--dbpath", scratch_str, "--logfile", "/dev/null"]);
    if let Some(c) = config {
        sync_cmd.args(["--config", c]);
    }
    if let Some(r) = root {
        sync_cmd.args(["--root", r]);
    }
    sync_cmd
}

pub async fn check_synced_native_updates(
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<(String, String, String)>, BackendError> {
    if root.is_none() && config.is_none() {
        match tokio::process::Command::new("checkupdates")
            .arg("--nocolor")
            .output()
            .await
        {
            Ok(out) => match out.status.code() {
                Some(0) => {
                    return Ok(super::parse_update_lines(&String::from_utf8_lossy(
                        &out.stdout,
                    )));
                }
                Some(2) => return Ok(Vec::new()),
                other => {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    if let Some(err) = classify_checkupdates_failure(other.unwrap_or(1), &stderr) {
                        return Err(err);
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(BackendError::ExecutionError(1, e.to_string())),
        }
    }

    let is_root = crate::core::is_root();
    if !is_root && !crate::core::binary_in_path("fakeroot") {
        return Err(BackendError::NotSupported(
            "checkupdates (pacman-contrib) or fakeroot is needed to preview synced updates without libalpm"
                .to_string(),
        ));
    }

    let db_path = resolve_db_path(root, config).await;
    let local_src = db_path.join("local");
    if !local_src.is_dir() {
        return Ok(Vec::new());
    }

    let scratch = super::ScratchDir::new("haj-sync").map_err(|e| {
        BackendError::ExecutionError(1, format!("failed to create scratch db: {e}"))
    })?;
    scratch.link_local(&local_src).map_err(|e| {
        BackendError::ExecutionError(1, format!("failed to link local db into scratch db: {e}"))
    })?;
    let scratch_str = scratch.path().to_string_lossy().into_owned();

    let mut sync_out = build_scratch_sync_cmd(is_root, true, &scratch_str, root, config)
        .output()
        .await
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
    if !sync_out.status.success() {
        let stderr = String::from_utf8_lossy(&sync_out.stderr);
        if stderr.contains("--disable-sandbox-filesystem") {
            sync_out = build_scratch_sync_cmd(is_root, false, &scratch_str, root, config)
                .output()
                .await
                .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
        }
    }
    if !sync_out.status.success() {
        let stderr = String::from_utf8_lossy(&sync_out.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            "failed to sync scratch package databases".to_string()
        } else {
            stderr
        };
        return Err(BackendError::ExecutionError(
            sync_out.status.code().unwrap_or(1),
            msg,
        ));
    }

    let mut qu_cmd = tokio::process::Command::new("pacman");
    qu_cmd
        .env("LC_ALL", "C")
        .args(["-Qu", "--dbpath", &scratch_str]);
    if let Some(c) = config {
        qu_cmd.args(["--config", c]);
    }
    if let Some(r) = root {
        qu_cmd.args(["--root", r]);
    }
    let qu_out = qu_cmd
        .output()
        .await
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
    super::classify_qu_output(
        qu_out.status.success(),
        qu_out.status.code().unwrap_or(1),
        &String::from_utf8_lossy(&qu_out.stdout),
        &String::from_utf8_lossy(&qu_out.stderr),
    )
}

pub fn list_repo_packages(
    repo: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let out = pacman_output(&["-Sl", repo], root, config)?;
    if !out.status.success() {
        return Ok(Vec::new());
    }
    let local_out = pacman_output(&["-Q"], root, config)?;
    let mut local_map = HashMap::new();
    if local_out.status.success() {
        for line in String::from_utf8_lossy(&local_out.stdout).lines() {
            let mut parts = line.split_whitespace();
            if let (Some(n), Some(v)) = (parts.next(), parts.next()) {
                local_map.insert(
                    n.to_string(),
                    PackageModel {
                        name: n.to_string(),
                        version: v.to_string(),
                        repo: "local".to_string(),
                        is_installed: true,
                        ..Default::default()
                    },
                );
            }
        }
    }
    let (pkgs, _, _) = parse_sl_packages(&String::from_utf8_lossy(&out.stdout), &local_map);
    Ok(pkgs)
}

fn stanza_provides_match(stanza: &Stanza, capability: &str) -> bool {
    let (cap_name, constraint) = crate::core::conflicts::parse_aur_conflict(capability);
    let name = field_str(stanza, "Name").unwrap_or_default();
    let ver = field_str(stanza, "Version").unwrap_or_default();
    if name == cap_name
        && crate::core::conflicts::version_satisfies_constraint(&ver, constraint.as_deref())
    {
        return true;
    }
    field_raw_tokens(stanza, "Provides").into_iter().any(|raw| {
        let (p_name, p_ver) = raw
            .split_once('=')
            .map_or((raw.as_str(), None), |(n, v)| (n, Some(v)));
        crate::core::conflicts::provides_entry_matches(
            p_name,
            p_ver,
            cap_name,
            constraint.as_deref(),
        )
    })
}

pub fn what_provides(
    capability: &str,
    root: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<PackageModel>, BackendError> {
    let local_out = pacman_output(&["-Qi"], root, config)?;
    let sync_out = pacman_output(&["-Si"], root, config)?;

    let mut installed_names = HashSet::new();
    let mut local_matches = Vec::new();
    if local_out.status.success() {
        for st in parse_stanzas(&String::from_utf8_lossy(&local_out.stdout)) {
            if let Some(name) = field_str(&st, "Name") {
                installed_names.insert(name);
            }
            if stanza_provides_match(&st, capability) {
                local_matches.push(model_from_stanza(&st, "local".to_string(), true));
            }
        }
    }

    let mut results = Vec::new();
    let mut seen = HashSet::new();
    if sync_out.status.success() {
        for st in parse_stanzas(&String::from_utf8_lossy(&sync_out.stdout)) {
            if stanza_provides_match(&st, capability)
                && let Some(name) = field_str(&st, "Name")
                && seen.insert(name.clone())
            {
                let repo = field_str(&st, "Repository").unwrap_or_else(|| "sync".to_string());
                let is_inst = installed_names.contains(&name);
                results.push(model_from_stanza(&st, repo, is_inst));
            }
        }
    }
    for m in local_matches {
        if seen.insert(m.name.clone()) {
            results.push(m);
        }
    }
    results.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_INFO: &str = "\
Repository      : core
Name            : bash
Version         : 5.3.20-2
Description     : The GNU Bourne Again shell
Depends On      : readline  libreadline.so=8-64  glibc>=2.38  ncurses
Optional Deps   : bash-completion: for tab completion
                  less: for pager support
Required By     : 7zip  base
                  pacman
Conflicts With  : None
Download Size   : 2048.00 KiB
Installed Size  : 10.00 MiB
Install Reason  : Installed as a dependency for another package

Repository      : extra
Name            : ripgrep
Version         : 15.2.0-1
Description     : Search tool
Depends On      : None
Optional Deps   : None
Installed Size  : 3584.00 KiB
Install Reason  : Explicitly installed
";

    #[test]
    fn test_parse_stanzas_and_fields() {
        let stanzas = parse_stanzas(SAMPLE_INFO);
        assert_eq!(stanzas.len(), 2);

        let bash = &stanzas[0];
        assert_eq!(field_str(bash, "Name").as_deref(), Some("bash"));
        assert_eq!(field_str(bash, "Conflicts With"), None);
        assert_eq!(
            field_tokens(bash, "Depends On"),
            vec!["readline", "libreadline.so", "glibc", "ncurses"]
        );
        assert_eq!(
            field_tokens(bash, "Required By"),
            vec!["7zip", "base", "pacman"]
        );
        assert_eq!(field_optdeps(bash), vec!["bash-completion", "less"]);
        assert_eq!(
            parse_install_reason(bash).as_deref(),
            Some("installed as a dependency")
        );

        let model = model_from_stanza(bash, "core".to_string(), true);
        assert_eq!(model.name, "bash");
        assert_eq!(model.version, "5.3.20-2");
        assert!(model.is_installed);
        assert!((model.size_mb - 10.0).abs() < f64::EPSILON);

        let rg = &stanzas[1];
        assert!(field_tokens(rg, "Depends On").is_empty());
        assert!(field_optdeps(rg).is_empty());
        assert_eq!(
            parse_install_reason(rg).as_deref(),
            Some("explicitly installed")
        );
        assert!((parse_size_mb(field_str(rg, "Installed Size")) - 3.5).abs() < f64::EPSILON);
    }

    #[test]
    fn test_parse_size_units_and_regex_escape() {
        assert!((parse_size_mb(Some("1048576.00 B".into())) - 1.0).abs() < f64::EPSILON);
        assert!((parse_size_mb(Some("512.00 KiB".into())) - 0.5).abs() < f64::EPSILON);
        assert!((parse_size_mb(Some("2.00 GiB".into())) - 2048.0).abs() < f64::EPSILON);
        assert_eq!(parse_size_mb(None), 0.0);

        assert_eq!(escape_regex("gtk+3.0[x]"), r"gtk\+3\.0\[x\]");
        assert_eq!(strip_dep_constraint("foo>=1.2.3-1"), "foo");

        let groups =
            parse_pacman_sg_lines(["base-devel autoconf", "xorg xorg-server", "base-devel gcc"]);
        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups[0],
            ("base-devel".into(), vec!["autoconf".into(), "gcc".into()])
        );
    }

    #[test]
    fn test_classify_checkupdates_failure() {
        assert!(
            classify_checkupdates_failure(
                1,
                "==> ERROR: Cannot find the fakeroot binary required for checkupdates."
            )
            .is_none()
        );

        match classify_checkupdates_failure(1, "error: failed retrieving file 'core.db'") {
            Some(BackendError::ExecutionError(1, msg)) => {
                assert!(msg.contains("failed retrieving file"));
            }
            other => panic!("unexpected result: {other:?}"),
        }

        match classify_checkupdates_failure(3, "   ") {
            Some(BackendError::ExecutionError(3, msg)) => {
                assert!(msg.contains("status 3"));
            }
            other => panic!("unexpected result: {other:?}"),
        }

        let with_sandbox = build_scratch_sync_cmd(false, true, "/tmp/sc", None, None);
        let args_with: Vec<_> = with_sandbox
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args_with.contains(&"--disable-sandbox-filesystem".to_string()));

        let without_sandbox = build_scratch_sync_cmd(true, false, "/tmp/sc", None, None);
        let args_without: Vec<_> = without_sandbox
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!args_without.contains(&"--disable-sandbox-filesystem".to_string()));
    }

    #[test]
    fn test_detect_conflicts_from_stanzas_versioned_and_provides() {
        let installed = parse_stanzas(
            "\
Name            : mkinitcpio
Version         : 40-1
Provides        : None
Conflicts With  : None

Name            : pipewire-jack
Version         : 1.2-1
Provides        : jack=1.9.22
Conflicts With  : old-tool<2.0
",
        );
        let incoming = parse_stanzas(
            "\
Name            : cryptsetup
Version         : 2.7-1
Provides        : None
Conflicts With  : mkinitcpio<38-1 jack>=1.9

Name            : old-tool
Version         : 2.5-1
Provides        : None
Conflicts With  : None
",
        );

        let conflicts = detect_conflicts_from_stanzas(&incoming, &HashMap::new(), &installed);
        // mkinitcpio 40-1 does NOT match <38-1, old-tool 2.5-1 does NOT match <2.0;
        // pipewire-jack provides jack=1.9.22 which DOES match jack>=1.9.
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].incoming_pkg, "cryptsetup");
        assert_eq!(conflicts[0].installed_pkg, "pipewire-jack");
        assert_eq!(conflicts[0].constraint.as_deref(), Some(">=1.9"));
    }

    #[test]
    fn test_parse_sl_packages_ignores_newer_local_installed_marker() {
        let mut local = HashMap::new();
        local.insert(
            "foo".to_string(),
            PackageModel {
                name: "foo".to_string(),
                version: "2.0-1".to_string(),
                repo: "local".to_string(),
                desc: None,
                is_installed: true,
                is_upgradable: false,
                size_mb: 1.0,
            },
        );
        local.insert(
            "bar".to_string(),
            PackageModel {
                name: "bar".to_string(),
                version: "1.0-1".to_string(),
                repo: "local".to_string(),
                desc: None,
                is_installed: true,
                is_upgradable: false,
                size_mb: 1.0,
            },
        );
        let sl = "\
extra foo 1.0-1 [installed: 2.0-1]
extra bar 2.0-1 [installed: 1.0-1]
";
        let (pkgs, _, updates_count) = parse_sl_packages(sl, &local);
        assert_eq!(pkgs.len(), 2);
        assert_eq!(updates_count, 1);
        assert!(!pkgs[0].is_upgradable);
        assert!(pkgs[1].is_upgradable);
    }

    #[test]
    fn test_stanza_provides_conflicts_and_replaces() {
        let info = "\
Repository      : core
Name            : bash
Version         : 5.3.20-2
Provides        : sh=5.3
Conflicts With  : oldsh
Replaces        : sh-legacy
";
        let stanzas = parse_stanzas(info);
        assert_eq!(field_raw_tokens(&stanzas[0], "Provides"), vec!["sh=5.3"]);
        assert_eq!(
            field_raw_tokens(&stanzas[0], "Conflicts With"),
            vec!["oldsh"]
        );
        assert_eq!(
            field_raw_tokens(&stanzas[0], "Replaces"),
            vec!["sh-legacy"]
        );
        assert!(stanza_provides_match(&stanzas[0], "sh"));
        assert!(stanza_provides_match(&stanzas[0], "sh=5.3"));
        assert!(!stanza_provides_match(&stanzas[0], "zsh"));
    }
}
