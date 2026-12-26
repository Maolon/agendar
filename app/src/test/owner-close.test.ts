import { describe, expect, it, vi } from "vitest";
import { createClient, type Transport } from "../api/client";
import { createFixtureTransport } from "../dev/fixtureTransport";
import { refusedIndex } from "../state/drop";
import { ulid } from "./fixtures";

describe("closeSteps and reopenSteps on the client", () => {
  it("invokes close_steps and reopen_steps with the request", async () => {
    const invoke = vi.fn(async () => ({ v: 1, ok: true, data: { event_ids: ["e1"] } }));
    const client = createClient({ invoke, listen: async () => () => {} } as unknown as Transport);
    const close = {
      request_id: ulid(1),
      project: "alpha",
      nodes: ["a/b"],
      reason: "superseded" as const,
      superseded_by: "a/c",
    };
    await expect(client.closeSteps(close)).resolves.toEqual({ event_ids: ["e1"] });
    expect(invoke).toHaveBeenCalledWith("close_steps", close);
    const reopen = { request_id: ulid(2), project: "alpha", nodes: ["a/b"] };
    await expect(client.reopenSteps(reopen)).resolves.toEqual({ event_ids: ["e1"] });
    expect(invoke).toHaveBeenCalledWith("reopen_steps", reopen);
  });
});

describe("close_steps and reopen_steps on the dev fixture transport", () => {
  it("closes, replays a retry, refuses a reused id and reopens", async () => {
    const client = createClient(createFixtureTransport(), "fixture");
    const before = (await client.getSnapshot()).state.projects["ledger"]!;
    const planned = Object.values(before.features)
      .filter((step) => step.progress === "planned")
      .map((step) => step.node);
    expect(planned.length).toBeGreaterThan(1);
    const [first, second] = planned as [string, string];

    const request = {
      request_id: ulid(9101),
      project: "ledger",
      nodes: [first],
      reason: "completed" as const,
      note: "shipped by hand",
    };
    const data = await client.closeSteps(request);
    await expect(client.closeSteps(request)).resolves.toEqual(data);
    await expect(client.closeSteps({ ...request, note: "other" })).rejects.toMatchObject({
      code: "E_REQUEST_CONFLICT",
    });
    const closed = (await client.getSnapshot()).state.projects["ledger"]!.features[first]!;
    expect(closed.progress).toBe("done");
    expect(closed.owner_close).toMatchObject({ event: data.event_ids[0], reason: "completed", note: "shipped by hand" });

    const error = await client
      .reopenSteps({ request_id: ulid(9102), project: "ledger", nodes: [first, second] })
      .catch((cause: unknown) => cause);
    expect(refusedIndex(error)).toBe(1);
    expect((await client.getSnapshot()).state.projects["ledger"]!.features[first]!.progress).toBe("done");

    await client.reopenSteps({ request_id: ulid(9103), project: "ledger", nodes: [first] });
    const reopened = (await client.getSnapshot()).state.projects["ledger"]!.features[first]!;
    expect(reopened.progress).toBe("planned");
    expect(reopened.owner_close).toBeUndefined();
    expect(reopened.attempt).toBeUndefined();
  });
});
