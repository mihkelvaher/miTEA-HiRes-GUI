import { useEffect, useState } from "react";
import { InputSet, Issue, PythonEnv, RunParams } from "../api";

interface Props {
  params: RunParams; onChange: (p: RunParams) => void; inputs: InputSet[];
  issues: Record<string, Issue[]>; env: PythonEnv | null;
  /** Called with a field name and a message while its text is not a usable number (null once fixed). */
  onInvalid: (field: string, message: string | null) => void;
}

const U32_MAX = 4294967295;

/** Parse a number field. Returns the value, or a message saying what is wrong with the text. */
function parseNum(text: string, o: { integer?: boolean; min?: number; optional?: boolean }): { value: number | null } | { error: string } {
  const t = text.trim();
  if (t === "") return o.optional ? { value: null } : { error: "Enter a number." };
  const n = Number(t);
  if (!Number.isFinite(n)) return { error: `“${t}” is not a number.` };
  if (o.integer && !Number.isInteger(n)) return { error: "Enter a whole number." };
  if (o.min !== undefined && n < o.min) return { error: `Must be at least ${o.min}.` };
  if (o.integer && n > U32_MAX) return { error: "That number is too large." };
  return { value: n };
}

/** Text input for a number. Keeps what the user typed, shows why it is invalid, and only
 *  passes valid values on, so an empty or garbled field never turns into NaN / null / 0. */
function NumField(props: {
  name: string; value: number | null; onChange: (v: number | null) => void; onInvalid: Props["onInvalid"];
  integer?: boolean; min?: number; optional?: boolean; placeholder?: string; disabled?: boolean;
}) {
  const { name, value, onChange, onInvalid } = props;
  const [text, setText] = useState(value === null ? "" : String(value));
  const [error, setError] = useState<string | null>(null);
  // Follow outside changes (recipe applied, reset), unless they are just our own value echoed back.
  useEffect(() => {
    const r = parseNum(text, props);
    if (!("value" in r) || r.value !== value) { setText(value === null ? "" : String(value)); setError(null); }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value]);
  useEffect(() => { onInvalid(name, error); }, [name, error, onInvalid]);
  useEffect(() => () => onInvalid(name, null), [name, onInvalid]);
  return (
    <>
      <input type="text" inputMode={props.integer ? "numeric" : "decimal"} value={text} placeholder={props.placeholder}
        disabled={props.disabled} className={error ? "invalid" : undefined}
        onChange={(e) => {
          setText(e.target.value);
          const r = parseNum(e.target.value, props);
          if ("error" in r) setError(r.error);
          else { setError(null); if (r.value !== value) onChange(r.value); }
        }} />
      {error && <ul className="issues"><li className="error">{error}</li></ul>}
    </>
  );
}

export default function RunForm({ params, onChange, inputs, issues, env, onInvalid }: Props) {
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
          <NumField name="cpus" integer min={1} optional value={params.cpus} onInvalid={onInvalid}
            placeholder={`all${env?.cpuCount ? ` (${env.cpuCount})` : ""}`} onChange={(v) => set("cpus", v)} />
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
              <NumField name="sampleSize" integer min={1} disabled={!params.preprocess} value={params.sampleSize}
                onInvalid={onInvalid} onChange={(v) => set("sampleSize", v ?? 0)} />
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
              <NumField name="thresh" value={params.thresh} onInvalid={onInvalid} placeholder="0.00001"
                onChange={(v) => set("thresh", v ?? 0)} />
              <Iss f="thresh" />
            </label>
            <label>Drop spots with fewer reads than
              <NumField name="filterSpots" integer min={0} optional placeholder="no filtering" value={params.filterSpots}
                onInvalid={onInvalid} onChange={(v) => set("filterSpots", v)} />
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
