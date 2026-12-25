// Scene shaders: background gradient, lit model, overlay lines.
// All colors are linear; the render target is sRGB so encoding is automatic.

struct Uniforms {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    // xyz: camera forward, w: 1.0 for orthographic projection.
    forward: vec4<f32>,
    key_dir: vec4<f32>,
    fill_dir: vec4<f32>,
    model_color: vec4<f32>,
    back_color: vec4<f32>,
    bg_top: vec4<f32>,
    bg_bottom: vec4<f32>,
    // xy: size of the image in pixels, z: size of a pixel in world units
    // (perspective: at distance 1 from the eye), w: pixels per point.
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

// Per-layer colors (model, highlighted `#`, background `%`).
struct Layer {
    // rgb + opacity.
    front: vec4<f32>,
    back: vec4<f32>,
};

@group(1) @binding(0) var<uniform> layer: Layer;

// ---------------------------------------------------------------- background

struct BgOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) t: f32,
};

@vertex
fn vs_background(@builtin(vertex_index) i: u32) -> BgOut {
    // Single triangle covering the whole viewport.
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: BgOut;
    out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.t = uv.y;
    return out;
}

@fragment
fn fs_background(in: BgOut) -> @location(0) vec4<f32> {
    return vec4<f32>(mix(u.bg_bottom.rgb, u.bg_top.rgb, clamp(in.t, 0.0, 1.0)), 1.0);
}

// --------------------------------------------------------------------- model

struct MeshIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Linear color and opacity from `color()`; a negative opacity means
    // "use the layer's color".
    @location(2) color: vec4<f32>,
};

struct MeshOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
};

fn mesh_vertex(v: MeshIn) -> MeshOut {
    var out: MeshOut;
    out.clip = u.view_proj * vec4<f32>(v.position, 1.0);
    out.world = v.position;
    out.normal = v.normal;
    out.color = v.color;
    return out;
}

@vertex
fn vs_mesh(v: MeshIn) -> MeshOut {
    return mesh_vertex(v);
}

// A little nearer than it is (but behind the edges), to win over the faces of
// the model it lies on.
@vertex
fn vs_preview(v: MeshIn) -> MeshOut {
    var out = mesh_vertex(v);
    out.clip.z -= 1e-5 * out.clip.w;
    return out;
}

@fragment
fn fs_mesh(in: MeshOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    let colored = in.color.a >= 0.0;
    var color = layer.front;
    if (colored) {
        color = in.color;
    }
    // Back faces are visible only through holes or inverted triangles:
    // tint them so such defects stand out, as OpenSCAD does. The inside of
    // a translucent colored shape is its own color, darker.
    if (!front) {
        n = -n;
        if (colored && in.color.a < 1.0) {
            color = vec4<f32>(in.color.rgb * 0.7, in.color.a);
        } else {
            color = layer.back;
        }
    }
    let base = color.rgb;

    var to_eye = normalize(u.eye.xyz - in.world);
    if (u.forward.w > 0.5) {
        to_eye = -u.forward.xyz;
    }

    let key = max(dot(n, u.key_dir.xyz), 0.0);
    let fill = max(dot(n, u.fill_dir.xyz), 0.0);
    let sky = mix(vec3<f32>(0.20, 0.19, 0.18), vec3<f32>(0.42, 0.45, 0.50), n.z * 0.5 + 0.5);
    let half_vec = normalize(u.key_dir.xyz + to_eye);
    let spec = pow(max(dot(n, half_vec), 0.0), 48.0) * 0.18;

    let lit = base * (sky * 0.45 + vec3<f32>(key * 0.85 + fill * 0.18)) + vec3<f32>(spec);
    return vec4<f32>(lit, color.a);
}

// --------------------------------------------------------------------- lines

struct LineIn {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

fn line_vertex(v: LineIn) -> LineOut {
    var out: LineOut;
    out.clip = u.view_proj * vec4<f32>(v.position, 1.0);
    out.color = v.color;
    return out;
}

@vertex
fn vs_line(v: LineIn) -> LineOut {
    return line_vertex(v);
}

// Model outlines lie exactly on the surface: pull them slightly towards the
// camera so they win the depth test against their own faces.
@vertex
fn vs_edge(v: LineIn) -> LineOut {
    var out = line_vertex(v);
    out.clip.z -= 2e-5 * out.clip.w;
    return out;
}

@fragment
fn fs_line(in: LineOut) -> @location(0) vec4<f32> {
    return in.color;
}

// --------------------------------------------------------------- thick lines

// One instance per segment, drawn as a rectangle facing the viewer (GPU
// lines are always one pixel wide on some platforms).
struct ThickIn {
    @location(0) start: vec3<f32>,
    @location(1) end: vec3<f32>,
    @location(2) color: vec4<f32>,
    // In points.
    @location(3) width: f32,
};

// Moves a point towards the viewer by some pixels, without changing where it
// appears, so that the faces next to an edge do not cover half of its line.
fn pulled(p: vec3<f32>, pixels: f32) -> vec3<f32> {
    if (u.forward.w > 0.5) {
        return p - u.forward.xyz * (pixels * u.screen.z);
    }
    return p + (u.eye.xyz - p) * min(pixels * u.screen.z, 0.5);
}

@vertex
fn vs_thick(v: ThickIn, @builtin(vertex_index) i: u32) -> LineOut {
    let width = v.width * u.screen.w;
    var a = u.view_proj * vec4<f32>(pulled(v.start, width), 1.0);
    var b = u.view_proj * vec4<f32>(pulled(v.end, width), 1.0);
    var out: LineOut;
    out.color = v.color;
    // Cut at the near plane: behind the eye the projection is meaningless.
    if (a.z < 0.0 && b.z < 0.0) {
        out.clip = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        return out;
    }
    if (a.z < 0.0) {
        a = mix(a, b, a.z / (a.z - b.z));
    } else if (b.z < 0.0) {
        b = mix(b, a, b.z / (b.z - a.z));
    }

    let half_size = u.screen.xy * 0.5;
    let delta = (b.xy / b.w - a.xy / a.w) * half_size;
    let len = length(delta);
    var along = vec2<f32>(1.0, 0.0);
    if (len > 1e-4) {
        along = delta / len;
    }
    let across = vec2<f32>(-along.y, along.x);

    // Two triangles: 0 1 2 and 3 4 5, the square ends covering the joints.
    let at_end = i == 1u || i == 2u || i == 4u;
    let left = i == 2u || i == 4u || i == 5u;
    let p = select(a, b, at_end);
    let offset = (along * select(-1.0, 1.0, at_end) + across * select(-1.0, 1.0, left))
        * (width * 0.5);
    out.clip = vec4<f32>(p.xy + offset / half_size * p.w, p.z, p.w);
    return out;
}
