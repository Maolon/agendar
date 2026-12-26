<p align="center">
  <img src="app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Agendar icon">
</p>

<h1 align="center">Agendar</h1>

<p align="center">
  <b>Manage your coding agents like a product manager.</b><br>
  An agenda for your AI coding agents: plans, questions, and finished work in one place. You see only what needs you.
</p>

<p align="center">
  Works with Claude Code, Codex, Cursor, Antigravity, opencode, pi, and anything that runs a shell.
</p>

<p align="center">
  <a href="https://github.com/Maolon/agendar/actions/workflows/check.yml"><img src="https://github.com/Maolon/agendar/actions/workflows/check.yml/badge.svg" alt="check"></a>
  <a href="https://github.com/Maolon/agendar/releases/latest"><img src="https://img.shields.io/github/v/release/Maolon/agendar?sort=semver" alt="latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-lightgrey" alt="macOS, Windows, Linux">
</p>

<p align="center">
  English | <a href="README.zh-CN.md">简体中文</a>
</p>

## Why

A product manager does not watch the team type. They agree on the plan, answer
the questions no one else can, and review the demo.

With coding agents, you do that across a wall of terminals. One agent waits for
an answer in another tab. Another says "done" and nobody checks. Agendar gives
you one desk for it. Run your agents wherever you like. You get one list of
what needs you.

## A day at the desk

Lantern is a made-up reading app. A few agents are building it.

<table>
  <tr>
    <td width="34%" valign="top">
      <sub>9:00</sub>
      <h3>Read the plan</h3>
      <p>Agents list their steps and what each waits on. You see who is on what and when they expect to finish. Estimates adjust from past step times.</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/plan-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/plan-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/plan-dark.webp">
        <img src="docs/images/plan-light.webp" alt="The Lantern project: agents at work with their expected finish, then the plan as a graph of steps">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>9:20</sub>
      <h3>Make the call</h3>
      <p>A question arrives as a card: two to four options, what each costs, a recommendation, and what it unblocks. The session that asked gets your answer and continues.</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/decide-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/decide-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/decide-dark.webp">
        <img src="docs/images/decide-light.webp" alt="Answering a question: three options with consequences, the recommended one chosen, and the receipt">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>9:40</sub>
      <h3>Check the work</h3>
      <p>“Done” is a claim. A delivery shows the demo, the diffs that matter, and what is not proven yet. Accept it, or send it back with comments.</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/review-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/review-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/review-dark.webp">
        <img src="docs/images/review-light.webp" alt="Reviewing a delivery: the diff, the test transcript, what is proven and what is not, then Accept">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>10:30</sub>
      <h3>Talk it through</h3>
      <p>Use Threads before a decision is ready: draft plans, side findings, or a report you mark line by line. Threads never block a step.</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/threads-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/threads-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/threads-dark.webp">
        <img src="docs/images/threads-light.webp" alt="A Thread with an agent: a report, two annotations and the answers to them">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>14:00</sub>
      <h3>See who did what</h3>
      <p>See which agent works for which, actual time against each step's estimate, and what the tokens would cost at API prices.</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/agents-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/agents-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/agents-dark.webp">
        <img src="docs/images/agents-light.webp" alt="The Agents tab: sessions, finished steps and token usage with the equivalent API price">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>16:00</sub>
      <h3>Share the limits</h3>
      <p>Projects often share one subscription. Register it once and set each project's plan and limit. Agents report what they use; no provider is polled. <a href="docs/resources.md">The protocol</a> is open.</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/resources-dark.webp">
        <img src="docs/images/resources-light.webp" alt="Resources: a weekly subscription with 61% left that resets in 3 days, and an image API with 32.6 USD left">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>18:00</sub>
      <h3>Step away</h3>
      <p>The top question sits in the menu bar. Approve the recommendation there or in a notification. Choices that are hard to undo wait for the main window.</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/tray-dark.webp">
        <img src="docs/images/tray-light.webp" alt="The menu bar panel with the top question and Approve recommended" width="260">
      </picture>
    </td>
  </tr>
</table>

**Also on the desk**

- **Decision points.** Agents list choices they make on their own. Hold, stop,
  or undo one before more work builds on it.
- **Status that corrects itself.** A dropped session frees its step at once. A
  quiet session keeps it for 30 minutes to 6 hours, based on the step's pace.
  Steps waiting on you are never freed.
- **Standing watches.** Ongoing steps, like watching a feed, sit apart and
  never count as late.
- **Budgets and policy.** Work with no demo after four hours shows as
  *Unverified*. Policies (Strict, Balanced, Autopilot) set which questions
  reach you and where agents may proceed on assumptions.
- **Reports.** View Markdown, Mermaid diagrams, GIF, and MP4 inside the app.
- **Search.** Filter across projects, steps, decisions, reports, and
  deliveries.
- **Languages.** English, 简体中文, and 繁體中文, light and dark.

Agendar never assigns work, and it starts a session only if you turn on
[Wake](#optional-wake).

## How it works

0. **The agent registers its session.** Hooks do this for Claude Code and
   Codex. Any other agent runs `init` once; plain `agendar init` registers a
   generic shell session.

   ```sh
   agendar init --harness claude_code --repo "$PWD" --project <project-slug>
   ```

   It prints `data.context_prefix`: the `agendar` command with `--vault`,
   `--project` and `--session` filled in. The agent runs every command below
   with that prefix.

1. **The agent reads the board and reports.** It takes a step and states when it
   expects to finish.

   ```sh
   agendar board
   agendar progress started --node core/wake --eta 30m..1h30m
   ```

2. **The agent asks.** `ask` returns at once and says whether to wait. The
   agent first does the steps that do not depend on the answer, then waits.

   ```sh
   agendar ask --question "Delete the build cache?" \
     --option "Delete: frees 49 GB" --option "Keep: next build is fast" --recommend 1
   agendar wait <ask-id>
   ```

3. **You answer.** The card appears under *Needs you*. Pick an option or write
   your own. `wait` returns the receipt to the agent, which applies your answer
   and runs `agendar ack <answer-id>`.

4. **The agent delivers, you review.** Accept closes the step. Send back
   reopens it and sends your comments to the same session.

   ```sh
   agendar deliver --node core/wake --attempt <attempt-id> --json delivery.json
   agendar wait --delivery <delivery-id>
   agendar settle
   ```

Agents learn these commands from the [Agent Skill](skills/agendar/SKILL.md).
You do not type them.

## Threads or a card

Two ways to talk with agents, with one rule between them:

- **A card (`agendar ask`) blocks.** Use it for a decision only you can make:
  two to four options, go or no-go, approval, consent. It appears under
  *Needs you*, holds the steps that depend on it, and the agent applies your
  answer and acknowledges it (`agendar ack`).
- **A Thread (`agendar mail`) does not block.** Use it for open discussion: a
  plan or RFC draft, a research brief, a side finding, a walkthrough of a
  milestone. You can open a Thread for a project's agents from the app. An
  agent opens one with `agendar mail open` and answers with
  `agendar mail reply`. A Thread waits unread under *Threads*, never under
  *Needs you*, and holds no step.
- **Thread files.** Attach any file up to 50 MiB, from the app or with `--file PATH`. A file you open from a thread is a temporary copy: save edits elsewhere.
  Agendar previews documents, images and video.
- **Report annotations.** Mark lines of a report and send them in its Thread.
  The agent answers each one in a single `mail reply` (addressed, declined, or
  a question back).

When a Thread turns into a choice, the agent puts the choice on a card
(`agendar ask`) and links it in the Thread (`mail reply --ask <ask-id>`).
Options written as plain text in a Thread are rejected. Routine progress goes
in `agendar pulse`, not in a Thread.

## Optional features

All of these are off until you turn them on.

### Optional Wake

By default an answer reaches a session that is still running (see
[How does my answer reach the agent?](#faq)). Wake lets this computer also
reach a project that has no agent running. You opt in per computer in a local
`wake.json` (`agendar wake init-sample` prints a disabled sample) and per
project in **Settings**. Each project has one mode:

- **Warm.** Signals an agent that already runs in a terminal of the project.
  Today this works for agents in Herdr terminals only.
- **Cold.** Starts an agent for the project when a Thread waits and no agent
  is live, with a fixed prompt that names only the project and the Thread,
  never your words. Cooldowns, a cap on running agents, and an hourly circuit
  breaker limit it.
- **Cold + Warm.** Tries a running agent first, then starts one.
- **Manual.** Nothing happens on its own. **Wake agent** starts one when you
  press it.

`agendar wake status` shows what this computer would do, and
`agendar wake inspect` shows what waits and why each wake fired or held back.

### Optional Peer Fast-Sync

Machines that share a synced Vault see each other's changes when the sync
service delivers them. Peer Fast-Sync adds a direct path between your own
devices, over your LAN or Tailscale, with mutual TLS (TLS 1.3) between paired
devices only. It is off by default. While it is off nothing listens and
nothing is announced.

```sh
agendar peer enable                  # on this computer
agendar peer invite                  # a one-time pairing link, valid 60 s
agendar peer join <agendar-pair-uri> # on the other device
agendar peer status
agendar peer disable                 # no listening socket, no mDNS
```

When enabled and paired, the desktop app runs the peer daemon: it listens on
your network, accepts only paired devices, and announces itself with mDNS.
`agendar peer serve --no-mdns` runs it for static or Tailscale addresses
only. What a peer sends lands in a local
cache beside the Vault, never in the Vault itself. The synced folder stays
the durable copy.

### iPhone and Apple Watch

Companion apps for iPhone and Apple Watch are in development and not yet
released. The iPhone app opens the same Vault, so the Vault must live in
**iCloud Drive**. It shows *Needs you*, Threads, projects and reviews, and
answers from the phone. It can pair with a Mac through Peer Fast-Sync to see
changes before iCloud delivers them. The Watch shows what waits and approves
only low-risk recommended decisions; anything else opens on the iPhone.

## Works with

| Agent | How it connects |
|---|---|
| Claude Code | Hooks. A background hook wakes the idle session with your answer or verdict |
| Codex | Hooks. The thread gets your answer at its next turn |
| Antigravity | MCP server and hooks |
| Cursor, opencode, pi | MCP server (`agendar mcp`), with `ask` and `wait` as tools |
| Anything that runs a shell | The `agendar` CLI and the Agent Skill |

Agent environments like Paseo and Conductor, or the Claude and Codex desktop
apps, are where these agents run. Agendar works beside any of them.

## Install

**1. Download the app** from the
[latest release](https://github.com/Maolon/agendar/releases/latest). The CLI is
bundled inside. There is nothing else to install.

| Platform | File |
|---|---|
| macOS, Apple silicon | `Agendar_<version>_aarch64.dmg` |
| macOS, Intel | `Agendar_<version>_x64.dmg` |
| Windows | `Agendar_<version>_x64-setup.exe` |
| Linux | `.deb` or `.AppImage` |

On first launch, Setup asks where to store your agenda and offers to link
`agendar` onto your PATH. Nothing is installed until you click its button.

> **macOS:** The app is not notarized yet. On first launch, open it, then go to
> **System Settings > Privacy & Security** and choose **Open Anyway**. Or run
> `xattr -dr com.apple.quarantine /Applications/Agendar.app` once.
> Builds are ad-hoc signed, not signed with a Developer ID. macOS sees each
> build as a new app, so after an update it may ask again for notification
> or folder access, or silently turn notifications off. Check **System
> Settings > Notifications** after updating.
> **Windows:** SmartScreen may warn about an unknown publisher. Choose
> **More info > Run anyway**.

**2. Connect your agents** in **Settings > Agents**, or from the terminal an
agent runs in:

```sh
agendar bind              # detects the harness and shows the plan
agendar bind --yes        # writes it: hooks or the MCP server
agendar bind --all --yes  # every harness on this machine
agendar bindings          # shows how each harness on this machine is connected
```

**3. Teach agents the loop** with the Agent Skill, in **Settings > Agents** or:

```sh
agendar skill install --yes   # links the CLI's own skill into each agent
agendar skill status          # stale after a CLI update: run install again
```

`npx skills add Maolon/agendar -g` also works; `skill install` leaves such an
install alone unless you add `--replace`.

Each release also includes the standalone `agendar` CLI (`agendar-cli-*`) for
machines that only run agents, and a `.sha256` checksum for every file.

**Newer than the last release.** This page describes the `main` branch.
Threads, decision points, Resources, the Agents tab, standing watches, Wake,
Peer Fast-Sync, `bind --all` and `skill install` came after version 0.2.0. To
use them today, [build from source](#build-from-source).

## Principles

- **Local.** Records are plain JSON Lines files in one folder, the Vault. Put
  it in iCloud Drive, OneDrive, Dropbox, Syncthing, or keep it on one disk.
- **No server, no account.** Each machine appends to its own files. Machines
  that share a folder converge by replaying events.
- **No telemetry.** Update checks, on by default, contact the GitHub releases
  API. They install nothing, and you can turn them off. If you opt in to Peer
  Fast-Sync, the app listens on your LAN or Tailscale for paired devices, over
  mutual TLS.
- **Off by default.** Wake and Peer Fast-Sync do nothing until you turn them
  on.
- **Consent first.** Setup installs nothing until you click its button.
  `agendar install-hooks`, `agendar install-mcp` and `agendar skill install`
  print a plan and write only with `--yes`.
- **Honest status.** An agent's "done" is shown as *Agent says*. Only what the
  app observed is shown as *Seen*.
- **Open.** MIT license.

## FAQ

**How is this different from an agent environment like Paseo, Conductor, or the
Claude and Codex desktop apps?**
Those run agents. They give each one a worktree, a terminal, and a chat. They
are the workshop. Agendar does not run agents. It is the board and decision
loop beside whichever environment you use, and it covers all of them at once.
If you use one environment and one agent at a time, its built-in chat may be
all you need.

**Does Agendar start agents or assign work?**
It never assigns work. Agents declare the plan and take steps themselves. You
answer, review, edit the goal, pause a step, or drop it. Agendar records that
intent. Off by default, Agendar never starts a session unless you explicitly
opt in and configure [Wake](#optional-wake) per project. It never stops one.

**How does my answer reach the agent?**
In Claude Code, a background hook waits for the answer and wakes the idle
session with it. Codex gets it through its hooks at the thread's next turn.
MCP agents call the `wait` tool. Any other agent runs `agendar wait <ask-id>`
or reads `agendar inbox`. With [Wake](#optional-wake) on, a waiting Thread or
answer can also reach a project with no agent running.

**What if I do not answer?**
A card can carry a default. When its timer expires, the agent proceeds with the
recommendation, and the answer appears as an assumption for you to confirm.
Without a default, the step holds. Other steps keep going.

**Where is my data?**
In the folder you chose at setup, as plain files, plus an index in the app's
local data folder. No telemetry. Update checks (on by default, can be turned off) contact GitHub.
If you opt in to Peer Fast-Sync, the app listens on your LAN or Tailscale and
exchanges Vault records with your paired devices over mutual TLS. The app
reads token counts from local Claude Code and Codex logs to show usage.
Message text is not kept.

**Can several machines share one agenda?**
Yes. Point them at the same synced folder. Peer Fast-Sync can add a direct
path between them. This is tested with simulated hosts. Real multi-machine use
is still thin.

**Which platforms?**
macOS (Apple silicon and Intel), Windows, and Linux. macOS is the platform it
is tested on. Windows and Linux build and pass the tests in CI, but have seen
little real use.

**What does it cost?**
Nothing. Agendar is free and open source.

## Build from source

Rust 1.94.1 (pinned in `rust-toolchain.toml`), Node 26, and `pnpm@10.33.2`.

```sh
pnpm -C app install --frozen-lockfile
cargo test --workspace
pnpm -C app test

# Run the app with sample data and no setup
cd app && VITE_AGENDAR_FIXTURES=1 pnpm dev

# Build the installable app (the CLI is bundled inside it)
cd app && node scripts/bundle-cli.mjs && pnpm exec tauri build --bundles app
```

The project layout:

- `crates/agendar-core`: the event model, the append-only store, the SQLite
  index, and the reducer that turns events into plans, progress, decisions, and
  forecasts.
- `crates/agendar-cli`: the `agendar` command agents run, including the MCP
  server and the harness hooks.
- `crates/agendar-peer`: opt-in Peer Fast-Sync, a LAN or Tailscale mTLS
  transport that writes only to a local cache beside the Vault.
- `crates/agendar-icloud`: sync health for a Vault in macOS iCloud Drive,
  read without downloading evicted files.
- `crates/agendar-notify`, `crates/agendar-chrome`, `crates/agendar-materialize`,
  `crates/agendar-ffi`: native desktop notifications, macOS window chrome,
  downloading evicted iCloud Vault files on read, and the UniFFI facade over
  the core for mobile clients.
- `app/`: the desktop app (Tauri 2, React, and TypeScript).
- `skills/agendar/`: the Agent Skill.

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for the change and release workflow,
and [`AGENTS.md`](AGENTS.md) for the rules that apply to people and coding
agents changing the code.

## License

[MIT](LICENSE). The bundled model price list comes from
[LiteLLM](crates/agendar-core/src/pricing/LICENSE-litellm), also MIT.
