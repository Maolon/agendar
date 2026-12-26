import "fake-indexeddb/auto";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import { ChannelComposer } from "../components/ChannelComposer";
import { MailComposer, type ComposedMail } from "../components/MailComposer";
import {
  clearAllMailDrafts,
  loadMailDraft,
  mailDraftKey,
  resetMailDraftMemoryForTest,
  saveMailDraft,
} from "../state/mailDrafts";
import { FakeClient, makeSnapshot } from "./fixtures";
import { readDraftFiles, removeDraftFiles } from "../state/draftFiles";

const PNG_1X1 =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2ZkAAAAASUVORK5CYII=";

describe("local thread draft retention", () => {
  it("keeps typed body and attached images across unmount/remount and clears them on send", async () => {
    const user = userEvent.setup();
    const submitted: ComposedMail[] = [];
    const onSubmit = vi.fn(async (mail: ComposedMail) => {
      submitted.push(mail);
      return true;
    });

    const { unmount } = render(
      <MailComposer
        project="agendar"
        placeholder="Message #agendar…"
        submitLabel="Send"
        canMutate
        onSubmit={onSubmit}
      />,
    );

    const box = screen.getByRole("textbox", { name: "Message #agendar…" });
    await user.type(box, "half typed thought");

    const fileInput = document.querySelector('input[type="file"]') as HTMLInputElement;
    const pngBytes = Uint8Array.from(atob(PNG_1X1.split(",")[1]!), (c) => c.charCodeAt(0));
    const file = new File([pngBytes], "shot.png", { type: "image/png" });
    fireEvent.change(fileInput, { target: { files: [file] } });
    await waitFor(() => expect(document.querySelectorAll(".mc-thumb").length).toBe(1));

    unmount();
    cleanup();

    render(
      <MailComposer
        project="agendar"
        placeholder="Message #agendar…"
        submitLabel="Send"
        canMutate
        onSubmit={onSubmit}
      />,
    );

    expect(screen.getByRole("textbox", { name: "Message #agendar…" })).toHaveValue("half typed thought");
    expect(document.querySelectorAll(".mc-thumb").length).toBe(1);

    await user.click(screen.getByRole("button", { name: /Send/ }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(submitted[0]?.body).toBe("half typed thought");
    expect(submitted[0]?.images).toHaveLength(1);
    expect(loadMailDraft(mailDraftKey("", "agendar"))).toBeNull();

    cleanup();
    render(
      <MailComposer
        project="agendar"
        placeholder="Message #agendar…"
        submitLabel="Send"
        canMutate
        onSubmit={onSubmit}
      />,
    );
    expect(screen.getByRole("textbox", { name: "Message #agendar…" })).toHaveValue("");
    expect(document.querySelectorAll(".mc-thumb").length).toBe(0);
  });

  it("isolates reply drafts per thread and persists them across simulated app restart via localStorage", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn(async () => true);

    const view1 = render(
      <MailComposer
        project="agendar"
        threadId="thread-a"
        placeholder="Reply…"
        submitLabel="Reply"
        canMutate
        onSubmit={onSubmit}
      />,
    );
    await user.type(screen.getByRole("textbox", { name: "Reply…" }), "draft for A");
    view1.unmount();

    const view2 = render(
      <MailComposer
        project="agendar"
        threadId="thread-b"
        placeholder="Reply…"
        submitLabel="Reply"
        canMutate
        onSubmit={onSubmit}
      />,
    );
    expect(screen.getByRole("textbox", { name: "Reply…" })).toHaveValue("");
    await user.type(screen.getByRole("textbox", { name: "Reply…" }), "draft for B");
    view2.unmount();

    resetMailDraftMemoryForTest();

    render(
      <MailComposer
        project="agendar"
        threadId="thread-a"
        placeholder="Reply…"
        submitLabel="Reply"
        canMutate
        onSubmit={onSubmit}
      />,
    );
    expect(screen.getByRole("textbox", { name: "Reply…" })).toHaveValue("draft for A");
  });

  it("brings an attached file back after a restart and forgets it once sent", async () => {
    const user = userEvent.setup();
    const submitted: ComposedMail[] = [];
    const composer = (
      <MailComposer
        project="agendar"
        threadId="thread-file"
        placeholder="Reply…"
        submitLabel="Reply"
        canMutate
        onSubmit={async (mail) => {
          submitted.push(mail);
          return true;
        }}
      />
    );
    const key = mailDraftKey("", "agendar", "thread-file");
    const first = render(composer);
    await user.type(screen.getByRole("textbox", { name: "Reply…" }), "see the file");
    const input = document.querySelector('input[type="file"]') as HTMLInputElement;
    fireEvent.change(input, { target: { files: [new File(["%PDF-1.7"], "review.pdf", { type: "application/pdf" })] } });
    expect(await screen.findByText("review.pdf")).toBeInTheDocument();
    first.unmount();
    expect(await readDraftFiles(key)).toHaveLength(1);

    resetMailDraftMemoryForTest();
    render(composer);
    expect(await screen.findByText("review.pdf")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Reply/ }));
    await waitFor(() => expect(submitted).toHaveLength(1));
    expect(submitted[0]?.files).toEqual([{ name: "review.pdf", data_base64: btoa("%PDF-1.7") }]);
    expect(await readDraftFiles(key)).toEqual([]);
  });

  it("brings an all-channels draft back to the channel it was written for", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const composer = (project: string, channels: boolean) => (
      <ClientContext.Provider value={client}>
        <ChannelComposer
          snapshot={client.snapshot} project={project} canMutate onSent={() => undefined}
          {...(channels ? { channels: Object.values(client.snapshot.state.projects) } : {})}
        />
      </ClientContext.Provider>
    );
    const channel = () => screen.getByRole("button", { name: "Channel" });
    const first = render(composer("alpha", true));
    const initial = channel().textContent;
    await user.click(channel());
    await user.click(within(screen.getByRole("option", { name: /beta/i })).getByRole("button"));
    const chosen = channel().textContent;
    expect(chosen).not.toBe(initial);
    await user.type(screen.getByRole("textbox"), "for beta");
    first.unmount();
    resetMailDraftMemoryForTest();

    const second = render(composer("alpha", true));
    expect(screen.getByRole("textbox")).toHaveValue("for beta");
    expect(channel()).toHaveTextContent(chosen!);
    await user.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(client.calls.filter((call) => call.command === "mail_post")).toHaveLength(1));
    expect(client.calls.find((call) => call.command === "mail_post")?.request).toMatchObject({ project: "beta", body: "for beta" });
    second.unmount();

    const third = render(composer("alpha", true));
    expect(channel()).toHaveTextContent(initial!);
    third.unmount();

    const single = render(composer("alpha", false));
    const before = screen.getByRole("textbox").getAttribute("placeholder");
    single.rerender(composer("beta", false));
    expect(screen.getByRole("textbox").getAttribute("placeholder")).not.toBe(before);
  });

  it("takes no edits while a message is on its way", async () => {
    const user = userEvent.setup();
    let arrive: (sent: boolean) => void = () => undefined;
    const sent: ComposedMail[] = [];
    render(
      <MailComposer
        project="agendar" threadId="thread-slow" placeholder="Reply…" submitLabel="Reply" canMutate
        onSubmit={(mail) => {
          sent.push(mail);
          return new Promise<boolean>((resolve) => {
            arrive = resolve;
          });
        }}
      />,
    );
    const box = screen.getByRole("textbox", { name: "Reply…" });
    await user.type(box, "first");
    await user.click(screen.getByRole("button", { name: /Reply/ }));
    await waitFor(() => expect(sent).toHaveLength(1));
    await user.type(box, " and more");
    fireEvent.change(screen.getByTestId("mail-file"), { target: { files: [new File(["x"], "late.pdf")] } });
    expect(box).toHaveValue("first");
    expect(box).toHaveAttribute("readonly");
    expect(screen.queryByText("late.pdf")).toBeNull();
    arrive(true);
    await waitFor(() => expect(box).toHaveValue(""));
    expect(box).not.toHaveAttribute("readonly");
    await user.type(box, "next");
    expect(box).toHaveValue("next");
  });

  it("never clears another thread opened while a message was on its way", async () => {
    const user = userEvent.setup();
    let arrive: (sent: boolean) => void = () => undefined;
    const composer = (threadId: string) => (
      <MailComposer
        project="agendar" threadId={threadId} placeholder="Reply…" submitLabel="Reply" canMutate
        onSubmit={() => new Promise<boolean>((resolve) => {
          arrive = resolve;
        })}
      />
    );
    saveMailDraft(mailDraftKey("", "agendar", "thread-other"), {
      body: "kept", drafts: [], reportIds: [], threadRefs: [], handoff: null,
    });
    const view = render(composer("thread-sent"));
    const box = screen.getByRole("textbox", { name: "Reply…" });
    await user.type(box, "going");
    await user.click(screen.getByRole("button", { name: /Reply/ }));
    view.rerender(composer("thread-other"));
    expect(box).toHaveValue("kept");
    arrive(true);
    await waitFor(() => expect(box).not.toHaveAttribute("readonly"));
    expect(box).toHaveValue("kept");
    expect(loadMailDraft(mailDraftKey("", "agendar", "thread-sent"))).toBeNull();
  });

  it("never shows one Vault's draft in another, even in a composer left open", async () => {
    const user = userEvent.setup();
    const inVault = (vault: string) => {
      const snapshot = makeSnapshot();
      snapshot.local.vault_id = vault;
      return (
        <MailComposer
          project="agendar" threadId="thread-a" snapshot={snapshot} placeholder="Reply…" submitLabel="Reply" canMutate
          onSubmit={async () => true}
        />
      );
    };
    const view = render(inVault("v-work"));
    await user.type(screen.getByRole("textbox", { name: "Reply…" }), "for work only");
    view.rerender(inVault("v-home"));
    expect(screen.getByRole("textbox", { name: "Reply…" })).toHaveValue("");
    view.rerender(inVault("v-work"));
    expect(screen.getByRole("textbox", { name: "Reply…" })).toHaveValue("for work only");
  });

  it("names a file it cannot bring back instead of dropping it in silence", async () => {
    const key = mailDraftKey("", "agendar", "thread-lost");
    saveMailDraft(key, {
      body: "see the file", drafts: [], files: [new File(["x"], "gone.pdf")], reportIds: [], threadRefs: [], handoff: null,
    });
    await removeDraftFiles(key);
    resetMailDraftMemoryForTest();
    render(
      <MailComposer project="agendar" threadId="thread-lost" placeholder="Reply…" submitLabel="Reply" canMutate onSubmit={async () => true} />,
    );
    expect(await screen.findByText(/gone\.pdf/)).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Reply…" })).toHaveValue("see the file");
  });

  it("does not read or overwrite local drafts in edit mode (existing !== undefined)", async () => {
    const user = userEvent.setup();
    saveMailDraft(mailDraftKey("", "agendar", "t1"), {
      body: "saved reply draft",
      drafts: [],
      reportIds: [],
      threadRefs: [],
      handoff: null,
    });

    render(
      <MailComposer
        project="agendar"
        threadId="t1"
        initialBody="original message"
        existing={[]}
        placeholder="Edit…"
        submitLabel="Save"
        canMutate
        onSubmit={async () => true}
      />,
    );

    const box = screen.getByRole("textbox", { name: "Edit…" });
    expect(box).toHaveValue("original message");
    await user.type(box, " edited");
    expect(loadMailDraft(mailDraftKey("", "agendar", "t1"))?.body).toBe("saved reply draft");
  });

  it("degrades gracefully when localStorage throws QuotaExceededError while keeping images in memory", () => {
    clearAllMailDrafts();
    const setItemSpy = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("quota", "QuotaExceededError");
    });
    try {
      expect(() =>
        saveMailDraft("new:agendar", {
          body: "big shot",
          drafts: [{ id: "d1", original: PNG_1X1, dataUrl: PNG_1X1, ext: "png", shapes: [] }],
          reportIds: [],
          threadRefs: [],
          handoff: null,
        }),
      ).not.toThrow();
      const hit = loadMailDraft("new:agendar");
      expect(hit?.body).toBe("big shot");
      expect(hit?.drafts).toHaveLength(1);
    } finally {
      setItemSpy.mockRestore();
    }
  });
});
