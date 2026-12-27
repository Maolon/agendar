import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { BlobRef, ReadReportData, ReadReportRequest } from "../api/types";
import { DemoView } from "../components/Demo";
import { Thumbnail } from "../components/EvidenceCard";
import { MediaViewer } from "../components/MediaViewer";
import { BlobImage } from "../components/OptionImages";
import { PulseEvidenceList } from "../components/PulseEvidenceView";
import { MAX_FRESH_MEDIA_ERRORS, STALE_MEDIA_TOKEN_MS } from "../hooks/useBlob";
import { FakeClient, makeDelivery, sha } from "./fixtures";

function blobRef(seed: number): BlobRef {
  return { host: "h-00000000000000000000000001", sha256: sha(seed), ext: "png", bytes: 1024 };
}

class RotatingMediaClient extends FakeClient {
  nextToken = 1;

  override async readReport(request: ReadReportRequest): Promise<ReadReportData> {
    this.calls.push({ command: "read_report", request });
    const n = this.nextToken++;
    return {
      mime: "image/png",
      sha256: request.blob.sha256,
      media_token: `tok-${n}-${"a".repeat(24)}`,
    };
  }
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("inline image previews recover when 60 s media tokens expire", () => {
  it("refreshes a lazy BlobImage immediately on img error without flashing sync copy, across repeated expiries", async () => {
    let now = 1_700_000_000_000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    const client = new RotatingMediaClient();
    const blob = blobRef(0x41);

    render(
      <ClientContext.Provider value={client}>
        <BlobImage project="alpha" blob={blob} alt="Mockup" lazy />
      </ClientContext.Provider>,
    );

    const first = await screen.findByRole("img", { name: "Mockup" });
    expect(first.getAttribute("src")).toContain("tok-1-");
    expect(first).toHaveAttribute("loading", "lazy");
    expect(client.calls.filter((c) => c.command === "read_report")).toHaveLength(1);

    now += 65_000;
    fireEvent.error(first);

    expect(screen.queryByText(/Waiting for the image to sync/)).toBeNull();

    await waitFor(() => {
      const refreshed = screen.getByRole("img", { name: "Mockup" });
      expect(refreshed.getAttribute("src")).toContain("tok-2-");
    });
    expect(client.calls.filter((c) => c.command === "read_report")).toHaveLength(2);

    for (let cycle = 3; cycle <= MAX_FRESH_MEDIA_ERRORS + 4; cycle++) {
      now += STALE_MEDIA_TOKEN_MS + 35_000;
      fireEvent.error(screen.getByRole("img", { name: "Mockup" }));
      await waitFor(() => {
        expect(screen.getByRole("img", { name: "Mockup" }).getAttribute("src")).toContain(`tok-${cycle}-`);
      });
    }
  });

  it("caps consecutive errors on freshly minted tokens and falls back instead of looping", async () => {
    const client = new RotatingMediaClient();
    const blob = blobRef(0x42);

    render(
      <ClientContext.Provider value={client}>
        <BlobImage project="alpha" blob={blob} alt="Broken" lazy />
      </ClientContext.Provider>,
    );

    for (let n = 1; n <= MAX_FRESH_MEDIA_ERRORS; n++) {
      const img = await screen.findByRole("img", { name: "Broken" });
      expect(img.getAttribute("src")).toContain(`tok-${n}-`);
      fireEvent.error(img);
    }

    const last = await screen.findByRole("img", { name: "Broken" });
    expect(last.getAttribute("src")).toContain(`tok-${MAX_FRESH_MEDIA_ERRORS + 1}-`);
    fireEvent.error(last);

    await waitFor(() => expect(screen.queryByRole("img", { name: "Broken" })).toBeNull());
    expect(screen.getByText("Image unavailable")).toBeInTheDocument();
    expect(client.calls.filter((c) => c.command === "read_report")).toHaveLength(MAX_FRESH_MEDIA_ERRORS + 1);
  });

  it("resets the fresh-error budget after load and when switched to a new blob", async () => {
    const client = new RotatingMediaClient();
    const first = blobRef(0x43);
    const second = blobRef(0x44);

    const { rerender } = render(
      <ClientContext.Provider value={client}>
        <BlobImage project="alpha" blob={first} alt="Preview" lazy={false} />
      </ClientContext.Provider>,
    );

    fireEvent.error(await screen.findByRole("img", { name: "Preview" }));
    const recovered = await screen.findByRole("img", { name: "Preview" });
    expect(recovered.getAttribute("src")).toContain("tok-2-");
    fireEvent.load(recovered);

    for (let step = 0; step <= MAX_FRESH_MEDIA_ERRORS; step++) {
      fireEvent.error(await screen.findByRole("img", { name: "Preview" }));
    }
    await waitFor(() => expect(screen.queryByRole("img", { name: "Preview" })).toBeNull());

    rerender(
      <ClientContext.Provider value={client}>
        <BlobImage project="alpha" blob={second} alt="Preview" lazy={false} />
      </ClientContext.Provider>,
    );
    const nextImg = await screen.findByRole("img", { name: "Preview" });
    expect(nextImg.getAttribute("src")).toContain("tok-");
  });

  it("recovers expired tokens in PulseEvidenceList, EvidenceCard Thumbnail, DemoView, and MediaViewer", async () => {
    let now = 1_700_000_000_000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    const client = new RotatingMediaClient();
    const pulseBlob = blobRef(0x45);
    const thumbBlob = blobRef(0x46);
    const demoBlob = blobRef(0x47);
    const viewerBlob = blobRef(0x48);

    render(
      <ClientContext.Provider value={client}>
        <PulseEvidenceList project="alpha" evidence={[{ kind: "image", blob: pulseBlob, alt: "Pulse shot" }]} />
        <Thumbnail
          project="alpha"
          delivery={makeDelivery({
            demos: [{ kind: "screenshot", body: { blob: thumbBlob, alt: "Thumb shot" } }],
          })}
          onOpenViewer={vi.fn()}
        />
        <DemoView
          project="alpha"
          demo={{ kind: "screenshot", body: { blob: demoBlob, alt: "Demo shot" } }}
        />
        <MediaViewer
          project="alpha"
          items={[{ kind: "image", blob: viewerBlob, title: "Viewer shot" }]}
          start={0}
          onClose={vi.fn()}
        />
      </ClientContext.Provider>,
    );

    const pulseImg = await screen.findByRole("img", { name: "Pulse shot" });
    const thumbImg = await screen.findByRole("img", { name: "Thumb shot" });
    const demoImg = await screen.findByRole("img", { name: "Demo shot" });
    const viewerImg = await screen.findByRole("img", { name: "Viewer shot" });
    const before = [
      pulseImg.getAttribute("src"),
      thumbImg.getAttribute("src"),
      demoImg.getAttribute("src"),
      viewerImg.getAttribute("src"),
    ];

    now += 65_000;
    fireEvent.error(pulseImg);
    fireEvent.error(thumbImg);
    fireEvent.error(demoImg);
    fireEvent.error(viewerImg);

    await waitFor(() => {
      expect(screen.getByRole("img", { name: "Pulse shot" }).getAttribute("src")).not.toBe(before[0]);
      expect(screen.getByRole("img", { name: "Thumb shot" }).getAttribute("src")).not.toBe(before[1]);
      expect(screen.getByRole("img", { name: "Demo shot" }).getAttribute("src")).not.toBe(before[2]);
      expect(screen.getByRole("img", { name: "Viewer shot" }).getAttribute("src")).not.toBe(before[3]);
    });
  });
});
