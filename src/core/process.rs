use crate::backend::traits::{BackendError, CommandPlan};
use crate::ui;
use crossterm::style::Stylize;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

pub(crate) async fn stream_cr_lf_lines<R, F>(reader: R, mut on_line: F)
where
    R: AsyncRead + Unpin,
    F: FnMut(&str),
{
    let mut buf_reader = BufReader::new(reader);
    let mut line_bytes = Vec::new();
    while let Ok(chunk) = buf_reader.fill_buf().await {
        if chunk.is_empty() {
            break;
        }
        let consumed = chunk.len();
        for &b in chunk {
            if b == b'\n' || b == b'\r' {
                if !line_bytes.is_empty() {
                    let text = String::from_utf8_lossy(&line_bytes);
                    on_line(&text);
                    line_bytes.clear();
                }
            } else {
                line_bytes.push(b);
            }
        }
        buf_reader.consume(consumed);
    }
    if !line_bytes.is_empty() {
        let text = String::from_utf8_lossy(&line_bytes);
        on_line(&text);
    }
}

async fn read_to_string_lossy<R: AsyncRead + Unpin>(mut reader: R) -> String {
    let mut bytes = Vec::new();
    let _ = reader.read_to_end(&mut bytes).await;
    String::from_utf8_lossy(&bytes).into_owned()
}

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
        let env_prefix = if plan.env.is_empty() {
            String::new()
        } else {
            let pairs: Vec<String> = plan.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!("{} ", pairs.join(" "))
        };
        let cmd = format!("{env_prefix}{} {}", plan.executable, plan.args.join(" "));
        let prefix = crate::core::format_dry_run_prefix(plan.requires_root);
        println!("{arrow} would execute: {prefix}{cmd}");
        return Ok(());
    }

    let is_root = crate::core::is_root();
    if plan.requires_root
        && !is_root
        && let Err(e) = crate::core::ensure_sudo().await
    {
        println!("{} {}", "✗".red(), e);
        return Err(BackendError::ExecutionError(
            1,
            format!("privilege authentication failed: {e}"),
        ));
    }

    let mut child_cmd = if plan.requires_root && !is_root {
        let priv_cmd = crate::core::resolve_privilege_cmd();
        let (prog, priv_args) = crate::core::build_privileged_invocation(
            &priv_cmd,
            &plan.executable,
            &plan.args,
            &plan.env,
        );
        let mut cmd = tokio::process::Command::new(prog);
        cmd.args(priv_args);
        cmd
    } else {
        let mut cmd = tokio::process::Command::new(&plan.executable);
        for (k, v) in &plan.env {
            cmd.env(k, v);
        }
        cmd.args(&plan.args);
        cmd
    };
    if let Some(ref cwd) = plan.cwd {
        child_cmd.current_dir(cwd);
    }
    child_cmd.kill_on_drop(true);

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

        return match child.wait().await {
            Ok(status) if plan.is_success_code(status.code()) => {
                println!("{} {}", "✓".green(), success_msg);
                Ok(())
            }
            Ok(status) => {
                println!("{} operation failed.", "✗".red());
                Err(BackendError::ExecutionError(
                    status.code().unwrap_or(1),
                    "operation failed".to_string(),
                ))
            }
            Err(e) => {
                let err = format!("failed waiting for process: {e}");
                println!("{} {err}", "✗".red());
                Err(BackendError::ExecutionError(1, err))
            }
        };
    }

    let spinner = ui::spinner(spinner_msg);

    let mut child = match child_cmd
        .stdin(std::process::Stdio::null())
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

    let Some(stdout) = child.stdout.take() else {
        spinner.finish_and_clear();
        return Err(BackendError::ExecutionError(
            1,
            "failed to capture stdout".to_string(),
        ));
    };
    let Some(stderr) = child.stderr.take() else {
        spinner.finish_and_clear();
        return Err(BackendError::ExecutionError(
            1,
            "failed to capture stderr".to_string(),
        ));
    };

    let err_handle = tokio::spawn(read_to_string_lossy(stderr));

    stream_cr_lf_lines(stdout, |raw| {
        let clean = raw.trim();
        if clean.len() > 3 {
            let last_status: String = clean.chars().take(60).collect();
            spinner.set_message(format!("{last_status}..."));
        }
    })
    .await;

    let wait_res = child.wait().await;
    spinner.finish_and_clear();
    let err_output = err_handle.await.unwrap_or_default();

    match wait_res {
        Ok(status) if plan.is_success_code(status.code()) => {
            println!("{} {}", "✓".green(), success_msg);
            Ok(())
        }
        Ok(status) => {
            println!("{} operation failed.\n{}", "✗".red(), err_output.trim());
            Err(BackendError::ExecutionError(
                status.code().unwrap_or(1),
                err_output,
            ))
        }
        Err(e) => {
            let msg = format!("failed waiting for process: {e}");
            println!("{} {msg}", "✗".red());
            Err(BackendError::ExecutionError(1, msg))
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_stream_cr_lf_lines_preserves_multibyte_utf8() {
        let payload = "日本語テスト 📦\rnext line\r\nfinal".as_bytes();
        let mut lines = Vec::new();
        stream_cr_lf_lines(payload, |l| lines.push(l.to_string())).await;
        assert_eq!(lines, vec!["日本語テスト 📦", "next line", "final"]);
    }

    #[tokio::test]
    async fn test_execute_plan_reports_nonzero_status() {
        let fail_plan = CommandPlan::new("sh", vec!["-c".into(), "exit 7".into()], false);
        let err = execute_plan(&fail_plan, "running", "ok", false, false)
            .await
            .unwrap_err();
        match err {
            BackendError::ExecutionError(code, _) => assert_eq!(code, 7),
            other => panic!("unexpected error: {other:?}"),
        }

        let ok_plan = CommandPlan::new("sh", vec!["-c".into(), "exit 0".into()], false);
        assert!(
            execute_plan(&ok_plan, "running", "ok", false, false)
                .await
                .is_ok()
        );
    }
}
