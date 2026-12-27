import type { Language } from "../i18n";

export interface PluginNoticeCopy {
  off: string;
  changed: string;
  verification: string;
  retry: string;
}

export const PLUGIN_NOTICES: Record<Language, PluginNoticeCopy> = {
  en: {
    off: "Agent plugin stopped; showing sprites.",
    changed: "Agent plugin updated; running the new version.",
    verification: "Agent plugin failed its check; showing sprites.",
    retry: "Try again",
  },
  "zh-Hans": {
    off: "agent 插件已停用，改用精灵图。",
    changed: "agent 插件已更新，正在运行新版本。",
    verification: "agent 插件校验未通过，改用精灵图。",
    retry: "重试",
  },
  "zh-Hant": {
    off: "agent 外掛已停用，改用精靈圖。",
    changed: "agent 外掛已更新，正在執行新版本。",
    verification: "agent 外掛驗證未通過，改用精靈圖。",
    retry: "重試",
  },
};

export type FallbackReason =
  | "none"
  | "older-host"
  | "platform"
  | "verification"
  | "changed"
  | "deadline"
  | "fatal"
  | "violation"
  | "parked"
  | "hang";

export function fallbackNotice(reason: FallbackReason, language: Language): string | null {
  const copy = PLUGIN_NOTICES[language];
  if (reason === "changed") return copy.changed;
  if (reason === "verification") return copy.verification;
  if (["deadline", "fatal", "violation", "parked", "hang"].includes(reason)) return copy.off;
  return null;
}
