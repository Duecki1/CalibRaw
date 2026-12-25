//! The running long task: its notification and the service that keeps it
//! running, both only while the app is not visible (`TaskService.java`), and
//! whether the activity is resumed or visible.

use super::*;

/// The notification of the running task (`TaskService.Progress`).
#[derive(Clone, Copy, Debug)]
pub struct TaskProgress<'a> {
    pub title: &'a str,
    pub text: &'a str,
    /// 0 to 100; `None` while it cannot be measured.
    pub percent: Option<u8>,
    /// The label of the Cancel button; `None` for a task that cannot be
    /// stopped.
    pub cancel_label: Option<&'a str>,
    /// What to say if Android ends the process during the task.
    pub interrupted_title: &'a str,
    pub interrupted_text: &'a str,
    /// What to say when Android ends the service at its time limit.
    pub time_limit_text: &'a str,
    /// Whether the task is transferring data over the network (e.g. downloading
    /// an AI model) rather than processing local media.
    pub data_sync: bool,
}

/// What a report shows apart from the texts that stay the same for one task.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Shown {
    title: String,
    text: String,
    percent: i32,
    cancel_label: String,
    data_sync: bool,
}

struct Reported {
    shown: Shown,
    at: Instant,
}

/// The last report Java was given; `None` while no task runs.
static REPORTED: Mutex<Option<Reported>> = Mutex::new(None);
/// Android drops notification updates of an app that posts more than five a
/// second (AOSP `NotificationManagerService.DEFAULT_MAX_NOTIFICATION_ENQUEUE_RATE`);
/// one a second is as much as anyone reads.
const MIN_REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// Between `onResume` and `onPause`: frames are drawn by winit, and none otherwise.
static IN_FRONT: AtomicBool = AtomicBool::new(false);
/// Between `onStart` and `onStop`: the activity is visible on screen (including
/// behind translucent system dialogs such as the notification permission prompt).
static VISIBLE: AtomicBool = AtomicBool::new(false);
static CANCEL_REQUESTED: AtomicBool = AtomicBool::new(false);
type StateListener = std::sync::Arc<dyn Fn() + Send + Sync>;
static IN_FRONT_LISTENER: Mutex<Option<StateListener>> = Mutex::new(None);

fn reported() -> std::sync::MutexGuard<'static, Option<Reported>> {
    REPORTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn notify_in_front_listener() {
    // Called outside the lock, as in `request_repaint`.
    let listener = IN_FRONT_LISTENER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(listener) = listener {
        listener();
    }
}

/// Shows the running task. A report with nothing new, or a routine progress
/// tick too soon after the last one of the same task, is left out.
pub fn show_task(app: &AndroidApp, progress: TaskProgress<'_>) -> Result<(), String> {
    let shown = Shown {
        title: progress.title.to_owned(),
        text: progress.text.to_owned(),
        percent: progress
            .percent
            .map_or(-1, |percent| i32::from(percent.min(100))),
        cancel_label: progress.cancel_label.unwrap_or_default().to_owned(),
        data_sync: progress.data_sync,
    };
    if reported().as_ref().is_some_and(|last| {
        if last.shown == shown {
            return true;
        }
        // State transitions (new task, cancel button, FGS type) go through
        // immediately; only text/percent ticks are rate-limited.
        let same_kind = last.shown.title == shown.title
            && last.shown.cancel_label == shown.cancel_label
            && last.shown.data_sync == shown.data_sync;
        same_kind && last.at.elapsed() < MIN_REPORT_INTERVAL
    }) {
        return Ok(());
    }
    with_activity(app, |env, activity| {
        let title = env.new_string(&shown.title)?;
        let text = env.new_string(&shown.text)?;
        let cancel_label = env.new_string(&shown.cancel_label)?;
        let interrupted_title = env.new_string(progress.interrupted_title)?;
        let interrupted_text = env.new_string(progress.interrupted_text)?;
        let time_limit_text = env.new_string(progress.time_limit_text)?;
        env.call_method(
            activity,
            jni::jni_str!("showTask"),
            jni::jni_sig!((JString, JString, i32, JString, JString, JString, JString, bool) -> void),
            &[
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Int(shown.percent),
                JValue::Object(&cancel_label),
                JValue::Object(&interrupted_title),
                JValue::Object(&interrupted_text),
                JValue::Object(&time_limit_text),
                JValue::Bool(shown.data_sync),
            ],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not show the running task: {error:#}"))?;
    *reported() = Some(Reported {
        shown,
        at: Instant::now(),
    });
    Ok(())
}

/// How a finished task went.
#[derive(Clone, Copy, Debug)]
pub struct TaskResult<'a> {
    /// What a notification says when the app is not visible.
    pub title: &'a str,
    pub text: &'a str,
    /// What a toast says when it is; `None` if the app shows the result
    /// itself.
    pub toast: Option<&'a str>,
}

/// Ends the running task's notification and service; `result` announces how
/// it went. Does nothing while no task is shown.
pub fn finish_task(app: &AndroidApp, result: Option<TaskResult<'_>>) -> Result<(), String> {
    if reported().take().is_none() {
        return Ok(());
    }
    CANCEL_REQUESTED.store(false, Ordering::Release);
    // An empty title announces nothing.
    let (title, text, toast) = result.map_or(("", "", ""), |result| {
        (result.title, result.text, result.toast.unwrap_or_default())
    });
    with_activity(app, |env, activity| {
        let title = env.new_string(title)?;
        let text = env.new_string(text)?;
        let toast = env.new_string(toast)?;
        env.call_method(
            activity,
            jni::jni_str!("finishTask"),
            jni::jni_sig!((JString, JString, JString) -> void),
            &[
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Object(&toast),
            ],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not end the running task's notification: {error:#}"))
}

/// Whether the person has yet to be asked for the permission to post
/// notifications, which apps need from Android 13 on. Reads a preference file
/// Android loads as the activity is created, so call it once, at start-up.
pub fn notification_permission_unasked(app: &AndroidApp) -> Result<bool, String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("notificationPermissionUnasked"),
            jni::jni_sig!(() -> bool),
            &[],
        )?
        .z()
    })
    .map_err(|error| format!("could not read the notification permission: {error:#}"))
}

/// The answer to the explanation of the notifications: with `ask`, Android
/// shows its permission prompt; without, the person is not asked again.
pub fn answer_notification_explanation(app: &AndroidApp, ask: bool) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("answerNotificationExplanation"),
            jni::jni_sig!((bool) -> void),
            &[JValue::Bool(ask)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not ask for the notification permission: {error:#}"))
}

/// Whether the notification's Cancel was tapped since the last call.
pub fn take_task_cancel_request() -> bool {
    CANCEL_REQUESTED.swap(false, Ordering::AcqRel)
}

/// Whether the activity is between `onResume` and `onPause`. winit draws no
/// frame outside of that, so whoever sees `false` may advance the app without
/// its window until this returns `true`.
pub fn in_front() -> bool {
    IN_FRONT.load(Ordering::Acquire)
}

/// Whether the activity is between `onStart` and `onStop` (visible on screen,
/// even behind a translucent system dialog).
pub fn visible() -> bool {
    VISIBLE.load(Ordering::Acquire)
}

/// Calls `listener` whenever [`in_front`] changes or Cancel is tapped, on
/// Java's main thread, which it must not block. `None` removes it.
pub fn set_in_front_listener(listener: Option<Box<dyn Fn() + Send + Sync>>) {
    *IN_FRONT_LISTENER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = listener.map(std::sync::Arc::from);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnInFrontChanged<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    in_front: jni::sys::jboolean,
) {
    IN_FRONT.store(in_front, Ordering::Release);
    notify_in_front_listener();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnVisibleChanged<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    visible: jni::sys::jboolean,
) {
    VISIBLE.store(visible, Ordering::Release);
    notify_in_front_listener();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnTaskCancelRequested<
    'local,
>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    CANCEL_REQUESTED.store(true, Ordering::Release);
    request_repaint();
    notify_in_front_listener();
}
