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
