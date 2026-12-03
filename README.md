# VIctory xmem

[VIctory](https://github.com/Marvisak/VIctory) on Linux with an AMD card.
A patched RADV maps the title's memory straight into the GPU, the way the
console shares it, so nothing is copied back and forth every frame.

No game files in here. Bring your own dump.

## Status (2026-12-03)

**About 29 fps in the boat and jail scenes and 21 to 24 fps in the Jason
shootout** with the defaults of `run.sh` — the Series S profile, 720p → 1080p
with FSR 4, the title's LOD and engine settings lowered, no ray tracing. Runs
on the Series S profile have gone from 27 to 34.5 fps of median in the boat
and jail scenes; the 34.5 (30 fps or more in 89 % of its seconds) was one run
of four minutes that has not come again, and why it was faster is not known.
The shootout (5,000 to 6,200 draws a frame): 22.7 fps at 5,000 to 6,000
draws, 20.6 above, 5.0 frames over 50 ms a second.

Tested on: Ryzen 5 5600X (6C/12T), 32 GB DDR4, **Radeon RX 7700 XT**
(RDNA3, 12 GB), CachyOS (kernel 7.3.4), Hyprland/Wayland, Wine + vkd3d-proton.

What made it: the split (`VICTORY_TITLE_CARD_MB=3072` + `VICTORY_SPLIT=1`, the
upstream issue #14 fix), the page mover (`VICTORY_PAGES=1`, the title's VRAM
3,053 → 144 MB), the pipeline queue (`23d9ce8`, the hitches over 100 ms: 174 →
6), the Series S profile (`CONSOLE=series-s`: a lighter frame) and the title's
own LOD settings (`VICTORY_LOD_SCALE=0.35`, `VICTORY_SMALL_CULL=2.5`,
`VICTORY_VEHICLE_LOD_BIAS=0.5`: fewer draws and far fewer long frames). Ray
tracing off. Since 3 December also the title's engine settings of upstream
pull request 211 (shadow map 1024, two cascades, world distance 0.45,
volumetrics and trees a tier down) and `VICTORY_LATE_FENCE=1`: nothing that
can be measured in the boat and jail scenes, fewer long frames in the
shootout than in the one earlier run that reached it (which was on the
Series X profile, so the two are not told apart).

Where the ceiling is: the shaders as they run on the card have 3 to 4 times
the instructions of the console's originals (a median of 3.84 over the 73
most used in a frame, 2.89 over their pixel shaders):
`docs/shader-cost-2026-12-03.md`.

`run.sh` sets all of it by default now (see "Defaults"). What was measured,
what was ruled out and what is still open (trees and grass that flicker,
host copies of textures let go with room on the card):
`docs/profiling-2026-12-02.md`.

## Run

```sh
./setup.sh
echo 'GAME=/path/to/your/dump' > run.conf
./run.sh shaders
./run.sh play
```

`setup.sh` fetches and builds Mesa, vkd3d-proton, a wineserver for your Wine,
the Windows SDK and VIctory itself. It names any tool it misses.
Saves, caches and logs stay in `local/`.

## Defaults

`run.sh play` runs with what played best on the machine above. `run.conf`
and `VAR=value` arguments replace any of it.

| Default | Why |
|---------|-----|
| `CONSOLE=series-s` | The Series S profile, a lighter frame than Series X (`CONSOLE=series-x` for that one). `VICTORY_FFX_SCALE` is left out on it: the title renders at 2/3 by itself and another scale crashes it (upstream issue #140) |
| `VICTORY_OUTPUT=1920x1080` | 1080p out, 720p rendered |
| `VICTORY_BVH_BUILDER=0`, `VICTORY_BVH_HARDWARE=0` | No ray tracing |
| `VICTORY_AMBIENT=constant:0.8` | A constant in place of the indirect light the title traces rays for. Unset, the program puts its own estimate from the frame there at 0.8 (`VICTORY_AMBIENT=0.8` for that one, `0` for the title's own output). The one run where faces did not come out black or green at times had the constant (and `VICTORY_IN_PLACE_ALONE=wrote`; the two are not told apart). The runs with the constant were 3 to 5 ms a frame slower at the same draws than the fastest run with the estimate, and no slower than the other run with the estimate: whether the constant costs frame time is not measured |
| `VICTORY_SPLIT=1`, `VICTORY_PAGES=1` | The split and the page mover |
| `VICTORY_TITLE_CARD_MB` by the card | A quarter of the card's memory (3,072 MiB on a 12 GiB card, where it was measured), or the card less 12 GiB where that is more (4,096 on 16 GiB, 12,272 on 24 GiB; neither measured here). Not set on a card under 10 GiB: the program's own rule, 1 GiB, holds there. A value in `run.conf` or after the mode replaces it |
| `VICTORY_LOD_SCALE=0.35`, `VICTORY_SMALL_CULL=2.5`, `VICTORY_VEHICLE_LOD_BIAS=0.5` | The title's LOD settings: fewer draws, more pop-in (`1`, `1` and `0` are the title's own) |
| `VICTORY_LOW_SHADOWS=1024`, `VICTORY_SHADOW_CASCADES=2`, `VICTORY_WORLD_DIST_SCALE=0.45`, `VICTORY_LOW_VOLUMETRIC=1`, `VICTORY_VOLUMETRIC_QUALITY=2`, `VICTORY_TREE_QUALITY=2` | The title's engine settings, the "medium" of upstream pull request 211: a smaller shadow map, two shadow cascades of four, nearer LOD distances, lighter volumetrics and trees. An empty value (`VICTORY_LOW_SHADOWS=`) leaves one at the title's own |
| `VICTORY_LATE_FENCE=1` | Upstream pull request 212 (`0` turns it off) |
| `VICTORY_RESERVE_RELEASE=1` | The room kept for render targets goes back to textures 20 s into the world: some 1.9 GB more of textures on a 12 GiB card with the Series S profile, fewer long frames in the shootout (`0` turns it off) |
| `VICTORY_FRAME_INTERVAL_MS=0` | No frame limit of ours (`33.333` for a steady 30) |

The runs measured also had, in the title's own `settings.xml`
(`local/data/<title>/storage/settings/`, edited with the title closed),
`rtDynamicShadows` at `false` and `desiredFPS` and `frameRateLimit` at 60.
Nothing sets those for you, and with `VICTORY_FRAME_INTERVAL_MS=0` the frame
rate ones change nothing.

The settings below that say "off by default" speak of the program: `run.sh`
turns on the ones in this table.

## The cores and threads

The translating threads are one per logical processor, 12 at most:
`VICTORY_THIN_THREADS=<n>` (1 to 64) sets another count without a rebuild.
The 12 were measured best on a Ryzen 5 5600X (6C/12T, all of its logical
processors; commit `754cbb0`, 10 -> 12). More than 12 has not been measured
on any processor: with more cores, try your count and compare. If the
title's own recording threads are starved of CPU, lower it. The log says the
count at start (`list translation: the translating threads`).

The streaming threads are a setting: `VICTORY_DSTORAGE_WORKERS` (default: one
per processor, 8 at most).

The first `play` prepares every pipeline from your dump before the game opens:
several minutes and about 6 GiB of cache. If you interrupt it, run `play` again
and it resumes.

Settings go after the mode, or in `run.conf`:

| Setting | Effect |
|---------|--------|
| `CONSOLE=series-s` | Series S profile |
| `VICTORY_OUTPUT=2560x1440` | Render size |
| `VICTORY_FULLSCREEN=1` | Borderless full screen |
| `VICTORY_FULLSCREEN_RES=2560x1440` | Its size, if not the screen's |
| `VICTORY_BVH_BUILDER=0` | No ray tracing |
| `VICTORY_BVH_HARDWARE=0` | Ray tracing without the card's own node test |
| `VICTORY_PAGES=0` | Title memory stays where it starts, RAM or card |
| `VICTORY_TITLE_CARD_MB=3072` | The card's memory title memory may take, in MiB (default: the card less 12 GiB, at least 1 GiB) |
| `VICTORY_SPLIT=1` | With page moving: no pool starts on the card whole, only pages the card reads go up. Off by default |
| `VICTORY_WC_PARTS=1` | With page moving: pages the title has only in write-combined parts of its reservations (its constant ring) go to the card as the card reads them, whatever its CPU writes there. The `page residency` line says how many MB they are and how many are on the card. Off by default |
| `VICTORY_UM_CENSUS=1` | A census line every 10 s: each pool's pages by who reaches them (card, title, us). Off by default |
| `VICTORY_CARD_PULL=0` | The CPU reads title memory on the card itself (about 100 MB/s) instead of by the card's copies |
| `VICTORY_CARD_PULL_BUSY_KB=1024` | While the card is busy with the game's lists, its own copies read back only reads of this many KiB or more and the CPU reads the rest (default 1024). `32`: every read of 32 KiB or more goes by the card's copies, as before |
| `VICTORY_CARD_PULL_WAIT_MS=2000` | How long a read waits for one of the card's own copies before the CPU takes over for the rest of the run (default 2000, 10 to 10000) |
| `VICTORY_PIPELINE_KICK=0` | A pipeline met for the first time starts at its first draw, as before, not when the title binds it in a list it is recording |
| `VICTORY_PIPELINE_BOOST=0` | The workers make a pipeline the frame waits for at their lowest priority, as before |
| `VICTORY_PIPELINE_WAIT_MS=500` | How long a frame's draws wait for pipelines met for the first time before they are dropped until made (default 500). Lower: shorter hitches, and what is new appears some frames late |
| `VICTORY_QUIET_WAITS=count` | The title's waits (barriers) that have nothing to wait for. `count`: only counted, in a `quiet waits` line each second. `idle`: left out when no work of the stages they name was recorded since the list's last wait for them. `read`: also when they wait only for earlier shader stores, nothing stored since, and only reads follow. `1`: also when writes follow (Darner's `DARNER_QUIET_WAITS`, with waits that order earlier reads kept). Off by default |
| `VICTORY_CARD_POOL=1` | Device-local buffers of 256 KiB or less are placed together in 4 MiB heaps instead of taking 256 KiB of the card each (upstream #110, where it is on by default). Off by default |
| `VICTORY_BC7_DICTIONARY=1` | BC7 dictionary entries read as BCPack.dll reads them (upstream b73c5c5, where it is on by default: 2.1 of the title's 2.9 million BC7 blocks came out one pixel off without it). Off by default |
| `VICTORY_LOD_SCALE=0.35` | How far detailed models reach: 1.0 (the title's) is 1,000 m, 0.1 is 145 m. 0.05 to 1.0; fewer draws, more pop-in. Off by default |
| `VICTORY_SMALL_CULL=2.5` | Small objects go sooner the higher it is (the title's 1.0; 0.25 to 128). Off by default |
| `VICTORY_VEHICLE_LOD_BIAS=0.5` | Simpler distant vehicles the higher it is (the title's 0.0; -2 to 4). Off by default |
| `VICTORY_SHADER_OPT=191` | The translator's usual passes (63, the default) plus the experimental reuse of dominated raw buffer loads across blocks (upstream fd19a20). The shader cache keys include it: every pipeline is prepared again. Off by default |
| `VICTORY_PAGES_SEEN=1` | Also move to the card title pages it was only shown, never read hot (off: they filled VRAM at 8 MB/s) |
| `KEEP_FREE=4096` | MiB of RAM left to the rest of the system (default 8192); the game gets what is available less this, and stutters under 12 GiB |
| `VICTORY_FSR_4K=performance` | FSR 4 to 4K, after `./setup.sh fsr4` |
| `VICTORY_SKIP_BINK=1` | Skip the title's movies that play once (logos, intro); `all` skips the looping menu backgrounds too (they stay dark). Off by default |
| `VICTORY_DSTORAGE_WORKERS=3` | How many threads unpack what the title streams in (default: one per processor, 8 at most) |
| `VICTORY_DSTORAGE_PRIORITY=0` | Their priority, -2 to 2 (default -1, below normal) |
| `VICTORY_IN_PLACE_ALONE=wrote` | An indirect draw or dispatch whose arguments are read in place lets go of the batch of clamped arguments open in its list when a shader that writes buffers was recorded after it, and a new one is clamped there (upstream pull request 121). `1`: no batch at all for them. It cost 3 to 6 ms a frame here and did not settle the flicker of trees and grass. Off by default |
| `VICTORY_STRANDS_HEAT=1` | The two buffers the hair program (`CS_InterpolateStrands`) picks from the view heap are heated, so their pages go to the card. With those pages on the card its dispatches went from 3-5.6 ms to 0.4-0.7 ms in RGP; the frame did not change. Off by default |
| `VICTORY_QUIET_WAITS=none` | A measurement: every wait of the title is left out, whatever it waits for. The picture breaks |
| `VICTORY_WAIT_CENSUS=1` | With `VICTORY_QUIET_WAITS=count`: every 10 s a `wait census` line, the title's waits by the programs recorded before and after them |
| `VICTORY_SKIP_FAMILIES_FILE=<file>` | A measurement: the file holds beginnings of the title's program names (`CS_RaytracingResolve`, `MS_VS_CascadeShadows`) between commas or lines; it is read again every second and the draws and dispatches of the pipelines named so are left out meanwhile. For telling what each family costs a frame with the game running and the camera still |
| `VICTORY_LATE_FENCE=1` | A queue that waits for a fence whose signal is already in the host queue's line goes behind it instead of waiting for the card to run it (upstream pull request 212: 1 % low 16-17 to 19.7 fps on an RX 7800 XT). Off by default |
| `VICTORY_LOW_SHADOWS=1024` | The shadow map's size: 512, 768, 1024, 1280, 1536 or 2048. This row and the seven below are the title's own settings patched at load (upstream pull request 211), off by default |
| `VICTORY_SHADOW_CASCADES=2` | Shadow cascades in use, 1 to 3 (the title's 4) |
| `VICTORY_SHADOW_DIST=low` | The extended and four-cascade shadow distances at zero |
| `VICTORY_GRASS_SHADOWS=0`, `VICTORY_SHADOW_EXTRAS=0` | No grass shadows; no alpha-tinted and particle shadows |
| `VICTORY_LOW_VOLUMETRIC=1`, `VICTORY_VOLUMETRIC_QUALITY=2` | A 128-pixel volumetric and reflection map; the raymarch and lighting quality tiers, 0 to 3 |
| `VICTORY_TREE_QUALITY=2`, `VICTORY_TREE_TESS=0`, `VICTORY_FOLIAGE_TIER=0` | The tree LOD tier, 0 to 3; no tree tessellation; the lowest foliage distance tier |
| `VICTORY_TESS_LOW=1`, `VICTORY_ITER_TIER=0` | Tessellation and deep surfaces at Low; the subsystems' iteration counts at Low |
| `VICTORY_WORLD_DIST_SCALE=0.45` | The world's LOD distances scaled, 0.05 to 1.0 |
| `VICTORY_RESERVE_RELEASE=1` | The room kept for render targets (3 GiB less what they hold) goes back to textures once the world has been drawn for 20 s and the targets have not grown for 20 s, for good. Without it the room comes back only when the targets hold 1.5 GiB, which the Series S profile's never do (upstream pull request 216, its first switch). One run with it: `docs/profiling-2026-12-02.md`. Off by default |
| `VICTORY_THIN_THREADS=8` | The translating threads, 1 to 64 (default: one per logical processor, 12 at most). `1` translates the title's lists one after another on one thread |
| `MUTE=1` | No sound |

## Patches

`patches/` holds what changes in Mesa, vkd3d-proton and Wine
(`<name>.<submodule>.patch`: in a submodule of it). Edit under
`deps/<name>`, rebuild with `./setup.sh <name>`, save with
`tools/patch.sh <name>`.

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
cxy0072019-sketch and [gassy](https://codeberg.org/erry/coasting/src/branch/sex) for being a larper

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
