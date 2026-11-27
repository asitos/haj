#![allow(dead_code, clippy::collapsible_if)]
use crate::backend::traits::{BackendError, CommandPlan};
use crate::ui;
use crossterm::style::Stylize;
use tokio::io::AsyncReadExt;

pub async fn execute_plan(
    plan: &CommandPlan,
    spinner_msg: &str,
    success_msg: &str,
    is_dry_run: bool,
    is_verbose: bool,
) -> Result<(), BackendError> {
    if is_dry_run {
        println!(
            "{} no system changes will be made.",
            "[dry run]".bold().yellow()
        );
        let arrow = "→".cyan();
        let cmd = format!("{} {}", plan.executable, plan.args.join(" "));
        let prefix = crate::core::format_dry_run_prefix(plan.requires_root);
        println!("{arrow} would execute: {prefix}{cmd}");
        return Ok(());
    }

    let is_root = crate::core::is_root();

    if plan.requires_root && !is_root {
        if let Err(e) = crate::core::ensure_sudo().await {
            println!("{} {}", "✗".red(), e);
            return Err(BackendError::ExecutionError(
                1,
                format!("privilege authentication failed: {e}"),
            ));
        }
    }

    let mut child_cmd = if plan.requires_root && !is_root {
        let priv_cmd = crate::core::resolve_privilege_cmd();
        if crate::core::priv_bin_name(&priv_cmd) == "sudo" {
            let mut c = tokio::process::Command::new(&priv_cmd);
            for (k, v) in &plan.env {
                c.arg(format!("{k}={v}"));
            }
            c.arg(&plan.executable);
            c
        } else {
            let mut c = tokio::process::Command::new(&priv_cmd);
            if !plan.env.is_empty() {
                c.arg("env");
                for (k, v) in &plan.env {
                    c.arg(format!("{k}={v}"));
                }
            }
            c.arg(&plan.executable);
            c
        }
    } else {
        let mut cmd = tokio::process::Command::new(&plan.executable);
        for (k, v) in &plan.env {
            cmd.env(k, v);
        }
        cmd
    };

    if is_verbose || plan.interactive {
        if is_verbose {
            println!(
                "{} [verbose] executing: {} {}",
                "::".blue(),
                plan.executable,
                plan.args.join(" ")
            );
        }
        let mut child = match child_cmd
            .args(&plan.args)
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                let err = format!("failed to spawn command: {}", e);
                println!("{} {}", "✗".red(), err);
                return Err(BackendError::ExecutionError(1, err));
            }
        };

        let status = child
            .wait()
            .await
            .unwrap_or_else(|_| std::process::ExitStatus::default());
        if plan.is_success_code(status.code()) {
            println!("{} {}", "✓".green(), success_msg);
            return Ok(());
        } else {
            println!("{} operation failed.", "✗".red());
            return Err(BackendError::ExecutionError(
                status.code().unwrap_or(1),
                "operation failed".to_string(),
            ));
        }
    }

    let spinner = ui::spinner(spinner_msg);

    let mut child = match child_cmd
        .args(&plan.args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            spinner.finish_and_clear();
            let err = format!("failed to spawn command: {}", e);
            println!("{} {}", "✗".red(), err);
            return Err(BackendError::ExecutionError(1, err));
        }
    };

    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();

    let err_handle = tokio::spawn(async move {
        let mut err_str = String::new();
        let mut buf = [0u8; 1024];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            err_str.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        err_str
    });

    let mut buf = [0u8; 128];
    let mut current_line = String::new();

    while let Ok(n) = stdout.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let chunk = String::from_utf8_lossy(&buf[..n]);

        for c in chunk.chars() {
            if c == '\n' || c == '\r' {
                let clean = current_line.trim();
                if clean.is_empty() {
                    current_line.clear();
                    continue;
                }

                // Keep spinner updated with the latest trimmed output line.
                if clean.len() > 3 {
                    let last_status: String = clean.chars().take(60).collect();
                    spinner.set_message(format!("{}...", last_status));
                }
                current_line.clear();
            } else {
                current_line.push(c);
            }
        }
    }

    spinner.finish_and_clear();
    let status = child
        .wait()
        .await
        .unwrap_or_else(|_| std::process::ExitStatus::default());
    let err_output = err_handle.await.unwrap_or_default();

    if plan.is_success_code(status.code()) {
        println!("{} {}", "✓".green(), success_msg);
        Ok(())
    } else {
        println!("{} operation failed.\n{}", "✗".red(), err_output.trim());
        Err(BackendError::ExecutionError(
            status.code().unwrap_or(1),
            err_output,
        ))
    }
}

pub async fn execute_or_exit(
    plan: &CommandPlan,
    spinner_msg: &str,
    success_msg: &str,
    is_dry_run: bool,
    is_verbose: bool,
) {
    match execute_plan(plan, spinner_msg, success_msg, is_dry_run, is_verbose).await {
        Ok(()) => {}
        Err(BackendError::ExecutionError(code, _)) => {
            std::process::exit(if code == 0 { 1 } else { code });
        }
        Err(_) => std::process::exit(1),
    }
}
