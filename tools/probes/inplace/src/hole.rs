use crate::cases::{Case, eq_desc, fill};
use crate::s10::{
    barrier_image, barrier_memory, commands, descriptor_layout, host_buffer, host_write, record,
    shader, submit_wait,
};
use crate::vk::{FORCE_64KB_D, Vk};
use ash::vk;
use victory_formats::texture::{Layout, Swizzle};

#[repr(C)]
#[derive(Clone, Copy)]
struct FetchPush {
    w: u32,
    h: u32,
    mip: u32,
    words: u32,
    base: u32,
}
const FETCH_PUSH: u32 = std::mem::size_of::<FetchPush>() as u32;

const HP: Case = Case { id: "c4096", w: 4096, h: 4096, ew: 1024, eh: 1024, mips: 1 };
const H8: Case = Case { id: "c8", w: 8, h: 8, ew: 2, eh: 2, mips: 1 };
const H1024: Case = Case { id: "c1024x512", w: 1024, h: 512, ew: 256, eh: 128, mips: 1 };

pub fn run_prt(vk: &Vk) -> bool {
    let case = match std::env::var("INPLACE_HOLE_CASE").as_deref() {
        Ok("c8") => &H8,
        Ok("c1024x512") => &H1024,
        _ => &HP,
    };
    match prt(vk, case) {
        Ok(()) => true,
        Err(e) => {
            println!("HOLE-PRT FAIL {e}");
            false
        }
    }
}

fn prt(vk: &Vk, case: &Case) -> Result<(), String> {
    let (feats, props) = unsafe {
        (
            vk.instance.get_physical_device_features(vk.physical),
            vk.instance.get_physical_device_properties(vk.physical),
        )
    };
    println!(
        "HOLE-PRT features: sparseBinding={} residencyNonResidentStrict={}",
        feats.sparse_binding, props.sparse_properties.residency_non_resident_strict
    );
    let layout = Layout::new(&eq_desc(case, 8, Swizzle::SW_64KB_D)).map_err(|e| format!("{e:?}"))?;
    let (linear, tiled) = fill(case, 8, &layout);
    let size = layout.size;
    let page = 65536u64;
    if size % page != 0 {
        return Err(format!("image size {size} is not a multiple of 64 KiB"));
    }
    let pages = size / page;
    if pages < 2 {
        println!(
            "HOLE-PRT {} SKIP: {} is one 64 KiB page; no unbound middle page and bindCount must be > 0",
            case.id, size
        );
        return Ok(());
    }
    let k = pages / 2;
    unsafe {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R32G32_UINT)
            .extent(vk::Extent3D { width: case.ew, height: case.eh, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .flags(FORCE_64KB_D | vk::ImageCreateFlags::SPARSE_BINDING);
        let image = vk.device.create_image(&info, None).map_err(|e| format!("image: {e}"))?;
        let req = vk.device.get_image_memory_requirements(image);
        if req.alignment != page {
            return Err(format!("sparse alignment {} != 65536", req.alignment));
        }
        if req.size != size {
            return Err(format!("driver size {} != console layout {}", req.size, size));
        }
        let buffer_info = vk::BufferCreateInfo::default()
            .size(req.size.max(4))
            .usage(vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::TRANSFER_SRC)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let alias = vk.device.create_buffer(&buffer_info, None).map_err(|e| format!("alias: {e}"))?;
        let breq = vk.device.get_buffer_memory_requirements(alias);
        let bits = req.memory_type_bits & breq.memory_type_bits;
        let ty = vk
            .memory_type(bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .or_else(|| (0..vk.mem.memory_type_count).find(|&i| bits & (1 << i) != 0))
            .ok_or("no sparse memory type")?;
        let memory = vk
            .device
            .allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size.max(breq.size))
                    .memory_type_index(ty),
                None,
            )
            .map_err(|e| format!("sparse memory: {e}"))?;
        vk.device
            .bind_buffer_memory(alias, memory, 0)
            .map_err(|e| format!("bind alias: {e}"))?;
        let (staging, staging_mem) = host_buffer(vk, size)?;
        host_write(vk, staging, staging_mem, &tiled);
        let (pool, cmd) = commands(vk)?;
        vk.device
            .begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(|e| format!("begin: {e}"))?;
        record(vk, cmd, staging, alias, size);
        vk.device.end_command_buffer(cmd).map_err(|e| format!("end: {e}"))?;
        submit_wait(vk, cmd)?;
        let mut binds = Vec::with_capacity(pages as usize - 1);
        for p in 0..pages {
            if p == k {
                continue;
            }
            binds.push(
                vk::SparseMemoryBind::default()
                    .resource_offset(p * page)
                    .size(page)
                    .memory(memory)
                    .memory_offset(p * page),
            );
        }
        let opaque = [vk::SparseImageOpaqueMemoryBindInfo::default()
            .image(image)
            .binds(&binds)];
        let bind_info = [vk::BindSparseInfo::default().image_opaque_binds(&opaque)];
        let fence = vk
            .device
            .create_fence(&vk::FenceCreateInfo::default(), None)
            .map_err(|e| format!("fence: {e}"))?;
        vk.device
            .queue_bind_sparse(vk.queue, &bind_info, fence)
            .map_err(|e| format!("queue_bind_sparse: {e}"))?;
        vk.device
            .wait_for_fences(&[fence], true, u64::MAX)
            .map_err(|e| format!("wait bind: {e}"))?;
        vk.device.destroy_fence(fence, None);
        let out_size = u64::from(case.ew) * u64::from(case.eh) * 8;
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
                            .level_count(1)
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
                        .size(FETCH_PUSH)]),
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
        let pool_desc = vk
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
                    .descriptor_pool(pool_desc)
                    .set_layouts(&[set_layout]),
            )
            .map_err(|e| format!("descriptor set: {e}"))?[0];
        let image_info = [vk::DescriptorImageInfo::default()
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .image_view(view)
            .sampler(sampler)];
        let out_info = [vk::DescriptorBufferInfo::default().buffer(out).range(vk::WHOLE_SIZE)];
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
                .buffer_info(&out_info),
        ];
        vk.device.update_descriptor_sets(&writes, &[]);
        vk.device
            .begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(|e| format!("begin read: {e}"))?;
        barrier_image(vk, cmd, image, 0, 1);
        vk.device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipe);
        vk.device.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            pipe_layout,
            0,
            &[set],
            &[],
        );
        let push = FetchPush { w: case.ew, h: case.eh, mip: 0, words: 2, base: 0 };
        vk.device.cmd_push_constants(
            cmd,
            pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            std::slice::from_raw_parts((&push as *const FetchPush).cast(), FETCH_PUSH as usize),
        );
        vk.device.cmd_dispatch(cmd, (case.ew + 7) / 8, (case.eh + 7) / 8, 1);
        barrier_memory(
            vk,
            cmd,
            vk::AccessFlags::SHADER_WRITE,
            vk::AccessFlags::HOST_READ,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            vk::PipelineStageFlags::HOST,
        );
        vk.device.end_command_buffer(cmd).map_err(|e| format!("end read: {e}"))?;
        submit_wait(vk, cmd)?;
        let data = std::slice::from_raw_parts(
            vk.device
                .map_memory(out_mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                .map_err(|e| format!("map: {e}"))? as *const u8,
            out_size as usize,
        )
        .to_vec();
        vk.device.unmap_memory(out_mem);
        let (mut zero, mut stale, mut other) = (0u64, 0u64, 0u64);
        let mut outside_ok = true;
        let mut first_mismatch = String::new();
        let mut inside_total = 0u64;
        for y in 0..case.eh {
            for x in 0..case.ew {
                let off = layout
                    .offset(0, x, y, 0)
                    .map_err(|e| format!("offset ({x},{y}): {e:?}"))?;
                let inside = off / page == k;
                let at = ((u64::from(y) * u64::from(case.ew) + u64::from(x)) * 8) as usize;
                let got = &data[at..at + 8];
                let want = &linear[0][at..at + 8];
                if inside {
                    inside_total += 1;
                    if got.iter().all(|b| *b == 0) {
                        zero += 1;
                    } else if got == want {
                        stale += 1;
                    } else {
                        other += 1;
                    }
                } else if got != want {
                    outside_ok = false;
                    if first_mismatch.is_empty() {
                        first_mismatch = format!(
                            " x={x} y={y} expected={:08x}{:08x} got={:08x}{:08x}",
                            u32::from_le_bytes(want[..4].try_into().unwrap()),
                            u32::from_le_bytes(want[4..8].try_into().unwrap()),
                            u32::from_le_bytes(got[..4].try_into().unwrap()),
                            u32::from_le_bytes(got[4..8].try_into().unwrap())
                        );
                    }
                }
            }
        }
        let tag = if case.id == "c4096" { String::new() } else { format!(" {}", case.id) };
        println!(
            "HOLE-PRT{} page={} outside={} inside: zero={} stale={} other={}{}",
            tag,
            k,
            if outside_ok { "OK" } else { "MISMATCH" },
            zero,
            stale,
            other,
            first_mismatch
        );
        if inside_total == 0 {
            return Err("no elements fall inside the unbound page".into());
        }
        vk.device.destroy_buffer(out, None);
        vk.device.free_memory(out_mem, None);
        vk.device.destroy_buffer(alias, None);
        vk.device.free_memory(memory, None);
        vk.device.destroy_buffer(staging, None);
        vk.device.free_memory(staging_mem, None);
        vk.device.destroy_image(image, None);
        vk.device.destroy_pipeline(pipe, None);
        vk.device.destroy_pipeline_layout(pipe_layout, None);
        vk.device.destroy_shader_module(module, None);
        vk.device.destroy_descriptor_pool(pool_desc, None);
        vk.device.destroy_descriptor_set_layout(set_layout, None);
        vk.device.destroy_sampler(sampler, None);
        vk.device.destroy_image_view(view, None);
        vk.device.destroy_command_pool(pool, None);
        Ok(())
    }
}
