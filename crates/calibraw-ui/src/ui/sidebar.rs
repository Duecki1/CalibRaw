use crate::app::{
    AdjustmentSection, AppAction, CalibRawApp, CarouselAction, CarouselView, ColorGradeTab,
    DevelopCard, HslMixerColor, InpaintTool, MaskSection, SidebarTab, ToneCurveTab,
    WatermarkAction, WatermarkView,
};
use crate::pipeline::{
    AdjustmentGroup, BrushMode, DenoiseQuality, ExportBitDepth, ExportFormat, ExportResizeMode,
    ExposureParams, LoadedRaw, LocalMask, MaskCombineMode, MaskComponent, MaskEffect, MaskGeometry,
    MaskKind, OutputColorSpace, RetouchAlignment, WhiteBalance, MAX_LOCAL_MASKS,
    MAX_MASK_COMPONENTS,
};
use crate::ui::components::adjustment_slider::{
    float_param_slider, gradient_float_param_slider, hue_adjustment_slider, AdjustmentSlider,
    SliderGradient,
};
use crate::ui::components::color_grading::color_grading_editor;
use crate::ui::components::hsl_mixer::{color_mixer_body, ColorMixerSettings};
use crate::ui::components::tone_curve_editor::{
    tone_curve_channel_editor, CurveOverlay, ToneCurveChannels,
};
use eframe::egui::{self, Ui};
use moduwu_design::ScreenLayout;

pub(crate) struct Sidebar;

mod adjustment_cards;
mod histogram;
mod mask_effects;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MaskCardSize {
    Group,
    Submask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MaskStripOrientation {
    Horizontal,
    Vertical,
}

impl MaskCardSize {
    fn card_size(self) -> egui::Vec2 {
        match self {
            Self::Group => egui::vec2(68.0, 72.0),
            Self::Submask => egui::vec2(56.0, 62.0),
        }
    }

    fn image_edge(self) -> f32 {
        match self {
            Self::Group => 54.0,
            Self::Submask => 44.0,
        }
    }

    fn label_font_size(self) -> f32 {
        match self {
            Self::Group => 9.5,
            Self::Submask => 8.5,
        }
    }

    /// Characters of the name a card shows.
    fn max_label_chars(self) -> usize {
        match self {
            Self::Group => 13,
            Self::Submask => 10,
        }
    }

    /// Font size, height and horizontal padding of the thumbnail badge.
    fn badge_metrics(self) -> (f32, f32, f32) {
        match self {
            Self::Group => (10.5, 18.0, 10.0),
            Self::Submask => (9.0, 16.0, 8.0),
        }
    }
}

impl Sidebar {
    /// Width of the docked Develop tool rail ([`moduwu_design::tool_rail_width`]).
    pub(crate) fn docked_tool_rail_width(ctx: &egui::Context) -> f32 {
        moduwu_design::tool_rail_width(moduwu_design::Metrics::of(ctx))
    }
    pub(crate) const ANDROID_LANDSCAPE_TOOL_RAIL_WIDTH: f32 = 72.0;
    /// Long edge, in pixels, of a mask's or component's coverage thumbnail
    /// on a mask card or in the Portrait strip, about 60 points wide.
    const MASK_THUMBNAIL_EDGE: u32 = 128;
    /// Long edge of the selected mask's coverage thumbnail, which its card
    /// shows as a preview across the mask list's width (about 250 points).
    const SELECTED_MASK_THUMBNAIL_EDGE: u32 = 512;
    /// The Portrait strip: its cards ([`Self::STRIP_CARD_DEPTH`]), the open
    /// mask's surface around them, and the strip's own margin. It is as tall
    /// for every photo; the cards' widths follow the photo's ratio.
    pub(crate) const PORTRAIT_MASK_STRIP_HEIGHT: f32 = Self::STRIP_CARD_DEPTH + 14.0;
    /// The side strip, the same turned upright around its larger cards
    /// ([`Self::SIDE_STRIP_CARD_DEPTH`]).
    pub(crate) const SIDE_MASK_STRIP_WIDTH: f32 = Self::SIDE_STRIP_CARD_DEPTH + 14.0;
}

mod ai_update;
mod camera_match;
mod carousel;
mod context_bar;
mod crop;
mod develop;
mod export;
mod film_negative;
mod info;
mod inpainting;
mod look_lut;
mod masks;
mod navigation;
mod portrait_fill;
mod sheet_header;
mod single_open_cards;
mod watermark;

pub(crate) use context_bar::ContextBar;
pub(crate) use export::{export_settings_controls, ExportControlsChange};
pub(crate) use mask_effects::{effect_card_open, focus_range_adjusting};
pub(crate) use masks::MaskListOnPhoto;
pub(crate) use sheet_header::PinnedHeader;
