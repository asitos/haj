use crate::backend::traits::{
    ConflictInfo, HistoryEntry, InstallSummary, LogEntry, PackageDetails, TransactionAction,
};
use crate::core::package::PackageModel;
use std::collections::{HashMap, HashSet};

pub(crate) fn strip_rpm_arch(name_arch: &str) -> String {
    let trimmed = name_arch.trim();
    if let Some((name, arch)) = trimmed.rsplit_once('.')
        && matches!(
            arch,
            "x86_64"
                | "aarch64"
                | "noarch"
                | "i686"
                | "i586"
                | "i486"
                | "i386"
                | "armv7hl"
                | "ppc64le"
                | "ppc64"
                | "s390x"
                | "s390"
                | "riscv64"
                | "loongarch64"
                | "src"
        )
    {
        return name.to_string();
    }
    trimmed.to_string()
}

pub(crate) fn normalize_evr(evr: &str) -> String {
    let trimmed = evr.trim();
    trimmed
        .strip_prefix("(none):")
        .or_else(|| trimmed.strip_prefix("0:"))
        .unwrap_or(trimmed)
        .to_string()
}

pub fn detect_dnf_flavor(has_dnf5_bin: bool, version_stdout: &str) -> (&'static str, bool) {
    if has_dnf5_bin || version_stdout.to_ascii_lowercase().contains("dnf5") {
        ("dnf5", true)
    } else {
        ("dnf", false)
    }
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
                "Repository" | "From repo" | "From repository" => {
                    if repo.is_empty() && !val.is_empty() && val != "<unknown>" {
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
        provides: Vec::new(),
        conflicts: Vec::new(),
        replaces: Vec::new(),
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
    let mut in_conflicts_skip = false;
    let mut in_summary = false;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Installing:") || trimmed.starts_with("Installing dependencies:") {
            section = Some(TransactionAction::Install);
            in_conflicts_skip = false;
            in_summary = false;
            continue;
        } else if trimmed.starts_with("Upgrading:") {
            section = Some(TransactionAction::Upgrade);
            in_conflicts_skip = false;
            in_summary = false;
            continue;
        } else if trimmed.starts_with("Downgrading:") {
            section = Some(TransactionAction::Downgrade);
            in_conflicts_skip = false;
            in_summary = false;
            continue;
        } else if trimmed.starts_with("Removing:")
            || trimmed.starts_with("Removing dependent packages:")
            || trimmed.starts_with("Removing unused dependencies:")
        {
            section = Some(TransactionAction::Remove);
            in_conflicts_skip = false;
            in_summary = false;
            continue;
        } else if trimmed.starts_with("Skipping packages with conflicts:") {
            section = None;
            in_conflicts_skip = true;
            continue;
        } else if trimmed.starts_with("Transaction Summary") {
            section = None;
            in_conflicts_skip = false;
            in_summary = true;
            continue;
        } else if trimmed.starts_with("====") || trimmed.is_empty() {
            in_conflicts_skip = false;
            continue;
        } else if in_summary {
            continue;
        }

        if in_conflicts_skip {
            if let Some(raw_pkg) = trimmed.split_whitespace().next() {
                let name = strip_rpm_arch(raw_pkg);
                conflicts.push(ConflictInfo {
                    incoming_pkg: name.clone(),
                    installed_pkg: name,
                    constraint: Some("skipped due to conflict".to_string()),
                });
            }
            continue;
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

fn is_iso_date_token(tok: &str) -> bool {
    let bytes = tok.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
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
        // DNF4 uses pipe-separated columns; DNF5 whitespace/column separated.
        let (ts, cmd) = if trimmed.contains('|') {
            let cols: Vec<&str> = trimmed.split('|').map(str::trim).collect();
            if cols.len() >= 4 {
                (cols[2].to_string(), cols[1].to_string())
            } else {
                continue;
            }
        } else {
            let cols: Vec<&str> = trimmed.split_whitespace().collect();
            if cols.len() >= 4 && cols[0].chars().all(|c| c.is_ascii_digit()) {
                if let Some(date_idx) = cols.iter().position(|t| is_iso_date_token(t)) {
                    let ts = if date_idx + 1 < cols.len() {
                        format!("{} {}", cols[date_idx], cols[date_idx + 1])
                    } else {
                        cols[date_idx].to_string()
                    };
                    let cmd = cols[1..date_idx].join(" ");
                    (ts, cmd)
                } else {
                    continue;
                }
            } else {
                continue;
            }
        };

        let lower = cmd.to_ascii_lowercase();
        let action = if lower.contains("uninstall")
            || lower.contains("autoremove")
            || lower.contains("remove")
            || lower.contains("erase")
        {
            "removed"
        } else if lower.contains("downgrade") {
            "downgraded"
        } else if lower.contains("upgrade") || lower.contains("update") {
            "upgraded"
        } else if lower.contains("install") {
            "installed"
        } else {
            "transaction"
        };

        entries.push(HistoryEntry {
            timestamp: ts,
            action: action.to_string(),
            package: cmd,
            version: String::new(),
            prev_version: None,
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
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("mandatory packages:")
            || lower.starts_with("default packages:")
            || lower.starts_with("optional packages:")
            || lower.starts_with("conditional packages:")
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
            || trimmed.starts_with("Repositories loaded")
            || trimmed.starts_with("Last metadata")
            || trimmed.starts_with("---")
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
    fn test_parse_dnf5_info_details_and_repoquery_qf() {
        let info = "\
Installed packages
Name            : bash
Epoch           : 0
Version         : 5.2.32
Release         : 1.fc41
Architecture    : x86_64
Installed size  : 8.1 MiB
From repository : <unknown>
Summary         : The GNU Bourne Again shell
";
        let det = parse_dnf_info_details(info, "bash").unwrap();
        assert_eq!(det.package.name, "bash");
        assert_eq!(det.package.version, "5.2.32-1.fc41");
        assert_eq!(det.package.repo, "dnf");
        assert!((det.package.size_mb - 8.1).abs() < 0.01);

        let info_repo = "\
Available packages
Name            : ripgrep
Version         : 14.1.0
Release         : 1.fc41
Size            : 4.0 MiB
From repository : fedora
Summary         : Line oriented search tool
";
        let det_repo = parse_dnf_info_details(info_repo, "ripgrep").unwrap();
        assert_eq!(det_repo.package.repo, "fedora");

        let qf_out = "ripgrep\t14.1.0-1.fc41\tfedora\t4194304\tLine oriented search tool\n";
        let installed = HashSet::from(["ripgrep".to_string()]);
        let pkgs = parse_dnf4_repoquery(qf_out, &installed);
        assert_eq!(pkgs.len(), 1);
        assert!(pkgs[0].is_installed);
        assert_eq!(pkgs[0].repo, "fedora");
        assert!((pkgs[0].size_mb - 4.0).abs() < 0.01);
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

    #[test]
    fn test_dnf5_parser_edge_cases() {
        assert_eq!(normalize_evr("0:5.2.32-1.fc41"), "5.2.32-1.fc41");
        assert_eq!(normalize_evr("2:9.1-1.fc41"), "2:9.1-1.fc41");
        assert_eq!(strip_rpm_arch("ripgrep.riscv64"), "ripgrep");

        let preview = "\
Package Arch Version Repository Size
Skipping packages with conflicts:
  conflicting-pkg.x86_64 1.0-1 fedora 10 kB
Downgrading:
  oldpkg x86_64 1.0-1 fedora 50 kB

Transaction Summary:
  Downgrade 1 Package
";
        let (summaries, conflicts) = parse_dnf_transaction_preview(preview);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].installed_pkg, "conflicting-pkg");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].action, TransactionAction::Downgrade);

        let dnf5_hist = "\
ID Command line                 Date and time       Action(s) Altered
12 dnf remove htop              2026-10-02 09:15:00 Remove          1
11 dnf uninstall vim            2026-10-01 18:00:00 Remove          1
";
        let hist = parse_dnf_history_list(dnf5_hist, 10);
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].timestamp, "2026-10-02 09:15:00");
        assert_eq!(hist[0].package, "dnf remove htop");
        assert_eq!(hist[0].action, "removed");
        assert_eq!(hist[1].action, "removed");

        let grp5 = "Mandatory packages:\n  gcc\nDefault packages:\n  make\n";
        assert_eq!(parse_dnf_group_info(grp5, &HashSet::new()).len(), 2);
    }
}
