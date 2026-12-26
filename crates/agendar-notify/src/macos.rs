use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSError, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
    UNNotificationCategoryOptions, UNNotificationDefaultActionIdentifier,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};

use crate::{
    Capability, Ingress, Notice, NoticeAction, NoticeEvent, NoticeId, NotifyError, Transport,
};

const CATEGORY_OPEN: &str = "agendar.open";
const MAX_CATEGORIES: usize = 16;
const OPEN_LABEL: &str = "Open";
const AUTH_UNKNOWN: u8 = 0;
const AUTH_GRANTED: u8 = 1;
const AUTH_DENIED: u8 = 2;
const LIVE_LIMIT: usize = 8;
const NOT_BUNDLED: &str =
    "Agendar is not running from an app bundle, so UserNotifications has no identity";
const NOT_MAIN_THREAD: &str =
    "macOS notifications must be started on the native main thread before launch completes";
const MAIN_THREAD_ONLY: &str = "macOS notifications must be shown on the native main thread";

struct DelegateIvars {
    ingress: Arc<Ingress>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "AgendarNotifyDelegate"]
    #[ivars = DelegateIvars]
    struct NotifyDelegate;

    unsafe impl NSObjectProtocol for NotifyDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotifyDelegate {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive_response(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion_handler: &DynBlock<dyn Fn()>,
        ) {
            contain_panic(&self.ivars().ingress, || self.decode(response));
            contain_panic(&self.ivars().ingress, || completion_handler.call(()));
        }

        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion_handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            contain_panic(&self.ivars().ingress, || {
                completion_handler.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound,));
            });
        }
    }
);

fn contain_panic(ingress: &Arc<Ingress>, step: impl FnOnce()) -> bool {
    if catch_unwind(AssertUnwindSafe(step)).is_err() {
        ingress.mark_degraded();
        return false;
    }
    true
}

impl NotifyDelegate {
    fn decode(&self, response: &UNNotificationResponse) {
        let identifier = response.actionIdentifier().to_string();
        let Some(action) = action_from_identifier(&identifier) else {
            return;
        };
        let request = response.notification().request();
        let raw_id = request.identifier().to_string();
        let Ok(id) = NoticeId::parse(&raw_id) else {
            return;
        };
        self.ivars().ingress.emit(NoticeEvent { id, action });
    }
}

fn default_action_identifier() -> String {
    unsafe { UNNotificationDefaultActionIdentifier }.to_string()
}

fn action_from_identifier(identifier: &str) -> Option<NoticeAction> {
    if let Some(action) = NoticeAction::parse(identifier) {
        return Some(action);
    }
    if identifier == default_action_identifier() {
        return Some(NoticeAction::Open);
    }
    None
}

fn choice_category_id(choices: &[String]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    choices.hash(&mut hasher);
    format!("agendar.c.{:016x}", hasher.finish())
}

fn open_action() -> Retained<UNNotificationAction> {
    UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str(NoticeAction::WIRE_OPEN),
        &NSString::from_str(OPEN_LABEL),
        UNNotificationActionOptions::Foreground,
    )
}

fn category(
    id: &str,
    actions: &[Retained<UNNotificationAction>],
) -> Retained<UNNotificationCategory> {
    let refs: Vec<&UNNotificationAction> = actions.iter().map(|action| &**action).collect();
    UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str(id),
        &NSArray::from_slice(&refs),
        &NSArray::<NSString>::from_slice(&[]),
        UNNotificationCategoryOptions::empty(),
    )
}

fn choice_category(id: &str, choices: &[String]) -> Retained<UNNotificationCategory> {
    let mut actions = vec![open_action()];
    for (index, label) in choices.iter().enumerate() {
        let Some(wire) = NoticeAction::WIRE_CHOOSE.get(index) else {
            break;
        };
        actions.push(UNNotificationAction::actionWithIdentifier_title_options(
            &NSString::from_str(wire),
            &NSString::from_str(label),
            UNNotificationActionOptions::AuthenticationRequired,
        ));
    }
    category(id, &actions)
}

fn create_delegate(ingress: Arc<Ingress>) -> Retained<NotifyDelegate> {
    let allocated = NotifyDelegate::alloc().set_ivars(DelegateIvars { ingress });
    unsafe { msg_send![super(allocated), init] }
}

fn install_categories(center: &UNUserNotificationCenter) -> Retained<UNNotificationCategory> {
    let open_only = category(CATEGORY_OPEN, &[open_action()]);
    center.setNotificationCategories(&NSSet::from_slice(&[&*open_only]));
    open_only
}

fn request_authorization(center: &UNUserNotificationCenter) -> Arc<AtomicU8> {
    let authorization = Arc::new(AtomicU8::new(AUTH_UNKNOWN));
    let state = Arc::clone(&authorization);
    let completion: RcBlock<dyn Fn(Bool, *mut NSError)> =
        RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            let granted = granted.as_bool();
            let _ = catch_unwind(AssertUnwindSafe(|| {
                state.store(
                    if granted { AUTH_GRANTED } else { AUTH_DENIED },
                    Ordering::Release,
                );
            }));
        });
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
        &completion,
    );
    authorization
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

struct Engine {
    center: Retained<UNUserNotificationCenter>,
    _delegate: Retained<NotifyDelegate>,
    live: VecDeque<NoticeId>,
    base: Retained<UNNotificationCategory>,
    categories: Vec<(String, Retained<UNNotificationCategory>)>,
}

impl Engine {
    fn ensure_category(&mut self, choices: &[String]) -> String {
        if choices.is_empty() {
            return CATEGORY_OPEN.to_owned();
        }
        let id = choice_category_id(choices);
        if !self.categories.iter().any(|(known, _)| *known == id) {
            self.categories
                .push((id.clone(), choice_category(&id, choices)));
            while self.categories.len() > MAX_CATEGORIES {
                self.categories.remove(0);
            }
            let mut all: Vec<&UNNotificationCategory> = vec![&*self.base];
            all.extend(self.categories.iter().map(|(_, category)| &**category));
            self.center
                .setNotificationCategories(&NSSet::from_slice(&all));
        }
        id
    }

    fn remove(&self, id: &NoticeId) {
        let identifiers = NSArray::from_slice(&[&*NSString::from_str(id.as_str())]);
        self.center
            .removePendingNotificationRequestsWithIdentifiers(&identifiers);
        self.center
            .removeDeliveredNotificationsWithIdentifiers(&identifiers);
    }
}

pub(crate) struct Backend {
    authorization: Arc<AtomicU8>,
    unavailable: Option<String>,
    closed: AtomicBool,
    delivery_error: Arc<Mutex<Option<String>>>,
}

impl Backend {
    fn unavailable(reason: &str) -> Self {
        Self {
            authorization: Arc::new(AtomicU8::new(AUTH_UNKNOWN)),
            unavailable: Some(reason.to_owned()),
            closed: AtomicBool::new(false),
            delivery_error: Arc::new(Mutex::new(None)),
        }
    }

    fn check_usable(&self) -> Result<(), NotifyError> {
        if let Some(reason) = &self.unavailable {
            return Err(NotifyError::Unavailable(reason.clone()));
        }
        if self.authorization.load(Ordering::Acquire) == AUTH_DENIED {
            return Err(NotifyError::Unavailable(
                "notification permission was denied".to_owned(),
            ));
        }
        if self.closed.load(Ordering::Acquire) {
            return Err(NotifyError::Shutdown);
        }
        if MainThreadMarker::new().is_none() {
            return Err(NotifyError::Backend(MAIN_THREAD_ONLY.to_owned()));
        }
        Ok(())
    }
}

pub(crate) fn start(_app_id: &str, ingress: Arc<Ingress>) -> Box<dyn Transport> {
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return Box::new(Backend::unavailable(NOT_BUNDLED));
    }
    if MainThreadMarker::new().is_none() {
        return Box::new(Backend::unavailable(NOT_MAIN_THREAD));
    }

    let center = UNUserNotificationCenter::currentNotificationCenter();
    let base = install_categories(&center);
    let authorization = request_authorization(&center);
    let delegate = create_delegate(Arc::clone(&ingress));
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

    let engine = Engine {
        center,
        _delegate: delegate,
        live: VecDeque::new(),
        base,
        categories: Vec::new(),
    };
    let previous = ENGINE.with(|slot| slot.borrow_mut().replace(engine));
    if let Some(previous) = previous {
        previous.center.setDelegate(None);
    }

    Box::new(Backend {
        authorization,
        unavailable: None,
        closed: AtomicBool::new(false),
        delivery_error: Arc::new(Mutex::new(None)),
    })
}

impl Transport for Backend {
    fn prepare(&self, notice: &Notice) {
        if self.check_usable().is_err() {
            return;
        }
        ENGINE.with(|slot| {
            if let Ok(mut slot) = slot.try_borrow_mut()
                && let Some(engine) = slot.as_mut()
            {
                engine.ensure_category(&notice.choices);
            }
        });
    }

    fn last_error(&self) -> Option<String> {
        self.delivery_error
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }

    fn refresh(&self) {
        if self.unavailable.is_some() || MainThreadMarker::new().is_none() {
            return;
        }
        let state = Arc::clone(&self.authorization);
        ENGINE.with(|slot| {
            let Ok(slot) = slot.try_borrow() else {
                return;
            };
            let Some(engine) = slot.as_ref() else {
                return;
            };
            let completion: RcBlock<dyn Fn(NonNull<UNNotificationSettings>)> =
                RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        let status = unsafe { settings.as_ref() }.authorizationStatus();
                        let value = if status == UNAuthorizationStatus::Denied {
                            AUTH_DENIED
                        } else if status == UNAuthorizationStatus::NotDetermined {
                            AUTH_UNKNOWN
                        } else {
                            AUTH_GRANTED
                        };
                        state.store(value, Ordering::Release);
                    }));
                });
            engine
                .center
                .getNotificationSettingsWithCompletionHandler(&completion);
        });
    }

    fn capability(&self) -> Capability {
        if let Some(reason) = &self.unavailable {
            return Capability::Unavailable(reason.clone());
        }
        if self.authorization.load(Ordering::Acquire) == AUTH_DENIED {
            return Capability::Unavailable("notification permission was denied".to_owned());
        }
        Capability::Available { actions: true }
    }

    fn show(&self, notice: &Notice) -> Result<(), NotifyError> {
        self.check_usable()?;
        ENGINE.with(|slot| {
            let Ok(mut slot) = slot.try_borrow_mut() else {
                return Err(NotifyError::Backend(
                    "notification centre is busy".to_owned(),
                ));
            };
            let Some(engine) = slot.as_mut() else {
                return Err(NotifyError::Backend(
                    "notification centre is not initialised".to_owned(),
                ));
            };
            if engine.live.contains(&notice.id) {
                return Err(NotifyError::Backend(
                    "a notification with this id is already shown".to_owned(),
                ));
            }
            while engine.live.len() >= LIVE_LIMIT {
                if let Some(oldest) = engine.live.pop_front() {
                    engine.remove(&oldest);
                }
            }

            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(&notice.title));
            if !notice.body.is_empty() {
                content.setBody(&NSString::from_str(&notice.body));
            }
            let category = engine.ensure_category(&notice.choices);
            content.setCategoryIdentifier(&NSString::from_str(&category));
            if notice.sound {
                content.setSound(Some(&UNNotificationSound::defaultSound()));
            }
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &NSString::from_str(notice.id.as_str()),
                &content,
                None,
            );
            let errors = Arc::clone(&self.delivery_error);
            let completion: RcBlock<dyn Fn(*mut NSError)> =
                RcBlock::new(move |error: *mut NSError| {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        let message = unsafe { error.as_ref() }
                            .map(|error| error.localizedDescription().to_string());
                        if let Ok(mut slot) = errors.lock() {
                            *slot = message;
                        }
                    }));
                });
            engine
                .center
                .addNotificationRequest_withCompletionHandler(&request, Some(&completion));
            engine.live.push_back(notice.id.clone());
            Ok(())
        })
    }

    fn withdraw(&self, id: &NoticeId) -> Result<(), NotifyError> {
        if let Some(reason) = &self.unavailable {
            return Err(NotifyError::Unavailable(reason.clone()));
        }
        if self.closed.load(Ordering::Acquire) {
            return Err(NotifyError::Shutdown);
        }
        if MainThreadMarker::new().is_none() {
            return Err(NotifyError::Backend(MAIN_THREAD_ONLY.to_owned()));
        }
        ENGINE.with(|slot| {
            let Ok(mut slot) = slot.try_borrow_mut() else {
                return Err(NotifyError::Backend(
                    "notification centre is busy".to_owned(),
                ));
            };
            let Some(engine) = slot.as_mut() else {
                return Err(NotifyError::Backend(
                    "notification centre is not initialised".to_owned(),
                ));
            };
            let Some(index) = engine.live.iter().position(|live| live == id) else {
                return Ok(());
            };
            engine.live.remove(index);
            engine.remove(id);
            Ok(())
        })
    }

    fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        if MainThreadMarker::new().is_none() {
            return;
        }
        let engine =
            ENGINE.with(|slot| slot.try_borrow_mut().ok().and_then(|mut slot| slot.take()));
        let Some(engine) = engine else {
            return;
        };
        if !engine.live.is_empty() {
            let identifiers: Vec<Retained<NSString>> = engine
                .live
                .iter()
                .map(|id| NSString::from_str(id.as_str()))
                .collect();
            let identifiers = NSArray::from_retained_slice(&identifiers);
            engine
                .center
                .removePendingNotificationRequestsWithIdentifiers(&identifiers);
            engine
                .center
                .removeDeliveredNotificationsWithIdentifiers(&identifiers);
        }
        engine.center.setDelegate(None);
        drop(engine);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn action_identifiers_map_to_open_and_the_choices_only() {
        assert_eq!(
            action_from_identifier(NoticeAction::WIRE_OPEN),
            Some(NoticeAction::Open)
        );
        assert_eq!(
            action_from_identifier(NoticeAction::WIRE_CHOOSE[1]),
            Some(NoticeAction::Choose(1))
        );
        assert_eq!(
            action_from_identifier(&default_action_identifier()),
            Some(NoticeAction::Open),
            "a body click is the default action and must never answer"
        );
        assert_eq!(
            action_from_identifier("com.apple.UNNotificationDismissActionIdentifier"),
            None,
            "dismissal must not produce an action"
        );
        assert_eq!(action_from_identifier("bogus"), None);
    }

    #[test]
    fn each_set_of_choice_labels_gets_its_own_category() {
        let id = NoticeId::parse(ID).unwrap();
        let notice = crate::Notice::new(id, "title", "body")
            .unwrap()
            .with_choices(["JSON lines", "SQLite"])
            .unwrap();
        let first = choice_category_id(&notice.choices);
        assert_eq!(first, choice_category_id(&notice.choices), "stable");
        assert_ne!(first, CATEGORY_OPEN);
        assert_ne!(
            first,
            choice_category_id(&["JSON lines".to_owned()]),
            "different labels, different buttons"
        );
    }

    #[test]
    fn a_panicking_callback_step_is_contained_and_marks_the_notifier_degraded() {
        let (sender, _receiver) = std::sync::mpsc::sync_channel(1);
        let ingress = Arc::new(Ingress::new(sender));

        assert!(contain_panic(&ingress, || {}));
        assert!(!ingress.is_degraded(), "a clean step changes nothing");

        let mut completion_calls = 0;
        assert!(!contain_panic(&ingress, || {
            completion_calls += 1;
            panic!("decoding a foreign payload must never escape");
        }));
        assert_eq!(completion_calls, 1, "the step runs exactly once");
        assert!(
            ingress.is_degraded(),
            "a contained panic is reported instead of unwinding into Objective-C"
        );
    }
}
