# haj v0.3.9

pacman, aur, cli/tui stability, and rust msrv `1.88.0` release preparing the codebase before apt-focused `0.4.0`.

## highlights & fixes

### rust msrv `1.88.0` & ci/packaging enforcement
- **fix `rustc < 1.95` build failure (`E0658`, `48e64af`):** replaced the experimental `if ... && let` match guard in `src/commands.rs` that failed on `rustc 1.92.0` (`#51114`) and lowered MSRV to `1.88.0`.
- **msrv & lint gates (`33f04e1`, `3f55239`, `55df978`):** enforced `clippy::incompatible_msrv` across default and `--no-default-features`, added `msrv` (`1.88.0`) check jobs to CI and release workflows (verified locally against `rust:1.88.0`), documented build requirements in `README.md`, and added `pkgconf` to AUR `makedepends` for clean non-`base-devel` chroots.

### pacman & sync freshness hardening
- **missing/uninitialized repo db sync prompt (`316b2c6`):** detects missing local sync databases or configured repos without synced `.db` files and prompts to run `pacman -Sy` before query/install commands fail.
- **versioned conflicts & virtual `provides` parity (`05cc56c`):** evaluates version constraints (`<`, `<=`, `=`, `>=`, `>`) and `provides` entries symmetrically in both `libalpm` and `--no-default-features` (`cli_ops`) conflict checks, and skips group hijack in `resolve_sync_target`.
- **updates, locale filtering, `locate`, & `cli_ops` fixes (`444ef6d`):** forces `LC_ALL=C` on `pacman -Qu`/`-F`, surfaces real update/AUR RPC errors with 15s request timeout, preserves `locate_empty_hint` when `.files` DBs are absent, stops counting locally-newer `[installed: ...]` packages as upgrades in `-Sl`, and fixes `list_group_or_meta` `-Sgq` exit `1` fallback to `-Si` meta-packages.
- **search, `owns`, & meta-package parity (`09700c4`):** includes package descriptions in both `alpm_ops` and `cli_ops` native search, resolves virtual `provides` members in meta-packages, tolerates `warning:`-only stderr in `pacman_lines`, and fixes `alpm_ops::owns_file` for `$PATH` binaries, symlinks, and `--root`.
- **`IgnorePkg`, `CacheDir`, & history actions (`8f62ca7`, `c8129a2`):** filters external/AUR updates against `pacman.conf` `IgnorePkg` globs, honors configured `CacheDir` in `downgrade` and `paccache`, and parses `[ALPM] reinstalled` and `downgraded` lines in CLI and TUI history.

### aur, cli & tui fixes
- **aur split packages, versioned deps, virtual `provides`, & path forwarding (`4be43ff`):** avoids intra-`pkgbase` dependency cycles/rebuilds while installing built sibling archives from `makepkg --packagelist`, preserves version constraints during `pacman -T` rechecks, resolves virtual `provides` AUR deps via `by=provides`, and forwards `--root`/`--config` into `aur` subprocesses.
- **piped stdin & sigint cursor restore (`80004a9`):** avoids enabling terminal raw mode on non-TTY/piped stdin prompts and restores spinner cursor visibility on `Ctrl+C`.
- **tui exit, refresh, scroll, selection & long aur sudo re-auth (`771edec`, `c8129a2`, `dfc88fb`):** `Ctrl+C` exits cleanly everywhere, `StateRefreshed`/`AurResultsLoaded` reloads browser details, `AllVisible` resets on confirm/cancel, external AUR selections persist across queries, tab switches reset/clamp detail scroll, `--root`/`--config` forward into TUI AUR builds, and expired privilege tickets trigger interactive TUI re-authentication before privileged pacman steps instead of failing with `Stdio::null()`.

## commits included (since `v0.3.8`)

- `48e64af` lower rust msrv to 1.88.0 and replace if-let match guard
- `33f04e1` enforce msrv check and clippy lint in ci and release workflows
- `55df978` document rust and system build requirements in readme
- `316b2c6` prompt to sync when configured or missing pacman dbs are absent
- `80004a9` respect piped stdin in prompts and restore spinner cursor on sigint
- `771edec` fix tui ctrl-c exit, refresh reload, all-visible reset, and aur queue tracking
- `05cc56c` evaluate versioned conflicts and sync cli_ops conflict parity
- `444ef6d` fix update error checks, locale filtering, locate hints, and cli_ops parity
- `4be43ff` fix aur split packages, versioned deps, provides resolution, and root/config paths
- `09700c4` match descriptions in pacman search and fix owns_file and meta parity
- `8f62ca7` respect pacman.conf ignorepkg and cachedir in aur updates, downgrade, and clean
- `c8129a2` forward root and config into tui aur builds and parse downgraded history
- `3f55239` enforce rust msrv check in release workflow
- `dfc88fb` re-authenticate expired privilege tickets during tui aur builds

## license

- licensed under `GPL-3.0-or-later` (`LICENSE`).
