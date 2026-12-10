//! Author avatars with Gravatar / GitHub noreply lookup, disk cache, and initials fallback.
use crate::config::config_dir;
use egui::{Color32, ColorImage, Context, FontId, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_AVATARS: usize = 96;

enum Entry {
    Pending,
    Image(TextureHandle),
    Initials,
}

struct FetchReq {
    key: String,
    urls: Vec<String>,
    cache_path: Option<PathBuf>,
    ctx: Context,
}

struct FetchResp {
    key: String,
    image: Option<ColorImage>,
}

pub struct AvatarCache {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    in_flight: HashSet<String>,
    tx: Option<Sender<FetchReq>>,
    rx: Receiver<FetchResp>,
    cache_dir: Option<PathBuf>,
}

impl Default for AvatarCache {
    fn default() -> Self {
        let (req_tx, req_rx) = mpsc::channel::<FetchReq>();
        let (resp_tx, resp_rx) = mpsc::channel::<FetchResp>();
        let cache_dir = config_dir().map(|d| d.join("avatars"));

        thread::Builder::new()
            .name("nightgit-avatars".into())
            .spawn(move || {
                while let Ok(req) = req_rx.recv() {
                    let img = load_or_fetch(&req.urls, req.cache_path.as_deref());
                    let _ = resp_tx.send(FetchResp { key: req.key, image: img });
                    req.ctx.request_repaint();
                }
            })
            .ok();

        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            in_flight: HashSet::new(),
            tx: Some(req_tx),
            rx: resp_rx,
            cache_dir,
        }
    }
}

impl AvatarCache {
    fn insert_capped(&mut self, key: String, entry: Entry) {
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= MAX_AVATARS {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                if !self.in_flight.contains(&oldest) {
                    self.entries.remove(&oldest);
                }
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(key, entry);
    }

    pub fn poll(&mut self, ctx: &Context) {
        while let Ok(resp) = self.rx.try_recv() {
            self.in_flight.remove(&resp.key);
            if let Some(color_img) = resp.image {
                let handle = ctx.load_texture(
                    format!("avatar:{}", resp.key),
                    color_img,
                    TextureOptions::LINEAR,
                );
                self.insert_capped(resp.key, Entry::Image(handle));
            } else {
                self.insert_capped(resp.key, Entry::Initials);
            }
        }
    }

    pub fn draw(
        &mut self,
        painter: &Painter,
        ctx: &Context,
        name: &str,
        email: &str,
        center: Pos2,
        radius: f32,
    ) {
        self.poll(ctx);
        let key = email.trim().to_ascii_lowercase();
        if !key.is_empty() && !self.entries.contains_key(&key) && self.in_flight.len() < 40 {
            self.insert_capped(key.clone(), Entry::Pending);
            self.in_flight.insert(key.clone());
            let hash = md5_hex(key.as_bytes());
            let cache_path = self.cache_dir.as_ref().map(|d| d.join(format!("{hash}.png")));
            let urls = avatar_urls(&key, &hash);
            if let Some(tx) = &self.tx {
                let _ = tx.send(FetchReq {
                    key: key.clone(),
                    urls,
                    cache_path,
                    ctx: ctx.clone(),
                });
            }
        }

        if let Some(Entry::Image(tex)) = self.entries.get(&key) {
            let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
            painter.image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            return;
        }

        // Crisp deterministic initials circle fallback.
        let bg = color_for(if key.is_empty() { name } else { &key });
        painter.circle_filled(center, radius, bg);
        let initials = initials_of(name, &key);
        let font = FontId::proportional((radius * 1.05).max(8.0));
        let galley = painter.layout_no_wrap(initials, font, Color32::WHITE);
        painter.galley(center - galley.size() * 0.5, galley, Color32::WHITE);
    }
}

fn avatar_urls(email_lower: &str, md5: &str) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(local) = email_lower.strip_suffix("@users.noreply.github.com") {
        if let Some((id, _user)) = local.split_once('+') {
            if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
                urls.push(format!("https://avatars.githubusercontent.com/u/{id}?size=64"));
            }
        } else if !local.is_empty() {
            urls.push(format!("https://avatars.githubusercontent.com/{local}?size=64"));
        }
    }
    urls.push(format!("https://www.gravatar.com/avatar/{md5}?d=404&s=64"));
    urls
}

fn load_or_fetch(urls: &[String], cache_path: Option<&std::path::Path>) -> Option<ColorImage> {
    if let Some(path) = cache_path
        && let Ok(bytes) = std::fs::read(path)
        && let Some(img) = decode_circle_png(&bytes)
    {
        return Some(img);
    }
    for url in urls {
        let Ok(out) = Command::new("curl.exe")
            .args(["-sL", "--max-time", "4", "-f", url])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            continue;
        };
        if !out.status.success() || out.stdout.is_empty() {
            continue;
        }
        if let Some(img) = decode_circle_png(&out.stdout) {
            if let Some(path) = cache_path {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(path, &out.stdout);
            }
            return Some(img);
        }
    }
    None
}

fn decode_circle_png(bytes: &[u8]) -> Option<ColorImage> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let resized = dyn_img.resize_exact(48, 48, image::imageops::FilterType::Triangle);
    let mut rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let r = cx.min(cy);
    for (x, y, px) in rgba.enumerate_pixels_mut() {
        let dx = x as f32 + 0.5 - cx;
        let dy = y as f32 + 0.5 - cy;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist > r {
            px[3] = 0;
        } else if dist > r - 1.0 {
            let alpha = ((r - dist) * 255.0).clamp(0.0, 255.0) as u8;
            px[3] = ((px[3] as u16 * alpha as u16) / 255) as u8;
        }
    }
    Some(ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()))
}

fn initials_of(name: &str, email: &str) -> String {
    let source = if !name.trim().is_empty() { name.trim() } else { email.trim() };
    let mut parts = source.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty());
    let first = parts.next().and_then(|s| s.chars().next());
    let second = parts.next().and_then(|s| s.chars().next());
    match (first, second) {
        (Some(a), Some(b)) => format!("{}{}", a.to_uppercase(), b.to_uppercase()),
        (Some(a), None) => a.to_uppercase().to_string(),
        _ => "?".to_string(),
    }
}

fn color_for(seed: &str) -> Color32 {
    const PALETTE: [Color32; 8] = [
        Color32::from_rgb(56, 132, 244),
        Color32::from_rgb(139, 92, 246),
        Color32::from_rgb(236, 72, 153),
        Color32::from_rgb(234, 88, 12),
        Color32::from_rgb(22, 163, 74),
        Color32::from_rgb(13, 148, 136),
        Color32::from_rgb(202, 138, 4),
        Color32::from_rgb(79, 70, 229),
    ];
    let mut h: u32 = 2166136261;
    for b in seed.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    PALETTE[(h as usize) % PALETTE.len()]
}

fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]).rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = String::with_capacity(32);
    for v in [a0, b0, c0, d0] {
        for byte in v.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}
