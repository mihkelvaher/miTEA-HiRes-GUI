import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, CommandEntry, duration, errMsg } from "../api";
import { toast } from "./Toast";

const MAX_SHOWN = 300;
const ICON: Record<string, string> = { running: "◌", succeeded: "✓", failed: "✕", cancelled: "■", done: "✓" };

/** Side panel: every command the app ran (env checks, installs, copies, runs), persisted per project. */
export default function LogPanel({ projectId }: { projectId: string | null }) {
  const [entries, setEntries] = useState<CommandEntry[]>([]);
  const [live, setLive] = useState<Record<string, string[]>>({});
  const [open, setOpen] = useState<string | null>(null);
  const [fileText, setFileText] = useState<string>("");
  const [filter, setFilter] = useState<string>("all");
  const bottom = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let alive = true;
    // Ignore a slow answer for the previously shown project.
    api.listCommands(projectId).then((xs) => alive && setEntries(xs)).catch(() => {});
    const u1 = listen<CommandEntry>("command-log", ({ payload }) => {
      if (payload.projectId && payload.projectId !== projectId) return;
      setEntries((xs) => {
        const i = xs.findIndex((x) => x.id === payload.id);
        if (i < 0) return [...xs, payload];
        const c = xs.slice(); c[i] = payload; return c;
      });
    });
    const u2 = listen<{ jobId: string; line: string }>("job-output", ({ payload }) => {
      setLive((l) => {
        const lines = [...(l[payload.jobId] ?? []), payload.line];
        return { ...l, [payload.jobId]: lines.slice(-300) };
      });
    });
    return () => { alive = false; u1.then((f) => f()); u2.then((f) => f()); };
  }, [projectId]);

  useEffect(() => { bottom.current?.scrollIntoView({ block: "end" }); }, [entries.length]);

  const matching = entries.filter((e) => filter === "all" || e.kind === filter);
  // Rendering thousands of entries makes the whole window sluggish; the files keep everything.
  const shown = matching.slice(-MAX_SHOWN);

  async function toggle(e: CommandEntry) {
    if (open === e.id) { setOpen(null); return; }
    setOpen(e.id);
    setFileText("");
    if (e.logFile && e.status !== "running") {
      try { setFileText(await api.readTextTail(e.logFile, 64 * 1024)); } catch { setFileText("(log file not found)"); }
    }
  }

  function liveLines(e: CommandEntry) {
    // Setup steps share one job id: "<group>-<step>"
    const key = Object.keys(live).find((k) => e.id === k || e.id.startsWith(k + "-"));
    return key ? live[key] : [];
  }

  return (
    <aside className="logpanel">
      <div className="logpanel-head">
        <strong>Command log</strong>
        <select value={filter} onChange={(e) => setFilter(e.target.value)}>
          <option value="all">All</option>
          <option value="run">Runs</option>
          <option value="setup">Setup</option>
          <option value="fs">Files</option>
        </select>
      </div>
      <div className="logpanel-body">
        {shown.length === 0 && <p className="muted small">{entries.length ? "No commands of this kind yet." : "Commands the app runs show up here and are saved with the project."}</p>}
        {matching.length > shown.length && <p className="muted small">Showing the last {MAX_SHOWN} of {matching.length} commands.</p>}
        {shown.map((e) => (
          <div key={e.id} className={`cmd ${e.status}`}>
            <div className="cmd-head" onClick={() => toggle(e)}>
              <span className={`st ${e.status}`}>{ICON[e.status] ?? "•"}</span>
              <span className="grow">{e.label}</span>
              <span className="muted small">{new Date(e.started).toLocaleTimeString()} · {duration(e.started, e.ended)}</span>
            </div>
            <div className="cmd-line">
              <code>{e.command}</code>
              <button className="icon" title="Copy command" onClick={() => { navigator.clipboard.writeText(e.command); toast("Copied", "ok"); }}>⧉</button>
            </div>
            {e.exitCode !== null && e.exitCode !== 0 && <div className="small err">exit code {e.exitCode}</div>}
            {open === e.id && (
              <pre className="cmd-out">
                {e.status === "running" ? liveLines(e).join("\n") || "waiting for output…" : fileText || liveLines(e).join("\n") || "(no output)"}
              </pre>
            )}
            {open === e.id && e.logFile && (
              <button className="link small" onClick={() => api.openPath(e.logFile!).catch((err) => toast(errMsg(err), "error"))}>Open full log</button>
            )}
          </div>
        ))}
        <div ref={bottom} />
      </div>
    </aside>
  );
}
