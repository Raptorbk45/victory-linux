#!/bin/bash
W=/home/emilianolx/.local/share/Steam/compatibilitytools.d/Proton-CachyOS-viewtree
ROOT=/home/emilianolx/victorylinux/.scratch/razda4a
cd "$ROOT"
export WINEPREFIX=/home/emilianolx/victorylinux/.proton-razda/pfx
export PATH="$W/files/bin:$PATH"
export WINEDLLOVERRIDES='d3d12=n,b;d3d12core=n,b;dxgi=n,b;d3dcompiler_47=n,b'
export VKD3D_CONFIG=descriptor_heap
export WINEDEBUG=-all
export GAME_DIR=/home/emilianolx/victorylinux/game
export GAME_EXE='Z:\home\emilianolx\victorylinux\game\game_scarlett_master.exe'
# source las vars del launcher (ROOT ya fijado arriba)
source <(grep '^export ' launch-dev.sh)
# overrides despues del source
export VICTORY_LOG=victory_gpu=info
export VICTORY_FSR_PC=0
export VICTORY_SKIP_PIPELINES=d4111a6e6ea49d91,c0a7fe77b1862e10
export VICTORY_LATE_WAIT=0
export VICTORY_THIN_THREADS=6
export VICTORY_LAND_THREADS=3
exec "$W/files/bin/wine" victory-dev.exe run --console series-s "$GAME_EXE" --execute 2> /home/emilianolx/victorylinux/runs/victory-direct.log
