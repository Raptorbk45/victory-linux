# La GPU informa qué slots muestrea (`VICTORY_SLOT_USE=1`)

Repo `.scratch/victory-xmem`, rama `sync-upstream`, commit **`a556804`** (sobre `b4c8de4`, que trajo `stats: ahead_work`).
Etiquetas: **[medido]**, **[leído]**, **[inferido]**.

## Por qué hace falta
- La corrida `moments` dio **inconclusa** con el criterio de `PLAN.md` [medido]. Con `ahead_work_of`, bajones y tranquilos se ven casi iguales:

  | | d0 | d1_10 | d11_100 | d100p | again | never |
  |---|---:|---:|---:|---:|---:|---:|
  | Bajones | 0 % | 1 % | 3 % | 4 % | 40 % | 52 % |
  | Tranquilos | 0 % | 2 % | 1 % | 4 % | 45 % | 48 % |

  Además `up_now_mb = 0` en **todos** los segundos: la CPU no ve el uso de los slots elegidos por índice calculado.
- Lo que sí discrimina por segundo es el volumen: subido 219 contra 35 MB, re-mapeado 117 contra 16, DirectStorage 424 contra 66 MB/s; los archivos top son `levels.rpf` y `textures.rpf`. Eso dice **cuánto** se mueve, no **si se usa**.

## ¿Había algo más barato? [leído]
- **`material_demand`:**
  - lee de la GPU las tablas de materiales de unos ~40 shaders conocidos por hash (`material_demand::fields`), hasta 8 registros por frame, y solo para **adelantar** slots en la cola;
  - no es general ni completo, y en la corrida no vio ningún uso de lo subido.
- **Lecturas por tabla (`TABLED_READ`):**
  - exactas, pero esas texturas ya las refresca su draw;
  - la pasada por índice trabaja justo con las que **no** se leen por tabla.
- **Registros de descriptor / constantes que la CPU ve al traducir la lista:**
  - el shader calcula el índice cargándolo de memoria del título: constantes de material, registros `vVIE`, tablas que el título mantiene;
  - para saberlo en la CPU habría que reproducir esa cadena de cargas por draw y por shader. Es lo que hace `material_demand` a mano para 40 hashes; generalizarlo es un intérprete de la traducción, caro y frágil.
- **Conclusión:** no hay una fuente barata y completa. Marcar desde la GPU en el punto exacto donde el shader traducido arma el handle es exacto y barato, y no depende del título.

## Diseño
### Traductor (`crates/victory-shader`)
- **Dónde:** `Lower::record_handle`, la rama de texturas (tipos DXIL 1–9), justo después de `record_slot` (en el juego los records están activos: `set_records` en `descriptor/host.rs`). También `view_handle` cuando los records están apagados (tests y herramientas).
- **Qué emite** (`note_slot_use`), solo si `slot_use()`:
  - la UAV raíz `u251` (`SLOT_USE`), espacio 1, la misma vía que `SLOT_FAULTS`;
  - `frame = rawBufferLoad(u251, 0)`;
  - `rawBufferStore(u251, (umin(slot, 2^20 - 1) + 1) * 4, frame)`.
- **Por qué sin atómicos ni ramas:**
  - el bitmap con `InterlockedOr` y un `if` por wave exigía abrir un bloque condicional dentro de `view_handle`, y hay llamadores que mueven temporalmente el bloque actual a la entrada y lo restauran: un `if` ahí deja código en un bloque terminado;
  - en cambio, guardar **el frame** es una escritura idempotente (todas las lanes escriben el mismo valor) y no hace falta borrar nada por frame;
  - con índice uniforme (lo normal) es una escritura por wave y por punto de uso; con índice divergente, una por lane.
- **Constantes** (`emit/shader.rs`): `SLOT_USE = 251`, `SLOT_USE_COUNT = 2^20` (los slots de records son `RECORD_SLOTS` = 2^20 − 1), `SLOT_USE_BYTES = (2^20 + 1) × 4` ≈ 4 MiB; `slot_use()` lee `VICTORY_SLOT_USE=1`.
- **Sin el switch no cambia nada:** `note_slot_use` vuelve antes de emitir. Test `emit::lower::tests::slot_use_notes_only_when_on`:
  - apagado y sin definir dan la **misma DXIL byte a byte**, sin `u251`;
  - encendido aparece `u251` y la DXIL cambia; un programa que solo lee buffers no la tiene;
  - las dos variantes **pasan el validador DXIL real**. Hay que correr el test con `VICTORY_DXIL='Z:\mnt\fast\victorylinux\.scratch\victory-xmem\deps\dxc\dxil.dll'`; sin esa variable el test lo avisa y no valida. Verificado: con una ruta falsa aparece el aviso, con la real no.
  - La suite completa de `victory-shader` da 420 OK; la única falla (`legacy_multiply_adds_fuse…`) ya fallaba antes de este cambio [medido, mismo test en el árbol sin el cambio].

### Host (`crates/victory-gpu`)
- **`slot_use.rs`:**
  - buffer DEFAULT con UAV de ~4 MiB, un upload de 64 dwords y 3 readbacks de ~4 MiB;
  - en el **preludio** de la primera lista de cada frame (`host.rs` `prelude`, la misma vía que `tex_permute`): barrera UAV→COPY_DEST, copia `frame + 1` al dword 0 y, cada 2 frames, copia todo el buffer a un readback libre (COPY_DEST→COPY_SOURCE→UAV);
  - anota la submission en curso (`submissions().0`).
- **Hilo `victory-slot-use`:** cada 3 ms toma los readbacks cuya submission ya terminó (`submissions().1`), compara con la copia anterior y pasa los slots cuyo dword cambió, con el frame que guardan, a `ahead_work::used_many`. Fuera del hilo crítico.
- **Ligado:** `draw.rs` liga `u251` como UAV raíz (gráficos y cómputo), igual que `SLOT_FAULTS`. Si no hay buffer, **no dibuja** antes que ligar una dirección inválida. `pipeline/host.rs` la deja como descriptor raíz propio; `draw/tiled.rs` la ignora.
- **`ahead_work`:**
  - acepta usos con su frame (`used_many`) y no retrocede `last_use`;
  - la línea por segundo agrega `slot_use=1`, `card_reads` (readbacks leídos) y `card_uses` (slots con uso nuevo);
  - las distancias de `ahead_work_of` pasan a medir el **muestreo real**.
- **Detalle de frames:** el frame que ve la GPU es el de la submission (el preludio), no el de la traducción de la lista. Puede llevar 0–2 frames de atraso, así que `d0` y `d1_10` se leen juntos (≤ 10 frames). `up_now` sigue en ~0 porque el dato de la GPU llega después de la subida; lo que cuenta es `ahead_work_of`.

### Clave de caché
- **Traducciones:** `shader_cache::build` agrega `"slot use notes 1"` **solo con el switch encendido**, igual que `VICTORY_RECORD_PLACES`/`RANGES`. Apagado, la clave es la de siempre.
- **Pipelines preparados:** van en `local/cache/pipelines/native-…-<huella>`, una carpeta por huella (`pipeline/prepared.rs`). Encendido es otra huella y otra carpeta: **no pisa la normal**.
- **Ojo, costo inevitable [leído]:** la huella incluye `SOURCE`, el hash de las fuentes de `victory-shader` (`pipeline/known.rs:596`). Este commit cambia esas fuentes, así que el **próximo `play` normal (sin el switch) también rehace el warm** en una carpeta nueva. Pasa con cualquier commit que toque el traductor. Las traducciones viejas se siguen sirviendo ("de una build anterior", contadas): no se retraduce.

## Costo esperado
- **GPU [inferido]:**
  - por punto de uso de textura, una carga uniforme del dword 0 (cacheada) y una escritura coalescida por wave;
  - el costo que más pesa: un pixel shader **con escrituras a UAV pierde el test de profundidad temprano** (salvo los que ya lo pedían), así que los fragmentos ocultos se ejecutan;
  - estimo **+5 a +25 % de tiempo de GPU** en escenas con mucho overdraw. Medirlo con `stats: clock` y `fdinfo` contra `moments`;
  - en los bajones la GPU está ociosa ~25 ms/frame [medido antes], así que ahí debería pesar poco; en los tranquilos puede bajar los fps.
- **Firma raíz:** cada etapa con textura suma una UAV raíz (2 DWORD de 64). Una firma que ya estuviera al límite fallaría al crearse: vigilar pipelines faltantes o rechazados en el log.
- **CPU:** copia de 4 MiB cada 2 frames (~70 MB/s por PCIe a 35 fps) y comparación de 2^20 dwords en el hilo propio (~0,5–1 ms por copia, fuera del frame) [inferido].
- **Memoria y disco:**
  - ~16 MiB de buffers;
  - traducciones nuevas: del orden de la caché actual, 8,5 GB en `cache/shaders`;
  - pipelines nuevos: una carpeta `native-…` de otra huella, varios GB;
  - hay 514 GB libres.
- **Tiempo de preparación [inferido de datos registrados]:**
  - retraducir los ~25.800 shaders con la clave nueva: duración no registrada aquí; decenas de minutos es una estimación;
  - preparar ~94.000 pipelines: a ~114 pipelines/s (medido en `8bd1f02`), **~14 min**; otro warm completo de 99.326 tardó 468 s.
  - Encendido, el driver compila de verdad (SPIR-V nueva).
  - El primer `play` normal después de este commit también rehace el warm (~14 min, con la misma DXIL que antes).

## Cómo correrlo (fish)
Antes de cada paso: `ps -eo args | grep -i "victory\.exe" | grep -v grep` vacío.

```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
set ICD /home/emilianolx/victorylinux/.scratch/mesa-stats-inst/share/vulkan/icd.d/radeon_icd.x86_64.json
# 1) Traducir todo con el switch (otra clave; la caché normal no se toca)
./run.sh shaders VICTORY_ICD=$ICD VICTORY_SLOT_USE=1
# 2) Preparar los pipelines con el mismo driver y el switch (otra carpeta native-…)
./run.sh warm VICTORY_ICD=$ICD VICTORY_SLOT_USE=1
# 3) La corrida: config "menos operaciones" + el switch
set S (date '+%F %T'); ./run.sh play VICTORY_ICD=$ICD VICTORY_FRAME_INTERVAL_MS=0 RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1 VICTORY_PAGES=0 VICTORY_LAZY_HIDDEN=1 RADV_UM_DELAY_VA=1 VICTORY_SLOT_USE=1 2>&1 | tee /tmp/game-run-slotuse.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"
# 4) Instantes alineados y control
python3 /home/emilianolx/victorylinux/runs/moments/moments.py /tmp/game-run-slotuse.log /tmp/game-run-moments.log
```
- **Ruta:** la misma de `moments`, y seguir **~30 s** después del último bajón, para que salgan las `ahead_work_of`.
- Si se prefiere no esperar los pasos 1 y 2, `VICTORY_WARM=0` en el 3 funciona, pero la compilación al primer uso mete tirones propios en los primeros minutos. **No lo recomiendo para medir.**

**Comprobaciones antes de leer resultados:**
1. En el log, `slot use: programs note the view heap slots of the textures they pick (VICTORY_SLOT_USE)`, y ningún `slot use: no buffer`.
2. En `stats: ahead_work`, `slot_use=1`, con `card_reads` ≈ fps/2 y `card_uses` > 0 en todos los segundos con escena.
3. Ningún aumento de pipelines faltantes o rechazados respecto de `moments`; kernel limpio.

## Criterio (fijado antes de correr)
Con `moments.py` (bloque "Control" e instantes), en la corrida `slotuse`. Sea **L** = fracción de los MB subidos por la pasada que la GPU **no** muestreó en los 100 frames siguientes: `d100p + again + never`.

0. **Validez de la medición** (si falla, el resultado no cuenta):
   - en los segundos **tranquilos**, `never` ≤ 25 % (la mayor parte de lo que se sube en calma se muestrea pronto);
   - y `card_uses` > 0 en ≥ 95 % de los segundos con escena.
   - Si `never` en los tranquilos sigue en ~48 %, hay muestreos que no pasan por `record_handle` y hay que buscarlos (por ejemplo, texturas por tabla no marcadas, o lo que la pasada sube y nunca se dibuja en ninguna escena).
1. **Hipótesis CONFIRMADA** ("en los bajones procesamos texturas de la escena siguiente") si, en los bajones del arresto (segmento 0, +0) **y** en el tramo largo del segmento 1 (+9..+27 s):
   - L ≥ 50 % de los MB subidos;
   - y L(bajones) ≥ 2 × L(tranquilos);
   - y los slots de esas subidas se muestrean por primera vez **después** del bajón: sus usos caen mayormente en `d11_100` o `d100p`, no en `never` puro, lo que muestra que pertenecen a lo que viene.
2. **DESCARTADA** si en esos bajones **≥ 70 %** de los MB se muestrea en ≤ 10 frames (`d0 + d1_10`): es la escena actual pidiendo más.
3. **Parcial** en otro caso. La fracción L de los bajones es el techo de lo que podría diferirse hasta el primer uso sin perder calidad.
4. **Aparte, `again`** (re-subido antes de muestrearse) mide trabajo perdido aunque la hipótesis no se confirme. Hoy, a ciegas, es 40–45 %. Si con los datos de la GPU sigue ≥ 30 %, conviene no re-subir un slot no muestreado desde su última subida (diferir hasta el primer uso).

## Archivos y hashes
- `b4c8de4`: `stats: ahead_work` (ya entregado).
- `a556804`: este diagnóstico.
  - `crates/victory-shader/src/emit/{shader.rs,mod.rs,lower.rs}`;
  - `crates/victory-gpu/src/{slot_use.rs (nuevo),ahead_work.rs,draw.rs,draw/tiled.rs,host.rs,lib.rs,pipeline/host.rs,shader_cache.rs}`;
  - `README.md` (fila del switch).
- **Tests:** `victory-shader` `slot_use_notes_only_when_on` (con validador DXIL); `victory-gpu` `slot_use::tests` (2) y `ahead_work::tests` (4).
  - Suite de `victory-gpu` sin cambios en sus fallas: 5 fallas y 1 caída (`views_die_with_their_resource`), las mismas en `c0dd2de`, antes de estos commits [medido].
- `check` release y diag sin warnings; `./build.sh` OK.
- `runs/moments/moments.py`: muestra `card_uses` cuando está.
