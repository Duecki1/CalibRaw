//! A small picture of the photo an export renders, which fills in tile by
//! tile: dimmed at first, a faint tint over the tiles a prepass has read, full
//! brightness where the final tiles are done, and a line down the photo while
//! the finished rows are written.
//!
//! It costs the export nothing: the picture is the thumbnail the library
//! already holds, not the export's own pixels, and what is done follows from
//! the counts the export reports anyway. It asks for no repaints; the progress
//! bar beside it keeps the frames coming.

use std::f64::consts::TAU;
use std::sync::Arc;

use eframe::egui::{
    self, pos2, vec2, Color32, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui,
};

use crate::pipeline::{geometry::GeometryMapping, ExportTileLayout, NativeRect};
use crate::ui::guide::motion;
use crate::ui::photo_flight::Thumbnail;

/// Largest height of the view in points. The height does not depend on the
/// photo, so a batch does not resize the panel around it.
const MAX_HEIGHT: f32 = 168.0;
/// Largest share of the window's height, which keeps the progress below the
/// map in view on a phone held sideways.
const MAX_WINDOW_SHARE: f32 = 0.25;
/// Shape of the placeholder while neither the picture nor the tiles are known.
const PLACEHOLDER_ASPECT: f32 = 1.5;
/// How far the picture's aspect may be from the exported photo's, as a share:
/// a camera's preview is often a few pixels wider or narrower than its RAW.
const ASPECT_TOLERANCE: f32 = 0.03;
/// Tint of the picture where nothing is done yet.
const PENDING_TINT: Color32 = Color32::from_gray(80);
const FULL_UV: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
/// Seconds between two beats of the outline around the running tile.
const PULSE_SECONDS: f64 = 1.6;

/// What the export is doing, with how many tiles of the pass are done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TileStage {
    /// A prepass, which reads every tile.
    Analyzing { completed: usize },
    /// The final tiles.
    Rendering { completed: usize },
    /// The tiles are done and the file is written; `written` is the share of
    /// its rows, `None` where it is not measured.
    Writing { written: Option<f32> },
}

/// The map of one photo's export. Cheap to clone.
#[derive(Clone)]
pub(crate) struct TileMap {
    picture: Option<Thumbnail>,
    /// `None` until the export has planned its tiles.
    tiles: Option<Arc<PlacedTiles>>,
    stage: TileStage,
}

/// The tiles as they lie in the exported photo.
struct PlacedTiles {
    /// Width over height of the exported photo.
    aspect: f32,
    tiles: Vec<PlacedTile>,
}

#[derive(Clone, Copy)]
struct PlacedTile {
    /// Clockwise corners, from 0 to 1 across the exported photo; outside of
    /// it where the crop cuts the tile.
    corners: [Pos2; 4],
    /// Whether the final pass renders it.
    is_final: bool,
}

impl TileMap {
    /// The map of a photo whose export has not planned its tiles yet.
    /// `picture` shows the photo with its crop.
    pub(crate) fn new(picture: Option<Thumbnail>) -> Self {
        Self {
            picture,
            tiles: None,
            stage: TileStage::Rendering { completed: 0 },
        }
    }

    /// Places the tiles the export planned.
    pub(crate) fn set_layout(&mut self, layout: &ExportTileLayout) {
        let tiles = PlacedTiles::of(layout);
        // A picture of another shape shows another crop, such as one not
        // saved yet, and the tiles would lie on the wrong parts of it.
        self.picture = self.picture.take().filter(|picture| {
            (thumbnail_aspect(picture) / tiles.aspect - 1.0).abs() <= ASPECT_TOLERANCE
        });
        self.tiles = Some(Arc::new(tiles));
    }

    pub(crate) fn set_stage(&mut self, stage: TileStage) {
        self.stage = stage;
    }

    /// Draws the map across the available width. A `still` one does not
    /// animate, as while its task stops.
    pub(crate) fn show(&self, ui: &mut Ui, still: bool) {
        let window_height = ui.ctx().content_rect().height();
        let height = MAX_HEIGHT.min(window_height * MAX_WINDOW_SHARE);
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        if !ui.is_rect_visible(area) {
            return;
        }
        let photo = fitted(area, self.aspect());
        let canvas = Canvas {
            painter: ui.painter_at(photo),
            photo,
            picture: self.picture.as_ref().map(|picture| picture.texture.id()),
        };
        canvas.paint_pending();
        let Some(tiles) = &self.tiles else {
            return;
        };
        match self.stage {
            TileStage::Analyzing { completed } => {
                for (index, tile) in tiles.all().enumerate() {
                    if index < completed {
                        canvas.tint(tile);
                    }
                    canvas.outline(tile, GRID_STROKE);
                }
                if let Some(tile) = tiles.all().nth(completed) {
                    canvas.outline(tile, running_stroke(ui, still));
                }
            }
            TileStage::Rendering { completed } => {
                for (index, tile) in tiles.of_final_pass().enumerate() {
                    if index < completed {
                        canvas.paint_done(tile);
                    } else {
                        canvas.outline(tile, GRID_STROKE);
                    }
                }
                if let Some(tile) = tiles.of_final_pass().nth(completed) {
                    canvas.outline(tile, running_stroke(ui, still));
                }
            }
            TileStage::Writing { written } => {
                for tile in tiles.of_final_pass() {
                    canvas.paint_done(tile);
                }
                if let Some(written) = written {
                    canvas.paint_written(written);
                }
            }
        }
    }

    fn aspect(&self) -> f32 {
        match (&self.tiles, &self.picture) {
            (Some(tiles), _) => tiles.aspect,
            (None, Some(picture)) => thumbnail_aspect(picture),
            (None, None) => PLACEHOLDER_ASPECT,
        }
    }
}

impl PlacedTiles {
    /// Without the lens correction, which moves a tile by less than shows at
    /// this size.
    fn of(layout: &ExportTileLayout) -> Self {
        let [width, height] = layout.source_size;
        let mapping = GeometryMapping::new(layout.geometry, width, height);
        let [output_width, output_height] = mapping.output_size();
        let output_from_source = mapping.output_uv_from_source_uv();
        let place = |x: u32, y: u32| {
            Pos2::from(output_from_source.apply([
                x as f32 / width.max(1) as f32,
                y as f32 / height.max(1) as f32,
            ]))
        };
        let tiles = layout
            .tiles
            .iter()
            .map(|&tile: &NativeRect| PlacedTile {
                corners: [
                    place(tile.x, tile.y),
                    place(tile.right(), tile.y),
                    place(tile.right(), tile.bottom()),
                    place(tile.x, tile.bottom()),
                ],
                is_final: layout.is_final(tile),
            })
            .collect();
        Self {
            aspect: output_width.max(1.0) / output_height.max(1.0),
            tiles,
        }
    }

    fn all(&self) -> impl Iterator<Item = PlacedTile> + '_ {
        self.tiles.iter().copied()
    }

    fn of_final_pass(&self) -> impl Iterator<Item = PlacedTile> + '_ {
        self.all().filter(|tile| tile.is_final)
    }
}

/// Lines between tiles that are not done.
const GRID_STROKE: Stroke = Stroke {
    width: 1.0,
    color: Color32::from_rgba_premultiplied(28, 28, 28, 28),
};

/// The outline of the running tile, which beats while the task runs.
fn running_stroke(ui: &Ui, still: bool) -> Stroke {
    let strength = if still || !motion::enabled(ui.ctx()) {
        1.0
    } else {
        let time = ui.input(|input| input.time);
        0.7 + 0.3 * (time * TAU / PULSE_SECONDS).cos() as f32
    };
    Stroke::new(2.0, Color32::WHITE.gamma_multiply(strength))
}

/// Where the map is drawn: the exported photo's place on screen, which
/// everything is clipped to. Its marks are white, as the picture is dimmed
/// and the placeholder dark in every theme.
struct Canvas {
    painter: Painter,
    photo: Rect,
    picture: Option<egui::TextureId>,
}

impl Canvas {
    fn paint_pending(&self) {
        match self.picture {
            Some(texture) => {
                self.painter
                    .image(texture, self.photo, FULL_UV, PENDING_TINT);
            }
            None => {
                self.painter
                    .rect_filled(self.photo, 0.0, crate::ui::theme::CANVAS_BACKDROP);
            }
        }
    }

    /// The corners of `tile` on screen; `None` where the perspective
    /// correction puts it out of sight.
    fn corners(&self, tile: PlacedTile) -> Option<[Pos2; 4]> {
        tile.corners
            .iter()
            .all(|corner| corner.is_finite())
            .then(|| {
                tile.corners
                    .map(|corner| self.photo.min + corner.to_vec2() * self.photo.size())
            })
    }

    fn paint_done(&self, tile: PlacedTile) {
        let Some(corners) = self.corners(tile) else {
            return;
        };
        let Some(texture) = self.picture else {
            self.fill(corners, Color32::from_white_alpha(72));
            return;
        };
        let mut mesh = Mesh::with_texture(texture);
        for (pos, uv) in corners.into_iter().zip(tile.corners) {
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: Color32::WHITE,
            });
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        self.painter.add(Shape::mesh(mesh));
    }

    fn tint(&self, tile: PlacedTile) {
        if let Some(corners) = self.corners(tile) {
            self.fill(corners, Color32::from_white_alpha(20));
        }
    }

    fn fill(&self, corners: [Pos2; 4], color: Color32) {
        self.painter
            .add(Shape::convex_polygon(corners.to_vec(), color, Stroke::NONE));
    }

    fn outline(&self, tile: PlacedTile, stroke: Stroke) {
        if let Some(corners) = self.corners(tile) {
            self.painter
                .add(Shape::closed_line(corners.to_vec(), stroke));
        }
    }

    /// The line the written rows have reached.
    fn paint_written(&self, written: f32) {
        let y = egui::lerp(self.photo.y_range(), written.clamp(0.0, 1.0));
        self.painter.hline(
            self.photo.x_range(),
            y,
            Stroke::new(2.0, Color32::from_white_alpha(200)),
        );
    }
}

fn thumbnail_aspect(thumbnail: &Thumbnail) -> f32 {
    let [width, height] = thumbnail.size;
    width.max(1) as f32 / height.max(1) as f32
}

/// The largest rectangle of `aspect` centred in `area`.
fn fitted(area: Rect, aspect: f32) -> Rect {
    let width = area.width().min(area.height() * aspect);
    Rect::from_center_size(area.center(), vec2(width, width / aspect))
}
