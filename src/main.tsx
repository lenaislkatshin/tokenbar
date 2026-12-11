import React from "react";
import ReactDOM from "react-dom/client";
import { TooltipProvider } from "./components/Tooltip";
import "./styles/tokens.css";

const isTrayWindow = new URLSearchParams(window.location.search).get("window") === "tray";

const view = isTrayWindow
  ? import("./views/TrayPopover").then((module) => module.TrayPopover)
  : import("./App").then((module) => module.default);

view.then((View) => {
  ReactDOM.createRoot(document.getElementById("root")!).render(
    <React.StrictMode>
      <TooltipProvider>
        <View />
      </TooltipProvider>
    </React.StrictMode>
  );
});
