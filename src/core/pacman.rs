use crossterm::style::Stylize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncFreshness {
    pub missing_all: bool,
    pub missing_repos: Vec<String>,
    pub no_repos_configured: bool,
    pub stale: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct PacmanConfMeta {
    pub db_path: Option<PathBuf>,
    pub cache_dirs: Vec<PathBuf>,
    pub ignore_pkgs: Vec<String>,
    pub repos: Vec<String>,
}

#[cfg(any(test, not(feature = "pacman")))]
pub(crate) fn parse_pacman_conf_meta(raw: &str) -> PacmanConfMeta {
    let mut meta = PacmanConfMeta::default();
    let mut in_options = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let sec = &trimmed[1..trimmed.len() - 1];
            in_options = sec == "options";
            if !in_options && !sec.is_empty() {
                meta.repos.push(sec.to_string());
            }
        } else if in_options && let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if val.is_empty() {
                continue;
            }
            match key {
                "DBPath" => meta.db_path = Some(PathBuf::from(val)),
                "CacheDir" => meta.cache_dirs.push(PathBuf::from(val)),
                "IgnorePkg" => {
                    meta.ignore_pkgs
                        .extend(val.split_whitespace().map(str::to_string));
                }
                _ => {}
            }
        }
    }

    meta
}

pub(crate) fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pat = pattern.as_bytes();
    let txt = text.as_bytes();
    let (mut p_idx, mut t_idx) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t_idx < txt.len() {
        if p_idx < pat.len() && (pat[p_idx] == b'?' || pat[p_idx] == txt[t_idx]) {
            p_idx += 1;
            t_idx += 1;
        } else if p_idx < pat.len() && pat[p_idx] == b'*' {
            star_idx = Some(p_idx);
            match_idx = t_idx;
            p_idx += 1;
        } else if let Some(star) = star_idx {
            p_idx = star + 1;
            match_idx += 1;
            t_idx = match_idx;
        } else {
            return false;
        }
    }

    while p_idx < pat.len() && pat[p_idx] == b'*' {
        p_idx += 1;
    }
    p_idx == pat.len()
}

fn resolve_pacman_conf_meta(root: Option<&str>, config: Option<&str>) -> (PacmanConfMeta, bool) {
    let default_db = Path::new(root.unwrap_or("/")).join("var/lib/pacman");

    #[cfg(feature = "pacman")]
    {
        if let Ok(conf) = crate::core::alpm_init::load_pacman_config(root, config) {
            let db_path = if conf.db_path.is_empty() {
                default_db
            } else {
                PathBuf::from(&conf.db_path)
            };
            let meta = PacmanConfMeta {
                db_path: Some(db_path),
                cache_dirs: conf.cache_dir.into_iter().map(PathBuf::from).collect(),
                ignore_pkgs: conf.ignore_pkg,
                repos: conf.repos.into_iter().map(|r| r.name).collect(),
            };
            return (meta, true);
        }
        (
            PacmanConfMeta {
                db_path: Some(default_db),
                ..Default::default()
            },
            false,
        )
    }

    #[cfg(not(feature = "pacman"))]
    {
        let mut cmd = std::process::Command::new("pacman-conf");
        cmd.stdin(std::process::Stdio::null());
        if let Some(c) = config {
            cmd.arg(format!("--config={c}"));
        }
        if let Some(r) = root {
            cmd.arg(format!("--root={r}"));
        }
        if let Ok(out) = cmd.output()
            && out.status.success()
        {
            let mut meta = parse_pacman_conf_meta(&String::from_utf8_lossy(&out.stdout));
            if meta.db_path.is_none() {
                meta.db_path = Some(default_db);
            }
            return (meta, true);
        }
        (
            PacmanConfMeta {
                db_path: Some(default_db),
                ..Default::default()
            },
            false,
        )
    }
}

pub(crate) fn resolve_cache_dirs(root: Option<&str>, config: Option<&str>) -> Vec<PathBuf> {
    if config.is_some() || root.is_none() {
        let (meta, _) = resolve_pacman_conf_meta(root, config);
        if !meta.cache_dirs.is_empty() {
            return meta.cache_dirs;
        }
    }
    vec![Path::new(root.unwrap_or("/")).join("var/cache/pacman/pkg")]
}

pub(crate) fn resolve_ignore_pkgs(root: Option<&str>, config: Option<&str>) -> Vec<String> {
    let (meta, _) = resolve_pacman_conf_meta(root, config);
    meta.ignore_pkgs
}

pub(crate) fn resolve_db_and_repos(
    root: Option<&str>,
    config: Option<&str>,
) -> (PathBuf, Option<Vec<String>>) {
    let default_db = Path::new(root.unwrap_or("/")).join("var/lib/pacman");
    let (meta, conf_loaded) = resolve_pacman_conf_meta(root, config);
    (
        meta.db_path.unwrap_or(default_db),
        conf_loaded.then_some(meta.repos),
    )
}

pub(crate) fn inspect_sync_freshness_in(
    sync_dir: &Path,
    configured_repos: Option<&[String]>,
) -> SyncFreshness {
    let mut db_names: HashSet<String> = HashSet::new();
    let mut newest_mtime: Option<std::time::SystemTime> = None;

    if let Ok(entries) = std::fs::read_dir(sync_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("db") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    db_names.insert(stem.to_string());
                }
                if let Ok(metadata) = entry.metadata()
                    && let Ok(modified) = metadata.modified()
                {
                    match newest_mtime {
                        Some(newest) if modified > newest => newest_mtime = Some(modified),
                        None => newest_mtime = Some(modified),
                        _ => {}
                    }
                }
            }
        }
    }

    let missing_all = db_names.is_empty();
    let no_repos_configured = configured_repos.is_some_and(|repos| repos.is_empty());
    let missing_repos = configured_repos
        .map(|repos| {
            repos
                .iter()
                .filter(|repo| !db_names.contains(repo.as_str()))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let stale = newest_mtime
        .and_then(|newest| std::time::SystemTime::now().duration_since(newest).ok())
        .is_some_and(|duration| duration.as_secs() > 7 * 24 * 60 * 60);

    SyncFreshness {
        missing_all,
        missing_repos,
        no_repos_configured,
        stale,
    }
}

pub fn check_sync_freshness(
    root: Option<&str>,
    config: Option<&str>,
    dry_run: bool,
) -> SyncFreshness {
    if dry_run {
        return SyncFreshness::default();
    }

    let (db_root, configured_repos) = resolve_db_and_repos(root, config);
    let sync_dir = db_root.join("sync");
    let status = inspect_sync_freshness_in(&sync_dir, configured_repos.as_deref());

    if status.no_repos_configured {
        println!(
            "{} no sync repositories configured in pacman.conf.",
            "::".yellow()
        );
    } else if status.missing_all {
        println!(
            "{} package databases are missing. (run 'haj sync' to update)",
            "::".yellow()
        );
    } else if !status.missing_repos.is_empty() {
        println!(
            "{} missing database file(s) for configured repo(s): {}. (run 'haj sync' to update)",
            "::".yellow(),
            status.missing_repos.join(", ")
        );
    }

    if status.stale {
        println!(
            "{} package databases are stale (older than 7 days). (run 'haj sync' to update)",
            "::".yellow()
        );
    }

    status
}

#[cfg(feature = "pacman")]
pub struct AlpmCatalogSnapshot {
    pub packages: Vec<crate::core::package::PackageModel>,
    pub installed_count: usize,
    pub updates_count: usize,
    pub explicit_count: usize,
    pub orphan_count: usize,
    pub groups: Vec<(String, Vec<String>)>,
}

#[cfg(feature = "pacman")]
pub fn is_alpm_orphan(pkg: &alpm::Package) -> bool {
    pkg.reason() == alpm::PackageReason::Depend
        && pkg.required_by().is_empty()
        && pkg.optional_for().is_empty()
}

#[cfg(feature = "pacman")]
pub fn collect_alpm_catalog(alpm: &alpm::Alpm, include_extras: bool) -> AlpmCatalogSnapshot {
    let mut installed_map: std::collections::HashMap<String, (String, i64)> =
        std::collections::HashMap::with_capacity(2048);
    let mut explicit_count = 0usize;
    let mut orphan_count = 0usize;

    for pkg in alpm.localdb().pkgs() {
        if include_extras {
            if pkg.reason() == alpm::PackageReason::Explicit {
                explicit_count += 1;
            }
            if is_alpm_orphan(pkg) {
                orphan_count += 1;
            }
        }
        installed_map.insert(
            pkg.name().to_string(),
            (pkg.version().as_str().to_string(), pkg.isize()),
        );
    }

    let mut package_list = Vec::with_capacity(26_000);
    let mut seen_packages = std::collections::HashSet::with_capacity(26_000);
    let mut groups_map: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    let mut installed_count = 0usize;
    let mut updates_count = 0usize;

    for db in alpm.syncdbs() {
        let db_name = db.name();
        for pkg in db.pkgs() {
            let name_str = pkg.name();
            if include_extras {
                for group in pkg.groups() {
                    groups_map
                        .entry(group.to_string())
                        .or_default()
                        .push(name_str.to_string());
                }
            }
            if seen_packages.contains(name_str) {
                continue;
            }
            let name = name_str.to_string();
            seen_packages.insert(name.clone());

            let pkg_ver = pkg.version().as_str();
            let (is_installed, is_upgradable) = match installed_map.get(name_str) {
                Some((local_ver, _)) => {
                    installed_count += 1;
                    let upgradable =
                        alpm::vercmp(pkg_ver, local_ver.as_str()) == std::cmp::Ordering::Greater;
                    if upgradable {
                        updates_count += 1;
                    }
                    (true, upgradable)
                }
                None => (false, false),
            };

            package_list.push(crate::core::package::PackageModel {
                name,
                version: pkg_ver.to_string(),
                repo: db_name.to_string(),
                is_installed,
                is_upgradable,
                size_mb: pkg.isize() as f64 / 1_048_576.0,
                desc: None,
            });
        }
    }

    for (name, (version, isize)) in installed_map {
        if !seen_packages.contains(&name) {
            installed_count += 1;
            package_list.push(crate::core::package::PackageModel {
                name,
                version,
                repo: "local/aur".to_string(),
                is_installed: true,
                is_upgradable: false,
                size_mb: isize as f64 / 1_048_576.0,
                desc: None,
            });
        }
    }

    package_list.sort_by(|a, b| a.name.cmp(&b.name));
    let groups = if include_extras {
        groups_map
            .into_iter()
            .map(|(k, mut pkgs)| {
                pkgs.sort();
                pkgs.dedup();
                (k, pkgs)
            })
            .collect()
    } else {
        Vec::new()
    };

    AlpmCatalogSnapshot {
        packages: package_list,
        installed_count,
        updates_count,
        explicit_count,
        orphan_count,
        groups,
    }
}

#[cfg(feature = "pacman")]
pub fn get_all_packages(
    alpm: &alpm::Alpm,
) -> (Vec<crate::core::package::PackageModel>, usize, usize) {
    let snap = collect_alpm_catalog(alpm, false);
    (snap.packages, snap.installed_count, snap.updates_count)
}

#[cfg(feature = "pacman")]
pub fn vercmp(a: &str, b: &str) -> std::cmp::Ordering {
    alpm::vercmp(a, b)
}

#[cfg(not(feature = "pacman"))]
pub fn vercmp(a: &str, b: &str) -> std::cmp::Ordering {
    pure_vercmp(a, b)
}

#[cfg(any(not(feature = "pacman"), test))]
fn pure_vercmp(a: &str, b: &str) -> std::cmp::Ordering {
    if a == b {
        return std::cmp::Ordering::Equal;
    }

    fn split_evr(v: &str) -> (&str, &str, Option<&str>) {
        let (epoch, rest) = match v.split_once(':') {
            Some((e, r)) if !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit()) => (e, r),
            _ => ("0", v),
        };
        match rest.rsplit_once('-') {
            Some((ver, rel)) => (epoch, ver, Some(rel)),
            None => (epoch, rest, None),
        }
    }

    fn cmp_rpmver(mut s1: &[u8], mut s2: &[u8]) -> std::cmp::Ordering {
        while !s1.is_empty() && !s2.is_empty() {
            while let Some(&b) = s1.first() {
                if b.is_ascii_alphanumeric() {
                    break;
                }
                s1 = &s1[1..];
            }
            while let Some(&b) = s2.first() {
                if b.is_ascii_alphanumeric() {
                    break;
                }
                s2 = &s2[1..];
            }
            if s1.is_empty() || s2.is_empty() {
                break;
            }

            let is_num1 = s1[0].is_ascii_digit();
            let is_num2 = s2[0].is_ascii_digit();
            if is_num1 != is_num2 {
                return if is_num1 {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Less
                };
            }

            let take = |s: &[u8], num: bool| -> usize {
                s.iter()
                    .take_while(|b| {
                        if num {
                            b.is_ascii_digit()
                        } else {
                            b.is_ascii_alphabetic()
                        }
                    })
                    .count()
            };

            let len1 = take(s1, is_num1);
            let len2 = take(s2, is_num2);
            let (seg1, rest1) = s1.split_at(len1);
            let (seg2, rest2) = s2.split_at(len2);
            s1 = rest1;
            s2 = rest2;

            let ord = if is_num1 {
                fn trim(seg: &[u8]) -> &[u8] {
                    let i = seg.iter().position(|&b| b != b'0').unwrap_or(seg.len());
                    &seg[i..]
                }
                let (t1, t2) = (trim(seg1), trim(seg2));
                t1.len().cmp(&t2.len()).then_with(|| t1.cmp(t2))
            } else {
                seg1.cmp(seg2)
            };

            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }

        if s1.is_empty() && s2.is_empty() {
            std::cmp::Ordering::Equal
        } else if s1.is_empty() {
            if s2.first().is_some_and(|b| b.is_ascii_alphabetic()) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Less
            }
        } else if s1.first().is_some_and(|b| b.is_ascii_alphabetic()) {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    }

    let (e1, v1, r1) = split_evr(a);
    let (e2, v2, r2) = split_evr(b);

    let ord = cmp_rpmver(e1.as_bytes(), e2.as_bytes())
        .then_with(|| cmp_rpmver(v1.as_bytes(), v2.as_bytes()));
    if ord != std::cmp::Ordering::Equal {
        return ord;
    }

    match (r1, r2) {
        (Some(rel1), Some(rel2)) => cmp_rpmver(rel1.as_bytes(), rel2.as_bytes()),
        _ => std::cmp::Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SyncFreshness, inspect_sync_freshness_in, parse_pacman_conf_meta, pure_vercmp,
        wildcard_match,
    };
    use std::cmp::Ordering;
    use std::fs;

    #[test]
    fn pure_vercmp_matches_pacman_semantics() {
        assert_eq!(pure_vercmp("1.0-1", "1.0-1"), Ordering::Equal);
        assert_eq!(pure_vercmp("1.0-2", "1.0-1"), Ordering::Greater);
        assert_eq!(pure_vercmp("1.10-1", "1.2-1"), Ordering::Greater);
        assert_eq!(pure_vercmp("1:1.0-1", "9.9-1"), Ordering::Greater);
        assert_eq!(pure_vercmp("1.0alpha-1", "1.0-1"), Ordering::Less);
        assert_eq!(pure_vercmp("1.0", "1.0-5"), Ordering::Equal);
    }

    #[test]
    fn parse_pacman_conf_meta_extracts_db_cache_ignore_and_repos() {
        let sample = "\
[options]
RootDir = /mnt
DBPath = /mnt/var/lib/pacman/
[core]
Usage = All
[arch4edu]
Usage = All
";
        let parsed = parse_pacman_conf_meta(sample);
        assert_eq!(
            parsed.db_path,
            Some(std::path::PathBuf::from("/mnt/var/lib/pacman/"))
        );
        assert_eq!(
            parsed.repos,
            vec!["core".to_string(), "arch4edu".to_string()]
        );

        let no_repos = parse_pacman_conf_meta("[options]\nDBPath = /var/lib/pacman/\n");
        assert!(no_repos.repos.is_empty());

        let meta = parse_pacman_conf_meta(
            "[options]\nCacheDir = /mnt/cache1/\nCacheDir = /mnt/cache2/\nIgnorePkg = beeper\nIgnorePkg = *-git foo?\n[core]\n",
        );
        assert_eq!(meta.cache_dirs.len(), 2);
        assert_eq!(meta.ignore_pkgs, vec!["beeper", "*-git", "foo?"]);
        assert!(wildcard_match("*-git", "yay-git"));
        assert!(!wildcard_match("*-git", "yay-bin"));
        assert!(wildcard_match("foo?", "fooa"));
        assert!(!wildcard_match("foo?", "fooab"));
    }

    #[test]
    fn inspect_sync_freshness_detects_missing_configured_repos() {
        let base = std::env::temp_dir().join(format!("haj_sync_fresh_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let repos = vec!["core".to_string(), "arch4edu".to_string()];
        let empty = inspect_sync_freshness_in(&base, Some(&repos));
        assert_eq!(
            empty,
            SyncFreshness {
                missing_all: true,
                missing_repos: vec!["core".to_string(), "arch4edu".to_string()],
                no_repos_configured: false,
                stale: false,
            }
        );

        let no_cfg = inspect_sync_freshness_in(&base, Some(&[]));
        assert!(no_cfg.no_repos_configured);

        fs::write(base.join("core.db"), "db").unwrap();
        let partial = inspect_sync_freshness_in(&base, Some(&repos));
        assert_eq!(
            partial,
            SyncFreshness {
                missing_all: false,
                missing_repos: vec!["arch4edu".to_string()],
                no_repos_configured: false,
                stale: false,
            }
        );

        fs::write(base.join("arch4edu.db"), "db").unwrap();
        let ok = inspect_sync_freshness_in(&base, Some(&repos));
        assert_eq!(ok, SyncFreshness::default());

        let _ = fs::remove_dir_all(&base);
    }
}
