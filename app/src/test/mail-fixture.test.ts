import { describe, expect, it } from "vitest";
import { createClient, isApiError } from "../api/client";
import type { MailAuthor } from "../api/types";
import { createFixtureTransport } from "../dev/fixtureTransport";
import { settle } from "../dev/fixtureMail";
import { FakeClient } from "./fixtures";

const PNG = "iVBORw0KGgoAAAANSUhEUg==";

const AGENT: MailAuthor = { role: "agent", agent: { session: "01J00000000000000000000777", harness: "claude_code" } };

async function fixture() {
  const client = createClient(createFixtureTransport(), "fixture");
  const snapshot = await client.getSnapshot();
  const project = Object.keys(snapshot.state.projects)[0]!;
  return { client, snapshot, project };
}

describe("mailbox through the dev fixture transport", () => {
  it("posts a thread with an image, edits, reacts and resolves it", async () => {
    const { client, snapshot, project } = await fixture();
    const posted = await client.mailPost({
      project,
      subject: "Logo",
      body: "Bigger, see the circle",
      images: [{ data_base64: `data:image/png;base64,${PNG}`, ext: "png", caption: " circled " }],
      request_id: "01J00000000000000000000101",
    });
    expect(posted.thread_id).toBe(posted.message_id);
    expect(posted.attachments).toHaveLength(1);
    expect(posted.attachments[0]!.caption).toBe("circled");
    const state = snapshot.state.projects[project]!;
    const thread = state.mail![posted.thread_id]!;
    expect(thread.needs_agent_ack).toBe(true);
    expect(state.summary.mail_open).toBe(1);
    expect(state.summary.mail_unacked).toBe(1);

    const replay = await client.mailPost({
      project,
      subject: "Logo",
      body: "Bigger, see the circle",
      images: [{ data_base64: `data:image/png;base64,${PNG}`, ext: "png", caption: " circled " }],
      request_id: "01J00000000000000000000101",
    });
    expect(replay).toEqual(posted);
    await expect(
      client.mailPost({ project, body: "Other", request_id: "01J00000000000000000000101" }),
    ).rejects.toMatchObject({ code: "E_REQUEST_CONFLICT" });

    const edited = await client.mailEdit({
      project,
      thread_id: posted.thread_id,
      message_id: posted.message_id,
      body: "",
      keep_attachments: [posted.attachments[0]!.blob],
      new_images: [{ data_base64: PNG, ext: "png" }],
    });
    expect(edited.attachments).toHaveLength(2);
    expect(thread.messages[0]!.edited_at).toBeDefined();

    await client.mailReact({ project, thread_id: posted.thread_id, message_id: posted.message_id, emoji: "👀" });
    expect(thread.messages[0]!.reactions?.[0]?.emoji).toBe("👀");
    await client.mailReact({
      project,
      thread_id: posted.thread_id,
      message_id: posted.message_id,
      emoji: "👀",
      remove: true,
    });
    expect(thread.messages[0]!.reactions).toBeUndefined();

    const resolved = await client.mailSetStatus({ project, thread_id: posted.thread_id, status: "resolved" });
    expect(resolved.status).toBe("resolved");
    expect(state.summary.mail_open).toBeUndefined();
    expect(thread.needs_agent_ack).toBe(false);

    await client.mailPost({ project, thread_id: posted.thread_id, body: "One more thing" });
    expect(thread.status).toBe("open");
    expect(thread.messages).toHaveLength(2);
  });

  it("refuses what the core refuses", async () => {
    const { client, project } = await fixture();
    const refusal = (promise: Promise<unknown>) =>
      promise.then(
        () => null,
        (error: unknown) => (isApiError(error) ? [error.code, error.field] : error),
      );
    expect(await refusal(client.mailPost({ project, body: " " }))).toEqual(["E_VALIDATION", "/body"]);
    expect(
      await refusal(client.mailPost({ project, body: "x", images: [{ data_base64: PNG, ext: "gif" as "png" }] })),
    ).toEqual(["E_VALIDATION", "/images/0/ext"]);
    expect(await refusal(client.mailPost({ project, thread_id: "01J00000000000000000000999", body: "x" }))).toEqual([
      "E_NOT_FOUND",
      "/thread_id",
    ]);
    const posted = await client.mailPost({ project, body: "Hi" });
    expect(
      await refusal(client.mailPost({ project, thread_id: posted.thread_id, subject: "No", body: "x" })),
    ).toEqual(["E_VALIDATION", "/subject"]);
    expect(
      await refusal(client.mailSetStatus({ project, thread_id: posted.thread_id, status: "done" as "open" })),
    ).toEqual(["E_VALIDATION", "/status"]);
  });
});

describe("mailbox in the test client", () => {
  it("derives the agent ack and the unread reply like the core", async () => {
    const client = new FakeClient();
    const project = Object.keys(client.snapshot.state.projects)[0]!;
    const posted = await client.mailPost({ project, body: "Check the header" });
    expect(client.calls.at(-1)?.command).toBe("mail_post");
    const state = client.snapshot.state.projects[project]!;
    const thread = state.mail![posted.thread_id]!;
    thread.messages[0]!.reactions = [{ emoji: "👍", actor: AGENT, at: "2026-02-10T13:00:00.000Z" }];
    settle(state);
    expect(thread.needs_agent_ack).toBe(false);
    expect(thread.acked_by?.[0]).toMatchObject({ emoji: "👍", agent_label: "Claude Code" });
    thread.messages.push({ id: "01J00000000000000000000778", author: AGENT, body: "Fixed", created_at: "2026-02-10T13:01:00.000Z" });
    settle(state);
    expect(thread.needs_human_read).toBe(true);
    expect(state.summary.mail_unread_replies).toBe(1);
    await client.mailReact({ project, thread_id: thread.id, message_id: "01J00000000000000000000778", emoji: "👍" });
    expect(thread.needs_human_read).toBe(false);
    client.mailError = new Error("offline");
    await expect(client.mailSetStatus({ project, thread_id: thread.id, status: "resolved" })).rejects.toThrow("offline");
  });
});
