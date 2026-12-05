# Upstream (`lobomfz/VIctory-xmem`) frente a nuestras caídas en cinemáticas

Investigación de solo lectura, 4 dic 2026. Fuentes: API de GitHub autenticada
(issues, PRs, comentarios, `/pulls/N/files`, `compare/1152b9c...main`) y el
árbol local `/home/emilianolx/victorylinux/.scratch/victory-xmem` (rama
`sync-upstream`, HEAD `af62ae4`, base upstream `1152b9c`), consultado con
`git log` y `git merge-base --is-ancestor`, sin fetch.

"En rama" = el commit es ancestro de nuestro HEAD. "No en rama" = upstream lo
tiene después de `1152b9c` y localmente no existe el objeto.

Partes de nuestro problema (de `docs/drops-2026-12-04.md`):
**[M]** mapeos/flush UM (`Job::Map`, drenaje, `radv_amdgpu_um_flush`),
**[V]** esperas de valores escritos por la GPU (`lane_stood value_ms`),
**[E]** preparar y enviar (`worked_send_ms`),
**[T]** texturas/streaming (volumen de refrescos),
**[R]** texturas rotas (negras, basura, confetti).

---

## 1. Resumen

- Nadie upstream midió ni explicó todavía **[V]**. Lo más cercano es un dato
  de Benflex1 en #365: al sacar el drenaje periódico (#354), el tiempo pasó
  a "waits for flights it reads from" (4 → 9 ms por frame con pico). Eso es
  la misma familia de esperas: el lane vacía la GPU antes de seguir.
- El código explica el turno lane/GPU (sección 7): `host::late_met` y
  `late_blocked` llaman a `settle` cuando no pueden probar que lo que se
  espera o se lee no lo escribe un vuelo en curso, y `settle` espera a que
  la GPU termine todo. Hay un contador por motivo que no aparece en nuestras
  mediciones (`submissions sent ahead per frame: … waits for their landing`).
  Ese es el próximo paso.
- **[M]**: Benflex1 (#365) llegó a lo mismo que nosotros por otra vía. El 78 %
  de `Job::Map` es esperar el lock de `queue_drained`. Quitar ese drenaje
  bajó el mapeo un 82 % **sin mejorar el ritmo de frames**: la espera
  reapareció en "the line: a submission". Avisa que nuestro
  `LAZY_HIDDEN` + `DELAY_VA` (17 → 9 ms sin bajar las caídas) va a terminar
  igual. Upstream no tiene `DELAY_UPDATE` ni nada parecido. #217 y #222
  (Mesa) optimizan la búsqueda en el árbol, no los 40 µs por página del
  ioctl. Midieron −0,6 %, dentro del ruido.
- Posteriores a `1152b9c`, para traer ya: **#503** (`a863a79`, una ranura
  que espera conserva su textura, 4 líneas) contra el parpadeo gris/negro;
  **#459** (`51704b2` + `12b71f7`, alineación ajustada de texturas, menos
  copias soltadas por falta de lugar) y **#458** (`d7ee411`, buffers de envío
  reutilizados), que tocan **[T]** y **[E]**; **#439** (`68aed68`, nombre del
  `Job::Map` en el timeline), trivial. Ningún commit posterior toca
  `queue.rs`, `um/` (salvo una función de log), `xmem/bind.rs` ni
  `patches/mesa.patch`.
- Abierto y prometedor: **#355** (el barrido ya no vacía la GPU cada 1,5 s).
  En una RX 7800 XT **sin** generación de frames bajó los frames ≥ 50 ms de
  103,8 a 49,8 por minuto, con 98 min de juego, sin errores.
- Riesgo de nuestro `VICTORY_LAZY_HIDDEN=1` (`a057182`): su origen es #451.
  Allí se avisa que con alias ocultos DirectStorage (`into_bound`) falla con
  `ERROR_NOACCESS` y el título aborta (`0x80000003`). El autor lo arregló con
  `lazy::window_made` antes de la lectura, y nuestro port no lo trae.

---

## 2. Commits de upstream `main` posteriores a `1152b9c`

`compare/1152b9c...main`: 71 commits por delante, 0 por detrás, 43 archivos.
Los que tocan las rutas pedidas:

| Archivo | Cambio upstream | Commit / PR | En rama | Relevancia |
|---|---|---|---|---|
| `queue/behind.rs` | +1 línea: `Job::Map(..) => "the line: page mappings"` (solo el nombre en el timeline) | `68aed68` (#439) | No | [M] diagnóstico. Traer (trivial) |
| `queue.rs` (copy_page_mappings) | sin cambios | — | — | — |
| `um.rs` | +9: imprime `residency::reads_line()` y, en diagnostics, `behind_line` | `2c5a5db` (#475) | No | solo log |
| `um/lazy.rs` | +6: `wanted_at(at)` para ese log | `2c5a5db` (#475) | No | solo log |
| `um/residency.rs` | +302: línea "qué páginas en la tarjeta la tarjeta lee" | `2c5a5db`, `345f3ae` (#475) | No | diagnóstico de residencia, opcional |
| `xmem/bind.rs` | sin cambios | — | — | — |
| `patches/mesa.patch` | sin cambios | — | — | — |
| timeline | el mismo `68aed68` | #439 | No | ver arriba |

Otros posteriores que importan para nosotros:

| Commit | PR | Qué hace (números del autor) | Toca | En rama | ¿Traer? |
|---|---|---|---|---|---|
| `a863a79` | #503 | `descriptor/host.rs` 4 líneas: una ranura cuya textura no está lista conserva la anterior aunque `room_lately()` sea falso. Mostraba la neutra en 79–86 % de los casos; ahora 55 %. "Parpadeo gris constante → ocasional" (RX 7600 XT 8 GB) | [R] | No | **Sí**, primero |
| `51704b2`, `12b71f7` | #459 | Texturas colocadas con `D3D12_RESOURCE_FLAG_USE_TIGHT_ALIGNMENT`: redondeo 1.161 → 108 MB, bloques 64 → 56, "slots held back for want of room" 152 → 0, copias soltadas por espacio 6.495 → 3.359 MB (RX 9070 XT, RADV, sin pérdidas de dispositivo; test nuevo de 500 lecturas). Antes, `VICTORY_POOL_SMALL` a 4 KiB causó 2 pérdidas de dispositivo | [T][R] | No | **Sí**, probar en la escena (menos expulsión → menos re-subidas) |
| `d7ee411` | #458 | `host/send.rs`: buffers de subida por envío en potencias de 2, reutilizados al terminar el envío; sueltos a los 10 s o pasando 768 MB. Antes ~570 MB vivos; después 3 vivos y 6 creados en 6 min. Medido con HW RT, sin juego en este main | [E] | No | Sí (menos creación de BO por envío en el lane) |
| `500e68d` | #400 | `VICTORY_FRAME_INTERVAL_MS` sin definir deja el ritmo del título | — | No | Neutro (run.sh fija el valor) |
| `a8df01c` | #466 | race TOCTOU en `range_allocator` del loader | estabilidad | No | Sí, barato |
| framegen ML, fidelityfx, xuser, chores | varios | — | — | No | No para esto |

---

## 3. Issues pedidos

### #359 — "when getting lucia from prison game goes from ~15fps to 1-2 fps"
- **Estado:** abierto. Solo responde un usuario.
- **Contenido:** RX 6600, R7 5800X, FSR3 performance y FG activada, `VICTORY_LOD_SCALE=0.5`, sombras bajas. Commits `29e8633…4b9947e` y `fcd3389…b3fb838`. Cerca de la prisión cae a ~8 fps, y después de la cinemática del bote con Cal a 2. Sin logs ni análisis.
- **Toca:** la misma escena que la nuestra; no aporta causa.
- **En rama:** no aplica.
- **¿Vale probar?** Sirve para comentar ahí nuestros números (issue #2) cuando los tengamos.

### #365 — "Driving fast: long frames come largely from lazy-page faults, long list calls and the submit sweep"
- **Estado:** abierto. Es el hilo upstream más útil para nosotros.
- **Midió:**
  - ramc1312 (RX 7900 XTX, conduciendo): en frames ≥ 50 ms crecen `a fault looked at` 0,7 → 6,3 ms, `long list call` 0,7 → 5,9, `submit: sweep` 0 → 4,6 y `XMemMapPhysicalPages` → 1,7. Lo nuestro suma ~20 ms; el título, ~4.
  - Fran-co-F (RX 9070 XT, **la apertura de la prisión**, `1152b9c`, 677 frames de 50–130 ms):
    - el título fuera de nuestros spans: 15,9 → 28,9 ms;
    - Sleep: 2,4 → 8,0;
    - fallos: 0,1 → 6,8;
    - residencia: 0 → 2,8;
    - "the line: a wait that is met": 0,1 → 1,0. Ese era el nombre que tenía `Job::Map` antes de #439.
  - Fran-co-F, lock de las guardas: hasta 74 ms, agrupado en 3 de 19 tramos.
  - **Benflex1** (giros de cámara):
    - `Job::Map` 14 ms por frame con pico y 3,3 en frames normales; el 78 % de las muestras espera el lock de d3d12core `LockCommandQueue` (`queue_drained`), el remapeo es el 13 %;
    - **sin `queue_drained` (experimento local): mapeo −82 %, ritmo igual; la espera reaparece en "the line: a submission"**;
    - con #354 el tiempo se movió a la barrera de mapeo (14 → 20 ms) y a **"waits for flights it reads from" (4 → 9 ms)**;
    - lo único que quitó trabajo fue HW RT (#342): espera de GPU 15,5 → 6,1 ms.
  - ramc1312, segunda ronda:
    - `VICTORY_LOD_SCALE=0.35` reduce los frames ≥ 50 ms a la mitad (≈ 450 → 210–230);
    - `PAGES=0` ayuda algo;
    - `LATE_FENCE`, `PAGES_SEEN`, `SMALL_CULL`, `WORLD_DIST_SCALE`, `TILE_HEAP_MB`, `PARTS_ONE_CALL` y `KEEP_HOST_BUFFERS` quedan dentro de la dispersión.
  - #354 en esa ruta: los frames ≥ 50 ms no cambian; los ≥ 80 bajan (66–95 contra 99–113).
- **Toca:** [M] directamente (confirma que lo caro de `Job::Map` es el drenaje, no el remapeo). También [V] y [E] (el drenaje solo se mueve) y [T].
- **En rama:** es un issue. Nuestro `554bc30` + `f1181ee` es la misma idea medida de otra forma.
- **¿Vale probar?** El resultado de Benflex1 cuenta como predicción. `MAP_DRAIN_CARD` sin drenaje va a mover la espera a la siguiente sumisión. Conviene comentar nuestros números ahí.

### #159 — "Frame drops when entering new areas track texture upload volume"
- **Estado:** abierto.
- **Midió (RX 9070 XT / 5700X3D, `6dbc3e7`):**
  - bloques lentos: 20 fps, `preparing` 10,1 ms, `copy` 4,8, `texture_mb` 13,8, `gpu_wait` plano (8,1); los peores, 15–25 MB por frame;
  - bajar el LOD un 24 % no movió los fps;
  - FG de FidelityFX a la mitad de los fps reales: en RADV la cola del proxy comparte la cola gráfica, y el `Present` bloquea el hilo de envío ~30 ms (coil111). Se resolvió con #253 (FG directa, fuera del proxy).
- **Toca:** [T] y [E]. Es nuestra misma correlación con el volumen de texturas.
- **En rama:** n/a. #253 está mergeado antes de `1152b9c`.
- **¿Vale probar?** Si la escena se juega con FG, usar `VICTORY_FIDELITYFX_FRAMEGEN_DIRECT=1`. Nuestro run.sh desactiva FG en Series S.

### #387 — "long frames in the streaming phase are copy waits, not worker CPU"
- **Estado:** abierto.
- **Midió (9070 XT, 1440p + RT, `1152b9c`):**
  - en frames largos, `copy_ms` promedia 154,5 con `copy_mb` 0,5: **espera, no bytes**; máximos de 1–4,5 s;
  - con `PAGES=0`, `copy` baja de 64 a 19 y los frames largos por minuto de 92 a 45, pero sube `gpu_wait` y parpadean las sombras (#239).
- **Toca:** [T] y [V]. Es el `PREPARING[0]` que espera a la GPU, la misma familia que `WHY_READ` (sección 7).
- **¿Vale probar?** Como control: correr nuestra escena con `VICTORY_PAGES=0` midiendo `value_ms`. El doc ya dice que con `PAGES=0` las caídas siguen.

### #331 — "Texture flickering"
- **Estado:** abierto.
- **Contenido:**
  - parpadeo y glitches con todos los ajustes (9070 XT);
  - goldfishdev probó card-pull, paging, LOD, wave32, `KEEP_SHOWN=2`, popwatch y un recheck más corto: nada cambió. Dice que es latencia de streaming (p99 ~8 s) y que solo ayudaría un cambio estructural (mip bajo primero o doble buffer);
  - otros usuarios mejoran con `PAGES=0`, `PLACED_COPIED=1` y `KEEP_GPU_WRITTEN=1`.
- **Toca:** [R].
- **¿Vale probar?** #503 (mergeado después) apunta justo a esto.

### #21 — "VRAM accounting: ~3.4 GB of free texture-pool blocks … 17,217 texture slots wait"
- **Estado:** abierto.
- **Midió:**
  - bloques de 64 MiB ocupados en promedio 27 MB, 3,4 GB libres sin devolver, staging con 1,1 GB libre, 16.740 slots esperando memoria;
  - `texture_late after_memory` con media de 7 s;
  - la rama de grykom (compactación y bloques de 16 MiB): pico −1,2 GB y fps igual; **con más frames > 80 ms en la cinemática cuando arranca la compactación** (21–31 contra 2–16). En mundo abierto, más stutter;
  - #31 (`VICTORY_POOL_MOVE`) está en main.
- **Toca:** [T] y [R] (texturas que esperan espacio se ven neutras o negras).
- **En rama:** `ce61ce3` (pool: tightest free range) sí.
- **¿Vale probar?** Antes, #459 (alineación ajustada), que ataca el redondeo con menos riesgo. No conviene compactación en cinemáticas.

### #32 — "Placed views keep the title's leftover padding bytes"
- **Estado:** abierto.
- **Contenido:** JohnVonWells verificó que el borrado del relleno ya está en main desde `9f573f8` (28 nov). 175.778 shapes en 28 min ≈ 50 MB, no 3,3 GB.
- **Toca:** nada de lo nuestro.
- **En rama:** sí, el fix ya está. Descartar.

### #14 — "GPU-bound at low occupancy — … title memory read from system RAM"
- **Estado:** abierto.
- **Midió:**
  - frame ≈ 25 ms fijos + 4,5 ms por Mpx; la memoria del título en RAM;
  - A/B de `PAGES`: la residencia **empeora los mínimos al empezar escenas y en movimiento**. En la cinemática (45–80 s), frames > 80 ms: `PAGES=1` 14/11 contra `PAGES=0` 5/7 (grykom). SemmerSky: el 10 % peor cae de 4 a 7 fps con paging;
  - el 55 % de las páginas subidas vuelve a bajar.
- **Toca:** [T]: el arranque de una cinemática coincide con la residencia moviendo páginas.
- **¿Vale probar?** Ya lo hicimos (`PAGES=0`: las caídas siguen). Sirve de referencia.

### #293 — "RX 9060 XT: where the card's 53 ms a frame go, per list"
- **Estado:** abierto.
- **Midió:**
  - G-buffer limitado por triángulos, ~15 ms;
  - LOD 0,5: trabajo de GPU 48–57 → 27–33 ms, pero en tramos pesados el límite pasa a la CPU;
  - FG por proxy: 12–14 ms de GPU por frame real;
  - early-Z global: −15 % con parpadeo.
- **Toca:** marginal. Nuestra GPU está ociosa en los segundos lentos.

### #379 — "RX 7900 XT: in-game A/B of opt-in perf switches"
- **Estado:** abierto.
- **Midió (cinemática del prólogo):**
  - grupo de traducción de shaders (`RECORD_PLACES`, `RECORD_RANGES`, `UNIFORM_GUEST_LOADS`, `CLUSTER_GUEST_LOADS`): +3,5 % fps y p95 −3 ms;
  - grupo runtime (incluye `LATE_FENCE` y `TEXTURE_STREAM_FRAME` de #313): p95 −6 pero **p99 +12 ms**, máximos de 445–556 ms, `gpu_wait` +3 ms y GTT +0,7–1,1 GB.
- **Toca:** [E]. `LATE_FENCE` está en el grupo que empeoró p99, sin separar.
- **En rama:** `RECORD_PLACES` y `RECORD_RANGES` ya vienen por defecto en nuestro run.sh (`c82bfb4`); `LATE_FENCE=1` también.
- **¿Vale probar?** Un A/B de `LATE_FENCE` sola en nuestra escena. Falta `CLUSTER_GUEST_LOADS=1` (ver #517).

### #517 — "Default-on for VICTORY_CLUSTER_GUEST_LOADS, VICTORY_RECORD_PLACES, VICTORY_RECORD_RANGES?"
- **Estado:** abierto (de hoy).
- **Midió:** Strix Halo, cinemática "Gone Fishing": 26,2 → 28,7 fps (+9,7 %); 1 % low 11,6 → 12,2; jugando, +4 %. Sin artefactos en ~50 corridas.
- **Toca:** el costo de GPU y CPU por draw. No toca las caídas en sí.
- **En rama:** las dos de record sí; `CLUSTER_GUEST_LOADS` no está en run.sh.
- **¿Vale probar?** Barato. Cambia la clave de traducción, así que hay que recompilar el caché.

---

## 4. PRs pedidos

| # | Título | Estado | Archivos | Qué cambia / midió | Toca | En rama | ¿Probar/traer? |
|---|---|---|---|---|---|---|---|
| 217 | Reuse the RADV cached mapping cursor | Abierto, sin merge | `patches/mesa.patch` +47/−13 | Menos búsquedas en el rb-tree de `um->shown` (modelo: 64 → 1 por llamada). Hardware: −0,22 ms (−0,6 %) junto con #222, ruido, 7900 XTX. Luxuride: los headers de hunks chocan con #222 y había un riesgo de "tail" en `shown = match` (el autor lo refutó con asserts). "maps not shown" queda en 1: la reutilización de alias ocultos no se dispara sin páginas ocultas | [M] (CPU del flush) | No | Bajo. Nuestro costo es ~40 µs por ioctl de 64 KiB, no el árbol. Solo con `LAZY_HIDDEN` habría más trabajo de árbol |
| 222 | Skip sorting ordered RADV dirty ranges | Abierto, sin merge | `patches/mesa.patch` +22/−11 | Evita un `qsort` por flush si los rangos ya vienen ordenados (5 → 1,9 µs con 2.048 rangos). Mismo −0,6 % combinado. Luxuride: el invariante es frágil y la ganancia no se ve en un perfil | [M] | No | No |
| 392 | Scope UMA migration locks by pool… | Abierto | `um.rs`, `um/lazy.rs`, `um/residency.rs` | Locks de migración por pool: un fallo en un pool no espera a otro (sintético: 2,01 → 0,0075 ms de mediana). En juego (9070 XT, intro): sin cambio medible. Revisión de Kal0s y Luxuride: sin deadlock | fallos de CPU (no el lane) | No | Bajo para el lane. Quizás para el "fault looked at" de #365 |
| 364 | reuse GPU-completed texture pieces by fence | Abierto, contenido en #393 (Luxuride: cerrar) | `pool.rs` | Piezas de textura libres al pasar la fence (BURY_LAG 128) en vez de 5 s. Pico VRAM −250/−350 MB, fps +1,7 % / 0 | [T] | No | Ver #393 |
| 393 | pool: reuse pieces the card is through with; rest staging 250 ms | Abierto | `pool.rs` +594/−100 | #364 + staging con 250 ms de reposo. 9060 XT: bloques de STAGING p50 896 → 384 MiB, GTT −600 MB, prep de copias p99 6,4 → 5,6 ms; fps p50 29,9 → 28,4 (sin ganancia). Intro 9070 XT: ruido | [T] | No | Medio: menos GTT y memoria, no fps. Útil si la escena presiona memoria |
| 313 | adapt the frame budget for background texture streaming | Abierto (opt-in `VICTORY_TEXTURE_STREAM_FRAME=1`) | `descriptor/host.rs`, `descriptor/stream_policy.rs` (+949), `draw.rs`, `host.rs` | Cursor indexado sobre `by_due` y presupuesto por frame para el streaming de fondo. Solo benchmarks sintéticos en macOS (−83 % de slots inspeccionados). En juego, solo dentro del grupo runtime de #379 (p99 peor) | [T] | No | Bajo. Nuestros `TEXTURE_PASS_MS`/`MB` (`d4588b7`) y `STREAMED_REFRESH` (`6fd8359`) cubren lo mismo |
| 439 | timeline: name the line's page-mapping jobs | **Mergeado** (`b2449c4`, head `68aed68`) | `queue/behind.rs` +1 | Nombre del span de `Job::Map`. Antes caía en "a wait that is met" y escondía 3–14 ms por frame | [M] diag | **No** | Sí, trivial |
| 47 | keep what a GPU copy wrote from uploads asked for before it | Cerrado, **mergeado como `dbd059f`** | `texture.rs`, `resource.rs`, `host.rs`, `list.rs` | Confetti en caras/cuellos: una subida desde memoria del título pisaba lo que había escrito una copia de GPU (bake de decoraciones BC3). Por nivel. `VICTORY_KEEP_GPU_WRITTEN=0` lo apaga. YaBulochka: **desgarros de mallas en RDNA3 8 GB** con el fix | [R] (confetti) | **Sí** | Ya lo tenemos. Si vemos confetti en caras, es otro camino (`PLACED_COPIED`, ver #69) |
| 501 | reclaim draining texture blocks under memory pressure | Abierto, borrador sobre #393 | `pool.rs`, `resource.rs` | Al 90 % del presupuesto fuerza la recuperación de bloques. Sin pruebas en juego. YaBulochka: quitar el binding de páginas `BOUND && !REAL` causó pérdida de dispositivo | [T] | No | No |
| 496 | time the look-again cap of away textures by the frame | Abierto ("Now" en #516) | `draw.rs` +37/−9 | El tope de re-mirada de texturas con páginas ausentes se calculaba por pasada, no por frame: quedaba en 256 (10–18 s). Una textura que llega por streaming se notaba 0,9 s tarde de media y hasta 16 s. Ahora ~4 s. Sin medición después del cambio | [R][T] | No | **Sí**: barato, y las texturas tardías en un corte a Vice City encajan |
| 368 | shadow: remember up to 16 whole-taken views… | Abierto | `shadow.rs` +1227/−203 | Menos re-copias de vistas de buffers. El +22 % inicial era un bug que perdía envíos; corregido: prisión +3,8 %, bote −0,2 %. Antes del fix, MB/f subidos en prisión 29,2 → 5,3 (contaminado por el bug) | [E] | No | Medio. Grande y en revisión |
| 397 | adaptive CPU read-ahead on UMA faults | Abierto (opt-in) | `um/lazy.rs`, `watch.rs`… | Ventana de read-ahead adaptativa. Sintético: −3,5 ms en lecturas dispersas, ×2 con 8 streams. Sin datos en juego | fallos | No | No |
| 106 | dstorage: adaptive read-ahead map | Abierto | `read_map.rs` (+580)… | Prefetch al page cache para HDD. Encendido por defecto, 40 GiB de I/O | disco | No | No (estamos en NVMe, el disco ya se descartó) |
| 334 | Fix/streaming pool and guards lock | **Mergeado** (`7035066`) | `dstorage.rs`, `watch.rs` | Workers de DirectStorage = núcleos (antes 8): p99 de espera 1.451 → 880 ms. `guard_shared` en trozos de 256: lock 3.027 → 907 ms por corrida | [T] | **Sí** | Ya lo tenemos |

---

## 5. Encontrado en la búsqueda (no pedido explícitamente)

| # | Título | Estado | Qué | Toca | En rama | ¿Probar? |
|---|---|---|---|---|---|---|
| **355** | spread the sweep's texture look; placed textures outside the table lock | Abierto ("Now" en #516) | Contiene #354 (cerrado): **el barrido ya no vacía la GPU cada 1,5 s** (`settle(WHY_SYNC)`); pasos separados 200 ms; `let_go_idle` en tandas de 4 ms (20 → 6,8 ms de mediana); el lock de `PLACED_TEXTURES` fuera de la creación. 7900 XTX con FG: frames ≥ 75 ms 81 → 47/min. **RX 7800 XT sin FG: ≥ 50 ms 103,8 → 49,8/min, ≥ 100 ms 7,2 → 4,2, sin errores en 98 min**. Riesgos: una falla SQC en 1 de 3 corridas con HW RT (#342) y un deadlock de locks ya corregido | [V][E] (drenaje de GPU por el lane) | No | **Sí, el más prometedor.** Mirar si nuestras caídas tienen pasos de 1,5 s |
| 212 | opt-in `VICTORY_LATE_FENCE=1` | **Mergeado** (`5db5b0f`) | `Ask::Wait` (fence de otra cola) se da por cumplida si hay un `Late::Signal` en la línea. **Solo fences, no `Ask::Value`** | [V] parcial | **Sí** (run.sh lo activa) | Ya activo. No cubre las esperas de valor |
| 385 | `VICTORY_LATE_MOST` | Abierto | Tope de listas en el aire de 256 → 512: la espera "lists in the air" pasa de 8–13 ms a 0, pero con peores mínimos y **parpadeo de sombras** en la 9070 XT. En #85 (7800 XT), 1024: espera 6 → 0 ms sin cambio de fps | [V]/[E] (`Ask::Lists`/`WHY_MOST`) | No | Solo si el contador `{LATE_MOST} lists in the air` aparece en los segundos lentos |
| 512 | offload `land()` from `send_late()` | Abierto | Saca el reciclado de listas del hilo de envío. Kal0s: ya lo hacía el helper en el 96 % de los casos; ahorro chico y se pierde el respaldo | [E] | No | No |
| 330 | `VICTORY_PARTS_ONE_CALL` | **Mergeado** (`a92601a`) | Partes de un vuelo en un solo `ExecuteCommandLists`: 64 → 19 llamadas por frame, +2,6 % (9070 XT). Opt-in | [E] | **Sí** (no activado en run.sh) | A/B barato. Menos fronteras de envío |
| 332 | `VICTORY_KEEP_HOST_BUFFERS` | **Mergeado** (`4e02e38`) | No rehace allocators cada 60 s. Maps de buffers del host 110 → 31/s; jobs gfx con flush de VM 123 → 72/s (`amdgpu_vm_clear_freed` espera todo el trabajo encolado en la VM). +1,2 % fps, 1 % low +6 %. #379: +0,7–1,1 GB de GTT | [M][E] (flush de VM en el kernel) | **Sí** (no activado) | **Sí**, A/B. Baja los unmaps que serializan la VM, el mismo cuello que los mapeos |
| 458, 459, 503, 475 | ver §2 | Mergeados después de `1152b9c` | — | — | No | Ver §2 |
| 311 | reuse identical hidden GPU-only alias records | **Mergeado** (`5b71dea`) | Mesa: no rehace un alias oculto idéntico. Según #217/#222 no se dispara sin páginas ocultas | [M] | **Sí** | Con `LAZY_HIDDEN=1` puede empezar a actuar: mirar "maps not shown" |
| 38 | non-hidden lazy mapping for hardware BVH64 | Abierto; según #516, mergeado como `8aec563` | Quitó `HIDDEN` en `bind()`/`make()`: todas las páginas visibles para la tarjeta | [M] | **Sí** (`8aec563`) | Es el cambio que nuestro `LAZY_HIDDEN` revierte |
| **451** | Series S on a 16 GB APU (BC-250) | Abierto | **Origen de `VICTORY_LAZY_HIDDEN`**: desde `8aec563` el driver crea todas las páginas ligadas (88k, 5,5 GB; solo ~7,9k se leen). Ocultarlas: 6,8 → 4,3 GB. **Fix 2: con alias ocultos, `dstorage::into_bound` falla con `ERROR_NOACCESS`; el título aborta (`0x80000003`); `lazy::window_made` crea las páginas antes de leer** | [M] + riesgo | Parcial (`a057182` trae el Fix 1; **no** trae `window_made`) | **Revisar** antes de activar `LAZY_HIDDEN` por defecto |
| 233 / 248 | skip UM BO scan per submit / skip staging for fully GPU-written uploads | Cerrados, absorbidos por #267 (abierto) | Mesa: una pasada menos por BO en cada submit. Texturas: no leer ni detilear si copias de GPU ya cubren todo. Combinado en una 6750 XT: 1 % low 6,0 → 9,1 (no atribuible) | [E][T] | No | Medio (#248 ahorra lecturas de textura, pero también es `WHY_READ`, ver §7) |
| 69 | materials turn black for a moment… | Abierto, hilo largo | Ver §6 | [R] | — | — |
| 76 | 8 GB RDNA3: tiles of another texture… | Abierto | Mosaicos de otra textura y personajes blancos/negros. Nada de lo probado lo movió (`PAGES=0`, recheck, keep-away) | [R] | — | — |
| 396 / 463 | objects blink in and out | Abiertos | Sin espacio para texturas: 20–30k en cola y ~20k/min mostradas neutras. Peor con `BVH_BUILDER=0` | [R] | — | #503 apunta a esto |
| 64 | Profile under root (RDNA3 8 GB) | Abierto | `DRM_AMDGPU_GEM_VA` 3.200/s; `vm_bo_map`/`unmap` 1.789/s de 76 KiB de mediana desde **`victory-submit`** y `victory-late-wa…` | [M] | — | Confirma que los mapeos salen de nuestro hilo de envío |
| 516 | Queue: the open PRs sorted… | Abierto (triage de Luxuride) | Pone en "Now" #355, #496, #512 y #382; en "Next" #217, #222, #385, #392, #393, #313, #368; manda cerrar #364 y #38 | — | — | Útil para priorizar |

Búsquedas sin resultado útil: `DELAY_UPDATE`, `va_op`, `WaitOnValue`,
`queue_drained` (solo #365), `um_flush` (solo un comentario de #32),
`taking turns`, `LAZY_HIDDEN` (solo el texto de #451), `confetti` (#45, #47, #67),
`arrest` y `cutscene fps` (nada específico).

---

## 6. Texturas rotas [R], lo que upstream sabe

- **Confetti en caras y ropa** (bakes BC3): #47 (`dbd059f`, en rama) y #67
  (`914276d`, en rama). Con `VICTORY_PLACED_COPIED=1`, DrArroway pasó 31 min
  sin pieles psicodélicas (antes 2–3) y 0 avisos `HERO LEAD`. Nuestro run.sh
  no lo activa; solo lo borra en modo `VICTORY_BENCH`. Si el confetti es en
  personajes, es el primer A/B.
- **Gris o negro uno o dos frames al aparecer**: #503 (`a863a79`, no en rama).
  Con poco espacio la ranura mostraba la textura neutra en el 79–86 % de los
  casos. Encaja con nuestras escenas, que van llenas.
- **Texturas tardías tras streaming**: #496 (tope de re-mirada de 10–18 s a ~4 s).
- **Negro de un frame que viene del propio trabajo de GPU del título**
  (LloydNicholson y Widget9337 en #69): no se explica por barreras
  (todas `SYNC_ALL`), envíos serializados, re-copia de buffers ni texturas
  congeladas. Alterna frame a frame, como un doble buffer con un lado malo.
  Sin causa todavía. `VICTORY_TEXTURE_BACK_ALIASED` quedó retirado: empeora
  (bloques BC1 leídos de un render target RGBA8, memoria reusada).
- **Negro durante toda la sesión, decidido al cargar** (etiqueta de botella:
  negra en 23 de 44 lanzamientos): parece una carrera al cargar; sin causa.
- **Copias soltadas por presión de VRAM** (abomalocaris en #69): sobre el
  80 % del presupuesto se sueltan copias ociosas 4 s y 25k se rehacen; con
  más presupuesto, "made again" −81 %. Es lo que #459 alivia sin tocar
  presupuestos.

---

## 7. La pregunta abierta: por qué el lane espera valores escritos por la GPU y no solapa

**Upstream no lo midió.** Lo que sí hay:

1. **El mecanismo, en nuestro propio código** (heredado de upstream, sin
   cambios después de `1152b9c`).
   - `queue/behind.rs` `Job::met(Ask::Value)` → `queue::value_met` →
     `wait.met() || host::late_met(wait)`.
   - `host::late_met_known` recorre los `Late::Write` de los vuelos:
     - si un vuelo hace una escritura bottom-of-pipe del mismo valor, en la
       misma dirección y con ancho suficiente, la espera se da por cumplida
       sin parar (`LATE_SENT[1]`) y el trabajo sigue detrás del vuelo,
       solapado;
     - si el rango esperado **toca `line.written`** (memoria que los shaders
       de un vuelo *pueden* escribir) o hay una escritura de otro ancho o
       valor, devuelve `None`. Entonces `late_met` llama a
       **`settle_now(WHY_VALUE)`**: espera a que la GPU termine todos los
       vuelos y recién ahí relee la memoria. Mientras tanto la GPU vacía la
       cola y no recibe nada nuevo. Es exactamente el turno lane/GPU;
     - si no hay vuelos que puedan escribir ahí (`Some(false)`), el lane
       queda parado (`lane_stood value_ms`) hasta que el valor lo escriba
       otro: la CPU del título u otra cola del título que todavía no se
       envió.
   - Lo mismo vale para lo que **lee** memoria del título antes de enviar
     (`late_blocked` → `WHY_READ`): copias de buffers, rellenos de upload y
     **refrescos de texturas**. Si tocan `written`, se vacía la GPU. En
     ráfagas de streaming (15–40 MB de texturas por frame) esto debería
     subir. Es lo que vio Benflex1 en #365: "waits for flights it reads
     from 4 → 9 ms".
   - `line.written` sale de las escrituras que declaran los draws y
     dispatches. En diagnostics, `host::wide_write` registra las de ≥ 1 MB
     por pipeline y `BLAME` dice qué espera tropezó con qué escritura
     declarada. Una escritura declarada demasiado ancha (una vista UAV de
     un buffer enorme, una dirección cruda) convierte toda espera o lectura
     cercana en un vaciado de GPU.
2. **Cómo verlo sin escribir código.** Cada segundo se imprime esta línea:
   `submissions sent ahead per frame: …; waits for their landing N (X ms):
   for a synchronous submission or present …, a wait for a memory value …
   (… ms), title memory read … (… ms; by a buffer copy …, a fill of upload
   memory …, a texture …), a step of ours …, 256 lists in the air …, a
   blocking fence wait …; M waits for memory values met by a flight's
   bottom-of-pipe write, K fence signals set behind flights`.
   - **No figura en `docs/drops-2026-12-04.md`.** Cruzada por segundo con
     `lane_stood`, separa los dos casos:
     - (a) `a wait for a memory value … ms` y `title memory read … ms`
       altos: el lane **vacía la GPU** porque no puede probar el orden, sea
       por un rango `written` conservador o por una escritura que no es
       bottom-of-pipe;
     - (b) esos bajos y `value_ms` alto: el lane espera un valor que
       **todavía no está en ningún vuelo**, una dependencia real del título,
       con la GPU ociosa porque no hay nada más que enviar.
   - Con el build diagnostics, `BLAME` y `WIDE_WRITES` dicen qué shader o
     vista declara el rango que provoca los vaciados.
3. **Qué de upstream responde algo:**
   - **#212 / `LATE_FENCE`** (en rama y activo) resuelve el equivalente para
     **fences** entre colas, no para valores. Hay un patrón para extenderlo:
     tratar una escritura conocida de un vuelo como cumplida.
   - **#355** quita *un* vaciado periódico (el del barrido cada 1,5 s,
     `WHY_SYNC`). No toca `WHY_VALUE` ni `WHY_READ`, pero en una RX 7800 XT
     sin FG redujo los frames largos a la mitad. Hay que ver cuánto de
     nuestro "turno" es eso.
   - **#365 (Benflex1)**: quitar un vaciado lo mueve al siguiente, porque el
     lane es serial. Arreglar `Job::Map` (`MAP_DRAIN_CARD`, `DELAY_VA`) sin
     arreglar `WHY_VALUE`/`WHY_READ` probablemente solo mueve la espera.
   - **#387**: `copy_ms` de 154 ms con 0,5 MB en streaming. Es la cara
     "preparación" del mismo vaciado.
   - **#385 / #85**: el tope de 256 listas en el aire (`WHY_MOST`) es otra
     razón de parada del lane, pero en sus pruebas quitarlo no subió los fps.
   - **#248 (en #267)** y **#47**: menos lecturas de texturas antes de
     enviar = menos `WHY_READ` posibles.

---

## 8. Tabla priorizada

| Prioridad | Qué | Tipo | Toca | En rama | Costo | Por qué |
|---|---|---|---|---|---|---|
| 1 | Leer la línea `submissions sent ahead … waits for their landing` (por motivo) y cruzarla con `lane_stood` en los segundos lentos; en diagnostics, `BLAME` y `WIDE_WRITES` | medición, sin código | [V][M] | ya existe | nulo | **Responde directamente la pregunta abierta**: separa vaciados por `WHY_VALUE`/`WHY_READ` (orden no probado) de esperas reales del título |
| 2 | **#355** (barrido detrás de los vuelos, `let_go_idle` en tandas) | PR abierto | [V][E] | No | medio (host.rs y resource.rs; revisado, sin deadlock) | Quita un vaciado de GPU periódico. Sin FG en RDNA3: ≥ 50 ms/min 103,8 → 49,8 |
| 3 | **#503** (`a863a79`) | commit upstream | [R] | No | 4 líneas | Menos gris/negro en ranuras que esperan; encaja con las escenas llenas |
| 4 | **#459** (`51704b2`, `12b71f7`) | commit upstream | [T][R] | No | medio (pool.rs; trae test) | Menos expulsión y re-subida de texturas; slots sin espacio 152 → 0 |
| 5 | A/B `VICTORY_KEEP_HOST_BUFFERS=1` (#332) | switch en rama | [M][E] | Sí, opt-in | nulo | Menos unmaps → menos jobs de flush de VM, que serializan las sumisiones; costo en GTT |
| 6 | A/B `VICTORY_PLACED_COPIED=1` (#67) | switch en rama | [R] | Sí, opt-in (run.sh no lo activa) | nulo | El único arreglo medido del confetti en pieles |
| 7 | **#496** | PR abierto | [R][T] | No | chico (`draw.rs`) | Texturas de streaming vistas en ~4 s y no 10–18 s |
| 8 | **#458** (`d7ee411`) | commit upstream | [E] | No | medio (`host/send.rs`) | Menos creación de buffers por envío en el lane |
| 9 | **#451 Fix 2** (`lazy::window_made` antes de `into_bound`) | parche adjunto a un issue | riesgo de `LAZY_HIDDEN` | No | chico | Evita `ERROR_NOACCESS` / aborto del título con `LAZY_HIDDEN=1` |
| 10 | A/B `VICTORY_PARTS_ONE_CALL=1` (#330) y `VICTORY_CLUSTER_GUEST_LOADS=1` (#517) | switches en rama | [E] / GPU | Sí, opt-in | nulo (el segundo recompila el caché) | +2,6 % y +4–10 % en otras máquinas |
| 11 | **#439** (`68aed68`) | commit upstream | [M] diag | No | 1 línea | El timeline nombra `Job::Map` |
| 12 | #393 (fence + staging 250 ms) | PR abierto | [T] memoria | No | medio | GTT −600 MB, sin fps. Solo si la escena presiona RAM/GTT |
| 13 | #368 (shadow.rs) | PR abierto | [E] | No | grande | +3,8 % en prisión tras corregir el bug; en revisión |
| 14 | #385 `LATE_MOST` | PR abierto | [V] | No | chico | Solo si `lists in the air` aparece en los segundos lentos; riesgo de parpadeo de sombras |
| — | #217, #222 (Mesa), #392, #397, #313, #501, #512, #106 | PRs abiertos | — | No | — | Sin ganancia medida, sintéticos o fuera de nuestro cuello |
| — | #32, #47 (ya en rama), #334 (en rama), #212 (en rama y activo), #311 (en rama), `8aec563` (en rama) | — | — | Sí | — | Nada que traer |

**Respuesta directa a "por qué el lane espera valores escritos por la GPU y
no solapa":** upstream no tiene una respuesta medida, pero el código heredado
la da. Cuando el lane no puede probar que lo que espera, o lo que va a leer,
no lo escribe un vuelo en curso, llama a `settle`, que espera a que la GPU
termine todo (`late_met` → `settle_now(WHY_VALUE)`; `late_blocked` →
`WHY_READ`). Mientras tanto la GPU queda sin trabajo nuevo.

Lo que hay que mirar, en este orden:
1. La línea por motivo (prioridad 1), para saber cuánto de los 12–19 ms es
   vaciado y cuánto es espera real del título.
2. En diagnostics, `BLAME` y `WIDE_WRITES`, para ver qué escrituras
   declaradas lo provocan.
3. #355, que quita el único vaciado periódico que upstream ya arregló.

Arreglar `Job::Map` solo, sin esto, según Benflex1 (#365), mueve la espera a
la sumisión siguiente.
