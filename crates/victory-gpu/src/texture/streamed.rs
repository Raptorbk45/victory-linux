//! Textures whose title memory DirectStorage wrote lately, and what is done
//! with them when switched on. All off by default: unset, nothing here runs
//! and nothing else changes.
//!
//! - `VICTORY_STREAMED_REFRESH_MB=<MiB>` (0 to 1024): the title memory the
//!   checks at submission read in a frame shown
//!   (`Staging::refresh_or_defer`). Past it, a texture whose host copy holds
//!   what its staging buffer holds, and whose memory DirectStorage wrote in
//!   the last [`STREAMED_FRAMES`] frames shown, is not checked in that
//!   submission: the host copy goes on showing what it showed, as when a
//!   check finds nothing changed, and the write stays noted for the check of
//!   a later submission. 0: counted only.
//! - `VICTORY_STREAMED_REFRESH_FRAMES=<frames>` (1 to 60, 4 if unset): frames
//!   shown a texture is put off at most; then it is checked whatever the
//!   budget says.
//! - `VICTORY_STREAMED_SLOT_DELAY=<frames>` (1 to 60): a slot of a texture
//!   picked by index, uploaded already, whose memory a DirectStorage request
//!   just completed into is due that many frames later (as
//!   `crate::frame::current` counts them, two or three a frame shown)
//!   instead of at once (`HostHeap::written_slots`). Writes that keep coming
//!   meanwhile make it due no later, so it is uploaded once for all of them.
//!
//! Why (run `why`, 2026-12-04): in the seconds under 22 fps the checks at
//! submission read 16 MB of title memory a frame (2.4 in the seconds over
//! 32), on the thread that sends the submissions and before the present;
//! slots of textures uploaded already were written under 40 to 140 times a
//! frame (2 otherwise) while DirectStorage completed requests. After the
//! draws, those bytes went with frame time more than anything else measured
//! (r 0.72). These switches test whether that is what makes the drops.
//!
//! Never put off: a texture not uploaded yet or changed in its staging
//! buffer since (its buffer holds nothing the card has), one the pass over
//! textures picked by index stages for one upload, one an upload for a
//! draw of a decoration bake was recorded for, and any in the frame shown
//! of a bake or the next: a bake keeps what its sources showed for good.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Frames shown during which a page DirectStorage wrote counts as written
/// lately for the budget (four seconds at 30 a second).
const STREAMED_FRAMES: u64 = 120;

/// Frames shown during which it counts as just written for the slot delay:
/// the pass that takes the write runs in the frame of the write or the next.
const JUST_FRAMES: u64 = 2;

/// Pages noted at most; past it, those older than [`STREAMED_FRAMES`] go.
const STREAMED_MOST: usize = 1 << 18;

/// Pages of 64 KiB.
const PAGE_SHIFT: u32 = 16;

/// Frames shown since the start ([`shown`]).
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// The 64 KiB pages of title memory a DirectStorage request completed into,
/// with the frame shown it last did in ([`note_streamed`]).
static STREAMED: Mutex<BTreeMap<usize, u64>> = Mutex::new(BTreeMap::new());

/// The frame shown in which a draw of a decoration bake was last recorded,
/// plus one; 0: none.
static LAST_BAKE: AtomicU64 = AtomicU64::new(0);

/// The frame shown [`SPENT`] counts for, and the bytes the checks at
/// submission read in it.
static SPENT_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
static SPENT: AtomicU64 = AtomicU64::new(0);

/// Since the last line ([`line`]): bytes the checks at submission read, of
/// them those of staging buffers of the pass over textures picked by index,
/// textures put off and their bytes, textures checked after waiting the
/// most, pages DirectStorage completed into, slots made due later.
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
const READ: usize = 0;
const READ_PICKED: usize = 1;
const DEFERRED: usize = 2;
const DEFERRED_BYTES: usize = 3;
const FORCED: usize = 4;
const PAGES: usize = 5;
const SLOTS_DELAYED: usize = 6;

fn number(name: &str, range: std::ops::RangeInclusive<u64>) -> Option<u64> {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| range.contains(n))
}

/// `VICTORY_STREAMED_REFRESH_MB`, in bytes; `None`: unset.
pub(crate) fn refresh_budget() -> Option<u64> {
    static ON: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let mb = number("VICTORY_STREAMED_REFRESH_MB", 0..=1024);
        if let Some(mb) = mb {
            tracing::info!(
                mb,
                frames = refresh_frames(),
                "textures DirectStorage wrote lately: the checks at submission read at most this many MiB a frame shown, then such textures wait, for that many frames at most (VICTORY_STREAMED_REFRESH_MB, VICTORY_STREAMED_REFRESH_FRAMES; 0 MiB: counted only)"
            );
        }
        mb.map(|mb| mb << 20)
    })
}

/// `VICTORY_STREAMED_REFRESH_FRAMES`.
pub(crate) fn refresh_frames() -> u64 {
    static ON: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *ON.get_or_init(|| number("VICTORY_STREAMED_REFRESH_FRAMES", 1..=60).unwrap_or(4))
}

/// `VICTORY_STREAMED_SLOT_DELAY`; 0: unset.
pub(crate) fn slot_delay() -> u64 {
    static ON: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let frames = number("VICTORY_STREAMED_SLOT_DELAY", 1..=60).unwrap_or(0);
        if frames != 0 {
            tracing::info!(
                frames,
                "textures picked by index: a slot uploaded already whose memory DirectStorage just wrote is due this many frames later (VICTORY_STREAMED_SLOT_DELAY)"
            );
        }
        frames
    })
}

/// Whether any of the switches is set.
pub(crate) fn on() -> bool {
    refresh_budget().is_some() || slot_delay() != 0
}

/// A frame was shown.
pub(crate) fn shown() {
    SHOWN.fetch_add(1, Relaxed);
}

/// Frames shown so far.
pub(crate) fn frame() -> u64 {
    SHOWN.load(Relaxed)
}

/// A draw of a decoration bake is recorded now.
pub(crate) fn bake_seen() {
    if on() {
        LAST_BAKE.store(frame() + 1, Relaxed);
    }
}

/// The 64 KiB pages of `[at, at + len)`.
fn pages(at: usize, len: usize) -> std::ops::RangeInclusive<usize> {
    (at >> PAGE_SHIFT)..=(at.saturating_add(len.max(1) - 1) >> PAGE_SHIFT)
}

/// Notes the pages of `[at, at + len)` written in `frame`; how many.
fn note(seen: &mut BTreeMap<usize, u64>, at: usize, len: usize, frame: u64) -> u64 {
    let mut n = 0;
    for page in pages(at, len) {
        seen.insert(page, frame);
        n += 1;
    }
    if seen.len() > STREAMED_MOST {
        seen.retain(|_, at| frame.saturating_sub(*at) < STREAMED_FRAMES);
    }
    n
}

/// Whether a page of `[at, at + len)` was noted fewer than `within` frames
/// before `frame`.
fn lately(seen: &BTreeMap<usize, u64>, at: usize, len: usize, frame: u64, within: u64) -> bool {
    len != 0
        && seen
            .range(pages(at, len))
            .any(|(_, &noted)| frame.saturating_sub(noted) < within)
}

/// A DirectStorage request completed into `[at, at + len)`
/// (`crate::watch::stream_completed`).
pub(crate) fn note_streamed(at: usize, len: usize) {
    if len == 0 || !on() {
        return;
    }
    let n = note(
        &mut STREAMED.lock().unwrap_or_else(|e| e.into_inner()),
        at,
        len,
        frame(),
    );
    COUNTS[PAGES].fetch_add(n, Relaxed);
}

/// Whether DirectStorage wrote `[at, at + len)` in the last
/// [`STREAMED_FRAMES`] frames shown.
pub(crate) fn streamed_lately(at: usize, len: usize) -> bool {
    lately(
        &STREAMED.lock().unwrap_or_else(|e| e.into_inner()),
        at,
        len,
        frame(),
        STREAMED_FRAMES,
    )
}

/// Whether DirectStorage wrote `[at, at + len)` in this frame shown or the
/// one before.
pub(crate) fn streamed_just(at: usize, len: usize) -> bool {
    lately(
        &STREAMED.lock().unwrap_or_else(|e| e.into_inner()),
        at,
        len,
        frame(),
        JUST_FRAMES,
    )
}

/// The bytes the checks at submission read in frame shown `frame`.
fn spent(frame: u64) -> u64 {
    if SPENT_FRAME.load(Relaxed) != frame && SPENT_FRAME.swap(frame, Relaxed) != frame {
        SPENT.store(0, Relaxed);
    }
    SPENT.load(Relaxed)
}

/// A check at submission read `bytes` (`picked`: of a staging buffer of the
/// pass over textures picked by index).
pub(crate) fn note_read(bytes: usize, picked: bool) {
    let bytes = bytes as u64;
    spent(frame());
    SPENT.fetch_add(bytes, Relaxed);
    COUNTS[READ].fetch_add(bytes, Relaxed);
    if picked {
        COUNTS[READ_PICKED].fetch_add(bytes, Relaxed);
    }
}

/// What becomes of a texture at a check at submission ([`check`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Check {
    /// Checked now, as always.
    Now,
    /// Put off to a later submission.
    Later,
    /// Checked now although past the budget: it waited the most.
    AtLast,
}

/// [`check`] with everything given: `eligible`, the texture may be put off at
/// all; `spent` of `budget` read in frame shown `frame`; `since`, the frame
/// shown it was first put off in; `most`, the frames it may wait; `bake`, the
/// frame shown of the last bake plus one (0: none); `streamed`, whether
/// DirectStorage wrote its memory lately (asked last: it locks).
#[allow(clippy::too_many_arguments)]
fn decide(
    eligible: bool,
    spent: u64,
    budget: u64,
    since: Option<u64>,
    frame: u64,
    most: u64,
    bake: u64,
    streamed: impl FnOnce() -> bool,
) -> Check {
    if !eligible || spent < budget || (bake != 0 && (frame + 1).saturating_sub(bake) <= 1) {
        return Check::Now;
    }
    if since.is_some_and(|at| frame.saturating_sub(at) >= most) {
        return Check::AtLast;
    }
    if streamed() { Check::Later } else { Check::Now }
}

/// What becomes of a texture whose memory is `[at, at + len)` at a check at
/// submission, with `budget` bytes a frame shown (more than 0); `eligible`
/// and `since` as [`decide`] takes them. Counted for the line.
pub(crate) fn check(budget: u64, eligible: bool, since: Option<u64>, at: usize, len: usize) -> Check {
    let frame = frame();
    let check = decide(
        eligible,
        spent(frame),
        budget,
        since,
        frame,
        refresh_frames(),
        LAST_BAKE.load(Relaxed),
        || streamed_lately(at, len),
    );
    match check {
        Check::Later => {
            COUNTS[DEFERRED].fetch_add(1, Relaxed);
            COUNTS[DEFERRED_BYTES].fetch_add(len as u64, Relaxed);
        }
        Check::AtLast => {
            COUNTS[FORCED].fetch_add(1, Relaxed);
        }
        Check::Now => {}
    }
    check
}

/// `n` slots were made due later ([`slot_delay`]).
pub(crate) fn note_slots_delayed(n: usize) {
    if n != 0 {
        COUNTS[SLOTS_DELAYED].fetch_add(n as u64, Relaxed);
    }
}

/// The line of the second, per frame shown (with a switch set): MiB the
/// checks at submission read, of them for the pass over textures picked by
/// index; textures put off (a texture put off in several submissions counts
/// in each) and their MiB at most; textures checked after waiting the most;
/// pages DirectStorage completed into; slots made due later.
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    let [read, picked, deferred, deferred_bytes, forced, pages, delayed]: [f64; 7] =
        std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed) as f64 / frames);
    let mb = |bytes: f64| bytes / (1u64 << 20) as f64;
    tracing::info!(
        target: "stats",
        refresh_mb = crate::two(mb(read)),
        picked_mb = crate::two(mb(picked)),
        deferred = crate::two(deferred),
        deferred_mb = crate::two(mb(deferred_bytes)),
        forced = crate::two(forced),
        streamed_pages = crate::two(pages),
        slots_delayed = crate::two(delayed),
        "streamed_refresh"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_cover_the_range_and_one_byte_at_least() {
        assert_eq!(pages(0x1_0000, 0x2_0000), 1..=2);
        assert_eq!(pages(0x1_ffff, 2), 1..=2);
        assert_eq!(pages(0x3_0000, 0), 3..=3);
    }

    #[test]
    fn a_page_is_written_lately_within_the_frames_only() {
        let mut seen = BTreeMap::new();
        assert_eq!(note(&mut seen, 0x10_0000, 0x1_0000, 50), 1);
        assert!(lately(&seen, 0x10_8000, 16, 50, 2));
        assert!(lately(&seen, 0x0f_0000, 0x2_0000, 51, 2));
        assert!(!lately(&seen, 0x10_0000, 16, 52, 2));
        assert!(!lately(&seen, 0x11_0000, 16, 50, 2));
        assert!(!lately(&seen, 0x10_0000, 0, 50, 2));
    }

    #[test]
    fn under_the_budget_or_not_eligible_it_is_checked_now() {
        let never = || -> bool { panic!("not asked") };
        assert_eq!(decide(true, 10, 20, None, 5, 4, 0, never), Check::Now);
        assert_eq!(decide(false, 30, 20, None, 5, 4, 0, never), Check::Now);
    }

    #[test]
    fn past_the_budget_a_streamed_texture_waits_the_most_frames() {
        assert_eq!(decide(true, 30, 20, None, 5, 4, 0, || true), Check::Later);
        assert_eq!(decide(true, 30, 20, Some(5), 8, 4, 0, || true), Check::Later);
        assert_eq!(decide(true, 30, 20, Some(5), 9, 4, 0, || true), Check::AtLast);
        assert_eq!(decide(true, 30, 20, None, 5, 4, 0, || false), Check::Now);
    }

    #[test]
    fn nothing_waits_in_the_frame_of_a_bake_or_the_next() {
        // A bake in frame 7 is noted as 8.
        assert_eq!(decide(true, 30, 20, None, 7, 4, 8, || true), Check::Now);
        assert_eq!(decide(true, 30, 20, None, 8, 4, 8, || true), Check::Now);
        assert_eq!(decide(true, 30, 20, None, 9, 4, 8, || true), Check::Later);
    }
}
