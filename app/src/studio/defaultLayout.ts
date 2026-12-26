import type { FurnitureDef, FurnitureSlot, StudioLayout } from "../api/types";

const workSeat: FurnitureSlot = {
  id: "seat",
  kind: "sit",
  at: [1, 1],
  facing: "up",
  pose: "sit_work",
  fallback: "seat_sink",
  actions: ["work", "wait"],
  approach: [1, 2],
  seat_z: 1.5,
  seat_drop: 0.08,
};

function sofaSeat(id: string, x: number): FurnitureSlot {
  return {
    id,
    kind: "sit",
    at: [x, 0],
    facing: "down",
    pose: "sit_front",
    fallback: "stand",
    actions: ["idle", "chat"],
    approach: [x, 1],
    seat_z: 0.6,
    seat_drop: 0.15,
  };
}

function benchSeat(id: string, x: number): FurnitureSlot {
  return {
    id,
    kind: "sit",
    at: [x, 0],
    facing: "down",
    pose: "sit_front",
    fallback: "stand",
    actions: ["gaze", "idle"],
    approach: [x, 1],
    seat_z: 0.6,
    seat_drop: 0.15,
  };
}

function stand(
  id: string,
  at: [number, number],
  facing: FurnitureSlot["facing"],
  pose: FurnitureSlot["pose"],
  actions: FurnitureSlot["actions"],
  dwell?: [number, number],
): FurnitureSlot {
  return { id, kind: "stand", at, facing, pose, actions, approach: at, ...(dwell ? { dwell } : {}) };
}

const FURNITURE: Record<string, FurnitureDef> = {
  workstation: {
    mount: "floor",
    cells: ["XXX", "#S#"],
    parts: [
      { prop: "desk", origin: [1.5, 1.0], sort_z: 1.0, screen: [0.3, 0.1, 0.4, 0.28] },
      { prop: "chair_seat", origin: [1.5, 2.0], sort_z: 1.2 },
      { prop: "chair_back", origin: [1.5, 2.0], sort_z: 1.9 },
    ],
    slots: [workSeat],
  },
  sofa: {
    mount: "floor",
    cells: ["SSS"],
    parts: [
      { prop: "sofa_back", origin: [1.5, 1.0], sort_z: 0.3 },
      { prop: "sofa_front", origin: [1.5, 1.0], sort_z: 0.9 },
    ],
    slots: [sofaSeat("sit_l", 0), sofaSeat("sit_c", 1), sofaSeat("sit_r", 2)],
  },
  tea_counter: {
    mount: "floor",
    cells: ["XXX"],
    parts: [{ prop: "tea_counter", origin: [1.5, 1.0], sort_z: 1.0 }],
    slots: [
      stand("sip_l", [0, 1], "down", "tea_sip", ["tea"], [15, 25]),
      stand("sip_r", [2, 1], "down", "tea_sip", ["tea"], [15, 25]),
    ],
  },
  bookshelf: {
    mount: "floor",
    cells: ["XX"],
    parts: [{ prop: "bookshelf", origin: [1.0, 1.0], sort_z: 1.0 }],
    slots: [
      stand("browse_l", [0, 1], "up", "browse", ["browse", "idle"], [18, 32]),
      stand("browse_r", [1, 1], "up", "browse", ["browse", "idle"], [18, 32]),
    ],
  },
  collab_table: {
    mount: "floor",
    cells: [".XXXX.", "SXXXXS", "..SS.."],
    parts: [
      { prop: "stool", origin: [0.46, 1.82], sort_z: 1.65 },
      { prop: "collab_table", origin: [3.0, 2.05], sort_z: 2.05 },
      { prop: "stool", origin: [5.54, 1.82], sort_z: 1.65 },
      { prop: "chair_seat", origin: [2.5, 3.0], sort_z: 2.2 },
      { prop: "chair_back", origin: [2.5, 3.0], sort_z: 2.9 },
      { prop: "chair_seat", origin: [3.5, 3.0], sort_z: 2.2 },
      { prop: "chair_back", origin: [3.5, 3.0], sort_z: 2.9 },
    ],
    slots: [
      stand("north_l", [2, -1], "down", "tea_sip", ["chat", "idle"], [18, 30]),
      stand("north_r", [3, -1], "down", "tea_sip", ["chat", "idle"], [18, 30]),
      {
        id: "south_l",
        kind: "sit",
        at: [2, 2],
        facing: "up",
        pose: "sit_front",
        fallback: "stand",
        actions: ["chat", "idle"],
        approach: [2, 3],
        seat_z: 2.5,
        seat_drop: 0.08,
        dwell: [18, 30],
      },
      {
        id: "south_r",
        kind: "sit",
        at: [3, 2],
        facing: "up",
        pose: "sit_front",
        fallback: "stand",
        actions: ["chat"],
        approach: [3, 3],
        seat_z: 2.5,
        seat_drop: 0.08,
        dwell: [18, 30],
      },
      {
        id: "west",
        kind: "sit",
        at: [0, 1],
        facing: "right",
        pose: "sit_front",
        fallback: "stand",
        actions: ["chat", "idle"],
        approach: [-1, 1],
        seat_z: 1.85,
        seat_drop: 0.02,
        dwell: [18, 30],
      },
      {
        id: "east",
        kind: "sit",
        at: [5, 1],
        facing: "left",
        pose: "sit_front",
        fallback: "stand",
        actions: ["chat", "idle"],
        approach: [6, 1],
        seat_z: 1.85,
        seat_drop: 0.02,
        dwell: [18, 30],
      },
    ],
  },
  stargaze_window: {
    mount: "fixture",
    cells: [],
    slots: [stand("gaze", [1, 1], "up", "gaze", ["gaze", "idle"], [20, 40])],
  },
  window_bench: {
    mount: "floor",
    cells: ["SS"],
    parts: [{ prop: "window_bench", origin: [1.0, 1.0], sort_z: 0.9 }],
    slots: [benchSeat("bench_l", 0), benchSeat("bench_r", 1)],
  },
  trophy_stand: {
    mount: "floor",
    cells: ["X"],
    parts: [{ prop: "trophy_stand", origin: [0.5, 1.0], sort_z: 1.0 }],
    slots: [stand("admire", [0, 1], "up", "browse", ["browse", "idle"], [12, 22])],
  },
  plant: {
    mount: "floor",
    cells: ["X"],
    parts: [{ prop: "plant", origin: [0.5, 1.0], sort_z: 1.0 }],
  },
  star_lamp: {
    mount: "floor",
    cells: ["X"],
    parts: [{ prop: "star_lamp", origin: [0.5, 1.0], sort_z: 1.0 }],
  },
  rug: {
    mount: "fixture",
    cells: [],
    parts: [{ prop: "rug", origin: [2.5, 1.5], sort_z: 0 }],
  },
};

export const DEFAULT_SALON_LAYOUT: StudioLayout = {
  version: 1,
  grid: { cols: 16, rows: 20, spawn: [8, 18] },
  furniture: FURNITURE,
  placements: [
    { id: "bookshelf", type: "bookshelf", at: [0, 0] },
    { id: "bench", type: "window_bench", at: [7, 0] },
    { id: "win_r", type: "stargaze_window", at: [7, 0] },
    { id: "lamp", type: "star_lamp", at: [15, 0] },
    { id: "ws_0", type: "workstation", at: [1, 3], binding: { kind: "workstation", order: 0 } },
    { id: "ws_1", type: "workstation", at: [4, 3], binding: { kind: "workstation", order: 1 } },
    { id: "ws_2", type: "workstation", at: [9, 3], binding: { kind: "workstation", order: 2 } },
    { id: "ws_3", type: "workstation", at: [12, 3], binding: { kind: "workstation", order: 3 } },
    { id: "trophy", type: "trophy_stand", at: [0, 6], unlock: { milestones_done: 1 } },
    { id: "tea", type: "tea_counter", at: [12, 10] },
    { id: "sofa", type: "sofa", at: [1, 10] },
    { id: "rug", type: "rug", at: [0, 11] },
    { id: "collab", type: "collab_table", at: [5, 12] },
    {
      id: "ws_4",
      type: "workstation",
      at: [3, 16],
      binding: { kind: "workstation", order: 4 },
      unlock: { seats_needed: 5 },
    },
    {
      id: "ws_5",
      type: "workstation",
      at: [10, 16],
      binding: { kind: "workstation", order: 5 },
      unlock: { seats_needed: 6 },
    },
    { id: "plant_1", type: "plant", at: [0, 17] },
    { id: "plant_2", type: "plant", at: [15, 17], unlock: { milestones_done: 3 } },
  ],
};

export const SALON_PROP_KEYS: readonly string[] = [
  "desk",
  "chair_seat",
  "chair_back",
  "sofa_back",
  "sofa_front",
  "tea_counter",
  "bookshelf",
  "collab_table",
  "stool",
  "star_lamp",
  "plant",
  "trophy_stand",
  "rug",
  "window_bench",
];
