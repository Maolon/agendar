import { createContext, useContext } from "react";
import type { NeedsYouItem, Snapshot } from "../api/types";
import { isActiveNeed, isFoldedNeed } from "./claim";

export type SnoozeChoice = "hour" | "tomorrow" | "week";

export const SNOOZE_CHOICES: readonly SnoozeChoice[] = ["hour", "tomorrow", "week"];

export function snoozedUntil(snapshot: Snapshot, id: string): string | null {
  const until = snapshot.needs.find((item) => item.id === id)?.snoozed_until;
  if (!until) return null;
  return Date.parse(until) > Date.parse(snapshot.state.evaluated_at) ? until : null;
}

export function isDismissed(snapshot: Snapshot, id: string): boolean {
  return snapshot.preferences.dismissed?.includes(id) ?? false;
}

export function isHidden(snapshot: Snapshot, id: string): boolean {
  return isDismissed(snapshot, id) || snoozedUntil(snapshot, id) !== null;
}

export function activeNeeds(snapshot: Snapshot): NeedsYouItem[] {
  return snapshot.needs.filter((item) => isActiveNeed(item) && !isHidden(snapshot, item.id));
}

export function snoozedNeeds(snapshot: Snapshot): NeedsYouItem[] {
  return snapshot.needs.filter(
    (item) => isActiveNeed(item) && !isDismissed(snapshot, item.id) && snoozedUntil(snapshot, item.id) !== null,
  );
}

export function closedStepNeeds(snapshot: Snapshot): NeedsYouItem[] {
  return snapshot.needs.filter((item) => isFoldedNeed(item) && !isHidden(snapshot, item.id));
}

export function snoozeEnd(choice: SnoozeChoice, now: Date = new Date()): string {
  if (choice === "hour") return new Date(now.getTime() + 60 * 60 * 1000).toISOString();
  if (choice === "week") return new Date(now.getTime() + 7 * 24 * 60 * 60 * 1000 - 60 * 1000).toISOString();
  const next = new Date(now);
  next.setDate(next.getDate() + 1);
  next.setHours(9, 0, 0, 0);
  return next.toISOString();
}

export interface SnoozeOffer {
  choice: SnoozeChoice;
  until: string;
  cut: boolean;
}

export function snoozeOffers(limit: string | undefined, now: Date = new Date()): SnoozeOffer[] {
  const offers: SnoozeOffer[] = [];
  for (const choice of SNOOZE_CHOICES) {
    const until = snoozeEnd(choice, now);
    if (!limit || Date.parse(until) <= Date.parse(limit)) {
      offers.push({ choice, until, cut: false });
      continue;
    }
    if (Date.parse(limit) > now.getTime()) offers.push({ choice, until: limit, cut: true });
    break;
  }
  return offers;
}

export interface SnoozeApi {
  until: (id: string) => string | null;
  offers: (id: string) => SnoozeOffer[];
  open: string | null;
  setOpen: (id: string | null) => void;
  snooze: (id: string, offer: SnoozeOffer) => Promise<void>;
  restore: (id: string) => Promise<void>;
  dismissed: (id: string) => boolean;
  dismiss: (id: string) => Promise<void>;
}

export const SnoozeContext = createContext<SnoozeApi | null>(null);

export function useSnooze(): SnoozeApi | null {
  return useContext(SnoozeContext);
}
