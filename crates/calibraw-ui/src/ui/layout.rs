use eframe::egui;
use eframe::egui::Vec2;

use moduwu_design::ScreenLayout;

use crate::platform::PlatformCaps;

pub(crate) const DEVELOP_TOOL_RAIL_ID: &str = "develop_tool_rail";
pub(crate) const DEVELOP_SIDEBAR_ID: &str = "develop_sidebar_right";
pub(crate) const DEVELOP_MASK_STRIP_ID: &str = "develop_horizontal_mask_strip";

/// How the Develop tab places the photo and its tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DevelopArrangement {
    /// The toolbar above, the tool rail, sidebar and mask strip docked on the
    /// right, and the photo fitted into the rest: landscape desktop windows
    /// and tablets held sideways.
    Docked,
    /// The photo fills the screen and the tools are drawn over it
    /// ([`crate::ui::develop_viewport`]): portrait screens and phones held
    /// sideways.
    Overlay,
}

impl DevelopArrangement {
    /// Shortest side, in points, from which a touch screen counts as a
    /// tablet: Android's `sw600dp` breakpoint, since a point is a
    /// density-independent pixel there.
    pub(crate) const TABLET_MIN_SHORT_SIDE: f32 = 600.0;

    /// The arrangement for the app's `screen` area in points
    /// (`Context::content_rect`). It includes the system bars, which
    /// Android's smallest width does not subtract either.
    pub(crate) fn of(caps: PlatformCaps, screen: Vec2) -> Self {
        let landscape = ScreenLayout::from_size(screen) == ScreenLayout::Horizontal;
        let roomy = caps.is_desktop() || screen.min_elem() >= Self::TABLET_MIN_SHORT_SIDE;
        if landscape && roomy {
            Self::Docked
        } else {
            Self::Overlay
        }
    }
}

/// The docked Develop shell's surfaces. With a pointer the top bar and tool
/// rail sit on the window colour, and the photo canvas (with the filmstrip
/// below it), the mask column and the adjustment panel are rounded surfaces
/// inset by the surface gap: 8 points at comfortable density and 6 at
/// compact (Moduwu's `card_gap`), with the matching surface radius. Touch
/// metrics have no gap, so a tablet keeps flat, edge-to-edge panels.
#[derive(Clone, Copy)]
pub(crate) struct DockedSurfaces {
    /// Space between surfaces and from the window edges, in points.
    gap: i8,
    /// Corner radius of each surface, in points.
    radius: u8,
}

impl DockedSurfaces {
    pub(crate) fn of(ctx: &egui::Context) -> Self {
        let metrics = moduwu_design::Metrics::of(ctx);
        let gap = metrics.card_gap.round() as i8;
        Self {
            gap,
            radius: if gap > 0 {
                metrics.card_radius.round() as u8
            } else {
                0
            },
        }
    }

    /// The gap between surfaces, in points.
    pub(crate) fn gap(self) -> f32 {
        f32::from(self.gap)
    }

    /// The corner radius of the surfaces, in points; 0 when flat.
    pub(crate) fn radius(self) -> u8 {
        self.radius
    }

    /// Whether the surfaces are inset, rather than flat panels.
    pub(crate) const fn inset(self) -> bool {
        self.gap > 0
    }

    /// The tool rail: on the window colour beside the inset panel.
    pub(crate) fn rail_frame(self, ui: &egui::Ui) -> egui::Frame {
        if self.inset() {
            moduwu_design::window_frame(ui)
        } else {
            moduwu_design::panel_frame(ui)
        }
    }

    /// The adjustment panel, next to the rail with the gap below it.
    pub(crate) fn panel_frame(self, ui: &egui::Ui) -> egui::Frame {
        if !self.inset() {
            return moduwu_design::panel_frame(ui);
        }
        moduwu_design::surface_frame(ui, ui.visuals().panel_fill)
            .inner_margin(egui::Margin::same(moduwu_design::content_margin(ui)))
            .outer_margin(egui::Margin {
                bottom: self.gap,
                ..egui::Margin::ZERO
            })
    }

    /// The docked mask column, between the canvas and the panel, with
    /// `inner` around its contents.
    pub(crate) fn column_frame(self, ui: &egui::Ui, inner: egui::Margin) -> egui::Frame {
        if !self.inset() {
            return moduwu_design::panel_frame(ui).inner_margin(inner);
        }
        moduwu_design::surface_frame(ui, ui.visuals().panel_fill)
            .inner_margin(inner)
            .outer_margin(egui::Margin {
                right: self.gap,
                bottom: self.gap,
                ..egui::Margin::ZERO
            })
    }

    /// The photo canvas in `backdrop`. While the filmstrip shows it shares
    /// the canvas surface, so the canvas keeps square lower corners.
    pub(crate) fn canvas_frame(self, backdrop: egui::Color32, filmstrip: bool) -> egui::Frame {
        let radius = self.radius;
        let lower = if filmstrip { 0 } else { radius };
        egui::Frame::new()
            .fill(backdrop)
            .inner_margin(egui::Margin::ZERO)
            .corner_radius(egui::CornerRadius {
                nw: radius,
                ne: radius,
                sw: lower,
                se: lower,
            })
            .outer_margin(egui::Margin {
                left: self.gap,
                right: self.gap,
                top: 0,
                bottom: if filmstrip { 0 } else { self.gap },
            })
    }

    /// The filmstrip: the lower end of the canvas surface, in `backdrop`.
    pub(crate) fn filmstrip_frame(self, backdrop: egui::Color32) -> egui::Frame {
        let radius = self.radius;
        egui::Frame::new()
            .fill(backdrop)
            .inner_margin(egui::Margin::ZERO)
            .corner_radius(egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: radius,
                se: radius,
            })
            .outer_margin(egui::Margin {
                left: self.gap,
                right: self.gap,
                top: 0,
                bottom: self.gap,
            })
    }
}

/// Returns the width explicitly selected with the Develop sidebar resize handle.
///
/// `egui::Panel` also persists content-driven width changes, so this separate
/// value keeps newly revealed controls from overriding the user's choice.
pub(crate) fn develop_sidebar_user_width(
    ctx: &egui::Context,
    panel_id: egui::Id,
    default_width: f32,
    min_width: f32,
    max_width: f32,
) -> f32 {
    moduwu_design::persisted_panel_width(ctx, panel_id, default_width, min_width, max_width)
}

/// Lays out a docked panel's contents so the panel keeps its size.
///
/// An `egui::Panel` on the right or bottom edge whose contents overflow its
/// size keeps the far edge of the contents and moves its inner edge in by the
/// overflow, so the next panel or the photo is drawn over it. The contents
/// run in a child bounded by the panel instead: an overflow is clipped at the
/// panel edge and the panel reports exactly its own rect. The child shares
/// the panel's id, so persisted widget state keeps its keys.
pub(crate) fn docked_panel_contents<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let rect = ui.max_rect();
    let mut contents = ui.new_child(
        egui::UiBuilder::new()
            .id(ui.id())
            .max_rect(rect)
            .layout(*ui.layout()),
    );
    let inner = add_contents(&mut contents);
    ui.expand_to_include_rect(rect);
    inner
}

pub(crate) fn develop_sidebar_max_width(viewport: Vec2) -> f32 {
    (viewport.x * 0.48).clamp(
        ScreenLayout::MIN_HORIZONTAL_SIDEBAR_WIDTH,
        ScreenLayout::MAX_HORIZONTAL_SIDEBAR_WIDTH,
    )
}
