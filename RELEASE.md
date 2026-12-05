# haj v0.3.8

hotfix release fixing `pacman -U` option ordering for local archive and AUR installations on top of `v0.3.7`.

## highlights & fixes

### pacman option placement before `--`
- **keep end-of-options marker after injected flags (`7c9981a`):** `build_install_local_with_opts` passed `["-U", "--noconfirm", "--", "<path>"]` into `pacman_plan`, which previously appended `--color=never`, `--config`, `--root`, `--ask=4`, `--needed`, and `--ignore` after `"--"`. `pacman -U` treated those trailing options (starting with `--color=never`) as local archive file targets, breaking `haj load` and AUR package installation.
- **`pacman_plan` ordering & test update:** splits `base_args` at `"--"`, appends all injected flags first, and re-attaches `"--"` plus trailing targets last; updated unit test coverage in `src/backend/pacman/mod.rs`.

## commit included (since `v0.3.7`)

- `7c9981a` fix pacman flag placement before end-of-options marker

## license

- licensed under `GPL-3.0-or-later` (`LICENSE`).
