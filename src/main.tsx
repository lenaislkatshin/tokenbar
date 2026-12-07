import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { TrayPopover } from "./views/TrayPopover";
import { TooltipProvider } from "./components/Tooltip";
import "./styles/tokens.css";

const isTrayWindow = new URLSearchParams(window.location.search).get("window") === "tray";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <TooltipProvider>{isTrayWindow ? <TrayPopover /> : <App />}</TooltipProvider>
  </React.StrictMode>
);
