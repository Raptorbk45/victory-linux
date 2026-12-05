# Re-mapeo de páginas con memoria sparse (`vkQueueBindSparse`): ¿saca la espera del lane?

Base: `.scratch/victory-xmem` rama `sync-upstream`; RADV `.scratch/mesa-inplace-inst` (26.3.1 + `patches/mesa.patch` + forzado in-place); vkd3d-proton de `deps/vkd3d`. Placa RX 7700 XT (NAVI32), kernel 7.3.4-cachyos, `amdgpu.vm_update_mode=-1` (por defecto: las PTE las escribe SDMA).
Sonda nueva: `tools/probes/sparse/` (resultados en `results-2026-12-05-*.txt`).
Etiquetas: **[medido]**, **[leído]**, **[inferido]**.

## Veredicto
**No.** Pasar a binds sparse no saca del frame el costo del re-mapeo. A lo sumo cambia de hilo la parte de CPU, que ya es la chica.
1. **En RADV, un bind sparse es la misma operación que hoy hace el vaciado UM**: un `AMDGPU_VA_OP_REPLACE` por rango contiguo de un mismo BO [leído]. Con memoria de 64 KiB por objeto (como los pools del `um`), eso es una operación por página.
2. **El costo de la sonda tiene dos partes, y la grande no es la CPU [medido, GPU ociosa]:**

   | Bind de páginas sueltas | CPU (ioctl) | Hasta que la GPU las puede leer |
   |---|---|---|
   | Por página | **4,8 µs** | **~27 µs** |
   | 512 páginas | 2,4 ms | **13,6–14,3 ms** |

   La diferencia es la **escritura diferida de las PTE** en el kernel (SDMA, un trabajo por operación), ~22 µs por página. Todo envío que use ese VM la espera (`vm->last_update`).
3. **El mismo bind de 512 páginas en un solo rango** (un objeto de memoria contiguo) se ve en **~130 µs (p50)** [medido]. **El costo es por operación, no por byte.**
4. **Un bind sparse no achica ninguna de las dos partes.**
   - **Mueve la de CPU:** en la cola SPARSE dedicada, la llamada cuesta 1–3 µs y el hilo propio de RADV hace los ioctls [medido].
   - **No mueve la de GPU:** el trabajo que depende del mapeo espera igual las PTE.
   - **Con vkd3d (`UpdateTileMappings`) ni siquiera cambia de hilo:** en RADV la cola general tiene `SPARSE_BINDING`, así que vkd3d liga **en la misma cola, sincrónico, en el hilo `vkd3d_queue`**, justo antes del CS siguiente. Es el mismo lugar donde hoy corre `radv_amdgpu_um_flush` [leído].
5. **Cuántos ms/frame en el mejor caso:**
   - **Lane:** recupera como mucho el drenaje (**~13 ms/frame** en los segundos pesados, `LANE-MAP.md`) [inferido]. Pero la experiencia de `ASYNC_MAP` y de #365 dice que la espera reaparece en el envío siguiente o en la GPU, y estos números lo explican: la GPU **tiene** que esperar las PTE.
   - **GPU:** ganancia cero. 440–590 páginas/frame × ~22 µs ≈ **10–13 ms/frame de PTE**, sparse o no [inferido, a partir del medido].
   - **Coincidencia llamativa [inferido]:** `LANE-MAP.md` midió **14,3 ms/frame de trabajo "enviado pero no ejecutándose"** en los pesados (2,4 en los livianos). Es justo el orden de magnitud de las PTE diferidas de ~500 páginas sueltas.
6. **La palanca de verdad es hacer menos operaciones, no cambiar la API.** Juntar páginas contiguas (fuente y destino) en un solo `REPLACE` baja la latencia ~100× por página en la sonda (punto 3). Ver el diseño de §5: no es sparse.

**Incidente de la sonda:** el modo con carga (cómputo saturando la GPU con olas de ~4 ms) coincidió con **dos timeouts del anillo gfx de otro proceso (Firefox)**. El kernel reseteó el anillo y se recuperó (`no recovery needed`). No hubo fallos de página ni pérdida del juego (estaba cerrado). Lo atribuyo a la carga de la sonda [inferido: no hay otros cuelgues de Firefox en el journal]. **No lo repetí**, y ese modo ahora se niega a correr sin `SPARSE_ALLOW_LOAD=1`. Conviene revisar que Firefox esté bien.

---

## 1. RADV: cómo se implementa `vkQueueBindSparse` [leído, `deps/mesa/src/amd/vulkan`]
- **Ruta:** `radv_queue_submit_bind_sparse_memory` → `radv_sparse_buffer_bind_memory`, que **une binds consecutivos de la misma memoria con offsets contiguos** → `radv_bo_virtual_bind` → `ws->buffer_virtual_bind` = `radv_amdgpu_winsys_bo_virtual_bind` → `radv_amdgpu_virtual_bo_map` (`radv_amdgpu_bo.c:210`). Esa función hace **un `radv_amdgpu_bo_va_op(..., AMDGPU_VA_OP_REPLACE)` por rango**; un desmapeo es un `REPLACE` con `AMDGPU_VM_PAGE_PRT`.
- **Es la misma operación que `radv_amdgpu_um_bo_va`** (pools paginados: un BO por página → una operación por página).
- **Hilo:**
  - **Cola general o de cómputo (lo que usa vkd3d):** el modo de envío es `THREADED_ON_DEMAND`. Con las esperas ya enviadas va `IMMEDIATE` → `radv_queue_submit`, que **liga sincrónico en el hilo que llama**. Medido: la llamada dura lo mismo que el bind (2,4 ms para 512 páginas).
  - **Cola SPARSE dedicada** (familia 4 en esta placa, `radv_dedicated_sparse_queue_enabled`): `vk_queue_enable_submit_thread` → modo `THREADED`. La llamada solo encola (1–3 µs medidos). El hilo de RADV espera que las esperas estén **enviadas** (`WAIT_PENDING`), liga, **después** espera en CPU que esas esperas **terminen** y recién entonces señala (`radv_queue_sparse_submit`, `radv_queue.c:1864`).
  - **Ojo con ese orden:** liga **antes** de que termine el trabajo del que depende. La corrección queda a cargo del kernel, que ordena la actualización de PTE.
- **Locks:**
  - El camino sparse **no toma `um->lock` ni `bo_lock`** del parche UM. El winsys tampoco tiene un lock global en ese camino; `vm_ioctl_lock` es solo con `RADEON_FLAG_VM_UPDATE_WAIT`.
  - En el kernel, el ioctl de VA reserva la raíz del VM (`drm_exec`), igual que el ioctl CS de cualquier cola del proceso. Con carga, `vkQueueSubmit` de otra cola pasó de 14 a 19 µs de media (máximo 86 → 206/294 µs) [medido con la capa de validación puesta; indicativo].
- **¿Varios binds en un solo ioctl, o con `DELAY_UPDATE`?**
  - Un ioctl por rango; no hay ioctl de VA por lotes en este kernel. `AMDGPU_GEM_VA2` es un parche sin mergear, ver `github-ideas/REPORT.md` H5.
  - El camino sparse de RADV nunca pide `AMDGPU_VM_DELAY_UPDATE`. Lo único que junta es lo contiguo de la misma memoria.

## 2. vkd3d: `UpdateTileMappings`/`CopyTileMappings` [leído, `deps/vkd3d/libs/vkd3d/command.c`]
- `d3d12_command_queue_UpdateTileMappings` (23682) encola `VKD3D_SUBMISSION_BIND_SPARSE`. **El hilo del título no espera nada.**
- El hilo `vkd3d_queue` (26561) **acumula** binds sparse seguidos y los vacía con `d3d12_command_queue_flush_bind_sparse` (26299) antes del siguiente envío que no es sparse.
- **Orden:**
  - un solo `vkQueueBindSparse` que espera el valor `N` del timeline de envíos de esa cola y señala `N+1`;
  - el envío siguiente agrega una espera a `N+1` (`d3d12_command_queue_add_wait_semaphores`).
  - El orden es en GPU, sin drenaje de CPU.
- **Cola Vulkan:** la **misma** cola, si tiene `SPARSE_BINDING`, y en RADV la general la tiene. Si no, `internal_sparse_queue`. En RADV eso deja los ioctls **en el hilo `vkd3d_queue`, sincrónicos**, delante del CS siguiente: igual que el vaciado UM de hoy.

## 3. VIctory: cómo están hoy esas texturas y qué cambiaría [leído + inferido]
- **Hoy:**
  - Toda la memoria del título se ve en la GPU **en su misma dirección** (arena UM: un `REPLACE` por página de 64 KiB, un BO por página de pool).
  - `CopyPageMappings` → `Job::Map` → drenaje + `bind::apply` → `alias_map` (anota sucio) → vaciado en el `vkQueueSubmit2` siguiente (`LANE-MAP.md` §1).
  - Las texturas se leen de dos maneras: por **copias host** (la pasada lee la memoria del título por dirección) o **en el lugar** (I-1/I-2: imágenes ligadas al espejo UM, o permutadas desde él).
- **Por qué no se usaron recursos reserved de D3D12:**
  - las direcciones de GPU tienen que ser las de CPU (shaders del título, descriptores, el 20–30 % que no cae en texturas);
  - una página aparece en varias direcciones a la vez (vista del pool + heap con tiles);
  - el formato de tiles del título (modos de swizzle de consola) no es el `64KB_UNDEFINED_SWIZZLE` de un reserved de D3D12, ni el swizzle que RADV elige para una imagen sparse.
  - VIctory usa `CreateReservedResource` solo para copias host propias (`resource.rs:3254`).
- **Qué haría falta para binds sparse en las texturas:**
  - por textura con tiles, una `VkImage` sparse con el **mismo swizzle** que el título (forzar el modo, como hace el parche in-place, pero con `SPARSE_RESIDENCY`: sin probar), y tiles de 64 KiB que coincidan con las páginas;
  - cada `CopyPageMappings` sobre una textura sería **además** un bind sparse de esa imagen.
- **El 20–30 % restante, y las lecturas por dirección de la misma memoria** (shaders que leen texturas como buffers, I-1, la CPU): **siguen necesitando la arena UM**, así que esas páginas se mapearían **dos veces** (arena + imagen). Es más trabajo de VA, no menos.
- **Conclusión:** no hay forma de que el sparse **reemplace** la arena; solo puede sumarse. Y el costo por operación (§Veredicto 2) es idéntico.

## 4. La sonda (`tools/probes/sparse/`)
**Qué hace:**
- buffer sparse de 1024 páginas de 64 KiB;
- una `VkDeviceMemory` de 64 KiB por página, más una alternativa por página: imita los pools UM;
- cada página tiene una marca propia;
- por "frame" re-liga `k` páginas no contiguas (alternando la memoria), en la cola general, la SPARSE dedicada o la de cómputo;
- mide el tiempo de la llamada, del bind hasta la señal (CPU espera el timeline) y del bind hasta que una lectura en la cola general que **espera el semáforo** terminó y **verificó las marcas**;
- variante contigua: `k = 512` páginas en un solo rango de una memoria.

**Protecciones:**
- capa de validación que aborta ante cualquier ERROR antes de enviar (autotest: abortó en `vkCreateBuffer` de tamaño 0);
- `timeout 60` y `journalctl -k` después de cada corrida;
- **toda página ligada antes de la primera lectura; nunca se desliga** (solo se re-liga a otra memoria viva);
- la GPU lee el buffer sparse **solo** después de la señal del bind del que depende, y el bind siguiente espera en CPU a que esa lectura termine: ninguna lectura convive con un `REPLACE` en curso.

**Notas:**
- Hubo que deshabilitar la capa implícita `lsfg-vk` (`VK_LOADER_LAYERS_DISABLE='*lsfg*'`), cuyo error de loader abortaba la sonda.
- **Los tiempos son sin la capa**: la capa infla el bind a ~100 µs por rango.
- Antes, la misma configuración (4 frames por caso) corrió limpia **con** la capa; los resultados de esa corrida no se guardaron en archivo. La corrida de 40 frames es el mismo binario y la misma ruta de código, solo con más frames.

### Resultados sin carga [medido] (`results-2026-12-05-bind.txt`, 40 frames, `kernel: limpio`, todas las lecturas OK)
| Cola | k | Llamada (media) | Bind→señal | Bind→lectura hecha |
|---|---:|---:|---:|---:|
| general | 64 | 338 µs | 354 µs (5,5 µs/pág) | 1,72 ms |
| general | 512 | 2,43 ms | 2,44 ms (4,8 µs/pág) | **13,6 ms** |
| general | 512 contiguas (1 rango) | 26 µs | 9 µs | **130 µs p50** (473 media, p95 6,9 ms) |
| SPARSE dedicada | 64 | **1 µs** | 358 µs | 1,73 ms |
| SPARSE dedicada | 512 | **2 µs** | 2,42 ms (4,7 µs/pág) | **14,2 ms** |
| SPARSE dedicada | 512 contiguas | 1 µs | 15 µs | 131 µs p50 |
| cómputo | 512 | 2,47 ms | 2,47 ms | 14,3 ms |

**Lectura:**
- (a) **µs de CPU por bind en el hilo que llama:** ~4,8 µs por página en la general o la de cómputo; ~0 en la SPARSE (lo paga el hilo de RADV).
- (c) **Latencia bind→visible:** ~27 µs por página suelta. Escala con la cantidad de operaciones, no con los bytes.
- Los p95 de 6,9 ms del caso contiguo son un artefacto del alternado entre dos bloques de 64 MiB: no se investigó.

### Con carga (b) [medido, con la capa de validación, indicativo] (`results-2026-12-05-load-vvl.txt`)
- Carga: cómputo continuo en la cola de cómputo, ~4 ms por dispatch, 3 en vuelo. Binds de `k = 64` a 60 Hz.
- **Dispatches por segundo de la carga:** 433 sin binds, **368** con binds en la cola SPARSE (−15 %), **381** con binds en la general (−12 %), 445 al final.
- **`vkQueueSubmit` de la carga:** media 14 → 19 µs, máximo 86 → 206/294 µs.
- **Bind→lectura:** 15 ms, contra 1,7 ms sin carga. La lectura compite por las CU con la carga, así que no separa la espera de las PTE de la espera de CU.
- **Incidente:** dos `ring gfx_0.0.0 timeout` de Firefox durante y al final de esta corrida. Reset del anillo recuperado. No se repitió; el modo quedó bloqueado.

**Lo que no se pudo medir sin riesgo:**
- si la escritura de PTE de un `REPLACE` espera al trabajo en vuelo del mismo VM;
- si hay una ventana con la PTE inválida durante un `REPLACE` mientras la GPU lee esa página. Eso es leer memoria posiblemente sin mapear: no se hizo.

**Por qué 4,8 µs aquí y ~40 µs por operación en el juego [inferido]:** el VM del juego es enorme (decenas de miles de mapeos), el vaciado sostiene `um->lock`, y el ioctl compite con los CS de todas las colas por la raíz del VM. Con `DELAY_UPDATE` el juego midió ~20 µs (`UM-FLUSH.md`). La sonda da el piso sin contención.

## 5. Qué sí parece valer la pena (no sparse), por pasos
1. **Medir la contigüidad real de `CopyPageMappings`.**
   - **Qué:** histograma de `r.count` (páginas por rango, con fuente contigua en el pool y destino contiguo) en `queue.rs::copy_page_mappings`, y de las tandas de `bind::run`.
   - **Para qué:** si los rangos traen decenas de páginas, el costo de hoy es **artificial**. Viene de un BO por página en los pools (`radv_amdgpu_um_pool_create`). La sonda muestra 512 páginas en un rango visibles en 0,13 ms contra 14 ms sueltas.
   - **Costo:** cero de riesgo, un contador.
2. **Si el punto 1 da rangos largos:** pools con un BO por bloque grande (E3 de `UM-FLUSH.md`, o grano de 2 MiB con las páginas de 64 KiB como sub-rangos), y que `um_bo_va` emita un `REPLACE` por rango contiguo de fuente.
   - **Riesgo:** se pierde la colocación VRAM/GTT por página (`VICTORY_PAGES`). fsrajner midió el grano de 2 MiB "no más rápido", pero eso era con páginas sueltas.
   - **Esperable [inferido]:** baja proporcional a las páginas por rango, en `va_ops`, en `flush_ms` y en los ~14 ms/frame de "enviado pero no ejecutándose".
3. **Probar `amdgpu.vm_update_mode=3`** (actualizaciones de PTE por CPU). Es un parámetro del módulo: requiere reiniciar y lo decide el usuario.
   - **Qué ataca:** la latencia diferida de SDMA (~22 µs por operación en la sonda). Con CPU, la tabla queda escrita al volver el ioctl.
   - **Cómo medirlo:** repetir `sparse-probes bind` con ese parámetro (bind→lectura hecha debería acercarse a bind→señal) y después una corrida del juego (`va_ms`, `worked_map`, y la brecha "ocupado − gfx real").
   - **Riesgo:** bajo en corrección; algo más de CPU en el ioctl. Necesita ReBAR (esta placa lo tiene) [a verificar].
4. **(Opcional) Hilo de VA aparte** (C de `UM-FLUSH.md`, o el hilo de la cola SPARSE como modelo): saca la CPU del ioctl (~2,5 ms/frame sin contención, ~20 ms con contención) del hilo `vkd3d_queue`.
   - Sin 1–3, la GPU sigue esperando las PTE.
   - **Lección de Tim:** no sostener `um->lock` durante los ioctls.
5. **No recomendado:** recursos/imágenes sparse para las texturas del título. Duplica operaciones (arena + imagen), tiene un problema de formato de tiles sin probar, y el costo por operación es el mismo.

## vm_update_mode=3 (2026-12-05, arranque de prueba)
**Arranque:** `amdgpu.vm_update_mode=3` en `/proc/cmdline` y en `/sys/module/amdgpu/parameters/vm_update_mode` = 3. ReBAR completo (`BAR=16384M` para 12272M de VRAM).

**Lo que corrí:**
- mismo binario (recompilado tras el reinicio), mismo driver (`.scratch/mesa-inplace-inst`) y mismo modo `bind`;
- pasada 1: 4 frames con la capa de validación que aborta → sin abortos, todas las lecturas OK, `kernel: limpio`;
- pasada 2: 40 frames sin la capa → todas OK, `kernel: limpio`.
- Salida: `tools/probes/sparse/results-2026-12-05-bind-vmupdate3.txt`. **No se corrió el modo de carga.**

**`journalctl -k -b` desde el arranque:**
- ningún fallo de página, timeout ni reset;
- solo dos avisos al iniciar el driver: `DF poison setting is inconsistent(1:0:0:0)!` y `Poison setting is inconsistent in DF/UMC(0:1)!`. Son de configuración RAS de la memoria, no del VM [inferido]. No pude compararlos con el arranque anterior porque el journal ya no conserva su inicio.

**El caso del juego ya está cubierto:** "bind→lectura hecha" en la cola general es N operaciones `REPLACE` de páginas de 64 KiB (un BO por página) seguidas de un envío que lee esas páginas. Es la misma operación de kernel que el vaciado UM [leído §1]. Lo que no reproduce es la contención del juego (`um->lock`, VM enorme, CS concurrentes) [inferido].

### Antes (−1, SDMA) → después (3, CPU) [medido, medias de 40 frames; contiguas: media y p50]
| Cola | k | Llamada (µs) | Bind→señal (µs) | Bind→lectura hecha (µs) | µs/operación (señal) | µs/página hasta lectura |
|---|---:|---:|---:|---:|---:|---:|
| general | 1 | 10 → 8 | 8 → 9 | 70 → 52 | 7,9 → 9,2 | — |
| general | 64 | 338 → 337 | 354 → 337 | **1.722 → 520** | 5,5 → 5,3 | 26,9 → 8,1 |
| general | 256 | 1.228 → 1.403 | 1.263 → 1.401 | **6.809 → 1.565** | 4,9 → 5,5 | 26,6 → 6,1 |
| general | 512 | 2.431 → 2.626 | 2.440 → 2.624 | **13.613 → 2.821** | 4,8 → 5,1 | 26,6 → 5,5 |
| general | 512 contiguas | 26 → 31 | 9 → 11 | 473 → 153 (p50 130 → 106) | (1 rango) | — |
| SPARSE | 1 | 1 → 1 | 11 → 13 | 68 → 58 | 11,3 → 13,3 | — |
| SPARSE | 64 | 1 → 1 | 358 → 336 | **1.733 → 520** | 5,6 → 5,3 | 27,1 → 8,1 |
| SPARSE | 256 | 2 → 1 | 1.267 → 1.313 | **6.951 → 1.461** | 4,9 → 5,1 | 27,2 → 5,7 |
| SPARSE | 512 | 2 → 2 | 2.417 → 2.602 | **14.171 → 2.793** | 4,7 → 5,1 | 27,7 → 5,5 |
| SPARSE | 512 contiguas | 1 → 1 | 15 → 15 | 482 → 157 (p50 131 → 110) | (1 rango) | — |

(La cola de cómputo da lo mismo que la general: 512 sueltas, 14.281 → 2.782 µs.)

**Lectura:**
- **El criterio se cumple.**
  - Con 512 sueltas, bind→lectura hecha pasó de **13,6 ms a 2,8 ms** en la general (14,2 → 2,8 ms en la SPARSE). Eso es apenas **~0,2 ms más que bind→señal** (2,6 ms).
  - La latencia diferida de las PTE, ~22 µs por operación, **desapareció**. El costo total hasta que la GPU puede leer bajó de ~27 a **~5,5 µs por página**, o sea **~4,9× menos** [medido].
- **CPU de la llamada** (ahora la CPU escribe las PTE dentro del ioctl):
  - subió **+0 a +0,6 µs por operación** (4,8 → 5,1 µs con 512; +8 % en la llamada de 512 en la general, 2,43 → 2,63 ms);
  - en k = 64 no cambió;
  - en la cola SPARSE la llamada sigue costando 1–2 µs, porque lo paga el hilo de RADV.
- **Proyección al juego** [inferido]: 440–590 páginas/frame × ~22 µs ≈ **10–13 ms/frame de espera de la GPU por PTE**, que con este modo desaparecerían. Encaja con los 14,3 ms/frame de "enviado pero no ejecutándose" de `LANE-MAP.md`.

**Riesgo sin medir:**
- Con actualización por CPU, el ioctl espera **en CPU** las fences que el kernel exija antes de tocar la tabla (`amdgpu_vm_cpu_prepare` → `amdgpu_bo_sync_wait_resv`) [leído de memoria del kernel, a verificar]. Sin carga eso no se ve.
- En el juego podría hacer que el hilo `vkd3d_queue` (el vaciado UM) **espere trabajo de GPU en vuelo** dentro de cada operación. Eso trasladaría la espera de la GPU a la CPU en vez de borrarla.
- **Qué mirar en la corrida del juego** (`RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1`):
  - `va_ms / va_ops`: hoy ~37–44 µs; si sube mucho, es ese efecto;
  - `um flush`/frame y `worked_map`;
  - la brecha "ocupado − gfx real" (14,3 ms/frame en los pesados), que debería caer;
  - fps en los segundos pesados;
  - y `journalctl -k`.

## Archivos
- `tools/probes/sparse/` (`src/main.rs`, `shaders/{reader,spin}.comp`).
  - Build: `CARGO_TARGET_DIR=/tmp/opencode/sparse-target cargo build --release --offline --target x86_64-unknown-linux-gnu`.
  - Correr: `VK_LOADER_LAYERS_DISABLE='*lsfg*' VK_DRIVER_FILES=$ICD VK_ICD_FILENAMES=$ICD timeout 60 $P bind`, más `VK_ADD_LAYER_PATH=/tmp/opencode/vvl VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation` para validar.
- Resultados: `tools/probes/sparse/results-2026-12-05-bind.txt`, `results-2026-12-05-load-vvl.txt` y `results-2026-12-05-bind-vmupdate3.txt`.
