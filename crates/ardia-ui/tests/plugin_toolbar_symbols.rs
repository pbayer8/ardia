use std::sync::{Arc, OnceLock};

use ardia_state::persistence::session::SessionData;
use ardia_state::{TabId, WindowId};
use ardia_ui::look::Look;
use ardia_ui::plugins::model::{
    Anchor, PluginHost, PluginNode, PluginPageState, PluginPopover, SidePanelState,
    SidebarViewEntry, SurfaceMount, ToolbarEntry,
};
use ardia_ui::plugins::toolbar_items::{
    ToolbarPlace, ToolbarPosition, shown_anchor, toolbar_items,
};
use ardia_ui::primitives::symbol_glyphs::{SymbolMask, SymbolRaster, set_symbol_renderer};
use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, px};
use parking_lot::Mutex;

fn recorded() -> &'static Mutex<Vec<String>> {
    static NAMES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    NAMES.get_or_init(|| Mutex::new(Vec::new()))
}

fn record_symbol(raster: &SymbolRaster<'_>, _fit: f32) -> Option<SymbolMask> {
    recorded().lock().push(raster.name.to_owned());
    Some(SymbolMask {
        pixels_wide: 2,
        pixels_high: 2,
        alpha: vec![255; 4],
        width: raster.point_size,
        height: raster.point_size,
        ink_offset: (0.0, 0.0),
    })
}

struct ToolbarHost(&'static str);

impl PluginHost for ToolbarHost {
    fn window_eligible(&self, _: &WindowId) -> bool {
        true
    }

    fn surface_tree(&self, _: &str, _: &str) -> Option<PluginNode> {
        None
    }

    fn mount_surface(&self, _: SurfaceMount) {}

    fn unmount_surface(&self, _: &str, _: &str, _: &WindowId) {}

    fn fire(
        &self,
        _: &str,
        _: &str,
        _: &WindowId,
        _: &str,
        _: Vec<serde_json::Value>,
        _: bool,
    ) -> bool {
        false
    }

    fn open_url(&self, _: &WindowId, _: &str) {}

    fn has_plugin(&self, name: &str) -> bool {
        name == "notes"
    }

    fn toolbar_items(&self) -> Vec<ToolbarEntry> {
        vec![ToolbarEntry {
            key: "notes:send".into(),
            plugin: "notes".into(),
            id: "send".into(),
            title: "Send".into(),
            icon: Some(self.0.into()),
            tooltip: None,
            state: Default::default(),
        }]
    }

    fn popover(&self, _: &WindowId) -> Option<PluginPopover> {
        None
    }

    fn close_popover(&self, _: &WindowId) {}

    fn run_toolbar_item(&self, _: &WindowId, _: &str, _: &str, _: Anchor) {}

    fn side_panel(&self, _: &WindowId) -> SidePanelState {
        SidePanelState::default()
    }

    fn sidebar_views(&self) -> Vec<SidebarViewEntry> {
        Vec::new()
    }

    fn page(&self, _: &TabId, _: &str) -> Option<PluginPageState> {
        None
    }
}

struct ToolbarStripView {
    plugins: Arc<dyn PluginHost>,
    window: WindowId,
    position: Option<ToolbarPosition>,
}

impl Render for ToolbarStripView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let state =
            ardia_state::BrowserState::from_session(SessionData::fresh(Default::default()), 0);
        let p = Look::new(&state, "missing", gpui::WindowAppearance::Light).p;
        let place = ToolbarPlace {
            position: self.position,
            button: 28.0,
            button_radius: 7.0,
            pill: p.toolbar_hover,
            ink: p.icon,
        };
        div()
            .relative()
            .w(px(400.0))
            .h(px(64.0))
            .pl(px(18.0))
            .children(toolbar_items(&self.plugins, &self.window, &place, &p).map(|(row, _)| row))
    }
}

#[gpui::test]
fn rendering_a_plugin_toolbar_item_requests_its_sf_symbol_name(cx: &mut TestAppContext) {
    set_symbol_renderer(record_symbol);
    let position = ToolbarPosition {
        top: 8.0,
        right: 8.0,
        viewport_width: 400.0,
        top_offset: 0.0,
    };
    for (window, position, symbol, x) in [
        ("toolbar", Some(position), "paperplane", 364.0),
        ("sidebar", None, "building.2", 18.0),
    ] {
        recorded().lock().clear();
        let plugins: Arc<dyn PluginHost> = Arc::new(ToolbarHost(symbol));
        let window = WindowId::new(window);
        let (_, visual) = cx.add_window_view(|_, _| ToolbarStripView {
            plugins,
            window: window.clone(),
            position,
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let names = recorded().lock().clone();
        assert!(
            names.iter().any(|name| name == symbol),
            "expected toolbar render to request SF Symbol `{symbol}`, saw: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name == "puzzlepiece.extension"),
            "expected toolbar render to preserve `{symbol}`, saw: {names:?}"
        );
        assert_eq!(shown_anchor(&window, "notes", "send").unwrap().x, x);
    }
}
