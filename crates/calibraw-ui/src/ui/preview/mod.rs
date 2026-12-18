use crate::app::{
    CalibRawApp, CropDragState, CropHandle, MaskDragState, MaskOverlayBlink, OverlayRasterKey,
    SidebarTab, StraightenDragState,
};
use crate::i18n::tr_fmt;
use crate::pipeline::{
    BrushMode, ExportFrame, GeometryMapping, GeometryTransform, Homography, LensGeometryMap,
    MaskCombineMode, MaskGeometry, MaskKind, RetouchStroke,
};
use crate::ui::mask_component_color;
use eframe::egui::{self, Color32, Mesh, Pos2, Rect, Sense, Shape, Stroke, Ui};
use std::sync::Arc;

pub(crate) const MIN_PREVIEW_ZOOM: f32 = if crate::platform::PlatformCaps::CURRENT.is_mobile() {
    0.25
} else {
    0.70
};
pub(crate) const MAX_PREVIEW_ZOOM: f32 = 32.0;

/// Whether a fit-relative `zoom` shows the fitted photo.
pub(crate) fn zoom_is_fit(zoom: f32) -> bool {
    (zoom - 1.0).abs() <= 0.0005
}

/// Borrow the active lens geometry; tools can clone the Arc before editing state.
pub(super) fn loaded_lens_geometry(app: &CalibRawApp) -> Option<&Arc<LensGeometryMap>> {
    app.develop
        .loaded_raw
        .as_ref()
        .and_then(|raw| raw.lens_geometry.as_ref())
}

/// Screen pixels per point, including the interface size: egui's points
/// are `native × zoom` pixels, so a preview sized in points renders at the
/// screen's own resolution at every interface size.
fn physical_pixels_per_point(ctx: &egui::Context) -> f32 {
    let native = ctx.input(|input| input.viewport().native_pixels_per_point);
    native
        .map(|native| native * ctx.zoom_factor())
        .unwrap_or_else(|| ctx.pixels_per_point())
        .max(ctx.pixels_per_point())
        .max(0.1)
}

fn area_picker_owns_canvas(sidebar_tab: SidebarTab, picker_active: bool) -> bool {
    sidebar_tab == SidebarTab::Adjustments && picker_active
}

fn point_color_picker_owns_canvas(sidebar_tab: SidebarTab, picker_active: bool) -> bool {
    matches!(sidebar_tab, SidebarTab::Adjustments | SidebarTab::Masks) && picker_active
}

/// Whether the tab's tool takes a one-finger drag on the photo, which then
/// does not pan it: the brushes and shapes of Masks and Retouch, and Crop's
/// handles and frame.
fn tool_takes_drag(sidebar_tab: SidebarTab) -> bool {
    matches!(
        sidebar_tab,
        SidebarTab::Masks | SidebarTab::Inpainting | SidebarTab::Crop
    )
}

fn show_centered_preview_message(
    ui: &mut Ui,
    available: egui::Vec2,
    backdrop: Color32,
    title: &str,
    detail: Option<&str>,
    spinning: bool,
) {
    let (rect, _) = ui.allocate_exact_size(available, Sense::hover());
    let text_color = crate::ui::theme::text_on_backdrop(backdrop);
    let title_offset = if detail.is_some() { -11.0 } else { 8.0 };
    let spinner_offset = if detail.is_some() { -40.0 } else { -20.0 };
    if spinning {
        let spinner_rect = Rect::from_center_size(
            rect.center() + egui::vec2(0.0, spinner_offset),
            egui::Vec2::splat(20.0),
        );
        ui.put(spinner_rect, egui::Spinner::new().size(18.0));
    }
    ui.painter_at(rect).text(
        rect.center() + egui::vec2(0.0, title_offset),
        egui::Align2::CENTER_CENTER,
        title,
        egui::FontId::proportional(20.0),
        text_color,
    );
    if let Some(detail) = detail {
        ui.painter_at(rect).text(
            rect.center() + egui::vec2(0.0, 15.0),
            egui::Align2::CENTER_CENTER,
            detail,
            egui::FontId::proportional(14.0),
            text_color.gamma_multiply(0.74),
        );
    }
}

mod canvas;
mod compare;
mod handles;
mod interaction;
mod overlays;
mod scroll_source;
mod snapping;
mod tools;
mod transform;
mod viewport;

pub(crate) use compare::{CompareAxis, CompareView};
pub(crate) use tools::BrushDragInput;
pub(crate) use transform::{shortest_angle_delta, source_angle_from, SourceProjection};
pub(crate) use viewport::{
    arrows_pan_photo, PhotoArea, PreviewDetailImage, PreviewPlaceholder, PreviewViewportInput,
};

use canvas::*;
use interaction::*;
use overlays::*;
use transform::*;

pub(crate) struct Preview;

fn exposed_canvas_id() -> egui::Id {
    egui::Id::new("preview-exposed-canvas")
}

/// Records the part of the preview canvas not covered by panels, so panels
/// drawn before the preview in later frames can place overlays on it.
pub(crate) fn remember_exposed_canvas(ctx: &egui::Context, rect: Rect) {
    ctx.data_mut(|data| data.insert_temp(exposed_canvas_id(), rect));
}

/// The part of the preview canvas not covered by panels, as last laid out.
pub(crate) fn exposed_canvas(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|data| data.get_temp(exposed_canvas_id()))
}

fn painted_photo_id() -> egui::Id {
    egui::Id::new("preview-painted-photo")
}

/// Records where the photo shows on screen this frame, or that none does, so
/// surfaces drawn before the preview in later frames, such as the Portrait
/// sheet, know what lies under them. A change asks for another frame, which
/// they then follow.
pub(crate) fn remember_painted_photo(ctx: &egui::Context, rect: Option<Rect>) {
    let changed = ctx.data_mut(|data| {
        let last = data.get_temp::<Option<Rect>>(painted_photo_id());
        data.insert_temp(painted_photo_id(), rect);
        last != Some(rect)
    });
    if changed {
        ctx.request_repaint();
    }
}

/// Where the photo showed on screen, as last painted.
pub(crate) fn painted_photo(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|data| data.get_temp::<Option<Rect>>(painted_photo_id()))
        .flatten()
}

fn photo_control_id() -> egui::Id {
    egui::Id::new("develop-photo-control")
}

/// Records the control the overlay layout puts over the bottom of the
/// exposed canvas this frame (Compare), or that it shows none.
pub(crate) fn remember_photo_control(ctx: &egui::Context, rect: Option<Rect>) {
    ctx.data_mut(|data| {
        if let Some(rect) = rect {
            data.insert_temp(photo_control_id(), rect);
        } else {
            data.remove::<Rect>(photo_control_id());
        }
    });
}

/// The control over the bottom of the exposed canvas, as last placed.
pub(crate) fn photo_control(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|data| data.get_temp(photo_control_id()))
}

fn mask_list_rect_id() -> egui::Id {
    egui::Id::new("develop-mask-list-rect")
}

pub(crate) fn remember_mask_list(ctx: &egui::Context, rect: Option<Rect>) {
    ctx.data_mut(|data| {
        if let Some(rect) = rect {
            data.insert_temp(mask_list_rect_id(), rect);
        } else {
            data.remove::<Rect>(mask_list_rect_id());
        }
    });
}

pub(crate) fn mask_list_rect(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|data| data.get_temp(mask_list_rect_id()))
}

fn ai_update_card_id() -> egui::Id {
    egui::Id::new("develop-ai-update-card-rect")
}

/// Remembers where the AI update card shows over the photo, or that it
/// does not; call it each frame the preview is laid out.
pub(crate) fn remember_ai_update_card(ctx: &egui::Context, rect: Option<Rect>) {
    ctx.data_mut(|data| {
        if let Some(rect) = rect {
            data.insert_temp(ai_update_card_id(), rect);
        } else {
            data.remove::<Rect>(ai_update_card_id());
        }
    });
}

/// The AI update card over the photo, as last placed.
pub(crate) fn ai_update_card(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|data| data.get_temp(ai_update_card_id()))
}

fn tool_pill_id() -> egui::Id {
    egui::Id::new("develop-tool-pill-rect")
}

/// Remembers where a tool's actions show over the photo (Remove's Undo,
/// Cancel and Remove), or that none do; call it each frame the preview is
/// laid out.
pub(crate) fn remember_tool_pill(ctx: &egui::Context, rect: Option<Rect>) {
    ctx.data_mut(|data| {
        if let Some(rect) = rect {
            data.insert_temp(tool_pill_id(), rect);
        } else {
            data.remove::<Rect>(tool_pill_id());
        }
    });
}

/// The tool's actions over the photo, as last placed.
pub(crate) fn tool_pill(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|data| data.get_temp(tool_pill_id()))
}

pub(super) fn photo_control_contains(ctx: &egui::Context, point: Pos2) -> bool {
    [
        photo_control(ctx),
        mask_list_rect(ctx),
        ai_update_card(ctx),
        tool_pill(ctx),
    ]
    .into_iter()
    .flatten()
    .any(|rect| rect.contains(point))
}

/// Where the image sits on screen this frame, shared by the preview tools.
#[derive(Clone, Copy)]
pub(super) struct PreviewLayout {
    /// The whole image at the current zoom; it may extend past the viewport.
    image_rect: Rect,
    /// The part of the image inside the viewport.
    visible_rect: Rect,
    /// The whole preview viewport, including space around the image.
    viewport_rect: Rect,
    /// Where status chips go: the viewport clear of the tool surfaces, even
    /// while a gesture widens `viewport_rect` over them.
    chip_rect: Rect,
    source_width: u32,
    source_height: u32,
}

impl PreviewLayout {
    /// An instruction over the photo as a status chip: a dark pill centred
    /// at the top of the visible photo, wrapping within the viewport. Every
    /// on-photo instruction uses it.
    fn paint_status_chip(self, ui: &Ui, label: &str) {
        let viewport = self.chip_rect;
        let photo = self.image_rect.intersect(viewport);
        let mut painter = ui.painter_at(viewport);
        painter.multiply_opacity(crate::app::canvas_gesture::surface_opacity(ui.ctx()));
        let padding = egui::vec2(12.0, 6.0);
        let text = egui::WidgetText::from(egui::RichText::new(label).size(13.0)).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            (viewport.width() - 2.0 * padding.x - 24.0).max(1.0),
            egui::TextStyle::Body,
        );
        let size = text.size() + 2.0 * padding;
        let top = photo.top().max(viewport.top()) + 14.0;
        let mut rect = Rect::from_min_size(egui::pos2(photo.center().x - size.x * 0.5, top), size);
        // A long instruction would run under Compare, which sits at the top
        // in Masks: it moves below the control instead.
        if let Some(control) = photo_control(ui.ctx()).filter(|control| control.intersects(rect)) {
            rect = rect.translate(egui::vec2(0.0, control.bottom() + 6.0 - rect.top()));
        }
        ui.interact(
            rect,
            ui.id().with("preview-status-chip"),
            egui::Sense::hover(),
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
        painter.rect_filled(rect, size.y * 0.5, Color32::from_black_alpha(170));
        painter.galley(rect.min + padding, text, Color32::WHITE);
    }

    fn projection<'a>(
        self,
        geometry: GeometryTransform,
        lens: Option<&'a LensGeometryMap>,
    ) -> SourceProjection<'a> {
        SourceProjection::new(
            self.image_rect,
            geometry,
            lens,
            self.source_width,
            self.source_height,
        )
    }
}

/// Marks the canvas while a rendered JPEG or PNG is open, so it is never
/// mistaken for a RAW with its wider editing latitude.
fn paint_rendered_source_pill(
    painter: &egui::Painter,
    canvas: Rect,
    format: crate::pipeline::RenderedImageFormat,
) {
    let text = painter.layout_no_wrap(
        tr_fmt("Editing {label}", &[("label", &format.label())]),
        egui::FontId::proportional(11.5),
        Color32::WHITE,
    );
    let pill = Rect::from_min_size(
        crate::ui::sidebar::Sidebar::canvas_label_origin(painter.ctx(), canvas),
        text.size() + egui::vec2(16.0, 8.0),
    );
    painter.rect_filled(pill, 6.0, Color32::from_black_alpha(150));
    painter.galley(pill.center() - text.size() * 0.5, text, Color32::WHITE);
}
