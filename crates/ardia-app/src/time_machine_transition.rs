use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::{
    Arc, Once, OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use ardia_state::WindowId;
use ardia_ui::host::TimeMachineTransition;
use block2::RcBlock;
use gpui::Window;
use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSResponder, NSView, NSWindowOrderingMode, NSWorkspace};
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize, NSString};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice,
    MTLDrawable, MTLLibrary, MTLLoadAction, MTLOrigin, MTLPixelFormat, MTLPrimitiveType, MTLRegion,
    MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState, MTLSize, MTLStorageMode, MTLStoreAction, MTLTexture,
    MTLTextureDescriptor, MTLTextureUsage,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer, CATransaction};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const FORMAT: MTLPixelFormat = MTLPixelFormat::BGRA8Unorm;
pub(crate) const SNAPSHOT_LIFETIME: Duration = Duration::from_millis(500);
const SHADER: &str = concat!(
    include_str!("power_up/fullscreen.metal"),
    include_str!("time_machine_transition.metal")
);

struct Renderer {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
}

static RENDERER: OnceLock<Option<Renderer>> = OnceLock::new();

pub(crate) fn warm_up() {
    static START: Once = Once::new();
    START.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("time-machine-metal".into())
            .spawn(|| {
                autoreleasepool(|_| RENDERER.get_or_init(Renderer::new));
            });
    });
}

impl Renderer {
    fn new() -> Option<Self> {
        let device = MTLCreateSystemDefaultDevice()?;
        let library = device
            .newLibraryWithSource_options_error(&NSString::from_str(SHADER), None)
            .map_err(|error| log::warn!("Time Machine lens shader: {error}"))
            .ok()?;
        let vertex = library.newFunctionWithName(&NSString::from_str("fullscreenVertex"))?;
        let fragment = library.newFunctionWithName(&NSString::from_str("timeMachineLens"))?;
        let descriptor = MTLRenderPipelineDescriptor::new();
        descriptor.setVertexFunction(Some(&vertex));
        descriptor.setFragmentFunction(Some(&fragment));
        unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) }.setPixelFormat(FORMAT);
        let pipeline = device
            .newRenderPipelineStateWithDescriptor_error(&descriptor)
            .map_err(|error| log::warn!("Time Machine lens pipeline: {error}"))
            .ok()?;
        let queue = device.newCommandQueue()?;
        Some(Self {
            device,
            queue,
            pipeline,
        })
    }

    fn upload(&self, width: usize, height: usize, pixels: &[u8]) -> Option<Snapshot> {
        let descriptor = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                FORMAT, width, height, false,
            )
        };
        descriptor.setStorageMode(MTLStorageMode::Shared);
        descriptor.setUsage(MTLTextureUsage::ShaderRead);
        let texture = self.device.newTextureWithDescriptor(&descriptor)?;
        let pixels = NonNull::from(pixels).cast();
        unsafe {
            texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                MTLRegion {
                    origin: MTLOrigin { x: 0, y: 0, z: 0 },
                    size: MTLSize {
                        width,
                        height,
                        depth: 1,
                    },
                },
                0,
                pixels,
                width * 4,
            );
        }
        Some(texture)
    }
}

type Snapshot = Retained<ProtocolObject<dyn MTLTexture>>;

thread_local! {
    static WINDOWS: RefCell<HashMap<WindowId, Weak<AnyObject>>> = RefCell::new(HashMap::new());
    static PREPARED: RefCell<HashMap<isize, (Instant, Lens)>> = RefCell::new(HashMap::new());
}

#[derive(Copy, Clone)]
pub(crate) struct PreparedFrame {
    number: isize,
    at: Instant,
}

impl PreparedFrame {
    pub(crate) fn expire(self) {
        let stale = PREPARED.with_borrow_mut(|frames| {
            if frames
                .get(&self.number)
                .is_some_and(|(at, _)| *at == self.at)
            {
                frames.remove(&self.number)
            } else {
                None
            }
        });
        drop(stale);
    }
}

pub(crate) fn register(id: WindowId, window: &Window) {
    if let Some(native) = native_window(window) {
        WINDOWS.with_borrow_mut(|windows| windows.insert(id, Weak::from(&native)));
    }
}

pub(crate) fn unregister(id: &WindowId) {
    WINDOWS.with_borrow_mut(|windows| windows.remove(id));
}

pub(crate) fn prepare_frame(id: &WindowId) -> Option<PreparedFrame> {
    MainThreadMarker::new()?;
    autoreleasepool(|_| {
        if reduce_motion() {
            return None;
        }
        let window = WINDOWS.with_borrow(|windows| windows.get(id)?.load())?;
        let number = unsafe { msg_send![&*window, windowNumber] };
        let lens = attach(&window, true)?;
        let at = Instant::now();
        let previous = PREPARED.with_borrow_mut(|frames| frames.insert(number, (at, lens)));
        drop(previous);
        log::debug!("Time Machine attached the outgoing frame before switching tabs");
        Some(PreparedFrame { number, at })
    })
}

fn reduce_motion() -> bool {
    let workspace = NSWorkspace::sharedWorkspace();
    let reduce: objc2::runtime::Bool =
        unsafe { msg_send![&*workspace, accessibilityDisplayShouldReduceMotion] };
    reduce.as_bool()
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ArdiaTimeMachineLensView"]
    struct LensView;

    impl LensView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

struct Lens {
    renderer: &'static Renderer,
    view: Retained<LensView>,
    layer: Retained<CAMetalLayer>,
    parent: Retained<NSView>,
    rect: NSRect,
    snapshot: Snapshot,
    pending: Arc<AtomicUsize>,
}

impl Lens {
    fn present(&self, progress: f32, entering: bool, initial: bool) -> Option<()> {
        if self.parent.bounds() != self.rect {
            return None;
        }
        if self.pending.load(Ordering::Relaxed) >= self.layer.maximumDrawableCount() - 1 {
            return Some(());
        }
        let drawable = self.layer.nextDrawable()?;
        let texture = CAMetalDrawable::texture(&*drawable);
        let pass = MTLRenderPassDescriptor::renderPassDescriptor();
        let color = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
        color.setTexture(Some(&texture));
        color.setLoadAction(MTLLoadAction::DontCare);
        color.setStoreAction(MTLStoreAction::Store);

        let buffer = self.renderer.queue.commandBuffer()?;
        let encoder = buffer.renderCommandEncoderWithDescriptor(&pass)?;
        encoder.setRenderPipelineState(&self.renderer.pipeline);
        let settings = [
            self.rect.size.width as f32,
            self.rect.size.height as f32,
            progress,
            f32::from(entering),
        ];
        unsafe {
            encoder.setFragmentTexture_atIndex(Some(&self.snapshot), 0);
            encoder.setFragmentBytes_length_atIndex(
                NonNull::from(&settings).cast(),
                std::mem::size_of_val(&settings),
                0,
            );
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::TriangleStrip, 0, 4);
        }
        encoder.endEncoding();
        let pending = Arc::clone(&self.pending);
        pending.fetch_add(1, Ordering::Relaxed);
        let shown = RcBlock::new(move |_: NonNull<ProtocolObject<dyn MTLDrawable>>| {
            pending.fetch_sub(1, Ordering::Relaxed);
        });
        unsafe { drawable.addPresentedHandler(RcBlock::as_ptr(&shown)) };
        if initial {
            buffer.commit();
            buffer.waitUntilScheduled();
            drawable.present();
        } else {
            buffer.presentDrawable(ProtocolObject::from_ref(&*drawable));
            buffer.commit();
        }
        Some(())
    }
}

impl TimeMachineTransition for Lens {
    fn draw(&self, progress: f32, entering: bool) -> bool {
        autoreleasepool(|_| self.present(progress, entering, false)).is_some()
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        self.view.removeFromSuperview();
    }
}

fn native_window(window: &Window) -> Option<Retained<AnyObject>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    let view = handle.ns_view.cast::<AnyObject>();
    unsafe { msg_send![view.as_ref(), window] }
}

fn attach(ns_window: &AnyObject, entering: bool) -> Option<Lens> {
    let main = MainThreadMarker::new()?;
    let parent: Option<Retained<NSView>> = unsafe { msg_send![ns_window, contentView] };
    let parent = parent?;
    let rect = parent.bounds();
    if rect.size.width < 1. || rect.size.height < 1. {
        return None;
    }
    let renderer = RENDERER.get_or_init(Renderer::new).as_ref()?;
    let (width, height, pixels) = if entering {
        let number: isize = unsafe { msg_send![ns_window, windowNumber] };
        crate::screen_capture::own_window_pixels(number.try_into().ok()?)?
    } else {
        crate::recorder::capture_own_composited_pixels(ns_window)?
    };
    let snapshot = renderer.upload(width, height, &pixels)?;
    let layer = CAMetalLayer::new();
    layer.setDevice(Some(&renderer.device));
    layer.setPixelFormat(FORMAT);
    let color_space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    layer.setColorspace(color_space.as_deref());
    layer.setOpaque(false);
    layer.setPresentsWithTransaction(true);
    layer.setContentsScale(width as f64 / rect.size.width);
    layer.setDrawableSize(NSSize::new(width as f64, height as f64));
    let view: Retained<LensView> = unsafe { msg_send![LensView::alloc(main), initWithFrame: rect] };
    unsafe {
        let _: () = msg_send![&*view, setLayer: &*layer];
    }
    view.setWantsLayer(true);
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    parent.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Above, None);
    let lens = Lens {
        renderer,
        view,
        layer,
        parent,
        rect,
        snapshot,
        pending: Arc::new(AtomicUsize::new(0)),
    };
    let ready = lens.present(0., true, true).is_some();
    CATransaction::commit();
    lens.layer.setPresentsWithTransaction(false);
    ready.then_some(lens)
}

pub(crate) fn capture(window: &Window, entering: bool) -> Option<Box<dyn TimeMachineTransition>> {
    autoreleasepool(|_| {
        MainThreadMarker::new()?;
        if reduce_motion() {
            return None;
        }
        let window = native_window(window)?;
        let number = unsafe { msg_send![&*window, windowNumber] };
        PREPARED
            .with_borrow_mut(|frames| frames.remove(&number))
            .filter(|(at, _)| entering && at.elapsed() < SNAPSHOT_LIFETIME)
            .map(|(_, lens)| lens)
            .or_else(|| attach(&window, entering))
            .map(|lens| Box::new(lens) as Box<dyn TimeMachineTransition>)
    })
}
