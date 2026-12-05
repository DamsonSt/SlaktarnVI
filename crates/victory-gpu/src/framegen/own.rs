//! A prototype (`VICTORY_FG_OWN=1` beside `VICTORY_FIDELITYFX_FRAMEGEN=1`):
//! AMD's frame generation with a presentation of our own in place of AMD's
//! proxy swap chain. The generator is dispatched into the present's own list,
//! on a plain swap chain; a thread of ours then presents the generated frame
//! and, half a frame time later, the real one. The submitting thread waits for
//! neither, only when the presenting one is two pairs behind.
//!
//! The frame without the interface plane is given to the generator as the
//! "HUD-less" colour, so what is drawn over it is not moved with the world.
//!
//! shortcut: an RGBA8 frame of the swap chain's size; no V-Sync.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{DXGI_PRESENT, IDXGISwapChain3};
use windows::core::Interface;

use super::*;
use crate::host::{HostList, transition};

/// The swap chain's back buffers: three pairs, a generated and a real one.
pub(crate) const BUFFERS: u32 = 6;
/// Presents that may be waiting for the thread before the next is recorded.
const BEHIND: usize = 2;
const DISPATCH: u64 = 0x20003;
/// What configuring answers without AMD's swap chain: its last step hands the
/// settings to that chain. What the generator itself needs (the HUD-less
/// colour) it has taken before.
const NO_PROXY: u32 = 3;
const FFX_UNORDERED_ACCESS: u32 = 1 << 1;
const FFX_USAGE_UAV: u32 = 1 << 1;

#[repr(C)]
struct Dispatch {
    header: Header,
    list: *mut c_void,
    color: Resource,
    output: [Resource; 4],
    count: u32,
    reset: bool,
    transfer: u32,
    luminance: [f32; 2],
    rect: [i32; 4],
    id: u64,
}

const _: () = {
    use std::mem::offset_of;
    assert!(offset_of!(Dispatch, color) == 24);
    assert!(offset_of!(Dispatch, count) == 264);
    assert!(offset_of!(Dispatch, rect) == 284);
    assert!(offset_of!(Dispatch, id) == 304);
    assert!(size_of::<Dispatch>() == 312);
};

/// `VICTORY_FG_OWN` (off): this presentation, where frame generation is on.
pub(crate) fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    super::enabled() && *ON.get_or_init(|| switch("VICTORY_FG_OWN", false))
}

struct Job {
    /// A generated frame goes before the real one.
    generated: bool,
    /// The queue's fence value when the frames' drawing is done.
    ready: u64,
    half: Duration,
    interval: u32,
    flags: DXGI_PRESENT,
    made: Instant,
}

#[derive(Default)]
struct Waiting {
    jobs: VecDeque<Job>,
    busy: bool,
    stop: bool,
}

#[derive(Default)]
struct Line {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

impl Line {
    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Until no more than `most` presents wait or are being made.
    fn at_most(&self, most: usize) {
        let mut w = self.lock();
        while w.jobs.len() + usize::from(w.busy) > most {
            w = self.changed.wait(w).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Sleeps until `until`, or until the submitting thread is about to wait
    /// for us.
    fn sleep(&self, until: Instant) {
        let mut w = self.lock();
        while !w.stop && w.jobs.len() < BEHIND {
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                break;
            };
            w = self
                .changed
                .wait_timeout(w, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

struct Ends {
    chain: IDXGISwapChain3,
    queue: ID3D12CommandQueue,
    drawn: ID3D12Fence,
    shown: ID3D12Fence,
}

// SAFETY: D3D12 queues and fences are free-threaded; the swap chain's
// presents are all made by the one thread that holds this.
unsafe impl Send for Ends {}

/// A fence of the queue, waited for on another thread.
struct Waited(ID3D12Fence);

// SAFETY: fences are free-threaded.
unsafe impl Send for Waited {}

impl Waited {
    fn wait(&self, value: u64) {
        // SAFETY: a live fence; without an event the call itself waits.
        let _ = unsafe { self.0.SetEventOnCompletion(value, Default::default()) };
    }
}

fn presenter(line: Arc<Line>, ends: Ends, tell: mpsc::Sender<(u64, Instant, bool)>) {
    let drawn = Waited(ends.drawn.clone());
    let mut shown = 0u64;
    let mut last: Option<Instant> = None;
    loop {
        let job = {
            let mut w = line.lock();
            loop {
                if let Some(job) = w.jobs.pop_front() {
                    w.busy = true;
                    break job;
                }
                if w.stop {
                    return;
                }
                w = line.changed.wait(w).unwrap_or_else(|e| e.into_inner());
            }
        };
        let mut present = |real: bool| {
            // SAFETY: a live swap chain, presented by this thread alone.
            let status = unsafe { ends.chain.Present(job.interval, job.flags) };
            if status.is_err() {
                tracing::warn!(?status, "FSR FG own: a present failed");
            }
            shown += 1;
            // SAFETY: a live queue and fence.
            if unsafe { ends.queue.Signal(&ends.shown, shown) }.is_ok() {
                let _ = tell.send((shown, job.made, real));
            }
        };
        if job.generated {
            drawn.wait(job.ready);
            // No sooner after the frame before than most of half a frame.
            if let Some(last) = last {
                line.sleep(last + job.half * 9 / 10);
            }
            let turned = Instant::now();
            present(false);
            line.sleep(turned + job.half);
        }
        present(true);
        last = Some(Instant::now());
        line.lock().busy = false;
        line.changed.notify_all();
    }
}

/// Says every five seconds how the frames came out of the queue: the time of
/// each present's passing, which is as near the screen as we can see.
fn meter(fence: Waited, told: mpsc::Receiver<(u64, Instant, bool)>) {
    let mut since = Instant::now();
    let mut last: Option<Instant> = None;
    let mut before = 0.0f64;
    let (mut shown, mut real, mut gaps, mut change, mut gap_count, mut lag) =
        (0u32, 0u32, 0.0, 0.0, 0u32, 0.0);
    while let Ok((value, made, is_real)) = told.recv() {
        fence.wait(value);
        let now = Instant::now();
        if let Some(last) = last {
            let gap = now.duration_since(last).as_secs_f64() * 1e3;
            if gap < 250.0 {
                gaps += gap;
                change += (gap - before).abs();
                before = gap;
                gap_count += 1;
            }
        }
        last = Some(now);
        shown += 1;
        if is_real {
            real += 1;
            lag += now.duration_since(made).as_secs_f64() * 1e3;
        }
        let secs = since.elapsed().as_secs_f64();
        if secs >= 5.0 {
            tracing::info!(
                "FSR FG own: {:.1} real fps, {:.1} shown; {:.2} ms apart, changing by {:.2} ms; real frame out after {:.2} ms",
                f64::from(real) / secs,
                f64::from(shown) / secs,
                gaps / f64::from(gap_count.max(1)),
                change / f64::from(gap_count.max(1)),
                lag / f64::from(real.max(1)),
            );
            super::SHOWN.store((f64::from(shown) / secs).round() as u32, Ordering::Relaxed);
            (shown, real, gaps, change, gap_count, lag) = (0, 0, 0.0, 0.0, 0, 0.0);
            since = now;
        }
    }
}

struct Textures {
    display: [u32; 2],
    /// The finished real frame, as the generator reads it.
    color: ID3D12Resource,
    /// What it writes.
    output: ID3D12Resource,
}

pub(crate) struct Own {
    api: &'static Api,
    generator: Option<Context>,
    key: Option<Key>,
    textures: Option<Textures>,
    next_id: u64,
    last_frame: u64,
    armed: bool,
    held: Option<Inputs>,
    queue: ID3D12CommandQueue,
    chain: IDXGISwapChain3,
    drawn: ID3D12Fence,
    drawn_value: u64,
    line: Arc<Line>,
    thread: Option<JoinHandle<()>>,
    /// The next back buffer to draw into, counted while presents wait.
    next: u32,
    frame_ms: f64,
    last_present: Option<Instant>,
}

impl Own {
    pub(crate) fn new(
        device: &ID3D12Device,
        queue: &ID3D12CommandQueue,
        chain: &IDXGISwapChain3,
    ) -> Option<Self> {
        let api = API.get()?;
        // SAFETY: plain object creation on our device.
        let (drawn, shown) = unsafe {
            (
                device
                    .CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE)
                    .ok()?,
                device
                    .CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE)
                    .ok()?,
            )
        };
        let line = Arc::new(Line::default());
        let (tell, told) = mpsc::channel();
        let ends = Ends {
            chain: chain.clone(),
            queue: queue.clone(),
            drawn: drawn.clone(),
            shown: shown.clone(),
        };
        let metered = Waited(shown);
        std::thread::Builder::new()
            .name("fg-own-meter".into())
            .spawn(move || meter(metered, told))
            .ok()?;
        let served = line.clone();
        let thread = std::thread::Builder::new()
            .name("fg-own-present".into())
            .spawn(move || {
                // (A name for the whole value: the closure takes it as one.)
                let ends = ends;
                presenter(served, ends, tell)
            })
            .ok()?;
        tracing::info!("FSR FG own: AMD's generator with our own presentation (a prototype)");
        Some(Self {
            api,
            generator: None,
            key: None,
            textures: None,
            next_id: 0,
            last_frame: 0,
            armed: false,
            held: None,
            queue: queue.clone(),
            chain: chain.clone(),
            drawn,
            drawn_value: 0,
            line,
            thread: Some(thread),
            next: 0,
            frame_ms: 0.0,
            last_present: None,
        })
    }

    /// The back buffer the coming present's real frame is drawn into.
    pub(crate) fn index(&mut self) -> u32 {
        self.line.at_most(BEHIND);
        let w = self.line.lock();
        if w.jobs.is_empty() && !w.busy {
            // SAFETY: a live swap chain that nothing is presenting.
            self.next = unsafe { self.chain.GetCurrentBackBufferIndex() };
        }
        self.next
    }

    /// Every present made: before the swap chain or the generator changes.
    pub(crate) fn flush(&self) {
        self.line.at_most(0);
    }

    pub(crate) fn take_held(&mut self) -> Option<Inputs> {
        self.held.take()
    }

    /// After the frame was drawn into back buffer `index` (left in present
    /// state): records the generation into `list`. The generated frame then
    /// takes that buffer and the real one the next. True if it did.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &mut self,
        device: &ID3D12Device,
        list: &HostList,
        index: u32,
        buffers: u32,
        display: [u32; 2],
        format: DXGI_FORMAT,
        frame: u64,
        scene: Option<(&ID3D12Resource, D3D12_RESOURCE_STATES)>,
    ) -> bool {
        let input = take_inputs().filter(|i| {
            i.frame
                .render
                .into_iter()
                .zip(display)
                .all(|(r, d)| r > 0 && r <= d)
        });
        let Some(input) = input.filter(|_| format == DXGI_FORMAT_R8G8B8A8_UNORM) else {
            self.armed = false;
            ARMED.store(false, Ordering::Relaxed);
            return false;
        };
        let wanted = (
            display,
            input.frame.render,
            input.frame.flags & MOTION_DEPTH_FLAGS,
        );
        if let Some(key) = remade(self.key, wanted, grows()) {
            self.renew(device, key);
        }
        if self.textures.as_ref().is_none_or(|t| t.display != display) {
            self.flush();
            crate::host::settle_for_present();
            self.textures = textures(device, display);
        }
        let (Some(generator), Some(textures)) = (&self.generator, &self.textures) else {
            return false;
        };
        let (Ok(this), Ok(next)) = (
            // SAFETY: indices within the chain's buffers.
            unsafe { self.chain.GetBuffer::<ID3D12Resource>(index) },
            unsafe { self.chain.GetBuffer::<ID3D12Resource>((index + 1) % buffers) },
        ) else {
            return false;
        };
        for kept in [&textures.color, &textures.output, &this, &next] {
            list.keep(kept);
        }
        let reset = input.frame.reset || !self.armed || self.last_frame + 1 != frame;
        const PRESENT: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PRESENT;
        const SOURCE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
        const DEST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;
        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        // SAFETY: an open list; every resource lives through it.
        unsafe {
            list.list.ResourceBarrier(&[
                transition(&this, PRESENT, SOURCE),
                transition(&textures.color, READ, DEST),
            ]);
            list.list.CopyResource(&textures.color, &this);
        }
        let mut barriers = vec![transition(&textures.color, DEST, READ)];
        let scene = scene.filter(|(texture, _)| {
            // SAFETY: a live resource.
            let d = unsafe { texture.GetDesc() };
            [d.Width as u32, d.Height] == display
        });
        if let Some((texture, state)) = scene
            && state != READ
        {
            barriers.push(transition(texture, state, READ));
        }
        let depth = read(list, &input.depth, input.frame.depth_desc, &mut barriers);
        let motion = read(list, &input.motion, input.frame.motion_desc, &mut barriers);
        // SAFETY: as above.
        unsafe { list.list.ResourceBarrier(&barriers) };
        let picture = |texture: &ID3D12Resource, usage: u32, state: u32| Resource {
            resource: texture.as_raw(),
            description: [TEXTURE_2D, RGBA8_UNORM, display[0], display[1], 1, 1, 0, usage],
            state,
        };
        let none = Resource {
            resource: null_mut(),
            description: [0; 8],
            state: 0,
        };
        let rect = [0, 0, display[0] as i32, display[1] as i32];
        let mut config = Configure {
            header: header(CONFIGURE),
            swapchain: null_mut(),
            present_callback: null(),
            present_user: null_mut(),
            generate_callback: None,
            generate_user: null_mut(),
            enabled: true,
            allow_async: false,
            hudless: scene.map_or(none, |(texture, _)| picture(texture, 0, FFX_COMPUTE_READ)),
            flags: 0,
            only_generated: false,
            rect,
            id: self.next_id,
        };
        let mut code = generator.configure(&mut config);
        if code == NO_PROXY {
            code = OK;
        }
        let mut step = "configure";
        if code == OK {
            step = "prepare";
            let mut prepare = Prepare {
                header: header(PREPARE),
                id: self.next_id,
                flags: 0,
                list: list.list.as_raw(),
                render: input.frame.render,
                jitter: input.frame.jitter,
                scale: input.frame.motion_scale,
                time_ms: input.frame.frame_time_ms,
                reset,
                camera: input.frame.camera,
                depth,
                motion,
                camera_position: [0.0; 3],
                camera_up: [0.0, 1.0, 0.0],
                camera_right: [1.0, 0.0, 0.0],
                camera_forward: [0.0, 0.0, 1.0],
            };
            code = generator.dispatch(&mut prepare.header);
        }
        if code == OK {
            step = "generate";
            let mut dispatch = Dispatch {
                header: header(DISPATCH),
                list: list.list.as_raw(),
                color: picture(&textures.color, 0, FFX_COMPUTE_READ),
                output: [
                    picture(&textures.output, FFX_USAGE_UAV, FFX_UNORDERED_ACCESS),
                    none,
                    none,
                    none,
                ],
                count: 1,
                reset,
                transfer: 0,
                luminance: [0.0; 2],
                rect,
                id: self.next_id,
            };
            code = generator.dispatch(&mut dispatch.header);
        }
        self.held = Some(input);
        let made = code == OK;
        // The generated frame into this buffer, the real one into the next;
        // without one this buffer keeps the real frame.
        let mut after = Vec::new();
        if let Some((texture, state)) = scene
            && state != READ
        {
            after.push(transition(texture, READ, state));
        }
        // SAFETY: as above.
        unsafe {
            if made {
                after.push(transition(&textures.output, WRITE, SOURCE));
                after.push(transition(&this, SOURCE, DEST));
                after.push(transition(&textures.color, READ, SOURCE));
                after.push(transition(&next, PRESENT, DEST));
                list.list.ResourceBarrier(&after);
                list.list.CopyResource(&this, &textures.output);
                list.list.CopyResource(&next, &textures.color);
                list.list.ResourceBarrier(&[
                    transition(&textures.output, SOURCE, WRITE),
                    transition(&this, DEST, PRESENT),
                    transition(&textures.color, SOURCE, READ),
                    transition(&next, DEST, PRESENT),
                ]);
            } else {
                after.push(transition(&this, SOURCE, PRESENT));
                list.list.ResourceBarrier(&after);
            }
        }
        if !made {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(
                || tracing::warn!(code, step, "FSR FG own: the generator refused a frame"),
            );
            self.armed = false;
            ARMED.store(false, Ordering::Relaxed);
            return false;
        }
        if !self.armed {
            ARMED.store(true, Ordering::Relaxed);
        }
        self.armed = true;
        self.last_frame = frame;
        self.next_id += 1;
        true
    }

    /// The list the frame was drawn in has gone to the queue: its presents.
    pub(crate) fn submit(&mut self, generated: bool, interval: u32, flags: DXGI_PRESENT) {
        let now = Instant::now();
        if let Some(last) = self.last_present {
            let mut ms = now.duration_since(last).as_secs_f64() * 1e3;
            if ms < 250.0 {
                if self.frame_ms > 0.0 {
                    ms = ms.min(2.0 * self.frame_ms);
                    self.frame_ms = 0.9 * self.frame_ms + 0.1 * ms;
                } else {
                    self.frame_ms = ms;
                }
            }
        }
        self.last_present = Some(now);
        self.drawn_value += 1;
        // SAFETY: a live queue and fence.
        if let Err(e) = unsafe { self.queue.Signal(&self.drawn, self.drawn_value) } {
            tracing::warn!(error = %e, "FSR FG own: no signal behind the frame");
        }
        let count: u32 = if generated { 2 } else { 1 };
        self.next = (self.next + count) % BUFFERS;
        self.line.lock().jobs.push_back(Job {
            generated,
            ready: self.drawn_value,
            half: Duration::from_secs_f64((self.frame_ms / 2.0).clamp(0.5, 100.0) / 1e3),
            interval,
            flags,
            made: now,
        });
        self.line.changed.notify_all();
    }

    fn renew(&mut self, device: &ID3D12Device, key: Key) {
        self.flush();
        if self.generator.is_some() {
            crate::host::settle_for_present();
        }
        self.generator = None;
        self.key = Some(key);
        self.next_id = 0;
        self.armed = false;
        let (screen, render, flags) = key;
        let mut backend = BackendDx12 {
            header: header(BACKEND_DX12),
            device: device.as_raw(),
        };
        let mut version = Version {
            header: Header {
                kind: VERSION,
                next: &mut backend.header,
            },
            version: (4 << 22) | 2,
        };
        let mut provider = ProviderOverride {
            header: Header {
                kind: OVERRIDE_VERSION,
                next: &mut version.header,
            },
            id: self.api.generator,
        };
        let mut args = Create {
            header: Header {
                kind: CREATE,
                next: &mut provider.header,
            },
            flags,
            display: screen,
            max_render: render,
            format: RGBA8_UNORM,
        };
        match Context::create(self.api, &mut args.header) {
            Ok(context) => {
                tracing::info!(?screen, ?render, "FSR FG own: generator");
                self.generator = Some(context);
            }
            Err(code) => tracing::warn!(code, ?screen, ?render, "FSR FG own: no generator"),
        }
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        self.flush();
        self.line.lock().stop = true;
        self.line.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if self.generator.is_some() {
            crate::host::settle_for_present();
        }
    }
}

/// The generator's input and output at `display` size, each in the state it
/// rests in.
fn textures(device: &ID3D12Device, display: [u32; 2]) -> Option<Textures> {
    let make = |flags, state| {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: u64::from(display[0]),
            Height: display[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: plain resource creation on our device.
        unsafe {
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                state,
                None,
                &mut texture,
            )
        }
        .inspect_err(|e| tracing::warn!(error = %e, "FSR FG own: no texture"))
        .ok()?;
        texture
    };
    Some(Textures {
        display,
        color: make(
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        )?,
        output: make(
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )?,
    })
}
