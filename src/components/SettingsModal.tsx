import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errMsg, PythonEnv, Settings } from "../api";
import { toast } from "./Toast";

interface Props { settings: Settings; env: PythonEnv | null; onClose: () => void; onSaved: (s: Settings) => void }

export default function SettingsModal({ settings, env, onClose, onSaved }: Props) {
  const [s, setS] = useState<Settings>(settings);
  const [found, setFound] = useState<PythonEnv[] | null>(null);
  const [probe, setProbe] = useState<PythonEnv | null>(env);
  const [busy, setBusy] = useState<string | null>(null);
  const [info, setInfo] = useState<{ managedPython: string; os: string } | null>(null);
  const [uv, setUv] = useState(true);
  const [advanced, setAdvanced] = useState(false);
  const [pyText, setPyText] = useState(settings.pythonPath ?? "");
  const [pyError, setPyError] = useState<string | null>(null);

  useEffect(() => {
    api.pathInfo().then(setInfo);
    api.hasUv().then(setUv);
    // Setup keeps running when this window is closed; show it again when reopened.
    api.setupStatus().then((id) => id && setBusy("Setup is still running…"));
    detect();
    const un = listen<{ ok: boolean; python: string }>("setup-finished", async ({ payload }) => {
      setBusy(null);
      if (payload.ok) {
        toast("miTEA-HiRes installed", "ok");
        // The backend already selected the new interpreter; keep the other unsaved edits in this form.
        setS((cur) => ({ ...cur, pythonPath: payload.python }));
        setPyText(payload.python);
        detect();
      } else toast("Setup failed – see the command log for details", "error");
    });
    return () => { un.then((f) => f()); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function detect() {
    setFound(null);
    try { setFound(await api.detectPythons()); } catch (e) { toast(errMsg(e), "error"); setFound([]); }
  }

  async function pickWorkspace() {
    const d = await open({ directory: true });
    if (d) setS({ ...s, workspaceDir: d as string });
  }
  async function pickPython() {
    const f = await open({ multiple: false });
    if (f) choose(f as string);
  }
  /** Select an interpreter. Ones not in the scan (browsed or typed) are probed so a
   *  non-Python file, a folder or a broken venv is reported here, not at run time. */
  /** Returns the interpreter to use (null = none), or undefined if it is unusable. */
  async function choose(path: string): Promise<string | null | undefined> {
    path = path.trim();
    setPyText(path);
    setPyError(null);
    if (!path) { setS((cur) => ({ ...cur, pythonPath: null })); setProbe(null); return null; }
    const known = found?.find((x) => x.path === path);
    if (known) { setS((cur) => ({ ...cur, pythonPath: path })); setProbe(known); return path; }
    try {
      const env = await api.probePython(path);
      setS((cur) => ({ ...cur, pythonPath: env.path }));
      setPyText(env.path);
      setProbe(env);
      if (env.error) { setPyError(`This does not run as Python: ${env.error}`); return undefined; }
      return env.path;
    } catch (e) { setPyError(errMsg(e)); setProbe(null); return undefined; }
  }

  async function saveAndClose() {
    let next = s;
    // A path typed but not yet confirmed (Save clicked straight from the field) is checked first.
    if (pyText.trim() !== (s.pythonPath ?? "")) {
      const py = await choose(pyText);
      if (py === undefined) return;
      next = { ...s, pythonPath: py };
    } else if (pyError) { toast(pyError, "error"); return; }
    try { onSaved(await api.setSettings(next)); onClose(); } catch (e) { toast(errMsg(e), "error"); }
  }

  async function autoSetup() {
    if (busy) return;
    setBusy("Setting up: downloading Python 3.10 and installing miTEA-HiRes. This takes a few minutes the first time…");
    try { await api.autoSetup(); } catch (e) { setBusy(null); toast(errMsg(e), "error"); }
  }

  async function setup(upgradeOnly: boolean) {
    const base = s.pythonPath;
    if (busy) return;
    if (!base) { toast("Pick a base Python 3.8–3.10 first", "warn"); return; }
    if (pyError) { toast(pyError, "error"); return; }
    const sel = selected;
    if (!upgradeOnly && sel && !sel.versionOk) {
      if (!confirm(`Python ${sel.version} is outside 3.8–3.10; miTEA-HiRes' pinned numpy/pandas will likely fail to install. Continue?`)) return;
    }
    setBusy(upgradeOnly ? "Updating miTEA-HiRes…" : "Creating environment and installing miTEA-HiRes (several minutes)…");
    try { await api.setupEnv(base, upgradeOnly); } catch (e) { setBusy(null); toast(errMsg(e), "error"); }
  }

  const selected = found?.find((x) => x.path === s.pythonPath) ?? (probe?.path === s.pythonPath ? probe : null);

  return (
    <div className="modal-bg" onClick={onClose}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <h2>Settings</h2>

        <section>
          <h4>Workspace folder</h4>
          <p className="muted small">Projects, recipes and logs are stored here. Pick a disk with room for copies of your data and results.</p>
          <div className="row">
            <input className="grow" value={s.workspaceDir} onChange={(e) => setS({ ...s, workspaceDir: e.target.value })} />
            <button onClick={pickWorkspace}>Choose…</button>
          </div>
          <label className="check">
            <input type="checkbox" checked={s.copyInputs} onChange={(e) => setS({ ...s, copyInputs: e.target.checked })} />
            Copy dropped data into the project (recommended — miTEA-HiRes writes unzipped files and caches into the data folder)
          </label>
        </section>

        <section>
          <h4>Analysis engine</h4>
          {selected && selected.miteaVersion && selected.xlmhgCompiled && !selected.error ? (
            <p className="ok-box">✓ Ready — miTEA-HiRes {selected.miteaVersion} on Python {selected.version} · {selected.cpuCount} CPUs
              {selected.managed && <span className="muted small"> (private app environment)</span>}</p>
          ) : (
            <p className="small">The app installs everything it needs (Python and miTEA-HiRes) in its own folder.
              Nothing else on your computer is changed. An internet connection is needed once.</p>
          )}
          <div className="row">
            <button className="primary big" onClick={autoSetup} disabled={!!busy || !uv}>
              {selected?.managed && selected.miteaVersion ? "Reinstall automatically" : "Set up automatically"}
            </button>
            {!uv && <span className="warn small">This build is missing its installer tool; use Advanced below.</span>}
          </div>
          {busy && <p className="busy">{busy} Each step is shown in the command log.</p>}
          {selected && selected.miteaVersion && !selected.xlmhgCompiled && (
            <p className="err small">This environment is missing xlmhg's compiled extension and runs will crash. Use “Set up automatically”.</p>
          )}

          <button className="link" onClick={() => setAdvanced((a) => !a)}>{advanced ? "▾" : "▸"} Advanced: use an existing Python</button>
          {advanced && (<div className="advanced">
          <p className="muted small">miTEA-HiRes needs Python 3.8–3.10 (it pins numpy 1.23.0). <button className="link" onClick={detect}>re-scan</button>
            {info ? <> App environment: <code>{info.managedPython}</code></> : null}</p>
          {found === null ? <p className="muted">Scanning for Python installations…</p> : (
            <table className="pytable">
              <thead><tr><th /><th>Interpreter</th><th>Python</th><th>miTEA-HiRes</th></tr></thead>
              <tbody>
                {found.length === 0 && <tr><td colSpan={4} className="muted">No Python found.</td></tr>}
                {found.map((p) => (
                  <tr key={p.path} className={p.path === s.pythonPath ? "sel" : ""} onClick={() => { if (!busy) choose(p.path); }}>
                    <td><input type="radio" readOnly checked={p.path === s.pythonPath} /></td>
                    <td className="mono small">{p.path}{p.managed && <span className="chip">app-managed</span>}</td>
                    <td className={p.versionOk ? "" : "warn"}>{p.version}</td>
                    <td>{p.miteaVersion ?? <span className="muted">—</span>}{p.miteaVersion && !p.xlmhgCompiled && <span className="chip error" title="xlmhg C extension missing">needs repair</span>}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          <div className="row">
            <input className="grow mono small" value={pyText} placeholder="Path to a python executable (or a venv folder)"
              onChange={(e) => { setPyText(e.target.value); setPyError(null); }}
              onBlur={() => { if (pyText.trim() !== (s.pythonPath ?? "")) choose(pyText); }}
              onKeyDown={(e) => { if (e.key === "Enter") choose(pyText); }} />
          </div>
          {pyError && <p className="err small">{pyError}</p>}
          <div className="row">
            <button onClick={pickPython}>Browse for interpreter…</button>
            <button onClick={() => setup(false)} disabled={!!busy || !s.pythonPath || !!selected?.managed}
              title="Creates the private venv from the selected interpreter and pip-installs mitea-hires">
              Create app environment from selected
            </button>
            <button onClick={() => setup(true)} disabled={!!busy || !s.pythonPath}>Install / update miTEA-HiRes in selected</button>
          </div>
          {selected && (
            <p className="small">
              Selected: Python {selected.version} · numpy {selected.numpy ?? "—"} · pandas {selected.pandas ?? "—"} ·
              {" "}miTEA-HiRes {selected.miteaVersion ?? <b className="err">not installed</b>}
              {!selected.versionOk && <><br /><span className="warn">This Python version is outside 3.8–3.10.</span></>}
            </p>
          )}
          </div>)}
        </section>

        <div className="row end">
          <button className="ghost" onClick={onClose}>Cancel</button>
          <button className="primary" onClick={saveAndClose} disabled={!s.workspaceDir.trim()}>Save</button>
        </div>
      </div>
    </div>
  );
}
