//! Title memory on the card, read by a copy the card makes ([`read`]).
//!
//! The processor reads the card's memory through the BAR at about 100 MB/s
//! at best (`crate::safecopy::calibrate`, an RX 7900 XTX with an i7-13700K:
//! 87-103 MB/s, against 14-22 GB/s from the PC's memory). A copy of the
//! card's own, from the mirror that shows it title memory
//! (`crate::um::mirror_at`) into a read-back buffer of ours, moves the same
//! bytes at the bus's speed, and the processor reads them from there.
//!
//! What reads it: texture refreshes and copies of buffers (`crate::host::read`),
//! of pages the card asked for and the page residency took up. Run
//! play-1201-1751 still read 4.9 GB of title memory on the card by the
//! processor after its pages were taken down again once read: they went up
//! again, 45,761 moves up and 37,894 down in fifteen minutes, and the frames
//! that read 20-60 MB of it took 100-370 ms.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

/// Reads shorter than this are the processor's. A copy sent and waited for
/// took 0.05 ms however short (RX 7900 XTX, `tests`), what 8 KiB read
/// through the BAR take; at 32 KiB the processor took 0.3 ms, at 4 MiB 89 ms
/// against the copy's 0.7. (With room for the card being busier in play.)
pub(crate) const LEAST: usize = 32 << 10;

/// KiB a read must have to go by a copy of the card's own while the card has
/// lists of ours queued ([`crate::host::card_idle`] says it has not):
/// `VICTORY_CARD_PULL_BUSY_KB`, 1024 unless set. A copy sent to a busy card
/// comes back late: with title memory on the card whole (`VICTORY_PAGES=0`,
/// 3 GB of it) the copies read 16 MiB in ten seconds of play and the reading
/// threads waited 4.3 s for them, 15-29 ms a frame of the submitting thread
/// (run r3-pages0, RX 7700 XT; 52 MiB took 0.5 s while the title loaded),
/// where the processor reads that much through the BAR in under a
/// millisecond a frame. Why the copy is late there is not known (its queue
/// is not the lists'). 32 or less: every read of [`LEAST`] or more goes by a
/// copy, as before.
const BUSY_LEAST_KIB: usize = 1024;

fn parse_busy_kib(value: Option<&str>) -> usize {
    value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(BUSY_LEAST_KIB)
}

/// [`BUSY_LEAST_KIB`] or what `VICTORY_CARD_PULL_BUSY_KB` asks, in bytes.
fn busy_least() -> usize {
    static BYTES: OnceLock<usize> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let kib = parse_busy_kib(std::env::var("VICTORY_CARD_PULL_BUSY_KB").ok().as_deref());
        tracing::info!(
            kib,
            "title memory on the card: while lists of ours are queued there, the card's own copies read only this many KiB or more at a time and the processor the rest (VICTORY_CARD_PULL_BUSY_KB)"
        );
        kib.saturating_mul(1024)
    })
}

/// Bytes one copy moves at most: each reading thread's read-back buffer.
const PIECE: usize = 4 << 20;

/// Milliseconds a copy may take unless `VICTORY_CARD_PULL_WAIT_MS` says
/// otherwise; one that takes longer turns the card's copies off for the
/// run (its thread's buffer is never used again).
const LONGEST_MS: u32 = 2000;

/// `VICTORY_CARD_PULL_WAIT_MS` as milliseconds, 10 to 10000; [`LONGEST_MS`]
/// when unset or not a number.
fn parse_wait_ms(value: Option<&str>) -> u32 {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map_or(LONGEST_MS, |ms| ms.clamp(10, 10_000))
}

/// How long a copy is waited for ([`parse_wait_ms`]). Read once.
fn longest_ms() -> u32 {
    static MS: OnceLock<u32> = OnceLock::new();
    *MS.get_or_init(|| {
        let ms = parse_wait_ms(std::env::var("VICTORY_CARD_PULL_WAIT_MS").ok().as_deref());
        if ms != LONGEST_MS {
            tracing::info!(
                ms,
                "title memory on the card: a copy of the card's own is waited for this long at most (VICTORY_CARD_PULL_WAIT_MS)"
            );
        }
        ms
    })
}

/// Turned on by a copy that did not end in time.
static OFF: AtomicBool = AtomicBool::new(false);

/// Since the start: bytes read by copies of the card, and their
/// microseconds, waits included.
pub(crate) static PULLED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Since the last second's line (`stats: second`): copies of the card's
/// waited for, their microseconds and bytes, and reads turned down as the
/// card was busy ([`busy_least`]).
static SECOND: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Since the last second's line: reads of the card's memory by the
/// processor (`crate::host::read`), their microseconds and bytes.
static BY_PROCESSOR: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A read of `len` bytes of the card's memory by the processor took `took`.
pub(crate) fn by_processor(len: usize, took: std::time::Duration) {
    BY_PROCESSOR[0].fetch_add(1, Ordering::Relaxed);
    BY_PROCESSOR[1].fetch_add(took.as_micros() as u64, Ordering::Relaxed);
    BY_PROCESSOR[2].fetch_add(len as u64, Ordering::Relaxed);
}

/// [`SECOND`] and [`BY_PROCESSOR`], taken (they start again at 0).
pub(crate) fn second() -> ([u64; 4], [u64; 3]) {
    (
        [0, 1, 2, 3].map(|i| SECOND[i].swap(0, Ordering::Relaxed)),
        [0, 1, 2].map(|i| BY_PROCESSOR[i].swap(0, Ordering::Relaxed)),
    )
}

/// Whether reads of the card's memory go by its copies (`VICTORY_CARD_PULL=0`:
/// by the processor, as before).
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_CARD_PULL").is_none_or(|v| v != "0"))
        && !OFF.load(Ordering::Relaxed)
}

/// A copy queue of our own, beside the host's: a copy waits for nothing the
/// host's lists do, as a read of the processor would not.
struct Queue {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    /// The last value signalled on `fence`: held while a copy is sent, so the
    /// values go up in the order the copies are.
    sent: Mutex<u64>,
}

// SAFETY: D3D12 queues and fences are free-threaded.
unsafe impl Send for Queue {}
// SAFETY: as above.
unsafe impl Sync for Queue {}

fn queue(device: &ID3D12Device) -> Option<&'static Queue> {
    static QUEUE: OnceLock<Option<Queue>> = OnceLock::new();
    QUEUE
        .get_or_init(|| {
            // SAFETY: plain object creation.
            let made = unsafe {
                (|| -> windows::core::Result<Queue> {
                    let queue: ID3D12CommandQueue =
                        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                            Type: D3D12_COMMAND_LIST_TYPE_COPY,
                            ..Default::default()
                        })?;
                    let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
                    Ok(Queue {
                        queue,
                        fence,
                        sent: Mutex::new(0),
                    })
                })()
            };
            match made {
                Ok(queue) => {
                    crate::host::name(&queue.queue, || "title memory on the card, read back".into());
                    tracing::info!(
                        "title memory on the card is read by copies of the card's own, {} KiB or more at a time",
                        LEAST >> 10
                    );
                    Some(queue)
                }
                Err(e) => {
                    tracing::warn!(error = %e, "no copy queue: title memory on the card is read by the processor");
                    None
                }
            }
        })
        .as_ref()
}

/// A reading thread's list, read-back buffer and event.
struct Reader {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    buffer: ID3D12Resource,
    /// The buffer's mapping, [`PIECE`] bytes.
    data: *const u8,
    event: HANDLE,
}

impl Reader {
    fn new(host: &crate::host::Host) -> Option<Reader> {
        let buffer = host.read_back_buffer(PIECE as u64)?;
        crate::host::name(&buffer, || {
            "title memory on the card, read back (a thread's)".into()
        });
        // SAFETY: plain object creation; the read-back buffer stays mapped
        // for as long as it lives.
        let made = unsafe {
            (|| -> windows::core::Result<Reader> {
                let allocator: ID3D12CommandAllocator = host
                    .device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
                let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(
                    0,
                    D3D12_COMMAND_LIST_TYPE_COPY,
                    &allocator,
                    None,
                )?;
                list.Close()?;
                let mut data = std::ptr::null_mut();
                buffer.Map(0, None, Some(&mut data))?;
                let event = CreateEventW(None, false, false, None)?;
                Ok(Reader {
                    allocator,
                    list,
                    buffer: buffer.clone(),
                    data: data.cast_const().cast(),
                    event,
                })
            })()
        };
        match made {
            Ok(reader) if !reader.data.is_null() => Some(reader),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "no list to read title memory on the card back with");
                None
            }
        }
    }

    /// Copies `n` bytes of `mirror` from `offset` into the buffer and waits
    /// for it. `Err(true)`: the copy was sent and did not end in time.
    fn copy(
        &self,
        queue: &Queue,
        mirror: &ID3D12Resource,
        offset: u64,
        n: usize,
    ) -> Result<(), bool> {
        // SAFETY: an allocator and a list of this thread's alone, whose last
        // copy has ended (each is waited for); live resources; a fence and an
        // event of ours.
        unsafe {
            self.allocator.Reset().map_err(|_| false)?;
            self.list.Reset(&self.allocator, None).map_err(|_| false)?;
            self.list
                .CopyBufferRegion(&self.buffer, 0, mirror, offset, n as u64);
            self.list.Close().map_err(|_| false)?;
            let list: ID3D12CommandList = self.list.cast().map_err(|_| false)?;
            let value = {
                let mut sent = queue.sent.lock().unwrap_or_else(|e| e.into_inner());
                queue.queue.ExecuteCommandLists(&[Some(list)]);
                *sent += 1;
                // (Sent without its signal it may still run: as late.)
                queue.queue.Signal(&queue.fence, *sent).map_err(|_| true)?;
                *sent
            };
            if queue.fence.GetCompletedValue() < value {
                queue
                    .fence
                    .SetEventOnCompletion(value, self.event)
                    .map_err(|_| true)?;
                if WaitForSingleObject(self.event, longest_ms()) != WAIT_OBJECT_0 {
                    return Err(true);
                }
            }
        }
        Ok(())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: our own event.
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}

thread_local! {
    static READER: RefCell<Option<Reader>> = const { RefCell::new(None) };
}

/// Copies `len` bytes of title memory at `src` (on the card, at least in
/// part) into `dst` by copies the card makes, [`PIECE`] bytes at a time.
/// False if it cannot: shorter than [`LEAST`], a part the card is not shown
/// (`crate::um::mirror_at`), no copy queue, a copy that failed or did not end
/// in time. Then `dst` holds nothing to go by, and the caller reads it.
///
/// What it reads is what the card's memory holds when the copy runs, as a
/// read of the processor's reads what it holds then: lists of the host's
/// still running may write it meanwhile either way.
pub(crate) fn read(src: usize, dst: *mut u8, len: usize) -> bool {
    if len < LEAST || !on() {
        return false;
    }
    if len < busy_least() && !crate::host::card_idle() {
        SECOND[3].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let Some(host) = crate::host::made_host() else {
        return false;
    };
    let Some(queue) = queue(&host.device) else {
        return false;
    };
    let started = crate::clock::Instant::now();
    let read = READER.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            *cell = Reader::new(host);
            if cell.is_none() {
                OFF.store(true, Ordering::Relaxed);
                return false;
            }
        }
        let outcome = cell
            .as_ref()
            .map_or(Err(false), |reader| pieces(reader, queue, src, dst, len));
        if outcome == Err(true) {
            // The card may still write this thread's buffer: it is not used,
            // nor freed, again.
            OFF.store(true, Ordering::Relaxed);
            std::mem::forget(cell.take());
            tracing::warn!(
                ms = longest_ms(),
                "a copy of title memory on the card did not end in time: the processor reads it from now on"
            );
        }
        outcome.is_ok()
    });
    if !read {
        return false;
    }
    let us = started.elapsed().as_micros() as u64;
    PULLED[0].fetch_add(len as u64, Ordering::Relaxed);
    PULLED[1].fetch_add(us, Ordering::Relaxed);
    SECOND[0].fetch_add(1, Ordering::Relaxed);
    SECOND[1].fetch_add(us, Ordering::Relaxed);
    SECOND[2].fetch_add(len as u64, Ordering::Relaxed);
    true
}

/// [`read`]'s copies, one [`PIECE`] at a time, each into `dst` once it ended.
/// `Err(true)`: one was sent and did not end in time.
fn pieces(
    reader: &Reader,
    queue: &Queue,
    src: usize,
    dst: *mut u8,
    len: usize,
) -> Result<(), bool> {
    let mut at = 0;
    while at < len {
        let n = (len - at).min(PIECE);
        let (mirror, offset) = crate::um::mirror_at((src + at) as u64, n as u64).ok_or(false)?;
        reader.copy(queue, &mirror, offset, n)?;
        // SAFETY: `n` bytes of the mapped buffer the copy just filled, into
        // the caller's `len` bytes.
        unsafe { std::ptr::copy_nonoverlapping(reader.data, dst.add(at), n) };
        at += n;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_least_is_parsed() {
        assert_eq!(parse_busy_kib(None), 1024);
        assert_eq!(parse_busy_kib(Some("32")), 32);
        assert_eq!(parse_busy_kib(Some(" 4096 ")), 4096);
        assert_eq!(parse_busy_kib(Some("0")), 0);
        assert_eq!(parse_busy_kib(Some("x")), 1024);
    }

    #[test]
    fn wait_ms_is_parsed() {
        assert_eq!(parse_wait_ms(None), 2000);
        assert_eq!(parse_wait_ms(Some("150")), 150);
        assert_eq!(parse_wait_ms(Some(" 50 ")), 50);
        assert_eq!(parse_wait_ms(Some("1")), 10);
        assert_eq!(parse_wait_ms(Some("999999")), 10_000);
        assert_eq!(parse_wait_ms(Some("x")), 2000);
    }

    /// Title memory on the card read back by the card's copies holds what was
    /// written there, at lengths that cut and do not cut [`PIECE`], and how
    /// long that takes beside the processor's reads (ignored: it needs the
    /// card and the RADV that setup.sh builds; `--ignored --nocapture`).
    #[test]
    #[ignore]
    fn reads_title_memory_on_the_card_back() {
        const BYTES: usize = 3 * PIECE + 12345;
        let Some(at) = crate::um::own(BYTES, true) else {
            println!("no title memory on the card here");
            return;
        };
        assert!(crate::um::touches_card(at, BYTES));
        let pattern: Vec<u8> = (0..BYTES).map(|i| (i * 31 + i / 4099) as u8).collect();
        // SAFETY: our own title memory, `BYTES` long.
        unsafe { std::ptr::copy_nonoverlapping(pattern.as_ptr(), at as *mut u8, BYTES) };
        let _ = crate::host::host();
        // (The first makes the queue and this thread's buffer.)
        assert!(read(at, vec![0u8; LEAST].as_mut_ptr(), LEAST));
        for (from, len) in [
            (0, LEAST),
            (64, 4 * LEAST),
            (128, 16 * LEAST),
            (17, PIECE),
            (4096, 2 * PIECE + 999),
            (0, BYTES),
        ] {
            let mut got = vec![0u8; len];
            let started = crate::clock::Instant::now();
            assert!(
                read(at + from, got.as_mut_ptr(), len),
                "read back {len} bytes"
            );
            let card = started.elapsed();
            assert!(got == pattern[from..from + len], "{len} bytes from {from}");
            let started = crate::clock::Instant::now();
            // SAFETY: as above.
            assert!(unsafe {
                crate::safecopy::read_wc(got.as_mut_ptr(), (at + from) as *const u8, len)
            });
            let processor = started.elapsed();
            println!(
                "{:>8} KiB: the card's copy {:.2} ms, the processor {:.2} ms",
                len >> 10,
                card.as_secs_f64() * 1e3,
                processor.as_secs_f64() * 1e3
            );
        }
        assert!(!read(at, std::ptr::null_mut(), LEAST - 1));
    }
}
