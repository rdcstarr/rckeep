import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import App from "./App";
import MenuBarPanel from "./components/MenuBarPanel";
import { setupI18n } from "./i18n";
import "./index.css";

/** Starts the screen of this window, the menu bar panel or the app; in a plain browser during development a fake backend stands in for Tauri. */
async function start() {
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    const { installMockBackend } = await import("./dev/mockBackend");
    installMockBackend();
  }
  await setupI18n();
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <React.StrictMode>
      {getCurrentWebviewWindow().label === "panel" ? <MenuBarPanel /> : <App />}
    </React.StrictMode>,
  );
}

void start();
