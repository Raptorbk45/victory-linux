use ash::vk;
use std::ffi::CStr;

pub struct Vk {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub physical: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue_family: u32,
    pub queue: vk::Queue,
    pub mem: vk::PhysicalDeviceMemoryProperties,
    pub timestamp_period: f32,
    pub drm: ash::ext::image_drm_format_modifier::Device,
    pub name: String,
    pub debug_loader: Option<ash::ext::debug_utils::Instance>,
    pub messenger: Option<vk::DebugUtilsMessengerEXT>,
}

// Validation errors we expect by design: the two custom RADV image-create bits
// and querying the layout of an OPTIMAL image. Every other ERROR aborts.
const EXPECTED_VUID: [&str; 2] = [
    "VUID-VkImageCreateInfo-flags-parameter",
    "VUID-vkGetImageSubresourceLayout-image-07790",
];

unsafe extern "system" fn debug_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _types: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user: *mut std::ffi::c_void,
) -> vk::Bool32 {
    if !severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
        return vk::FALSE;
    }
    let id = if data.is_null() {
        "<null>".to_string()
    } else {
        let d = unsafe { &*data };
        if d.p_message_id_name.is_null() {
            "<null>".to_string()
        } else {
            unsafe { CStr::from_ptr(d.p_message_id_name) }
                .to_string_lossy()
                .into_owned()
        }
    };
    if EXPECTED_VUID.iter().any(|v| *v == id) {
        eprintln!("VVL-EXPECTED [{id}]");
        return vk::FALSE;
    }
    let message = if data.is_null() {
        String::new()
    } else {
        let d = unsafe { &*data };
        if d.p_message.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(d.p_message) }
                .to_string_lossy()
                .into_owned()
        }
    };
    eprintln!("VVL-ABORT [{id}] {message}");
    std::process::abort();
}

impl Vk {
    pub unsafe fn selftest_vvl(&self) -> ! {
        unsafe {
            let info = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(vk::Format::R8G8B8A8_UNORM)
                .extent(vk::Extent3D { width: 4, height: 4, depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(vk::ImageUsageFlags::SAMPLED)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED);
            let image = self
                .device
                .create_image(&info, None)
                .expect("selftest image");
            let req = self.device.get_image_memory_requirements(image);
            let ty = self
                .memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
                .expect("selftest memory type");
            let mem = self
                .device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(ty),
                    None,
                )
                .expect("selftest memory");
            self.device
                .bind_image_memory(image, mem, 0)
                .expect("selftest bind");
            // layerCount 0 is invalid for TYPE_2D: the messenger must abort
            // before anything is submitted.
            let _ = self.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(vk::Format::R8G8B8A8_UNORM)
                    .subresource_range(
                        vk::ImageSubresourceRange::default()
                            .aspect_mask(vk::ImageAspectFlags::COLOR)
                            .base_mip_level(0)
                            .level_count(1)
                            .base_array_layer(0)
                            .layer_count(0),
                    ),
                None,
            );
        }
        println!("SELFTEST VVL FAIL: the invalid view did not trigger an abort");
        std::process::exit(3);
    }
}

pub const MOD_GFX11_64K_D: u64 = 0x0200_0000_0000_0A04;
pub const FORCE_4KB_D: vk::ImageCreateFlags = vk::ImageCreateFlags::from_raw(0x2000_0000);
pub const FORCE_64KB_D: vk::ImageCreateFlags = vk::ImageCreateFlags::from_raw(0x4000_0000);

impl Vk {
    pub unsafe fn new() -> Result<Vk, String> {
        let entry = ash::Entry::load().map_err(|e| format!("Vulkan loader: {e}"))?;
        let app = vk::ApplicationInfo::default()
            .application_name(c"inplace-probes")
            .api_version(vk::make_api_version(0, 1, 3, 0));
        let available = entry
            .enumerate_instance_extension_properties(None)
            .unwrap_or_default();
        let has_debug = available.iter().any(|e| {
            CStr::from_ptr(e.extension_name.as_ptr()) == ash::ext::debug_utils::NAME
        });
        let mut inst_ext: Vec<*const std::os::raw::c_char> = Vec::new();
        if has_debug {
            inst_ext.push(ash::ext::debug_utils::NAME.as_ptr());
        }
        let mut dbg_create = vk::DebugUtilsMessengerCreateInfoEXT::default()
            .message_severity(
                vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                    | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING,
            )
            .message_type(
                vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                    | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                    | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
            )
            .pfn_user_callback(Some(debug_callback));
        let mut inst = vk::InstanceCreateInfo::default().application_info(&app);
        if has_debug {
            inst = inst
                .enabled_extension_names(&inst_ext)
                .push_next(&mut dbg_create);
        }
        let instance = entry
            .create_instance(&inst, None)
            .map_err(|e| format!("instance: {e}"))?;
        let (debug_loader, messenger) = if has_debug {
            let loader = ash::ext::debug_utils::Instance::new(&entry, &instance);
            let m = loader
                .create_debug_utils_messenger(&dbg_create, None)
                .map_err(|e| format!("debug messenger: {e}"))?;
            (Some(loader), Some(m))
        } else {
            (None, None)
        };
        println!(
            "VVL messenger: {}",
            if messenger.is_some() { "on (ERROR aborts)" } else { "unavailable" }
        );
        let phys = instance
            .enumerate_physical_devices()
            .map_err(|e| format!("devices: {e}"))?;
        let physical = phys
            .into_iter()
            .find(|&p| {
                let props = instance.get_physical_device_properties(p);
                props.vendor_id == 0x1002
            })
            .ok_or("no AMD physical device")?;
        let props = instance.get_physical_device_properties(physical);
        let name = CStr::from_ptr(props.device_name.as_ptr())
            .to_string_lossy()
            .into_owned();
        let mut driver = vk::PhysicalDeviceDriverProperties::default();
        let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
        instance.get_physical_device_properties2(physical, &mut props2);
        let driver_name = CStr::from_ptr(driver.driver_name.as_ptr()).to_string_lossy();
        let driver_info = CStr::from_ptr(driver.driver_info.as_ptr()).to_string_lossy();
        println!(
            "DEVICE {name} | {driver_name} {driver_info} | timestampPeriod={}",
            props.limits.timestamp_period
        );
        if !driver_name.contains("radv") || !driver_info.contains("26.3.1") {
            return Err(format!("not RADV 26.3.1 ({driver_name} {driver_info})"));
        }
        let exts = instance
            .enumerate_device_extension_properties(physical)
            .unwrap_or_default();
        let has_drm = exts.iter().any(|e| {
            CStr::from_ptr(e.extension_name.as_ptr()) == ash::ext::image_drm_format_modifier::NAME
        });
        if !has_drm {
            return Err("VK_EXT_image_drm_format_modifier missing".into());
        }
        let family = instance
            .get_physical_device_queue_family_properties(physical)
            .iter()
            .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE | vk::QueueFlags::SPARSE_BINDING))
            .ok_or("no graphics/compute/sparse queue")? as u32;
        let prio = [1.0f32];
        let qinfo = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&prio)];
        let names = [ash::ext::image_drm_format_modifier::NAME.as_ptr()];
        let mut feat12 = vk::PhysicalDeviceVulkan12Features::default()
            .buffer_device_address(true);
        let mut feats = vk::PhysicalDeviceFeatures::default().sparse_binding(true);
        let dinfo = vk::DeviceCreateInfo::default()
            .queue_create_infos(&qinfo)
            .enabled_extension_names(&names)
            .enabled_features(&feats)
            .push_next(&mut feat12);
        let device = instance
            .create_device(physical, &dinfo, None)
            .map_err(|e| format!("device: {e}"))?;
        let queue = device.get_device_queue(family, 0);
        let mem = instance.get_physical_device_memory_properties(physical);
        let drm = ash::ext::image_drm_format_modifier::Device::new(&instance, &device);
        Ok(Vk {
            entry,
            instance,
            physical,
            device,
            queue_family: family,
            queue,
            mem,
            timestamp_period: props.limits.timestamp_period,
            drm,
            name,
            debug_loader,
            messenger,
        })
    }

    pub fn memory_type(&self, bits: u32, flags: vk::MemoryPropertyFlags) -> Option<u32> {
        (0..self.mem.memory_type_count).find(|&i| {
            bits & (1 << i) != 0
                && self.mem.memory_types[i as usize]
                    .property_flags
                    .contains(flags)
        })
    }

    pub unsafe fn buffer(
        &self,
        size: u64,
        usage: vk::BufferUsageFlags,
        flags: vk::MemoryPropertyFlags,
        extra: vk::MemoryPropertyFlags,
    ) -> Result<(vk::Buffer, vk::DeviceMemory), String> {
        let info = vk::BufferCreateInfo::default()
            .size(size.max(4))
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let buffer = self
            .device
            .create_buffer(&info, None)
            .map_err(|e| format!("buffer: {e}"))?;
        let req = self.device.get_buffer_memory_requirements(buffer);
        let ty = self
            .memory_type(req.memory_type_bits, flags)
            .or_else(|| self.memory_type(req.memory_type_bits, extra))
            .ok_or("no buffer memory type")?;
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(ty);
        let memory = self
            .device
            .allocate_memory(&alloc, None)
            .map_err(|e| format!("buffer memory: {e}"))?;
        self.device
            .bind_buffer_memory(buffer, memory, 0)
            .map_err(|e| format!("bind buffer: {e}"))?;
        Ok((buffer, memory))
    }
}

pub fn spirv(bytes: &[u8]) -> Vec<u32> {
    ash::util::read_spv(&mut std::io::Cursor::new(bytes)).expect("spirv")
}

pub fn phase2_guard() -> Result<String, String> {
    let maps = std::fs::read_to_string("/proc/self/maps")
        .map_err(|e| format!("cannot read /proc/self/maps: {e}"))?;
    let mut first = None;
    for line in maps.lines() {
        if !line.contains("libvulkan_radeon.so") {
            continue;
        }
        if let Some(path) = line.split_whitespace().find(|p| p.contains("libvulkan_radeon.so")) {
            if path.contains("/.scratch/mesa-inplace-inst/") {
                return Ok(path.to_string());
            }
            first.get_or_insert_with(|| path.to_string());
        }
    }
    Err(format!(
        "phase2 needs mesa-inplace-inst (loaded: {})",
        first.unwrap_or_else(|| "none".into())
    ))
}
