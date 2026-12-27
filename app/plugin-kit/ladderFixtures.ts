import { DegradeLadder, type LadderTransition } from "../src/plugins/ladder";

export interface LadderFixtureResult {
  level: number;
  scale: number;
  parked: boolean;
  teardown: boolean;
  transitions: LadderTransition[];
  finalChangeAt: number;
}

export function runLadderFixture(latencyMs: number, durationMs = 60_000): LadderFixtureResult {
  const ladder = new DegradeLadder();
  const transitions: LadderTransition[] = [];
  let finalChangeAt = 0;
  for (let now = 0; now <= durationMs; now += 100) {
    const transition = ladder.observeLatency(now, latencyMs, 6, 1);
    if (transition) {
      transitions.push(transition);
      finalChangeAt = now;
    }
  }
  return {
    level: ladder.currentLevel,
    scale: ladder.currentScale,
    parked: ladder.isParked,
    teardown: ladder.isTeardown,
    transitions,
    finalChangeAt,
  };
}

export const LADDER_40MS = runLadderFixture(40);
export const LADDER_20MS = runLadderFixture(20);
