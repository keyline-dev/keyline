//! GPU rendering: Metal on macOS, Vulkan on Linux and Windows. Renders use
//! the GPU by default and fall back to the CPU when no GPU can be opened
//! (headless CI, containers, missing drivers).
//!
//! The CPU path stays the reference: it's byte-identical on every machine,
//! so tests and reference images use it. GPU output can differ slightly
//! between drivers.
//!
//! Opening a GPU means calling platform C APIs, so this is the one module
//! allowed `unsafe`; every block says why it holds.
#![allow(unsafe_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use skia_safe::{Canvas, Image, ImageInfo, gpu};

use crate::telemetry::{self, Stage};

/// Which rasterizer draws final renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    /// The GPU, falling back to the CPU when none can be opened.
    #[default]
    Gpu,
    /// Always the CPU: reproducible to the byte, used by tests.
    Cpu,
}

impl std::str::FromStr for Backend {
    type Err = anyhow::Error;

    /// `--renderer`: `gpu` or `cpu`.
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "gpu" => Ok(Backend::Gpu),
            "cpu" => Ok(Backend::Cpu),
            other => bail!("--renderer must be gpu or cpu, not {other:?}"),
        }
    }
}

/// The process's GPU. Each context keeps its own copy of every photo it
/// draws, so there's one, and renders take turns: drawing takes it
/// milliseconds, and the slow parts, decoding and encoding, happen before and
/// after a turn.
static GPU: Device = Device::new(open, Duration::from_secs(10));

/// A GPU that opens when first wanted, opens again when it's lost, and frees
/// its memory when nothing is drawn.
struct Device {
    open: fn() -> Option<Gpu>,
    /// How long what it holds may go unused before it's freed.
    idle: Duration,
    /// Whether the machine has one, once it's been tried.
    found: OnceLock<bool>,
    /// Bytes it held when its last turn ended.
    held: AtomicUsize,
    turn: Mutex<Turn>,
}

/// What a render holds while it's its turn.
struct Turn {
    /// `None` until opened, and after it was lost.
    gpu: Option<Gpu>,
    /// When the last turn ended.
    used: Option<Instant>,
    /// Whether a thread is waiting to free what goes unused.
    sweeping: bool,
}

/// A GPU context and whatever must outlive it.
struct Gpu {
    context: gpu::DirectContext,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    _vulkan: vulkan::Handles,
}

// SAFETY: Skia's contexts must not be used by two threads at once, but may be
// used by one after another (only OpenGL's are bound to a thread, and this is
// Metal or Vulkan, whose objects are free-threaded). `Gpu` is only reached
// through `Device::turn`'s mutex, and nothing that refers to the context
// leaves `Device::render`: the surface is dropped before the lock, and the
// image returned is in main memory.
unsafe impl Send for Gpu {}

/// Draws a `w`×`h` image on the GPU, or returns `Ok(None)` when the machine
/// has none or it can't (callers use the CPU). `draw` runs again when the GPU
/// was lost the first time, and holds up every other render while it runs.
///
/// # Errors
/// `draw`'s.
pub fn render(w: i32, h: i32, draw: impl FnMut(&Canvas) -> Result<()>) -> Result<Option<Image>> {
    GPU.render(w, h, draw)
}

/// What the GPU holds after its last turn, in bytes: mostly its own copies
/// of the photos it drew.
pub(crate) fn held_bytes() -> usize {
    GPU.held.load(Ordering::Relaxed)
}

/// Whether this machine can render on the GPU (opens it).
pub fn available() -> bool {
    GPU.available()
}

impl Device {
    const fn new(open: fn() -> Option<Gpu>, idle: Duration) -> Self {
        Device {
            open,
            idle,
            found: OnceLock::new(),
            held: AtomicUsize::new(0),
            turn: Mutex::new(Turn {
                gpu: None,
                used: None,
                sweeping: false,
            }),
        }
    }

    fn turn(&self) -> MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`available`], without waiting for a turn once it's known.
    fn available(&self) -> bool {
        *self.found.get_or_init(|| {
            let gpu = pooled(self.open);
            let found = gpu.is_some();
            self.turn().gpu = gpu;
            found
        })
    }

    /// [`render`].
    fn render(
        &'static self,
        w: i32,
        h: i32,
        mut draw: impl FnMut(&Canvas) -> Result<()>,
    ) -> Result<Option<Image>> {
        if !self.available() {
            return Ok(None);
        }
        let waiting = telemetry::stage(Stage::Wait);
        let mut turn = self.turn();
        drop(waiting);
        let drawn = pooled(|| {
            // Once more on a new context when this one is lost: the GPU was
            // reset or unplugged, or its driver updated.
            for _ in 0..2 {
                if turn.gpu.is_none() {
                    turn.gpu = (self.open)();
                }
                let Some(gpu) = &mut turn.gpu else {
                    return Ok(None);
                };
                let drawn = on_gpu(&mut gpu.context, w, h, &mut draw);
                if !gpu.context.abandoned() {
                    return drawn;
                }
                turn.gpu = None;
            }
            Ok(None)
        });
        turn.used = Some(Instant::now());
        self.note_held(&turn);
        if !turn.sweeping {
            let sweep = thread::Builder::new().name("gpu-idle".into());
            turn.sweeping = sweep.spawn(|| self.free_unused()).is_ok();
        }
        drawn
    }

    fn note_held(&self, turn: &Turn) {
        let usage = turn.gpu.as_ref().map(|g| g.context.resource_cache_usage());
        let bytes = usage.map_or(0, |u| u.resource_bytes);
        self.held.store(bytes, Ordering::Relaxed);
    }

    /// Frees what has gone unused for `idle`, until that's everything; the
    /// next render starts it again.
    fn free_unused(&self) {
        loop {
            thread::sleep(self.idle);
            let mut turn = self.turn();
            let quiet = turn.used.is_none_or(|used| used.elapsed() >= self.idle);
            if let Some(gpu) = &mut turn.gpu {
                let age = if quiet { Duration::ZERO } else { self.idle };
                pooled(|| {
                    gpu.context.perform_deferred_cleanup(age, None);
                });
            }
            self.note_held(&turn);
            if quiet {
                turn.sweeping = false;
                return;
            }
        }
    }
}

/// Runs `f`, then frees the temporary objects Metal made in it, which
/// otherwise live until their thread ends.
#[cfg(target_os = "macos")]
fn pooled<T>(f: impl FnOnce() -> T) -> T {
    objc2::rc::autoreleasepool(|_| f())
}

#[cfg(not(target_os = "macos"))]
fn pooled<T>(f: impl FnOnce() -> T) -> T {
    f()
}

/// One try at [`render`]: `None` when the context can't, for lack of memory,
/// a canvas wider than it takes, or because it's lost.
fn on_gpu(
    context: &mut gpu::DirectContext,
    w: i32,
    h: i32,
    draw: impl FnOnce(&Canvas) -> Result<()>,
) -> Result<Option<Image>> {
    let Some(mut surface) = gpu::surfaces::render_target(
        context,
        gpu::Budgeted::Yes,
        &ImageInfo::new_n32_premul((w, h), None),
        None,
        gpu::SurfaceOrigin::TopLeft,
        None,
        false,
        None,
    ) else {
        return Ok(None);
    };
    draw(surface.canvas())?;
    let image = surface
        .image_snapshot()
        .make_raster_image(&mut *context, None);
    // Out of memory, Skia leaves out what didn't fit and goes on.
    Ok(image.filter(|_| !context.oomed()))
}

/// Lets `context` keep every photo kept decoded, a third more with its smaller
/// copies, so none is uploaded again; at least Skia's own limit.
fn with_room(mut context: gpu::DirectContext) -> gpu::DirectContext {
    let photos = crate::photos::memory_bytes() / 3 * 4;
    let limit = context.resource_cache_limit().max(photos);
    context.set_resource_cache_limit(limit);
    context
}

#[cfg(target_os = "macos")]
fn open() -> Option<Gpu> {
    use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice};

    let device = MTLCreateSystemDefaultDevice()?;
    let queue = device.newCommandQueue()?;
    // SAFETY: `device` and `queue` are live Metal objects for the whole
    // call; `BackendContext::new` retains both and releases them on drop,
    // and the DirectContext takes its own references.
    let backend = unsafe {
        gpu::mtl::BackendContext::new(
            objc2::rc::Retained::as_ptr(&device).cast(),
            objc2::rc::Retained::as_ptr(&queue).cast(),
        )
    };
    let context = with_room(gpu::direct_contexts::make_metal(&backend, None)?);
    Some(Gpu { context })
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn open() -> Option<Gpu> {
    let (handles, context) = vulkan::open()?;
    Some(Gpu {
        context: with_room(context),
        _vulkan: handles,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn open() -> Option<Gpu> {
    None
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod vulkan {
    use std::ffi::c_void;

    use ash::vk::{self, Handle as _};
    use skia_safe::gpu::{self, vk::GetProcOf};

    /// The loader, instance and device the Skia context was made from; they
    /// must outlive it, so they live next to it.
    // ponytail: ash destroys nothing on drop, so each lost GPU leaves its
    // instance and device behind; destroy them if GPUs are ever lost often.
    pub struct Handles {
        _entry: ash::Entry,
        _instance: ash::Instance,
        _device: ash::Device,
    }

    /// Opens the first GPU with a graphics queue, headless (no window).
    pub fn open() -> Option<(Handles, gpu::DirectContext)> {
        // SAFETY: loads the system's Vulkan loader library; the returned
        // entry keeps it loaded for as long as it lives (inside `Handles`).
        let entry = unsafe { ash::Entry::load() }.ok()?;
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let create = vk::InstanceCreateInfo::default().application_info(&app);
        // SAFETY: `create` is a valid, fully initialized create-info with no
        // layers or extensions; `app` outlives the call.
        let instance = unsafe { entry.create_instance(&create, None) }.ok()?;
        // SAFETY: `instance` is live.
        let devices = unsafe { instance.enumerate_physical_devices() }.ok()?;
        // Prefer real GPUs; a software Vulkan (e.g. Mesa lavapipe) runs on
        // the CPU and is slower than Skia's own CPU renderer.
        let rank = |pd: vk::PhysicalDevice| {
            // SAFETY: `pd` comes from this live instance.
            match unsafe { instance.get_physical_device_properties(pd) }.device_type {
                vk::PhysicalDeviceType::DISCRETE_GPU => 0,
                vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
                vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
                vk::PhysicalDeviceType::CPU => 9,
                _ => 3,
            }
        };
        let mut devices: Vec<_> = devices.into_iter().filter(|pd| rank(*pd) < 9).collect();
        devices.sort_by_key(|pd| rank(*pd));
        let (physical, family) = devices.into_iter().find_map(|pd| {
            // SAFETY: `pd` comes from this live instance.
            let families = unsafe { instance.get_physical_device_queue_family_properties(pd) };
            families
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                .and_then(|i| u32::try_from(i).ok())
                .map(|i| (pd, i))
        })?;
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&priorities)];
        let device_info = vk::DeviceCreateInfo::default().queue_create_infos(&queues);
        // SAFETY: `physical` belongs to `instance`; `device_info` and the
        // arrays it points to outlive the call.
        let device = unsafe { instance.create_device(physical, &device_info, None) }.ok()?;
        // SAFETY: queue 0 of `family` was requested in `device_info`.
        let queue = unsafe { device.get_device_queue(family, 0) };

        // Skia resolves Vulkan's entry points while making the context, so
        // the lookup (which borrows `entry` and `instance`) ends with this block.
        let context = {
            let get_proc = |of: GetProcOf| -> *const c_void {
                // SAFETY: Skia asks only for Vulkan entry points by valid,
                // NUL-terminated names, for the instance and device we created.
                let f = unsafe {
                    match of {
                        GetProcOf::Instance(i, name) => {
                            entry.get_instance_proc_addr(vk::Instance::from_raw(i as u64), name)
                        }
                        GetProcOf::Device(d, name) => {
                            instance.get_device_proc_addr(vk::Device::from_raw(d as u64), name)
                        }
                    }
                };
                f.map_or(std::ptr::null(), |f| f as *const c_void)
            };
            let builder = gpu::vk::BackendContext::new_builder(
                instance.handle().as_raw() as _,
                physical.as_raw() as _,
                device.handle().as_raw() as _,
                (queue.as_raw() as _, family as usize),
                &get_proc,
                None,
            );
            // SAFETY: every handle is live and belongs together (instance →
            // physical device → device → queue of `family`), and they outlive
            // the context because `Handles` is stored beside it.
            let backend = unsafe { builder.build() };
            gpu::direct_contexts::make_vulkan(&backend, None)
        }?;
        Some((
            Handles {
                _entry: entry,
                _instance: instance,
                _device: device,
            },
            context,
        ))
    }
}

#[cfg(test)]
mod tests;
