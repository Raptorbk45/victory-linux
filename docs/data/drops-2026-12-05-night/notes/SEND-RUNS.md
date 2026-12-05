# Corridas de `worked_send`: contador, `STAGE_AHEAD`, `LATE_MOST`

Repo `.scratch/victory-xmem`, rama `sync-upstream`. Commits locales, sin push, todos sobre `e404f8c`:

| Commit | Qué |
|---|---|
| `fba83ea` | `stats: send`: el tiempo del lane en sus envíos, parte por parte, contra `worked_send_ms` |
| `bc877b3` | `VICTORY_LATE_MOST=<n>` (64–4096; 256 sin la variable) + `stats: late_most` + aviso de slots dinámicos agotados |
| `fc4110b` | `VICTORY_STAGE_AHEAD=1` (apagado por defecto) + `stats: stage_ahead` |
| `0e9fb53` | `VICTORY_STAGE_AHEAD=guard`: variante que pone guardas en la memoria de vistas que hoy no avisa de escrituras |

- No toca `victory-shader`: **no hay re-traducción ni re-warm**.
- `check` release y diag sin warnings; `./build.sh` release OK.
- Tests nuevos: `send_stats` 3, `late_most` 1 y `stage_ahead` 3, todos OK. El resto de `victory-gpu` (sin `watch::` ni `views_die_with_their_resource`) da las 2 fallas de siempre de `indirect::tests`. `watch::` sigue intermitente igual que antes: 4 a 6 fallas, contra 4 sin el cambio. `written_pages_are_reported_to_every_asker`, que falló en una vuelta, pasa sola 3 de 3.
- Resumen de un log: `python3 /home/emilianolx/victorylinux/runs/moments/send/runs.py LOG…`. Separa pesados (fps < 25), livianos (fps ≥ 40) y todos.

## Formato de las líneas nuevas (solo con `VICTORY_QUEUE_STATS=1`, una por segundo)

### `stats: send` (siempre que esté `VICTORY_QUEUE_STATS=1`)
```
INFO stats: send worked_send_ms=… parts_ms=… gap_ms=… valid=true|false own_ms=… other_ms=… lock_ms=… flights_ms=… sweep_ms=… ask_ms=… front_ms=… steps_ms=… step_copy_ms=… step_placed_ms=… step_run_ms=… fill_ms=… tex_ms=… flush_ms=… finish_ms=… prelude_ms=… last_ms=… card_ms=… heaps_ms=… waiting_ms=… execute_ms=… noting_ms=… land_most_ms=… land_other_ms=… reset_ms=… submissions=… steps=… copies=… refreshes=… uploads=… first_uploads=… lock_wait_ms=… front_tex_cpu_ms=… front_buf_cpu_ms=… tex_stage_mb=… tex_other_mb=… stage_to_send=a/b/c/d/e
```
Todo va en ms por frame, salvo que se indique otra cosa.
- **Validez:** `worked_send_ms` es el mismo número que `stats: lane_stood`. `parts_ms` es la suma de las 24 partes `*_ms` (desde `other_ms` hasta `reset_ms`), `gap_ms = worked_send_ms − parts_ms`, y `valid` vale `|gap| ≤ 0,5`. `own_ms` es el total medido por el propio contador.
- **Partes:** son **exclusivas** (lo anidado se descuenta) y solo del hilo del lane, en sus `Job::Run`/`Joined`.
  - `front`: los refrescos por delante (`refresh_front`).
  - `steps`: los pasos de las listas, sin las sub-partes.
  - `step_copy`/`step_placed`/`step_run`: pasos `Copy`/`Placed`/`Run`+`Host`.
  - `fill`/`tex`/`flush`: llenados, texturas y copias puestas al día, estén donde estén dentro de los pasos o del final.
  - `finish`: `finish_refresh`. `prelude`: grabar los preludios.
  - `last`: el resto del último refresco. `card`: copias en la tarjeta.
  - `heaps`: la espera de los registros de los heaps. `waiting`: `make_waiting` + `before_send`.
  - `execute`: `ExecuteCommandLists` + `Signal`. `noting`: lo que queda en el aire.
  - `land_most`: la espera de "listas en el aire" (el tope). `land_other`: cualquier otra espera de aterrizaje, incluida la de vuelos que escriben lo que se lee.
  - `reset`: `land()`. `other`: el resto del job.
- **Conteos:** `submissions`, `steps`, `copies`, `refreshes`, `uploads` y `first_uploads` son por frame.
- **Otros campos:**
  - `lock_wait_ms`: espera del lane por el lock `last` de una textura (`note_held`) y por `states`/`twins` de los preludios.
  - `front_*_cpu_ms`: CPU de todos los hilos en los refrescos por delante, de texturas y de buffers.
  - `tex_stage_mb`/`tex_other_mb`: MB por frame que leyeron los refrescos al enviar, de staging de la pasada o de otros.
  - `stage_to_send`: cantidad de stagings de la pasada (no por frame) cuyo primer refresco al enviar llegó a < 2 / 2–5 / 5–10 / 10–20 / ≥ 20 ms de creados.
- **Ojo:** si una línea cae en medio de un envío largo, ese segundo puede dar `valid=false`. La validez se juzga sobre la corrida entera (`runs.py` imprime la suma).

### `stats: late_most`
```
INFO stats: late_most most=256 in_air_most=… dynamic_free_least_pct=… dynamic_refused=…
```
- `in_air_most`: el máximo de listas en el aire visto en el segundo.
- `dynamic_free_least_pct`: el mínimo de slots dinámicos libres de un heap después de tomar, en % (100 = no se tomó ninguno).
- `dynamic_refused`: tablas rechazadas por falta de slots en el segundo.
- **Aviso** (sin `QUEUE_STATS`, solo si `VICTORY_LATE_MOST` está puesto y hubo rechazos):
  ```
  WARN victory_gpu::host: VICTORY_LATE_MOST: dynamic descriptor slots ran out this second (tables not made: draws lose their constants); use a lower number most=… refused=… free_least_percent=…
  ```
- Al arrancar, con la variable puesta: `INFO victory_gpu::host: lists in the air at most before the lane waits for the card (VICTORY_LATE_MOST; 256 unset) most=512`.

### `stats: stage_ahead` (solo con `VICTORY_STAGE_AHEAD` encendido)
```
INFO stats: stage_ahead offered=… full=… read=… read_mb=… read_ms=… taken=… avoided_mb=… lane_waits=… lane_wait_ms=… redo_not_started=… redo_untracked=… redo_changed=… redo_written=… redo_lost=… guarded=… queued_mb=…
```
Por frame:
- `offered`: stagings de la pasada que se entregaron a los hilos. `full`: los que no, porque había ≥ 64 MiB en cola.
- `read`/`read_mb`/`read_ms`: lo que leyeron y destilaron los hilos `stage ahead 0/1` (CPU de esos hilos, fuera del lane).
- `taken`/`avoided_mb`: lo que el lane tomó sin releer ni redestilar. Es la ganancia.
- `lane_waits`/`lane_wait_ms`: veces y ms que el lane esperó un destilado en curso.
- `redo_*`: veces que el lane lo hizo él mismo, como hoy:
  - `not_started`: el hilo no lo había empezado;
  - `untracked`: memoria que no avisa de escrituras, o cambió antes de la lectura;
  - `changed`: re-mapeo, DirectStorage, archivo, escritura de la GPU aterrizada o escritura de contenido avisada, después de la lectura;
  - `written`: el write-watch o las guardas vieron una escritura;
  - `lost`: el registro de cambios se desbordó.
- `guarded`: veces que se pusieron guardas para la lectura (solo con `=guard`).
- `queued_mb`: lo que había en cola al imprimir la línea (no es por frame).
- Al arrancar: `INFO … texture passes' uploads read and detiled by threads of ours when they are staged, not at their submission (VICTORY_STAGE_AHEAD)`.

## Qué hace `VICTORY_STAGE_AHEAD` (para leer los números)
1. **En la pasada.** Cuando la pasada deja un staging para subir (`upload_from` con `PICKING`, nunca subido), se encola. Hacerlo en el hilo del título cuesta un CAS, un lock y un notify.
2. **En los hilos `stage ahead 0/1`.**
   - Si desde que se encoló nada lo cambió, toman un sello: `watch::tracked`, que es el write-watch del kernel o las guardas de vistas ya limpias y publicadas. No pone guardas nuevas, salvo con `=guard`.
   - Anotan el número del registro de cambios.
   - Leen y destilan con el mismo `refresh_now` del lane, en el staging nuevo que todavía nadie sube.
3. **Al enviar.** En `refresh_or_defer` el lane toma el staging tal como quedó solo si se cumplen las tres:
   - el registro no tiene cambios que se superpongan después del número anotado (`remapped_by`, que cubre mapeo, DirectStorage, archivo, GPU y guardas devueltas, y `texture_writes`);
   - el write-watch o las guardas no ven páginas escritas después del sello;
   - la memoria sigue avisando.

   Si falla cualquiera, vuelve `Last` al estado inicial y lee y destila como hoy. Si el hilo está en medio, el lane espera (`lane_wait_ms`). Si no empezó, se lo saca y lo hace él.
4. **Riesgo conocido de antemano [inferido].** Gran parte de las texturas de la pasada podría vivir en memoria de vistas que no está protegida. Esa memoria no avisa de escrituras de CPU, así que con `=1` caería en `redo_untracked` y no se ganaría nada. Para eso está `=guard`: le pone guardas como hoy se hace con las texturas de tabla, y las escrituras del título ahí provocan un fallo de página (el primero).

## Configuración base nueva y comandos (fish)
Antes de cada corrida: `ps -eo args | grep -i "victory\.exe" | grep -v grep` tiene que salir vacío. Las tres corridas en la **misma ruta** de `m-*`. Si se puede, 2 corridas por configuración (`…1.log`, `…2.log`).

```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
set ICD /home/emilianolx/victorylinux/.scratch/mesa-stats-inst/share/vulkan/icd.d/radeon_icd.x86_64.json
set BASE VICTORY_ICD=$ICD VICTORY_FRAME_INTERVAL_MS=0 RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1 VICTORY_PAGES=0 VICTORY_LAZY_HIDDEN=1

# (a) base nueva con el contador
set S (date '+%F %T'); ./run.sh play $BASE 2>&1 | tee /tmp/game-run-s-a1.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"

# (b) + VICTORY_STAGE_AHEAD=1
set S (date '+%F %T'); ./run.sh play $BASE VICTORY_STAGE_AHEAD=1 2>&1 | tee /tmp/game-run-s-b1.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"

# (c) + VICTORY_LATE_MOST=512
set S (date '+%F %T'); ./run.sh play $BASE VICTORY_LATE_MOST=512 2>&1 | tee /tmp/game-run-s-c1.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"

# (b2) solo si (b) da redo_untracked ≥ 50 % de offered: + VICTORY_STAGE_AHEAD=guard
set S (date '+%F %T'); ./run.sh play $BASE VICTORY_STAGE_AHEAD=guard 2>&1 | tee /tmp/game-run-s-b2g.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"
```
**Lectura:**
```fish
python3 /home/emilianolx/victorylinux/runs/moments/send/runs.py /tmp/game-run-s-a1.log /tmp/game-run-s-b1.log /tmp/game-run-s-c1.log
grep -a -c 'VICTORY_LATE_MOST: dynamic descriptor slots ran out' /tmp/game-run-s-c1.log
grep -a 'stats: texture_late' /tmp/game-run-s-a1.log /tmp/game-run-s-b1.log | sed 's/\x1b\[[0-9;]*m//g' | grep written_to_shown | tail -3
```

## Criterios fijados de antemano
"Pesados" = segundos con fps < 25; "livianos" = fps ≥ 40. Siempre se compara contra (a), salvo en (a) mismo.

### (a) Base nueva con el contador
- **El contador es válido** si se cumplen las tres:
  1. sobre la corrida entera, `|Σ gap| / Σ worked_send` ≤ **3 %**, y ≥ **90 %** de los segundos con `valid=true`;
  2. `land_most_ms` coincide ±0,3 ms con los "256 lists in the air (… ms)" de la línea `submissions sent ahead per frame` del mismo segundo (media de la corrida);
  3. en pesados, `front + steps + step_* + fill + tex + flush + finish + prelude + last + card + heaps + waiting` queda dentro de ±1,5 ms de `preparing_ms`.
  - Si falla, no se sigue con (b) ni (c) hasta corregir el contador.
- **Qué decide:**
  - La parte más grande en pesados, sin contar `land_most`, es el siguiente blanco.
  - Si `lock_wait_ms` ≥ 1 ms en pesados, va la variante (a) de C2 de `SEND.md` (leer `hash`/`print` sin el lock).
  - Si `prelude_ms` ≥ 2, va la variante (b): preludios en paralelo.
  - Si `heaps_ms` ≥ 2, va la variante (c): pedir los registros de los heaps antes.
  - `stage_to_send`: si < 40 % de los stagings llega con ≥ 5 ms, se espera poco de (b), porque los hilos no alcanzan a terminar.

### (b) `VICTORY_STAGE_AHEAD=1`
- **Éxito** si se cumplen las cuatro:
  1. en pesados, `avoided_mb` ≥ **50 %** del `tex_stage_mb` de (a);
  2. en pesados, `tex_ms + front_ms` (de `stats: send`) **−40 %** y `worked_send_ms` **−2,5 ms** contra (a);
  3. `lane_wait_ms` ≤ **0,5** en pesados y `frame_ms` de pesados no peor que (a) (idealmente −2 ms);
  4. **calidad:**
     - `texture_late written_to_shown` media ±10 % de (a);
     - sin texturas negras, grises o viejas a la vista;
     - kernel limpio.
- **Sin efecto** (no se descarta la idea, se cambia de variante): si `redo_untracked` ≥ 50 % de `offered`, correr (b2).
- **Fracaso:** si `avoided_mb` < 20 % de `read_mb` por `redo_changed` + `redo_written` (la memoria cambia de verdad entre staging y envío), o si sube `worst_ms` de pesados más de 10 %.

### (b2) `VICTORY_STAGE_AHEAD=guard` (solo si (b) quedó sin efecto)
- Mismo criterio que (b), más dos condiciones:
  - el `inline_ms` del título y `frame_ms` de livianos **no suben más de 1 ms / 3 %**, que es el costo de los fallos de página por las guardas;
  - `guarded` > 0.

### (c) `VICTORY_LATE_MOST=512`
- **Éxito** si se cumplen las cuatro:
  1. **seguridad:** `dynamic_refused` = 0 en toda la corrida, ningún aviso `VICTORY_LATE_MOST: dynamic descriptor slots ran out`, y `dynamic_free_least_pct` ≥ **10**;
  2. en pesados, `clock idle_behind_us_ms` **−1 ms** y `frame_ms` **−2 ms** contra (a);
  3. en livianos, fps ±3 % de (a);
  4. `in_air_most` > 256: confirma que el tope realmente se movió.
- **Fracaso inmediato:** cualquier rechazo de slots o aviso. Las tablas no hechas hacen que los draws pierdan sus constantes.
- **Sin efecto:** `land_most_ms` baja pero `idle_behind` y `frame_ms` de pesados no se mueven. En ese caso se confirma que la espera era solo contrapresión y no se sigue.
