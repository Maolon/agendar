import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import { ClientContext } from "../api/store";
import type { BlobRef } from "../api/types";
import { isMarkdownBlob, ReportPanel } from "../components/Report";
import { AttachedReport } from "../components/Reports";
import { Delivery } from "../views/Delivery";
import { FakeClient, makeDeliveryProject, makeDeliverySnapshot, sha } from "./fixtures";

const REPORT_DIGEST = sha(0x84);
const HOSTILE = '<img src=x onerror="alert(1)"><b>bold?</b>';

function renderDelivery(client: FakeClient) {
  const fixture = makeDeliveryProject();
  const onRefresh = vi.fn();
  render(
    <ClientContext.Provider value={client}>
      <Delivery
        project={fixture.project}
        delivery={fixture.delivery}
        need={fixture.need}
        anchor="2026-02-10T15:00:00.000Z"
        canMutate
        sendBackOpen={false}
        onSendBackOpen={() => undefined}
        onResolved={() => undefined}
        onRefresh={onRefresh}
      />
    </ClientContext.Provider>,
  );
  return { fixture, onRefresh };
}

describe("report panel", () => {
  it("reads an HTML report blob and shows its plain text, never HTML", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    client.reports.set(REPORT_DIGEST, { mime: "text/html", text: HOSTILE, sha256: REPORT_DIGEST });
    renderDelivery(client);

    await userEvent.click(screen.getByRole("button", { name: /Read the report/ }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveAccessibleName(/search-v2 report/);

    expect(dialog.querySelector(".report-prose")?.textContent).toBe("bold?");
    expect(dialog.querySelector("img")).toBeNull();
    expect(dialog.querySelector("b")).toBeNull();
    expect(screen.getByText("Text of an HTML report. Nothing is executed or fetched.")).toBeInTheDocument();

    const request = client.calls.find(
      (call) =>
        call.command === "read_report" &&
        (call.request as { blob?: { sha256?: string } }).blob?.sha256 === REPORT_DIGEST,
    )?.request as { project: string; blob: { sha256: string } };
    expect(request.project).toBe("alpha");
    expect(request.blob.sha256).toBe(REPORT_DIGEST);
  });

  it("closes on Escape without clearing the review", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    client.reports.set(REPORT_DIGEST, { mime: "text/plain", text: "plain report", sha256: REPORT_DIGEST });
    renderDelivery(client);

    await userEvent.click(screen.getByRole("button", { name: /Read the report/ }));
    const close = await screen.findByRole("button", { name: "Close the report" });
    fireEvent.keyDown(close, { key: "Escape" });

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(
      screen.getByRole("heading", { name: "search-v2 is ready. Does it do what you asked?" }),
    ).toBeInTheDocument();
    expect(client.order).not.toContain("review_delivery");
  });

  it("reports an unreadable report instead of showing a body", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    client.reportError = new ApiError({
      code: "E_IO",
      message: "The report blob is not available.",
      hint: "Refresh the delivery.",
      retryable: true,
    });
    renderDelivery(client);

    await userEvent.click(screen.getByRole("button", { name: /Read the report/ }));
    const dialog = await screen.findByRole("dialog");
    await waitFor(() =>
      expect(dialog.querySelector("[role='alert']")).toHaveTextContent("The report blob is not available."),
    );
    expect(dialog.querySelector("pre")).toBeNull();
  });
});

const HTML_BLOB: BlobRef = { host: "h-fixture", sha256: sha(0x88), bytes: 300, ext: "html" };
const HTML_TEXT = '<html><body><h1>Results</h1><script>function switchTab(){}</script><p>All green.</p></body></html>';

function renderHtmlPanel(client: FakeClient) {
  render(
    <ClientContext.Provider value={client}>
      <ReportPanel project="alpha" blob={HTML_BLOB} title="Results" onClose={() => undefined} />
    </ClientContext.Provider>,
  );
}

describe("HTML report sandbox", () => {
  it("renders an HTML report with a media token in the offline sandbox and toggles to its text", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    client.reports.set(HTML_BLOB.sha256, {
      mime: "text/html",
      text: HTML_TEXT,
      media_token: "tok-html",
      sha256: HTML_BLOB.sha256,
    });
    renderHtmlPanel(client);
    const dialog = await screen.findByRole("dialog");

    const frame = await waitFor(() => {
      const found = dialog.querySelector("iframe");
      expect(found).not.toBeNull();
      return found!;
    });
    expect(frame).toHaveClass("report-frame");
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts");
    expect(frame.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(frame.getAttribute("src")).toBe("agendar-media://localhost/tok-html");
    expect(frame.getAttribute("title")).toBe("Results");
    expect(frame).toBeVisible();
    expect(dialog.querySelector(".report-main-frame")).not.toBeNull();
    expect(dialog.querySelector("h1, script")).toBeNull();
    expect(
      screen.getByText(
        "HTML report in an offline sandbox. Local layout and scripts run; network and app access are blocked.",
      ),
    ).toBeInTheDocument();

    const views = within(dialog).getByRole("group", { name: "Report view" });
    expect(within(views).getByRole("button", { name: "Preview" })).toHaveAttribute("aria-pressed", "true");
    await userEvent.click(within(views).getByRole("button", { name: "Text" }));
    expect(dialog.querySelector(".report-prose")?.textContent).toContain("All green.");
    expect(dialog.querySelector(".report-prose")?.textContent).not.toContain("switchTab");
    expect(screen.getByText("Text of an HTML report. Nothing is executed or fetched.")).toBeInTheDocument();
    expect(dialog.querySelector("iframe")).not.toBeVisible();
    expect(dialog.querySelector(".report-main-frame")).toBeNull();
    await userEvent.click(within(views).getByRole("button", { name: "Preview" }));
    expect(dialog.querySelector("iframe")).toBeVisible();
    expect(dialog.querySelector(".report-prose")).toBeNull();
    expect(client.calls.filter((call) => call.command === "read_report")).toHaveLength(1);

    await userEvent.click(within(dialog).getByRole("button", { name: /Open report/ }));
    const opened = client.calls.find((call) => call.command === "open_report")?.request as {
      project: string;
      blob: BlobRef;
    };
    expect(opened.project).toBe("alpha");
    expect(opened.blob.sha256).toBe(HTML_BLOB.sha256);
  });

  it("keeps the plain text fallback when the host returns no media token", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    client.reports.set(HTML_BLOB.sha256, { mime: "text/html", text: HTML_TEXT, sha256: HTML_BLOB.sha256 });
    renderHtmlPanel(client);
    const dialog = await screen.findByRole("dialog");
    await waitFor(() => expect(dialog.querySelector(".report-prose")?.textContent).toContain("All green."));
    expect(dialog.querySelector("iframe")).toBeNull();
    expect(within(dialog).queryByRole("group", { name: "Report view" })).toBeNull();
    expect(screen.getByText("Text of an HTML report. Nothing is executed or fetched.")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: /Open report/ })).toBeInTheDocument();
  });

  it("reports a failed browser open beside the hint", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    client.reports.set(HTML_BLOB.sha256, { mime: "text/html", text: HTML_TEXT, sha256: HTML_BLOB.sha256 });
    client.openReport = async () => {
      throw new Error("No browser.");
    };
    renderHtmlPanel(client);
    const dialog = await screen.findByRole("dialog");
    await userEvent.click(within(dialog).getByRole("button", { name: /Open report/ }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("No browser.");
  });

  it("keeps the one frame sandboxed to scripts only, in its own module", () => {
    const here = path.dirname(fileURLToPath(import.meta.url));
    const source = readFileSync(path.join(here, "../components/ReportFrame.tsx"), "utf8");
    expect(source.match(/<iframe/g)).toHaveLength(1);
    expect(source).toContain('sandbox="allow-scripts"');
    expect(source).toContain('referrerPolicy="no-referrer"');
    expect(source).toContain("mediaUrl(token)");
    expect(source).not.toMatch(/allow-same-origin|allow-top-navigation|allow-popups|allow-forms|srcDoc|srcdoc/);
    expect(source).not.toMatch(/dangerouslySetInnerHTML|\.innerHTML/);
  });
});

const MD_BLOB: BlobRef = { host: "h-fixture", sha256: sha(0x86), bytes: 400, ext: "md" };
const MD_TEXT = [
  "# Plan",
  "",
  "| Option | Cost |",
  "| --- | ---: |",
  "| **A** | 1 |",
  "",
  "- [x] measured",
  "",
  "![chart](https://cdn.test/chart.png)",
  "",
  "<script>alert(1)</script>",
].join("\n");

describe("markdown report panel", () => {
  it("renders a .md report by default and toggles to its source", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    client.reports.set(MD_BLOB.sha256, { mime: "text/plain", text: MD_TEXT, sha256: MD_BLOB.sha256 });
    render(
      <ClientContext.Provider value={client}>
        <ReportPanel project="alpha" blob={MD_BLOB} title="Plan" onClose={() => undefined} />
      </ClientContext.Provider>,
    );
    const dialog = await screen.findByRole("dialog");
    const body = await waitFor(() => {
      const found = dialog.querySelector(".report-md");
      expect(found).not.toBeNull();
      return found!;
    });
    expect(body.querySelector("table.md-table td strong")).toHaveTextContent("A");
    expect(body.querySelector("input[type=checkbox]")).toBeChecked();
    expect(body.querySelector("img, script, iframe")).toBeNull();
    expect(body).toHaveTextContent("<script>alert(1)</script>");
    expect(
      screen.getByText("Markdown shown as static text. Nothing is executed, and no images or links are fetched."),
    ).toBeInTheDocument();

    const view = within(dialog).getByRole("group", { name: "Report view" });
    expect(within(view).getByRole("button", { name: "Preview" })).toHaveAttribute("aria-pressed", "true");
    await userEvent.click(within(view).getByRole("button", { name: "Source" }));
    expect(dialog.querySelector(".report-md")).toBeNull();
    expect(dialog.querySelector("pre.report-body")?.textContent).toBe(MD_TEXT);
    await userEvent.click(within(view).getByRole("button", { name: "Preview" }));
    expect(dialog.querySelector(".report-md")).not.toBeNull();

    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await userEvent.click(within(dialog).getByRole("button", { name: "Copy the report source" }));
    expect(writeText).toHaveBeenCalledWith(MD_TEXT);
  });

  it("detects Markdown by its stored type", () => {
    expect(isMarkdownBlob({ ...MD_BLOB, ext: "txt" }, "text/markdown; charset=utf-8")).toBe(true);
    expect(isMarkdownBlob({ ...MD_BLOB, ext: "MD" })).toBe(true);
    expect(isMarkdownBlob({ ...MD_BLOB, ext: "txt" }, "text/plain")).toBe(false);
  });

  it("keeps a plain text report as text with no toggle", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    const blob = { ...MD_BLOB, ext: "txt" };
    client.reports.set(blob.sha256, { mime: "text/plain", text: "# not a heading", sha256: blob.sha256 });
    render(
      <ClientContext.Provider value={client}>
        <ReportPanel project="alpha" blob={blob} title="Log" onClose={() => undefined} />
      </ClientContext.Provider>,
    );
    const dialog = await screen.findByRole("dialog");
    await waitFor(() => expect(dialog.querySelector("pre.report-body")?.textContent).toBe("# not a heading"));
    expect(within(dialog).queryByRole("group", { name: "Report view" })).toBeNull();
  });

  it("reads a decision's attached report here, with Open report beside it", async () => {
    const client = new FakeClient(makeDeliverySnapshot());
    client.reports.set(MD_BLOB.sha256, { mime: "text/markdown", text: MD_TEXT, sha256: MD_BLOB.sha256 });
    render(
      <ClientContext.Provider value={client}>
        <AttachedReport project="alpha" blob={MD_BLOB} />
      </ClientContext.Provider>,
    );
    const card = screen.getByRole("region", { name: "Attached report" });
    expect(within(card).getByRole("button", { name: "Open report" })).toBeInTheDocument();
    await userEvent.click(within(card).getByRole("button", { name: "Read the full report: Attached report" }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveAccessibleName("Report: Attached report");
    await waitFor(() => expect(dialog.querySelector(".report-md h4.md-h1")).toHaveTextContent("Plan"));
    expect(client.calls.some((call) => call.command === "open_report")).toBe(false);

    await userEvent.click(within(dialog).getByRole("button", { name: "Close the report" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});
