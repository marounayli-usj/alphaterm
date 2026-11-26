struct Globals {
    screen: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

fn corner(vi: u32) -> vec2<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    return corners[vi];
}

fn to_ndc(p: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(p.x / globals.screen.x * 2.0 - 1.0, 1.0 - p.y / globals.screen.y * 2.0, 0.0, 1.0);
}

fn clipped(p: vec2<f32>, clip: vec4<f32>) -> bool {
    return p.x < clip.x || p.y < clip.y || p.x >= clip.z || p.y >= clip.w;
}

// ---------------------------------------------------------------- rects

struct RectIn {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) radius: f32,
};

struct RectOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) local: vec2<f32>,
    @location(2) half_size: vec2<f32>,
    @location(3) clip: vec4<f32>,
    @location(4) radius: f32,
};

@vertex
fn rect_vs(@builtin(vertex_index) vi: u32, r: RectIn) -> RectOut {
    let c = corner(vi);
    let p = r.rect.xy + c * r.rect.zw;
    var o: RectOut;
    o.pos = to_ndc(p);
    o.color = r.color;
    o.half_size = r.rect.zw * 0.5;
    o.local = p - (r.rect.xy + o.half_size);
    o.clip = r.clip;
    o.radius = r.radius;
    return o;
}

@fragment
fn rect_fs(i: RectOut) -> @location(0) vec4<f32> {
    if clipped(i.pos.xy, i.clip) {
        discard;
    }
    var a = i.color.a;
    if i.radius > 0.0 {
        let q = abs(i.local) - i.half_size + vec2<f32>(i.radius);
        let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - i.radius;
        a = a * clamp(0.5 - d, 0.0, 1.0);
    }
    return vec4<f32>(i.color.rgb * a, a);
}

// ---------------------------------------------------------------- textured quads (glyphs, images)

@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct QuadIn {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) clip: vec4<f32>,
    @location(4) kind: u32,
};

struct QuadOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) @interpolate(flat) kind: u32,
};

@vertex
fn quad_vs(@builtin(vertex_index) vi: u32, q: QuadIn) -> QuadOut {
    let c = corner(vi);
    var o: QuadOut;
    o.pos = to_ndc(q.rect.xy + c * q.rect.zw);
    o.uv = q.uv.xy + c * q.uv.zw;
    o.color = q.color;
    o.clip = q.clip;
    o.kind = q.kind;
    return o;
}

// kind 0: alpha mask tinted with `color`.
// kind 1: premultiplied color bitmap (emoji).
// kind 2: straight-alpha image.
@fragment
fn quad_fs(i: QuadOut) -> @location(0) vec4<f32> {
    if clipped(i.pos.xy, i.clip) {
        discard;
    }
    let t = textureSample(tex, samp, i.uv);
    if i.kind == 1u {
        return t * i.color.a;
    }
    if i.kind == 2u {
        let a = t.a * i.color.a;
        return vec4<f32>(t.rgb * a, a);
    }
    let a = t.a * i.color.a;
    return vec4<f32>(i.color.rgb * a, a);
}
