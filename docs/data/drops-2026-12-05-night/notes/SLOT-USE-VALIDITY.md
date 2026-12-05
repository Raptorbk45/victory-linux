# ¿Por qué "never" da 38 % hasta en los tranquilos? Puntos ciegos de `VICTORY_SLOT_USE`

Repo `.scratch/victory-xmem`, rama `sync-upstream`.
- Commit nuevo: **`8dad7b2`** (solo `victory-gpu`).
- Corrida analizada: `/tmp/game-run-slotuse.log` (`a556804`).

Etiquetas: **[medido]**, **[leído]**, **[inferido]**.

## Resumen
1. **El mayor punto ciego no era un camino de lectura sin marcar: era la medida.** `ahead_work` comparaba **números de slot** de dos espacios distintos.
   - **La pasada por índice corre sobre tres heaps distintos [leído]:**
     - el **heap canónico** de vistas por record (`records::canon()`, `draw.rs:2319`, la pasada principal del primer `bind`);
     - y el **heap de vistas del título**, en la pasada de los bakes (`early_textures` → `view_heap()`, `draw.rs:3884`) y en la de `heap_buffers` (`draw.rs:3537`).
   - **Las lecturas por tabla** (`tabled_in`) y `material_demand` dan índices del heap donde ocurren.
   - **Las marcas de la GPU** dan índices del heap **canónico**, que es el que leen los programas por record.
   - Además, **en el canónico cada vista tiene su propio slot** (clave `(i, generación)`, `records.rs:527`). Cuando el título hace streaming de una textura, escribe una vista nueva con más mips: la pasada sube el slot nuevo mientras los programas siguen muestreando el viejo hasta que el material cambia. Con números de slot, eso es "never" aunque la textura se esté usando.
   - Por eso los "never" de la corrida son una **cota superior**: L real ≤ 65 % en bajones y ≤ 74 % en tranquilos [inferido].
2. **Arreglo (`8dad7b2`, solo host, sin retraducir y sin warm):**
   - `ahead_work` identifica **por textura**: dirección del título si es colocada, puntero si es objeto (`texture_key`);
   - y cada slot se traduce a la textura de la vista con la que está hecho (`HostHeap::texture_key_at`): marcas de la GPU (vía el heap canónico), tablas y `material_demand`.
   - Además clasifica las subidas por motivo (`why_*`) y por pasada (`title_heap_*`), y `moments.py` lo muestra.
3. **Caminos de lectura del juego:** todos los que leen **texturas del título** pasan por `record_handle` en modo records, también las tablas. No encontré ninguno sin marcar que obligue a retraducir. Quedan dos cegueras chicas y acotadas (§1).
4. **El tramo +6..+22 del arresto** son **primeras subidas de vistas nuevas**: `view` 11–13 MB/frame con `first_mb` 6–13, contra 0,2 en los tranquilos. No son re-mapeos. El +0 y el +114 sí mezclan re-mapeo (`remapped` 11–14 MB/frame) [medido].
5. **Veredicto:** con los datos actuales **no se puede dar todavía** la fracción realmente no usada; solo la cota (≤ 65 % en bajones).
   - **Lo que sí está medido:** en los bajones la pasada sube **~20× más que en calma**, repartido casi mitad y mitad entre **primeras subidas de texturas nuevas** (48 %) y **re-mapeos del streaming** (46 %).
   - **Hace falta una corrida más** con `8dad7b2`. No retraduce ni rehace el warm: comando en §5.

---

## 1. Caminos de lectura de texturas: ¿pasan por la marca? [leído]
| Camino | ¿Lo usa el título? | ¿Marca? | Cuánto de "never" puede explicar |
|---|---|---|---|
| Textura por índice calculado (bindless) → `record_handle` | Sí, el grueso | **Sí** (`note_slot_use`) | — |
| Tablas de descriptores (`TABLED`): en modo records, `view_handle` → `record_handle` también para `Source::Loaded` desde una tabla | Sí | **Sí** (GPU), y la CPU por `tabled_in` | Nada, **salvo por la mezcla de índices** (arreglada) |
| SRV/UAV en descriptores raíz (`Source::Built`) | Solo buffers: D3D12 no tiene texturas como descriptor raíz | n/a | 0 |
| `image_load` / UAV de textura (lectura) | Sí | **Sí**: la marca cubre los tipos DXIL 1–9, SRV o UAV | — |
| Gather, `SampleCmp`, `SampleLevel`, … | Sí | **Sí**: la marca está en el handle, no en la instrucción | — |
| Lazos waterfall (`Fetched`/`Lanes`) | Sí | **Sí** (`view_handle` → `record_handle`) | — |
| Vistas de buffer / texturas leídas como typed buffer | Son buffers | n/a: la pasada no sube buffers | 0 |
| Descriptor constante (`Source::Constant`) | Solo samplers | n/a | 0 |
| Handles subidos al bloque de entrada (`fixed_locator`) | Sí | Marca **aunque** el muestreo esté en una rama que no corre | Error hacia "usado" (falso uso), no hacia "never" |
| RT del título (consulta inline) | Sí | Mismos programas → **sí** | — |
| Bakes de decoraciones del título | Son draws del título | **Sí** (GPU). Pero su pasada sube con **índices del heap del título** | Lo que suben los bakes era "never" por la mezcla (arreglada; ahora `title_heap_*` lo separa) |
| **Copias GPU del título** (`CopyTextureRegion`/`CopyResource` con una textura del título como fuente) | Sí (`list.rs:1057`) | **No**: una copia no es un programa | Una textura que solo se copia y no se muestrea queda en "never". Ciego residual, **no cuantificado**; esperable chico, porque la pasada sube vistas de heap, que existen para muestrearse |
| Upscaler/FSR, presentación, shaders propios (copias de gemelos, `ahead`, bakes de VIctory) | Leen recursos del host, no slots del título | n/a | 0 (no son subidas de la pasada) |
| Pipelines faltantes (29, iguales que `moments`) | — | No dibujan, así que no marcan | Uso real perdido, chico |
| Vistas con más mips (streaming): slot nuevo, los programas leen el viejo | Sí, mucho en el streaming | Marca el **viejo** | **Era "never"**; arreglado al contar por textura |

Contadores nuevos (`8dad7b2`, en `stats: ahead_work_of`):
- `why_{view,content,remapped,relook,other}_mb` y su `_never_mb`;
- `title_heap_mb` y `title_heap_never_mb` (subidas de las pasadas sobre el heap del título).

Con eso, el "never" que quede en los tranquilos se puede atribuir: si cae en `title_heap` o en un motivo concreto, ahí está el ciego.

## 2. Por qué no hace falta retraducir
- La marca en los programas ya cubre todos los caminos de lectura de texturas del título (§1). El error estaba en cómo el host interpretaba las marcas.
- `8dad7b2` toca solo `victory-gpu`. La huella de los pipelines (`pipeline/known.rs:591`) depende de la clave de traducción y de `SOURCE` (`victory-shader`), que no cambian. **Se reusan las traducciones y la carpeta `native-…` de la corrida `slotuse`**: ni los 92 s ni los 720 s.

## 3. El tramo +6..+22 del arresto [medido, `texture_why`, MB/frame por motivo]
| Instante | fps | view | remapped | relook | first_mb (primera subida) |
|---|---:|---:|---:|---:|---:|
| arresto +0 (x2 s) | 15 | 15,9 | 13,7 | 0,4 | 17,9 |
| **+6** | 24 | **12,7** | 1,6 | 0,1 | **13,3** |
| **+10** | 25 | **13,3** | 0,7 | 0,0 | **11,4** |
| +13 (x3 s) | 27 | 3,2 | 5,7 | 1,3 | 5,4 |
| **+19** | 26 | **11,0** | 1,2 | 0,0 | **6,3** |
| +21 | 30 | 0,8 | 4,9 | 0,5 | 0,5 |
| +114 (x2 s) | 17 | 6,8 | 11,3 | 0,1 | 6,2 |
| +118 (x7 s) | 19 | 1,1 | 1,7 | 0,1 | 1,1 |
| **Bajones** (28 s, promedio) | | 4,95 | 4,75 | 0,34 | 5,07 |
| **Tranquilos** (73 s, promedio) | | 0,24 | 0,21 | 0,00 | 0,20 |

- **+6, +10 y +19** son **vistas nuevas del heap con su primera subida** (`view` ≈ `first_mb`): texturas que el título declara y llena **antes** de usarlas. Coincide con DirectStorage leyendo `levels.rpf` (323–356 MB/s) en esos mismos segundos.
- Son exactamente el patrón "escena siguiente": la corrida `slotuse` les dio never = 94 % en +6, pero 15 % en +10 y 30 % en +19. Con el error de identidad no se puede decir más; la próxima corrida lo separa por `why_view_never_mb`.
- **+0 y +114** son mitad re-mapeo (`remapped` 11–14 MB/frame): `CopyPageMappings` dentro de texturas que **ya tienen vista**. Probablemente la escena actual subiendo resolución, o la siguiente reusando slots.

## 4. Veredicto con lo que hay
- **Medido:**
  - en los bajones la pasada sube **~20×** lo de los tranquilos;
  - ~48 % son **primeras subidas de vistas nuevas** y ~46 % **re-mapeos** (10,2 MB/frame en total);
  - el volumen va con DirectStorage (`ds_mb` 424 contra 66 MB/s, correlación 0,66 con el frame).
- **Cota superior de "no usado en 100 frames"** (corrida `slotuse`, con el error de identidad): L ≤ **65 %** en bajones y ≤ **74 %** en tranquilos.
- **El número real sale de la próxima corrida.** Criterio, fijado antes:
  - **Validez:** en los tranquilos, `never` ≤ 25 %. Si no, mirar `why_*_never_mb` y `title_heap_never_mb` para ver de dónde viene.
  - **Confirmada** ("en los bajones subimos lo que se usa después"):
    - en los bajones, `why_view_never_mb + d11_100 + d100p` de las primeras subidas ≥ 50 % de `why_view_mb`;
    - y L(bajones) ≥ 2 × L(tranquilos).
  - **Descartada:** ≥ 70 % de los MB de los bajones muestreados en ≤ 10 frames.

### Si se confirma: "subir recién al primer uso", y su costo
- **Al primer uso visto por la GPU, a secas: no.**
  - La marca llega tarde: cada 2 frames, más el readback, son **3–5 frames**.
  - La textura se vería neutra (gris) 3–5 frames al aparecer, ~100–150 ms a 30 fps. Es pop-in visible en lo que importa.
- **Lo que propongo** (solo para **primeras subidas de vistas nuevas**, `why = view`, sin host copy previa y nunca vistas en uso; los re-mapeos de texturas en uso no se tocan):
  1. **Diferirlas fuera del camino crítico, con presupuesto.** Salen de la pasada en línea y van a la cola `texture::ahead`, que ya existe para primeras subidas en una cola propia. Un tope de MB por frame las reparte en varios frames en vez de concentrarlas en el bajón.
  2. **Las adelanta el primer uso visto** (marca de la GPU, tabla o `material_demand`). También una vejez máxima, por ejemplo 30 frames, como red, porque una textura muestreada por un camino ciego no debe quedar gris para siempre.
  3. **Las adelanta, sobre todo, lo que precede al uso en el título:** el primer `CopyPageMappings` o la primera escritura de DirectStorage sobre la memoria de la textura, que según §3 llegan antes, y la escritura del descriptor en un slot **leído por tabla** en ese frame.
- **Costo en calidad [inferido]:** igual que hoy cuando la pasada se queda sin presupuesto. Una textura nueva que aparece antes de que termine su subida diferida se ve neutra hasta que termina.
  - Con el tope de vejez y los adelantos, el peor caso es el de hoy en los bajones (que ya muestran neutro mientras la pasada atrasa).
  - El caso común gana: lo que no se ve no frena el frame.
- **Ganancia posible [inferido]:** en los bajones, `pass_ms`/`inline_ms` son 15–45 ms/frame y la mitad de los MB son primeras subidas de vistas nuevas. Si la mayoría no se usa en 100 frames, **~5–20 ms/frame** salen del hilo crítico.

## 5. Próxima corrida (fish)
Sin traducir ni hacer warm: es la misma clave y la misma carpeta de pipelines que `slotuse`, porque `8dad7b2` solo cambia `victory-gpu`.
```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
set ICD /home/emilianolx/victorylinux/.scratch/mesa-stats-inst/share/vulkan/icd.d/radeon_icd.x86_64.json
set S (date '+%F %T'); ./run.sh play VICTORY_ICD=$ICD VICTORY_FRAME_INTERVAL_MS=0 RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1 VICTORY_PAGES=0 VICTORY_LAZY_HIDDEN=1 RADV_UM_DELAY_VA=1 VICTORY_SLOT_USE=1 2>&1 | tee /tmp/game-run-slotuse2.log; journalctl -k --since "$S" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"
python3 /home/emilianolx/victorylinux/runs/moments/moments.py /tmp/game-run-slotuse2.log /tmp/game-run-slotuse.log
```
- **Comprobar al arrancar:**
  - que **no** traduzca de nuevo: sin "entries of an earlier build" masivas;
  - que el warm solo verifique: segundos, no 720 s;
  - las mismas comprobaciones de `SLOT-USE.md` (`slot_use=1`, `card_uses > 0`, 29 pipelines faltantes).
- **Ruta:** la misma, y ~30 s extra al final para que salgan las `ahead_work_of`.
- **En la salida de `moments.py`:**
  - el bloque "Control" ahora trae "never por motivo (never/subido)" y "pasada sobre heaps del título";
  - cada instante trae "never por motivo: view=…/…MB remapped=…/…MB title_heap=…/…MB".

## Commits y verificación
- **`8dad7b2`** `stats: ahead_work: tell uploads and uses by texture, not by slot, and say why and by which pass`:
  - `ahead_work.rs` (clave por textura, `why`, pasada, test `textures_are_told_by_their_memory_whatever_the_view`);
  - `descriptor.rs` (`Heap::is_canon`);
  - `descriptor/host.rs` (`texture_key_at`, tablas y re-mapeos por textura);
  - `draw.rs` (subida con clave, `why` y pasada; `material_demand` por textura);
  - `slot_use.rs` (marcas del heap canónico → textura).
- `check` release y diag sin warnings; `./build.sh` OK.
- **Tests:** `ahead_work` 5/5 y `slot_use` 3/3.
  - La suite de `victory-gpu` tiene las mismas fallas preexistentes de antes de estos commits (y la caída de `views_die_with_their_resource`).
  - `watch::tests::the_rest_of_the_one_asking_has_a_number_of_its_own` es **intermitente**: pasa aislado 3 de 3, y dentro de `watch::` falla entre 3 y 4 tests según la corrida. Es un módulo que no toqué.
- `git diff HEAD -- crates/victory-shader`: vacío (sin cambio de traducción desde `a556804`).
- `runs/moments/moments.py`: actualizado.
