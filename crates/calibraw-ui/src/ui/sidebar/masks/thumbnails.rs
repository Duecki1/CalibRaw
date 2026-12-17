use super::*;

/// Heights of a mask's and a component's thumbnail in the sheet's mask
/// selector for photos of [`STRIP_FULL_DEPTH_ASPECT`] or narrower, the tallest
/// they get. A wider photo's are lower ([`selector_depths`]), so its
/// thumbnails cover about the same area: a 2:3 photo's are 40×60 and 29×44, a
/// 3:2 photo's 60×40 and 44×29.
const STRIP_THUMBNAIL_DEPTH: f32 = 60.0;
const COMPONENT_THUMBNAIL_DEPTH: f32 = 44.0;
const STRIP_FULL_DEPTH_ASPECT: f32 = 2.0 / 3.0;
/// Widths of the same in the side strip. Their heights follow the photo's
/// ratio: a 3:2 photo's are 48×32 and 36×24, a 2:3 photo's 48×72 and 36×54.
const SIDE_THUMBNAIL_DEPTH: f32 = 48.0;
const SIDE_COMPONENT_THUMBNAIL_DEPTH: f32 = 36.0;
/// Width of New mask at the start of the selector, and of Add and of Subtract
/// and Intersect stacked at its right, after the open mask's components.
const STRIP_COMBINE_EXTENT: f32 = 36.0;
/// Height of each of the three in the side strip, where they stack across
/// the cards' width.
const SIDE_COMBINE_EXTENT: f32 = 30.0;
/// Height of New mask's tile in the side strip, across the cards' width.
const SIDE_NEW_MASK_HEIGHT: f32 = 36.0;
/// The shortest a card is along a strip on touch layouts, where a vertical
/// photo's thumbnails would make narrow targets.
const TOUCH_CARD_ALONG: f32 = 40.0;
/// The glyph on a component thumbnail's top-left corner that shows how it
/// combines: its size, and how far its centre sits inside the corner.
const COMBINE_CORNER_GLYPH: f32 = 12.0;
const COMBINE_CORNER_INSET: f32 = 3.0;
/// Diameter of the opaque disc behind that glyph.
const COMBINE_CORNER_DISC: f32 = 18.0;
/// A 2 point gap, then a 3 point ring, around a selected strip thumbnail.
const SELECTION_RING_OFFSET: f32 = 5.0;
const SELECTION_RING_WIDTH: f32 = 3.0;

impl Sidebar {
    /// Corner radius of a coverage thumbnail ([`Self::paint_mask_cover_thumbnail`]).
    pub(super) const COVER_RADIUS: f32 = 6.0;
    /// Width of a side strip card: a mask's thumbnail with room for the
    /// selection ring around it, as a mask selector card is high. Cards show
    /// no name; it is their tooltip and accessible label.
    pub(in crate::ui::sidebar) const SIDE_STRIP_CARD_DEPTH: f32 =
        SIDE_THUMBNAIL_DEPTH + 2.0 * SELECTION_RING_OFFSET;

    /// The mask selector's height in points: its cards and a point above and
    /// below them. It follows the shape of the photo.
    pub(in crate::ui::sidebar) fn mask_selector_height(app: &CalibRawApp) -> f32 {
        let [mask, _] = selector_depths(Self::mask_photo(app));
        mask + 2.0 * SELECTION_RING_OFFSET + 2.0
    }

    /// The tiles of a mask strip of `photo` running `orientation`. In the mask
    /// selector New mask is as wide as Add and as tall as a mask's thumbnail;
    /// in the side strip it is as wide as one and short. The side strip's
    /// pickers open left of it where `pickers_left`.
    pub(super) fn strip_tiles(
        ctx: &egui::Context,
        orientation: MaskStripOrientation,
        photo: Option<(egui::TextureId, [u32; 2])>,
        pickers_left: bool,
    ) -> super::kind_picker::StripTiles {
        let [thumbnail, component_thumbnail] = selector_depths(photo);
        let touch = moduwu_design::Metrics::of(ctx).touch_layout;
        let min_along = if touch { TOUCH_CARD_ALONG } else { 0.0 };
        match orientation {
            MaskStripOrientation::Horizontal => super::kind_picker::StripTiles {
                orientation,
                thumbnail,
                component_thumbnail,
                new_mask: egui::vec2(STRIP_COMBINE_EXTENT, thumbnail),
                combine_extent: STRIP_COMBINE_EXTENT,
                card_depth: thumbnail + 2.0 * SELECTION_RING_OFFSET,
                min_along,
                pickers_left,
            },
            MaskStripOrientation::Vertical => super::kind_picker::StripTiles {
                orientation,
                thumbnail: SIDE_THUMBNAIL_DEPTH,
                component_thumbnail: SIDE_COMPONENT_THUMBNAIL_DEPTH,
                new_mask: egui::vec2(SIDE_THUMBNAIL_DEPTH, SIDE_NEW_MASK_HEIGHT.max(min_along)),
                combine_extent: SIDE_COMBINE_EXTENT,
                card_depth: Self::SIDE_STRIP_CARD_DEPTH,
                min_along,
                pickers_left,
            },
        }
    }

    /// The photo the mask thumbnails show, and its size in pixels.
    pub(super) fn mask_photo(app: &CalibRawApp) -> Option<(egui::TextureId, [u32; 2])> {
        app.preview_base_pipeline()
            .map(|preview| (preview.texture(), preview.size()))
    }

    pub(super) fn refresh_mask_thumbnails(ui: &mut Ui, app: &mut CalibRawApp) {
        let selected_mask = app.masks.stack.selected_mask;
        let group_cache_valid = app.masks.thumbnail_revision == app.masks.overlay_revision
            && app.masks.thumbnail_group_textures.len() == app.masks.stack.masks.len();
        let component_len = selected_mask
            .and_then(|index| app.masks.stack.masks.get(index))
            .map_or(0, |mask| mask.components.len());
        // The component thumbnails are the selected mask's.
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
                    let gray = app.masks.stack.rasterize_layer(
                        index,
                        thumbnail_width,
                        thumbnail_height,
                        image_width,
                        image_height,
                    );
                    Self::coverage_thumbnail_image(gray, thumbnail_width, thumbnail_height, edge)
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

    /// A mask in a mask strip (`strip`): its coverage thumbnail in the
    /// photo's ratio, ringed in the selection colour while `selected`. The
    /// card is as long as its thumbnail along the strip. Its name is the
    /// tooltip.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn mask_thumbnail_card(
        ui: &mut Ui,
        strip: super::kind_picker::StripTiles,
        photo: Option<(egui::TextureId, [u32; 2])>,
        texture: Option<&egui::TextureHandle>,
        label: &str,
        selected: bool,
        enabled: bool,
        tint: egui::Color32,
    ) -> egui::Response {
        let thumbnail = strip_thumbnail_size(photo, strip.thumbnail, strip.orientation);
        let size = strip_card_size(strip, thumbnail);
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

    /// A component of the open mask in a mask strip (`strip`): its coverage
    /// thumbnail, which `thumbnail` paints, ringed in the selection colour
    /// while `selected`. The card is as long as the thumbnail along the
    /// strip, which takes `photo`'s ratio, as the mask's does. A component
    /// after the first shows how it `combine`s on the thumbnail's top-left
    /// corner. Its name is the tooltip; `thumbnail` dims it while the
    /// component is off. Its menu is in the Mask tab.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn component_thumbnail_card(
        ui: &mut Ui,
        strip: super::kind_picker::StripTiles,
        label: &str,
        photo: Option<(egui::TextureId, [u32; 2])>,
        combine: Option<MaskCombineMode>,
        selected: bool,
        enabled: bool,
        thumbnail: impl FnOnce(&egui::Painter, egui::Rect),
    ) -> egui::Response {
        let image_size = strip_thumbnail_size(photo, strip.component_thumbnail, strip.orientation);
        let size = strip_card_size(strip, image_size);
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
    /// `tint`. Thumbnails take the photo's shape ([`thumbnail_size`]), so it
    /// fills them. Nothing is cropped, so a vertical photo shows whole. The
    /// coverage texture is the photo's shape letterboxed in a square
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
}

/// A coverage thumbnail of `area` square points in `photo`'s ratio, so a
/// photo of any shape shows whole and as large as any other: 60×40 for a
/// 3:2 photo at 2,400, 40×60 for 2:3, 49×49 for 1:1.
pub(super) fn thumbnail_size(photo: Option<(egui::TextureId, [u32; 2])>, area: f32) -> egui::Vec2 {
    let aspect = thumbnail_aspect(photo);
    egui::vec2((area * aspect).sqrt(), (area / aspect).sqrt())
}

/// A thumbnail `depth` points across a mask strip running `orientation`,
/// in `photo`'s ratio: that tall in the mask selector, that wide in the side
/// strip.
pub(super) fn strip_thumbnail_size(
    photo: Option<(egui::TextureId, [u32; 2])>,
    depth: f32,
    orientation: MaskStripOrientation,
) -> egui::Vec2 {
    let aspect = thumbnail_aspect(photo);
    match orientation {
        MaskStripOrientation::Horizontal => egui::vec2(depth * aspect, depth),
        MaskStripOrientation::Vertical => egui::vec2(depth, depth / aspect),
    }
}

/// The heights of a mask's and a component's thumbnail in the mask selector:
/// full up to [`STRIP_FULL_DEPTH_ASPECT`], and beyond it lowered as the
/// photo widens, keeping the thumbnail's area.
fn selector_depths(photo: Option<(egui::TextureId, [u32; 2])>) -> [f32; 2] {
    let scale = (STRIP_FULL_DEPTH_ASPECT / thumbnail_aspect(photo))
        .sqrt()
        .min(1.0);
    [STRIP_THUMBNAIL_DEPTH, COMPONENT_THUMBNAIL_DEPTH].map(|depth| (depth * scale).round())
}

/// A strip card around `thumbnail`: room for the selection ring along the
/// strip, and as deep across it as every card.
pub(super) fn strip_card_size(
    strip: super::kind_picker::StripTiles,
    thumbnail: egui::Vec2,
) -> egui::Vec2 {
    strip.card((strip.along(thumbnail) + 2.0 * SELECTION_RING_OFFSET).max(strip.min_along))
}

/// `photo`'s ratio (width over height) as thumbnails take it: between 2:5
/// and 5:2, beyond which they fit the photo with bars.
fn thumbnail_aspect(photo: Option<(egui::TextureId, [u32; 2])>) -> f32 {
    photo.map_or(1.5, |(_, [width, height])| {
        (width.max(1) as f32 / height.max(1) as f32).clamp(0.4, 2.5)
    })
}

/// How a component combines, as the mode's glyph in its colour on an
/// opaque disc of the panel colour, on the top-left corner of its thumbnail
/// `image`, so it reads over any photo and covers only a corner of it.
pub(super) fn paint_combine_corner(
    ui: &Ui,
    image: egui::Rect,
    combine: MaskCombineMode,
    enabled: bool,
) {
    // On whole pixels, so the glyph sits exactly in the middle of the disc.
    let disc = moduwu_design::pixel_box(
        egui::Rect::from_center_size(
            image.min + egui::Vec2::splat(COMBINE_CORNER_INSET),
            egui::Vec2::splat(COMBINE_CORNER_DISC),
        ),
        ui.pixels_per_point(),
    );
    ui.painter().circle_filled(
        disc.center(),
        disc.width() * 0.5,
        ui.visuals().panel_fill.to_opaque(),
    );
    paint_combine_glyph(
        ui.painter(),
        ui.visuals(),
        moduwu_design::GlyphPlace::In(disc),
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
