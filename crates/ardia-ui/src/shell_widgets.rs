use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ardia_shell::{
    CompiledStyle, NativeWidget, NativeWidgetRegistry, WidgetContext, WidgetEmitter,
};
use ardia_state::TabId;
use ardia_state::docks::DockEdge;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use serde_json::json;

use crate::chrome_slots::{SlotId, native_slot};
use crate::plugins::markdown::{Block, Span, parse_markdown};
use crate::primitives::text_input::{InputEvent, InputStyle, TextInput};
use crate::primitives::virtual_list::{self, VirtualItem};
use crate::window::viewports::tab_viewport;

pub const MAX_MARKDOWN_BYTES: usize = 256 * 1024;
pub const MAX_LIST_ITEMS: usize = 100_000;
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

pub const MAX_WEBVIEW_URL_BYTES: usize = 8 * 1024;
pub const MAX_WEBVIEW_ORIGINS: usize = 64;

pub type WebViewProvider =
    Rc<dyn Fn(&str, Option<&str>, &mut Window, &mut App) -> Option<AnyElement>>;

thread_local! {
    static WEBVIEWS: RefCell<Option<WebViewProvider>> = const { RefCell::new(None) };
}

pub fn set_webview_provider(provider: Option<WebViewProvider>) {
    let guarded = provider.map(|provider| -> WebViewProvider {
        Rc::new(move |id, url, window, app| {
            if url.is_some_and(|url| !safe_webview_url(url)) {
                ardia_telemetry::counts::count("shell_webview_urls_refused");
                return None;
            }
            provider(id, url, window, app)
        })
    });
    WEBVIEWS.with_borrow_mut(|slot| *slot = guarded);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebOrigin {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
}

fn split_url(url: &str) -> Option<(String, &str)> {
    if url.len() > MAX_WEBVIEW_URL_BYTES || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let (scheme, rest) = url.split_once(':')?;
    if scheme.is_empty()
        || !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    Some((scheme.to_ascii_lowercase(), rest))
}

pub fn web_origin(url: &str) -> Option<WebOrigin> {
    let (scheme, rest) = split_url(url)?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.strip_prefix("//")?;
    let end = authority.find(['/', '?', '#']).unwrap_or(authority.len());
    let authority = &authority[..end];
    if authority.is_empty() || authority.contains(['@', '\\', '%']) {
        return None;
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(bracketed) => {
            let (inside, after) = bracketed.split_once(']')?;
            let port = match after {
                "" => None,
                tail => Some(tail.strip_prefix(':')?.parse::<u16>().ok()?),
            };
            (&authority[..inside.len() + 2], port)
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port.parse::<u16>().ok()?)),
            None => (authority, None),
        },
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty()
        || host.len() > 253
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':' | '_'))
    {
        return None;
    }
    Some(WebOrigin { scheme, host, port })
}

pub fn safe_webview_url(url: &str) -> bool {
    match split_url(url) {
        Some((scheme, rest)) => match scheme.as_str() {
            "http" | "https" => web_origin(url).is_some(),
            "about" => rest == "blank",
            _ => false,
        },
        None => false,
    }
}

fn origin_pattern(pattern: &str) -> Option<(String, String, Option<u16>, bool)> {
    let wildcard = pattern.contains("://*.");
    let concrete = pattern.replacen("://*.", "://", 1);
    let origin = web_origin(&concrete)?;
    let path = concrete.splitn(4, '/').nth(3).unwrap_or("");
    if !path.is_empty() {
        return None;
    }
    Some((origin.scheme, origin.host, origin.port, wildcard))
}

pub fn valid_origin_pattern(pattern: &str) -> bool {
    origin_pattern(pattern).is_some()
}

pub fn webview_url_allowed(url: &str, origins: &[String]) -> bool {
    if !safe_webview_url(url) {
        return false;
    }
    let Some(origin) = web_origin(url) else {
        return url == "about:blank";
    };
    origins.iter().take(MAX_WEBVIEW_ORIGINS).any(|pattern| {
        let Some((scheme, host, port, wildcard)) = origin_pattern(pattern) else {
            return false;
        };
        let host_matches = if wildcard {
            origin
                .host
                .strip_suffix(host.as_str())
                .is_some_and(|prefix| prefix.ends_with('.') && prefix.len() > 1)
        } else {
            origin.host == host
        };
        scheme == origin.scheme && host_matches && port == origin.port
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WidgetPolicy {
    pub tab_viewport: bool,
    pub webview_origins: Vec<String>,
}

fn color(cx: &WidgetContext<'_>, name: &str, fallback: Hsla) -> Hsla {
    cx.palette.get(name).unwrap_or(fallback)
}

fn styled<E: Styled>(mut element: E, style: Option<&CompiledStyle>) -> E {
    if let Some(style) = style {
        element.style().refine(&style.base);
    }
    element
}

fn slot_style(style: Option<&CompiledStyle>) -> gpui::StyleRefinement {
    let mut base = gpui::StyleRefinement::default();
    base.size.width = Some(gpui::relative(1.0).into());
    base.size.height = Some(gpui::relative(1.0).into());
    if let Some(style) = style {
        base.refine(&style.base);
    }
    base
}

fn finite(value: Option<f64>, low: f32, high: f32, fallback: f32) -> f32 {
    value.map_or(fallback, |value| (value as f32).clamp(low, high))
}

pub struct NativeSlotWidget;

impl NativeWidget for NativeSlotWidget {
    fn props_type(&self) -> &str {
        "{ name?: string }"
    }

    fn doc(&self) -> Option<&str> {
        Some(
            "Embeds an Ardia chrome slot by name, or with no name the default element a wrap or replace contribution received.",
        )
    }

    fn render(&self, cx: WidgetContext<'_>, _: &mut Window, _: &mut App) -> AnyElement {
        let name = cx
            .prop_str("name")
            .filter(|name| !name.is_empty() && name.len() <= 128)
            .map(|name| SharedString::from(name.to_owned()));
        native_slot(name)
            .styled(slot_style(cx.style))
            .into_any_element()
    }
}

struct SlotContent(SlotId);

impl NativeWidget for SlotContent {
    fn render(&self, cx: WidgetContext<'_>, _: &mut Window, _: &mut App) -> AnyElement {
        native_slot(Some(self.0.as_str().into()))
            .styled(slot_style(cx.style))
            .into_any_element()
    }
}

pub struct TabViewportWidget {
    pub allowed: bool,
}

impl NativeWidget for TabViewportWidget {
    fn props_type(&self) -> &str {
        "{ tabId: string; radius?: number }"
    }

    fn doc(&self) -> Option<&str> {
        Some(
            "Shows a live browser tab. The first viewport of a tab in a frame gets its page; later ones show a placeholder.",
        )
    }

    fn render(&self, cx: WidgetContext<'_>, _: &mut Window, _: &mut App) -> AnyElement {
        if !self.allowed {
            ardia_telemetry::counts::count("shell_tab_viewports_refused");
            return styled(
                div().debug_selector(|| "tab-viewport-refused".to_owned()),
                cx.style,
            )
            .into_any_element();
        }
        let Some(tab) = cx
            .prop_str("tabId")
            .filter(|tab| !tab.is_empty() && tab.len() <= 256)
        else {
            return styled(div(), cx.style).into_any_element();
        };
        let radius = finite(cx.prop_f64("radius"), 0.0, 64.0, 0.0);
        styled(div().relative(), cx.style)
            .child(tab_viewport(TabId::new(tab)).radius(radius))
            .into_any_element()
    }
}

pub struct DockAreaWidget;

impl NativeWidget for DockAreaWidget {
    fn props_type(&self) -> &str {
        "{ edge: \"left\" | \"right\" | \"top\" | \"bottom\" }"
    }

    fn doc(&self) -> Option<&str> {
        Some(
            "Places one of the window's dock rails, with its panel tabs and splitter, inside a replaced window.root.",
        )
    }

    fn render(&self, cx: WidgetContext<'_>, _: &mut Window, _: &mut App) -> AnyElement {
        match cx.prop_str("edge").and_then(DockEdge::parse) {
            Some(edge) => native_slot(Some(SlotId::dock(edge).as_str().into()))
                .styled(slot_style(cx.style))
                .into_any_element(),
            None => styled(div(), cx.style).into_any_element(),
        }
    }
}

pub struct LiquidGlassWidget;

impl NativeWidget for LiquidGlassWidget {
    fn props_type(&self) -> &str {
        "{ radius?: number; tint?: number }"
    }

    fn doc(&self) -> Option<&str> {
        Some(
            "A translucent glass surface that fills its parent; put it first so content draws above it.",
        )
    }

    fn render(&self, cx: WidgetContext<'_>, window: &mut Window, _: &mut App) -> AnyElement {
        let radius = finite(cx.prop_f64("radius"), 0.0, 64.0, 12.0);
        let tint = finite(cx.prop_f64("tint"), 0.0, 1.0, 0.55);
        let surface = color(&cx, "surface", gpui::black());
        let channels = gpui::Rgba::from(surface);
        let fill = ardia_theme::RgbaColor::new(channels.r, channels.g, channels.b, tint);
        let glass = crate::primitives::glass::widget_glass(
            fill,
            surface.l < 0.5,
            radius,
            window.liquid_glass_available(),
        );
        styled(glass.debug_selector(|| "liquid-glass".to_owned()), cx.style).into_any_element()
    }
}

#[derive(Default)]
struct EchoGuard {
    sent: u64,
    answered: u64,
    last_value: Option<String>,
}

impl EchoGuard {
    fn posted(&mut self, seq: u64) {
        self.sent = self.sent.max(seq);
    }

    fn resolve(
        &mut self,
        value: Option<&str>,
        seen: u64,
        text: &str,
        focused: bool,
    ) -> Option<String> {
        let value = value?;
        if seen < self.sent {
            return None;
        }
        let answer = self.answered < self.sent;
        self.answered = self.sent;
        let changed = self.last_value.as_deref() != Some(value);
        self.last_value = Some(value.to_owned());
        (value != text && (answer || changed || !focused)).then(|| value.to_owned())
    }
}

struct ShellInput {
    input: Entity<TextInput>,
    placeholder: SharedString,
    echoes: EchoGuard,
    emitter: Option<WidgetEmitter>,
    _events: Subscription,
}

impl ShellInput {
    fn new(placeholder: SharedString, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new(placeholder.clone(), cx);
            input.set_verbatim_placeholder(true);
            input
        });
        let events = cx.subscribe(
            &input,
            |shell: &mut ShellInput, input, event: &InputEvent, cx| {
                let name = match event {
                    InputEvent::Changed { .. } => "change",
                    InputEvent::Submit(_) => "submit",
                    _ => return,
                };
                let text = clip(input.read(cx).text(), MAX_INPUT_BYTES);
                if let Some(seq) = shell
                    .emitter
                    .as_ref()
                    .and_then(|emitter| emitter.emit_seq(name, &json!(text)))
                {
                    shell.echoes.posted(seq);
                }
            },
        );
        ShellInput {
            input,
            placeholder,
            echoes: EchoGuard::default(),
            emitter: None,
            _events: events,
        }
    }
}

fn clip(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub struct TextInputWidget;

impl NativeWidget for TextInputWidget {
    fn props_type(&self) -> &str {
        "{ value?: string; placeholder?: string }"
    }

    fn events(&self) -> &[(&'static str, &'static str)] {
        &[("change", "string"), ("submit", "string")]
    }

    fn doc(&self) -> Option<&str> {
        Some("Ardia's native single-line text field with IME, undo and selection.")
    }

    fn render(&self, cx: WidgetContext<'_>, window: &mut Window, app: &mut App) -> AnyElement {
        let placeholder =
            SharedString::from(clip(cx.prop_str("placeholder").unwrap_or(""), 512).to_owned());
        let value = cx
            .prop_str("value")
            .map(|value| clip(value, MAX_INPUT_BYTES).to_owned());
        let text = color(&cx, "foreground", gpui::white());
        let muted = color(&cx, "muted", text.opacity(0.55));
        let accent = color(&cx, "accent", gpui::blue());
        let border = color(&cx, "border", text.opacity(0.2));
        let state = {
            let placeholder = placeholder.clone();
            window.use_keyed_state(cx.id.clone(), app, move |_, cx| {
                ShellInput::new(placeholder, cx)
            })
        };
        let emitter = cx.emitter.clone();
        let seen = emitter.event_seq();
        let input = state.read(app).input.clone();
        let focused = input.read(app).is_focused(window);
        let current = input.read(app).text().to_owned();
        let (stale, apply) = state.update(app, |shell, _| {
            shell.emitter = Some(emitter);
            let stale = shell.placeholder != placeholder;
            shell.placeholder = placeholder.clone();
            let apply = shell
                .echoes
                .resolve(value.as_deref(), seen, &current, focused);
            (stale, apply)
        });
        input.update(app, |input, icx| {
            if stale {
                input.set_placeholder(placeholder.clone(), icx);
            }
            input.set_style(
                InputStyle {
                    text,
                    placeholder: muted,
                    caret: accent,
                    selection: accent.opacity(0.35),
                    ..InputStyle::default()
                },
                icx,
            );
            if let Some(value) = apply {
                input.set_text(value, false, icx);
            }
        });
        styled(
            div()
                .debug_selector(|| "shell-text-input".to_owned())
                .flex()
                .items_center()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(border),
            cx.style,
        )
        .child(input)
        .into_any_element()
    }
}

pub struct VirtualListWidget;

struct ListMemory {
    key: SharedString,
}

impl Drop for ListMemory {
    fn drop(&mut self) {
        virtual_list::forget(&self.key);
    }
}

impl NativeWidget for VirtualListWidget {
    fn props_type(&self) -> &str {
        "{ items: string[]; rowHeight?: number; selected?: number }"
    }

    fn events(&self) -> &[(&'static str, &'static str)] {
        &[("select", "number")]
    }

    fn doc(&self) -> Option<&str> {
        Some("A virtualised list that only lays out the rows in view, for up to 100,000 items.")
    }

    fn render(&self, cx: WidgetContext<'_>, window: &mut Window, app: &mut App) -> AnyElement {
        let items: Arc<Vec<SharedString>> = Arc::new(
            cx.props
                .get("items")
                .and_then(|items| items.as_array())
                .map(|items| {
                    items
                        .iter()
                        .take(MAX_LIST_ITEMS)
                        .map(|item| match item {
                            serde_json::Value::String(text) => {
                                SharedString::from(clip(text, 1024).to_owned())
                            }
                            other => SharedString::from(clip(&other.to_string(), 1024).to_owned()),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        );
        let row = finite(cx.prop_f64("rowHeight"), 12.0, 400.0, 28.0);
        let selected = cx
            .prop_f64("selected")
            .filter(|value| *value >= 0.0)
            .map(|value| value as usize);
        let text = color(&cx, "foreground", gpui::white());
        let hover = color(&cx, "surface-hover", text.opacity(0.08));
        let chosen = color(&cx, "accent", gpui::blue()).opacity(0.25);
        let emitter = cx.emitter.clone();
        let revision = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            items.hash(&mut hasher);
            row.to_bits().hash(&mut hasher);
            hasher.finish()
        };
        let key = window
            .use_keyed_state(cx.id.clone(), app, |_, cx| ListMemory {
                key: SharedString::from(format!("shell-list:{}", cx.entity_id())),
            })
            .read(app)
            .key
            .clone();
        let handle = virtual_list::scroll_handle(key.clone());
        let list = virtual_list::virtual_list(key.clone(), &handle)
            .items_with(revision, items.len(), |index| {
                VirtualItem::new(SharedString::from(index.to_string()), row)
            })
            .render(|index, _| {
                let emitter = emitter.clone();
                div()
                    .id(index)
                    .h(px(row))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .text_color(text)
                    .when(selected == Some(index), |row| row.bg(chosen))
                    .hover(move |style| style.bg(hover))
                    .child(items[index].clone())
                    .on_click(move |_, _, _| {
                        emitter.emit("select", &json!(index));
                    })
                    .into_any_element()
            });
        styled(
            div()
                .id(key)
                .debug_selector(|| "shell-virtual-list".to_owned())
                .overflow_y_scroll()
                .track_scroll(&handle),
            cx.style,
        )
        .child(list)
        .into_any_element()
    }
}

pub struct MarkdownWidget;

fn spans_text(spans: &[Span]) -> SharedString {
    let mut out = String::new();
    for span in spans {
        out.push_str(&span.text);
    }
    SharedString::from(out)
}

fn block(block: &Block, text: Hsla, muted: Hsla, code: Hsla, depth: usize) -> AnyElement {
    match block {
        Block::Heading { level, spans } => div()
            .text_size(px(match level {
                1 => 20.0,
                2 => 17.0,
                3 => 15.0,
                _ => 13.0,
            }))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(text)
            .child(spans_text(spans))
            .into_any_element(),
        Block::Paragraph(spans) => div()
            .text_size(px(13.0))
            .text_color(text)
            .child(spans_text(spans))
            .into_any_element(),
        Block::Code { text: body, .. } => div()
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(code)
            .text_size(px(12.0))
            .font_family("Menlo")
            .text_color(text)
            .child(SharedString::from(body.clone()))
            .into_any_element(),
        Block::List { ordered, items } => div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(items.iter().enumerate().map(|(index, item)| {
                let marker = if *ordered {
                    format!("{}.", index + 1)
                } else {
                    item.marker.clone()
                };
                div()
                    .flex()
                    .gap(px(6.0))
                    .pl(px(12.0 * item.depth as f32))
                    .text_size(px(13.0))
                    .text_color(text)
                    .child(div().text_color(muted).child(SharedString::from(marker)))
                    .child(spans_text(&item.spans))
            }))
            .into_any_element(),
        Block::Quote(blocks) if depth < 4 => div()
            .pl(px(10.0))
            .border_l_2()
            .border_color(muted)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(
                blocks
                    .iter()
                    .map(|inner| self::block(inner, text, muted, code, depth + 1)),
            )
            .into_any_element(),
        Block::Quote(_) => div().into_any_element(),
        Block::Rule => div().h(px(1.0)).bg(muted).into_any_element(),
    }
}

impl NativeWidget for MarkdownWidget {
    fn props_type(&self) -> &str {
        "{ source: string }"
    }

    fn doc(&self) -> Option<&str> {
        Some("Renders markdown with Ardia's markdown parser.")
    }

    fn render(&self, cx: WidgetContext<'_>, _: &mut Window, _: &mut App) -> AnyElement {
        let source = clip(cx.prop_str("source").unwrap_or(""), MAX_MARKDOWN_BYTES);
        let text = color(&cx, "foreground", gpui::white());
        let muted = color(&cx, "muted", text.opacity(0.55));
        let code = color(&cx, "surface-hover", text.opacity(0.08));
        let blocks = parse_markdown(source);
        styled(
            div()
                .debug_selector(|| "shell-markdown".to_owned())
                .flex()
                .flex_col()
                .gap(px(8.0)),
            cx.style,
        )
        .children(blocks.iter().map(|item| block(item, text, muted, code, 0)))
        .into_any_element()
    }
}

pub struct WebViewWidget {
    pub origins: Option<Arc<[String]>>,
}

impl NativeWidget for WebViewWidget {
    fn props_type(&self) -> &str {
        "{ id: string; url?: string }"
    }

    fn doc(&self) -> Option<&str> {
        Some(
            "Hosts a plugin web view supplied by the plugin runtime; it stays empty until one is attached.",
        )
    }

    fn render(&self, cx: WidgetContext<'_>, window: &mut Window, app: &mut App) -> AnyElement {
        let id = cx
            .prop_str("id")
            .filter(|id| !id.is_empty() && id.len() <= 128);
        let url = cx.prop_str("url");
        let permitted = match (&self.origins, url) {
            (_, Some(url)) if !safe_webview_url(url) => false,
            (Some(origins), Some(url)) => webview_url_allowed(url, origins),
            (Some(_), None) => false,
            (None, _) => true,
        };
        if !permitted {
            ardia_telemetry::counts::count("shell_webview_urls_refused");
        }
        let provided = id.filter(|_| permitted).and_then(|id| {
            let provider = WEBVIEWS.with_borrow(Clone::clone)?;
            provider(id, url, window, app)
        });
        styled(
            div()
                .debug_selector(|| "shell-webview".to_owned())
                .relative(),
            cx.style,
        )
        .children(provided)
        .into_any_element()
    }
}

pub fn register_ardia_widgets(registry: &mut NativeWidgetRegistry) -> Result<(), String> {
    register_widgets(
        registry,
        TabViewportWidget { allowed: true },
        WebViewWidget { origins: None },
    )
}

pub fn register_plugin_widgets(
    registry: &mut NativeWidgetRegistry,
    policy: &WidgetPolicy,
) -> Result<(), String> {
    let origins: Vec<String> = policy
        .webview_origins
        .iter()
        .filter(|origin| valid_origin_pattern(origin))
        .take(MAX_WEBVIEW_ORIGINS)
        .cloned()
        .collect();
    register_widgets(
        registry,
        TabViewportWidget {
            allowed: policy.tab_viewport,
        },
        WebViewWidget {
            origins: Some(origins.into()),
        },
    )
}

pub fn plugin_widgets(policy: &WidgetPolicy) -> NativeWidgetRegistry {
    let mut registry = NativeWidgetRegistry::new();
    if let Err(error) = register_plugin_widgets(&mut registry, policy) {
        log::error!(target: "ardia_ui::shell_widgets", "could not register plugin widgets: {error}");
    }
    registry
}

pub fn shell_palette(p: &crate::look::Palette) -> ardia_shell::ThemePalette {
    let mut palette = ardia_shell::ThemePalette::empty();
    for (name, color) in [
        ("background", p.card),
        ("surface", p.panel),
        ("surface-hover", p.row_hover),
        ("elevated", p.popover_fill),
        ("foreground", p.text),
        ("muted", p.text_secondary),
        ("accent", p.accent),
        ("accent-foreground", p.on_accent),
        ("border", p.divider),
        ("subtle", p.group_fill),
        ("danger", p.destructive),
        ("warning", p.warning),
        ("success", p.success),
    ] {
        palette.set(name, color);
    }
    palette
}

fn register_widgets(
    registry: &mut NativeWidgetRegistry,
    viewport: TabViewportWidget,
    webview: WebViewWidget,
) -> Result<(), String> {
    registry.register("NativeSlot", Arc::new(NativeSlotWidget))?;
    registry.register("TabViewport", Arc::new(viewport))?;
    registry.register("DockArea", Arc::new(DockAreaWidget))?;
    registry.register("LiquidGlass", Arc::new(LiquidGlassWidget))?;
    registry.register("TextInput", Arc::new(TextInputWidget))?;
    registry.register("VirtualList", Arc::new(VirtualListWidget))?;
    registry.register("Markdown", Arc::new(MarkdownWidget))?;
    registry.register("WebView", Arc::new(webview))?;
    for slot in SlotId::ALL {
        registry.register_slot(slot.as_str(), Arc::new(SlotContent(*slot)))?;
    }
    Ok(())
}

pub fn ardia_widgets() -> NativeWidgetRegistry {
    let mut registry = NativeWidgetRegistry::new();
    if let Err(error) = register_ardia_widgets(&mut registry) {
        log::error!(target: "ardia_ui::shell_widgets", "could not register Ardia widgets: {error}");
    }
    registry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_standard_widget_is_registered_once_and_typed() {
        let registry = ardia_widgets();
        let names: Vec<&str> = registry.names().collect();
        for widget in ardia_shell::STANDARD_WIDGETS {
            assert!(names.contains(widget), "{widget} is missing");
        }
        assert_eq!(registry.slot_names().count(), SlotId::ALL.len());
        let mut again = registry.clone();
        assert!(register_ardia_widgets(&mut again).is_err());
    }

    #[test]
    fn a_snapshot_from_before_the_worker_saw_the_latest_keystroke_never_overwrites_it() {
        let mut guard = EchoGuard::default();
        assert_eq!(guard.resolve(Some(""), 0, "", true), None);
        guard.posted(1);
        guard.posted(2);
        assert_eq!(
            guard.resolve(Some("a"), 1, "ab", true),
            None,
            "a snapshot rendered before the worker saw ab never touches the field"
        );
        assert_eq!(
            guard.resolve(Some("ab"), 2, "ab", true),
            None,
            "the echo of the latest keystroke matches the field"
        );
        assert_eq!(
            guard.resolve(Some("ab"), 2, "ab", true),
            None,
            "a redraw of the same answer is a no-op"
        );
        assert_eq!(
            guard.resolve(Some("AB"), 2, "ab", true),
            Some("AB".to_owned()),
            "a value the user never typed is an external update and applies while focused"
        );
        guard.posted(3);
        assert_eq!(
            guard.resolve(Some("AB"), 2, "ABc", true),
            None,
            "a redraw from before the worker saw ABc keeps the newer typing"
        );
        assert_eq!(guard.resolve(Some("ABc"), 3, "ABc", true), None);
        assert_eq!(
            guard.resolve(Some("ABc"), 3, "ABcd", false),
            Some("ABc".to_owned()),
            "an unfocused field follows its value once the worker caught up"
        );
    }

    #[test]
    fn a_submit_reset_applies_even_when_the_value_never_visibly_changed() {
        let mut guard = EchoGuard::default();
        assert_eq!(guard.resolve(Some(""), 0, "", true), None);
        guard.posted(1);
        guard.posted(2);
        guard.posted(3);
        assert_eq!(
            guard.resolve(Some(""), 2, "hi", true),
            None,
            "nothing is reset until the worker answers the submit"
        );
        assert_eq!(
            guard.resolve(Some(""), 3, "hi", true),
            Some(String::new()),
            "the edits and submit coalesced into one snapshot whose value is still empty"
        );
        assert_eq!(
            guard.resolve(Some(""), 3, "x", true),
            None,
            "a later redraw of the same answer never wipes text typed before its event is posted"
        );
        guard.posted(4);
        assert_eq!(guard.resolve(Some("x"), 4, "x", true), None);
        guard.posted(5);
        assert_eq!(
            guard.resolve(Some(""), 5, "x", true),
            Some(String::new()),
            "a reset that changes the value applies too"
        );
        assert_eq!(
            guard.resolve(Some("external"), 5, "", true),
            Some("external".to_owned()),
            "an external update still applies after a submit reset"
        );
    }

    #[test]
    fn a_rejected_keystroke_is_undone_even_when_the_value_did_not_change() {
        let mut guard = EchoGuard::default();
        assert_eq!(guard.resolve(Some("A"), 0, "A", true), None);
        guard.posted(1);
        assert_eq!(
            guard.resolve(Some("A"), 1, "Ab", true),
            Some("A".to_owned()),
            "the answer to the latest keystroke applies even when it equals the previous value"
        );
        guard.posted(2);
        assert_eq!(
            guard.resolve(Some("A"), 1, "Ac", true),
            None,
            "a redraw from before the worker saw the keystroke keeps the typing"
        );
        assert_eq!(
            guard.resolve(Some("AC"), 2, "Ac", true),
            Some("AC".to_owned()),
            "a normalized answer replaces the typed text"
        );
    }

    #[test]
    fn clipping_keeps_characters_whole() {
        assert_eq!(clip("héllo", 2), "h");
        assert_eq!(clip("abc", 8), "abc");
    }

    #[test]
    fn webview_urls_refuse_dangerous_schemes() {
        for bad in [
            "file:///etc/passwd",
            "ardia://settings",
            "javascript:alert(1)",
            "data:text/html,<script>",
            "blob:https://example.com/x",
            "about:config",
            "chrome://settings",
            "https://user@example.com/",
            "https://exa mple.com/",
            "",
        ] {
            assert!(!safe_webview_url(bad), "{bad}");
        }
        for good in [
            "https://example.com/",
            "http://localhost:3000/app",
            "about:blank",
            "https://[::1]:8443/",
            "HTTPS://Example.COM/path?q#f",
        ] {
            assert!(safe_webview_url(good), "{good}");
        }
    }

    #[test]
    fn webview_urls_must_match_an_approved_origin() {
        let origins = vec![
            "https://example.com".to_owned(),
            "https://*.opencode.ai".to_owned(),
            "http://localhost:3000".to_owned(),
        ];
        assert!(webview_url_allowed("https://example.com/a", &origins));
        assert!(webview_url_allowed("https://api.opencode.ai/x", &origins));
        assert!(webview_url_allowed("http://localhost:3000/", &origins));
        assert!(!webview_url_allowed("https://opencode.ai/", &origins));
        assert!(!webview_url_allowed(
            "https://evil.com/?https://example.com",
            &origins
        ));
        assert!(!webview_url_allowed(
            "https://example.com.evil.com/",
            &origins
        ));
        assert!(!webview_url_allowed("http://example.com/", &origins));
        assert!(!webview_url_allowed("http://localhost:3001/", &origins));
        assert!(!webview_url_allowed("javascript:alert(1)", &origins));
        assert!(!webview_url_allowed("https://example.com/", &[]));
        assert!(valid_origin_pattern("https://*.example.com"));
        assert!(!valid_origin_pattern("https://example.com/path"));
        assert!(!valid_origin_pattern("file:///"));
    }

    #[test]
    fn plugin_widgets_follow_the_policy() {
        let closed = plugin_widgets(&WidgetPolicy::default());
        let open = plugin_widgets(&WidgetPolicy {
            tab_viewport: true,
            webview_origins: vec!["https://example.com".into(), "javascript:x".into()],
        });
        for registry in [&closed, &open] {
            for widget in ardia_shell::STANDARD_WIDGETS {
                assert!(registry.get(widget).is_some(), "{widget}");
            }
        }
    }
}
