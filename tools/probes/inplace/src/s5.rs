use crate::cases::{CASES, Case, eq_desc, fill, masks};
use crate::vk::{Vk, spirv};
use ash::vk;
use victory_formats::texture::{Layout, Swizzle};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Src { Vram, Gtt }

impl Src {
    fn name(self) -> &'static str { match self { Src::Vram => "vram", Src::Gtt => "gtt" } }
}

pub fn run(vk: &Vk) -> (bool, bool) {
    let mut ok = true;
    let mut modes = Vec::new();
    for case in &CASES {
        for eb in [8u32, 16] {
            for sw in [Swizzle::SW_4KB_S, Swizzle::SW_64KB_D] {
                for src in [Src::Vram, Src::Gtt] {
                    match one(vk, case, eb, sw, src, false) {
                        Ok(Some(gbps)) => {
                            println!(
                                "S5    {:<10} {}B {:<7} src={}: OK",
                                case.id, eb, mode_name(sw), src.name()
                            );
                            modes.push((case.id, eb, sw, src, gbps));
                        }
                        Ok(None) => println!(
                            "S5    {:<10} {}B {:<7} src={}: OK",
                            case.id, eb, mode_name(sw), src.name()
                        ),
                        Err(e) => {
                            ok = false;
                            println!(
                                "MISMATCH S5 {} {}B {} src={}: {}",
                                case.id, eb, mode_name(sw), src.name(), e
                            );
                        }
                    }
                }
            }
        }
    }
    // Throughput on the largest case, both modes/sizes/sources.
    let case = &CASES[4];
    for eb in [8u32, 16] {
        for sw in [Swizzle::SW_4KB_S, Swizzle::SW_64KB_D] {
            for src in [Src::Vram, Src::Gtt] {
                match one(vk, case, eb, sw, src, true) {
                    Ok(Some(gbps)) => {
                        let m = &Layout::new(&eq_desc(case, eb, sw)).unwrap().mips;
                        let bytes: u64 = m.iter().map(|m| u64::from(m.width) * u64::from(m.height) * u64::from(eb)).sum();
                        let ms = bytes as f64 / (gbps * 1e6);
                        println!(
                            "THROUGHPUT S5 c4096 {}B {} src={}: {:.2} GB/s ({:.3} ms/pass, {:.1} MiB) -> 34 MB/frame ≈ {:.2} ms",
                            eb, mode_name(sw), src.name(), gbps, ms, bytes as f64 / 1048576.0, 34.0 / gbps
                        );
                    }
                    _ => ok = false,
                }
            }
        }
    }
    let _ = modes;
    (ok, true)
}

fn mode_name(s: Swizzle) -> &'static str {
    if s == Swizzle::SW_4KB_S { "4KB_S" } else { "64KB_D" }
}

fn one(vk: &Vk, case: &Case, eb: u32, sw: Swizzle, src: Src, measure: bool) -> Result<Option<f64>, String> {
    let layout = Layout::new(&eq_desc(case, eb, sw)).map_err(|e| format!("{e:?}"))?;
    if layout.size >= 4 << 30 { return Err("layout over 4 GiB".into()); }
    let (linear, tiled) = fill(case, eb, &layout);
    let (xm, ym) = masks(eb, sw);
    let mut mask_words = [0u32; 32];
    mask_words[..16].copy_from_slice(&xm);
    mask_words[16..].copy_from_slice(&ym);
    let mut dst_size = 0u64;
    let mut bases = [0u32; 16];
    for (i, m) in layout.mips.iter().enumerate() {
        bases[i] = (dst_size / 4) as u32;
        dst_size += u64::from(m.width) * u64::from(m.height) * u64::from(eb);
    }
    unsafe {
        let (src_buf, src_mem) = match src {
            Src::Vram => {
                let (b, m) = vk.buffer(
                    layout.size,
                    vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
                    vk::MemoryPropertyFlags::DEVICE_LOCAL,
                    vk::MemoryPropertyFlags::empty(),
                )?;
                let (st, sm) = host_upload(vk, &tiled)?;
                let (pool, cmd) = commands(vk)?;
                begin(vk, cmd)?;
                copy(vk, cmd, st, b, layout.size);
                end_submit(vk, cmd)?;
                vk.device.destroy_buffer(st, None);
                vk.device.free_memory(sm, None);
                (b, m)
            }
            Src::Gtt => {
                let (b, m) = vk.buffer(
                    layout.size,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
                    vk::MemoryPropertyFlags::empty(),
                )?;
                write_mem(vk, m, &tiled)?;
                (b, m)
            }
        };
        let (dst, dst_mem) = vk.buffer(
            dst_size,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
            vk::MemoryPropertyFlags::empty(),
        )?;
        let (read, read_memory) = vk.buffer(
            dst_size,
            vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let (ubo, ubo_mem) = vk.buffer(
            128,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            vk::MemoryPropertyFlags::empty(),
        )?;
        write_mem(vk, ubo_mem, bytemuck(&mask_words))?;
        let set_layout = descriptor_layout(vk)?;
        let pipe_layout = vk.device.create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&[set_layout])
                .push_constant_ranges(&[vk::PushConstantRange::default()
                    .stage_flags(vk::ShaderStageFlags::COMPUTE).offset(0).size(44)]),
            None,
        ).map_err(|e| format!("{e}"))?;
        let module = shader(vk)?;
        let pipe = vk.device.create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::default()
                .stage(vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main"))
                .layout(pipe_layout)],
            None,
        ).map_err(|(_, e)| format!("{e}"))?[0];
        let pool = vk.device.create_descriptor_pool(
            &vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[
                vk::DescriptorPoolSize::default().ty(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(2),
                vk::DescriptorPoolSize::default().ty(vk::DescriptorType::UNIFORM_BUFFER).descriptor_count(1),
            ]), None).map_err(|e| format!("{e}"))?;
        let set = vk.device.allocate_descriptor_sets(
            &vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&[set_layout]),
        ).map_err(|e| format!("{e}"))?[0];
        let b0 = [vk::DescriptorBufferInfo::default().buffer(src_buf).range(vk::WHOLE_SIZE)];
        let b1 = [vk::DescriptorBufferInfo::default().buffer(dst).range(vk::WHOLE_SIZE)];
        let b2 = [vk::DescriptorBufferInfo::default().buffer(ubo).range(vk::WHOLE_SIZE)];
        let writes = [
            vk::WriteDescriptorSet::default().dst_set(set).dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&b0),
            vk::WriteDescriptorSet::default().dst_set(set).dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&b1),
            vk::WriteDescriptorSet::default().dst_set(set).dst_binding(2)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER).buffer_info(&b2),
        ];
        vk.device.update_descriptor_sets(&writes, &[]);
        let (pool_cmd, cmd) = commands(vk)?;
        let query = if measure {
            let q = vk.device.create_query_pool(
                &vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2),
                None).map_err(|e| format!("{e}"))?;
            Some(q)
        } else { None };
        begin(vk, cmd)?;
        if let Some(q) = query {
            vk.device.cmd_reset_query_pool(cmd, q, 0, 2);
            vk.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, q, 0);
        }
        vk.device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipe);
        vk.device.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::COMPUTE, pipe_layout, 0, &[set], &[]);
        let reps = if measure { 20 } else { 1 };
        for _ in 0..reps {
            for (mip, m) in layout.mips.iter().enumerate() {
                let bw = layout.block[0].trailing_zeros();
                let bh = layout.block[1].trailing_zeros();
                let bl = layout.alignment.trailing_zeros();
                let (tx, ty) = m.tail.map_or((0, 0), |t| (t.x, t.y));
                let pc = [
                    m.width, m.height, m.offset as u32, m.pitch >> bw,
                    tx, ty, bw, bh, bl, eb / 4, bases[mip],
                ];
                vk.device.cmd_push_constants(cmd, pipe_layout, vk::ShaderStageFlags::COMPUTE, 0,
                    std::slice::from_raw_parts(pc.as_ptr().cast(), 44));
                vk.device.cmd_dispatch(cmd, (m.width + 7) / 8, (m.height + 7) / 8, 1);
            }
            if measure {
                barrier(vk, cmd, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::SHADER_READ);
            }
        }
        if let Some(q) = query {
            vk.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, q, 1);
        }
        barrier(vk, cmd, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::TRANSFER_READ);
        copy(vk, cmd, dst, read, dst_size);
        end_submit(vk, cmd)?;
        let gbps = if let Some(q) = query {
            let mut t = [0u64; 2];
            vk.device.get_query_pool_results(q, 0, &mut t, vk::QueryResultFlags::WAIT | vk::QueryResultFlags::TYPE_64)
                .map_err(|e| format!("{e}"))?;
            let ns = (t[1] - t[0]) as f64 * f64::from(vk.timestamp_period);
            let bytes: u64 = layout.mips.iter().map(|m| u64::from(m.width) * u64::from(m.height) * u64::from(eb)).sum();
            vk.device.destroy_query_pool(q, None);
            Some(bytes as f64 / (ns / 20.0))
        } else { None };
        let got = read_mem(vk, read_memory, dst_size)?;
        for (mip, m) in layout.mips.iter().enumerate() {
            let b = bases[mip] as usize * 4;
            let w = m.width as usize;
            for y in 0..m.height as usize {
                for x in 0..w {
                    let at = b + (y * w + x) * eb as usize;
                    let want = &linear[mip][(y * w + x) * eb as usize..(y * w + x + 1) * eb as usize];
                    if &got[at..at + eb as usize] != want {
                        let word = u32::from_le_bytes(got[at..at + 4].try_into().unwrap());
                        return Err(format!(
                            "mip={mip} x={x} y={y} expected={:08x} got={word:08x}",
                            u32::from_le_bytes(want[..4].try_into().unwrap())
                        ));
                    }
                }
            }
        }
        vk.device.destroy_buffer(src_buf, None); vk.device.free_memory(src_mem, None);
        vk.device.destroy_buffer(dst, None); vk.device.free_memory(dst_mem, None);
        vk.device.destroy_buffer(read, None); vk.device.free_memory(read_memory, None);
        vk.device.destroy_buffer(ubo, None); vk.device.free_memory(ubo_mem, None);
        vk.device.destroy_pipeline(pipe, None);
        vk.device.destroy_pipeline_layout(pipe_layout, None);
        vk.device.destroy_shader_module(module, None);
        vk.device.destroy_descriptor_pool(pool, None);
        vk.device.destroy_descriptor_set_layout(set_layout, None);
        vk.device.destroy_command_pool(pool_cmd, None);
        Ok(gbps)
    }
}

fn shader(vk: &Vk) -> Result<vk::ShaderModule, String> {
    let code = spirv(include_bytes!(concat!(env!("OUT_DIR"), "/s5_detile.spv")));
    unsafe { vk.device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
        .map_err(|e| format!("{e}")) }
}

fn descriptor_layout(vk: &Vk) -> Result<vk::DescriptorSetLayout, String> {
    unsafe { vk.device.create_descriptor_set_layout(
        &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[
            vk::DescriptorSetLayoutBinding::default().binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default().binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default().binding(2)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER).descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        ]), None).map_err(|e| format!("{e}")) }
}

fn bytemuck(words: &[u32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), words.len() * 4) }
}

fn host_upload(vk: &Vk, bytes: &[u8]) -> Result<(vk::Buffer, vk::DeviceMemory), String> {
    let (b, m) = unsafe { vk.buffer(bytes.len() as u64, vk::BufferUsageFlags::TRANSFER_SRC,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        vk::MemoryPropertyFlags::empty()) }?;
    write_mem(vk, m, bytes)?;
    Ok((b, m))
}

fn write_mem(vk: &Vk, memory: vk::DeviceMemory, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        let dst = vk.device.map_memory(memory, 0, bytes.len() as u64, vk::MemoryMapFlags::empty())
            .map_err(|e| format!("map: {e}"))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), bytes.len());
        vk.device.unmap_memory(memory);
    }
    Ok(())
}

fn read_mem(vk: &Vk, memory: vk::DeviceMemory, size: u64) -> Result<Vec<u8>, String> {
    unsafe {
        let src = vk.device.map_memory(memory, 0, size, vk::MemoryMapFlags::empty())
            .map_err(|e| format!("map: {e}"))?;
        let out = std::slice::from_raw_parts(src.cast::<u8>(), size as usize).to_vec();
        vk.device.unmap_memory(memory);
        Ok(out)
    }
}

fn commands(vk: &Vk) -> Result<(vk::CommandPool, vk::CommandBuffer), String> {
    unsafe {
        let pool = vk.device.create_command_pool(&vk::CommandPoolCreateInfo::default()
            .queue_family_index(vk.queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None).map_err(|e| format!("{e}"))?;
        let cmd = vk.device.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default()
            .command_pool(pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1))
            .map_err(|e| format!("{e}"))?[0];
        Ok((pool, cmd))
    }
}

fn begin(vk: &Vk, cmd: vk::CommandBuffer) -> Result<(), String> {
    unsafe { vk.device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()
        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(|e| format!("{e}")) }
}

fn end_submit(vk: &Vk, cmd: vk::CommandBuffer) -> Result<(), String> {
    unsafe {
        vk.device.end_command_buffer(cmd).map_err(|e| format!("{e}"))?;
        vk.device.queue_submit(vk.queue, &[vk::SubmitInfo::default().command_buffers(&[cmd])], vk::Fence::null())
            .map_err(|e| format!("{e}"))?;
        vk.device.device_wait_idle().map_err(|e| format!("{e}"))?;
    }
    Ok(())
}

fn copy(vk: &Vk, cmd: vk::CommandBuffer, src: vk::Buffer, dst: vk::Buffer, size: u64) {
    unsafe { vk.device.cmd_copy_buffer(cmd, src, dst, &[vk::BufferCopy::default().size(size)]); }
}

fn barrier(vk: &Vk, cmd: vk::CommandBuffer, src: vk::AccessFlags, dst: vk::AccessFlags) {
    unsafe { vk.device.cmd_pipeline_barrier(cmd,
        vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::ALL_COMMANDS,
        vk::DependencyFlags::empty(),
        &[vk::MemoryBarrier::default().src_access_mask(src).dst_access_mask(dst)], &[], &[]); }
}
