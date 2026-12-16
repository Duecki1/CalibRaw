package de.duecki.calibraw;

import android.app.Activity;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * Saves a file Rust wrote into the app's cache wherever the person chooses,
 * through the system's "Save to" dialog (ACTION_CREATE_DOCUMENT), which
 * reaches Downloads, cloud storage and USB drives without a permission. The
 * cache file is deleted once copied, cancelled or failed; leftovers are
 * removed by ExportPublisher.scavengeCachedExports.
 */
final class DocumentSaver {
    interface Callbacks {
        /** An empty location and error mean the dialog was cancelled. */
        void onDocumentSaved(String location, String error);
    }

    private final Activity activity;
    private final Callbacks callbacks;
    // UI thread only. One file waits for the dialog at a time.
    private String pendingPath;

    DocumentSaver(Activity activity, Callbacks callbacks) {
        this.activity = activity;
        this.callbacks = callbacks;
    }

    /** Opens the dialog for `cachedPath`; call on the UI thread. */
    Intent createSaveIntent(String cachedPath, String displayName, String mimeType) {
        if (pendingPath != null) {
            // A newer request replaces the one whose dialog did not answer.
            deleteQuietly(pendingPath);
            callbacks.onDocumentSaved("", "Another file was saved instead");
        }
        pendingPath = cachedPath;
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType(mimeType);
        intent.putExtra(Intent.EXTRA_TITLE, displayName);
        return intent;
    }

    void handleSaveResult(int resultCode, Intent data) {
        String cachedPath = pendingPath;
        pendingPath = null;
        if (cachedPath == null) {
            return;
        }
        Uri uri = resultCode == Activity.RESULT_OK && data != null ? data.getData() : null;
        if (uri == null) {
            deleteQuietly(cachedPath);
            callbacks.onDocumentSaved("", "");
            return;
        }
        new Thread(() -> copy(cachedPath, uri), "CalibRaw document save").start();
    }

    private void copy(String cachedPath, Uri uri) {
        File cached = new File(cachedPath);
        try (InputStream input = new FileInputStream(cached);
                OutputStream output = activity.getContentResolver().openOutputStream(uri, "w")) {
            if (output == null) {
                throw new IllegalStateException("Android storage could not open " + uri);
            }
            BoundedStreams.copy(
                    input, output, cached.length(), "The file changed while it was saved");
            String location = queryName(uri);
            activity.runOnUiThread(() -> callbacks.onDocumentSaved(location, ""));
        } catch (Exception error) {
            String message = error.toString();
            activity.runOnUiThread(() -> callbacks.onDocumentSaved("", message));
        } finally {
            deleteQuietly(cachedPath);
        }
    }

    private String queryName(Uri uri) {
        try (Cursor cursor = activity.getContentResolver().query(
                uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (column >= 0) {
                    String name = cursor.getString(column);
                    if (name != null && !name.isEmpty()) {
                        return name;
                    }
                }
            }
        } catch (Exception ignored) {
        }
        return uri.toString();
    }

    private static void deleteQuietly(String path) {
        //noinspection ResultOfMethodCallIgnored
        new File(path).delete();
    }
}
