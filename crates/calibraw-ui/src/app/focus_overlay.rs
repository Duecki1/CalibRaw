//! Develop's Focus overlay: the sharp edges of the open photo, outlined over
//! it, and a box around its focus point. A view option like the clipping indicators; no
//! render and no export contains it.
//!
//! What it marks comes from the photo's own samples, so edits do not change it.

use super::*;
use crate::pipeline::focus::{source_focus, FocusArea};
use crate::ui::focus_marks;

/// How long measuring may take before the photo says that it runs.
const QUIET_TIME: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(crate) struct FocusOverlayState {
    pub(crate) shown: bool,
    focus: SourceFocus,
}

/// The focus of the document whose `document_generation` it names.
#[derive(Default)]
enum SourceFocus {
    #[default]
    Unmeasured,
    Measuring {
        document: u64,
        since: Instant,
        receiver: mpsc::Receiver<Option<(Vec<egui::ColorImage>, Option<FocusArea>)>>,
    },
    Measured {
        document: u64,
        /// `None` where nothing could be measured.
        marks: Option<FocusMarks>,
    },
}

/// What the overlay draws, over the photo before lens correction and crop.
pub(crate) struct FocusMarks {
    pub(crate) outlines: focus_marks::Outlines,
    /// `None` when the photo states no focus point.
    pub(crate) area: Option<FocusArea>,
}

impl FocusOverlayState {
    /// Frees the marks while they do not show. They are measured again for
    /// showing them.
    pub(super) fn release_hidden(&mut self) {
        if !self.shown && matches!(self.focus, SourceFocus::Measured { .. }) {
            self.focus = SourceFocus::Unmeasured;
        }
    }
}

impl CalibRawApp {
    /// Measures the open photo once the overlay is shown. A photo opened
    /// while another is measured waits for that worker, so one runs at a time.
    pub(super) fn update_focus_overlay(&mut self) {
        let current = self.persistence.document_generation;
        let state = &mut self.preview.focus_overlay;
        if let SourceFocus::Measuring {
            document, receiver, ..
        } = &state.focus
        {
            let measured = match receiver.try_recv() {
                Ok(measured) => measured,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    log::error!("Measuring the photo's focus stopped unexpectedly");
                    None
                }
            };
            let marks = measured.map(|(outlines, area)| FocusMarks {
                outlines: focus_marks::Outlines::upload(
                    &self.egui_ctx,
                    "develop-focus-outlines",
                    outlines,
                ),
                area,
            });
            state.focus = SourceFocus::Measured {
                document: *document,
                marks,
            };
            self.egui_ctx.request_repaint();
        }
        if let SourceFocus::Measured { document, .. } = state.focus {
            if document == current {
                return;
            }
            // Another photo's marks are of no use, shown or not.
            state.focus = SourceFocus::Unmeasured;
        }
        if !state.shown {
            return;
        }
        let Some(raw) = self.develop.loaded_raw.clone() else {
            return;
        };
        let texture_limit = self.egui_ctx.input(|input| input.max_texture_side);
        let constrained = self.platform.caps().constrained_memory();
        let maximum_edge = focus_marks::maximum_edge(constrained, texture_limit);
        state.focus = SourceFocus::Measuring {
            document: current,
            since: Instant::now(),
            receiver: spawn_ui_worker(&self.egui_ctx, move || {
                let (edges, area) = source_focus(&raw, maximum_edge)?;
                Some((focus_marks::outline_images(&edges), area))
            }),
        };
        self.egui_ctx.request_repaint_after(QUIET_TIME);
    }

    /// The marks to draw over the photo; `None` while they are off, not
    /// measured yet or hidden with the edit.
    pub(crate) fn focus_marks(&self) -> Option<&FocusMarks> {
        match &self.preview.focus_overlay {
            FocusOverlayState {
                shown: true,
                focus: SourceFocus::Measured { document, marks },
            } if *document == self.persistence.document_generation
                && !self.preview.original_visible() =>
            {
                marks.as_ref()
            }
            _ => None,
        }
    }

    /// Whether the photo is being measured for longer than goes unnoticed.
    pub(crate) fn measuring_focus(&self) -> bool {
        let state = &self.preview.focus_overlay;
        state.shown
            && matches!(state.focus, SourceFocus::Measuring { since, .. } if since.elapsed() >= QUIET_TIME)
    }
}
