use super::*;

/// Areas, in square points, of a mask's thumbnail in the Portrait strip,
/// a component's there (smaller, so they read as its parts) and a mask's in
/// the collapsed desktop list. Each takes the photo's ratio at that area
/// ([`thumbnail_size`]): 60×40 for a 3:2 photo, 40×60 for 2:3.
const STRIP_THUMBNAIL_AREA: f32 = 60.0 * 40.0;
const COMPONENT_THUMBNAIL_AREA: f32 = 44.0 * 30.0;
const COLLAPSED_THUMBNAIL_AREA: f32 = 42.0 * 30.0;
/// Width of the Portrait strip's Add, Subtract and Intersect tiles: narrow,
/// their glyph with a little room, so the strip's width goes to the cards.
/// Their height follows the component thumbnails.
const STRIP_TILE_WIDTH: f32 = 28.0;
/// The Portrait strip's height beyond its cards: the open mask's surface
/// around them and the strip's own margin.
const STRIP_CHROME: f32 = 14.0;
/// The glyph on a component thumbnail's top-left corner that shows how it
/// combines: its size, and how far its centre sits inside the corner.
const COMBINE_CORNER_GLYPH: f32 = 13.0;
const COMBINE_CORNER_INSET: f32 = 1.0;
/// A 2 point gap, then a 3 point ring, around a selected strip thumbnail.
const SELECTION_RING_OFFSET: f32 = 5.0;
const SELECTION_RING_WIDTH: f32 = 3.0;

impl Sidebar {
    /// Corner radius of a coverage thumbnail ([`Self::paint_mask_cover_thumbnail`]).
    pub(super) const COVER_RADIUS: f32 = 6.0;
    /// Height of a Portrait strip card for `photo`: a mask's thumbnail in
    /// the photo's ratio with room for the selection ring around it, so the
    /// strip is taller for a taller photo. Cards show no name; it is their
    /// tooltip and accessible label.
    pub(super) fn strip_card_height(photo: Option<(egui::TextureId, [u32; 2])>) -> f32 {
        thumbnail_size(photo, STRIP_THUMBNAIL_AREA).y + 2.0 * SELECTION_RING_OFFSET
    }

    /// The Portrait strip's tiles for `photo`, centred on the cards: New
    /// mask a square as tall as a mask's thumbnail, the combine buttons as
    /// tall as a component's and [`STRIP_TILE_WIDTH`] wide.
    pub(super) fn strip_tiles(
        photo: Option<(egui::TextureId, [u32; 2])>,
    ) -> super::kind_picker::StripTiles {
        let height = |area| thumbnail_size(photo, area).y;
        super::kind_picker::StripTiles {
            new_mask: egui::Vec2::splat(height(STRIP_THUMBNAIL_AREA)),
            combine: egui::vec2(STRIP_TILE_WIDTH, height(COMPONENT_THUMBNAIL_AREA)),
            card_height: Self::strip_card_height(photo),
        }
    }

    /// Height of the Portrait strip over the photo: its cards, the open
    /// mask's surface around them and its margin. It is taller for a
    /// taller photo.
    pub(crate) fn portrait_mask_strip_height(app: &CalibRawApp) -> f32 {
        Self::strip_card_height(Self::mask_photo(app)) + STRIP_CHROME
    }

    /// The photo the mask thumbnails show, and its size in pixels.
    pub(super) fn mask_photo(app: &CalibRawApp) -> Option<(egui::TextureId, [u32; 2])> {
        app.preview_base_pipeline().map(|preview| {
            (
                preview.texture(),
                [preview.gpu().width, preview.gpu().height],
            )
        })
    }

    pub(super) fn refresh_mask_thumbnails(ui: &mut Ui, app: &mut CalibRawApp) {
        let selected_mask = app.masks.stack.selected_mask;
        // The selected mask's thumbnail is sharper, so a new selection
        // redraws the mask thumbnails.
        let group_cache_valid = app.masks.thumbnail_revision == app.masks.overlay_revision
            && app.masks.thumbnail_group_textures.len() == app.masks.stack.masks.len()
            && app.masks.thumbnail_component_mask == selected_mask;
        let component_len = selected_mask
            .and_then(|index| app.masks.stack.masks.get(index))
            .map_or(0, |mask| mask.components.len());
        let component_cache_valid = group_cache_valid
            && app.masks.thumbnail_component_mask == selected_mask
            && app.masks.thumbnail_component_textures.len() == component_len;
        if group_cache_valid && component_cache_valid {
            return;
        }

        // Tiny thumbnails can still scan full-resolution AI masks for feathering.
        // Keep the existing cards while drawing/dragging; the revision remains
        // stale so they refresh as soon as the pointer is released.
        if app.masks.interaction_dirty_layer.is_some()
            && ui.input(|input| input.pointer.any_down())
            && app.masks.thumbnail_group_textures.len() == app.masks.stack.masks.len()
            && app.masks.thumbnail_component_mask == selected_mask
            && app.masks.thumbnail_component_textures.len() == component_len
        {
            return;
        }

        let (image_width, image_height) = app
            .develop
            .preview_raw
            .as_ref()
            .map(|raw| (raw.width, raw.height))
            .unwrap_or((1, 1));
        let edge = Self::MASK_THUMBNAIL_EDGE;
        let (thumbnail_width, thumbnail_height) =
            Self::thumbnail_fit_size(image_width, image_height, edge);

        if !group_cache_valid {
            let images: Vec<_> = (0..app.masks.stack.masks.len())
                .map(|index| {
                    let edge = if selected_mask == Some(index) {
                        Self::SELECTED_MASK_THUMBNAIL_EDGE
                    } else {
                        edge
                    };
                    let (width, height) = Self::thumbnail_fit_size(image_width, image_height, edge);
                    let gray = app.masks.stack.rasterize_layer(
                        index,
                        width,
                        height,
                        image_width,
                        image_height,
                    );
                    Self::coverage_thumbnail_image(gray, width, height, edge)
                })
                .collect();
            Self::update_thumbnail_textures(
                ui,
                &mut app.masks.thumbnail_group_textures,
                images,
                "mask-group-thumbnail",
            );
        }

        if !component_cache_valid {
            let images: Vec<_> = selected_mask
                .and_then(|mask_index| {
                    app.masks
                        .stack
                        .masks
                        .get(mask_index)
                        .map(|mask| (mask_index, mask))
                })
                .map(|(mask_index, mask)| {
                    (0..mask.components.len())
                        .map(|component_index| {
                            let gray = app.masks.stack.rasterize_component_layer(
                                mask_index,
                                component_index,
                                thumbnail_width,
                                thumbnail_height,
                                image_width,
                                image_height,
                            );
                            Self::coverage_thumbnail_image(
                                gray,
                                thumbnail_width,
                                thumbnail_height,
                                edge,
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            Self::update_thumbnail_textures(
                ui,
                &mut app.masks.thumbnail_component_textures,
                images,
                "mask-component-thumbnail",
            );
        }

        app.masks.thumbnail_revision = app.masks.overlay_revision;
        app.masks.thumbnail_component_mask = selected_mask;
    }

    fn thumbnail_fit_size(image_width: u32, image_height: u32, edge: u32) -> (u32, u32) {
        let image_width = image_width.max(1);
        let image_height = image_height.max(1);
        if image_width >= image_height {
            let height = ((edge as f64 * image_height as f64 / image_width as f64).round() as u32)
                .clamp(1, edge);
            (edge, height)
        } else {
            let width = ((edge as f64 * image_width as f64 / image_height as f64).round() as u32)
                .clamp(1, edge);
            (width, edge)
        }
    }

    fn coverage_thumbnail_image(
        gray: Vec<u8>,
        width: u32,
        height: u32,
        edge: u32,
    ) -> egui::ColorImage {
        let width = width.min(edge) as usize;
        let height = height.min(edge) as usize;
        let edge = edge as usize;
        let mut square = vec![0_u8; edge * edge];
        let offset_x = (edge - width) / 2;
        let offset_y = (edge - height) / 2;

        for row in 0..height {
            let source_start = row * width;
            let source_end = (source_start + width).min(gray.len());
            let copied = source_end.saturating_sub(source_start);
            if copied == 0 {
                break;
            }
            let destination_start = (offset_y + row) * edge + offset_x;
            square[destination_start..destination_start + copied]
                .copy_from_slice(&gray[source_start..source_end]);
        }

        egui::ColorImage::new(
            [edge, edge],
            square
                .into_iter()
                .map(egui::Color32::from_white_alpha)
                .collect(),
        )
    }

    fn update_thumbnail_textures(
        ui: &mut Ui,
        textures: &mut Vec<egui::TextureHandle>,
        images: Vec<egui::ColorImage>,
        prefix: &str,
    ) {
        let desired_len = images.len();
        for (index, image) in images.into_iter().enumerate() {
            if let Some(texture) = textures.get_mut(index) {
                texture.set(image, egui::TextureOptions::LINEAR);
            } else {
                textures.push(ui.ctx().load_texture(
                    format!("{prefix}-{index}"),
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        textures.truncate(desired_len);
    }

    /// A mask in the Portrait strip: its coverage thumbnail in the photo's
    /// ratio, ringed in the selection colour while `selected`. The
    /// card is as wide as its thumbnail. Its name is the tooltip.
    pub(super) fn mask_thumbnail_card(
        ui: &mut Ui,
        photo: Option<(egui::TextureId, [u32; 2])>,
        texture: Option<&egui::TextureHandle>,
        label: &str,
        selected: bool,
        enabled: bool,
        tint: egui::Color32,
    ) -> egui::Response {
        let thumbnail = thumbnail_size(photo, STRIP_THUMBNAIL_AREA);
        let size = egui::vec2(
            thumbnail.x + 2.0 * SELECTION_RING_OFFSET,
            Self::strip_card_height(photo),
        );
        let (rect, response) = ui.allocate_exact_size(size, super::list::mask_selection_sense(ui));
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                label,
            )
        });
        if ui.is_rect_visible(rect) {
            let image = egui::Rect::from_center_size(rect.center(), thumbnail);
            Self::paint_mask_cover_thumbnail(
                ui.painter(),
                image,
                photo,
                texture,
                enabled,
                tint,
                Self::COVER_RADIUS,
            );
            if selected || response.has_focus() {
                paint_selection_ring(ui, image);
            }
        }
        response.on_hover_text(label)
    }

    /// A component of the open mask in the Portrait strip: its coverage
    /// thumbnail, which `thumbnail` paints, ringed in the selection colour
    /// while `selected`. The card is as wide as the thumbnail, which takes
    /// `photo`'s ratio, as the mask's does. A component after the first shows how
    /// it `combine`s on the thumbnail's top-left corner.
    /// Its name is the tooltip; `thumbnail` dims it while the component is
    /// off. Its menu is in the Mask tab.
    pub(super) fn component_thumbnail_card(
        ui: &mut Ui,
        label: &str,
        photo: Option<(egui::TextureId, [u32; 2])>,
        combine: Option<MaskCombineMode>,
        selected: bool,
        enabled: bool,
        thumbnail: impl FnOnce(&egui::Painter, egui::Rect),
    ) -> egui::Response {
        let image_size = thumbnail_size(photo, COMPONENT_THUMBNAIL_AREA);
        let size = egui::vec2(
            image_size.x + 2.0 * SELECTION_RING_OFFSET,
            Self::strip_card_height(photo),
        );
        let (rect, response) = ui.allocate_exact_size(size, super::list::mask_selection_sense(ui));
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                label,
            )
        });
        if ui.is_rect_visible(rect) {
            let image = egui::Rect::from_center_size(rect.center(), image_size);
            thumbnail(ui.painter(), image);
            if selected || response.has_focus() {
                paint_selection_ring(ui, image);
            }
            // Over the ring, which passes the corner.
            if let Some(combine) = combine {
                paint_combine_corner(ui, image, combine, enabled);
            }
        }
        response.on_hover_text(label)
    }

    /// A mask's coverage over the photo: the whole photo fitted inside
    /// `rect` with corners rounded by `radius`, and the coverage over it in
    /// `tint`. Small thumbnails take the photo's shape ([`thumbnail_size`]),
    /// so it fills them; the open mask's preview may leave bars beside it.
    /// Nothing is cropped, so a vertical photo shows whole. The coverage
    /// texture is the photo's shape letterboxed in a square
    /// ([`Self::coverage_thumbnail_image`]). Returns where the photo shows.
    pub(super) fn paint_mask_cover_thumbnail(
        painter: &egui::Painter,
        rect: egui::Rect,
        photo: Option<(egui::TextureId, [u32; 2])>,
        coverage: Option<&egui::TextureHandle>,
        enabled: bool,
        tint: egui::Color32,
        radius: f32,
    ) -> egui::Rect {
        use eframe::egui::epaint::RectShape;
        use eframe::egui::{pos2, vec2, Color32, Rect};
        let [width, height] = photo.map_or([1, 1], |(_, size)| size);
        let image = match photo {
            Some(_) => fit_rect(rect, width.max(1) as f32 / height.max(1) as f32),
            None => rect,
        };
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        // A placeholder where there is no photo yet. Under a photo it would
        // show as a dark rim along the photo's anti-aliased edge.
        if photo.is_none() {
            painter.rect_filled(image, radius, Color32::from_gray(24));
        }
        if let Some((texture, _)) = photo {
            let shade = Color32::from_gray(if enabled { 210 } else { 90 });
            painter.add(RectShape::filled(image, radius, shade).with_texture(texture, whole));
        }
        if let Some(coverage) = coverage {
            // Thumbnails differ in size; each is a square.
            let [texture_edge, _] = coverage.size();
            let texture_edge = texture_edge as u32;
            let edge = texture_edge as f32;
            let (fit_width, fit_height) = Self::thumbnail_fit_size(width, height, texture_edge);
            let uv = Rect::from_min_size(
                pos2(
                    (edge - fit_width as f32) * 0.5 / edge,
                    (edge - fit_height as f32) * 0.5 / edge,
                ),
                vec2(fit_width as f32 / edge, fit_height as f32 / edge),
            );
            let strength = if enabled { 0.6 } else { 0.25 };
            painter.add(
                RectShape::filled(image, radius, tint.gamma_multiply(strength))
                    .with_texture(coverage.id(), uv),
            );
        }
        image
    }

    /// A mask in the collapsed list: its coverage thumbnail, ringed in the
    /// selection colour while `selected`. The name shows on hover.
    pub(super) fn collapsed_mask_thumbnail(
        ui: &mut Ui,
        photo: Option<(egui::TextureId, [u32; 2])>,
        coverage: Option<&egui::TextureHandle>,
        name: &str,
        selected: bool,
        enabled: bool,
        tint: egui::Color32,
    ) -> egui::Response {
        use eframe::egui::{Stroke, StrokeKind};
        const SLOT_HEIGHT: f32 = 40.0;
        let thumbnail = thumbnail_size(photo, COLLAPSED_THUMBNAIL_AREA);
        let (slot, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(thumbnail.x), SLOT_HEIGHT),
            super::list::mask_selection_sense(ui),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                name,
            )
        });
        if ui.is_rect_visible(slot) {
            let rect = egui::Rect::from_center_size(slot.center(), thumbnail);
            Self::paint_mask_cover_thumbnail(
                ui.painter(),
                rect,
                photo,
                coverage,
                enabled,
                tint,
                Self::COVER_RADIUS,
            );
            let painter = ui.painter();
            if selected || response.has_focus() {
                painter.rect_stroke(
                    rect.expand(5.0),
                    11.0,
                    Stroke::new(3.0, moduwu_design::selection_outline(ui.visuals())),
                    StrokeKind::Inside,
                );
            } else {
                painter.rect_stroke(
                    rect.expand(1.0),
                    7.0,
                    Stroke::new(1.0, egui::Color32::from_white_alpha(60)),
                    StrokeKind::Outside,
                );
            }
        }
        response.on_hover_text(name)
    }
}

/// A coverage thumbnail of `area` square points in `photo`'s ratio, so a
/// photo of any shape shows whole and as large as any other: 60×40 for a
/// 3:2 photo at 2,400, 40×60 for 2:3, 49×49 for 1:1. A photo narrower than
/// 2:5 or wider than 5:2 is fitted into that ratio with bars beside it.
pub(super) fn thumbnail_size(photo: Option<(egui::TextureId, [u32; 2])>, area: f32) -> egui::Vec2 {
    let aspect = photo.map_or(1.5, |(_, [width, height])| {
        (width.max(1) as f32 / height.max(1) as f32).clamp(0.4, 2.5)
    });
    egui::vec2((area * aspect).sqrt(), (area / aspect).sqrt())
}

/// How a component combines, as the mode's glyph in its colour on the
/// top-left corner of its thumbnail `image`, centred on the corner so it
/// covers only a little of the photo.
pub(super) fn paint_combine_corner(
    ui: &Ui,
    image: egui::Rect,
    combine: MaskCombineMode,
    enabled: bool,
) {
    paint_combine_glyph(
        ui.painter(),
        ui.visuals(),
        image.min + egui::Vec2::splat(COMBINE_CORNER_INSET),
        COMBINE_CORNER_GLYPH,
        combine,
        enabled,
    );
}

/// The largest rect of `aspect` (width over height) centred in `rect`.
fn fit_rect(rect: egui::Rect, aspect: f32) -> egui::Rect {
    let aspect = aspect.max(f32::EPSILON);
    let size = if rect.width() > rect.height() * aspect {
        egui::vec2(rect.height() * aspect, rect.height())
    } else {
        egui::vec2(rect.width(), rect.width() / aspect)
    };
    egui::Rect::from_center_size(rect.center(), size)
}

/// The selection ring around a strip card's thumbnail `image`, whose
/// corners are rounded like every coverage thumbnail's.
fn paint_selection_ring(ui: &Ui, image: egui::Rect) {
    ui.painter().rect_stroke(
        image.expand(SELECTION_RING_OFFSET),
        Sidebar::COVER_RADIUS + SELECTION_RING_OFFSET,
        egui::Stroke::new(
            SELECTION_RING_WIDTH,
            moduwu_design::selection_outline(ui.visuals()),
        ),
        egui::StrokeKind::Inside,
    );
}
