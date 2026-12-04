// Dev-only fake backend so the UI can be exercised in a plain browser
// (`pnpm dev`, then open http://localhost:1437). Loaded only when no Tauri
// runtime is present; never part of the desktop app's behaviour.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import type { CommandEntry, InputSet, Issue, Project, PythonEnv, Recipe, RunParams, RunRecord, Settings } from "../api";

const now = () => new Date().toISOString();
let seq = 0;
const id = () => `${Date.now()}-${++seq}`;

const env: PythonEnv = {
  path: "/mock/app/python-env/bin/python", version: "3.10.22", versionOk: true, miteaVersion: "0.0.19",
  miteaDir: "/mock/mitea_hires", numpy: "1.23.0", pandas: "1.5.2", cpuCount: 8, managed: true, xlmhgCompiled: true, error: null,
};
let settings: Settings = { workspaceDir: "/mock/Documents/miTEA-HiRes", pythonPath: null, copyInputs: true };
let engineState: "none" | "installing" | "ready" = "none";
const projects: Project[] = [];
const inputs: Record<string, InputSet[]> = {};
const runs: Record<string, RunRecord[]> = {};
const recipes: Recipe[] = [];
const commands: CommandEntry[] = [];
let dialogPath: string | string[] | null = null;
(window as unknown as { __mockDialog: (p: string | string[] | null) => void }).__mockDialog = (p) => { dialogPath = p; };

function logCmd(c: Partial<CommandEntry> & { label: string }) {
  const e: CommandEntry = {
    id: id(), projectId: null, kind: "setup", command: c.label, cwd: null, status: "running",
    started: now(), ended: null, exitCode: null, logFile: null, ...c,
  };
  commands.push(e);
  emit("command-log", e);
  return e;
}
function finishCmd(e: CommandEntry, ok = true) {
  Object.assign(e, { status: ok ? "succeeded" : "failed", ended: now(), exitCode: ok ? 0 : 1 });
  emit("command-log", { ...e });
}

function startSetup() {
  engineState = "installing";
  const steps = ["Download Python 3.10", "Create private Python environment", "Install miTEA-HiRes"];
  let i = 0;
  const next = () => {
    if (i === steps.length) {
      engineState = "ready";
      settings = { ...settings, pythonPath: env.path };
      emit("setup-finished", { jobId: "setup", ok: true, python: env.path });
      return;
    }
    const e = logCmd({ label: steps[i++], command: `uv ${i}` });
    setTimeout(() => { finishCmd(e); next(); }, 700);
  };
  next();
}

function summary(path: string): InputSet["summary"] {
  const spatial = /visium|spatial/i.test(path);
  const bad = /bad|empty/i.test(path);
  const issues: Issue[] = bad ? [{ level: "error", field: "input", message: "No supported matrix found (.txt, .tsv, .mtx, or .pkl)." }] : [];
  return {
    dataType: bad ? "unknown" : spatial ? "spatial" : "scRNAseq", format: bad ? "none" : spatial ? "visium" : "txt",
    files: [{ relPath: "counts_1.txt", size: 463131 }, { relPath: "counts_2.txt", size: 462995 }],
    totalBytes: 926126, matrixCount: spatial ? 1 : 2,
    columnsPerMatrix: [["counts_1.txt", 150], ["counts_2.txt", 150]], hasCachedPkl: false, issues,
  };
}

function validate(params: RunParams, datasetName: string, input?: InputSet): Issue[] {
  const v: Issue[] = [];
  if (!datasetName.trim()) v.push({ level: "error", field: "datasetName", message: "Dataset name is required." });
  else if (!/^[A-Za-z0-9._-]+$/.test(datasetName)) v.push({ level: "error", field: "datasetName", message: "Use only letters, digits, '-', '_' and '.'." });
  if (engineState !== "ready") v.push({ level: "error", field: "env", message: "The analysis engine is still being set up." });
  const pops = params.populations.map((p) => p.trim()).filter(Boolean);
  if (params.populations.length && pops.length !== 2) v.push({ level: "error", field: "populations", message: "Comparative mode needs exactly two population labels." });
  if (pops.length === 2 && input) v.push({ level: "info", field: "populations", message: `${pops[0]}: 150 cells, ${pops[1]}: 150 cells, unmatched ('Other'): 0.` });
  for (const m of params.mirList) if (!m.startsWith(params.species === "mus_musculus" ? "mmu-" : "hsa-")) v.push({ level: "error", field: "mirList", message: `${m} does not match the species.` });
  if (input) v.push(...input.summary.issues.filter((i) => i.level === "error"));
  if (input && params.preprocess && params.sampleSize / input.summary.matrixCount > 150)
    v.push({ level: "error", field: "sampleSize", message: `counts_1.txt has ~150 cells but ${Math.floor(params.sampleSize / input.summary.matrixCount)} would be sampled from each file.` });
  return v;
}

function runLater(pid: string, r: RunRecord) {
  setTimeout(() => {
    r.status = "running"; r.started = now(); emit("run-updated", { ...r });
    const e = logCmd({ kind: "run", projectId: pid, label: `miTEA-HiRes · ${r.datasetName}`, command: "python -c ... --data_path=..." });
    let pct = 0;
    const t = setInterval(() => {
      pct += 20;
      emit("job-progress", { jobId: r.id, percent: pct, label: "" });
      emit("job-output", { jobId: e.id, line: `${pct}%|███`, stream: "stderr" });
      if (r.status === "cancelled") { clearInterval(t); finishCmd(e, false); return; }
      if (pct >= 100) {
        clearInterval(t);
        const fail = r.datasetName.includes("fail");
        Object.assign(r, {
          status: fail ? "failed" : "succeeded", ended: now(), exitCode: fail ? 1 : 0, progress: 100,
          errorHint: fail ? "Sample size is larger than the number of cells in one of the files." : null,
          outputs: fail ? [] : ["e2e_report.html", "activity maps/a.jpg"],
        });
        emit("run-updated", { ...r });
        finishCmd(e, !fail);
      }
    }, 600);
  }, 300);
}

export function installMockBackend() {
  mockWindows("main");
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, any>;
    switch (cmd) {
      case "get_settings": return { ...settings };
      case "set_settings": settings = { ...a.settings, pythonPath: settings.pythonPath }; return { ...settings };
      case "ensure_env":
        if (engineState === "ready") return { state: "ready", env, message: null };
        if (engineState === "none") startSetup();
        return { state: "installing", env: null, message: null };
      case "get_env": return engineState === "ready" ? env : null;
      case "detect_pythons": return [env, { ...env, path: "/usr/bin/python3", version: "3.9.6", miteaVersion: null, managed: false }];
      case "probe_python": return { ...env, path: a.path, managed: false };
      case "use_python": throw "miTEA-HiRes is not installed in this Python. Use “Install miTEA-HiRes into it” first.";
      case "setup_status": return engineState === "installing" ? "setup" : null;
      case "auto_setup": case "setup_env": startSetup(); return "setup";
      case "has_uv": return true;
      case "path_info": return { appData: "/mock/app", managedPython: env.path, workspace: settings.workspaceDir, os: "macos" };
      case "list_projects": return projects.map((p) => ({ ...p }));
      case "create_project": {
        const name = String(a.name).trim();
        if (!name) throw "Project name is required.";
        if (projects.some((p) => p.name.toLowerCase() === name.toLowerCase())) throw `A project named '${name}' already exists.`;
        const p = { id: name.replace(/\W+/g, "_") + id(), name, created: now(), notes: "" };
        projects.push(p); inputs[p.id] = []; runs[p.id] = [];
        return { ...p };
      }
      case "update_project": {
        const name = String(a.project.name).trim();
        if (projects.some((x) => x.id !== a.project.id && x.name.toLowerCase() === name.toLowerCase())) throw `A project named '${name}' already exists.`;
        const p = projects.find((x) => x.id === a.project.id)!; p.name = name; return { ...p };
      }
      case "project_dir": return `${settings.workspaceDir}/projects/${a.projectId}`;
      case "list_inputs": return (inputs[a.projectId] ?? []).map((i) => ({ ...i }));
      case "add_inputs": {
        const out = (a.paths as string[]).map((path) => ({
          id: id(), name: path.split("/").pop() || path, originalPaths: [path], mode: a.copy ? "copied" : "referenced",
          dataPath: `${settings.workspaceDir}/projects/${a.projectId}/inputs/x`, added: now(), summary: summary(path),
        } as InputSet));
        inputs[a.projectId].push(...out);
        return out;
      }
      case "reinspect_input": return inputs[a.projectId].find((i) => i.id === a.inputId);
      case "rename_input": { const i = inputs[a.projectId].find((x) => x.id === a.inputId)!; i.name = a.name.trim(); return { ...i }; }
      case "remove_input": inputs[a.projectId] = inputs[a.projectId].filter((i) => i.id !== a.inputId); return null;
      case "validate_run": return validate(a.params, a.datasetName, inputs[a.projectId]?.find((i) => i.id === a.inputId));
      case "start_runs": {
        const created = (a.items as { inputId: string; datasetName: string }[]).map((it) => {
          const input = inputs[a.projectId].find((i) => i.id === it.inputId)!;
          const errs = validate(a.params, it.datasetName, input).filter((i) => i.level === "error");
          if (errs.length) throw `${input.name}: ${errs.map((e) => e.message).join(" ")}`;
          const r: RunRecord = {
            id: id(), projectId: a.projectId, inputId: it.inputId, inputName: input.name, datasetName: it.datasetName,
            params: a.params, recipeId: a.recipeId, recipeName: recipes.find((x) => x.id === a.recipeId)?.name ?? null,
            dataType: input.summary.dataType, status: "queued", resultsDir: "/mock/out", logFile: "/mock/log",
            command: ["-c", "..."], created: now(), started: null, ended: null, exitCode: null, progress: null,
            errorHint: null, miteaVersion: "0.0.19", outputs: [],
          };
          runs[a.projectId].unshift(r);
          return r;
        });
        created.forEach((r) => { emit("run-updated", { ...r }); runLater(a.projectId, r); });
        return created;
      }
      case "list_runs": return (runs[a.projectId] ?? []).map((r) => ({ ...r }));
      case "cancel_run": { const r = runs[a.projectId].find((x) => x.id === a.runId)!; if (r.status !== "running" && r.status !== "queued") return null; r.status = "cancelled"; r.ended = now(); emit("run-updated", { ...r }); return null; }
      case "read_text_tail": return "[12:00:00] I1204 Dataset name: e2e.\n[12:00:01] 100%|██████████|";
      case "list_recipes": return recipes.map((r) => ({ ...r }));
      case "save_recipe": {
        const r = { ...a.recipe, name: a.recipe.name.trim() } as Recipe;
        if (!r.name) throw "Recipe name is required.";
        if (recipes.some((x) => x.id !== r.id && x.name.toLowerCase() === r.name.toLowerCase())) throw `A recipe named '${r.name}' already exists.`;
        if (!r.id) { r.id = id(); r.created = now(); recipes.push(r); }
        else { const i = recipes.findIndex((x) => x.id === r.id); if (i < 0) throw "This recipe was deleted."; recipes[i] = r; }
        r.updated = now();
        return { ...r };
      }
      case "delete_recipe": recipes.splice(recipes.findIndex((r) => r.id === a.id), 1); return null;
      case "export_recipe": return null;
      case "import_recipe": throw "Not a valid recipe file: expected value at line 1 column 1";
      case "list_commands": return commands.filter((c) => !c.projectId || c.projectId === a.projectId);
      case "open_path": case "reveal_path": return null;
      case "plugin:dialog|open": case "plugin:dialog|save": { const p = dialogPath; dialogPath = null; return p; }
      default:
        console.warn("[mock] unhandled command", cmd, args);
        return null;
    }
  }, { shouldMockEvents: true });
}

/** Simulate dropping files/folders onto the window. */
export function mockDrop(paths: string[]) {
  emit("tauri://drag-drop", { paths, position: { x: 10, y: 10 } });
}
(window as unknown as { __mockDrop: typeof mockDrop }).__mockDrop = mockDrop;
