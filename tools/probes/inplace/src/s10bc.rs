use crate::cases::{CASES, Case};
use crate::s10::{alias_buffer, barrier_image, barrier_memory, commands, descriptor_layout, host_buffer, host_write, record, shader, submit_wait};
use crate::vk::{FORCE_64KB_D, Vk, spirv};
use ash::vk;
use victory_formats::texture::{Dimension, Layout, Swizzle, Texture, TextureDesc};

const DECODE_PUSH: u32 = 32;

const C8: Case = Case { id: "c8", w: 8, h: 8, ew: 2, eh: 2, mips: 2 };

fn decode_push(l: &Layout, case: &Case, bases: &[u32], out_size: u64, mip: usize) -> [u32; 8] {
    let mm = &l.mips[mip];
    let limit = (out_size / 4) as u32;
    assert!(u64::from(bases[mip]) + u64::from(mm.width) * u64::from(mm.height) <= u64::from(limit),
        "decode output for mip {mip} would pass the end of the buffer");
    [mm.width, mm.height, (case.w >> mip).max(1), (case.h >> mip).max(1), mip as u32, bases[mip], limit,
        l.mips.len() as u32]
}

struct Bc {
    name: &'static str,
    format: u32,
    vk: vk::Format,
    view: vk::Format,
    eb: u32,
}

const BCS: [Bc; 3] = [
    Bc { name: "BC1", format: 71, vk: vk::Format::BC1_RGBA_UNORM_BLOCK, view: vk::Format::R32G32_UINT, eb: 8 },
    Bc { name: "BC3", format: 77, vk: vk::Format::BC3_UNORM_BLOCK, view: vk::Format::R32G32B32A32_UINT, eb: 16 },
    Bc { name: "BC7", format: 98, vk: vk::Format::BC7_UNORM_BLOCK, view: vk::Format::R32G32B32A32_UINT, eb: 16 },
];

fn layout(case: &Case, bc: &Bc) -> Result<Layout, String> {
    let t = Texture::new(&TextureDesc {
        dimension: Dimension::Tex2d,
        width: case.w,
        height: case.h,
        depth_or_array: 1,
        mips: 0,
        format: bc.format,
        samples: 1,
        swizzle: Swizzle::SW_64KB_D,
    })
    .map_err(|e| format!("{e:?}"))?;
    Ok(t.planes[0].layout.clone())
}

fn tiled_words(case: &Case, l: &Layout, eb: u32) -> (Vec<Vec<u8>>, Vec<u8>) {
    let mut linear = Vec::new();
    for mip in 0..l.mips.len() as u32 {
        let m = &l.mips[mip as usize];
        let mut bytes = vec![0u8; (m.width * m.height * eb) as usize];
        for y in 0..m.height {
            for x in 0..m.width {
                let w = crate::cases::word(mip, x, y);
                let at = ((y * m.width + x) * eb) as usize;
                for k in 0..(eb / 4) as usize {
                    bytes[at + k * 4..at + k * 4 + 4].copy_from_slice(&w[k].to_le_bytes());
                }
            }
        }
        linear.push(bytes);
    }
    let mut tiled = vec![0xCDu8; l.size as usize];
    for mip in 0..l.mips.len() as u32 {
        let m = &l.mips[mip as usize];
        l.tile(&mut tiled, mip, 0, &linear[mip as usize], (m.width * eb) as usize, 0)
            .unwrap();
    }
    (linear, tiled)
}

fn solid(case: &Case, l: &Layout, bc: &Bc) -> (Vec<Vec<u8>>, Vec<u8>, Vec<Vec<u32>>) {
    let mut linear = Vec::new();
    let mut expect = Vec::new();
    for mip in 0..l.mips.len() as u32 {
        let m = &l.mips[mip as usize];
        let mut bytes = vec![0u8; (m.width * m.height * bc.eb) as usize];
        let mut exp = Vec::new();
        for by in 0..m.height {
            for bx in 0..m.width {
                let c = ((mip.wrapping_mul(0x9E37)) ^ (bx.wrapping_mul(0x85EB)) ^ (by.wrapping_mul(0xC2B2))) as u16;
                let a = ((c >> 8) as u32 ^ (mip * 17)) as u8;
                let at = ((by * m.width + bx) * bc.eb) as usize;
                if bc.eb == 8 {
                    bytes[at..at + 2].copy_from_slice(&c.to_le_bytes());
                    bytes[at + 2..at + 4].copy_from_slice(&c.to_le_bytes());
                    bytes[at + 4..at + 8].fill(0);
                } else {
                    bytes[at..at + 2].copy_from_slice(&[a, a]);
                    bytes[at + 2..at + 8].fill(0);
                    bytes[at + 8..at + 10].copy_from_slice(&c.to_le_bytes());
                    bytes[at + 10..at + 12].copy_from_slice(&c.to_le_bytes());
                    bytes[at + 12..at + 16].fill(0);
                }
                let alpha = if bc.eb == 8 { 0xFF } else { u32::from(a) };
                exp.push((alpha << 16) | u32::from(c));
            }
        }
        linear.push(bytes);
        expect.push(exp);
    }
    let mut tiled = vec![0u8; l.size as usize];
    for mip in 0..l.mips.len() as u32 {
        let m = &l.mips[mip as usize];
        l.tile(&mut tiled, mip, 0, &linear[mip as usize], (m.width * bc.eb) as usize, 0)
            .unwrap();
    }
    (linear, tiled, expect)
}

struct Made {
    image: vk::Image,
    alias: vk::Buffer,
    memory: vk::DeviceMemory,
    staging: vk::Buffer,
    staging_mem: vk::DeviceMemory,
    out: vk::Buffer,
    out_mem: vk::DeviceMemory,
    pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    pipe: vk::Pipeline,
    pipe_layout: vk::PipelineLayout,
    module: vk::ShaderModule,
    set_layout: vk::DescriptorSetLayout,
    desc_pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
}

fn make(vk: &Vk, case: &Case, bc: &Bc, tiled: &[u8], out_size: u64, spv: &[u8], push: u32) -> Result<Made, String> {
    unsafe {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(bc.vk)
            .extent(vk::Extent3D { width: case.w, height: case.h, depth: 1 })
            .mip_levels(32 - case.w.max(case.h).leading_zeros())
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .flags(FORCE_64KB_D | vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::BLOCK_TEXEL_VIEW_COMPATIBLE);
        let image = vk.device.create_image(&info, None).map_err(|e| format!("{e}"))?;
        let req = vk.device.get_image_memory_requirements(image);
        let (alias, memory) = alias_buffer(vk, image, req, tiled.len() as u64)?;
        let (staging, staging_mem) = host_buffer(vk, tiled.len() as u64)?;
        host_write(vk, staging, staging_mem, tiled);
        let (out, out_mem) = vk.buffer(out_size, vk::BufferUsageFlags::STORAGE_BUFFER,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)?;
        let (pool, cmd) = commands(vk)?;
        vk.device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(|e| format!("{e}"))?;
        barrier_image(vk, cmd, image, 0, 32 - case.w.max(case.h).leading_zeros());
        record(vk, cmd, staging, alias, tiled.len() as u64);
        barrier_memory(vk, cmd, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ,
            vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COMPUTE_SHADER);
        vk.device.end_command_buffer(cmd).map_err(|e| format!("{e}"))?;
        submit_wait(vk, cmd).map_err(|e| format!("{e}"))?;
        let set_layout = descriptor_layout(vk)?;
        let pipe_layout = vk.device.create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default().set_layouts(&[set_layout])
                .push_constant_ranges(&[vk::PushConstantRange::default()
                    .stage_flags(vk::ShaderStageFlags::COMPUTE).offset(0).size(push)]), None)
            .map_err(|e| format!("{e}"))?;
        let module = shader(vk, spv)?;
        let pipe = vk.device.create_compute_pipelines(vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::default()
                .stage(vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main"))
                .layout(pipe_layout)], None).map_err(|(_, e)| format!("{e}"))?[0];
        let desc_pool = vk.device.create_descriptor_pool(
            &vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[
                vk::DescriptorPoolSize::default().ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).descriptor_count(1),
                vk::DescriptorPoolSize::default().ty(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(1),
            ]), None).map_err(|e| format!("{e}"))?;
        let set = vk.device.allocate_descriptor_sets(
            &vk::DescriptorSetAllocateInfo::default().descriptor_pool(desc_pool).set_layouts(&[set_layout]))
            .map_err(|e| format!("{e}"))?[0];
        Ok(Made { image, alias, memory, staging, staging_mem, out, out_mem, pool, cmd, pipe,
            pipe_layout, module, set_layout, desc_pool, set })
    }
}

fn destroy(vk: &Vk, m: Made) {
    unsafe {
        vk.device.destroy_buffer(m.out, None); vk.device.free_memory(m.out_mem, None);
        vk.device.destroy_buffer(m.alias, None); vk.device.free_memory(m.memory, None);
        vk.device.destroy_buffer(m.staging, None); vk.device.free_memory(m.staging_mem, None);
        vk.device.destroy_image(m.image, None);
        vk.device.destroy_pipeline(m.pipe, None);
        vk.device.destroy_pipeline_layout(m.pipe_layout, None);
        vk.device.destroy_shader_module(m.module, None);
        vk.device.destroy_descriptor_pool(m.desc_pool, None);
        vk.device.destroy_descriptor_set_layout(m.set_layout, None);
        vk.device.destroy_command_pool(m.pool, None);
    }
}

fn bytes(vk: &Vk, case: &Case, bc: &Bc, l: &Layout) -> Result<(), String> {
    let (linear, tiled) = tiled_words(case, l, bc.eb);
    let mut out_size = 0u64;
    let mut bases = Vec::new();
    for m in &l.mips { bases.push((out_size / 4) as u32); out_size += u64::from(m.width) * u64::from(m.height) * u64::from(bc.eb); }
    let m = make(vk, case, bc, &tiled, out_size, include_bytes!(concat!(env!("OUT_DIR"), "/s10_fetch.spv")), 20)?;
    unsafe {
        for (mip, mm) in l.mips.iter().enumerate() {
            let view = vk.device.create_image_view(&vk::ImageViewCreateInfo::default()
                .image(m.image).view_type(vk::ImageViewType::TYPE_2D).format(bc.view)
                .subresource_range(vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR).base_mip_level(mip as u32)
                    .level_count(1).base_array_layer(0).layer_count(1)), None)
                .map_err(|e| format!("{e}"))?;
            let sampler = vk.device.create_sampler(&vk::SamplerCreateInfo::default()
                .mag_filter(vk::Filter::NEAREST).min_filter(vk::Filter::NEAREST), None)
                .map_err(|e| format!("{e}"))?;
            let ii = [vk::DescriptorImageInfo::default().image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .image_view(view).sampler(sampler)];
            let bi = [vk::DescriptorBufferInfo::default().buffer(m.out).range(vk::WHOLE_SIZE)];
            let writes = [vk::WriteDescriptorSet::default().dst_set(m.set).dst_binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&ii),
                vk::WriteDescriptorSet::default().dst_set(m.set).dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&bi)];
            vk.device.update_descriptor_sets(&writes, &[]);
            vk.device.begin_command_buffer(m.cmd, &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(|e| format!("{e}"))?;
            vk.device.cmd_bind_pipeline(m.cmd, vk::PipelineBindPoint::COMPUTE, m.pipe);
            vk.device.cmd_bind_descriptor_sets(m.cmd, vk::PipelineBindPoint::COMPUTE, m.pipe_layout, 0, &[m.set], &[]);
            let pc = [mm.width, mm.height, 0, bc.eb / 4, bases[mip]];
            vk.device.cmd_push_constants(m.cmd, m.pipe_layout, vk::ShaderStageFlags::COMPUTE, 0,
                std::slice::from_raw_parts(pc.as_ptr().cast(), 20));
            vk.device.cmd_dispatch(m.cmd, (mm.width + 7) / 8, (mm.height + 7) / 8, 1);
            barrier_memory(vk, m.cmd, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::HOST_READ,
                vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::HOST);
            vk.device.end_command_buffer(m.cmd).map_err(|e| format!("{e}"))?;
            submit_wait(vk, m.cmd).map_err(|e| format!("{e}"))?;
            vk.device.destroy_image_view(view, None); vk.device.destroy_sampler(sampler, None);
        }
        let data = std::slice::from_raw_parts(vk.device.map_memory(m.out_mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
            .map_err(|e| format!("{e}"))? as *const u8, out_size as usize).to_vec();
        vk.device.unmap_memory(m.out_mem);
        for (mip, mm) in l.mips.iter().enumerate() {
            let b = bases[mip] as usize * 4;
            for y in 0..mm.height as usize { for x in 0..mm.width as usize {
                for k in 0..(bc.eb / 4) as usize {
                    let at = b + (y * mm.width as usize + x) * bc.eb as usize + k * 4;
                    let wb = (y * mm.width as usize + x) * bc.eb as usize + k * 4;
                    if data[at..at + 4] != linear[mip][wb..wb + 4] {
                        let got = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                        return Err(format!("S10BC bytes {} {} mip={mip} bx={x} by={y} word={k} expected={:08x} got={got:08x}",
                            case.id, bc.name, u32::from_le_bytes(linear[mip][wb..wb + 4].try_into().unwrap())));
                    }
                }
            }}
        }
    }
    destroy(vk, m);
    Ok(())
}

fn decode(vk: &Vk, case: &Case, bc: &Bc, l: &Layout) -> Result<(), String> {
    if bc.name == "BC7" { return Ok(()); }
    let (_linear, tiled, expect) = solid(case, l, bc);
    let mut out_size = 0u64;
    let mut bases = Vec::new();
    for m in &l.mips { bases.push((out_size / 4) as u32); out_size += u64::from(m.width) * u64::from(m.height) * 4; }
    let m = make(vk, case, bc, &tiled, out_size, include_bytes!(concat!(env!("OUT_DIR"), "/bc_decode.spv")), DECODE_PUSH)?;
    unsafe {
        let view = vk.device.create_image_view(&vk::ImageViewCreateInfo::default()
            .image(m.image).view_type(vk::ImageViewType::TYPE_2D).format(bc.vk)
            .subresource_range(vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR)
                .base_mip_level(0).level_count(l.mips.len() as u32).base_array_layer(0).layer_count(1)), None)
            .map_err(|e| format!("{e}"))?;
        let sampler = vk.device.create_sampler(&vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::NEAREST).min_filter(vk::Filter::NEAREST), None).map_err(|e| format!("{e}"))?;
        let ii = [vk::DescriptorImageInfo::default().image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .image_view(view).sampler(sampler)];
        let bi = [vk::DescriptorBufferInfo::default().buffer(m.out).range(vk::WHOLE_SIZE)];
        let writes = [vk::WriteDescriptorSet::default().dst_set(m.set).dst_binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&ii),
            vk::WriteDescriptorSet::default().dst_set(m.set).dst_binding(1)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&bi)];
        vk.device.update_descriptor_sets(&writes, &[]);
        vk.device.begin_command_buffer(m.cmd, &vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(|e| format!("{e}"))?;
        vk.device.cmd_bind_pipeline(m.cmd, vk::PipelineBindPoint::COMPUTE, m.pipe);
        vk.device.cmd_bind_descriptor_sets(m.cmd, vk::PipelineBindPoint::COMPUTE, m.pipe_layout, 0, &[m.set], &[]);
        for (mip, mm) in l.mips.iter().enumerate() {
            let pc = decode_push(l, case, &bases, out_size, mip);
            vk.device.cmd_push_constants(m.cmd, m.pipe_layout, vk::ShaderStageFlags::COMPUTE, 0,
                std::slice::from_raw_parts(pc.as_ptr().cast(), DECODE_PUSH as usize));
            vk.device.cmd_dispatch(m.cmd, (mm.width + 7) / 8, (mm.height + 7) / 8, 1);
            barrier_memory(vk, m.cmd, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::SHADER_READ,
                vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::COMPUTE_SHADER);
        }
        barrier_memory(vk, m.cmd, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::HOST_READ,
            vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::HOST);
        vk.device.end_command_buffer(m.cmd).map_err(|e| format!("{e}"))?;
        submit_wait(vk, m.cmd).map_err(|e| format!("{e}"))?;
        let data = std::slice::from_raw_parts(vk.device.map_memory(m.out_mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
            .map_err(|e| format!("{e}"))? as *const u8, out_size as usize).to_vec();
        vk.device.unmap_memory(m.out_mem);
        for (mip, mm) in l.mips.iter().enumerate() {
            let b = bases[mip] as usize * 4;
            for (i, want) in expect[mip].iter().enumerate() {
                let got = u32::from_le_bytes(data[b + i * 4..b + i * 4 + 4].try_into().unwrap());
                if got != *want {
                    let bx = i as u32 % mm.width;
                    let by = i as u32 / mm.width;
                    return Err(format!("S10BC decode {} {} mip={mip} bx={bx} by={by} expected={:#010x} got={:#010x}",
                        case.id, bc.name, want, got));
                }
            }
        }
    }
    destroy(vk, m);
    Ok(())
}


fn control(vk: &Vk, case: &Case, bc: &Bc, l: &Layout) -> Result<(), String> {
    if bc.name == "BC7" { return Ok(()); }
    let (linear, _tiled, expect) = solid(case, l, bc);
    let mut out_size = 0u64;
    let mut bases = Vec::new();
    for m in &l.mips { bases.push((out_size / 4) as u32); out_size += u64::from(m.width) * u64::from(m.height) * 4; }
    unsafe {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D).format(bc.vk)
            .extent(vk::Extent3D { width: case.w, height: case.h, depth: 1 })
            .mip_levels(l.mips.len() as u32).array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1).tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST)
            .sharing_mode(vk::SharingMode::EXCLUSIVE).initial_layout(vk::ImageLayout::UNDEFINED);
        let image = vk.device.create_image(&info, None).map_err(|e| format!("{e}"))?;
        let req = vk.device.get_image_memory_requirements(image);
        let ty = vk.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or("control mem")?;
        let memory = vk.device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty), None).map_err(|e| format!("{e}"))?;
        vk.device.bind_image_memory(image, memory, 0).map_err(|e| format!("{e}"))?;
        let total: u64 = linear.iter().map(|m| m.len() as u64).sum();
        let (staging, staging_mem) = host_buffer(vk, total)?;
        host_write(vk, staging, staging_mem, &linear.concat());
        let (out, out_mem) = vk.buffer(out_size, vk::BufferUsageFlags::STORAGE_BUFFER,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)?;
        let (pool, cmd) = commands(vk)?;
        vk.device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(|e| format!("{e}"))?;
        let bar = vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::UNDEFINED).new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .src_access_mask(vk::AccessFlags::empty()).dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .image(image).subresource_range(vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).base_mip_level(0).level_count(l.mips.len() as u32).base_array_layer(0).layer_count(1));
        vk.device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[], &[bar]);
        let mut offset = 0u64;
        let mut copies = Vec::new();
        for (mip, m) in l.mips.iter().enumerate() {
            let tw = (case.w >> mip).max(1); let th = (case.h >> mip).max(1);
            copies.push(vk::BufferImageCopy::default().buffer_offset(offset)
                .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).mip_level(mip as u32).layer_count(1))
                .image_extent(vk::Extent3D { width: tw, height: th, depth: 1 }));
            offset += (m.width * m.height * bc.eb) as u64;
        }
        vk.device.cmd_copy_buffer_to_image(cmd, staging, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &copies);
        let bar = vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL).new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE).dst_access_mask(vk::AccessFlags::SHADER_READ)
            .image(image).subresource_range(vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).base_mip_level(0).level_count(l.mips.len() as u32).base_array_layer(0).layer_count(1));
        vk.device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COMPUTE_SHADER, vk::DependencyFlags::empty(), &[], &[], &[bar]);
        vk.device.end_command_buffer(cmd).map_err(|e| format!("{e}"))?;
        submit_wait(vk, cmd)?;
        // Same decode pipeline and comparison as the forced image.
        let set_layout = descriptor_layout(vk)?;
        let pipe_layout = vk.device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&[set_layout])
            .push_constant_ranges(&[vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).offset(0).size(DECODE_PUSH)]), None).map_err(|e| format!("{e}"))?;
        let module = shader(vk, include_bytes!(concat!(env!("OUT_DIR"), "/bc_decode.spv")))?;
        let pipe = vk.device.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default()
            .stage(vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main")).layout(pipe_layout)], None)
            .map_err(|(_, e)| format!("{e}"))?[0];
        let desc_pool = vk.device.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[
            vk::DescriptorPoolSize::default().ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).descriptor_count(1),
            vk::DescriptorPoolSize::default().ty(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(1)]), None).map_err(|e| format!("{e}"))?;
        let set = vk.device.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(desc_pool).set_layouts(&[set_layout])).map_err(|e| format!("{e}"))?[0];
        let view = vk.device.create_image_view(&vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(bc.vk)
            .subresource_range(vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).base_mip_level(0).level_count(l.mips.len() as u32).base_array_layer(0).layer_count(1)), None).map_err(|e| format!("{e}"))?;
        let sampler = vk.device.create_sampler(&vk::SamplerCreateInfo::default().mag_filter(vk::Filter::NEAREST).min_filter(vk::Filter::NEAREST), None).map_err(|e| format!("{e}"))?;
        let ii = [vk::DescriptorImageInfo::default().image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL).image_view(view).sampler(sampler)];
        let bi = [vk::DescriptorBufferInfo::default().buffer(out).range(vk::WHOLE_SIZE)];
        let writes = [vk::WriteDescriptorSet::default().dst_set(set).dst_binding(0).descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&ii),
            vk::WriteDescriptorSet::default().dst_set(set).dst_binding(1).descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&bi)];
        vk.device.update_descriptor_sets(&writes, &[]);
        vk.device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(|e| format!("{e}"))?;
        vk.device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipe);
        vk.device.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::COMPUTE, pipe_layout, 0, &[set], &[]);
        for (mip, m) in l.mips.iter().enumerate() {
            let pc = decode_push(l, case, &bases, out_size, mip);
            vk.device.cmd_push_constants(cmd, pipe_layout, vk::ShaderStageFlags::COMPUTE, 0, std::slice::from_raw_parts(pc.as_ptr().cast(), DECODE_PUSH as usize));
            vk.device.cmd_dispatch(cmd, (m.width + 7) / 8, (m.height + 7) / 8, 1);
            barrier_memory(vk, cmd, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::SHADER_READ, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::COMPUTE_SHADER);
        }
        barrier_memory(vk, cmd, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::HOST_READ, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::HOST);
        vk.device.end_command_buffer(cmd).map_err(|e| format!("{e}"))?;
        submit_wait(vk, cmd)?;
        let data = std::slice::from_raw_parts(vk.device.map_memory(out_mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).map_err(|e| format!("{e}"))? as *const u8, out_size as usize).to_vec();
        vk.device.unmap_memory(out_mem);
        for (mip, m) in l.mips.iter().enumerate() {
            let b = bases[mip] as usize * 4;
            for (i, want) in expect[mip].iter().enumerate() {
                let got = u32::from_le_bytes(data[b + i*4..b+i*4+4].try_into().unwrap());
                if got != *want { let bx = i as u32 % m.width; let by = i as u32 / m.width; return Err(format!("control {} {} mip={mip} bx={bx} by={by} expected={:#010x} got={:#010x}", case.id, bc.name, want, got)); }
            }
        }
        vk.device.destroy_image_view(view, None); vk.device.destroy_sampler(sampler, None);
        vk.device.destroy_pipeline(pipe, None); vk.device.destroy_pipeline_layout(pipe_layout, None); vk.device.destroy_shader_module(module, None);
        vk.device.destroy_descriptor_pool(desc_pool, None); vk.device.destroy_descriptor_set_layout(set_layout, None);
        vk.device.destroy_buffer(out, None); vk.device.free_memory(out_mem, None);
        vk.device.destroy_buffer(staging, None); vk.device.free_memory(staging_mem, None);
        vk.device.destroy_image(image, None); vk.device.free_memory(memory, None);
        vk.device.destroy_command_pool(pool, None);
    }
    Ok(())
}

pub fn run(vk: &Vk) -> bool {
    let mut ok = true;
    let only = std::env::var("INPLACE_BC_ONLY").unwrap_or_default();
    let want = std::env::var("INPLACE_BC_CASE").unwrap_or_default();
    let cases: Vec<Case> = std::iter::once(C8).chain(CASES).filter(|c| want.is_empty() || c.id == want).collect();
    for case in &cases {
        for bc in &BCS {
            let l = match layout(case, bc) { Ok(l) => l, Err(e) => { println!("S10BC {e}"); ok = false; continue; } };
            if only == "control" {
                match control(vk, case, bc, &l) {
                    Ok(()) if bc.name != "BC7" => println!("S10BC control {:<10} {}: OK", case.id, bc.name),
                    Ok(()) => {}
                    Err(e) => { ok = false; println!("S10BC CONTROL FAIL {e}"); }
                }
                continue;
            }
            match bytes(vk, case, bc, &l) {
                Ok(()) => println!("S10BC bytes {:<10} {}: OK", case.id, bc.name),
                Err(e) => { ok = false; println!("{e}"); }
            }
            match decode(vk, case, bc, &l) {
                Ok(()) if bc.name != "BC7" => println!("S10BC decode {:<10} {}: OK", case.id, bc.name),
                Ok(()) => {}
                Err(e) => { ok = false; println!("{e}"); }
            }
            if std::env::var_os("INPLACE_CONTROL").is_some() {
                match control(vk, case, bc, &l) {
                    Ok(()) if bc.name != "BC7" => println!("S10BC control {:<10} {}: OK", case.id, bc.name),
                    Ok(()) => {}
                    Err(e) => println!("S10BC CONTROL FAIL {e}"),
                }
            }
        }
    }
    ok
}
