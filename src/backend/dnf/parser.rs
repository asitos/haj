use crate::backend::traits::{
    ConflictInfo, HistoryEntry, InstallSummary, LogEntry, PackageDetails, TransactionAction,
};
use crate::core::package::PackageModel;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

pub(crate) fn strip_rpm_arch(name_arch: &str) -> String {
    let trimmed = name_arch.trim();
    if let Some((name, arch)) = trimmed.rsplit_once('.')
        && matches!(
            arch,
            "x86_64" | "aarch64" | "noarch" | "i686" | "i386" | "armv7hl" | "ppc64le" | "s390x"
        )
    {
        return name.to_string();
    }
    trimmed.to_string()
}

pub(crate) fn normalize_evr(evr: &str) -> String {
    evr.trim().trim_start_matches("(none):").to_string()
}

pub fn detect_dnf_flavor(has_dnf5_bin: bool, version_stdout: &str) -> (&'static str, bool) {
    if has_dnf5_bin || version_stdout.to_ascii_lowercase().contains("dnf5") {
        ("dnf5", true)
    } else {
        ("dnf", false)
    }
}

#[derive(Deserialize)]
struct Dnf5RepoqueryEntry {
    name: String,
    #[serde(default)]
    evr: Option<String>,
    #[serde(default)]
    epoch: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    release: Option<String>,
    #[serde(default, alias = "repo_name", alias = "from_repo")]
    reponame: Option<String>,
    #[serde(default, alias = "install_size", alias = "size")]
    install_size: Option<u64>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    recommends: Vec<String>,
}

impl Dnf5RepoqueryEntry {
    fn version_string(&self) -> String {
        if let Some(ref evr) = self.evr {
            return normalize_evr(evr);
        }
        let v = self.version.as_deref().unwrap_or("0");
        let r = self.release.as_deref().unwrap_or("0");
        match self.epoch.as_deref() {
            Some(e) if !e.is_empty() && e != "0" && e != "(none)" => format!("{e}:{v}-{r}"),
            _ => format!("{v}-{r}"),
        }
    }
}

pub fn parse_dnf5_repoquery_json(stdout: &str, installed: &HashSet<String>) -> Vec<PackageModel> {
    let Ok(entries) = serde_json::from_str::<Vec<Dnf5RepoqueryEntry>>(stdout) else {
        return Vec::new();
    };
    entries
        .into_iter()
        .map(|e| {
            let version = e.version_string();
            let repo = e
                .reponame
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| "dnf".to_string());
            let is_installed = installed.contains(&e.name) || repo == "@System";
            PackageModel {
                name: e.name,
                version,
                repo,
                is_installed,
                is_upgradable: false,
                size_mb: e.install_size.unwrap_or(0) as f64 / 1_048_576.0,
                desc: e.summary,
            }
        })
        .collect()
}

pub fn parse_dnf5_details_json(stdout: &str) -> Option<PackageDetails> {
    let entries = serde_json::from_str::<Vec<Dnf5RepoqueryEntry>>(stdout).ok()?;
    let e = entries.into_iter().next()?;
    let repo = e
        .reponame
        .clone()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "dnf".to_string());
    let version = e.version_string();
    let is_installed = repo == "@System";
    Some(PackageDetails {
        package: PackageModel {
            name: e.name,
            version,
            repo,
            is_installed,
            is_upgradable: false,
            size_mb: e.install_size.unwrap_or(0) as f64 / 1_048_576.0,
            desc: e.summary,
        },
        install_reason: None,
        depends: e.requires,
        required_by: Vec::new(),
        opt_depends: e.recommends,
        votes: None,
    })
}

pub fn parse_dnf4_repoquery(stdout: &str, installed: &HashSet<String>) -> Vec<PackageModel> {
    let mut results = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let name = parts[0].trim().to_string();
        if name.is_empty() {
            continue;
        }
        let version = normalize_evr(parts[1]);
        let repo = if parts[2].trim().is_empty() {
            "dnf".to_string()
        } else {
            parts[2].trim().to_string()
        };
        let size_mb = parts
            .get(3)
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map_or(0.0, |b| b / 1_048_576.0);
        let desc = parts
            .get(4)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let is_installed = installed.contains(&name) || repo == "@System";
        results.push(PackageModel {
            name,
            version,
            repo,
            is_installed,
            is_upgradable: false,
            size_mb,
            desc,
        });
    }
    results
}

pub fn parse_rpm_qa(stdout: &str) -> Vec<PackageModel> {
    let mut results = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 2 {
            continue;
        }
        let name = parts[0].trim().to_string();
        if name.is_empty() {
            continue;
        }
        let version = normalize_evr(parts[1]);
        let size_mb = parts
            .get(2)
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map_or(0.0, |b| b / 1_048_576.0);
        let desc = parts
            .get(3)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        results.push(PackageModel {
            name,
            version,
            repo: "local".to_string(),
            is_installed: true,
            is_upgradable: false,
            size_mb,
            desc,
        });
    }
    results
}

pub fn merge_dnf_catalog(
    available: Vec<PackageModel>,
    mut installed: HashMap<String, PackageModel>,
    updates: &[(String, String, String)],
) -> Vec<PackageModel> {
    for (name, _, _) in updates {
        if let Some(pkg) = installed.get_mut(name) {
            pkg.is_upgradable = true;
        }
    }
    for pkg in available {
        installed
            .entry(pkg.name.clone())
            .and_modify(|existing| {
                if existing.repo == "local" && pkg.repo != "@System" && !pkg.repo.is_empty() {
                    existing.repo = pkg.repo.clone();
                }
                if existing.desc.is_none() {
                    existing.desc = pkg.desc.clone();
                }
            })
            .or_insert(pkg);
    }
    let mut all: Vec<PackageModel> = installed.into_values().collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

pub fn parse_dnf_info_details(stdout: &str, package: &str) -> Option<PackageDetails> {
    let mut name = String::new();
    let mut version = String::new();
    let mut release = String::new();
    let mut repo = String::new();
    let mut size_mb = 0.0;
    let mut desc = None;

    for line in stdout.lines() {
        if line.trim().is_empty() && !name.is_empty() && !version.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "Name" if name.is_empty() => name = val.to_string(),
                "Version" if version.is_empty() => version = val.to_string(),
                "Release" if release.is_empty() => release = val.to_string(),
                "Repository" | "From repo" => {
                    if !val.is_empty() {
                        repo = val.to_string();
                    }
                }
                "Size" | "Installed size" => {
                    let parts: Vec<&str> = val.split_whitespace().collect();
                    if parts.len() >= 2
                        && let Ok(num) = parts[0].parse::<f64>()
                    {
                        let u = parts[1].to_ascii_lowercase();
                        size_mb = if u.starts_with('k') {
                            num / 1024.0
                        } else if u.starts_with('m') {
                            num
                        } else if u.starts_with('g') {
                            num * 1024.0
                        } else {
                            num / 1_048_576.0
                        };
                    }
                }
                "Summary" if desc.is_none() => desc = Some(val.to_string()),
                _ => {}
            }
        }
    }

    if version.is_empty() {
        return None;
    }
    let full_ver = if release.is_empty() {
        version
    } else {
        format!("{version}-{release}")
    };
    let is_installed = repo == "@System" || repo == "installed";
    Some(PackageDetails {
        package: PackageModel {
            name: if name.is_empty() {
                package.to_string()
            } else {
                name
            },
            version: full_ver,
            repo: if repo.is_empty() {
                "dnf".to_string()
            } else {
                repo
            },
            is_installed,
            is_upgradable: false,
            size_mb,
            desc,
        },
        install_reason: None,
        depends: Vec::new(),
        required_by: Vec::new(),
        opt_depends: Vec::new(),
        votes: None,
    })
}

pub fn parse_dnf_check_update(
    stdout: &str,
    installed_versions: &HashMap<String, String>,
) -> Vec<(String, String, String)> {
    let mut updates = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("Last metadata")
            || trimmed.starts_with("Updating and loading")
            || trimmed.starts_with("Repositories loaded")
            || trimmed.starts_with("Obsoleting")
            || trimmed.starts_with("Security:")
        {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() >= 3 && cols[0].contains('.') {
            let name = strip_rpm_arch(cols[0]);
            let new_ver = normalize_evr(cols[1]);
            let old_ver = installed_versions
                .get(&name)
                .cloned()
                .unwrap_or_else(|| "installed".to_string());
            updates.push((name, old_ver, new_ver));
        }
    }
    updates
}

pub fn parse_dnf_transaction_preview(stdout: &str) -> (Vec<InstallSummary>, Vec<ConflictInfo>) {
    let mut summaries = Vec::new();
    let mut conflicts = Vec::new();
    let mut section: Option<TransactionAction> = None;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Installing:") || trimmed.starts_with("Installing dependencies:") {
            section = Some(TransactionAction::Install);
            continue;
        } else if trimmed.starts_with("Upgrading:") {
            section = Some(TransactionAction::Upgrade);
            continue;
        } else if trimmed.starts_with("Removing:")
            || trimmed.starts_with("Removing dependent packages:")
            || trimmed.starts_with("Removing unused dependencies:")
        {
            section = Some(TransactionAction::Remove);
            continue;
        } else if trimmed.starts_with("Transaction Summary")
            || trimmed.starts_with("====")
            || trimmed.starts_with("Skipping packages with conflicts:")
        {
            section = None;
        }

        if let Some(ref action) = section
            && !trimmed.is_empty()
            && !trimmed.starts_with("Package")
        {
            let cols: Vec<&str> = trimmed.split_whitespace().collect();
            if cols.len() >= 3 {
                let name = strip_rpm_arch(cols[0]);
                let version = normalize_evr(cols[2]);
                if *action == TransactionAction::Remove && trimmed.contains("conflict") {
                    conflicts.push(ConflictInfo {
                        incoming_pkg: name.clone(),
                        installed_pkg: name.clone(),
                        constraint: Some("dnf conflict removal".to_string()),
                    });
                }
                summaries.push(InstallSummary {
                    action: action.clone(),
                    name,
                    version,
                    download_size_mb: 0.0,
                    install_size_mb: 0.0,
                });
            }
        }
    }

    (summaries, conflicts)
}

pub fn parse_dnf_autoremove_preview(stdout: &str) -> Vec<String> {
    let (summaries, _) = parse_dnf_transaction_preview(stdout);
    summaries
        .into_iter()
        .filter(|s| s.action == TransactionAction::Remove)
        .map(|s| s.name)
        .collect()
}

pub fn parse_dnf_history_list(stdout: &str, limit: usize) -> Vec<HistoryEntry> {
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("ID")
            || trimmed.starts_with("---")
            || trimmed.starts_with("==")
        {
            continue;
        }
        // DNF4 uses pipe-separated columns; DNF5 whitespace/column separated
        let (ts, cmd) = if trimmed.contains('|') {
            let cols: Vec<&str> = trimmed.split('|').map(str::trim).collect();
            if cols.len() >= 4 {
                (cols[2].to_string(), cols[1].to_string())
            } else {
                continue;
            }
        } else {
            let cols: Vec<&str> = trimmed.split_whitespace().collect();
            if cols.len() >= 5 && cols[0].chars().all(|c| c.is_ascii_digit()) {
                let ts = format!("{} {}", cols[cols.len() - 2], cols[cols.len() - 1]);
                let cmd = cols[1..cols.len() - 2].join(" ");
                (ts, cmd)
            } else {
                continue;
            }
        };

        let lower = cmd.to_ascii_lowercase();
        let action = if lower.contains("install") {
            "installed"
        } else if lower.contains("upgrade") || lower.contains("update") {
            "upgraded"
        } else if lower.contains("remove") || lower.contains("autoremove") {
            "removed"
        } else if lower.contains("downgrade") {
            "downgraded"
        } else {
            "transaction"
        };

        entries.push(HistoryEntry {
            timestamp: ts,
            action: action.to_string(),
            package: cmd,
            version: String::new(),
        });
        if entries.len() >= limit {
            break;
        }
    }
    entries
}

pub fn parse_dnf_rpm_log(content: &str, limit: usize) -> Vec<LogEntry> {
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(limit);
    lines[start..]
        .iter()
        .map(|line| {
            let parts: Vec<&str> = line.splitn(3, ' ').collect();
            if parts.len() >= 2 && parts[0].contains('T') {
                LogEntry {
                    timestamp: parts[0].to_string(),
                    message: parts[1..].join(" "),
                }
            } else {
                LogEntry {
                    timestamp: String::new(),
                    message: (*line).to_string(),
                }
            }
        })
        .collect()
}

pub fn parse_dnf_group_info(stdout: &str, installed: &HashSet<String>) -> Vec<PackageModel> {
    let mut pkgs = Vec::new();
    let mut in_pkg_section = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Mandatory Packages:")
            || trimmed.starts_with("Default Packages:")
            || trimmed.starts_with("Optional Packages:")
            || trimmed.starts_with("Conditional Packages:")
        {
            in_pkg_section = true;
            if let Some((_, rest)) = trimmed.split_once(':') {
                let p = rest.trim();
                if !p.is_empty() {
                    let name = p.to_string();
                    pkgs.push(PackageModel {
                        is_installed: installed.contains(&name),
                        name,
                        repo: "dnf-group".to_string(),
                        ..Default::default()
                    });
                }
            }
            continue;
        }
        if trimmed.contains(':') {
            in_pkg_section = false;
        }
        if in_pkg_section && !trimmed.is_empty() {
            let name = trimmed
                .trim_start_matches(['-', '*', '='])
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            if !name.is_empty() {
                pkgs.push(PackageModel {
                    is_installed: installed.contains(&name),
                    name,
                    repo: "dnf-group".to_string(),
                    ..Default::default()
                });
            }
        }
    }
    pkgs
}

pub fn parse_dnf_group_list(stdout: &str) -> Vec<(String, Vec<String>)> {
    let mut groups = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("ID")
            || trimmed.starts_with("Available")
            || trimmed.starts_with("Installed")
            || trimmed.starts_with("Updating")
            || trimmed.starts_with("Last metadata")
        {
            continue;
        }
        // DNF5 prints `<id>  <Name>  <yes|no>`; DNF4 indents group display names.
        let id = if line.starts_with(' ') {
            trimmed.to_string()
        } else {
            trimmed
                .split("  ")
                .next()
                .unwrap_or(trimmed)
                .trim()
                .to_string()
        };
        if !id.is_empty() && !groups.iter().any(|(g, _)| g == &id) {
            groups.push((id, Vec::new()));
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_dnf_flavor_and_evr_norm() {
        assert_eq!(detect_dnf_flavor(true, ""), ("dnf5", true));
        assert_eq!(
            detect_dnf_flavor(false, "dnf5 version 5.2.6.2"),
            ("dnf5", true)
        );
        assert_eq!(detect_dnf_flavor(false, "4.21.1"), ("dnf", false));
        assert_eq!(normalize_evr("(none):14.1.0-1.fc41"), "14.1.0-1.fc41");
        assert_eq!(strip_rpm_arch("ripgrep.x86_64"), "ripgrep");
        assert_eq!(strip_rpm_arch("python3-pip.noarch"), "python3-pip");
    }

    #[test]
    fn test_parse_dnf5_repoquery_json_and_details() {
        let json = r#"[
            {"name":"ripgrep","evr":"14.1.0-1.fc41","reponame":"fedora","install_size":4194304,"summary":"Line oriented search tool","requires":["libc.so.6"],"recommends":["git"]},
            {"name":"htop","epoch":"0","version":"3.3.0","release":"2.fc41","reponame":"updates","install_size":524288,"summary":"Interactive process viewer"}
        ]"#;
        let installed = HashSet::from(["ripgrep".to_string()]);
        let pkgs = parse_dnf5_repoquery_json(json, &installed);
        assert_eq!(pkgs.len(), 2);
        assert_eq!(pkgs[0].name, "ripgrep");
        assert!(pkgs[0].is_installed);
        assert_eq!(pkgs[0].repo, "fedora");
        assert!((pkgs[0].size_mb - 4.0).abs() < 0.01);
        assert_eq!(pkgs[1].version, "3.3.0-2.fc41");
        assert!(!pkgs[1].is_installed);

        let det = parse_dnf5_details_json(json).unwrap();
        assert_eq!(det.depends, vec!["libc.so.6"]);
        assert_eq!(det.opt_depends, vec!["git"]);
    }

    #[test]
    fn test_parse_dnf4_repoquery_and_rpm_qa() {
        let dnf4 = "ripgrep\t(none):14.1.0-1.fc41\tfedora\t2097152\tFast search tool\n";
        let inst = HashSet::new();
        let res = parse_dnf4_repoquery(dnf4, &inst);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].version, "14.1.0-1.fc41");
        assert_eq!(res[0].repo, "fedora");
        assert!((res[0].size_mb - 2.0).abs() < 0.01);

        let rpm_out = "bash\t(none):5.2.26-3.fc41\t1048576\tThe GNU Bourne Again shell\n";
        let installed = parse_rpm_qa(rpm_out);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].name, "bash");
        assert_eq!(installed[0].version, "5.2.26-3.fc41");
        assert!(installed[0].is_installed);
    }

    #[test]
    fn test_parse_dnf_check_update_and_autoremove() {
        let check_out = "Last metadata expiration check: 0:12:34 ago.\n\nripgrep.x86_64    14.1.1-1.fc41    updates\nvim-minimal.x86_64  2:9.1.700-1.fc41 updates\n";
        let mut cur = HashMap::new();
        cur.insert("ripgrep".into(), "14.1.0-1.fc41".into());
        let updates = parse_dnf_check_update(check_out, &cur);
        assert_eq!(updates.len(), 2);
        assert_eq!(
            updates[0],
            (
                "ripgrep".into(),
                "14.1.0-1.fc41".into(),
                "14.1.1-1.fc41".into()
            )
        );
        assert_eq!(updates[1].0, "vim-minimal");
        assert_eq!(updates[1].2, "2:9.1.700-1.fc41");

        let autoremove_out = "Dependencies resolved.\nRemoving:\n libunused   x86_64   1.2.3-1.fc41   @fedora   2.1 M\n\nTransaction Summary\nRemove  1 Package\n";
        assert_eq!(
            parse_dnf_autoremove_preview(autoremove_out),
            vec!["libunused"]
        );
    }

    #[test]
    fn test_parse_dnf_history_and_group() {
        let hist = "ID | Command line | Date and time | Action(s) | Altered\n----------------------------------------\n42 | dnf install ripgrep | 2026-10-01 12:00 | Install | 1\n41 | dnf upgrade -y | 2026-09-29 09:30 | Upgrade | 5\n";
        let entries = parse_dnf_history_list(hist, 10);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].action, "installed");
        assert_eq!(entries[0].package, "dnf install ripgrep");
        assert_eq!(entries[1].action, "upgraded");

        let grp = "Group: C Development Tools and Libraries\n Description: Tools\n Mandatory Packages:\n   gcc\n   make\n Default Packages:\n   gdb\n";
        let inst = HashSet::from(["gcc".to_string()]);
        let grp_pkgs = parse_dnf_group_info(grp, &inst);
        assert_eq!(grp_pkgs.len(), 3);
        assert!(grp_pkgs[0].is_installed);
        assert!(!grp_pkgs[1].is_installed);

        let gl = "ID  Name  Installed\nc-development  C Development  no\n\nAvailable Groups:\n   Container Management\n";
        let list = parse_dnf_group_list(gl);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].0, "c-development");
        assert_eq!(list[1].0, "Container Management");
    }

    #[test]
    fn test_merge_dnf_catalog() {
        let mut installed = HashMap::new();
        installed.insert(
            "bash".to_string(),
            PackageModel {
                name: "bash".to_string(),
                version: "5.2.26-1.fc41".to_string(),
                repo: "local".to_string(),
                is_installed: true,
                is_upgradable: false,
                size_mb: 8.0,
                desc: Some("The GNU Bourne Again shell".to_string()),
            },
        );
        let available = vec![
            PackageModel {
                name: "bash".to_string(),
                version: "5.2.26-2.fc41".to_string(),
                repo: "updates".to_string(),
                is_installed: false,
                is_upgradable: false,
                size_mb: 8.1,
                desc: Some("Updated shell".to_string()),
            },
            PackageModel {
                name: "ripgrep".to_string(),
                version: "14.1.0-1.fc41".to_string(),
                repo: "fedora".to_string(),
                is_installed: false,
                is_upgradable: false,
                size_mb: 2.0,
                desc: Some("Fast grep".to_string()),
            },
        ];
        let updates = vec![(
            "bash".into(),
            "5.2.26-1.fc41".into(),
            "5.2.26-2.fc41".into(),
        )];
        let merged = merge_dnf_catalog(available, installed, &updates);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "bash");
        assert!(merged[0].is_installed);
        assert!(merged[0].is_upgradable);
        assert_eq!(merged[0].repo, "updates");
        assert_eq!(merged[0].version, "5.2.26-1.fc41");
        assert_eq!(merged[1].name, "ripgrep");
        assert!(!merged[1].is_installed);
    }
}
