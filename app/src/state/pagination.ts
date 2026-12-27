export function nextLimit(limit: number, page: number, total: number): number {
  return Math.max(limit, Math.min(limit + page, total));
}

export function remaining(total: number, limit: number): number {
  return Math.max(0, total - limit);
}

export function nextStep(total: number, limit: number, page: number): number {
  return Math.min(page, remaining(total, limit));
}

export function headWindow<T>(items: readonly T[], limit: number): T[] {
  return items.slice(0, Math.max(0, limit));
}

export function limitToInclude(index: number, length: number, from: "head" | "tail"): number {
  if (index < 0 || index >= length) return 0;
  return from === "head" ? index + 1 : length - index;
}
