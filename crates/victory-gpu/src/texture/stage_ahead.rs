//! `VICTORY_STAGE_AHEAD=1` (off by default): a staging buffer a texture
//! pass has just made for an upload (picked by index) is read and detiled by
//! threads of ours at once, not by the submission that uploads it. At that
//! submission the lane takes what they did, unread again, if nothing wrote
//! or remapped the texture's memory since they read it; else it reads and
//! detiles as it always did. The bytes uploaded are the ones the
//! submission's own read would have found.
//!
//! What tells of a change since the threads read (noted before the read):
//! - the kernel's write watch, or the guards of view memory whose blocks
//!   were all read-only and noted ([`crate::watch::tracked`]): memory with
//!   neither is not read ahead, unless `VICTORY_STAGE_AHEAD=guard`, with
//!   which view memory is guarded for it as a table's texture is
//!   ([`crate::watch::writes`]): the title's writes to it then fault once;
//! - mappings, unmappings, DirectStorage and file writes, the card's writes
//!   landed and guards given back ([`crate::descriptor::host::remapped_by`]),
//!   and content writes told to texture passes
//!   ([`crate::descriptor::host::texture_writes`]): [`changed`].
//!
//! Run moments (`runs/moments/SEND.md`): in the slow seconds the lane read
//! and detiled 13-18 MB a frame of such uploads at submission, 5-7 ms of
//! its 17-20.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use super::Staging;

/// [`Staging::ahead`]: not given here; waiting for a thread; being read;
/// read and detiled; not read here (its memory tells of no writes, or the
/// texture changed before the read); taken by a submission.
pub(crate) const NONE: u8 = 0;
const QUEUED: u8 = 1;
const RUNNING: u8 = 2;
const DONE: u8 = 3;
const SKIPPED: u8 = 4;
const TAKEN: u8 = 5;

/// Bytes waiting for the threads at most: past it the submission reads.
const MOST: u64 = 64 << 20;

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("VICTORY_STAGE_AHEAD");
        if on {
            tracing::info!(
                "texture passes' uploads read and detiled by threads of ours when they are staged, not at their submission (VICTORY_STAGE_AHEAD)"
            );
        }
        on
    })
}

/// `VICTORY_STAGE_AHEAD=guard`: view memory not guarded yet is guarded for
/// the read.
fn guard() -> bool {
    static GUARD: OnceLock<bool> = OnceLock::new();
    *GUARD.get_or_init(|| {
        std::env::var("VICTORY_STAGE_AHEAD").is_ok_and(|v| v.trim() == "guard")
    })
}

/// Since a number of the log: whether a change came over a range.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Since {
    Clean,
    Touched,
    /// Changes after that number were let go of: not known.
    Lost,
}

/// The changes told lately, numbered.
struct ChangeLog {
    events: VecDeque<(u64, u64, u64)>,
    next: u64,
    /// The highest number let go of.
    lost: u64,
    room: usize,
}

impl ChangeLog {
    const fn new(room: usize) -> Self {
        ChangeLog {
            events: VecDeque::new(),
            next: 0,
            lost: 0,
            room,
        }
    }

    fn push(&mut self, start: u64, end: u64) {
        self.next += 1;
        if self.events.len() >= self.room
            && let Some((n, _, _)) = self.events.pop_front()
        {
            self.lost = n;
        }
        self.events.push_back((self.next, start, end));
    }

    /// The number of the last change told.
    fn now(&self) -> u64 {
        self.next
    }

    fn since(&self, number: u64, start: u64, end: u64) -> Since {
        if self.lost > number {
            return Since::Lost;
        }
        for &(n, a, b) in self.events.iter().rev() {
            if n <= number {
                break;
            }
            if a < end && start < b {
                return Since::Touched;
            }
        }
        Since::Clean
    }
}

static LOG: Mutex<ChangeLog> = Mutex::new(ChangeLog::new(1 << 14));

/// The runtime mapped, unmapped or wrote `[start, end)`, or the card's
/// writes there landed. Locks one mutex of its own and calls nothing.
pub(crate) fn changed(start: u64, end: u64) {
    if !on() || end <= start {
        return;
    }
    LOG.lock().unwrap_or_else(|e| e.into_inner()).push(start, end);
}

fn log_now() -> u64 {
    LOG.lock().unwrap_or_else(|e| e.into_inner()).now()
}

fn log_since(number: u64, start: u64, end: u64) -> Since {
    LOG.lock()
        .unwrap_or_else(|e| e.into_inner())
        .since(number, start, end)
}

/// Why the lane read a staging buffer itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Redo {
    /// A thread had not begun it.
    NotStarted,
    /// Its memory tells of no writes (no write watch, guards not clean).
    Untracked,
    /// Remapped or written as the runtime told, before or after the read.
    Changed,
    /// The write watch or the guards saw a write after the read.
    Written,
    /// Changes were told too many to keep.
    Lost,
}

/// What the lane does with a staging buffer read here, from what changed
/// since: `None` takes it as it is.
fn decide(since: Since, written: Option<bool>) -> Option<Redo> {
    match (since, written) {
        (Since::Lost, _) => Some(Redo::Lost),
        (Since::Touched, _) => Some(Redo::Changed),
        (Since::Clean, None) => Some(Redo::Untracked),
        (Since::Clean, Some(true)) => Some(Redo::Written),
        (Since::Clean, Some(false)) => None,
    }
}

/// Counts since the last line, see the line.
static COUNTS: [AtomicU64; 15] = [const { AtomicU64::new(0) }; 15];
const OFFERED: usize = 0;
const FULL: usize = 1;
const READ: usize = 2;
const READ_BYTES: usize = 3;
const READ_NANOS: usize = 4;
const TAKEN_N: usize = 5;
const AVOIDED_BYTES: usize = 6;
const WAITS: usize = 7;
const WAIT_NANOS: usize = 8;
/// Then by [`Redo`], in its order.
const REDO: usize = 9;
/// Guarded for the read (`VICTORY_STAGE_AHEAD=guard`).
const GUARDED: usize = 14;

fn count(at: usize, n: u64) {
    COUNTS[at].fetch_add(n, Relaxed);
}

static QUEUE: (Mutex<VecDeque<Arc<Staging>>>, Condvar) =
    (Mutex::new(VecDeque::new()), Condvar::new());
static WAITING: AtomicU64 = AtomicU64::new(0);
/// Told when a staging buffer leaves [`RUNNING`].
static READ_OUT: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

fn workers() -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    *STARTED.get_or_init(|| {
        (0..2).all(|n| {
            std::thread::Builder::new()
                .name(format!("stage ahead {n}"))
                .spawn(work)
                .is_ok()
        })
    })
}

/// A texture pass made `staging` for an upload a list recorded just now.
pub(crate) fn offer(staging: &Arc<Staging>) {
    if !on()
        || !staging.once.load(Relaxed)
        || staging.uploaded.load(Relaxed)
        || !workers()
    {
        return;
    }
    let bytes = staging.read as u64;
    if WAITING.load(Relaxed) + bytes > MOST {
        count(FULL, 1);
        return;
    }
    if staging
        .ahead
        .compare_exchange(NONE, QUEUED, Relaxed, Relaxed)
        .is_err()
    {
        return;
    }
    staging.ahead_marks[1].store(log_now(), Relaxed);
    WAITING.fetch_add(bytes, Relaxed);
    count(OFFERED, 1);
    QUEUE
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back(staging.clone());
    QUEUE.1.notify_one();
}

fn work() {
    loop {
        let staging = {
            let mut queue = QUEUE.0.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(s) = queue.pop_front() {
                    break s;
                }
                queue = QUEUE.1.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        WAITING.fetch_sub(staging.read as u64, Relaxed);
        read_ahead(&staging);
    }
}

fn read_ahead(staging: &Staging) {
    if staging
        .ahead
        .compare_exchange(QUEUED, RUNNING, Relaxed, Relaxed)
        .is_err()
    {
        // Taken by its submission meanwhile.
        return;
    }
    let (start, end) = (staging.memory as usize, staging.memory as usize + staging.read);
    // Noted before the read: what comes after shows as newer.
    let offered = staging.ahead_marks[1].load(Relaxed);
    let number = log_now();
    let asking = if log_since(offered, start as u64, end as u64) == Since::Clean {
        crate::watch::tracked(start, end)
            .or_else(|| {
                let guarded = guard().then(|| crate::watch::writes(start, end, true))??;
                count(GUARDED, 1);
                Some(guarded)
            })
            .map(|(now, _)| now)
    } else {
        None
    };
    let state = match asking {
        Some(asking) => {
            staging.ahead_marks[0].store(asking, Relaxed);
            staging.ahead_marks[1].store(number, Relaxed);
            let started = crate::clock::Instant::now();
            let read = staging.refresh_now();
            count(READ, 1);
            count(READ_BYTES, read as u64);
            count(READ_NANOS, started.elapsed().as_nanos() as u64);
            DONE
        }
        None => SKIPPED,
    };
    {
        let _told = READ_OUT.0.lock().unwrap_or_else(|e| e.into_inner());
        staging.ahead.store(state, std::sync::atomic::Ordering::Release);
    }
    READ_OUT.1.notify_all();
}

fn redo(why: Redo) {
    count(REDO + why as usize, 1);
}

/// At a submission, before `staging` is refreshed: true if it was read and
/// detiled here and nothing changed since, and is taken as it is.
pub(crate) fn taken(staging: &Staging) -> bool {
    use std::sync::atomic::Ordering::Acquire;
    let mut state = staging.ahead.load(Acquire);
    if state == NONE || state == TAKEN {
        return false;
    }
    if state == QUEUED {
        if staging
            .ahead
            .compare_exchange(QUEUED, TAKEN, Relaxed, Relaxed)
            .is_ok()
        {
            redo(Redo::NotStarted);
            return false;
        }
        state = staging.ahead.load(Acquire);
    }
    if state == RUNNING {
        let started = crate::clock::Instant::now();
        let mut told = READ_OUT.0.lock().unwrap_or_else(|e| e.into_inner());
        while staging.ahead.load(Acquire) == RUNNING {
            told = READ_OUT.1.wait(told).unwrap_or_else(|e| e.into_inner());
        }
        drop(told);
        count(WAITS, 1);
        count(WAIT_NANOS, started.elapsed().as_nanos() as u64);
        state = staging.ahead.load(Acquire);
    }
    if staging
        .ahead
        .compare_exchange(state, TAKEN, Relaxed, Relaxed)
        .is_err()
    {
        return false;
    }
    if state != DONE {
        redo(Redo::Untracked);
        return false;
    }
    let (start, end) = (staging.memory as usize, staging.memory as usize + staging.read);
    let [asking, number] = staging.ahead_marks.each_ref().map(|m| m.load(Relaxed));
    let since = log_since(number, start as u64, end as u64);
    let written = if since == Since::Clean {
        crate::watch::tracked(start, end).map(|(_, pages)| pages.iter().any(|&(_, w)| w > asking))
    } else {
        None
    };
    match decide(since, written) {
        None => {
            count(TAKEN_N, 1);
            count(AVOIDED_BYTES, staging.read as u64);
            true
        }
        Some(why) => {
            redo(why);
            // Read and detiled again as the first time.
            *staging.last.lock().unwrap_or_else(|e| e.into_inner()) = super::Last::default();
            false
        }
    }
}

/// Once a second (`VICTORY_QUEUE_STATS`).
pub(crate) fn line(frames: f64) {
    if !on() || crate::queuestats::level() == 0 || frames <= 0.0 {
        return;
    }
    let c: Vec<f64> = COUNTS.iter().map(|n| n.swap(0, Relaxed) as f64).collect();
    let per = |i: usize| crate::two(c[i] / frames);
    let mb = |i: usize| crate::two(c[i] / 1048576.0 / frames);
    let ms = |i: usize| crate::two(c[i] / 1e6 / frames);
    tracing::info!(
        target: "stats",
        offered = per(OFFERED),
        full = per(FULL),
        read = per(READ),
        read_mb = mb(READ_BYTES),
        read_ms = ms(READ_NANOS),
        taken = per(TAKEN_N),
        avoided_mb = mb(AVOIDED_BYTES),
        lane_waits = per(WAITS),
        lane_wait_ms = ms(WAIT_NANOS),
        redo_not_started = per(REDO + Redo::NotStarted as usize),
        redo_untracked = per(REDO + Redo::Untracked as usize),
        redo_changed = per(REDO + Redo::Changed as usize),
        redo_written = per(REDO + Redo::Written as usize),
        redo_lost = per(REDO + Redo::Lost as usize),
        guarded = per(GUARDED),
        queued_mb = crate::two(WAITING.load(Relaxed) as f64 / 1048576.0),
        "stage_ahead"
    );
}

#[cfg(test)]
mod tests {
    use super::{ChangeLog, Redo, Since, decide};

    #[test]
    fn a_change_after_the_read_over_the_range_is_seen() {
        let mut log = ChangeLog::new(8);
        log.push(0, 10);
        let read = log.now();
        assert_eq!(log.since(read, 0, 100), Since::Clean, "before the read");
        log.push(200, 300);
        assert_eq!(log.since(read, 0, 100), Since::Clean, "elsewhere");
        assert_eq!(log.since(read, 300, 400), Since::Clean, "ends where it starts");
        log.push(90, 120);
        assert_eq!(log.since(read, 0, 100), Since::Touched);
        assert_eq!(log.since(log.now(), 0, 100), Since::Clean, "read after it");
    }

    #[test]
    fn changes_let_go_of_are_not_known() {
        let mut log = ChangeLog::new(2);
        let read = log.now();
        log.push(500, 600);
        log.push(700, 800);
        assert_eq!(log.since(read, 0, 10), Since::Clean);
        log.push(900, 1000);
        assert_eq!(log.since(read, 0, 10), Since::Lost, "the first change after the read is gone");
        assert_eq!(log.since(1, 0, 10), Since::Clean, "read after the change let go of");
    }

    #[test]
    fn only_a_clean_tracked_range_is_taken() {
        assert_eq!(decide(Since::Clean, Some(false)), None);
        assert_eq!(decide(Since::Clean, Some(true)), Some(Redo::Written));
        assert_eq!(decide(Since::Clean, None), Some(Redo::Untracked));
        assert_eq!(decide(Since::Touched, Some(false)), Some(Redo::Changed));
        assert_eq!(decide(Since::Lost, Some(false)), Some(Redo::Lost));
    }
}
