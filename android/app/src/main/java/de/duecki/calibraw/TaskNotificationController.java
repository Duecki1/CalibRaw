package de.duecki.calibraw;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;

/**
 * Hands Rust's reports about long tasks to {@link TaskService}, and asks once whether
 * CalibRaw may post notifications. The service runs without that permission too; Android then
 * lists it under the active apps only.
 */
final class TaskNotificationController {
    static final int REQUEST_POST_NOTIFICATIONS = 1004;

    private static final String PREFERENCES = "calibraw-notifications";
    private static final String ASKED_PERMISSION = "post-notifications-asked";

    private final Activity activity;
    // Outlives the activity, as a task may.
    private final Context context;
    private final SharedPreferences preferences;

    // The last report, shown again once the permission is granted.
    private TaskService.Progress shown;
    private boolean permissionRequestInFlight;
    private boolean inFront;

    TaskNotificationController(Activity activity) {
        this.activity = activity;
        context = activity.getApplicationContext();
        preferences = activity.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    void show(TaskService.Progress progress) {
        activity.runOnUiThread(() -> {
            shown = progress;
            TaskService.show(context, progress);
            requestPermissionOnce();
        });
    }

    void finish(String title, String text) {
        activity.runOnUiThread(() -> {
            shown = null;
            TaskService.finish(context, title, text);
        });
    }

    void onInFrontChanged(boolean nowInFront) {
        inFront = nowInFront;
        if (nowInFront) {
            TaskService.onAppInFront(context);
        }
    }

    void onRequestPermissionsResult(int requestCode, int[] grantResults) {
        if (requestCode != REQUEST_POST_NOTIFICATIONS) {
            return;
        }
        permissionRequestInFlight = false;
        if (grantResults.length == 0) {
            return;
        }
        preferences.edit().putBoolean(ASKED_PERMISSION, true).apply();
        if (grantResults[0] == PackageManager.PERMISSION_GRANTED && shown != null) {
            TaskService.show(context, shown);
        }
    }

    private void requestPermissionOnce() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU
                || !inFront
                || permissionRequestInFlight
                || preferences.getBoolean(ASKED_PERMISSION, false)
                || activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                        == PackageManager.PERMISSION_GRANTED) {
            return;
        }
        permissionRequestInFlight = true;
        activity.requestPermissions(
                new String[] {Manifest.permission.POST_NOTIFICATIONS},
                REQUEST_POST_NOTIFICATIONS);
    }
}
