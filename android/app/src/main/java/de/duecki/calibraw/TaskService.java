package de.duecki.calibraw;

import android.app.ApplicationExitInfo;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.util.Log;
import android.widget.Toast;

/**
 * Keeps CalibRaw working while a long task runs and the person uses another app, and shows
 * the task's progress. The work itself stays in Rust, which reports it through
 * {@link CalibRawActivity#showTask} and {@link CalibRawActivity#finishTask}.
 *
 * <p>The service and its notifications exist only while the activity is not visible. On screen
 * the app shows the task's progress itself, needs no service to keep running, and announces
 * the result in a toast.
 *
 * <p>A started foreground service ranks the process as perceptible (oom_score_adj 200, against
 * 700 and up for apps that were left), so Android frees memory from nearly everything else
 * first, and keeps the partial wake lock working in Doze. Sources: AOSP
 * OomAdjuster.computeOomAdjLSP and ProcessList.PERCEPTIBLE_APP_ADJ,
 * PowerManagerService.setWakeLockDisabledStateLocked.
 *
 * <p>The static methods belong to the main thread.
 */
public final class TaskService extends Service {
    private static final String LOG_TAG = "CalibRaw/TaskService";

    private static final String PROGRESS_CHANNEL = "calibraw_task_progress";
    private static final String RESULT_CHANNEL = "calibraw_task_results";
    private static final int PROGRESS_NOTIFICATION = 2001;
    private static final int RESULT_NOTIFICATION = 2002;
    private static final String ACTION_CANCEL = "de.duecki.calibraw.action.CANCEL_TASK";

    // What to say if the process ends during the task; the service restarts without it.
    private static final String PREFERENCES = "calibraw-task";
    private static final String INTERRUPTED_TITLE = "interrupted-title";
    private static final String INTERRUPTED_TEXT = "interrupted-text";

    // Android stops data-sync and media-processing services after six hours in the background,
    // so no wake lock needs to outlast that.
    // https://developer.android.com/develop/background-work/services/fgs/timeout
    private static final long WAKE_LOCK_TIMEOUT_MS = 6L * 60L * 60L * 1000L;
    private static final String WAKE_LOCK_TAG = "CalibRaw:task";

    // Removes the progress notification of a task that runs without the service, should the
    // process end before it can: Android removes only a service's notification by itself. Each
    // report starts the time again.
    private static final long PLAIN_PROGRESS_TIMEOUT_MS = 10L * 60L * 1000L;

    // Notification.EXTRA_REQUEST_PROMOTED_ONGOING, which API 36.0's SDK does not name yet.
    // https://developer.android.com/develop/ui/views/notifications/live-update
    private static final String EXTRA_REQUEST_PROMOTED_ONGOING =
            "android.requestPromotedOngoing";

    /** What the notification of a running task says. */
    static final class Progress {
        final String title;
        final String text;
        // 0 to 100, or negative while it cannot be measured.
        final int percent;
        // The label of the Cancel button; empty for a task that cannot be stopped.
        final String cancelLabel;
        final String interruptedTitle;
        final String interruptedText;
        final String timeLimitText;
        // True while transferring data over the network (e.g. downloading an AI model);
        // false for local media processing (exports, merges, AI inference).
        final boolean dataSync;

        Progress(
                String title,
                String text,
                int percent,
                String cancelLabel,
                String interruptedTitle,
                String interruptedText,
                String timeLimitText,
                boolean dataSync) {
            this.title = title;
            this.text = text;
            this.percent = Math.min(100, percent);
            this.cancelLabel = cancelLabel;
            this.interruptedTitle = interruptedTitle;
            this.interruptedText = interruptedText;
            this.timeLimitText = timeLimitText;
            this.dataSync = dataSync;
        }
    }

    // Between the activity's onStart and onStop.
    private static boolean visible;
    // The running task, or null.
    private static Progress running;
    // How a task went that no notification could tell, for a toast once the app is visible.
    private static String untold = "";
    private static TaskService service;
    private static boolean starting;
    // Android refused the service or ended it at its time limit. Asking again only helps once
    // the app was visible (onAppVisible).
    private static boolean refused;
    private static boolean timeLimitReached;

    private PowerManager.WakeLock wakeLock;
    // The title last saved for the case that the process ends.
    private String rememberedTitle = "";
    // The foreground service type last passed to startForeground on API 29+.
    private int activeForegroundType;

    /** Notes the running task, and shows it while the app is not visible. */
    static void show(Context context, Progress progress) {
        running = progress;
        if (!visible) {
            showRunning(context);
        }
    }

    // Shows the running task, starting the service for it.
    private static void showRunning(Context context) {
        if (service != null) {
            service.showProgress(running);
            return;
        }
        if (starting || timeLimitReached) {
            return;
        }
        if (!refused) {
            try {
                // Allowed for five seconds after the app was last visible, which covers a task
                // that runs as the person leaves (onAppHidden).
                // https://developer.android.com/develop/background-work/services/fgs/restrictions-bg-start
                // AOSP ActivityManagerConstants.DEFAULT_FG_TO_BG_FGS_GRACE_DURATION
                context.startForegroundService(new Intent(context, TaskService.class));
                starting = true;
                return;
            } catch (IllegalStateException | SecurityException error) {
                // ForegroundServiceStartNotAllowedException is an IllegalStateException.
                refused = true;
                Log.w(LOG_TAG, "Android refused the task service", error);
            }
        }
        // Without the service the task still runs for as long as Android lets it.
        NotificationManager manager = notificationManager(context);
        if (manager != null) {
            createChannels(manager);
            manager.notify(
                    PROGRESS_NOTIFICATION,
                    progressNotification(context, running)
                            .setTimeoutAfter(PLAIN_PROGRESS_TIMEOUT_MS)
                            .build());
        }
    }

    /**
     * Ends the running task. A non-empty title announces how it went in a notification, or,
     * while the app is visible, {@code toast} does, which is empty when the app shows the
     * result itself.
     */
    static void finish(Context context, String title, String text, String toast) {
        running = null;
        if (service != null) {
            service.end();
        }
        NotificationManager manager = notificationManager(context);
        if (manager != null) {
            manager.cancel(PROGRESS_NOTIFICATION);
        }
        if (title.isEmpty()) {
            return;
        }
        if (visible) {
            showToast(context, toast);
        } else if (manager != null && manager.areNotificationsEnabled()) {
            createChannels(manager);
            manager.notify(RESULT_NOTIFICATION, resultNotification(context, title, text));
        } else {
            untold = toast;
        }
    }

    /** The app is visible and shows its task itself, so every notification goes. */
    static void onAppVisible(Context context) {
        visible = true;
        refused = false;
        timeLimitReached = false;
        if (service != null) {
            service.end();
        }
        NotificationManager manager = notificationManager(context);
        if (manager != null) {
            manager.cancel(PROGRESS_NOTIFICATION);
            manager.cancel(RESULT_NOTIFICATION);
        }
        showToast(context, untold);
        untold = "";
    }

    /** The person left the app: a running task goes on in the service. */
    static void onAppHidden(Context context) {
        visible = false;
        if (running != null) {
            showRunning(context);
        }
    }

    private static void showToast(Context context, String text) {
        if (!text.isEmpty()) {
            Toast.makeText(context, text, Toast.LENGTH_LONG).show();
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        NotificationManager manager = notificationManager(this);
        if (manager != null) {
            createChannels(manager);
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null) {
            starting = false;
            // START_STICKY: Android ended the process during a task and started the service
            // again without an intent. The task is gone, so only say so.
            announceInterruption();
            stopSelf();
            return START_NOT_STICKY;
        }
        if (ACTION_CANCEL.equals(intent.getAction())) {
            if (running != null) {
                CalibRawActivity.cancelTask();
            }
            if (service == this) {
                return START_STICKY;
            }
            // The service is not running in the foreground (refused, timed out, or the
            // notification button outlived its task); do not leave a background service alive.
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        starting = false;
        Progress progress = running;
        // startForegroundService requires startForeground even when the task ended or the
        // person came back meanwhile.
        if (!enterForeground(progress == null ? endedTask() : progress)
                || progress == null
                || visible) {
            end();
            return START_NOT_STICKY;
        }
        service = this;
        rememberInterruption(progress);
        holdWakeLock();
        return START_STICKY;
    }

    // Android 15: the service ran its six hours. The process keeps its work but may be frozen
    // until the app is opened, which allows the service again.
    @Override
    public void onTimeout(int startId, int foregroundServiceType) {
        Progress progress = running;
        timeLimitReached = true;
        end();
        NotificationManager manager = notificationManager(this);
        if (manager != null && progress != null) {
            manager.notify(
                    RESULT_NOTIFICATION,
                    resultNotification(this, progress.title, progress.timeLimitText));
        }
    }

    @Override
    public void onDestroy() {
        releaseWakeLock();
        if (service == this) {
            service = null;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private static int foregroundServiceType(Progress progress) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            return progress.dataSync
                    ? ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
                    : ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            // mediaProcessing was introduced in Android 15 (API 35).
            return ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC;
        }
        return 0;
    }

    private boolean enterForeground(Progress progress) {
        Notification notification = progressNotification(this, progress).build();
        int type = foregroundServiceType(progress);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(PROGRESS_NOTIFICATION, notification, type);
            } else {
                startForeground(PROGRESS_NOTIFICATION, notification);
            }
            activeForegroundType = type;
            return true;
        } catch (IllegalStateException | SecurityException error) {
            refused = true;
            Log.w(LOG_TAG, "Android refused the task service", error);
            return false;
        }
    }

    // Stands in for a task that ended before the service started.
    private Progress endedTask() {
        return new Progress(
                getString(R.string.app_name),
                "", -1, "", "", "", "", false);
    }

    private void showProgress(Progress progress) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM
                && foregroundServiceType(progress) != activeForegroundType) {
            if (!enterForeground(progress)) {
                end();
                return;
            }
        } else {
            NotificationManager manager = notificationManager(this);
            if (manager != null) {
                manager.notify(
                        PROGRESS_NOTIFICATION, progressNotification(this, progress).build());
            }
        }
        rememberInterruption(progress);
        // Only a task beyond the six hours, on versions without the service limit, needs it
        // again.
        holdWakeLock();
    }

    private void end() {
        clearInterruption();
        releaseWakeLock();
        activeForegroundType = 0;
        if (service == this) {
            service = null;
        }
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    private void holdWakeLock() {
        if (wakeLock == null) {
            PowerManager power = (PowerManager) getSystemService(Context.POWER_SERVICE);
            if (power == null) {
                return;
            }
            wakeLock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKE_LOCK_TAG);
            wakeLock.setReferenceCounted(false);
        }
        if (!wakeLock.isHeld()) {
            wakeLock.acquire(WAKE_LOCK_TIMEOUT_MS);
        }
    }

    private void releaseWakeLock() {
        if (wakeLock != null && wakeLock.isHeld()) {
            wakeLock.release();
        }
    }

    private void rememberInterruption(Progress progress) {
        if (progress.interruptedTitle.equals(rememberedTitle)) {
            return;
        }
        rememberedTitle = progress.interruptedTitle;
        preferences().edit()
                .putString(INTERRUPTED_TITLE, progress.interruptedTitle)
                .putString(INTERRUPTED_TEXT, progress.interruptedText)
                .apply();
    }

    private void clearInterruption() {
        rememberedTitle = "";
        preferences().edit()
                .remove(INTERRUPTED_TITLE)
                .remove(INTERRUPTED_TEXT)
                .apply();
    }

    private void announceInterruption() {
        NotificationManager manager = notificationManager(this);
        SharedPreferences prefs = preferences();
        String title = prefs.getString(INTERRUPTED_TITLE, "");
        String text = prefs.getString(INTERRUPTED_TEXT, "");
        clearInterruption();
        if (manager == null || title.isEmpty() || closedByPerson()) {
            return;
        }
        manager.cancel(PROGRESS_NOTIFICATION);
        manager.notify(RESULT_NOTIFICATION, resultNotification(this, title, text));
    }

    // Whether the last process ended because the person removed the app from the recent apps or
    // stopped it, and so knows that its task ended.
    private boolean closedByPerson() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return false;
        }
        try {
            ApplicationExitInfo last = CalibRawActivity.lastMainProcessExit(this);
            return last != null
                    && last.getReason() == ApplicationExitInfo.REASON_USER_REQUESTED;
        } catch (RuntimeException error) {
            Log.w(LOG_TAG, "Could not read the previous process exit", error);
            return false;
        }
    }

    private SharedPreferences preferences() {
        return getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    private static NotificationManager notificationManager(Context context) {
        return (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
    }

    private static void createChannels(NotificationManager manager) {
        NotificationChannel progress = new NotificationChannel(
                PROGRESS_CHANNEL, "Task progress", NotificationManager.IMPORTANCE_LOW);
        progress.setDescription(
                "Progress for exports, model downloads, and other long operations");
        progress.setShowBadge(false);
        manager.createNotificationChannel(progress);
        NotificationChannel results = new NotificationChannel(
                RESULT_CHANNEL, "Finished tasks", NotificationManager.IMPORTANCE_DEFAULT);
        results.setDescription("Tells you when a long operation is done");
        manager.createNotificationChannel(results);
    }

    private static Notification.Builder progressNotification(
            Context context, Progress progress) {
        boolean measured = progress.percent >= 0;
        Notification.Builder builder = new Notification.Builder(context, PROGRESS_CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(progress.title)
                .setContentText(progress.text)
                .setContentIntent(openApp(context))
                .setCategory(Notification.CATEGORY_PROGRESS)
                .setOnlyAlertOnce(true)
                .setOngoing(true)
                // The text says how long the task still takes; the time it began, or has run
                // for, would only compete with that.
                .setShowWhen(false);
        if (measured) {
            builder.setSubText(progress.percent + "%");
        }
        if (!progress.cancelLabel.isEmpty()) {
            PendingIntent cancel = PendingIntent.getService(
                    context,
                    0,
                    new Intent(context, TaskService.class).setAction(ACTION_CANCEL),
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
            builder.addAction(new Notification.Action.Builder(
                    null, progress.cancelLabel, cancel).build());
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            // Android otherwise holds a service's notification back for ten seconds.
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA) {
            // A Live Update: pinned, on the lock screen and as a chip in the status bar.
            Notification.ProgressStyle style = new Notification.ProgressStyle()
                    .setProgressIndeterminate(!measured);
            if (measured) {
                style.setProgress(progress.percent);
                builder.setShortCriticalText(progress.percent + "%");
            }
            builder.setStyle(style);
            builder.getExtras().putBoolean(EXTRA_REQUEST_PROMOTED_ONGOING, true);
        } else {
            builder.setStyle(new Notification.BigTextStyle().bigText(progress.text));
            builder.setProgress(100, Math.max(0, progress.percent), !measured);
        }
        return builder;
    }

    private static Notification resultNotification(Context context, String title, String text) {
        return new Notification.Builder(context, RESULT_CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text))
                .setContentIntent(openApp(context))
                .setCategory(Notification.CATEGORY_STATUS)
                .setAutoCancel(true)
                .build();
    }

    // As the launcher opens it, so the app returns to where it was or starts again.
    private static PendingIntent openApp(Context context) {
        Intent open = new Intent(context, CalibRawActivity.class)
                .setAction(Intent.ACTION_MAIN)
                .addCategory(Intent.CATEGORY_LAUNCHER)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return PendingIntent.getActivity(
                context,
                0,
                open,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }
}
