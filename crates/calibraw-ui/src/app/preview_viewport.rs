//! Presents the preview canvas. The views in `ui::preview::viewport` lay out
//! and navigate the canvas and return `PreviewViewportAction`s; this module
//! applies them between the phases, so each phase reads the state the
//! previous one left.

use super::*;
use crate::ui::preview::{
    BrushDragInput, CompareAxis, CompareView, PhotoArea, Preview, PreviewDetailImage,
    PreviewPlaceholder, PreviewViewportInput,
};
use crate::ui::swipe::Swipe;

pub(crate) enum PreviewViewportAction {
    SetSourceAxesSwapped(bool),
    SetTouchNavigation(bool),
    SetSpacePan(bool),
    SetNativeZoom(f32),
    SetNavigation {
        zoom: f32,
        center: [f32; 2],
    },
    /// The image and the part of it in view, in physical pixels.
    SetViewportPixels {
        /// The visible part; it bounds the zoomed crop and sets its density.
        visible: [u32; 2],
        /// The image as laid out at fit, including parts overlay panels cover.
        fitted: [u32; 2],
    },
    /// The source region in view; a larger one may need a sharper preview.
    SetVisibleUv(PreviewUvRect),
    NoteMotion,
    EndAreaPickerDrag,
    CancelMaskGesture,
    CancelCropDrag,
    CancelInpaintStroke,
}

impl CalibRawApp {
    /// Show the preview and run the tool that owns the canvas. `unobscured`
    /// is the part of the canvas not covered by overlay panels. The photo is
    /// placed in `photo`, `unobscured` where it is `None`, which may reach
    /// under a see-through bar or an overlay panel, while labels and the
    /// histogram stay inside `unobscured`. While Compare
    /// shows Side by side, the canvas holds two views and the edit's is the
    /// preview. Returns the swipe a drag across the fitted photo, or the one
    /// opening, ends with; the layout decides whether it turns the photo.
    pub(crate) fn show_preview(
        &mut self,
        ui: &mut egui::Ui,
        frame: &eframe::Frame,
        unobscured: Option<egui::Rect>,
        photo: Option<PhotoArea>,
    ) -> Option<Swipe> {
        let exposed = unobscured.unwrap_or_else(|| ui.available_rect_before_wrap());
        crate::ui::preview::remember_exposed_canvas(ui.ctx(), exposed);
        if !self.full_screen() {
            use crate::ui::sidebar::Sidebar;
            let area = if unobscured.is_none() {
                Sidebar::docked_photo_area(ui.ctx(), exposed)
            } else {
                exposed.shrink(8.0)
            };
            Sidebar::show_histogram_overlay(ui.ctx(), self, area);
        }
        let photo = photo.or(unobscured.map(PhotoArea::clear));
        let compare = self
            .compare_canvas()
            .filter(|_| self.preview_base_pipeline().is_some());
        let Some(compare) = compare else {
            return self.show_preview_canvas(ui, frame, photo, None, None);
        };
        if compare.layout != CompareLayout::SideBySide {
            return self.show_preview_canvas(ui, frame, photo, Some(compare), None);
        }

        let axis = CompareAxis::resolve(
            compare.orientation,
            compare.layout,
            exposed,
            self.preview_photo_aspect(),
        );
        let (other_view, edit_view) = Preview::side_by_side_views(exposed, axis);
        // The whole canvas is backdrop; each view is a canvas of its own.
        Preview::begin_canvas(ui, self.preview_backdrop_color(), unobscured);
        ui.allocate_rect(ui.available_rect_before_wrap(), egui::Sense::hover());
        let child = |ui: &mut egui::Ui, salt: &str, rect: egui::Rect| {
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect));
            child.shrink_clip_rect(rect);
            child
        };
        let mut other_ui = child(ui, "compare-other-view", other_view);
        // Not focusable, as the edited view's canvas is not.
        let response = other_ui.interact(
            other_view,
            other_ui.id().with("navigation"),
            egui::Sense::CLICK | egui::Sense::DRAG,
        );
        let mut edit_ui = child(ui, "compare-edit-view", edit_view);
        self.show_preview_canvas(
            &mut edit_ui,
            frame,
            unobscured.map(|_| PhotoArea::clear(edit_view)),
            Some(compare),
            Some(CompareView {
                ui: &mut other_ui,
                response,
                offset: other_view.min - edit_view.min,
            }),
        )
    }

    /// The preview in `ui`, with what Compare paints beside or over it and,
    /// for Side by side, the `other` view. Returns the swipe across either
    /// view.
    fn show_preview_canvas(
        &mut self,
        ui: &mut egui::Ui,
        frame: &eframe::Frame,
        area: Option<PhotoArea>,
        compare: Option<CompareCanvas>,
        other: Option<CompareView<'_>>,
    ) -> Option<Swipe> {
        let unobscured = area.map(|area| area.fit);
        let canvas = Preview::begin_canvas(ui, self.preview_backdrop_color(), unobscured);
        if self.preview_base_pipeline().is_none() && self.preview_is_preparing() {
            self.refresh_develop_loading_thumbnail(ui.ctx());
        }
        let [clipping_base, clipping_detail] = self.preview_clipping_textures(frame);
        let full_resolution = self
            .full_resolution_picture()
            .map(egui::TextureHandle::id)
            .filter(|_| clipping_base.is_none());
        // While a control is dragged the reduced preview is shown in the
        // fitted one's place; the layout keeps the fitted size.
        let reduced = self
            .preview
            .interactive
            .texture()
            .filter(|_| clipping_base.is_none());
        let base = self.preview_base_pipeline().map(|presented| {
            (
                clipping_base
                    .or(reduced)
                    .or(full_resolution)
                    .unwrap_or(presented.texture()),
                presented.size()[0],
                presented.size()[1],
            )
        });
        let Some((texture_id, pipeline_width, pipeline_height)) = base else {
            if canvas.has_area() {
                // No layout yet: the canvas is the best estimate for both.
                let pixels = canvas.physical_pixels(ui.ctx());
                self.set_preview_viewport_pixels(pixels, pixels);
            }
            crate::ui::preview::remember_painted_photo(ui.ctx(), None);
            return Preview::show_placeholder(
                ui,
                canvas,
                &PreviewPlaceholder::of(self),
                unobscured,
            );
        };

        let input = PreviewViewportInput::of(self, (pipeline_width, pipeline_height));
        let (mut viewport, actions) = Preview::begin_viewport(ui, canvas, &input, area)?;
        self.apply_preview_viewport_actions(actions);

        // Touch screens show the original while a finger rests on the photo.
        let original_hold_tracking = self.caps().is_mobile() && !viewport.point_color_canvas() && {
            let hold = Preview::handle_android_original_hold(
                ui,
                self,
                viewport.interaction_rect(),
                viewport.touch_navigation(),
            );
            if hold.original_started {
                // The press began as a brush stroke, mask/crop drag or retouch;
                // holding still turns it into the comparison instead.
                if let Some(action) = Preview::tool_gesture_cancellation(self.ui.sidebar_tab) {
                    self.apply_preview_viewport_action(action);
                }
            }
            hold.tracking
        };

        Preview::photo_keys(ui, &mut viewport);
        let actions = Preview::navigate_viewport(
            ui,
            &mut viewport,
            self.preview.visible_uv,
            original_hold_tracking,
            &self.preferences.shortcuts,
        );
        self.apply_preview_viewport_actions(actions);
        let original_shown = self.preview.original_hold_owns_touch();
        let mut swipe = Preview::photo_swipe(ui, &viewport, original_shown);
        let other = other.map(|other| {
            let (other_viewport, actions) = Preview::navigate_compare_view(
                other.ui,
                &mut viewport,
                other.offset,
                other.response,
                self.preview.visible_uv,
                &self.preferences.shortcuts,
            );
            self.apply_preview_viewport_actions(actions);
            swipe = swipe.or(Preview::photo_swipe(
                other.ui,
                &other_viewport,
                original_shown,
            ));
            (other.ui, other_viewport)
        });
        // Before the photo menu and the tools, which a brush drag keeps its
        // presses from.
        let brush_drag = Preview::brush_drag(ui, &BrushDragInput::of(self), &viewport);
        self.apply_brush_drag_actions(brush_drag.actions);
        viewport.set_brush_drag(brush_drag.holds_pointer);
        if let Some(action) = Preview::photo_context_menu(self, &viewport) {
            crate::ui::library::apply_library_action(ui, self, frame, action);
        }

        let detail = PreviewDetailImage::of(self, clipping_detail);
        Preview::paint_preview_image(ui, &viewport, texture_id, detail.as_ref());
        for layer in self.advance_original_fade(ui.ctx()) {
            Preview::paint_fade_layer(ui, &viewport, layer);
        }
        if let Some(marks) = self.focus_marks() {
            Preview::paint_focus_marks(ui, &viewport, marks);
        }
        let Some(compare) = compare else {
            Preview::show_preview_tools(ui, self, frame, &viewport);
            viewport.reveal(ui, self.preview_backdrop_color());
            return swipe;
        };

        let original_crop = detail
            .is_some()
            .then(|| PreviewDetailImage::original_of(self))
            .flatten();
        let original = (
            self.preview.compare_original.fitted(self.preview.revision),
            original_crop.as_ref(),
        );
        let backdrop = self.preview_backdrop_color();
        let other_label = match &compare.other {
            CompareOther::Original => crate::i18n::tr("Original").to_owned(),
            CompareOther::Reference { label, .. } => label.clone(),
        };
        let axis = CompareAxis::resolve(
            compare.orientation,
            compare.layout,
            viewport.interaction_rect(),
            self.preview_photo_aspect(),
        );
        match (&other, compare.layout) {
            (Some((other_ui, other_viewport)), _) => {
                Preview::paint_compare_other(
                    other_ui,
                    other_viewport,
                    &compare.other,
                    original,
                    backdrop,
                );
                Preview::paint_view_label(other_ui, other_viewport, &other_label);
            }
            (None, CompareLayout::Split) => {
                let mut before = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                before.shrink_clip_rect(Preview::split_side(&viewport, axis, compare.split));
                Preview::paint_compare_other(
                    &before,
                    &viewport,
                    &compare.other,
                    original,
                    backdrop,
                );
            }
            (None, _) => {
                Preview::paint_compare_other(ui, &viewport, &compare.other, original, backdrop);
            }
        }

        Preview::show_preview_tools(ui, self, frame, &viewport);

        match (&other, compare.layout) {
            (Some(_), _) => Preview::paint_view_label(ui, &viewport, crate::i18n::tr("Edited")),
            (None, CompareLayout::Split) => {
                Preview::paint_split_labels(ui, &viewport, axis, compare.split, &other_label);
                if let Some(split) = Preview::split_divider(ui, &viewport, axis, compare.split) {
                    self.set_compare_split(split);
                }
            }
            (None, _) => Preview::paint_view_label(ui, &viewport, &other_label),
        }
        viewport.reveal(ui, backdrop);
        swipe
    }

    /// The displayed photo's width over its height, after its crop and
    /// turns, which Compare's automatic orientation follows.
    /// While a photo opens, its loading thumbnail's, so the layout made for
    /// it stays when the photo arrives.
    pub(crate) fn preview_photo_aspect(&self) -> f32 {
        let Some(raw) = self.develop.loaded_raw.as_ref() else {
            return match self.develop_ui.loading_thumbnail.texture_size {
                Some([width, height]) if width > 0 && height > 0 => width as f32 / height as f32,
                _ => 1.5,
            };
        };
        let (width, height) = self
            .develop
            .geometry
            .crop_pixel_dimensions(raw.width, raw.height);
        width as f32 / height.max(1) as f32
    }

    fn apply_preview_viewport_actions(&mut self, actions: Vec<PreviewViewportAction>) {
        for action in actions {
            self.apply_preview_viewport_action(action);
        }
    }

    fn apply_preview_viewport_action(&mut self, action: PreviewViewportAction) {
        match action {
            PreviewViewportAction::SetSourceAxesSwapped(swapped) => {
                self.preview.source_axes_swapped = swapped;
            }
            PreviewViewportAction::SetTouchNavigation(active) => {
                self.preview.touch_navigation_active = active;
            }
            PreviewViewportAction::SetSpacePan(active) => {
                self.preview.space_pan_active = active;
            }
            PreviewViewportAction::SetNativeZoom(native_zoom) => {
                self.preview.native_zoom = Some(native_zoom);
            }
            PreviewViewportAction::SetNavigation { zoom, center } => {
                self.preview.zoom = zoom;
                self.preview.center = center;
                // The layout that sent this applied any kept view.
                self.preview.pending_view = None;
            }
            PreviewViewportAction::SetViewportPixels { visible, fitted } => {
                self.set_preview_viewport_pixels(visible, fitted);
            }
            PreviewViewportAction::SetVisibleUv(visible_uv) => {
                self.preview.visible_uv = visible_uv;
                self.preview_source_region_changed();
            }
            PreviewViewportAction::NoteMotion => self.note_preview_motion(),
            PreviewViewportAction::EndAreaPickerDrag => {
                self.develop_ui.area_picker_drag = None;
            }
            PreviewViewportAction::CancelMaskGesture => {
                super::canvas_gesture::release_photo(&self.egui_ctx);
                self.cancel_mask_touch_gesture();
            }
            PreviewViewportAction::CancelCropDrag => self.develop_ui.cancel_crop_drags(),
            PreviewViewportAction::CancelInpaintStroke => {
                super::canvas_gesture::release_photo(&self.egui_ctx);
                self.inpaint.active_points.clear();
                self.inpaint.last_brush_uv = None;
                self.cancel_area_touch_gesture();
            }
        }
    }
}
