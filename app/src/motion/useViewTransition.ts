import { useState } from "react";
import type { Selection } from "../state/ui";
import { classifyTransition, viewTransitionKey, type TransitionKind } from "./grammar";

export function useViewTransition(selection: Selection | null): { key: string; kind: TransitionKind } {
  const key = viewTransitionKey(selection);
  const [stage, setStage] = useState<{ key: string; selection: Selection | null; kind: TransitionKind }>(
    () => ({ key, selection, kind: classifyTransition(undefined, selection) }),
  );
  if (stage.key !== key) {
    const next = { key, selection, kind: classifyTransition(stage.selection, selection) };
    setStage(next);
    return { key, kind: next.kind };
  }
  return { key: stage.key, kind: stage.kind };
}
