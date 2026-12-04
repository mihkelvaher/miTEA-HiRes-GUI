import { useCallback, useEffect, useState } from "react";
import { DialogHost, askConfirm } from "./components/Dialog";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { api, EnvStatus, errMsg, Project, PythonEnv, Recipe, Settings } from "./api";
import ProjectView from "./components/ProjectView";
import LogPanel from "./components/LogPanel";
import SettingsModal from "./components/SettingsModal";
import { Toasts, toast } from "./components/Toast";
import "./styles.css";

export default function App() {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [env, setEnv] = useState<PythonEnv | null>(null);
  const [projects, setProjects] = useState<Project[]>([]);
  const [recipes, setRecipes] = useState<Recipe[]>([]);
  const [current, setCurrent] = useState<string | null>(localStorage.getItem("project"));
  const [showSettings, setShowSettings] = useState(false);
  const [newName, setNewName] = useState("");
  const [logOpen, setLogOpen] = useState(true);
  const [recipeToApply, setRecipeToApply] = useState<Recipe | null>(null);
  const [engine, setEngine] = useState<EnvStatus | null>(null);
  const [setupStep, setSetupStep] = useState<string | null>(null);

  const refreshProjects = useCallback(async () => setProjects(await api.listProjects()), []);
  const refreshRecipes = useCallback(async () => setRecipes(await api.listRecipes()), []);
  const refreshEnv = useCallback(async (refresh = false) => {
    try { setEnv(await api.getEnv(refresh)); } catch (e) { toast(errMsg(e), "error"); }
  }, []);

  /** Check the analysis engine; installs it automatically when missing. */
  const checkEngine = useCallback(async (retry = false) => {
    try {
      const st = await api.ensureEnv(retry);
      setEngine(st);
      if (st.state === "ready") { setEnv(st.env); setSetupStep(null); api.getSettings().then(setSettings).catch(() => {}); }
    } catch (e) { setEngine({ state: "failed", env: null, message: errMsg(e) }); }
  }, []);

  useEffect(() => {
    api.getSettings().then(setSettings);
    refreshProjects();
    refreshRecipes();
    checkEngine();
    const u1 = listen<{ ok: boolean }>("setup-finished", ({ payload }) => {
      checkEngine();
      if (payload.ok) toast("Analysis engine ready", "ok");
    });
    const u2 = listen<{ kind: string; status: string; label: string }>("command-log", ({ payload }) => {
      if (payload.kind === "setup" && payload.status === "running") {
        setSetupStep(payload.label);
        setEngine((e) => (e?.state === "installing" ? e : { state: "installing", env: null, message: null }));
      }
    });
    return () => { u1.then((f) => f()); u2.then((f) => f()); };
  }, [refreshProjects, refreshRecipes, checkEngine]);

  useEffect(() => {
    if (current) localStorage.setItem("project", current);
    if (current && projects.length && !projects.some((p) => p.id === current)) setCurrent(null);
  }, [current, projects]);

  async function createProject() {
    try {
      const p = await api.createProject(newName);
      setNewName("");
      await refreshProjects();
      setCurrent(p.id);
    } catch (e) { toast(errMsg(e), "error"); }
  }

  async function importRecipe() {
    const path = await open({ filters: [{ name: "Recipe", extensions: ["json"] }] });
    if (!path) return;
    try { await api.importRecipe(path as string); await refreshRecipes(); toast("Recipe imported", "ok"); }
    catch (e) { toast(errMsg(e), "error"); }
  }

  async function exportRecipe(r: Recipe) {
    const path = await save({ defaultPath: `${r.name.replace(/[^\w.-]+/g, "_")}.mitea-recipe.json` });
    if (!path) return;
    try { await api.exportRecipe(r.id, path); toast("Recipe exported", "ok"); } catch (e) { toast(errMsg(e), "error"); }
  }

  async function deleteRecipe(r: Recipe) {
    if (!(await askConfirm(`Delete recipe "${r.name}"? Runs that used it keep their own copy of the parameters.`, { title: "Delete recipe", okLabel: "Delete", danger: true }))) return;
    try { await api.deleteRecipe(r.id); refreshRecipes(); } catch (e) { toast(errMsg(e), "error"); }
  }

  const project = projects.find((p) => p.id === current) ?? null;
  const envOk = engine?.state === "ready";
  const badge = !engine ? "Checking engine…"
    : engine.state === "ready" ? `miTEA ${env?.miteaVersion} · Py ${env?.version}`
    : engine.state === "installing" ? "Setting up engine…"
    : "Engine not ready";

  return (
    <div className={`app ${logOpen ? "with-log" : ""}`}>
      <aside className="sidebar">
        <div className="brand">miTEA-HiRes</div>
        <button className={`env-badge ${envOk ? "ok" : engine?.state === "installing" || !engine ? "busy-badge" : "bad"}`}
          onClick={() => setShowSettings(true)} title={env?.path ?? ""}>
          {badge}
        </button>

        <h3>Projects</h3>
        <ul className="nav">
          {projects.map((p) => (
            <li key={p.id} className={p.id === current ? "active" : ""} onClick={() => setCurrent(p.id)} title={p.name}>
              <span className="grow ellip">{p.name}</span>
            </li>
          ))}
        </ul>
        <form className="row" onSubmit={(e) => { e.preventDefault(); createProject(); }}>
          <input placeholder="New project…" value={newName} maxLength={100} onChange={(e) => setNewName(e.target.value)} />
          <button disabled={!newName.trim()}>+</button>
        </form>

        <h3>Recipes <button className="link" onClick={importRecipe}>import</button></h3>
        <ul className="nav recipes">
          {recipes.length === 0 && <li className="muted small">Save run settings as a recipe to reuse them.</li>}
          {recipes.map((r) => (
            <li key={r.id} title={r.description || r.name}>
              <span className="grow ellip" onClick={() => project ? setRecipeToApply(r) : toast("Open a project first", "warn")}>{r.name}</span>
              <span className="chip">{r.dataType ?? "any"}</span>
              <button className="icon" title="Export" onClick={() => exportRecipe(r)}>⇪</button>
              <button className="icon" title="Delete" onClick={() => deleteRecipe(r)}>✕</button>
            </li>
          ))}
        </ul>

        <div className="spacer" />
        <button className="ghost" onClick={() => setShowSettings(true)}>Settings</button>
        <button className="ghost" onClick={() => setLogOpen((o) => !o)}>{logOpen ? "Hide" : "Show"} command log</button>
      </aside>

      <main className="main">
        {engine && engine.state !== "ready" && (
          <div className={`engine-banner ${engine.state}`}>
            {engine.state === "installing" ? (
              <><strong className="busy">Preparing the analysis engine</strong>
                <span className="small">First launch only: downloading Python and miTEA-HiRes (a few minutes). You can add data meanwhile.
                  {setupStep && <> Current step: {setupStep}.</>}</span></>
            ) : (
              <><strong>The analysis engine is not ready.</strong>
                <span className="small">{engine.message}</span>
                <div className="row">
                  {engine.state === "failed" && <button className="primary" onClick={() => checkEngine(true)}>Try again</button>}
                  <button onClick={() => setShowSettings(true)}>Settings</button>
                </div></>
            )}
          </div>
        )}
        {project && settings ? (
          <ProjectView key={project.id} project={project} settings={settings} env={env} recipes={recipes}
            onRecipesChanged={refreshRecipes} recipeToApply={recipeToApply} onRecipeApplied={() => setRecipeToApply(null)}
            onProjectChanged={refreshProjects} />
        ) : (
          <div className="empty">
            <h2>Create or pick a project</h2>
            <p>Projects keep each study's inputs, outputs and logs apart in the workspace folder.</p>
            {settings && <p className="muted small">Workspace: {settings.workspaceDir}</p>}
          </div>
        )}
      </main>

      {logOpen && <LogPanel projectId={project?.id ?? null} />}

      {showSettings && settings && (
        <SettingsModal settings={settings} engine={engine} env={env}
          onClose={() => setShowSettings(false)}
          onReinstall={() => checkEngine(true)}
          onEngineChanged={() => { refreshEnv(true); checkEngine(); }}
          onSaved={(s) => { setSettings(s); refreshProjects(); refreshRecipes(); }} />
      )}
      <DialogHost />
      <Toasts />
    </div>
  );
}
