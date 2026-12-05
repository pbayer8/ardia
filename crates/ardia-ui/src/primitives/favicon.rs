use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use crate::scale::px;
use ardia_state::ProfileId;
use base64::Engine as _;
use gpui::{
    AnyElement, FontWeight, Image, ImageFormat, IntoElement, ObjectFit, SharedString, div, img,
    prelude::*,
};

use crate::host::UiHost;
use crate::look::Palette;
use crate::pages::InternalPage;
use crate::primitives::icons::{Icon, icon};
use crate::primitives::site_icons::{SiteIcon, site_icon};

const MAX_CACHED: usize = 384;
pub const MAX_DATA_URI: usize = 256 * 1024;
pub const DATA_URI_SIDE: u32 = 256;

thread_local! {
    static DECODED: RefCell<HashMap<u64, Option<Arc<Image>>>> = RefCell::new(HashMap::new());
}

pub type InkFn = dyn Fn([u8; 4]) -> Option<Arc<Image>> + Send + Sync;

#[derive(Clone)]
pub enum FaviconInker {
    Light(Arc<InkFn>),
    DarkClassic(Arc<Image>),
}

impl FaviconInker {
    pub fn new(ink: impl Fn([u8; 4]) -> Option<Arc<Image>> + Send + Sync + 'static) -> Self {
        Self::Light(Arc::new(ink))
    }

    pub fn ink(&self, color: [u8; 4]) -> Option<Arc<Image>> {
        match self {
            Self::Light(ink) => ink(color),
            Self::DarkClassic(_) => None,
        }
    }
}

impl std::fmt::Debug for FaviconInker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FaviconInker")
    }
}

impl PartialEq for FaviconInker {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Light(a), Self::Light(b)) => Arc::ptr_eq(a, b),
            (Self::DarkClassic(a), Self::DarkClassic(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

pub fn ink_rgba(color: gpui::Hsla) -> [u8; 4] {
    let rgba = gpui::Rgba::from(color);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [byte(rgba.r), byte(rgba.g), byte(rgba.b), byte(rgba.a)]
}

pub fn template_ink(p: &Palette) -> Option<[u8; 4]> {
    (!p.dark).then(|| ink_rgba(p.text))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Favicon {
    Image(Arc<Image>),
    Template {
        image: Arc<Image>,
        inker: FaviconInker,
    },
    Remote {
        url: SharedString,
        letter: Option<char>,
        site: Option<SiteIcon>,
    },
    Emoji(SharedString),
    Symbol(SharedString),
    Letter(char),
    Glyph(Icon),
    Site(SiteIcon),
    NewTab,
}

fn format_of(mime: &str) -> Option<ImageFormat> {
    Some(match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => ImageFormat::Png,
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/webp" => ImageFormat::Webp,
        "image/gif" => ImageFormat::Gif,
        "image/svg+xml" => ImageFormat::Svg,
        "image/bmp" => ImageFormat::Bmp,
        "image/x-icon" | "image/vnd.microsoft.icon" | "image/ico" => ImageFormat::Ico,
        _ => return None,
    })
}

const LENIENT_BASE64: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    base64::engine::GeneralPurposeConfig::new()
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
);

const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
pub const MAX_SVG_NODES: u32 = 4096;
pub const MAX_SVG_STOPS: u32 = 64;
pub const MAX_SVG_STOP_COPIES: u32 = 8192;
const REFUSED_SVG_ELEMENTS: [&str; 10] = [
    "clipPath",
    "filter",
    "foreignObject",
    "marker",
    "mask",
    "pattern",
    "text",
    "textPath",
    "tspan",
    "use",
];

pub fn data_uri_payload(meta: &str, payload: &str) -> Option<Vec<u8>> {
    let mut parts = meta.split(';');
    let svg = parts
        .next()
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("image/svg+xml"));
    let base64 = parts.any(|part| part.trim().eq_ignore_ascii_case("base64"));
    let unescaped = percent_decode(payload);
    let bytes = if base64 {
        let compact: Vec<u8> = unescaped
            .into_iter()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        LENIENT_BASE64.decode(&compact).ok()?
    } else {
        unescaped
    };
    if bytes.is_empty() || (svg && bytes.starts_with(&GZIP_MAGIC)) {
        return None;
    }
    Some(bytes)
}

fn data_uri_image(uri: &str) -> Option<(ImageFormat, Vec<u8>)> {
    if uri.len() > MAX_DATA_URI {
        return None;
    }
    let rest = uri.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let format = format_of(meta.split(';').next()?)?;
    Some((format, data_uri_payload(meta, payload)?))
}

pub fn decode_data_uri(uri: &str) -> Option<Arc<Image>> {
    let (format, bytes) = data_uri_image(uri)?;
    let raster = if format == ImageFormat::Svg {
        svg_raster(&bytes, DATA_URI_SIDE)?
    } else {
        super::web_image::thumbnail(&bytes, DATA_URI_SIDE)?
    };
    let mut png = std::io::Cursor::new(Vec::new());
    raster.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        png.into_inner(),
    )))
}

pub fn percent_decode(payload: &str) -> Vec<u8> {
    let raw = payload.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut at = 0;
    while at < raw.len() {
        let escaped = (raw[at] == b'%')
            .then(|| raw.get(at + 1..at + 3))
            .flatten()
            .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(raw[at]);
                at += 1;
            }
        }
    }
    out
}

fn flat_svg_tree(bytes: &[u8]) -> Option<usvg::Tree> {
    if bytes.starts_with(&GZIP_MAGIC) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let document = usvg::roxmltree::Document::parse_with_options(
        text,
        usvg::roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_SVG_NODES,
            ..usvg::roxmltree::ParsingOptions::default()
        },
    )
    .ok()?;
    let mut elements: u32 = 0;
    let mut stops: u32 = 0;
    for node in document.descendants().filter(|node| node.is_element()) {
        let name = node.tag_name().name();
        if REFUSED_SVG_ELEMENTS.contains(&name) {
            return None;
        }
        elements += 1;
        stops += u32::from(name == "stop");
    }
    if stops > MAX_SVG_STOPS || stops.saturating_mul(elements) > MAX_SVG_STOP_COPIES {
        return None;
    }
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_xmltree(&document, &options).ok()?;
    draws_straight_onto_the_canvas(tree.root()).then_some(tree)
}

fn draws_straight_onto_the_canvas(group: &usvg::Group) -> bool {
    if group.should_isolate() {
        return false;
    }
    group.children().iter().all(|node| {
        let mut offscreen = false;
        node.subroots(|_| offscreen = true);
        !offscreen
            && match node {
                usvg::Node::Group(inner) => draws_straight_onto_the_canvas(inner),
                usvg::Node::Path(path) => {
                    path.fill().is_none_or(|fill| plain_paint(fill.paint()))
                        && path.stroke().is_none_or(|stroke| {
                            plain_paint(stroke.paint()) && stroke.dasharray().is_none()
                        })
                }
                usvg::Node::Image(_) | usvg::Node::Text(_) => false,
            }
    })
}

fn plain_paint(paint: &usvg::Paint) -> bool {
    matches!(
        paint,
        usvg::Paint::Color(_) | usvg::Paint::LinearGradient(_) | usvg::Paint::RadialGradient(_)
    )
}

pub fn svg_raster(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    if side == 0 {
        return None;
    }
    let tree = flat_svg_tree(bytes)?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return None;
    }
    let scale = (side as f32 / width).min(side as f32 / height);
    let fit = |extent: f32| ((extent * scale).ceil() as u32).clamp(1, side);
    let (out_width, out_height) = (fit(width), fit(height));
    let mut pixmap = resvg::tiny_skia::Pixmap::new(out_width, out_height)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(
            out_width as f32 / width,
            out_height as f32 / height,
        ),
        &mut pixmap.as_mut(),
    );
    let rgba = pixmap.take_demultiplied();
    if rgba.iter().skip(3).step_by(4).all(|alpha| *alpha == 0) {
        return None;
    }
    image::RgbaImage::from_raw(out_width, out_height, rgba)
}

pub fn cached_data_uri(uri: &str) -> Option<Arc<Image>> {
    let mut hasher = DefaultHasher::new();
    uri.hash(&mut hasher);
    let key = hasher.finish();
    DECODED.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(found) = cache.get(&key) {
            return found.clone();
        }
        if cache.len() >= MAX_CACHED {
            cache.clear();
        }
        let decoded = decode_data_uri(uri);
        cache.insert(key, decoded.clone());
        decoded
    })
}

pub fn initial_of(label: &str) -> char {
    label
        .trim_start_matches("www.")
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or('•', |c| c.to_uppercase().next().unwrap_or(c))
}

fn looks_like_emoji(text: &str) -> bool {
    let Some(first) = text.chars().next() else {
        return false;
    };
    (!first.is_ascii() || text.contains('\u{20E3}')) && text.chars().count() <= 8
}

pub fn favicon_of(
    url: &str,
    favicon: Option<&str>,
    custom_icon: Option<&str>,
    label: &str,
) -> Favicon {
    if let Some(custom) = custom_icon.map(str::trim).filter(|c| !c.is_empty()) {
        if let Some(name) = crate::icon_picker::symbols::icon_symbol(Some(custom))
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            return Favicon::Symbol(SharedString::from(name.to_owned()));
        }
        if looks_like_emoji(custom) {
            return Favicon::Emoji(SharedString::from(custom.to_owned()));
        }
        if let Some(image) = custom
            .starts_with("data:")
            .then(|| cached_data_uri(custom))
            .flatten()
        {
            return Favicon::Image(image);
        }
    }
    let _ = label;
    if url.is_empty() || matches!(InternalPage::of(url), Some(InternalPage::NewTab)) {
        return Favicon::NewTab;
    }
    let letter = host_initial(url);
    let site = site_icon(url);
    let fallback = fallback_favicon(site, letter);
    match favicon.map(str::trim).filter(|f| !f.is_empty()) {
        Some(data) if data.starts_with("data:") => cached_data_uri(data)
            .map(Favicon::Image)
            .unwrap_or(fallback),
        Some(remote) if is_remote_icon(remote) => Favicon::Remote {
            url: SharedString::from(remote.to_owned()),
            letter,
            site,
        },
        _ => fallback,
    }
}

struct TabFaviconMemo {
    url: String,
    favicon: Option<String>,
    custom_icon: Option<String>,
    shown: Favicon,
}

const MAX_TAB_FAVICONS: usize = 4096;

thread_local! {
    static TAB_FAVICONS: RefCell<HashMap<ardia_state::TabId, TabFaviconMemo>> =
        RefCell::new(HashMap::new());
}

pub fn tab_favicon_of(tab: &ardia_state::tabs::Tab) -> Favicon {
    let favicon = tab.favicon.as_deref();
    let custom_icon = tab.custom_icon.as_deref();
    let hit = TAB_FAVICONS.with(|memo| {
        memo.borrow()
            .get(&tab.id)
            .filter(|memo| {
                memo.url == tab.url
                    && memo.favicon.as_deref() == favicon
                    && memo.custom_icon.as_deref() == custom_icon
            })
            .map(|memo| memo.shown.clone())
    });
    if let Some(shown) = hit {
        return shown;
    }
    let shown = favicon_of(&tab.url, favicon, custom_icon, "");
    TAB_FAVICONS.with(|memo| {
        let mut memo = memo.borrow_mut();
        if memo.len() >= MAX_TAB_FAVICONS {
            memo.clear();
        }
        memo.insert(
            tab.id.clone(),
            TabFaviconMemo {
                url: tab.url.clone(),
                favicon: tab.favicon.clone(),
                custom_icon: tab.custom_icon.clone(),
                shown: shown.clone(),
            },
        );
    });
    shown
}

fn fallback_favicon(site: Option<SiteIcon>, letter: Option<char>) -> Favicon {
    match (site, letter) {
        (Some(site), _) => Favicon::Site(site),
        (None, Some(letter)) => Favicon::Letter(letter),
        (None, None) => Favicon::Glyph(Icon::Globe),
    }
}

pub const FAVICON_HAIR_RADIUS: f32 = 2.0;
pub const FAVICON_CONTROL_RADIUS: f32 = 4.0;
pub const FAVICON_CONTROL_ABOVE: f32 = 18.0;

pub fn favicon_radius(side: f32) -> f32 {
    if side > FAVICON_CONTROL_ABOVE {
        FAVICON_CONTROL_RADIUS
    } else {
        FAVICON_HAIR_RADIUS
    }
}

pub fn white_glyph_pixels(source: &image::RgbaImage) -> image::RgbaImage {
    image::RgbaImage::from_fn(source.width(), source.height(), |x, y| {
        image::Rgba([255, 255, 255, source.get_pixel(x, y)[3]])
    })
}

fn white_glyphs()
-> &'static parking_lot::Mutex<std::collections::HashMap<u64, Option<Arc<gpui::RenderImage>>>> {
    static GLYPHS: std::sync::OnceLock<
        parking_lot::Mutex<std::collections::HashMap<u64, Option<Arc<gpui::RenderImage>>>>,
    > = std::sync::OnceLock::new();
    GLYPHS.get_or_init(Default::default)
}

pub const WHITE_GLYPHS_KEPT: usize = 64;

pub fn white_glyph_image(source: &Image) -> Option<Arc<gpui::RenderImage>> {
    if let Some(found) = white_glyphs().lock().get(&source.id) {
        return found.clone();
    }
    if !matches!(
        source.format,
        gpui::ImageFormat::Png | gpui::ImageFormat::Jpeg | gpui::ImageFormat::Webp
    ) {
        return None;
    }
    let made = super::web_image::thumbnail(&source.bytes, DATA_URI_SIDE)
        .map(|decoded| white_glyph_pixels(&decoded))
        .map(|pixels| Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)])));
    if made.is_some() {
        ardia_telemetry::counts::count("tile_white_glyphs");
    }
    let mut kept = white_glyphs().lock();
    if kept.len() >= WHITE_GLYPHS_KEPT {
        kept.clear();
    }
    kept.insert(source.id, made.clone());
    made
}

pub fn white_glyph(favicon: &Favicon, side: f32) -> Option<AnyElement> {
    let source = match favicon {
        Favicon::Image(image) | Favicon::Template { image, .. } => image,
        _ => return None,
    };
    let glyph = white_glyph_image(source)?;
    Some(
        div()
            .debug_selector(|| "tile-white-glyph".into())
            .flex_none()
            .size(px(side))
            .child(img(glyph).size_full().object_fit(ObjectFit::Contain))
            .into_any_element(),
    )
}

fn rounded_image(image: Arc<Image>, side: f32) -> AnyElement {
    img(image)
        .flex_none()
        .size(px(side))
        .rounded(px(favicon_radius(side)))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

pub fn host_initial(url: &str) -> Option<char> {
    let scheme = url
        .split_once(':')
        .map(|(scheme, _)| scheme.to_ascii_lowercase());
    if !matches!(scheme.as_deref(), Some("http" | "https" | "ftp")) {
        return None;
    }
    let host = ardia_state::omnibox::url::host_of(url);
    let numeric = !host.is_empty() && host.chars().all(|c| c.is_ascii_digit() || c == '.');
    if host.is_empty() || numeric || host.starts_with('[') {
        return None;
    }
    let shown = ardia_state::omnibox::url::display_host(&host);
    let first = shown.chars().next()?;
    first.to_uppercase().next()
}

pub fn is_remote_icon(url: &str) -> bool {
    let scheme = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    scheme.starts_with("https://") || scheme.starts_with("http://")
}

pub fn resolve_favicon(favicon: Favicon, host: &dyn UiHost, profile: &ProfileId) -> Favicon {
    match favicon {
        Favicon::Remote { url, letter, site } => match host.favicon_image(profile, &url) {
            Some(image) => match host.favicon_inker(&url) {
                Some(inker) => Favicon::Template { image, inker },
                None => Favicon::Image(image),
            },
            None => fallback_favicon(site, letter),
        },
        other => other,
    }
}

pub fn page_favicon_of(host: &dyn UiHost, profile: &ProfileId, page: &str) -> Option<Favicon> {
    let image = host.page_favicon(profile, page)?;
    Some(match host.page_favicon_inker(profile, page) {
        Some(inker) => Favicon::Template { image, inker },
        None => Favicon::Image(image),
    })
}

fn shows_page_icon(favicon: &Favicon) -> bool {
    matches!(
        favicon,
        Favicon::Remote { .. } | Favicon::Site(_) | Favicon::Letter(_) | Favicon::Glyph(_)
    )
}

pub fn resolve_tab_favicon(
    favicon: Favicon,
    page: &str,
    live: bool,
    host: &dyn UiHost,
    profile: &ProfileId,
) -> Favicon {
    if !shows_page_icon(&favicon) {
        return resolve_favicon(favicon, host, profile);
    }
    if live && matches!(favicon, Favicon::Remote { .. }) {
        let downloaded = resolve_favicon(favicon.clone(), host, profile);
        if matches!(downloaded, Favicon::Image(_) | Favicon::Template { .. }) {
            return downloaded;
        }
    }
    page_favicon_of(host, profile, page).unwrap_or_else(|| resolve_favicon(favicon, host, profile))
}

pub fn resolve_page_favicon(
    favicon: Favicon,
    page: &str,
    host: &dyn UiHost,
    profile: &ProfileId,
) -> Favicon {
    resolve_tab_favicon(favicon, page, false, host, profile)
}

pub fn for_surface(favicon: Favicon, dark: bool, glass: bool) -> Favicon {
    match favicon {
        Favicon::Template {
            inker: FaviconInker::DarkClassic(image),
            ..
        } if dark && !glass => Favicon::Image(image),
        icon => icon,
    }
}

pub const LETTER_TILE_RATIO: f32 = 14.0 / 16.0;
pub const LETTER_TILE_RADIUS: f32 = 0.32;
pub const LETTER_GLYPH_SCALE: f32 = 0.64;

pub fn letter_tile(letter: char, side: f32, p: &Palette) -> AnyElement {
    let tile = (side * LETTER_TILE_RATIO).round();
    let glyph = crate::primitives::cap_letter::initial_glyph(
        tile,
        crate::primitives::cap_letter::RETINA_PIXELS_PER_POINT,
    );
    div()
        .flex_none()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(tile))
                .rounded(px(tile * LETTER_TILE_RADIUS))
                .bg(p.favicon_tile)
                .child(crate::primitives::cap_letter::cap_centered_letter(
                    letter.to_string(),
                    tile,
                    glyph,
                    FontWeight::SEMIBOLD,
                    p.text_secondary,
                )),
        )
        .into_any_element()
}

const NEW_TAB_MARK_PNG: &[u8] = include_bytes!("../../assets/new-tab-mark.png");

pub fn new_tab_mark_png() -> &'static [u8] {
    NEW_TAB_MARK_PNG
}

pub fn new_tab_mark(side: f32, color: gpui::Hsla) -> AnyElement {
    crate::primitives::symbol_glyphs::tinted_png_mask(NEW_TAB_MARK_PNG, side, color)
}

pub const NEW_TAB_MARK_ALPHA: f32 = 0.28;
pub const NEW_TAB_MARK_ALPHA_LIGHT: f32 = 0.3;

pub fn render_favicon(favicon: &Favicon, side: f32, p: &Palette) -> AnyElement {
    match favicon {
        Favicon::Image(image) => rounded_image(Arc::clone(image), side),
        Favicon::Template { image, inker } => {
            let shown = template_ink(p)
                .and_then(|ink| inker.ink(ink))
                .unwrap_or_else(|| Arc::clone(image));
            rounded_image(shown, side)
        }
        Favicon::Site(site) => rounded_image(site.image(p.dark), side),
        Favicon::Remote { letter, site, .. } => {
            render_favicon(&fallback_favicon(*site, *letter), side, p)
        }
        Favicon::Glyph(glyph) => div()
            .flex_none()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(*glyph, (side - 2.0).max(1.0), p.text_secondary).fit_within(side, side))
            .into_any_element(),
        Favicon::Emoji(emoji) => div()
            .flex_none()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(side - 2.0))
            .line_height(px(side))
            .child(emoji.clone())
            .into_any_element(),
        Favicon::Symbol(name) => div()
            .flex_none()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .child(
                crate::primitives::icons::symbol_icon(
                    name.clone(),
                    Icon::Globe,
                    (side - 3.0).max(1.0),
                    p.icon,
                )
                .weight(crate::icon_picker::symbols::SymbolWeight::Medium),
            )
            .into_any_element(),
        Favicon::Letter(letter) => letter_tile(*letter, side, p),
        Favicon::NewTab => new_tab_mark(
            side,
            p.mark.opacity(if p.dark {
                NEW_TAB_MARK_ALPHA
            } else {
                NEW_TAB_MARK_ALPHA_LIGHT
            }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOT: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    #[test]
    fn an_inline_icon_reaches_the_ui_as_a_small_png_of_our_own() {
        use base64::Engine as _;
        let uri_of = |width: u32, height: u32| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(width, height, image::Rgb([9, 9, 9]))
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(out.into_inner())
            )
        };
        let image = decode_data_uri(&uri_of(1200, 600)).expect("decoded");
        assert_eq!(image.format, ImageFormat::Png);
        let shown = image::load_from_memory(&image.bytes).unwrap();
        assert_eq!(
            (shown.width(), shown.height()),
            (DATA_URI_SIDE, DATA_URI_SIDE / 2)
        );
        assert!(
            decode_data_uri(&uri_of(super::super::web_image::MAX_SOURCE_SIDE + 1, 1)).is_none(),
            "an inline icon past the source budget never reaches the UI"
        );
    }

    #[test]
    fn data_uris_decode_once_and_reject_garbage() {
        let image = decode_data_uri(DOT).expect("a png");
        assert_eq!(image.format, ImageFormat::Png);
        assert!(decode_data_uri("data:image/png;base64,@@@").is_none());
        assert!(decode_data_uri("data:text/html,<b>").is_none());
        assert!(decode_data_uri("https://example.com").is_none());
        let huge = format!("data:image/png;base64,{}", "A".repeat(MAX_DATA_URI));
        assert!(decode_data_uri(&huge).is_none());
        let first = cached_data_uri(DOT);
        let second = cached_data_uri(DOT);
        assert!(Arc::ptr_eq(
            &first.expect("cached"),
            &second.expect("cached")
        ));
    }

    const SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'><circle cx='8' cy='8' r='7' fill='#e33'/></svg>";

    fn svg_bytes(uri: &str) -> Vec<u8> {
        let (format, bytes) = data_uri_image(uri).expect("an svg");
        assert_eq!(format, ImageFormat::Svg);
        let image = decode_data_uri(uri).expect("a rendered svg");
        let shown = image::load_from_memory(&image.bytes)
            .expect("a png")
            .to_rgba8();
        assert_eq!(shown.dimensions(), (DATA_URI_SIDE, DATA_URI_SIDE));
        let center = shown.get_pixel(DATA_URI_SIDE / 2, DATA_URI_SIDE / 2).0;
        assert!(
            center[0] > 200 && center[1] < 90 && center[2] < 90 && center[3] == 255,
            "{center:?}"
        );
        assert_eq!(shown.get_pixel(0, 0).0[3], 0);
        bytes
    }

    #[test]
    fn percent_encoded_svg_data_uris_decode_to_real_svg() {
        let encoded = format!(
            "data:image/svg+xml,{}",
            SVG.replace('<', "%3C")
                .replace('>', "%3E")
                .replace('#', "%23")
                .replace(' ', "%20")
                .replace('\'', "%27")
        );
        assert!(encoded.starts_with("data:image/svg+xml,%3Csvg"));
        assert_eq!(svg_bytes(&encoded), SVG.as_bytes());
        let lower = encoded.replace("%3C", "%3c").replace("%3E", "%3e");
        assert_eq!(svg_bytes(&lower), SVG.as_bytes());
        let with_charset = format!(
            "data:image/svg+xml;charset=utf-8,{}",
            encoded.trim_start_matches("data:image/svg+xml,")
        );
        assert_eq!(svg_bytes(&with_charset), SVG.as_bytes());
    }

    #[test]
    fn plain_utf8_svg_data_uris_decode_as_is() {
        let plain = format!("data:image/svg+xml;utf8,{SVG}").replace('#', "%23");
        assert_eq!(svg_bytes(&plain), SVG.as_bytes());
        assert!(percent_decode("100%").ends_with(b"100%"));
        assert_eq!(percent_decode("a%zzb%4"), b"a%zzb%4");
    }

    #[test]
    fn base64_svg_data_uris_decode() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(SVG);
        assert_eq!(
            svg_bytes(&format!("data:image/svg+xml;base64,{encoded}")),
            SVG.as_bytes()
        );
        let escaped_padding = encoded.replace('=', "%3D");
        let wrapped = format!(
            "data:image/svg+xml; base64 ,{}\n{}",
            &escaped_padding[..10],
            &escaped_padding[10..]
        );
        assert_eq!(svg_bytes(&wrapped), SVG.as_bytes());
    }

    const SVGZ_BASE64: &str = "H4sIAAAAAAAC/x2M0QqDMBAEf+WgD/vmXQ1YKUke/JUQbSDWEsWzf28UFgaGYe26T3TM+bs6fLbt92ZW1UZNs5SJWxHhWoD2FHVYDgchoWdXB29DKiFHClX3oPC/URxeoDHl7PCIxoC9vT78CQspAgFrAAAA";

    fn shown_side(image: &Image) -> (u32, u32) {
        assert_eq!(image.format, ImageFormat::Png);
        let shown = image::load_from_memory(&image.bytes).expect("a png");
        (shown.width(), shown.height())
    }

    fn svg_uri(svg: &str) -> String {
        format!(
            "data:image/svg+xml,{}",
            svg.replace('<', "%3C")
                .replace('>', "%3E")
                .replace('#', "%23")
        )
    }

    fn refused_before_rendering(svg: &str) {
        assert!(flat_svg_tree(svg.as_bytes()).is_none(), "{svg}");
        assert!(svg_raster(svg.as_bytes(), DATA_URI_SIDE).is_none(), "{svg}");
        let uri = svg_uri(svg);
        assert!(decode_data_uri(&uri).is_none(), "{svg}");
        assert_eq!(
            favicon_of("https://example.com", Some(&uri), None, "example.com"),
            Favicon::Letter('E'),
            "{svg}"
        );
    }

    fn nested(depth: usize, open: &str, close: &str, inner: &str) -> String {
        format!("{}{inner}{}", open.repeat(depth), close.repeat(depth))
    }

    #[test]
    fn svgs_whose_paint_needs_an_offscreen_surface_are_refused_before_rendering() {
        let head = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>";
        let deep_masks = (1..=6)
            .map(|level| {
                let next = if level < 6 {
                    format!(" mask='url(#m{})'", level + 1)
                } else {
                    String::new()
                };
                let paint = if level == 6 { "url(#p)" } else { "#fff" };
                format!(
                    "<mask id='m{level}'{next}><rect width='16' height='16' fill='{paint}'/></mask>"
                )
            })
            .collect::<String>();
        for svg in [
            format!(
                "{head}<defs><pattern id='p' width='100000' height='100000' patternUnits='userSpaceOnUse' patternTransform='scale(1000)'><rect width='100000' height='100000' fill='#e33'/></pattern></defs><rect width='16' height='16' fill='url(#p)'/></svg>"
            ),
            format!(
                "{head}<defs><pattern id='p' width='4' height='4' patternUnits='userSpaceOnUse'><rect width='2' height='2' fill='#e33'/></pattern>{deep_masks}</defs><rect width='16' height='16' fill='#e33' mask='url(#m1)'/></svg>"
            ),
            format!(
                "{head}<defs><clipPath id='c1' clip-path='url(#c2)'><rect width='16' height='16'/></clipPath><clipPath id='c2'><circle cx='8' cy='8' r='7'/></clipPath></defs><rect width='16' height='16' fill='#e33' clip-path='url(#c1)'/></svg>"
            ),
            format!(
                "{head}<defs><filter id='f' x='-100000' y='-100000' width='200000' height='200000' filterUnits='userSpaceOnUse'><feGaussianBlur stdDeviation='1'/></filter></defs><rect width='16' height='16' fill='#e33' filter='url(#f)'/></svg>"
            ),
            format!(
                "{head}{}</svg>",
                nested(
                    12,
                    "<g opacity='0.9'>",
                    "</g>",
                    "<rect width='16' height='16' fill='#e33'/>"
                )
            ),
            format!(
                "{head}<g style='mix-blend-mode:multiply'><rect width='16' height='16' fill='#e33'/></g></svg>"
            ),
            format!("{head}<text x='2' y='14' font-size='14'>A</text></svg>"),
            format!(
                "{head}<defs><rect id='r' width='16' height='16' fill='#e33'/></defs><use href='#r'/></svg>"
            ),
            format!(
                "{head}<path d='M0 8H16' stroke='#e33' stroke-width='2' stroke-dasharray='0.001'/></svg>"
            ),
            format!(
                "<!DOCTYPE svg [<!ENTITY e 'x'>]>{head}<rect width='16' height='16' fill='#e33'/></svg>"
            ),
        ] {
            refused_before_rendering(&svg);
        }
    }

    fn gradient_svg(stops: usize, shapes: usize) -> String {
        let stops = (0..stops)
            .map(|i| {
                format!(
                    "<stop offset='{}' stop-color='#e33'/>",
                    i as f32 / stops as f32
                )
            })
            .collect::<String>();
        let shapes = "<rect width='16' height='16' fill='url(#g)'/>".repeat(shapes);
        format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'><defs><linearGradient id='g'>{stops}</linearGradient></defs>{shapes}</svg>"
        )
    }

    #[test]
    fn gradient_stops_copied_into_every_shape_are_capped_before_the_tree_is_built() {
        let copied = gradient_svg(2000, 2000);
        assert!(copied.matches('<').count() < MAX_SVG_NODES as usize);
        assert!(flat_svg_tree(copied.as_bytes()).is_none());
        assert!(svg_raster(copied.as_bytes(), DATA_URI_SIDE).is_none());
        assert!(flat_svg_tree(gradient_svg(MAX_SVG_STOPS as usize + 1, 1).as_bytes()).is_none());
        let ordinary = gradient_svg(16, 400);
        assert!(svg_raster(ordinary.as_bytes(), DATA_URI_SIDE).is_some());
    }

    #[test]
    fn an_svg_with_too_many_nodes_is_refused_and_plain_shapes_still_render() {
        let crowded = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>{}</svg>",
            "<rect width='1' height='1' fill='#e33'/>".repeat(MAX_SVG_NODES as usize + 1)
        );
        assert!(flat_svg_tree(crowded.as_bytes()).is_none());
        let plain = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'><defs><linearGradient id='g'><stop offset='0' stop-color='#e33'/><stop offset='1' stop-color='#a11'/></linearGradient></defs><g transform='translate(1 1)'><rect width='14' height='14' rx='3' fill='url(#g)' fill-opacity='0.9' stroke='#e33' stroke-width='1'/></g></svg>";
        let image = decode_data_uri(&svg_uri(plain)).expect("a plain svg");
        assert_eq!(shown_side(&image), (DATA_URI_SIDE, DATA_URI_SIDE));
    }

    #[test]
    fn a_gzip_compressed_svg_data_uri_is_refused() {
        let svgz = format!("data:image/svg+xml;base64,{SVGZ_BASE64}");
        assert!(decode_data_uri(&svgz).is_none());
        assert_eq!(
            favicon_of("https://example.com", Some(&svgz), None, "example.com"),
            Favicon::Letter('E')
        );
    }

    #[test]
    fn an_svg_with_huge_dimensions_rasterizes_at_favicon_size() {
        for (width, height) in [
            (8192, 8192),
            (100_000, 100_000),
            (100_000, 10),
            (10, 100_000),
        ] {
            let uri = format!(
                "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}' viewBox='0 0 16 16' preserveAspectRatio='none'%3E%3Crect width='16' height='16' fill='%23e33'/%3E%3C/svg%3E"
            );
            let image = decode_data_uri(&uri).expect("a favicon");
            let (shown_width, shown_height) = shown_side(&image);
            assert!(
                shown_width <= DATA_URI_SIDE && shown_height <= DATA_URI_SIDE,
                "{width}x{height} became {shown_width}x{shown_height}"
            );
            assert_eq!(shown_width.max(shown_height), DATA_URI_SIDE);
        }
    }

    #[test]
    fn an_unpadded_base64_svg_data_uri_decodes() {
        let unpadded = base64::engine::general_purpose::STANDARD_NO_PAD.encode(SVG);
        assert!(!unpadded.ends_with('='));
        assert_ne!(
            unpadded,
            base64::engine::general_purpose::STANDARD.encode(SVG)
        );
        let image = decode_data_uri(&format!("data:image/svg+xml;base64,{unpadded}"))
            .expect("an unpadded svg");
        assert_eq!(shown_side(&image), (DATA_URI_SIDE, DATA_URI_SIDE));
    }

    #[test]
    fn a_percent_escape_needs_two_hex_digits() {
        assert_eq!(percent_decode("%+A"), b"%+A");
        assert_eq!(percent_decode("%+1"), b"%+1");
        assert_eq!(percent_decode("%-1"), b"%-1");
        assert_eq!(percent_decode("%31"), b"1");
        assert_eq!(percent_decode("%4a%4A"), b"JJ");
    }

    #[test]
    fn malformed_svg_data_uris_fall_back_to_the_letter() {
        for broken in [
            "data:image/svg+xml,%3Csvg",
            "data:image/svg+xml,not an svg",
            "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='0' height='0'/%3E",
            "data:image/svg+xml;base64,PHN2Zw",
            "data:image/svg+xml,",
        ] {
            assert!(decode_data_uri(broken).is_none(), "{broken}");
            assert_eq!(
                favicon_of("https://example.com", Some(broken), None, "example.com"),
                Favicon::Letter('E'),
                "{broken}"
            );
        }
        let encoded = format!(
            "data:image/svg+xml,{}",
            SVG.replace('<', "%3C").replace('#', "%23")
        );
        assert!(matches!(
            favicon_of("https://example.com", Some(&encoded), None, "example.com"),
            Favicon::Image(image) if image.format == ImageFormat::Png
        ));
    }

    #[test]
    fn favicons_pick_the_best_source() {
        assert_eq!(
            favicon_of("https://example.com", None, None, "example.com"),
            Favicon::Letter('E')
        );
        assert_eq!(favicon_of("", None, None, "New Tab"), Favicon::NewTab);
        assert_eq!(
            favicon_of(
                "https://x.com",
                Some("https://abs.twimg.com/favicons/twitter.3.ico"),
                None,
                "x.com"
            ),
            Favicon::Remote {
                url: "https://abs.twimg.com/favicons/twitter.3.ico".into(),
                letter: Some('X'),
                site: None,
            },
            "the letter comes from the page, not the icon's host"
        );
        assert_eq!(
            favicon_of("https://x.com", Some("file:///etc/icon.png"), None, "x.com"),
            Favicon::Letter('X')
        );
        assert_eq!(
            favicon_of("ardia://history", None, None, "History"),
            Favicon::Glyph(Icon::Globe),
            "pages without a web host get the globe, as in the old app"
        );
        assert_eq!(
            favicon_of("http://192.168.1.4/", None, None, "router"),
            Favicon::Glyph(Icon::Globe)
        );
        assert_eq!(
            favicon_of("https://www.gitlab.com/", None, None, "Custom Name"),
            Favicon::Letter('G'),
            "the letter follows the host, not a custom title"
        );
        assert_eq!(
            favicon_of("https://www.github.com/", None, None, "github.com"),
            Favicon::Site(SiteIcon::Github),
            "a bundled site icon comes before the letter"
        );
        assert_eq!(
            favicon_of("https://mail.google.com/", Some("data:bad"), None, "gmail"),
            Favicon::Site(SiteIcon::Gmail)
        );
        assert_eq!(
            favicon_of("ardia://newtab", None, None, "New Tab"),
            Favicon::NewTab
        );
        assert!(matches!(
            favicon_of("https://x.com", Some(DOT), None, "x.com"),
            Favicon::Image(_)
        ));
        assert_eq!(
            favicon_of("https://x.com", None, Some("🚀"), "x.com"),
            Favicon::Emoji("🚀".into())
        );
        assert_eq!(
            favicon_of("https://x.com", None, Some("symbol:book"), "x.com"),
            Favicon::Symbol("book".into()),
            "a tab's symbol icon replaces its site icon"
        );
        assert_eq!(
            favicon_of("", None, Some("symbol:laptopcomputer"), ""),
            Favicon::Symbol("laptopcomputer".into()),
            "a group's symbol icon is drawn, not the New Tab mark"
        );
        assert_eq!(favicon_of("", None, Some("symbol:"), ""), Favicon::NewTab);
        assert_eq!(initial_of("www.github.com"), 'G');
        assert_eq!(initial_of("  "), '•');
    }

    #[test]
    fn remote_icons_resolve_through_the_host() {
        let host = crate::mock::MockUiHost::fresh();
        let profile = ProfileId::default_profile();
        let remote = favicon_of(
            "https://github.com",
            Some("https://github.githubassets.com/favicons/favicon-dark.svg"),
            None,
            "github.com",
        );
        assert_eq!(
            resolve_favicon(remote.clone(), host.as_ref(), &profile),
            Favicon::Site(SiteIcon::Github),
            "until the fetched icon arrives the bundled one shows"
        );
        let unknown = favicon_of(
            "https://gitlab.com",
            Some("https://gitlab.com/favicon.ico"),
            None,
            "gitlab.com",
        );
        assert_eq!(
            resolve_favicon(unknown, host.as_ref(), &profile),
            Favicon::Letter('G')
        );
        let image = decode_data_uri(DOT).unwrap();
        host.set_favicon_image(
            "https://github.githubassets.com/favicons/favicon-dark.svg",
            Arc::clone(&image),
        );
        assert_eq!(
            resolve_favicon(remote, host.as_ref(), &profile),
            Favicon::Image(image)
        );
    }

    #[test]
    fn page_rows_without_an_icon_url_show_the_stored_site_icon() {
        let host = crate::mock::MockUiHost::fresh();
        let profile = ProfileId::default_profile();
        let page = "https://x.com/?lang=en";
        let bare = favicon_of(page, None, None, "");
        assert_eq!(
            resolve_page_favicon(bare.clone(), page, host.as_ref(), &profile),
            Favicon::Letter('X')
        );
        let stored = Arc::new(Image::from_bytes(ImageFormat::Png, vec![4, 5, 6]));
        host.set_page_favicon(page, Arc::clone(&stored));
        assert_eq!(
            resolve_page_favicon(bare, page, host.as_ref(), &profile),
            Favicon::Image(stored)
        );
    }

    #[test]
    fn tab_icons_follow_the_old_download_then_page_order() {
        let host = crate::mock::MockUiHost::fresh();
        let profile = ProfileId::default_profile();
        let page = "https://ardia.dev/";
        let src = "https://ardia.dev/favicon.svg";
        let remote = favicon_of(page, Some(src), None, "ardia.dev");
        let downloaded = decode_data_uri(DOT).unwrap();
        let stored = Arc::new(Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]));
        assert_eq!(
            resolve_tab_favicon(remote.clone(), page, false, host.as_ref(), &profile),
            Favicon::Letter('A')
        );
        host.set_page_favicon(page, Arc::clone(&stored));
        host.set_favicon_image(src, Arc::clone(&downloaded));
        assert_eq!(
            resolve_tab_favicon(remote.clone(), page, false, host.as_ref(), &profile),
            Favicon::Image(Arc::clone(&stored)),
            "a tab that hasn't loaded shows Chromium's stored page icon"
        );
        assert_eq!(
            resolve_tab_favicon(remote, page, true, host.as_ref(), &profile),
            Favicon::Image(downloaded),
            "a live tab shows the icon it downloaded"
        );
        let bare = favicon_of(page, None, None, "ardia.dev");
        assert_eq!(
            resolve_tab_favicon(bare, page, true, host.as_ref(), &profile),
            Favicon::Image(stored),
            "the page icon still stands in before the download"
        );
        assert_eq!(
            resolve_tab_favicon(Favicon::NewTab, "", false, host.as_ref(), &profile),
            Favicon::NewTab
        );
    }

    #[test]
    fn favicon_corners_follow_the_old_app() {
        assert_eq!(favicon_radius(16.), FAVICON_HAIR_RADIUS);
        assert_eq!(favicon_radius(18.), FAVICON_HAIR_RADIUS);
        assert_eq!(favicon_radius(20.), FAVICON_CONTROL_RADIUS);
        assert_eq!(favicon_radius(32.), FAVICON_CONTROL_RADIUS);
    }

    #[test]
    fn near_white_templates_take_the_light_theme_ink() {
        let state = crate::mock::fresh_state();
        let light = crate::look::Look::new(&state, "missing", gpui::WindowAppearance::Light);
        let dark = crate::look::Look::new(&state, "missing", gpui::WindowAppearance::Dark);
        assert_eq!(template_ink(&light.p), Some(ink_rgba(light.p.text)));
        assert_eq!(
            template_ink(&dark.p),
            None,
            "dark themes skip the ink, as in the old app"
        );

        let host = crate::mock::MockUiHost::fresh();
        let profile = ProfileId::default_profile();
        let url = "https://github.githubassets.com/favicons/favicon-dark.png";
        let plain = decode_data_uri(DOT).unwrap();
        let inked = Arc::new(Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]));
        host.set_favicon_image(url, Arc::clone(&plain));
        let asked = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let answer = Arc::clone(&inked);
        host.set_favicon_inker(
            url,
            FaviconInker::new(move |color| {
                seen.lock().push(color);
                Some(Arc::clone(&answer))
            }),
        );
        let remote = favicon_of("https://github.com", Some(url), None, "github.com");
        let resolved = resolve_favicon(remote, host.as_ref(), &profile);
        let Favicon::Template { image, inker } = &resolved else {
            panic!("a white template keeps its inker, got {resolved:?}");
        };
        assert!(Arc::ptr_eq(image, &plain));
        let ink = template_ink(&light.p).unwrap();
        assert!(Arc::ptr_eq(&inker.ink(ink).unwrap(), &inked));
        assert_eq!(asked.lock().as_slice(), &[ink]);

        let other = "https://cdn.example/colour.png";
        host.set_favicon_image(other, Arc::clone(&plain));
        let remote = favicon_of("https://example.com", Some(other), None, "example.com");
        assert_eq!(
            resolve_favicon(remote, host.as_ref(), &profile),
            Favicon::Image(plain),
            "ordinary icons are never inked"
        );
    }

    #[test]
    fn keycap_emoji_icons_draw_as_emoji() {
        for keycap in ["1\u{FE0F}\u{20E3}", "#\u{FE0F}\u{20E3}", "7\u{20E3}"] {
            assert_eq!(
                favicon_of("", None, Some(keycap), ""),
                Favicon::Emoji(keycap.into()),
                "a keycap emoji starts with an ASCII digit or sign and is still an emoji"
            );
        }
        assert_eq!(favicon_of("", None, Some("1"), ""), Favicon::NewTab);
    }

    #[test]
    fn new_tab_mark_renders_as_a_tinted_png_mask() {
        let image = crate::primitives::symbol_glyphs::tinted_png_image(
            new_tab_mark_png(),
            gpui::hsla(0.0, 0.0, 1.0, 1.0),
        )
        .expect("new tab mark PNG decodes");
        let bytes = image.as_bytes(0).expect("frame bytes");
        assert!(bytes.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
    }
}
