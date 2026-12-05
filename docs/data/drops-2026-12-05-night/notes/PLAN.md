# ¿En los bajones procesamos texturas de la escena siguiente?

Repo `.scratch/victory-xmem`, rama `sync-upstream`, commit de la instrumentación `b4c8de4`.
Etiquetas: **[leído]**, **[medido]**, **[inferido]**.

**Hipótesis del usuario:** los bajones caen siempre en los mismos instantes del guion (el principio del arresto; la cafetería cuando la policía cierra la puerta) porque el juego carga ahí la escena **siguiente**, no porque la actual pida más.

## 1. Lo que dice el código [leído]

### La pasada por índice (`draw.rs::heap_textures`) **no mira si algo muestrea el slot**
- Toma los slots **vencidos** de la cola (`TextureQueue`) y los sube.
- Un slot vence porque:
  - el título escribió su descriptor (`View`);
  - cambió su contenido (`Content`, ventana de escrituras / DirectStorage);
  - su memoria fue re-mapeada (`Remapped`: `texture_slots_remapped`, a partir de `remapped_by`, que incluye `CopyPageMappings`);
  - vuelve a mirarse (`relook`).
- Ninguno de esos caminos pregunta si un draw o dispatch de este frame lee el slot.
- El título escribe descriptores y re-mapea páginas **cuando quiere** (también para lo que va a mostrar más adelante): todo eso se sube en el frame en que vence.
- El único filtro de presupuesto es por bytes y tiempo (`per_frame`, 250 ms; `VICTORY_TEXTURE_PASS_MS`). Lo que no entra queda para el frame siguiente, en el mismo hilo.

### ¿Existe la noción "este slot se usó en este frame"?
- **Para slots leídos por tabla, sí:**
  - `HostHeap::texture_slot_tabled(slot, true)` → `tabled_in` marca `TABLED_READ` con el frame, una vez por slot y frame (`descriptor/host.rs`);
  - esos slots salen de la cola y los **refresca el draw que los lee** (`table_readable`). Ese refresco es, por construcción, de algo usado en el frame.
  - Los slots leídos por tabla en los últimos 240 frames (`tabled_lately`) quedan fuera de la pasada.
- **Para slots que el shader elige por índice calculado (bindless), no.** El CPU no ve qué índice lee el shader. Lo único que existe:
  - `crate::material_demand`: lee de la GPU las tablas de materiales de unos pocos shaders conocidos, hasta 8 registros por frame. Solo **adelanta** slots en el orden de la cola (`texture_slots_wanted`); no filtra.
  - `um::lazy::want`/`WANT` es por página y **pegajoso**: "alguna vez pedida por la tarjeta", no "leída en este frame".
- **Consecuencia:**
  - "usado este frame" se puede medir exacto para lo leído por tabla, y por muestreo para materiales;
  - el uso por índice **no se ve**: la nueva métrica cuenta como "nunca" un uso que en realidad pudo existir;
  - de ahí el control de §3 (los segundos tranquilos dan la línea base de ese "nunca" invisible).

### Re-mapeos (`Job::Map`) y mapeos `lazy`
- `copy_page_mappings` (`queue.rs`) planifica en el hilo del título y el lane **siempre** aplica, en orden:
  - drena la cola de vkd3d, salvo `VICTORY_ASYNC_MAP`, o salvo `VICTORY_MAP_DRAIN_CARD` cuando nada queda visible para la tarjeta;
  - después `bind::apply` → `lazy::bind`.
- Con `VICTORY_LAZY_HIDDEN=1` las páginas no pedidas se atan **ocultas** a la tarjeta (sin operación VA visible), pero el mapeo de CPU, el árbol de alias de RADV y el aviso a la pasada (`remapped_by` → slots vencidos) **se hacen igual**, aunque nada lea esa memoria en este frame.
- No hay noción por frame de "memoria leída": `WANT` es pegajoso.
- Para los re-mapeos, la nueva métrica usa la de slots como aproximación: de los slots que un re-mapeo vuelve a vencer, cuántos se leyeron por tabla últimamente, cuántos tuvieron uso visto en 10 o en 100 frames, y cuántos no.

## 2. Instrumentación nueva (`stats: ahead_work`, solo con `VICTORY_QUEUE_STATS=1`)
Archivo `crates/victory-gpu/src/ahead_work.rs`. No cambia comportamiento: solo cuenta.

**Ganchos:**
- **Subidas:** la subida de cada slot en `heap_textures` (los mismos bytes que `texture_work::uploaded`). Se marca `remap` si el slot venció por re-mapeo.
- **Usos:** la lectura por tabla (`tabled_in` con `read`) y los slots que pide `material_demand`.
- **Re-mapeos:** los slots que `texture_slots_remapped` vuelve a vencer, antes del filtro de tablas.
- **Páginas de `CopyPageMappings`:** las que mapean, sin contar desmapeos.
- **DirectStorage:** cada pedido terminado bien (`victory-hle` `dstorage.rs::work`). Los bytes de destino y el nombre de archivo con su offset; se guardan los 3 más grandes de cada segundo.

**Por segundo, `stats: ahead_work`** (totales del segundo, no por frame):
- `up_slots`, `up_mb`: lo que subió la pasada;
- `up_now_*`: con uso visto en el mismo frame;
- `up_before_*`: con uso visto en los 100 frames previos;
- `up_unseen_*`: sin uso visto nunca (en lo guardado);
- `up_remap_*`: de lo subido, lo que venció por re-mapeo;
- `remap_tabled`, `remap_used10`, `remap_used100`, `remap_unseen`: slots vencidos por re-mapeo, según su último uso visto;
- `copy_pages`, `uses`, `pending`, `evicted`;
- `ds_reqs`, `ds_mb`, `ds_top="archivo@offset:MB|…"`.

**Por segundo de origen, `stats: ahead_work_of origin=<unix>`** (sale cuando pasaron 1000 frames desde la última subida de ese segundo):
- de lo subido en ese segundo, slots y MB por distancia hasta el **próximo uso visto**: `d0` (mismo frame), `d1_10`, `d11_100`, `d100p`, `again` (re-subido antes de usarse) y `never` (sin uso en 1000 frames);
- lo mismo solo para lo vencido por re-mapeo (`remap_*_mb`).

**Estructuras acotadas:** 65.536 subidas en espera, 131.072 últimos usos, 120 segundos en espera.

**Tests:** `ahead_work::tests` (buckets de distancia, uso siguiente, re-subida, "nunca" al vencer la ventana, uso en el mismo frame).

**Costo [inferido]:** un mutex por uso visto (una vez por slot, lista y frame) y por subida. Solo con `VICTORY_QUEUE_STATS`, que ya estaba en las corridas de comparación.

## 3. Criterio fijado antes de correr
Se compara **el mismo instante** entre corridas con `runs/moments/moments.py`.
- **Bajones:** los grupos que aparecen en ≥ 3 de las 4 corridas viejas: segmento 0 en +0, +7/8, +12/13, +18 y +22/23 s; segmento 1 en +0, +9/11, y el tramo largo +14..+27.
- **Control:** los segundos tranquilos (fps ≥ 35, peor frame < 60 ms) de la misma corrida.

Sea **L** = fracción de los MB subidos en un segundo que **no** se usaron en los 100 frames siguientes (`d100p + again + never`).

- **La hipótesis queda CONFIRMADA** si se cumplen las tres:
  1. En los bajones del arresto (segmento 0, +0) y de la cafetería (segmento 1, tramo largo), **L ≥ 50 %** de los MB subidos.
  2. Y **L en los bajones ≥ 2 ×** L en los segundos tranquilos de la misma corrida. Esto descuenta el "nunca" invisible de los usos por índice.
  3. Y en esos segundos, `remap_unseen` es la mayoría de los slots re-vencidos (> `remap_tabled + remap_used10`), o los `ds_top` nombran archivos distintos de los del tramo anterior.
- **Queda DESCARTADA** si en esos bajones **≥ 70 %** de los MB se usan en ≤ 10 frames (`d0 + d1_10`): lo que se sube, se muestra enseguida, y es la escena actual pidiendo más.
- **Inconclusa** en otro caso, o si L en los tranquilos ya es ≥ 60 %: el uso por índice invisible domina y la métrica no distingue.
  - **Siguiente paso en ese caso:** retroalimentación desde la GPU (marcar en un buffer los slots que muestrean los shaders traducidos). Es un cambio de `victory-shader`, más caro.

**Si se confirma, qué significa [inferido]:** esas subidas se podrían diferir hasta el primer uso visto, o hacerse fuera del hilo crítico, sin perder calidad en lo que se ve. El techo es esa fracción de `pass_ms` y `inline_ms` de los bajones (hoy ~13–40 ms/frame).
- **Ojo:** el uso por índice invisible obliga a no diferir a ciegas. Hace falta una red: subir en cuanto aparezca un uso, o un tope de frames.

## 4. Corrida (fish)
```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
cat /sys/module/amdgpu/parameters/vm_update_mode   # anotar: las fewops corrieron con -1 (reinicio de las 01:47)
set S (date '+%F %T'); ./run.sh play VICTORY_ICD=/home/emilianolx/victorylinux/.scratch/mesa-stats-inst/share/vulkan/icd.d/radeon_icd.x86_64.json VICTORY_FRAME_INTERVAL_MS=0 RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1 VICTORY_PAGES=0 VICTORY_LAZY_HIDDEN=1 RADV_UM_DELAY_VA=1 2>&1 | tee /tmp/game-run-moments.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"
python3 /home/emilianolx/victorylinux/runs/moments/moments.py /tmp/game-run-moments.log /tmp/game-run-fewops.log /tmp/game-run-fewops2.log
```
- **Ruta:** la misma de las `fewops` (save, el arresto, la cafetería, el corte a Vice City), y **seguir ~30 s más** después del último bajón. Las líneas `ahead_work_of` de un segundo salen 1000 frames (~30 s) después; si el juego se cierra antes, esos segundos quedan sin informar.
- **Qué mirar en la salida:**
  - las filas de los instantes (columnas `up`, `unseen`, `remap_unseen`, `ds` y `top`, y el reparto `<=10f`, `>100f`, `again`, `never`);
  - el bloque "Control" al final (bajones contra tranquilos), para aplicar el criterio de §3.
  - Sanidad: `grep -c 'stats: ahead_work ' /tmp/game-run-moments.log` debería dar ~1 por segundo, y `evicted` debería quedar en 0.

## 5. `moments.py` sobre las corridas viejas [medido]
Sobre `fewops`, `fewops2`, `base` y `pass0` (sin las columnas nuevas), los instantes **se alinean en el mismo orden**. Los segmentos se cortan en las pantallas de carga y el desfase se mide desde el inicio de cada uno.

| Instante | fewops | fewops2 | base | pass0 |
|---|---|---|---|---|
| Arresto +0 s | 20 fps, 21 MB tex | 23, 19 | 17, 17 | 16, 22 |
| Arresto +7/8 s | 23, 14 | 23, 16 | 30, 2 | 29, 2 |
| Arresto +12/13 s | — | 25, 14 | 21, 17 | 20, 17 |
| Arresto +18 s | 29, 12 | 30, 13 | 23, 13 | 29, 11 |
| Arresto +22/23 s | 25, 17 | 26, 17 | 25, 17 | 24, 17 |
| Segmento 1 +0 s | 31, 16 | 21, 21 | 22, 11 | 24, 12 |
| Segmento 1 +9..11 s | 26, 15 | 31, 12 | 25, 12 (x7 s) | 31, 12 |
| Segmento 1 tramo +14..+27 s | x1 + x6 s, mínimo 16 | x8 s, mínimo 11 | x9 s, mínimo 9 | (cortado en varios) |

- Los episodios largos del segmento 1 se parten distinto en cada corrida (el detector separa por segundos sin bajón entre medio). Por eso el script imprime la duración (`xNs`) y el fps mínimo.
- El texture_mb de cada instante es casi idéntico entre corridas (17 MB en +22/23 en las cuatro): **el trabajo está atado al guion, no al azar** [medido]. Coincide con lo que observó el usuario.
