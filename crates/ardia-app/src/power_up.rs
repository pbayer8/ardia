use std::collections::VecDeque;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use ardia_ui::ntp::power_up::{PowerUpFrame, PowerUpRequest};
use parking_lot::{Condvar, Mutex};

pub const PAGE_SCALE: f32 = 0.25;
pub const HALO_SCALE: f32 = 2.0;
pub const PAGE_BLUR_POINTS: f32 = 24.0;
pub const FRAME_SECONDS: f32 = 1.0 / 60.0;
pub const HALO_DELAY: f32 = 0.18;
pub const HALO_FADE_START: f32 = 1.0;
pub const HALO_FADE_DURATION: f32 = 0.2;
pub const PAGE_DELAY: f32 = 0.0;
pub const PAGE_FADE_START: f32 = 1.0;
pub const PAGE_FADE_DURATION: f32 = 2.0;
const FRAME: Duration = Duration::from_nanos(16_666_667);
const EARLY: Duration = Duration::from_micros(4_167);
const RENDERED_AHEAD: usize = 2;

pub fn shader_time(index: u32) -> f32 {
    index as f32 * FRAME_SECONDS
}

#[derive(Default)]
struct Reel {
    frames: VecDeque<PowerUpFrame>,
    due: Option<Instant>,
    cancelled: bool,
}

impl Reel {
    fn advance(&mut self, now: Instant) -> bool {
        let Some(due) = self.due else {
            if !self.frames.is_empty() {
                self.due = Some(now);
            }
            return false;
        };
        let next = due + FRAME;
        if now + EARLY < next {
            return false;
        }
        if self.frames.len() < 2 {
            return now > next + FRAME;
        }
        self.frames.pop_front();
        let stalled = now > next + FRAME;
        self.due = Some(if stalled { now } else { next });
        stalled
    }
}

#[derive(Default)]
struct Clip {
    reel: Mutex<Reel>,
    changed: Condvar,
}

impl Clip {
    fn show(&self, now: Instant) -> (PowerUpFrame, bool) {
        let mut reel = self.reel.lock();
        let late = reel.advance(now);
        self.changed.notify_all();
        (reel.frames.front().cloned().unwrap_or_default(), late)
    }

    fn wait_for_room(&self) -> bool {
        let mut reel = self.reel.lock();
        while !reel.cancelled && reel.frames.len() > RENDERED_AHEAD {
            self.changed.wait(&mut reel);
        }
        !reel.cancelled
    }

    fn push(&self, frame: PowerUpFrame) {
        self.reel.lock().frames.push_back(frame);
        self.changed.notify_all();
    }

    #[cfg(test)]
    fn wait_for_next_frame(&self, deadline: Instant) -> bool {
        let mut reel = self.reel.lock();
        loop {
            let ready = reel.frames.len() >= 2 || reel.frames.back().is_some_and(|last| last.done);
            if ready || reel.cancelled {
                return ready;
            }
            if Instant::now() >= deadline {
                return false;
            }
            self.changed.wait_until(&mut reel, deadline);
        }
    }

    fn finish(&self, time: f32) {
        self.push(PowerUpFrame {
            page: None,
            halo: None,
            done: true,
            time,
        });
    }

    fn cancel(&self) {
        self.reel.lock().cancelled = true;
        self.changed.notify_all();
    }
}

struct Running {
    key: String,
    clip: Arc<Clip>,
    consent: Option<ardia_telemetry::consent::Consent>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.clip.cancel();
    }
}

struct Job {
    request: PowerUpRequest,
    clip: Arc<Clip>,
}

#[derive(Default)]
struct Player {
    running: Mutex<Option<Running>>,
    worker: Mutex<Option<std::sync::mpsc::Sender<Job>>>,
    #[cfg(test)]
    renderers_made: Arc<std::sync::atomic::AtomicUsize>,
}

static PLAYER: LazyLock<Player> = LazyLock::new(Player::default);

pub fn oklab([r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let lin = |x: f32| {
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (lin(r), lin(g), lin(b));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        a,
    ]
}

pub fn halo_colors(palette: &[[f32; 4]]) -> [[f32; 4]; 2] {
    let first = palette
        .first()
        .copied()
        .unwrap_or([1.0, 0.5176, 0.3098, 1.0]);
    [first, palette.get(1).copied().unwrap_or(first)]
}

pub fn frame(request: &PowerUpRequest) -> Option<PowerUpFrame> {
    PLAYER.frame_at(request, Instant::now())
}

impl Player {
    #[cfg(test)]
    fn wait_for_next_frame(&self, key: &str, deadline: Instant) -> bool {
        let clip = self
            .running
            .lock()
            .as_ref()
            .filter(|running| running.key == key)
            .map(|running| Arc::clone(&running.clip));
        clip.is_some_and(|clip| clip.wait_for_next_frame(deadline))
    }

    fn frame_at(&self, request: &PowerUpRequest, now: Instant) -> Option<PowerUpFrame> {
        let mut player = self.running.lock();
        let running = match player.take() {
            Some(running) if running.key == request.key => running,
            previous => {
                drop(previous);
                let clip = Arc::new(Clip::default());
                if !self.start(Job {
                    request: request.clone(),
                    clip: Arc::clone(&clip),
                }) {
                    return None;
                }
                ardia_telemetry::counts::count("power_up_intros");
                Running {
                    key: request.key.clone(),
                    clip,
                    consent: ardia_telemetry::counts::consent_in_scope(),
                }
            }
        };
        let (shown, late) = running.clip.show(now);
        if late {
            ardia_telemetry::counts::add_for(running.consent.as_ref(), "power_up_late_frames", 1);
        }
        *player = Some(running);
        Some(shown)
    }

    fn start(&self, job: Job) -> bool {
        let mut worker = self.worker.lock();
        let job = match worker.as_ref() {
            Some(jobs) => match jobs.send(job) {
                Ok(()) => return true,
                Err(std::sync::mpsc::SendError(job)) => job,
            },
            None => job,
        };
        let (jobs, inbox) = std::sync::mpsc::channel::<Job>();
        #[cfg(test)]
        let renderers_made = self.renderers_made.clone();
        let spawned = std::thread::Builder::new()
            .name("ardia-power-up".into())
            .spawn(move || {
                #[cfg(test)]
                renderers_made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                work(inbox);
            })
            .is_ok();
        if !spawned || jobs.send(job).is_err() {
            return false;
        }
        *worker = Some(jobs);
        true
    }
}

#[cfg(target_os = "macos")]
fn work(inbox: std::sync::mpsc::Receiver<Job>) {
    let renderer = objc2::rc::autoreleasepool(|_| metal::Renderer::new());
    for job in inbox {
        match &renderer {
            Some(renderer) => metal::play(renderer, &job.request, &job.clip),
            None => job.clip.finish(0.0),
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn work(inbox: std::sync::mpsc::Receiver<Job>) {
    for job in inbox {
        job.clip.finish(0.0);
    }
}

#[cfg(target_os = "macos")]
mod metal {
    use std::ptr::NonNull;
    use std::sync::Arc;

    use super::*;
    use ardia_ui::ntp::power_up::{
        HALO_INSET, HALO_SECONDS, PAGE_SECONDS, PowerUpFrame, PowerUpRequest,
    };
    use gpui::RenderImage;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::ProtocolObject;
    use objc2_foundation::NSString;
    use objc2_metal::{
        MTLBlendFactor, MTLClearColor, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue,
        MTLCreateSystemDefaultDevice, MTLDevice, MTLLibrary, MTLLoadAction, MTLOrigin,
        MTLPixelFormat, MTLPrimitiveType, MTLRegion, MTLRenderCommandEncoder,
        MTLRenderPassDescriptor, MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLSize,
        MTLStorageMode, MTLStoreAction, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
    };

    type Device = Retained<ProtocolObject<dyn MTLDevice>>;
    type Queue = Retained<ProtocolObject<dyn MTLCommandQueue>>;
    type Pipeline = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;
    type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

    pub(super) const OLD_DRAWABLE: MTLPixelFormat = MTLPixelFormat::RGBA8Unorm;
    const WORKING: MTLPixelFormat = MTLPixelFormat::RGBA16Float;
    const DELIVERED: MTLPixelFormat = MTLPixelFormat::RGBA16Float;

    pub(super) struct Renderer {
        device: Device,
        queue: Queue,
        page: Pipeline,
        halo: Pipeline,
        blur: Pipeline,
        straight: Pipeline,
        #[cfg(test)]
        library: Retained<ProtocolObject<dyn MTLLibrary>>,
    }

    const SOURCE: &str = concat!(
        include_str!("power_up/fullscreen.metal"),
        include_str!("power_up/halo.metal"),
        include_str!("power_up/power_up.metal"),
        include_str!("power_up/blur.metal"),
    );

    fn pipeline(
        device: &Device,
        library: &ProtocolObject<dyn MTLLibrary>,
        fragment: &str,
        premultiplied: bool,
        format: MTLPixelFormat,
    ) -> Option<Pipeline> {
        let vertex = library.newFunctionWithName(&NSString::from_str("fullscreenVertex"))?;
        let fragment = library.newFunctionWithName(&NSString::from_str(fragment))?;
        let desc = MTLRenderPipelineDescriptor::new();
        desc.setVertexFunction(Some(&vertex));
        desc.setFragmentFunction(Some(&fragment));
        let attachment = unsafe { desc.colorAttachments().objectAtIndexedSubscript(0) };
        attachment.setPixelFormat(format);
        attachment.setBlendingEnabled(true);
        attachment.setSourceRGBBlendFactor(if premultiplied {
            MTLBlendFactor::One
        } else {
            MTLBlendFactor::SourceAlpha
        });
        attachment.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        attachment.setSourceAlphaBlendFactor(MTLBlendFactor::One);
        attachment.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        device
            .newRenderPipelineStateWithDescriptor_error(&desc)
            .ok()
    }

    impl Renderer {
        pub(super) fn new() -> Option<Self> {
            let device = MTLCreateSystemDefaultDevice()?;
            let queue = device.newCommandQueue()?;
            let library = device
                .newLibraryWithSource_options_error(&NSString::from_str(SOURCE), None)
                .map_err(|problem| log::warn!("power-up shaders didn't compile: {problem:?}"))
                .ok()?;
            Some(Renderer {
                page: pipeline(&device, &library, "powerUpFragment", true, OLD_DRAWABLE)?,
                halo: pipeline(&device, &library, "haloFragment", true, OLD_DRAWABLE)?,
                blur: pipeline(&device, &library, "blurFragment", true, WORKING)?,
                straight: pipeline(&device, &library, "straightFragment", true, DELIVERED)?,
                #[cfg(test)]
                library,
                device,
                queue,
            })
        }

        fn texture(&self, width: usize, height: usize, format: MTLPixelFormat) -> Option<Texture> {
            let desc = unsafe {
                MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                    format, width, height, false,
                )
            };
            desc.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
            desc.setStorageMode(MTLStorageMode::Shared);
            self.device.newTextureWithDescriptor(&desc)
        }

        fn pass(
            &self,
            target: &Texture,
            pipeline: &Pipeline,
            bind: impl FnOnce(&ProtocolObject<dyn MTLRenderCommandEncoder>),
        ) -> Option<()> {
            let pass = MTLRenderPassDescriptor::renderPassDescriptor();
            let color = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
            color.setTexture(Some(target));
            color.setLoadAction(MTLLoadAction::Clear);
            color.setClearColor(MTLClearColor {
                red: 0.0,
                green: 0.0,
                blue: 0.0,
                alpha: 0.0,
            });
            color.setStoreAction(MTLStoreAction::Store);
            let buffer = self.queue.commandBuffer()?;
            let encoder = buffer.renderCommandEncoderWithDescriptor(&pass)?;
            encoder.setRenderPipelineState(pipeline);
            bind(&encoder);
            unsafe {
                encoder.drawPrimitives_vertexStart_vertexCount(
                    MTLPrimitiveType::TriangleStrip,
                    0,
                    4,
                )
            };
            encoder.endEncoding();
            buffer.commit();
            buffer.waitUntilCompleted();
            Some(())
        }
    }

    fn bytes<T>(encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>, value: &T, index: usize) {
        if let Some(pointer) = NonNull::new(value as *const T as *mut std::ffi::c_void) {
            unsafe { encoder.setFragmentBytes_length_atIndex(pointer, size_of::<T>(), index) };
        }
    }

    fn slice<T>(encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>, values: &[T], index: usize) {
        if let Some(pointer) = NonNull::new(values.as_ptr() as *mut std::ffi::c_void) {
            unsafe {
                encoder.setFragmentBytes_length_atIndex(
                    pointer,
                    std::mem::size_of_val(values),
                    index,
                )
            };
        }
    }

    fn read(texture: &Texture, width: usize, height: usize) -> Option<Arc<RenderImage>> {
        image(&read_halves(texture, width, height)?, width, height)
    }

    fn read_halves(texture: &Texture, width: usize, height: usize) -> Option<Vec<u16>> {
        let mut pixels = vec![0u16; width * height * 4];
        let region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width,
                height,
                depth: 1,
            },
        };
        let pointer = NonNull::new(pixels.as_mut_ptr().cast::<std::ffi::c_void>())?;
        unsafe {
            texture.getBytes_bytesPerRow_fromRegion_mipmapLevel(pointer, width * 8, region, 0)
        };
        Some(pixels)
    }

    fn image(pixels: &[u16], width: usize, height: usize) -> Option<Arc<RenderImage>> {
        RenderImage::from_rgba_half_floats(width as u32, height as u32, pixels)
            .map_err(|problem| log::warn!("power-up frame didn't convert: {problem:?}"))
            .ok()
            .map(Arc::new)
    }

    fn render_page(
        renderer: &Renderer,
        request: &PowerUpRequest,
        colors: &[[f32; 4]],
        time: f32,
    ) -> Option<Arc<RenderImage>> {
        let (width, height, pixels) = page_halves(renderer, request, colors, time)?;
        image(&pixels, width, height)
    }

    fn page_halves(
        renderer: &Renderer,
        request: &PowerUpRequest,
        colors: &[[f32; 4]],
        time: f32,
    ) -> Option<(usize, usize, Vec<u16>)> {
        let width = ((request.page[0] * PAGE_SCALE).ceil() as usize).max(1);
        let height = ((request.page[1] * PAGE_SCALE).ceil() as usize).max(1);
        let drawn = renderer.texture(width, height, OLD_DRAWABLE)?;
        let across = renderer.texture(width, height, WORKING)?;
        let done = renderer.texture(width, height, DELIVERED)?;
        let count = colors.len() as i32;
        let direction = 0i32;
        renderer.pass(&drawn, &renderer.page, |e| {
            bytes(e, &direction, 0);
            bytes(e, &count, 1);
            slice(e, colors, 2);
            bytes(e, &time, 3);
            bytes(e, &request.speed, 4);
            bytes(e, &PAGE_DELAY, 5);
            bytes(e, &PAGE_FADE_START, 6);
            bytes(e, &PAGE_FADE_DURATION, 7);
            bytes(e, &request.origin, 8);
        })?;
        let sigma = PAGE_BLUR_POINTS * PAGE_SCALE;
        for (source, target, pipeline, step) in [
            (&drawn, &across, &renderer.blur, [1.0 / width as f32, 0.0]),
            (
                &across,
                &done,
                &renderer.straight,
                [0.0, 1.0 / height as f32],
            ),
        ] {
            renderer.pass(target, pipeline, |e| {
                unsafe { e.setFragmentTexture_atIndex(Some(source), 0) };
                bytes(e, &step, 0);
                bytes(e, &sigma, 1);
            })?;
        }
        Some((width, height, read_halves(&done, width, height)?))
    }

    fn render_halo(
        renderer: &Renderer,
        request: &PowerUpRequest,
        colors: &[[f32; 4]; 2],
        time: f32,
    ) -> Option<Arc<RenderImage>> {
        let frame = request.halo_frame();
        let width = ((frame.w * HALO_SCALE).ceil() as usize).max(1);
        let height = ((frame.h * HALO_SCALE).ceil() as usize).max(1);
        let drawn = renderer.texture(width, height, OLD_DRAWABLE)?;
        let done = renderer.texture(width, height, DELIVERED)?;
        let resolution = [frame.w, frame.h];
        let direction = 0i32;
        let dark = u8::from(request.dark);
        renderer.pass(&drawn, &renderer.halo, |e| {
            bytes(e, &resolution, 0);
            bytes(e, &direction, 1);
            slice(e, colors, 2);
            bytes(e, &dark, 3);
            bytes(e, &time, 4);
            bytes(e, &request.speed, 5);
            bytes(e, &HALO_DELAY, 6);
            bytes(e, &HALO_FADE_START, 7);
            bytes(e, &HALO_FADE_DURATION, 8);
            bytes(e, &HALO_INSET, 9);
            bytes(e, &request.corner_radius, 10);
        })?;
        let unblurred = 0f32;
        let still = [0f32; 2];
        renderer.pass(&done, &renderer.straight, |e| {
            unsafe { e.setFragmentTexture_atIndex(Some(&drawn), 0) };
            bytes(e, &still, 0);
            bytes(e, &unblurred, 1);
        })?;
        read(&done, width, height)
    }

    #[cfg(test)]
    pub(super) fn delivered_page_image(
        request: &PowerUpRequest,
        time: f32,
    ) -> Option<Arc<RenderImage>> {
        let renderer = Renderer::new()?;
        let colors: Vec<[f32; 4]> = request.palette.iter().copied().map(oklab).collect();
        render_page(&renderer, request, &colors, time)
    }

    #[cfg(test)]
    pub(super) fn delivered_halo_image(
        request: &PowerUpRequest,
        time: f32,
    ) -> Option<Arc<RenderImage>> {
        let renderer = Renderer::new()?;
        render_halo(&renderer, request, &halo_colors(&request.palette), time)
    }

    #[cfg(test)]
    pub(super) fn reference_page(
        request: &PowerUpRequest,
        time: f32,
    ) -> Option<(usize, usize, Vec<[f32; 4]>)> {
        let (width, height, mut pixels) =
            page_through_core_animation(request, time, OLD_DRAWABLE, PAGE_SCALE)?;
        for px in &mut pixels {
            let alpha = px[3];
            for channel in &mut px[..3] {
                *channel = if alpha > 0.0 { *channel / alpha } else { 0.0 };
            }
        }
        Some((width, height, pixels))
    }

    #[cfg(test)]
    pub(super) fn page_through_core_animation(
        request: &PowerUpRequest,
        time: f32,
        drawable: MTLPixelFormat,
        density: f32,
    ) -> Option<(usize, usize, Vec<[f32; 4]>)> {
        let renderer = Renderer::new()?;
        let colors: Vec<[f32; 4]> = request.palette.iter().copied().map(oklab).collect();
        let format = MTLPixelFormat::RGBA32Float;
        let page = pipeline(
            &renderer.device,
            &renderer.library,
            "powerUpFragment",
            true,
            drawable,
        )?;
        let blur = pipeline(
            &renderer.device,
            &renderer.library,
            "blurFragment",
            true,
            format,
        )?;
        let width = ((request.page[0] * density).ceil() as usize).max(1);
        let height = ((request.page[1] * density).ceil() as usize).max(1);
        let drawn = renderer.texture(width, height, drawable)?;
        let across = renderer.texture(width, height, format)?;
        let done = renderer.texture(width, height, format)?;
        let count = colors.len() as i32;
        let direction = 0i32;
        renderer.pass(&drawn, &page, |e| {
            bytes(e, &direction, 0);
            bytes(e, &count, 1);
            slice(e, &colors, 2);
            bytes(e, &time, 3);
            bytes(e, &request.speed, 4);
            bytes(e, &PAGE_DELAY, 5);
            bytes(e, &PAGE_FADE_START, 6);
            bytes(e, &PAGE_FADE_DURATION, 7);
            bytes(e, &request.origin, 8);
        })?;
        let sigma = PAGE_BLUR_POINTS * density;
        for (source, target, step) in [
            (&drawn, &across, [1.0 / width as f32, 0.0]),
            (&across, &done, [0.0, 1.0 / height as f32]),
        ] {
            renderer.pass(target, &blur, |e| {
                unsafe { e.setFragmentTexture_atIndex(Some(source), 0) };
                bytes(e, &step, 0);
                bytes(e, &sigma, 1);
            })?;
        }
        let mut pixels = vec![[0f32; 4]; width * height];
        let region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width,
                height,
                depth: 1,
            },
        };
        let pointer = NonNull::new(pixels.as_mut_ptr().cast::<std::ffi::c_void>())?;
        unsafe { done.getBytes_bytesPerRow_fromRegion_mipmapLevel(pointer, width * 16, region, 0) };
        Some((width, height, pixels))
    }

    pub fn play(renderer: &Renderer, request: &PowerUpRequest, clip: &Clip) {
        let colors: Vec<[f32; 4]> = request.palette.iter().copied().map(oklab).collect();
        let halo_colors = halo_colors(&request.palette);
        for index in 0u32.. {
            if !clip.wait_for_room() {
                return;
            }
            let time = shader_time(index);
            let page_live = time < PAGE_SECONDS;
            let halo_live = time <= HALO_SECONDS;
            if !page_live && !halo_live {
                clip.finish(time);
                return;
            }
            let frame = autoreleasepool(|_| PowerUpFrame {
                page: page_live
                    .then(|| render_page(renderer, request, &colors, time))
                    .flatten(),
                halo: halo_live
                    .then(|| render_halo(renderer, request, &halo_colors, time))
                    .flatten(),
                done: false,
                time,
            });
            clip.push(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_matches_the_old_conversion_for_white_and_black() {
        let white = oklab([1.0, 1.0, 1.0, 1.0]);
        assert!((white[0] - 1.0).abs() < 1e-3 && white[1].abs() < 1e-3 && white[2].abs() < 1e-3);
        let black = oklab([0.0, 0.0, 0.0, 0.5]);
        assert!(black[0].abs() < 1e-6);
        assert_eq!(black[3], 0.5);
    }

    #[test]
    fn the_halo_uses_the_first_two_palette_colours() {
        let one = [[0.2, 0.3, 0.4, 1.0]];
        assert_eq!(halo_colors(&one), [one[0], one[0]]);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod glow_pixels {
    use super::*;

    const BACKGROUND: f32 = 0.30;
    const DEEP_LEVELS: f32 = 4095.0;
    const LOW_PASS_POINTS: usize = 64;
    const FLAT_RUN_POINTS: usize = 32;
    const ROWS: [usize; 3] = [400, 560, 700];
    const OLD_APP_TIME: f32 = 0.6;
    const OLD_APP_ROW_Y: usize = 560;
    const OLD_APP_ROW: [f32; 24] = [
        0.0003, 0.0018, 0.0040, 0.0064, 0.0093, 0.0125, 0.0152, 0.0179, 0.0201, 0.0218, 0.0223,
        0.0223, 0.0223, 0.0223, 0.0223, 0.0218, 0.0198, 0.0176, 0.0152, 0.0123, 0.0093, 0.0064,
        0.0037, 0.0018,
    ];
    const OLD_APP_COLUMN_X: usize = 600;
    const OLD_APP_COLUMN: [f32; 20] = [
        0.0247, 0.0225, 0.0223, 0.0223, 0.0223, 0.0223, 0.0223, 0.0223, 0.0223, 0.0223, 0.0223,
        0.0223, 0.0223, 0.0223, 0.0223, 0.0223, 0.0210, 0.0174, 0.0113, 0.0049,
    ];

    fn request() -> PowerUpRequest {
        PowerUpRequest {
            key: "glow-pixels".into(),
            page: [1200.0, 800.0],
            halo: [274.0, 330.0, 652.0, 112.0],
            palette: vec![[0.565, 0.808, 0.004, 1.0]],
            dark: true,
            corner_radius: 22.0,
            speed: 1.0,
            origin: 0.5,
        }
    }

    struct Lifted {
        width: usize,
        height: usize,
        lift: Vec<f32>,
    }

    impl Lifted {
        fn magnified(
            texels: (usize, usize),
            page: [f32; 2],
            green_alpha: impl Fn(usize, usize) -> (f32, f32),
        ) -> Self {
            let (tw, th) = texels;
            let width = page[0] as usize;
            let height = page[1] as usize;
            let lift_at = |x: usize, y: usize| {
                let (g, a) = green_alpha(x, y);
                a * (g - BACKGROUND)
            };
            let mut lift = Vec::with_capacity(width * height);
            for y in 0..height {
                let fy = (y as f32 + 0.5) * th as f32 / page[1] - 0.5;
                let y0 = fy.floor().clamp(0.0, (th - 1) as f32) as usize;
                let y1 = (y0 + 1).min(th - 1);
                let ty = (fy - y0 as f32).clamp(0.0, 1.0);
                for x in 0..width {
                    let fx = (x as f32 + 0.5) * tw as f32 / page[0] - 0.5;
                    let x0 = fx.floor().clamp(0.0, (tw - 1) as f32) as usize;
                    let x1 = (x0 + 1).min(tw - 1);
                    let tx = (fx - x0 as f32).clamp(0.0, 1.0);
                    let top = lift_at(x0, y0) * (1.0 - tx) + lift_at(x1, y0) * tx;
                    let bottom = lift_at(x0, y1) * (1.0 - tx) + lift_at(x1, y1) * tx;
                    lift.push(top * (1.0 - ty) + bottom * ty);
                }
            }
            Lifted {
                width,
                height,
                lift,
            }
        }

        fn at(&self, x: usize, y: usize) -> f32 {
            self.lift[y * self.width + x]
        }
    }

    struct Glow {
        page: Option<Arc<gpui::RenderImage>>,
        size: [f32; 2],
    }

    impl gpui::Render for Glow {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement, Styled, StyledImage, px};
            gpui::div()
                .size_full()
                .bg(gpui::Rgba {
                    r: BACKGROUND,
                    g: BACKGROUND,
                    b: BACKGROUND,
                    a: 1.0,
                })
                .children(self.page.clone().map(|page| {
                    gpui::img(page)
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(self.size[0]))
                        .h(px(self.size[1]))
                        .object_fit(gpui::ObjectFit::Fill)
                }))
        }
    }

    fn window_green(
        cx: &mut gpui::HeadlessAppContext,
        page: Option<Arc<gpui::RenderImage>>,
        deep_color: bool,
    ) -> image::Rgba32FImage {
        use gpui::{AppContext, px};
        let size = request().page;
        let bounds = gpui::Bounds::new(
            gpui::point(px(0.0), px(0.0)),
            gpui::size(px(size[0]), px(size[1])),
        );
        let handle = cx
            .update(|cx| {
                cx.open_window(
                    gpui::WindowOptions {
                        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                        focus: false,
                        show: false,
                        deep_color,
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| Glow { page, size }),
                )
            })
            .expect("a window opens");
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, _| window.refresh())
            .expect("the window is open");
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, _| {
            window.render_to_float_image(1.0)
        })
        .expect("the window is open")
        .expect("the window renders in float")
    }

    fn composited(time: f32, deep_color: bool) -> Lifted {
        let request = request();
        let page = metal::delivered_page_image(&request, time).expect("the page glow renders");
        let mut cx = gpui::HeadlessAppContext::with_platform(
            Arc::new(gpui::NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let glow = window_green(&mut cx, Some(page), deep_color);
        let bare = window_green(&mut cx, None, deep_color);
        let width = request.page[0] as usize;
        let height = request.page[1] as usize;
        let scale = glow.width() as usize / width;
        assert!(scale >= 1 && glow.height() as usize == height * scale);
        let mut lift = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for dy in 0..scale {
                    for dx in 0..scale {
                        let at = ((x * scale + dx) as u32, (y * scale + dy) as u32);
                        sum += glow.get_pixel(at.0, at.1).0[1] - bare.get_pixel(at.0, at.1).0[1];
                    }
                }
                lift.push(sum / (scale * scale) as f32);
            }
        }
        Lifted {
            width,
            height,
            lift,
        }
    }

    fn reference(time: f32) -> Lifted {
        let request = request();
        let (w, h, rgba) = metal::reference_page(&request, time).expect("the reference renders");
        Lifted::magnified((w, h), request.page, |x, y| {
            let px = rgba[y * w + x];
            (px[1], px[3])
        })
    }

    fn worst_low_passed_error(delivered: &Lifted, reference: &Lifted, n: usize) -> f32 {
        let (w, h) = (delivered.width, delivered.height);
        let mut sums = vec![0f64; (w + 1) * (h + 1)];
        for y in 0..h {
            for x in 0..w {
                let error = f64::from(delivered.at(x, y) - reference.at(x, y));
                sums[(y + 1) * (w + 1) + x + 1] =
                    error + sums[y * (w + 1) + x + 1] + sums[(y + 1) * (w + 1) + x]
                        - sums[y * (w + 1) + x];
            }
        }
        let mut worst = 0f64;
        for y in 0..=h - n {
            for x in 0..=w - n {
                let total = sums[(y + n) * (w + 1) + x + n]
                    - sums[y * (w + 1) + x + n]
                    - sums[(y + n) * (w + 1) + x]
                    + sums[y * (w + 1) + x];
                worst = worst.max((total / (n * n) as f64).abs());
            }
        }
        worst as f32 * DEEP_LEVELS
    }

    fn tallest_flat_step(delivered: &Lifted, reference: &Lifted) -> f32 {
        let level = |v: f32| ((BACKGROUND + v) * DEEP_LEVELS).round();
        let mut tallest = 0f32;
        for y in ROWS {
            let mut start = 0;
            for x in 1..=delivered.width {
                if x == delivered.width
                    || level(delivered.at(x, y)) != level(delivered.at(start, y))
                {
                    if x - start >= FLAT_RUN_POINTS {
                        let rise = (reference.at(x - 1, y) - reference.at(start, y)).abs();
                        tallest = tallest.max(rise * DEEP_LEVELS);
                    }
                    start = x;
                }
            }
        }
        tallest
    }

    #[test]
    fn the_page_glow_is_as_smooth_as_the_old_apps_in_a_deep_color_window() {
        for time in [0.6f32, 1.0, 1.6] {
            let delivered = composited(time, true);
            let reference = reference(time);
            let banding = worst_low_passed_error(&delivered, &reference, LOW_PASS_POINTS);
            let flat = tallest_flat_step(&delivered, &reference);
            eprintln!(
                "t={time}: low-passed error {banding:.2} and flat step {flat:.2} deep levels"
            );
            assert!(
                banding <= 1.5,
                "at {time}s the delivered glow sits {banding:.2} deep levels off the smooth glow in a {LOW_PASS_POINTS}pt patch: it bands"
            );
            assert!(
                flat <= 2.0,
                "at {time}s the delivered glow holds one level while the smooth glow climbs {flat:.2} deep levels: a visible step"
            );
        }
    }

    #[test]
    fn an_eight_bit_window_bands_the_page_glow() {
        let time = 1.0;
        let delivered = composited(time, false);
        let reference = reference(time);
        let banding = worst_low_passed_error(&delivered, &reference, LOW_PASS_POINTS);
        let flat = tallest_flat_step(&delivered, &reference);
        eprintln!(
            "8-bit window: low-passed error {banding:.2} and flat step {flat:.2} deep levels"
        );
        assert!(
            banding > 1.5 || flat > 2.0,
            "an 8-bit window is expected to band the glow: {banding:.2} / {flat:.2}"
        );
    }

    const PEAK_TIME: f32 = 0.25;
    const ALPHA_LEVELS_AT_LEAST: usize = 250;
    const STRETCH: f32 = 28.0;
    const DISPLAY_LEVELS: f32 = 255.0;

    fn half_to_f32(bits: u16) -> f32 {
        let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
        let exponent = i32::from((bits >> 10) & 0x1f);
        let mantissa = f32::from(bits & 0x3ff);
        sign * match exponent {
            0 => mantissa * 2f32.powi(-24),
            31 => f32::INFINITY,
            _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
        }
    }

    fn delivered_texels(time: f32) -> (usize, usize, Vec<[f32; 4]>) {
        let request = request();
        let image = metal::delivered_page_image(&request, time).expect("the page glow renders");
        let size = image.size(0);
        let (w, h) = (size.width.0 as usize, size.height.0 as usize);
        let bytes = image.as_bytes(0).expect("the delivered pixels");
        let texels = if image.is_half_float() {
            bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|px| {
                    let channel = |i: usize| half_to_f32(u16::from_le_bytes([px[i], px[i + 1]]));
                    [channel(0), channel(2), channel(4), channel(6)]
                })
                .collect()
        } else {
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|px| {
                    let channel = |i: usize| f32::from(px[i]) / 255.0;
                    [channel(2), channel(1), channel(0), channel(3)]
                })
                .collect()
        };
        (w, h, texels)
    }

    #[test]
    fn the_delivered_glow_keeps_far_more_than_25_alpha_levels_at_its_peak() {
        let (_, _, texels) = delivered_texels(PEAK_TIME);
        let mut levels: Vec<u32> = texels
            .iter()
            .filter(|px| px[3] > 0.0)
            .map(|px| px[3].to_bits())
            .collect();
        levels.sort_unstable();
        levels.dedup();
        let peak = texels.iter().map(|px| px[3]).fold(0.0, f32::max);
        eprintln!(
            "at {PEAK_TIME}s the delivered glow peaks at alpha {peak:.4} with {} distinct alpha levels",
            levels.len()
        );
        assert!(
            levels.len() >= ALPHA_LEVELS_AT_LEAST,
            "the delivered glow has only {} alpha levels up to its peak of {peak:.4}: it can't carry a smooth fade",
            levels.len()
        );
    }

    #[test]
    fn the_delivered_glow_shows_no_dither_pattern_at_28x_contrast() {
        for time in [PEAK_TIME, 0.6, 1.6, 2.8] {
            let (w, h, texels) = delivered_texels(time);
            let (rw, rh, truth) =
                metal::reference_page(&request(), time).expect("the reference renders");
            assert_eq!((w, h), (rw, rh));
            let lift = |px: &[f32; 4]| px[3] * (px[1] - BACKGROUND);
            let stretched: Vec<f32> = texels
                .iter()
                .zip(&truth)
                .map(|(ours, smooth)| (lift(ours) - lift(smooth)) * STRETCH * DISPLAY_LEVELS)
                .collect();
            let worst = stretched.iter().fold(0f32, |m, e| m.max(e.abs()));
            let rms =
                (stretched.iter().map(|e| e * e).sum::<f32>() / stretched.len() as f32).sqrt();
            eprintln!(
                "t={time}: stretched x{STRETCH}, the delivered glow is off the smooth one by {rms:.3} levels RMS, {worst:.3} at worst"
            );
            assert!(
                worst <= 1.5 && rms <= 0.25,
                "at {time}s, stretched x{STRETCH}, the delivered glow carries a pattern of {rms:.2} levels RMS ({worst:.2} at worst) that the smooth glow doesn't"
            );
        }
    }

    #[test]
    fn the_glow_in_a_deep_window_has_the_old_apps_shape_and_reach() {
        let shown = composited(OLD_APP_TIME, true);
        for (i, old) in OLD_APP_ROW.iter().enumerate() {
            let ours = shown.at(i * 50, OLD_APP_ROW_Y);
            assert!(
                (ours - old).abs() <= 0.0035,
                "row {OLD_APP_ROW_Y} at x={}: the window lifts {ours:.4}, the old app {old:.4}",
                i * 50
            );
        }
        for (i, old) in OLD_APP_COLUMN.iter().enumerate() {
            let ours = shown.at(OLD_APP_COLUMN_X, 300 + i * 25);
            assert!(
                (ours - old).abs() <= 0.0035,
                "column {OLD_APP_COLUMN_X} at y={}: the window lifts {ours:.4}, the old app {old:.4}",
                300 + i * 25
            );
        }
    }

    #[test]
    fn the_page_glow_has_the_old_apps_shape_and_reach() {
        let reference = reference(OLD_APP_TIME);
        for (i, old) in OLD_APP_ROW.iter().enumerate() {
            let ours = reference.at(i * 50, OLD_APP_ROW_Y);
            assert!(
                (ours - old).abs() <= 0.0035,
                "row {OLD_APP_ROW_Y} at x={}: ours lifts {ours:.4}, the old app {old:.4}",
                i * 50
            );
        }
        for (i, old) in OLD_APP_COLUMN.iter().enumerate() {
            let ours = reference.at(OLD_APP_COLUMN_X, 300 + i * 25);
            assert!(
                (ours - old).abs() <= 0.0035,
                "column {OLD_APP_COLUMN_X} at y={}: ours lifts {ours:.4}, the old app {old:.4}",
                300 + i * 25
            );
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod rays {
    use std::time::{Duration, Instant};

    use super::*;

    const RETINA: f32 = 2.0;
    const DISPLAY_LEVELS: f32 = 255.0;
    const RAY_FRAMES: [u32; 5] = [12, 24, 36, 60, 96];
    const RAYS_AT_LEAST: f32 = 0.02;
    const MISS_OF_RAYS_AT_MOST: f32 = 0.25;
    const DISPLAY_TICK: Duration = Duration::from_micros(16_667);
    const TICKS: u32 = 1_000;
    const HALF_FLOAT_STEP_SLACK: f32 = 0.15;
    const RENDER_DEADLINE: Duration = Duration::from_secs(60);

    fn request(key: &str) -> PowerUpRequest {
        PowerUpRequest {
            key: key.into(),
            page: [1200.0, 800.0],
            halo: [274.0, 330.0, 652.0, 112.0],
            palette: vec![[181.0 / 255.0, 85.0 / 255.0, 107.0 / 255.0, 1.0]],
            dark: true,
            corner_radius: 22.0,
            speed: 1.0,
            origin: 0.5,
        }
    }

    fn half_to_f32(bits: u16) -> f32 {
        let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
        let exponent = i32::from((bits >> 10) & 0x1f);
        let mantissa = f32::from(bits & 0x3ff);
        sign * match exponent {
            0 => mantissa * 2f32.powi(-24),
            31 => f32::INFINITY,
            _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
        }
    }

    struct Texels {
        width: usize,
        height: usize,
        premultiplied: Vec<[f32; 4]>,
    }

    fn shown(image: &gpui::RenderImage) -> Texels {
        let size = image.size(0);
        let (width, height) = (size.width.0 as usize, size.height.0 as usize);
        assert!(
            image.is_half_float(),
            "the page glow arrives in half floats"
        );
        let bytes = image.as_bytes(0).expect("the delivered pixels");
        let premultiplied = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|px| {
                let channel = |i: usize| half_to_f32(u16::from_le_bytes([px[i], px[i + 1]]));
                let alpha = channel(6);
                [
                    channel(0) * alpha,
                    channel(2) * alpha,
                    channel(4) * alpha,
                    alpha,
                ]
            })
            .collect();
        Texels {
            width,
            height,
            premultiplied,
        }
    }

    fn through_core_animation(
        request: &PowerUpRequest,
        time: f32,
        drawable: objc2_metal::MTLPixelFormat,
        density: f32,
        grid: (usize, usize),
    ) -> Texels {
        let (width, height, pixels) =
            metal::page_through_core_animation(request, time, drawable, density)
                .expect("the page renders through the old app's steps");
        let (gw, gh) = grid;
        let fx = width / gw;
        let fy = height / gh;
        assert!(fx >= 1 && fy >= 1 && fx * gw == width && fy * gh == height);
        let mut premultiplied = vec![[0f32; 4]; gw * gh];
        for y in 0..height {
            for x in 0..width {
                let cell = &mut premultiplied[(y / fy) * gw + x / fx];
                for c in 0..4 {
                    cell[c] += pixels[y * width + x][c] / (fx * fy) as f32;
                }
            }
        }
        Texels {
            width: gw,
            height: gh,
            premultiplied,
        }
    }

    fn old_app(request: &PowerUpRequest, time: f32, grid: (usize, usize)) -> Texels {
        through_core_animation(request, time, metal::OLD_DRAWABLE, RETINA, grid)
    }

    fn without_the_drawable(request: &PowerUpRequest, time: f32, grid: (usize, usize)) -> Texels {
        through_core_animation(
            request,
            time,
            objc2_metal::MTLPixelFormat::RGBA32Float,
            PAGE_SCALE,
            grid,
        )
    }

    fn rms_levels(a: &Texels, b: &Texels) -> f32 {
        assert_eq!((a.width, a.height), (b.width, b.height));
        let sum: f64 = a
            .premultiplied
            .iter()
            .zip(&b.premultiplied)
            .map(|(p, q)| (0..3).map(|c| f64::from(p[c] - q[c]).powi(2)).sum::<f64>() / 3.0)
            .sum();
        (sum / a.premultiplied.len() as f64).sqrt() as f32 * DISPLAY_LEVELS
    }

    fn compare(image: &gpui::RenderImage, time: f32) -> (f32, f32) {
        let request = request("rays");
        let ours = shown(image);
        let grid = (ours.width, ours.height);
        let old = old_app(&request, time, grid);
        let smooth = without_the_drawable(&request, time, grid);
        let rays = rms_levels(&old, &smooth);
        let miss = rms_levels(&ours, &old);
        eprintln!(
            "t={time:.3}: the old app's rays stand {rays:.4} levels RMS off a glow drawn without its 8-bit drawable; ours misses the old app by {miss:.4}"
        );
        (rays, miss)
    }

    #[test]
    fn the_page_glow_carries_the_old_apps_rays() {
        for index in RAY_FRAMES {
            let time = shader_time(index);
            let image =
                metal::delivered_page_image(&request("rays"), time).expect("the page glow renders");
            let (rays, miss) = compare(&image, time);
            assert!(
                rays >= RAYS_AT_LEAST,
                "at {time}s the old app's 8-bit drawable leaves only {rays:.4} levels of rays: the reference lost them"
            );
            assert!(
                miss <= rays * MISS_OF_RAYS_AT_MOST,
                "at {time}s the glow misses the old app's rays by {miss:.4} levels RMS, against rays of {rays:.4}"
            );
        }
    }

    #[test]
    fn the_halo_keeps_the_old_apps_eight_bit_alpha_steps() {
        let request = request("rays-halo");
        for time in [0.3f32, 0.4, 0.5] {
            let image = metal::delivered_halo_image(&request, time).expect("the halo renders");
            let texels = shown(&image);
            let lit = texels.premultiplied.iter().filter(|px| px[3] > 0.0).count();
            let off_step = texels
                .premultiplied
                .iter()
                .map(|px| {
                    let steps = px[3] * DISPLAY_LEVELS;
                    (steps - steps.round()).abs()
                })
                .fold(0f32, f32::max);
            eprintln!(
                "t={time}: {lit} halo texels lit, alpha at most {off_step:.4} of a step off the old app's 1/255 steps"
            );
            assert!(lit > 0, "at {time}s the halo drew nothing");
            assert!(
                off_step <= HALF_FLOAT_STEP_SLACK,
                "at {time}s a halo alpha sits {off_step:.4} of a step between the old app's 8-bit steps"
            );
        }
    }

    #[test]
    fn the_rays_play_on_the_old_apps_sixtieths() {
        let player = Player::default();
        let request = request("rays-timing");
        let start = Instant::now() + Duration::from_secs(1);
        let mut checked = Vec::new();
        for tick in 0..TICKS {
            let frame = player
                .frame_at(&request, start + DISPLAY_TICK * tick)
                .expect("the intro runs");
            if let Some(page) = frame.page.as_ref() {
                let index = (frame.time / FRAME_SECONDS).round() as u32;
                if RAY_FRAMES.contains(&index) && !checked.contains(&index) {
                    assert!(
                        (frame.time - shader_time(index)).abs() < 1e-6,
                        "frame {index} was drawn at {}s, off the old app's 1/60 s clock",
                        frame.time
                    );
                    let (rays, miss) = compare(page, frame.time);
                    assert!(
                        miss <= rays * MISS_OF_RAYS_AT_MOST,
                        "frame {index} shown at display tick {tick} misses the old app's rays by {miss:.4} against {rays:.4}"
                    );
                    checked.push(index);
                }
            }
            if checked.len() == RAY_FRAMES.len() || frame.done {
                break;
            }
            assert!(
                player.wait_for_next_frame(&request.key, Instant::now() + RENDER_DEADLINE),
                "the worker rendered no next frame within {RENDER_DEADLINE:?}"
            );
        }
        assert_eq!(
            checked, RAY_FRAMES,
            "the intro skipped ray frames the old app draws"
        );
    }
}

#[cfg(all(test, target_os = "macos"))]
mod glow_timing {
    use std::time::{Duration, Instant};

    use ardia_ui::ntp::power_up::PAGE_SECONDS;

    use super::*;

    const DISPLAY_TICK: Duration = Duration::from_micros(8_333);
    const TICK_JITTER_MICROS: [i64; 4] = [0, 1_000, -1_000, 500];
    const STALL_AT_TICK: usize = 90;
    const STALL: Duration = Duration::from_millis(150);
    const RENDER_DEADLINE: Duration = Duration::from_secs(60);

    fn request(key: &str) -> PowerUpRequest {
        PowerUpRequest {
            key: key.into(),
            page: [400.0, 300.0],
            halo: [100.0, 120.0, 200.0, 60.0],
            palette: vec![[0.565, 0.808, 0.004, 1.0]],
            dark: true,
            corner_radius: 22.0,
            speed: 1.0,
            origin: 0.5,
        }
    }

    fn drawn(frame: &PowerUpFrame) -> bool {
        frame.page.is_some() || frame.halo.is_some() || frame.done
    }

    fn sixtieths(time: f32) -> u32 {
        let steps = time / FRAME_SECONDS;
        assert!(
            (steps - steps.round()).abs() < 1e-3,
            "a frame was drawn at {time}s, between the old app's 1/60 s steps"
        );
        steps.round() as u32
    }

    fn display_tick(start: Instant, tick: usize) -> Instant {
        let jitter = TICK_JITTER_MICROS[tick % TICK_JITTER_MICROS.len()];
        let mut at = start + DISPLAY_TICK * tick as u32;
        if tick >= STALL_AT_TICK {
            at += STALL;
        }
        if jitter >= 0 {
            at + Duration::from_micros(jitter as u64)
        } else {
            at - Duration::from_micros(jitter.unsigned_abs())
        }
    }

    fn rendered_ahead(player: &Player, key: &str) {
        assert!(
            player.wait_for_next_frame(key, Instant::now() + RENDER_DEADLINE),
            "{key}: the worker rendered no next frame within {RENDER_DEADLINE:?}"
        );
    }

    fn first_drawn_frame(player: &Player, key: &str) -> Duration {
        let request = request(key);
        let asked = Instant::now();
        let _ = player.frame_at(&request, asked).expect("the intro starts");
        rendered_ahead(player, key);
        let frame = player
            .frame_at(&request, Instant::now())
            .expect("the intro runs");
        assert!(frame.page.is_some(), "{key} showed no first frame");
        asked.elapsed()
    }

    #[test]
    fn the_intro_shows_every_old_app_frame_in_sixtieths_and_pauses_through_a_stall() {
        let player = Player::default();
        let key = "glow-timing";
        let request = request(key);
        let start = Instant::now() + Duration::from_secs(1);
        let mut changes: Vec<(usize, u32)> = Vec::new();
        for tick in 0..2_000 {
            let frame = player
                .frame_at(&request, display_tick(start, tick))
                .expect("the intro runs");
            if drawn(&frame) {
                let index = sixtieths(frame.time);
                if changes.last().is_none_or(|&(_, last)| last != index) {
                    changes.push((tick, index));
                }
                if frame.done {
                    break;
                }
            }
            rendered_ahead(&player, key);
        }
        assert_eq!(changes.first().map(|&(_, index)| index), Some(0));
        for pair in changes.windows(2) {
            let ((before_tick, before), (tick, after)) = (pair[0], pair[1]);
            assert_eq!(
                after,
                before + 1,
                "at display tick {tick} the glow jumped from frame {before} to {after}: it skipped frames the old app would have drawn"
            );
            let refreshes = tick - before_tick;
            if tick == STALL_AT_TICK {
                assert!(
                    refreshes <= 2,
                    "after the stall the glow waited {refreshes} refreshes to move on"
                );
            } else {
                assert_eq!(
                    refreshes, 2,
                    "at display tick {tick} frame {after} came {refreshes} refreshes after frame {before}; the old 60 fps view changes every other 120 Hz refresh"
                );
            }
        }
        let last = changes.last().map_or(0, |&(_, index)| index);
        assert!(
            shader_time(last) >= PAGE_SECONDS,
            "the intro ended at frame {last}, before the old app's {PAGE_SECONDS}s"
        );
    }

    #[test]
    fn a_window_test_never_takes_an_intro_tests_player() {
        let player = Player::default();
        let key = "glow-owner";
        let start = Instant::now() + Duration::from_secs(1);
        player
            .frame_at(&request(key), start)
            .expect("the intro starts");
        let _ = super::frame(&request("window-test-tab"));
        rendered_ahead(&player, key);
        assert!(
            player
                .running
                .lock()
                .as_ref()
                .is_some_and(|running| running.key == key),
            "another test's new tab took the intro test's player"
        );
    }

    #[test]
    fn a_second_intro_reuses_the_compiled_shaders() {
        let player = Player::default();
        let first = first_drawn_frame(&player, "glow-reuse-a");
        let second = first_drawn_frame(&player, "glow-reuse-b");
        let compile = Instant::now();
        let _ = metal::Renderer::new();
        eprintln!(
            "first intro drew after {first:?}, the second after {second:?}; compiling the shaders takes {:?}",
            compile.elapsed()
        );
        assert_eq!(
            player
                .renderers_made
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "every intro compiled the power-up shaders again"
        );
    }

    #[test]
    fn wait_for_room_wakes_immediately_on_cancel_without_polling() {
        let clip = Arc::new(Clip::default());
        for i in 0..=RENDERED_AHEAD {
            clip.push(PowerUpFrame {
                page: None,
                halo: None,
                done: false,
                time: i as f32,
            });
        }
        let waiter = Arc::clone(&clip);
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let _ = tx.send(waiter.wait_for_room());
        });
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        clip.cancel();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(false));
        handle.join().unwrap();
    }
}
