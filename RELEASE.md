# haj v0.3.5

a small patch release fixing `-git` package updates and the cli spinner.

## fixes

- **`-git` updates (#12):** `haj` now checks upstream git commits for installed `-git` aur packages and shows when newer commits are ready to build, instead of reporting them as already up to date.
- **shark spinner (#13):** replaces the misaligned braille spinner with an inline ascii shark animation (`[><((*>   ]`) that stays on a single line, matches the text baseline, and cleans up properly if interrupted.
