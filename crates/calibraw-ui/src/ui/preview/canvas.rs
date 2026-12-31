use super::*;
use crate::i18n::tr;
use crate::ui::photo_flight::{self, Thumbnail};

/// Show the embedded thumbnail, with its size, while the preview develops.
/// `fitted` gives its size on the canvas laid out at a rect, the size the
/// photo will have there; it is centred where the fitted photo is.
pub(super) fn show_loading_thumbnail(
    ui: &mut Ui,
    thumbnail: Option<(&egui::TextureHandle, [u32; 2])>,
    available: egui::Vec2,
    unobscured: Option<Rect>,
    fitted: impl FnOnce(Rect, [u32; 2]) -> egui::Vec2,
) -> bool {
    let Some((texture, [width, height])) = thumbnail else {
        return false;
    };
    if available.x <= 0.0 || available.y <= 0.0 || width == 0 || height == 0 {
        return false;
    }

    let (canvas_rect, _) = ui.allocate_exact_size(available, Sense::hover());
    let outer_rect = unobscured.unwrap_or(canvas_rect).intersect(canvas_rect);
    // As `zoomed_image_rect` places the fitted photo at its centred view.
    let image_rect = zoomed_image_rect(
        outer_rect,
        fitted(canvas_rect, [width, height]),
        1.0,
        [0.5, 0.5],
    );
    let thumbnail = Thumbnail {
        texture: texture.clone(),
        size: [width, height],
    };
    let message = photo_flight::show_thumbnail(ui, thumbnail, image_rect);
    let exposed = super::exposed_canvas(ui.ctx()).unwrap_or(canvas_rect);
    paint_loading_message(ui, image_rect.intersect(exposed), message);
    true
}

/// Says that the photo is loading along the lower edge of its `visible` part,
/// clear of its middle.
fn paint_loading_message(ui: &Ui, visible: Rect, opacity: f32) {
    let size = egui::vec2(132.0, 32.0);
    let margin = moduwu_design::SPACE_SM;
    if opacity <= 0.0 || (visible.size() - size).min_elem() < margin * 2.0 {
        return;
    }
    let badge = Rect::from_center_size(
        visible.center_bottom() - egui::vec2(0.0, margin + size.y * 0.5),
        size,
    );
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(opacity);
    painter.rect_filled(badge, size.y * 0.5, Color32::from_black_alpha(190));
    painter.text(
        badge.center(),
        egui::Align2::CENTER_CENTER,
        tr("Loading RAW…"),
        egui::FontId::proportional(13.0),
        Color32::WHITE,
    );
}

pub(super) fn paint_textured_geometry_quad(
    ui: &Ui,
    texture_id: egui::TextureId,
    clip_rect: Rect,
    positions: [Pos2; 4],
    texture_uv: Rect,
) {
    let mut mesh = Mesh::with_texture(texture_id);
    let uvs = [
        texture_uv.left_top(),
        texture_uv.right_top(),
        texture_uv.right_bottom(),
        texture_uv.left_bottom(),
    ];
    for (pos, uv) in positions.into_iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    ui.painter_at(clip_rect).add(Shape::mesh(mesh));
}

/// Paints the `source_uv` region of a texture through `projection`, either in
/// the final output view or, with `crop_workspace`, on the uncropped crop
/// editing canvas. Lens and perspective correction, which a textured quad
/// cannot follow, are approximated with a dense mesh.
pub(super) fn paint_projected_texture(
    ui: &Ui,
    texture_id: egui::TextureId,
    projection: SourceProjection<'_>,
    texture_uv: Rect,
    source_uv: [f32; 4],
    crop_workspace: bool,
) {
    let SourceProjection {
        image_rect,
        mapping,
        lens,
        source_width,
        source_height,
        ..
    } = projection;
    let view = if crop_workspace {
        mapping.canvas_uv_from_source_uv()
    } else {
        mapping.output_uv_from_source_uv()
    };
    let corrected_to_screen =
        |corrected_uv: [f32; 2]| normalized_to_screen(image_rect, view.apply(corrected_uv));
    if lens.is_none() && mapping.is_affine() {
        let positions = source_uv_corners(source_uv).map(corrected_to_screen);
        paint_textured_geometry_quad(ui, texture_id, image_rect, positions, texture_uv);
        return;
    }

    let span_u = (source_uv[2] - source_uv[0]).abs().max(1e-6);
    let span_v = (source_uv[3] - source_uv[1]).abs().max(1e-6);
    let grid_x = ((source_width.max(1) as f32 * span_u / 96.0).ceil() as usize).clamp(16, 96);
    let grid_y = ((source_height.max(1) as f32 * span_v / 96.0).ceil() as usize).clamp(16, 96);
    let lens_corrected = lens.map(|lens| {
        CorrectedMesh::of(
            ui.ctx(),
            lens,
            [source_width, source_height],
            source_uv,
            [grid_x, grid_y],
        )
    });
    let mut mesh = Mesh::with_texture(texture_id);
    mesh.vertices.reserve((grid_x + 1) * (grid_y + 1));
    mesh.indices.reserve(grid_x * grid_y * 6);
    for gy in 0..=grid_y {
        let ty = gy as f32 / grid_y as f32;
        let raw_v = source_uv[1] + (source_uv[3] - source_uv[1]) * ty;
        let texture_v = texture_uv.top() + (texture_uv.bottom() - texture_uv.top()) * ty;
        for gx in 0..=grid_x {
            let tx = gx as f32 / grid_x as f32;
            let raw_u = source_uv[0] + (source_uv[2] - source_uv[0]) * tx;
            let texture_u = texture_uv.left() + (texture_uv.right() - texture_uv.left()) * tx;
            let corrected_uv = lens_corrected.as_ref().map_or([raw_u, raw_v], |corrected| {
                corrected[gy * (grid_x + 1) + gx]
            });
            mesh.vertices.push(egui::epaint::Vertex {
                pos: corrected_to_screen(corrected_uv),
                uv: Pos2::new(texture_u, texture_v),
                color: Color32::WHITE,
            });
        }
    }
    let stride = grid_x + 1;
    for gy in 0..grid_y {
        for gx in 0..grid_x {
            let a = (gy * stride + gx) as u32;
            let b = a + 1;
            let c = a + stride as u32;
            let d = c + 1;
            mesh.indices.extend_from_slice(&[a, b, d, a, d, c]);
        }
    }
    ui.painter_at(image_rect).add(Shape::mesh(mesh));
}

/// The lens-corrected positions of one projected texture's mesh vertices,
/// in corrected source UV, row by row.
///
/// Each vertex inverts the lens map iteratively, which for the photo's
/// mesh of up to 97 × 97 vertices takes a phone several milliseconds. The
/// positions depend only on the lens map, the source size, the region and
/// the grid, not on where the photo sits on screen, so they are kept across
/// frames: the photo moving or the tool sheet opening reuses them, and only
/// a new region (a detail render, a coverage overlay) inverts again. The
/// values are the exact inversions, so the mesh is unchanged.
#[derive(Clone)]
struct CorrectedMesh {
    /// A clone of the map they were inverted with, compared by
    /// [`LensGeometryMap::shares_mapping`].
    lens: LensGeometryMap,
    source_size: [u32; 2],
    source_uv: [f32; 4],
    grid: [usize; 2],
    corrected: Arc<[[f32; 2]]>,
}

/// The meshes painted recently, most recent first. A frame paints a few
/// (the photo, its detail render, a mask or person overlay, and in side by
/// side Compare the other view's), so a few more than that are kept.
#[derive(Clone, Default)]
struct CorrectedMeshes(Vec<CorrectedMesh>);

const KEPT_CORRECTED_MESHES: usize = 8;

impl CorrectedMesh {
    fn of(
        ctx: &egui::Context,
        lens: &LensGeometryMap,
        source_size: [u32; 2],
        source_uv: [f32; 4],
        grid: [usize; 2],
    ) -> Arc<[[f32; 2]]> {
        let id = egui::Id::new("preview-lens-corrected-meshes");
        let matches = |mesh: &CorrectedMesh| {
            mesh.source_size == source_size
                && mesh.source_uv == source_uv
                && mesh.grid == grid
                && mesh.lens.shares_mapping(lens)
        };
        let kept = ctx.data_mut(|data| {
            let meshes = &mut data.get_temp_mut_or_default::<CorrectedMeshes>(id).0;
            let index = meshes.iter().position(matches)?;
            let mesh = meshes.remove(index);
            let corrected = Arc::clone(&mesh.corrected);
            meshes.insert(0, mesh);
            Some(corrected)
        });
        if let Some(corrected) = kept {
            return corrected;
        }

        let [source_width, source_height] = source_size;
        let [grid_x, grid_y] = grid;
        let corrected: Arc<[[f32; 2]]> = (0..=grid_y)
            .flat_map(|gy| (0..=grid_x).map(move |gx| (gx, gy)))
            .map(|(gx, gy)| {
                let tx = gx as f32 / grid_x as f32;
                let ty = gy as f32 / grid_y as f32;
                let raw_u = source_uv[0] + (source_uv[2] - source_uv[0]) * tx;
                let raw_v = source_uv[1] + (source_uv[3] - source_uv[1]) * ty;
                native_source_to_corrected_uv(lens, source_width, source_height, [raw_u, raw_v])
            })
            .collect();
        let mesh = CorrectedMesh {
            lens: lens.clone(),
            source_size,
            source_uv,
            grid,
            corrected: Arc::clone(&corrected),
        };
        ctx.data_mut(|data| {
            let meshes = &mut data.get_temp_mut_or_default::<CorrectedMeshes>(id).0;
            meshes.insert(0, mesh);
            meshes.truncate(KEPT_CORRECTED_MESHES);
        });
        corrected
    }
}

pub(super) fn source_uv_corners(source_uv: [f32; 4]) -> [[f32; 2]; 4] {
    [
        [source_uv[0], source_uv[1]],
        [source_uv[2], source_uv[1]],
        [source_uv[2], source_uv[3]],
        [source_uv[0], source_uv[3]],
    ]
}

pub(super) fn paint_final_geometry_texture(
    ui: &Ui,
    texture_id: egui::TextureId,
    projection: SourceProjection<'_>,
    texture_uv: Rect,
    source_uv: [f32; 4],
) {
    if source_uv == [0.0, 0.0, 1.0, 1.0] {
        ui.painter_at(projection.image_rect).rect_filled(
            projection.image_rect,
            0.0,
            Color32::BLACK,
        );
    }
    paint_projected_texture(ui, texture_id, projection, texture_uv, source_uv, false);
}

/// Like [`paint_final_geometry_texture`] without the opaque backdrop, for
/// textures drawn over the image.
pub(super) fn paint_final_geometry_overlay_texture(
    ui: &Ui,
    texture_id: egui::TextureId,
    projection: SourceProjection<'_>,
    texture_uv: Rect,
    source_uv: [f32; 4],
) {
    paint_projected_texture(ui, texture_id, projection, texture_uv, source_uv, false);
}

/// Like [`paint_crop_workspace_texture`] without the opaque backdrop, for
/// textures drawn over the image.
pub(super) fn paint_crop_workspace_overlay_texture(
    ui: &Ui,
    texture_id: egui::TextureId,
    projection: SourceProjection<'_>,
    texture_uv: Rect,
    source_uv: [f32; 4],
) {
    paint_projected_texture(ui, texture_id, projection, texture_uv, source_uv, true);
}

/// Paints on the uncropped crop-editing canvas, using `projection`'s geometry
/// for perspective, rotation, skew and flips but not its crop.
pub(super) fn paint_crop_workspace_texture(
    ui: &Ui,
    texture_id: egui::TextureId,
    projection: SourceProjection<'_>,
    texture_uv: Rect,
    source_uv: [f32; 4],
) {
    if source_uv == [0.0, 0.0, 1.0, 1.0] {
        ui.painter_at(projection.image_rect).rect_filled(
            projection.image_rect,
            0.0,
            ui.visuals().panel_fill,
        );
    }
    paint_projected_texture(ui, texture_id, projection, texture_uv, source_uv, true);
}
