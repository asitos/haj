use crossterm::style::Stylize;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

pub type AurProgressTx = tokio::sync::mpsc::Sender<(Option<String>, Option<String>)>;
pub type AurPrivHook = std::sync::Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send>>
        + Send
        + Sync,
>;

#[derive(Clone, Copy)]
struct AurBuildCtx<'a> {
    progress_tx: Option<&'a AurProgressTx>,
    priv_hook: Option<&'a AurPrivHook>,
    root: Option<&'a str>,
    config: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AurPackage {
    pub name: String,
    #[serde(default)]
    pub package_base: Option<String>,
    pub version: String,
    pub description: Option<String>,
    #[serde(default)]
    pub num_votes: u64,
    #[serde(default, rename = "Conflicts")]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub opt_depends: Vec<String>,
    #[serde(default)]
    pub provides: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct AurResponse {
    pub results: Vec<AurPackage>,
}

pub(crate) fn strip_dep_constraint(dep: &str) -> &str {
    dep.split(['>', '<', '=', ':']).next().unwrap_or(dep).trim()
}

pub(crate) fn parse_srcinfo_depends(srcinfo: &str, arch: &str) -> Vec<String> {
    let arch_dep_prefix = format!("depends_{arch}");
    let arch_make_prefix = format!("makedepends_{arch}");
    let mut deps = Vec::new();
    let mut seen = HashSet::new();

    for raw in srcinfo.lines() {
        let line = raw.trim();
        let Some((key, val)) = line.split_once(" = ") else {
            continue;
        };
        let key = key.trim();
        if key == "depends"
            || key == "makedepends"
            || key == arch_dep_prefix
            || key == arch_make_prefix
        {
            let dep = val.trim().to_string();
            if !dep.is_empty() && seen.insert(dep.clone()) {
                deps.push(dep);
            }
        }
    }
    deps
}

pub(crate) fn parse_srcinfo_split_outputs(srcinfo: &str) -> HashMap<String, String> {
    let mut outputs = HashMap::new();
    let mut current_pkg: Option<String> = None;

    for raw in srcinfo.lines() {
        let Some((key, val)) = raw.trim().split_once(" = ") else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        if key == "pkgname" && !val.is_empty() {
            let pkg = val.to_string();
            outputs.insert(pkg.clone(), pkg.clone());
            current_pkg = Some(pkg);
        } else if key == "provides"
            && let Some(ref owner) = current_pkg
        {
            let prov = strip_dep_constraint(val);
            if !prov.is_empty() {
                outputs
                    .entry(prov.to_string())
                    .or_insert_with(|| owner.clone());
            }
        }
    }
    outputs
}

#[derive(Debug, PartialEq, Eq)]
enum MissingDepPlan {
    Sibling { raw: String, pkg: String },
    Aur { raw: String, name: String },
}

fn plan_non_repo_dep(
    raw_dep: &str,
    split_outputs: &HashMap<String, String>,
    current_pkg: &str,
) -> Option<MissingDepPlan> {
    let dep_name = strip_dep_constraint(raw_dep).trim();
    if dep_name.is_empty() {
        return None;
    }
    if let Some(sibling_pkg) = split_outputs.get(dep_name) {
        if sibling_pkg == current_pkg {
            return None;
        }
        return Some(MissingDepPlan::Sibling {
            raw: raw_dep.to_string(),
            pkg: sibling_pkg.clone(),
        });
    }
    Some(MissingDepPlan::Aur {
        raw: raw_dep.to_string(),
        name: dep_name.to_string(),
    })
}

fn build_pacman_args(
    prefix: &[&str],
    root: Option<&str>,
    config: Option<&str>,
    tail: &[&str],
) -> Vec<String> {
    let mut args: Vec<String> = prefix.iter().map(|s| (*s).to_string()).collect();
    if let Some(cfg) = config {
        args.push("--config".to_string());
        args.push(cfg.to_string());
    }
    if let Some(r) = root {
        args.push("--root".to_string());
        args.push(r.to_string());
    }
    args.push("--".to_string());
    args.extend(tail.iter().map(|s| (*s).to_string()));
    args
}
pub(crate) fn select_built_archive(packagelist_stdout: &str, pkg_name: &str) -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = packagelist_stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect();

    let is_debug = |p: &PathBuf| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .contains("-debug-")
    };

    candidates
        .iter()
        .find(|p| {
            let fname = p.file_name().unwrap_or_default().to_string_lossy();
            crate::core::downgrade::parse_package_filename(&fname)
                .is_some_and(|(name, _)| name == pkg_name)
        })
        .cloned()
        .or_else(|| candidates.iter().find(|p| !is_debug(p)).cloned())
        .or_else(|| candidates.into_iter().next())
}

pub(crate) fn is_safe_aur_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.starts_with('-')
        && !s.contains(['/', '\\', '\0'])
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub(crate) fn select_best_provider<'a>(
    candidates: &'a [AurPackage],
    req_name: &str,
    constraint: Option<&str>,
) -> Option<&'a AurPackage> {
    candidates
        .iter()
        .filter(|pkg| {
            pkg.provides.iter().any(|raw_prov| {
                let (p_name, p_ver) = raw_prov
                    .split_once('=')
                    .map_or((raw_prov.as_str(), None), |(n, v)| (n, Some(v)));
                crate::core::conflicts::provides_entry_matches(p_name, p_ver, req_name, constraint)
            })
        })
        .min_by(|a, b| {
            b.num_votes
                .cmp(&a.num_votes)
                .then_with(|| is_git_package(&a.name).cmp(&is_git_package(&b.name)))
                .then_with(|| a.name.len().cmp(&b.name.len()))
                .then_with(|| a.name.cmp(&b.name))
        })
}

pub(crate) async fn resolve_aur_target(
    req_name: &str,
    constraint: Option<&str>,
) -> (String, String) {
    if let Ok(res) = info(&[req_name]).await {
        if let Some(pkg) = res.results.into_iter().find(|p| p.name == req_name) {
            let base = pkg.package_base.unwrap_or_else(|| pkg.name.clone());
            return (base, pkg.name);
        }
        if let Ok(mut search_res) = search_with_by(req_name, "provides").await {
            search_res
                .results
                .sort_by_key(|a| std::cmp::Reverse(a.num_votes));
            let candidate_names: Vec<&str> = search_res
                .results
                .iter()
                .take(50)
                .map(|p| p.name.as_str())
                .collect();
            if let Ok(detailed) = info(&candidate_names).await
                && let Some(best) = select_best_provider(&detailed.results, req_name, constraint)
            {
                let base = best
                    .package_base
                    .clone()
                    .unwrap_or_else(|| best.name.clone());
                return (base, best.name.clone());
            }
        }
    }
    (req_name.to_string(), req_name.to_string())
}

pub(crate) async fn resolve_package_base(pkg_name: &str) -> String {
    resolve_aur_target(pkg_name, None).await.0
}

async fn emit_progress(tx: Option<&AurProgressTx>, action: Option<String>, log: Option<String>) {
    if let Some(ch) = tx {
        let _ = ch.send((action, log)).await;
    }
}

async fn run_priv_pacman(
    args: &[String],
    priv_hook: Option<&AurPrivHook>,
    in_tui: bool,
) -> anyhow::Result<()> {
    let is_root = crate::core::is_root();
    if !is_root {
        if let Some(hook) = priv_hook {
            if !crate::core::has_cached_privilege_ticket().await {
                hook().await?;
            }
        } else if !in_tui {
            crate::core::ensure_sudo().await?;
        }
    }

    let (prog, final_args) = if is_root {
        ("pacman".to_string(), args.to_vec())
    } else {
        let priv_cmd = crate::core::resolve_privilege_cmd();
        crate::core::build_privileged_invocation(&priv_cmd, "pacman", args, &[])
    };

    let output = Command::new(prog)
        .args(&final_args)
        .stdin(if in_tui || priv_hook.is_some() {
            Stdio::null()
        } else {
            Stdio::inherit()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?
        .wait_with_output()
        .await?;

    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    if detail.is_empty() {
        anyhow::bail!(
            "pacman exited with code {}",
            output.status.code().unwrap_or(1)
        );
    }
    anyhow::bail!("pacman failed: {detail}");
}

fn classify_makepkg_phase(
    clean: &str,
    pkg_name: &str,
    saw_build: &mut bool,
) -> Option<(String, String)> {
    if clean.starts_with("==> Making package:") {
        Some((
            "initializing build environment...".to_string(),
            format!("initializing build for {pkg_name}..."),
        ))
    } else if clean.starts_with("==> Retrieving sources") {
        Some((
            "downloading source code...".to_string(),
            format!("downloading sources for {pkg_name}..."),
        ))
    } else if clean.starts_with("==> Starting prepare()") {
        Some((
            "preparing sources...".to_string(),
            format!("preparing sources for {pkg_name}..."),
        ))
    } else if clean.starts_with("==> Starting pkgver()") {
        Some((
            "updating package version...".to_string(),
            format!("updating version for {pkg_name}..."),
        ))
    } else if clean.starts_with("==> Starting build()") {
        *saw_build = true;
        Some((
            format!("compiling {} (this may take a while)...", pkg_name.bold()),
            format!("compiling {pkg_name}..."),
        ))
    } else if clean.starts_with("==> Starting check()") {
        Some((
            "running package checks...".to_string(),
            format!("checking {pkg_name}..."),
        ))
    } else if clean.starts_with("==> Starting package") {
        if *saw_build {
            Some((
                "packaging binary...".to_string(),
                format!("packaging {pkg_name}..."),
            ))
        } else {
            Some((
                format!("building & packaging {}...", pkg_name.bold()),
                format!("building & packaging {pkg_name}..."),
            ))
        }
    } else if clean.starts_with("==> Tidying install") || clean.starts_with("==> Creating package")
    {
        Some((
            "packaging binary...".to_string(),
            format!("packaging {pkg_name}..."),
        ))
    } else {
        None
    }
}

#[derive(Default)]
struct BuildTracker {
    active: HashSet<String>,
    active_bases: HashSet<String>,
    built: HashMap<String, PathBuf>,
}

enum VisitState {
    Cached(PathBuf),
    Proceed,
}

impl BuildTracker {
    fn enter(&mut self, pkg_name: &str) -> anyhow::Result<VisitState> {
        if let Some(path) = self.built.get(pkg_name) {
            return Ok(VisitState::Cached(path.clone()));
        }
        if !self.active.insert(pkg_name.to_string()) {
            anyhow::bail!("circular AUR dependency detected involving '{pkg_name}'");
        }
        Ok(VisitState::Proceed)
    }

    fn enter_base(&mut self, base: &str) -> anyhow::Result<()> {
        if !self.active_bases.insert(base.to_string()) {
            anyhow::bail!("circular AUR dependency detected involving package base '{base}'");
        }
        Ok(())
    }

    fn exit_base(&mut self, base: &str) {
        self.active_bases.remove(base);
    }

    fn exit_ok(&mut self, pkg_name: &str, path: PathBuf) -> PathBuf {
        self.active.remove(pkg_name);
        self.built.insert(pkg_name.to_string(), path.clone());
        path
    }

    fn exit_err(&mut self, pkg_name: &str) {
        self.active.remove(pkg_name);
    }
}

pub async fn build_with_paths_and_progress(
    pkg_name: &str,
    is_verbose: bool,
    tx: Option<&AurProgressTx>,
    priv_hook: Option<&AurPrivHook>,
    root: Option<&str>,
    config: Option<&str>,
) -> anyhow::Result<PathBuf> {
    let mut tracker = BuildTracker::default();
    let ctx = AurBuildCtx {
        progress_tx: tx,
        priv_hook,
        root,
        config,
    };
    build_internal(pkg_name, None, is_verbose, ctx, &mut tracker).await
}

fn build_internal<'a>(
    pkg_name: &'a str,
    dep_constraint: Option<&'a str>,
    is_verbose: bool,
    ctx: AurBuildCtx<'a>,
    tracker: &'a mut BuildTracker,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<PathBuf>> + Send + 'a>> {
    Box::pin(async move {
        if crate::core::is_root() {
            anyhow::bail!(
                "{} makepkg cannot run as root. please run haj as a normal user.",
                "✗".red().bold()
            );
        }

        if let VisitState::Cached(path) = tracker.enter(pkg_name)? {
            return Ok(path);
        }

        match build_internal_step(pkg_name, dep_constraint, is_verbose, ctx, tracker).await {
            Ok(path) => Ok(tracker.exit_ok(pkg_name, path)),
            Err(e) => {
                tracker.exit_err(pkg_name);
                Err(e)
            }
        }
    })
}

async fn build_internal_step(
    pkg_name: &str,
    dep_constraint: Option<&str>,
    is_verbose: bool,
    ctx: AurBuildCtx<'_>,
    tracker: &mut BuildTracker,
) -> anyhow::Result<PathBuf> {
    if ctx.progress_tx.is_none() && ctx.priv_hook.is_none() {
        crate::core::ensure_sudo().await?;
    }

    let (clone_name, resolved_pkg_name) = resolve_aur_target(pkg_name, dep_constraint).await;
    if !is_safe_aur_segment(&clone_name) {
        anyhow::bail!("unsafe package base name '{clone_name}'");
    }
    tracker.enter_base(&clone_name)?;
    let res = build_cloned_step(
        pkg_name,
        &resolved_pkg_name,
        &clone_name,
        is_verbose,
        ctx,
        tracker,
    )
    .await;
    tracker.exit_base(&clone_name);
    res
}

async fn build_cloned_step(
    display_name: &str,
    target_pkg_name: &str,
    clone_name: &str,
    is_verbose: bool,
    ctx: AurBuildCtx<'_>,
    tracker: &mut BuildTracker,
) -> anyhow::Result<PathBuf> {
    let AurBuildCtx {
        progress_tx,
        priv_hook,
        root,
        config,
    } = ctx;
    let aur_cache_dir = crate::config::resolve_aur_cache_dir();
    tokio::fs::create_dir_all(&aur_cache_dir).await?;
    let pkg_dir = aur_cache_dir.join(clone_name);

    let fetch_spinner = progress_tx
        .is_none()
        .then(|| crate::ui::spinner(&format!("fetching {} from aur...", display_name.bold())));
    emit_progress(
        progress_tx,
        Some(format!("fetching {display_name} from aur...")),
        Some(format!(":: fetching {display_name} from aur...")),
    )
    .await;

    if pkg_dir.exists() {
        let fetch_ok = Command::new("git")
            .args([
                "-C",
                &pkg_dir.to_string_lossy(),
                "fetch",
                "--quiet",
                "origin",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await?
            .success();
        let reset_ok = if fetch_ok {
            Command::new("git")
                .args([
                    "-C",
                    &pkg_dir.to_string_lossy(),
                    "reset",
                    "--hard",
                    "FETCH_HEAD",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status()
                .await?
                .success()
        } else {
            false
        };

        if !reset_ok {
            if let Some(sp) = fetch_spinner {
                sp.finish_and_clear();
            }
            anyhow::bail!("failed to update cached repository for {display_name}");
        }
    } else {
        let aur_url = format!("https://aur.archlinux.org/{clone_name}.git");
        let status = Command::new("git")
            .args(["clone", "--", &aur_url])
            .arg(&pkg_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await?;

        if !status.success() {
            if let Some(sp) = fetch_spinner {
                sp.finish_and_clear();
            }
            let _ = tokio::fs::remove_dir_all(&pkg_dir).await;
            anyhow::bail!("failed to clone {display_name}. does it exist?");
        }
    }
    if let Some(sp) = fetch_spinner {
        sp.finish_and_clear();
    }

    let dep_spinner = progress_tx
        .is_none()
        .then(|| crate::ui::spinner("resolving dependencies..."));
    emit_progress(
        progress_tx,
        Some("resolving aur dependencies...".into()),
        None,
    )
    .await;

    let srcinfo_out = Command::new("makepkg")
        .arg("--printsrcinfo")
        .current_dir(&pkg_dir)
        .kill_on_drop(true)
        .output()
        .await?;

    if !srcinfo_out.status.success() {
        if let Some(sp) = dep_spinner {
            sp.finish_and_clear();
        }
        anyhow::bail!("failed to read PKGBUILD for {display_name}");
    }

    let srcinfo_str = String::from_utf8_lossy(&srcinfo_out.stdout);
    let split_outputs = parse_srcinfo_split_outputs(&srcinfo_str);
    let all_deps = parse_srcinfo_depends(&srcinfo_str, std::env::consts::ARCH);
    if let Some(bad) = all_deps.iter().find(|d| d.starts_with('-')) {
        anyhow::bail!("unsafe dependency name in .SRCINFO: '{bad}'");
    }

    let mut missing_deps = Vec::new();
    if !all_deps.is_empty() {
        let dep_refs: Vec<&str> = all_deps.iter().map(String::as_str).collect();
        let t_args = build_pacman_args(&["-T"], root, config, &dep_refs);
        let pacman_t = Command::new("pacman")
            .args(&t_args)
            .kill_on_drop(true)
            .output()
            .await?;

        let missing_str = String::from_utf8_lossy(&pacman_t.stdout);
        for dep in missing_str.lines() {
            let dep = dep.trim();
            if !dep.is_empty() && !dep.starts_with('-') {
                missing_deps.push(dep.to_string());
            }
        }
    }
    if let Some(sp) = dep_spinner {
        sp.finish_and_clear();
    }

    let mut sibling_deps = Vec::new();
    if !missing_deps.is_empty() {
        let mut repo_deps = Vec::new();
        let mut aur_deps = Vec::new();

        for dep in &missing_deps {
            let sp_args = build_pacman_args(&["-Sp", "--print-format", "%n"], root, config, &[dep]);
            let is_repo = Command::new("pacman")
                .args(&sp_args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status()
                .await
                .is_ok_and(|s| s.success());
            if is_repo {
                repo_deps.push(dep.clone());
            } else if let Some(plan) = plan_non_repo_dep(dep, &split_outputs, target_pkg_name) {
                match plan {
                    MissingDepPlan::Sibling { raw, pkg } => sibling_deps.push((raw, pkg)),
                    MissingDepPlan::Aur { raw, name } => aur_deps.push((raw, name)),
                }
            }
        }

        if !repo_deps.is_empty() {
            let install_spinner = progress_tx.is_none().then(|| {
                crate::ui::spinner(&format!(
                    "installing {} missing repo dependencies...",
                    repo_deps.len()
                ))
            });
            emit_progress(
                progress_tx,
                Some(format!(
                    "installing {} build dependencies...",
                    repo_deps.len()
                )),
                Some(format!(":: installing repo deps: {}", repo_deps.join(" "))),
            )
            .await;

            let repo_refs: Vec<&str> = repo_deps.iter().map(String::as_str).collect();
            let pac_args = build_pacman_args(
                &["-S", "--asdeps", "--noconfirm", "--color=never"],
                root,
                config,
                &repo_refs,
            );

            let res = run_priv_pacman(&pac_args, priv_hook, progress_tx.is_some()).await;
            if let Some(sp) = install_spinner {
                sp.finish_and_clear();
            }
            if let Err(e) = res {
                anyhow::bail!(
                    "failed to install missing build dependencies ({}): {e}",
                    repo_deps.join(" ")
                );
            }
        }

        for (raw_dep, aur_dep) in aur_deps {
            if !is_safe_aur_segment(&aur_dep) {
                anyhow::bail!("unsafe AUR dependency name '{aur_dep}'");
            }
            let recheck_args = build_pacman_args(&["-T"], root, config, &[&raw_dep]);
            let still_missing = Command::new("pacman")
                .args(&recheck_args)
                .kill_on_drop(true)
                .status()
                .await
                .is_ok_and(|s| !s.success());
            if !still_missing {
                continue;
            }

            let (_, constraint) = crate::core::conflicts::parse_aur_conflict(&raw_dep);
            let dep_archive =
                build_internal(&aur_dep, constraint.as_deref(), is_verbose, ctx, tracker).await?;
            emit_progress(
                progress_tx,
                Some(format!("installing aur dependency {aur_dep}...")),
                Some(format!(":: installing aur dep {aur_dep}")),
            )
            .await;

            let archive_str = dep_archive.to_string_lossy().into_owned();
            let u_args = build_pacman_args(
                &["-U", "--asdeps", "--noconfirm", "--color=never"],
                root,
                config,
                &[&archive_str],
            );
            if let Err(e) = run_priv_pacman(&u_args, priv_hook, progress_tx.is_some()).await {
                anyhow::bail!("failed to install built AUR dependency '{aur_dep}': {e}");
            }
        }
    }

    let pkg_name = target_pkg_name;

    if is_verbose && progress_tx.is_none() {
        println!(
            "{} [verbose] building {} with native output...",
            "::".blue(),
            pkg_name.bold()
        );
        let mut child = Command::new("makepkg")
            .current_dir(&pkg_dir)
            .args(["-cf", "--noconfirm", "--nocheck"])
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;

        let status = child.wait().await?;
        if !status.success() {
            anyhow::bail!("makepkg failed with code {}", status.code().unwrap_or(1));
        }
    } else {
        let build_spinner = progress_tx
            .is_none()
            .then(|| crate::ui::spinner(&format!("preparing to build {}...", pkg_name.bold())));
        emit_progress(
            progress_tx,
            Some(format!("building {pkg_name}...")),
            Some(format!(":: building {pkg_name} with makepkg")),
        )
        .await;

        let mut child = Command::new("makepkg")
            .current_dir(&pkg_dir)
            .args(["-cf", "--noconfirm", "--nocheck"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("failed to capture stdout"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow::anyhow!("failed to capture stderr"))?;

        let err_handle = tokio::spawn(async move {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes).await;
            String::from_utf8_lossy(&bytes).into_owned()
        });

        let mut saw_build = false;
        crate::core::process::stream_cr_lf_lines(stdout, |raw| {
            let clean = raw.trim();
            if let Some((spinner_msg, tui_msg)) =
                classify_makepkg_phase(clean, pkg_name, &mut saw_build)
            {
                if let Some(ref sp) = build_spinner {
                    sp.set_message(spinner_msg);
                }
                if let Some(ch) = progress_tx {
                    let _ = ch.try_send((Some(tui_msg), None));
                }
            }
        })
        .await;

        let status = child.wait().await?;
        if let Some(sp) = build_spinner {
            sp.finish_and_clear();
        }

        let err_output = err_handle.await.unwrap_or_default();

        if !status.success() {
            anyhow::bail!(
                "makepkg failed (code {}):\n{}",
                status.code().unwrap_or(1),
                err_output.trim().red()
            );
        }
    }

    let pkglist_out = Command::new("makepkg")
        .arg("--packagelist")
        .current_dir(&pkg_dir)
        .kill_on_drop(true)
        .output()
        .await?;

    if pkglist_out.status.success() {
        let pkglist_stdout = String::from_utf8_lossy(&pkglist_out.stdout);
        let mut sibling_archives = Vec::new();
        let mut installed_siblings = HashSet::new();
        for (sib_raw, sib_pkg) in sibling_deps {
            if !installed_siblings.insert(sib_pkg.clone()) {
                continue;
            }
            let recheck_args = build_pacman_args(&["-T"], root, config, &[&sib_raw]);
            let still_missing = Command::new("pacman")
                .args(&recheck_args)
                .kill_on_drop(true)
                .status()
                .await
                .is_ok_and(|s| !s.success());
            if still_missing
                && let Some(sib_archive) = select_built_archive(&pkglist_stdout, &sib_pkg)
            {
                sibling_archives.push(sib_archive.to_string_lossy().into_owned());
            }
        }
        if !sibling_archives.is_empty() {
            let sib_refs: Vec<&str> = sibling_archives.iter().map(String::as_str).collect();
            let u_args = build_pacman_args(
                &["-U", "--asdeps", "--noconfirm", "--color=never"],
                root,
                config,
                &sib_refs,
            );
            if let Err(e) = run_priv_pacman(&u_args, priv_hook, progress_tx.is_some()).await {
                anyhow::bail!("failed to install split package sibling dependencies: {e}");
            }
        }
        if let Some(path) = select_built_archive(&pkglist_stdout, pkg_name) {
            return Ok(path);
        }
    }

    anyhow::bail!("build succeeded but could not locate the .pkg.tar archive")
}

fn aur_client() -> anyhow::Result<reqwest::Client> {
    // AUR RPC gates empty User-Agent requests behind an Anubis HTML challenge.
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(concat!("haj/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(Into::into)
}

async fn search_with_by(query: &str, by: &str) -> anyhow::Result<AurResponse> {
    let mut url = reqwest::Url::parse("https://aur.archlinux.org/rpc/v5/search/")?;
    url.path_segments_mut()
        .map_err(|()| anyhow::anyhow!("invalid base URL"))?
        .push(query);
    url.query_pairs_mut().append_pair("by", by);

    let response = aur_client()?.get(url).send().await?.error_for_status()?;
    let data = response.json::<AurResponse>().await?;
    Ok(data)
}

pub async fn search(query: &str) -> anyhow::Result<AurResponse> {
    search_with_by(query, "name").await
}

pub async fn info(packages: &[&str]) -> anyhow::Result<AurResponse> {
    if packages.is_empty() {
        return Ok(AurResponse {
            results: Vec::new(),
        });
    }
    let mut url = reqwest::Url::parse("https://aur.archlinux.org/rpc/v5/info")?;
    {
        let mut qp = url.query_pairs_mut();
        for pkg in packages {
            qp.append_pair("arg[]", pkg);
        }
    }

    let response = aur_client()?.get(url).send().await?.error_for_status()?;
    let data = response.json::<AurResponse>().await?;
    Ok(data)
}

pub fn is_newer(remote: &str, local: &str) -> bool {
    crate::core::pacman::vercmp(remote, local) == std::cmp::Ordering::Greater
}

pub fn is_git_package(name: &str) -> bool {
    name.ends_with("-git")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitSource {
    pub url: String,
    pub git_ref: String,
    pub dir_name: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct DevelEntry {
    version: String,
    commits: Vec<TrackedGitCommit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TrackedGitCommit {
    url: String,
    git_ref: String,
    sha: String,
}

pub(crate) fn parse_srcinfo_git_sources(srcinfo: &str, arch: &str) -> Vec<GitSource> {
    let arch_source_key = format!("source_{arch}");
    let mut sources = Vec::new();
    let mut seen = HashSet::new();

    for raw in srcinfo.lines() {
        let Some((key, val)) = raw.trim().split_once(" = ") else {
            continue;
        };
        let key = key.trim();
        if key != "source" && key != arch_source_key {
            continue;
        }
        let val = val.trim();
        let (alias, uri) = match val.split_once("::") {
            Some((left, right)) if !left.contains("://") => {
                (Some(left.trim().to_string()), right.trim())
            }
            _ => (None, val),
        };
        let (base, frag) = uri.split_once('#').unwrap_or((uri, ""));
        let repo_url = if let Some(rest) = base.strip_prefix("git+") {
            rest
        } else if base.starts_with("git://") {
            base
        } else {
            continue;
        };
        let clean_url = repo_url.split('?').next().unwrap_or(repo_url).trim();
        if clean_url.is_empty()
            || clean_url.starts_with('-')
            || clean_url
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            continue;
        }

        let frag_clean = frag.split('?').next().unwrap_or(frag).trim();
        if frag_clean.starts_with("commit=") || frag_clean.starts_with("tag=") {
            continue;
        }
        let git_ref = if let Some(branch) = frag_clean.strip_prefix("branch=") {
            let b = branch.trim();
            if b.is_empty() {
                "HEAD".to_string()
            } else if b.starts_with('-') || b.chars().any(|c| c.is_whitespace() || c.is_control()) {
                continue;
            } else {
                format!("refs/heads/{b}")
            }
        } else {
            "HEAD".to_string()
        };

        let dir_name = match alias.filter(|a| !a.is_empty()) {
            Some(a) => {
                if !is_safe_aur_segment(&a) {
                    continue;
                }
                Some(a)
            }
            None => clean_url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .map(|s| s.strip_suffix(".git").unwrap_or(s).to_string())
                .filter(|s| is_safe_aur_segment(s)),
        };

        let key_pair = (clean_url.to_string(), git_ref.clone());
        if seen.insert(key_pair) {
            sources.push(GitSource {
                url: clean_url.to_string(),
                git_ref,
                dir_name,
            });
        }
    }
    sources
}

pub(crate) fn extract_git_hash_from_version(ver: &str) -> Option<String> {
    let no_epoch = ver.split_once(':').map_or(ver, |(_, rest)| rest);
    let base = no_epoch.rsplit_once('-').map_or(no_epoch, |(b, _)| b);
    for seg in base.split(['.', '_', '+', '-']).rev() {
        let (had_g, hex) = if let Some(rest) = seg.strip_prefix('g') {
            (true, rest)
        } else {
            (false, seg)
        };
        if hex.len() >= 7
            && hex.len() <= 40
            && hex.bytes().all(|b| b.is_ascii_hexdigit())
            && (had_g || hex.bytes().any(|b| matches!(b, b'a'..=b'f' | b'A'..=b'F')))
        {
            return Some(hex.to_ascii_lowercase());
        }
    }
    None
}

fn devel_state_path_from_env(xdg_data: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    xdg_data
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share"))
        })
        .map(|base| base.join("haj").join("devel.json"))
}

fn devel_state_path() -> Option<PathBuf> {
    devel_state_path_from_env(
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )
}

fn load_devel_state() -> HashMap<String, DevelEntry> {
    let Some(path) = devel_state_path() else {
        return HashMap::new();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, DevelEntry>>(&s).ok())
        .unwrap_or_default()
}

fn save_devel_state(state: &HashMap<String, DevelEntry>) {
    let Some(path) = devel_state_path() else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let tmp = parent.join(format!("devel.json.tmp-{}", std::process::id()));
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

async fn fetch_srcinfo_for_base(pkg_base: &str) -> Option<String> {
    if !is_safe_aur_segment(pkg_base) {
        return None;
    }
    if let Ok(client) = aur_client() {
        let url = format!("https://aur.archlinux.org/cgit/aur.git/plain/.SRCINFO?h={pkg_base}");
        if let Ok(Ok(resp)) =
            tokio::time::timeout(Duration::from_secs(10), client.get(url).send()).await
            && resp.status().is_success()
            && let Ok(text) = resp.text().await
            && text.contains("pkgbase =")
        {
            return Some(text);
        }
    }
    let cached = crate::config::resolve_aur_cache_dir()
        .join(pkg_base)
        .join(".SRCINFO");
    tokio::fs::read_to_string(cached).await.ok()
}

async fn ls_remote_commit(url: &str, git_ref: &str) -> Option<String> {
    if url.starts_with('-') || git_ref.starts_with('-') {
        return None;
    }
    let cmd_fut = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["ls-remote", "--", url, git_ref])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(10), cmd_fut)
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().next())
        .filter(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
}

async fn resolve_local_or_remote_commit(pkg_dir: Option<&Path>, src: &GitSource) -> Option<String> {
    if let Some(dir) = pkg_dir
        && let Some(ref sub) = src.dir_name
        && is_safe_aur_segment(sub)
        && !src.git_ref.starts_with('-')
    {
        let repo_dir = dir.join(sub);
        if repo_dir.exists()
            && let Ok(out) = Command::new("git")
                .args([
                    "-C",
                    &repo_dir.to_string_lossy(),
                    "rev-parse",
                    "--",
                    &src.git_ref,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .output()
                .await
            && out.status.success()
        {
            let sha = String::from_utf8_lossy(&out.stdout)
                .trim()
                .to_ascii_lowercase();
            if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(sha);
            }
        }
    }
    ls_remote_commit(&src.url, &src.git_ref).await
}

async fn collect_git_commits(
    sources: &[GitSource],
    pkg_dir: Option<&Path>,
) -> Vec<TrackedGitCommit> {
    let mut commits = Vec::new();
    for src in sources {
        if let Some(sha) = resolve_local_or_remote_commit(pkg_dir, src).await {
            commits.push(TrackedGitCommit {
                url: src.url.clone(),
                git_ref: src.git_ref.clone(),
                sha,
            });
        }
    }
    commits
}

fn detect_git_update_label(
    local_ver: &str,
    recorded: Option<&DevelEntry>,
    live_commits: &[TrackedGitCommit],
) -> Option<String> {
    let primary = live_commits.first()?;
    let short = &primary.sha[..primary.sha.len().min(7)];

    if let Some(entry) = recorded
        && entry.version == local_ver
        && !entry.commits.is_empty()
    {
        let changed = live_commits.iter().any(|live| {
            entry
                .commits
                .iter()
                .find(|saved| saved.url == live.url && saved.git_ref == live.git_ref)
                .is_none_or(|saved| saved.sha != live.sha)
        });
        return changed.then(|| format!("latest ({short})"));
    }

    if let Some(local_hex) = extract_git_hash_from_version(local_ver) {
        if primary.sha.starts_with(&local_hex) {
            return None;
        }
        return Some(format!("latest ({short})"));
    }

    Some(format!("latest ({short})"))
}

/// Check installed `-git` packages `(pkg_name, pkg_base, local_ver)` for upstream git commits.
pub async fn check_git_updates(candidates: &[(String, String, String)]) -> HashMap<String, String> {
    if candidates.is_empty() {
        return HashMap::new();
    }

    let state = std::sync::Arc::new(load_devel_state());
    let mut bases: Vec<String> = candidates
        .iter()
        .map(|(_, base, _)| base.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    bases.sort();

    let mut base_tasks = tokio::task::JoinSet::new();
    for base in bases {
        base_tasks.spawn(async move {
            let commits = match fetch_srcinfo_for_base(&base).await {
                Some(srcinfo) => {
                    let sources = parse_srcinfo_git_sources(&srcinfo, std::env::consts::ARCH);
                    collect_git_commits(&sources, None).await
                }
                None => Vec::new(),
            };
            (base, commits)
        });
    }

    let mut commits_by_base: HashMap<String, Vec<TrackedGitCommit>> = HashMap::new();
    while let Some(res) = base_tasks.join_next().await {
        if let Ok((base, commits)) = res {
            commits_by_base.insert(base, commits);
        }
    }

    let mut updates = HashMap::new();
    for (name, base, local_ver) in candidates {
        if let Some(live_commits) = commits_by_base.get(base)
            && let Some(label) = detect_git_update_label(local_ver, state.get(name), live_commits)
        {
            updates.insert(name.clone(), label);
        }
    }
    updates
}

/// Record upstream git commits for an installed `-git` package after `pacman -U` succeeds.
pub async fn record_devel_installed(pkg_name: &str, archive_path: &Path) {
    if !is_git_package(pkg_name) {
        return;
    }
    let Some(fname) = archive_path.file_name().and_then(|s| s.to_str()) else {
        return;
    };
    let Some((_, built_ver)) = crate::core::downgrade::parse_package_filename(fname) else {
        return;
    };

    let pkg_base = resolve_package_base(pkg_name).await;
    if !is_safe_aur_segment(&pkg_base) {
        return;
    }
    let pkg_dir = crate::config::resolve_aur_cache_dir().join(&pkg_base);
    let srcinfo = match tokio::fs::read_to_string(pkg_dir.join(".SRCINFO")).await {
        Ok(s) => s,
        Err(_) => match fetch_srcinfo_for_base(&pkg_base).await {
            Some(s) => s,
            None => return,
        },
    };
    let sources = parse_srcinfo_git_sources(&srcinfo, std::env::consts::ARCH);
    if sources.is_empty() {
        return;
    }
    let commits = collect_git_commits(&sources, Some(&pkg_dir)).await;
    if commits.is_empty() {
        return;
    }

    let mut state = load_devel_state();
    state.insert(
        pkg_name.to_string(),
        DevelEntry {
            version: built_ver.to_string(),
            commits,
        },
    );
    save_devel_state(&state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_srcinfo_depends_handles_arch_and_dedup() {
        let srcinfo = "\
pkgbase = demo
\tdepends = glibc
\tdepends_x86_64 = zlib>=1.3
\tdepends_aarch64 = ignored-other-arch
\tmakedepends = cargo
\tmakedepends = glibc
\tmakedepends_x86_64 = git
";
        assert_eq!(
            parse_srcinfo_depends(srcinfo, "x86_64"),
            vec!["glibc", "zlib>=1.3", "cargo", "git"]
        );
        assert_eq!(strip_dep_constraint("zlib>=1.3"), "zlib");
    }

    #[test]
    fn test_select_built_archive_prefers_non_debug_existing_file() {
        let unique = format!("haj-aur-test-{}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let debug_pkg = dir.join("demo-debug-1.0-1-x86_64.pkg.tar.zst");
        let sibling_pkg = dir.join("demo-common-1.0-1-x86_64.pkg.tar.zst");
        let main_pkg = dir.join("demo-1.0-1-x86_64.pkg.tar.zst");
        std::fs::write(&debug_pkg, b"dbg").unwrap();
        std::fs::write(&sibling_pkg, b"common").unwrap();
        std::fs::write(&main_pkg, b"main").unwrap();

        let packagelist = format!(
            "{}\n{}\n{}\n",
            debug_pkg.display(),
            sibling_pkg.display(),
            main_pkg.display()
        );
        assert_eq!(select_built_archive(&packagelist, "demo"), Some(main_pkg));
        assert_eq!(
            select_built_archive(&packagelist, "demo-common"),
            Some(sibling_pkg)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_srcinfo_git_sources_and_hash_extraction() {
        let srcinfo = "\
pkgbase = uutils-coreutils-git
\tsource = uutils-coreutils::git+https://github.com/uutils/coreutils.git
\tsource_x86_64 = git+https://example.org/extra.git#branch=next?signed
\tsource = pinned::git+https://example.org/pinned.git#tag=v1.0
\tsource = https://example.org/release.tar.gz
";
        let sources = parse_srcinfo_git_sources(srcinfo, "x86_64");
        assert_eq!(
            sources,
            vec![
                GitSource {
                    url: "https://github.com/uutils/coreutils.git".into(),
                    git_ref: "HEAD".into(),
                    dir_name: Some("uutils-coreutils".into()),
                },
                GitSource {
                    url: "https://example.org/extra.git".into(),
                    git_ref: "refs/heads/next".into(),
                    dir_name: Some("extra".into()),
                },
            ]
        );

        assert_eq!(
            extract_git_hash_from_version("0.12.0.r1207.ge53e993-1"),
            Some("e53e993".into())
        );
        assert_eq!(
            extract_git_hash_from_version("257.42648f9-1"),
            Some("42648f9".into())
        );
        assert_eq!(extract_git_hash_from_version("20261129.r12-1"), None);
    }

    #[test]
    fn test_detect_git_update_label_cases() {
        let live = vec![TrackedGitCommit {
            url: "https://github.com/uutils/coreutils.git".into(),
            git_ref: "HEAD".into(),
            sha: "abcdef1234567890abcdef1234567890abcdef12".into(),
        }];

        // Same hash in local version without saved state -> up to date.
        assert_eq!(
            detect_git_update_label("0.12.0.r1207.gabcdef1-1", None, &live),
            None
        );
        // Different hash in local version without saved state -> update available.
        assert_eq!(
            detect_git_update_label("0.12.0.r1200.ge53e993-1", None, &live),
            Some("latest (abcdef1)".into())
        );
        // Recorded commit matches live commit -> up to date even without hash in pkgver.
        let saved_same = DevelEntry {
            version: "20261129.r12-1".into(),
            commits: live.clone(),
        };
        assert_eq!(
            detect_git_update_label("20261129.r12-1", Some(&saved_same), &live),
            None
        );
        // Recorded commit changed -> update available.
        let saved_old = DevelEntry {
            version: "20261129.r12-1".into(),
            commits: vec![TrackedGitCommit {
                url: "https://github.com/uutils/coreutils.git".into(),
                git_ref: "HEAD".into(),
                sha: "1111111234567890abcdef1234567890abcdef12".into(),
            }],
        };
        assert_eq!(
            detect_git_update_label("20261129.r12-1", Some(&saved_old), &live),
            Some("latest (abcdef1)".into())
        );
    }

    #[test]
    fn test_classify_makepkg_phase_with_and_without_build_fn() {
        let mut saw_build = false;
        assert_eq!(
            classify_makepkg_phase(
                "==> Starting pkgver()...",
                "uutils-coreutils-git",
                &mut saw_build
            )
            .map(|(_, t)| t),
            Some("updating version for uutils-coreutils-git...".into())
        );
        assert_eq!(
            classify_makepkg_phase(
                "==> Starting package()...",
                "uutils-coreutils-git",
                &mut saw_build
            )
            .map(|(_, t)| t),
            Some("building & packaging uutils-coreutils-git...".into())
        );
        assert_eq!(
            classify_makepkg_phase(
                "==> Tidying install...",
                "uutils-coreutils-git",
                &mut saw_build
            )
            .map(|(s, _)| s),
            Some("packaging binary...".into())
        );

        let mut split_saw_build = false;
        assert_eq!(
            classify_makepkg_phase("==> Starting build()...", "demo", &mut split_saw_build)
                .map(|(_, t)| t),
            Some("compiling demo...".into())
        );
        assert!(split_saw_build);
        assert_eq!(
            classify_makepkg_phase(
                "==> Starting package_demo()...",
                "demo",
                &mut split_saw_build
            )
            .map(|(s, _)| s),
            Some("packaging binary...".into())
        );
    }

    #[test]
    fn test_aur_segment_git_source_and_devel_path_guards() {
        assert!(is_safe_aur_segment("yay-bin"));
        assert!(is_safe_aur_segment("libc++"));
        assert!(!is_safe_aur_segment(""));
        assert!(!is_safe_aur_segment("."));
        assert!(!is_safe_aur_segment(".."));
        assert!(!is_safe_aur_segment("-upload-pack"));
        assert!(!is_safe_aur_segment("../escape"));
        assert!(!is_safe_aur_segment("foo/bar"));

        let poisoned = "\
pkgbase = demo
source = git+--upload-pack=/tmp/pwn.sh
source = good::git+https://example.com/repo.git#branch=--upload-pack=pwn
source = ../../etc::git+https://example.com/evil.git
source = valid::git+https://example.com/valid.git#branch=main
";
        let sources = parse_srcinfo_git_sources(poisoned, "x86_64");
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].url, "https://example.com/valid.git");
        assert_eq!(sources[0].git_ref, "refs/heads/main");
        assert_eq!(sources[0].dir_name.as_deref(), Some("valid"));

        assert_eq!(devel_state_path_from_env(None, None), None);
        assert_eq!(devel_state_path_from_env(Some(""), Some("")), None);
        assert_eq!(
            devel_state_path_from_env(None, Some("/home/alice")),
            Some(PathBuf::from("/home/alice/.local/share/haj/devel.json"))
        );
    }

    #[test]
    fn test_build_tracker_allows_diamonds_and_rejects_cycles() {
        let mut tracker = BuildTracker::default();
        assert!(matches!(tracker.enter("a"), Ok(VisitState::Proceed)));
        assert!(matches!(tracker.enter("b"), Ok(VisitState::Proceed)));
        // Cycle: a -> b -> a
        assert!(tracker.enter("a").is_err());

        // Diamond: b finishes cleanly; a depends on c which also depends on b.
        let b_path = PathBuf::from("/tmp/b-1.0.pkg.tar.zst");
        tracker.exit_ok("b", b_path.clone());
        assert!(matches!(tracker.enter("c"), Ok(VisitState::Proceed)));
        match tracker.enter("b").unwrap() {
            VisitState::Cached(p) => assert_eq!(p, b_path),
            VisitState::Proceed => panic!("expected cached build for diamond dependency"),
        }
        let c_path = PathBuf::from("/tmp/c-1.0.pkg.tar.zst");
        tracker.exit_ok("c", c_path);
        tracker.exit_ok("a", PathBuf::from("/tmp/a-1.0.pkg.tar.zst"));
    }

    #[test]
    fn test_split_pkgbase_versioned_deps_provides_and_pacman_path_args() {
        let split_srcinfo = "\
pkgbase = split-demo
\tmakedepends = cargo
pkgname = split-lib
\tprovides = demo-core=2.0
pkgname = split-bin
\tdepends = demo-core>=2.0
\tdepends = split-bin
\tdepends = other-aur>=1.5
";
        let split_outputs = parse_srcinfo_split_outputs(split_srcinfo);
        assert_eq!(
            split_outputs.get("split-lib").map(String::as_str),
            Some("split-lib")
        );
        assert_eq!(
            split_outputs.get("demo-core").map(String::as_str),
            Some("split-lib")
        );
        assert_eq!(
            plan_non_repo_dep("demo-core>=2.0", &split_outputs, "split-bin"),
            Some(MissingDepPlan::Sibling {
                raw: "demo-core>=2.0".to_string(),
                pkg: "split-lib".to_string()
            })
        );
        assert_eq!(
            plan_non_repo_dep("split-bin", &split_outputs, "split-bin"),
            None
        );
        assert_eq!(
            plan_non_repo_dep("other-aur>=1.5", &split_outputs, "split-bin"),
            Some(MissingDepPlan::Aur {
                raw: "other-aur>=1.5".to_string(),
                name: "other-aur".to_string()
            })
        );

        let candidates = vec![
            AurPackage {
                name: "virt-git".to_string(),
                package_base: Some("virt-git".to_string()),
                version: "1.0-1".to_string(),
                description: None,
                num_votes: 10,
                conflicts: vec![],
                depends: vec![],
                opt_depends: vec![],
                provides: vec!["virt=1.0".to_string()],
            },
            AurPackage {
                name: "virt-bin".to_string(),
                package_base: Some("virt-bin-base".to_string()),
                version: "2.1-1".to_string(),
                description: None,
                num_votes: 50,
                conflicts: vec![],
                depends: vec![],
                opt_depends: vec![],
                provides: vec!["virt=2.1".to_string()],
            },
            AurPackage {
                name: "virt-popular-unversioned".to_string(),
                package_base: None,
                version: "1.0-1".to_string(),
                description: None,
                num_votes: 999,
                conflicts: vec![],
                depends: vec![],
                opt_depends: vec![],
                provides: vec!["virt".to_string()],
            },
        ];
        assert_eq!(
            select_best_provider(&candidates, "virt", Some(">=2.0")).map(|p| p.name.as_str()),
            Some("virt-bin")
        );
        assert_eq!(
            select_best_provider(&candidates, "virt", None).map(|p| p.name.as_str()),
            Some("virt-popular-unversioned")
        );

        assert_eq!(
            build_pacman_args(
                &["-T"],
                Some("/mnt"),
                Some("/etc/custom.conf"),
                &["foo>=2.0"]
            ),
            vec![
                "-T",
                "--config",
                "/etc/custom.conf",
                "--root",
                "/mnt",
                "--",
                "foo>=2.0"
            ]
        );
    }
}
