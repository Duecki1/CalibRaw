package de.duecki.calibraw;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;

/**
 * Hands Rust's reports about long tasks to {@link TaskService}, and has Android ask once
 * whether CalibRaw may post notifications, after setup explained what they are for. The
 * service runs without that permission too; Android then lists it under the active apps only.
 */
final class TaskNotificationController {
    static final int REQUEST_POST_NOTIFICATIONS = 1004;

    private static final String PREFERENCES = "calibraw-notifications";
    private static final String ASKED_PERMISSION = "post-notifications-asked";

    private final Activity activity;
    // Outlives the activity, as a task may.
    private final Context context;
    private final SharedPreferences preferences;

    TaskNotificationController(Activity activity) {
        this.activity = activity;
        context = activity.getApplicationContext();
        preferences = activity.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    void show(TaskService.Progress progress) {
        activity.runOnUiThread(() -> TaskService.show(context, progress));
    }

    void finish(String title, String text, String toast) {
        activity.runOnUiThread(() -> {
            // Someone who closed the app knows that its task ended.
            String announced = activity.isFinishing() ? "" : title;
            TaskService.finish(context, announced, text, toast);
        });
    }

    void onVisibleChanged(boolean visible) {
        if (visible) {
            TaskService.onAppVisible(context);
        } else if (!activity.isFinishing()) {
            TaskService.onAppHidden(context);
        }
    }

    /**
     * Whether the person has yet to be asked for the permission to post notifications, which
     * apps need from Android 13 on. Any thread may call it.
     * https://developer.android.com/develop/ui/views/notifications/notification-permission
     */
    boolean permissionUnasked() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                && activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                        != PackageManager.PERMISSION_GRANTED
                && !preferences.getBoolean(ASKED_PERMISSION, false);
    }

    /**
     * The answer to setup's explanation of the notifications: has Android ask for the
     * permission, or notes that the person declined, so that setup does not ask again.
     */
    void answerExplanation(boolean ask) {
        if (!ask) {
            rememberAsked();
        } else if (permissionUnasked()) {
            activity.runOnUiThread(() -> activity.requestPermissions(
                    new String[] {Manifest.permission.POST_NOTIFICATIONS},
                    REQUEST_POST_NOTIFICATIONS));
        }
    }

    void onRequestPermissionsResult(int requestCode, int[] grantResults) {
        // Without results the request was interrupted, and setup asks again at the next start.
        if (requestCode == REQUEST_POST_NOTIFICATIONS && grantResults.length > 0) {
            rememberAsked();
        }
    }

    private void rememberAsked() {
        preferences.edit().putBoolean(ASKED_PERMISSION, true).apply();
    }
}
