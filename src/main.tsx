import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App, { resolveAppRoute } from "./App";
import "./index.css";

// Synchronize transparent frameless HUD class before first paint to avoid flash.
if (resolveAppRoute().kind === "hud") {
  document.documentElement.classList.add("hud-window");
} else {
  document.documentElement.classList.remove("hud-window");
}

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}
