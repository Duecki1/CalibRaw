package de.duecki.calibraw;

import android.app.Activity;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.ContentObserver;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.DocumentsContract;
import android.util.Log;

import java.io.FileNotFoundException;
import java.util.Locale;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * The folder whose LUTs are used where they are: its picker, its grant and its files. The folder
 * is only read, so only read access is kept, which also keeps it out of {@link LinkedFolders}.
 */
final class LutFolderStore {
    private static final String LOG_TAG = "CalibRaw";
    private static final int ACCESS = Intent.FLAG_GRANT_READ_URI_PERMISSION;
    /** Where the picker opens: the folder picked last. */
    private static final String PICKER_URI_KEY = "lut-folder-document-uri";
    /** The tree in use, whose grant {@link LinkedFolders} must not give up. */
    private static final String TREE_URI_KEY = "lut-folder-tree-uri";
    /** How long a provider that still loads a folder, as from a network, is waited for. */
    private static final long LOADING_TIMEOUT_MS = 10_000L;
    /** A change reported before the wait began would be missed, so it asks again this often. */
    private static final long LOADING_RETRY_MS = 1_000L;
    private static final String[] COLUMNS = {
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED
    };

    interface Callbacks {
        /** An empty {@code treeUri} and error mean the picker was cancelled. */
        void onLutFolderPicked(String treeUri, String label, String error);
    }

    private final Activity storage;
    private final StorageManager photos;
    private final Callbacks callbacks;
    private final PickerLocationStore pickerLocations;

    LutFolderStore(Activity storage, StorageManager photos, Callbacks callbacks) {
        this.storage = storage;
        this.photos = photos;
        this.callbacks = callbacks;
        this.pickerLocations = new PickerLocationStore(storage);
    }

    Intent createFolderPickerIntent() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        intent.addFlags(ACCESS
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
                | Intent.FLAG_GRANT_PREFIX_URI_PERMISSION);
        Uri initialUri = pickerLocations.readContentUri(PICKER_URI_KEY);
        if (initialUri != null) {
            intent.putExtra(DocumentsContract.EXTRA_INITIAL_URI, initialUri);
        }
        return intent;
    }

    void handleFolderPickerResult(int resultCode, Intent data) {
        if (resultCode != Activity.RESULT_OK || data == null || data.getData() == null) {
            callbacks.onLutFolderPicked("", "", "");
            return;
        }
        Uri tree = data.getData();
        // Asking the provider about the folder can wait on a drive or a network.
        new Thread(() -> {
            try {
                storage.getContentResolver().takePersistableUriPermission(tree, ACCESS);
                LinkedFolders.TreeRoot root = LinkedFolders.queryTreeRoot(
                        storage.getContentResolver(), tree);
                pickerLocations.writeContentUri(PICKER_URI_KEY, root.document);
                pickerLocations.writeContentUri(TREE_URI_KEY, tree);
                callbacks.onLutFolderPicked(tree.toString(), root.label, "");
            } catch (Exception error) {
                Log.w(LOG_TAG, "Could not use the picked LUT folder", error);
                String message = error.getMessage();
                callbacks.onLutFolderPicked("", "", message == null ? error.toString() : message);
                if (!uses(pickerLocations, tree)) {
                    release(tree.toString());
                }
            }
        }, "CalibRaw LUT folder").start();
    }

    /** Whether {@code tree} is the LUT folder, whose read access must stay. */
    static boolean uses(PickerLocationStore pickerLocations, Uri tree) {
        return tree.equals(pickerLocations.readContentUri(TREE_URI_KEY));
    }

    /**
     * Gives up a folder that is no longer used. A folder that is also linked for its photos keeps
     * its access. Reaches the system, but no provider.
     */
    void release(String treeText) {
        Uri tree = Uri.parse(treeText);
        if (uses(pickerLocations, tree)) {
            pickerLocations.clear(TREE_URI_KEY);
        }
        if (!photos.isLinkedFolder(tree)) {
            storage.getContentResolver().releasePersistableUriPermission(tree, ACCESS);
        }
    }

    /**
     * The folders and {@code .cube} files directly in {@code documentId}, or in the linked folder
     * itself when it is empty. The first line is "complete" or "partial"; each further one is
     * "{folder|file}\t{encoded id}\t{encoded name}\t{bytes}\t{modified ms}". Reaches storage.
     */
    String list(String treeText, String documentId) throws Exception {
        Uri tree = Uri.parse(treeText);
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(
                tree, documentId.isEmpty() ? DocumentsContract.getTreeDocumentId(tree) : documentId);
        long deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(LOADING_TIMEOUT_MS);
        while (true) {
            CountDownLatch changed = new CountDownLatch(1);
            ContentObserver observer = new ContentObserver(null) {
                @Override
                public void onChange(boolean selfChange) {
                    changed.countDown();
                }
            };
            try (Cursor cursor = resolver().query(children, COLUMNS, null, null, null)) {
                if (cursor == null) {
                    throw new IllegalStateException("Android storage could not list the folder");
                }
                Bundle extras = cursor.getExtras();
                boolean loading = extras.getBoolean(DocumentsContract.EXTRA_LOADING, false);
                boolean failed = extras.getString(DocumentsContract.EXTRA_ERROR) != null;
                if (!loading || System.nanoTime() >= deadline) {
                    return encode(cursor, !loading && !failed);
                }
                cursor.registerContentObserver(observer);
                try {
                    //noinspection ResultOfMethodCallIgnored
                    changed.await(LOADING_RETRY_MS, TimeUnit.MILLISECONDS);
                } finally {
                    cursor.unregisterContentObserver(observer);
                }
            }
        }
    }

    private static String encode(Cursor cursor, boolean complete) {
        StringBuilder result = new StringBuilder(complete ? "complete\n" : "partial\n");
        while (cursor.moveToNext()) {
            String id = cursor.getString(0);
            String name = cursor.getString(1);
            if (id == null || name == null) {
                continue;
            }
            boolean folder = DocumentsContract.Document.MIME_TYPE_DIR.equals(cursor.getString(2));
            if (!folder && !name.toLowerCase(Locale.ROOT).endsWith(".cube")) {
                continue;
            }
            result.append(folder ? "folder" : "file")
                    .append('\t').append(Uri.encode(id))
                    .append('\t').append(Uri.encode(name))
                    .append('\t').append(cursor.isNull(3) ? 0L : Math.max(0L, cursor.getLong(3)))
                    .append('\t').append(cursor.isNull(4) ? 0L : Math.max(0L, cursor.getLong(4)))
                    .append('\n');
        }
        return result.toString();
    }

    /**
     * A descriptor of the file {@code documentId} that the caller owns, or -1 when the folder no
     * longer has it. Reaches storage.
     */
    int open(String treeText, String documentId) throws Exception {
        Uri document = DocumentsContract.buildDocumentUriUsingTree(Uri.parse(treeText), documentId);
        try {
            return NativeFileDescriptors.detach(
                    resolver().openFileDescriptor(document, "r"),
                    "Android storage returned no file descriptor");
        } catch (FileNotFoundException | IllegalArgumentException missing) {
            // AOSP's FileSystemProvider.isChildDocument, which the system asks before opening a
            // document of a tree, reports a missing file as an IllegalArgumentException.
            Log.w(LOG_TAG, "Could not open a LUT", missing);
            return -1;
        }
    }

    private ContentResolver resolver() {
        return storage.getContentResolver();
    }
}
