//! `VICTORY_SLOT_USE=1` (a diagnostic, off by default): the card says which
//! view heap slots the title's programs pick textures from, and in which
//! frame. Each such program has the root UAV `u<SLOT_USE>`
//! (`victory_shader::emit::SLOT_USE`), a buffer of ours: dword 0 holds the
//! frame number (plus one) written here on a list's prelude once a frame, and
//! a program that picks the texture at slot `s` stores dword 0 into dword
//! `1 + s`. Every other frame the buffer is copied back; a thread of its own
//! reads each copy once its submission has run, and the slots whose dword
//! changed since the copy before are uses in the frame they hold
//! (`crate::ahead_work::used_many`). Only `stats: ahead_work` reads them.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use victory_shader::emit::{SLOT_USE_BYTES, SLOT_USE_COUNT};
use windows::Win32::Graphics::Direct3D12::*;

use crate::host::{HostList, host, transition};

/// Frame numbers kept in the upload buffer the prelude copies from.
const RING: u64 = 64;
/// Copies back in flight at most.
const BACKS: usize = 3;
/// Frames between copies back.
const EVERY: u64 = 2;

struct Use {
    buffer: ID3D12Resource,
    gpu: u64,
    upload: ID3D12Resource,
    frames: *mut u32,
    backs: Vec<ID3D12Resource>,
}

// SAFETY: the mapping is written only by the thread that records preludes
// (one at a time, `LAST`), and the resources are COM objects shared as D3D12
// allows.
unsafe impl Send for Use {}
unsafe impl Sync for Use {}

/// Copies back waiting for their submission: (which, submission, frame).
static PENDING: Mutex<Vec<(usize, u64, u64)>> = Mutex::new(Vec::new());
static BUSY: [AtomicBool; BACKS] = [const { AtomicBool::new(false) }; BACKS];
static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
/// Copies back read, and slots found used, since the last line.
pub(crate) static READ: AtomicU64 = AtomicU64::new(0);
pub(crate) static FOUND: AtomicU64 = AtomicU64::new(0);

pub(crate) fn on() -> bool {
    victory_shader::emit::slot_use()
}

fn get() -> Option<&'static Use> {
    static USE: OnceLock<Option<Use>> = OnceLock::new();
    USE.get_or_init(|| {
        if !on() {
            return None;
        }
        let made = make();
        match &made {
            Some(_) => tracing::info!(
                bytes = SLOT_USE_BYTES,
                "slot use: programs note the view heap slots of the textures they pick (VICTORY_SLOT_USE)"
            ),
            None => tracing::warn!("slot use: no buffer; programs that note slots are not drawn"),
        }
        made
    })
    .as_ref()
}

fn make() -> Option<Use> {
    let host = host()?;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: u64::from(SLOT_USE_BYTES),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a zeroed buffer.
    unsafe {
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)
            .ok()?;
    }
    let buffer = buffer?;
    crate::host::name(&buffer, || "slot use: frames of the slots programs picked".into());
    let (upload, frames) = host.upload_buffer(RING * 4)?;
    let backs = (0..BACKS)
        .map(|_| host.read_back_buffer(u64::from(SLOT_USE_BYTES)))
        .collect::<Option<Vec<_>>>()?;
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    std::thread::Builder::new()
        .name("victory-slot-use".into())
        .spawn(read_backs)
        .ok()?;
    Some(Use { buffer, gpu, upload, frames: frames.cast(), backs })
}

/// The address to bind as the root UAV `u<SLOT_USE>`.
pub(crate) fn gpu() -> Option<u64> {
    get().map(|u| u.gpu)
}

/// Whether a prelude now has the frame to write (once a frame).
pub(crate) fn due() -> bool {
    on() && LAST.load(Relaxed) != crate::frame::current()
}

/// On a list's prelude: the frame number into dword 0, and every
/// [`EVERY`] frames a copy back of the whole buffer.
pub(crate) fn record(host_list: &HostList, list: &ID3D12GraphicsCommandList) {
    let frame = crate::frame::current();
    if !on() || LAST.swap(frame, Relaxed) == frame {
        return;
    }
    let Some(u) = get() else { return };
    let at = frame % RING;
    // SAFETY: inside the upload mapping; an entry the card reads at most
    // RING frames later is not rewritten before then.
    unsafe { u.frames.add(at as usize).write_volatile((frame + 1) as u32) };
    let back = frame
        .is_multiple_of(EVERY)
        .then(|| (0..BACKS).find(|&i| !BUSY[i].swap(true, Relaxed)))
        .flatten();
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let dest = D3D12_RESOURCE_STATE_COPY_DEST;
    let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list; the buffers live as long as the process.
    unsafe {
        list.ResourceBarrier(&[transition(&u.buffer, uav, dest)]);
        list.CopyBufferRegion(&u.buffer, 0, &u.upload, at * 4, 4);
        match back {
            Some(i) => {
                list.ResourceBarrier(&[transition(&u.buffer, dest, source)]);
                list.CopyBufferRegion(&u.backs[i], 0, &u.buffer, 0, u64::from(SLOT_USE_BYTES));
                list.ResourceBarrier(&[transition(&u.buffer, source, uav)]);
            }
            None => list.ResourceBarrier(&[transition(&u.buffer, dest, uav)]),
        }
    }
    host_list.keep(&u.buffer);
    if let Some(i) = back {
        host_list.keep(&u.backs[i]);
        // This list's submission has begun: read once that many have run.
        let after = crate::host::submissions().0;
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((i, after, frame));
    }
}

/// The uses a copy back shows against the one before: slots whose dword
/// changed, each with the frame it holds (dword values are frame + 1).
fn changed(now: &[u32], before: &[u32], out: &mut Vec<(u32, u64)>) {
    for (slot, (&n, &b)) in now.iter().zip(before).enumerate() {
        if n != b && n != 0 {
            out.push((slot as u32, u64::from(n) - 1));
        }
    }
}

/// The frame a dword holds back to the 64-bit frame near `frame` (dwords
/// keep 32 bits).
fn widen(value: u64, frame: u64) -> u64 {
    let high = frame & !0xFFFF_FFFF;
    let v = high | (value & 0xFFFF_FFFF);
    if v > frame + (1 << 31) { v.saturating_sub(1 << 32) } else { v }
}

fn read_backs() {
    let words = SLOT_USE_COUNT as usize;
    let mut before = vec![0u32; words];
    let mut uses = Vec::new();
    let mut keyed = Vec::new();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(3));
        let finished = crate::host::submissions().1;
        let ready: Vec<(usize, u64, u64)> = {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            let (ready, wait) = pending.drain(..).partition(|&(_, after, _)| after <= finished);
            *pending = wait;
            ready
        };
        let Some(u) = get() else { return };
        for (i, _, frame) in ready {
            let mut data = std::ptr::null_mut();
            let range = D3D12_RANGE { Begin: 0, End: SLOT_USE_BYTES as usize };
            // SAFETY: a read-back buffer whose copy has run; read whole, then unmapped.
            let mapped = unsafe { u.backs[i].Map(0, Some(&range), Some(&mut data)) }.is_ok() && !data.is_null();
            if mapped {
                // SAFETY: the mapping holds SLOT_USE_BYTES: dword 0, then the slots.
                let now = unsafe { std::slice::from_raw_parts(data.cast::<u32>().add(1), words) };
                uses.clear();
                changed(now, &before, &mut uses);
                before.copy_from_slice(now);
                // SAFETY: as mapped above; nothing written.
                unsafe { u.backs[i].Unmap(0, Some(&D3D12_RANGE::default())) };
                READ.fetch_add(1, Relaxed);
                FOUND.fetch_add(uses.len() as u64, Relaxed);
                // Told by texture: the slot's view in the heap of views by
                // record (which programs read), to what it shows.
                let defer = crate::defer_views::any_waiting();
                if (crate::ahead_work::on() || defer) && victory_shader::emit::records() != 0 {
                    let host = crate::records::canon().host;
                    keyed.clear();
                    keyed.extend(uses.iter().filter_map(|&(slot, f)| {
                        Some((host.texture_key_at(slot)?, widen(f, frame)))
                    }));
                    crate::ahead_work::used_many(&keyed);
                    if defer {
                        crate::defer_views::used_many(&keyed);
                    }
                }
            }
            BUSY[i].store(false, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{changed, widen};

    #[test]
    fn a_use_is_a_dword_that_changed() {
        let before = [0, 5, 7, 9];
        let now = [3, 5, 8, 0];
        let mut out = Vec::new();
        changed(&now, &before, &mut out);
        assert_eq!(out, vec![(0, 2), (2, 7)], "unchanged and zero dwords are no use");
    }

    #[test]
    fn frames_keep_their_high_bits() {
        assert_eq!(widen(100, 120), 100);
        let f = (3u64 << 32) + 10;
        assert_eq!(widen(5, f), (3u64 << 32) + 5);
        assert_eq!(widen(0xFFFF_FFF0, f), (2u64 << 32) + 0xFFFF_FFF0, "a frame just before the wrap");
    }
}
