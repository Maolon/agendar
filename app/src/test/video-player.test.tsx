import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AgendarClient } from "../api/client";
import { ClientContext } from "../api/store";
import type { BlobRef } from "../api/types";
import { MediaViewer } from "../components/MediaViewer";
import { VideoPlayer } from "../components/VideoPlayer";

const VIDEO_BLOB: BlobRef = {
  sha256: "a".repeat(64),
  host: "h-test",
  ext: "mp4",
  bytes: 123_456,
};

const POSTER_BLOB: BlobRef = {
  sha256: "b".repeat(64),
  host: "h-test",
  ext: "png",
  bytes: 12_345,
};

function makeFakeClient(): AgendarClient {
  return {
    readReport: vi.fn(async ({ blob }: { project: string; blob: BlobRef }) => ({
      mime: blob.ext === "mp4" ? "video/mp4" : "image/png",
      media_token: `tok-${blob.sha256.slice(0, 6)}`,
    })),
  } as unknown as AgendarClient;
}

describe("VideoPlayer preview & maximize UX", () => {
  it("uses preload=auto and #t=0.001 preview hint when no poster is given, and places expand outside the video surface", async () => {
    const client = makeFakeClient();
    const onExpand = vi.fn();

    render(
      <ClientContext.Provider value={client}>
        <VideoPlayer project="agendar" blob={VIDEO_BLOB} durationMs={8500} lazy={false} onExpand={onExpand} />
      </ClientContext.Provider>,
    );

    await waitFor(() => expect(document.querySelector("video")).not.toBeNull());
    const video = document.querySelector("video") as HTMLVideoElement;
    expect(video.getAttribute("preload")).toBe("auto");
    expect(video.getAttribute("src")).toMatch(/#t=0\.001$/);

    const expandBtn = screen.getByRole("button", { name: "Open video full screen" });
    expect(expandBtn.closest(".ag-video-stage")).toBeNull();
    expect(expandBtn.closest(".ag-video-bar")).not.toBeNull();

    const pauseSpy = vi.spyOn(video, "pause").mockImplementation(() => {});
    fireEvent.click(expandBtn);
    expect(pauseSpy).toHaveBeenCalledTimes(1);
    expect(onExpand).toHaveBeenCalledTimes(1);
  });

  it("omits #t=0.001 when an explicit poster is provided and carries cached aspect ratio into maximized MediaViewer", async () => {
    const client = makeFakeClient();

    const first = render(
      <ClientContext.Provider value={client}>
        <VideoPlayer project="agendar" blob={VIDEO_BLOB} poster={POSTER_BLOB} lazy={false} />
      </ClientContext.Provider>,
    );

    await waitFor(() => expect(document.querySelector("video")?.getAttribute("poster")).toBeTruthy());
    const inlineVideo = document.querySelector("video") as HTMLVideoElement;
    expect(inlineVideo.getAttribute("src")).not.toContain("#t=");

    Object.defineProperty(inlineVideo, "videoWidth", { value: 1280, configurable: true });
    Object.defineProperty(inlineVideo, "videoHeight", { value: 720, configurable: true });
    fireEvent.loadedMetadata(inlineVideo);
    first.unmount();

    render(
      <ClientContext.Provider value={client}>
        <MediaViewer
          project="agendar"
          items={[{ kind: "video", blob: VIDEO_BLOB, title: "Demo video" }]}
          onClose={() => {}}
        />
      </ClientContext.Provider>,
    );

    await waitFor(() => expect(document.querySelector(".mv-video-stage video")).not.toBeNull());
    const modalStage = document.querySelector(".mv-video-stage") as HTMLElement;
    expect(modalStage.dataset.dismiss).toBe("");
    const modalVideo = modalStage.querySelector("video") as HTMLVideoElement;
    expect(modalVideo.autoplay).toBe(true);
    expect(modalVideo.style.aspectRatio).toBe("1280 / 720");
  });
});
