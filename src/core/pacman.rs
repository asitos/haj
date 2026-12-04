use crossterm::style::Stylize;

pub fn check_sync_freshness(root: Option<&str>, config: Option<&str>, dry_run: bool) {
    if dry_run {
        return;
    }

    let mut missing = true;
    let mut newest_mtime: Option<std::time::SystemTime> = None;
    let db_root = {
        #[cfg(feature = "pacman")]
        {
            crate::core::alpm_init::load_pacman_config(root, config)
                .map(|c| std::path::PathBuf::from(c.db_path))
                .unwrap_or_else(|_| {
                    std::path::Path::new(root.unwrap_or("/")).join("var/lib/pacman")
                })
        }
        #[cfg(not(feature = "pacman"))]
        {
            let _ = config;
            std::path::Path::new(root.unwrap_or("/")).join("var/lib/pacman")
        }
    };
    let sync_dir = db_root.join("sync");

    if let Ok(entries) = std::fs::read_dir(&sync_dir) {
        for entry in entries.flatten() {
            if entry.path().extension().and_then(|s| s.to_str()) == Some("db") {
                missing = false;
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

    let mut needs_sync = false;
    if let Some(newest) = newest_mtime
        && let Ok(duration) = std::time::SystemTime::now().duration_since(newest)
        && duration.as_secs() > 7 * 24 * 60 * 60
    {
        needs_sync = true;
    }

    if missing || needs_sync {
        let msg = if missing {
            "package databases are missing."
        } else {
            "package databases are stale (older than 7 days)."
        };
        println!("{} {} (run 'haj sync' to update)", "::".yellow(), msg);
    }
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
    use super::pure_vercmp;
    use std::cmp::Ordering;

    #[test]
    fn pure_vercmp_matches_pacman_semantics() {
        assert_eq!(pure_vercmp("1.0-1", "1.0-1"), Ordering::Equal);
        assert_eq!(pure_vercmp("1.0-2", "1.0-1"), Ordering::Greater);
        assert_eq!(pure_vercmp("1.10-1", "1.2-1"), Ordering::Greater);
        assert_eq!(pure_vercmp("1:1.0-1", "9.9-1"), Ordering::Greater);
        assert_eq!(pure_vercmp("1.0alpha-1", "1.0-1"), Ordering::Less);
        assert_eq!(pure_vercmp("1.0", "1.0-5"), Ordering::Equal);
    }
}
