# CalibRaw's winit patch

Source: the published `winit` 0.30.13 crate, with its Apache-2.0 license retained.
All upstream source is unchanged except the patches below.

## Android: Destroy and recreation

- `src/platform_impl/android/mod.rs`: exit on `MainEvent::Destroy`, and release
  the process-wide event-loop creation guard when the Android loop drops.
- `src/event_loop.rs`: allow the guard-reset helper on Android as well as Web.

These are the Destroy/recreation fixes proposed in upstream
[PR 4739](https://github.com/rust-windowing/winit/pull/4739) and
[PR 4752](https://github.com/rust-windowing/winit/pull/4752), backported to the
pinned release without their unrelated changes. Remove this patch when a
compatible upstream release includes both fixes.

CalibRaw's Android entry point sets `NativeOptions::run_and_return = false`:
eframe's default caches the loop in thread-local storage, which otherwise drops
only after android-activity has notified Java that the native thread stopped.
That lets the next Activity race the old loop's guard reset. The owned loop
instead drops before `android_main` returns and before that notification.

## Android: keyboard modifiers, keypad and joystick motion

- `src/platform_impl/android/mod.rs`: `sync_modifiers` sends
  `WindowEvent::ModifiersChanged` before a key or motion event whose meta state
  (`AKeyEvent_getMetaState`, `AMotionEvent_getMetaState`) holds other
  modifiers than the last one reported, and `LostFocus` forgets them.
  Upstream 0.30 never sends the event on Android, and egui-winit reads Shift,
  Ctrl, Alt and Meta only from it, so every hardware-keyboard shortcut arrived
  without its modifiers (Ctrl+F as F, Ctrl+1 as 1).
- The same file drops motion events from joystick-class sources (a gamepad's
  sticks and hat). Upstream turns every motion event into touches, so a stick
  moved the pointer to the window's top-left corner.

- `src/platform_impl/android/keycodes.rs`: with Num Lock off, the keypad's
  digits and dot become the keys AOSP's `data/keyboards/Generic.kcm` names as
  their fallbacks (NUMPAD_8 → DPAD_UP, NUMPAD_1 → MOVE_END, NUMPAD_DOT →
  FORWARD_DEL), as they do on desktops. The key map types nothing on them
  then, and Android applies fallbacks only to keys an app leaves unhandled,
  which this backend never does; upstream named them by their digit instead.

No upstream release or pull request with these fixes was found when the patch
was written; remove it when one ships.

## Android: game controller input

- `src/platform/android.rs`: `set_gamepad_handler`, a public function, with the
  `GamepadInput` and `GamepadButton` types it receives.
- `src/platform_impl/android/mod.rs`: with a handler set, joystick-class motion
  events pass the left stick (`AXIS_X`, `AXIS_Y`) and the hat (`AXIS_HAT_X`,
  `AXIS_HAT_Y`) to it, y turned to point up, and the `KEYCODE_BUTTON_*` keys
  pass to it as buttons, their repeats dropped. Handling them keeps Android
  from turning an unhandled B into Back. The D-pad's keys stay arrows.

Upstream 0.30 names gamepad buttons `Key::Unidentified`, which egui drops, and
has no event for joystick axes. Nothing changes unless a handler is set.

## Android: display density

- `src/platform/android.rs`: `set_density_source`, a public function.
- `src/platform_impl/android/mod.rs`: with a source set, the scale factor comes
  from it, not from the native configuration.

android-activity 0.6 reads the density from the `AssetManager` NativeActivity
got when it was created. An activity that handles a new display size itself
(`android:configChanges` with `density`) gets new resources, and the old
`AssetManager` keeps the old density, so the interface kept its scale until the
app was started again. CalibRaw passes on `Configuration.densityDpi` from Java.
Nothing changes unless a source is set.

## Android: mouse hover and wheel

- `src/platform_impl/android/mod.rs`: `ACTION_HOVER_ENTER` and
  `ACTION_HOVER_MOVE` send `WindowEvent::CursorMoved`, `ACTION_HOVER_EXIT`
  sends `CursorLeft`, and `ACTION_SCROLL` sends `CursorMoved` to the pointer
  and then `MouseWheel` with a `LineDelta` of (−`AXIS_HSCROLL`,
  `AXIS_VSCROLL`). Android's vertical axis is positive when the content
  should move down and its horizontal one when it should move left
  (`android.view.MotionEvent` reference); `LineDelta` is positive toward
  right and down.

Upstream 0.30 drops every motion action but the touch ones, so a mouse wheel
did nothing and a hovering mouse had no position (issue #239). Upstream's
`master` (`winit-android`) still skips mouse input; remove this part when a
release handles it.

## macOS: forward `application:openURLs:`

- `src/platform/macos.rs`: `set_open_files_handler`, a public function.
- `src/platform_impl/macos/app_state.rs`: the application delegate implements
  `application:openURLs:` and passes the local file URLs to that handler.
- `Cargo.toml` (and `Cargo.toml.orig`): the `NSURL` feature of
  `objc2-foundation`.

macOS sends the documents a person opens with an app (Finder's Open With, a
drop on the Dock icon, `open -a`) to the application delegate as
`application:openURLs:`, on a cold start while `[NSApp run]` launches, before
any window exists. winit 0.30 sets its own delegate in `EventLoop::new`, and
eframe offers no hook between that and the run, so CalibRaw cannot add the
method itself. Nothing changes unless a handler is set. Upstream winit has no
equivalent in 0.30; remove this part when a release forwards opened files.
