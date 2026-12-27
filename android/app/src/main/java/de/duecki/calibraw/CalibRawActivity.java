package de.duecki.calibraw;

import android.annotation.TargetApi;
import android.app.ActivityManager;
import android.app.ApplicationExitInfo;
import android.app.NativeActivity;
import android.content.pm.ActivityInfo;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.res.Configuration;
import android.os.Build;
import android.os.Bundle;
import android.os.Process;
import android.graphics.Insets;
import android.view.Display;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.inputmethod.InputMethodManager;
import android.widget.Toast;
import android.util.Log;
import android.window.OnBackInvokedDispatcher;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class CalibRawActivity extends NativeActivity {
    // Construct on the attached Rust worker using this Activity's class loader.
    ReplayVideoEncoder createReplayEncoder(String path, int width, int height, int fps)
            throws Exception {
        return new ReplayVideoEncoder(path, width, height, fps);
    }

    long supportedReplaySize(int width, int height, int fps) {
        return ReplayVideoEncoder.supportedSize(width, height, fps);
    }

    private static final String LOG_TAG = "CalibRaw";

    private static final int TABLET_SMALLEST_WIDTH_DP = 600;
    private static final int OPEN_RAW_DOCUMENT = 1001;
    private static final int OPEN_CAMERA_PROFILE_FOLDER = 1003;
    private static final int OPEN_LUT_FILES = 1004;
    private static final int OPEN_WATERMARK_IMAGE = 1005;
    private static final int LINK_FOLDER = 1006;
    private static final int OPEN_EFFECT_IMAGE = 1007;
    private static final int OPEN_FONT_FILE = 1008;
    private static final int OPEN_EXPORT_FOLDER = 1009;
    private static final int OPEN_EDIT_PACKAGE = 1010;
    private static final int SAVE_DOCUMENT = 1011;
    private static final int OPEN_PRESET_FILES = 1012;
    private static final int OPEN_LUT_FOLDER = 1013;
    // A launch with this extra set to true times GPU processing stages
    // (`cargo xtask android-bench`).
    private static final String EXTRA_GPU_STAGE_TIMING = "de.duecki.calibraw.GPU_STAGE_TIMING";

    private StorageManager storageManager;
    private ProfileImporter profileImporter;
    private StagedFileImporter lutImporter;
    private LutFolderStore lutFolder;
    private StagedFileImporter presetImporter;
    private StagedFileImporter watermarkImporter;
    private StagedFileImporter effectImageImporter;
    private StagedFileImporter fontImporter;
    private StagedFileImporter editPackageImporter;
    private DocumentSaver documentSaver;
    private ExportPublisher exportPublisher;
    private TaskNotificationController taskNotificationController;
    // Created on first use; UI thread only.
    private HardwareKeyboard hardwareKeyboard;
    private NumericInputView numericInputView;
    // The view that had input focus before the number layout took it.
    private View focusBeforeNumericInput;
    // Full screen hides the system bars. UI thread only.
    private boolean systemBarsHidden;
    // Whether this process was started by GpuLossRestartActivity. Kept for the
    // process, as the activity's intent changes with "Open with" and Share.
    private static volatile boolean restartedAfterGpuLoss;
    // Android's draw-finished reports waiting for Rust to present a frame, chained into
    // one Runnable; null when none waits. UI thread only.
    private Runnable pendingDrawFinished;
    // Releases pendingDrawFinished if Rust never presents, so the window still shows.
    // The wait only has to cover a slow cold start; the value is a choice, not a
    // platform limit.
    private static final long DRAW_FINISHED_FALLBACK_MS = 4000;
    private final Runnable drawFinishedFallback = () -> {
        if (pendingDrawFinished != null) {
            Log.w(LOG_TAG, "No frame presented in " + DRAW_FINISHED_FALLBACK_MS
                    + " ms; reporting the window drawn anyway");
        }
        releaseDrawFinished();
    };
    private final ExecutorService startupMaintenanceExecutor =
            Executors.newSingleThreadExecutor(runnable ->
                    new Thread(runnable, "CalibRaw startup maintenance"));

    static {
        System.loadLibrary("calibraw");
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        updateRequestedOrientation(getResources().getConfiguration());
        hardwareKeyboard = new HardwareKeyboard(this);
        hardwareKeyboard.report(getResources().getConfiguration());
        nativeOnDensityChanged(getResources().getConfiguration().densityDpi);
        // Before NativeActivity starts Rust, which asks for it.
        Intent launch = getIntent();
        if (launch != null && launch.getBooleanExtra(
                GpuLossRestartActivity.EXTRA_RESTARTED_AFTER_GPU_LOSS, false)) {
            restartedAfterGpuLoss = true;
        }
        // NativeActivity may start Rust during creation, so install this bridge first.
        taskNotificationController = new TaskNotificationController(this);
        super.onCreate(savedInstanceState);
        storageManager = new StorageManager(this, new StorageManager.Callbacks() {
            @Override
            public void onFilePicked(
                    String cachedPath,
                    String displayName,
                    String libraryUri,
                    String error,
                    boolean temporary) {
                nativeOnFilePicked(cachedPath, displayName, libraryUri, error, temporary);
            }

            @Override
            public void onFilePickedFd(int fd, String displayName, String libraryUri, String error) {
                nativeOnFilePickedFd(fd, displayName, libraryUri, error);
            }

            @Override
            public void onImportProgress(int completedCount, int totalCount) {
                nativeOnImportProgress(completedCount, totalCount);
            }

            @Override
            public void onImportBatchFinished(int importedCount, int failedCount, String errors) {
                nativeOnImportBatchFinished(importedCount, failedCount, errors);
            }

            @Override
            public void onFolderLinked(String key, String error) {
                nativeOnFolderLinked(key, error);
            }

            @Override
            public void onLibraryChanged() {
                nativeOnLibraryChanged();
            }
        }, new StorageManager.ImportCallbacks() {
            @Override
            public void onFilePickedFd(int fd, String displayName, String libraryUri, String error) {
                nativeOnExternalFilePickedFd(fd, displayName, libraryUri, error);
            }

            @Override
            public void onImportProgress(int completedCount, int totalCount) {
                nativeOnImportProgress(completedCount, totalCount);
            }

            @Override
            public void onImportBatchFinished(int importedCount, int failedCount, String errors) {
                nativeOnExternalImportBatchFinished(importedCount, failedCount, errors);
            }
        });
        profileImporter = new ProfileImporter(this, new ProfileImporter.Callbacks() {
            @Override
            public void onImportStarted(String displayName) {
                nativeOnCameraProfileFolderImportStarted(displayName);
            }

            @Override
            public void onFolderPicked(
                    String cachedPath, String displayName, int profileCount, String error) {
                nativeOnCameraProfileFolderPicked(cachedPath, displayName, profileCount, error);
            }
        });
        lutImporter = new StagedFileImporter(
                this, StagedFileImporter.LUTS, CalibRawActivity::nativeOnLutFilesPicked);
        lutFolder = new LutFolderStore(
                this, storageManager, CalibRawActivity::nativeOnLutFolderPicked);
        presetImporter = new StagedFileImporter(
                this, StagedFileImporter.PRESETS, CalibRawActivity::nativeOnPresetFilesPicked);
        watermarkImporter = new StagedFileImporter(
                this,
                StagedFileImporter.WATERMARK,
                CalibRawActivity::nativeOnWatermarkImagePicked);
        effectImageImporter = new StagedFileImporter(
                this,
                StagedFileImporter.EFFECT_IMAGE,
                CalibRawActivity::nativeOnEffectGraphicPicked);
        fontImporter = new StagedFileImporter(
                this, StagedFileImporter.FONT, CalibRawActivity::nativeOnEffectGraphicPicked);
        editPackageImporter = new StagedFileImporter(
                this, StagedFileImporter.EDIT, CalibRawActivity::nativeOnEditPackagePicked);
        documentSaver = new DocumentSaver(this, CalibRawActivity::nativeOnDocumentSaved);
        exportPublisher = new ExportPublisher(
                this,
                storageManager,
                CalibRawActivity::nativeOnExportPublished,
                CalibRawActivity::nativeOnExportFolderPicked);

        configureSystemBarsAndInsets();
        scavengeTemporaryFilesAsync();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                    this::handleBack);
        }
        // A restored activity already handled its launch intent before it was recreated.
        if (savedInstanceState == null) {
            openExternalDocuments(getIntent());
        }
    }

    // singleTask delivers "Open with" and Share to the running activity here.
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        openExternalDocuments(intent);
    }

    private void openExternalDocuments(Intent intent) {
        // Recents relaunches the task with its original intent; that photo was already imported.
        if (intent == null
                || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            return;
        }
        storageManager.openExternalDocuments(intent);
    }

    @Override
    protected void onStart() {
        nativeOnVisibleChanged(true);
        taskNotificationController.onVisibleChanged(true);
        super.onStart();
    }

    // Sync may have changed a linked folder while another app was in front.
    @Override
    protected void onResume() {
        // Before Rust may draw again: work without a window ends here (onPause).
        nativeOnInFrontChanged(true);
        super.onResume();
        if (storageManager != null) {
            storageManager.checkLinkedFolderForChanges();
        }
    }

    // super.onPause returns once Rust's event loop has seen the pause (android-activity's
    // set_activity_state) and draws no more frames, so a running task may advance without the
    // window from here on.
    @Override
    protected void onPause() {
        super.onPause();
        nativeOnInFrontChanged(false);
    }

    @Override
    protected void onStop() {
        // Before super.onStop waits for Rust's event loop: Android lets TaskService start only
        // shortly after the app was visible.
        taskNotificationController.onVisibleChanged(false);
        super.onStop();
        nativeOnVisibleChanged(false);
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        // Before NativeActivity tells Rust, which then asks for the density.
        nativeOnDensityChanged(newConfig.densityDpi);
        super.onConfigurationChanged(newConfig);
        updateRequestedOrientation(newConfig);
        hardwareKeyboard.report(newConfig);
    }

    // Without a vote, Android infers the window's rate from how fast it presents. A FIFO
    // swapchain presents at the current rate, so some phones (Samsung's adaptive mode) keep
    // the app at 60 Hz. The vote only applies while frames arrive; egui presents nothing
    // when idle, so the display may still drop its rate then.
    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        super.surfaceChanged(holder, format, width, height);
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return;
        }
        Display display = getDisplay();
        if (display == null) {
            return;
        }
        // The highest rate that needs no resolution change.
        Display.Mode current = display.getMode();
        float rate = current.getRefreshRate();
        for (Display.Mode mode : display.getSupportedModes()) {
            if (mode.getPhysicalWidth() == current.getPhysicalWidth()
                    && mode.getPhysicalHeight() == current.getPhysicalHeight()) {
                rate = Math.max(rate, mode.getRefreshRate());
            }
        }
        try {
            holder.getSurface().setFrameRate(rate, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT);
        } catch (RuntimeException error) {
            Log.w(LOG_TAG, "Could not request a " + rate + " Hz frame rate", error);
        }
    }

    // ViewRootImpl tells the window manager the window is drawn once this callback runs
    // drawingFinished, and the window manager then removes the splash screen and animates
    // the window in. NativeActivity only implements the blocking surfaceRedrawNeeded, whose
    // default async wrapper (SurfaceHolder.Callback2) reports at once, and android-activity
    // returns from onNativeWindowRedrawNeeded before Rust has drawn. The launch animation
    // then showed an empty surface. Hold the report until Rust has presented a frame
    // (onFramePresented), as GLSurfaceView does for its render thread. Sources: AOSP
    // frameworks/base ViewRootImpl.performDraw, SurfaceCallbackHelper, NativeActivity;
    // the NDK's native_activity.h onNativeWindowRedrawNeeded contract.
    @Override
    public void surfaceRedrawNeededAsync(SurfaceHolder holder, Runnable drawingFinished) {
        Runnable earlier = pendingDrawFinished;
        pendingDrawFinished = earlier == null
                ? drawingFinished
                : () -> {
                    earlier.run();
                    drawingFinished.run();
                };
        // Before the redraw command reaches Rust, so the frame it triggers sees the request.
        nativeOnRedrawNeeded();
        super.surfaceRedrawNeeded(holder);
        View decorView = getWindow().getDecorView();
        decorView.removeCallbacks(drawFinishedFallback);
        decorView.postDelayed(drawFinishedFallback, DRAW_FINISHED_FALLBACK_MS);
    }

    // Rust has presented a frame that started after the last nativeOnRedrawNeeded.
    // Called from the Rust thread.
    public void onFramePresented() {
        runOnUiThread(this::releaseDrawFinished);
    }

    // Without a surface there is nothing left to wait for; GLSurfaceView also reports early.
    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        releaseDrawFinished();
        super.surfaceDestroyed(holder);
    }

    private void releaseDrawFinished() {
        getWindow().getDecorView().removeCallbacks(drawFinishedFallback);
        Runnable finished = pendingDrawFinished;
        pendingDrawFinished = null;
        if (finished != null) {
            finished.run();
        }
    }

    private void updateRequestedOrientation(Configuration configuration) {
        int orientation = configuration.smallestScreenWidthDp >= TABLET_SMALLEST_WIDTH_DP
                ? ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                : ActivityInfo.SCREEN_ORIENTATION_PORTRAIT;
        if (getRequestedOrientation() != orientation) {
            setRequestedOrientation(orientation);
        }
    }

    private void scavengeTemporaryFilesAsync() {
        StorageManager manager = storageManager;
        ExportPublisher publisher = exportPublisher;
        startupMaintenanceExecutor.execute(() -> {
            try {
                manager.scavengeTemporaryRawFiles();
            } catch (RuntimeException error) {
                Log.w(LOG_TAG, "Could not scavenge temporary RAW files", error);
            }
            try {
                publisher.scavengeCachedExports();
            } catch (RuntimeException error) {
                Log.w(LOG_TAG, "Could not scavenge cached exports", error);
            }
            manager.maintainThumbnailCache();
        });
    }

    public void scavengeCameraProfileMirrors(String activeMirrorPath) {
        ProfileImporter importer = profileImporter;
        final String configuredMirror = activeMirrorPath == null ? "" : activeMirrorPath;
        startupMaintenanceExecutor.execute(() -> {
            try {
                importer.scavengeCameraProfileMirrors(configuredMirror);
            } catch (Exception error) {
                Log.w(LOG_TAG, "Could not scavenge stale camera-profile mirrors", error);
            }
        });
    }

    @SuppressWarnings("deprecation") // Required on API 30–34; API 35+ is always edge-to-edge.
    private void configureSystemBarsAndInsets() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
                getWindow().setDecorFitsSystemWindows(false);
            }
            View decorView = getWindow().getDecorView();
            decorView.setOnApplyWindowInsetsListener((view, windowInsets) -> {
                Insets safeInsets = windowInsets.getInsets(
                        WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                nativeOnSystemInsetsChanged(
                        safeInsets.left, safeInsets.top, safeInsets.right, safeInsets.bottom);
                // Edge-to-edge windows are not resized for the soft keyboard; it overlays
                // the surface, so the UI moves dialogs above it itself.
                nativeOnKeyboardInsetChanged(
                        windowInsets.getInsets(WindowInsets.Type.ime()).bottom);
                return windowInsets;
            });
            decorView.requestApplyInsets();
        } else {
            nativeOnSystemInsetsChanged(0, 0, 0, 0);
        }
    }

    @SuppressWarnings("deprecation")
    public void setLightSystemBars(int lightFlag) {
        final boolean light = lightFlag != 0;
        runOnUiThread(() -> {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                WindowInsetsController controller = getWindow().getInsetsController();
                if (controller != null) {
                    int mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                            | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                    controller.setSystemBarsAppearance(light ? mask : 0, mask);
                }
            } else {
                View decorView = getWindow().getDecorView();
                int mask = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR
                        | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
                int visibility = decorView.getSystemUiVisibility();
                decorView.setSystemUiVisibility(
                        light ? visibility | mask : visibility & ~mask);
            }
        });
    }

    // Full screen hides the status and navigation bars; a swipe from the edge shows them for a
    // moment without moving the photo.
    public void setSystemBarsHidden(int hiddenFlag) {
        final boolean hidden = hiddenFlag != 0;
        runOnUiThread(() -> {
            systemBarsHidden = hidden;
            applySystemBarsVisibility();
        });
    }

    @SuppressWarnings("deprecation") // The flags are required on API 26–29.
    private void applySystemBarsVisibility() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller == null) {
                return;
            }
            if (systemBarsHidden) {
                controller.setSystemBarsBehavior(
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                controller.hide(WindowInsets.Type.systemBars());
            } else {
                controller.show(WindowInsets.Type.systemBars());
            }
        } else {
            View decorView = getWindow().getDecorView();
            int mask = View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                    | View.SYSTEM_UI_FLAG_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION;
            int visibility = decorView.getSystemUiVisibility();
            decorView.setSystemUiVisibility(
                    systemBarsHidden ? visibility | mask : visibility & ~mask);
        }
    }

    // Dialogs and other apps can bring the bars back; Full screen hides them again on return.
    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus && systemBarsHidden) {
            applySystemBarsVisibility();
        }
    }

    // Shows the soft keyboard's number layout while the UI edits a number. Showing and hiding the
    // keyboard stays with winit; this only moves input focus between NativeActivity's view, which
    // gets the text layout, and NumericInputView.
    public void setNumericKeyboard(int numericFlag) {
        final boolean numeric = numericFlag != 0;
        runOnUiThread(() -> {
            InputMethodManager inputMethods = getSystemService(InputMethodManager.class);
            if (numeric) {
                if (numericInputView == null) {
                    numericInputView = new NumericInputView(this);
                    addContentView(numericInputView, new ViewGroup.LayoutParams(1, 1));
                }
                if (numericInputView.hasFocus()) {
                    return;
                }
                focusBeforeNumericInput = getWindow().getCurrentFocus();
                numericInputView.requestFocus();
                inputMethods.restartInput(numericInputView);
                inputMethods.showSoftInput(numericInputView, 0);
            } else if (numericInputView != null && numericInputView.hasFocus()) {
                View previous = focusBeforeNumericInput;
                focusBeforeNumericInput = null;
                if (previous != null && previous.requestFocus()) {
                    inputMethods.restartInput(previous);
                } else {
                    numericInputView.clearFocus();
                }
            }
        });
    }

    @SuppressWarnings("deprecation")
    @Override
    public void onBackPressed() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            super.onBackPressed();
            return;
        }
        handleBack();
    }

    // winit creates its event loop once per process, so a finished activity cannot be relaunched
    // in a surviving process. Unhandled back therefore backgrounds the task, matching the
    // Android 12+ default for root launcher activities, instead of finishing it.
    private void handleBack() {
        if (!nativeOnBackRequested()) {
            moveTaskToBack(true);
        }
    }

    private static native boolean nativeOnBackRequested();
    private static native void nativeOnSystemInsetsChanged(int left, int top, int right, int bottom);
    private static native void nativeOnKeyboardInsetChanged(int bottom);
    private static native void nativeOnDensityChanged(int densityDpi);
    private static native void nativeOnFilePicked(
            String cachedPath,
            String displayName,
            String libraryUri,
            String error,
            boolean temporary);
    private static native void nativeOnFilePickedFd(
            int fd, String displayName, String libraryUri, String error);
    private static native void nativeOnImportProgress(int completedCount, int totalCount);
    private static native void nativeOnImportBatchFinished(
            int importedCount, int failedCount, String errors);
    private static native void nativeOnExternalFilePickedFd(
            int fd, String displayName, String libraryUri, String error);
    private static native void nativeOnExternalImportBatchFinished(
            int importedCount, int failedCount, String errors);
    private static native void nativeOnFolderLinked(String key, String error);
    private static native void nativeOnLibraryChanged();
    private static native void nativeOnRedrawNeeded();
    private static native void nativeOnInFrontChanged(boolean inFront);
    private static native void nativeOnVisibleChanged(boolean visible);
    private static native void nativeOnTaskCancelRequested();
    private static native void nativeOnCameraProfileFolderImportStarted(String displayName);
    private static native void nativeOnCameraProfileFolderPicked(
            String cachedPath, String displayName, int profileCount, String error);
    private static native void nativeOnLutFilesPicked(
            String stagingDirectory, int leftOut, String error);
    private static native void nativeOnLutFolderPicked(
            String treeUri, String label, String error);
    private static native void nativeOnPresetFilesPicked(
            String stagingDirectory, int leftOut, String error);
    private static native void nativeOnWatermarkImagePicked(
            String stagingDirectory, int leftOut, String error);
    private static native void nativeOnEffectGraphicPicked(
            String stagingDirectory, int leftOut, String error);
    private static native void nativeOnEditPackagePicked(
            String stagingDirectory, int leftOut, String error);
    private static native void nativeOnDocumentSaved(String location, String error);
    private static native void nativeOnExportPublished(
            String location, String uri, String error, String fallbackReason);
    private static native void nativeOnExportFolderPicked(
            String treeUri, String label, String error);

    public void openRawDocument() {
        runOnUiThread(() -> startActivityForResult(
                storageManager.createRawDocumentPickerIntent(), OPEN_RAW_DOCUMENT));
    }

    public void openLinkFolderPicker() {
        runOnUiThread(() -> startActivityForResult(
                storageManager.createLinkFolderPickerIntent(), LINK_FOLDER));
    }

    public void openExportFolderPicker() {
        runOnUiThread(() -> startActivityForResult(
                exportPublisher.createFolderPickerIntent(), OPEN_EXPORT_FOLDER));
    }

    public void openCameraProfileFolder() {
        runOnUiThread(() -> startActivityForResult(
                profileImporter.createFolderPickerIntent(), OPEN_CAMERA_PROFILE_FOLDER));
    }

    public void openLutFolderPicker() {
        runOnUiThread(() -> startActivityForResult(
                lutFolder.createFolderPickerIntent(), OPEN_LUT_FOLDER));
    }

    public void openLutFiles() {
        runOnUiThread(() -> startActivityForResult(
                lutImporter.createFilePickerIntent(), OPEN_LUT_FILES));
    }

    public void openPresetFiles() {
        runOnUiThread(() -> startActivityForResult(
                presetImporter.createFilePickerIntent(), OPEN_PRESET_FILES));
    }

    public void openWatermarkImage() {
        runOnUiThread(() -> startActivityForResult(
                watermarkImporter.createFilePickerIntent(), OPEN_WATERMARK_IMAGE));
    }

    public void openEffectImage() {
        runOnUiThread(() -> startActivityForResult(
                effectImageImporter.createFilePickerIntent(), OPEN_EFFECT_IMAGE));
    }

    public void openFontFile() {
        runOnUiThread(() -> startActivityForResult(
                fontImporter.createFilePickerIntent(), OPEN_FONT_FILE));
    }

    public void openEditPackage() {
        runOnUiThread(() -> startActivityForResult(
                editPackageImporter.createFilePickerIntent(), OPEN_EDIT_PACKAGE));
    }

    /** Saves the cached file at `cachedPath` where the person chooses. */
    public void saveDocument(String cachedPath, String displayName, String mimeType) {
        runOnUiThread(() -> startActivityForResult(
                documentSaver.createSaveIntent(cachedPath, displayName, mimeType),
                SAVE_DOCUMENT));
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == OPEN_CAMERA_PROFILE_FOLDER) {
            profileImporter.handleFolderPickerResult(resultCode, data);
        } else if (requestCode == OPEN_LUT_FILES) {
            lutImporter.handleFilePickerResult(resultCode, data);
        } else if (requestCode == OPEN_LUT_FOLDER) {
            lutFolder.handleFolderPickerResult(resultCode, data);
        } else if (requestCode == OPEN_PRESET_FILES) {
            presetImporter.handleFilePickerResult(resultCode, data);
        } else if (requestCode == OPEN_WATERMARK_IMAGE) {
            watermarkImporter.handleFilePickerResult(resultCode, data);
        } else if (requestCode == OPEN_EFFECT_IMAGE) {
            effectImageImporter.handleFilePickerResult(resultCode, data);
        } else if (requestCode == OPEN_FONT_FILE) {
            fontImporter.handleFilePickerResult(resultCode, data);
        } else if (requestCode == OPEN_RAW_DOCUMENT) {
            storageManager.handleRawDocumentResult(resultCode, data);
        } else if (requestCode == LINK_FOLDER) {
            storageManager.handleLinkFolderResult(resultCode, data);
        } else if (requestCode == OPEN_EXPORT_FOLDER) {
            exportPublisher.handleFolderPickerResult(resultCode, data);
        } else if (requestCode == OPEN_EDIT_PACKAGE) {
            editPackageImporter.handleFilePickerResult(resultCode, data);
        } else if (requestCode == SAVE_DOCUMENT) {
            documentSaver.handleSaveResult(resultCode, data);
        }
    }

    // Reports the long task that runs, for its notification and the service that keeps it
    // running while the app is not visible. See TaskService.Progress.
    public void showTask(
            String title,
            String text,
            int percent,
            String cancelLabel,
            String interruptedTitle,
            String interruptedText,
            String timeLimitText,
            boolean dataSync) {
        taskNotificationController.show(new TaskService.Progress(
                title,
                text,
                percent,
                cancelLabel,
                interruptedTitle,
                interruptedText,
                timeLimitText,
                dataSync));
    }

    // Ends the task's notification; a non-empty title announces how it went. See
    // TaskService.finish.
    public void finishTask(String title, String text, String toast) {
        taskNotificationController.finish(title, text, toast);
    }

    public boolean notificationPermissionUnasked() {
        return taskNotificationController.permissionUnasked();
    }

    // See TaskNotificationController.answerExplanation.
    public void answerNotificationExplanation(boolean ask) {
        taskNotificationController.answerExplanation(ask);
    }

    // Asks Rust to stop the running task, as its progress dialog's Cancel does.
    static void cancelTask() {
        nativeOnTaskCancelRequested();
    }

    public void copyTextToClipboard(String label, String text) {
        final String safeLabel = label == null || label.isEmpty()
                ? "CalibRaw diagnostics"
                : label;
        final String safeText = text == null ? "" : text;
        runOnUiThread(() -> {
            ClipboardManager clipboard =
                    (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (clipboard == null) {
                Toast.makeText(this, "Clipboard is unavailable", Toast.LENGTH_SHORT).show();
                return;
            }
            clipboard.setPrimaryClip(ClipData.newPlainText(safeLabel, safeText));
            Toast.makeText(this, "Diagnostic log copied", Toast.LENGTH_SHORT).show();
        });
    }

    // Text fields copy and paste through these: egui keeps a clipboard of its own inside the app
    // on Android. Reading needs the app in the foreground, which it is while a text field has
    // the keyboard.
    public String clipboardText() {
        ClipboardManager clipboard = getSystemService(ClipboardManager.class);
        if (clipboard == null || !clipboard.hasPrimaryClip()) {
            return null;
        }
        ClipData clip = clipboard.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) {
            return null;
        }
        CharSequence text = clip.getItemAt(0).coerceToText(this);
        return text == null ? null : text.toString();
    }

    public void setClipboardText(String text) {
        final String safeText = text == null ? "" : text;
        runOnUiThread(() -> {
            ClipboardManager clipboard = getSystemService(ClipboardManager.class);
            if (clipboard != null) {
                clipboard.setPrimaryClip(ClipData.newPlainText("CalibRaw", safeText));
            }
        });
    }

    public String deviceDiagnostics() {
        return "manufacturer=" + Build.MANUFACTURER
                + "\nbrand=" + Build.BRAND
                + "\nmodel=" + Build.MODEL
                + "\ndevice=" + Build.DEVICE
                + "\nproduct=" + Build.PRODUCT
                + "\nandroid_release=" + Build.VERSION.RELEASE
                + "\nsdk=" + Build.VERSION.SDK_INT
                + "\nsupported_abis=" + String.join(",", Build.SUPPORTED_ABIS);
    }

    /**
     * How Android reported the end of this app's last main process, as
     * key=value lines with timestamp_ms and reason first and description,
     * which may hold spaces, last; "" before Android 11 or without a record.
     * The main process is the one running this Activity; the GPU restart
     * process is not counted.
     */
    public String previousProcessExit() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return "";
        }
        try {
            ApplicationExitInfo last = lastMainProcessExit(this);
            if (last == null) {
                return "";
            }
            String description = last.getDescription();
            return "timestamp_ms=" + last.getTimestamp()
                    + "\nreason=" + exitReasonName(last.getReason())
                    + "\nstatus=" + last.getStatus()
                    + "\nimportance=" + last.getImportance()
                    + "\npss_kib=" + last.getPss()
                    + "\nrss_kib=" + last.getRss()
                    + "\nlow_memory_kill_reports="
                    + ActivityManager.isLowMemoryKillReportSupported()
                    + (description == null || description.isEmpty()
                            ? ""
                            : "\ndescription=" + description.replace('\n', ' '));
        } catch (RuntimeException error) {
            Log.w(LOG_TAG, "Could not read the previous process exit", error);
            return "";
        }
    }

    // The record of this app's last main process, null without one.
    @TargetApi(Build.VERSION_CODES.R)
    static ApplicationExitInfo lastMainProcessExit(Context context) {
        ActivityManager manager = context.getSystemService(ActivityManager.class);
        if (manager == null) {
            return null;
        }
        String process = context.getApplicationInfo().processName;
        ApplicationExitInfo last = null;
        List<ApplicationExitInfo> exits =
                manager.getHistoricalProcessExitReasons(context.getPackageName(), 0, 0);
        for (ApplicationExitInfo exit : exits) {
            if (process.equals(exit.getProcessName())
                    && (last == null || exit.getTimestamp() > last.getTimestamp())) {
                last = exit;
            }
        }
        return last;
    }

    private static String exitReasonName(int reason) {
        switch (reason) {
            case ApplicationExitInfo.REASON_EXIT_SELF:
                return "EXIT_SELF";
            case ApplicationExitInfo.REASON_SIGNALED:
                return "SIGNALED";
            case ApplicationExitInfo.REASON_LOW_MEMORY:
                return "LOW_MEMORY";
            case ApplicationExitInfo.REASON_CRASH:
                return "CRASH";
            case ApplicationExitInfo.REASON_CRASH_NATIVE:
                return "CRASH_NATIVE";
            case ApplicationExitInfo.REASON_ANR:
                return "ANR";
            case ApplicationExitInfo.REASON_INITIALIZATION_FAILURE:
                return "INITIALIZATION_FAILURE";
            case ApplicationExitInfo.REASON_PERMISSION_CHANGE:
                return "PERMISSION_CHANGE";
            case ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE:
                return "EXCESSIVE_RESOURCE_USAGE";
            case ApplicationExitInfo.REASON_USER_REQUESTED:
                return "USER_REQUESTED";
            case ApplicationExitInfo.REASON_USER_STOPPED:
                return "USER_STOPPED";
            case ApplicationExitInfo.REASON_DEPENDENCY_DIED:
                return "DEPENDENCY_DIED";
            case ApplicationExitInfo.REASON_OTHER:
                return "OTHER";
            case ApplicationExitInfo.REASON_FREEZER:
                return "FREEZER";
            case ApplicationExitInfo.REASON_PACKAGE_STATE_CHANGE:
                return "PACKAGE_STATE_CHANGE";
            case ApplicationExitInfo.REASON_PACKAGE_UPDATED:
                return "PACKAGE_UPDATED";
            case ApplicationExitInfo.REASON_UNKNOWN:
                return "UNKNOWN";
            default:
                return "REASON_" + reason;
        }
    }

    /** Milliseconds a touch is held to become a long press: the Touch & hold delay. */
    public int longPressTimeout() {
        return ViewConfiguration.getLongPressTimeout();
    }

    public boolean gpuStageTimingRequested() {
        Intent intent = getIntent();
        return intent != null && intent.getBooleanExtra(EXTRA_GPU_STAGE_TIMING, false);
    }

    public boolean restartedAfterGpuLoss() {
        return restartedAfterGpuLoss;
    }

    /**
     * Rust has saved the edits and diagnostics. Transfer the notice to a
     * separate process and end this one without GPU teardown. Waiting here
     * for a dialog deadlocks onPauseNative, which waits for Rust's event loop.
     */
    public void recoverAfterGpuLoss(String title, String message, boolean restartAllowed) {
        Intent recovery = new Intent(this, GpuLossRestartActivity.class)
                .putExtra(GpuLossRestartActivity.EXTRA_ENDING_PID, Process.myPid())
                .putExtra(GpuLossRestartActivity.EXTRA_TITLE, title)
                .putExtra(GpuLossRestartActivity.EXTRA_MESSAGE, message)
                .putExtra(GpuLossRestartActivity.EXTRA_RESTART_ALLOWED, restartAllowed)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        try {
            startActivity(recovery);
        } finally {
            // Even a failed handoff must not return to a lost renderer.
            Process.killProcess(Process.myPid());
        }
    }

    public String performanceSettingsPath() {
        return new File(getFilesDir(), "calibraw-performance.json").getAbsolutePath();
    }

    public String gpuPipelineCacheDir() {
        return new File(getCacheDir(), "gpu-pipeline-cache").getAbsolutePath();
    }

    public String lensfunDatabaseDir() throws IOException {
        File destination = new File(getFilesDir(), "lensfun");
        copyAssetTree("lensfun", destination);
        return destination.getAbsolutePath();
    }

    private void copyAssetTree(String assetPath, File destination) throws IOException {
        String[] children = getAssets().list(assetPath);
        if (children != null && children.length > 0) {
            if (!destination.isDirectory() && !destination.mkdirs()) {
                throw new IOException("Could not create Lensfun directory " + destination);
            }
            for (String child : children) {
                copyAssetTree(assetPath + "/" + child, new File(destination, child));
            }
            return;
        }

        File parent = destination.getParentFile();
        if (parent == null || (!parent.isDirectory() && !parent.mkdirs())) {
            throw new IOException("Could not create Lensfun directory for " + destination);
        }
        try (InputStream input = getAssets().open(assetPath);
                FileOutputStream output = new FileOutputStream(destination, false)) {
            BoundedStreams.copy(input, output, Long.MAX_VALUE, "Lensfun asset is too large");
            output.getFD().sync();
        }
    }

    @Override
    public void onRequestPermissionsResult(
            int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        taskNotificationController.onRequestPermissionsResult(requestCode, grantResults);
        exportPublisher.onRequestPermissionsResult(requestCode, permissions, grantResults);
    }

    @Override
    protected void onDestroy() {
        startupMaintenanceExecutor.shutdownNow();
        if (hardwareKeyboard != null) {
            hardwareKeyboard.stopListening();
        }
        // NativeActivity.onDestroy runs CalibRawApp.on_exit, which ends TaskService.
        super.onDestroy();
    }
}
