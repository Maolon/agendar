import { useCallback, useState } from "react";
import { readChoice, writeText, type LocalKey } from "../state/localStore";

export function useStoredFilter<T extends string>(key: LocalKey, allowed: readonly T[], fallback: T): [T, (next: T) => void] {
  const [value, setValue] = useState<T>(() => readChoice(key, allowed, fallback));
  const set = useCallback(
    (next: T) => {
      setValue(next);
      writeText(key, next);
    },
    [key],
  );
  return [value, set];
}
