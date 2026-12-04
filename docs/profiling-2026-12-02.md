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
- Still open: trees and grass flicker, and host copies of textures are let
  go after 1.2 to 2 s idle with a quarter of the card free.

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

(Added on 3 December: the 34.5 is one run. See "One run is not a figure" at
the end.)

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
off the title's probes hold what their memory held, and a stand-in is put
there (`ambient.rs`). (Corrected on 3 December. These notes said the
stand-in is off unless asked. In this tree, with `VICTORY_AMBIENT` unset,
the estimate worked out from the frame runs at 0.8: the module's comment
says otherwise, the code reads `0.8` for an unset variable and the log says
`level=0.8 constant=0`. Every run without the switch had it.) The one run
without such faces had `VICTORY_AMBIENT=constant:0.8`, and
`VICTORY_IN_PLACE_ALONE=wrote` too; the two were not told apart.

**Trees and grass flicker. Open.** Five leads:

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
- A texture that comes in is shown as nothing, then as a neutral grey (alpha
  0.5), then as itself, 1 to 3 frames in all; with alpha test that is a
  flash. In steady play 10 slots a second went through the neutral texture
  in the run without flicker, 21 on Series S, 75 with
  `VICTORY_TEXTURE_MAX_SIZE=512`. Three runs.
- The order the title's lists are translated in on threads (`list/thin.rs`,
  12 here). The author of upstream pull request 204 (the batch fix again)
  closed it saying his flicker was that order and not the batches; his
  change is not published. Not tried with one thread.

**Host copies of textures let go with room on the card.** (Corrected on 3
December. These notes said 8,000 to 12,000 textures wait for their upload.
They do not: the log's `waiting for their memory` also counted slots
uploaded whole that wait for their next look. Upstream pull request 188,
picked since, counts those apart. In steady play 13 to 60 slots of some
8,000 in the queue were due.)

What does happen: `resource::targets_room_kept` keeps 3 GiB less the render
targets' bytes free of textures, and gives that room back only once the
targets hold 1.5 GiB. In the four logs read the sweep goes under pressure
with the card at 64 % of its budget, which puts the targets at 1.3 GB at
most. So on the Series S profile the room, some 1.8 GB, is never given
back, the sweep takes the card for 92 % full at 75 %, and host copies idle
for 1.2 to 2 s are let go, 192 MB a sweep. `no room` comes in bursts of
loading, with the card at 70 to 73 %. Upstream pull request 216 (open)
finds the same on an RX 6750 XT and gives the room back
(`VICTORY_RESERVE_RELEASE=1`); it does not apply to this tree as it is.
Upstream pull request 164, picked since, takes the idle time for copies
inside blocks that stay from what the textures hold, not from the whole
card. Here that use is right at its 80 % line, and it did not stop the
letting go (the run of 3 December, below).

A texture a slot shows is never let go by the sweep. What the sweep does is
make copies that would have come back at once be made and uploaded again.

1,200 to 1,650 times a run a texture is uploaded from memory that read all
zeros, and 34 to 68 are counted as filled later. That second count misses
the ones a notice of the runtime's or a rewrite of the slot brings back, so
how many stay black is not known from these logs.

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
3. The room kept for render targets is never given back on the Series S
   profile, and host copies of textures are let go with room on the card.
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

## Added on 3 December: picked from upstream

From `lobomfz/VIctory-xmem`, as their authors wrote them (`git log` has the
hashes).

- Pull request 163: a texture without a write watch is not looked at again
  every frame.
- Pull request 164: the idle time for letting go copies inside texture
  blocks that stay goes by what the textures hold.
- Pull request 188: slots uploaded whole that wait for a look are counted
  apart from those that wait for memory.
- Pull request 212: `VICTORY_LATE_FENCE=1`, off by default.
- Pull request 258: a frame of 50 ms or more is a log line of its own, with
  what its time went to.
- Pull request 259: the game's own preparation of pipelines runs two thirds
  of the processors' worth of workers.
- Pull request 211: thirteen settings of the title's engine (shadows,
  volumetrics, trees, foliage, world distance), all off by default; the
  README has the rows.

Looked at and not picked: pull requests 255 and 256 (pages and copies of
title memory on the card; they do not apply over this branch's changes to
`pull.rs` and `um/residency.rs`), 166 and 257 (the shader translator: every
shader translates again and every pipeline is prepared again), 216 (see
above).

## The run of 3 December: the picks, the late fence and the engine settings

One run, 13.3 minutes in the world: the defaults pushed the day before, the
picks above, and `VICTORY_LATE_FENCE=1 VICTORY_LOW_SHADOWS=1024
VICTORY_SHADOW_CASCADES=2 VICTORY_LOW_VOLUMETRIC=1
VICTORY_VOLUMETRIC_QUALITY=2 VICTORY_TREE_QUALITY=2
VICTORY_WORLD_DIST_SCALE=0.45`. All at once, so nothing here says which of
them did what. The log has the eleven patches of the engine settings as
`Done`. These are the defaults of `run.sh` now: the player found the shootout
the most comfortable it has been.

| Stretch | Draws a frame | Median fps |
|---|---|---|
| Start | 1,550 | 39 |
| Boat and jail | 3,200 to 3,400 | 29 |
| Shootout | 5,300 to 6,200 | 21 to 24 |

Over the whole run: 25.7 fps of median, 30 fps or more in 20 % of the
seconds, 4,414 draws a frame. More than half of it is the shootout.

Boat and jail, frame time at the same draws, against the run before it with
the pushed defaults and without the picks (2.6 minutes):

| Draws a frame | Before | This run |
|---|---|---|
| 2,500 to 3,000 | 34.0 ms | 33.2 ms |
| 3,000 to 3,500 | 35.1 ms | 34.1 ms |

A millisecond is within what one run differs from the next.

The shootout, against the one earlier run that reached those draw counts
(the Series X profile without the LOD settings, 2 December). Another profile
and other settings: the difference is not this run's changes alone.

| 4,500 draws a frame or more | Series X, no LOD | This run |
|---|---|---|
| fps at 5,000 to 6,000 draws | 22.7 | 22.7 |
| fps above 6,000 draws | 18.6 | 20.6 |
| fps of the slowest tenth of the seconds | 15.4 | 17.9 |
| Frames over 50 ms, a second | 6.5 | 5.0 |
| Frames over 100 ms, a second | 0.51 | 0.37 |

What the picks showed:

- Pull request 188: the queue's line now says 14,002 slots, 33 waiting for
  their memory, 15 due.
- Pull request 164 did not stop the letting go: 6 blocks being emptied all
  run long, 25,170 MB of host copies let go for room or age in 13.3 minutes
  (4,804 MB in the 2.6 minutes of the run before).
- Pull request 258: in the shootout 228 frames a minute of 50 ms or more,
  148 of 100 ms or more in nine minutes. (Corrected the same day: these
  notes said those frames are not the card's. With the shootout's median
  frame at 46 ms a frame of 50 ms is an ordinary one, and the line's
  `gpu_wait_ms` is the sender standing at its cap, not the card idle. By
  the second's lines the card is busy 96 % of the time there, and 93 to
  94 % in the seconds that have a frame of 100 ms or more.) The frames of
  100 ms or more, in 101 of 439 seconds, go with the textures uploaded that
  second: 5.3 MB a frame in the seconds without one, 9.3 with one, 14.3
  with two or more. Correlation of a second's worst frame with its texture
  megabytes 0.61, with preparing 0.50, with copies 0.41, with new pipelines
  0.12.
- One warning, once: `a queue still stood at a wait at a present: it was not
  met`. Not checked against earlier runs; `VICTORY_LATE_FENCE=1` is new.

### One run is not a figure

Frame time at the same draws, every run on the Series S profile with the LOD
settings:

| Run | Indirect light | 2,500 to 3,000 draws | 3,000 to 3,500 draws |
|---|---|---|---|
| 2 Dec, nothing else | estimate (unset) | 29.0 ms | 31.4 ms |
| 2 Dec, `VICTORY_TEXTURE_MAX_SIZE=512` | estimate (unset) | 33.2 ms | 35.2 ms |
| 2 Dec, the pushed defaults | `constant:0.8` | 34.0 ms | 35.1 ms |
| 2 Dec, with `VICTORY_IN_PLACE_ALONE=wrote` | `constant:0.8` | 36.5 ms | 37.2 ms |
| 3 Dec, this run | `constant:0.8` | 33.2 ms | 34.1 ms |

The 34.5 fps of the table at the top is the first row alone. It is 3 to 5 ms
a frame faster than every other run, the one with the same indirect light
among them, and nothing known explains it. The README's figure was that run;
it says 29 now.

### Open after this run

1. The room kept for render targets (pull request 164 was not enough).
2. The frames of 100 ms or more in the shootout, which go with the texture
   uploads: whether giving the render targets' room back
   (`VICTORY_RESERVE_RELEASE=1`, added after this run) lowers them.
3. Whether the constant costs frame time against the estimate: two runs at
   one spot with the camera still.
4. The flicker of trees and grass with one translating thread.

## The run of 3 December with `VICTORY_RESERVE_RELEASE=1`

One run, 9.5 minutes in the world: the defaults of the run above and the
switch. The shootout is its last 3.5 minutes (8 in the run above).

- The room was given back 24 s into the world, with the render targets at
  1,079 MB: under the 1.5 GiB that gives it back without the switch, as
  worked out from the sweep the day before.
- Texture blocks alive: 106, against 76 to 77. Some 1.9 GB more of textures
  on the card.
- The letting go hardly fell: 750 MB a minute in the boat and jail (880 in
  the run above), 2,230 in the shootout (2,400), and 6 blocks being emptied
  the whole run as before. With the room given back the card fills with
  textures and comes under the sweep's lines again, this time for what it
  does hold.

At the same draws, against the run above:

| Draws a frame | fps before | fps with it | Seconds with a frame of 100 ms or more, before | with it |
|---|---|---|---|---|
| 2,000 to 3,000 | 30.4 | 29.7 | 7 % | 6 % |
| 3,000 to 4,000 | 28.9 | 28.5 | 2 % | 2 % |
| 4,000 to 5,000 | 24.0 | 24.7 | 27 % | 16 % |
| 5,000 to 6,000 | 22.7 | 23.6 | 19 % | 17 % |
| over 6,000 | 20.6 | 21.6 | 30 % | 25 % |

The boat and jail: the same. The shootout: about 1 fps more, frames over
50 ms from 4.4 to 2.8 a second at 5,000 to 6,000 draws and from 6.0 to 4.4
above, preparing 7.0 ms a frame against 8.7. One run against one, and 1 fps
is within what one run differs from the next; the direction is the same in
the three heavy rows. Frames of 200 ms or more: 9 against 8, so no sign of
the card's memory running over. The switch is a default of `run.sh` now.

Still open here: how many of the copies let go are asked for again at once
(`VICTORY_ROOM_TIMING=1`, `VICTORY_CARD_ACCOUNTING=2` say). If many, the
sweep's idle times (2 to 4 s) are too short; if few, the letting go is the
title's own streaming and there is nothing to win there. The warning
`a queue still stood at a wait at a present: it was not met` came once
again.

## Added on 3 December: what translation costs in shader code

"Where this stands" says it is not measured whether the translated shaders
are what makes each piece dear. The length of the code is measured now:
`docs/shader-cost-2026-12-03.md`. The final code on the card is 3 to 4 times
the console's in instructions (main geometry 3.9, shadows 3.6, characters'
compute 2.2, pixel shaders 2.9). The hair program's "2.2 times" above was
the count out of the translator; its final code is 1.8 to 2.0 times.

## Added on 4 December: the drive

"Streaming from disk" above ruled the streaming out by a mean over the run
(1.6 ms a request). It was wrong: the mean hid the bursts, in which the SATA
SSD the game sat on was at its limit and requests waited up to 2 s. Moved to
NVMe: 8 to 16 % more frame rate at the same draws and the pop-in mostly
gone. `docs/storage-2026-12-04.md`.
