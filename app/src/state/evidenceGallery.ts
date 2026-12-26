import type { DeliveryState, Demo, MailThreadState, PulseEvidence } from "../api/types";
import type { ViewerItem } from "../components/MediaViewer";
import { tx } from "../i18n";
import { demoAlt, demoBlob, thumbnailDemo } from "./delivery";

type ImageItem = Extract<ViewerItem, { kind: "image" }>;

export interface ThreadImageEntry {
  messageId: string;
  source: "artifact" | "attachment";
  ordinal: number;
  item: ImageItem;
}

export function threadImageItems(thread: MailThreadState): ThreadImageEntry[] {
  const entries: ThreadImageEntry[] = [];
  for (const message of thread.messages) {
    let ordinal = 0;
    for (const artifact of message.artifacts ?? []) {
      if (artifact.kind !== "evidence" || artifact.item.kind !== "image") continue;
      entries.push({
        messageId: message.id,
        source: "artifact",
        ordinal: ordinal++,
        item: { kind: "image", blob: artifact.item.blob, title: artifact.item.alt },
      });
    }
    (message.attachments ?? []).forEach((attachment, index) => {
      entries.push({
        messageId: message.id,
        source: "attachment",
        ordinal: index,
        item: {
          kind: "image",
          blob: attachment.blob,
          title: attachment.caption ?? tx("mb.image_n", { n: index + 1 }),
        },
      });
    });
  }
  return entries;
}

export function threadImageIndex(
  entries: ThreadImageEntry[],
  messageId: string,
  source: ThreadImageEntry["source"],
  ordinal: number,
): number {
  return entries.findIndex(
    (entry) => entry.messageId === messageId && entry.source === source && entry.ordinal === ordinal,
  );
}

export function evidenceImageItems(evidence: PulseEvidence[]): ImageItem[] {
  return evidence.flatMap((piece): ImageItem[] =>
    piece.kind === "image" ? [{ kind: "image", blob: piece.blob, title: piece.alt }] : [],
  );
}

export function isViewableDemo(demo: Demo): boolean {
  return demo.kind === "screenshot" || demo.kind === "cli_transcript" || demo.kind === "diff";
}

export function demoViewerItem(delivery: DeliveryState, demo: Demo): ViewerItem {
  if (demo.kind === "screenshot") return { kind: "image", blob: demoBlob(demo), title: demoAlt(demo) };
  if (demo.kind === "diff") return { kind: "diff", demo, title: `${delivery.name} · ${tx("mv.diff")}` };
  return { kind: "text", blob: demoBlob(demo), title: `${delivery.name} · ${tx("mv.transcript")}` };
}

export function deliveriesGallery(deliveries: DeliveryState[]): { items: ViewerItem[]; starts: Map<string, number> } {
  const items: ViewerItem[] = [];
  const starts = new Map<string, number>();
  for (const delivery of deliveries) {
    const thumb = thumbnailDemo(delivery);
    for (const demo of delivery.demos) {
      if (!isViewableDemo(demo)) continue;
      if (demo === thumb) starts.set(delivery.id, items.length);
      items.push(demoViewerItem(delivery, demo));
    }
  }
  return { items, starts };
}
