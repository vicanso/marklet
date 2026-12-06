//! System banner notification trait and platform/test implementations.
//!
//! Modeled after `zstats.app`'s notification transport:
//! - Stable `id` represents an episode/topic so repeated notifications replace
//!   existing banners in Notification Center instead of stacking duplicates.
//! - macOS delivers via `UNUserNotificationCenter` directly (fire-and-forget async
//!   post + resident delegate), strictly gated behind `.app` bundle detection
//!   because bare binaries (`cargo run`, `cargo test`, headless `marklet serve`)
//!   throw an Objective-C exception in `UNUserNotificationCenter` while deprecated
//!   `NSUserNotification` is a silent no-op on modern macOS.
//! - Non-macOS XDG/Linux delivers via `notify-rust` on a single long-lived worker
//!   thread fed by a bounded queue, folding `subtitle` above `body` and hashing
//!   `id` with deterministic FNV-1a (`>= 1`) into XDG `replaces_id`.

use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

const ACTIVATION_CHANNEL_CAPACITY: usize = 64;

/// Payload describing one OS system notification banner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemNotification {
    /// Stable episode/topic identifier. Repeating the same `id` updates/replaces
    /// an existing banner in Notification Center rather than stacking duplicates.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    /// When `true`, arrives silently (no default sound on macOS; `SuppressSound` on XDG).
    #[serde(default)]
    pub silent: bool,
}

impl SystemNotification {
    /// Creates a new notification with default sound enabled and an empty subtitle.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: String::new(),
            body: body.into(),
            silent: false,
        }
    }

    /// Sets the subtitle line displayed between title and body.
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    /// Controls whether the banner plays the system notification sound.
    pub fn with_silent(mut self, silent: bool) -> Self {
        self.silent = silent;
        self
    }
}

/// Event emitted when a user clicks or activates a delivered system banner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationActivation {
    /// Stable [`SystemNotification::id`] of the banner activated by the user.
    pub id: String,
}

/// Result of attempting to dispatch a system notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyDispatchOutcome {
    /// Handed off to the notification transport or recorded in test/eval mode.
    Dispatched,
    /// Intentionally dropped by policy or a no-op notifier.
    Suppressed,
    /// Platform notification transport is unavailable in this process context
    /// (for example an unbundled macOS CLI/test binary).
    Unavailable,
    /// Bounded non-blocking delivery queue was full so this banner was dropped.
    DroppedQueueFull,
}

/// Pluggable interface for emitting OS-level system notifications and observing banner clicks.
pub trait SystemNotifier: Send + Sync {
    /// Whether this notifier can deliver banners in the current process environment.
    fn is_available(&self) -> bool;

    /// Non-blocking, fire-and-forget dispatch of one system banner.
    fn notify(&self, notification: SystemNotification) -> NotifyDispatchOutcome;

    /// Best-effort removal of delivered banners matching `ids` where supported
    /// by the platform transport (macOS Notification Center and `RecordingNotifier`).
    fn dismiss(&self, ids: &[String]);

    /// Subscribes to user click/activation events on delivered banners.
    fn subscribe_activations(&self) -> broadcast::Receiver<NotificationActivation>;
}

/// Formats `subtitle` and `body` for transports without a dedicated subtitle field (XDG).
///
/// Preserves macOS's `subtitle`-then-`body` order and avoids leaving a blank line
/// when either half is empty.
pub fn xdg_body(notification: &SystemNotification) -> String {
    match (notification.subtitle.as_str(), notification.body.as_str()) {
        ("", body) => body.to_string(),
        (subtitle, "") => subtitle.to_string(),
        (subtitle, body) => format!("{subtitle}\n{body}"),
    }
}

/// Hashes a stable string `id` into an XDG `replaces_id` (`u32`) using FNV-1a.
///
/// Guarantees a deterministic non-zero value because XDG treats `0` as "replace nothing".
pub fn xdg_id(id: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in id.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash.max(1)
}

/// Disabled/headless [`SystemNotifier`] that suppresses all banners.
#[derive(Debug)]
pub struct NoopNotifier {
    activations_tx: broadcast::Sender<NotificationActivation>,
}

impl NoopNotifier {
    /// Creates a new no-op notifier.
    pub fn new() -> Self {
        let (activations_tx, _) = broadcast::channel(ACTIVATION_CHANNEL_CAPACITY);
        Self { activations_tx }
    }
}

impl Default for NoopNotifier {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemNotifier for NoopNotifier {
    fn is_available(&self) -> bool {
        false
    }

    fn notify(&self, _notification: SystemNotification) -> NotifyDispatchOutcome {
        NotifyDispatchOutcome::Suppressed
    }

    fn dismiss(&self, _ids: &[String]) {}

    fn subscribe_activations(&self) -> broadcast::Receiver<NotificationActivation> {
        self.activations_tx.subscribe()
    }
}

#[derive(Default)]
struct RecordingState {
    history: Vec<SystemNotification>,
    active: Vec<SystemNotification>,
    dismissed: Vec<String>,
}

/// Thread-safe in-memory [`SystemNotifier`] for tests and sandboxed eval runs.
///
/// Models Notification Center episode semantics by updating active entries in place
/// when the same `id` is posted again and removing matching entries on `dismiss`.
pub struct RecordingNotifier {
    available: bool,
    state: Mutex<RecordingState>,
    activations_tx: broadcast::Sender<NotificationActivation>,
}

impl RecordingNotifier {
    /// Creates an available recording notifier that accepts and stores dispatches.
    pub fn new() -> Self {
        Self::with_availability(true)
    }

    /// Creates a recording notifier reporting unavailable transport.
    pub fn unavailable() -> Self {
        Self::with_availability(false)
    }

    fn with_availability(available: bool) -> Self {
        let (activations_tx, _) = broadcast::channel(ACTIVATION_CHANNEL_CAPACITY);
        Self {
            available,
            state: Mutex::new(RecordingState::default()),
            activations_tx,
        }
    }

    /// Returns all notifications dispatched since creation or the last `clear()`.
    pub fn notifications(&self) -> Vec<SystemNotification> {
        self.state
            .lock()
            .expect("recording notifier mutex")
            .history
            .clone()
    }

    /// Returns currently active notifications after stable-`id` replacement and `dismiss()`.
    pub fn active_notifications(&self) -> Vec<SystemNotification> {
        self.state
            .lock()
            .expect("recording notifier mutex")
            .active
            .clone()
    }

    /// Returns all notification IDs passed to `dismiss()`.
    pub fn dismissed_ids(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("recording notifier mutex")
            .dismissed
            .clone()
    }

    /// Clears recorded dispatch history, active banners, and dismissed IDs.
    pub fn clear(&self) {
        let mut guard = self.state.lock().expect("recording notifier mutex");
        guard.history.clear();
        guard.active.clear();
        guard.dismissed.clear();
    }

    /// Emits a synthetic banner activation event and returns the active subscriber count.
    pub fn simulate_activation(&self, id: impl Into<String>) -> usize {
        self.activations_tx
            .send(NotificationActivation { id: id.into() })
            .unwrap_or(0)
    }
}

impl Default for RecordingNotifier {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemNotifier for RecordingNotifier {
    fn is_available(&self) -> bool {
        self.available
    }

    fn notify(&self, notification: SystemNotification) -> NotifyDispatchOutcome {
        if !self.available {
            return NotifyDispatchOutcome::Unavailable;
        }
        let mut guard = self.state.lock().expect("recording notifier mutex");
        guard.history.push(notification.clone());
        if let Some(existing) = guard.active.iter_mut().find(|n| n.id == notification.id) {
            *existing = notification;
        } else {
            guard.active.push(notification);
        }
        NotifyDispatchOutcome::Dispatched
    }

    fn dismiss(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let mut guard = self.state.lock().expect("recording notifier mutex");
        guard.dismissed.extend(ids.iter().cloned());
        guard.active.retain(|n| !ids.contains(&n.id));
    }

    fn subscribe_activations(&self) -> broadcast::Receiver<NotificationActivation> {
        self.activations_tx.subscribe()
    }
}

fn activations_tx() -> &'static broadcast::Sender<NotificationActivation> {
    static ACTIVATIONS_TX: OnceLock<broadcast::Sender<NotificationActivation>> = OnceLock::new();
    ACTIVATIONS_TX.get_or_init(|| broadcast::channel(ACTIVATION_CHANNEL_CAPACITY).0)
}

fn signal_activation(id: String) {
    let _ = activations_tx().send(NotificationActivation { id });
}

/// OS-native [`SystemNotifier`] using `UNUserNotificationCenter` on macOS and
/// `notify-rust` on Linux/Windows.
#[derive(Debug, Clone)]
pub struct NativeSystemNotifier {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    app_name: String,
}

impl NativeSystemNotifier {
    /// Creates a native OS notifier labeled with `app_name` on platforms that expose it.
    pub fn new(app_name: impl Into<String>) -> Self {
        Self {
            app_name: app_name.into(),
        }
    }
}

impl Default for NativeSystemNotifier {
    fn default() -> Self {
        Self::new("Marklet")
    }
}

impl SystemNotifier for NativeSystemNotifier {
    fn is_available(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            macos::bundled()
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    fn notify(&self, notification: SystemNotification) -> NotifyDispatchOutcome {
        #[cfg(target_os = "macos")]
        {
            macos::deliver(&notification)
        }
        #[cfg(not(target_os = "macos"))]
        {
            desktop::enqueue(&self.app_name, notification)
        }
    }

    fn dismiss(&self, ids: &[String]) {
        #[cfg(target_os = "macos")]
        macos::dismiss(ids);
        #[cfg(not(target_os = "macos"))]
        let _ = ids;
    }

    fn subscribe_activations(&self) -> broadcast::Receiver<NotificationActivation> {
        #[cfg(target_os = "macos")]
        macos::install_once();
        #[cfg(not(target_os = "macos"))]
        desktop::ensure_worker();
        activations_tx().subscribe()
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::mem;
    use std::sync::OnceLock;

    use block2::RcBlock;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{NSObject, ProtocolObject};
    use objc2::{AnyThread, define_class, msg_send};
    use objc2_foundation::{NSArray, NSBundle, NSError, NSObjectProtocol, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
        UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
        UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };

    use super::{NotifyDispatchOutcome, SystemNotification};

    /// `UNUserNotificationCenter` throws an Objective-C exception in unbundled executables
    /// (`cargo run`, `cargo test`, bare CLI runs). Only a real `.app` bundle can use it.
    pub(super) fn bundled() -> bool {
        autoreleasepool(|_| {
            NSBundle::mainBundle()
                .bundlePath()
                .to_string()
                .ends_with(".app")
        })
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "MarkletNotifyDelegate"]
        struct NotifyDelegate;

        unsafe impl NSObjectProtocol for NotifyDelegate {}
        unsafe impl UNUserNotificationCenterDelegate for NotifyDelegate {}

        impl NotifyDelegate {
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                completion: &block2::Block<dyn Fn()>,
            ) {
                let id = autoreleasepool(|_| {
                    response.notification().request().identifier().to_string()
                });
                super::signal_activation(id);
                completion.call(());
            }

            // Show banners even when Marklet is frontmost (for example while inspecting
            // another workspace or panel while a background run emits an alert).
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _note: &UNNotification,
                completion: &block2::Block<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                completion.call((
                    UNNotificationPresentationOptions::Banner
                        | UNNotificationPresentationOptions::List
                        | UNNotificationPresentationOptions::Sound,
                ));
            }
        }
    );

    pub(super) fn install_once() {
        static INSTALLED: OnceLock<()> = OnceLock::new();
        INSTALLED.get_or_init(|| {
            if !bundled() {
                tracing::info!(
                    "system notifications unavailable outside a .app bundle: \
                     UNUserNotificationCenter requires a real .app"
                );
                return;
            }
            autoreleasepool(|_| {
                let center = UNUserNotificationCenter::currentNotificationCenter();
                let delegate: Retained<NotifyDelegate> = {
                    let this = NotifyDelegate::alloc().set_ivars(());
                    unsafe { msg_send![super(this), init] }
                };
                // `setDelegate:` stores an unretained pointer, so keep the delegate alive
                // for the process lifetime.
                center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                mem::forget(delegate);

                let done = RcBlock::new(|granted: objc2::runtime::Bool, error: *mut NSError| {
                    if !granted.as_bool() {
                        let reason = unsafe { error.as_ref() }
                            .map(|e| e.localizedDescription().to_string())
                            .unwrap_or_else(|| "declined by the user".to_string());
                        tracing::warn!("notification authorization declined: {reason}");
                    }
                });
                center.requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                    &done,
                );
            });
        });
    }

    pub(super) fn deliver(notification: &SystemNotification) -> NotifyDispatchOutcome {
        install_once();
        if !bundled() {
            return NotifyDispatchOutcome::Unavailable;
        }
        autoreleasepool(|_| post(notification));
        NotifyDispatchOutcome::Dispatched
    }

    fn post(notification: &SystemNotification) {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&notification.title));
        content.setSubtitle(&NSString::from_str(&notification.subtitle));
        content.setBody(&NSString::from_str(&notification.body));
        if !notification.silent {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }

        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&notification.id),
            &content,
            None,
        );
        let done = RcBlock::new(|error: *mut NSError| {
            if !error.is_null() {
                let reason = unsafe { error.as_ref() }
                    .map(|e| e.localizedDescription().to_string())
                    .unwrap_or_else(|| "unknown error".to_string());
                tracing::warn!("banner rejected by notification center: {reason}");
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }

    pub(super) fn dismiss(ids: &[String]) {
        if ids.is_empty() || !bundled() {
            return;
        }
        install_once();
        autoreleasepool(|_| {
            let ns_ids: Vec<Retained<NSString>> =
                ids.iter().map(|id| NSString::from_str(id)).collect();
            let identifiers = NSArray::from_retained_slice(&ns_ids);
            UNUserNotificationCenter::currentNotificationCenter()
                .removeDeliveredNotificationsWithIdentifiers(&identifiers);
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod desktop {
    use std::sync::{OnceLock, mpsc};
    use std::thread;

    use notify_rust::Notification;

    use super::{NotifyDispatchOutcome, SystemNotification};

    const QUEUE_DEPTH: usize = 16;

    pub(super) fn ensure_worker() -> &'static mpsc::SyncSender<(String, SystemNotification)> {
        static QUEUE: OnceLock<mpsc::SyncSender<(String, SystemNotification)>> = OnceLock::new();
        QUEUE.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<(String, SystemNotification)>(QUEUE_DEPTH);
            let _ = thread::Builder::new()
                .name("marklet-notify".to_string())
                .spawn(move || {
                    while let Ok((app_name, notification)) = rx.recv() {
                        deliver(&app_name, &notification);
                    }
                });
            tx
        })
    }

    pub(super) fn enqueue(
        app_name: &str,
        notification: SystemNotification,
    ) -> NotifyDispatchOutcome {
        let tx = ensure_worker();
        match tx.try_send((app_name.to_string(), notification)) {
            Ok(()) => NotifyDispatchOutcome::Dispatched,
            Err(mpsc::TrySendError::Full(dropped)) => {
                tracing::warn!("notification queue full, dropping: {}", dropped.1.title);
                NotifyDispatchOutcome::DroppedQueueFull
            }
            Err(mpsc::TrySendError::Disconnected(_)) => NotifyDispatchOutcome::Unavailable,
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn server_takes_actions() -> bool {
        static TAKES: OnceLock<bool> = OnceLock::new();
        *TAKES.get_or_init(|| match notify_rust::get_capabilities() {
            Ok(caps) => caps.iter().any(|cap| cap == "actions"),
            Err(err) => {
                tracing::warn!("could not read notification server capabilities: {err}");
                false
            }
        })
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn deliver(app_name: &str, notification: &SystemNotification) {
        use notify_rust::Hint;

        const DEFAULT_ACTION: &str = "default";

        let mut n = Notification::new();
        n.appname(app_name)
            .summary(&notification.title)
            .body(&super::xdg_body(notification))
            .id(super::xdg_id(&notification.id));
        if notification.silent {
            n.hint(Hint::SuppressSound(true));
        }
        if server_takes_actions() {
            n.action(DEFAULT_ACTION, "Show Window");
        }
        match n.show() {
            Ok(handle) => {
                let id = notification.id.clone();
                handle.wait_for_action(|action| {
                    if action != "__closed" {
                        super::signal_activation(id.clone());
                    }
                });
            }
            Err(err) => tracing::warn!("notification failed: {err}"),
        }
    }

    #[cfg(target_os = "windows")]
    fn deliver(_app_name: &str, notification: &SystemNotification) {
        let mut n = Notification::new();
        n.summary(&notification.title);
        if !notification.subtitle.is_empty() {
            n.subtitle(&notification.subtitle);
        }
        n.body(&notification.body);
        if let Err(err) = n.show() {
            tracing::warn!("notification failed: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn xdg_body_folds_subtitle_above_body_without_blank_lines() {
        let make = |subtitle: &str, body: &str| {
            SystemNotification::new("ep-1", "Workflow", body).with_subtitle(subtitle)
        };
        assert_eq!(
            xdg_body(&make("Approval needed", "deploy tool requested")),
            "Approval needed\ndeploy tool requested"
        );
        assert_eq!(xdg_body(&make("", "deploy tool requested")), "deploy tool requested");
        assert_eq!(xdg_body(&make("Approval needed", "")), "Approval needed");
        assert_eq!(xdg_body(&make("", "")), "");
    }

    #[test]
    fn xdg_id_is_stable_distinct_and_never_zero() {
        assert_eq!(xdg_id("marklet-approval-1"), xdg_id("marklet-approval-1"));
        assert_ne!(xdg_id("marklet-approval-1"), xdg_id("marklet-approval-2"));
        assert_ne!(xdg_id(""), 0, "0 means replace nothing in XDG");
        assert_eq!(xdg_id("a"), 0xe40c_292c);
    }

    #[test]
    fn noop_notifier_suppresses_banners() {
        let notifier: Arc<dyn SystemNotifier> = Arc::new(NoopNotifier::new());
        assert!(!notifier.is_available());
        let outcome = notifier.notify(SystemNotification::new("id-1", "Title", "Body"));
        assert_eq!(outcome, NotifyDispatchOutcome::Suppressed);
        notifier.dismiss(&["id-1".to_string()]);
        let mut rx = notifier.subscribe_activations();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn recording_notifier_models_episode_replacement_dismissal_and_clicks() {
        let recorder = Arc::new(RecordingNotifier::new());
        let notifier: Arc<dyn SystemNotifier> = recorder.clone();
        assert!(notifier.is_available());

        let mut rx = notifier.subscribe_activations();

        assert_eq!(
            notifier.notify(
                SystemNotification::new("trace:t1", "Approval", "First attempt")
                    .with_subtitle("Step 1")
            ),
            NotifyDispatchOutcome::Dispatched
        );
        assert_eq!(
            notifier.notify(
                SystemNotification::new("trace:t1", "Approval", "Second attempt")
                    .with_silent(true)
            ),
            NotifyDispatchOutcome::Dispatched
        );
        assert_eq!(
            notifier.notify(SystemNotification::new("trace:t2", "Completed", "Run finished")),
            NotifyDispatchOutcome::Dispatched
        );

        // Full history retains all dispatches; active set folds repeated `id` updates in place.
        assert_eq!(recorder.notifications().len(), 3);
        let active = recorder.active_notifications();
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].id, "trace:t1");
        assert_eq!(active[0].body, "Second attempt");
        assert!(active[0].silent);
        assert_eq!(active[1].id, "trace:t2");

        // Simulating a banner click notifies subscribers with the banner id.
        assert_eq!(recorder.simulate_activation("trace:t1"), 1);
        assert_eq!(
            rx.try_recv().unwrap(),
            NotificationActivation {
                id: "trace:t1".to_string()
            }
        );

        // Dismiss removes matching active banners and records the dismissed ids.
        notifier.dismiss(&["trace:t1".to_string()]);
        assert_eq!(recorder.dismissed_ids(), vec!["trace:t1".to_string()]);
        let remaining = recorder.active_notifications();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "trace:t2");

        recorder.clear();
        assert!(recorder.notifications().is_empty());
        assert!(recorder.active_notifications().is_empty());
        assert!(recorder.dismissed_ids().is_empty());

        let unavailable: Arc<dyn SystemNotifier> = Arc::new(RecordingNotifier::unavailable());
        assert!(!unavailable.is_available());
        assert_eq!(
            unavailable.notify(SystemNotification::new("id-x", "Title", "Body")),
            NotifyDispatchOutcome::Unavailable
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_notifier_is_unavailable_in_unbundled_test_binary() {
        let notifier: Arc<dyn SystemNotifier> = Arc::new(NativeSystemNotifier::default());
        assert!(!notifier.is_available());
        assert_eq!(
            notifier.notify(SystemNotification::new("test-unbundled", "Test", "Body")),
            NotifyDispatchOutcome::Unavailable
        );
        notifier.dismiss(&["test-unbundled".to_string()]);
    }
}
