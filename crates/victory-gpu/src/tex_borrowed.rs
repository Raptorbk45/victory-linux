//! Borrowed Vulkan images behind vkd3d: the handles and entry points that
//! `tex_in_place` and `tex_permute` use to create an image bound to title
//! memory and wrap it for D3D12.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::OnceLock;

use victory_formats::in_place::Shape;
use victory_formats::texture::Dimension;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, Interface};

pub(crate) const IID_DEVICE_EXT1: GUID = GUID::from_u128(0x099a73fd_2199_4f45_bf48_0eb86f6fdb65);
pub(crate) const IID_INTEROP3: GUID = GUID::from_u128(0x22a70184_a6a4_4c24_bf97_7d6df9f12d8a);

// vtable slots (deps/vkd3d/include/vkd3d_device_vkd3d_ext.idl; IUnknown is 0..3)
pub(crate) const EXT_GET_VULKAN_HANDLES: usize = 3;
pub(crate) const EXT1_CREATE_BORROWED: usize = 10;
pub(crate) const INTEROP3_GET_HEAP_INFO: usize = 20;

pub(crate) type GetVulkanHandles =
    unsafe extern "system" fn(*mut c_void, *mut usize, *mut usize, *mut usize) -> HRESULT;
pub(crate) type CreateBorrowed =
    unsafe extern "system" fn(*mut c_void, *const D3D12_RESOURCE_DESC1, u64, *mut *mut c_void) -> HRESULT;
pub(crate) type GetHeapInfo =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u64, *mut u64, *mut u32) -> HRESULT;

#[repr(C)]
pub(crate) struct ImageCreateInfo {
    pub(crate) s_type: u32,
    pub(crate) next: *const c_void,
    pub(crate) flags: u32,
    pub(crate) image_type: u32,
    pub(crate) format: u32,
    pub(crate) extent: [u32; 3],
    pub(crate) mip_levels: u32,
    pub(crate) array_layers: u32,
    pub(crate) samples: u32,
    pub(crate) tiling: u32,
    pub(crate) usage: u32,
    pub(crate) sharing: u32,
    pub(crate) queue_family_count: u32,
    pub(crate) queue_families: *const u32,
    pub(crate) initial_layout: u32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct MemoryRequirements {
    pub(crate) size: u64,
    pub(crate) alignment: u64,
    pub(crate) type_bits: u32,
}

pub(crate) type CreateImage =
    unsafe extern "system" fn(usize, *const ImageCreateInfo, *const c_void, *mut u64) -> i32;
pub(crate) type DestroyImage = unsafe extern "system" fn(usize, u64, *const c_void);
pub(crate) type ImageRequirements = unsafe extern "system" fn(usize, u64, *mut MemoryRequirements);
pub(crate) type BindImage = unsafe extern "system" fn(usize, u64, u64, u64) -> i32;
pub(crate) type GetDeviceProcAddr = unsafe extern "system" fn(usize, *const u8) -> *const c_void;

pub(crate) const STRUCTURE_IMAGE_CREATE_INFO: u32 = 14;
pub(crate) const IMAGE_TYPE_2D: u32 = 1;
pub(crate) const SAMPLE_COUNT_1: u32 = 1;
pub(crate) const TILING_OPTIMAL: u32 = 0;
pub(crate) const USAGE_TRANSFER_SRC: u32 = 0x1;
pub(crate) const USAGE_SAMPLED: u32 = 0x4;
pub(crate) const CREATE_MUTABLE_FORMAT: u32 = 0x8;

pub(crate) struct Vk {
    pub(crate) device: usize,
    pub(crate) ext1: usize,
    pub(crate) interop3: usize,
    pub(crate) create_image: CreateImage,
    pub(crate) destroy_image: DestroyImage,
    pub(crate) requirements: ImageRequirements,
    pub(crate) bind: BindImage,
}

pub(crate) fn vk() -> Option<&'static Vk> {
    static VK: OnceLock<Option<Vk>> = OnceLock::new();
    VK.get_or_init(|| {
        let device = &crate::host::host()?.device;
        let unknown: windows::core::IUnknown = device.cast().ok()?;
        let mut ext1 = std::ptr::null_mut();
        let mut interop3 = std::ptr::null_mut();
        // SAFETY: COM queries on a live device.
        unsafe {
            let vt = windows::core::Interface::vtable(&unknown);
            if (vt.QueryInterface)(unknown.as_raw(), &IID_DEVICE_EXT1, &mut ext1).is_err()
                || (vt.QueryInterface)(unknown.as_raw(), &IID_INTEROP3, &mut interop3).is_err()
            {
                return None;
            }
        }
        let (mut instance, mut physical, mut vk_device) = (0usize, 0usize, 0usize);
        // SAFETY: slot 3 of ID3D12DeviceExt is GetVulkanHandles.
        unsafe {
            let get: GetVulkanHandles = method(ext1, EXT_GET_VULKAN_HANDLES);
            if get(ext1, &mut instance, &mut physical, &mut vk_device).is_err() {
                return None;
            }
        }
        let proc_addr: GetDeviceProcAddr = crate::um::vulkan_symbol(c"vkGetDeviceProcAddr")?;
        let load = |name: &std::ffi::CStr| {
            // SAFETY: a live device and a NUL-terminated name.
            let at = unsafe { proc_addr(vk_device, name.as_ptr().cast()) };
            (!at.is_null()).then_some(at)
        };
        // SAFETY: each pointer is the named entry point with the declared signature.
        let v = unsafe {
            Vk {
                device: vk_device,
                ext1: ext1 as usize,
                interop3: interop3 as usize,
                create_image: std::mem::transmute(load(c"vkCreateImage")?),
                destroy_image: std::mem::transmute(load(c"vkDestroyImage")?),
                requirements: std::mem::transmute(load(c"vkGetImageMemoryRequirements")?),
                bind: std::mem::transmute(load(c"vkBindImageMemory")?),
            }
        };
        let _ = (instance, physical);
        Some(v)
    })
    .as_ref()
    .or_else(|| {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(target: "victory_gpu::tex_borrowed", "borrowed images: vkd3d's Vulkan handles not reached");
        });
        None
    })
}

/// # Safety
/// `this` is a live COM object whose vtable has a method of type `T` at `slot`.
pub(crate) unsafe fn method<T: Copy>(this: *mut c_void, slot: usize) -> T {
    // SAFETY: as the caller promises.
    unsafe {
        let table = *(this as *const *const usize);
        std::mem::transmute_copy(&*table.add(slot))
    }
}

pub(crate) fn shape(desc: &[u32; 14]) -> Shape {
    // `ResourceDesc` (resource.rs:87, `#[repr(C)]`) as words: dimension 0,
    // pad 1, alignment 2-3, width 4-5, height 6, depth_or_array | mips << 16 7,
    // format 8, sample_count 9, sample_quality 10, layout 11, flags 12, pad 13.
    // Only 2D can be in place; anything else just has to make `pick` refuse.
    Shape {
        dimension: if desc[0] == 3 { Dimension::Tex2d } else { Dimension::Tex3d },
        width: desc[4],
        height: desc[6],
        depth_or_array: desc[7] & 0xffff,
        mips: desc[7] >> 16,
        format: desc[8],
        samples: desc[9],
        layout: desc[11],
        flags: desc[12],
    }
}

/// Dropped on the thread that finishes submissions once none begun before
/// may still read it: the resource first (vkd3d leaves a borrowed image),
/// then the image.
pub(crate) struct Owned(pub(crate) Option<ID3D12Resource>, pub(crate) u64);

impl Drop for Owned {
    fn drop(&mut self) {
        drop(self.0.take());
        if let Some(vk) = vk() {
            // SAFETY: our image; its resource is gone and no submission reads it.
            unsafe { (vk.destroy_image)(vk.device, self.1, std::ptr::null()) };
        }
    }
}

/// References held on a live COM object (an AddRef/Release pair).
pub(crate) fn refs(r: &ID3D12Resource) -> u32 {
    let raw = r.as_raw();
    // SAFETY: a live object we hold a reference to; the pair leaves it as it was.
    unsafe {
        let vt = windows::core::Interface::vtable(r);
        (vt.base__.base__.base__.base__.AddRef)(raw);
        (vt.base__.base__.base__.base__.Release)(raw)
    }
}

/// Nanoseconds spent in the hooks, for `stats: tex_permute` (`hook_ms`).
pub(crate) static HOOK_NS: AtomicU64 = AtomicU64::new(0);

fn timed(f: impl FnOnce()) {
    if crate::queuestats::level() == 0 {
        f();
        return;
    }
    let began = crate::clock::Instant::now();
    f();
    HOOK_NS.fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
}

/// Memory written by the card or freed by the title: both kinds let go of
/// what lies over it.
pub(crate) fn let_go(start: u64, len: u64, why: crate::tex_in_place::Gone) {
    timed(|| {
        crate::tex_in_place::let_go(start, len, why);
        crate::tex_permute::let_go(start, len, why);
    });
}

/// Whether any texture of either kind is alive.
pub(crate) fn any() -> bool {
    crate::tex_in_place::any() || crate::tex_permute::any()
}

/// Whether a placed texture is served by an image of either kind.
pub(crate) fn known(address: u64, desc: &[u32; 14]) -> bool {
    crate::tex_in_place::known(address, desc) || crate::tex_permute::known(address, desc)
}

/// Title memory shows other pages: images over the mirror already show
/// them (counted), permuted ones are permuted again. Nothing is let go.
pub(crate) fn remapped(start: u64, len: u64) {
    timed(|| crate::tex_in_place::kept(start, len));
}

/// Told writes and remaps of title memory: counted for both, and the
/// permuted images' pages there made due.
pub(crate) fn told(start: u64, end: u64) {
    timed(|| {
        if crate::queuestats::level() != 0 {
            crate::tex_in_place::covered(start, end);
        }
        crate::tex_permute::dirty(start, end);
    });
}

/// Idle images of both kinds let go of (`resource::let_go_idle`).
pub(crate) fn let_go_idle() {
    crate::tex_in_place::let_go_idle();
    crate::tex_permute::let_go_idle();
}
