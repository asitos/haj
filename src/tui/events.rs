use super::{
    App, AsyncBufReadExt, AsyncReadExt, BrowserCache, BrowserTab, CurrentScreen, DashboardWidget,
    GroupSortMode, InputMode, NEWS_PAGE_SIZE, NewsFocus, PackageFilter, SelectionMode, SortMode,
    Text, TuiEvent, browser, dashboard, fetch_arch_news, fetch_article_body,
    fetch_refresh_snapshot, groups, help, history, load_cached_catalog, news, save_cached_catalog,
    stats, transaction,
};
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, mpsc};

fn basic_ansi_color(code: u8, bright: bool) -> Color {
    match (code, bright) {
        (0, false) => Color::Black,
        (1, false) => Color::Red,
        (2, false) => Color::Green,
        (3, false) => Color::Yellow,
        (4, false) => Color::Blue,
        (5, false) => Color::Magenta,
        (6, false) => Color::Cyan,
        (7, false) => Color::Gray,
        (0, true) => Color::DarkGray,
        (1, true) => Color::LightRed,
        (2, true) => Color::LightGreen,
        (3, true) => Color::LightYellow,
        (4, true) => Color::LightBlue,
        (5, true) => Color::LightMagenta,
        (6, true) => Color::LightCyan,
        _ => Color::White,
    }
}

fn apply_sgr_params(style: &mut Style, params_str: &str) {
    let nums: Vec<u16> = if params_str.is_empty() {
        vec![0]
    } else {
        params_str
            .split(';')
            .map(|p| p.parse::<u16>().unwrap_or(0))
            .collect()
    };
    let mut i = 0;
    while i < nums.len() {
        match nums[i] {
            0 => *style = Style::default(),
            1 => *style = style.add_modifier(Modifier::BOLD),
            2 => *style = style.add_modifier(Modifier::DIM),
            3 => *style = style.add_modifier(Modifier::ITALIC),
            4 => *style = style.add_modifier(Modifier::UNDERLINED),
            7 => *style = style.add_modifier(Modifier::REVERSED),
            22 => *style = style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => *style = style.remove_modifier(Modifier::ITALIC),
            24 => *style = style.remove_modifier(Modifier::UNDERLINED),
            27 => *style = style.remove_modifier(Modifier::REVERSED),
            n @ 30..=37 => *style = style.fg(basic_ansi_color((n - 30) as u8, false)),
            39 => style.fg = None,
            n @ 40..=47 => *style = style.bg(basic_ansi_color((n - 40) as u8, false)),
            49 => style.bg = None,
            n @ 90..=97 => *style = style.fg(basic_ansi_color((n - 90) as u8, true)),
            n @ 100..=107 => *style = style.bg(basic_ansi_color((n - 100) as u8, true)),
            kind @ (38 | 48) => {
                if let Some(&mode) = nums.get(i + 1) {
                    let color = if mode == 5 {
                        nums.get(i + 2).map(|&idx| {
                            i += 2;
                            Color::Indexed(idx as u8)
                        })
                    } else if mode == 2 && i + 4 < nums.len() {
                        let c = Color::Rgb(nums[i + 2] as u8, nums[i + 3] as u8, nums[i + 4] as u8);
                        i += 4;
                        Some(c)
                    } else {
                        None
                    };
                    if let Some(c) = color {
                        *style = if kind == 38 { style.fg(c) } else { style.bg(c) };
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
}

pub(crate) fn ansi_bytes_to_text(bytes: &[u8]) -> Text<'static> {
    let input = String::from_utf8_lossy(bytes);
    let mut style = Style::default();
    let mut lines = Vec::new();

    for raw_line in input.lines() {
        let line = raw_line.trim_end_matches('\r');
        let mut spans = Vec::new();
        let mut buf = String::new();
        let mut chars = line.chars().peekable();

        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                let mut params = String::new();
                let mut final_byte = '\0';
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        final_byte = c;
                        break;
                    }
                    params.push(c);
                }
                if final_byte == 'm' {
                    if !buf.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut buf), style));
                    }
                    apply_sgr_params(&mut style, &params);
                }
            } else {
                buf.push(ch);
            }
        }
        if !buf.is_empty() {
            spans.push(Span::styled(buf, style));
        }
        lines.push(Line::from(spans));
    }

    Text::from(lines)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct TuiStreamUpdate {
    pub action: Option<String>,
    pub log: Option<String>,
    pub progress: Option<u16>,
}

fn parse_percent_before(prefix: &str) -> Option<u16> {
    let token = prefix.split_whitespace().last()?;
    let trimmed = token.trim_matches(|c: char| !c.is_ascii_digit());
    if trimmed.is_empty() {
        return None;
    }
    let val = trimmed.parse::<u16>().ok()?;
    (val <= 100).then_some(val)
}

fn strip_ansi_csi(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\x1b') {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if matches!(chars.peek(), Some('[' | ']')) {
                let kind = chars.next();
                for c in chars.by_ref() {
                    if kind == Some('[') && ('@'..='~').contains(&c) {
                        break;
                    }
                    if kind == Some(']') && c == '\x07' {
                        break;
                    }
                }
            }
        } else {
            out.push(ch);
        }
    }
    std::borrow::Cow::Owned(out)
}

pub(crate) fn parse_tui_stream_line(line: &str, in_hook_phase: &mut bool) -> TuiStreamUpdate {
    let latest = line.rsplit('\r').next().unwrap_or(line);
    let stripped = strip_ansi_csi(latest);
    let clean = stripped.trim();
    if clean.is_empty() {
        return TuiStreamUpdate::default();
    }
    let lower = clean.to_lowercase();
    let is_apt_meter = clean.split_once('%').is_some_and(|(before, after)| {
        parse_percent_before(before).is_some()
            && (after.trim_start().starts_with('[') || clean.starts_with("(Reading database"))
    });
    let action = if lower.contains("resolving dependencies")
        || lower.contains("conflicting packages")
        || lower.contains("reading package lists")
        || lower.contains("building dependency tree")
        || lower.contains("reading state information")
        || lower.contains("solving dependencies")
    {
        Some("resolving package dependencies...".into())
    } else if clean.starts_with("(Reading database") {
        Some("reading package database...".into())
    } else if lower.contains("checking keys")
        || lower.contains("checking package integrity")
        || lower.contains("running transaction check")
    {
        Some("verifying package integrity...".into())
    } else if lower.contains("loading package files") {
        Some("loading package files...".into())
    } else if lower.contains("checking for file conflicts")
        || lower.contains("running transaction test")
    {
        Some("checking for file conflicts...".into())
    } else if lower.contains("checking available disk space") {
        Some("checking available disk space...".into())
    } else if lower.contains("retrieving packages")
        || lower.contains("downloading packages")
        || clean.starts_with("Get:")
        || clean.starts_with("Hit:")
        || clean.starts_with("Ign:")
        || lower.starts_with("downloading ")
        || is_apt_meter && !clean.starts_with("(Reading database")
    {
        Some("downloading packages...".into())
    } else if lower.contains("processing package changes") || lower == "running transaction" {
        Some("processing package changes...".into())
    } else if clean.starts_with('(')
        && (lower.contains(") upgrading")
            || lower.contains(") installing")
            || lower.contains(") removing"))
    {
        clean.find(')').map(|idx_end| {
            let counter = &clean[..=idx_end];
            let verb = if lower.contains("installing") {
                "installing"
            } else if lower.contains("removing") {
                "removing"
            } else {
                "upgrading"
            };
            format!("{counter} packages {verb}...")
        })
    } else if clean.starts_with('[')
        && (lower.contains("] installing ")
            || lower.contains("] upgrading ")
            || lower.contains("] removing ")
            || lower.contains("] erasing "))
    {
        clean.find(']').map(|idx_end| {
            let counter = &clean[..=idx_end];
            let verb = if lower.contains("installing") {
                "installing"
            } else if lower.contains("upgrading") {
                "upgrading"
            } else {
                "removing"
            };
            format!("{counter} packages {verb}...")
        })
    } else if clean.starts_with("Preparing to unpack") || clean.starts_with("Unpacking ") {
        Some("unpacking packages...".into())
    } else if clean.starts_with("Setting up ") {
        Some("configuring packages...".into())
    } else if clean.starts_with("Installing") && clean.contains(':') {
        Some("installing packages...".into())
    } else if clean.starts_with("Upgrading") && clean.contains(':') {
        Some("upgrading packages...".into())
    } else if (clean.starts_with("Removing ") || clean.starts_with("Erasing"))
        && (clean.contains(':') || !lower.contains("removing ..."))
    {
        Some("removing packages...".into())
    } else if clean.starts_with("Verifying") && clean.contains(':') {
        Some("verifying packages...".into())
    } else if clean.starts_with("Processing triggers") {
        Some("running post-transaction triggers...".into())
    } else if lower.contains("running pre-transaction hooks") {
        *in_hook_phase = true;
        Some("running pre-transaction hooks...".into())
    } else if lower.contains("running post-transaction hooks") {
        *in_hook_phase = true;
        Some("running post-transaction hooks...".into())
    } else if lower.starts_with("running scriptlet:") {
        *in_hook_phase = true;
        Some("running package scriptlets...".into())
    } else if *in_hook_phase
        && (clean.starts_with("==> Building image")
            || clean.starts_with("==> Install DKMS")
            || clean.starts_with("==> Generating"))
    {
        Some(clean.to_string())
    } else {
        None
    };

    let is_apt_step_done = clean.ends_with("... Done")
        || (clean.starts_with("(Reading database") && clean.contains("currently installed"));

    let should_log = !is_apt_meter
        && (lower.contains("error:")
            || lower.contains("warning:")
            || lower.contains("failed")
            || clean.starts_with("::")
            || clean.starts_with("E:")
            || clean.starts_with("W:")
            || clean.starts_with("Err:")
            || clean.starts_with("Get:")
            || clean.starts_with("Hit:")
            || clean.starts_with("Ign:")
            || clean.starts_with("Fetched ")
            || clean.starts_with("Selecting previously ")
            || clean.starts_with("Preparing to unpack ")
            || clean.starts_with("Unpacking ")
            || clean.starts_with("Setting up ")
            || clean.starts_with("Removing ")
            || clean.starts_with("Purging configuration files ")
            || clean.starts_with("Processing triggers ")
            || is_apt_step_done
            || clean.contains(" newly installed, ")
            || clean.contains("set to manually installed")
            || clean.contains("set to automatically installed")
            || (clean.starts_with('[') && clean.contains("] "))
            || ((clean.starts_with("Installing")
                || clean.starts_with("Upgrading")
                || clean.starts_with("Erasing"))
                && clean.contains(':'))
            || lower.contains("up to date")
            || lower.contains("downloading")
            || lower == "complete!"
            || lower.contains("nothing to do")
            || (*in_hook_phase && (lower.contains("missing") || lower.contains("not found"))));

    let log = should_log.then(|| clean.to_string());
    let progress = clean
        .split_once('%')
        .and_then(|(before_pct, _)| parse_percent_before(before_pct));

    TuiStreamUpdate {
        action,
        log,
        progress,
    }
}

struct TuiPrivilegeGate {
    paused: AtomicBool,
    ticket_armed: AtomicBool,
    lock: Mutex<()>,
}

async fn ensure_tui_plan_privilege<B: Backend>(
    terminal: &mut Terminal<B>,
    gate: &TuiPrivilegeGate,
) -> Result<()>
where
    <B as Backend>::Error: Send + Sync + 'static,
{
    if crate::core::has_cached_privilege_ticket().await {
        gate.ticket_armed.store(true, Ordering::Release);
        return Ok(());
    }
    gate.paused.store(true, Ordering::Release);
    let _guard = gate.lock.lock().await;

    disable_raw_mode()?;
    execute!(std::io::stdout(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    let auth_res = crate::core::ensure_sudo().await;

    while event::poll(Duration::ZERO).unwrap_or(false) {
        let _ = event::read();
    }
    execute!(std::io::stdout(), EnterAlternateScreen)?;
    enable_raw_mode()?;
    terminal.hide_cursor()?;
    terminal.clear()?;

    gate.paused.store(false, Ordering::Release);
    if auth_res.is_ok() {
        gate.ticket_armed.store(true, Ordering::Release);
    }
    auth_res
}

fn prompt_gerund(verb: &str) -> &'static str {
    match verb {
        "install" => "installing",
        "remove" => "removing",
        "upgrade" => "upgrading",
        _ => "processing",
    }
}

fn show_tx_error(app: &mut App, action: String, msg: impl Into<String>) {
    app.is_installing = true;
    app.tx_failed = true;
    app.abort_tx = None;
    app.current_action = action;
    app.transaction_logs = vec![msg.into()];
    app.progress = 0;
}

fn maybe_fetch_selected_article_body(app: &App, tx: &mpsc::Sender<TuiEvent>) {
    if let Some(idx) = app.news_list_state.selected() {
        let actual_idx = app.news_page.saturating_sub(1) * NEWS_PAGE_SIZE + idx;
        if let Some(item) = app.filtered_news.get(actual_idx)
            && (item.description == "loading article content..." || item.description.is_empty())
        {
            fetch_article_body(tx.clone(), item.link.clone());
        }
    }
}

fn spawn_clipboard_copy(text: String) {
    tokio::spawn(async move {
        let wl = tokio::process::Command::new("wl-copy")
            .arg(&text)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .status()
            .await;
        if wl.is_ok_and(|s| s.success()) {
            return;
        }
        if let Ok(mut child) = tokio::process::Command::new("xclip")
            .args(["-selection", "clipboard"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                use tokio::io::AsyncWriteExt;
                let _ = stdin.write_all(text.as_bytes()).await;
            }
            let _ = child.wait().await;
        }
    });
}

struct TuiTxWork {
    action_title: String,
    plans: Vec<crate::backend::traits::CommandPlan>,
    aur_targets: Vec<String>,
}

async fn launch_tui_sequence<B: Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    tx: &mpsc::Sender<TuiEvent>,
    gate: &TuiPrivilegeGate,
    backend_pkg_mgr: &Arc<dyn crate::backend::traits::PackageManager>,
    work: TuiTxWork,
) where
    <B as Backend>::Error: Send + Sync + 'static,
{
    app.is_installing = true;
    app.tx_failed = false;
    app.current_action = work.action_title.clone();
    app.transaction_logs.clear();
    app.progress = 0;

    let requires_root = work.plans.iter().any(|p| p.requires_root) || !work.aur_targets.is_empty();
    if requires_root && let Err(e) = ensure_tui_plan_privilege(terminal, gate).await {
        show_tx_error(app, work.action_title, format!("error: {e}"));
        return;
    }

    let (abort_tx, abort_rx) = mpsc::channel(1);
    app.abort_tx = Some(abort_tx);
    spawn_transaction_sequence(
        tx.clone(),
        Arc::clone(backend_pkg_mgr),
        work.plans,
        work.aur_targets,
        abort_rx,
    );
}

async fn launch_tui_plan<B: Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    tx: &mpsc::Sender<TuiEvent>,
    gate: &TuiPrivilegeGate,
    backend_pkg_mgr: &Arc<dyn crate::backend::traits::PackageManager>,
    action_title: String,
    plan_res: Result<crate::backend::traits::CommandPlan, crate::backend::traits::BackendError>,
) where
    <B as Backend>::Error: Send + Sync + 'static,
{
    match plan_res {
        Ok(plan) => {
            launch_tui_sequence(
                terminal,
                app,
                tx,
                gate,
                backend_pkg_mgr,
                TuiTxWork {
                    action_title,
                    plans: vec![plan],
                    aur_targets: Vec::new(),
                },
            )
            .await;
        }
        Err(e) => {
            show_tx_error(app, action_title, format!("error: {e}"));
        }
    }
}

async fn request_tui_privilege(tx: &mpsc::Sender<TuiEvent>) -> Result<()> {
    if crate::core::has_cached_privilege_ticket().await {
        return Ok(());
    }
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    tx.send(TuiEvent::RequestPrivilege(reply_tx))
        .await
        .map_err(|_| anyhow::anyhow!("tui closed before privilege prompt"))?;
    if reply_rx.await.unwrap_or(false) {
        Ok(())
    } else {
        anyhow::bail!("authentication failed or aborted.")
    }
}

fn open_pty_pair() -> Option<(std::fs::File, std::fs::File)> {
    use std::ffi::CStr;
    use std::fs::OpenOptions;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    #[repr(C)]
    struct Winsize {
        ws_row: std::ffi::c_ushort,
        ws_col: std::ffi::c_ushort,
        ws_xpixel: std::ffi::c_ushort,
        ws_ypixel: std::ffi::c_ushort,
    }

    unsafe extern "C" {
        fn grantpt(fd: std::ffi::c_int) -> std::ffi::c_int;
        fn unlockpt(fd: std::ffi::c_int) -> std::ffi::c_int;
        fn ptsname_r(
            fd: std::ffi::c_int,
            buf: *mut std::ffi::c_char,
            buflen: usize,
        ) -> std::ffi::c_int;
        fn ioctl(fd: std::ffi::c_int, request: std::ffi::c_ulong, ...) -> std::ffi::c_int;
    }

    const TIOCSWINSZ: std::ffi::c_ulong = 0x5414;
    const O_NOCTTY: i32 = 0o400;

    let master = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/ptmx")
        .ok()?;
    let fd = master.as_raw_fd();
    let mut path_buf = [0 as std::ffi::c_char; 128];
    // SAFETY: fd is a valid open PTY master from /dev/ptmx and path_buf is a 128-byte buffer.
    let slave_path = unsafe {
        if grantpt(fd) != 0
            || unlockpt(fd) != 0
            || ptsname_r(fd, path_buf.as_mut_ptr(), path_buf.len()) != 0
        {
            return None;
        }
        CStr::from_ptr(path_buf.as_ptr())
            .to_string_lossy()
            .into_owned()
    };

    let slave = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(O_NOCTTY)
        .open(&slave_path)
        .ok()?;
    let ws = Winsize {
        ws_row: 24,
        ws_col: 100,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: slave is an open PTY slave FD and Winsize matches the Linux kernel struct.
    unsafe {
        let _ = ioctl(slave.as_raw_fd(), TIOCSWINSZ, &ws);
    }
    Some((master, slave))
}

fn emit_stream_line(tx: &mpsc::Sender<TuiEvent>, line: &str, in_hook_phase: &mut bool) {
    let update = parse_tui_stream_line(line, in_hook_phase);
    if let Some(action) = update.action {
        let _ = tx.blocking_send(TuiEvent::UpdateAction(action));
    }
    if let Some(log) = update.log {
        let _ = tx.blocking_send(TuiEvent::PacmanLog(log));
    }
    if let Some(val) = update.progress {
        let _ = tx.blocking_send(TuiEvent::PacmanProgress(val));
    }
}

async fn run_streamed_plan(
    tx_channel: &mpsc::Sender<TuiEvent>,
    plan: &crate::backend::traits::CommandPlan,
    abort_rx: &mut mpsc::Receiver<()>,
) -> std::result::Result<(), String> {
    let (cmd_name, final_args, direct_env) = if plan.requires_root && !crate::core::is_root() {
        request_tui_privilege(tx_channel)
            .await
            .map_err(|e| e.to_string())?;
        let priv_cmd = crate::core::resolve_privilege_cmd();
        let (prog, args) = crate::core::build_privileged_invocation(
            &priv_cmd,
            &plan.executable,
            &plan.args,
            &plan.env,
        );
        (prog, args, Vec::new())
    } else {
        (plan.executable.clone(), plan.args.clone(), plan.env.clone())
    };

    let mut cmd = tokio::process::Command::new(cmd_name);
    for (k, v) in direct_env {
        cmd.env(k, v);
    }
    cmd.args(final_args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);

    // Prefer a PTY slave for stdout/stderr so apt/dpkg/pacman disable 4KB pipe buffering and stream live progress.
    let pty_master = if let Some((master, slave)) = open_pty_pair() {
        if let Ok(slave_out) = slave.try_clone() {
            cmd.stdout(std::process::Stdio::from(slave_out))
                .stderr(std::process::Stdio::from(slave));
            Some(master)
        } else {
            cmd.stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            None
        }
    } else {
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        None
    };

    let mut child = cmd
        .spawn()
        .map_err(|_| "fatal: failed to spawn privileged process".to_string())?;
    drop(cmd);

    let pid = child.id();
    let stream_done = if let Some(mut master) = pty_master {
        let tx_pty = tx_channel.clone();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = [0u8; 4096];
            let mut line_bytes = Vec::new();
            let mut in_hook_phase = false;
            loop {
                match master.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        for &b in &buf[..n] {
                            if b == b'\n' || b == b'\r' {
                                if !line_bytes.is_empty() {
                                    let text = String::from_utf8_lossy(&line_bytes);
                                    emit_stream_line(&tx_pty, &text, &mut in_hook_phase);
                                    line_bytes.clear();
                                }
                            } else {
                                line_bytes.push(b);
                            }
                        }
                    }
                }
            }
            if !line_bytes.is_empty() {
                let text = String::from_utf8_lossy(&line_bytes);
                emit_stream_line(&tx_pty, &text, &mut in_hook_phase);
            }
            let _ = done_tx.send(());
        });
        tokio::spawn(async move {
            let _ = done_rx.await;
        })
    } else {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "failed to capture stdout".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "failed to capture stderr".to_string())?;

        let tx_out = tx_channel.clone();
        let out_task = tokio::spawn(async move {
            let mut in_hook_phase = false;
            crate::core::process::stream_cr_lf_lines(stdout, |line| {
                let update = parse_tui_stream_line(line, &mut in_hook_phase);
                if let Some(action) = update.action {
                    let _ = tx_out.try_send(TuiEvent::UpdateAction(action));
                }
                if let Some(log) = update.log {
                    let _ = tx_out.try_send(TuiEvent::PacmanLog(log));
                }
                if let Some(val) = update.progress {
                    let _ = tx_out.try_send(TuiEvent::PacmanProgress(val));
                }
            })
            .await;
        });

        let tx_err = tx_channel.clone();
        let err_task = tokio::spawn(async move {
            let mut reader = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let clean = line.trim();
                if clean.is_empty() {
                    continue;
                }
                let _ = tx_err
                    .send(TuiEvent::PacmanLog(format!("error: {clean}")))
                    .await;
            }
        });

        tokio::spawn(async move {
            let _ = tokio::join!(out_task, err_task);
        })
    };

    async fn send_child_signal(pid: u32, sig: &str, use_priv: bool) {
        let pid_str = pid.to_string();
        let mut cmd = if use_priv {
            let priv_cmd = crate::core::resolve_privilege_cmd();
            let priv_bin = crate::core::priv_bin_name(&priv_cmd);
            let mut c = tokio::process::Command::new(&priv_cmd);
            if matches!(priv_bin, "sudo" | "doas") {
                c.arg("-n");
            }
            c.args(["kill", sig, &pid_str]);
            c
        } else {
            let mut c = tokio::process::Command::new("kill");
            c.args([sig, &pid_str]);
            c
        };
        let _ = cmd
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .status()
            .await;
    }

    let use_priv_abort = plan.requires_root && !crate::core::is_root();
    let mut status = None;
    let mut aborted = false;

    tokio::select! {
        () = async {
            let _ = stream_done.await;
        } => {
            status = Some(child.wait().await.unwrap_or_else(|_| std::os::unix::process::ExitStatusExt::from_raw(1)));
        }
        Some(()) = abort_rx.recv() => {
            aborted = true;
            if let Some(p) = pid {
                send_child_signal(p, "-INT", use_priv_abort).await;

                tokio::select! {
                    s = child.wait() => {
                        status = s.ok();
                    }
                    () = tokio::time::sleep(Duration::from_millis(500)) => {
                        send_child_signal(p, "-KILL", use_priv_abort).await;
                        tokio::select! {
                            s = child.wait() => {
                                status = s.ok();
                            }
                            () = tokio::time::sleep(Duration::from_millis(200)) => {}
                        }
                    }
                }
            }
        }
    }

    if aborted {
        return Err("transaction aborted by user".to_string());
    }
    if status.is_some_and(|s| plan.is_success_code(s.code())) {
        Ok(())
    } else {
        Err("transaction failed".to_string())
    }
}

fn spawn_transaction_sequence(
    tx_channel: mpsc::Sender<TuiEvent>,
    backend: Arc<dyn crate::backend::traits::PackageManager>,
    plans: Vec<crate::backend::traits::CommandPlan>,
    aur_targets: Vec<String>,
    mut abort_rx: mpsc::Receiver<()>,
) {
    tokio::spawn(async move {
        let pre_installed = backend.list_installed().await.ok();
        for plan in &plans {
            if let Err(err) = run_streamed_plan(&tx_channel, plan, &mut abort_rx).await {
                let _ = tx_channel.send(TuiEvent::PacmanLog(err)).await;
                let _ = tx_channel.send(TuiEvent::TransactionFailed).await;
                return;
            }
        }

        if !aur_targets.is_empty() {
            let (aur_tx, mut aur_rx) = mpsc::channel::<(Option<String>, Option<String>)>(32);
            let tx_fwd = tx_channel.clone();
            tokio::spawn(async move {
                while let Some((action, log)) = aur_rx.recv().await {
                    if let Some(a) = action {
                        let _ = tx_fwd.send(TuiEvent::UpdateAction(a)).await;
                    }
                    if let Some(l) = log {
                        let _ = tx_fwd.send(TuiEvent::PacmanLog(l)).await;
                    }
                }
            });

            let tx_priv = tx_channel.clone();
            let priv_hook: crate::core::aur::AurPrivHook = Arc::new(move || {
                let tx_c = tx_priv.clone();
                Box::pin(async move { request_tui_privilege(&tx_c).await })
            });

            for pkg in aur_targets {
                let build_res = tokio::select! {
                    res = backend.build_external_package_with_progress(&pkg, Some(&aur_tx), Some(&priv_hook)) => res,
                    Some(()) = abort_rx.recv() => {
                        Err(crate::backend::traits::BackendError::ExecutionError(
                            130,
                            "aur build aborted by user".to_string(),
                        ))
                    }
                };
                match build_res {
                    Ok(pkg_path) => match backend.build_install_local(&pkg_path) {
                        Ok(local_plan) => {
                            let _ = tx_channel
                                .send(TuiEvent::UpdateAction(format!("installing {pkg}...")))
                                .await;
                            if let Err(err) =
                                run_streamed_plan(&tx_channel, &local_plan, &mut abort_rx).await
                            {
                                let _ = tx_channel.send(TuiEvent::PacmanLog(err)).await;
                                let _ = tx_channel.send(TuiEvent::TransactionFailed).await;
                                return;
                            }
                            crate::core::aur::record_devel_installed(&pkg, &pkg_path).await;
                        }
                        Err(e) => {
                            let _ = tx_channel
                                .send(TuiEvent::PacmanLog(format!("error: {e}")))
                                .await;
                            let _ = tx_channel.send(TuiEvent::TransactionFailed).await;
                            return;
                        }
                    },
                    Err(e) => {
                        let _ = tx_channel
                            .send(TuiEvent::PacmanLog(format!("error: {e}")))
                            .await;
                        let _ = tx_channel.send(TuiEvent::TransactionFailed).await;
                        return;
                    }
                }
            }
        }

        if let Some(before) = pre_installed
            && let Ok(after) = backend.list_installed().await
        {
            let diff = crate::core::package::compute_inventory_diff(&before, &after);
            if !diff.is_empty() {
                let _ = tx_channel
                    .send(TuiEvent::PacmanLog("summary:".to_string()))
                    .await;
                for line in crate::core::package::format_inventory_diff_plain(&diff) {
                    let _ = tx_channel.send(TuiEvent::PacmanLog(line)).await;
                }
            }
        }

        let _ = tx_channel.send(TuiEvent::PacmanProgress(100)).await;
        let _ = tx_channel.send(TuiEvent::TransactionComplete).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = tx_channel.send(TuiEvent::CloseTransaction).await;
    });
}

static AUR_SEARCH_SEQ: AtomicU64 = AtomicU64::new(0);

fn maybe_trigger_aur_search(app: &mut App, tx: &mpsc::Sender<TuiEvent>, force: bool) {
    if !app.supports_external {
        return;
    }
    let query = app.search_query.trim().to_string();
    if query.is_empty() {
        AUR_SEARCH_SEQ.fetch_add(1, Ordering::Relaxed);
        app.remote_aur_packages.clear();
        app.aur_last_query.clear();
        app.update_search();
        return;
    }
    if query == app.aur_last_query || (!force && query.len() < 3) {
        return;
    }
    let seq = AUR_SEARCH_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let tx_clone = tx.clone();
    tokio::spawn(async move {
        if !force {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if AUR_SEARCH_SEQ.load(Ordering::Relaxed) != seq {
                return;
            }
        }
        if let Ok(res) = crate::core::aur::search(&query).await {
            if AUR_SEARCH_SEQ.load(Ordering::Relaxed) != seq {
                return;
            }
            let pkgs = res
                .results
                .into_iter()
                .map(|p| crate::core::package::PackageModel {
                    name: p.name,
                    version: p.version,
                    repo: "aur".to_string(),
                    desc: p.description,
                    is_installed: false,
                    is_upgradable: false,
                    size_mb: 0.0,
                })
                .collect();
            let _ = tx_clone.send(TuiEvent::AurResultsLoaded(query, pkgs)).await;
        }
    });
}
fn apply_ext_and_cache(app: &mut App, ext: Vec<(String, String, String)>) {
    let prev = app.updates_count;
    app.apply_external_updates(ext);
    if app.updates_count != prev {
        let scope = app.cache_scope.clone();
        let cat = app.cached_catalog_snapshot();
        tokio::task::spawn_blocking(move || save_cached_catalog(&scope, &cat));
    }
}

fn selected_browser_targets(app: &App) -> Vec<String> {
    match app.selection_mode {
        SelectionMode::Explicit => {
            if !app.selected_packages.is_empty() {
                app.selected_packages.iter().cloned().collect()
            } else if let Some(idx) = app.list_state.selected()
                && let Some(pkg) = app.filtered_package(idx)
            {
                vec![pkg.name.clone()]
            } else {
                Vec::new()
            }
        }
        SelectionMode::AllVisible => app
            .filtered_packages
            .iter()
            .filter_map(|&pkg_ref| app.resolve_pkg(pkg_ref))
            .filter(|p| !app.deselected_packages.contains(&p.name))
            .map(|p| p.name.clone())
            .collect(),
    }
}

fn spawn_browser_details_tasks(
    app: &mut App,
    tx: &mpsc::Sender<TuiEvent>,
    backend_pkg_mgr: &Arc<dyn crate::backend::traits::PackageManager>,
    pkg_name: &str,
) {
    if app.browser_caches.len() > 256 {
        app.browser_caches.clear();
    }

    let cache = app
        .browser_caches
        .entry(pkg_name.to_string())
        .or_insert_with(|| BrowserCache {
            info: String::new(),
            files: Vec::new(),
            dependencies: Vec::new(),
            loading_info: false,
            loading_files: false,
        });

    if cache.info.is_empty() && !cache.loading_info {
        cache.loading_info = true;
        let tx_clone = tx.clone();
        let pkg = pkg_name.to_string();
        let backend = Arc::clone(backend_pkg_mgr);
        tokio::spawn(async move {
            let mut info = String::new();
            let mut deps = Vec::new();
            if let Ok(Some(d)) = backend.details(&pkg).await {
                info.push_str(&format!(
                    "Name: {}\nVersion: {}\nRepository: {}\n",
                    d.package.name, d.package.version, d.package.repo
                ));
                if d.package.size_mb > 0.0 {
                    info.push_str(&format!("Installed Size: {:.2} MiB\n", d.package.size_mb));
                }
                if let Some(reason) = &d.install_reason {
                    info.push_str(&format!("Install Reason: {reason}\n"));
                }
                if let Some(desc) = &d.package.desc {
                    info.push_str(&format!("Description: {desc}\n"));
                }
                deps.extend(d.depends);
                deps.extend(d.opt_depends);
                deps.extend(d.required_by);
            }
            let _ = tx_clone
                .send(TuiEvent::BrowserInfoLoaded(pkg, info, deps))
                .await;
        });
    }

    if app.browser_tab == BrowserTab::Files && cache.files.is_empty() && !cache.loading_files {
        cache.loading_files = true;
        let tx_clone = tx.clone();
        let pkg = pkg_name.to_string();
        let backend = Arc::clone(backend_pkg_mgr);
        tokio::spawn(async move {
            let files = match backend.list_files(&pkg).await {
                Ok(f) if !f.is_empty() => f,
                _ => vec!["no files available (package might not be installed).".to_string()],
            };
            let _ = tx_clone
                .send(TuiEvent::BrowserFilesLoaded(pkg, files))
                .await;
        });
    }
}

fn ensure_browser_details_loaded(
    app: &mut App,
    tx: &mpsc::Sender<TuiEvent>,
    backend_pkg_mgr: &Arc<dyn crate::backend::traits::PackageManager>,
    details_debounce: &mut Option<tokio::task::AbortHandle>,
    prev_pkg: &str,
    prev_tab: BrowserTab,
    debounce: bool,
) {
    if app.screen != CurrentScreen::Browser {
        return;
    }
    let Some(idx) = app.list_state.selected() else {
        return;
    };
    let Some(pkg) = app.filtered_package(idx) else {
        return;
    };

    let new_pkg = pkg.name.clone();
    let tab_changed = prev_tab != app.browser_tab;
    if prev_pkg == new_pkg && !(tab_changed && app.browser_tab == BrowserTab::Files) {
        return;
    }

    if prev_pkg != new_pkg {
        app.browser_pkg_name = new_pkg.clone();
        app.browser_scroll = 0;
    }

    if let Some(handle) = details_debounce.take() {
        handle.abort();
    }

    let already_cached = app.browser_caches.get(&new_pkg).is_some_and(|c| {
        (!c.info.is_empty() || c.loading_info)
            && (app.browser_tab != BrowserTab::Files || !c.files.is_empty() || c.loading_files)
    });
    if already_cached {
        return;
    }

    let should_debounce = debounce && !prev_pkg.is_empty() && prev_pkg != new_pkg;
    if should_debounce {
        let tx_deb = tx.clone();
        let target_pkg = new_pkg;
        *details_debounce = Some(
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(90)).await;
                let _ = tx_deb.send(TuiEvent::FetchBrowserDetails(target_pkg)).await;
            })
            .abort_handle(),
        );
    } else {
        spawn_browser_details_tasks(app, tx, backend_pkg_mgr, &new_pkg);
    }
}

fn draw_ui<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> Result<()>
where
    <B as Backend>::Error: Send + Sync + 'static,
{
    terminal.draw(|f| {
        match app.screen {
            CurrentScreen::Dashboard => dashboard::render(f, app),
            CurrentScreen::Browser => browser::render(f, app),
            CurrentScreen::News => news::render(f, app),
            CurrentScreen::Stats => stats::render(f, app),
            CurrentScreen::History => history::render(f, app),
            CurrentScreen::Groups => groups::render(f, app),
        }
        transaction::render_popup(f, app);
        transaction::render_confirm_popup(f, app);

        if app.show_help {
            help::render_popup(f, &app.theme);
        }
    })?;
    Ok(())
}

pub async fn run_app<B: Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    backend_pkg_mgr: Arc<dyn crate::backend::traits::PackageManager>,
) -> Result<()>
where
    <B as Backend>::Error: Send + Sync + 'static,
{
    app.cache_scope = backend_pkg_mgr.catalog_scope();
    let animations_enabled = crate::config::load_config().general.animations;
    let fallback_color = app.theme.accent;
    let (tx, mut rx) = mpsc::channel::<TuiEvent>(100);

    if app.backend_name == "pacman" {
        fetch_arch_news(tx.clone(), 1);
    }

    let priv_gate = Arc::new(TuiPrivilegeGate {
        paused: AtomicBool::new(false),
        ticket_armed: AtomicBool::new(false),
        lock: Mutex::new(()),
    });
    let tx_keepalive = tx.clone();
    let gate_keepalive = Arc::clone(&priv_gate);
    // Refresh privilege ticket only after a privileged TUI action authenticated.
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(45)).await;
            if tx_keepalive.is_closed() {
                break;
            }
            if gate_keepalive.ticket_armed.load(Ordering::Acquire) {
                crate::core::refresh_privilege_ticket().await;
            }
        }
    });

    let tx_input = tx.clone();
    let gate_task = Arc::clone(&priv_gate);
    std::thread::spawn(move || {
        loop {
            if tx_input.is_closed() {
                break;
            }
            if gate_task.paused.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(25));
                continue;
            }
            let guard = gate_task.lock.blocking_lock();
            if gate_task.paused.load(Ordering::Acquire) {
                continue;
            }
            if event::poll(Duration::from_millis(50)).unwrap_or(false) {
                if let Ok(Event::Key(key)) = event::read() {
                    drop(guard);
                    let _ = tx_input.blocking_send(TuiEvent::Key(key));
                }
            } else {
                drop(guard);
                let _ = tx_input.try_send(TuiEvent::_Tick);
            }
        }
    });

    struct ArtTaskGuard(Option<tokio::task::JoinHandle<()>>);
    impl Drop for ArtTaskGuard {
        fn drop(&mut self) {
            if let Some(h) = self.0.take() {
                h.abort();
            }
        }
    }

    let tx_art = tx.clone();
    let mut art_guard = ArtTaskGuard(Some(tokio::spawn(async move {
        struct ArtDirCleanup(Option<std::path::PathBuf>);
        impl Drop for ArtDirCleanup {
            fn drop(&mut self) {
                if let Some(dir) = self.0.take() {
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
        }
        if animations_enabled && crate::core::binary_in_path("display3d") {
            let art_dir = std::env::temp_dir().join(format!("haj-art-{}", std::process::id()));
            let _cleanup = if std::fs::create_dir(&art_dir).is_ok() {
                ArtDirCleanup(Some(art_dir.clone()))
            } else {
                ArtDirCleanup(None)
            };
            let obj_path = art_dir.join("blahaj.obj");
            let mtl_path = art_dir.join("blahaj.mtl");

            let _ = tokio::fs::write(&obj_path, include_bytes!("../../resources/blahaj.obj")).await;
            let _ = tokio::fs::write(&mtl_path, include_bytes!("../../resources/blahaj.mtl")).await;

            let child = tokio::process::Command::new("display3d")
                .args([&obj_path.to_string_lossy(), "-t", "0,0.5,7.5"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn();

            if let Ok(mut child_proc) = child {
                let mut stdout = if let Some(s) = child_proc.stdout.take() {
                    s
                } else {
                    return;
                };
                let mut buf = vec![0; 8192];
                let mut frame_buffer = Vec::new();
                let mut first_frame = true;
                let mut skipped_preamble = false;

                loop {
                    if tx_art.is_closed() {
                        break;
                    }
                    let read_fut = stdout.read(&mut buf);
                    let read_res = if first_frame {
                        tokio::time::timeout(Duration::from_secs(2), read_fut)
                            .await
                            .unwrap_or(Ok(0))
                    } else {
                        read_fut.await
                    };

                    match read_res {
                        Ok(0) => break,
                        Ok(n) => {
                            first_frame = false;
                            frame_buffer.extend_from_slice(&buf[..n]);
                            while let Some(pos) =
                                frame_buffer.windows(3).position(|w| w == b"\x1b[H")
                            {
                                let frame = frame_buffer[..pos].to_vec();
                                frame_buffer.drain(..=pos + 2);
                                if !skipped_preamble {
                                    skipped_preamble = true;
                                    if String::from_utf8_lossy(&frame)
                                        .trim_start()
                                        .starts_with("Parsed model")
                                    {
                                        continue;
                                    }
                                }
                                let text = ansi_bytes_to_text(&frame);
                                let _ = tx_art.try_send(TuiEvent::DashboardArtFrame(text));
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
        }

        let fallback_str = include_str!("../../resources/blahajowo.txt");
        let text =
            Text::raw(fallback_str).style(ratatui::style::Style::default().fg(fallback_color));
        let _ = tx_art.send(TuiEvent::DashboardArtFrame(text)).await;
    })));

    let tx_cache = tx.clone();
    let cache_scope = app.cache_scope.clone();
    let cache_backend_name = app.backend_name;
    tokio::spawn(async move {
        if let Ok(Some(cat)) = tokio::task::spawn_blocking(move || {
            load_cached_catalog(&cache_scope, cache_backend_name)
        })
        .await
        {
            let _ = tx_cache
                .send(TuiEvent::CatalogCacheLoaded(Box::new(cat)))
                .await;
        }
    });

    let mut details_debounce: Option<tokio::task::AbortHandle> = None;
    let mut needs_redraw = true;

    loop {
        if app.needs_refresh && !app.is_refreshing {
            app.needs_refresh = false;
            app.is_refreshing = true;
            app.pending_external_updates = None;
            let tx_refresh = tx.clone();
            let refresh_backend = Arc::clone(&backend_pkg_mgr);
            let b_name = app.backend_name;
            let cache_scope = app.cache_scope.clone();
            tokio::spawn(async move {
                let snap = fetch_refresh_snapshot(Arc::clone(&refresh_backend), b_name).await;
                let cat = snap.to_cached_catalog(b_name);
                tokio::task::spawn_blocking(move || save_cached_catalog(&cache_scope, &cat));
                let _ = tx_refresh
                    .send(TuiEvent::StateRefreshed(Box::new(snap)))
                    .await;
            });

            if app.supports_external {
                let tx_ext = tx.clone();
                let ext_backend = Arc::clone(&backend_pkg_mgr);
                tokio::spawn(async move {
                    let ext = ext_backend
                        .check_external_updates()
                        .await
                        .unwrap_or_default();
                    let _ = tx_ext.send(TuiEvent::ExternalUpdatesReady(ext)).await;
                });
            }
        }
        if needs_redraw {
            draw_ui(terminal, app)?;
            needs_redraw = false;
        }

        let Some(first_event) = rx.recv().await else {
            break;
        };
        let mut next_event = Some(first_event);
        let mut drained = 0usize;
        while !app.should_quit {
            let Some(event) = next_event
                .take()
                .or_else(|| (drained < 64).then(|| rx.try_recv().ok()).flatten())
            else {
                break;
            };
            drained += 1;
            match event {
                TuiEvent::CatalogCacheLoaded(cat) => {
                    let prev_pkg = app.browser_pkg_name.clone();
                    let prev_tab = app.browser_tab;
                    app.apply_cached_catalog(*cat);
                    ensure_browser_details_loaded(
                        app,
                        &tx,
                        &backend_pkg_mgr,
                        &mut details_debounce,
                        &prev_pkg,
                        prev_tab,
                        false,
                    );
                    needs_redraw = true;
                }
                TuiEvent::StateRefreshed(snap) => {
                    let prev_tab = app.browser_tab;
                    app.is_refreshing = false;
                    app.apply_refresh(*snap);
                    if let Some(ext) = app.pending_external_updates.take() {
                        apply_ext_and_cache(app, ext);
                    }
                    // apply_refresh cleared browser_caches; force reload for current selection.
                    ensure_browser_details_loaded(
                        app,
                        &tx,
                        &backend_pkg_mgr,
                        &mut details_debounce,
                        "",
                        prev_tab,
                        false,
                    );
                    needs_redraw = true;
                }
                TuiEvent::ExternalUpdatesReady(ext) => {
                    if app.is_refreshing {
                        app.pending_external_updates = Some(ext);
                    } else {
                        apply_ext_and_cache(app, ext);
                    }
                    needs_redraw = true;
                }
                TuiEvent::OrphanListReady(orphans) => {
                    if orphans.is_empty() {
                        app.is_installing = true;
                        app.transaction_logs.clear();
                        app.progress = 100;
                        app.current_action = "system clean".to_string();
                        app.transaction_logs
                            .push("no orphaned packages to remove.".to_string());

                        let tx_clone = tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            let _ = tx_clone.send(TuiEvent::CloseTransaction).await;
                        });
                    } else {
                        launch_tui_plan(
                            terminal,
                            app,
                            &tx,
                            &priv_gate,
                            &backend_pkg_mgr,
                            format!("sweeping {} orphans...", orphans.len()),
                            backend_pkg_mgr.build_clean_orphans(),
                        )
                        .await;
                    }
                    needs_redraw = true;
                    break;
                }
                TuiEvent::_Tick => {
                    if app.is_installing && !app.tx_failed {
                        needs_redraw = true;
                    } else if app.screen == CurrentScreen::Dashboard
                        && app.active_widget != DashboardWidget::Blahaj
                        && app.last_activity.elapsed() > Duration::from_secs(10)
                    {
                        let unread_news = app
                            .news_items
                            .iter()
                            .filter(|n| !app.read_news.contains(&n.link))
                            .count();
                        if unread_news == 0 && app.updates_count == 0 {
                            app.active_widget = DashboardWidget::Blahaj;
                            needs_redraw = true;
                        }
                    }
                }

                TuiEvent::DashboardArtFrame(text) => {
                    app.dashboard_art = text;
                    if app.screen == CurrentScreen::Dashboard
                        && app.active_widget == DashboardWidget::Blahaj
                        && !app.is_installing
                        && !app.show_help
                        && !app.show_prompt
                    {
                        needs_redraw = true;
                    }
                }
                TuiEvent::PacmanLog(log) => {
                    app.transaction_logs.push(log);
                    if app.transaction_logs.len() > 30 {
                        app.transaction_logs.remove(0);
                    }
                    needs_redraw = true;
                }
                TuiEvent::UpdateAction(action) => {
                    app.current_action = action;
                    needs_redraw = true;
                }
                TuiEvent::PacmanProgress(val) => {
                    app.progress = val.min(100);
                    needs_redraw = true;
                }
                TuiEvent::TransactionComplete => {
                    app.current_action = "changes complete".to_string();
                    needs_redraw = true;
                }
                TuiEvent::TransactionFailed => {
                    app.tx_failed = true;
                    app.abort_tx = None;
                    app.current_action = "changes failed X".to_string();
                    needs_redraw = true;
                }
                TuiEvent::RequestPrivilege(reply) => {
                    let ok = ensure_tui_plan_privilege(terminal, &priv_gate)
                        .await
                        .is_ok();
                    let _ = reply.send(ok);
                    needs_redraw = true;
                    break;
                }
                TuiEvent::CloseTransaction => {
                    app.is_installing = false;
                    app.tx_failed = false;
                    app.progress = 0;
                    app.refresh_state();
                    needs_redraw = true;
                }

                TuiEvent::NewsFetched(items, time) => {
                    app.is_fetching_news = false;
                    app.news_error.clear();
                    app.news_items = items;
                    app.news_last_updated = time;
                    app.update_news_search(false);
                    maybe_fetch_selected_article_body(app, &tx);
                    needs_redraw = true;
                }
                TuiEvent::NewsFetchFailed(err) => {
                    app.is_fetching_news = false;
                    app.news_error = err;
                    needs_redraw = true;
                }
                TuiEvent::NewsBodyFetched(link, description) => {
                    if let Some(item) = app.news_items.iter_mut().find(|n| n.link == link) {
                        item.description = description.clone();
                    }
                    if let Some(item) = app.filtered_news.iter_mut().find(|n| n.link == link) {
                        item.description = description.clone();
                    }
                    let home = std::env::var("HOME")
                        .map(std::path::PathBuf::from)
                        .unwrap_or_default();
                    let cache_path = home.join(".cache/haj/news.json");
                    if let Ok(cache_data) = serde_json::to_string(&app.news_items) {
                        tokio::spawn(async move {
                            if let Some(parent) = cache_path.parent() {
                                let _ = tokio::fs::create_dir_all(parent).await;
                            }
                            let tmp = cache_path
                                .with_extension(format!("json.tmp-{}", std::process::id()));
                            if tokio::fs::write(&tmp, cache_data).await.is_ok() {
                                let _ = tokio::fs::rename(tmp, &cache_path).await;
                            }
                        });
                    }
                    needs_redraw = true;
                }
                TuiEvent::NewsTotalCount(total) => {
                    app.news_total_count = total;
                    needs_redraw = true;
                }

                TuiEvent::BrowserInfoLoaded(pkg, info, deps) => {
                    if let Some(cache) = app.browser_caches.get_mut(&pkg) {
                        cache.info = info;
                        cache.dependencies = deps;
                        cache.loading_info = false;
                    }
                    if app.screen == CurrentScreen::Browser && app.browser_pkg_name == pkg {
                        needs_redraw = true;
                    }
                }
                TuiEvent::BrowserFilesLoaded(pkg, files) => {
                    if let Some(cache) = app.browser_caches.get_mut(&pkg) {
                        cache.files = files;
                        cache.loading_files = false;
                    }
                    if app.screen == CurrentScreen::Browser && app.browser_pkg_name == pkg {
                        needs_redraw = true;
                    }
                }
                TuiEvent::FetchBrowserDetails(pkg) => {
                    if app.screen == CurrentScreen::Browser && app.browser_pkg_name == pkg {
                        spawn_browser_details_tasks(app, &tx, &backend_pkg_mgr, &pkg);
                        needs_redraw = true;
                    }
                }
                TuiEvent::AurResultsLoaded(query, pkgs) => {
                    if app.search_query.trim() == query {
                        let prev_pkg = app.browser_pkg_name.clone();
                        let prev_tab = app.browser_tab;
                        app.aur_last_query = query;
                        app.remote_aur_packages = pkgs;
                        app.update_search();
                        ensure_browser_details_loaded(
                            app,
                            &tx,
                            &backend_pkg_mgr,
                            &mut details_debounce,
                            &prev_pkg,
                            prev_tab,
                            false,
                        );
                        needs_redraw = true;
                    }
                }

                TuiEvent::Key(key) => {
                    needs_redraw = true;
                    let was_prompt = app.show_prompt;
                    let was_installing = app.is_installing;
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('c' | 'C'))
                    {
                        if app.is_installing {
                            if app.tx_failed {
                                app.is_installing = false;
                                app.tx_failed = false;
                                app.progress = 0;
                                app.refresh_state();
                            } else if let Some(tx_abort) = app.abort_tx.take() {
                                let _ = tx_abort.try_send(());
                                app.current_action = "aborting safely...".to_string();
                                app.transaction_logs.push(String::new());
                                app.transaction_logs
                                    .push("==> user triggered abort. sending sigint...".into());
                            }
                        } else {
                            app.should_quit = true;
                        }
                        continue;
                    }

                    let prev_pkg = app.browser_pkg_name.clone();
                    let prev_tab = app.browser_tab;
                    app.last_activity = Instant::now();

                    if app.screen == CurrentScreen::News
                        && key.code != KeyCode::Char('c')
                        && (app.current_action.starts_with("copied ")
                            || app.current_action.starts_with("no command "))
                    {
                        app.current_action.clear();
                    }

                    if app.show_help {
                        match key.code {
                            KeyCode::Esc | KeyCode::Char('q' | '?') => {
                                app.show_help = false;
                            }
                            _ => {}
                        }
                        continue;
                    }

                    if app.is_installing {
                        if app.tx_failed {
                            if matches!(
                                key.code,
                                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')
                            ) {
                                app.is_installing = false;
                                app.tx_failed = false;
                                app.progress = 0;
                                app.refresh_state();
                            }
                        } else if let KeyCode::Char('q') = key.code
                            && let Some(tx_abort) = app.abort_tx.take()
                        {
                            let _ = tx_abort.try_send(());
                            app.current_action = "aborting safely...".to_string();
                            app.transaction_logs.push(String::new());
                            app.transaction_logs
                                .push("==> user triggered abort. sending sigint...".into());
                        }
                        continue;
                    }

                    if app.show_prompt {
                        match key.code {
                            KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                                app.show_prompt = false;
                                let verb = prompt_gerund(&app.prompt_type);
                                let action_title = if app.prompt_targets.len() > 1 {
                                    format!("{verb} {} packages...", app.prompt_targets.len())
                                } else {
                                    format!("{verb} {}...", app.prompt_targets[0])
                                };

                                if app.prompt_type == "install" {
                                    let mut native_targets = Vec::new();
                                    let mut aur_targets = Vec::new();
                                    for t in &app.prompt_targets {
                                        if app.is_package_external(t) {
                                            aur_targets.push(t.clone());
                                        } else {
                                            native_targets.push(t.as_str());
                                        }
                                    }
                                    let mut plans = Vec::new();
                                    if !native_targets.is_empty() {
                                        match backend_pkg_mgr.build_install(&native_targets) {
                                            Ok(p) => plans.push(p),
                                            Err(e) => {
                                                show_tx_error(
                                                    app,
                                                    action_title,
                                                    format!("error: {e}"),
                                                );
                                                app.clear_browser_selection();
                                                app.prompt_targets.clear();
                                                continue;
                                            }
                                        }
                                    }
                                    launch_tui_sequence(
                                        terminal,
                                        app,
                                        &tx,
                                        &priv_gate,
                                        &backend_pkg_mgr,
                                        TuiTxWork {
                                            action_title,
                                            plans,
                                            aur_targets,
                                        },
                                    )
                                    .await;
                                } else {
                                    let target_refs: Vec<&str> =
                                        app.prompt_targets.iter().map(String::as_str).collect();
                                    launch_tui_plan(
                                        terminal,
                                        app,
                                        &tx,
                                        &priv_gate,
                                        &backend_pkg_mgr,
                                        action_title,
                                        backend_pkg_mgr.build_remove(&target_refs),
                                    )
                                    .await;
                                }

                                app.clear_browser_selection();
                                app.prompt_targets.clear();
                            }
                            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                                app.show_prompt = false;
                                app.prompt_targets.clear();
                            }
                            _ => {}
                        }
                        continue;
                    }

                    if matches!(key.code, KeyCode::Char('?')) && !app.is_text_input_active() {
                        app.show_help = true;
                        continue;
                    }

                    match app.screen {
                        CurrentScreen::Dashboard => match key.code {
                            KeyCode::Char('q') => app.should_quit = true,
                            KeyCode::Char('r') => app.refresh_state(),
                            KeyCode::Char('/' | 'f') => {
                                app.screen = CurrentScreen::Browser;
                                app.input_mode = InputMode::Editing;
                            }

                            KeyCode::Char('u') => {
                                let aur_updates: Vec<String> = app
                                    .package_list
                                    .iter()
                                    .filter(|p| p.is_upgradable && p.is_external())
                                    .map(|p| p.name.clone())
                                    .collect();
                                let up_opts = crate::backend::TxOptions {
                                    noconfirm: true,
                                    ..Default::default()
                                };
                                match backend_pkg_mgr.build_upgrade_plans_with_opts(true, &up_opts)
                                {
                                    Ok(plans) => {
                                        launch_tui_sequence(
                                            terminal,
                                            app,
                                            &tx,
                                            &priv_gate,
                                            &backend_pkg_mgr,
                                            TuiTxWork {
                                                action_title: "upgrading system...".to_string(),
                                                plans,
                                                aur_targets: aur_updates,
                                            },
                                        )
                                        .await;
                                    }
                                    Err(e) => {
                                        show_tx_error(
                                            app,
                                            "upgrading system...".to_string(),
                                            format!("error: {e}"),
                                        );
                                    }
                                }
                            }

                            KeyCode::Char('o') => {
                                app.is_installing = true;
                                app.transaction_logs.clear();
                                app.progress = 0;
                                app.current_action = "scanning for orphans...".to_string();
                                app.abort_tx = None;

                                let tx_orphans = tx.clone();
                                let orphan_backend = Arc::clone(&backend_pkg_mgr);
                                tokio::spawn(async move {
                                    let orphans =
                                        orphan_backend.list_orphans().await.unwrap_or_default();
                                    let _ =
                                        tx_orphans.send(TuiEvent::OrphanListReady(orphans)).await;
                                });
                            }
                            KeyCode::Char('c') => {
                                launch_tui_plan(
                                    terminal,
                                    app,
                                    &tx,
                                    &priv_gate,
                                    &backend_pkg_mgr,
                                    "cleaning package cache...".to_string(),
                                    backend_pkg_mgr.build_clean(),
                                )
                                .await;
                            }

                            KeyCode::Char('n') => {
                                if app.backend_name == "pacman" {
                                    app.screen = CurrentScreen::News;
                                    maybe_fetch_selected_article_body(app, &tx);
                                }
                            }
                            KeyCode::Char('t') => app.screen = CurrentScreen::Stats,
                            KeyCode::Char('h') => app.screen = CurrentScreen::History,
                            KeyCode::Char('g') => {
                                if app.supports_groups {
                                    app.screen = CurrentScreen::Groups;
                                }
                            }
                            KeyCode::Char('b') => {
                                if app.active_widget == DashboardWidget::Blahaj {
                                    app.active_widget = DashboardWidget::News; // used as hidden state
                                } else {
                                    app.active_widget = DashboardWidget::Blahaj;
                                }
                            }
                            KeyCode::Enter => match app.active_widget {
                                DashboardWidget::News => {
                                    app.screen = CurrentScreen::News;
                                    maybe_fetch_selected_article_body(app, &tx);
                                }
                                DashboardWidget::Blahaj => app.screen = CurrentScreen::Browser,
                            },
                            KeyCode::Tab => {
                                app.active_widget = match app.active_widget {
                                    DashboardWidget::Blahaj => DashboardWidget::News,
                                    DashboardWidget::News => DashboardWidget::Blahaj,
                                };
                            }
                            KeyCode::BackTab => {
                                app.active_widget = match app.active_widget {
                                    DashboardWidget::Blahaj => DashboardWidget::News,
                                    DashboardWidget::News => DashboardWidget::Blahaj,
                                };
                            }
                            _ => {}
                        },

                        CurrentScreen::News => match app.input_mode {
                            InputMode::Normal => match key.code {
                                KeyCode::Esc => app.screen = CurrentScreen::Dashboard,
                                KeyCode::Char('q') => app.should_quit = true,
                                KeyCode::Char('/' | 'f' | 's') => {
                                    app.input_mode = InputMode::Editing;
                                }
                                KeyCode::Char('r') => {
                                    if app.backend_name == "pacman" {
                                        app.is_fetching_news = true;
                                        app.news_page = 1;
                                        fetch_arch_news(tx.clone(), 1);
                                    }
                                }
                                KeyCode::Tab | KeyCode::Enter => {
                                    app.news_focus = if app.news_focus == NewsFocus::List {
                                        NewsFocus::Article
                                    } else {
                                        NewsFocus::List
                                    };
                                }
                                KeyCode::Char(']') => {
                                    let page_size = NEWS_PAGE_SIZE;
                                    let total_count = if app.news_search_query.is_empty() {
                                        app.news_total_count
                                    } else {
                                        app.filtered_news.len()
                                    };
                                    let max_pages = total_count.div_ceil(page_size);
                                    if app.news_page < max_pages {
                                        app.news_page += 1;
                                        app.news_list_state.select(Some(0));
                                        app.news_scroll = 0;

                                        let needed_index = app.news_page * page_size;
                                        if app.backend_name == "pacman"
                                            && needed_index > app.news_items.len()
                                            && app.news_items.len() < app.news_total_count
                                        {
                                            let next_web_page = (app.news_items.len() / 50) + 1;
                                            app.is_fetching_news = true;
                                            fetch_arch_news(tx.clone(), next_web_page);
                                        } else {
                                            maybe_fetch_selected_article_body(app, &tx);
                                        }
                                    }
                                }
                                KeyCode::Char('[') => {
                                    if app.news_page > 1 {
                                        app.news_page -= 1;
                                        app.news_list_state.select(Some(0));
                                        app.news_scroll = 0;

                                        let page_size = NEWS_PAGE_SIZE;
                                        if let Some(idx) = app.news_list_state.selected() {
                                            let actual_idx = (app.news_page - 1) * page_size + idx;
                                            if let Some(item) = app.filtered_news.get(actual_idx)
                                                && (item.description
                                                    == "loading article content..."
                                                    || item.description.is_empty())
                                            {
                                                fetch_article_body(tx.clone(), item.link.clone());
                                            }
                                        }
                                    }
                                }
                                KeyCode::Char('o') => {
                                    if let Some(idx) = app.news_list_state.selected() {
                                        let page_size = NEWS_PAGE_SIZE;
                                        let actual_idx = (app.news_page - 1) * page_size + idx;
                                        if let Some(item) = app.filtered_news.get(actual_idx) {
                                            let url = item.link.clone();
                                            tokio::spawn(async move {
                                                let _ = tokio::process::Command::new("xdg-open")
                                                    .arg(&url)
                                                    .output()
                                                    .await;
                                            });
                                        }
                                    }
                                }
                                KeyCode::Char('y') => {
                                    if let Some(idx) = app.news_list_state.selected() {
                                        let page_size = NEWS_PAGE_SIZE;
                                        let actual_idx = (app.news_page - 1) * page_size + idx;
                                        if let Some(item) = app.filtered_news.get(actual_idx) {
                                            let link = item.link.clone();
                                            spawn_clipboard_copy(link.clone());
                                            app.current_action =
                                                format!("copied \"{link}\" to clipboard");
                                        }
                                    }
                                }
                                KeyCode::Char('c') => {
                                    if let Some(idx) = app.news_list_state.selected() {
                                        let page_size = NEWS_PAGE_SIZE;
                                        let actual_idx = (app.news_page - 1) * page_size + idx;
                                        if let Some(item) = app.filtered_news.get(actual_idx) {
                                            let mut cmds = Vec::new();
                                            for line in item.description.lines() {
                                                let cleaned = line
                                                    .replace("<code>", "")
                                                    .replace("</code>", "");
                                                let mut l = cleaned.trim();
                                                if l.starts_with('#') || l.starts_with('$') {
                                                    l = l[1..].trim();
                                                }
                                                if l.starts_with("pacman ")
                                                    || l.starts_with("apt ")
                                                    || l.starts_with("apt-get ")
                                                    || l.starts_with("dnf ")
                                                    || l.starts_with("dnf5 ")
                                                    || l.starts_with("systemctl ")
                                                    || l.starts_with("mkinitcpio ")
                                                    || l.starts_with("grub-install ")
                                                    || l.starts_with("chown ")
                                                {
                                                    cmds.push(l.to_string());
                                                }
                                            }
                                            let cmd_to_copy = cmds.join("\n");
                                            if cmd_to_copy.is_empty() {
                                                app.current_action =
                                                    "no command found to copy".to_string();
                                            } else {
                                                spawn_clipboard_copy(cmd_to_copy.clone());
                                                if cmds.len() > 1 {
                                                    app.current_action = format!(
                                                        "copied {} commands to clipboard",
                                                        cmds.len()
                                                    );
                                                } else {
                                                    app.current_action = format!(
                                                        "copied \"{cmd_to_copy}\" to clipboard"
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    if app.news_focus == NewsFocus::List {
                                        let page_size = NEWS_PAGE_SIZE;
                                        let start_idx =
                                            (app.news_page.saturating_sub(1)) * page_size;
                                        let end_idx =
                                            (start_idx + page_size).min(app.filtered_news.len());
                                        let displayed_count = end_idx.saturating_sub(start_idx);

                                        let i = match app.news_list_state.selected() {
                                            Some(i) => {
                                                if i >= displayed_count.saturating_sub(1) {
                                                    0
                                                } else {
                                                    i + 1
                                                }
                                            }
                                            None => 0,
                                        };
                                        app.news_list_state.select(Some(i));
                                        app.news_scroll = 0;

                                        let mut link_and_should_fetch = None;
                                        let actual_idx = start_idx + i;
                                        if let Some(item) = app.filtered_news.get(actual_idx) {
                                            let is_loading = item.description
                                                == "loading article content..."
                                                || item.description.is_empty();
                                            link_and_should_fetch =
                                                Some((item.link.clone(), is_loading));
                                        }
                                        if let Some((link, is_loading)) = link_and_should_fetch {
                                            app.mark_news_read(link.clone());
                                            if is_loading {
                                                fetch_article_body(tx.clone(), link);
                                            }
                                        }
                                    } else {
                                        app.news_scroll = app.news_scroll.saturating_add(1);
                                    }
                                }
                                KeyCode::Up | KeyCode::Char('k') => {
                                    if app.news_focus == NewsFocus::List {
                                        let page_size = NEWS_PAGE_SIZE;
                                        let start_idx =
                                            (app.news_page.saturating_sub(1)) * page_size;
                                        let end_idx =
                                            (start_idx + page_size).min(app.filtered_news.len());
                                        let displayed_count = end_idx.saturating_sub(start_idx);

                                        let i = match app.news_list_state.selected() {
                                            Some(i) => {
                                                if i == 0 {
                                                    displayed_count.saturating_sub(1)
                                                } else {
                                                    i - 1
                                                }
                                            }
                                            None => 0,
                                        };
                                        app.news_list_state.select(Some(i));
                                        app.news_scroll = 0;

                                        let mut link_and_should_fetch = None;
                                        let actual_idx = start_idx + i;
                                        if let Some(item) = app.filtered_news.get(actual_idx) {
                                            let is_loading = item.description
                                                == "loading article content..."
                                                || item.description.is_empty();
                                            link_and_should_fetch =
                                                Some((item.link.clone(), is_loading));
                                        }
                                        if let Some((link, is_loading)) = link_and_should_fetch {
                                            app.mark_news_read(link.clone());
                                            if is_loading {
                                                fetch_article_body(tx.clone(), link);
                                            }
                                        }
                                    } else {
                                        app.news_scroll = app.news_scroll.saturating_sub(1);
                                    }
                                }
                                KeyCode::PageDown => {
                                    if app.news_focus == NewsFocus::Article {
                                        app.news_scroll = app.news_scroll.saturating_add(15);
                                    }
                                }
                                KeyCode::PageUp => {
                                    if app.news_focus == NewsFocus::Article {
                                        app.news_scroll = app.news_scroll.saturating_sub(15);
                                    }
                                }
                                KeyCode::Home => {
                                    if app.news_focus == NewsFocus::Article {
                                        app.news_scroll = 0;
                                    }
                                }
                                KeyCode::End => {
                                    if app.news_focus == NewsFocus::Article {
                                        app.news_scroll = 999;
                                    }
                                }
                                KeyCode::Char('g') => {
                                    if app.news_focus == NewsFocus::List {
                                        let page_size = NEWS_PAGE_SIZE;
                                        let start_idx =
                                            (app.news_page.saturating_sub(1)) * page_size;
                                        app.news_list_state.select(Some(0));
                                        app.news_scroll = 0;

                                        let mut link_and_should_fetch = None;
                                        let actual_idx = start_idx;
                                        if let Some(item) = app.filtered_news.get(actual_idx) {
                                            let is_loading = item.description
                                                == "loading article content..."
                                                || item.description.is_empty();
                                            link_and_should_fetch =
                                                Some((item.link.clone(), is_loading));
                                        }
                                        if let Some((link, is_loading)) = link_and_should_fetch {
                                            app.mark_news_read(link.clone());
                                            if is_loading {
                                                fetch_article_body(tx.clone(), link);
                                            }
                                        }
                                    } else {
                                        app.news_scroll = 0;
                                    }
                                }
                                KeyCode::Char('G') => {
                                    if app.news_focus == NewsFocus::List {
                                        let page_size = NEWS_PAGE_SIZE;
                                        let start_idx =
                                            (app.news_page.saturating_sub(1)) * page_size;
                                        let end_idx =
                                            (start_idx + page_size).min(app.filtered_news.len());
                                        let displayed_count = end_idx.saturating_sub(start_idx);
                                        let i = displayed_count.saturating_sub(1);
                                        app.news_list_state.select(Some(i));
                                        app.news_scroll = 0;

                                        let mut link_and_should_fetch = None;
                                        let actual_idx = start_idx + i;
                                        if let Some(item) = app.filtered_news.get(actual_idx) {
                                            let is_loading = item.description
                                                == "loading article content..."
                                                || item.description.is_empty();
                                            link_and_should_fetch =
                                                Some((item.link.clone(), is_loading));
                                        }
                                        if let Some((link, is_loading)) = link_and_should_fetch {
                                            app.mark_news_read(link.clone());
                                            if is_loading {
                                                fetch_article_body(tx.clone(), link);
                                            }
                                        }
                                    } else {
                                        app.news_scroll = 999;
                                    }
                                }
                                _ => {}
                            },
                            InputMode::Editing => match key.code {
                                KeyCode::Esc | KeyCode::Enter => app.input_mode = InputMode::Normal,
                                KeyCode::Char('l')
                                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                {
                                    app.news_search_query.clear();
                                    app.update_news_search(true);
                                }
                                KeyCode::Backspace | KeyCode::Delete => {
                                    app.news_search_query.pop();
                                    app.update_news_search(true);
                                }
                                KeyCode::Char(c) => {
                                    app.news_search_query.push(c);
                                    app.update_news_search(true);
                                }
                                _ => {}
                            },
                        },
                        CurrentScreen::Stats => match key.code {
                            KeyCode::Esc => app.screen = CurrentScreen::Dashboard,
                            KeyCode::Char('q') => app.should_quit = true,
                            KeyCode::Char('r') => {
                                app.refresh_state();
                            }
                            KeyCode::Char('h') => app.screen = CurrentScreen::History,
                            _ => {}
                        },
                        CurrentScreen::History => history::handle_key(key, app),

                        CurrentScreen::Groups => match app.group_input_mode {
                            InputMode::Normal => match key.code {
                                KeyCode::Esc => app.screen = CurrentScreen::Dashboard,
                                KeyCode::Char('q') => app.should_quit = true,
                                KeyCode::Char('/') => app.group_input_mode = InputMode::Editing,
                                KeyCode::Char(' ') => {
                                    if let Some(idx) = app.group_state.selected()
                                        && let Some(selected_group) = app.filtered_groups.get(idx)
                                    {
                                        let name = selected_group.name.clone();
                                        if let Some(g) =
                                            app.groups.iter_mut().find(|x| x.name == name)
                                        {
                                            g.is_favorite = !g.is_favorite;
                                        }
                                        app.update_group_filter();
                                    }
                                }
                                KeyCode::Char('S') => {
                                    app.group_sort_mode = match app.group_sort_mode {
                                        GroupSortMode::Alphabetical => GroupSortMode::PackageCount,
                                        GroupSortMode::PackageCount => {
                                            GroupSortMode::InstallCompletion
                                        }
                                        GroupSortMode::InstallCompletion => {
                                            GroupSortMode::Alphabetical
                                        }
                                    };
                                    app.update_group_filter();
                                }
                                KeyCode::Char('i') => {
                                    if let Some(idx) = app.group_state.selected()
                                        && let Some(selected_group) = app.filtered_groups.get(idx)
                                    {
                                        app.prompt_targets = selected_group
                                            .packages
                                            .iter()
                                            .map(|p| p.0.clone())
                                            .collect();
                                        if !app.prompt_targets.is_empty() {
                                            app.prompt_type = "install".to_string();
                                            app.show_prompt = true;
                                        }
                                    }
                                }
                                KeyCode::Char('r') => {
                                    if let Some(idx) = app.group_state.selected()
                                        && let Some(selected_group) = app.filtered_groups.get(idx)
                                    {
                                        let installed_pkgs: Vec<String> = selected_group
                                            .packages
                                            .iter()
                                            .filter(|p| p.1)
                                            .map(|p| p.0.clone())
                                            .collect();
                                        if !installed_pkgs.is_empty() {
                                            app.prompt_targets = installed_pkgs;
                                            app.prompt_type = "remove".to_string();
                                            app.show_prompt = true;
                                        }
                                    }
                                }
                                KeyCode::Enter => {
                                    if let Some(idx) = app.group_state.selected()
                                        && let Some(selected_group) = app.filtered_groups.get(idx)
                                    {
                                        let gname = selected_group.name.clone();
                                        app.filters
                                            .retain(|f| !matches!(f, PackageFilter::Group(_)));
                                        app.filters.push(PackageFilter::Group(gname));
                                        app.filter_idx = app.filters.len() - 1;
                                        app.reset_selection_if_all_visible();
                                        app.screen = CurrentScreen::Browser;
                                        app.update_search();
                                    }
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    if !app.filtered_groups.is_empty() {
                                        let i = match app.group_state.selected() {
                                            Some(i) => {
                                                if i >= app.filtered_groups.len() - 1 {
                                                    0
                                                } else {
                                                    i + 1
                                                }
                                            }
                                            None => 0,
                                        };
                                        app.group_state.select(Some(i));
                                    }
                                }
                                KeyCode::Up | KeyCode::Char('k') => {
                                    if !app.filtered_groups.is_empty() {
                                        let i = match app.group_state.selected() {
                                            Some(i) => {
                                                if i == 0 {
                                                    app.filtered_groups.len() - 1
                                                } else {
                                                    i - 1
                                                }
                                            }
                                            None => 0,
                                        };
                                        app.group_state.select(Some(i));
                                    }
                                }
                                KeyCode::Char('g') => {
                                    if !app.filtered_groups.is_empty() {
                                        app.group_state.select(Some(0));
                                    }
                                }
                                KeyCode::Char('G') if !app.filtered_groups.is_empty() => {
                                    app.group_state.select(Some(app.filtered_groups.len() - 1));
                                }
                                _ => {}
                            },
                            InputMode::Editing => match key.code {
                                KeyCode::Esc | KeyCode::Enter => {
                                    app.group_input_mode = InputMode::Normal;
                                }
                                KeyCode::Backspace | KeyCode::Delete => {
                                    app.group_search_query.pop();
                                    app.update_group_filter();
                                }
                                KeyCode::Char('l')
                                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                {
                                    app.group_search_query.clear();
                                    app.update_group_filter();
                                }
                                KeyCode::Char(c) => {
                                    app.group_search_query.push(c);
                                    app.update_group_filter();
                                }
                                _ => {}
                            },
                        },

                        CurrentScreen::Browser => match app.input_mode {
                            InputMode::Normal => match key.code {
                                KeyCode::Char('1') => {
                                    app.browser_tab = BrowserTab::Overview;
                                    app.browser_scroll = 0;
                                }
                                KeyCode::Char('2') => {
                                    app.browser_tab = BrowserTab::Dependencies;
                                    app.browser_scroll = 0;
                                }
                                KeyCode::Char('3') => {
                                    app.browser_tab = BrowserTab::Files;
                                    app.browser_scroll = 0;
                                }
                                KeyCode::Char('4') => {
                                    app.browser_tab = BrowserTab::Queue;
                                    app.browser_scroll = 0;
                                }
                                KeyCode::Char('a') => {
                                    app.selection_mode = match app.selection_mode {
                                        SelectionMode::Explicit => SelectionMode::AllVisible,
                                        SelectionMode::AllVisible => SelectionMode::Explicit,
                                    };
                                    app.selected_packages.clear();
                                    app.deselected_packages.clear();
                                    app.queued_external_packages.clear();
                                }
                                KeyCode::Char('A' | 'c') => {
                                    app.clear_browser_selection();
                                }
                                KeyCode::PageDown => {
                                    for _ in 0..15 {
                                        app.next_item();
                                    }
                                }
                                KeyCode::PageUp => {
                                    for _ in 0..15 {
                                        app.previous_item();
                                    }
                                }
                                KeyCode::Char('d')
                                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                {
                                    app.browser_scroll = app.browser_scroll.saturating_add(15);
                                }
                                KeyCode::Char('u')
                                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                {
                                    app.browser_scroll = app.browser_scroll.saturating_sub(15);
                                }
                                KeyCode::Char('x') => {
                                    app.search_query.pop();
                                    app.reset_selection_if_all_visible();
                                    app.update_search();
                                    maybe_trigger_aur_search(app, &tx, false);
                                }
                                KeyCode::Tab => {
                                    app.filter_idx = (app.filter_idx + 1) % app.filters.len();
                                    app.reset_selection_if_all_visible();
                                    app.update_search();
                                    if matches!(
                                        app.filters.get(app.filter_idx),
                                        Some(PackageFilter::Aur)
                                    ) {
                                        maybe_trigger_aur_search(app, &tx, true);
                                    }
                                }
                                KeyCode::BackTab => {
                                    app.filter_idx = if app.filter_idx == 0 {
                                        app.filters.len() - 1
                                    } else {
                                        app.filter_idx - 1
                                    };
                                    app.reset_selection_if_all_visible();
                                    app.update_search();
                                    if matches!(
                                        app.filters.get(app.filter_idx),
                                        Some(PackageFilter::Aur)
                                    ) {
                                        maybe_trigger_aur_search(app, &tx, true);
                                    }
                                }
                                KeyCode::Char('R') => app.refresh_state(),
                                KeyCode::Char('S') => {
                                    app.sort_mode = match app.sort_mode {
                                        SortMode::Alphabetical => SortMode::Installed,
                                        SortMode::Installed => SortMode::Repository,
                                        SortMode::Repository => SortMode::Relevance,
                                        SortMode::Relevance => SortMode::Alphabetical,
                                    };
                                    app.update_search();
                                }
                                KeyCode::Char('q') => app.should_quit = true,
                                KeyCode::Esc => app.screen = CurrentScreen::Dashboard,

                                KeyCode::Char('/' | 's' | 'f') => {
                                    app.input_mode = InputMode::Editing;
                                }

                                KeyCode::Down | KeyCode::Char('j') => app.next_item(),
                                KeyCode::Up | KeyCode::Char('k') => app.previous_item(),
                                KeyCode::Char('g') => app.go_to_top(),
                                KeyCode::Char('G') => app.go_to_bottom(),

                                KeyCode::Char(' ') => {
                                    if let Some(idx) = app.list_state.selected()
                                        && let Some(pkg) = app.filtered_package(idx)
                                    {
                                        let name = pkg.name.clone();
                                        let is_ext = pkg.is_external();
                                        match app.selection_mode {
                                            SelectionMode::Explicit => {
                                                if app.selected_packages.remove(&name) {
                                                    app.queued_external_packages.remove(&name);
                                                } else {
                                                    if is_ext {
                                                        app.queued_external_packages
                                                            .insert(name.clone());
                                                    }
                                                    app.selected_packages.insert(name);
                                                }
                                            }
                                            SelectionMode::AllVisible => {
                                                if !app.deselected_packages.remove(&name) {
                                                    app.deselected_packages.insert(name);
                                                }
                                            }
                                        }
                                    }
                                }

                                KeyCode::Char('i') => {
                                    let targets = selected_browser_targets(app);
                                    if !targets.is_empty() {
                                        app.prompt_targets = targets;
                                        app.prompt_type = "install".to_string();
                                        app.show_prompt = true;
                                    }
                                }

                                KeyCode::Char('r') => {
                                    let targets = selected_browser_targets(app);
                                    if !targets.is_empty() {
                                        app.prompt_targets = targets;
                                        app.prompt_type = "remove".to_string();
                                        app.show_prompt = true;
                                    }
                                }
                                _ => {}
                            },

                            InputMode::Editing => match key.code {
                                KeyCode::Esc | KeyCode::Enter => {
                                    app.input_mode = InputMode::Normal;
                                    maybe_trigger_aur_search(app, &tx, true);
                                }
                                KeyCode::Backspace | KeyCode::Delete => {
                                    app.search_query.pop();
                                    app.reset_selection_if_all_visible();
                                    app.update_search();
                                    maybe_trigger_aur_search(app, &tx, false);
                                }
                                KeyCode::Char(c) => {
                                    app.search_query.push(c);
                                    app.reset_selection_if_all_visible();
                                    app.update_search();
                                    maybe_trigger_aur_search(app, &tx, false);
                                }
                                _ => {}
                            },
                        },
                    }

                    ensure_browser_details_loaded(
                        app,
                        &tx,
                        &backend_pkg_mgr,
                        &mut details_debounce,
                        &prev_pkg,
                        prev_tab,
                        true,
                    );
                    if (!was_prompt && app.show_prompt) || (!was_installing && app.is_installing) {
                        break;
                    }
                }
            }
        }
        if app.should_quit {
            if let Some(h) = details_debounce.take() {
                h.abort();
            }
            if let Some(handle) = art_guard.0.take() {
                handle.abort();
                let _ = tokio::time::timeout(Duration::from_millis(50), handle).await;
            }
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_tui_stream_line_pacman_apt_and_dnf() {
        let mut hook = false;

        let apt_dl = parse_tui_stream_line(
            "Get:1 http://deb.debian.org bookworm InRelease [151 kB]",
            &mut hook,
        );
        assert_eq!(apt_dl.action.as_deref(), Some("downloading packages..."));
        assert!(apt_dl.log.is_some());

        let apt_prog = parse_tui_stream_line("Progress: [ 42%]", &mut hook);
        assert_eq!(apt_prog.progress, Some(42));

        let apt_prog_tight = parse_tui_stream_line("Progress: [85%]", &mut hook);
        assert_eq!(apt_prog_tight.progress, Some(85));

        let apt_cfg = parse_tui_stream_line("Setting up ripgrep (14.1.0-1) ...", &mut hook);
        assert_eq!(apt_cfg.action.as_deref(), Some("configuring packages..."));
        assert!(apt_cfg.log.is_some());

        let dnf5_inst = parse_tui_stream_line(
            "[1/3] Installing ripgrep-0:14.1.0-1.fc41.x86_64 100%",
            &mut hook,
        );
        assert_eq!(
            dnf5_inst.action.as_deref(),
            Some("[1/3] packages installing...")
        );
        assert_eq!(dnf5_inst.progress, Some(100));
        assert!(dnf5_inst.log.is_some());

        let dnf4_inst = parse_tui_stream_line(
            "  Upgrading        : bash-5.2.26-3.fc40.x86_64    1/2",
            &mut hook,
        );
        assert_eq!(dnf4_inst.action.as_deref(), Some("upgrading packages..."));
        assert!(dnf4_inst.log.is_some());

        let pac_hook = parse_tui_stream_line(":: Running post-transaction hooks...", &mut hook);
        assert!(hook);
        assert_eq!(
            pac_hook.action.as_deref(),
            Some("running post-transaction hooks...")
        );
        assert!(pac_hook.log.is_some());

        let apt_meter = parse_tui_stream_line("56% [4 Packages 4791 kB/8790 kB 54%]", &mut hook);
        assert_eq!(apt_meter.progress, Some(56));
        assert!(apt_meter.log.is_none());

        let apt_hit = parse_tui_stream_line(
            "\x1b[32mHit:1 http://archive.ubuntu.com noble InRelease\x1b[0m",
            &mut hook,
        );
        assert_eq!(
            apt_hit.log.as_deref(),
            Some("Hit:1 http://archive.ubuntu.com noble InRelease")
        );

        let apt_prep = parse_tui_stream_line(
            "Preparing to unpack .../htop_3.3.0_amd64.deb ...",
            &mut hook,
        );
        assert_eq!(apt_prep.action.as_deref(), Some("unpacking packages..."));
        assert!(apt_prep.log.is_some());

        let apt_done = parse_tui_stream_line("Reading package lists... Done", &mut hook);
        assert_eq!(
            apt_done.log.as_deref(),
            Some("Reading package lists... Done")
        );
    }

    #[test]
    fn test_ansi_bytes_to_text_sgr_and_truecolor() {
        let sample = b"\x1b[?25l\x1b[J\x1b[0m  \x1b[38;2;97;158;176m((@\x1b[0m\r\n\x1b[1;38;5;208m!!\x1b[0m\n";
        let text = ansi_bytes_to_text(sample);
        assert_eq!(text.lines.len(), 2);
        assert_eq!(text.lines[0].spans[0].content, "  ");
        assert_eq!(text.lines[0].spans[1].content, "((@");
        assert_eq!(
            text.lines[0].spans[1].style.fg,
            Some(Color::Rgb(97, 158, 176))
        );
        assert_eq!(text.lines[1].spans[0].content, "!!");
        assert_eq!(text.lines[1].spans[0].style.fg, Some(Color::Indexed(208)));
        assert!(
            text.lines[1].spans[0]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    #[test]
    fn test_prompt_gerund_and_tx_error_state() {
        assert_eq!(prompt_gerund("install"), "installing");
        assert_eq!(prompt_gerund("remove"), "removing");
        assert_eq!(prompt_gerund("upgrade"), "upgrading");
        let mut app = App::new("pacman", true);
        show_tx_error(&mut app, "installing...".into(), "error: failed");
        assert!(app.is_installing);
        assert!(app.tx_failed);
        assert_eq!(app.transaction_logs, vec!["error: failed"]);
    }
}
