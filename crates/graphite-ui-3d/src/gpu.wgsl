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
const SHADE_FLAT: u32 = 0u;
const SHADE_UNLIT: u32 = 2u;
const AMBIENT: f32 = 0.3;
const HEADLIGHT: f32 = 0.7;
const COUNT_GROUP: u32 = 256u;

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
    pad: vec2<u32>,
    background: vec4<f32>,
    offsets: array<vec4<i32>, 4>,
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
    ramp: array<vec4<u32>, 64>,
}

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var<uniform> draw: Draw;
@group(1) @binding(1) var<storage, read> positions: array<f32>;
@group(1) @binding(2) var<storage, read> colors: array<u32>;
@group(1) @binding(3) var<storage, read> values: array<f32>;
@group(1) @binding(4) var<storage, read> indices: array<u32>;
@group(1) @binding(5) var<storage, read> normals: array<f32>;
@group(2) @binding(0) var<storage, read_write> counted: atomic<u32>;
@group(1) @binding(7) var color_target: texture_2d<f32>;
@group(1) @binding(8) var pick_target: texture_2d<u32>;

struct Splat {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    // The snapped centre, and the squared radius in x for points; the
    // segment's ends for lines.
    @location(1) @interpolate(flat) shape: vec4<f32>,
    @location(2) @interpolate(flat) id: u32,
    @location(3) @interpolate(flat) depth: vec2<f32>,
    @location(4) @interpolate(flat) half: f32,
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
}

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
    return channels(draw.ramp[step / 4u][step % 4u]);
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

@vertex
fn point_vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Splat {
    var out: Splat;
    let index = draw.first + instance * draw.stride;
    let local = point_at(index);
    let depth = view_depth(local);
    if !(depth >= view.near) {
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
    if dot(away, away) > in.shape.z || veiled(in.clip.xy) {
        discard;
    }
    return Targets(in.color, vec2(in.id, bitcast<u32>(in.depth.x)));
}

// Points whose centre lands in the frame, as the CPU counts them; a
// workgroup adds its tally once.
var<workgroup> tally: atomic<u32>;

@compute @workgroup_size(256)
fn count_points(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let index = draw.first + ((group.y * groups.x + group.x) * COUNT_GROUP + lane) * draw.stride;
    if index * 3u < arrayLength(&positions) {
        let local = point_at(index);
        let depth = view_depth(local);
        if depth >= view.near {
            let pixel = to_pixel(local, depth);
            if all(pixel >= vec2(0.0)) && all(pixel < view.size) {
                atomicAdd(&tally, 1u);
            }
        }
    }
    workgroupBarrier();
    if lane == 0u {
        let found = atomicLoad(&tally);
        if found > 0u {
            atomicAdd(&counted, found);
        }
    }
}

// The CPU's ScreenSegment: ends pulled in front of the near plane, projected,
// and clipped to the frame grown by the stamp's reach.
@vertex
fn line_vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Splat {
    var out: Splat;
    out.clip = vec4(2.0, 2.0, 2.0, 1.0);
    let index = draw.first + instance * draw.stride;
    let a = point_at(index * 2u);
    let b = point_at(index * 2u + 1u);
    let near = view.near * 1.001;
    let depth_a = view_depth(a);
    let depth_b = view_depth(b);
    if depth_a != depth_a || depth_b != depth_b || (depth_a < near && depth_b < near) {
        return out;
    }
    // A pulled end keeps the near depth itself, as the CPU's does.
    var near_a = a;
    var from_depth = depth_a;
    if depth_a < near {
        near_a = a + (b - a) * ((near - depth_a) / (depth_b - depth_a));
        from_depth = near;
    }
    var near_b = b;
    var to_depth = depth_b;
    if depth_b < near {
        near_b = b + (a - b) * ((near - depth_b) / (depth_a - depth_b));
        to_depth = near;
    }
    let start = to_pixel(near_a, from_depth);
    let delta = to_pixel(near_b, to_depth) - start;
    var enter = 0.0;
    var leave = 1.0;
    for (var axis = 0; axis < 2; axis++) {
        let low = -draw.size - start[axis];
        let high = view.size[axis] + draw.size - start[axis];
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
    var along = vec2(1.0, 0.0);
    if distance(head, tail) > 0.0 {
        along = normalize(tail - head);
    }
    let across = vec2(-along.y, along.x);
    let corner = CORNERS[vertex];
    let half = draw.size * 0.5;
    let reach = half + 1.5;
    let end = select(head, tail, corner.x > 0.0);
    out.clip = clip_at(end + (along * corner.x + across * corner.y) * reach, 0.5);
    out.color = paint(index, a);
    out.shape = vec4(head, tail);
    out.id = draw.id_base + index;
    out.depth = vec2(near_end + (far_end - near_end) * enter, near_end + (far_end - near_end) * leave);
    out.half = half;
    return out;
}

fn unwarp(depth: f32) -> f32 {
    if view.perspective != 0u {
        return 1.0 / depth;
    }
    return depth;
}

// The CPU stamps a disc every pixel along the major axis; this finds the
// stamps that could cover the pixel and keeps the nearest that does.
@fragment
fn line_fragment(in: Splat) -> LineTargets {
    let head = in.shape.xy;
    let path = in.shape.zw - head;
    let steps = max(ceil(max(abs(path.x), abs(path.y))), 1.0);
    let pixel = floor(in.clip.xy) + 0.5;
    let odd = (u32(in.half * 2.0) & 1u) == 1u;
    let major = abs(path.x) >= abs(path.y);
    let run = select(path.y, path.x, major);
    let offset = select(pixel.y - head.y, pixel.x - head.x, major);
    var middle = 0.0;
    if abs(run) > 0.0 {
        middle = round(offset / run * steps);
    }
    let reach = ceil(in.half) + 1.0;
    var nearest = 3.4e38;
    for (var step = max(middle - reach, 0.0); step <= min(middle + reach, steps); step += 1.0) {
        let along = step / steps;
        let stamp = floor(head + path * along + select(0.5, 0.0, odd)) + select(0.0, 0.5, odd);
        let away = pixel - stamp;
        if dot(away, away) <= in.half * in.half {
            nearest = min(nearest, unwarp(mix(in.depth.x, in.depth.y, along)));
        }
    }
    if nearest == 3.4e38 || veiled(in.clip.xy) {
        discard;
    }
    return LineTargets(in.color, vec2(in.id, bitcast<u32>(nearest)), depth_z(nearest));
}

fn normal_at(index: u32) -> vec3<f32> {
    return vec3(normals[index * 3u], normals[index * 3u + 1u], normals[index * 3u + 2u]);
}

// Clip space whose divide lands on the CPU's pixel, with z over w the
// reversed depth: near / depth in perspective, linear in orthographic.
@vertex
fn mesh_vertex(@builtin(vertex_index) vertex: u32) -> Corner {
    var out: Corner;
    let triangle = vertex / 3u;
    let index = indices[vertex];
    let local = point_at(index);
    let at = to_camera(local);
    let scaled = at.xy * view.scale;
    if view.perspective != 0u {
        out.clip = vec4(
            2.0 * (view.center.x * at.z + scaled.x) / view.size.x - at.z,
            -(2.0 * (view.center.y * at.z - scaled.y) / view.size.y - at.z),
            view.near,
            at.z,
        );
    } else {
        let pixel = view.center + vec2(scaled.x, -scaled.y);
        out.clip = clip_at(pixel, 1.0 - (at.z - view.depth_low) / view.depth_span * FAR);
    }
    let first = triangle * 3u;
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
    return out;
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

@fragment
fn mesh_fragment(in: Corner) -> Targets {
    if veiled(in.clip.xy) {
        discard;
    }
    var base = channels(draw.flat);
    if draw.paint == PAINT_EACH {
        base = in.color;
    } else if draw.paint == PAINT_HEIGHT {
        base = ramp(height(in.local));
    } else if draw.paint == PAINT_FIELD {
        base = ramp(in.value);
    }
    var lit = 1.0;
    if draw.shading == SHADE_FLAT {
        lit = light(in.face);
    } else if draw.shading != SHADE_UNLIT {
        lit = light(in.normal);
    }
    let color = min(floor(base * lit + 0.5), vec3(255.0)) / 255.0;
    return Targets(vec4(color, 1.0), vec2(in.id, bitcast<u32>(in.depth)));
}

@vertex
fn shade_vertex(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    return vec4(corner * 2.0 - 1.0, 0.0, 1.0);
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

@fragment
fn shade_fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    let pick = textureLoad(pick_target, at, 0).xy;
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
    return vec4(color / 255.0, 1.0);
}

// Whether a pixel of a draw at its opacity is dropped: the 4 by 4 ordered
// dither the CPU applies.
fn veiled(at: vec2<f32>) -> bool {
    if draw.opacity >= 1.0 {
        return false;
    }
    let x = u32(at.x) & 3u;
    let y = u32(at.y) & 3u;
    let mixed = x ^ y;
    let rank = ((mixed & 1u) << 3u) | ((y & 1u) << 2u) | (mixed & 2u) | ((y >> 1u) & 1u);
    return (f32(rank) + 0.5) / 16.0 >= draw.opacity;
}
