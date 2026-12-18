# --- HELPER FUNCTIONS FOR DYNAMIC COMPLETIONS ---

function __fish_haj_installed_packages
    if type -q pacman
        pacman -Q 2>/dev/null | string replace ' ' \t
    else if type -q dpkg-query
        dpkg-query -W -f='${Package}\t${Version}\n' 2>/dev/null
    else if type -q rpm
        rpm -qa --qf '%{NAME}\t%{VERSION}-%{RELEASE}\n' 2>/dev/null
    end
end

function __fish_haj_repo_packages
    if type -q pacman
        pacman -Sl 2>/dev/null | awk '{print $2 "\t" $1 " " $3}'
    else if type -q apt-cache
        apt-cache pkgnames 2>/dev/null | string replace -r -- '$' '\tapt'
    else if type -q dnf5
        dnf5 -C -q repoquery --qf '%{name}\t%{reponame}\n' 2>/dev/null
    else if type -q dnf
        dnf -C -q repoquery --qf '%{name}\t%{reponame}\n' 2>/dev/null
    end
end

function __fish_haj_groups
    if type -q pacman
        pacman -Sg 2>/dev/null | awk '{print $1 "\tGroup"}' | sort -u
    else if type -q dnf5
        dnf5 -C -q group list 2>/dev/null | awk 'NR>1 {print $1 "\tGroup"}' | sort -u
    else if type -q dnf
        dnf -C -q group list --ids 2>/dev/null | sed -n 's/.*(\([^)]*\)).*/\1\tGroup/p' | sort -u
    end
end

function __fish_haj_downgrades
    begin
        ls /var/cache/pacman/pkg/ 2>/dev/null | string match -r '\.pkg\.tar\.(zst|xz|gz|bz2|lz4|lzo)$' | string replace -r -- '-[^-]+-[^-]+-[^-]+\.pkg\.tar\..*$' '\tcached'
        ls ~/.cache/haj/aur/ 2>/dev/null | string replace -r -- '$' '\tAUR cache'
        find /var/cache/apt/archives -maxdepth 1 -type f -name '*.deb' 2>/dev/null | xargs -r -n1 basename | string replace -r -- '_[^_]+_[^_]+\.deb$' '\tapt cache'
        find /var/cache/libdnf5 /var/cache/dnf -type f -name '*.rpm' 2>/dev/null | xargs -r -n1 basename | string replace -r -- '-[^-]+-[^-]+\.[^.]+\.rpm$' '\tdnf cache'
    end | sort -u
end

function __fish_haj_needs_command
    set -l cmd (commandline -opc)
    if [ (count $cmd) -eq 1 ]
        return 0
    end
    return 1
end


# --- GENERAL SETUP ---

# Disable default file completions
complete -c haj -e
complete -c haj -f


# --- GLOBAL OPTIONS ---

complete -c haj -s a -l aur -d 'restrict operations to the aur'
complete -c haj -s r -l repo -d 'restrict operations to arch repositories'
complete -c haj -l from -x -a 'aur repo' -d 'restrict source'
complete -c haj -s y -l noconfirm -d 'bypass all confirmation prompts'
complete -c haj -s n -l needed -d 'do not reinstall up-to-date packages'
complete -c haj -s i -l ignore -d 'ignore a package upgrade (comma-separated)'
complete -c haj -s c -l config -r -d 'specify an alternate pacman config file'
complete -c haj -l root -r -d 'specify an alternate installation root'
complete -c haj -s v -l verbose -d 'enable verbose debug logging'
complete -c haj -s d -l dry-run -d 'preview a command without modifying the system'
complete -c haj -l json -d 'emit JSON output on read commands'
complete -c haj -s V -l version -d 'show version info'
complete -c haj -s h -l help -d 'display help message'


# --- SUBCOMMANDS ---

complete -c haj -n '__fish_haj_needs_command' -a 'tui' -d 'launch interactive package manager dashboard'
complete -c haj -n '__fish_haj_needs_command' -a 'update' -d 'synchronize remote repositories'
complete -c haj -n '__fish_haj_needs_command' -a 'jump' -d 'full system upgrade'
complete -c haj -n '__fish_haj_needs_command' -a 'install add' -d 'install one or more packages'
complete -c haj -n '__fish_haj_needs_command' -a 'remove uninstall drop' -d 'remove packages & unneeded dependencies'
complete -c haj -n '__fish_haj_needs_command' -a 'search' -d 'search remote repositories'
complete -c haj -n '__fish_haj_needs_command' -a 'show' -d 'show detailed package information'
complete -c haj -n '__fish_haj_needs_command' -a 'group' -d 'browse and install package groups'
complete -c haj -n '__fish_haj_needs_command' -a 'list' -d 'list installed packages'
complete -c haj -n '__fish_haj_needs_command' -a 'stats' -d 'show system health statistics'
complete -c haj -n '__fish_haj_needs_command' -a 'load' -d 'install a local package archive'
complete -c haj -n '__fish_haj_needs_command' -a 'fetch' -d 'download a package without installing'
complete -c haj -n '__fish_haj_needs_command' -a 'downgrade' -d 'downgrade an installed package'
complete -c haj -n '__fish_haj_needs_command' -a 'owns' -d 'find which installed package owns a file'
complete -c haj -n '__fish_haj_needs_command' -a 'files' -d 'list files installed by a package'
complete -c haj -n '__fish_haj_needs_command' -a 'locate' -d 'search repositories for a file'
complete -c haj -n '__fish_haj_needs_command' -a 'history' -d 'show recent package changes'
complete -c haj -n '__fish_haj_needs_command' -a 'orphan' -d 'detect orphaned dependencies'
complete -c haj -n '__fish_haj_needs_command' -a 'clean' -d 'clean the package cache'
complete -c haj -n '__fish_haj_needs_command' -a 'mark' -d 'change a package install reason'
complete -c haj -n '__fish_haj_needs_command' -a 'diff' -d 'interactively manage and merge .pacnew files'
complete -c haj -n '__fish_haj_needs_command' -a 'pkgbuild' -d 'read and print the PKGBUILD file of a package from the AUR'
complete -c haj -n '__fish_haj_needs_command' -a 'doctor check diagnose' -d 'run system and backend health diagnostics'
complete -c haj -n '__fish_haj_needs_command' -a 'dump backup snapshot' -d 'export explicitly installed packages to TOML'
complete -c haj -n '__fish_haj_needs_command' -a 'restore replay' -d 'install missing packages from a TOML manifest'
complete -c haj -n '__fish_haj_needs_command' -a 'changelog cl' -d 'display package changelog entries'
complete -c haj -n '__fish_haj_needs_command' -a 'provides wp whatprovides' -d 'find packages providing a capability'
complete -c haj -n '__fish_haj_needs_command' -a 'verify' -d 'verify installed package files'
complete -c haj -n '__fish_haj_needs_command' -a 'fix repair' -d 'repair broken dependencies or missing files'
complete -c haj -n '__fish_haj_needs_command' -a 'undo' -d 'roll back recent package transactions'
complete -c haj -n '__fish_haj_needs_command' -a 'hold pin' -d 'persistently hold packages from upgrades'
complete -c haj -n '__fish_haj_needs_command' -a 'unhold unpin' -d 'remove persistent upgrade holds'
complete -c haj -n '__fish_haj_needs_command' -a 'holds pinned' -d 'list persistently held packages'
complete -c haj -n '__fish_haj_needs_command' -a 'inspect probe' -d 'inspect or extract package archive'
complete -c haj -n '__fish_haj_needs_command' -a 'source src' -d 'fetch or build package source'
complete -c haj -n '__fish_haj_needs_command' -a 'lint' -d 'run distribution package linter'
complete -c haj -n '__fish_haj_needs_command' -a 'shell sh repl' -d 'launch interactive CLI command shell'


# --- DYNAMIC COMPLETIONS ---

complete -c haj -n '__fish_seen_subcommand_from install add i a fetch f download get pkgbuild pb hold pin source src' -f -a '(__fish_haj_repo_packages)'
complete -c haj -n '__fish_seen_subcommand_from remove rm toss uninstall delete drop mark m show info about describe files lf changelog cl verify unhold unpin' -f -a '(__fish_haj_installed_packages)'
complete -c haj -n '__fish_seen_subcommand_from downgrade sink rollback' -f -a '(__fish_haj_downgrades)'
complete -c haj -n '__fish_seen_subcommand_from group g' -f -a '(__fish_haj_groups)'
complete -c haj -n '__fish_seen_subcommand_from load l' -f -a '(__fish_complete_suffix pkg.tar.zst; __fish_complete_suffix pkg.tar.xz; __fish_complete_suffix pkg.tar.gz; __fish_complete_suffix pkg.tar.bz2; __fish_complete_suffix pkg.tar.lz4; __fish_complete_suffix pkg.tar.lzo; __fish_complete_suffix pkg.tar; __fish_complete_suffix deb; __fish_complete_suffix rpm)'
complete -c haj -n '__fish_seen_subcommand_from owns ow' -F
complete -c haj -n '__fish_seen_subcommand_from dump backup snapshot restore replay' -F


# --- COMMAND-SPECIFIC OPTIONS ---

complete -c haj -n '__fish_seen_subcommand_from list ls' -s e -l explicit -d 'show only explicitly installed packages'
complete -c haj -n '__fish_seen_subcommand_from list ls' -s p -l deps -d 'show only dependencies'
complete -c haj -n '__fish_seen_subcommand_from list ls' -s f -l foreign -d 'show only foreign/aur packages'
complete -c haj -n '__fish_seen_subcommand_from clean c' -s k -l keep -d 'number of package versions to keep'
complete -c haj -n '__fish_seen_subcommand_from history h' -s l -l limit -d 'number of recent changes to show'
complete -c haj -n '__fish_seen_subcommand_from upgrade jump' -l no-sync -d 'do not sync remote repositories first'
complete -c haj -n '__fish_seen_subcommand_from upgrade jump' -s f -l force-sync -d 'force-refresh all package databases (-Syyu)'
complete -c haj -n '__fish_seen_subcommand_from upgrade jump' -s u -l allow-downgrades -d 'allow mirror downgrades (-Syyuu/-Suu)'
complete -c haj -n '__fish_seen_subcommand_from upgrade jump' -l full -d 'allow dependency-changing upgrade'
complete -c haj -n '__fish_seen_subcommand_from update up sync refresh' -s f -l force -d 'force-refresh all package databases (-Syy)'
complete -c haj -n '__fish_seen_subcommand_from doctor check diagnose' -l zero-exit -d 'always exit 0 even when checks report problems'
complete -c haj -n '__fish_seen_subcommand_from dump backup snapshot' -l no-header -d 'omit generated metadata comment header'
