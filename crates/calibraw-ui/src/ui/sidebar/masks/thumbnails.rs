use super::*;

/// A Portrait strip card's thumbnail size and the card's height.
const STRIP_THUMBNAIL: egui::Vec2 = egui::vec2(60.0, 40.0);
const STRIP_CARD_HEIGHT: f32 = 66.0;

impl Sidebar {
    /// Corner radius of a coverage thumbnail ([`Self::paint_mask_cover_thumbnail`]).
    pub(super) const COVER_RADIUS: f32 = 6.0;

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

    /// A mask in the Portrait strip: its coverage thumbnail over its name,
    /// ringed in the selection colour while `selected`.
    pub(super) fn mask_thumbnail_card(
        ui: &mut Ui,
        photo: Option<(egui::TextureId, [u32; 2])>,
        texture: Option<&egui::TextureHandle>,
        label: &str,
        selected: bool,
        enabled: bool,
        tint: egui::Color32,
    ) -> egui::Response {
        use eframe::egui::{Stroke, StrokeKind};
        let size = egui::vec2(super::list::THUMBNAIL_TARGET, STRIP_CARD_HEIGHT);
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
            let image = egui::Rect::from_min_size(
                egui::pos2(rect.center().x - STRIP_THUMBNAIL.x * 0.5, rect.top() + 6.0),
                STRIP_THUMBNAIL,
            );
            Self::paint_mask_cover_thumbnail(ui.painter(), image, photo, texture, enabled, tint);
            let text = egui::WidgetText::from(egui::RichText::new(label).size(11.0)).into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                rect.width() - 2.0,
                egui::TextStyle::Small,
            );
            let color = if enabled {
                ui.visuals().text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            let painter = ui.painter();
            painter.galley(
                egui::pos2(rect.center().x - text.size().x * 0.5, image.bottom() + 5.0),
                text,
                color,
            );
            if selected || response.has_focus() {
                // A 2 point gap, then a 3 point ring.
                painter.rect_stroke(
                    image.expand(5.0),
                    11.0,
                    Stroke::new(3.0, moduwu_design::selection_outline(ui.visuals())),
                    StrokeKind::Inside,
                );
            }
        }
        response.on_hover_text(label)
    }

    /// A mask's coverage over the photo, filling `rect` with rounded corners
    /// (the photo cropped to `rect`'s shape) and the coverage in `tint`.
    /// The coverage texture is the photo's shape letterboxed in a square
    /// ([`Self::coverage_thumbnail_image`]), so it takes the same crop of
    /// the photo's part of the square.
    pub(super) fn paint_mask_cover_thumbnail(
        painter: &egui::Painter,
        rect: egui::Rect,
        photo: Option<(egui::TextureId, [u32; 2])>,
        coverage: Option<&egui::TextureHandle>,
        enabled: bool,
        tint: egui::Color32,
    ) {
        use eframe::egui::epaint::RectShape;
        use eframe::egui::{pos2, vec2, Color32, Rect};
        const RADIUS: f32 = Sidebar::COVER_RADIUS;
        painter.rect_filled(rect, RADIUS, Color32::from_gray(24));
        let [width, height] = photo.map_or([1, 1], |(_, size)| size);
        let photo_aspect = width.max(1) as f32 / height.max(1) as f32;
        let rect_aspect = rect.width() / rect.height().max(1.0);
        let crop = if photo_aspect > rect_aspect {
            let fraction = rect_aspect / photo_aspect;
            Rect::from_min_max(
                pos2((1.0 - fraction) * 0.5, 0.0),
                pos2((1.0 + fraction) * 0.5, 1.0),
            )
        } else {
            let fraction = photo_aspect / rect_aspect;
            Rect::from_min_max(
                pos2(0.0, (1.0 - fraction) * 0.5),
                pos2(1.0, (1.0 + fraction) * 0.5),
            )
        };
        if let Some((texture, _)) = photo {
            let shade = Color32::from_gray(if enabled { 210 } else { 90 });
            painter.add(RectShape::filled(rect, RADIUS, shade).with_texture(texture, crop));
        }
        if let Some(coverage) = coverage {
            // Thumbnails differ in size; each is a square.
            let [texture_edge, _] = coverage.size();
            let texture_edge = texture_edge as u32;
            let edge = texture_edge as f32;
            let (fit_width, fit_height) = Self::thumbnail_fit_size(width, height, texture_edge);
            let region = Rect::from_min_size(
                pos2(
                    (edge - fit_width as f32) * 0.5 / edge,
                    (edge - fit_height as f32) * 0.5 / edge,
                ),
                vec2(fit_width as f32 / edge, fit_height as f32 / edge),
            );
            let uv = Rect::from_min_max(
                region.lerp_inside(crop.min.to_vec2()),
                region.lerp_inside(crop.max.to_vec2()),
            );
            let strength = if enabled { 0.6 } else { 0.25 };
            painter.add(
                RectShape::filled(rect, RADIUS, tint.gamma_multiply(strength))
                    .with_texture(coverage.id(), uv),
            );
        }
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
        const THUMBNAIL: egui::Vec2 = egui::vec2(42.0, 30.0);
        const SLOT_HEIGHT: f32 = 40.0;
        let (slot, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(THUMBNAIL.x), SLOT_HEIGHT),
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
        let rect = egui::Rect::from_center_size(slot.center(), THUMBNAIL);
        if ui.is_rect_visible(slot) {
            Self::paint_mask_cover_thumbnail(ui.painter(), rect, photo, coverage, enabled, tint);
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
