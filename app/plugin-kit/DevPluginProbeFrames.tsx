import type { WorkerPluginHost } from "../src/plugins/fixtureHost";
import { ReportFrame } from "../src/components/ReportFrame";

export function DevPluginProbeFrames({ host, registerProbeWindow }: {
  host: WorkerPluginHost;
  registerProbeWindow: (frame: Window | null) => void;
}) {
  return (
    <>
      <ReportFrame token="dev-plugin-report" title="A5 opaque report fixture" />
      <iframe
        title="A5 header-only sandbox fixture"
        aria-hidden="true"
        tabIndex={-1}
        referrerPolicy="no-referrer"
        src={`${host.mount.mountUrl}#header-only`}
        style={{ position: "absolute", width: 0, height: 0, border: 0, visibility: "hidden", pointerEvents: "none" }}
        onLoad={(event) => registerProbeWindow(event.currentTarget.contentWindow)}
      />
    </>
  );
}
