use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use ardia_ui::host::PinnedBackdrop;
use ardia_ui::primitives::favicon::Favicon;
use ardia_ui::primitives::site_icons::SiteIcon;
use gpui::{Image, ImageFormat, RenderImage};
use image::{Rgba, RgbaImage};

use crate::coordinator::AppCoordinator;

pub const BLUR_SIGMA: f32 = 5.0;
pub const BLUR_REACH: u32 = 15;
pub const SPREAD: f32 = 2.5;
pub const TINT_OPACITY: f32 = 0.22;
pub const DARK_BACKING_WHITE: f32 = 0.2;
pub const DARK_RING_OPACITY: f32 = 0.75;
pub const DARK_SATURATION: f32 = 2.0;
pub const DARK_BRIGHTNESS: f32 = -0.1;
pub const MAX_BACKDROPS: usize = 64;
pub const MAX_BLURRED_ICONS: usize = 8;
pub const MAX_BACKDROP_PIXELS: f32 = 1024.0;
pub const MAX_SOURCE_SIDE: u32 = 256;
pub const BLUR_SOURCE_SIDE: usize = ardia_theme::icon_theme::MAX_THEME_SIDE;

#[derive(Clone, Debug)]
pub enum BackdropSource {
    Encoded(Arc<Image>),
    Site(SiteIcon, bool),
}

impl BackdropSource {
    pub fn of(icon: &Favicon, dark: bool) -> Option<Self> {
        match icon {
            Favicon::Image(image) | Favicon::Template { image, .. } => {
                Some(BackdropSource::Encoded(Arc::clone(image)))
            }
            Favicon::Site(site) => Some(BackdropSource::Site(*site, dark)),
            _ => None,
        }
    }

    fn identity(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            BackdropSource::Encoded(image) => (0u8, image.id).hash(&mut hasher),
            BackdropSource::Site(site, dark) => (1u8, site, dark).hash(&mut hasher),
        }
        hasher.finish()
    }

    pub fn raster(&self) -> Option<RgbaImage> {
        let _span = ardia_profile::span(ardia_profile::Span::ImageDecode);
        let decoded = match self {
            BackdropSource::Encoded(image) => match image.format {
                ImageFormat::Svg => crate::favicons::svg_raster(&image.bytes, 64)?,
                _ => ardia_ui::primitives::web_image::thumbnail(&image.bytes, MAX_SOURCE_SIDE)?,
            },
            BackdropSource::Site(site, dark) => {
                ardia_ui::primitives::web_image::thumbnail(site.bytes(*dark), MAX_SOURCE_SIDE)?
            }
        };
        let (width, height) = decoded.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        if width.max(height) <= MAX_SOURCE_SIDE {
            return Some(decoded);
        }
        let scale = MAX_SOURCE_SIDE as f32 / width.max(height) as f32;
        let fit = |extent: u32| ((extent as f32 * scale).round() as u32).max(1);
        Some(image::imageops::resize(
            &decoded,
            fit(width),
            fit(height),
            image::imageops::FilterType::Triangle,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BackdropKey {
    source: u64,
    look: [u32; 5],
    dark: bool,
    glass: bool,
}

impl BackdropKey {
    pub fn new(source: &BackdropSource, look: &PinnedBackdrop) -> Self {
        BackdropKey {
            source: source.identity(),
            look: [
                look.width.to_bits(),
                look.height.to_bits(),
                look.radius.to_bits(),
                look.stroke.to_bits(),
                look.scale.to_bits(),
            ],
            dark: look.dark,
            glass: look.glass,
        }
    }

    pub fn source(&self) -> u64 {
        self.source
    }
}

#[derive(Default)]
pub struct BackdropCache {
    ready: HashMap<BackdropKey, (Arc<RenderImage>, u64)>,
    blurred: HashMap<u64, (Arc<BlurredIcon>, u64)>,
    uses: u64,
    blurring: HashSet<u64>,
    failed: HashSet<u64>,
    drawn: HashSet<u64>,
    retired: Vec<Arc<RenderImage>>,
}

impl BackdropCache {
    pub fn ready(&mut self, key: &BackdropKey) -> Option<Arc<RenderImage>> {
        self.uses += 1;
        let uses = self.uses;
        let found = self.ready.get_mut(key).map(|(image, used)| {
            *used = uses;
            Arc::clone(image)
        })?;
        self.blurred(key.source);
        Some(found)
    }

    pub fn is_blurring(&self) -> bool {
        !self.blurring.is_empty()
    }

    pub fn blurred(&mut self, source: u64) -> Option<Arc<BlurredIcon>> {
        self.uses += 1;
        let uses = self.uses;
        self.blurred.get_mut(&source).map(|(blurred, used)| {
            *used = uses;
            Arc::clone(blurred)
        })
    }

    pub fn begin(&mut self, source: u64) -> bool {
        !self.blurred.contains_key(&source)
            && !self.failed.contains(&source)
            && self.blurring.insert(source)
    }

    pub fn drew_before(&self, source: u64) -> bool {
        self.drawn.contains(&source)
    }

    pub fn abandon(&mut self, source: u64) {
        self.blurring.remove(&source);
    }

    pub fn finish(&mut self, source: u64, blurred: Option<BlurredIcon>) {
        self.blurring.remove(&source);
        match blurred {
            Some(blurred) => {
                if self.blurred.len() >= MAX_BLURRED_ICONS {
                    let oldest = self
                        .blurred
                        .iter()
                        .min_by_key(|(_, (_, used))| *used)
                        .map(|(source, _)| *source);
                    if let Some(oldest) = oldest {
                        self.blurred.remove(&oldest);
                    }
                }
                self.uses += 1;
                self.blurred.insert(source, (Arc::new(blurred), self.uses));
            }
            None => {
                if self.failed.len() >= MAX_BACKDROPS {
                    self.failed.clear();
                }
                self.failed.insert(source);
            }
        }
    }

    pub fn keep(&mut self, key: BackdropKey, image: Arc<RenderImage>) {
        if self.drawn.len() >= MAX_BACKDROPS * 4 {
            self.drawn.clear();
        }
        self.drawn.insert(key.source);
        if !self.ready.contains_key(&key) && self.ready.len() >= MAX_BACKDROPS {
            let mut by_use: Vec<(BackdropKey, u64)> = self
                .ready
                .iter()
                .map(|(key, (_, used))| (*key, *used))
                .collect();
            by_use.sort_unstable_by_key(|(_, used)| *used);
            for (stale, _) in by_use.into_iter().take(MAX_BACKDROPS / 2) {
                if let Some((image, _)) = self.ready.remove(&stale) {
                    self.retired.push(image);
                }
            }
        }
        self.uses += 1;
        if let Some((replaced, _)) = self.ready.insert(key, (image, self.uses)) {
            self.retired.push(replaced);
        }
    }

    pub fn has_retired(&self) -> bool {
        !self.retired.is_empty()
    }

    pub fn take_retired(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.retired)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pixel {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl Pixel {
    fn scaled(self, by: f32) -> Pixel {
        Pixel {
            r: self.r * by,
            g: self.g * by,
            b: self.b * by,
            a: self.a * by,
        }
    }

    fn over(self, under: Pixel) -> Pixel {
        let keep = 1.0 - self.a;
        Pixel {
            r: self.r + under.r * keep,
            g: self.g + under.g * keep,
            b: self.b + under.b * keep,
            a: self.a + under.a * keep,
        }
    }

    fn mix(self, other: Pixel, t: f32) -> Pixel {
        self.scaled(1.0 - t).plus(other.scaled(t))
    }

    fn plus(self, other: Pixel) -> Pixel {
        Pixel {
            r: self.r + other.r,
            g: self.g + other.g,
            b: self.b + other.b,
            a: self.a + other.a,
        }
    }

    fn gray(level: f32, alpha: f32) -> Pixel {
        Pixel {
            r: level * alpha,
            g: level * alpha,
            b: level * alpha,
            a: alpha,
        }
    }
}

struct Plane {
    width: usize,
    height: usize,
    pixels: Vec<Pixel>,
}

impl Plane {
    fn from_image(image: &RgbaImage) -> Plane {
        let pixels = image
            .pixels()
            .map(|p| {
                let a = f32::from(p[3]) / 255.0;
                Pixel {
                    r: f32::from(p[0]) / 255.0 * a,
                    g: f32::from(p[1]) / 255.0 * a,
                    b: f32::from(p[2]) / 255.0 * a,
                    a,
                }
            })
            .collect();
        Plane {
            width: image.width() as usize,
            height: image.height() as usize,
            pixels,
        }
    }

    fn fit_within(self, side: usize) -> Plane {
        let long = self.width.max(self.height);
        if long <= side || self.width == 0 || self.height == 0 {
            return self;
        }
        let fit = |extent: usize| ((extent * side) as f64 / long as f64).round().max(1.0) as usize;
        let (width, height) = (fit(self.width), fit(self.height));
        let columns = area_weights(self.width, width);
        let rows = area_weights(self.height, height);
        let mut pixels = Vec::with_capacity(width * height);
        for row in &rows {
            for column in &columns {
                let mut sum = Pixel::default();
                for &(y, row_weight) in row {
                    for &(x, column_weight) in column {
                        sum = sum.plus(
                            self.pixels[y * self.width + x].scaled(row_weight * column_weight),
                        );
                    }
                }
                pixels.push(sum);
            }
        }
        Plane {
            width,
            height,
            pixels,
        }
    }

    fn at(&self, x: i64, y: i64) -> Pixel {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return Pixel::default();
        }
        self.pixels[y as usize * self.width + x as usize]
    }

    fn sample(&self, x: f32, y: f32) -> Pixel {
        let x = x - 0.5;
        let y = y - 0.5;
        let x0 = x.floor();
        let y0 = y.floor();
        let (tx, ty) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let top = self.at(x0, y0).mix(self.at(x0 + 1, y0), tx);
        let bottom = self.at(x0, y0 + 1).mix(self.at(x0 + 1, y0 + 1), tx);
        top.mix(bottom, ty)
    }
}

fn area_weights(source: usize, target: usize) -> Vec<Vec<(usize, f32)>> {
    let step = source as f64 / target as f64;
    (0..target)
        .map(|index| {
            let start = index as f64 * step;
            let end = ((index + 1) as f64 * step).min(source as f64);
            (start.floor() as usize..(end.ceil() as usize).min(source))
                .filter_map(|pixel| {
                    let overlap = end.min(pixel as f64 + 1.0) - start.max(pixel as f64);
                    (overlap > 0.0).then_some((pixel, (overlap / step) as f32))
                })
                .collect()
        })
        .collect()
}

pub fn gaussian_weights() -> Vec<f32> {
    let reach = BLUR_REACH as i32;
    let raw: Vec<f32> = (-reach..=reach)
        .map(|d| (-(d * d) as f32 / (2.0 * BLUR_SIGMA * BLUR_SIGMA)).exp())
        .collect();
    let total: f32 = raw.iter().sum();
    raw.into_iter().map(|w| w / total).collect()
}

fn blur(source: &Plane) -> Plane {
    let reach = BLUR_REACH as i64;
    let weights = gaussian_weights();
    let width = source.width + 2 * BLUR_REACH as usize;
    let height = source.height + 2 * BLUR_REACH as usize;
    let mut rows = Vec::with_capacity(width * source.height);
    for y in 0..source.height as i64 {
        for x in 0..width as i64 {
            let mut sum = Pixel::default();
            for (i, weight) in weights.iter().enumerate() {
                let sx = x - reach + i as i64 - reach;
                sum = sum.plus(source.at(sx, y).scaled(*weight));
            }
            rows.push(sum);
        }
    }
    let rows = Plane {
        width,
        height: source.height,
        pixels: rows,
    };
    let mut out = Vec::with_capacity(width * height);
    for y in 0..height as i64 {
        for x in 0..width as i64 {
            let mut sum = Pixel::default();
            for (i, weight) in weights.iter().enumerate() {
                let sy = y - reach + i as i64 - reach;
                sum = sum.plus(rows.at(x, sy).scaled(*weight));
            }
            out.push(sum);
        }
    }
    Plane {
        width,
        height,
        pixels: out,
    }
}

pub fn color_controls(pixel: [f32; 4], saturation: f32, brightness: f32) -> [f32; 4] {
    let [r, g, b, a] = pixel;
    if a <= 0.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let (r, g, b) = (r / a, g / a, b / a);
    let luma = 0.2125 * r + 0.7154 * g + 0.0721 * b;
    let shift = |c: f32| (luma + saturation * (c - luma) + brightness).clamp(0.0, 1.0) * a;
    [shift(r), shift(g), shift(b), a]
}

fn dark_ring(plain: &Plane) -> Plane {
    let pixels = plain
        .pixels
        .iter()
        .map(|p| {
            let [r, g, b, a] =
                color_controls([p.r, p.g, p.b, p.a], DARK_SATURATION, DARK_BRIGHTNESS);
            Pixel { r, g, b, a }
        })
        .collect();
    Plane {
        width: plain.width,
        height: plain.height,
        pixels,
    }
}

fn rounded_coverage(x: f32, y: f32, width: f32, height: f32, radius: f32) -> f32 {
    if width <= 0.0 || height <= 0.0 {
        return 0.0;
    }
    let radius = radius.clamp(0.0, width.min(height) / 2.0);
    let qx = (x - width / 2.0).abs() - (width / 2.0 - radius);
    let qy = (y - height / 2.0).abs() - (height / 2.0 - radius);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let distance = outside + qx.max(qy).min(0.0) - radius;
    (0.5 - distance).clamp(0.0, 1.0)
}

pub struct BlurredIcon {
    plain: Plane,
    dark_ring: Plane,
}

impl BlurredIcon {
    pub fn of(source: &RgbaImage) -> BlurredIcon {
        let plain = blur(&Plane::from_image(source).fit_within(BLUR_SOURCE_SIDE));
        let dark_ring = dark_ring(&plain);
        BlurredIcon { plain, dark_ring }
    }
}

pub fn compose_backdrop(icon: &BlurredIcon, look: &PinnedBackdrop) -> Option<RgbaImage> {
    let scale = look.scale.max(1.0);
    let width = (look.width * scale).round();
    let height = (look.height * scale).round();
    if !(width >= 1.0
        && height >= 1.0
        && width <= MAX_BACKDROP_PIXELS
        && height <= MAX_BACKDROP_PIXELS)
    {
        return None;
    }
    let plain = &icon.plain;
    let classic_dark = look.dark && !look.glass;
    let ring_image = if classic_dark {
        &icon.dark_ring
    } else {
        &icon.plain
    };
    let big_w = width * SPREAD;
    let big_h = height * SPREAD;
    let fit = (big_w / plain.width as f32).max(big_h / plain.height as f32);
    let left = (big_w - plain.width as f32 * fit) / 2.0;
    let top = (big_h - plain.height as f32 * fit) / 2.0;
    let inset_x = width * (SPREAD - 1.0) / 2.0;
    let inset_y = height * (SPREAD - 1.0) / 2.0;
    let radius = (look.radius * scale).min(width.min(height) / 2.0);
    let stroke = (look.stroke * scale).round().max(0.0);
    let backing = match (look.glass, look.dark) {
        (true, _) => Pixel::default(),
        (false, true) => Pixel::gray(1.0, DARK_BACKING_WHITE),
        (false, false) => Pixel::gray(1.0, 1.0),
    };
    let ring_backing = match (look.glass, look.dark) {
        (true, _) => Pixel::default(),
        (false, true) => Pixel::gray(0.0, 1.0),
        (false, false) => Pixel::gray(1.0, 1.0),
    };
    let ring_opacity = if classic_dark { DARK_RING_OPACITY } else { 1.0 };
    let tint_opacity = if look.glass { 0.0 } else { TINT_OPACITY };
    let mut out = RgbaImage::new(width as u32, height as u32);
    for (x, y, pixel) in out.enumerate_pixels_mut() {
        let cx = x as f32 + 0.5;
        let cy = y as f32 + 0.5;
        let outer = rounded_coverage(cx, cy, width, height, radius);
        if outer <= 0.0 {
            continue;
        }
        let u = (cx + inset_x - left) / fit;
        let v = (cy + inset_y - top) / fit;
        let fill = plain.sample(u, v).scaled(tint_opacity).over(backing);
        let ring = ring_image
            .sample(u, v)
            .scaled(ring_opacity)
            .over(ring_backing);
        let inner = rounded_coverage(
            cx - stroke,
            cy - stroke,
            width - 2.0 * stroke,
            height - 2.0 * stroke,
            (radius - stroke).max(0.0),
        );
        let band = (outer - inner).clamp(0.0, 1.0);
        let shown = ring
            .scaled(band)
            .plus(fill.scaled(1.0 - band))
            .scaled(outer);
        *pixel = to_rgba(shown);
    }
    Some(out)
}

fn to_rgba(pixel: Pixel) -> Rgba<u8> {
    let a = pixel.a.clamp(0.0, 1.0);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    if a <= 0.0 {
        return Rgba([0, 0, 0, 0]);
    }
    Rgba([
        byte(pixel.r / a),
        byte(pixel.g / a),
        byte(pixel.b / a),
        byte(a),
    ])
}

pub fn backdrop_image(raster: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new([image::Frame::new(
        ardia_ui::content::drag_card::bgra_from_rgba(raster),
    )]))
}

impl AppCoordinator {
    pub fn pinned_backdrop(
        &self,
        icon: &Favicon,
        look: PinnedBackdrop,
    ) -> Option<Arc<RenderImage>> {
        let source = BackdropSource::of(icon, look.dark)?;
        let key = BackdropKey::new(&source, &look);
        let blurred = {
            let mut bridge = self.bridge.lock();
            if let Some(found) = bridge.backdrops.ready(&key) {
                return Some(found);
            }
            match bridge.backdrops.blurred(key.source()) {
                Some(blurred) => blurred,
                None => {
                    let start = bridge.backdrops.begin(key.source());
                    let drew_before = bridge.backdrops.drew_before(key.source());
                    drop(bridge);
                    if start {
                        self.blur_backdrop_source(source, key.source());
                        if drew_before {
                            ardia_telemetry::counts::count("selected_tile_flat_ring_fallbacks");
                        }
                    }
                    return None;
                }
            }
        };
        let image = backdrop_image(compose_backdrop(&blurred, &look)?);
        self.bridge.lock().backdrops.keep(key, Arc::clone(&image));
        Some(image)
    }

    pub fn has_retired_backdrops(&self) -> bool {
        self.bridge.lock().backdrops.has_retired()
    }

    pub fn take_retired_backdrops(&self) -> Vec<Arc<RenderImage>> {
        self.bridge.lock().backdrops.take_retired()
    }

    fn blur_backdrop_source(&self, source: BackdropSource, id: u64) {
        let me = self.weak();
        let carried = crate::counted::carried();
        let spawned = std::thread::Builder::new()
            .name("ardia-pinned-backdrop".into())
            .spawn(move || {
                let _counting = carried.enter();
                let blurred = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    source.raster().map(|raster| BlurredIcon::of(&raster))
                }))
                .ok()
                .flatten();
                if let Some(coordinator) = me.upgrade() {
                    coordinator.post(move |coordinator| coordinator.backdrop_blurred(id, blurred));
                }
            });
        if let Err(problem) = spawned {
            log::debug!("the pinned backdrop wasn't drawn: {problem}");
            self.bridge.lock().backdrops.abandon(id);
        }
    }

    fn backdrop_blurred(&self, source: u64, blurred: Option<BlurredIcon>) {
        let drawn = blurred.is_some();
        self.bridge.lock().backdrops.finish(source, blurred);
        if !drawn {
            return;
        }
        for window in self.store.snapshot().window_order.iter() {
            self.touch(window.clone());
        }
        self.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn render_backdrop(source: &RgbaImage, look: &PinnedBackdrop) -> Option<RgbaImage> {
        compose_backdrop(&BlurredIcon::of(source), look)
    }

    fn flat(side: u32, rgba: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(side, side, Rgba(rgba))
    }

    fn look(dark: bool) -> PinnedBackdrop {
        PinnedBackdrop {
            width: 66.0,
            height: 40.0,
            radius: 10.0,
            stroke: 3.0,
            dark,
            glass: false,
            scale: 2.0,
        }
    }

    #[test]
    fn the_raster_covers_the_tile_at_its_pixel_scale() {
        let out = render_backdrop(&flat(32, [220, 30, 30, 255]), &look(true)).unwrap();
        assert_eq!(out.dimensions(), (132, 80));
        assert_eq!(out.get_pixel(0, 0)[3], 0, "the corner is rounded away");
        assert!(
            render_backdrop(
                &flat(8, [1, 1, 1, 255]),
                &PinnedBackdrop {
                    width: 0.0,
                    ..look(true)
                }
            )
            .is_none()
        );
    }

    #[test]
    fn the_blur_is_a_gaussian_with_sigma_five_and_clear_edges() {
        let weights = gaussian_weights();
        assert_eq!(weights.len(), 2 * BLUR_REACH as usize + 1);
        let centre = weights[BLUR_REACH as usize];
        let five_away = weights[BLUR_REACH as usize + 5];
        assert!((five_away / centre - (-0.5f32).exp()).abs() < 1e-4);
        let mut dot = RgbaImage::new(1, 1);
        dot.put_pixel(0, 0, Rgba([255, 255, 255, 255]));
        let blurred = blur(&Plane::from_image(&dot));
        assert_eq!(blurred.width, 31);
        let peak = blurred.at(15, 15).a;
        assert!((blurred.at(20, 15).a / peak - (-0.5f32).exp()).abs() < 1e-3);
        let total: f32 = blurred.pixels.iter().map(|p| p.a).sum();
        assert!((total - 1.0).abs() < 1e-3);
        let square = blur(&Plane::from_image(&flat(32, [0, 0, 0, 255])));
        assert!(square.at(0, 0).a < 0.01, "outside the icon is clear");
        assert!(square.at(31, 31).a > 0.99);
    }

    #[test]
    fn flat_icons_composite_to_the_old_apps_colours() {
        let red = flat(200, [255, 0, 0, 255]);
        let dark = render_backdrop(&red, &look(true)).unwrap();
        let fill = dark.get_pixel(66, 40).0;
        let tint = TINT_OPACITY;
        let alpha = tint + DARK_BACKING_WHITE * (1.0 - tint);
        let red_premul = tint + DARK_BACKING_WHITE * (1.0 - tint);
        let green_premul = DARK_BACKING_WHITE * (1.0 - tint);
        assert!((f32::from(fill[3]) / 255.0 - alpha).abs() < 0.01);
        assert!((f32::from(fill[0]) / 255.0 - red_premul / alpha).abs() < 0.01);
        assert!((f32::from(fill[1]) / 255.0 - green_premul / alpha).abs() < 0.01);
        let ring = dark.get_pixel(66, 2).0;
        let [r, g, _, _] = color_controls([1.0, 0.0, 0.0, 1.0], DARK_SATURATION, DARK_BRIGHTNESS);
        assert_eq!(ring[3], 255);
        assert!((f32::from(ring[0]) / 255.0 - r * DARK_RING_OPACITY).abs() < 0.04);
        assert!((f32::from(ring[1]) / 255.0 - g * DARK_RING_OPACITY).abs() < 0.04);

        let light = render_backdrop(&red, &look(false)).unwrap();
        let fill = light.get_pixel(66, 40).0;
        assert_eq!(fill[3], 255);
        assert_eq!(fill[0], 255);
        let expected = ((1.0 - TINT_OPACITY) * 255.0).round() as u8;
        assert!(fill[1].abs_diff(expected) <= 1);
        let ring = light.get_pixel(66, 2).0;
        assert_eq!(
            [ring[0], ring[3]],
            [255, 255],
            "the light ring is the plain blur at full strength"
        );
        assert!(ring[1] <= 16 && ring[2] <= 16, "{ring:?}");
    }

    fn circular_badge_icon(side: u32, unread_dot: bool) -> RgbaImage {
        let brand = [88.0, 101.0, 242.0];
        let dot = [237.0, 66.0, 69.0];
        let white = [255.0, 255.0, 255.0];
        let colour_at = |u: f32, v: f32| {
            let eye = (u - 0.38).hypot(v - 0.52) <= 0.07 || (u - 0.62).hypot(v - 0.52) <= 0.07;
            let glyph = (0.22..=0.78).contains(&u) && (0.3..=0.72).contains(&v) && !eye;
            if unread_dot && (u - 0.8).hypot(v - 0.8) <= 0.2 {
                Some(dot)
            } else if (u - 0.5).hypot(v - 0.5) <= 0.5 {
                Some(if glyph { white } else { brand })
            } else {
                None
            }
        };
        let steps = 4;
        RgbaImage::from_fn(side, side, |x, y| {
            let mut sum = [0.0f32; 4];
            for sy in 0..steps {
                for sx in 0..steps {
                    let u = (x as f32 + (sx as f32 + 0.5) / steps as f32) / side as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / steps as f32) / side as f32;
                    if let Some(rgb) = colour_at(u, v) {
                        sum = [
                            sum[0] + rgb[0],
                            sum[1] + rgb[1],
                            sum[2] + rgb[2],
                            sum[3] + 1.0,
                        ];
                    }
                }
            }
            if sum[3] == 0.0 {
                return Rgba([0, 0, 0, 0]);
            }
            let count = (steps * steps) as f32;
            Rgba([
                (sum[0] / sum[3]).round() as u8,
                (sum[1] / sum[3]).round() as u8,
                (sum[2] / sum[3]).round() as u8,
                (sum[3] / count * 255.0).round() as u8,
            ])
        })
    }

    fn ring_sides(backdrop: &RgbaImage) -> [(&'static str, [u8; 4]); 4] {
        let (width, height) = backdrop.dimensions();
        [
            ("top", backdrop.get_pixel(width / 2, 2).0),
            ("bottom", backdrop.get_pixel(width / 2, height - 3).0),
            ("left", backdrop.get_pixel(2, height / 2).0),
            ("right", backdrop.get_pixel(width - 3, height / 2).0),
        ]
    }

    fn is_brand_blue(pixel: [u8; 4]) -> bool {
        pixel[2] > pixel[0].saturating_add(50) && pixel[0] <= 200
    }

    #[test]
    fn an_icon_blurs_alike_at_any_decoded_resolution() {
        for unread_dot in [false, true] {
            let sharp = circular_badge_icon(128, unread_dot);
            let small = circular_badge_icon(BLUR_SOURCE_SIDE as u32, unread_dot);
            for dark in [false, true] {
                let from_sharp = render_backdrop(&sharp, &look(dark)).unwrap();
                let from_small = render_backdrop(&small, &look(dark)).unwrap();
                let widest = from_sharp
                    .pixels()
                    .zip(from_small.pixels())
                    .flat_map(|(a, b)| (0..4).map(move |i| a[i].abs_diff(b[i])))
                    .max()
                    .unwrap();
                assert!(
                    widest <= 6,
                    "unread_dot {unread_dot}, dark {dark}: the 128 px icon drew up to {widest} away from its 32 px self"
                );
            }
        }
    }

    #[test]
    fn a_round_icon_with_a_white_glyph_rings_its_tile_in_its_brand_colour() {
        let icon = circular_badge_icon(128, false);
        for dark in [false, true] {
            let backdrop = render_backdrop(&icon, &look(dark)).unwrap();
            for (side, pixel) in ring_sides(&backdrop) {
                assert!(
                    is_brand_blue(pixel),
                    "dark {dark}: the {side} of the ring is {pixel:?}, not the icon's blue"
                );
            }
        }
    }

    #[test]
    fn an_unread_dot_tints_its_own_corner_and_leaves_the_rest_of_the_ring_blue() {
        let icon = circular_badge_icon(128, true);
        for dark in [false, true] {
            let backdrop = render_backdrop(&icon, &look(dark)).unwrap();
            let (width, height) = backdrop.dimensions();
            for (side, pixel) in ring_sides(&backdrop)
                .into_iter()
                .filter(|(side, _)| matches!(*side, "top" | "left"))
                .chain([
                    ("top left", backdrop.get_pixel(20, 2).0),
                    ("upper right", backdrop.get_pixel(width - 3, height / 4).0),
                    ("lower left", backdrop.get_pixel(width / 4, height - 3).0),
                ])
            {
                assert!(
                    is_brand_blue(pixel),
                    "dark {dark}: the {side} of the ring is {pixel:?}, not the icon's blue"
                );
            }
            let corner = backdrop.get_pixel(width - 20, height - 3).0;
            assert!(
                corner[0] > corner[2],
                "dark {dark}: the bottom right corner {corner:?} carries the dot's red"
            );
        }
    }

    #[test]
    fn a_downscale_by_an_uneven_ratio_weighs_each_source_pixel_by_its_overlap() {
        for (width, height) in [(33u32, 33u32), (33, 49), (64, 37)] {
            let red_from = width / 2;
            let green_from = height * 2 / 3;
            let source = RgbaImage::from_fn(width, height, |x, y| {
                Rgba([
                    if x >= red_from { 255 } else { 0 },
                    if y >= green_from { 255 } else { 0 },
                    0,
                    255,
                ])
            });
            let plane = Plane::from_image(&source).fit_within(BLUR_SOURCE_SIDE);
            assert_eq!(plane.width.max(plane.height), BLUR_SOURCE_SIDE);
            let covered = |index: usize, count: usize, extent: u32, from: u32| {
                let step = f64::from(extent) / count as f64;
                let start = index as f64 * step;
                let end = (start + step).min(f64::from(extent));
                ((end - start.max(f64::from(from))).max(0.0) / step) as f32
            };
            for ty in 0..plane.height {
                for tx in 0..plane.width {
                    let pixel = plane.pixels[ty * plane.width + tx];
                    let red = covered(tx, plane.width, width, red_from);
                    let green = covered(ty, plane.height, height, green_from);
                    assert!(
                        (pixel.r - red).abs() < 1e-4
                            && (pixel.g - green).abs() < 1e-4
                            && (pixel.a - 1.0).abs() < 1e-4,
                        "{width}x{height} at ({tx}, {ty}) is {pixel:?}, not red {red} green {green}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_icon_with_no_pixels_blurs_to_nothing_without_panicking() {
        for (width, height) in [(0, 64), (64, 0), (0, 0)] {
            let blurred = BlurredIcon::of(&RgbaImage::new(width, height));
            for dark in [false, true] {
                assert!(compose_backdrop(&blurred, &look(dark)).is_some());
            }
        }
    }

    fn golden_fixtures() -> Vec<(RgbaImage, PinnedBackdrop)> {
        let mut ramp = RgbaImage::new(48, 48);
        for (x, y, pixel) in ramp.enumerate_pixels_mut() {
            *pixel = Rgba([(x * 5) as u8, (y * 5) as u8, 200, 255]);
        }
        let mut checks = RgbaImage::new(40, 32);
        for (x, y, pixel) in checks.enumerate_pixels_mut() {
            *pixel = if (x / 8 + y / 8) % 2 == 0 {
                Rgba([255, 20, 0, 255])
            } else {
                Rgba([0, 60, 255, (128 + x * 3) as u8])
            };
        }
        let mut cases = Vec::new();
        for icon in [ramp, checks] {
            for (dark, glass, stroke) in [
                (true, false, 3.0),
                (false, false, 3.0),
                (true, true, 2.0),
                (false, true, 2.0),
            ] {
                cases.push((
                    icon.clone(),
                    PinnedBackdrop {
                        width: 61.5,
                        height: 40.0,
                        radius: 10.0,
                        stroke,
                        dark,
                        glass,
                        scale: 2.0,
                    },
                ));
            }
        }
        cases
    }

    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn composing_from_the_kept_blur_draws_what_the_old_renderer_drew() {
        let drawn: Vec<u64> = golden_fixtures()
            .iter()
            .map(|(icon, look)| fnv(render_backdrop(icon, look).unwrap().as_raw()))
            .collect();
        assert_eq!(
            drawn,
            [
                12122365414852330568,
                15232240226252634541,
                8033118962044838493,
                8033118962044838493,
                14979472771654170005,
                7935764699050840037,
                14868164920234426966,
                14868164920234426966,
            ]
        );
    }

    #[test]
    fn color_controls_follow_core_image() {
        let grey = color_controls([0.5, 0.5, 0.5, 1.0], 2.0, -0.1);
        assert!((grey[0] - 0.4).abs() < 1e-5 && (grey[2] - 0.4).abs() < 1e-5);
        assert_eq!(color_controls([0.0, 0.0, 0.0, 0.0], 2.0, -0.1), [0.0; 4]);
    }

    #[test]
    fn backdrops_are_cached_per_icon_and_look() {
        let mut cache = BackdropCache::default();
        let source = BackdropSource::Site(SiteIcon::Github, true);
        let key = BackdropKey::new(&source, &look(true));
        assert!(cache.begin(key.source()));
        assert!(!cache.begin(key.source()), "one blur per icon at a time");
        cache.finish(
            key.source(),
            Some(BlurredIcon::of(&source.raster().unwrap())),
        );
        assert!(
            !cache.begin(key.source()),
            "the blur is kept for every size"
        );
        let blurred = cache.blurred(key.source()).unwrap();
        let image = backdrop_image(compose_backdrop(&blurred, &look(true)).unwrap());
        cache.keep(key, Arc::clone(&image));
        assert!(Arc::ptr_eq(&cache.ready(&key).unwrap(), &image));
        let light = BackdropKey::new(&BackdropSource::Site(SiteIcon::Github, false), &look(false));
        assert_ne!(key, light);
        let wider = BackdropKey::new(
            &source,
            &PinnedBackdrop {
                width: 70.0,
                ..look(true)
            },
        );
        assert_ne!(key, wider);
        assert_eq!(key.source(), wider.source());
        assert!(cache.ready(&wider).is_none());
        assert!(cache.take_retired().is_empty());
    }

    #[test]
    fn the_blur_used_longest_ago_is_the_one_let_go() {
        let mut cache = BackdropCache::default();
        let blur = || Some(BlurredIcon::of(&flat(4, [200, 40, 40, 255])));
        for source in 0..MAX_BLURRED_ICONS as u64 - 1 {
            assert!(cache.begin(source));
            cache.finish(source, blur());
        }
        let shown = BackdropKey::new(&BackdropSource::Site(SiteIcon::Github, true), &look(true));
        let raster = backdrop_image(
            compose_backdrop(&BlurredIcon::of(&flat(4, [1, 2, 3, 255])), &look(true)).unwrap(),
        );
        cache.keep(shown, raster);
        assert!(cache.begin(shown.source()));
        cache.finish(shown.source(), blur());
        assert!(
            cache.blurred(1).is_some(),
            "a blur being composed from is fresh"
        );
        assert!(
            cache.ready(&shown).is_some(),
            "drawing a kept raster keeps its blur fresh"
        );
        assert!(cache.begin(99));
        cache.finish(99, blur());
        assert!(
            cache.blurred(shown.source()).is_some(),
            "the blur of a tile on screen stays"
        );
        assert!(cache.blurred(1).is_some(), "a blur in use stays");
        assert!(cache.blurred(0).is_none(), "the stalest blur went");
        assert!(cache.begin(0), "and it can be made again");
    }

    #[test]
    fn rasters_past_the_cap_are_retired_for_the_window_to_drop() {
        let mut cache = BackdropCache::default();
        let source = BackdropSource::Site(SiteIcon::Github, true);
        let blurred = BlurredIcon::of(&source.raster().unwrap());
        let sized = |width: f32| PinnedBackdrop {
            width,
            ..look(true)
        };
        for step in 0..MAX_BACKDROPS {
            let look = sized(50.0 + step as f32 * 0.5);
            let image = backdrop_image(compose_backdrop(&blurred, &look).unwrap());
            cache.keep(BackdropKey::new(&source, &look), image);
        }
        assert!(cache.take_retired().is_empty());
        let shown = BackdropKey::new(&source, &sized(50.0));
        assert!(cache.ready(&shown).is_some());
        let next = sized(200.0);
        let image = backdrop_image(compose_backdrop(&blurred, &next).unwrap());
        cache.keep(BackdropKey::new(&source, &next), Arc::clone(&image));
        assert_eq!(cache.take_retired().len(), MAX_BACKDROPS / 2);
        assert!(cache.ready(&shown).is_some(), "the raster drawn last stays");
        assert!(
            cache
                .ready(&BackdropKey::new(&source, &sized(50.5)))
                .is_none(),
            "the stalest went"
        );
        assert!(
            cache.take_retired().is_empty(),
            "each raster is handed over once"
        );
        let redrawn = backdrop_image(compose_backdrop(&blurred, &next).unwrap());
        cache.keep(BackdropKey::new(&source, &next), redrawn);
        let replaced = cache.take_retired();
        assert_eq!(replaced.len(), 1);
        assert!(Arc::ptr_eq(&replaced[0], &image));
    }

    fn coordinator() -> Arc<AppCoordinator> {
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("backdrop"),
        ));
        let engine: Arc<dyn ardia_engine::BrowserEngine> =
            Arc::new(ardia_engine::MockBrowserEngine::started());
        let app = AppCoordinator::new(store, engine, crate::CoordinatorConfig::default());
        app.set_waker(|| {});
        app.start();
        app
    }

    #[test]
    fn more_rings_on_screen_than_kept_blurs_settle() {
        let app = coordinator();
        let icons = [
            SiteIcon::Gmail,
            SiteIcon::Calendar,
            SiteIcon::Docs,
            SiteIcon::Slack,
            SiteIcon::Notion,
            SiteIcon::Figma,
            SiteIcon::Github,
            SiteIcon::Linear,
            SiteIcon::Youtube,
            SiteIcon::Spotify,
        ];
        assert!(icons.len() > MAX_BLURRED_ICONS);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            app.pump();
            let drawn = icons
                .iter()
                .filter(|icon| {
                    app.pinned_backdrop(&Favicon::Site(**icon), look(true))
                        .is_some()
                })
                .count();
            if drawn == icons.len() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "every ring was drawn");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        for _ in 0..5 {
            app.pump();
            for icon in icons {
                assert!(
                    app.pinned_backdrop(&Favicon::Site(icon), look(true))
                        .is_some()
                );
            }
            assert!(
                !app.bridge.lock().backdrops.is_blurring(),
                "rings already drawn start no more work"
            );
        }
    }

    #[test]
    fn the_host_hook_blurs_once_and_draws_every_width_at_once() {
        let app = coordinator();
        let icon = Favicon::Site(SiteIcon::Github);
        assert!(app.pinned_backdrop(&icon, look(true)).is_none());
        assert!(
            app.pinned_backdrop(&Favicon::Letter('X'), look(true))
                .is_none()
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let first = loop {
            app.pump();
            if let Some(found) = app.pinned_backdrop(&icon, look(true)) {
                break found;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the backdrop never arrived"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let again = app.pinned_backdrop(&icon, look(true)).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(
            first.size(0),
            gpui::size(gpui::DevicePixels(132), gpui::DevicePixels(80))
        );
        for width in [66.5, 67.0, 80.0, 52.5] {
            let resized = app
                .pinned_backdrop(
                    &icon,
                    PinnedBackdrop {
                        width,
                        ..look(true)
                    },
                )
                .expect("a resized tile gets its ring on the same frame");
            assert_eq!(
                resized.size(0),
                gpui::size(
                    gpui::DevicePixels((width * 2.0).round() as i32),
                    gpui::DevicePixels(80)
                )
            );
        }
        assert!(app.take_retired_backdrops().is_empty());
    }

    #[test]
    fn a_favicon_past_the_icon_budget_makes_no_backdrop() {
        let mut wide = Cursor::new(Vec::new());
        RgbaImage::from_pixel(4097, 1, Rgba([255, 0, 0, 255]))
            .write_to(&mut wide, image::ImageFormat::Png)
            .unwrap();
        let source = BackdropSource::Encoded(Arc::new(Image::from_bytes(
            ImageFormat::Png,
            wide.into_inner(),
        )));
        assert!(source.raster().is_none());
        let key = BackdropKey::new(&source, &look(true));
        let mut cache = BackdropCache::default();
        assert!(cache.begin(key.source()));
        cache.finish(key.source(), None);
        assert!(
            !cache.begin(key.source()),
            "a backdrop that couldn't be drawn isn't tried again on every redraw"
        );
    }

    #[test]
    fn the_glass_ring_is_the_plain_blur_and_nothing_else() {
        let red = flat(200, [255, 0, 0, 255]);
        let glass = PinnedBackdrop {
            glass: true,
            stroke: 2.0,
            ..look(true)
        };
        let out = render_backdrop(&red, &glass).unwrap();
        assert_eq!(
            out.get_pixel(66, 40)[3],
            0,
            "the glass fill draws the inside"
        );
        let ring = out.get_pixel(66, 1).0;
        assert_eq!([ring[0], ring[1], ring[2]], [255, 0, 0]);
        assert!(ring[3] >= 235, "{ring:?}");
        assert_eq!(out.get_pixel(66, 6)[3], 0, "the ring is two points wide");
        assert_ne!(
            BackdropKey::new(&BackdropSource::Site(SiteIcon::Google, true), &glass),
            BackdropKey::new(&BackdropSource::Site(SiteIcon::Google, true), &look(true))
        );
    }
}
