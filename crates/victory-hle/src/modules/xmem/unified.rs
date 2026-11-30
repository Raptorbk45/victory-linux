//! Physical pages as `um` pools (`VICTORY_UM=1`, `victory_gpu::um::active()`):
//! each allocation is a pool of the card driver's own memory, a mapping is
//! a `lazy::bind_seen` of consecutive pages of it over a host placeholder
//! (the title's reservation), so the card reads and writes the very bytes
//! the title does. By default a bound page stays Pending (a placeholder the
//! title has not touched): the card is shown it at the bind, and it is made
//! real at its address on the first touch. `VICTORY_UM_LAZY=0` goes back to
//! `lazy::bind_now` (made real at once). Ported from victory-xmem (`xmem.rs`
//! physical pages, `xmem/bind.rs`); the section/`MapViewOfFile3` model of the
//! parent module is not used at all while `um` is active (no mixing: every
//! section is a pool, every view is per 64 KiB page in `Physical::views`).
//! `XMemVirtualQuery` reports a bound page the title has not touched as
//! committed memory.
//!
//! Want hooks ported (shadow::card_reads, host defer_*, draw root words);
//! `VICTORY_UM_HIDE=1` binds without showing the card the pages.
//!
//! TODO(xmem): `memory.rs` `lazy::want` hooks (step 2); `texture.rs`
//! `lazy::linear`/`there`/`run` (xmem texture.rs:1314/1664/1682);
//! `records.rs`; and VRAM `COMBINED`.

use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Open,
    Replace,
    Close,
    Empty,
}

fn mode(physical: &Physical, op: &Op) -> Mode {
    match (physical.views.contains_key(&op.at), op.slice.is_some()) {
        (true, true) => Mode::Replace,
        (true, false) => Mode::Close,
        (false, true) => Mode::Open,
        (false, false) => Mode::Empty,
    }
}

fn compatible(first: &Op, next: &Op, n: usize) -> bool {
    first.at.checked_add(n * PAGE) == Some(next.at)
        && match (&first.slice, &next.slice) {
            (Some(a), Some(b)) => {
                Arc::ptr_eq(&a.section, &b.section) && a.index.checked_add(n) == Some(b.index)
            }
            (None, None) => true,
            _ => false,
        }
}

/// `XMemAllocatePhysicalPages` with `um` active. `count`/`pages` are checked
/// non-null by the caller; `size == n * PAGE > 0`.
pub(super) fn allocate(
    flags: u64,
    n: usize,
    size: usize,
    count: *mut usize,
    pages: *mut usize,
) -> BOOL {
    let Some((id, window)) = victory_gpu::um::pool(size as u64, false) else {
        victory_gpu::um::refuse();
        tracing::warn!(
            mb = size >> 20,
            flags = format_args!("{flags:#x}"),
            "XMemAllocatePhysicalPages: the card driver could not back the pages"
        );
        // SAFETY: checked non-null by the caller.
        unsafe { count.write(0) };
        return 0;
    };
    tracing::info!(
        n,
        mb = size >> 20,
        flags = format_args!("{flags:#x}"),
        pool = id,
        "XMemAllocatePhysicalPages (unified memory)"
    );
    TITLE_PHYSICAL_BYTES.fetch_add(size, Ordering::Relaxed);
    victory_gpu::um::lazy::warm_pool(id);
    let section = Arc::new(Section {
        handle: (UNIFIED_HANDLE | id as usize) as HANDLE,
        pages: n,
        window: std::sync::OnceLock::new(),
        committed: (0..n.div_ceil(64))
            .map(|_| std::sync::atomic::AtomicU64::new(0))
            .collect(),
        backing: None,
        unified: Some((id, window)),
    });
    let mut table = page_table_mut();
    let first = table.next_page;
    table.next_page += n * FRAMES;
    for index in 0..n {
        let slice = Slice {
            section: section.clone(),
            index,
        };
        table.pages.insert(first + index * FRAMES, slice);
    }
    // Title memory is touched without our locks: a fault there may wait for
    // a mapping call, which takes them.
    drop(table);
    for index in 0..n {
        // SAFETY: the title passes room for `n` page numbers.
        unsafe { pages.add(index).write(first + index * FRAMES) };
    }
    1
}

/// `XMemMapPhysicalPages` with `um` active (`pages` already copied out of
/// title memory, before any lock).
pub(super) fn map_pages(address: *mut c_void, n: usize, pages: Option<Vec<usize>>) -> *mut c_void {
    let base = address as usize;
    let mut costed = Costed::begin(Some(n));
    let _called = victory_gpu::timeline::span("the title's XMemMapPhysicalPages");
    let _busy = Busy::begin();
    let mut physical = physical();
    if let Some(costed) = &mut costed {
        costed.waited = costed.started.elapsed().as_nanos() as u64;
    }
    let _changing = victory_gpu::title_memory_remapping();
    if base % PAGE != 0 || n == 0 {
        tracing::warn!(
            address = format_args!("{base:#x}"),
            n,
            "XMemMapPhysicalPages: not whole pages"
        );
        return std::ptr::null_mut();
    }
    let ops = match &pages {
        Some(numbers) => {
            let table = page_table();
            let ops = numbers
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    table
                        .pages
                        .get(p)
                        .cloned()
                        .map(|s| Op::new(base + i * PAGE, Some(s)))
                })
                .collect::<Option<Vec<_>>>();
            let Some(ops) = ops else {
                tracing::warn!("XMemMapPhysicalPages: unknown page");
                return std::ptr::null_mut();
            };
            ops
        }
        None => (0..n).map(|i| Op::new(base + i * PAGE, None)).collect(),
    };
    if apply(&mut physical, ops) {
        address
    } else {
        std::ptr::null_mut()
    }
}

/// `XMemMapPhysicalPagesScatter` with `um` active (`lift_thread` done).
pub(super) fn scatter(addresses: *const *mut c_void, n: usize, pages: *const usize) -> BOOL {
    if n > 1 {
        let wanted: Vec<(usize, usize)> = (0..n)
            // SAFETY: the title passes `n` addresses and, unless null, `n` pages.
            .map(|i| unsafe {
                (
                    *addresses.add(i) as usize,
                    if pages.is_null() { 0 } else { *pages.add(i) },
                )
            })
            .collect();
        if wanted.iter().all(|(at, _)| at % PAGE == 0) {
            let mut i = 0;
            while i < n {
                let (base, page) = wanted[i];
                let mut j = i + 1;
                while j < n
                    && j - i < GROUP
                    && wanted[j].0 == base + (j - i) * PAGE
                    && (wanted[j].1 == 0) == (page == 0)
                {
                    j += 1;
                }
                let numbers =
                    (page != 0).then(|| wanted[i..j].iter().map(|v| v.1).collect::<Vec<_>>());
                if XMemMapPhysicalPages(
                    base as *mut _,
                    j - i,
                    numbers.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                )
                .is_null()
                {
                    return 0;
                }
                i = j;
            }
            return 1;
        }
    }
    for i in 0..n {
        // SAFETY: the title passes `n` addresses and, unless null, `n` pages.
        let (address, page) = unsafe {
            (
                *addresses.add(i),
                if pages.is_null() || *pages.add(i) == 0 {
                    std::ptr::null()
                } else {
                    pages.add(i)
                },
            )
        };
        if XMemMapPhysicalPages(address, 1, page).is_null() {
            return 0;
        }
    }
    1
}

/// The GPU's page-mapping copies (`map_alias`/`map_aliases`) with `um`
/// active: each range `(to, from, len)` shows at `to` the pages shown at
/// `from` (`from` 0 unmaps). False if a source page is not mapped physical
/// memory or the driver refuses one.
pub(super) fn alias(ranges: &[(u64, u64, u64)]) -> bool {
    let _costed = Costed::begin(None);
    lift_thread();
    let pages: Vec<(usize, Option<usize>)> = ranges
        .iter()
        .flat_map(|&(to, from, len)| {
            (0..len as usize)
                .step_by(PAGE)
                .map(move |k| (to as usize + k, (from != 0).then_some(from as usize + k)))
        })
        .collect();
    if pages
        .iter()
        .any(|p| p.0 % PAGE != 0 || p.1.is_some_and(|from| from % PAGE != 0))
    {
        tracing::warn!("a page-mapping copy of not whole pages");
        return false;
    }
    let mut ok = true;
    let mut at = 0;
    while at < pages.len() {
        let _busy = Busy::begin();
        let mut physical = physical();
        let mut ops: Vec<Op> = Vec::new();
        let mut touched = std::collections::HashSet::new();
        for &(to, from) in &pages[at..] {
            // A page the group changes already, or one it would be mapped
            // from: after it.
            if ops.len() == GROUP
                || touched.contains(&to)
                || from.is_some_and(|from| touched.contains(&from))
            {
                break;
            }
            let slice = from.map(|from| physical.slice_at(from));
            ok &= !matches!(slice, Some(None));
            touched.insert(to);
            ops.push(Op::new(to, slice.flatten()));
            at += 1;
        }
        let _changing = victory_gpu::title_memory_remapping();
        ok &= apply(&mut physical, ops);
    }
    ok
}

/// Maps or unmaps each op's page; consecutive pages of one pool become one
/// bind. With [`PHYSICAL`] and the change of mapping
/// (`title_memory_remapping`) held.
fn apply(physical: &mut Physical, mut ops: Vec<Op>) -> bool {
    // A page asked to show what it shows already (same pool, same page of
    // it, still bound): nothing to do (`VICTORY_MAP_SAME=0`: as before).
    if map_same_skip() {
        let before = ops.len();
        ops.retain(|op| {
            let Some(want) = &op.slice else { return true };
            !(matches!(
                physical.views.get(&op.at),
                Some((PAGE, have)) if Arc::ptr_eq(&have.section, &want.section) && have.index == want.index
            ) && victory_gpu::um::lazy::bound(op.at, PAGE))
        });
        MAP_SAME.fetch_add((before - ops.len()) as u64, Ordering::Relaxed);
    }
    let mut ops = ops.into_iter().peekable();
    let mut ok = true;
    while let Some(first) = ops.next() {
        let kind = mode(physical, &first);
        let mut group = vec![first];
        while ops
            .peek()
            .is_some_and(|p| mode(physical, p) == kind && compatible(&group[0], p, group.len()))
        {
            group.push(ops.next().unwrap());
        }
        if !run(physical, &group, kind) {
            tracing::warn!(
                at = format_args!("{:#x}", group[0].at),
                pages = group.len(),
                "the driver did not map pages in the table"
            );
            ok = false;
        }
    }
    ok
}

fn run(physical: &mut Physical, ops: &[Op], mode: Mode) -> bool {
    if mode == Mode::Empty {
        return true;
    }
    let base = ops[0].at;
    let len = ops.len() * PAGE;
    if mode != Mode::Open {
        victory_gpu::title_memory_unmapping(base, len);
        for op in ops {
            if let Some((size, slice)) = physical.views.remove(&op.at) {
                shown_mut().forget(op.at, size, &slice);
            }
        }
    }
    let Some(first) = &ops[0].slice else {
        // Pages go back to the placeholder. `None`: nothing was bound there.
        return victory_gpu::um::lazy::unbind(base, len).unwrap_or(true);
    };
    let Some((id, _)) = first.section.unified else {
        tracing::warn!("a physical page that is not a unified pool while unified memory is on");
        return false;
    };
    let offset = (first.index * PAGE) as u64;
    let bound = if victory_gpu::um::lazy::hidden_binds() {
        victory_gpu::um::lazy::bind(id, offset, len, base)
    } else if victory_gpu::um::lazy::lazy_binds() {
        victory_gpu::um::lazy::bind_seen(id, offset, len, base)
    } else {
        victory_gpu::um::lazy::bind_now(id, offset, len, base)
    };
    if bound != Some(true) {
        return false;
    }
    // Noted before the GPU side is told: bytes DirectStorage put in earlier,
    // without notice at these addresses (`pages_written`), are there by the
    // time the copies of them go.
    for op in ops {
        if let Some(slice) = &op.slice {
            shown_mut().note(op.at, PAGE, slice);
        }
    }
    // New contents, read-write: the GPU side's copies no longer guard it.
    victory_gpu::title_memory_remapped(base, len);
    for op in ops {
        if let Some(slice) = &op.slice {
            victory_gpu::title_memory_view(
                op.at,
                PAGE,
                slice.section.handle as usize,
                (slice.index * PAGE) as u64,
            );
            physical.views.insert(op.at, (PAGE, slice.clone()));
        }
    }
    true
}
