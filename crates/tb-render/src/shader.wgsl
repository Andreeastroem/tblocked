// tblocked Phase 0 shaders: background gradient, glass panels, solid quads, glyphs.
// Colours are sRGB-encoded and blended as such (like most terminals).

struct Globals {
    screen: vec2<f32>,
    kind: u32,      // 0 solid, 1 linear, 2 mesh
    angle: f32,     // degrees, CSS convention (0 = to top, 90 = to right)
    c0: vec4<f32>,
    c1: vec4<f32>,
    c2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

// ---------- background ----------

// One CSS `radial-gradient(at P, color 0, transparent R)` blob (ellipse, farthest-corner).
fn blob(base: vec3<f32>, px: vec2<f32>, at: vec2<f32>, r: f32, color: vec3<f32>) -> vec3<f32> {
    let c = at * g.screen;
    let side = max(c, g.screen - c);           // farthest-side radii
    let d = length((px - c) / side) / 1.41421356; // farthest-corner ellipse
    let a = 1.0 - clamp(d / r, 0.0, 1.0);
    return mix(base, color, a);
}

fn hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

fn background(px: vec2<f32>) -> vec3<f32> {
    var col = g.c0.rgb;
    if (g.kind == 1u) {
        let a = radians(g.angle);
        let dir = vec2<f32>(sin(a), -cos(a));
        let len = abs(g.screen.x * sin(a)) + abs(g.screen.y * cos(a));
        let t = clamp(dot(px - g.screen * 0.5, dir) / len + 0.5, 0.0, 1.0);
        if (t < 0.5) {
            col = mix(g.c0.rgb, g.c1.rgb, t * 2.0);
        } else {
            col = mix(g.c1.rgb, g.c2.rgb, (t - 0.5) * 2.0);
        }
    } else if (g.kind == 2u) {
        // Same layers as the reference demo, bottom-up.
        col = blob(col, px, vec2<f32>(0.18, 0.92), 0.45, g.c2.rgb);
        col = blob(col, px, vec2<f32>(0.72, 0.96), 0.55, g.c1.rgb);
        col = blob(col, px, vec2<f32>(0.88, 0.22), 0.50, g.c2.rgb);
        col = blob(col, px, vec2<f32>(0.12, 0.18), 0.55, g.c1.rgb);
    }
    // Dither to avoid banding in dark gradients.
    return col + (hash(px) - 0.5) / 255.0;
}

struct BgOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_bg(@builtin(vertex_index) i: u32) -> BgOut {
    let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var o: BgOut;
    o.pos = vec4<f32>(xy, 0.0, 1.0);
    return o;
}

@fragment
fn fs_bg(in: BgOut) -> @location(0) vec4<f32> {
    return vec4<f32>(background(in.pos.xy), 1.0);
}

// ---------- shared instanced-rect helpers ----------

fn corner(i: u32) -> vec2<f32> {
    return vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
}

fn to_clip(px: vec2<f32>) -> vec4<f32> {
    let ndc = px / g.screen * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    return vec4<f32>(ndc, 0.0, 1.0);
}

// ---------- glass panels ----------

struct PanelIn {
    @location(0) rect: vec4<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) params: vec4<f32>, // radius, opacity, border alpha, border width
};

struct PanelOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) half_size: vec2<f32>,
    @location(2) @interpolate(flat) tint: vec4<f32>,
    @location(3) @interpolate(flat) params: vec4<f32>,
};

@vertex
fn vs_panel(@builtin(vertex_index) vi: u32, p: PanelIn) -> PanelOut {
    let c = corner(vi);
    let px = p.rect.xy + c * p.rect.zw;
    var o: PanelOut;
    o.pos = to_clip(px);
    o.half_size = p.rect.zw * 0.5;
    o.local = (c - 0.5) * p.rect.zw;
    o.tint = p.tint;
    o.params = p.params;
    return o;
}

fn rounded_box(p: vec2<f32>, half_size: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs_panel(in: PanelOut) -> @location(0) vec4<f32> {
    let radius = in.params.x;
    let opacity = in.params.y;
    let border = in.params.z;
    let bw = in.params.w;
    let d = rounded_box(in.local, in.half_size, radius);
    let cover = clamp(0.5 - d, 0.0, 1.0);
    if (cover <= 0.0) {
        discard;
    }
    // Phase 0 glass: tint over the (smooth) background evaluated at this pixel. Real
    // blur of detailed content arrives with magnify (ARCHITECTURE §9.3 pass 5).
    var col = mix(background(in.pos.xy), in.tint.rgb, opacity);
    let inner = clamp(0.5 - (d + bw), 0.0, 1.0);
    let ring = clamp(cover - inner, 0.0, 1.0) / max(cover, 0.0001);
    col = mix(col, vec3<f32>(1.0), border * ring);
    return vec4<f32>(col, cover);
}

// ---------- solid quads (optionally rounded) ----------

struct QuadIn {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) params: vec4<f32>, // radius, unused
};

struct QuadOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) local: vec2<f32>,
    @location(2) @interpolate(flat) half_size: vec2<f32>,
    @location(3) @interpolate(flat) radius: f32,
};

@vertex
fn vs_quad(@builtin(vertex_index) vi: u32, q: QuadIn) -> QuadOut {
    let c = corner(vi);
    var o: QuadOut;
    o.pos = to_clip(q.rect.xy + c * q.rect.zw);
    o.color = q.color;
    o.local = (c - 0.5) * q.rect.zw;
    o.half_size = q.rect.zw * 0.5;
    o.radius = q.params.x;
    return o;
}

@fragment
fn fs_quad(in: QuadOut) -> @location(0) vec4<f32> {
    if (in.radius <= 0.0) {
        return in.color;
    }
    let d = rounded_box(in.local, in.half_size, in.radius);
    let cover = clamp(0.5 - d, 0.0, 1.0);
    return vec4<f32>(in.color.rgb, in.color.a * cover);
}

// ---------- glyphs ----------

struct GlyphIn {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
};

struct GlyphOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
};

@vertex
fn vs_glyph(@builtin(vertex_index) vi: u32, gl: GlyphIn) -> GlyphOut {
    let c = corner(vi);
    var o: GlyphOut;
    o.pos = to_clip(gl.rect.xy + c * gl.rect.zw);
    o.uv = mix(gl.uv.xy, gl.uv.zw, c);
    o.color = gl.color;
    return o;
}

@fragment
fn fs_glyph(in: GlyphOut) -> @location(0) vec4<f32> {
    let a = textureSample(atlas, samp, in.uv).r;
    return vec4<f32>(in.color.rgb, in.color.a * a);
}
