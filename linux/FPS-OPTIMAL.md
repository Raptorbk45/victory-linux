# Estado final de fps y preset óptimo

Fecha: 2026-11-26 · Máquina: Ryzen 5 5600X (6c/12t), RX 7700 XT (RDNA3, 12 GB, ReBAR 16 GB), Wine 11.22 + vkd3d-proton (compilado de source).

## Resumen

- **Preset óptimo: `run-ava-coolfox.sh` → ~5.20 fps, texturas correctas**, ya con PR #105 (pico 6.9 fps).
- El **in-place (INPLACE=2) es contraproducente** en esta máquina (mete todo en PCIe, que es más lento que GDDR6).
- **PORT_CONSTANTS=1 aislado** sigue pendiente de un fix (abrir la base de la reserva `0x10000`, no `0xb10000`).
- Techo estructural: **~7 fps** (CPU-bound en la traducción por draw).

## Por qué `rdna-live.log` cayó a 1–2 fps

1. **`VICTORY_INPLACE=2` metió 3,319 buffers + ~300 MB en ReBAR/PCIe** (cuello ~6× peor):
   - GPU busy pasó de 35 % (0 ms settles) a 93–100 % (50–67 ms de settles por "256 lists in the air").
   - `preparing`/copias subió de 117 ms (49 ms / 88 MB) a 542 ms (337 ms / 189 MB).
   - Relay/copy-back subió de 60 ms a 235–514 ms.
   - `VICTORY_THIN` subió de 1,140 ms a 2,894 ms totales en 8 hilos.
   - **Lección**: buffers in-place por PCIe son más lentos que GDDR6 local. El "naive in-place" que el propio fork rdna documentó como regresión.

2. **`VICTORY_PORT_CONSTANTS=1` no quedó activo**: cerró con `refused by the host: 0x8007000E` en `0xb10000` (182 MB), 0 regions in place. El fix `b8986a44` abrió `From::Region(0xb10000)` en vez de la base de la reserva (`0x10000`), y dentro de la reserva el título splittea 5 subrangos con distintas protecciones.

3. **`VICTORY_WAIT_RESIDENT`** acumuló 484 s en esperas (6200 veces, la más larga 484 ms). `VICTORY_WAIT_RESIDENT=0` elimina las pausas pero deja texturas en negro (la GPU no espera a que estén residentes).

## Preset óptimo (medido)

`run-ava-coolfox.sh` = la mejor base limpia. Sus switches clave (vs `run-rdna-safe.sh`):

| switch | valor | efecto |
|---|---|---|
| `VICTORY_CARD_BUFFERS_MIN_KB` | **64** (no `MIN_MB=1`) | buffers medianos (64 KiB–1 MiB) en GDDR6 local |
| `VICTORY_FALLBACK_HEAPS` | 1 | menos presión de memoria |
| `VICTORY_LEVELS_ON_DEMAND` | 1 | texturas 19.2 ms → 0.6 ms |
| `VICTORY_PIPELINE_BOOK` | 1 | pipeline book |
| (sin `VICTORY_D3D12_DRED=light`, sin `VICTORY_TITLE_PRIORITIES=0`) | — | evita overhead de rastreo por lista/draw |

Resultado: **5.20 fps (191.7 ms)** en Series X, texturas correctas.

## Los 3 flags que NO sirven

`PORT_DESCRIPTORS=1` + `ASK_SPREAD=1` + `SYNC_FINE=1` sobre coolfox:

- fps: 4.7–5.0 (igual o peor que coolfox 5.20).
- **Rompen la carga de texturas** (texturas en negro que nunca cargan), incluso sin `WAIT_RESIDENT=0`.

**Descartados.**

## PR #105 (card steps) — ya incluido

Cherry-pick de avatarmanz PR #105 (commit `7195105f`):
- Elimina los waits de "fill of upload memory" (14–17 ms).
- Gather reads: ~2100 `CopyBufferRegion` → ~66 + dispatches.
- Pool de listas acotado (4 MiB → 128 KiB, máx 32).
- Resultado: pico 6.9 fps (antes ~5).

## Pendiente: PORT_CONSTANTS=1 aislado (sin INPLACE=2)

`PORT_CONSTANTS=1` sí vale la pena probarlo aislado (evita copiar 13,173–19,614 CBVs/frame), pero hoy falla con `0x8007000E` porque `b8986a44` abre la dirección equivocada. El fix correcto:

- En `port.rs:198`, abrir la **base de la reserva (`0x10000`)** en vez de `0xb10000`, o usar `From::Part` (`OpenExistingHeapFromAddress1`) para el subrango.
- Cuidado: el título splittea 5 subrangos con distintas protecciones; si alguno conserva `MEM_WRITE_WATCH` o distinta `Protect`, RADV rechaza todo el bloque.

## Techo estructural (~7 fps)

Una vez eliminados los stalls de INPLACE=2, el cuello en el 5600X es **CPU puro en la traducción por draw**:
- ~4,700 draws/frame, ~55k descriptores creados por frame bajo vkd3d-proton.
- `VICTORY_THIN` ~1.1 s totales en 8 hilos.
- ~350 draws dropeados sin pipeline que igual pagan el binding.

Las ganancias reales de ahí en más vienen de **cachear descriptores** (CopyDescriptors en lote en vez de CreateShaderResourceView/CreateConstantBufferView por draw) y **reducir el trabajo por draw en el hilo del título** — trabajo de código, no de switches.

## Runners activos

- `run-ava-coolfox.sh` — **preset óptimo** (~5.20 fps, limpio, con PR #105).
- `run-optimal.sh` / `run-optimal2.sh` — experimentos con los 3 flags (descartados por texturas).
- `run-rdna.sh` — preset completo rdna (INPLACE, da 1–2 fps, descartado).
- `run-rdna-safe.sh` — 4.35 fps (peor que coolfox).
- `run-ava-s-fixed.sh` — series-s + UPSCALER=6 (sin FSR4).

## Rama / build

- Rama `ava-new` = rdna/main + null-blob + WaitOnAddress + in-place fix (`b8986a44`) + PR #105 (`7195105f`).
- Build: `target-avanew`.
- vkd3d-proton con fixes: `.scratch/vkd3d-proton` (rama `inplace-rebar`).
