# Frame-rate work: measurements, costs, and what is left

Machine: Ryzen 5 5600X, RX 7700 XT (RADV), 32 GB, CachyOS; Wine 11.22 with
vkd3d-proton 3.2 (dxvk's dxgi, d3dcompiler_47 from winetricks; ntsync is in use).
Title: GTA VI (Series X profile), save restored from `saves-baseline/` before every
run, so each run loads the same checkpoint.

## The harness

- `auto.sh <label> <secs>` runs the title unattended and keeps `runs/<label>.log`.
- `bench-run.sh <label> <secs> [VAR=value ...]` restores the save, runs, summaries.
- `run-configs.sh` runs a queue of configurations one after another.
- `fps.py <log>` prints, per scene (menus / cutscene / world by draws per frame),
  the median frame time and its parts, plus a steady-state line (the last 20
  lines of that scene) for comparisons.
- `press.py` (XTEST) and the layer's own `VICTORY_KEYS` (builds with the
  diagnostics feature) press the button the start screen waits for; the game
  does not auto-advance without it.

Measurement protocol: same save, same key schedule (Enter at 35/45/55/65 s),
caches warm; compare the steady-state world lines of runs of 900 s.

## Baseline in the world

| configuration | steady world | frame | preparing | copies | GPU | copying back |
|---|---|---|---|---|---|---|
| baseline (warm) | 1.60 fps | **613 ms** | 99 ms | 61 ms / 149 MB | 104 ms | 181 ms |
| `VICTORY_JOIN_COPIES=1` | 1.70 fps | 603 ms | 98 ms | 64 ms / 149 MB | 108 ms | 184 ms |
| `VICTORY_RELAY=2` | 1.60 fps | 608 ms | 97 ms | 60 ms / 151 MB | 106 ms | 192 ms |
| `VICTORY_LATE_WAIT=3` | — | — | — | — | — | — | title crashed (null write) |
| `VICTORY_CARD_REHASH_RUNS=1` | — | — | — | — | — | — | title crashed (null write) |
| `VICTORY_INPLACE=1` | 1.30 fps | 752 ms | 355 ms | 87 ms / 262 MB | 77 ms | 269 ms |
| 64 KiB card floor + `CARD_BUFFERS_MB=2048` + `CARD_REHASH_RUNS=1` | 1.65 fps | 606 ms | 98 ms | 68 ms / 156 MB | 164 ms | 232 ms |

Differences of ±10 ms (baseline, join, relay2, card64) are run-to-run noise: those
switches do not move it. The 64 KiB card floor moves the CPU's compare work to the
card, and the card's hashes then show up in the GPU term (164 ms against 104): it
trades one side for the other and lands on the same frame time. `VICTORY_INPLACE=1` is 23 % *slower* (the copies it
adds dominate). The two crashed runs hit the title's own null write during the
heavy world-entry phase (below); the same crash appeared in 2 of 6 runs of any
configuration — a stability item of its own.

The world scene is ~4 800 draws/frame; ~357 draws/frame have no host pipeline
(3 being made), 3 339 buffer views are left null because the host would refuse
them.

## Where a frame actually goes

From the layer's own accounting in the steady state:

- the card is **31 % busy**: ~410 ms/frame nothing of ours is queued, and only
  26 ms of that is the card idle behind the submitting thread — the other ~384 ms
  the card is idle because the **title has not submitted**: the frame is CPU-bound
  on the title's own thread (game logic + everything our layer does inline for it);
- the submitting thread waits for the card ~107 ms/frame (settles);
- the relay thread lands copy-backs in ~188 ms/frame, of which 108 ms is fetching
  card copies' pieces;
- our own CPU costs visible in the frame line: a **heap-buffer pass of 61 ms/frame**
  (views the shaders pick by index), ~28 MB snapshotted and ~28 MB compared per
  frame to find shader writes, and 149 MB of title copies per frame;
- the GPU itself: 68–117 ms/frame.

A frame's own numbers, steady state, baseline:

```
617 ms/frame = 99 ms preparing (72 copies + 13 textures) + 69 GPU + 199 copying back
               and the relay thread's landing is 188 ms of that 199
               card idle 410 ms of the frame: 26 ms behind our submitting thread,
               384 ms while the title itself had not submitted
```

So: the GPU is not the bottleneck; the title's thread is. Anything that moves the
needle must cut CPU work in that thread (our per-draw binding and the heap-buffer
pass) or overlap it better.

## What was tried and did not help

The switch queue in `run-configs.sh` (results in `runs/summary.txt`): join-copies
and relay variant 2 are noise, late-wait stage 3 and card rehash runs crashed the
title during world entry, in-place copies are 23 % slower.

## The per-draw binding path (measured, then cut)

The frame line now carries the layer's own breakdown of `draw::bind` — the work
it does per draw or dispatch in the title's thread. Steady state, before the cuts:

```
binds 9 700-12 400/frame, 297-321 ms in all (26 us each)
  early textures   7-9 ms
  tables         233-271 ms   of which: detect 2.5, entries 41-44, process (fresh) 172-199
                                  fresh: hash 2, dynamic 1, entries 156-173
  title memory     0
  user data        1
  root views      14-82 ms
  root UAVs        0
```

The fresh pass is the pass that makes a title's descriptor tables in the host's
dynamic slots: **~70 000 entries per frame, of them only ~13 000 constant
buffers**. Every entry was a view lookup under the global views' lock plus a host
descriptor made through D3D12 under vkd3d-proton (`CreateShaderResourceView` /
`CreateConstantBufferView`).

Cut, both semantics-preserving (commit `3de0678` on `perf/bench-hooks`):

- constant buffers decode from their record words without the views' lock
  (`descriptor::view_of_record`);
- table entries the shader can read neither by its used list nor through an
  indexed view are nulled (a memset) instead of getting a host view made per draw.

Measured on the same save and protocol: **binding 297 -> 237 ms/frame**, steady
world **613 -> 597 ms/frame**. The frame moves less than the binding does because
the rest of it is waits for the card and the relay thread, not the title's CPU.

A third idea — cache the tables by the views they resolve to instead of by their
record words — was measured and dropped: the title rewrites records every draw, so
it missed as often and paid the resolution on every bind (tables 233 -> 396 ms).

## Round 2: the table span and the copy-back reads (commit `7f19452`)

- The pass that makes a title's descriptor tables in dynamic slots walked the
  whole span and nulled unreachable entries one at a time (a host view made per
  entry). The span now starts null with one `CopyDescriptorsSimple` over a kept
  block of nulls, and only the entries the shader's used list or an indexed view
  names are walked: tables 233 -> 194 ms, fresh pass 157 -> 94 ms.
- The copy back read title memory through `ReadProcessMemory` (which asks what
  the pages are first, like the write side did before `NtWriteVirtualMemory`);
  reads now go through `NtReadVirtualMemory`, and a partial read leaves the range
  alone. Wait checks are only ~55 a frame, so this is small.

The world steady state stays at ~595 ms: what is left in the fresh pass is the
entries a shader does read, one host descriptor made per draw per entry
(~55k a frame under vkd3d-proton). Cutting that needs descriptors made once and
copied in batches, or not making a table per draw at all.

## Round 3: the knobs (results in `runs/summary3.txt`)

| configuration | steady world | frame | note |
|---|---|---|---|
| baseline of the round | 1.70 fps | 596 ms | `Gpu`: 145, `back`: 218 |
| `VICTORY_CARD_BUFFERS_MIN_MB=8` | 1.50 fps | 670 ms | fewer card buffers: the CPU copies cost more than the fetches save |
| `VICTORY_RELAY=0` | 1.50 fps | 661 ms | copy back on the submitting thread doubles the wait for the card (278 ms): the relay is essential |

So the relay and the card copies are both where they should be; the knobs are
done. What is left is structural:

- the fresh-table pass (94 ms) is ~55k host descriptors made per draw for the
  entries a shader reads under vkd3d-proton. A descriptor cache (a host slot per
  distinct view, invalidated when the title releases the resource, copied into
  the dynamic table in batches with `CopyDescriptors`) could make most of those
  copies instead of creates; that is the next piece of work, not a switch;
- the copy back (218 ms) is the relay thread's landings, of which the fetches of
  card copies' pieces are 100-130 ms; the card copies themselves are a net win
  (disabling them costs more), so cutting this means batching the fetches, not
  dropping them;
- `VICTORY_ALL_TABLE_ENTRIES=1` walks every entry of a table span again (the old
  behaviour), for a title whose descriptor reads the translator's used list
  missed.

## Where the numbers stand

| | frame | fps |
|---|---|---|
| fork build before this work | 613 ms | 1.60 |
| with the binding and table-span cuts (4 runs) | **596-604 ms** | **1.70** |

3 % measured on the same save and protocol (run-to-run spread is ~10 ms; the four
runs after the cuts were 592, 596, 598 and 604 ms), with the binding pass itself
22-30 % cheaper (297 -> 230-236 ms) — the rest of the frame is waits for the card
and the relay thread, which the binding cuts cannot reach.

Validation runs: `reach`, `constdec2`, `reachall`, `final1`, `final2` (the last is
the committed build).

## The frustum the work should aim at

1. **Heap-buffer pass, 61 ms/frame**, inline in the title thread: the walk of the
   view heap's buffer views and the refreshes it triggers. Caching the view set
   between frames (it changes only when the title writes the heap) or budgeting it
   is the most direct win identified.
2. **Shader-write detection**: 28 MB snapshotted + 28 MB compared per frame on the
   relay thread. Moving the under-1 MiB ranges to the card (branch
   `perf/bench-hooks`, 64 KiB floor, run `card64`) does not win: the card's hash
   passes cost what the CPU saved. A dirty-page scheme on the card, or keeping the
   snapshots across frames, is the next thing to try here.
3. **Per-draw CPU work in the title thread**: 4 800 draws/frame; each draw brings
   the host list up to date (pipeline, root arguments, descriptor tables, vertex
   and index views, textures). Instrumenting `draw::bind` per call and caching the
   parts the title repeats would show how much of the 384 ms this is.
4. **357 dropped draws/frame** waste the binding work they cost and leave the
   scene incomplete; finding out which pipelines queue behind (rather than
   translate/refuse — only 3 programs failed to translate in the whole run) is
   worth an hour.

## What is not worth it

- `VICTORY_*` switches beyond the ones above: the four that were tested either
  change nothing or are noise at the ±2 % level.
- The GPU: 31 % busy with 1.6 fps; there is no GPU-side headroom problem.
- The merged upstream branch (`upstream-merge`): synchronous submissions and a
  device removal during loading (see `MERGE-REPORT.md`) — no FPS work can be
  measured on it until those are fixed.

## Reproduce

```sh
cd ~/victorylinux
./bench-run.sh baseline 900                 # save restored, unattended run
./bench-run.sh join 900 VICTORY_JOIN_COPIES=1
python3 fps.py runs/baseline.log
```
