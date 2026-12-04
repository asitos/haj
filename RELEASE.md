# haj v0.3.7

hardening, reliability, cli/tui correctness, backend parity, and documentation release following the `v0.3.6` codebase audit.

## highlights & fixes

### aur, core & privilege hardening
- **path & git arg validation:** hardened AUR build directory/clone checks, git URL/flag guards, archive selection, and split package/SRCINFO parsing (`1e0ff2a`, `982e9c2`).
- **aur dependency graph & pkgbuild editor checks:** fixed diamond dependency handling so shared dependencies build without false cycle errors, handled group installs properly, and guarded editor resolution before launching PKGBUILD inspection (`982e9c2`).
- **conflict prompts, input loop & streaming:** made EOF/invalid conflict prompts default safely to abort, fixed raw input loop edge cases, bounded Arch news XML parsing, handled process wait errors, preserved multibyte UTF-8 across `\r`/`\n` streams, and reused shared privilege helpers (`4b23501`, `5b545a8`).
- **downgrades, conflicts & alpm config:** improved cached split-package downgrade scanning, Arch vercmp/conflict matching, and `alpm.conf` `SigLevel`/`Usage` handling (`84e22d0`).

### cli flags, completions & config safety
- **flag precedence & dry-run safety:** CLI flags (`--repo`, `--aur`, `--from`) properly override `haj.toml` defaults while rejecting conflicting combinations; `--dry-run` no longer writes a default `haj.toml` side-effect; command errors surface accurately (`cc2c1fb`).
- **argument normalization & shell completions:** improved natural-language phrase normalization, 80-column help formatting, and `bash`/`zsh`/`fish` completion scripts (`2c6aac6`).

### tui responsiveness, safety & polish
- **utf-8 panic & html/xml parsing fixes:** prevented UTF-8 slice panics during news search highlighting and improved nested `div`/entity decoding in Arch news fetching (`769acf5`).
- **modal popups, root preservation & terminal cleanup:** removed dead command palette code, deduplicated popup/clipboard/news helpers, preserved `--root`/`--config` across TUI actions, fixed global `?` help, fixed gerund prompts (`removing`/`upgrading`), prevented auto-closing transaction failure popups, and guaranteed raw terminal teardown on exit, Drop, panic, or `SIGINT` (`983f161`).
- **runtime polling, signal escalation & debouncing:** moved blocking crossterm event polling off Tokio worker threads, only armed 45s privilege keepalive after authenticated privileged actions, scoped child signal escalation properly, debounced AUR searches, isolated temp art dirs (`haj-art-{pid}`), and persisted fetched news bodies asynchronously (`9effa11`).
- **stats height, browser cache, groups & fast exit:** fixed stats panel geometry, cached per-package TUI browser state cleanly, scoped catalog cache keys by `--root`/`--config`, aborted `display3d` child cleanup cleanly on quit, parallelized `pacman` CLI snapshot queries, and avoided blocking TUI quit shutdown on background read-only queries (`5d8fbe2`, `a4e8ac1`).

### pacman cli fallback & wip apt/dnf parity
- **pacman `cli_ops` & `alpm` parity:** brought `--no-default-features` CLI fallback into closer parity with `libalpm` queries (`owns_file`, `list_files`, `get_all_packages`), fixed `alpm_ops` file query behavior, and kept blocking queries off the async executor (`6579c4e`).
- **experimental `apt` & `dnf` hardening (still wip):** fixed `--root`/`--config`/option propagation, installed package counting, error checks, and `dpkg`/`apt`/`dnf4`/`dnf5` parser edge cases (`72cc0d2`, `7dfdf45`). Note: `apt` and `dnf` backends remain work-in-progress / experimental (`b4ae357`).

### ci, docker, release scripts, docs & assets
- **build & release infra:** fixed `Dockerfile`, GitHub Actions (`ci.yml`, `release.yml`, `publish-repo.yml`), and release bundling scripts (`0d723cb`).
- **docs & assets:** updated demo GIFs in `assets/`, documented supported archive extensions, `diff_prog`/`DIFFPROG`, and completion tarball extraction in `README.md` and `man/haj.1`, and clarified that `apt`/`dnf` backends are still wip (`3b155b7`, `c93124f`, `36d5714`, `9bea489`, `b4ae357`).

## commits included (since `v0.3.6`)

- `3b155b7` update assets (tui demo gif)
- `c93124f` use haj v0.3.6 for assets (tui gif)
- `36d5714` use haj v0.3.6 for assets (cli gif)
- `1e0ff2a` harden aur path and git argument validation
- `4b23501` fix conflict prompt default, raw input loop, and news parser bounds
- `5b545a8` fix process wait failure handling, utf8 streaming, and priv helper reuse
- `769acf5` fix utf8 panic and parsing bugs in news view and fetcher
- `cc2c1fb` fix cli flag precedence, dry-run config, and error surfacing
- `982e9c2` fix aur diamond dependencies, group installs, and pkgbuild editor check
- `84e22d0` fix downgrade cache handling, conflicts matching, and alpm config
- `2c6aac6` fix cli arg normalization, help text, and shell completions
- `983f161` clean dead tui code and fix modal popups, root preservation, and terminal teardown
- `9effa11` fix tui runtime polling, signal escalation, debounce, and temp files
- `5d8fbe2` fix tui stats height, browser cache, group favorites, and root catalog key
- `72cc0d2` fix apt and dnf root propagation, opts, installed counts, and error checks
- `7dfdf45` fix apt and dnf parser edge cases and format handling
- `6579c4e` fix pacman cli_ops parity, alpm file queries, and blocking async calls
- `0d723cb` fix dockerfile, ci workflows, and release scripts
- `9bea489` update docs and man page for archive formats, diff_prog, and completions
- `a4e8ac1` fix tui exit delay and parallelize pacman cli snapshot queries
- `b4ae357` mark apt and dnf backends as wip in readme

## license

- licensed under `GPL-3.0-or-later` (`LICENSE`).
