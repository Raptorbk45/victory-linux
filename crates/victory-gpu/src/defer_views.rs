//! `VICTORY_DEFER_NEW_VIEWS=1` (off by default): the first upload of a
//! texture the title has just given a view (`Why::View`, no upload of it
//! yet) waits when the frame's pass has already taken
//! `VICTORY_DEFER_NEW_VIEWS_MB` (default 4) of such first uploads. The slot
//! stays due from the next frame on, and is taken as soon as the card picks
//! the texture (`VICTORY_SLOT_USE`), its memory is remapped or written
//! (it is due for that then, not for its view), or it has waited
//! `VICTORY_DEFER_NEW_VIEWS_FRAMES` (default 30) frames. Until its upload
//! the slot shows what it would show with the pass out of budget.
//!
//! Run slotuse2 (5 December): at the arrest's +6..13 s the pass uploaded
//! 264 MB of new views in a second, and the card picked 93 % of them in none
//! of the 1,000 frames after; over all the slow seconds, 21 %.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether new views wait (`VICTORY_DEFER_NEW_VIEWS=1`).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("VICTORY_DEFER_NEW_VIEWS");
        if on {
            tracing::info!(
                mb = budget() >> 20,
                frames = most_frames(),
                "new views: first uploads past the frame's share wait until used, remapped or old (VICTORY_DEFER_NEW_VIEWS)"
            );
        }
        on
    })
}

fn budget() -> u64 {
    static B: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *B.get_or_init(|| {
        std::env::var("VICTORY_DEFER_NEW_VIEWS_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(4)
            << 20
    })
}

fn most_frames() -> u64 {
    static F: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *F.get_or_init(|| {
        std::env::var("VICTORY_DEFER_NEW_VIEWS_FRAMES")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(30)
    })
}

/// What the pass does with a new view's first upload now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Decision {
    /// Within the frame's share.
    Share,
    /// Picked by the card meanwhile.
    Used,
    /// Waited its frames.
    Aged,
    /// Waits.
    Wait,
}

struct Waiting {
    since: u64,
    bytes: u64,
    touched: u64,
    used: bool,
    /// The frame the card first picked it while it waited.
    seen: Option<u64>,
}

/// Frames a texture was shown before its upload: 1, 2-3, 4-10, more.
const SPANS: usize = 4;

fn span(frames: u64) -> usize {
    match frames {
        0..=1 => 0,
        2..=3 => 1,
        4..=10 => 2,
        _ => 3,
    }
}

#[derive(Default)]
struct Queue {
    waiting: HashMap<u64, Waiting>,
    /// The slots that wait, with their texture, bytes and the write of
    /// the slot's queue entry: looked at again without asking for the view
    /// while the title has not written the slot since.
    slots: HashMap<u32, (u64, u64, u64)>,
    frame: u64,
    left: u64,
}

/// Counts for `stats: defer_views`: deferred bytes, uploaded bytes (of
/// those that waited), aged, promoted by use, by a remap or write, seen
/// before ready (count, bytes), then the spans.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
struct Counts {
    deferred: u64,
    uploaded: u64,
    aged: u64,
    used: u64,
    mapped: u64,
    seen: u64,
    seen_bytes: u64,
    spans: [u64; SPANS],
}

impl Queue {
    fn new_frame(&mut self, frame: u64, budget: u64, most: u64) {
        if self.frame != frame {
            self.frame = frame;
            self.left = budget;
            // Slots written again, or their views gone: not asked for again.
            self.waiting.retain(|_, w| w.touched + 4 * most.max(1) >= frame);
            let waiting = &self.waiting;
            self.slots.retain(|_, (key, _, _)| waiting.contains_key(key));
        }
    }

    /// The first upload of texture `key` (`bytes`), wanted by slot `slot`,
    /// is up at `frame`.
    #[allow(clippy::too_many_arguments)]
    fn decide_slot(&mut self, (slot, write): (u32, u64), key: u64, bytes: u64, frame: u64, budget: u64, most: u64, c: &mut Counts) -> Decision {
        let d = self.decide(key, bytes, frame, budget, most, c);
        if d == Decision::Wait {
            self.slots.insert(slot, (key, bytes, write));
        } else {
            self.slots.remove(&slot);
        }
        d
    }

    /// The first upload of texture `key` (`bytes`) is up at `frame`.
    fn decide(&mut self, key: u64, bytes: u64, frame: u64, budget: u64, most: u64, c: &mut Counts) -> Decision {
        self.new_frame(frame, budget, most);
        let known = self.waiting.contains_key(&key);
        let w = self.waiting.entry(key).or_insert(Waiting { since: frame, bytes, touched: frame, used: false, seen: None });
        w.touched = frame;
        let decision = if w.used {
            Decision::Used
        } else if frame.saturating_sub(w.since) >= most {
            Decision::Aged
        } else if self.left >= bytes {
            Decision::Share
        } else {
            Decision::Wait
        };
        if decision == Decision::Wait {
            if !known {
                c.deferred += bytes;
            }
            return decision;
        }
        self.left = self.left.saturating_sub(bytes);
        if decision == Decision::Aged {
            c.aged += 1;
        }
        if decision == Decision::Used {
            c.used += 1;
        }
        self.done(key, frame, c);
        decision
    }

    /// Texture `key` is uploaded at `frame` (for whatever reason): if it
    /// waited, how long the card saw it unready.
    fn done(&mut self, key: u64, frame: u64, c: &mut Counts) {
        let Some(w) = self.waiting.remove(&key) else { return };
        if w.since < frame {
            c.uploaded += w.bytes;
        }
        if let Some(seen) = w.seen {
            // Ready the frame after its upload is recorded.
            c.spans[span(frame + 1 - seen.min(frame))] += 1;
        }
    }

    /// Uploaded because its memory was remapped or written, not as a view.
    fn mapped(&mut self, key: u64, frame: u64, c: &mut Counts) {
        if self.waiting.get(&key).is_some_and(|w| w.since < frame) {
            c.mapped += 1;
        }
        self.done(key, frame, c);
    }

    /// The card picked texture `key` in `frame`.
    fn used(&mut self, key: u64, frame: u64, c: &mut Counts) {
        if let Some(w) = self.waiting.get_mut(&key)
            && w.since <= frame
        {
            w.used = true;
            if w.seen.is_none() {
                w.seen = Some(frame);
                c.seen += 1;
                c.seen_bytes += w.bytes;
            }
        }
    }
}

thread_local! {
    /// The slot the pass is at is a new view's first upload that waited
    /// and goes now: its texture may be older than a second, and its first
    /// upload still goes ahead of the lists (`crate::texture::ahead`).
    static GOING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the slot the pass is at is a waited view going now ([`GOING`]).
pub(crate) fn going() -> bool {
    GOING.get()
}

pub(crate) fn set_going(on: bool) {
    GOING.set(on);
}

static QUEUE: Mutex<Option<(Queue, Counts)>> = Mutex::new(None);
static WAITING: AtomicU64 = AtomicU64::new(0);

fn with<T>(f: impl FnOnce(&mut Queue, &mut Counts) -> T) -> T {
    let mut g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let (q, c) = g.get_or_insert_with(Default::default);
    let out = f(q, c);
    WAITING.store(q.waiting.len() as u64, Relaxed);
    out
}

/// The first upload of a new view's texture `key` (`bytes`), wanted by
/// slot `slot`, is up.
pub(crate) fn decide(slot: (u32, u64), key: u64, bytes: u64) -> Decision {
    let frame = crate::frame::current();
    with(|q, c| q.decide_slot(slot, key, bytes, frame, budget(), most_frames(), c))
}

/// Slot `slot` waits already for the same write of it: its texture and
/// bytes (no view asked for).
pub(crate) fn waiting_slot(slot: u32, write: u64) -> Option<(u64, u64)> {
    if WAITING.load(Relaxed) == 0 {
        return None;
    }
    with(|q, _| {
        q.slots
            .get(&slot)
            .filter(|s| s.2 == write)
            .map(|&(key, bytes, _)| (key, bytes))
    })
}

/// Whether any first upload waits now.
pub(crate) fn any_waiting() -> bool {
    WAITING.load(Relaxed) != 0
}

/// Texture `key` is taken by the pass for another reason (its memory
/// remapped or written): no longer waiting as a view.
pub(crate) fn taken(key: u64) {
    if WAITING.load(Relaxed) == 0 {
        return;
    }
    let frame = crate::frame::current();
    with(|q, c| q.mapped(key, frame, c));
}

/// Textures the card picked, each with its frame (`crate::slot_use`).
pub(crate) fn used_many(uses: &[(u64, u64)]) {
    if WAITING.load(Relaxed) == 0 || uses.is_empty() {
        return;
    }
    with(|q, c| {
        for &(key, frame) in uses {
            q.used(key, frame, c);
        }
    });
}

/// Once a second (`VICTORY_QUEUE_STATS`).
pub(crate) fn line() {
    if !on() || crate::queuestats::level() == 0 {
        return;
    }
    let c = with(|_, c| std::mem::take(c));
    let mb = |b: u64| (b as f64 / 1e6 * 100.0).round() / 100.0;
    tracing::info!(
        target: "stats",
        deferred_mb = mb(c.deferred),
        uploaded_mb = mb(c.uploaded),
        waiting = WAITING.load(Relaxed),
        aged = c.aged,
        promoted_use = c.used,
        promoted_map = c.mapped,
        seen_before_ready = c.seen,
        seen_before_ready_mb = mb(c.seen_bytes),
        frames_1 = c.spans[0],
        frames_2_3 = c.spans[1],
        frames_4_10 = c.spans[2],
        frames_10p = c.spans[3],
        "defer_views"
    );
}

#[cfg(test)]
mod tests {
    use super::{Counts, Decision, Queue};

    const MB: u64 = 1 << 20;

    #[test]
    fn a_frames_share_goes_first_and_the_rest_waits() {
        let (mut q, mut c) = (Queue::default(), Counts::default());
        assert_eq!(q.decide(1, 3 * MB, 10, 4 * MB, 30, &mut c), Decision::Share);
        assert_eq!(q.decide(2, 3 * MB, 10, 4 * MB, 30, &mut c), Decision::Wait);
        assert_eq!(q.decide(2, 3 * MB, 10, 4 * MB, 30, &mut c), Decision::Wait, "asked again in the frame");
        assert_eq!(c.deferred, 3 * MB, "counted once");
        assert_eq!(q.decide(2, 3 * MB, 11, 4 * MB, 30, &mut c), Decision::Share, "a new frame's share");
        assert_eq!(c.uploaded, 3 * MB);
        assert!(q.waiting.is_empty());
    }

    #[test]
    fn a_waiting_view_goes_when_old() {
        let (mut q, mut c) = (Queue::default(), Counts::default());
        q.decide(9, 8 * MB, 100, 0, 30, &mut c);
        for f in 101..130 {
            assert_eq!(q.decide(9, 8 * MB, f, 0, 30, &mut c), Decision::Wait, "frame {f}");
        }
        assert_eq!(q.decide(9, 8 * MB, 130, 0, 30, &mut c), Decision::Aged);
        assert_eq!(c.aged, 1);
    }

    #[test]
    fn a_use_on_the_card_puts_it_first_and_is_counted_as_seen_unready() {
        let (mut q, mut c) = (Queue::default(), Counts::default());
        q.decide(5, 2 * MB, 50, 0, 30, &mut c);
        q.used(5, 52, &mut c);
        q.used(5, 53, &mut c);
        assert_eq!((c.seen, c.seen_bytes), (1, 2 * MB), "seen once");
        assert_eq!(q.decide(5, 2 * MB, 54, 0, 30, &mut c), Decision::Used);
        assert_eq!(c.used, 1);
        assert_eq!(c.spans, [0, 1, 0, 0], "seen at 52, ready at 55: three frames");
        q.used(6, 60, &mut c);
        assert_eq!(c.seen, 1, "a texture not waiting is no case");
    }

    #[test]
    fn a_remap_takes_it_out() {
        let (mut q, mut c) = (Queue::default(), Counts::default());
        q.decide(7, MB, 20, 0, 30, &mut c);
        q.mapped(7, 21, &mut c);
        assert_eq!(c.mapped, 1);
        assert!(q.waiting.is_empty());
        q.mapped(7, 22, &mut c);
        assert_eq!(c.mapped, 1, "not waiting any more");
    }

    #[test]
    fn a_waiting_slot_is_known_without_its_view() {
        let (mut q, mut c) = (Queue::default(), Counts::default());
        assert_eq!(q.decide_slot((40, 7), 3, 2 * MB, 10, 0, 30, &mut c), Decision::Wait);
        assert_eq!(q.slots.get(&40), Some(&(3, 2 * MB, 7)));
        q.used(3, 11, &mut c);
        assert_eq!(q.decide_slot((40, 7), 3, 2 * MB, 12, 0, 30, &mut c), Decision::Used);
        assert!(q.slots.is_empty());
    }

    #[test]
    fn spans_fall_in_their_buckets() {
        assert_eq!(super::span(1), 0);
        assert_eq!(super::span(2), 1);
        assert_eq!(super::span(3), 1);
        assert_eq!(super::span(4), 2);
        assert_eq!(super::span(10), 2);
        assert_eq!(super::span(11), 3);
    }
}
