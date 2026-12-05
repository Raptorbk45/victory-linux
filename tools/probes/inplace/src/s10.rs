use crate::cases::{Case, CASES, eq_desc, fill};
use crate::vk::{MOD_GFX11_64K_D, Vk, spirv};
use ash::vk;
use std::ffi::CStr;

struct Support {
    planes: u32,
    sampled: bool,
    max_mips: u32,
    max_extent: vk::Extent3D,
}

fn support(vk: &Vk, format: vk::Format) -> Option<Support> {
    unsafe {
        let mut list = vk::DrmFormatModifierPropertiesList2EXT::default();
        let mut props = vk::FormatProperties2::default().push_next(&mut list);
        vk.instance
            .get_physical_device_format_properties2(vk.physical, format, &mut props);
        let n = list.drm_format_modifier_count as usize;
        let mut mods = vec![vk::DrmFormatModifierProperties2EXT::default(); n];
        list.p_drm_format_modifier_properties = mods.as_mut_ptr();
        let mut props = vk::FormatProperties2::default().push_next(&mut list);
        vk.instance
            .get_physical_device_format_properties2(vk.physical, format, &mut props);
        let m = mods.iter().find(|m| m.drm_format_modifier == MOD_GFX11_64K_D)?;
        println!(
            "MOD {:#x} {} advertised=yes planes={} sampled={}",
            MOD_GFX11_64K_D,
            if format == vk::Format::R32G32_UINT { "R32G32_UINT" } else { "R32G32B32A32_UINT" },
            m.drm_format_modifier_plane_count,
            m.drm_format_modifier_tiling_features
                .contains(vk::FormatFeatureFlags2::SAMPLED_IMAGE)
        );
        let mut drm = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(MOD_GFX11_64K_D)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(format)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .push_next(&mut drm);
        let mut out = vk::ImageFormatProperties2::default();
        let r = vk
            .instance
            .get_physical_device_image_format_properties2(vk.physical, &info, &mut out);
        let ok = r.is_ok();
        if !ok {
            println!(
                "MOD {:#x} {} advertised=yes planes={} sampled=yes image=unsupported",
                MOD_GFX11_64K_D,
                if format == vk::Format::R32G32_UINT { "R32G32_UINT" } else { "R32G32B32A32_UINT" },
                m.drm_format_modifier_plane_count
            );
            return None;
        }
        let p = out.image_format_properties;
        println!(
            "MOD {:#x} {} advertised=yes planes={} sampled=yes maxMip={} maxExtent={}x{}",
            MOD_GFX11_64K_D,
            if format == vk::Format::R32G32_UINT { "R32G32_UINT" } else { "R32G32B32A32_UINT" },
            m.drm_format_modifier_plane_count,
            p.max_mip_levels,
            p.max_extent.width,
            p.max_extent.height
        );
        Some(Support {
            planes: m.drm_format_modifier_plane_count,
            sampled: m
                .drm_format_modifier_tiling_features
                .contains(vk::FormatFeatureFlags2::SAMPLED_IMAGE),
            max_mips: p.max_mip_levels,
            max_extent: p.max_extent,
        })
    }
}

pub fn run(vk: &Vk) -> (bool, bool) {
    let Some(s8) = support(vk, vk::Format::R32G32_UINT) else {
        println!("S10: UNSUPPORTED (modifier {MOD_GFX11_64K_D:#x} not advertised for R32G32_UINT)");
        return (false, false);
    };
    let s16 = support(vk, vk::Format::R32G32B32A32_UINT);
    if s16.is_none() {
        println!("S10 16B: UNSUPPORTED (RADV: no tiled modifiers above 64 bpp, ac_surface.c:602)");
    }
    let mut ok = true;
    for case in &CASES {
        let r = one(vk, case, &s8, false);
        match r {
            Ok(n) => println!(
                "S10   {:<10} 8B 64KB_D: OK ({} elements, {} mips)",
                case.id, n, case.mips
            ),
            Err(e) => {
                ok = false;
                println!("MISMATCH S10 {} 8B 64KB_D {}", case.id, e);
            }
        }
    }
    if one(vk, &CASES[4], &s8, true).is_err() {
        ok = false;
    }
    (ok, true)
}

fn one(vk: &Vk, case: &Case, _s: &Support, measure: bool) -> Result<u64, String> {
    unsafe {
        let layout = victory_formats::texture::Layout::new(&eq_desc(case, 8, victory_formats::texture::Swizzle::SW_64KB_D))
            .map_err(|e| format!("{e:?}"))?;
        let (linear, tiled) = fill(case, 8, &layout);
        let extent = vk::Extent3D { width: case.ew, height: case.eh, depth: 1 };
        let mut modifiers = [MOD_GFX11_64K_D];
        let mut list = vk::ImageDrmFormatModifierListCreateInfoEXT::default()
            .drm_format_modifiers(&modifiers);
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R32G32_UINT)
            .extent(extent)
            .mip_levels(case.mips)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut list);
        let image = vk.device.create_image(&info, None).map_err(|e| format!("image: {e}"))?;
        let mut got = vk::ImageDrmFormatModifierPropertiesEXT::default();
        vk.drm
            .get_image_drm_format_modifier_properties(image, &mut got)
            .map_err(|e| format!("modifier props: {e}"))?;
        if got.drm_format_modifier != MOD_GFX11_64K_D {
            return Err(format!("modifier {:#x}", got.drm_format_modifier));
        }
        let sub = vk::ImageSubresource::default()
            .aspect_mask(vk::ImageAspectFlags::MEMORY_PLANE_0_EXT)
            .mip_level(0)
            .array_layer(0);
        let sl = vk.device.get_image_subresource_layout(image, sub);
        let req = vk.device.get_image_memory_requirements(image);
        println!(
            "SIZE  S10 {:<10} 8B driver={} console={} {}",
            case.id,
            req.size,
            layout.size,
            if req.size == layout.size { "equal" } else { "DIFFERENT" }
        );
        println!(
            "LAYOUT S10 {:<9} offset={} size={} rowPitch={}",
            case.id, sl.offset, sl.size, sl.row_pitch
        );
        let (alias, memory) = alias_buffer(vk, image, req, layout.size)?;
        let staging = host_buffer(vk, tiled.len() as u64)?;
        host_write(vk, staging.0, staging.1, &tiled);
        let out_len = case.mips as usize;
        let mut out_size = 0u64;
        let mut bases = [0u32; 16];
        for (i, m) in layout.mips.iter().enumerate().take(out_len) {
            bases[i] = (out_size / 4) as u32;
            out_size += u64::from(m.width) * u64::from(m.height) * 8;
        }
        let (out, out_mem) = vk.buffer(
            out_size,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let view = vk
            .device
            .create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(vk::Format::R32G32_UINT)
                    .subresource_range(
                        vk::ImageSubresourceRange::default()
                            .aspect_mask(vk::ImageAspectFlags::COLOR)
                            .base_mip_level(0)
                            .level_count(case.mips)
                            .base_array_layer(0)
                            .layer_count(1),
                    ),
                None,
            )
            .map_err(|e| format!("view: {e}"))?;
        let sampler = vk
            .device
            .create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::NEAREST)
                    .min_filter(vk::Filter::NEAREST),
                None,
            )
            .map_err(|e| format!("sampler: {e}"))?;
        let set_layout = descriptor_layout(vk)?;
        let pipe_layout = vk
            .device
            .create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[set_layout])
                    .push_constant_ranges(&[vk::PushConstantRange::default()
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                        .offset(0)
                        .size(20)]),
                None,
            )
            .map_err(|e| format!("pipeline layout: {e}"))?;
        let module = shader(vk, include_bytes!(concat!(env!("OUT_DIR"), "/s10_fetch.spv")))?;
        let pipe = vk
            .device
            .create_compute_pipelines(
                vk::PipelineCache::null(),
                &[vk::ComputePipelineCreateInfo::default()
                    .stage(
                        vk::PipelineShaderStageCreateInfo::default()
                            .stage(vk::ShaderStageFlags::COMPUTE)
                            .module(module)
                            .name(c"main"),
                    )
                    .layout(pipe_layout)],
                None,
            )
            .map_err(|(_, e)| format!("pipeline: {e}"))?[0];
        let pool = vk
            .device
            .create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize::default()
                            .ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                            .descriptor_count(1),
                        vk::DescriptorPoolSize::default()
                            .ty(vk::DescriptorType::STORAGE_BUFFER)
                            .descriptor_count(1),
                    ]),
                None,
            )
            .map_err(|e| format!("descriptor pool: {e}"))?;
        let set = vk
            .device
            .allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&[set_layout]),
            )
            .map_err(|e| format!("descriptor set: {e}"))?[0];
        let image_info = [vk::DescriptorImageInfo::default()
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .image_view(view)
            .sampler(sampler)];
        let buf_info = [vk::DescriptorBufferInfo::default().buffer(out).range(vk::WHOLE_SIZE)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&image_info),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&buf_info),
        ];
        vk.device.update_descriptor_sets(&writes, &[]);
        let (pool_cmd, cmd) = commands(vk)?;
        let query = if measure {
            Some(vk.device.create_query_pool(
                &vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2),
                None,
            ).map_err(|e| format!("{e}"))?)
        } else { None };
        vk.device
            .begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(|e| format!("begin: {e}"))?;
        barrier_image(vk, cmd, image, 0, case.mips);
        record(vk, cmd, staging.0, alias, layout.size);
        barrier_memory(
            vk,
            cmd,
            vk::AccessFlags::TRANSFER_WRITE,
            vk::AccessFlags::SHADER_READ,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::COMPUTE_SHADER,
        );
        if let Some(q) = query {
            vk.device.cmd_reset_query_pool(cmd, q, 0, 2);
            vk.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, q, 0);
        }
        vk.device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipe);
        vk.device.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            pipe_layout,
            0,
            &[set],
            &[],
        );
        let reps = if measure { 20 } else { 1 };
        for _ in 0..reps {
        for (mip, m) in layout.mips.iter().enumerate().take(out_len) {
            let pc = [
                m.width,
                m.height,
                mip as u32,
                2,
                bases[mip],
            ];
            vk.device.cmd_push_constants(
                cmd,
                pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                std::slice::from_raw_parts(pc.as_ptr().cast(), 20),
            );
            vk.device.cmd_dispatch(
                cmd,
                (m.width + 7) / 8,
                (m.height + 7) / 8,
                1,
            );
        }
        if measure {
            barrier_memory(vk, cmd, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::SHADER_READ, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::COMPUTE_SHADER);
        }
        }
        if let Some(q) = query {
            vk.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, q, 1);
        }
        barrier_memory(
            vk,
            cmd,
            vk::AccessFlags::SHADER_WRITE,
            vk::AccessFlags::HOST_READ,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            vk::PipelineStageFlags::HOST,
        );
        vk.device.end_command_buffer(cmd).map_err(|e| format!("end: {e}"))?;
        submit_wait(vk, cmd)?;
        if let Some(q) = query {
            let mut t = [0u64; 2];
            vk.device.get_query_pool_results(q, 0, &mut t, vk::QueryResultFlags::WAIT | vk::QueryResultFlags::TYPE_64)
                .map_err(|e| format!("{e}"))?;
            let ns = (t[1] - t[0]) as f64 * f64::from(vk.timestamp_period);
            let bytes: u64 = layout.mips.iter().map(|m| u64::from(m.width) * u64::from(m.height) * 8).sum();
            let gbps = bytes as f64 / (ns / 20.0);
            println!("THROUGHPUT S10 c4096 8B read+write: {:.2} GB/s ({:.3} ms per pass, {:.1} MiB)", gbps, bytes as f64 / (gbps * 1e6), bytes as f64 / 1048576.0);
            vk.device.destroy_query_pool(q, None);
        }
        let data = std::slice::from_raw_parts(
            vk.device.map_memory(out_mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                .map_err(|e| format!("map: {e}"))? as *const u8,
            out_size as usize,
        );
        let mut out_bytes = data.to_vec();
        let _ = &mut out_bytes;
        vk.device.unmap_memory(out_mem);
        let mut n = 0u64;
        for (mip, m) in layout.mips.iter().enumerate().take(out_len) {
            let b = bases[mip] as usize * 4;
            let w = m.width as usize;
            for y in 0..m.height as usize {
                for x in 0..w {
                    let at = b + (y * w + x) * 8;
                    let want = &linear[mip][(y * w + x) * 8..(y * w + x + 1) * 8];
                    if &out_bytes[at..at + 8] != want {
                        let got = u32::from_le_bytes(out_bytes[at..at + 4].try_into().unwrap());
                        return Err(format!(
                            "mip={mip} x={x} y={y} word=0 expected={:08x} got={got:08x}",
                            u32::from_le_bytes(want[..4].try_into().unwrap())
                        ));
                    }
                    n += 1;
                }
            }
        }
        vk.device.destroy_buffer(out, None);
        vk.device.free_memory(out_mem, None);
        vk.device.destroy_buffer(alias, None);
        vk.device.free_memory(memory, None);
        vk.device.destroy_buffer(staging.0, None);
        vk.device.free_memory(staging.1, None);
        vk.device.destroy_image(image, None);
        vk.device.destroy_image_view(view, None);
        vk.device.destroy_sampler(sampler, None);
        vk.device.destroy_pipeline(pipe, None);
        vk.device.destroy_pipeline_layout(pipe_layout, None);
        vk.device.destroy_shader_module(module, None);
        vk.device.destroy_descriptor_pool(pool, None);
        vk.device.destroy_descriptor_set_layout(set_layout, None);
        vk.device.destroy_command_pool(pool_cmd, None);
        Ok(n)
    }
}

pub(crate) fn shader(vk: &Vk, bytes: &[u8]) -> Result<vk::ShaderModule, String> {
    let code = spirv(bytes);
    unsafe {
        vk.device
            .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
            .map_err(|e| format!("shader: {e}"))
    }
}

pub(crate) fn descriptor_layout(vk: &Vk) -> Result<vk::DescriptorSetLayout, String> {
    unsafe {
        vk.device
            .create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(0)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE),
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(1)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE),
                ]),
                None,
            )
            .map_err(|e| format!("descriptor layout: {e}"))
    }
}

pub(crate) fn alias_buffer(vk: &Vk, image: vk::Image, req: vk::MemoryRequirements, size: u64) -> Result<(vk::Buffer, vk::DeviceMemory), String> {
    alias_buffer_usage(vk, image, req, size, vk::BufferUsageFlags::TRANSFER_DST)
}

pub(crate) fn alias_buffer_usage(vk: &Vk, image: vk::Image, req: vk::MemoryRequirements, size: u64, usage: vk::BufferUsageFlags) -> Result<(vk::Buffer, vk::DeviceMemory), String> {
    unsafe {
        let info = vk::BufferCreateInfo::default()
            .size(req.size.max(size).max(4))
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let buffer = vk.device.create_buffer(&info, None).map_err(|e| format!("alias: {e}"))?;
        let breq = vk.device.get_buffer_memory_requirements(buffer);
        let bits = req.memory_type_bits & breq.memory_type_bits;
        let ty = vk
            .memory_type(bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .ok_or("no alias memory type")?;
        let memory = vk
            .device
            .allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size.max(breq.size))
                    .memory_type_index(ty),
                None,
            )
            .map_err(|e| format!("alias memory: {e}"))?;
        vk.device
            .bind_image_memory(image, memory, 0)
            .map_err(|e| format!("bind image: {e}"))?;
        vk.device
            .bind_buffer_memory(buffer, memory, 0)
            .map_err(|e| format!("bind alias: {e}"))?;
        Ok((buffer, memory))
    }
}

pub(crate) fn host_buffer(vk: &Vk, size: u64) -> Result<(vk::Buffer, vk::DeviceMemory), String> {
    unsafe { vk.buffer(
        size,
        vk::BufferUsageFlags::TRANSFER_SRC,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        vk::MemoryPropertyFlags::empty(),
    ) }
}

pub(crate) fn host_write(vk: &Vk, buffer: vk::Buffer, memory: vk::DeviceMemory, bytes: &[u8]) {
    unsafe {
        let req = vk.device.get_buffer_memory_requirements(buffer);
        let dst = vk
            .device
            .map_memory(memory, 0, req.size, vk::MemoryMapFlags::empty())
            .expect("map staging");
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), bytes.len());
        vk.device.unmap_memory(memory);
    }
}

pub(crate) fn commands(vk: &Vk) -> Result<(vk::CommandPool, vk::CommandBuffer), String> {
    unsafe {
        let pool = vk
            .device
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(vk.queue_family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )
            .map_err(|e| format!("pool: {e}"))?;
        let cmd = vk
            .device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
            .map_err(|e| format!("cmd: {e}"))?[0];
        Ok((pool, cmd))
    }
}

pub(crate) fn barrier_image(vk: &Vk, cmd: vk::CommandBuffer, image: vk::Image, base: u32, count: u32) {
    unsafe {
        vk.device.cmd_pipeline_barrier(
            cmd,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[vk::ImageMemoryBarrier::default()
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(vk::AccessFlags::SHADER_READ)
                .image(image)
                .subresource_range(
                    vk::ImageSubresourceRange::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .base_mip_level(base)
                        .level_count(count)
                        .base_array_layer(0)
                        .layer_count(1),
                )],
        );
    }
}

pub(crate) fn barrier_memory(vk: &Vk, cmd: vk::CommandBuffer, src: vk::AccessFlags, dst: vk::AccessFlags, a: vk::PipelineStageFlags, b: vk::PipelineStageFlags) {
    unsafe {
        vk.device.cmd_pipeline_barrier(
            cmd,
            a,
            b,
            vk::DependencyFlags::empty(),
            &[vk::MemoryBarrier::default().src_access_mask(src).dst_access_mask(dst)],
            &[],
            &[],
        );
    }
}

pub(crate) fn record(vk: &Vk, cmd: vk::CommandBuffer, src: vk::Buffer, dst: vk::Buffer, size: u64) {
    unsafe {
        vk.device.cmd_copy_buffer(
            cmd,
            src,
            dst,
            &[vk::BufferCopy::default().size(size)],
        );
    }
}

pub(crate) fn submit_wait(vk: &Vk, cmd: vk::CommandBuffer) -> Result<(), String> {
    unsafe {
        vk.device
            .queue_submit(
                vk.queue,
                &[vk::SubmitInfo::default().command_buffers(&[cmd])],
                vk::Fence::null(),
            )
            .map_err(|e| format!("submit: {e}"))?;
        vk.device.device_wait_idle().map_err(|e| format!("wait: {e}"))
    }
}

fn throughput(_vk: &Vk, _case: &Case) -> bool { true }
