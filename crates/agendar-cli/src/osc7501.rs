use std::io::{Read, Write};
use std::path::PathBuf;

use clap::{ArgGroup, Args, ValueEnum};
use serde_json::{Value, json};

use agendar_core::error::{AgendarError, ErrorCode};
use agendar_core::model::{Harness, ProjectSlug, SessionId};
use agendar_core::runtime::Config;
use agendar_core::runtime::osc7501::{
    Osc7501BlockKind, Osc7501Event, Osc7501State, Osc7501Status, Osc7501StreamParser,
    parse_osc7501_payload,
};
use agendar_core::runtime::presence::{self, Observation, Osc7501Source};
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock};

use crate::args::{Cli, HarnessArg};
use crate::output;

const COMMAND: &str = "hook osc7501";

#[derive(Debug, Args)]
#[command(group(
    ArgGroup::new("input")
        .required(true)
        .args(["payload", "state", "stream"])
))]
pub struct Osc7501Args {
    /// The harness in the window (default: the report's `app` when Agendar
    /// knows it, else generic).
    #[arg(long, value_enum)]
    pub harness: Option<HarnessArg>,
    /// The window's folder (default: the current folder).
    #[arg(long, value_name = "PATH")]
    pub cwd: Option<PathBuf>,
    /// A stable id of the window (default: `HC_TERMINAL_ID`,
    /// `RUNNER_SESSION_ID`, `TMUX_PANE`, else the parent process).
    #[arg(long, value_name = "ID")]
    pub key: Option<String>,
    /// The harness process.
    #[arg(long, value_name = "PID")]
    pub pid: Option<u32>,
    /// A short tag shown with the window (default: `HC_TERMINAL_ID`).
    #[arg(long, value_name = "TAG")]
    pub context: Option<String>,
    /// One OSC 7501 parameter string (`state=working:app=codex`), with or
    /// without its `7501;` prefix and escape wrapper.
    #[arg(long, value_name = "PARAMS")]
    pub payload: Option<String>,
    /// Report this state instead of a payload.
    #[arg(long, value_enum)]
    pub state: Option<Osc7501StateArg>,
    /// Why the window is blocked (with `--state blocked`).
    #[arg(long, value_enum, requires = "state")]
    pub kind: Option<Osc7501KindArg>,
    /// Read raw terminal output on stdin until it ends; the window ends with it.
    #[arg(long)]
    pub stream: bool,
    /// With `--stream`: copy stdin to stdout byte for byte.
    #[arg(long, requires = "stream")]
    pub passthrough: bool,
    /// Print nothing and always exit 0.
    #[arg(long)]
    pub quiet: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Osc7501StateArg {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Osc7501KindArg {
    Permission,
    Question,
    Auth,
}

/// Where and how this invocation records.
struct Recorder<'a> {
    cli: &'a Cli,
    root: Option<PathBuf>,
    config: Config,
    project: Option<ProjectSlug>,
    source: Osc7501Source,
    explicit_pid: bool,
    /// A wake dispatcher is never observed (it still passes bytes through).
    silent: bool,
}

impl<'a> Recorder<'a> {
    fn new(cli: &'a Cli, args: &Osc7501Args) -> Self {
        let env = |name: &str| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
        };
        let terminal = env("HC_TERMINAL_ID");
        let id = args
            .key
            .clone()
            .or_else(|| terminal.clone())
            .or_else(|| env("RUNNER_SESSION_ID"))
            .or_else(|| env("TMUX_PANE"))
            .or_else(|| {
                agendar_core::runtime::sessions::process_parent(std::process::id())
                    .map(|(parent, _)| format!("pid-{parent}"))
            })
            .unwrap_or_else(|| format!("pid-{}", std::process::id()));
        let cwd = args
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let mut source = Osc7501Source::new(id, args.harness.map(Harness::from), cwd);
        source.pid = args.pid;
        source.context = args.context.clone().or(terminal);
        source.session = cli
            .session
            .as_deref()
            .and_then(|session| SessionId::parse(session).ok());
        let root = crate::args::resolve_data_root(cli).ok();
        let config = root
            .as_deref()
            .filter(|root| root.exists())
            .and_then(|root| Config::load_or_default(root).ok())
            .unwrap_or_default();
        let project = config.project_for_cwd(&source.cwd);
        Self {
            cli,
            root,
            config,
            project,
            source,
            explicit_pid: args.pid.is_some(),
            silent: crate::hooks::is_dispatcher_role(),
        }
    }

    /// Record one event; returns whether it was written. Failures are
    /// swallowed: watching never breaks the window it watches.
    fn record(&mut self, event: &Osc7501Event) -> bool {
        let root = match (&self.root, self.silent) {
            (Some(root), false) => root.clone(),
            _ => {
                self.source.observe(event);
                return false;
            }
        };
        if !self.explicit_pid && self.source.pid.is_none() && self.source.harness.is_some() {
            self.source.pid =
                agendar_core::runtime::sessions::find_harness_process_for(self.source.harness())
                    .map(|(pid, _)| pid);
        }
        let now = SystemClock.now();
        let written = match self.project.clone() {
            Some(project) => {
                let (cli, config, pid) = (self.cli, &self.config, self.source.pid);
                let data_root = root.clone();
                presence::record_osc7501(
                    &root,
                    &mut self.source,
                    event,
                    now,
                    Some(move |body| {
                        let service = crate::args::resolve_vault(cli, config)
                            .and_then(|vault| Service::open(&vault, &data_root).ok())
                            .ok_or_else(|| {
                                AgendarError::new(ErrorCode::Context, "Missing Vault.")
                                    .with_detail("missing_vault")
                            })?;
                        service
                            .append_session_observed(&project, body, pid)
                            .map(|_| ())
                    }),
                )
            }
            None => presence::record_osc7501(
                &root,
                &mut self.source,
                event,
                now,
                None::<fn(agendar_core::model::SessionObserved) -> agendar_core::error::Result<()>>,
            ),
        };
        written.unwrap_or(false)
    }
}

fn observed_name(observation: Option<&Observation>) -> Value {
    observation.map_or(Value::Null, |observation| {
        json!(observation.observed_state())
    })
}

/// The report `--state` / `--kind` describe.
fn state_event(state: Osc7501StateArg, kind: Option<Osc7501KindArg>) -> Osc7501Event {
    let kind = kind.map(|kind| match kind {
        Osc7501KindArg::Permission => Osc7501BlockKind::Permission,
        Osc7501KindArg::Question => Osc7501BlockKind::Question,
        Osc7501KindArg::Auth => Osc7501BlockKind::Auth,
    });
    Osc7501Event::Status(Osc7501Status {
        state: match state {
            Osc7501StateArg::Idle => Osc7501State::Idle,
            Osc7501StateArg::Working => Osc7501State::Working,
            Osc7501StateArg::Blocked => Osc7501State::Blocked { kind },
            Osc7501StateArg::Done => Osc7501State::Done,
            Osc7501StateArg::Error => Osc7501State::Error,
            Osc7501StateArg::Clear => Osc7501State::Clear,
        },
        id: String::new(),
        app: None,
        progress: None,
        title: None,
        message: None,
    })
}

pub fn run_osc7501(cli: &Cli, args: &Osc7501Args) -> i32 {
    let mut recorder = Recorder::new(cli, args);
    if args.stream {
        return run_stream(&mut recorder, args);
    }
    let event = match (&args.payload, args.state) {
        (Some(payload), _) => parse_osc7501_payload(payload),
        (None, Some(state)) => Some(state_event(state, args.kind)),
        (None, None) => None,
    };
    let Some(event) = event else {
        if args.quiet {
            return 0;
        }
        return output::error(
            &AgendarError::new(ErrorCode::Validation, "Not a valid OSC 7501 report.")
                .with_field("payload"),
        );
    };
    let recorded = recorder.record(&event);
    let observation =
        matches!(event, Osc7501Event::Status(_)).then(|| recorder.source.observation());
    if args.quiet {
        return 0;
    }
    let (kind, state, block) = match &event {
        Osc7501Event::Query => ("query", Value::Null, Value::Null),
        Osc7501Event::Status(status) => (
            "status",
            json!(status.state.as_str()),
            match status.state {
                Osc7501State::Blocked { kind } => json!(kind),
                _ => Value::Null,
            },
        ),
    };
    output::success(
        COMMAND,
        json!({
            "event": kind,
            "state": state,
            "kind": block,
            "observed": observed_name(observation.as_ref()),
            "harness": presence::harness_name(recorder.source.harness()),
            "recorded": recorded,
        }),
        None,
    )
}

fn run_stream(recorder: &mut Recorder<'_>, args: &Osc7501Args) -> i32 {
    let mut parser = Osc7501StreamParser::new();
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let mut mirror = args.passthrough;
    let mut buffer = vec![0u8; 8192];
    let (mut reports, mut written) = (0usize, 0usize);
    let mut last = None;
    loop {
        let read = match stdin.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let chunk = &buffer[..read];
        if mirror && (stdout.write_all(chunk).is_err() || stdout.flush().is_err()) {
            mirror = false;
        }
        for event in parser.feed(chunk) {
            written += usize::from(recorder.record(&event));
            if matches!(event, Osc7501Event::Status(_)) {
                reports += 1;
                last = Some(recorder.source.observation());
            }
        }
    }
    if reports > 0 {
        let end = state_event(Osc7501StateArg::Clear, None);
        written += usize::from(recorder.record(&end));
        last = Some(recorder.source.observation());
    }
    if args.quiet || args.passthrough {
        return 0;
    }
    output::success(
        COMMAND,
        json!({
            "reports": reports,
            "recorded": written,
            "observed": observed_name(last.as_ref()),
            "harness": presence::harness_name(recorder.source.harness()),
        }),
        None,
    )
}
