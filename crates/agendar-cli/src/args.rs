use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use serde::Deserialize;

use agendar_core::error::{AgendarError, ErrorCode, Result};
use agendar_core::model::{
    Domain, EtaRange, Harness, Mode, ProjectSlug, ReportKind, Seconds, SessionId,
};
use agendar_core::runtime::Config;

/// Agendar command-line interface.
#[derive(Debug, Parser)]
#[command(
    name = "agendar",
    version,
    arg_required_else_help = true,
    about = "Project radar and one-question decision loop for coding agents."
)]
pub struct Cli {
    /// Vault root (overrides AGENDAR_VAULT and the selected local config).
    #[arg(long, global = true, value_name = "PATH")]
    pub vault: Option<PathBuf>,
    /// Local data directory (overrides AGENDAR_DATA_DIR).
    #[arg(long, global = true, value_name = "PATH")]
    pub data_dir: Option<PathBuf>,
    /// Project slug (overrides AGENDAR_PROJECT and the selected local config).
    #[arg(long, global = true, value_name = "SLUG")]
    pub project: Option<String>,
    /// Session ULID (overrides AGENDAR_SESSION; never read from selected config).
    #[arg(long, global = true, value_name = "ULID")]
    pub session: Option<String>,
    /// Any short key you repeat on a retry (e.g. start-core-wake-1).
    #[arg(long, global = true, value_name = "KEY")]
    pub request_id: Option<String>,
    /// Read the last committed projection instead of ingesting first.
    #[arg(long, global = true)]
    pub cached: bool,
    /// Human diagnostics on stderr (never mixed with JSON output).
    #[arg(long, global = true)]
    pub verbose: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Initialize the Vault, index and local host identity, and register
    /// this agent's session. With a project (`--project <slug>` or a linked
    /// repository) and no other flag, it registers a generic session for
    /// the calling agent and prints `context_prefix`: prefix every later
    /// command with it. The flags below register a harness session instead.
    Init {
        /// The agent harness this session runs in (default: generic).
        /// claude_code finds its own process; codex reads CODEX_THREAD_ID.
        #[arg(long, value_enum)]
        harness: Option<HarnessArg>,
        /// The harness's own conversation/session id, so a resumed
        /// conversation keeps its Agendar session (default: a new id).
        #[arg(long, value_name = "ID")]
        harness_session: Option<String>,
        /// The running harness process the session lives as long as (not a
        /// shell wrapper; default: the nearest agent harness or the caller).
        #[arg(long, value_name = "PID")]
        pid: Option<u32>,
        /// The repository the session works in; with --project it is also
        /// linked to that project (default for a plain init: the current
        /// folder, not linked).
        #[arg(long, value_name = "PATH")]
        repo: Option<PathBuf>,
        /// The Agendar session (same project) that started this one, so it
        /// shows as that session's worker (default: AGENDAR_PARENT_SESSION).
        #[arg(long, value_name = "ULID")]
        parent: Option<String>,
        /// The model this session runs on (default: AGENDAR_MODEL).
        #[arg(long, value_name = "ID")]
        model: Option<String>,
        /// The reasoning effort it runs at (default: AGENDAR_EFFORT).
        #[arg(long, value_name = "LEVEL")]
        effort: Option<String>,
    },
    /// Project declarations.
    Project {
        #[command(subcommand)]
        action: ProjectCommand,
    },
    /// Feature declarations.
    Feature {
        #[command(subcommand)]
        action: FeatureCommand,
    },
    /// List assigned resources, or submit a revisioned change via JSON or XML stdin.
    Resource {
        #[arg(long, conflicts_with = "xml")]
        json: Option<String>,
        #[arg(long)]
        xml: bool,
    },
    /// Work progress.
    Progress {
        #[command(subcommand)]
        action: ProgressCommand,
    },
    /// Report an authorized choice or confirm a decision command from inbox.
    Point {
        #[arg(long)]
        node: String,
        #[arg(long)]
        attempt: String,
        /// JSON file or - for stdin. kind is report or result.
        #[arg(long)]
        json: String,
    },
    /// One progress pulse (non-boundary pulses are rate limited).
    Pulse {
        #[arg(long, value_name = "PATH")]
        node: String,
        #[arg(long, value_name = "ULID")]
        attempt: String,
        #[arg(long, value_name = "TEXT")]
        message: String,
        #[arg(long)]
        boundary: bool,
        #[arg(long, value_name = "MIN..MAX")]
        eta: Option<String>,
        /// Evidence: a check result, `label:pass|fail[:summary]` (repeatable).
        #[arg(long = "evidence-check", value_name = "LABEL:PASS|FAIL[:SUMMARY]")]
        evidence_checks: Vec<String>,
        /// Evidence: a reference, `kind:value[:label]` with kind commit,
        /// deploy, pr, url or artifact (repeatable).
        #[arg(long = "evidence-ref", value_name = "KIND:VALUE[:LABEL]")]
        evidence_refs: Vec<String>,
        /// Evidence: a short text snippet, at most 12 lines (repeatable).
        #[arg(long = "evidence-snippet", value_name = "TEXT")]
        evidence_snippets: Vec<String>,
        /// Evidence: a png, jpg or webp file, published to the Vault
        /// (repeatable).
        #[arg(long = "evidence-image", value_name = "FILE")]
        evidence_images: Vec<String>,
        /// Evidence: a JSON array of items (`-` reads stdin). At most three
        /// items in all.
        #[arg(long = "evidence-json", value_name = "FILE|-")]
        evidence_json: Option<String>,
    },
    /// Ask a decision question and return immediately.
    Ask {
        /// The step it is about; defaults to the step you are doing.
        #[arg(long, value_name = "PATH")]
        node: Option<String>,
        /// A full card (see `agendar schema card`); or use the quick flags.
        #[arg(long, value_name = "FILE|-", conflicts_with = "question")]
        json: Option<String>,
        /// Quick form: the question, with two to four --option.
        #[arg(long, value_name = "TEXT")]
        question: Option<String>,
        /// Quick form: "Label: what happens if chosen".
        #[arg(long = "option", value_name = "TEXT")]
        options: Vec<String>,
        /// Quick form: the option you recommend (its number, from 1).
        #[arg(long, value_name = "N")]
        recommend: Option<usize>,
        /// Quick form: why it is needed now.
        #[arg(long, value_name = "TEXT")]
        why: Option<String>,
        /// Ask the owner to let you continue a step another agent holds
        /// (with --node): what you read of its work (≤140). Their answer id
        /// then goes to `progress started --applies`.
        #[arg(long, value_name = "TEXT", conflicts_with_all = ["json", "question", "options"])]
        takeover: Option<String>,
        /// Attach an image, GIF (recommended <=3 MiB / <=10s, max 10 MiB) or
        /// short MP4 recording (recommended <=8 MiB / <=15s, max 25 MiB) to the
        /// decision card (repeatable, at most 4).
        #[arg(long = "media", value_name = "FILE")]
        media: Vec<String>,
        /// `ask` reaches the human; `assume`/`auto` let their policy answer
        /// easy, local questions without them.
        #[arg(long, value_enum, default_value_t = ModeArg::Ask)]
        mode: ModeArg,
    },
    /// Read pending packets and house rules; never acknowledges.
    Inbox {
        #[arg(long, value_name = "PATH")]
        node: Option<String>,
    },
    /// Block until a current answer exists, or with `--delivery` until the
    /// human accepted or sent back that delivery, then print it once.
    Wait {
        #[arg(required_unless_present = "delivery", conflicts_with = "delivery")]
        ask_id: Option<String>,
        /// Wait for the verdict on this delivery (the `deliver` event_id).
        #[arg(long, value_name = "DELIVERY_ID")]
        delivery: Option<String>,
        #[arg(long, value_name = "DURATION")]
        timeout: Option<String>,
    },
    /// Acknowledge a current answer.
    Ack {
        answer_id: String,
        #[arg(long = "restarted", value_name = "PATH")]
        restarted: Vec<String>,
    },
    /// Withdraw an unacked decision you asked.
    Withdraw {
        ask_id: String,
        #[arg(long, value_name = "TEXT")]
        reason: String,
    },
    /// The project mailbox: threads between the human and the project's
    /// agents, opened by either side. `inbox` lists the ones waiting for an
    /// agent; read one, ack it (👍), reply; `mail open` starts your own.
    Mail {
        #[command(subcommand)]
        action: Box<MailCommand>,
    },
    /// Publish a report: a short summary in the app, the full document (html,
    /// md or txt) in the Vault, opened in the human's browser.
    Report {
        #[arg(long, value_name = "TEXT")]
        title: String,
        #[arg(long, value_name = "TEXT")]
        summary: String,
        /// The document; its extension (html, md, txt) is its type.
        #[arg(long, value_name = "FILE")]
        file: String,
        /// The step it is about, when there is one.
        #[arg(long, value_name = "PATH")]
        node: Option<String>,
        /// Required. proposal: read before a choice (link it from the
        /// questions); finding: an experiment, audit or investigation to
        /// know about.
        #[arg(long, value_enum, required = true)]
        kind: Option<ReportKindArg>,
        /// What it is about: arch, code or ux.
        #[arg(long, value_enum)]
        domain: Option<DomainArg>,
        /// Media asset (png, jpg, webp, gif <=10 MiB, or mp4 <=25 MiB) bundled
        /// with the report (repeatable, at most 12). Pass `FILE` or
        /// `NAME=FILE`, then reference inline in Markdown via
        /// `![caption](asset:<name>)`.
        #[arg(long = "asset", value_name = "[NAME=]FILE")]
        assets: Vec<String>,
    },
    /// Publish an attachment blob or deliver a feature's completed work.
    Blob {
        #[command(subcommand)]
        action: BlobCommand,
    },
    /// Upload demo/evidence files first, then append one delivery event.
    Deliver {
        #[arg(long, value_name = "PATH")]
        node: String,
        #[arg(long, value_name = "ULID")]
        attempt: String,
        /// The decision receipt this delivery answers. Omit it for finished work
        /// no decision asked for; then list no criteria.
        #[arg(long, value_name = "ULID")]
        receipt: Option<String>,
        #[arg(long, value_name = "FILE|-")]
        json: String,
        #[arg(long, value_name = "ULID")]
        supersedes: Option<String>,
    },
    /// Enabled house rules.
    Rules,
    /// The project as an arriving agent needs it: declared or not, who works on
    /// which step, what you own and what you may start. Lists open steps and a
    /// page per milestone with the command that fetches it (`--milestone`);
    /// `--all` lists every step; `--out FILE` saves instead of printing. Read-only.
    Board {
        /// One milestone: its open steps in full, finished ones as node, title
        /// and progress. `--milestone ''` is the steps without a milestone.
        #[arg(long, value_name = "NAME", conflicts_with = "all")]
        milestone: Option<String>,
        /// Every step, finished ones included, with full reconcile entries.
        #[arg(long)]
        all: bool,
        /// Write the JSON to FILE (its folder must exist; never inside the
        /// Vault) and print only its path, size and step count.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// What this session still owes the board, one line each with the
    /// command: steps it holds (and when they free), steps it may take, its
    /// questions on closed steps, and a few planned steps to look at.
    /// Read-only; run it before you stop.
    Settle,
    /// Local Vault/index health, and the last known update check (read only).
    Status,
    /// What the Vault holds and what a cleanup could free, per project: event
    /// bytes, attachments by category, and every attachment with its status
    /// and reason. Lists only: it deletes nothing and writes nothing to the
    /// Vault. Pass --project for one project; without it, every project.
    Prune,
    /// Ask GitHub whether a newer Agendar release exists (never installs).
    Update {
        /// Check now over the network (the default for now).
        #[arg(long)]
        check: bool,
    },
    /// Vault/index maintenance.
    Index {
        #[command(subcommand)]
        action: IndexCommand,
    },
    /// Canonical state utilities.
    State {
        #[command(subcommand)]
        action: StateCommand,
    },
    /// Exact JSON shapes, enums, text limits and icon names for agent inputs.
    Schema {
        #[arg(value_parser = ["card", "feature", "project", "eta", "delivery", "point", "resource"])]
        kind: Option<String>,
    },
    /// Embedded agent skill.
    Skill {
        #[command(subcommand)]
        action: SkillCommand,
    },
    /// Cold wake: start an agent on this computer for a project with none
    /// live. Opt-in per computer through the local `wake.json`; the Vault
    /// only carries profile names, requests and outcomes.
    Wake {
        #[command(subcommand)]
        action: WakeCommand,
    },
    /// Token usage read from this computer's agent logs: numbers only,
    /// per linked project and unattributed.
    Usage {
        #[command(subcommand)]
        action: UsageCommand,
    },
    /// Run one host-local steward tick.
    Steward {
        #[arg(long)]
        once: bool,
    },
    /// Opt-in LAN/Tailscale mTLS fast-sync peer management (disabled by default).
    Peer {
        #[command(subcommand)]
        action: PeerCommand,
    },
    /// Internal Claude Code hook protocol (stdin JSON, stdout JSON).
    Hook {
        /// Which harness runs the hook (its hook file names it).
        #[arg(long, value_enum, default_value = "claude_code")]
        harness: HarnessArg,
        #[command(subcommand)]
        action: HookCommand,
    },
    /// Serve Agendar as a stdio MCP server (the adapter for MCP-capable
    /// harnesses): typed tools over the same commands.
    Mcp {
        /// The harness that loads this server (names its sessions).
        #[arg(long, value_enum, default_value = "generic")]
        harness: HarnessArg,
    },
    /// Plan or connect the agent harness you run in to Agendar (hooks for
    /// Claude Code and Codex, the MCP server for the others): a dry-run plan
    /// of the global config it would change unless --yes. Detects the
    /// harness when --harness is omitted.
    Bind {
        #[arg(long, value_enum)]
        harness: Option<HarnessArg>,
        /// Bind every harness found on this computer that is not bound yet.
        #[arg(long, conflicts_with = "harness")]
        all: bool,
        /// Write the harness config (with consent); the default is a plan.
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
        /// Print the plan and write nothing (the default; kept for
        /// compatibility).
        #[arg(long)]
        dry_run: bool,
        /// With --all: also switch harnesses bound to another Agendar (backed up).
        #[arg(long, requires = "all")]
        replace: bool,
    },
    /// Remove Agendar's hooks or MCP entry from one harness.
    Unbind {
        #[arg(long, value_enum)]
        harness: HarnessArg,
    },
    /// How each agent harness on this machine is bound. Read-only.
    Bindings,
    /// Plan or add the `agendar` MCP server to a harness's MCP config
    /// (pi, opencode, cursor, agy); dry-run unless --yes.
    InstallMcp {
        /// pi, opencode, cursor or agy. claude_code and codex connect through
        /// hooks (`install-hooks` or `bind`); dsh is configured by hand.
        #[arg(long, value_enum)]
        harness: HarnessArg,
        /// Write the config file; the default is a dry-run plan.
        #[arg(long)]
        yes: bool,
    },
    /// Plan or install Claude Code hooks (dry-run unless --yes).
    InstallHooks {
        #[arg(long, value_enum, default_value = "claude_code")]
        harness: HarnessArg,
        /// Write the settings file; the default is a dry-run plan.
        #[arg(long)]
        yes: bool,
        /// Explicit settings file override (default: $HOME/.claude/settings.json).
        #[arg(long, value_name = "PATH")]
        settings: Option<PathBuf>,
        /// Refuse writes even when --yes was mistakenly supplied.
        #[arg(long)]
        dry_run: bool,
    },
}

impl Command {
    /// Whether `--cached` is meaningful for this command. Mutations always
    /// ingest and never claim cached freshness.
    pub fn is_read(&self) -> bool {
        if let Self::Mail { action } = self {
            return matches!(
                **action,
                MailCommand::List { .. }
                    | MailCommand::Read { .. }
                    | MailCommand::Tags
                    | MailCommand::Handoff {
                        action: HandoffCommand::List { .. }
                    }
            );
        }
        matches!(
            self,
            Self::Inbox { .. }
                | Self::Wait { .. }
                | Self::Wake {
                    action: WakeCommand::Status | WakeCommand::Inspect
                }
                | Self::Rules
                | Self::Board { .. }
                | Self::Settle
                | Self::Status
                | Self::Prune
                | Self::State { .. }
        )
    }
}

#[derive(Debug, Subcommand)]
#[allow(clippy::large_enum_variant)]
pub enum MailCommand {
    /// Open threads, most recently active first (`--all`: resolved too).
    /// Read-only, also for another project (`--from-project`) or every
    /// project (`--all-projects`).
    List {
        #[arg(long)]
        all: bool,
        /// Only threads carrying this tag (repeatable: every one of them).
        #[arg(long = "tag", value_name = "TAG")]
        tags: Vec<String>,
        /// Only threads never tagged.
        #[arg(long)]
        untagged: bool,
        /// Read another project's threads (read-only).
        #[arg(
            long = "from-project",
            value_name = "SLUG",
            conflicts_with = "all_projects"
        )]
        from_project: Option<String>,
        /// Every unarchived project's threads, each naming its project
        /// (read-only).
        #[arg(long = "all-projects")]
        all_projects: bool,
    },
    /// One thread in full, with the local file of every image and the
    /// threads it links to. Read-only, also for another project's thread
    /// (`--from-project`; reading it there marks nothing read).
    Read {
        #[arg(long, value_name = "ULID")]
        thread: String,
        /// The thread's project when it is not yours (read-only).
        #[arg(long = "from-project", value_name = "SLUG")]
        from_project: Option<String>,
    },
    /// Hand work from one of your threads to a thread of another project
    /// (or this one), acknowledge or complete a handoff sent to you, or list
    /// handoffs. A handoff you start waits for the human's approval.
    Handoff {
        #[command(subcommand)]
        action: HandoffCommand,
    },
    /// Tell the human you picked the thread up: a reaction on their latest
    /// message (or --message).
    Ack {
        #[arg(long, value_name = "ULID")]
        thread: String,
        #[arg(long, value_name = "ULID")]
        message: Option<String>,
        #[arg(long, value_name = "EMOJI", default_value = "👍")]
        emoji: String,
        #[command(flatten)]
        tagging: TagFlags,
    },
    /// Open a thread of your own for non-blocking, async discussion with the
    /// human: a plan or RFC draft, a research brief, a side finding, a
    /// milestone walkthrough. It waits unread in Threads only: no `ask`, no
    /// `ack`, no `settle` debt, never Needs you. A choice the human must make
    /// goes on an `ask` card instead.
    Open {
        /// The thread's title (one line, at most 120 characters).
        #[arg(long, value_name = "TEXT")]
        subject: String,
        /// The opening message (may be empty when a report, diff, image or
        /// evidence carries it).
        #[arg(long, value_name = "TEXT", default_value = "")]
        message: String,
        /// The step this thread is about.
        #[arg(long, value_name = "PATH")]
        node: Option<String>,
        #[command(flatten)]
        content: MailContentFlags,
        /// Tag the thread (repeatable, at least 1), intent first: 1 built-in
        /// triage tag (feature, bug, question, polish, plan), plus optionally
        /// 1-2 scope tags reusing the project's tags (`mail tags`).
        #[arg(long = "tag", value_name = "TAG", required = true)]
        tags: Vec<String>,
        /// Allow a scope tag this project does not have yet (the triage tags
        /// are built in).
        #[arg(long)]
        new_tag: bool,
        /// Open it although the message reads like a choice without `--ask`,
        /// although 3 agent-opened threads already wait unread, or with a
        /// near-duplicate tag or one past the vocabulary cap.
        #[arg(long)]
        force: bool,
    },
    /// Reply in a thread; --resolve also resolves it.
    Reply {
        #[arg(long, value_name = "ULID")]
        thread: String,
        #[arg(long, value_name = "TEXT", default_value = "")]
        message: String,
        #[command(flatten)]
        content: MailContentFlags,
        /// The message whose report annotations this reply answers (may be
        /// omitted when the thread has one batch waiting).
        #[arg(long = "annotation-to", value_name = "MSG_ID")]
        annotation_to: Option<String>,
        /// Annotation N is addressed, with an optional note (`1`, `1,3` or
        /// `1=Split the tiers`; repeatable).
        #[arg(long = "addressed", value_name = "N[=TEXT]")]
        addressed: Vec<String>,
        /// Annotation N is declined, with the reason (repeatable).
        #[arg(long = "declined", value_name = "N=TEXT")]
        declined: Vec<String>,
        /// A question back about annotation N (repeatable).
        #[arg(long = "question", value_name = "N=TEXT")]
        questions: Vec<String>,
        /// Annotation answers as JSON: `[{"n": 1, "state": "addressed",
        /// "text": "…"}]` or `{"to": "MSG_ID", "items": [...]}` (`-` reads
        /// stdin).
        #[arg(long = "annotation-replies-json", value_name = "FILE|-")]
        annotation_replies_json: Option<String>,
        #[arg(long)]
        resolve: bool,
        /// Send even if the reply looks like a proposal or question without
        /// `--ask` (proposals and choices belong on a decision card).
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        tagging: TagFlags,
    },
    /// Set one thread's tags (`--thread` with `--tag` or `--clear`), or many
    /// from a JSON plan (`--batch`).
    Tag {
        #[arg(
            long,
            value_name = "ULID",
            conflicts_with = "batch",
            required_unless_present = "batch"
        )]
        thread: Option<String>,
        /// A tag of the thread (repeatable, 1-4; the whole set replaces the
        /// old one).
        #[arg(long = "tag", value_name = "TAG", conflicts_with_all = ["clear", "batch"])]
        tags: Vec<String>,
        /// Remove every tag from the thread.
        #[arg(long, conflicts_with = "batch")]
        clear: bool,
        /// A JSON array `[{"thread_id": "…", "tags": ["ui"]}, …]` (`-` reads
        /// stdin).
        #[arg(long, value_name = "FILE|-")]
        batch: Option<String>,
        /// Allow tags this project does not have yet.
        #[arg(long)]
        new: bool,
        /// Keep a near-duplicate tag, or one past the vocabulary cap.
        #[arg(long)]
        force: bool,
        /// Print what would be written, and write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// The project's tags by use, their aliases and how many open threads
    /// are untagged. Read-only.
    Tags,
    /// Merge tags: every `--from` tag reads as `--to` from now on.
    /// `--from X --to X` undoes X's own alias.
    TagMerge {
        /// A tag to fold in (repeatable, 1-8).
        #[arg(long = "from", value_name = "TAG", required = true)]
        from: Vec<String>,
        #[arg(long, value_name = "TAG")]
        to: String,
    },
    /// Resolve a thread.
    Resolve {
        #[arg(long, value_name = "ULID")]
        thread: String,
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
    },
    /// Reopen a resolved thread.
    Reopen {
        #[arg(long, value_name = "ULID")]
        thread: String,
    },
    /// Wait until a new unacknowledged human message arrives in Threads (on
    /// `--thread` when named, else any open thread waiting for this session).
    Wait {
        #[arg(long, value_name = "ULID")]
        thread: Option<String>,
        #[arg(long, value_name = "DURATION", default_value = "30m")]
        timeout: String,
    },
}

/// What a thread message carries besides its text (`mail open`, `mail
/// reply`): images and structured artifacts.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct MailContentFlags {
    /// A png, jpg, webp or gif file (GIF recommended <=3 MiB / <=10s, max 10
    /// MiB), published to the Vault (repeatable, at most 6).
    #[arg(long = "image", value_name = "FILE")]
    pub images: Vec<String>,
    /// A short .mp4 screen recording (H.264/AAC; recommended <=8 MiB / <=15s,
    /// max 25 MiB), published to the Vault (repeatable, at most 2).
    #[arg(long = "video", value_name = "FILE")]
    pub videos: Vec<String>,
    /// Optional static poster image (.png/.jpg/.webp) for each `--video`,
    /// matched by position (repeatable).
    #[arg(long = "video-poster", value_name = "FILE")]
    pub video_posters: Vec<String>,
    /// Attach a published report by ULID, or a local .md/.html/.txt file
    /// (repeatable; total artifacts at most 6).
    #[arg(long = "report", value_name = "ID|FILE")]
    pub reports: Vec<String>,
    /// Attach any local file; preview supported documents inline (repeatable).
    #[arg(long = "file", value_name = "FILE")]
    pub files: Vec<String>,
    /// Attach a one-click Needs-you decision card link by ask ULID
    /// (repeatable; total artifacts at most 6).
    #[arg(long = "ask", value_name = "ASK_ID")]
    pub asks: Vec<String>,
    /// Attach a unified diff from a file or `-` for stdin (repeatable).
    #[arg(long = "diff", value_name = "FILE|-")]
    pub diffs: Vec<String>,
    /// Optional title for each `--diff`, matched by position (repeatable).
    #[arg(long = "diff-title", value_name = "TEXT")]
    pub diff_titles: Vec<String>,
    /// Evidence: a check result, `label:pass|fail[:summary]` (repeatable).
    #[arg(long = "evidence-check", value_name = "LABEL:PASS|FAIL[:SUMMARY]")]
    pub evidence_checks: Vec<String>,
    /// Evidence: a reference, `kind:value[:label]` with kind commit,
    /// deploy, pr, url or artifact (repeatable).
    #[arg(long = "evidence-ref", value_name = "KIND:VALUE[:LABEL]")]
    pub evidence_refs: Vec<String>,
    /// Evidence: a short text snippet, at most 12 lines (repeatable).
    #[arg(long = "evidence-snippet", value_name = "TEXT")]
    pub evidence_snippets: Vec<String>,
    /// Evidence: a png, jpg or webp file, published to the Vault
    /// (repeatable).
    #[arg(long = "evidence-image", value_name = "FILE")]
    pub evidence_images: Vec<String>,
    /// Evidence: a JSON array of items (`-` reads stdin).
    #[arg(long = "evidence-json", value_name = "FILE|-")]
    pub evidence_json: Option<String>,
    /// Link another thread, of this project or another one
    /// (`<project>/<thread>` or `<thread>`; repeatable).
    #[arg(long = "ref-thread", value_name = "PROJECT/THREAD|THREAD")]
    pub ref_threads: Vec<String>,
}

impl MailContentFlags {
    /// Whether a flag reads stdin (`--diff -` or `--evidence-json -`).
    pub fn reads_stdin(&self) -> bool {
        self.diffs.iter().any(|diff| diff == "-") || self.evidence_json.as_deref() == Some("-")
    }
}

/// `agendar mail handoff`: controlled handoffs between threads.
#[derive(Debug, Subcommand)]
#[allow(clippy::large_enum_variant)]
pub enum HandoffCommand {
    /// Hand work from your thread `--thread` to thread `--to-thread` of
    /// `--to-project`: a message in your thread, read by the other
    /// project's agents. Starting a chain waits for the human's approval;
    /// answering a handoff (`--in-reply-to`, target defaults to its sender)
    /// continues an approved chain within its hop budget.
    Send {
        /// Your thread the handoff is sent from.
        #[arg(long, value_name = "ULID")]
        thread: String,
        #[arg(long = "to-project", value_name = "SLUG")]
        to_project: Option<String>,
        #[arg(long = "to-thread", value_name = "ULID")]
        to_thread: Option<String>,
        /// What you ask of the other thread.
        #[arg(long, value_name = "TEXT")]
        message: String,
        /// The handoff sent to `--thread` that this one answers.
        #[arg(long = "in-reply-to", value_name = "HANDOFF_ID")]
        in_reply_to: Option<String>,
        /// The chain's hop budget, 1-8 (default 4; a chain's first handoff
        /// only).
        #[arg(long = "max-hops", value_name = "N")]
        max_hops: Option<u8>,
        /// A session of the target project it is meant for.
        #[arg(long = "target-session", value_name = "SESSION")]
        target_session: Option<String>,
        #[command(flatten)]
        content: MailContentFlags,
    },
    /// Acknowledge a handoff sent to your project: it stops waking agents.
    Ack {
        #[arg(long, value_name = "HANDOFF_ID")]
        handoff: String,
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
    },
    /// Mark a handoff sent to your project done without handing back.
    Complete {
        #[arg(long, value_name = "HANDOFF_ID")]
        handoff: String,
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
    },
    /// The project's handoffs, sent here (`incoming`) and from here
    /// (`outgoing`); of one thread with `--thread`. Read-only.
    List {
        #[arg(long, value_name = "ULID")]
        thread: Option<String>,
    },
}

/// Tags set on a thread in the same command (`mail ack`, `mail reply`).
#[derive(Debug, Clone, Default, clap::Args)]
pub struct TagFlags {
    /// Tag the thread (repeatable), intent first: 1 built-in triage tag
    /// (feature, bug, question, polish, plan), plus optionally 1-2 scope tags
    /// reusing the project's tags from `mail read` / `mail tags`.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    /// Allow a scope tag this project does not have yet (the triage tags
    /// are built in).
    #[arg(long, requires = "tags")]
    pub new_tag: bool,
    /// Keep a near-duplicate tag, or one past the vocabulary cap.
    #[arg(long, requires = "tags")]
    pub force_tag: bool,
}

#[derive(Debug, Subcommand)]
pub enum WakeCommand {
    /// This computer's wake configuration, armed projects and running
    /// children, and the project's armed computers and wakes. Read-only.
    Status,
    /// Run the wake runner once: advertise readiness, answer requests, wake
    /// opted-in projects whose Threads wait.
    Tick,
    /// Keep running the wake runner on Vault changes and every --interval,
    /// until interrupted (for a headless computer's login job).
    Watch {
        #[arg(long, value_name = "DURATION", default_value = "5s")]
        interval: String,
    },
    /// What waits for an agent of the project (Threads, answers, send-backs)
    /// and this computer's sessions that could take it, with how to reach or
    /// resume each: the map a wake dispatcher reads. Read-only.
    Inspect,
    /// Ask an armed computer to start an agent for the project.
    Request {
        /// The Thread the agent should pick up.
        #[arg(long, value_name = "ULID")]
        thread: Option<String>,
        /// The computer (host id) that should start it; default: the
        /// project's primary armed computer.
        #[arg(long, value_name = "HOST")]
        host: Option<String>,
        /// The wake profile id to start.
        #[arg(long, value_name = "ID")]
        profile: Option<String>,
    },
    /// Print a safe, disabled sample `wake.json`; --yes writes it when none
    /// exists.
    InitSample {
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Declare or patch the project: `--json`, direct flags, or both (flags
    /// override matching keys of the JSON).
    Declare {
        #[arg(long, value_name = "FILE|-")]
        json: Option<String>,
        #[command(flatten)]
        fields: ProjectFields,
    },
    /// Link a repository to a project in this host's local config.
    Link {
        #[arg(long, value_name = "PATH")]
        repo: PathBuf,
    },
}

/// Direct flags of `project declare`, merged over its `--json` input.
#[derive(Debug, Default, clap::Args)]
pub struct ProjectFields {
    /// Project title (first declaration only).
    #[arg(long, value_name = "TEXT")]
    pub title: Option<String>,
    /// One-line brief.
    #[arg(long, value_name = "TEXT")]
    pub brief: Option<String>,
    /// The goal the project serves.
    #[arg(long, value_name = "TEXT")]
    pub goal: Option<String>,
    /// Project glyph (see `agendar schema project`).
    #[arg(long, value_name = "NAME")]
    pub glyph: Option<String>,
    /// Square project icon: a png, jpg, webp or svg file.
    #[arg(long, value_name = "FILE")]
    pub icon: Option<String>,
    /// Archive (true) or unarchive (false) the project.
    #[arg(long, value_name = "BOOL", action = clap::ArgAction::Set)]
    pub archived: Option<bool>,
}

impl ProjectFields {
    /// The flags given, as JSON keys of a project declaration.
    pub fn to_patch(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut patch = serde_json::Map::new();
        for (key, value) in [
            ("title", &self.title),
            ("brief", &self.brief),
            ("goal", &self.goal),
            ("glyph", &self.glyph),
            ("icon", &self.icon),
        ] {
            if let Some(value) = value {
                patch.insert(key.to_owned(), serde_json::Value::from(value.as_str()));
            }
        }
        if let Some(archived) = self.archived {
            patch.insert("archived".to_owned(), serde_json::Value::Bool(archived));
        }
        patch
    }
}

#[derive(Debug, Subcommand)]
pub enum FeatureCommand {
    /// Declare or patch a feature: `--json`, direct flags, or both (flags
    /// override matching keys of the JSON).
    Declare {
        #[arg(long, value_name = "PATH")]
        node: String,
        #[arg(long, value_name = "FILE|-")]
        json: Option<String>,
        #[command(flatten)]
        fields: FeatureFields,
    },
}

/// Direct flags of `feature declare`, merged over its `--json` input.
#[derive(Debug, Default, clap::Args)]
pub struct FeatureFields {
    /// Feature title.
    #[arg(long, value_name = "TEXT")]
    pub title: Option<String>,
    /// Declare this step as a long-running standing `watch` task (no finish ETA).
    #[arg(long)]
    pub watch: bool,
    /// One-line trigger condition a standing `watch` task waits for.
    #[arg(long = "watch-for", value_name = "TEXT")]
    pub watch_for: Option<String>,
    /// Optional check-in cadence for a standing `watch` task (e.g. `30m`, `2h`);
    /// silence past `2x` this interval alerts.
    #[arg(long, value_name = "DURATION")]
    pub heartbeat: Option<String>,
    /// Milestone name.
    #[arg(long, value_name = "TEXT")]
    pub milestone: Option<String>,
    /// Slice name.
    #[arg(long, value_name = "TEXT")]
    pub slice: Option<String>,
    /// Demo kind (`screenshot`, `cli_transcript`, `preview_url`, `recording`, `diff`).
    #[arg(long = "demo-kind", value_name = "KIND")]
    pub demo_kind: Option<String>,
}

impl FeatureFields {
    /// The flags given, as JSON keys of a feature declaration.
    pub fn to_patch(&self) -> Result<serde_json::Map<String, serde_json::Value>> {
        let mut patch = serde_json::Map::new();
        for (key, value) in [
            ("title", &self.title),
            ("watch_for", &self.watch_for),
            ("milestone", &self.milestone),
            ("slice", &self.slice),
            ("demo_kind", &self.demo_kind),
        ] {
            if let Some(value) = value {
                patch.insert(key.to_owned(), serde_json::Value::from(value.as_str()));
            }
        }
        if self.watch {
            patch.insert("kind".to_owned(), serde_json::Value::from("watch"));
        }
        if let Some(heartbeat) = &self.heartbeat {
            let duration = parse_duration(heartbeat).map_err(|_| {
                AgendarError::validation_at(
                    "/heartbeat",
                    "invalid_duration",
                    format!("`{heartbeat}` is not a valid heartbeat duration (e.g. 30m, 2h)."),
                )
            })?;
            let secs = u32::try_from(duration.as_secs()).map_err(|_| {
                AgendarError::validation_at(
                    "/heartbeat",
                    "heartbeat_range",
                    "heartbeat duration is out of range.",
                )
            })?;
            patch.insert("heartbeat_s".to_owned(), serde_json::Value::from(secs));
        }
        Ok(patch)
    }
}

#[derive(Debug, Subcommand)]
pub enum ProgressCommand {
    /// Start an attempt (with an ETA for bounded tasks; omit `--eta` for
    /// standing `watch` tasks): a planned step, your own, or a free (abandoned)
    /// one. A step another agent still holds needs the owner's answer first:
    /// `ask --node <step> --takeover`, then `--applies`.
    Started {
        #[arg(long, value_name = "PATH")]
        node: String,
        #[arg(long, value_name = "MIN..MAX")]
        eta: Option<String>,
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
        /// An answer this work applies (repeatable); no ack needed first.
        #[arg(long, value_name = "ANSWER_ID")]
        applies: Vec<String>,
    },
    /// Mark the current attempt done, or reconcile an abandoned (free) step
    /// whose work is already merged (omit --attempt and pass --note with proof).
    Done {
        #[arg(long, value_name = "PATH")]
        node: String,
        #[arg(long, value_name = "ULID")]
        attempt: Option<String>,
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
    },
    /// Drop the current attempt, an unstarted step, or an abandoned (free)
    /// step that was superseded (omit --attempt and pass --note).
    Dropped {
        #[arg(long, value_name = "PATH")]
        node: String,
        #[arg(long, value_name = "ULID")]
        attempt: Option<String>,
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
    },
    /// Mark the current attempt verified with evidence.
    Verified {
        #[arg(long, value_name = "PATH")]
        node: String,
        #[arg(long, value_name = "ULID")]
        attempt: String,
        #[arg(long, value_name = "FILE|-")]
        json: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum BlobCommand {
    /// Publish one local file as a create-only content-addressed blob.
    Put {
        #[arg(value_name = "FILE")]
        file: PathBuf,
        #[arg(long, value_name = "EXT")]
        ext: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum IndexCommand {
    /// Rebuild the disposable index in place.
    Rebuild,
}

#[derive(Debug, Subcommand)]
pub enum UsageCommand {
    /// Read the logs now and print the host total, every project, the
    /// unattributed rest and whether they add up (JSON, numbers only).
    Audit {
        #[arg(long, default_value = "24h", value_parser = ["24h", "7d", "30d"])]
        window: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum StateCommand {
    /// Emit canonical State at one evaluation time (raw JSON, no envelope).
    Export {
        #[arg(long, value_name = "UTC")]
        as_of: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum PeerCommand {
    /// Start a 60s one-time pairing invitation and wait for one peer to join.
    Invite {
        /// Human label advertised to the joining peer.
        #[arg(long)]
        label: Option<String>,
        /// Optional host/IP override embedded in the pairing URI.
        #[arg(long)]
        addr: Option<String>,
        /// Invitation TTL in seconds (default 60).
        #[arg(long, default_value_t = 60)]
        ttl: u64,
    },
    /// Join an active pairing invitation (`agendar-pair://v1/...`).
    Join {
        /// Pairing URI emitted by `agendar peer invite`.
        uri: String,
        /// Human label advertised to the inviting peer.
        #[arg(long)]
        label: Option<String>,
        /// Optional static/Tailscale address (`host:port`) for direct reconnection.
        #[arg(long = "static-addr")]
        static_addr: Option<String>,
    },
    /// List pinned peers from `<data_dir>/peers.json`.
    List,
    /// Remove a pinned peer by `peer_id` or `label`.
    Remove {
        /// Peer ID or label to remove.
        peer: String,
    },
    /// Enable opt-in peer fast-sync (creates `<data_dir>/peer-cache/<vault_id>`).
    Enable {
        /// Optional fixed TCP listen port (default 0 = ephemeral; set only for static/Tailscale peering).
        #[arg(long)]
        port: Option<u16>,
    },
    /// Disable peer fast-sync (zero listening sockets, zero mDNS).
    Disable,
    /// Show peer fast-sync configuration, local peer ID, and paired peers count.
    Status,
    /// Run the peer fast-sync daemon in the foreground until interrupted.
    Serve {
        /// Override TCP listen port (default from config; 0 = ephemeral).
        #[arg(long)]
        port: Option<u16>,
        /// Disable LAN mDNS discovery (use static addresses / inbound only).
        #[arg(long)]
        no_mdns: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum SkillCommand {
    /// Print the exact embedded skill bytes.
    Print,
    /// Report the embedded skill version and digest.
    Info,
    /// Write the skill to the local data directory and link it into each
    /// agent's skills directory (a plan unless --yes).
    Install {
        /// Write and link; the default is a plan.
        #[arg(long)]
        yes: bool,
        /// Move another `agendar` skill install aside (backed up) and link ours.
        #[arg(long)]
        replace: bool,
    },
    /// The local copy against the embedded skill, and each agent's link.
    Status,
    /// Remove our links; --all also removes the local copy.
    Uninstall {
        #[arg(long)]
        all: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum HookCommand {
    SessionStart,
    /// A human prompt: new answers and reminders go into the agent's context.
    UserPromptSubmit,
    PostToolUse,
    Stop,
    /// Background (Claude Code `asyncRewake`): after a turn ends with a
    /// question open, wait for its answer and wake the session with it.
    Rewake,
    /// Observe-only: record whether this agent works or waits; prints nothing.
    /// Reads a Claude-style hook event (`hook_event_name`, `session_id`,
    /// `cwd`) on stdin unless `--state` names the state.
    Observe {
        /// The harness that runs the window (overrides `hook --harness`).
        #[arg(long, value_enum)]
        harness: Option<HarnessArg>,
        /// Report this state instead of reading a hook event on stdin.
        #[arg(long, value_enum)]
        state: Option<ObservedStateArg>,
        /// The window's own id (default: the hook input's `session_id`, else
        /// `HC_TERMINAL_ID`, else the parent process).
        #[arg(long, value_name = "ID")]
        id: Option<String>,
        /// The window's folder (default: the hook input's `cwd`, else the
        /// current folder).
        #[arg(long, value_name = "PATH")]
        cwd: Option<PathBuf>,
        /// A short tag shown with the window (default: `HC_TERMINAL_ID`).
        #[arg(long, value_name = "TAG")]
        context: Option<String>,
        /// The process that observes the window for its lifetime (the MCP
        /// server).
        #[arg(long, value_name = "PID", hide = true)]
        owner_pid: Option<u32>,
        /// With `--state ended` and `--session`: also end that session, unless
        /// another running window serves it (the MCP server closing).
        #[arg(long, hide = true)]
        end_session: bool,
    },
    /// Observe-only OSC 7501 program status (`ESC ] 7501 ; state=... ST`):
    /// one report (`--payload`, `--state`) or terminal output on stdin
    /// (`--stream`).
    Osc7501(crate::osc7501::Osc7501Args),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ObservedStateArg {
    Working,
    Waiting,
    Permission,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HarnessArg {
    #[value(name = "claude_code")]
    ClaudeCode,
    Codex,
    Generic,
    Pi,
    Herdr,
    #[value(name = "opencode")]
    OpenCode,
    Cursor,
    Dsh,
    Agy,
    Gemini,
}

impl From<HarnessArg> for Harness {
    fn from(value: HarnessArg) -> Self {
        match value {
            HarnessArg::ClaudeCode => Harness::ClaudeCode,
            HarnessArg::Codex => Harness::Codex,
            HarnessArg::Generic => Harness::Generic,
            HarnessArg::Pi => Harness::Pi,
            HarnessArg::Herdr => Harness::Herdr,
            HarnessArg::OpenCode => Harness::OpenCode,
            HarnessArg::Cursor => Harness::Cursor,
            HarnessArg::Dsh => Harness::Dsh,
            HarnessArg::Agy => Harness::Agy,
            HarnessArg::Gemini => Harness::Gemini,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    Auto,
    Assume,
    Ask,
}

impl From<ModeArg> for Mode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::Auto => Mode::Auto,
            ModeArg::Assume => Mode::Assume,
            ModeArg::Ask => Mode::Ask,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ReportKindArg {
    Proposal,
    Finding,
}

impl From<ReportKindArg> for ReportKind {
    fn from(value: ReportKindArg) -> Self {
        match value {
            ReportKindArg::Proposal => ReportKind::Proposal,
            ReportKindArg::Finding => ReportKind::Finding,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DomainArg {
    Arch,
    Code,
    Ux,
}

impl From<DomainArg> for Domain {
    fn from(value: DomainArg) -> Self {
        match value {
            DomainArg::Arch => Domain::Arch,
            DomainArg::Code => Domain::Code,
            DomainArg::Ux => Domain::Ux,
        }
    }
}

/// The command grammar with every text limit in `--help` taken from the
/// validator's own constants (`agendar schema` and the MCP tool schemas
/// print the same numbers), so the three never disagree.
pub fn command() -> clap::Command {
    use agendar_core::model::validate::{grace, limits};
    let aim = |soft: usize| format!("aim for ≤{soft} characters; up to {} accepted", grace(soft));
    let help = |text: &str, soft: usize| format!("{text} ({}).", aim(soft));
    let note = |command: clap::Command| {
        command.mut_arg("note", |arg| arg.help(help("A short note", limits::NOTE)))
    };
    <Cli as clap::CommandFactory>::command()
        .mut_subcommand("ask", |ask| {
            ask.mut_arg("question", |arg| {
                arg.help(help(
                    "Quick form: the question, with two to four --option",
                    limits::CARD_QUESTION,
                ))
            })
            .mut_arg("options", |arg| {
                arg.help(format!(
                    "Quick form: \"Label: what happens if chosen\" (label ≤{}, the rest ≤{}).",
                    limits::OPTION_LABEL,
                    limits::OPTION_CONSEQUENCE
                ))
            })
            .mut_arg("why", |arg| {
                arg.help(help(
                    "Quick form: why it is needed now",
                    limits::CARD_WHY_NOW,
                ))
            })
        })
        .mut_subcommand("pulse", |pulse| {
            pulse.mut_arg("message", |arg| {
                arg.help(help("What changed", limits::PULSE_MESSAGE))
            })
        })
        .mut_subcommand("report", |report| {
            report
                .mut_arg("title", |arg| {
                    arg.help(help("The report's title", limits::REPORT_TITLE))
                })
                .mut_arg("summary", |arg| {
                    arg.help(help("The summary the app shows", limits::REPORT_SUMMARY))
                })
        })
        .mut_subcommand("project", |project| {
            project.mut_subcommand("declare", |declare| {
                declare
                    .mut_arg("title", |arg| {
                        arg.help(help(
                            "Project title (first declaration only)",
                            limits::PROJECT_TITLE,
                        ))
                    })
                    .mut_arg("brief", |arg| {
                        arg.help(help("One-line brief", limits::PROJECT_BRIEF))
                    })
                    .mut_arg("goal", |arg| {
                        arg.help(help("The goal the project serves", limits::PROJECT_GOAL))
                    })
            })
        })
        .mut_subcommand("progress", |progress| {
            progress
                .mut_subcommand("started", note)
                .mut_subcommand("done", note)
                .mut_subcommand("dropped", note)
        })
}

/// Parse the process arguments with [`command`].
pub fn parse() -> std::result::Result<Cli, clap::Error> {
    let matches = command().try_get_matches()?;
    <Cli as clap::FromArgMatches>::from_arg_matches(&matches)
}

/// Resolved invocation context.
#[derive(Debug, Clone)]
pub struct Context {
    pub vault: PathBuf,
    pub data_dir: PathBuf,
    pub project: Option<ProjectSlug>,
    /// True when the project came from an explicit flag or environment value,
    /// not from the working directory's repository link.
    pub project_explicit: bool,
    pub session: Option<SessionId>,
    pub request_id: Option<String>,
    pub cached: bool,
    pub verbose: bool,
}

impl Context {
    /// Project or the typed context error.
    pub fn require_project(&self) -> Result<ProjectSlug> {
        self.project.clone().ok_or_else(|| {
            AgendarError::new(ErrorCode::Context, "Missing project.")
                .with_detail("missing_project")
                .with_hint(format!(
                    "Run `{} project link --repo <path> --project <slug>` from the repository, or pass --project.",
                    agendar_core::service::cli_token()
                ))
        })
    }

    /// Session or the typed context error.
    pub fn require_session(&self) -> Result<SessionId> {
        self.session.clone().ok_or_else(|| {
            AgendarError::new(ErrorCode::Context, "Missing session.")
                .with_detail("missing_session")
                .with_hint(format!(
                    "Run `{} init` or supply --session.",
                    agendar_core::service::cli_token()
                ))
        })
    }
}

/// Resolve the local data directory from flags, environment or the OS default.
pub fn resolve_data_root(cli: &Cli) -> Result<PathBuf> {
    match &cli.data_dir {
        Some(path) => Ok(path.clone()),
        None => match std::env::var_os("AGENDAR_DATA_DIR") {
            Some(value) => Ok(PathBuf::from(value)),
            None => agendar_core::runtime::LocalPaths::default_data_root(),
        },
    }
}

/// Selected Vault path from the flag, the environment or the local config.
/// `None` means the invocation selects no Vault: setup commands such as
/// `project link` run before one exists.
pub fn resolve_vault(cli: &Cli, config: &Config) -> Option<PathBuf> {
    if let Some(path) = &cli.vault {
        return Some(path.clone());
    }
    if let Some(value) = std::env::var_os("AGENDAR_VAULT") {
        return Some(PathBuf::from(value));
    }
    config.vault.as_ref().map(PathBuf::from)
}

/// Resolve flags, environment and the selected local configuration.
pub fn resolve(cli: &Cli) -> Result<Context> {
    let data_dir = resolve_data_root(cli)?;
    let config = if data_dir.exists() {
        Config::load_or_default(&data_dir)?
    } else {
        Config::default()
    };
    let vault = resolve_vault(cli, &config).ok_or_else(|| {
        AgendarError::new(ErrorCode::Context, "Missing Vault.")
            .with_detail("missing_vault")
            .with_hint(format!(
                "Run `{} init` or supply --vault.",
                agendar_core::service::cli_token()
            ))
    })?;
    let (project, project_explicit) = match &cli.project {
        Some(value) => (Some(ProjectSlug::parse(value)?), true),
        None => match std::env::var("AGENDAR_PROJECT") {
            Ok(value) if !value.trim().is_empty() => (Some(ProjectSlug::parse(&value)?), true),
            _ => (
                std::env::current_dir()
                    .ok()
                    .and_then(|cwd| config.project_for_cwd(&cwd)),
                false,
            ),
        },
    };
    let session = match &cli.session {
        Some(value) => Some(SessionId::parse(value)?),
        None => match std::env::var("AGENDAR_SESSION") {
            Ok(value) if !value.trim().is_empty() => Some(SessionId::parse(&value)?),
            _ => None,
        },
    };
    let request_id = match &cli.request_id {
        Some(value) => Some(parse_request_id(value)?),
        None => None,
    };
    Ok(Context {
        vault,
        data_dir,
        project,
        project_explicit,
        session,
        request_id,
        cached: cli.cached,
        verbose: cli.verbose,
    })
}

/// Parse `MIN..MAX` durations (`30m..1h`) into seconds.
pub fn parse_eta(value: &str) -> Result<EtaRange> {
    let (minimum, maximum) = value.split_once("..").ok_or_else(|| {
        AgendarError::new(ErrorCode::Usage, "Invalid argument: --eta.")
            .with_field("/eta")
            .with_detail("eta_syntax")
            .with_hint("Example: --eta 30m..1h")
    })?;
    let range = EtaRange {
        min_s: parse_duration_seconds(minimum, "/eta/min_s")?,
        max_s: parse_duration_seconds(maximum, "/eta/max_s")?,
    };
    range.validate("/eta")?;
    Ok(range)
}

/// A request id is any short key the agent can repeat on a retry, such as
/// `start-core-wake-1` (a ULID still works). The journal scopes it to the
/// session, so two agents picking the same key never collide.
pub fn parse_request_id(value: &str) -> Result<String> {
    let valid = (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'));
    if valid {
        Ok(value.to_owned())
    } else {
        Err(AgendarError::new(ErrorCode::Usage, "Invalid argument: --request-id.")
            .with_field("/request_id")
            .with_detail("request_id_syntax")
            .with_hint(
                "Use 1..=64 letters, digits, `.`, `_`, `:` or `-` that you can repeat on a retry, \
                 such as start-core-wake-1.",
            ))
    }
}

/// Parse a CLI duration (`45s`, `5m`, `1h`, `2d`, or compound `1h30m`).
pub fn parse_duration(value: &str) -> Result<Duration> {
    let seconds = parse_duration_seconds(value, "/timeout")?;
    Ok(Duration::from_secs(u64::from(seconds.get())))
}

/// One or more `<amount><unit>` parts with units in d, h, m, s order, each at
/// most once: `90m`, `1h30m`, `2d4h`, `1h05m`. The first amount has no leading
/// zero; a later one may be zero-padded to two digits.
fn parse_duration_seconds(value: &str, field: &str) -> Result<Seconds> {
    const UNITS: [(u8, u32); 4] = [(b'd', 86_400), (b'h', 3_600), (b'm', 60), (b's', 1)];
    let bytes = value.as_bytes();
    let mut total: u32 = 0;
    let mut next_unit = 0;
    let mut start = 0;
    while start < bytes.len() {
        let digits_end = bytes[start..]
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .map(|offset| start + offset)
            .ok_or_else(|| duration_error(value, field))?;
        let digits = &value[start..digits_end];
        let padded = start > 0 && digits.len() == 2;
        if digits.is_empty() || (digits.len() > 1 && digits.starts_with('0') && !padded) {
            return Err(duration_error(value, field));
        }
        let unit = bytes[digits_end];
        let Some(index) = UNITS[next_unit..]
            .iter()
            .position(|(name, _)| *name == unit)
            .map(|offset| next_unit + offset)
        else {
            return Err(duration_error(value, field));
        };
        let amount: u32 = digits.parse().map_err(|_| duration_error(value, field))?;
        total = amount
            .checked_mul(UNITS[index].1)
            .and_then(|seconds| total.checked_add(seconds))
            .ok_or_else(|| duration_error(value, field))?;
        next_unit = index + 1;
        start = digits_end + 1;
    }
    if start == 0 {
        return Err(duration_error(value, field));
    }
    Seconds::new(total).map_err(|_| duration_error(value, field))
}

fn duration_error(value: &str, field: &str) -> AgendarError {
    AgendarError::new(ErrorCode::Usage, format!("Invalid argument: {field}."))
        .with_field(field)
        .with_detail("duration_syntax")
        .with_hint(format!(
            "{field} must be a positive whole duration such as 30s, 5m, 1h, 1h30m or 2d; got `{value}`."
        ))
}

/// Typed input for `progress verified`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedInput {
    pub evidence: Vec<agendar_core::model::CriterionResult>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eta_ranges_use_the_documented_duration_grammar() {
        let range = parse_eta("30m..1h").expect("valid range");
        assert_eq!(range.min_s.get(), 1_800);
        assert_eq!(range.max_s.get(), 3_600);
        assert!(parse_eta("1h..30m").is_err(), "reversed range");
        assert!(parse_eta("0s..1h").is_err(), "zero minimum");
        assert!(parse_eta("1.5h..2h").is_err(), "decimals are rejected");
        assert!(parse_eta("01m..2m").is_err(), "leading zero is rejected");
        assert!(parse_eta("1h").is_err(), "missing range separator");
    }

    #[test]
    fn request_ids_are_short_repeatable_keys() {
        assert_eq!(
            parse_request_id("start-core-wake-1").expect("key"),
            "start-core-wake-1"
        );
        assert!(
            parse_request_id("01J00000000000000000000001").is_ok(),
            "a ULID works"
        );
        assert!(parse_request_id("ask:core/wake").is_err(), "no slashes");
        assert!(parse_request_id("two words").is_err());
        assert!(parse_request_id("").is_err());
        assert!(parse_request_id(&"k".repeat(65)).is_err());
    }

    #[test]
    fn compound_durations_add_their_parts_in_unit_order() {
        let range = parse_eta("45m..1h30m").expect("compound range");
        assert_eq!(range.max_s.get(), 5_400);
        assert_eq!(parse_duration("2d4h").expect("2d4h").as_secs(), 187_200);
        assert_eq!(parse_duration("1h05m").expect("padded").as_secs(), 3_900);
        assert_eq!(parse_duration("1m30s").expect("1m30s").as_secs(), 90);
        assert!(parse_duration("30m1h").is_err(), "units must descend");
        assert!(parse_duration("1h1h").is_err(), "a unit appears once");
        assert!(
            parse_duration("1h005m").is_err(),
            "pad to two digits at most"
        );
        assert!(parse_duration("1h30").is_err(), "every part needs a unit");
        assert!(
            parse_duration("h30m").is_err(),
            "every part needs an amount"
        );
        assert!(parse_duration("0h0m").is_err(), "zero total");
        assert!(parse_duration("").is_err());
    }

    #[test]
    fn wait_timeouts_use_the_same_grammar() {
        assert_eq!(parse_duration("2d").expect("two days").as_secs(), 172_800);
        assert_eq!(parse_duration("45s").expect("45 seconds").as_secs(), 45);
        assert!(parse_duration("0s").is_err());
        assert!(parse_duration("5").is_err());
        assert!(parse_duration("-5s").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn hook_prefix_quoting_survives_spaces_and_quotes() {
        use agendar_core::service::shell_quote;
        assert_eq!(shell_quote("/tmp/a b"), "'/tmp/a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }
}
