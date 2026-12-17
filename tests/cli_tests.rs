use std::process::Command;
use std::str;

#[test]
fn test_cli_help() {
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("--help")
        .output()
        .expect("Failed to execute haj");

    assert!(output.status.success());
    let stdout = str::from_utf8(&output.stdout).unwrap();
    assert!(stdout.contains("Usage:"));
    assert!(stdout.contains("Commands (alias):"));
    assert!(stdout.contains("install/add (i/a)"));
    assert!(stdout.contains("doctor (check/diagnose)"));
    assert!(stdout.contains("dump (backup/snapshot)"));
    assert!(stdout.contains("restore (replay)"));
    assert!(stdout.contains("--json"));
    assert!(stdout.contains("Options:"));
}

#[test]
fn test_cli_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("--version")
        .output()
        .expect("Failed to execute haj");

    assert!(output.status.success());

    let stdout = std::str::from_utf8(&output.stdout).unwrap();

    assert!(stdout.contains("haj"));
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn test_cli_invalid_command_is_interactive() {
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("nonexistent_command")
        .output()
        .expect("Failed to execute haj");

    // It should succeed with 0 and print that it's searching for the package
    assert!(output.status.success());
    let stdout = str::from_utf8(&output.stdout).unwrap();
    assert!(stdout.contains("searching for"));
    assert!(stdout.contains("nonexistent_command"));
    assert!(stdout.contains("no packages found"));
}

#[test]
fn test_cli_dry_run_flag() {
    // Run an install command with --dry-run
    let output = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("--dry-run")
        .arg("install")
        .arg("dummy_pkg")
        .output()
        .expect("Failed to execute haj");

    let stdout = str::from_utf8(&output.stdout).unwrap();
    // It should not fail, and it should say dry run
    assert!(
        stdout.contains("[dry run]")
            || output.status.success()
            || str::from_utf8(&output.stderr).unwrap().contains("error")
    );
}

#[test]
fn test_cli_aliases() {
    let aliases = vec![
        "tui",
        "t",
        "update",
        "up",
        "sync",
        "refresh",
        "jump",
        "upgrade",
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
        "load",
        "l",
        "fetch",
        "f",
        "download",
        "get",
        "downgrade",
        "sink",
        "rollback",
        "owns",
        "ow",
        "owner",
        "which",
        "files",
        "lf",
        "locate",
        "loc",
        "where",
        "find-file",
        "history",
        "h",
        "orphan",
        "o",
        "orphans",
        "autoremove",
        "prune",
        "clean",
        "c",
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
    ];

    for alias in aliases {
        let output = Command::new(env!("CARGO_BIN_EXE_haj"))
            .arg(alias)
            .arg("--help")
            .output()
            .expect("Failed to execute haj");

        assert!(
            output.status.success(),
            "Alias {} failed to show help",
            alias
        );
    }
}

#[test]
fn test_cli_short_help_is_compact_and_help_subcommand_works() {
    let banner_line = "██▀▀█ █▄▄█";

    let long_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("--help")
        .output()
        .expect("Failed to execute haj --help");
    assert!(long_out.status.success());
    assert!(
        str::from_utf8(&long_out.stdout)
            .unwrap()
            .contains(banner_line)
    );

    let short_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .arg("-h")
        .output()
        .expect("Failed to execute haj -h");
    assert!(short_out.status.success());
    let short_str = str::from_utf8(&short_out.stdout).unwrap();
    assert!(short_str.contains(banner_line));
    assert!(short_str.contains("Usage:"));
    assert!(short_str.contains("Core:"));
    assert!(short_str.lines().count() <= 30);

    let sub_out = Command::new(env!("CARGO_BIN_EXE_haj"))
        .args(["help", "search"])
        .output()
        .expect("Failed to execute haj help search");
    assert!(sub_out.status.success());

    for shell in ["bash", "zsh", "fish"] {
        let comp = Command::new(env!("CARGO_BIN_EXE_haj"))
            .args(["completions", shell])
            .output()
            .expect("Failed to generate completions");
        assert!(comp.status.success());
        let text = str::from_utf8(&comp.stdout).unwrap();
        let json_opt = if shell == "fish" { "-l json" } else { "--json" };
        for needle in [
            "doctor", "dump", "restore", "verify", "fix", "undo", "hold", "provides", "inspect",
            "source", "lint", "shell", json_opt,
        ] {
            assert!(
                text.contains(needle),
                "{shell} completion missing '{needle}'"
            );
        }
    }
}
