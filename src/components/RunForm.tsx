import { useEffect, useState } from "react";
import { InputSet, Issue, PythonEnv, RunParams } from "../api";

interface Props {
  params: RunParams; onChange: (p: RunParams) => void; inputs: InputSet[];
  issues: Record<string, Issue[]>; env: PythonEnv | null;
}

export default function RunForm({ params, onChange, inputs, issues, env }: Props) {
  const set = <K extends keyof RunParams>(k: K, v: RunParams[K]) => onChange({ ...params, [k]: v });
  const types = new Set(inputs.map((i) => i.summary.dataType));
  const showSingle = inputs.length === 0 || types.has("scRNAseq");
  const showSpatial = inputs.length === 0 || types.has("spatial");
  const comparative = params.populations.length > 0;

  const [mirText, setMirText] = useState(params.mirList.join("\n"));
  useEffect(() => { setMirText(params.mirList.join("\n")); }, [params.mirList]);

  // Gather issues for a field across inputs, prefixing with the input name when several are selected.
  const fieldIssues = (field: string) => {
    const out: Issue[] = [];
    const seen = new Set<string>();
    for (const [iid, list] of Object.entries(issues)) {
      const name = inputs.find((i) => i.id === iid)?.name;
      for (const i of list.filter((x) => x.field === field)) {
        const msg = inputs.length > 1 && name ? `${name}: ${i.message}` : i.message;
        if (!seen.has(msg)) { seen.add(msg); out.push({ ...i, message: msg }); }
      }
    }
    return out;
  };
  const Iss = ({ f }: { f: string }) => {
    const l = fieldIssues(f);
    return l.length ? <ul className="issues">{l.map((i, k) => <li key={k} className={i.level}>{i.message}</li>)}</ul> : null;
  };

  return (
    <div className="form">
      <Iss f="env" />
      <Iss f="input" />
      <Iss f="datasetName" />

      <div className="grid">
        <label>Species
          <select value={params.species} onChange={(e) => set("species", e.target.value)}>
            <option value="homo_sapiens">Human (homo_sapiens)</option>
            <option value="mus_musculus">Mouse (mus_musculus)</option>
          </select>
          <Iss f="species" />
        </label>

        <label>Activity maps to draw
          <select value={params.mirFigures} onChange={(e) => set("mirFigures", e.target.value)}>
            <option value="top_10">Top 10 microRNAs</option>
            <option value="top_100">Top 100</option>
            <option value="bottom_10">Bottom 10</option>
            <option value="all">All (slow)</option>
          </select>
          <Iss f="mirFigures" />
        </label>

        <label>CPUs
          <input type="number" min={1} max={env?.cpuCount ?? undefined} placeholder={`all${env?.cpuCount ? ` (${env.cpuCount})` : ""}`}
            value={params.cpus ?? ""} onChange={(e) => set("cpus", e.target.value === "" ? null : Math.max(0, parseInt(e.target.value) || 0))} />
          <Iss f="cpus" />
        </label>
      </div>

      <label>microRNAs to compute <span className="muted small">(empty = all; comma, space or newline separated)</span>
        <textarea rows={2} value={mirText} placeholder="hsa-miR-300, hsa-miR-6502-5p"
          onChange={(e) => setMirText(e.target.value)}
          onBlur={() => set("mirList", mirText.split(/[\s,;]+/).map((s) => s.trim()).filter(Boolean))} />
        <Iss f="mirList" />
      </label>

      {showSingle && (
        <fieldset>
          <legend>Single-cell</legend>
          <div className="row">
            <label className="check"><input type="radio" checked={!comparative} onChange={() => set("populations", [])} /> Total activity</label>
            <label className="check"><input type="radio" checked={comparative} onChange={() => set("populations", ["", ""])} /> Comparative (two populations)</label>
          </div>
          {comparative && (
            <div className="grid">
              <label>Population A (substring of cell ids)
                <input value={params.populations[0] ?? ""} placeholder="DISEASE"
                  onChange={(e) => set("populations", [e.target.value, params.populations[1] ?? ""])} />
              </label>
              <label>Population B
                <input value={params.populations[1] ?? ""} placeholder="CONTROL"
                  onChange={(e) => set("populations", [params.populations[0] ?? "", e.target.value])} />
              </label>
            </div>
          )}
          <Iss f="populations" />
          <div className="grid">
            <label className="check">
              <input type="checkbox" checked={params.preprocess} onChange={(e) => set("preprocess", e.target.checked)} />
              Preprocess (unzip, merge all files, sample cells)
            </label>
            <label>Cells to sample
              <input type="number" min={1} disabled={!params.preprocess} value={params.sampleSize}
                onChange={(e) => set("sampleSize", Math.max(0, parseInt(e.target.value) || 0))} />
            </label>
          </div>
          <Iss f="preprocess" />
          <Iss f="sampleSize" />
        </fieldset>
      )}

      {showSpatial && (
        <fieldset>
          <legend>Spatial</legend>
          <div className="grid">
            <label>Activity p-value threshold
              <input type="number" step="any" min={0} max={1} value={params.thresh}
                onChange={(e) => set("thresh", parseFloat(e.target.value))} />
              <Iss f="thresh" />
            </label>
            <label>Drop spots with fewer reads than
              <input type="number" min={0} placeholder="no filtering" value={params.filterSpots ?? ""}
                onChange={(e) => set("filterSpots", e.target.value === "" ? null : Math.max(0, parseInt(e.target.value) || 0))} />
              <Iss f="filterSpots" />
            </label>
          </div>
        </fieldset>
      )}

      <label className="check">
        <input type="checkbox" checked={params.debug} onChange={(e) => set("debug", e.target.checked)} /> Verbose debug logging
      </label>
    </div>
  );
}
