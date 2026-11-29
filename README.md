# VIctory HLE port on Linux (CachyOS)

A Linux-native run of an Xbox Series title's HLE compatibility layer, on
CachyOS + Wine, targeting the maximum frame rate on an RX 7700 XT.

**This repository contains no game files, code or assets.** You need your own
copy of the game. It is not affiliated with or endorsed by the game's developer
or publisher.

## The goal

Run the title natively on Linux at the highest frame rate the CPU allows, with
correct graphics (no black textures, no dropped geometry). The way there is a
translation layer (VIctory HLE → DXIL → host D3D12 via vkd3d-proton), not a
full emulator, so the whole game logic runs on the host CPU.

## Where it stands (2026-11-29)

Tested on one machine: CachyOS, Ryzen 5 5600X (6C/12T), 32 GB RAM, RX 7700 XT
(RADV, 12 GB), Wine 11.22.

| | |
|---|---|
| Build | RAZDA4A-XEN `best-cpu` (best + CPU optimizations + "WHAT LIMITS FPS" advisor) |
| Stack | Wine 11.22 + vkd3d-proton (built from source) + DXVK |
| Env | `THIN_THREADS=6 LAND_THREADS=3 SKIP_PIPELINES= WC_KEEP_STORES=1 TEXTURE_MAX_SIZE=2048` |
| Native FPS | ~15, fluid, graphics correct |
| 1% low | stable, no hitches after shader warm-up |

## The bottleneck (measured end-to-end)

The on-screen advisor says **`CPU IS THE LIMIT: GPU 40 OF 74 MS`** — the GPU is
~54% idle. The submit thread's `preparing` (~50 ms) breaks down as:

- `copies` ~30 ms = the six `victory-wide` threads **starving** (1.6-2.8% CPU
  each). A microbenchmark does the same copy in **3.4 ms**, so the gap is
  **8-9×** from thread starvation, not from bandwidth.
- `heap buffers` ~12 ms.

Windows reaches ~30 fps only via **frame generation**; its native frame is also
~15 fps (64-69 ms real frame per the upstream benchmark). The starvation is not
fixable from the emulator (`SetThreadPriority` is a no-op under Wine) nor with
`nice`. Wine 11.22 already uses `userfaultfd` + `PAGEMAP_SCAN` for write-watch
(no page-fault overhead), so that is not the cost either.

## What was tried (all measured, all documented)

- **Proton-CachyOS**: compiled the view-tree wineserver for its protocol (933),
  made it draw (root signature fixed), and fixed the RADV crash — but it runs
  ~9 fps (its vkd3d/DXVK stack is slower). Discarded.
- **Wave 14.1**: 0 dropped draws, but black textures + ~15 fps. Discarded.
- **CPU optimizations** (thread affinity, AVX2, lean compares, WC_KEEP_STORES):
  cherry-picked onto `best` → fluid, no black, same fps.
- **Write-watch / Wine patches / priority / nice**: no measurable gain.

Every number and every discarded experiment is in
**[`linux/RAZDA4A-XEN.md`](linux/RAZDA4A-XEN.md)** — the build recipe, the
Proton wineserver 933, the RADV crash diagnosis, and the full fps investigation.

## Reproducing

```bash
cd .scratch/razda4a-dev        # RAZDA4A-XEN source, branch best-cpu
# build (znver3) and run under Wine 11.22:
./run-razda-dev.sh             # the runner in the repo root
```
