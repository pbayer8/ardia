use std::sync::Arc;

use ardia_state::actions::ProfilePatch;
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_state::{Action, ProfileId};
use gpui::{
    AppContext as _, Bounds, Rgba, TestAppContext, VisualTestContext, WindowBackgroundAppearance,
    WindowHandle, point, px,
};

use super::support::Browser;
use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::MockUiHost;
use crate::settings::SettingsWindowView;
use crate::window::backdrop::BackdropDriver;
use crate::window::backdrop_fallback::FallbackBackdrop;
use crate::{OpenWindowTarget, UiHost, open_little_ardia_window, open_settings_window};

const GREEN: Rgba = Rgba {
    r: 0.239,
    g: 0.741,
    b: 0.471,
    a: 1.0,
};

fn green_space(host: &MockUiHost, appearance: &str) {
    host.dispatch(Action::UpdateSettings {
        patch: SettingsPatch::new()
            .set("appearance", appearance)
            .set("spacesFollowAppearance", false),
        from_sync: false,
    });
    let green = serde_json::json!({"a": 1, "r": GREEN.r, "g": GREEN.g, "b": GREEN.b});
    let theme: Arc<ardia_theme::ProfileTheme> = Arc::new(
        serde_json::from_value(serde_json::json!({
            "angle": 135, "grain": 0, "intensity": 1, "mode": appearance, "texture": "grain", "translucency": 0,
            "stops": [
                {"color": green, "x": 0.3, "y": 0.3},
                {"color": green, "x": 0.7, "y": 0.7}
            ]
        }))
        .expect("a profile theme"),
    );
    let profiles: Vec<ProfileId> = host.store().snapshot().profile_order.to_vec();
    for profile in profiles {
        host.dispatch(Action::UpdateProfile {
            profile,
            patch: ProfilePatch {
                theme: Some(Some(Arc::clone(&theme))),
                ..Default::default()
            },
        });
    }
}

fn appearance(host: &MockUiHost, appearance: &str) {
    host.dispatch(Action::UpdateSettings {
        patch: SettingsPatch::new()
            .set("appearance", appearance)
            .set("spacesFollowAppearance", false),
        from_sync: false,
    });
}

fn draw<V: 'static + gpui::Render>(handle: WindowHandle<V>, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .expect("the window is open");
    cx.run_until_parked();
}

struct Painted {
    backdrop: Option<FallbackBackdrop>,
    image: Option<Arc<gpui::RenderImage>>,
    lowest: Option<(Bounds<gpui::ScaledPixels>, bool)>,
    images: Vec<Bounds<gpui::ScaledPixels>>,
    frame: Bounds<gpui::Pixels>,
    scale: f32,
}

fn painted<V: 'static + gpui::Render>(
    handle: WindowHandle<V>,
    cx: &mut TestAppContext,
    driver: fn(&V) -> &BackdropDriver,
) -> Painted {
    draw(handle, cx);
    handle
        .update(cx, |view, window, _| {
            let driver = driver(view);
            let scene = window.rendered_scene().flatten_groups();
            let lowest = scene
                .quads
                .iter()
                .map(|quad| (quad.order, quad.bounds, false))
                .chain(
                    scene
                        .polychrome_sprites
                        .iter()
                        .map(|sprite| (sprite.order, sprite.bounds, true)),
                )
                .min_by_key(|(order, _, _)| *order)
                .map(|(_, bounds, image)| (bounds, image));
            Painted {
                backdrop: driver.fallback_backdrop(window),
                image: driver.fallback_image().cloned(),
                lowest,
                images: scene
                    .polychrome_sprites
                    .iter()
                    .map(|sprite| sprite.bounds)
                    .collect(),
                frame: Bounds::new(point(px(0.0), px(0.0)), window.viewport_size()),
                scale: window.scale_factor(),
            }
        })
        .expect("the window is open")
}

fn near(a: Bounds<gpui::ScaledPixels>, b: Bounds<gpui::ScaledPixels>) -> bool {
    [
        (a.origin.x.0, b.origin.x.0),
        (a.origin.y.0, b.origin.y.0),
        (a.size.width.0, b.size.width.0),
        (a.size.height.0, b.size.height.0),
    ]
    .iter()
    .all(|(x, y)| (x - y).abs() < 1.5)
}

fn frame_size(painted: &Painted) -> [f32; 2] {
    [
        f32::from(painted.frame.size.width).round().max(1.0),
        f32::from(painted.frame.size.height).round().max(1.0),
    ]
}

fn pixel(image: &gpui::RenderImage, at: [f32; 2], size: [f32; 2]) -> Rgba {
    let raster = image.size(0);
    let (columns, rows) = (raster.width.0 as usize, raster.height.0 as usize);
    let border = crate::window::backdrop_fallback::RASTER_BORDER as usize;
    let inside = |at: f32, side: f32, count: usize| {
        let interior = count - 2 * border;
        border + ((at / side * interior as f32) as usize).min(interior - 1)
    };
    let column = inside(at[0], size[0], columns);
    let row = inside(at[1], size[1], rows);
    let bytes = image.as_bytes(0).expect("one frame");
    let index = (row * columns + column) * 4;
    let unit = |byte: u8| f32::from(byte) / 255.0;
    Rgba {
        r: unit(bytes[index + 2]),
        g: unit(bytes[index + 1]),
        b: unit(bytes[index]),
        a: unit(bytes[index + 3]),
    }
}

fn assert_fallback_under_everything(painted: &Painted, what: &str) -> FallbackBackdrop {
    let backdrop = painted
        .backdrop
        .unwrap_or_else(|| panic!("{what} without native materials paints a backdrop of its own"));
    let image = painted
        .image
        .as_ref()
        .unwrap_or_else(|| panic!("{what} rasterizes its backdrop"));
    let full = painted.frame.scale(painted.scale);
    let (lowest, is_image) = painted
        .lowest
        .unwrap_or_else(|| panic!("{what} paints something"));
    assert!(
        is_image && near(lowest, full),
        "{what} paints its backdrop image across the window beneath everything else, not {lowest:?}"
    );
    let size = frame_size(painted);
    let expected = crate::content::drag_card::bgra_from_rgba(backdrop.raster(size));
    assert_eq!(
        image.as_bytes(0),
        Some(expected.as_raw().as_slice()),
        "{what} paints the raster of the backdrop it is showing"
    );
    let bytes = image.as_bytes(0).expect("one frame");
    assert!(
        bytes.chunks(4).all(|pixel| pixel[3] == 255),
        "{what}'s backdrop is opaque everywhere"
    );
    for at in [[0.0, 0.0], [size[0] / 2.0, size[1] / 2.0], size] {
        let shown = pixel(image, at, size);
        let wanted = backdrop.color_at(at, size);
        assert!(
            (shown.r - wanted.r).abs() < 0.03
                && (shown.g - wanted.g).abs() < 0.03
                && (shown.b - wanted.b).abs() < 0.03,
            "{what}'s backdrop at {at:?} is {shown:?}, not {wanted:?}"
        );
    }
    backdrop
}

fn assert_no_fallback(painted: &Painted, what: &str) {
    assert!(
        painted.backdrop.is_none(),
        "{what} leaves the backdrop to the native materials"
    );
    assert!(painted.image.is_none(), "{what} keeps no backdrop raster");
    let full = painted.frame.scale(painted.scale);
    assert!(
        !painted.images.iter().any(|bounds| near(*bounds, full)),
        "{what} paints no image over the native backdrop"
    );
}

fn little_ardia(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&MockUiHost),
) -> WindowHandle<LittleArdiaWindowView> {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example/story"))
        .expect("a little window");
    prepare(&host);
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id,
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    handle
}

fn settings(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&MockUiHost),
) -> WindowHandle<SettingsWindowView> {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.open_window(WindowKind::Main, Some("https://example.com"))
        .expect("a main window");
    prepare(&host);
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| open_settings_window(shared, cx))
        .expect("settings open")
        .downcast::<SettingsWindowView>()
        .expect("a settings window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    handle
}

fn browser_driver(view: &crate::BrowserWindowView) -> &BackdropDriver {
    view.backdrop()
}

fn little_driver(view: &LittleArdiaWindowView) -> &BackdropDriver {
    &view.backdrop
}

fn settings_driver(view: &SettingsWindowView) -> &BackdropDriver {
    &view.backdrop
}

#[test]
fn chrome_windows_ask_for_glass_only_where_the_platform_draws_it() {
    let options = crate::window::window_options(crate::window::WindowSpec {
        bounds: Bounds::default(),
        title: "Ardia",
        lights: point(px(18.), px(23.)),
        min: gpui::size(px(500.), px(400.)),
        background: false,
        host_window: None,
        resizable: true,
        deep_color: false,
    });
    let expected = if cfg!(target_os = "macos") {
        WindowBackgroundAppearance::LiquidGlass
    } else {
        WindowBackgroundAppearance::Opaque
    };
    assert_eq!(options.window_background, expected);
    assert_eq!(crate::window::chrome_background(), expected);
}

#[gpui::test]
fn a_light_browser_window_paints_an_opaque_light_backdrop_without_native_materials(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open_with(cx, |host| appearance(host, "light"));
    let painted = painted(browser.handle, cx, browser_driver);
    let backdrop = assert_fallback_under_everything(&painted, "a light browser window");
    assert!(!backdrop.dark());
    assert!(!browser.view(cx, |view| view.look().dark));
    assert!(backdrop.material().r > 0.8, "{:?}", backdrop.material());
}

#[gpui::test]
fn a_dark_browser_window_paints_an_opaque_dark_backdrop_without_native_materials(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open_with(cx, |host| appearance(host, "dark"));
    let painted = painted(browser.handle, cx, browser_driver);
    let backdrop = assert_fallback_under_everything(&painted, "a dark browser window");
    assert!(backdrop.dark());
    assert!(browser.view(cx, |view| view.look().dark));
    assert!(backdrop.material().r < 0.3, "{:?}", backdrop.material());
}

#[gpui::test]
fn a_themed_space_paints_its_gradient_behind_the_chrome(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| green_space(host, "dark"));
    let painted = painted(browser.handle, cx, browser_driver);
    let backdrop = assert_fallback_under_everything(&painted, "a themed browser window");
    assert!(
        !backdrop.gradients.is_empty(),
        "the space theme sets the backdrop gradients"
    );
    let size = frame_size(&painted);
    let image = painted.image.as_ref().expect("a raster");
    let shown = pixel(image, [size[0] / 2.0, size[1] / 2.0], size);
    let base = backdrop.base_gradient(size);
    assert!(
        base.colors()
            .iter()
            .all(|stop| (stop.r - GREEN.r).abs() < 0.02
                && (stop.g - GREEN.g).abs() < 0.02
                && (stop.b - GREEN.b).abs() < 0.02
                && stop.a > 0.0),
        "the gradient carries the space's green: {base:?}"
    );
    let tint = browser.view(cx, |view| view.look().theme.window_tint[0]);
    assert!(
        (shown.r - tint.r).abs() < 0.03
            && (shown.g - tint.g).abs() < 0.03
            && (shown.b - tint.b).abs() < 0.03,
        "the painted backdrop composites to the theme's own window tint, which its text contrast is \
         chosen against: painted {shown:?}, tint {tint:?}"
    );
}

#[gpui::test]
fn an_inactive_browser_window_keeps_its_opaque_backdrop(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    VisualTestContext::from_window(browser.handle.into(), cx).deactivate_window();
    let painted = painted(browser.handle, cx, browser_driver);
    let backdrop = assert_fallback_under_everything(&painted, "an inactive browser window");
    assert!(
        !backdrop.active,
        "the backdrop follows the window's key state"
    );
}

#[gpui::test]
fn a_browser_window_with_native_materials_paints_no_fallback(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| green_space(host, "dark"));
    VisualTestContext::from_window(browser.handle.into(), cx).set_composites_visual_effects(true);
    let painted = painted(browser.handle, cx, browser_driver);
    assert_no_fallback(&painted, "a browser window on macOS");
}

#[gpui::test]
fn little_ardia_paints_an_opaque_backdrop_without_native_materials(cx: &mut TestAppContext) {
    let handle = little_ardia(cx, |host| green_space(host, "light"));
    let painted = painted(handle, cx, little_driver);
    let backdrop = assert_fallback_under_everything(&painted, "Little Ardia");
    assert!(!backdrop.dark());
    assert!(!backdrop.gradients.is_empty());
}

#[gpui::test]
fn little_ardia_with_native_materials_paints_no_fallback(cx: &mut TestAppContext) {
    let handle = little_ardia(cx, |_| {});
    VisualTestContext::from_window(handle.into(), cx).set_composites_visual_effects(true);
    let painted = painted(handle, cx, little_driver);
    assert_no_fallback(&painted, "Little Ardia on macOS");
}

#[gpui::test]
fn settings_paints_an_opaque_backdrop_without_native_materials(cx: &mut TestAppContext) {
    let handle = settings(cx, |host| appearance(host, "dark"));
    let painted = painted(handle, cx, settings_driver);
    let backdrop = assert_fallback_under_everything(&painted, "Settings");
    assert!(backdrop.dark());
}

#[gpui::test]
fn settings_with_native_materials_paints_no_fallback(cx: &mut TestAppContext) {
    let handle = settings(cx, |host| appearance(host, "light"));
    VisualTestContext::from_window(handle.into(), cx).set_composites_visual_effects(true);
    let painted = painted(handle, cx, settings_driver);
    assert_no_fallback(&painted, "Settings on macOS");
}
