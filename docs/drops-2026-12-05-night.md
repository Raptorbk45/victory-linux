# The frame-rate drops in cinematics, third part (night of 5 December 2026)

Continues `docs/drops-2026-12-05.md`. Same scenes, machine and driver build.
New: the runs were made unattended (the save loads with one click and the
cinematic plays by itself; `autorun.py` launches the game, clicks, waits a
fixed time after the world appears, closes it and checks the kernel log), so
every configuration was run more than once. All runs: clean kernel log.

The drops happen at the same instants of the script every time (the start of
the arrest; in the café, when the police close the door and the camera turns
to a baby seat). At those instants DirectStorage delivers 400–700 MB a second
against about 65 in quiet seconds.

## What helps: fewer address mappings

Driver with counters (`mesa-stats`), first 150 s of the world:

| Runs | Median fps | Seconds with a frame over 100 ms | Seconds under 20 fps | Lowest second, fps | Frame in the bursts |
|---|---:|---:|---:|---:|---:|
| Defaults before this change (4 runs) | 39.6 | 14.6 % | 11.3 | 10.7 | 56.2 ms |
| `VICTORY_PAGES=0 VICTORY_LAZY_HIDDEN=1` (6 runs) | 39.7 | 8.0 % | 5.8 | 13.1 | 46.4 ms |

With the normal driver, one run each: 14.5 % → 10.7 %, 11 → 8, 54.3 → 49.7 ms.
`VICTORY_PAGES=0` makes each pool of title memory one object, so contiguous
pages map in one call; `VICTORY_LAZY_HIDDEN=1` leaves unmapped for the card
what it has not asked for. Together they halve the mapping calls in the bursts
(about 7,300 → 3,200 a second) and the submitting thread's time applying the
title's page mappings (about 20 → 12 ms a frame). Each alone, or either with
`RADV_UM_DELAY_VA=1` instead of the other, gives less; adding
`RADV_UM_DELAY_VA=1` to both gives nothing more. These were made `run.sh`'s
defaults. Per-run numbers: `docs/data/drops-2026-12-05-night/runs-summary.txt`.

**Later (6 December): `VICTORY_LAZY_HIDDEN=1` is no longer a default.** These
runs measured frame times and checked the kernel log; none of them checked the
picture. A tester of upstream
[#639](https://github.com/lobomfz/VIctory-xmem/pull/639) (RX 9060 XT, Series X,
driving the `downtown` route) found that with it the far world draws as a flat
grey slab and the car loses its body panels, and one run of three crashed.
Pages the card reads by addresses the host never sees stay hidden. Only
`VICTORY_PAGES=0` stays on (bursts 56.2 → 47.6 ms on its own, one run).

## What the card really samples

`VICTORY_SLOT_USE=1` makes every translated program note the view heap slot of
each texture it picks; `stats: ahead_work` then tells, for what the texture
pass uploaded, how many frames passed until the card sampled it. Valid in this
run (in quiet seconds 15 % of the bytes uploaded were never sampled within
1,000 frames).

| Uploaded by the pass | Bursts | Quiet |
|---|---:|---:|
| Sampled within 10 frames | 20 % | 27 % |
| Within 11–100 | 21 % | 4 % |
| Uploaded again before being sampled | 37 % | 40 % |
| Never sampled (1,000 frames) | 19 % | 15 % |

At one instant (the arrest, +6 to +13 s) 93 % of the new textures uploaded
were never sampled: the title declares and fills textures ahead while
`levels.rpf` streams in. At the other drops the textures are mostly used at
once (remaps and refreshes). And everywhere, more than a third of what the
pass uploads is uploaded again before the card samples it.

## Tried tonight and set aside

| Change | Result |
|---|---|
| `VICTORY_DEFER_NEW_VIEWS=1` (new textures' first uploads wait until used) | The pass did not get shorter at the instant it was meant for; the card sampled a texture not yet uploaded 1,634 times, 860 of them for more than 10 frames. |
| `VICTORY_STAGE_AHEAD=1`, `=guard` | `=1`: 78 % of the textures cannot be checked for writes, little avoided. `=guard`: 4 MB a frame avoided, but guards made the pass slower; frame worse. |
| `VICTORY_LATE_MOST=512` | The wait for lists in the air left the submitting thread (18 → 11.6 ms a frame) but the frame did not change: the card is busy. |
| Textures in place (`VICTORY_TEX_IN_PLACE`) on top of the new defaults | No difference beyond run-to-run variation. |
| `amdgpu.vm_update_mode=3` (the CPU writes the page tables) | A probe without the game: 512 single-page binds visible after 2.8 ms instead of 13.6. In the game: 139 µs a mapping call instead of 36, median fps 33.7 → 26.8. Worse. |
| Sparse binding in place of the mappings | Read in RADV and vkd3d: the same kernel call per 64 KiB page, on the same queue, just before the next submission. Nothing to gain. |

## What a burst frame is made of now

With the new defaults, in the bursts (`stats: send`, `lane_stood`, `index_pass`):
the texture pass runs about 22–25 ms on one translating thread and the
submitting thread stands about 10 ms for it; applying page mappings about
12 ms; preparing and sending about 18 ms, of which about 7 ms is waiting
because 256 lists are already in the air (the card busy) and 7–9 ms reading
and detiling textures the pass left. The card's own work in those seconds is
32–39 ms a frame: no change of ours takes a burst frame below that. The
shaders as translated have 3 to 4 times the console's instructions
(`docs/shader-cost-2026-12-03.md`); that is the next thing to look at.

## Data

`docs/data/drops-2026-12-05-night/`: `runs-summary.txt` (every run, one line),
`autorun.py` and `click.py` (the unattended runner), `moments.py` (lines up
the drops of several runs by their place in the scene), and `notes/` (working
notes, in Spanish).
