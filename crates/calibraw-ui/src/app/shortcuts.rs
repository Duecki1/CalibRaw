//! The keyboard shortcuts the user can change, a preference saved with the app
//! settings. Each [`ShortcutAction`] has default bindings; the settings file
//! stores only the actions whose bindings differ from them, so an untouched
//! action follows a later version's defaults.
//!
//! Matching follows egui's `consume_key`: an extra Shift or Alt is ignored, so
//! the bindings with more modifiers are tried first ([`Shortcuts::take`]).
//! Rating and flag keys ([`ShortcutAction::is_review`]) are plain keys; holding
//! Shift with one also opens the next photo, and a key that is not a letter
//! also matches by position, so digits work on layouts that need Shift for
//! them.
//!
//! Brush keys ([`ShortcutGroup::Brush`]) work only while a brush is in use,
//! and then take the place of the rating keys, as in Lightroom. A key of
//! theirs that is not a letter also matches by position: egui reports
//! Shift+[ on a US layout as `{`, and both should still answer `Shift+[`.
//!
//! Bindings name keys as egui does, which for a punctuation key whose
//! character egui has no key for is the US key in its place: a German Ü
//! arrives, and is stored, as `[`. Labels name such a key by the character
//! the keyboard layout in use types there ([`set_keyboard_layout`]), so the
//! German user reads `Ü`.

use crate::i18n::tr;
use crate::platform::KeyboardLayout;
use crate::sidecar::{ColorLabel, PhotoFlag};
use crate::ui::library::ReviewChange;
use eframe::egui;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

/// The most bindings one action keeps.
pub(crate) const MAX_BINDINGS: usize = 3;

/// The keyboard layout labels name keys by; `None` where the system does not
/// say, and labels keep egui's names. Process-wide like the interface
/// language, as every label reads it.
static KEYBOARD_LAYOUT: Mutex<Option<KeyboardLayout>> = Mutex::new(None);

/// Sets the keyboard layout labels name keys by. Called once a frame.
pub(crate) fn set_keyboard_layout(layout: Option<KeyboardLayout>) {
    *KEYBOARD_LAYOUT
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = layout;
}

fn keyboard_layout() -> Option<KeyboardLayout> {
    *KEYBOARD_LAYOUT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Where the keyboard is, for the shortcuts that share keys with controls
/// (`ui::keyboard_focus::key_focus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyFocus {
    /// No control has the keyboard, or a key surface such as the library grid
    /// or the photo has it: every shortcut works.
    Photo,
    /// A control other than a text field has the keyboard. It keeps the keys
    /// that move and edit (arrows, Enter, Space, Delete), so the shortcuts
    /// bound to them without Ctrl, Cmd or Alt wait until it lets go; the
    /// others work.
    Control,
}

/// The settings group an action is listed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutGroup {
    General,
    Screens,
    Zoom,
    Brush,
    Library,
    Review,
}

impl ShortcutGroup {
    pub(crate) const ALL: [Self; 6] = [
        Self::General,
        Self::Screens,
        Self::Zoom,
        Self::Brush,
        Self::Library,
        Self::Review,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::General => tr("General"),
            Self::Screens => tr("Screens and tools"),
            Self::Zoom => tr("Zoom"),
            Self::Brush => tr("Brushes"),
            Self::Library => tr("Library"),
            Self::Review => tr("Rating, flags and labels"),
        }
    }
}

/// Where a shortcut works. Two actions whose scopes overlap cannot share a
/// binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// Every tab.
    Everywhere,
    Develop,
    Library,
    /// Library and Develop.
    Photos,
    /// Develop while a brush is in use, before the rating keys.
    Brush,
}

impl Scope {
    const fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::Everywhere, _) | (_, Self::Everywhere) => true,
            // A brush key takes the place of a rating key while a brush is
            // in use, so the two can share a key.
            (Self::Brush, Self::Photos) | (Self::Photos, Self::Brush) => false,
            (Self::Brush, Self::Library) | (Self::Library, Self::Brush) => false,
            (Self::Brush, Self::Brush | Self::Develop) | (Self::Develop, Self::Brush) => true,
            (Self::Photos, _) | (_, Self::Photos) => true,
            (Self::Develop, Self::Develop) | (Self::Library, Self::Library) => true,
            (Self::Develop, Self::Library) | (Self::Library, Self::Develop) => false,
        }
    }

    /// Whether the library grid's own keys work in this scope.
    const fn includes_library(self) -> bool {
        !matches!(self, Self::Develop | Self::Brush)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ShortcutAction {
    Undo,
    Redo,
    SaveEdits,
    PreviousPhoto,
    NextPhoto,
    ToggleClipping,
    FocusOverlay,
    NextPreviewBackground,
    Compare,
    CompareSideBySide,
    CompareSplit,
    CompareTopBottom,
    NextRetouchSource,
    NextCropOverlay,
    TurnCropOverlay,
    ShowHistory,
    ShowInfo,
    NewSnapshot,
    FullScreen,
    ShowLibrary,
    ShowDevelop,
    ShowSettings,
    EditTool,
    PresetsTool,
    CropTool,
    MasksTool,
    RetouchTool,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomNative,
    BrushSmaller,
    BrushLarger,
    BrushLessFeather,
    BrushMoreFeather,
    SearchFilenames,
    FocusCrops,
    QuickPreview,
    SelectAll,
    CopyAdjustments,
    ChooseAdjustmentsToCopy,
    PasteAdjustments,
    Export,
    Delete,
    ClearRating,
    Rate1,
    Rate2,
    Rate3,
    Rate4,
    Rate5,
    LowerRating,
    RaiseRating,
    Pick,
    Reject,
    Unflag,
    TogglePick,
    LabelRed,
    LabelYellow,
    LabelGreen,
    LabelBlue,
    LabelPurple,
    ClearLabel,
}

impl ShortcutAction {
    /// Every action, in the order the settings list them.
    pub(crate) const ALL: [Self; 62] = [
        Self::Undo,
        Self::Redo,
        Self::SaveEdits,
        Self::PreviousPhoto,
        Self::NextPhoto,
        Self::ToggleClipping,
        Self::FocusOverlay,
        Self::NextPreviewBackground,
        Self::Compare,
        Self::CompareSideBySide,
        Self::CompareSplit,
        Self::CompareTopBottom,
        Self::NextRetouchSource,
        Self::NextCropOverlay,
        Self::TurnCropOverlay,
        Self::ShowHistory,
        Self::ShowInfo,
        Self::NewSnapshot,
        Self::FullScreen,
        Self::ShowLibrary,
        Self::ShowDevelop,
        Self::ShowSettings,
        Self::EditTool,
        Self::PresetsTool,
        Self::CropTool,
        Self::MasksTool,
        Self::RetouchTool,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomFit,
        Self::ZoomNative,
        Self::BrushSmaller,
        Self::BrushLarger,
        Self::BrushLessFeather,
        Self::BrushMoreFeather,
        Self::SearchFilenames,
        Self::FocusCrops,
        Self::QuickPreview,
        Self::SelectAll,
        Self::CopyAdjustments,
        Self::ChooseAdjustmentsToCopy,
        Self::PasteAdjustments,
        Self::Export,
        Self::Delete,
        Self::ClearRating,
        Self::Rate1,
        Self::Rate2,
        Self::Rate3,
        Self::Rate4,
        Self::Rate5,
        Self::LowerRating,
        Self::RaiseRating,
        Self::Pick,
        Self::Reject,
        Self::Unflag,
        Self::TogglePick,
        Self::LabelRed,
        Self::LabelYellow,
        Self::LabelGreen,
        Self::LabelBlue,
        Self::LabelPurple,
        Self::ClearLabel,
    ];

    /// The brush actions, which work while a brush is in use.
    pub(crate) const BRUSH: [Self; 4] = [
        Self::BrushSmaller,
        Self::BrushLarger,
        Self::BrushLessFeather,
        Self::BrushMoreFeather,
    ];

    /// The rating, flag and label actions, which Library and Develop both
    /// handle.
    pub(crate) const REVIEW: [Self; 18] = [
        Self::ClearRating,
        Self::Rate1,
        Self::Rate2,
        Self::Rate3,
        Self::Rate4,
        Self::Rate5,
        Self::LowerRating,
        Self::RaiseRating,
        Self::Pick,
        Self::Reject,
        Self::Unflag,
        Self::TogglePick,
        Self::LabelRed,
        Self::LabelYellow,
        Self::LabelGreen,
        Self::LabelBlue,
        Self::LabelPurple,
        Self::ClearLabel,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Undo => tr("Undo"),
            Self::Redo => tr("Redo"),
            Self::SaveEdits => tr("Save edits now"),
            Self::PreviousPhoto => tr("Previous photo in Develop"),
            Self::NextPhoto => tr("Next photo in Develop"),
            Self::ToggleClipping => tr("Toggle shadow and highlight clipping"),
            Self::FocusOverlay => tr("Show or hide the focus"),
            Self::NextPreviewBackground => tr("Switch the preview background"),
            Self::Compare => tr("Compare with the original"),
            Self::CompareSideBySide => tr("Compare side by side"),
            Self::CompareSplit => tr("Compare in a split view"),
            Self::CompareTopBottom => tr("Compare top and bottom"),
            Self::NextRetouchSource => {
                tr("Try the next source for the latest Clone or Heal stroke")
            }
            Self::NextCropOverlay => tr("Show the next crop overlay"),
            Self::TurnCropOverlay => tr("Turn the crop overlay"),
            Self::ShowHistory => tr("Show or hide the edit history"),
            Self::ShowInfo => tr("Show or hide the photo info"),
            Self::NewSnapshot => tr("New snapshot"),
            Self::FullScreen => tr("Show the photo full screen"),
            Self::ShowLibrary => tr("Library"),
            Self::ShowDevelop => tr("Develop"),
            Self::ShowSettings => tr("Settings"),
            Self::EditTool => tr("Edit"),
            Self::PresetsTool => tr("Presets"),
            Self::CropTool => tr("Crop"),
            Self::MasksTool => tr("Masks"),
            Self::RetouchTool => tr("Retouch"),
            Self::ZoomIn => tr("Zoom in"),
            Self::ZoomOut => tr("Zoom out"),
            Self::ZoomFit => tr("Fit photo to view"),
            Self::ZoomNative => tr("Zoom to 100%"),
            Self::BrushSmaller => tr("Make the brush smaller"),
            Self::BrushLarger => tr("Make the brush larger"),
            Self::BrushLessFeather => tr("Decrease the brush feather"),
            Self::BrushMoreFeather => tr("Increase the brush feather"),
            Self::SearchFilenames => tr("Search filenames"),
            Self::FocusCrops => tr("Focus crops"),
            Self::QuickPreview => tr("Quick preview"),
            Self::SelectAll => tr("Select all"),
            Self::CopyAdjustments => tr("Copy edits"),
            Self::ChooseAdjustmentsToCopy => tr("Copy some edits…"),
            Self::PasteAdjustments => tr("Paste edits"),
            Self::Export => tr("Export"),
            Self::Delete => tr("Delete"),
            Self::ClearRating => tr("Clear the rating"),
            Self::Rate1 => tr("Rate 1 star"),
            Self::Rate2 => tr("Rate 2 stars"),
            Self::Rate3 => tr("Rate 3 stars"),
            Self::Rate4 => tr("Rate 4 stars"),
            Self::Rate5 => tr("Rate 5 stars"),
            Self::LowerRating => tr("Lower the rating"),
            Self::RaiseRating => tr("Raise the rating"),
            Self::Pick => tr("Pick"),
            Self::Reject => tr("Reject"),
            Self::Unflag => tr("Unflag"),
            Self::TogglePick => tr("Switch between picked and unflagged"),
            Self::LabelRed => tr("Label red"),
            Self::LabelYellow => tr("Label yellow"),
            Self::LabelGreen => tr("Label green"),
            Self::LabelBlue => tr("Label blue"),
            Self::LabelPurple => tr("Label purple"),
            Self::ClearLabel => tr("Clear the color label"),
        }
    }

    pub(crate) const fn group(self) -> ShortcutGroup {
        match self {
            Self::Undo
            | Self::Redo
            | Self::SaveEdits
            | Self::PreviousPhoto
            | Self::NextPhoto
            | Self::ToggleClipping
            | Self::FocusOverlay
            | Self::NextPreviewBackground
            | Self::Compare
            | Self::CompareSideBySide
            | Self::CompareSplit
            | Self::CompareTopBottom
            | Self::NextRetouchSource
            | Self::NextCropOverlay
            | Self::TurnCropOverlay
            | Self::ShowHistory
            | Self::ShowInfo
            | Self::NewSnapshot
            | Self::FullScreen => ShortcutGroup::General,
            Self::ShowLibrary
            | Self::ShowDevelop
            | Self::ShowSettings
            | Self::EditTool
            | Self::PresetsTool
            | Self::CropTool
            | Self::MasksTool
            | Self::RetouchTool => ShortcutGroup::Screens,
            Self::ZoomIn | Self::ZoomOut | Self::ZoomFit | Self::ZoomNative => ShortcutGroup::Zoom,
            Self::BrushSmaller
            | Self::BrushLarger
            | Self::BrushLessFeather
            | Self::BrushMoreFeather => ShortcutGroup::Brush,
            Self::SearchFilenames
            | Self::FocusCrops
            | Self::QuickPreview
            | Self::SelectAll
            | Self::CopyAdjustments
            | Self::ChooseAdjustmentsToCopy
            | Self::PasteAdjustments
            | Self::Export
            | Self::Delete => ShortcutGroup::Library,
            Self::ClearRating
            | Self::Rate1
            | Self::Rate2
            | Self::Rate3
            | Self::Rate4
            | Self::Rate5
            | Self::LowerRating
            | Self::RaiseRating
            | Self::Pick
            | Self::Reject
            | Self::Unflag
            | Self::TogglePick
            | Self::LabelRed
            | Self::LabelYellow
            | Self::LabelGreen
            | Self::LabelBlue
            | Self::LabelPurple
            | Self::ClearLabel => ShortcutGroup::Review,
        }
    }

    const fn scope(self) -> Scope {
        match self.group() {
            ShortcutGroup::General => match self {
                Self::SaveEdits => Scope::Everywhere,
                _ => Scope::Develop,
            },
            ShortcutGroup::Screens => match self {
                Self::ShowLibrary | Self::ShowDevelop | Self::ShowSettings => Scope::Everywhere,
                // A tool key in the Library opens Develop on that tool.
                _ => Scope::Photos,
            },
            ShortcutGroup::Zoom => Scope::Develop,
            ShortcutGroup::Brush => Scope::Brush,
            ShortcutGroup::Library => match self {
                // They also select and delete Retouch strokes in Develop.
                Self::SelectAll | Self::Delete => Scope::Photos,
                _ => Scope::Library,
            },
            ShortcutGroup::Review => Scope::Photos,
        }
    }

    /// A rating, flag or label action: bound to plain keys, with Shift
    /// opening the next photo.
    pub(crate) const fn is_review(self) -> bool {
        matches!(self.group(), ShortcutGroup::Review)
    }

    /// A key of this action that is not a letter also matches by position.
    /// Review keys are matched by [`Shortcuts::take_review`].
    const fn matches_by_position(self) -> bool {
        matches!(self.group(), ShortcutGroup::Brush | ShortcutGroup::Review)
    }

    /// The review change of a rating, flag or label action.
    pub(crate) const fn review_change(self) -> Option<ReviewChange> {
        Some(match self {
            Self::ClearRating => ReviewChange::Rating(0),
            Self::Rate1 => ReviewChange::Rating(1),
            Self::Rate2 => ReviewChange::Rating(2),
            Self::Rate3 => ReviewChange::Rating(3),
            Self::Rate4 => ReviewChange::Rating(4),
            Self::Rate5 => ReviewChange::Rating(5),
            Self::LowerRating => ReviewChange::StepRating(-1),
            Self::RaiseRating => ReviewChange::StepRating(1),
            Self::Pick => ReviewChange::Flag(PhotoFlag::Picked),
            Self::Reject => ReviewChange::Flag(PhotoFlag::Rejected),
            Self::Unflag => ReviewChange::Flag(PhotoFlag::Unflagged),
            Self::TogglePick => ReviewChange::TogglePick,
            Self::LabelRed => ReviewChange::Label(ColorLabel::Red),
            Self::LabelYellow => ReviewChange::Label(ColorLabel::Yellow),
            Self::LabelGreen => ReviewChange::Label(ColorLabel::Green),
            Self::LabelBlue => ReviewChange::Label(ColorLabel::Blue),
            Self::LabelPurple => ReviewChange::Label(ColorLabel::Purple),
            Self::ClearLabel => ReviewChange::Label(ColorLabel::None),
            _ => return None,
        })
    }

    /// The bindings of a fresh install.
    pub(crate) const fn defaults(self) -> &'static [KeyBinding] {
        use egui::Key;
        match self {
            Self::Undo => &const { [KeyBinding::command(Key::Z)] },
            Self::Redo => {
                &const {
                    [
                        KeyBinding::command_shift(Key::Z),
                        KeyBinding::command(Key::Y),
                    ]
                }
            }
            Self::SaveEdits => &const { [KeyBinding::command(Key::S)] },
            Self::PreviousPhoto => &const { [KeyBinding::plain(Key::ArrowLeft)] },
            Self::NextPhoto => &const { [KeyBinding::plain(Key::ArrowRight)] },
            Self::ToggleClipping => &const { [KeyBinding::plain(Key::J)] },
            // One key for the focus: the overlay in Develop and the crops in
            // the Library's grid.
            Self::FocusOverlay | Self::FocusCrops => &const { [KeyBinding::plain(Key::K)] },
            // Lightroom's key for its zoomed view.
            Self::QuickPreview => &const { [KeyBinding::plain(Key::Z)] },
            Self::NextPreviewBackground => &const { [KeyBinding::plain(Key::B)] },
            // Lightroom's before/after key.
            Self::Compare => &const { [KeyBinding::plain(Key::Backslash)] },
            // Lightroom's Before/After keys: left and right, split, and top
            // and bottom.
            Self::CompareSideBySide => &const { [KeyBinding::plain(Key::Y)] },
            Self::CompareSplit => {
                &const {
                    [KeyBinding {
                        shift: true,
                        ..KeyBinding::plain(Key::Y)
                    }]
                }
            }
            Self::CompareTopBottom => {
                &const {
                    [KeyBinding {
                        alt: true,
                        ..KeyBinding::plain(Key::Y)
                    }]
                }
            }
            // egui's interface-zoom keys, which CalibRaw uses for the preview.
            Self::ZoomIn => {
                &const {
                    [
                        KeyBinding::command(Key::Plus),
                        KeyBinding::command(Key::Equals),
                    ]
                }
            }
            // Lightroom's key for sampling another Heal source.
            Self::NextRetouchSource => &const { [KeyBinding::plain(Key::Slash)] },
            // Lightroom's crop overlay keys.
            Self::NextCropOverlay => &const { [KeyBinding::plain(Key::O)] },
            Self::TurnCropOverlay => {
                &const {
                    [KeyBinding {
                        shift: true,
                        ..KeyBinding::plain(Key::O)
                    }]
                }
            }
            Self::ShowHistory => &const { [KeyBinding::plain(Key::H)] },
            Self::ShowInfo => &const { [KeyBinding::plain(Key::I)] },
            // Lightroom's full-screen preview key.
            Self::FullScreen => &const { [KeyBinding::plain(Key::F)] },
            // Lightroom Classic's module and tool keys: G for the Library
            // grid, D for Develop, R for Crop and Q for Spot Removal
            // (Adobe, "Keyboard shortcuts in Lightroom Classic",
            // helpx.adobe.com/lightroom-classic/help/keyboard-shortcuts.html).
            // M for Masks is CalibRaw's own. Edit, Presets and New snapshot
            // start unbound.
            Self::ShowLibrary => &const { [KeyBinding::plain(Key::G)] },
            Self::ShowDevelop => &const { [KeyBinding::plain(Key::D)] },
            // The usual settings key on macOS, where the Settings… menu item
            // also answers it, and in Linux and Windows apps that follow it.
            Self::ShowSettings => &const { [KeyBinding::command(Key::Comma)] },
            Self::EditTool | Self::PresetsTool | Self::NewSnapshot => &[],
            Self::CropTool => &const { [KeyBinding::plain(Key::R)] },
            Self::MasksTool => &const { [KeyBinding::plain(Key::M)] },
            Self::RetouchTool => &const { [KeyBinding::plain(Key::Q)] },
            Self::ZoomOut => &const { [KeyBinding::command(Key::Minus)] },
            Self::ZoomFit => &const { [KeyBinding::command(Key::Num0)] },
            Self::ZoomNative => &const { [KeyBinding::command(Key::Num1)] },
            // The brush keys of Lightroom, Photoshop and Capture One: the
            // brackets for size, with Shift for feather (hardness).
            Self::BrushSmaller => &const { [KeyBinding::plain(Key::OpenBracket)] },
            Self::BrushLarger => &const { [KeyBinding::plain(Key::CloseBracket)] },
            Self::BrushLessFeather => {
                &const {
                    [KeyBinding {
                        shift: true,
                        ..KeyBinding::plain(Key::OpenBracket)
                    }]
                }
            }
            Self::BrushMoreFeather => {
                &const {
                    [KeyBinding {
                        shift: true,
                        ..KeyBinding::plain(Key::CloseBracket)
                    }]
                }
            }
            Self::SearchFilenames => &const { [KeyBinding::command(Key::F)] },
            Self::SelectAll => &const { [KeyBinding::command(Key::A)] },
            Self::CopyAdjustments => &const { [KeyBinding::command_shift(Key::C)] },
            Self::ChooseAdjustmentsToCopy => {
                &const {
                    [KeyBinding {
                        alt: true,
                        ..KeyBinding::command_shift(Key::C)
                    }]
                }
            }
            Self::PasteAdjustments => &const { [KeyBinding::command_shift(Key::V)] },
            Self::Export => &const { [KeyBinding::command_shift(Key::E)] },
            Self::Delete => {
                &const {
                    [
                        KeyBinding::plain(Key::Delete),
                        KeyBinding::plain(Key::Backspace),
                    ]
                }
            }
            Self::ClearRating => &const { [KeyBinding::plain(Key::Num0)] },
            Self::Rate1 => &const { [KeyBinding::plain(Key::Num1)] },
            Self::Rate2 => &const { [KeyBinding::plain(Key::Num2)] },
            Self::Rate3 => &const { [KeyBinding::plain(Key::Num3)] },
            Self::Rate4 => &const { [KeyBinding::plain(Key::Num4)] },
            Self::Rate5 => &const { [KeyBinding::plain(Key::Num5)] },
            Self::LowerRating => &const { [KeyBinding::plain(Key::OpenBracket)] },
            Self::RaiseRating => &const { [KeyBinding::plain(Key::CloseBracket)] },
            Self::Pick => &const { [KeyBinding::plain(Key::P)] },
            Self::Reject => &const { [KeyBinding::plain(Key::X)] },
            Self::Unflag => &const { [KeyBinding::plain(Key::U)] },
            Self::TogglePick => &const { [KeyBinding::plain(Key::Backtick)] },
            // Lightroom's label keys, which leave purple without one.
            Self::LabelRed => &const { [KeyBinding::plain(Key::Num6)] },
            Self::LabelYellow => &const { [KeyBinding::plain(Key::Num7)] },
            Self::LabelGreen => &const { [KeyBinding::plain(Key::Num8)] },
            Self::LabelBlue => &const { [KeyBinding::plain(Key::Num9)] },
            Self::LabelPurple | Self::ClearLabel => &[],
        }
    }

    /// The name the settings file stores. Never change one.
    const fn key(self) -> &'static str {
        match self {
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::SaveEdits => "save_edits",
            Self::PreviousPhoto => "previous_photo",
            Self::NextPhoto => "next_photo",
            Self::ToggleClipping => "toggle_clipping",
            Self::FocusOverlay => "focus_overlay",
            Self::NextPreviewBackground => "next_preview_background",
            Self::Compare => "compare",
            Self::CompareSideBySide => "compare_side_by_side",
            Self::CompareSplit => "compare_split",
            Self::CompareTopBottom => "compare_top_bottom",
            Self::NextRetouchSource => "next_retouch_source",
            Self::NextCropOverlay => "next_crop_overlay",
            Self::TurnCropOverlay => "turn_crop_overlay",
            Self::ShowHistory => "show_history",
            Self::ShowInfo => "show_info",
            Self::NewSnapshot => "new_snapshot",
            Self::FullScreen => "full_screen",
            Self::ShowLibrary => "show_library",
            Self::ShowDevelop => "show_develop",
            Self::ShowSettings => "show_settings",
            Self::EditTool => "edit_tool",
            Self::PresetsTool => "presets_tool",
            Self::CropTool => "crop_tool",
            Self::MasksTool => "masks_tool",
            Self::RetouchTool => "retouch_tool",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ZoomFit => "zoom_fit",
            Self::ZoomNative => "zoom_native",
            Self::BrushSmaller => "brush_smaller",
            Self::BrushLarger => "brush_larger",
            Self::BrushLessFeather => "brush_less_feather",
            Self::BrushMoreFeather => "brush_more_feather",
            Self::SearchFilenames => "search_filenames",
            Self::FocusCrops => "focus_crops",
            Self::QuickPreview => "quick_preview",
            Self::SelectAll => "select_all",
            Self::CopyAdjustments => "copy_adjustments",
            Self::ChooseAdjustmentsToCopy => "choose_adjustments_to_copy",
            Self::PasteAdjustments => "paste_adjustments",
            Self::Export => "export",
            Self::Delete => "delete",
            Self::ClearRating => "clear_rating",
            Self::Rate1 => "rate_1",
            Self::Rate2 => "rate_2",
            Self::Rate3 => "rate_3",
            Self::Rate4 => "rate_4",
            Self::Rate5 => "rate_5",
            Self::LowerRating => "lower_rating",
            Self::RaiseRating => "raise_rating",
            Self::Pick => "pick",
            Self::Reject => "reject",
            Self::Unflag => "unflag",
            Self::TogglePick => "toggle_pick",
            Self::LabelRed => "label_red",
            Self::LabelYellow => "label_yellow",
            Self::LabelGreen => "label_green",
            Self::LabelBlue => "label_blue",
            Self::LabelPurple => "label_purple",
            Self::ClearLabel => "clear_label",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.key() == key)
    }
}

/// What a binding waits for: a key, or a mouse side button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trigger {
    Key(egui::Key),
    Mouse(SideButton),
}

/// The extra mouse buttons, usually on the side of the mouse. The other
/// buttons belong to the canvas, the grid and the menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SideButton {
    /// egui's `Extra1`.
    Back,
    /// egui's `Extra2`.
    Forward,
}

impl SideButton {
    const fn of(button: egui::PointerButton) -> Option<Self> {
        match button {
            egui::PointerButton::Extra1 => Some(Self::Back),
            egui::PointerButton::Extra2 => Some(Self::Forward),
            _ => None,
        }
    }

    /// The name both the settings and the settings file use.
    const fn name(self) -> &'static str {
        match self {
            Self::Back => "MouseBack",
            Self::Forward => "MouseForward",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Back => tr("Mouse Back"),
            Self::Forward => tr("Mouse Forward"),
        }
    }
}

/// One press read from this frame's input events.
#[derive(Clone, Copy, Debug)]
struct Press {
    trigger: Trigger,
    /// Where the key sits, for keys that also match by position.
    physical_key: Option<egui::Key>,
    modifiers: egui::Modifiers,
    repeat: bool,
}

impl Press {
    /// Whether this press is of the key in `bound`'s place, for bindings that
    /// also match by position. Letters match only by what they type. A press
    /// that moves or edits (an arrow, Delete, Enter) never stands for the
    /// key in its place: with Num Lock off the keypad's 2 is ↓, and must not
    /// also rate a photo 2 stars.
    fn matches_position_of(&self, bound: egui::Key) -> bool {
        let moves_or_edits = match self.trigger {
            Trigger::Key(pressed) => moves_or_edits(pressed),
            Trigger::Mouse(_) => false,
        };
        !is_letter(bound) && !moves_or_edits && self.physical_key == Some(bound)
    }
}

/// The press `event` is, if it is one. `held` is the modifiers held this
/// frame. A modifier key on its own is no press: it arrives as a key event
/// before the key it modifies. egui-winit sends Cmd/Ctrl with C, X or V as
/// Copy, Cut and Paste instead of key events, so those count as the keys.
fn press_of(event: &egui::Event, held: egui::Modifiers) -> Option<Press> {
    use egui::Key;
    let key = |key| Press {
        trigger: Trigger::Key(key),
        physical_key: None,
        modifiers: held,
        repeat: false,
    };
    match event {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat,
            modifiers,
        } if !is_modifier(*key) => Some(Press {
            trigger: Trigger::Key(*key),
            physical_key: *physical_key,
            modifiers: *modifiers,
            repeat: *repeat,
        }),
        egui::Event::Copy => Some(key(Key::C)),
        egui::Event::Cut => Some(key(Key::X)),
        egui::Event::Paste(_) => Some(key(Key::V)),
        egui::Event::PointerButton {
            button,
            pressed: true,
            modifiers,
            ..
        } => SideButton::of(*button).map(|button| Press {
            trigger: Trigger::Mouse(button),
            physical_key: None,
            modifiers: *modifiers,
            repeat: false,
        }),
        _ => None,
    }
}

fn is_modifier(key: egui::Key) -> bool {
    use egui::Key;
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
    )
}

/// A key or mouse side button with the modifiers that must be held.
/// `command` is egui's `COMMAND`: Ctrl, or Cmd on macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyBinding {
    command: bool,
    shift: bool,
    alt: bool,
    trigger: Trigger,
}

impl KeyBinding {
    const fn plain(key: egui::Key) -> Self {
        Self {
            command: false,
            shift: false,
            alt: false,
            trigger: Trigger::Key(key),
        }
    }

    const fn command(key: egui::Key) -> Self {
        Self {
            command: true,
            ..Self::plain(key)
        }
    }

    const fn command_shift(key: egui::Key) -> Self {
        Self {
            shift: true,
            ..Self::command(key)
        }
    }

    /// Takes this frame's first press, for recording a binding: a key with
    /// the modifiers held, or a mouse side button. Returns `None` when there
    /// is none, or for Ctrl without Cmd on macOS, which egui's `COMMAND` does
    /// not cover.
    pub(crate) fn take_press(input: &mut egui::InputState) -> Option<Self> {
        let held = input.modifiers;
        let index = input
            .events
            .iter()
            .position(|event| press_of(event, held).is_some_and(|press| !press.repeat))?;
        let press = press_of(&input.events.remove(index), held)?;
        if press.modifiers.ctrl && !press.modifiers.command {
            return None;
        }
        Some(Self {
            command: press.modifiers.command,
            shift: press.modifiers.shift,
            alt: press.modifiers.alt,
            trigger: press.trigger,
        })
    }

    /// Escape without modifiers, which cancels recording.
    pub(crate) fn is_escape(self) -> bool {
        self == Self::plain(egui::Key::Escape)
    }

    fn modifiers(self) -> egui::Modifiers {
        egui::Modifiers {
            alt: self.alt,
            shift: self.shift,
            command: self.command,
            ..egui::Modifiers::NONE
        }
    }

    fn modifier_count(self) -> u8 {
        u8::from(self.command) + u8::from(self.shift) + u8::from(self.alt)
    }

    /// Whether this binding works while the keyboard is at `focus`: one
    /// on a key that moves or edits, without Ctrl, Cmd or Alt, waits while a
    /// control has the keyboard.
    fn works_with(self, focus: KeyFocus) -> bool {
        let kept_by_controls = match self.trigger {
            Trigger::Key(key) => !self.command && !self.alt && moves_or_edits(key),
            Trigger::Mouse(_) => false,
        };
        focus == KeyFocus::Photo || !kept_by_controls
    }

    /// Whether `press` answers this binding. As with egui's `consume_key`,
    /// an extra Shift or Alt is ignored. `by_position` also matches a key
    /// that is not a letter where it sits.
    fn matches(self, press: &Press, by_position: bool) -> bool {
        let trigger = press.trigger == self.trigger
            || match self.trigger {
                Trigger::Key(bound) => by_position && press.matches_position_of(bound),
                Trigger::Mouse(_) => false,
            };
        trigger && press.modifiers.matches_logically(self.modifiers())
    }

    /// Whether `press` is this review binding, with or without
    /// Shift. A key that is not a letter also matches by position.
    fn matches_review(self, press: &Press) -> bool {
        if press.repeat || press.modifiers.command || press.modifiers.ctrl || press.modifiers.alt {
            return false;
        }
        match (self.trigger, press.trigger) {
            (Trigger::Key(bound), Trigger::Key(pressed)) => {
                pressed == bound || press.matches_position_of(bound)
            }
            (bound, pressed) => bound == pressed,
        }
    }

    fn modifier_prefix(self, command_name: &str) -> String {
        let mut prefix = String::new();
        for (held, name) in [
            (self.command, command_name),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
        ] {
            if held {
                prefix.push_str(name);
                prefix.push('+');
            }
        }
        prefix
    }

    /// The binding of `action` as the settings show it, e.g. `Ctrl+Shift+Z`,
    /// with a punctuation key named as the keyboard layout in use names it.
    pub(crate) fn label(self, action: ShortcutAction) -> String {
        let trigger = match self.trigger {
            Trigger::Key(key) => keyboard_layout()
                .and_then(|layout| layout.punctuation_label(key, action.matches_by_position()))
                .unwrap_or_else(|| key_label(key).to_owned()),
            Trigger::Mouse(button) => button.label().to_owned(),
        };
        self.modifier_prefix(crate::platform::PRIMARY_MODIFIER_NAME) + &trigger
    }

    /// The binding as the settings file stores it, e.g. `Command+Shift+Z`
    /// or `Alt+MouseBack`.
    fn stored(self) -> String {
        let trigger = match self.trigger {
            Trigger::Key(key) => key.name(),
            Trigger::Mouse(button) => button.name(),
        };
        self.modifier_prefix("Command") + trigger
    }

    fn from_stored(stored: &str) -> Option<Self> {
        // The trigger comes last; a "+" key is stored as "Plus".
        let (modifiers, trigger) = stored.rsplit_once('+').unwrap_or(("", stored));
        let trigger = [SideButton::Back, SideButton::Forward]
            .into_iter()
            .find(|button| button.name() == trigger)
            .map(Trigger::Mouse)
            .or_else(|| egui::Key::from_name(trigger).map(Trigger::Key))?;
        if matches!(trigger, Trigger::Key(key) if is_modifier(key)) {
            return None;
        }
        let mut binding = Self {
            command: false,
            shift: false,
            alt: false,
            trigger,
        };
        for modifier in modifiers.split('+').filter(|part| !part.is_empty()) {
            match modifier {
                "Command" => binding.command = true,
                "Alt" => binding.alt = true,
                "Shift" => binding.shift = true,
                _ => return None,
            }
        }
        Some(binding)
    }
}

/// A key that moves the focus, the selection or a text cursor, or edits,
/// rather than typing a character.
fn moves_or_edits(key: egui::Key) -> bool {
    use egui::Key;
    matches!(
        key,
        Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::Insert
            | Key::Delete
            | Key::Backspace
            | Key::Enter
            | Key::Escape
            | Key::Tab
            | Key::Space
    )
}

fn is_letter(key: egui::Key) -> bool {
    key.name().len() == 1 && key.name().chars().all(|c| c.is_ascii_alphabetic())
}

fn key_label(key: egui::Key) -> &'static str {
    use egui::Key;
    match key {
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::Escape => "Esc",
        Key::PageUp => "Page Up",
        Key::PageDown => "Page Down",
        Key::Minus => "-",
        other => other.symbol_or_name(),
    }
}

/// Why a press cannot become a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindingRefusal {
    /// The key belongs to a control that cannot be changed.
    Reserved,
    /// Rating, flag and label keys take no Ctrl, Cmd or Alt.
    ReviewNeedsPlainKey,
}

impl BindingRefusal {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Reserved => tr("That key is used by a control that cannot be changed."),
            Self::ReviewNeedsPlainKey => {
                tr("Rating, flag and label keys work without Ctrl, Cmd or Alt.")
            }
        }
    }
}

/// Whether `binding` belongs to a fixed control where `scope` works: Escape
/// and Tab everywhere, Space for panning, the library grid's movement and
/// opening keys, and the digits that set a brush's opacity or flow. No mouse
/// side button is fixed.
fn reserved(binding: KeyBinding, scope: Scope) -> bool {
    use egui::Key;
    let Trigger::Key(key) = binding.trigger else {
        return false;
    };
    if matches!(key, Key::Escape | Key::Tab) {
        return true;
    }
    if binding.command || binding.alt {
        return false;
    }
    match key {
        Key::Space => true,
        Key::ArrowLeft
        | Key::ArrowRight
        | Key::ArrowUp
        | Key::ArrowDown
        | Key::PageUp
        | Key::PageDown
        | Key::Home
        | Key::End
        | Key::Enter => scope.includes_library(),
        Key::Num0
        | Key::Num1
        | Key::Num2
        | Key::Num3
        | Key::Num4
        | Key::Num5
        | Key::Num6
        | Key::Num7
        | Key::Num8
        | Key::Num9 => scope == Scope::Brush,
        _ => false,
    }
}

/// Whether `a` bound to `a_action` and `b` bound to `b_action` would answer
/// the same press. A review binding also takes the press with Shift.
fn collide(
    a_action: ShortcutAction,
    a: KeyBinding,
    b_action: ShortcutAction,
    b: KeyBinding,
) -> bool {
    if a.trigger != b.trigger || !a_action.scope().overlaps(b_action.scope()) {
        return false;
    }
    if a == b {
        return true;
    }
    let shift_only = |binding: KeyBinding| !binding.command && !binding.alt;
    (a_action.is_review() && shift_only(b)) || (b_action.is_review() && shift_only(a))
}

/// Every action's bindings: the defaults, with the user's changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shortcuts {
    /// Only actions whose bindings differ from their defaults. An empty list
    /// leaves the action without a shortcut.
    changed: BTreeMap<ShortcutAction, Vec<KeyBinding>>,
}

impl Shortcuts {
    pub(crate) fn bindings(&self, action: ShortcutAction) -> &[KeyBinding] {
        self.changed
            .get(&action)
            .map_or(action.defaults(), Vec::as_slice)
    }

    pub(crate) fn is_changed(&self, action: ShortcutAction) -> bool {
        self.changed.contains_key(&action)
    }

    /// Whether every action has its default bindings.
    pub(crate) fn is_default(&self) -> bool {
        self.changed.is_empty()
    }

    /// The first binding's label, for text that names the shortcut.
    pub(crate) fn label(&self, action: ShortcutAction) -> Option<String> {
        self.bindings(action)
            .first()
            .map(|binding| binding.label(action))
    }

    fn set(&mut self, action: ShortcutAction, bindings: Vec<KeyBinding>) {
        if bindings == action.defaults() {
            self.changed.remove(&action);
        } else {
            self.changed.insert(action, bindings);
        }
    }

    /// Binds `binding` to `action`, replacing its binding at `replace` or
    /// adding it. The actions that answered the same press lose that
    /// binding; they are returned, so the settings can say so.
    pub(crate) fn assign(
        &mut self,
        action: ShortcutAction,
        replace: Option<usize>,
        mut binding: KeyBinding,
    ) -> Result<Vec<ShortcutAction>, BindingRefusal> {
        if action.is_review() {
            if binding.command || binding.alt {
                return Err(BindingRefusal::ReviewNeedsPlainKey);
            }
            // Shift is how a review key opens the next photo.
            binding.shift = false;
        }
        if reserved(binding, action.scope()) {
            return Err(BindingRefusal::Reserved);
        }

        let mut taken_from = Vec::new();
        for other in ShortcutAction::ALL {
            if other == action {
                continue;
            }
            let kept: Vec<KeyBinding> = self
                .bindings(other)
                .iter()
                .copied()
                .filter(|existing| !collide(action, binding, other, *existing))
                .collect();
            if kept.len() != self.bindings(other).len() {
                self.set(other, kept);
                taken_from.push(other);
            }
        }

        let mut bindings = self.bindings(action).to_vec();
        bindings.retain(|existing| *existing != binding);
        match replace {
            Some(index) if index < bindings.len() => bindings[index] = binding,
            _ if bindings.len() < MAX_BINDINGS => bindings.push(binding),
            _ => {
                if let Some(last) = bindings.last_mut() {
                    *last = binding;
                }
            }
        }
        self.set(action, bindings);
        Ok(taken_from)
    }

    pub(crate) fn remove(&mut self, action: ShortcutAction, index: usize) {
        let mut bindings = self.bindings(action).to_vec();
        if index < bindings.len() {
            bindings.remove(index);
            self.set(action, bindings);
        }
    }

    /// Drops the default bindings that answer a press the user bound to
    /// another action, as [`Self::assign`] would have, so a default that a
    /// later version adds never shares a key with the user's own choice. The
    /// reduced list is kept as a change, which a reset undoes.
    fn yield_defaults_to_changes(&mut self) {
        let changed: Vec<(ShortcutAction, KeyBinding)> = self
            .changed
            .iter()
            .flat_map(|(&action, bindings)| bindings.iter().map(move |&binding| (action, binding)))
            .collect();
        for action in ShortcutAction::ALL {
            if self.is_changed(action) {
                continue;
            }
            let defaults = action.defaults();
            let kept: Vec<KeyBinding> = defaults
                .iter()
                .copied()
                .filter(|default| {
                    !changed
                        .iter()
                        .any(|&(other, binding)| collide(action, *default, other, binding))
                })
                .collect();
            if kept.len() != defaults.len() {
                self.set(action, kept);
            }
        }
    }

    pub(crate) fn reset(&mut self, action: ShortcutAction) {
        self.changed.remove(&action);
    }

    pub(crate) fn reset_all(&mut self) {
        self.changed.clear();
    }

    /// Consumes this frame's presses of the first of `actions`' bindings that
    /// was pressed and returns its action. Bindings with more modifiers are
    /// tried first, as a press matches a binding that lacks its Shift or Alt.
    /// Like egui's `consume_key`, every matching press is consumed,
    /// key repeats included.
    pub(crate) fn take(
        &self,
        input: &mut egui::InputState,
        actions: &[ShortcutAction],
        focus: KeyFocus,
    ) -> Option<ShortcutAction> {
        let mut candidates: Vec<(KeyBinding, ShortcutAction)> = actions
            .iter()
            .flat_map(|&action| {
                self.bindings(action)
                    .iter()
                    .filter(|binding| binding.works_with(focus))
                    .map(move |&binding| (binding, action))
            })
            .collect();
        candidates.sort_by_key(|(binding, _)| std::cmp::Reverse(binding.modifier_count()));
        let held = input.modifiers;
        let (binding, action) = candidates.into_iter().find(|(binding, action)| {
            input.events.iter().any(|event| {
                press_of(event, held)
                    .is_some_and(|press| binding.matches(&press, action.matches_by_position()))
            })
        })?;
        let by_position = action.matches_by_position();
        input.events.retain(|event| {
            !press_of(event, held).is_some_and(|press| binding.matches(&press, by_position))
        });
        Some(action)
    }

    /// Consumes a press of `action`'s bindings.
    pub(crate) fn consume(
        &self,
        input: &mut egui::InputState,
        action: ShortcutAction,
        focus: KeyFocus,
    ) -> bool {
        self.take(input, &[action], focus).is_some()
    }

    /// Whether `action`'s bindings were pressed this frame, leaving the press
    /// for others.
    pub(crate) fn pressed(
        &self,
        input: &egui::InputState,
        action: ShortcutAction,
        focus: KeyFocus,
    ) -> bool {
        let held = input.modifiers;
        let by_position = action.matches_by_position();
        let bindings = self.bindings(action).iter();
        bindings
            .filter(|binding| binding.works_with(focus))
            .any(|binding| {
                input.events.iter().any(|event| {
                    press_of(event, held).is_some_and(|press| binding.matches(&press, by_position))
                })
            })
    }

    /// Takes this frame's first review press: its action, and
    /// whether Shift was held.
    pub(crate) fn take_review(
        &self,
        input: &mut egui::InputState,
        focus: KeyFocus,
    ) -> Option<(ShortcutAction, bool)> {
        let held = input.modifiers;
        let (index, action, shift) =
            input.events.iter().enumerate().find_map(|(index, event)| {
                let press = press_of(event, held)?;
                ShortcutAction::REVIEW
                    .into_iter()
                    .find(|&action| {
                        self.bindings(action).iter().any(|binding| {
                            binding.works_with(focus) && binding.matches_review(&press)
                        })
                    })
                    .map(|action| (index, action, press.modifiers.shift))
            })?;
        input.events.remove(index);
        Some((action, shift))
    }
}

impl Serialize for Shortcuts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.changed.iter().map(|(action, bindings)| {
            (
                action.key(),
                bindings
                    .iter()
                    .map(|binding| binding.stored())
                    .collect::<Vec<_>>(),
            )
        }))
    }
}

impl<'de> Deserialize<'de> for Shortcuts {
    /// Actions this version does not know are skipped, and so are bindings
    /// it cannot read, rather than failing the whole settings file. An
    /// action none of whose stored bindings can be read keeps its defaults.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = BTreeMap::<String, Vec<String>>::deserialize(deserializer)?;
        let mut shortcuts = Self::default();
        for (key, bindings) in stored {
            let Some(action) = ShortcutAction::from_key(&key) else {
                continue;
            };
            let mut parsed: Vec<KeyBinding> = Vec::new();
            for binding in bindings.iter().filter_map(|b| KeyBinding::from_stored(b)) {
                if !parsed.contains(&binding) && parsed.len() < MAX_BINDINGS {
                    parsed.push(binding);
                }
            }
            if parsed.is_empty() && !bindings.is_empty() {
                continue;
            }
            shortcuts.set(action, parsed);
        }
        shortcuts.yield_defaults_to_changes();
        Ok(shortcuts)
    }
}
