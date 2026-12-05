# VIctory xmem

[VIctory](https://github.com/Marvisak/VIctory) on Linux with an AMD card.
A patched RADV maps the title's memory straight into the GPU, the way the
console shares it, so nothing is copied back and forth every frame.

This repository contains source code only. Use only a lawfully obtained copy of
the game; the project does not help obtain it and does not support unlawfully
obtained copies.

**Status:** VIctory xmem is maintained. A rewrite is being developed in a
separate private repository.

## Quick start

```sh
./setup.sh
./run.sh shaders
./run.sh play
```

- The first run asks for your game folder and writes `run.conf`. You can instead
  set `GAME=/path/to/your/dump` in it.
- The first `play` opens the game once to learn its pipelines: it presses
  Enter by itself, closes, prepares them all and opens again. Leave it alone
  until then: several minutes and roughly 8 GiB of cache (empirical). If
  interrupted, run `play` again to resume.
- With `VICTORY_WARM=0`, the game opens at once and builds pipelines at first
  use: missing geometry and stutter at first, improving as the cache fills.

## Requirements

Linux and an AMD GPU. `setup.sh` names missing tools and Mesas dependencies.
The full tool and `pkg-config` lists are in [docs/BUILD.md](docs/BUILD.md).

`wine` is required when Proton is not used. Proton is auto-detected unless
`USE_SYSTEM_WINE=1`; `PROTON=` overrides the detection.

**Put the game on an NVMe drive.** The title streams its world all the time.
On a SATA SSD the streaming waited for the drive in every scene change and
fast turn (things loading in pieces, long frames); moving the game to an
NVMe drive gave 8 to 16 % more frame rate at the same draws on the machine
below, and the pop-in mostly went away: [docs/storage-2026-12-04.md](docs/storage-2026-12-04.md).
`GAME=` in `run.conf` can point anywhere.

## Build and update

`setup.sh` fetches and builds Mesa, vkd3d-proton, a patched Wine server (unless
Proton is used), the Windows SDK and VIctory itself. `./setup.sh fsr4` is the
optional FSR 4 step. `build.sh` builds the Windows target; `update.sh` merges
the latest `origin/main` and rebuilds. Before merging, it backs up the title's
saves and settings to `saves-backup/` in this checkout, keeping the newest 10
per data directory.

See [docs/BUILD.md](docs/BUILD.md) for versions, required packages and the
single-step rebuild commands.

## Running

| Command | Effect |
|---|---|
| `./run.sh shaders` | Translates every shader in `shaders.rpf` into the shader cache |
| `./run.sh warm` | Prepares pipelines |
| `./run.sh play` | Runs the game, preparing pipelines first unless `VICTORY_WARM=0` |

The launcher warns when GPU-accessible memory (GTT) is below 10240 MiB.
`KEEP_FREE` leaves 8192 MiB of RAM to the system by default, or 2048 MiB on
hosts with 18 GiB or less. Below 12288 MiB available for the game, it may swap
and stutter. A `systemd-inhibit sleep:idle` lock is held while the game runs.

### 16 GB of RAM

The title allocates a fixed amount of memory at start: about 12 GB on Series X
and 7.8 GB on Series S, the same on every preset. Here it is pinned RAM unless
it is paged to the card, so presets lower detail and card memory but not this.
It fits in 16 GB, but tightly:

- Raise the GPU's memory limit: `amdgpu.gttsize=11264 ttm.pages_limit=3145728`
  on the kernel command line (the launcher warns below 10240 MiB).
- Close what you can. Browsers and launchers come out of the same RAM.
- **Series S is the more stable choice**: it fits with room to spare. It uses
  the title's own upscaler and 1920x1080 output by default. Larger outputs stop
  it while it starts, and render scales above 2/3 once gameplay starts.
- **Series X needs `VICTORY_TILE_HEAP_MB=3977`.** Its streaming heap is
  6236 MiB against Series S's 3977 MiB, and the title fills it once the world
  loads. With Series S's size Series X fits, but it is still tighter and slower
  than Series S, and it may stream more than the smaller heap holds. It is the
  only profile with FSR 4 output and frame generation.
- Frame generation and ray tracing add to memory use: turn them off first when
  it is too tight.

## Configuration

Put settings in `run.conf`, or after the mode:

```sh
./run.sh play VICTORY_PRESET=medium
```

> **`VICTORY_*` variables set before `./run.sh` are cleared.** Put them after the
> mode instead.

Precedence, from lowest to highest:

1. Preset files
2. `run.conf`
3. `NAME=value` arguments after the mode

`F1` opens the in-game menu. It is on by default; `VICTORY_MENU=0` disables it.
In it, `F10` saves and restarts the game.
The menu edits `run.conf` directly, keeps comments and unknown lines, and saves
at once. Changes apply at the next start, except `VICTORY_PANEL`, which applies
immediately. Choosing a preset writes its name and clears explicit overrides
for the settings it owns; preset values are not copied into the file. An
existing `local/menu.conf` is migrated once, with a backup at
`local/run.conf.before-menu`.

> Settings without an explicit choices list only cycle `0|1` in the menu,
> including numeric ones. Edit `run.conf` for other values.

### Common settings

| Setting | Default | Effect |
|---|---|---|
| `CONSOLE` | `series-x` | `series-x` or `series-s` |
| `VICTORY_PRESET` | unset | `potato`, `low`, `medium`, `high`, `ultra` |
| `VICTORY_OUTPUT` | `2560x1440` | Output size; with FSR 4, 3840x2160 unless set; Series S: 1920x1080 unless set, and no larger ([#66](https://github.com/lobomfz/VIctory-xmem/issues/66)) |
| `VICTORY_FULLSCREEN` | unset | `1`: borderless fullscreen |
| `VICTORY_FRAME_INTERVAL_MS` | unset | 16.667 is 60 fps, 33.333 is 30 fps, 0 is no wait |
| `VICTORY_FSR_4K` | unset | FSR 4 (or FSR 3.1 fallback on RDNA 2/3) to the output size; requires `CONSOLE=series-x` and `./setup.sh fsr4` |
| `VICTORY_FIDELITYFX_FRAMEGEN` | unset | AMD frame generation over FSR 4 (or FSR 3.1 fallback on RDNA 2/3) |
| `VICTORY_BVH_BUILDER` | `1` | `0`: no ray tracing |
| `VICTORY_CARD_PULL` | unset | `0`: CPU reads GPU memory; `1`: GPU copies; unset auto |
| `VICTORY_PANEL` | `full` | `full`, `compact`, `fps`, `off`; `F3` hides, `Shift+F3` steps |
| `VICTORY_LOG` | `info` | `info`, `warn`, `error`, `off` |
| `VICTORY_KBM_PC` | unset | `1`: PC-style keyboard and mouse |
| `VICTORY_DUALSENSE` | unset | `1`: DualSense light bar, triggers and haptics |
| `VICTORY_DUALSHOCK` | unset | `1`: DualShock 4 light bar only |
| `VICTORY_WARM` | unset | `0`: no pipeline preparation |
| `KEEP_FREE` | `8192` | MiB of RAM left to the system; 2048 on hosts with 18 GiB or less |

The full reference, including ranges, defaults and diagnostics-only switches, is
in [docs/SETTINGS.md](docs/SETTINGS.md). `run.conf.default` is the source for
the menu: its sections, names and descriptions.

## This fork

This branch is upstream's `main` with the work of this fork on top: the
split of title memory between RAM and the card, the pipeline queue at the
bind, the list translation's fast paths, the release of the render targets'
room, and the measurements behind them. `run.sh` starts with this fork's
defaults (below). Tested on a Ryzen 5 5600X (6C/12T), 32 GB DDR4, Radeon RX
7700 XT (RDNA3, 12 GB), CachyOS.

What was measured and what is still open:

- [docs/drops-2026-12-05-night.md](docs/drops-2026-12-05-night.md): third
  part: unattended runs, what the card really samples, and the defaults that
  halve the long frames in the streaming bursts.
- [docs/drops-2026-12-05.md](docs/drops-2026-12-05.md): second part: the
  submitting thread's time in a slow frame to the millisecond, what was built
  against it and did not move the frame, and the card reading the console's
  textures without a copy.
- [docs/drops-2026-12-04.md](docs/drops-2026-12-04.md): the drops in
  cinematics come with the title's streaming bursts; the submitting thread
  and the card take turns; the page mappings' share and the switches that
  cut it.
- [docs/storage-2026-12-04.md](docs/storage-2026-12-04.md): the game on a
  SATA SSD held the streaming back; on NVMe, 8 to 16 % more frame rate at
  the same draws and the pop-in mostly gone.
- [docs/profiling-2026-12-02.md](docs/profiling-2026-12-02.md): the runs of
  2 and 3 December 2026, what each default gave, what was ruled out.
- [docs/shader-cost-2026-12-03.md](docs/shader-cost-2026-12-03.md): the
  shaders as they run on the card have 3 to 4 times the instructions of the
  console's originals.
- [docs/shader-why-2026-12-03.md](docs/shader-why-2026-12-03.md): where the
  extra instructions come from.

## Defaults

`run.sh` sets these before the preset, `run.conf` (which the in-game menu
edits) and `VAR=value` arguments, so any of those replaces them. The menu
shows `run.conf.default`'s values as the defaults, not these.

| Default | Why |
|---------|-----|
| `CONSOLE=series-s` | The Series S profile, a lighter frame than Series X (`CONSOLE=series-x` for that one). `VICTORY_FFX_SCALE` is left out on it: the title renders at 2/3 by itself and another scale crashes it (upstream issue #140) |
| `VICTORY_OUTPUT=1920x1080` | 1080p out, 720p rendered |
| `VICTORY_FSR_HOST=1`, `VICTORY_UPSCALER=7` | Only with `./setup.sh fsr4` done: the PC's FSR 4 serves the title's own FidelityFX (720p to 1080p on Series S). Without it, upstream's default holds: the title's own upscaler (6) on Series S |
| `VICTORY_BVH_BUILDER=0`, `VICTORY_BVH_HARDWARE=0` | No ray tracing |
| `VICTORY_AMBIENT=constant:0.8` | A constant in place of the indirect light the title traces rays for. Unset, the program puts its own estimate from the frame there at 0.8 (`VICTORY_AMBIENT=0.8` for that one, `0` for the title's own output) |
| `VICTORY_PAGES=0`, `VICTORY_LAZY_HIDDEN=1` | Title memory stays where it starts, and pages the card has not asked for are mapped hidden from it until it asks (with the hardware BVH off): half the address mappings in the title's streaming bursts. Over 6 runs against 4 of the cinematic at the start: time a frame in the bursts 57 → 46 ms, seconds with a frame over 100 ms 15 % → 8 %, seconds under 20 fps 11 → 6, median fps unchanged ([docs/drops-2026-12-05-night.md](docs/drops-2026-12-05-night.md)). `VICTORY_PAGES=1 VICTORY_SPLIT=1 VICTORY_LAZY_HIDDEN=0` is the old default |
| `VICTORY_TITLE_CARD_MB` by the card | A quarter of the card's memory (3,072 MiB on a 12 GiB card, where it was measured), or the card less 12 GiB where that is more. Not set on a card under 10 GiB: the program's own rule, 1 GiB, holds there |
| `VICTORY_LOD_SCALE=0.35`, `VICTORY_SMALL_CULL=2.5`, `VICTORY_VEHICLE_LOD_BIAS=0.5` | The title's LOD settings: fewer draws, more pop-in (`1`, `1` and `0` are the title's own) |
| `VICTORY_LOW_SHADOWS=1024`, `VICTORY_SHADOW_CASCADES=2`, `VICTORY_WORLD_DIST_SCALE=0.45`, `VICTORY_LOW_VOLUMETRIC=1`, `VICTORY_VOLUMETRIC_QUALITY=2`, `VICTORY_TREE_QUALITY=2` | The title's engine settings, the "medium" of upstream pull request 211. An empty value (`VICTORY_LOW_SHADOWS=`) leaves one at the title's own |
| `VICTORY_LATE_FENCE=1` | Upstream pull request 212 (`0` turns it off) |
| `VICTORY_RESERVE_RELEASE=1` | The room kept for render targets goes back to textures 20 s into the world: some 1.9 GB more of textures on a 12 GiB card with the Series S profile, fewer long frames in the shootout (`0` turns it off) |
| `VICTORY_RECORD_PLACES=1`, `VICTORY_RECORD_RANGES=1` | Upstream pull request 329: a buffer's range and a texture's places come from its record, one dependent load less before the data. On the RX 7700 XT, 4 to 8 % less time a frame at the same draws in the boat and jail scenes (one run of 2.6 minutes) |
| `VICTORY_FRAME_INTERVAL_MS=0` | No frame wait of ours (`33.333` for a steady 30; empty or `title` for the title's interval, upstream's default) |

A preset (`VICTORY_PRESET`) sets several of these rows again (LOD, engine
settings, ray tracing) when chosen.

### This fork's settings

Off, or at the old value, unless said otherwise.

| Setting | Effect |
|---------|--------|
| `VICTORY_TITLE_CARD_MB=3072` | The card's memory title memory may take, in MiB (default: the card less 12 GiB, at least 1 GiB; `run.sh` sets it by the card's size) |
| `VICTORY_SPLIT=1` | With page moving: no pool starts on the card whole, only pages the card reads go up |
| `VICTORY_LAZY_HIDDEN=1` | With `VICTORY_BVH_HARDWARE=0`: pages the title maps that nothing has asked the card to read yet are mapped hidden from the card and shown when something asks, as before 8aec563; fewer address mappings in the submitting thread when the title streams (off by default) |
| `VICTORY_MAP_DRAIN_CARD=1` | With `VICTORY_LAZY_HIDDEN=1`: a page-mapping copy of the title's (`CopyPageMappings`) waits for vkd3d to send what was given before it only if it shows the card something; one that binds pages hidden or unmaps waits for nothing (off by default) |
| `VICTORY_ICD=<icd json>` | The Vulkan driver's ICD file in place of `deps/mesa-inst`'s (for a RADV built apart); `run.sh` prints which driver it starts with |
| `VICTORY_TEX_IN_PLACE=1` | With a RADV built from `tools/probes/inplace/radv-inplace-force.diff`: BC textures in the console's `64KB_D` tiling are read by the card where the title has them, no host copy. `VICTORY_TEX_IN_PLACE_FORMATS` (`all`, `bc1`, …) and `VICTORY_TEX_IN_PLACE_MAX` (0: no cap) narrow it. Safe in the runs of `docs/drops-2026-12-05.md`, no gain in the frame (off by default) |
| `VICTORY_TEX_PERMUTE=1` | The same for `4KB_S` textures, permuted on the card into an image of its own. Much worse frames as it stands (`docs/drops-2026-12-05.md`): do not use (off by default) |
| `VICTORY_NO_RELOOK_WATCHED=verify` | Counts the changes of textures a sealed slot would miss without the looks after an upload; `1` skips those looks and is not safe (`docs/drops-2026-12-05.md`) (off by default) |
| `VICTORY_NO_PREZERO=1` | Buffers a read of title memory fills are not zeroed first; no measurable change (off by default) |
| `VICTORY_JOINS=<n>` | How many entries one submission joins at most (`1`: none) |
| `VICTORY_ASYNC_MAP=1` | A page-mapping copy of the title's that maps to free addresses applies without waiting for vkd3d to send what was given before it; its unmaps are deferred behind the flights in the air on the relay thread, and only a replace (or a batch that overlaps itself) drains the queue. From DekompileDisDih/vice-xmem 535f672f. Off by default |
| `VICTORY_WC_PARTS=1` | With page moving: pages the title has only in write-combined parts of its reservations (its constant ring) go to the card as the card reads them. The `page residency` line says how many MB they are and how many are on the card |
| `VICTORY_UM_CENSUS=1` | A census line every 10 s: each pool's pages by who reaches them (card, title, us) |
| `VICTORY_CARD_PULL_BUSY_KB=1024` | While the card is busy with the game's lists, its own copies read back only reads of this many KiB or more and the CPU reads the rest (default 1024; `32`: as before) |
| `VICTORY_CARD_PULL_WAIT_MS=2000` | How long a read waits for one of the card's own copies, per 4 MiB, before the CPU takes over for the rest of the run (default 2000, 10 to 10000) |
| `VICTORY_PIPELINE_KICK=0` | A pipeline met for the first time starts at its first draw, not when the title binds it in a list it is recording (on by default) |
| `VICTORY_PIPELINE_BOOST=0` | The workers make a pipeline the frame waits for at their lowest priority (on by default) |
| `VICTORY_PIPELINE_WAIT_MS=500` | How long a frame's draws wait for pipelines met for the first time before they are dropped until made (default 500). Lower: shorter hitches, and what is new appears some frames late |
| `VICTORY_THIN_THREADS=8` | The translating threads, 1 to 64 (default: one per logical processor, 12 at most; 12 measured best on the 5600X) |
| `VICTORY_DSTORAGE_PRIORITY=0` | The streaming threads' priority, -2 to 2 (default -1). Their count is upstream's `VICTORY_DSTORAGE_WORKERS` |
| `VICTORY_BAKE_PASS_MS=10` | Before a draw of the title's decoration bake (skin and decorations baked into textures when new characters come), the pass over every texture picked by index that is due takes at most this many ms when the bake's sources were all found; they are brought exactly after it anyway. Unset: up to 1.5 s a frame, as before (120 to 250 ms a pass in play, the frames under 20 fps with the scene still). Off by default |
| `VICTORY_FAMILY_COUNT=1` | A measurement: each second a `family calls` line with the draws and dispatches a frame by the family of the pipeline's main program (`CS_Foo`, `MS_VS_Bar`), the fifteen with the most. Off by default |
| `VICTORY_TEXTURE_PASS_MS=8`, `VICTORY_TEXTURE_PASS_MB=32` | The time and the bytes all of a frame's passes over textures picked by index take at most, backlog or not; the rest waits for the next frames (not for decoration bakes). Unset: 250 ms a pass (750 with a backlog) and 192 MiB a frame on a 12 GiB card, as before. In play those passes took 100 to 230 ms in a scene's first seconds. Off by default |
| `VICTORY_STREAMED_REFRESH_MB=4`, `VICTORY_STREAMED_REFRESH_FRAMES=4`, `VICTORY_STREAMED_SLOT_DELAY=8` | A test of whether textures DirectStorage writes under the card's copies make the drops. `REFRESH_MB`: past this many MiB of title memory read a frame by the checks at submission, a texture uploaded already whose memory DirectStorage wrote in the last 120 frames waits for a later submission, for `REFRESH_FRAMES` frames at most (4 if unset), showing its earlier upload meanwhile (`0`: counted only). `SLOT_DELAY`: a slot picked by index whose texture DirectStorage just wrote under is uploaded again that many frames later (two or three a frame shown), once for every write meanwhile. Never for decoration bakes. A `streamed_refresh` line each second with what they did. Off by default |
| `VICTORY_RESERVE_RELEASE=1` | The room kept for render targets (3 GiB less what they hold) goes back to textures once the world has been drawn for 20 s and the targets have not grown for 20 s, for good (upstream pull request 216, its first switch) |
| `VICTORY_TEXTURE_MAX_SIZE=2048` | The largest side a streamed texture's copy on the card keeps while the card has room (default 1024; `0`: only the 92 % and 97 % VRAM tiers) |
| `VICTORY_WC_KEEP_STORES=0` | Pages the CPU wrote go up whole, over what shaders wrote there (default on: only the dwords the title changed) |
| `VICTORY_COPY_WAIT=narrow` | The waits around copies at their place name only the stages and accesses of buffers, not everything |
| `VICTORY_QUIET_WAITS=count` | The title's waits that have nothing to wait for. `count`: only counted, in a `quiet waits` line each second. `idle`: left out when no work of the stages they name was recorded since the list's last wait for them. `read`: also when they wait only for earlier shader stores, nothing stored since, and only reads follow. `1`: also when writes follow. `none`: a measurement, every wait left out (the picture breaks) |
| `VICTORY_WAIT_CENSUS=1` | With `VICTORY_QUIET_WAITS=count`: every 10 s a `wait census` line, the title's waits by the programs recorded before and after them |
| `VICTORY_SKIP_FAMILIES_FILE=<file>` | A measurement: beginnings of program names (`CS_RaytracingResolve`, `MS_VS_CascadeShadows`) between commas or lines; read again every second, the draws and dispatches of those pipelines are left out meanwhile |
| `VICTORY_IN_PLACE_ALONE=wrote` | An indirect draw or dispatch with its arguments in place lets go of the open batch of clamped arguments when a shader that writes buffers was recorded after it (upstream pull request 121). `1`: no batch at all for them. It cost 3 to 6 ms a frame here |
| `VICTORY_STRANDS_HEAT=1` | The two buffers the hair program (`CS_InterpolateStrands`) picks from the view heap are heated, so their pages go to the card |
| `VICTORY_QUEUE_STATS=1` | Counters by queue kind in the log (with `VICTORY_PASS_SAMPLE=1`: the card's time by the title list's kind). It also prints `stats: lane_stood`: ms a frame the submitting thread stood at by fence of the title's, memory value, lists or other, and the top 3 fences |
| `VICTORY_STAGE_AHEAD=1` | A staging buffer a texture pass makes for an upload is read and detiled by two threads of ours at once; the submission that uploads it takes what they did if nothing wrote or remapped the memory since (the write watch or clean guards, and what the runtime tells of mappings, streaming, file and card writes), and reads it itself as before otherwise, or when the memory tells of no writes. `VICTORY_STAGE_AHEAD=guard`: view memory that tells of no writes is guarded for the read, as a table's texture is. With `VICTORY_QUEUE_STATS=1`: `stats: stage_ahead` (off by default) |\n| `VICTORY_LATE_MOST=<n>` | Host lists in the air at most (64 to 4096; 256 if unset) before the submitting thread waits for the card to run some. An experiment: the lists in the air hold their dynamic descriptor slots, and a warning comes each second some ran out; with `VICTORY_QUEUE_STATS=1`, `stats: late_most` says how close they came |\n| `VICTORY_DEFER_NEW_VIEWS=1` | The first upload of a texture the title has just given a view waits once the frame's pass has taken `VICTORY_DEFER_NEW_VIEWS_MB` (default 4) of them; it goes when the card picks it (with `VICTORY_SLOT_USE=1`), when its memory is remapped or written, or after `VICTORY_DEFER_NEW_VIEWS_FRAMES` (default 30) frames. Meanwhile its slot shows what a pass out of budget leaves. With `VICTORY_QUEUE_STATS=1`: `stats: defer_views` (off by default) |
| `VICTORY_SLOT_USE=1` | Diagnostic: every translated program that picks a texture from the view heap notes the slot and the frame in a buffer of ours (one store per pick), read back every other frame; with `VICTORY_QUEUE_STATS=1`, `stats: ahead_work` then knows which textures the card really sampled. Changes the translations (their own cache key: a full `./run.sh shaders` and warm the first time), and pixel programs lose early depth testing; for measuring only (off by default) |

## Presets

Preset files are in `presets/`. Select one with `VICTORY_PRESET` or in the `F1`
menu. Individual settings override it. Presets do not set the output resolution.

| Preset | Intended hardware | Ray tracing | FSR 4 |
|---|---|---|---|
| `potato` | 8 GB cards, slow CPUs | off | performance |
| `low` | 8-12 GB cards | off | performance |
| `medium` | 12-16 GB cards | off | balanced |
| `high` | 16 GB cards | off | quality |
| `ultra` | 16 GB+ cards | on | quality |

Every preset sets `VICTORY_FSR_4K`, which requires `CONSOLE=series-x` and
`./setup.sh fsr4`. Exact values are in the preset files.

Measured on a 16 GB AMD GPU, 8-core AMD CPU, 32 GB RAM at 1080p, runs of 3-5
minutes (empirical):

| Preset | Avg FPS | Median | Min 5 s |
|---|---:|---:|---:|
| potato | 45.0 | 45.0 | 15.7 |
| low | 39.5 | 40.9 | 23.2 |
| medium | 35.8 | 36.1 | 14.9 |
| high | 34.8 | 34.8 | 21.2 |
| ultra | 28.5 | 27.4 | 15.8 |

The route and sample count varied. "Min 5 s" is the worst 5-second window, not a
per-frame 1% low.

## Controls

A controller works, as does the keyboard while the window has focus.

| Keys | Controller |
|---|---|
| W/A/S/D, I/J/K/L | Left stick, right stick |
| Arrows | D-pad |
| Enter, Backspace, X, Y | A, B, X, Y |
| Q/E, Z/C | Shoulders, triggers |
| F/H | Stick clicks |
| Esc, Tab | Menu, View |

`VICTORY_KBM_PC=1` adds a PC-style keyboard and mouse layout. The full layout,
mouse-lock keys, DualSense/DualShock details and controller settings are in
[docs/CONTROLS.md](docs/CONTROLS.md).

## Benchmark

```sh
./run.sh play VICTORY_BENCH=rt
./run.sh play VICTORY_BENCH=nort
```

`rt` runs with ray tracing on, `nort` with it off. `VICTORY_BENCH_MINUTES` sets
the length: 1 to 240, default 5. The run uses Series X, FSR 4 Quality to
3840x2160, no frame generation, intro skipped and the full panel.
The `F1` menu's benchmark rows start the same run.

Enter (and the first controller's A) is pressed once a second from 5 to 65
seconds. The game closes after the requested time. For runs of 2 minutes or
more, stats leave out the first 60 seconds.

`screenshot.png`, `bench_stats.txt` and `bench_results.txt` are saved under
`local/benchmark/<date>-rt|nort/`. Reported figures are average, slowest and
quickest whole second, 1% low, peak video memory and working set; no frame-time
log is made. The game restarts with your settings; a crash also writes results
and restarts. Uploading to the [PortWatch](https://portwatch-vi.xyz/lab/#report)
form is manual.

## Diagnostics and development

Build the diagnostics profile with `PROFILE=diag ./build.sh`. Page sampling, RT
timestamps, capture/replay, shader optimization switches and the Xbox frame
comparison are documented in
[docs/DIAGNOSTICS.md](docs/DIAGNOSTICS.md).

`tools/session-fps.sh [log] [min-draws]` summarizes in-world `stats: frame`
samples.

## Troubleshooting: Wine crashes and freezes

A crash in `ntdll.dll` (`RtlWakeAddressSingle`, a read near null) or a random
freeze, minutes or hours in, points to a known Wine wait-on-address race. It is
fixed by Wine commit `81e52628b` (2026-10-14). `tools/wake-race.sh` tests
whether your Wine or Proton has the fix.

## Patches

Changes to Mesa, vkd3d-proton and Wine are in `patches/`. Edit under
`deps/<name>`, rebuild with `./setup.sh <name>`, and save with
`tools/patch.sh <name>`.

## Repacks and third-party distributions

This project does not collaborate with, endorse or support repacks that include
proprietary code, assets, keys or cracks. Such a package is not this project,
and problems it causes are out of scope. Do not ask for, link to or distribute
them.

If you share a build, share this repository's source only and let each user
supply their own copy. Do not put proprietary files in a release archive.

## Credits

[VIctory](https://github.com/Marvisak/VIctory) by Marvisak and contributors,
through [avatarmanz](https://github.com/avatarmanz/VIctory-7900XTX),
[fxceless](https://github.com/fxceless/victory-fork),
[DexNom](https://github.com/DexNom/VIctory),
[Belobug](https://github.com/Belobug/VIctory-Belobug-AMD),
[FQY55kai](https://github.com/FQY55kai/ZJOU-VICTORY),
[myokex](https://github.com/myokex/victory-amd),
[triippywhale](https://github.com/triippywhale/VIctory-7900XTX),
[trustno1-coder](https://github.com/trustno1-coder/VIctory-NVIDIA),
[PastiiJay](https://github.com/PastiiJay/klbf-lab), Geckomacabre,
cxy0072019-sketch and [gassy](https://codeberg.org/erry/coasting/src/branch/sex).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
