# Qué llena `um_flush` y cómo sacarlo del frame

Solo lectura. Fuentes:
- VIctory en `.scratch/victory-xmem` (rama `sync-upstream`, `2f1556b`);
- el driver de estadísticas en `.scratch/mesa-stats` (= `patches/mesa.patch` + `radv-um-stats.diff`);
- la corrida `/tmp/game-run-stats1.log`, con `/tmp/opencode/stats1-joined.txt` y el medidor en `/tmp/opencode/why/` (perf + schedstat).

Etiquetas: **[medido]**, **[leído]**, **[inferido]**.

## Resumen

1. **Casi todas las operaciones VA del vaciado son páginas físicas de 64 KiB que el título acaba de mapear en una dirección nueva.** Vienen de `XMemMapPhysicalPages` / `CopyPageMappings` → `bind::apply` → `um::lazy::bind` → `um::map` → `buffer_alias_map`.
   - En la ventana lenta 20:04:35–45 hubo **84 mil operaciones VA frente a 80,8 mil páginas atadas** [medido]: una operación por página.
   - **No es re-mapeo de lo mismo**: RADV ya saltea lo que la GPU ya ve igual ("already there"), y ~86 % de los rangos escritos en esas ventanas son nuevos [medido].
   - **Es página a página por construcción**:
     - cada página de 64 KiB de un pool paginado es su **propio BO** de GEM (`radv_amdgpu_um_pool_create`, `radv_amdgpu_bo.c:1270–1299`), y una operación VA no puede abarcar dos BOs (`um_bo_va`, 758–769);
     - las tandas del título promedian **2,1 páginas** ("lazy page binding runs pages=558549 runs=262144") [medido].
   - Cada operación cuesta **~40–44 µs** en el kernel (`va_ms / va_ops`) [medido].
   - El vaciado corre en el hilo `vkd3d_queue`, dentro de `vkQueueSubmit2`, con `um->lock` tomado.
2. **La palanca más grande, y con antecedentes: volver a mapear "oculto" para la GPU lo que la GPU todavía no pidió.**
   - Hasta el commit `8aec563` (1 de diciembre, "non-hidden lazy mapping for hardware BVH64"), `lazy::bind` mapeaba con `HIDDEN` las páginas que nadie había pedido a la tarjeta, y las mostraba recién cuando algo las pedía (`want`/`reveal`). Ese commit lo quitó por el BVH64 por hardware, que en esta corrida está **apagado** (`VICTORY_BVH_HARDWARE=0`).
   - El propio contador de VIctory dice que **entre 32 % y 58 % de las páginas atadas en las ventanas lentas nunca fueron pedidas por la tarjeta** [medido, línea `lazy pages:`].
   - Estimación: **−30 a −45 % de `va_ops` y de `flush_ms`** en las caídas.
3. **`value_ms` del lane es sobre todo consecuencia.**
   - Son esperas del título sobre valores que escriben en memoria **nuestros propios envíos al terminar en la GPU**: el log cuenta ~21–23 por frame, tanto en segundos lentos como rápidos [medido].
   - Con la GPU atrasada por los envíos lentos, esos valores llegan tarde y el lane espera más. Esto amplifica el problema: el lane encola menos y la GPU se queda todavía más sin trabajo [inferido].
4. **De las alternativas de fondo (A–E):**
   - **No viables**: el mapeo estático (A) y los bloques de 2 MiB (B) chocan con el modelo de memoria del título (direcciones de GPU = direcciones de CPU, páginas físicas que se re-asignan a direcciones arbitrarias).
   - **(C) Un hilo que aplica las operaciones VA por delante**: viable en RADV y saca el costo del camino del envío. El trabajo total no baja.
   - **(D) `vkQueueBindSparse`**: termina en las mismas operaciones VA, con un rediseño enorme.
   - **Otras (E)**: mapear oculto (E1, la del punto 2), `AMDGPU_VM_DELAY_UPDATE` (E2) y un solo BO por pool (E3).
5. **Specs listos (sección 5)**, para probar primero:
   - **VIctory `VICTORY_LAZY_HIDDEN=1`**: unas pocas líneas, apagado por defecto.
   - **Driver aparte `RADV_UM_DELAY_VA=1`** en `.scratch/mesa-stats`, más un contador de cuánto espera el vaciado por `um->lock`.

---

## 1. ¿Qué genera los rangos sucios?

### 1.1 La cadena, de punta a punta [leído]

| Paso | Dónde | Qué hace |
|---|---|---|
| El título mapea páginas físicas | `victory-hle/src/modules/xmem.rs:982–1035` `XMemMapPhysicalPages` (y `…Scatter`, 1039–1102) | Arma `Op{at, slice}` por página de 64 KiB (`PAGE`, 520) y llama a `bind::apply` |
| Copias de mapeo que pide la GPU (`CopyPageMappingsBatchX`) | `xmem.rs:1110–1164` `plan_aliases`, ejecutado como `Job::Map` en el lane | Mismo `bind::apply`, en grupos de 64 (`GROUP`, 1167) |
| Agrupar | `xmem/bind.rs:85–107` `apply` / `run` | Junta páginas consecutivas del mismo `section` con índice consecutivo; un desmapeo llama a `lazy::unbind` y un mapeo a `lazy::bind(id, offset, len, base)` |
| Tabla de páginas perezosa | `victory-gpu/src/um/lazy.rs:463–557` `bind` | Por tramo homogéneo: `super::map(id, from, n*K64, base, protection)` con `protection = READ_WRITE` si la CPU ya tocó la página y 0 si no. **Desde `8aec563`, nunca `HIDDEN`** (línea 496). |
| Vista en el `um` | `um.rs:1386–1439` `map` → `Um::show_as` (1105–1130) | `vkMapMemory2` con `VkMemoryAliasInfoRADV` → RADV `buffer_alias_map` |
| RADV | `radv_amdgpu_bo.c:1441–` `radv_amdgpu_winsys_bo_alias_map` | Con `um->keep` (siempre, 438): el alias es `card = !(keep && HIDDEN) \|\| plain_covers`, o sea **visible para la tarjeta**. Se anota el rango con `radv_amdgpu_um_dirty` (914–938) |
| Envío | `radv_amdgpu_cs.c` → `radv_amdgpu_um_flush` (1163–1184) → `flush_locked` (1136–1160: ordena y une) → `flush_range` (1101–1133) → `sync_range` (1041–1074) → `um_show` (981–1019) | Si el árbol `shown` ya tiene ese BO y offset → "already there", no hace nada. Si no → `um_mirrors_update` (880–911): arena + espejos de ese trozo de 2 GiB (exclusivos: uno u otro, 1751–1792) → `um_write` → `um_bo_va` → **una operación `AMDGPU_VA_OP_REPLACE` por página de 64 KiB** en pools paginados (758–769) |

Otras fuentes, menores en las caídas:
- `back()` (`xmem.rs:247–272`): una sola operación por pool nuevo al comprometer memoria gráfica sin base fija.
- `reveal` (`lazy.rs:147–168` → `um.reveal` → `radv_amdgpu_um_reveal` 1087–1098).
- La creación de espejos.

Lo que **no** genera operaciones VA:
- El *hook* de commits del título (`fn_4c030` / `__XMemAllocationHooks__`) compromete dentro de reservas propias: `XMemVirtualAlloc` con base → `lazy::eager` (`xmem.rs:206–208`), solo del lado de la CPU.
- Los desmapeos en modo `keep` se dejan como estaban (`alias_unmap`, `counts[2]`, "unmaps left as they were").
- `VICTORY_RESERVE_RELEASE` es espacio de VRAM para render targets (README:186).
- `VICTORY_PAGES` / `VICTORY_SPLIT` mueven páginas entre VRAM y GTT (`pool_place`, `SET_PLACEMENT` + `kick`). Eso cuesta en el ioctl CS (movimientos del kernel), no en operaciones VA.

### 1.2 Lo medido

| Ventana (líneas cada 10 s) | Páginas atadas | Ya pedidas por la tarjeta ("at once") | No pedidas ("not") | Pedidas después ("later") | Ahorro posible con HIDDEN ((not − later) / atadas) |
|---|---:|---:|---:|---:|---:|
| 20:02:33–43 | 59.418 | 4.845 | 54.573 | 35.314 | 32 % |
| 20:02:43–53 | 58.484 | 29.168 | 29.316 | 3.435 | 44 % |
| 20:04:14–24 | 40.411 | 16.853 | 23.558 | 9 | 58 % |
| 20:04:24–34 | 35.754 | 23.387 | 12.367 | 0 | 35 % |
| 20:04:34–45 | 80.820 | 47.615 | 33.205 | 0 | 41 % |
| 20:04:45–55 | 48.481 | 26.323 | 22.158 | 0 | 46 % |

Fuente: líneas `victory_gpu::um: lazy pages: … since the start X at once, Y not, Z of those when first read; … mappings …`, en diferencias.

- **Una operación VA por página atada.** 20:04:35–45: `va_ops` suma ≈ 84 mil (2.696 + 11.245 + 9.960 + 12.307 + 4.870 + 6.494 + 5.186 + 11.109 + 9.131 + 10.984) contra 80,8 mil páginas atadas.
- **Promedio de bytes por operación**: `va_mb / va_ops` da ~88 KB en los segundos lentos (117 KB a las 20:02:44, con los `back()` de pools enteros). Coincide con 64 KiB por página más algunas operaciones grandes de pools no paginados.
- **No es re-mapeo de lo mismo.** La línea de RADV ("ranges written / already there") en 20:04:2x–3x da +46.840 escritos contra +7.329 "already there": ~86 % nuevo. `bind` cuenta `replacements=0`: el título no reemplaza una dirección mapeada sin desmapearla antes. El patrón es desmapear (que en modo `keep` no cuesta) y mapear **otra** página física: rotación real del streaming (530 a 561 mil mapeos y 390 a 431 mil desmapeos acumulados).
- **El costo está en el kernel.**
  - perf (solo espacio de usuario, sin pilas: el medidor no usa `-g`) ve al hilo `vkd3d_queue` con apenas 26 ms/s de CPU de usuario en las caídas, frente a `flush_ms` de 343 ms/s.
  - schedstat muestra a ese hilo con **90–108 ms/s corriendo** y el resto dormido: `futex_wait` ~60 % (que incluye esperar `um->lock`, un `simple_mtx`) y `dma_fence_default_wait` 13–20 %.
  - O sea: el tiempo del vaciado es ioctl de VA (CPU del kernel y esperas a fences) más espera de locks [medido + inferido].
- **El lock `um->lock` se toma durante todo el vaciado** (`um_flush`, 1170–1183). Bloquea a quien mapea mientras tanto: lane (`Job::Map`), hilos del título en `XMemMapPhysicalPages` y fallos de página perezosos (`materialize` → `show_as`).
  - Los `title-main` en `futex_wait` suben de 2,1 a 3,0 hilos en promedio en las caídas [medido], un efecto chico pero presente.
  - `lock_ms ~0` de `um_stats` mide `bo_lock`, no `um->lock`: el spec agrega ese contador.

## 2. ¿Qué es `value_ms` del lane?

- Es el tiempo que el lane está parado con la primera entrada de alguna cola esperando un valor en memoria (`Job::Value`, `queue/behind.rs:515–516`, `Ask::Value` → `value_met`).
- **Esos valores los escriben nuestros envíos al terminar**: la línea `submissions sent ahead per frame … N waits for memory values met by a flight's bottom-of-pipe write` da 21,1 / 22,4 / 23,4 por frame en 20:02:44–46 y 20,0 / 19,8 en 20:03:20–22 [medido]. **La cantidad no cambia; lo que cambia es cuánto se espera**: `value_ms` pasa de 2,8 a 12,5 ms/frame.
- Correlaciones (157 segundos con ≥ 800 draws):

  | Variable | r con `value_ms` |
  |---|---|
  | `texture_mb` | 0,81 |
  | `va_ms` | 0,72 |
  | `flush_ms` | 0,67 |

  `value_ms` contra `frame_ms`: 0,82. Con un segundo de desfase la correlación es la misma en los dos sentidos (0,64/0,65): no hay orden temporal que la separe.
- **Conclusión [inferido]: es mayormente consecuencia.**
  1. El envío tarda (vaciado) y la GPU arranca tarde.
  2. El valor de fin de trabajo llega tarde y el lane se para.
  3. Hay menos trabajo encolado y la GPU espera más.
  
  Es un lazo de amplificación. Parte puede deberse a más trabajo de GPU por frame (draws +0,58). **Para decidirlo**: aplicado E1 o E2, si `flush_ms` baja y `value_ms` baja en proporción, era consecuencia.

## 3. Arreglos, ordenados por beneficio/riesgo

| # | Arreglo | Dónde | Beneficio esperado | Riesgo | Contador que debería moverse |
|---|---|---|---|---|---|
| **E1** | **Mapear oculto lo que la tarjeta no pidió** (`VICTORY_LAZY_HIDDEN=1`), como antes de `8aec563` | VIctory `um/lazy.rs` (`bind`, `make`) | **−30 a −45 % de `va_ops`/`va_ms`/`flush_ms`** en las caídas (tabla 1.2) | Medio-bajo: una lectura de la GPU por una dirección que nadie anunció con `want` ve ceros (el BO cero), como pasaba con el BVH64 por hardware. Por eso se exige `VICTORY_BVH_HARDWARE=0`. Era el comportamiento por defecto antes. | `va_ops`, `va_mb`, `flush_ms` ↓; RADV "maps not shown" ↑ (hoy 1); `lazy pages: … N of the mapped shown to the card` ↓; advertencias `could not be shown to it` = 0 |
| **E2** | **`AMDGPU_VM_DELAY_UPDATE` en las operaciones VA del `um`** (`RADV_UM_DELAY_VA=1`) | `.scratch/mesa-stats` `radv_amdgpu_bo.c` | El ioctl de VA solo anota el mapeo; el kernel actualiza las tablas de páginas en el próximo CS (`amdgpu_cs_vm_handling`: `amdgpu_vm_handle_moved` para BOs `VM_ALWAYS_VALID`, `clear_freed`, y el job espera `vm->last_update`). Ahorra el trabajo y las esperas por operación (hoy ~44 µs) **pero mueve parte al ioctl CS**. Ganancia incierta. | Bajo en corrección: el kernel aplica antes del CS siguiente, y entre medio nadie lee por la GPU. A verificar en este kernel (7.3 cachyos): que no aparezcan fallos de página de la GPU. | `va_ms / va_ops` (µs por operación) ↓; `flush_ms` ↓; `ioctl_ms` ↑ algo; `submit_max_ms` ↓ si hay ganancia neta |
| **C** | **Hilo propio que vacía apenas se mapea**; el envío espera solo hasta "todo lo sucio antes de mí, aplicado" | RADV `radv_amdgpu_bo.c` (`um_dirty`, `um_flush`) | Saca el costo del envío en la medida en que el mapeo ocurra antes que el envío; el trabajo total no baja | Medio: concurrencia con `um->lock`, orden de las operaciones, generación por envío | `flush_ms` (envío) ↓; nuevo `flush_wait_ms` = lo que el envío espera al hilo |
| **E3** | Un solo BO por pool en vez de un BO por página | RADV `um_pool_create`, `um_bo_va`, `pool_place` | Junta tandas consecutivas (2,1 páginas en promedio → ≤ ~2× menos operaciones) y achica la lista de BOs por CS | Alto: se pierde la colocación VRAM/GTT por página (`VICTORY_PAGES`) | `va_ops` ↓ ≤ 2×; `bo_list_max` ↓ |
| B | Bloques de 2 MiB | — | No aplica a las ataduras (ver 4B) | — | — |
| A, D | Mapeo estático / bind sparse | — | Ver sección 4 | — | — |

**Orden de prueba sugerido**: E1 (VIctory, solo un switch) y E2 (driver aparte) por separado y juntos, en las mismas escenas. Si después de E1+E2 `flush_ms` en las caídas sigue en más de ~100 ms/s, diseñar C.

**Invariante que hay que cuidar en todos**: *una página que la GPU lee tiene que estar mapeada en la vista de la GPU (arena o espejo de su trozo) antes del CS que la lee, en el mismo VM*.
- **E1**: lo garantizan las llamadas a `lazy::want` y `want_onward`, hechas al grabar o traducir lo que la GPU va a leer:

  | Archivo | Líneas | Qué la llama |
  |---|---|---|
  | `records.rs` | 347, 727 | vistas y descriptores |
  | `draw.rs` | 2731, 3062 | raíces y tablas |
  | `shadow.rs` | 1622, 1625 | copias |
  | `host.rs` | 2461, 6135, 6153 | |
  | `memory.rs` | 521, 545 | |
  | `um.rs` | 377, 389 | |

  El revelado queda sucio y se vacía en el envío siguiente, que va después de la grabación.
- **E2**: lo garantiza el kernel en el CS.
- **C**: lo garantiza esperar la generación.

## 4. Alternativas de fondo

### (A) Mapeo estático de toda la memoria del título
- **Qué sería**: mapear una vez, al arrancar, toda la vista de GPU del espacio del título sobre los pools existentes, y que commits/decommits solo toquen la CPU.
- **Por qué hoy no es así [leído + medido]:**
  1. **Direcciones de GPU = direcciones de CPU.** Los shaders del título usan las mismas direcciones que su CPU (`um.rs` `gpu_at`; arena y espejos por trozo de 2 GiB). La vista de la GPU tiene que mostrar en cada dirección **la página física que el título puso ahí ahora**.
  2. **Espacio contra memoria.** El espacio del título es 4 MiB–128 GiB (`um.rs:20–21`, `SPACE = (CELL, 1 << 37)`) y la memoria física es ~7,8 GB en 29 pools ("7172 MB in RAM, 673 MB in VRAM in 29 pools") [medido]. No hay una asignación fija dirección → página: el título **re-asigna páginas físicas a direcciones arbitrarias** (texturas que entran y salen por streaming, recursos con tiles, desfragmentación). Son 264 mil mapeos y 97 mil desmapeos en 3 minutos.
  3. **Aliasing.** La misma página física aparece en varias direcciones: la vista del pool y las direcciones del heap con tiles a donde `CopyPageMappings` la copia. El log dice "29 pools **shown at 51.923 places**".
  4. **Páginas liberadas y reutilizadas**: la misma dirección pasa a mostrar otra página física.
- **Lo que sí es estático hoy**: la memoria comprometida "normal" (`back()`, una operación por pool) y los commits del *hook*, que son solo de CPU (`eager`). **No son la fuente del costo**: las caídas son ataduras de páginas físicas (1.2).
- **Variante posible**: precargar la vista de GPU de **todas** las direcciones donde *alguna vez* hubo una página (no ayuda: la página cambia) o de las vistas de pool (sí son estables, pero ya se muestran una vez).
- **Viabilidad para el costo medido: nula.** Qué habría que medir para descartarlo del todo: la fracción de `va_ops` que vienen de `back()` y de la creación de espejos contra `bind`. Se puede agregar un contador por origen en `um.rs` (`map` con `pool.paged` o no). La estimación por la tabla es ≥ 95 % `bind`.

### (B) Granularidad de 2 MiB (o el fragmento de amdgpu)
- **Qué sería**: mapear bloques de 2 MiB aunque el título comprometa de a 64 KiB.
- **Por qué no sirve para las ataduras**:
  - Una operación VA mapea un rango **contiguo de un mismo BO**. Las 32 ranuras de 64 KiB de un bloque de 2 MiB de direcciones las llena el título con páginas físicas distintas, de pools distintos y en cualquier orden.
  - Las tandas que ve `bind` promedian 2,1 páginas consecutivas [medido]. "Mapear de más" no tiene qué mapear: el contenido de cada ranura es otra página.
  - Para la memoria comprometida "normal" ya se hace en una sola operación (BO no paginado, rango entero).
- **Variante que sí cambia algo (E3)**: BO de pool más grande (grano de 2 MiB). Solo junta tandas consecutivas del mismo pool, a lo sumo ~2× menos operaciones. Como contra, pierde la colocación VRAM/GTT por página de 64 KiB (`VICTORY_PAGES`) y la desfragmentación fina.
- **Qué medir antes**: el histograma de largo de tandas de `bind::run` (hoy solo el promedio: pages/runs). Contador nuevo en `xmem/bind.rs:68–81`: tandas de 1, 2–3, 4–15 y ≥ 16 páginas.

### (C) Aplicar las operaciones VA fuera del envío, por delante
- **Qué cambia (RADV, `radv_amdgpu_bo.c`):**
  1. Un hilo vaciador por `um`. `radv_amdgpu_um_dirty` incrementa una generación (`um->dirty_gen++`) y despierta al hilo.
  2. El hilo toma `um->lock`, saca la lista sucia, la ordena y une (como `flush_locked`) y aplica. Recién entonces publica `um->flushed_gen = gen`.
  3. `radv_amdgpu_um_flush` (en el envío) ya no vacía: lee `target = um->dirty_gen` y espera con una condvar a que `flushed_gen ≥ target`.
- **Invariante**: todo rango marcado antes de que un envío empiece está aplicado antes de su ioctl CS. Las operaciones de un mismo rango se aplican en orden porque hay un único hilo y una lista FIFO.
- **El problema real**: `sync_range` y `um_show` consultan y modifican los árboles `aliases`/`shown` bajo `um->lock`. Si el hilo sostiene el lock durante los ioctls (como hoy el envío), bloquea a quienes mapean. Hay que planificar las operaciones bajo el lock (lista de `(handle, offset, va, size)` y actualización de `shown`) y **hacer los ioctls sin el lock**. Eso requiere que un mapeo posterior del mismo rango espere a que se aplique la operación previa o la reemplace; con un solo hilo en FIFO es correcto.
- **Beneficio**: solapa con el tiempo entre que el lane mapea (`Job::Map`, o hilos del título) y que vkd3d envía. **Si una ráfaga cuesta 25–69 ms, el envío igual espera el resto.** No baja el trabajo, lo saca del camino crítico mientras el hilo le gane al envío.
- **Qué medir para decidir**: `flush_wait_ms` (lo que el envío espera al hilo) contra el `flush_ms` actual. Antes, con un contador barato: el tiempo entre `um_dirty` y el `um_flush` que lo vacía (un sello de tiempo por lote en `um_dirty`). Si es mayor que el costo del lote, C lo oculta del todo.

### (D) `vkQueueBindSparse` en una cola aparte
- **Qué es en RADV**: el bind sparse termina en `ws->buffer_virtual_bind` → las mismas operaciones VA del kernel, en el hilo de la cola que lo procesa.
- **Para usarlo**:
  - la memoria del título tendría que ser un `VkBuffer`/heap sparse de 128 GiB con BOs de 64 KiB por página (lo que el `um` ya hace a mano);
  - los envíos que leen tendrían que esperar un semáforo de la cola de bind;
  - vkd3d (`UpdateTileMappings`) ya hace eso para los recursos con tiles de D3D12, con el mismo costo por página.
- **Beneficio**: el mismo que C (asincronía). El costo por operación no cambia.
- **Riesgo**: rediseño grande del `um`, más sincronización entre colas.
- **No recomendado frente a C.**

### (E) Otras
- **E1 (HIDDEN)** y **E2 (DELAY_UPDATE)**: arriba, con spec en la sección 5.
- **E3 (un BO por pool)**: arriba.
- **E4: menos destinos por rango.** Hoy cada rango va a uno solo (arena o espejo del trozo, exclusivos: `mirror_create` 1751–1792). No hay duplicación que sacar [leído].
- **E5: no mostrar la vista del pool cuando solo la usa la CPU.** El título escribe por la vista del pool y la GPU lee por la dirección con tiles. E1 lo cubre solo: la vista del pool no se pide con `want` si nada de la GPU la lee.
- **E6: menos vaciados.** Hoy el vaciado se hace en el primer envío de **cualquier** cola después de mapear (`subm/s` ~800 en las caídas: gráfica, cómputo, "uploads ahead", kick). Agruparlo no reduce operaciones: las une `flush_locked` y el árbol `shown`. **Sin beneficio.**

## 5. Specs para aplicar primero

### 5.1 VIctory: `VICTORY_LAZY_HIDDEN=1` (repo `.scratch/victory-xmem`, rama `sync-upstream`, `2f1556b`; apagado por defecto)

**Archivo `crates/victory-gpu/src/um/lazy.rs`.**

(1) Buscar:
```rust
fn wanted(page: usize) -> bool {
    WANT[page / 64].load(Ordering::Acquire) & 1 << (page % 64) != 0
}
```
Reemplazar por:
```rust
fn wanted(page: usize) -> bool {
    WANT[page / 64].load(Ordering::Acquire) & 1 << (page % 64) != 0
}

/// `VICTORY_LAZY_HIDDEN=1`, with `VICTORY_BVH_HARDWARE=0`: a page bound
/// lazily that nothing asked the card to read yet is mapped hidden from the
/// card, and shown when something asks ([`want`], [`reveal`]), as before
/// 8aec563. That commit showed every page at once because the nodes of a
/// hardware BVH64 hold addresses the asking never sees; with the hardware
/// BVH off nothing reads that way. Every page shown is an address-mapping
/// call of some 40 us in the thread that submits (run stats1: one per page
/// bound, 8,000 to 12,000 a second in the drops), and a third to a half of
/// the pages bound then were never asked for.
fn hidden_until_wanted() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let asked = crate::switch::on("VICTORY_LAZY_HIDDEN");
        let bvh_off = std::env::var_os("VICTORY_BVH_HARDWARE").is_some_and(|v| v == "0");
        if asked {
            tracing::info!(
                on = bvh_off,
                "lazy pages: pages the card has not asked for are bound hidden from it (VICTORY_LAZY_HIDDEN; only with VICTORY_BVH_HARDWARE=0)"
            );
        }
        asked && bvh_off
    })
}
```

(2) En `pub fn bind`, buscar:
```rust
        let protection = if touched { READ_WRITE } else { 0 };
```
Reemplazar por:
```rust
        let protection = if touched { READ_WRITE } else { 0 }
            | if seen || !hidden_until_wanted() { 0 } else { HIDDEN };
```

(3) En `fn make`, buscar:
```rust
    let protection = READ_WRITE;
```
Reemplazar por:
```rust
    let protection = READ_WRITE
        | if entry & SEEN == 0 && hidden_until_wanted() {
            HIDDEN
        } else {
            0
        };
```
`HIDDEN` ya se usa en este archivo (`probe_card`, línea 127; llega por `use super::*`). La prueba de arranque `probe_card` verifica que el driver oculte y revele. En esta corrida pasó: "lazy pages: the card is shown a mapping of the title's when something it runs reads the memory by address".

**`README.md`**: buscar la fila que empieza con
```
| `VICTORY_SPLIT=1` | With page moving:
```
e insertar debajo:
```
| `VICTORY_LAZY_HIDDEN=1` | With `VICTORY_BVH_HARDWARE=0`: pages the title maps that nothing has asked the card to read yet are mapped hidden from the card and shown when something asks, as before 8aec563; fewer address mappings in the submitting thread when the title streams (off by default) |
```

**Verificación**: `./build.sh check` con 0 warnings. No hay test unitario razonable: depende del driver; la cobertura la da `probe_card`.

**Qué mirar en el juego** (con `RADV_UM_STATS=1`):
- `um_stats va_ops`, `va_mb` y `flush_ms` bajan en las caídas.
- La línea de RADV "**maps not shown**" sube (hoy 1) y "of them shown when read" crece.
- `lazy pages: … N of the mapped shown to the card` baja.
- **No aparece** `lazy pages: a page the card is to read could not be shown to it`.
- **No hay** texturas negras ni geometría faltante. Revisar el arresto, Vice City y el menú.

### 5.2 Driver aparte (`.scratch/mesa-stats`): `RADV_UM_DELAY_VA=1` y espera de `um->lock` en el vaciado

Árbol `.scratch/mesa-stats`, que ya tiene `radv-um-stats.diff`.
- **Política de Mesa (`AGENTS.md` del árbol):** sin comentarios generados en el código; si se commitea, con el trailer `Generated-by: LLM` o `Assisted-by: LLM`; nada se publica upstream.
- **Compilar**: `meson install -C .scratch/mesa-stats/build`, con el mismo build-id que ya usan.

**`src/amd/vulkan/winsys/amdgpu/radv_amdgpu_bo.h`.** Buscar:
```c
   RADV_AMDGPU_UM_STAT_BO_LIST_MAX,
   RADV_AMDGPU_UM_STAT_LAST_PRINT,
```
Reemplazar por:
```c
   RADV_AMDGPU_UM_STAT_BO_LIST_MAX,
   RADV_AMDGPU_UM_STAT_FLUSH_WAIT_NS,
   RADV_AMDGPU_UM_STAT_FLUSH_WAIT_MAX_NS,
   RADV_AMDGPU_UM_STAT_DELAYED_OPS,
   RADV_AMDGPU_UM_STAT_LAST_PRINT,
```

**`src/amd/vulkan/winsys/amdgpu/radv_amdgpu_bo.c`.**

(a) La línea de estadísticas. Buscar:
```c
           " va_ops=%" PRIu64 " va_ms=%.2f va_mb=%.1f bo_list_max=%" PRIu64 "\n",
```
Reemplazar por:
```c
           " va_ops=%" PRIu64 " va_ms=%.2f va_mb=%.1f bo_list_max=%" PRIu64
           " flush_wait_ms=%.2f flush_wait_max_ms=%.2f delayed=%" PRIu64 "\n",
```
y buscar:
```c
           s[RADV_AMDGPU_UM_STAT_VA_BYTES] / 1048576.0, s[RADV_AMDGPU_UM_STAT_BO_LIST_MAX]);
}
```
Reemplazar por:
```c
           s[RADV_AMDGPU_UM_STAT_VA_BYTES] / 1048576.0, s[RADV_AMDGPU_UM_STAT_BO_LIST_MAX],
           s[RADV_AMDGPU_UM_STAT_FLUSH_WAIT_NS] / 1e6, s[RADV_AMDGPU_UM_STAT_FLUSH_WAIT_MAX_NS] / 1e6,
           s[RADV_AMDGPU_UM_STAT_DELAYED_OPS]);
}

static uint64_t
radv_amdgpu_um_va_delay(void)
{
   static int on = -1;
   if (on < 0) {
      const char *v = getenv("RADV_UM_DELAY_VA");
      on = v && !strcmp(v, "1");
   }
   return on > 0 ? AMDGPU_VM_DELAY_UPDATE : 0;
}
```

(b) Que `radv_amdgpu_bo_va_op` respete el flag aunque haya `bo_handle` (hoy `flags` se pisa en ese caso). Buscar:
```c
      if (!(bo_flags & RADEON_FLAG_READ_ONLY))
         flags |= AMDGPU_VM_PAGE_WRITEABLE;
   }

   size = align64(size, getpagesize());
```
Reemplazar por:
```c
      if (!(bo_flags & RADEON_FLAG_READ_ONLY))
         flags |= AMDGPU_VM_PAGE_WRITEABLE;
   }

   flags |= internal_flags & AMDGPU_VM_DELAY_UPDATE;

   size = align64(size, getpagesize());
```
y, en el bloque de estadísticas del mismo archivo, buscar:
```c
         radv_amdgpu_um_stats_add(RADV_AMDGPU_UM_STAT_VA_OPS, 1);
```
Reemplazar por:
```c
         radv_amdgpu_um_stats_add(RADV_AMDGPU_UM_STAT_VA_OPS, 1);
         if (flags & AMDGPU_VM_DELAY_UPDATE)
            radv_amdgpu_um_stats_add(RADV_AMDGPU_UM_STAT_DELAYED_OPS, 1);
```

(c) Las operaciones del `um` piden el retraso.

En `radv_amdgpu_um_mirror_zero`, buscar:
```c
      int r = radv_amdgpu_bo_va_op(ws, zero_handle, within, chunk, base_va + offset, RADEON_FLAG_READ_ONLY,
                                   0, ops);
```
Reemplazar por:
```c
      int r = radv_amdgpu_bo_va_op(ws, zero_handle, within, chunk, base_va + offset, RADEON_FLAG_READ_ONLY,
                                   ops == AMDGPU_VA_OP_REPLACE ? radv_amdgpu_um_va_delay() : 0, ops);
```

En `radv_amdgpu_um_bo_va`, buscar:
```c
      return radv_amdgpu_bo_va_op(ws, bo->bo_handle, bo_offset, size, va, bo->flags & RADEON_FLAG_GL2_BYPASS, 0,
                                  AMDGPU_VA_OP_REPLACE);
```
Reemplazar por:
```c
      return radv_amdgpu_bo_va_op(ws, bo->bo_handle, bo_offset, size, va, bo->flags & RADEON_FLAG_GL2_BYPASS,
                                  radv_amdgpu_um_va_delay(), AMDGPU_VA_OP_REPLACE);
```
y buscar:
```c
      int r = radv_amdgpu_bo_va_op(ws, bo->um_page_handles[page], within, n, va + done, 0, 0, AMDGPU_VA_OP_REPLACE);
```
Reemplazar por:
```c
      int r = radv_amdgpu_bo_va_op(ws, bo->um_page_handles[page], within, n, va + done, 0, radv_amdgpu_um_va_delay(),
                                   AMDGPU_VA_OP_REPLACE);
```
Las operaciones `MAP` y `CLEAR` de la creación de arena y espejos, de `um_blank` (solo con auditoría) y de `kick` quedan sin cambio.

(d) Cuánto espera el vaciado por `um->lock`. En `radv_amdgpu_um_flush`, buscar:
```c
   simple_mtx_lock(&um->lock);
   radv_amdgpu_um_flush_locked(ws, um);
```
Reemplazar por:
```c
   const int64_t wait_start = radv_amdgpu_um_stats_on() ? os_time_get_nano() : 0;
   simple_mtx_lock(&um->lock);
   if (wait_start)
      radv_amdgpu_um_stats_time(RADV_AMDGPU_UM_STAT_FLUSH_WAIT_NS, RADV_AMDGPU_UM_STAT_FLUSH_WAIT_MAX_NS, wait_start);
   radv_amdgpu_um_flush_locked(ws, um);
```
(`AMDGPU_VM_DELAY_UPDATE` viene de `drm-uapi/amdgpu_drm.h`, que este archivo ya incluye.)

**Corrección de E2 [leído, del kernel amdgpu]:**
- Con el flag, `amdgpu_gem_va_ioctl` no llama a `amdgpu_gem_va_update_vm`.
- El mapeo de un BO `VM_ALWAYS_VALID` (los pools del `um`: `AMDGPU_GEM_CREATE_VM_ALWAYS_VALID`, `radv_amdgpu_bo.c:1279`) queda en la lista `moved` del VM, y lo reemplazado en `freed`.
- El siguiente CS de ese VM procesa ambas (`amdgpu_vm_handle_moved` y `amdgpu_vm_clear_freed`, dentro de `amdgpu_cs_vm_handling`), y su job espera `vm->last_update`.
- Toda lectura de la GPU pasa por un CS, también el `kick` del `um` (mismo fd, mismo VM).
- **A verificar en el kernel 7.3 de esta máquina**: que no haya fallos de página de la GPU (`journalctl -k | grep -i "amdgpu.*fault"` si el usuario puede leerlo) ni corrupción visual.

**Qué mirar** (`RADV_UM_STATS=1 RADV_UM_DELAY_VA=1`):
- `delayed` ≈ `va_ops` (confirma que se aplica);
- **`va_ms / va_ops` baja** de ~40 µs;
- `flush_ms` y `submit_max_ms` bajan; `ioctl_ms` sube, y la ganancia neta es lo que hay que medir;
- `flush_wait_ms` dice cuánto del vaciado era esperar a otros que tenían `um->lock`. Esto vale también sin `RADV_UM_DELAY_VA`.

### 5.3 Matriz de corridas para decidir
Misma escena (arresto + Vice City), con el medidor y `RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1`:

| Corrida | `VICTORY_LAZY_HIDDEN` | `RADV_UM_DELAY_VA` |
|---|---|---|
| 1 (base, ya existe: stats1) | — | — |
| 2 | 1 | — |
| 3 | — | 1 |
| 4 | 1 | 1 |

Comparar en los segundos con < 20 fps y ≥ 800 draws: `va_ops`, `va_ms`, `flush_ms`, `flush_wait_ms`, `submit_max_ms`, `ioctl_ms`, `lane_stood value_ms` y fps.

Criterio:
- **E1 sirve** si `va_ops` baja ≥ 30 % y no hay artefactos.
- **E2 sirve** si `va_ms + ioctl_ms` por segundo baja.
- Si con ambos el vaciado sigue en más de ~100 ms/s en las caídas, pasar a diseñar **C**.

## Archivos
- `/tmp/opencode/sem/perf2.txt`: perf de esta corrida en texto, solo espacio de usuario y sin pilas.
- Los números de 1.2 salen de las líneas `lazy pages:` y `radv/amdgpu: unified memory on the card:` de `/tmp/game-run-stats1.log`, y de `stats1-joined.txt`.
