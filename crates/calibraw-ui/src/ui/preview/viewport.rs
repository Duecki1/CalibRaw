//! The preview canvas: placeholder states, navigation (zoom, pan, pinch and
//! fit) and the developed image. These views read narrow inputs and return
//! `PreviewViewportAction`s; `CalibRawApp::show_preview` applies them between
//! the phases, so the app state each phase reads matches the frame order.

use super::*;
use crate::app::{
    CropPicture, FadeLayer, KeptView, KeyFocus, PreviewUvRect, PreviewViewportAction,
    ShortcutAction, Shortcuts,
};
use crate::i18n::tr;
use crate::ui::develop_viewport::SETTLE_STIFFNESS;
use crate::ui::guide::motion::{Clock, Spring};
use crate::ui::keyboard_focus;
use crate::ui::library::{current_photo_asset, photo_actions_menu, LibraryAction};
use crate::ui::swipe::{self, Swipe, SwipeRule};

/// The preview area after the backdrop is painted.
#[derive(Clone, Copy)]
pub(crate) struct PreviewCanvas {
    available: egui::Vec2,
    /// Space the fitted photo and the labels keep from the canvas edges. A
    /// zoomed photo, with everything drawn over it, reaches the edges.
    inset: f32,
    /// The area the photo is fitted to, inside the inset.
    preview_size: egui::Vec2,
    backdrop: Color32,
}

impl PreviewCanvas {
    pub(crate) fn has_area(self) -> bool {
        self.preview_size.x > 0.0 && self.preview_size.y > 0.0
    }

    fn is_empty(self) -> bool {
        self.preview_size.x <= 0.0 || self.preview_size.y <= 0.0
    }

    /// The image area in physical pixels.
    pub(crate) fn physical_pixels(self, ctx: &egui::Context) -> [u32; 2] {
        physical_pixel_size(self.preview_size, physical_pixels_per_point(ctx))
    }
}

fn physical_pixel_size(size: egui::Vec2, pixels_per_point: f32) -> [u32; 2] {
    [
        (size.x * pixels_per_point).round().max(1.0) as u32,
        (size.y * pixels_per_point).round().max(1.0) as u32,
    ]
}

/// Where an overlay layout places the photo. It is fitted to and centred in
/// `fit`, which tools over its ends do not move.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PhotoArea {
    pub(crate) fit: Rect,
    /// Where the photo takes touches, shows what the tools draw on it and is
    /// rendered sharp. It reaches past `fit` where the surfaces over the
    /// canvas leave more clear, as a sheet folded for a new mask does.
    pub(crate) open: Rect,
    /// A pan can bring the photo's edges into this area, so a tool that works
    /// on the photo reaches the ends the surfaces over `fit` cover.
    pub(crate) reach: Rect,
    /// The smallest `reach` of any tool: a photo panned in one tool stays
    /// where it is in the next.
    pub(crate) kept: Rect,
}

impl PhotoArea {
    /// An area with nothing over it.
    pub(crate) const fn clear(fit: Rect) -> Self {
        Self {
            fit,
            open: fit,
            reach: fit,
            kept: fit,
        }
    }
}

/// How the open tool places the photo in the overlay layouts, which a
/// [`PlacementGlide`] follows from one to the next.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// Crop's workspace: the whole uncropped photo, zoomed out.
    Crop,
    /// The whole photo zoomed out as in Crop ([`SidebarTab::fits_whole_photo`]).
    WholePhoto,
    /// Above Edit's sheet, reaching under the see-through surfaces.
    Edit,
}

impl Placement {
    fn of(tab: SidebarTab) -> Self {
        if tab == SidebarTab::Crop {
            Self::Crop
        } else if tab.fits_whole_photo() {
            Self::WholePhoto
        } else {
            Self::Edit
        }
    }
}

/// The photo on its way between one tool's [`Placement`] and another's. The
/// part of it the crop keeps moves and scales without a jump, though Crop
/// shows the whole photo around it and the other tools only that part.
#[derive(Clone, Copy)]
struct PlacementGlide {
    /// Where the kept part was on screen when the tool changed.
    from: Rect,
    /// The kept part within the image as shown now, from 0 to 1.
    kept: Rect,
    /// From 0 at `from` to 1 at rest.
    progress: f32,
}

impl PlacementGlide {
    /// Where the image shows that rests at `rest`.
    fn place(self, rest: Rect) -> Rect {
        let target = part_of(rest, self.kept);
        let min = self.from.min.lerp(target.min, self.progress);
        let max = self.from.max.lerp(target.max, self.progress);
        // A crop keeps at least a sliver of the photo.
        let size = (max - min) / self.kept.size().max(egui::Vec2::splat(1e-3));
        Rect::from_min_size(min - self.kept.min.to_vec2() * size, size)
    }
}

/// The part of `rect` that `part`, from 0 to 1 on both axes, covers.
fn part_of(rect: Rect, part: Rect) -> Rect {
    Rect::from_min_max(
        normalized_to_screen(rect, part.min.into()),
        normalized_to_screen(rect, part.max.into()),
    )
}

/// The photo as the last pass showed it, which a [`PlacementGlide`] starts
/// from.
#[derive(Clone, Copy)]
struct ShownPhoto {
    placement: Placement,
    /// The kept part on screen.
    kept: Rect,
    /// The running or last glide.
    from: Rect,
    progress: Spring,
    pass: u64,
    frame: u64,
}

fn shown_photo_id() -> egui::Id {
    egui::Id::new("calibraw-preview-shown-photo")
}

/// What the placeholder shows while no developed image exists.
pub(crate) struct PreviewPlaceholder<'a> {
    preparing: bool,
    loading_thumbnail: Option<(&'a egui::TextureHandle, [u32; 2])>,
    /// The tool and export frame the photo will be fitted for, read as
    /// `PreviewViewportInput::of` reads them.
    sidebar_tab: SidebarTab,
    original_visible: bool,
    frame: Option<ExportFrame>,
}

impl<'a> PreviewPlaceholder<'a> {
    pub(crate) fn of(app: &'a CalibRawApp) -> Self {
        let thumbnail = &app.develop_ui.loading_thumbnail;
        // Full screen fits the photo without a tool or the export frame.
        let full_screen = app.full_screen();
        Self {
            preparing: app.preview_is_preparing(),
            loading_thumbnail: thumbnail.texture.as_ref().zip(thumbnail.texture_size),
            sidebar_tab: if full_screen {
                SidebarTab::Adjustments
            } else {
                app.ui.sidebar_tab
            },
            original_visible: app.preview.original_visible(),
            frame: app.previewed_frame().filter(|_| !full_screen),
        }
    }
}

/// The app state navigation starts from.
pub(crate) struct PreviewViewportInput {
    /// Size of the developed preview texture.
    pipeline_size: (u32, u32),
    /// Size of the loaded source, when it is known.
    source_size: Option<(u32, u32)>,
    lens_geometry: Option<Arc<LensGeometryMap>>,
    geometry: GeometryTransform,
    sidebar_tab: SidebarTab,
    original_visible: bool,
    area_picker_active: bool,
    point_color_picker_active: bool,
    zoom: f32,
    center: [f32; 2],
    /// Replaces `zoom` and `center` once this layout knows the 100% zoom.
    pending_view: Option<KeptView>,
    touch_navigation_active: bool,
    space_pan_active: bool,
    /// The carousel stencil is being dragged, so the primary button does not pan.
    carousel_grabbed: bool,
    /// The export frame drawn around the photo, which fitting keeps in view.
    frame: Option<ExportFrame>,
}

impl PreviewViewportInput {
    pub(crate) fn of(app: &CalibRawApp, pipeline_size: (u32, u32)) -> Self {
        let input = Self {
            pipeline_size,
            source_size: app
                .develop
                .loaded_raw
                .as_ref()
                .map(|raw| (raw.width, raw.height)),
            lens_geometry: loaded_lens_geometry(app).cloned(),
            geometry: app.develop.geometry,
            sidebar_tab: app.ui.sidebar_tab,
            original_visible: app.preview.original_visible(),
            area_picker_active: app.develop_ui.area_picker.is_some(),
            point_color_picker_active: match app.ui.sidebar_tab {
                SidebarTab::Masks => app.develop_ui.mask_point_color.picker_active,
                _ => app.develop_ui.point_color.picker_active,
            },
            zoom: app.preview.zoom,
            center: app.preview.center,
            pending_view: app.preview.pending_view,
            touch_navigation_active: app.preview.touch_navigation_active,
            space_pan_active: app.preview.space_pan_active,
            carousel_grabbed: app.ui.sidebar_tab == SidebarTab::Export
                && app.export.carousel.grabbed(),
            frame: app.previewed_frame(),
        };
        if !app.full_screen() {
            return input;
        }
        // Full screen only navigates, like Compare's other view, and shows
        // the cropped photo without the export frame.
        Self {
            sidebar_tab: SidebarTab::Adjustments,
            area_picker_active: false,
            point_color_picker_active: false,
            carousel_grabbed: false,
            frame: None,
            ..input
        }
    }
}

/// The canvas geometry and gesture state of one frame, carried from
/// navigation to painting and the tools.
#[derive(Clone)]
pub(crate) struct PreviewViewport {
    canvas_rect: Rect,
    /// Where the photo is centred ([`PhotoArea::fit`]).
    fit_rect: Rect,
    /// Where the tools and navigation work ([`PhotoArea::open`]), beside the
    /// photo too.
    outer_rect: Rect,
    /// `outer_rect` inside the canvas inset, where labels and chips go.
    label_rect: Rect,
    /// How far a pan moves the photo ([`PhotoArea::reach`],
    /// [`PhotoArea::kept`]).
    reach: Rect,
    kept: Rect,
    glide: Option<PlacementGlide>,
    /// The area a photo is fitted to.
    fit_size: egui::Vec2,
    image_rect: Rect,
    /// The image size at zoom 1.
    base_size: egui::Vec2,
    zoom: f32,
    center: [f32; 2],
    source_size: (u32, u32),
    /// Width of the displayed image (after crop or quarter turns) in source pixels.
    geometry_width: u32,
    geometry: GeometryTransform,
    lens_geometry: Option<Arc<LensGeometryMap>>,
    sidebar_tab: SidebarTab,
    pub(super) crop_preview: bool,
    final_geometry_preview: bool,
    area_picker_canvas: bool,
    point_color_canvas: bool,
    touch_navigation: bool,
    /// Space-drag navigation owns the primary button; see `space_pan`.
    space_pan: bool,
    /// A brush drag holds the pointer; see `Preview::brush_drag`.
    brush_drag: bool,
    carousel_grabbed: bool,
    frame: Option<ExportFrame>,
    fit_gesture: bool,
    moved: bool,
    response: egui::Response,
}

impl PreviewViewport {
    pub(crate) fn point_color_canvas(&self) -> bool {
        self.point_color_canvas
    }

    pub(crate) fn interaction_rect(&self) -> Rect {
        self.outer_rect
    }

    pub(crate) fn touch_navigation(&self) -> bool {
        self.touch_navigation
    }

    /// The whole canvas.
    pub(super) fn canvas_rect(&self) -> Rect {
        self.canvas_rect
    }

    /// Brings the photo in over the painted canvas when it has just opened
    /// ([`crate::ui::photo_flight`]).
    pub(crate) fn reveal(&self, ui: &Ui, backdrop: Color32) {
        crate::ui::photo_flight::reveal(ui, self.image_rect, backdrop, !self.crop_preview);
    }

    /// The part of the photo in view.
    pub(super) fn photo_rect(&self) -> Rect {
        self.outer_rect.intersect(self.image_rect)
    }

    /// Where a photo of `size` pixels shows in this view at its zoom and
    /// centre, fitted to the canvas as this photo is: Compare's reference.
    pub(super) fn image_rect_for(&self, size: [u32; 2]) -> Rect {
        let (aspect, photo_share) = framed_fit(self.frame, size[0] as f32, size[1] as f32);
        let base_size = fitted_image_size(self.fit_size, aspect) * photo_share;
        zoomed_image_rect(self.fit_rect, base_size, self.zoom, self.center)
    }

    /// Whether a one-finger or primary-button drag pans the photo, which no
    /// tool or second finger takes. A touch that may still become the hold
    /// that shows the original holds the pan back as well
    /// ([`Preview::navigate_viewport`]).
    fn primary_drag_pans(&self) -> bool {
        !self.touch_navigation
            && !tool_takes_drag(self.sidebar_tab)
            && !self.area_picker_canvas
            && !self.point_color_canvas
            && !self.carousel_grabbed
    }

    /// A navigation gesture owns the pointer, which no tool may start with.
    pub(super) fn navigating(&self) -> bool {
        self.touch_navigation || self.space_pan || self.fit_gesture
    }

    /// Whether a brush drag holds the pointer this frame, keeping its presses
    /// from the canvas tool and the photo menu.
    pub(crate) fn set_brush_drag(&mut self, held: bool) {
        self.brush_drag = held;
    }

    pub(super) fn layout(&self) -> PreviewLayout {
        PreviewLayout {
            image_rect: self.image_rect,
            visible_rect: self.outer_rect.intersect(self.image_rect),
            viewport_rect: self.outer_rect,
            chip_rect: self.label_rect,
            source_width: self.source_size.0,
            source_height: self.source_size.1,
        }
    }

    /// Where the photo's parts are on screen.
    pub(super) fn projection(&self) -> SourceProjection<'_> {
        self.layout()
            .projection(self.geometry, self.lens_geometry.as_deref())
    }

    /// The layout of the brush and shape tools: while a gesture clears the
    /// overlay layout's surfaces, it reaches over the whole canvas, so a
    /// stroke continues where they were.
    fn drawing_layout(&self, ctx: &egui::Context) -> PreviewLayout {
        let layout = self.layout();
        if !crate::app::canvas_gesture::uncovers_canvas(ctx) {
            return layout;
        }
        PreviewLayout {
            visible_rect: self.canvas_rect.intersect(self.image_rect),
            viewport_rect: self.canvas_rect,
            ..layout
        }
    }

    fn navigation(&self) -> PreviewViewportAction {
        PreviewViewportAction::SetNavigation {
            zoom: self.zoom,
            center: self.center,
        }
    }

    /// The zoom at which one displayed photo pixel covers one physical screen
    /// pixel. Unclamped; callers clamp to the zoom range.
    fn native_zoom(&self, ctx: &egui::Context) -> f32 {
        native_zoom_for(self.geometry_width, self.base_size, ctx)
    }

    fn update_image_rect(&mut self) {
        let rest = zoomed_image_rect(self.fit_rect, self.base_size, self.zoom, self.center);
        self.image_rect = self.glide.map_or(rest, |glide| glide.place(rest));
    }

    /// The part of the image the crop keeps, from 0 to 1: all of it but in
    /// Crop's workspace.
    fn kept_part(&self) -> Rect {
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        if self.crop_preview {
            let (width, height) = self.source_size;
            crop_preview_screen_rect(whole, self.geometry, width, height)
        } else {
            whole
        }
    }

    /// Starts or continues the glide between the tools' placements in the
    /// overlay layouts, once the viewport is laid out for the open tool.
    fn glide_with_placement(&mut self, ctx: &egui::Context) {
        let placement = Placement::of(self.sidebar_tab);
        let (pass, frame) = (ctx.cumulative_pass_nr(), ctx.cumulative_frame_nr());
        // A gap means the photo was not on screen: it shows at rest.
        let last = ctx
            .data(|data| data.get_temp::<ShownPhoto>(shown_photo_id()))
            .filter(|last| pass <= last.pass + 1);
        let mut shown = last.unwrap_or(ShownPhoto {
            placement,
            kept: self.image_rect,
            from: self.image_rect,
            progress: Spring::at(1.0),
            pass,
            frame,
        });
        if shown.placement != placement {
            shown.placement = placement;
            shown.from = shown.kept;
            shown.progress = Spring::at(0.0);
        }
        // A pass egui runs again does not move the photo twice.
        if last.is_some_and(|last| last.frame != frame) {
            shown.progress.step(1.0, SETTLE_STIFFNESS, Clock::of(ctx));
        }
        let progress = shown.progress.value();
        self.glide = (progress < 1.0).then(|| PlacementGlide {
            from: shown.from,
            kept: self.kept_part(),
            progress,
        });
        if self.glide.is_some() {
            ctx.request_repaint();
        }
        self.update_image_rect();
        shown.kept = part_of(self.image_rect, self.kept_part());
        shown.pass = pass;
        shown.frame = frame;
        ctx.data_mut(|data| data.insert_temp(shown_photo_id(), shown));
    }

    /// Remembers where the photo shows after this pass's navigation.
    fn remember_shown(&self, ctx: &egui::Context) {
        let kept = part_of(self.image_rect, self.kept_part());
        ctx.data_mut(|data| {
            if let Some(mut shown) = data.get_temp::<ShownPhoto>(shown_photo_id()) {
                shown.kept = kept;
                data.insert_temp(shown_photo_id(), shown);
            }
        });
    }

    /// The area a pan or zoom can bring the photo's edges into now: the open
    /// tool's, or while the photo is beyond it, where another tool panned it,
    /// that tool's.
    fn pan_reach(&self) -> Rect {
        let mut center = self.center;
        clamp_preview_center(
            &mut center,
            self.fit_rect,
            self.reach,
            self.base_size * self.zoom,
        );
        let within =
            (center[0] - self.center[0]).abs() < 1e-4 && (center[1] - self.center[1]).abs() < 1e-4;
        if within {
            self.reach
        } else {
            self.kept
        }
    }

    /// Whether the photo shows larger than the view, so a pan moves it.
    fn larger_than_view(&self) -> bool {
        const SLACK: f32 = 0.5;
        self.image_rect.width() > self.fit_rect.width() + SLACK
            || self.image_rect.height() > self.fit_rect.height() + SLACK
    }

    /// Move the image by `delta` screen points, as a drag does.
    fn pan_by(&mut self, delta: egui::Vec2) {
        if delta == egui::Vec2::ZERO {
            return;
        }
        let image_size = self.base_size * self.zoom;
        let reach = self.pan_reach();
        self.center[0] -= delta.x / image_size.x.max(1.0);
        self.center[1] -= delta.y / image_size.y.max(1.0);
        clamp_preview_center(&mut self.center, self.fit_rect, reach, image_size);
        self.moved = true;
    }

    /// Zoom by `zoom_delta` about `previous`, moving that point to `current`.
    fn transform_about(&mut self, previous: Pos2, current: Pos2, zoom_delta: f32) -> bool {
        transform_preview_about_screen_points(
            self.fit_rect,
            self.pan_reach(),
            self.image_rect,
            self.base_size,
            &mut self.zoom,
            &mut self.center,
            previous,
            current,
            zoom_delta,
        )
    }
}

/// The canvas's interaction where no tool takes it, which navigates. The
/// placeholder of a photo that opens shares it, so a swipe begun there goes on
/// once the photo shows.
fn navigation_interaction_id(ui: &Ui) -> egui::Id {
    ui.id().with("develop-preview-interaction")
}

/// The zoom at which one of `geometry_width` photo pixels, shown `base_size`
/// at zoom 1, covers one physical screen pixel.
fn native_zoom_for(geometry_width: u32, base_size: egui::Vec2, ctx: &egui::Context) -> f32 {
    geometry_width as f32 / (base_size.x * physical_pixels_per_point(ctx)).max(1.0)
}

/// The detail render covering part of the image at higher resolution.
pub(crate) struct PreviewDetailImage {
    texture_id: egui::TextureId,
    texture_uv: Rect,
    source_uv: PreviewUvRect,
}

impl From<CropPicture> for PreviewDetailImage {
    fn from(crop: CropPicture) -> Self {
        Self {
            texture_id: crop.texture,
            texture_uv: Rect::from_min_max(
                Pos2::new(crop.texture_uv.min[0], crop.texture_uv.min[1]),
                Pos2::new(crop.texture_uv.max[0], crop.texture_uv.max[1]),
            ),
            source_uv: crop.source_uv,
        }
    }
}

impl PreviewDetailImage {
    /// The original of the last zoomed crop, for Compare
    /// (`PreviewState::compare_original`).
    pub(crate) fn original_of(app: &CalibRawApp) -> Option<Self> {
        app.preview
            .compare_original
            .crop(app.preview.revision)
            .map(Self::from)
    }

    /// The current detail render, or `None` while it belongs to an older revision.
    pub(crate) fn of(app: &CalibRawApp, clipping_texture: Option<egui::TextureId>) -> Option<Self> {
        let detail = app
            .preview
            .detail
            .as_ref()
            .filter(|detail| detail.revision == app.preview.revision)?;
        // While a control is dragged the reduced crop is drawn in the sharp
        // one's place, with its coordinates.
        let texture_id = clipping_texture
            .or_else(|| app.preview.interactive.crop_texture())
            .unwrap_or(detail.pipeline.texture());
        Some(Self {
            texture_id,
            texture_uv: Rect::from_min_max(
                Pos2::new(detail.texture_uv_rect.min[0], detail.texture_uv_rect.min[1]),
                Pos2::new(detail.texture_uv_rect.max[0], detail.texture_uv_rect.max[1]),
            ),
            source_uv: detail.uv_rect,
        })
    }
}

/// Space Crop keeps between the fitted photo and the canvas edge: half a
/// crop handle, in points.
const CROP_HANDLE_CLEARANCE: f32 = 12.0;

/// The size an overlay layout fits the photo to in the tools that show all of
/// it ([`SidebarTab::fits_whole_photo`]): the area it places the photo in,
/// `fit`, with crop handles on the photo's edges clear of what surrounds that
/// area. `None` in the other tools and, without `fit`, on a docked canvas.
fn whole_photo_room(fit: Option<Rect>, sidebar_tab: SidebarTab) -> Option<egui::Vec2> {
    fit.filter(|_| sidebar_tab.fits_whole_photo())
        .map(|fit| fit.shrink(CROP_HANDLE_CLEARANCE).size())
}

/// The photo's size at zoom 1 on a canvas laid out at `canvas_rect`, with
/// the overlay layout's `unobscured` part. `photo_size` gives the shown
/// photo's aspect; `frame` is the export frame drawn around it. The photo
/// and the loading thumbnail before it are fitted alike, so the photo does
/// not move when it arrives.
fn fitted_photo_size(
    canvas_rect: Rect,
    unobscured: Option<Rect>,
    inset: f32,
    photo_size: egui::Vec2,
    frame: Option<ExportFrame>,
    sidebar_tab: SidebarTab,
    crop_preview: bool,
) -> egui::Vec2 {
    // Without a frame, the photo's own aspect and all of the fitted size.
    let (fit_aspect, photo_share) = framed_fit(frame, photo_size.x, photo_size.y);
    // Between an overlay layout's bars and tools, so every edge of the crop
    // can be dragged; Export fits the photo, in its frame, the same way.
    let overlay_fit = unobscured.map(|fit| fit.intersect(canvas_rect));
    if let Some(room) = whole_photo_room(overlay_fit, sidebar_tab) {
        return fitted_image_size(room, fit_aspect) * photo_share;
    }
    // The inset sizes the fitted photo only. Were the viewport inset too, a
    // zoomed photo would show a frame its mask overlays, tools and detail
    // render stop at.
    let inset_rect = canvas_rect.shrink(inset);
    // Crop's handles sit on the photo's edges: the fitted photo keeps half a
    // handle clear of the canvas, so none is cut off. Export shows the photo
    // as zoomed out as Crop does.
    let fit_rect = if crop_preview || sidebar_tab == SidebarTab::Export {
        inset_rect.shrink(CROP_HANDLE_CLEARANCE)
    } else {
        inset_rect
    };
    let portrait = unobscured.is_some() && canvas_rect.height() > canvas_rect.width();
    // On a docked canvas the angle wheel shows under the photo Crop fits.
    let fit_rect = if crop_preview && unobscured.is_none() {
        let room = super::tools::crop_wheel_room(canvas_rect);
        fit_rect.intersect(canvas_rect.shrink2(egui::vec2(0.0, room)))
    } else {
        fit_rect
    };
    if portrait {
        // Portrait has a width-fitted image, independent of the tool sheet.
        egui::vec2(
            fit_rect.width(),
            fit_rect.width() / fit_aspect.max(f32::EPSILON),
        ) * photo_share
    } else {
        fitted_image_size(fit_rect.size(), fit_aspect) * photo_share
    }
}

impl Preview {
    /// Fill the preview area with the backdrop, clip `ui` to it and measure
    /// the canvas.
    pub(crate) fn begin_canvas(
        ui: &mut Ui,
        backdrop: Color32,
        unobscured: Option<Rect>,
    ) -> PreviewCanvas {
        let available = ui.available_size();
        // The fitted photo keeps 18 points clear of a docked canvas's edges
        // where it is an inset surface (desktops and tablets); a phone's
        // flat canvas lets it reach the edges.
        let docked_inset =
            unobscured.is_none() && crate::ui::layout::DockedSurfaces::of(ui.ctx()).inset();
        let inset = if docked_inset { 18.0 } else { 0.0 };
        let preview_size = (available - egui::Vec2::splat(inset * 2.0)).max(egui::Vec2::ZERO);
        // A docked canvas is a rounded surface; the overlay canvas fills
        // the screen.
        let radius = if unobscured.is_some() {
            0
        } else {
            crate::ui::layout::DockedSurfaces::of(ui.ctx()).radius()
        };
        let canvas = ui.available_rect_before_wrap();
        // The panel's clip reaches into the gaps between docked surfaces,
        // where a zoomed photo would show past its canvas and overlays.
        ui.shrink_clip_rect(canvas);
        ui.painter().rect_filled(canvas, radius, backdrop);
        PreviewCanvas {
            available,
            inset,
            preview_size,
            backdrop,
        }
    }

    /// Shows that the photo is opening, or that none is open. Returns the
    /// swipe ([`swipe`]) a drag across an opening photo ends with,
    /// which no tool takes before the photo shows: there is no zoom yet to
    /// leave the fit, and only a second finger or a tab whose tool takes a
    /// drag on the photo keep it from being one.
    pub(crate) fn show_placeholder(
        ui: &mut Ui,
        canvas: PreviewCanvas,
        placeholder: &PreviewPlaceholder<'_>,
        unobscured: Option<Rect>,
    ) -> Option<Swipe> {
        if placeholder.preparing {
            let canvas_rect =
                Rect::from_min_size(ui.available_rect_before_wrap().min, canvas.available);
            let outer_rect = unobscured.unwrap_or(canvas_rect).intersect(canvas_rect);
            let response = ui.interact(outer_rect, navigation_interaction_id(ui), Sense::drag());
            let allowed = !tool_takes_drag(placeholder.sidebar_tab)
                && ui.input(|input| input.multi_touch().is_none());
            let swipe = swipe::follow(
                ui,
                &response,
                allowed,
                SwipeRule::Pager {
                    width: outer_rect.width(),
                },
            );
            let fitted = |canvas_rect: Rect, [width, height]: [u32; 2]| {
                let crop_preview =
                    placeholder.sidebar_tab == SidebarTab::Crop && !placeholder.original_visible;
                fitted_photo_size(
                    canvas_rect,
                    unobscured,
                    canvas.inset,
                    egui::vec2(width as f32, height as f32),
                    placeholder.frame,
                    placeholder.sidebar_tab,
                    crop_preview,
                )
            };
            if show_loading_thumbnail(
                ui,
                placeholder.loading_thumbnail,
                canvas.available,
                unobscured,
                fitted,
            ) {
                return swipe;
            }
            show_centered_preview_message(
                ui,
                canvas.available,
                canvas.backdrop,
                tr("Preparing preview…"),
                None,
                true,
            );
            swipe
        } else {
            show_centered_preview_message(
                ui,
                canvas.available,
                canvas.backdrop,
                tr("No image open"),
                Some(tr("Open a photo from the Library to start developing.")),
                false,
            );
            None
        }
    }

    /// Lay out the canvas, decide which tool owns it and follow a pinch.
    /// Returns `None` when there is no area to show the image in.
    pub(crate) fn begin_viewport(
        ui: &mut Ui,
        canvas: PreviewCanvas,
        input: &PreviewViewportInput,
        area: Option<PhotoArea>,
    ) -> Option<(PreviewViewport, Vec<PreviewViewportAction>)> {
        if canvas.is_empty() || input.pipeline_size.1 == 0 {
            return None;
        }
        let mut actions = Vec::new();
        let (canvas_rect, _) = ui.allocate_exact_size(canvas.available, Sense::hover());
        let unobscured = area.map(|area| area.fit);
        let PhotoArea {
            fit,
            open,
            reach,
            kept,
        } = area.unwrap_or(PhotoArea::clear(canvas_rect));
        let fit_rect = fit.intersect(canvas_rect);
        let outer_rect = open.intersect(canvas_rect);
        let inset_rect = canvas_rect.shrink(canvas.inset);
        // Labels stay out from under a see-through bar the photo reaches.
        let label_rect = outer_rect.intersect(inset_rect);
        let label_rect = super::exposed_canvas(ui.ctx())
            .filter(|_| area.is_some())
            .map_or(label_rect, |clear| label_rect.intersect(clear));
        let source_size = input.source_size.unwrap_or(input.pipeline_size);
        let crop_preview = input.sidebar_tab == SidebarTab::Crop && !input.original_visible;
        let final_geometry_preview =
            !crop_preview && (!input.geometry.is_identity() || input.lens_geometry.is_some());
        let (geometry_width, geometry_height) = if final_geometry_preview {
            input
                .geometry
                .crop_pixel_dimensions(source_size.0, source_size.1)
        } else if crop_preview {
            // The canvas shows the corrected frame, which perspective makes larger than the
            // source and the aspect stretches.
            let [width, height] =
                GeometryMapping::new(input.geometry, source_size.0, source_size.1)
                    .canvas_size()
                    .map(|extent| extent.round().max(1.0) as u32);
            (width, height)
        } else {
            source_size
        };
        let base_size = fitted_photo_size(
            canvas_rect,
            unobscured,
            canvas.inset,
            egui::vec2(geometry_width as f32, geometry_height as f32),
            input.frame,
            input.sidebar_tab,
            crop_preview,
        );
        actions.push(PreviewViewportAction::SetSourceAxesSwapped(
            input.geometry.quarter_turns % 2 == 1,
        ));
        let (zoom, mut center) = match input.pending_view {
            Some(view) => view.navigation(native_zoom_for(geometry_width, base_size, ui.ctx())),
            None => (input.zoom, input.center),
        };
        let zoom = zoom.clamp(MIN_PREVIEW_ZOOM, MAX_PREVIEW_ZOOM);
        clamp_preview_center(&mut center, fit_rect, kept, base_size * zoom);

        let area_picker_canvas =
            area_picker_owns_canvas(input.sidebar_tab, input.area_picker_active);
        let point_color_canvas =
            point_color_picker_owns_canvas(input.sidebar_tab, input.point_color_picker_active);
        if !area_picker_canvas {
            actions.push(PreviewViewportAction::EndAreaPickerDrag);
        }
        let response = Self::canvas_response(
            ui,
            outer_rect,
            input.sidebar_tab,
            area_picker_canvas,
            point_color_canvas,
        );

        let (multi_touch, any_touches) =
            ui.input(|input| (input.multi_touch(), input.any_touches()));
        let multi_touch = multi_touch.filter(|touch| {
            outer_rect.contains(touch.start_pos)
                && !photo_control_contains(ui.ctx(), touch.start_pos)
                && ui.ctx().layer_id_at(touch.start_pos) == Some(ui.layer_id())
        });
        if moduwu_design::Metrics::of(ui.ctx()).touch_layout && any_touches {
            ui.ctx().request_repaint();
        }
        let touch_navigation = if multi_touch.is_some() {
            true
        } else if !any_touches {
            false
        } else {
            input.touch_navigation_active
        };
        actions.push(PreviewViewportAction::SetTouchNavigation(touch_navigation));
        let space_pan = Self::space_pan(ui, &response, input.space_pan_active);
        actions.push(PreviewViewportAction::SetSpacePan(space_pan));

        let mut viewport = PreviewViewport {
            canvas_rect,
            fit_rect,
            outer_rect,
            label_rect,
            reach,
            kept,
            glide: None,
            fit_size: whole_photo_room(area.map(|_| fit_rect), input.sidebar_tab)
                .unwrap_or(inset_rect.size()),
            image_rect: zoomed_image_rect(fit_rect, base_size, zoom, center),
            base_size,
            zoom,
            center,
            source_size,
            geometry_width,
            geometry: input.geometry,
            lens_geometry: input.lens_geometry.clone(),
            sidebar_tab: input.sidebar_tab,
            crop_preview,
            final_geometry_preview,
            area_picker_canvas,
            point_color_canvas,
            touch_navigation,
            space_pan,
            brush_drag: false,
            carousel_grabbed: input.carousel_grabbed,
            frame: input.frame,
            fit_gesture: false,
            moved: false,
            response,
        };
        if area.is_some() {
            viewport.glide_with_placement(ui.ctx());
        }
        if let Some(multi_touch) = multi_touch {
            let previous_touch_center = multi_touch.center_pos - multi_touch.translation_delta;
            viewport.moved |= viewport.transform_about(
                previous_touch_center,
                multi_touch.center_pos,
                multi_touch.zoom_delta,
            );
            viewport.update_image_rect();
        }
        actions.push(PreviewViewportAction::SetNativeZoom(
            viewport.native_zoom(ui.ctx()),
        ));
        // Cancelling a tool gesture reprocesses at the new zoom.
        actions.push(viewport.navigation());
        if multi_touch.is_some() {
            actions.extend(Self::second_finger_cancellation(
                input.sidebar_tab,
                area_picker_canvas,
            ));
        }
        Some((viewport, actions))
    }

    /// Side by side: the other view shows the photo as `viewport` does,
    /// moved by `offset`, and navigates it too, by `response` (its whole
    /// view) and a pinch over it. Both views then show the same part of the
    /// photo. Returns the other view's viewport and its navigation's actions.
    pub(crate) fn navigate_compare_view(
        ui: &Ui,
        viewport: &mut PreviewViewport,
        offset: egui::Vec2,
        response: egui::Response,
        visible_uv: PreviewUvRect,
        shortcuts: &Shortcuts,
    ) -> (PreviewViewport, Vec<PreviewViewportAction>) {
        let mut other = viewport.clone();
        other.canvas_rect = other.canvas_rect.translate(offset);
        other.fit_rect = other.fit_rect.translate(offset);
        other.outer_rect = other.outer_rect.translate(offset);
        other.label_rect = other.label_rect.translate(offset);
        other.image_rect = other.image_rect.translate(offset);
        // The glide is in the edit's view.
        other.glide = None;
        other.response = response;
        // The view only navigates: the tools work in the edit's view.
        other.sidebar_tab = SidebarTab::Adjustments;
        other.area_picker_canvas = false;
        other.point_color_canvas = false;
        other.brush_drag = false;
        other.carousel_grabbed = false;
        other.moved = false;
        let multi_touch = ui.input(|input| input.multi_touch()).filter(|touch| {
            other.outer_rect.contains(touch.start_pos)
                && ui.ctx().layer_id_at(touch.start_pos) == Some(ui.layer_id())
        });
        other.touch_navigation = multi_touch.is_some();
        if let Some(touch) = multi_touch {
            let previous_center = touch.center_pos - touch.translation_delta;
            other.moved |=
                other.transform_about(previous_center, touch.center_pos, touch.zoom_delta);
            other.update_image_rect();
        }
        let mut actions = Self::navigate_viewport(ui, &mut other, visible_uv, false, shortcuts);
        if other.moved {
            viewport.zoom = other.zoom;
            viewport.center = other.center;
            viewport.moved = true;
            viewport.update_image_rect();
            actions.push(viewport.navigation());
        }
        (other, actions)
    }

    /// Holding Space over the preview turns the primary button into a pan
    /// in every tab, as on laptops without a middle button. It arms only
    /// while the button is up, so pressing Space mid-stroke does not cut a
    /// stroke short, and a pan lasts until the button is released.
    pub(super) fn space_pan(ui: &Ui, response: &egui::Response, active: bool) -> bool {
        let text_input = ui.ctx().egui_wants_keyboard_input();
        let (space_down, primary_down, primary_released) = ui.input(|input| {
            (
                input.key_down(egui::Key::Space),
                input.pointer.primary_down(),
                input.pointer.primary_released(),
            )
        });
        let space_held = space_down && !text_input;
        let active = if active {
            // Through the release frame too, so no tool sees the release.
            space_held || primary_down || primary_released
        } else {
            // Never on a release frame: that release ends a tool stroke.
            space_held && !primary_down && !primary_released && response.hovered()
        };
        if active {
            // Keep Space from also activating a focused button.
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Space));
            ui.ctx().set_cursor_icon(if primary_down {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        active
    }

    fn canvas_response(
        ui: &mut Ui,
        interaction_rect: Rect,
        sidebar_tab: SidebarTab,
        area_picker_canvas: bool,
        point_color_canvas: bool,
    ) -> egui::Response {
        let interaction_id = match sidebar_tab {
            SidebarTab::Masks if point_color_canvas => {
                ui.id().with("develop-preview-mask-point-color-interaction")
            }
            SidebarTab::Masks => ui.id().with("develop-preview-mask-interaction"),
            SidebarTab::Inpainting => ui.id().with("develop-preview-inpaint-interaction"),
            SidebarTab::Adjustments if area_picker_canvas => {
                ui.id().with("develop-preview-area-picker-interaction")
            }
            SidebarTab::Adjustments if point_color_canvas => {
                ui.id().with("develop-preview-point-color-interaction")
            }
            _ => navigation_interaction_id(ui),
        };
        // Not focusable: the photo's key surface takes the keyboard
        // (`photo_keys`).
        let interaction_sense = if area_picker_canvas || point_color_canvas {
            Sense::DRAG
        } else {
            Sense::CLICK | Sense::DRAG
        };
        ui.interact(interaction_rect, interaction_id, interaction_sense)
    }

    /// A right-click on the photo opens the menu of the open photo, the one the
    /// Library grid and the filmstrip show for a photo. Crop and Retouch keep the
    /// right button for their tools (removing a guide, setting the source),
    /// and the canvas pickers take no clicks, nor does a brush drag with the
    /// right button. Desktop only: a touch screen holds a finger on the photo
    /// to show the original.
    pub(crate) fn photo_context_menu(
        app: &CalibRawApp,
        viewport: &PreviewViewport,
    ) -> Option<LibraryAction> {
        let right_button_free = !viewport.brush_drag
            && !matches!(
                viewport.sidebar_tab,
                SidebarTab::Crop | SidebarTab::Inpainting
            );
        if !app.caps().is_desktop() || !right_button_free {
            return None;
        }
        moduwu_design::context_menu(&viewport.response, |ui| {
            let Some(asset) = current_photo_asset(app) else {
                ui.close();
                return None;
            };
            photo_actions_menu(ui, app, std::slice::from_ref(&asset), Some(&asset))
        })
        .flatten()
    }

    /// A second finger turns a tool gesture into navigation.
    fn second_finger_cancellation(
        sidebar_tab: SidebarTab,
        area_picker_canvas: bool,
    ) -> Option<PreviewViewportAction> {
        Self::tool_gesture_cancellation(sidebar_tab)
            .or_else(|| area_picker_canvas.then_some(PreviewViewportAction::EndAreaPickerDrag))
    }

    /// Reverts the stroke or drag a press started with the tab's canvas tool.
    pub(crate) fn tool_gesture_cancellation(
        sidebar_tab: SidebarTab,
    ) -> Option<PreviewViewportAction> {
        match sidebar_tab {
            SidebarTab::Masks => Some(PreviewViewportAction::CancelMaskGesture),
            SidebarTab::Crop => Some(PreviewViewportAction::CancelCropDrag),
            SidebarTab::Inpainting => Some(PreviewViewportAction::CancelInpaintStroke),
            _ => None,
        }
    }

    /// The photo's key surface (`keyboard_focus::surface`), which stands in
    /// for the focus while nothing has it. While it has the keyboard and the
    /// photo shows larger than the view, the arrows pan it by a tenth of the
    /// view per press, in place of the previous and next photo keys
    /// ([`arrows_pan_photo`]).
    pub(crate) fn photo_keys(ui: &Ui, viewport: &mut PreviewViewport) {
        /// Part of the view one arrow press pans.
        const PAN_STEP: f32 = 0.1;
        let response = keyboard_focus::surface(
            ui,
            keyboard_focus::FocusRegion::Content,
            egui::Id::new("photo-key-surface"),
            viewport.outer_rect,
            tr("Photo"),
        );
        let pans = response.has_focus() && viewport.larger_than_view();
        ui.ctx()
            .data_mut(|data| data.insert_temp(arrows_pan_photo_id(), pans));
        if !pans {
            return;
        }
        let steps = ui.input_mut(|input| {
            let mut count = |key| input.count_and_consume_key(egui::Modifiers::NONE, key) as f32;
            egui::vec2(
                count(egui::Key::ArrowRight) - count(egui::Key::ArrowLeft),
                count(egui::Key::ArrowDown) - count(egui::Key::ArrowUp),
            )
        });
        // Showing more of the right moves the photo left, as a drag would.
        viewport.pan_by(-steps * viewport.outer_rect.size() * PAN_STEP);
    }

    /// Scroll and pinch zoom, pan, and the double-click fit; then publish the
    /// visible region. `visible_uv` is the region requested last frame.
    pub(crate) fn navigate_viewport(
        ui: &Ui,
        viewport: &mut PreviewViewport,
        visible_uv: PreviewUvRect,
        original_hold_tracking: bool,
        shortcuts: &Shortcuts,
    ) -> Vec<PreviewViewportAction> {
        let mut actions = Vec::new();
        if !viewport.touch_navigation && viewport.response.hovered() {
            Self::scroll_at_pointer(ui, viewport);
        }
        if !viewport.touch_navigation {
            Self::zoom_with_keyboard(ui, viewport, shortcuts);
        }
        Self::pan(ui, viewport, original_hold_tracking);
        viewport.fit_gesture = !viewport.area_picker_canvas
            && !viewport.point_color_canvas
            && !viewport.touch_navigation
            && moduwu_design::double_tapped(&viewport.response);
        if viewport.fit_gesture {
            // Cancelling reprocesses at the zoom before the fit.
            actions.push(viewport.navigation());
            actions.extend([
                PreviewViewportAction::CancelMaskGesture,
                PreviewViewportAction::CancelInpaintStroke,
                PreviewViewportAction::CancelCropDrag,
            ]);
            Self::toggle_fit(ui, viewport);
        }
        actions.push(viewport.navigation());

        viewport.update_image_rect();
        // The fitted image continues behind tools; spend the detail budget on
        // the exposed image, not the pixels hidden by the overlay surfaces.
        let visible_screen = viewport.outer_rect.intersect(viewport.image_rect);
        let pixels_per_point = physical_pixels_per_point(ui.ctx());
        actions.push(PreviewViewportAction::SetViewportPixels {
            visible: physical_pixel_size(visible_screen.size(), pixels_per_point),
            // The fitted image can be taller than the exposed canvas (a
            // portrait phone fits it by width); the proxy covers the whole
            // image, so it is sized from the full layout.
            fitted: physical_pixel_size(viewport.base_size, pixels_per_point),
        });
        let new_visible_uv = Self::visible_source_uv(viewport, visible_screen);
        if preview_uv_changed(visible_uv, new_visible_uv) {
            actions.push(PreviewViewportAction::SetVisibleUv(new_visible_uv));
            viewport.moved = true;
        }
        if viewport.moved {
            actions.push(PreviewViewportAction::NoteMotion);
        }
        actions
    }

    /// The swipe ([`swipe`]) a drag across the photo ends with, once
    /// navigated: one that would pan the photo (no tool, second finger or
    /// Space takes it) at fit throughout, during which the hold never showed
    /// the original (`original_shown`).
    pub(crate) fn photo_swipe(
        ui: &Ui,
        viewport: &PreviewViewport,
        original_shown: bool,
    ) -> Option<Swipe> {
        let allowed = zoom_is_fit(viewport.zoom)
            && viewport.primary_drag_pans()
            && !viewport.space_pan
            && !original_shown;
        swipe::follow(
            ui,
            &viewport.response,
            allowed,
            SwipeRule::Pager {
                width: viewport.outer_rect.width(),
            },
        )
    }

    /// A mouse wheel zooms at the pointer and a touchpad's two-finger scroll
    /// pans; a pinch or the zoom modifier with either zooms at the pointer.
    fn scroll_at_pointer(ui: &Ui, viewport: &mut PreviewViewport) {
        let scroll = super::scroll_source::frame_scroll(ui.ctx());
        let (smooth_scroll_y, pinch_zoom) =
            ui.input(|input| (input.smooth_scroll_delta.y, input.zoom_delta()));
        // egui's smoothed delta also carries the touchpad's scroll.
        let scroll_y = if scroll.source == Some(super::scroll_source::ScrollSource::Touchpad) {
            0.0
        } else {
            smooth_scroll_y
        };
        if scroll_y.abs() > 0.01 || (pinch_zoom - 1.0).abs() > f32::EPSILON {
            let pointer = ui
                .input(|input| input.pointer.hover_pos())
                .unwrap_or(viewport.outer_rect.center());
            viewport.moved |=
                viewport.transform_about(pointer, pointer, (scroll_y * 0.0018).exp() * pinch_zoom);
        }
        viewport.pan_by(scroll.touchpad_pan);
    }

    /// The zoom shortcuts (Ctrl/Cmd +/-, 1 and 0 by default) step the zoom,
    /// show 100% (1:1) and fit. Steps and 100% keep the pointer's pixel in
    /// place when the pointer is over the preview, otherwise the preview's
    /// centre.
    fn zoom_with_keyboard(ui: &Ui, viewport: &mut PreviewViewport, shortcuts: &Shortcuts) {
        let focus = crate::ui::keyboard_focus::key_focus(ui.ctx());
        let Some(zoom) = ui.input_mut(|input| keyboard_zoom(input, shortcuts, focus)) else {
            return;
        };
        let anchor = ui
            .input(|input| input.pointer.hover_pos())
            .filter(|pointer| viewport.outer_rect.contains(*pointer))
            .unwrap_or(viewport.outer_rect.center());
        let factor = match zoom {
            KeyboardZoom::Step(factor) => factor,
            KeyboardZoom::Native => {
                viewport
                    .native_zoom(ui.ctx())
                    .clamp(MIN_PREVIEW_ZOOM, MAX_PREVIEW_ZOOM)
                    / viewport.zoom
            }
            KeyboardZoom::Fit => {
                viewport.zoom = 1.0;
                viewport.center = [0.5, 0.5];
                viewport.moved = true;
                return;
            }
        };
        viewport.moved |= viewport.transform_about(anchor, anchor, factor);
    }

    fn pan(ui: &Ui, viewport: &mut PreviewViewport, original_hold_tracking: bool) {
        let response = &viewport.response;
        let pan_with_primary = viewport.primary_drag_pans()
            && !original_hold_tracking
            && response.dragged_by(egui::PointerButton::Primary);
        let pan_with_middle =
            !viewport.touch_navigation && response.dragged_by(egui::PointerButton::Middle);
        let pan_with_space =
            viewport.space_pan && response.dragged_by(egui::PointerButton::Primary);
        if pan_with_primary || pan_with_middle || pan_with_space {
            viewport.pan_by(ui.input(|input| input.pointer.delta()));
        }
    }

    /// Return to the fitted view, or from it zoom to native pixels at the pointer.
    fn toggle_fit(ui: &Ui, viewport: &mut PreviewViewport) {
        if (viewport.zoom - 1.0).abs() > 0.0005 {
            viewport.zoom = 1.0;
            viewport.center = [0.5, 0.5];
        } else {
            let native_zoom = viewport.native_zoom(ui.ctx()).clamp(1.0, MAX_PREVIEW_ZOOM);
            let pointer = viewport
                .response
                .interact_pointer_pos()
                .unwrap_or(viewport.outer_rect.center());
            viewport.transform_about(pointer, pointer, native_zoom);
        }
        viewport.moved = true;
    }

    fn visible_source_uv(viewport: &PreviewViewport, visible_screen: Rect) -> PreviewUvRect {
        let image_rect = viewport.image_rect;
        if viewport.crop_preview {
            crop_workspace_visible_source_uv(
                image_rect,
                visible_screen,
                viewport.geometry,
                viewport.lens_geometry.as_deref(),
                viewport.source_size.0,
                viewport.source_size.1,
            )
        } else if viewport.final_geometry_preview {
            viewport.projection().visible_source_uv(visible_screen)
        } else {
            PreviewUvRect {
                min: [
                    ((visible_screen.left() - image_rect.left()) / image_rect.width().max(1.0))
                        .clamp(0.0, 1.0),
                    ((visible_screen.top() - image_rect.top()) / image_rect.height().max(1.0))
                        .clamp(0.0, 1.0),
                ],
                max: [
                    ((visible_screen.right() - image_rect.left()) / image_rect.width().max(1.0))
                        .clamp(0.0, 1.0),
                    ((visible_screen.bottom() - image_rect.top()) / image_rect.height().max(1.0))
                        .clamp(0.0, 1.0),
                ],
            }
        }
    }

    /// Paint the developed image and, over it, the current detail render.
    pub(crate) fn paint_preview_image(
        ui: &Ui,
        viewport: &PreviewViewport,
        texture_id: egui::TextureId,
        detail: Option<&PreviewDetailImage>,
    ) {
        let projection = viewport.projection();
        let painter = ui.painter_at(viewport.canvas_rect);
        let photo = viewport.image_rect.intersect(viewport.canvas_rect);
        super::remember_painted_photo(ui.ctx(), Some(photo));
        viewport.remember_shown(ui.ctx());
        crate::ui::guide::anchors::mark_rect(
            ui.ctx(),
            crate::ui::guide::Anchor::Photo,
            photo.intersect(ui.clip_rect()),
        );
        let full_texture = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        if viewport.crop_preview {
            paint_crop_workspace_texture(
                ui,
                texture_id,
                projection,
                full_texture,
                [0.0, 0.0, 1.0, 1.0],
            );
        } else if viewport.final_geometry_preview {
            paint_final_geometry_texture(
                ui,
                texture_id,
                projection,
                full_texture,
                [0.0, 0.0, 1.0, 1.0],
            );
        } else {
            painter.image(
                texture_id,
                viewport.image_rect,
                full_texture,
                Color32::WHITE,
            );
        }

        if let Some(detail) = detail {
            Self::paint_picture(ui, viewport, detail);
        }
    }

    /// Paints `layer`, a picture the canvas showed before, over the developed
    /// image and at the same place.
    pub(crate) fn paint_fade_layer(ui: &mut Ui, viewport: &PreviewViewport, layer: FadeLayer) {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
        ui.multiply_opacity(layer.opacity);
        let shown = Self::visible_source_uv(
            viewport,
            viewport.image_rect.intersect(viewport.canvas_rect),
        );
        // One picture over the other would hide more than the layer's opacity.
        if !layer.crop.is_some_and(|crop| crop.source_uv.covers(shown)) {
            let whole = PreviewDetailImage {
                texture_id: layer.whole,
                texture_uv: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                source_uv: PreviewUvRect::FULL,
            };
            Self::paint_picture(&ui, viewport, &whole);
        }
        if let Some(crop) = layer.crop {
            Self::paint_picture(&ui, viewport, &crop.into());
        }
    }

    /// Paints `picture` where its part of the photo is.
    fn paint_picture(ui: &Ui, viewport: &PreviewViewport, picture: &PreviewDetailImage) {
        let PreviewUvRect { min, max } = picture.source_uv;
        if viewport.crop_preview || viewport.final_geometry_preview {
            paint_projected_texture(
                ui,
                picture.texture_id,
                viewport
                    .layout()
                    .projection(viewport.geometry, viewport.lens_geometry.as_deref()),
                picture.texture_uv,
                [min[0], min[1], max[0], max[1]],
                viewport.crop_preview,
            );
        } else {
            let rect = Rect::from_min_max(
                normalized_to_screen(viewport.image_rect, min),
                normalized_to_screen(viewport.image_rect, max),
            );
            ui.painter_at(viewport.canvas_rect).image(
                picture.texture_id,
                rect,
                picture.texture_uv,
                Color32::WHITE,
            );
        }
    }

    /// Run the crop tool, label the canvas, then run and paint the other
    /// tools that own the canvas. The tool handlers still take the app.
    pub(crate) fn show_preview_tools(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        viewport: &PreviewViewport,
    ) {
        let layout = viewport.layout();
        let drawing = viewport.drawing_layout(ui.ctx());
        let gesture_free = !viewport.navigating()
            && !viewport.brush_drag
            && !app.preview.original_hold_owns_touch();
        if viewport.crop_preview {
            // The canvas clear of the overlay layouts' bars and sheet.
            let canvas = super::exposed_canvas(ui.ctx()).map_or(viewport.canvas_rect, |exposed| {
                exposed.intersect(viewport.canvas_rect)
            });
            let wheel = tools::crop_wheel_rect(ui.ctx(), canvas);
            if gesture_free {
                Self::handle_crop_interaction(ui, app, layout, wheel);
            }
            Self::paint_crop_overlay(ui, app, layout);
            if gesture_free {
                Self::show_turn_cursor(ui, app.develop_ui.crop_turn, |point| {
                    Self::press_turns_photo(ui, app, layout, wheel, point)
                });
            }
            // Last, so it lies over the photo and takes the presses on it.
            if let Some(wheel) = wheel {
                let rotation = app.develop.geometry.rotation_degrees;
                if let Some(action) = Self::crop_wheel_action(ui, wheel, rotation, gesture_free) {
                    app.apply_crop_wheel_action(action);
                }
            }
        }

        if app.preview.original_visible() {
            paint_original_label(&ui.painter_at(viewport.canvas_rect), viewport.label_rect);
        }
        // Full screen shows no tool.
        if app.preview.original_visible() || app.full_screen() {
            return;
        }

        let response = &viewport.response;
        if app.ui.sidebar_tab == SidebarTab::Inpainting && gesture_free {
            Self::handle_inpaint_interaction(ui, app, frame, drawing, response);
        }
        Self::paint_inpaint_overlay(ui, app, drawing);

        if viewport.area_picker_canvas {
            if !viewport.touch_navigation && !viewport.space_pan {
                Self::handle_area_picker(ui, app, layout, response);
            }
            Self::paint_area_picker(ui, app, layout);
        }

        if viewport.point_color_canvas {
            if !viewport.touch_navigation && !viewport.space_pan {
                Self::handle_point_color_picker(ui, app, frame, layout, response);
            }
            Self::paint_point_color_picker(ui, app, layout, response);
        }

        if app.ui.sidebar_tab == SidebarTab::Masks {
            if gesture_free && !viewport.point_color_canvas {
                let actions =
                    Self::mask_tool_actions(ui, &tools::MaskToolInput::of(app), drawing, response);
                app.apply_mask_tool_actions(ui.ctx(), frame, actions);
            }
            Self::paint_mask_overlay(ui, app, drawing);
            Self::paint_tool_hint(ui, app, drawing);
        }

        Self::paint_focus_depth_overlay(ui, app, layout);
        if app.measuring_focus() {
            Self::paint_focus_progress(ui, layout);
        }

        // Effect controls go last: drawn over the mask overlay, and their
        // handles sit above the canvas response, so they take the pointer and
        // scroll.
        if gesture_free
            && !viewport.crop_preview
            && !viewport.area_picker_canvas
            && !viewport.point_color_canvas
        {
            let screen_layout =
                moduwu_design::ScreenLayout::from_size(ui.ctx().content_rect().size());
            let input = tools::EffectHandleInput::of(ui.ctx(), app, screen_layout);
            if !input.is_empty() {
                let actions = Self::effect_handle_actions(ui, &input, layout);
                if !actions.is_empty() && ui.input(|input| input.pointer.primary_down()) {
                    crate::app::canvas_gesture::claim_photo(ui.ctx());
                }
                app.apply_effect_handle_actions(actions);
            }
        }

        // The export watermark and carousel show only beside the Export panel;
        // they are not part of the edit.
        if app.ui.sidebar_tab == SidebarTab::Export {
            // The watermark sits on each slide, or on the photo, also inside
            // an export frame, as the export places it.
            let watermark_frames = |app: &CalibRawApp| -> Vec<Rect> {
                match &app.carousel_view().layout {
                    Some(stencil) => tools::carousel_slide_rects(stencil, layout).collect(),
                    None => vec![layout.image_rect],
                }
            };
            // The watermark goes first: it lies over the carousel stencil and
            // takes the presses on it.
            let mut watermark_tool = if gesture_free {
                Self::watermark_tool_action(
                    ui,
                    app.export.watermark.view(),
                    &watermark_frames(app),
                    layout,
                )
            } else {
                tools::WatermarkToolOutput::default()
            };
            if let Some(action) = watermark_tool.action.take() {
                app.apply_watermark_action(action);
            }
            let carousel = app.carousel_view();
            if let Some(stencil) = &carousel.layout {
                // A drag in progress still ends where the watermark is.
                if carousel.grab.is_some() || !watermark_tool.engaged {
                    let action = Self::carousel_tool_action(
                        ui,
                        stencil,
                        carousel.grab,
                        layout,
                        gesture_free,
                    );
                    if let Some(action) = action {
                        app.apply_carousel_action(action);
                    }
                }
            }
            if let Some(frame) = app.previewed_frame() {
                Self::paint_frame(ui, frame, layout);
            }
            let watermark = app.export.watermark.view();
            for (index, frame) in watermark_frames(app).into_iter().enumerate() {
                Self::paint_watermark(ui, watermark, frame, index, &watermark_tool, layout);
            }
            if let Some(stencil) = &app.carousel_view().layout {
                Self::paint_carousel(ui, stencil, layout);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum KeyboardZoom {
    /// Multiply the zoom by this factor.
    Step(f32),
    Fit,
    /// 100%: one photo pixel per physical screen pixel.
    Native,
}

fn arrows_pan_photo_id() -> egui::Id {
    egui::Id::new("arrows-pan-photo")
}

/// Whether the arrows pan the photo, as its key surface had the keyboard and
/// the photo showed larger than the view on the last frame
/// ([`Preview::photo_keys`]); the previous and next photo keys wait then.
pub(crate) fn arrows_pan_photo(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp(arrows_pan_photo_id()))
        .unwrap_or(false)
}

/// Consumes the preview zoom shortcuts. By default they are Ctrl/Cmd +/-
/// (egui's interface-zoom shortcuts, which CalibRaw disables), Ctrl/Cmd 0
/// and Ctrl/Cmd 1.
pub(super) fn keyboard_zoom(
    input: &mut egui::InputState,
    shortcuts: &Shortcuts,
    focus: KeyFocus,
) -> Option<KeyboardZoom> {
    const STEP: f32 = 1.25;

    if shortcuts.consume(input, ShortcutAction::ZoomFit, focus) {
        return Some(KeyboardZoom::Fit);
    }
    if shortcuts.consume(input, ShortcutAction::ZoomNative, focus) {
        return Some(KeyboardZoom::Native);
    }
    // Zoom in and out pressed in one frame cancel out.
    let zoom_in = shortcuts.consume(input, ShortcutAction::ZoomIn, focus);
    match (
        zoom_in,
        shortcuts.consume(input, ShortcutAction::ZoomOut, focus),
    ) {
        (true, false) => Some(KeyboardZoom::Step(STEP)),
        (false, true) => Some(KeyboardZoom::Step(STEP.recip())),
        _ => None,
    }
}

/// "Original" while the unedited image shows, unless the Compare chip over
/// the photo already says so.
fn paint_original_label(painter: &egui::Painter, outer_rect: Rect) {
    if super::photo_control(painter.ctx()).is_none() {
        painter.text(
            outer_rect.right_top() + egui::vec2(-12.0, 12.0),
            egui::Align2::RIGHT_TOP,
            tr("Original"),
            egui::FontId::proportional(12.0),
            Color32::WHITE,
        );
    }
}
