use crate::cases::{CASES, Case, eq_desc, fill};
use crate::s10::{
    alias_buffer_usage, barrier_image, barrier_memory, commands, descriptor_layout,
    host_write, shader, submit_wait,
};
use crate::vk::{FORCE_4KB_D, Vk};
use ash::vk;
use victory_formats::texture::{Desc, Dimension, Layout, Swizzle};

#[repr(C)]
#[derive(Clone, Copy)]
struct PermPush {
    elements: u32,
    words: u32,
    eb_log2: u32,
    groups_x: u32,
    limit: u32,
}
const PERM_PUSH: u32 = std::mem::size_of::<PermPush>() as u32;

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

fn perm_desc(side: u32, eb: u32, swizzle: Swizzle) -> Desc {
    Desc {
        dimension: Dimension::Tex2d,
        width: side,
        height: side,
        depth: 1,
        mips: 1,
        element_bytes: eb,
        block: 1,
        samples: 1,
        swizzle,
    }
}

fn permutation(eb: u32) -> Result<Vec<u32>, String> {
    let side = if eb == 8 { 2048 } else { 1024 };
    let ls = Layout::new(&perm_desc(side, eb, Swizzle::SW_4KB_S)).map_err(|e| format!("{e:?}"))?;
    let ld = Layout::new(&perm_desc(side, eb, Swizzle::SW_4KB_D)).map_err(|e| format!("{e:?}"))?;
    let n = (256 / eb) as usize;
    let mut perm = vec![u32::MAX; n];
    for y in 0..side {
        for x in 0..side {
            let os = ls.offset(0, x, y, 0).map_err(|e| format!("4KB_S offset: {e:?}"))?;
            let od = ld.offset(0, x, y, 0).map_err(|e| format!("4KB_D offset: {e:?}"))?;
            if os >> 8 != od >> 8 {
                return Err(format!("element ({x},{y}) changed 256-byte block"));
            }
            let i = ((os & 255) / u64::from(eb)) as usize;
            let j = ((od & 255) / u64::from(eb)) as u32;
            if perm[i] != u32::MAX && perm[i] != j {
                return Err(format!("permutation not fixed at slot {i}"));
            }
            perm[i] = j;
        }
    }
    let mut seen = vec![false; n];
    for (i, j) in perm.iter().enumerate() {
        if *j == u32::MAX {
            return Err(format!("permutation slot {i} undefined"));
        }
        let j = *j as usize;
        if j >= n || seen[j] {
            return Err(format!("permutation not bijective at slot {i}"));
        }
        seen[j] = true;
    }
    Ok(perm)
}

fn perm_set_layout(vk: &Vk) -> Result<vk::DescriptorSetLayout, String> {
    unsafe {
        vk.device
            .create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(0)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE),
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(1)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE),
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(2)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE),
                ]),
                None,
            )
            .map_err(|e| format!("perm set layout: {e}"))
    }
}

enum Outcome {
    Pass(Option<f64>),
    Skip,
}

fn one(
    vk: &Vk,
    case: &Case,
    eb: u32,
    format: vk::Format,
    perm: &[u32],
    measure: bool,
) -> Result<Outcome, String> {
    let layout_s = Layout::new(&eq_desc(case, eb, Swizzle::SW_4KB_S)).map_err(|e| format!("{e:?}"))?;
    let layout_d = Layout::new(&eq_desc(case, eb, Swizzle::SW_4KB_D)).map_err(|e| format!("{e:?}"))?;
    if layout_s.size != layout_d.size {
        return Err(format!("4KB_S size {} != 4KB_D size {}", layout_s.size, layout_d.size));
    }
    if layout_s.size % 256 != 0 {
        return Err(format!("layout size {} is not a multiple of 256", layout_s.size));
    }
    if perm.len() != (256 / eb) as usize {
        return Err(format!("permutation has {} slots, expected {}", perm.len(), 256 / eb));
    }
    let (linear, tiled_s) = fill(case, eb, &layout_s);
    let elements = (layout_s.size / u64::from(eb)) as u32;
    let words = eb / 4;
    let eb_log2 = eb.trailing_zeros();
    let groups = u64::from(elements).div_ceil(256);
    let groups_x = groups.min(65535) as u32;
    let groups_y = groups.div_ceil(65535) as u32;
    let limit = (layout_s.size / 4) as u32;
    // CPU check of the highest destination index the shader can write.
    for e in 0..elements {
        let so = u64::from(e) * u64::from(eb);
        let slot = ((so & 255) / u64::from(eb)) as usize;
        let dof = (so & !255u64) | (u64::from(perm[slot]) * u64::from(eb));
        assert!(so + u64::from(eb) <= layout_s.size, "source index out of bounds");
        assert!(dof + u64::from(eb) <= layout_s.size, "destination index out of bounds");
    }
    unsafe {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width: case.ew, height: case.eh, depth: 1 })
            .mip_levels(case.mips)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .flags(FORCE_4KB_D | vk::ImageCreateFlags::MUTABLE_FORMAT);
        let image = vk.device.create_image(&info, None).map_err(|e| format!("image: {e}"))?;
        let req = vk.device.get_image_memory_requirements(image);
        if req.size != layout_s.size {
            println!(
                "S5P {:<10} {}B SIZE MISMATCH driver={} 4KB_D={} 4KB_S={}",
                case.id, eb, req.size, layout_d.size, layout_s.size
            );
            vk.device.destroy_image(image, None);
            return Ok(Outcome::Skip);
        }
        let (alias, memory) = alias_buffer_usage(
            vk,
            image,
            req,
            layout_s.size,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
        )?;
        let (src, src_mem) = vk.buffer(
            layout_s.size,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            vk::MemoryPropertyFlags::empty(),
        )?;
        host_write(vk, src, src_mem, &tiled_s);
        let mut perm_bytes = Vec::with_capacity(perm.len() * 4);
        for p in perm {
            perm_bytes.extend_from_slice(&p.to_le_bytes());
        }
        let (perm_buf, perm_mem) = vk.buffer(
            perm_bytes.len() as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            vk::MemoryPropertyFlags::empty(),
        )?;
        host_write(vk, perm_buf, perm_mem, &perm_bytes);
        let mut out_size = 0u64;
        let mut bases = [0u32; 16];
        for (i, m) in layout_d.mips.iter().enumerate() {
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
        let perm_layout = perm_set_layout(vk)?;
        let perm_pipe_layout = vk
            .device
            .create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[perm_layout])
                    .push_constant_ranges(&[vk::PushConstantRange::default()
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                        .offset(0)
                        .size(PERM_PUSH)]),
                None,
            )
            .map_err(|e| format!("perm pipeline layout: {e}"))?;
        let perm_module = shader(vk, include_bytes!(concat!(env!("OUT_DIR"), "/s5_perm.spv")))?;
        let perm_pipe = vk
            .device
            .create_compute_pipelines(
                vk::PipelineCache::null(),
                &[vk::ComputePipelineCreateInfo::default()
                    .stage(
                        vk::PipelineShaderStageCreateInfo::default()
                            .stage(vk::ShaderStageFlags::COMPUTE)
                            .module(perm_module)
                            .name(c"main"),
                    )
                    .layout(perm_pipe_layout)],
                None,
            )
            .map_err(|(_, e)| format!("perm pipeline: {e}"))?[0];
        let fetch_layout = descriptor_layout(vk)?;
        let fetch_pipe_layout = vk
            .device
            .create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[fetch_layout])
                    .push_constant_ranges(&[vk::PushConstantRange::default()
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                        .offset(0)
                        .size(FETCH_PUSH)]),
                None,
            )
            .map_err(|e| format!("fetch pipeline layout: {e}"))?;
        let fetch_module = shader(vk, include_bytes!(concat!(env!("OUT_DIR"), "/s10_fetch.spv")))?;
        let fetch_pipe = vk
            .device
            .create_compute_pipelines(
                vk::PipelineCache::null(),
                &[vk::ComputePipelineCreateInfo::default()
                    .stage(
                        vk::PipelineShaderStageCreateInfo::default()
                            .stage(vk::ShaderStageFlags::COMPUTE)
                            .module(fetch_module)
                            .name(c"main"),
                    )
                    .layout(fetch_pipe_layout)],
                None,
            )
            .map_err(|(_, e)| format!("fetch pipeline: {e}"))?[0];
        let desc_pool = vk
            .device
            .create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(2)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize::default()
                            .ty(vk::DescriptorType::STORAGE_BUFFER)
                            .descriptor_count(4),
                        vk::DescriptorPoolSize::default()
                            .ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                            .descriptor_count(1),
                    ]),
                None,
            )
            .map_err(|e| format!("descriptor pool: {e}"))?;
        let perm_set = vk
            .device
            .allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(desc_pool)
                    .set_layouts(&[perm_layout]),
            )
            .map_err(|e| format!("perm descriptor set: {e}"))?[0];
        let fetch_set = vk
            .device
            .allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(desc_pool)
                    .set_layouts(&[fetch_layout]),
            )
            .map_err(|e| format!("fetch descriptor set: {e}"))?[0];
        let src_info = [vk::DescriptorBufferInfo::default().buffer(src).range(vk::WHOLE_SIZE)];
        let alias_info = [vk::DescriptorBufferInfo::default().buffer(alias).range(vk::WHOLE_SIZE)];
        let perm_info = [vk::DescriptorBufferInfo::default().buffer(perm_buf).range(vk::WHOLE_SIZE)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(perm_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&src_info),
            vk::WriteDescriptorSet::default()
                .dst_set(perm_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&alias_info),
            vk::WriteDescriptorSet::default()
                .dst_set(perm_set)
                .dst_binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&perm_info),
        ];
        vk.device.update_descriptor_sets(&writes, &[]);
        let image_info = [vk::DescriptorImageInfo::default()
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .image_view(view)
            .sampler(sampler)];
        let out_info = [vk::DescriptorBufferInfo::default().buffer(out).range(vk::WHOLE_SIZE)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(fetch_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&image_info),
            vk::WriteDescriptorSet::default()
                .dst_set(fetch_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&out_info),
        ];
        vk.device.update_descriptor_sets(&writes, &[]);
        let (pool_cmd, cmd) = commands(vk)?;
        let query = if measure {
            Some(
                vk.device
                    .create_query_pool(
                        &vk::QueryPoolCreateInfo::default()
                            .query_type(vk::QueryType::TIMESTAMP)
                            .query_count(2),
                        None,
                    )
                    .map_err(|e| format!("query pool: {e}"))?,
            )
        } else {
            None
        };
        vk.device
            .begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(|e| format!("begin: {e}"))?;
        barrier_image(vk, cmd, image, 0, case.mips);
        if let Some(q) = query {
            vk.device.cmd_reset_query_pool(cmd, q, 0, 2);
            vk.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, q, 0);
        }
        vk.device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, perm_pipe);
        vk.device.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            perm_pipe_layout,
            0,
            &[perm_set],
            &[],
        );
        let push = PermPush { elements, words, eb_log2, groups_x, limit };
        vk.device.cmd_push_constants(
            cmd,
            perm_pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            std::slice::from_raw_parts((&push as *const PermPush).cast(), PERM_PUSH as usize),
        );
        vk.device.cmd_dispatch(cmd, groups_x, groups_y, 1);
        barrier_memory(
            vk,
            cmd,
            vk::AccessFlags::SHADER_WRITE,
            vk::AccessFlags::SHADER_READ,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            vk::PipelineStageFlags::COMPUTE_SHADER,
        );
        if let Some(q) = query {
            vk.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, q, 1);
        }
        vk.device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, fetch_pipe);
        vk.device.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            fetch_pipe_layout,
            0,
            &[fetch_set],
            &[],
        );
        for (mip, m) in layout_d.mips.iter().enumerate() {
            let push = FetchPush { w: m.width, h: m.height, mip: mip as u32, words, base: bases[mip] };
            vk.device.cmd_push_constants(
                cmd,
                fetch_pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                std::slice::from_raw_parts((&push as *const FetchPush).cast(), FETCH_PUSH as usize),
            );
            vk.device.cmd_dispatch(cmd, (m.width + 7) / 8, (m.height + 7) / 8, 1);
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
        let gbps = if let Some(q) = query {
            let mut t = [0u64; 2];
            vk.device
                .get_query_pool_results(q, 0, &mut t, vk::QueryResultFlags::WAIT | vk::QueryResultFlags::TYPE_64)
                .map_err(|e| format!("query results: {e}"))?;
            let ns = (t[1] - t[0]) as f64 * f64::from(vk.timestamp_period);
            vk.device.destroy_query_pool(q, None);
            Some(layout_s.size as f64 / ns)
        } else {
            None
        };
        let data = std::slice::from_raw_parts(
            vk.device
                .map_memory(out_mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                .map_err(|e| format!("map: {e}"))? as *const u8,
            out_size as usize,
        )
        .to_vec();
        vk.device.unmap_memory(out_mem);
        for (mip, m) in layout_d.mips.iter().enumerate() {
            let b = bases[mip] as usize * 4;
            let w = m.width as usize;
            for y in 0..m.height as usize {
                for x in 0..w {
                    for k in 0..(eb / 4) as usize {
                        let at = b + (y * w + x) * eb as usize + k * 4;
                        let wb = (y * w + x) * eb as usize + k * 4;
                        let want = u32::from_le_bytes(linear[mip][wb..wb + 4].try_into().unwrap());
                        let got = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                        if got != want {
                            return Err(format!(
                                "mip={mip} x={x} y={y} word={k} expected={want:08x} got={got:08x}"
                            ));
                        }
                    }
                }
            }
        }
        vk.device.destroy_buffer(out, None);
        vk.device.free_memory(out_mem, None);
        vk.device.destroy_buffer(perm_buf, None);
        vk.device.free_memory(perm_mem, None);
        vk.device.destroy_buffer(src, None);
        vk.device.free_memory(src_mem, None);
        vk.device.destroy_buffer(alias, None);
        vk.device.free_memory(memory, None);
        vk.device.destroy_image(image, None);
        vk.device.destroy_pipeline(perm_pipe, None);
        vk.device.destroy_pipeline_layout(perm_pipe_layout, None);
        vk.device.destroy_shader_module(perm_module, None);
        vk.device.destroy_pipeline(fetch_pipe, None);
        vk.device.destroy_pipeline_layout(fetch_pipe_layout, None);
        vk.device.destroy_shader_module(fetch_module, None);
        vk.device.destroy_descriptor_pool(desc_pool, None);
        vk.device.destroy_descriptor_set_layout(perm_layout, None);
        vk.device.destroy_descriptor_set_layout(fetch_layout, None);
        vk.device.destroy_sampler(sampler, None);
        vk.device.destroy_image_view(view, None);
        vk.device.destroy_command_pool(pool_cmd, None);
        Ok(Outcome::Pass(gbps))
    }
}

const C8: Case = Case { id: "c8", w: 8, h: 8, ew: 2, eh: 2, mips: 2 };

pub fn run(vk: &Vk) -> bool {
    let mut ok = true;
    let want = std::env::var("INPLACE_S5P_CASE").unwrap_or_default();
    let cases: Vec<Case> = std::iter::once(C8)
        .chain(CASES)
        .filter(|c| want.is_empty() || c.id == want)
        .collect();
    let perms = [(8u32, permutation(8)), (16u32, permutation(16))];
    for (eb, perm) in &perms {
        match perm {
            Ok(p) => println!("S5P permutation {}B: bijective {:?}", eb, p),
            Err(e) => {
                ok = false;
                println!("S5P permutation {}B: FAIL {e}", eb);
            }
        }
    }
    let formats = [(8u32, vk::Format::R32G32_UINT), (16u32, vk::Format::R32G32B32A32_UINT)];
    for case in &cases {
        for (eb, format) in formats {
            let perm = match perms.iter().find(|(b, _)| *b == eb).and_then(|(_, p)| p.as_ref().ok()) {
                Some(p) => p,
                None => continue,
            };
            match one(vk, case, eb, format, perm, false) {
                Ok(Outcome::Pass(_)) => println!("S5P {:<10} {}B src=gtt: OK", case.id, eb),
                Ok(Outcome::Skip) => {}
                Err(e) => {
                    ok = false;
                    println!("MISMATCH S5P {} {}B src=gtt: {}", case.id, eb, e);
                }
            }
        }
    }
    if !want.is_empty() && want != "c4096" {
        return ok;
    }
    for (eb, format) in formats {
        let perm = match perms.iter().find(|(b, _)| *b == eb).and_then(|(_, p)| p.as_ref().ok()) {
            Some(p) => p,
            None => continue,
        };
        match one(vk, &CASES[4], eb, format, perm, true) {
            Ok(Outcome::Pass(Some(gbps))) => {
                let layout = Layout::new(&eq_desc(&CASES[4], eb, Swizzle::SW_4KB_S)).unwrap();
                let bytes = layout.size as f64;
                let ms = bytes / (gbps * 1e6);
                println!(
                    "THROUGHPUT S5P c4096 {}B src=gtt: {:.2} GB/s ({:.3} ms/pass, {:.1} MiB) -> 34 MB/frame ≈ {:.2} ms",
                    eb,
                    gbps,
                    ms,
                    bytes / 1048576.0,
                    34.0 / gbps
                );
            }
            Ok(Outcome::Pass(None)) | Ok(Outcome::Skip) => {}
            Err(e) => {
                ok = false;
                println!("MISMATCH S5P c4096 {}B src=gtt throughput: {}", eb, e);
            }
        }
    }
    ok
}
