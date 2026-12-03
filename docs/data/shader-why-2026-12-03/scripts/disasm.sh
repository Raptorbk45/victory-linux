#!/bin/bash
# Desensambla el código nativo GFX10 de los contenedores de consola (.cdxil)
# con `victory.exe shader-info --disasm` (solo lee los archivos dados).
# Uso: disasm.sh <archivo.cdxil>...  -> imprime en stdout
set -u
X=/home/emilianolx/victorylinux/.scratch/victory-xmem
if ps -eo args | grep -i "victory\.exe" | grep -v grep >/dev/null; then
  echo "victory.exe corriendo: no se corre wine" >&2; exit 1
fi
source $X/env.sh
export WINEDLLOVERRIDES='mmdevapi=b;d3d12,d3d12core,dxgi=n;d3dcompiler_47=n,b;winemenubuilder.exe=d'
export VICTORY_CACHE_DIR='Z:\tmp\opencode\isa-why\cache' VICTORY_DATA_DIR='Z:\tmp\opencode\isa-why\data'
mkdir -p /tmp/opencode/isa-why/cache /tmp/opencode/isa-why/data
cd $X
args=()
for f in "$@"; do args+=("$(win "$f")"); done
timeout -k 5s 120s "$WINE_BIN" $X/target/x86_64-pc-windows-msvc/release/victory.exe shader-info --disasm "${args[@]}"
