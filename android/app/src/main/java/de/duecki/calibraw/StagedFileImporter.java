package de.duecki.calibraw;

import android.app.Activity;
import android.content.ClipData;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.List;

/**
 * Copies picked files into a staging folder in the cache. Rust imports them,
 * validating each, and deletes the folder.
 */
final class StagedFileImporter {
    /** What one picker accepts and how its files are staged. */
    static final class Spec {
        final String label;
        final String mimeType;
        final int maxFiles;
        final long maxFileBytes;
        final String stagingPrefix;
        final String fallbackName;

        Spec(
                String label,
                String mimeType,
                int maxFiles,
                long maxFileBytes,
                String stagingPrefix,
                String fallbackName) {
            this.label = label;
            this.mimeType = mimeType;
            this.maxFiles = maxFiles;
            this.maxFileBytes = maxFileBytes;
            this.stagingPrefix = stagingPrefix;
            this.fallbackName = fallbackName;
        }
    }

    // .cube files have no registered MIME type, so any file can be picked.
    // The size matches MAX_CUBE_FILE_BYTES in calibraw-core.
    static final Spec LUTS = new Spec(
            "LUT", "*/*", 1024, 32L * 1024L * 1024L, "lut-import-", "LUT.cube");
    // Neither preset format has a MIME type every file app knows, so any file
    // can be picked. The count matches MAX_PRESET_FILES and the size
    // MAX_PRESET_BYTES in calibraw-core.
    static final Spec PRESETS = new Spec(
            "preset", "*/*", 4096, 4L * 1024L * 1024L, "preset-import-", "preset.calibraw-preset");
    // The size matches MAX_WATERMARK_FILE_BYTES in calibraw-ui.
    static final Spec WATERMARK = new Spec(
            "watermark", "image/*", 1, 64L * 1024L * 1024L, "watermark-import-", "watermark.png");
    // The size matches MAX_WATERMARK_FILE_BYTES in calibraw-ui, which also
    // reads Image effect pictures.
    static final Spec EFFECT_IMAGE = new Spec(
            "image", "image/*", 1, 64L * 1024L * 1024L, "image-import-", "image.png");
    // Fonts are often typed application/octet-stream, so any file can be
    // picked. The size matches MAX_FONT_FILE_BYTES in calibraw-core.
    static final Spec FONT = new Spec(
            "font", "*/*", 1, 64L * 1024L * 1024L, "font-import-", "font.ttf");
    // Edit files have no registered MIME type, so any file can be picked.
    // The size matches MAX_EDIT_PACKAGE_BYTES in calibraw-core (Android).
    static final Spec EDIT = new Spec(
            "edit", "*/*", 1, 673L * 1024L * 1024L, "edit-import-", "edit.calibraw-edit");

    interface Callbacks {
        /**
         * An empty folder and error mean the picker was cancelled. {@code leftOut} counts the
         * picked files beyond {@link Spec#maxFiles}, which were not copied.
         */
        void onFilesPicked(String stagingDirectory, int leftOut, String error);
    }

    private final Activity storage;
    private final Spec spec;
    private final Callbacks callbacks;

    StagedFileImporter(Activity storage, Spec spec, Callbacks callbacks) {
        this.storage = storage;
        this.spec = spec;
        this.callbacks = callbacks;
    }

    Intent createFilePickerIntent() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType(spec.mimeType);
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, spec.maxFiles > 1);
        return intent;
    }

    void handleFilePickerResult(int resultCode, Intent data) {
        List<Uri> picked = pickedUris(resultCode, data);
        if (picked.isEmpty()) {
            callbacks.onFilesPicked("", 0, "");
            return;
        }
        List<Uri> uris = picked.subList(0, Math.min(picked.size(), spec.maxFiles));
        int leftOut = picked.size() - uris.size();
        new Thread(
                () -> stageFiles(uris, leftOut), "CalibRaw " + spec.label + " import").start();
    }

    private List<Uri> pickedUris(int resultCode, Intent data) {
        List<Uri> uris = new ArrayList<>();
        if (resultCode != CalibRawActivity.RESULT_OK || data == null) {
            return uris;
        }
        ClipData clip = data.getClipData();
        if (clip != null) {
            for (int index = 0; index < clip.getItemCount(); index++) {
                Uri uri = clip.getItemAt(index).getUri();
                if (uri != null) {
                    uris.add(uri);
                }
            }
        } else if (data.getData() != null) {
            uris.add(data.getData());
        }
        return uris;
    }

    private void stageFiles(List<Uri> uris, int leftOut) {
        File staging = new File(
                storage.getCacheDir(),
                spec.stagingPrefix + Long.toUnsignedString(System.nanoTime()));
        try {
            if (!staging.mkdirs()) {
                throw new IllegalStateException(
                        "Could not create the " + spec.label + " import folder");
            }
            for (int index = 0; index < uris.size(); index++) {
                Uri uri = uris.get(index);
                // The index keeps files with the same name apart. Rust's
                // effect_graphics::staged_file_name removes it again; keep
                // the "<index>-<name>" form.
                File destination = new File(staging, index + "-" + safeFileName(queryName(uri)));
                try (InputStream input = storage.getContentResolver().openInputStream(uri);
                        OutputStream output = new FileOutputStream(destination)) {
                    if (input == null) {
                        throw new IllegalStateException("Android storage could not open " + uri);
                    }
                    BoundedStreams.copy(
                            input,
                            output,
                            spec.maxFileBytes,
                            "A " + spec.label + " file is larger than "
                                    + spec.maxFileBytes + " bytes");
                }
            }
            String stagedPath = staging.getAbsolutePath();
            storage.runOnUiThread(() -> callbacks.onFilesPicked(stagedPath, leftOut, ""));
        } catch (Exception error) {
            deleteStaging(staging);
            String message = error.toString();
            storage.runOnUiThread(() -> callbacks.onFilesPicked("", 0, message));
        }
    }

    private String queryName(Uri uri) {
        try (Cursor cursor = storage.getContentResolver().query(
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
        return spec.fallbackName;
    }

    // Keeps the name readable for the library while removing path separators.
    private static String safeFileName(String name) {
        String safe = name.replaceAll("[/\\\\\\x00]", "-");
        return safe.length() > 120 ? safe.substring(safe.length() - 120) : safe;
    }

    private static void deleteStaging(File staging) {
        File[] files = staging.listFiles();
        if (files != null) {
            for (File file : files) {
                //noinspection ResultOfMethodCallIgnored
                file.delete();
            }
        }
        //noinspection ResultOfMethodCallIgnored
        staging.delete();
    }
}
