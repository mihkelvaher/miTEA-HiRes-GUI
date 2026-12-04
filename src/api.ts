import { invoke } from "@tauri-apps/api/core";

export type Level = "error" | "warning" | "info";
export interface Issue { level: Level; field: string; message: string }

export interface Settings { workspaceDir: string; pythonPath: string | null; copyInputs: boolean }
export interface Project { id: string; name: string; created: string; notes: string }
export interface FileInfo { relPath: string; size: number }
export interface InputSummary {
  dataType: "scRNAseq" | "spatial" | "unknown";
  format: string;
  files: FileInfo[];
  totalBytes: number;
  matrixCount: number;
  columnsPerMatrix: [string, number | null][];
  hasCachedPkl: boolean;
  issues: Issue[];
}
export interface InputSet {
  id: string; name: string; originalPaths: string[]; mode: "copied" | "referenced";
  dataPath: string; added: string; summary: InputSummary;
}
export interface RunParams {
  species: string; mirFigures: string; mirList: string[]; populations: string[];
  preprocess: boolean; sampleSize: number; thresh: number;
  filterSpots: number | null; cpus: number | null; debug: boolean;
}
export interface Recipe {
  id: string; name: string; description: string; params: RunParams;
  dataType: string | null; miteaVersion: string | null; created: string; updated: string; schema: number;
}
export type RunStatus = "queued" | "running" | "succeeded" | "failed" | "cancelled" | "interrupted";
export interface RunRecord {
  id: string; projectId: string; inputId: string; inputName: string; datasetName: string;
  params: RunParams; recipeId: string | null; recipeName: string | null; dataType: string;
  status: RunStatus; resultsDir: string; logFile: string; command: string[];
  created: string; started: string | null; ended: string | null; exitCode: number | null;
  progress: number | null; errorHint: string | null; miteaVersion: string | null; outputs: string[];
}
export interface CommandEntry {
  id: string; projectId: string | null; kind: "run" | "env" | "setup" | "fs"; label: string;
  command: string; cwd: string | null; status: string; started: string; ended: string | null;
  exitCode: number | null; logFile: string | null;
}
export interface PythonEnv {
  path: string; version: string | null; versionOk: boolean; miteaVersion: string | null;
  miteaDir: string | null; numpy: string | null; pandas: string | null; cpuCount: number | null;
  managed: boolean; xlmhgCompiled: boolean; error: string | null;
}

export interface EnvStatus {
  state: "ready" | "installing" | "failed" | "unavailable";
  env: PythonEnv | null;
  message: string | null;
}

export const DEFAULT_PARAMS: RunParams = {
  species: "homo_sapiens", mirFigures: "top_10", mirList: [], populations: [],
  preprocess: true, sampleSize: 10000, thresh: 0.00001, filterSpots: null, cpus: null, debug: false,
};

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<Settings>("set_settings", { settings }),
  detectPythons: () => invoke<PythonEnv[]>("detect_pythons"),
  getEnv: (refresh = false) => invoke<PythonEnv | null>("get_env", { refresh }),
  probePython: (path: string) => invoke<PythonEnv>("probe_python", { path }),
  setupStatus: () => invoke<string | null>("setup_status"),
  autoSetup: () => invoke<string>("auto_setup"),
  ensureEnv: (retry = false) => invoke<EnvStatus>("ensure_env", { retry }),
  usePython: (path: string | null) => invoke<PythonEnv>("use_python", { path }),
  hasUv: () => invoke<boolean>("has_uv"),
  setupEnv: (basePython: string, upgradeOnly: boolean) => invoke<string>("setup_env", { basePython, upgradeOnly }),
  listProjects: () => invoke<Project[]>("list_projects"),
  createProject: (name: string) => invoke<Project>("create_project", { name }),
  updateProject: (project: Project) => invoke<Project>("update_project", { project }),
  listInputs: (projectId: string) => invoke<InputSet[]>("list_inputs", { projectId }),
  addInputs: (projectId: string, paths: string[], copy: boolean) => invoke<InputSet[]>("add_inputs", { projectId, paths, copy }),
  reinspectInput: (projectId: string, inputId: string) => invoke<InputSet>("reinspect_input", { projectId, inputId }),
  renameInput: (projectId: string, inputId: string, name: string) => invoke<InputSet>("rename_input", { projectId, inputId, name }),
  removeInput: (projectId: string, inputId: string) => invoke<void>("remove_input", { projectId, inputId }),
  validateRun: (projectId: string, inputId: string | null, datasetName: string, params: RunParams) =>
    invoke<Issue[]>("validate_run", { projectId, inputId, datasetName, params }),
  startRuns: (projectId: string, items: { inputId: string; datasetName: string }[], params: RunParams, recipeId: string | null) =>
    invoke<RunRecord[]>("start_runs", { projectId, items, params, recipeId }),
  listRuns: (projectId: string) => invoke<RunRecord[]>("list_runs", { projectId }),
  cancelRun: (projectId: string, runId: string) => invoke<void>("cancel_run", { projectId, runId }),
  readTextTail: (path: string, maxBytes?: number) => invoke<string>("read_text_tail", { path, maxBytes }),
  listRecipes: () => invoke<Recipe[]>("list_recipes"),
  saveRecipe: (recipe: Recipe) => invoke<Recipe>("save_recipe", { recipe }),
  deleteRecipe: (id: string) => invoke<void>("delete_recipe", { id }),
  exportRecipe: (id: string, path: string) => invoke<void>("export_recipe", { id, path }),
  importRecipe: (path: string) => invoke<Recipe>("import_recipe", { path }),
  listCommands: (projectId: string | null) => invoke<CommandEntry[]>("list_commands", { projectId }),
  openPath: (path: string) => invoke<void>("open_path", { path }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
  projectDir: (projectId: string) => invoke<string>("project_dir", { projectId }),
  pathInfo: () => invoke<{ appData: string; managedPython: string; workspace: string; os: string }>("path_info"),
};

export function slugify(s: string) {
  return s.trim().replace(/[^A-Za-z0-9._-]+/g, "_").replace(/^_+|_+$/g, "").slice(0, 60) || "dataset";
}

export function humanBytes(n: number) {
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n.toFixed(i ? 1 : 0)} ${u[i]}`;
}

export function duration(a: string | null, b: string | null) {
  if (!a) return "";
  const ms = (b ? new Date(b) : new Date()).getTime() - new Date(a).getTime();
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}

export function errMsg(e: unknown) {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}

const isNum = (x: unknown): x is number => typeof x === "number" && Number.isFinite(x);
const strList = (x: unknown) => Array.isArray(x) ? x.filter((m): m is string => typeof m === "string").map((m) => m.trim()).filter(Boolean) : [];

/** Canonical form of params. Also repairs values from old drafts, recipes or runs
 *  (e.g. a null threshold left by an emptied number field) so they never reach the backend. */
export function normParams(p: RunParams): RunParams {
  return {
    species: typeof p.species === "string" ? p.species : DEFAULT_PARAMS.species,
    mirFigures: typeof p.mirFigures === "string" ? p.mirFigures : DEFAULT_PARAMS.mirFigures,
    mirList: strList(p.mirList),
    populations: strList(p.populations),
    preprocess: typeof p.preprocess === "boolean" ? p.preprocess : DEFAULT_PARAMS.preprocess,
    sampleSize: isNum(p.sampleSize) && Number.isInteger(p.sampleSize) && p.sampleSize >= 0 ? p.sampleSize : DEFAULT_PARAMS.sampleSize,
    thresh: isNum(p.thresh) ? p.thresh : DEFAULT_PARAMS.thresh,
    filterSpots: isNum(p.filterSpots) && Number.isInteger(p.filterSpots) && p.filterSpots >= 0 ? p.filterSpots : null,
    cpus: isNum(p.cpus) && Number.isInteger(p.cpus) && p.cpus >= 0 ? p.cpus : null,
    debug: p.debug === true,
  };
}

export function sameParams(a: RunParams, b: RunParams) {
  return JSON.stringify(normParams(a)) === JSON.stringify(normParams(b));
}
