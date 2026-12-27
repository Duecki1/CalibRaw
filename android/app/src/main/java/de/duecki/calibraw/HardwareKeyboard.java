package de.duecki.calibraw;

import android.content.Context;
import android.content.res.Configuration;
import android.hardware.input.InputManager;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;

/**
 * Tells the native side whether a hardware keyboard is attached and what its layout types on
 * the keys whose character differs between layouts, so shortcut labels name the keys the user
 * sees. It reports again when the configuration changes (the manifest's configChanges lists
 * keyboard, keyboardHidden and, for a keyboard with a D-pad, navigation, so attaching one does not
 * recreate the activity) and when an input device is added, removed or changed, which includes a
 * new layout for a keyboard.
 */
final class HardwareKeyboard implements InputManager.InputDeviceListener {
    /**
     * Marks a dead key in a reported character: it types nothing itself and accents the next
     * letter. The other bits are the character's code point.
     */
    private static final int DEAD_KEY = 1 << 31;

    /**
     * The keys whose character is reported, in the order of {@code KeyPosition::ALL} in
     * calibraw-ui's {@code platform/keyboard_layout.rs}. The ISO key left of Z has no Android
     * key code and is reported as typing nothing.
     */
    private static final int[] KEY_CODES = {
        KeyEvent.KEYCODE_GRAVE,
        KeyEvent.KEYCODE_1,
        KeyEvent.KEYCODE_2,
        KeyEvent.KEYCODE_3,
        KeyEvent.KEYCODE_4,
        KeyEvent.KEYCODE_5,
        KeyEvent.KEYCODE_6,
        KeyEvent.KEYCODE_7,
        KeyEvent.KEYCODE_8,
        KeyEvent.KEYCODE_9,
        KeyEvent.KEYCODE_0,
        KeyEvent.KEYCODE_MINUS,
        KeyEvent.KEYCODE_EQUALS,
        KeyEvent.KEYCODE_LEFT_BRACKET,
        KeyEvent.KEYCODE_RIGHT_BRACKET,
        KeyEvent.KEYCODE_BACKSLASH,
        KeyEvent.KEYCODE_SEMICOLON,
        KeyEvent.KEYCODE_APOSTROPHE,
        KeyEvent.KEYCODE_COMMA,
        KeyEvent.KEYCODE_PERIOD,
        KeyEvent.KEYCODE_SLASH,
        KeyEvent.KEYCODE_UNKNOWN,
    };

    private final Context context;
    private final InputManager inputManager;

    HardwareKeyboard(Context context) {
        this.context = context;
        inputManager = context.getSystemService(InputManager.class);
        if (inputManager != null) {
            inputManager.registerInputDeviceListener(this, null);
        }
    }

    /** Stops listening for input devices; the activity is going away. */
    void stopListening() {
        if (inputManager != null) {
            inputManager.unregisterInputDeviceListener(this);
        }
    }

    /** Reports the keyboard as {@code config} describes it. */
    void report(Configuration config) {
        boolean attached = config.keyboard != Configuration.KEYBOARD_NOKEYS
                && config.hardKeyboardHidden != Configuration.HARDKEYBOARDHIDDEN_YES;
        nativeOnChanged(attached, attached ? layout() : null);
    }

    @Override
    public void onInputDeviceAdded(int deviceId) {
        report(context.getResources().getConfiguration());
    }

    @Override
    public void onInputDeviceRemoved(int deviceId) {
        report(context.getResources().getConfiguration());
    }

    @Override
    public void onInputDeviceChanged(int deviceId) {
        report(context.getResources().getConfiguration());
    }

    /**
     * What the first physical alphabetic keyboard types without modifiers on {@link #KEY_CODES},
     * 0 where a key types nothing; {@code null} without such a keyboard.
     */
    private static int[] layout() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null
                    || device.isVirtual()
                    || device.getKeyboardType() != InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                continue;
            }
            KeyCharacterMap keys = device.getKeyCharacterMap();
            int[] chars = new int[KEY_CODES.length];
            for (int i = 0; i < KEY_CODES.length; i++) {
                int typed = keys.get(KEY_CODES[i], 0);
                int codePoint = typed & KeyCharacterMap.COMBINING_ACCENT_MASK;
                boolean dead = (typed & KeyCharacterMap.COMBINING_ACCENT) != 0;
                chars[i] = codePoint == 0 ? 0 : codePoint | (dead ? DEAD_KEY : 0);
            }
            return chars;
        }
        return null;
    }

    private static native void nativeOnChanged(boolean attached, int[] layout);
}
