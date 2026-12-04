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

#[cfg(feature = "pacman")]
fn find_matching_installed(local_db: &alpm::Db, c_name: &str) -> Vec<String> {
    let mut matches = Vec::new();
    if let Ok(installed) = local_db.pkg(c_name) {
        matches.push(installed.name().to_string());
    }
    for installed in local_db.pkgs() {
        if installed.name() != c_name
            && installed
                .provides()
                .iter()
                .any(|prov| prov.name() == c_name)
        {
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
                for installed_name in find_matching_installed(local_db, conflict.name()) {
                    if installed_name != pkg.name() {
                        conflicts.push(ConflictInfo {
                            incoming_pkg: pkg.name().to_string(),
                            installed_pkg: installed_name,
                            constraint: constraint.clone(),
                        });
                    }
                }
            }
        }
    }

    for (aur_pkg, aur_conflicts) in aur_conflicts_map {
        for constraint_str in aur_conflicts {
            let (c_name, constraint_val) = parse_aur_conflict(constraint_str);
            for installed_name in find_matching_installed(local_db, c_name) {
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
            let matching_incoming = native_pkgs
                .iter()
                .map(|p| strip_repo_prefix(p))
                .chain(aur_conflicts_map.keys().map(String::as_str))
                .find(|&p| p == c_name);
            if let Some(incoming) = matching_incoming
                && incoming != installed.name()
            {
                conflicts.push(ConflictInfo {
                    incoming_pkg: incoming.to_string(),
                    installed_pkg: installed.name().to_string(),
                    constraint: format_dep_constraint(conflict),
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
    use super::{parse_aur_conflict, strip_repo_prefix};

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
    }
}
