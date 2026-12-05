//! SPARSE probes: what a `vkQueueBindSparse` of 64 KiB pages costs on this
//! card and driver, in the thread that calls it and on the other queues.
//!
//! Safety rules (as `tools/probes/inplace`): the validation layer aborts on
//! any ERROR before anything is submitted; every page of the sparse buffer is
//! bound before the first read and only ever rebound to another live page
//! (never unbound); the GPU reads the sparse buffer only after the bind it
//! depends on signalled, and the next bind waits (CPU) for that read to end.
//! The busy load writes only a plain buffer of its own.

use ash::vk;
use std::ffi::CStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

const PAGE: u64 = 64 << 10;
const PAGE_WORDS: u32 = (PAGE / 4) as u32;
const PAGES: u32 = 1024;
const SECOND: u64 = 1_000_000_000;

unsafe extern "system" fn debug_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _types: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user: *mut std::ffi::c_void,
) -> vk::Bool32 {
    if !severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) || data.is_null() {
        return vk::FALSE;
    }
    let d = unsafe { &*data };
    let s = |p: *const std::os::raw::c_char| {
        if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
    };
    eprintln!("VVL-ABORT [{}] {}", s(d.p_message_id_name), s(d.p_message));
    std::process::abort();
}

struct Ctx {
    _entry: ash::Entry,
    _instance: ash::Instance,
    dev: ash::Device,
    mem: vk::PhysicalDeviceMemoryProperties,
    general: (u32, vk::Queue),
    compute: (u32, vk::Queue),
    sparse: Option<(u32, vk::Queue)>,
}

fn guard() -> Result<String, String> {
    let maps = std::fs::read_to_string("/proc/self/maps").map_err(|e| e.to_string())?;
    let mut first = None;
    for line in maps.lines().filter(|l| l.contains("libvulkan_radeon.so")) {
        if let Some(p) = line.split_whitespace().find(|p| p.contains("libvulkan_radeon.so")) {
            if p.contains("/.scratch/mesa-inplace-inst/") || p.contains("/deps/mesa-inst/") {
                return Ok(p.to_string());
            }
            first.get_or_insert_with(|| p.to_string());
        }
    }
    Err(format!("needs our RADV (loaded: {})", first.unwrap_or_else(|| "none".into())))
}

impl Ctx {
    unsafe fn new() -> Result<Ctx, String> {
        unsafe {
            let entry = ash::Entry::load().map_err(|e| format!("loader: {e}"))?;
            let app = vk::ApplicationInfo::default()
                .application_name(c"sparse-probes")
                .api_version(vk::make_api_version(0, 1, 3, 0));
            let has_debug = entry
                .enumerate_instance_extension_properties(None)
                .unwrap_or_default()
                .iter()
                .any(|e| CStr::from_ptr(e.extension_name.as_ptr()) == ash::ext::debug_utils::NAME);
            let ext = [ash::ext::debug_utils::NAME.as_ptr()];
            let mut dbg = vk::DebugUtilsMessengerCreateInfoEXT::default()
                .message_severity(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING)
                .message_type(vk::DebugUtilsMessageTypeFlagsEXT::GENERAL | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION)
                .pfn_user_callback(Some(debug_callback));
            let mut ii = vk::InstanceCreateInfo::default().application_info(&app);
            if has_debug {
                ii = ii.enabled_extension_names(&ext).push_next(&mut dbg);
            }
            let instance = entry.create_instance(&ii, None).map_err(|e| format!("instance: {e}"))?;
            if has_debug {
                let l = ash::ext::debug_utils::Instance::new(&entry, &instance);
                l.create_debug_utils_messenger(&dbg, None).map_err(|e| format!("messenger: {e}"))?;
            }
            println!("VVL messenger: {}", if has_debug { "on (ERROR aborts)" } else { "unavailable" });
            let physical = instance
                .enumerate_physical_devices()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|&p| instance.get_physical_device_properties(p).vendor_id == 0x1002)
                .ok_or("no AMD device")?;
            let props = instance.get_physical_device_properties(physical);
            let mut driver = vk::PhysicalDeviceDriverProperties::default();
            let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
            instance.get_physical_device_properties2(physical, &mut p2);
            let dname = CStr::from_ptr(driver.driver_name.as_ptr()).to_string_lossy().into_owned();
            let dinfo = CStr::from_ptr(driver.driver_info.as_ptr()).to_string_lossy().into_owned();
            println!(
                "DEVICE {} | {dname} {dinfo}",
                CStr::from_ptr(props.device_name.as_ptr()).to_string_lossy()
            );
            if !dname.contains("radv") {
                return Err("not RADV".into());
            }
            let feats = instance.get_physical_device_features(physical);
            let sp = props.sparse_properties;
            println!(
                "SPARSE features: binding={} residencyBuffer={} nonResidentStrict={} int64={}",
                feats.sparse_binding, feats.sparse_residency_buffer, sp.residency_non_resident_strict, feats.shader_int64
            );
            if feats.sparse_binding == 0 || feats.shader_int64 == 0 {
                return Err("no sparseBinding/shaderInt64".into());
            }
            let fams = instance.get_physical_device_queue_family_properties(physical);
            let mut general = None;
            let mut compute = None;
            let mut sparse = None;
            for (i, f) in fams.iter().enumerate() {
                let q = f.queue_flags;
                println!("FAMILY {i}: {q:?} x{}", f.queue_count);
                if q.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE | vk::QueueFlags::SPARSE_BINDING) {
                    general.get_or_insert(i as u32);
                } else if q.contains(vk::QueueFlags::COMPUTE) && !q.contains(vk::QueueFlags::GRAPHICS) {
                    compute.get_or_insert(i as u32);
                } else if q == vk::QueueFlags::SPARSE_BINDING {
                    sparse.get_or_insert(i as u32);
                }
            }
            let general = general.ok_or("no general queue with sparse binding")?;
            let compute = compute.ok_or("no compute-only queue")?;
            let prio = [1.0f32];
            let mut qi = vec![
                vk::DeviceQueueCreateInfo::default().queue_family_index(general).queue_priorities(&prio),
                vk::DeviceQueueCreateInfo::default().queue_family_index(compute).queue_priorities(&prio),
            ];
            if let Some(s) = sparse {
                qi.push(vk::DeviceQueueCreateInfo::default().queue_family_index(s).queue_priorities(&prio));
            }
            let f = vk::PhysicalDeviceFeatures::default().sparse_binding(true).shader_int64(true);
            let mut f12 = vk::PhysicalDeviceVulkan12Features::default()
                .buffer_device_address(true)
                .timeline_semaphore(true);
            let di = vk::DeviceCreateInfo::default()
                .queue_create_infos(&qi)
                .enabled_features(&f)
                .push_next(&mut f12);
            let dev = instance.create_device(physical, &di, None).map_err(|e| format!("device: {e}"))?;
            let mem = instance.get_physical_device_memory_properties(physical);
            let general = (general, dev.get_device_queue(general, 0));
            let compute = (compute, dev.get_device_queue(compute, 0));
            let sparse = sparse.map(|s| (s, dev.get_device_queue(s, 0)));
            Ok(Ctx { _entry: entry, _instance: instance, dev, mem, general, compute, sparse })
        }
    }

    fn mem_type(&self, bits: u32, want: vk::MemoryPropertyFlags) -> Option<u32> {
        (0..self.mem.memory_type_count)
            .find(|&i| bits & (1 << i) != 0 && self.mem.memory_types[i as usize].property_flags.contains(want))
    }

    unsafe fn alloc(&self, size: u64, ty: u32) -> vk::DeviceMemory {
        unsafe {
            let mut fl = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            self.dev
                .allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(size).memory_type_index(ty).push_next(&mut fl), None)
                .expect("allocate")
        }
    }

    /// A host-visible buffer with a device address: (buffer, its mapping, address).
    unsafe fn host_buffer(&self, size: u64) -> (vk::Buffer, *mut u32, u64) {
        unsafe {
            let b = self
                .dev
                .create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(size)
                        .usage(vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS),
                    None,
                )
                .expect("buffer");
            let r = self.dev.get_buffer_memory_requirements(b);
            let ty = self
                .mem_type(r.memory_type_bits, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)
                .expect("host memory type");
            let m = self.alloc(r.size, ty);
            self.dev.bind_buffer_memory(b, m, 0).expect("bind");
            let p = self.dev.map_memory(m, 0, r.size, vk::MemoryMapFlags::empty()).expect("map") as *mut u32;
            (b, p, self.address(b))
        }
    }

    unsafe fn address(&self, b: vk::Buffer) -> u64 {
        unsafe { self.dev.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(b)) }
    }

    unsafe fn pipeline(&self, spv: &[u8], push: u32) -> (vk::PipelineLayout, vk::Pipeline) {
        unsafe {
            let code = ash::util::read_spv(&mut std::io::Cursor::new(spv)).expect("spv");
            let module = self.dev.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None).unwrap();
            let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(push)];
            let layout = self
                .dev
                .create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None)
                .unwrap();
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(module)
                .name(c"main");
            let p = self
                .dev
                .create_compute_pipelines(
                    vk::PipelineCache::null(),
                    &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)],
                    None,
                )
                .unwrap()[0];
            (layout, p)
        }
    }

    unsafe fn commands(&self, family: u32, n: u32) -> Vec<vk::CommandBuffer> {
        unsafe {
            let pool = self
                .dev
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .queue_family_index(family)
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                    None,
                )
                .unwrap();
            self.dev
                .allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(n))
                .unwrap()
        }
    }

    unsafe fn timeline(&self) -> vk::Semaphore {
        unsafe {
            let mut t = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
            self.dev.create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut t), None).unwrap()
        }
    }

    unsafe fn fence(&self) -> vk::Fence {
        unsafe { self.dev.create_fence(&vk::FenceCreateInfo::default(), None).unwrap() }
    }
}

fn tag(memory: u32) -> u32 {
    0xA000_0000 | memory
}

fn bytes<T>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((v as *const T).cast(), size_of::<T>()) }
}

#[repr(C)]
struct ReaderPc {
    sparse: u64,
    idx: u64,
    outp: u64,
    n: u32,
    page_words: u32,
}

#[repr(C)]
struct SpinPc {
    buf: u64,
    iters: u32,
    pad: u32,
}

/// The sparse buffer, its pages' memories (two per page: the one bound and
/// the other), and what reads it.
struct Sparse {
    buffer: vk::Buffer,
    address: u64,
    memories: Vec<vk::DeviceMemory>,
    /// Which memory each page shows now.
    current: Vec<u32>,
    /// One block of PAGES pages for the contiguous variant.
    block: [vk::DeviceMemory; 2],
    block_now: usize,
    sem: vk::Semaphore,
    value: u64,
    reader: (vk::PipelineLayout, vk::Pipeline),
    rcmd: vk::CommandBuffer,
    rfence: vk::Fence,
    idx: (vk::Buffer, *mut u32, u64),
    out: (vk::Buffer, *mut u32, u64),
}

unsafe fn setup(c: &Ctx) -> Sparse {
    unsafe {
        let buffer = c
            .dev
            .create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(u64::from(PAGES) * PAGE)
                    .flags(vk::BufferCreateFlags::SPARSE_BINDING)
                    .usage(vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS),
                None,
            )
            .expect("sparse buffer");
        let req = c.dev.get_buffer_memory_requirements(buffer);
        println!("SPARSE buffer: {} MiB, alignment {} KiB, types {:#x}", req.size >> 20, req.alignment >> 10, req.memory_type_bits);
        assert!(PAGE.is_multiple_of(req.alignment), "page not a multiple of the sparse alignment");
        let ty = c.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).expect("device-local type");
        // One memory object per 64 KiB page, as the driver's unified-memory
        // pools have one buffer object per page.
        let memories: Vec<_> = (0..2 * PAGES).map(|_| c.alloc(PAGE, ty)).collect();
        let block = [c.alloc(u64::from(PAGES) * PAGE, ty), c.alloc(u64::from(PAGES) * PAGE, ty)];
        // Tags: a plain buffer over each memory, filled once.
        let cmd = c.commands(c.general.0, 1)[0];
        c.dev.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).unwrap();
        let mut aliases = Vec::new();
        let alias = |m: vk::DeviceMemory, size: u64| {
            let b = c
                .dev
                .create_buffer(&vk::BufferCreateInfo::default().size(size).usage(vk::BufferUsageFlags::TRANSFER_DST), None)
                .unwrap();
            let r = c.dev.get_buffer_memory_requirements(b);
            assert!(r.memory_type_bits & (1 << ty) != 0 && r.size <= size);
            c.dev.bind_buffer_memory(b, m, 0).unwrap();
            b
        };
        for (i, &m) in memories.iter().enumerate() {
            let b = alias(m, PAGE);
            c.dev.cmd_fill_buffer(cmd, b, 0, PAGE, tag(i as u32));
            aliases.push(b);
        }
        for (k, &m) in block.iter().enumerate() {
            let b = alias(m, u64::from(PAGES) * PAGE);
            c.dev.cmd_fill_buffer(cmd, b, 0, u64::from(PAGES) * PAGE, tag(0x0100_0000 * (k as u32 + 1)));
            aliases.push(b);
        }
        c.dev.end_command_buffer(cmd).unwrap();
        let f = c.fence();
        let cmds = [cmd];
        c.dev.queue_submit(c.general.1, &[vk::SubmitInfo::default().command_buffers(&cmds)], f).unwrap();
        c.dev.wait_for_fences(&[f], true, 10 * SECOND).expect("fill");
        for b in aliases {
            c.dev.destroy_buffer(b, None);
        }
        let sem = c.timeline();
        let (rl, rp) = c.pipeline(include_bytes!(concat!(env!("OUT_DIR"), "/reader.spv")), size_of::<ReaderPc>() as u32);
        let mut s = Sparse {
            buffer,
            address: 0,
            memories,
            current: (0..PAGES).collect(),
            block,
            block_now: 0,
            sem,
            value: 0,
            reader: (rl, rp),
            rcmd: c.commands(c.general.0, 1)[0],
            rfence: c.fence(),
            idx: c.host_buffer(u64::from(PAGES) * 4),
            out: c.host_buffer(u64::from(PAGES) * 4),
        };
        // Every page bound before anything reads the buffer.
        let all: Vec<_> = (0..PAGES)
            .map(|p| {
                vk::SparseMemoryBind::default()
                    .resource_offset(u64::from(p) * PAGE)
                    .size(PAGE)
                    .memory(s.memories[p as usize])
            })
            .collect();
        let q = c.sparse.map_or(c.general.1, |s| s.1);
        bind(c, &mut s, q, &all);
        c.dev
            .wait_semaphores(&vk::SemaphoreWaitInfo::default().semaphores(&[s.sem]).values(&[s.value]), 10 * SECOND)
            .expect("first bind");
        s.address = c.address(buffer);
        assert!(read_check(c, &mut s, &(0..PAGES).collect::<Vec<_>>(), true).0, "first read");
        println!("SPARSE setup OK: {PAGES} pages bound, every one read back with its tag");
        s
    }
}

/// Binds `binds` on `queue`, signalling the next value; the call's time.
unsafe fn bind(c: &Ctx, s: &mut Sparse, queue: vk::Queue, binds: &[vk::SparseMemoryBind]) -> Duration {
    unsafe {
        s.value += 1;
        let values = [s.value];
        let sems = [s.sem];
        let infos = [vk::SparseBufferMemoryBindInfo::default().buffer(s.buffer).binds(binds)];
        let mut tl = vk::TimelineSemaphoreSubmitInfo::default().signal_semaphore_values(&values);
        let info = vk::BindSparseInfo::default().buffer_binds(&infos).signal_semaphores(&sems).push_next(&mut tl);
        let t = Instant::now();
        c.dev.queue_bind_sparse(queue, &[info], vk::Fence::null()).expect("bind sparse");
        t.elapsed()
    }
}

/// Reads word 17 of `pages` on the general queue after the last bind's
/// value, and checks each against the tag of the memory bound there.
/// Waits (CPU) for the read to end. (ok, time from call to the read's end).
unsafe fn read_check(c: &Ctx, s: &mut Sparse, pages: &[u32], wait: bool) -> (bool, Duration) {
    unsafe {
        let t = Instant::now();
        for (i, &p) in pages.iter().enumerate() {
            *s.idx.1.add(i) = p;
            *s.out.1.add(i) = 0;
        }
        let cmd = s.rcmd;
        c.dev.reset_command_buffer(cmd, vk::CommandBufferResetFlags::empty()).unwrap();
        c.dev.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).unwrap();
        c.dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, s.reader.1);
        let pc = ReaderPc { sparse: s.address, idx: s.idx.2, outp: s.out.2, n: pages.len() as u32, page_words: PAGE_WORDS };
        c.dev.cmd_push_constants(cmd, s.reader.0, vk::ShaderStageFlags::COMPUTE, 0, bytes(&pc));
        c.dev.cmd_dispatch(cmd, (pages.len() as u32).div_ceil(64), 1, 1);
        c.dev.end_command_buffer(cmd).unwrap();
        let cmds = [cmd];
        let sems = [s.sem];
        let values = [s.value];
        let stages = [vk::PipelineStageFlags::COMPUTE_SHADER];
        let mut tl = vk::TimelineSemaphoreSubmitInfo::default().wait_semaphore_values(&values);
        let mut si = vk::SubmitInfo::default().command_buffers(&cmds);
        if wait {
            si = si.wait_semaphores(&sems).wait_dst_stage_mask(&stages).push_next(&mut tl);
        }
        c.dev.queue_submit(c.general.1, &[si], s.rfence).unwrap();
        c.dev.wait_for_fences(&[s.rfence], true, 10 * SECOND).expect("read");
        c.dev.reset_fences(&[s.rfence]).unwrap();
        let took = t.elapsed();
        let mut ok = true;
        let mut bad = 0;
        for (i, &p) in pages.iter().enumerate() {
            let want = if s.block_now == 0 || p >= PAGES { tag(s.current[p as usize]) } else { tag(0x0100_0000 * s.block_now as u32) };
            let got = *s.out.1.add(i);
            if got != want {
                ok = false;
                if bad < 4 {
                    println!("SPARSE MISMATCH page {p}: got {got:#x} want {want:#x}");
                }
                bad += 1;
            }
        }
        (ok, took)
    }
}

/// The `k` pages a frame rebinds: spread over the buffer, not consecutive.
fn frame_pages(f: u32, k: u32) -> Vec<u32> {
    let stride = (PAGES / k).max(2);
    (0..k).map(|t| (t * stride + f % stride) % PAGES).collect()
}

fn swap_binds(s: &mut Sparse, pages: &[u32]) -> Vec<vk::SparseMemoryBind> {
    pages
        .iter()
        .map(|&p| {
            let now = s.current[p as usize];
            let next = if now == p { p + PAGES } else { p };
            s.current[p as usize] = next;
            vk::SparseMemoryBind::default()
                .resource_offset(u64::from(p) * PAGE)
                .size(PAGE)
                .memory(s.memories[next as usize])
        })
        .collect()
}

#[derive(Default)]
struct Stats(Vec<f64>);

impl Stats {
    fn add(&mut self, d: Duration) {
        self.0.push(d.as_secs_f64() * 1e6);
    }
    fn line(&mut self) -> String {
        if self.0.is_empty() {
            return "n=0".into();
        }
        self.0.sort_by(f64::total_cmp);
        let n = self.0.len();
        let mean = self.0.iter().sum::<f64>() / n as f64;
        format!("n={n} mean={mean:.0}us p50={:.0} p95={:.0} max={:.0}", self.0[n / 2], self.0[(n * 95 / 100).min(n - 1)], self.0[n - 1])
    }
}

/// One configuration: `frames` frames of `k` pages on `queue`. Odd frames
/// measure the bind until its signal; even ones until a read that waited for
/// it on the general queue has ended.
unsafe fn run_binds(c: &Ctx, s: &mut Sparse, name: &str, queue: vk::Queue, k: u32, frames: u32, contiguous: bool, pace: bool) -> bool {
    unsafe {
        let (mut call, mut sig, mut vis) = (Stats::default(), Stats::default(), Stats::default());
        let mut ok = true;
        let started = Instant::now();
        for f in 0..frames {
            if pace {
                let due = Duration::from_micros(16_667 * u64::from(f));
                if let Some(d) = due.checked_sub(started.elapsed()) {
                    std::thread::sleep(d);
                }
            }
            let (pages, binds) = if contiguous {
                // k consecutive pages from one memory object: one range.
                s.block_now = if s.block_now == 1 { 2 } else { 1 };
                let pages: Vec<u32> = (0..k).collect();
                let b = vec![
                    vk::SparseMemoryBind::default()
                        .resource_offset(0)
                        .size(u64::from(k) * PAGE)
                        .memory(s.block[s.block_now - 1]),
                ];
                (pages, b)
            } else {
                let pages = frame_pages(f, k);
                let b = swap_binds(s, &pages);
                (pages, b)
            };
            let t = Instant::now();
            call.add(bind(c, s, queue, &binds));
            let good = if f % 2 == 1 {
                c.dev
                    .wait_semaphores(&vk::SemaphoreWaitInfo::default().semaphores(&[s.sem]).values(&[s.value]), 10 * SECOND)
                    .expect("signal");
                sig.add(t.elapsed());
                read_check(c, s, &pages, true).0
            } else {
                let (good, _) = read_check(c, s, &pages, true);
                vis.add(t.elapsed());
                good
            };
            ok &= good;
        }
        println!("SPARSE {name} k={k}{} call: {}", if contiguous { " contiguous" } else { "" }, call.line());
        let per = sig.0.iter().sum::<f64>() / sig.0.len().max(1) as f64 / f64::from(if contiguous { 1 } else { k });
        println!("SPARSE {name} k={k} bind->signal: {} (~{per:.1} us per range)", sig.line());
        println!("SPARSE {name} k={k} bind->read done: {}", vis.line());
        println!("SPARSE {name} k={k} reads: {}", if ok { "OK" } else { "FAIL" });
        ok
    }
}

/// Busy work on the compute queue in a thread of its own: dispatches of
/// about `ms` each, three in flight. Per phase: dispatches ended and
/// microseconds inside `vkQueueSubmit`.
struct Load {
    phase: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    done: Arc<[AtomicU64; 8]>,
    submit_us: Arc<[AtomicU64; 8]>,
    submit_max: Arc<[AtomicU64; 8]>,
    thread: Option<std::thread::JoinHandle<()>>,
}

unsafe fn spin_iters(c: &Ctx, ms: f64) -> u32 {
    unsafe {
        let (l, p) = c.pipeline(include_bytes!(concat!(env!("OUT_DIR"), "/spin.spv")), size_of::<SpinPc>() as u32);
        let buf = c.host_buffer(4096);
        let cmd = c.commands(c.compute.0, 1)[0];
        let f = c.fence();
        let mut iters = 2000u32;
        for _ in 0..6 {
            c.dev.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).unwrap();
            c.dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, p);
            c.dev.cmd_push_constants(cmd, l, vk::ShaderStageFlags::COMPUTE, 0, bytes(&SpinPc { buf: buf.2, iters, pad: 0 }));
            c.dev.cmd_dispatch(cmd, 2048, 1, 1);
            c.dev.end_command_buffer(cmd).unwrap();
            let t = Instant::now();
            c.dev.queue_submit(c.compute.1, &[vk::SubmitInfo::default().command_buffers(&[cmd])], f).unwrap();
            c.dev.wait_for_fences(&[f], true, 10 * SECOND).expect("spin calibration");
            c.dev.reset_fences(&[f]).unwrap();
            let took = t.elapsed().as_secs_f64() * 1e3;
            if (took - ms).abs() < ms * 0.15 {
                break;
            }
            iters = ((f64::from(iters) * ms / took.max(0.05)) as u32).clamp(100, 4_000_000);
        }
        println!("SPARSE load: dispatch of 2048x64 threads, {iters} iterations ~ {ms} ms");
        iters
    }
}

impl Load {
    unsafe fn start(c: &Ctx, ms: f64) -> Load {
        unsafe {
            let iters = spin_iters(c, ms);
            let (l, p) = c.pipeline(include_bytes!(concat!(env!("OUT_DIR"), "/spin.spv")), size_of::<SpinPc>() as u32);
            let buf = c.host_buffer(4096);
            let cmds = c.commands(c.compute.0, 3);
            for &cmd in &cmds {
                c.dev.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).unwrap();
                c.dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, p);
                c.dev.cmd_push_constants(cmd, l, vk::ShaderStageFlags::COMPUTE, 0, bytes(&SpinPc { buf: buf.2, iters, pad: 0 }));
                c.dev.cmd_dispatch(cmd, 2048, 1, 1);
                c.dev.end_command_buffer(cmd).unwrap();
            }
            let fences: Vec<_> = (0..3).map(|_| c.fence()).collect();
            let phase = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let done: Arc<[AtomicU64; 8]> = Arc::new(Default::default());
            let submit_us: Arc<[AtomicU64; 8]> = Arc::new(Default::default());
            let submit_max: Arc<[AtomicU64; 8]> = Arc::new(Default::default());
            let (dev, queue) = (c.dev.clone(), c.compute.1);
            let (ph, st, dn, su, sm) = (phase.clone(), stop.clone(), done.clone(), submit_us.clone(), submit_max.clone());
            let thread = std::thread::spawn(move || {
                let mut used = [false; 3];
                let mut slot = 0;
                while !st.load(Acquire) {
                    if used[slot] {
                        dev.wait_for_fences(&[fences[slot]], true, 10 * SECOND).expect("load fence");
                        dev.reset_fences(&[fences[slot]]).unwrap();
                        dn[ph.load(Relaxed)].fetch_add(1, Relaxed);
                    }
                    let t = Instant::now();
                    dev.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&[cmds[slot]])], fences[slot])
                        .unwrap();
                    let us = t.elapsed().as_micros() as u64;
                    let p = ph.load(Relaxed);
                    su[p].fetch_add(us, Relaxed);
                    sm[p].fetch_max(us, Relaxed);
                    used[slot] = true;
                    slot = (slot + 1) % 3;
                }
                for (i, f) in fences.iter().enumerate() {
                    if used[i] {
                        dev.wait_for_fences(&[*f], true, 10 * SECOND).expect("load drain");
                    }
                }
            });
            Load { phase, stop, done, submit_us, submit_max, thread: Some(thread) }
        }
    }

    fn phase(&self, p: usize) {
        self.phase.store(p, Relaxed);
    }

    fn report(&self, p: usize, name: &str, secs: f64) {
        let n = self.done[p].load(Relaxed);
        println!(
            "SPARSE load phase {name}: {:.1} dispatches/s, vkQueueSubmit mean {:.0} us max {} us",
            n as f64 / secs,
            self.submit_us[p].load(Relaxed) as f64 / n.max(1) as f64,
            self.submit_max[p].load(Relaxed)
        );
    }

    fn stop(mut self) {
        self.stop.store(true, Release);
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
    }
}

fn env_u32(name: &str, default: u32) -> u32 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "bind".into());
    unsafe {
        let c = match Ctx::new() {
            Ok(c) => c,
            Err(e) => {
                println!("ERROR {e}");
                std::process::exit(2);
            }
        };
        match guard() {
            Ok(g) => println!("GUARD OK {g}"),
            Err(e) => {
                println!("GUARD FAIL {e}");
                std::process::exit(4);
            }
        }
        if mode == "selftest" {
            // A buffer of size 0 is invalid: the messenger must abort here.
            let _ = c.dev.create_buffer(&vk::BufferCreateInfo::default().size(0).usage(vk::BufferUsageFlags::STORAGE_BUFFER), None);
            println!("SELFTEST VVL FAIL: no abort");
            std::process::exit(3);
        }
        let mut s = setup(&c);
        let frames = env_u32("SPARSE_FRAMES", 40);
        let mut ok = true;
        let queues: Vec<(&str, vk::Queue)> = {
            let mut q = vec![("general", c.general.1)];
            if let Some(sp) = c.sparse {
                q.push(("sparse", sp.1));
            }
            q.push(("compute", c.compute.1));
            q
        };
        if mode == "bind" {
            for &(name, q) in &queues {
                for k in [1u32, 64, 256, 512] {
                    ok &= run_binds(&c, &mut s, name, q, k, frames, false, false);
                }
                ok &= run_binds(&c, &mut s, name, q, 512, frames, true, false);
                s.block_now = 0;
                // The pages the contiguous binds showed go back to their own memories.
                let back: Vec<_> = (0..PAGES)
                    .map(|p| vk::SparseMemoryBind::default().resource_offset(u64::from(p) * PAGE).size(PAGE).memory(s.memories[s.current[p as usize] as usize]))
                    .collect();
                bind(&c, &mut s, q, &back);
                ok &= read_check(&c, &mut s, &(0..PAGES).collect::<Vec<_>>(), true).0;
            }
        } else if mode == "load" {
            // Run 2026-12-05 01:24: with 4 ms dispatches over the whole card,
            // three in flight, another process's graphics job (firefox) hit
            // the ring timeout twice (ring reset, recovered). Not again
            // without asking for it.
            if std::env::var_os("SPARSE_ALLOW_LOAD").is_none() {
                println!("load mode starved other processes' graphics work once (ring timeouts): set SPARSE_ALLOW_LOAD=1 to run it anyway");
                std::process::exit(5);
            }
            let ms = f64::from(env_u32("SPARSE_LOAD_MS", 4));
            let k = env_u32("SPARSE_K", 512);
            let load = Load::start(&c, ms);
            let secs = 3.0;
            let names = ["idle (no binds)", "binds on the sparse queue", "binds on the general queue", "idle again"];
            for (p, name) in names.iter().enumerate() {
                load.phase(p);
                let t = Instant::now();
                match p {
                    1 if c.sparse.is_some() => {
                        ok &= run_binds(&c, &mut s, "sparse+load", c.sparse.unwrap().1, k, (secs * 60.0) as u32, false, true)
                    }
                    2 => ok &= run_binds(&c, &mut s, "general+load", c.general.1, k, (secs * 60.0) as u32, false, true),
                    _ => std::thread::sleep(Duration::from_secs_f64(secs)),
                }
                let took = t.elapsed().as_secs_f64();
                load.report(p, name, took);
            }
            load.stop();
        } else {
            println!("unknown mode {mode}");
            std::process::exit(2);
        }
        c.dev.device_wait_idle().unwrap();
        println!("SUMMARY {}", if ok { "OK" } else { "FAIL" });
        std::process::exit(if ok { 0 } else { 1 });
    }
}
