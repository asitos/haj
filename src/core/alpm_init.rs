use alpm::{Alpm, SigLevel, Usage};
use anyhow::{Context, Result};
use pacmanconf::Config;

pub fn parse_siglevel(tokens: &[String], base: SigLevel) -> SigLevel {
    let mut level = base;
    for tok in tokens {
        match tok.as_str() {
            "Never" => {
                level.remove(
                    SigLevel::PACKAGE
                        | SigLevel::PACKAGE_OPTIONAL
                        | SigLevel::DATABASE
                        | SigLevel::DATABASE_OPTIONAL,
                );
            }
            "Optional" => {
                level |= SigLevel::PACKAGE
                    | SigLevel::PACKAGE_OPTIONAL
                    | SigLevel::DATABASE
                    | SigLevel::DATABASE_OPTIONAL;
            }
            "Required" => {
                level.remove(SigLevel::PACKAGE_OPTIONAL | SigLevel::DATABASE_OPTIONAL);
                level |= SigLevel::PACKAGE | SigLevel::DATABASE;
            }
            "TrustedOnly" => {
                level.remove(
                    SigLevel::PACKAGE_MARGINAL_OK
                        | SigLevel::PACKAGE_UNKNOWN_OK
                        | SigLevel::DATABASE_MARGINAL_OK
                        | SigLevel::DATABASE_UNKNOWN_OK,
                );
            }
            "TrustAll" => {
                level |= SigLevel::PACKAGE_MARGINAL_OK
                    | SigLevel::PACKAGE_UNKNOWN_OK
                    | SigLevel::DATABASE_MARGINAL_OK
                    | SigLevel::DATABASE_UNKNOWN_OK;
            }
            "PackageNever" => level.remove(SigLevel::PACKAGE | SigLevel::PACKAGE_OPTIONAL),
            "PackageOptional" => level |= SigLevel::PACKAGE | SigLevel::PACKAGE_OPTIONAL,
            "PackageRequired" => {
                level.remove(SigLevel::PACKAGE_OPTIONAL);
                level |= SigLevel::PACKAGE;
            }
            "PackageTrustedOnly" => {
                level.remove(SigLevel::PACKAGE_MARGINAL_OK | SigLevel::PACKAGE_UNKNOWN_OK);
            }
            "PackageTrustAll" => {
                level |= SigLevel::PACKAGE_MARGINAL_OK | SigLevel::PACKAGE_UNKNOWN_OK;
            }
            "DatabaseNever" => level.remove(SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL),
            "DatabaseOptional" => level |= SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL,
            "DatabaseRequired" => {
                level.remove(SigLevel::DATABASE_OPTIONAL);
                level |= SigLevel::DATABASE;
            }
            "DatabaseTrustedOnly" => {
                level.remove(SigLevel::DATABASE_MARGINAL_OK | SigLevel::DATABASE_UNKNOWN_OK);
            }
            "DatabaseTrustAll" => {
                level |= SigLevel::DATABASE_MARGINAL_OK | SigLevel::DATABASE_UNKNOWN_OK;
            }
            _ => {}
        }
    }
    level
}

pub fn parse_usage(tokens: &[String]) -> Usage {
    let mut usage = Usage::NONE;
    for tok in tokens {
        match tok.as_str() {
            "All" => usage |= Usage::ALL,
            "Sync" => usage |= Usage::SYNC,
            "Search" => usage |= Usage::SEARCH,
            "Install" => usage |= Usage::INSTALL,
            "Upgrade" => usage |= Usage::UPGRADE,
            _ => {}
        }
    }
    if usage.is_empty() { Usage::ALL } else { usage }
}

pub fn load_pacman_config(root: Option<&str>, config_path: Option<&str>) -> Result<Config> {
    let config = if root.is_some() || config_path.is_some() {
        let mut opts = Config::options();
        if let Some(r) = root {
            opts.root_dir(r);
        }
        if let Some(c) = config_path {
            opts.pacman_conf(c);
        }
        opts.read()
    } else {
        Config::new()
    }
    .map_err(|e| anyhow::anyhow!("failed to parse pacman.conf: {e}"))?;

    Ok(config)
}

pub fn configure_alpm(handle: &mut Alpm, conf: &Config, register_servers: bool) -> Result<()> {
    if !conf.gpg_dir.is_empty() {
        handle
            .set_gpgdir(conf.gpg_dir.as_str())
            .map_err(|e| anyhow::anyhow!("failed to set gpgdir: {e}"))?;
    }
    if !conf.architecture.is_empty() {
        handle
            .set_architectures(conf.architecture.iter().map(String::as_str))
            .map_err(|e| anyhow::anyhow!("failed to set architectures: {e}"))?;
    }
    if conf.parallel_downloads > 0 {
        handle.set_parallel_downloads(conf.parallel_downloads as u32);
    }
    if conf.disable_download_timeout {
        handle.set_disable_dl_timeout(true);
    }

    let builtin_sig = SigLevel::PACKAGE | SigLevel::DATABASE;
    let default_sig = if conf.sig_level.is_empty() {
        builtin_sig
    } else {
        parse_siglevel(&conf.sig_level, builtin_sig)
    };
    handle
        .set_default_siglevel(default_sig)
        .map_err(|e| anyhow::anyhow!("failed to set default siglevel: {e}"))?;
    if !conf.remote_file_sig_level.is_empty() {
        let _ = handle
            .set_remote_file_siglevel(parse_siglevel(&conf.remote_file_sig_level, default_sig));
    }

    handle
        .set_ignorepkgs(conf.ignore_pkg.iter().map(String::as_str))
        .map_err(|e| anyhow::anyhow!("failed to set ignorepkg: {e}"))?;
    handle
        .set_ignoregroups(conf.ignore_group.iter().map(String::as_str))
        .map_err(|e| anyhow::anyhow!("failed to set ignoregroup: {e}"))?;

    for repo in &conf.repos {
        let sig = if repo.sig_level.is_empty() {
            SigLevel::USE_DEFAULT
        } else {
            parse_siglevel(&repo.sig_level, default_sig)
        };
        let db = handle
            .register_syncdb_mut(repo.name.as_str(), sig)
            .map_err(|e| anyhow::anyhow!("failed to register repo '{}': {e}", repo.name))?;
        db.set_usage(parse_usage(&repo.usage))
            .map_err(|e| anyhow::anyhow!("failed to set usage for '{}': {e}", repo.name))?;
        if register_servers {
            db.set_servers(repo.servers.iter().map(String::as_str))
                .map_err(|e| anyhow::anyhow!("failed to set servers for '{}': {e}", repo.name))?;
        }
    }

    Ok(())
}

pub fn init_alpm_with_opts(root: Option<&str>, config_path: Option<&str>) -> Result<Alpm> {
    let config = load_pacman_config(root, config_path)?;

    let mut handle =
        Alpm::new(config.root_dir.as_str(), config.db_path.as_str()).with_context(|| {
            format!(
                "failed to initialize alpm at root: {} and db: {}",
                config.root_dir, config.db_path
            )
        })?;

    configure_alpm(&mut handle, &config, false)?;
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_siglevel_and_usage() {
        let base = SigLevel::PACKAGE | SigLevel::DATABASE;
        assert_eq!(
            parse_siglevel(
                &[
                    "PackageRequired".into(),
                    "PackageTrustedOnly".into(),
                    "DatabaseOptional".into(),
                    "DatabaseTrustedOnly".into(),
                ],
                SigLevel::NONE,
            ),
            SigLevel::PACKAGE | SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL
        );

        // Later tokens override earlier Never.
        assert_eq!(
            parse_siglevel(&["Never".into(), "DatabaseOptional".into()], base),
            SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL
        );

        assert_eq!(
            parse_siglevel(&["Optional".into(), "TrustAll".into()], base),
            SigLevel::PACKAGE
                | SigLevel::PACKAGE_OPTIONAL
                | SigLevel::PACKAGE_MARGINAL_OK
                | SigLevel::PACKAGE_UNKNOWN_OK
                | SigLevel::DATABASE
                | SigLevel::DATABASE_OPTIONAL
                | SigLevel::DATABASE_MARGINAL_OK
                | SigLevel::DATABASE_UNKNOWN_OK
        );

        assert_eq!(parse_usage(&[]), Usage::ALL);
        assert_eq!(
            parse_usage(&["Sync".into(), "Search".into()]),
            Usage::SYNC | Usage::SEARCH
        );
    }
}
