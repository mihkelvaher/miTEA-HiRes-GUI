import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { askConfirm, askFields, askText } from "./Dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api, DEFAULT_PARAMS, errMsg, humanBytes, InputSet, Issue, normParams, Project, PythonEnv,
  Recipe, RunParams, RunRecord, sameParams, Settings, slugify,
} from "../api";
import RunForm from "./RunForm";
import RunsList from "./RunsList";
import { toast } from "./Toast";

interface Props {
  project: Project; settings: Settings; env: PythonEnv | null; recipes: Recipe[];
  onRecipesChanged: () => Promise<void> | void; recipeToApply: Recipe | null; onRecipeApplied: () => void;
  onProjectChanged: () => void;
}

export default function ProjectView(props: Props) {
  const { project, settings, env, recipes } = props;
  const [inputs, setInputs] = useState<InputSet[]>([]);
  const [runs, setRuns] = useState<RunRecord[]>([]);
  const [selected, setSelected] = useState<string[]>([]);
  const [names, setNames] = useState<Record<string, string>>({});
  const [params, setParams] = useState<RunParams>(() => loadDraft(project.id));
  const [recipe, setRecipe] = useState<Recipe | null>(null);
  const [issues, setIssues] = useState<Record<string, Issue[]>>({});
  const [dragging, setDragging] = useState(false);
  const [adding, setAdding] = useState<string | null>(null);
  const [progress, setProgress] = useState<Record<string, number>>({});
  const [copyMode, setCopyMode] = useState(settings.copyInputs);
  const [expanded, setExpanded] = useState<string | null>(null);
  const [badFields, setBadFields] = useState<Record<string, string>>({});
  const [starting, setStarting] = useState(false);
  // Bumped when params are replaced wholesale (recipe, reset, reuse) so number fields drop half-typed text.
  const [formKey, setFormKey] = useState(0);
  const onInvalid = useCallback((field: string, message: string | null) => {
    setBadFields((b) => {
      if ((b[field] ?? null) === message) return b;
      const c = { ...b };
      if (message) c[field] = message; else delete c[field];
      return c;
    });
  }, []);
  const replaceParams = (p: RunParams) => { setParams(p); setFormKey((k) => k + 1); };

  const refreshInputs = useCallback(async () => setInputs(await api.listInputs(project.id)), [project.id]);
  const refreshRuns = useCallback(async () => setRuns(await api.listRuns(project.id)), [project.id]);

  useEffect(() => { refreshInputs(); refreshRuns(); }, [refreshInputs, refreshRuns]);
  useEffect(() => { localStorage.setItem(`draft:${project.id}`, JSON.stringify(params)); }, [params, project.id]);

  // live run updates & tqdm progress
  useEffect(() => {
    const u1 = listen<RunRecord>("run-updated", ({ payload }) => {
      if (payload.projectId !== project.id) return;
      setRuns((rs) => {
        const i = rs.findIndex((r) => r.id === payload.id);
        if (i < 0) return [payload, ...rs];
        const c = rs.slice(); c[i] = payload; return c;
      });
      if (payload.status === "succeeded") toast(`Run finished: ${payload.datasetName}`, "ok");
      if (payload.status === "failed") toast(`Run failed: ${payload.datasetName}`, "error");
      if (["succeeded", "failed", "cancelled"].includes(payload.status)) refreshInputs();
    });
    const u2 = listen<{ jobId: string; percent: number }>("job-progress", ({ payload }) =>
      setProgress((p) => ({ ...p, [payload.jobId]: payload.percent })));
    return () => { u1.then((f) => f()); u2.then((f) => f()); };
  }, [project.id, refreshInputs]);

  // drag & drop anywhere on the window
  const addRef = useRef<(paths: string[]) => void>(() => {});
  useEffect(() => {
    const un = getCurrentWebview().onDragDropEvent((ev) => {
      const p = ev.payload;
      if (p.type === "enter" || p.type === "over") setDragging(true);
      else if (p.type === "leave") setDragging(false);
      else if (p.type === "drop") { setDragging(false); addRef.current(p.paths); }
    });
    return () => { un.then((f) => f()); };
  }, []);

  async function addPaths(paths: string[]) {
    if (!paths.length) return;
    if (adding) { toast("Still adding the previous drop…", "warn"); return; }
    setAdding(copyMode ? "Copying data into project…" : "Inspecting…");
    try {
      const added = await api.addInputs(project.id, paths, copyMode);
      // Pre-select only inputs that can run; a broken one would block the Run button at once.
      setSelected(added.filter((a) => !a.summary.issues.some((i) => i.level === "error")).map((a) => a.id));
      const errs = added.flatMap((a) => a.summary.issues.filter((i) => i.level === "error"));
      toast(`Added ${added.length} input set${added.length > 1 ? "s" : ""}${errs.length ? ` — ${errs.length} problem(s) found` : ""}`,
        errs.length ? "warn" : "ok");
    } catch (e) { toast(errMsg(e), "error"); }
    // Also after an error: inputs added before a later copy failed must still show up.
    finally { setAdding(null); refreshInputs(); }
  }
  addRef.current = addPaths;

  // apply a recipe chosen in the sidebar
  useEffect(() => {
    if (props.recipeToApply) { applyRecipe(props.recipeToApply); props.onRecipeApplied(); }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.recipeToApply]);

  // A recipe deleted from the sidebar must not stay selected here (“Update recipe” would recreate it).
  useEffect(() => {
    if (recipe && !recipes.some((r) => r.id === recipe.id)) setRecipe(null);
  }, [recipes, recipe]);

  function applyRecipe(r: Recipe | null) {
    setRecipe(r);
    if (r) {
      replaceParams(normParams({ ...DEFAULT_PARAMS, ...r.params }));
      const types = new Set(inputs.filter((i) => selected.includes(i.id)).map((i) => i.summary.dataType));
      if (r.dataType && types.size && !types.has(r.dataType as never))
        toast(`Recipe "${r.name}" was made for ${r.dataType} data; the selection is ${[...types].join(", ")}.`, "warn");
      if (r.miteaVersion && env?.miteaVersion && r.miteaVersion !== env.miteaVersion)
        toast(`Recipe saved with miTEA-HiRes ${r.miteaVersion}; installed is ${env.miteaVersion}. Results may differ.`, "warn");
    }
  }

  const selectedInputs = useMemo(() => inputs.filter((i) => selected.includes(i.id)), [inputs, selected]);
  const datasetName = (i: InputSet) => names[i.id] ?? slugify(i.name);

  // debounced validation of every selected input (or params alone)
  useEffect(() => {
    let stale = false;
    const t = setTimeout(async () => {
      const out: Record<string, Issue[]> = {};
      try {
        if (selectedInputs.length === 0) out["_"] = await api.validateRun(project.id, null, "preview", params);
        for (const i of selectedInputs) out[i.id] = await api.validateRun(project.id, i.id, datasetName(i), params);
      } catch (e) { out["_"] = [{ level: "error", field: "input", message: errMsg(e) }]; }
      // A slower, older validation must not overwrite the result for the current settings.
      if (!stale) setIssues(out);
    }, 250);
    return () => { stale = true; clearTimeout(t); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [params, selectedInputs, names, env, project.id]);

  const dupNames = useMemo(() => {
    const seen = new Map<string, number>();
    selectedInputs.forEach((i) => seen.set(datasetName(i), (seen.get(datasetName(i)) ?? 0) + 1));
    return [...seen].filter(([, n]) => n > 1).map(([k]) => k);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedInputs, names]);

  const errorCount = Object.values(issues).flat().filter((i) => i.level === "error").length + dupNames.length
    + Object.keys(badFields).length;
  const recipeModified = recipe ? !sameParams(recipe.params, params) : false;
  const busyRun = runs.some((r) => r.status === "running" || r.status === "queued");

  async function startRuns() {
    if (!selectedInputs.length || starting) return;
    const mixed = new Set(selectedInputs.map((i) => i.summary.dataType)).size > 1;
    if (mixed && !(await askConfirm("The selection mixes single-cell and spatial data. Type-specific settings only apply where relevant.", { okLabel: "Run anyway" }))) return;
    setStarting(true);
    try {
      const created = await api.startRuns(project.id,
        selectedInputs.map((i) => ({ inputId: i.id, datasetName: datasetName(i) })),
        normParams(params), recipe && !recipeModified ? recipe.id : null);
      toast(`${created.length} run${created.length > 1 ? "s" : ""} queued${busyRun ? " (after the current run)" : ""}`, "ok");
    } catch (e) { toast(errMsg(e), "error"); }
    finally { setStarting(false); }
  }

  async function saveRecipe(asNew: boolean) {
    if (Object.keys(badFields).length) { toast(`Fix the highlighted number field first: ${Object.values(badFields)[0]}`, "error"); return; }
    const named = asNew || !recipe;
    let name = recipe?.name ?? "";
    let description = named ? "" : recipe?.description ?? "";
    if (named) name = recipe ? `${recipe.name} (copy)` : "";
    let problem: string | undefined;
    const types = [...new Set(selectedInputs.map((i) => i.summary.dataType))];
    // Ask again with the error shown (and the typed text kept) until it saves or is cancelled.
    for (;;) {
      if (named) {
        const r = await askFields("Save recipe", [
          { label: "Name", value: name, required: true, maxLength: 100 },
          { label: "Short description", value: description, maxLength: 300 },
        ], { okLabel: "Save recipe", error: problem });
        if (!r) return;
        [name, description] = r;
      }
      try {
        const saved = await api.saveRecipe({
          id: named ? "" : recipe!.id, name, description, params: normParams(params),
          dataType: types.length === 1 ? types[0] : recipe?.dataType ?? null,
          miteaVersion: env?.miteaVersion ?? null, created: named ? "" : recipe!.created, updated: "", schema: 1,
        });
        // Reload the list first: selecting a recipe the list does not have yet would be undone
        // by the "recipe was deleted" check above.
        await props.onRecipesChanged();
        setRecipe(saved);
        toast(`Recipe "${saved.name}" saved`, "ok");
        return;
      } catch (e) {
        if (!named) { toast(errMsg(e), "error"); return; }
        problem = errMsg(e);
      }
    }
  }

  async function removeInput(i: InputSet) {
    const msg = i.mode === "copied"
      ? `Remove "${i.name}" and permanently delete its copied data (${humanBytes(i.summary.totalBytes)}) from the project? Your original files are not touched. Runs and outputs are kept.`
      : `Remove "${i.name}" from the project? The referenced folder on disk is not touched.`;
    if (!(await askConfirm(msg, { title: "Remove input", okLabel: "Remove", danger: true }))) return;
    try { await api.removeInput(project.id, i.id); setSelected((s) => s.filter((x) => x !== i.id)); refreshInputs(); }
    catch (e) { toast(errMsg(e), "error"); }
  }

  async function renameInput(i: InputSet) {
    const old = i.name;
    const n = await askText("Rename input", old, {
      okLabel: "Rename", maxLength: 100, apply: (v) => v === old ? Promise.resolve() : api.renameInput(project.id, i.id, v),
    });
    if (n !== null && n !== old) refreshInputs();
  }

  async function renameProject() {
    const old = project.name;
    const n = await askText("Rename project", old, {
      okLabel: "Rename", maxLength: 100, apply: (v) => v === old ? Promise.resolve() : api.updateProject({ ...project, name: v }),
    });
    if (n !== null && n !== old) props.onProjectChanged();
  }

  function rerun(r: RunRecord) {
    replaceParams(normParams({ ...DEFAULT_PARAMS, ...r.params }));
    setRecipe(recipes.find((x) => x.id === r.recipeId) ?? null);
    if (inputs.some((i) => i.id === r.inputId)) {
      setSelected([r.inputId]);
      setNames((n) => ({ ...n, [r.inputId]: r.datasetName }));
    } else toast("The input of that run was removed; parameters loaded only.", "warn");
    window.scrollTo({ top: 0, behavior: "smooth" });
  }

  return (
    <div className="project">
      {dragging && <div className="drop-overlay">Drop data folders or files to add them to “{project.name}”</div>}
      <header className="project-head">
        <h1 onDoubleClick={renameProject} title="Double-click to rename">{project.name}</h1>
        <div className="row">
          <button className="ghost" onClick={async () => {
            try { await api.openPath(await api.projectDir(project.id)); } catch (e) { toast(errMsg(e), "error"); }
          }}>Open project folder</button>
        </div>
      </header>

      <section className="card">
        <div className="dropzone" onClick={async () => {
          const d = await open({ directory: true, multiple: true });
          if (d) addPaths(Array.isArray(d) ? d : [d]);
        }}>
          {adding ? <span className="busy">{adding}</span> : <>
            <strong>Drop a dataset folder here</strong>
            <span className="muted small">
              Single-cell: a folder with .txt / .tsv / 10X (.mtx + _genes.tsv + _barcodes.tsv) / .pkl, optionally .gz.
              {" "}Spatial (Visium): a folder containing filtered_feature_bc_matrix and spatial. Several folders = several inputs.
            </span>
          </>}
        </div>
        <div className="row small">
          <label className="check">
            <input type="checkbox" checked={copyMode} onChange={(e) => setCopyMode(e.target.checked)} />
            Copy into project (originals stay untouched)
          </label>
          <button className="link" onClick={async () => {
            const f = await open({ multiple: true });
            if (f) addPaths(Array.isArray(f) ? f : [f]);
          }}>…or pick individual files</button>
        </div>
      </section>

      <section className="card">
        <h3>Inputs <span className="muted small">select one or more to run</span></h3>
        {inputs.length === 0 && <p className="muted">No inputs yet.</p>}
        <ul className="inputs">
          {inputs.map((i) => {
            const errs = i.summary.issues.filter((x) => x.level === "error").length;
            const warns = i.summary.issues.filter((x) => x.level === "warning").length;
            const cells = i.summary.columnsPerMatrix.map(([, n]) => n).filter((n): n is number => n !== null);
            return (
              <li key={i.id} className={selected.includes(i.id) ? "sel" : ""}>
                <div className="row">
                  <input type="checkbox" checked={selected.includes(i.id)}
                    onChange={(e) => setSelected((s) => e.target.checked ? [...s, i.id] : s.filter((x) => x !== i.id))} />
                  <strong className="grow" onClick={() => setExpanded(expanded === i.id ? null : i.id)}>{i.name}</strong>
                  <span className={`chip ${i.summary.dataType}`}>{i.summary.dataType}</span>
                  <span className="chip">{i.summary.format}{i.summary.matrixCount > 1 ? ` ×${i.summary.matrixCount}` : ""}</span>
                  <span className="muted small">{humanBytes(i.summary.totalBytes)}</span>
                  {cells.length > 0 && <span className="muted small">{cells.reduce((a, b) => a + b, 0).toLocaleString()} {i.summary.dataType === "spatial" ? "spots" : "cells"}</span>}
                  {i.mode === "referenced" && <span className="chip warn" title={i.dataPath}>in place</span>}
                  {errs > 0 && <span className="chip error">{errs} error{errs > 1 ? "s" : ""}</span>}
                  {warns > 0 && <span className="chip warning">{warns} warning{warns > 1 ? "s" : ""}</span>}
                  <button className="icon" title="Details" onClick={() => setExpanded(expanded === i.id ? null : i.id)}>⋯</button>
                </div>
                {expanded === i.id && (
                  <div className="input-detail">
                    <IssueList issues={i.summary.issues} />
                    <p className="small mono">{i.dataPath}</p>
                    {i.originalPaths.length > 0 && <p className="small muted">from {i.originalPaths.join(", ")}</p>}
                    <details><summary className="small">{i.summary.files.length} files</summary>
                      <ul className="small mono files">{i.summary.files.slice(0, 200).map((f) => <li key={f.relPath}>{f.relPath} <span className="muted">{humanBytes(f.size)}</span></li>)}</ul>
                    </details>
                    <div className="row">
                      <button onClick={() => renameInput(i)}>Rename</button>
                      <button onClick={async () => {
                        try { await api.reinspectInput(project.id, i.id); } catch (e) { toast(errMsg(e), "error"); }
                        refreshInputs();
                      }}>Re-check files</button>
                      <button onClick={() => api.revealPath(i.dataPath).catch((e) => toast(errMsg(e), "error"))}>Reveal</button>
                      <button className="danger" onClick={() => removeInput(i)}>Remove</button>
                    </div>
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      </section>

      <section className="card">
        <div className="row">
          <h3 className="grow">Run settings</h3>
          <select value={recipe?.id ?? ""} onChange={(e) => applyRecipe(recipes.find((r) => r.id === e.target.value) ?? null)}>
            <option value="">— no recipe —</option>
            {recipes.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}
          </select>
          {recipe && recipeModified && <span className="chip warning" title="Settings differ from the recipe">modified</span>}
          {recipe && recipeModified && <button onClick={() => saveRecipe(false)}>Update recipe</button>}
          <button onClick={() => saveRecipe(true)}>Save as recipe…</button>
          <button className="ghost" onClick={() => { replaceParams(DEFAULT_PARAMS); setRecipe(null); }}>Reset</button>
        </div>

        {selectedInputs.length > 0 && (
          <div className="datasets">
            {selectedInputs.map((i) => (
              <div key={i.id} className="dataset-row">
                <span className="grow">{i.name}</span>
                <label className="small">dataset name</label>
                <input value={datasetName(i)} onChange={(e) => setNames((n) => ({ ...n, [i.id]: e.target.value }))} />
                {dupNames.includes(datasetName(i)) && <span className="err small">duplicate name</span>}
              </div>
            ))}
          </div>
        )}

        <RunForm key={formKey} params={params} onChange={setParams} inputs={selectedInputs} issues={issues} env={env}
          onInvalid={onInvalid} />

        <div className="row end run-bar">
          {selectedInputs.length === 0 && <span className="muted small">Select inputs above to run.</span>}
          {errorCount > 0 && selectedInputs.length > 0 && <button className="link err small" title="Show the first problem"
            onClick={() => document.querySelector(".card .issues li.error, input.invalid")?.scrollIntoView({ behavior: "smooth", block: "center" })}>
            {errorCount} problem(s) must be fixed before running</button>}
          <button className="primary" disabled={!selectedInputs.length || errorCount > 0 || starting} onClick={startRuns}>
            Run{selectedInputs.length > 1 ? ` on ${selectedInputs.length} inputs` : ""}{recipe && !recipeModified ? ` with “${recipe.name}”` : ""}
          </button>
        </div>
      </section>

      <RunsList runs={runs} progress={progress} projectId={project.id} onRerun={rerun} env={env} />
    </div>
  );
}

export function IssueList({ issues, field }: { issues: Issue[]; field?: string }) {
  const list = field ? issues.filter((i) => i.field === field) : issues;
  if (!list.length) return null;
  return (
    <ul className="issues">
      {list.map((i, k) => <li key={k} className={i.level}>{i.message}</li>)}
    </ul>
  );
}

function loadDraft(pid: string): RunParams {
  try {
    const s = localStorage.getItem(`draft:${pid}`);
    return s ? normParams({ ...DEFAULT_PARAMS, ...JSON.parse(s) }) : DEFAULT_PARAMS;
  } catch { return DEFAULT_PARAMS; }
}
