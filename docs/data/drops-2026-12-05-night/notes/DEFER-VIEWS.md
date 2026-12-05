# Diferir las primeras subidas de vistas nuevas (`VICTORY_DEFER_NEW_VIEWS=1`)

Repo `.scratch/victory-xmem`, rama `sync-upstream`, commit **`e404f8c`** (sobre `8dad7b2`). Solo `victory-gpu`: **no retraduce ni rehace el warm**.
Etiquetas: **[medido]**, **[leído]**, **[inferido]**.

## Lo que lo motiva (`slotuse2`, válida) [medido]
- En el arresto +6..13 s, la pasada subió 264 MB/s de **vistas nuevas**, y **93 %** no se muestreó en 1000 frames: precarga.
- En el resto de los bajones, las vistas nuevas tienen never 3–25 %, y sobre todos los bajones, 21 %. Por eso el mecanismo **no** toca nada más: los re-mapeos y las re-subidas de texturas en uso quedan como están.

## Lo que encontré en el código antes de diseñar [leído]
- **Las primeras subidas ya salen del hilo crítico en su parte cara:**
  - `texture::ahead` lee, destila y copia en hilos propios y en una cola de copia propia: 90.000 texturas y 3,1 GB en `slotuse2` [medido, línea `textures uploaded ahead of the lists`];
  - el slot se muestra cuando la copia corrió.
- **Lo que una vista nueva cuesta todavía en la pasada**, por slot: leer la vista, chequear la memoria mapeada (`mapped_bytes`), la copia host y el `mirror`, el staging (`texture::staging`) y la contabilidad.
- **Consecuencia:** "sacarla de la pasada" quiere decir **no procesarla en este frame**. El slot queda vencido para un frame posterior, con un tope de MB por frame, y la subida en sí sigue yendo por `ahead`.
- **Arreglo necesario de paso:** `ahead` solo toma texturas hechas en el último segundo (`pool::fresh`). Una vista que espera 30 frames (1–1,5 s a 20–30 fps) habría vuelto a subirse **dentro** de la pasada, destilada en el hilo crítico. Ahora una vista que salió de la espera puede ir por `ahead` aunque ya no sea fresca (`defer_views::going`).

## Diseño (`crates/victory-gpu/src/defer_views.rs` + ganchos)
- **Candidata** (`draw.rs::defer_new_view`):
  - slot vencido por `Why::View`;
  - vista colocada de textura con memoria;
  - `resource::never_filled`: sin copia host, o una a la que nunca se le pidió subida (`ahead` = `NONE` y `holds` vacío). No crea ni lee nada.
- **Decisión por textura** (clave = dirección del título, como en `ahead_work`):
  1. **`Used`**: la GPU la muestreó mientras esperaba (`VICTORY_SLOT_USE=1`, vía `slot_use` → `defer_views::used_many`). Va.
  2. **`Aged`**: esperó `VICTORY_DEFER_NEW_VIEWS_FRAMES` frames (default **30**). Va.
  3. **`Share`**: entra en el tope del frame, `VICTORY_DEFER_NEW_VIEWS_MB` (default **4 MB/frame**). Va y consume el tope.
  4. **`Wait`**: en otro caso. `TextureQueue::defer` la deja vencida **2 frames después, con el mismo motivo** (`later()` la habría pasado a `Backoff`), y la pasada sigue con el próximo slot sin tocar nada más.
- **Promoción por re-mapeo o escritura:** si un `CopyPageMappings` o una escritura (DirectStorage, etc.) cae sobre su memoria, el slot vence por `Remapped`/`Content`. Ya no es candidata, la pasada la procesa como hoy, y `defer_views::taken` la saca de la espera (`promoted_map`). No agrega costo.
- **Camino rápido:** un slot que ya espera se reconoce por su índice y su número de escritura (`waiting_slot`), sin volver a leer la vista. Si el título reescribió el slot, cambia la escritura y se evalúa de cero.
- **Higiene:** una espera que nadie consulta en 4×30 frames (slot reescrito o vista ida) se descarta.
- **Invariantes:**
  - una textura diferida nunca se marca como lista: su slot muestra lo que muestra hoy cuando la pasada se queda sin presupuesto (lo que el `mirror` dejó: la copia sin llenar o la vista anterior o neutra);
  - no se agrega ninguna lectura de memoria del título;
  - con el switch apagado, el comportamiento es el de siempre (la única diferencia es un `Cell<bool>` por slot).
- **Métrica de calidad** (`stats: defer_views`, con `VICTORY_QUEUE_STATS=1`), por segundo:
  - `deferred_mb` (lo que empezó a esperar), `uploaded_mb` (lo que esperó y se subió), `waiting`;
  - `aged`, `promoted_use`, `promoted_map`;
  - **`seen_before_ready`** y **`seen_before_ready_mb`**: texturas diferidas que la GPU muestreó **antes** de estar subidas, o sea que se vieron sin contenido;
  - histograma de cuánto duró cada caso, desde el primer muestreo visto hasta un frame después de pedir la subida: `frames_1`, `frames_2_3`, `frames_4_10`, `frames_10p`.
  - **Ojo:** la marca de la GPU llega **3–5 frames tarde** (copia cada 2 frames + readback). Un caso promovido por uso dura **por construcción ≥ 3–5 frames**; `frames_1` solo aparece si otra vía (el tope o un re-mapeo) la subió antes [inferido].
- **Tests** (`defer_views::tests`, 6): tope por frame, contado una vez; vejez; promoción por uso con caso "visto antes de listo" y su duración; promoción por re-mapeo; camino rápido por slot; tramos del histograma.

## Costo esperado [inferido]
- **CPU:** por slot en espera, cada 2 frames, un lock de la cola y una búsqueda en un mapa. Del orden de microsegundos por slot; con ~1.000–2.500 slots esperando en el pico, ~1–3 ms cada 2 frames. Es menos que procesar esas vistas.
- **Calidad:** una textura nueva que aparece en pantalla antes de subirse se ve como hoy con la pasada sin presupuesto, durante unos 3–5 frames si la adelanta su uso, o hasta 30 frames si no hay `VICTORY_SLOT_USE`.
- **Riesgo de no ganar nada:** si casi todo termina en `aged` dentro del mismo bajón (bajones de 1–3 s contra 30 frames ≈ 1 s), el trabajo solo se corre un segundo. `aged` contra `deferred_mb` lo muestra.
  - **Ajustes posibles:** `_FRAMES` más alto (60–90) y `_MB` más bajo. Con `VICTORY_SLOT_USE=1` la red real es el uso, y la vejez es solo el último recurso.

## Criterio de éxito (fijado antes de correr)
Comparación A/B en la misma ruta, las dos con `VICTORY_SLOT_USE=1` (para la métrica).
- **Instante objetivo:** el arresto +6..13 s (grupos `+8` y `+12` de `moments.py`).
- **Éxito** si se cumplen las tres:
  1. **Instante objetivo:**
     - `index_pass inline_ms` (columna `pass`) y `lane_stood pass_ms` (`lane_pass`) bajan **≥ 40 %** contra `off` (en `slotuse2` fueron 26 y 25 ms, y 14 ms);
     - y `worst_ms` baja (en `slotuse2`, 100–119 ms).
  2. **Resto:** en los demás bajones y en los tranquilos, mediana de fps y de `worst_ms` **no peor que 10 %** que `off`; segundos con un frame > 100 ms **no más** que en `off`.
  3. **Calidad:**
     - `seen_before_ready` ≤ **30 por minuto** en promedio;
     - **≥ 80 %** de los casos en `frames_2_3 + frames_4_10`, **≤ 5 %** en `frames_10p` (≤ 3 frames no es alcanzable por la latencia de la marca);
     - y a la vista, sin texturas negras o grises sostenidas en el arresto.
- **Fracaso:** si `aged` es la mayoría de lo diferido **y** el instante objetivo no mejora (el trabajo solo se corrió), o si `seen_before_ready` supera 120 por minuto (se difiere lo que sí se usa).
- **Si el resultado es mixto:** repetir con `VICTORY_DEFER_NEW_VIEWS_FRAMES=90` antes de descartar.

## Comandos (fish)
Antes: `ps -eo args | grep -i "victory\.exe" | grep -v grep` vacío. Ninguna de las dos corridas debería traducir ni rehacer el warm.

**A, sin el switch** (es la configuración de `slotuse2`, con este build):
```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
set ICD /home/emilianolx/victorylinux/.scratch/mesa-stats-inst/share/vulkan/icd.d/radeon_icd.x86_64.json
set S (date '+%F %T'); ./run.sh play VICTORY_ICD=$ICD VICTORY_FRAME_INTERVAL_MS=0 RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1 VICTORY_PAGES=0 VICTORY_LAZY_HIDDEN=1 RADV_UM_DELAY_VA=1 VICTORY_SLOT_USE=1 2>&1 | tee /tmp/game-run-defer-off.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"
```

**B, con el switch:**
```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
set ICD /home/emilianolx/victorylinux/.scratch/mesa-stats-inst/share/vulkan/icd.d/radeon_icd.x86_64.json
set S (date '+%F %T'); ./run.sh play VICTORY_ICD=$ICD VICTORY_FRAME_INTERVAL_MS=0 RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1 VICTORY_PAGES=0 VICTORY_LAZY_HIDDEN=1 RADV_UM_DELAY_VA=1 VICTORY_SLOT_USE=1 VICTORY_DEFER_NEW_VIEWS=1 2>&1 | tee /tmp/game-run-defer-on.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"
```

**Lectura:**
```fish
python3 /home/emilianolx/victorylinux/runs/moments/moments.py /tmp/game-run-defer-on.log /tmp/game-run-defer-off.log
grep -a 'new views: first uploads' /tmp/game-run-defer-on.log | head -1
grep -a 'stats: defer_views' /tmp/game-run-defer-on.log | sed 's/\x1b\[[0-9;]*m//g' | awk '{for(i=1;i<=NF;i++) if($i ~ /^(deferred_mb|aged|promoted_use|promoted_map|seen_before_ready|frames_[0-9_p]+)=/){split($i,a,"="); s[a[1]]+=a[2]}} END{for(k in s) print k, s[k]}'
```
- `moments.py` ahora muestra por instante `pass` (inline), `lane_pass` (lane parado por la pasada) y la línea `defer` (diferido, subido, esperando, aged, uso, map, visto antes de listo).
- **Misma ruta** para las dos corridas: el save, el arresto y la cafetería, con ~30 s extra al final.

## Verificación del commit
- `check` release y diag sin warnings; `./build.sh` OK.
- **Tests:** `defer_views` 6/6. En la suite de `victory-gpu`, sin `watch::` (intermitentes, ver `SLOT-USE-VALIDITY.md`) y sin `views_die_with_their_resource`, quedan las 2 fallas preexistentes de `indirect::tests` y nada más.
- `git diff 8dad7b2 -- crates/victory-shader`: vacío.
