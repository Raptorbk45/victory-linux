#!/bin/bash
export VKD3D_CONFIG=descriptor_heap
export SteamGameId=0
export STEAM_COMPAT_DATA_PATH=/home/emilianolx/victorylinux/.proton-razda
export STEAM_COMPAT_CLIENT_INSTALL_PATH=/tmp
export PROTON="/home/emilianolx/.local/share/Steam/compatibilitytools.d/Proton-CachyOS-viewtree/proton"
export GAME_DIR=/home/emilianolx/victorylinux/game
export GAME_EXE='Z:\home\emilianolx\victorylinux\game\game_scarlett_master.exe'
cd /home/emilianolx/victorylinux/.scratch/razda4a
sed 's|^exec \$RUNNER |exec "$PROTON" run |' launch-dev.sh > launch-proton.sh
chmod +x launch-proton.sh
export WINEDLLOVERRIDES="d3d12=n,b;d3d12core=n,b;dxgi=n,b;d3dcompiler_47=n,b"
export PROTON_LOG=1
export WINEDLLOVERRIDES="d3d12=n,b;d3d12core=n,b;dxgi=n,b;d3dcompiler_47=n,b"
export PROTON_LOG_DIR=/home/emilianolx/victorylinux
export PROTON_FSR4_UPGRADE=0
export VICTORY_FSR_PC=0
export VICTORY_LATE_WAIT=0
exec ./launch-proton.sh
