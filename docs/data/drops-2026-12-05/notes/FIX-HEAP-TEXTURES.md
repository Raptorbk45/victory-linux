# La pasada de texturas por índice en el camino crítico: por qué acotarla "no tuvo efecto" y cómo sacarla

Repo `.scratch/victory-xmem`, rama `sync-upstream`, HEAD `cbd2958`. Todo es de solo lectura.

Etiquetas:
- **[M] medido**: corrida diag de las 21:42 UTC (`RESULT.md`, `LONG-CALLS.md`, `/tmp/game-run-tl.log`) o `runs/why-drops/REPORT.md`.
- **[L] leído**: código en `cbd2958`.
- **[I] inferido**.

---

## 0. Resumen

1. **[L] Qué hacen los topes.** `VICTORY_TEXTURE_PASS_MS/MB` cortan el **bucle por slot** de la pasada del primer bind de cada frame. Lo que queda sin hacer sigue *due* en la cola y lo toma:
   - la pasada del primer bind del **frame siguiente**, en la misma posición crítica;
   - o, antes, la **pasada amplia de un bake** del mismo frame o del siguiente, que **no** está sujeta a `TEXTURE_PASS_MS`.

   **Nunca va a otro hilo.** El tope sí reduce el trabajo de *esa* llamada, pero:
   - no toca lo que corre antes del bucle, ni el último slot que ya empezó;
   - no toca las pasadas de bake, salvo `VICTORY_BAKE_PASS_MS` con las fuentes de ese bake todas encontradas;
   - no toca el refresco de texturas al enviar, en el lane.
2. **"Sin efecto" es coherente con lo de hoy**, aunque el tope funcione.
   - **[M]** En los segundos lentos de hoy el frame mide 83 ms (13,1 fps). La espera de valor es 19,5 ms/frame, de los cuales B1 (la traducción del escritor detenida por la pasada) es ~79 %, o sea ~15 ms. El lane además trabaja 28 ms enviando y 20 ms mapeando por frame.
   - **[I]** Aunque B1 bajara a cero, el frame quedaría en ~68 ms (~15 fps): **sigue por debajo de 20 fps**. Una prueba que miraba si "las caídas" desaparecían no podía ver ese efecto.
   - Además, no queda ningún registro de cuánto bajaron la pasada ni B1 con el tope: los logs ya no existen.
3. **[L] Por qué corre en serie en un traductor.**
   - La dispara el primer `bind()` de cada frame mediante un `static FRAME` con `swap` (`draw.rs:2306-2319`). Corre ahí mismo, síncrona, dentro de la traducción de esa lista.
   - Graba sus resultados (subidas diferidas y flips de slots) **en esa lista**.
   - Los otros 11 traductores no la esperan: están ociosos porque no tienen nada que traducir. Lo que se detiene es *la lista que la contiene*. Cuando esa lista es el escritor de un valor que espera el lane, aparece B1.
4. **Arreglo propuesto: "pasada a un lado"** (`VICTORY_INDEX_PASS_ASIDE=1`, apagado por defecto).
   - La pasada del frame corre en un hilo propio, lanzado cuando el título **empieza** el frame (`frame.rs:245`), antes de que se graben sus listas.
   - Del bucle por slot, en ese hilo queda todo lo que no necesita una lista. Para las subidas decididas guarda un "pendiente".
   - El primer `bind` de cualquier traductor que encuentre pendientes listos los **aplica** en su lista: `readable` + flips + cierre del slot, con un tope de ~2 ms por bind.
   - Más un ahorro trivial e independiente: no poner en cero dos veces los buffers de lectura (`VICTORY_NO_PREZERO=1`).
   - Debe moverse:
     - el `pass_ms` nuevo del lane, de ~15 a ~0 ms/frame en los segundos lentos;
     - `value_ms`, de ~19 a ≤9;
     - la línea `thin sub … first-draw-of-frame heap_textures` en diag, de 40,8 ms/llamada a ~0;
     - fps en los segundos lentos: **solo +10–20 %**. No cura las caídas.

---

## 1. Qué hacen exactamente los topes y qué pasa con lo no refrescado

### 1.1 Dónde corre la pasada [L]

| Llamada | Dónde | Cuándo | Tope de tiempo | Tope de bytes |
|---|---|---|---|---|
| `bind()` → `heap_textures(list, canon.heap(), canon.host)` | `draw.rs:2306-2319` | Primer bind del frame (`frame::current()`, que sube al terminar cada espera de frame del título, `frame.rs:245`), en el traductor que llegue primero | 250 ms por pasada, o 750 con backlog ≥1024 (`draw.rs:4114-4121`). Con `VICTORY_TEXTURE_PASS_MS`: ms **acumulados del frame** (`SPENT_US`) | `staging_budget_per_frame` (192 MiB, ×3 con backlog). Con `VICTORY_TEXTURE_PASS_MB`: MiB |
| `early_textures` → pasada amplia antes de un **bake** | `draw.rs:3769-3863` (`PASS_BUDGET` con `bake=true`) | Antes de cada draw de bake, con presupuesto de 1,5 s/frame y 2 GiB (`EARLY_BUDGETS`, `:3794-3798`) | `frame_cap_us = None` si `baking \|\| required` (`:4152-4156`): **`TEXTURE_PASS_MS` no aplica**. `VICTORY_BAKE_PASS_MS` sólo si `discovery` encontró todas las fuentes (`:3838-3843`) | `TEXTURE_PASS_MB` sólo `if !baking` (`:4125-4128`) |
| `heap_buffers` → `heap_textures` | `draw.rs:3510-3517` | Una vez por frame, la primera lista con shaders de recursos dinámicos | Igual que la primera fila | Igual que la primera fila |

En las capturas `tl.105` y `tl.110` no aparece ningún span `"the heap pass: textures"`.

### 1.2 Qué corta el tope y qué no [L]

- El chequeo está **al principio de cada iteración** del bucle `for (index, write) in due` (`draw.rs:4168-4177`). Cuando corta, deja `served = false; break`.
- **Lo que no corta:**
  - lo que corre **antes** del bucle: `texture_slots_room`, `texture_slots_remapped`, `texture_views_remade`, `texture_slots_flip`, `materials.take`, `wake_texture_stream` y `texture_slots_wanted`, que recorre la cola hasta 4.096 slots (`:4035-4056`);
  - el **slot en curso**: por ejemplo un `compare_source` que lee y hace digest de la textura entera, hasta 16 MB (`texture.rs:2261-2305`);
  - el refresco al enviar en el lane (`Batch::refresh_front`/`refresh_textures`).
- **Qué pasa con los slots no atendidos:**
  - `texture_slots_wanted` **no saca nada de la cola**: es un escaneo de `due <= frame` (`descriptor/host.rs:2138-2187`, `scan`).
  - Un slot sólo deja de estar due con `texture_slot_done`, `recheck`, `later`, `gone` o `held`, y esos cambios exigen el mismo `write` (`same()`/`edit_wait()`, `host.rs:1143-1155`).
  - Por lo tanto quedan due y los toma **la próxima pasada que recorra la cola**:
    - el primer bind del frame siguiente;
    - o, si antes hay un bake, su pasada amplia, sin tope de `TEXTURE_PASS_MS`, en un traductor y en el camino de esa lista.
  - No hay ningún otro mecanismo que suba texturas *por índice* dentro del mismo frame. Las que se muestrean **por tabla** son otro camino: `record_tables` → `readable` en el draw que las usa, con refresco al enviar. Ese camino no lo toca el tope.
- **Qué hace la pasada por slot, en orden** (fases de `action_memory::phase`):
  1. Mirar `watch::writes`.
  2. Fase 1, `fingerprint_blank`: lee 3×16 KiB, `texture_stamp` y digest.
  3. Fase 2, `mapped_bytes`.
  4. `lease_texture`.
  5. Fase 3, vista y textura host: `mirror`/`placed_texture`/`host_resource`, que crea imágenes en RADV.
  6. Fase 4, `compare_source`: lee **toda** la textura y hace digest.
  7. Fase 5, `ahead::take` para texturas nuevas: van a la cola propia de "uploads ahead".
  8. Fase 6, `readable(list, …)` → `upload_from`: crea el staging (`texture.rs:2501`) y difiere un `PreludeUpload` **en la lista**. La lectura y el detile de verdad ocurren **al enviar esa lista** (`texture.rs:1266-1271`).
  9. Fases 7/8: flip o `show_after` **en la lista**, `staged`, `unstage` y `done`/`recheck`.

  **[M]** Esto cuadra con el perfil de las llamadas largas: digest, copias, `memset`, `texture_stamp`, `Ranges::take` del staging y RADV creando imágenes.

### 1.3 Entonces, ¿el tope reduce o mueve? [L + I]

- **Reduce el trabajo de la llamada que lo corre**, salvo:
  - lo previo al bucle;
  - el último slot;
  - y las pasadas de bake, que **lo vuelven a hacer sin tope** si en el frame hay un bake. **[M]** En los segundos lentos hay 0,27 pasadas de bake por frame, 33,8 ms por pasada.
- **Mueve el resto**: no lo elimina. Con un streaming sostenido (`written_under` 40–140/frame) el backlog no se vacía, y cada frame vuelve a gastar hasta el tope **en la misma posición crítica**: el primer bind.
- Si el tope era chico (8 ms, como el ejemplo del README), el primer bind debió quedar en ~8 ms más lo previo al bucle. **No hay medición que lo confirme ni lo niegue**: los logs se borraron.

### 1.4 ¿Es coherente "sin efecto" con B1 = 13 ms/frame de hoy? [M + I]

| Segundos lentos de hoy (fps<20, ≥1000 draws, n=15) [M] | ms/frame |
|---|---|
| Frame | 83,2 (13,1 fps) |
| `value_ms` (lane parado con cabeza de valor) | 19,5 |
| De eso, B1 (escritor sin traducir; 79 % según `RESULT.md`) | ~15 |
| `worked_send_ms` | 28,0 |
| `worked_map_ms` | 20,4 |
| `bind: first-draw-of-frame heap_textures` (diag) | 39,7 (40,8 por llamada, 1 por frame) |
| Pasada de bake (diag) | 8,65 (33,8 por llamada × 0,27 por frame) |

- **[I]** Quitar B1 entero acortaría el frame a lo sumo ~15 ms: 83 → ~68 ms, es decir 13 → ~15 fps. **Seguiría siendo una caída (<20 fps).** Una evaluación que miraba si las caídas desaparecían no podía distinguirlo.
- **[I]** El tope además deja parte del trabajo en las pasadas de bake y en el bucle previo. Así que "sin efecto" sobre las caídas es coherente con que hoy el pase cueste 40 ms por frame en el primer bind.
- **[I]** Lo que *no* sabemos es si con el tope bajaron la pasada y `value_ms`. Sólo se miraron los fps. Para no repetirlo, §4 agrega contadores en release.
- **[M]** `REPORT.md` ya decía que la pasada "pesa poco en el camino crítico" (inferido) y que el refresco al enviar no estaba acotado. Hoy se midió directamente que la pasada **sí está en el camino crítico** como B1 (~15 ms/frame). Pero no es lo único: el lane suma 48 ms/frame entre enviar y mapear.

---

## 2. Por qué corre en serie en un traductor y qué impide paralelizarla o adelantarla

**Por qué en uno solo [L].**
- `bind()` usa `static FRAME` con `swap`: sólo el primer bind del frame la corre, de forma síncrona (`draw.rs:2306-2319`).
- La traducción de una lista va en orden y en un solo hilo (`thin.rs` `Recording::run`).
- Los otros traductores siguen con otras listas, o se quedan sin trabajo. **[M]** En `tl.110` @177–208 ms, 11 de los 12 esperaban en su condvar, despertados por el título.

**Dependencias de orden [L].**
- **La pasada necesita una lista sólo para tres cosas:**
  - `readable(list, …)` (fase 6): difiere el `PreludeUpload`;
  - `texture_slot_flip(list, …)` / `texture_slot_show_after(list, …)`: `list.defer_host(...)` → el flip se aplica en CPU después de que esa lista **corrió** en la tarjeta (`descriptor/host.rs:2565-2667`);
  - las notas de diag (`book`).
- **Todo lo demás no usa la lista:** looks, `mapped`, vistas, `compare`, `ahead::take/send` y cambios de estado del slot. `ahead` ya hace flips sin lista con `texture_slot_show_ahead(job, …)` (`:2626-2650`).
- **El invariante que importa hoy**, y que los topes ya aceptan:
  - un slot **nunca** apunta a una copia host cuya subida no corrió;
  - mientras tanto muestra lo anterior, que está completo, o la textura neutral.
- **No existe hoy la garantía** de que "una textura escrita por el título esté re-subida antes del draw que la lee en el mismo frame":
  - la pasada corre una vez por frame, al principio;
  - lo que el título escribe después se ve en el frame siguiente;
  - con presupuesto agotado (`served = false`) se ve más tarde todavía.
- **La excepción son los bakes:** `BAKING`/`PASS_BUDGET` exigen las fuentes exactas antes del draw de bake (`early_textures`, `bring_bake_sources`). Por eso esa pasada tiene que quedar en línea.

**Locks y estado compartido [L + M].**
- **Concurrencia entre pasadas:** ya hoy pueden correr dos pasadas a la vez (primer bind en un traductor, bake en otro). Lo cubre `lease_texture` (`q.active.insert(index)`, `host.rs:2113-2130`): un slot no lo procesan dos pasadas a la vez. Y los cambios llevan el sello `write`.
- **Estado del frame:** `SPENT`, `SPENT_US`, `FRAME` y `PASSED` son estáticos atómicos. `PASS_BUDGET`, `BAKING` y `PICKING` son **thread-local**: un hilo nuevo los ve en `None`/`false`, que es justo el caso de la pasada del frame.

| Lock | Uso | Espera medida en llamadas ≥20 ms |
|---|---|---|
| `watch::guards_shared` (RwLock de lectura) | `watch::writes` por slot | 50,5 ms |
| `inplace::VIEWS` (RwLock de lectura) | `texture_stamp`/`follow_texture` | 16,8 ms |
| `texture::STAGING` (Mutex global) | `staging()`, que **mientras lo tiene** llama a `GetCopyableFootprints` y `pool::staging`/`host.texture_staging` (`texture.rs:2509-2576`) | 16,5 ms |
| Objeto en heap `0x200df80b00` | **[I]** probablemente `HostHeap.textures` (lo usan traductores, `victory-records-*` y `heap-sync`) | 70,7 ms (una cadena) |

**Qué impide paralelizar o adelantar [L + I].**
- **Partirla entre traductores:** no hay obstáculo de corrección (las leases ya separan slots), pero la parte que va a la lista tiene que ir a *alguna* lista. Repartirla entre varios primeros binds la deja igual en el camino crítico de varias listas.
- **Adelantarla:** no hay obstáculo de corrección para la pasada del frame (no es de bake). Hace falta:
  - separar la parte que necesita lista;
  - dar un lugar donde aplicarla después: cualquier bind posterior, porque los flips se resuelven por el número de envío;
  - aceptar ≤1 frame más de latencia en lo que el título escribe entre el inicio del frame y la aplicación.
- **Paralelizar dentro de la pasada** (digest, copias, detile): es posible para las funciones puras de lectura (`fingerprint_blank`, `compare_source`, `mapped_bytes`), con `shadow::wide_each` (`shadow.rs:326`; hilos `victory-wide`, 3 en el 5600X). Pero hay dos límites:
  - **[M]** según `LONG-CALLS.md`, digest + copias + `memset` + `stamp` son ~40 % del tiempo de usuario de la pasada;
  - compite con el refresco al enviar, que ya usa esos mismos hilos.

---

## 3. Arreglo de mejor beneficio/riesgo

### Opciones

| Opción | Beneficio esperado | Riesgo |
|---|---|---|
| **A. `VICTORY_NO_PREZERO`**: no poner en cero lo que se va a leer o sobrescribir de todos modos | **[M+I]** `memset` es ~11 % del tiempo de usuario de la pasada (~58 de 507 ms en las llamadas ≥20 ms). Viene de `read_there`, que hace `dst.fill(0)` del buffer entero antes de leer (`host.rs:7646`), y de `fingerprint_blank`, que hace `read[..bytes].fill(0)` (`texture.rs:2156`) | Muy bajo. `copy_mapped` llena cada byte: lo lee o pone ceros en `read_pieces`/`read_sparse`. En `read_there` alcanza con poner en cero los huecos entre `shown_runs` |
| **B. `VICTORY_INDEX_PASS_ASIDE`**: pasada del frame en un hilo propio, lanzada al empezar el frame; los pendientes se aplican en el próximo bind | Saca **toda** la pasada del frame del camino de la lista: B1 de ~15 a ~0 ms/frame en los segundos lentos. Queda en línea sólo la aplicación (staging + `defer` + flips, con tope de ~2 ms por bind) | Medio. Es un refactor mecánico del final del bucle. La corrección se apoya en mecanismos que ya existen (leases, sellos `write`, flips diferidos), y un pendiente que se descarta es inofensivo: el slot sigue due |
| C. Paralelizar los looks y `compare` con `wide_each` | Hasta −40 % de la pasada (~−6 ms/frame de B1) | Bajo-medio. Compite con el refresco al enviar por los hilos `wide` |
| D. Acotar más (`TEXTURE_PASS_MS`) | Ya probado: mueve y no elimina; las pasadas de bake no tienen tope | — |

**Elegida: A + B.**
- A es casi gratis y también acelera el lado de B.
- C queda como paso siguiente, sólo si el hilo aparte no llega a tiempo, es decir si los pendientes se aplican tarde.

### Invariante de corrección (B)

1. **I1:** un slot nunca muestra una copia host cuya subida no corrió. Se cumple usando, al aplicar, las mismas llamadas de hoy: `readable(list, …)`, y `texture_slot_flip`/`show_after(list, …)` con la lista que aplica. Las subidas de `ahead` siguen con `texture_slot_show_ahead`.
2. **I2:** las pasadas de bake y de `heap_buffers` **siguen en línea**, con la lista del draw: sólo se mueve la llamada de `bind()` en `draw.rs:2316`. El hilo aparte nunca corre con `BAKING`/`PASS_BUDGET`, que son thread-local y valen `false`/`None` en un hilo nuevo.
3. **I3:** un pendiente sólo marca el slot como hecho (`done`/`recheck`/`partly`) **al aplicarse**, y con su `write`.
   - Si el título reescribió el descriptor, `same()` lo ignora.
   - Un pendiente descartado (por tope, por una espera de residencia o por un frame viejo) deja el slot due: se repite el trabajo, pero no se pierde nada.
   - La `TextureLease` viaja dentro del pendiente hasta que se aplica (o se descarta), así ninguna otra pasada toma ese slot mientras tanto.
4. **I4: latencia.** Lo que el título escriba entre el inicio del frame y la aplicación se ve a lo sumo un frame más tarde que hoy. Es el mismo margen que ya aceptan los topes.
5. **I5: válvula.** Si el hilo aparte no terminó una pasada en 4 frames seguidos, el primer bind vuelve a correrla en línea, como hoy.

### Qué debe moverse (criterio de éxito)

| Contador | Dónde | Hoy en lentos [M] | Esperado con A+B [I] |
|---|---|---|---|
| `pass_ms` nuevo en `stats: lane_stood` (lane parado mientras corre una pasada en línea) | release + `VICTORY_QUEUE_STATS=1` | — (hoy ~ B1 ≈ 15) | ≤3 (sólo bakes) |
| `value_ms` | release + `VICTORY_QUEUE_STATS=1` | 19,5 | ≤9 |
| Línea nueva `stats: index_pass`: `inline_ms` / `aside_ms` / `applied_ms` | release | — | `inline_ms` sólo bakes (~9); `aside_ms` ~40; `applied_ms` ≤5 |
| `thin sub bind: first-draw-of-frame heap_textures` | diag | 40,8 ms/llamada | ~0 llamadas |
| B1 en `lane.tsv` (según `RESULT.md` §5) | diag | 13,05 ms/f | ≤3 |
| fps en segundos lentos | `stats: second` | 13,1 | 14–16 (**no** ≥20) |
| Regresiones a vigilar | `stats: texture_late` (`written_to_shown`, `new_texture` mean_ms), runqueue de `title-main` en `sched.txt` | | +≤1 frame (~30–80 ms) de latencia; sin cambio en la CPU del título |

---

## 4. Spec (apagado por defecto)

Sin las variables, el comportamiento es idéntico al actual.

### 4.1 A: `VICTORY_NO_PREZERO=1`

**`texture.rs`**, junto a `digest` (~línea 1155):
```rust
/// `VICTORY_NO_PREZERO=1`: buffers about to be filled by a read of title
/// memory are not zeroed first; what cannot be read is zeroed by the read
/// itself (`host::copy_mapped`, `host::read_there`). Off by default.
pub(crate) fn no_prezero() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_NO_PREZERO"))
}
```

**`texture.rs:2155-2157`** (`fingerprint_blank`, closure `take`). Reemplazar:
```rust
            read[..bytes].fill(0);
            crate::host::copy_mapped(
```
por:
```rust
            if !no_prezero() {
                read[..bytes].fill(0);
            }
            // (`copy_mapped` writes every byte: read, or zero where unreadable.)
            crate::host::copy_mapped(
```

**`host.rs:7645-7652`** (`read_there`). Reemplazar:
```rust
    dst.fill(0);
    let (start, len) = (src as usize, dst.len());
    let mut got = 0;
    let mut runs = crate::inplace::shown_runs(start, len);
    if runs.is_empty() {
        runs.push((start, len));
    }
```
por:
```rust
    let lean = crate::texture::no_prezero();
    if !lean {
        dst.fill(0);
    }
    let (start, len) = (src as usize, dst.len());
    let mut got = 0;
    let mut runs = crate::inplace::shown_runs(start, len);
    if runs.is_empty() {
        runs.push((start, len));
    }
    if lean {
        // Only what no run covers (runs are in order, inside [start, start+len)):
        // each run is read or zeroed below.
        let mut at = start;
        for &(from, n) in &runs {
            if from > at {
                dst[at - start..from - start].fill(0);
            }
            at = at.max(from + n);
        }
        if at < start + len {
            dst[at - start..].fill(0);
        }
    }
```
- `shown_runs` (`inplace.rs:751`) devuelve tramos ordenados y dentro del rango (BTreeMap). Los caminos de falla de `read_there` ya hacen `piece.fill(0)`.
- Test: un test de `read_there` con `shown_runs` vacío y con huecos, comparando el resultado con y sin el switch (bytes idénticos).

### 4.2 B: `VICTORY_INDEX_PASS_ASIDE=1`

**1. Switch y estado, en `draw.rs`** (junto a `texture_pass_ms`, ~línea 6979):
```rust
/// `VICTORY_INDEX_PASS_ASIDE=1`: the frame's pass over textures picked by
/// index runs on a thread of its own from the moment the title begins the
/// frame, not inside the first draw's translation; what it decides to
/// upload is recorded into the list of the next draw bound on any thread
/// (`apply_aside`). Bakes and the heap-buffer pass stay where they are.
/// Off by default.
pub(crate) fn index_pass_aside() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_INDEX_PASS_ASIDE"))
}

/// What a pass aside decided for a slot, recorded when a list takes it.
pub(crate) struct Picked {
    index: u32,
    write: u64,
    frame: u64,
    view: Option<View>,
    resource: usize,
    tabled: bool,
    shows_other: bool,
    late: bool,
    ahead: bool,
    partly: Option<u64>,
    there: Option<u64>,
    changed: bool,
    again_in: u64,
    watch: Option<u64>,
    show_after_only: bool,
    _lease: Option<crate::descriptor::host::TextureLease<'static>>,
    _pin: Option<(crate::resource::Pinned, bool)>, // the type `in_existing_heap` returns
}
// SAFETY note for the implementer: `TextureLease<'static>` borrows the
// `&'static HostHeap` of `records::canon()`; if it is not `Send`, keep the
// index and re-take the lease in `apply_aside` (skip the item if it fails).

static ASIDE: std::sync::Mutex<Vec<Picked>> = std::sync::Mutex::new(Vec::new());
static ASIDE_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ASIDE_WANTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ASIDE_DONE_FRAME: AtomicU64 = AtomicU64::new(0);
static ASIDE_SEEN_BIND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
```
`Pinned` es el tipo que devuelve `crate::resource::in_existing_heap`: el implementador usa el real.

**2. `heap_textures` sin `self` y con destino.** `draw.rs:3989`: `fn heap_textures(&self, list: &HostList, heap, host)` pasa a:
```rust
pub(crate) enum Sink<'a> { List(&'a HostList), Aside(Vec<Picked>) }
fn heap_textures(sink: &mut Sink<'_>, heap: &crate::descriptor::Heap, host: &crate::descriptor::host::HostHeap)
```
- Las tres llamadas (`:2316`, `:3516`, `:3861`) quedan como `Self::heap_textures(&mut Sink::List(list), …)`. La función no usa `self` (lo verifiqué: sólo `PassTime(self.0)`, que es otro `self`).
- En el cuerpo, los usos de `list` son cuatro. Se reemplazan así:
  - **`:4518`** (`texture_slot_show_after(list, …)` en la rama "same"): `match sink { Sink::List(l) => host.texture_slot_show_after(l, index, handle), Sink::Aside(v) => v.push(Picked { show_after_only: true, index, write, frame, ..defaults }) }`.
  - **`:4598-4734`**, el final de un slot que sube: se mueve **tal cual** a
    ```rust
    fn finish_picked(list: &HostList, heap: &Heap, host: &HostHeap, p: Picked,
                     measure: &mut Option<Pass>, room: &mut bool, since_asked: &mut u64) -> bool /* false = stop (residency) */
    ```
    con las variables locales leídas de `p`.
    - En modo `List` se arma el `Picked` y se llama en el acto: el comportamiento es idéntico, incluido el `break` cuando devuelve `false`.
    - En modo `Aside` se hace `v.push(p)` y `SPENT.fetch_add(crate::texture::title_span(resource, first).map_or(0, |s| s.1), Relaxed)`. Esa estimación sólo sirve para el tope de bytes. Después, `continue`.
    - `ahead::send(job)` y `texture_slot_show_ahead` (`:4584-4596`) siguen ocurriendo en el hilo aparte, antes del push. Al aplicar, `p.ahead` evita el `readable`.
  - **`:4640`** (`book`, sólo diag): con `Sink::Aside` se omite.

**3. Hilo aparte**, en `draw.rs`:
```rust
/// The title began frame `frame` (`frame.rs`): the pass aside runs for it.
pub(crate) fn index_pass_kick(frame: u64) {
    if !index_pass_aside() || !ASIDE_SEEN_BIND.load(Ordering::Relaxed) {
        return;
    }
    ASIDE_WANTED.fetch_max(frame, Ordering::Relaxed);
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("victory-index-pass".into()).spawn(|| {
            crate::cores::keep_on_fast_cores("victory-index-pass");
            let mut last = 0;
            loop {
                let wanted = ASIDE_WANTED.load(Ordering::Relaxed);
                if wanted == last { std::thread::park_timeout(std::time::Duration::from_millis(5)); continue; }
                last = wanted;
                let canon = crate::records::canon();
                let began = crate::clock::Instant::now();
                let mut sink = Sink::Aside(Vec::new());
                {
                    let _s = crate::timeline::span("the frame's texture pass, aside");
                    State::heap_textures(&mut sink, canon.heap(), canon.host);
                }
                index_pass_note(1, began.elapsed().as_micros() as u64);
                if let Sink::Aside(items) = sink {
                    let mut aside = ASIDE.lock().unwrap_or_else(|e| e.into_inner());
                    // Items of an older pass not applied yet: dropped (their slots stay due).
                    *aside = items;
                    ASIDE_READY.store(!aside.is_empty(), Ordering::Release);
                }
                ASIDE_DONE_FRAME.store(wanted, Ordering::Relaxed);
            }
        });
    });
}
```
- **`frame.rs:245`**, justo después de `let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;`:
  ```rust
  crate::draw::index_pass_kick(frame);
  ```
- El aviso es una carga atómica y un `fetch_max`.
- `park_timeout` con 5 ms evita tener que guardar el handle del hilo. Si se guarda, mejor despertarlo con `unpark` desde `index_pass_kick`.

**4. Aplicar y quitar la llamada en línea.** En `bind()`, `draw.rs:2306-2319`, reemplazar el bloque `{ static FRAME … self.heap_textures(list, canon.heap(), canon.host); … }` por:
```rust
        if index_pass_aside() {
            ASIDE_SEEN_BIND.store(true, Ordering::Relaxed);
            if ASIDE_READY.load(Ordering::Acquire) {
                apply_aside(list, canon.heap(), canon.host);
            }
            // Valve (I5): no pass aside finished in 4 frames: run it here as before.
            let frame = crate::frame::current();
            static VALVE: AtomicU64 = AtomicU64::new(u64::MAX);
            if frame > ASIDE_DONE_FRAME.load(Ordering::Relaxed) + 4
                && VALVE.swap(frame, Ordering::Relaxed) != frame
            {
                let _p = inline_pass();
                Self::heap_textures(&mut Sink::List(list), canon.heap(), canon.host);
            }
        } else {
            static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
            let frame = crate::frame::current();
            if FRAME.load(Ordering::Relaxed) != frame
                && FRAME.swap(frame, Ordering::Relaxed) != frame
            {
                #[cfg(feature = "diagnostics")]
                let mut first_lap = sub::Lap::new();
                let _p = inline_pass();
                Self::heap_textures(&mut Sink::List(list), canon.heap(), canon.host);
                #[cfg(feature = "diagnostics")]
                first_lap.mark(sub::BI_FIRST);
            }
        }
```
Y la función que aplica:
```rust
/// Records what the pass aside decided into `list`, for at most 2 ms; the
/// rest waits for the next draw bound.
fn apply_aside(list: &HostList, heap: &crate::descriptor::Heap, host: &crate::descriptor::host::HostHeap) {
    let items = std::mem::take(&mut *ASIDE.lock().unwrap_or_else(|e| e.into_inner()));
    ASIDE_READY.store(false, Ordering::Release);
    let began = crate::clock::Instant::now();
    let _s = crate::timeline::span("the frame's texture pass, applied");
    let mut measure = crate::texture::action_memory::Pass::start();
    let (mut room, mut since) = (crate::resource::room(crate::host::host().and_then(|h| h.video_memory())), 0u64);
    let mut rest = items.into_iter();
    let mut n = 0u64;
    for p in rest.by_ref() {
        n += 1;
        if p.show_after_only {
            if let Some(handle) = heap.handle(p.index) { host.texture_slot_show_after(list, p.index, handle); }
        } else if !finish_picked(list, heap, host, p, &mut measure, &mut room, &mut since) {
            break; // residency: the rest stays due (dropped)
        }
        if began.elapsed() > std::time::Duration::from_millis(2) { break; }
    }
    let left: Vec<Picked> = rest.collect();
    if !left.is_empty() {
        let mut aside = ASIDE.lock().unwrap_or_else(|e| e.into_inner());
        if aside.is_empty() { *aside = left; ASIDE_READY.store(true, Ordering::Release); }
        // (A newer pass's items replace them: theirs stay due.)
    }
    index_pass_note(2, began.elapsed().as_micros() as u64);
    INDEX_PASS[5].fetch_add(n, Ordering::Relaxed);
}
```
- La pasada de bake (`:3861`) y la de `heap_buffers` (`:3516`) quedan en línea, envueltas en `let _p = inline_pass();` para el contador de §4.3.

**5. Tests.**
- En `draw.rs`, una unidad sobre `finish_picked`: en modo `List` y en modo `Aside` + `apply_aside`, el mismo slot termina en el mismo estado de la cola (`texture_slot_checked`) y con un único `PreludeUpload` en la lista.
- Una unidad que descarta un `Picked` y comprueba que el slot sigue due (`texture_slots_wanted` lo devuelve).
- `README.md`: una fila por switch, debajo de `VICTORY_TEXTURE_PASS_MS`.

### 4.3 Instrumentación para verificar en release

**Lo que ya existe [L].**
- `VICTORY_ROOM_TIMING` (`texture/action_memory.rs:73-156`, `texture/ledger.rs:511-549`). `Pass::start()` no depende de diag y lo crea `heap_textures` en cada pasada.
  - **`=1`**: por **cada** pasada, una línea `index pass duration` con:
    - `frame`, `us` (de pared), `active_us` (**0 en release**: `thread_times` es sólo diag);
    - `full`, `refused`, `due`, `reused`, `bake`, `admitted=[…]`;
    - `phase_us=[9]` y `calls=[9]`, por fase: 0 cola, 1 fingerprint, 2 mapped, 3 view, 4 compare, 5 ahead, 6 stage, 7 flip, 8 backing.
  - **`=sum`**: por línea de stats, `texture ledger, the pass over textures picked by index per frame: N passes X ms (Y running), due, refused, left as the host copy held them; queue … ms in …, fingerprint …, …`. Mezcla pasadas del primer bind, de bake y de `heap_buffers`. "running" es 0 en release.
  - Alcanza para saber **qué fase** pesa. No dice cuánto esperó el lane ni separa en línea de aparte.
- `VICTORY_QUEUE_STATS=1` → `stats: lane_stood value_ms lists_ms …` (release).

**Lo que falta, con un costo de un `Mutex` sin contención por pasada:**

1. En **`draw.rs`**, un reloj de "pasada en línea corriendo" y un contador por frame:
```rust
/// Microseconds a pass over textures picked by index ran inline (on a
/// translating thread), so far, and since when the ones running now run.
static INLINE: std::sync::Mutex<(u32, u64, u64)> = std::sync::Mutex::new((0, 0, 0)); // (running, since_us, total_us)
fn now_us() -> u64 {
    static T0: std::sync::OnceLock<crate::clock::Instant> = std::sync::OnceLock::new();
    T0.get_or_init(crate::clock::Instant::now).elapsed().as_micros() as u64
}
/// The time passes ran inline, up to now (a clock that runs while one runs).
pub(crate) fn inline_pass_clock() -> u64 {
    let g = INLINE.lock().unwrap_or_else(|e| e.into_inner());
    g.2 + if g.0 > 0 { now_us().saturating_sub(g.1) } else { 0 }
}
pub(crate) struct InlinePass(crate::clock::Instant);
pub(crate) fn inline_pass() -> InlinePass {
    let mut g = INLINE.lock().unwrap_or_else(|e| e.into_inner());
    if g.0 == 0 { g.1 = now_us(); }
    g.0 += 1;
    InlinePass(crate::clock::Instant::now())
}
impl Drop for InlinePass {
    fn drop(&mut self) {
        let mut g = INLINE.lock().unwrap_or_else(|e| e.into_inner());
        g.0 -= 1;
        if g.0 == 0 { let now = now_us(); g.2 += now.saturating_sub(g.1); }
        drop(g);
        index_pass_note(0, self.0.elapsed().as_micros() as u64);
    }
}
/// Per frame: inline µs, aside µs, applied µs, inline passes, aside passes, items applied.
static INDEX_PASS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
fn index_pass_note(kind: usize, us: u64) {
    INDEX_PASS[kind].fetch_add(us, Ordering::Relaxed);
    if kind < 2 { INDEX_PASS[3 + kind].fetch_add(1, Ordering::Relaxed); }
}
pub(crate) fn index_pass_line(frames: f64) {
    let v: Vec<u64> = INDEX_PASS.iter().map(|a| a.swap(0, Ordering::Relaxed)).collect();
    if v.iter().all(|&x| x == 0) { return; }
    tracing::info!(
        target: "stats",
        inline_ms = crate::two(v[0] as f64 / 1000.0 / frames),
        aside_ms = crate::two(v[1] as f64 / 1000.0 / frames),
        applied_ms = crate::two(v[2] as f64 / 1000.0 / frames),
        inline_passes = crate::two(v[3] as f64 / frames),
        aside_passes = crate::two(v[4] as f64 / frames),
        applied = crate::two(v[5] as f64 / frames),
        "index_pass"
    );
}
```
   - El bloque en línea de `bind()` (el actual, con el switch apagado), la pasada de bake (`:3861`) y la de `heap_buffers` (`:3516`) se envuelven en `let _p = inline_pass();`. Así la línea **también sirve sin el switch**, para medir la línea de base.
   - `host.rs:8159`, después de `crate::texture::ledger::line(frames);`:
     ```rust
     crate::draw::index_pass_line(frames);
     ```

2. **Cuánto esperó el lane por una pasada en línea**, en `queue/behind.rs`:
   - Línea 848: `static STANDING: Mutex<Option<(Instant, usize, usize)>>` pasa a `Mutex<Option<(Instant, usize, usize, u64)>>`.
   - En `standing()` (`:989`), al crearlo: `Some((Instant::now(), kind.0, kind.1, crate::draw::inline_pass_clock()))`.
   - En `stood()` (`:1000`), tomar `(since, kind, fence, pass0)` y sumar:
     ```rust
     STOOD_PASS.fetch_add(crate::draw::inline_pass_clock().saturating_sub(pass0), Relaxed);
     ```
     con `static STOOD_PASS: AtomicU64 = AtomicU64::new(0);`.
   - En `line()` (`:1195-1207`), agregar `pass_ms = crate::two(STOOD_PASS.swap(0, Relaxed) as f64 / 1000.0 / frames),` a la línea `lane_stood`.
   - Es el tiempo **en que el lane estuvo parado mientras alguna pasada en línea corría**. Es una cota superior de B1 sin necesidad del timeline, y aplica sólo con `VICTORY_QUEUE_STATS=1`, como el resto de `lane_stood`.

**Corrida de verificación (release, misma escena del arresto):**
1. Línea de base: `VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum`. Esperado en segundos lentos: `index_pass inline_ms` ≈ 40–50, `lane_stood pass_ms` ≈ 10–20, `value_ms` ≈ 15–20.
2. Con `VICTORY_NO_PREZERO=1`: la fase fingerprint y la de compare del ledger deberían bajar (~10 %).
3. Con `VICTORY_NO_PREZERO=1 VICTORY_INDEX_PASS_ASIDE=1`:
   - `inline_ms` sólo con bakes (≤~10), `aside_ms` ≈ lo que antes era `inline_ms`, `applied_ms` ≤5;
   - `lane_stood pass_ms` ≤3, `value_ms` ≤9;
   - fps en los segundos lentos +10–20 %;
   - sin aumento de `texture_late written_to_shown` mayor a ~1 frame.
4. Si `applied_ms` está cerca del tope (pendientes que se acumulan) o `aside_passes` < 1 por frame (el hilo no alcanza), pasar a la opción C: `wide_each` dentro del hilo aparte para `compare_source`/`fingerprint_blank`.

---

## 5. Sin latencia: B' y C

Requisito nuevo: **la misma semántica de hoy**. Toda escritura del título anterior al primer bind del frame tiene que verse en ese mismo frame. La variante B de §3 (aplicar después, con +1 frame) queda **descartada**.

Las dos variantes de esta sección respetan esa condición por construcción. En ambas, toda lectura de la memoria del título que decide algo ocurre **después** de que empezó el primer bind, o se vuelve a hacer ahí.

### 5.1 B' (adelantar sin diferir): cuánto se podría ganar

**El dato que hace falta es δ:** el tiempo entre que el frame empieza (`frame.rs:245`, `FRAME.fetch_add`) y el primer bind. B' solo puede ganar `min(δ, pasada)`.

**[M] δ no se puede medir directo con los datos de esta corrida.**
- El span `"the title's frame wait"` (`frame.rs:225`) no está en ninguna captura de `tl.105`, `tl.110` ni de las fluidas. La corrida usó `VICTORY_FRAME_INTERVAL_MS=0`: `next_tick` devuelve espera cero (`frame.rs:183-186`), el span dura menos de 5 µs y `record.rs` lo descarta (`SHORTEST`).
- `pace::begun()` solo registra con `VICTORY_TIMER_LOG=1`.
- No hay ningún otro sello del comienzo del frame.

**[M] Lo que sí se puede medir es una cota.** El primer bind de un frame dispara la pasada (la llamada larga), así que todo bind anterior pertenece al frame viejo. Por eso δ ≤ (inicio de la pasada) − (último bind anterior, en cualquier traductor). Como proxy del último bind tomé la última corrida de llamadas de lista (`Calls`) de **otro** traductor (`/tmp/opencode/vw/lead.py`):

| | Pasadas | Hueco hasta la última llamada de otro traductor |
|---|---:|---|
| Lentos (≥20 ms, `tl.105`/`tl.110`) | 18 | mediana **0,09 ms**; 15 de 17 entre 0,01 y 0,27 ms; dos casos de 8,4 y 17,8 ms |
| Fluidos (llamadas largas ≥3 ms) | 865 | mediana **0,17 ms**, p90 0,90 ms |

- **[I] La cota es buena si alguna de esas llamadas fue un draw o un dispatch.** En los lentos hubo de 2 a 18 llamadas de otros traductores en los 2 ms previos (en tres casos, más de mil). Lo más probable es que **δ ≲ 0,3 ms** en casi todas las pasadas.
- **[I] El motivo:** la traducción va atrasada respecto del título (`RESULT.md`: el escritor espera ~58 ms de mediana su traducción en los lentos). Cuando el título empieza el frame N, los traductores todavía están traduciendo listas de N−1. El primer bind que llega después del `fetch_add` es inmediato, y la pasada "del frame N" corre dentro de una lista de un frame anterior.

**Conclusión sobre B' [I].** Arrancar la pasada en `frame.rs:245` adelanta típicamente ~0,1–0,3 ms una pasada de 40,8 ms: **menos del 1 %**. Solo en 2 de 18 pasadas lentas podría haber hasta 8–18 ms de solape.

Además, para la semántica idéntica, B' tiene que **volver a mirar en línea** todo veredicto "igual" que el hilo aparte basó en una huella sin aviso del watch: memoria del título no vigilada, o slots `notified` después de su mirada. Ese delta es justamente la parte cara.

**No conviene implementar B'.** Abajo queda el spec mínimo por si una medición de δ (§5.4, `lead_ms`) diera algo distinto.

#### Spec de B' (solo de referencia; no recomendado)

- **Lanzarlo.** En `frame.rs:245`, después del `fetch_add`: `crate::draw::index_pass_ahead_kick(frame)`. El hilo `victory-index-pass` corre `heap_textures` con `Sink::Aside` (definido en §4.2) sobre `frame`. Cada `Picked` guarda además:
  - `looked_watch: Option<u64>`: `watch::writes(start, end, false).map(|(now, _)| now)` en el momento de la mirada;
  - `trusted: bool`: si el veredicto vino del watch (`trusted`/`notified`) o de una huella.
- **Leases.** El hilo aparte **retiene** la `TextureLease` dentro de cada `Picked` hasta que se aplica. Mientras tanto, cualquier otra pasada concurrente (un bake en otro traductor) saltea ese slot porque `q.active` ya lo tiene. Por eso, más abajo, los bakes esperan.
- **El primer bind** (`draw.rs:2306-2319`, rama `FRAME.swap`):
  1. Si el hilo aparte del mismo `frame` sigue corriendo, **lo espera** con un `Condvar` y un tope de seguridad de 250 ms (el `span` actual de la pasada). Si vence, marca la pasada aparte como cancelada, suelta sus `Picked` (y con ellos las leases) y corre la pasada en línea completa, como hoy. Esto reemplaza la válvula de §4.2.
  2. Aplica **todos** los `Picked` en su `list` con `finish_picked`, sin tope de 2 ms. `readable(list, …)`, `texture_slot_flip`/`show_after(list, …)` y `done`/`recheck` con el mismo `write` quedan en la misma lista y en el mismo orden relativo que hoy.
  3. **Delta en línea:** corre `heap_textures(&mut Sink::List(list), …)` normal. Ve:
     - los slots que se hicieron due después de la instantánea (`written_slots` → `changed(slot, frame, frame)`, `texture_slots_remapped`, que se vuelve a llamar al inicio de la pasada);
     - los que el hilo aparte no alcanzó;
     - y, antes de llamarla, los `Picked` con veredicto "igual" que no son confiables. Para esos, si `!trusted || watch::writes(at, end, false).map(|(now, _)| now) != looked_watch`, se llama `host.texture_slot_recheck(index, write, frame, …)` para que vuelvan a quedar due **ahora**.
- **Bakes concurrentes.** `early_textures` con `bake` (`draw.rs:3845-3862`) espera al hilo aparte del frame (mismo `Condvar`) y aplica los `Picked` pendientes en **su** lista antes de su pasada amplia. Quien aplica primero se los queda; el que llega después no encuentra nada.
- **`readable` y flips:** iguales a hoy, porque se graban en la lista del primer bind.

### 5.2 C (paralelizar dentro de la misma pasada)

**Idea.** La pasada sigue en el mismo hilo, el mismo frame y la misma lista, y en el mismo orden de efectos: leases, vistas, staging, flips y `done`/`recheck` quedan **en serie y en orden**.

Lo que se adelanta, por trozos de K slots due y sobre hilos ociosos, son **solo las lecturas puras**:
- `fingerprint_blank(at, len)` (`texture.rs:2140`);
- `compare_source(resource, first)` (`texture.rs:2261`).

El bucle en serie toma el resultado de un caché si la clave coincide y, si no, lo calcula como hoy.

**Semántica idéntica [L].** Las lecturas adelantadas ocurren **dentro de la pasada**, que empieza en el primer bind. Toda escritura anterior al primer bind queda reflejada, igual que hoy. Hoy además la lectura del slot k ocurre todavía más tarde, después de los slots anteriores, y eso nunca fue una garantía (el título escribe en paralelo).
- `compare_source` solo lee `copy.holds`, que cambia al **enviar** la lista y no durante la pasada.
- `texture_stamp`/`follow_texture` son registros idempotentes por rango.

#### Qué fracción de los 40,8 ms se puede paralelizar

Las fases de `phase_us` **no se midieron**: `VICTORY_ROOM_TIMING` estaba apagado. Lo que hay es perf (`LONG-CALLS.md`) sobre las 18 llamadas ≥20 ms de los segundos lentos: 992 ms de pared, 507 ms de usuario.

| Parte | ms (de 992) | Fase | ¿Paralelizable? |
|---|---:|---|---|
| `texture::digest` | 52 | 1 (ventanas de 16 KiB) y 4 (textura entera) | **Sí** |
| Copias del título (`victory_safe_copy`/`wc_lines`) | 72 | 1 (`copy_mapped` 3×16 KiB) y 4 (`read_there` entera) | **Sí** |
| `memset` (ucrtbase) | 58 | `read_there` `dst.fill(0)` y `fingerprint_blank` `fill(0)` | Lo **elimina** `NO_PREZERO` |
| `inplace::texture_stamp`/`follow_texture` | 24 | 1 | Sí (lock de lectura `VIEWS`) |
| Pool y staging (`Ranges::take`, `staging()`) | 54 | 6 | No (lock `STAGING` global, orden) |
| `HostHeap` slots y lease, cola | 40 | 0 y lease | No (lock `HostHeap.textures`) |
| RADV crea imágenes y vistas + vkd3d | 42 | 3 (`mirror`/`placed_texture`/`host_resource`) | No (efectos, orden) |
| Descriptores, BTree, malloc, otros | ~165 | 3, 6, 7, 8 | No |
| Esperas de lock registradas | 179 | varias | — |
| Resto (runqueue, kernel, sueños sin registrar) | 287 | varias | En parte (ver abajo) |

**[M]** Lo paralelizable es digest + copias + `stamp` = **148 ms de 992, ~15 % de la pared** (~29 % del tiempo de usuario sin el `memset`). Si se cuenta el `memset` que `NO_PREZERO` ya saca, era 206 ms (21 %).

**[I] Amdahl con 6 ayudantes:**
- se ahorra ≈ 0,15 × 5/6 ≈ **12–13 % de la pasada**, es decir **40,8 → ~35–36 ms (−5 ms por pasada)**;
- B1 baja en proporción, unos **−2 ms/frame** de ~15.

**[I] Lo que podría sumar más:** parte del "resto" de 287 ms puede ser kernel de la propia lectura.
- `with_read` (`texture.rs:853-883`) da, si el tamaño supera 16 MiB o falla su caché de 2 buffers por clase, un `vec![0; width]` nuevo: ceros más páginas nuevas que el kernel pone en cero.
- **[M]** La llamada de `victory-list-4` tuvo ~67 ms fuera de usuario.
- Con buffers por hilo reutilizados (parte del spec), ese kernel baja también en el hilo que corre la pasada.
- Techo optimista, no medido: −10 a −15 ms por pasada.

**Límite que imponen los locks [M + L].**

| Lock | Espera medida (de 992 ms) | Qué pasa con C |
|---|---:|---|
| `watch::guards_shared` (RwLock de **lectura**) | 50,5 ms | Lo llama `watch::writes` en el **planificador**, una vez por slot, igual que hoy. Los ayudantes no lo toman: no empeora |
| `inplace::VIEWS` (RwLock de lectura) | 16,8 ms | Lo toman `texture_stamp`/`follow_texture` dentro de `fingerprint_blank`. Varios lectores no se bloquean entre sí, pero un escritor (el título mapeando páginas en las ráfagas) los frena a todos. **[I]** Riesgo de convoy en lectores: acotado por esos 16,8 ms (~1,7 %) |
| `texture::STAGING` (Mutex global) | 16,5 ms | No entra en C (fase 6, serie). Aparte: `staging()` lo mantiene tomado mientras crea el buffer (`texture.rs:2509-2608`). Sacar la creación fuera del lock ayuda a **otros** hilos, no a esta pasada |
| `HostHeap.textures` (**[I]** el objeto `0x200df80b00`) | 70,7 ms (cadena de otros hilos) | En serie, sin cambio |
| Creación de imágenes en el driver | 42 ms de usuario + sueños sin registrar | En serie, sin cambio. Es el piso de la fase 3 |

**[I] Piso en serie después de C:** ~85 % de la pasada, unos 34–35 ms. **C no saca la pasada del camino crítico: la acorta un 10–25 %.**

#### Spec de C (`VICTORY_INDEX_PASS_WIDE=<n>`, apagado por defecto; `n` = ayudantes, de 1 a 8)

**Archivo nuevo `crates/victory-gpu/src/texture/prefetch.rs`:**
```rust
//! `VICTORY_INDEX_PASS_WIDE=<n>` (1 to 8): the pass over textures picked by
//! index reads ahead, on `n` threads of its own, what its looks will read
//! (`fingerprint_blank`, `compare_source`) for the next slots due; the pass
//! goes on in order on its own thread and takes a read from here only if it
//! is of the same memory (and the same host copy for a comparison), else it
//! reads as before. Reads happen inside the pass, after the draw that began
//! it: what the title wrote before that draw is seen, as before. Off by
//! default.
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub(crate) fn threads() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        let n = std::env::var("VICTORY_INDEX_PASS_WIDE").ok()
            .and_then(|v| v.trim().parse::<usize>().ok()).filter(|n| (1..=8).contains(n)).unwrap_or(0);
        if n > 0 { tracing::info!(n, "textures picked by index: looks read ahead on threads of their own (VICTORY_INDEX_PASS_WIDE)"); }
        n
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Key { Print(u64, u64), Compare(usize, u32) }
#[derive(Clone, Copy)]
pub(crate) enum Got { Print(u64, bool), Compare(bool, Option<super::SourcePrint>) }

thread_local! {
    /// The pass's reads ahead (only the thread that runs the pass uses it).
    static AHEAD: std::cell::RefCell<HashMap<Key, Got>> = std::cell::RefCell::new(HashMap::new());
    /// This thread is one of ours: big reads use a buffer of its own.
    pub(crate) static WORKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Hits, misses (read again in the pass), reads ahead not used, µs on the helpers.
pub(crate) static STATS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

struct Pool { jobs: Mutex<Vec<Box<dyn FnOnce() + Send>>>, more: Condvar }
fn pool() -> &'static Pool {
    static P: OnceLock<Pool> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let p = P.get_or_init(|| Pool { jobs: Mutex::new(Vec::new()), more: Condvar::new() });
    STARTED.call_once(|| for i in 0..threads() {
        let _ = std::thread::Builder::new().name(format!("victory-look-{i}")).spawn(move || {
            crate::cores::keep_on_fast_cores("victory-look");
            WORKER.set(true);
            let p = P.get().expect("made above");
            loop {
                let job = { let mut j = p.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    loop { if let Some(job) = j.pop() { break job; } j = p.more.wait(j).unwrap_or_else(|e| e.into_inner()); } };
                let _s = crate::timeline::span("a look read ahead");
                job();
            }
        });
    });
    p
}

/// Reads `keys` on the helpers and waits for all of them (the pass's thread
/// takes some too); the results go to this thread's table.
pub(crate) fn read_ahead(keys: Vec<Key>) {
    if keys.is_empty() { return; }
    let began = crate::clock::Instant::now();
    let out: Arc<Mutex<Vec<(Key, Got)>>> = Arc::new(Mutex::new(Vec::with_capacity(keys.len())));
    let left = Arc::new((Mutex::new(keys.len()), Condvar::new()));
    let p = pool();
    {
        let mut j = p.jobs.lock().unwrap_or_else(|e| e.into_inner());
        for key in keys {
            let (out, left) = (out.clone(), left.clone());
            j.push(Box::new(move || {
                let got = match key {
                    Key::Print(at, len) => { let (p, b) = super::fingerprint_blank(at, len); Got::Print(p, b) }
                    Key::Compare(r, first) => { let (s, p) = super::compare_source(r as crate::object::This, first); Got::Compare(s, p) }
                };
                out.lock().unwrap_or_else(|e| e.into_inner()).push((key, got));
                let mut n = left.0.lock().unwrap_or_else(|e| e.into_inner());
                *n -= 1; if *n == 0 { left.1.notify_all(); }
            }));
        }
    }
    p.more.notify_all();
    // The pass's thread helps: it would wait anyway.
    loop {
        let job = p.jobs.lock().unwrap_or_else(|e| e.into_inner()).pop();
        match job { Some(job) => job(), None => break }
    }
    let mut n = left.0.lock().unwrap_or_else(|e| e.into_inner());
    while *n > 0 { n = left.1.wait(n).unwrap_or_else(|e| e.into_inner()); }
    drop(n);
    AHEAD.with(|a| a.borrow_mut().extend(std::mem::take(&mut *out.lock().unwrap_or_else(|e| e.into_inner()))));
    STATS[3].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
}

/// A read taken ahead for `key`, if there is one (taken out).
pub(crate) fn take(key: Key) -> Option<Got> {
    let got = AHEAD.with(|a| a.borrow_mut().remove(&key));
    STATS[usize::from(got.is_none())].fetch_add(1, Relaxed);
    got
}

/// At the end of a pass: what was read ahead and not used.
pub(crate) fn clear() {
    let n = AHEAD.with(|a| { let mut a = a.borrow_mut(); let n = a.len(); a.clear(); n });
    STATS[2].fetch_add(n as u64, Relaxed);
}
```
`texture.rs:18`: agregar `pub(crate) mod prefetch;`.

**Buffers por hilo en los ayudantes** (`texture.rs:853-868`, `with_read`). Al principio de la función:
```rust
    if prefetch::WORKER.get() {
        thread_local! { static BIG: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) }; }
        return BIG.with(|b| {
            let mut b = b.borrow_mut();
            if b.len() < size { b.resize(size, 0); } // grows once; contents are overwritten by the read
            f(&mut b[..size])
        });
    }
```
Es correcto porque `read_there` escribe cada byte del destino: lo lee o lo pone en cero, también con `NO_PREZERO` (§4.1), que pone en cero solo los huecos. **[I]** Conviene aplicar lo mismo al hilo que corre la pasada (una variable thread-local `PASS_THREAD` puesta en `true` mientras corre), con el mismo argumento.

**En `draw.rs`, `heap_textures`** (las líneas son de `cbd2958`; si el commit del coder las movió, buscar el texto):

1. **Antes del bucle** (`:4167`, después de `let mut served = true;`):
   ```rust
   let wide = crate::texture::prefetch::threads() > 0;
   const AHEAD: usize = 32;
   let due: Vec<(u32, u64)> = due; // (owned, to look ahead by index)
   let mut planned = 0usize;
   ```
   Y cambiar `for (index, write) in due {` por `for (i, &(index, write)) in due.iter().enumerate() {`.
2. **Al principio del cuerpo**, **después** del chequeo de tope (`:4168-4177`) y **antes** de la lease:
   ```rust
   if wide && i >= planned {
       let keys = plan_ahead(&due[i..(i + AHEAD).min(due.len())], heap, host);
       planned = i + AHEAD;
       crate::texture::prefetch::read_ahead(keys);
   }
   ```
   con
   ```rust
   /// What the looks of these slots will read, as far as can be known
   /// without doing anything: a print where the slot was uploaded and the
   /// watch does not answer for it; a comparison where the record names a
   /// title texture already made. (A guess: the pass reads anew what is not here.)
   fn plan_ahead(slots: &[(u32, u64)], heap: &crate::descriptor::Heap,
                 host: &crate::descriptor::host::HostHeap) -> Vec<crate::texture::prefetch::Key> {
       use crate::texture::prefetch::Key;
       let mut keys = Vec::new();
       for &(index, _) in slots {
           if let Some((at, len, _print, _looks, _up, prior)) = host.texture_slot_checked(index) {
               let start = at as usize;
               let watched = prior.is_some() && crate::watch::writes(start, start.saturating_add(len as usize), false).is_some();
               if !watched { keys.push(Key::Print(at, len)); }
               continue;
           }
           let view = heap.handle(index).and_then(crate::descriptor::view);
           let (resource, first) = match view {
               Some(View::Placed(false, r, desc)) => (r as usize, crate::resource::first_mip(&desc)),
               Some(View::Shader(r, _)) => (r as usize, 0),
               _ => continue,
           };
           if crate::resource::made_copy(resource as This).is_some() && !crate::texture::is_staged(resource as This) {
               keys.push(Key::Compare(resource, first));
           }
       }
       keys
   }
   ```
   `View::Placed` lleva `resource`/`desc` como en `:4344-4347`. Si sus tipos difieren, adaptar el `match`. **[I]** `crate::watch::writes` se llama dos veces por slot (acá y en el bucle). Para no tomar `guards_shared` dos veces se puede omitir acá y dejar que el bucle descarte lo no usado; los descartes se ven en `STATS[2]`.
3. **Reemplazar las lecturas por su versión con caché.** En `:4236-4238`, `:4550-4552` y `:4716-4718`:
   ```rust
   crate::texture::fingerprint_blank(at, len)
   ```
   pasa a
   ```rust
   match crate::texture::prefetch::take(crate::texture::prefetch::Key::Print(at, len)) {
       Some(crate::texture::prefetch::Got::Print(p, b)) => (p, b),
       _ => crate::texture::fingerprint_blank(at, len),
   }
   ```
   - **Ojo:** las de `:4550` y `:4716` son huellas **después** de decidir la subida. Su clave `(at, len)` sale de `title_span`/`staged_memory` y puede coincidir con la planificada.
   - Si no hay caché, `take` devuelve `None` y el `STATS[1]` sube. Fuera del modo `wide` el mapa siempre está vacío y el costo es un `HashMap::remove` vacío.
   - Para no tocar el camino caliente sin el switch: `if wide { …take… } else { fingerprint_blank(…) }`.

   En `:4500-4502`:
   ```rust
   crate::texture::compare_source(resource, first)
   ```
   pasa a
   ```rust
   match wide.then(|| crate::texture::prefetch::take(crate::texture::prefetch::Key::Compare(resource as usize, first))).flatten() {
       Some(crate::texture::prefetch::Got::Compare(s, p)) => (s, p),
       _ => crate::texture::compare_source(resource, first),
   }
   ```
   **Validez de una lectura adelantada:**
   - es de la misma memoria (`at`, `len`) o del mismo `resource`/`first`;
   - es del mismo momento de la pasada (después del primer bind);
   - `copy.holds` no cambia dentro de la pasada (la actualiza el refresco al **enviar**).

   Una sola consulta extra sería más segura: si `copy.serial` cambió entre la planificación y el uso, descartar. Para eso `Got::Compare` puede llevar `serial: u64` (de `made_copy`) y el bucle compara con `crate::resource::made_copy(resource).map(|c| c.serial)`.
4. **Al salir de la pasada** (`:4736`, antes del `if baking && served`): `if wide { crate::texture::prefetch::clear(); }`.

   Los caminos de salida tempranos (`return` en `:4663`) quedan cubiertos por `PassTime`. Si se agrega un `Drop` que llame a `clear()`, mejor todavía.

**Línea de contadores (release).** En el `index_pass_line` del commit del coder, agregar los campos:
```rust
let s: Vec<u64> = crate::texture::prefetch::STATS.iter().map(|a| a.swap(0, Ordering::Relaxed)).collect();
// …, look_hits = s[0]/frames, look_misses = s[1]/frames, look_unused = s[2]/frames, look_ms = s[3]/1000/frames
```

**Tests.**
- Una unidad que compare `fingerprint_blank` y `compare_source` sobre un buffer de prueba, desde un ayudante (`WORKER=true`) y en serie: resultados idénticos.
- Una que corra `heap_textures` sobre una cola sintética con y sin `wide` (ver los tests de `descriptor/host.rs`) y compare el estado final de la cola y las subidas diferidas.

### 5.3 Recomendación

| | Beneficio [I] | Riesgo | Veredicto |
|---|---|---|---|
| B' | ≈0: δ ≲ 0,3 ms medido como cota en 16 de 18 pasadas lentas. Además, la semántica idéntica obliga a volver a mirar en línea los veredictos sin watch | Alto: leases retenidas, esperas cruzadas con los bakes, cancelación | **No** |
| C | −10 a −15 % de la pasada (−4 a −6 ms por pasada, ~−2 ms/frame de B1); techo ~−25 % si el kernel de `with_read` era grande | Medio-bajo: lecturas puras, claves exactas, orden de efectos intacto. Más presión en `VIEWS`, de lectura | **Sí, pero después de medir** |
| `NO_PREZERO` (ya en el commit del coder) | −58 ms de 992 en las llamadas largas (~−6 %) | Muy bajo | Ya en curso |

**Orden propuesto:**
1. **Medir antes** (release, sin código nuevo más allá del commit del coder): `VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum`, con y sin `VICTORY_NO_PREZERO=1`. Agregar además `lead_ms` (§5.4) para medir δ directamente.
2. **Implementar C solo si** en el ledger `fingerprint` + `compare` suman **≥35 % del tiempo de la pasada** con `NO_PREZERO` puesto. Si suman menos, el piso en serie (vistas en el driver, staging y cola) domina: C no rinde y hay que atacar la fase 3/6 (otra discusión).
3. **B' solo si** `lead_ms` mediano en los segundos lentos resulta **≥10 ms**. Con los datos de hoy no se espera.

**[I] Ni C ni B' sacan las caídas por debajo de 20 fps** (ver §1.4): el piso de C sigue en el camino crítico.

### 5.4 Verificación (contadores)

**Medir δ (para cerrar B').**
- `frame.rs:245`, después del `fetch_add`: `crate::draw::frame_began();`.
- En `draw.rs`, reusando el `now_us()` del commit del coder (si no existe, el de §4.3):
  ```rust
  static FRAME_BEGAN_US: AtomicU64 = AtomicU64::new(0);
  pub(crate) fn frame_began() { FRAME_BEGAN_US.store(now_us(), Ordering::Relaxed); }
  ```
- En `bind()`, dentro de la rama del primer bind del frame (`FRAME.swap`), antes de `let _p = inline_pass();`:
  ```rust
  LEAD_US.fetch_add(now_us().saturating_sub(FRAME_BEGAN_US.load(Ordering::Relaxed)), Ordering::Relaxed);
  LEAD_N.fetch_add(1, Ordering::Relaxed);
  ```
- En `index_pass_line`: `lead_ms = LEAD_US.swap(0)/1000/max(1, LEAD_N.swap(0))`, la media por pasada.

**Criterio para C, misma escena del arresto, release.**

| Contador | Línea de base (con `NO_PREZERO`) | Con `VICTORY_INDEX_PASS_WIDE=6` |
|---|---|---|
| Ledger `fingerprint` y `compare` (ms/frame, en el hilo de la pasada) | X, Y | bajan ≥50 % |
| `index_pass inline_ms` | ~40 en los lentos | −10 a −25 % |
| `look_hits` / `look_misses` / `look_unused` | — | hits ≫ misses; unused < hits |
| `lane_stood pass_ms` | ~10–20 | baja en proporción a `inline_ms` |
| `value_ms` | ~19 | −1 a −3 |
| `texture_late written_to_shown` / `new_texture` | — | **sin cambio** (semántica igual) |
| Runqueue de `title-main` (`sched.txt`) / fps en segundos lentos | — | sin empeorar / igual o algo mejor |

**Diag (opcional):**
- `thin sub bind: first-draw-of-frame heap_textures`: 40,8 → ~32–36 ms por llamada;
- en el timeline aparecen spans `"a look read ahead"` en `victory-look-*` dentro de la llamada larga.
