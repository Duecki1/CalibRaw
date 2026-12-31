//! The cross-fade between the edit and the original, when Compare's Full view
//! or a touch hold switches the preview from one to the other.
//!
//! Both are rendered in the same graphs, one after the other
//! (`sync_original_preview`). What the canvas shows is copied first, a frame
//! before the other is rendered: the canvas paints the copy over the preview
//! until that render is complete, however long a worker takes for it, and
//! then fades the copy out. A switch back meanwhile starts from the mix on
//! screen.

use super::*;
use crate::ui::guide::motion;

/// How long the fade takes, in seconds.
const FADE_SECONDS: f32 = 0.22;
/// The longest the fade waits for the other picture while no worker renders,
/// in seconds of input time: whatever keeps it from completing, the preview
/// shows it by then.
const LONGEST_IDLE_WAIT: f64 = 2.0;

/// See the module documentation.
#[derive(Default)]
pub(crate) struct OriginalFade {
    /// The next render switches between the edit and the original.
    due: bool,
    running: Option<Fade>,
}

struct Fade {
    /// The source the pictures show (`PreviewState::revision`).
    revision: u64,
    /// What was on the canvas.
    from: FadePicture,
    /// The picture that was fading out over `from`, and its opacity then.
    over: Option<(FadePicture, f32)>,
    /// The opacity `from` fades out from: its share of the mix on screen.
    share: f32,
    progress: Progress,
}

#[derive(Clone, Copy)]
enum Progress {
    /// The other picture is not complete; since when no worker renders, in
    /// input time.
    Waiting(Option<f64>),
    /// Fading since this input time.
    Fading(f64),
}

/// A picture the canvas showed: the whole photo and the zoomed crop over it.
struct FadePicture {
    whole: WholePicture,
    crop: Option<CropCopy>,
}

enum WholePicture {
    Fitted(ShownTexture),
    /// The full-resolution render that stood in for it.
    FullResolution(egui::TextureHandle),
}

struct CropCopy {
    texture: ShownTexture,
    uv_rect: PreviewUvRect,
    texture_uv_rect: PreviewUvRect,
}

/// A picture to paint over the preview at `opacity`.
pub(crate) struct FadeLayer {
    pub(crate) whole: egui::TextureId,
    pub(crate) crop: Option<CropPicture>,
    pub(crate) opacity: f32,
}

impl FadePicture {
    fn layer(&self, opacity: f32) -> FadeLayer {
        FadeLayer {
            whole: match &self.whole {
                WholePicture::Fitted(texture) => texture.texture(),
                WholePicture::FullResolution(texture) => texture.id(),
            },
            crop: self.crop.as_ref().map(|crop| CropPicture {
                texture: crop.texture.texture(),
                texture_uv: crop.texture_uv_rect,
                source_uv: crop.uv_rect,
            }),
            opacity,
        }
    }
}

impl OriginalFade {
    /// The preview switches between the edit and the original with its next
    /// render.
    pub(super) fn switch(&mut self) {
        self.due = true;
    }

    /// Whether the preview is about to switch and nothing was copied yet.
    pub(in crate::app) fn is_due(&self) -> bool {
        self.due
    }

    /// Ends the fade; its textures are retired.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// How opaque `from` still is, of its whole share, `seconds` into the fade:
/// eased at both ends.
fn remaining(seconds: f32) -> f32 {
    1.0 - egui::emath::easing::cubic_in_out((seconds / FADE_SECONDS).clamp(0.0, 1.0))
}

impl CalibRawApp {
    /// Copies what the canvas shows, if the render about to start switches
    /// between the edit and the original. Returns whether that render waits
    /// a frame, in which the canvas paints the copy over it.
    pub(super) fn begin_original_fade(&mut self, frame: &eframe::Frame) -> bool {
        if !self.preview.original_fade.due {
            return false;
        }
        if !self.fades_to_original() {
            self.preview.original_fade.clear();
            return false;
        }
        let from = match &self.preview.original_fade.running {
            // The switch before this one was never shown: the canvas still
            // shows what it started from.
            Some(fade) if matches!(fade.progress, Progress::Waiting(_)) => {
                self.preview.original_fade.due = false;
                return false;
            }
            // While the switch is due, as that keeps the full-resolution
            // picture on the canvas.
            _ => self.copy_shown_picture(frame),
        };
        let revision = self.preview.revision;
        let now = self.egui_ctx.input(|input| input.time);
        let previous = std::mem::take(&mut self.preview.original_fade).running;
        let Some(from) = from else {
            return false;
        };
        let over = previous
            .filter(|fade| fade.revision == revision)
            .and_then(|fade| match fade.progress {
                Progress::Fading(since) => {
                    let opacity = fade.share * remaining((now - since) as f32);
                    Some((fade.from, opacity))
                }
                Progress::Waiting(_) => None,
            });
        self.preview.original_fade.running = Some(Fade {
            revision,
            from,
            share: 1.0 - over.as_ref().map_or(0.0, |(_, opacity)| *opacity),
            over,
            progress: Progress::Waiting(None),
        });
        true
    }

    /// Whether a switch fades, from what the graphs show.
    fn fades_to_original(&self) -> bool {
        let preview = &self.preview;
        motion::enabled(&self.egui_ctx)
            // The clipping warnings and the reduced preview of a drag are
            // other textures than the copy is taken from.
            && !preview.clipping.enabled()
            && !preview.interactive.visible()
            // Split view showed the original on one side already.
            && (self.compare_paints_original()
                || preview.compare_original.fitted(preview.revision).is_none())
    }

    /// Copies of the whole photo and the zoomed crop as the canvas shows
    /// them; `None` while a worker has a graph, whose output it may be
    /// writing.
    fn copy_shown_picture(&self, frame: &eframe::Frame) -> Option<FadePicture> {
        let render_state = frame.wgpu_render_state()?;
        let copy = |gpu: &RawGpuPipeline| {
            let picture = self.new_picture([gpu.width, gpu.height], render_state);
            picture.show(gpu, &render_state.device, &render_state.queue);
            picture
        };
        let fitted = self.preview.pipeline()?;
        let crop = match self
            .preview
            .detail
            .as_ref()
            .filter(|detail| detail.revision == self.preview.revision)
        {
            Some(detail) => Some(CropCopy {
                texture: copy(detail.pipeline.gpu()?),
                uv_rect: detail.uv_rect,
                texture_uv_rect: detail.texture_uv_rect,
            }),
            None => None,
        };
        let whole = match self.full_resolution_picture() {
            Some(texture) => WholePicture::FullResolution(texture.clone()),
            None => WholePicture::Fitted(copy(fitted)),
        };
        Some(FadePicture { whole, crop })
    }

    /// Whether the graphs show what was last switched to.
    fn original_switch_complete(&self) -> bool {
        let preview = &self.preview;
        preview.original_rendered_state == Some((preview.original_requested, preview.revision))
            && !preview.fitted_rendering()
            && !preview.crop_edit_rendering()
            // What the crop owes is the edit's, which waits while the
            // original shows.
            && (preview.original_requested
                || preview.detail.is_none()
                || preview.detail_pending_stage.is_none())
    }

    /// What the fade paints over the preview this frame, from the bottom up.
    pub(in crate::app) fn advance_original_fade(&mut self, ctx: &egui::Context) -> Vec<FadeLayer> {
        let now = ctx.input(|input| input.time);
        let complete = self.original_switch_complete();
        let rendering = self.preview.worker_rendering();
        let revision = self.preview.revision;
        let running = &mut self.preview.original_fade.running;
        let Some(fade) = running.as_mut().filter(|fade| fade.revision == revision) else {
            *running = None;
            return Vec::new();
        };
        let since = match &mut fade.progress {
            Progress::Fading(since) => *since,
            Progress::Waiting(idle_since) => {
                if rendering {
                    *idle_since = None;
                }
                let idle = now - *idle_since.get_or_insert(now);
                if !complete && idle < LONGEST_IDLE_WAIT {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return std::iter::once(fade.from.layer(1.0))
                        .chain(
                            fade.over
                                .as_ref()
                                .map(|(picture, opacity)| picture.layer(*opacity)),
                        )
                        .collect();
                }
                fade.progress = Progress::Fading(now);
                fade.over = None;
                now
            }
        };
        let opacity = fade.share * remaining((now - since) as f32);
        if opacity <= 0.0 {
            *running = None;
            return Vec::new();
        }
        ctx.request_repaint();
        vec![fade.from.layer(opacity)]
    }
}
