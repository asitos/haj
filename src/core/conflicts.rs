#[cfg(feature = "pacman")]
use alpm::Alpm;
#[cfg(feature = "pacman")]
use std::collections::HashMap;

#[cfg(feature = "pacman")]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConflictInfo {
    pub incoming_pkg: String,
    pub installed_pkg: String,
    pub constraint: Option<String>,
}

#[cfg(any(test, not(feature = "pacman")))]
pub fn strip_repo_prefix(target: &str) -> &str {
    target.split_once('/').map_or(target, |(_, name)| name)
}

pub fn parse_aur_conflict(raw: &str) -> (&str, Option<String>) {
    for op in ["<=", ">=", "==", "<", ">", "="] {
        if let Some(idx) = raw.find(op) {
            return (&raw[..idx], Some(raw[idx..].to_string()));
        }
    }
    (raw, None)
}

pub fn version_satisfies_constraint(version: &str, constraint: Option<&str>) -> bool {
    let Some(raw) = constraint.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let (op, req) = if let Some(rest) = raw.strip_prefix("<=") {
        ("<=", rest)
    } else if let Some(rest) = raw.strip_prefix(">=") {
        (">=", rest)
    } else if let Some(rest) = raw.strip_prefix("==") {
        ("=", rest)
    } else if let Some(rest) = raw.strip_prefix('<') {
        ("<", rest)
    } else if let Some(rest) = raw.strip_prefix('>') {
        (">", rest)
    } else if let Some(rest) = raw.strip_prefix('=') {
        ("=", rest)
    } else {
        return true;
    };
    let ord = crate::core::pacman::vercmp(version, req.trim());
    match op {
        "<=" => ord != std::cmp::Ordering::Greater,
        ">=" => ord != std::cmp::Ordering::Less,
        "<" => ord == std::cmp::Ordering::Less,
        ">" => ord == std::cmp::Ordering::Greater,
        "=" => ord == std::cmp::Ordering::Equal,
        _ => true,
    }
}

pub fn provides_entry_matches(
    prov_name: &str,
    prov_ver: Option<&str>,
    c_name: &str,
    constraint: Option<&str>,
) -> bool {
    prov_name == c_name
        && match (constraint, prov_ver) {
            (None, _) => true,
            (Some(_), Some(pv)) => version_satisfies_constraint(pv, constraint),
            (Some(_), None) => false,
        }
}

#[cfg(feature = "pacman")]
fn find_matching_installed(
    local_db: &alpm::Db,
    c_name: &str,
    constraint: Option<&str>,
) -> Vec<String> {
    let mut matches = Vec::new();
    if let Ok(installed) = local_db.pkg(c_name)
        && version_satisfies_constraint(installed.version().as_str(), constraint)
    {
        matches.push(installed.name().to_string());
    }
    for installed in local_db.pkgs() {
        if installed.name() == c_name {
            continue;
        }
        if installed.provides().iter().any(|prov| {
            provides_entry_matches(
                prov.name(),
                prov.version().map(|v| v.as_str()),
                c_name,
                constraint,
            )
        }) {
            matches.push(installed.name().to_string());
        }
    }
    matches
}

#[cfg(feature = "pacman")]
fn format_dep_constraint(dep: &alpm::Dep) -> Option<String> {
    let mod_str = match dep.depmod() {
        alpm::DepMod::Any => "",
        alpm::DepMod::Eq => "=",
        alpm::DepMod::Ge => ">=",
        alpm::DepMod::Le => "<=",
        alpm::DepMod::Gt => ">",
        alpm::DepMod::Lt => "<",
    };
    dep.version().map(|v| format!("{mod_str}{}", v.as_str()))
}

#[cfg(feature = "pacman")]
pub fn detect_conflicts(
    alpm_handle: &Alpm,
    native_pkgs: &[String],
    aur_conflicts_map: &HashMap<String, Vec<String>>,
) -> Vec<ConflictInfo> {
    let mut conflicts = Vec::new();
    let local_db = alpm_handle.localdb();
    let mut resolved_native = Vec::new();

    for raw_target in native_pkgs {
        let (repo_filter, lookup) = match raw_target.split_once('/') {
            Some((repo, name)) => (Some(repo), name),
            None => (None, raw_target.as_str()),
        };
        let mut resolved_pkg = None;
        for db in alpm_handle.syncdbs() {
            if let Some(repo) = repo_filter
                && db.name() != repo
            {
                continue;
            }
            if let Ok(pkg) = db.pkg(lookup) {
                resolved_pkg = Some(pkg);
                break;
            }
        }
        if resolved_pkg.is_none() {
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
                    resolved_pkg = Some(pkg);
                    break;
                }
            }
        }
        if let Some(pkg) = resolved_pkg {
            for conflict in pkg.conflicts() {
                let constraint = format_dep_constraint(conflict);
                for installed_name in
                    find_matching_installed(local_db, conflict.name(), constraint.as_deref())
                {
                    if installed_name != pkg.name() {
                        conflicts.push(ConflictInfo {
                            incoming_pkg: pkg.name().to_string(),
                            installed_pkg: installed_name,
                            constraint: constraint.clone(),
                        });
                    }
                }
            }
            resolved_native.push(pkg);
        }
    }

    for (aur_pkg, aur_conflicts) in aur_conflicts_map {
        for constraint_str in aur_conflicts {
            let (c_name, constraint_val) = parse_aur_conflict(constraint_str);
            for installed_name in
                find_matching_installed(local_db, c_name, constraint_val.as_deref())
            {
                if &installed_name != aur_pkg {
                    conflicts.push(ConflictInfo {
                        incoming_pkg: aur_pkg.clone(),
                        installed_pkg: installed_name,
                        constraint: constraint_val.clone(),
                    });
                }
            }
        }
    }

    for installed in local_db.pkgs() {
        for conflict in installed.conflicts() {
            let c_name = conflict.name();
            let constraint = format_dep_constraint(conflict);
            for pkg in &resolved_native {
                if pkg.name() == installed.name() {
                    continue;
                }
                let direct_hit = pkg.name() == c_name
                    && version_satisfies_constraint(pkg.version().as_str(), constraint.as_deref());
                let prov_hit = pkg.provides().iter().any(|prov| {
                    provides_entry_matches(
                        prov.name(),
                        prov.version().map(|v| v.as_str()),
                        c_name,
                        constraint.as_deref(),
                    )
                });
                if direct_hit || prov_hit {
                    conflicts.push(ConflictInfo {
                        incoming_pkg: pkg.name().to_string(),
                        installed_pkg: installed.name().to_string(),
                        constraint: constraint.clone(),
                    });
                }
            }
            if aur_conflicts_map.contains_key(c_name) && c_name != installed.name() {
                conflicts.push(ConflictInfo {
                    incoming_pkg: c_name.to_string(),
                    installed_pkg: installed.name().to_string(),
                    constraint,
                });
            }
        }
    }

    conflicts.sort();
    conflicts.dedup();
    conflicts
}

#[cfg(test)]
mod tests {
    use super::{
        parse_aur_conflict, provides_entry_matches, strip_repo_prefix, version_satisfies_constraint,
    };

    #[test]
    fn test_parse_aur_conflict_ops() {
        assert_eq!(parse_aur_conflict("nvidia"), ("nvidia", None));
        assert_eq!(
            parse_aur_conflict("nvidia>=550"),
            ("nvidia", Some(">=550".into()))
        );
        assert_eq!(parse_aur_conflict("foo=1.0"), ("foo", Some("=1.0".into())));
        assert_eq!(strip_repo_prefix("extra/wayland"), "wayland");
        assert_eq!(strip_repo_prefix("wayland"), "wayland");

        // mkinitcpio<38-1 must not match installed 40-1, must match 37.1-1.
        assert!(!version_satisfies_constraint("40-1", Some("<38-1")));
        assert!(version_satisfies_constraint("37.1-1", Some("<38-1")));
        assert!(version_satisfies_constraint("550.54-1", Some(">=550")));
        assert!(version_satisfies_constraint("1.0-1", Some("=1.0-1")));
        assert!(version_satisfies_constraint("2.0-1", None));

        assert!(provides_entry_matches("sh", None, "sh", None));
        assert!(!provides_entry_matches("sh", None, "sh", Some(">=5.0")));
        assert!(provides_entry_matches(
            "foo",
            Some("2.1-1"),
            "foo",
            Some(">=2.0")
        ));
    }
}
