use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageFormat, ImageReader};
use lru::LruCache;
use percent_encoding::percent_decode_str;
use std::{
    fmt::Write,
    io::Cursor,
    path::Path,
    sync::{Arc, LazyLock, Mutex},
};

pub fn local(base: &Path, src: &str) -> Option<DynamicImage> {
    let path = percent_decode_str(src.split(['?', '#']).next()?)
        .decode_utf8()
        .ok()?;
    if path.starts_with("//") || path.split('/').next()?.contains(':') {
        return None;
    }
    let file = base.join(path.as_ref());
    if !file.is_file() {
        return None;
    }
    let mut reader = ImageReader::open(file).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o)
    }
    Some(img)
}
pub fn encode(img: &DynamicImage) -> Option<String> {
    let mut data = Cursor::new(Vec::new());
    img.write_to(&mut data, ImageFormat::Png).ok()?;
    Some(STANDARD.encode(data.into_inner()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Bounds {
    pub cols: usize,
    pub rows: usize,
    pub cell: (u32, u32),
}
#[derive(Debug)]
pub struct Picture {
    pub cols: usize,
    pub rows: usize,
    height: usize,
    data: String,
}
type Formulas = LruCache<(String, Bounds), Arc<Picture>>;
impl Bounds {
    pub fn formula(self, tex: &str) -> Option<Arc<Picture>> {
        static CACHE: LazyLock<Mutex<Formulas>> =
            LazyLock::new(|| Mutex::new(LruCache::new(32.try_into().unwrap())));
        let key = (tex.to_owned(), self);
        if let Some(p) = CACHE.lock().unwrap().get(&key) {
            return Some(p.clone());
        }
        let png = crate::math::png(tex, self.cell.1)?;
        let p = self.fit(image::load_from_memory(&png).ok()?, true)?;
        CACHE.lock().unwrap().put(key, p.clone());
        Some(p)
    }
    pub fn fit(self, mut img: DynamicImage, math: bool) -> Option<Arc<Picture>> {
        let (cw, ch) = self.cell;
        let (w, h) = img.dimensions();
        let factor = if math { 2 } else { 1 };
        let max_w = (self.cols.min(if math { 256 } else { 60 }) as u32 * cw).min(2048);
        let max_h = (self.rows.min(20) as u32 * ch).min(1024);
        if w == 0 || h == 0 || max_w == 0 || max_h == 0 {
            return None;
        }
        if math && (w > max_w * 5 || h > max_h * 5) {
            return None;
        }
        if w > max_w * factor || h > max_h * factor {
            img = img.thumbnail(max_w * factor, max_h * factor)
        }
        let cols = img.width().div_ceil(cw * factor);
        let rows = img.height().div_ceil(ch * factor);
        let mut canvas = DynamicImage::new_rgba8(cols * cw * factor, rows * ch * factor);
        let x = (canvas.width() - img.width()) / 2;
        let y = (canvas.height() - img.height()) / 2;
        image::imageops::overlay(&mut canvas, &img, x.into(), y.into());
        Some(Arc::new(Picture {
            cols: cols as usize,
            rows: rows as usize,
            height: canvas.height() as usize,
            data: encode(&canvas)?,
        }))
    }
}
impl Picture {
    pub fn transmit(&self, out: &mut String, id: Option<u32>) {
        let header = match id {
            Some(n) => format!("a=t,f=100,t=d,i={n},"),
            None => format!("a=T,f=100,t=d,c={},r={},C=1,", self.cols, self.rows),
        };
        for (n, part) in self.data.as_bytes().chunks(4096).enumerate() {
            let more = u8::from((n + 1) * 4096 < self.data.len());
            if n == 0 {
                write!(out, "\x1b_G{header}q=2,m={more};").unwrap();
            } else {
                write!(out, "\x1b_Gm={more},q=2;").unwrap();
            }
            out.push_str(std::str::from_utf8(part).unwrap());
            out.push_str("\x1b\\");
        }
    }
    pub fn draw(&self, out: &mut String, id: u32, first: usize, count: usize) {
        let y = self.height * first / self.rows;
        let h = self.height * (first + count) / self.rows - y;
        write!(
            out,
            "\x1b_Ga=p,i={id},p=1,y={y},h={h},c={},r={count},C=1,q=2\x1b\\",
            self.cols
        )
        .unwrap();
    }
}
