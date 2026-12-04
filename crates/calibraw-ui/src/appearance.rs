//! Persisted appearance settings.

use crate::i18n::tr;
use crate::platform::PlatformCaps;
use crate::ui::layout::Shell;
use eframe::egui::Color32;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// The application colour theme. Serde names are persisted in settings files;
/// the first two keep the names of retired themes they replaced.
pub(crate) enum UiDesign {
    #[serde(rename = "midnight_pink")]
    ObsidianBlue,
    #[serde(rename = "graphite_mint")]
    ObsidianRed,
    #[default]
    PlainGreyDark,
    Porcelain,
    DaylightBlue,
    PlainGreyLight,
}

impl UiDesign {
    /// Dropdown order: the default Plain Grey designs first.
    pub(crate) const ALL: [Self; 6] = [
        Self::PlainGreyDark,
        Self::PlainGreyLight,
        Self::ObsidianBlue,
        Self::ObsidianRed,
        Self::Porcelain,
        Self::DaylightBlue,
    ];

    /// The Moduwu preset this setting selects.
    pub(crate) const fn design(self) -> moduwu_design::Design {
        use moduwu_design::Design;
        match self {
            Self::ObsidianBlue => Design::ObsidianBlue,
            Self::ObsidianRed => Design::ObsidianRed,
            Self::PlainGreyDark => Design::PlainGreyDark,
            Self::Porcelain => Design::Porcelain,
            Self::DaylightBlue => Design::DaylightBlue,
            Self::PlainGreyLight => Design::PlainGreyLight,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        self.design().label()
    }

    pub(crate) const fn description(self) -> &'static str {
        self.design().description()
    }

    pub(crate) const fn is_dark(self) -> bool {
        self.design().is_dark()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// How tightly panels, cards and sliders are packed. Serde names are
/// persisted in settings files. Control heights follow the input method, not
/// this setting.
pub(crate) enum UiDensity {
    #[default]
    Comfortable,
    Compact,
}

impl UiDensity {
    pub(crate) const ALL: [Self; 2] = [Self::Comfortable, Self::Compact];

    /// The Moduwu metrics for this density with the device's input method
    /// in `shell`. A phone is always Compact: Portrait, where the panel
    /// shares a small screen with the photo, is laid out for it, and the
    /// setting is not offered there. A tablet keeps touch controls and lays
    /// out the rest like a desktop at this density.
    pub(crate) const fn metrics(self, caps: PlatformCaps, shell: Shell) -> moduwu_design::Metrics {
        let density = match self {
            Self::Comfortable => moduwu_design::Density::Comfortable,
            Self::Compact => moduwu_design::Density::Compact,
        };
        if caps.is_desktop() {
            return moduwu_design::Metrics::new(false, density);
        }
        match shell {
            Shell::Desktop => moduwu_design::Metrics::tablet(density),
            Shell::Phone => moduwu_design::Metrics::new(true, moduwu_design::Density::Compact),
        }
    }

    /// The layout's name in Settings: Comfortable is the Modern layout.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Comfortable => tr("Modern"),
            Self::Compact => tr("Compact"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// What surrounds the photo in the preview.
pub(crate) enum PreviewBackdrop {
    Black,
    #[default]
    DarkGrey,
    LightGrey,
    White,
    MatchPhoto,
}

impl PreviewBackdrop {
    pub(crate) const ALL: [Self; 5] = [
        Self::Black,
        Self::DarkGrey,
        Self::MatchPhoto,
        Self::LightGrey,
        Self::White,
    ];

    /// The backdrop after this one in [`Self::ALL`], wrapping to the first.
    pub(crate) fn next(self) -> Self {
        let index = Self::ALL
            .iter()
            .position(|backdrop| *backdrop == self)
            .unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Black => tr("Black"),
            Self::DarkGrey => tr("Dark grey"),
            Self::LightGrey => tr("Light grey"),
            Self::White => tr("White"),
            Self::MatchPhoto => tr("Match photo"),
        }
    }

    pub(crate) const fn color(self, adaptive: Color32) -> Color32 {
        match self {
            Self::Black => Color32::BLACK,
            Self::DarkGrey => crate::ui::theme::CANVAS_BACKDROP,
            Self::LightGrey => Color32::from_gray(168),
            Self::White => Color32::WHITE,
            Self::MatchPhoto => adaptive,
        }
    }
}

/// The interface size: a percentage applied on top of the system's display
/// scale as egui's zoom factor, so text stays sharp. Persisted as the number
/// (`ui_scale`). Each platform offers its own steps ([`Self::steps`]); a
/// stored value outside them is moved to the nearest one when settings are
/// read ([`Self::nearest`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct UiScale(u16);

impl UiScale {
    pub(crate) const DEFAULT: Self = Self(100);
    const DESKTOP_STEPS: [Self; 6] = [
        Self(80),
        Self(90),
        Self::DEFAULT,
        Self(110),
        Self(125),
        Self(150),
    ];
    /// Narrower than desktop: above 120 % a 360 dp phone falls below the
    /// width the Portrait layout is designed for.
    const TOUCH_STEPS: [Self; 5] = [Self(85), Self(90), Self::DEFAULT, Self(110), Self(120)];

    /// The sizes offered on a device with `caps`, smallest first.
    pub(crate) const fn steps(caps: PlatformCaps) -> &'static [Self] {
        if caps.is_mobile() {
            &Self::TOUCH_STEPS
        } else {
            &Self::DESKTOP_STEPS
        }
    }

    /// The step of `caps` closest to this size; ties go to the smaller one.
    pub(crate) fn nearest(self, caps: PlatformCaps) -> Self {
        Self::steps(caps)
            .iter()
            .copied()
            .min_by_key(|step| step.0.abs_diff(self.0))
            .unwrap_or(Self::DEFAULT)
    }

    /// The egui zoom factor: 1.0 at 100 %.
    pub(crate) fn zoom_factor(self) -> f32 {
        f32::from(self.0) / 100.0
    }

    pub(crate) fn label(self) -> String {
        crate::i18n::tr_fmt("{percent}%", &[("percent", &self.0)])
    }
}

impl Default for UiScale {
    fn default() -> Self {
        Self::DEFAULT
    }
}
