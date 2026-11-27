# VIctory on Linux (CachyOS, plain Wine + vkd3d-proton)

The setup behind `run-blackfix.sh`: about 7 fps in the world (Series S), textures
correct, on an RX 7700 XT (RDNA3) under Wine 11.22 + vkd3d-proton built from
source + DXVK (dxgi) + winetricks d3dcompiler_47.

## Runners

- `run-blackfix.sh` — **the best one**: the coolfox preset, `--console series-s`
  and `VICTORY_CARD_ROOM_FOR_TARGETS_MB=1280` (the black-texture fix from
  avatarmanz/VIctory-7900XTX#407: the 3 GB reserve for render targets kept
  textures picked by index from being made).
- `run-ava-coolfox.sh` — the same preset on Series X (about 6 fps).

## The view-tree wineserver (the biggest single win)

The stock `wineserver` keeps each process's mapped views in a plain list, so
every `map_view`/`unmap_view` is O(views): it took **75% of a core** and was
never on the profiler's radar. The view-tree patch
(CachyOS/wine-cachyos#50, `viewtree.patch` here) keeps a tree by base address
and took it to **5.5%**.

Build it for the system Wine's version (11.22 here):

```bash
curl -LO https://dl.winehq.org/wine/source/11.x/wine-11.22.tar.xz
tar xf wine-11.22.tar.xz && cd wine-11.22
patch -p1 --fuzz=3 < ../viewtree.patch   # applies with offsets/fuzz to 11.22
./configure --disable-tests --enable-win64
make -C server wineserver
sudo cp /usr/bin/wineserver /usr/bin/wineserver.stockbak
sudo cp server/wineserver /usr/bin/wineserver   # 64-bit; wine loads this one
```

Restore with `sudo cp /usr/bin/wineserver.stockbak /usr/bin/wineserver`.
A Wine package update overwrites it.

## The ANONONLY shim (the in-place constants heap)

`VICTORY_PORT_CONSTANTS=1` opens the title's constants heap on a section view
in place. Under RADV libdrm asks the kernel for anonymous memory only
(`AMDGPU_GEM_USERPTR_ANONONLY`), so the import is refused and the world renders
black. `anononly_shim.c` is an `LD_PRELOAD` shim that clears that flag in the
`DRM_IOCTL_AMDGPU_GEM_USERPTR` ioctl:

```bash
gcc -shared -fPIC -o anononly_shim.so anononly_shim.c -ldl
```

Then `LD_PRELOAD=$PWD/anononly_shim.so` when running. Graphics are correct with
it, but the in-place path gave no frame-rate gain (CPU-bound, and the copies it
saves are cheaper than the PCIe traffic it adds).

## What was ruled out (see the .md files)

Proton (0 fps), the in-place path (no gain), descriptor caching (already
effective: 1-4k Create*View a frame), the Vice-Tay panel (Windows-only), the
snapshot lock (rdna already has it), FSR 4 (the DLL refuses the adapter under
vkd3d-proton; 3.1.6 looks the same and is slower), the NVIDIA megafork's card
buffer settings (more PCIe traffic on a 12 GB card, net negative), and the
holes answer cache (hangs on loading screens).
