import { useEffect, useRef, useState } from "react";
import { askConfirm } from "./Dialog";
import { api, duration, errMsg, PythonEnv, RunRecord } from "../api";
import { toast } from "./Toast";

interface Props {
  runs: RunRecord[]; progress: Record<string, number>; projectId: string;
  onRerun: (r: RunRecord) => void; env: PythonEnv | null;
}

export default function RunsList({ runs, progress, projectId, onRerun, env }: Props) {
  const [logFor, setLogFor] = useState<RunRecord | null>(null);
  const [stopping, setStopping] = useState<Record<string, boolean>>({});
  const [, tick] = useState(0);
  const latest = useRef(runs);
  latest.current = runs;
  useEffect(() => {
    if (!runs.some((r) => r.status === "running")) return;
    const t = setInterval(() => tick((x) => x + 1), 1000);
    return () => clearInterval(t);
  }, [runs]);

  const join = (dir: string, rel: string) => `${dir}${dir.includes("\\") ? "\\" : "/"}${rel.replace(/\//g, dir.includes("\\") ? "\\" : "/")}`;

  async function cancel(r: RunRecord) {
    if (r.status === "running" && !(await askConfirm(`Stop "${r.datasetName}"? Partial results stay in its output folder.`, { title: "Stop run", okLabel: "Stop", danger: true }))) return;
    // It may have finished while the question was open.
    const now = latest.current.find((x) => x.id === r.id);
    if (now && now.status !== "running" && now.status !== "queued") return;
    setStopping((s) => ({ ...s, [r.id]: true }));
    try { await api.cancelRun(projectId, r.id); }
    catch (e) { toast(errMsg(e), "error"); setStopping((s) => ({ ...s, [r.id]: false })); }
  }

  const tryOpen = (p: Promise<void>) => p.catch((e) => toast(errMsg(e), "error"));

  function copyCli(r: RunRecord) {
    const q = (s: string) => /^[\w\-./=:,@+%]+$/.test(s) ? s : `'${s.replace(/'/g, "'\\''")}'`;
    navigator.clipboard.writeText([env?.path ?? "python", ...r.command].map(q).join(" "));
    toast("Command copied", "ok");
  }

  return (
    <section className="card">
      <h3>Runs</h3>
      {runs.length === 0 && <p className="muted">No runs yet.</p>}
      <table className="runs">
        <tbody>
          {runs.map((r) => {
            const pct = r.status === "running" ? progress[r.id] ?? null : null;
            const report = r.outputs.find((o) => o.endsWith(".html"));
            return (
              <tr key={r.id} className={r.status}>
                <td><span className={`pill ${r.status}`}>{r.status}</span></td>
                <td>
                  <strong>{r.datasetName}</strong> <span className="muted small">{r.inputName} · {r.dataType}</span>
                  {r.recipeName && <span className="chip">{r.recipeName}</span>}
                  {r.status === "running" && (
                    <div className="progress"><div style={{ width: `${pct ?? 2}%` }} /><span>{pct !== null ? `${pct.toFixed(0)}% of cells/spots scored` : "loading / preprocessing…"}</span></div>
                  )}
                  {r.errorHint && <div className="err small">{r.errorHint}</div>}
                  {r.status === "interrupted" && <div className="warn small">The app was closed while this run was active; it did not finish.</div>}
                </td>
                <td className="muted small nowrap">{new Date(r.created).toLocaleString()}<br />{duration(r.started, r.ended)}</td>
                <td className="nowrap actions">
                  {(r.status === "running" || r.status === "queued") && (
                    <button disabled={stopping[r.id]} onClick={() => cancel(r)}>{stopping[r.id] ? "Stopping…" : "Stop"}</button>
                  )}
                  {report && <button className="primary" onClick={() => tryOpen(api.openPath(join(r.resultsDir, report)))}>Report</button>}
                  {r.outputs.length > 0 && <button onClick={() => tryOpen(api.revealPath(r.resultsDir))}>Results</button>}
                  <button onClick={() => setLogFor(r)}>Log</button>
                  <button onClick={() => onRerun(r)} title="Load these settings into the form">Reuse</button>
                  <button className="icon" title="Copy equivalent command line" onClick={() => copyCli(r)}>⧉</button>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {logFor && <LogModal run={logFor} onClose={() => setLogFor(null)} />}
    </section>
  );
}

function LogModal({ run, onClose }: { run: RunRecord; onClose: () => void }) {
  const [text, setText] = useState("");
  useEffect(() => {
    let alive = true;
    const load = () => api.readTextTail(run.logFile).then((t) => alive && setText(t))
      .catch(() => alive && setText(run.status === "queued" ? "(no log yet: the run has not started)" : "(log file not found: it may have been moved or deleted)"));
    load();
    const t = setInterval(load, 2000);
    return () => { alive = false; clearInterval(t); };
  }, [run.logFile]);
  return (
    <div className="modal-bg">
      <div className="modal wide" onClick={(e) => e.stopPropagation()}>
        <div className="row"><h3 className="grow">{run.datasetName} — log</h3>
          <button onClick={() => api.openPath(run.logFile).catch((e) => toast(errMsg(e), "error"))}>Open file</button>
          <button onClick={onClose}>Close</button></div>
        <pre className="logview">{text}</pre>
      </div>
    </div>
  );
}
