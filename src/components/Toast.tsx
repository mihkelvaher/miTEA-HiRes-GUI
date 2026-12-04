import { useEffect, useState } from "react";

type Kind = "ok" | "error" | "warn" | "info";
interface T { id: number; msg: string; kind: Kind }
let push: ((t: T) => void) | null = null;
let n = 0;

export function toast(msg: string, kind: Kind = "info") {
  push?.({ id: ++n, msg, kind });
}

export function Toasts() {
  const [items, setItems] = useState<T[]>([]);
  useEffect(() => {
    push = (t) => {
      setItems((x) => [...x, t]);
      setTimeout(() => setItems((x) => x.filter((i) => i.id !== t.id)), t.kind === "error" ? 9000 : 4000);
    };
    return () => { push = null; };
  }, []);
  return (
    <div className="toasts">
      {items.map((t) => (
        <div key={t.id} className={`toast ${t.kind}`} onClick={() => setItems((x) => x.filter((i) => i.id !== t.id))}>{t.msg}</div>
      ))}
    </div>
  );
}
