import type { SkinId, ThemePack } from "../api/types";
import type { MessageKey } from "../i18n/messages";

export const BUILT_IN_SKINS: readonly { id: Exclude<SkinId, `pack:${string}`>; label: MessageKey }[] = [
  { id: "calm", label: "skin.calm" },
  { id: "cozy-studio", label: "skin.cozy_studio" },
  { id: "warm-paper", label: "skin.warm_paper" },
];

export const STUDIO_CHROME_TOKEN_KEYS: readonly string[] = [
  "--st-wood-hi",
  "--st-wood",
  "--st-wood-lo",
  "--st-brass-hi",
  "--st-brass",
  "--st-brass-lo",
  "--st-enamel",
  "--st-enamel-lo",
  "--st-ink",
  "--st-led-work",
  "--st-led-need",
  "--st-led-mail",
  "--st-led-idle",
  "--st-spotlight",
];

export const ALLOWED_THEME_TOKEN_KEYS: readonly string[] = [
  "--page",
  "--win",
  "--side",
  "--fg",
  "--fg2",
  "--fg3",
  "--line",
  "--fill",
  "--sel",
  "--tile",
  "--amber",
  "--amber-ink",
  "--red",
  "--green",
  "--blue",
  "--on-accent",
  "--term",
  "--term-fg",
  "--term-dim",
  "--thumb-a",
  "--thumb-b",
  "--thumb-c",
  ...STUDIO_CHROME_TOKEN_KEYS,
];

const ALLOWED = new Set(ALLOWED_THEME_TOKEN_KEYS);
const MAX_COLOR_CHARS = 64;
const FORBIDDEN = ["url(", "@import", ";", "{", "}", "expression", "<", ">", "\\", '"', "'"];
const NUMBER = /^[+-]?(\d+(\.\d*)?|\.\d+)%?$/;
const HEX = /^#([0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const FUNCTION = /^(rgb|rgba|hsl|hsla)\(([^()]*)\)$/i;

export function isSafeCssColor(value: string): boolean {
  if (typeof value !== "string" || value.length === 0 || value.length > MAX_COLOR_CHARS) return false;
  const lower = value.toLowerCase();
  if (FORBIDDEN.some((bad) => lower.includes(bad))) return false;
  if ([...value].some((char) => char.charCodeAt(0) < 0x20 || char.charCodeAt(0) === 0x7f)) return false;
  if (value.startsWith("#")) return HEX.test(value);
  const match = FUNCTION.exec(value);
  if (!match) return false;
  const pieces = (match[2] ?? "").split(/[,/ ]/).filter((piece) => piece.length > 0);
  return pieces.length >= 3 && pieces.length <= 4 && pieces.every((piece) => NUMBER.test(piece));
}

export function sanitizeThemeTokens(tokens: Record<string, string>): Record<string, string> {
  const safe: Record<string, string> = {};
  if (!tokens || typeof tokens !== "object") return safe;
  for (const [key, value] of Object.entries(tokens)) {
    if (ALLOWED.has(key) && typeof value === "string" && isSafeCssColor(value.trim())) safe[key] = value.trim();
  }
  return safe;
}

export function clearThemeTokenOverrides(root: HTMLElement, keys: Iterable<string> = ALLOWED_THEME_TOKEN_KEYS): void {
  for (const key of keys) {
    if (ALLOWED.has(key)) root.style.removeProperty(key);
  }
}

export function applySkinToDocument(
  root: HTMLElement,
  skin: string | undefined,
  packs: readonly ThemePack[] = [],
): string[] {
  const id = skin && skin.length > 0 ? skin : "calm";
  clearThemeTokenOverrides(root);
  if (id === "calm") delete root.dataset.skin;
  else root.dataset.skin = id;
  if (!id.startsWith("pack:")) return [];
  const pack = packs.find((candidate) => candidate.id === id);
  if (!pack) return [];
  const tokens = sanitizeThemeTokens(pack.tokens ?? {});
  for (const [key, value] of Object.entries(tokens)) root.style.setProperty(key, value);
  return Object.keys(tokens);
}

export function isPackSkin(skin: string | undefined): skin is `pack:${string}` {
  return typeof skin === "string" && skin.startsWith("pack:");
}
