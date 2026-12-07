//! The export frame: a border around every export while it is on.
//!
//! The Export panel's group returns [`FrameAction`]s and the preview draws the
//! frame around the photo while that panel is open; the handlers here change
//! the state. The switch, shape and colour are saved with the settings, so
//! the frame is reused for other photos and batch exports. It is not part of
//! any photo's edit, and a carousel's slides have none.

use super::*;
use crate::performance_settings::SavedFrame;
use crate::pipeline::{
    ExportFrame, ExportSettings, FrameColor, FrameShape, FrameSides, OutputRatio,
};

/// Which of the frame's shapes is chosen. Each keeps its own values, so
/// switching between them loses none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FrameStyle {
    #[default]
    Even,
    Sides,
    Ratio,
}

/// Every value of the frame's shapes and its colour, in the units of
/// [`FrameShape`]: widths in percent of the photo's shorter edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FrameConfig {
    pub(crate) style: FrameStyle,
    pub(crate) width: f32,
    pub(crate) sides: FrameSides,
    pub(crate) ratio: OutputRatio,
    /// The least border of a ratio's file.
    pub(crate) border: f32,
    /// Where a ratio's photo sits in the height left over, 0 top to 1 bottom.
    pub(crate) position: f32,
    pub(crate) color: FrameColor,
}

impl FrameConfig {
    /// The frame an export draws: the chosen shape's values, kept in range.
    pub(crate) fn frame(&self) -> ExportFrame {
        let shape = match self.style {
            FrameStyle::Even => FrameShape::Even { width: self.width },
            FrameStyle::Sides => FrameShape::Sides(self.sides),
            FrameStyle::Ratio => FrameShape::Ratio {
                ratio: self.ratio,
                border: self.border,
                position: self.position,
            },
        };
        ExportFrame::new(shape, self.color)
    }

    /// The saved values, each kept within its range, as saved settings may
    /// hold any.
    fn of(saved: &SavedFrame) -> Self {
        let width = |value: f32, default: f32| {
            if value.is_finite() {
                value.clamp(
                    *FrameShape::WIDTH_RANGE.start(),
                    *FrameShape::WIDTH_RANGE.end(),
                )
            } else {
                default
            }
        };
        Self {
            style: saved.style,
            width: width(saved.width, FrameShape::DEFAULT_WIDTH),
            sides: FrameSides {
                top: width(saved.top, 0.0),
                right: width(saved.right, 0.0),
                bottom: width(saved.bottom, 0.0),
                left: width(saved.left, 0.0),
            },
            ratio: saved.ratio,
            border: width(saved.border, FrameShape::DEFAULT_WIDTH),
            position: if saved.position.is_finite() {
                saved.position.clamp(0.0, 1.0)
            } else {
                FrameShape::DEFAULT_POSITION
            },
            color: saved.color,
        }
    }
}

impl Default for FrameConfig {
    fn default() -> Self {
        Self {
            style: FrameStyle::default(),
            width: FrameShape::DEFAULT_WIDTH,
            sides: FrameSides::INSTANT,
            ratio: OutputRatio::default(),
            border: FrameShape::DEFAULT_WIDTH,
            position: FrameShape::DEFAULT_POSITION,
            color: FrameColor::WHITE,
        }
    }
}

pub(crate) struct FrameState {
    enabled: bool,
    config: FrameConfig,
    /// The config changed since the settings were last saved.
    unsaved: bool,
}

/// What the Export panel's group and the preview show.
#[derive(Clone, Copy)]
pub(crate) struct FrameView {
    pub(crate) enabled: bool,
    pub(crate) config: FrameConfig,
    /// A carousel is on, whose slides have no frame.
    pub(crate) carousel: bool,
    pub(crate) file: FramedFile,
}

/// The framed file of the photo an export writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FramedFile {
    /// No one photo to measure: none is open, or a batch exports several.
    Unknown,
    /// Its width and height, in pixels.
    Size(u32, u32),
    /// It exceeds the export limits.
    TooLarge,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FrameAction {
    SetEnabled(bool),
    Configure(FrameConfig),
}

impl FrameState {
    pub(in crate::app) fn new(saved: SavedFrame) -> Self {
        Self {
            enabled: saved.enabled,
            config: FrameConfig::of(&saved),
            unsaved: false,
        }
    }

    pub(in crate::app) fn saved(&self) -> SavedFrame {
        let config = &self.config;
        SavedFrame {
            enabled: self.enabled,
            style: config.style,
            width: config.width,
            top: config.sides.top,
            right: config.sides.right,
            bottom: config.sides.bottom,
            left: config.sides.left,
            ratio: config.ratio,
            border: config.border,
            position: config.position,
            color: config.color,
        }
    }

    /// The frame exports draw, while it is on.
    pub(in crate::app) fn export_frame(&self) -> Option<ExportFrame> {
        self.enabled.then(|| self.config.frame())
    }
}

impl ExportState {
    /// `settings` with what exports add while it is on: the watermark and the
    /// frame.
    pub(crate) fn rendered_settings(&self, settings: &ExportSettings) -> ExportSettings {
        ExportSettings {
            frame: self.frame.export_frame(),
            ..self.watermark.export_settings(settings)
        }
    }
}

impl CalibRawApp {
    pub(crate) fn frame_view(&self) -> FrameView {
        let state = &self.export.frame;
        let carousel = self.export.carousel.active().is_some();
        let file = match self
            .source_dimensions()
            .filter(|_| state.enabled && !carousel)
        {
            None => FramedFile::Unknown,
            Some((width, height)) => {
                let (width, height) = self.develop.geometry.crop_pixel_dimensions(width, height);
                match self
                    .export
                    .rendered_settings(&self.export.settings)
                    .output_layout(width, height)
                {
                    Ok(layout) => {
                        let (width, height) = layout.file_size();
                        FramedFile::Size(width, height)
                    }
                    Err(_) => FramedFile::TooLarge,
                }
            }
        };
        FrameView {
            enabled: state.enabled,
            config: state.config,
            carousel,
            file,
        }
    }

    /// [`Self::frame_view`] for the library's export dialog, which exports
    /// photos of any size and no carousel.
    pub(crate) fn batch_frame_view(&self) -> FrameView {
        FrameView {
            carousel: false,
            file: FramedFile::Unknown,
            ..self.frame_view()
        }
    }

    /// The frame the preview draws: the one the next export of the open
    /// photo draws, while the Export panel is open.
    pub(crate) fn previewed_frame(&self) -> Option<ExportFrame> {
        (self.ui.sidebar_tab == SidebarTab::Export && self.export.carousel.active().is_none())
            .then(|| self.export.frame.export_frame())
            .flatten()
    }

    pub(crate) fn apply_frame_action(&mut self, action: FrameAction) {
        let state = &mut self.export.frame;
        match action {
            FrameAction::SetEnabled(enabled) => {
                if state.enabled != enabled {
                    state.enabled = enabled;
                    self.persist_performance_settings();
                }
            }
            FrameAction::Configure(config) => {
                if state.config != config {
                    state.config = config;
                    state.unsaved = true;
                    // `poll_frame` saves it on a frame after a slider is
                    // released.
                    self.egui_ctx.request_repaint();
                }
            }
        }
    }

    /// Saves a changed frame once the pointer is released, so a slider drag
    /// is not saved every frame.
    pub(in crate::app) fn poll_frame(&mut self) {
        let state = &mut self.export.frame;
        if state.unsaved && !self.egui_ctx.input(|input| input.pointer.any_down()) {
            state.unsaved = false;
            self.persist_performance_settings();
        }
    }
}
