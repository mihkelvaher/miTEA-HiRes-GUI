//! On-disk layout of the workspace.
//!
//! ```text
//! <workspace>/
//!   recipes/<id>.json
//!   logs/commands.jsonl                 commands not tied to a project
//!   projects/<project>/
//!     project.json
//!     inputs/<input>.json               metadata (kept OUTSIDE the data folder)
//!     inputs/<input>/                   copied dataset = --data_path
//!     runs/<run>.json
//!     outputs/<run>/<dataset_name>/     miTEA-HiRes results (--results_path=outputs/<run>)
//!     logs/<run>.log                    full stdout/stderr of the run
//!     logs/commands.jsonl               command log for this project
//! ```

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::models::*;
use crate::util::*;

pub const MAX_PROJECT_NAME: usize = 100;

#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn ensure(&self) -> Res<()> {
        for d in ["projects", "recipes", "logs"] {
            fs::create_dir_all(self.root.join(d)).map_err(e)?;
        }
        Ok(())
    }

    pub fn project_dir(&self, id: &str) -> PathBuf {
        self.root.join("projects").join(id)
    }
    pub fn inputs_dir(&self, pid: &str) -> PathBuf {
        self.project_dir(pid).join("inputs")
    }
    pub fn runs_dir(&self, pid: &str) -> PathBuf {
        self.project_dir(pid).join("runs")
    }
    pub fn outputs_dir(&self, pid: &str) -> PathBuf {
        self.project_dir(pid).join("outputs")
    }
    pub fn logs_dir(&self, pid: &str) -> PathBuf {
        self.project_dir(pid).join("logs")
    }
    pub fn command_log(&self, pid: Option<&str>) -> PathBuf {
        match pid {
            Some(p) => self.logs_dir(p).join("commands.jsonl"),
            None => self.root.join("logs").join("commands.jsonl"),
        }
    }

    // ---- projects
    pub fn list_projects(&self) -> Vec<Project> {
        let mut v: Vec<Project> = fs::read_dir(self.root.join("projects"))
            .map(|rd| rd.flatten().filter_map(|e| read_json(&e.path().join("project.json")).ok()).collect())
            .unwrap_or_default();
        v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        v
    }

    /// Trimmed project name, or why it cannot be used. `except` is the project being renamed.
    pub fn check_project_name(&self, name: &str, except: Option<&str>) -> Res<String> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err("Project name is required.".into());
        }
        if name.chars().count() > MAX_PROJECT_NAME {
            return Err(format!("Keep the project name under {MAX_PROJECT_NAME} characters."));
        }
        if self.list_projects().iter().any(|p| Some(p.id.as_str()) != except && p.name.to_lowercase() == name.to_lowercase()) {
            return Err(format!("A project named '{name}' already exists."));
        }
        Ok(name)
    }

    pub fn create_project(&self, name: &str) -> Res<Project> {
        let name = self.check_project_name(name, None)?;
        let name = name.as_str();
        let base = slug(name);
        let mut id = base.clone();
        let mut i = 2;
        while self.project_dir(&id).exists() {
            id = format!("{base}-{i}");
            i += 1;
        }
        let p = Project { id: id.clone(), name: name.into(), created: now(), notes: String::new() };
        for d in ["inputs", "runs", "outputs", "logs"] {
            fs::create_dir_all(self.project_dir(&id).join(d)).map_err(e)?;
        }
        write_json(&self.project_dir(&id).join("project.json"), &p)?;
        Ok(p)
    }

    pub fn save_project(&self, p: &Project) -> Res<()> {
        write_json(&self.project_dir(&p.id).join("project.json"), p)
    }

    pub fn get_project(&self, id: &str) -> Res<Project> {
        read_json(&self.project_dir(id).join("project.json"))
    }

    // ---- inputs
    pub fn list_inputs(&self, pid: &str) -> Vec<InputSet> {
        let mut v: Vec<InputSet> = fs::read_dir(self.inputs_dir(pid))
            .map(|rd| {
                rd.flatten()
                    .filter(|e| is_record(&e.path()))
                    .filter_map(|e| read_json(&e.path()).ok())
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by(|a, b| a.added.cmp(&b.added));
        v
    }
    pub fn input_meta(&self, pid: &str, iid: &str) -> PathBuf {
        self.inputs_dir(pid).join(format!("{iid}.json"))
    }
    pub fn get_input(&self, pid: &str, iid: &str) -> Res<InputSet> {
        read_json(&self.input_meta(pid, iid))
    }
    pub fn save_input(&self, pid: &str, i: &InputSet) -> Res<()> {
        write_json(&self.input_meta(pid, &i.id), i)
    }

    // ---- runs
    pub fn list_runs(&self, pid: &str) -> Vec<RunRecord> {
        let mut v: Vec<RunRecord> = fs::read_dir(self.runs_dir(pid))
            .map(|rd| rd.flatten().filter(|e| is_record(&e.path())).filter_map(|e| read_json(&e.path()).ok()).collect())
            .unwrap_or_default();
        v.sort_by(|a, b| b.created.cmp(&a.created));
        v
    }
    pub fn get_run(&self, pid: &str, rid: &str) -> Res<RunRecord> {
        read_json(&self.runs_dir(pid).join(format!("{rid}.json")))
    }
    pub fn save_run(&self, r: &RunRecord) -> Res<()> {
        write_json(&self.runs_dir(&r.project_id).join(format!("{}.json", r.id)), r)
    }

    // ---- recipes
    pub fn list_recipes(&self) -> Vec<Recipe> {
        let mut v: Vec<Recipe> = fs::read_dir(self.root.join("recipes"))
            .map(|rd| rd.flatten().filter(|e| is_record(&e.path())).filter_map(|e| read_json(&e.path()).ok()).collect())
            .unwrap_or_default();
        v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        v
    }
    pub fn recipe_path(&self, id: &str) -> PathBuf {
        self.root.join("recipes").join(format!("{id}.json"))
    }
    pub fn save_recipe(&self, r: &Recipe) -> Res<()> {
        write_json(&self.recipe_path(&r.id), r)
    }

    // ---- command log
    pub fn read_commands(&self, pid: Option<&str>) -> Vec<CommandEntry> {
        let mut merged: HashMap<String, CommandEntry> = HashMap::new();
        let mut paths = vec![self.command_log(None)];
        if pid.is_some() {
            paths.push(self.command_log(pid));
        }
        for p in paths {
            let Ok(s) = fs::read_to_string(&p) else { continue };
            for line in s.lines() {
                if let Ok(c) = serde_json::from_str::<CommandEntry>(line) {
                    merged.insert(c.id.clone(), c);
                }
            }
        }
        let mut v: Vec<CommandEntry> = merged.into_values().collect();
        v.sort_by(|a, b| a.started.cmp(&b.started));
        v
    }
}

/// A saved `<id>.json` record, not a temp file of write_json caught mid-save
/// (which would show the same run or recipe twice) or other stray file.
fn is_record(p: &Path) -> bool {
    p.extension().map(|x| x == "json").unwrap_or(false)
        && !p.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(true)
}

/// Move a file, falling back to copy+delete across volumes.
pub fn move_file(src: &Path, dst: &Path) -> Res<()> {
    if let Some(d) = dst.parent() {
        fs::create_dir_all(d).map_err(e)?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    fs::copy(src, dst).map_err(e)?;
    fs::remove_file(src).map_err(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_files_are_not_listed() {
        let d = std::env::temp_dir().join(format!("mitea-gui-store-tmp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let store = Store::new(&d);
        store.ensure().unwrap();
        let r: Recipe = serde_json::from_str(r#"{"id":"r1","name":"a","params":{}}"#).unwrap();
        store.save_recipe(&r).unwrap();
        // A complete temp file caught between write and rename used to be listed too.
        fs::copy(store.recipe_path("r1"), d.join("recipes").join(".r1.json.abc.tmp")).unwrap();
        fs::copy(store.recipe_path("r1"), d.join("recipes").join("r1.json.tmp")).unwrap();
        assert_eq!(store.list_recipes().len(), 1);
    }
}
