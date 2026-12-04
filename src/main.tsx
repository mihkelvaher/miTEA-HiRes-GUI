import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";

async function boot() {
  // Plain-browser UI testing only: a fake backend when no Tauri runtime is present.
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    (await import("./dev/mockBackend")).installMockBackend();
  }
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}
boot();
