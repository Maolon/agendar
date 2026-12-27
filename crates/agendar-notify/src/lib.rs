#![deny(unsafe_op_in_unsafe_fn)]

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};

#[cfg(all(unix, not(target_os = "macos")))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

pub const EVENT_CAPACITY: usize = 16;
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_BODY_CHARS: usize = 400;
pub const MAX_ACTION_LABEL_CHARS: usize = 40;
pub const MAX_CHOICES: usize = 3;
pub const MAX_APP_ID_CHARS: usize = 128;
pub const ARGUMENT_VERSION: &str = "v=1";

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NoticeId(String);

impl NoticeId {
    pub const LEN: usize = 32;

    pub fn parse(raw: &str) -> Result<Self, NotifyError> {
        if raw.len() != Self::LEN {
            return Err(NotifyError::InvalidId);
        }
        if !raw
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(NotifyError::InvalidId);
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn new(raw: impl Into<String>) -> Result<Self, NotifyError> {
        Self::parse(&raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NoticeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for NoticeId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoticeAction {
    Open,
    Choose(u8),
}

impl NoticeAction {
    pub const WIRE_OPEN: &'static str = "open";
    pub const WIRE_CHOOSE: [&'static str; MAX_CHOICES] = ["choose-0", "choose-1", "choose-2"];
    pub const WIRE_APPROVE: &'static str = "approve";

    pub fn parse(raw: &str) -> Option<Self> {
        if raw == Self::WIRE_OPEN {
            return Some(Self::Open);
        }
        if raw == Self::WIRE_APPROVE {
            return Some(Self::Choose(0));
        }
        Self::WIRE_CHOOSE
            .iter()
            .position(|wire| *wire == raw)
            .and_then(|index| u8::try_from(index).ok())
            .map(Self::Choose)
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::Open => Self::WIRE_OPEN,
            Self::Choose(index) => Self::WIRE_CHOOSE
                .get(usize::from(index))
                .copied()
                .unwrap_or(Self::WIRE_OPEN),
        }
    }

    pub fn arguments(self, id: &NoticeId) -> String {
        format!(
            "{}&notice={}&action={}",
            ARGUMENT_VERSION,
            id.as_str(),
            self.wire()
        )
    }
}

impl fmt::Display for NoticeAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.wire())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeEvent {
    pub id: NoticeId,
    pub action: NoticeAction,
}

pub fn parse_arguments(raw: &str) -> Result<NoticeEvent, NotifyError> {
    let mut parts = raw.split('&');

    let version = parts.next().ok_or(NotifyError::InvalidArguments)?;
    if version != ARGUMENT_VERSION {
        return Err(NotifyError::InvalidArguments);
    }

    let notice = parts.next().ok_or(NotifyError::InvalidArguments)?;
    let notice = notice
        .strip_prefix("notice=")
        .ok_or(NotifyError::InvalidArguments)?;
    let id = NoticeId::parse(notice).map_err(|_| NotifyError::InvalidArguments)?;

    let action = parts.next().ok_or(NotifyError::InvalidArguments)?;
    let action = action
        .strip_prefix("action=")
        .ok_or(NotifyError::InvalidArguments)?;
    let action = NoticeAction::parse(action).ok_or(NotifyError::InvalidArguments)?;

    if parts.next().is_some() {
        return Err(NotifyError::InvalidArguments);
    }

    Ok(NoticeEvent { id, action })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: NoticeId,
    pub title: String,
    pub body: String,
    pub choices: Vec<String>,
    pub sound: bool,
}

impl Notice {
    pub fn new(
        id: NoticeId,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Result<Self, NotifyError> {
        let notice = Self {
            id,
            title: title.into(),
            body: body.into(),
            choices: Vec::new(),
            sound: true,
        };
        notice.validate()?;
        Ok(notice)
    }

    pub fn with_choices(
        mut self,
        labels: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Self, NotifyError> {
        self.choices = labels.into_iter().map(Into::into).collect();
        self.validate()?;
        Ok(self)
    }

    pub fn with_sound(mut self, sound: bool) -> Self {
        self.sound = sound;
        self
    }

    pub fn validate(&self) -> Result<(), NotifyError> {
        if self.title.is_empty() {
            return Err(NotifyError::InvalidNotice("title must not be empty"));
        }
        if self.title.chars().any(char::is_control) {
            return Err(NotifyError::InvalidNotice(
                "title contains control characters",
            ));
        }
        if self.title.chars().count() > MAX_TITLE_CHARS {
            return Err(NotifyError::InvalidNotice("title is too long"));
        }
        if self
            .body
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
        {
            return Err(NotifyError::InvalidNotice(
                "body contains control characters",
            ));
        }
        if self.body.chars().count() > MAX_BODY_CHARS {
            return Err(NotifyError::InvalidNotice("body is too long"));
        }
        if self.choices.len() > MAX_CHOICES {
            return Err(NotifyError::InvalidNotice("too many choices"));
        }
        for label in &self.choices {
            if label.is_empty() {
                return Err(NotifyError::InvalidNotice("choice label must not be empty"));
            }
            if label.chars().any(char::is_control) {
                return Err(NotifyError::InvalidNotice(
                    "choice label contains control characters",
                ));
            }
            if label.chars().count() > MAX_ACTION_LABEL_CHARS {
                return Err(NotifyError::InvalidNotice("choice label is too long"));
            }
        }
        Ok(())
    }

    pub fn offers(&self, action: NoticeAction) -> bool {
        match action {
            NoticeAction::Open => true,
            NoticeAction::Choose(index) => usize::from(index) < self.choices.len(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capability {
    Available { actions: bool },
    Unavailable(String),
}

impl Capability {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Available { .. } => None,
            Self::Unavailable(reason) => Some(reason),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotifyError {
    InvalidId,
    InvalidArguments,
    InvalidNotice(&'static str),
    InvalidAppId,
    Unavailable(String),
    Shutdown,
    LiveLimit,
    Backend(String),
}

impl fmt::Display for NotifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId => f.write_str("notice id must be 32 lowercase hex characters"),
            Self::InvalidArguments => f.write_str("notification arguments are malformed"),
            Self::InvalidNotice(reason) => write!(f, "invalid notification: {reason}"),
            Self::InvalidAppId => f.write_str("application identifier is malformed"),
            Self::Unavailable(reason) => write!(f, "notifications unavailable: {reason}"),
            Self::Shutdown => f.write_str("notifier is shut down"),
            Self::LiveLimit => f.write_str("too many notifications are still live"),
            Self::Backend(reason) => write!(f, "notification backend failed: {reason}"),
        }
    }
}

impl std::error::Error for NotifyError {}

fn validate_app_id(app_id: &str) -> Result<(), NotifyError> {
    if app_id.is_empty()
        || app_id.chars().count() > MAX_APP_ID_CHARS
        || app_id.chars().any(char::is_control)
    {
        return Err(NotifyError::InvalidAppId);
    }
    Ok(())
}

pub(crate) struct Ingress {
    sender: SyncSender<NoticeEvent>,
    closed: AtomicBool,
    degraded: AtomicBool,
}

impl Ingress {
    fn new(sender: SyncSender<NoticeEvent>) -> Self {
        Self {
            sender,
            closed: AtomicBool::new(false),
            degraded: AtomicBool::new(false),
        }
    }

    pub(crate) fn emit(&self, event: NoticeEvent) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        match self.sender.try_send(event) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => self.mark_degraded(),
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    pub(crate) fn mark_degraded(&self) {
        self.degraded.store(true, Ordering::Release);
    }

    fn is_degraded(&self) -> bool {
        self.degraded.load(Ordering::Acquire)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
}

pub(crate) trait Transport: Send + Sync {
    fn capability(&self) -> Capability;

    fn show(&self, notice: &Notice) -> Result<(), NotifyError>;

    fn withdraw(&self, id: &NoticeId) -> Result<(), NotifyError>;

    fn shutdown(&self);

    fn prepare(&self, _notice: &Notice) {}

    fn last_error(&self) -> Option<String> {
        None
    }

    fn refresh(&self) {}
}

#[cfg(not(any(target_os = "macos", windows, all(unix, not(target_os = "macos")))))]
struct UnavailableTransport {
    reason: String,
}

#[cfg(not(any(target_os = "macos", windows, all(unix, not(target_os = "macos")))))]
impl Transport for UnavailableTransport {
    fn capability(&self) -> Capability {
        Capability::Unavailable(self.reason.clone())
    }

    fn show(&self, _notice: &Notice) -> Result<(), NotifyError> {
        Err(NotifyError::Unavailable(self.reason.clone()))
    }

    fn withdraw(&self, _id: &NoticeId) -> Result<(), NotifyError> {
        Err(NotifyError::Unavailable(self.reason.clone()))
    }

    fn shutdown(&self) {}
}

#[cfg(target_os = "macos")]
fn platform_start(app_id: &str, ingress: Arc<Ingress>) -> Box<dyn Transport> {
    macos::start(app_id, ingress)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_start(app_id: &str, ingress: Arc<Ingress>) -> Box<dyn Transport> {
    linux::start(app_id, ingress)
}

#[cfg(windows)]
fn platform_start(app_id: &str, ingress: Arc<Ingress>) -> Box<dyn Transport> {
    windows::start(app_id, ingress)
}

#[cfg(not(any(target_os = "macos", windows, all(unix, not(target_os = "macos")))))]
fn platform_start(_app_id: &str, _ingress: Arc<Ingress>) -> Box<dyn Transport> {
    Box::new(UnavailableTransport {
        reason: "no native notification backend for this platform".to_owned(),
    })
}

pub struct Notifier {
    ingress: Arc<Ingress>,
    transport: Box<dyn Transport>,
}

impl Notifier {
    pub fn start(app_id: &str) -> Result<(Self, Receiver<NoticeEvent>), NotifyError> {
        validate_app_id(app_id)?;
        let (sender, receiver) = mpsc::sync_channel(EVENT_CAPACITY);
        let ingress = Arc::new(Ingress::new(sender));
        let transport = platform_start(app_id, Arc::clone(&ingress));
        Ok((Self { ingress, transport }, receiver))
    }

    pub fn capability(&self) -> Capability {
        if self.ingress.is_degraded() {
            return Capability::Unavailable(
                "notification event queue overflowed; actions are no longer reported".to_owned(),
            );
        }
        self.transport.capability()
    }

    pub fn prepare(&self, notice: &Notice) -> Result<(), NotifyError> {
        notice.validate()?;
        self.transport.prepare(notice);
        Ok(())
    }

    pub fn last_error(&self) -> Option<String> {
        self.transport.last_error()
    }

    pub fn refresh(&self) {
        self.transport.refresh();
    }

    pub fn is_degraded(&self) -> bool {
        self.ingress.is_degraded()
    }

    pub fn show(&self, notice: Notice) -> Result<(), NotifyError> {
        if self.ingress.is_closed() {
            return Err(NotifyError::Shutdown);
        }
        notice.validate()?;
        if let Capability::Unavailable(reason) = self.capability() {
            return Err(NotifyError::Unavailable(reason));
        }
        self.transport.show(&notice)
    }

    pub fn withdraw(&self, id: &NoticeId) -> Result<(), NotifyError> {
        if self.ingress.is_closed() {
            return Err(NotifyError::Shutdown);
        }
        self.transport.withdraw(id)
    }

    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        self.ingress.close();
        self.transport.shutdown();
    }
}

#[cfg(feature = "fake")]
mod fake {
    use std::sync::{Mutex, PoisonError};

    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum FakeCall {
        Show {
            notice: Notice,
            choices: Vec<String>,
        },
        Withdraw(NoticeId),
        Shutdown,
    }

    pub struct FakeBackend {
        ingress: Arc<Ingress>,
        capability: Mutex<Capability>,
        calls: Mutex<Vec<FakeCall>>,
        shown: Mutex<Vec<Notice>>,
    }

    impl FakeBackend {
        fn new(ingress: Arc<Ingress>) -> Self {
            Self {
                ingress,
                capability: Mutex::new(Capability::Available { actions: true }),
                calls: Mutex::new(Vec::new()),
                shown: Mutex::new(Vec::new()),
            }
        }

        pub fn deliver(&self, id: &NoticeId, action: NoticeAction) {
            self.ingress.emit(NoticeEvent {
                id: id.clone(),
                action,
            });
        }

        pub fn deliver_arguments(&self, raw: &str) {
            if let Ok(event) = crate::parse_arguments(raw) {
                self.ingress.emit(event);
            }
        }

        pub fn set_capability(&self, capability: Capability) {
            *self
                .capability
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = capability;
        }

        pub fn calls(&self) -> Vec<FakeCall> {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        pub fn shown(&self) -> Vec<Notice> {
            self.shown
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    struct FakeTransport(Arc<FakeBackend>);

    impl Transport for FakeTransport {
        fn capability(&self) -> Capability {
            self.0
                .capability
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        fn show(&self, notice: &Notice) -> Result<(), NotifyError> {
            if let Capability::Unavailable(reason) = self.capability() {
                return Err(NotifyError::Unavailable(reason));
            }
            self.0
                .calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(FakeCall::Show {
                    notice: notice.clone(),
                    choices: notice.choices.clone(),
                });
            self.0
                .shown
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(notice.clone());
            Ok(())
        }

        fn withdraw(&self, id: &NoticeId) -> Result<(), NotifyError> {
            if let Capability::Unavailable(reason) = self.capability() {
                return Err(NotifyError::Unavailable(reason));
            }
            self.0
                .calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(FakeCall::Withdraw(id.clone()));
            self.0
                .shown
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|notice| &notice.id != id);
            Ok(())
        }

        fn shutdown(&self) {
            self.0
                .calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(FakeCall::Shutdown);
        }
    }

    pub fn start_fake(
        app_id: &str,
    ) -> Result<(Notifier, Receiver<NoticeEvent>, Arc<FakeBackend>), NotifyError> {
        validate_app_id(app_id)?;
        let (sender, receiver) = mpsc::sync_channel(EVENT_CAPACITY);
        let ingress = Arc::new(Ingress::new(sender));
        let backend = Arc::new(FakeBackend::new(Arc::clone(&ingress)));
        let notifier = Notifier {
            ingress,
            transport: Box::new(FakeTransport(Arc::clone(&backend))),
        };
        Ok((notifier, receiver, backend))
    }
}

#[cfg(feature = "fake")]
pub use fake::{FakeBackend, FakeCall, start_fake};
