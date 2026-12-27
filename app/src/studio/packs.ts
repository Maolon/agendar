import type { StudioPackId, ThemePack } from "../api/types";
import { sanitizeThemeTokens, STUDIO_CHROME_TOKEN_KEYS } from "../state/themes";
import { CANONICAL_CHARACTERS, isImageDataUrl } from "./sprites";

function sheetKeys(pack: ThemePack): string[] {
  return Object.entries(pack.sprites ?? {})
    .filter(([, url]) => isImageDataUrl(url))
    .map(([key]) => key);
}

export function hasSheets(pack: ThemePack): boolean {
  return Object.keys(pack.sprites ?? {}).length > 0 && sheetKeys(pack).length > 0;
}

export function bringsStudio(pack: ThemePack): boolean {
  return (
    Boolean(pack.room || pack.layout || pack.layout_errors?.length) ||
    hasSheets(pack) ||
    pack.plugins.length > 0 ||
    (pack.resolved_plugins?.length ?? 0) > 0
  );
}

export function studioPacks(packs: readonly ThemePack[] | null): ThemePack[] {
  return (packs ?? []).filter(bringsStudio);
}

export function resolveStudioPack(pref: StudioPackId | undefined, packs: readonly ThemePack[] | null): ThemePack | null {
  const available = studioPacks(packs);
  if (pref?.startsWith("pack:")) return available.find((p) => p.id === pref) ?? null;
  const withSheets = available.filter(hasSheets);
  const canonical = (p: ThemePack) => CANONICAL_CHARACTERS.some((key) => sheetKeys(p).includes(key));
  return withSheets.find((p) => p.layout) ?? withSheets.find(canonical) ?? withSheets[0] ?? available[0] ?? null;
}

export function studioChromeTokens(pack: ThemePack | null | undefined): Record<string, string> {
  if (!pack) return {};
  const safe = sanitizeThemeTokens(pack.tokens ?? {});
  const keys = new Set(STUDIO_CHROME_TOKEN_KEYS);
  return Object.fromEntries(Object.entries(safe).filter(([key]) => keys.has(key)));
}
