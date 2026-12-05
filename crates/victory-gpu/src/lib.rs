//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

#[cfg(windows)]
mod ambient;
#[cfg(all(windows, feature = "diagnostics"))]
mod book;
#[cfg(all(windows, feature = "diagnostics"))]
mod capture;
#[cfg(windows)]
mod compose;
pub mod console;
#[cfg(all(windows, feature = "diagnostics"))]
mod copystat;
#[cfg(windows)]
mod cores;
pub(crate) mod descriptor;
pub mod device;
#[cfg(windows)]
mod draw;
pub(crate) mod dxgi;
#[cfg(windows)]
pub mod external;
#[cfg(all(windows, feature = "diagnostics"))]
mod faultbook;
pub(crate) mod fence;
pub mod frame;
#[cfg(windows)]
mod framegen;
#[cfg(all(windows, feature = "diagnostics"))]
mod gpuvm;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod indirect;
#[cfg(windows)]
mod inplace;
#[cfg(windows)]
mod jobs;
#[cfg(windows)]
mod lightprobe;
pub(crate) mod list;
#[cfg(windows)]
mod material_demand;
#[cfg(windows)]
mod memory;
#[cfg(windows)]
mod mip_bias;
pub mod object;
#[cfg(windows)]
mod pillarbox;
#[cfg(windows)]
pub mod pipeline;
#[cfg(windows)]
mod card_pool;
#[cfg(windows)]
mod pool;
#[cfg(all(windows, feature = "diagnostics"))]
mod popwatch;
#[cfg(windows)]
#[cfg(windows)]
mod port_cbv;
#[cfg(windows)]
pub mod port_descriptors;
#[cfg(windows)]
mod port_heap;
#[cfg(windows)]
mod port_journal;
#[cfg(windows)]
#[cfg(windows)]
mod primitive;
pub(crate) mod query;
pub(crate) mod queue;
#[cfg(all(windows, feature = "diagnostics"))]
pub mod replay;
#[cfg(windows)]
mod pull;
#[cfg(windows)]
mod residency;
pub mod resource;
pub mod root;
#[cfg(windows)]
mod safecopy;
#[cfg(windows)]
mod sampler;
#[cfg(windows)]
pub mod shader_cache;
#[cfg(windows)]
mod shadow;
pub(crate) mod signature;
mod switch;
#[cfg(windows)]
mod tdr;
#[cfg(windows)]
mod texback;
#[cfg(windows)]
mod texlate;
#[cfg(windows)]
#[cfg(windows)]
mod texture;
#[cfg(windows)]
pub mod timeline;
#[cfg(windows)]
#[cfg(windows)]
mod upload;
mod waits;
#[cfg(windows)]
mod watch;

mod clock;
#[cfg(feature = "diagnostics")]
mod probe;
#[cfg(windows)]
mod records;
#[cfg(windows)]
pub mod um;

#[cfg(windows)]
pub use host::on_failure;
/// `victory node-probe` (see `host::node_test`).
#[cfg(windows)]
pub use host::node_test::standalone as node_probe;

/// What the frame is at (`copystat::phase`), for the sampling profiler.
#[cfg(all(windows, feature = "diagnostics"))]
pub fn frame_phase() -> u32 {
    copystat::phase()
}

static WORLD_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a frame of 500 draws or more has been presented: the world, past
/// the menus and loading screens.
pub fn world_shown() -> bool {
    WORLD_SHOWN.load(std::sync::atomic::Ordering::Relaxed)
}

/// At a present: the draws run on the host so far.
#[cfg(windows)]
pub(crate) fn world_frame(drawn: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if drawn.saturating_sub(LAST.swap(drawn, Relaxed)) >= 500 {
        WORLD_SHOWN.store(true, Relaxed);
    }
}

/// Frames the title has begun (its frame waits that ended), for logs.
pub fn frames_begun() -> u64 {
    frame::current()
}

pub(crate) fn two(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}
#[cfg(windows)]
pub use inplace::{
    page_shown_at, title_memory_freeing, title_memory_section, title_memory_section_gone,
    title_memory_view,
};
#[cfg(windows)]
pub use watch::{
    Remapping, kernel_writing, reading as kernel_will_read, stream_aliases, stream_completed,
    title_memory_allocated, title_memory_freed, title_memory_remapped, title_memory_remapping,
    title_memory_unmapping, writing as kernel_will_write,
};

/// Gives the key guide its text: a box in the lower right corner of what is
/// shown, over the title's picture. F1 shows and hides it while one of our
/// windows has the focus; it starts hidden. With `VICTORY_KEY_GUIDE=1` it is
/// shown for the first 15 s of rows, and `title` alone for 4 s after each
/// change of it; `always` shows it until F1 hides it. [`key_guide_notice`]
/// shows `title` alone whatever it says, but for `0`.
///
/// `title` names the layout ("Keyboard and mouse, on foot"). A row is the
/// pad's button ("RB"), the key ("Q") and what it does; the first 24 are
/// shown, with a "..." line if there are more. Letters are shown as capitals,
/// and texts too long for their column (12, 18 and 36 letters) are cut. No
/// rows: nothing is shown.
///
/// Any thread may call it at any time, as often as it likes: the same text
/// again is compared and no more, other text is copied and shown within a
/// tenth of a second. It never waits for the card or for a frame. Before the
/// first call with rows nothing of the guide runs. The key is only looked at
/// here; `victory-hle` keeps it from the title. (Does nothing on other systems than Windows.)
pub fn key_guide(title: &str, rows: &[(String, String, String)]) {
    #[cfg(windows)]
    host::guide::key_guide(title, rows);
    #[cfg(not(windows))]
    let _ = (title, rows);
}

/// Shows the key guide's title alone for 4 s, for a change nobody may miss (the
/// keys do something else now), unless the whole guide is shown or
/// `VICTORY_KEY_GUIDE` is `0`. Any thread, as [`key_guide`].
pub fn key_guide_notice() {
    #[cfg(windows)]
    host::guide::notice();
}

/// The whole guide is shown for a menu of the caller's, or no longer. From the
/// first call on F1 is the caller's alone. Any thread, as [`key_guide`].
pub fn key_guide_menu(open: bool) {
    #[cfg(windows)]
    host::guide::menu(open);
    #[cfg(not(windows))]
    let _ = open;
}

/// The key layout in use (keyboard and mouse play): logged when it changes,
/// and on the panel's last line.
pub fn panel_keys(layout: &'static str) {
    static LAST: std::sync::Mutex<Option<&str>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.replace(layout) != Some(layout) {
        tracing::debug!(layout, "keyboard and mouse play: the key layout");
    }
    #[cfg(windows)]
    host::panel_keys(layout);
}
