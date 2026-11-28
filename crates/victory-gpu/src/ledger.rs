//! Latency ledger (`VICTORY_LEDGER=1`; off by default): where a frame's time
//! goes between the title's submit call and the card, one line per 5 s.
//! Nothing is timed while it is off.
//!
//! What a line has, per frame of the 5 s (and the most of one, where it says):
//!
//! - `translate_lag`: from the submit call to the last of its recordings
//!   translated ([`crate::list::thin`]), per submission;
//! - `lane_queue`: from the later of (the submission's lists translated, the
//!   job before it done) to the lane beginning it, for the first part of each
//!   translated submission: what the lane could have begun sooner;
//! - `lane_work`: the lane's jobs (`Job::go`), and the longest of one;
//! - `lane_card_wait`: of that, what it stood waiting for the card
//!   (`Host::send_late`'s cap on lists in the air, and its other settles);
//! - `lists`: recordings translated, the longest one's translating time and
//!   the most calls in one;
//! - `title_blocked`: what the title's threads stood waiting for in our code:
//!   room in the line, the present before theirs, drains, and the guards'
//!   faults on their writes (`crate::watch`). Their own fence and value waits
//!   are kernel waits in `victory-hle` and are not seen here.
//!
//! Beside it, always on unless `VICTORY_HITCH_LOG=0`: [`Hitches`], one line
//! for a present interval of more than 2.5 times the running median (rate-limited
//! to once per 500 ms), with what happened in that frame. Its counters are a few
//! atomic adds where things are made (pipelines, textures) and one at the end of
//! each lane job.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Whether the ledger is kept (`VICTORY_LEDGER=1`; off by default).
#[inline(always)]
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_LEDGER").is_some_and(|v| v == "1"))
}

/// Nanoseconds the lane stood waiting for the card inside a job
/// (`Host::send_late`'s cap on lists in the air, and its other settles),
/// since the start.
pub(crate) static LANE_CARD_WAIT_NS: AtomicU64 = AtomicU64::new(0);

/// The lane waited `ns` for the card inside a job.
#[inline(always)]
pub(crate) fn lane_card_wait(ns: u64) {
    if on() {
        LANE_CARD_WAIT_NS.fetch_add(ns, Relaxed);
    }
}

/// Nanoseconds since the ledger's first look at the clock, the same on every
/// thread; never 0 (0 stands for "not stamped").
#[inline]
pub(crate) fn now_ns() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    (EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64).max(1)
}

/// A sum, a count and the most of some nanoseconds, since the last line.
struct Stat {
    sum: AtomicU64,
    n: AtomicU64,
    most: AtomicU64,
}

impl Stat {
    const fn new() -> Self {
        Stat { sum: AtomicU64::new(0), n: AtomicU64::new(0), most: AtomicU64::new(0) }
    }

    #[inline]
    fn add(&self, ns: u64) {
        self.sum.fetch_add(ns, Relaxed);
        self.n.fetch_add(1, Relaxed);
        self.most.fetch_max(ns, Relaxed);
    }

    /// (sum, count, most), and from 0 again.
    fn take(&self) -> (u64, u64, u64) {
        (self.sum.swap(0, Relaxed), self.n.swap(0, Relaxed), self.most.swap(0, Relaxed))
    }
}

/// Since the last line: see the module's text.
static TRANSLATE_LAG: Stat = Stat::new();
static LANE_QUEUE: Stat = Stat::new();
static LANE_WORK: Stat = Stat::new();
static LIST_WORK: Stat = Stat::new();
/// The most calls in one recording since the last line.
static LIST_CALLS_MOST: AtomicU64 = AtomicU64::new(0);
/// The title's threads: room in the line, at presents, in drains, in faults.
static TITLE_WAITS: [Stat; 4] = [const { Stat::new() }; 4];

/// What a title thread stood waiting for ([`title_waited`]).
#[derive(Clone, Copy)]
pub(crate) enum TitleWait {
    /// Room in the line of submissions (`VICTORY_SUBMIT_DEPTH`).
    Room = 0,
    /// The present before its own to be sent (`VICTORY_SUBMIT_FRAMES`).
    Present = 1,
    /// Everything in the line done (a read-back, a fence waited for).
    Drain = 2,
    /// A write of its faulted on a guarded block (`crate::watch`).
    Fault = 3,
}

/// A title thread stood `waited` for `what`.
#[inline]
pub(crate) fn title_waited(what: TitleWait, waited: Duration) {
    if on() {
        TITLE_WAITS[what as usize].add(waited.as_nanos() as u64);
    }
}

/// When the last submission whose recordings were all translated had its
/// last one done ([`lists_met`]); 0 once the lane began its first part.
static LISTS_DONE_AT: AtomicU64 = AtomicU64::new(0);
/// When the lane's last job ended.
static LAST_JOB_END: AtomicU64 = AtomicU64::new(0);

/// A translated submission is taken apart by the lane: its recordings'
/// (submit call, translated) stamps. Only with the ledger on.
pub(crate) fn lists_met(stamps: impl Iterator<Item = (u64, u64)>) {
    let (mut submitted, mut done) = (u64::MAX, 0u64);
    for (s, d) in stamps {
        if s != 0 {
            submitted = submitted.min(s);
        }
        done = done.max(d);
    }
    if done == 0 {
        return;
    }
    if submitted != u64::MAX {
        // (0 for a submission translated before its call returned.)
        TRANSLATE_LAG.add(done.saturating_sub(submitted));
    }
    LISTS_DONE_AT.store(done, Relaxed);
}

/// The lane ended a job it began at `began` (a [`now_ns`]); `runs`: a
/// submission. Only with the ledger on; on the lane's thread alone.
pub(crate) fn lane_job(began: u64, runs: bool) {
    let end = now_ns();
    LANE_WORK.add(end.saturating_sub(began));
    let last = LAST_JOB_END.swap(end, Relaxed);
    if runs {
        let done = LISTS_DONE_AT.swap(0, Relaxed);
        if done != 0 {
            let free = done.max(last);
            LANE_QUEUE.add(began.saturating_sub(free));
        }
    }
}

/// A recording was translated to its end: `work_ns` of translating in all,
/// `calls` calls. Only with the ledger on.
pub(crate) fn list_done(work_ns: u64, calls: u64) {
    LIST_WORK.add(work_ns);
    LIST_CALLS_MOST.fetch_max(calls, Relaxed);
}

/// The ledger's line, for the `frames` presented in the last 5 s.
pub(crate) fn line(frames: f64) {
    if !on() || frames <= 0.0 {
        return;
    }
    static CARD_WAIT_BEFORE: AtomicU64 = AtomicU64::new(0);
    let card_total = LANE_CARD_WAIT_NS.load(Relaxed);
    let card = card_total.saturating_sub(CARD_WAIT_BEFORE.swap(card_total, Relaxed));
    let ms = |ns: u64| ns as f64 / 1e6;
    let per = |ns: u64| ns as f64 / 1e6 / frames;
    let avg = |(sum, n, _): (u64, u64, u64)| if n == 0 { 0.0 } else { sum as f64 / 1e6 / n as f64 };
    let lag = TRANSLATE_LAG.take();
    let queue = LANE_QUEUE.take();
    let work = LANE_WORK.take();
    let lists = LIST_WORK.take();
    let calls = LIST_CALLS_MOST.swap(0, Relaxed);
    let waits: [(u64, u64, u64); 4] = std::array::from_fn(|i| TITLE_WAITS[i].take());
    let title: u64 = waits.iter().map(|w| w.0).sum();
    tracing::info!(
        "ledger (VICTORY_LEDGER) per frame over {frames:.0} frames: translate_lag {:.2} ms a submission \
         ({:.1} a frame, the most {:.2}) | lane_queue {:.2} ms (the most {:.2}) | lane_work {:.2} ms \
         ({:.1} jobs, the longest {:.2}) | lane_card_wait {:.2} ms | lists {:.1}, translating {:.3} ms each, \
         max_list_ms {:.2}, max_list_calls {calls} | title_blocked {:.2} ms [room {:.2} present {:.2} \
         drain {:.2} faults {:.2} ({:.0} faults, the longest {:.0} us)]; the title's own fence and value \
         waits are not seen here",
        avg(lag),
        lag.1 as f64 / frames,
        ms(lag.2),
        per(queue.0),
        ms(queue.2),
        per(work.0),
        work.1 as f64 / frames,
        ms(work.2),
        per(card),
        lists.1 as f64 / frames,
        avg(lists),
        ms(lists.2),
        per(title),
        per(waits[0].0),
        per(waits[1].0),
        per(waits[2].0),
        per(waits[3].0),
        waits[3].1 as f64 / frames,
        waits[3].2 as f64 / 1e3,
    );
}

// Hitches (always kept unless `VICTORY_HITCH_LOG=0`).

/// Microseconds the lane's jobs took, and jobs, since the start.
pub(crate) static LANE_BUSY: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Nanoseconds spent translating lists, all threads, since the start.
pub(crate) static LISTS_NS: AtomicU64 = AtomicU64::new(0);
/// Host pipelines compiled by the driver (count, ns) and loaded from the
/// pipeline library (count, ns), since the start.
pub(crate) static PIPELINES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Title pipelines bound by a list for the first time, since the start.
pub(crate) static FIRST_BINDS: AtomicU64 = AtomicU64::new(0);
/// Host textures made (count, bytes), since the start.
pub(crate) static TEXTURES_MADE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What [`PIPELINES`] counts.
#[derive(Clone, Copy)]
pub(crate) enum PipelineMade {
    /// The driver compiled it.
    Compiled = 0,
    /// The pipeline library had it.
    Loaded = 2,
}

/// A pipeline was made as `what` says, begun at `began` (a driver compile
/// counts whether the driver took it or not).
#[inline]
pub(crate) fn pipeline_made(what: PipelineMade, began: Instant) {
    let i = what as usize;
    PIPELINES[i].fetch_add(1, Relaxed);
    PIPELINES[i + 1].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
}

/// Whether hitches are logged (`VICTORY_HITCH_LOG=0`: not).
fn hitch_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_HITCH_LOG").is_none_or(|v| v != "0"))
}

/// A present interval this many times the running median is a hitch.
const HITCH_TIMES: f32 = 2.5;
/// Hitch lines at most this often; the ones between are counted in the next.
const HITCH_EVERY: Duration = Duration::from_millis(500);
/// Frames the running median is taken over.
const RING: usize = 32;

/// The median of the last [`RING`] present intervals, worked out again
/// every 8 of them (a copy and a selection of 32 numbers).
pub(crate) struct Median {
    ring: [f32; RING],
    len: usize,
    at: usize,
    since: u32,
    median: f32,
}

impl Median {
    pub(crate) const fn new() -> Self {
        Median { ring: [0.0; RING], len: 0, at: 0, since: 0, median: 0.0 }
    }

    /// Adds `ms`: the median before it, and how many it was taken over.
    fn push(&mut self, ms: f32) -> (f32, usize) {
        let before = (self.median, self.len);
        self.ring[self.at] = ms;
        self.at = (self.at + 1) % RING;
        self.len = (self.len + 1).min(RING);
        self.since += 1;
        if self.since >= 8 || self.len < RING {
            self.since = 0;
            let mut sorted = self.ring;
            let part = &mut sorted[..self.len];
            let mid = self.len / 2;
            part.select_nth_unstable_by(mid, f32::total_cmp);
            self.median = part[mid];
        }
        before
    }
}

/// The counters a hitch line takes the difference of, at a present.
#[derive(Clone, Copy)]
struct Snap {
    frame: u64,
    lane_us: u64,
    lane_jobs: u64,
    card_wait_ns: u64,
    lists_ns: u64,
    pipelines: [u64; 4],
    first_binds: u64,
    buffers: [u64; 2],
    textures: [u64; 2],
    refused: u64,
    resident: [u64; 4],
}

impl Snap {
    fn take() -> Self {
        let made: [u64; 6] = std::array::from_fn(|i| crate::host::MADE[i].load(Relaxed));
        Snap {
            frame: crate::frame::current(),
            lane_us: LANE_BUSY[0].load(Relaxed),
            lane_jobs: LANE_BUSY[1].load(Relaxed),
            card_wait_ns: LANE_CARD_WAIT_NS.load(Relaxed),
            lists_ns: LISTS_NS.load(Relaxed),
            pipelines: std::array::from_fn(|i| PIPELINES[i].load(Relaxed)),
            first_binds: FIRST_BINDS.load(Relaxed),
            buffers: [made[0] + made[2] + made[4], made[1] + made[3] + made[5]],
            textures: [TEXTURES_MADE[0].load(Relaxed), TEXTURES_MADE[1].load(Relaxed)],
            refused: crate::shadow::card_refused(),
            resident: crate::host::resident_stats(),
        }
    }

    /// `self` less `before`, field by field (the frame number is `self`'s).
    fn since(&self, before: &Snap) -> Snap {
        let d = |a: u64, b: u64| a.saturating_sub(b);
        Snap {
            frame: self.frame,
            lane_us: d(self.lane_us, before.lane_us),
            lane_jobs: d(self.lane_jobs, before.lane_jobs),
            card_wait_ns: d(self.card_wait_ns, before.card_wait_ns),
            lists_ns: d(self.lists_ns, before.lists_ns),
            pipelines: std::array::from_fn(|i| d(self.pipelines[i], before.pipelines[i])),
            first_binds: d(self.first_binds, before.first_binds),
            buffers: std::array::from_fn(|i| d(self.buffers[i], before.buffers[i])),
            textures: std::array::from_fn(|i| d(self.textures[i], before.textures[i])),
            refused: d(self.refused, before.refused),
            resident: std::array::from_fn(|i| d(self.resident[i], before.resident[i])),
        }
    }
}

/// A hitch found at a present, to be logged off the presenting thread
/// ([`Hitch::log`]).
pub(crate) struct Hitch {
    ms: f32,
    median: f32,
    missed: u64,
    what: Snap,
}

impl Hitch {
    /// Logs it, with the card's memory as it is now.
    pub(crate) fn log(&self) {
        let w = &self.what;
        let memory = crate::host::host().and_then(|h| h.video_memory());
        let [budget, used, shared_budget, shared_used] = memory.unwrap_or_default().map(|b| b >> 20);
        tracing::info!(
            "hitch: frame {} took {:.1} ms, {:.1} times the median {:.1} ms; in it the lane worked {:.1} ms \
             in {} jobs (waited for the card {:.1} ms; VICTORY_LEDGER=1 only), lists were translated {:.1} ms \
             (all threads); {} pipelines compiled in {:.1} ms, {} loaded from the library in {:.1} ms, {} first \
             binds; {} buffers made ({} MB), {} textures ({} MB); {} card copies of title buffers turned down; \
             {} waits for new memory to be resident ({:.1} ms), {} for it to be mapped ({:.1} ms); the card's \
             memory now {used} MB of a budget of {budget} MB, shared {shared_used} of {shared_budget} MB; {} \
             hitches not logged since the last line",
            w.frame,
            self.ms,
            self.ms / self.median.max(0.001),
            self.median,
            w.lane_us as f64 / 1e3,
            w.lane_jobs,
            w.card_wait_ns as f64 / 1e6,
            w.lists_ns as f64 / 1e6,
            w.pipelines[0],
            w.pipelines[1] as f64 / 1e6,
            w.pipelines[2],
            w.pipelines[3] as f64 / 1e6,
            w.first_binds,
            w.buffers[0],
            w.buffers[1] >> 20,
            w.textures[0],
            w.textures[1] >> 20,
            w.refused,
            w.resident[0],
            w.resident[1] as f64 / 1e3,
            w.resident[2],
            w.resident[3] as f64 / 1e3,
            self.missed,
        );
    }
}

/// Looks at each present interval for hitches (kept by the present-pacing
/// meter, on the presenting thread).
pub(crate) struct Hitches {
    median: Median,
    before: Option<Snap>,
    logged: Option<Instant>,
    missed: u64,
}

impl Hitches {
    pub(crate) fn new() -> Self {
        Hitches { median: Median::new(), before: None, logged: None, missed: 0 }
    }

    /// A present came `dt_ms` after the one before: the hitch it was, if it
    /// was one and a line is due.
    pub(crate) fn frame(&mut self, dt_ms: f64) -> Option<Hitch> {
        if !hitch_on() {
            return None;
        }
        let now = Snap::take();
        let before = self.before.replace(now)?;
        let ms = dt_ms as f32;
        let (median, over) = self.median.push(ms);
        if !is_hitch(ms, median, over) {
            return None;
        }
        if self.logged.is_some_and(|at| at.elapsed() < HITCH_EVERY) {
            self.missed += 1;
            return None;
        }
        self.logged = Some(Instant::now());
        let missed = std::mem::take(&mut self.missed);
        Some(Hitch { ms, median, missed, what: now.since(&before) })
    }
}

/// Whether an interval of `ms` is a hitch against a median of `over`
/// intervals: more than [`HITCH_TIMES`] it, once half the ring is seen.
fn is_hitch(ms: f32, median: f32, over: usize) -> bool {
    over >= RING / 2 && median > 0.0 && ms > median * HITCH_TIMES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_median_follows_the_frames_and_a_long_one_is_a_hitch() {
        let mut m = Median::new();
        assert_eq!(m.push(30.0), (0.0, 0));
        for _ in 0..40 {
            m.push(30.0);
        }
        // One long frame moves the median of 32 no further.
        let (median, over) = m.push(400.0);
        assert_eq!((median, over), (30.0, RING));
        assert!(is_hitch(400.0, median, over));
        assert!(!is_hitch(70.0, median, over));
        assert!(!is_hitch(400.0, median, RING / 2 - 1));
        assert_eq!(m.push(30.0).0, 30.0);
        // A slower scene becomes the median after a while.
        for _ in 0..RING {
            m.push(60.0);
        }
        assert_eq!(m.push(60.0).0, 60.0);
        assert!(!is_hitch(100.0, 60.0, RING));
    }

    #[test]
    fn stats_sum_count_and_most_and_start_again() {
        let s = Stat::new();
        s.add(5);
        s.add(9);
        assert_eq!(s.take(), (14, 2, 9));
        assert_eq!(s.take(), (0, 0, 0));
    }
}
