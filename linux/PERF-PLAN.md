# Framerate work: baseline, levers, and what to measure first

State: the game has not run here yet (no files). This is the plan and the evidence
for the moment it does. Numbers marked "(fork)" are the fork's own, from its README
and code comments on this machine's checkout; numbers marked "(here)" were measured
on this CachyOS box without game data.

## The fork's own frame budget (fork, 2026-11-25)

| Stage | Number |
|---|---|
| Frame, default build | **420–450 ms** (2.5 fps) |
| Frame, newer switches | **240–350 ms** (3–4 fps) |
| Frame at the first world runs | 3–6 s |
| Card idle behind the submitting thread | **136 → 30 ms/frame** (late wait + relay) |
| Texture hash term | 19–29 ms/frame (FIND-2) |
| Dirty-page askings, one old frame | 6,664 askings, **456 ms** (watch.rs, run 14) |
| Shader clean-up passes | −43 % host instructions, **≈20 ms GPU/frame** |
| Memory in play | ≈24 GB |

The switches that produced the 240–350 ms figure are no longer switches: commit
`c96b4f2` ("faster defaults") turned them on. Verified by reading the code at HEAD:

| Knob | Default at HEAD |
|---|---|
| `VICTORY_LATE_WAIT` | stage 3, "the relay alone" (`host.rs:late_stage`) — 0 while `VICTORY_GPU_TIMING` is set |
| `VICTORY_RELAY` | on, variant 2 (`shadow.rs:relay`, `host.rs:relay_exact`) |
| `VICTORY_WIDE_BACK` | on |
| `VICTORY_ASK_ONCE` | on (`watch.rs:once`) |
| `VICTORY_SHADER_OPT` | passes on (default set) |
| `VICTORY_INPLACE` | 0 (off) |
| `VICTORY_BVH_BUILDER` | off |

So the README's "newer switches are off by default" paragraph is stale: re-reading the
README's numbers and then running the build as-is gives the faster path already.

## Where the time goes, in the order I would attack it

1. **CPU/GPU overlap.** By default every submission used to be waited for; the late
   wait and the relay thread exist to stop that (`host.rs`, `shadow.rs`). This is the
   biggest single lever in the fork's history (136 → 30 ms of idle per frame). First
   question when the game runs: is the card idle again, and on what?
2. **Shadow copies and dirty-page askings.** Title buffers are copied to card memory
   and refreshed from the pages the title wrote (`shadow.rs`, `watch.rs`). The cost is
   proportional to the buffers a frame touches, not to the frame's work.
3. **Texture hashing.** A texture no write-watch covers is BLAKE3-hashed whole on
   every submission (`texture.rs:refresh_now`) — 19–29 ms/frame (upstream FIND-2).
4. **Pipeline creation and translation.** Pipelines are made on first draw, on worker
   threads, and kept in a disk library (`pipeline/make.rs`, `pipeline/library.rs`);
   translation happens on first use and is cached (`shader_cache.rs`). First frames
   are dominated by this; steady-state should not be.
5. **The indirect clamp.** Every `ExecuteIndirect` goes through a compute dispatch
   that rewrites the arguments (`indirect.rs:bound`). It is one dispatch and one
   scratch buffer per submission, but it is on the critical path of every draw.
6. **Memory.** ~24 GB of working set (upstream `GPU-HOST-MEMORY`): on a 32 GB PC,
   allocation failures end runs before frame time matters.
7. **Ray tracing**, once the BVH builder is enabled: unmeasured on the GPU, and the
   traversal is the game's own 64 compute programs (see `docs/fork-ray-tracing.md`).

## Measurement ladder (in this order)

```sh
./victory.sh game '<exe>'                    # caption shows the framerate
VICTORY_GPU_TIMING=1 ./victory.sh game ...   # per-list CPU timings; also turns late wait off
VICTORY_CAPTURE=$PWD/capture ./victory.sh game ...   # frames, and with VICTORY_DUMP_TARGETS targets
VICTORY_SKIP_PIPELINES=<hash> ./victory.sh game ...  # bisect a slow or refusing pipeline
VICTORY_SHADER_LOOP_LIMIT=1024 ./victory.sh game ... # are translated loops the cost?
```

- `VICTORY_GPU_TIMING=1` is the first measurement: it names slow command lists and
  their slowest commands (with `VICTORY_D3D12_DRED=1` in a diagnostics build).
- Compare `VICTORY_GPU_TIMING` runs against plain runs; the difference is the overlap
  the late wait buys, which the timing mode gives up.
- `crashes.log` (data dir) carries host GPU failures; a dropped draw is silent.

## The lever nobody should ignore: the fork is 319 commits behind

Measured (here): the checkout's base `ffe310e` is **319 commits** behind upstream
`940d32f`, and **46** of those have performance in their subject. The ones that look
directly relevant to this fork's frame time:

- `cd94d35`, `940d32f` — shaders mark the pages they write; copy-backs compare only those
- `94856e2` — indirect: skip the clamp when it cannot change anything
- `b00c14a` — parallel pipeline loads
- `b58d198` — copy into title memory without asking for its region first
- `810f442`, `8a772ea` — frame-wait tick fixes
- `05394a6`, `2fb667b` — shared texture swizzle tables, reused shader guards

Merging upstream `main` into the fork conflicts in **43 files** (measured here, in a
scratch clone; mostly `victory-gpu` and `victory-shader/src/structure.rs`). So this is
a rebase decision, not a merge button:

1. Measure the fork at HEAD first — a baseline you can compare against.
2. Then rebase the fork's 16 commits onto upstream `main`, dropping any upstream
   already contains and resolving the `victory-gpu` conflicts.
3. Measure again. Only micro-optimize the fork after that, or the work may already be
   upstream.

## Linux/Wine notes that touch performance

- vkd3d-proton reports the heaps as "split" here (a small-BAR assumption), which can
  cost on a 16 GiB card; it is worth testing how the title's memory-heavy path behaves.
- Wine's dxvk `dxgi` and the Wine syscall translation are extra CPU per present/fence;
  compare `VICTORY_GPU_TIMING` numbers against the fork author's Windows numbers with
  that in mind.
- `radeontop` (or `nvtop`) gives GPU busy% alongside the layer's numbers; install it
  when measuring.

## What is already in place

- `victory.sh` (`game`, `probe`, `ci`) and the `PORT-STATUS.md` matrix.
- Probes for the pieces a frame touches: device/queue/list creation through the
  layer (`probe/fakedevice`), memory mechanisms (`winmem`), presentation (`swapchain`),
  the indirect clamp (`clamp`).
- A local CI-equivalent lint gate (`./victory.sh ci`) and rustdoc gate (`docs`).
