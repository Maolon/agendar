# Agendar: manage your coding agents like a product manager

An agenda for your AI coding agents: plans, questions, and finished work in one place. You see only what needs you.

[Download](https://github.com/Maolon/agendar/releases/latest) · [View on GitHub](https://github.com/Maolon/agendar)

Free and open source. macOS, Windows and Linux. Works with Claude Code, Codex, Cursor, Antigravity, opencode and pi.

A product manager does not watch the team type. They agree on the plan, answer the questions no one else can, and review the demo. With coding agents, you do that across a wall of terminals. **Agendar is your desk.**

## A day at the desk

Lantern is a made-up reading app. A few agents are building it.

- **9:00, read the plan.** Agents list their steps and what each waits on. You see who is on what and when they expect to finish. Estimates adjust from past step times.
- **9:20, make the call.** A question arrives as a card: two to four options, what each costs, a recommendation, and what it unblocks. The session that asked gets your answer and continues.
- **9:40, check the work.** A delivery shows the demo, the diffs that matter, and what is not proven yet. Accept it, or send it back with comments.
- **10:30, talk it through.** Use Threads before a decision is ready: draft plans, side findings, or a report you mark line by line. Threads never block a step.
- **14:00, see who did what.** See which agent works for which, actual time against each step's estimate, and what the tokens would cost at API prices.
- **16:00, share the limits.** Projects often share one subscription. Register it once and set each project's plan and limit. Agents report what they use. No provider is polled.
- **18:00, step away.** The top question sits in the menu bar. Approve the recommendation there or in a notification. Choices that are hard to undo wait for the main window.

![Answering a question: three options with consequences, the recommended one chosen, and the receipt](https://mxlo.top/agendar/images/decide-light.webp)

![Reviewing a delivery: the diff, the test transcript, what is proven and what is not, then Accept](https://mxlo.top/agendar/images/review-light.webp)

## Also on the desk

- **Decision points.** Agents list choices they make on their own. Hold, stop, or undo one before more work builds on it.
- **Status that corrects itself.** A dropped session frees its step at once. A quiet session keeps it for 30 minutes to 6 hours, based on the step's pace. Steps waiting on you are never freed.
- **Standing watches.** Ongoing steps, like watching a feed, sit apart and never count as late.
- **Budgets and policy.** Work with no demo after four hours shows as *Unverified*. A policy sets which questions reach you and where an agent may proceed on assumptions.

Agendar never assigns work, and it starts a session only if you turn on [Wake](#optional-wake-peer-fast-sync-and-mobile).

## What the agent does

Agents use the `agendar` command, or the same commands as MCP tools. The [Agent Skill](https://github.com/Maolon/agendar/blob/main/skills/agendar/SKILL.md) teaches them the loop, so you never type these.

```sh
agendar ask --question "Delete the build cache?" \
  --option "Delete: frees 49 GB" \
  --option "Keep: next build is fast" --recommend 1
agendar wait <ask-id>                   # blocks until you answer, then prints the receipt
agendar ack <answer-id>
```

```sh
agendar deliver --node sync/conflicts --attempt <attempt-id> --json delivery.json
agendar wait --delivery <delivery-id>   # blocks until you accept or send back
agendar settle                          # what this session still owes the board
```

## Threads or a card

A card blocks; a Thread does not. A decision only you can make (two to four options, go or no-go, approval, consent) goes on a card with `agendar ask`: it waits under *Needs you*, holds the steps that depend on it, and the agent acknowledges your answer. Open discussion (a plan or RFC draft, a research brief, a side finding, a milestone walkthrough) goes in a Thread: an agent opens one with `agendar mail open` and answers with `agendar mail reply`, and you can open one from the app. A Thread waits unread under *Threads*, never under *Needs you*. Annotate a report line by line and the agent answers every annotation in one reply. When a Thread turns into a choice, the agent puts it on a card and links it in the Thread (`mail reply --ask <ask-id>`).

```sh
agendar mail open --subject "Plan: split the sync engine" --tag plan --report draft.md
agendar mail reply --thread <thread-id> --message "Revised the plan" --report draft-v2.md
```

## Optional: Wake, Peer Fast-Sync and mobile

All three are off until you turn them on.

- **Wake.** By default an answer reaches a session that is still running. Wake lets a computer also reach a project with no agent running. You opt in per computer (a local `wake.json`) and per project in Settings, with one mode: *Warm* signals an agent already running in a terminal of the project (today: Herdr terminals only), *Cold* starts an agent when a Thread waits and none is live, *Cold + Warm* tries a running agent first, and *Manual* starts one only when you press **Wake agent**. A started agent gets a fixed prompt that names the project and the Thread, never your words. `agendar wake status` and `agendar wake inspect` show what it would do and why.
- **Peer Fast-Sync.** A direct path between your own devices over your LAN or Tailscale, with mutual TLS between paired devices only (`agendar peer enable`, `agendar peer invite`, `agendar peer join`). Once on and paired, the app listens on your network and announces itself with mDNS. Records from a peer land in a local cache beside the Vault, never in the Vault itself. `agendar peer disable` closes every socket.
- **iPhone and Apple Watch.** Companion apps are in development and not yet released. The iPhone app opens the same Vault, so the Vault must live in iCloud Drive; it can pair with a Mac through Peer Fast-Sync to see changes before iCloud delivers them. The Watch approves only low-risk recommended decisions; anything else opens on the iPhone.

## Works with your agents

Agent environments like Paseo and Conductor, or the Claude and Codex desktop apps, are the workshop where agents run. Agendar is the desk beside them, and it works with any of them.

| Agent | How it connects |
|---|---|
| Claude Code | Hooks. A background hook wakes the idle session with your answer or verdict |
| Codex | Hooks. The thread gets your answer at its next turn |
| Antigravity | MCP server and hooks |
| Cursor, opencode, pi | MCP server (`agendar mcp`) |
| Anything that runs a shell | The `agendar` CLI and the Agent Skill |

```sh
npx skills add Maolon/agendar -g
```

## Principles

- **Local.** Records are plain files in a folder you choose: iCloud Drive, OneDrive, Dropbox, Syncthing, or one disk. No server, no account.
- **Private.** No telemetry. Update checks, on by default, contact the GitHub releases API, and you can turn them off. If you opt in to Peer Fast-Sync, the app listens on your LAN or Tailscale for paired devices, over mutual TLS.
- **Independent.** Not tied to one model or one agent tool. Six harnesses connect today, and anything with a shell can use the CLI.
- **Honest.** What an agent claims is labeled *Agent says*. Only what the app observed is labeled *Seen*.
- **Quiet.** Agents that make progress stay out of your way. The list holds only what needs you.
- **Open.** MIT license. Setup installs nothing until you click its button.

## Install

Download the app for your platform from the [latest release](https://github.com/Maolon/agendar/releases/latest). The CLI is bundled inside. On first launch, Setup asks where to store your agenda and offers to link `agendar` onto your PATH.

| Platform | File |
|---|---|
| macOS, Apple silicon | `Agendar_<version>_aarch64.dmg` |
| macOS, Intel | `Agendar_<version>_x64.dmg` |
| Windows | `Agendar_<version>_x64-setup.exe` |
| Linux | `.deb` or `.AppImage` |

Then connect your agents in **Settings > Agents**, or let an agent run `agendar bind` (it shows the plan) and `agendar bind --yes` (it writes it). An agent that is not connected through hooks registers its session with `agendar init` and runs every command with the `data.context_prefix` it prints. Each [release](https://github.com/Maolon/agendar/releases/latest) also includes the standalone `agendar` CLI for machines that only run agents, and a `.sha256` checksum for every file.

- **macOS:** The app is not notarized yet. On first launch, open it, then go to System Settings > Privacy & Security and choose Open Anyway. Or run `xattr -dr com.apple.quarantine /Applications/Agendar.app` once. Builds are ad-hoc signed, not signed with a Developer ID, so macOS sees each update as a new app and may ask again for notification or folder access, or turn notifications off. Check System Settings > Notifications after updating.
- **Windows:** SmartScreen may warn about an unknown publisher. Choose More info > Run anyway.
- **Status:** Agendar is young. macOS is the platform it is tested on. Windows and Linux build and pass the tests in CI, but have seen little real use. Threads, decision points, Resources, the Agents tab, standing watches, Wake and Peer Fast-Sync came after version 0.2.0; until the next release, build from source to use them.

## Frequently asked questions

### What is Agendar?

A desktop app and CLI for managing AI coding agents the way a product manager manages a team. Agents report their plan, ask you for decisions, and deliver their work in one place. It lists only what needs you. Your answer wakes the agent session that asked.

### How is it different from an agent environment like Paseo, Conductor, or the Claude and Codex desktop apps?

Those run agents. They give each one a worktree, a terminal, and a chat. They are the workshop. Agendar does not run agents. It is the board and decision loop beside whichever environment you use, and it covers all of them at once. If you use one environment and one agent at a time, its built-in chat may be all you need.

### Does Agendar start agents or assign work to them?

It never assigns work. Agents declare the plan and take steps themselves. You answer, review, edit the goal, pause a step, or drop it. Agendar records that intent. Off by default, Agendar never starts a session unless you explicitly opt in and configure Wake per project. It never stops one.

### Which coding agents does it work with?

Claude Code and Codex connect through hooks. Antigravity uses the MCP server and hooks. Cursor, opencode, and pi connect through the MCP server (`agendar mcp`). Anything that runs a shell can use the `agendar` CLI and the Agent Skill.

### How does my answer reach the agent?

In Claude Code, a background hook waits for the answer and wakes the idle session with it. Codex gets it through its hooks at the thread's next turn. MCP agents call the `wait` tool. Any other agent runs `agendar wait` or reads `agendar inbox`. The agent applies the receipt and acknowledges it. With Wake on, a waiting Thread or answer can also reach a project with no agent running.

### What happens if I do not answer?

A card can carry a default. When its timer expires, the agent proceeds with the recommendation, and the answer appears as an assumption for you to confirm. Without a default, that step holds while other steps keep going.

### Does it need a server? Where is my data kept?

No server and no account. Each machine appends to its own plain files in a folder you choose: iCloud Drive, OneDrive, Dropbox, Syncthing, or a local folder. The app works offline, sends no telemetry, and lets several machines share one agenda. Update checks (on by default, can be turned off) contact GitHub. If you opt in to Peer Fast-Sync, the app also listens on your LAN or Tailscale for your paired devices.

### Which platforms does it run on, and what does it cost?

macOS (Apple silicon and Intel), Windows, and Linux (`.deb` or `.AppImage`). macOS is the platform it is tested on. Agendar is free and open source under the MIT license.

---

[GitHub](https://github.com/Maolon/agendar) · [Releases](https://github.com/Maolon/agendar/releases) · [Changelog](https://github.com/Maolon/agendar/blob/main/CHANGELOG.md) · [Contributing](https://github.com/Maolon/agendar/blob/main/CONTRIBUTING.md) · [简体中文](https://github.com/Maolon/agendar/blob/main/README.zh-CN.md) · Open source under the MIT license.
