# VIctory on Linux (CachyOS, plain Wine + vkd3d-proton)

**Current setup: 24.3 fps average in the Jason shootout, 30 fps in the window
scene — Series S 720p → 1080p with FSR 4, no ray tracing.**

## Hardware

- **Ryzen 5 5600X** (6C/12T), 32 GB DDR4, **Radeon RX 7700 XT** (RDNA3, 12 GB)
- **CachyOS**, kernel **7.3.4**, Hyprland/Wayland + XWayland
- Wine + vkd3d-proton (built from source) + DXVK (dxgi)

## The config (the 30 fps one)

```sh
EXE=target/x86_64-pc-windows-msvc/release/victory.exe
./run.sh play VICTORY_FRAME_INTERVAL_MS=0 VICTORY_TITLE_CARD_MB=3072 \
  VICTORY_SPLIT=1 VICTORY_BVH_HARDWARE=0 VICTORY_PAGES=1 \
  VICTORY_FFX_SCALE=0.667 VICTORY_TITLE_FPS=60
```

What each piece does:

- **The split** (`VICTORY_TITLE_CARD_MB=3072` + `VICTORY_SPLIT=1`): the title's
  memory lives on the card for the ranges the card reads by address — the
  upstream issue #14 root cause (22 → 30 fps).
- **The page mover** (`VICTORY_PAGES=1`): the pages are freed — the title's VRAM
  went from 3,053 MB to 144 MB.
- **The pipeline queue** (`23d9ce8`): the host pipelines are queued when the
  title records the bind instead of waiting at the first draw — the hitches
  over 100 ms: 174 → 6 (-96%).
- **FSR 4** (`VICTORY_FFX_SCALE=0.667`): the Series S 720p → 1080p.
- **`VICTORY_TITLE_FPS=60`**: kills the 2 s outliers (the worst frame 2,020 →
  166 ms).
- **No ray tracing** (`VICTORY_BVH_HARDWARE=0`).

## Runners

- `run-blackfix.sh` — the coolfox preset, `--console series-s` and
  `VICTORY_CARD_ROOM_FOR_TARGETS_MB=1280` (the black-texture fix from
  avatarmanz/VIctory-7900XTX#407: the 3 GB reserve for render targets kept
  textures picked by index from being made).
- `run-ava-coolfox.sh` — the same preset on Series X.

## The view-tree wineserver (the biggest single win)

The stock `wineserver` keeps each process's mapped views in a plain list, so
every `map_view`/`unmap_view` is O(views): it took **75% of a core**. The
view-tree patch (CachyOS/wine-cachyos#50, `viewtree.patch` here) keeps a tree
by base address and took it to **5.5%**.

Build it for the system Wine's version:

```bash
curl -LO https://dl.winehq.org/wine/source/11.x/wine-11.22.tar.xz
tar xf wine-11.22.tar.xz && cd wine-11.22
patch -p1 --fuzz=3 < ../viewtree.patch
./configure --disable-tests --enable-win64
make -C server wineserver
sudo cp /usr/bin/wineserver /usr/bin/wineserver.stockbak
sudo cp server/wineserver /usr/bin/wineserver
```

## What was ruled out (see the .md files)

Proton (0 fps), the in-place path (no gain), descriptor caching (already
effective), the Vice-Tay panel (Windows-only), the snapshot lock (rdna already
has it), the NVIDIA megafork's card buffer settings (more PCIe traffic on a
12 GB card, net negative), and the holes answer cache (hangs on loading
screens). FSR 4 **does** work now (the upstream port); it refuses the adapter
only on the old DLL path.
