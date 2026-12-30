use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::photo_label::photo_name;
use crate::ui::capture_format::{
    format_aperture, format_focal_length, format_iso, format_shutter_speed, CaptureDetail,
};
use crate::ui::photo_details::format_name;
use crate::ui::photo_flight::{PhotoTile, Thumbnail};

/// Rows with enough images shrink to fit the viewport. Sparse rows retain the
/// selected thumbnail height rather than enlarging their images to fill space.
const THUMBNAIL_IMAGE_HORIZONTAL_INSET: f32 = 0.0;
const THUMBNAIL_IMAGE_VERTICAL_CHROME: f32 = 0.0;
/// Corner radius of a library thumbnail. Touch layouts use the control
/// radius rather than their larger surface radius, which leaves more of the
/// photo at thumbnail size; with a pointer it matches the hover card nested
/// in the tile.
pub(super) fn thumbnail_radius(ctx: &egui::Context) -> f32 {
    let metrics = moduwu_design::Metrics::of(ctx);
    if metrics.touch_layout {
        metrics.control_radius()
    } else {
        moduwu_design::CARD_RADIUS
    }
}

pub(super) fn send_scan_failure(
    sender: &mpsc::SyncSender<ScanEvent>,
    generation: u64,
    error: String,
    repaint: &egui::Context,
) {
    let _ = sender.send(ScanEvent::Failed { generation, error });
    repaint.request_repaint();
}

pub(super) fn catalog_status(warning_count: usize, truncated: bool) -> String {
    let mut notices = Vec::new();
    if truncated {
        notices.push(tr_fmt(
            "Newest {max} photos shown",
            &[("max", &MAX_LIBRARY_FILES)],
        ));
    }
    if warning_count == 1 {
        notices.push(tr_fmt(
            "{count} unreadable item",
            &[("count", &warning_count)],
        ));
    } else if warning_count > 1 {
        notices.push(tr_fmt(
            "{count} unreadable items",
            &[("count", &warning_count)],
        ));
    }
    notices.join(" · ")
}

pub(super) fn responsive_thumbnail_target_height(
    available_width: f32,
    available_height: f32,
    pixels_per_point: f32,
    android: bool,
) -> f32 {
    if android {
        return 120.0;
    }

    const REFERENCE_WIDTH: f32 = 1280.0;
    const REFERENCE_HEIGHT: f32 = 720.0;
    const BASE_HEIGHT: f32 = 140.0;

    let width = if available_width.is_finite() {
        available_width.max(1.0)
    } else {
        REFERENCE_WIDTH
    };
    let height = if available_height.is_finite() {
        available_height.max(1.0)
    } else {
        REFERENCE_HEIGHT
    };
    let viewport_scale = ((width * height) / (REFERENCE_WIDTH * REFERENCE_HEIGHT))
        .sqrt()
        .clamp(0.90, 1.70);

    let density_scale = if pixels_per_point.is_finite() {
        pixels_per_point.max(1.0).sqrt().clamp(1.0, 1.20)
    } else {
        1.0
    };

    (BASE_HEIGHT * viewport_scale * density_scale).clamp(126.0, 270.0)
}

/// Groups images in their display order. A row becomes complete only once its
/// natural width at the selected thumbnail height reaches the viewport width.
/// This leaves a short final row unscaled instead of spreading it across the
/// viewport.
pub(super) fn justified_thumbnail_row_ranges(
    aspects: &[f32],
    available_width: f32,
    target_image_height: f32,
    gap: f32,
) -> Vec<(usize, usize)> {
    if aspects.is_empty() {
        return Vec::new();
    }

    let available_width = available_width.max(1.0);
    let target_image_height = target_image_height.max(1.0);
    let gap = gap.max(0.0);
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut row_width = 0.0;

    for (index, aspect) in aspects.iter().copied().enumerate() {
        if index > start {
            row_width += gap;
        }
        row_width +=
            aspect.max(f32::EPSILON) * target_image_height + THUMBNAIL_IMAGE_HORIZONTAL_INSET;
        if row_width >= available_width {
            ranges.push((start, index + 1));
            start = index + 1;
            row_width = 0.0;
        }
    }

    if start < aspects.len() {
        ranges.push((start, aspects.len()));
    }

    ranges
}

/// Thumbnail rectangles for the entries at `indices`, in their order, and the
/// grid's height.
pub(super) fn justified_thumbnail_layout(
    entries: &[LibraryEntry],
    indices: &[usize],
    available_width: f32,
    target_height: f32,
    gap: f32,
) -> (Vec<egui::Rect>, f32) {
    justified_thumbnail_layout_from_aspects(
        indices
            .iter()
            .map(|index| library_entry_aspect(&entries[*index]))
            .collect(),
        available_width,
        target_height,
        gap,
    )
}

fn library_entry_aspect(entry: &LibraryEntry) -> f32 {
    entry
        .layout_size
        .or(entry.thumbnail_size)
        .and_then(|[width, source_height]| {
            (width > 0 && source_height > 0).then_some(width as f32 / source_height as f32)
        })
        .filter(|aspect| aspect.is_finite() && *aspect > 0.0)
        .unwrap_or(1.5)
}

fn justified_thumbnail_layout_from_aspects(
    aspects: Vec<f32>,
    available_width: f32,
    target_height: f32,
    gap: f32,
) -> (Vec<egui::Rect>, f32) {
    let available_width = available_width.max(1.0);
    let target_height = target_height.max(1.0);
    let gap = gap.max(0.0);

    let target_image_height = (target_height - THUMBNAIL_IMAGE_VERTICAL_CHROME).max(1.0);
    let row_ranges =
        justified_thumbnail_row_ranges(&aspects, available_width, target_image_height, gap);
    let mut placements = Vec::with_capacity(aspects.len());
    let mut y = 0.0;

    for (row_start, row_end) in row_ranges {
        let row_aspects = &aspects[row_start..row_end];
        let item_count = row_aspects.len();
        let aspect_sum = row_aspects.iter().sum::<f32>();
        let gaps_width = gap * item_count.saturating_sub(1) as f32;
        let image_chrome_width = THUMBNAIL_IMAGE_HORIZONTAL_INSET * item_count as f32;
        let justified_image_height = ((available_width - gaps_width - image_chrome_width).max(1.0)
            / aspect_sum.max(f32::EPSILON))
        .max(1.0);
        let row_is_justified = justified_image_height <= target_image_height;
        let image_height = if row_is_justified {
            justified_image_height
        } else {
            target_image_height
        };
        let row_height = image_height + THUMBNAIL_IMAGE_VERTICAL_CHROME;
        let mut x = 0.0;

        for (row_offset, aspect) in row_aspects.iter().copied().enumerate() {
            let width = if row_is_justified && row_offset + 1 == item_count {
                (available_width - x).max(1.0)
            } else {
                image_height * aspect + THUMBNAIL_IMAGE_HORIZONTAL_INSET
            };
            placements.push(egui::Rect::from_min_size(
                egui::pos2(x, y),
                egui::vec2(width, row_height),
            ));
            x += width + gap;
        }

        y += row_height + gap;
    }

    let total_height = if placements.is_empty() {
        0.0
    } else {
        (y - gap).max(0.0)
    };
    (placements, total_height)
}

/// Rectangles of `count` equal square tiles and the grid's height. Rows are
/// as wide as the grid, with the fewest columns whose tiles are no larger than
/// `target_edge`, like justified rows, which shrink to fit and never grow.
pub(super) fn square_thumbnail_layout(
    count: usize,
    available_width: f32,
    target_edge: f32,
    gap: f32,
) -> (Vec<egui::Rect>, f32) {
    let available_width = available_width.max(1.0);
    let gap = gap.max(0.0);
    let pitch = target_edge.max(1.0) + gap;
    // Saturates for an absurd width; the tiles then only get very small.
    let columns = (((available_width + gap) / pitch).ceil() as usize).max(1);
    let edge = ((available_width - gap * (columns - 1) as f32) / columns as f32).max(1.0);
    let placements = (0..count)
        .map(|position| {
            let (row, column) = (position / columns, position % columns);
            egui::Rect::from_min_size(
                egui::pos2(column as f32 * (edge + gap), row as f32 * (edge + gap)),
                egui::Vec2::splat(edge),
            )
        })
        .collect();
    let rows = count.div_ceil(columns);
    let height = (rows as f32 * (edge + gap) - gap).max(0.0);
    (placements, height)
}

/// A keyboard move through the thumbnail grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GridStep {
    Previous,
    Next,
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
}

/// Rows share their top edge; this absorbs float noise between them.
const GRID_ROW_EPSILON: f32 = 0.5;

/// The position a step from `from` lands on; with no position to start
/// from, the first photo (or the last for End).
pub(super) fn grid_step_target(
    placements: &[egui::Rect],
    from: Option<usize>,
    step: GridStep,
    page_height: f32,
) -> Option<usize> {
    let last = placements.len().checked_sub(1)?;
    let Some(from) = from.filter(|from| *from <= last) else {
        return Some(if step == GridStep::Last { last } else { 0 });
    };
    Some(match step {
        GridStep::Previous => from.saturating_sub(1),
        GridStep::Next => (from + 1).min(last),
        GridStep::First => 0,
        GridStep::Last => last,
        GridStep::Up => grid_row_target(placements, from, false, 0.0).unwrap_or(from),
        GridStep::Down => grid_row_target(placements, from, true, 0.0).unwrap_or(from),
        GridStep::PageUp => grid_row_target(placements, from, false, page_height).unwrap_or(0),
        GridStep::PageDown => grid_row_target(placements, from, true, page_height).unwrap_or(last),
    })
}

/// The photo in the row `distance` points above or below `from`'s row
/// (the adjacent row for zero) whose centre is nearest horizontally.
fn grid_row_target(
    placements: &[egui::Rect],
    from: usize,
    below: bool,
    distance: f32,
) -> Option<usize> {
    let current = placements[from];
    let target_top = if below {
        current.top() + distance
    } else {
        current.top() - distance
    };
    let row_top = placements
        .iter()
        .map(|rect| rect.top())
        .filter(|top| {
            if below {
                *top > current.top() + GRID_ROW_EPSILON
            } else {
                *top < current.top() - GRID_ROW_EPSILON
            }
        })
        .min_by(|left, right| {
            (left - target_top)
                .abs()
                .total_cmp(&(right - target_top).abs())
        })?;
    let x = current.center().x;
    placements
        .iter()
        .enumerate()
        .filter(|(_, rect)| (rect.top() - row_top).abs() <= GRID_ROW_EPSILON)
        .min_by(|(_, left), (_, right)| {
            (left.center().x - x)
                .abs()
                .total_cmp(&(right.center().x - x).abs())
        })
        .map(|(position, _)| position)
}

pub(crate) fn thumbnail_cover_uv(
    source_size: Option<[u32; 2]>,
    target_size: egui::Vec2,
) -> egui::Rect {
    let Some([width, height]) = source_size.filter(|[width, height]| *width > 0 && *height > 0)
    else {
        return egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    };
    if target_size.x <= 0.0 || target_size.y <= 0.0 {
        return egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    }

    let source_aspect = width as f32 / height as f32;
    let target_aspect = target_size.x / target_size.y;
    if !source_aspect.is_finite() || !target_aspect.is_finite() {
        return egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    }

    if source_aspect > target_aspect {
        let visible = (target_aspect / source_aspect).clamp(0.0, 1.0);
        let inset = (1.0 - visible) * 0.5;
        egui::Rect::from_min_max(egui::pos2(inset, 0.0), egui::pos2(1.0 - inset, 1.0))
    } else if source_aspect < target_aspect {
        let visible = (source_aspect / target_aspect).clamp(0.0, 1.0);
        let inset = (1.0 - visible) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, inset), egui::pos2(1.0, 1.0 - inset))
    } else {
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0))
    }
}

/// A painted thumbnail.
pub(super) struct ThumbnailTile {
    pub(super) response: egui::Response,
    /// The badges painted so far, which the review badge joins.
    pub(super) badges: BadgeSlots,
}

/// Paints a thumbnail and its badges, with `focus_crops` the photo at 100%
/// where the camera focused once that has been read. The grid handles the
/// keyboard, so tiles take clicks but not keyboard focus.
pub(super) fn thumbnail_tile(
    ui: &mut Ui,
    entry: &LibraryEntry,
    rect: egui::Rect,
    selected: Option<bool>,
    focus_crops: bool,
) -> ThumbnailTile {
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("library-thumbnail-tile", &entry.asset.id)),
        Sense::CLICK,
    );
    response.widget_info(|| {
        let name = photo_name(&entry.asset.locator);
        match selected {
            Some(selected) => {
                egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, name)
            }
            None => egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name),
        }
    });
    let tile_rect = rect;
    let image_rect = tile_rect;
    let radius = thumbnail_radius(ui.ctx());
    let painter = ui.painter_at(tile_rect);
    let focus_crop = focus_crops
        .then(|| {
            let pixels_per_point = ui.ctx().pixels_per_point();
            entry
                .focus
                .crop_for_tile(image_rect.size(), pixels_per_point)
        })
        .flatten();
    if let Some((texture, uv)) = focus_crop {
        painter.add(
            egui::epaint::RectShape::filled(image_rect, radius, Color32::WHITE)
                .with_texture(texture, uv),
        );
    } else if let Some(texture) = &entry.texture {
        let uv = thumbnail_cover_uv(entry.thumbnail_size, image_rect.size());
        painter.add(
            egui::epaint::RectShape::filled(image_rect, radius, Color32::WHITE)
                .with_texture(texture.id(), uv),
        );
        // The thumbnail stays until the saved edits it lacks have rendered, or
        // the focus crop shown in its place has been read.
        if entry.edits == ThumbnailEdits::Rendering || focus_crops && entry.focus.crop_pending() {
            crate::ui::components::loading_wave::paint_loading_wave(ui, image_rect, radius);
        }
    } else {
        painter.rect_filled(image_rect, radius, ui.visuals().extreme_bg_color);
        crate::ui::components::loading_wave::paint_loading_wave(ui, image_rect, radius);
        painter.text(
            image_rect.center(),
            Align2::CENTER_CENTER,
            if entry.thumbnail_error.is_some() {
                tr("Retrying preview…")
            } else if entry.thumbnail_queued {
                tr("Loading preview…")
            } else {
                rendered_format_label(&entry.asset.display_name).unwrap_or("RAW")
            },
            FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
    }

    paint_label_strip(&painter, tile_rect, radius, entry.review().label);
    let mut badges = BadgeSlots::new(tile_rect);
    // Selecting shows the check on every tile, so no badge hides under it.
    if selected.is_some() {
        badges.reserve(thumbnail_check_rect(tile_rect));
    }
    let stale = entry.edits.is_stale();
    let edit_badge = EditBadge {
        edited: entry.asset.metadata.edited,
        stale,
    };
    paint_edit_badge(ui, &mut badges, edit_badge);
    paint_copy_badge(ui, &mut badges, entry.asset.virtual_copy());
    if entry.texture.is_some() {
        if let Some(label) = rendered_format_label(&entry.asset.display_name) {
            paint_format_badge(ui, &mut badges, label);
        }
    }
    paint_verdict_badge(ui, &mut badges, entry.focus.verdict());

    ThumbnailTile { response, badges }
}

/// The tile of `entry` at `rect` in a grid that shows tiles in `clip`, as a
/// photo opened from it leaves it; `None` while it shows no thumbnail.
pub(super) fn photo_tile(
    ctx: &egui::Context,
    entry: &LibraryEntry,
    rect: egui::Rect,
    clip: egui::Rect,
) -> Option<PhotoTile> {
    let texture = entry.texture.clone()?;
    let size = entry
        .thumbnail_size
        .unwrap_or_else(|| texture.size().map(|extent| extent as u32));
    Some(PhotoTile {
        rect,
        clip,
        radius: thumbnail_radius(ctx),
        thumbnail: Thumbnail { texture, size },
    })
}

/// Outlines a selected thumbnail and tints it, and rings the active one.
/// Painted over the hover details so both stay visible.
pub(super) fn paint_thumbnail_selection(ui: &Ui, rect: egui::Rect, selected: bool, active: bool) {
    let painter = ui.painter_at(rect);
    let accent = ui.visuals().selection.bg_fill;
    let radius = thumbnail_radius(ui.ctx());
    if selected {
        painter.rect_filled(rect, radius, accent.gamma_multiply(0.28));
        painter.rect_stroke(rect, radius, Stroke::new(3.0, accent), StrokeKind::Inside);
    }
    if active {
        let inset = if selected { 3.0 } else { 0.0 };
        painter.rect_stroke(
            rect.shrink(inset),
            radius,
            Stroke::new(2.0, ui.visuals().strong_text_color()),
            StrokeKind::Inside,
        );
    }
}

/// The format, with the rendered formats stacked under it, then the pixel
/// size when known.
pub(super) fn thumbnail_file_fields(
    asset: &LibraryAsset,
    stacked_formats: &[crate::pipeline::RenderedImageFormat],
) -> Vec<String> {
    let size = asset
        .metadata
        .dimensions_hint
        .map(|[width, height]| format!("{width} × {height}"));
    std::iter::once(format_field(asset, stacked_formats))
        .chain(size)
        .collect()
}

/// The format, with the rendered formats stacked under it.
pub(super) fn format_field(
    asset: &LibraryAsset,
    stacked_formats: &[crate::pipeline::RenderedImageFormat],
) -> String {
    let mut format = format_name(&asset.display_name);
    for stacked in stacked_formats {
        format.push_str(" + ");
        format.push_str(stacked.label());
    }
    format
}

/// [`capture_fields`] where the grid shows them.
pub(super) fn thumbnail_capture_fields(asset: &LibraryAsset) -> Vec<String> {
    if asset.shows_capture_settings() {
        capture_fields(&asset.metadata)
    } else {
        Vec::new()
    }
}

impl LibraryAssetMetadata {
    /// The setting's value, as Info shows it for the open photo; `None` when
    /// it is not known.
    pub(super) fn setting(&self, detail: CaptureDetail) -> Option<String> {
        match detail {
            CaptureDetail::Camera => self.camera.clone(),
            CaptureDetail::Lens => self.lens.clone(),
            CaptureDetail::Iso => format_iso(self.iso_speed),
            CaptureDetail::ShutterSpeed => format_shutter_speed(self.shutter_seconds),
            CaptureDetail::Aperture => format_aperture(self.aperture),
            CaptureDetail::FocalLength => format_focal_length(self.focal_length),
        }
    }
}

/// The known capture settings, most telling first: aperture, shutter speed,
/// ISO and focal length.
pub(super) fn capture_fields(metadata: &LibraryAssetMetadata) -> Vec<String> {
    [
        CaptureDetail::Aperture,
        CaptureDetail::ShutterSpeed,
        CaptureDetail::Iso,
        CaptureDetail::FocalLength,
    ]
    .into_iter()
    .filter_map(|detail| metadata.setting(detail))
    .collect()
}

// The select check in a thumbnail's top-left corner, in points.
/// The check's circle.
pub(super) const CHECK_EDGE: f32 = 24.0;
/// From the tile's edges to the check's circle.
const CHECK_INSET: f32 = 7.0;
/// The check's hit square.
pub(super) const CHECK_HIT_EDGE: f32 = 42.0;

/// The select check's circle on the thumbnail at `thumbnail_rect`.
fn thumbnail_check_rect(thumbnail_rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        thumbnail_rect.min + egui::Vec2::splat(CHECK_INSET),
        egui::Vec2::splat(CHECK_EDGE),
    )
}

/// The round check in a thumbnail's corner that adds it to the selection
/// or removes it, without opening the photo.
pub(super) fn thumbnail_check_circle(
    ui: &mut Ui,
    entry: &LibraryEntry,
    thumbnail_rect: egui::Rect,
    selected: bool,
) -> egui::Response {
    let edge = if moduwu_design::Metrics::of(ui.ctx()).touch_layout {
        48.0
    } else {
        CHECK_HIT_EDGE
    };
    let hit_rect = egui::Rect::from_min_size(
        thumbnail_rect.min,
        egui::vec2(
            edge.min(thumbnail_rect.width()),
            edge.min(thumbnail_rect.height()),
        ),
    );
    let response = ui
        .interact(
            hit_rect,
            ui.make_persistent_id(("library-thumbnail-check-circle", &entry.asset.id)),
            Sense::CLICK,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            true,
            selected,
            tr_fmt(
                "Select {display_name}",
                &[("display_name", &photo_name(&entry.asset.locator))],
            ),
        )
    });
    let radius = CHECK_EDGE * 0.5;
    let center = thumbnail_check_rect(thumbnail_rect).center();
    let painter = ui.painter_at(thumbnail_rect);
    let fill = if selected {
        ui.visuals().selection.bg_fill
    } else if response.hovered() {
        Color32::from_black_alpha(200)
    } else {
        Color32::from_black_alpha(130)
    };
    painter.circle(center, radius, fill, Stroke::new(1.5, Color32::WHITE));
    if selected || response.hovered() {
        let color = if selected {
            Color32::WHITE
        } else {
            Color32::from_white_alpha(170)
        };
        let icon = moduwu_design::Glyph::from(moduwu_design::Icon::Check);
        icon.paint(&painter, center, 14.0, color);
    }

    response.on_hover_text(if selected {
        tr("Deselect photo")
    } else {
        tr("Select photo")
    })
}
