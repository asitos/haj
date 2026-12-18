pub mod backend;
mod cli;
pub mod commands;
mod config;
mod core;
mod tui;
mod ui;

use cli::{Cli, Commands};
use crossterm::style::Stylize;
use std::io::Write;

fn safe_println(line: &str) -> bool {
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{line}") {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => false,
        Err(_) => false,
    }
}

fn banner_prefix() -> String {
    format!(
        "\n{}\n",
        include_str!("../resources/title.txt")
            .trim_end()
            .cyan()
            .bold()
    )
}

fn should_page_output(
    line_count: usize,
    terminal_height: u16,
    is_tty: bool,
    term_ok: bool,
) -> bool {
    is_tty
        && term_ok
        && terminal_height > 2
        && line_count > (terminal_height as usize).saturating_sub(2)
}

fn print_or_page(content: &str) {
    use std::io::IsTerminal;
    let is_tty = std::io::stdout().is_terminal();
    let term_ok = !matches!(
        std::env::var("TERM").as_deref(),
        Ok("") | Ok("dumb") | Err(_)
    );
    let (_, height) = crossterm::terminal::size().unwrap_or((80, 24));
    if should_page_output(content.lines().count(), height, is_tty, term_ok)
        && let Ok(mut child) = std::process::Command::new("less")
            .args(["-R", "-F", "-X"])
            .stdin(std::process::Stdio::piped())
            .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = write!(stdin, "{content}");
        }
        let _ = child.wait();
        return;
    }
    let _ = write!(std::io::stdout(), "{content}");
    let _ = std::io::stdout().flush();
}

fn styled_repo(
    pkg: &crate::core::package::PackageModel,
) -> crossterm::style::StyledContent<String> {
    if pkg.is_external() {
        pkg.repo.clone().magenta()
    } else {
        pkg.repo.clone().blue()
    }
}

fn styled_name(
    pkg: &crate::core::package::PackageModel,
) -> crossterm::style::StyledContent<String> {
    if pkg.is_external() {
        pkg.name.clone().magenta()
    } else {
        pkg.name.clone().cyan()
    }
}

fn format_upgrade_row(name: &str, old: &str, new: &str, external: bool) -> String {
    let styled = if external {
        name.to_string().magenta().bold()
    } else {
        name.to_string().cyan().bold()
    };
    format!(
        "  {:<30} {} -> {}",
        styled,
        old.to_string().red(),
        new.to_string().green()
    )
}

fn print_search_entry(
    pkg: &crate::core::package::PackageModel,
    exact_query: &str,
    idx: Option<usize>,
) -> String {
    let repo_colored = styled_repo(pkg);
    let status = if pkg.is_installed {
        format!("{} {}", repo_colored, "[installed]".cyan().bold())
    } else {
        repo_colored.to_string()
    };
    let name_colored = if pkg.name == exact_query {
        pkg.name.clone().magenta().bold()
    } else {
        pkg.name.clone().white().bold()
    };
    let ver_colored = pkg.version.clone().dim();
    let desc = pkg.desc.as_deref().unwrap_or("no description provided.");

    if let Some(i) = idx {
        let idx_colored = (i + 1).to_string().cyan();
        format!(
            "{:>3} {} {} {}\n       {}\n\n",
            idx_colored,
            name_colored,
            ver_colored,
            status,
            desc.dim()
        )
    } else {
        format!(
            "{} {} {}\n    {}\n",
            name_colored,
            ver_colored,
            status,
            desc.dim()
        )
    }
}

fn filter_ignored_updates(
    updates: Vec<(String, String, String)>,
    ignore: &[String],
) -> Vec<(String, String, String)> {
    if ignore.is_empty() {
        return updates;
    }
    updates
        .into_iter()
        .filter(|(name, _, _)| !ignore.iter().any(|ig| ig == name))
        .collect()
}

fn tx_options_from_cli(cli: &Cli, noconfirm: bool) -> crate::backend::TxOptions {
    crate::backend::TxOptions {
        noconfirm,
        needed: cli.needed,
        ignore: cli.ignore.clone(),
        root: cli.root.clone(),
        config: cli.config.clone(),
        ..Default::default()
    }
}

fn confirm_pkg_sweep(
    header: &str,
    empty_msg: &str,
    prompt_msg: &str,
    pkgs: &[core::package::PackageModel],
    cli: &Cli,
) -> bool {
    if pkgs.is_empty() {
        println!("{} {empty_msg}", "✓".green());
        return false;
    }
    println!("{}", header.bold().white());
    let mut total_mb = 0.0;
    for pkg in pkgs {
        println!(
            "  {:<25} {} ({:.2} mb)",
            pkg.name.clone().magenta(),
            pkg.version.clone().dim(),
            pkg.size_mb
        );
        total_mb += pkg.size_mb;
    }
    println!("\n{:<15} {:.2} mb\n", "total size:", total_mb);

    if !cli.dry_run && !cli.noconfirm && !core::ui::prompt_confirm(prompt_msg) {
        println!("{} aborted.", "✗".red());
        return false;
    }
    true
}

async fn run_orphan_sweep(
    backend_ref: &dyn crate::backend::traits::PackageManager,
    cli: &Cli,
    purge: bool,
) {
    match backend_ref.list_orphans().await {
        Ok(orphans) => {
            if !confirm_pkg_sweep(
                "orphans found:",
                "no orphaned packages found. system is clean!",
                "remove all orphaned packages? [Y/n]",
                &orphans,
                cli,
            ) {
                return;
            }
            let mut opts = tx_options_from_cli(cli, true);
            opts.purge = purge;
            match backend_ref.build_clean_orphans_with_opts(&opts) {
                Ok(plan) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "cleaning orphans...",
                        "orphans cleaned.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Err(e) => {
                    println!("{} {}", "::".blue(), e);
                    std::process::exit(1);
                }
            }
        }
        Err(e) => {
            eprintln!("{} {}", "✗".red(), e);
            std::process::exit(1);
        }
    }
}

async fn run_foreign_sweep(
    backend_ref: &dyn crate::backend::traits::PackageManager,
    cli: &Cli,
    purge: bool,
) {
    match backend_ref
        .list_installed_filtered(false, false, true)
        .await
    {
        Ok(foreign) => {
            if !confirm_pkg_sweep(
                "foreign/local packages found:",
                "no foreign packages found.",
                "remove all listed foreign packages? [Y/n]",
                &foreign,
                cli,
            ) {
                return;
            }
            let names: Vec<String> = foreign.into_iter().map(|p| p.name).collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let mut opts = tx_options_from_cli(cli, true);
            opts.purge = purge;
            match backend_ref.build_remove_with_opts(&refs, &opts) {
                Ok(plan) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "removing foreign packages...",
                        "foreign packages removed.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Err(e) => {
                    println!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }
        Err(e) => {
            eprintln!("{} {}", "✗".red(), e);
            std::process::exit(1);
        }
    }
}

fn apply_config_defaults(
    cli: &mut cli::Cli,
    config: &config::HajConfig,
) -> Result<(), &'static str> {
    match cli.from {
        Some(cli::SourceScope::Aur) => cli.aur = true,
        Some(cli::SourceScope::Repo | cli::SourceScope::Repos) => cli.repo = true,
        None => {}
    }
    if cli.aur && cli.repo {
        return Err("cannot specify both --aur and --repo");
    }
    if !cli.aur && !cli.repo {
        if config.general.aur_only && config.general.repo_only {
            return Err("invalid config: both aur_only and repo_only are enabled in haj.toml");
        }
        cli.aur = config.general.aur_only;
        cli.repo = config.general.repo_only;
    }
    cli.verbose = cli.verbose || config.general.verbose;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let mut quick_shutdown = false;
    let res = rt.block_on(async_main(&mut quick_shutdown));
    if quick_shutdown {
        // Do not block TUI exit waiting on background read-only refresh queries (e.g. pacman -Qi).
        rt.shutdown_timeout(std::time::Duration::from_millis(50));
    } else {
        drop(rt);
    }
    res
}

async fn async_main(quick_shutdown: &mut bool) -> anyhow::Result<()> {
    tokio::spawn(async move {
        if let Ok(()) = tokio::signal::ctrl_c().await {
            tui::restore_terminal();
            ui::restore_cursor();
            println!(
                "\n\n{} received SIGINT (Ctrl+C). exiting...",
                "✗".red().bold()
            );
            std::process::exit(130);
        }
    });

    let raw_args: Vec<String> = std::env::args_os()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    if crate::cli::is_short_help_request(&raw_args) {
        println!("{}{}", banner_prefix(), crate::cli::short_help_text());
        std::process::exit(0);
    }

    let cli = crate::cli::parse_cli().unwrap_or_else(|e| {
        if e.kind() == clap::error::ErrorKind::DisplayHelp {
            print_or_page(&format!("{}{}", banner_prefix(), e.render().ansi()));
            std::process::exit(0);
        }
        if e.kind() == clap::error::ErrorKind::DisplayVersion {
            print!("{}", banner_prefix());
        }
        e.exit();
    });
    let mut cli = cli;
    let config = config::init_config(!cli.dry_run);
    if let Err(msg) = apply_config_defaults(&mut cli, config) {
        eprintln!("{} {msg}", "error:".red().bold());
        std::process::exit(1);
    }

    let active_command = cli.command.clone().unwrap_or_else(|| {
        println!("{}{}", banner_prefix(), crate::cli::short_help_text());
        std::process::exit(0);
    });

    let backend =
        match crate::backend::detect_backend_with_opts(cli.root.clone(), cli.config.clone()) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{} {}", "error:".red().bold(), e);
                std::process::exit(1);
            }
        };

    if matches!(active_command, Commands::Tui) {
        *quick_shutdown = true;
        tui::run(std::sync::Arc::from(backend)).await?;
        return Ok(());
    }

    if let Commands::Completions { shell } = active_command {
        match shell {
            cli::CompletionShell::Bash => print!("{}", include_str!("completions/bash.sh")),
            cli::CompletionShell::Zsh => print!("{}", include_str!("completions/zsh.sh")),
            cli::CompletionShell::Fish => print!("{}", include_str!("completions/fish.sh")),
        }
        return Ok(());
    }

    let backend_ref = backend.as_ref();

    let pre_installed = if is_mutating_command(&active_command, cli.dry_run) {
        backend_ref.list_installed().await.ok()
    } else {
        None
    };

    if !cli.json {
        match active_command {
            Commands::Install { .. }
            | Commands::Interactive(_)
            | Commands::Search {
                installed: false, ..
            }
            | Commands::Group { .. } => {
                backend_ref
                    .pre_query_check(cli.root.as_deref(), cli.dry_run, cli.noconfirm, cli.verbose)
                    .await;
            }
            _ => {}
        }
    }

    match active_command {
        Commands::Tui | Commands::Completions { .. } => unreachable!(),

        Commands::Update { force } => {
            let mut opts = tx_options_from_cli(&cli, true);
            opts.force_sync = force;
            match backend_ref.build_update_with_opts(&opts) {
                Ok(plan) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "updating repositories...",
                        "repositories synced successfully.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Install {
            asdeps,
            reinstall,
            release,
            packages,
        } => {
            commands::process_installation_with_intent(
                packages,
                backend_ref,
                &cli,
                commands::InstallIntent {
                    sync_system: false,
                    as_deps: asdeps,
                    reinstall,
                    target_release: release,
                    ..Default::default()
                },
            )
            .await;
        }

        Commands::Interactive(queries) => {
            let query_str = queries.join(" ");
            println!(
                "{} searching for '{}'...\n",
                "::".blue(),
                query_str.clone().bold()
            );
            let results = match backend_ref
                .search_filtered(&query_str, cli.repo, cli.aur)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    return Ok(());
                }
            };

            if results.is_empty() {
                println!("no packages found.");
                return Ok(());
            }

            let mut output_str = String::new();
            for (i, pkg) in results.iter().enumerate() {
                output_str.push_str(&print_search_entry(pkg, &query_str, Some(i)));
            }

            print_or_page(&output_str);

            print!(
                "\n{} enter packages to install (e.g., 1 2 3) [leave blank to abort]: ",
                "?".magenta().bold()
            );
            let _ = std::io::stdout().flush();
            let mut input = String::new();
            let _ = std::io::stdin().read_line(&mut input);

            let selections: Vec<usize> = input
                .split_whitespace()
                .filter_map(|s| s.parse::<usize>().ok())
                .filter(|&n| n > 0 && n <= results.len())
                .collect();

            if selections.is_empty() {
                println!("{} aborted.", "✗".red());
                return Ok(());
            }

            let pkgs_to_install = selections
                .into_iter()
                .map(|idx| results[idx - 1].name.clone())
                .collect::<Vec<_>>();
            commands::process_installation(pkgs_to_install, backend_ref, &cli).await;
        }

        Commands::Remove { purge, packages } => {
            if !cli.noconfirm && !cli.dry_run {
                println!("{}", "targets to remove:".bold().white());
                for p in &packages {
                    println!("  {}", p.clone().magenta().bold());
                }
                println!();
                if !core::ui::prompt_confirm("proceed with removal? [Y/n]") {
                    println!("{} aborted.", "✗".red());
                    return Ok(());
                }
            }

            let pkgs: Vec<&str> = packages.iter().map(|s| s.as_str()).collect();
            let mut opts = tx_options_from_cli(&cli, true);
            opts.purge = purge;
            match backend_ref.build_remove_with_opts(&pkgs, &opts) {
                Ok(plan) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "removing packages...",
                        "packages removed successfully.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Upgrade {
            no_sync,
            full,
            force_sync,
            allow_downgrades,
            release,
            packages,
        } => {
            let mut upgrade_opts = tx_options_from_cli(&cli, true);
            upgrade_opts.full_upgrade = full;
            upgrade_opts.force_sync = force_sync;
            upgrade_opts.allow_downgrades = allow_downgrades;
            upgrade_opts.target_release = release.clone();
            let sync_repo = !no_sync && !cli.aur;
            let is_pacman = backend_ref.name() == "pacman";

            if !packages.is_empty() {
                if is_pacman && !cli.dry_run {
                    crate::core::ui::display_arch_news().await;
                }
                commands::process_installation_with_intent(
                    packages,
                    backend_ref,
                    &cli,
                    commands::InstallIntent {
                        sync_system: sync_repo,
                        force_sync,
                        allow_downgrades,
                        target_release: release,
                        ..Default::default()
                    },
                )
                .await;
                maybe_print_post_tx_diff(backend_ref, pre_installed).await;
                return Ok(());
            }

            if sync_repo
                && !is_pacman
                && let Ok(plan) = backend_ref.build_update_with_opts(&upgrade_opts)
            {
                crate::core::process::execute_or_exit(
                    &plan,
                    "syncing package databases...",
                    "databases synced.",
                    cli.dry_run,
                    cli.verbose,
                )
                .await;
            }

            let mut direct_native_upgrade =
                !cli.aur && is_pacman && (force_sync || allow_downgrades);
            let native_updates = if cli.aur || direct_native_upgrade {
                Vec::new()
            } else {
                let spinner = (sync_repo && is_pacman && !cli.dry_run)
                    .then(|| ui::spinner("syncing package databases..."));
                let raw = if sync_repo {
                    backend_ref.check_synced_native_updates().await
                } else {
                    backend_ref.check_native_updates().await
                };
                if let Some(pb) = spinner {
                    pb.finish_and_clear();
                }
                match raw {
                    Ok(updates) => {
                        let before_len = updates.len();
                        let filtered = filter_ignored_updates(updates, &cli.ignore);
                        if backend_ref.name() == "apt"
                            && filtered.len() < before_len
                            && !filtered.is_empty()
                        {
                            eprintln!(
                                "{} apt-get upgrade cannot skip --ignore packages per invocation; hold them first with 'sudo apt-mark hold {}'",
                                "✗".red(),
                                cli.ignore.join(" ")
                            );
                            std::process::exit(1);
                        }
                        filtered
                    }
                    Err(crate::backend::traits::BackendError::NotSupported(reason))
                        if sync_repo && is_pacman =>
                    {
                        eprintln!(
                            "{} {reason}; proceeding directly via 'pacman -Syu'",
                            "::".yellow()
                        );
                        direct_native_upgrade = true;
                        Vec::new()
                    }
                    Err(e) => {
                        let action = if sync_repo && is_pacman {
                            "sync package databases"
                        } else {
                            "check native updates"
                        };
                        eprintln!("{} failed to {action}: {e}", "✗".red());
                        std::process::exit(1);
                    }
                }
            };

            if is_pacman && !cli.dry_run {
                crate::core::ui::display_arch_news().await;
            }

            let aur_updates = if cli.repo || !backend_ref.capabilities().supports_external {
                Vec::new()
            } else {
                match backend_ref.check_external_updates().await {
                    Ok(updates) => filter_ignored_updates(updates, &cli.ignore),
                    Err(e) => {
                        eprintln!("{} failed to check external updates: {e}", "✗".red());
                        std::process::exit(1);
                    }
                }
            };

            if native_updates.is_empty() && aur_updates.is_empty() && !direct_native_upgrade {
                if cli.dry_run && !cli.aur {
                    match backend_ref
                        .build_upgrade_plans_with_opts(sync_repo && is_pacman, &upgrade_opts)
                    {
                        Ok(plans) if !plans.is_empty() => {
                            for plan in plans {
                                crate::core::process::execute_or_exit(
                                    &plan,
                                    "upgrading system...",
                                    "system upgraded successfully.",
                                    true,
                                    cli.verbose,
                                )
                                .await;
                            }
                        }
                        Ok(_) => {
                            println!("{} system is fully up to date!", "✓".green());
                        }
                        Err(e) => {
                            eprintln!("{} failed to build upgrade plan: {e}", "✗".red());
                            std::process::exit(1);
                        }
                    }
                } else {
                    println!("{} system is fully up to date!", "✓".green());
                }
                return Ok(());
            }

            if !native_updates.is_empty() || !aur_updates.is_empty() {
                println!("{}", "available upgrades:".bold().white());
                for (name, old, new) in &native_updates {
                    println!("{}", format_upgrade_row(name, old, new, false));
                }
                for (name, old, new) in &aur_updates {
                    println!("{}", format_upgrade_row(name, old, new, true));
                }
                println!(
                    "\n{:<15} {}",
                    "total:",
                    (native_updates.len() + aur_updates.len())
                        .to_string()
                        .cyan()
                );
            }

            let confirm_msg = if direct_native_upgrade && aur_updates.is_empty() {
                "proceed with system upgrade? [Y/n]"
            } else {
                "proceed with upgrade? [Y/n]"
            };
            if !cli.noconfirm && !cli.dry_run && !core::ui::prompt_confirm(confirm_msg) {
                println!("{} aborted.", "✗".red());
                return Ok(());
            }

            if !native_updates.is_empty() || direct_native_upgrade {
                match backend_ref
                    .build_upgrade_plans_with_opts(sync_repo && is_pacman, &upgrade_opts)
                {
                    Ok(plans) => {
                        for plan in plans {
                            crate::core::process::execute_or_exit(
                                &plan,
                                "upgrading system packages...",
                                "system upgraded successfully.",
                                cli.dry_run,
                                cli.verbose,
                            )
                            .await;
                        }
                    }
                    Err(e) => {
                        eprintln!("{} failed to build upgrade plan: {e}", "✗".red());
                        std::process::exit(1);
                    }
                }
            }

            let mut aur_failed = false;
            for (name, _, new_ver) in aur_updates {
                if cli.dry_run {
                    println!(
                        "{} would build and update aur package: {} ({})",
                        "[dry run]".bold().yellow(),
                        name.magenta(),
                        new_ver.green()
                    );
                    continue;
                }
                match backend_ref.build_external_package(&name, cli.verbose).await {
                    Ok(pkg_path) => {
                        match backend_ref.build_install_local_with_opts(&pkg_path, &upgrade_opts) {
                            Ok(plan) => {
                                if crate::core::process::execute_plan(
                                    &plan,
                                    &format!("updating {}...", name.clone().magenta().bold()),
                                    &format!(
                                        "{} updated ({}).",
                                        name.as_str().magenta().bold(),
                                        new_ver.dim()
                                    ),
                                    false,
                                    cli.verbose,
                                )
                                .await
                                .is_err()
                                {
                                    aur_failed = true;
                                } else {
                                    crate::core::aur::record_devel_installed(&name, &pkg_path)
                                        .await;
                                }
                            }
                            Err(e) => {
                                eprintln!("{} {}", "✗".red(), e);
                                aur_failed = true;
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("{} {}", "✗".red(), e);
                        aur_failed = true;
                    }
                }
            }
            if aur_failed {
                std::process::exit(1);
            }
        }

        Commands::History { limit } => match backend_ref.get_history(limit).await {
            Ok(logs) if cli.json => emit_json(&logs),
            Ok(logs) if logs.is_empty() => {
                println!("{} no transaction history found.", "::".blue());
            }
            Ok(logs) => {
                for log in logs {
                    let action = match log.action.as_str() {
                        "installed" | "install" => log.action.clone().green().bold(),
                        "removed" | "remove" => log.action.clone().red().bold(),
                        "upgraded" | "upgrade" => log.action.clone().yellow().bold(),
                        "downgraded" => log.action.clone().magenta().bold(),
                        _ => log.action.clone().cyan().bold(),
                    };
                    if !safe_println(&format!(
                        "[{}] {} {} {}",
                        log.timestamp.dim(),
                        action,
                        log.package.clone().bold(),
                        log.version.dim()
                    )) {
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Downgrade { package, version } => {
            let mut down_opts = tx_options_from_cli(&cli, true);
            down_opts.allow_downgrades = true;
            if let Some(v) = version {
                match backend_ref.build_downgrade_with_opts(&package, &v, &down_opts) {
                    Ok(plan) => {
                        crate::core::process::execute_or_exit(
                            &plan,
                            &format!("downgrading {} to {}...", package, v),
                            "package downgraded successfully.",
                            cli.dry_run,
                            cli.verbose,
                        )
                        .await;
                    }
                    Err(e) => {
                        println!("{} {}", "✗".red(), e);
                        std::process::exit(1);
                    }
                }
            } else {
                let candidates = backend_ref.list_downgrade_candidates(&package);
                if !candidates.is_empty() {
                    if cli.dry_run {
                        println!(
                            "{} cached versions available for {}:",
                            "::".blue(),
                            package.clone().magenta().bold()
                        );
                        for (_, ver) in &candidates {
                            println!("  - {}", ver.clone().green());
                        }
                        match backend_ref
                            .build_install_local_with_opts(&candidates[0].0, &down_opts)
                        {
                            Ok(plan) => {
                                crate::core::process::execute_or_exit(
                                    &plan,
                                    "downgrading...",
                                    "package downgraded successfully.",
                                    true,
                                    cli.verbose,
                                )
                                .await;
                            }
                            Err(e) => {
                                println!("{} {}", "✗".red(), e);
                                std::process::exit(1);
                            }
                        }
                    } else if let Some(path) = backend_ref.select_downgrade_target(&package) {
                        match backend_ref.build_install_local_with_opts(&path, &down_opts) {
                            Ok(plan) => {
                                crate::core::process::execute_or_exit(
                                    &plan,
                                    "downgrading package...",
                                    "package downgraded successfully.",
                                    cli.dry_run,
                                    cli.verbose,
                                )
                                .await;
                            }
                            Err(e) => {
                                println!("{} {}", "✗".red(), e);
                                std::process::exit(1);
                            }
                        }
                    }
                    maybe_print_post_tx_diff(backend_ref, pre_installed).await;
                    return Ok(());
                }

                if backend_ref.capabilities().supports_interactive_downgrade {
                    match backend_ref.build_interactive_downgrade(&package) {
                        Ok(plan) => {
                            crate::core::process::execute_or_exit(
                                &plan,
                                "downgrading...",
                                "package downgraded successfully.",
                                cli.dry_run,
                                cli.verbose,
                            )
                            .await;
                        }
                        Err(e) => {
                            println!("{} {}", "✗".red(), e);
                            std::process::exit(1);
                        }
                    }
                } else {
                    println!(
                        "this backend requires a specific version for downgrade. use: haj downgrade <pkg> [version]"
                    );
                    std::process::exit(1);
                }
            }
        }

        Commands::Clean {
            target,
            keep,
            purge,
        } => {
            if matches!(target.as_deref(), Some("orphans" | "orphan")) {
                run_orphan_sweep(backend_ref, &cli, purge).await;
                maybe_print_post_tx_diff(backend_ref, pre_installed).await;
                return Ok(());
            }
            if matches!(target.as_deref(), Some("foreign" | "extra" | "extras")) {
                run_foreign_sweep(backend_ref, &cli, purge).await;
                maybe_print_post_tx_diff(backend_ref, pre_installed).await;
                return Ok(());
            }
            if let Some(ref t) = target
                && t != "cache"
            {
                println!(
                    "{} unknown clean target '{}'; expected 'cache', 'orphans', or 'foreign'.",
                    "✗".red(),
                    t
                );
                std::process::exit(1);
            }

            let clean_opts = tx_options_from_cli(&cli, true);
            match backend_ref.build_clean_keep_with_opts(keep, &clean_opts) {
                Ok(plan) => {
                    if backend_ref.name() == "pacman"
                        && plan.executable == "pacman"
                        && keep != 0
                        && keep != 1
                    {
                        println!(
                            "{} 'paccache' (pacman-contrib) not found; falling back to 'pacman -Sc' (exact -k {keep} retention requires paccache).",
                            "::".yellow()
                        );
                    } else if backend_ref.name() == "apt" && keep > 0 {
                        println!(
                            "{} apt uses 'apt-get autoclean' (exact -k {keep} version retention unsupported; removes obsolete archives, use -k 0 to wipe all).",
                            "::".yellow()
                        );
                    }
                    let clean_msg = if backend_ref.name() == "apt" && keep > 0 {
                        "cleaning obsolete apt package cache...".to_string()
                    } else {
                        format!("scrubbing package cache (keeping {keep})...")
                    };
                    crate::core::process::execute_or_exit(
                        &plan,
                        &clean_msg,
                        "cache scrubbed successfully.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;

                    for ext_plan in backend_ref.build_clean_external_cache(keep) {
                        crate::core::process::execute_or_exit(
                            &ext_plan,
                            "scrubbing aur package cache...",
                            "aur package cache scrubbed.",
                            cli.dry_run,
                            cli.verbose,
                        )
                        .await;
                    }
                }
                Err(e) => {
                    println!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Search { installed, query } => {
            let search_res = if installed {
                let q = query.to_lowercase();
                backend_ref.list_installed().await.map(|pkgs| {
                    pkgs.into_iter()
                        .filter(|p| {
                            p.name.to_lowercase().contains(&q)
                                || p.desc
                                    .as_deref()
                                    .is_some_and(|d| d.to_lowercase().contains(&q))
                        })
                        .collect::<Vec<_>>()
                })
            } else {
                backend_ref.search_filtered(&query, cli.repo, cli.aur).await
            };
            match search_res {
                Ok(results) if cli.json => emit_json(&results),
                Ok(results) if results.is_empty() => {
                    println!(
                        "{} no packages found matching '{}'.",
                        "✗".red(),
                        query.bold()
                    );
                }
                Ok(results) => {
                    for pkg in results {
                        let line = print_search_entry(&pkg, &query, None);
                        if !safe_println(line.trim_end_matches('\n')) {
                            break;
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Show { package } => match backend_ref.details(&package).await {
            Ok(Some(d)) if cli.json => emit_json(&d),
            Ok(Some(d)) => {
                let pkg = &d.package;
                let installed_tag = if pkg.is_installed {
                    format!(" {}", "[installed]".cyan().bold())
                } else {
                    String::new()
                };
                let repo_colored = styled_repo(pkg);

                println!(
                    "{} {} {} ({}){}",
                    "::".blue(),
                    pkg.name.clone().cyan().bold(),
                    pkg.version.clone().dim(),
                    repo_colored,
                    installed_tag
                );
                if let Some(desc) = &pkg.desc {
                    println!("   {}", desc.clone().italic());
                }
                if pkg.size_mb > 0.0 {
                    println!(
                        "\n   {:<15} {}",
                        "size:",
                        format!("{:.2} mb", pkg.size_mb).green()
                    );
                }
                if let Some(reason) = &d.install_reason {
                    println!("   {:<15} {}", "reason:", reason.clone().yellow());
                }
                if let Some(votes) = d.votes {
                    println!("   {:<15} {}", "votes:", votes.to_string().magenta());
                }

                if !d.depends.is_empty() {
                    println!("\n{}", "depends on:".bold().white());
                    for (i, dep) in d.depends.iter().enumerate() {
                        let prefix = if i == d.depends.len() - 1 {
                            "└─"
                        } else {
                            "├─"
                        };
                        println!("  {} {}", prefix.dim(), dep.clone().magenta());
                    }
                }

                if !d.required_by.is_empty() {
                    println!("\n{}", "required by:".bold().white());
                    for (i, req) in d.required_by.iter().enumerate() {
                        let prefix = if i == d.required_by.len() - 1 {
                            "└─"
                        } else {
                            "├─"
                        };
                        println!("  {} {}", prefix.dim(), req.clone().cyan());
                    }
                }

                if !d.opt_depends.is_empty() {
                    println!("\n{}", "optional deps:".bold().white());
                    for (i, opt) in d.opt_depends.iter().enumerate() {
                        let prefix = if i == d.opt_depends.len() - 1 {
                            "└─"
                        } else {
                            "├─"
                        };
                        println!("  {} {}", prefix.dim(), opt.clone().dim());
                    }
                }
                for (label, items) in [
                    ("provides:", &d.provides),
                    ("conflicts:", &d.conflicts),
                    ("replaces:", &d.replaces),
                ] {
                    if !items.is_empty() {
                        println!("\n{}", label.bold().white());
                        for (i, item) in items.iter().enumerate() {
                            let prefix = if i == items.len() - 1 {
                                "└─"
                            } else {
                                "├─"
                            };
                            println!("  {} {}", prefix.dim(), item.clone().yellow());
                        }
                    }
                }
                println!();
            }
            Ok(None) => {
                eprintln!("{} package '{}' not found.", "✗".red(), package.bold());
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Orphan { purge } => run_orphan_sweep(backend_ref, &cli, purge).await,

        Commands::Owns { file_path } => match backend_ref.owns_file(&file_path).await {
            Ok(Some(pkg)) if cli.json => emit_json(&pkg),
            Ok(Some(pkg)) => {
                println!(
                    "{} is owned by {} {}",
                    file_path,
                    pkg.name.cyan().bold(),
                    pkg.version.dim()
                );
            }
            Ok(None) => {
                eprintln!("{} no package owns '{}'.", "✗".red(), file_path);
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Files { remote, package } => {
            let res = if remote {
                backend_ref.list_remote_files(&package).await
            } else {
                backend_ref.list_files(&package).await
            };
            match res {
                Ok(files) if cli.json => emit_json(&files),
                Ok(files) => {
                    for file in files {
                        if !safe_println(&file) {
                            break;
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Changelog { package } => match backend_ref.get_changelog(&package).await {
            Ok(text) if cli.json => {
                #[derive(serde::Serialize)]
                struct ChangelogJson<'a> {
                    package: &'a str,
                    changelog: &'a str,
                }
                emit_json(&ChangelogJson {
                    package: &package,
                    changelog: &text,
                });
            }
            Ok(text) => print_or_page(&text),
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Provides { target } => match backend_ref.what_provides(&target).await {
            Ok(pkgs) if cli.json => emit_json(&pkgs),
            Ok(pkgs) if pkgs.is_empty() => {
                println!("{} no packages provide '{}'.", "✗".red(), target.bold());
            }
            Ok(pkgs) => {
                for pkg in pkgs {
                    let line = print_search_entry(&pkg, &target, None);
                    if !safe_println(line.trim_end_matches('\n')) {
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Load { archive_path } => {
            if let Err(msg) =
                commands::validate_local_archive_for_backend(&archive_path, backend_ref.name())
            {
                eprintln!("{} error: {}", "✗".red(), msg);
                std::process::exit(1);
            }
            match backend_ref.build_install_local_with_opts(
                std::path::Path::new(&archive_path),
                &tx_options_from_cli(&cli, true),
            ) {
                Ok(plan) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "loading package archive...",
                        "package loaded successfully.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Err(e) => {
                    println!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Fetch { packages } => {
            let pkgs: Vec<&str> = packages.iter().map(|s| s.as_str()).collect();
            match backend_ref.build_fetch_with_opts(&pkgs, &tx_options_from_cli(&cli, true)) {
                Ok(plan) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "fetching packages...",
                        "packages fetched successfully.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Err(e) => {
                    println!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Mark {
            package,
            reason,
            as_explicit,
            as_deps,
        } => {
            let explicit_flag =
                as_explicit || matches!(reason.as_deref(), Some("explicit" | "manual"));
            let deps_flag = as_deps
                || matches!(
                    reason.as_deref(),
                    Some("dep" | "deps" | "dependency" | "auto")
                );

            if explicit_flag && deps_flag {
                println!("{} choose either explicit or dependency.", "✗".red());
                std::process::exit(1);
            }
            if let Some(ref r) = reason
                && !explicit_flag
                && !deps_flag
            {
                println!(
                    "{} unknown reason '{}'; expected 'explicit'/'manual' or 'dep'/'auto'.",
                    "✗".red(),
                    r
                );
                std::process::exit(1);
            }

            let mark_opts = tx_options_from_cli(&cli, true);
            let mark_res = if explicit_flag {
                backend_ref
                    .build_mark_explicit_with_opts(&package, &mark_opts)
                    .map(|p| (p, "explicit"))
            } else if deps_flag {
                backend_ref
                    .build_mark_dependency_with_opts(&package, &mark_opts)
                    .map(|p| (p, "dependency"))
            } else {
                backend_ref
                    .toggle_mark_with_opts(&package, &mark_opts)
                    .await
            };

            match mark_res {
                Ok((plan, new_state)) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "updating database records...",
                        &format!("marked {package} as {new_state}."),
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Err(e) => {
                    println!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::List {
            explicit,
            deps,
            foreign,
            query,
            filter,
            target,
        } => {
            let q_lower = query.as_deref().map(str::to_lowercase);
            let matches_query = |name: &str, desc: Option<&str>| -> bool {
                match q_lower.as_deref() {
                    None => true,
                    Some(q) => {
                        name.to_lowercase().contains(q)
                            || desc.is_some_and(|d| d.to_lowercase().contains(q))
                    }
                }
            };
            match filter.as_deref() {
                Some("repo") => {
                    let Some(repo_name) = target.as_deref() else {
                        eprintln!("{} usage: haj list repo <repository>", "✗".red());
                        std::process::exit(1);
                    };
                    match backend_ref.list_repo_packages(repo_name).await {
                        Ok(mut pkgs) => {
                            pkgs.retain(|p| matches_query(&p.name, p.desc.as_deref()));
                            if cli.json {
                                emit_json(&pkgs);
                                return Ok(());
                            }
                            for pkg in &pkgs {
                                let name_colored = styled_name(pkg);
                                let repo_colored = styled_repo(pkg);
                                if !safe_println(&format!(
                                    "  {:<35} {:<25} {}",
                                    name_colored,
                                    pkg.version.clone().dim(),
                                    repo_colored
                                )) {
                                    break;
                                }
                            }
                            let _ = safe_println(&format!(
                                "\n{} {} packages in '{}'.",
                                "✓".green(),
                                pkgs.len().to_string().bold(),
                                repo_name
                            ));
                        }
                        Err(e) => {
                            eprintln!("{} {}", "✗".red(), e);
                            std::process::exit(1);
                        }
                    }
                    return Ok(());
                }
                Some("orphans" | "orphan") => {
                    match backend_ref.list_orphans().await {
                        Ok(mut orphans) => {
                            orphans.retain(|p| matches_query(&p.name, p.desc.as_deref()));
                            if cli.json {
                                emit_json(&orphans);
                                return Ok(());
                            }
                            if orphans.is_empty() {
                                println!("{} no orphaned packages found.", "✓".green());
                                return Ok(());
                            }
                            for pkg in &orphans {
                                if !safe_println(&format!(
                                    "  {:<35} {:<25} {:.2} mb",
                                    pkg.name.clone().magenta(),
                                    pkg.version.clone().dim(),
                                    pkg.size_mb
                                )) {
                                    break;
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("{} {}", "✗".red(), e);
                            std::process::exit(1);
                        }
                    }
                    return Ok(());
                }
                Some("updates" | "upgrade" | "upgrades") => {
                    let native = if cli.aur {
                        Vec::new()
                    } else {
                        match backend_ref.check_native_updates().await {
                            Ok(u) => filter_ignored_updates(u, &cli.ignore)
                                .into_iter()
                                .filter(|(n, _, _)| matches_query(n, None))
                                .collect(),
                            Err(e) => {
                                eprintln!("{} failed to check native updates: {e}", "✗".red());
                                std::process::exit(1);
                            }
                        }
                    };
                    let aur = if cli.repo || !backend_ref.capabilities().supports_external {
                        Vec::new()
                    } else {
                        match backend_ref.check_external_updates().await {
                            Ok(u) => filter_ignored_updates(u, &cli.ignore)
                                .into_iter()
                                .filter(|(n, _, _)| matches_query(n, None))
                                .collect(),
                            Err(e) => {
                                eprintln!("{} failed to check external updates: {e}", "✗".red());
                                std::process::exit(1);
                            }
                        }
                    };
                    if cli.json {
                        #[derive(serde::Serialize)]
                        struct UpdateRow<'a> {
                            name: &'a str,
                            old_version: &'a str,
                            new_version: &'a str,
                            source: &'a str,
                        }
                        let mut rows = Vec::with_capacity(native.len() + aur.len());
                        for (name, old, new) in &native {
                            rows.push(UpdateRow {
                                name,
                                old_version: old,
                                new_version: new,
                                source: "repo",
                            });
                        }
                        for (name, old, new) in &aur {
                            rows.push(UpdateRow {
                                name,
                                old_version: old,
                                new_version: new,
                                source: "aur",
                            });
                        }
                        emit_json(&rows);
                        return Ok(());
                    }
                    if native.is_empty() && aur.is_empty() {
                        println!("{} system is fully up to date!", "✓".green());
                        return Ok(());
                    }
                    for (name, old, new) in &native {
                        let _ = safe_println(&format_upgrade_row(name, old, new, false));
                    }
                    for (name, old, new) in &aur {
                        let _ = safe_println(&format_upgrade_row(name, old, new, true));
                    }
                    return Ok(());
                }
                Some(f)
                    if !matches!(f, "explicit" | "deps" | "dep" | "auto" | "aur" | "foreign") =>
                {
                    eprintln!(
                        "{} unknown filter '{}'; expected explicit, deps, aur, orphans, updates, or repo.",
                        "✗".red(),
                        f
                    );
                    std::process::exit(1);
                }
                _ => {}
            }

            let explicit = explicit || matches!(filter.as_deref(), Some("explicit"));
            let deps = deps || matches!(filter.as_deref(), Some("deps" | "dep" | "auto"));
            let foreign = foreign || matches!(filter.as_deref(), Some("aur" | "foreign"));

            match backend_ref
                .list_installed_filtered(explicit, deps, foreign)
                .await
            {
                Ok(mut pkgs) => {
                    pkgs.retain(|p| matches_query(&p.name, p.desc.as_deref()));
                    if cli.json {
                        emit_json(&pkgs);
                        return Ok(());
                    }
                    for pkg in &pkgs {
                        let name_colored = styled_name(pkg);
                        let repo_colored = styled_repo(pkg);
                        if !safe_println(&format!(
                            "  {:<35} {:<25} {}",
                            name_colored,
                            pkg.version.clone().dim(),
                            repo_colored
                        )) {
                            break;
                        }
                    }
                    let _ = safe_println(&format!(
                        "\n{} {} packages listed.",
                        "✓".green(),
                        pkgs.len().to_string().bold()
                    ));
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Stats => match backend_ref.get_stats().await {
            Ok(stats) => {
                let orphans = backend_ref.get_orphan_count().await.unwrap_or(0);
                if cli.json {
                    #[derive(serde::Serialize)]
                    struct StatsJson<'a> {
                        backend: &'a str,
                        explicit: usize,
                        dependencies: usize,
                        total: usize,
                        orphans: usize,
                    }
                    emit_json(&StatsJson {
                        backend: backend_ref.name(),
                        explicit: stats.explicit,
                        dependencies: stats.dependencies,
                        total: stats.total,
                        orphans,
                    });
                } else {
                    println!("{}: {}", "explicit".green(), stats.explicit);
                    println!("{}: {}", "dependencies".cyan(), stats.dependencies);
                    println!("{}: {}", "total".bold(), stats.total);
                    println!("{}: {}", "orphans".yellow(), orphans);
                }
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Group { name } => match backend_ref.list_group_or_meta(&name).await {
            Ok(pkgs) if pkgs.is_empty() => {
                eprintln!("{} group '{}' not found.", "✗".red(), name.bold());
                std::process::exit(1);
            }
            Ok(pkgs) => {
                println!(
                    "{} packages in group {}:\n",
                    "✓".green(),
                    name.clone().cyan().bold()
                );
                for pkg in &pkgs {
                    let status = if pkg.is_installed {
                        format!(" {}", "[installed]".cyan().bold())
                    } else {
                        String::new()
                    };
                    println!(
                        "  {} {}{}",
                        pkg.name.clone().bold(),
                        pkg.version.clone().dim(),
                        status
                    );
                }
                println!("\n{:<15} {}\n", "total:", pkgs.len().to_string().cyan());

                if !cli.dry_run
                    && !cli.noconfirm
                    && !core::ui::prompt_confirm(&format!(
                        "install all packages in group '{name}'? [Y/n]"
                    ))
                {
                    println!("{} aborted.", "✗".red());
                    return Ok(());
                }

                let names: Vec<&str> = pkgs.iter().map(|p| p.name.as_str()).collect();
                match backend_ref.build_install_with_opts(&names, &tx_options_from_cli(&cli, true))
                {
                    Ok(plan) => {
                        crate::core::process::execute_or_exit(
                            &plan,
                            &format!("installing group {}...", name.clone().cyan()),
                            &format!("group {} installed successfully.", name.cyan()),
                            cli.dry_run,
                            cli.verbose,
                        )
                        .await;
                    }
                    Err(e) => {
                        println!("{} {}", "✗".red(), e);
                        std::process::exit(1);
                    }
                }
            }
            Err(e) => {
                println!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Locate { query } => match backend_ref.locate_file(&query).await {
            Ok(files) if cli.json => emit_json(&files),
            Ok(files) if files.is_empty() => {
                if let Some(hint) = backend_ref.locate_empty_hint() {
                    println!("{} no results found. ({hint})", "✗".red());
                } else {
                    println!("{} no results found.", "✗".red());
                }
            }
            Ok(files) => {
                for file in files {
                    if !safe_println(&file) {
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Inspect {
            files,
            extract,
            archive,
        } => {
            let archive_path = std::path::Path::new(&archive);
            if !cli.dry_run && !archive_path.exists() {
                eprintln!("{} archive '{}' not found.", "✗".red(), archive);
                std::process::exit(1);
            }
            if let Some(ref dir) = extract
                && !cli.dry_run
                && let Err(e) = std::fs::create_dir_all(dir)
            {
                eprintln!("{} failed to create directory '{dir}': {e}", "✗".red());
                std::process::exit(1);
            }
            match backend_ref.build_inspect_archive(
                archive_path,
                files,
                extract.as_deref().map(std::path::Path::new),
            ) {
                Ok(plan) if extract.is_some() => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "extracting archive...",
                        "archive extracted.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Ok(plan) if cli.dry_run => {
                    println!(
                        "{} would execute: {} {}",
                        "[dry run]".bold().yellow(),
                        plan.executable,
                        plan.args.join(" ")
                    );
                }
                Ok(plan) => {
                    let out = tokio::process::Command::new(&plan.executable)
                        .args(&plan.args)
                        .output()
                        .await;
                    match out {
                        Ok(res) if res.status.success() => {
                            let stdout = String::from_utf8_lossy(&res.stdout);
                            if cli.json {
                                if files {
                                    let lines: Vec<&str> = stdout.lines().collect();
                                    emit_json(&lines);
                                } else {
                                    #[derive(serde::Serialize)]
                                    struct InspectJson<'a> {
                                        archive: &'a str,
                                        output: &'a str,
                                    }
                                    emit_json(&InspectJson {
                                        archive: &archive,
                                        output: stdout.trim_end(),
                                    });
                                }
                            } else {
                                print_or_page(&stdout);
                            }
                        }
                        Ok(res) => {
                            let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
                            eprintln!(
                                "{} {}",
                                "✗".red(),
                                if err.is_empty() {
                                    format!(
                                        "{} exited {}",
                                        plan.executable,
                                        res.status.code().unwrap_or(1)
                                    )
                                } else {
                                    err
                                }
                            );
                            std::process::exit(1);
                        }
                        Err(e) => {
                            eprintln!("{} failed to run {}: {e}", "✗".red(), plan.executable);
                            std::process::exit(1);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Source {
            build_deps,
            build,
            package,
        } => {
            let opts = tx_options_from_cli(&cli, true);
            match backend_ref.build_source_plans(&package, build_deps, build, &opts) {
                Ok(plans) => {
                    for plan in &plans {
                        crate::core::process::execute_or_exit(
                            plan,
                            &format!("running {}...", plan.executable),
                            &format!("{} completed.", plan.executable),
                            cli.dry_run,
                            cli.verbose,
                        )
                        .await;
                    }
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Lint { target } => {
            if !cli.dry_run && !std::path::Path::new(&target).exists() {
                eprintln!("{} target '{}' not found.", "✗".red(), target);
                std::process::exit(1);
            }
            match backend_ref.build_lint(&target) {
                Ok(plan) if cli.dry_run => {
                    println!(
                        "{} would execute: {} {}",
                        "[dry run]".bold().yellow(),
                        plan.executable,
                        plan.args.join(" ")
                    );
                }
                Ok(plan) => {
                    if !crate::core::binary_in_path(&plan.executable) {
                        eprintln!(
                            "{} linter '{}' is not installed on this system.",
                            "✗".red(),
                            plan.executable
                        );
                        std::process::exit(1);
                    }
                    let out = tokio::process::Command::new(&plan.executable)
                        .args(&plan.args)
                        .output()
                        .await;
                    match out {
                        Ok(res) => {
                            let stdout = String::from_utf8_lossy(&res.stdout);
                            let stderr = String::from_utf8_lossy(&res.stderr);
                            let combined = if stderr.trim().is_empty() {
                                stdout.trim_end().to_string()
                            } else if stdout.trim().is_empty() {
                                stderr.trim_end().to_string()
                            } else {
                                format!("{}\n{}", stdout.trim_end(), stderr.trim_end())
                            };
                            if cli.json {
                                #[derive(serde::Serialize)]
                                struct LintJson<'a> {
                                    tool: &'a str,
                                    target: &'a str,
                                    ok: bool,
                                    output: &'a str,
                                }
                                emit_json(&LintJson {
                                    tool: &plan.executable,
                                    target: &target,
                                    ok: res.status.success(),
                                    output: &combined,
                                });
                            } else if !combined.is_empty() {
                                print_or_page(&combined);
                            } else if res.status.success() {
                                println!(
                                    "{} {}: no issues reported.",
                                    "✓".green(),
                                    plan.executable
                                );
                            }
                            if !res.status.success() {
                                std::process::exit(res.status.code().unwrap_or(1));
                            }
                        }
                        Err(e) => {
                            eprintln!("{} failed to run {}: {e}", "✗".red(), plan.executable);
                            std::process::exit(1);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Diff => {
            if backend_ref.capabilities().supports_config_merge {
                match backend_ref.build_config_merge() {
                    Ok(plan) => {
                        crate::core::process::execute_or_exit(
                            &plan,
                            "merging configuration files...",
                            "config file merge complete.",
                            cli.dry_run,
                            cli.verbose,
                        )
                        .await;
                    }
                    Err(e) => {
                        eprintln!("{} {}", "error:".red(), e);
                        std::process::exit(1);
                    }
                }
            } else {
                println!("Not supported by this backend.");
            }
        }

        Commands::Pkgbuild { package } => {
            if backend_ref.capabilities().supports_external {
                if cli.dry_run {
                    println!(
                        "{} would fetch and inspect PKGBUILD for {}",
                        "[dry run]".bold().yellow(),
                        package.magenta()
                    );
                } else if !commands::view_pkgbuilds(&[package]).await {
                    std::process::exit(1);
                }
            } else {
                println!("PKGBUILD inspection is not supported by this backend.");
            }
        }

        Commands::Doctor { zero_exit } => {
            let checks = run_doctor_checks(backend_ref, cli.root.as_deref()).await;
            let failed = checks.iter().any(|c| !c.ok);
            if cli.json {
                #[derive(serde::Serialize)]
                struct DoctorJson<'a> {
                    backend: &'a str,
                    ok: bool,
                    checks: &'a [crate::backend::traits::DoctorCheck],
                }
                emit_json(&DoctorJson {
                    backend: backend_ref.name(),
                    ok: !failed,
                    checks: &checks,
                });
            } else {
                println!(
                    "{} running system diagnostics ({})...\n",
                    "::".blue(),
                    backend_ref.name().cyan().bold()
                );
                for chk in &checks {
                    if chk.ok {
                        println!(
                            "  {} {:<22} {}",
                            "✓".green(),
                            chk.name.as_str().bold(),
                            chk.detail
                        );
                    } else {
                        println!(
                            "  {} {:<22} {}",
                            "✗".red(),
                            chk.name.as_str().bold(),
                            chk.detail.as_str().red()
                        );
                    }
                }
            }
            if failed && !zero_exit {
                std::process::exit(1);
            }
        }

        Commands::Verify { thorough, package } => {
            match backend_ref
                .verify_packages(package.as_deref(), thorough)
                .await
            {
                Ok(issues) if cli.json => {
                    emit_json(&issues);
                    if !issues.is_empty() {
                        std::process::exit(1);
                    }
                }
                Ok(issues) if issues.is_empty() => {
                    println!("{} all verified package files are intact.", "✓".green());
                }
                Ok(issues) => {
                    for issue in &issues {
                        let line = if issue.package.is_empty() {
                            format!("{} {}", "!".yellow(), issue.detail)
                        } else {
                            format!(
                                "{} {} {}",
                                "!".yellow(),
                                issue.package.as_str().cyan().bold(),
                                issue.detail
                            )
                        };
                        if !safe_println(&line) {
                            break;
                        }
                    }
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Fix => run_fix(backend_ref, &cli).await,

        Commands::Undo { steps } => run_rollback(backend_ref, steps, &cli).await,

        Commands::Hold { packages } => {
            let refs: Vec<&str> = packages.iter().map(String::as_str).collect();
            let opts = tx_options_from_cli(&cli, true);
            match backend_ref
                .apply_hold(&refs, true, &opts, cli.dry_run, cli.verbose)
                .await
            {
                Ok(()) if !cli.dry_run => println!(
                    "{} held package(s): {}",
                    "✓".green(),
                    packages.join(", ").cyan()
                ),
                Ok(()) => {}
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Unhold { packages } => {
            let refs: Vec<&str> = packages.iter().map(String::as_str).collect();
            let opts = tx_options_from_cli(&cli, true);
            match backend_ref
                .apply_hold(&refs, false, &opts, cli.dry_run, cli.verbose)
                .await
            {
                Ok(()) if !cli.dry_run => println!(
                    "{} unheld package(s): {}",
                    "✓".green(),
                    packages.join(", ").cyan()
                ),
                Ok(()) => {}
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }

        Commands::Holds => match backend_ref.list_holds().await {
            Ok(holds) if cli.json => emit_json(&holds),
            Ok(holds) if holds.is_empty() => {
                println!("no held packages configured.");
            }
            Ok(holds) => {
                for pkg in holds {
                    if !safe_println(&pkg) {
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        },

        Commands::Dump {
            no_header,
            output_path,
        } => {
            let explicit = match backend_ref
                .list_installed_filtered(true, false, false)
                .await
            {
                Ok(pkgs) => pkgs,
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            };
            let snap =
                core::snapshot::build_snapshot(backend_ref.name(), explicit, cli.repo, cli.aur);
            let total = snap.packages.len() + snap.external.len();
            match output_path.as_deref() {
                None | Some("-") => {
                    if cli.json {
                        emit_json(&snap);
                    } else {
                        print!(
                            "{}",
                            core::snapshot::format_snapshot_toml(&snap, !no_header)
                        );
                    }
                }
                Some(path) => {
                    let text = if cli.json {
                        serde_json::to_string_pretty(&snap).unwrap_or_default()
                    } else {
                        core::snapshot::format_snapshot_toml(&snap, !no_header)
                    };
                    if cli.dry_run {
                        println!(
                            "{} would write {} packages to {}",
                            "[dry run]".bold().yellow(),
                            total,
                            path
                        );
                    } else if let Err(e) = std::fs::write(path, &text) {
                        eprintln!("{} failed to write '{path}': {e}", "✗".red());
                        std::process::exit(1);
                    } else {
                        println!(
                            "{} exported {} packages to {}",
                            "✓".green(),
                            total.to_string().bold(),
                            path.cyan()
                        );
                    }
                }
            }
        }

        Commands::Restore { input_path } => {
            let raw = if input_path == "-" {
                std::io::read_to_string(std::io::stdin())
            } else {
                std::fs::read_to_string(&input_path)
            };
            let contents = match raw {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{} failed to read '{input_path}': {e}", "✗".red());
                    std::process::exit(1);
                }
            };
            let snap = match core::snapshot::parse_snapshot_toml(&contents) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{} invalid snapshot '{input_path}': {e}", "✗".red());
                    std::process::exit(1);
                }
            };
            if !snap.backend.is_empty() && snap.backend != backend_ref.name() {
                println!(
                    "{} snapshot backend is '{}', current is '{}'; matching package names where available.",
                    "::".yellow(),
                    snap.backend,
                    backend_ref.name()
                );
            }
            let installed = match backend_ref.list_installed().await {
                Ok(pkgs) => pkgs,
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            };
            let plan = core::snapshot::plan_restore(&snap, &installed, cli.repo, cli.aur);
            let mut targets = plan.to_install_native;
            if !plan.to_install_external.is_empty() {
                if backend_ref.capabilities().supports_external {
                    targets.extend(plan.to_install_external);
                } else {
                    println!(
                        "{} skipping {} [external] package(s) not supported by '{}' backend.",
                        "::".yellow(),
                        plan.to_install_external.len(),
                        backend_ref.name()
                    );
                }
            }
            if targets.is_empty() {
                println!(
                    "{} all {} snapshot packages are already installed.",
                    "✓".green(),
                    plan.already_installed
                );
                return Ok(());
            }
            println!(
                "{} {} already installed; {} package(s) to restore.",
                "::".blue(),
                plan.already_installed,
                targets.len()
            );
            let mut restore_cli = cli.clone();
            restore_cli.needed = true;
            commands::process_installation(targets, backend_ref, &restore_cli).await;
        }

        Commands::Shell => {
            run_interactive_shell(&cli);
        }
    }

    maybe_print_post_tx_diff(backend_ref, pre_installed).await;

    Ok(())
}

fn emit_json<T: serde::Serialize>(val: &T) {
    match serde_json::to_string_pretty(val) {
        Ok(s) => {
            let _ = safe_println(&s);
        }
        Err(e) => {
            eprintln!("{} failed to serialize json: {e}", "✗".red());
            std::process::exit(1);
        }
    }
}

fn split_shell_tokens(line: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in line.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => escaped = true,
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if in_single || in_double {
        return Err("unterminated quote".to_string());
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    Ok(tokens)
}

fn run_interactive_shell(cli: &Cli) {
    use std::io::BufRead;

    let Ok(exe) = std::env::current_exe() else {
        eprintln!("{} cannot resolve haj executable", "✗".red());
        std::process::exit(1);
    };
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    loop {
        print!("{} ", "haj>".cyan().bold());
        let _ = std::io::stdout().flush();
        let Some(Ok(line)) = lines.next() else {
            println!();
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if matches!(trimmed, "exit" | "quit" | "q") {
            break;
        }
        let tokens = match split_shell_tokens(trimmed) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("{} {e}", "✗".red());
                continue;
            }
        };
        if matches!(
            tokens.first().map(String::as_str),
            Some("shell" | "sh" | "repl" | "tui" | "t")
        ) {
            eprintln!("{} cannot nest interactive shell or tui", "✗".red());
            continue;
        }
        let mut args = Vec::new();
        if let Some(ref root) = cli.root {
            args.push("--root".to_string());
            args.push(root.clone());
        }
        if let Some(ref cfg) = cli.config {
            args.push("--config".to_string());
            args.push(cfg.clone());
        }
        if cli.dry_run {
            args.push("--dry-run".to_string());
        }
        if cli.noconfirm {
            args.push("--noconfirm".to_string());
        }
        if cli.verbose {
            args.push("--verbose".to_string());
        }
        args.extend(tokens);
        let _ = std::process::Command::new(&exe).args(&args).status();
    }
}

fn is_mutating_command(cmd: &Commands, dry_run: bool) -> bool {
    if dry_run {
        return false;
    }
    match cmd {
        Commands::Install { .. }
        | Commands::Interactive(_)
        | Commands::Remove { .. }
        | Commands::Upgrade { .. }
        | Commands::Downgrade { .. }
        | Commands::Load { .. }
        | Commands::Orphan { .. }
        | Commands::Group { .. }
        | Commands::Fix
        | Commands::Undo { .. }
        | Commands::Hold { .. }
        | Commands::Unhold { .. }
        | Commands::Source {
            build_deps: true, ..
        }
        | Commands::Restore { .. } => true,
        Commands::Clean { target, .. } => matches!(
            target.as_deref(),
            Some("orphans" | "orphan" | "foreign" | "extra" | "extras")
        ),
        _ => false,
    }
}

async fn maybe_print_post_tx_diff(
    backend_ref: &dyn crate::backend::traits::PackageManager,
    pre_installed: Option<Vec<crate::core::package::PackageModel>>,
) {
    let Some(before) = pre_installed else {
        return;
    };
    let Ok(after) = backend_ref.list_installed().await else {
        return;
    };
    let diff = core::package::compute_inventory_diff(&before, &after);
    if diff.is_empty() {
        return;
    }
    println!("\n{}", "transaction summary:".bold().white());
    for (name, ver) in &diff.installed {
        println!(
            "  {} {} {}",
            "+".green().bold(),
            name.as_str().bold(),
            ver.as_str().green()
        );
    }
    for (name, old, new) in &diff.upgraded {
        println!(
            "  {} {} {} -> {}",
            "↑".cyan().bold(),
            name.as_str().bold(),
            old.as_str().red(),
            new.as_str().green()
        );
    }
    for (name, old, new) in &diff.downgraded {
        println!(
            "  {} {} {} -> {}",
            "↓".yellow().bold(),
            name.as_str().bold(),
            old.as_str().yellow(),
            new.as_str().cyan()
        );
    }
    for (name, ver) in &diff.removed {
        println!(
            "  {} {} {}",
            "-".red().bold(),
            name.as_str().bold(),
            ver.as_str().dim()
        );
    }
}

async fn run_doctor_checks(
    backend_ref: &dyn crate::backend::traits::PackageManager,
    root: Option<&str>,
) -> Vec<crate::backend::traits::DoctorCheck> {
    let mut checks = Vec::new();

    let priv_cmd = crate::core::resolve_privilege_cmd();
    let priv_ok = crate::core::is_root() || crate::core::binary_in_path(&priv_cmd);
    let priv_detail = if crate::core::is_root() {
        "running as root".to_string()
    } else if !priv_ok {
        format!("privilege escalator '{priv_cmd}' not found in PATH")
    } else if crate::core::has_cached_privilege_ticket().await {
        format!("{priv_cmd} ready (cached)")
    } else {
        format!("{priv_cmd} available (prompts on write)")
    };
    checks.push(crate::backend::traits::DoctorCheck {
        name: "privilege".to_string(),
        ok: priv_ok,
        detail: priv_detail,
    });

    if let Some(lock_rel) = backend_ref.lock_file_path() {
        let lock_path = crate::backend::traits::rooted_path(root, lock_rel);
        let locked = lock_path.exists();
        checks.push(crate::backend::traits::DoctorCheck {
            name: "database lock".to_string(),
            ok: !locked,
            detail: if locked {
                format!("lock file present: {}", lock_path.display())
            } else {
                "no active lock".to_string()
            },
        });
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let sync_chk = match backend_ref.last_sync_timestamp() {
        None => crate::backend::traits::DoctorCheck {
            name: "sync freshness".to_string(),
            ok: false,
            detail: "no sync metadata found (run 'haj update')".to_string(),
        },
        Some(ts) => {
            let days = now.saturating_sub(ts) / 86_400;
            if days > 7 {
                crate::backend::traits::DoctorCheck {
                    name: "sync freshness".to_string(),
                    ok: false,
                    detail: format!("package index is stale ({days}d old; run 'haj update')"),
                }
            } else {
                crate::backend::traits::DoctorCheck {
                    name: "sync freshness".to_string(),
                    ok: true,
                    detail: if days == 0 {
                        "synced today".to_string()
                    } else {
                        format!("last synced {days}d ago")
                    },
                }
            }
        }
    };
    checks.push(sync_chk);

    checks.extend(backend_ref.doctor_checks().await);
    checks
}

#[derive(Default, Debug, PartialEq, Eq)]
struct RollbackPlan {
    removes: Vec<String>,
    installs: Vec<String>,
    downgrades: Vec<(String, String)>,
    skipped: Vec<(String, String)>,
}

fn plan_rollback_entries(
    entries: &[crate::backend::traits::HistoryEntry],
    steps: usize,
) -> RollbackPlan {
    use std::collections::BTreeMap;

    #[derive(Clone)]
    enum Op {
        Remove,
        Install,
        Downgrade(String),
        Skip(String),
    }

    if steps == 0 || entries.is_empty() {
        return RollbackPlan::default();
    }

    let mut groups: Vec<&[crate::backend::traits::HistoryEntry]> = Vec::new();
    let mut start = 0usize;
    while start < entries.len() && groups.len() < steps {
        let key: String = entries[start].timestamp.chars().take(16).collect();
        let mut end = start + 1;
        while end < entries.len() && entries[end].timestamp.chars().take(16).eq(key.chars()) {
            end += 1;
        }
        groups.push(&entries[start..end]);
        start = end;
    }

    let mut per_pkg: BTreeMap<String, Op> = BTreeMap::new();
    for group in groups {
        for e in group {
            let op = match e.action.as_str() {
                "installed" | "install" => Op::Remove,
                "removed" | "remove" => Op::Install,
                "upgraded" | "upgrade" | "downgraded" => match &e.prev_version {
                    Some(prev) if !prev.is_empty() => Op::Downgrade(prev.clone()),
                    _ => Op::Skip(format!("no previous version recorded for {}", e.action)),
                },
                _ => continue,
            };
            per_pkg.insert(e.package.clone(), op);
        }
    }

    let mut plan = RollbackPlan::default();
    for (pkg, op) in per_pkg {
        match op {
            Op::Remove => plan.removes.push(pkg),
            Op::Install => plan.installs.push(pkg),
            Op::Downgrade(ver) => plan.downgrades.push((pkg, ver)),
            Op::Skip(reason) => plan.skipped.push((pkg, reason)),
        }
    }
    plan
}

async fn run_fix(backend_ref: &dyn crate::backend::traits::PackageManager, cli: &Cli) {
    let opts = tx_options_from_cli(cli, true);
    match backend_ref.build_fix(&opts) {
        Ok(plans) => {
            if !cli.dry_run
                && !cli.noconfirm
                && !core::ui::prompt_confirm("run backend repair steps now? [Y/n]")
            {
                println!("{} aborted.", "✗".red());
                return;
            }
            for plan in &plans {
                crate::core::process::execute_or_exit(
                    plan,
                    "repairing package database and dependencies...",
                    "repair step completed.",
                    cli.dry_run,
                    cli.verbose,
                )
                .await;
            }
        }
        Err(crate::backend::traits::BackendError::NotSupported(_)) => {
            let issues = backend_ref
                .verify_packages(None, false)
                .await
                .unwrap_or_default();
            let mut affected: Vec<String> = Vec::new();
            for issue in &issues {
                if !issue.package.is_empty() && !affected.contains(&issue.package) {
                    affected.push(issue.package.clone());
                }
            }
            if affected.is_empty() {
                let doc = run_doctor_checks(backend_ref, cli.root.as_deref()).await;
                let broken: Vec<_> = doc.into_iter().filter(|c| !c.ok).collect();
                if broken.is_empty() {
                    println!("{} no repairable package issues detected.", "✓".green());
                } else {
                    for chk in broken {
                        println!("{} {}: {}", "!".yellow(), chk.name.bold(), chk.detail);
                    }
                }
                return;
            }
            println!(
                "{} affected packages with missing/corrupt files: {}",
                "::".blue(),
                affected.join(", ").cyan()
            );
            if !cli.dry_run
                && !cli.noconfirm
                && !core::ui::prompt_confirm("reinstall affected package(s)? [Y/n]")
            {
                println!("{} aborted.", "✗".red());
                return;
            }
            let refs: Vec<&str> = affected.iter().map(String::as_str).collect();
            let mut fix_opts = tx_options_from_cli(cli, true);
            fix_opts.reinstall = true;
            fix_opts.needed = false;
            match backend_ref.build_install_with_opts(&refs, &fix_opts) {
                Ok(plan) => {
                    crate::core::process::execute_or_exit(
                        &plan,
                        "reinstalling affected packages...",
                        "repair completed successfully.",
                        cli.dry_run,
                        cli.verbose,
                    )
                    .await;
                }
                Err(e) => {
                    eprintln!("{} {}", "✗".red(), e);
                    std::process::exit(1);
                }
            }
        }
        Err(e) => {
            eprintln!("{} {}", "✗".red(), e);
            std::process::exit(1);
        }
    }
}

async fn run_rollback(
    backend_ref: &dyn crate::backend::traits::PackageManager,
    steps: usize,
    cli: &Cli,
) {
    let opts = tx_options_from_cli(cli, true);
    match backend_ref.build_rollback_plans(steps, &opts) {
        Ok(plans) => {
            if !cli.dry_run
                && !cli.noconfirm
                && !core::ui::prompt_confirm("execute backend transaction undo? [Y/n]")
            {
                println!("{} aborted.", "✗".red());
                return;
            }
            for plan in &plans {
                crate::core::process::execute_or_exit(
                    plan,
                    "rolling back transaction...",
                    "rollback completed.",
                    cli.dry_run,
                    cli.verbose,
                )
                .await;
            }
            return;
        }
        Err(crate::backend::traits::BackendError::NotSupported(_)) => {}
        Err(e) => {
            eprintln!("{} {}", "✗".red(), e);
            std::process::exit(1);
        }
    }

    let history = match backend_ref.get_history(200).await {
        Ok(h) => h,
        Err(e) => {
            eprintln!("{} {}", "✗".red(), e);
            std::process::exit(1);
        }
    };
    let plan = plan_rollback_entries(&history, steps);
    for (pkg, reason) in &plan.skipped {
        println!(
            "{} skipping {}: {}",
            "!".yellow(),
            pkg.as_str().bold(),
            reason
        );
    }
    if plan.removes.is_empty() && plan.installs.is_empty() && plan.downgrades.is_empty() {
        println!("{} nothing actionable to roll back.", "✗".red());
        return;
    }

    println!(
        "{} rollback plan (last {} transaction(s)):",
        "::".blue(),
        steps
    );
    if !plan.removes.is_empty() {
        println!("  {} {}", "remove:".red().bold(), plan.removes.join(", "));
    }
    if !plan.installs.is_empty() {
        println!(
            "  {} {}",
            "reinstall:".green().bold(),
            plan.installs.join(", ")
        );
    }
    if !plan.downgrades.is_empty() {
        let items: Vec<String> = plan
            .downgrades
            .iter()
            .map(|(p, v)| format!("{p} -> {v}"))
            .collect();
        println!("  {} {}", "downgrade:".yellow().bold(), items.join(", "));
    }

    if !cli.dry_run && !cli.noconfirm && !core::ui::prompt_confirm("proceed with rollback? [Y/n]") {
        println!("{} aborted.", "✗".red());
        return;
    }

    if !plan.removes.is_empty() {
        let refs: Vec<&str> = plan.removes.iter().map(String::as_str).collect();
        match backend_ref.build_remove_with_opts(&refs, &opts) {
            Ok(p) => {
                crate::core::process::execute_or_exit(
                    &p,
                    "removing rolled-back packages...",
                    "removed rolled-back packages.",
                    cli.dry_run,
                    cli.verbose,
                )
                .await;
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        }
    }
    if !plan.installs.is_empty() {
        let refs: Vec<&str> = plan.installs.iter().map(String::as_str).collect();
        match backend_ref.build_install_with_opts(&refs, &opts) {
            Ok(p) => {
                crate::core::process::execute_or_exit(
                    &p,
                    "reinstalling removed packages...",
                    "reinstalled removed packages.",
                    cli.dry_run,
                    cli.verbose,
                )
                .await;
            }
            Err(e) => {
                eprintln!("{} {}", "✗".red(), e);
                std::process::exit(1);
            }
        }
    }
    for (pkg, ver) in &plan.downgrades {
        let mut down_opts = opts.clone();
        down_opts.allow_downgrades = true;
        match backend_ref.build_downgrade_with_opts(pkg, ver, &down_opts) {
            Ok(p) => {
                crate::core::process::execute_or_exit(
                    &p,
                    &format!("downgrading {pkg} to {ver}..."),
                    &format!("downgraded {pkg} to {ver}."),
                    cli.dry_run,
                    cli.verbose,
                )
                .await;
            }
            Err(e) => {
                eprintln!("{} {}: {}", "✗".red(), pkg, e);
                std::process::exit(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::backend::traits::ConflictInfo;
    use crate::core::ui::handle_conflicts_ui;
    use crossterm::style::Stylize;

    #[test]
    fn test_conflict_ui_no_conflict() {
        let conflicts = vec![];
        let res = handle_conflicts_ui(&conflicts, false, false, |_| true);
        assert_eq!(res, Ok(false));
    }

    #[test]
    fn test_conflict_ui_accepted() {
        let conflicts = vec![ConflictInfo {
            incoming_pkg: "nvidia-dkms".to_string(),
            installed_pkg: "nvidia".to_string(),
            constraint: None,
        }];
        let res = handle_conflicts_ui(&conflicts, false, false, |_| true);
        assert_eq!(res, Ok(true));
    }

    #[test]
    fn test_conflict_ui_declined() {
        let conflicts = vec![ConflictInfo {
            incoming_pkg: "nvidia-dkms".to_string(),
            installed_pkg: "nvidia".to_string(),
            constraint: None,
        }];
        let res = handle_conflicts_ui(&conflicts, false, false, |_| false);
        assert_eq!(res, Err("aborted: no changes were made."));
    }

    #[test]
    fn test_conflict_ui_dry_run() {
        let conflicts = vec![ConflictInfo {
            incoming_pkg: "nvidia-dkms".to_string(),
            installed_pkg: "nvidia".to_string(),
            constraint: None,
        }];
        let res = handle_conflicts_ui(&conflicts, true, false, |_| {
            panic!("Should not prompt on dry run")
        });
        assert_eq!(res, Ok(true));
    }

    #[test]
    fn test_conflict_ui_noconfirm() {
        let conflicts = vec![ConflictInfo {
            incoming_pkg: "nvidia-dkms".to_string(),
            installed_pkg: "nvidia".to_string(),
            constraint: None,
        }];
        let res = handle_conflicts_ui(&conflicts, false, true, |_| {
            panic!("Should not prompt on noconfirm")
        });
        assert_eq!(
            res,
            Err(
                "conflicting packages detected and --noconfirm used without explicit authorization. aborting."
            )
        );
    }

    #[test]
    fn test_aur_response_deserialization() {
        let json = r#"{
            "resultcount": 1,
            "results": [{
                "Name": "yay-bin",
                "Version": "13.1.0-1",
                "Description": "Yet another yogurt.",
                "NumVotes": 371,
                "Conflicts": ["yay"],
                "Depends": ["pacman>6.1", "git"],
                "OptDepends": ["sudo"]
            }]
        }"#;
        let parsed: crate::core::aur::AurResponse = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.results.len(), 1);
        assert_eq!(parsed.results[0].name, "yay-bin");
        assert_eq!(parsed.results[0].num_votes, 371);
        assert_eq!(parsed.results[0].depends, vec!["pacman>6.1", "git"]);
        let _ = "ok".green();
    }

    #[test]
    fn test_should_page_output_thresholds() {
        assert!(!super::should_page_output(50, 24, false, true));
        assert!(!super::should_page_output(50, 24, true, false));
        assert!(!super::should_page_output(20, 24, true, true));
        assert!(super::should_page_output(30, 24, true, true));
        assert!(!super::should_page_output(30, 40, true, true));
    }

    #[test]
    fn test_filter_ignored_updates() {
        let updates = vec![
            ("linux".into(), "6.0-1".into(), "6.1-1".into()),
            ("yay-bin".into(), "12.0-1".into(), "12.1-1".into()),
            ("ripgrep".into(), "14.0-1".into(), "14.1-1".into()),
        ];
        let ignore = vec!["linux".to_string(), "yay-bin".to_string()];
        let filtered = super::filter_ignored_updates(updates, &ignore);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].0, "ripgrep");
    }

    #[test]
    fn test_cli_flags_override_config_defaults() {
        let mut cfg = crate::config::HajConfig::default();
        cfg.general.aur_only = true;

        let mut cli = crate::cli::parse_cli_from(["haj", "--repo", "install", "ripgrep"]).unwrap();
        super::apply_config_defaults(&mut cli, &cfg).unwrap();
        assert!(cli.repo);
        assert!(!cli.aur);

        let mut from_repo =
            crate::cli::parse_cli_from(["haj", "--from", "repo", "search", "fd"]).unwrap();
        super::apply_config_defaults(&mut from_repo, &cfg).unwrap();
        assert!(from_repo.repo);
        assert!(!from_repo.aur);

        let mut none_set = crate::cli::parse_cli_from(["haj", "search", "yay"]).unwrap();
        super::apply_config_defaults(&mut none_set, &cfg).unwrap();
        assert!(none_set.aur);
        assert!(!none_set.repo);

        let mut conflict =
            crate::cli::parse_cli_from(["haj", "--aur", "--repo", "search", "fd"]).unwrap();
        assert!(super::apply_config_defaults(&mut conflict, &cfg).is_err());
    }

    #[test]
    fn test_split_shell_tokens() {
        assert_eq!(
            super::split_shell_tokens("search \"terminal emulator\" -r").unwrap(),
            vec!["search", "terminal emulator", "-r"]
        );
        assert!(super::split_shell_tokens("search \"unterminated").is_err());
    }

    #[test]
    fn test_plan_rollback_entries_condenses_multi_step_history() {
        use crate::backend::traits::HistoryEntry;

        let history = vec![
            // newest tx (step 1)
            HistoryEntry {
                timestamp: "2026-10-02 14:00:00".into(),
                action: "upgraded".into(),
                package: "curl".into(),
                version: "8.5.0".into(),
                prev_version: Some("8.4.0".into()),
            },
            HistoryEntry {
                timestamp: "2026-10-02 14:00:00".into(),
                action: "removed".into(),
                package: "nano".into(),
                version: "7.2".into(),
                prev_version: None,
            },
            // older tx (step 2)
            HistoryEntry {
                timestamp: "2026-10-01 12:00:00".into(),
                action: "installed".into(),
                package: "curl".into(),
                version: "8.4.0".into(),
                prev_version: None,
            },
            HistoryEntry {
                timestamp: "2026-10-01 12:00:00".into(),
                action: "installed".into(),
                package: "htop".into(),
                version: "3.3.0".into(),
                prev_version: None,
            },
        ];

        let one = super::plan_rollback_entries(&history, 1);
        assert_eq!(
            one.downgrades,
            vec![("curl".to_string(), "8.4.0".to_string())]
        );
        assert_eq!(one.installs, vec!["nano".to_string()]);
        assert!(one.removes.is_empty());

        let two = super::plan_rollback_entries(&history, 2);
        assert!(two.downgrades.is_empty());
        assert_eq!(two.installs, vec!["nano".to_string()]);
        assert_eq!(two.removes, vec!["curl".to_string(), "htop".to_string()]);
    }
}
