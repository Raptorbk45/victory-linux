# CORRIDAS (de menor a mayor riesgo; fish)

Preparación, una vez por sesión de shell:

```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
set ICD /home/emilianolx/victorylinux/.scratch/mesa-inplace-inst/share/vulkan/icd.d/radeon_icd.x86_64.json
set COMMON VICTORY_ICD=$ICD VICTORY_FRAME_INTERVAL_MS=0 VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum
function kern; journalctl -k --since "$argv[1]" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"; end
```

Cada corrida: el mismo save, ir a la escena del arresto, jugar unos 3 min (incluida una ráfaga de streaming) y salir. Después de cada una, `kern "$S"`.

| # | Nombre | Comando | Qué mirar en pantalla | Contadores de éxito |
|---|---|---|---|---|
| 1 | base | `set S (date '+%F %T'); ./run.sh play $COMMON 2>&1 \| tee /tmp/game-run-base.log; kern "$S"` | Referencia: anotar parpadeos, texturas negras o tardías | `Vulkan driver: …mesa-inplace-inst…`; los `stats: index_pass`, `lane_stood … pass_ms`, `texture_modes` y fps de los segundos pesados son la **línea base** |
| 2 | i1-bc1-256 | `set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=bc1 VICTORY_TEX_IN_PLACE_MAX=256 2>&1 \| tee /tmp/game-run-i1-bc1.log; kern "$S"` | Ropa, piel, objetos (BC1): sin bloques de 4×4 revueltos, sin negros nuevos | `kernel: limpio`; `textures in place: on`; `tex_in_place made>0`, `live≤256`, `in_place_copied=0`, `refused_size=0`, `skipped_slots>0`, `covered_mb>0`; `pass_ms` no peor que la base |
| 3 | i1-all | `set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=all VICTORY_TEX_IN_PLACE_MAX=0 2>&1 \| tee /tmp/game-run-i1-all.log; kern "$S"` | Todo el mundo (BC1–BC7 modo 10): normales (BC5) e iluminación sin artefactos | Lo mismo, más `refused_writer`/`gone_*` bajos y estables. En las ráfagas: `covered_mb` alto; `pass_ms`, `inline_ms` y `texture_mb` **por debajo** de la base (objetivo: unos −40 %); fps de tramos fluidos ±2 % (costo de leer desde GTT) |
| 4 | i2-bc1-256 | `set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=bc1 VICTORY_TEX_PERMUTE_MAX=256 2>&1 \| tee /tmp/game-run-i2-bc1.log; kern "$S"` | Texturas BC1 modo 5: sin bloques revueltos dentro de cuadros de 4 KiB (permutación mal hecha), sin texturas que se quedan viejas tras el streaming | `kernel: limpio`; `permuted textures: on`; `tex_permute made>0`, `live≤256`, `host_copied=0`, `refused_size=0`, `dropped_unmapped=0`, `pages>0` y `mb>0` en ráfagas, `full>0` cada pocos segundos, `skipped_slots>0`, `card_mb` razonable |
| 4b | i2-bc1-nofull | `set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=bc1 VICTORY_TEX_PERMUTE_MAX=256 VICTORY_TEX_PERMUTE_FULL_EVERY=0 2>&1 \| tee /tmp/game-run-i2-bc1-nofull.log; kern "$S"` | Si aparecen texturas que no se actualizan, hay escrituras sin aviso que solo cubre la re-permutación completa | Comparar contra la 4: si se ve igual, `FULL_EVERY` es solo un seguro |
| 5 | i2-all | `set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=all VICTORY_TEX_PERMUTE_MAX=0 2>&1 \| tee /tmp/game-run-i2-all.log; kern "$S"` | Todo el modo 5 (≈ la mitad de los bytes BC) | Lo de la 4; `mb` en ráfagas del orden de `remap_mb` del modo 5 (~15 MB/frame); `pass_ms`/`texture_mb` por debajo de la base; `drm-engine-gfx` sube como mucho unos 2–3 ms por frame |
| 6 | i1+i2-all | `set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=all VICTORY_TEX_IN_PLACE_MAX=0 VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=all VICTORY_TEX_PERMUTE_MAX=0 2>&1 \| tee /tmp/game-run-both.log; kern "$S"` | Toda la escena: igual a la base, sin regresiones visuales | Las dos líneas sanas. **`pass_ms` en ráfagas cerca de 0** (casi todo BC fuera de la pasada), `inline_ms` y `texture_mb` muy por debajo, y **menos frames ≥ 50 ms** que la base en la cinemática |

## Reglas

- Ante cualquier línea en `kern` (fallo de página, timeout o reset), **parar** y no seguir con la corrida siguiente; mandar el log y la salida de `kern`.
- Si una corrida sale mal visualmente, las siguientes del mismo tipo se saltan: la 3 depende de la 2, la 5 de la 4 y la 6 de la 3 y la 5.
- Para comparar con la base, tomar los segundos con `texture_mb > 10` en los dos logs (`grep 'texture_mb'` / `stats:`).

## Variables usadas, verificadas en el código final

| Variable | Dónde se lee |
|---|---|
| `VICTORY_ICD` | `env.sh:8` y `run.sh` (sustitución de `VK_DRIVER_FILES`) |
| `VICTORY_FRAME_INTERVAL_MS` | `crates/victory-gpu/src/frame.rs:45`; `run.sh:93` |
| `VICTORY_QUEUE_STATS` | `crates/victory-gpu/src/queuestats.rs:22` |
| `VICTORY_ROOM_TIMING` | `crates/victory-gpu/src/texture/action_memory.rs:76` y `:82` |
| `VICTORY_TEX_IN_PLACE` | `crates/victory-gpu/src/tex_in_place.rs:83` (`switch::on`) |
| `VICTORY_TEX_IN_PLACE_FORMATS` | `crates/victory-gpu/src/tex_in_place.rs:101` |
| `VICTORY_TEX_IN_PLACE_MAX` | `crates/victory-gpu/src/tex_in_place.rs:107` |
| `VICTORY_TEX_PERMUTE` | `crates/victory-gpu/src/tex_permute.rs:67` (`switch::on`) |
| `VICTORY_TEX_PERMUTE_FORMATS` | `crates/victory-gpu/src/tex_permute.rs:85` |
| `VICTORY_TEX_PERMUTE_MAX` | `crates/victory-gpu/src/tex_permute.rs:91` |
| `VICTORY_TEX_PERMUTE_FULL_EVERY` | `crates/victory-gpu/src/tex_permute.rs:103` |

## Tras la corrección (2026-12-05)

Preparación mínima (si `kern` no está ya definida en la shell):

```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
function kern; journalctl -k --since "$argv[1]" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"; end
```

Cada corrida: el mismo save, ir a la escena del arresto, jugar unos 3 min (incluida una ráfaga de streaming) y salir. Después de cada una, `kern "$S"`.

| # | Nombre | Comando | Qué mirar en pantalla | Contadores de éxito |
|---|---|---|---|---|
| a | i1-all-fixed | `set S (date '+%F %T'); ./run.sh play VICTORY_ICD=/home/emilianolx/victorylinux/.scratch/mesa-inplace-inst/share/vulkan/icd.d/radeon_icd.x86_64.json VICTORY_FRAME_INTERVAL_MS=0 VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=all VICTORY_TEX_IN_PLACE_MAX=0 2>&1 \| tee /tmp/game-run-i1-all-fixed.log; kern "$S"` | Ropa, piel y objetos (BC1): sin bloques de 4×4 revueltos; el streaming entra sin texturas que se queden viejas | `kernel: limpio`; `textures in place: on`; `gone_freed` ≈ 0; `kept_remapped > 0` en ráfagas; `covered_mb` **8–10 MB/frame** en ráfagas; `live` crece y se estabiliza; `in_place_copied=0`; `remap_gpu_mb` ≈ 0.1; los nuevos `missed_refused_mb`/`missed_live_mb`/`missed_unseen_mb` dicen dónde queda modo 10 BC (`missed_live_mb` debería ser 0); `pass_ms`/`inline_ms` por debajo de la base |
| b | i2-bc1-fixed | `set S (date '+%F %T'); ./run.sh play VICTORY_ICD=/home/emilianolx/victorylinux/.scratch/mesa-inplace-inst/share/vulkan/icd.d/radeon_icd.x86_64.json VICTORY_FRAME_INTERVAL_MS=0 VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=bc1 VICTORY_TEX_PERMUTE_MAX=256 2>&1 \| tee /tmp/game-run-i2-bc1-fixed.log; kern "$S"` | Texturas BC1 modo 5: sin bloques revueltos dentro de cuadros de 4 KiB; sin texturas que se queden viejas tras el streaming | `kernel: limpio`; `permuted textures: on`; `gone_freed=0`, `gone_landed=0`; `repermuted>0`; `grave` estable (no crece sin parar); `full` ≤ `live/8` por segundo; `full_mb` chico; `host_copied=0`; `refused_size=0`; `dropped_unmapped=0`; `pages>0`, `mb>0` en ráfagas; `card_mb + grave_mb ≤ 512`; `released` avanza con el barrido |
| c | i2-all-fixed | `set S (date '+%F %T'); ./run.sh play VICTORY_ICD=/home/emilianolx/victorylinux/.scratch/mesa-inplace-inst/share/vulkan/icd.d/radeon_icd.x86_64.json VICTORY_FRAME_INTERVAL_MS=0 VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=all VICTORY_TEX_PERMUTE_MAX=0 VICTORY_TEX_PERMUTE_MAX_MB=512 2>&1 \| tee /tmp/game-run-i2-all-fixed.log; kern "$S"` | Todo el modo 5 (≈ la mitad de los bytes BC): normales (BC5) e iluminación sin artefactos; pasar la carga y 3 min de juego | Lo de la corrida b; `card_mb + grave_mb ≤ 512`; `over_cap` > 0 solo si se llega al tope; `mb` en ráfagas del orden de `remap_mb` del modo 5 (~15 MB/frame); `pass_ms`/`texture_mb` por debajo de la base; `drm-engine-gfx` sube como mucho 2–3 ms por frame |
| d | both-fixed | `set S (date '+%F %T'); ./run.sh play VICTORY_ICD=/home/emilianolx/victorylinux/.scratch/mesa-inplace-inst/share/vulkan/icd.d/radeon_icd.x86_64.json VICTORY_FRAME_INTERVAL_MS=0 VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=all VICTORY_TEX_IN_PLACE_MAX=0 VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=all VICTORY_TEX_PERMUTE_MAX=0 VICTORY_TEX_PERMUTE_MAX_MB=512 2>&1 \| tee /tmp/game-run-both-fixed.log; kern "$S"` | Toda la escena: igual a la base, sin regresiones visuales | Las dos líneas sanas (`tex_in_place` y `tex_permute`); `pass_ms` en ráfagas cerca de 0; `inline_ms` y `texture_mb` muy por debajo; **menos frames ≥ 50 ms** que la base en la cinemática; `card_mb + grave_mb ≤ 512`; `kept_remapped > 0`; `missed_*` chicos (`missed_live_mb=0`); `gone_freed`/`gone_landed` ≈ 0 |

### Campos nuevos de las líneas de stats

- `stats: tex_in_place` agrega `kept_remapped` (texturas vivas que tocó un re-mapeo) y `missed_refused_mb`, `missed_live_mb`, `missed_unseen_mb` (bytes modo 10 BC que todavía se detilan).
- `stats: tex_permute` agrega `grave` (imágenes en el cementerio), `grave_mb`, `full_mb` (MB de re-permutaciones completas pedidas en el período) y `repermuted` (re-mapeos que re-permutaron en vez de soltar).

### Si aparece otro fallo con `VICTORY_TEX_PERMUTE_TRACE=1`

Agregar `VICTORY_TEX_PERMUTE_TRACE=1` a la corrida y buscar la dirección del kernel entre los rangos registrados:

```fish
grep -E 'permuted heap (made|freed)' /tmp/game-run-i2-all-fixed.log | python3 -c "
import sys,re
a=0x<DIR>
for l in sys.stdin:
    m=re.search(r'va=(0x[0-9a-f]+).*bytes=(\d+)',l)
    if m and int(m[1],16)<=a<int(m[1],16)+int(m[2]): print(l.strip())"
```

(reemplazar `<DIR>` por la dirección del kernel, sin `0x`).

## I-1 + I-2 tras I2-EFFECT

Un solo comando, con las dos funciones y el tope en 1024 MB:

```fish
set S (date '+%F %T'); ./run.sh play VICTORY_ICD=/home/emilianolx/victorylinux/.scratch/mesa-inplace-inst/share/vulkan/icd.d/radeon_icd.x86_64.json VICTORY_FRAME_INTERVAL_MS=0 VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=all VICTORY_TEX_IN_PLACE_MAX=0 VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=all VICTORY_TEX_PERMUTE_MAX=0 VICTORY_TEX_PERMUTE_MAX_MB=1024 VICTORY_TEX_PERMUTE_TRACE=1 2>&1 | tee /tmp/game-run-both-effect.log; kern "$S"
```

Si en `stats: tex_permute` aparece `capped_mb` alto con `shown_mb` cerca del tope, repetir con `VICTORY_TEX_PERMUTE_MAX_MB=1536`, según la VRAM libre.

### Criterio de éxito (segundos pesados, contra la base: `inline_ms` 34,0, `pass_ms` 13,8, `worked_map` 15,9, `worked_send` 20,1, aplicar 4,45 ms)

| Medida | Esperado |
|---|---|
| `kern` | limpio |
| `texture_modes` 5/bc/1/2d y 10/bc/1/2d | **< 1 MB/frame cada uno** |
| `index_pass inline_ms` | **≤ 15** (muy por debajo de 34: lo que queda es raw, arrays y objetos) |
| `lane_stood pass_ms` | < 8 |
| `worked_map_ms` | **≤ 15,9**, con "aplicar" ≤ 5 ms/frame en `page-mapping copies` |
| `worked_send_ms` | ≤ 20 |
| `tex_permute hook_ms` | < 0,3 |
| `tex_permute missed_capped_mb` + `missed_unseen_mb` | < 1 MB/frame (si `unseen` domina, queda el camino de objetos: C4) |
| `missed_live_mb` (los dos módulos) | 0 |
| `capped` | ~0 en régimen; `evicted`/`superseded` > 0, con `card_mb` ≤ tope |
| `shown_mb` | la VRAM real que pide la escena (dato para fijar el tope) |
| `host_copied`, `in_place_copied` | 0 |
| fps en los segundos pesados | por encima de 19,0 (base) |

**En pantalla:** igual que la base, sin bloques revueltos ni texturas viejas tras el streaming. Ante una textura vieja, revisar que `repermuted` > 0 en ese momento, y repetir con `VICTORY_TEX_PERMUTE_FULL_SECONDS=2` para aislar escrituras sin aviso.
