//! `VICTORY_NO_RELOOK_WATCHED` (off by default): a texture picked by index
//! whose memory is sealed when it is read for a whole upload (every view of
//! its pages guarded and clean, `crate::inplace::texture_stamp`) is not
//! looked at again 4, 16, 56, ... frames later (`crate::draw`
//! `RECHECK_FRAMES`). Every way its bytes change from then on is told and
//! makes its slot due: a write of the title's faults on a guard, the
//! kernel's and DirectStorage's writes are announced, so are mappings and the
//! card's landed writes, and with the switch so is any guard given back
//! (`crate::watch` `unguard`). An audit look after `AUDIT_FRAMES` frames,
//! then every 400, stands for the rest; a texture found changed with nothing
//! told is looked at as before from then on. `verify`: sealed and marked,
//! but looked at as before, the looks that find a marked slot changed with
//! nothing told counted (`sealed_untold`) and warned of. A number of two or
//! more: the first audit after that many frames.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use crate::descriptor::host::HostHeap;
use crate::object::This;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    Verify,
    /// The first audit after this many frames.
    On(u64),
}

fn parse(v: Option<&str>) -> Mode {
    match v.map(str::trim) {
        None | Some("" | "0") => Mode::Off,
        Some("verify") => Mode::Verify,
        Some(n) => match n.parse::<u64>() {
            Ok(n) if n >= 2 => Mode::On(n),
            _ => Mode::On(crate::texture::AUDIT_FRAMES),
        },
    }
}

pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse(std::env::var("VICTORY_NO_RELOOK_WATCHED").ok().as_deref());
        if mode != Mode::Off {
            tracing::info!(
                ?mode,
                "VICTORY_NO_RELOOK_WATCHED: textures picked by index whose memory is sealed when read are audited, not looked at again"
            );
        }
        mode
    })
}

pub(crate) fn on() -> bool {
    mode() != Mode::Off
}

/// Frames between the audits after the first: the last of the looks after
/// a whole upload (`crate::draw` `RECHECK_FRAMES`).
const AUDIT_AGAIN: u64 = 400;
/// The first look after a whole upload (`RECHECK_FRAMES[0]`).
const LOOK_SOON: u64 = 4;

/// Since the last stats line: whole uploads sealed, and not; looks at
/// sealed slots; audit looks; looks that found a sealed slot changed with
/// nothing told; microseconds sealing.
pub(crate) const SEALED: usize = 0;
pub(crate) const OPEN: usize = 1;
pub(crate) const LOOKED_SEALED: usize = 2;
pub(crate) const AUDITS: usize = 3;
pub(crate) const UNTOLD: usize = 4;
pub(crate) const SEAL_US: usize = 5;
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

pub(crate) fn take() -> [u64; 6] {
    std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed))
}

/// Addresses of textures a look found changed with nothing told: looked at
/// as before for the rest of the run.
static UNTOLD_AT: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

fn is_untold(at: u64) -> bool {
    UNTOLD_AT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.contains(&at))
}

/// Seals `resource`'s memory from level `first` on before it is read (see
/// [`seal`]).
pub(crate) fn seal_texture(resource: This, first: u32) -> Option<u64> {
    if !on() {
        return None;
    }
    let (at, len) = crate::texture::title_span(resource, first)?;
    seal(at, len)
}

/// Notes the pages of `[at, at + len)` (a write of them is told from now
/// on, `crate::inplace::texture_write`), guards every view of them
/// (`crate::inplace::follow_texture`), and says whether that holds for all
/// of it: its version then. Not for memory that is not the title's views
/// (no guards: the kernel's write watch there, looked at as before), pages
/// in very many views, blocks that could not be guarded, nor a texture a
/// look found changed with nothing told.
pub(crate) fn seal(at: u64, len: u64) -> Option<u64> {
    if !on() || len == 0 || is_untold(at) {
        return None;
    }
    let began = crate::clock::Instant::now();
    let (start, end) = (at as usize, at.saturating_add(len) as usize);
    // The pages noted before the guards are set: a write that faults on
    // one is told.
    let sealed = crate::inplace::texture_stamp(start, end).and_then(|_| {
        crate::inplace::follow_texture(start, end, true);
        crate::inplace::texture_stamp(start, end)
    });
    COUNTS[SEAL_US].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    match sealed {
        Some((version, true)) => Some(version),
        _ => None,
    }
}

/// Whether `[at, at + len)` is still sealed (nothing opened it since).
pub(crate) fn still_sealed(at: u64, len: u64) -> bool {
    matches!(
        crate::inplace::texture_stamp(at as usize, at.saturating_add(len) as usize),
        Some((_, true))
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Looked at again as before (`RECHECK_FRAMES`).
    AsBefore,
    /// An audit after this many frames.
    Audit(u64),
}

/// What follows a whole upload: `sealed`, the memory was sealed before it
/// was read and still is; `blank`, it read all zeros (looked at as before,
/// `BLANK_RECHECK_FRAMES`); `again_in`, the first look as the pass has it (1:
/// a look just found it changed with nothing told).
pub(crate) fn plan(mode: Mode, sealed: bool, blank: bool, again_in: u64) -> Plan {
    match mode {
        Mode::On(first) if sealed && !blank && again_in > 1 => Plan::Audit(first),
        _ => Plan::AsBefore,
    }
}

/// After a whole upload of slot `index` (or a comparison that found its
/// host copy holding the bytes) from memory `at` with fingerprint `print`:
/// looked at again as before, or audited (see [`plan`]). `sealed`: what
/// [`seal_texture`] said before the read.
#[allow(clippy::too_many_arguments)]
pub(crate) fn after_upload(
    host: &HostHeap,
    index: u32,
    write: u64,
    frame: u64,
    again_in: u64,
    at: (u64, u64),
    print: u64,
    blank: bool,
    watch: Option<u64>,
    sealed: Option<u64>,
) {
    let mode = mode();
    if mode == Mode::Off {
        host.texture_slot_recheck(index, write, frame + again_in, at, print, 0, frame, watch);
        return;
    }
    let sealed = sealed.is_some() && still_sealed(at.0, at.1) && !is_untold(at.0);
    COUNTS[if sealed { SEALED } else { OPEN }].fetch_add(1, Relaxed);
    match plan(mode, sealed, blank, again_in) {
        Plan::Audit(first) => host.texture_slot_audit(
            index,
            write,
            frame + first + u64::from(index % 31),
            at,
            print,
            frame,
        ),
        Plan::AsBefore => {
            host.texture_slot_recheck(index, write, frame + again_in, at, print, 0, frame, watch);
            host.texture_slot_seal(index, write, sealed, false);
        }
    }
}

/// A look at slot `index`: `sealed`, its last upload was; `audit`, this is
/// an audit look.
pub(crate) fn looked(sealed: bool, audit: bool) {
    if sealed {
        COUNTS[LOOKED_SEALED].fetch_add(1, Relaxed);
    }
    if audit {
        COUNTS[AUDITS].fetch_add(1, Relaxed);
    }
}

/// An audit found slot `index` as it was: audited again in
/// [`AUDIT_AGAIN`] frames while its memory stays sealed, else looked at as
/// before.
#[allow(clippy::too_many_arguments)]
pub(crate) fn audit_again(
    host: &HostHeap,
    index: u32,
    write: u64,
    frame: u64,
    at: (u64, u64),
    print: u64,
    uploaded: u64,
) {
    if still_sealed(at.0, at.1) && !is_untold(at.0) {
        host.texture_slot_audit(
            index,
            write,
            frame + AUDIT_AGAIN + u64::from(index % 31),
            at,
            print,
            uploaded,
        );
    } else {
        host.texture_slot_recheck(index, write, frame + LOOK_SOON, at, print, 0, uploaded, None);
        host.texture_slot_seal(index, write, false, false);
    }
}

/// A look found sealed slot `index`'s texture at `at` changed with nothing
/// told: the seal missed a way it changes. Looked at as before from now on.
pub(crate) fn untold(at: u64, index: u32, audit: bool) {
    UNTOLD_AT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert(at);
    COUNTS[UNTOLD].fetch_add(1, Relaxed);
    // (`COUNTS` is taken every second; the warning counts since the start.)
    static SINCE_START: AtomicU64 = AtomicU64::new(0);
    let all = SINCE_START.fetch_add(1, Relaxed) + 1;
    if all.is_power_of_two() {
        tracing::warn!(
            slot = index,
            at = format_args!("{at:#x}"),
            audit,
            so_far = all,
            "VICTORY_NO_RELOOK_WATCHED: a look found a sealed texture changed with nothing told; it is looked at as before from now on"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{parse, plan, Mode, Plan};

    #[test]
    fn the_switch_is_off_unless_set() {
        assert_eq!(parse(None), Mode::Off);
        assert_eq!(parse(Some("")), Mode::Off);
        assert_eq!(parse(Some("0")), Mode::Off);
        assert_eq!(parse(Some("verify")), Mode::Verify);
        assert_eq!(parse(Some("1")), Mode::On(crate::texture::AUDIT_FRAMES));
        assert_eq!(parse(Some("yes")), Mode::On(crate::texture::AUDIT_FRAMES));
        assert_eq!(parse(Some("4")), Mode::On(4));
    }

    #[test]
    fn only_a_sealed_filled_texture_nothing_caught_changing_is_audited() {
        let on = Mode::On(120);
        assert_eq!(plan(on, true, false, 4), Plan::Audit(120));
        assert_eq!(plan(on, false, false, 4), Plan::AsBefore);
        assert_eq!(plan(on, true, true, 4), Plan::AsBefore);
        assert_eq!(plan(on, true, false, 1), Plan::AsBefore);
        assert_eq!(plan(Mode::Verify, true, false, 4), Plan::AsBefore);
        assert_eq!(plan(Mode::Off, true, false, 4), Plan::AsBefore);
    }
}
