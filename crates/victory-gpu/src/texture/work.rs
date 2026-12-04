//! `VICTORY_QUEUE_STATS`: the bytes the title writes inside textures, against
//! the bytes read back for them, by path; and the bytes detiled, by tiling
//! mode and format. Counted only with the switch.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What a count is.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Written,
    Span,
    Compare,
    Looks,
    Alone,
    Watched,
    Levels,
    Partial,
    Scattered,
    Whole,
}

const WRITTEN: usize = 0;
const SPAN: usize = 1;
const COMPARE: usize = 2;
const LOOKS: usize = 3;
const ALONE: usize = 4;
const WATCHED: usize = 5;
const LEVELS: usize = 6;
const PARTIAL: usize = 7;
const SCATTERED: usize = 8;
const WHOLE: usize = 9;

static WORK: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// Why a slot of the queue of textures picked by index is due
/// (`crate::descriptor::host::TextureQueue`), for `stats: texture_why`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Why {
    /// Its descriptor was written: a view new to the slot (its first
    /// upload is among these; `first_*` counts those apart).
    #[default]
    View,
    /// Content written under its texture was told (`texture_writes`).
    Content,
    /// Memory under it was mapped, unmapped, or written by the kernel,
    /// DirectStorage or the card (`remapped`).
    Remapped,
    /// A look after a whole upload (`RECHECK_FRAMES`).
    Relook,
    /// An audit look of a sealed slot (`crate::texture::relook`).
    Audit,
    /// Its memory was not there, or no more of it (`later`, `partly`).
    Backoff,
    /// Moved out of a texture block being emptied, and the rest.
    Other,
}

const WHYS: usize = 7;
/// Of each [`Why`]: slots the pass took, uploads, bytes uploaded, bytes of
/// looks, bytes of comparisons.
const TAKEN: usize = 0;
const UPLOADS: usize = 1;
const UP_BYTES: usize = 2;
const LOOK_BYTES: usize = 3;
const COMPARE_BYTES: usize = 4;
static BY_WHY: [[AtomicU64; 5]; WHYS] = [const { [const { AtomicU64::new(0) }; 5] }; WHYS];
/// Uploads to a host copy made in the last second (`crate::pool::fresh`):
/// first uploads, of any [`Why`]; and their bytes.
static FIRST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Where title memory under textures was mapped, unmapped or written from
/// (`crate::descriptor::host::remapped_by`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The title's `XMemMapPhysicalPages` (and the runtime's own mappings).
    Xmem,
    /// The title's `CopyPageMappingsBatchX`, applied on the lane.
    PageCopy,
    /// DirectStorage's writes (`kernel_will_write`, `stream_completed`).
    Stream,
    /// The kernel's reads into title memory (`kernel_writing`: files, and
    /// DirectStorage reading into its destination).
    File,
    /// The card's writes, landed (`watch::card_wrote`).
    Gpu,
    /// Guards given back with nothing else telling (`VICTORY_NO_RELOOK_WATCHED`).
    Unguard,
}

const ORIGINS: usize = 6;
/// Bytes inside textures by [`Origin`]; then all (each range once); then the
/// spans of the slots they made due.
static REMAP: [AtomicU64; ORIGINS + 2] = [const { AtomicU64::new(0) }; ORIGINS + 2];

thread_local! {
    /// The reason of the slot the pass on this thread is at.
    static CURRENT: Cell<Option<Why>> = const { Cell::new(None) };
    /// Who maps title memory on this thread.
    static MAPPING: Cell<Origin> = const { Cell::new(Origin::Xmem) };
}

/// The pass is at a slot due for `why` until this is dropped: what it
/// looks at, compares and uploads meanwhile counts for that reason.
pub(crate) struct Slot(Option<Why>);

impl Slot {
    pub(crate) fn begin(why: Why) -> Slot {
        BY_WHY[why as usize][TAKEN].fetch_add(1, Relaxed);
        Slot(CURRENT.replace(Some(why)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

/// The pass uploaded `bytes` for the slot it is at; `first`: to a host
/// copy made in the last second.
pub(crate) fn uploaded(bytes: u64, first: bool) {
    if crate::queuestats::level() == 0 {
        return;
    }
    let Some(why) = CURRENT.get() else { return };
    BY_WHY[why as usize][UPLOADS].fetch_add(1, Relaxed);
    BY_WHY[why as usize][UP_BYTES].fetch_add(bytes, Relaxed);
    if first {
        FIRST[0].fetch_add(1, Relaxed);
        FIRST[1].fetch_add(bytes, Relaxed);
    }
}

/// `apply` maps the title's page-mapping copies: what it maps counts as theirs.
pub(crate) fn page_copies<R>(apply: impl FnOnce() -> R) -> R {
    let before = MAPPING.replace(Origin::PageCopy);
    let done = apply();
    MAPPING.set(before);
    done
}

/// Who maps title memory on this thread now.
pub(crate) fn mapping_origin() -> Origin {
    MAPPING.get()
}

/// Bytes of `origin`'s ranges inside textures of slots they made due.
pub(crate) fn remap(origin: Origin, bytes: u64) {
    if crate::queuestats::level() != 0 {
        REMAP[origin as usize].fetch_add(bytes, Relaxed);
    }
}

/// Bytes of all ranges inside textures of slots they made due (each range
/// once), and those slots' spans.
pub(crate) fn remap_total(bytes: u64, span: u64) {
    if crate::queuestats::level() != 0 {
        REMAP[ORIGINS].fetch_add(bytes, Relaxed);
        REMAP[ORIGINS + 1].fetch_add(span, Relaxed);
    }
}

#[cfg(test)]
fn current() -> Option<Why> {
    CURRENT.get()
}

/// The bytes written inside a texture, of its span, and read for it.
pub(crate) fn add(kind: Kind, bytes: u64) {
    if crate::queuestats::level() == 0 {
        return;
    }
    let at = match kind {
        Kind::Written => WRITTEN,
        Kind::Span => SPAN,
        Kind::Compare => COMPARE,
        Kind::Looks => LOOKS,
        Kind::Alone => ALONE,
        Kind::Watched => WATCHED,
        Kind::Levels => LEVELS,
        Kind::Partial => PARTIAL,
        Kind::Scattered => SCATTERED,
        Kind::Whole => WHOLE,
    };
    WORK[at].fetch_add(bytes, Relaxed);
    let by = match kind {
        Kind::Looks => LOOK_BYTES,
        Kind::Compare => COMPARE_BYTES,
        _ => return,
    };
    if let Some(why) = CURRENT.get() {
        BY_WHY[why as usize][by].fetch_add(bytes, Relaxed);
    }
}

/// The bytes of `[at, end)` inside `[slot_at, slot_end)`.
pub(crate) fn overlap(at: u64, end: u64, slot_at: u64, slot_end: u64) -> u64 {
    end.min(slot_end).saturating_sub(at.max(slot_at))
}

/// The console tiling mode and format of a refresh: swizzle number, element
/// bytes, block compressed, more than one slice, 3D.
type Mode = (u32, u32, bool, bool, bool);

static MODES: Mutex<Option<HashMap<Mode, u64>>> = Mutex::new(None);

/// A refresh detiled `bytes` of a texture with `mode`.
pub(crate) fn add_mode(mode: Mode, bytes: u64) {
    if crate::queuestats::level() == 0 {
        return;
    }
    let mut modes = MODES.lock().unwrap_or_else(|e| e.into_inner());
    *modes.get_or_insert_with(HashMap::new).entry(mode).or_default() += bytes;
}

/// The lines of the second: what the checks read, and the detiled bytes by
/// tiling mode (the eight largest).
pub(crate) fn line(frames: f64) {
    if crate::queuestats::level() == 0 {
        return;
    }
    let v: Vec<u64> = WORK.iter().map(|a| a.swap(0, Relaxed)).collect();
    let mb = |bytes: u64| crate::two(bytes as f64 / 1048576.0 / frames);
    tracing::info!(
        target: "stats",
        written_mb = mb(v[WRITTEN]),
        span_mb = mb(v[SPAN]),
        compare_mb = mb(v[COMPARE]),
        looks_mb = mb(v[LOOKS]),
        refresh_alone_mb = mb(v[ALONE]),
        refresh_watched_mb = mb(v[WATCHED]),
        refresh_levels_mb = mb(v[LEVELS]),
        refresh_partial_mb = mb(v[PARTIAL]),
        refresh_scattered_mb = mb(v[SCATTERED]),
        refresh_whole_mb = mb(v[WHOLE]),
        "texture_work"
    );
    let mut modes = std::mem::take(&mut *MODES.lock().unwrap_or_else(|e| e.into_inner()));
    let modes = modes.get_or_insert_with(HashMap::new);
    let mut all: Vec<(Mode, u64)> = modes.drain().collect();
    all.sort_by_key(|&(_, bytes)| std::cmp::Reverse(bytes));
    let top: Vec<String> = all
        .iter()
        .take(8)
        .map(|&((swizzle, _element_bytes, bc, slices, three), bytes)| {
            format!(
                "{swizzle}/{bytes}B/{}/{}/{} {:.2}",
                if bc { "bc" } else { "raw" },
                if slices { "s" } else { "1" },
                if three { "3d" } else { "2d" },
                bytes as f64 / 1048576.0 / frames
            )
        })
        .collect();
    tracing::info!(target: "stats", top = %top.join("; "), "texture_modes");
    let w: Vec<[u64; 5]> = BY_WHY
        .iter()
        .map(|r| std::array::from_fn(|i| r[i].swap(0, Relaxed)))
        .collect();
    let per = |why: Why| {
        let r = &w[why as usize];
        let mbf = |bytes: u64| bytes as f64 / 1048576.0 / frames;
        format!(
            "{:.2}/{:.2}/{:.2}/{:.2}/{:.2}",
            r[TAKEN] as f64 / frames,
            r[UPLOADS] as f64 / frames,
            mbf(r[UP_BYTES]),
            mbf(r[LOOK_BYTES]),
            mbf(r[COMPARE_BYTES])
        )
    };
    let first: [u64; 2] = std::array::from_fn(|i| FIRST[i].swap(0, Relaxed));
    let r: [u64; ORIGINS + 2] = std::array::from_fn(|i| REMAP[i].swap(0, Relaxed));
    let s = crate::texture::relook::take();
    let n = |count: u64| crate::two(count as f64 / frames);
    use crate::texture::relook::{AUDITS, LOOKED_SEALED, OPEN, SEAL_US, SEALED, UNTOLD};
    tracing::info!(
        target: "stats",
        view = %per(Why::View),
        content = %per(Why::Content),
        remapped = %per(Why::Remapped),
        relook = %per(Why::Relook),
        audit = %per(Why::Audit),
        backoff = %per(Why::Backoff),
        other = %per(Why::Other),
        first_slots = n(first[0]),
        first_mb = mb(first[1]),
        remap_mb = mb(r[ORIGINS]),
        remap_span_mb = mb(r[ORIGINS + 1]),
        remap_xmem_mb = mb(r[Origin::Xmem as usize]),
        remap_copy_mb = mb(r[Origin::PageCopy as usize]),
        remap_stream_mb = mb(r[Origin::Stream as usize]),
        remap_file_mb = mb(r[Origin::File as usize]),
        remap_gpu_mb = mb(r[Origin::Gpu as usize]),
        remap_unguard_mb = mb(r[Origin::Unguard as usize]),
        sealed = n(s[SEALED]),
        open = n(s[OPEN]),
        looked_sealed = n(s[LOOKED_SEALED]),
        audits = n(s[AUDITS]),
        sealed_untold = n(s[UNTOLD]),
        seal_ms = crate::two(s[SEAL_US] as f64 / 1000.0 / frames),
        "texture_why"
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_slot_counts_for_its_reason_until_it_is_left() {
        use super::{current, Slot, Why};
        assert_eq!(current(), None);
        {
            let _a = Slot::begin(Why::Relook);
            assert_eq!(current(), Some(Why::Relook));
            {
                let _b = Slot::begin(Why::Content);
                assert_eq!(current(), Some(Why::Content));
            }
            assert_eq!(current(), Some(Why::Relook));
        }
        assert_eq!(current(), None);
    }

    #[test]
    fn page_copies_name_their_mappings_and_only_theirs() {
        use super::{mapping_origin, page_copies, Origin};
        assert_eq!(mapping_origin(), Origin::Xmem);
        assert_eq!(page_copies(mapping_origin), Origin::PageCopy);
        assert_eq!(mapping_origin(), Origin::Xmem);
    }

    #[test]
    fn overlap_is_what_lies_inside() {
        assert_eq!(super::overlap(10, 20, 0, 100), 10);
        assert_eq!(super::overlap(10, 20, 15, 100), 5);
        assert_eq!(super::overlap(10, 20, 0, 15), 5);
        assert_eq!(super::overlap(10, 20, 20, 30), 0);
        assert_eq!(super::overlap(10, 20, 0, 5), 0);
        assert_eq!(super::overlap(10, 20, 12, 18), 6);
    }
}
