#![cfg(any(target_os = "linux", target_os = "freebsd"))]

use gpui::{
    Bounds, ContentMask, Corners, DevicePixels, PlatformHeadlessRenderer as _, Point, Quad, Rgba,
    ScaledPixels, Scene, Shadow, point, size,
};
use gpui_wgpu::WgpuHeadlessRenderer;

fn knocked_out_shadow_scene(shadowed: bool, knocked_out: bool) -> Scene {
    let canvas = Bounds {
        origin: point(ScaledPixels(0.), ScaledPixels(0.)),
        size: size(ScaledPixels(96.), ScaledPixels(80.)),
    };
    let element = Bounds {
        origin: point(ScaledPixels(24.), ScaledPixels(20.)),
        size: size(ScaledPixels(48.), ScaledPixels(36.)),
    };
    let offset = Point {
        x: ScaledPixels(0.),
        y: ScaledPixels(4.),
    };
    let shape_bounds = Bounds {
        origin: Point {
            x: element.origin.x + offset.x,
            y: element.origin.y + offset.y,
        },
        size: element.size,
    };
    let mut scene = Scene::default();
    scene.insert_primitive(Quad {
        bounds: canvas,
        content_mask: ContentMask { bounds: canvas },
        background: Rgba {
            r: 0.925,
            g: 0.85,
            b: 0.87,
            a: 1.,
        }
        .into(),
        ..Default::default()
    });
    if shadowed {
        let blur_radius = ScaledPixels(8.);
        scene.insert_primitive(Shadow {
            order: 0,
            blur_radius,
            bounds: shape_bounds.dilate(blur_radius * 3.),
            corner_radii: Corners::default(),
            content_mask: ContentMask { bounds: canvas },
            color: gpui::black().opacity(0.4),
            shape_bounds,
            shape_corner_radii: Corners::all(ScaledPixels(14.)),
            inset: false.into(),
            knockout: if knocked_out {
                Shadow::knockout_from_shape(offset)
            } else {
                0
            },
        });
    }
    scene.finish();
    scene
}

#[test]
fn a_knocked_out_shadow_leaves_its_element_untouched_and_shades_only_outside() {
    assert_eq!(std::mem::size_of::<Shadow>(), 28 * 4);
    assert_eq!(std::mem::offset_of!(Shadow, knockout), 27 * 4);
    let mut renderer = match WgpuHeadlessRenderer::new() {
        Ok(renderer) => renderer,
        Err(error) => {
            assert!(
                std::env::var_os("CI").is_none()
                    || std::env::var_os("ARDIA_ALLOW_NO_GPU_TESTS").is_some(),
                "wgpu shadow knockout pixel test requires a headless renderer in CI: {error:#}"
            );
            eprintln!("skipped: no wgpu adapter ({error:#})");
            return;
        }
    };
    let window = size(DevicePixels(96), DevicePixels(80));
    let bare = renderer
        .render_scene_to_image(&knocked_out_shadow_scene(false, false), window)
        .expect("bare scene rendered");
    let full = renderer
        .render_scene_to_image(&knocked_out_shadow_scene(true, false), window)
        .expect("full shadow scene rendered");
    let knocked = renderer
        .render_scene_to_image(&knocked_out_shadow_scene(true, true), window)
        .expect("knocked out shadow scene rendered");
    let inside = [(48, 38), (30, 26), (66, 50), (25, 38), (48, 21), (28, 24)];
    for (x, y) in inside {
        assert_eq!(
            knocked.get_pixel(x, y),
            bare.get_pixel(x, y),
            "inside at {x},{y}"
        );
    }
    assert!(
        full.get_pixel(48, 38).0[0] < bare.get_pixel(48, 38).0[0],
        "without the knockout the shadow shows under the element"
    );
    for (x, y) in [(48, 60), (48, 64), (76, 40), (20, 40)] {
        assert_eq!(
            knocked.get_pixel(x, y),
            full.get_pixel(x, y),
            "outside at {x},{y}"
        );
        assert!(
            knocked.get_pixel(x, y).0[0] < bare.get_pixel(x, y).0[0],
            "the shadow still shows outside at {x},{y}"
        );
    }
    assert!(
        knocked.get_pixel(25, 21).0[0] < bare.get_pixel(25, 21).0[0],
        "the rounded corner outside its arc keeps the shadow"
    );
}

#[test]
fn every_wgsl_variant_validates_with_shadow_knockout_and_matches_shadow_word_layout() {
    use gpui_wgpu::wgpu::naga;
    assert_eq!(std::mem::size_of::<Shadow>(), 28 * 4);
    assert_eq!(std::mem::offset_of!(Shadow, knockout), 27 * 4);
    let base = include_str!("../../gpui_wgpu/src/shaders.wgsl");
    let storage = include_str!("../../gpui_wgpu/src/shaders_storage.wgsl");
    let webgl = include_str!("../../gpui_wgpu/src/shaders_webgl.wgsl");
    let subpixel = include_str!("../../gpui_wgpu/src/shaders_subpixel.wgsl");
    for (name, source, capabilities) in [
        (
            "storage",
            format!("{base}\n{storage}"),
            naga::valid::Capabilities::empty(),
        ),
        (
            "webgl",
            format!("{base}\n{webgl}"),
            naga::valid::Capabilities::empty(),
        ),
        (
            "subpixel-storage",
            format!("enable dual_source_blending;\n{base}\n{storage}\n{subpixel}"),
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        ),
        (
            "subpixel-webgl",
            format!("enable dual_source_blending;\n{base}\n{webgl}\n{subpixel}"),
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        ),
    ] {
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|err| panic!("{name} wgsl failed to parse: {err}"));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities)
            .validate(&module)
            .unwrap_or_else(|err| panic!("{name} wgsl failed validation: {err}"));
    }
}
