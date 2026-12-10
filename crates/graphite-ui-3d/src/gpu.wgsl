// Mirrors the CPU renderer pixel for pixel where it can: points project and
// count as its do, splats snap to the pixel grid as its discs do, lines are
// clipped as its are and drawn as the same steps of such discs, triangles
// are shaded from the same light, and eye-dome shading uses the same log2.
// Every draw reads offsets from its layer's origin and places them in
// camera space with its own axes and shift, so nothing large reaches f32.
// Depth is reversed: nearer is greater, and the target clears to zero.

const EMPTY: u32 = 0xffffffffu;
const FAR: f32 = 0.9999;
const PAINT_EACH: u32 = 1u;
const PAINT_HEIGHT: u32 = 2u;
const PAINT_FIELD: u32 = 3u;
const PAINT_MAGNITUDE: u32 = 4u;
// Glyph shapes, and the parts of a shape as its corner normals' w.
const LINE_ARROW: u32 = 2u;
const SPHERE: u32 = 3u;
const HEAD_CONE: f32 = 1.0;
const WHOLE_CONE: f32 = 2.0;
const BALL: f32 = 3.0;
const HEAD: f32 = 1.2;
const BRICK: u32 = 32u;
const MAX_STEPS: u32 = 4096u;
const SHADE_FLAT: u32 = 0u;
const SHADE_UNLIT: u32 = 2u;
const AMBIENT: f32 = 0.3;
const HEADLIGHT: f32 = 0.7;
const MAX_SPLAT: f32 = 64.0;
const LINE_BIAS: f32 = 2e-3;
const WORLD_WIDTH: u32 = 1u;
const WORLD_DASHES: u32 = 2u;
const ARROW_START: u32 = 4u;
const DASHED: u32 = 16u;
const STARTS_RUN: u32 = 1u;
const ENDS_RUN: u32 = 2u;

struct View {
    center: vec2<f32>,
    size: vec2<f32>,
    scale: f32,
    near: f32,
    depth_low: f32,
    depth_span: f32,
    perspective: u32,
    lit_below: u32,
    dome: u32,
    gain: f32,
    linear: f32,
    linear_on: u32,
    reach: u32,
    selected_words: u32,
    background: vec4<f32>,
    offsets: array<vec4<i32>, 4>,
    tint: vec4<f32>,
    outline: vec4<f32>,
    // Samples a side of each pixel the downsampling writes.
    factor: u32,
}

struct Draw {
    id_base: u32,
    first: u32,
    stride: u32,
    paint: u32,
    size: f32,
    flat: u32,
    low: f32,
    scale: f32,
    right: vec3<f32>,
    shift_x: f32,
    up: vec3<f32>,
    shift_y: f32,
    forward: vec3<f32>,
    shift_z: f32,
    normal_right: vec3<f32>,
    shading: u32,
    normal_up: vec3<f32>,
    height_shift: f32,
    normal_forward: vec3<f32>,
    opacity: f32,
    height_row: vec3<f32>,
    pad2: u32,
    planes: array<vec4<f32>, 8>,
    cut_count: u32,
    cut_outside: u32,
    line_flags: u32,
    arrow_length: f32,
    dashes: vec4<f32>,
    // The eye in the draw's offsets, or the way to it when w is zero.
    eye: vec4<f32>,
    // Length scale, least and most, then the world flag and the shape.
    glyph_scale: f32,
    glyph_min: f32,
    glyph_max: f32,
    glyph_flags: u32,
    grid: vec3<u32>,
    // How the grid's values are stored: see `grid_point`.
    grid_format: u32,
    spacing: vec3<f32>,
    no_data: f32,
}

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var<uniform> draw: Draw;
@group(1) @binding(1) var<storage, read> positions: array<f32>;
@group(1) @binding(2) var<storage, read> colors: array<u32>;
@group(1) @binding(3) var<storage, read> values: array<f32>;
@group(1) @binding(4) var<storage, read> indices: array<u32>;
@group(1) @binding(5) var<storage, read> normals: array<f32>;
@group(1) @binding(6) var<storage, read> uvs: array<f32>;
// The draw's ramp: 256 colours, packed as `channels` reads them.
@group(1) @binding(16) var<storage, read> ramp_table: array<u32>;
@group(1) @binding(7) var color_target: texture_2d<f32>;
@group(1) @binding(8) var pick_target: texture_2d<u32>;
@group(1) @binding(9) var<storage, read> selected: array<u32>;
@group(1) @binding(10) var<storage, read> march: array<u32>;
// A volume's grid shares the binding of `values`, which its draws never
// read; the shading pass marches up to four, one in each.
@group(1) @binding(3) var<storage, read> grid0: array<u32>;
@group(1) @binding(13) var<storage, read> grid1: array<u32>;
@group(1) @binding(14) var<storage, read> grid2: array<u32>;
@group(1) @binding(15) var<storage, read> grid3: array<u32>;
// The shaded samples, which only the downsampling reads.
@group(1) @binding(7) var shaded: texture_2d<f32>;
@group(1) @binding(11) var accum_target: texture_2d<f32>;
@group(1) @binding(12) var reveal_target: texture_2d<f32>;

// Which pass a pipeline draws: 0 opaque or picks, 1 see-through colour by
// weight, 2 what shows through see-through layers.
override MODE: u32 = 0u;

struct Splat {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    // The snapped centre, and the squared radius in x for points.
    @location(1) @interpolate(flat) shape: vec4<f32>,
    @location(2) @interpolate(flat) id: u32,
    @location(3) @interpolate(flat) depth: vec2<f32>,
}

// A segment as the CPU's ScreenSegment holds it, with its ends in offsets.
struct Stroke {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) ends: vec4<f32>,
    @location(2) @interpolate(flat) id: u32,
    // Warped depths, then places along the segment, at the two ends.
    @location(3) @interpolate(flat) depths: vec4<f32>,
    // Pixels from the polyline's start at the two ends, its distance in
    // offsets to the segment's start, and the segment's length.
    @location(4) @interpolate(flat) dash: vec4<f32>,
    @location(5) @interpolate(flat) a: vec3<f32>,
    @location(6) @interpolate(flat) b: vec3<f32>,
    // Arrowheads wanted at the two ends.
    @location(7) @interpolate(flat) arrows: u32,
    // The widest stamp along the segment, in whole pixels.
    @location(8) @interpolate(flat) widest: f32,
}

struct Corner {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec3<f32>,
    @location(1) color: vec3<f32>,
    @location(2) value: f32,
    @location(3) normal: vec3<f32>,
    @location(4) @interpolate(flat) face: vec3<f32>,
    @location(5) depth: f32,
    @location(6) @interpolate(flat) id: u32,
    @location(7) uv: vec2<f32>,
}

// The CPU's texture::TextureDraw: UV rows over the mesh's UV and the
// local position, flags (wrap, one channel, levels), size, opacity, then
// the ramp's low end, scale and table.
struct Slot {
    rows: array<vec4<f32>, 3>,
    info: vec4<u32>,
    ramp_at: vec4<f32>,
    table: array<vec4<u32>, 64>,
}

struct Slots {
    count: vec4<u32>,
    slot: array<Slot, 4>,
}

@group(3) @binding(0) var<uniform> slots: Slots;
@group(3) @binding(1) var texels0: texture_2d<u32>;
@group(3) @binding(2) var texels1: texture_2d<u32>;
@group(3) @binding(3) var texels2: texture_2d<u32>;
@group(3) @binding(4) var texels3: texture_2d<u32>;
@group(3) @binding(5) var values0: texture_2d<f32>;
@group(3) @binding(6) var values1: texture_2d<f32>;
@group(3) @binding(7) var values2: texture_2d<f32>;
@group(3) @binding(8) var values3: texture_2d<f32>;

struct Targets {
    @location(0) color: vec4<f32>,
    @location(1) pick: vec2<u32>,
}

struct LineTargets {
    @location(0) color: vec4<f32>,
    @location(1) pick: vec2<u32>,
    @builtin(frag_depth) depth: f32,
}

const CORNERS = array<vec2<f32>, 6>(
    vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0),
    vec2(-1.0, 1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
);

fn channels(color: u32) -> vec3<f32> {
    return vec3<f32>(vec3((color >> 16u) & 255u, (color >> 8u) & 255u, color & 255u));
}

fn unpack(color: u32) -> vec4<f32> {
    return vec4(channels(color) / 255.0, 1.0);
}

fn depth_z(depth: f32) -> f32 {
    if view.perspective != 0u {
        return view.near / depth;
    }
    return 1.0 - clamp((depth - view.depth_low) / view.depth_span, 0.0, 1.0) * FAR;
}

fn clip_at(pixel: vec2<f32>, z: f32) -> vec4<f32> {
    let ndc = pixel / view.size * 2.0 - 1.0;
    return vec4(ndc.x, -ndc.y, z, 1.0);
}

fn to_camera(local: vec3<f32>) -> vec3<f32> {
    return vec3(
        dot(local, draw.right) + draw.shift_x,
        dot(local, draw.up) + draw.shift_y,
        dot(local, draw.forward) + draw.shift_z,
    );
}

fn view_depth(local: vec3<f32>) -> f32 {
    return dot(local, draw.forward) + draw.shift_z;
}

fn to_pixel(local: vec3<f32>, depth: f32) -> vec2<f32> {
    var scale = view.scale;
    if view.perspective != 0u {
        scale = view.scale / depth;
    }
    let at = vec2(dot(local, draw.right) + draw.shift_x, -(dot(local, draw.up) + draw.shift_y));
    return view.center + at * scale;
}

fn point_at(index: u32) -> vec3<f32> {
    return vec3(positions[index * 3u], positions[index * 3u + 1u], positions[index * 3u + 2u]);
}

fn height(local: vec3<f32>) -> f32 {
    return dot(local, draw.height_row) + draw.height_shift;
}

fn ramp(value: f32) -> vec3<f32> {
    let step = u32(clamp(floor((value - draw.low) * draw.scale), 0.0, 255.0));
    return channels(ramp_table[step]);
}

fn paint(index: u32, local: vec3<f32>) -> vec4<f32> {
    if draw.paint == PAINT_EACH {
        return unpack(colors[index]);
    }
    if draw.paint == PAINT_HEIGHT {
        return vec4(ramp(height(local)) / 255.0, 1.0);
    }
    if draw.paint == PAINT_FIELD {
        return vec4(ramp(values[index]) / 255.0, 1.0);
    }
    return unpack(draw.flat);
}

// The CPU's LocalCuts::keeps_by over values of each plane.
fn kept_by(values: array<f32, 8>) -> bool {
    var inside_box = draw.cut_outside != 0u;
    for (var i = 0u; i < draw.cut_count; i++) {
        let on = values[i] >= 0.0;
        if ((draw.cut_outside >> i) & 1u) == 1u {
            inside_box = inside_box && on;
        } else if !on {
            return false;
        }
    }
    return !inside_box;
}

fn kept(local: vec3<f32>) -> bool {
    if draw.cut_count == 0u {
        return true;
    }
    var values: array<f32, 8>;
    for (var i = 0u; i < draw.cut_count; i++) {
        values[i] = dot(draw.planes[i].xyz, local) + draw.planes[i].w;
    }
    return kept_by(values);
}

@vertex
fn point_vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Splat {
    var out: Splat;
    let index = draw.first + instance * draw.stride;
    let local = point_at(index);
    let depth = view_depth(local);
    if !(depth >= view.near) || !kept(local) {
        out.clip = vec4(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let pixel = to_pixel(local, depth);
    let odd = (u32(draw.size) & 1u) == 1u;
    let centre = floor(pixel + select(0.5, 0.0, odd)) + select(0.0, 0.5, odd);
    let half = draw.size * 0.5;
    out.clip = clip_at(centre + CORNERS[vertex] * half, depth_z(depth));
    out.color = paint(index, local);
    out.shape = vec4(centre, half * half, 0.0);
    out.id = draw.id_base + index;
    out.depth = vec2(depth, 0.0);
    return out;
}

@fragment
fn point_fragment(in: Splat) -> Targets {
    let away = in.clip.xy - in.shape.xy;
    if dot(away, away) > in.shape.z {
        discard;
    }
    return targets(in.color, vec2(in.id, bitcast<u32>(in.depth.x)));
}

fn unwarp(depth: f32) -> f32 {
    if view.perspective != 0u {
        return 1.0 / depth;
    }
    return depth;
}

fn per_unit(depth: f32) -> f32 {
    if view.perspective != 0u {
        return view.scale / depth;
    }
    return view.scale;
}

fn biased(depth: f32) -> f32 {
    return depth - abs(depth) * LINE_BIAS;
}

// The CPU's step_size: a whole diameter, rounded half up.
fn step_size(diameter: f32) -> f32 {
    return clamp(floor(diameter + 0.5), 1.0, MAX_SPLAT);
}

fn width_at(depth: f32) -> f32 {
    if (draw.line_flags & WORLD_WIDTH) != 0u {
        return draw.size * per_unit(depth);
    }
    return draw.size;
}

// The CPU's dash_on.
fn dash_on(distance: f32) -> bool {
    let total = draw.dashes.x + draw.dashes.y + draw.dashes.z + draw.dashes.w;
    if total <= 0.0 {
        return true;
    }
    var at = distance - floor(distance / total) * total;
    for (var i = 0; i < 4; i++) {
        if at < draw.dashes[i] {
            return i % 2 == 0;
        }
        at -= draw.dashes[i];
    }
    return true;
}

// Whether a disc of `size` whole pixels stamped at `at` covers `pixel`, a
// pixel centre: odd sizes centre on a pixel, even ones on a corner.
fn covers(pixel: vec2<f32>, at: vec2<f32>, size: f32) -> bool {
    let odd = (u32(size) & 1u) == 1u;
    let stamp = floor(at + select(0.5, 0.0, odd)) + select(0.0, 0.5, odd);
    let away = pixel - stamp;
    let half = size * 0.5;
    return dot(away, away) <= half * half;
}

// The step along `path` from `head` whose stamp lies nearest `pixel` on the
// path's major axis.
fn middle_step(pixel: vec2<f32>, head: vec2<f32>, path: vec2<f32>, steps: f32) -> f32 {
    let major = abs(path.x) >= abs(path.y);
    let run = select(path.y, path.x, major);
    let offset = select(pixel.y - head.y, pixel.x - head.x, major);
    if abs(run) > 0.0 {
        return clamp(round(offset / run * steps), 0.0, steps);
    }
    return 0.0;
}

// The CPU's ScreenSegment: ends pulled in front of the near plane, projected,
// and clipped to the frame grown by the widest stamp.
@vertex
fn line_vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Stroke {
    var out: Stroke;
    out.clip = vec4(2.0, 2.0, 2.0, 1.0);
    let index = draw.first + instance * draw.stride;
    let a = point_at(index * 2u);
    let b = point_at(index * 2u + 1u);
    let along = bitcast<f32>(indices[index * 2u]);
    let run = indices[index * 2u + 1u];
    let near = view.near * 1.001;
    let depth_a = view_depth(a);
    let depth_b = view_depth(b);
    if depth_a != depth_a || depth_b != depth_b || (depth_a < near && depth_b < near) {
        return out;
    }
    // A pulled end keeps the near depth itself, as the CPU's does.
    var near_a = a;
    var from_depth = depth_a;
    var pulled_a = 0.0;
    if depth_a < near {
        pulled_a = (near - depth_a) / (depth_b - depth_a);
        near_a = a + (b - a) * pulled_a;
        from_depth = near;
    }
    var near_b = b;
    var to_depth = depth_b;
    var pulled_b = 0.0;
    if depth_b < near {
        pulled_b = (near - depth_b) / (depth_a - depth_b);
        near_b = b + (a - b) * pulled_b;
        to_depth = near;
    }
    let start = to_pixel(near_a, from_depth);
    let finish = to_pixel(near_b, to_depth);
    let delta = finish - start;
    var enter = 0.0;
    var leave = 1.0;
    for (var axis = 0; axis < 2; axis++) {
        let low = -MAX_SPLAT - start[axis];
        let high = view.size[axis] + MAX_SPLAT - start[axis];
        if delta[axis] == 0.0 {
            if low > 0.0 || high < 0.0 {
                return out;
            }
            continue;
        }
        let lower = low / delta[axis];
        let upper = high / delta[axis];
        enter = max(enter, min(lower, upper));
        leave = min(leave, max(lower, upper));
    }
    if enter > leave {
        return out;
    }
    let head = start + delta * enter;
    let tail = start + delta * leave;
    let near_end = unwarp(from_depth);
    let far_end = unwarp(to_depth);
    var place_a = pulled_a;
    var place_b = 1.0 - pulled_b;
    if view.perspective != 0u {
        place_a *= near_end;
        place_b *= far_end;
    }
    let screen = distance(start, finish);
    let world = distance(a, b) * (1.0 - pulled_a - pulled_b);
    var per = 0.0;
    if world > 0.0 {
        per = screen / world;
    }
    let first = (along + pulled_a * distance(a, b)) * per;
    var arrows = 0u;
    if (draw.line_flags & ARROW_START) != 0u && (run & STARTS_RUN) != 0u && enter == 0.0 && pulled_a == 0.0 {
        arrows |= 1u;
    }
    if (draw.line_flags & (ARROW_START << 1u)) != 0u && (run & ENDS_RUN) != 0u && leave == 1.0 && pulled_b == 0.0 {
        arrows |= 2u;
    }
    var along_screen = vec2(1.0, 0.0);
    if distance(head, tail) > 0.0 {
        along_screen = normalize(tail - head);
    }
    let across = vec2(-along_screen.y, along_screen.x);
    let corner = CORNERS[vertex];
    let widest = step_size(max(width_at(unwarp(near_end)), width_at(unwarp(far_end))));
    var reach = widest;
    if arrows != 0u {
        var scale = 1.0;
        if (draw.line_flags & WORLD_WIDTH) != 0u {
            scale = max(per_unit(unwarp(near_end)), per_unit(unwarp(far_end)));
        }
        reach = max(reach, step_size(draw.arrow_length * scale * 0.5));
    }
    reach = reach * 0.5 + 1.5;
    let end = select(head, tail, corner.x > 0.0);
    out.clip = clip_at(end + (along_screen * corner.x + across * corner.y) * reach, 0.5);
    out.color = paint(index, a);
    out.ends = vec4(head, tail);
    out.id = draw.id_base + instance;
    out.depths = vec4(
        mix(near_end, far_end, enter),
        mix(near_end, far_end, leave),
        mix(place_a, place_b, enter),
        mix(place_a, place_b, leave),
    );
    out.dash = vec4(first + enter * screen, first + leave * screen, along, distance(a, b));
    out.a = a;
    out.b = b;
    out.arrows = arrows;
    out.widest = widest;
    return out;
}

// The warped depth and the place along the segment at `t` of the way.
fn stroke_at(in: Stroke, t: f32) -> vec2<f32> {
    let depth = mix(in.depths.x, in.depths.y, t);
    var place = mix(in.depths.z, in.depths.w, t);
    if view.perspective != 0u {
        place /= depth;
    }
    return vec2(depth, place);
}

// The CPU stamps a disc every pixel along the major axis, sized, cut and
// dashed per step; this finds the stamps that could cover the pixel and
// keeps the nearest that does, then does the same along each arrowhead.
@fragment
fn line_fragment(in: Stroke) -> LineTargets {
    let head = in.ends.xy;
    let path = in.ends.zw - head;
    let steps = max(ceil(max(abs(path.x), abs(path.y))), 1.0);
    let pixel = floor(in.clip.xy) + 0.5;
    let middle = middle_step(pixel, head, path, steps);
    let reach = ceil(in.widest * 0.5) + 1.0;
    var nearest = 3.4e38;
    let dashed = (draw.line_flags & DASHED) != 0u;
    for (var step = max(middle - reach, 0.0); step <= min(middle + reach, steps); step += 1.0) {
        let t = step / steps;
        let at = stroke_at(in, t);
        let depth = unwarp(at.x);
        if !covers(pixel, head + path * t, step_size(width_at(depth))) {
            continue;
        }
        if !kept(in.a + (in.b - in.a) * at.y) {
            continue;
        }
        if dashed {
            var gone = mix(in.dash.x, in.dash.y, t);
            if (draw.line_flags & WORLD_DASHES) != 0u {
                gone = in.dash.z + at.y * in.dash.w;
            }
            if !dash_on(gone) {
                continue;
            }
        }
        nearest = min(nearest, biased(depth));
    }
    for (var end = 0u; end < 2u; end++) {
        if ((in.arrows >> end) & 1u) == 0u || distance(head, in.ends.zw) == 0.0 {
            continue;
        }
        var tip = head;
        var back = in.ends.zw;
        var end_point = in.a;
        if end == 1u {
            tip = in.ends.zw;
            back = head;
            end_point = in.b;
        }
        if !kept(end_point) {
            continue;
        }
        let towards = normalize(tip - back);
        let depth = unwarp(select(in.depths.x, in.depths.y, end == 1u));
        var scale = 1.0;
        if (draw.line_flags & WORLD_WIDTH) != 0u {
            scale = per_unit(depth);
        }
        let length = draw.arrow_length * scale;
        let sharp = tip + towards * width_at(depth) * 0.5;
        let base = sharp - towards * length;
        let arrow = sharp - base;
        let count = max(ceil(max(abs(arrow.x), abs(arrow.y))), 1.0);
        let centre = middle_step(pixel, base, arrow, count);
        let wide = ceil(step_size(length * 0.5) * 0.5) + 1.0;
        for (var step = max(centre - wide, 0.0); step <= min(centre + wide, count); step += 1.0) {
            let t = step / count;
            if covers(pixel, base + arrow * t, step_size(length * 0.5 + (1.0 - length * 0.5) * t)) {
                nearest = min(nearest, biased(depth));
            }
        }
    }
    if nearest == 3.4e38 {
        discard;
    }
    return LineTargets(glass(in.color, nearest), vec2(in.id, bitcast<u32>(nearest)), depth_z(nearest));
}

fn normal_at(index: u32) -> vec3<f32> {
    return vec3(normals[index * 3u], normals[index * 3u + 1u], normals[index * 3u + 2u]);
}

// Clip space whose divide lands on the CPU's pixel, with z over w the
// reversed depth: near / depth in perspective, linear in orthographic.
fn surface_clip(at: vec3<f32>) -> vec4<f32> {
    let scaled = at.xy * view.scale;
    if view.perspective != 0u {
        return vec4(
            2.0 * (view.center.x * at.z + scaled.x) / view.size.x - at.z,
            -(2.0 * (view.center.y * at.z - scaled.y) / view.size.y - at.z),
            view.near,
            at.z,
        );
    }
    let pixel = view.center + vec2(scaled.x, -scaled.y);
    return clip_at(pixel, 1.0 - (at.z - view.depth_low) / view.depth_span * FAR);
}

@vertex
fn mesh_vertex(@builtin(vertex_index) vertex: u32) -> Corner {
    var out: Corner;
    let triangle = vertex / 3u;
    let first = (draw.first + triangle) * 3u;
    let index = indices[first + vertex % 3u];
    let local = point_at(index);
    let at = to_camera(local);
    out.clip = surface_clip(at);
    let a = point_at(indices[first]);
    out.face = cross(point_at(indices[first + 1u]) - a, point_at(indices[first + 2u]) - a);
    out.local = local;
    if draw.paint == PAINT_EACH {
        out.color = channels(colors[index]);
    }
    if draw.paint == PAINT_FIELD {
        out.value = values[index];
    }
    if draw.shading != SHADE_FLAT && draw.shading != SHADE_UNLIT {
        out.normal = normal_at(index);
    }
    out.depth = at.z;
    out.id = draw.id_base + triangle;
    if slots.count.x > 0u && arrayLength(&uvs) >= index * 2u + 2u {
        out.uv = vec2(uvs[index * 2u], uvs[index * 2u + 1u]);
    }
    return out;
}

fn row(s: u32, k: u32) -> f32 {
    return slots.slot[s].rows[k / 4u][k % 4u];
}

fn slot_uv(s: u32, mesh: vec2<f32>, local: vec3<f32>, constant: f32) -> vec2<f32> {
    let terms = array(mesh.x, mesh.y, local.x, local.y, local.z, constant);
    var uv = vec2(0.0);
    for (var k = 0u; k < 6u; k++) {
        uv += vec2(row(s, k), row(s, 6u + k)) * terms[k];
    }
    return uv;
}

fn texel(s: u32, at: vec2<i32>, level: i32) -> vec4<f32> {
    if (slots.slot[s].info.x & 2u) == 0u {
        var t: vec4<u32>;
        switch s {
            case 0u: { t = textureLoad(texels0, at, level); }
            case 1u: { t = textureLoad(texels1, at, level); }
            case 2u: { t = textureLoad(texels2, at, level); }
            default: { t = textureLoad(texels3, at, level); }
        }
        return vec4<f32>(t);
    }
    var v: f32;
    switch s {
        case 0u: { v = textureLoad(values0, at, level).x; }
        case 1u: { v = textureLoad(values1, at, level).x; }
        case 2u: { v = textureLoad(values2, at, level).x; }
        default: { v = textureLoad(values3, at, level).x; }
    }
    return vec4(v, 0.0, 0.0, 255.0);
}

// The CPU's Pyramid::bilinear.
fn bilinear(s: u32, level: u32, uv: vec2<f32>) -> vec4<f32> {
    let info = slots.slot[s].info;
    let size = max(vec2<i32>(vec2(info.y, info.z) >> vec2(level)), vec2(1));
    let at = uv * vec2<f32>(size) - 0.5;
    let base = floor(at);
    let f = at - base;
    let wrap = (info.x & 1u) != 0u;
    var corners: array<vec4<f32>, 4>;
    for (var k = 0; k < 4; k++) {
        var p = vec2<i32>(base) + vec2(k % 2, k / 2);
        if wrap {
            p = ((p % size) + size) % size;
        } else {
            p = clamp(p, vec2(0), size - 1);
        }
        corners[k] = texel(s, p, i32(level));
    }
    let top = corners[0] + (corners[1] - corners[0]) * f.x;
    let bottom = corners[2] + (corners[3] - corners[2]) * f.x;
    return top + (bottom - top) * f.y;
}

// The CPU's texture::blend: each slot laid over the base in turn, its
// level chosen from how far its UV moves to the next pixel.
fn textured(
    base: vec3<f32>,
    mesh: vec2<f32>,
    local: vec3<f32>,
    mesh_across: array<vec2<f32>, 2>,
    local_across: array<vec3<f32>, 2>,
) -> vec3<f32> {
    var color = base;
    for (var s = 0u; s < min(slots.count.x, 4u); s++) {
        let slot = slots.slot[s];
        let uv = slot_uv(s, mesh, local, 1.0);
        if (slot.info.x & 1u) == 0u && (any(uv < vec2(0.0)) || any(uv > vec2(1.0))) {
            continue;
        }
        let size = vec2<f32>(vec2(slot.info.y, slot.info.z));
        let x = slot_uv(s, mesh_across[0], local_across[0], 0.0);
        let y = slot_uv(s, mesh_across[1], local_across[1], 0.0);
        let rho = max(length(x * size), length(y * size));
        let last = f32((slot.info.x >> 2u) - 1u);
        var lod = 0.0;
        if rho > 1.0 {
            lod = min(log2(rho), last);
        }
        let low = floor(lod);
        var found = bilinear(s, u32(low), uv);
        if lod - low > 0.0 {
            found = found + (bilinear(s, u32(low) + 1u, uv) - found) * (lod - low);
        }
        var rgb = found.xyz;
        var alpha = found.w / 255.0;
        if (slot.info.x & 2u) != 0u {
            if !finite(found.x) {
                continue;
            }
            let step = u32(clamp(floor((found.x - slot.ramp_at.x) * slot.ramp_at.y), 0.0, 255.0));
            rgb = channels(slot.table[step / 4u][step % 4u]);
            alpha = 1.0;
        }
        color = color + (rgb - color) * (alpha * bitcast<f32>(slot.info.w));
    }
    return color;
}

fn light(normal: vec3<f32>) -> f32 {
    var seen = vec3(dot(draw.normal_right, normal), dot(draw.normal_up, normal), dot(draw.normal_forward, normal));
    if dot(seen, seen) > 0.0 {
        seen = normalize(seen);
    } else {
        seen = vec3(0.0, 0.0, -1.0);
    }
    if seen.z > 0.0 {
        seen = -seen;
    }
    return AMBIENT * (0.5 + 0.5 * seen.y) + HEADLIGHT * -seen.z;
}

fn surface_color(in: Corner) -> vec4<f32> {
    return lit_color(base_color(in), in);
}

fn base_color(in: Corner) -> vec3<f32> {
    var base = channels(draw.flat);
    if draw.paint == PAINT_EACH {
        base = in.color;
    } else if draw.paint == PAINT_HEIGHT {
        base = ramp(height(in.local));
    } else if draw.paint == PAINT_FIELD || draw.paint == PAINT_MAGNITUDE {
        base = ramp(in.value);
    }
    return base;
}

fn lit_color(base: vec3<f32>, in: Corner) -> vec4<f32> {
    var lit = 1.0;
    if draw.shading == SHADE_FLAT {
        lit = light(in.face);
    } else if draw.shading != SHADE_UNLIT {
        lit = light(in.normal);
    }
    return vec4(min(floor(base * lit + 0.5), vec3(255.0)) / 255.0, 1.0);
}

@fragment
fn mesh_fragment(in: Corner) -> Targets {
    let mesh_across = array(dpdxFine(in.uv), dpdyFine(in.uv));
    let local_across = array(dpdxFine(in.local), dpdyFine(in.local));
    if !kept(in.local) {
        discard;
    }
    var base = base_color(in);
    if slots.count.x > 0u {
        base = textured(base, in.uv, in.local, mesh_across, local_across);
    }
    return targets(lit_color(base, in), vec2(in.id, bitcast<u32>(in.depth)));
}

fn vector_at(index: u32) -> vec3<f32> {
    return vec3(
        bitcast<f32>(indices[index * 3u]),
        bitcast<f32>(indices[index * 3u + 1u]),
        bitcast<f32>(indices[index * 3u + 2u]),
    );
}

// The CPU's glyph::across: Duff and others' branchless basis.
fn across(axis: vec3<f32>) -> array<vec3<f32>, 2> {
    var sign = 1.0;
    if axis.z < 0.0 || (axis.z == 0.0 && bitcast<u32>(axis.z) != 0u) {
        sign = -1.0;
    }
    let a = -1.0 / (sign + axis.z);
    let b = axis.x * axis.y * a;
    return array(
        vec3(1.0 + sign * axis.x * axis.x * a, sign * b, -sign * axis.x),
        vec3(b, sign + axis.y * axis.y * a, -axis.y),
    );
}

// From the bits, as a compiler may assume floats are never NaN.
fn finite(value: f32) -> bool {
    return (bitcast<u32>(value) & 0x7f800000u) != 0x7f800000u;
}

// The CPU's glyph::Instance: each corner of the shape's mesh placed at the
// glyph's point, turned along its vector and sized by its length.
@vertex
fn glyph_vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Corner {
    var out: Corner;
    out.clip = vec4(2.0, 2.0, 2.0, 1.0);
    let index = draw.first + instance;
    let base = point_at(index);
    let vector = vector_at(index);
    let magnitude = length(vector);
    if !finite(magnitude) || !finite(base.x) || !finite(base.y) || !finite(base.z) {
        return out;
    }
    let shape = draw.glyph_flags >> 1u;
    var long = clamp(magnitude * draw.glyph_scale, draw.glyph_min, draw.glyph_max);
    var wide = draw.size;
    if (draw.glyph_flags & 1u) == 0u {
        let depth = view_depth(base);
        if !(depth >= view.near) {
            return out;
        }
        let per = per_unit(depth);
        long /= per;
        wide /= per;
    }
    var axis = vec3(0.0, 0.0, 1.0);
    var side = vec3(1.0, 0.0, 0.0);
    var up = vec3(0.0, 1.0, 0.0);
    if shape == SPHERE {
        if !(wide > 0.0) {
            return out;
        }
    } else {
        if !(magnitude > 0.0) || !(long > 0.0) {
            return out;
        }
        axis = vector / magnitude;
        let pair = across(axis);
        side = pair[0];
        up = pair[1];
        if shape == LINE_ARROW {
            var towards = draw.eye.xyz;
            if draw.eye.w > 0.0 {
                towards = draw.eye.xyz - base;
            }
            let facing = cross(axis, towards);
            if dot(facing, facing) > 0.0 {
                side = normalize(facing);
                up = cross(axis, side);
            }
        }
    }
    let at = vec4(
        normals[vertex * 8u], normals[vertex * 8u + 1u], normals[vertex * 8u + 2u], normals[vertex * 8u + 3u],
    );
    let n = vec4(
        normals[vertex * 8u + 4u], normals[vertex * 8u + 5u], normals[vertex * 8u + 6u], normals[vertex * 8u + 7u],
    );
    var along = at.z * long + at.w * wide;
    if n.w != BALL {
        along = max(along, 0.0);
    }
    let local = base + side * (at.x * wide) + up * (at.y * wide) + axis * along;
    var tall = 1.0;
    var radius = 1.0;
    if n.w == HEAD_CONE {
        tall = min(long, HEAD * wide);
        radius = wide * 0.5;
    } else if n.w == WHOLE_CONE {
        tall = long;
        radius = wide * 0.5;
    }
    let normal = side * (n.x * tall) + up * (n.y * tall) + axis * (n.z * radius);
    let camera = to_camera(local);
    out.clip = surface_clip(camera);
    out.local = local;
    out.face = normal;
    out.normal = normal;
    if draw.paint == PAINT_EACH {
        out.color = channels(colors[index]);
    } else if draw.paint == PAINT_FIELD {
        out.value = values[index];
    } else if draw.paint == PAINT_MAGNITUDE {
        out.value = magnitude;
    }
    out.depth = camera.z;
    out.id = draw.id_base + instance;
    return out;
}

@fragment
fn glyph_fragment(in: Corner) -> Targets {
    if !kept(in.local) {
        discard;
    }
    return targets(surface_color(in), vec2(in.id, bitcast<u32>(in.depth)));
}

// The word holding grid point `index` in a grid stored as `format`: four
// u8 to a word, two u16, or one f32.
fn grid_word_of(index: u32, format: u32) -> u32 {
    let shift = select(select(0u, 1u, (format & 3u) == 2u), 2u, (format & 3u) == 1u);
    return index >> shift;
}

// LevelView::point from the word holding grid point `index`: its value, and
// whether it has one; with format bit 4, `no_data` counts as missing.
fn grid_point(word: u32, index: u32, format: u32, no_data: f32) -> vec2<f32> {
    var value: f32;
    switch format & 3u {
        case 1u: {
            value = f32((word >> ((index & 3u) * 8u)) & 0xffu);
        }
        case 2u: {
            value = f32((word >> ((index & 1u) * 16u)) & 0xffffu);
        }
        default: {
            value = bitcast<f32>(word);
        }
    }
    let missing = !finite(value) || ((format & 4u) != 0u && value == no_data);
    return vec2(value, select(1.0, 0.0, missing));
}

// Where LevelView::sample reads: the lowest corner of the cell around
// `local` offsets and the fractions across it, w zero outside the grid.
struct GridCell {
    at: vec3<u32>,
    f: vec3<f32>,
    inside: bool,
}

fn grid_cell(local: vec3<f32>, dims: vec3<u32>, spacing: vec3<f32>) -> GridCell {
    var cell: GridCell;
    let grid = local / spacing;
    let last = vec3<f32>(dims - 1u);
    cell.inside = !(any(grid < vec3(0.0)) || any(grid > last));
    let low = min(floor(grid), last - 1.0);
    cell.f = grid - low;
    cell.at = vec3<u32>(max(low, vec3(0.0)));
    return cell;
}

// A corner of a cell: its grid point and its weight in the trilinear sum.
struct GridCorner {
    index: u32,
    weight: f32,
}

fn corner_of(cell: GridCell, corner: u32, dims: vec3<u32>) -> GridCorner {
    let d = vec3(corner & 1u, (corner >> 1u) & 1u, corner >> 2u);
    let p = cell.at + d;
    let w = select(1.0 - cell.f, cell.f, d == vec3(1u));
    return GridCorner(p.x + dims.x * (p.y + dims.y * p.z), w.x * w.y * w.z);
}

// LevelView::sample of the slice's grid at `local` offsets: the trilinear
// value and whether there is one: none outside the grid or next to no-data.
fn sample_grid(local: vec3<f32>) -> vec2<f32> {
    let cell = grid_cell(local, draw.grid, draw.spacing);
    if !cell.inside {
        return vec2(0.0);
    }
    var sum = 0.0;
    for (var corner = 0u; corner < 8u; corner++) {
        let at = corner_of(cell, corner, draw.grid);
        if at.weight == 0.0 {
            continue;
        }
        let word = grid0[grid_word_of(at.index, draw.grid_format)];
        let value = grid_point(word, at.index, draw.grid_format, draw.no_data);
        if value.y == 0.0 {
            return vec2(0.0);
        }
        sum += value.x * at.weight;
    }
    return vec2(sum, 1.0);
}

struct SliceCorner {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec3<f32>,
    @location(1) depth: f32,
}

@vertex
fn slice_vertex(@builtin(vertex_index) vertex: u32) -> SliceCorner {
    var out: SliceCorner;
    out.local = point_at(vertex);
    let at = to_camera(out.local);
    out.clip = surface_clip(at);
    out.depth = at.z;
    return out;
}

@fragment
fn slice_fragment(in: SliceCorner) -> Targets {
    let value = sample_grid(in.local);
    if !kept(in.local) || value.y == 0.0 {
        discard;
    }
    return targets(vec4(ramp(value.x) / 255.0, 1.0), vec2(draw.id_base, bitcast<u32>(in.depth)));
}

// The march buffer holds how many volumes are marched, the word each one's
// block starts at, then the blocks: see `march_words`.
const MAX_MARCHES: u32 = 4u;

fn march_float(at: u32) -> f32 {
    return bitcast<f32>(march[at]);
}

fn march_vector(at: u32) -> vec3<f32> {
    return vec3(march_float(at), march_float(at + 1u), march_float(at + 2u));
}

// LocalCuts::keeps over the planes of the march at `m`.
fn march_kept(m: u32, local: vec3<f32>) -> bool {
    let count = march[m + 3u];
    if count == 0u {
        return true;
    }
    var inside_box = march[m + 11u] != 0u;
    for (var i = 0u; i < count; i++) {
        let plane = m + 36u + i * 4u;
        let on = dot(march_vector(plane), local) + march_float(plane + 3u) >= 0.0;
        if ((march[m + 11u] >> i) & 1u) == 1u {
            inside_box = inside_box && on;
        } else if !on {
            return false;
        }
    }
    return !inside_box;
}

// The word of grid `which` holding grid point `index`.
fn marched_word(which: u32, index: u32, format: u32) -> u32 {
    let at = grid_word_of(index, format);
    switch which {
        case 1u: {
            return grid1[at];
        }
        case 2u: {
            return grid2[at];
        }
        case 3u: {
            return grid3[at];
        }
        default: {
            return grid0[at];
        }
    }
}

// LevelView::sample of the grid the march at `m` reads, in binding `which`.
fn sample_marched(which: u32, m: u32, local: vec3<f32>) -> vec2<f32> {
    let dims = vec3(march[m + 4u], march[m + 5u], march[m + 6u]);
    let cell = grid_cell(local, dims, march_vector(m + 12u));
    if !cell.inside {
        return vec2(0.0);
    }
    let format = march[m + 7u];
    let no_data = march_float(m + 31u);
    var sum = 0.0;
    for (var corner = 0u; corner < 8u; corner++) {
        let at = corner_of(cell, corner, dims);
        if at.weight == 0.0 {
            continue;
        }
        let word = marched_word(which, at.index, format);
        let value = grid_point(word, at.index, format, no_data);
        if value.y == 0.0 {
            return vec2(0.0);
        }
        sum += value.x * at.weight;
    }
    return vec2(sum, 1.0);
}

// The CPU's volume::jitter.
fn jitter(x: u32, y: u32) -> f32 {
    var h = (x * 0x8da6b343u) ^ (y * 0xd8163841u);
    h ^= h >> 15u;
    h *= 0x2c1b3c6du;
    h ^= h >> 12u;
    return f32(h >> 8u) / 16777216.0;
}

// The CPU's volume::box_span.
fn box_span(origin: vec3<f32>, direction: vec3<f32>, extent: vec3<f32>) -> vec2<f32> {
    var span = vec2(-3.4e38, 3.4e38);
    for (var axis = 0; axis < 3; axis++) {
        let start = origin[axis];
        let along = direction[axis];
        if along == 0.0 {
            if start < 0.0 || start > extent[axis] {
                return vec2(1.0, 0.0);
            }
            continue;
        }
        let a = -start / along;
        let b = (extent[axis] - start) / along;
        span = vec2(max(span.x, min(a, b)), min(span.y, max(a, b)));
    }
    return span;
}

// What one march finds: premultiplied colour in 0..255 and opacity, and
// where along the ray it starts.
struct Marched {
    color: vec4<f32>,
    enter: f32,
}

// The CPU's MarchJob::run for march `which`, whose block starts at word
// `m`, over the block of pixels at `block`.
fn march_block(which: u32, m: u32, block: vec2<u32>) -> Marched {
    let factor = march[m + 1u];
    let size = vec2<u32>(view.size);
    var end = 3.4e38;
    for (var y = block.y * factor; y < min((block.y + 1u) * factor, size.y); y++) {
        for (var x = block.x * factor; x < min((block.x + 1u) * factor, size.x); x++) {
            let pick = textureLoad(pick_target, vec2(x, y), 0).xy;
            if pick.x != EMPTY {
                end = min(end, bitcast<f32>(pick.y));
            }
        }
    }
    let pixel = vec2<f32>(block * factor) + f32(factor) * 0.5;
    let across = (pixel - view.center) / view.scale;
    var origin = vec3(across.x, -across.y, 0.0);
    var direction = vec3(0.0, 0.0, 1.0);
    if view.perspective != 0u {
        direction = origin + direction;
        origin = vec3(0.0);
    }
    let inverse = mat3x3(march_vector(m + 20u), march_vector(m + 24u), march_vector(m + 28u));
    origin = inverse * origin - march_vector(m + 32u);
    direction = inverse * direction;
    let bricks = vec3(march[m + 8u], march[m + 9u], march[m + 10u]);
    let spacing = march_vector(m + 12u);
    let extent = march_vector(m + 16u);
    let span = box_span(origin, direction, extent);
    let t0 = max(span.x, view.near);
    let t1 = min(span.y, end);
    let length = sqrt(dot(direction, direction));
    var out = Marched(vec4(0.0), t0);
    if !(length > 0.0) || !(t1 > t0) {
        return out;
    }
    let step = march_float(m + 15u) / length;
    let power = march_float(m + 15u) / march_float(m + 19u);
    let low = march_float(m + 23u);
    let scale = march_float(m + 27u);
    let steps = march[m + 2u];
    let table = m + 36u + 32u;
    let occupied = table + steps * 4u;
    let size_brick = spacing * f32(BRICK);
    var t = t0 + jitter(block.x, block.y) * step;
    var color = vec4(0.0);
    for (var k = 0u; k < MAX_STEPS; k++) {
        if t >= t1 || color.a >= 0.99 {
            break;
        }
        let at = origin + direction * t;
        let cell = vec3<u32>(max(floor(at / spacing / f32(BRICK)), vec3(0.0)));
        let b = min(cell, bricks - 1u);
        let brick = b.x + bricks.x * (b.y + bricks.y * b.z);
        if ((march[occupied + (brick >> 5u)] >> (brick & 31u)) & 1u) == 0u {
            let corner = floor(at / size_brick) * size_brick;
            var exit = 3.4e38;
            for (var axis = 0; axis < 3; axis++) {
                let d = direction[axis];
                if d > 0.0 {
                    exit = min(exit, (corner[axis] + size_brick[axis] - origin[axis]) / d);
                } else if d < 0.0 {
                    exit = min(exit, (corner[axis] - origin[axis]) / d);
                }
            }
            t += max(ceil((exit - t) / step), 1.0) * step;
            continue;
        }
        let value = sample_marched(which, m, at);
        if value.y != 0.0 && march_kept(m, at) {
            let index = min(u32(max((value.x - low) * scale, 0.0)), steps - 1u);
            let entry = table + index * 4u;
            let opacity = march_float(entry + 3u);
            let a = select(1.0 - pow(1.0 - opacity, power), 1.0, opacity >= 1.0);
            let share = (1.0 - color.a) * a;
            color = vec4(color.rgb + march_vector(entry) * share, color.a + share);
        }
        t += step;
    }
    out.color = color;
    return out;
}

fn whole_frame(vertex: u32) -> vec4<f32> {
    let corner = vec2(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    return vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}

@vertex
fn shade_vertex(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    return whole_frame(vertex);
}

@vertex
fn downsample_vertex(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    return whole_frame(vertex);
}

struct Downsampled {
    @location(0) color: vec4<f32>,
    @location(1) pick: vec2<u32>,
}

// The CPU's downsample: the mean of a pixel's samples, colour weighted by
// alpha, and the pick of the sample `factor / 2` along and down.
@fragment
fn downsample_fragment(@builtin(position) position: vec4<f32>) -> Downsampled {
    let k = i32(view.factor);
    let first = vec2<i32>(position.xy) * k;
    var weighted = vec3(0.0);
    var plain = vec3(0.0);
    var alpha = 0.0;
    for (var y = 0; y < k; y++) {
        for (var x = 0; x < k; x++) {
            let sample = textureLoad(shaded, first + vec2(x, y), 0);
            weighted += sample.rgb * sample.a;
            plain += sample.rgb;
            alpha += sample.a;
        }
    }
    let samples = f32(k * k);
    let rgb = select(plain / samples, weighted / alpha, alpha > 0.0);
    let pick = textureLoad(pick_target, first + vec2(k / 2), 0).xy;
    return Downsampled(vec4(rgb, alpha / samples), pick);
}

// log2 from the float's bits, as the CPU renderer computes it.
fn fast_log2(value: f32) -> f32 {
    let bits = bitcast<u32>(value);
    let exponent = f32(bits >> 23u) - 127.0;
    let mantissa = f32(bits & 0x7fffffu) * (1.0 / 8388608.0);
    return exponent + mantissa + 0.346607 * mantissa * (1.0 - mantissa);
}

fn term(depth: f32) -> f32 {
    if view.linear_on != 0u {
        return depth * view.linear;
    }
    return fast_log2(depth);
}

// Whether the pixel at `at` shows a selected element.
fn chosen(at: vec2<i32>) -> bool {
    if any(at < vec2(0)) || any(at >= vec2<i32>(view.size)) {
        return false;
    }
    let id = textureLoad(pick_target, at, 0).x;
    if id == EMPTY || (id >> 5u) >= view.selected_words {
        return false;
    }
    return ((selected[id >> 5u] >> (id & 31u)) & 1u) == 1u;
}

// Whether an unselected pixel lies within the outline's reach of a
// selected one, along a row or column.
fn outlined(at: vec2<i32>) -> bool {
    for (var step = 1; step <= i32(view.reach); step++) {
        if chosen(at + vec2(step, 0)) || chosen(at - vec2(step, 0)) || chosen(at + vec2(0, step))
            || chosen(at - vec2(0, step)) {
            return true;
        }
    }
    return false;
}

// The resolved colour with any ray-marches over it, the farthest first,
// as the CPU's composite.
@fragment
fn shade_fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var color = glazed(resolve(position), vec2<i32>(position.xy));
    let count = min(march[0], MAX_MARCHES);
    if count == 0u {
        return color;
    }
    var found: array<Marched, MAX_MARCHES>;
    for (var i = 0u; i < count; i++) {
        let m = march[1u + i];
        found[i] = march_block(i, m, vec2<u32>(position.xy) / march[m + 1u]);
    }
    // Nearest first, ties in the order planned, as the CPU sorts them.
    for (var i = 1u; i < count; i++) {
        let held = found[i];
        var j = i;
        while j > 0u && found[j - 1u].enter > held.enter {
            found[j] = found[j - 1u];
            j--;
        }
        found[j] = held;
    }
    for (var k = count; k > 0u; k--) {
        let marched = found[k - 1u].color;
        if marched.a <= 0.0 {
            continue;
        }
        let keep = 1.0 - marched.a;
        let over = min(floor(vec4(marched.rgb, marched.a * 255.0) + keep * round(color * 255.0) + 0.5), vec4(255.0));
        color = over / 255.0;
    }
    return color;
}

fn resolve(position: vec4<f32>) -> vec4<f32> {
    let at = vec2<i32>(position.xy);
    let pick = textureLoad(pick_target, at, 0).xy;
    let own = view.selected_words != 0u && chosen(at);
    if view.selected_words != 0u && !own && outlined(at) {
        return view.outline;
    }
    if pick.x == EMPTY {
        return view.background;
    }
    var color = round(textureLoad(color_target, at, 0).rgb * 255.0);
    if view.dome != 0u && pick.x < view.lit_below {
        let size = vec2<i32>(view.size);
        let own = term(bitcast<f32>(pick.y));
        var behind = 0.0;
        for (var neighbour = 0; neighbour < 8; neighbour++) {
            let pair = view.offsets[neighbour / 2];
            var offset = pair.xy;
            if neighbour % 2 == 1 {
                offset = pair.zw;
            }
            let near = at + offset;
            if any(near < vec2(0)) || any(near >= size) {
                continue;
            }
            let other = textureLoad(pick_target, near, 0).xy;
            if other.x < view.lit_below {
                behind += max(own - term(bitcast<f32>(other.y)), 0.0);
            }
        }
        color = floor(color * exp(-behind * view.gain) + 0.5);
    }
    if own {
        color = floor((color + round(view.tint.rgb * 255.0) + 1.0) * 0.5);
    }
    return vec4(color / 255.0, 1.0);
}

// What a fragment writes in the pass `MODE` names: its colour; a
// see-through layer's colour and weight, summed; or what shows through it,
// multiplied. The CPU's render::blend_weight.
fn glass(color: vec4<f32>, depth: f32) -> vec4<f32> {
    if MODE == 0u {
        return color;
    }
    let a = draw.opacity;
    if MODE == 2u {
        return vec4(a);
    }
    let d = clamp((depth - view.depth_low) / view.depth_span, 0.0, 1.0);
    let w = a * clamp(0.03 / (1e-5 + d * d * d * d), 1e-2, 3e3);
    return vec4(color.rgb * w, w);
}

fn targets(color: vec4<f32>, pick: vec2<u32>) -> Targets {
    return Targets(glass(color, bitcast<f32>(pick.y)), pick);
}

// The CPU's Pass::glazed: the see-through layers' mean colour by weight
// over what shows through all of them.
fn glazed(under: vec4<f32>, at: vec2<i32>) -> vec4<f32> {
    let sum = textureLoad(accum_target, at, 0);
    if sum.a <= 0.0 {
        return under;
    }
    let reveal = textureLoad(reveal_target, at, 0).r;
    let mean = sum.rgb / sum.a * 255.0;
    let own = round(under * 255.0);
    let rgb = min(floor(own.rgb * reveal + mean * (1.0 - reveal) + 0.5), vec3(255.0));
    let alpha = floor(255.0 - (255.0 - own.a) * reveal + 0.5);
    return vec4(rgb, alpha) / 255.0;
}
