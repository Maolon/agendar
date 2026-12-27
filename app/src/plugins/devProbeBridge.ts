import { invoke } from "@tauri-apps/api/core";
import type { FixtureResult } from "../../plugin-kit/fixtureConfig";

export interface DevProbeSink {
  recordProbeResult(result: FixtureResult): void;
}

export interface DevProbeBridge {
  register(frame: Window | null): void;
  dispose(): void;
}

export function createDevProbeBridge(host: DevProbeSink): DevProbeBridge {
  if (!import.meta.env.DEV || !import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE) {
    return { register: () => undefined, dispose: () => undefined };
  }
  const probeWindows = new Set<MessageEventSource | null>();
  let active = true;
  const onMessage = (event: MessageEvent): void => {
    if (!active || !probeWindows.has(event.source) || event.data?.t !== "dev-plugin-probe") return;
    const result = event.data.result as FixtureResult;
    if (!result || typeof result.row !== "string" || typeof result.context !== "string" || typeof result.pass !== "boolean") return;
    if (result.row === "l") {
      const messageOrigin = event.origin;
      host.recordProbeResult({ ...result, pass: result.pass && messageOrigin === "null",
        details: { ...(result.details as Record<string, unknown>), messageOrigin, opaqueOrigin: messageOrigin === "null" } });
      return;
    }
    if (result.row === "e" && result.context === "frame") {
      setTimeout(() => {
        if (!active) return;
        let mainWindowCookie: string | null = null;
        let hostReadThrew = false;
        try { mainWindowCookie = window.document.cookie; } catch { hostReadThrew = true; }
        const hostNoAgendarProbe = !hostReadThrew && !mainWindowCookie?.includes("agendarProbe");
        host.recordProbeResult({ ...result, pass: result.pass && hostNoAgendarProbe,
          details: { ...(result.details as Record<string, unknown>), mainWindowCookie, hostReadThrew, hostNoAgendarProbe } });
      }, 200);
      return;
    }
    if (result.row === "a") {
      setTimeout(() => {
        if (!active) return;
        void invoke<number>("read_dev_plugin_ipc").then((count) => {
          if (!active) return;
          host.recordProbeResult({ ...result, pass: result.pass && result.details !== undefined &&
            (result.details as { attempted?: boolean }).attempted === true && count === 0,
            details: { attempted: true, nativeStateChanges: count, guessedKeyRejected: count === 0 } });
        }).catch(() => { if (active) host.recordProbeResult({ ...result, pass: false }); });
      }, 200);
      return;
    }
    host.recordProbeResult(result);
  };
  window.addEventListener("message", onMessage);
  return {
    register(frame) { if (active && frame) probeWindows.add(frame); },
    dispose() {
      active = false;
      probeWindows.clear();
      window.removeEventListener("message", onMessage);
    },
  };
}
