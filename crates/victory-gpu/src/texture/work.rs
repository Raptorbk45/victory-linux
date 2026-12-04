//! `VICTORY_QUEUE_STATS`: the bytes the title writes inside textures, against
//! the bytes read back for them, by path; and the bytes detiled, by tiling
//! mode and format. Counted only with the switch.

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
}

#[cfg(test)]
mod tests {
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
