#import calibraw::common as Common
#import calibraw::scene::camera as Camera
#import calibraw::scene::bake_common as Bake
#import calibraw::scene::lights_common as Lights

// L1: the shadow cubes of the light bake (lights_common.wgsl). Each face draws
// the scene's visible surface as a compacted indexed mesh plus a compact list
// of silhouette walls, built once per depth bake (`compact_scene_shadow_mesh`)
// for both level 0 (Final) and level 1 (Draft).
//
// The mesh. Its vertices are the texel centres of a mesh level: the working
// size, or half of it (the Draft tier, `SceneShadowLight.shape.w`). Each holds
// the linear depth of the visible surface there (`prepare_scene_shadow_mesh`):
// the near surface where it covers at least half the texel, else the far
// one, so no vertex lies between two surfaces. Sky is no surface: a triangle
// with a sky corner is omitted, so a light behind the scene is not blocked by
// it. Every quad of four texels is two triangles.
//
// Walls and relief-scale invariance. In `camera.wgsl`, `z(d) = 1 + E · R · d`,
// so `wall = SCENE_WALL_DEPTH · (E + z_near - 1) = SCENE_WALL_DEPTH · E · (1 + R · d_near)`
// and `z_far - z_near = E · R · (d_far - d_near)`. For any positive relief
// scale `E`, the classification `z_far - z_near <= wall` cancels `E` completely,
// so the surface index list and silhouette wall list depend only on the depth
// bake, never on light position or relief scale. Compacting once per bake lets
// the surface pass use a hardware index buffer (sharing vertices in the
// post-transform cache with one textureLoad per vertex and zero dead/sky
// triangles) and draws only the sparse silhouette walls as instanced quads.

// The mesh's visible depth: linear depth d at a texel, or -1 for sky.
// r32float, two levels: the working size and half of it. Bound as a single
// mip level view during compaction and rasterization.
@group(0) @binding(107) var scene_mesh_tex: texture_2d<f32>;
@group(0) @binding(108) var scene_mesh_out: texture_storage_2d<r32float, write>;

// Per-face draw parameters for shadow rasterization: x = light channel, y = face.
@group(0) @binding(137) var<uniform> scene_shadow_draw: vec4<u32>;
// Compacted surface triangle vertex indices (`y * width + x`) emitted by
// `compact_scene_shadow_mesh` and bound as the index buffer during raster.
@group(0) @binding(138) var<storage, read_write> scene_mesh_indices: array<u32>;
// Compacted silhouette wall records emitted by `compact_scene_shadow_mesh` and
// bound as an instanced vertex buffer during raster:
// bits 0..11 = quad x, bits 12..23 = quad y, bit 24 = tri (0|1), bits 25..26 = far corner.
@group(0) @binding(139) var<storage, read_write> scene_mesh_walls: array<u32>;

// Indirect draw arguments for one compacted mesh level (48 bytes):
// DrawIndexedIndirectArgs at byte offset 0, DrawIndirectArgs at byte offset 32.
struct SceneMeshIndirect {
    index_count: atomic<u32>,
    surface_instances: u32,
    first_index: u32,
    base_vertex: i32,
    surface_first_instance: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
    wall_vertex_count: u32,
    wall_instances: atomic<u32>,
    wall_first_vertex: u32,
    wall_first_instance: u32,
}

@group(0) @binding(140) var<storage, read_write> scene_mesh_indirect: SceneMeshIndirect;

// How deep a wall reaches behind an outline, as a share of the outline's depth
// in the frame of relief scale 1.
const SCENE_WALL_DEPTH: f32 = 0.1;
// Sky probability from which a surface is sky.
const SCENE_MESH_SKY: f32 = 0.5;

// Level 0 of the mesh, from the bake.
@compute @workgroup_size(8, 8, 1)
fn prepare_scene_shadow_mesh(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let texel = vec2<i32>(gid.xy);
    if any(texel >= Bake::scene_bake_size()) { return; }
    let geometry = textureLoad(Bake::scene_geometry_tex, texel, 0);
    let coefficients = textureLoad(Bake::scene_coverage_tex, texel, 0);
    var depth = geometry.z;
    if Bake::scene_coverage_constant(coefficients) {
        // One surface, the texel's own.
        if geometry.y >= SCENE_MESH_SKY {
            depth = -1.0;
        }
    } else {
        let rgb = textureLoad(Bake::scene_working_tex, texel, 0).rgb;
        let coverage = Bake::scene_coverage_of(coefficients, Bake::scene_bake_guide(rgb));
        if coverage < 0.5 {
            depth = geometry.w;
            if geometry.y >= SCENE_MESH_SKY {
                depth = -1.0;
            }
        }
    }
    textureStore(scene_mesh_out, texel, vec4<f32>(depth, 0.0, 0.0, 0.0));
}

// Level 1 of the mesh: per texel the nearest surface below it, sky only where
// all four are. The level is half the working size, rounded down.
@compute @workgroup_size(8, 8, 1)
fn reduce_scene_shadow_mesh(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let texel = vec2<i32>(gid.xy);
    let size = vec2<i32>(textureDimensions(scene_mesh_out));
    if any(texel >= size) { return; }
    let last = Bake::scene_bake_size() - vec2<i32>(1);
    var depth = 2.0;
    for (var corner = 0; corner < 4; corner = corner + 1) {
        let source = min(2 * texel + vec2<i32>(corner % 2, corner / 2), last);
        let d = textureLoad(scene_mesh_tex, source, 0).x;
        if d >= 0.0 {
            depth = min(depth, d);
        }
    }
    textureStore(scene_mesh_out, texel, vec4<f32>(select(depth, -1.0, depth > 1.5), 0.0, 0.0, 0.0));
}

// Shared 9x9 depth tile for an 8x8 block of quads, plus per-workgroup atomic
// counters so compaction does only one global atomicAdd per 8x8 tile and keeps
// emitted triangles spatially localized for the post-transform vertex cache.
var<workgroup> mesh_depths: array<f32, 81>;
var<workgroup> wg_surf_count: atomic<u32>;
var<workgroup> wg_wall_count: atomic<u32>;
var<workgroup> wg_surf_base: u32;
var<workgroup> wg_wall_base: u32;

// Compacts one mesh level (`scene_mesh_tex`, single-mip view) into an indexed
// surface triangle list (`scene_mesh_indices`) and a sparse list of silhouette
// walls (`scene_mesh_walls`), updating `scene_mesh_indirect`.
@compute @workgroup_size(8, 8, 1)
fn compact_scene_shadow_mesh(
    @builtin(global_invocation_id) dispatch_gid: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
    @builtin(local_invocation_index) local_index: u32,
    @builtin(workgroup_id) dispatch_group: vec3<u32>,
) {
    let gid = Common::dispatch_id(dispatch_gid);
    let group = Common::dispatch_group(dispatch_group, vec2<u32>(8u, 8u));
    let size = vec2<i32>(textureDimensions(scene_mesh_tex, 0));
    let max_texel = max(size - vec2<i32>(1), vec2<i32>(0));
    let origin = vec2<i32>(group.xy * 8u);
    for (var i = local_index; i < 81u; i = i + 64u) {
        let tx = i32(i % 9u);
        let ty = i32(i / 9u);
        let p = clamp(origin + vec2<i32>(tx, ty), vec2<i32>(0), max_texel);
        mesh_depths[i] = textureLoad(scene_mesh_tex, p, 0).x;
    }
    if local_index == 0u {
        atomicStore(&wg_surf_count, 0u);
        atomicStore(&wg_wall_count, 0u);
    }
    workgroupBarrier();

    let bx = i32(gid.x);
    let by = i32(gid.y);
    let valid = bx < size.x - 1 && by < size.y - 1;
    var has_surf0 = false;
    var has_surf1 = false;
    var surf_slot0 = 0u;
    var surf_slot1 = 0u;
    var has_wall0 = false;
    var has_wall1 = false;
    var wall_slot0 = 0u;
    var wall_slot1 = 0u;
    var wall_rec0 = 0u;
    var wall_rec1 = 0u;

    if valid {
        let lx = i32(local_id.x);
        let ly = i32(local_id.y);
        let d00 = mesh_depths[ly * 9 + lx];
        let d10 = mesh_depths[ly * 9 + lx + 1];
        let d01 = mesh_depths[(ly + 1) * 9 + lx];
        let d11 = mesh_depths[(ly + 1) * 9 + lx + 1];
        let relief = Bake::scene_bake.camera.lens.w;

        // Triangle 0: (0,0), (1,0), (0,1).
        if d00 >= 0.0 && d10 >= 0.0 && d01 >= 0.0 {
            let z0 = 1.0 + relief * d00;
            let z1 = 1.0 + relief * d10;
            let z2 = 1.0 + relief * d01;
            let nearest = min(z0, min(z1, z2));
            let farthest = max(z0, max(z1, z2));
            let wall = SCENE_WALL_DEPTH * nearest;
            if farthest - nearest <= wall {
                has_surf0 = true;
                surf_slot0 = atomicAdd(&wg_surf_count, 1u);
            } else {
                let n0 = z0 - nearest <= wall;
                let n1 = z1 - nearest <= wall;
                let n2 = z2 - nearest <= wall;
                if u32(n0) + u32(n1) + u32(n2) == 2u {
                    let far_c = select(select(2u, 1u, !n1), 0u, !n0);
                    has_wall0 = true;
                    wall_slot0 = atomicAdd(&wg_wall_count, 1u);
                    wall_rec0 = u32(bx) | (u32(by) << 12u) | (far_c << 25u);
                }
            }
        }

        // Triangle 1: (1,0), (1,1), (0,1).
        if d10 >= 0.0 && d11 >= 0.0 && d01 >= 0.0 {
            let z0 = 1.0 + relief * d10;
            let z1 = 1.0 + relief * d11;
            let z2 = 1.0 + relief * d01;
            let nearest = min(z0, min(z1, z2));
            let farthest = max(z0, max(z1, z2));
            let wall = SCENE_WALL_DEPTH * nearest;
            if farthest - nearest <= wall {
                has_surf1 = true;
                surf_slot1 = atomicAdd(&wg_surf_count, 1u);
            } else {
                let n0 = z0 - nearest <= wall;
                let n1 = z1 - nearest <= wall;
                let n2 = z2 - nearest <= wall;
                if u32(n0) + u32(n1) + u32(n2) == 2u {
                    let far_c = select(select(2u, 1u, !n1), 0u, !n0);
                    has_wall1 = true;
                    wall_slot1 = atomicAdd(&wg_wall_count, 1u);
                    wall_rec1 = u32(bx) | (u32(by) << 12u) | (1u << 24u) | (far_c << 25u);
                }
            }
        }
    }

    workgroupBarrier();
    if local_index == 0u {
        let sc = atomicLoad(&wg_surf_count);
        if sc > 0u {
            wg_surf_base = atomicAdd(&scene_mesh_indirect.index_count, sc * 3u);
        }
        let wc = atomicLoad(&wg_wall_count);
        if wc > 0u {
            wg_wall_base = atomicAdd(&scene_mesh_indirect.wall_instances, wc);
        }
    }
    workgroupBarrier();

    if valid {
        let width = u32(size.x);
        let row0 = u32(by) * width + u32(bx);
        let row1 = row0 + width;
        if has_surf0 {
            let base = wg_surf_base + surf_slot0 * 3u;
            scene_mesh_indices[base] = row0;
            scene_mesh_indices[base + 1u] = row0 + 1u;
            scene_mesh_indices[base + 2u] = row1;
        }
        if has_surf1 {
            let base = wg_surf_base + surf_slot1 * 3u;
            scene_mesh_indices[base] = row0 + 1u;
            scene_mesh_indices[base + 1u] = row1 + 1u;
            scene_mesh_indices[base + 2u] = row1;
        }
        if has_wall0 {
            scene_mesh_walls[wg_wall_base + wall_slot0] = wall_rec0;
        }
        if has_wall1 {
            scene_mesh_walls[wg_wall_base + wall_slot1] = wall_rec1;
        }
    }
}

// The clip position of the mesh vertex at `texel` of a mesh level of `size`, at
// frame depth `z`, seen from `light` through face `face`.
fn scene_mesh_clip(light: Lights::SceneShadowLight, face: u32, texel: vec2<i32>, size: vec2<i32>, z: f32) -> vec4<f32> {
    let uv = (vec2<f32>(texel) + vec2<f32>(0.5)) / vec2<f32>(size);
    let working = vec2<f32>(Bake::scene_bake_size());
    let point = Camera::scene_image_point(uv, working / min(working.x, working.y));
    let position = Camera::scene_frame_position(Bake::scene_bake.camera, point, z);
    let c = Lights::scene_cube_coordinates(position - light.position.xyz, face);
    return Lights::scene_cube_clip(c);
}

// Surface pass: indexed triangle list where vertex index = y * width + x.
// One textureLoad per unique mesh vertex, zero dead or sky triangles.
@vertex
fn scene_shadow_surface_vertex(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let channel = scene_shadow_draw.x;
    let face = scene_shadow_draw.y;
    let light = Lights::scene_shadow_light(channel);
    let size = vec2<i32>(textureDimensions(scene_mesh_tex, 0));
    let width = u32(size.x);
    let texel = vec2<i32>(i32(vertex % width), i32(vertex / width));
    let d = textureLoad(scene_mesh_tex, texel, 0).x;
    let z = Camera::scene_frame_depth(Bake::scene_bake.camera, d, light.position.w);
    return scene_mesh_clip(light, face, texel, size, z);
}

// Silhouette wall pass: 6 vertices per compacted wall record (instanced).
@vertex
fn scene_shadow_wall_vertex(
    @builtin(vertex_index) slot: u32,
    @location(0) packed_wall: u32,
) -> @builtin(position) vec4<f32> {
    let channel = scene_shadow_draw.x;
    let face = scene_shadow_draw.y;
    let light = Lights::scene_shadow_light(channel);
    let size = vec2<i32>(textureDimensions(scene_mesh_tex, 0));
    let base = vec2<i32>(i32(packed_wall & 0xfffu), i32((packed_wall >> 12u) & 0xfffu));
    let tri = (packed_wall >> 24u) & 1u;
    let far_corner = (packed_wall >> 25u) & 3u;
    var offsets = array<vec2<i32>, 6>(
        vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(0, 1),
        vec2<i32>(1, 0), vec2<i32>(1, 1), vec2<i32>(0, 1),
    );
    let first = 3u * tri;
    // Ascending order of the two near corners (matching the original triangle order).
    let near0 = select(0u, 1u, far_corner == 0u);
    let near1 = select(2u, 1u, far_corner == 2u);
    let texel_a = base + offsets[first + near0];
    let texel_b = base + offsets[first + near1];
    let texel_far = base + offsets[first + far_corner];
    let relief_scale = light.position.w;
    let camera = Bake::scene_bake.camera;
    let za = Camera::scene_frame_depth(camera, textureLoad(scene_mesh_tex, texel_a, 0).x, relief_scale);
    let zb = Camera::scene_frame_depth(camera, textureLoad(scene_mesh_tex, texel_b, 0).x, relief_scale);
    let zf = Camera::scene_frame_depth(camera, textureLoad(scene_mesh_tex, texel_far, 0).x, relief_scale);
    let nearest = min(za, zb);
    let wall = SCENE_WALL_DEPTH * (relief_scale + nearest - 1.0);
    // The wall's quad (a, b, b', a') as triangles (a, b, b') and (a, b', a').
    let use_b = slot == 1u || slot == 2u || slot == 4u;
    let pushed = slot == 2u || slot == 4u || slot == 5u;
    let texel = select(texel_a, texel_b, use_b);
    var z = select(za, zb, use_b);
    if pushed {
        z = z + min(zf - z, wall);
    }
    return scene_mesh_clip(light, face, texel, size, z);
}
