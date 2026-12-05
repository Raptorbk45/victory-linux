use crate::cases::{CASES, Case, eq_desc, fill};
use crate::vk::{FORCE_64KB_D, Vk, spirv};
use ash::vk;

pub fn run(vk: &Vk) -> bool {
    let guard = match crate::vk::phase2_guard() {
        Ok(g) => g,
        Err(e) => { println!("GUARD FAIL {e}"); return false; }
    };
    println!("GUARD OK {guard}");
    let mut ok = true;
    for case in &CASES {
        for (eb, format) in [(8u32, vk::Format::R32G32_UINT), (16, vk::Format::R32G32B32A32_UINT)] {
            match forced(vk, case, eb, format, FORCE_64KB_D, false) {
                Ok(n) => println!("S10F  {:<10} {}B 64KB_D: OK ({} elements, {} mips)", case.id, eb, n, case.mips),
                Err(e) => { ok = false; println!("MISMATCH S10F {} {}B 64KB_D: {}", case.id, eb, e); }
            }
        }
    }
    if let Err(e) = forced(vk, &CASES[4], 16, vk::Format::R32G32B32A32_UINT, FORCE_64KB_D, true) {
        ok = false; println!("MISMATCH S10F c4096 16B throughput: {e}");
    }
    let s10f = ok;
    let bc = crate::s10bc::run(vk);
    let s5p = crate::s5p::run(vk);
    let hole = crate::hole::run_prt(vk);
    println!(
        "SUMMARY2 S10F={} S10BC={} S5P={} HOLE-PRT={}",
        if s10f { "OK" } else { "FAIL" },
        if bc { "OK" } else { "FAIL" },
        if s5p { "OK" } else { "FAIL" },
        if hole { "OK" } else { "FAIL" }
    );
    s10f && bc && s5p && hole
}

pub fn forced(vk: &Vk, case: &Case, eb: u32, format: vk::Format, flags: vk::ImageCreateFlags, measure: bool) -> Result<u64, String> {
    unsafe {
        let layout = victory_formats::texture::Layout::new(&eq_desc(case, eb, victory_formats::texture::Swizzle::SW_64KB_D))
            .map_err(|e| format!("{e:?}"))?;
        let (linear, tiled) = fill(case, eb, &layout);
        let extent = vk::Extent3D { width: case.ew, height: case.eh, depth: 1 };
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(extent)
            .mip_levels(case.mips)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .flags(flags | vk::ImageCreateFlags::MUTABLE_FORMAT);
        let image = vk.device.create_image(&info, None).map_err(|e| format!("image: {e}"))?;
        let sub = vk::ImageSubresource::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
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
            out_size += u64::from(m.width) * u64::from(m.height) * u64::from(eb);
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
                    .format(format)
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
                eb / 4,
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
            let bytes: u64 = layout.mips.iter().map(|m| u64::from(m.width) * u64::from(m.height) * u64::from(eb)).sum();
            let gbps = bytes as f64 / (ns / 20.0);
            println!(
                "THROUGHPUT S10F c4096 {}B read+write: {:.2} GB/s ({:.3} ms per pass, {:.1} MiB)",
                eb,
                gbps,
                bytes as f64 / (gbps * 1e6),
                bytes as f64 / 1048576.0
            );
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
                    for k in 0..(eb / 4) as usize {
                        let at = b + (y * w + x) * eb as usize + k * 4;
                        let wb = (y * w + x) * eb as usize + k * 4;
                        let want = &linear[mip][wb..wb + 4];
                        if out_bytes[at..at + 4] != *want {
                            let got = u32::from_le_bytes(out_bytes[at..at + 4].try_into().unwrap());
                            return Err(format!(
                                "mip={mip} x={x} y={y} word={k} expected={:08x} got={got:08x}",
                                u32::from_le_bytes(want.try_into().unwrap())
                            ));
                        }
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

fn shader(vk: &Vk, bytes: &[u8]) -> Result<vk::ShaderModule, String> {
    let code = spirv(bytes);
    unsafe {
        vk.device
            .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
            .map_err(|e| format!("shader: {e}"))
    }
}

fn descriptor_layout(vk: &Vk) -> Result<vk::DescriptorSetLayout, String> {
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

fn alias_buffer(vk: &Vk, image: vk::Image, req: vk::MemoryRequirements, size: u64) -> Result<(vk::Buffer, vk::DeviceMemory), String> {
    unsafe {
        let info = vk::BufferCreateInfo::default()
            .size(req.size.max(size).max(4))
            .usage(vk::BufferUsageFlags::TRANSFER_DST)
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

fn host_buffer(vk: &Vk, size: u64) -> Result<(vk::Buffer, vk::DeviceMemory), String> {
    unsafe { vk.buffer(
        size,
        vk::BufferUsageFlags::TRANSFER_SRC,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        vk::MemoryPropertyFlags::empty(),
    ) }
}

fn host_write(vk: &Vk, buffer: vk::Buffer, memory: vk::DeviceMemory, bytes: &[u8]) {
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

fn commands(vk: &Vk) -> Result<(vk::CommandPool, vk::CommandBuffer), String> {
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

fn barrier_image(vk: &Vk, cmd: vk::CommandBuffer, image: vk::Image, base: u32, count: u32) {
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

fn barrier_memory(vk: &Vk, cmd: vk::CommandBuffer, src: vk::AccessFlags, dst: vk::AccessFlags, a: vk::PipelineStageFlags, b: vk::PipelineStageFlags) {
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

fn record(vk: &Vk, cmd: vk::CommandBuffer, src: vk::Buffer, dst: vk::Buffer, size: u64) {
    unsafe {
        vk.device.cmd_copy_buffer(
            cmd,
            src,
            dst,
            &[vk::BufferCopy::default().size(size)],
        );
    }
}

fn submit_wait(vk: &Vk, cmd: vk::CommandBuffer) -> Result<(), String> {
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
