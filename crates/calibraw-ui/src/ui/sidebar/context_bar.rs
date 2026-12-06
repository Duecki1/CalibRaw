//! The overlay layout's context bar: the current tab's selector, at the top
//! of the tool sheet above its scrolling controls, so it stays in reach when
//! the sheet collapses. Sideways phones put the mask selector at the top of
//! the side sheet.

use super::*;

/// The selector a tab moves into the context bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextBar {
    /// The retouch tools.
    RetouchTools,
    /// New, the masks and the open mask's components, with the button that
    /// adds a component pinned at the end.
    MaskSelector,
}

impl ContextBar {
    /// The bar the current tab shows, if any.
    pub(crate) fn of(app: &CalibRawApp) -> Option<Self> {
        match app.ui.sidebar_tab {
            SidebarTab::Inpainting => Some(Self::RetouchTools),
            SidebarTab::Masks => Some(Self::MaskSelector),
            _ => None,
        }
    }

    /// The bar's height in points, including its margins, under the metrics
    /// installed in `ctx`. The mask selector's follows the photo of `app`.
    pub(crate) fn height(self, ctx: &egui::Context, app: &CalibRawApp) -> f32 {
        match self {
            Self::RetouchTools => {
                moduwu_design::Metrics::of(ctx).control_height + 2.0 * moduwu_design::SPACE_SM
            }
            Self::MaskSelector => Sidebar::mask_selector_height(app),
        }
    }

    /// Whether the automatic sheet, and the photo above it, add the bar to
    /// Edit's height, so its three slider rows still show under it. Retouch asks for its brush
    /// instead ([`crate::ui::sheet_reveal`]).
    pub(crate) fn keeps_auto_rows(self) -> bool {
        self == Self::MaskSelector
    }
}

impl Sidebar {
    /// The contents of the context `bar`, laid out across `ui`.
    pub(crate) fn show_context_bar(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        bar: ContextBar,
    ) {
        match bar {
            ContextBar::RetouchTools => {
                Self::padded_bar_row(ui, |ui| Self::show_inpaint_tool_row(ui, app));
            }
            ContextBar::MaskSelector => Self::show_mask_selector(ui, app, frame),
        }
    }

    /// A single row of controls, inset like the sheet's cards and centred
    /// in the bar's height.
    fn padded_bar_row(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(
                moduwu_design::content_margin(ui),
                moduwu_design::SPACE_SM as i8,
            ))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                contents(ui);
            });
    }
}
