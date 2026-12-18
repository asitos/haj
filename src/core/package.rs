use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;

/// Semantic origin classification for a package, independent of distro repo names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageSource {
    Official(String),
    External(String),
    Local,
}

impl PackageSource {
    pub fn from_repo(repo: &str) -> Self {
        match repo {
            "aur" | "local/aur" | "copr" | "ppa" | "flatpak" => Self::External(repo.to_string()),
            "local" => Self::Local,
            other => Self::Official(other.to_string()),
        }
    }

    pub fn is_external(&self) -> bool {
        matches!(self, Self::External(_))
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local)
    }

    pub fn is_official(&self) -> bool {
        matches!(self, Self::Official(_))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PackageModel {
    pub name: String,
    pub version: String,
    pub repo: String,
    pub is_installed: bool,
    pub is_upgradable: bool,
    pub size_mb: f64,
    pub desc: Option<String>,
}

impl PackageModel {
    pub fn source(&self) -> PackageSource {
        PackageSource::from_repo(&self.repo)
    }

    pub fn is_external(&self) -> bool {
        self.source().is_external()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct InventoryDiff {
    pub installed: Vec<(String, String)>,
    pub upgraded: Vec<(String, String, String)>,
    pub downgraded: Vec<(String, String, String)>,
    pub removed: Vec<(String, String)>,
}

impl InventoryDiff {
    pub fn is_empty(&self) -> bool {
        self.installed.is_empty()
            && self.upgraded.is_empty()
            && self.downgraded.is_empty()
            && self.removed.is_empty()
    }
}

pub fn compute_inventory_diff(before: &[PackageModel], after: &[PackageModel]) -> InventoryDiff {
    let before_map: HashMap<&str, &str> = before
        .iter()
        .map(|p| (p.name.as_str(), p.version.as_str()))
        .collect();
    let after_map: HashMap<&str, &str> = after
        .iter()
        .map(|p| (p.name.as_str(), p.version.as_str()))
        .collect();

    let mut diff = InventoryDiff::default();
    for (name, new_ver) in &after_map {
        match before_map.get(name) {
            None => diff
                .installed
                .push(((*name).to_string(), (*new_ver).to_string())),
            Some(old_ver) if old_ver != new_ver => {
                match crate::core::pacman::vercmp(new_ver, old_ver) {
                    Ordering::Less => diff.downgraded.push((
                        (*name).to_string(),
                        (*old_ver).to_string(),
                        (*new_ver).to_string(),
                    )),
                    _ => diff.upgraded.push((
                        (*name).to_string(),
                        (*old_ver).to_string(),
                        (*new_ver).to_string(),
                    )),
                }
            }
            Some(_) => {}
        }
    }
    for (name, old_ver) in &before_map {
        if !after_map.contains_key(name) {
            diff.removed
                .push(((*name).to_string(), (*old_ver).to_string()));
        }
    }
    diff.installed.sort();
    diff.upgraded.sort();
    diff.downgraded.sort();
    diff.removed.sort();
    diff
}

pub fn format_inventory_diff_plain(diff: &InventoryDiff) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, ver) in &diff.installed {
        lines.push(format!("  + {name} ({ver})"));
    }
    for (name, old, new) in &diff.upgraded {
        lines.push(format!("  ↑ {name} ({old} -> {new})"));
    }
    for (name, old, new) in &diff.downgraded {
        lines.push(format!("  ↓ {name} ({old} -> {new})"));
    }
    for (name, ver) in &diff.removed {
        lines.push(format!("  - {name} ({ver})"));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_package_source_classification() {
        assert_eq!(
            PackageSource::from_repo("aur"),
            PackageSource::External("aur".into())
        );
        assert!(PackageSource::from_repo("local/aur").is_external());
        assert!(PackageSource::from_repo("copr").is_external());
        assert!(PackageSource::from_repo("local").is_local());
        assert_eq!(
            PackageSource::from_repo("extra"),
            PackageSource::Official("extra".into())
        );
        assert!(PackageSource::from_repo("fedora").is_official());
    }

    #[test]
    fn test_compute_inventory_diff_tracks_all_changes() {
        let pkg = |n: &str, v: &str| PackageModel {
            name: n.into(),
            version: v.into(),
            ..Default::default()
        };
        let before = vec![
            pkg("curl", "8.0-1"),
            pkg("vim", "9.1-2"),
            pkg("nano", "7.0-1"),
            pkg("bash", "5.2-1"),
        ];
        let after = vec![
            pkg("curl", "8.1-1"),
            pkg("vim", "9.0-1"),
            pkg("bash", "5.2-1"),
            pkg("ripgrep", "14.1-1"),
        ];
        let diff = compute_inventory_diff(&before, &after);
        assert_eq!(diff.installed, vec![("ripgrep".into(), "14.1-1".into())]);
        assert_eq!(
            diff.upgraded,
            vec![("curl".into(), "8.0-1".into(), "8.1-1".into())]
        );
        assert_eq!(
            diff.downgraded,
            vec![("vim".into(), "9.1-2".into(), "9.0-1".into())]
        );
        assert_eq!(diff.removed, vec![("nano".into(), "7.0-1".into())]);

        let lines = format_inventory_diff_plain(&diff);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("+ ripgrep (14.1-1)"));
        assert!(lines[1].contains("↑ curl (8.0-1 -> 8.1-1)"));
        assert!(lines[2].contains("↓ vim (9.1-2 -> 9.0-1)"));
        assert!(lines[3].contains("- nano (7.0-1)"));
    }
}
