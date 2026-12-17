use crossterm::style::Stylize;
use std::cmp::Ordering;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Extracts (`package_name`, `version_string`) from standard Arch package filenames
/// e.g. "bash-5.2.026-1-x86_64.pkg.tar.zst" -> ("bash", "5.2.026-1")
pub(crate) fn parse_package_filename(filename: &str) -> Option<(&str, &str)> {
    let clean = filename
        .strip_suffix(".pkg.tar.zst")
        .or_else(|| filename.strip_suffix(".pkg.tar.xz"))
        .or_else(|| filename.strip_suffix(".pkg.tar.gz"))
        .or_else(|| filename.strip_suffix(".pkg.tar.bz2"))
        .or_else(|| filename.strip_suffix(".pkg.tar.lz4"))
        .or_else(|| filename.strip_suffix(".pkg.tar.lzo"))
        .or_else(|| filename.strip_suffix(".pkg.tar"))?;

    let parts: Vec<&str> = clean.split('-').collect();
    if parts.len() < 4 {
        return None;
    }

    // arch package naming convention: <name>-<version>-<release>-<arch>
    let name_parts_count = parts.len() - 3;
    let name_len = parts[..name_parts_count].join("-").len();
    let pkg_name = &clean[..name_len];

    let version_start = name_len + 1;
    let arch_start = clean.rfind('-')?;
    let version_str = &clean[version_start..arch_start];

    Some((pkg_name, version_str))
}

fn scan_cache_dir_into(dir: &Path, package: &str, entries_out: &mut Vec<(PathBuf, String)>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().to_string();
            if let Some((parsed_name, version)) = parse_package_filename(&file_name)
                && parsed_name == package
            {
                entries_out.push((path, version.to_string()));
            }
        }
    }
}

pub(crate) fn list_candidates_in_cache_dirs(
    pacman_caches: &[PathBuf],
    aur_cache: &Path,
    package: &str,
) -> Vec<(PathBuf, String)> {
    let mut candidate_entries: Vec<(PathBuf, String)> = Vec::new();
    for dir in pacman_caches {
        scan_cache_dir_into(dir, package, &mut candidate_entries);
    }

    if let Ok(entries) = std::fs::read_dir(aur_cache) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                scan_cache_dir_into(&path, package, &mut candidate_entries);
            }
        }
    }

    candidate_entries.sort_by(|a, b| {
        match crate::core::pacman::vercmp(a.1.as_str(), b.1.as_str()) {
            Ordering::Greater => Ordering::Less,
            Ordering::Less => Ordering::Greater,
            Ordering::Equal => Ordering::Equal,
        }
    });

    candidate_entries
}

#[cfg(test)]
pub(crate) fn list_candidates_in_dirs(
    pacman_cache: &Path,
    aur_cache: &Path,
    package: &str,
) -> Vec<(PathBuf, String)> {
    list_candidates_in_cache_dirs(&[pacman_cache.to_path_buf()], aur_cache, package)
}

/// Lists cached package archives for `package`, sorted newest-first.
pub fn list_candidates_with_paths(
    root: Option<&str>,
    config: Option<&str>,
    package: &str,
) -> Vec<(PathBuf, String)> {
    let pacman_caches = crate::core::pacman::resolve_cache_dirs(root, config);
    let aur_cache = crate::config::resolve_aur_cache_dir();
    list_candidates_in_cache_dirs(&pacman_caches, &aur_cache, package)
}

/// Finds a cached archive matching an exact package version.
pub fn find_cached_version_with_paths(
    root: Option<&str>,
    config: Option<&str>,
    package: &str,
    version: &str,
) -> Option<PathBuf> {
    list_candidates_with_paths(root, config, package)
        .into_iter()
        .find(|(_, ver)| ver == version)
        .map(|(path, _)| path)
}

pub(crate) fn prompt_downgrade_selection(
    package: &str,
    current_version: Option<&str>,
    candidate_entries: &[(PathBuf, String)],
) -> Option<PathBuf> {
    if let Some(cur_ver) = current_version {
        println!(
            "{} currently installed: {} v{}",
            "::".blue(),
            package.bold(),
            cur_ver.yellow()
        );
    }

    if candidate_entries.is_empty() {
        println!("{} no cached versions found for '{package}'.", "✗".red());
        return None;
    }

    let aur_root = crate::config::resolve_aur_cache_dir();
    println!("{}", "\navailable versions:".bold().white());
    for (i, (path, ver)) in candidate_entries.iter().enumerate() {
        let is_aur = path.starts_with(&aur_root);
        let tag = if is_aur { " (aur)" } else { "" };
        let status_tag = if let Some(cur_ver) = current_version {
            let cmp = crate::core::pacman::vercmp(ver.as_str(), cur_ver);
            match cmp {
                Ordering::Equal => " [current]".yellow().to_string(),
                Ordering::Less => " [downgrade]".cyan().to_string(),
                Ordering::Greater => " [upgrade]".green().to_string(),
            }
        } else {
            String::new()
        };
        println!(
            "  {}) {} v{}{}{}",
            (i + 1).to_string().cyan(),
            package.magenta().bold(),
            ver.clone().green(),
            status_tag,
            tag.dim()
        );
    }

    print!(
        "\n{} select a version [1-{}]: ",
        "❓".magenta().bold(),
        candidate_entries.len()
    );
    let _ = std::io::stdout().flush();
    let mut input = String::new();
    let _ = std::io::stdin().read_line(&mut input);

    if let Ok(idx) = input.trim().parse::<usize>()
        && idx > 0
        && idx <= candidate_entries.len()
    {
        return Some(candidate_entries[idx - 1].0.clone());
    }

    println!("{} invalid selection or aborted.", "✗".red());
    None
}

pub fn select_downgrade_target_with_paths(
    root: Option<&str>,
    config: Option<&str>,
    package: &str,
) -> Option<PathBuf> {
    println!(
        "{} searching caches for '{}'...",
        "::".blue(),
        package.bold()
    );

    #[cfg(feature = "pacman")]
    let current_version =
        if let Ok(alpm) = crate::core::alpm_init::init_alpm_with_opts(root, config) {
            alpm.localdb()
                .pkg(package)
                .map(|pkg| pkg.version().to_string())
                .ok()
        } else {
            None
        };
    #[cfg(not(feature = "pacman"))]
    let current_version = {
        let mut cmd = std::process::Command::new("pacman");
        if let Some(c) = config {
            cmd.args(["--config", c]);
        }
        if let Some(r) = root {
            cmd.args(["--root", r]);
        }
        cmd.args(["-Q", package])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .nth(1)
                    .map(|s| s.to_string())
            })
    };

    let candidate_entries = list_candidates_with_paths(root, config, package);
    prompt_downgrade_selection(package, current_version.as_deref(), &candidate_entries)
}

#[cfg(test)]
mod tests {
    use super::{list_candidates_in_dirs, parse_package_filename};
    use std::fs;

    #[test]
    fn test_parse_package_filename_extensions() {
        assert_eq!(
            parse_package_filename("bash-5.2.026-1-x86_64.pkg.tar.zst"),
            Some(("bash", "5.2.026-1"))
        );
        assert_eq!(
            parse_package_filename("foo-bar-1.2-3-any.pkg.tar.xz"),
            Some(("foo-bar", "1.2-3"))
        );
        assert_eq!(
            parse_package_filename("old-pkg-1.0-1-x86_64.pkg.tar.gz"),
            Some(("old-pkg", "1.0-1"))
        );
        assert_eq!(
            parse_package_filename("bzip-1.0-1-x86_64.pkg.tar.bz2"),
            Some(("bzip", "1.0-1"))
        );
        assert_eq!(
            parse_package_filename("lz4pkg-2.0-1-any.pkg.tar.lz4"),
            Some(("lz4pkg", "2.0-1"))
        );
        assert_eq!(
            parse_package_filename("lzopkg-3.0-1-any.pkg.tar.lzo"),
            Some(("lzopkg", "3.0-1"))
        );
        assert_eq!(
            parse_package_filename("plain-2.0-1-x86_64.pkg.tar"),
            Some(("plain", "2.0-1"))
        );
        assert_eq!(parse_package_filename("not-a-pkg.txt"), None);
    }

    #[test]
    fn test_list_candidates_scans_split_aur_pkgbase_and_skips_dirs() {
        let base = std::env::temp_dir().join(format!("haj_downgrade_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let pac = base.join("pac");
        let aur = base.join("aur");
        let split_dir = aur.join("splitbase");
        fs::create_dir_all(&pac).unwrap();
        fs::create_dir_all(&split_dir).unwrap();
        // Directory with package-like name should be ignored.
        fs::create_dir_all(pac.join("demo-1.0-1-any.pkg.tar.zst")).unwrap();
        fs::write(pac.join("demo-1.1-1-any.pkg.tar.zst"), "").unwrap();
        fs::write(split_dir.join("demo-1.2-1-any.pkg.tar.bz2"), "").unwrap();

        let found = list_candidates_in_dirs(&pac, &aur, "demo");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].1, "1.2-1");
        assert_eq!(found[1].1, "1.1-1");
        let _ = fs::remove_dir_all(&base);
    }
}
