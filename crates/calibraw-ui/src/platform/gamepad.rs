//! Game controller input as every platform reports it: the desktop through
//! gilrs, Android through CalibRaw's winit patch. `app::gamepad` turns it
//! into keys and commands.

/// A game controller's button, named by its place on the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GamepadButton {
    /// The lower face button (A on Xbox, Cross on PlayStation controllers).
    South,
    /// The right face button (B, Circle).
    East,
    /// The left face button (X, Square).
    West,
    /// The upper face button (Y, Triangle).
    North,
    LeftBumper,
    RightBumper,
    LeftTrigger,
    RightTrigger,
    Start,
    /// The button left of Start (Back, View, Select, Share).
    Select,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

/// Which of a controller's directional controls an axis pair belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GamepadStick {
    Left,
    /// A D-pad that reports axes rather than buttons.
    Hat,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum GamepadInput {
    Button {
        button: GamepadButton,
        pressed: bool,
    },
    /// Where a stick or hat now rests: `[x, y]` from -1 to 1, with x to the
    /// right and y up.
    Stick {
        stick: GamepadStick,
        position: [f32; 2],
    },
}
