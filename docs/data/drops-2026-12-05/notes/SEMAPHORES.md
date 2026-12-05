# El patrón `SIGNAL A, SIGNAL B, WAIT B` y los huecos de la cola gráfica

Análisis de solo lectura. Fuentes:
- vkd3d-proton en `.scratch/victory-xmem/deps/vkd3d` (`71cae09`);
- RADV en `deps/mesa` (26.3.1 + `patches/mesa.patch`);
- VIctory en `crates/victory-gpu/src` (`44c0e6f`);
- las tres capturas `.rgp`, releídas con `analysis/qet.py`.

Scripts y salidas nuevas en `analysis/`: `calls.py` agrupa los eventos de QUEUE_EVENT_TIMINGS en **llamadas a `vkQueueSubmit2`**; `{vc,slow,ref2}-calls.txt` (cola gráfica) y `*-calls-q1.txt` (cola de cómputo).

Etiquetas: **[leído]** código fuente; **[medido]** datos de las capturas; **[inferido]** deducción no medida.

## Resumen

1. **La secuencia no es un Signal/Wait de D3D12: es el borde entre dos `ExecuteCommandLists` consecutivos de vkd3d-proton sobre la misma `VkQueue`.**
   - `SIGNAL A` es el timeline de envíos de la cola (`vkd3d_queue->submission_timeline`).
   - `SIGNAL B` es el semáforo **binario "serializador"** de la `d3d12_command_queue`. Lo señala el último `VkSubmitInfo2` de cada `ExecuteCommandLists`.
   - `WAIT B` es la espera de ese binario que el `ExecuteCommandLists` **siguiente** agrega a su submit.
   - RADV registra las esperas *al entrar* a `vkQueueSubmit2` y las señales *al volver*. Por eso se ve SIGNAL, SIGNAL (fin de la llamada n) y WAIT (inicio de la llamada n+1).
   - Aparece en **todos** los bordes [medido]:

     | Captura | Llamadas con SIGNAL B / WAIT B | Llamadas en total | Seguidas de un hueco > 150 µs |
     |---|---|---|---|
     | VC | 38 / 38 | 42 | 19 |
     | SLOW | 32 / 32 (semáforos `9010/2df0`) | 37 | 7 |
     | REF2 | 30 / 30 | 34 | 12 |

     **No discrimina**: los huecos caen en un borde porque solo puede haber hueco entre llamadas.
2. **Lo que espera `WAIT B` ya está cumplido cuando empieza el hueco.** B lo señala el trabajo anterior de la misma cola, que ya terminó (la GPU está ociosa). Quedan descartadas tres hipótesis:
   - **Un `Wait` de cola sobre un fence del título.** No llega a la GPU: el lane lo resuelve en CPU (`Job::Wait`), y VIctory no llama nunca `ID3D12CommandQueue::Wait` del host.
   - **Esperar a otra cola.** En los bordes con hueco no hay espera de semáforos de q1.
   - **El "wait before signal" de vkd3d.** Se resuelve en CPU, en el hilo `vkd3d_queue`.
3. **Cómo se reparten de verdad los huecos.** Al tomar como "enviado" el regreso de la llamada (la SIGNAL) y no el sello SUBMIT [medido]:

   | | Llamada todavía sin volver | Con la llamada ya devuelta | Total |
   |---|---|---|---|
   | **Vice City** | 31,1 ms | **67,5 ms** (el trabajo está en el kernel y la GPU gráfica no lo empieza) | 98,6 ms |
   | **SLOW** | 3,69 ms | 0,21 ms | 3,9 ms |
   | **REF2** | 5,68 ms | 4,33 ms | |

   - En **Vice City**, la parte del driver de cada llamada (desde el último SUBMIT hasta la SIGNAL: `QueueSubmit2` de RADV, winsys e ioctl) suma **78,5 ms en un frame de 140 ms**: mediana 0,23 ms, p90 8,7 ms, máximo 23,4 ms. En SLOW suma 4,5 ms (máximo 0,27 ms) y en REF2 6,3 ms.
   - En **SLOW**, casi todo el tiempo dentro de las llamadas (24,9 ms por frame) es **la preparación de la propia capa RGP** (los command buffers cronometrados de `sqtt_QueueSubmit2`). Es un artefacto de la captura.
4. **Lo que queda para Vice City** [inferido, a medir]:
   - una llamada de envío que tarda decenas de ms dentro de RADV o del kernel;
   - trabajo ya en el kernel que espera dependencias que RGP no ve.

   El candidato principal es nuestro parche de memoria unificada de RADV (`mesa.patch`):
   - cada submit agrega **todos los BOs del pool `um`** a la lista de BOs del CS y vacía en ese momento los mapeos pendientes como operaciones VA (`AMDGPU_VA_OP_REPLACE` por página de 64 KiB);
   - toma el `bo_lock`, compartido con los mapeos que hace el lane (`Job::Map`).

   Bajo presión de VRAM eso implica validar y mover BOs y actualizar tablas de páginas (SDMA del kernel, invisible para RGP), de lo que depende el job gráfico.
5. **Los 6 `CopyBatch` de cómputo al inicio de SLOW**:
   - son de nuestra cola de copia **"uploads ahead"** (`texture/ahead.rs`);
   - vkd3d la pone en la familia de cómputo porque RADV no expone SDMA;
   - cada worker hace un `ExecuteCommandLists` + `Signal` + espera bloqueante por lote, y por eso van de a uno.

   **La GPU gráfica no los espera** (no hay espera de semáforos de q1). La cola gráfica arranca a los 2,5 ms porque el lane envía su primer `ExecuteCommandLists` recién a los 2,41 ms de CPU. Que el lane llegue tarde por esperar estas subidas (`ahead::listed`) es posible pero no está demostrado. Sí se pueden agrupar (sección 3).
6. **Medición**: hay herramientas existentes que cubren parte sin tocar código. El spec del final agrega lo que falta: tiempos del winsys de RADV y atribución de en qué se para el lane.

---

## 1. ¿Qué código produce `SIGNAL A, SIGNAL B, WAIT B`?

### 1.1 Cómo registra RADV estos eventos [leído]

`deps/mesa/src/amd/vulkan/layers/radv_sqtt_layer.c`:

| Líneas | Qué hace |
|---|---|
| 594–612 `radv_describe_queue_semaphore` | Cada evento guarda `api_id = (uintptr_t)vk_semaphore` (puntero del objeto en Mesa, no un valor de timeline), `cpu_timestamp = os_time_get_nano()` y `queue_info_index = queue->vk.queue_family_index`. **"q0/q1" son familias, no colas**: dos `VkQueue` de cómputo aparecen juntas como q1. |
| 765–771 | **Todas las esperas** de todos los `VkSubmitInfo2` de la llamada se registran **al entrar**, antes de enviar nada. |
| 785–887 | Por cada command buffer, la capa arma command buffers cronometrados (799–821: los asigna, obtiene timestamps) y registra `SUBMIT` con un `cpu_timestamp` tomado **antes** de entrar al driver (828, 885). |
| 894 | Recién acá llama al `QueueSubmit2` real (RADV → winsys → ioctl). |
| 898–903 | **Las señales se registran después de que el `QueueSubmit2` real volvió.** |

Consecuencias:
- El orden dentro de una llamada siempre es `WAIT*`, `SUBMIT*` y `SIGNAL*`.
- `SIGNAL, SIGNAL, WAIT` son **dos llamadas**: la anterior termina señalando dos semáforos y la siguiente empieza esperando uno. No es un submit vacío. Los submits sin command buffers existen (3 por captura) y se ven como llamadas sin `SUBMIT`.
- El "WAIT registrado ~1,3 ms antes que el submit" del REPORT es el tiempo que la capa RGP tarda en preparar los command buffers cronometrados entre el registro de la espera y el sello `SUBMIT`.
- El sello `SUBMIT` **no** es el momento en que el trabajo llega al kernel. Ese momento es, como cota, la `SIGNAL` de la misma llamada.

### 1.2 Qué envía vkd3d-proton [leído]

`deps/vkd3d/libs/vkd3d/command.c`:

- **`ExecuteCommandLists` → `d3d12_command_queue_execute`** (25660–):
  - 25775–25779: cada `VkSubmitInfo2` señala `vkd3d_queue->submission_timeline = ++submission_timeline_count` → **SIGNAL A** (timeline).
  - 25885–25891: el **último** de la ejecución agrega `command_queue->serializing_semaphore` (binario) → **SIGNAL B**. El comentario de vkd3d: *"Prefer binary semaphore since timeline signal -> wait pair can cause scheduling bubbles"*.
  - 25925: `serializing_semaphore_signaled = ... && is_last`.
  - 25878–25879: el primer submit de la ejecución **siguiente** junta esperas con `VKD3D_WAIT_SEMAPHORES_SERIALIZING` → `gather_wait_semaphores_locked` (24914–24921) agrega la espera del binario → **WAIT B**.
  - 26746–26750: el binario existe cuando la cola no tiene `barrier_command_buffer`, que es el caso normal.
  - Efecto: cada `ExecuteCommandLists` espera al anterior de la misma cola **en la GPU**. Hay serialización completa en cada borde (un pequeño hueco de drenaje, ~10 µs en las capturas), pero no una espera larga.
- **`ID3D12CommandQueue::Signal`** (24476–24491) se encola al hilo `vkd3d_queue` (26589–26597). Con un fence no compartido, `d3d12_command_queue_signal` (25085–25123) **no hace `vkQueueSubmit2`**: registra la señal pendiente atada al timeline de la cola y la resuelve el `fence_worker` en CPU.
  - Antes llama `flush_waiters(queue, 0)` (26591): solo envía un submit vacío (WAIT* + SIGNAL A, sin command buffers; 24940–24981) si había esperas pendientes.
- **`ID3D12CommandQueue::Wait`** (24493–24516) → `d3d12_command_queue_wait` (25025–25083):
  - Si el valor todavía no tiene una señal pendiente, **bloquea el hilo `vkd3d_queue` en CPU**: región "WAIT BEFORE SIGNAL", `d3d12_fence_block_until_pending_value_reaches_locked`, 25039–25047.
  - Si ya está alcanzado, no hace nada.
  - Si no, agrega la espera del *timeline de la cola que señala* al próximo submit (25076–25082) o espera en CPU si hay colas escalonadas (25061–25075).
  - **vkd3d nunca envía a la GPU una espera sobre un valor que nadie envió todavía.**
- **Fences compartidos**: `signal_shared` hace dos `vkQueueSubmit2` vacíos (25152–25201) y `wait_shared` espera en CPU (25125–25150). No aparecen en estos bordes.

**Identificación en las capturas [medido]** (conteo de `analysis/calls.py`):

| Captura | A (timeline) | B (binario) | Señales de A / de B / esperas de B |
|---|---|---|---|
| VC | `…14e0` | `…ee50` | 40 / 38 / 38 |
| REF2 | `…14e0` | `…ee50` (mismos objetos, misma sesión del juego) | 32 / 30 / 30 |
| SLOW (otra sesión) | `…9010` | `…2df0` | 36 / 32 / 32 |

Las pocas esperas de otros semáforos en q0 son 1–3 por captura (`…5f90`, `…3f80`, `…f610`), y ninguna está en los bordes con hueco largo de VC.

### 1.3 Qué llama VIctory sobre las colas del host [leído]

En `crates/victory-gpu/src`:

- **La cola gráfica de VIctory**: un `ExecuteCommandLists` (o varios, partidos en `cuts`) y luego `Signal(&self.fence, submitted)` por cada envío del lane:
  - `host.rs:4743–4760` (envíos adelantados, los del lane);
  - `host.rs:4811–4817` (envío síncrono, con `SetEventOnCompletion` y `WaitForSingleObject`).
  
  **Cada `ExecuteCommandLists` de VIctory es un borde `SIGNAL A, SIGNAL B, WAIT B`.** El `Signal` posterior no genera eventos de Vulkan.
- Otros `Signal` sobre colas del host:

  | Lugar | Qué es |
  |---|---|
  | `host.rs:3246` | uno solo, de arranque |
  | `host.rs:4116` | fence del reloj de la tarjeta |
  | `host/awake.rs:157` | |
  | `host/stamps.rs:219` | diag |
  | `descriptor/host.rs:443` | uno solo |
  | `texture/ahead.rs:288` | cola de copia propia |
  | `indirect.rs:994, 1934, 2152, 2320, 4293` | colas propias de indirect |
  | `pull.rs:442` | |
  | `replay/*`, `rtbench`, `bench` | herramientas |
- **No hay ningún `queue.Wait(` del host en `victory-gpu`** (`grep "\.Wait("` sin resultados).
- Las esperas de cola del título (`ID3D12CommandQueue::Wait` del título) son `Job::Wait(fence, value)` en `queue/behind.rs:512–514`. **Se resuelven en CPU en el lane**:
  - `met()`, 629–634: `crate::fence::completed(fence) >= value || host::late_fence_met(...)`;
  - `take_along`, 671–678;
  - `step()`, 371–395.

  El lane no envía nada a vkd3d hasta que se cumplen, así que en RGP se verían como **CPU tarde** (próxima llamada que entra tarde), no como hueco con el envío hecho.

**Respuesta a qué par encaja:** ninguno de los pares `Signal`/`Wait` de VIctory ni del título. Es `ExecuteCommandLists(n)` → `ExecuteCommandLists(n+1)` en la cola gráfica del host, por la serialización interna de vkd3d. En los frames medidos hay 30–42 bordes por frame, que corresponden a los ~16–40 `ExecuteCommandLists` por frame que reporta la línea `calls to the queue per frame` del log.

## 2. ¿Quién señala el valor esperado y por qué tarda?

### 2.1 La espera B no es la que retiene [medido + leído]
B es binario y lo señala el submit inmediatamente anterior de la misma cola, cuando termina en la GPU. En todos los huecos, ese submit ya terminó (la cola gráfica está ociosa: es la definición del hueco). La dependencia del kernel (syncobj binario → fence del job anterior, ya señalado) está cumplida desde el inicio del hueco.

### 2.2 Las hipótesis del pedido
| Hipótesis | Veredicto | Evidencia |
|---|---|---|
| `Wait` de cola sobre un fence del título (`Job::Wait`), señalado desde CPU por el título o por el streaming | **Descartada como causa de los huecos con envío hecho** | Se resuelve en CPU, en el lane (`behind.rs:629–634`): retrasa la *entrada* de la llamada siguiente, no la ejecución de un trabajo ya enviado. En VC, el "CPU tarde" total es 1,5 ms [medido]. Puede ser parte del problema del lane, y la sección 4 lo mide. |
| Espera de una cola auxiliar (cómputo, CopyBatch, texture ahead) | **Descartada en estas capturas** | Los bordes con hueco solo esperan `ee50` (o `2df0`). En VC solo hay 2 esperas de q1 en todo el frame, y q1 trabaja 0,45 ms [medido]. |
| "Wait before signal" de vkd3d | **Descartada como espera de GPU** | Bloquea el hilo `vkd3d_queue` en CPU (`command.c:25039–25047`), o sea que retrasa la entrada de la llamada. vkd3d nunca envía esperas sin una señal enviada antes. |

### 2.3 Qué muestran los datos al separar "llamada sin volver" de "llamada devuelta" [medido]

`analysis/calls.py` usa el regreso de `vkQueueSubmit2` (la `SIGNAL` de la llamada) como momento de envío real y descompone cada hueco > 150 µs de la cola gráfica:

| | VC | SLOW | REF2 |
|---|---:|---:|---:|
| Llamadas `vkQueueSubmit2` en q0 | 42 | 37 | 34 |
| Duración por llamada: mediana / p90 / máx | 0,93 / 10,0 / 28,6 ms | 0,34 / 2,2 / 3,9 ms | 0,64 / 2,8 / 5,0 ms |
| … de eso, capa RGP (entrada → último SUBMIT), suma | 76,3 ms | 24,9 ms | 30,9 ms |
| … de eso, **driver** (último SUBMIT → SIGNAL), suma / p90 / máx | **78,5 ms / 8,7 / 23,4 ms** | 4,5 ms / 0,22 / 0,27 | 6,3 ms / 0,33 / 0,74 |
| Huecos > 150 µs con la llamada **sin volver** | 31,1 ms | 3,69 ms | 5,68 ms |
| Huecos > 150 µs con la llamada **ya devuelta** | **67,5 ms** | 0,21 ms | 4,33 ms |

Lectura:
- **SLOW (arresto):**
  - los huecos son la llamada todavía en curso, y esa llamada la alarga sobre todo la propia capa RGP;
  - el driver es rápido (≤ 0,27 ms);
  - **los ~2,6 ms "con el submit ya enviado" del REPORT no son esperas de semáforo**: son mayormente costo de la captura;
  - el frame de SLOW es poco útil para el problema de semáforos. Su hallazgo válido es el de la GPU: más draws de mesh, y más caros.
- **Vice City:**
  - la parte del **driver** de las llamadas es enorme: 78,5 ms por frame, con llamadas de 8 a 23 ms;
  - además, **67,5 ms** de huecos con el trabajo ya entregado al kernel y la cola gráfica parada.

  Ejemplos (`analysis/vc-calls.txt`):
  - llamada 3: devuelta a los −21,9 ms; la GPU la arranca a los 14,7 ms;
  - llamada 4: el driver tarda 21 ms (último SUBMIT −21,0 → SIGNAL −0,07);
  - llamada 36: 6,5 ms sin volver más 10,6 ms devuelta antes de arrancar, que forman el hueco de 17,2 ms;
  - llamada 37: 28,6 ms en la llamada, y el hueco de 26,3 ms.

### 2.4 Qué puede retener un trabajo ya enviado, o una llamada de 20 ms, en el driver o el kernel [leído + inferido]

Nada de esto lo ve RGP: solo traza los submits de la aplicación, no los jobs del kernel (movimientos de TTM, actualizaciones de tablas de páginas en SDMA) ni otros procesos que usan el anillo gráfico. Lo que hace nuestro RADV parcheado en cada `vkQueueSubmit2` (`patches/mesa.patch`):

| Paso | Dónde | Qué hace |
|---|---|---|
| Vaciar mapeos pendientes | `radv_amdgpu_winsys_cs_submit` → `radv_amdgpu_um_flush(ws)` (`mesa.patch:1853–1857`; árbol: `deps/mesa/src/amd/vulkan/winsys/amdgpu/radv_amdgpu_cs.c:1296`) | Aplica todos los rangos sucios como operaciones VA: `um_flush_locked`/`flush_range`, `mesa.patch:943–1014`. Con `um->keep = true` (siempre, `radv_amdgpu_bo.c:438`) va por `um_sync_range`/`um_show`, que hace `AMDGPU_VA_OP_REPLACE` **página a página para los pools paginados** (`mesa.patch:597–606`). Son ioctls de VA sin espera: el kernel aplica las tablas de páginas y el **job siguiente depende de esas actualizaciones** (`radv_amdgpu_bo_va_op`, `radv_amdgpu_bo.c:37–83`: "delaying the updates at submit time"). |
| Lock de BOs | `radv_amdgpu_winsys_cs_submit_internal` toma `u_rwlock_rdlock(&ws->um->bo_lock)` (`radv_amdgpu_cs.c:1050–1051`) | El escritor es `radv_amdgpu_um_list_bo` (`mesa.patch:429–451`), llamado desde los mapeos de alias que hace el lane (`Job::Map` → `xmem::bind::apply` → `buffer_alias_map`). |
| Lista de BOs | `radv_amdgpu_get_bo_list` agrega **todos los BOs del `um`** a cada CS (`mesa.patch:1794–1833`) | En la corrida `why` eran 29 pools, ~7 GB en RAM y ~0,7 GB en VRAM. Cada CS los valida. Bajo presión de VRAM eso puede forzar desalojos o movimientos en el kernel, y el job depende de sus fences. Los BOs se **exportan como dma-buf** (`mesa.patch:1395`), así que el kernel les puede aplicar sincronización implícita contra trabajo de otros dueños, como las copias de TTM. |
| El ioctl CS | `radv_amdgpu_cs_submit(ctx, &request, sem_info)` (`radv_amdgpu_cs.c:1173`) | |

Encaja con lo medido antes:
- **la corrida `why`**: hilos bloqueados en `ttm_bo_vm_reserve` y `drm_exec_lock_contended`, `victory-submit` en `D:dma_fence_wait_any_timeout`, y el perf del lane con `radv_amdgpu_um_tree_first`, `um_sync_range` y `bo_alias_map`;
- **Vice City**: la escena con más streaming y mapeos, y la que llevó la VRAM a la línea de espacio (10,0 de 10,9 GB) en `why`. Pero **no sé cómo estaba la VRAM en la captura de VC**.

Otras explicaciones que siguen posibles:
- el anillo gráfico compartido con otros procesos (el compositor);
- trabajo de la GPU anterior al inicio del trazado: en VC la CPU iba 25 ms adelantada al empezar la captura.

**Es una hipótesis.** El spec de la sección 4 la confirma o la descarta.

## 3. ¿Por qué la cola gráfica no arranca hasta que terminan los 6 `CopyBatch` (SLOW)?

- **Qué son.** `CopyBatch` es la región de depuración que vkd3d pone a cada lote de `CopyTextureRegion` (`command.c:11559–11567`). En q1, los de esta captura vienen de **nuestra cola de copia "uploads ahead"** [leído]:
  - `texture/ahead.rs:196–205` crea una `ID3D12CommandQueue` de tipo `COPY`; vkd3d la ubica en la familia de cómputo porque RADV no expone una cola de transferencia [inferido de la familia q1];
  - hay dos workers (206–212), y cada uno:
    1. junta hasta 16 MB / 64 texturas (`BATCH`, línea 36);
    2. hace `refresh()` de cada staging;
    3. graba, `ExecuteCommandLists`, `Signal`;
    4. **`SetEventOnCompletion(value, NULL)`, que bloquea hasta que el lote termine en la GPU** (273–291);
    5. `finish()` (339–377).

  Cada worker tiene **un solo lote en vuelo**, y por eso los envíos salen de a uno con la ida y vuelta CPU→GPU→CPU entre medio. En SLOW, q1 tiene 8 llamadas con trabajo de GPU de 6–16 µs cada una y 0,1–0,9 ms entre una y otra [medido, `slow-calls-q1.txt`].
- **Por qué arranca tarde la cola gráfica [medido]:** su primera llamada **entra** a los 2,41 ms de CPU (`slow-calls.txt`, llamada 1) y no tiene esperas de q1. La GPU gráfica no espera las copias: el lane envió tarde.
- **¿El lane esperaba las subidas? [inferido, no probado]** Hay un mecanismo:
  - `ahead::listed()` (`texture/ahead.rs:168–183`) bloquea hasta 1 s el hilo que graba una lista que pide subir una textura que ya está en camino por esta cola;
  - el aviso `LANDED` llega recién en `finish()`, después de la espera bloqueante del lote;
  - el lane espera la traducción de esa lista.

  La cronología es compatible: la última llamada de q1 antes del arranque vuelve a los 2,277 ms y la primera gráfica entra a los 2,413 ms. Pero puede ser coincidencia, y hay que medirlo: `STATS[5]` "waited for by lists" ya se imprime en la línea `textures uploaded ahead of the lists…`, aunque solo con la 1.ª subida y cada 5.000.
- **¿Se pueden agrupar?** Sí:
  1. **Varios lotes en vuelo por worker.** Fence por lote y un hilo que espera los fences en orden. Así el worker no bloquea entre `Signal` y el lote siguiente, y los lotes chicos del arranque se juntan.
  2. **Juntar a nivel de envío.** Un solo `ExecuteCommandLists` con varias listas (las de los dos workers) en vez de dos envíos con espera cada uno.
  3. **Que `listed()` no espere.** Si la textura está en camino, la lista graba su propia subida (o espera en GPU con `ID3D12CommandQueue::Wait` del host sobre el fence del worker, que vkd3d traduce en una espera de semáforo sin bloquear la CPU), en vez de bloquear el hilo que traduce.

  Ojo con lo que garantiza `finish()` (staging subido, slots mostrados). No lo implementes sin medir antes que `listed()` es lo que retrasa al lane.

## 4. Cómo medirlo en la próxima corrida

### 4.1 Lo que ya existe [leído]
| Herramienta | Qué da | Qué no da |
|---|---|---|
| `VKD3D_QUEUE_PROFILE=/ruta.json` y `VKD3D_QUEUE_PROFILE_ABSOLUTE=1` (vkd3d, `queue_timeline.c:33–60`). **No requiere código.** | Traza Chrome por `ExecuteCommandLists`: región `submit` (encolado → enviado), región **`overhead`** (alrededor de `vkQueueSubmit2`, `command.c:25877–25953`, que es la duración real del envío incluyendo RADV, winsys e ioctl), región de ejecución hasta que el `fence_worker` ve el timeline, y "WAIT BEFORE SIGNAL" / "CPU WAIT" (25044, 25071). Atribuye esperas en CPU de vkd3d a fence y valor. | Qué hace RADV dentro del envío; dependencias del kernel. |
| `VICTORY_TIMELINE=…` (solo build `PROFILE=diag`, `timeline.rs:1–20`) | Spans propios, esperas del título y nuestras con quién las despertó, y sellos de la GPU por envío (`host/stamps.rs`). | El tiempo de RADV y del kernel; no anda en release. |
| `VICTORY_QUEUE_STATS=1` (`queuestats.rs`) | Contadores de las colas del título por tipo. | En qué se para el lane ni quién señala. |
| Línea `stats: sender` (siempre) | `busy_ms`, `title_present_ms`, `unmet_waits` por frame. | Atribución por fence. |
| `radv/amdgpu: unified memory on the card: …` en stderr, cada 10 s | Rangos escritos y mapeos (acumulados). | Tiempos. |
| `unified memory: … maps, … unmaps` (VIctory, cada 10 s) | Mapeos acumulados. | Tiempos. |

### 4.2 Lo que falta
- **(a)** Cuánto tarda cada `vkQueueSubmit2` *dentro de RADV*: `um_flush`, operaciones VA, espera del `bo_lock`, ioctl CS y tamaño de la lista de BOs.
- **(b)** Cuánto se para el lane y en qué: fence del título (y quién lo señala), valor en memoria o listas sin traducir.

Con (a) + `VKD3D_QUEUE_PROFILE` + una RGP de la misma escena se separa "envío lento", "trabajo en el kernel retenido" y "CPU tarde".

---

## Spec de instrumentación (para implementar; apagado por defecto)

Dos cambios independientes. Sin variables de entorno, el comportamiento y el log quedan idénticos.

### Parte A: RADV (nuestro parche de Mesa), `RADV_UM_STATS=1`

Archivos en `deps/mesa` (el árbol al que se aplica `patches/mesa.patch`). Después de editar, regenerar el parche con el mismo procedimiento que generó `patches/mesa.patch`: los cambios del árbol están *staged*, así que `git -C deps/mesa diff --cached > patches/mesa.patch` después de `git add`. Compilar con `./setup.sh` (paso mesa) o `meson install -C deps/mesa/build`.

**Política de Mesa (`deps/mesa/AGENTS.md`):** el código en ese árbol va **sin comentarios generados**. Si se hace un commit en el árbol de Mesa, lleva el trailer `Generated-by: LLM` o `Assisted-by: LLM`. Nada de esto se publica upstream.

**A1. `src/amd/vulkan/winsys/amdgpu/radv_amdgpu_bo.h`.** Buscar:
```c
void radv_amdgpu_um_flush(struct radv_amdgpu_winsys *ws);
```
Reemplazar por:
```c
void radv_amdgpu_um_flush(struct radv_amdgpu_winsys *ws);

enum {
   RADV_AMDGPU_UM_STAT_SUBMITS,
   RADV_AMDGPU_UM_STAT_SUBMIT_NS,
   RADV_AMDGPU_UM_STAT_SUBMIT_MAX_NS,
   RADV_AMDGPU_UM_STAT_FLUSH_NS,
   RADV_AMDGPU_UM_STAT_FLUSH_MAX_NS,
   RADV_AMDGPU_UM_STAT_LOCK_NS,
   RADV_AMDGPU_UM_STAT_LOCK_MAX_NS,
   RADV_AMDGPU_UM_STAT_IOCTL_NS,
   RADV_AMDGPU_UM_STAT_IOCTL_MAX_NS,
   RADV_AMDGPU_UM_STAT_VA_OPS,
   RADV_AMDGPU_UM_STAT_VA_NS,
   RADV_AMDGPU_UM_STAT_VA_BYTES,
   RADV_AMDGPU_UM_STAT_BO_LIST_MAX,
   RADV_AMDGPU_UM_STAT_LAST_PRINT,
   RADV_AMDGPU_UM_STATS_COUNT,
};

bool radv_amdgpu_um_stats_on(void);
void radv_amdgpu_um_stats_add(unsigned index, uint64_t value);
void radv_amdgpu_um_stats_max(unsigned index, uint64_t value);
void radv_amdgpu_um_stats_time(unsigned sum, unsigned max, int64_t start);
void radv_amdgpu_um_stats_print(void);
```

**A2. `src/amd/vulkan/winsys/amdgpu/radv_amdgpu_bo.c`.** Buscar:
```c
static void radv_amdgpu_winsys_bo_destroy(struct radeon_winsys *_ws, struct radeon_winsys_bo *_bo);
```
Reemplazar por:
```c
static void radv_amdgpu_winsys_bo_destroy(struct radeon_winsys *_ws, struct radeon_winsys_bo *_bo);

static uint64_t radv_amdgpu_um_stats[RADV_AMDGPU_UM_STATS_COUNT];

bool
radv_amdgpu_um_stats_on(void)
{
   static int on = -1;
   if (on < 0) {
      const char *v = getenv("RADV_UM_STATS");
      on = v && !strcmp(v, "1");
   }
   return on > 0;
}

void
radv_amdgpu_um_stats_add(unsigned index, uint64_t value)
{
   p_atomic_add(&radv_amdgpu_um_stats[index], value);
}

void
radv_amdgpu_um_stats_max(unsigned index, uint64_t value)
{
   uint64_t seen = p_atomic_read(&radv_amdgpu_um_stats[index]);
   while (value > seen) {
      uint64_t was = p_atomic_cmpxchg(&radv_amdgpu_um_stats[index], seen, value);
      if (was == seen)
         break;
      seen = was;
   }
}

void
radv_amdgpu_um_stats_time(unsigned sum, unsigned max, int64_t start)
{
   const uint64_t ns = os_time_get_nano() - start;
   radv_amdgpu_um_stats_add(sum, ns);
   radv_amdgpu_um_stats_max(max, ns);
}

void
radv_amdgpu_um_stats_print(void)
{
   const uint64_t now = os_time_get_nano();
   uint64_t last = p_atomic_read(&radv_amdgpu_um_stats[RADV_AMDGPU_UM_STAT_LAST_PRINT]);
   if (!last) {
      p_atomic_cmpxchg(&radv_amdgpu_um_stats[RADV_AMDGPU_UM_STAT_LAST_PRINT], 0, now);
      return;
   }
   if (now - last < 1000000000ull ||
       p_atomic_cmpxchg(&radv_amdgpu_um_stats[RADV_AMDGPU_UM_STAT_LAST_PRINT], last, now) != last)
      return;
   uint64_t s[RADV_AMDGPU_UM_STATS_COUNT];
   for (unsigned i = 0; i < RADV_AMDGPU_UM_STAT_LAST_PRINT; i++)
      s[i] = p_atomic_xchg(&radv_amdgpu_um_stats[i], 0);
   struct timespec utc;
   clock_gettime(CLOCK_REALTIME, &utc);
   fprintf(stderr,
           "radv/amdgpu: um_stats utc=%lld.%06ld submits=%" PRIu64 " submit_ms=%.2f submit_max_ms=%.2f"
           " flush_ms=%.2f flush_max_ms=%.2f lock_ms=%.2f lock_max_ms=%.2f ioctl_ms=%.2f ioctl_max_ms=%.2f"
           " va_ops=%" PRIu64 " va_ms=%.2f va_mb=%.1f bo_list_max=%" PRIu64 "\n",
           (long long)utc.tv_sec, utc.tv_nsec / 1000, s[RADV_AMDGPU_UM_STAT_SUBMITS],
           s[RADV_AMDGPU_UM_STAT_SUBMIT_NS] / 1e6, s[RADV_AMDGPU_UM_STAT_SUBMIT_MAX_NS] / 1e6,
           s[RADV_AMDGPU_UM_STAT_FLUSH_NS] / 1e6, s[RADV_AMDGPU_UM_STAT_FLUSH_MAX_NS] / 1e6,
           s[RADV_AMDGPU_UM_STAT_LOCK_NS] / 1e6, s[RADV_AMDGPU_UM_STAT_LOCK_MAX_NS] / 1e6,
           s[RADV_AMDGPU_UM_STAT_IOCTL_NS] / 1e6, s[RADV_AMDGPU_UM_STAT_IOCTL_MAX_NS] / 1e6,
           s[RADV_AMDGPU_UM_STAT_VA_OPS], s[RADV_AMDGPU_UM_STAT_VA_NS] / 1e6,
           s[RADV_AMDGPU_UM_STAT_VA_BYTES] / 1048576.0, s[RADV_AMDGPU_UM_STAT_BO_LIST_MAX]);
}
```
(`<time.h>` hace falta para `clock_gettime`. Si no está incluido, agregar `#include <time.h>` junto a `#include <unistd.h>`. `p_atomic_*` y `os_time_get_nano` ya están incluidos: `util/u_atomic.h` y `util/os_time.h`.)

En el mismo archivo, en `radv_amdgpu_bo_va_op`, buscar:
```c
   } else {
      r = ac_drm_bo_va_op_raw(ws->dev, bo_handle, offset, size, addr, flags, ops);
   }
```
Reemplazar por:
```c
   } else {
      const int64_t va_start = radv_amdgpu_um_stats_on() ? os_time_get_nano() : 0;
      r = ac_drm_bo_va_op_raw(ws->dev, bo_handle, offset, size, addr, flags, ops);
      if (va_start) {
         radv_amdgpu_um_stats_add(RADV_AMDGPU_UM_STAT_VA_OPS, 1);
         radv_amdgpu_um_stats_add(RADV_AMDGPU_UM_STAT_VA_NS, os_time_get_nano() - va_start);
         radv_amdgpu_um_stats_add(RADV_AMDGPU_UM_STAT_VA_BYTES, size);
      }
   }
```
(Cuenta todas las operaciones VA del proceso, también las de BOs comunes, y en el hilo que sea: el lane al mapear o el hilo `vkd3d_queue` dentro de `um_flush`.)

**A3. `src/amd/vulkan/winsys/amdgpu/radv_amdgpu_cs.c`.**

Primero, en `radv_amdgpu_winsys_cs_submit_internal`, buscar:
```c
   u_rwlock_rdlock(&ws->global_bo_list.lock);
   if (ws->um)
      u_rwlock_rdlock(&ws->um->bo_lock);
```
Reemplazar por:
```c
   u_rwlock_rdlock(&ws->global_bo_list.lock);
   if (ws->um) {
      const int64_t lock_start = radv_amdgpu_um_stats_on() ? os_time_get_nano() : 0;
      u_rwlock_rdlock(&ws->um->bo_lock);
      if (lock_start)
         radv_amdgpu_um_stats_time(RADV_AMDGPU_UM_STAT_LOCK_NS, RADV_AMDGPU_UM_STAT_LOCK_MAX_NS, lock_start);
   }
```

En la misma función, buscar:
```c
      /* Submit the CS. */
      request.number_of_ibs = num_submitted_ibs;
      result = radv_amdgpu_cs_submit(ctx, &request, sem_info);
```
Reemplazar por:
```c
      /* Submit the CS. */
      request.number_of_ibs = num_submitted_ibs;
      const int64_t ioctl_start = radv_amdgpu_um_stats_on() ? os_time_get_nano() : 0;
      result = radv_amdgpu_cs_submit(ctx, &request, sem_info);
      if (ioctl_start) {
         radv_amdgpu_um_stats_time(RADV_AMDGPU_UM_STAT_IOCTL_NS, RADV_AMDGPU_UM_STAT_IOCTL_MAX_NS, ioctl_start);
         radv_amdgpu_um_stats_max(RADV_AMDGPU_UM_STAT_BO_LIST_MAX, num_handles);
      }
```
(Si `num_handles` no está en el alcance de ese punto, en el árbol está declarado al principio de la función: `unsigned num_handles = 0;`. Si no compila, usar `radv_amdgpu_um_count_bos(ws)`.)

Después, en `radv_amdgpu_winsys_cs_submit`, buscar:
```c
   unsigned wait_idx = 0, signal_idx = 0;
```
Reemplazar por (así `submit_start` también existe en el `goto out` del fallo de `STACK_ARRAY`):
```c
   unsigned wait_idx = 0, signal_idx = 0;
   const int64_t submit_start = radv_amdgpu_um_stats_on() ? os_time_get_nano() : 0;
```

En la misma función, buscar:
```c
   radv_amdgpu_um_flush(ws);
```
Reemplazar por:
```c
   const int64_t flush_start = submit_start ? os_time_get_nano() : 0;
   radv_amdgpu_um_flush(ws);
   if (flush_start)
      radv_amdgpu_um_stats_time(RADV_AMDGPU_UM_STAT_FLUSH_NS, RADV_AMDGPU_UM_STAT_FLUSH_MAX_NS, flush_start);
```

Por último, en la misma función, buscar:
```c
out:
   STACK_ARRAY_FINISH(wait_points);
   STACK_ARRAY_FINISH(wait_syncobj);
   STACK_ARRAY_FINISH(signal_points);
   STACK_ARRAY_FINISH(signal_syncobj);
   return result;
}
```
Reemplazar por:
```c
out:
   if (radv_amdgpu_um_stats_on()) {
      if (submit_start) {
         radv_amdgpu_um_stats_add(RADV_AMDGPU_UM_STAT_SUBMITS, 1);
         radv_amdgpu_um_stats_time(RADV_AMDGPU_UM_STAT_SUBMIT_NS, RADV_AMDGPU_UM_STAT_SUBMIT_MAX_NS, submit_start);
      }
      radv_amdgpu_um_stats_print();
   }
   STACK_ARRAY_FINISH(wait_points);
   STACK_ARRAY_FINISH(wait_syncobj);
   STACK_ARRAY_FINISH(signal_points);
   STACK_ARRAY_FINISH(signal_syncobj);
   return result;
}
```
(El `goto out` del fallo de `STACK_ARRAY` salta la declaración de `flush_start`, pero no la usa después de `out:`, así que es válido en C. Si el compilador avisa por un salto sobre una inicialización, declarar `int64_t flush_start = 0;` junto a `submit_start` y asignarla en su lugar.)

**Salida** (stderr, que ya llega al log del juego): una línea por segundo, con hora UTC para alinearla con `stats: second`:
```
radv/amdgpu: um_stats utc=1796405912.123456 submits=… submit_ms=… submit_max_ms=… flush_ms=… flush_max_ms=… lock_ms=… lock_max_ms=… ioctl_ms=… ioctl_max_ms=… va_ops=… va_ms=… va_mb=… bo_list_max=…
```
Cómo leerla:
- `submit_ms` es el tiempo de envío del driver por segundo, que en VC debería dar decenas a cientos de ms si se confirma.
- `flush_ms` + `va_ops` mide cuánto pesan los mapeos del `um` en el envío.
- `ioctl_ms` es el kernel (validación de BOs y movimientos).
- `lock_ms` es la contención con los mapeos del lane.
- `bo_list_max` es el tamaño de la lista que valida cada CS.

### Parte B: VIctory, en qué se para el lane (`VICTORY_QUEUE_STATS=1`, switch existente)

**B1. `crates/victory-gpu/src/queue/behind.rs`, en el trait `Work`.** Buscar:
```rust
    /// After each look at the line; true asks for another call within a millisecond.
    fn idle() -> bool {
        false
    }
}
```
Reemplazar por:
```rust
    /// After each look at the line; true asks for another call within a millisecond.
    fn idle() -> bool {
        false
    }
    /// For `VICTORY_QUEUE_STATS`: what a wait is for, a slot of [`STOOD`],
    /// and the fence (its address) when it is a fence's.
    fn ask_kind(_: &Self::Ask) -> (usize, usize) {
        (3, 0)
    }
}
```

**B2. Mismo archivo, en `impl Work for Job`.** Buscar:
```rust
    fn met(ask: &Ask) -> bool {
        match ask {
            &Ask::Wait(fence, value) => {
```
Reemplazar por:
```rust
    fn ask_kind(ask: &Ask) -> (usize, usize) {
        match ask {
            &Ask::Wait(fence, _) => (0, fence),
            Ask::Value(_) => (1, 0),
            Ask::Lists(_) => (2, 0),
        }
    }

    fn met(ask: &Ask) -> bool {
        match ask {
            &Ask::Wait(fence, value) => {
```

**B3. Mismo archivo, en `Lane::step`.** Buscar:
```rust
            None => {
                // Nothing is free to run. With a present in the line the
                // oldest goes on regardless: a wait is not kept across
                // frames (`super::present`). (Not while there is work whose
                // parts are not known: it may be what is waited for.)
                if folded {
                    return false;
                }
```
Reemplazar por:
```rust
            None => {
                // Nothing is free to run. With a present in the line the
                // oldest goes on regardless: a wait is not kept across
                // frames (`super::present`). (Not while there is work whose
                // parts are not known: it may be what is waited for.)
                standing(heads[0].2.as_ref().map_or((3, 0), W::ask_kind));
                if folded {
                    return false;
                }
```
Luego, justo después de ese `match` (en el mismo método), buscar:
```rust
        let mut entry = {
            let mut state = self.lock();
            let Some(at) = state.items.iter().position(|e| e.number == number) else {
                return false;
            };
```
Reemplazar por:
```rust
        stood();
        let mut entry = {
            let mut state = self.lock();
            let Some(at) = state.items.iter().position(|e| e.number == number) else {
                return false;
            };
```

**B4. Mismo archivo, estado y funciones.** Buscar:
```rust
static LANE: Lane<Job> = Lane::new();
```
Reemplazar por:
```rust
static LANE: Lane<Job> = Lane::new();

/// `VICTORY_QUEUE_STATS`: since the last line, microseconds the lane stood
/// with nothing free to run, by what the oldest queue's first entry waited
/// for: a fence of the title's, a memory value, lists being translated,
/// anything else ([`Work::ask_kind`]); when it began standing and at what;
/// and the fences it stood at, with the microseconds at each.
static STOOD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static STANDING: Mutex<Option<(Instant, usize, usize)>> = Mutex::new(None);
static STOOD_AT: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// The lane stands at `kind` ([`STOOD`]); from now, unless it already did.
fn standing(kind: (usize, usize)) {
    if crate::queuestats::level() == 0 {
        return;
    }
    let mut standing = STANDING.lock().unwrap_or_else(|e| e.into_inner());
    if standing.is_none() {
        *standing = Some((Instant::now(), kind.0, kind.1));
    }
}

/// Something in the line goes: what the lane stood at is counted.
fn stood() {
    if crate::queuestats::level() == 0 {
        return;
    }
    let Some((since, kind, fence)) = STANDING.lock().unwrap_or_else(|e| e.into_inner()).take()
    else {
        return;
    };
    let us = since.elapsed().as_micros() as u64;
    STOOD[kind.min(3)].fetch_add(us, Relaxed);
    if kind == 0 {
        let mut at = STOOD_AT.lock().unwrap_or_else(|e| e.into_inner());
        match at.iter_mut().find(|(f, _)| *f == fence) {
            Some(entry) => entry.1 += us,
            None => at.push((fence, us)),
        }
    }
}
```

**B5. Mismo archivo, la línea.** En `pub(super) fn line(frames: f64)`, buscar:
```rust
        joined = crate::two(s[JOINED] / frames),
        "sender"
    );
}
```
Reemplazar por:
```rust
        joined = crate::two(s[JOINED] / frames),
        "sender"
    );
    if crate::queuestats::level() != 0 {
        let [fence, value, lists, other]: [f64; 4] =
            std::array::from_fn(|i| STOOD[i].swap(0, Relaxed) as f64 / 1000.0 / frames);
        let mut at = std::mem::take(&mut *STOOD_AT.lock().unwrap_or_else(|e| e.into_inner()));
        at.sort_unstable_by_key(|&(_, us)| std::cmp::Reverse(us));
        let top: Vec<String> = at
            .iter()
            .take(3)
            .map(|&(f, us)| {
                format!(
                    "{f:#x} {:.2} ms ({})",
                    us as f64 / 1000.0 / frames,
                    if crate::fence::set_by_cpu(f) {
                        "the title sets it from the CPU"
                    } else {
                        "set behind a queue's work"
                    }
                )
            })
            .collect();
        tracing::info!(
            target: "stats",
            fence_ms = crate::two(fence),
            value_ms = crate::two(value),
            lists_ms = crate::two(lists),
            other_ms = crate::two(other),
            top = %top.join("; "),
            "lane_stood"
        );
    }
}
```

**B6. `crates/victory-gpu/src/fence.rs`.** Buscar:
```rust
pub(crate) extern "system" fn signal(this: This, value: u64) -> HRESULT {
    let _called = crate::timeline::span("a fence set");
    set(this, value);
```
Reemplazar por:
```rust
/// `VICTORY_QUEUE_STATS`: the fences the title has set from the CPU
/// (`ID3D12Fence::Signal`), for the line of what the submitting thread stood
/// at (`crate::queue`).
static CPU_SET: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Whether the title has set fence `this` from the CPU ([`CPU_SET`]).
pub(crate) fn set_by_cpu(this: usize) -> bool {
    CPU_SET
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&this)
}

pub(crate) extern "system" fn signal(this: This, value: u64) -> HRESULT {
    let _called = crate::timeline::span("a fence set");
    if crate::queuestats::level() != 0 {
        let mut set = CPU_SET.lock().unwrap_or_else(|e| e.into_inner());
        if !set.contains(&(this as usize)) {
            set.push(this as usize);
        }
    }
    set(this, value);
```
(`Mutex` ya está importado en `fence.rs`. En `behind.rs` ya están `Instant`, `Mutex`, `AtomicU64` y `Relaxed`.)

**Salida.** Una línea por segundo, después de `stats: sender`:
```
INFO stats: lane_stood fence_ms=… value_ms=… lists_ms=… other_ms=… top="0x… 3.10 ms (the title sets it from the CPU); …"
```
Son ms por frame que el lane estuvo parado por cada motivo: fence del título, valor en memoria, listas sin traducir u otro. Junto va el top 3 de fences y si el título los señala desde CPU (streaming, cargas) o los señala el trabajo de una cola.

### Verificación
- `./build.sh check` con 0 warnings (Parte B). La Parte A se compila con el paso mesa de `setup.sh` o con `meson install -C deps/mesa/build`, sin warnings nuevos.
- **Tests**: la Parte B no cambia el comportamiento. Los tests existentes de `queue/behind.rs` (impl `Work for T`, líneas ~1112–1170) siguen compilando gracias al método por defecto `ask_kind`. No hace falta un test nuevo; si se quiere uno, verificar que `Job::ask_kind(&Ask::Wait(5, 1)) == (0, 5)`. Corren solo bajo wine.
- **Corrida sugerida**, en Vice City y en la cinemática del arresto:
  ```
  RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1 VKD3D_QUEUE_PROFILE=/tmp/opencode/vkd3d-queue.json VKD3D_QUEUE_PROFILE_ABSOLUTE=1
  ```
  más el medidor `/tmp/opencode/why/run.sh`. Por segundo, cruzar:
  - `stats: second` (fps);
  - `um_stats` (`submit_ms`, `flush_ms`, `ioctl_ms`, `va_ops`);
  - `lane_stood`;
  - la región `overhead` del JSON de vkd3d;
  - la VRAM de la línea de 5 s.
- **Criterio de decisión:**

  | Resultado | Conclusión |
  |---|---|
  | `submit_ms` alto en los segundos lentos, con `flush_ms`/`va_ms` o `ioctl_ms` dominando | La pérdida está en el envío de RADV o del kernel: nuestro parche `um` o la validación de BOs |
  | `submit_ms` bajo, pero RGP sigue mostrando huecos con la llamada devuelta | Dependencias en el kernel (movimientos de TTM o tablas de páginas) u otro proceso en el anillo: hace falta otra herramienta (trazas del kernel con root) |
  | `lane_stood fence_ms` alto con fences "the title sets it from the CPU" | El lane espera al título (streaming o cargas), un problema de CPU/título y no de semáforos de GPU |

## Archivos de esta respuesta
- `analysis/calls.py`: agrupa QUEUE_EVENT_TIMINGS por llamada a `vkQueueSubmit2` y descompone los huecos. Se corre `python3 analysis/calls.py <qet.json> <familia>` sobre el JSON que genera `analysis/qet.py`.
- `analysis/{vc,slow,ref2}-calls.txt` (cola gráfica) y `analysis/*-calls-q1.txt` (cola de cómputo).
