import React from "react";
import ReactDOM from "react-dom/client";
import { crashReportMode } from "./api/launcher";
import App from "./App";
import CrashReport from "./components/CrashReport";

const root = ReactDOM.createRoot(document.getElementById("root") as HTMLElement);

void crashReportMode()
  .catch(() => false)
  .then((crashReport) => {
    root.render(
      <React.StrictMode>
        {crashReport ? <CrashReport /> : <App />}
      </React.StrictMode>,
    );
  });
