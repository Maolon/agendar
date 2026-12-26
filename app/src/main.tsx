import { createRoot } from "react-dom/client";
import { App } from "./App";
import { resolveClient, surfaceFromLocation } from "./api/client";
import { SnapshotStore } from "./api/store";
import "./styles/tokens.css";
import "./styles/motion.css";
import "./styles/themes.css";
import "./styles/base.css";
import "./styles/layout.css";
import "./styles/cards.css";
import "./styles/ux-status.css";
import "./styles/timeline-inspector.css";
import "./styles/tray-redesign.css";
import "./styles/skeleton.css";
import "./styles/mailbox.css";
import "./styles/cross-thread.css";
import "./styles/markdown.css";
import "./styles/annotations.css";
import "./styles/calm.css";
import "./styles/project-radar.css";

const container = document.getElementById("root");
if (!container) throw new Error("Missing #root element");

const root = createRoot(container);

void resolveClient().then((client) => {
  const store = new SnapshotStore(client);
  root.render(
    <App client={client} store={store} surface={surfaceFromLocation(window.location.search)} />,
  );
});
