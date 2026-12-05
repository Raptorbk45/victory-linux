# `Job::Map` en el lane: qué es, dónde se va el tiempo y cómo sacarlo

Solo lectura. Corrida `engines`:
- log `/tmp/game-run-engines.log`;
- medidor `/tmp/opencode/why/` (sched.txt con líneas `G`, perf.data);
- configuración por defecto: SPLIT=1, PAGES=1, **sin HIDDEN y sin DELAY**, `um_delayed=0`.

Código: `.scratch/victory-xmem` (`554bc30`), `.scratch/mesa-stats` y `deps/vkd3d` (vkd3d-proton del árbol).

Etiquetas: **[medido]**, **[leído]**, **[inferido]**.

Método:
- Segundos con ≥ 800 draws. **Pesados**: `texture_mb > 10` (n = 19); **livianos**: `< 3` (n = 93).
- El lane es `victory-submit` (tid 1236000) y la cola de vkd3d `vkd3d_queue` (tid 1235831).
- `perf.txt` del directorio del medidor era viejo (14:36, otra corrida). Regeneré el texto de perf en `/tmp/opencode/tex/eng/perf.txt`; con el viejo, `analyze.perf_stream` lee otra corrida.
- Scripts: `/tmp/opencode/tex/{sec,tidf2,wch2}.py`.

## Resumen

1. **`Job::Map` casi no es trabajo: es esperar a que vkd3d se ponga al día.**
   - Cada `CopyPageMappingsBatchX` del título se convierte en un `Job::Map` que primero llama a `Host::queue_drained`. Ese llama a `LockCommandQueue` de la interop de vkd3d, que **encola una tarea DRAIN y espera con `pthread_cond_wait` a que el hilo `vkd3d_queue` termine de enviar todo lo anterior**.
   - Recién después aplica las páginas.
   - **Ese "todo lo anterior" incluye el vaciado de mapeos de RADV (`um_flush`)** dentro de cada `vkQueueSubmit2`. En los segundos pesados son ~490 operaciones VA por frame (~37 µs cada una).
2. **Evidencia [medido]:**
   - Por frame, `worked_map` es 16,7 ms y `um flush` es 16,4 ms en los pesados (3,1 y 1,5 en los livianos). La regresión da `map ≈ 0,86·flush + 2,0` (r = 0,86; con `va_ms`, r = 0,90).
   - Hay 2,7 `Job::Map` por frame en los pesados y 0,8 en los livianos, todos en la cola copy: ~6 ms y ~3,8 ms por Map.
   - La CPU de usuario del lane que tiene que ver con mapear (`bind::apply`, `title_memory_view`, `um_tree_first`, ioctl, libdrm) suma **~0,5 ms/frame**. El lane pasa **29 ms/frame en `futex_wait`** (15,5 en los livianos).
   - **Es espera (drain), no CPU ni `um->lock`.** `flush_wait` es 2,4 ms/frame, y lo sufre el vaciado, no el Map.
3. **El orden importa solo para lo que la GPU ve.**
   - Si los mapeos se marcaran en RADV mientras quedan envíos anteriores sin pasar por `vkQueueSubmit2`, el primero de ellos vaciaría el mapeo nuevo y **trabajo anterior vería páginas nuevas**. El drain existe por eso.
   - **(b) No sirve**: hay una sola cola de host para todas las colas del título.
   - **(c) Tampoco**: un segundo drain seguido ya es barato.
   - **(d) No**: los árboles de RADV no aparecen en perf (< 0,1 ms/frame).
   - **(a) No ayuda**: el plan ya se arma en el hilo del título.
   - Lo que sí sirve es **no hacer el drain cuando el Map no cambia nada de lo que la GPU ve**: con `VICTORY_LAZY_HIDDEN=1`, una página que nadie pidió se ata oculta, y un desmapeo en modo `keep` no toca la GPU. También sirve **abaratar lo que el drain espera**: HIDDEN y DELAY ya existen y en la corrida both bajaron el vaciado de 16 a ~2,6 ms/frame en los pesados.
4. **`value_ms` es mayormente consecuencia de esa misma cola atrasada.**
   - El reloj de VIctory cuenta "ocupado" desde que **nosotros** enviamos hasta que llega la señal: 46,7 ms/frame en los pesados.
   - fdinfo dice que la GPU ejecuta 32,4. La diferencia, **14,3 ms/frame** (2,4 en los livianos), es trabajo nuestro que todavía no corre: atrás del vaciado en `vkd3d_queue` o esperando en el kernel.
   - La parte propia son +9 ms de GPU real por más draws (+59 %), con un costo por draw parecido: 7,3 contra 8,4 µs.
5. **Spec (§4)**, en VIctory y apagado por defecto: `VICTORY_MAP_DRAIN_CARD=1` hace el drain solo si el Map muestra algo a la tarjeta. Además, un contador por Map (con drain o sin drain, ms de drain y de aplicación, páginas y páginas mostradas a la tarjeta), activo con `VICTORY_QUEUE_STATS`.
   - **Primero**: una corrida con `VICTORY_LAZY_HIDDEN=1 RADV_UM_DELAY_VA=1` y el contador, que ya debería bajar `worked_map` (la both bajó el vaciado ~6×).

---

## 1. Qué hace `Job::Map`, paso a paso [leído]

| # | Dónde | Hilo | Qué hace |
|---|---|---|---|
| 1 | `victory-gpu/src/queue.rs:606–674` `copy_page_mappings` | Hilo del título | Junta los rangos `(to, from, len)` del lote (`kind` 0: páginas del pool; 1: una página repetida; 2: desmapear; 3: dejar). Llama a `page_planner` = `xmem.rs::plan_aliases` |
| 2 | `victory-hle/src/modules/xmem.rs:1110–1142` `plan_aliases` | Hilo del título | **Planifica ahora**: página por página, busca bajo `physical()` qué `Slice` (sección más índice) muestra `from`. Devuelve un closure |
| 3 | `queue.rs:656–668` → `queue/behind.rs:1099–1108` `map` | Hilo del título | Envuelve el closure en `host.queue_drained(planned)` y lo encola como `Job::Map` en la fila del lane, en orden con los envíos |
| 4 | `behind.rs:799` `Job::Map(apply) => apply()` | **Lane** | Ejecuta el closure |
| 5 | `host.rs:4448–4475` `queue_drained` | **Lane** | `ID3D12DXVKInteropDevice::LockCommandQueue` (vtable 11) y `UnlockCommandQueue` (12) sobre **la única cola de host** (`self.queue`) |
| 6 | `deps/vkd3d/libs/vkd3d/device_vkd3d_ext.c:1056–1075` → `command.c:26835` `vkd3d_acquire_vk_queue` → `command.c:26481–26497` `d3d12_command_queue_acquire_serialized` | **Lane, bloqueado** | Antes, `vkd3d_memory_transfer_queue_flush`. Después encola `VKD3D_SUBMISSION_DRAIN` y **espera con `pthread_cond_wait`** hasta que el hilo `vkd3d_queue` procese todo lo anterior: cada `ExecuteCommandLists` pendiente → `vkQueueSubmit2` → `radv_amdgpu_um_flush` (VA ioctls) más el ioctl CS |
| 7 | `xmem.rs:1143–1163` (closure) | Lane | Por grupos de 64 páginas (`GROUP`): `physical()` (mutex global), `victory_gpu::title_memory_remapping()` (mutex `MAPPING` de `watch.rs:2801`) y `bind::apply` |
| 8 | `xmem/bind.rs` `apply`/`run` | Lane | Agrupa páginas contiguas del mismo `section`. Desmapear → `lazy::unbind` (en modo `keep` RADV deja la GPU como estaba). Mapear → `lazy::bind`, más `title_memory_remapped` y `title_memory_view` por página |
| 9 | `victory-gpu/src/um/lazy.rs:487–585` `bind` | Lane | Por tramo homogéneo: `super::map(id, from, n·64K, base, protection)`, con `HIDDEN` solo si `VICTORY_LAZY_HIDDEN` y la página no fue pedida (`wanted`). Más `VirtualProtect`/`VirtualFree` si la CPU la tocó |
| 10 | RADV `radv_amdgpu_bo.c` `alias_map` (≈1540–1625) | Lane | `simple_mtx_lock(&um->lock)`, árbol `aliases`, mapeo de CPU (`um_cpu_map` = mmap) si corresponde. `card = !(keep && HIDDEN) \|\| plain_covers`. Si `card`, **`um_dirty`** (solo anota) |
| 11 | El próximo `vkQueueSubmit2` **de cualquier cola**, en el hilo `vkd3d_queue` | vkd3d | `radv_amdgpu_um_flush` (1182): bajo `um->lock`, `flush_locked` → `sync_range` → `um_show` → `um_bo_va`: **una `AMDGPU_VA_OP_REPLACE` por página de 64 KiB** |

**El costo grande no está en 7–10**: está en el paso 6. El drain espera el paso 11 de los Maps anteriores y de las ataduras del título (`XMemMapPhysicalPages`), más los ioctls CS de todo lo que el lane ya entregó.

## 2. Dónde se va el tiempo [medido]

### 2.1 Por frame

| | Pesados | Livianos |
|---|---:|---:|
| `frame_ms` | 61,3 | 26,2 |
| draws | 4.450 | 2.800 |
| `worked_send` | 22,4 | 15,0 |
| **`worked_map`** | **16,7** | 3,1 |
| `Job::Map` por frame (queuestats, cola copy) | **2,72** | 0,81 |
| ms por Map | **~6,1** | ~3,8 |
| `value_ms` | 11,8 | 2,6 |
| `um flush`/frame (hilo `vkd3d_queue`) | **16,4** | 1,5 |
| `um va_ops`/frame | **491** | 35 |
| `um va_ms`/frame | 18,1 | 2,6 |
| `um flush_wait`/frame (el vaciado esperando `um->lock`) | 2,4 | 0,3 |
| `um submit`/frame (todo `vkQueueSubmit2`) | 33,3 | 18,1 |
| GPU "ocupada" según el reloj de VIctory | 46,7 | 25,8 |
| GPU gfx **real** (fdinfo) | 32,4 | 23,4 |

Correlaciones de `worked_map` (por segundo): con `va_ms`/frame 0,90, con `flush`/frame 0,86, con `va_ops`/frame 0,85, con Maps por frame 0,76 y con `texture_mb` 0,81.

### 2.2 El lane según el planificador (ms por frame)

| wchan | Pesado | Liviano |
|---|---:|---:|
| `futex_wait` (drain de vkd3d, valor, listas, ayudantes) | **29,4** | 15,5 |
| en CPU | 13,4 | 5,0 |
| en cola de CPU | 6,8 | 3,1 |
| `drm_exec_lock_obj` / `contended` | 3,3 | 0,5 |
| `dma_fence_wait_any_timeout` (D) | 1,0 | 0,0 |
| `ttm_bo_vm_reserve` | 0,6 | 0,0 |

Del `futex_wait`, +13,9 ms/frame: `value` explica +9,2 y el resto encaja con el drain. El drain es un `pthread_cond_wait`, o sea futex. Los ~3 ms de kernel del lane (CPU del planificador menos perf de usuario) y las esperas de `drm_exec`/`ttm_bo_vm_reserve` son la aplicación: mmap/mprotect de RADV y de Wine, e ioctls.

### 2.3 Perf del lane (solo usuario, ms por frame, pesado − liviano)

| Función | Pesado | Liviano | Δ |
|---|---:|---:|---:|
| `V:` sin símbolo | 0,90 | 0,23 | +0,67 |
| `texture::digest` | 0,36 | 0,05 | +0,31 |
| `victory_safe_copy_at` | 0,33 | 0,04 | +0,29 |
| `ucrtbase` | 0,73 | 0,44 | +0,29 |
| `victory_wc_lines` | 0,28 | 0,00 | +0,28 |
| grabación de RADV (`emit_*`, `CmdBindPipeline`, `begin_rendering`, `CmdDraw`) | ~0,6 | ~0,1 | +0,5 |
| **mapear**: `bind::apply` 0,13, `title_memory_view` 0,11, `radv_amdgpu_um_tree_first` 0,11, `ioctl` 0,08, `libdrm_amdgpu` 0,07 | **~0,5** | ~0,05 | **+0,45** |
| Total de usuario del lane | 10,4 | 4,5 | +5,9 |

El hilo `vkd3d_queue` tiene 0,8 ms/frame de usuario: su vaciado es kernel. `um_tree_first` 0,11, `um_bo_va` 0,02 y `um_sync_range` 0,01. **Los árboles de RADV no son el costo.**

### 2.4 Conclusión de 2
- **Es espera.** De los 16,7 ms/frame de `worked_map`, la aplicación (CPU de usuario + kernel) es ~3 ms. **Unos 13 ms son el drain**: el lane parado hasta que `vkd3d_queue` termina sus `vkQueueSubmit2`, cuyo costo nuevo es el vaciado de VA (16,4 ms/frame).
- **No es `um->lock`**: el Map toma ese lock solo en `alias_map`, después del drain, cuando el vaciado anterior ya terminó.
- **No hay contador** de páginas por Map, de tiempo de drain contra aplicación, ni de cuántas páginas de un Map quedan visibles para la tarjeta. El spec de §4 los agrega.
- La línea `lazy page binding runs` sale solo en potencias de 2 y suma también las ataduras de `XMemMapPhysicalPages`, así que no sirve para esto.

## 3. ¿Por qué el Map va en el lane y en orden? ¿Qué se puede cambiar?

**Invariante.** Un mapeo pedido con `CopyPageMappings` en una cola tiene que verse en la GPU **después** de los envíos anteriores de esa cola y **antes** de los posteriores.

En este diseño hay tres capas:
1. **El orden del lane.** El `Job::Map` está en la fila entre los `Run` de antes y de después. Los posteriores no se entregan a vkd3d hasta que el Map terminó.
2. **El drain.** RADV vacía lo sucio en **el próximo `vkQueueSubmit2` de cualquier cola**. Si el Map anotara rangos sucios mientras vkd3d todavía tiene `ExecuteCommandLists` anteriores sin enviar, el primero de esos envíos anteriores aplicaría el mapeo nuevo **antes de sí mismo**. El drain asegura que todo lo anterior ya pasó por `vkQueueSubmit2` y su vaciado.
3. **El kernel.** Una vez que lo anterior está enviado, el REPLACE de VA se ordena detrás de los trabajos previos del mismo VM: la actualización de tablas se sincroniza con la reserva de la raíz del VM. **[A verificar en el kernel 7.3: la memoria indica `AMDGPU_SYNC_EQ_OWNER` para las actualizaciones de mapeos de BOs con sincronización explícita.]**

- **Lo que no protege**: el comentario de `copy_page_mappings` dice "every earlier submission has run", pero el drain solo garantiza que lo anterior fue **enviado**, no ejecutado. Las escrituras de vuelta del relay (`Late::Write`) a direcciones del título tampoco esperan al Map. Ninguna de las opciones de abajo cambia eso.
- **Lo que la GPU no ve no necesita el drain.**
  - Los desmapeos en modo `keep` (siempre, `radv_amdgpu_bo.c:438`) dejan la GPU como estaba: `alias_unmap`, "unmaps left as they were".
  - Una atadura con `HIDDEN` no anota nada sucio (`alias->card = false`), salvo que un espejo cubra el rango (`plain_covers`).
  - **Si nada del Map queda visible para la tarjeta, ningún envío anterior puede vaciar algo suyo.**

**Las cuatro variantes pedidas:**
- **(a) Planificar fuera del lane y dejar solo la publicación.** **Ya es así**: `plan_aliases` resuelve los `Slice` en el hilo del título (paso 2). En el lane, la aplicación cuesta ~3 ms/frame: CPU 0,5 de usuario y el resto kernel (mmap/mprotect de RADV y Wine, `VirtualProtect`/`VirtualFree`, locks de `drm_exec`). **Lo que podría salir del lane no es lo caro.**
  - Sacar también la publicación (`alias_map`) del lane rompe el orden de CPU: los refrescos de texturas de los envíos posteriores leen la memoria del título por dirección y tienen que ver las páginas nuevas.
- **(b) Un hilo por cola sin bloquear las otras colas.** **No sirve**: todas las colas del título van a **una sola cola de host** (`Host::queue`, `host.rs:42`; `ExecuteCommandLists` en `host.rs:4182`/`4749`). El drain espera esa cola, y sobre ella el orden es global.
  - Haría falta repartir colas del título en varias de host con semáforos entre ellas: rediseño grande, y el vaciado de RADV es global al VM de todos modos.
- **(c) Agrupar Maps seguidos.** Beneficio bajo: el segundo drain de dos Maps consecutivos ya es casi gratis, porque no hay nada pendiente entre medio. Hay 2,7 Maps por frame, intercalados con envíos. **No lo recomiendo sin un contador** de Maps consecutivos.
- **(d) Árboles de RADV más baratos.** Perf no los ve: `um_tree_first` 0,11 ms/frame en el lane y 0,11 en `vkd3d_queue`. **Sin beneficio.**
- **(e) Lo que sí:**
  1. **Achicar lo que el drain espera**, que es el vaciado de VA de `vkd3d_queue`:
     - `VICTORY_LAZY_HIDDEN=1` (menos operaciones);
     - `RADV_UM_DELAY_VA=1` (operaciones más baratas; en both, ~20 µs por operación contra ~37).
     - En la corrida both (TEX-COST), `um flush` en los pesados fue ~2,6 ms/frame contra 16,4 aquí. Si `worked_map` sigue a `flush` (0,86·flush + 2), debería quedar en **~4–5 ms/frame en vez de 16,7**. **Falta confirmarlo**: esa corrida no tenía `worked_*`.
  2. **No hacer el drain cuando el Map no muestra nada a la tarjeta** (spec §4). Ahorra también el piso de ~3–4 ms por Map de los livianos (esperar los ioctls CS pendientes), pero solo con HIDDEN.
  3. Si con 1 y 2 sigue caro: **(C) de `UM-FLUSH.md`**, aplicar las operaciones VA en un hilo de RADV apenas se anotan. El vaciado se solapa con el `preparing` de los envíos siguientes en el lane (13 ms/frame en los pesados), y el drain encuentra menos atraso.

## 4. `value_ms` (+9,2 ms/frame): consecuencia o propio

- **Lo que espera.** El lane para en `Job::Value` hasta que un vuelo nuestro anterior escriba su valor al terminar: ~22 por frame, igual en pesados y livianos.
- **El reloj de VIctory** (`host.rs:544–553`) mide "ocupado" desde **nuestro** envío (`ExecuteCommandLists` más la señal del reloj) hasta que la señal llega. **Incluye el tiempo en la cola de vkd3d y en el kernel.**

  | | Pesado | Liviano |
  |---|---:|---:|
  | "Ocupado" según VIctory | 46,7 | 25,8 |
  | gfx real (fdinfo) | 32,4 | 23,4 |
  | **Enviado pero no ejecutándose** | **14,3** | 2,4 |

  **+12 ms/frame de trabajo nuestro esperando a ser ejecutado**: el mismo orden de magnitud que el vaciado (16,4) y que el drain (~13).
- **Parte propia.** La GPU real sube +9 ms/frame, pero los pesados tienen +59 % de draws. El costo por draw es parecido (7,3 µs contra 8,4 µs): **es trabajo de GPU por más escena, no por las texturas**.
- **Regresión** (25 segundos impresos por `engines.py`): `value ~ gfx` R² 0,43; `value ~ map` R² 0,47; los dos juntos, R² 0,52. Comparten causa (r(gfx, map) = 0,74).
- **Conclusión [inferido]:**
  - de los +9,2 ms, **la mayor parte es consecuencia** de los vuelos atrasados en `vkd3d_queue` detrás del vaciado de VA;
  - una parte (≤ ~4 ms) es más GPU real por más draws.
  - Se confirma si con HIDDEN y DELAY (o con §4) baja `value_ms` junto con `worked_map`, y la brecha "ocupado − gfx real" baja a ~2–3 ms.

## 5. Spec: `VICTORY_MAP_DRAIN_CARD=1` más el contador de Maps

Repo `.scratch/victory-xmem`, rama `sync-upstream`, HEAD `554bc30`. Apagado por defecto. Solo tiene efecto con `VICTORY_LAZY_HIDDEN=1` y `VICTORY_BVH_HARDWARE=0`: si no, toda atadura es visible para la tarjeta y siempre hay drain. **El contador funciona siempre que `VICTORY_QUEUE_STATS` esté puesto.**

**Invariante.** Toda página que un Map deja visible para la tarjeta se anota sucia en RADV recién después del drain, así que solo la vacían los envíos posteriores. Un Map sin drain no deja nada visible:
- sus ataduras quedan ocultas (`HIDDEN`, la página no está en `WANT` y no hay espejo en su trozo);
- sus desmapeos no tocan la tarjeta (`keep`).

Si después un envío posterior pide la página (`want` → `reveal`), el revelado puede vaciarlo un envío anterior pendiente. Ese envío no la lee: si la leyera, la habría pedido al traducirse, y la traducción de los envíos anteriores terminó antes de que el lane llegue al Map. **Es la misma invariante en la que ya se apoya E1.**

### 5.1 `crates/victory-gpu/src/um/lazy.rs`

(1) Buscar:
```rust
fn hidden_until_wanted() -> bool {
```
Insertar **antes**:
```rust
thread_local! {
    /// Pages this thread's [`bind`] calls left shown to the card since the
    /// last [`take_card_pages`] (`VICTORY_QUEUE_STATS`: a page-mapping copy's).
    static CARD_PAGES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`CARD_PAGES`] since the last call, and from zero again.
pub(crate) fn take_card_pages() -> u64 {
    CARD_PAGES.replace(0)
}

/// Whether [`bind`]ing `[at, at + len)` now could leave anything there shown
/// to the card: always unless pages nothing asked for are bound hidden
/// ([`hidden_until_wanted`]); then a page asked for ([`wanted`]), or one in a
/// chunk with a mirror (the driver shows those whatever is asked:
/// `plain_covers`).
pub(crate) fn binding_shows_card(at: usize, len: usize) -> bool {
    !hidden_until_wanted()
        || (at..at.saturating_add(len))
            .step_by(K64)
            .any(|p| wanted(p >> 16) || super::mirrored_at(p as u64, K64 as u64))
}

```

(2) En `pub fn bind`, buscar:
```rust
        let shown = super::map(id, from, n * K64, base, protection);
        if shown {
            count(if seen { SEEN_AT_ONCE } else { NOT_SEEN }, n as u64);
        }
```
Reemplazar por:
```rust
        let shown = super::map(id, from, n * K64, base, protection);
        if shown {
            count(if seen { SEEN_AT_ONCE } else { NOT_SEEN }, n as u64);
            if protection & HIDDEN == 0 {
                CARD_PAGES.set(CARD_PAGES.get() + n as u64);
            }
        }
```

### 5.2 `crates/victory-gpu/src/host.rs`

Buscar:
```rust
    pub(crate) fn queue_drained<T>(&self, f: impl FnOnce() -> T) -> T {
        use windows::core::{GUID, HRESULT, Interface};
```
Reemplazar por:
```rust
    pub(crate) fn queue_drained<T>(&self, f: impl FnOnce() -> T) -> T {
        self.drain_queue();
        f()
    }

    /// Waits until vkd3d has handed the driver everything given to the queue
    /// so far (its thread's `vkQueueSubmit2`s, each with the driver's pending
    /// address mappings); the microseconds that took.
    pub(crate) fn drain_queue(&self) -> u64 {
        use windows::core::{GUID, HRESULT, Interface};
        let began = crate::clock::Instant::now();
```
Y en el mismo cuerpo, buscar:
```rust
        if found.is_err() || interop.is_null() {
            return f();
        }
```
Reemplazar por:
```rust
        if found.is_err() || interop.is_null() {
            return 0;
        }
```
y buscar el final:
```rust
            release(interop);
        }
        f()
    }
```
Reemplazar por:
```rust
            release(interop);
        }
        began.elapsed().as_micros() as u64
    }
```

### 5.3 `crates/victory-gpu/src/queuestats.rs`

Buscar:
```rust
pub(crate) fn note_map(kind: u32) {
```
Insertar **antes**:
```rust
/// The title's page-mapping copies the lane did (`CopyPageMappings`): how
/// many, of them those that drained the host queue first, microseconds
/// draining and applying, pages mapped or unmapped, and pages left shown to
/// the card. Run engines (2026-12-04): 2.7 a frame in the seconds whose
/// texture refreshes read over 10 MB, 16.7 ms of the lane's, with the
/// driver's address mappings 16.4 ms a frame on vkd3d's thread.
static MAPPINGS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

pub(crate) fn note_mapping(drained: bool, drain_us: u64, apply_us: u64, pages: u64, card: u64) {
    if level() == 0 {
        return;
    }
    for (sum, value) in MAPPINGS
        .iter()
        .zip([1, u64::from(drained), drain_us, apply_us, pages, card])
    {
        sum.fetch_add(value, Relaxed);
    }
}

```
Y al final de `pub(crate) fn line`, buscar:
```rust
        c[2],
        c[3]
    );
}
```
Reemplazar por:
```rust
        c[2],
        c[3]
    );
    let m: Vec<f64> = MAPPINGS.iter().map(take).collect();
    tracing::info!(
        "page-mapping copies per frame (VICTORY_QUEUE_STATS): {:.2}, {:.2} of them after draining the host queue; {:.2} ms draining, {:.2} ms applying; {:.0} pages, {:.0} of them shown to the card",
        m[0],
        m[1],
        m[2] / 1000.0,
        m[3] / 1000.0,
        m[4],
        m[5]
    );
}
```

### 5.4 `crates/victory-gpu/src/queue.rs` (`copy_page_mappings`)

Buscar:
```rust
    let planned = plan(&gathered);
    let apply: Box<dyn FnOnce() + Send> = Box::new(move || {
        let done = match crate::host::host() {
            Some(host) => host.queue_drained(planned),
            None => planned(),
        };
```
Reemplazar por:
```rust
    let pages: u64 = gathered.iter().map(|&(_, _, len)| len / PAGE).sum();
    let shows: Vec<(usize, usize)> = gathered
        .iter()
        .filter(|&&(_, from, _)| from != 0)
        .map(|&(to, _, len)| (to as usize, len as usize))
        .collect();
    let planned = plan(&gathered);
    let apply: Box<dyn FnOnce() + Send> = Box::new(move || {
        let host = crate::host::host();
        let drain = host.is_some()
            && (!drain_for_card_only()
                || shows
                    .iter()
                    .any(|&(to, len)| crate::um::lazy::binding_shows_card(to, len)));
        let drain_us = match &host {
            Some(host) if drain => host.drain_queue(),
            _ => 0,
        };
        crate::um::lazy::take_card_pages();
        let began = crate::clock::Instant::now();
        let done = planned();
        crate::queuestats::note_mapping(
            drain,
            drain_us,
            began.elapsed().as_micros() as u64,
            pages,
            crate::um::lazy::take_card_pages(),
        );
```
Y, después de `const PAGE: u64 = 64 << 10;`, agregar:
```rust

/// `VICTORY_MAP_DRAIN_CARD=1`: a page-mapping copy drains the host queue
/// (vkd3d's thread sends everything before it, and with it the driver's
/// address mappings pending) only if it may leave something there shown to
/// the card. A page bound hidden (`VICTORY_LAZY_HIDDEN`) or unmapped (left as
/// it was) changes nothing a submission before it could pick up. Run engines
/// (2026-12-04): the drain was most of the lane's 16.7 ms a frame for these
/// in the seconds whose texture refreshes read over 10 MB.
fn drain_for_card_only() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("VICTORY_MAP_DRAIN_CARD");
        if on {
            tracing::info!(
                "page-mapping copies drain the host queue only when they show the card something (VICTORY_MAP_DRAIN_CARD)"
            );
        }
        on
    })
}
```

**Notas para quien implemente:**
- `crate::um::lazy` ya es `pub`: `victory-hle` llama `victory_gpu::um::lazy::bind`.
- `wanted`, `K64`, `HIDDEN` y `hidden_until_wanted` están en `lazy.rs`.
- `mirrored_at` es `pub(crate)` en `um.rs:1620`.
- `queue_drained` no tiene otros llamadores (`grep`), pero se deja por compatibilidad.
- Cuando `behind::map` devuelve `Err` (el lane mismo), `apply()` corre en el mismo hilo: el thread-local sigue sirviendo.
- **README.md**: una fila debajo de la de `VICTORY_LAZY_HIDDEN`:
  ```
  | `VICTORY_MAP_DRAIN_CARD=1` | With `VICTORY_LAZY_HIDDEN=1`: a page-mapping copy of the title's (`CopyPageMappings`) waits for vkd3d to send what was given before it only if it shows the card something; one that binds pages hidden or unmaps waits for nothing (off by default) |
  ```
- **Verificación**: `./build.sh check` con 0 warnings. No hace falta un test unitario: depende del driver y de vkd3d.

### 5.5 Cómo verificar (mismas escenas, `RADV_UM_STATS=1 VICTORY_QUEUE_STATS=1`, y el medidor con `G`)

| Corrida | Variables | Esperado |
|---|---|---|
| 1 | Solo el contador (switch apagado) | La línea `page-mapping copies per frame` muestra `draining ≈ worked_map − applying`, y `applying` ~1 ms por Map. Confirma §2 |
| 2 | `VICTORY_LAZY_HIDDEN=1 RADV_UM_DELAY_VA=1` | `um flush` y el drain bajan (≥ 3×); `worked_map` sigue a `flush`; `value_ms` baja y la brecha "ocupado − gfx real" también |
| 3 | La 2 más `VICTORY_MAP_DRAIN_CARD=1` | `after draining` < Maps. El drain baja en proporción a los Maps sin páginas visibles: con "shown to the card" = 0, sin drain |

Criterios:
- **Sirve** si `worked_map` en los pesados baja ≥ 50 % con la corrida 3 frente a la 2, sin texturas viejas o en cero en zonas de streaming.
- **Es seguro** si no aparecen `lazy pages: a page the card is to read could not be shown to it` ni fallos de página de la GPU.
- **Si la 2 ya deja `worked_map` en ~3–4 ms/frame**, el switch aporta poco y queda como opcional.

## Advertencias
- El drain como causa del `futex_wait` del lane es **inferido**: perf es solo usuario y no tiene pilas. El contador de §5 lo mide directo.
- Que el REPLACE de VA espere a los trabajos previos del VM en el kernel **es de memoria**; hay que verificarlo en el kernel 7.3.
- Los segundos pesados tienen +59 % de draws: parte del aumento del frame es escena, no mapeos.
