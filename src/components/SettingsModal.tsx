import { useEffect, useState } from "react";
import { askConfirm } from "./Dialog";
import { open } from "@tauri-apps/plugin-dialog";
import { api, EnvStatus, errMsg, PythonEnv, Settings } from "../api";
import { toast } from "./Toast";

interface Props {
  settings: Settings; engine: EnvStatus | null; env: PythonEnv | null;
  onClose: () => void; onSaved: (s: Settings) => void;
  onReinstall: () => void; onEngineChanged: () => void;
}

export default function SettingsModal({ settings, engine, env, onClose, onSaved, onReinstall, onEngineChanged }: Props) {
  const [s, setS] = useState<Settings>(settings);
  const [advanced, setAdvanced] = useState(false);
  const [found, setFound] = useState<PythonEnv[] | null>(null);
  const [pyText, setPyText] = useState("");
  const [pyMsg, setPyMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const installing = engine?.state === "installing";

  useEffect(() => { if (advanced && found === null) detect(); }, [advanced, found]);

  async function detect() {
    setFound(null);
    try { setFound(await api.detectPythons()); } catch (e) { toast(errMsg(e), "error"); setFound([]); }
  }

  async function pickWorkspace() {
    const d = await open({ directory: true });
    if (d) setS({ ...s, workspaceDir: d as string });
  }

  async function saveAndClose() {
    try { onSaved(await api.setSettings(s)); onClose(); } catch (e) { toast(errMsg(e), "error"); }
  }

  /** Switch to an existing interpreter (must already run miTEA-HiRes), or back to the app's own. */
  async function usePython(path: string | null) {
    setBusy(true); setPyMsg(null);
    try {
      const e = await api.usePython(path);
      setPyMsg({ ok: true, text: `Now using ${e.path}` });
      onEngineChanged();
    } catch (e) { setPyMsg({ ok: false, text: errMsg(e) }); }
    finally { setBusy(false); }
  }

  /** pip-install / repair miTEA-HiRes into an existing interpreter; it is selected when done. */
  async function installInto(path: string) {
    setBusy(true); setPyMsg(null);
    try {
      const probed = await api.probePython(path);
      if (probed.error) throw new Error(`This does not run as Python: ${probed.error}`);
      if (!probed.versionOk && !(await askConfirm(`Python ${probed.version} is outside 3.8–3.10; installing miTEA-HiRes will probably fail.`, { okLabel: "Install anyway" }))) return;
      await api.setupEnv(probed.path, true);
      setPyMsg({ ok: true, text: "Installing… progress is in the command log. It is selected automatically when done." });
      onEngineChanged();
    } catch (e) { setPyMsg({ ok: false, text: errMsg(e) }); }
    finally { setBusy(false); }
  }

  const custom = env && !env.managed;

  return (
    <div className="modal-bg">
      <div className="modal">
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
          {engine?.state === "ready" && env ? (
            <p className="ok-box">✓ Ready — miTEA-HiRes {env.miteaVersion} on Python {env.version} · {env.cpuCount} CPUs
              <span className="muted small"> ({env.managed ? "installed by the app" : `your Python: ${env.path}`})</span></p>
          ) : installing ? (
            <p className="busy">Installing automatically… each step is shown in the command log.</p>
          ) : (
            <p className="err small">{engine?.message ?? "Checking…"}</p>
          )}
          <p className="muted small">The app installs its own Python and miTEA-HiRes in its data folder; nothing else on the computer is changed.</p>
          <div className="row">
            <button onClick={onReinstall} disabled={installing || busy}
              title="Downloads and installs the engine again (only needed if something broke)">
              {engine?.state === "ready" ? "Reinstall engine" : "Install engine now"}
            </button>
            {custom && <button onClick={() => usePython(null)} disabled={installing || busy}>Use the app's own Python</button>}
          </div>

          <button className="link" onClick={() => setAdvanced((a) => !a)}>{advanced ? "▾" : "▸"} Advanced: use your own Python instead</button>
          {advanced && (
            <div className="advanced">
              <p className="muted small">Must be Python 3.8–3.10 (miTEA-HiRes pins numpy 1.23.0). Changes here apply immediately.
                {" "}<button className="link" onClick={detect}>re-scan</button></p>
              {found === null ? <p className="muted">Scanning for Python installations…</p> : (
                <table className="pytable">
                  <thead><tr><th>Interpreter</th><th>Python</th><th>miTEA-HiRes</th><th /></tr></thead>
                  <tbody>
                    {found.length === 0 && <tr><td colSpan={4} className="muted">No Python found.</td></tr>}
                    {found.map((p) => {
                      const ready = !!p.miteaVersion && p.xlmhgCompiled;
                      return (
                        <tr key={p.path} className={p.path === env?.path ? "sel" : ""}>
                          <td className="mono small">{p.path}{p.managed && <span className="chip">app</span>}</td>
                          <td className={p.versionOk ? "" : "warn"}>{p.version}</td>
                          <td>{p.miteaVersion ?? <span className="muted">—</span>}{p.miteaVersion && !p.xlmhgCompiled && <span className="chip error">needs repair</span>}</td>
                          <td className="nowrap">
                            {p.path === env?.path ? <span className="muted small">in use</span>
                              : ready ? <button disabled={busy || installing} onClick={() => usePython(p.path)}>Use</button>
                              : p.versionOk ? <button disabled={busy || installing} onClick={() => installInto(p.path)}>Install into it</button>
                              : <span className="muted small">unsupported</span>}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              )}
              <div className="row">
                <input className="grow mono small" value={pyText} placeholder="Path to a python executable or venv folder"
                  onChange={(e) => { setPyText(e.target.value); setPyMsg(null); }} />
                <button onClick={async () => { const f = await open({ multiple: false }); if (f) setPyText(f as string); }}>Browse…</button>
                <button disabled={!pyText.trim() || busy || installing} onClick={() => usePython(pyText.trim())}>Use</button>
                <button disabled={!pyText.trim() || busy || installing} onClick={() => installInto(pyText.trim())}>Install into it</button>
              </div>
              {pyMsg && <p className={`small ${pyMsg.ok ? "" : "err"}`}>{pyMsg.text}</p>}
            </div>
          )}
        </section>

        <div className="row end">
          <button className="ghost" onClick={onClose}>Cancel</button>
          <button className="primary" onClick={saveAndClose} disabled={!s.workspaceDir.trim()}>Save</button>
        </div>
      </div>
    </div>
  );
}
