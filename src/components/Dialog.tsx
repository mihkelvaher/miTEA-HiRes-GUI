import { useEffect, useRef, useState } from "react";

// In-app replacements for window.confirm / window.prompt, which the macOS webview
// used by Tauri does not show (prompt returns null, so actions silently did nothing).

interface Field { label: string; value?: string; placeholder?: string; required?: boolean; maxLength?: number }
interface Req {
  id: number; title: string; message?: string; fields: Field[];
  okLabel: string; danger?: boolean; error?: string; resolve: (v: string[] | null) => void;
}
let push: ((r: Req) => void) | null = null;
let n = 0;

function request(r: Omit<Req, "id" | "resolve">): Promise<string[] | null> {
  return new Promise((resolve) => {
    if (!push) { resolve(null); return; }
    push({ ...r, id: ++n, resolve });
  });
}

/** Yes/no question. Resolves true only on the OK button. */
export async function askConfirm(message: string, opts: { title?: string; okLabel?: string; danger?: boolean } = {}) {
  const r = await request({ title: opts.title ?? "Please confirm", message, fields: [], okLabel: opts.okLabel ?? "OK", danger: opts.danger });
  return r !== null;
}

/** One or more text fields. Resolves the trimmed values, or null when cancelled. */
export function askFields(title: string, fields: Field[], opts: { okLabel?: string; message?: string; error?: string } = {}) {
  return request({ title, fields, okLabel: opts.okLabel ?? "OK", message: opts.message, error: opts.error });
}

/** One required text field. With `apply`, the value is handed to it and the question is asked
 *  again (typed text kept, error shown) while it throws. Resolves the accepted value or null. */
export async function askText(title: string, value = "", opts: {
  label?: string; okLabel?: string; maxLength?: number; apply?: (v: string) => Promise<unknown>;
} = {}) {
  let error: string | undefined;
  for (;;) {
    const r = await askFields(title, [{ label: opts.label ?? "", value, required: true, maxLength: opts.maxLength }], { okLabel: opts.okLabel, error });
    if (!r) return null;
    value = r[0];
    if (!opts.apply) return value;
    try { await opts.apply(value); return value; }
    catch (e) { error = typeof e === "string" ? e : e instanceof Error ? e.message : String(e); }
  }
}

export function DialogHost() {
  const [queue, setQueue] = useState<Req[]>([]);
  const [values, setValues] = useState<string[]>([]);
  const first = useRef<HTMLInputElement | null>(null);
  const okBtn = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    push = (r) => setQueue((q) => [...q, r]);
    return () => { push = null; };
  }, []);
  const cur = queue[0];
  useEffect(() => {
    if (!cur) return;
    setValues(cur.fields.map((f) => f.value ?? ""));
    setTimeout(() => (first.current ?? okBtn.current)?.focus(), 0);
  }, [cur]);
  if (!cur) return null;

  const invalid = cur.fields.some((f, i) => f.required && !(values[i] ?? "").trim());
  const close = (v: string[] | null) => { cur.resolve(v); setQueue((q) => q.slice(1)); };
  const ok = () => { if (!invalid) close(values.map((v) => v.trim())); };

  return (
    <div className="modal-bg dialog-bg" onKeyDown={(e) => { if (e.key === "Escape") close(null); }}>
      <form className="modal dialog" onSubmit={(e) => { e.preventDefault(); ok(); }}>
        <h3>{cur.title}</h3>
        {cur.message && <p className="dialog-msg">{cur.message}</p>}
        {cur.error && <p className="dialog-msg err small">{cur.error}</p>}
        {cur.fields.map((f, i) => (
          <label key={i} className="dialog-field">
            {f.label && <span className="small muted">{f.label}{f.required ? "" : " (optional)"}</span>}
            <input ref={i === 0 ? first : undefined} value={values[i] ?? ""} placeholder={f.placeholder} maxLength={f.maxLength}
              onChange={(e) => setValues((vs) => vs.map((v, k) => (k === i ? e.target.value : v)))} />
          </label>
        ))}
        <div className="row end">
          <button type="button" className="ghost" onClick={() => close(null)}>Cancel</button>
          <button ref={okBtn} type="submit" className={cur.danger ? "danger-solid" : "primary"} disabled={invalid}>{cur.okLabel}</button>
        </div>
      </form>
    </div>
  );
}
