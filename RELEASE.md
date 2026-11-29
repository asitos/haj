# haj v0.3.4

solidifies Arch/Pacman CLI, AUR, and TUI support alongside `libalpm` decoupling and pure-Rust internals ahead of full `apt` and `dnf` parity.

## pacman & aur fixes

- **atomic upgrades & partial-upgrade safety:** `haj upgrade` / `haj jump` previews updates cleanly via `checkupdates --nocolor` (falling back to `pacman -Qu`) without mutating `/var/lib/pacman/sync`, prompts before touching system databases, runs atomic `pacman -Syu` (including targeted `haj upgrade <pkg>` via `pacman -Syu <pkg>`), and uses atomic `pacman -Syu` in TUI dashboard upgrades (`u`).
- **AUR build & dependency correctness:** supports `depends_<arch>` / `makedepends_<arch>` from `.SRCINFO`, resolves recursive AUR and repo build dependencies via `pacman -T` / `pacman -Sp`, syncs cached AUR checkouts via `git fetch` + `reset --hard FETCH_HEAD`, matches exact split-package archives via `makepkg --packagelist`, resolves `PackageBase` in `haj pkgbuild` and `[v]` preview, and skips already up-to-date AUR targets cleanly when `-n` / `--needed` is set.
- **conflict & option enforcement:** wires AUR conflict metadata and virtual `provides` matching into install conflict checks, filters `--ignore` targets from native and AUR upgrades, enables the Arch Linux RSS news guard before `haj upgrade` / `haj jump`, forwards `--needed`/`--ignore`/`--root`/`--config` cleanly through `pacman -U`, and restricts local archive detection to actual package extensions.
- **parity & CLI reliability:** aligns `libalpm` and `--no-default-features` pure-CLI behavior across `repo/pkg` targets (`core/bash`), virtual provides (`sh`), `--root`/`--config` read and write scoping, `resolve_aur_cache_dir()`, exit code propagation on errors/abort, and EOF stdin handling in confirmation prompts.
- **process & lock safety:** removes the shared `/tmp/haj.lock` multi-user/read bottleneck and unsafe SIGINT `db.lck` deletion, treats `privilege_cmd = "auto"` as auto-detection, kills spawned AUR subprocesses on TUI abort, and refreshes CLI privilege tickets before `pacman -U`/`-S`.

## tui improvements

- **workflow & accuracy:** fixes multi-repo duplicate package counting in `libalpm` mode and `cli_ops` update counts, renders the initial TUI frame immediately before background refresh, streams atomic `pacman -Syu` system upgrades and AUR builds live in the transaction popup, adds dashboard (`r`) and browser (`R`) refresh plus live remote AUR search, and updates overview badges and keybind help.

## portability, footprint & packaging

- **pure-rust internals:** replaces `clap_complete`, `libc`, `toml`, and `ansi-to-tui` with local Rust modules, switches `reqwest` to `rustls-tls`, removes dead legacy `core` modules, fixes `man/haj.1` `list` flags, and updates `--from` shell completions.
- **cross-distro foundations:** includes `apt`/`dpkg` and `dnf5`/`dnf4` foundations, Nix flake outputs (`haj` and `haj-alpm`), and configurable privilege escalation (`sudo`/`doas`/`run0`/`pkexec`).

## license

- licensed under `GPL-3.0-or-later` (`LICENSE`).
