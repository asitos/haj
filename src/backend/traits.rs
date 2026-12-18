use crate::core::package::PackageModel;
use async_trait::async_trait;

#[derive(Debug)]
pub enum BackendError {
    NotFound(String),
    NetworkError(String),
    ExecutionError(i32, String),
    ParseError(String),
    NotSupported(String),
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(pkg) => write!(f, "Package not found: {}", pkg),
            Self::NetworkError(err) => write!(f, "Network error: {}", err),
            Self::ExecutionError(code, stderr) => {
                write!(f, "Execution failed ({}): {}", code, stderr)
            }
            Self::ParseError(err) => write!(f, "Parse error: {}", err),
            Self::NotSupported(err) => write!(f, "Not supported: {}", err),
        }
    }
}

impl std::error::Error for BackendError {}

#[derive(Clone, Debug, Default)]
pub struct Capabilities {
    pub supports_external: bool,
    pub supports_downgrade: bool,
    pub supports_interactive_downgrade: bool,
    pub supports_groups: bool,
    pub supports_config_merge: bool,
}

/// Cross-backend options passed to transaction plan builders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TxOptions {
    pub noconfirm: bool,
    pub needed: bool,
    pub ignore: Vec<String>,
    pub root: Option<String>,
    pub config: Option<String>,
    pub allow_conflict_removal: bool,
    pub allow_downgrades: bool,
    pub force_sync: bool,
    pub purge: bool,
    pub full_upgrade: bool,
    pub as_deps: bool,
    pub reinstall: bool,
    pub target_release: Option<String>,
}

impl TxOptions {
    pub(crate) fn merged_with_paths(
        opts: Option<&Self>,
        root: Option<&str>,
        config: Option<&str>,
    ) -> Self {
        let mut merged = opts.cloned().unwrap_or_default();
        if merged.root.is_none() {
            merged.root = root.map(str::to_string);
        }
        if merged.config.is_none() {
            merged.config = config.map(str::to_string);
        }
        merged
    }
}

pub(crate) fn scoped_catalog_key(name: &str, root: Option<&str>, config: Option<&str>) -> String {
    if root.is_none() && config.is_none() {
        name.to_string()
    } else {
        format!("{name}|{root:?}|{config:?}")
    }
}

pub(crate) fn rooted_path(root: Option<&str>, abs_path: &str) -> std::path::PathBuf {
    let rel = abs_path.trim_start_matches('/');
    match root {
        Some(r) => std::path::Path::new(r).join(rel),
        None => std::path::PathBuf::from(abs_path),
    }
}

#[derive(Clone, Debug, Default)]
pub struct CommandPlan {
    pub executable: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<std::path::PathBuf>,
    pub requires_root: bool,
    pub interactive: bool,
    pub allow_exit_codes: Vec<i32>,
}

impl CommandPlan {
    pub fn new(executable: impl Into<String>, args: Vec<String>, requires_root: bool) -> Self {
        Self {
            executable: executable.into(),
            args,
            requires_root,
            ..Default::default()
        }
    }

    pub fn with_cwd(mut self, cwd: impl Into<std::path::PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn with_env(mut self, env: Vec<(String, String)>) -> Self {
        self.env = env;
        self
    }

    pub fn with_interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    pub fn with_allow_exit_codes(mut self, codes: Vec<i32>) -> Self {
        self.allow_exit_codes = codes;
        self
    }

    pub fn is_success_code(&self, code: Option<i32>) -> bool {
        code == Some(0) || code.is_some_and(|c| self.allow_exit_codes.contains(&c))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TransactionAction {
    Install,
    Upgrade,
    Remove,
    Downgrade,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct InstallSummary {
    pub action: TransactionAction,
    pub name: String,
    pub version: String,
    pub download_size_mb: f64,
    pub install_size_mb: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConflictInfo {
    pub incoming_pkg: String,
    pub installed_pkg: String,
    pub constraint: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ExternalResolution {
    pub packages: Vec<(String, String, bool, Option<String>)>,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct HistoryEntry {
    pub timestamp: String,
    pub action: String,
    pub package: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_version: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct VerifyIssue {
    pub package: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub timestamp: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct PackageDetails {
    pub package: PackageModel,
    pub install_reason: Option<String>,
    pub depends: Vec<String>,
    pub required_by: Vec<String>,
    pub opt_depends: Vec<String>,
    #[serde(default)]
    pub provides: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub replaces: Vec<String>,
    pub votes: Option<u64>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct DoctorCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct SystemStats {
    pub explicit: usize,
    pub dependencies: usize,
    pub total: usize,
}

#[derive(Clone, Debug, Default)]
pub struct TuiLocalSnapshot {
    pub packages: Vec<PackageModel>,
    pub installed_count: usize,
    pub updates_count: usize,
    pub explicit_count: usize,
    pub orphan_count: usize,
    pub groups: Vec<(String, Vec<String>)>,
}

#[async_trait]
pub trait PackageManager: Send + Sync {
    fn name(&self) -> &'static str;
    fn capabilities(&self) -> Capabilities;

    fn catalog_scope(&self) -> String {
        self.name().to_string()
    }

    async fn search(&self, query: &str) -> Result<Vec<PackageModel>, BackendError>;
    async fn search_filtered(
        &self,
        query: &str,
        _repo_only: bool,
        _aur_only: bool,
    ) -> Result<Vec<PackageModel>, BackendError> {
        self.search(query).await
    }
    async fn info(&self, package: &str) -> Result<Option<PackageModel>, BackendError>;
    async fn details(&self, package: &str) -> Result<Option<PackageDetails>, BackendError> {
        Ok(self.info(package).await?.map(|package| PackageDetails {
            package,
            ..Default::default()
        }))
    }
    async fn list_installed(&self) -> Result<Vec<PackageModel>, BackendError>;
    async fn list_installed_filtered(
        &self,
        _explicit: bool,
        _deps: bool,
        _foreign: bool,
    ) -> Result<Vec<PackageModel>, BackendError> {
        self.list_installed().await
    }
    async fn get_all_packages(&self) -> Result<(Vec<PackageModel>, usize, usize), BackendError>;
    async fn get_tui_local_snapshot(&self) -> Result<TuiLocalSnapshot, BackendError> {
        let (all_res, groups_res, stats_res, orphan_res) = tokio::join!(
            self.get_all_packages(),
            self.list_groups(),
            self.get_stats(),
            self.get_orphan_count(),
        );
        let (packages, installed_count, updates_count) = all_res.unwrap_or_default();
        Ok(TuiLocalSnapshot {
            packages,
            installed_count,
            updates_count,
            explicit_count: stats_res.map_or(0, |s| s.explicit),
            orphan_count: orphan_res.unwrap_or(0),
            groups: groups_res.unwrap_or_default(),
        })
    }

    async fn get_install_summaries(
        &self,
        packages: &[&str],
    ) -> Result<Vec<InstallSummary>, BackendError>;
    async fn detect_conflicts(&self, packages: &[&str]) -> Result<Vec<ConflictInfo>, BackendError>;

    async fn resolve_external(&self, packages: &[&str])
    -> Result<ExternalResolution, BackendError>;
    async fn build_external_package(
        &self,
        package: &str,
        verbose: bool,
    ) -> Result<std::path::PathBuf, BackendError>;
    async fn build_external_package_with_progress(
        &self,
        package: &str,
        _progress_tx: Option<&crate::core::aur::AurProgressTx>,
        _priv_hook: Option<&crate::core::aur::AurPrivHook>,
    ) -> Result<std::path::PathBuf, BackendError> {
        self.build_external_package(package, false).await
    }

    fn build_install(&self, packages: &[&str]) -> Result<CommandPlan, BackendError>;
    fn build_install_with_opts(
        &self,
        packages: &[&str],
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_install(packages)
    }
    fn build_install_plans_with_opts(
        &self,
        packages: &[&str],
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        Ok(vec![self.build_install_with_opts(packages, opts)?])
    }
    fn build_remove(&self, packages: &[&str]) -> Result<CommandPlan, BackendError>;
    fn build_remove_with_opts(
        &self,
        packages: &[&str],
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_remove(packages)
    }
    fn build_update(&self) -> Result<CommandPlan, BackendError>;
    fn build_update_with_opts(&self, _opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        self.build_update()
    }
    fn build_upgrade(&self) -> Result<CommandPlan, BackendError>;
    fn build_upgrade_with_opts(&self, _opts: &TxOptions) -> Result<CommandPlan, BackendError> {
        self.build_upgrade()
    }
    fn build_upgrade_plans_with_opts(
        &self,
        sync: bool,
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        let mut plans = Vec::new();
        if sync {
            plans.push(self.build_update_with_opts(opts)?);
        }
        plans.push(self.build_upgrade_with_opts(opts)?);
        Ok(plans)
    }
    fn build_install_upgraded_with_opts(
        &self,
        packages: &[&str],
        opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        Ok(vec![
            self.build_update_with_opts(opts)?,
            self.build_install_with_opts(packages, opts)?,
        ])
    }
    fn build_install_local(&self, path: &std::path::Path) -> Result<CommandPlan, BackendError>;
    fn build_install_local_with_opts(
        &self,
        path: &std::path::Path,
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_install_local(path)
    }

    fn build_downgrade(&self, package: &str, version: &str) -> Result<CommandPlan, BackendError>;
    fn build_downgrade_with_opts(
        &self,
        package: &str,
        version: &str,
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_downgrade(package, version)
    }
    fn build_interactive_downgrade(&self, package: &str) -> Result<CommandPlan, BackendError>;

    async fn pre_query_check(
        &self,
        _root: Option<&str>,
        _dry_run: bool,
        _noconfirm: bool,
        _verbose: bool,
    ) {
    }
    fn list_downgrade_candidates(&self, _package: &str) -> Vec<(std::path::PathBuf, String)> {
        Vec::new()
    }
    fn select_downgrade_target(&self, _package: &str) -> Option<std::path::PathBuf> {
        None
    }
    fn build_config_merge(&self) -> Result<CommandPlan, BackendError> {
        Err(BackendError::NotSupported(
            "config file merging is not supported by this backend.".into(),
        ))
    }
    fn build_clean_external_cache(&self, _keep: usize) -> Vec<CommandPlan> {
        Vec::new()
    }
    fn locate_empty_hint(&self) -> Option<&'static str> {
        None
    }

    async fn list_group_or_meta(&self, name: &str) -> Result<Vec<PackageModel>, BackendError>;
    async fn list_groups(&self) -> Result<Vec<(String, Vec<String>)>, BackendError> {
        Ok(Vec::new())
    }
    async fn get_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, BackendError>;
    async fn get_log(&self, lines: usize) -> Result<Vec<LogEntry>, BackendError>;
    async fn get_stats(&self) -> Result<SystemStats, BackendError>;
    async fn get_orphan_count(&self) -> Result<usize, BackendError>;
    async fn list_orphans(&self) -> Result<Vec<PackageModel>, BackendError> {
        Ok(Vec::new())
    }

    async fn owns_file(&self, path: &str) -> Result<Option<PackageModel>, BackendError>;
    async fn list_files(&self, package: &str) -> Result<Vec<String>, BackendError>;
    async fn list_remote_files(&self, _package: &str) -> Result<Vec<String>, BackendError> {
        Err(BackendError::NotSupported(
            "remote file listing is not supported by this backend.".into(),
        ))
    }
    async fn locate_file(&self, file: &str) -> Result<Vec<String>, BackendError>;
    async fn get_changelog(&self, _package: &str) -> Result<String, BackendError> {
        Err(BackendError::NotSupported(
            "package changelog is not supported by this backend.".into(),
        ))
    }
    async fn list_repo_packages(&self, _repo: &str) -> Result<Vec<PackageModel>, BackendError> {
        Err(BackendError::NotSupported(
            "per-repository package listing is not supported by this backend.".into(),
        ))
    }
    async fn what_provides(&self, _capability: &str) -> Result<Vec<PackageModel>, BackendError> {
        Err(BackendError::NotSupported(
            "provides query is not supported by this backend.".into(),
        ))
    }
    async fn verify_packages(
        &self,
        _package: Option<&str>,
        _thorough: bool,
    ) -> Result<Vec<VerifyIssue>, BackendError> {
        Err(BackendError::NotSupported(
            "package file verification is not supported by this backend.".into(),
        ))
    }
    fn build_fix(&self, _opts: &TxOptions) -> Result<Vec<CommandPlan>, BackendError> {
        Err(BackendError::NotSupported(
            "automated repair is not supported by this backend.".into(),
        ))
    }
    fn build_rollback_plans(
        &self,
        _steps: usize,
        _opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        Err(BackendError::NotSupported(
            "native transaction rollback is not supported by this backend.".into(),
        ))
    }
    async fn list_holds(&self) -> Result<Vec<String>, BackendError> {
        Err(BackendError::NotSupported(
            "listing held packages is not supported by this backend.".into(),
        ))
    }
    fn build_hold_with_opts(
        &self,
        _packages: &[&str],
        _hold: bool,
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        Err(BackendError::NotSupported(
            "package hold/unhold is not supported by this backend.".into(),
        ))
    }
    async fn apply_hold(
        &self,
        packages: &[&str],
        hold: bool,
        opts: &TxOptions,
        dry_run: bool,
        verbose: bool,
    ) -> Result<(), BackendError> {
        let plan = self.build_hold_with_opts(packages, hold, opts)?;
        let action = if hold { "holding" } else { "unholding" };
        let done = if hold { "held" } else { "unheld" };
        crate::core::process::execute_or_exit(
            &plan,
            &format!("{action} package(s)..."),
            &format!("package(s) {done} successfully."),
            dry_run,
            verbose,
        )
        .await;
        Ok(())
    }
    fn build_inspect_archive(
        &self,
        _archive: &std::path::Path,
        _files: bool,
        _extract_dir: Option<&std::path::Path>,
    ) -> Result<CommandPlan, BackendError> {
        Err(BackendError::NotSupported(
            "archive inspection is not supported by this backend.".into(),
        ))
    }
    fn build_source_plans(
        &self,
        _package: &str,
        _build_deps: bool,
        _build: bool,
        _opts: &TxOptions,
    ) -> Result<Vec<CommandPlan>, BackendError> {
        Err(BackendError::NotSupported(
            "source/build-dep operations are not supported by this backend.".into(),
        ))
    }
    fn build_lint(&self, _target: &str) -> Result<CommandPlan, BackendError> {
        Err(BackendError::NotSupported(
            "package linting is not supported by this backend.".into(),
        ))
    }

    fn build_clean(&self) -> Result<CommandPlan, BackendError>;
    fn build_clean_keep(&self, _keep: usize) -> Result<CommandPlan, BackendError> {
        self.build_clean()
    }
    fn build_clean_keep_with_opts(
        &self,
        keep: usize,
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_clean_keep(keep)
    }
    fn build_clean_orphans(&self) -> Result<CommandPlan, BackendError>;
    fn build_clean_orphans_with_opts(
        &self,
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_clean_orphans()
    }
    fn build_fetch(&self, packages: &[&str]) -> Result<CommandPlan, BackendError>;
    fn build_fetch_with_opts(
        &self,
        packages: &[&str],
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_fetch(packages)
    }
    fn build_mark_explicit(&self, package: &str) -> Result<CommandPlan, BackendError>;
    fn build_mark_explicit_with_opts(
        &self,
        package: &str,
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_mark_explicit(package)
    }
    fn build_mark_dependency(&self, package: &str) -> Result<CommandPlan, BackendError>;
    fn build_mark_dependency_with_opts(
        &self,
        package: &str,
        _opts: &TxOptions,
    ) -> Result<CommandPlan, BackendError> {
        self.build_mark_dependency(package)
    }
    async fn toggle_mark(
        &self,
        package: &str,
    ) -> Result<(CommandPlan, &'static str), BackendError> {
        Ok((self.build_mark_explicit(package)?, "explicit"))
    }
    async fn toggle_mark_with_opts(
        &self,
        package: &str,
        _opts: &TxOptions,
    ) -> Result<(CommandPlan, &'static str), BackendError> {
        self.toggle_mark(package).await
    }
    async fn check_native_updates(&self) -> Result<Vec<(String, String, String)>, BackendError> {
        Ok(Vec::new())
    }
    async fn check_synced_native_updates(
        &self,
    ) -> Result<Vec<(String, String, String)>, BackendError> {
        self.check_native_updates().await
    }
    async fn check_external_updates(&self) -> Result<Vec<(String, String, String)>, BackendError> {
        Ok(Vec::new())
    }

    fn lock_file_path(&self) -> Option<&'static str> {
        None
    }

    fn cache_size(&self) -> Option<String> {
        None
    }

    fn last_sync_timestamp(&self) -> Option<i64> {
        None
    }

    async fn doctor_checks(&self) -> Vec<DoctorCheck> {
        Vec::new()
    }
}

pub(crate) fn dir_size_bytes(root: &std::path::Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

pub(crate) fn newest_mtime_epoch(
    root: &std::path::Path,
    ext_filter: Option<&str>,
    recursive: bool,
) -> Option<i64> {
    let mut newest: Option<i64> = None;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.file_name().and_then(|n| n.to_str()) == Some("lock") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if recursive {
                    stack.push(path);
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            if let Some(ext) = ext_filter
                && path.extension().and_then(|e| e.to_str()) != Some(ext)
            {
                continue;
            }
            if let Ok(modified) = meta.modified()
                && let Ok(secs) = modified.duration_since(std::time::UNIX_EPOCH)
            {
                let ts = secs.as_secs() as i64;
                newest = Some(newest.map_or(ts, |cur| cur.max(ts)));
            }
        }
    }
    newest
}

pub(crate) fn format_byte_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} gib", b / GIB)
    } else if b >= MIB {
        format!("{:.1} mib", b / MIB)
    } else if b >= KIB {
        format!("{:.1} kib", b / KIB)
    } else {
        format!("{bytes} b")
    }
}

pub(crate) fn update_ini_list_key(
    raw: &str,
    section: &str,
    key: &str,
    items: &[&str],
    add: bool,
) -> String {
    let mut lines: Vec<String> = raw.lines().map(str::to_string).collect();
    let mut sec_start: Option<usize> = None;
    let mut sec_end = lines.len();
    for (idx, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            if sec_start.is_some() {
                sec_end = idx;
                break;
            }
            if t == format!("[{section}]") {
                sec_start = Some(idx);
            }
        }
    }

    if sec_start.is_none() {
        if !add {
            return raw.to_string();
        }
        if !lines.is_empty() && !lines.last().unwrap().is_empty() {
            lines.push(String::new());
        }
        lines.push(format!("[{section}]"));
        lines.push(format!("{key} = {}", items.join(" ")));
        return format!("{}\n", lines.join("\n"));
    }

    let start = sec_start.unwrap() + 1;
    let mut existing = Vec::new();
    let mut first_key_idx = None;
    let mut remove_indices = Vec::new();

    for (idx, line) in lines.iter().enumerate().take(sec_end).skip(start) {
        let t = line.trim();
        if t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=')
            && k.trim() == key
        {
            if first_key_idx.is_none() {
                first_key_idx = Some(idx);
            } else {
                remove_indices.push(idx);
            }
            for tok in v.split_whitespace() {
                if !existing.iter().any(|x| x == tok) {
                    existing.push(tok.to_string());
                }
            }
        }
    }

    if add {
        for &item in items {
            if !item.is_empty() && !existing.iter().any(|x| x == item) {
                existing.push(item.to_string());
            }
        }
    } else {
        existing.retain(|x| !items.iter().any(|r| r == x));
    }

    for idx in remove_indices.into_iter().rev() {
        lines.remove(idx);
    }

    if let Some(idx) = first_key_idx {
        if existing.is_empty() {
            lines.remove(idx);
        } else {
            lines[idx] = format!("{key} = {}", existing.join(" "));
        }
    } else if add && !existing.is_empty() {
        lines.insert(start, format!("{key} = {}", existing.join(" ")));
    }

    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

pub(crate) async fn write_config_with_priv(
    target: &std::path::Path,
    new_content: &str,
    dry_run: bool,
    verbose: bool,
) -> Result<(), BackendError> {
    if dry_run {
        println!("[dry run] would update {}", target.display());
        return Ok(());
    }
    match std::fs::write(target, new_content) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {}
        Err(e) => return Err(BackendError::ExecutionError(1, e.to_string())),
    }
    let tmp = std::env::temp_dir().join(format!("haj-conf-{}.tmp", std::process::id()));
    std::fs::write(&tmp, new_content)
        .map_err(|e| BackendError::ExecutionError(1, e.to_string()))?;
    let plan = CommandPlan::new(
        "install",
        vec![
            "-m".to_string(),
            "644".to_string(),
            tmp.to_string_lossy().to_string(),
            target.to_string_lossy().to_string(),
        ],
        true,
    );
    crate::core::process::execute_or_exit(
        &plan,
        &format!("updating {}...", target.display()),
        &format!("updated {}.", target.display()),
        false,
        verbose,
    )
    .await;
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command_plan_allow_exit_codes() {
        let plan = CommandPlan::new("dnf", vec!["check-update".into()], false)
            .with_allow_exit_codes(vec![100]);
        assert!(plan.is_success_code(Some(0)));
        assert!(plan.is_success_code(Some(100)));
        assert!(!plan.is_success_code(Some(1)));
        assert!(!plan.is_success_code(None));
    }

    #[test]
    fn test_format_byte_size_units() {
        assert_eq!(format_byte_size(512), "512 b");
        assert_eq!(format_byte_size(2048), "2.0 kib");
        assert_eq!(format_byte_size(5 * 1024 * 1024), "5.0 mib");
        assert_eq!(format_byte_size(3 * 1024 * 1024 * 1024 / 2), "1.5 gib");
    }

    #[test]
    fn test_dir_size_and_newest_mtime_helpers() {
        let unique = format!(
            "haj-traits-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let sub = root.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(root.join("core.db"), vec![b'a'; 128]).unwrap();
        std::fs::write(root.join("lock"), vec![b'x'; 64]).unwrap();
        std::fs::write(sub.join("extra.xml"), vec![b'b'; 256]).unwrap();

        assert_eq!(dir_size_bytes(&root), 128 + 64 + 256);
        assert!(newest_mtime_epoch(&root, Some("db"), false).is_some());
        assert!(newest_mtime_epoch(&root, Some("xml"), false).is_none());
        assert!(newest_mtime_epoch(&root, Some("xml"), true).is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_update_ini_list_key() {
        let base = "[options]\nArchitecture = auto\nIgnorePkg = linux\n[core]\n";
        let added = update_ini_list_key(base, "options", "IgnorePkg", &["linux", "mesa"], true);
        assert!(added.contains("IgnorePkg = linux mesa"));
        let removed = update_ini_list_key(&added, "options", "IgnorePkg", &["linux"], false);
        assert!(removed.contains("IgnorePkg = mesa"));
        let empty = update_ini_list_key(&removed, "options", "IgnorePkg", &["mesa"], false);
        assert!(!empty.contains("IgnorePkg"));

        let created = update_ini_list_key("", "options", "IgnorePkg", &["bash"], true);
        assert!(created.contains("[options]\nIgnorePkg = bash"));
    }
}
