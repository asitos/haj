# haj v0.3.6

focuses on TUI startup responsiveness & fixed dashboard layout (#17), native repo sync in `haj upgrade` (#18), configurable `haj.toml` themes & colors (#15), accurate AUR build progress labels (#16), and regression test coverage.

## highlights & fixes

### tui responsiveness & fixed shark layout (#17)
- **single-pass alpm catalog loading:** consolidated installed, upgradable, explicit, orphan, and group collection into one `libalpm` snapshot pass (`collect_alpm_catalog` / `get_tui_local_snapshot`), removing redundant multi-second full database walks when opening `haj tui`.
- **cached startup & non-blocking background updates:** preloads cached catalog state from `~/.cache/haj/catalog.json` immediately on startup, moves blocking metadata/cache reads off the UI runtime, and decouples slow external AUR checks via incremental `apply_external_updates`.
- **non-blocking `display3d` streaming:** reads 3D shark frames with `try_send` and a 2-second first-frame timeout that falls back cleanly to static ASCII shark art instead of stalling the dashboard.
- **fixed dashboard coordinates:** pinned the shark viewport height (`shark_height_fixed = 28` with vertical centering inside the chunk) so `stats_text` and action hints never jump or get pushed down as shark art heights change.
- **regression coverage:** added `test_tui_dashboard_keeps_stats_and_display3d_fixed_in_pty` (`tests/tui_tests.rs`) and `test_dashboard_stats_and_shark_positions_stay_fixed_across_art_heights` (`src/tui/dashboard.rs`).

### `haj upgrade` repo sync without `checkupdates` (#18)
- **in-process `libalpm` scratch sync:** default `pacman` builds now sync remote repo databases into an isolated temporary scratch directory (with read-only symlinked `local` db, honoring `SigLevel`, `Usage`, `IgnorePkg`/`IgnoreGroup`, `--root`, and `--config`) — eliminating the hidden runtime dependency on `pacman-contrib` (`checkupdates`) and `fakeroot` without mutating `/var/lib/pacman/sync` prior to confirmation.
- **honest fallback in `--no-default-features` mode:** tries `checkupdates --nocolor`, falls back to scratch `fakeroot -- pacman -Sy --disable-sandbox-filesystem` (or direct `pacman -Sy` when root), and never silently falls back to unsynced `pacman -Qu` or falsely claims `system is fully up to date!` on sync failure.
- **clear CLI diagnostics:** added a sync progress spinner in `haj upgrade`, exits non-zero on mirror/db sync errors, and prints a notice when proceeding directly via atomic `pacman -Syu` if no non-root preview helper exists in minimal builds.

### `haj.toml` config, color options & preset themes (#15)
- **xdg config support:** generates `~/.config/haj/haj.toml` on first run (honoring `$XDG_CONFIG_HOME/haj/haj.toml` with legacy `config.toml` fallback and cached loading).
- **18 preset TUI themes + custom palette:** adds `[colors]` with `theme` presets (`default`, `custom`, `catppuccin-latte`, `catppuccin-frappe`, `catppuccin-macchiato`, `catppuccin-mocha`, `tokyo-night`, `tokyo-storm`, `dracula`, `nord`, `gruvbox-dark`, `gruvbox-material`, `onedark`, `everforest-dark`, `kanagawa-wave`, `kanagawa-dragon`, `solarized-dark`, `monokai`, `ayu`, `flexoki-dark`) plus commented custom color keys unlocked when `theme = "custom"`.
- **full UI & docs integration:** applies resolved theme colors across every TUI panel and documents options in `README.md` and `man/haj.1`.

### `makepkg` build phase detection (#16)
- **accurate phase labels:** distinguishes `PKGBUILD` scripts that run `build()` from those compiling inside `package()` via `classify_makepkg_phase`, showing `building & packaging <pkg>...` instead of `packaging binary...` while compilation is running.

### contributor docs & tests
- added `CONTRIBUTING.md` with coding conventions and verification commands.
- expanded test suites across `tests/tui_tests.rs`, `tests/config_tests.rs`, `tests/freshness_and_safety_tests.rs`, and backend unit tests.

## commits included

- `8220e06` fix makepkg phase label when PKGBUILD omits build() (#16)
- `7d823f0` speed up tui package loading and keep shark layout fixed (#17)
- `b1e4507` add contributing.md
- `faa08de` add tests for tui responsiveness (#17)
- `61a6113` display3d art fix (#17)
- `8a1964f` use haj.toml path with xdg fallbacks and config cache (#15)
- `4d0ac4f` add color options to haj config parser (#15)
- `e1b5299` add tui theme resolver and apply colors on dashboard (#15)
- `ada02e6` apply configurable theme colors across tui screens (#15)
- `a323e20` update config and tui integration tests for haj.toml (#15)
- `c71b998` document haj.toml path and color options in readme and manpage (#15)
- `b101efe` add theme option and commented custom hint to config (#15)
- `ab7c4ae` add btop and catppuccin preset themes to tui (#15)
- `248a7d7` update config and tui tests for theme presets (#15)
- `6a1b050` document theme presets and custom colors in readme and manpage (#15)
- `f5f5aaf` fix upgrade repo sync without checkupdates (#18)
- `10663fd` add regression tests for upgrade repo sync (#18)

## license

- licensed under `GPL-3.0-or-later` (`LICENSE`).
