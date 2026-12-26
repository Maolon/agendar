import { useEffect, useRef } from "react";
import type { PluginHost } from "./productionHost";
import type { WorkerPluginHost } from "./fixtureHost";
import { createDevProbeBridge, type DevProbeBridge } from "./devProbeBridge";
import { DevPluginProbeFrames } from "../../plugin-kit/DevPluginProbeFrames";

export function PluginFrame({ host }: { host: PluginHost }) {
  const mounted = useRef(false);
  const bridge = useRef<DevProbeBridge | null>(null);
  useEffect(() => () => bridge.current?.dispose(), []);

  const registerProbeWindow = (frame: Window | null) => {
    if (!import.meta.env.DEV || !import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE || !frame) return;
    bridge.current ??= createDevProbeBridge(host as WorkerPluginHost);
    bridge.current.register(frame);
  };

  return (
    <>
    {import.meta.env.DEV && import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE === "loopback" ? (
      <DevPluginProbeFrames host={host as WorkerPluginHost} registerProbeWindow={registerProbeWindow} />
    ) : null}
    <iframe
      title="Agendar plugin"
      aria-hidden="true"
      tabIndex={-1}
      sandbox="allow-scripts"
      referrerPolicy="no-referrer"
      src={host.mount.mountUrl}
      style={{ position: "absolute", width: 0, height: 0, border: 0, visibility: "hidden", pointerEvents: "none" }}
      onLoad={(event) => {
        if (mounted.current || host.isOff) return;
        const target = event.currentTarget.contentWindow;
        if (!target) {
          host.dispose(false);
          return;
        }
        mounted.current = true;
        const channel = new MessageChannel();
        host.attachPort(channel.port1);
        registerProbeWindow(target);
        target.postMessage({ t: "mount", nonce: host.mount.nonce }, "*", [channel.port2]);
      }}
      onError={() => host.dispose(false)}
    />
    </>
  );
}
