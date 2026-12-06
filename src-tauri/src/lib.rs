mod inspect;
mod models;
mod python;
mod runner;
mod store;
mod util;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State};

use models::*;
use runner::{log_command, Jobs};
use store::Store;
use util::*;

pub struct AppState {
    settings: Mutex<Settings>,
    settings_path: PathBuf,
    app_data: PathBuf,
    env: Mutex<Option<PythonEnv>>,
    jobs: Arc<Jobs>,
    /// Why the last automatic setup failed (cleared when a new one starts).
    setup_error: Mutex<Option<String>>,
}

impl AppState {
    fn store(&self) -> Store {
        Store::new(&self.settings.lock().unwrap().workspace_dir)
    }
    fn python(&self) -> Option<String> {
        self.settings.lock().unwrap().python_path.clone()
    }
    /// Select an interpreter. The settings lock is held across the read, the file
    /// write and the update, so a concurrent `set_settings` (or a second writer)
    /// can neither undo this nor interleave writes to settings.json.
    fn set_python(&self, python: String) -> Res<()> {
        let mut guard = self.settings.lock().unwrap();
        let mut s = guard.clone();
        s.python_path = Some(python);
        write_json(&self.settings_path, &s)?;
        *guard = s;
        Ok(())
    }
}

type S<'a> = State<'a, AppState>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(e)?
}

// ------------------------------------------------------------------ settings

#[tauri::command]
fn get_settings(state: S) -> Settings {
    state.settings.lock().unwrap().clone()
}

/// Expand a leading `~` and trim stray whitespace from a typed path.
fn clean_path(p: &str) -> PathBuf {
    let p = p.trim();
    if let Some(h) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from) {
        if p == "~" {
            return h;
        }
        if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
            return h.join(rest);
        }
    }
    PathBuf::from(p)
}

/// Check a workspace folder: absolute, not a file, creatable and writable.
fn check_workspace(ws: &Path) -> Res<()> {
    if ws.as_os_str().is_empty() || !ws.is_absolute() {
        return Err(format!("Workspace folder must be a full path (e.g. {}), not '{}'.",
            if cfg!(windows) { "C:\\Users\\me\\miTEA-HiRes" } else { "/Users/me/miTEA-HiRes" }, ws.display()));
    }
    if ws.exists() && !ws.is_dir() {
        return Err(format!("{} is a file, not a folder.", ws.display()));
    }
    Store::new(ws).ensure().map_err(|err| format!("Cannot create the workspace in {}: {err}", ws.display()))?;
    // create_dir_all succeeds on an existing read-only folder; prove we can write.
    let probe = ws.join("logs").join(".write-test");
    std::fs::write(&probe, b"").map_err(|err| format!("Workspace folder is not writable: {err}"))?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

/// A chosen interpreter: a venv / conda folder is accepted and resolved to its python.
fn resolve_python(p: &str) -> Res<String> {
    let path = clean_path(p);
    let path = if path.is_dir() {
        let inside = ["bin/python3", "bin/python", "Scripts/python.exe", "python.exe"]
            .iter()
            .map(|c| path.join(c))
            .find(|c| c.is_file());
        inside.ok_or_else(|| format!("{} is a folder without a Python interpreter in it.", path.display()))?
    } else {
        path
    };
    if !path.is_file() {
        return Err(format!("Python interpreter not found: {}", path.display()));
    }
    Ok(path.to_string_lossy().into())
}

#[tauri::command]
fn set_settings(state: S, mut settings: Settings) -> Res<Settings> {
    let ws = clean_path(&settings.workspace_dir);
    let ws_changed = ws != clean_path(&state.settings.lock().unwrap().workspace_dir);
    if ws_changed && (!state.jobs.active_runs().is_empty() || state.jobs.setup.lock().unwrap().is_some()) {
        return Err("Runs or an environment setup are still active. Wait for them (or stop them) before moving the workspace.".into());
    }
    check_workspace(&ws)?;
    settings.workspace_dir = ws.to_string_lossy().into();
    // The interpreter is chosen by automatic setup or `use_python`, never by this form:
    // a Settings window opened before setup finished must not overwrite its result.
    // Hold the lock from reading it to storing the result, so a setup finishing in
    // between is not overwritten either.
    let mut guard = state.settings.lock().unwrap();
    settings.python_path = guard.python_path.clone();
    write_json(&state.settings_path, &settings)?;
    *guard = settings.clone();
    Ok(settings)
}

// ------------------------------------------------------------------ python

#[tauri::command]
async fn detect_pythons(state: S<'_>) -> Res<Vec<PythonEnv>> {
    let app_data = state.app_data.clone();
    blocking(move || {
        let mut seen = std::collections::HashSet::new();
        Ok(python::candidates(&app_data)
            .iter()
            .map(|p| python::probe(p, &app_data))
            .filter(|env| env.error.is_none() && seen.insert(env.path.clone()))
            .collect())
    })
    .await
}

#[tauri::command]
async fn get_env(state: S<'_>, refresh: bool) -> Res<Option<PythonEnv>> {
    if !refresh {
        if let Some(env) = state.env.lock().unwrap().clone() {
            return Ok(Some(env));
        }
    }
    let Some(py) = state.python() else { return Ok(None) };
    let app_data = state.app_data.clone();
    let env = blocking(move || Ok(python::probe(&py, &app_data))).await?;
    *state.env.lock().unwrap() = Some(env.clone());
    Ok(Some(env))
}

/// Probe an interpreter the user browsed to or typed, before it is saved.
#[tauri::command]
async fn probe_python(state: S<'_>, path: String) -> Res<PythonEnv> {
    let app_data = state.app_data.clone();
    blocking(move || {
        let py = resolve_python(&path)?;
        Ok(python::probe(&py, &app_data))
    })
    .await
}

/// Job id of the environment setup in progress, if any (so a reopened Settings window
/// shows it instead of offering to start a second one).
#[tauri::command]
fn setup_status(state: S) -> Option<String> {
    state.jobs.setup.lock().unwrap().clone()
}

struct Step {
    label: String,
    prog: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

fn step(label: &str, prog: impl Into<String>, args: &[&str], env: &[(String, String)]) -> Step {
    Step { label: label.into(), prog: prog.into(), args: args.iter().map(|s| s.to_string()).collect(), env: env.to_vec() }
}

/// Run setup steps in order on a background thread, logging each one to the command log.
/// If xlmhg's compiled extension is still missing afterwards, try to build it (needs a
/// C compiler). Emits `setup-finished` with the interpreter that was set up.
fn run_setup(app: AppHandle, state: &AppState, steps: Vec<Step>, target_py: String) -> Res<String> {
    let store = state.store();
    let jobs = state.jobs.clone();
    let app_data = state.app_data.clone();
    let log = store.root.join("logs").join(format!("setup-{}.log", new_id()));
    let gid = new_id();
    let group = gid.clone();
    {
        // Claim the setup slot; a second click (or a second window) is refused.
        let mut slot = jobs.setup.lock().unwrap();
        if slot.is_some() {
            return Err("Setup is already running. Its progress is shown in the command log.".into());
        }
        if !jobs.active_runs().is_empty() {
            return Err("Runs are queued or running. Setup replaces the Python they use: wait for them or stop them first.".into());
        }
        *slot = Some(gid.clone());
    }
    std::thread::spawn(move || {
        let run = |i: usize, s: &Step| -> bool {
            let mut entry = CommandEntry {
                id: format!("{gid}-{i}"),
                project_id: None,
                kind: "setup".into(),
                label: s.label.clone(),
                command: shell_join(&s.prog, &s.args),
                cwd: None,
                status: "running".into(),
                started: now(),
                ended: None,
                exit_code: None,
                log_file: Some(log.to_string_lossy().into()),
            };
            log_command(&app, &store, &entry);
            let _ = append_line(&log, &format!("$ {}", entry.command));
            let mut cmd = Command::new(&s.prog);
            cmd.args(&s.args);
            for (k, v) in &s.env {
                cmd.env(k, v);
            }
            let res = runner::run_streaming(&app, &jobs, &gid, cmd, &log);
            entry.ended = Some(now());
            match res {
                Ok(code) => {
                    entry.exit_code = code;
                    entry.status = if code == Some(0) { "succeeded".into() } else { "failed".into() };
                }
                Err(err) => {
                    entry.status = "failed".into();
                    let _ = append_line(&log, &err);
                }
            }
            log_command(&app, &store, &entry);
            entry.status == "succeeded"
        };
        let mut failed_step: Option<String> = None;
        let mut ok = true;
        for (i, s) in steps.iter().enumerate() {
            if !run(i, s) {
                ok = false;
                failed_step = Some(s.label.clone());
                break;
            }
        }
        if ok && !python::probe(&target_py, &app_data).xlmhg_compiled {
            let fix = step("Build xlmhg C extension (no prebuilt wheel; needs a C compiler)", target_py.clone(), &["-c", python::FIX_XLMHG], &[]);
            ok = run(steps.len(), &fix) && python::probe(&target_py, &app_data).xlmhg_compiled;
            if !ok {
                failed_step = Some(fix.label.clone());
            }
        }
        // Select the new interpreter here rather than in the Settings window, which may
        // have been closed (or reopened) while setup was running.
        if ok {
            let st = app.state::<AppState>();
            let _ = st.set_python(target_py.clone());
            *st.env.lock().unwrap() = None;
        }
        if !ok {
            let tail = std::fs::read_to_string(&log).unwrap_or_default();
            let last = tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            let offline = tail.contains("dns error") || tail.contains("Failed to fetch") || tail.contains("Could not connect")
                || tail.contains("network") || tail.contains("timed out");
            let msg = format!(
                "“{}” failed.{} {}",
                failed_step.unwrap_or_else(|| "Setup".into()),
                if offline { " The computer seems to be offline or a firewall blocks downloads; an internet connection is needed once." } else { "" },
                last.chars().take(300).collect::<String>()
            );
            *app.state::<AppState>().setup_error.lock().unwrap() = Some(msg);
        }
        *jobs.setup.lock().unwrap() = None;
        let _ = app.emit("setup-finished", serde_json::json!({ "jobId": gid, "ok": ok, "python": target_py }));
    });
    Ok(group)
}

/// Locate uv: the copy bundled next to the app executable, else a user install.
fn find_uv() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "uv.exe" } else { "uv" };
    let mut c = vec![];
    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            c.push(dir.join(exe));
        }
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if let Some(h) = home {
        c.push(h.join(".local/bin").join(exe));
        c.push(h.join(".cargo/bin").join(exe));
    }
    c.push(PathBuf::from("/opt/homebrew/bin/uv"));
    c.push(PathBuf::from("/usr/local/bin/uv"));
    if let Some(path) = std::env::var_os("PATH") {
        c.extend(std::env::split_paths(&path).map(|d| d.join(exe)));
    }
    c.into_iter().find(|p| p.is_file())
}

/// Folder with prebuilt xlmhg wheels shipped with the app.
fn wheels_dir(app: &AppHandle) -> Option<PathBuf> {
    let bundled = app.path().resource_dir().ok().map(|d| d.join("wheels"));
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join("wheels");
    [bundled, Some(dev)].into_iter().flatten().find(|d| d.is_dir())
}

pub const PYTHON_VERSION: &str = "3.10";
pub const MITEA_PIN: &str = "mitea-hires==0.0.19";
pub const SETUPTOOLS_PIN: &str = "setuptools<81";

/// One click, no prerequisites: uv downloads a standalone Python 3.10 into the app's data
/// folder, creates a private venv, and installs the pinned miTEA-HiRes plus the bundled
/// xlmhg wheel. Nothing outside the app's data folder is touched.
#[tauri::command]
fn auto_setup(app: AppHandle, state: S) -> Res<String> {
    start_auto_setup(&app, &state)
}

fn start_auto_setup(app: &AppHandle, state: &AppState) -> Res<String> {
    *state.setup_error.lock().unwrap() = None;
    let uv = find_uv().ok_or("The bundled 'uv' tool is missing from this build. Use Advanced setup with an existing Python 3.8–3.10.")?;
    let uv = uv.to_string_lossy().to_string();
    let venv_dir = state.app_data.join("python-env");
    let venv_py = python::managed_venv_python(&state.app_data).to_string_lossy().to_string();
    let env = vec![
        ("UV_PYTHON_INSTALL_DIR".to_string(), state.app_data.join("python").to_string_lossy().to_string()),
        ("UV_CACHE_DIR".to_string(), state.app_data.join("uv-cache").to_string_lossy().to_string()),
        ("UV_NO_CONFIG".to_string(), "1".to_string()),
    ];
    let venv = venv_dir.to_string_lossy().to_string();
    let mut install: Vec<String> = vec!["pip".into(), "install".into(), "--python".into(), venv_py.clone()];
    if let Some(w) = wheels_dir(app) {
        install.push("--find-links".into());
        install.push(w.to_string_lossy().into());
    }
    // xlmhg imports pkg_resources, which setuptools ≥ 81 no longer ships.
    install.extend([MITEA_PIN.to_string(), "xlmhg==2.5.4".to_string(), SETUPTOOLS_PIN.to_string()]);
    let steps = vec![
        step("Download Python 3.10", uv.clone(), &["python", "install", PYTHON_VERSION], &env),
        step("Create private Python environment", uv.clone(),
            &["venv", "--clear", "--seed", "--managed-python", "--python", PYTHON_VERSION, &venv], &env),
        Step {
            label: "Install miTEA-HiRes".into(),
            prog: uv.clone(),
            args: install,
            env: env.clone(),
        },
    ];
    run_setup(app.clone(), state, steps, venv_py)
}

fn env_ready(env: &PythonEnv) -> bool {
    env.error.is_none() && env.mitea_version.is_some() && env.xlmhg_compiled
}

#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct EnvStatus {
    /// "ready" | "installing" | "failed" | "unavailable"
    state: String,
    env: Option<PythonEnv>,
    message: Option<String>,
}

/// Make sure a working analysis engine exists, installing it automatically if needed.
/// Order: the selected interpreter → the app's own environment → automatic setup.
/// `retry` restarts setup after a failure; without it a failure is reported, not retried.
#[tauri::command]
async fn ensure_env(app: AppHandle, state: S<'_>, retry: bool) -> Res<EnvStatus> {
    let status = |s: &str, env: Option<PythonEnv>, m: Option<String>| EnvStatus { state: s.into(), env, message: m };
    if state.jobs.setup.lock().unwrap().is_some() {
        return Ok(status("installing", None, None));
    }
    let app_data = state.app_data.clone();
    let current = state.python();
    let managed = python::managed_venv_python(&app_data);
    let (cur_env, managed_env) = blocking(move || {
        let cur = current.map(|p| python::probe(&p, &app_data));
        let man = if managed.is_file() { Some(python::probe(&managed.to_string_lossy(), &app_data)) } else { None };
        Ok((cur, man))
    })
    .await?;
    if let Some(env) = cur_env.filter(env_ready) {
        *state.env.lock().unwrap() = Some(env.clone());
        return Ok(status("ready", Some(env), None));
    }
    if let Some(env) = managed_env.filter(env_ready) {
        state.set_python(env.path.clone())?;
        *state.env.lock().unwrap() = Some(env.clone());
        return Ok(status("ready", Some(env), None));
    }
    if let Some(err) = state.setup_error.lock().unwrap().clone() {
        if !retry {
            return Ok(status("failed", None, Some(err)));
        }
    }
    if find_uv().is_none() {
        return Ok(status("unavailable", None, Some(
            "This build does not include its installer tool. Choose an existing Python 3.8–3.10 in Settings → Advanced.".into(),
        )));
    }
    match start_auto_setup(&app, &state) {
        Ok(_) => Ok(status("installing", None, None)),
        // Another call (a second window, or React StrictMode running the launch effect
        // twice) started setup while this one was probing: that is not a failure.
        Err(_) if state.jobs.setup.lock().unwrap().is_some() => Ok(status("installing", None, None)),
        Err(e) => Ok(status("failed", None, Some(e))),
    }
}

/// Advanced: switch to an existing interpreter. It must already run miTEA-HiRes;
/// `None` goes back to the app's own environment.
#[tauri::command]
async fn use_python(state: S<'_>, path: Option<String>) -> Res<PythonEnv> {
    if state.jobs.setup.lock().unwrap().is_some() || !state.jobs.active_runs().is_empty() {
        return Err("Wait until setup and runs have finished before switching Python.".into());
    }
    let app_data = state.app_data.clone();
    let path = match path {
        Some(p) => resolve_python(&p)?,
        None => python::managed_venv_python(&app_data).to_string_lossy().to_string(),
    };
    let env = blocking(move || Ok(python::probe(&path, &app_data))).await?;
    if let Some(e) = &env.error {
        return Err(format!("This does not run as Python: {e}"));
    }
    if env.mitea_version.is_none() {
        return Err("miTEA-HiRes is not installed in this Python. Use “Install miTEA-HiRes into it” first.".into());
    }
    if !env.xlmhg_compiled {
        return Err("This Python's xlmhg is missing its compiled part, so runs would crash. Use “Install miTEA-HiRes into it” to repair it.".into());
    }
    state.set_python(env.path.clone())?;
    *state.env.lock().unwrap() = Some(env.clone());
    Ok(env)
}

/// Whether `file` lives inside `dir`, also when spelled with different letter case
/// (Windows, macOS) or through a symlink. Only the parent folder is resolved: a venv's
/// python is itself a symlink to the base interpreter outside the venv.
fn is_inside(file: &Path, dir: &Path) -> bool {
    if file.starts_with(dir) {
        return true;
    }
    match (file.parent().and_then(|p| p.canonicalize().ok()), dir.canonicalize()) {
        (Some(parent), Ok(dir)) => parent.starts_with(dir),
        _ => false,
    }
}

/// Advanced: create a venv from a given interpreter, or (upgrade_only) install/update
/// miTEA-HiRes directly into it.
#[tauri::command]
fn setup_env(app: AppHandle, state: S, base_python: String, upgrade_only: bool) -> Res<String> {
    let base_python = resolve_python(&base_python)?;
    let venv_py = python::managed_venv_python(&state.app_data).to_string_lossy().to_string();
    let venv_root = state.app_data.join("python-env");
    let venv_dir = venv_root.to_string_lossy().to_string();
    if !upgrade_only && is_inside(Path::new(&base_python), &venv_root) {
        return Err("The selected Python is the app environment itself; it cannot be rebuilt from itself. \
                    Pick another interpreter, or use “Set up automatically”.".into());
    }
    let target_py = if upgrade_only { base_python.clone() } else { venv_py };
    let mut steps = vec![];
    if !upgrade_only {
        steps.push(step("Create Python environment", base_python.clone(), &["-m", "venv", "--clear", &venv_dir], &[]));
    }
    steps.push(step("Upgrade pip", target_py.clone(), &["-m", "pip", "install", "--upgrade", "pip"], &[]));
    let mut args = vec!["-m".to_string(), "pip".into(), "install".into(), "--upgrade".into()];
    if let Some(w) = wheels_dir(&app) {
        args.extend(["--find-links".into(), w.to_string_lossy().to_string()]);
    }
    args.extend(["mitea-hires".into(), "xlmhg".into(), SETUPTOOLS_PIN.into()]);
    steps.push(Step { label: "Install / update miTEA-HiRes".into(), prog: target_py.clone(), args, env: vec![] });
    run_setup(app, &state, steps, target_py)
}

#[tauri::command]
fn has_uv() -> bool {
    find_uv().is_some()
}

// ------------------------------------------------------------------ projects

#[tauri::command]
fn list_projects(state: S) -> Vec<Project> {
    state.store().list_projects()
}

#[tauri::command]
fn create_project(state: S, name: String) -> Res<Project> {
    state.store().create_project(&name)
}

#[tauri::command]
fn update_project(state: S, project: Project) -> Res<Project> {
    let store = state.store();
    // Only the name and notes are editable; id and creation date come from disk.
    let mut p = store.get_project(&project.id).map_err(|_| "That project no longer exists.".to_string())?;
    p.name = store.check_project_name(&project.name, Some(&p.id))?;
    p.notes = project.notes;
    store.save_project(&p)?;
    Ok(p)
}

// ------------------------------------------------------------------ inputs

#[tauri::command]
fn list_inputs(state: S, project_id: String) -> Vec<InputSet> {
    state.store().list_inputs(&project_id)
}

/// Group dropped paths into input sets:
/// - each folder becomes one input set;
/// - loose files are grouped together per parent folder;
/// - sibling `filtered_feature_bc_matrix` + `spatial` folders are combined (Visium), per parent.
///
/// Duplicates are dropped and members are sorted, so the same drop always gives the same groups.
fn group_drops(paths: &[PathBuf]) -> Vec<(String, Vec<PathBuf>, bool)> {
    let names = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut uniq: Vec<PathBuf> = vec![];
    for p in paths {
        if !uniq.contains(p) {
            uniq.push(p.clone());
        }
    }
    let is_visium = |p: &PathBuf| p.is_dir() && (names(p) == "filtered_feature_bc_matrix" || names(p) == "spatial");
    // (parent, members) in first-seen order
    let by_parent = |pred: &dyn Fn(&PathBuf) -> bool| {
        let mut out: Vec<(PathBuf, Vec<PathBuf>)> = vec![];
        for p in uniq.iter().filter(|p| pred(p)) {
            let parent = p.parent().map(Path::to_path_buf).unwrap_or_default();
            match out.iter_mut().find(|(k, _)| *k == parent) {
                Some((_, v)) => v.push(p.clone()),
                None => out.push((parent, vec![p.clone()])),
            }
        }
        for (_, v) in out.iter_mut() {
            v.sort();
        }
        out
    };
    let visium = by_parent(&is_visium);
    let files = by_parent(&|p: &PathBuf| p.is_file() && !is_junk(&names(p)));
    let mut groups = vec![];
    for (parent, members) in visium {
        let n = names(&parent);
        groups.push((if n.is_empty() { "visium".into() } else { n }, members, true));
    }
    for p in uniq.iter().filter(|p| p.is_dir() && !is_visium(p)) {
        groups.push((names(p), vec![p.clone()], false));
    }
    for (parent, members) in files {
        let n = names(&parent);
        groups.push((if n.is_empty() { "files".into() } else { n }, members, true));
    }
    groups
}

/// Validate a drop before anything is copied, and group it. All-or-nothing: a problem
/// with any path (missing, inside the workspace, already added) rejects the whole drop.
fn plan_drop(paths: &[PathBuf], workspace: &Path, existing: &[InputSet]) -> Res<Vec<(String, Vec<PathBuf>, bool)>> {
    if paths.is_empty() {
        return Err("Nothing was dropped.".into());
    }
    let mut real = vec![];
    for p in paths {
        let c = p.canonicalize().map_err(|_| format!("{} does not exist (or cannot be read).", p.display()))?;
        real.push(util::simplify_path(c));
    }
    let ws = workspace.canonicalize().map(util::simplify_path).unwrap_or_else(|_| workspace.to_path_buf());
    for (p, c) in paths.iter().zip(&real) {
        if c.starts_with(&ws) {
            return Err(format!("{} is inside the app workspace. Drop the original data instead.", p.display()));
        }
        if c.is_dir() && ws.starts_with(c) {
            return Err(format!(
                "{} contains the app workspace ({}), so copying it would copy the workspace into itself. \
                 Drop the folder that holds just the dataset.",
                p.display(),
                ws.display()
            ));
        }
    }
    let groups = group_drops(&real);
    if groups.is_empty() {
        return Err("No data files or folders in the drop (only system files such as .DS_Store).".into());
    }
    // Compare resolved paths: the same folder can be spelled differently (8.3 short names,
    // letter case on Windows/macOS, `..`, links, or a stored `\\?\` prefix).
    let key = |s: &str| {
        let p = Path::new(s);
        let r = p.canonicalize().map(util::simplify_path).unwrap_or_else(|_| util::simplify_path(p.to_path_buf()));
        let k = r.to_string_lossy().to_string();
        if cfg!(windows) { k.to_lowercase() } else { k }
    };
    let keys = |v: &[String]| {
        let mut v: Vec<String> = v.iter().map(|s| key(s)).collect();
        v.sort();
        v
    };
    for (name, members, _) in &groups {
        let originals: Vec<String> = members.iter().map(|p| p.to_string_lossy().to_string()).collect();
        let wanted = keys(&originals);
        if let Some(i) = existing.iter().find(|i| keys(&i.original_paths) == wanted) {
            return Err(format!("'{name}' was already added to this project (as '{}'). Nothing was added.", i.name));
        }
    }
    Ok(groups)
}

#[tauri::command]
async fn add_inputs(app: AppHandle, state: S<'_>, project_id: String, paths: Vec<String>, copy: bool) -> Res<Vec<InputSet>> {
    let store = state.store();
    store.get_project(&project_id)?;
    blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let existing = store.list_inputs(&project_id);
        let groups = plan_drop(&paths, &store.root, &existing)?;
        let mut out = vec![];
        for (name, members, must_copy) in groups {
            let id = new_id();
            let originals: Vec<String> = members.iter().map(|p| p.to_string_lossy().to_string()).collect();
            let mode = if copy || must_copy { "copied" } else { "referenced" };
            let data_path = if mode == "copied" {
                let dst = store.inputs_dir(&project_id).join(&id);
                let bytes: u64 = members.iter().map(|m| if m.is_dir() { dir_size(m) } else { m.metadata().map(|x| x.len()).unwrap_or(0) }).sum();
                let mut entry = CommandEntry {
                    id: format!("copy-{id}"),
                    project_id: Some(project_id.clone()),
                    kind: "fs".into(),
                    label: format!("Copy '{name}' into project ({})", human_bytes(bytes)),
                    command: shell_join(if cfg!(windows) { "robocopy" } else { "cp" }, &{
                        let mut a: Vec<String> = if cfg!(windows) { vec![] } else { vec!["-R".into()] };
                        a.extend(originals.iter().cloned());
                        a.push(dst.to_string_lossy().into());
                        a
                    }),
                    cwd: None,
                    status: "running".into(),
                    started: now(),
                    ended: None,
                    exit_code: None,
                    log_file: None,
                };
                log_command(&app, &store, &entry);
                let res = (|| -> Res<()> {
                    std::fs::create_dir_all(&dst).map_err(e)?;
                    for m in &members {
                        if m.is_dir() {
                            // A single dropped folder becomes the data folder itself;
                            // Visium siblings keep their names inside it.
                            let target = if members.len() == 1 && !must_copy { dst.clone() } else { dst.join(m.file_name().unwrap()) };
                            copy_dir(m, &target)?;
                        } else {
                            std::fs::copy(m, dst.join(m.file_name().unwrap())).map_err(e)?;
                        }
                    }
                    Ok(())
                })();
                entry.ended = Some(now());
                entry.status = if res.is_ok() { "succeeded".into() } else { "failed".into() };
                log_command(&app, &store, &entry);
                if let Err(err) = res {
                    let _ = std::fs::remove_dir_all(&dst);
                    return Err(format!("Copy failed: {err}"));
                }
                dst
            } else {
                members[0].clone()
            };
            let summary = inspect::inspect(&data_path);
            let input = InputSet {
                id,
                name: name.clone(),
                original_paths: originals,
                mode: mode.into(),
                data_path: data_path.to_string_lossy().into(),
                added: now(),
                summary,
            };
            store.save_input(&project_id, &input)?;
            out.push(input);
        }
        Ok(out)
    })
    .await
}

#[tauri::command]
async fn reinspect_input(state: S<'_>, project_id: String, input_id: String) -> Res<InputSet> {
    let store = state.store();
    blocking(move || {
        let mut i = store.get_input(&project_id, &input_id)?;
        i.summary = inspect::inspect(Path::new(&i.data_path));
        store.save_input(&project_id, &i)?;
        Ok(i)
    })
    .await
}

#[tauri::command]
fn rename_input(state: S, project_id: String, input_id: String, name: String) -> Res<InputSet> {
    let store = state.store();
    let mut i = store.get_input(&project_id, &input_id)?;
    if name.trim().is_empty() {
        return Err("Name is required.".into());
    }
    i.name = name.trim().into();
    store.save_input(&project_id, &i)?;
    Ok(i)
}

/// Remove an input set. Copied data inside the project is deleted; referenced data is never touched.
#[tauri::command]
fn remove_input(state: S, project_id: String, input_id: String) -> Res<()> {
    let store = state.store();
    let i = store.get_input(&project_id, &input_id)?;
    let active = state.jobs.active_runs();
    if store.list_runs(&project_id).iter().any(|r| r.input_id == input_id && active.contains(&r.id)) {
        return Err(format!("'{}' has a queued or running run. Stop it first, then remove the input.", i.name));
    }
    if let Some(dir) = copied_data_dir(&store, &project_id, &i) {
        std::fs::remove_dir_all(&dir).map_err(e)?;
    }
    std::fs::remove_file(store.input_meta(&project_id, &input_id)).map_err(e)
}

/// The folder add_inputs copied this input into, if it is exactly that folder
/// (`inputs/<input id>`). Safety for deleting: `starts_with` alone accepted paths
/// such as `inputs/../..` from an edited or damaged record, and `remove_dir_all`
/// would then delete data outside the project.
fn copied_data_dir(store: &Store, project_id: &str, i: &InputSet) -> Option<PathBuf> {
    let dir = PathBuf::from(&i.data_path);
    let expected = store.inputs_dir(project_id).join(&i.id);
    let plain_id = !i.id.is_empty() && Path::new(&i.id).components().count() == 1
        && matches!(Path::new(&i.id).components().next(), Some(std::path::Component::Normal(_)));
    (i.mode == "copied" && plain_id && dir == expected).then_some(dir)
}

// ------------------------------------------------------------------ validation & runs

#[tauri::command]
async fn validate_run(
    state: S<'_>,
    project_id: String,
    input_id: Option<String>,
    dataset_name: String,
    params: RunParams,
) -> Res<Vec<Issue>> {
    let store = state.store();
    let env = state.env.lock().unwrap().clone();
    blocking(move || {
        let input = match input_id {
            Some(id) => Some(store.get_input(&project_id, &id)?),
            None => None,
        };
        Ok(inspect::validate(&params, &dataset_name, input.as_ref(), env.as_ref()))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunItem {
    input_id: String,
    dataset_name: String,
}

#[tauri::command]
async fn start_runs(
    app: AppHandle,
    state: S<'_>,
    project_id: String,
    items: Vec<RunItem>,
    params: RunParams,
    recipe_id: Option<String>,
) -> Res<Vec<RunRecord>> {
    let store = state.store();
    let env = state.env.lock().unwrap().clone();
    let Some(_python) = state.python() else { return Err("Select a Python environment first.".into()) };
    if state.jobs.setup.lock().unwrap().is_some() {
        return Err("The Python environment is being set up. Start runs when setup has finished.".into());
    }
    if items.is_empty() {
        return Err("Select at least one input.".into());
    }
    let recipe = recipe_id.as_ref().and_then(|id| store.list_recipes().into_iter().find(|r| &r.id == id));

    let mut runs = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    for item in &items {
        let mut input = store
            .get_input(&project_id, &item.input_id)
            .map_err(|_| "One of the selected inputs no longer exists. Refresh and select again.".to_string())?;
        // The folder may have changed since it was added (a cached .pkl left by an
        // interrupted run, files edited in place): judge the run on what is there now.
        if Path::new(&input.data_path).is_dir() {
            input.summary = inspect::inspect(Path::new(&input.data_path));
            let _ = store.save_input(&project_id, &input);
        }
        if !names.insert(item.dataset_name.clone()) {
            return Err(format!("Dataset name '{}' is used twice in this batch.", item.dataset_name));
        }
        let issues = inspect::validate(&params, &item.dataset_name, Some(&input), env.as_ref());
        let errors: Vec<String> = issues.iter().filter(|i| i.level == Level::Error).map(|i| i.message.clone()).collect();
        if !errors.is_empty() {
            return Err(format!("{}: {}", input.name, errors.join(" ")));
        }
        if !seen.insert(input.data_path.clone()) {
            return Err(format!("{} is selected twice.", input.name));
        }
        let rid = new_id();
        let out_base = store.outputs_dir(&project_id).join(&rid);
        let args = runner::mitea_args(&input, &item.dataset_name, &out_base, &params);
        runs.push(RunRecord {
            id: rid.clone(),
            project_id: project_id.clone(),
            input_id: input.id.clone(),
            input_name: input.name.clone(),
            dataset_name: item.dataset_name.clone(),
            params: params.clone(),
            recipe_id: recipe.as_ref().map(|r| r.id.clone()),
            recipe_name: recipe.as_ref().map(|r| r.name.clone()),
            data_type: input.summary.data_type.clone(),
            status: "queued".into(),
            results_dir: out_base.join(&item.dataset_name).to_string_lossy().into(),
            log_file: store.logs_dir(&project_id).join(format!("{rid}.log")).to_string_lossy().into(),
            command: args,
            created: now(),
            started: None,
            ended: None,
            exit_code: None,
            progress: None,
            error_hint: None,
            mitea_version: env.as_ref().and_then(|e| e.mitea_version.clone()),
            outputs: vec![],
        });
    }
    for r in &runs {
        std::fs::create_dir_all(&r.results_dir).map_err(|err| format!("Cannot create the output folder: {err}"))?;
    }
    {
        // Check for setup again while holding its lock until the runs are queued
        // (same order as run_setup: setup, then queue). Otherwise a setup started after
        // the check at the top sees no active runs, and the runs then use an
        // interpreter that `venv --clear` is deleting.
        let setup = state.jobs.setup.lock().unwrap();
        if setup.is_some() {
            return Err("The Python environment is being set up. Start runs when setup has finished.".into());
        }
        // Save and enqueue under the queue lock, so neither the worker nor list_runs
        // can see a saved-but-not-queued run (which would look interrupted).
        let mut q = state.jobs.queue.lock().unwrap();
        for r in &runs {
            store.save_run(r)?;
            q.push_back((project_id.clone(), r.id.clone()));
        }
    }
    for r in &runs {
        let _ = app.emit("run-updated", r);
    }
    state.jobs.wake.notify_all();
    Ok(runs)
}

#[tauri::command]
fn list_runs(state: S, project_id: String) -> Vec<RunRecord> {
    let store = state.store();
    // Lock order (queue, then current) matches start_runs, so a run being enqueued is seen.
    let active = state.jobs.active_runs();
    store
        .list_runs(&project_id)
        .into_iter()
        .map(|mut r| {
            // Runs left "running"/"queued" by a crash or quit are not actually alive.
            if (r.status == "running" || r.status == "queued") && !active.contains(&r.id) {
                r.status = "interrupted".into();
            }
            r
        })
        .collect()
}

#[tauri::command]
fn cancel_run(app: AppHandle, state: S, project_id: String, run_id: String) -> Res<()> {
    let store = state.store();
    let removed = {
        let mut q = state.jobs.queue.lock().unwrap();
        let before = q.len();
        q.retain(|(_, r)| r != &run_id);
        before != q.len()
    };
    if removed {
        let mut r = store.get_run(&project_id, &run_id)?;
        r.status = "cancelled".into();
        r.ended = Some(now());
        store.save_run(&r)?;
        let _ = app.emit("run-updated", &r);
        return Ok(());
    }
    runner::cancel_current(&state.jobs, &run_id);
    Ok(())
}

#[tauri::command]
fn read_text_tail(path: String, max_bytes: Option<u64>) -> Res<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(&path).map_err(|err| format!("Cannot open log {path}: {err}"))?;
    let len = f.metadata().map_err(e)?.len();
    let max = max_bytes.unwrap_or(512 * 1024);
    if len > max {
        f.seek(SeekFrom::Start(len - max)).map_err(e)?;
    }
    let mut buf = vec![];
    f.read_to_end(&mut buf).map_err(e)?;
    Ok(String::from_utf8_lossy(&buf).into())
}

// ------------------------------------------------------------------ recipes

#[tauri::command]
fn list_recipes(state: S) -> Vec<Recipe> {
    state.store().list_recipes()
}

#[tauri::command]
/// Recipe ids become file names: only accept the ones this app generates.
fn check_recipe_id(id: &str) -> Res<()> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("Invalid recipe id.".into());
    }
    Ok(())
}

#[tauri::command]
fn save_recipe(state: S, recipe: Recipe) -> Res<Recipe> {
    save_recipe_in(&state.store(), recipe, state.env.lock().unwrap().as_ref().and_then(|e| e.mitea_version.clone()))
}

fn save_recipe_in(store: &Store, mut recipe: Recipe, mitea_version: Option<String>) -> Res<Recipe> {
    recipe.name = recipe.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if recipe.name.is_empty() {
        return Err("Recipe name is required.".into());
    }
    if recipe.name.chars().count() > 100 {
        return Err("Keep the recipe name under 100 characters.".into());
    }
    if recipe.schema > RECIPE_SCHEMA {
        return Err(format!(
            "This recipe was made by a newer version of the app (format {}, this app reads {RECIPE_SCHEMA}). Update the app to use it.",
            recipe.schema
        ));
    }
    if !recipe.id.is_empty() {
        check_recipe_id(&recipe.id)?;
        if !store.recipe_path(&recipe.id).exists() {
            return Err("That recipe was deleted. Use “Save as recipe…” to save these settings as a new one.".into());
        }
    }
    if recipe.id.is_empty() {
        recipe.id = new_id();
        recipe.created = now();
    }
    if store.list_recipes().iter().any(|r| r.id != recipe.id && r.name.eq_ignore_ascii_case(recipe.name.trim())) {
        return Err(format!("A recipe named '{}' already exists.", recipe.name.trim()));
    }
    let structural: Vec<Issue> = inspect::validate(&recipe.params, "recipe", None, None)
        .into_iter()
        .filter(|i| i.level == Level::Error && i.field != "env")
        .collect();
    if let Some(i) = structural.first() {
        return Err(format!("Recipe is invalid: {}", i.message));
    }
    if recipe.created.is_empty() {
        recipe.created = now();
    }
    recipe.updated = now();
    recipe.schema = RECIPE_SCHEMA;
    if recipe.mitea_version.is_none() {
        recipe.mitea_version = mitea_version;
    }
    store.save_recipe(&recipe)?;
    Ok(recipe)
}

#[tauri::command]
fn delete_recipe(state: S, id: String) -> Res<()> {
    check_recipe_id(&id)?;
    match std::fs::remove_file(state.store().recipe_path(&id)) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(e(err)),
        _ => Ok(()),
    }
}

#[tauri::command]
fn export_recipe(state: S, id: String, path: String) -> Res<()> {
    check_recipe_id(&id)?;
    let store = state.store();
    let r: Recipe = read_json(&store.recipe_path(&id)).map_err(|_| "That recipe no longer exists.".to_string())?;
    write_json(Path::new(&path), &r).map_err(|err| format!("Could not write {path}: {err}"))
}

#[tauri::command]
fn import_recipe(state: S, path: String) -> Res<Recipe> {
    import_recipe_in(&state.store(), Path::new(&path), state.env.lock().unwrap().as_ref().and_then(|e| e.mitea_version.clone()))
}

fn import_recipe_in(store: &Store, path: &Path, mitea_version: Option<String>) -> Res<Recipe> {
    let text = std::fs::read_to_string(path).map_err(|err| format!("Cannot read {}: {err}", path.display()))?;
    let mut r: Recipe = serde_json::from_str(&text)
        .map_err(|err| format!("{} is not a miTEA-HiRes recipe file ({err}).", path.display()))?;
    r.id = String::new();
    r.name = r.name.split_whitespace().collect::<Vec<_>>().join(" ");
    let base = r.name.clone();
    let mut n = 2;
    while store.list_recipes().iter().any(|x| x.name.eq_ignore_ascii_case(&r.name)) {
        r.name = format!("{base} ({n})");
        n += 1;
    }
    save_recipe_in(store, r, mitea_version)
}

// ------------------------------------------------------------------ log & files

#[tauri::command]
fn list_commands(state: S, project_id: Option<String>) -> Vec<CommandEntry> {
    state.store().read_commands(project_id.as_deref())
}

#[tauri::command]
fn open_path(path: String) -> Res<()> {
    if !Path::new(&path).exists() {
        return Err(format!("{path} no longer exists (moved or deleted?)."));
    }
    tauri_plugin_opener::open_path(&path, None::<&str>).map_err(e)
}

#[tauri::command]
fn reveal_path(path: String) -> Res<()> {
    if !Path::new(&path).exists() {
        return Err(format!("{path} no longer exists (moved or deleted?)."));
    }
    tauri_plugin_opener::reveal_item_in_dir(&path).map_err(e)
}

#[tauri::command]
fn project_dir(state: S, project_id: String) -> String {
    state.store().project_dir(&project_id).to_string_lossy().into()
}

#[tauri::command]
fn path_info(state: S) -> serde_json::Value {
    let s = state.settings.lock().unwrap();
    serde_json::json!({
        "appData": state.app_data,
        "managedPython": python::managed_venv_python(&state.app_data),
        "workspace": s.workspace_dir,
        "os": std::env::consts::OS,
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let app_data = app.path().app_data_dir()?;
            std::fs::create_dir_all(&app_data)?;
            let settings_path = app_data.join("settings.json");
            let settings: Settings = read_json(&settings_path).unwrap_or_else(|_| {
                let docs = app.path().document_dir().unwrap_or_else(|_| app_data.clone());
                Settings {
                    workspace_dir: docs.join("miTEA-HiRes").to_string_lossy().into(),
                    python_path: None,
                    copy_inputs: true,
                }
            });
            let _ = Store::new(&settings.workspace_dir).ensure();
            let state = AppState {
                settings: Mutex::new(settings),
                settings_path,
                app_data,
                env: Mutex::new(None),
                setup_error: Mutex::new(None),
                jobs: Arc::new(Jobs::default()),
            };
            let jobs = state.jobs.clone();
            app.manage(state);
            let handle = app.handle().clone();
            let h2 = handle.clone();
            runner::spawn_worker(handle, jobs, move || {
                let st = h2.state::<AppState>();
                (st.store(), st.python())
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            set_settings,
            detect_pythons,
            get_env,
            probe_python,
            setup_status,
            setup_env,
            auto_setup,
            ensure_env,
            use_python,
            has_uv,
            list_projects,
            create_project,
            update_project,
            list_inputs,
            add_inputs,
            reinspect_input,
            rename_input,
            remove_input,
            validate_run,
            start_runs,
            list_runs,
            cancel_run,
            read_text_tail,
            list_recipes,
            save_recipe,
            delete_recipe,
            export_recipe,
            import_recipe,
            list_commands,
            open_path,
            reveal_path,
            path_info,
            project_dir,
        ])
        .on_window_event(|window, event| {
            // Do not leave orphaned compute processes behind when the window closes.
            if let tauri::WindowEvent::Destroyed = event {
                stop_all(&window.state::<AppState>().jobs);
            }
        })
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| {
            // Quitting (Cmd+Q, the Dock or app menu) ends the event loop without
            // necessarily destroying the window first. Runs live in their own process
            // group, so nothing else would stop them: they would keep using every CPU.
            if let tauri::RunEvent::Exit = event {
                stop_all(&app.state::<AppState>().jobs);
            }
        });
}

/// Drop queued runs and kill every running process (runs and setup).
fn stop_all(jobs: &runner::Jobs) {
    jobs.queue.lock().unwrap().clear();
    let pids: Vec<u32> = jobs.pids.lock().unwrap().values().copied().collect();
    for pid in pids {
        runner::kill_tree(pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mitea-gui-lib-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    fn input_from(originals: &[PathBuf]) -> InputSet {
        InputSet {
            id: "i".into(),
            name: "old".into(),
            original_paths: originals.iter().map(|p| p.to_string_lossy().to_string()).collect(),
            mode: "copied".into(),
            data_path: String::new(),
            added: String::new(),
            summary: inspect::inspect(Path::new("/nonexistent")),
        }
    }

    #[test]
    fn drops_are_grouped_and_deduplicated() {
        let d = tmpdir("drops");
        for s in ["s1", "s2"] {
            fs::create_dir_all(d.join(s).join("filtered_feature_bc_matrix")).unwrap();
            fs::create_dir_all(d.join(s).join("spatial")).unwrap();
        }
        fs::create_dir_all(d.join("sc")).unwrap();
        fs::write(d.join("a.txt"), "x").unwrap();
        fs::write(d.join("b.txt"), "x").unwrap();
        fs::write(d.join(".DS_Store"), "x").unwrap();
        let p = |s: &str| d.join(s);
        let g = group_drops(&[
            p("s1/spatial"), p("s1/filtered_feature_bc_matrix"), p("s2/filtered_feature_bc_matrix"), p("s2/spatial"),
            p("sc"), p("sc"), p("b.txt"), p("a.txt"), p(".DS_Store"),
        ]);
        let names: Vec<&str> = g.iter().map(|(n, _, _)| n.as_str()).collect();
        // Two Visium samples stay apart (they used to be merged and overwrite each other).
        let parent = d.file_name().unwrap().to_str().unwrap();
        assert_eq!(names, ["s1", "s2", "sc", parent]);
        assert_eq!(g[0].1.len(), 2);
        assert_eq!(g[3].1, vec![p("a.txt"), p("b.txt")]);
    }

    #[test]
    fn drop_plan_rejects_bad_paths() {
        let d = tmpdir("plan");
        let ws = d.join("ws");
        fs::create_dir_all(ws.join("projects")).unwrap();
        fs::create_dir_all(d.join("data")).unwrap();
        // missing
        assert!(plan_drop(&[d.join("missing")], &ws, &[]).unwrap_err().contains("does not exist"));
        // inside workspace
        assert!(plan_drop(&[ws.join("projects")], &ws, &[]).unwrap_err().contains("inside the app workspace"));
        // contains the workspace: copying would recurse into itself
        assert!(plan_drop(&[d.clone()], &ws, &[]).unwrap_err().contains("contains the app workspace"));
        // only junk
        fs::write(d.join("data/.DS_Store"), "x").unwrap();
        assert!(plan_drop(&[d.join("data/.DS_Store")], &ws, &[]).is_err());
        // already added, also via a different spelling of the same path
        let existing = [input_from(&[d.join("data")])];
        let again = d.join("data").join("..").join("data");
        assert!(plan_drop(&[again], &ws, &existing).unwrap_err().contains("already added"));
        // nothing dropped
        assert!(plan_drop(&[], &ws, &[]).is_err());
        assert_eq!(plan_drop(&[d.join("data")], &ws, &[]).unwrap().len(), 1);
    }

    #[test]
    fn workspace_and_python_paths() {
        let d = tmpdir("ws");
        assert!(check_workspace(Path::new("")).is_err());
        assert!(check_workspace(Path::new("relative/dir")).unwrap_err().contains("full path"));
        fs::write(d.join("file"), "x").unwrap();
        assert!(check_workspace(&d.join("file")).unwrap_err().contains("is a file"));
        assert!(check_workspace(&d.join("new/nested")).is_ok());
        assert!(d.join("new/nested/projects").is_dir());
        assert_eq!(clean_path("  /tmp/x  "), PathBuf::from("/tmp/x"));
        if let Some(h) = std::env::var_os("HOME") {
            assert_eq!(clean_path("~/ws"), PathBuf::from(h).join("ws"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro = d.join("ro");
            Store::new(&ro).ensure().unwrap();
            fs::set_permissions(ro.join("logs"), fs::Permissions::from_mode(0o555)).unwrap();
            let r = check_workspace(&ro);
            fs::set_permissions(ro.join("logs"), fs::Permissions::from_mode(0o755)).unwrap();
            assert!(r.unwrap_err().contains("not writable"));
        }
        // python: missing file, folder without python, venv folder resolves to its interpreter
        assert!(resolve_python(d.join("nope").to_str().unwrap()).unwrap_err().contains("not found"));
        assert!(resolve_python(d.to_str().unwrap()).unwrap_err().contains("without a Python"));
        let venv = d.join("venv");
        fs::create_dir_all(venv.join("bin")).unwrap();
        fs::write(venv.join("bin/python3"), "").unwrap();
        assert_eq!(resolve_python(venv.to_str().unwrap()).unwrap(), venv.join("bin/python3").to_string_lossy());
    }

    #[test]
    fn only_the_inputs_own_copy_is_deleted() {
        let d = tmpdir("rm");
        let store = Store::new(&d);
        let mut i = input_from(&[]);
        i.id = "abc".into();
        i.data_path = store.inputs_dir("p").join("abc").to_string_lossy().into();
        assert!(copied_data_dir(&store, "p", &i).is_some());
        // Escapes via '..' passed the old starts_with check.
        i.data_path = store.inputs_dir("p").join("abc").join("..").join("..").to_string_lossy().into();
        assert!(copied_data_dir(&store, "p", &i).is_none());
        i.data_path = store.inputs_dir("p").join("..").to_string_lossy().into();
        assert!(copied_data_dir(&store, "p", &i).is_none());
        i.id = "..".into();
        i.data_path = store.inputs_dir("p").join("..").to_string_lossy().into();
        assert!(copied_data_dir(&store, "p", &i).is_none());
        i.id = "abc".into();
        i.data_path = "/".into();
        assert!(copied_data_dir(&store, "p", &i).is_none());
        // Referenced data is never deleted.
        i.data_path = store.inputs_dir("p").join("abc").to_string_lossy().into();
        i.mode = "referenced".into();
        assert!(copied_data_dir(&store, "p", &i).is_none());
    }

    #[test]
    fn app_env_is_recognised_however_it_is_spelled() {
        let d = tmpdir("selfvenv");
        let venv = d.join("python-env");
        fs::create_dir_all(venv.join("bin")).unwrap();
        fs::write(venv.join("bin/python"), "").unwrap();
        assert!(is_inside(&venv.join("bin/python"), &venv));
        assert!(!is_inside(&d.join("other/bin/python"), &venv));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&venv, d.join("link")).unwrap();
            assert!(is_inside(&d.join("link/bin/python"), &venv));
        }
        // Case-insensitive file systems (the macOS and Windows defaults).
        let upper = d.join("PYTHON-ENV");
        if upper.exists() {
            assert!(is_inside(&upper.join("bin/python"), &venv));
        }
    }

    #[test]
    fn concurrent_python_selection_matches_file() {
        let d = tmpdir("settings");
        let state = Arc::new(AppState {
            settings: Mutex::new(Settings { workspace_dir: d.to_string_lossy().into(), python_path: None, copy_inputs: true }),
            settings_path: d.join("settings.json"),
            app_data: d.clone(),
            env: Mutex::new(None),
            jobs: Arc::new(Jobs::default()),
            setup_error: Mutex::new(None),
        });
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let st = state.clone();
                std::thread::spawn(move || {
                    for j in 0..20 {
                        st.set_python(format!("/py/{i}/{j}")).unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        // What is on disk is what the app uses.
        let on_disk: Settings = read_json(&d.join("settings.json")).unwrap();
        assert_eq!(on_disk.python_path, state.python());
    }

    #[test]
    fn project_names() {
        let d = tmpdir("projects");
        let store = Store::new(&d);
        store.ensure().unwrap();
        let p = store.create_project("  My   study ").unwrap();
        assert_eq!(p.name, "My study");
        assert!(store.create_project("my study").is_err());
        assert!(store.create_project("   ").is_err());
        assert!(store.create_project(&"x".repeat(101)).is_err());
        let a = store.create_project("a/b\\c").unwrap();
        assert!(!a.id.contains('/') && !a.id.contains('\\'));
        let u1 = store.create_project("Étude 日本").unwrap();
        let u2 = store.create_project("日本").unwrap();
        assert_ne!(u1.id, u2.id);
        // Renaming to its own name (different case) is fine; to another project's name is not.
        assert_eq!(store.check_project_name("MY STUDY", Some(&p.id)).unwrap(), "MY STUDY");
        assert!(store.check_project_name("日本", Some(&p.id)).is_err());
    }

    #[test]
    fn recipe_import_and_save() {
        let d = tmpdir("recipes");
        let store = Store::new(d.join("ws"));
        store.ensure().unwrap();
        let f = d.join("r.json");
        fs::write(&f, "not json").unwrap();
        assert!(import_recipe_in(&store, &f, None).unwrap_err().contains("not a miTEA-HiRes recipe"));
        fs::write(&f, r#"{"some":"other json"}"#).unwrap();
        assert!(import_recipe_in(&store, &f, None).is_err());
        fs::write(&f, r#"{"name":"future","params":{},"schema":7}"#).unwrap();
        assert!(import_recipe_in(&store, &f, None).unwrap_err().contains("newer version"));
        // Older / minimal file: defaults fill the gaps; name clash gets a suffix.
        fs::write(&f, r#"{"name":" Mouse  run ","params":{"species":"mus_musculus","mirList":["mmu-miR-1a-3p"]}}"#).unwrap();
        let a = import_recipe_in(&store, &f, Some("0.0.19".into())).unwrap();
        assert_eq!(a.name, "Mouse run");
        assert_eq!(a.params.sample_size, models::DEFAULT_SAMPLE_SIZE);
        assert!(!a.created.is_empty());
        let b = import_recipe_in(&store, &f, None).unwrap();
        assert_eq!(b.name, "Mouse run (2)");
        // Invalid params are refused.
        fs::write(&f, r#"{"name":"bad","params":{"thresh":5}}"#).unwrap();
        assert!(import_recipe_in(&store, &f, None).unwrap_err().contains("invalid"));
        // Saving onto a deleted recipe does not resurrect it; path-like ids are refused.
        let mut gone = a.clone();
        fs::remove_file(store.recipe_path(&a.id)).unwrap();
        gone.name = "x".into();
        assert!(save_recipe_in(&store, gone.clone(), None).unwrap_err().contains("deleted"));
        gone.id = "../../evil".into();
        assert!(save_recipe_in(&store, gone, None).is_err());
        let mut dup = b.clone();
        dup.id = String::new();
        assert!(save_recipe_in(&store, dup, None).unwrap_err().contains("already exists"));
    }
}
