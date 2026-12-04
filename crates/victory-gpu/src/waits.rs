#[cfg(windows)]
use windows::Win32::Graphics::Direct3D12::*;

pub(crate) const COMPUTE: u8 = 1;
pub(crate) const DRAWS: u8 = 2;
pub(crate) const SHADERS: u8 = COMPUTE | DRAWS;
const UNNAMED: u8 = 4;
/// A barrier of the call waits for more than what earlier shaders stored
/// through unordered access: it orders earlier reads before a later write,
/// or a render target's or a copy's writes, or what it waits for is not
/// known. Such a wait is never left out for want of earlier stores
/// ([`Quiet`]).
const OTHERS: u8 = 8;
/// What follows a barrier of the call may write what it names (its access
/// after is not reads alone).
const WRITERS: u8 = 16;

const GLOBAL: u32 = 0;
const TEXTURE: u32 = 1;
const BUFFER: u32 = 2;
const MOST: u32 = 4096;

#[repr(C)]
struct Group {
    kind: u32,
    count: u32,
    barriers: *const u8,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Scope {
    sync_before: u32,
    sync_after: u32,
    access_before: u32,
    access_after: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Asked(u8);

impl Asked {
    pub(crate) const ALL: Asked = Asked(SHADERS | UNNAMED | OTHERS | WRITERS);

    pub(crate) unsafe fn of(count: u32, groups: *const u8) -> Asked {
        if groups.is_null() || count > MOST {
            return Asked::ALL;
        }
        let mut asked = 0;
        for g in 0..count as usize {
            let group = unsafe { groups.cast::<Group>().add(g).read_unaligned() };
            let stride = match group.kind {
                GLOBAL => 16,
                TEXTURE => 64,
                BUFFER => 40,
                _ => return Asked::ALL,
            };
            if group.count > MOST || (group.count > 0 && group.barriers.is_null()) {
                return Asked::ALL;
            }
            for b in 0..group.count as usize {
                let scope = unsafe {
                    group
                        .barriers
                        .add(b * stride)
                        .cast::<Scope>()
                        .read_unaligned()
                };
                #[cfg(all(windows, feature = "diagnostics"))]
                seen(group.kind, scope);
                asked |= waited(group.kind, scope);
            }
        }
        Asked(asked)
    }

    pub(crate) fn word(self) -> u64 {
        u64::from(self.0)
    }

    pub(crate) fn from_word(word: u64) -> Asked {
        Asked(word as u8 & (SHADERS | UNNAMED | OTHERS | WRITERS))
    }

    pub(crate) fn stages(self) -> u8 {
        self.0 & SHADERS
    }

    pub(crate) fn named(self) -> bool {
        self.0 & UNNAMED == 0
    }

    /// Whether the call waits only for what earlier shaders stored through
    /// unordered access ([`OTHERS`]), all of it known.
    pub(crate) fn for_stores(self) -> bool {
        self.0 & (UNNAMED | OTHERS) == 0
    }

    /// Whether what follows may write what the call names ([`WRITERS`]).
    pub(crate) fn before_writers(self) -> bool {
        self.0 & WRITERS != 0
    }
}

fn waited(kind: u32, scope: Scope) -> u8 {
    const NONE: u32 = 0;
    const NO_ACCESS: u32 = 0x8000_0000;
    const UNORDERED: u32 = 0x10;
    const DRAWING: u32 = 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40;
    const COMPUTING: u32 = 0x80 | 0x800;
    const SHADING: u32 = 0x1000 | 0x2000;
    const READS: u32 = 0x1 | 0x2 | 0x4 | 0x40 | 0x80 | 0x200 | 0x800 | 0x2000 | 0x4000 | 0x1_0000;
    if scope.sync_before == NONE || scope.access_before == NO_ACCESS {
        return 0;
    }
    let reads = |access: u32| access != 0 && access & !READS == 0;
    if reads(scope.access_before) && (reads(scope.access_after) || scope.access_after == NO_ACCESS)
    {
        return 0;
    }
    if kind == TEXTURE {
        let unordered =
            |access: u32| access == 0 || (access != NO_ACCESS && access & UNORDERED != 0);
        if !unordered(scope.access_before) && !unordered(scope.access_after) {
            return 0;
        }
    }
    if scope.sync_before & !(DRAWING | COMPUTING | SHADING) != 0 {
        return SHADERS | UNNAMED | OTHERS | WRITERS;
    }
    let mut stages = 0;
    if scope.sync_before & (COMPUTING | SHADING) != 0 {
        stages |= COMPUTE;
    }
    if scope.sync_before & (DRAWING | SHADING) != 0 {
        stages |= DRAWS;
    }
    if scope.access_before != UNORDERED {
        stages |= OTHERS;
    }
    if !reads(scope.access_after) {
        stages |= WRITERS;
    }
    stages
}

/// `VICTORY_QUIET_WAITS`: what is done about the title's waits that have
/// nothing to wait for (off by default).
///
/// Every barrier call of the title that waits is a global barrier on the
/// host, where the card drains the stages named ([`after`]). Many wait for
/// nothing: the stages they name recorded no work in the host list since
/// its last wait for them, or no work that stores. After Darner's
/// `DARNER_QUIET_WAITS` (a7d321b), which keeps one flag for all stages and
/// leaves out every wait with no store before it. Here the stages are kept
/// apart, and a wait that also orders earlier reads or other writes
/// ([`OTHERS`]) is never left out for want of stores.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Quiet {
    /// Every wait is recorded as the title asks; nothing is counted.
    Off,
    /// `count`: every wait is recorded as before, and counted by what the
    /// other modes would make of it.
    Count,
    /// `idle`: a wait is left out when no work of the stages it names was
    /// recorded in the host list since the list's last wait for them (it
    /// would wait for work that has finished), and else recorded for the
    /// stages that did run.
    Idle,
    /// `read`: also left out when it waits only for earlier shader stores,
    /// nothing stored since the last wait, and only reads follow.
    Readers,
    /// `1`: also when writes follow (Darner's rule).
    /// shortcut: a draw that only read through an unordered access view is
    /// then not waited for before a later shader writes there.
    Stores,
    /// `none`: every wait of the title is left out, whatever it waits for.
    /// A measurement, not a way to play: shaders read what is not written
    /// yet. It says what a frame costs without the title's waits (ours, of
    /// the clamp passes and the copies in place, stay).
    Never,
}

fn quiet_mode(asked: Option<&str>) -> Quiet {
    match asked.map(str::trim) {
        Some("count") => Quiet::Count,
        Some("idle") => Quiet::Idle,
        Some("read") => Quiet::Readers,
        Some("1") => Quiet::Stores,
        Some("none") => Quiet::Never,
        _ => Quiet::Off,
    }
}

/// The mode asked for with `VICTORY_QUIET_WAITS` ([`Quiet`]).
pub(crate) fn quiet() -> Quiet {
    static MODE: std::sync::OnceLock<Quiet> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let asked = std::env::var("VICTORY_QUIET_WAITS").ok();
        let mode = quiet_mode(asked.as_deref());
        match (&asked, mode) {
            (Some(asked), Quiet::Off) if !matches!(asked.trim(), "" | "0") => tracing::warn!(
                asked = asked.as_str(),
                "VICTORY_QUIET_WAITS is count, idle, read or 1: taken as off"
            ),
            (_, Quiet::Off) => {}
            _ => tracing::info!(
                ?mode,
                "the title's waits with nothing to wait for are counted, and left out past `count` (VICTORY_QUIET_WAITS)"
            ),
        }
        mode
    })
}

/// How a wait of the title's stands ([`Unwaited::wait`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Class {
    /// Work that stores was recorded in a stage it names.
    Needed,
    /// No work of the stages it names was recorded since the last wait
    /// for them.
    Idle,
    /// For earlier stores alone, with work but no store recorded since,
    /// and only reads after it.
    BeforeReaders,
    /// The same, with writes after it.
    BeforeWriters,
    /// With work but no store recorded since, and it waits for more than
    /// stores ([`OTHERS`]): kept in every mode.
    Others,
}

/// The stages with work recorded in a host list since the list's last wait
/// for them: any work, and work whose shaders store to buffers or textures.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Unwaited {
    ran: u8,
    stored: u8,
}

impl Unwaited {
    /// Nothing is known to have been waited for (a host list's start: the
    /// lists before it may still run).
    pub(crate) const ALL: Unwaited = Unwaited {
        ran: SHADERS,
        stored: SHADERS,
    };

    /// Work of `stages` was recorded; `stores`: its shaders can store.
    pub(crate) fn worked(&mut self, stages: u8, stores: bool) {
        self.ran |= stages;
        if stores {
            self.stored |= stages;
        }
    }

    /// A wait for `asked` under `mode`: how it stands, the stages it is
    /// recorded for (0: it is left out), and the stages of it that had
    /// work. `whole`: it can only be recorded for every shader (no named
    /// barrier on the host).
    pub(crate) fn wait(&mut self, asked: Asked, whole: bool, mode: Quiet) -> (Class, u8, u8) {
        let stages = asked.stages();
        let ran = stages & self.ran;
        let class = if ran == 0 {
            Class::Idle
        } else if stages & self.stored != 0 {
            Class::Needed
        } else if !asked.for_stores() {
            Class::Others
        } else if asked.before_writers() {
            Class::BeforeWriters
        } else {
            Class::BeforeReaders
        };
        let recorded = if mode == Quiet::Never {
            0
        } else if mode < Quiet::Idle {
            if whole { SHADERS } else { stages }
        } else {
            // Whether this mode takes "nothing stored" for "nothing to
            // wait for" in a wait like this one.
            let by_stores = asked.for_stores()
                && (mode >= Quiet::Stores
                    || (mode >= Quiet::Readers && !asked.before_writers()));
            match stages & if by_stores { self.stored } else { self.ran } {
                0 => 0,
                _ if whole => SHADERS,
                left => left,
            }
        };
        self.ran &= !recorded;
        self.stored &= !recorded;
        (class, recorded, ran)
    }
}

/// Since the last line ([`quiet_line`]): the title's waits looked at, those
/// idle, those for stores with nothing stored before readers and before
/// writers, those with nothing stored kept for more than stores, those left
/// out, those recorded for fewer stages than asked, and those that asked
/// for more stages than had work.
static QUIET: [std::sync::atomic::AtomicU64; 8] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 8];

/// A wait of the title's was looked at ([`Unwaited::wait`]): its class, the
/// stages it asked for, those of them that had work, what it would be
/// recorded for as asked, and what it was recorded for.
pub(crate) fn quiet_count(class: Class, stages: u8, ran: u8, full: u8, recorded: u8) {
    use std::sync::atomic::Ordering::Relaxed;
    QUIET[0].fetch_add(1, Relaxed);
    let by = match class {
        Class::Needed => None,
        Class::Idle => Some(1),
        Class::BeforeReaders => Some(2),
        Class::BeforeWriters => Some(3),
        Class::Others => Some(4),
    };
    if let Some(by) = by {
        QUIET[by].fetch_add(1, Relaxed);
    }
    if recorded == 0 {
        QUIET[5].fetch_add(1, Relaxed);
    } else if recorded != full {
        QUIET[6].fetch_add(1, Relaxed);
    }
    if ran != 0 && ran != stages {
        QUIET[7].fetch_add(1, Relaxed);
    }
}

/// With the line of each second (`stats: second`), per frame over `frames`:
/// what [`quiet_count`] counted. Nothing with `VICTORY_QUIET_WAITS` off.
pub(crate) fn quiet_line(frames: f64) {
    let mode = quiet();
    if mode == Quiet::Off {
        return;
    }
    let c = QUIET
        .each_ref()
        .map(|c| c.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / frames);
    tracing::info!(
        target: "stats",
        mode = ?mode,
        waits = crate::two(c[0]),
        idle = crate::two(c[1]),
        stores_then_reads = crate::two(c[2]),
        stores_then_writes = crate::two(c[3]),
        kept_for_others = crate::two(c[4]),
        left_out = crate::two(c[5]),
        narrowed = crate::two(c[6]),
        one_stage_idle = crate::two(c[7]),
        "quiet waits"
    );
}

/// `VICTORY_WAIT_CENSUS=1` (with `VICTORY_QUIET_WAITS=count` or more): the
/// title's waits are counted by the programs recorded before and after
/// them ([`census_pair`], [`census_line`]). Nothing is recorded differently.
#[cfg(windows)]
pub(crate) fn census_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_WAIT_CENSUS").is_some_and(|v| v == "1"))
}

#[cfg(windows)]
static FAMILIES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The number of the title's name for the program in `container`, the same
/// for every variant of it: `..CS_Foo_0011aabb_Wrapped..` is `CS_Foo`.
#[cfg(windows)]
pub(crate) fn family(container: &[u8]) -> u32 {
    const TAIL: &[u8] = b"_Wrapped";
    let named = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let name = container
        .windows(TAIL.len())
        .position(|w| w == TAIL)
        .map(|end| {
            let start = container[..end]
                .iter()
                .rposition(|b| !named(b))
                .map_or(0, |i| i + 1);
            let mut name = &container[start.max(end.saturating_sub(160))..end];
            // From the stage letters on (`CS_`, `PS_`, `MS_VS_`), without
            // what a file's name put before them.
            if let Some(at) = name
                .windows(3)
                .position(|w| w[0].is_ascii_uppercase() && w[1] == b'S' && w[2] == b'_')
            {
                name = &name[at..];
            }
            // Without the hash: `_` and eight hex digits.
            if name.len() > 9
                && name[name.len() - 9] == b'_'
                && name[name.len() - 8..].iter().all(u8::is_ascii_hexdigit)
            {
                name = &name[..name.len() - 9];
            }
            String::from_utf8_lossy(name).into_owned()
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "?".to_owned());
    let mut names = FAMILIES.lock().unwrap_or_else(|e| e.into_inner());
    match names.iter().position(|n| *n == name) {
        Some(i) => i as u32,
        None => {
            names.push(name);
            names.len() as u32 - 1
        }
    }
}

#[cfg(windows)]
#[derive(Default)]
struct Census {
    /// By the family before, the family after (`u32::MAX`: none) and the
    /// class: the waits, and the works recorded since the wait before each.
    pairs: std::collections::HashMap<(u32, u32, u8), (u64, u64)>,
    frames: f64,
    lines: u32,
}

#[cfg(windows)]
static CENSUS: std::sync::Mutex<Option<Census>> = std::sync::Mutex::new(None);

/// A wait of the title's between the works of two families (`None`: no
/// work, or one without a pipeline), `works` recorded since the wait
/// before it.
#[cfg(windows)]
pub(crate) fn census_pair(before: Option<u32>, after: Option<u32>, works: u32, class: Class) {
    let key = (
        before.unwrap_or(u32::MAX),
        after.unwrap_or(u32::MAX),
        class as u8,
    );
    let mut census = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    let pair = census.get_or_insert_default().pairs.entry(key).or_default();
    pair.0 += 1;
    pair.1 += u64::from(works);
}

/// With every tenth line of a second (`stats: second`): what
/// [`census_pair`] counted, per frame, the most frequent first.
#[cfg(windows)]
pub(crate) fn census_line(frames: f64) {
    if !census_on() {
        return;
    }
    let mut guard = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    let census = guard.get_or_insert_default();
    census.frames += frames;
    census.lines += 1;
    if census.lines < 10 {
        return;
    }
    let Census { pairs, frames, .. } = std::mem::take(census);
    drop(guard);
    if frames <= 0.0 || pairs.is_empty() {
        return;
    }
    let names = FAMILIES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let name = |family: u32| names.get(family as usize).map_or("-", String::as_str);
    let mut all: Vec<_> = pairs.into_iter().collect();
    all.sort_by_key(|&(key, (waits, _))| (std::cmp::Reverse(waits), key));
    let total: u64 = all.iter().map(|&(_, (waits, _))| waits).sum();
    let top: Vec<String> = all
        .iter()
        .take(48)
        .map(|&((before, after, class), (waits, works))| {
            format!(
                "{:.1}x {}>{} c{} w{:.1}",
                waits as f64 / frames,
                name(before),
                name(after),
                class,
                works as f64 / waits as f64
            )
        })
        .collect();
    tracing::info!(
        target: "stats",
        "wait census per frame over {:.0} frames: {:.1} waits of {} kinds (count x before>after cCLASS wWORKS; class 0 needed, 1 idle, 2 before readers, 3 before writers, 4 others; works: recorded since the wait before): {}",
        frames,
        total as f64 / frames,
        all.len(),
        top.join(", ")
    );
}

/// How many families [`SKIP`] can mark.
#[cfg(windows)]
const SKIPS: usize = 1 << 14;

/// By family number: its draws and dispatches are left out now
/// ([`skip_reload`]).
#[cfg(windows)]
static SKIP: [std::sync::atomic::AtomicBool; SKIPS] =
    [const { std::sync::atomic::AtomicBool::new(false) }; SKIPS];

/// Whether [`SKIP`] marks any family now.
#[cfg(windows)]
static SKIPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `VICTORY_SKIP_FAMILIES_FILE=<file>`: a measurement, not a way to play.
/// The file holds beginnings of the title's names of programs
/// (`CS_RaytracingResolve`, `MS_VS_CascadeShadows`), between commas or
/// lines. It is read again every second ([`skip_reload`]); the draws and
/// dispatches of every pipeline with a shader named so are left out while
/// it says so, and the picture misses what they make. No file, or an empty
/// one: nothing is left out.
#[cfg(windows)]
fn skip_file() -> Option<&'static std::path::Path> {
    static FILE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    FILE.get_or_init(|| {
        std::env::var_os("VICTORY_SKIP_FAMILIES_FILE")
            .filter(|v| !v.is_empty())
            .map(Into::into)
    })
    .as_deref()
}

/// With the line of each second: reads the file again and marks the
/// families it names; says so when what it asks for changes.
#[cfg(windows)]
pub(crate) fn skip_reload() {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(path) = skip_file() else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let asked: Vec<&str> = text
        .split([',', '\n', '\r'])
        .map(str::trim)
        .filter(|prefix| !prefix.is_empty())
        .collect();
    let mut marked = 0usize;
    {
        let names = FAMILIES.lock().unwrap_or_else(|e| e.into_inner());
        for (family, name) in names.iter().enumerate().take(SKIPS) {
            let skip = asked.iter().any(|prefix| name.starts_with(prefix));
            marked += usize::from(skip);
            SKIP[family].store(skip, Relaxed);
        }
    }
    SKIPPING.store(marked != 0, Relaxed);
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let now = asked.join(",");
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.as_deref() != Some(now.as_str()) {
        tracing::info!(
            target: "stats",
            families = marked,
            asked = now.as_str(),
            "skip families"
        );
        *last = Some(now);
    }
}

/// Whether any family is left out now ([`skip_reload`]).
#[cfg(windows)]
pub(crate) fn skipping() -> bool {
    SKIPPING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the draws and dispatches of the family numbered `family` are
/// left out now ([`skip_reload`]).
#[cfg(windows)]
pub(crate) fn family_skipped(family: u32) -> bool {
    SKIP.get(family as usize)
        .is_some_and(|skip| skip.load(std::sync::atomic::Ordering::Relaxed))
}

/// `VICTORY_FAMILY_COUNT=1`: the draws and dispatches recorded are counted
/// by the family of the pipeline's main program ([`family_count`]), and a
/// `family calls` line each second names the fifteen with the most
/// ([`family_line`]). A measurement: what makes a frame heavy when the
/// scene on screen does not change.
#[cfg(windows)]
pub(crate) fn family_count_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_FAMILY_COUNT").is_some_and(|v| v == "1"))
}

/// By family number: calls since the last [`family_line`].
#[cfg(windows)]
static FAMILY_CALLS: [std::sync::atomic::AtomicU64; SKIPS] =
    [const { std::sync::atomic::AtomicU64::new(0) }; SKIPS];

/// One call of a pipeline whose main program is of `family`.
#[cfg(windows)]
pub(crate) fn family_count(family: u32) {
    if let Some(n) = FAMILY_CALLS.get(family as usize) {
        n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// With the line of each second: the fifteen families with the most calls,
/// a frame, and all calls a frame.
#[cfg(windows)]
pub(crate) fn family_line(frames: f64) {
    if !family_count_on() {
        return;
    }
    let counts: Vec<(usize, u64)> = FAMILY_CALLS
        .iter()
        .enumerate()
        .map(|(i, n)| (i, n.swap(0, std::sync::atomic::Ordering::Relaxed)))
        .filter(|&(_, n)| n > 0)
        .collect();
    let all: u64 = counts.iter().map(|&(_, n)| n).sum();
    let mut top = counts;
    top.sort_by(|a, b| b.1.cmp(&a.1));
    let names = FAMILIES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let frames = frames.max(1.0);
    let listed: Vec<String> = top
        .iter()
        .take(15)
        .map(|&(i, n)| {
            format!(
                "{}={:.0}",
                names.get(i).map_or("?", String::as_str),
                n as f64 / frames
            )
        })
        .collect();
    tracing::info!(
        target: "stats",
        calls = crate::two(all as f64 / frames),
        top = listed.join(" ").as_str(),
        "family calls"
    );
}

#[cfg(windows)]
pub(crate) fn precise() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let Some(host) = crate::host::host() else {
            return false;
        };
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        let known = unsafe {
            host.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS12,
                (&raw mut options).cast(),
                size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>() as u32,
            )
        };
        known.is_ok() && options.EnhancedBarriersSupported.as_bool()
    })
}

#[cfg(windows)]
pub(crate) fn after(stages: u8) -> D3D12_GLOBAL_BARRIER {
    let mut before = 0;
    if stages & COMPUTE != 0 {
        before |= D3D12_BARRIER_SYNC_COMPUTE_SHADING.0;
    }
    if stages & DRAWS != 0 {
        before |= D3D12_BARRIER_SYNC_VERTEX_SHADING.0 | D3D12_BARRIER_SYNC_PIXEL_SHADING.0;
    }
    D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC(before),
        SyncAfter: D3D12_BARRIER_SYNC_ALL_SHADING,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    }
}

#[cfg(windows)]
pub(crate) const CLAMPED: D3D12_GLOBAL_BARRIER = D3D12_GLOBAL_BARRIER {
    SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
    SyncAfter: D3D12_BARRIER_SYNC_EXECUTE_INDIRECT,
    AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    AccessAfter: D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT,
};

#[cfg(windows)]
pub(crate) unsafe fn record(list: &ID3D12GraphicsCommandList7, barrier: &D3D12_GLOBAL_BARRIER) {
    #[cfg(feature = "diagnostics")]
    let _sample = crate::host::rtstamps::sample(|| list, "port: named barrier");
    unsafe {
        list.Barrier(&[D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: 1,
            Anonymous: D3D12_BARRIER_GROUP_0 {
                pGlobalBarriers: barrier,
            },
        }]);
    }
}

#[cfg(all(windows, feature = "diagnostics"))]
#[derive(Clone, Copy)]
pub(crate) enum Count {
    Groups,
    GroupsNothing,
    GroupsCompute,
    GroupsDraws,
    GroupsUnnamed,
    Syncs,
    ClampsAfterWait,
    ClampsAsRecorded,
}

#[cfg(all(windows, feature = "diagnostics"))]
static COUNTS: [std::sync::atomic::AtomicU64; 8] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 8];

#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn count(what: Count) {
    COUNTS[what as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn count_groups(asked: Asked, precise: bool) {
    count(Count::Groups);
    count(match (precise && asked.named(), asked.stages()) {
        (false, _) => Count::GroupsUnnamed,
        (true, 0) => Count::GroupsNothing,
        (true, COMPUTE) => Count::GroupsCompute,
        (true, _) => Count::GroupsDraws,
    });
}

#[cfg(all(windows, feature = "diagnostics"))]
#[cfg(all(windows, feature = "diagnostics"))]
static SEEN: std::sync::Mutex<Option<std::collections::HashMap<(u32, Scope), u64>>> =
    std::sync::Mutex::new(None);

#[cfg(all(windows, feature = "diagnostics"))]
fn seen(kind: u32, scope: Scope) {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_default();
    if seen.len() < 256 || seen.contains_key(&(kind, scope)) {
        *seen.entry((kind, scope)).or_default() += 1;
    }
}

#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn line(frames: f64) {
    let c = COUNTS
        .each_ref()
        .map(|c| c.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / frames);
    if c.iter().all(|&v| v == 0.0) {
        return;
    }
    tracing::info!(
        "waits per frame (precise {}): {:.0} barrier group calls of the title ({:.0} wait for nothing, {:.0} for compute, {:.0} for draws too, {:.0} for every shader), {:.0} pipeline syncs; clamp passes: {:.0} after a wait of their own, {:.0} as recorded",
        precise(),
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        c[5],
        c[6],
        c[7]
    );
    let mut seen: Vec<_> = SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default()
        .into_iter()
        .collect();
    seen.sort_by_key(|&(shape, count)| {
        (
            std::cmp::Reverse(count),
            shape.0,
            shape.1.sync_before,
            shape.1.access_before,
        )
    });
    let top: Vec<String> = seen
        .iter()
        .take(24)
        .map(|((kind, s), count)| {
            format!(
                "{:.1}x {}{:#x}/{:#x}>{:#x}/{:#x}={}",
                *count as f64 / frames,
                ["global ", "texture ", "buffer "]
                    .get(*kind as usize)
                    .copied()
                    .unwrap_or("? "),
                s.sync_before,
                s.access_before,
                s.sync_after,
                s.access_after,
                waited(*kind, *s) & (SHADERS | UNNAMED)
            )
        })
        .collect();
    tracing::info!(
        "the title's barriers per frame, sync/access before>after=stages waited for: {}",
        top.join("; ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_SHADING: u32 = 0x1000;
    const UAV: u32 = 0x10;
    const SRV: u32 = 0x80;

    fn scope(sync_before: u32, access_before: u32, sync_after: u32, access_after: u32) -> Scope {
        Scope {
            sync_before,
            sync_after,
            access_before,
            access_after,
        }
    }

    /// The shapes of the title's barriers (run thin-diag), by what else
    /// they wait for.
    #[test]
    fn a_barrier_says_what_else_it_waits_for() {
        // Stores, then reads: for the stores alone.
        let b = scope(ALL_SHADING, UAV, ALL_SHADING, SRV);
        assert_eq!(waited(BUFFER, b), SHADERS);
        // Stores, then stores.
        let b = scope(ALL_SHADING, UAV, ALL_SHADING, UAV);
        assert_eq!(waited(BUFFER, b), SHADERS | WRITERS);
        // Reads, then stores: the reads are waited for.
        let b = scope(ALL_SHADING, SRV, ALL_SHADING, UAV);
        assert_eq!(waited(BUFFER, b), SHADERS | OTHERS | WRITERS);
        // Indirect arguments read, then stores.
        let b = scope(0x800, 0x200, ALL_SHADING, UAV);
        assert_eq!(waited(BUFFER, b), COMPUTE | OTHERS | WRITERS);
        // A render target, then unordered access.
        let b = scope(0x40, 0x8, ALL_SHADING, UAV);
        assert_eq!(waited(TEXTURE, b), DRAWS | OTHERS | WRITERS);
        // Compute's stores, then compute (the title's global barrier).
        let b = scope(0x80, UAV, 0x80, UAV);
        assert_eq!(waited(GLOBAL, b), COMPUTE | WRITERS);
        // A copy before: not named.
        let b = scope(0x200, 0x400, ALL_SHADING, SRV);
        assert_eq!(waited(BUFFER, b), SHADERS | UNNAMED | OTHERS | WRITERS);
        // Reads on both sides, and nothing before: no wait.
        assert_eq!(waited(BUFFER, scope(ALL_SHADING, SRV, ALL_SHADING, SRV)), 0);
        assert_eq!(waited(BUFFER, scope(0, 0x8000_0000, ALL_SHADING, UAV)), 0);
    }

    #[test]
    fn what_a_call_asks_survives_its_word() {
        let asked = Asked(SHADERS | OTHERS | WRITERS);
        assert_eq!(Asked::from_word(asked.word()), asked);
        assert!(!asked.for_stores() && asked.before_writers());
        assert!(Asked(SHADERS).for_stores() && !Asked(SHADERS).before_writers());
        assert!(!Asked::ALL.for_stores() && Asked::ALL.before_writers() && !Asked::ALL.named());
        assert_eq!(Asked::from_word(u64::MAX), Asked::ALL);
    }

    #[test]
    fn the_quiet_mode_is_parsed() {
        assert_eq!(quiet_mode(None), Quiet::Off);
        assert_eq!(quiet_mode(Some("0")), Quiet::Off);
        assert_eq!(quiet_mode(Some("count")), Quiet::Count);
        assert_eq!(quiet_mode(Some("idle")), Quiet::Idle);
        assert_eq!(quiet_mode(Some("read")), Quiet::Readers);
        assert_eq!(quiet_mode(Some(" 1 ")), Quiet::Stores);
        assert_eq!(quiet_mode(Some("yes")), Quiet::Off);
    }

    #[test]
    fn counting_records_every_wait_as_asked() {
        let mut u = Unwaited::default();
        assert_eq!(u.wait(Asked(SHADERS), false, Quiet::Count), (Class::Idle, SHADERS, 0));
        assert_eq!(u.wait(Asked(COMPUTE), true, Quiet::Count), (Class::Idle, SHADERS, 0));
        u.worked(DRAWS, false);
        let w = u.wait(Asked(SHADERS | WRITERS), false, Quiet::Count);
        assert_eq!(w, (Class::BeforeWriters, SHADERS, DRAWS));
    }

    #[test]
    fn a_wait_is_idle_when_nothing_of_its_stages_ran() {
        let mut u = Unwaited::ALL;
        // The list's first wait is kept, for the stages it asks for.
        assert_eq!(u.wait(Asked(COMPUTE), false, Quiet::Idle), (Class::Needed, COMPUTE, COMPUTE));
        // Again with nothing between: left out.
        assert_eq!(u.wait(Asked(COMPUTE), false, Quiet::Idle), (Class::Idle, 0, 0));
        // The draws before the list's first wait for them are still waited for.
        assert_eq!(u.wait(Asked(SHADERS), false, Quiet::Idle), (Class::Needed, DRAWS, DRAWS));
        assert_eq!(u.wait(Asked(SHADERS), false, Quiet::Idle), (Class::Idle, 0, 0));
        // A draw that stores nothing is waited for all the same.
        u.worked(DRAWS, false);
        let w = u.wait(Asked(SHADERS), false, Quiet::Idle);
        assert_eq!(w, (Class::BeforeReaders, DRAWS, DRAWS));
        // A wait that is whole or nothing.
        u.worked(COMPUTE, true);
        assert_eq!(u.wait(Asked::ALL, true, Quiet::Idle), (Class::Needed, SHADERS, COMPUTE));
        assert_eq!(u.wait(Asked::ALL, true, Quiet::Idle), (Class::Idle, 0, 0));
    }

    #[test]
    fn a_wait_for_stores_is_left_out_when_nothing_stored() {
        let stores_then_reads = Asked(SHADERS);
        let stores_then_writes = Asked(SHADERS | WRITERS);
        let reads_then_writes = Asked(SHADERS | OTHERS | WRITERS);
        for (mode, reads, writes) in [
            (Quiet::Idle, DRAWS, DRAWS),
            (Quiet::Readers, 0, DRAWS),
            (Quiet::Stores, 0, 0),
        ] {
            let drew = |stores: bool| {
                let mut u = Unwaited::default();
                u.worked(DRAWS, stores);
                u
            };
            let w = drew(false).wait(stores_then_reads, false, mode);
            assert_eq!(w, (Class::BeforeReaders, reads, DRAWS), "{mode:?}");
            let w = drew(false).wait(stores_then_writes, false, mode);
            assert_eq!(w, (Class::BeforeWriters, writes, DRAWS), "{mode:?}");
            // Earlier reads before a later write are always waited for.
            let w = drew(false).wait(reads_then_writes, false, mode);
            assert_eq!(w, (Class::Others, DRAWS, DRAWS), "{mode:?}");
            // And so is a draw that stores.
            let w = drew(true).wait(stores_then_reads, false, mode);
            assert_eq!(w, (Class::Needed, DRAWS, DRAWS), "{mode:?}");
        }
    }

    #[test]
    fn a_wait_left_out_for_stores_leaves_the_draws_unwaited() {
        let mut u = Unwaited::default();
        u.worked(DRAWS, false);
        u.worked(COMPUTE, true);
        // Recorded for compute alone: no draw stored.
        let w = u.wait(Asked(SHADERS | WRITERS), false, Quiet::Stores);
        assert_eq!(w, (Class::Needed, COMPUTE, SHADERS));
        // The draws are still there for a wait that orders their reads.
        let reads = Asked(SHADERS | OTHERS | WRITERS);
        assert_eq!(u.wait(reads, false, Quiet::Stores), (Class::Others, DRAWS, DRAWS));
        assert_eq!(u.wait(reads, false, Quiet::Stores), (Class::Idle, 0, 0));
    }
}
