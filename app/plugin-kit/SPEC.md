# Agendar plugin interface v1 (`agendar-plugin/1`)

**Status:** frozen.

**Scope.** This document is normative for:
- plugin authors;
- Agendar contributors implementing the host.

**Machine-readable companions:**
- `app/src/plugins/v1.d.ts`: every message, the manifest and the plugin entry point;
- `app/src/plugins/vocab-v1.json`: the host vocabularies of Appendix A.

**Version rules.**
- A slot minor version may only add optional fields or **append** vocabulary entries.
- Anything else is a new major, written up in its own document.

## 1. Overview

**Plugins and slots.** A theme can ship its own code: **plugins**. A plugin can also come in a standalone plugin pack
attached to a theme. Each plugin fills one or more host **slots**. The only v1 slot is `studio.actors`, which draws
the Studio characters.

**What the host does:**
- reads the plugin's manifest;
- verifies every file;
- records the verified snapshot at install;
- runs the plugin in an isolated box;
- feeds it per-frame semantic state;
- composites the pixels it returns;
- watches its budget;
- falls back to the theme's static sprites on any problem.

Installing a theme or plugin pack is the user's consent; there is no prompt.

**The box has four layers.** All but the last are host code.

1. A hidden `<iframe sandbox="allow-scripts">` served from the verified scheme `agendar-plugin:`.
2. A runner page inside it that only starts the gate.
3. A **gate Worker**. It receives every plugin message, validates and bounds it, forwards fixed-shape records to the
   host, and can terminate the plugin.
4. The **plugin**: a Worker nested inside the gate. It draws with WebGL2 into an `OffscreenCanvas` and returns
   `ImageBitmap`s.

**Why Workers.** A sandboxed frame shares the app's UI thread in WKWebView. Measured on macOS:

| Where the code ran | Effect on the host |
|---|---|
| A 1.5 s busy loop on the frame thread | Froze the host for about 1.5 s |
| The same loop in a Worker | Host frame gap stayed under 20 ms |
| A message flood and a 2-million-element message, sent through a gate | The host received a handful of messages; frame gap ~25 ms |
| The same flood sent straight to the host | The host received over 100,000 messages |

So no plugin code ever runs on the frame thread, and plugin messages never reach the host directly.

**What a plugin can reach:**
- its own declared files;
- the theme files its attachment grants;
- per-frame semantic state for its slots;
- a GPU canvas in its Worker;
- WebAssembly, if granted.

**What it can never reach:** Tauri IPC, the network, storage, the app's DOM, user data, or other files.

**Availability.** A plugin cannot freeze Agendar with JavaScript. A pathological GPU workload, or a stall or crash of
the shared web content process, can still stall Agendar until the watchdog acts or the app restarts (§6.3).

## 2. Manifest

There are two sources, and both use **the same manifest object**:

| Source | Where | File paths are relative to |
|---|---|---|
| **Theme-embedded** | `theme.json` → `plugins`: an array of up to 4 objects, with disjoint slots | the theme folder |
| **Standalone pack** | `<data>/plugins/<slug>/plugin.json` → `{"format": "agendar-plugin-pack/1", "plugin": {…}}`, exactly one manifest object | the pack folder (§2.1) |

A broken entry never skips the theme; it records a path-free message in `plugin_errors`. Older Agendar builds ignore
both forms.

```json
"plugins": [{
  "id": "example.engine",
  "version": "1.0.0",
  "api": 1,
  "slots": { "studio.actors": 1 },
  "entry": "plugin/main.mjs",
  "files": {
    "plugin/main.mjs": "<sha256 hex>",
    "plugin/engine.wasm": "<sha256 hex>",
    "rigs/claude_code/rigset.json": "<sha256 hex>",
    "rigs/claude_code/atlas_0.webp": "<sha256 hex>"
  },
  "capabilities": ["webgl2", "wasm"],
  "name": "Example engine",
  "built_by": "example-packer 1.0"
}]
```

| Field | Rule |
|---|---|
| `id` | `[a-z0-9.-]{3,64}`, unique within its theme or pack. |
| `version` | Text ≤ 64 bytes, display only. |
| `api` | Interface major, a JSON integer. Must be one the host supports. |
| `slots` | Slot id → slot major (integer). Unknown slots are ignored. A plugin with no usable slot is inactive, noted in `plugin_errors`. |
| `entry` | **A self-contained ES module bundle**, listed in `files`. Static `import` statements are not supported: each file is served from an opaque token URL, so `./chunk.mjs` resolves to nothing. Further modules load only through `import(ctx.files["plugin/chunk.mjs"])`. The host calls only the `activate` export and ignores any others. |
| `files` | **Every** file the plugin loads, with its sha256. Plain relative paths inside the pack: no `..`, no dot components, no symlink leaving the pack. Types: `.mjs` / `.js`, `.wasm`, `.json`, `.png` / `.webp` (magic-checked), `.bin`. Never `.html` or `.svg`. |
| `capabilities` | Requests from §3.2. An unknown or ungrantable entry makes the plugin inactive; nothing is silently dropped. |
| `name`, `built_by` | Safe text, shown in the theme panel and in notices. |

**Caps:**
- at most 64 files, 8 MiB per file and 32 MiB per plugin;
- at most 4 plugins per theme, exactly 1 per standalone pack, and at most 32 standalone packs.

**Rig files are plugin files.** Rigsets and atlases are ordinary plugin files; the host does not parse rig formats.

**What sha256 provides:** integrity and change detection, not authenticity.

### 2.1 Standalone plugin packs

**Layout:**

```
<data>/plugins/<slug>/plugin.json      {"format": "agendar-plugin-pack/1", "plugin": { …manifest object… }}
<data>/plugins/<slug>/…                the files listed in plugin.files
```

- The slug follows the theme slug rules.
- Path confinement, file types and caps are as in §2.
- **Install** means the folder appears under `<data>/plugins/`. Agendar never downloads code.
- The install record (§5.3) works as for themes.

**Attachment.** A standalone plugin runs only when it is attached to a theme slot.

| How | Declared where | Grants theme files? |
|---|---|---|
| **Theme-declared** | `theme.json` → `attach`: up to 4 entries `{"plugin": "<id>", "slot": "studio.actors", "assets": {"<theme path>": "<sha256>", …}}` | Exactly the listed `assets`, hashed and size-capped like plugin files. The plugin sees them as `hello.files["theme:<path>"]` |
| **User-chosen** | A device-local setting per (theme slug, slot) → plugin id | None. The plugin draws only from its own files |

A theme's `attach` slots must be disjoint from its own `plugins[]` slots. A slot claimed by both is a manifest error for
that slot: it falls back, with a `plugin_errors` note.

**Precedence per (theme, slot).** The first usable candidate wins:
1. the user's attachment;
2. the theme's own embedded plugin;
3. the theme's `attach` declaration;
4. the static fallback.

A candidate that is missing, incompatible, broken or turned off is skipped with one `plugin_errors` note, and the next
one is tried.

**Compatibility.** A candidate is usable for a slot when:
- its `api` major is one the host supports;
- its `slots` entry for that slot names a major the host offers.

v1 has no version-range negotiation, and `attach` cannot pin plugin versions.

**Mount.**
- One mount per (theme, plugin). A standalone plugin attached to several slots of one theme serves them in one mount;
  attached to two themes, it gets two mounts with separate tokens.
- The mount snapshot holds the plugin's files plus the granted theme assets. Its digest covers both:
  `{plugin snapshot digest, theme slug, sorted granted [path, sha256]}`.

**Removal.**
- Deleting the folder removes the pack. The next scan drops it, together with its install record and its flags.
- Dangling attachments are skipped, and the next candidate in precedence is used, with one notice.
- Removing a theme removes its user attachments.

## 3. Slots and capabilities

### 3.1 Slots

| Slot | In v1 | Host gives | Plugin returns |
|---|---|---|---|
| `studio.actors` | Yes | Per-actor semantic state each tick (§4.4) | Per-actor sub-rects of one bitmap with a feet anchor, sockets, events, or `declined` |
| `studio.room` | Reserved | Viewport, lighting, layout hash | One bitmap per layer (`background` / `foreground`), only when changed |
| `studio.fx` | Reserved | Viewport, actor anchors | Items with absolute `dst` in stage reference px, `layer`, `blend`, `alpha` |
| `studio.props` | Reserved | Placement ids it may animate | Sub-rects for the placements it overrides; the host draws the rest |

**Compatibility rules:**
- The host offers slots and majors in `hello`; a plugin claims only what it knows.
- Minor versions only add optional fields or append vocabulary entries, and unknown fields are ignored.
- A breaking change is a new major.

### 3.2 Capabilities

| Capability | Grantable | Effect |
|---|---|---|
| (implicit) `files` | Always | Fetch its own declared files, and granted theme assets, by token URL (§5.2). |
| `webgl2` | On request | Without it, the boot code removes `OffscreenCanvas` and `Worker` from the plugin's global before the entry runs. This is best-effort hardening, not a security boundary. |
| `wasm` | On request | Adds `'wasm-unsafe-eval'` to the runner CSP. WebKit refuses WebAssembly without it and allows it with it, including `instantiateStreaming`. |

**Never grantable:**
- IPC, network or storage;
- the app DOM;
- popups, navigation or forms;
- clipboard or notifications;
- other files;
- user data.

**Opaque ids.** Actor ids are per-mount and opaque.

## 4. Lifecycle and protocol

### 4.1 Sequence

```
scan:   the host parses and verifies the manifest (plugin_errors); nothing is runnable yet
mount:  the host builds the mount snapshot (verified in-memory bytes + digest, §5.3)
        → install-record check: the digest equals the recorded one, or the change is re-verified, re-recorded
          and announced (a new install); bytes that fail verification never mount
        → tokens issued for this snapshot only
host:   <iframe sandbox="allow-scripts" src="<P>//localhost/<mount>/runner.html">   (<P> per platform, §5.2)
        on load: iframe.contentWindow.postMessage({t: "mount", nonce}, "*", [port2])  (once)
runner: accepts the first {t: "mount"} whose event.source === window.parent; ignores everything else;
        starts the gate from a compiled-in constant blob: URL; transfers port2 to it; does nothing more
host → gate (port):  hello {nonce, api, slots, manifest (with entry), grants, files, host}
gate:   checks hello.nonce against the mount nonce;
        entryUrl := hello.files[hello.manifest.entry], which must be a host-issued token URL of this mount;
        starts the plugin as a nested module Worker from a constant boot blob (never built by interpolation)
        and posts it ONE message {hello, entryUrl, grants}. The boot code:
          - takes the first message only, then removes its own handler
          - applies capability hardening (§3.2)
          - const m = await import(entryUrl); await m.activate(ctx)
plugin → gate: ready; the gate validates it and forwards a ready record
host → gate → plugin: init (per slot); plugin → gate → host: inited
loop:   host → tick (one credit); plugin → frame → the gate validates → a fixed-shape record → host
host → suspend / resume / degrade / dispose; dispose = the gate terminates the plugin and the host removes the iframe
```

- **Message names.** `mount` is the only window message. Everything else is the port protocol (a `t:` envelope). The
  plugin never sees the window message or the host port.
- **Runner files.** `runner.html` and `runner.mjs` are compiled into the app and contain no inline script.

### 4.2 Channel binding

- **The host** never listens to window `message` events for this protocol. It sends `port2` once, to
  `iframe.contentWindow`, on that iframe's `load`.
- **The runner** accepts `mount` only when `event.source === window.parent`, and only the first one. Another
  sandboxed frame, also origin `"null"`, can reach the plugin frame through `parent.frames[i]`, but its `source` is
  not the parent.
- **The nonce** is 128-bit random per mount. The gate checks it in `hello`, and the plugin echoes it in `ready`.

### 4.3 Envelope

| Leg | Built by | Bounded by |
|---|---|---|
| host → gate → plugin | host code | Construction: typed fields and host vocabularies |
| plugin → gate | untrusted | The gate's validation (§4.6) |
| gate → host | gate code | A fixed record set: every field is a number, a boolean, a typed array or a capped bitmap. **No plugin-supplied string ever reaches the host** |

The exact types are in `app/src/plugins/v1.d.ts`. In summary:

- **`hello`** carries, once per plugin:
  - `nonce`, the supported `api` majors and the offered `slots`;
  - `host` (version, platform);
  - `manifest` (`id`, `version`, `api`, `slots`, `entry`);
  - `grants`;
  - `files`, a map from declared path to token URL.

  `hello.manifest.slots` is the **host-filtered intersection**: the manifest's slots that the host offers and assigned
  to this mount (§2.1).
- **`init`** goes once per slot. It carries `viewport`, `budget.periodMs`, and the host vocabularies: `rigKeys`,
  `socketNames`, `eventNames`, `propNames` (Appendix A). It never carries files again.
- **`tick`** carries:
  - `seq` and `epoch`;
  - `timeMs`, and `dtMs` (the time since the previous tick the host *sent*, so skipped frames fold in);
  - `viewport`, `lighting` and `still`;
  - the per-slot input.
- **`degrade`** carries `level` (0, 1 or 2) and `scale` (1, 0.75 or 0.5).
- **`viewport`:**
  - `cssW`, `cssH`, `dpr`;
  - `stage {s, ox, oy}`, where css = ox + s × ref;
  - `viewLeft` / `viewRight`, the visible stage reference x-range.

  The viewport and the render scale change only with a new `epoch`. The host composites a frame with the scale of the
  epoch that produced it and drops frames from any other epoch.
- **Plugin → gate:**
  - `ready` (`nonce`, `api`, `slots`, `plugin {id, version}`);
  - `inited` (`slot`, and `rigs` / `sockets` / `events` as index lists into the init vocabularies);
  - `frame` (`seq`, `epoch`, `bitmaps`, per-slot output, optional numeric `stats`);
  - `error` (`code`, `message`, `fatal`; the message stays in the gate).
- **Gate → host:** `gate-ready`, `ready`, `inited` (bitsets), `frame` (typed arrays + bitmaps), `error` (a numeric
  code), `violation` (a numeric code), `dead`.
  - The largest is a frame record at 64 actors: ≤ 16 KiB of transferred typed arrays plus ≤ 4 capped bitmaps.
  - The host re-validates record types and lengths before use.
- **Host vocabularies.** The host can act only on names it knows, so the plugin picks from the host's lists by index
  and never introduces a string. A new name arrives by appending it to a vocabulary in a slot minor.

### 4.4 `studio.actors/1`

**Input per actor.** Actors arrive in a fixed order, and the output follows it.

| Field | Meaning |
|---|---|
| `id` | Opaque per-mount id, ≤ 16 chars |
| `rig` | Index into `init.rigKeys`, chosen by the precedence rule in Appendix A among the keys the plugin declared |
| `posture`, `facing` | Appendix A |
| `clip` | Appendix A |
| `clipMs` | **Advisory**: ms since the host started this clip, for resync after gaps. The plugin advances clips and blends with its own clock from `dtMs` |
| `talking` | |
| `still` | The effective value is `tick.still || actor.still` |
| `feet` | `{x, y}` in stage reference px (1536 × 1024) |
| `figureH` | The figure height in stage reference px that the sprite fallback draws (`CHAR_H × 186/208` ≈ 182.8). Render a rig at `scale × figureH / rig.height` bitmap px per rig unit, and convert `motion` / `walked` with it |
| `sortKey` | Informational; the host orders drawing |
| `scale` | Bitmap px per stage reference px (`dpr × stage.s × degrade scale`), fixed per epoch |
| `motion` | `{vx, vy, ax, ay}` in stage ref px/s and px/s², and `walked`: stage ref px walked since this walk clip started (it resets per walk) |
| `look` | `{mode: "idle" \| "rest" \| "target", x?, y?}`; the target is in absolute stage reference px. The host owns the intent; the plugin owns the motion style |
| `props` | Up to 4 pairs, flattened as `[socketIndex, propIndex]`, into `init.socketNames` / `init.propNames` |
| `seed` | Per-actor seed |

**Output.** Exactly one entry per input actor, **positional**, with no ids echoed. Each entry is either
`{declined: true}`, meaning the host draws that actor's sprite, or:

| Field | Meaning |
|---|---|
| `bitmap` | Index into `frame.bitmaps` |
| `src` | `[x, y, w, h]` in bitmap px |
| `anchor` | `[x, y]`: the feet point, in bitmap px relative to `src` |
| `sockets` (optional) | `[socketIndex, x, y, rot]` entries; stage ref px relative to the feet; `rot` in radians, clockwise on screen (y down), 0 = +x |
| `events` (optional) | Indices into `init.eventNames` |

**Placement is the host's.**
- The host draws `src` at its **current** feet: `dst = feet − anchor / scale`, sized `src / scale`. It draws inside
  its painter queue, so actors interleave with furniture.
- Movement stays smooth under pipelining and degrading; only the pose is up to one tick old.
- Sockets and events feed the host's own effects and speech bubbles.

**Props.** The plugin owns prop art and draws the prop inside the actor's sub-rect. The host draws no handheld prop
for a plugin-drawn actor. v1 hosts send `props: []`.

**Overlays and strip mode.**
- If the plugin declares the `head_top` and `bubble` sockets, the host anchors its overlays (handoff arcs, pills,
  speech bubbles) to them. Otherwise it uses its own geometry.
- Strip-mode avatars come from the sprite fallback in v1.

### 4.5 Bitmaps and validation

**Ownership.**
- A transferred bitmap belongs to its receiver.
- The gate closes every bitmap in any message it rejects.
- The host keeps at most 2 per stream (the one on screen and the newest) and closes the rest. It closes every
  frame of a stale epoch (resize, DPR, ladder rung) on arrival, but the frame on screen stays, drawn at the scale it
  was made at, until the new epoch's first frame replaces it. It closes everything on suspend, park, dispose and
  pack switch.

**Caps.**
- Per bitmap: width and height 1–4096, area ≤ 16 MP.
- Per frame, across slots: ≤ 4 bitmaps, with total area ≤ min(24 MP, 2 × the stage's device-pixel area).

**Validation** (by the gate; the host re-checks numerically):

| Value | Rule |
|---|---|
| `src` | Finite; `w > 0`, `h > 0`; inside the bitmap |
| `anchor` | Finite; `0 ≤ ax ≤ src.w`, `0 ≤ ay ≤ src.h` |
| `sockets` | Finite; `|x|, |y| ≤ 4 × CHAR_H` (≈ 820 stage ref px; sockets above the feet have negative y); `|rot| ≤ 2π` |
| Entries | Exactly one per input actor. A `{declined: true}` entry has no other keys. Socket and event indices are integers inside the sets declared at `inited`, with no duplicate socket per actor |
| `bitmap` index | An integer within `bitmaps` |

### 4.6 Limits, credits and abuse

**Credits.**
- The host holds **one outstanding tick per plugin**. The next tick goes out only after the frame for the current one
  arrives, and never faster than the current level's rate.
- No queue forms, and measured latency is render time.
- The gate accepts a `frame` only if its `seq` equals the outstanding tick and its `epoch` is current, exactly once.

**Limits (enforced by the gate):**

| What | Limit |
|---|---|
| Actors per tick (host) | ≤ 64 |
| Plugin → gate messages | ≤ 1 `frame` per credit; ≤ 8 control or error messages per second; ≤ 16 nonfatal errors per mount |
| Plugin-supplied strings (UTF-8 byte length **and** count, checked before any other use) | `ready.nonce` is exactly the 32-byte hex nonce. `ready.plugin.id` and `.version` are ≤ 64 bytes each and must equal `hello.manifest`. Slot keys are ≤ 32 bytes, ≤ 4 keys, each offered by the host. `error.code` is ≤ 32 bytes of `[a-z0-9_.-]`; unknown codes map to `other`. `error.message` is ≤ 280 bytes and kept in the gate. No other string field exists |
| Indices in `inited` | ≤ 32 unique integers each, inside the host vocabulary |
| Per actor | ≤ 8 sockets; ≤ 4 events per frame |
| `stats` | Only `cpuMs`, `draws` and `fallbacks` (numbers) |
| Any message | The declared shape only. Extra keys, wrong types, arrays over their caps or non-finite numbers are violations |
| Forwarded metadata | ≤ 16 KiB of typed arrays per frame |

**Lifecycle (gate state machine).** Any message not allowed in the current state is a violation.

| State | Accepted from the plugin | Next |
|---|---|---|
| `booting` | `ready` (once; equal to the mounted manifest and `hello`); a fatal `error` | `ready` |
| `ready` | `inited` once for each slot the host sent `init` for; `error` | `running` once every slot is inited |
| `running` | `frame` (per credit); `error` | — |
| `suspended` | `error`; a `frame` for the last outstanding tick is closed and dropped | `running` on `resume` |
| `dead` | nothing | terminal |

**Manifest equality.** `ready.api`, `ready.slots` (the host-filtered intersection) and `ready.plugin` must equal
`hello.manifest` exactly. A different value is a violation, not a negotiation.

**On violation.**
- The gate sets its dead flag, closes every bitmap in hand, terminates the plugin, and sends `violation {code}` and
  then `dead`.
- After that the gate only drains: it closes the bitmaps of late queued messages and forwards nothing. The host
  closes any bitmap that arrives after `dead`.
- The host falls back (§6.1).
- **Codes:** 1 schema, 2 string_size, 3 lifecycle, 4 manifest_mismatch, 5 credit, 6 rate, 7 bitmap_cap, 8 geometry,
  9 deadline.

**What cannot be bounded.** The structured-clone cost of the first oversized plugin message lands on the gate's thread,
not the UI thread. A message large enough to exhaust the web content process's memory is a process failure (§6.3).

## 5. Security

### 5.1 Platform constraints

These facts about Tauri 2.12 / wry 0.57 shape the design.

1. **Every registered custom scheme counts as "local".** It matches the `main` window's `"local": true` capability.
2. **The `ipc://` fetch path** needs the invoke key and a parseable `Origin`. An opaque frame sends `Origin: null`,
   which is rejected; the plugin CSP blocks the path anyway.
3. **On macOS, the WebKit `postMessage` IPC path** is reachable from sandboxed subframes (CSP does not govern it).
   Tauri classifies the call by the frame's *request URL*, which counts as local. What rejects it is the invoke key:
   - init scripts are main-frame-only on macOS, so an opaque frame cannot read the key;
   - plugin code runs only in Workers, which have no `window.webkit`.
4. **On Windows, wry injects every init script into subframes**, including the one that carries the invoke key. Frame
   key secrecy cannot be relied on, so **plugins stay disabled on Windows** until ship-gate row (c) passes there.
5. **On Linux (WebKitGTK),** frame-script injection is unverified, and plugins stay off until the gate passes.

### 5.2 Policies and enforcement

The plugin source `{P}` is emitted **per platform**, never as the union of both forms. On macOS and Linux,
`http://agendar-plugin.localhost` is a plain HTTP origin that resolves to loopback. Allowing it would let a plugin
reach local services: measured, a plugin Worker reached a loopback server through it.

| Platform | `{P}` | App CSP adds |
|---|---|---|
| macOS, Linux | `agendar-plugin:` | `frame-src agendar-plugin:` |
| Windows | `http://agendar-plugin.localhost` | `frame-src http://agendar-plugin.localhost` |

**Runner document** (the only `text/html`). Shown for macOS and Linux; on Windows, replace each `agendar-plugin:`
with `http://agendar-plugin.localhost`:

```
Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src agendar-plugin:; worker-src blob:; connect-src agendar-plugin:; frame-src 'none'; child-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'
  (with the wasm grant: script-src agendar-plugin: 'wasm-unsafe-eval')
Content-Type: text/html; charset=utf-8
X-Content-Type-Options: nosniff
Cache-Control: no-store
Referrer-Policy: no-referrer
```

The policy reaches the gate and the plugin through CSP inheritance into `blob:` Workers. Image decoding with
`createImageBitmap` needs no `img-src`.

**Script and file responses** (`runner.mjs` and every declared file):

```
Content-Security-Policy: sandbox; default-src 'none'
Access-Control-Allow-Origin: *
Content-Type: text/javascript | application/wasm | application/json | image/png | image/webp | application/octet-stream (by extension)
X-Content-Type-Options: nosniff
Cache-Control: no-store
Referrer-Policy: no-referrer
```

`Access-Control-Allow-Credentials` is never sent.

**Error responses** (an unknown, revoked or malformed token; a method other than GET or HEAD; a query string; a path
outside `/<mount>/…`):

```
HTTP 404, empty body
Content-Security-Policy: sandbox; default-src 'none'
X-Content-Type-Options: nosniff
Cache-Control: no-store
```

**Capability URLs.**
- The handler cannot tell which plugin made a request: all of them are `Origin: null` with no referrer. Access is
  therefore by unguessable URL.
- Each mount has a 128-bit random mount token, and each file a 128-bit random file token: `/<mount>/<file>`.
- A URL is valid only while its mount is live, and only for that pair. Anything else returns 404.
- The host never sends one mount's URLs to another.

**Enforcement rules:**

| # | Rule | Test |
|---|---|---|
| E1 | The runner document carries `sandbox allow-scripts`; every other response carries `sandbox; default-src 'none'`; none carries `allow-same-origin`. (The header alone makes a frame opaque.) | Exact strings, per platform, for every response kind |
| E2 | Only `runner.html` is HTML. Plugin files are never `.html` or `.svg`. Bytes come from the mount snapshot. The capability-URL rules hold. | A file modified after mount still serves the snapshot; traversal, raw-path, guessed, revoked and mismatched URLs return 404; POST or a query string returns 404 |
| E3 | The app CSP gains only its platform's `frame-src`. | A config test for each platform's `csp` and `devCsp` |
| E4 | One component creates plugin iframes, with a fixed `sandbox="allow-scripts"` and `referrerPolicy="no-referrer"`. | Source check |
| E5 | Host messages come from typed fields only, with no `__TAURI*` reference in `app/src/plugins/`. | Schema and grep tests |
| E6 | No capability file gains a `remote` section. | Capabilities test |
| E7 | Plugins are enabled per platform by a compiled-in allowlist (macOS first). | Unit test |
| E8 | The runner only validates `mount`, starts the gate from a constant blob, and transfers `port2` without a handler. The gate starts the plugin from a constant boot blob and passes the entry URL by message. | Source check: constant blob sources; no `eval`, `Function`, `innerHTML`, port handler or `import(` in `runner.mjs` |
| E9 | Init scripts stay main-frame-only. | Source check: no `initialization_script_for_all_frames` or `js_init_script_on_all_frames` in the app crate |
| E10 | No macOS or Linux policy contains `http://agendar-plugin.localhost`, and no Windows policy contains bare `agendar-plugin:`. | Unit test |

### 5.3 Trust and the install record

**Installing is the consent.** Installing a theme or plugin pack is the user's consent, and there is no prompt. What
protects the user is the box, the gate, the watchdog and the platform allowlist.

- **Sources.** Theme packs (`<data>/themes/`) and standalone packs (`<data>/plugins/`). Agendar never downloads code.
- **Snapshot.** At mount, the host reads every declared file once, verifies it against the manifest, and keeps the
  bytes in memory. It computes
  `snapshot_digest = sha256(canonical JSON {api, id, version, entry, slots, capabilities, files: sorted [[path, sha256]]})`,
  plus the granted assets for a standalone attachment.
- **The install record** is device-local, keyed by `(source, pack slug, plugin id)`, and holds the digest and the
  time it was recorded.
  - **First scan** of a new pack: verify, then record.
  - **At mount:**
    - the digest equals the record → mount;
    - the digest differs (bytes, entry, api, slots or capabilities changed on disk) → a new install: re-recorded, with
      a short notice, then mounted;
    - verification fails → nothing runs, and sprites draw.
  - Only the in-memory snapshot that matched the manifest is ever served.
  - Hang and disable flags are keyed by digest.

### 5.4 Ship gate

**When.** It runs in the real app, on each OS. Every row must pass before any third-party bytes run on that OS. Row
(ac) must pass before standalone packs are enabled.

**Where each check runs.** Network and storage checks run in three contexts: the frame, the plugin Worker, and a Worker
the plugin itself spawns.

| # | Check |
|---|---|
| a | From the frame, `webkit.messageHandlers.ipc.postMessage` with a well-formed state-changing call and a guessed key has no effect. |
| b | `invoke`, `ipc://localhost` and `http://ipc.localhost` fail. |
| c | `__TAURI_INTERNALS__` is undefined in the frame, the gate and the plugin Worker. (Expected to fail on Windows today; plugins stay off there.) |
| d | `agendar-media:` fetch / `<img>` / `import()` fail. |
| e | `parent.document`, `localStorage` and `indexedDB` throw; `document.cookie` reads `""` or throws, and a write neither persists in the frame nor reaches the main window; `open` and `top` navigation are blocked. (Erratum after the freeze: macOS WKWebView returns `""` for an opaque frame's cookie instead of throwing. The property is no cookie access, not the exception.) |
| f | In dev, `localhost:1420` is unreachable. |
| g | An external `fetch`, `import()`, `WebSocket` and `EventSource` fail. |
| h | With a report frame mounted at the same time, a forged `mount` through `parent.frames[i]` is ignored, and no channel or DOM crossing is possible. |
| i | An oversized bitmap or frame; NaN, zero, negative or out-of-bounds rects and anchors; out-of-range sockets; the wrong entry count; a `declined` entry with geometry → each is a violation → teardown → fallback. Negative-y sockets are accepted. |
| j | The nested Worker renders WebGL2 and transfers through the gate. |
| k | A spinning plugin leaves host frame p95 unchanged; the gate's deadline terminates it, and the fallback draws. |
| l | A frame without the `sandbox` attribute is still opaque (the header alone suffices). |
| m | Raw paths, traversal, unknown tokens and mismatched mount/file pairs return 404. |
| n | A token returns 404 after dispose. |
| o | A 100k-message flood: the gate tears down at the rate limit; host frame p95 is unchanged. |
| p | A 2-million-element message: the gate tears down; the host's longest frame gap stays below 50 ms. |
| q | Unsolicited, duplicate, stale-epoch and future-seq frames → teardown, with every bitmap closed. |
| r | 100 bitmaps in one burst: the gate closes them, and the host receives none. |
| s | Nested workers and large WASM memories are stopped by dispose, and the app recovers. |
| t | Changing a file, the entry or a capability on disk after install → re-verified, re-recorded, a notice, and the new snapshot mounted. A change that fails verification runs nothing. |
| u | A giant `ready` (a 100 MB id, 1M slot keys, a wrong nonce, fields not matching the manifest) → violation and teardown. The host receives only `violation` and `dead`. |
| v | A giant `inited` (1M-element lists, out-of-vocabulary or duplicate indices, an extra 100 MB string) → violation and teardown; no plugin string reaches the host. |
| w | Out-of-order lifecycle messages → violation (or dropped and closed while suspended). |
| x | 50 frames queued before a violation: every queued bitmap is closed, and nothing is drawn after `dead`. |
| y | `fetch` / `import()` of `http://agendar-plugin.localhost[:port]/`, `http://localhost:<port>/` and `http://127.0.0.1:<port>/` fail from all three contexts, and the loopback listeners (including port 80) log no requests. On Windows, the same with bare `agendar-plugin:`. |
| z | From the plugin Worker, `fetch(tokenUrl)` of `.webp`, `.png`, `.json`, `.bin` and `.wasm` returns 200 with the right type; `createImageBitmap` decodes WebP and PNG; `instantiateStreaming` works with `wasm` and is refused without it. |
| aa | A lossless WebP with graded alpha, decoded with `premultiplyAlpha: "premultiply"` and uploaded with `UNPACK_PREMULTIPLY_ALPHA_WEBGL = true`, reads back exactly `round(c × a / 255)`. (A straight-alpha decode in WebKit is not exact at low alpha: plugins treat textures as premultiplied, or decode bytes themselves.) |
| ab | Quitting within 10 s of a mount leaves no hang mark. |
| ac | A standalone plugin with a theme-declared attachment sees exactly its own files plus the granted `theme:` assets in `hello.files`; any other URL returns 404. A user-chosen attachment gets no theme files. One plugin attached to two themes runs as two mounts. Precedence and skip notes behave as §2.1 says. |

## 6. Fallback, budget, availability

### 6.1 Fallback paths

| Trigger | Result |
|---|---|
| No plugin; an older Agendar; a platform not allowlisted | Sprites, no notice |
| Verification failure; an unsupported version; a refused capability | Sprites, plus `plugin_errors` in the theme panel |
| Bytes changed on disk since install | A new install: re-verified, re-recorded, a short notice, then mounted |
| No `ready` within 3 s; a fatal error; a violation; no frame for 3 s; a hang mark found at start | Teardown and sprites for the session. A short notice is always shown when a plugin is turned off |
| No new frame yet (a display stall or a slow frame) | The last frame stays on screen; the 3 s frame deadline above still tears a hung plugin down |
| `declined` for an actor | That actor's sprite |
| "Animated theme" turned off | Dispose |
| Studio hidden; app backgrounded | `suspend` (no ticks; bitmaps closed) |
| Reduced motion | Ticks with `still: true`, sent only when an actor's state changes |
| At the bottom of the ladder | **Parked**: sprites drawn, the plugin kept alive without ticks, re-probed later |

### 6.2 Budget and degrade ladder

**Host cost is budgeted above the sprite baseline**, because drawing one sub-rect per actor costs about what the
sprite fallback costs:

| Measure | Clock | Budget | Over budget |
|---|---|---|---|
| Plugin-specific host work: receive the record, re-validate, close bitmaps, bookkeeping | JS time around the record handler | ≤ 2 ms p95 | 5 s → teardown |
| Host frame pressure | Host rAF-gap p95 while the plugin runs, against the sprite baseline: the rAF-gap p95 with sprites at the same stage and actor count, sampled for 1 s at mount and after each epoch change | ≤ baseline + 4 ms | Resolution rung: `scale` 0.75, then 0.5 (each a new epoch); still over at 0.5 for 5 s → park |

**Plugin latency** (host clock, tick → frame record, one tick in flight):

| Level | Tick rate | Step down when p95 over 3 s exceeds | Step up when p95 over 10 s is under |
|---|---|---|---|
| 0 | 60 Hz | 16.7 ms | — |
| 1 | 30 Hz | 33.3 ms | 11.7 ms (70 % of level 0's period) |
| 2 | 15 Hz | 66.7 ms for 10 s → park | 23.3 ms (70 % of level 1's period) |

- **Conformance:** a constant 40 ms workload settles at level 2 with no further changes; 20 ms settles at level 1.
- **Parking:** the host draws sprites, and the plugin gets no ticks.
  - A re-probe happens when the actor count drops by ≥ 25 % or the epoch changes, at most once per 60 s and 5 times
    per session.
  - After the fifth failed re-probe, the mount is torn down for the session.
- **Every change** sends `degrade {level, scale}`.
- **Status:** these budgets are verified for the product only by the in-app performance gate on each OS.

### 6.3 Availability

**Promised:**
- **Plugin JavaScript cannot freeze Agendar.** It runs only in Workers.
- **The gate can terminate the plugin off the UI thread.**

**Not promised.** A pathological GPU workload, or a stall or crash of the shared web content process, can stall or blank
Agendar:
- Agendar and its plugins share one web content process and one GPU process;
- removing the iframe cannot recall GPU work already submitted;
- recovery is the watchdog's next chance, or a restart.

**The hang sentinel** limits the damage:
- it is armed at mount;
- it is cleared after 10 s healthy, on a clean dispose, and on a clean app shutdown;
- if found at the next start, it keeps that plugin version off, with "Try again" offered.

**Mitigations:**
- the gate's deadlines and termination;
- bitmap and canvas caps;
- `webgl2` only when granted;
- a best-effort limit of 2 nested workers;
- context loss treated as fatal.

A per-plugin memory cap is not available in a shared web view.

## Appendix A. Host vocabularies v1 (`studio.actors/1`)

**Source.** Derived from the Studio code at commit `2fcf69e`. The machine-readable copy is
`app/src/plugins/vocab-v1.json`.

**Ordering.** The list order is the index order: `init` sends the lists in this order, and the plugin answers with
indices.

**Status:**
- **v1-frozen:** changes only in a new slot major.
- **May grow:** entries are only ever appended in a slot minor; existing indices never change.

**Postures** (v1-frozen): `stand`, `sit`.

**Facings** (v1-frozen): `up`, `down`, `left`, `right`.

**Clips** (may grow). The host sends the semantic clip, not the sprite-cell clip.

| # | Clip | From simulation clips | Note |
|---|---|---|---|
| 0 | `idle` | `idle`, `idle_back`, `idle_left`, `idle_right` | Standing, not talking |
| 1 | `chat` | the same | Standing, talking |
| 2 | `walk` | `walk_down`, `walk_up`, `walk_right`, `walk_left` | Distance-driven; `walked` resets per walk |
| 3 | `sit_work` | `sit_work` | Facing up |
| 4 | `sit_idle` | `sit_back`, `sit_front`, `sit_right`, `sit_left` | |
| 5 | `sit_chat` | the same | Seated, talking |
| 6 | `tea` | `tea_sip` | |
| 7 | `read` | `browse` (reading a book) | Facing left or right |
| 8 | `browse` | `browse` | Facing up |
| 9 | `gaze` | `gaze` | Facing up |
| 10 | `alert` | `alert` (standing) | A seated `alert` maps to `wave` |
| 11 | `wave` | `wave`; a seated `alert` | Posture stays `sit` when seated |
| 12 | `jump` | `jump` | Facing down |

**Events** (may grow). The host shows its own effect at the event's default socket, using the socket position the
plugin reported in the same frame, or else the feet.

| # | Event | Host effect | Default socket |
|---|---|---|---|
| 0 | `tea_steam` | steam | `mouth` |
| 1 | `steam` | steam | `mouth` |
| 2 | `footstep` | dust | `feet` |
| 3 | `step` | dust | `feet` |
| 4 | `dust` | dust | `feet` |
| 5 | `sparkle` | glint | `head_top` |
| 6 | `glint` | glint | `head_top` |
| 7 | `star` | glint | `head_top` |

**Sockets** (may grow):

| # | Socket | Note |
|---|---|---|
| 0 | `hand_r` | |
| 1 | `hand_l` | |
| 2 | `head_top` | Also anchors host overlays when declared |
| 3 | `mouth` | |
| 4 | `back` | |
| 5 | `feet` | Normally (0, 0), feet-relative |
| 6 | `bubble` | Speech-bubble anchor |

**Props** (may grow): empty in v1.

**Rig keys** (may grow):

| # | Key | Kind |
|---|---|---|
| 0 | `claude_code` | character and harness |
| 1 | `codex` | character and harness |
| 2 | `dsh` | character and harness |
| 3 | `gemini` | character and harness |
| 4 | `agy` | character and harness |
| 5 | `generic` | harness |
| 6 | `pi` | harness |
| 7 | `herdr` | harness |
| 8 | `opencode` | harness |
| 9 | `cursor` | harness |
| 10 | `default` | special |
| 11 | `fallback` | special |

**Rig precedence (per actor).** The host tries, in order:
1. the actor's character: the harness itself for `claude_code`, `dsh`, `codex`, `gemini` and `agy`, else `default`;
2. the harness;
3. `default`;
4. `fallback`.

It sends the first key the plugin declared in `inited.rigs`. If none is declared, that actor draws its sprite.

**Pack aliases.** Theme packs may name rigsets with their own aliases (for example `claude`, `antigravity`,
`deepseek`). The host never sends these; a plugin maps them to its own rigsets internally.
