// RGBA images: PNG in/out, the plain built-in capes, and the skin / cape templates.
#[derive(Clone)]
pub struct Img { pub w: usize, pub h: usize, pub px: Vec<u8> }   // RGBA, row-major

impl Img {
    pub fn new(w: usize, h: usize) -> Self { Self { w, h, px: vec![0; w * h * 4] } }
    #[inline] pub fn get(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.w + x) * 4;
        [self.px[i], self.px[i + 1], self.px[i + 2], self.px[i + 3]]
    }
    #[inline] pub fn set(&mut self, x: usize, y: usize, c: [u8; 4]) {
        let i = (y * self.w + x) * 4;
        self.px[i..i + 4].copy_from_slice(&c);
    }
    pub fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, c: [u8; 4]) {
        for yy in y..(y + h).min(self.h) { for xx in x..(x + w).min(self.w) { self.set(xx, yy, c); } }
    }
}

pub fn decode(bytes: &[u8]) -> Result<Img, String> {
    let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = d.read_info().map_err(|e| format!("not a PNG: {e}"))?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("PNG too big")?];
    let info = r.next_frame(&mut buf).map_err(|e| format!("bad PNG: {e}"))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let src = &buf[..info.buffer_size()];
    let mut out = Img::new(w, h);
    let ch = match info.color_type {
        png::ColorType::Rgba => 4, png::ColorType::Rgb => 3, png::ColorType::GrayscaleAlpha => 2, png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return Err("unsupported PNG".into()),
    };
    for i in 0..w * h {
        let p = &src[i * ch..i * ch + ch];
        let c = match ch { 4 => [p[0], p[1], p[2], p[3]], 3 => [p[0], p[1], p[2], 255], 2 => [p[0], p[0], p[0], p[1]], _ => [p[0], p[0], p[0], 255] };
        out.px[i * 4..i * 4 + 4].copy_from_slice(&c);
    }
    Ok(out)
}

pub fn encode(img: &Img) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, img.w as u32, img.h as u32);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().unwrap();
        w.write_image_data(&img.px).unwrap();
    }
    out
}

/// one colour all over the cape and the elytra (64x32)
pub fn plain_cape(c: [u8; 4]) -> Img {
    let mut img = Img::new(64, 32);
    img.fill(0, 0, 22, 17, c);
    img.fill(22, 0, 24, 22, c);
    img
}

// one box part unwrapped Minecraft-style: [x, y, w, h] for top, bottom, right, front, left, back
fn faces(ox: usize, oy: usize, w: usize, h: usize, d: usize) -> [[usize; 4]; 6] {
    [[ox + d, oy, w, d], [ox + d + w, oy, w, d], [ox, oy + d, d, h], [ox + d, oy + d, w, h], [ox + d + w, oy + d, d, h], [ox + 2 * d + w, oy + d, w, h]]
}
const SHADES: [u8; 6] = [0xd0, 0x70, 0x90, 0xff, 0xb0, 0x50];   // top, bottom, right, front, left, back

fn paint(img: &mut Img, parts: &[[usize; 5]], alpha: u8) {
    for &[ox, oy, w, h, d] in parts {
        for (i, [x, y, fw, fh]) in faces(ox, oy, w, h, d).into_iter().enumerate() {
            let g = SHADES[i];
            img.fill(x, y, fw, fh, [g, g, g, alpha]);
        }
    }
}

/// every face of every part in its own shade, so you can see where to paint; overlay layers see-through
pub fn skin_template() -> Img {
    let mut img = Img::new(64, 64);
    paint(&mut img, &[[0, 0, 8, 8, 8], [16, 16, 8, 12, 4], [40, 16, 4, 12, 4], [0, 16, 4, 12, 4], [16, 48, 4, 12, 4], [32, 48, 4, 12, 4]], 255);
    paint(&mut img, &[[32, 0, 8, 8, 8], [16, 32, 8, 12, 4], [40, 32, 4, 12, 4], [0, 32, 4, 12, 4], [0, 48, 4, 12, 4], [48, 48, 4, 12, 4]], 89);
    img
}

pub fn cape_template() -> Img {
    let mut img = Img::new(64, 32);
    paint(&mut img, &[[0, 0, 10, 16, 1]], 255);
    paint(&mut img, &[[22, 0, 10, 20, 2]], 153);
    img
}
