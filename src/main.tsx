import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { isTauriRuntime } from "./api/tauri";
import { HudApp } from "./hud/HudApp";
import "./index.css";

const root = createRoot(document.getElementById("root")!);

// The native HUD has a dedicated WebView. Keep dashboard code and art out of it.
if (isTauriRuntime() && window.location.hash === "#hud") {
  document.documentElement.classList.add("hud-window");
  root.render(<StrictMode><HudApp /></StrictMode>);
} else {
  void import("./App").then(({ App, resolveAppRoute }) => {
    document.documentElement.classList.toggle("hud-window", resolveAppRoute().kind === "hud");
    root.render(<StrictMode><App /></StrictMode>);
  });
}
