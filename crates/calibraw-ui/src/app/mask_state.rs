//! Mask editing state: drags, touch gestures, overlays and AI mask targets.

use super::*;
use crate::i18n::tr;
use crate::pipeline::MaskNames;

/// What new masks, components and copies are called, in the active language.
pub(crate) fn mask_names() -> MaskNames {
    MaskNames {
        mask: tr("Mask {number}"),
        component: |kind| tr(kind.label()),
        copy: tr("{name} Copy"),
        numbered_copy: tr("{name} Copy {number}"),
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum MaskDragState {
    Create([f32; 2]),
    MoveRadial {
        pointer: [f32; 2],
        center: [f32; 2],
    },
    ResizeRadial {
        axis: usize,
    },
    RotateRadial {
        pointer_angle: f32,
        rotation: f32,
    },
    MoveLinear {
        pointer: [f32; 2],
        start: [f32; 2],
        end: [f32; 2],
    },
    LinearStart,
    LinearEnd,
    RotateLinear {
        pointer_angle: f32,
        start: [f32; 2],
        end: [f32; 2],
    },
    AddPathPoint {
        index: usize,
        anchor: [f32; 2],
    },
    MovePathPoint {
        index: usize,
    },
    MovePathHandle {
        index: usize,
        outgoing: bool,
    },
    CreatePathHandles {
        index: usize,
    },
}

#[derive(Clone)]
pub(crate) struct MaskTouchGestureBackup {
    pub(super) mask_index: usize,
    pub(super) component_index: usize,
    pub(super) geometry: MaskGeometry,
    pub(super) subject_refinement: Option<SubjectRefinement>,
    pub(super) object_cache: Option<(ObjectTarget, ObjectInferenceCache)>,
}

/// A component just added that is drawn on the photo. The Portrait sheet
/// folds to its handle and the mask strip while it waits, so the photo is
/// free to draw on ([`crate::ui::develop_viewport`]).
///
/// The wait ends once a shape drawn in one gesture is there: a radial or
/// linear gradient, an object's first stroke or a colour range's sample. A
/// brush or path takes many strokes or points, so its wait lasts until the
/// user unfolds the sheet. Selecting anything else, or leaving Masks, ends
/// it too ([`CalibRawApp::settle_awaiting_draw`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AwaitingDraw {
    mask_index: usize,
    component_index: usize,
    kind: MaskKind,
}

impl AwaitingDraw {
    /// The wait for the stack's selected component, just added as `kind`;
    /// `None` for a kind with nothing to draw, such as the AI masks.
    pub(super) fn of_new(stack: &MaskStack, kind: MaskKind) -> Option<Self> {
        let drawn = matches!(
            kind,
            MaskKind::Radial
                | MaskKind::Linear
                | MaskKind::Path
                | MaskKind::Brush
                | MaskKind::Object
                | MaskKind::ColorRange
        );
        let (mask_index, component_index) = stack.selected_mask.zip(stack.selected_component)?;
        drawn.then_some(Self {
            mask_index,
            component_index,
            kind,
        })
    }

    /// Whether the wait goes on: its component is still selected and not yet
    /// drawn. `gesture` says a press on the photo still runs, which the shape
    /// is drawn by until it lifts.
    pub(super) fn holds(self, stack: &MaskStack, gesture: bool) -> bool {
        if stack.selected_mask != Some(self.mask_index)
            || stack.selected_component != Some(self.component_index)
        {
            return false;
        }
        let Some(component) = stack
            .selected_component()
            .filter(|component| component.kind == self.kind)
        else {
            return false;
        };
        let drawn = match &component.geometry {
            MaskGeometry::Radial { initialized, .. } | MaskGeometry::Linear { initialized, .. } => {
                *initialized
            }
            MaskGeometry::Object { strokes, .. } => !strokes.is_empty(),
            MaskGeometry::ColorRange { sampled, .. } => *sampled,
            _ => false,
        };
        gesture || !drawn
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MaskOverlayBlink {
    #[default]
    GroupTwice,
    ComponentThenGroup,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct AiMaskTarget {
    pub(super) mask_index: usize,
    pub(super) component_index: usize,
    pub(super) kind: MaskKind,
    pub(super) geometry: MaskGeometry,
}

/// What a coverage overlay shows: the selected mask's sub-mask, or the whole
/// group (`component_index: None`), at a mask revision, over a `region` of a
/// source of `full_size` pixels at a texture size, in lens-corrected space or
/// not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CoverageKey {
    pub(crate) mask_index: usize,
    pub(crate) component_index: Option<usize>,
    pub(crate) revision: u64,
    pub(crate) region: OverlayRasterKey,
    pub(crate) full_size: [u32; 2],
    pub(crate) corrected_space: bool,
}

impl CoverageKey {
    /// Whether `other` shows the same coverage, perhaps of an older revision
    /// or another region.
    pub(crate) fn same_target(self, other: Self) -> bool {
        self.mask_index == other.mask_index && self.component_index == other.component_index
    }

    /// Whether `other` shows the same coverage of the same photo, at the same
    /// revision and in the same space: only its region may differ.
    pub(crate) fn same_coverage(self, other: Self) -> bool {
        Self {
            region: other.region,
            ..self
        } == other
    }

    /// The same coverage over the whole photo, at most `edge` pixels long.
    pub(crate) fn whole_photo(self, edge: u32) -> Self {
        let [width, height] = self.full_size.map(|side| side.max(1));
        let scale = (f64::from(edge) / f64::from(width.max(height))).min(1.0);
        let scaled = |side: u32| (f64::from(side) * scale).round().max(1.0) as u32;
        Self {
            region: OverlayRasterKey {
                source_x: 0,
                source_y: 0,
                source_width: width,
                source_height: height,
                texture_width: scaled(width),
                texture_height: scaled(height),
            },
            ..self
        }
    }
}

/// The selected mask's coverage overlay texture and the draw that replaces
/// it.
///
/// Drawing the coverage at the canvas's physical resolution takes a phone
/// CPU long enough to stall the frame, so the costly overlays are drawn on a
/// worker (`request`) and the last texture stays on screen until it lands;
/// quick ones are drawn in the frame (`set`). One draw is
/// in flight at a time: a key that changes meanwhile (a pan, a zoom) is
/// drawn once the current draw finishes, so a gesture never queues work.
///
/// The texture covers the part of the photo in view when it was asked for. A
/// coarse texture of the `whole` photo stands in for the parts a zoom or pan
/// uncovers before the next draw lands.
#[derive(Default)]
pub(crate) struct CoverageOverlay {
    texture: Option<CoverageTexture>,
    whole: Option<CoverageTexture>,
    job: Option<CoverageJob>,
}

struct CoverageTexture {
    texture: egui::TextureHandle,
    key: CoverageKey,
    /// The neutral raster is retained so a tint change can reuse its alpha
    /// immediately, even if another coverage raster is already on a worker.
    auto: Arc<egui::ColorImage>,
    tint: Option<egui::Color32>,
}

impl CoverageTexture {
    /// Shows `image`, drawn for `key`, in `slot`, reusing its texture.
    fn install(
        slot: &mut Option<Self>,
        ctx: &egui::Context,
        key: CoverageKey,
        image: egui::ColorImage,
    ) {
        let auto = Arc::new(image);
        match slot {
            Some(shown) => {
                shown
                    .texture
                    .set(Arc::clone(&auto), egui::TextureOptions::LINEAR);
                shown.auto = auto;
                shown.key = key;
                shown.tint = None;
            }
            None => {
                let texture = ctx.load_texture(
                    "selected-mask-coverage",
                    Arc::clone(&auto),
                    egui::TextureOptions::LINEAR,
                );
                *slot = Some(Self {
                    texture,
                    key,
                    auto,
                    tint: None,
                });
            }
        }
    }

    /// The texture in the display `tint`, which only a group's coverage takes.
    fn tinted(&mut self, tint: Option<egui::Color32>) -> egui::TextureId {
        let tint = tint.filter(|_| self.key.component_index.is_none());
        if self.tint != tint {
            let image = match tint {
                Some(color) => Arc::new(egui::ColorImage::new(
                    self.auto.size,
                    self.auto
                        .pixels
                        .iter()
                        .map(|pixel| {
                            egui::Color32::from_rgba_unmultiplied(
                                color.r(),
                                color.g(),
                                color.b(),
                                pixel.a(),
                            )
                        })
                        .collect(),
                )),
                None => Arc::clone(&self.auto),
            };
            self.texture.set(image, egui::TextureOptions::LINEAR);
            self.tint = tint;
        }
        self.texture.id()
    }
}

/// Which of the overlay's textures a draw is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoverageSlot {
    /// The part of the photo in view, at its display resolution.
    View,
    /// The whole photo, coarse.
    Whole,
}

struct CoverageJob {
    slot: CoverageSlot,
    key: CoverageKey,
    receiver: mpsc::Receiver<egui::ColorImage>,
}

impl CoverageOverlay {
    /// Drops the texture and forgets a draw in flight, whose result is then
    /// discarded.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The last visible coverage of this target, in the current display tint.
    pub(crate) fn texture(
        &mut self,
        key: CoverageKey,
        tint: Option<egui::Color32>,
    ) -> Option<(egui::TextureId, CoverageKey)> {
        let shown = self
            .texture
            .as_mut()
            .filter(|shown| shown.key.same_target(key))?;
        Some((shown.tinted(tint), shown.key))
    }

    /// The coarse coverage of the whole photo, if it is current for `key`.
    pub(crate) fn whole(
        &mut self,
        key: CoverageKey,
        tint: Option<egui::Color32>,
    ) -> Option<egui::TextureId> {
        self.whole
            .as_mut()
            .filter(|whole| whole.key.same_coverage(key))
            .map(|whole| whole.tinted(tint))
    }

    /// Whether the coarse coverage is current for `key`.
    pub(crate) fn has_whole(&self, key: CoverageKey) -> bool {
        self.whole
            .as_ref()
            .is_some_and(|whole| whole.key.same_coverage(key))
    }

    /// The region the last coverage of this target covers.
    pub(crate) fn shown_region(&self, key: CoverageKey) -> Option<OverlayRasterKey> {
        self.texture
            .as_ref()
            .filter(|shown| shown.key.same_target(key))
            .map(|shown| shown.key.region)
    }

    /// Installs a finished draw, if one has landed.
    pub(crate) fn poll(&mut self, ctx: &egui::Context, wanted: CoverageKey) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        match job.receiver.try_recv() {
            Ok(image) if job.key.same_target(wanted) => {
                let (slot, key) = (job.slot, job.key);
                match slot {
                    CoverageSlot::View => self.set(ctx, key, image),
                    CoverageSlot::Whole => {
                        self.job = None;
                        CoverageTexture::install(&mut self.whole, ctx, key, image);
                    }
                }
            }
            Ok(_) => self.job = None,
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.job = None,
        }
    }

    /// Whether the texture of the view shows `key` or a draw of it is in
    /// flight.
    pub(crate) fn has(&self, key: CoverageKey) -> bool {
        self.texture.as_ref().is_some_and(|shown| shown.key == key)
            || self
                .job
                .as_ref()
                .is_some_and(|job| job.slot == CoverageSlot::View && job.key == key)
    }

    /// Shows `image`, drawn for `key`, now. A draw in flight is older and is
    /// forgotten, so it cannot replace this one when it lands.
    pub(crate) fn set(&mut self, ctx: &egui::Context, key: CoverageKey, image: egui::ColorImage) {
        self.job = None;
        CoverageTexture::install(&mut self.texture, ctx, key, image);
    }

    /// Draws `key` with `draw` on a worker, unless a draw is in flight. A
    /// worker that cannot be started leaves the texture as it is, and the
    /// next frame asks again.
    pub(crate) fn request(
        &mut self,
        ctx: &egui::Context,
        key: CoverageKey,
        draw: impl FnOnce() -> egui::ColorImage + Send + 'static,
    ) {
        self.start(ctx, CoverageSlot::View, key, draw);
    }

    /// As [`Self::request`], for the coarse coverage of the whole photo; `key`
    /// is a [`CoverageKey::whole_photo`].
    pub(crate) fn request_whole(
        &mut self,
        ctx: &egui::Context,
        key: CoverageKey,
        draw: impl FnOnce() -> egui::ColorImage + Send + 'static,
    ) {
        self.start(ctx, CoverageSlot::Whole, key, draw);
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        slot: CoverageSlot,
        key: CoverageKey,
        draw: impl FnOnce() -> egui::ColorImage + Send + 'static,
    ) {
        if self.job.is_some() {
            // The first frame after it lands asks again for the newest key.
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("calibraw-mask-coverage".to_owned())
            .spawn(move || {
                // A cleared overlay has dropped the receiver; nothing waits.
                let _ = sender.send(draw());
                repaint.request_repaint();
            });
        if spawned.is_ok() {
            self.job = Some(CoverageJob {
                slot,
                key,
                receiver,
            });
        }
    }
}

pub(crate) struct MaskState {
    pub(crate) stack: MaskStack,
    pub(crate) active_tool: Option<MaskKind>,
    pub(crate) brush_mode: BrushMode,
    pub(crate) subject_refinement_active: bool,
    /// The tool Refine picks its areas with.
    pub(crate) refine_tool: AreaTool,
    pub(crate) refine_pointer: AreaPointer,
    /// Refine's object prompts awaiting selections, as last drawn.
    pub(crate) refine_prompt_overlay: Option<AreaOverlay>,
    /// The refinement area whose handles the pointer can hold, as chosen in
    /// the Refine card or made last.
    pub(crate) selected_refine_area: Option<usize>,
    pub(crate) drag: Option<MaskDragState>,
    pub(crate) last_brush_point: Option<[f32; 2]>,
    /// The new component the Portrait sheet folds for, until it is drawn.
    pub(super) awaiting_draw: Option<AwaitingDraw>,
    pub(crate) touch_gesture_backup: Option<MaskTouchGestureBackup>,
    pub(crate) interaction_dirty_layer: Option<usize>,
    pub(crate) interaction_last_upload: Option<Instant>,
    pub(crate) interaction_has_uncommitted_change: bool,
    pub(crate) overlay_revision: u64,
    pub(crate) coverage: CoverageOverlay,
    pub(crate) overlay_blink: Option<(std::time::Instant, MaskOverlayBlink)>,
    pub(crate) thumbnail_revision: u64,
    pub(crate) thumbnail_group_textures: Vec<egui::TextureHandle>,
    pub(crate) thumbnail_component_mask: Option<usize>,
    pub(crate) thumbnail_component_textures: Vec<egui::TextureHandle>,
    pub(crate) source_cache: Option<MaskRgbImage>,
    /// The capture that will fill `source_cache`.
    pub(crate) source_capture: Option<MaskSourceCapture>,
    pub(crate) subject_cache: Option<MaskImage>,
    pub(crate) sky_cache: Option<MaskImage>,
    pub(crate) depth_cache: Option<SceneDepth>,
    /// The features of the generated masks whose quality setting changed
    /// since the photo opened. The results its edit holds may be of another
    /// quality, so they no longer fill the caches above.
    pub(super) quality_changed: calibraw_ai::AiFeatureSet,
    pub(crate) dirty_layers: [bool; MAX_LOCAL_MASKS],
    pub(crate) detail_dirty_layers: [bool; MAX_LOCAL_MASKS],
    pub(crate) navigation_dirty_layers: [bool; MAX_LOCAL_MASKS],
    /// The layers the reduced drag preview (`interactive_preview`) has yet to
    /// receive. It reads them only while it follows a drag in sync; otherwise
    /// it uploads every mask before it renders again.
    pub(crate) reduced_dirty_layers: [bool; MAX_LOCAL_MASKS],
}

impl MaskState {
    /// Whether a new component waits to be drawn ([`AwaitingDraw`]), so the
    /// Portrait sheet folds for it.
    pub(crate) fn awaits_draw(&self) -> bool {
        self.awaiting_draw.is_some()
    }

    /// Ends the wait, as the user unfolding the sheet does; whether there
    /// was one.
    pub(crate) fn stop_awaiting_draw(&mut self) -> bool {
        self.awaiting_draw.take().is_some()
    }
}
