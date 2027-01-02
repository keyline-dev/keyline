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

use std::sync::{LazyLock, Mutex, PoisonError};

use anyhow::{Result, anyhow, bail};
use skia_safe::{Canvas, Image, ImageInfo, gpu};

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

/// The process's GPU, opened by the first render that wants it; `None` when
/// none could be. Each context keeps its own copy of every photo it draws,
/// so there's one, and renders take turns: drawing takes it milliseconds,
/// and the slow part, encoding, happens after a turn.
static GPU: LazyLock<Option<Mutex<Gpu>>> = LazyLock::new(|| {
    let mut gpu = open()?;
    // Room for every photo kept decoded, a third more with its smaller
    // copies, so none is uploaded again; Skia's own limit otherwise.
    let photos = crate::render::photo_cache_bytes() / 3 * 4;
    let limit = gpu.context.resource_cache_limit().max(photos);
    gpu.context.set_resource_cache_limit(limit);
    Some(Mutex::new(gpu))
});

/// A GPU context and whatever must outlive it.
struct Gpu {
    context: gpu::DirectContext,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    _vulkan: vulkan::Handles,
}

// SAFETY: Skia's contexts must not be used by two threads at once, but may be
// used by one after another (only OpenGL's are bound to a thread, and this is
// Metal or Vulkan, whose objects are free-threaded). `Gpu` is only reached
// through `GPU`'s mutex, and nothing that refers to the context leaves
// `render`: the surface is dropped before the lock, and the image returned
// is in main memory.
unsafe impl Send for Gpu {}

/// Draws a `w`×`h` image on the GPU, or returns `Ok(None)` when the machine
/// has no usable one (callers use the CPU).
///
/// # Errors
/// `draw`'s, or when the GPU is present but drawing or reading back fails.
pub fn render(w: i32, h: i32, draw: impl FnOnce(&Canvas) -> Result<()>) -> Result<Option<Image>> {
    pooled(|| on_gpu(w, h, draw))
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

/// [`render`], its temporary objects not yet freed.
fn on_gpu(w: i32, h: i32, draw: impl FnOnce(&Canvas) -> Result<()>) -> Result<Option<Image>> {
    let Some(gpu) = &*GPU else {
        return Ok(None);
    };
    let mut gpu = gpu.lock().unwrap_or_else(PoisonError::into_inner);
    let mut surface = gpu::surfaces::render_target(
        &mut gpu.context,
        gpu::Budgeted::Yes,
        &ImageInfo::new_n32_premul((w, h), None),
        None,
        gpu::SurfaceOrigin::TopLeft,
        None,
        false,
        None,
    )
    .ok_or_else(|| anyhow!("can't allocate a {w}×{h} GPU surface"))?;
    draw(surface.canvas())?;
    surface
        .image_snapshot()
        .make_raster_image(&mut gpu.context, None)
        .ok_or_else(|| anyhow!("reading the GPU render back failed"))
        .map(Some)
}

/// Whether this machine can render on the GPU (opens it).
pub fn available() -> bool {
    GPU.is_some()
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
    let context = gpu::direct_contexts::make_metal(&backend, None)?;
    Some(Gpu { context })
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn open() -> Option<Gpu> {
    let (handles, context) = vulkan::open()?;
    Some(Gpu {
        context,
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
    /// must outlive it, so they live next to it for the thread's lifetime.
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
