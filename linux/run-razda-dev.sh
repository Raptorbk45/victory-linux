#!/bin/bash
export WINEPREFIX=/home/emilianolx/victorylinux/.wine-victory
export WINEDLLOVERRIDES='d3d12=n,b;d3d12core=n,b;dxgi=n,b;d3dcompiler_47=n,b'
export WINEDEBUG=-all
export VKD3D_DEBUG=none
export GAME_DIR=/home/emilianolx/victorylinux/game
export GAME_EXE='Z:\home\emilianolx\victorylinux\game\game_scarlett_master.exe'
export RUNNER=wine
export XEN_PROFILE=safe
export XEN_FRAMEGEN=0
cd /home/emilianolx/victorylinux/.scratch/razda4a
export WINEFSYNC=1
export WINENTSYNC=1
exec ./launch-dev.sh
