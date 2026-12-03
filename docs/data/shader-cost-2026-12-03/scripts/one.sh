#!/bin/bash
# one.sh <indices> <log> [EXTRA_VAR=value ...]
# Runs `victory.exe warm --these <indices>` alone, with the environment of
# `run.sh warm` (copied from run.sh, which is not modified), except:
#   - VICTORY_CACHE_DIR / VICTORY_DATA_DIR: throwaway folders under /tmp/opencode/isa/work
#   - Mesa's disk cache off (and its folder a throwaway one), vkd3d's cache path a throwaway one
#   - RADV_DEBUG=shaderstats
# and inside a mount namespace where the whole repository is read-only but the
# Wine prefix (so nothing can write the real caches or the sources).
set -u
X=/home/emilianolx/victorylinux/.scratch/victory-xmem
W=${ISA_WORK:-/tmp/opencode/isa/work}
these=$1; log=$2; shift 2

if ps -eo args | grep -i "victory\.exe" | grep -v grep >/dev/null; then
  echo "victory.exe is running: not starting" >&2; exit 90
fi

source "$X/env.sh"
exe="$root/target/x86_64-pc-windows-msvc/release/victory.exe"

# --- as run.sh ---
vram_mb=0
for dev in /sys/bus/pci/devices/*; do
  if [ "$(cat "$dev/vendor")" = 0x1002 ] && [[ $(cat "$dev/class") = 0x03* ]]; then
    v=$(cat "$dev/mem_info_vram_total" 2>/dev/null)
    v=$(( ${v:-0} >> 20 ))
    if (( v > vram_mb )); then vram_mb=$v; fi
  fi
done
for k in $(env | grep -o '^VICTORY_[A-Z0-9_]*'); do unset "$k"; done
export VICTORY_BVH_IN_PLACE=1
export VICTORY_BVH_BUILDER=0 VICTORY_BVH_HARDWARE=0
export VICTORY_OUTPUT=1920x1080 VICTORY_FRAME_INTERVAL_MS=0
export VICTORY_SPLIT=1 VICTORY_PAGES=1
if (( vram_mb >= 10240 )); then
  quarter=$(( (vram_mb / 4 + 128) / 256 * 256 ))
  less=$(( vram_mb - 12288 ))
  export VICTORY_TITLE_CARD_MB=$(( less > quarter ? less : quarter ))
fi
export VICTORY_LOD_SCALE=0.35 VICTORY_SMALL_CULL=2.5 VICTORY_VEHICLE_LOD_BIAS=0.5
export VICTORY_AMBIENT=constant:0.8
export VICTORY_LATE_FENCE=1
export VICTORY_LOW_SHADOWS=1024 VICTORY_SHADOW_CASCADES=2 VICTORY_WORLD_DIST_SCALE=0.45
export VICTORY_LOW_VOLUMETRIC=1 VICTORY_VOLUMETRIC_QUALITY=2 VICTORY_TREE_QUALITY=2
export VICTORY_RESERVE_RELEASE=1
export WINEDLLOVERRIDES='mmdevapi=b;d3d12,d3d12core,dxgi=n;d3dcompiler_47=n,b;winemenubuilder.exe=d'
export VICTORY_GAME_DIR=$(win "$GAME")
export VICTORY_DXC=$(win "$root/deps/dxc") VICTORY_DXIL=$(win "$root/deps/dxc/dxil.dll")
if [ -f "$root/deps/fsr4/amd_fidelityfx_upscaler_dx12.dll" ]; then
  export VICTORY_FIDELITYFX_DIR=$(win "$root/deps/fsr4") FSR4_UPGRADE=1
fi
export DISABLE_LSFGVK=1
export WINEDEBUG=-all VKD3D_DEBUG=none VKD3D_SHADER_DEBUG=none DXVK_LOG_LEVEL=none
unset MLFG_UPGRADE FSR_FG_WATERMARK || true
export RADV_PERFTEST="${RADV_PERFTEST:+$RADV_PERFTEST,}nosam"
if [ -f "$root/run.conf" ]; then
  set -a
  source "$root/run.conf"
  set +a
fi
if [ "${CONSOLE:-series-s}" = series-s ] && [ -n "${VICTORY_FFX_SCALE+x}" ]; then
  unset VICTORY_FFX_SCALE
fi
if [ "${VICTORY_NATIVE_COMPUTE:-}" = 1 ] && [ -z "${VICTORY_NATIVE_COMPUTE_ONLY:-}" ]; then
  export VICTORY_NATIVE_COMPUTE_ONLY=$(win "$root/config/native-compute.txt")
fi

# --- what differs from run.sh ---
export VICTORY_CACHE_DIR=$(win "$W/cache") VICTORY_DATA_DIR=$(win "$W/data")
export MESA_SHADER_CACHE_DIR=$W/mesa-cache MESA_SHADER_CACHE_DISABLE=true
export VKD3D_SHADER_CACHE_PATH=$W/vkd3d-cache
export RADV_DEBUG=shaderstats
for kv in "$@"; do case "$kv" in *=*) export "$kv";; esac; done

cd "$root"
export ISA_X=$X ISA_W=$W ISA_EXE=$exe ISA_THESE=$these
timeout -k 5 ${ISA_TIMEOUT:-300} unshare -rnm --propagation private bash -c '
  set -e
  mount --bind "$ISA_X/local/prefix" "$ISA_W/prefix-hold"
  mount --bind "$ISA_X" "$ISA_X"
  mount -o remount,bind,ro "$ISA_X"
  mount --bind "$ISA_W/prefix-hold" "$ISA_X/local/prefix"
  cd "$ISA_X"
  for d in local/cache local/cache/pipelines local/cache/shaders local/mesa-cache local/vkd3d-cache local/data crates apps; do
    if [ -w "$ISA_X/$d" ]; then echo "$d is writable: not starting" >&2; exit 91; fi
  done
  if [ ! -w "$ISA_X/local/prefix" ]; then echo "the prefix is not writable" >&2; exit 92; fi
  set +e
  exec "$ISA_X/tools/play-wine.sh" "$ISA_EXE" warm --these "$ISA_THESE"
' > "$log" 2>&1
code=$?
echo "exit $code" >> "$log"
exit $code
