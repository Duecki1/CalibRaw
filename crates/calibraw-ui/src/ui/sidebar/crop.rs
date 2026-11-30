use super::*;
use crate::app::{AutoGeometry, CropTool};
use crate::i18n::tr;
use crate::pipeline::{CropAspectRatio, GeometryTransform, PerspectiveCorrection};
use egui_phosphor::regular;

impl Sidebar {
    pub(super) fn reset_crop(app: &mut CalibRawApp) {
        app.develop.geometry = GeometryTransform::default();
        app.develop_ui.crop_constraint_reference = Some(app.develop.geometry.crop);
        app.develop_ui.set_crop_tool(CropTool::Crop);
        app.develop_ui.perspective_guides.clear();
        app.note_geometry_changed();
    }

    /// The crop panel. The portrait layout picks the ratio in the context bar
    /// ([`Self::show_crop_aspect_bar`]), so its card only holds a custom
    /// ratio's terms.
    pub(super) fn show_crop(ui: &mut Ui, app: &mut CalibRawApp, layout: ScreenLayout) {
        let source_dimensions = app.source_dimensions().unwrap_or((1, 1));

        let before = app.develop.geometry;
        if app.develop_ui.crop_constraint_reference.is_none() {
            app.develop_ui.crop_constraint_reference = Some(app.develop.geometry.crop);
        }
        match layout {
            ScreenLayout::Horizontal => {
                moduwu_design::section_card(ui, tr("Aspect ratio"), |ui| {
                    Self::edit_aspect_ratio(app, |ratio, crop_is_portrait| {
                        Self::show_aspect_tiles(ui, ratio, crop_is_portrait);
                        Self::show_aspect_orientation(ui, ratio);
                        Self::show_custom_aspect_terms(ui, ratio);
                    });
                });
            }
            ScreenLayout::Vertical => {
                moduwu_design::section_card(ui, tr("Aspect ratio"), |ui| {
                    Self::edit_aspect_ratio(app, |ratio, crop_is_portrait| {
                        if moduwu_design::segmented_button(
                            ui,
                            tr("Custom"),
                            AspectChoice::of(*ratio) == AspectChoice::Custom,
                            ui.available_width(),
                        )
                        .clicked()
                        {
                            *ratio = AspectChoice::Custom.pick(*ratio, crop_is_portrait);
                        }
                        Self::show_aspect_orientation(ui, ratio);
                        Self::show_custom_aspect_terms(ui, ratio);
                    });
                });
            }
        }
        moduwu_design::section_card(ui, tr("Straighten"), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(app.auto_geometry_available(), |ui| {
                        moduwu_design::secondary_button(ui, format!("{}  {}", regular::SPARKLE, tr("Auto")))
                            .on_hover_text(tr("Auto straighten: level the image using its horizon and vertical edges"))
                    })
                    .inner
                    .clicked()
                {
                    app.develop_ui.set_crop_tool(CropTool::Crop);
                    app.start_auto_geometry(AutoGeometry::Straighten);
                }
                let straightening = app.develop_ui.crop_tool == CropTool::Straighten;
                let straighten_tooltip = if straightening {
                    tr("Cancel straighten line")
                } else {
                    tr("Draw straighten line: drag along a horizon or vertical edge in the preview to level it")
                };
                let label = format!("{}  {}", regular::PEN_NIB, tr("Draw line"));
                if moduwu_design::toggle_button(ui, label, straightening)
                    .on_hover_text(straighten_tooltip).clicked()
                {
                    app.develop_ui.set_crop_tool(if straightening {
                        CropTool::Crop
                    } else {
                        CropTool::Straighten
                    });
                }
            });
            AdjustmentSlider::new(
                tr("Angle"),
                &mut app.develop.geometry.rotation_degrees,
                -GeometryTransform::MAX_ROTATION_DEGREES..=GeometryTransform::MAX_ROTATION_DEGREES,
            )
            .id_salt("Straighten")
            .decimals(1)
            .step(0.1)
            .suffix("°")
            .show(ui);
        });
        moduwu_design::section_card(ui, tr("Rotate & flip"), |ui| {
            let size = egui::Vec2::splat(moduwu_design::Metrics::of(ui.ctx()).control_height);
            ui.horizontal_wrapped(|ui| {
                if moduwu_design::icon_button(
                    ui,
                    regular::ARROW_COUNTER_CLOCKWISE,
                    size,
                    tr("Rotate 90° counter-clockwise"),
                )
                .clicked()
                {
                    app.develop.geometry.rotate_quarter_turn(false);
                }
                if moduwu_design::icon_button(
                    ui,
                    regular::ARROW_CLOCKWISE,
                    size,
                    tr("Rotate 90° clockwise"),
                )
                .clicked()
                {
                    app.develop.geometry.rotate_quarter_turn(true);
                }
                if moduwu_design::icon_toggle_button(
                    ui,
                    regular::FLIP_HORIZONTAL,
                    app.develop.geometry.flip_horizontal,
                    size,
                    tr("Flip horizontal"),
                )
                .clicked()
                {
                    app.develop.geometry.flip_horizontal = !app.develop.geometry.flip_horizontal;
                }
                if moduwu_design::icon_toggle_button(
                    ui,
                    regular::FLIP_VERTICAL,
                    app.develop.geometry.flip_vertical,
                    size,
                    tr("Flip vertical"),
                )
                .clicked()
                {
                    app.develop.geometry.flip_vertical = !app.develop.geometry.flip_vertical;
                }
            });
        });

        moduwu_design::section_card(ui, tr("Transform"), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(app.auto_geometry_available(), |ui| {
                        moduwu_design::secondary_button(ui, format!("{}  {}", regular::SPARKLE, tr("Auto")))
                            .on_hover_text(tr("Auto perspective: make vertical lines parallel and level the image"))
                    })
                    .inner
                    .clicked()
                {
                    app.develop_ui.set_crop_tool(CropTool::Crop);
                    app.start_auto_geometry(AutoGeometry::Perspective);
                }
                let guiding = app.develop_ui.crop_tool == CropTool::Guides;
                let guides_tooltip = if guiding {
                    tr("Stop drawing guides")
                } else {
                    tr("Guided perspective: draw up to four lines along edges that should be vertical or horizontal; right-click a line to remove it")
                };
                let label = format!("{}  {}", regular::LINE_SEGMENTS, tr("Guided"));
                if moduwu_design::toggle_button(ui, label, guiding).on_hover_text(guides_tooltip).clicked()
                {
                    app.develop_ui.set_crop_tool(if guiding {
                        CropTool::Crop
                    } else {
                        CropTool::Guides
                    });
                }
            });
            let range = -PerspectiveCorrection::MAX_DEGREES..=PerspectiveCorrection::MAX_DEGREES;
            let mut perspective = app.develop.geometry.displayed_perspective();
            let mut perspective_changed = false;
            for (label, value) in [tr("Vertical"), tr("Horizontal")]
                .into_iter()
                .zip(&mut perspective)
            {
                perspective_changed |= AdjustmentSlider::new(label, value, range.clone())
                    .decimals(1)
                    .step(0.1)
                    .show(ui);
            }
            if perspective_changed {
                // A new correction is made with this photo's lens; an existing one keeps its own.
                if before.perspective.is_identity() {
                    app.develop.geometry.perspective.focal_length_35mm =
                        app.perspective_focal_length();
                }
                app.develop.geometry.set_displayed_perspective(perspective);
            }
            let mut aspect = app.develop.geometry.displayed_aspect_stretch();
            if AdjustmentSlider::new(
                tr("Aspect"),
                &mut aspect,
                -GeometryTransform::MAX_ASPECT_STRETCH..=GeometryTransform::MAX_ASPECT_STRETCH,
            )
            .decimals(0)
            .step(1.0)
            .show(ui)
            {
                app.develop.geometry.set_displayed_aspect_stretch(aspect);
            }
            let skew_range =
                -GeometryTransform::MAX_SKEW_DEGREES..=GeometryTransform::MAX_SKEW_DEGREES;
            let geometry = &mut app.develop.geometry;
            for (label, value) in [
                (tr("Horizontal skew"), &mut geometry.horizontal_skew_degrees),
                (tr("Vertical skew"), &mut geometry.vertical_skew_degrees),
            ] {
                AdjustmentSlider::new(label, value, skew_range.clone())
                    .decimals(1)
                    .step(0.1)
                    .show(ui);
            }
        });

        app.develop.geometry = app.develop.geometry.sanitized();
        let geometry = app.develop.geometry;
        let containment_transform_changed =
            (geometry.rotation_degrees - before.rotation_degrees).abs() > 1e-6
                || (geometry.horizontal_skew_degrees - before.horizontal_skew_degrees).abs() > 1e-6
                || (geometry.vertical_skew_degrees - before.vertical_skew_degrees).abs() > 1e-6
                || geometry.perspective != before.perspective
                || geometry.aspect_stretch != before.aspect_stretch;
        if containment_transform_changed {
            app.refit_crop(source_dimensions.0, source_dimensions.1);
        } else {
            app.develop
                .geometry
                .fit_crop_inside_transformed_source(source_dimensions.0, source_dimensions.1);
        }
        if app.develop.geometry != before {
            app.note_geometry_changed();
        }
    }

    /// The six common ratios stay in one row. Custom and orientation are
    /// in the crop sheet's aspect section.
    pub(super) fn show_crop_aspect_bar(ui: &mut Ui, app: &mut CalibRawApp) {
        let changed = Self::edit_aspect_ratio(app, |ratio, crop_is_portrait| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let choices = &AspectChoice::ALL[..6];
                let width = moduwu_design::tile_width(ui, choices.len());
                for &choice in choices {
                    if choice.button(ui, *ratio, width, 48.0).clicked() {
                        *ratio = choice.pick(*ratio, crop_is_portrait);
                    }
                }
            });
        });
        if changed {
            app.note_geometry_changed();
        }
    }

    /// Lets `edit` change the crop's aspect ratio, given whether the crop is
    /// currently portrait, and conforms the crop to a changed one. Returns
    /// whether the ratio changed; the caller notes the geometry change.
    fn edit_aspect_ratio(
        app: &mut CalibRawApp,
        edit: impl FnOnce(&mut CropAspectRatio, bool),
    ) -> bool {
        let (source_width, source_height) = app.source_dimensions().unwrap_or((1, 1));
        let geometry = &mut app.develop.geometry;
        let previous = geometry.aspect_ratio;
        let (output_width, output_height) =
            geometry.crop_pixel_dimensions(source_width, source_height);
        edit(&mut geometry.aspect_ratio, output_height > output_width);
        if geometry.aspect_ratio == previous {
            return false;
        }
        geometry.conform_crop_to_aspect(source_width, source_height);
        app.develop_ui.crop_constraint_reference = Some(geometry.crop);
        true
    }

    /// The ratio tiles, three to a row. `crop_is_portrait` orients a ratio
    /// picked while none is fixed.
    fn show_aspect_tiles(ui: &mut Ui, ratio: &mut CropAspectRatio, crop_is_portrait: bool) {
        const PER_ROW: usize = 3;
        const GAP: f32 = 6.0;
        let width =
            ((ui.available_width() - GAP * (PER_ROW as f32 - 1.0)) / PER_ROW as f32).max(1.0);
        let height = if moduwu_design::Metrics::of(ui.ctx()).density.is_compact() {
            46.0
        } else {
            54.0
        };
        for row in AspectChoice::ALL.chunks(PER_ROW) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for &choice in row {
                    if choice.button(ui, *ratio, width, height).clicked() {
                        *ratio = choice.pick(*ratio, crop_is_portrait);
                    }
                }
            });
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
    }

    /// The orientation of a non-square ratio.
    fn show_aspect_orientation(ui: &mut Ui, ratio: &mut CropAspectRatio) {
        if let Some(mut portrait) = is_portrait(*ratio) {
            let width = ui.available_width().max(1.0);
            if moduwu_design::segmented_control(
                ui,
                &mut portrait,
                &[(false, tr("Landscape")), (true, tr("Portrait"))],
                width,
            )
            .changed()
            {
                *ratio = ratio.transposed();
            }
        }
    }

    /// The terms of a custom ratio.
    fn show_custom_aspect_terms(ui: &mut Ui, ratio: &mut CropAspectRatio) {
        if let CropAspectRatio::Custom {
            mut width,
            mut height,
        } = *ratio
        {
            let terms = 1..=CropAspectRatio::MAX_TERM;
            ui.horizontal(|ui| {
                ui.add(
                    moduwu_design::NumberField::new(&mut width, terms.clone())
                        .commit_on_finish(true)
                        .id_salt("crop-custom-aspect-width"),
                );
                ui.label("×");
                ui.add(
                    moduwu_design::NumberField::new(&mut height, terms)
                        .commit_on_finish(true)
                        .id_salt("crop-custom-aspect-height"),
                );
            });
            *ratio = CropAspectRatio::Custom { width, height };
        }
    }
}

/// One chip of the aspect-ratio picker. A chip stands for its ratio in both
/// orientations; the orientation is chosen separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AspectChoice {
    Free,
    Original,
    Square,
    FourThree,
    ThreeTwo,
    SixteenNine,
    Custom,
}

impl AspectChoice {
    const ALL: [Self; 7] = [
        Self::Free,
        Self::Original,
        Self::Square,
        Self::FourThree,
        Self::ThreeTwo,
        Self::SixteenNine,
        Self::Custom,
    ];

    /// The chip's text. Ratios are numbers and stay as they are.
    fn label(self) -> &'static str {
        match self {
            Self::Free => tr("Free"),
            Self::Original => tr("Original"),
            Self::Square => "1:1",
            Self::FourThree => "4:3",
            Self::ThreeTwo => "3:2",
            Self::SixteenNine => "16:9",
            Self::Custom => tr("Custom"),
        }
    }

    fn button(
        self,
        ui: &mut Ui,
        ratio: CropAspectRatio,
        width: f32,
        height: f32,
    ) -> egui::Response {
        let selected = Self::of(ratio) == self;
        let label = self.label();
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                label,
            )
        });
        // A tile: the ratio's shape, dashed for Free, over its name. The
        // selected tile takes the accent tint and outline.
        let widget = ui.visuals().clone();
        let accent = widget.selection.bg_fill;
        let (fill, stroke) = if selected {
            (accent.gamma_multiply(0.28), egui::Stroke::new(1.0, accent))
        } else if response.hovered() {
            (
                widget.widgets.hovered.weak_bg_fill,
                widget.widgets.hovered.bg_stroke,
            )
        } else {
            (widget.widgets.inactive.weak_bg_fill, egui::Stroke::NONE)
        };
        let painter = ui.painter_at(rect);
        let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
        painter.rect(rect, radius, fill, stroke, egui::StrokeKind::Inside);
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                radius,
                widget.selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        let color = if selected {
            widget.strong_text_color()
        } else {
            widget.text_color()
        };
        let touch = moduwu_design::Metrics::of(ui.ctx()).touch_layout;
        let glyph_box = if touch {
            egui::vec2(18.0, 12.0)
        } else {
            egui::vec2(24.0, 16.0)
        };
        let shape = match self.pick(ratio, false).terms() {
            Some((w, h)) => egui::vec2(w as f32, h as f32),
            None => egui::vec2(4.0, 3.0),
        };
        let scale = (glyph_box.x / shape.x).min(glyph_box.y / shape.y);
        let glyph = egui::Rect::from_center_size(
            egui::pos2(rect.center().x, rect.top() + height * 0.36),
            shape * scale,
        );
        let line = egui::Stroke::new(1.4, color);
        if self == Self::Free {
            let corners = [
                glyph.left_top(),
                glyph.right_top(),
                glyph.right_bottom(),
                glyph.left_bottom(),
                glyph.left_top(),
            ];
            painter.extend(egui::Shape::dashed_line(&corners, line, 3.0, 2.5));
        } else {
            painter.rect_stroke(glyph, 2.0, line, egui::StrokeKind::Middle);
        }
        let galley = egui::WidgetText::from(egui::RichText::new(label).size(if touch {
            11.0
        } else {
            12.0
        }))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (width - 4.0).max(1.0),
            egui::TextStyle::Small,
        );
        painter.galley(
            egui::pos2(rect.center().x, rect.bottom() - height * 0.24) - galley.size() * 0.5,
            galley,
            color,
        );
        response.on_hover_text(label)
    }

    fn of(ratio: CropAspectRatio) -> Self {
        match ratio {
            CropAspectRatio::Free => Self::Free,
            CropAspectRatio::Original => Self::Original,
            CropAspectRatio::Square => Self::Square,
            CropAspectRatio::FourThree | CropAspectRatio::ThreeFour => Self::FourThree,
            CropAspectRatio::ThreeTwo | CropAspectRatio::TwoThree => Self::ThreeTwo,
            CropAspectRatio::SixteenNine | CropAspectRatio::NineSixteen => Self::SixteenNine,
            CropAspectRatio::Custom { .. } => Self::Custom,
        }
    }

    /// The ratio to use when this chip is picked while `current` is set:
    /// the current choice stays as it is, and a new fixed ratio keeps the
    /// current orientation, or the crop's when no ratio is fixed. Custom
    /// starts from the current ratio's terms, or 5 × 4.
    fn pick(self, current: CropAspectRatio, crop_is_portrait: bool) -> CropAspectRatio {
        if Self::of(current) == self {
            return current;
        }
        let landscape = match self {
            Self::Free => return CropAspectRatio::Free,
            Self::Original => return CropAspectRatio::Original,
            Self::Square => return CropAspectRatio::Square,
            Self::FourThree => CropAspectRatio::FourThree,
            Self::ThreeTwo => CropAspectRatio::ThreeTwo,
            Self::SixteenNine => CropAspectRatio::SixteenNine,
            Self::Custom => {
                let (width, height) = current
                    .terms()
                    .filter(|(width, height)| width != height)
                    .map_or((5, 4), |(width, height)| {
                        (width.max(height), width.min(height))
                    });
                CropAspectRatio::Custom { width, height }
            }
        };
        if is_portrait(current).unwrap_or(crop_is_portrait) {
            landscape.transposed()
        } else {
            landscape
        }
    }
}

/// Whether a fixed, non-square ratio is taller than wide; `None` for ratios
/// without an orientation.
fn is_portrait(ratio: CropAspectRatio) -> Option<bool> {
    ratio
        .terms()
        .filter(|(width, height)| width != height)
        .map(|(width, height)| height > width)
}
