//! Title textures the card samples where the title put them
//! (`VICTORY_TEX_IN_PLACE=1`): console `SW_4KB_D` / `SW_64KB_D` BC 2D
//! textures (`victory_formats::in_place`). A Vulkan image in the forced mode
//! (patched RADV, `radv_um.h`) is bound to the unified-memory mirror heap's
//! memory at the title's address and wrapped for D3D12 by vkd3d. No host
//! copy, no upload, no waiting: the slot is made when written. The mirror is
//! mapped whole while the process lives (zeros or the title's pages), so the
//! image never reads an unmapped address; `RADV_VUM_AUDIT=1` (which unmaps)
//! and `VICTORY_LAZY_HIDDEN` (which leaves texture pages as zeros) turn this
//! off. After LloydNicholson/VIctory-xmem `f0ed7233`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use victory_formats::in_place::{self, Pick};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::tex_borrowed::{
    method, refs, shape, vk, CreateBorrowed, GetHeapInfo, ImageCreateInfo, MemoryRequirements,
    Owned, CREATE_MUTABLE_FORMAT, EXT1_CREATE_BORROWED, IMAGE_TYPE_2D, INTEROP3_GET_HEAP_INFO,
    SAMPLE_COUNT_1, STRUCTURE_IMAGE_CREATE_INFO, TILING_OPTIMAL, USAGE_SAMPLED,
    USAGE_TRANSFER_SRC,
};

/// Why a texture was let go of after it was made (`stats: tex_in_place`).
#[derive(Clone, Copy)]
pub(crate) enum Gone {
    /// A copy or resolve of the title wrote its memory (`texture::host_written`).
    Copy = 0,
    /// A render target, depth or unordered-access texture was placed over it.
    Target = 1,
    /// An unordered-access view of a placed texture over it.
    Uav = 2,
    /// The card's writes there landed (`watch::card_wrote`, origin `Gpu`).
    Landed = 3,
    /// The title freed, decommitted or protected its memory.
    #[allow(dead_code)]
    Freed = 4,
}

struct Entry {
    resource: ID3D12Resource,
    image: u64,
    /// Keeps the mirror heap the image is bound to alive.
    _heap: ID3D12Heap,
    start: u64,
    len: u64,
    serial: u64,
    /// Frame its view was last made into a slot (I-1c).
    used: AtomicU64,
}

enum Made {
    Texture(Box<Entry>),
    /// Never in place: the host copy serves it.
    Refused,
    /// Not now (its memory not on the card yet): asked again from frame `.0` on.
    Later(u64),
}

static MADE: Mutex<Option<HashMap<(u64, [u32; 14]), Made>>> = Mutex::new(None);
/// Live in-place textures by (start, serial): two keys may share an address.
static LIVE: Mutex<BTreeMap<(u64, u64), u64>> = Mutex::new(BTreeMap::new());
static SERIAL: AtomicU64 = AtomicU64::new(0);
/// The longest live image: a range query starts this far below.
static LONGEST: AtomicU64 = AtomicU64::new(0);

fn overlapping_from<'a>(
    live: &'a BTreeMap<(u64, u64), u64>,
    start: u64,
    end: u64,
    longest: u64,
) -> impl Iterator<Item = (u64, u64, u64)> + 'a {
    let from = start.saturating_sub(longest);
    live.range((from, 0)..(end, 0))
        .map(|(&(s, serial), &e)| (s, serial, e))
        .filter(move |&(_, _, e)| e > start)
}

fn overlapping<'a>(live: &'a BTreeMap<(u64, u64), u64>, start: u64, end: u64)
    -> impl Iterator<Item = (u64, u64, u64)> + 'a {
    overlapping_from(live, start, end, LONGEST.load(Relaxed))
}
/// made, later, refused (size, align, type, view), given up (view), over cap,
/// refused (writer), live.
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
/// Let go, by [`Gone`].
static GONE: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Host copies asked for in-place textures (must stay 0), slots kept out of
/// the texture queue, bytes of told writes and remaps inside live textures,
/// released (I-1c).
pub(crate) static IN_PLACE_COPIED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static COVERED: AtomicU64 = AtomicU64::new(0);
static KEPT: AtomicU64 = AtomicU64::new(0);
static MISSED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static REFUSED_AT: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
static RELEASED: AtomicU64 = AtomicU64::new(0);

/// Whether `VICTORY_TEX_IN_PLACE=1` and nothing forbids it.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !crate::switch::on("VICTORY_TEX_IN_PLACE") {
            return false;
        }
        if std::env::var("RADV_VUM_AUDIT").is_ok_and(|v| v == "1") {
            tracing::warn!(target: "victory_gpu::tex_in_place", "textures in place: off (RADV_VUM_AUDIT=1 unmaps title memory the images would read)");
            return false;
        }
        if crate::um::lazy::hidden_until_wanted() {
            tracing::warn!(target: "victory_gpu::tex_in_place", "textures in place: off (VICTORY_LAZY_HIDDEN leaves texture pages as zeros to the card)");
            return false;
        }
        tracing::info!(target: "victory_gpu::tex_in_place", "textures in place: on");
        true
    })
}

fn families() -> u32 {
    static F: OnceLock<u32> = OnceLock::new();
    *F.get_or_init(|| in_place::families(std::env::var("VICTORY_TEX_IN_PLACE_FORMATS").ok().as_deref()))
}

fn most() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        std::env::var("VICTORY_TEX_IN_PLACE_MAX")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n != 0)
            .unwrap_or(u64::MAX)
    })
}

fn key(address: u64, desc: &[u32; 14]) -> (u64, [u32; 14]) {
    in_place::key(address, desc)
}

/// Whether an in-place texture exists for this placed texture already.
pub(crate) fn known(address: u64, desc: &[u32; 14]) -> bool {
    on() && in_place::candidate(desc)
        && MADE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|m| m.get(&key(address, desc)))
            .is_some_and(|made| matches!(made, Made::Texture(_)))
}

/// The in-place texture cannot serve a view (another format family, or its
/// typeless format): from now on its host copy does.
pub(crate) fn give_up(address: u64, desc: &[u32; 14]) {
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = made.as_mut() {
        REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(address);
        if let Some(Made::Texture(e)) = map.insert(key(address, desc), Made::Refused) {
            unlive(&e);
            retire(*e);
            COUNTS[6].fetch_add(1, Relaxed);
        }
    }
}

/// The in-place texture for a placed texture, made on first ask.
pub(crate) fn resource(address: u64, desc: &[u32; 14]) -> Option<ID3D12Resource> {
    if !on() || address == 0 || !in_place::candidate(desc) {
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
            return Some(e.resource.clone());
        }
        Some(Made::Refused) => return None,
        Some(Made::Later(at)) if *at == frame => return None,
        _ => {}
    }
    if COUNTS[9].load(Relaxed) >= most() {
        COUNTS[7].fetch_add(1, Relaxed);
        return None;
    }
    let len = crate::resource::placed_bytes(desc).unwrap_or(0);
    if crate::texture::host_written_over(address, len) || crate::resource::target_over(address, len) {
        map.insert(k, Made::Refused);
        COUNTS[8].fetch_add(1, Relaxed);
        return None;
    }
    match make(address, &k.1) {
        Ok(e) => {
            let r = e.resource.clone();
            LIVE.lock().unwrap_or_else(|e| e.into_inner()).insert((e.start, e.serial), e.start + e.len);
            LONGEST.fetch_max(e.len, Relaxed);
            e.used.store(frame, Relaxed);
            map.insert(k, Made::Texture(Box::new(e)));
            COUNTS[0].fetch_add(1, Relaxed);
            COUNTS[9].fetch_add(1, Relaxed);
            Some(r)
        }
        Err(No::Later) => {
            map.insert(k, Made::Later(frame));
            COUNTS[1].fetch_add(1, Relaxed);
            None
        }
        Err(No::Never(why)) => {
            map.insert(k, Made::Refused);
            COUNTS[2 + why as usize].fetch_add(1, Relaxed);
            None
        }
    }
}

#[derive(Clone, Copy)]
enum Why {
    Size = 0,
    Align = 1,
    Type = 2,
    View = 3,
}

enum No {
    Never(Why),
    Later,
}

fn refuse(address: u64, why: &str, kind: Why) -> Result<Entry, No> {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 32 {
        tracing::warn!(target: "victory_gpu::tex_in_place", address = format_args!("{address:#x}"), why, "texture not in place");
    }
    Err(No::Never(kind))
}

fn make(address: u64, desc: &[u32; 14]) -> Result<Entry, No> {
    let s = shape(desc);
    let Pick { mode, vk_format, typeless, mips, size, alignment } =
        in_place::pick(&s).ok_or(No::Never(Why::Size))?;
    let vk = vk().ok_or(No::Never(Why::View))?;
    if !address.is_multiple_of(alignment) {
        return refuse(address, "address not aligned to the layout", Why::Align);
    }
    // (Not mirrored yet, or not all of it on the card: again next frame.)
    let Some((heap, offset)) = crate::um::heap_at(address, size) else {
        return Err(No::Later);
    };
    let (mut memory, mut heap_offset, mut memory_type) = (0u64, 0u64, 0u32);
    // SAFETY: slot 20 of ID3D12DXVKInteropDevice3 is GetVulkanHeapInfo; a live heap.
    let got = unsafe {
        let info: GetHeapInfo = method(vk.interop3 as *mut c_void, INTEROP3_GET_HEAP_INFO);
        info(vk.interop3 as *mut c_void, heap.as_raw(), &mut memory, &mut heap_offset, &mut memory_type)
    };
    if got.is_err() || memory == 0 {
        return refuse(address, "no Vulkan memory behind the mirror heap", Why::Type);
    }
    let info = ImageCreateInfo {
        s_type: STRUCTURE_IMAGE_CREATE_INFO,
        next: std::ptr::null(),
        flags: CREATE_MUTABLE_FORMAT | in_place::force_flag(mode),
        image_type: IMAGE_TYPE_2D,
        format: vk_format,
        extent: [s.width, s.height, 1],
        mip_levels: mips,
        array_layers: 1,
        samples: SAMPLE_COUNT_1,
        tiling: TILING_OPTIMAL,
        usage: USAGE_SAMPLED | USAGE_TRANSFER_SRC,
        sharing: 0,
        queue_family_count: 0,
        queue_families: std::ptr::null(),
        initial_layout: 0,
    };
    let mut image = 0u64;
    // SAFETY: vkd3d's live device; a filled create info.
    if unsafe { (vk.create_image)(vk.device, &info, std::ptr::null(), &mut image) } != 0 {
        return refuse(address, "vkCreateImage failed", Why::View);
    }
    let mut req = MemoryRequirements::default();
    // SAFETY: the image just made.
    unsafe { (vk.requirements)(vk.device, image, &mut req) };
    let at = heap_offset + offset;
    let reason = if req.size != size {
        Some(("driver size differs from the console size (driver not patched?)", Why::Size))
    } else if req.alignment == 0 || !at.is_multiple_of(req.alignment) {
        Some(("title address not aligned for the driver", Why::Align))
    } else if req.type_bits & (1 << memory_type) == 0 {
        Some(("mirror memory type not allowed for images", Why::Type))
    } else {
        None
    };
    // SAFETY: the image and memory are live; offset checked above.
    let bound = reason.is_none() && unsafe { (vk.bind)(vk.device, image, memory, at) } == 0;
    if !bound {
        // SAFETY: the image is ours and unused.
        unsafe { (vk.destroy_image)(vk.device, image, std::ptr::null()) };
        tracing::info!(target: "victory_gpu::tex_in_place", driver_size = req.size, size, alignment = req.alignment, at, "refused");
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
    // SAFETY: slot 10 of ID3D12DeviceExt1 is CreateResourceFromBorrowedHandle;
    // the image is bound and lives as long as the resource (never destroyed).
    let hr = unsafe {
        let create: CreateBorrowed = method(vk.ext1 as *mut c_void, EXT1_CREATE_BORROWED);
        create(vk.ext1 as *mut c_void, &desc1, image, &mut out)
    };
    if hr.is_err() || out.is_null() {
        // SAFETY: the image is ours and unused.
        unsafe { (vk.destroy_image)(vk.device, image, std::ptr::null()) };
        return refuse(address, "CreateResourceFromBorrowedHandle failed", Why::View);
    }
    // SAFETY: an owned reference returned by vkd3d.
    let resource = unsafe { ID3D12Resource::from_raw(out) };
    crate::host::name(&resource, || format!("title texture in place {address:#x} {mode:?}"));
    crate::um::heat(address, size);
    Ok(Entry {
        resource,
        image,
        _heap: heap,
        start: address,
        len: size,
        serial: SERIAL.fetch_add(1, Relaxed),
        used: AtomicU64::new(0),
    })
}

fn unlive(e: &Entry) {
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&(e.start, e.serial));
    COUNTS[9].fetch_sub(1, Relaxed);
}

fn retire(e: Entry) {
    crate::host::retire(Owned(Some(e.resource), e.image));
    RELEASED.fetch_add(1, Relaxed);
}

const IDLE_FRAMES: u64 = 600;

/// Lets go of in-place textures no slot shows and none used lately
/// (called with the idle sweep, `resource::let_go_idle`).
pub(crate) fn let_go_idle() {
    if !on() || !any() {
        return;
    }
    let now = crate::frame::current();
    let mut gone = Vec::new();
    {
        let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(map) = made.as_mut() else { return };
        map.retain(|_, v| match v {
            Made::Texture(e) if now.saturating_sub(e.used.load(Relaxed)) > IDLE_FRAMES && refs(&e.resource) == 1 => {
                if let Made::Texture(e) = std::mem::replace(v, Made::Refused) {
                    gone.push(*e);
                }
                false
            }
            _ => true,
        });
    }
    for e in gone {
        unlive(&e);
        retire(e);
    }
}

fn changed_overlap(start: u64, end: u64, at: u64, len: u64) -> Option<(u64, u64)> {
    let (from, to) = (at.max(start), at.saturating_add(len).min(end));
    (from < to).then_some((from, to))
}

/// Memory `[start, start + len)` is (or will be) written by the card or
/// freed by the title: in-place textures over it are let go of (the host
/// copy serves them from their next view), and its slots are made due.
pub(crate) fn let_go(start: u64, len: u64, why: Gone) {
    if !on() || len == 0 {
        return;
    }
    let end = start.saturating_add(len);
    let hit: Vec<u64> = {
        let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        overlapping(&live, start, end).map(|(_, serial, _)| serial).collect()
    };
    if hit.is_empty() {
        return;
    }
    let mut gone = Vec::new();
    {
        let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = made.as_mut() {
            for v in map.values_mut() {
                if matches!(v, Made::Texture(e) if hit.contains(&e.serial))
                    && let Made::Texture(e) = std::mem::replace(v, Made::Refused)
                {
                    gone.push(*e);
                }
            }
        }
    }
    for e in gone {
        REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).insert(e.start);
        unlive(&e);
        GONE[why as usize].fetch_add(1, Relaxed);
        let (s, l) = (e.start, e.len);
        retire(e);
        if !matches!(why, Gone::Landed)
            && let Some((from, to)) = changed_overlap(start, end, s, l)
        {
            crate::descriptor::host::remapped_by(
                from as usize,
                (to - from) as usize,
                crate::texture::work::Origin::Unguard,
            );
        }
    }
}

/// Whether any texture is in place (cheap test for hooks on hot paths).
pub(crate) fn any() -> bool {
    COUNTS[9].load(Relaxed) != 0
}

/// `stats: tex_in_place`: bytes of `[start, end)` inside live textures.
pub(crate) fn covered(start: u64, end: u64) {
    if !any() {
        return;
    }
    let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let bytes: u64 = overlapping(&live, start, end).map(|(s, _, e)| e.min(end) - s.max(start)).sum();
    COVERED.fetch_add(bytes, Relaxed);
}

/// Live in-place textures a remap touched (they show the new pages already).
pub(crate) fn kept(start: u64, len: u64) {
    if !any() || crate::queuestats::level() == 0 {
        return;
    }
    let end = start.saturating_add(len);
    let n = {
        let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        overlapping(&live, start, end).count()
    };
    KEPT.fetch_add(n as u64, Relaxed);
}

fn missed_kind(live: bool, refused: bool) -> usize {
    if live { 1 } else if refused { 0 } else { 2 }
}

/// A mode-10 BC texture still detiled: was it refused, live or never asked?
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
        MISSED[missed_kind(true, false)].fetch_add(len, Relaxed);
        return;
    }
    let refused = REFUSED_AT.lock().unwrap_or_else(|e| e.into_inner()).range(at..end).next().is_some();
    MISSED[missed_kind(false, refused)].fetch_add(len, Relaxed);
}

/// A slot was kept out of the texture queue because it shows one.
pub(crate) fn skipped() {
    SKIPPED.fetch_add(1, Relaxed);
}

/// The 1 s stats line (with `VICTORY_QUEUE_STATS`).
pub(crate) fn line(frames: f64) {
    if !on() || crate::queuestats::level() == 0 {
        return;
    }
    let c: Vec<u64> = COUNTS[..9].iter().map(|a| a.swap(0, Relaxed)).collect();
    let g: Vec<u64> = GONE.iter().map(|a| a.swap(0, Relaxed)).collect();
    tracing::info!(
        target: "stats",
        made = c[0],
        later = c[1],
        refused_size = c[2],
        refused_align = c[3],
        refused_type = c[4],
        refused_view = c[5],
        given_up_view = c[6],
        over_cap = c[7],
        refused_writer = c[8],
        live = COUNTS[9].load(Relaxed),
        gone_copy = g[0],
        gone_target = g[1],
        gone_uav = g[2],
        gone_landed = g[3],
        gone_freed = g[4],
        in_place_copied = IN_PLACE_COPIED.load(Relaxed),
        covered_mb = crate::two(COVERED.swap(0, Relaxed) as f64 / 1e6 / frames),
        kept_remapped = KEPT.swap(0, Relaxed),
        missed_refused_mb = crate::two(MISSED[0].swap(0, Relaxed) as f64 / 1e6 / frames),
        missed_live_mb = crate::two(MISSED[1].swap(0, Relaxed) as f64 / 1e6 / frames),
        missed_unseen_mb = crate::two(MISSED[2].swap(0, Relaxed) as f64 / 1e6 / frames),
        skipped_slots = crate::two(SKIPPED.swap(0, Relaxed) as f64 / frames),
        released = RELEASED.swap(0, Relaxed),
        "tex_in_place"
    );
}

#[cfg(test)]
mod tests {
    use super::{changed_overlap, missed_kind, overlapping_from};
    use std::collections::BTreeMap;

    #[test]
    fn let_go_expires_only_the_changed_range() {
        assert_eq!(changed_overlap(100, 200, 150, 300), Some((150, 200)));
        assert_eq!(changed_overlap(100, 200, 0, 50), None);
        assert_eq!(changed_overlap(100, 200, 0, 100), None);
        assert_eq!(changed_overlap(100, 200, 100, 100), Some((100, 200)));
        assert_eq!(changed_overlap(100, 200, 180, 100), Some((180, 200)));
        assert_eq!(changed_overlap(100, 200, 120, 10), Some((120, 130)));
    }

    #[test]
    fn overlapping_finds_two_live_textures_at_one_address() {
        let mut live = BTreeMap::new();
        live.insert((10, 1), 90);
        live.insert((100, 1), 200);
        live.insert((100, 2), 300);
        live.insert((150, 3), 180);
        let got: Vec<u64> = overlapping_from(&live, 120, 160, 200).map(|(_, s, _)| s).collect();
        assert_eq!(got, [1, 2, 3]);
        let got: Vec<u64> = overlapping_from(&live, 250, 260, 200).map(|(_, s, _)| s).collect();
        assert_eq!(got, [2]);
        assert_eq!(overlapping_from(&live, 0, 1000, 200).count(), 4);
    }

    #[test]
    fn missed_counts_are_classified() {
        assert_eq!(missed_kind(true, false), 1);
        assert_eq!(missed_kind(true, true), 1);
        assert_eq!(missed_kind(false, true), 0);
        assert_eq!(missed_kind(false, false), 2);
    }
}
