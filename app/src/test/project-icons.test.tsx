import { act, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { ProjectSummary } from "../api/types";
import { DecisionCard } from "../components/DecisionCard";
import { ProjectAvatar } from "../components/ProjectAvatar";
import { BLOB_CACHE_LIMIT, BLOB_CACHE_TTL_MS, cachedBlobCount, useBlob } from "../hooks/useBlob";
import { FakeClient, easyCard, makeProject } from "./fixtures";

const ANCHOR = "2026-02-10T15:00:00.000Z";
const SHA = "e".repeat(64);
const TOKEN = "i".repeat(32);

function renderCard(client: FakeClient, projectSummary: ProjectSummary | undefined) {
  const card = easyCard();
  return render(
    <ClientContext.Provider value={client}>
      <DecisionCard
        project="alpha"
        glyph="server"
        projectSummary={projectSummary}
        slice="next-1"
        card={card}
        mode="ask"
        anchor={ANCHOR}
        since={ANCHOR}
        defaultAt={undefined}
        stalledAgents={0}
        selected={undefined}
        explicit={false}
        onSelect={vi.fn()}
        doneWhen={card.done_when}
        onDoneWhen={vi.fn()}
        receiptTag="Preview · not saved"
        receiptSaved={false}
        unblockLabels={[]}
        primary={{ label: "Choose", onClick: vi.fn(), disabled: false, kbd: null }}
        confirm={null}
        pending={false}
        canMutate
      />
    </ClientContext.Provider>,
  );
}

describe("DecisionCard project icon", () => {
  it("shows the project's own icon in the breadcrumb", async () => {
    const client = new FakeClient();
    client.reports.set(SHA, { mime: "image/svg+xml", sha256: SHA, media_token: TOKEN });
    const project = makeProject("alpha");
    project.summary.icon = { host: "h-01J00000000000000000000001", sha256: SHA, bytes: 120, ext: "svg" };
    const { container } = renderCard(client, project.summary);
    const crumb = container.querySelector<HTMLElement>(".crumb")!;
    await waitFor(() => expect(crumb.querySelector(".av.sm img.av-img")).not.toBeNull());
    expect(crumb.querySelector("img.av-img")!.getAttribute("src")).toContain(TOKEN);
    expect(within(crumb).getByText("alpha")).toBeInTheDocument();
  });

  it("falls back to the glyph without an icon or without the summary", () => {
    const client = new FakeClient();
    const project = makeProject("alpha");
    delete project.summary.icon;
    const { container, unmount } = renderCard(client, project.summary);
    expect(container.querySelector(".crumb .av.sm svg")).not.toBeNull();
    expect(container.querySelector(".crumb img")).toBeNull();
    unmount();
    const bare = renderCard(client, undefined);
    expect(bare.container.querySelector(".crumb .av.sm svg")).not.toBeNull();
    expect(bare.container.querySelector(".crumb img")).toBeNull();
  });
});

describe("ProjectAvatar media token refresh", () => {
  it("asks once for a fresh token when the image fails, then falls back to the glyph", async () => {
    const client = new FakeClient();
    const fresh = "f".repeat(32);
    client.reports.set(SHA, { mime: "image/png", sha256: SHA, media_token: TOKEN });
    const project = makeProject("alpha");
    project.summary.icon = { host: "h-01J00000000000000000000001", sha256: SHA, bytes: 67, ext: "png" };
    const { container } = render(
      <ClientContext.Provider value={client}>
        <ProjectAvatar glyph="radar" size="sm" project={project.summary} />
      </ClientContext.Provider>,
    );
    const reads = () => client.calls.filter((call) => call.command === "read_report").length;
    await waitFor(() => expect(container.querySelector("img.av-img")).not.toBeNull());
    expect(container.querySelector("img.av-img")!.getAttribute("src")).toContain(TOKEN);
    expect(reads()).toBe(1);

    client.reports.set(SHA, { mime: "image/png", sha256: SHA, media_token: fresh });
    fireEvent.error(container.querySelector("img.av-img")!);
    await waitFor(() => expect(container.querySelector("img.av-img")?.getAttribute("src")).toContain(fresh));
    expect(reads()).toBe(2);

    fireEvent.error(container.querySelector("img.av-img")!);
    await waitFor(() => expect(container.querySelector("img")).toBeNull());
    expect(container.querySelector(".av.sm svg")).not.toBeNull();
    expect(reads()).toBe(2);
  });
});

function iconProject(slug = "alpha", sha = SHA) {
  const project = makeProject(slug);
  project.summary.icon = { host: "h-01J00000000000000000000001", sha256: sha, bytes: 67, ext: "png" };
  return project.summary;
}

function avatar(client: FakeClient, summary: ProjectSummary, size: "sm" | "md" | "lg" = "md") {
  return render(
    <ClientContext.Provider value={client}>
      <ProjectAvatar glyph="radar" size={size} project={summary} />
    </ClientContext.Provider>,
  );
}

const readsOf = (client: FakeClient) => client.calls.filter((call) => call.command === "read_report").length;

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("ProjectAvatar icon cache", () => {
  it("paints a second avatar of the same icon on its first frame, with no read and no glyph", async () => {
    const client = new FakeClient();
    client.reports.set(SHA, { mime: "image/png", sha256: SHA, media_token: TOKEN });
    const summary = iconProject();
    const side = avatar(client, summary, "sm");
    await waitFor(() => expect(side.container.querySelector("img.av-img")).not.toBeNull());
    expect(readsOf(client)).toBe(1);

    const head = avatar(client, summary, "lg");
    const img = head.container.querySelector<HTMLImageElement>(".av.lg img.av-img");
    expect(img).not.toBeNull();
    expect(img!.getAttribute("src")).toContain(TOKEN);
    expect(img!.getAttribute("decoding")).toBe("sync");
    expect(head.container.querySelector(".av.lg svg")).toBeNull();
    await act(async () => {
      await Promise.resolve();
    });
    expect(readsOf(client)).toBe(1);
  });

  it("switches between two cached icons in place, without a loading frame", async () => {
    const client = new FakeClient();
    const other = "a".repeat(64);
    const otherToken = "o".repeat(32);
    client.reports.set(SHA, { mime: "image/png", sha256: SHA, media_token: TOKEN });
    client.reports.set(other, { mime: "image/png", sha256: other, media_token: otherToken });
    const alpha = iconProject("alpha", SHA);
    const beta = iconProject("beta", other);
    const warm = render(
      <ClientContext.Provider value={client}>
        <ProjectAvatar glyph="radar" project={alpha} />
        <ProjectAvatar glyph="radar" project={beta} />
      </ClientContext.Provider>,
    );
    await waitFor(() => expect(warm.container.querySelectorAll("img.av-img")).toHaveLength(2));
    expect(readsOf(client)).toBe(2);

    const { container, rerender } = avatar(client, alpha, "lg");
    expect(container.querySelector("img.av-img")!.getAttribute("src")).toContain(TOKEN);
    rerender(
      <ClientContext.Provider value={client}>
        <ProjectAvatar glyph="radar" size="lg" project={beta} />
      </ClientContext.Provider>,
    );
    expect(container.querySelector("img.av-img")!.getAttribute("src")).toContain(otherToken);
    expect(container.querySelector("svg")).toBeNull();
    expect(readsOf(client)).toBe(2);
  });

  it("shows a bare tile while a first read is in flight, and the glyph only when it fails", async () => {
    const client = new FakeClient();
    let fail!: (cause: Error) => void;
    const read = vi.spyOn(client, "readReport").mockImplementation(
      () =>
        new Promise((_, reject) => {
          fail = reject;
        }),
    );
    const { container } = avatar(client, iconProject());
    const tile = container.querySelector(".av")!;
    expect(read).toHaveBeenCalledTimes(1);
    expect(tile).toBeEmptyDOMElement();
    expect(tile.querySelector("svg")).toBeNull();
    await act(async () => fail(new Error("gone")));
    expect(tile.querySelector("svg")).not.toBeNull();
    expect(tile.querySelector("img")).toBeNull();
    expect(cachedBlobCount(client)).toBe(0);
  });

  it("drops the cached token on a retry and reads a fresh one", async () => {
    const client = new FakeClient();
    const fresh = "f".repeat(32);
    client.reports.set(SHA, { mime: "image/png", sha256: SHA, media_token: TOKEN });
    const summary = iconProject();
    const first = avatar(client, summary, "sm");
    await waitFor(() => expect(first.container.querySelector("img.av-img")).not.toBeNull());

    const second = avatar(client, summary, "lg");
    expect(second.container.querySelector("img.av-img")!.getAttribute("src")).toContain(TOKEN);
    expect(readsOf(client)).toBe(1);
    client.reports.set(SHA, { mime: "image/png", sha256: SHA, media_token: fresh });
    fireEvent.error(second.container.querySelector("img.av-img")!);
    await waitFor(() =>
      expect(second.container.querySelector("img.av-img")?.getAttribute("src")).toContain(fresh),
    );
    expect(readsOf(client)).toBe(2);

    const third = avatar(client, summary);
    expect(third.container.querySelector("img.av-img")!.getAttribute("src")).toContain(fresh);
    expect(readsOf(client)).toBe(2);
  });

  it("reads again once a cached token is older than the reuse window", async () => {
    const client = new FakeClient();
    client.reports.set(SHA, { mime: "image/png", sha256: SHA, media_token: TOKEN });
    const summary = iconProject();
    const start = Date.parse("2026-11-24T10:00:00.000Z");
    const now = vi.spyOn(Date, "now").mockReturnValue(start);
    const first = avatar(client, summary);
    await waitFor(() => expect(first.container.querySelector("img.av-img")).not.toBeNull());
    expect(BLOB_CACHE_TTL_MS).toBeLessThan(60_000);
    now.mockReturnValue(start + BLOB_CACHE_TTL_MS - 1);
    const fresh = avatar(client, summary);
    expect(fresh.container.querySelector("img.av-img")).not.toBeNull();
    expect(readsOf(client)).toBe(1);
    now.mockReturnValue(start + BLOB_CACHE_TTL_MS);
    const stale = avatar(client, summary);
    expect(stale.container.querySelector("img.av-img")).toBeNull();
    await waitFor(() => expect(stale.container.querySelector("img.av-img")).not.toBeNull());
    expect(readsOf(client)).toBe(2);
  });

  it("keeps a bounded cache per client and never caches report text", async () => {
    const client = new FakeClient();
    const textSha = "b".repeat(64);
    client.reports.set(textSha, { mime: "text/plain", sha256: textSha, text: "hello" });
    function Probe({ sha, ext }: { sha: string; ext: "png" | "txt" }) {
      const view = useBlob("alpha", { host: "h-01J00000000000000000000001", sha256: sha, bytes: 1, ext });
      return <output>{view.phase}</output>;
    }
    const text = render(
      <ClientContext.Provider value={client}>
        <Probe sha={textSha} ext="txt" />
      </ClientContext.Provider>,
    );
    await waitFor(() => expect(text.container).toHaveTextContent("ready"));
    expect(cachedBlobCount(client)).toBe(0);

    const shas = Array.from({ length: BLOB_CACHE_LIMIT + 4 }, (_, index) => index.toString(16).padStart(64, "0"));
    for (const sha of shas) client.reports.set(sha, { mime: "image/png", sha256: sha, media_token: `${sha.slice(-8)}${"t".repeat(24)}` });
    const many = render(
      <ClientContext.Provider value={client}>
        {shas.map((sha) => (
          <Probe key={sha} sha={sha} ext="png" />
        ))}
      </ClientContext.Provider>,
    );
    await waitFor(() => expect(many.container.textContent).not.toContain("loading"));
    expect(cachedBlobCount(client)).toBe(BLOB_CACHE_LIMIT);
    expect(cachedBlobCount(new FakeClient())).toBe(0);
  });
});
