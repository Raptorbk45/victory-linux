//! `stats: ahead_work` (`VICTORY_QUEUE_STATS`): whether the textures the
//! pass over slots picked by index uploads are used by the frames around it,
//! or only later (the scene after the one shown). Counts only; nothing here
//! changes what is done.
//!
//! Uploads and uses are told by texture, not by slot: a placed texture by
//! its title address, a texture object by its interface pointer
//! ([`texture_key`]). The pass runs over the heap of views by record and
//! over the title's own heaps, programs read through the first, tables
//! through the second, and a texture streamed in gets a new view (and slot)
//! while programs still read the old one: slots of one heap are no measure.
//!
//! A texture counts as used in a frame when a draw read one of its slots
//! through a table (`HostHeap::texture_slot_tabled`), the materials sampled
//! asked for one (`crate::material_demand`), or, with `VICTORY_SLOT_USE=1`,
//! a program on the card picked one (`crate::slot_use`). Without that switch
//! a slot picked by a computed index tells nothing, and "never" is an upper
//! bound.
//!
//! Each second has a line of what was uploaded in it; each upload waits
//! for its slot's next use, and the second's uploads are told by that
//! distance in a later line (`stats: ahead_work_of`) once [`WINDOW`]
//! frames have passed since its last upload.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// Frames an upload waits for a use before it counts as never used.
const WINDOW: u64 = 1000;
/// Uploads waiting for a use, and slots whose last use is kept, at most.
const MOST_PENDING: usize = 1 << 16;
const MOST_USES: usize = 1 << 17;
/// Seconds kept waiting to be told, at most.
const MOST_ORIGINS: usize = 120;

/// Used in the upload's frame, 1-10 frames after, 11-100, over 100,
/// uploaded again before any use, no use within the window.
const BUCKETS: usize = 6;
const AGAIN: usize = 4;
const NEVER: usize = 5;
const NAMES: [&str; BUCKETS] = ["d0", "d1_10", "d11_100", "d100p", "again", "never"];

/// The bucket of a use `used` frames after an upload in `upload`.
fn bucket(upload: u64, used: u64) -> usize {
    match used.saturating_sub(upload) {
        0 => 0,
        1..=10 => 1,
        11..=100 => 2,
        _ => 3,
    }
}

#[derive(Clone, Copy)]
struct Pending {
    frame: u64,
    bytes: u64,
    origin: u64,
    remap: bool,
    why: u8,
    title_heap: bool,
}

/// Why the pass took a slot: its view written, its content, its memory
/// remapped, a look again, anything else (`crate::texture::work::Why`).
pub(crate) const WHYS: usize = 5;
const WHY_NAMES: [&str; WHYS] = ["view", "content", "remapped", "relook", "other"];

pub(crate) fn why_code(why: crate::texture::work::Why) -> u8 {
    use crate::texture::work::Why;
    match why {
        Why::View => 0,
        Why::Content => 1,
        Why::Remapped => 2,
        Why::Relook => 3,
        _ => 4,
    }
}

/// What uploads and uses are told by: a placed texture's title address, or
/// a texture object's pointer with the top bit set.
pub(crate) fn texture_key(view: &crate::descriptor::View) -> Option<u64> {
    use crate::descriptor::View;
    match view {
        View::Placed(false, resource, desc) if resource[0] != 1 => {
            Some(u64::from(desc[10]) | u64::from(desc[11]) << 32).filter(|&a| a != 0)
        }
        View::Shader(r, _) => Some(*r as u64 | 1 << 63),
        _ => None,
    }
}

#[derive(Default, Clone)]
struct Origin {
    seq: u64,
    unix: u64,
    last_frame: u64,
    slots: u64,
    bytes: u64,
    n: [u64; BUCKETS],
    b: [u64; BUCKETS],
    remap_slots: u64,
    remap_bytes: u64,
    remap_b: [u64; BUCKETS],
    /// By why: bytes uploaded, and of them never used.
    why_bytes: [u64; WHYS],
    why_never: [u64; WHYS],
    /// By the pass over the title's heaps (not the heap of views by
    /// record): bytes uploaded, and of them never used.
    title_bytes: u64,
    title_never: u64,
}

impl Origin {
    fn add(&mut self, at: usize, p: &Pending) {
        self.n[at] += 1;
        self.b[at] += p.bytes;
        if p.remap {
            self.remap_b[at] += p.bytes;
        }
        if at == NEVER {
            self.why_never[usize::from(p.why)] += p.bytes;
            if p.title_heap {
                self.title_never += p.bytes;
            }
        }
    }
}

/// What one second saw as it happened.
#[derive(Default)]
struct Second {
    slots: u64,
    bytes: u64,
    /// Used in the very frame of the upload, before it (the pass runs first).
    now_slots: u64,
    now_bytes: u64,
    /// With a use seen in the 100 frames before the upload.
    before_slots: u64,
    before_bytes: u64,
    /// With no use seen ever (the window kept).
    unseen_slots: u64,
    unseen_bytes: u64,
    remap_slots: u64,
    remap_bytes: u64,
    /// Slots made due by remapped memory: read through a table lately, used
    /// in the last 10 frames, in the last 100, none seen.
    remapped: [u64; 4],
    copy_pages: u64,
    uses: u64,
    evicted: u64,
    streamed: u64,
    streamed_bytes: u64,
    top: Vec<(u64, String)>,
}

#[derive(Default)]
struct State {
    pending: HashMap<u64, Pending>,
    last_use: HashMap<u64, u64>,
    origins: VecDeque<Origin>,
    seq: u64,
    second: Second,
}

impl State {
    fn origin(&mut self, seq: u64) -> Option<&mut Origin> {
        self.origins.iter_mut().find(|o| o.seq == seq)
    }

    fn current(&mut self, frame: u64, unix: u64) -> &mut Origin {
        if self.origins.back().is_none_or(|o| o.seq != self.seq) {
            self.origins.push_back(Origin { seq: self.seq, unix, last_frame: frame, ..Default::default() });
        }
        self.origins.back_mut().expect("just pushed")
    }

    fn used(&mut self, slot: u64, frame: u64) {
        self.second.uses += 1;
        if self.last_use.get(&slot).is_some_and(|&f| f > frame) {
            // A later use is known already (the card's notes come late).
            return;
        }
        if self.last_use.len() >= MOST_USES && !self.last_use.contains_key(&slot) {
            self.last_use.retain(|_, &mut f| f + WINDOW >= frame);
            if self.last_use.len() >= MOST_USES {
                self.last_use.clear();
            }
        }
        self.last_use.insert(slot, frame);
        if let Some(p) = self.pending.get(&slot).copied()
            && p.frame <= frame
        {
            self.pending.remove(&slot);
            if let Some(o) = self.origin(p.origin) {
                o.add(bucket(p.frame, frame), &p);
            }
        }
    }

    fn uploaded(&mut self, slot: u64, bytes: u64, frame: u64, how: (bool, u8, bool), unix: u64) {
        let (remap, why, title_heap) = how;
        let s = &mut self.second;
        s.slots += 1;
        s.bytes += bytes;
        if remap {
            s.remap_slots += 1;
            s.remap_bytes += bytes;
        }
        let last = self.last_use.get(&slot).copied();
        match last {
            Some(f) if f == frame => {
                s.now_slots += 1;
                s.now_bytes += bytes;
            }
            Some(f) if f + 100 >= frame => {
                s.before_slots += 1;
                s.before_bytes += bytes;
            }
            None => {
                s.unseen_slots += 1;
                s.unseen_bytes += bytes;
            }
            _ => {}
        }
        if let Some(old) = self.pending.remove(&slot)
            && let Some(o) = self.origin(old.origin)
        {
            o.add(AGAIN, &old);
        }
        let seq = self.seq;
        let p = Pending { frame, bytes, origin: seq, remap, why, title_heap };
        let o = self.current(frame, unix);
        o.slots += 1;
        o.bytes += bytes;
        o.why_bytes[usize::from(why).min(WHYS - 1)] += bytes;
        if title_heap {
            o.title_bytes += bytes;
        }
        o.last_frame = o.last_frame.max(frame);
        if remap {
            o.remap_slots += 1;
            o.remap_bytes += bytes;
        }
        if last == Some(frame) {
            o.add(0, &p);
            return;
        }
        if self.pending.len() >= MOST_PENDING {
            self.second.evicted += 1;
            return;
        }
        self.pending.insert(slot, p);
    }

    /// The seconds whose window has passed at `frame`, told; the next
    /// second begins.
    fn roll(&mut self, frame: u64) -> Vec<Origin> {
        let mut told = Vec::new();
        while let Some(o) = self.origins.front() {
            let over = o.last_frame + WINDOW < frame || self.origins.len() > MOST_ORIGINS;
            if !over || o.seq == self.seq {
                break;
            }
            let mut o = self.origins.pop_front().expect("front");
            let seq = o.seq;
            self.pending.retain(|_, p| {
                if p.origin == seq {
                    o.add(NEVER, p);
                    false
                } else {
                    true
                }
            });
            told.push(o);
        }
        self.seq += 1;
        told
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Whether the counts are kept (`VICTORY_QUEUE_STATS`).
pub fn on() -> bool {
    crate::queuestats::level() != 0
}

fn with(f: impl FnOnce(&mut State)) {
    if !on() {
        return;
    }
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(s.get_or_insert_with(State::default));
}

fn unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Texture `key` ([`texture_key`]) is read this frame (a draw's table, or a
/// material asked).
pub(crate) fn used(key: u64) {
    with(|s| s.used(key, crate::frame::current()));
}

/// Textures ([`texture_key`]) the card's programs picked, each with its
/// frame (`crate::slot_use`).
pub(crate) fn used_many(uses: &[(u64, u64)]) {
    if uses.is_empty() {
        return;
    }
    with(|s| {
        for &(slot, frame) in uses {
            s.used(slot, frame);
        }
    });
}

/// The pass uploaded `bytes` for texture `key` ([`texture_key`]); `why`
/// ([`why_code`]) it was due, and whether the pass ran over one of the
/// title's heaps rather than the heap of views by record.
pub(crate) fn uploaded(key: u64, bytes: u64, why: u8, title_heap: bool) {
    let frame = crate::frame::current();
    let now = unix();
    with(|s| s.uploaded(key, bytes, frame, (why == 2, why, title_heap), now));
}

/// Slots made due because their memory was remapped, by texture (None: no
/// texture), and whether a draw reads the slot through a table lately.
pub(crate) fn remapped(slots: &[(Option<u64>, bool)]) {
    let frame = crate::frame::current();
    with(|s| {
        for &(key, tabled) in slots {
            let at = if tabled {
                0
            } else {
                match key.and_then(|k| s.last_use.get(&k)) {
                    Some(&f) if f + 10 >= frame => 1,
                    Some(&f) if f + 100 >= frame => 2,
                    _ => 3,
                }
            };
            s.second.remapped[at] += 1;
        }
    });
}

/// Pages the title's `CopyPageMappings` mapped.
pub(crate) fn copy_pages(pages: u64) {
    with(|s| s.second.copy_pages += pages);
}

/// A streaming request the title made is done: `bytes` written, `what`
/// names it (file and offset).
pub fn streamed(bytes: u64, what: impl FnOnce() -> String) {
    with(|s| {
        let sec = &mut s.second;
        sec.streamed += 1;
        sec.streamed_bytes += bytes;
        if sec.top.len() < 3 {
            sec.top.push((bytes, what()));
        } else if let Some(min) = sec.top.iter_mut().min_by_key(|t| t.0)
            && min.0 < bytes
        {
            *min = (bytes, what());
        }
    });
}

fn mb(b: u64) -> f64 {
    (b as f64 / 1e6 * 100.0).round() / 100.0
}

/// Once a second.
pub(crate) fn line() {
    if !on() {
        return;
    }
    let frame = crate::frame::current();
    let (sec, pending, told) = {
        let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let s = g.get_or_insert_with(State::default);
        let told = s.roll(frame);
        (std::mem::take(&mut s.second), s.pending.len(), told)
    };
    let mut top = sec.top;
    top.sort_by(|a, b| b.0.cmp(&a.0));
    let top: Vec<String> = top.iter().map(|(b, w)| format!("{w}:{}", mb(*b))).collect();
    tracing::info!(
        target: "stats",
        up_slots = sec.slots,
        up_mb = mb(sec.bytes),
        up_now_slots = sec.now_slots,
        up_now_mb = mb(sec.now_bytes),
        up_before_slots = sec.before_slots,
        up_before_mb = mb(sec.before_bytes),
        up_unseen_slots = sec.unseen_slots,
        up_unseen_mb = mb(sec.unseen_bytes),
        up_remap_slots = sec.remap_slots,
        up_remap_mb = mb(sec.remap_bytes),
        remap_tabled = sec.remapped[0],
        remap_used10 = sec.remapped[1],
        remap_used100 = sec.remapped[2],
        remap_unseen = sec.remapped[3],
        copy_pages = sec.copy_pages,
        uses = sec.uses,
        pending,
        evicted = sec.evicted,
        ds_reqs = sec.streamed,
        ds_mb = mb(sec.streamed_bytes),
        ds_top = top.join("|"),
        slot_use = u8::from(crate::slot_use::on()),
        card_reads = crate::slot_use::READ.swap(0, std::sync::atomic::Ordering::Relaxed),
        card_uses = crate::slot_use::FOUND.swap(0, std::sync::atomic::Ordering::Relaxed),
        "ahead_work"
    );
    for o in told {
        let fields: Vec<String> = (0..BUCKETS)
            .map(|i| format!("{0}_slots={1} {0}_mb={2} remap_{0}_mb={3}", NAMES[i], o.n[i], mb(o.b[i]), mb(o.remap_b[i])))
            .collect();
        let whys: Vec<String> = (0..WHYS)
            .map(|i| format!("why_{0}_mb={1} why_{0}_never_mb={2}", WHY_NAMES[i], mb(o.why_bytes[i]), mb(o.why_never[i])))
            .collect();
        tracing::info!(
            target: "stats",
            "ahead_work_of origin={} up_slots={} up_mb={} remap_slots={} remap_mb={} {} {} title_heap_mb={} title_heap_never_mb={}",
            o.unix,
            o.slots,
            mb(o.bytes),
            o.remap_slots,
            mb(o.remap_bytes),
            fields.join(" "),
            whys.join(" "),
            mb(o.title_bytes),
            mb(o.title_never)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{AGAIN, NEVER, State, WINDOW, bucket, texture_key};
    use crate::descriptor::View;

    #[test]
    fn textures_are_told_by_their_memory_whatever_the_view() {
        let mut texture = [0u32; 14];
        texture[0] = 3;
        let mut a = [0u32; 16];
        a[10] = 0x2000_0000;
        a[11] = 0x5;
        let mut b = a;
        b[4] = 2; // another first level: another view, the same texture
        let at = 0x5_2000_0000;
        assert_eq!(texture_key(&View::Placed(false, texture, a)), Some(at));
        assert_eq!(texture_key(&View::Placed(false, texture, b)), Some(at));
        assert_eq!(texture_key(&View::Placed(true, texture, a)), None, "unordered access");
        let mut buffer = texture;
        buffer[0] = 1;
        assert_eq!(texture_key(&View::Placed(false, buffer, a)), None, "a buffer");
        assert_eq!(texture_key(&View::Placed(false, texture, [0; 16])), None, "no memory yet");
        assert_eq!(texture_key(&View::Shader(0x1234, None)), Some(0x1234 | 1 << 63));
    }

    #[test]
    fn distances_fall_in_their_buckets() {
        assert_eq!(bucket(10, 10), 0);
        assert_eq!(bucket(10, 11), 1);
        assert_eq!(bucket(10, 20), 1);
        assert_eq!(bucket(10, 21), 2);
        assert_eq!(bucket(10, 110), 2);
        assert_eq!(bucket(10, 111), 3);
        assert_eq!(bucket(10, 5), 0, "a use before the upload is never negative");
    }

    #[test]
    fn an_upload_is_told_by_its_next_use() {
        let mut s = State::default();
        s.uploaded(7, 100, 50, (true, 2, false), 0);
        s.uploaded(8, 200, 50, (false, 0, false), 0);
        s.used(7, 55);
        s.used(7, 60);
        s.uploaded(8, 300, 70, (false, 0, false), 0);
        s.used(8, 300);
        assert!(s.roll(71).is_empty(), "the second being made is told only after its window");
        let told = s.roll(70 + WINDOW + 1);
        assert_eq!(told.len(), 1);
        let o = &told[0];
        assert_eq!((o.slots, o.bytes), (3, 600));
        assert_eq!(o.n[1], 1, "slot 7 used five frames after");
        assert_eq!(o.b[1], 100);
        assert_eq!(o.remap_b[1], 100);
        assert_eq!(o.n[AGAIN], 1, "slot 8 uploaded again before any use");
        assert_eq!(o.n[3], 1, "the second upload of slot 8 used 230 frames after");
        assert_eq!(o.n[NEVER], 0);
    }

    #[test]
    fn unused_uploads_are_never_once_the_window_has_passed() {
        let mut s = State::default();
        s.uploaded(1, 10, 5, (false, 0, false), 0);
        assert!(s.roll(6).is_empty(), "a second just ended waits for its window");
        s.uploaded(2, 10, 6, (false, 0, false), 0);
        assert!(s.roll(5 + WINDOW).is_empty(), "not yet past the window");
        let told = s.roll(6 + WINDOW + 1);
        assert_eq!(told.len(), 2);
        assert_eq!(told[0].n[NEVER], 1);
        assert_eq!(told[1].n[NEVER], 1);
        assert!(s.pending.is_empty());
    }

    #[test]
    fn a_slot_used_in_the_frame_is_counted_at_once() {
        let mut s = State::default();
        s.used(3, 40);
        s.uploaded(3, 64, 40, (false, 0, false), 0);
        assert_eq!(s.second.now_slots, 1);
        assert!(s.pending.is_empty());
        s.uploaded(4, 64, 41, (false, 0, false), 0);
        assert_eq!(s.second.unseen_slots, 1);
        s.used(5, 1);
        s.uploaded(5, 64, 100, (false, 0, false), 0);
        assert_eq!(s.second.before_slots, 1, "a use 99 frames before");
        assert!(s.roll(101).is_empty());
        let told = s.roll(100 + WINDOW + 1);
        assert_eq!(told[0].n[0], 1);
    }
}
