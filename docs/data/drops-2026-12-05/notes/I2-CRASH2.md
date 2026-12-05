# I2-CRASH2: fallo de página en un heap permutado recién hecho (I-1 + I-2, tope 1024 MB)

Base: `.scratch/victory-xmem` rama `sync-upstream`, HEAD `ef9d675`. Log: `/tmp/game-run-both-effect.log`. Corrección: `ee386d8` (K1) y `b1ae377` (K2).
Etiquetas: **[medido]** sale del log o del kernel; **[leído]** sale del código; **[inferido]** es una deducción que no se midió.

## Resumen
- **Qué falló:** se leyó (TCP, RW=0) un heap permutado **vivo**, a los **~6,6 ms** de crearse. Ese heap vivía en un **BO de vkd3d nuevo** (un chunk de 16 MiB recién pedido), cuya tabla de páginas todavía no estaba escrita.
- **Quién lo leyó:** listas **enviadas antes** de que existiera la imagen. Leen la ranura del heap de descriptores por índice, y VIctory reescribe esa ranura en el lugar, "en el acto", apuntándola a la imagen nueva.
- **Es el mismo fallo que ya tuvo el pool de texturas**, documentado en `pool.rs::begun_before`: *"a page fault at the first byte of a texture made that very millisecond, its title slot changed at once while lists sent before it read that slot by index"*. La protección que existe para el pool (`begun_before` → `Flip`) **no cubre las imágenes prestadas**: `placed_texture()` devuelve `None` para una vista `borrowed`, así que `begun_before()` devuelve `None` y la ranura se escribe en el acto.
- **I-1 no falla** porque su imagen está ligada al espejo UM, que está mapeado desde el arranque y nunca cambia.
- **Corrección (K1 + K2):** una imagen permutada no se pone en ninguna ranura hasta que se cumplen dos cosas:
  - terminaron todas las submissions empezadas antes de crear su heap;
  - terminó la submission que llevó su primera permutación entera.

  Mientras tanto la ranura muestra la textura neutra (gris) y se rehace sola cuando la imagen queda lista.

## 1. Evidencia
| Hecho | Dato | Tipo |
|---|---|---|
| Fallo del kernel | `00:26:59.625690` (local = 03:26:59.6257 UTC), `0x8022b5615000`, después `…611000` y `…612000`. `GCVM_L2_PROTECTION_FAULT_STATUS 0x601031`: CID 8 = TCP, `PERMISSION_FAULTS 3`, `MAPPING_ERROR 0`, RW 0 | medido (`journalctl -k`) |
| Heap que contiene la dirección | `permuted heap made address=31362121728 va=0xffff8022b5610000 bytes=720896` a las `03:26:59.619037`. Es el único `made` que la contiene y nunca tuvo un `freed`. Dentro del heap caen las páginas 5, 1 y 2 de 0xB | medido (cruce de los 11.530 eventos: verifiqué tu cruce, coincide) |
| Retardo entre creación y fallo | **6,6 ms** (no 40) | medido |
| El heap no se soltó por un fallo de `make` | 0 líneas `texture not permuted`; `refused_*` siempre en 0 | medido |
| Es un BO nuevo | `0x8022b5400000` es la **VA más alta** de toda la corrida. A partir de `.618560` aparecen heaps consecutivos de 0xB0000 (`b5400000`, `b54b0000`, `b5560000`, `b5610000`, …): son subasignaciones seguidas en un chunk recién creado | medido |
| vkd3d subasigna estos heaps | `CreateHeap` con `D3D12_HEAP_FLAG_NONE` y menos de 2 MiB → `vkd3d_memory_info_allow_suballocate` (`size < VKD3D_VA_BLOCK_SIZE`) → chunk de `VKD3D_MEMORY_CHUNK_SIZE` = 16 MiB (`deps/vkd3d/libs/vkd3d/memory.c:2018, 2228`) | leído |
| RADV no espera a que se actualicen las PTE de un BO nuevo | `radv_amdgpu_bo.c:55-62`: *"Wait for VM MAP updates … instead of delaying the updates at submit time. This is a workaround to mitigate application bugs like use-before-alloc"*. Solo lo activa la drirc de Forza Horizon 5/6 | leído |
| VIctory reescribe en el lugar ranuras que leen listas en vuelo | heap de descriptores único y visible al shader (`descriptor/host.rs`, encabezado); `mirror()` → `make_descriptor` "at once" | leído |
| Las imágenes prestadas no pasan por el freno | `begun_before()` → `placed_texture()` → `if borrowed(view) { return None }` | leído |
| La cola de envío iba adelantada | `host GPU device removed after 11 submissions sent ahead of 114 lists` | medido |

**Mecanismo [inferido, pero con un precedente medido en el pool]:**
1. `make()` crea el heap. vkd3d abre un chunk nuevo (`GEM_CREATE` + `GEM_VA MAP`) y el kernel encola la escritura de las PTE.
2. La ranura del título se reescribe en el acto con la SRV de la imagen nueva.
3. Una lista enviada **antes** de ese mapeo (11 submissions en vuelo) llega al draw que lee esa ranura por índice y muestrea la imagen.
4. La PTE todavía no es válida → `PERMISSION_FAULTS=3` (PTE inválida + lectura), `MAPPING_ERROR=0` → device lost.

Una submission enviada **después** del mapeo no falla: el CS espera a `vm->last_update`. El peligro está solo en lo que ya estaba en vuelo.

## 2. Hipótesis del pedido
1. **Pool UM/PRT del parche de RADV: descartada.**
   - `patches/mesa.patch` no toca `radv_amdgpu_winsys_bo_create`.
   - Los BO de vkd3d (`PREFER_LOCAL_BO` + `NO_INTERPROCESS_SHARING` → `VM_ALWAYS_VALID`) no pasan por alias, `show` ni el árbol `shown`.
   - Todos los `VA_OP` del parche que limpian o reemplazan están acotados a `arena_ranges` (≤ `space_end`) o a `[mirror_start, +size)` de cada espejo. Una PRT lee ceros y no falla (sonda HOLE-PRT).
   - El heap de `tex_permute` no pasa por `um.rs`: es un `CreateHeap(DEFAULT, NONE)` común.
   - [leído]
2. **Lectura en un submit enviado antes de que el heap estuviera mapeado: es la causa.** Fue por otra lista, no por otra cola: es la misma cola del título, con submissions enviadas por adelantado. [medido + leído + inferido; ver §1]
3. **Offsets fuera del recurso: descartado.**
   - Las páginas 1, 2 y 5 caen dentro de 0xB0000.
   - `make()` exige `req.size == size` y `heap_offset % req.alignment == 0`.
   - El shader acota con `limit` y escribe en un UAV, que daría RW=1.
   - [leído + medido]
4. **`shown == live`: la métrica no estaba rota, pero medía otra cosa.**
   - Las cuentas no eran idénticas: en la última línea `live=5919 shown=5909`, y en otra `live=5726 shown=5470`. [medido]
   - `refs > 1` significa "lo retiene una ranura (o una lista)". Casi toda imagen viva se creó para una ranura, y esa ranura la retiene hasta que el título la reescribe.
   - Por eso el LRU solo encuentra las imágenes cuyas ranuras ya cambiaron (`evicted` 117–234/s): **es una limitación de diseño, no un error de cuenta**.
   - Para desalojar una imagen retenida habría que rehacer su ranura (a la copia host o a la neutra). Eso queda fuera de esta corrección.
   - Desde K1, `shown` = lista **y** retenida, y se agrega `waiting` (vivas que todavía no están listas).

## 3. Corrección
**K1 `ee386d8`: `tex_permute`: saber cuándo una imagen está lista.**
- `Image.made_after`: submissions empezadas al crear el heap (se toma después de `CreateHeap`).
- `Image.permuted_in`: submissions empezadas cuando `record()` grabó su primera corrida **entera** (`from == 0 && bytes ≥ len`). `record()` corre en el preludio, después de `STARTED += 1`, así que el número es mayor o igual que el de su propia submission.
- `ready_at(made_after, permuted_in, finished) = permuted_in != 0 && finished ≥ max(…)`. `FINISHED` es "la más nueva con todas las anteriores terminadas", y eso garantiza:
  - (a) ninguna lista empezada antes del mapeo sigue en vuelo;
  - (b) la permutación inicial ya corrió.
- Si se descarta la corrida entera de una imagen que nunca se permutó (`gpu_at` = `None`), se vuelve a encolar.
- El LRU no desaloja imágenes que todavía no están listas: soltarlas obligaría a la ranura en espera a crear otra.
- `make()` rechaza si no hay pase de compute, para no dejar imágenes que nunca quedarían listas.
- Stats: `shown` cuenta solo las listas; se agrega `waiting`.

**K2 `b1ae377`: la ranura muestra la neutra hasta que la imagen está lista.**
- `in_place_srv` (el punto común de `mirror`, `flip`, `remade` y `stand_in`) usa `tex_permute::shown()`. Si la imagen no está lista:
  - escribe la neutra con `neutral_for`;
  - cuenta `held_back`;
  - deja la textura en un thread-local `HELD`.
- `HostHeap::put(index)` (cada camino lo llama después de `make_descriptor`) mueve `HELD` a `PERMUTE_WAIT[(heap, index)]`.
- `HostHeap::texture_slots_permuted()` corre en el pase de texturas, junto a `texture_views_remade`. Rehace con su `made` actual las ranuras cuya imagen ya no espera (`tex_permute::waits` = `false`: lista, o soltada).
- I-1 no cambia: su imagen siempre cuenta como lista.
- Costo visible: una textura que pasa a permutarse se ve **gris** entre 1 y 3 frames, hasta que termina la submission de su preludio. Eso incluye las que antes mostraban la copia host y se reintentan tras `capped`.

**Tests:**
- `tex_permute::tests::shown_only_after_its_heap_and_first_permutation_have_run`
- `tex_permute::tests::only_a_whole_run_counts_as_the_first_permutation`
- `evict_order_never_takes_a_shown_texture` (ahora también excluye las que esperan)
- `descriptor::host::tests::held_back_slots_are_made_again_only_when_their_image_stops_waiting`

Resultados: 13/13 `tex_`, 37/37 `descriptor::host`.

**Builds:** `./build.sh check` y `PROFILE=diag ./build.sh check` con 0 warnings; `./build.sh` OK; `git diff --stat ef9d675 -- crates/victory-shader` vacío.

## 4. Sonda
**No se corrió.** Reproducir la condición sin el juego exige justamente lo peligroso: que trabajo en vuelo muestree un BO cuyo mapeo todavía no se escribió. Si la sonda reproduce el fallo, resetea la GPU, y la validación de `tools/probes/inplace` (que aborta antes del submit) no puede cubrir ese caso. El cruce con el log y el kernel alcanza como evidencia.

## 5. Próxima corrida (fish)
```fish
cd /home/emilianolx/victorylinux/.scratch/victory-xmem
function kern; journalctl -k --since "$argv[1]" --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'; or echo "kernel: limpio"; end
set S (date '+%F %T'); ./run.sh play VICTORY_ICD=/home/emilianolx/victorylinux/.scratch/mesa-inplace-inst/share/vulkan/icd.d/radeon_icd.x86_64.json VICTORY_FRAME_INTERVAL_MS=0 VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=all VICTORY_TEX_IN_PLACE_MAX=0 VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=all VICTORY_TEX_PERMUTE_MAX=0 VICTORY_TEX_PERMUTE_MAX_MB=1024 VICTORY_TEX_PERMUTE_TRACE=1 2>&1 | tee /tmp/game-run-both-ready.log; kern "$S"
```

**Criterios:**
- `kern` limpio, pasando la carga y 3 min de juego con una ráfaga de streaming.
- `stats: tex_permute`:
  - `held_back` > 0 cuando hay `made` > 0 (el freno actúa);
  - `waiting` chico y que vuelve a ~0 entre ráfagas (no crece sin parar);
  - `shown` ≤ `live`, con la diferencia ≈ `waiting` + las retenidas solo por listas;
  - `dropped_unmapped`, `host_copied`, `gone_freed` y `gone_landed` en 0.
- En pantalla: texturas modo 5 nuevas grises 1–3 frames y después correctas. Nunca deberían quedar grises para siempre: si quedan, mirar si `waiting` se queda alto.
- Si vuelve a fallar: cruzar la dirección con los `made`/`freed` (comando de `CORRIDAS.md`, con `/tmp/game-run-both-ready.log`).
  - Si cae en un heap **listo**, la causa es otra (ranuras que no pasan por `in_place_srv`).
  - Si cae **fuera** de los heaps, el fallo es ajeno a I-2.
