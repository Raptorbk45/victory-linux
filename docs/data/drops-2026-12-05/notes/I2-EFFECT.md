# I2-EFFECT: por qué I-2 casi no saca modo 5 de la CPU y por qué sube `worked_map`

Base: `.scratch/victory-xmem` HEAD `c541fd0`. Logs:
- `/tmp/game-run-base.log`
- `/tmp/game-run-i1-all-fixed.log`
- `/tmp/game-run-i2-bc1-fixed.log`
- `/tmp/game-run-i2-all-fixed.log`

Agregados con `/tmp/opencode/cov.py` (segundos con `draws>800` y `texture_mb>10`) más un script por segundo (ver §1). Solo lectura.

## Resumen
1. **La exclusión de la pasada ya existe y funciona.**
   - `note_buffer` llama a `permuted(v)` → `tex_permute::skipped()`; `later` usa `!borrowed(&view)`; `placed_texture` hace `if borrowed(view) { return None }`; y `host_copied=0`.
   - **El modo 5 se sigue detilando porque casi todo el modo 5 BC que aparece queda fuera del tope.** Al llegar a `MAX_MB`, `resource()` inserta `Made::Refused` **para siempre**.
   - Con ~1.250 claves nuevas por segundo en los segundos pesados (en total, 59.248 rechazadas contra 10.380 creadas), lo vivo es lo que llegó primero (la carga) y lo que se ve después va a la copia host.
   - En los segundos en que `over_cap` da 0, el modo 5 detilado cae a 0,06–0,5 MB/frame.
2. **`worked_map` sube por recorridos O(n) de `LIVE` en cada re-mapeo, dentro de `Job::Map`.**
   - `worked_map` es "drenar + aplicar". Lo que crece es *aplicar*: **4,45 ms/frame en la base, 9,73 con I-1 y 21,25 con I-2**, con el mismo número de páginas (437, 557 y 549 por frame).
   - Por página son +9,6 µs con I-1 y +30 µs con I-2: encaja con 4 recorridos lineales de `LIVE` por cada tramo re-mapeado.
   - I-2 suma además un recorrido por cada `card_wrote`, unas 4.900/s, en el camino de envío: `worked_send` 24,2 contra 20,1.
3. **El tope de 512 MB se llena sobre todo con texturas que ya nadie muestra.**
   - 3.740 vivas, pero apenas 3,7 slots por frame las usan (I-1, con 2.950 vivas, tiene 21).
   - El título recicla direcciones: entran unos 150–170 MB/s de texturas modo 5 nuevas y las viejas solo se sueltan tras `IDLE_FRAMES`.
   - Conviene un LRU de "no mostradas" más el reemplazo inmediato de la textura superada en la misma dirección. Así 512–1.024 MB alcanzan para lo que se muestra; la cifra se confirma con un contador.

---

## 1. Por qué el modo 5 BC sigue en CPU
**El código** (`tex_permute.rs` `resource()`):
```rust
    if over_cap(BYTES.load(Relaxed), GRAVE_BYTES.load(Relaxed), len, max_mb()) {
        map.insert(k, Made::Refused);   // ← para siempre, aunque después haya lugar
        COUNTS[7].fetch_add(1, Relaxed);
        return None;
    }
```
- Desde ese momento la clave `(dirección, desc)` va por `texture_at` → copia host → pasada y detile, que es justo lo que se quería evitar.
- El otro tope (`_MAX`, cantidad) no inserta nada. Por eso, en la corrida bc1 256, `over_cap` cuenta **pedidos** (~17.500/s) y no claves.

**Evidencia, por segundo, en `i2-all-fixed`** (`card_mb` fijo en ~505–512 desde ~02:39:17):

| Segundo | fps | `over_cap` | modo 5 BC detilado (MB/frame) |
|---|---|---|---|
| 02:39:18 | 13,8 | 2.648 | 13,97 |
| 02:39:41–43 | 38 | **0** | **0,25 / 0,17 / 0,06** |
| 02:39:47 | 37 | **0** | **0,45** |
| 02:40:21 | 6,4 | 1.405 | 33,8 |
| 02:40:22 | 8,0 | 2.616 | 24,4 |
| 02:40:33 | 26 | **0** | **0,54** |

- **Segundos pesados (n=23):** `made` 22/s, `over_cap` 1.250/s, `live` 3.740, `skipped_slots` 3,7/frame, `host_copied` 0.
- **Totales de la corrida:** `over_cap` 59.248 y `made` 10.380.

**Clasificación de lo detilado.** No existe todavía un `missed_*` para tex_permute (C3 solo cubre el modo 10). Por eliminación:
- `missed_live` tiene que ser ~0: una textura viva nunca pasa por `texture_at`, porque `host_copied` es 0.
- Lo que queda es **tope**, más una parte chica sin pedir (objetos o no candidatas).
- El paso P3 agrega el contador que lo separa.

## 2. `worked_map`: qué trabajo nuevo corre en el lane
**Medido** (línea `page-mapping copies per frame`, segundos pesados):

| | copias/frame | drenar ms | **aplicar ms** | páginas/frame | `worked_map` |
|---|---|---|---|---|---|
| base | 2,46 | 11,45 | **4,45** | 437 | 15,9 |
| I-1 | 2,69 | 12,32 | **9,73** | 557 | 22,1 |
| I-2 | 2,38 | 8,77 | **21,25** | 549 | 30,0 |

**El camino.** `Job::Map(apply)` → `xmem::apply_planned` → `bind::apply`, por tramo contiguo (`lazy page binding runs`: ~2,8 páginas por tramo). Cada tramo `Replace` llama a `title_memory_unmapping` **y** a `title_memory_remapped`, y cada uno pasa por `watch::title_memory_changed`, que hace:
- `descriptor::host::remapped` → `remapped_by` → `tex_borrowed::told`, que a su vez llama a:
  - `tex_in_place::covered` (solo con stats);
  - `tex_permute::dirty`.
- `inplace::title_memory_freeing` → `tex_borrowed::remapped`, que a su vez llama a:
  - `tex_in_place::kept` (solo con stats);
  - **`tex_permute::dirty` otra vez**.

**Cada una de esas funciones recorre `LIVE` desde el principio:**
```rust
live.range(..end).filter(|(_, i)| i.start + i.len > start)
```
`range(..end)` visita **todas** las entradas con `start < end`, en promedio la mitad del mapa. En `tex_permute`, cada visita además desreferencia un `Arc<Image>` (un fallo de caché).

**Costo estimado:** ~200 tramos/frame × 4 recorridos = ~800 recorridos/frame.
- **I-1:** +5,3 ms / 800 ≈ 6,6 µs por recorrido, con ~1.500 entradas visitadas (~4 ns cada una, `BTreeMap<u64,u64>`).
- **I-2:** +16,8 ms / 800 ≈ 21 µs por recorrido, con ~1.900 visitas a `Arc` (~10 ns cada una).

**Fuera de `Job::Map`:**
- `watch::card_wrote` (`host.rs:2711`, al enviar) → `remapped_by(…, Gpu)` → `tex_borrowed::let_go(Landed)` → `tex_permute::let_go`, que llama a `dirty` y suma `REPERMUTED` **aunque no toque ninguna imagen**.
- Por eso `repermuted` (4.920–9.800/s) cuenta **llamadas**, no texturas.
- A ~20 µs cada una son unos 6 ms/frame en `worked_send`: 24,2 contra 20,1 de la base.

**Errores relacionados que aparecen en el mismo código:**
- **`LIVE` está indexado solo por `start`.** Con direcciones recicladas, dos claves vivas en la misma dirección se pisan:
  - la nueva reemplaza a la vieja en `LIVE`;
  - el `unlive` de la vieja **borra la nueva** de `LIVE`;
  - desde ese momento la nueva no recibe `dirty` (contenido viejo) ni `let_go`.
  - Lo mismo pasa en `tex_in_place` (`BTreeMap<u64,u64>`), aunque ahí solo afecta los conteos.
- **`dirty` se llama dos veces por cambio** (`told` y `remapped`).

## 3. VRAM para cubrir el modo 5
- **Por textura:** `card_mb/live` = 505/3.740 ≈ **0,135 MB** (512 MB ≈ 3.800 texturas).
- **Demanda:** ~1.250 claves nuevas/s × 0,135 ≈ **170 MB/s** de texturas modo 5 que aparecen en los segundos pesados. Encaja con el detile en CPU: 9,9 MB/frame × 15,5 fps ≈ 153 MB/s. En total: 59 k claves rechazadas más 10 k creadas ≈ 9 GB acumulados. **El título recicla direcciones**: no hay 9 GB vivos a la vez.
- **Lo que hay que cubrir es lo que se muestra.** Hoy las vivas se sueltan recién tras `IDLE_FRAMES=600` (unidades de `frame::current`, ~15 s a 15 fps × 2,5), y solo si ningún slot las tiene.
  - Con 170 MB/s de entrada, en el peor caso hay ~2,5 GB "vivos" que el tope corta a 512 MB.
  - Pero solo 3,7 slots por frame muestran texturas permutadas: **casi todo lo vivo está superado o sin mostrar**.
- **Estimación de lo que se muestra:**
  - del orden de 0,5–1,5 GB: la mitad del BC del título, y la memoria de cartas del título es `card_mb_for_title=3072`;
  - hay que medirlo con `shown_mb` y `capped_mb` (P3);
  - ver la VRAM total con `cat /sys/class/drm/card*/device/mem_info_vram_total`.
- **Conviene LRU, pero de lo no mostrado.**
  - Una imagen que un slot muestra (`refs > 1`) no puede salir: liberarla es el crash de `I2-CRASH`.
  - Salen primero las **superadas** (otra clave en la misma dirección) y después las no mostradas, de la más vieja a la más nueva por `used`.
  - Y **nunca `Refused` por tope**: una clave sin lugar espera (`Capped`) y vuelve a pedir cuando se liberó espacio.

---

## 4. Spec (por texto, sobre `c541fd0`; cada paso compila solo; todo dentro de los switches existentes)

### P1: `LIVE` con consulta O(log n) y sin colisiones (tex_permute y tex_in_place)
**`tex_permute.rs`:**
```rust
/// Live images by (start, serial): two keys may share an address.
static LIVE: Mutex<BTreeMap<(u64, u64), Arc<Image>>> = Mutex::new(BTreeMap::new());
static SERIAL: AtomicU64 = AtomicU64::new(0);
/// The longest live image: a range query starts this far below.
static LONGEST: AtomicU64 = AtomicU64::new(0);

fn overlapping<'a>(live: &'a BTreeMap<(u64, u64), Arc<Image>>, start: u64, end: u64)
    -> impl Iterator<Item = &'a Arc<Image>> + 'a {
    let from = start.saturating_sub(LONGEST.load(Relaxed));
    live.range((from, 0)..(end, 0)).map(|(_, i)| i).filter(move |i| i.start + i.len > start)
}
```
- `Image` gana `serial: u64`, asignado en `make` con `SERIAL.fetch_add(1)`.
- **Inserción:** `live.insert((s.start, s.serial), s)` y `LONGEST.fetch_max(s.len)`.
- **`unlive`:** `remove(&(i.start, i.serial))`. `LONGEST` no baja: es una cota y alcanza.
- **`dirty`, `let_go` y `retire`** usan `overlapping`.
- **`let_go`:** `hit` pasa a ser un `Vec<u64>` de seriales, y la comparación con `MADE` se hace por `e.shared.serial`.

**`tex_in_place.rs`:**
- `LIVE: BTreeMap<(u64, u64), u64>`, con clave `(start, serial)` y valor `end`, más `LONGEST`.
- `Entry` gana `serial`.
- La misma `overlapping` en `covered`, `kept`, `let_go` y `missed`.
- `covered` hoy suma `e.min(end) - s.max(start)`: con la clave nueva queda `(s, _), &e`.

**Test puro** (`tex_in_place` `mod tests`, sin GPU): `overlapping` sobre un `BTreeMap<(u64,u64),u64>` con tramos que se pisan, en la misma dirección, y uno largo antes del rango.

### P2: los avisos salen del lane (diferidos y únicos)
1. **`tex_borrowed::remapped`** deja de llamar a `tex_permute::dirty`: `told` ya lo hace siempre, antes del corte por `SPANNED` en `remapped_by`.
2. **`tex_permute::let_go`, rama `Freed | Landed`:**
   - reemplazar `dirty(…); REPERMUTED.fetch_add(1, …)` por `dirty(…)`;
   - `REPERMUTED` se cuenta donde se resuelven las imágenes (punto 4) y solo si tocó alguna.
3. **`dirty` sin locks de `LIVE` ni `JOBS`:**
```rust
/// Ranges told changed, resolved against `LIVE` when the prelude takes jobs.
static DIRTY: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

pub(crate) fn dirty(start: u64, end: u64) {
    if !any() || start >= end {
        return;
    }
    let mut d = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
    match d.last_mut() {
        Some(last) if last.1 >= start && start >= last.0 => last.1 = last.1.max(end),
        _ => d.push((start, end)),
    }
    PENDING.store(1, Relaxed);
}
```
   Esto es O(1) amortizado y un solo lock corto, igual que `REMAPPED` en `descriptor/host.rs`.
4. **`take()`** resuelve los rangos y después saca los trabajos:
```rust
pub(crate) fn take() -> Vec<Job> {
    if PENDING.swap(0, Relaxed) == 0 {
        return Vec::new();
    }
    let mut ranges = std::mem::take(&mut *DIRTY.lock().unwrap_or_else(|e| e.into_inner()));
    if !ranges.is_empty() {
        ranges.sort_unstable();
        ranges.dedup_by(|n, l| if n.0 <= l.1 { l.1 = l.1.max(n.1); true } else { false });
        let hits: Vec<(Arc<Image>, u64, u64)> = {
            let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            ranges.iter().flat_map(|&(s, e)| overlapping(&live, s, e).map(move |i| (i.clone(), s, e)).collect::<Vec<_>>()).collect()
        };
        REPERMUTED.fetch_add(hits.len() as u64, Relaxed);
        for (i, s, e) in hits {
            let from = s.max(i.start) - i.start;
            enqueue(&i, from, e.min(i.start + i.len) - i.start - from);
        }
    }
    std::mem::take(&mut *JOBS.lock().unwrap_or_else(|e| e.into_inner()))
}
```
   - `enqueue` deja de tocar `PENDING`; `tick()` y `resource()` hacen `PENDING.store(1)` después de encolar.
   - **Orden:** el prelude ya corre antes de la primera lista que se envía después del aviso. Resolver ahí no atrasa nada respecto de hoy.
5. **`kept` y `covered`** (solo con stats) quedan en el lugar, pero en O(log n) por P1.
6. **Contador del costo de los avisos:**
   - `HOOK_NS: AtomicU64` en `tex_borrowed`;
   - `told`, `remapped` y `let_go` miden con `crate::clock::Instant` **solo si** `queuestats::level() != 0`;
   - campo `hook_ms` (por frame) en `stats: tex_permute`.

### P3: tope con LRU y sin rechazo permanente; contadores
1. **Estado nuevo** en `enum Made`: `Capped(u64)`, que guarda la `ROOM` (época) en que no hubo lugar. Más `static ROOM: AtomicU64`, que se incrementa cada vez que se libera espacio (en `unlive`).
2. **En `resource()`:**
   - `Some(Made::Capped(at)) if *at == ROOM.load(Relaxed) => return None,`: vuelve a intentar solo si se liberó algo desde entonces;
   - en los dos chequeos de tope (`most()` y `over_cap`), primero `make_room(len)`; si sigue sin lugar, `map.insert(k, Made::Capped(ROOM.load(Relaxed)))`, `COUNTS[7] += 1` (ahora sí, claves) y `CAPPED_BYTES += len`.
3. **Superada:** antes de `make`, si en `LIVE` hay otra entrada con el mismo `start`, `refs(image) == 1` y `strong_count == 2` (`MADE` más `LIVE`; ningún trabajo la tiene), se suelta (`unlive` + `retire`) y se cuenta `SUPERSEDED`.
4. **`make_room`:**
```rust
/// Lets go of the least recently used images no slot, list or job holds
/// until `len` more fits under the caps; superseded ones went already.
fn make_room(map: &mut HashMap<(u64, [u32; 14]), Made>, len: u64) -> bool {
    let fits = || !over_cap(BYTES.load(Relaxed), GRAVE_BYTES.load(Relaxed), len, max_mb()) && COUNTS[8].load(Relaxed) < most();
    if fits() { return true; }
    let mut idle: Vec<((u64, [u32; 14]), u64)> = map.iter()
        .filter_map(|(k, m)| match m {
            Made::Texture(e) if b::refs(e.shared.image()) == 1 && Arc::strong_count(&e.shared) == 2 => Some((*k, e.used.load(Relaxed))),
            _ => None,
        })
        .collect();
    idle.sort_unstable_by_key(|&(_, used)| used);
    for (k, _) in idle {
        if fits() { break; }
        if let Some(Made::Texture(e)) = map.remove(&k) {
            unlive(&e.shared);
            EVICTED.fetch_add(1, Relaxed);
            retire(*e);
        }
    }
    sweep();
    fits()
}
```
   - `sweep()` saca del cementerio lo que ya no tiene referencias, así `GRAVE_BYTES` baja en el acto.
   - **Costo:** O(|MADE|) por llamada. Solo corre cuando no hay lugar **y** `ROOM` cambió desde el último intento, o cuando la clave es nueva. Si los pedidos sin lugar fueran muchos, limitarlo a una vez por `frame::current()` con un `AtomicU64 LAST_ROOM_FRAME`.
5. **`MADE` deja de crecer sin fin:** en `let_go_idle`, borrar las entradas `Refused` y `Capped` cuyo `start` no está en `LIVE` y que tienen más de `IDLE_FRAMES`. Para eso `Capped` y `Refused` guardan además el `frame`: `Refused(u64)` o un `HashMap` aparte con la edad.
6. **`missed_*` para el modo 5** (como C3):
   - En `texture.rs` `detile`, junto al de modo 10:
```rust
if desc.swizzle.0 == 5 && desc.block > 1 && self.layout.slices == 1 {
    crate::tex_permute::missed(self.memory as u64, tiled.len() as u64);
}
```
   - `tex_permute::missed` clasifica en `missed_capped_mb`, `missed_refused_mb`, `missed_live_mb` y `missed_unseen_mb`.
   - Para distinguir, guarda `CAPPED_AT` y `REFUSED_AT` (`BTreeSet<u64>` de direcciones, con la misma limpieza del punto 5).
7. **Campos nuevos en `stats: tex_permute`:**
   - `capped` (claves sin lugar en el segundo) y `capped_mb`;
   - `evicted` y `superseded`;
   - `shown`, `shown_mb`: vivas con `refs > 1`, calculadas en `tick()`;
   - `hook_ms` (P2);
   - los cuatro `missed_*`.
   - `repermuted` pasa a contar imágenes tocadas.
   - `shown_mb + capped_mb` es la estimación directa de la VRAM que pide la escena.

**Aceptación de cada paso:**
- `./build.sh` y `PROFILE=diag ./build.sh` con 0 warnings;
- los tests puros de P1;
- un test puro para la orden del LRU: función `evict_order(&[(key, used, refs, strong)])` extraída de `make_room`.

---

## 5. Próxima corrida: I-1 + I-2 juntas (fish; preparación de `SPEC-I2.md`: `$COMMON` y `kern`)
```fish
set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=all VICTORY_TEX_IN_PLACE_MAX=0 VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=all VICTORY_TEX_PERMUTE_MAX=0 VICTORY_TEX_PERMUTE_MAX_MB=1024 2>&1 | tee /tmp/game-run-both-lru.log; kern "$S"
python3 /tmp/opencode/pass.py /tmp/game-run-both-lru.log; python3 /tmp/opencode/cov.py /tmp/game-run-base.log /tmp/game-run-both-lru.log
```
(Si en `stats: tex_permute` aparece `capped_mb` alto con `shown_mb` cerca del tope, repetir con `VICTORY_TEX_PERMUTE_MAX_MB=1536`, según la VRAM libre.)

**Criterio de éxito** (segundos pesados, contra la base: `inline_ms` 34,0, `pass_ms` 13,8, `worked_map` 15,9, `worked_send` 20,1, aplicar 4,45 ms):

| Medida | Esperado |
|---|---|
| `kern` | limpio |
| `texture_modes` 5/bc/1/2d y 10/bc/1/2d | **< 1 MB/frame cada uno** |
| `index_pass inline_ms` | **≤ 15** (muy por debajo de 34: lo que queda es raw, arrays y objetos) |
| `lane_stood pass_ms` | < 8 |
| `worked_map_ms` | **≤ 15,9**, con "aplicar" ≤ 5 ms/frame en `page-mapping copies` |
| `worked_send_ms` | ≤ 20 |
| `tex_permute hook_ms` | < 0,3 |
| `tex_permute missed_capped_mb` + `missed_unseen_mb` | < 1 MB/frame (si `unseen` domina, queda el camino de objetos: C4) |
| `missed_live_mb` (los dos módulos) | 0 |
| `capped` | ~0 en régimen; `evicted`/`superseded` > 0, con `card_mb` ≤ tope |
| `shown_mb` | la VRAM real que pide la escena (dato para fijar el tope) |
| `host_copied`, `in_place_copied` | 0 |
| fps en los segundos pesados | por encima de 19,0 (base) |

**En pantalla:** igual que la base, sin bloques revueltos ni texturas viejas tras el streaming. Ante una textura vieja, revisar que `repermuted` > 0 en ese momento, y repetir con `VICTORY_TEX_PERMUTE_FULL_SECONDS=2` para aislar escrituras sin aviso.
