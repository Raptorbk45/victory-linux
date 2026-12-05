//! Title textures the console keeps in `SW_4KB_S` (mode 5, and the
//! library's pick of a 2D texture), served by a `SW_4KB_D` image of ours in
//! card memory that a compute pass fills from title memory, permuting each
//! 256-byte micro-block (`victory_formats::in_place::s_to_d_slot`; the two
//! modes differ only inside it). The image and a buffer share one heap; the
//! pass writes the buffer and the slots show the image (`VICTORY_TEX_PERMUTE=1`).
//! Only the 4 KiB blocks told written or remapped are permuted again
//! (`texture_writes`, `remapped_by`), on the prelude of the next list sent;
//! every texture is permuted whole every `VICTORY_TEX_PERMUTE_FULL_EVERY`
//! frames for writes nothing tells. Title memory is read through the
//! unified-memory mirror (`um::gpu_at`), which is never unmapped: with
//! `RADV_VUM_AUDIT=1` or `VICTORY_LAZY_HIDDEN` this stays off.
//! A slot shows an image only once it is ready ([`Image::ready`]): a list
//! sent before its heap was mapped reads slots by index, and read the heap
//! through page table entries not written yet (a page fault, device lost).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, OnceLock};

use victory_formats::in_place::{self, Permuted};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::tex_borrowed::{self as b};
use crate::tex_in_place::Gone;

/// The image, the buffer over the same bytes, and their heap.
pub(crate) struct Image {
    image: Option<ID3D12Resource>,
    pub(crate) buffer: ID3D12Resource,
    _heap: ID3D12Heap,
    vk_image: u64,
    va: u64,
    pub(crate) start: u64,
    pub(crate) len: u64,
    pub(crate) element_log2: u32,
    serial: u64,
    dead: AtomicBool,
    /// Submissions begun when the heap was made: one begun before may have
    /// been sent before the heap was mapped.
    made_after: u64,
    /// Submissions begun when its first whole permutation was recorded (0: not yet).
    permuted_in: AtomicU64,
}

impl Image {
    fn image(&self) -> &ID3D12Resource {
        self.image.as_ref().expect("permuted image")
    }

    /// Whether a slot may show it: every submission begun before its heap
    /// was made has run (no list sent before it was mapped reads it), and so
    /// has its first whole permutation.
    fn ready(&self) -> bool {
        ready_at(self.made_after, self.permuted_in.load(Acquire), crate::host::submissions().1)
    }
}

fn ready_at(made_after: u64, permuted_in: u64, finished: u64) -> bool {
    permuted_in != 0 && finished >= permuted_in.max(made_after)
}

impl Drop for Image {
    fn drop(&mut self) {
        if trace() {
            tracing::info!(target: "victory_gpu::tex_permute", address = self.start, va = format_args!("{:#x}", self.va), bytes = self.len, "permuted heap freed");
        }
        drop(self.image.take());
        if let Some(vk) = b::vk() {
            // SAFETY: ours; no slot, list or job names it (see `sweep`).
            unsafe { (vk.destroy_image)(vk.device, self.vk_image, std::ptr::null()) };
        }
        // `buffer` and `_heap` drop after this: the memory goes last.
    }
}

struct Entry {
    shared: Arc<Image>,
    used: AtomicU64,
    /// When the last whole permutation was asked for.
    whole: Arc<Mutex<crate::clock::Instant>>,
}

enum Made {
    Texture(Box<Entry>),
    Refused,
    Capped(u64),
    Later(u64),
}

static MADE: Mutex<Option<HashMap<(u64, [u32; 14]), Made>>> = Mutex::new(None);
/// When a Refused or Capped entry was made (for the idle sweep).
static MADE_AT: Mutex<BTreeMap<(u64, [u32; 14]), u64>> = Mutex::new(BTreeMap::new());
static CAPPED_AT: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
static REFUSED_AT: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
/// Bumped whenever an image is let go of: a capped key retries then.
static ROOM: AtomicU64 = AtomicU64::new(0);
/// Live images by (start, serial): two keys may share an address.
static LIVE: Mutex<BTreeMap<(u64, u64), Arc<Image>>> = Mutex::new(BTreeMap::new());
static SERIAL: AtomicU64 = AtomicU64::new(0);
/// The longest live image: a range query starts this far below.
static LONGEST: AtomicU64 = AtomicU64::new(0);

fn overlapping<'a>(live: &'a BTreeMap<(u64, u64), Arc<Image>>, start: u64, end: u64)
    -> impl Iterator<Item = &'a Arc<Image>> + 'a {
    let from = start.saturating_sub(LONGEST.load(Relaxed));
    live.range((from, 0)..(end, 0)).map(|(_, i)| i).filter(move |i| i.start + i.len > start)
}
/// Images let go of whose slots, lists and jobs may still name them.
static GRAVE: Mutex<Vec<Arc<Image>>> = Mutex::new(Vec::new());
static GRAVE_BYTES: AtomicU64 = AtomicU64::new(0);
/// made, later, refused (size, type, view, writer, heap), over cap, live.
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
static GONE: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Host copies asked for permuted textures (must stay 0).
pub(crate) static HOST_COPIED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);
static REPERMUTED: AtomicU64 = AtomicU64::new(0);
/// Card memory held by live images.
static BYTES: AtomicU64 = AtomicU64::new(0);
static FULL_BYTES: AtomicU64 = AtomicU64::new(0);
static CAPPED: AtomicU64 = AtomicU64::new(0);
static CAPPED_BYTES: AtomicU64 = AtomicU64::new(0);
static EVICTED: AtomicU64 = AtomicU64::new(0);
static SUPERSEDED: AtomicU64 = AtomicU64::new(0);
/// Live images a slot (or a list) holds and that are ready to be shown.
static SHOWN: AtomicU64 = AtomicU64::new(0);
static SHOWN_BYTES: AtomicU64 = AtomicU64::new(0);
/// Live images not ready yet ([`Image::ready`]).
static WAITING: AtomicU64 = AtomicU64::new(0);
/// Slots given the neutral texture because their image was not ready.
static HELD_BACK: AtomicU64 = AtomicU64::new(0);
/// capped, refused, live, unseen (mode-5 bytes still detiled).
static MISSED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !crate::switch::on("VICTORY_TEX_PERMUTE") {
            return false;
        }
        if std::env::var("RADV_VUM_AUDIT").is_ok_and(|v| v == "1") {
            tracing::warn!(target: "victory_gpu::tex_permute", "permuted textures: off (RADV_VUM_AUDIT=1 unmaps title memory the pass would read)");
            return false;
        }
        if crate::um::lazy::hidden_until_wanted() {
            tracing::warn!(target: "victory_gpu::tex_permute", "permuted textures: off (VICTORY_LAZY_HIDDEN leaves texture pages as zeros to the card)");
            return false;
        }
        tracing::info!(target: "victory_gpu::tex_permute", "permuted textures: on");
        true
    })
}

fn families() -> u32 {
    static F: OnceLock<u32> = OnceLock::new();
    *F.get_or_init(|| in_place::families(std::env::var("VICTORY_TEX_PERMUTE_FORMATS").ok().as_deref()))
}

fn max_mb() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        std::env::var("VICTORY_TEX_PERMUTE_MAX_MB").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(512)
    })
}

fn over_cap(bytes: u64, grave: u64, len: u64, cap_mb: u64) -> bool {
    cap_mb != 0 && bytes.saturating_add(grave).saturating_add(len) > cap_mb.saturating_mul(1 << 20)
}

fn most() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        std::env::var("VICTORY_TEX_PERMUTE_MAX")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n != 0)
            .unwrap_or(u64::MAX)
    })
}

/// `VICTORY_TEX_PERMUTE_TRACE=1`: log each permuted heap's address range.
fn trace() -> bool {
    static T: OnceLock<bool> = OnceLock::new();
    *T.get_or_init(|| std::env::var("VICTORY_TEX_PERMUTE_TRACE").is_ok_and(|v| v == "1"))
}

/// Seconds between whole permutations of a live texture (0: never).
pub(crate) fn full_every() -> u64 {
    static F: OnceLock<u64> = OnceLock::new();
    *F.get_or_init(|| {
        if std::env::var("VICTORY_TEX_PERMUTE_FULL_EVERY").ok().and_then(|v| v.trim().parse::<u64>().ok()) == Some(0) {
            return 0;
        }
        std::env::var("VICTORY_TEX_PERMUTE_FULL_SECONDS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(8)
    })
}

fn full_due(elapsed: std::time::Duration, seconds: u64) -> bool {
    seconds != 0 && elapsed >= std::time::Duration::from_secs(seconds)
}

/// The pass's root constants, in the order the shader's `cbuffer Run` declares them.
#[repr(C)]
#[derive(Clone, Copy)]
struct Run {
    /// Byte offset in the texture (a multiple of 4096).
    from: u32,
    /// Bytes to permute (a multiple of 256).
    bytes: u32,
    /// 3 or 4.
    element_log2: u32,
    /// The texture's bytes: nothing at or past it is read or written.
    limit: u32,
}

const RUN_WORDS: u32 = (size_of::<Run>() / 4) as u32;
const _: () = assert!(size_of::<Run>() == 16);

const PERMUTE: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), UAV(u0)"
cbuffer Run : register(b0) { uint from; uint bytes; uint element_log2; uint limit; };
ByteAddressBuffer title : register(t0);
RWByteAddressBuffer card : register(u0);
uint slot_to_d(uint s, uint l) {
    if (l == 3u) return (s & 3u) | (((s >> 3) & 1u) << 2) | (((s >> 4) & 1u) << 3) | (((s >> 2) & 1u) << 4);
    return ((s >> 2) & 1u) | ((s & 1u) << 1) | (((s >> 3) & 1u) << 2) | (((s >> 1) & 1u) << 3);
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint so = from + (id.x << element_log2);
    if (so >= from + bytes || so >= limit) return;
    uint d = (so & ~255u) | (slot_to_d((so & 255u) >> element_log2, element_log2) << element_log2);
    if (d >= limit) return;
    if (element_log2 == 3u) card.Store2(d, title.Load2(so));
    else card.Store4(d, title.Load4(so));
}
"#;

struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

fn pass() -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let host = crate::host::host()?;
        let code = crate::host::compile(PERMUTE, windows::core::s!("main"), windows::core::s!("cs_5_1")).ok()?;
        // SAFETY: the code lives through the calls; the root signature is inside it.
        unsafe {
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).ok()?;
            let pso: ID3D12PipelineState = host
                .device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
                .ok()?;
            crate::host::name(&pso, || "victory: mode-5 textures permuted into 4KB_D".into());
            Some(Pass { root, pso })
        }
    })
    .as_ref()
}

pub(crate) struct Job {
    image: Arc<Image>,
    run: Run,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static PENDING: AtomicU64 = AtomicU64::new(0);
/// Ranges told changed, resolved against `LIVE` when the prelude takes jobs.
static DIRTY: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

fn add_dirty(d: &mut Vec<(u64, u64)>, start: u64, end: u64) {
    match d.last_mut() {
        Some(last) if last.1 >= start && start >= last.0 => last.1 = last.1.max(end),
        _ => d.push((start, end)),
    }
}

fn coalesce(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    ranges.dedup_by(|n, l| if n.0 <= l.1 { l.1 = l.1.max(n.1); true } else { false });
    ranges
}
/// Pages (4 KiB) and bytes permuted, whole permutations asked, jobs dropped
/// for memory not shown to the card.
static DONE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// `[from, from + bytes)` of `image` (offsets in the texture) to be permuted
/// on the next prelude: widened to whole 4 KiB blocks, clipped to the texture.
fn enqueue(image: &Arc<Image>, from: u64, bytes: u64) {
    let start = from & !4095;
    let end = from.saturating_add(bytes).next_multiple_of(4096).min(image.len);
    if start >= end {
        return;
    }
    let run = Run {
        from: start as u32,
        bytes: (end - start) as u32,
        element_log2: image.element_log2,
        limit: image.len as u32,
    };
    assert!(u64::from(run.from) + u64::from(run.bytes) <= image.len && image.len <= u64::from(u32::MAX));
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(last) = jobs.last_mut()
        && Arc::ptr_eq(&last.image, image)
        && last.run.from + last.run.bytes >= run.from
        && run.from >= last.run.from
    {
        last.run.bytes = last.run.bytes.max(run.from + run.bytes - last.run.from);
        return;
    }
    jobs.push(Job { image: image.clone(), run });
}

/// Told writes or remaps of `[start, end)`: their 4 KiB blocks in live images.
pub(crate) fn dirty(start: u64, end: u64) {
    if !any() || start >= end {
        return;
    }
    {
        let mut d = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
        add_dirty(&mut d, start, end);
    }
    PENDING.store(1, Relaxed);
}

pub(crate) fn take() -> Vec<Job> {
    if PENDING.swap(0, Relaxed) == 0 {
        return Vec::new();
    }
    let mut ranges = std::mem::take(&mut *DIRTY.lock().unwrap_or_else(|e| e.into_inner()));
    if !ranges.is_empty() {
        ranges = coalesce(ranges);
        let hits: Vec<(Arc<Image>, u64, u64)> = {
            let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            ranges
                .iter()
                .flat_map(|&(s, e)| overlapping(&live, s, e).map(move |i| (i.clone(), s, e)).collect::<Vec<_>>())
                .collect()
        };
        REPERMUTED.fetch_add(hits.len() as u64, Relaxed);
        for (i, s, e) in hits {
            let from = s.max(i.start) - i.start;
            enqueue(&i, from, e.min(i.start + i.len) - i.start - from);
        }
    }
    std::mem::take(&mut *JOBS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Records `jobs` on a list's prelude: each image's bytes leave the image for
/// the buffer (an aliasing barrier), the runs are permuted, and the bytes go
/// back to the image. Title memory is read where the mirror shows it; a run
/// whose memory is not shown is left out (never read unmapped).
pub(crate) fn record(host: &crate::host::HostList, list: &ID3D12GraphicsCommandList, jobs: &[Job]) {
    if jobs.is_empty() {
        return;
    }
    let Some(p) = pass() else {
        DONE[3].fetch_add(jobs.len() as u64, Relaxed);
        return;
    };
    let ready: Vec<(&Job, u64)> = jobs
        .iter()
        .filter(|j| !j.image.dead.load(Relaxed))
        .filter_map(|j| match crate::um::gpu_at(j.image.start, j.image.len) {
            Some(va) => Some((j, va)),
            None => {
                DONE[3].fetch_add(1, Relaxed);
                // Not shown before its first whole permutation: asked again.
                if j.image.permuted_in.load(Acquire) == 0 {
                    enqueue(&j.image, u64::from(j.run.from), u64::from(j.run.bytes));
                    PENDING.store(1, Relaxed);
                }
                None
            }
        })
        .collect();
    if ready.is_empty() {
        return;
    }
    // This list's submission has begun: shown once that many have run.
    let begun = crate::host::submissions().0;
    for (j, _) in &ready {
        if whole(&j.run, j.image.len) {
            let _ = j.image.permuted_in.compare_exchange(0, begun.max(1), Release, Relaxed);
        }
    }
    let alias = |before: &ID3D12Resource, after: &ID3D12Resource| D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                // SAFETY: borrowed pointers the barrier never releases.
                pResourceBefore: unsafe { std::mem::transmute_copy(before) },
                pResourceAfter: unsafe { std::mem::transmute_copy(after) },
            }),
        },
    };
    let mut seen = Vec::new();
    for (j, _) in &ready {
        if !seen.iter().any(|i: &&Arc<Image>| Arc::ptr_eq(i, &j.image)) {
            seen.push(&j.image);
        }
    }
    let to_buffer: Vec<_> = seen.iter().map(|i| alias(i.image(), &i.buffer)).collect();
    let to_image: Vec<_> = seen.iter().map(|i| alias(&i.buffer, i.image())).collect();
    // SAFETY: an open list; the resources are kept by the list until it ran.
    unsafe {
        list.ResourceBarrier(&to_buffer);
        list.SetComputeRootSignature(&p.root);
        list.SetPipelineState(&p.pso);
        for (j, va) in &ready {
            list.SetComputeRootShaderResourceView(1, *va);
            list.SetComputeRootUnorderedAccessView(2, j.image.buffer.GetGPUVirtualAddress());
            list.SetComputeRoot32BitConstants(0, RUN_WORDS, std::ptr::from_ref(&j.run).cast(), 0);
            let elements = j.run.bytes >> j.run.element_log2;
            list.Dispatch(elements.div_ceil(64), 1, 1);
            host.keep(j.image.image());
            host.keep(&j.image.buffer);
            DONE[0].fetch_add(u64::from(j.run.bytes / 4096), Relaxed);
            DONE[1].fetch_add(u64::from(j.run.bytes), Relaxed);
        }
        list.ResourceBarrier(&[crate::indirect::uav_barrier()]);
        list.ResourceBarrier(&to_image);
    }
}

fn whole(run: &Run, len: u64) -> bool {
    run.from == 0 && u64::from(run.bytes) >= len
}

fn key(address: u64, desc: &[u32; 14]) -> (u64, [u32; 14]) {
    in_place::key(address, desc)
}

/// Whether a permuted texture exists for this placed texture already.
pub(crate) fn known(address: u64, desc: &[u32; 14]) -> bool {
    on() && in_place::permute_candidate(desc)
        && MADE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|m| m.get(&key(address, desc)))
            .is_some_and(|made| matches!(made, Made::Texture(_)))
}

/// The permuted texture cannot serve a view (another format family, or its
/// typeless format): from now on its host copy does.
pub(crate) fn give_up(address: u64, desc: &[u32; 14]) {
    let frame = crate::frame::current();
    let k = key(address, desc);
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = made.as_mut() {
        let old = map.insert(k, Made::Refused);
        MADE_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(k, frame);
        REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(address);
        if let Some(Made::Texture(e)) = old {
            unlive(&e.shared);
            retire(*e);
        }
    }
}

/// The permuted texture for a placed texture, made on first ask.
pub(crate) fn resource(address: u64, desc: &[u32; 14]) -> Option<ID3D12Resource> {
    image_for(address, desc).map(|i| i.image().clone())
}

/// [`resource`], and whether a slot may show it now ([`Image::ready`]).
pub(crate) fn shown(address: u64, desc: &[u32; 14]) -> Option<(ID3D12Resource, bool)> {
    image_for(address, desc).map(|i| (i.image().clone(), i.ready()))
}

/// A slot was given the neutral texture in place of a permuted one not ready.
pub(crate) fn held_back() {
    HELD_BACK.fetch_add(1, Relaxed);
}

/// Whether the permuted texture of this placed texture exists and is not
/// ready yet (made by nothing here).
pub(crate) fn waits(address: u64, desc: &[u32; 14]) -> bool {
    MADE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&key(address, desc)))
        .is_some_and(|made| matches!(made, Made::Texture(e) if !e.shared.ready()))
}

fn image_for(address: u64, desc: &[u32; 14]) -> Option<Arc<Image>> {
    if !on() || address == 0 || !in_place::permute_candidate(desc) {
        return None;
    }
    if in_place::family(desc[8]).is_none_or(|f| f & families() == 0) {
        return None;
    }
    if crate::texture::has_copy_origin(address, desc) {
        return None;
    }
    let k = key(address, desc);
    let frame = crate::frame::current();
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let map = made.get_or_insert_with(HashMap::new);
    match map.get(&k) {
        Some(Made::Texture(e)) => {
            e.used.store(frame, Relaxed);
            return Some(e.shared.clone());
        }
        Some(Made::Refused) => return None,
        Some(Made::Capped(at)) if capped_waits(*at, ROOM.load(Relaxed)) => return None,
        Some(Made::Later(at)) if *at == frame => return None,
        _ => {}
    }
    let len = crate::resource::placed_bytes(desc).unwrap_or(0);
    if crate::texture::host_written_over(address, len) || crate::resource::target_over(address, len) {
        map.insert(k, Made::Refused);
        MADE_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(k, frame);
        REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(k.0);
        COUNTS[5].fetch_add(1, Relaxed);
        return None;
    }
    supersede(map, address);
    if COUNTS[8].load(Relaxed) >= most()
        || over_cap(BYTES.load(Relaxed), GRAVE_BYTES.load(Relaxed), len, max_mb())
    {
        if !make_room(map, len) {
            map.insert(k, Made::Capped(ROOM.load(Relaxed)));
            MADE_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(k, frame);
            CAPPED_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(k.0);
            COUNTS[7].fetch_add(1, Relaxed);
            CAPPED.fetch_add(1, Relaxed);
            CAPPED_BYTES.fetch_add(len, Relaxed);
            return None;
        }
    }
    match make(address, &k.1) {
        Ok(shared) => {
            let r = shared.clone();
            LIVE.lock().unwrap_or_else(|e| e.into_inner()).insert((shared.start, shared.serial), shared.clone());
            LONGEST.fetch_max(shared.len, Relaxed);
            BYTES.fetch_add(shared.len, Relaxed);
            MADE_AT.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
            map.insert(
                k,
                Made::Texture(Box::new(Entry {
                    shared: shared.clone(),
                    used: AtomicU64::new(frame),
                    whole: Arc::new(Mutex::new(crate::clock::Instant::now())),
                })),
            );
            enqueue(&shared, 0, shared.len);
            PENDING.store(1, Relaxed);
            COUNTS[0].fetch_add(1, Relaxed);
            COUNTS[8].fetch_add(1, Relaxed);
            Some(r)
        }
        Err(No::Later) => {
            map.insert(k, Made::Later(frame));
            COUNTS[1].fetch_add(1, Relaxed);
            None
        }
        Err(No::Never(why)) => {
            map.insert(k, Made::Refused);
            MADE_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(k, frame);
            REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(k.0);
            COUNTS[2 + why as usize].fetch_add(1, Relaxed);
            None
        }
    }
}

fn capped_waits(at: u64, room: u64) -> bool {
    at == room
}

/// No slot, list or job holds it, and it is not waiting to be shown
/// (let go then, the slot waiting for it would make another).
fn evictable(refs: u32, strong: usize, ready: bool) -> bool {
    refs == 1 && strong == 2 && ready
}

type Candidate = ((u64, [u32; 14]), u64, u32, usize, bool);

fn evict_order(mut items: Vec<Candidate>) -> Vec<(u64, [u32; 14])> {
    items.retain(|&(_, _, refs, strong, ready)| evictable(refs, strong, ready));
    items.sort_unstable_by_key(|&(_, used, _, _, _)| used);
    items.into_iter().map(|(k, _, _, _, _)| k).collect()
}

/// Lets go of the least recently used images no slot, list or job holds
/// until `len` more fits under the caps; superseded ones went already.
fn make_room(map: &mut HashMap<(u64, [u32; 14]), Made>, len: u64) -> bool {
    let fits = || {
        !over_cap(BYTES.load(Relaxed), GRAVE_BYTES.load(Relaxed), len, max_mb())
            && COUNTS[8].load(Relaxed) < most()
    };
    if fits() {
        return true;
    }
    let items: Vec<_> = map
        .iter()
        .filter_map(|(k, m)| match m {
            Made::Texture(e) => Some((
                *k,
                e.used.load(Relaxed),
                b::refs(e.shared.image()),
                Arc::strong_count(&e.shared),
                e.shared.ready(),
            )),
            _ => None,
        })
        .collect();
    for k in evict_order(items) {
        if fits() {
            break;
        }
        if let Some(Made::Texture(e)) = map.remove(&k) {
            unlive(&e.shared);
            EVICTED.fetch_add(1, Relaxed);
            retire(*e);
        }
    }
    sweep();
    fits()
}

/// A live image in the same address a new key is taking: when nothing shows
/// it (and no job holds it), let it go so the new one takes its place.
fn supersede(map: &mut HashMap<(u64, [u32; 14]), Made>, address: u64) {
    let serials: Vec<u64> = {
        let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        live.range((address, 0)..(address.saturating_add(1), 0))
            .filter(|(_, i)| b::refs(i.image()) == 1 && Arc::strong_count(i) == 2)
            .map(|(&(_, serial), _)| serial)
            .collect()
    };
    for serial in serials {
        let k = map.iter().find_map(|(k, m)| match m {
            Made::Texture(e) if e.shared.serial == serial => Some(*k),
            _ => None,
        });
        if let Some(k) = k
            && let Some(Made::Texture(e)) = map.remove(&k)
        {
            unlive(&e.shared);
            SUPERSEDED.fetch_add(1, Relaxed);
            retire(*e);
        }
    }
}

#[derive(Clone, Copy)]
enum Why {
    Size = 0,
    Type = 1,
    View = 2,
    #[allow(dead_code)]
    Writer = 3,
    Heap = 4,
}

enum No {
    Never(Why),
    Later,
}

fn refuse(address: u64, why: &str, kind: Why) -> Result<Arc<Image>, No> {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 32 {
        tracing::warn!(target: "victory_gpu::tex_permute", address = format_args!("{address:#x}"), why, "texture not permuted");
    }
    Err(No::Never(kind))
}

fn make(address: u64, desc: &[u32; 14]) -> Result<Arc<Image>, No> {
    let s = b::shape(desc);
    let p = in_place::pick_permuted(&s).ok_or(No::Never(Why::Size))?;
    let Permuted { vk_format, typeless, mips, size, alignment, element_log2 } = p;
    let vk = b::vk().ok_or(No::Never(Why::View))?;
    if !address.is_multiple_of(alignment) {
        return refuse(address, "address not aligned to the layout", Why::Size);
    }
    if crate::um::gpu_at(address, size).is_none() {
        return Err(No::Later);
    }
    let host = crate::host::host().ok_or(No::Never(Why::Heap))?;
    pass().ok_or(No::Never(Why::View))?;
    let bytes = size.next_multiple_of(65536);
    let desc_heap = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64,
        Flags: D3D12_HEAP_FLAG_NONE,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation of a device-local heap.
    if unsafe { host.device.CreateHeap(&desc_heap, &mut heap) }.is_err() {
        return refuse(address, "no card heap for a permuted texture", Why::Heap);
    }
    let heap = heap.ok_or(No::Never(Why::Heap))?;
    // (After the heap's memory is mapped.)
    let made_after = crate::host::submissions().0;
    let bdesc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: a buffer over the whole heap.
    if unsafe { host.device.CreatePlacedResource(&heap, 0, &bdesc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer) }.is_err() {
        return refuse(address, "no buffer over a permuted texture's heap", Why::Heap);
    }
    let buffer = buffer.ok_or(No::Never(Why::Heap))?;
    let va = unsafe { buffer.GetGPUVirtualAddress() };
    if trace() {
        tracing::info!(target: "victory_gpu::tex_permute", address, va = format_args!("{va:#x}"), bytes, "permuted heap made");
    }
    let (mut memory, mut heap_offset, mut memory_type) = (0u64, 0u64, 0u32);
    // SAFETY: slot 20 of ID3D12DXVKInteropDevice3 is GetVulkanHeapInfo; a live heap.
    let got = unsafe {
        let info: b::GetHeapInfo = b::method(vk.interop3 as *mut c_void, b::INTEROP3_GET_HEAP_INFO);
        info(vk.interop3 as *mut c_void, heap.as_raw(), &mut memory, &mut heap_offset, &mut memory_type)
    };
    if got.is_err() || memory == 0 {
        return refuse(address, "no Vulkan memory behind the permuted heap", Why::Type);
    }
    let info = b::ImageCreateInfo {
        s_type: b::STRUCTURE_IMAGE_CREATE_INFO,
        next: std::ptr::null(),
        flags: b::CREATE_MUTABLE_FORMAT | in_place::force_flag(in_place::Forced::Kb4),
        image_type: b::IMAGE_TYPE_2D,
        format: vk_format,
        extent: [s.width, s.height, 1],
        mip_levels: mips,
        array_layers: 1,
        samples: b::SAMPLE_COUNT_1,
        tiling: b::TILING_OPTIMAL,
        usage: b::USAGE_SAMPLED | b::USAGE_TRANSFER_SRC,
        sharing: 0,
        queue_family_count: 0,
        queue_families: std::ptr::null(),
        initial_layout: 0,
    };
    let mut image_vk = 0u64;
    // SAFETY: vkd3d's live device; a filled create info.
    if unsafe { (vk.create_image)(vk.device, &info, std::ptr::null(), &mut image_vk) } != 0 {
        return refuse(address, "vkCreateImage failed", Why::View);
    }
    let mut req = b::MemoryRequirements::default();
    // SAFETY: the image just made.
    unsafe { (vk.requirements)(vk.device, image_vk, &mut req) };
    let reason = if req.size != size {
        Some(("driver size differs from the console size (driver not patched?)", Why::Size))
    } else if req.alignment == 0 || !heap_offset.is_multiple_of(req.alignment) {
        Some(("heap offset not aligned for the driver", Why::Size))
    } else if req.type_bits & (1 << memory_type) == 0 {
        Some(("heap memory type not allowed for images", Why::Type))
    } else {
        None
    };
    // SAFETY: the image and memory are live; offset checked above.
    let bound = reason.is_none() && unsafe { (vk.bind)(vk.device, image_vk, memory, heap_offset) } == 0;
    if !bound {
        // SAFETY: the image is ours and unused.
        unsafe { (vk.destroy_image)(vk.device, image_vk, std::ptr::null()) };
        let (why, kind) = reason.unwrap_or(("vkBindImageMemory failed", Why::View));
        return refuse(address, why, kind);
    }
    let desc1 = D3D12_RESOURCE_DESC1 {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: u64::from(s.width),
        Height: s.height,
        DepthOrArraySize: 1,
        MipLevels: mips as u16,
        Format: DXGI_FORMAT(typeless as i32),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
        SamplerFeedbackMipRegion: Default::default(),
    };
    let mut out = std::ptr::null_mut();
    // SAFETY: slot 10 of ID3D12DeviceExt1 is CreateResourceFromBorrowedHandle.
    let hr = unsafe {
        let create: b::CreateBorrowed = b::method(vk.ext1 as *mut c_void, b::EXT1_CREATE_BORROWED);
        create(vk.ext1 as *mut c_void, &desc1, image_vk, &mut out)
    };
    if hr.is_err() || out.is_null() {
        // SAFETY: the image is ours and unused.
        unsafe { (vk.destroy_image)(vk.device, image_vk, std::ptr::null()) };
        return refuse(address, "CreateResourceFromBorrowedHandle failed", Why::View);
    }
    // SAFETY: an owned reference returned by vkd3d.
    let image = unsafe { ID3D12Resource::from_raw(out) };
    crate::host::name(&image, || format!("title texture permuted {address:#x}"));
    crate::host::name(&buffer, || format!("title texture permuted buffer {address:#x}"));
    Ok(Arc::new(Image {
        image: Some(image),
        buffer,
        _heap: heap,
        vk_image: image_vk,
        va,
        start: address,
        len: size,
        element_log2,
        serial: SERIAL.fetch_add(1, Relaxed),
        dead: AtomicBool::new(false),
        made_after,
        permuted_in: AtomicU64::new(0),
    }))
}

fn unlive(image: &Image) {
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&(image.start, image.serial));
    BYTES.fetch_sub(image.len, Relaxed);
    COUNTS[8].fetch_sub(1, Relaxed);
    ROOM.fetch_add(1, Relaxed);
}

fn grave_ready(strong: usize, refs: u32) -> bool {
    strong == 1 && refs == 1
}

fn sweep() {
    let ready: Vec<Arc<Image>> = {
        let mut grave = GRAVE.lock().unwrap_or_else(|e| e.into_inner());
        let (ready, keep) = std::mem::take(&mut *grave)
            .into_iter()
            .partition(|i| grave_ready(Arc::strong_count(i), b::refs(i.image())));
        *grave = keep;
        ready
    };
    for i in ready {
        GRAVE_BYTES.fetch_sub(i.len, Relaxed);
        RELEASED.fetch_add(1, Relaxed);
        crate::host::retire(i); // BURY_LAG after the newest submission
    }
}

fn retire(e: Entry) {
    e.shared.dead.store(true, Relaxed);
    GRAVE_BYTES.fetch_add(e.shared.len, Relaxed);
    GRAVE.lock().unwrap_or_else(|e| e.into_inner()).push(e.shared);
}

const IDLE_FRAMES: u64 = 600;

/// Lets go of permuted textures no slot shows and none used lately
/// (called with the idle sweep, `resource::let_go_idle`).
pub(crate) fn let_go_idle() {
    sweep();
    if !on() || !any() {
        return;
    }
    let now = crate::frame::current();
    let mut gone = Vec::new();
    {
        let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(map) = made.as_mut() else { return };
        map.retain(|_, v| match v {
            Made::Texture(e) if now.saturating_sub(e.used.load(Relaxed)) > IDLE_FRAMES && b::refs(e.shared.image()) == 1 => {
                if let Made::Texture(e) = std::mem::replace(v, Made::Refused) {
                    gone.push(*e);
                }
                false
            }
            _ => true,
        });
        let mut stale = Vec::new();
        {
            let mut ages = MADE_AT.lock().unwrap_or_else(|e| e.into_inner());
            let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            for (k, v) in map.iter() {
                if !matches!(v, Made::Refused | Made::Capped(_)) {
                    continue;
                }
                if live.range((k.0, 0)..(k.0.saturating_add(1), 0)).next().is_some() {
                    continue;
                }
                let age = *ages.entry(*k).or_insert(now);
                if now.saturating_sub(age) > IDLE_FRAMES {
                    stale.push(*k);
                }
            }
        }
        for k in stale {
            map.remove(&k);
            MADE_AT.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
        }
        let capped: BTreeSet<u64> = map
            .iter()
            .filter_map(|((a, _), m)| matches!(m, Made::Capped(_)).then_some(*a))
            .collect();
        let refused: BTreeSet<u64> = map
            .iter()
            .filter_map(|((a, _), m)| matches!(m, Made::Refused).then_some(*a))
            .collect();
        CAPPED_AT.lock().unwrap_or_else(|e| e.into_inner()).retain(|a| capped.contains(a));
        REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).retain(|a| refused.contains(a));
    }
    for e in gone {
        unlive(&e.shared);
        retire(e);
    }
}

/// Memory `[start, start + len)` is (or will be) written by the card or
/// freed by the title: permuted textures over it are let go of.
pub(crate) fn let_go(start: u64, len: u64, why: Gone) {
    if !on() || len == 0 {
        return;
    }
    if matches!(why, Gone::Freed | Gone::Landed) {
        // Title memory is read through the mirror, which follows the title's
        // mapping (an unmapped page shows zeros or the page it had): what
        // changed is permuted again, nothing is let go.
        dirty(start, start.saturating_add(len));
        return;
    }
    let end = start.saturating_add(len);
    let frame = crate::frame::current();
    let hit: Vec<u64> = {
        let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        overlapping(&live, start, end).map(|i| i.serial).collect()
    };
    if hit.is_empty() {
        return;
    }
    let mut gone = Vec::new();
    {
        let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = made.as_mut() {
            for (k, v) in map.iter_mut() {
                if matches!(v, Made::Texture(e) if hit.contains(&e.shared.serial))
                    && let Made::Texture(e) = std::mem::replace(v, Made::Refused)
                {
                    MADE_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(*k, frame);
                    REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(e.shared.start);
                    gone.push(*e);
                }
            }
        }
    }
    for e in gone {
        let (s, l) = (e.shared.start, e.shared.len);
        unlive(&e.shared);
        GONE[why as usize].fetch_add(1, Relaxed);
        retire(e);
        if !matches!(why, Gone::Landed) {
            crate::descriptor::host::remapped_by(s as usize, l as usize, crate::texture::work::Origin::Gpu);
        }
    }
}

/// Whether any texture is permuted (cheap test for hooks on hot paths).
pub(crate) fn any() -> bool {
    COUNTS[8].load(Relaxed) != 0
}

/// A slot was kept out of the texture queue because it shows one.
pub(crate) fn skipped() {
    SKIPPED.fetch_add(1, Relaxed);
}

fn missed_kind(live: bool, capped: bool, refused: bool) -> usize {
    if live { 2 } else if capped { 0 } else if refused { 1 } else { 3 }
}

/// A mode-5 BC texture still detiled: capped, refused, live or never asked?
pub(crate) fn missed(at: u64, len: u64) {
    if !on() || len == 0 {
        return;
    }
    let end = at.saturating_add(len);
    let live = {
        let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        overlapping(&live, at, end).next().is_some()
    };
    if live {
        MISSED[missed_kind(true, false, false)].fetch_add(len, Relaxed);
        return;
    }
    let capped = CAPPED_AT.lock().unwrap_or_else(|e| e.into_inner()).range(at..end).next().is_some();
    let refused = REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).range(at..end).next().is_some();
    MISSED[missed_kind(false, capped, refused)].fetch_add(len, Relaxed);
}

/// Asks whole permutations of live textures whose last one is
/// `full_every()` seconds old, at most `FULL_BYTES_A_CALL` and
/// `FULL_A_CALL` textures a call (the call comes once per frame-rate line).
const FULL_BYTES_A_CALL: u64 = 16 << 20;
const FULL_A_CALL: usize = 256;

pub(crate) fn tick() {
    sweep();
    {
        let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        let mut shown = 0u64;
        let mut bytes = 0u64;
        let mut waiting = 0u64;
        for i in live.values() {
            if !i.ready() {
                waiting += 1;
            } else if b::refs(i.image()) > 1 {
                shown += 1;
                bytes += i.len;
            }
        }
        SHOWN.store(shown, Relaxed);
        SHOWN_BYTES.store(bytes, Relaxed);
        WAITING.store(waiting, Relaxed);
    }
    let every = full_every();
    if every == 0 || !any() {
        return;
    }
    let now = crate::clock::Instant::now();
    let frame = crate::frame::current();
    let mut due: Vec<(crate::clock::Instant, Arc<Image>, Arc<Mutex<crate::clock::Instant>>)> = {
        let made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(map) = made.as_ref() else { return };
        map.values()
            .filter_map(|m| match m {
                Made::Texture(e) if frame.saturating_sub(e.used.load(Relaxed)) <= 2 * IDLE_FRAMES => {
                    let last = *e.whole.lock().unwrap_or_else(|e| e.into_inner());
                    full_due(now.saturating_duration_since(last), every)
                        .then(|| (last, e.shared.clone(), e.whole.clone()))
                }
                _ => None,
            })
            .collect()
    };
    due.sort_by_key(|(last, _, _)| *last);
    let mut budget = FULL_BYTES_A_CALL;
    let mut n = 0usize;
    for (_, image, whole) in due {
        if n >= FULL_A_CALL || budget < image.len {
            break;
        }
        budget -= image.len;
        n += 1;
        *whole.lock().unwrap_or_else(|e| e.into_inner()) = now;
        DONE[2].fetch_add(1, Relaxed);
        FULL_BYTES.fetch_add(image.len, Relaxed);
        enqueue(&image, 0, image.len);
        PENDING.store(1, Relaxed);
    }
}

pub(crate) fn line(frames: f64) {
    if !on() || crate::queuestats::level() == 0 {
        return;
    }
    let c: Vec<u64> = COUNTS[..8].iter().map(|a| a.swap(0, Relaxed)).collect();
    let g: Vec<u64> = GONE.iter().map(|a| a.swap(0, Relaxed)).collect();
    let d: Vec<u64> = DONE.iter().map(|a| a.swap(0, Relaxed)).collect();
    tracing::info!(
        target: "stats",
        made = c[0],
        later = c[1],
        refused_size = c[2],
        refused_type = c[3],
        refused_view = c[4],
        refused_writer = c[5],
        refused_heap = c[6],
        over_cap = c[7],
        live = COUNTS[8].load(Relaxed),
        card_mb = BYTES.load(Relaxed) >> 20,
        grave = GRAVE.lock().unwrap_or_else(|e| e.into_inner()).len(),
        grave_mb = GRAVE_BYTES.load(Relaxed) >> 20,
        capped = CAPPED.swap(0, Relaxed),
        capped_mb = crate::two(CAPPED_BYTES.swap(0, Relaxed) as f64 / 1e6 / frames),
        gone_copy = g[0],
        gone_target = g[1],
        gone_uav = g[2],
        gone_landed = g[3],
        gone_freed = g[4],
        pages = crate::two(d[0] as f64 / frames),
        mb = crate::two(d[1] as f64 / 1e6 / frames),
        full = d[2],
        full_mb = crate::two(FULL_BYTES.swap(0, Relaxed) as f64 / 1e6 / frames),
        repermuted = REPERMUTED.swap(0, Relaxed),
        evicted = EVICTED.swap(0, Relaxed),
        superseded = SUPERSEDED.swap(0, Relaxed),
        shown = SHOWN.load(Relaxed),
        shown_mb = SHOWN_BYTES.load(Relaxed) >> 20,
        waiting = WAITING.load(Relaxed),
        held_back = HELD_BACK.swap(0, Relaxed),
        missed_capped_mb = crate::two(MISSED[0].swap(0, Relaxed) as f64 / 1e6 / frames),
        missed_refused_mb = crate::two(MISSED[1].swap(0, Relaxed) as f64 / 1e6 / frames),
        missed_live_mb = crate::two(MISSED[2].swap(0, Relaxed) as f64 / 1e6 / frames),
        missed_unseen_mb = crate::two(MISSED[3].swap(0, Relaxed) as f64 / 1e6 / frames),
        hook_ms = crate::two(crate::tex_borrowed::HOOK_NS.swap(0, Relaxed) as f64 / 1e6 / frames),
        dropped_unmapped = d[3],
        host_copied = HOST_COPIED.load(Relaxed),
        skipped_slots = crate::two(SKIPPED.swap(0, Relaxed) as f64 / frames),
        released = RELEASED.swap(0, Relaxed),
        "tex_permute"
    );
}


#[cfg(test)]
mod tests {
    use super::{
        Run, add_dirty, capped_waits, coalesce, evict_order, full_due, grave_ready, missed_kind, over_cap, ready_at,
        whole,
    };

    #[test]
    fn capped_keys_retry_after_room_is_freed() {
        assert!(capped_waits(5, 5));
        assert!(!capped_waits(4, 5));
    }

    #[test]
    fn evict_order_never_takes_a_shown_texture() {
        let k = |n: u64| (n, [0u32; 14]);
        let order = evict_order(vec![
            (k(1), 30, 1, 2, true),
            (k(2), 10, 1, 2, true),
            (k(3), 20, 1, 3, true),
            (k(4), 0, 2, 2, true),
            (k(5), 5, 1, 2, false),
        ]);
        assert_eq!(order, vec![k(2), k(1)], "nor one waiting to be shown");
    }

    #[test]
    fn shown_only_after_its_heap_and_first_permutation_have_run() {
        assert!(!ready_at(10, 0, 100), "never permuted");
        assert!(!ready_at(10, 12, 11), "its permutation has not run");
        assert!(ready_at(10, 12, 12));
        assert!(!ready_at(20, 12, 15), "lists begun before the heap may still run");
        assert!(ready_at(20, 12, 20));
    }

    #[test]
    fn only_a_whole_run_counts_as_the_first_permutation() {
        let run = |from, bytes| Run { from, bytes, element_log2: 3, limit: 0 };
        assert!(whole(&run(0, 8192), 8192));
        assert!(!whole(&run(0, 4096), 8192));
        assert!(!whole(&run(4096, 8192), 8192));
    }

    #[test]
    fn missed_counts_are_classified_for_mode_5() {
        assert_eq!(missed_kind(true, false, false), 2);
        assert_eq!(missed_kind(false, true, false), 0);
        assert_eq!(missed_kind(false, false, true), 1);
        assert_eq!(missed_kind(false, false, false), 3);
    }

    #[test]
    fn dirty_ranges_merge_without_duplicates() {
        let mut v = Vec::new();
        add_dirty(&mut v, 10, 20);
        add_dirty(&mut v, 15, 30);
        add_dirty(&mut v, 40, 50);
        add_dirty(&mut v, 60, 70);
        add_dirty(&mut v, 45, 55);
        add_dirty(&mut v, 15, 30);
        assert_eq!(v, [(10, 30), (40, 50), (60, 70), (45, 55), (15, 30)]);
        assert_eq!(coalesce(v), [(10, 30), (40, 55), (60, 70)]);
    }

    #[test]
    fn grave_waits_for_external_image_references() {
        assert!(grave_ready(1, 1));
        assert!(!grave_ready(2, 1), "a queued job still holds it");
        assert!(!grave_ready(1, 2), "a slot still shows it");
    }

    #[test]
    fn grave_releases_through_the_bury_queue() {
        assert!(crate::host::BURY_LAG > 0, "the release waits for submissions");
    }

    #[test]
    fn permute_cap_counts_live_and_grave_bytes() {
        assert!(!over_cap(0, 0, 1, 0), "0 is no cap");
        assert!(!over_cap((512 << 20) - 1, 0, 1, 512));
        assert!(over_cap(512 << 20, 0, 1, 512));
        assert!(over_cap(0, 500 << 20, 13 << 20, 512));
    }

    #[test]
    fn full_due_is_measured_in_whole_seconds() {
        assert!(!full_due(std::time::Duration::from_millis(7_999), 8));
        assert!(full_due(std::time::Duration::from_secs(8), 8));
        assert!(full_due(std::time::Duration::from_secs(9), 8));
        assert!(!full_due(std::time::Duration::from_secs(9), 0));
    }
}
