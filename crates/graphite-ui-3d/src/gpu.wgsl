// Mirrors the CPU renderer pixel for pixel where it can: points project and
// count as its do, splats snap to the pixel grid as its discs do, lines are
// clipped as its are and drawn as the same steps of such discs, and eye-dome
// shading uses the same log2.

const EMPTY: u32 = 0xffffffffu;
const FAR: f32 = 0.9999;
const PAINT_EACH: u32 = 1u;
const PAINT_HEIGHT: u32 = 2u;
const PAINT_FIELD: u32 = 3u;
const COUNT_GROUP: u32 = 256u;
struct View {
    eye: vec3<f32>,
    perspective: u32,
    right: vec3<f32>,
    scale: f32,
    up: vec3<f32>,
    near: f32,
    forward: vec3<f32>,
    depth_low: f32,
    center: vec2<f32>,
    size: vec2<f32>,
    depth_span: f32,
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
    ramp: array<vec4<u32>, 64>,
}

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var<uniform> draw: Draw;
@group(1) @binding(1) var<storage, read> positions: array<f32>;
@group(1) @binding(2) var<storage, read> colors: array<u32>;
@group(1) @binding(3) var<storage, read> values: array<f32>;
@group(2) @binding(0) var<storage, read_write> counted: atomic<u32>;
@group(1) @binding(5) var color_target: texture_2d<f32>;
@group(1) @binding(6) var pick_target: texture_2d<u32>;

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

fn unpack(color: u32) -> vec4<f32> {
    let channels = vec4((color >> 16u) & 255u, (color >> 8u) & 255u, color & 255u, 255u);
    return vec4<f32>(channels) / 255.0;
}

fn depth_z(depth: f32) -> f32 {
    return clamp((depth - view.depth_low) / view.depth_span, 0.0, 1.0) * FAR;
}

fn clip_at(pixel: vec2<f32>, z: f32) -> vec4<f32> {
    let ndc = pixel / view.size * 2.0 - 1.0;
    return vec4(ndc.x, -ndc.y, z, 1.0);
}

fn view_depth(world: vec3<f32>) -> f32 {
    return dot(world - view.eye, view.forward);
}

fn to_pixel(world: vec3<f32>, depth: f32) -> vec2<f32> {
    let offset = world - view.eye;
    var scale = view.scale;
    if view.perspective != 0u {
        scale = view.scale / depth;
    }
    return view.center + vec2(dot(offset, view.right), -dot(offset, view.up)) * scale;
}

fn point_at(index: u32) -> vec3<f32> {
    return vec3(positions[index * 3u], positions[index * 3u + 1u], positions[index * 3u + 2u]);
}

fn paint(index: u32, height: f32) -> vec4<f32> {
    if draw.paint == PAINT_EACH {
        return unpack(colors[index]);
    }
    if draw.paint == PAINT_HEIGHT || draw.paint == PAINT_FIELD {
        var value = height;
        if draw.paint == PAINT_FIELD {
            value = values[index];
        }
        let step = u32(clamp(floor((value - draw.low) * draw.scale), 0.0, 255.0));
        return unpack(draw.ramp[step / 4u][step % 4u]);
    }
    return unpack(draw.flat);
}

@vertex
fn point_vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Splat {
    var out: Splat;
    let index = draw.first + instance * draw.stride;
    let world = point_at(index);
    let depth = view_depth(world);
    if !(depth >= view.near) {
        out.clip = vec4(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let pixel = to_pixel(world, depth);
    let odd = (u32(draw.size) & 1u) == 1u;
    let centre = floor(pixel + select(0.5, 0.0, odd)) + select(0.0, 0.5, odd);
    let half = draw.size * 0.5;
    out.clip = clip_at(centre + CORNERS[vertex] * half, depth_z(depth));
    out.color = paint(index, world.z);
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
        let world = point_at(index);
        let depth = view_depth(world);
        if depth >= view.near {
            let pixel = to_pixel(world, depth);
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
    if depth_a < near && depth_b < near {
        return out;
    }
    var near_a = a;
    if depth_a < near {
        near_a = a + (b - a) * ((near - depth_a) / (depth_b - depth_a));
    }
    var near_b = b;
    if depth_b < near {
        near_b = b + (a - b) * ((near - depth_b) / (depth_a - depth_b));
    }
    let from_depth = view_depth(near_a);
    let to_depth = view_depth(near_b);
    if !(from_depth >= view.near) || !(to_depth >= view.near) {
        return out;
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
    out.color = paint(index, 0.0);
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
    if nearest == 3.4e38 {
        discard;
    }
    return LineTargets(in.color, vec2(in.id, bitcast<u32>(nearest)), depth_z(nearest));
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
