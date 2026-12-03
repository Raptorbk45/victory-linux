# Profiling notes, 2 December 2026

What was measured on one machine in one long session, what it ruled out, what
changed in the defaults, and what is still open. Numbers are from this
machine only: Ryzen 5 5600X (6C/12T), 32 GB, Radeon RX 7700 XT (12 GB), RADV
(the patched Mesa of `setup.sh`), vkd3d-proton, Proton's Wine, CachyOS,
Hyprland. The game sits on a SATA SSD (Kingston A400, btrfs with zstd).

The base of every run, unless said otherwise: `VICTORY_FRAME_INTERVAL_MS=0
VICTORY_TITLE_CARD_MB=3072 VICTORY_SPLIT=1 VICTORY_BVH_HARDWARE=0
VICTORY_PAGES=1 VICTORY_OUTPUT=1920x1080 VICTORY_BVH_BUILDER=0`, 720p
rendered.

## The short of it

- The game is bound by the card. In play the card is busy 97.7 to 99.4 % of
  the time, the submitting thread runs 17 submissions ahead and stands 8 to
  12 ms a frame at the cap of 256 lists in flight.
- There is no block that holds the frame. Leaving families of programs out
  one at a time, with the game running, no family is worth more than about
  5 ms of a 35 ms frame.
- What did raise the frame rate: the Series S profile and the title's own
  LOD settings. They are the defaults of `run.sh` now.
- What did not: moving more title memory to the card, the hair program's
  memory, the title's waits, the streaming threads, smaller textures.
- Still open: trees and grass flicker, and thousands of textures wait for
  their upload with a quarter of the card free.

## The runs

Seconds in the world (1,000 draws a frame or more), from the `stats: second`
lines. The runs do not cover the same stretch of the game: the first two
reach the Jason shootout, the others stay around the boat and the jail.

| Run | Median fps | Seconds at 30 fps or more | at 25 or more | with a frame over 50 ms | Draws a frame |
|---|---|---|---|---|---|
| Series X profile | 22.3 | 10 % | 18 % | 31 % | 5,365 |
| Series X + LOD (0.35 / 2.5 / 0.5) | 26.4 | 29 % | 64 % | 7.0 % | 3,126 |
| Series S + LOD | 34.5 | 89 % | 96 % | 0.4 % | 2,620 |
| Series S + LOD + `VICTORY_TEXTURE_MAX_SIZE=512` | 29.5 | 43 % | 94 % | 0.3 % | 2,973 |
| Series S + LOD + `VICTORY_IN_PLACE_ALONE=wrote` + `VICTORY_AMBIENT=constant:0.8` | 27.1 | 8 % | 85 % | 1.7 % | 3,035 |

In the boat scene with the camera still: 34.8 to 36.3 ms a frame on the
Series X profile without LOD, 28.5 ms on Series S with LOD.

The Series S runs also had, in the title's `settings.xml`, `rtDynamicShadows`
at `false`, `desiredFPS` and `frameRateLimit` at 60 and `videoCardDescription`
at `Xbox Series S` (the title kept all four when it wrote the file again).
With `VICTORY_FRAME_INTERVAL_MS=0` the title's own rate is patched to no limit
(`the title's rate 0` in the log), so the two frame rate settings change
nothing.

## A warning about RGP captures

Both captures taken (`MESA_VK_TRACE=rgp`, the patched ICD of
`runs/opus-profiling.md`) were the third try of their present: RADV said
"buffer was too small, resizing" twice, and each failed try ends in a
`QueueWaitIdle`. The frame that is saved starts with an empty queue. In it
RGP says "CPU bound", the card idles 10 to 17 %, and the hair program takes
some 10 ms on its own. None of that holds in play. What does hold of a
capture is what the card measures of each event and pass; how the work
arrived does not. `RADV_THREAD_TRACE_BUFFER_SIZE` set large from the start
may avoid the retries (not tried).

## Ruled out, with what ruled it out

**The hair program's memory.** `CS_InterpolateStrands` picks two buffers from
the view heap by indices in its instance record; nothing heats them, their
pages stay in the PC's memory and the card reads them over the bus. In RGP
its dispatches took 3 to 5.6 ms each; with the pages on the card
(`VICTORY_PAGES_SEEN=1`) 0.4 to 0.7 ms. `VICTORY_STRANDS_HEAT=1` heats those
buffers without `PAGES_SEEN`. The frame did not change with either (41.1
against 41.8 ms at 3,000 to 5,000 draws; leaving the program out altogether:
-0.5 ms). In play its waves overlap other work.

**More title memory on the card.** `VICTORY_PAGES_SEEN=1` took 93,241 pages up
and 95,014 came down again when the processor touched them; it settles after
some 8 minutes with about 200 MB more on the card. Frame time at the same
draw count: no difference that can be told, and 4 ms a frame of processor
reads through the BAR while 2 to 2.9 GB were up.

**Reads over the bus as the general cost.** RGP's memory counters over one
frame: about 6 % of the bytes the card reads come over PCIe, 24 % in the hair
block, 12 % at the start of the geometry, 0.1 to 0.3 % in the second half of
the frame, which takes as long as ever.

**The title's waits.** About 780 a frame. `VICTORY_QUIET_WAITS=count`: 54 to
73 idle, 1 to 2 for stores before readers, 1 to 2 before writers, 527 to 553
name two stages where one had work. `idle`: the same frame rate. Every
compute dispatch counts as one that stores, so the count says "needed" of any
wait after one; it is blind there. `VICTORY_WAIT_CENSUS=1`: some 690 waits in
some 570 kinds of pairs, nearly all 1 to 5 a frame, steps that read what the
step before wrote (FFT in X then Y, sort passes, mip chains, culling then
draws); no wait between two `CS_RaytracingResolve` dispatches.
`VICTORY_QUIET_WAITS=none` (all 615 a frame left out, the picture broken):
26.6 against 28 ms at 1,000 to 2,000 draws, 32 against 39 to 42 ms at 3,000
to 5,000. The waits are worth 9 ms of 41 at the very most.

**The processor.** The twelve translating threads use about 131 ms of thread
time for a 46 ms frame, some three threads' worth. `THREADS = 12` is right
for this processor.

**Streaming from disk.** `VICTORY_DSTORAGE_LOG` over 173 s: 270,055 requests,
8.15 GB read, 1.6 ms of work a request on average, 2.5 of the 8 workers busy
on average, under 6 ms in the queue outside the bursts of a load.
`VICTORY_DSTORAGE_PRIORITY=0` gave nothing.

**Smaller textures.** `VICTORY_TEXTURE_MAX_SIZE=512`: the card's use (74 to
75 % of the budget) and the host copies let go (about 1,000 MB a minute) did
not change.

## What a frame is made of

`VICTORY_SKIP_FAMILIES_FILE` leaves the draws and dispatches of families of
programs out while the game runs. Boat scene, camera still, Series X profile,
no LOD, `VICTORY_TITLE_FPS=60`; 13 to 14 s for each family between 10 s
without any left out (34.1 to 36.9 ms in those).

| Left out | Frame |
|---|---|
| Nothing | 34.8 to 36.3 ms |
| Everything of the title | 16.5 ms (the title's limit of 60) |
| Every compute dispatch | 18.1 ms (the culling goes with it, so geometry too) |
| Every draw | 20.7 ms |
| Main geometry, mesh shaders (`MS_VS_Transform*`) | -3.1 ms |
| Characters' compute (skinning, blendshapes, subdivision) | about -2.9 ms |
| Indirect light (irradiance cache, screen probes, final gather) | -2.5 ms |
| Main geometry, skinned (`VS_Transform*`) | -1.5 ms |
| Post processing (TAA, bloom, mips, depth pyramid) | about -1.5 ms |
| Shadow geometry (`*CascadeShadows*`) | -1.4 ms |
| Classified lights | -1.2 ms |
| Shadow masks, tiled lighting, traced shadows | -0.7 to -0.8 ms each |
| Hair, water, volumetrics, sparse textures, ray binning, particles | -0.3 to -0.5 ms each |
| `CS_RaytracingResolve`, the visibility buffer's resolve, the matrix operations | nothing |

Our own fixed cost is not the floor: with all of the title's work left out
the frame is at the title's limit. The 18 to 20 ms above it are the sum of
many pieces. Leaving the culling out is not a clean cost (the indirect draws
after it run with old or empty arguments).

With the Series X profile the frame stops falling below some 4,500 draws (39
to 42 ms at 3,000 to 4,000). The LOD settings take the draws from 5,700 to
3,300 a frame and the long frames with them; they do not move that floor.
The Series S profile does.

## Pictures that come out wrong

**Faces black or green at times.** With the ray-tracing structure builder
off the title's probes hold what their memory held; `VICTORY_AMBIENT` puts a
stand-in there and is off unless asked. The one run with
`VICTORY_AMBIENT=constant:0.8` showed no such faces. It had
`VICTORY_IN_PLACE_ALONE=wrote` too; the two were not told apart.

**Trees and grass flicker. Open.** Three leads:

- The batch of clamped indirect arguments used after a shader wrote the
  arguments (upstream pull request 121; the comment at the place says such a
  batch is not used, the code used it). `VICTORY_IN_PLACE_ALONE=wrote` lets
  it go. One run with it showed no flicker; the next, with it still on, did.
  It costs 3 to 6 ms a frame.
- Host copies of textures let go and uploaded again. Of four runs, the one
  without flicker let go 516 MB a minute, the three with it 970 to 2,028.
  Four runs, no more than that.
- The temporal upscaler on thin foliage. Not tried
  (`VICTORY_UPSCALER=6 VICTORY_RENDER_SCALE=0.667`).

**Textures that wait.** At any moment 8,000 to 12,000 textures picked by
index wait for their upload (22,000 at most) with the card at 74 to 77 % of
its budget, and 1,200 to 1,650 a run are uploaded from memory that read all
zeros, of which 34 to 68 are filled later. The title's memory for a texture
arrives 3 to 15 s after it is first wanted on average (`texture_late`,
`after_memory`), and streaming is not what holds it. Why they wait is not
known.

**Draws dropped (140 to 240 a frame).** By the logs of diagnostic builds of
this branch these are the stages of the ray-tracing structure builder, which
is off; not geometry.

## Where this stands

1. The frame is the card's, and it is many small pieces, each a little dearer
   than it should be. Whether the translated shaders are what makes each
   piece dear is not measured: the hair program has 2.2 times the console's
   instructions and a quarter more loads, the terrain's mesh shader waves
   live ten times as long as another mesh shader's. `VICTORY_SHADER_OPT=191`
   (loads read once across blocks) has never been measured in play; it
   prepares every pipeline again.
2. The flicker of trees and grass has no known cause.
3. Thousands of textures wait with room on the card.
4. The Jason shootout has not been measured with the new defaults.
5. The title's `settings.xml` is edited by hand.

## The tools added

All off unless asked, all in `victory-gpu`:

- `VICTORY_SKIP_FAMILIES_FILE=<file>`: families of programs left out while
  the game runs; write beginnings of names in the file, empty it to stop. The
  log says `skip families` when what it asks changes.
- `VICTORY_WAIT_CENSUS=1` with `VICTORY_QUIET_WAITS=count`: the `wait census`
  line every 10 s.
- `VICTORY_QUIET_WAITS=none`: no wait of the title is recorded.
- `VICTORY_STRANDS_HEAT=1`, `VICTORY_IN_PLACE_ALONE=wrote|1`: see the README.

Names of the title's programs come from their containers
(`..CS_Foo_0011aabb_Wrapped..` is the family `CS_Foo`).
`VICTORY_SHADER_SAVE=<dir>` writes each container and its translation; the
hash vkd3d-proton shows in RGP's markers is the 64-bit FNV-1 of the
translated file.
