package de.duecki.calibraw;

import android.Manifest;
import android.app.Activity;
import android.content.ContentResolver;
import android.content.ClipData;
import android.content.ContentValues;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.media.MediaScannerConnection;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.MediaStore;
import android.util.Log;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

final class ExportPublisher {
    static final int WRITE_EXPORT_PERMISSION = 1002;
    private static final String LOG_TAG = "CalibRaw";
    private static final int DELETE_ATTEMPTS = 3;
    private static final long STALE_EXPORT_CACHE_AGE_MS = 24L * 60L * 60L * 1000L;
    /** How long a legacy publish waits for the media scanner to report the content URI. */
    private static final long LEGACY_SCAN_TIMEOUT_MS = 5_000L;
    private static String exportDirectory(String mimeType) {
        return "video/mp4".equals(mimeType)
                ? Environment.DIRECTORY_MOVIES : Environment.DIRECTORY_PICTURES;
    }

    /** Where the export folder picker opens: the folder picked last. */
    private static final String FOLDER_PICKER_URI_KEY = "export-folder-tree-uri";

    interface Callbacks {
        /**
         * {@code uri} is the published content URI, or "" when Android did not report one. A
         * non-empty {@code fallbackReason} says why the export went to the CalibRaw folder instead
         * of the folder it was meant for.
         */
        void onExportPublished(String location, String uri, String error, String fallbackReason);
    }

    /** Kept apart from {@link Callbacks}, which a method reference fills. */
    interface FolderCallbacks {
        /** An empty {@code treeUri} and error mean the picker was cancelled. */
        void onExportFolderPicked(String treeUri, String label, String error);
    }

    /** Copies a finished export into a folder of the Storage Access Framework. */
    private interface FolderCopy {
        TreeLibraryStore.StoredExport copy(File cached) throws Exception;
    }

    private final CalibRawActivity activity;
    private final StorageManager storage;
    private final Callbacks callbacks;
    private final FolderCallbacks folderCallbacks;
    private final PickerLocationStore pickerLocations;
    private final AtomicReference<PendingLegacyExport> pendingLegacyExport = new AtomicReference<>();

    ExportPublisher(
            CalibRawActivity activity,
            StorageManager storage,
            Callbacks callbacks,
            FolderCallbacks folderCallbacks) {
        this.activity = activity;
        this.storage = storage;
        this.callbacks = callbacks;
        this.folderCallbacks = folderCallbacks;
        this.pickerLocations = new PickerLocationStore(activity);
    }

    /**
     * Asks for the folder of one export, batch, carousel or replay. The grant is not persisted:
     * it lasts until the device restarts, longer than the export, and a persisted one would list
     * the folder among the linked folders.
     */
    Intent createFolderPickerIntent() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                | Intent.FLAG_GRANT_PREFIX_URI_PERMISSION);
        Uri initialUri = pickerLocations.readContentUri(FOLDER_PICKER_URI_KEY);
        if (initialUri != null) {
            intent.putExtra(DocumentsContract.EXTRA_INITIAL_URI, initialUri);
        }
        return intent;
    }

    void handleFolderPickerResult(int resultCode, Intent data) {
        if (resultCode != Activity.RESULT_OK || data == null || data.getData() == null) {
            folderCallbacks.onExportFolderPicked("", "", "");
            return;
        }
        Uri treeUri = data.getData();
        // Asking the provider about the folder can wait on a drive or a network.
        new Thread(() -> {
            try {
                LinkedFolders.TreeRoot root = LinkedFolders.queryTreeRoot(
                        activity.getContentResolver(), treeUri);
                if (!root.supportsCreate) {
                    throw new IllegalArgumentException(
                            "CalibRaw cannot save exports in this folder. "
                                    + "Choose one it can write to.");
                }
                // The picker opens where a document is, so it is given the folder, not the tree.
                pickerLocations.writeContentUri(FOLDER_PICKER_URI_KEY, root.document);
                folderCallbacks.onExportFolderPicked(treeUri.toString(), root.label, "");
            } catch (Exception error) {
                Log.w(LOG_TAG, "Could not use the picked export folder", error);
                folderCallbacks.onExportFolderPicked("", "", reasonOf(error));
            }
        }, "CalibRaw export folder").start();
    }

    String createPendingExport(String requestedName, String mimeType) throws Exception {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return "";
        }
        String normalizedMime = AndroidStorageContract.normalizeExportMimeType(mimeType);
        String displayName = AndroidStorageContract.safeImageName(requestedName, normalizedMime);
        ContentResolver resolver = activity.getContentResolver();
        Uri uri = createPendingImage(displayName, normalizedMime);
        boolean transferred = false;
        try {
            ParcelFileDescriptor descriptor = resolver.openFileDescriptor(uri, "w");
            int fd = NativeFileDescriptors.detach(
                    descriptor, "Android MediaStore returned no file descriptor");
            transferred = true;
            String location = AndroidStorageContract.exportLocation(
                    exportDirectory(normalizedMime), displayName);
            return fd + "\t" + uri + "\t" + location;
        } finally {
            if (!transferred) {
                resolver.delete(uri, null, null);
            }
        }
    }

    /**
     * Publishes or deletes a pending export. A published export returns where MediaStore put it,
     * which carries a numbered name when the requested one was taken, or "" when MediaStore
     * cannot tell.
     */
    String finishPendingExport(String uriText, int successFlag) throws Exception {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || uriText == null || uriText.isEmpty()) {
            return "";
        }
        ContentResolver resolver = activity.getContentResolver();
        Uri uri = Uri.parse(uriText);
        boolean success = successFlag != 0;
        if (!success) {
            resolver.delete(uri, null, null);
            return "";
        }
        ContentValues values = new ContentValues();
        values.put(MediaStore.Images.Media.IS_PENDING, 0);
        if (resolver.update(uri, values, null, null) <= 0) {
            resolver.delete(uri, null, null);
            throw new IllegalStateException("Android MediaStore could not publish the export");
        }
        return publishedLocation(uri);
    }

    /**
     * The folder and name MediaStore gave a published item, or "" when it cannot be read.
     * MediaStore numbers a name that is already taken, so this can differ from the requested one.
     */
    private String publishedLocation(Uri uri) {
        String[] projection = {
                MediaStore.MediaColumns.RELATIVE_PATH, MediaStore.MediaColumns.DISPLAY_NAME};
        try (Cursor cursor = activity.getContentResolver().query(
                uri, projection, null, null, null)) {
            if (cursor == null || !cursor.moveToFirst()) {
                return "";
            }
            return AndroidStorageContract.mediaStoreLocation(
                    cursor.getString(0), cursor.getString(1));
        } catch (RuntimeException error) {
            Log.w(LOG_TAG, "Could not read the published export name", error);
            return "";
        }
    }

    void publishImage(String cachedPath, String displayName, String mimeType) {
        activity.runOnUiThread(() -> beginPublishImage(cachedPath, displayName, mimeType));
    }

    private void beginPublishImage(String cachedPath, String displayName, String mimeType) {
        String normalizedMime = AndroidStorageContract.normalizeExportMimeType(mimeType);
        if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.P
                && activity.checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE)
                != PackageManager.PERMISSION_GRANTED) {
            PendingLegacyExport replaced = pendingLegacyExport.getAndSet(
                    new PendingLegacyExport(cachedPath, displayName, normalizedMime));
            if (replaced != null) {
                deleteCachedExport(replaced.cachedPath);
                callbacks.onExportPublished(
                        "", "", "A newer export replaced the pending permission request", "");
            }
            activity.requestPermissions(
                    new String[]{Manifest.permission.WRITE_EXTERNAL_STORAGE},
                    WRITE_EXPORT_PERMISSION);
            return;
        }
        startPublishThread(cachedPath, displayName, normalizedMime);
    }


    private void startPublishThread(String cachedPath, String displayName, String mimeType) {
        new Thread(
                () -> publishImageInBackground(cachedPath, displayName, mimeType),
                "CalibRaw image publish").start();
    }

    private void publishImageInBackground(
            String cachedPath,
            String requestedName,
            String mimeType) {
        File cachedFile = new File(cachedPath);
        try {
            Published published = publishToMediaStore(cachedFile, requestedName, mimeType);
            callbacks.onExportPublished(published.location, published.uri, "", "");
        } catch (Exception error) {
            callbacks.onExportPublished("", "", error.toString(), "");
        } finally {
            deleteCachedExport(cachedFile);
        }
    }

    /** Copies a finished export beside the photo it was made from, in the photo's linked folder. */
    void publishImageBesidePhoto(
            String cachedPath,
            String displayName,
            String mimeType,
            String photoUri,
            String photoName) {
        startFolderPublish(cachedPath, displayName, mimeType, cached -> {
            Uri photo = Uri.parse(photoUri);
            TreeLibraryStore store = storage.linkedStoreOf(photo);
            store.verify(photo, photoName);
            return store.storeExport(
                    cached, store.folderOf(photo, photoName), displayName, mimeType);
        });
    }

    /** Copies a finished export into a folder picked for it. */
    void publishImageToFolder(
            String cachedPath,
            String displayName,
            String mimeType,
            String treeUri,
            String label) {
        startFolderPublish(cachedPath, displayName, mimeType, cached -> {
            // Used for this one copy and never linked, so it lists nothing in the library.
            TreeLibraryStore store = new TreeLibraryStore(
                    activity, AndroidStorageContract.sha256Hex(treeUri), Uri.parse(treeUri), label);
            return store.storeExport(cached, "", displayName, mimeType);
        });
    }

    private void startFolderPublish(
            String cachedPath, String displayName, String mimeType, FolderCopy copy) {
        new Thread(
                () -> publishToFolderInBackground(cachedPath, displayName, mimeType, copy),
                "CalibRaw image publish").start();
    }

    /**
     * Copies the export into its folder. When that fails, the export is saved to the CalibRaw
     * folder instead, so the render is not lost, and the failure is reported with it.
     */
    private void publishToFolderInBackground(
            String cachedPath,
            String requestedName,
            String mimeType,
            FolderCopy copy) {
        File cachedFile = new File(cachedPath);
        try {
            TreeLibraryStore.StoredExport stored = copy.copy(cachedFile);
            callbacks.onExportPublished(stored.location, stored.documentUri, "", "");
        } catch (Exception folderError) {
            Log.w(LOG_TAG, "Could not save the export in its folder", folderError);
            try {
                Published published = publishToMediaStoreInstead(
                        cachedFile, requestedName, mimeType, folderError);
                callbacks.onExportPublished(
                        published.location, published.uri, "", reasonOf(folderError));
            } catch (Exception fallbackError) {
                if (fallbackError != folderError) {
                    Log.w(LOG_TAG, "Could not save the export to the CalibRaw folder either",
                            fallbackError);
                }
                callbacks.onExportPublished("", "", folderError.toString(), "");
            }
        } finally {
            deleteCachedExport(cachedFile);
        }
    }

    /**
     * Publishes to MediaStore as {@link #publishImage} does. Android 8 and 9 need the storage
     * permission for that, which this background thread cannot ask for, so without it
     * {@code folderError} is thrown again.
     */
    private Published publishToMediaStoreInstead(
            File cachedFile,
            String requestedName,
            String mimeType,
            Exception folderError) throws Exception {
        if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.P
                && activity.checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE)
                != PackageManager.PERMISSION_GRANTED) {
            throw folderError;
        }
        return publishToMediaStore(cachedFile, requestedName, mimeType);
    }

    /** Copies a finished export into the CalibRaw folder in MediaStore under a safe name. */
    private Published publishToMediaStore(
            File cachedFile,
            String requestedName,
            String mimeType) throws Exception {
        String normalizedMime = AndroidStorageContract.normalizeExportMimeType(mimeType);
        String displayName = AndroidStorageContract.safeImageName(requestedName, normalizedMime);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            return publishImageScoped(cachedFile, displayName, normalizedMime);
        }
        return publishImageLegacy(cachedFile, displayName, normalizedMime);
    }

    private static String reasonOf(Exception error) {
        String message = error.getMessage();
        return message == null || message.isEmpty() ? error.toString() : message;
    }

    private Uri createPendingImage(String displayName, String mimeType) {
        ContentValues values = new ContentValues();
        values.put(MediaStore.Images.Media.DISPLAY_NAME, displayName);
        values.put(MediaStore.Images.Media.MIME_TYPE, mimeType);
        values.put(
                MediaStore.Images.Media.RELATIVE_PATH,
                AndroidStorageContract.exportRelativePath(exportDirectory(mimeType)));
        values.put(MediaStore.Images.Media.IS_PENDING, 1);

        Uri uri = activity.getContentResolver().insert(
                "video/mp4".equals(mimeType)
                        ? MediaStore.Video.Media.EXTERNAL_CONTENT_URI
                        : MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values);
        if (uri == null) {
            throw new IllegalStateException("Android MediaStore could not create the export");
        }
        return uri;
    }

    private Published publishImageScoped(
            File cachedFile,
            String displayName,
            String mimeType) throws Exception {
        ContentResolver resolver = activity.getContentResolver();
        Uri uri = createPendingImage(displayName, mimeType);
        boolean published = false;
        try {
            try (InputStream input = new FileInputStream(cachedFile);
                 OutputStream output = resolver.openOutputStream(uri, "w")) {
                if (output == null) {
                    throw new IllegalStateException("Android MediaStore returned no output stream");
                }
                BoundedStreams.copy(input, output, Long.MAX_VALUE, "Export is too large");
            }
            ContentValues values = new ContentValues();
            values.put(MediaStore.Images.Media.IS_PENDING, 0);
            if (resolver.update(uri, values, null, null) <= 0) {
                throw new IllegalStateException("Android MediaStore could not publish the export");
            }
            published = true;
            String location = publishedLocation(uri);
            return new Published(
                    location.isEmpty()
                            ? AndroidStorageContract.exportLocation(
                                    exportDirectory(mimeType), displayName)
                            : location,
                    uri.toString());
        } finally {
            if (!published) {
                resolver.delete(uri, null, null);
            }
        }
    }

    @SuppressWarnings("deprecation")
    private Published publishImageLegacy(
            File cachedFile,
            String displayName,
            String mimeType) throws Exception {
        File pictures = Environment.getExternalStoragePublicDirectory(
                exportDirectory(mimeType));
        File directory = new File(pictures, "CalibRaw");
        if (!directory.isDirectory() && !directory.mkdirs()) {
            throw new IllegalStateException("Could not create " + directory);
        }
        File destination = AndroidStorageContract.uniqueFile(directory, displayName);
        try (InputStream input = new FileInputStream(cachedFile);
             FileOutputStream output = new FileOutputStream(destination)) {
            BoundedStreams.copy(input, output, Long.MAX_VALUE, "Export is too large");
            output.getFD().sync();
        }
        // The scan reports the content URI that sharing needs. This runs on the publish thread, so
        // waiting is bounded and an unreported URI only disables sharing.
        CountDownLatch scanned = new CountDownLatch(1);
        AtomicReference<String> scannedUri = new AtomicReference<>("");
        MediaScannerConnection.scanFile(
                activity,
                new String[]{destination.getAbsolutePath()},
                new String[]{mimeType},
                (path, uri) -> {
                    if (uri != null) {
                        scannedUri.set(uri.toString());
                    }
                    scanned.countDown();
                });
        if (!scanned.await(LEGACY_SCAN_TIMEOUT_MS, TimeUnit.MILLISECONDS)) {
            Log.w(LOG_TAG, "Media scan did not finish for " + destination);
        }
        return new Published(destination.getAbsolutePath(), scannedUri.get());
    }

    /** Opens the Android share sheet for a published export's content URI. */
    void shareExport(String uriText, String mimeType) {
        activity.runOnUiThread(() -> {
            try {
                Uri uri = Uri.parse(uriText);
                Intent send = new Intent(Intent.ACTION_SEND)
                        .setType(AndroidStorageContract.normalizeExportMimeType(mimeType))
                        .putExtra(Intent.EXTRA_STREAM, uri)
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                // The chooser and its targets read the grant from ClipData.
                send.setClipData(ClipData.newRawUri("", uri));
                Intent chooser = Intent.createChooser(send, null)
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                activity.startActivity(chooser);
            } catch (RuntimeException error) {
                Log.w(LOG_TAG, "Could not open the share sheet for " + uriText, error);
            }
        });
    }

    /** Opens the Android share sheet for published exports' content URIs, one per line. */
    void shareExports(String uriTexts, String mimeType) {
        activity.runOnUiThread(() -> {
            try {
                ArrayList<Uri> uris = new ArrayList<>();
                ClipData clip = null;
                for (String uriText : uriTexts.split("\n")) {
                    Uri uri = Uri.parse(uriText);
                    uris.add(uri);
                    if (clip == null) {
                        clip = ClipData.newRawUri("", uri);
                    } else {
                        clip.addItem(new ClipData.Item(uri));
                    }
                }
                Intent send = new Intent(Intent.ACTION_SEND_MULTIPLE)
                        .setType(AndroidStorageContract.normalizeExportMimeType(mimeType))
                        .putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                // The chooser and its targets read the grants from ClipData.
                send.setClipData(clip);
                Intent chooser = Intent.createChooser(send, null)
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                activity.startActivity(chooser);
            } catch (RuntimeException error) {
                Log.w(LOG_TAG, "Could not open the share sheet for " + uriTexts, error);
            }
        });
    }

    boolean onRequestPermissionsResult(
            int requestCode,
            String[] permissions,
            int[] grantResults) {
        if (requestCode != WRITE_EXPORT_PERMISSION) {
            return false;
        }
        PendingLegacyExport pending = pendingLegacyExport.getAndSet(null);
        if (grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED
                && pending != null) {
            startPublishThread(
                    pending.cachedPath,
                    pending.displayName,
                    pending.mimeType);
        } else {
            if (pending != null) {
                deleteCachedExport(pending.cachedPath);
            }
            callbacks.onExportPublished(
                    "",
                    "",
                    "Storage permission is required to export on Android 8 and 9",
                    "");
        }
        return true;
    }

    void scavengeCachedExports() {
        File directory = new File(activity.getCacheDir(), "exports");
        File[] cachedExports = directory.listFiles();
        if (cachedExports == null) {
            return;
        }
        long now = System.currentTimeMillis();
        for (File cached : cachedExports) {
            if (Thread.currentThread().isInterrupted()) {
                return;
            }
            long modified = cached.lastModified();
            boolean isStale = cached.isFile()
                    && modified > 0L
                    && now >= modified
                    && now - modified >= STALE_EXPORT_CACHE_AGE_MS;
            if (isStale) {
                deleteCachedExport(cached);
            }
        }
    }

    private static void deleteCachedExport(String cachedPath) {
        deleteCachedExport(new File(cachedPath));
    }

    private static void deleteCachedExport(File cached) {
        try {
            for (int attempt = 1; attempt <= DELETE_ATTEMPTS; attempt++) {
                if (!cached.exists() || cached.delete()) {
                    return;
                }
                if (attempt < DELETE_ATTEMPTS) {
                    Thread.yield();
                }
            }
            Log.w(
                    LOG_TAG,
                    "Could not delete export-cache file after " + DELETE_ATTEMPTS
                            + " attempts; the export-cache scavenger will retry stale files: "
                            + cached);
        } catch (RuntimeException error) {
            Log.w(
                    LOG_TAG,
                    "Could not delete export-cache file; "
                            + "the export-cache scavenger will retry stale files: " + cached,
                    error);
        }
    }

    private static final class Published {
        final String location;
        final String uri;

        Published(String location, String uri) {
            this.location = location;
            this.uri = uri;
        }
    }

    private static final class PendingLegacyExport {
        final String cachedPath;
        final String displayName;
        final String mimeType;

        PendingLegacyExport(String cachedPath, String displayName, String mimeType) {
            this.cachedPath = cachedPath;
            this.displayName = displayName;
            this.mimeType = mimeType;
        }
    }
}
