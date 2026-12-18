//! Game controllers drive the UI as the keyboard does. The platform reports
//! their buttons and sticks ([`GamepadInput`]); this mapping, the same on
//! every platform, turns them into the keys that move the focus and act on
//! it, and into the commands no key stands for:
//!
//! - the D-pad, the hat and the left stick: the arrows, repeated while held;
//! - South (A, Cross): Enter; East (B, Circle): Escape;
//! - West (X, Square): Backspace, which resets a focused slider and deletes
//!   what a focused row or the Library's photos stand for, as Delete does;
//! - North (Y, Triangle): Space, which selects the Library's photo;
//! - Start and Select: Shift+F10, the focused control's menu;
//! - the bumpers: Shift+Tab and Tab, to the previous and next group of
//!   controls;
//! - the triggers: the previous and next photo in Develop
//!   ([`GamepadCommand`]), wherever the focus is. A trigger cannot be an
//!   arrow key, which a focused slider would take.
//!
//! The face buttons and Select follow the keys Android falls back to for an
//! unhandled controller button (AOSP frameworks/base,
//! data/keyboards/Generic.kcm: `BUTTON_A` → `DPAD_CENTER`, `BUTTON_B` →
//! `BACK`, `BUTTON_X` → `DEL`, `BUTTON_Y` → `SPACE`, `BUTTON_SELECT` →
//! `MENU`); Start opens the menu as the Menu button does in Windows apps
//! (Microsoft, "Gamepad and remote control interactions", accelerator
//! support). Android gives the bumpers and triggers nothing; Windows pages a
//! view with them, which the groups and photos stand in for here. The
//! timings are CalibRaw's own.

use crate::platform::{GamepadButton, GamepadInput, GamepadStick};
use eframe::egui;

/// How far a stick must lean, of its full travel, to press an arrow.
const STICK_THRESHOLD: f32 = 0.5;
/// How long an arrow is held before it repeats, and then between repeats,
/// in seconds: about a desktop's key repeat.
const REPEAT_DELAY: f64 = 0.4;
const REPEAT_INTERVAL: f64 = 0.08;

/// What a controller asks of the app that no key stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GamepadCommand {
    PreviousPhoto,
    NextPhoto,
}

/// The arrow held by a direction, and when it next repeats.
#[derive(Clone, Copy, Debug)]
struct HeldArrow {
    key: egui::Key,
    next_repeat: f64,
}

/// The controllers' state between frames.
#[derive(Debug, Default)]
pub(crate) struct GamepadKeys {
    /// The D-pad buttons held: up, down, left, right.
    dpad: [bool; 4],
    stick: [f32; 2],
    hat: [f32; 2],
    held: Option<HeldArrow>,
    commands: Vec<GamepadCommand>,
}

impl GamepadKeys {
    /// Adds the key events of `inputs` to `events`, and the arrow repeats due
    /// by `time`, in seconds. Returns how long until the next repeat, for a
    /// repaint then.
    pub(crate) fn feed(
        &mut self,
        inputs: &[GamepadInput],
        time: f64,
        events: &mut Vec<egui::Event>,
    ) -> Option<f64> {
        for input in inputs {
            match *input {
                GamepadInput::Button { button, pressed } => self.button(button, pressed, events),
                GamepadInput::Stick { stick, position } => match stick {
                    GamepadStick::Left => self.stick = position,
                    GamepadStick::Hat => self.hat = position,
                },
            }
        }
        self.update_arrow(time, events);
        self.held.map(|held| (held.next_repeat - time).max(0.0))
    }

    /// The commands since the last call.
    pub(crate) fn take_commands(&mut self) -> Vec<GamepadCommand> {
        std::mem::take(&mut self.commands)
    }

    fn button(&mut self, button: GamepadButton, pressed: bool, events: &mut Vec<egui::Event>) {
        use egui::{Key, Modifiers};
        let mapped = match button {
            GamepadButton::DPadUp => {
                self.dpad[0] = pressed;
                None
            }
            GamepadButton::DPadDown => {
                self.dpad[1] = pressed;
                None
            }
            GamepadButton::DPadLeft => {
                self.dpad[2] = pressed;
                None
            }
            GamepadButton::DPadRight => {
                self.dpad[3] = pressed;
                None
            }
            GamepadButton::South => Some((Key::Enter, Modifiers::NONE)),
            GamepadButton::East => Some((Key::Escape, Modifiers::NONE)),
            GamepadButton::West => Some((Key::Backspace, Modifiers::NONE)),
            GamepadButton::North => Some((Key::Space, Modifiers::NONE)),
            GamepadButton::LeftBumper => Some((Key::Tab, Modifiers::SHIFT)),
            GamepadButton::RightBumper => Some((Key::Tab, Modifiers::NONE)),
            GamepadButton::Start | GamepadButton::Select => Some((Key::F10, Modifiers::SHIFT)),
            GamepadButton::LeftTrigger => {
                if pressed {
                    self.commands.push(GamepadCommand::PreviousPhoto);
                }
                None
            }
            GamepadButton::RightTrigger => {
                if pressed {
                    self.commands.push(GamepadCommand::NextPhoto);
                }
                None
            }
        };
        if let Some((key, modifiers)) = mapped {
            events.push(key_event(key, modifiers, pressed, false));
        }
    }

    /// The arrow the directional controls point to: the D-pad first, then
    /// the hat, then the stick, along its axis that leans the most.
    fn direction(&self) -> Option<egui::Key> {
        use egui::Key;
        let [up, down, left, right] = self.dpad;
        let dpad = match (up, down, left, right) {
            (true, false, ..) => Some(Key::ArrowUp),
            (false, true, ..) => Some(Key::ArrowDown),
            (.., true, false) => Some(Key::ArrowLeft),
            (.., false, true) => Some(Key::ArrowRight),
            _ => None,
        };
        let leaning = |[x, y]: [f32; 2]| {
            if x.abs().max(y.abs()) < STICK_THRESHOLD {
                None
            } else if y.abs() > x.abs() {
                Some(if y > 0.0 {
                    Key::ArrowUp
                } else {
                    Key::ArrowDown
                })
            } else {
                Some(if x > 0.0 {
                    Key::ArrowRight
                } else {
                    Key::ArrowLeft
                })
            }
        };
        dpad.or_else(|| leaning(self.hat))
            .or_else(|| leaning(self.stick))
    }

    /// Presses, repeats or releases the arrow of [`Self::direction`].
    fn update_arrow(&mut self, time: f64, events: &mut Vec<egui::Event>) {
        let direction = self.direction();
        match (self.held, direction) {
            (Some(held), Some(key)) if held.key == key => {
                if time >= held.next_repeat {
                    events.push(key_event(key, egui::Modifiers::NONE, true, true));
                    self.held = Some(HeldArrow {
                        key,
                        next_repeat: time + REPEAT_INTERVAL,
                    });
                }
            }
            (held, direction) => {
                if let Some(held) = held {
                    events.push(key_event(held.key, egui::Modifiers::NONE, false, false));
                }
                self.held = direction.map(|key| {
                    events.push(key_event(key, egui::Modifiers::NONE, true, false));
                    HeldArrow {
                        key,
                        next_repeat: time + REPEAT_DELAY,
                    }
                });
            }
        }
    }
}

fn key_event(
    key: egui::Key,
    modifiers: egui::Modifiers,
    pressed: bool,
    repeat: bool,
) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers,
    }
}
