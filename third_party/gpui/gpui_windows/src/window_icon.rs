use std::cell::{Cell, RefCell};
use std::sync::Arc;

use image::{RgbaImage, imageops::FilterType};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{
            CreateIcon, DestroyIcon, HICON, ICON_BIG, ICON_SMALL, SM_CXSMICON, SendMessageW,
            WM_SETICON,
        },
    },
};

const FALLBACK_SMALL_ICON_SIDE: u32 = 16;

#[derive(Default)]
pub(crate) struct WindowIcon {
    source: RefCell<Option<Arc<RgbaImage>>>,
    big: Cell<Option<HICON>>,
    small: Cell<Option<HICON>>,
}

impl WindowIcon {
    pub(crate) fn show(&self, hwnd: HWND, image: Option<Arc<RgbaImage>>) -> bool {
        let (big, small) = match image.as_deref() {
            Some(image) => {
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                match icons_for(image, dpi) {
                    Some((big, small)) => (Some(big), Some(small)),
                    None => return false,
                }
            }
            None => (None, None),
        };
        send(hwnd, ICON_BIG, big);
        send(hwnd, ICON_SMALL, small);
        destroy(self.big.replace(big));
        destroy(self.small.replace(small));
        self.source.replace(image);
        true
    }

    pub(crate) fn rescale(&self, hwnd: HWND, dpi: u32) -> bool {
        let Some(source) = self.source.borrow().clone() else {
            return false;
        };
        let Some(small) = small_icon_for(&source, dpi) else {
            return false;
        };
        send(hwnd, ICON_SMALL, Some(small));
        destroy(self.small.replace(Some(small)));
        true
    }
}

impl Drop for WindowIcon {
    fn drop(&mut self) {
        destroy(self.big.take());
        destroy(self.small.take());
    }
}

fn icons_for(image: &RgbaImage, dpi: u32) -> Option<(HICON, HICON)> {
    let big = create_icon(image)?;
    match small_icon_for(image, dpi) {
        Some(small) => Some((big, small)),
        None => {
            destroy(Some(big));
            None
        }
    }
}

fn small_icon_for(image: &RgbaImage, dpi: u32) -> Option<HICON> {
    let side = small_icon_side(dpi);
    if image.width() == side && image.height() == side {
        create_icon(image)
    } else {
        create_icon(&resized(image, side))
    }
}

fn small_icon_side(dpi: u32) -> u32 {
    let side = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
    u32::try_from(side)
        .ok()
        .filter(|side| *side > 0)
        .unwrap_or(FALLBACK_SMALL_ICON_SIDE)
}

pub(crate) fn resized(image: &RgbaImage, side: u32) -> RgbaImage {
    let mut premultiplied = image.clone();
    for pixel in premultiplied.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    let mut scaled = image::imageops::resize(&premultiplied, side, side, FilterType::Triangle);
    for pixel in scaled.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 {
            pixel.0 = [0; 4];
            continue;
        }
        for channel in &mut pixel.0[..3] {
            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
    scaled
}

pub(crate) fn icon_bits(image: &RgbaImage) -> (Vec<u8>, Vec<u8>) {
    let width = image.width() as usize;
    let mask_stride = width.div_ceil(16) * 2;
    let mut mask = vec![0u8; mask_stride * image.height() as usize];
    let mut colors = Vec::with_capacity(width * image.height() as usize * 4);
    for (x, y, pixel) in image.enumerate_pixels() {
        let [red, green, blue, alpha] = pixel.0;
        colors.extend_from_slice(&[blue, green, red, alpha]);
        if alpha == 0 {
            mask[y as usize * mask_stride + x as usize / 8] |= 0x80 >> (x % 8);
        }
    }
    (mask, colors)
}

fn create_icon(image: &RgbaImage) -> Option<HICON> {
    let width = i32::try_from(image.width()).ok().filter(|side| *side > 0)?;
    let height = i32::try_from(image.height())
        .ok()
        .filter(|side| *side > 0)?;
    let (mask, colors) = icon_bits(image);
    unsafe { CreateIcon(None, width, height, 1, 32, mask.as_ptr(), colors.as_ptr()) }
        .inspect_err(|error| log::error!("Creating the window icon failed: {error}"))
        .ok()
}

fn send(hwnd: HWND, kind: u32, icon: Option<HICON>) {
    let handle = icon.map_or(0, |icon| icon.0 as isize);
    unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(kind as usize)),
            Some(LPARAM(handle)),
        )
    };
}

fn destroy(icon: Option<HICON>) {
    if let Some(icon) = icon {
        unsafe { DestroyIcon(icon) }
            .inspect_err(|error| log::error!("Destroying the window icon failed: {error}"))
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;
    use windows::Win32::{
        Foundation::LRESULT,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
            GetDIBits, GetObjectW, ReleaseDC,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, GCLP_HICON, GetClassLongPtrW,
            GetIconInfo, ICONINFO, IsWindow, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE,
            WM_GETICON, WNDCLASSW,
        },
    };
    use windows::core::w;

    const FIXTURE_CLASS: windows::core::PCWSTR = w!("gpui_window_icon_fixture");

    unsafe extern "system" fn fixture_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn class_icon() -> isize {
        static CLASS_ICON: OnceLock<isize> = OnceLock::new();
        *CLASS_ICON.get_or_init(|| {
            let icon =
                create_icon(&RgbaImage::from_pixel(32, 32, image::Rgba([1, 2, 3, 255]))).unwrap();
            let class = WNDCLASSW {
                lpfnWndProc: Some(fixture_proc),
                hIcon: icon,
                lpszClassName: FIXTURE_CLASS,
                ..Default::default()
            };
            assert_ne!(unsafe { RegisterClassW(&class) }, 0);
            icon.0 as isize
        })
    }

    struct TestHwnd(HWND);

    impl TestHwnd {
        fn new() -> Self {
            class_icon();
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    FIXTURE_CLASS,
                    w!("gpui_window_icon_test"),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    100,
                    100,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap()
            };
            Self(hwnd)
        }

        fn icon(&self, kind: u32) -> isize {
            unsafe {
                SendMessageW(
                    self.0,
                    WM_GETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(0)),
                )
            }
            .0
        }

        fn class_icon(&self) -> isize {
            unsafe { GetClassLongPtrW(self.0, GCLP_HICON) as isize }
        }
    }

    impl Drop for TestHwnd {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    struct Fixture {
        window: TestHwnd,
        icon: WindowIcon,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                window: TestHwnd::new(),
                icon: WindowIcon::default(),
            }
        }

        fn show(&self, image: Option<RgbaImage>) -> bool {
            self.icon.show(self.window.0, image.map(Arc::new))
        }

        fn rescale(&self, dpi: u32) -> bool {
            self.icon.rescale(self.window.0, dpi)
        }

        fn icon(&self, kind: u32) -> isize {
            self.window.icon(kind)
        }
    }

    fn bitmap_size(icon: isize) -> (i32, i32) {
        let mut info = ICONINFO::default();
        unsafe { GetIconInfo(HICON(icon as _), &mut info) }.unwrap();
        let mut bitmap = BITMAP::default();
        let read = unsafe {
            GetObjectW(
                info.hbmColor.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bitmap as *mut BITMAP).cast()),
            )
        };
        unsafe {
            let _ = DeleteObject(info.hbmColor.into());
            let _ = DeleteObject(info.hbmMask.into());
        }
        assert_eq!(read, std::mem::size_of::<BITMAP>() as i32);
        (bitmap.bmWidth, bitmap.bmHeight)
    }

    fn icon_is_alive(icon: isize) -> bool {
        let mut info = ICONINFO::default();
        let alive = unsafe { GetIconInfo(HICON(icon as _), &mut info) }.is_ok();
        if alive {
            unsafe {
                let _ = DeleteObject(info.hbmColor.into());
                let _ = DeleteObject(info.hbmMask.into());
            }
        }
        alive
    }

    fn icon_pixels(icon: isize, side: u32) -> Vec<[u8; 4]> {
        let mut info = ICONINFO::default();
        unsafe { GetIconInfo(HICON(icon as _), &mut info) }.unwrap();
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side as i32,
                biHeight: -(side as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = vec![0u8; (side * side * 4) as usize];
        let screen = unsafe { GetDC(None) };
        let lines = unsafe {
            GetDIBits(
                screen,
                info.hbmColor,
                0,
                side,
                Some(bits.as_mut_ptr().cast()),
                &mut header,
                DIB_RGB_COLORS,
            )
        };
        unsafe {
            ReleaseDC(None, screen);
            let _ = DeleteObject(info.hbmColor.into());
            let _ = DeleteObject(info.hbmMask.into());
        }
        assert_eq!(lines, side as i32);
        bits.as_chunks::<4>().0.to_vec()
    }

    fn artwork(side: u32) -> RgbaImage {
        RgbaImage::from_fn(side, side, |x, y| {
            if x == 0 && y == 0 {
                image::Rgba([0, 0, 0, 0])
            } else {
                image::Rgba([10, 20, 30, 255])
            }
        })
    }

    fn corners(side: u32) -> RgbaImage {
        RgbaImage::from_fn(side, side, |x, y| match (x, y) {
            (0, 0) => image::Rgba([255, 0, 0, 255]),
            (x, 0) if x == side - 1 => image::Rgba([0, 255, 0, 128]),
            (0, y) if y == side - 1 => image::Rgba([0, 0, 255, 255]),
            _ => image::Rgba([0, 0, 0, 0]),
        })
    }

    #[test]
    fn icon_bits_swap_to_bgra_and_mask_only_transparent_pixels() {
        let (mask, colors) = icon_bits(&artwork(20));
        assert_eq!(mask.len(), 4 * 20);
        assert_eq!(mask[0], 0x80);
        assert!(mask[1..].iter().all(|byte| *byte == 0));
        assert_eq!(&colors[..4], &[0, 0, 0, 0]);
        assert_eq!(&colors[4..8], &[30, 20, 10, 255]);
        assert_eq!(colors.len(), 20 * 20 * 4);
    }

    #[test]
    fn shrinking_keeps_the_colour_of_edges_that_fade_into_transparency() {
        let half_red = RgbaImage::from_fn(8, 8, |x, _| {
            if x < 4 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        });
        let small = resized(&half_red, 3);
        assert!(
            small.pixels().any(|pixel| pixel[3] > 0 && pixel[3] < 255),
            "the shrunk edge blends"
        );
        for pixel in small.pixels() {
            match pixel[3] {
                0 => assert_eq!(pixel.0, [0, 0, 0, 0]),
                _ => assert_eq!((pixel[0] >= 250, pixel[1], pixel[2]), (true, 0, 0)),
            }
        }
    }

    #[test]
    fn the_icon_reaches_the_window_top_down_in_bgra_with_its_alpha() {
        let fixture = Fixture::new();
        assert!(fixture.show(Some(corners(32))));
        let big = fixture.icon(ICON_BIG);
        assert_eq!(bitmap_size(big), (32, 32));
        let pixels = icon_pixels(big, 32);
        assert_eq!(pixels[0], [0, 0, 255, 255]);
        assert_eq!(pixels[31], [0, 255, 0, 128]);
        assert_eq!(pixels[31 * 32], [255, 0, 0, 255]);
        assert_eq!(pixels[31 * 32 + 31], [0, 0, 0, 0]);
    }

    #[test]
    fn a_picked_icon_reaches_the_window_and_clearing_it_keeps_the_class_icon() {
        let fixture = Fixture::new();
        let class = fixture.window.class_icon();
        assert_eq!(class, class_icon());
        assert!(fixture.show(Some(artwork(128))));
        let (first_big, first_small) = (fixture.icon(ICON_BIG), fixture.icon(ICON_SMALL));
        assert!(icon_is_alive(first_big) && icon_is_alive(first_small));

        assert!(fixture.show(Some(artwork(64))));
        let (big, small) = (fixture.icon(ICON_BIG), fixture.icon(ICON_SMALL));
        assert!(icon_is_alive(big) && icon_is_alive(small));
        assert!(!icon_is_alive(first_big) && !icon_is_alive(first_small));

        assert!(fixture.show(None));
        assert_eq!(fixture.icon(ICON_BIG), 0);
        assert_eq!(fixture.icon(ICON_SMALL), 0);
        assert!(!icon_is_alive(big) && !icon_is_alive(small));
        assert_eq!(fixture.window.class_icon(), class);
        assert!(icon_is_alive(class));
        assert!(!fixture.rescale(192));
    }

    #[test]
    fn a_dpi_change_rebuilds_only_the_small_icon_at_the_new_size() {
        let fixture = Fixture::new();
        assert!(fixture.show(Some(artwork(128))));
        let big = fixture.icon(ICON_BIG);
        let before = fixture.icon(ICON_SMALL);
        let side = small_icon_side(192) as i32;
        assert!(side > small_icon_side(96) as i32);

        assert!(fixture.rescale(192));
        let small = fixture.icon(ICON_SMALL);
        assert_eq!(bitmap_size(small), (side, side));
        assert_eq!(fixture.icon(ICON_BIG), big);
        assert_eq!(bitmap_size(big), (128, 128));
        assert!(!icon_is_alive(before));
    }

    #[test]
    fn tearing_down_destroys_the_window_and_then_frees_its_icons() {
        let fixture = Fixture::new();
        assert!(fixture.show(Some(artwork(64))));
        let hwnd = fixture.window.0;
        let (big, small) = (fixture.icon(ICON_BIG), fixture.icon(ICON_SMALL));
        drop(fixture);
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        assert!(!icon_is_alive(big) && !icon_is_alive(small));
    }

    #[test]
    fn an_empty_image_is_refused_and_keeps_the_current_icon() {
        let fixture = Fixture::new();
        assert!(fixture.show(Some(artwork(32))));
        let shown = fixture.icon(ICON_BIG);
        assert!(!fixture.show(Some(RgbaImage::new(0, 0))));
        assert_eq!(fixture.icon(ICON_BIG), shown);
        assert!(icon_is_alive(shown));
    }
}
