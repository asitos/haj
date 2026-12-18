use clap::{Parser, Subcommand, ValueEnum};

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceScope {
    Aur,
    Repo,
    Repos,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

#[derive(Parser, Debug, Clone)]
#[command(
    name = "haj",
    author = "asitos",
    version,
    about = "the beautiful, cross-distro package manager and tui.",
    long_about = None,
    disable_version_flag = true,
    help_template = "\
{about}

Usage: \x1b[36;1mhaj\x1b[0m [OPTIONS] <COMMAND>

Commands (alias):
  \x1b[36;1mtui (t)\x1b[0m                         launch the interactive tui dashboard

  \x1b[36;1mupdate (sync/up)\x1b[0m [-f]           synchronize remote repositories (-f = -Syy)
  \x1b[36;1mupgrade (jump)\x1b[0m [pkg]            upgrade [-Syyu|-Syyuu|--full|--no-sync]
  \x1b[36;1minstall/add (i/a)\x1b[0m <pkg|file>    install [--asdeps|--reinstall|-t <rel>]
  \x1b[36;1mremove (rm/toss)\x1b[0m <pkg>          remove packages [--purge]
  \x1b[36;1msearch (s/find)\x1b[0m <query>         search repos, external, or local [-Q]
  \x1b[36;1mshow (info/about)\x1b[0m <pkg>         show detailed package information
  \x1b[36;1mgroup (g)\x1b[0m <name>                browse & install package groups
  \x1b[36;1mlist (ls)\x1b[0m [filter]              list (explicit|deps|foreign|orphans|repo)
  \x1b[36;1mstats (st)\x1b[0m                      show system health and statistics
  \x1b[36;1mload (l)\x1b[0m <path>                 install a local package archive
  \x1b[36;1mfetch (f/get)\x1b[0m <pkg>             download packages without installing
  \x1b[36;1mdowngrade (sink)\x1b[0m <pkg> [ver]    downgrade an installed package

  \x1b[36;1mowns (ow/which)\x1b[0m <path>          find which package owns a file
  \x1b[36;1mfiles (lf)\x1b[0m [-R] <pkg>           list installed or remote [-R] package files
  \x1b[36;1mlocate (loc/where)\x1b[0m <query>      search repositories for a file
  \x1b[36;1mprovides (wp)\x1b[0m <target>          find packages providing a capability
  \x1b[36;1mchangelog (cl)\x1b[0m <pkg>            display package changelog entries

  \x1b[36;1mhistory (h)\x1b[0m [-l <n>]            show recent package transactions
  \x1b[36;1mundo\x1b[0m [steps]                    roll back last N transactions from history
  \x1b[36;1morphan (o/prune)\x1b[0m [--purge]      list or prune orphaned dependencies
  \x1b[36;1mclean (c)\x1b[0m [cache|orphans|foreign] clean cache [-k <n>], orphans, or foreign
  \x1b[36;1mmark (m)\x1b[0m <pkg> [as exp|dep]     set or toggle package install reason
  \x1b[36;1mhold / unhold / holds\x1b[0m [pkg]     manage persistent upgrade holds/ignores
  \x1b[36;1mverify [-t]\x1b[0m [pkg]               verify installed package files & checksums
  \x1b[36;1mfix (repair)\x1b[0m                    repair broken deps or missing package files
  \x1b[36;1minspect (probe)\x1b[0m <file>          inspect/extract package archive [-f] [-x]
  \x1b[36;1msource (src)\x1b[0m <pkg>              fetch source, --build-deps, or --build
  \x1b[36;1mlint\x1b[0m <target>                   run namcap / lintian / rpmlint on target
  \x1b[36;1mdiff (pn/merge)\x1b[0m                 interactively merge config files
  \x1b[36;1mpkgbuild (pb)\x1b[0m <pkg>             inspect PKGBUILD of an AUR package
  \x1b[36;1mdoctor (check/diagnose)\x1b[0m         run system & backend health checks
  \x1b[36;1mdump (backup/snapshot)\x1b[0m [path]   export explicit packages to TOML
  \x1b[36;1mrestore (replay)\x1b[0m <path>         install missing packages from TOML
  \x1b[36;1mshell (sh/repl)\x1b[0m                 launch interactive CLI command shell
  \x1b[36;1mcompletions\x1b[0m <shell>             print bash, zsh, or fish completion script

Options:
{options}

run 'haj <cmd> --help' for subcommands, or 'man haj' for all aliases & docs."
)]
#[command(
    name = "haj",
    version,
    about = "the beautiful, cross-distro package manager and tui."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// restrict operations to aur/external sources
    #[arg(short = 'a', long, global = true)]
    pub aur: bool,

    /// restrict operations to native repositories
    #[arg(short = 'r', long, global = true)]
    pub repo: bool,

    /// restrict source ('aur' or 'repo')
    #[arg(
        long,
        global = true,
        value_enum,
        hide_possible_values = true,
        value_name = "SOURCE"
    )]
    pub from: Option<SourceScope>,

    /// bypass all confirmation prompts
    #[arg(short = 'y', long, global = true)]
    pub noconfirm: bool,

    /// do not reinstall up-to-date packages
    #[arg(short = 'n', long, global = true)]
    pub needed: bool,

    /// ignore upgrades (comma-separated: pkg1,pkg2)
    #[arg(
        short = 'i',
        long,
        global = true,
        value_delimiter = ',',
        value_name = "PKG"
    )]
    pub ignore: Vec<String>,

    /// specify an alternate config file
    #[arg(short = 'c', long, global = true, value_name = "PATH")]
    pub config: Option<String>,

    /// specify an alternate installation root
    #[arg(long, global = true, value_name = "PATH")]
    pub root: Option<String>,

    /// enable verbose debug logging
    #[arg(short, long, global = true)]
    pub verbose: bool,

    /// preview without modifying the system
    #[arg(short = 'd', long, global = true)]
    pub dry_run: bool,

    /// emit JSON output on read commands
    #[arg(long, global = true)]
    pub json: bool,

    /// show version info
    #[arg(short = 'V', long, action = clap::ArgAction::Version)]
    pub version: Option<bool>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum Commands {
    #[command(
        alias = "t",
        help_template = "\
\x1b[36;1mhaj tui (alias: t)\x1b[0m

Usage: haj tui [OPTIONS]

Description:
  launch the interactive package manager terminal dashboard
  features stats, search, orphans cleaner, news reader, and transaction history

Options:
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Tui,

    #[command(
        aliases = ["add", "i", "a"],
        help_template = "\
\x1b[36;1mhaj install/add (aliases: i, a)\x1b[0m

Usage: haj install [OPTIONS] <packages>...

Description:
  install packages from repositories/AUR or a local package archive

Examples:
  haj add neovim
  haj add yay-bin from aur
  haj add foo --asdeps
  haj add ./foo.pkg.tar.zst

Arguments:
  <packages>...  list of packages or local archive paths to install

Options:
  -a, --aur                  restrict operations to the aur
  -r, --repo                 restrict operations to arch repositories
      --from <SOURCE>        restrict operations to 'aur' or 'repo'
  -t, --release <TARGET>     target release or repo (apt -t / repo/pkg)
      --asdeps               mark newly installed packages as dependencies
      --reinstall            reinstall already up-to-date packages
  -n, --needed               do not reinstall up-to-date packages
  -i, --ignore <IGNORE>      ignore a package upgrade (comma-separated)
  -y, --noconfirm            bypass all confirmation prompts
      --root <PATH>          specify an alternate installation root
  -v, --verbose              enable verbose debug logging
  -d, --dry-run              preview a command without modifying the system
  -h, --help                 print help"
    )]
    Install {
        /// Mark newly installed packages as dependencies
        #[arg(long)]
        asdeps: bool,
        /// Reinstall packages even when already up-to-date
        #[arg(long)]
        reinstall: bool,
        /// Target release or repository name
        #[arg(short = 't', long, value_name = "TARGET")]
        release: Option<String>,
        #[arg(required = true)]
        packages: Vec<String>,
    },

    #[command(
        aliases = ["rm", "toss", "uninstall", "delete", "drop"],
        help_template = "\
\x1b[36;1mhaj remove (aliases: rm, toss, uninstall, delete, drop)\x1b[0m

Usage: haj remove [OPTIONS] <packages>...

Description:
  remove packages along with their unneeded dependencies

Examples:
  haj rm firefox
  haj rm --purge nginx

Arguments:
  <packages>...  list of packages to remove

Options:
  -P, --purge          also delete package configuration files
  -y, --noconfirm      bypass all confirmation prompts
      --root <PATH>    specify an alternate installation root
  -v, --verbose        enable verbose debug logging
  -d, --dry-run        preview a command without modifying the system
  -h, --help           print help"
    )]
    Remove {
        /// Delete package configuration files along with packages
        #[arg(short = 'P', long)]
        purge: bool,
        #[arg(required = true)]
        packages: Vec<String>,
    },

    #[command(
        aliases = ["up", "sync", "refresh"],
        help_template = "\
\x1b[36;1mhaj update (aliases: up, sync, refresh)\x1b[0m

Usage: haj update [OPTIONS]

Description:
  synchronize package databases from remote repositories

Examples:
  haj update
  haj update -f
  haj -Syy

Options:
  -f, --force          force-refresh all package databases (pacman -Syy)
  -a, --aur            restrict operations to the aur
  -r, --repo           restrict operations to arch repositories
      --root <PATH>    specify an alternate installation root
  -v, --verbose        enable verbose debug logging
  -d, --dry-run        preview a command without modifying the system
  -h, --help           print help"
    )]
    Update {
        /// Force-refresh all package databases even if up to date
        #[arg(short = 'f', long)]
        force: bool,
    },

    #[command(
        alias = "jump",
        help_template = "\
\x1b[36;1mhaj upgrade (alias: jump)\x1b[0m

Usage: haj upgrade [OPTIONS] [packages]...

Description:
  perform a full system upgrade or upgrade specific packages (also accepts -Syu/-Syyu/-Syyuu)

Examples:
  haj upgrade
  haj -Syyu
  haj -Syyuu
  haj upgrade --full

Arguments:
  [packages]...        optional specific packages to upgrade

Options:
      --no-sync              do not sync package databases from remote mirrors
  -f, --force-sync           force-refresh all package databases (pacman -Syyu)
  -u, --allow-downgrades     allow package downgrades during sync (pacman -Syyuu/-Suu)
      --full                 allow dependency-changing dist-upgrade / distro-sync
  -t, --release <TARGET>     target release or repo for upgrade
  -a, --aur                restrict operations to the aur
  -r, --repo               restrict operations to arch repositories
      --from <SOURCE>      restrict operations to 'aur' or 'repo'
  -y, --noconfirm          bypass all confirmation prompts
      --root <PATH>        specify an alternate installation root
  -v, --verbose            enable verbose debug logging
  -d, --dry-run            preview a command without modifying the system
  -h, --help               print help"
    )]
    Upgrade {
        /// Do not sync package databases before upgrading
        #[arg(long)]
        no_sync: bool,
        /// Perform full dependency-resolving upgrade (apt dist-upgrade / dnf distro-sync)
        #[arg(long)]
        full: bool,
        /// Force-refresh all package databases (pacman -Syyu)
        #[arg(short = 'f', long = "force-sync", alias = "refresh")]
        force_sync: bool,
        /// Allow package downgrades when mirror versions are older (pacman -Syyuu / -Suu)
        #[arg(short = 'u', long = "allow-downgrades", alias = "downgrades")]
        allow_downgrades: bool,
        /// Target release or repository name
        #[arg(short = 't', long, value_name = "TARGET")]
        release: Option<String>,
        /// Optional specific packages to upgrade
        packages: Vec<String>,
    },

    #[command(
        aliases = ["s", "find"],
        help_template = "\
\x1b[36;1mhaj search (aliases: s, find)\x1b[0m

Usage: haj search [OPTIONS] <query>

Description:
  search official repositories and AUR for matching packages

Arguments:
  <query>  the search term to query

Options:
  -Q, --installed      search only locally installed packages
  -a, --aur            restrict operations to the aur
  -r, --repo           restrict operations to arch repositories
      --from <SOURCE>  restrict operations to 'aur' or 'repo'
  -v, --verbose        enable verbose debug logging
  -h, --help           print help"
    )]
    Search {
        /// Search only locally installed packages
        #[arg(short = 'Q', long)]
        installed: bool,
        query: String,
    },

    #[command(
        aliases = ["info", "about", "describe"],
        help_template = "\
\x1b[36;1mhaj show (aliases: info, about, describe)\x1b[0m

Usage: haj show [OPTIONS] <package>

Description:
  display detailed package information such as size, installation reason, and dependencies

Arguments:
  <package>  the package name to inspect

Options:
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Show { package: String },

    #[command(
        alias = "g",
        help_template = "\
\x1b[36;1mhaj group (alias: g)\x1b[0m

Usage: haj group [OPTIONS] <name>

Description:
  browse and install packages associated with a package group or meta-package

Arguments:
  <name>  the package group or meta-package name

Options:
  -y, --noconfirm  bypass all confirmation prompts
  -d, --dry-run    preview a command without modifying the system
  -v, --verbose    enable verbose debug logging
  -h, --help       print help"
    )]
    Group { name: String },

    #[command(
        alias = "ls",
        help_template = "\
\x1b[36;1mhaj list (alias: ls)\x1b[0m

Usage: haj list [OPTIONS] [filter] [target]

Description:
  list installed packages, updates, or repository contents

Examples:
  haj list explicit
  haj list updates
  haj list repo core
  haj list -q python

Arguments:
  [filter]             explicit|deps|aur|foreign|orphans|updates|repo
  [target]             repository name when filter is 'repo'

Options:
  -e, --explicit       show only packages installed explicitly
  -p, --deps           show only packages installed as dependencies
  -f, --foreign        show only foreign/AUR packages
  -q, --query <QUERY>  filter listed packages by name or description
  -v, --verbose        enable verbose debug logging
  -h, --help           print help"
    )]
    List {
        /// show only packages installed explicitly
        #[arg(short, long)]
        explicit: bool,
        /// show only packages installed as dependencies
        #[arg(short = 'p', long)]
        deps: bool,
        /// show only foreign/aur packages
        #[arg(short = 'f', long)]
        foreign: bool,
        /// filter results by substring match
        #[arg(short = 'q', long, value_name = "QUERY")]
        query: Option<String>,
        /// natural filter keyword (explicit|deps|aur|foreign|orphans|updates|repo)
        filter: Option<String>,
        /// target name when filter is 'repo'
        target: Option<String>,
    },

    #[command(
        alias = "st",
        help_template = "\
\x1b[36;1mhaj stats (alias: st)\x1b[0m

Usage: haj stats [OPTIONS]

Description:
  display system health score, disk usage, cache statistics, and package counts

Options:
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Stats,

    #[command(
        alias = "h",
        help_template = "\
\x1b[36;1mhaj history (alias: h)\x1b[0m

Usage: haj history [OPTIONS]

Description:
  show recent transaction history (installs, upgrades, removals)

Options:
  -l, --limit <LIMIT>  number of recent changes to show [default: 50]
  -v, --verbose        enable verbose debug logging
  -h, --help           print help"
    )]
    History {
        /// number of recent changes to show
        #[arg(short = 'l', long, default_value_t = 50)]
        limit: usize,
    },

    #[command(
        aliases = ["sink", "rollback"],
        help_template = "\
\x1b[36;1mhaj downgrade (aliases: sink, rollback)\x1b[0m

Usage: haj downgrade [OPTIONS] <package> [to] [version]

Description:
  downgrade an installed package using cached archives

Examples:
  haj downgrade bash
  haj downgrade bash to 5.2.026-1

Arguments:
  <package>  the package name to downgrade
  [version]  optional target version

Options:
  -y, --noconfirm      bypass all confirmation prompts
      --root <PATH>    specify an alternate installation root
  -v, --verbose        enable verbose debug logging
  -d, --dry-run        preview a command without modifying the system
  -h, --help           print help"
    )]
    Downgrade {
        /// package to downgrade
        package: String,
        /// optional target version
        version: Option<String>,
    },

    #[command(
        alias = "c",
        help_template = "\
\x1b[36;1mhaj clean (alias: c)\x1b[0m

Usage: haj clean [OPTIONS] [target]

Description:
  clean the package cache (default), orphaned dependencies, or foreign packages

Examples:
  haj clean
  haj clean cache -k 2
  haj clean orphans
  haj clean foreign

Arguments:
  [target]           optional target: 'cache' (default), 'orphans', or 'foreign'

Options:
  -k, --keep <KEEP>  number of package versions to keep in cache [default: 3]
  -P, --purge        also delete configuration files when cleaning orphans/foreign
  -y, --noconfirm    bypass all confirmation prompts
  -d, --dry-run      preview a command without modifying the system
  -v, --verbose      enable verbose debug logging
  -h, --help         print help"
    )]
    Clean {
        /// clean target ('cache' or 'orphans')
        target: Option<String>,
        /// number of package versions to keep in cache
        #[arg(short = 'k', long, default_value_t = 3)]
        keep: usize,
        /// delete package configuration files when cleaning orphans
        #[arg(short = 'P', long)]
        purge: bool,
    },

    #[command(
        aliases = ["o", "orphans", "autoremove", "prune"],
        help_template = "\
\x1b[36;1mhaj orphan (aliases: o, orphans, autoremove, prune)\x1b[0m

Usage: haj orphan [OPTIONS]

Description:
  detect and optionally remove orphaned package dependencies

Options:
  -P, --purge      also delete package configuration files
  -y, --noconfirm  bypass all confirmation prompts
  -d, --dry-run    preview a command without modifying the system
  -v, --verbose    enable verbose debug logging
  -h, --help       print help"
    )]
    Orphan {
        /// Delete configuration files along with orphaned packages
        #[arg(short = 'P', long)]
        purge: bool,
    },

    #[command(
        aliases = ["ow", "owner", "which"],
        help_template = "\
\x1b[36;1mhaj owns (aliases: ow, owner, which)\x1b[0m

Usage: haj owns [OPTIONS] <file_path>

Description:
  find which installed package owns a given file path ('haj who owns <path>')

Arguments:
  <file_path>  the file path to query (e.g. /usr/bin/bash)

Options:
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Owns { file_path: String },

    #[command(
        aliases = ["loc", "where", "find-file"],
        help_template = "\
\x1b[36;1mhaj locate (aliases: loc, where, find-file)\x1b[0m

Usage: haj locate [OPTIONS] <query>

Description:
  search remote package repositories for a file name matching the query (using pacman -F)

Arguments:
  <query>  the file name or pattern to search for

Options:
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Locate { query: String },

    #[command(
        alias = "lf",
        help_template = "\
\x1b[36;1mhaj files (alias: lf)\x1b[0m

Usage: haj files [OPTIONS] <package>

Description:
  list all files owned by an installed or remote package

Arguments:
  <package>  the name of the package

Options:
  -R, --remote   query remote repository files (pacman -Fl / apt-file list)
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Files {
        /// Query remote repository file list instead of local installed files
        #[arg(short = 'R', long)]
        remote: bool,
        package: String,
    },

    #[command(
        alias = "cl",
        help_template = "\
\x1b[36;1mhaj changelog (alias: cl)\x1b[0m

Usage: haj changelog [OPTIONS] <package>

Description:
  display package changelog entries

Arguments:
  <package>  the package name to inspect

Options:
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Changelog { package: String },

    #[command(
        aliases = ["wp", "whatprovides"],
        help_template = "\
\x1b[36;1mhaj provides (aliases: wp, whatprovides)\x1b[0m

Usage: haj provides [OPTIONS] <target>

Description:
  find packages that provide a package name, library, or virtual capability

Arguments:
  <target>  package name or capability (e.g. sh, editor)

Options:
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Provides { target: String },

    #[command(
        alias = "l",
        help_template = "\
\x1b[36;1mhaj load (alias: l)\x1b[0m

Usage: haj load [OPTIONS] <archive_path>

Description:
  install a local package archive (.pkg.tar.zst) onto the system

Arguments:
  <archive_path>  the path to the local package archive file

Options:
  -y, --noconfirm      bypass all confirmation prompts
      --root <PATH>    specify an alternate installation root
  -v, --verbose        enable verbose debug logging
  -d, --dry-run        preview a command without modifying the system
  -h, --help           print help"
    )]
    Load { archive_path: String },

    #[command(
        aliases = ["f", "download", "get"],
        help_template = "\
\x1b[36;1mhaj fetch (aliases: f, download, get)\x1b[0m

Usage: haj fetch [OPTIONS] <packages>...

Description:
  download package archives to the cache directory without installing them

Arguments:
  <packages>...  list of packages to fetch

Options:
      --root <PATH>    specify an alternate installation root
  -v, --verbose        enable verbose debug logging
  -d, --dry-run        preview a command without modifying the system
  -h, --help           print help"
    )]
    Fetch { packages: Vec<String> },

    #[command(
        alias = "m",
        help_template = "\
\x1b[36;1mhaj mark (alias: m)\x1b[0m

Usage: haj mark [OPTIONS] <package> [reason]

Description:
  set or toggle an installed package's install reason

Examples:
  haj mark bash
  haj mark bash as explicit
  haj mark bash dep

Arguments:
  <package>      the package to modify
  [reason]       optional reason: 'explicit'/'manual' or 'dep'/'deps'/'auto'

Options:
      --as-explicit  mark package as explicitly installed
      --as-deps      mark package as installed as a dependency
      --root <PATH>  specify an alternate installation root
  -v, --verbose      enable verbose debug logging
  -d, --dry-run      preview a command without modifying the system
  -h, --help         print help"
    )]
    Mark {
        package: String,
        /// optional target reason ('explicit'|'manual' or 'dep'|'deps'|'auto')
        reason: Option<String>,
        /// mark package as explicitly installed
        #[arg(long)]
        as_explicit: bool,
        /// mark package as dependency
        #[arg(long)]
        as_deps: bool,
    },

    #[command(
        aliases = ["pn", "pacnew", "merge"],
        help_template = "\
\x1b[36;1mhaj diff (aliases: pn, pacnew, merge)\x1b[0m

Usage: haj diff [OPTIONS]

Description:
  interactively search, manage, and merge .pacnew configuration files on the system

Options:
  -d, --dry-run  preview command without running pacdiff
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Diff,

    #[command(help_template = "\
\x1b[36;1mhaj verify\x1b[0m

Usage: haj verify [OPTIONS] [package]

Description:
  verify installed package file presence and integrity (pacman -Qk / dpkg --verify)

Examples:
  haj verify
  haj verify -t bash

Arguments:
  [package]  optional installed package name

Options:
  -t, --thorough  check checksums/mtimes (pacman -Qkk / debsums -s)
  -v, --verbose   enable verbose debug logging
  -h, --help      print help")]
    Verify {
        /// Check file checksums/mtimes thoroughly
        #[arg(short = 't', long)]
        thorough: bool,
        package: Option<String>,
    },

    #[command(
        alias = "repair",
        help_template = "\
\x1b[36;1mhaj fix (alias: repair)\x1b[0m

Usage: haj fix [OPTIONS]

Description:
  repair broken dependencies or missing package files

Options:
  -y, --noconfirm  bypass all confirmation prompts
  -d, --dry-run    preview repair actions without modifying the system
  -v, --verbose    enable verbose debug logging
  -h, --help       print help"
    )]
    Fix,

    #[command(help_template = "\
\x1b[36;1mhaj undo\x1b[0m

Usage: haj undo [OPTIONS] [steps]

Description:
  roll back the last N package transactions from history

Examples:
  haj undo
  haj undo 2

Arguments:
  [steps]  number of recent transactions to undo [default: 1]

Options:
  -y, --noconfirm  bypass all confirmation prompts
  -d, --dry-run    preview undo plan without modifying the system
  -v, --verbose    enable verbose debug logging
  -h, --help       print help")]
    Undo {
        /// Number of recent transactions to undo
        #[arg(default_value_t = 1)]
        steps: usize,
    },

    #[command(
        alias = "pin",
        help_template = "\
\x1b[36;1mhaj hold (alias: pin)\x1b[0m

Usage: haj hold [OPTIONS] <packages>...

Description:
  persistently hold packages back from upgrades (IgnorePkg / apt-mark hold)

Examples:
  haj hold linux mesa
  haj holds
  haj unhold linux

Arguments:
  <packages>...  one or more package names to hold

Options:
  -d, --dry-run  preview changes without modifying system files
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Hold {
        #[arg(required = true)]
        packages: Vec<String>,
    },

    #[command(
        alias = "unpin",
        help_template = "\
\x1b[36;1mhaj unhold (alias: unpin)\x1b[0m

Usage: haj unhold [OPTIONS] <packages>...

Description:
  remove persistent upgrade holds on packages

Arguments:
  <packages>...  one or more package names to unhold

Options:
  -d, --dry-run  preview changes without modifying system files
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Unhold {
        #[arg(required = true)]
        packages: Vec<String>,
    },

    #[command(
        alias = "pinned",
        help_template = "\
\x1b[36;1mhaj holds (alias: pinned)\x1b[0m

Usage: haj holds [OPTIONS]

Description:
  list persistently held/ignored packages

Options:
  -v, --verbose  enable verbose debug logging
  -h, --help     print help"
    )]
    Holds,

    #[command(
        alias = "probe",
        help_template = "\
\x1b[36;1mhaj inspect (alias: probe)\x1b[0m

Usage: haj inspect [OPTIONS] <archive>

Description:
  inspect or extract an uninstalled package archive (.pkg.tar.zst, .deb, .rpm)

Examples:
  haj inspect ./foo.pkg.tar.zst
  haj inspect -f ./foo.deb
  haj inspect -x ./out ./foo.pkg.tar.zst

Arguments:
  <archive>  path to package archive file

Options:
  -f, --files          list archive file contents
  -x, --extract <DIR>  extract archive into target directory
  -d, --dry-run        preview extraction command without executing
  -v, --verbose        enable verbose debug logging
  -h, --help           print help"
    )]
    Inspect {
        /// List archive file contents instead of metadata
        #[arg(short = 'f', long)]
        files: bool,
        /// Extract archive contents into directory
        #[arg(short = 'x', long = "extract", value_name = "DIR")]
        extract: Option<String>,
        archive: String,
    },

    #[command(
        alias = "src",
        help_template = "\
\x1b[36;1mhaj source (alias: src)\x1b[0m

Usage: haj source [OPTIONS] <package>

Description:
  download package source, install build dependencies, or compile from source

Examples:
  haj source ripgrep
  haj source --build-deps htop
  haj source --build ./pkgdir

Arguments:
  <package>  package name or local PKGBUILD directory

Options:
      --build-deps  install build dependencies (apt-get build-dep / makepkg -s)
      --build       compile/build binary package from source
  -y, --noconfirm   bypass all confirmation prompts
  -d, --dry-run     preview commands without modifying the system
  -v, --verbose     enable verbose debug logging
  -h, --help        print help"
    )]
    Source {
        /// Install build dependencies for the package
        #[arg(long)]
        build_deps: bool,
        /// Build binary package after fetching source
        #[arg(long)]
        build: bool,
        package: String,
    },

    #[command(help_template = "\
\x1b[36;1mhaj lint\x1b[0m

Usage: haj lint [OPTIONS] <target>

Description:
  run distribution package linter on a PKGBUILD or archive (namcap / lintian)

Arguments:
  <target>  path to PKGBUILD or package archive

Options:
  -d, --dry-run  preview linter command without executing
  -v, --verbose  enable verbose debug logging
  -h, --help     print help")]
    Lint { target: String },

    #[command(
        alias = "pb",
        help_template = "\
\x1b[36;1mhaj pkgbuild (alias: pb)\x1b[0m

Usage: haj pkgbuild [OPTIONS] <package>

Description:
  read and print the PKGBUILD file of a package from the AUR

Arguments:
  <package>  the package to fetch the PKGBUILD for

Options:
  -d, --dry-run  preview command without fetching
  -h, --help     print help"
    )]
    Pkgbuild { package: String },

    #[command(
        aliases = ["backup", "snapshot"],
        help_template = "\
\x1b[36;1mhaj dump (aliases: backup, snapshot)\x1b[0m

Usage: haj dump [OPTIONS] [output_path]

Description:
  export explicitly installed packages to a portable TOML manifest

Arguments:
  [output_path]  file path to write, or '-' / omit for stdout

Options:
      --no-header  omit generated metadata comment header
  -a, --aur        include only aur/external packages
  -r, --repo       include only native repository packages
  -d, --dry-run    preview file export without writing to disk
  -v, --verbose    enable verbose debug logging
  -h, --help       print help"
    )]
    Dump {
        /// Omit generated metadata comment header
        #[arg(long)]
        no_header: bool,
        /// Optional output file path ('-' or omit for stdout)
        output_path: Option<String>,
    },

    #[command(
        alias = "replay",
        help_template = "\
\x1b[36;1mhaj restore (alias: replay)\x1b[0m

Usage: haj restore [OPTIONS] <input_path>

Description:
  install missing packages from a TOML manifest generated by 'haj dump'

Arguments:
  <input_path>  manifest file path, or '-' to read from stdin

Options:
  -a, --aur        restore only [external] packages
  -r, --repo       restore only [packages] entries
  -y, --noconfirm  bypass all confirmation prompts
  -d, --dry-run    preview restore targets without modifying the system
  -v, --verbose    enable verbose debug logging
  -h, --help       print help"
    )]
    Restore {
        /// Manifest file path, or '-' to read from stdin
        input_path: String,
    },

    #[command(
        aliases = ["check", "diagnose"],
        help_template = "\
\x1b[36;1mhaj doctor (aliases: check, diagnose)\x1b[0m

Usage: haj doctor [OPTIONS]

Description:
  run read-only health diagnostics on privilege escalation, locks, sync state, and package databases

Options:
      --zero-exit  always exit 0 even when checks report problems
  -v, --verbose    enable verbose debug logging
  -h, --help       print help"
    )]
    Doctor {
        /// Always exit 0 even if checks report problems
        #[arg(long)]
        zero_exit: bool,
    },

    #[command(
        aliases = ["sh", "repl"],
        help_template = "\
\x1b[36;1mhaj shell (aliases: sh, repl)\x1b[0m

Usage: haj shell [OPTIONS]

Description:
  start an interactive command shell to run multiple haj commands in one session

Examples:
  haj shell
  printf 'stats\nlist -q bash\nexit\n' | haj shell

Options:
      --root <PATH>  inherit alternate installation root
  -c, --config <PATH>  inherit alternate package manager config
  -d, --dry-run      run shell commands in dry-run preview mode
  -v, --verbose      enable verbose debug logging
  -h, --help         print help"
    )]
    Shell,

    #[command(hide = true)]
    Completions {
        #[arg(value_enum)]
        shell: CompletionShell,
    },

    #[command(external_subcommand)]
    Interactive(Vec<String>),
}

const KNOWN_VERBS: &[&str] = &[
    "tui",
    "t",
    "install",
    "add",
    "i",
    "a",
    "remove",
    "rm",
    "toss",
    "uninstall",
    "delete",
    "drop",
    "update",
    "up",
    "sync",
    "refresh",
    "upgrade",
    "jump",
    "search",
    "s",
    "find",
    "show",
    "info",
    "about",
    "describe",
    "group",
    "g",
    "list",
    "ls",
    "stats",
    "st",
    "history",
    "h",
    "downgrade",
    "sink",
    "rollback",
    "clean",
    "c",
    "orphan",
    "o",
    "orphans",
    "autoremove",
    "prune",
    "owns",
    "ow",
    "owner",
    "which",
    "locate",
    "loc",
    "where",
    "find-file",
    "files",
    "lf",
    "load",
    "l",
    "fetch",
    "f",
    "download",
    "get",
    "mark",
    "m",
    "diff",
    "pn",
    "pacnew",
    "merge",
    "pkgbuild",
    "pb",
    "doctor",
    "check",
    "diagnose",
    "dump",
    "backup",
    "snapshot",
    "restore",
    "replay",
    "changelog",
    "cl",
    "provides",
    "wp",
    "whatprovides",
    "verify",
    "fix",
    "repair",
    "undo",
    "hold",
    "pin",
    "unhold",
    "unpin",
    "holds",
    "pinned",
    "inspect",
    "probe",
    "source",
    "src",
    "lint",
    "shell",
    "sh",
    "repl",
    "completions",
    "help",
];

fn takes_flag_value(arg: &str) -> bool {
    if arg.contains('=') {
        return false;
    }
    if matches!(
        arg,
        "-i" | "--ignore"
            | "-c"
            | "--config"
            | "--root"
            | "--from"
            | "-l"
            | "--limit"
            | "-k"
            | "--keep"
            | "-t"
            | "--release"
            | "-q"
            | "--query"
    ) {
        return true;
    }
    !arg.starts_with("--")
        && arg.starts_with('-')
        && arg.len() > 2
        && matches!(
            arg.as_bytes().last(),
            Some(b'i' | b'c' | b'l' | b'k' | b't' | b'q')
        )
}

fn expand_pacman_sync_shortcut(arg: &str) -> Option<&'static [&'static str]> {
    match arg {
        "-Sy" => Some(&["update"]),
        "-Syy" => Some(&["update", "--force"]),
        "-Su" => Some(&["upgrade", "--no-sync"]),
        "-Suu" => Some(&["upgrade", "--no-sync", "--allow-downgrades"]),
        "-Syu" => Some(&["upgrade"]),
        "-Syyu" => Some(&["upgrade", "--force-sync"]),
        "-Syuu" => Some(&["upgrade", "--allow-downgrades"]),
        "-Syyuu" => Some(&["upgrade", "--force-sync", "--allow-downgrades"]),
        _ => None,
    }
}

/// Rewrites natural English command phrases into canonical CLI tokens before Clap parsing,
/// while leaving bare `haj <interactive query>` inputs untouched.
pub fn normalize_args(raw: Vec<String>) -> Vec<String> {
    if raw.len() <= 1 {
        return raw;
    }

    let mut prefix_flags = Vec::new();
    let mut rest = Vec::new();
    let mut i = 1;
    while i < raw.len() {
        let arg = &raw[i];
        if arg == "--" {
            rest.extend_from_slice(&raw[i..]);
            break;
        }
        if let Some(expanded) = expand_pacman_sync_shortcut(arg) {
            rest.extend(expanded.iter().map(|s| (*s).to_string()));
            rest.extend_from_slice(&raw[i + 1..]);
            break;
        }
        if arg.starts_with('-') {
            prefix_flags.push(arg.clone());
            if takes_flag_value(arg) && i + 1 < raw.len() {
                i += 1;
                prefix_flags.push(raw[i].clone());
            }
            i += 1;
        } else {
            rest.extend_from_slice(&raw[i..]);
            break;
        }
    }

    if rest.is_empty() {
        return raw;
    }

    // Multi-word natural verb phrases -> canonical single verb.
    if rest.len() >= 2 && rest[0] == "who" && rest[1] == "owns" {
        rest.drain(0..2);
        rest.insert(0, "owns".to_string());
    } else if rest.len() >= 2 && rest[0] == "list" && rest[1] == "files" {
        rest.drain(0..2);
        rest.insert(0, "files".to_string());
    } else if rest.len() >= 2 && rest[0] == "list" && matches!(rest[1].as_str(), "holds" | "pinned")
    {
        rest.drain(0..2);
        rest.insert(0, "holds".to_string());
    } else if rest.len() >= 2 && matches!(rest[0].as_str(), "what" | "who") && rest[1] == "provides"
    {
        rest.drain(0..2);
        rest.insert(0, "provides".to_string());
    } else if rest.len() >= 2
        && ((rest[0] == "check" && matches!(rest[1].as_str(), "health" | "system"))
            || (rest[0] == "system" && rest[1] == "health"))
    {
        rest.drain(0..2);
        rest.insert(0, "doctor".to_string());
    } else if rest.len() >= 2
        && matches!(rest[0].as_str(), "dump" | "backup")
        && rest[1] == "packages"
    {
        rest.remove(1);
    } else if rest.len() >= 3
        && matches!(rest[0].as_str(), "restore" | "replay")
        && rest[1] == "packages"
        && rest[2] == "from"
    {
        rest.drain(1..3);
    } else if rest.len() >= 2
        && matches!(rest[0].as_str(), "restore" | "replay")
        && matches!(rest[1].as_str(), "from" | "packages")
    {
        rest.remove(1);
    }

    let verb = rest[0].as_str();
    if !KNOWN_VERBS.contains(&verb) {
        return raw;
    }

    let mut tail = Vec::new();
    let mut pos_idx = 0usize;
    let mut j = 1;
    while j < rest.len() {
        let cur = &rest[j];

        if cur == "--" {
            tail.extend_from_slice(&rest[j..]);
            break;
        }

        if let Some(expanded) = expand_pacman_sync_shortcut(cur)
            && matches!(
                verb,
                "upgrade" | "jump" | "update" | "up" | "sync" | "refresh"
            )
        {
            for &tok in &expanded[1..] {
                tail.push(tok.to_string());
            }
            j += 1;
            continue;
        }

        if cur.starts_with('-') {
            tail.push(cur.clone());
            if takes_flag_value(cur) && j + 1 < rest.len() {
                j += 1;
                tail.push(rest[j].clone());
            }
            j += 1;
            continue;
        }

        // "from aur" / "in aur" / "from repo(s)" / "in repo(s)"
        if (cur == "from" || cur == "in")
            && j + 1 < rest.len()
            && matches!(
                verb,
                "install"
                    | "add"
                    | "i"
                    | "a"
                    | "search"
                    | "s"
                    | "find"
                    | "upgrade"
                    | "jump"
                    | "update"
                    | "up"
                    | "sync"
                    | "refresh"
                    | "show"
                    | "info"
                    | "about"
                    | "describe"
                    | "pkgbuild"
                    | "pb"
            )
        {
            match rest[j + 1].as_str() {
                "aur" => {
                    tail.push("--aur".to_string());
                    j += 2;
                    continue;
                }
                "repo" | "repos" => {
                    tail.push("--repo".to_string());
                    j += 2;
                    continue;
                }
                _ => {}
            }
        }

        // "downgrade <pkg> to <ver>"
        if matches!(verb, "downgrade" | "sink" | "rollback")
            && cur == "to"
            && pos_idx == 1
            && j + 1 < rest.len()
        {
            j += 1;
            continue;
        }

        // "mark <pkg> as explicit|dep"
        if matches!(verb, "mark" | "m") && cur == "as" && pos_idx == 1 && j + 1 < rest.len() {
            j += 1;
            continue;
        }

        // "files in <pkg>" / "files of <pkg>"
        if matches!(verb, "files" | "lf")
            && (cur == "in" || cur == "of")
            && pos_idx == 0
            && j + 1 < rest.len()
        {
            j += 1;
            continue;
        }

        tail.push(cur.clone());
        pos_idx += 1;
        j += 1;
    }

    let mut out = Vec::with_capacity(1 + prefix_flags.len() + 1 + tail.len());
    out.push(raw[0].clone());
    out.extend(prefix_flags);
    out.push(rest[0].clone());
    out.extend(tail);
    out
}

/// Compact top-level `-h` summary designed to fit cleanly in a 24x80 terminal.
pub fn short_help_text() -> &'static str {
    "\
the beautiful, cross-distro package manager and tui.

Usage: \x1b[36;1mhaj\x1b[0m [OPTIONS] <COMMAND>

Core: tui (t), sync (up), jump (upgrade), add (i), rm (toss), s (find),
      show (info), ls (list), st (stats), h (history), o (orphan), c (clean)
More: group, load, fetch, downgrade (sink), owns, files, locate,
      provides, changelog, mark, hold/unhold/holds, verify, fix, undo,
      inspect, source, lint, diff, pb, doctor, dump, restore, sh, completions

Options:
  -a / -r          restrict to aur/external or native repositories
  -y, --noconfirm  bypass confirmation prompts
  -n, --needed     skip up-to-date packages
  -d, --dry-run    preview without modifying the system
      --json       emit json output on read commands
  -V, --version    show version info
  -h, --help       compact help ('--help' for full command list)

run 'haj --help', 'haj <cmd> --help', or 'man haj' for details."
}

/// Returns true for top-level `haj -h` without invoking `--help` or a subcommand first.
pub fn is_short_help_request(args: &[String]) -> bool {
    if args.len() < 2 || args.iter().any(|a| a == "--help") {
        return false;
    }
    args[1..]
        .iter()
        .take_while(|a| a.starts_with('-'))
        .any(|a| a == "-h")
}

pub fn parse_cli_from<I, S>(args: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    Cli::try_parse_from(normalize_args(args.into_iter().map(Into::into).collect()))
}

pub fn parse_cli() -> Result<Cli, clap::Error> {
    let raw: Vec<String> = std::env::args_os()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    parse_cli_from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(args: &[&str]) -> Vec<String> {
        normalize_args(args.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn test_normalize_natural_phrases() {
        assert_eq!(
            norm(&["haj", "add", "yay", "from", "aur"]),
            vec!["haj", "add", "yay", "--aur"]
        );
        assert_eq!(
            norm(&["haj", "search", "foo", "in", "repo"]),
            vec!["haj", "search", "foo", "--repo"]
        );
        assert_eq!(
            norm(&["haj", "downgrade", "bash", "to", "5.2"]),
            vec!["haj", "downgrade", "bash", "5.2"]
        );
        assert_eq!(
            norm(&["haj", "rollback", "--dry-run", "7zip", "to", "26.05"]),
            vec!["haj", "rollback", "--dry-run", "7zip", "26.05"]
        );
        assert_eq!(
            norm(&["haj", "mark", "bash", "as", "explicit"]),
            vec!["haj", "mark", "bash", "explicit"]
        );
        assert_eq!(
            norm(&["haj", "mark", "-d", "bash", "as", "dep"]),
            vec!["haj", "mark", "-d", "bash", "dep"]
        );
        assert_eq!(
            norm(&["haj", "who", "owns", "/usr/bin/bash"]),
            vec!["haj", "owns", "/usr/bin/bash"]
        );
        assert_eq!(
            norm(&["haj", "list", "files", "of", "bash"]),
            vec!["haj", "files", "bash"]
        );
        assert_eq!(
            norm(&["haj", "files", "-v", "in", "bash"]),
            vec!["haj", "files", "-v", "bash"]
        );
        assert_eq!(
            norm(&["haj", "-vc", "pacman.conf", "install", "fd", "from", "repo"]),
            vec!["haj", "-vc", "pacman.conf", "install", "fd", "--repo"]
        );
        assert_eq!(
            norm(&["haj", "install", "--", "from", "aur"]),
            vec!["haj", "install", "--", "from", "aur"]
        );
        assert_eq!(norm(&["haj", "check", "health"]), vec!["haj", "doctor"]);
        assert_eq!(norm(&["haj", "system", "health"]), vec!["haj", "doctor"]);
        assert_eq!(
            norm(&["haj", "backup", "packages", "pkgs.toml"]),
            vec!["haj", "backup", "pkgs.toml"]
        );
        assert_eq!(
            norm(&["haj", "restore", "packages", "from", "pkgs.toml"]),
            vec!["haj", "restore", "pkgs.toml"]
        );
        assert_eq!(
            norm(&["haj", "restore", "from", "-"]),
            vec!["haj", "restore", "-"]
        );
        assert_eq!(
            norm(&["haj", "what", "provides", "sh"]),
            vec!["haj", "provides", "sh"]
        );
        assert_eq!(norm(&["haj", "list", "holds"]), vec!["haj", "holds"]);
        assert_eq!(norm(&["haj", "-Syy"]), vec!["haj", "update", "--force"]);
        assert_eq!(
            norm(&["haj", "-Syyu"]),
            vec!["haj", "upgrade", "--force-sync"]
        );
        assert_eq!(
            norm(&["haj", "--dry-run", "-Syyuu"]),
            vec![
                "haj",
                "--dry-run",
                "upgrade",
                "--force-sync",
                "--allow-downgrades"
            ]
        );
        assert_eq!(
            norm(&["haj", "upgrade", "-Syyuu"]),
            vec!["haj", "upgrade", "--force-sync", "--allow-downgrades"]
        );
        assert_eq!(
            norm(&["haj", "-Suu"]),
            vec!["haj", "upgrade", "--no-sync", "--allow-downgrades"]
        );
    }

    #[test]
    fn test_bare_interactive_query_untouched() {
        assert_eq!(
            norm(&["haj", "text", "to", "speech"]),
            vec!["haj", "text", "to", "speech"]
        );
    }

    fn strip_ansi(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for n in chars.by_ref() {
                    if n == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn test_help_outputs_fit_80_columns() {
        for line in strip_ansi(short_help_text()).lines() {
            assert!(line.len() <= 80, "short -h line too wide: {line}");
        }
        assert!(short_help_text().lines().count() <= 20);

        use clap::CommandFactory;
        let long_help = Cli::command().render_long_help().to_string();
        for line in strip_ansi(&long_help).lines() {
            assert!(line.len() <= 80, "--help line exceeds 80 cols: {line}");
        }
        assert!(is_short_help_request(&["haj".into(), "-h".into()]));
        assert!(!is_short_help_request(&["haj".into(), "--help".into()]));
        assert!(!is_short_help_request(&[
            "haj".into(),
            "install".into(),
            "-h".into()
        ]));
    }

    #[test]
    fn test_completion_shell_enum_parsing() {
        assert!(matches!(
            Cli::try_parse_from(["haj", "completions", "bash"])
                .unwrap()
                .command,
            Some(Commands::Completions {
                shell: CompletionShell::Bash
            })
        ));
        assert!(matches!(
            Cli::try_parse_from(["haj", "completions", "zsh"])
                .unwrap()
                .command,
            Some(Commands::Completions {
                shell: CompletionShell::Zsh
            })
        ));
        assert!(matches!(
            Cli::try_parse_from(["haj", "completions", "fish"])
                .unwrap()
                .command,
            Some(Commands::Completions {
                shell: CompletionShell::Fish
            })
        ));
        assert!(Cli::try_parse_from(["haj", "completions", "powershell"]).is_err());
    }
}
