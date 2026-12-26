import { tx } from "../i18n";
import type {
  DecisionCard,
  DecisionOption,
  DecisionState,
  EtaRange,
  Guard,
  Reversibility,
  TimeRange,
} from "./types";

const RISK_ORDER: Record<Reversibility, number> = { easy: 0, costly: 1, irreversible: 2 };
const RISK_NAMES: Reversibility[] = ["easy", "costly", "irreversible"];

export function formatHostTag(host: string): string {
  return /^h-[0-9a-z]{16,}$/i.test(host) ? `host · ${host.slice(-4)}` : host;
}

export function scalarLength(text: string): number {
  return [...text].length;
}

export function trimmedScalarLength(text: string): number {
  return scalarLength(text.trim());
}

export function cardRisk(card: DecisionCard): Reversibility {
  let worst = RISK_ORDER[card.reversibility];
  for (const option of card.options) worst = Math.max(worst, RISK_ORDER[option.reversibility]);
  if (card.external || card.options.some((option) => option.external)) {
    worst = Math.max(worst, RISK_ORDER.irreversible);
  }
  return RISK_NAMES[worst] ?? "easy";
}

export function guardFor(risk: Reversibility): Guard {
  return risk === "easy" ? "easy" : risk === "costly" ? "choose" : "confirm";
}

export function optionById(card: DecisionCard, id: string | undefined): DecisionOption | undefined {
  if (!id) return undefined;
  return card.options.find((option) => option.id === id);
}

export function isRecommendation(card: DecisionCard, optionId: string | undefined): boolean {
  return optionId === card.recommended.option;
}

export function decisionGuard(decision: DecisionState): Guard {
  if (decision.guard) return decision.guard;
  const risk = cardRisk(decision.card);
  if (risk !== "easy") return guardFor(risk);
  const confidence = decision.card.recommended.confidence;
  return confidence === "med" || confidence === "high" ? "easy" : "choose";
}

export function isEasyRecommendation(decision: DecisionState | undefined): boolean {
  if (!decision || decision.lifecycle !== "open") return false;
  if (decision.superseded_by || decision.withdrawn_by || decision.effective_receipt) return false;
  const confidence = decision.card.recommended.confidence;
  if (confidence !== "med" && confidence !== "high") return false;
  return decisionGuard(decision) === "easy";
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

function diffMs(from: string, now: string): number {
  const start = Date.parse(from);
  const end = Date.parse(now);
  if (Number.isNaN(start) || Number.isNaN(end)) return 0;
  return end - start;
}

export function formatAgo(from: string | undefined, now: string): string {
  const age = formatAge(from, now);
  if (!age || age === tx("time.just_now") || age.endsWith(tx("time.ago", { age: "" }).trim())) return age;
  return tx("time.ago", { age });
}

export function formatAge(from: string | undefined, now: string): string {
  if (!from) return "";
  const delta = Math.max(0, diffMs(from, now));
  if (delta < MINUTE) return tx("time.just_now");
  if (delta < HOUR) return tx("time.min", { n: Math.floor(delta / MINUTE) });
  if (delta < DAY) {
    const hours = Math.floor(delta / HOUR);
    const minutes = Math.floor((delta - hours * HOUR) / MINUTE);
    return minutes > 0 ? tx("time.hour_min", { h: hours, m: minutes }) : tx("time.hour", { n: hours });
  }
  const days = Math.floor(delta / DAY);
  if (days < 7) return tx("time.day", { n: days });
  return tx("time.week_ago", { n: Math.floor(days / 7) });
}

export function formatRemaining(until: string | undefined, now: string): string {
  if (!until) return "";
  const delta = diffMs(now, until);
  if (Number.isNaN(delta) || delta <= 0) return tx("time.due");
  const hours = Math.floor(delta / HOUR);
  const minutes = Math.floor((delta - hours * HOUR) / MINUTE);
  if (hours > 0) return tx("time.hour_min", { h: hours, m: minutes });
  const seconds = Math.max(1, Math.floor(delta / 1000));
  return minutes > 0 ? tx("time.min", { n: minutes }) : tx("time.sec", { n: seconds });
}

function clock(date: Date): string {
  return new Intl.DateTimeFormat(undefined, {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }).format(date);
}

export function formatClockTime(value: string | undefined): string {
  if (!value) return "";
  const parsed = Date.parse(value);
  if (Number.isNaN(parsed)) return "";
  return clock(new Date(parsed));
}

export function formatDayClock(value: string, now: Date = new Date()): string {
  const parsed = Date.parse(value);
  if (Number.isNaN(parsed)) return "";
  const date = new Date(parsed);
  if (date.toDateString() === now.toDateString()) return clock(date);
  return new Intl.DateTimeFormat(undefined, {
    weekday: "short",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }).format(date);
}

export function formatFinishWindow(range: TimeRange | undefined, now?: string): string {
  if (!range) return "";
  const earliest = formatClockTime(range.earliest);
  const latest = formatClockTime(range.latest);
  if (!earliest || !latest) return "";
  if (now !== undefined && earliest !== latest) {
    const at = Date.parse(now);
    if (Date.parse(range.earliest) <= at && at < Date.parse(range.latest)) return tx("eta.by", { t: latest });
  }
  return earliest === latest ? `~${earliest}` : `~${earliest}–${latest}`;
}

export function formatEtaFinish(eta: EtaRange | undefined, anchor: string): string {
  if (!eta) return "";
  const base = Date.parse(anchor);
  if (Number.isNaN(base)) return "";
  const earliest = new Date(base + eta.min_s * 1000);
  const latest = new Date(base + eta.max_s * 1000);
  const earliestLabel = clock(earliest);
  const latestLabel = clock(latest);
  if (earliestLabel === latestLabel) return `~${earliestLabel}`;
  return `~${earliestLabel}–${latestLabel}`;
}

export function newRequestId(): string {
  const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  let remain = Date.now();
  const chars: string[] = new Array<string>(10);
  for (let index = 9; index >= 0; index -= 1) {
    chars[index] = alphabet[remain % 32] ?? "0";
    remain = Math.floor(remain / 32);
  }
  chars[0] = alphabet[(chars[0] ? alphabet.indexOf(chars[0]) : 0) % 8] ?? "0";
  const bytes = new Uint8Array(16);
  if (globalThis.crypto?.getRandomValues) globalThis.crypto.getRandomValues(bytes);
  else
    for (let index = 0; index < bytes.length; index += 1)
      bytes[index] = Math.floor(Math.random() * 256);
  for (const byte of bytes) chars.push(alphabet[byte % 32] ?? "0");
  return chars.join("").slice(0, 26);
}

export function formatWorkRange([low, high]: [number, number]): string {
  const minutes = (ms: number) => Math.max(1, Math.round(ms / MINUTE));
  const hours = (ms: number) => Math.max(0.5, Math.round((ms / HOUR) * 2) / 2);
  if (high < HOUR) {
    const [a, b] = [minutes(low), minutes(high)];
    return a === b ? `about ${a} min` : `${a}–${b} min`;
  }
  const [a, b] = [hours(low), hours(high)];
  return a === b ? `about ${a}h` : `${a}–${b}h`;
}

export const OWN_OPTION = "own";
export const OWN_ANSWER_MAX = 600;

export function ownOption(card: DecisionCard, text: string): DecisionOption {
  return {
    id: OWN_OPTION,
    label: tx("fmt.own"),
    consequence: text,
    reversibility: card.reversibility,
    external: card.external,
    icon: "user",
  };
}

export function formatBytes(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = Math.max(0, bytes);
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const digits = unit === 0 || value >= 100 || (unit === 1 && value >= 10) ? 0 : 1;
  return `${value.toFixed(digits)} ${units[unit]}`;
}
