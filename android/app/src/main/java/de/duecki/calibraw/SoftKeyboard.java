package de.duecki.calibraw;

import android.app.Activity;
import android.content.Context;
import android.os.SystemClock;
import android.text.InputType;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

/**
 * The soft keyboard, shown for the text field the native UI edits. Nothing else shows or hides it.
 *
 * <p>One view takes the input focus for every field and keeps it: InputMethodManager ignores
 * showSoftInput for a view that is not the one it serves, and goes on serving a view that lost the
 * focus until another gains it (AOSP InputMethodManager, onViewFocusChangedInternal). UI thread
 * only.
 */
final class SoftKeyboard {
    // The values of calibraw-ffi's SoftKeyboard.
    static final int HIDDEN = 0;
    static final int TEXT = 1;
    static final int NUMBER = 2;

    private final InputView view;
    private final InputMethodManager inputMethods;
    private int layout = HIDDEN;

    SoftKeyboard(Activity activity) {
        view = new InputView(activity);
        inputMethods = activity.getSystemService(InputMethodManager.class);
        activity.addContentView(view, new ViewGroup.LayoutParams(1, 1));
    }

    /**
     * Shows the keyboard with {@code newLayout}, or hides it. Showing the layout already on screen
     * changes nothing, and brings back a keyboard the user closed.
     */
    void show(int newLayout) {
        boolean changed = newLayout != layout;
        layout = newLayout;
        // The flags are 0 because a hide with HIDE_IMPLICIT_ONLY does not close a keyboard that was
        // shown without SHOW_IMPLICIT (AOSP ImeVisibilityStateComputer.canHideIme, up to API 35).
        if (newLayout == HIDDEN) {
            inputMethods.hideSoftInputFromWindow(view.getWindowToken(), 0);
            return;
        }
        view.requestFocus();
        if (changed) {
            inputMethods.restartInput(view);
        }
        inputMethods.showSoftInput(view, 0);
    }

    /**
     * Tells the keyboard which layout to show and passes on what it types. Never drawn:
     * NativeActivity owns the window surface.
     */
    private final class InputView extends View {
        InputView(Context context) {
            super(context);
            setFocusable(true);
            setFocusableInTouchMode(true);
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        // Android opens the keyboard by itself for a focused text editor when its window opens.
        @Override
        public boolean onCheckIsTextEditor() {
            return layout != HIDDEN;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
                    | EditorInfo.IME_FLAG_NO_FULLSCREEN;
            if (layout == NUMBER) {
                outAttrs.inputType = InputType.TYPE_CLASS_NUMBER
                        | InputType.TYPE_NUMBER_FLAG_DECIMAL
                        | InputType.TYPE_NUMBER_FLAG_SIGNED;
                outAttrs.imeOptions |= EditorInfo.IME_ACTION_DONE;
            } else {
                // Text arrives as key events, so the keyboard must not compose words.
                outAttrs.inputType = InputType.TYPE_NULL;
            }
            return new KeyEventConnection(this);
        }
    }

    /**
     * Turns committed text and deletions into key events, which reach the native input queue as a
     * hardware keyboard's do. The editor action (Done) becomes Enter through {@link
     * BaseInputConnection#performEditorAction}.
     */
    private static final class KeyEventConnection extends BaseInputConnection {
        private final KeyCharacterMap keys = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD);

        KeyEventConnection(View view) {
            super(view, false);
        }

        @Override
        public boolean commitText(CharSequence text, int newCursorPosition) {
            // Characters without a key, such as a Unicode minus, cannot reach the native side.
            KeyEvent[] events = keys.getEvents(text.toString().toCharArray());
            if (events != null) {
                for (KeyEvent event : events) {
                    sendKeyEvent(event);
                }
            }
            // Text composed before this commit is still held, and finishComposingText would type it
            // again (AOSP BaseInputConnection.sendCurrentText).
            getEditable().clear();
            return true;
        }

        @Override
        public boolean deleteSurroundingText(int beforeLength, int afterLength) {
            for (int i = 0; i < beforeLength; i++) {
                sendKey(KeyEvent.KEYCODE_DEL);
            }
            for (int i = 0; i < afterLength; i++) {
                sendKey(KeyEvent.KEYCODE_FORWARD_DEL);
            }
            return true;
        }

        private void sendKey(int keyCode) {
            long now = SystemClock.uptimeMillis();
            int flags = KeyEvent.FLAG_SOFT_KEYBOARD | KeyEvent.FLAG_KEEP_TOUCH_MODE;
            for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                sendKeyEvent(new KeyEvent(now, now, action, keyCode, 0, 0,
                        KeyCharacterMap.VIRTUAL_KEYBOARD, 0, flags));
            }
        }
    }
}
