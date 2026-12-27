import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Demo } from "../api/types";
import { ClientContext } from "../api/store";
import { DemoView } from "../components/Demo";
import { MediaViewer } from "../components/MediaViewer";
import { Delivery } from "../views/Delivery";
import { FakeClient, makeDeliveryProject, makeDeliverySnapshot, sha, textBlob } from "./fixtures";

const HTML_BLOB = textBlob(sha(0xf1), "html");
const HTML_DOC = [
  "<!doctype html>",
  "<html><body>",
  "<h1>Executive Brief</h1>",
  "<p>Users can now inspect formatted briefs instead of raw terminal dumps.</p>",
  "</body></html>",
].join("\n");
const HTML_DEMO: Demo = { kind: "cli_transcript", body: { blob: HTML_BLOB } };

function makeHtmlClient(withToken = true): FakeClient {
  const client = new FakeClient(makeDeliverySnapshot());
  client.reports.set(HTML_BLOB.sha256, {
    mime: "text/html",
    text: HTML_DOC,
    ...(withToken ? { media_token: "tok-html-brief" } : {}),
    sha256: HTML_BLOB.sha256,
  });
  return client;
}

describe("an HTML executive brief in the delivery review", () => {
  it("renders in the offline ReportFrame sandbox by default and toggles to line-numbered Source", async () => {
    const user = userEvent.setup();
    const client = makeHtmlClient(true);
    const onAdd = vi.fn();

    render(
      <ClientContext.Provider value={client}>
        <DemoView
          project="alpha"
          demo={HTML_DEMO}
          comments={{ demo: 0, enabled: true, editable: true, pins: [], onAdd, onRemove: vi.fn(), onEdit: vi.fn() }}
        />
      </ClientContext.Provider>,
    );

    const frame = await waitFor(() => {
      const el = document.querySelector<HTMLIFrameElement>("iframe.report-frame");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts");
    expect(frame.getAttribute("src")).toContain("tok-html-brief");
    expect(frame.hidden).toBe(false);
    expect(screen.getByText("Executive brief")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Source" }));
    expect(frame.hidden).toBe(true);
    expect(document.querySelector("pre.term.lines")).not.toBeNull();

    const addLine3 = screen.getByRole("button", { name: /line 3/i });
    await user.click(addLine3);
    const box = screen.getByRole("textbox");
    await user.type(box, "Clarify user impact{Enter}");
    expect(onAdd).toHaveBeenCalledWith(
      expect.objectContaining({ kind: "transcript_line", demo: 0, line: 3 }),
      "Clarify user impact",
    );

    await user.click(screen.getByRole("button", { name: "Preview" }));
    expect(frame.hidden).toBe(false);
  });

  it("falls back to extracted plain prose when no media token is present (never raw HTML tags)", async () => {
    const client = makeHtmlClient(false);
    render(
      <ClientContext.Provider value={client}>
        <DemoView project="alpha" demo={HTML_DEMO} />
      </ClientContext.Provider>,
    );

    const prose = await waitFor(() => {
      const el = document.querySelector<HTMLElement>(".demo-html-prose");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(prose.textContent).toContain("Executive Brief");
    expect(prose.textContent).toContain("Users can now inspect formatted briefs");
    expect(prose.textContent).not.toContain("<!doctype html>");
  });

  it("names an HTML demo tab 'Executive brief' in Delivery and renders ReportFrame in MediaViewer", async () => {
    const client = makeHtmlClient(true);
    const { project, delivery, need } = makeDeliveryProject();
    delivery.demos = [HTML_DEMO, { kind: "cli_transcript", body: { blob: textBlob(sha(0xf2), "txt") } }];
    client.reports.set(sha(0xf2), { mime: "text/plain", text: "$ ok\n", sha256: sha(0xf2) });

    render(
      <ClientContext.Provider value={client}>
        <Delivery
          project={project}
          delivery={delivery}
          need={need}
          anchor="dl"
          canMutate={true}
          sendBackOpen={false}
          onSendBackOpen={vi.fn()}
          onResolved={vi.fn()}
          onRefresh={vi.fn()}
        />
      </ClientContext.Provider>,
    );

    const tablist = await screen.findByRole("tablist");
    expect(within(tablist).getByRole("tab", { name: /Executive brief/i })).toBeInTheDocument();
    expect(within(tablist).getByRole("tab", { name: /Transcript/i })).toBeInTheDocument();

    render(
      <ClientContext.Provider value={client}>
        <MediaViewer
          project="alpha"
          items={[{ kind: "text", blob: HTML_BLOB, title: "Executive brief" }]}
          onClose={vi.fn()}
        />
      </ClientContext.Provider>,
    );
    await waitFor(() => {
      expect(document.querySelectorAll("iframe.report-frame").length).toBeGreaterThanOrEqual(2);
    });
  });
});
