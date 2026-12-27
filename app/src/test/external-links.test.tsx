import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { App } from "../App";
import { SnapshotStore } from "../api/store";
import { FakeClient, makeSnapshot } from "./fixtures";

function renderMainWithThread(body: string) {
  const snapshot = makeSnapshot();
  const project = snapshot.state.projects.alpha!;
  project.mail = {
    "01K8LINKTEST00000000000001": {
      id: "01K8LINKTEST00000000000001",
      status: "open",
      created_at: "2026-02-10T14:55:00Z",
      updated_at: "2026-02-10T14:55:00Z",
      needs_agent_ack: false,
      needs_human_read: false,
      messages: [
        {
          id: "01K8LINKTEST00000000000001",
          created_at: "2026-02-10T14:55:00Z",
          author: { role: "human" },
          body,
        },
      ],
    },
  };
  const client = new FakeClient(snapshot);
  const store = new SnapshotStore(client);
  store.start();
  render(<App client={client} store={store} surface="main" />);
  return { client, store };
}

describe("external https links open through the host browser command", () => {
  it("opens a clicked https link in Threads through open_url and leaves right-click alone", async () => {
    const user = userEvent.setup();
    const { client } = renderMainWithThread("Check https://github.com/steipete/CodexBar for details.");

    await user.click(await screen.findByRole("button", { name: /^Threads/ }));
    const link = await screen.findByRole("link", { name: "https://github.com/steipete/CodexBar" });
    expect(link).toHaveAttribute("target", "_blank");
    expect(link).toHaveAttribute("rel", "noopener noreferrer");

    fireEvent.click(link, { button: 2 });
    expect(client.calls.filter((c) => c.command === "open_url")).toHaveLength(0);

    const click = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 });
    link.dispatchEvent(click);
    expect(click.defaultPrevented).toBe(true);
    await waitFor(() =>
      expect(client.calls.filter((c) => c.command === "open_url")).toEqual([
        { command: "open_url", request: { url: "https://github.com/steipete/CodexBar" } },
      ]),
    );
  });

  it("ignores external link clicks in the popover surface", async () => {
    const client = new FakeClient(makeSnapshot());
    const store = new SnapshotStore(client);
    store.start();
    const { container } = render(
      <>
        <App client={client} store={store} surface="popover" />
        <a href="https://example.com" target="_blank" rel="noopener noreferrer">
          External
        </a>
      </>,
    );
    const link = container.querySelector<HTMLAnchorElement>('a[href="https://example.com"]')!;
    const click = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 });
    link.dispatchEvent(click);
    expect(click.defaultPrevented).toBe(false);
    expect(client.calls.filter((c) => c.command === "open_url")).toHaveLength(0);
  });
});
