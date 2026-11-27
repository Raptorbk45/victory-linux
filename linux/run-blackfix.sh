#!/usr/bin/env bash
set -uo pipefail
ROOT=/home/emilianolx/victorylinux
SAVES=$ROOT/.wine-victory/drive_c/users/emilianolx/AppData/Local/victory/data/7952987A/saves
rm -rf "$SAVES"; mkdir -p "$(dirname "$SAVES")"; cp -a saves-baseline "$SAVES"
cd "$ROOT" || exit 1
export WINEPREFIX=$ROOT/.wine-victory WINEDEBUG=-all WINEDLLOVERRIDES='d3d12=n,b;d3d12core=n,b;dxgi=n,b;d3dcompiler_47=n,b' VKD3D_DEBUG=none VICTORY_LOG=victory_gpu=info
export VICTORY_TEXTURE_NO_WAIT=1 VICTORY_RELAY=2 VICTORY_WIDE_BACK=1 VICTORY_CARD_REHASH_RUNS=1
export VICTORY_JOIN_COPIES=1 VICTORY_INDIRECT_WINDOW=1 VICTORY_RELAY_COPY=1 VICTORY_CARD_STEPS=2
export VICTORY_INDIRECT_BATCH=2 VICTORY_MAP_THREADS=1 VICTORY_CARD_AWAKE=1
export VICTORY_SHOW_AFTER=1 VICTORY_AMBIENT=0.8
export VICTORY_THIN=1 VICTORY_CARD_ROOM_FOR_TARGETS_MB=1280 VICTORY_JOIN_PARTS=8 VICTORY_UPLOAD_AHEAD=1 VICTORY_PIPELINE_BOOK=1
export VICTORY_PORT_CBV=1 VICTORY_PORT_GUARD=1 VICTORY_PORT_JOURNAL=1
export VICTORY_RESIDENCY=1 VICTORY_FALLBACK_HEAPS=1 VICTORY_LEVELS_ON_DEMAND=1 VICTORY_CARD_BUFFERS_MIN_KB=64
exec wine "$ROOT/.toolchain/target-avanew/x86_64-pc-windows-msvc/release/victory.exe" \
  run 'Z:\home\emilianolx\victorylinux\game\game_scarlett_master.exe' --console series-s --execute
