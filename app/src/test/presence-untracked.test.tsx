import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { ClientContext } from "../api/store";
import type { PresenceRow, Snapshot } from "../api/types";
import { PresenceRows, orderedPresence, presenceMeta, trackedNode } from "../components/PresenceRows";
import { FakeClient, makeSnapshot } from "./fixtures";

const ANCHOR = "2026-02-10T15:00:00.000Z";

function vaultRow(overrides: Partial<PresenceRow> = {}): PresenceRow {
  return {
    key: "h-2:abc",
    harness: "agy",
    state: "working",
    since: "2026-02-10T14:30:00.000Z",
    folder: "feat/side",
    project: "alpha",
    host: "h-00000000000000000000000002",
    worktree: "feat/side",
    context: "t1b1",
    observer_key: "0123456789abcdef",
    ...overrides,
  };
}

function renderRows(snapshot: Snapshot, rows: PresenceRow[]) {
  const client = new FakeClient(snapshot);
  render(
    <ClientContext.Provider value={client}>
      <PresenceRows rows={rows} snapshot={snapshot} anchor={ANCHOR} />
    </ClientContext.Provider>,
  );
  return client;
}

afterEach(() => {
  window.localStorage.clear();
});

describe("untracked agent windows", () => {
  it("names the branch, the tag and another computer, never a path", () => {
    const meta = presenceMeta(vaultRow({ folder: "repo" }), "h-00000000000000000000000001");
    expect(meta).toBe("feat/side · t1b1 · another computer");
    expect(presenceMeta(vaultRow({ host: "h-1", worktree: null, context: null }), "h-1")).toBe("");
  });

  it("ignores a window on this computer only, also for the Now cards", async () => {
    const snapshot = makeSnapshot();
    const row = vaultRow();
    renderRows(snapshot, [row]);
    await userEvent.click(screen.getByRole("button", { name: "Ignore" }));
    expect(screen.queryByRole("listitem")).toBeNull();
    expect(orderedPresence([row])).toEqual([]);
  });

  it("tracks a window as a new planned step", async () => {
    const snapshot = makeSnapshot();
    const client = renderRows(snapshot, [vaultRow()]);
    await userEvent.click(screen.getByRole("button", { name: "Track as step" }));
    const input = screen.getByRole("textbox", { name: "Step title" });
    await userEvent.clear(input);
    await userEvent.type(input, "Side quest: retry");
    await userEvent.click(screen.getByRole("button", { name: "Track" }));
    await waitFor(() => expect(client.calls.some((call) => call.command === "track_window")).toBe(true));
    const call = client.calls.find((call) => call.command === "track_window")!;
    expect(call.request).toMatchObject({ project: "alpha", node: "tracked/side-quest-retry", title: "Side quest: retry" });
  });

  it("derives a valid step node from any title", () => {
    expect(trackedNode("Fix the Login Bug!")).toBe("tracked/fix-the-login-bug");
    expect(trackedNode("修复")).toMatch(/^tracked\/window-[0-9a-z]+$/);
  });
});
