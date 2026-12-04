//! Data types shared between the Rust backend and the web UI (serialized as JSON).

use serde::{Deserialize, Serialize};

pub const SPECIES: [&str; 2] = ["homo_sapiens", "mus_musculus"];
pub const MIR_FIGURES: [&str; 4] = ["top_10", "top_100", "bottom_10", "all"];
pub const DEFAULT_SAMPLE_SIZE: u32 = 10_000;
pub const DEFAULT_THRESH: f64 = 0.00001;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
    Info,
}

/// A validation finding. `field` names the form field it belongs to (or "input", "env").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub level: Level,
    pub field: String,
    pub message: String,
}

impl Issue {
    pub fn err(field: &str, msg: impl Into<String>) -> Self {
        Self { level: Level::Error, field: field.into(), message: msg.into() }
    }
    pub fn warn(field: &str, msg: impl Into<String>) -> Self {
        Self { level: Level::Warning, field: field.into(), message: msg.into() }
    }
    pub fn info(field: &str, msg: impl Into<String>) -> Self {
        Self { level: Level::Info, field: field.into(), message: msg.into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub workspace_dir: String,
    pub python_path: Option<String>,
    /// Copy dropped data into the project (true, default) or reference it in place.
    pub copy_inputs: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub created: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub rel_path: String,
    pub size: u64,
}

/// Result of inspecting a dataset folder, without loading it into memory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputSummary {
    /// "scRNAseq" | "spatial" | "unknown"
    pub data_type: String,
    /// "pkl" | "txt" | "mtx" | "tsv" | "visium" | "none"
    pub format: String,
    pub files: Vec<FileInfo>,
    pub total_bytes: u64,
    /// Number of matrices that would be merged (single-cell).
    pub matrix_count: usize,
    /// Approximate cells/spots per matrix (header or barcodes), where readable.
    pub columns_per_matrix: Vec<(String, Option<usize>)>,
    pub has_cached_pkl: bool,
    pub issues: Vec<Issue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputSet {
    pub id: String,
    pub name: String,
    pub original_paths: Vec<String>,
    /// "copied" | "referenced"
    pub mode: String,
    /// Folder handed to miTEA-HiRes as --data_path.
    pub data_path: String,
    pub added: String,
    pub summary: InputSummary,
}

/// Every tunable flag of the CLI except the per-dataset ones (data_path, results_path).
/// Missing fields (older or hand-written recipe files) take their defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunParams {
    pub species: String,
    pub mir_figures: String,
    pub mir_list: Vec<String>,
    /// Empty = 'Total' mode; exactly two = 'Comparative' mode.
    pub populations: Vec<String>,
    pub preprocess: bool,
    pub sample_size: u32,
    pub thresh: f64,
    pub filter_spots: Option<u32>,
    pub cpus: Option<u32>,
    pub debug: bool,
}

impl Default for RunParams {
    fn default() -> Self {
        Self {
            species: "homo_sapiens".into(),
            mir_figures: "top_10".into(),
            mir_list: vec![],
            populations: vec![],
            preprocess: true,
            sample_size: DEFAULT_SAMPLE_SIZE,
            thresh: DEFAULT_THRESH,
            filter_spots: None,
            cpus: None,
            debug: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipe {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub params: RunParams,
    /// Data type the recipe was authored for; used to warn on mismatches.
    #[serde(default)]
    pub data_type: Option<String>,
    /// miTEA-HiRes version the recipe was saved with.
    #[serde(default)]
    pub mitea_version: Option<String>,
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub updated: String,
    #[serde(default = "default_schema")]
    pub schema: u32,
}

/// Recipe file format version written by this build. Files with a higher number
/// come from a newer app and are refused rather than half-read.
pub const RECIPE_SCHEMA: u32 = 1;

fn default_schema() -> u32 {
    RECIPE_SCHEMA
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub id: String,
    pub project_id: String,
    pub input_id: String,
    pub input_name: String,
    pub dataset_name: String,
    pub params: RunParams,
    pub recipe_id: Option<String>,
    pub recipe_name: Option<String>,
    pub data_type: String,
    /// "queued" | "running" | "succeeded" | "failed" | "cancelled"
    pub status: String,
    pub results_dir: String,
    pub log_file: String,
    pub command: Vec<String>,
    pub created: String,
    pub started: Option<String>,
    pub ended: Option<String>,
    pub exit_code: Option<i32>,
    pub progress: Option<f64>,
    pub error_hint: Option<String>,
    pub mitea_version: Option<String>,
    #[serde(default)]
    pub outputs: Vec<String>,
}

/// One entry of the command log (the side panel). Appended as JSON lines.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandEntry {
    pub id: String,
    pub project_id: Option<String>,
    /// "run" | "env" | "setup" | "fs"
    pub kind: String,
    pub label: String,
    /// Shell-quoted, copy-pasteable command line.
    pub command: String,
    pub cwd: Option<String>,
    /// "running" | "succeeded" | "failed" | "cancelled" | "done"
    pub status: String,
    pub started: String,
    pub ended: Option<String>,
    pub exit_code: Option<i32>,
    pub log_file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PythonEnv {
    pub path: String,
    pub version: Option<String>,
    pub version_ok: bool,
    pub mitea_version: Option<String>,
    pub mitea_dir: Option<String>,
    pub numpy: Option<String>,
    pub pandas: Option<String>,
    pub cpu_count: Option<u32>,
    pub managed: bool,
    /// xlmhg's compiled extension imports. Its pure-Python fallback is broken
    /// (signature mismatch) in xlmhg 2.5.4, so runs fail without it.
    pub xlmhg_compiled: bool,
    pub error: Option<String>,
}
