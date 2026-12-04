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

  useEffect(() => {
    api.pathInfo().then(setInfo);
    detect();
    const un = listen<{ ok: boolean; python: string }>("setup-finished", async ({ payload }) => {
      setBusy(null);
      if (payload.ok) {
        toast("miTEA-HiRes installed", "ok");
        const next = { ...s, pythonPath: payload.python };
        setS(next);
        try { onSaved(await api.setSettings(next)); } catch (e) { toast(errMsg(e), "error"); }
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
  function choose(path: string) {
    setS({ ...s, pythonPath: path });
    setProbe(found?.find((x) => x.path === path) ?? null);
  }

  async function saveAndClose() {
    try { onSaved(await api.setSettings(s)); onClose(); } catch (e) { toast(errMsg(e), "error"); }
  }

  async function setup(upgradeOnly: boolean) {
    const base = s.pythonPath;
    if (!base) { toast("Pick a base Python 3.8–3.11 first", "warn"); return; }
    const sel = found?.find((x) => x.path === base);
    if (!upgradeOnly && sel && !sel.versionOk) {
      if (!confirm(`Python ${sel.version} is outside 3.8–3.11; miTEA-HiRes' pinned numpy/pandas will likely fail to install. Continue?`)) return;
    }
    setBusy(upgradeOnly ? "Updating miTEA-HiRes…" : "Creating environment and installing miTEA-HiRes (several minutes)…");
    try { await api.setupEnv(base, upgradeOnly); } catch (e) { setBusy(null); toast(errMsg(e), "error"); }
  }

  const selected = found?.find((x) => x.path === s.pythonPath) ?? (probe?.path === s.pythonPath ? probe : null);
  const baseCandidates = (found ?? []).filter((p) => !p.managed);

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
          <h4>Python environment <button className="link" onClick={detect}>re-scan</button></h4>
          <p className="muted small">miTEA-HiRes needs Python 3.8–3.11. The app can create its own environment
            {info ? <> at <code>{info.managedPython}</code></> : null} so nothing else on your system is touched.</p>
          {found === null ? <p className="muted">Scanning for Python installations…</p> : (
            <table className="pytable">
              <thead><tr><th /><th>Interpreter</th><th>Python</th><th>miTEA-HiRes</th></tr></thead>
              <tbody>
                {found.length === 0 && <tr><td colSpan={4} className="muted">No Python found. Install Python 3.11 from python.org or Miniforge, then re-scan.</td></tr>}
                {found.map((p) => (
                  <tr key={p.path} className={p.path === s.pythonPath ? "sel" : ""} onClick={() => choose(p.path)}>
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
            <button onClick={pickPython}>Browse for interpreter…</button>
            <button onClick={() => setup(false)} disabled={!!busy || !s.pythonPath || !!selected?.managed}
              title="Creates a private venv from the selected interpreter and pip-installs mitea-hires">
              Create app environment from selected
            </button>
            <button onClick={() => setup(true)} disabled={!!busy || !s.pythonPath}>Install / update miTEA-HiRes in selected</button>
          </div>
          {busy && <p className="busy">{busy} Progress is in the command log.</p>}
          {selected && (
            <p className="small">
              Selected: Python {selected.version} · numpy {selected.numpy ?? "—"} · pandas {selected.pandas ?? "—"} ·
              {" "}{selected.cpuCount} CPUs · miTEA-HiRes {selected.miteaVersion ?? <b className="err">not installed</b>}
              {!selected.versionOk && <><br /><span className="warn">This Python version is outside 3.8–3.11.</span></>}
              {selected.miteaVersion && !selected.xlmhgCompiled && <><br /><span className="err">xlmhg C extension missing — runs will crash. Click “Install / update miTEA-HiRes” to rebuild it (needs Xcode Command Line Tools on macOS / MSVC Build Tools on Windows).</span></>}
            </p>
          )}
          {baseCandidates.length > 0 && !found?.some((p) => p.miteaVersion) && (
            <p className="small muted">Tip: select a Python 3.8–3.11 above, then “Create app environment”.</p>
          )}
        </section>

        <div className="row end">
          <button className="ghost" onClick={onClose}>Cancel</button>
          <button className="primary" onClick={saveAndClose}>Save</button>
        </div>
      </div>
    </div>
  );
}
