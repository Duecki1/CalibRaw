//! Game controllers on desktops, read through gilrs on a thread of their own:
//! it waits for their events, queues them as [`GamepadInput`] and wakes the
//! UI. On Linux gilrs reads `/dev/input` (evdev), which a Flatpak opens with
//! `--device=input`.

use super::ui_wake;
use crate::platform::{GamepadButton, GamepadInput, GamepadStick};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

/// How long the thread waits for an event before checking `stop`.
const POLL_TIMEOUT: Duration = Duration::from_millis(100);

type PendingInput = Arc<Mutex<Vec<GamepadInput>>>;

/// The reader thread; dropping it stops the thread and waits for it.
pub(super) struct Gamepads {
    input: PendingInput,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Gamepads {
    pub(super) fn start() -> Option<Self> {
        let input = PendingInput::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_input, thread_stop) = (Arc::clone(&input), Arc::clone(&stop));
        let thread = std::thread::Builder::new()
            .name("calibraw-gamepads".to_owned())
            .spawn(move || listen(&thread_input, &thread_stop));
        match thread {
            Ok(thread) => Some(Self {
                input,
                stop,
                thread: Some(thread),
            }),
            Err(error) => {
                log::warn!("Game controllers unavailable: {error}");
                None
            }
        }
    }

    /// Moves the input received since the last call into `input`.
    pub(super) fn take(&self, input: &mut Vec<GamepadInput>) {
        input.append(&mut self.input.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

impl Drop for Gamepads {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn listen(input: &Mutex<Vec<GamepadInput>>, stop: &AtomicBool) {
    // gilrs holds platform handles that stay on the thread that opened them.
    let mut gilrs = match gilrs::Gilrs::new() {
        Ok(gilrs) => gilrs,
        Err(error) => {
            log::info!("Game controllers unavailable: {error}");
            return;
        }
    };
    let mut sticks = Sticks::default();
    while !stop.load(Ordering::Relaxed) {
        let Some(event) = gilrs.next_event_blocking(Some(POLL_TIMEOUT)) else {
            continue;
        };
        let mapped = sticks.map(event.event);
        if !mapped.is_empty() {
            input
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(mapped);
            ui_wake::wake();
        }
    }
}

/// The axes gilrs reports one at a time, kept to report both together.
#[derive(Default)]
struct Sticks {
    left: [f32; 2],
    hat: [f32; 2],
}

impl Sticks {
    /// The input of a gilrs event. gilrs reports stick y up, as
    /// [`GamepadInput`] does (its `axis_value` flips the platforms whose y
    /// points down).
    fn map(&mut self, event: gilrs::EventType) -> Vec<GamepadInput> {
        use gilrs::{Axis, EventType};
        let button = |button, pressed| {
            gamepad_button(button)
                .map(|button| GamepadInput::Button { button, pressed })
                .into_iter()
                .collect()
        };
        match event {
            EventType::ButtonPressed(pressed, _) => button(pressed, true),
            EventType::ButtonReleased(released, _) => button(released, false),
            EventType::AxisChanged(axis, value, _) => {
                let (stick, position, index) = match axis {
                    Axis::LeftStickX => (GamepadStick::Left, &mut self.left, 0),
                    Axis::LeftStickY => (GamepadStick::Left, &mut self.left, 1),
                    Axis::DPadX => (GamepadStick::Hat, &mut self.hat, 0),
                    Axis::DPadY => (GamepadStick::Hat, &mut self.hat, 1),
                    _ => return Vec::new(),
                };
                position[index] = value;
                vec![GamepadInput::Stick {
                    stick,
                    position: *position,
                }]
            }
            // A controller that leaves lets go of everything it held.
            EventType::Disconnected => {
                *self = Self::default();
                [GamepadStick::Left, GamepadStick::Hat]
                    .map(|stick| GamepadInput::Stick {
                        stick,
                        position: [0.0; 2],
                    })
                    .into_iter()
                    .chain(
                        [
                            GamepadButton::DPadUp,
                            GamepadButton::DPadDown,
                            GamepadButton::DPadLeft,
                            GamepadButton::DPadRight,
                        ]
                        .map(|button| GamepadInput::Button {
                            button,
                            pressed: false,
                        }),
                    )
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}

/// The button of gilrs's `button`. gilrs names the bumpers `LeftTrigger`
/// and `RightTrigger`, and the triggers behind them `LeftTrigger2` and
/// `RightTrigger2`.
fn gamepad_button(button: gilrs::Button) -> Option<GamepadButton> {
    use gilrs::Button;
    Some(match button {
        Button::South => GamepadButton::South,
        Button::East => GamepadButton::East,
        Button::West => GamepadButton::West,
        Button::North => GamepadButton::North,
        Button::LeftTrigger => GamepadButton::LeftBumper,
        Button::RightTrigger => GamepadButton::RightBumper,
        Button::LeftTrigger2 => GamepadButton::LeftTrigger,
        Button::RightTrigger2 => GamepadButton::RightTrigger,
        Button::Start => GamepadButton::Start,
        Button::Select => GamepadButton::Select,
        Button::DPadUp => GamepadButton::DPadUp,
        Button::DPadDown => GamepadButton::DPadDown,
        Button::DPadLeft => GamepadButton::DPadLeft,
        Button::DPadRight => GamepadButton::DPadRight,
        _ => return None,
    })
}
