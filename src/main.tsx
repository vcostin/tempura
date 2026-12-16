import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { MiniTimer } from "./components/MiniTimer";
import "./lib/i18n";
import { isTauri, windowChrome } from "./lib/platform";
import "./styles/mini.css";

/** The mini timer window loads the same page and shows only the ring and the clock. */
const isMini = isTauri() && getCurrentWindow().label === "mini";

document.documentElement.dataset.chrome = windowChrome();
// Before the first paint: mini.css takes the main window's frame off this one.
if (isMini) document.documentElement.dataset.mini = "true";

// The webview's own right-click menu (Reload, Inspect…) is for development. Release
// builds keep only Tempura's own menus, and the text menu (cut, copy, paste) in fields.
if (import.meta.env.PROD && isTauri()) {
  document.addEventListener("contextmenu", (e) => {
    const target = e.target as HTMLElement | null;
    if (target?.closest("input, textarea, [contenteditable]:not([contenteditable='false'])")) return;
    e.preventDefault();
  });
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {isMini ? <MiniTimer /> : <App />}
  </React.StrictMode>,
);
