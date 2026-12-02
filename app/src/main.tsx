import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { setupI18n } from "./i18n";
import "./index.css";

/** Starts the app; in a plain browser during development a fake backend stands in for Tauri. */
async function start() {
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    const { installMockBackend } = await import("./dev/mockBackend");
    installMockBackend();
  }
  await setupI18n();
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}

void start();
