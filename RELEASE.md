# haj v0.3.4

finalizes Arch/Pacman CLI + AUR + TUI stability, portability, and dependency decoupling ahead of full apt and dnf backend parity.

## pacman & aur fixes

- **AUR build correctness:** supports `depends_<arch>` / `makedepends_<arch>` from `.SRCINFO`, resolves recursive AUR and repo build dependencies via `pacman -T`/`pacman -Sp`, syncs existing AUR checkouts via `git fetch` + `reset --hard FETCH_HEAD`, selects exact split-package archives via `makepkg --packagelist` matching, and resolves `PackageBase` in `haj pkgbuild` and `[v]` PKGBUILD inspection.
- **conflict & upgrade safety:** wires AUR conflict metadata and virtual `provides` matching into install conflict checks, filters `--ignore` targets from both native and AUR upgrades, enables the Arch Linux RSS news guard before `haj upgrade`/`haj jump`, restricts local archive detection to actual package extensions, and removes unsafe SIGINT deletion of `/var/lib/pacman/db.lck`.
- **parity & CLI reliability:** aligns `libalpm` and `--no-default-features` pure-CLI behavior across `repo/pkg` targets, virtual provides, `--root`/`--config` read/write scoping, `resolve_aur_cache_dir()`, exit code propagation on errors/abort, and EOF stdin handling in confirmation prompts.
- **process & lock safety:** removes the shared `/tmp/haj.lock` bottleneck, treats `privilege_cmd = "auto"` cleanly as auto-detection, kills spawned AUR subprocesses on TUI abort, and refreshes CLI privilege tickets before final `pacman -U`/`-S` installation.

## tui improvements

- **workflow & accuracy:** fixes multi-repo duplicate package counting in `libalpm` mode and `cli_ops` update counts, renders the initial TUI frame immediately before background refresh, streams native system upgrades (`-Sy` + `-Su`) and AUR builds cleanly in the transaction popup, adds dashboard (`r`) and browser (`R`) manual refresh plus live remote AUR search, and updates overview badges and keybind help.

## portability & footprint

- **pure-rust internals:** replaces `clap_complete`, `libc`, `toml`, and `ansi-to-tui` with focused local Rust modules, switches `reqwest` to `rustls-tls`, and adds multi-distro foundations (`apt`/`dpkg`, `dnf5`/`dnf4`, cross-distro completions, configurable privilege escalation).

## license

- licensed under `GPL-3.0-or-later` (`LICENSE`).
