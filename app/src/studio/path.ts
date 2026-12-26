import { indexOf, inGrid, isFree, type Grid, type Tile } from "./grid";

export const STEP_COST = 1;
export const TURN_PENALTY = 0.25;

const DIRS: readonly Tile[] = [
  { x: 0, z: -1 },
  { x: 1, z: 0 },
  { x: 0, z: 1 },
  { x: -1, z: 0 },
];
const NO_DIR = 4;

export interface PathOptions {
  avoid?: ReadonlySet<number> | undefined;
}

function walkable(grid: Grid, x: number, z: number, avoid?: ReadonlySet<number>): boolean {
  return isFree(grid, x, z) && !avoid?.has(indexOf(grid, x, z));
}

interface Node {
  f: number;
  h: number;
  seq: number;
  state: number;
}

class Heap {
  private items: Node[] = [];
  get size(): number {
    return this.items.length;
  }
  private less(a: Node, b: Node): boolean {
    return a.f < b.f || (a.f === b.f && (a.h < b.h || (a.h === b.h && a.seq < b.seq)));
  }
  push(node: Node): void {
    const items = this.items;
    items.push(node);
    let i = items.length - 1;
    while (i > 0) {
      const parent = (i - 1) >> 1;
      if (!this.less(items[i] as Node, items[parent] as Node)) break;
      [items[i], items[parent]] = [items[parent] as Node, items[i] as Node];
      i = parent;
    }
  }
  pop(): Node | undefined {
    const items = this.items;
    const top = items[0];
    const last = items.pop();
    if (items.length > 0 && last) {
      items[0] = last;
      let i = 0;
      for (;;) {
        const l = 2 * i + 1;
        const r = l + 1;
        let best = i;
        if (l < items.length && this.less(items[l] as Node, items[best] as Node)) best = l;
        if (r < items.length && this.less(items[r] as Node, items[best] as Node)) best = r;
        if (best === i) break;
        [items[i], items[best]] = [items[best] as Node, items[i] as Node];
        i = best;
      }
    }
    return top;
  }
}

export function findPath(grid: Grid, from: Tile, to: Tile, options: PathOptions = {}): Tile[] | null {
  const avoid = options.avoid;
  if (!inGrid(grid, from.x, from.z) || !walkable(grid, to.x, to.z, avoid)) return null;
  if (from.x === to.x && from.z === to.z) return [];
  const cells = grid.cols * grid.rows;
  const best = new Float64Array(cells * 5).fill(Number.POSITIVE_INFINITY);
  const prev = new Int32Array(cells * 5).fill(-1);
  const closed = new Uint8Array(cells * 5);
  const heuristic = (x: number, z: number) => Math.abs(x - to.x) + Math.abs(z - to.z);
  const heap = new Heap();
  let seq = 0;
  const start = indexOf(grid, from.x, from.z) * 5 + NO_DIR;
  best[start] = 0;
  heap.push({ f: heuristic(from.x, from.z), h: heuristic(from.x, from.z), seq: seq++, state: start });
  while (heap.size > 0) {
    const node = heap.pop() as Node;
    if (closed[node.state]) continue;
    closed[node.state] = 1;
    const tile = Math.floor(node.state / 5);
    const dir = node.state % 5;
    const x = tile % grid.cols;
    const z = Math.floor(tile / grid.cols);
    if (x === to.x && z === to.z) {
      const path: Tile[] = [];
      for (let at = node.state; at !== start && at >= 0; at = prev[at] as number) {
        const t = Math.floor(at / 5);
        path.push({ x: t % grid.cols, z: Math.floor(t / grid.cols) });
      }
      return path.reverse();
    }
    const g = best[node.state] as number;
    for (let d = 0; d < 4; d += 1) {
      const step = DIRS[d] as Tile;
      const nx = x + step.x;
      const nz = z + step.z;
      if (!walkable(grid, nx, nz, avoid)) continue;
      const next = indexOf(grid, nx, nz) * 5 + d;
      if (closed[next]) continue;
      const cost = g + STEP_COST + (dir !== NO_DIR && dir !== d ? TURN_PENALTY : 0);
      if (cost >= (best[next] as number)) continue;
      best[next] = cost;
      prev[next] = node.state;
      const h = heuristic(nx, nz);
      heap.push({ f: cost + h, h, seq: seq++, state: next });
    }
  }
  return null;
}

export function nearestReachable(grid: Grid, from: Tile, to: Tile, options: PathOptions = {}): Tile | null {
  if (!inGrid(grid, from.x, from.z)) return null;
  const avoid = options.avoid;
  const seen = new Uint8Array(grid.cols * grid.rows);
  const startIdx = indexOf(grid, from.x, from.z);
  seen[startIdx] = 1;
  const queue: number[] = [startIdx];
  let bestTile: Tile | null = walkable(grid, from.x, from.z, avoid) ? { ...from } : null;
  let bestScore = bestTile ? Math.abs(from.x - to.x) + Math.abs(from.z - to.z) : Number.POSITIVE_INFINITY;
  for (let head = 0; head < queue.length; head += 1) {
    const cur = queue[head] as number;
    const x = cur % grid.cols;
    const z = Math.floor(cur / grid.cols);
    for (const step of DIRS) {
      const nx = x + step.x;
      const nz = z + step.z;
      if (!walkable(grid, nx, nz, avoid)) continue;
      const n = indexOf(grid, nx, nz);
      if (seen[n]) continue;
      seen[n] = 1;
      queue.push(n);
      const score = Math.abs(nx - to.x) + Math.abs(nz - to.z);
      if (score < bestScore) {
        bestScore = score;
        bestTile = { x: nx, z: nz };
      }
    }
  }
  return bestTile;
}

export interface Route {
  path: Tile[];
  reached: boolean;
}

function devWarn(message: string): void {
  try {
    if (import.meta.env?.DEV && import.meta.env.MODE !== "test") console.warn(message);
  } catch {
  }
}

export function planRoute(grid: Grid, from: Tile, to: Tile, options: PathOptions = {}): Route {
  const direct = findPath(grid, from, to, options);
  if (direct) return { path: direct, reached: true };
  const near = nearestReachable(grid, from, to, options);
  devWarn(`[studio] no path from (${from.x},${from.z}) to (${to.x},${to.z}); using the nearest reachable tile.`);
  if (!near) return { path: [], reached: false };
  return { path: findPath(grid, from, near, options) ?? [], reached: false };
}

export function isFourConnected(from: Tile, path: readonly Tile[]): boolean {
  let cur = from;
  for (const next of path) {
    if (Math.abs(next.x - cur.x) + Math.abs(next.z - cur.z) !== 1) return false;
    cur = next;
  }
  return true;
}
