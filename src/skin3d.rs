// The player preview, drawn on the GPU through egui's OpenGL context: the skin's boxes (base + overlay layers,
// slim or classic arms) and the cape, nearest-pixel textures, simple lighting, depth-tested, MSAA smoothed.
use crate::img::Img;
use eframe::egui;
use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// ------------------------------------------------------------------ geometry

const STRIDE: i32 = 13;  // pos 3, uv 2, normal 3, kind 1 (0 skin, 1 skin overlay, 2 cape), face's texture rect 4 (u0 v0 u1 v1)

// one box in model space (feet at y=0, facing +z), textured the Minecraft way from (ox, oy) on a 64-wide sheet;
// `place` moves / turns it (used for the cape)
fn add_box(out: &mut Vec<f32>, c: [f32; 3], size: [f32; 3], uv: [f32; 2], grow: f32, kind: f32, sheet: [f32; 2], place: &dyn Fn([f32; 3]) -> [f32; 3]) {
    let [w, h, d] = size;
    let [ox, oy] = uv;
    let (hx, hy, hz) = (w / 2.0 + grow, h / 2.0 + grow, d / 2.0 + grow);
    let (x0, x1, y0, y1, z0, z1) = (c[0] - hx, c[0] + hx, c[1] - hy, c[1] + hy, c[2] - hz, c[2] + hz);
    // each face: top-left corner, the corner along u, the corner along v, texture rect (x, y, w, h)
    let faces: [([f32; 3], [f32; 3], [f32; 3], [f32; 4]); 6] = [
        ([x0, y1, z1], [x1, y1, z1], [x0, y0, z1], [ox + d, oy + d, w, h]),                 // front (+z)
        ([x1, y1, z0], [x0, y1, z0], [x1, y0, z0], [ox + 2.0 * d + w, oy + d, w, h]),       // back
        ([x0, y1, z0], [x0, y1, z1], [x0, y0, z0], [ox, oy + d, d, h]),                     // player's right (-x)
        ([x1, y1, z1], [x1, y1, z0], [x1, y0, z1], [ox + d + w, oy + d, d, h]),             // player's left (+x)
        ([x0, y1, z0], [x1, y1, z0], [x0, y1, z1], [ox + d, oy, w, d]),                     // top
        ([x0, y0, z0], [x1, y0, z0], [x0, y0, z1], [ox + d + w, oy, w, d]),                 // bottom: v from back to front
    ];
    for (p, pu, pv, t) in faces {
        let (p, pu, pv) = (place(p), place(pu), place(pv));
        let eu = [pu[0] - p[0], pu[1] - p[1], pu[2] - p[2]];
        let ev = [pv[0] - p[0], pv[1] - p[1], pv[2] - p[2]];
        let n = [ev[1] * eu[2] - ev[2] * eu[1], ev[2] * eu[0] - ev[0] * eu[2], ev[0] * eu[1] - ev[1] * eu[0]];   // outward
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
        let n = [n[0] / l, n[1] / l, n[2] / l];
        // the face's own patch of the texture, pulled in a hair: samples at the very edge (multisampling looks just
        // outside a triangle) must not pick up the next patch's pixels
        let e = 0.01;
        let rect = [(t[0] + e) / sheet[0], (t[1] + e) / sheet[1], (t[0] + t[2] - e) / sheet[0], (t[1] + t[3] - e) / sheet[1]];
        let corner = |s: f32, r: f32| {
            let q = [p[0] + eu[0] * s + ev[0] * r, p[1] + eu[1] * s + ev[1] * r, p[2] + eu[2] * s + ev[2] * r];
            [q[0], q[1], q[2], (t[0] + s * t[2]) / sheet[0], (t[1] + r * t[3]) / sheet[1], n[0], n[1], n[2], kind, rect[0], rect[1], rect[2], rect[3]]
        };
        for (s, r) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 0.0), (1.0, 1.0), (0.0, 1.0)] { out.extend_from_slice(&corner(s, r)); }
    }
}

fn model(slim: bool, cape: bool) -> Vec<f32> {
    let mut v = Vec::with_capacity(13 * 36 * STRIDE as usize);
    let id = |p: [f32; 3]| p;
    let skin = [64.0, 64.0];
    let aw = if slim { 3.0 } else { 4.0 };
    let parts: [([f32; 3], [f32; 3], [f32; 2], [f32; 2], f32); 6] = [
        ([0.0, 28.0, 0.0], [8.0, 8.0, 8.0], [0.0, 0.0], [32.0, 0.0], 0.5),           // head / hat
        ([0.0, 18.0, 0.0], [8.0, 12.0, 4.0], [16.0, 16.0], [16.0, 32.0], 0.25),      // body / jacket
        ([-4.0 - aw / 2.0, 18.0, 0.0], [aw, 12.0, 4.0], [40.0, 16.0], [40.0, 32.0], 0.25),   // right arm
        ([4.0 + aw / 2.0, 18.0, 0.0], [aw, 12.0, 4.0], [32.0, 48.0], [48.0, 48.0], 0.25),    // left arm
        ([-2.0, 6.0, 0.0], [4.0, 12.0, 4.0], [0.0, 16.0], [0.0, 32.0], 0.25),        // right leg
        ([2.0, 6.0, 0.0], [4.0, 12.0, 4.0], [16.0, 48.0], [0.0, 48.0], 0.25),        // left leg
    ];
    for (c, size, base, over, grow) in parts {
        add_box(&mut v, c, size, base, 0.0, 0.0, skin, &id);
        add_box(&mut v, c, size, over, grow, 1.0, skin, &id);
    }
    if cape {
        // hangs from the top of the back, swung out a little; its "front" texture faces away from the player
        let (st, ct) = 10.8f32.to_radians().sin_cos();
        let place = move |p: [f32; 3]| {
            let p = [-p[0], p[1], -p[2]];
            let p = [p[0], p[1] * ct - p[2] * st, p[1] * st + p[2] * ct];
            [p[0], p[1] + 24.0, p[2] - 2.0]
        };
        add_box(&mut v, [0.0, -8.0, 0.5], [10.0, 16.0, 1.0], [0.0, 0.0], 0.0, 2.0, [64.0, 32.0], &place);
    }
    v
}

/// 64x32 skins (before 1.8) have no left arm / leg: mirror the right ones, like the game does
pub fn upgrade_legacy(skin: &Img) -> Img {
    if skin.h * 2 != skin.w { return skin.clone(); }
    let s = skin.w / 64;
    let mut out = Img::new(skin.w, skin.w);
    out.px[..skin.px.len()].copy_from_slice(&skin.px);
    for ((fx, fy), (tx, ty)) in [((0, 16), (16, 48)), ((40, 16), (32, 48))] {
        let rects = |ox: usize, oy: usize| [[ox + 4, oy, 4, 4], [ox + 8, oy, 4, 4], [ox, oy + 4, 4, 12], [ox + 4, oy + 4, 4, 12], [ox + 8, oy + 4, 4, 12], [ox + 12, oy + 4, 4, 12]];
        let (src, dst) = (rects(fx, fy), rects(tx, ty));
        for (i, j) in [(0, 0), (1, 1), (2, 4), (3, 3), (4, 2), (5, 5)] {
            let [sx, sy, w, h] = src[i];
            let [dx, dy, _, _] = dst[j];
            for y in 0..h * s { for x in 0..w * s { out.set(dx * s + x, dy * s + y, skin.get(sx * s + (w * s - 1 - x), sy * s + y)); } }
        }
    }
    out
}

// ------------------------------------------------------------------ matrices (column-major, for OpenGL)

type M4 = [f32; 16];
fn mul(a: &M4, b: &M4) -> M4 {
    let mut r = [0.0; 16];
    for c in 0..4 { for rr in 0..4 { r[c * 4 + rr] = (0..4).map(|k| a[k * 4 + rr] * b[c * 4 + k]).sum(); } }
    r
}
fn translate(x: f32, y: f32, z: f32) -> M4 { [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., x, y, z, 1.] }
fn rot_y(a: f32) -> M4 { let (s, c) = a.sin_cos(); [c, 0., -s, 0., 0., 1., 0., 0., s, 0., c, 0., 0., 0., 0., 1.] }
fn rot_x(a: f32) -> M4 { let (s, c) = a.sin_cos(); [1., 0., 0., 0., 0., c, s, 0., 0., -s, c, 0., 0., 0., 0., 1.] }
fn perspective(fovy: f32, aspect: f32, near: f32, far: f32) -> M4 {
    let f = 1.0 / (fovy / 2.0).tan();
    [f / aspect, 0., 0., 0., 0., f, 0., 0., 0., 0., (far + near) / (near - far), -1., 0., 0., 2.0 * far * near / (near - far), 0.]
}

// ------------------------------------------------------------------ the same picture on the CPU (the terminal version)

/// The player exactly as the GPU preview draws it (same model, camera, light, cape), as a `w`×`h` image with
/// coverage in alpha. Each pixel is 2×2 samples, like the window's multisampling.
pub fn render_cpu(skin: &Img, cape: Option<&Img>, slim: bool, view: &View, w: usize, h: usize) -> Img {
    let fov = 50f32.to_radians();
    let (sw, sh) = (w * 2, h * 2);
    let dist = (4.5 + 16.5 / (fov / 2.0).tan() / view.zoom.max(0.1)).clamp(10.0, 256.0);
    let rot = mul(&rot_x(view.pitch), &rot_y(view.yaw));
    let mv = mul(&translate(0.0, 0.0, -dist), &mul(&rot, &translate(0.0, -16.0, 0.0)));
    let mvp = mul(&perspective(fov, sw as f32 / sh as f32, 1.0, 400.0), &mv);
    let project = move |p: &[f32]| -> Option<[f32; 4]> {
        let c: [f32; 4] = std::array::from_fn(|r| (0..3).map(|k| mvp[k * 4 + r] * p[k]).sum::<f32>() + mvp[12 + r]);
        (c[3] > 0.0).then(|| [(c[0] / c[3] * 0.5 + 0.5) * sw as f32, (0.5 - c[1] / c[3] * 0.5) * sh as f32, c[2] / c[3], 1.0 / c[3]])
    };
    rasterize(skin, cape, slim, w, h, 2, &project)
}

/// The same player for a coarse grid (the terminal): no perspective, one sample per pixel, and each texture pixel
/// exactly `scale`×`scale` pixels when it faces you, lined up with the grid. Turning (`yaw`) keeps rows lined up,
/// so edges stay hard pixel steps at every angle.
pub fn render_sharp(skin: &Img, cape: Option<&Img>, slim: bool, yaw: f32, pitch: f32, w: usize, h: usize) -> Img {
    // as big as fits with some room around it, like the window's framing
    let scale = ((h as f32 * 0.8 / 33.0).min(w as f32 * 0.9 / 18.0)).floor().max(1.0);
    let (cx, base) = ((w / 2) as f32, ((h as f32 + 32.0 * scale) / 2.0).round());   // x = 0 and the feet on pixel edges
    let (sn, cs) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let project = move |p: &[f32]| -> Option<[f32; 4]> {
        let (x, z) = (cs * p[0] + sn * p[2], -sn * p[0] + cs * p[2]);   // turned like rot_y in the window
        let y = p[1] - 16.0;                                              // then tilted around its middle, like rot_x
        let (y, z) = (cp * y - sp * z, sp * y + cp * z);
        Some([cx + x * scale, base - (y + 16.0) * scale, -z / 100.0, 1.0])
    };
    rasterize(skin, cape, slim, w, h, 1, &project)
}

/// draw the model's triangles; `project` gives screen x, y (in samples), depth, 1/w
fn rasterize(skin: &Img, cape: Option<&Img>, slim: bool, w: usize, h: usize, ss: usize, project: &dyn Fn(&[f32]) -> Option<[f32; 4]>) -> Img {
    let (sw, sh) = (w * ss, h * ss);
    let mut out = Img::new(w, h);
    if w == 0 || h == 0 { return out; }
    let skin = upgrade_legacy(skin);
    let verts = model(slim, cape.is_some());
    let mut color = vec![[0u8; 3]; sw * sh];
    let mut hit = vec![false; sw * sh];
    let mut depth = vec![f32::INFINITY; sw * sh];
    let stride = STRIDE as usize;
    for tri in verts.chunks_exact(stride * 3) {
        let v: [&[f32]; 3] = [&tri[..stride], &tri[stride..stride * 2], &tri[stride * 2..]];
        let (Some(a), Some(b), Some(c)) = (project(v[0]), project(v[1]), project(v[2])) else { continue };
        let sp = [a, b, c];
        let area = (sp[1][0] - sp[0][0]) * (sp[2][1] - sp[0][1]) - (sp[2][0] - sp[0][0]) * (sp[1][1] - sp[0][1]);
        if area.abs() < 1e-6 { continue; }
        let kind = v[0][8];
        let rect = [v[0][9], v[0][10], v[0][11], v[0][12]];
        let tex: &Img = if kind > 1.5 { match cape { Some(c) => c, None => continue } } else { &skin };
        let x0 = sp.iter().map(|p| p[0]).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
        let x1 = (sp.iter().map(|p| p[0]).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(sw);
        let y0 = sp.iter().map(|p| p[1]).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
        let y1 = (sp.iter().map(|p| p[1]).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(sh);
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let e = |a: [f32; 4], b: [f32; 4]| (b[0] - a[0]) * (py - a[1]) - (px - a[0]) * (b[1] - a[1]);
                let (w0, w1, w2) = (e(sp[1], sp[2]) / area, e(sp[2], sp[0]) / area, e(sp[0], sp[1]) / area);
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 { continue; }   // either winding: dividing by `area` fixes the sign
                let z = w0 * sp[0][2] + w1 * sp[1][2] + w2 * sp[2][2];
                let i = y * sw + x;
                if z >= depth[i] { continue; }
                let iw = w0 * sp[0][3] + w1 * sp[1][3] + w2 * sp[2][3];
                let uv = |k: usize| (w0 * v[0][k] * sp[0][3] + w1 * v[1][k] * sp[1][3] + w2 * v[2][k] * sp[2][3]) / iw;
                let (u, vv) = (uv(3).clamp(rect[0], rect[2]), uv(4).clamp(rect[1], rect[3]));
                let t = tex.get(((u * tex.w as f32) as usize).min(tex.w - 1), ((vv * tex.h as f32) as usize).min(tex.h - 1));
                if kind > 0.5 && kind < 1.5 && t[3] < 128 { continue; }   // see-through parts of the outer layer
                if kind > 1.5 && t[3] < 3 { continue; }
                let lit = |c: u8| (c as f32 * AMBIENT).round().min(255.0) as u8;   // CAMERA is 0: flat light
                color[i] = [lit(t[0]), lit(t[1]), lit(t[2])];
                hit[i] = true;
                depth[i] = z;
            }
        }
    }
    // ss×ss samples per pixel: average the colour of what was hit, coverage in alpha
    for y in 0..h {
        for x in 0..w {
            let (mut sum, mut n) = ([0u32; 3], 0u32);
            for dy in 0..ss { for dx in 0..ss {
                let i = (y * ss + dy) * sw + x * ss + dx;
                if hit[i] { for k in 0..3 { sum[k] += color[i][k] as u32; } n += 1; }
            } }
            if n > 0 { out.set(x, y, [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, (n * 255 / (ss * ss) as u32) as u8]); }
        }
    }
    out
}

// ------------------------------------------------------------------ OpenGL

// head-on, skinview3d shows a front face's texture colour 243 as 232: × 0.955, straight on the colour values
const LIT_FRONT: f32 = 0.955;
const AMBIENT: f32 = LIT_FRONT;
const CAMERA: f32 = 0.0;

pub struct View { pub yaw: f32, pub pitch: f32, pub zoom: f32 }

/// what one preview shows; `key`s name the images so they're uploaded to the GPU only once
pub struct Req { pub skin: Arc<Img>, pub skin_key: String, pub cape: Option<(Arc<Img>, String)>, pub slim: bool, pub view: View }

pub struct SkinGl {
    program: glow::Program,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    textures: HashMap<String, glow::Texture>,
}

// Lit like skinview3d (three.js, colour management off): colour values × (ambient + light at the camera).
// AMBIENT : CAMERA = 3 : 0.6 as in skinview3d; their sum matches its brightness head-on.
const VERT: &str = r#"
IN vec3 a_pos; IN vec2 a_uv; IN vec3 a_normal; IN float a_kind; IN vec4 a_rect;
uniform mat4 u_proj; uniform mat4 u_view;
OUT vec2 v_uv; OUT float v_kind; OUT vec3 v_normal; OUT vec3 v_pos; OUT vec4 v_rect;
void main() {
    vec4 p = u_view * vec4(a_pos, 1.0);
    v_pos = p.xyz;
    v_normal = (u_view * vec4(a_normal, 0.0)).xyz;
    v_uv = a_uv; v_kind = a_kind; v_rect = a_rect;
    gl_Position = u_proj * p;
}"#;

const FRAG: &str = r#"
IN vec2 v_uv; IN float v_kind; IN vec3 v_normal; IN vec3 v_pos; IN vec4 v_rect;
uniform sampler2D u_skin; uniform sampler2D u_cape;
void main() {
    vec2 uv = clamp(v_uv, v_rect.xy, v_rect.zw);
    vec4 c = v_kind > 1.5 ? TEX(u_cape, uv) : TEX(u_skin, uv);
    if (v_kind > 0.5 && v_kind < 1.5 && c.a < 0.5) discard;   // see-through parts of the outer layer
    if (v_kind > 1.5 && c.a < 0.01) discard;
    // abs: the inside of the outer layer is lit like its outside
    float lit = AMBIENT + CAMERA * abs(dot(normalize(v_normal), normalize(-v_pos)));
    FRAG_OUT = vec4(clamp(c.rgb * lit, 0.0, 1.0), 1.0);
}"#;

impl SkinGl {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let ver = egui_glow::ShaderVersion::get(gl);
        let new = ver.is_new_shader_interface();
        let head = format!("{}{}", ver.version_declaration(), if ver.is_embedded() { "precision mediump float;\n" } else { "" });
        let head = format!("{head}#define AMBIENT {AMBIENT:.4}\n#define CAMERA {CAMERA:.4}\n");
        let vs = format!("{head}{}{VERT}", if new { "#define IN in\n#define OUT out\n" } else { "#define IN attribute\n#define OUT varying\n" });
        let fs = format!("{head}{}{FRAG}", if new { "#define IN in\nout vec4 frag_out;\n#define FRAG_OUT frag_out\n#define TEX texture\n" }
            else { "#define IN varying\n#define FRAG_OUT gl_FragColor\n#define TEX texture2D\n" });
        unsafe {
            let program = gl.create_program()?;
            let mut shaders = vec![];
            for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
                let s = gl.create_shader(kind)?;
                gl.shader_source(s, &src);
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) { return Err(gl.get_shader_info_log(s)); }
                gl.attach_shader(program, s);
                shaders.push(s);
            }
            for (i, name) in ["a_pos", "a_uv", "a_normal", "a_kind", "a_rect"].iter().enumerate() { gl.bind_attrib_location(program, i as u32, name); }
            gl.link_program(program);
            if !gl.get_program_link_status(program) { return Err(gl.get_program_info_log(program)); }
            for s in shaders { gl.detach_shader(program, s); gl.delete_shader(s); }
            let vao = gl.create_vertex_array()?;
            let vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let mut off = 0;
            for (i, n) in [3, 2, 3, 1, 4].into_iter().enumerate() {
                gl.enable_vertex_attrib_array(i as u32);
                gl.vertex_attrib_pointer_f32(i as u32, n, glow::FLOAT, false, STRIDE * 4, off * 4);
                off += n;
            }
            gl.bind_vertex_array(None);
            Ok(Self { program, vao, vbo, textures: HashMap::new() })
        }
    }

    fn texture(&mut self, gl: &glow::Context, key: &str, img: &Img) -> glow::Texture {
        if let Some(t) = self.textures.get(key) { return *t; }
        if self.textures.len() > 48 {   // forget old ones now and then
            for (_, t) in self.textures.drain() { unsafe { gl.delete_texture(t) } }
        }
        unsafe {
            let t = gl.create_texture().unwrap();
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            for (p, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                           (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
            }
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, img.w as i32, img.h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&img.px)));
            self.textures.insert(key.to_string(), t);
            t
        }
    }

    fn paint(&mut self, gl: &glow::Context, info: &egui::PaintCallbackInfo, req: &Req) {
        let skin_tex = self.texture(gl, &req.skin_key, &req.skin);
        let cape_tex = req.cape.as_ref().map(|(img, key)| self.texture(gl, key, img));
        let verts = model(req.slim, cape_tex.is_some());
        let vp = info.viewport_in_pixels();
        let aspect = vp.width_px as f32 / vp.height_px.max(1) as f32;
        // skinview3d's camera: fov 50, looking at the player's middle, this far away
        let fov = 50f32.to_radians();
        let dist = (4.5 + 16.5 / (fov / 2.0).tan() / req.view.zoom.max(0.1)).clamp(10.0, 256.0);
        let rot = mul(&rot_x(req.view.pitch), &rot_y(req.view.yaw));
        let view = mul(&translate(0.0, 0.0, -dist), &mul(&rot, &translate(0.0, -16.0, 0.0)));
        let proj = perspective(fov, aspect, 1.0, 400.0);
        unsafe {
            let clip = info.clip_rect_in_pixels();
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(clip.left_px, clip.from_bottom_px, clip.width_px, clip.height_px);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.depth_mask(true);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            gl.use_program(Some(self.program));
            let loc = |n: &str| gl.get_uniform_location(self.program, n);
            gl.uniform_matrix_4_f32_slice(loc("u_proj").as_ref(), false, &proj);
            gl.uniform_matrix_4_f32_slice(loc("u_view").as_ref(), false, &view);
            gl.uniform_1_i32(loc("u_skin").as_ref(), 0);
            gl.uniform_1_i32(loc("u_cape").as_ref(), 1);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(skin_tex));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(cape_tex.unwrap_or(skin_tex)));
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let bytes = std::slice::from_raw_parts(verts.as_ptr() as *const u8, verts.len() * 4);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            gl.draw_arrays(glow::TRIANGLES, 0, verts.len() as i32 / STRIDE);
            gl.bind_vertex_array(None);
            gl.active_texture(glow::TEXTURE0);
            gl.disable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
        }
    }
}

/// a paint callback that draws one preview into `rect`
pub fn callback(gl: Arc<Mutex<SkinGl>>, rect: egui::Rect, req: Req) -> egui::PaintCallback {
    egui::PaintCallback {
        rect,
        callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
            gl.lock().unwrap().paint(painter.gl(), &info, &req);
        })),
    }
}
