# haj v0.4.0

cross-distro APT/Ubuntu support, portable default builds, TUI performance & modal streaming, diagnostics/snapshots, and full Pacman Rosetta CLI parity across pacman and apt.

## highlights

### apt / ubuntu 25.04 support & portable default build
- **portable cli-first build (`e86f1e0`, `03f9611`, `08b967e`, `44ba015`):** `libalpm` bindings moved behind opt-in `--features pacman` so `cargo build --locked` and `./install.sh` build cleanly out of the box on Debian, Ubuntu, and Fedora without Arch system libraries.
- **apt backend parity & live streaming (`3215b45`, `eb82542`, `d2c4300`, `a84d525`, `6ed2225`, `be94bb8`, `89960e3`, `b93b6c0`):** searches package descriptions and populates candidate versions via `apt-cache policy`, deduplicates `required_by`, strips `(..., automatic)` history markers, resolves `/bin` usrmerge & symlink paths in `owns`, rejects mismatched archive types with clear hints, guards against the Linux Mint `apt` Python wrapper (`17852b9`), and streams live APT PTY progress inside the TUI transaction modal.
- **apt transaction correctness (`8f423b2`, `95e337f`, `8dcf688`, `a5f8220`, `0f92663`, `93277d3`, `6df9705`):** honors `--needed` (`--no-upgrade`), scans cached `.deb` archives for `downgrade`, fixes `list -f` foreign detection (`apt-cache policy`) & `lists` freshness prompts, includes `--with-new-pkgs` in upgrades/update counts, removes unused deps on `remove` (`--auto-remove`), clarifies `clean -k` autoclean semantics and uninitialized `--root` diagnostics.

### tui speed, safety & modal polish
- **faster catalog & responsive browser (`40ec6c7`, `98cbc72`, `72c084e`):** faster single-pass `dumpavail` parsing, index-based filter views avoiding full-catalog clones, coalesced UI events, and debounced details loading.
- **modal & dashboard polish (`c39dc5d`, `1f63d59`):** rounded transaction/confirm modals with status headers and log tailing, plus hiding Arch news and package-group tabs when running on APT.

### diagnostics, snapshots, json & pacman rosetta parity
- **health, snapshots, diff summary & json (`c16307c`, `904444d`, `ef299f0`, `2365cc2`, `b28eda5`, `10a261c`, `697e7bc`, `34d2277`):**
  - `haj doctor` (`--zero-exit`) for privilege, DB lock, index freshness, and backend audit/dep checks (`dpkg --audit` / `apt-get check` / `pacman -Dk`).
  - `haj dump` / `haj restore` portable TOML package manifests (`-` stdin/stdout).
  - Post-transaction package inventory diff summary after mutations.
  - Global `--json` machine-readable output across read commands.
- **pacman rosetta coverage (`740c765`, `506f5f8`, `aabb5f7`, `cc66095`, `efa2c0b`, `fafa235`, `9f86c60`, `18b4083`):**
  - `--purge` (`remove`/`orphan`/`clean`), `upgrade --full` (`dist-upgrade`/`distro-sync`), `install --asdeps` / `--reinstall` / `-t --release`.
  - `clean foreign` and interactive `haj shell` (`sh`/`repl`).
  - `files -R` (remote file lists), `changelog`, `search -Q` (local-only), `list -q` and `list repo <name>`.
  - `provides` (`what provides <cap>`) plus `provides` / `conflicts` / `replaces` in `haj show`.
  - `verify [-t]`, `fix`, and transaction-grouped `undo [steps]`.
  - Persistent `hold` / `unhold` / `holds` (`IgnorePkg`, `apt-mark hold`, `dnf.conf exclude`).
  - `inspect [-f] [-x <dir>]`, `source [--build-deps] [--build]`, and `lint`.
- **`-Syyu` & `-Syyuu` sync/downgrade upgrades (`9188bbd`, `725f78b`, `9e36eda`):**
  - Added `-f/--force` (`update -f`), `-f/--force-sync`, and `-u/--allow-downgrades` (`upgrade`) plus pacman shortcuts `-Syy`, `-Syu`, `-Syyu`, `-Syuu`, `-Syyuu`, and `-Suu`.
  - Updated CLI `--help` / `-h`, [man/haj.1](man/haj.1), shell completions, and [README.md](README.md) with all new commands and examples.
- **ubuntu live smoke fixes (`181e146`, `fc92f7b`, `3e3e1e1`):** fixed piped `Broken pipe` panics in `print_or_page`, skipped stale-index warnings on local `search -Q`, cleaned duplicate path formatting in `dpkg --verify`, and made hold CLI tests distro-portable.

## commits included (since `v0.3.9`)

- `e86f1e0` make default cargo build portable without libalpm
- `03f9611` update docs for opt-in pacman feature
- `08b967e` mock pacman in freshness tests for non-arch hosts
- `3215b45` strip automatic marker and normalize spacing in apt history
- `eb82542` deduplicate required_by entries in apt show
- `d2c4300` search descriptions and multi-word terms in apt search
- `a84d525` populate candidate versions in apt search via policy
- `44ba015` fix install.sh sudo check for existing dirs and guard rust msrv
- `6ed2225` auto-prefix ./ for bare local .deb paths in apt
- `be94bb8` validate local package archive formats for install and load
- `40ec6c7` speed up apt dumpavail parsing and trim details queries
- `98cbc72` index filtered packages instead of cloning full catalog
- `72c084e` coalesce tui events and debounce browser details loading
- `89960e3` resolve usrmerge and symlink paths in apt owns lookup
- `c39dc5d` polish tui transaction and confirm modals with rounded chrome and log tailing
- `b93b6c0` stream live apt pty output and progress in tui modal
- `8f423b2` honor --needed in apt installs and warn on unsupported --ignore
- `95e337f` scan cached deb archives and allow local downgrades in apt
- `8dcf688` fix apt foreign filter, cli guards, and list freshness check
- `17852b9` guard apt backend against linux mint apt wrapper
- `c16307c` add doctor command for system and backend health diagnostics
- `904444d` add dump and restore commands for package snapshots
- `ef299f0` print post-transaction package diff summary after mutations
- `2365cc2` add global --json output for read commands
- `b28eda5` document new commands and json flag in cli help
- `10a261c` expand man page for doctor, dump, restore, json, and natural phrases
- `697e7bc` update shell completions and tests for doctor, dump, restore, and json
- `34d2277` fix libalpm snapshot test setup in features_tests
- `a5f8220` include --with-new-pkgs in apt upgrades and update checks
- `0f92663` pass --auto-remove in apt remove and generalize remove help text
- `93277d3` clarify apt clean -k autoclean behavior when keep > 0
- `6df9705` clarify apt error and doctor output for uninitialized --root dirs
- `1f63d59` hide news and groups dashboard tabs on apt backend
- `740c765` add --purge flag to remove, orphan, and clean commands
- `506f5f8` add --full upgrade and --asdeps, --reinstall, --release install options
- `aabb5f7` add clean foreign sweep and interactive haj shell
- `cc66095` add remote files, changelog, local search, and repo list filters
- `efa2c0b` add provides command and show provides, conflicts, and replaces
- `fafa235` add verify, fix, and undo commands
- `9f86c60` add hold, unhold, and holds commands
- `18b4083` add inspect, source, and lint commands
- `7ba32fa` update help text and cli tests for new commands
- `f1653d7` update manpage and shell completions for new commands
- `30592af` document new rosetta commands and flags in readme
- `181e146` make hold cli test portable across distros with mock pacman
- `fc92f7b` fix broken-pipe panic in print_or_page and skip freshness check on search -Q
- `3e3e1e1` avoid repeating path in dpkg --verify output
- `9188bbd` add -Syyu and -Syyuu force-sync and downgrade upgrade support
- `725f78b` document -Syyu and -Syyuu upgrade flags across man, completions, and readme
- `9e36eda` add full command usage and examples to help and manpage
- `910fe19` format source files with cargo fmt
- `92c1d0a` update apt support status in readme
- `9fc8248` bump version to 0.4.0

## license

- licensed under `GPL-3.0-or-later` (`LICENSE`).
