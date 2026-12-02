# RAZDA4A XEN en Linux + Wine (el mejor build, 28-nov-2026)

## Resultado

**16–24 fps** (pico 24.1, media ~18) en el mundo, **0 errores**, 0 pipelines "not made",
VRAM 9.7/11.0 LOCAL + SHARED 2.1 GiB, caras correctas, iluminación correcta.

| Métrica | ava (blackfix) | AnyXboxX (Vice-Tay) | **RAZDA4A XEN** |
|---|---|---|---|
| fps | 7–10 | ~6 | **16–24** |
| VRAM | 12.4–14.3 (over) | 10.3/11.2 | **9.7/11.0** |
| SHARED | 5.4–5.9 | 4.3–5.0 | **2.1** |
| Iluminación | oscura | buena | buena |
| Caras | rota | ok | **ok (fix)** |

## Qué se usó

- Repo: `crossducking/RAZDA4A-XEN` (branch `main`, binario prebuilt `RAZDA4A_XEN.exe`).
- Base: Vice-Tay + los fixes de 16 GB RAM / 6 núcleos / 8–16 GB GPU (nuestra 5600X + 7700 XT encaja).
- Corrido con **nuestro Wine 11.22 + vkd3d-proton** (prefix `.wine-victory`).
  El `D3D12/D3D12Core.dll` del repo (Agility SDK de Windows) se ignora por los
  `WINEDLLOVERRIDES='d3d12=n,b;d3d12core=n,b;dxgi=n,b;d3dcompiler_47=n,b'`.

## El fix que hace la diferencia (la cara de Lucia)

El launcher Linux setea `VICTORY_SKIP_PIPELINES=240cb516c1af0bc3` — el skip del
shader que **crashea el compilador del driver en RDNA4**. Nuestra **RX 7700 XT es
RDNA3**: ese shader compila bien, y saltearlo dejaba a Lucia sin cara.
En `launch_linux_proton.sh`: `export VICTORY_SKIP_PIPELINES=` (vacío).

## Cómo correrlo

```bash
# 1. clonar
git clone --depth 1 --branch main https://github.com/crossducking/RAZDA4A-XEN.git ~/.scratch/razda4a
cd ~/.scratch/razda4a
# 2. quitar el skip de RDNA4 (nuestra GPU es RDNA3)
sed -i 's/^export VICTORY_SKIP_PIPELINES=.*/export VICTORY_SKIP_PIPELINES=/' launch_linux_proton.sh
chmod +x launch_linux_proton.sh
# 3. correr con nuestro env (run-razda.sh en la raiz del proyecto)
./run-razda.sh
```

`run-razda.sh` setea: `WINEPREFIX=.wine-victory`, los `WINEDLLOVERRIDES` (vkd3d),
`GAME_DIR`, `GAME_EXE=Z:\...\game\game_scarlett_master.exe`, `RUNNER=wine`,
`XEN_PROFILE=safe`, `XEN_FRAMEGEN=0`.

## Notas

- **Primer arranque**: cache de shaders frío (el launcher escribe en `razda4a/cache`;
  `warm_shaders.bat` o una segunda corrida lo calienta). Del segundo arranque en
  adelante es parejo.
- El panel (F3) sale **top-right** (`VICTORY_PANEL_POS=top-right`) y muestra
  VRAM LOCAL/SHARED, BUDGET, threads de submit/landing y el fps.
- El env del launcher está tuneado para 6 núcleos: `VICTORY_THIN_THREADS=4`,
  `VICTORY_LAND_THREADS=3`, `VICTORY_SWEEP_ASYNC=1`, `VICTORY_CARD_STEPS=2`,
  `VICTORY_RELAY=2`, `VICTORY_LIBRARY_STORE_LATER=1`, `VICTORY_WC_NO_BACK=1`.
- Su README reporta: copy-back 27.0 → 0.5 MB/frame, `preparing` 45.8 → 32–35 ms,
  heap buffers 821 → 33.8 ms, Shared GPU −61%.

## Update (28-nov): dev build + textura size cap (#506)

- El **`dev` del RAZDA4A compila** en nuestro tree (`cargo xwin build --release -p victory
  --target x86_64-pc-windows-msvc` con `RUSTFLAGS="-C target-cpu=znver3"`, nuestro Zen 3).
  Build en `.scratch/razda4a-dev`, commit `07a4db0`.
- Portado el **cap de texturas del AnyXboxX #506** (`VICTORY_TEXTURE_MAX_SIZE`): su
  `from_base` ya rebasea las vistas 2D array, así que ese hunk fue redundante; el resto
  (cap_base/over_cap/keep_whole + los campos `whole`/`capped`) aplicó con fuzz.
  Con `VICTORY_TEXTURE_MAX_SIZE=2048`: **gráficos correctos** (caras, cuarto, sol) y los
  niveles de textura sobre el cap no se guardan (log: `texture levels above the size cap ... cap=2048`).
  fps 16–18 (igual que el prebuilt 16–24).
- **El NAN_SCRUB no se portó**: está off por default, es diagnóstico, y los gráficos del
  RAZDA4A ya están bien.

## FSR: el upscaling sí, el frame generation no

El launcher del RAZDA4A usa FSR 3.1.6 con HUDLessColor. Medido:

- **Frame generation** (`XEN_FRAMEGEN=1`): 55.7 fps "mostrados" (rendered=1203 +
  generated=1203, 2x), 0 errores, pero **el input lag y los artefactos de la
  interpolación** no valen — evaluado como "medio choto".
- **Upscaling de resolución** (`VICTORY_FSR_PC=1`, el default): el juego renderiza
  a **1280x720** y el FSR lo sube a **1920x1080**. Ese sí: se queda.

Config final: `XEN_FRAMEGEN=0` (nativo + upscaling) — 16-24 fps reales.

## La mejor build (nuestra) — branch `best`

`.scratch/razda4a-dev` branch `best` = **`dev` (wave 6+7 / la phase2) + el cap del
#506 + el `feat/open-world-fix` mergeado** (OOM/close recovery, emergency reclaim,
upstream #2143/#2234/#2462/#2844/#3540, +865/-123). El merge dejó duplicado el
bloque `ACTIVE_WORKERS`/`WORKER_DONE`/`WorkPermit` en `list/thin.rs` (la branch
traía una copia vieja que el dev ya tiene) — se descartó.

Build: `RUSTFLAGS="-C target-cpu=znver3" cargo xwin build --release -p victory
--target x86_64-pc-windows-msvc`.

Medido: **18.3 / 16.7 / 19.6 / 18.9 fps** (media ~18.4), 0 errores, con el skip
de RDNA4 vacío y `VICTORY_TEXTURE_MAX_SIZE=2048`.

**`feat/cpu-pipeline` NO se mergea**: su perf (lock-free PSO, zero-alloc watch) ya
está en el dev; el cherry-pick duplica símbolos. Las `feat/submit-30fps`,
`feat/frame-pacing` y `feat/auto-vram` no tienen commits propios (ya en dev).

## Config final estable (28-nov, madrugada)

**Build**: `.scratch/razda4a-dev` branch `best` (dev wave 6+7 + cap #506 + open-world-fix)
+ `VICTORY_THIN_THREADS=6` / `VICTORY_LAND_THREADS=3` (6 núcleos físicos, sin SMT)
+ `WINEFSYNC=1` / `WINENTSYNC=1`.
**Resultado**: 18–20 fps, 1% low 13, 0 errores, VRAM 9.8/11.2, gráficos correctos.
**Runner**: `run-razda-dev.sh` + `.scratch/razda4a/launch-dev.sh`.

### Descartados hoy, con números
| experimento | resultado |
|---|---|
| LANE_CORE (core dedicado al submit) | neutro/peor (SUB 45.9 vs 42.9) |
| THIN=12/LAND=6 (SMT) | 16.4 fps, peor (la 5600X tiene 6 físicos) |
| "todo junto" (FILL_TITLE=2 + PORT_CBV + JOIN_PARTS=16 + PORT_DESCRIPTORS=1) | SUB 48.6, 1% 6, DROP 339 — peor |
| FSR frame generation | 55 fps mostrados pero lag/artefactos; el upscaling (720p→1080p) sí |
| Proton-CachyOS | arranca pero 4 draws/60 fps y pantalla negra: su vkd3d/DXVK no engancha |
| VKD3D_CONFIG=descriptor_heap + VICTORY_LATE_WAIT=0 | 6.7–10.4 fps, peor |
| `VKD3D_CONFIG=descriptor_heap` en nuestro vkd3d | no deja rastro en el log (probablemente no lo toma) |

### El techo
El SUB (42.9 ms) es **CPU de un solo hilo**; la GPU queda ociosa 22 ms/frame. El plan de
12 ideas (ranking del Claude, 28-nov) estima una suma plausible de −8…−15 ms → SUB 32-38 ms
→ **24-30 fps**, sin garantía de llegar a 30. La diferencia con el RAZDA nativo (~34 ms en
Windows) es **Wine**: no la arregla ningún switch, es estructural (syscalls por draw).

## Experimento: wineserver view-tree para el Proton-CachyOS (28-nov)

### Objetivo y resultado
Compilar el `wineserver` con el patch view-tree para el **protocolo 933** que usa el
Proton-CachyOS (nuestro `/usr/bin/wineserver` es Wine 11.22 protocolo 979; el del
`/opt/wine-cachyos` es 865; el Proton es 933 — por eso daba `version mismatch`).

**Logrado**: el Proton ahora dibuja (root signature 0), no crashea (con el swap de
vkd3d/DXVK), pero rinde ~9 fps contra 13-23 de nuestro Wine 11.22. **Se descarta el Proton
para jugar**; queda como experimento documentado.

### Cómo se compiló el wineserver 933 + view-tree
1. El Proton-CachyOS (`cachyos-11.0-20261015-slr`) usa el wine de `CachyOS/wine-cachyos`,
   tag `cachyos-11.0-20261015-proton` = commit `cd14106e` (protocolo 933).
2. `git clone --depth 1 --branch cachyos-11.0-20261015-proton https://github.com/CachyOS/wine-cachyos`
   en `.scratch/wine-cachyos`.
3. `git apply viewtree.patch` (aplica limpio: modifica `server/mapping.c` con el rb-tree).
4. Generar el build: `./tools/make_makefiles` + `autoreconf -f`.
5. **Stubs de headers generados que faltan en un commit de git** (wine 11.0 eliminó
   `libs/port`/`libs/wine`; estos son archivos que solo existen en tags de release):
   `include/wine/vulkan.h`, `dlls/ntdll/ntsyscalls.h`, `dlls/ntdll/unix/ntsyscalls.h`,
   `dlls/win32u/win32syscalls.h`, `dlls/winevulkan/{loader_thunks.c,loader_thunks.h,
   vulkan_thunks.c,vulkan_thunks.h,winevulkan.json}` (todos `/* stub */`).
6. `mkdir build && cd build && ../configure --enable-win64 --without-x --without-freetype
   --without-cups --without-gstreamer --without-oss --without-pulse --without-dbus
   --without-sane --without-v4l2 --without-udev --without-xcomposite --disable-win16
   --disable-tests && make -C server -j$(nproc)`.
7. Resultado: `.scratch/wineserver-933-viewtree` (5.2 MB, protocolo 933, `compare_view_base`/
   `find_mapped_view` presentes = view-tree).

### Fixes para que el Proton dibuje y no crashee
| fix | qué resuelve |
|---|---|
| wineserver 933 + view-tree | el `version mismatch` (979/865 vs 933) |
| `VKD3D_CONFIG=descriptor_heap` | `Unsupported descriptor count 4194304 (max 1000000)` |
| `d3dcompiler_47.dll` de Microsoft + `d3dcompiler_47=n` | el `Failed to parse root signature` x1096 |
| `VICTORY_LATE_WAIT=0` | device loss en RADV |
| swap `d3d12core.dll`+`d3d12.dll` nuestros al prefix del Proton | crash de RADV `vkCreateGraphicsPipelines` |
| swap `dxgi.dll` nuestro (DXVK standard) | el dxvk-sarek (GPU viejas) rinde menos en RDNA3 |

### El crash de RADV (diagnosticado)
`err:vulkan:vkCreateGraphicsPipelines Exception 0xc0000005` en `libvulkan_radeon.so`
(RADV 26.2.6, la última). Ocurre en una **serie de shaders**: primero el mesh
`d4111a6e6ea49d91` (+ pixel `c0a7fe77b1862e10`), después vertex `089d6271be6650ef` +
pixel `d126bcae5d5d8d26`. Saltarlos (`VICTORY_SKIP_PIPELINES`) es whack-a-mole. El fix real
fue meter nuestro vkd3d-proton (que compila esos shaders sin crashear).

### Números finales
| | fps | preparing | GPU |
|---|---|---|---|
| **Wine 11.22 (nuestro)** | **13-23** | 35-50 ms | ~28 ms |
| Proton + todos los fixes | ~9 | 37-40 ms | **54 ms** |

El Proton queda ~2x más lento por el GPU (54 vs 28 ms) — su stack (wine 10 + ntsync +
dxvk-sarek) no está tuneado para este juego. **Wine 11.22 sigue siendo la ruta.**

### Artefactos
- `.scratch/wineserver-933-viewtree` — el wineserver compilado.
- `.scratch/wine-cachyos` — el source (patch aplicado) + `build/server/wineserver`.
- `.scratch/run-direct.sh` — runner directo (wine del Proton + captura del log del victory).
- `run-proton.sh` — runner del Proton con todos los fixes.
- `/tmp/proton-d3d12-bak/` — backup de los d3d12/dxgi originales del Proton.
- El wineserver quedó instalado en `~/.local/share/Steam/compatibilitytools.d/
  Proton-CachyOS-viewtree/files/bin/wineserver` y en `/usr/share/steam/
  compatibilitytools.d/proton-cachyos-slr/files/bin/wineserver` (backup en
  `/tmp/wineserver-stock-933.bak`).

## best-cpu build (best + optimizaciones de CPU del Wave 14.1)

### Qué se hizo
Desde `best` (f8bbae3 + #506 + open-world-fix) creamos `best-cpu` y cherry-pickeamos
6 commits de CPU-perf del `origin/dev` (Wave 14.1):

| commit | qué |
|---|---|
| `4aa59e6` | thread affinity → steer threads a cores físicos (single-CCD SMT, nuestro 5600X) |
| `56c3080` | fused AVX2 Shadow::take |
| `77d7fd4` | skip GUARDS write lock |
| `1e20579` | scoped barriers, UAV dedup, HostList pool |
| `314a6e5` | RELAY_COPY default + coalesce |
| `521ab88` | lean card compares |

Salteados (conflictúan con features Wave 14.1): `491bbc7` (caches), `eb3057f` (XaviFortes).

Más `VICTORY_WC_KEEP_STORES=1` (el código ya estaba en `best`, solo hay que setear el env).

### Resultado
- **Fluido** (thread affinity reduce micro-stutter) + **sin texturas negras**.
- fps ~15-17.6, drops ~300, preparing ~40-48ms.

### Aprendizaje clave
`WC_KEEP_STORES=1` da **texturas negras SOLO en el Wave 14.1** (interacción con reserved-tiles/PRT).
En `best` funciona bien. Las optimizaciones de CPU no suben el fps promedio (el submit
single-thread ~40ms es el piso duro), pero **la fluidez mejora** por el thread affinity.

### Config final (best-cpu)
`THIN_THREADS=6 LAND_THREADS=3 SKIP_PIPELINES= WC_KEEP_STORES=1 TEXTURE_MAX_SIZE=2048`

## WHAT LIMITS FPS (advisor) — portado desde VIctory-NVIDIA

### Qué es
Una línea al pie del HUD que dice **qué limita el frame rate ahora** y de qué color:
- `CPU IS THE LIMIT: GPU X OF Y MS` (verde) — la GPU va ociosa, el submit es el cuello.
- `GPU MAXED: BUSY X OF Y MS` (naranja) — la GPU saturada.
- `VRAM FULL X/Y GiB` (rojo) — thrashing de VRAM.
- `PROCESSING SHADERS: N BEING MADE` (amarillo) — solo durante el warm-up.

### Resultado en nuestro rig
`CPU IS THE LIMIT: GPU 40 OF 74 MS` — **confirma** que el cuello es el submit
single-thread (~40 ms), con la GPU a ~54% de la frame. La VRAM no es el límite
(aunque droppee ~300 draws por el pipeline del `best`).

### Implementación
- Port de `VIctory-NVIDIA` commit `437aa65` (el `Advisor`), adaptado al `Snapshot`
  de RAZDA4A (que ya tenía fps/frame_ms/gpu_ms/submit_ms/dropped/vram).
- `advisor_line(snapshot)` decide la causa: `making > 0` → shaders; VRAM ≥ 97%
  del budget → VRAM; `gpu_ms ≥ frame_ms*0.85` → GPU; si no → CPU.
- **Ojo que corregimos**: el original disparaba "PROCESSING SHADERS" con
  `dropped ≥ 1`, pero el `best` droppea ~263 persistente → enmascaraba el "CPU".
  Lo cambiamos a solo `making > 0` (compilación activa).
- Un campo `making` agregado al `Snapshot` (lee `crate::pipeline::making()`).

## CAUSA RAÍZ del cuello de CPU — write-watch: Wine ya usa userfaultfd, el costo está en el emulador

### El hallazgo (corregido por la investigación de Claude, `runs/claude-writewatch.md`)
El emulador vigila qué páginas de la memoria del juego se escribieron. **Windows lo hace
gratis** (`VirtualAlloc(MEM_WRITE_WATCH)`). La hipótesis inicial de que "Wine lo falsifica
con page faults (SIGSEGV)" es **INCORRECTA**: Wine 11.22 (`cachyos-extra-v3`) compila
`USE_UFFD_WRITEWATCH` y usa **userfaultfd (WP_ASYNC) + PAGEMAP_SCAN** — las escrituras del
juego NO generan SIGSEGV.

### El costo real (en el emulador, no en Wine)
- `PAGEMAP_SCAN` camina **todo el rango** (`min..max`), no solo las páginas sucias:
  `host.rs:7197-7207`, `watch.rs:848-850` (`AHEAD_GAP`/`AHEAD_MAX`), `:1335-1352`.
- `GetWriteWatch` con RESET reprotege PTEs → **minor faults** por página re-escrita.
- Los **guards** del emulador (`PAGE_GUARD`/`PAGE_READONLY` + VEH) y `safecopy`
  (`rep movsb`) **sí son SIGSEGV** — ahí van los page faults reales.

### Evidencia
- Advisor portado dice `CPU IS THE LIMIT: GPU 40 OF 74` (GPU ~54%).
- El `preparing` no baja con nada (THIN, LAND, WC_KEEP_STORES, CPU optimizations,
  XMEM_WATCH_MIN_KB) porque el costo es el span + guards, no las copies.

### Lo descartado
- `XMEM_WATCH_MIN_KB` (Project-507 `3c69f9e`): portado, se activó (2 bloques),
  **no movió el fps**. Revertido.
- `BURY_ASIDE` / `SHARED_LOOKUPS` (Project-507): ya estaban en RAZDA4A como
  `VICTORY_BURY_ASYNC` (default ON) y el shared lock de shadow.rs.
- "Wine más nuevo / parche userfaultfd": **ya activo** (`UFFD_FEATURE_WP_ASYNC`).

### Plan de ataque (del doc de Claude, §4)
1. **Partir el span** (`host.rs:7197-7207`, `watch.rs:1335-1352`, bajar `AHEAD_GAP`/`AHEAD_MAX`).
2. **Guards/safecopy** (`VICTORY_GUARD_REST`, `VICTORY_LAND_BESIDE`, `VICTORY_SAFE_COPY`).
3. **Reducir `ask_once_end`** (`host.rs:9315`, `:7294`).
4. Parches de Wine + THP — **descartados** (riesgoso, fuera de alcance).


## CIERRE FINAL del fps — `copies` = hilos `victory-wide` muriendo de hambre

### El hallazgo (investigación de Claude, `runs/claude-copies.md`)
`copies` (~30 ms, ~50 MB/frame) **NO es tiempo de memcpy**: es el **tiempo de pared**
del refresh (move + diff + asking + espera de los hilos `victory-wide` + locks).

- Medido en juego: **30.1 ms / 49.5 MB = 1.64 GB/s** (mediana).
- Microbenchmark de Claude (misma distribución): **3.4-3.7 ms** en 6 hilos (14-16 GB/s).
  → **factor 8-9×** entre el juego y el piso. **NO es un piso físico.**
- La causa: los 6 hilos `victory-wide` reciben **1.6-2.8% de una CPU cada uno**
  (muriendo de hambre); **72-73% de las ~2400 updates/frame copian 0 bytes**.

### Intentos de arreglarlo (todos fallidos/medidos)
| intento | resultado |
|---|---|
| prioridad `ABOVE_NORMAL` para wide (`VICTORY_WIDE_PRIORITY`, commit `7083f3f`) | **no-op bajo Wine** (`SetThreadPriority` no mapea a nice de Linux) |
| `nice -n -10` al proceso (RLIMIT_NICE=31 lo permite) | inconcluso, sin ganancia (sube el proceso, no arregla la competencia interna) |

### Conclusión
El `copies` ~30 ms es la **starvation de los hilos wide** (el copy SÍ se puede hacer en
3.4 ms si reciben CPU), pero no se arregla ni desde el emulador (priority no-op en Wine)
ni con nice. Único lever que quedaría: `chrt`/SCHED_FIFO sobre los hilos wide (scheduling
de threads, rabbit hole).

### El cuadro final (punta a punta, medido)
```
~15 fps · CPU IS THE LIMIT (advisor)
  └─ preparing ~50 ms
       └─ copies ~30 ms = victory-wide STARVING (piso real ~3.4 ms, factor 8-9×)
            └─ no arreglable: emulador priority no-op en Wine · nice no
```

### Artefactos
- `runs/claude-copies.md` — la investigación completa (776 líneas).
- `runs/claude-copies-top1.patch` — el patch de prioridad (aplicado en `7083f3f`).
- `runs/claude-copies-bench.c` — el microbenchmark del copy.
- `run-razda-nice.sh` — runner con `nice -n -10`.

## ZERO-COPY (unified memory) portado desde VIctory-xmem — el win grande

### El resultado
Portamos el sustrato "unified memory" (`um`) de **VIctory-xmem** (lobomfz) a nuestro
RAZDA4A `best-cpu`, con el RADV parcheado (Mesa 26.3.1 + `MEMORY_ALIAS_INFO_RADV`). El driver
mapea la memoria del título directo en la GPU (CPU VA == GPU VA), eliminando el `copies`.

| | antes | **port um** | VIctory-xmem (su build) |
|---|---|---|---|
| fps | ~15 | **~19.9** | ~33 (5950X + 9070 XT) |
| copy_mb | ~50 MB | **~8.5 MB** | 0.13 MB |
| preparing | ~50 ms | **~16 ms** | ~4 ms |
| advisor | CPU IS THE LIMIT | **GPU IS MAXED** | — |

**El cuello se movió del CPU al GPU** — el advisor (que portamos antes) lo confirma:
`GPU IS MAXED`. El zero-copy le sacó el memcpy al CPU y se lo pasó a la GPU (que estaba ociosa).

### Cómo funciona (el mecanismo)
No es `inplace.rs`. Es un sustrato `um` (~2400 líneas) que crea un `VkDevice` propio vía
`vulkan-1.dll`, reserva `VkDeviceMemory` con `VK_KHR_external_memory_win32` + una extensión
vendor de RADV (`MEMORY_ALIAS_INFO_RADV`, sType `1_000_999_001`) que alias-mapea la memoria
(CPU VA == GPU VA, espacio 4 MiB..128 GiB). Requiere **resizable BAR** (tenemos 16 GB).

### El port (16 commits, rama `best-cpu`, gated por `VICTORY_UM=1`)
1. Sustrato `um` (`b2eacde`).
2. HLE: memoria privada commiteada + páginas físicas → pools `um` (`7020083`, `791671f`).
3. `shadow` sobre el mirror unificado (`cf28f03`).
4. **lazy real**: materialización on-demand (watch.rs, safecopy, dstorage, query, bind_lazy).
5. lazy::want sitios GPU + memory::whole + texture lazy + CPU reads WC + VirtualQuery consumers.

### Lo que queda (10 TODO, opcionales)
Stubs de módulos que **no existen en razda** (port_heap, texture::ledger, texture::action_memory,
records::mirrored, version_counts) + las lecturas CPU de card completas (`touches_card`). No
bloquean: el `copy_mb` ya bajó 6×, y el cuello ya es la GPU.

### Cómo correrlo
`VICTORY_UM=1` + el driver parcheado de `.scratch/victory-xmem/deps/mesa-inst` (VK_DRIVER_FILES)
+ el `d3d12core.dll` parcheado + `RADV_PERFTEST=nosam`. El source parcheado de RADV/vkd3d está
en `.scratch/victory-xmem/` (build de su `setup.sh`).

## Port de nuestras mejoras de RAZDA a VIctory-xmem limpio (2026-12-01)

### Contexto
VIctory-xmem (lobomfz, `37bb30f`) tiene el **zero-copy nativo (~33 fps)**, pero le faltan
nuestras tolerancias para la 12GB/5600X. Se portaron 5 mejoras de RAZDA `best-cpu` a la branch
`port-razda` de xmem (pusheada a `Raptorbk45/victory-linux` como `xmem-port-razda`).

### Los 5 ports
| # | mejora | commit xmem | estado |
|---|---|---|---|
| 1 | advisor "WHAT LIMITS FPS" en el HUD | `ca45a30` | ✅ adaptado a su panel |
| 2 | `VICTORY_TEXTURE_MAX_SIZE` (#506) | `535c14e` | ✅ extiende el `over_cap` que xmem ya tenía |
| 3 | thread affinity single-CCD (5600X) | `27197b3` | ✅ adaptado (`cores.rs`, `kernel.rs`) |
| 4 | `VICTORY_WC_KEEP_STORES` | `0c77f15` | ✅ solo el switch; xmem ya tiene `Shadow.changes_only` |
| 5 | OOM / close recovery | `9f2752d` | ⚠️ **parcial** (solo la recuperación; el merge entero no) |

### Detalle del 5 (parcial, documentado)
Portado: recuperación en `HostList::close` ante `E_OUTOFMEMORY` (reintenta tras reclaim, resetea
allocator+lista si sigue). **Quedó afuera** (documentado en `runs/claude-razda-to-xmem.md`):
presión por commit/Shared-GPU, pool RTV/DSV (`CpuViews`), `should_retire`, `release_heap`,
`MEM_RESET` y otros. xmem tiene su propio manejo de VRAM/residency (los PRs #40/#41), así que el
merge entero sería redundante/conflictivo.

### Build
`./build.sh` de xmem → **verde** (`Finished release` 1m 09s).

### Cómo probarlo
El branch `xmem-port-razda` + el setup de xmem (`./setup.sh` ya buildeado) + `./run.sh play`.
Con el zero-copy nativo de xmem + nuestras 5 mejoras encima.

## Sesión nocturna de optimización (2026-12-01) — THIN + GPU

### El descubrimiento grande
El cuello del THIN **NO es el indirect clamp**. El per-op profile + el sub-profile (con el diag
instrumentado en `cc7fb6d`/`80d1e6e`) mostraron que el clamp corre **~128 veces/frame** (el batch),
no 5.014. Los ~5.014 EXECUTE_INDIRECT caen en el hit del batch (sin clamp). El costo real está en
**el estado por draw/dispatch**: `record_tables`/`scan` (65.8ms diag), `prepare/bind` del indirect
(53.3ms) y `bind + planes_due` del dispatch (33.9ms). El `ExecuteIndirect` en sí es sólo ~16ms.

### Lo portado/optimizado (rama `port-razda`, pusheado a `xmem-port-razda`)
- El **per-op profile** (gated por diagnostics) + el **sub-profile** de las fases.
- **`record_tables`/`scan`**: cache de las buffer-UAV views repetidas de una lista + no atomic swap
  por draw (`7905b7e`, `c302d93`).
- **`early_textures`** fast-return para draws no-bake (`ad65c36`).
- **`user_data`**: skip de `Set*Root32BitConstants` si los dwords ya están en la lista (`2e636bc`).
- **`ExecuteIndirect`**: firma de comando cacheada por referencia (sin AddRef/Release por call)
  (`7701241`).
- **El #45** (mesh 1-D: `(n,0,0)` → `(n,1,1)`) — arregla la arena negra (`3079586`).

### El resultado
- **El THIN bajó de 123-147ms a 92-135ms (all threads)** (~25%) — real.
- **El fps quedó en ~21** — el GPU (gpu_wait ~15-18ms) + el título son los que mandan el frame.
- La Mesa del #44 (el page-pool tally) se probó y **se revirtió**: invalidaba el cache de 94234
  pipelines (un recompile de 2-3h) por un gain de VRAM que no es nuestro cuello.

### Lecciones
- El sub-profile del diag es la herramienta: el diag NO infla (1.5ms de 192ms).
- Las optimizaciones del THIN son reales pero el fps está GPU-bound; para mover el fps hay que
  bajar el GPU (el render + los reads PCIe), no el CPU.

## Experimento del ALU de shaders (2026-12-01) — el GPU es compute-bound real

### El diagnóstico medido
Con el juego (mundo estable, ~4.800 draws, ~21 fps) en la 5600X + RX 7700 XT:
- **GPU busy 95-99%**, SCLK **2596 MHz** (boost máximo), MCLK **456 MHz** (memoria idle),
  mem_busy 0-14%, **69W de 200W** (no power-limited), **CPU total 14%** (10 cores libres).
- El GPU quema **ALU**, no memoria ni CPU.

### El census del IR traducido (25.694 shaders)
`VICTORY_SHADER_CENSUS` sobre el `translate --list shaders.rpf`: **40.561.549 instrucciones,
71% VALU**. Los top shaders por ALU: `CS_ScreenProbes_ActivateProbes` (50.219), los
`CS_RTShadowTrace32*` (25.566), los `CS_ShadowRenderTiledCascades` (19.168) — la iluminación
(GI + sombras).

### Los 3 pases implementados (commits `69ccf5e`, `58a6cb5`, `a8bab39`)
Selects/bitcasts redundantes (`VICTORY_SHADER_OPT` bits 128/256/512). El census **antes/después**
prueba que **no reducen el total**: `c_total` 40.561.549 → 40.561.549 (idéntico), `c_valu`
idéntico. Hubo un reacomodo (math_call −10M, arith +17M) pero el total no bajó.

### El wave64 no era el problema
El `host_max_wave` sale de `o1.WaveLaneCountMax` (la 7700 XT = 64), así que los 23.040 shaders
wave64 corren **1:1** (sin partirse en dos, que hubiera duplicado el trabajo).

### La conclusión
El ALU es la **matemática real del juego** (la iluminación de consola). El traductor ya limpia lo
que puede; el resto es inherente. Para bajar el GPU sin tocar la calidad no hay palanca en el
traductor. Los 3 pases quedan (no hacen daño, build verde, tests OK — los 4 fallos del `cargo
test` son pre-existentes y también fallan en el HEAD original).

## Sesión de optimización de rendimiento (2026-12-01/02) — 6 fixes, 0 fps

### Los 6 fixes y sus resultados (medidos en juego real, la escena de la ventana)
| fix | commit | resultado |
|---|---|---|
| F2-1 (infra de colas) | 989d499 | seguro, **0 fps** |
| F2-2 (compute a su cola) | 2e0bcb8 | enruta (8 envíos, ~1.500 dispatch/frame), **0 fps** |
| F2-4 (writer waits) | 09de162 | ahorra 23 esperas/frame, **0 fps** |
| M3 (contadores por cola) | 6ffa800 | el instrumento de medición |
| F1 (barreras de las copias) | 9fb30b2 | narrow aplicado (60 whole → 62 narrow), **0 fps** |
| VICTORY_PAGES=0 | — | **0 fps** |

### El diagnóstico (el issue #14 del upstream + el RGP)
- El frame ≈ **25 ms fijos + 4.5 ms por megapíxel** → a 720p el 85% no depende de la resolución.
- El RGP: la **GPU idle 4.35%**, TODO en la cola de gráficos, la **cola de compute VACÍA**.
- La ocupación: **25-40%**, con waves de vida larga (un draw de 4 waves = 42 µs) → **latency-bound**.
- **Las barreras: 0.12% del frame** — no son el problema.
- La causa: **la memoria del título vive en la RAM del sistema** (9.6 GB RAM vs 2.3 GB VRAM) → las lecturas por PCIe con coherencia.

### El techo
- El M3b: el compute **4.5 ms/frame (10%)**, la gráfica **27-31 ms (60-65%)**.
- El cuello: **el render del juego** (5.000 draws, la iluminación, las 694 barreras del título).
- El page mover (`VICTORY_PAGES`): los comentarios del issue #14 decían que mejoraba los lows en el open-world; **en nuestra escena, 0**.

### El gamepad (lo que sí funcionó)
- **El bridge UDP**: la Mac (pygame/SDL2) → el Linux (el uinput, el xpad virtual) — funciona.
- **El mapping gamepad→teclas** (`gamepad_to_keys.py`) — el juego no soporta gamepad nativo.

### Lo que quedó
- La infraestructura del F2/el M3/los toggles (pusheada, el off por defecto = sin riesgo).
- El diagnóstico completo (el RGP, el issue #14).
- El gamepad por red.

### La lección
El emulador ya estaba optimizado en lo que controla (el zero-copy, el FSR 4, el THIN, el #45). **El cuello es el render del juego** — la escena de la consola con sus 5.000 draws y su iluminación. Los fix de rendimiento del emulador dieron 0; el techo de calidad completa es ~22 fps en este hardware.

## EL SPLIT FUNCIONÓ: 22 → 30 fps (el issue #14 era la causa) — 2026-12-02

### El descubrimiento
- El issue #14 del upstream (https://github.com/lobomfz/VIctory-xmem/issues/14): el **GPU-bound a baja ocupación** por la **memoria del título en la RAM** (el 93% del título en GTT, las lecturas por PCIe).
- El análisis del fable (`runs/opus-issue14.md`, 271 líneas): **el page mover era CÓDIGO MUERTO** (el RADV instalado era anterior a los pools paginados), el **cuarto de la placa era el piso de 1024 MB** (de una de 12 GB), y el **pool grande (6.236 MB) iba siempre a RAM**.
- El split: la **VRAM solo para los rangos que la GPU lee** (~2.5-3 GB), la RAM para el resto.

### Los cambios
1. **El patch del split** (`runs/issue14-split.diff`): `VICTORY_TITLE_CARD_MB` (el cuarto) + `VICTORY_SPLIT=1` (ningún pool arranca entero en la placa) + `VICTORY_UM_CENSUS` (el censo).
2. **El RADV nuevo** (el page mover — `deps/mesa-inst` `abfe91f7`, el build del 1-dic 04:50): la residencia dinámica.
3. **El fix del pop-in** (`runs/popin-pr93-on-issue14.diff` — el PR #93 del upstream portado): el modo "seen" pasa a opt-in (`VICTORY_PAGES_SEEN=1`), nuestras lecturas bajan la página, las de la GPU la suben.

### Los resultados (medidos)
- **El split (con el RADV viejo)**: el **22 → el 30 fps** (los picos de 30, el frame de 45 → 33 ms).
- **El RADV nuevo + el page mover**: la residencia corre (`page residency: 2927 MB of 9330 MB on the card`), pero el pop-in (los `dxil-spirv: DXIL opcode 1447184438 out of range`).
- **El fix del pop-in**: los gráficos arreglados, el **30 fps frecuente**, quedan **caídas a 14 fps** y algunos issues visuales menores.

### Los comandos (el estado que funciona)
```sh
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
EXE=/home/emilianolx/victorylinux/.scratch/target-popin/x86_64-pc-windows-msvc/release/victory.exe \
  ./run.sh play VICTORY_TITLE_CARD_MB=3072 VICTORY_SPLIT=1 VICTORY_BVH_HARDWARE=0
```

### Lo que falta
- Las **caídas a 14 fps** (el streaming/la escena — a investigar).
- Los issues visuales menores del RADV nuevo.
- El `VICTORY_PAGES_SEEN`/el page mover fino.

### Los archivos
- `runs/issue14-split.diff` (el split), `runs/popin-pr93-on-issue14.diff` (el fix del pop-in).
- `runs/opus-issue14.md` (el análisis del split), `runs/opus-dxil-spirv.md` (el análisis del pop-in).
- El backup del RADV viejo: `/tmp/mesa-inst-backup/libvulkan_radeon.so.old`.

## El page mover era PARTE del problema de las caídas — el giro (2026-12-02)

### El hallazgo (girando el stick = el peor caso)
| giro del stick | fps |
|---|---|
| con el page mover | **13-15** |
| con `VICTORY_PAGES=0` (el page mover OFF) | **~18** |

- **El giro de cámara es el peor caso** (el streaming + la GPU pidiendo páginas nuevas).
- **El page mover migraba páginas justo cuando la GPU las necesitaba** — el peor momento.
- Sin el page mover **el giro sube a ~18** (3-5 fps más).
- El `VICTORY_PAGES_SEEN=0` y el `VICTORY_CARD_PULL=0` no cambiaron nada (la R1/R2, con el page mover ON).

### La decisión
- **`VICTORY_PAGES=0`** (el page mover off) es la base: el split da los 30, el giro sube a 18.
- El page mover **no aporta** en este juego (el upstream ya lo decía: no cambia el mean y empeora los lows).

### Los comandos (el estado que mejor funciona)
```sh
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
EXE=/home/emilianolx/victorylinux/.scratch/target-popin/x86_64-pc-windows-msvc/release/victory.exe \
  ./run.sh play VICTORY_FRAME_INTERVAL_MS=0 VICTORY_TITLE_CARD_MB=3072 VICTORY_SPLIT=1 \
  VICTORY_BVH_HARDWARE=0 VICTORY_PAGES=0
```

### Lo que queda
- **El giro a ~18** (el streaming del juego — la geometría/texturas al girar). El fable investiga.

## El giro + el fix del pull + la limpieza del leak (2026-12-02)

### Los números finales
- **24 fps en la escena del tiroteo con Jason** (la escena más pesada que probamos).
- El avg del run M: **23.6** (el baseline del split: 22.1).
- El min 12.7 / el max 35.5 (los peores/mejores segundos).

### El fix del giro (el `target-spin` del fable)
- **`copy_ms` 24 → 11.1** (el `pull` adaptativo: la copia por la placa solo si la placa está libre o la lectura es ≥ 1 MiB, `VICTORY_CARD_PULL_BUSY_KB`).
- **`preparing_ms` 31 → 22.6**.
- El `copy_ms` de la base era **`pull` esperando a la placa** (el fix del PR #93 + el `PAGES=0`), no el streaming.

### La limpieza del leak (¡19 GB!)
- **21 sesiones de wine filtradas** (los `um-play-*`/el `um-shaders-*` sin juego) retenían **18.997 MiB de swap en zram**.
- **MemAvailable: 16 → 24 GB** · el zram: 24.2 → 5.8 GiB.
- El script: `runs/tools/spin/leaked-sessions.sh --stop` (lista sin `--stop`).

### El estado (el comando que mejor va)
```sh
EXE=/home/emilianolx/victorylinux/.scratch/target-spin/x86_64-pc-windows-msvc/release/victory.exe
./run.sh play VICTORY_FRAME_INTERVAL_MS=0 VICTORY_TITLE_CARD_MB=3072 VICTORY_SPLIT=1 \
  VICTORY_BVH_HARDWARE=0 VICTORY_PAGES=0
```

### Lo que queda
- **Los hitches de 562 ms** (`worst_ms` del `stats: second`) — el nuevo blanco.
- **El FSR4**: revisar la implementación del upstream (el fable) vs la nuestra.

## La config final del giro + el page mover (2026-12-02)

### La config que mejor anda (los resultados que gustaron)
```sh
EXE=/home/emilianolx/victorylinux/.scratch/target-spin/x86_64-pc-windows-msvc/release/victory.exe
./run.sh play VICTORY_FRAME_INTERVAL_MS=0 VICTORY_TITLE_CARD_MB=3072 VICTORY_SPLIT=1 \
  VICTORY_BVH_HARDWARE=0 VICTORY_PAGES=1
```

- **`VICTORY_FRAME_INTERVAL_MS=0`** — sin cap (el fps real).
- **`VICTORY_TITLE_CARD_MB=3072`** — el cuarto del título.
- **`VICTORY_SPLIT=1`** — el split (el issue #14).
- **`VICTORY_BVH_HARDWARE=0`** — el RT off (el the the).
- **`VICTORY_PAGES=1`** — el page mover: **libera las páginas** (la VRAM del título 3.053 → **144 MB**).
- El exe: **`target-spin`** (el fix del `pull` adaptativo del fable).

### Los resultados
- **24 fps en el tiroteo con Jason** (la escena más pesada).
- El giro: el `copy_ms` 24 → 11, el `preparing` 31 → 22.6 (el fix del `pull`).
- El page mover **libera las páginas** — el hitch de 562 ms mejora al dejar cuarto para las texturas del bake.
- El leak de los wines: 19 GB liberados (MemAvailable 16 → 24 GB).

### Los pendientes
- **El hitch de 562 ms** (el "decoration bake": el `18.561 queued`/el `slow texture refresh 37 ms`).
- **El FSR4**: la revisión (el fable) del upstream vs el nuestro.

## El VICTORY_TITLE_FPS=60 elimina los hitches de 2 s (2026-12-02)

- **El fps neto del juego NO tenía límite interno de 30**: con el `VICTORY_TITLE_FPS=60` el avg sigue en **24.3** (el GPU-bound es real: `ms = 27.0 + 2.29 × draws/1000`).
- **PERO el `worst_max` bajó de 2.020/2.527 ms a 166 ms** (el outlier de 2 s desapareció).
- **La config final**: `VICTORY_FRAME_INTERVAL_MS=0 VICTORY_TITLE_CARD_MB=3072 VICTORY_SPLIT=1 VICTORY_BVH_HARDWARE=0 VICTORY_PAGES=1 VICTORY_FFX_SCALE=0.667 VICTORY_TITLE_FPS=60`.
- **El fps neto**: 24.3 en el tiroteo de Jason / 30 en la ventana.
- **El fix de los pipelines** (`23d9ce8`): los hitches >100 ms: **174 → 6 (-96%)**.
- **RAZDA `dev`**: no trae código nuevo (lo confirmó el fable #2); Wave 14 rinde **17.8 fps** (nosotros 24-33 — estamos arriba).
