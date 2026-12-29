//! Liquid Glass GIF: Liquid Glass interface with a custom animated GIF or static image background,
//! including blur, sharpness, speed, animation toggle and dimming controls.
use super::*;
use appearance::Setting;
use image::{codecs::gif::GifDecoder, imageops::FilterType, AnimationDecoder, DynamicImage};
use library::setting_row;
use std::io::Cursor;
use std::path::Path;

pub const SETTINGS: &[Setting] = &[
    Setting::own("glass", "Glass", Desk::glass_settings),
    Setting::choice("background", "Background of the window", &["GIF / Image", "From the music", "From the theme"]),
    Setting::own("gif-file", "Background file", Desk::gif_background_settings),
    Setting::switch("gif-animate", "Animate GIF", true),
    Setting::slider("gif-speed", "GIF speed", (25., 300.), 100., "%"),
    Setting::slider("gif-blur", "Background blur", (0., 100.), 0., "%"),
    Setting::slider("gif-sharpness", "Background sharpness", (0., 100.), 0., "%"),
    Setting::slider("gif-dim", "Background dimming", (0., 90.), 35., "%"),
    Setting::switch("blurred-artwork", "Blurred artwork", true),
];

/// Max file size accepted for a custom background GIF or image (64 MB).
const MAX_BYTES: u64 = 64 << 20;
/// Cap decoded frames so very long GIFs stay fast and light on VRAM.
#[cfg(not(target_os = "android"))]
const MAX_FRAMES: usize = 240;
#[cfg(target_os = "android")]
const MAX_FRAMES: usize = 140;
/// Smallest delay per frame (in ms) so broken 0ms GIFs don't spin at 1000 fps.
const MIN_DELAY_MS: u32 = 20;
/// Debounce before re-filtering frames when dragging blur/sharpness sliders.
const EFFECT_DEBOUNCE: f64 = 0.14;

pub fn is_supported_media(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ["gif", "png", "jpg", "jpeg", "webp"].iter().any(|k| ext.eq_ignore_ascii_case(k)))
}

#[derive(Clone)]
struct RawFrame {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    delay_ms: u32,
}

struct ProcessedFrame {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    delay_ms: u32,
}

struct DecodedBatch {
    generation: u64,
    raw: Option<Arc<Vec<RawFrame>>>,
    processed: Vec<ProcessedFrame>,
    aspect: f32,
}

struct UploadedFrame {
    id: ImageId,
    delay_ms: u32,
}

#[derive(Default)]
pub struct GifBackdrop {
    path: Option<String>,
    effect: (u8, u8),
    pending_effect: Option<((u8, u8), f64)>,
    generation: u64,
    loading: Option<mpsc::Receiver<Option<DecodedBatch>>>,
    picker: Option<mpsc::Receiver<Option<String>>>,
    raw: Option<Arc<Vec<RawFrame>>>,
    frames: Vec<UploadedFrame>,
    aspect: f32,
    frame_idx: usize,
    frame_since: f64,
    fade_since: f64,
    failed: bool,
}

impl GifBackdrop {
    /// Starts the native file dialog on a background thread so the window stays responsive.
    pub fn start_pick(&mut self) {
        if self.picker.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(native::pick_background_media());
        });
        self.picker = Some(rx);
    }

    /// Returns a newly chosen file path once the native dialog closes.
    pub fn poll_picker(&mut self, ctx: &mut Context) -> Option<String> {
        let rx = self.picker.as_ref()?;
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(80));
                None
            }
            Ok(picked) => {
                self.picker = None;
                ctx.request_repaint();
                picked
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.picker = None;
                None
            }
        }
    }

    /// Releases GPU textures without forgetting which path is configured (e.g. on minimize/sleep).
    pub fn release_gpu(&mut self, ctx: &mut Context) {
        for f in self.frames.drain(..) {
            ctx.remove_image(f.id);
        }
        self.loading = None;
        self.pending_effect = None;
    }

    fn reset_all(&mut self, ctx: &mut Context) {
        self.release_gpu(ctx);
        self.raw = None;
        self.path = None;
        self.aspect = 1.;
        self.frame_idx = 0;
        self.failed = false;
    }

    fn spawn_load(&mut self, path: String, blur: u8, sharp: u8) {
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let decoded = load_media_from_disk(Path::new(&path), blur, sharp, gen);
            let _ = tx.send(decoded);
        });
        self.loading = Some(rx);
    }

    fn spawn_refilter(&mut self, blur: u8, sharp: u8) {
        let Some(raw) = self.raw.clone() else { return };
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        let aspect = self.aspect;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let processed = filter_frames(&raw, blur, sharp);
            let _ = tx.send(Some(DecodedBatch {
                generation: gen,
                raw: None,
                processed,
                aspect,
            }));
        });
        self.loading = Some(rx);
    }

    /// Draws the active GIF/image behind everything. Returns `true` if a frame was drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        ctx: &mut Context,
        path: Option<&str>,
        animate: bool,
        speed_pct: f32,
        blur_pct: f32,
        sharp_pct: f32,
        dim_pct: f32,
    ) -> bool {
        let path = path.map(str::trim).filter(|p| !p.is_empty());
        let blur = blur_pct.clamp(0., 100.).round() as u8;
        let sharp = sharp_pct.clamp(0., 100.).round() as u8;
        let desired_effect = (blur, sharp);

        // 1. Path changed or cleared
        if self.path.as_deref() != path {
            self.reset_all(ctx);
            self.path = path.map(str::to_owned);
            self.effect = desired_effect;
            if let Some(p) = path {
                self.spawn_load(p.to_owned(), blur, sharp);
            }
        } else if path.is_some() && self.frames.is_empty() && self.loading.is_none() && !self.failed {
            // Reload after sleep/release_gpu
            if self.raw.is_some() {
                self.effect = desired_effect;
                self.spawn_refilter(blur, sharp);
            } else if let Some(p) = self.path.clone() {
                self.effect = desired_effect;
                self.spawn_load(p, blur, sharp);
            }
        }

        // 2. Blur/sharpness changed -> debounce then re-filter cached raw frames
        if self.path.is_some() && !self.failed && desired_effect != self.effect {
            match self.pending_effect {
                Some((eff, _)) if eff == desired_effect => {}
                _ => self.pending_effect = Some((desired_effect, ctx.time)),
            }
        } else {
            self.pending_effect = None;
        }
        if let Some((eff, since)) = self.pending_effect {
            let elapsed = ctx.time - since;
            if elapsed >= EFFECT_DEBOUNCE {
                self.pending_effect = None;
                self.effect = eff;
                if self.raw.is_some() {
                    self.spawn_refilter(eff.0, eff.1);
                } else if let Some(p) = self.path.clone() {
                    self.spawn_load(p, eff.0, eff.1);
                }
            } else {
                let wait = ((EFFECT_DEBOUNCE - elapsed) * 1000.).clamp(16., 150.) as u64;
                ctx.request_repaint_after(Duration::from_millis(wait));
            }
        }

        // 3. Poll worker thread
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(24));
                }
                Ok(Some(batch)) => {
                    self.loading = None;
                    if batch.generation == self.generation {
                        let was_empty = self.frames.is_empty();
                        for old in self.frames.drain(..) {
                            ctx.remove_image(old.id);
                        }
                        if let Some(raw) = batch.raw {
                            self.raw = Some(raw);
                        }
                        self.aspect = batch.aspect.max(0.01);
                        self.frames = batch
                            .processed
                            .into_iter()
                            .map(|f| UploadedFrame {
                                id: ctx.add_image(f.w, f.h, f.rgba),
                                delay_ms: f.delay_ms.max(MIN_DELAY_MS),
                            })
                            .collect();
                        if self.frames.is_empty() {
                            self.failed = true;
                        } else {
                            self.failed = false;
                            if self.frame_idx >= self.frames.len() {
                                self.frame_idx = 0;
                            }
                            if was_empty {
                                self.frame_since = ctx.time;
                                self.fade_since = ctx.time;
                            }
                            ctx.request_repaint();
                        }
                    }
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.loading = None;
                    if self.frames.is_empty() {
                        self.failed = true;
                    }
                }
            }
        }

        if self.frames.is_empty() {
            return false;
        }

        // 4. Advance GIF frame according to delay & speed
        let moving = self.frames.len() > 1 && animate && !ctx.theme.reduce_motion;
        if moving {
            let speed = (speed_pct / 100.).clamp(0.25, 3.0) as f64;
            let mut delay_s = (self.frames[self.frame_idx].delay_ms as f64 / 1000.) / speed;
            let elapsed = (ctx.time - self.frame_since).max(0.);
            if elapsed >= delay_s {
                // Step forward without spinning endlessly if the app just woke up from sleep.
                let mut left = elapsed.min(2.0);
                let mut steps = 0;
                while left >= delay_s && steps < 16 {
                    left -= delay_s;
                    self.frame_idx = (self.frame_idx + 1) % self.frames.len();
                    delay_s = (self.frames[self.frame_idx].delay_ms as f64 / 1000.) / speed;
                    steps += 1;
                }
                self.frame_since = ctx.time - left.min(delay_s);
            }
            let remain_s = (delay_s - (ctx.time - self.frame_since)).max(0.008);
            ctx.request_repaint_after(Duration::from_secs_f64(remain_s));
        }

        // 5. Fade-in and draw full-bleed cover + dimming veil
        let t = if ctx.theme.reduce_motion {
            1.
        } else {
            ((ctx.time - self.fade_since) * 3.).clamp(0., 1.) as f32
        };
        if t < 1. {
            ctx.request_repaint();
        }
        let s = ctx.screen;
        let frame = &self.frames[self.frame_idx];
        let veil = (dim_pct / 100.).clamp(0., 0.95);
        let mut p = ctx.background();
        p.image(s, 0., frame.id, cover(self.aspect, s), Color::white(t));
        if veil > 0.001 {
            p.fill(s, 0., Color::black(veil * t));
        }
        true
    }
}

/// The part of a picture that fills `a` without changing its shape.
fn cover(aspect: f32, a: Rect) -> Rect {
    let k = a.width() / a.height().max(1.) / aspect.max(0.01);
    let (w, h) = if k < 1. { (k, 1.) } else { (1., 1. / k) };
    rect((1. - w) * 0.5, (1. - h) * 0.5, w, h)
}

fn load_media_from_disk(path: &Path, blur: u8, sharp: u8, generation: u64) -> Option<DecodedBatch> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() <= MAX_BYTES)?;
    if meta.len() == 0 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let raw = decode_media_bytes(&bytes, path.extension().and_then(|e| e.to_str()))?;
    if raw.is_empty() {
        return None;
    }
    let aspect = raw[0].w as f32 / raw[0].h.max(1) as f32;
    let raw = Arc::new(raw);
    let processed = filter_frames(&raw, blur, sharp);
    Some(DecodedBatch {
        generation,
        raw: Some(raw),
        processed,
        aspect,
    })
}

fn decode_media_bytes(bytes: &[u8], ext: Option<&str>) -> Option<Vec<RawFrame>> {
    let is_gif = bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || ext.is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    if is_gif {
        if let Ok(decoder) = GifDecoder::new(Cursor::new(bytes)) {
            let frames: Vec<_> = decoder.into_frames().take(MAX_FRAMES).filter_map(Result::ok).collect();
            if !frames.is_empty() {
                // Scale down animated GIFs smoothly to keep VRAM bounded and filtering fast.
                let max_dim = if cfg!(target_os = "android") {
                    if frames.len() > 80 {
                        480
                    } else if frames.len() > 35 {
                        640
                    } else {
                        720
                    }
                } else if frames.len() > 120 {
                    640
                } else if frames.len() > 45 {
                    960
                } else {
                    1280
                };
                let mut out = Vec::with_capacity(frames.len());
                for frame in frames {
                    let (num, den) = frame.delay().numer_denom_ms();
                    let delay_ms = if den == 0 { 100 } else { (num / den).max(MIN_DELAY_MS) };
                    let rgba = frame.into_buffer();
                    let (w, h) = (rgba.width(), rgba.height());
                    let img = if w.max(h) > max_dim {
                        DynamicImage::ImageRgba8(rgba).resize(max_dim, max_dim, FilterType::Triangle).into_rgba8()
                    } else {
                        rgba
                    };
                    out.push(RawFrame {
                        w: img.width(),
                        h: img.height(),
                        rgba: img.into_raw(),
                        delay_ms,
                    });
                }
                if !out.is_empty() {
                    return Some(out);
                }
            }
        }
    }
    // Fallback / static image (PNG, JPEG, WebP, or single-frame GIF)
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > 1920 {
        img.resize(1920, 1920, FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.into_rgba8();
    Some(vec![RawFrame {
        w: rgba.width(),
        h: rgba.height(),
        rgba: rgba.into_raw(),
        delay_ms: 1000,
    }])
}

fn filter_frames(raw: &[RawFrame], blur_pct: u8, sharp_pct: u8) -> Vec<ProcessedFrame> {
    raw.iter()
        .map(|f| ProcessedFrame {
            w: f.w,
            h: f.h,
            rgba: apply_effects(&f.rgba, f.w, f.h, blur_pct, sharp_pct),
            delay_ms: f.delay_ms,
        })
        .collect()
}

/// Applies optional fast Gaussian-like blur and unsharp-mask sharpness to an RGBA buffer.
pub(crate) fn apply_effects(src: &[u8], w: u32, h: u32, blur_pct: u8, sharp_pct: u8) -> Vec<u8> {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w < 2 || h < 2 || src.len() < expected {
        return src.to_vec();
    }
    let mut buf = src[..expected].to_vec();
    // Apply sharpness before blur (or alone when blur is 0).
    if sharp_pct > 0 {
        let amount = (sharp_pct as f32 / 100.) * 2.2;
        buf = unsharp_mask(&buf, w as usize, h as usize, amount);
    }
    if blur_pct > 0 {
        // Radius scales with image size so 50% looks consistent on 640p and 1920p images.
        let scale = (w.max(h) as f32 / 960.).clamp(0.5, 2.0);
        let radius = ((blur_pct as f32 / 100.) * 24. * scale).round().max(1.) as usize;
        box_blur_3pass(&mut buf, w as usize, h as usize, radius);
    }
    buf
}

fn unsharp_mask(src: &[u8], w: usize, h: usize, amount: f32) -> Vec<u8> {
    let mut blurred = src.to_vec();
    let mut tmp = vec![0u8; src.len()];
    box_blur_h(&blurred, &mut tmp, w, h, 1);
    box_blur_v(&tmp, &mut blurred, w, h, 1);
    let mut out = vec![0u8; src.len()];
    for i in (0..src.len()).step_by(4) {
        for c in 0..3 {
            let orig = src[i + c] as f32;
            let low = blurred[i + c] as f32;
            let v = (orig + amount * (orig - low)).clamp(0., 255.);
            out[i + c] = v.round() as u8;
        }
        out[i + 3] = src[i + 3];
    }
    out
}

/// Three-pass separable sliding-window box blur: O(W*H) independent of radius, smooth Gaussian feel.
fn box_blur_3pass(buf: &mut [u8], w: usize, h: usize, radius: usize) {
    let r = radius.min(w.min(h).saturating_sub(1).max(1));
    let mut tmp = vec![0u8; buf.len()];
    for _ in 0..3 {
        box_blur_h(buf, &mut tmp, w, h, r);
        box_blur_v(&tmp, buf, w, h, r);
    }
}

fn box_blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let div = (2 * r + 1) as u32;
    let max_x = w - 1;
    for y in 0..h {
        let row = y * w * 4;
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        // Seed left edge with clamped border pixel.
        let first = row;
        sr += src[first] as u32 * (r as u32 + 1);
        sg += src[first + 1] as u32 * (r as u32 + 1);
        sb += src[first + 2] as u32 * (r as u32 + 1);
        for dx in 1..=r {
            let idx = row + dx.min(max_x) * 4;
            sr += src[idx] as u32;
            sg += src[idx + 1] as u32;
            sb += src[idx + 2] as u32;
        }
        for x in 0..w {
            let out = row + x * 4;
            dst[out] = (sr / div) as u8;
            dst[out + 1] = (sg / div) as u8;
            dst[out + 2] = (sb / div) as u8;
            dst[out + 3] = src[out + 3];
            let add_x = (x + r + 1).min(max_x);
            let sub_x = x.saturating_sub(r);
            let a = row + add_x * 4;
            let s = row + sub_x * 4;
            sr = sr + src[a] as u32 - src[s] as u32;
            sg = sg + src[a + 1] as u32 - src[s + 1] as u32;
            sb = sb + src[a + 2] as u32 - src[s + 2] as u32;
        }
    }
}

fn box_blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let div = (2 * r + 1) as u32;
    let max_y = h - 1;
    let stride = w * 4;
    for x in 0..w {
        let col = x * 4;
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        sr += src[col] as u32 * (r as u32 + 1);
        sg += src[col + 1] as u32 * (r as u32 + 1);
        sb += src[col + 2] as u32 * (r as u32 + 1);
        for dy in 1..=r {
            let idx = dy.min(max_y) * stride + col;
            sr += src[idx] as u32;
            sg += src[idx + 1] as u32;
            sb += src[idx + 2] as u32;
        }
        for y in 0..h {
            let out = y * stride + col;
            dst[out] = (sr / div) as u8;
            dst[out + 1] = (sg / div) as u8;
            dst[out + 2] = (sb / div) as u8;
            dst[out + 3] = src[out + 3];
            let add_y = (y + r + 1).min(max_y);
            let sub_y = y.saturating_sub(r);
            let a = add_y * stride + col;
            let s = sub_y * stride + col;
            sr = sr + src[a] as u32 - src[s] as u32;
            sg = sg + src[a + 1] as u32 - src[s + 1] as u32;
            sb = sb + src[a + 2] as u32 - src[s + 2] as u32;
        }
    }
}

impl Desk {
    /// Applies a chosen GIF or image path to Liquid Glass GIF and activates the GIF background mode.
    pub fn set_gif_background(&mut self, ctx: &mut Context, path: String) {
        self.extra.set_theme_setting("gif-file", Some(serde_json::Value::String(path)));
        self.extra.set_theme_setting("background", Some(serde_json::Value::String("GIF / Image".into())));
        self.save();
        ctx.request_repaint();
    }

    /// The row in Themes > Appearance for picking or clearing the GIF / image background file.
    pub fn gif_background_settings(&mut self, ui: &mut Ui) {
        let query = self.v.settings_query.trim().to_string();
        if !query.is_empty()
            && !library::settings_hit_any(&query, &["Background file", "Choose GIF or image", "gif", "image", "background"])
        {
            return;
        }
        if !query.is_empty() {
            library::settings_mark();
        }
        let current = self.extra.theme_string("gif-file").map(str::to_owned);
        let has_file = current.as_deref().is_some_and(|p| !p.is_empty());
        let choose_label = tr("Choose GIF or image");
        let clear_label = tr("Clear");
        let choose_w = ui.ctx.measure(choose_label, 12.5, Weight::Semibold).x + 24.;
        let clear_w = if has_file { ui.ctx.measure(clear_label, 12.5, Weight::Semibold).x + 22. } else { 0. };
        let total_w = choose_w + if has_file { clear_w + 6. } else { 0. };
        let b = setting_row(ui, tr("Background file"), total_w.max(library::control_width(ui)));
        let x0 = b.width() - total_w;
        if chip(ui, "gif-choose", sub(b, x0.max(0.), 1., choose_w.min(b.width()), 32.), choose_label, 12.5, !has_file) {
            self.gif_bg.start_pick();
            ui.ctx.request_repaint();
        }
        if has_file {
            let cx = (x0 + choose_w + 6.).max(0.);
            if chip(ui, "gif-clear", sub(b, cx, 1., clear_w, 32.), clear_label, 12.5, false) {
                self.extra.set_theme_setting("gif-file", None);
                self.gif_bg.release_gpu(ui.ctx);
                self.save();
                ui.ctx.request_repaint();
            }
        }
        if query.is_empty() {
            let note = match current.as_deref().filter(|p| !p.is_empty()) {
                Some(p) => {
                    let name = Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or(p);
                    if self.gif_bg.failed {
                        format!("{name} — {}", tr("Couldn’t load this file"))
                    } else {
                        name.to_owned()
                    }
                }
                None => tr("Pick a GIF, PNG, JPEG or WebP from your computer, or drop one on the window.").to_owned(),
            };
            ui.styled_text(&note, TextStyle::new(14.).wrap(ui.available_width()), muted_color());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_preserve_dimensions_and_alpha() {
        let mut img = vec![0u8; 8 * 8 * 4];
        for y in 0..8 {
            for x in 0..8 {
                let i = (y * 8 + x) * 4;
                let v = if (x + y) % 2 == 0 { 220 } else { 40 };
                img[i..i + 4].copy_from_slice(&[v, v / 2, 255 - v, 255]);
            }
        }
        let blurred = apply_effects(&img, 8, 8, 60, 0);
        assert_eq!(blurred.len(), img.len());
        assert!(blurred.chunks_exact(4).all(|p| p[3] == 255));
        // Blur softens contrast between adjacent checkerboard pixels.
        let diff_orig = (img[0] as i32 - img[4] as i32).abs();
        let diff_blur = (blurred[0] as i32 - blurred[4] as i32).abs();
        assert!(diff_blur < diff_orig, "blur should reduce high-frequency contrast");

        let sharp = apply_effects(&img, 8, 8, 0, 80);
        assert_eq!(sharp.len(), img.len());
        assert!(sharp.chunks_exact(4).all(|p| p[3] == 255));
    }

    #[test]
    fn decodes_animated_two_frame_gif() {
        // Minimal valid 2-frame 1x1 GIF89a (red frame then blue frame, 50ms each).
        let gif: &[u8] = &[
            b'G', b'I', b'F', b'8', b'9', b'a', // header
            1, 0, 1, 0, // 1x1
            0x80, 0, 0, // GCT 2 colors
            255, 0, 0, // color 0: red
            0, 0, 255, // color 1: blue
            // Graphic Control Ext (delay 5 = 50ms)
            0x21, 0xF9, 4, 0, 5, 0, 0, 0,
            // Image descriptor 1 (color 0)
            0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0,
            2, 2, 0x44, 0x01, 0,
            // Graphic Control Ext (delay 10 = 100ms)
            0x21, 0xF9, 4, 0, 10, 0, 0, 0,
            // Image descriptor 2 (color 1)
            0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0,
            2, 2, 0x4C, 0x01, 0,
            0x3B, // trailer
        ];
        let frames = decode_media_bytes(gif, Some("gif")).expect("valid 2-frame gif");
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].w, frames[0].h, frames[0].delay_ms), (1, 1, 50));
        assert_eq!((frames[1].w, frames[1].h, frames[1].delay_ms), (1, 1, 100));
        assert_eq!(&frames[0].rgba[..3], &[255, 0, 0]);
        assert_eq!(&frames[1].rgba[..3], &[0, 0, 255]);
    }

    #[test]
    fn supported_extensions_match_gallery_media() {
        for ok in ["a.gif", "b.GIF", "c.png", "d.jpg", "e.jpeg", "f.webp"] {
            assert!(is_supported_media(Path::new(ok)), "{ok}");
        }
        for bad in ["a.mp3", "b.css", "c.exe", "noext"] {
            assert!(!is_supported_media(Path::new(bad)), "{bad}");
        }
    }
}
