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
}

impl AppState {
    fn store(&self) -> Store {
        Store::new(&self.settings.lock().unwrap().workspace_dir)
    }
    fn python(&self) -> Option<String> {
        self.settings.lock().unwrap().python_path.clone()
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

#[tauri::command]
fn set_settings(state: S, settings: Settings) -> Res<Settings> {
    let ws = PathBuf::from(&settings.workspace_dir);
    if !ws.is_absolute() {
        return Err("Workspace folder must be an absolute path.".into());
    }
    Store::new(&ws).ensure().map_err(|err| format!("Workspace not writable: {err}"))?;
    let changed_python = state.python() != settings.python_path;
    write_json(&state.settings_path, &settings)?;
    *state.settings.lock().unwrap() = settings.clone();
    if changed_python {
        *state.env.lock().unwrap() = None;
    }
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

/// Create (or update) an app-managed venv and install miTEA-HiRes into it.
/// Returns the job id; progress is streamed via `job-output` / `command-log`.
#[tauri::command]
fn setup_env(app: AppHandle, state: S, base_python: String, upgrade_only: bool) -> Res<String> {
    let store = state.store();
    let jobs = state.jobs.clone();
    let venv_py = python::managed_venv_python(&state.app_data);
    let venv_dir = state.app_data.join("python-env");
    let log = store.root.join("logs").join(format!("setup-{}.log", new_id()));
    let group = new_id();
    let target_py = if upgrade_only { base_python.clone() } else { venv_py.to_string_lossy().to_string() };

    let mut steps: Vec<(String, String, Vec<String>)> = vec![];
    if !upgrade_only {
        steps.push(("Create Python environment".into(), base_python.clone(), vec![
            "-m".into(), "venv".into(), venv_dir.to_string_lossy().into(),
        ]));
    }
    steps.push(("Upgrade pip".into(), target_py.clone(), vec![
        "-m".into(), "pip".into(), "install".into(), "--upgrade".into(), "pip".into(),
    ]));
    steps.push(("Install miTEA-HiRes".into(), target_py.clone(), vec![
        "-m".into(), "pip".into(), "install".into(), "--upgrade".into(), "mitea-hires".into(),
    ]));
    steps.push(("Build xlmhg C extension (needs a C compiler)".into(), target_py.clone(), vec![
        "-c".into(), python::FIX_XLMHG.into(),
    ]));

    let gid = group.clone();
    std::thread::spawn(move || {
        let mut ok = true;
        for (i, (label, prog, args)) in steps.into_iter().enumerate() {
            let mut entry = CommandEntry {
                id: format!("{gid}-{i}"),
                project_id: None,
                kind: "setup".into(),
                label,
                command: shell_join(&prog, &args),
                cwd: None,
                status: "running".into(),
                started: now(),
                ended: None,
                exit_code: None,
                log_file: Some(log.to_string_lossy().into()),
            };
            log_command(&app, &store, &entry);
            let _ = append_line(&log, &format!("$ {}", entry.command));
            let mut cmd = Command::new(&prog);
            cmd.args(&args);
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
            if entry.status != "succeeded" {
                ok = false;
                break;
            }
        }
        let _ = app.emit("setup-finished", serde_json::json!({ "jobId": gid, "ok": ok, "python": target_py }));
    });
    Ok(group)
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
    if project.name.trim().is_empty() {
        return Err("Project name is required.".into());
    }
    let store = state.store();
    if store.list_projects().iter().any(|p| p.id != project.id && p.name.eq_ignore_ascii_case(project.name.trim())) {
        return Err("Another project already has that name.".into());
    }
    store.get_project(&project.id)?;
    store.save_project(&project)?;
    Ok(project)
}

// ------------------------------------------------------------------ inputs

#[tauri::command]
fn list_inputs(state: S, project_id: String) -> Vec<InputSet> {
    state.store().list_inputs(&project_id)
}

/// Group dropped paths into input sets:
/// - each folder becomes one input set;
/// - loose files are grouped together into one input set;
/// - sibling `filtered_feature_bc_matrix` + `spatial` folders are combined (Visium).
fn group_drops(paths: &[PathBuf]) -> Vec<(String, Vec<PathBuf>, bool)> {
    let mut groups = vec![];
    let names = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let visium: Vec<PathBuf> = paths
        .iter()
        .filter(|p| p.is_dir() && (names(p) == "filtered_feature_bc_matrix" || names(p) == "spatial"))
        .cloned()
        .collect();
    let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_file()).cloned().collect();
    if !visium.is_empty() {
        let parent = visium[0].parent().map(|p| names(&p.to_path_buf())).unwrap_or("visium".into());
        groups.push((parent, visium.clone(), true));
    }
    for p in paths.iter().filter(|p| p.is_dir() && !visium.contains(p)) {
        groups.push((names(p), vec![p.clone()], false));
    }
    if !files.is_empty() {
        let parent = files[0].parent().map(|p| names(&p.to_path_buf())).unwrap_or("files".into());
        groups.push((parent, files, true));
    }
    groups
}

#[tauri::command]
async fn add_inputs(app: AppHandle, state: S<'_>, project_id: String, paths: Vec<String>, copy: bool) -> Res<Vec<InputSet>> {
    let store = state.store();
    store.get_project(&project_id)?;
    blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        if let Some(missing) = paths.iter().find(|p| !p.exists()) {
            return Err(format!("{} does not exist.", missing.display()));
        }
        let ws = store.root.canonicalize().unwrap_or(store.root.clone());
        if paths.iter().any(|p| p.canonicalize().map(|c| c.starts_with(&ws)).unwrap_or(false)) {
            return Err("That path is inside the app workspace. Drop the original data instead.".into());
        }
        let existing = store.list_inputs(&project_id);
        let mut out = vec![];
        for (name, members, must_copy) in group_drops(&paths) {
            let id = new_id();
            let originals: Vec<String> = members.iter().map(|p| p.to_string_lossy().to_string()).collect();
            if existing.iter().any(|i| i.original_paths == originals) {
                return Err(format!("'{name}' was already added to this project."));
            }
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
    if i.mode == "copied" {
        let dir = PathBuf::from(&i.data_path);
        // Safety: only ever delete inside this project's inputs folder.
        if dir.starts_with(store.inputs_dir(&project_id)) && dir != store.inputs_dir(&project_id) {
            std::fs::remove_dir_all(&dir).map_err(e)?;
        }
    }
    std::fs::remove_file(store.input_meta(&project_id, &input_id)).map_err(e)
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
    let recipe = recipe_id.as_ref().and_then(|id| store.list_recipes().into_iter().find(|r| &r.id == id));

    let mut runs = vec![];
    let mut seen = std::collections::HashSet::new();
    for item in &items {
        let input = store.get_input(&project_id, &item.input_id)?;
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
        std::fs::create_dir_all(&r.results_dir).map_err(e)?;
        store.save_run(r)?;
        let _ = app.emit("run-updated", r);
    }
    {
        let mut q = state.jobs.queue.lock().unwrap();
        for r in &runs {
            q.push_back((project_id.clone(), r.id.clone()));
        }
    }
    state.jobs.wake.notify_all();
    Ok(runs)
}

#[tauri::command]
fn list_runs(state: S, project_id: String) -> Vec<RunRecord> {
    let store = state.store();
    let queued: Vec<String> = state.jobs.queue.lock().unwrap().iter().map(|(_, r)| r.clone()).collect();
    let running: Vec<String> = state.jobs.pids.lock().unwrap().keys().cloned().collect();
    store
        .list_runs(&project_id)
        .into_iter()
        .map(|mut r| {
            // Runs left "running"/"queued" by a crash or quit are not actually alive.
            if (r.status == "running" && !running.contains(&r.id)) || (r.status == "queued" && !queued.contains(&r.id)) {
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
    let pid = state.jobs.pids.lock().unwrap().get(&run_id).copied();
    match pid {
        Some(pid) => {
            state.jobs.cancelled.lock().unwrap().insert(run_id);
            runner::kill_tree(pid);
            Ok(())
        }
        None => Err("Run is not running.".into()),
    }
}

#[tauri::command]
fn read_text_tail(path: String, max_bytes: Option<u64>) -> Res<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(&path).map_err(e)?;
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
fn save_recipe(state: S, mut recipe: Recipe) -> Res<Recipe> {
    let store = state.store();
    if recipe.name.trim().is_empty() {
        return Err("Recipe name is required.".into());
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
    recipe.name = recipe.name.trim().into();
    recipe.updated = now();
    recipe.schema = 1;
    if recipe.mitea_version.is_none() {
        recipe.mitea_version = state.env.lock().unwrap().as_ref().and_then(|e| e.mitea_version.clone());
    }
    store.save_recipe(&recipe)?;
    Ok(recipe)
}

#[tauri::command]
fn delete_recipe(state: S, id: String) -> Res<()> {
    std::fs::remove_file(state.store().recipe_path(&id)).map_err(e)
}

#[tauri::command]
fn export_recipe(state: S, id: String, path: String) -> Res<()> {
    let store = state.store();
    let r: Recipe = read_json(&store.recipe_path(&id))?;
    write_json(Path::new(&path), &r)
}

#[tauri::command]
fn import_recipe(state: S, path: String) -> Res<Recipe> {
    let mut r: Recipe = read_json(Path::new(&path)).map_err(|err| format!("Not a valid recipe file: {err}"))?;
    let store = state.store();
    r.id = String::new();
    let base = r.name.clone();
    let mut n = 2;
    while store.list_recipes().iter().any(|x| x.name.eq_ignore_ascii_case(&r.name)) {
        r.name = format!("{base} ({n})");
        n += 1;
    }
    save_recipe(state, r)
}

// ------------------------------------------------------------------ log & files

#[tauri::command]
fn list_commands(state: S, project_id: Option<String>) -> Vec<CommandEntry> {
    state.store().read_commands(project_id.as_deref())
}

#[tauri::command]
fn open_path(path: String) -> Res<()> {
    tauri_plugin_opener::open_path(&path, None::<&str>).map_err(e)
}

#[tauri::command]
fn reveal_path(path: String) -> Res<()> {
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
            setup_env,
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
                let st = window.state::<AppState>();
                st.jobs.queue.lock().unwrap().clear();
                for pid in st.jobs.pids.lock().unwrap().values() {
                    runner::kill_tree(*pid);
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
