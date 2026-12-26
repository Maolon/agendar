export type Sha256Hex = string;

export type SlotId = "studio.actors" | "studio.room" | "studio.fx" | "studio.props";

export type Capability = "webgl2" | "wasm";

export interface PluginManifest {
  id: string;
  version: string;
  api: 1;
  slots: Partial<Record<SlotId, number>> & Record<string, number>;
  entry: string;
  files: Record<string, Sha256Hex>;
  capabilities?: Capability[];
  name?: string;
  built_by?: string;
}

export interface ThemeAttach {
  plugin: string;
  slot: SlotId;
  assets?: Record<string, Sha256Hex>;
}

export interface ThemePluginFields {
  plugins?: PluginManifest[];
  attach?: ThemeAttach[];
}

export interface StandalonePluginPack {
  format: "agendar-plugin-pack/1";
  plugin: PluginManifest;
}

export type Platform = "macos" | "windows" | "linux";
export type Posture = "stand" | "sit";
export type Facing = "up" | "down" | "left" | "right";
export type Lighting = "day" | "night";
export type DegradeLevel = 0 | 1 | 2;
export type DegradeScale = 1 | 0.75 | 0.5;

export interface Viewport {
  cssW: number;
  cssH: number;
  dpr: number;
  stage: { s: number; ox: number; oy: number };
  viewLeft: number;
  viewRight: number;
}

export interface MountMessage {
  t: "mount";
  nonce: string;
}

export interface Hello {
  t: "hello";
  nonce: string;
  api: number[];
  slots: Record<string, number[]>;
  host: { version: string; platform: Platform };
  manifest: { id: string; version: string; api: number; slots: Record<string, number>; entry: string };
  grants: Capability[];
  files: Record<string, string>;
}

export interface Init {
  t: "init";
  slot: SlotId;
  major: number;
  viewport: Viewport;
  budget: { periodMs: number };
  rigKeys: string[];
  socketNames: string[];
  eventNames: string[];
  propNames: string[];
}

export interface ActorIn {
  id: string;
  rig: number;
  posture: Posture;
  facing: Facing;
  clip: string;
  clipMs: number;
  talking: boolean;
  still: boolean;
  feet: { x: number; y: number };
  figureH: number;
  sortKey: number;
  scale: number;
  motion: { vx: number; vy: number; ax: number; ay: number; walked: number };
  look: { mode: "idle" | "rest" | "target"; x?: number; y?: number };
  props: number[];
  seed: number;
}

export interface ActorsSlotInput {
  actors: ActorIn[];
}

export interface Tick {
  t: "tick";
  seq: number;
  epoch: number;
  timeMs: number;
  dtMs: number;
  viewport: Viewport;
  lighting: Lighting;
  still: boolean;
  slots: { "studio.actors"?: ActorsSlotInput } & Record<string, unknown>;
}

export type Control =
  | { t: "suspend" }
  | { t: "resume" }
  | { t: "dispose" }
  | { t: "degrade"; level: DegradeLevel; scale: DegradeScale };

export type HostToPlugin = Hello | Init | Tick | Control;

export interface BootMessage {
  hello: Hello;
  entryUrl: string;
  grants: Capability[];
}

export interface Ready {
  t: "ready";
  nonce: string;
  api: number;
  slots: Record<string, number>;
  plugin: { id: string; version: string };
}

export interface Inited {
  t: "inited";
  slot: SlotId;
  rigs: number[];
  sockets: number[];
  events: number[];
}

export type SocketOut = [socket: number, x: number, y: number, rot: number];

export type ActorOut =
  | { declined: true }
  | {
      bitmap: number;
      src: [x: number, y: number, w: number, h: number];
      anchor: [x: number, y: number];
      sockets?: SocketOut[];
      events?: number[];
    };

export interface ActorsSlotOutput {
  actors: ActorOut[];
}

export interface PluginStats {
  cpuMs?: number;
  draws?: number;
  fallbacks?: number;
}

export interface Frame {
  t: "frame";
  seq: number;
  epoch: number;
  bitmaps: ImageBitmap[];
  slots: { "studio.actors"?: ActorsSlotOutput } & Record<string, unknown>;
  stats?: PluginStats;
}

export interface PluginError {
  t: "error";
  code: string;
  message: string;
  fatal: boolean;
}

export type PluginToGate = Ready | Inited | Frame | PluginError;

export type ErrorCode = 0 | 1 | 2 | 3 | 4 | 5;

export type ViolationCode = 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9;

export interface GateReadyRecord {
  t: "gate-ready";
}

export interface ReadyRecord {
  t: "ready";
  api: number;
  slots: Uint8Array;
}

export interface InitedRecord {
  t: "inited";
  slot: number;
  rigs: Uint32Array;
  sockets: Uint32Array;
  events: Uint32Array;
}

export interface FrameRecord {
  t: "frame";
  seq: number;
  epoch: number;
  bitmaps: ImageBitmap[];
  actors: Float32Array;
  sockets: Float32Array;
  events: Uint16Array;
  stats: Float32Array;
}

export interface ErrorRecord {
  t: "error";
  code: ErrorCode;
  fatal: boolean;
}

export interface ViolationRecord {
  t: "violation";
  code: ViolationCode;
}

export interface DeadRecord {
  t: "dead";
}

export type GateToHost =
  | GateReadyRecord
  | ReadyRecord
  | InitedRecord
  | FrameRecord
  | ErrorRecord
  | ViolationRecord
  | DeadRecord;

export interface ActivateContext {
  hello: Hello;
  files: Record<string, string>;
  send(message: PluginToGate, transfer?: Transferable[]): void;
  onMessage(handler: (message: Exclude<HostToPlugin, Hello>) => void): void;
}

export interface PluginModule {
  activate(ctx: ActivateContext): void | Promise<void>;
}

export type VocabStatus = "v1-frozen" | "may-grow";

export interface VocabEntry {
  name: string;
  status: VocabStatus;
}

export interface VocabV1 {
  format: "agendar-plugin-vocab/1";
  api: 1;
  slot: "studio.actors";
  slotMajor: 1;
  postures: VocabEntry[];
  facings: VocabEntry[];
  clips: VocabEntry[];
  events: (VocabEntry & { fx: "steam" | "dust" | "glint"; defaultSocket: string })[];
  sockets: VocabEntry[];
  props: VocabEntry[];
  rigKeys: (VocabEntry & { kind: "character+harness" | "harness" | "special" })[];
  rigPrecedence: string[];
}
