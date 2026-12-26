import type { Selection } from "../state/ui";

export type TransitionKind = "none" | "peer" | "drill-in" | "drill-out" | "tab";

export function viewTransitionKey(selection: Selection | null): string {
  if (selection === null) return "brief";
  switch (selection.kind) {
    case "project":
      return `project:${selection.id}`;
    case "need":
      return `need:${selection.id}`;
    case "settings":
      return "settings";
    case "resources": return "resources";
    case "inbox":
      return "inbox";
  }
}

function isNeed(selection: Selection | null): boolean {
  return selection !== null && selection.kind === "need";
}

export function classifyTransition(
  prev: Selection | null | undefined,
  next: Selection | null,
): TransitionKind {
  if (prev === undefined) return "none";
  if (viewTransitionKey(prev) === viewTransitionKey(next)) return "none";
  const from = isNeed(prev);
  const to = isNeed(next);
  if (to && !from) return "drill-in";
  if (from && !to) return "drill-out";
  return "peer";
}
