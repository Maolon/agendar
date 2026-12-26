import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { MailComposer, type ComposedMail } from "../components/MailComposer";
import {
  clearAllMailDrafts,
  loadMailDraft,
  mailDraftKey,
  resetMailDraftMemoryForTest,
  saveMailDraft,
} from "../state/mailDrafts";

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
    expect(loadMailDraft(mailDraftKey("agendar"))).toBeNull();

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

  it("does not read or overwrite local drafts in edit mode (existing !== undefined)", async () => {
    const user = userEvent.setup();
    saveMailDraft(mailDraftKey("agendar", "t1"), {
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
    expect(loadMailDraft(mailDraftKey("agendar", "t1"))?.body).toBe("saved reply draft");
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
